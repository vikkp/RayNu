//! Native iSCSI initiator: persist a portal, log in with optional CHAP,
//! and move SCSI blocks over dual-path MPIO.
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests. Host/CI never print an iron marker.
//!
//! One 512-byte sector seven below the cloud-init seeds holds the portal.
//! `ISCSI_LOCK` is a leaf. Nothing under it takes PercLock, DISK_STORE, or
//! talks to the NIC. Large RX/TX/SCSI buffers live in `.bss`.

use core::cell::UnsafeCell;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::mgmt::iscsi_wire as wire;
use crate::mgmt::iso_library::Sha256Stream;

pub const MAGIC: &[u8; 8] = b"RAYNUISC";
const VERSION: u8 = 1;
const CHECK_OFF: usize = 508;
pub const IQN_MAX: usize = 96;
pub const INIT_MAX: usize = 64;
pub const CHAP_FIELD: usize = 48;
pub const ERR_MAX: usize = 48;
pub const DEFAULT_INITIATOR: &[u8] = b"iqn.2026-09.io.raynu:r640";
pub const DEFAULT_PORT: u16 = 3260;
pub const POLICY_FAILOVER: u8 = 0;
pub const POLICY_RR: u8 = 1;
const STALL_MS: u64 = 15_000;
const SCSI_CAP: usize = 16 * 1024;
const XFER: usize = 8 * 1024;
const RX_ASM: usize = 48 + 16 * 1024;
const TX_ASM: usize = 48 + 16 * 1024;
const TEXT_CAP: usize = 1024;
const RW_MAX: usize = 4096;

pub const GET_PATH: &str = "/perc/iscsi";
pub const CONFIG_PATH: &str = "/perc/iscsi/config";
pub const DISCOVER_PATH: &str = "/perc/iscsi/discover";
pub const LOGIN_PATH: &str = "/perc/iscsi/login";
pub const LOGOUT_PATH: &str = "/perc/iscsi/logout";
pub const PROBE_PATH: &str = "/perc/iscsi/probe";
pub const RW_PATH: &str = "/perc/iscsi/rw";
pub const EXPORT_PATH: &str = "/perc/iscsi/export-disk";
pub const IMPORT_PATH: &str = "/perc/iscsi/import-disk";
pub const BODY_MAX: usize = 8192;
pub const JSON_CAP: usize = 12 * 1024;
pub const LIST_CAP: usize = 12 * 1024;

/// LBA of the iSCSI sector: seven below the seeds, strictly below C15
/// `backup_lba` (`seed_lba - 5`), leaving `seed_lba - 6` reserved for C19,
/// inside the high metadata reserve, never LBA 0, and above the firmware header.
pub fn iscsi_lba(spare_bytes: u64) -> Option<u64> {
    let lba = crate::mgmt::cloud_init::seed_lba(spare_bytes)?.checked_sub(7)?;
    let last = crate::mgmt::megaraid::spare_last_lba(spare_bytes)?;
    let floor = last
        .checked_add(1)?
        .checked_sub(crate::mgmt::megaraid::HIGH_META_RESERVE / 512)?;
    let header = crate::mgmt::fw_update::fw_map(spare_bytes)?.header_lba;
    let backup = crate::mgmt::backup::backup_lba(spare_bytes)?;
    (lba > 0 && lba >= floor && header < lba && lba < backup && lba == backup.saturating_sub(2))
        .then_some(lba)
}

fn checksum(bytes: &[u8]) -> u32 {
    crate::raynu_f::tables::crc32(bytes)
}

#[derive(Clone)]
pub struct Config {
    pub enabled: bool,
    pub target_iqn: [u8; IQN_MAX],
    pub target_len: u8,
    pub initiator_iqn: [u8; INIT_MAX],
    pub initiator_len: u8,
    pub lun: u16,
    pub mpio_policy: u8,
    pub path0_ip: [u8; 4],
    pub path0_port: u16,
    pub path1_ip: [u8; 4],
    pub path1_port: u16,
    pub chap_user: [u8; CHAP_FIELD],
    pub chap_user_len: u8,
    pub chap_secret: [u8; CHAP_FIELD],
    pub chap_secret_len: u8,
}

impl Config {
    pub const fn empty() -> Self {
        let mut initiator = [0u8; INIT_MAX];
        let mut i = 0;
        while i < DEFAULT_INITIATOR.len() {
            initiator[i] = DEFAULT_INITIATOR[i];
            i += 1;
        }
        Self {
            enabled: false,
            target_iqn: [0; IQN_MAX],
            target_len: 0,
            initiator_iqn: initiator,
            initiator_len: DEFAULT_INITIATOR.len() as u8,
            lun: 0,
            mpio_policy: POLICY_FAILOVER,
            path0_ip: [0; 4],
            path0_port: DEFAULT_PORT,
            path1_ip: [0; 4],
            path1_port: 0,
            chap_user: [0; CHAP_FIELD],
            chap_user_len: 0,
            chap_secret: [0; CHAP_FIELD],
            chap_secret_len: 0,
        }
    }

    pub fn target_bytes(&self) -> &[u8] {
        &self.target_iqn[..usize::from(self.target_len)]
    }
    pub fn initiator_bytes(&self) -> &[u8] {
        &self.initiator_iqn[..usize::from(self.initiator_len)]
    }
    pub fn chap_user_bytes(&self) -> &[u8] {
        &self.chap_user[..usize::from(self.chap_user_len)]
    }
    pub fn chap_secret_bytes(&self) -> &[u8] {
        &self.chap_secret[..usize::from(self.chap_secret_len)]
    }
    pub fn has_chap(&self) -> bool {
        self.chap_user_len > 0 && self.chap_secret_len > 0
    }
    pub fn dual(&self) -> bool {
        self.path1_port != 0 && self.path1_ip != [0; 4]
    }
    pub fn portal_ready(&self) -> bool {
        self.path0_ip != [0; 4] && self.path0_port != 0
    }
}

pub fn iqn_ok(s: &[u8], max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.iter()
            .all(|&c| (0x21..=0x7e).contains(&c) && c != b'"' && c != b'\\')
}

pub fn chap_field_ok(s: &[u8]) -> bool {
    s.len() <= CHAP_FIELD
        && s.iter()
            .all(|&c| (0x21..=0x7e).contains(&c) && c != b'"' && c != b'\\')
}

pub fn parse_ipv4(s: &str) -> Option<[u8; 4]> {
    crate::mgmt::backup::parse_ipv4(s)
}

fn put_err(dst: &mut [u8; ERR_MAX], msg: &str) {
    dst.fill(0);
    let b = msg.as_bytes();
    let n = b.len().min(ERR_MAX);
    dst[..n].copy_from_slice(&b[..n]);
}

fn err_str(buf: &[u8; ERR_MAX]) -> &str {
    let n = buf.iter().position(|&b| b == 0).unwrap_or(ERR_MAX);
    core::str::from_utf8(&buf[..n]).unwrap_or("")
}

pub fn encode(cfg: &Config, buf: &mut [u8; 512]) -> bool {
    if cfg.target_len > 0 && !iqn_ok(cfg.target_bytes(), IQN_MAX) {
        return false;
    }
    if !iqn_ok(cfg.initiator_bytes(), INIT_MAX) {
        return false;
    }
    if !chap_field_ok(cfg.chap_user_bytes()) || !chap_field_ok(cfg.chap_secret_bytes()) {
        return false;
    }
    if cfg.mpio_policy > 1 {
        return false;
    }
    buf.fill(0);
    buf[..8].copy_from_slice(MAGIC);
    buf[8] = VERSION;
    buf[9] = u8::from(cfg.enabled);
    buf[10..12].copy_from_slice(&cfg.lun.to_le_bytes());
    buf[12] = cfg.mpio_policy;
    buf[13..17].copy_from_slice(&cfg.path0_ip);
    buf[17..19].copy_from_slice(&cfg.path0_port.to_le_bytes());
    buf[19..23].copy_from_slice(&cfg.path1_ip);
    buf[23..25].copy_from_slice(&cfg.path1_port.to_le_bytes());
    buf[25] = cfg.target_len;
    buf[26] = cfg.initiator_len;
    buf[27] = cfg.chap_user_len;
    buf[28] = cfg.chap_secret_len;
    buf[32..32 + IQN_MAX].copy_from_slice(&cfg.target_iqn);
    buf[128..128 + INIT_MAX].copy_from_slice(&cfg.initiator_iqn);
    buf[192..192 + CHAP_FIELD].copy_from_slice(&cfg.chap_user);
    buf[240..240 + CHAP_FIELD].copy_from_slice(&cfg.chap_secret);
    let sum = checksum(&buf[..CHECK_OFF]);
    buf[CHECK_OFF..].copy_from_slice(&sum.to_le_bytes());
    true
}

pub fn decode(buf: &[u8]) -> Option<Config> {
    if buf.len() < 512 || &buf[..8] != MAGIC || buf[8] != VERSION {
        return None;
    }
    let sum = u32::from_le_bytes(buf[CHECK_OFF..512].try_into().ok()?);
    if sum != checksum(&buf[..CHECK_OFF]) {
        return None;
    }
    if buf[9] > 1 || buf[12] > 1 {
        return None;
    }
    let mut cfg = Config::empty();
    cfg.enabled = buf[9] == 1;
    cfg.lun = u16::from_le_bytes(buf[10..12].try_into().ok()?);
    cfg.mpio_policy = buf[12];
    cfg.path0_ip.copy_from_slice(&buf[13..17]);
    cfg.path0_port = u16::from_le_bytes(buf[17..19].try_into().ok()?);
    cfg.path1_ip.copy_from_slice(&buf[19..23]);
    cfg.path1_port = u16::from_le_bytes(buf[23..25].try_into().ok()?);
    cfg.target_len = buf[25];
    cfg.initiator_len = buf[26];
    cfg.chap_user_len = buf[27];
    cfg.chap_secret_len = buf[28];
    if usize::from(cfg.target_len) > IQN_MAX
        || usize::from(cfg.initiator_len) > INIT_MAX
        || usize::from(cfg.chap_user_len) > CHAP_FIELD
        || usize::from(cfg.chap_secret_len) > CHAP_FIELD
    {
        return None;
    }
    cfg.target_iqn.copy_from_slice(&buf[32..32 + IQN_MAX]);
    cfg.initiator_iqn.copy_from_slice(&buf[128..128 + INIT_MAX]);
    cfg.chap_user.copy_from_slice(&buf[192..192 + CHAP_FIELD]);
    cfg.chap_secret.copy_from_slice(&buf[240..240 + CHAP_FIELD]);
    if cfg.target_iqn[usize::from(cfg.target_len)..]
        .iter()
        .any(|&b| b != 0)
        || cfg.initiator_iqn[usize::from(cfg.initiator_len)..]
            .iter()
            .any(|&b| b != 0)
        || cfg.chap_user[usize::from(cfg.chap_user_len)..]
            .iter()
            .any(|&b| b != 0)
        || cfg.chap_secret[usize::from(cfg.chap_secret_len)..]
            .iter()
            .any(|&b| b != 0)
    {
        return None;
    }
    if cfg.target_len > 0 && !iqn_ok(cfg.target_bytes(), IQN_MAX) {
        return None;
    }
    if !iqn_ok(cfg.initiator_bytes(), INIT_MAX) {
        return None;
    }
    if !chap_field_ok(cfg.chap_user_bytes()) || !chap_field_ok(cfg.chap_secret_bytes()) {
        return None;
    }
    if (cfg.chap_user_len == 0) != (cfg.chap_secret_len == 0) {
        return None;
    }
    if cfg.lun > 16383 {
        return None;
    }
    Some(cfg)
}

// ---- live state -----------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Disconnected,
    LoggingIn,
    Ready,
    Degraded,
    Failed,
}

impl Health {
    fn as_str(self) -> &'static str {
        match self {
            Health::Disconnected => "disconnected",
            Health::LoggingIn => "logging_in",
            Health::Ready => "ready",
            Health::Degraded => "degraded",
            Health::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoginStep {
    Idle,
    Connect,
    SecSend,
    SecRecv,
    ChapASend,
    ChapARecv,
    ChapRSend,
    ChapRRecv,
    OperSend,
    OperRecv,
    OperConfirmSend,
    OperConfirmRecv,
}

#[derive(Clone, Copy)]
struct Path {
    health: Health,
    login: LoginStep,
    discovery: bool,
    isid: [u8; 6],
    tsih: u16,
    cmd_sn: u32,
    exp_stat: u32,
    max_cmd: u32,
    itt: u32,
    cid: u16,
    cmds_ok: u32,
    cmds_err: u32,
    last_err: [u8; ERR_MAX],
    chap_id: u8,
    tx_len: usize,
    tx_off: usize,
    rx_len: usize,
    armed: bool,
    last_progress_ms: u64,
    oper_rounds: u8,
}

impl Path {
    const fn idle(idx: u8) -> Self {
        Self {
            health: Health::Disconnected,
            login: LoginStep::Idle,
            discovery: false,
            isid: [0x80, 0x00, 0x52, 0x4e, 0x00, idx],
            tsih: 0,
            cmd_sn: 1,
            exp_stat: 0,
            max_cmd: 1,
            itt: 1,
            cid: idx as u16,
            cmds_ok: 0,
            cmds_err: 0,
            last_err: [0; ERR_MAX],
            chap_id: 0,
            tx_len: 0,
            tx_off: 0,
            rx_len: 0,
            armed: false,
            last_progress_ms: 0,
            oper_rounds: 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Idle,
    Discover,
    Login,
    Logout,
    Probe,
    RwRead,
    RwWrite,
    Export,
    Import,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScsiStep {
    Idle,
    SendCmd,
    Wait,
    SendData,
    Done,
}

#[derive(Clone, Copy)]
struct Scsi {
    step: ScsiStep,
    path: u8,
    read: bool,
    write: bool,
    exp_len: u32,
    got: usize,
    cdb: [u8; 16],
    r2t_ttt: u32,
    r2t_off: u32,
    r2t_want: u32,
    r2t_sent: u32,
    data_sn: u32,
    status: u8,
    itt: u32,
    retry: bool,
}

impl Scsi {
    const fn idle() -> Self {
        Self {
            step: ScsiStep::Idle,
            path: 0,
            read: false,
            write: false,
            exp_len: 0,
            got: 0,
            cdb: [0; 16],
            r2t_ttt: 0,
            r2t_off: 0,
            r2t_want: 0,
            r2t_sent: 0,
            data_sn: 0,
            status: 0,
            itt: 0,
            retry: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Path0,
    Path1,
    TextSend,
    TextRecv,
    Scsi,
    Stream,
    NopSend,
    NopRecv,
    LogoutSend,
    LogoutRecv,
    Cap16,
}

struct Job {
    op: Op,
    phase: Phase,
    path: u8,
    disk_off: u64,
    lun_lba: u64,
    rw_lba: u64,
    rw_len: usize,
    bytes_done: u64,
    bytes_total: u64,
    started_ms: u64,
    last_progress_ms: u64,
    probe_path: u8,
    logout_path: u8,
    sync_sent: bool,
}

impl Job {
    const fn idle() -> Self {
        Self {
            op: Op::Idle,
            phase: Phase::Idle,
            path: 0,
            disk_off: 0,
            lun_lba: 0,
            rw_lba: 0,
            rw_len: 0,
            bytes_done: 0,
            bytes_total: 0,
            started_ms: 0,
            last_progress_ms: 0,
            probe_path: 0,
            logout_path: 0,
            sync_sent: false,
        }
    }
    fn busy(&self) -> bool {
        self.op != Op::Idle
    }
}

#[derive(Clone, Copy)]
struct Lun {
    vendor: [u8; 8],
    product: [u8; 16],
    last_lba: u64,
    block: u32,
    ready: bool,
}

impl Lun {
    const fn empty() -> Self {
        Self {
            vendor: [0; 8],
            product: [0; 16],
            last_lba: 0,
            block: 0,
            ready: false,
        }
    }
}

struct Shared {
    cfg: Config,
    paths: [Path; 2],
    job: Job,
    scsi: Scsi,
    lun: Lun,
    targets: [wire::Target; wire::TARGET_CAP],
    target_n: u8,
    active_path: u8,
    rr_next: u8,
    failover_count: u32,
    last_sha256: [u8; 32],
    last_err: [u8; ERR_MAX],
    last_ok: bool,
    rw_path: u8,
    rw_len: usize,
    gen: u32,
    dirty: bool,
}

struct Cell<T>(UnsafeCell<T>);
// SAFETY: `SHARED` is reached only under `ISCSI_LOCK`. The `.bss` buffers
// are reached only by the core-0 stepper or serialized host tests.
unsafe impl<T> Sync for Cell<T> {}

static ISCSI_LOCK: AtomicBool = AtomicBool::new(false);
static SHARED: Cell<Shared> = Cell(UnsafeCell::new(Shared {
    cfg: Config::empty(),
    paths: [Path::idle(0), Path::idle(1)],
    job: Job::idle(),
    scsi: Scsi::idle(),
    lun: Lun::empty(),
    targets: [wire::Target::empty(); wire::TARGET_CAP],
    target_n: 0,
    active_path: 0,
    rr_next: 0,
    failover_count: 0,
    last_sha256: [0; 32],
    last_err: [0; ERR_MAX],
    last_ok: false,
    rw_path: 0,
    rw_len: 0,
    gen: 0,
    dirty: false,
}));
static RX0: Cell<[u8; RX_ASM]> = Cell(UnsafeCell::new([0; RX_ASM]));
static RX1: Cell<[u8; RX_ASM]> = Cell(UnsafeCell::new([0; RX_ASM]));
static TX0: Cell<[u8; TX_ASM]> = Cell(UnsafeCell::new([0; TX_ASM]));
static TX1: Cell<[u8; TX_ASM]> = Cell(UnsafeCell::new([0; TX_ASM]));
static SCSI_BUF: Cell<[u8; SCSI_CAP]> = Cell(UnsafeCell::new([0; SCSI_CAP]));
static TEXT_BUF: Cell<[u8; TEXT_CAP]> = Cell(UnsafeCell::new([0; TEXT_CAP]));
static CHAL_BUF: Cell<[u8; wire::CHAP_MAX]> = Cell(UnsafeCell::new([0; wire::CHAP_MAX]));
static JSON_BUF: Cell<[u8; JSON_CAP]> = Cell(UnsafeCell::new([0; JSON_CAP]));
static RW_DATA: Cell<[u8; RW_MAX]> = Cell(UnsafeCell::new([0; RW_MAX]));
static RW_SCRATCH: Cell<[u8; RW_MAX]> = Cell(UnsafeCell::new([0; RW_MAX]));
static B64_BUF: Cell<[u8; 5472]> = Cell(UnsafeCell::new([0; 5472]));

fn with_iscsi<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    while ISCSI_LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    // SAFETY: ISCSI_LOCK is held.
    let out = unsafe { f(&mut *SHARED.0.get()) };
    ISCSI_LOCK.store(false, Ordering::Release);
    out
}

fn rx_buf(path: u8) -> &'static mut [u8; RX_ASM] {
    // SAFETY: core-0 stepper / serialized tests; ISCSI_LOCK is not held.
    unsafe {
        if path == 0 {
            &mut *RX0.0.get()
        } else {
            &mut *RX1.0.get()
        }
    }
}
fn tx_buf(path: u8) -> &'static mut [u8; TX_ASM] {
    unsafe {
        if path == 0 {
            &mut *TX0.0.get()
        } else {
            &mut *TX1.0.get()
        }
    }
}
fn scsi_buf() -> &'static mut [u8; SCSI_CAP] {
    unsafe { &mut *SCSI_BUF.0.get() }
}
fn text_buf() -> &'static mut [u8; TEXT_CAP] {
    unsafe { &mut *TEXT_BUF.0.get() }
}
fn chal_buf() -> &'static mut [u8; wire::CHAP_MAX] {
    unsafe { &mut *CHAL_BUF.0.get() }
}
fn json_buf() -> &'static mut [u8; JSON_CAP] {
    unsafe { &mut *JSON_BUF.0.get() }
}
fn rw_data() -> &'static mut [u8; RW_MAX] {
    unsafe { &mut *RW_DATA.0.get() }
}
fn rw_scratch() -> &'static mut [u8; RW_MAX] {
    unsafe { &mut *RW_SCRATCH.0.get() }
}
fn b64_buf() -> &'static mut [u8; 5472] {
    unsafe { &mut *B64_BUF.0.get() }
}

fn reset_live(sh: &mut Shared) {
    sh.job = Job::idle();
    sh.scsi = Scsi::idle();
    sh.paths = [Path::idle(0), Path::idle(1)];
    sh.lun = Lun::empty();
    sh.target_n = 0;
    sh.active_path = 0;
    sh.failover_count = 0;
}

fn session_held(sh: &Shared) -> bool {
    sh.lun.ready
        || sh
            .paths
            .iter()
            .any(|p| matches!(p.health, Health::Ready | Health::LoggingIn))
}

fn mark_dirty(sh: &mut Shared) {
    sh.gen = sh.gen.wrapping_add(1);
    sh.dirty = true;
}

pub fn restore(sector: &[u8]) -> bool {
    match decode(sector) {
        Some(cfg) => {
            with_iscsi(|sh| {
                sh.cfg = cfg;
                reset_live(sh);
                sh.dirty = false;
            });
            true
        }
        None => {
            with_iscsi(|sh| {
                sh.cfg = Config::empty();
                reset_live(sh);
                sh.dirty = false;
            });
            false
        }
    }
}

pub fn copy_dirty() -> Option<(u32, [u8; 512])> {
    with_iscsi(|sh| {
        if !sh.dirty {
            return None;
        }
        let mut sector = [0u8; 512];
        encode(&sh.cfg, &mut sector).then(|| (sh.gen, sector))
    })
}

pub fn ack_dirty(gen: u32) {
    with_iscsi(|sh| {
        if sh.gen == gen {
            sh.dirty = false;
        }
    });
}

pub fn config() -> Config {
    with_iscsi(|sh| sh.cfg.clone())
}

pub fn is_running() -> bool {
    with_iscsi(|sh| sh.job.busy())
}

/// True while export or import is moving `off`.
pub fn is_busy_disk(off: u64) -> bool {
    with_iscsi(|sh| matches!(sh.job.op, Op::Export | Op::Import) && sh.job.disk_off == off)
}

pub fn failover_count() -> u32 {
    with_iscsi(|sh| sh.failover_count)
}

#[cfg(test)]
pub fn reset_for_test() {
    restore(&[0u8; 512]);
    with_iscsi(|sh| {
        sh.failover_count = 0;
        sh.last_sha256 = [0; 32];
        sh.last_ok = false;
        put_err(&mut sh.last_err, "");
        sh.lun = Lun::empty();
        sh.target_n = 0;
        sh.paths = [Path::idle(0), Path::idle(1)];
    });
}

fn disk_present(off: u64) -> bool {
    off != 0 && crate::mgmt::disk_store::disk_size(off).is_some()
}

fn disk_live(off: u64) -> bool {
    if crate::mgmt::disk_store::busy(off) {
        return true;
    }
    let views = crate::mgmt::guest_slots::views();
    views.iter().enumerate().any(|(s, v)| {
        let held = if off == 0 {
            v.holds_window()
        } else {
            v.holds_tail(off)
        };
        held && (v.on() || crate::guest::slot::is_on(s) || crate::mgmt::guest_pause::frozen(s))
    })
}

pub fn disk_guard(off: u64) -> Option<&'static str> {
    if crate::mgmt::thin_store::is_thin(off) {
        return Some("thin");
    }
    if disk_live(off) {
        return Some("running");
    }
    if crate::mgmt::disk_clone::is_busy(off) || crate::mgmt::disk_store::is_cloning_extent(off) {
        return Some("cloning");
    }
    if crate::mgmt::guest_snap::is_busy(off) {
        return Some("snapshotting");
    }
    if crate::mgmt::backup::is_busy(off) {
        return Some("backing_up");
    }
    if crate::mgmt::nfs_store::is_busy_disk(off) {
        return Some("nfs_busy");
    }
    None
}

fn hex32(dig: &[u8; 32], out: &mut [u8; 64]) {
    const H: &[u8; 16] = b"0123456789abcdef";
    for (i, b) in dig.iter().enumerate() {
        out[i * 2] = H[usize::from(b >> 4)];
        out[i * 2 + 1] = H[usize::from(b & 0x0f)];
    }
}

fn audit(event: &str, err: &str) {
    let mut buf = [0u8; 160];
    let mut w = JsonBuf::new(&mut buf);
    w.s("RAYNU-V-AUDIT: ");
    w.s(event);
    if !err.is_empty() {
        w.s(" err=");
        w.s(err);
    }
    let n = w.done();
    if let Ok(line) = core::str::from_utf8(&buf[..n]) {
        crate::boot::serial::write_line_nowait(line);
    }
}

fn finish_op(ok: bool, err: &str) {
    with_iscsi(|sh| {
        sh.job = Job::idle();
        sh.scsi = Scsi::idle();
        sh.last_ok = ok;
        put_err(&mut sh.last_err, if ok { "" } else { err });
    });
    if ok {
        audit("IscsiFinished", "");
    } else {
        audit("IscsiFailed", err);
    }
}

/// Save portal config. `chap_secret`: `None` keeps the saved secret.
pub fn save_config(
    enabled: bool,
    target: &[u8],
    initiator: &[u8],
    lun: u16,
    policy: u8,
    path0_ip: [u8; 4],
    path0_port: u16,
    path1_ip: [u8; 4],
    path1_port: u16,
    chap_user: Option<&[u8]>,
    chap_secret: Option<&[u8]>,
) -> Result<(), &'static str> {
    if !target.is_empty() && !iqn_ok(target, IQN_MAX) {
        return Err("badiqn");
    }
    if !iqn_ok(initiator, INIT_MAX) {
        return Err("badinit");
    }
    if policy > 1 {
        return Err("badpolicy");
    }
    if path0_port == 0 || path0_ip == [0; 4] {
        return Err("badip");
    }
    if path1_port != 0 && path1_ip == [0; 4] {
        return Err("badip");
    }
    if lun > 16383 {
        return Err("badlun");
    }
    if let Some(u) = chap_user {
        if !chap_field_ok(u) {
            return Err("badchap");
        }
    }
    if let Some(s) = chap_secret {
        if !chap_field_ok(s) {
            return Err("badchap");
        }
    }
    with_iscsi(|sh| {
        if sh.job.busy() {
            return Err("busy");
        }
        if session_held(sh) {
            return Err("logged_in");
        }
        let prev = sh.cfg.clone();
        sh.cfg.enabled = enabled;
        sh.cfg.target_iqn.fill(0);
        sh.cfg.target_iqn[..target.len()].copy_from_slice(target);
        sh.cfg.target_len = target.len() as u8;
        sh.cfg.initiator_iqn.fill(0);
        sh.cfg.initiator_iqn[..initiator.len()].copy_from_slice(initiator);
        sh.cfg.initiator_len = initiator.len() as u8;
        sh.cfg.lun = lun;
        sh.cfg.mpio_policy = policy;
        sh.cfg.path0_ip = path0_ip;
        sh.cfg.path0_port = path0_port;
        sh.cfg.path1_ip = path1_ip;
        sh.cfg.path1_port = path1_port;
        if let Some(u) = chap_user {
            sh.cfg.chap_user.fill(0);
            sh.cfg.chap_user[..u.len()].copy_from_slice(u);
            sh.cfg.chap_user_len = u.len() as u8;
            if u.is_empty() && chap_secret.is_none() {
                sh.cfg.chap_secret.fill(0);
                sh.cfg.chap_secret_len = 0;
            }
        }
        if let Some(s) = chap_secret {
            sh.cfg.chap_secret.fill(0);
            sh.cfg.chap_secret[..s.len()].copy_from_slice(s);
            sh.cfg.chap_secret_len = s.len() as u8;
            if s.is_empty() {
                sh.cfg.chap_user.fill(0);
                sh.cfg.chap_user_len = 0;
            }
        }
        if (sh.cfg.chap_user_len == 0) != (sh.cfg.chap_secret_len == 0) {
            sh.cfg = prev;
            return Err("badchap");
        }
        mark_dirty(sh);
        Ok(())
    })?;
    crate::mgmt::megaraid::flush_iscsi();
    Ok(())
}

fn begin(op: Op) -> Result<(), &'static str> {
    with_iscsi(|sh| {
        if sh.job.busy() {
            return Err("busy");
        }
        if !sh.cfg.portal_ready() {
            return Err("unconfigured");
        }
        sh.job = Job::idle();
        sh.job.op = op;
        sh.job.phase = Phase::Path0;
        sh.scsi = Scsi::idle();
        Ok(())
    })
}

pub fn start_discover() -> Result<(), &'static str> {
    if with_iscsi(|sh| session_held(sh)) {
        return Err("logged_in");
    }
    begin(Op::Discover)?;
    audit("IscsiDiscover", "");
    Ok(())
}

pub fn start_login() -> Result<(), &'static str> {
    if with_iscsi(|sh| sh.cfg.target_len == 0) {
        return Err("badiqn");
    }
    begin(Op::Login)?;
    audit("IscsiLogin", "");
    Ok(())
}

pub fn start_logout() -> Result<(), &'static str> {
    with_iscsi(|sh| {
        if sh.job.busy() {
            return Err("busy");
        }
        sh.job = Job::idle();
        sh.job.op = Op::Logout;
        sh.job.phase = Phase::LogoutSend;
        sh.job.logout_path = 0;
        Ok(())
    })?;
    audit("IscsiLogout", "");
    Ok(())
}

pub fn start_probe() -> Result<(), &'static str> {
    begin(Op::Probe)?;
    with_iscsi(|sh| {
        sh.job.phase = Phase::NopSend;
        sh.job.probe_path = 0;
    });
    Ok(())
}

pub fn start_rw_read(lba: u64, count: usize) -> Result<(), &'static str> {
    if count == 0 || count > RW_MAX || count % 512 != 0 {
        return Err("badlen");
    }
    if !with_iscsi(|sh| sh.lun.ready) {
        return Err("nologin");
    }
    begin(Op::RwRead)?;
    with_iscsi(|sh| {
        sh.job.rw_lba = lba;
        sh.job.rw_len = count;
        sh.job.phase = Phase::Scsi;
        sh.job.bytes_total = count as u64;
    });
    Ok(())
}

pub fn start_rw_write(lba: u64, data: &[u8]) -> Result<(), &'static str> {
    if data.is_empty() || data.len() > RW_MAX || data.len() % 512 != 0 {
        return Err("badlen");
    }
    if !with_iscsi(|sh| sh.lun.ready) {
        return Err("nologin");
    }
    begin(Op::RwWrite)?;
    rw_data()[..data.len()].copy_from_slice(data);
    with_iscsi(|sh| {
        sh.job.rw_lba = lba;
        sh.job.rw_len = data.len();
        sh.job.phase = Phase::Scsi;
        sh.job.bytes_total = data.len() as u64;
    });
    Ok(())
}

fn xfer_disk_ok(disk_off: u64, lun_lba: u64) -> Result<u64, &'static str> {
    if disk_off == 0 {
        return Err("nodisk");
    }
    let bytes = crate::mgmt::disk_store::disk_size(disk_off).ok_or("nodisk")?;
    if bytes == 0 || bytes % 512 != 0 {
        return Err("nodisk");
    }
    if let Some(why) = disk_guard(disk_off) {
        return Err(why);
    }
    let (ready, last) = with_iscsi(|sh| (sh.lun.ready, sh.lun.last_lba));
    if !ready {
        return Err("nologin");
    }
    let blocks = bytes / 512;
    let end = lun_lba.checked_add(blocks).ok_or("badlba")?;
    if end > last.saturating_add(1) {
        return Err("badlba");
    }
    Ok(bytes)
}

pub fn start_export(disk_off: u64, lun_lba: u64) -> Result<(), &'static str> {
    let bytes = xfer_disk_ok(disk_off, lun_lba)?;
    begin(Op::Export)?;
    STREAM_HASH.reset();
    with_iscsi(|sh| {
        sh.job.disk_off = disk_off;
        sh.job.lun_lba = lun_lba;
        sh.job.bytes_total = bytes;
        sh.job.phase = Phase::Stream;
    });
    audit("IscsiExport", "");
    Ok(())
}

pub fn start_import(disk_off: u64, lun_lba: u64) -> Result<(), &'static str> {
    if crate::mgmt::disk_store::is_template(disk_off) {
        return Err("template");
    }
    let bytes = xfer_disk_ok(disk_off, lun_lba)?;
    begin(Op::Import)?;
    STREAM_HASH.reset();
    with_iscsi(|sh| {
        sh.job.disk_off = disk_off;
        sh.job.lun_lba = lun_lba;
        sh.job.bytes_total = bytes;
        sh.job.phase = Phase::Stream;
    });
    audit("IscsiImport", "");
    Ok(())
}

/// Non-blocking I/O for one MPIO path. Callers hold no ISCSI_LOCK.
pub trait IscsiIo {
    fn connect(&mut self, path: u8, ip: [u8; 4], port: u16) -> Result<(), &'static str>;
    fn is_up(&self, path: u8) -> bool;
    fn send(&mut self, path: u8, data: &[u8]) -> Result<usize, &'static str>;
    fn recv(&mut self, path: u8, buf: &mut [u8]) -> Result<usize, &'static str>;
    fn peer_closed(&self, path: u8) -> bool;
    fn abort(&mut self, path: u8);
    fn close(&mut self, path: u8);
    fn read_disk(&mut self, spare_off: u64, at: u64, buf: &mut [u8]) -> bool;
    fn write_disk(&mut self, spare_off: u64, at: u64, buf: &[u8]) -> bool;
    fn now_ms(&self) -> u64;
}

/// Firmware PERC read. Host tests inject their own.
pub fn perc_read_slice(spare_off: u64, at: u64, buf: &mut [u8]) -> bool {
    crate::mgmt::backup::perc_read_slice(spare_off, at, buf)
}

/// Firmware PERC bulk write. Host and QEMU return false.
pub fn perc_write_slice(spare_off: u64, at: u64, buf: &[u8]) -> bool {
    if buf.is_empty() || buf.len() % 512 != 0 || spare_off % 512 != 0 || at % 512 != 0 {
        return false;
    }
    let Some(abs) = spare_off.checked_add(at) else {
        return false;
    };
    let lba = abs / 512;
    if lba == 0 {
        return false;
    }
    crate::mgmt::megaraid::perc_spare_write_bulk(lba, buf)
}

fn path_ip_port(path: u8) -> ([u8; 4], u16) {
    with_iscsi(|sh| {
        if path == 0 {
            (sh.cfg.path0_ip, sh.cfg.path0_port)
        } else {
            (sh.cfg.path1_ip, sh.cfg.path1_port)
        }
    })
}

fn mark_path(path: u8, health: Health, err: &str) {
    with_iscsi(|sh| {
        let p = &mut sh.paths[path as usize];
        p.health = health;
        if !err.is_empty() {
            put_err(&mut p.last_err, err);
            p.cmds_err = p.cmds_err.saturating_add(1);
        }
        p.login = LoginStep::Idle;
        p.tx_len = 0;
        p.tx_off = 0;
        p.rx_len = 0;
        p.armed = false;
    });
}

fn queue_tx(path: u8, n: usize) {
    with_iscsi(|sh| {
        let p = &mut sh.paths[path as usize];
        p.tx_len = n;
        p.tx_off = 0;
        p.rx_len = 0;
    });
}

fn send_queued(io: &mut impl IscsiIo, path: u8) -> Result<bool, &'static str> {
    let (off, len) = with_iscsi(|sh| {
        let p = &sh.paths[path as usize];
        (p.tx_off, p.tx_len)
    });
    if off >= len {
        return Ok(true);
    }
    let buf = tx_buf(path);
    match io.send(path, &buf[off..len]) {
        Ok(0) => Ok(false),
        Ok(n) => {
            with_iscsi(|sh| {
                sh.paths[path as usize].tx_off = sh.paths[path as usize].tx_off.saturating_add(n);
                sh.paths[path as usize].last_progress_ms = io.now_ms();
            });
            Ok(with_iscsi(|sh| {
                sh.paths[path as usize].tx_off >= sh.paths[path as usize].tx_len
            }))
        }
        Err(e) => Err(e),
    }
}

fn recv_pdu(io: &mut impl IscsiIo, path: u8) -> Result<bool, &'static str> {
    let have = with_iscsi(|sh| sh.paths[path as usize].rx_len);
    let buf = rx_buf(path);
    if have < wire::BHS_LEN {
        let n = io.recv(path, &mut buf[have..wire::BHS_LEN])?;
        if n == 0 {
            return Ok(false);
        }
        with_iscsi(|sh| {
            sh.paths[path as usize].rx_len += n;
            sh.paths[path as usize].last_progress_ms = io.now_ms();
        });
        return Ok(false);
    }
    let mut bhs = [0u8; 48];
    bhs.copy_from_slice(&buf[..48]);
    let Some(wire_len) = wire::pdu_wire_len(&bhs) else {
        return Err("pdu");
    };
    if wire_len > RX_ASM {
        return Err("pdu");
    }
    let have = with_iscsi(|sh| sh.paths[path as usize].rx_len);
    if have < wire_len {
        let n = io.recv(path, &mut buf[have..wire_len])?;
        if n == 0 {
            return Ok(false);
        }
        with_iscsi(|sh| {
            sh.paths[path as usize].rx_len += n;
            sh.paths[path as usize].last_progress_ms = io.now_ms();
        });
    }
    Ok(with_iscsi(|sh| sh.paths[path as usize].rx_len >= wire_len))
}

fn take_rx(path: u8) -> (usize, usize) {
    let rx_len = with_iscsi(|sh| sh.paths[path as usize].rx_len);
    let buf = rx_buf(path);
    let dlen = wire::data_len(&buf[..48]).unwrap_or(0);
    (rx_len, dlen)
}

fn note_stat(path: u8, stat_sn: u32) {
    with_iscsi(|sh| {
        sh.paths[path as usize].exp_stat = stat_sn.wrapping_add(1);
    });
}

fn next_itt(path: u8) -> u32 {
    with_iscsi(|sh| {
        let p = &mut sh.paths[path as usize];
        let itt = p.itt;
        p.itt = p.itt.wrapping_add(1);
        if p.itt == 0 {
            p.itt = 1;
        }
        itt
    })
}

fn build_security(path: u8, discovery: bool) -> Result<(), &'static str> {
    let (cfg, itt, cmd, exp, isid, tsih, cid) = with_iscsi(|sh| {
        let p = &sh.paths[path as usize];
        (
            sh.cfg.clone(),
            p.itt,
            p.cmd_sn,
            p.exp_stat,
            p.isid,
            p.tsih,
            p.cid,
        )
    });
    let text = text_buf();
    let chap = cfg.has_chap();
    let target = if discovery {
        None
    } else {
        Some(cfg.target_bytes())
    };
    let n = wire::login_security_keys(cfg.initiator_bytes(), target, discovery, chap, text)
        .ok_or("text")?;
    // Stay in security when CHAP is required so the handshake can finish.
    let transit = !chap;
    let nsg = if chap {
        wire::STAGE_SECURITY
    } else if discovery {
        wire::STAGE_FULL
    } else {
        wire::STAGE_OPERATIONAL
    };
    let out = tx_buf(path);
    let wire_n = wire::build_login_req(
        transit,
        wire::STAGE_SECURITY,
        nsg,
        &isid,
        tsih,
        itt,
        cid,
        cmd,
        exp,
        &text[..n],
        out,
    )
    .ok_or("pdu")?;
    queue_tx(path, wire_n);
    Ok(())
}

fn build_chap_a(path: u8) -> Result<(), &'static str> {
    let (itt, cmd, exp, isid, tsih, cid) = with_iscsi(|sh| {
        let p = &sh.paths[path as usize];
        (p.itt, p.cmd_sn, p.exp_stat, p.isid, p.tsih, p.cid)
    });
    let text = text_buf();
    let mut n = 0usize;
    if !wire::put_kv(text, &mut n, b"CHAP_A", b"5") {
        return Err("text");
    }
    let out = tx_buf(path);
    let wire_n = wire::build_login_req(
        false,
        wire::STAGE_SECURITY,
        wire::STAGE_SECURITY,
        &isid,
        tsih,
        itt,
        cid,
        cmd,
        exp,
        &text[..n],
        out,
    )
    .ok_or("pdu")?;
    queue_tx(path, wire_n);
    Ok(())
}

fn build_chap_r(path: u8) -> Result<(), &'static str> {
    let (cfg, itt, cmd, exp, isid, tsih, cid, id) = with_iscsi(|sh| {
        let p = &sh.paths[path as usize];
        (
            sh.cfg.clone(),
            p.itt,
            p.cmd_sn,
            p.exp_stat,
            p.isid,
            p.tsih,
            p.cid,
            p.chap_id,
        )
    });
    let chal_len = with_iscsi(|_| {
        // challenge length stored in first two bytes of TEXT? keep a side length
        0usize
    });
    let _ = chal_len;
    let clen = CHAL_LEN.load(Ordering::Acquire) as usize;
    let digest = wire::chap_md5(id, cfg.chap_secret_bytes(), &chal_buf()[..clen]);
    let mut hex = [0u8; 32];
    wire::hex_encode(&digest, &mut hex);
    let text = text_buf();
    let mut n = 0usize;
    if !wire::put_kv(text, &mut n, b"CHAP_N", cfg.chap_user_bytes()) {
        return Err("text");
    }
    let mut rval = [0u8; 34];
    rval[0] = b'0';
    rval[1] = b'x';
    rval[2..34].copy_from_slice(&hex);
    if !wire::put_kv(text, &mut n, b"CHAP_R", &rval) {
        return Err("text");
    }
    let out = tx_buf(path);
    let wire_n = wire::build_login_req(
        true,
        wire::STAGE_SECURITY,
        wire::STAGE_OPERATIONAL,
        &isid,
        tsih,
        itt,
        cid,
        cmd,
        exp,
        &text[..n],
        out,
    )
    .ok_or("pdu")?;
    queue_tx(path, wire_n);
    Ok(())
}

static CHAL_LEN: core::sync::atomic::AtomicU16 = core::sync::atomic::AtomicU16::new(0);

fn build_oper(path: u8) -> Result<(), &'static str> {
    let (itt, cmd, exp, isid, tsih, cid, discovery) = with_iscsi(|sh| {
        let p = &sh.paths[path as usize];
        (
            p.itt,
            p.cmd_sn,
            p.exp_stat,
            p.isid,
            p.tsih,
            p.cid,
            p.discovery,
        )
    });
    let text = text_buf();
    let n = if discovery {
        wire::login_discovery_oper_keys(text).ok_or("text")?
    } else {
        wire::login_oper_keys(text).ok_or("text")?
    };
    let out = tx_buf(path);
    let wire_n = wire::build_login_req(
        true,
        wire::STAGE_OPERATIONAL,
        wire::STAGE_FULL,
        &isid,
        tsih,
        itt,
        cid,
        cmd,
        exp,
        &text[..n],
        out,
    )
    .ok_or("pdu")?;
    queue_tx(path, wire_n);
    Ok(())
}

fn handle_login_rsp(path: u8, expect: LoginStep) -> Result<LoginStep, &'static str> {
    let (_, dlen) = take_rx(path);
    let buf = rx_buf(path);
    let mut bhs = [0u8; 48];
    bhs.copy_from_slice(&buf[..48]);
    let rsp = wire::parse_login_rsp(&bhs).ok_or("login")?;
    if rsp.status == wire::LOGIN_AUTH_FAIL {
        return Err("auth");
    }
    if rsp.status != wire::LOGIN_OK {
        return Err("login");
    }
    note_stat(path, rsp.stat_sn);
    with_iscsi(|sh| {
        sh.paths[path as usize].tsih = rsp.tsih;
        sh.paths[path as usize].max_cmd = rsp.max_cmd;
        if rsp.exp_cmd != 0 {
            sh.paths[path as usize].cmd_sn = rsp.exp_cmd;
        }
    });
    let data = &rx_buf(path)[48..48 + dlen];
    let chap_req = with_iscsi(|sh| sh.cfg.has_chap());
    if wire::chap_downgrade(chap_req, data) {
        return Err("chap");
    }
    match expect {
        LoginStep::SecRecv => {
            if chap_req {
                if let Some(a) = wire::find_kv(data, b"CHAP_A") {
                    if a != b"5" {
                        return Err("chap");
                    }
                }
                if wire::find_kv(data, b"CHAP_C").is_some() {
                    parse_challenge(path, data)?;
                    Ok(LoginStep::ChapRSend)
                } else {
                    Ok(LoginStep::ChapASend)
                }
            } else if rsp.transit && rsp.nsg == wire::STAGE_FULL {
                finish_login(path, &rsp);
                Ok(LoginStep::Idle)
            } else {
                Ok(LoginStep::OperSend)
            }
        }
        LoginStep::ChapARecv => {
            parse_challenge(path, data)?;
            Ok(LoginStep::ChapRSend)
        }
        LoginStep::ChapRRecv => {
            if !rsp.transit {
                return Err("chap");
            }
            if rsp.nsg == wire::STAGE_FULL || rsp.csg == wire::STAGE_FULL {
                finish_login(path, &rsp);
                Ok(LoginStep::Idle)
            } else {
                Ok(LoginStep::OperSend)
            }
        }
        LoginStep::OperRecv | LoginStep::OperConfirmRecv => {
            if rsp.transit && rsp.nsg == wire::STAGE_FULL {
                finish_login(path, &rsp);
                Ok(LoginStep::Idle)
            } else if !rsp.transit {
                let rounds = with_iscsi(|sh| {
                    let p = &mut sh.paths[path as usize];
                    p.oper_rounds = p.oper_rounds.saturating_add(1);
                    p.oper_rounds
                });
                if rounds > 4 {
                    Err("login")
                } else {
                    Ok(LoginStep::OperConfirmSend)
                }
            } else {
                Err("login")
            }
        }
        _ => Err("login"),
    }
}

fn parse_challenge(path: u8, data: &[u8]) -> Result<(), &'static str> {
    let id_txt = wire::find_kv(data, b"CHAP_I").ok_or("chap")?;
    let mut id = 0u16;
    if id_txt.is_empty() {
        return Err("chap");
    }
    for &c in id_txt {
        if !c.is_ascii_digit() {
            return Err("chap");
        }
        id = id * 10 + u16::from(c - b'0');
        if id > 255 {
            return Err("chap");
        }
    }
    let chal = wire::find_kv(data, b"CHAP_C").ok_or("chap")?;
    let n = wire::parse_chap_challenge(chal, chal_buf()).ok_or("chap")?;
    CHAL_LEN.store(n as u16, Ordering::Release);
    with_iscsi(|sh| sh.paths[path as usize].chap_id = id as u8);
    Ok(())
}

fn finish_login(path: u8, rsp: &wire::LoginRsp) {
    with_iscsi(|sh| {
        let p = &mut sh.paths[path as usize];
        p.health = Health::Ready;
        p.login = LoginStep::Idle;
        p.tsih = rsp.tsih;
        p.exp_stat = rsp.stat_sn.wrapping_add(1);
        p.max_cmd = rsp.max_cmd.max(1);
        p.cmds_ok = p.cmds_ok.saturating_add(1);
        put_err(&mut p.last_err, "");
    });
}

fn pick_path() -> Option<u8> {
    with_iscsi(|sh| {
        let ready = |i: u8| sh.paths[i as usize].health == Health::Ready;
        if sh.cfg.mpio_policy == POLICY_RR {
            for k in 0..2 {
                let i = (sh.rr_next + k) % 2;
                if i == 1 && !sh.cfg.dual() {
                    continue;
                }
                if ready(i) {
                    sh.rr_next = (i + 1) % 2;
                    sh.active_path = i;
                    return Some(i);
                }
            }
            None
        } else if ready(sh.active_path) {
            Some(sh.active_path)
        } else if ready(0) {
            sh.active_path = 0;
            Some(0)
        } else if sh.cfg.dual() && ready(1) {
            sh.active_path = 1;
            Some(1)
        } else {
            None
        }
    })
}

fn other_ready(path: u8) -> Option<u8> {
    with_iscsi(|sh| {
        let o = 1 - path;
        if o == 1 && !sh.cfg.dual() {
            return None;
        }
        (sh.paths[o as usize].health == Health::Ready).then_some(o)
    })
}

fn start_scsi(path: u8, read: bool, write: bool, exp: u32, cdb: [u8; 16]) {
    with_iscsi(|sh| {
        sh.scsi = Scsi::idle();
        sh.scsi.step = ScsiStep::SendCmd;
        sh.scsi.path = path;
        sh.scsi.read = read;
        sh.scsi.write = write;
        sh.scsi.exp_len = exp;
        sh.scsi.cdb = cdb;
        sh.job.phase = Phase::Scsi;
        sh.job.path = path;
    });
}

fn scsi_send_cmd(path: u8) -> Result<(), &'static str> {
    let (itt, cmd, exp_stat, lun, scsi) = with_iscsi(|sh| {
        let p = &sh.paths[path as usize];
        (p.itt, p.cmd_sn, p.exp_stat, sh.cfg.lun, sh.scsi)
    });
    let _ = itt;
    let itt = next_itt(path);
    with_iscsi(|sh| {
        sh.scsi.itt = itt;
        sh.paths[path as usize].cmd_sn = sh.paths[path as usize].cmd_sn.wrapping_add(1);
    });
    let out = tx_buf(path);
    let n = wire::build_scsi_cmd(
        scsi.read,
        scsi.write,
        lun,
        itt,
        scsi.exp_len,
        cmd,
        exp_stat,
        &scsi.cdb,
        out,
    )
    .ok_or("pdu")?;
    queue_tx(path, n);
    with_iscsi(|sh| sh.scsi.step = ScsiStep::Wait);
    Ok(())
}

fn scsi_on_pdu(path: u8) -> Result<bool, &'static str> {
    let (_, dlen) = take_rx(path);
    let buf = rx_buf(path);
    let mut bhs = [0u8; 48];
    bhs.copy_from_slice(&buf[..48]);
    match wire::opcode(&bhs) {
        wire::OP_DATA_IN => {
            let di = wire::parse_data_in(&bhs).ok_or("scsi")?;
            if di.itt != with_iscsi(|sh| sh.scsi.itt) {
                return Err("scsi");
            }
            note_stat(path, di.stat_sn);
            let off = di.offset as usize;
            let (got, exp) = with_iscsi(|sh| (sh.scsi.got, sh.scsi.exp_len as usize));
            if off != got || off.saturating_add(dlen) > exp || off.saturating_add(dlen) > SCSI_CAP {
                return Err("scsi");
            }
            scsi_buf()[off..off + dlen].copy_from_slice(&rx_buf(path)[48..48 + dlen]);
            let mut check = false;
            with_iscsi(|sh| {
                sh.scsi.got = off + dlen;
                if di.status_bit {
                    sh.scsi.status = di.status;
                    sh.scsi.step = ScsiStep::Done;
                    let flags_bad = bhs[1] & 0x06 != 0 || di.residual != 0;
                    let cdb0 = sh.scsi.cdb[0];
                    let exact = matches!(
                        cdb0,
                        wire::SCSI_READ10
                            | wire::SCSI_READ16
                            | wire::SCSI_READ_CAP10
                            | wire::SCSI_READ_CAP16
                    );
                    let short = if sh.scsi.exp_len == 0 {
                        false
                    } else if exact {
                        sh.scsi.got != sh.scsi.exp_len as usize
                    } else if cdb0 == wire::SCSI_INQUIRY {
                        sh.scsi.got < 32
                    } else {
                        false
                    };
                    if di.status == 0 && !flags_bad && !short {
                        sh.paths[path as usize].cmds_ok =
                            sh.paths[path as usize].cmds_ok.saturating_add(1);
                    } else {
                        sh.paths[path as usize].cmds_err =
                            sh.paths[path as usize].cmds_err.saturating_add(1);
                        check = true;
                    }
                }
            });
            if check {
                return Err("scsi");
            }
            Ok(with_iscsi(|sh| sh.scsi.step == ScsiStep::Done))
        }
        wire::OP_R2T => {
            let r = wire::parse_r2t(&bhs).ok_or("scsi")?;
            if r.itt != with_iscsi(|sh| sh.scsi.itt) {
                return Err("scsi");
            }
            let exp = with_iscsi(|sh| sh.scsi.exp_len);
            if r.want == 0
                || r.offset
                    .checked_add(r.want)
                    .map(|end| end > exp)
                    .unwrap_or(true)
            {
                return Err("scsi");
            }
            note_stat(path, r.stat_sn);
            with_iscsi(|sh| {
                sh.scsi.r2t_ttt = r.ttt;
                sh.scsi.r2t_off = r.offset;
                sh.scsi.r2t_want = r.want;
                sh.scsi.r2t_sent = 0;
                sh.scsi.data_sn = 0;
                sh.scsi.step = ScsiStep::SendData;
            });
            Ok(false)
        }
        wire::OP_SCSI_RSP => {
            let rsp = wire::parse_scsi_rsp(&bhs).ok_or("scsi")?;
            if rsp.itt != with_iscsi(|sh| sh.scsi.itt) {
                return Err("scsi");
            }
            note_stat(path, rsp.stat_sn);
            with_iscsi(|sh| {
                sh.paths[path as usize].max_cmd = rsp.max_cmd;
                sh.scsi.status = rsp.status;
                sh.scsi.step = ScsiStep::Done;
                if rsp.status == 0 && rsp.response == 0 {
                    sh.paths[path as usize].cmds_ok =
                        sh.paths[path as usize].cmds_ok.saturating_add(1);
                } else {
                    sh.paths[path as usize].cmds_err =
                        sh.paths[path as usize].cmds_err.saturating_add(1);
                }
            });
            let cdb0 = with_iscsi(|sh| sh.scsi.cdb[0]);
            let rw = matches!(
                cdb0,
                wire::SCSI_READ10 | wire::SCSI_READ16 | wire::SCSI_WRITE10 | wire::SCSI_WRITE16
            );
            if rsp.status != 0
                || rsp.response != 0
                || (rw && (rsp.flags & 0x06 != 0 || rsp.residual != 0))
            {
                return Err("scsi");
            }
            Ok(true)
        }
        wire::OP_NOP_IN => {
            if let Some((_, _, stat)) = wire::parse_nop_in(&bhs) {
                note_stat(path, stat);
            }
            Ok(false)
        }
        _ => Err("scsi"),
    }
}

fn scsi_send_data(path: u8) -> Result<(), &'static str> {
    let (scsi, lun, exp_stat) =
        with_iscsi(|sh| (sh.scsi, sh.cfg.lun, sh.paths[path as usize].exp_stat));
    let itt = scsi.itt;
    let off = (scsi.r2t_off as usize).saturating_add(scsi.r2t_sent as usize);
    let remain = (scsi.r2t_want.saturating_sub(scsi.r2t_sent)) as usize;
    let exp = scsi.exp_len as usize;
    let want = remain.min(XFER).min(exp.saturating_sub(off));
    if want == 0 {
        return Err("scsi");
    }
    // RFC 7143: F marks the end of this R2T sequence.
    let last = want == remain;
    let out = tx_buf(path);
    let n = wire::build_data_out(
        last,
        lun,
        itt,
        scsi.r2t_ttt,
        scsi.data_sn,
        scsi.r2t_off.saturating_add(scsi.r2t_sent),
        exp_stat,
        &scsi_buf()[off..off + want],
        out,
    )
    .ok_or("pdu")?;
    queue_tx(path, n);
    with_iscsi(|sh| {
        sh.scsi.data_sn = sh.scsi.data_sn.wrapping_add(1);
        sh.scsi.r2t_sent = sh.scsi.r2t_sent.saturating_add(want as u32);
        sh.scsi.step = if sh.scsi.r2t_sent >= sh.scsi.r2t_want {
            ScsiStep::Wait
        } else {
            ScsiStep::SendData
        };
    });
    Ok(())
}

fn transport_fail(io: &mut impl IscsiIo, path: u8, err: &str) -> bool {
    io.abort(path);
    mark_path(path, Health::Degraded, err);
    let retry =
        with_iscsi(|sh| !sh.scsi.retry && matches!(sh.job.phase, Phase::Scsi | Phase::Cap16));
    if retry {
        if let Some(o) = other_ready(path) {
            with_iscsi(|sh| {
                sh.failover_count = sh.failover_count.saturating_add(1);
                sh.active_path = o;
                sh.scsi.retry = true;
                sh.scsi.path = o;
                sh.scsi.step = ScsiStep::SendCmd;
                sh.scsi.got = 0;
                sh.job.path = o;
                sh.job.last_progress_ms = io.now_ms();
            });
            return true;
        }
    }
    false
}

/// One bounded initiator step. Idle when no op is active and no login is live.
pub fn tick_iscsi(io: &mut impl IscsiIo) {
    let busy =
        with_iscsi(|sh| sh.job.busy() || sh.paths.iter().any(|p| p.login != LoginStep::Idle));
    if !busy {
        return;
    }
    let now = io.now_ms();
    with_iscsi(|sh| {
        if sh.job.busy() && sh.job.started_ms == 0 {
            sh.job.started_ms = now;
            sh.job.last_progress_ms = now;
        }
    });
    let (started, last) = with_iscsi(|sh| (sh.job.started_ms, sh.job.last_progress_ms));
    if started != 0 && now.saturating_sub(last) > STALL_MS {
        let (op, phase, path0_ready) =
            with_iscsi(|sh| (sh.job.op, sh.job.phase, sh.paths[0].health == Health::Ready));
        if op == Op::Login && phase == Phase::Path1 && path0_ready {
            io.abort(1);
            mark_path(1, Health::Failed, "timeout");
            with_iscsi(|sh| sh.job.last_progress_ms = now);
            start_inquiry();
            return;
        }
        if op == Op::Probe {
            let path = with_iscsi(|sh| sh.job.probe_path.min(1));
            let was_logging_in =
                with_iscsi(|sh| sh.paths[path as usize].health == Health::LoggingIn);
            io.abort(path);
            mark_path(
                path,
                if was_logging_in {
                    Health::Failed
                } else {
                    Health::Degraded
                },
                "timeout",
            );
            with_iscsi(|sh| {
                sh.job.last_progress_ms = now;
                sh.job.probe_path = path + 1;
                sh.job.phase = Phase::NopSend;
            });
            return;
        }
        if op == Op::Logout {
            let path = with_iscsi(|sh| sh.job.logout_path.min(1));
            io.abort(path);
            mark_path(path, Health::Disconnected, "");
            with_iscsi(|sh| {
                sh.job.last_progress_ms = now;
                sh.job.logout_path = path + 1;
                sh.job.phase = Phase::LogoutSend;
            });
            return;
        }
        let path = with_iscsi(|sh| sh.job.path);
        if transport_fail(io, path, "timeout") {
            return;
        }
        io.abort(0);
        io.abort(1);
        finish_op(false, "timeout");
        return;
    }

    for _ in 0..8 {
        if !with_iscsi(|sh| sh.job.busy()) {
            return;
        }
        let before = with_iscsi(|sh| {
            (
                sh.job.phase,
                sh.job.bytes_done,
                sh.scsi.step,
                sh.paths[0].rx_len,
                sh.paths[0].tx_off,
                sh.paths[1].rx_len,
                sh.paths[1].tx_off,
                sh.paths[0].login,
                sh.paths[1].login,
            )
        });
        let op = with_iscsi(|sh| sh.job.op);
        match op {
            Op::Idle => return,
            Op::Discover => tick_discover(io),
            Op::Login => tick_login(io),
            Op::Logout => tick_logout(io),
            Op::Probe => tick_probe(io),
            Op::RwRead | Op::RwWrite => tick_rw(io),
            Op::Export | Op::Import => tick_stream(io),
        }
        let after = with_iscsi(|sh| {
            (
                sh.job.phase,
                sh.job.bytes_done,
                sh.scsi.step,
                sh.paths[0].rx_len,
                sh.paths[0].tx_off,
                sh.paths[1].rx_len,
                sh.paths[1].tx_off,
                sh.paths[0].login,
                sh.paths[1].login,
            )
        });
        if before == after {
            return;
        }
    }
}

fn drive_login(io: &mut impl IscsiIo, path: u8, discovery: bool) -> Result<bool, &'static str> {
    let step = with_iscsi(|sh| sh.paths[path as usize].login);
    let (ip, port) = path_ip_port(path);
    match step {
        LoginStep::Idle => Ok(with_iscsi(|sh| {
            sh.paths[path as usize].health == Health::Ready
        })),
        LoginStep::Connect => {
            let armed = with_iscsi(|sh| sh.paths[path as usize].armed);
            if !armed {
                io.connect(path, ip, port)?;
                with_iscsi(|sh| {
                    sh.paths[path as usize].armed = true;
                    sh.paths[path as usize].health = Health::LoggingIn;
                    sh.paths[path as usize].discovery = discovery;
                    sh.paths[path as usize].last_progress_ms = io.now_ms();
                });
            }
            if io.is_up(path) {
                with_iscsi(|sh| sh.paths[path as usize].login = LoginStep::SecSend);
            } else if io.peer_closed(path) {
                return Err("connect");
            }
            Ok(false)
        }
        LoginStep::SecSend => {
            build_security(path, discovery)?;
            with_iscsi(|sh| sh.paths[path as usize].login = LoginStep::SecRecv);
            Ok(false)
        }
        LoginStep::ChapASend => {
            build_chap_a(path)?;
            with_iscsi(|sh| sh.paths[path as usize].login = LoginStep::ChapARecv);
            Ok(false)
        }
        LoginStep::ChapRSend => {
            build_chap_r(path)?;
            with_iscsi(|sh| sh.paths[path as usize].login = LoginStep::ChapRRecv);
            Ok(false)
        }
        LoginStep::OperSend => {
            build_oper(path)?;
            with_iscsi(|sh| sh.paths[path as usize].login = LoginStep::OperRecv);
            Ok(false)
        }
        LoginStep::OperConfirmSend => {
            build_oper_confirm(path)?;
            with_iscsi(|sh| sh.paths[path as usize].login = LoginStep::OperConfirmRecv);
            Ok(false)
        }
        LoginStep::SecRecv
        | LoginStep::ChapARecv
        | LoginStep::ChapRRecv
        | LoginStep::OperRecv
        | LoginStep::OperConfirmRecv => {
            if !send_queued(io, path)? {
                return Ok(false);
            }
            if !io.is_up(path) && io.peer_closed(path) {
                return Err("reset");
            }
            if !recv_pdu(io, path)? {
                return Ok(false);
            }
            let next = handle_login_rsp(path, step)?;
            with_iscsi(|sh| {
                sh.paths[path as usize].login = next;
                sh.paths[path as usize].rx_len = 0;
                sh.job.last_progress_ms = io.now_ms();
            });
            Ok(next == LoginStep::Idle
                && with_iscsi(|sh| sh.paths[path as usize].health == Health::Ready))
        }
    }
}

fn arm_login(path: u8, discovery: bool) {
    with_iscsi(|sh| {
        let p = &mut sh.paths[path as usize];
        p.login = LoginStep::Connect;
        p.discovery = discovery;
        p.health = Health::LoggingIn;
        p.armed = false;
        p.tsih = 0;
        p.tx_len = 0;
        p.rx_len = 0;
        p.cmd_sn = 1;
        p.exp_stat = 0;
        p.oper_rounds = 0;
    });
}

fn build_oper_confirm(path: u8) -> Result<(), &'static str> {
    let (itt, cmd, exp, isid, tsih, cid) = with_iscsi(|sh| {
        let p = &sh.paths[path as usize];
        (p.itt, p.cmd_sn, p.exp_stat, p.isid, p.tsih, p.cid)
    });
    let out = tx_buf(path);
    let wire_n = wire::build_login_req(
        true,
        wire::STAGE_OPERATIONAL,
        wire::STAGE_FULL,
        &isid,
        tsih,
        itt,
        cid,
        cmd,
        exp,
        &[],
        out,
    )
    .ok_or("pdu")?;
    queue_tx(path, wire_n);
    Ok(())
}

fn dead_peer(io: &impl IscsiIo, path: u8) -> bool {
    !io.is_up(path) && io.peer_closed(path)
}

fn tick_discover(io: &mut impl IscsiIo) {
    with_iscsi(|sh| sh.job.path = 0);
    let phase = with_iscsi(|sh| sh.job.phase);
    match phase {
        Phase::Path0 => {
            if with_iscsi(|sh| sh.paths[0].login == LoginStep::Idle)
                && with_iscsi(|sh| sh.paths[0].health != Health::Ready)
            {
                arm_login(0, true);
            }
            match drive_login(io, 0, true) {
                Ok(true) => with_iscsi(|sh| sh.job.phase = Phase::TextSend),
                Ok(false) => {}
                Err(e) => {
                    io.abort(0);
                    mark_path(0, Health::Disconnected, e);
                    finish_op(false, e);
                }
            }
        }
        Phase::TextSend => {
            let (cmd, exp, lun) = with_iscsi(|sh| {
                let p = &sh.paths[0];
                (p.cmd_sn, p.exp_stat, sh.cfg.lun)
            });
            let itt = next_itt(0);
            let mut payload = [0u8; 16];
            let key = b"SendTargets=All\0";
            payload[..key.len()].copy_from_slice(key);
            let out = tx_buf(0);
            if let Some(n) = wire::build_text_req(itt, cmd, exp, lun, &payload[..key.len()], out) {
                queue_tx(0, n);
                with_iscsi(|sh| sh.job.phase = Phase::TextRecv);
            } else {
                finish_op(false, "pdu");
            }
        }
        Phase::TextRecv => {
            match send_queued(io, 0) {
                Ok(false) => return,
                Err(e) => {
                    finish_op(false, e);
                    return;
                }
                Ok(true) => {}
            }
            match recv_pdu(io, 0) {
                Ok(false) => {
                    if dead_peer(io, 0) {
                        io.abort(0);
                        mark_path(0, Health::Disconnected, "reset");
                        finish_op(false, "reset");
                    }
                    return;
                }
                Err(e) => {
                    io.abort(0);
                    mark_path(0, Health::Disconnected, e);
                    finish_op(false, e);
                    return;
                }
                Ok(true) => {}
            }
            let (_, dlen) = take_rx(0);
            with_iscsi(|sh| {
                let mut tmp = [wire::Target::empty(); wire::TARGET_CAP];
                let n = wire::parse_send_targets(&rx_buf(0)[48..48 + dlen], &mut tmp);
                sh.targets = tmp;
                sh.target_n = n as u8;
                sh.job.phase = Phase::LogoutSend;
                sh.job.logout_path = 0;
                sh.paths[0].rx_len = 0;
            });
        }
        Phase::LogoutSend | Phase::LogoutRecv => tick_logout(io),
        _ => {}
    }
}

fn tick_login(io: &mut impl IscsiIo) {
    let phase = with_iscsi(|sh| sh.job.phase);
    match phase {
        Phase::Path0 => {
            with_iscsi(|sh| sh.job.path = 0);
            if with_iscsi(|sh| {
                sh.paths[0].login == LoginStep::Idle && sh.paths[0].health != Health::Ready
            }) {
                arm_login(0, false);
            }
            match drive_login(io, 0, false) {
                Ok(true) => {
                    let dual = with_iscsi(|sh| sh.cfg.dual());
                    with_iscsi(|sh| {
                        sh.job.phase = if dual { Phase::Path1 } else { Phase::Scsi };
                        sh.active_path = 0;
                    });
                    if !dual {
                        start_inquiry();
                    }
                }
                Ok(false) => {}
                Err(e) => {
                    io.abort(0);
                    mark_path(0, Health::Failed, e);
                    finish_op(false, e);
                }
            }
        }
        Phase::Path1 => {
            with_iscsi(|sh| sh.job.path = 1);
            if with_iscsi(|sh| {
                sh.paths[1].login == LoginStep::Idle && sh.paths[1].health != Health::Ready
            }) {
                arm_login(1, false);
            }
            match drive_login(io, 1, false) {
                Ok(true) => {
                    start_inquiry();
                }
                Ok(false) => {}
                Err(e) => {
                    // Path 1 failure leaves path 0 usable.
                    io.abort(1);
                    mark_path(1, Health::Failed, e);
                    start_inquiry();
                }
            }
        }
        Phase::Scsi => tick_login_scsi(io),
        Phase::Cap16 => tick_login_scsi(io),
        _ => {}
    }
}

fn start_inquiry() {
    if let Some(p) = pick_path() {
        start_scsi(p, true, false, 36, wire::cdb_inquiry());
        with_iscsi(|sh| sh.job.phase = Phase::Scsi);
    } else {
        finish_op(false, "nopath");
    }
}

fn tick_login_scsi(io: &mut impl IscsiIo) {
    match drive_scsi(io) {
        Ok(false) => {}
        Err(e) => finish_op(false, e),
        Ok(true) => {
            let cdb0 = with_iscsi(|sh| sh.scsi.cdb[0]);
            if cdb0 == wire::SCSI_INQUIRY {
                if let Some((v, p)) = wire::parse_inquiry(&scsi_buf()[..36.min(scsi_got())]) {
                    with_iscsi(|sh| {
                        sh.lun.vendor = v;
                        sh.lun.product = p;
                    });
                }
                if let Some(p) = pick_path() {
                    start_scsi(p, false, false, 0, wire::cdb_tur());
                }
            } else if cdb0 == wire::SCSI_TUR {
                if let Some(p) = pick_path() {
                    start_scsi(p, true, false, 8, wire::cdb_read_cap10());
                }
            } else if cdb0 == wire::SCSI_READ_CAP10 {
                if let Some((last, block)) = wire::parse_cap10(&scsi_buf()[..8.min(scsi_got())]) {
                    if last == 0xffff_ffff {
                        with_iscsi(|sh| sh.job.phase = Phase::Cap16);
                        if let Some(p) = pick_path() {
                            start_scsi(p, true, false, 32, wire::cdb_read_cap16());
                        }
                    } else {
                        with_iscsi(|sh| {
                            sh.lun.last_lba = u64::from(last);
                            sh.lun.block = block;
                            sh.lun.ready = block == 512;
                        });
                        finish_op(true, "");
                    }
                } else {
                    finish_op(false, "capacity");
                }
            } else if cdb0 == wire::SCSI_READ_CAP16 {
                if let Some((last, block)) = wire::parse_cap16(&scsi_buf()[..12.min(scsi_got())]) {
                    with_iscsi(|sh| {
                        sh.lun.last_lba = last;
                        sh.lun.block = block;
                        sh.lun.ready = block == 512;
                    });
                    finish_op(true, "");
                } else {
                    finish_op(false, "capacity");
                }
            }
        }
    }
}

fn scsi_got() -> usize {
    with_iscsi(|sh| sh.scsi.got)
}

fn drive_scsi(io: &mut impl IscsiIo) -> Result<bool, &'static str> {
    let (step, path) = with_iscsi(|sh| (sh.scsi.step, sh.scsi.path));
    match step {
        ScsiStep::Idle | ScsiStep::Done => Ok(step == ScsiStep::Done),
        ScsiStep::SendCmd => {
            scsi_send_cmd(path)?;
            Ok(false)
        }
        ScsiStep::SendData => {
            scsi_send_data(path)?;
            Ok(false)
        }
        ScsiStep::Wait => {
            match send_queued(io, path) {
                Ok(false) => return Ok(false),
                Err(e) => {
                    if transport_fail(io, path, e) {
                        return Ok(false);
                    }
                    return Err(e);
                }
                Ok(true) => {}
            }
            if !io.is_up(path) && io.peer_closed(path) {
                if transport_fail(io, path, "reset") {
                    return Ok(false);
                }
                return Err("reset");
            }
            match recv_pdu(io, path) {
                Ok(false) => Ok(false),
                Err(e) => {
                    if transport_fail(io, path, e) {
                        Ok(false)
                    } else {
                        Err(e)
                    }
                }
                Ok(true) => {
                    let done = scsi_on_pdu(path)?;
                    with_iscsi(|sh| {
                        sh.paths[path as usize].rx_len = 0;
                        sh.job.last_progress_ms = io.now_ms();
                    });
                    Ok(done)
                }
            }
        }
    }
}

fn tick_rw(io: &mut impl IscsiIo) {
    let started = with_iscsi(|sh| sh.scsi.step != ScsiStep::Idle);
    if !started {
        let (op, lba, len) = with_iscsi(|sh| (sh.job.op, sh.job.rw_lba, sh.job.rw_len));
        let Some(path) = pick_path() else {
            finish_op(false, "nopath");
            return;
        };
        let blocks = (len / 512) as u16;
        if op == Op::RwRead {
            start_scsi(path, true, false, len as u32, wire::cdb_read(lba, blocks));
        } else {
            scsi_buf()[..len].copy_from_slice(&rw_data()[..len]);
            start_scsi(path, false, true, len as u32, wire::cdb_write(lba, blocks));
        }
        return;
    }
    match drive_scsi(io) {
        Ok(false) => {}
        Err(e) => finish_op(false, e),
        Ok(true) => {
            let (op, len, path) = with_iscsi(|sh| (sh.job.op, sh.job.rw_len, sh.scsi.path));
            if op == Op::RwRead {
                if with_iscsi(|sh| sh.scsi.got) != len {
                    finish_op(false, "scsi");
                    return;
                }
                rw_data()[..len].copy_from_slice(&scsi_buf()[..len]);
            }
            let mut hasher = Sha256Stream::new();
            hasher.update(&rw_data()[..len]);
            let sha = hasher.finalize();
            with_iscsi(|sh| {
                sh.last_sha256 = sha;
                sh.rw_path = path;
                sh.rw_len = len;
            });
            finish_op(true, "");
        }
    }
}

fn tick_stream(io: &mut impl IscsiIo) {
    let scsi_live =
        with_iscsi(|sh| sh.scsi.step != ScsiStep::Idle && sh.scsi.step != ScsiStep::Done);
    if scsi_live {
        match drive_scsi(io) {
            Ok(false) => return,
            Err(e) => {
                finish_op(false, e);
                return;
            }
            Ok(true) => {
                let (op, done, total, disk_off, sync_sent) = with_iscsi(|sh| {
                    (
                        sh.job.op,
                        sh.job.bytes_done,
                        sh.job.bytes_total,
                        sh.job.disk_off,
                        sh.job.sync_sent,
                    )
                });
                if done >= total && sync_sent {
                    let sha = hash_stream_placeholder();
                    with_iscsi(|sh| sh.last_sha256 = sha);
                    finish_op(true, "");
                    return;
                }
                let chunk = ((total - done) as usize).min(XFER);
                if op == Op::Import && with_iscsi(|sh| sh.scsi.got) != chunk {
                    finish_op(false, "scsi");
                    return;
                }
                STREAM_HASH.update(&scsi_buf()[..chunk]);
                if op == Op::Import {
                    // ISCSI_LOCK is not held. PercLock lives inside write_disk.
                    if !io.write_disk(disk_off, done, &scsi_buf()[..chunk]) {
                        finish_op(false, "write");
                        return;
                    }
                }
                with_iscsi(|sh| {
                    sh.job.bytes_done = sh.job.bytes_done.saturating_add(chunk as u64);
                    sh.scsi = Scsi::idle();
                });
            }
        }
    }
    let (op, done, total, disk_off, lun_lba) = with_iscsi(|sh| {
        (
            sh.job.op,
            sh.job.bytes_done,
            sh.job.bytes_total,
            sh.job.disk_off,
            sh.job.lun_lba,
        )
    });
    if done >= total {
        if op == Op::Export && !with_iscsi(|sh| sh.job.sync_sent) {
            if let Some(p) = pick_path() {
                with_iscsi(|sh| sh.job.sync_sent = true);
                start_scsi(p, false, false, 0, wire::cdb_sync10());
                return;
            }
        }
        let sha = hash_stream_placeholder();
        with_iscsi(|sh| sh.last_sha256 = sha);
        finish_op(true, "");
        return;
    }
    if with_iscsi(|sh| sh.scsi.step != ScsiStep::Idle) {
        return;
    }
    let chunk = ((total - done) as usize).min(XFER);
    let chunk = chunk - (chunk % 512);
    if chunk == 0 {
        finish_op(false, "short");
        return;
    }
    if op == Op::Export {
        // ISCSI_LOCK is not held. PercLock lives inside read_disk.
        if !io.read_disk(disk_off, done, &mut scsi_buf()[..chunk]) {
            finish_op(false, "read");
            return;
        }
    }
    let Some(path) = pick_path() else {
        finish_op(false, "nopath");
        return;
    };
    let lba = lun_lba + done / 512;
    let blocks = (chunk / 512) as u16;
    if op == Op::Export {
        start_scsi(
            path,
            false,
            true,
            chunk as u32,
            wire::cdb_write(lba, blocks),
        );
    } else {
        start_scsi(path, true, false, chunk as u32, wire::cdb_read(lba, blocks));
    }
}

fn hash_stream_placeholder() -> [u8; 32] {
    STREAM_HASH.finish()
}

// Incremental SHA-256 for export/import. Updated outside ISCSI_LOCK after
// each 512-byte-aligned chunk. Host tests are single-threaded.
struct HashHold(UnsafeCell<Sha256Stream>);
unsafe impl Sync for HashHold {}
static STREAM_HASH: HashHold = HashHold(UnsafeCell::new(Sha256Stream::new()));
impl HashHold {
    fn reset(&self) {
        unsafe {
            *self.0.get() = Sha256Stream::new();
        }
    }
    fn update(&self, data: &[u8]) {
        unsafe {
            (*self.0.get()).update(data);
        }
    }
    fn finish(&self) -> [u8; 32] {
        unsafe { (*self.0.get()).finalize() }
    }
}

fn tick_logout(io: &mut impl IscsiIo) {
    let path = with_iscsi(|sh| sh.job.logout_path);
    with_iscsi(|sh| sh.job.path = path.min(1));
    if path > 1 {
        for i in 0..2u8 {
            io.close(i);
            mark_path(i, Health::Disconnected, "");
        }
        with_iscsi(|sh| sh.lun.ready = false);
        finish_op(true, "");
        return;
    }
    let ready = with_iscsi(|sh| {
        sh.paths[path as usize].health == Health::Ready
            || sh.paths[path as usize].health == Health::Degraded
    });
    if !ready {
        with_iscsi(|sh| sh.job.logout_path = path + 1);
        return;
    }
    let phase = with_iscsi(|sh| sh.job.phase);
    if phase == Phase::LogoutSend || phase == Phase::TextRecv || phase == Phase::Path0 {
        let (cmd, exp, cid) = with_iscsi(|sh| {
            let p = &sh.paths[path as usize];
            (p.cmd_sn, p.exp_stat, p.cid)
        });
        let itt = next_itt(path);
        let out = tx_buf(path);
        if let Some(n) = wire::build_logout_req(itt, cmd, exp, cid, out) {
            queue_tx(path, n);
            with_iscsi(|sh| sh.job.phase = Phase::LogoutRecv);
        }
        return;
    }
    match send_queued(io, path) {
        Ok(false) => return,
        Err(_) => {
            io.abort(path);
            mark_path(path, Health::Disconnected, "");
            with_iscsi(|sh| sh.job.logout_path = path + 1);
            with_iscsi(|sh| sh.job.phase = Phase::LogoutSend);
            return;
        }
        Ok(true) => {}
    }
    match recv_pdu(io, path) {
        Ok(false) => {
            if dead_peer(io, path) {
                io.abort(path);
                mark_path(path, Health::Disconnected, "");
                with_iscsi(|sh| {
                    sh.job.logout_path = path + 1;
                    sh.job.phase = Phase::LogoutSend;
                });
            }
        }
        Err(_) | Ok(true) => {
            io.close(path);
            mark_path(path, Health::Disconnected, "");
            with_iscsi(|sh| {
                sh.job.logout_path = path + 1;
                sh.job.phase = Phase::LogoutSend;
                sh.paths[path as usize].rx_len = 0;
            });
        }
    }
}

fn tick_probe(io: &mut impl IscsiIo) {
    let path = with_iscsi(|sh| sh.job.probe_path);
    with_iscsi(|sh| sh.job.path = path.min(1));
    let dual = with_iscsi(|sh| sh.cfg.dual());
    if path > 1 || (path == 1 && !dual) {
        finish_op(true, "");
        return;
    }
    let health = with_iscsi(|sh| sh.paths[path as usize].health);
    if matches!(
        health,
        Health::Degraded | Health::Failed | Health::Disconnected | Health::LoggingIn
    ) {
        if health != Health::Disconnected || with_iscsi(|sh| sh.lun.ready) {
            if with_iscsi(|sh| sh.paths[path as usize].login == LoginStep::Idle) {
                arm_login(path, false);
            }
            match drive_login(io, path, false) {
                Ok(true) => with_iscsi(|sh| sh.job.probe_path = path + 1),
                Ok(false) => {}
                Err(_) => {
                    io.abort(path);
                    mark_path(path, Health::Failed, "probe");
                    with_iscsi(|sh| sh.job.probe_path = path + 1);
                }
            }
            return;
        }
        with_iscsi(|sh| sh.job.probe_path = path + 1);
        return;
    }
    if health != Health::Ready {
        with_iscsi(|sh| sh.job.probe_path = path + 1);
        return;
    }
    let phase = with_iscsi(|sh| sh.job.phase);
    if phase != Phase::NopRecv {
        let (cmd, exp, lun) = with_iscsi(|sh| {
            let p = &sh.paths[path as usize];
            (p.cmd_sn, p.exp_stat, sh.cfg.lun)
        });
        let itt = next_itt(path);
        let out = tx_buf(path);
        if let Some(n) = wire::build_nop_out(itt, wire::TTT_NONE, cmd, exp, lun, out) {
            queue_tx(path, n);
            with_iscsi(|sh| sh.job.phase = Phase::NopRecv);
        }
        return;
    }
    match send_queued(io, path) {
        Ok(false) => return,
        Err(e) => {
            mark_path(path, Health::Degraded, e);
            with_iscsi(|sh| {
                sh.job.probe_path = path + 1;
                sh.job.phase = Phase::NopSend;
            });
            return;
        }
        Ok(true) => {}
    }
    match recv_pdu(io, path) {
        Ok(false) => {
            if dead_peer(io, path) {
                mark_path(path, Health::Degraded, "reset");
                with_iscsi(|sh| {
                    sh.job.probe_path = path + 1;
                    sh.job.phase = Phase::NopSend;
                });
            }
        }
        Err(e) => {
            mark_path(path, Health::Degraded, e);
            with_iscsi(|sh| {
                sh.job.probe_path = path + 1;
                sh.job.phase = Phase::NopSend;
            });
        }
        Ok(true) => {
            let buf = rx_buf(path);
            if let Some((_, _, stat)) = wire::parse_nop_in(&buf[..48]) {
                note_stat(path, stat);
            }
            with_iscsi(|sh| {
                sh.paths[path as usize].cmds_ok = sh.paths[path as usize].cmds_ok.saturating_add(1);
                sh.paths[path as usize].rx_len = 0;
                sh.job.probe_path = path + 1;
                sh.job.phase = Phase::NopSend;
            });
        }
    }
}

// ---- JSON / REST ----------------------------------------------------------

struct JsonBuf<'a> {
    b: &'a mut [u8],
    n: usize,
    fit: bool,
}

impl<'a> JsonBuf<'a> {
    fn new(b: &'a mut [u8]) -> Self {
        Self { b, n: 0, fit: true }
    }
    fn done(&self) -> usize {
        if self.fit {
            self.n
        } else {
            0
        }
    }
    fn s(&mut self, t: &str) {
        let end = self.n + t.len();
        if end > self.b.len() {
            self.fit = false;
            return;
        }
        self.b[self.n..end].copy_from_slice(t.as_bytes());
        self.n = end;
    }
    fn u(&mut self, v: u64) {
        let mut tmp = [0u8; 20];
        self.s(crate::boot::raynu_f_flag::fmt_dec(v, &mut tmp));
    }
    fn bytes(&mut self, t: &[u8]) {
        if let Ok(s) = core::str::from_utf8(t) {
            self.s(s);
        }
    }
}

impl Write for JsonBuf<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.s(s);
        if self.fit {
            Ok(())
        } else {
            Err(core::fmt::Error)
        }
    }
}

fn json_escape(w: &mut JsonBuf<'_>, raw: &[u8]) {
    for &c in raw {
        match c {
            b'"' => w.s("\\\""),
            b'\\' => w.s("\\\\"),
            0x20..=0x7e => {
                let b = [c];
                w.bytes(&b);
            }
            _ => {}
        }
    }
}

fn trim_ascii(b: &[u8]) -> &[u8] {
    let mut s = 0;
    let mut e = b.len();
    while s < e && b[s] == b' ' {
        s += 1;
    }
    while e > s && b[e - 1] == b' ' {
        e -= 1;
    }
    &b[s..e]
}

pub fn status_json(out: &mut [u8]) -> usize {
    let snap = with_iscsi(|sh| {
        (
            sh.cfg.clone(),
            sh.paths[0],
            sh.paths[1],
            sh.job.busy(),
            sh.lun,
            sh.active_path,
            sh.failover_count,
            sh.last_sha256,
            sh.last_err,
            sh.last_ok,
            sh.rw_path,
            sh.rw_len,
            sh.job.op,
        )
    });
    let (cfg, p0, p1, busy, lun, active, fo, sha, last_err, last_ok, rw_path, rw_len, op) = snap;
    let mut w = JsonBuf::new(out);
    w.s("{\"ok\":true,\"enabled\":");
    w.s(if cfg.enabled { "true" } else { "false" });
    w.s(",\"target_iqn\":\"");
    w.bytes(cfg.target_bytes());
    w.s("\",\"initiator_iqn\":\"");
    w.bytes(cfg.initiator_bytes());
    w.s("\",\"lun\":");
    w.u(u64::from(cfg.lun));
    w.s(",\"mpio_policy\":\"");
    w.s(if cfg.mpio_policy == POLICY_RR {
        "round_robin"
    } else {
        "failover"
    });
    w.s("\",\"path0_ip\":\"");
    let _ = write!(
        w,
        "{}.{}.{}.{}",
        cfg.path0_ip[0], cfg.path0_ip[1], cfg.path0_ip[2], cfg.path0_ip[3]
    );
    w.s("\",\"path0_port\":");
    w.u(u64::from(cfg.path0_port));
    w.s(",\"path1_ip\":\"");
    let _ = write!(
        w,
        "{}.{}.{}.{}",
        cfg.path1_ip[0], cfg.path1_ip[1], cfg.path1_ip[2], cfg.path1_ip[3]
    );
    w.s("\",\"path1_port\":");
    w.u(u64::from(cfg.path1_port));
    w.s(",\"chap_user\":\"");
    json_escape(&mut w, cfg.chap_user_bytes());
    w.s("\",\"has_chap\":");
    w.s(if cfg.has_chap() { "true" } else { "false" });
    w.s(",\"busy\":");
    w.s(if busy { "true" } else { "false" });
    w.s(",\"logged_in\":");
    w.s(if lun.ready { "true" } else { "false" });
    w.s(",\"vendor\":\"");
    json_escape(&mut w, trim_ascii(&lun.vendor));
    w.s("\",\"product\":\"");
    json_escape(&mut w, trim_ascii(&lun.product));
    w.s("\",\"capacity\":");
    let cap = if lun.block == 0 {
        0
    } else {
        lun.last_lba
            .saturating_add(1)
            .saturating_mul(u64::from(lun.block))
    };
    w.u(cap);
    w.s(",\"block_size\":");
    w.u(u64::from(lun.block));
    w.s(",\"active_path\":");
    w.u(u64::from(active));
    w.s(",\"failover_count\":");
    w.u(u64::from(fo));
    w.s(",\"path0\":{\"state\":\"");
    w.s(p0.health.as_str());
    w.s("\",\"cmds_ok\":");
    w.u(u64::from(p0.cmds_ok));
    w.s(",\"cmds_err\":");
    w.u(u64::from(p0.cmds_err));
    w.s("},\"path1\":{\"state\":\"");
    w.s(p1.health.as_str());
    w.s("\",\"cmds_ok\":");
    w.u(u64::from(p1.cmds_ok));
    w.s(",\"cmds_err\":");
    w.u(u64::from(p1.cmds_err));
    w.s("},\"targets\":[");
    with_iscsi(|sh| {
        for i in 0..usize::from(sh.target_n) {
            if i > 0 {
                w.s(",");
            }
            w.s("{\"name\":\"");
            json_escape(
                &mut w,
                &sh.targets[i].name[..usize::from(sh.targets[i].name_len)],
            );
            w.s("\",\"ip\":\"");
            let ip = sh.targets[i].ip;
            let _ = write!(w, "{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]);
            w.s("\",\"port\":");
            w.u(u64::from(sh.targets[i].port));
            w.s("}");
        }
    });
    w.s("],\"last_sha256\":\"");
    let mut hex = [0u8; 64];
    hex32(&sha, &mut hex);
    w.s(core::str::from_utf8(&hex).unwrap_or(""));
    w.s("\",\"last_err\":\"");
    w.s(err_str(&last_err));
    w.s("\",\"last_ok\":");
    w.s(if last_ok { "true" } else { "false" });
    w.s(",\"path_used\":");
    w.u(u64::from(rw_path));
    if matches!(op, Op::Idle) && rw_len > 0 && last_ok {
        w.s(",\"data_b64\":\"");
        let tmp = b64_buf();
        if let Some(n) = crate::mgmt::guest_addr::base64_encode(&rw_data()[..rw_len], tmp) {
            w.bytes(&tmp[..n]);
        }
        w.s("\"");
    }
    w.s("}");
    w.done()
}

struct Json<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Json<'a> {
    fn ws(&mut self) {
        while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn eat(&mut self, c: u8) -> bool {
        self.ws();
        if self.b.get(self.i) == Some(&c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn need(&mut self, c: u8) -> Result<(), &'static str> {
        if self.eat(c) {
            Ok(())
        } else {
            Err("badjson")
        }
    }
    fn string(&mut self) -> Result<&'a [u8], &'static str> {
        self.need(b'"')?;
        let start = self.i;
        while let Some(&c) = self.b.get(self.i) {
            if c == b'"' {
                self.i += 1;
                return Ok(&self.b[start..self.i - 1]);
            }
            if c == b'\\' || c < 0x20 {
                break;
            }
            self.i += 1;
        }
        Err("badjson")
    }
    fn u64(&mut self) -> Result<u64, &'static str> {
        self.ws();
        let start = self.i;
        let mut v = 0u64;
        while let Some(&c) = self.b.get(self.i) {
            if !c.is_ascii_digit() {
                break;
            }
            v = v
                .checked_mul(10)
                .and_then(|n| n.checked_add(u64::from(c - b'0')))
                .ok_or("badjson")?;
            self.i += 1;
        }
        if self.i == start {
            return Err("badjson");
        }
        Ok(v)
    }
    fn bool(&mut self) -> Result<bool, &'static str> {
        self.ws();
        if self.b[self.i..].starts_with(b"true") {
            self.i += 4;
            Ok(true)
        } else if self.b[self.i..].starts_with(b"false") {
            self.i += 5;
            Ok(false)
        } else {
            Err("badjson")
        }
    }
}

fn b64_decode(text: &[u8], out: &mut [u8]) -> Option<usize> {
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    if text.is_empty() || text.len() % 4 != 0 {
        return None;
    }
    let mut n = 0usize;
    let mut i = 0usize;
    while i < text.len() {
        let (c, cpad) = if text[i + 2] == b'=' {
            (0, true)
        } else {
            (val(text[i + 2])?, false)
        };
        let (d, dpad) = if text[i + 3] == b'=' {
            (0, true)
        } else {
            (val(text[i + 3])?, false)
        };
        if cpad && !dpad {
            return None;
        }
        if (cpad || dpad) && i + 4 != text.len() {
            return None;
        }
        if text[i] == b'=' || text[i + 1] == b'=' {
            return None;
        }
        let a = val(text[i])?;
        let b = val(text[i + 1])?;
        let v = ((a as u32) << 18) | ((b as u32) << 12) | ((c as u32) << 6) | (d as u32);
        if n >= out.len() {
            return None;
        }
        out[n] = (v >> 16) as u8;
        n += 1;
        if !cpad {
            if n >= out.len() {
                return None;
            }
            out[n] = (v >> 8) as u8;
            n += 1;
        }
        if !dpad {
            if n >= out.len() {
                return None;
            }
            out[n] = v as u8;
            n += 1;
        }
        i += 4;
    }
    Some(n)
}

#[derive(Debug, PartialEq, Eq)]
pub enum IscsiHttp {
    NotMine,
    Unauthorized,
    BadMethod,
    Ready { status: u16, len: usize },
}

pub fn json_bytes() -> &'static [u8] {
    json_buf()
}

fn refused(status: u16, why: &str) -> IscsiHttp {
    let buf = json_buf();
    let mut w = JsonBuf::new(buf);
    w.s("{\"ok\":false,\"reason\":\"");
    w.s(why);
    w.s("\"}");
    IscsiHttp::Ready {
        status,
        len: w.done(),
    }
}

fn status_for(why: &str) -> u16 {
    match why {
        "nodisk" => 404,
        "busy" | "running" | "cloning" | "snapshotting" | "thin" | "backing_up" | "iscsi_busy"
        | "nfs_busy" | "template" | "logged_in" => 409,
        _ => 400,
    }
}

fn ready_status(status: u16) -> IscsiHttp {
    let n = status_json(json_buf());
    IscsiHttp::Ready { status, len: n }
}

/// REST for `/perc/iscsi` and its POST children.
pub fn iscsi_rest(
    method: crate::mgmt::api::RestMethod,
    path: &str,
    authed: bool,
    body: &str,
) -> IscsiHttp {
    use crate::mgmt::api::RestMethod;
    let mine = matches!(
        path,
        GET_PATH
            | CONFIG_PATH
            | DISCOVER_PATH
            | LOGIN_PATH
            | LOGOUT_PATH
            | PROBE_PATH
            | RW_PATH
            | EXPORT_PATH
            | IMPORT_PATH
    );
    if !mine {
        return IscsiHttp::NotMine;
    }
    if !authed {
        return IscsiHttp::Unauthorized;
    }
    match (method, path) {
        (RestMethod::Get, GET_PATH) => ready_status(200),
        (RestMethod::Post, CONFIG_PATH) => match parse_and_save(body) {
            Ok(()) => ready_status(200),
            Err(why) => refused(status_for(why), why),
        },
        (RestMethod::Post, DISCOVER_PATH) => match start_discover() {
            Ok(()) => ready_status(200),
            Err(why) => refused(status_for(why), why),
        },
        (RestMethod::Post, LOGIN_PATH) => match start_login() {
            Ok(()) => ready_status(200),
            Err(why) => refused(status_for(why), why),
        },
        (RestMethod::Post, LOGOUT_PATH) => match start_logout() {
            Ok(()) => ready_status(200),
            Err(why) => refused(status_for(why), why),
        },
        (RestMethod::Post, PROBE_PATH) => match start_probe() {
            Ok(()) => ready_status(200),
            Err(why) => refused(status_for(why), why),
        },
        (RestMethod::Post, RW_PATH) => match parse_rw(body) {
            Ok(()) => ready_status(200),
            Err(why) => refused(status_for(why), why),
        },
        (RestMethod::Post, EXPORT_PATH) => match parse_xfer(body, true) {
            Ok(()) => ready_status(200),
            Err(why) => refused(status_for(why), why),
        },
        (RestMethod::Post, IMPORT_PATH) => match parse_xfer(body, false) {
            Ok(()) => ready_status(200),
            Err(why) => refused(status_for(why), why),
        },
        _ => IscsiHttp::BadMethod,
    }
}

fn parse_and_save(body: &str) -> Result<(), &'static str> {
    if body.len() > BODY_MAX {
        return Err("badjson");
    }
    let mut j = Json {
        b: body.as_bytes(),
        i: 0,
    };
    let mut enabled = None;
    let mut target = None;
    let mut initiator = None;
    let mut lun = None;
    let mut policy = None;
    let mut p0 = None;
    let mut p0p = None;
    let mut p1 = None;
    let mut p1p = None;
    let mut user = None;
    let mut secret = None;
    j.need(b'{')?;
    if !j.eat(b'}') {
        loop {
            let key = j.string()?;
            j.need(b':')?;
            match key {
                b"enabled" if enabled.is_none() => enabled = Some(j.bool()?),
                b"target_iqn" if target.is_none() => target = Some(j.string()?),
                b"initiator_iqn" if initiator.is_none() => initiator = Some(j.string()?),
                b"lun" if lun.is_none() => {
                    let v = j.u64()?;
                    if v > 65535 {
                        return Err("badlun");
                    }
                    lun = Some(v as u16);
                }
                b"mpio_policy" if policy.is_none() => {
                    j.ws();
                    if j.b[j.i..].starts_with(b"\"failover\"") {
                        j.i += 10;
                        policy = Some(POLICY_FAILOVER);
                    } else if j.b[j.i..].starts_with(b"\"round_robin\"") {
                        j.i += 13;
                        policy = Some(POLICY_RR);
                    } else {
                        let v = j.u64()?;
                        if v > 1 {
                            return Err("badpolicy");
                        }
                        policy = Some(v as u8);
                    }
                }
                b"path0_ip" if p0.is_none() => {
                    p0 = Some(core::str::from_utf8(j.string()?).map_err(|_| "badip")?)
                }
                b"path0_port" if p0p.is_none() => {
                    let v = j.u64()?;
                    if v == 0 || v > 65535 {
                        return Err("badport");
                    }
                    p0p = Some(v as u16);
                }
                b"path1_ip" if p1.is_none() => {
                    p1 = Some(core::str::from_utf8(j.string()?).map_err(|_| "badip")?)
                }
                b"path1_port" if p1p.is_none() => {
                    let v = j.u64()?;
                    if v > 65535 {
                        return Err("badport");
                    }
                    p1p = Some(v as u16);
                }
                b"chap_user" if user.is_none() => user = Some(j.string()?),
                b"chap_secret" if secret.is_none() => secret = Some(j.string()?),
                _ => return Err("badjson"),
            }
            if j.eat(b'}') {
                break;
            }
            j.need(b',')?;
        }
    }
    j.ws();
    if j.i != j.b.len() {
        return Err("badjson");
    }
    let target = target.ok_or("badiqn")?;
    let init = initiator.unwrap_or(DEFAULT_INITIATOR);
    let ip0 = parse_ipv4(p0.ok_or("badip")?).ok_or("badip")?;
    let port0 = p0p.unwrap_or(DEFAULT_PORT);
    let port1 = p1p.unwrap_or(0);
    let ip1 = if port1 == 0 {
        [0; 4]
    } else {
        parse_ipv4(p1.unwrap_or("")).ok_or("badip")?
    };
    save_config(
        enabled.unwrap_or(true),
        target,
        init,
        lun.unwrap_or(0),
        policy.unwrap_or(POLICY_FAILOVER),
        ip0,
        port0,
        ip1,
        port1,
        user,
        secret,
    )
}

fn parse_rw(body: &str) -> Result<(), &'static str> {
    if body.len() > BODY_MAX {
        return Err("badjson");
    }
    let mut j = Json {
        b: body.as_bytes(),
        i: 0,
    };
    let mut op = None;
    let mut lba = None;
    let mut count = None;
    let mut data = None;
    j.need(b'{')?;
    if !j.eat(b'}') {
        loop {
            let key = j.string()?;
            j.need(b':')?;
            match key {
                b"op" if op.is_none() => op = Some(j.string()?),
                b"lba" if lba.is_none() => lba = Some(j.u64()?),
                b"count" if count.is_none() => count = Some(j.u64()?),
                b"data_b64" if data.is_none() => data = Some(j.string()?),
                _ => return Err("badjson"),
            }
            if j.eat(b'}') {
                break;
            }
            j.need(b',')?;
        }
    }
    j.ws();
    if j.i != j.b.len() {
        return Err("badjson");
    }
    let lba = lba.ok_or("badlba")?;
    match op.ok_or("badjson")? {
        b"read" => {
            let n = count.unwrap_or(512) as usize;
            start_rw_read(lba, n)
        }
        b"write" => {
            let raw = data.ok_or("baddata")?;
            let n = b64_decode(raw, rw_scratch()).ok_or("baddata")?;
            start_rw_write(lba, &rw_scratch()[..n])
        }
        _ => Err("badjson"),
    }
}

fn parse_xfer(body: &str, export: bool) -> Result<(), &'static str> {
    if body.len() > BODY_MAX {
        return Err("badjson");
    }
    let mut j = Json {
        b: body.as_bytes(),
        i: 0,
    };
    let mut off = None;
    let mut lun_lba = None;
    j.need(b'{')?;
    if !j.eat(b'}') {
        loop {
            let key = j.string()?;
            j.need(b':')?;
            match key {
                b"disk_off" if off.is_none() => off = Some(j.u64()?),
                b"lun_lba" if lun_lba.is_none() => lun_lba = Some(j.u64()?),
                _ => return Err("badjson"),
            }
            if j.eat(b'}') {
                break;
            }
            j.need(b',')?;
        }
    }
    j.ws();
    if j.i != j.b.len() {
        return Err("badjson");
    }
    let lun_lba = lun_lba.unwrap_or(0);
    let off = off.ok_or("nodisk")?;
    if export {
        start_export(off, lun_lba)
    } else {
        start_import(off, lun_lba)
    }
}

#[cfg(test)]
#[path = "iscsi_store_test.rs"]
mod iscsi_store_test;
