//! C19 NFSv3 datastore: persist a NAS target and run one RPC op at a time.
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests. Host/CI never print an iron marker.
//!
//! One 512-byte sector six below the cloud-init seeds holds the mount
//! config. RPC, slice, and RW buffers live in `.bss`. `NFS_LOCK` is a leaf.

use core::cell::UnsafeCell;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

use crate::mgmt::nfs_wire::{self, DirEnt, FHSIZE3, LIST_MAX, NAME_MAX, RECORD_CAP};

pub const MAGIC: &[u8; 8] = b"RAYNUNFS";
const VERSION: u8 = 1;
const CHECK_OFF: usize = 508;
pub const EXPORT_MAX: usize = 96;
pub const ERR_MAX: usize = 48;
pub const SLICE: usize = 8 * 1024;
pub const RW_MAX: usize = 4096;
const STALL_MS: u64 = 30_000;

pub const GET_PATH: &str = "/perc/nfs";
pub const CONFIG_PATH: &str = "/perc/nfs/config";
pub const MOUNT_PATH: &str = "/perc/nfs/mount";
pub const UNMOUNT_PATH: &str = "/perc/nfs/unmount";
pub const REFRESH_PATH: &str = "/perc/nfs/refresh";
pub const CREATE_PATH: &str = "/perc/nfs/files/create";
pub const DELETE_PATH: &str = "/perc/nfs/files/delete";
pub const RW_PATH: &str = "/perc/nfs/files/rw";
pub const EXPORT_PATH: &str = "/perc/nfs/export-disk";
pub const IMPORT_PATH: &str = "/perc/nfs/import-disk";
pub const BODY_MAX: usize = 8192;
pub const JSON_CAP: usize = 768;
pub const LIST_CAP: usize = 12 * 1024;

/// LBA of the NFS sector: six below the seed sectors, strictly below
/// C15 `backup_lba` (`seed_lba - 5`), inside the high metadata reserve,
/// never LBA 0, and strictly above the firmware header.
pub fn nfs_lba(spare_bytes: u64) -> Option<u64> {
    let lba = crate::mgmt::cloud_init::seed_lba(spare_bytes)?.checked_sub(6)?;
    let last = crate::mgmt::megaraid::spare_last_lba(spare_bytes)?;
    let floor = last
        .checked_add(1)?
        .checked_sub(crate::mgmt::megaraid::HIGH_META_RESERVE / 512)?;
    let header = crate::mgmt::fw_update::fw_map(spare_bytes)?.header_lba;
    let backup = crate::mgmt::backup::backup_lba(spare_bytes)?;
    (lba > 0 && lba >= floor && header < lba && lba < backup).then_some(lba)
}

fn checksum(bytes: &[u8]) -> u32 {
    crate::raynu_f::tables::crc32(bytes)
}

#[derive(Clone)]
pub struct Config {
    pub enabled: bool,
    pub host: [u8; 4],
    pub nfs_port: u16,
    pub mount_port: u16,
    pub uid: u32,
    pub gid: u32,
    pub export_len: u8,
    pub export: [u8; EXPORT_MAX],
}

impl Config {
    pub const fn empty() -> Self {
        Self {
            enabled: false,
            host: [0; 4],
            nfs_port: 0,
            mount_port: 0,
            uid: 0,
            gid: 0,
            export_len: 0,
            export: [0; EXPORT_MAX],
        }
    }

    pub fn export_bytes(&self) -> &[u8] {
        &self.export[..usize::from(self.export_len)]
    }

    pub fn ready(&self) -> bool {
        self.host != [0; 4] && self.export_len > 0 && export_ok(self.export_bytes())
    }
}

/// Export path: starts with `/`, printable ASCII, no whitespace, `"`, `\`,
/// or control characters.
pub fn export_ok(path: &[u8]) -> bool {
    if path.is_empty() || path.len() > EXPORT_MAX || path[0] != b'/' {
        return false;
    }
    path.iter()
        .all(|&c| (0x21..=0x7e).contains(&c) && c != b'"' && c != b'\\')
}

/// Single-segment filename: 1..=64 printable ASCII, no `/`, `..`, quotes,
/// backslash, or whitespace.
pub fn name_ok(name: &[u8]) -> bool {
    if name.is_empty() || name.len() > NAME_MAX {
        return false;
    }
    if name == b"." || name == b".." || name.windows(2).any(|w| w == b"..") {
        return false;
    }
    name.iter()
        .all(|&c| (0x21..=0x7e).contains(&c) && c != b'/' && c != b'"' && c != b'\\')
}

pub fn parse_ipv4(s: &str) -> Option<[u8; 4]> {
    crate::mgmt::backup::parse_ipv4(s)
}

pub fn encode(cfg: &Config, buf: &mut [u8; 512]) -> bool {
    if cfg.export_len > 0 && !export_ok(cfg.export_bytes()) {
        return false;
    }
    buf.fill(0);
    buf[..8].copy_from_slice(MAGIC);
    buf[8] = VERSION;
    buf[9] = u8::from(cfg.enabled);
    buf[10..14].copy_from_slice(&cfg.host);
    buf[14..16].copy_from_slice(&cfg.nfs_port.to_le_bytes());
    buf[16..18].copy_from_slice(&cfg.mount_port.to_le_bytes());
    buf[18..22].copy_from_slice(&cfg.uid.to_le_bytes());
    buf[22..26].copy_from_slice(&cfg.gid.to_le_bytes());
    buf[26] = cfg.export_len;
    buf[32..32 + EXPORT_MAX].copy_from_slice(&cfg.export);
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
    if buf[9] > 1 {
        return None;
    }
    let mut cfg = Config::empty();
    cfg.enabled = buf[9] == 1;
    cfg.host.copy_from_slice(&buf[10..14]);
    cfg.nfs_port = u16::from_le_bytes(buf[14..16].try_into().ok()?);
    cfg.mount_port = u16::from_le_bytes(buf[16..18].try_into().ok()?);
    cfg.uid = u32::from_le_bytes(buf[18..22].try_into().ok()?);
    cfg.gid = u32::from_le_bytes(buf[22..26].try_into().ok()?);
    cfg.export_len = buf[26];
    if usize::from(cfg.export_len) > EXPORT_MAX {
        return None;
    }
    cfg.export.copy_from_slice(&buf[32..32 + EXPORT_MAX]);
    if cfg.export[usize::from(cfg.export_len)..]
        .iter()
        .any(|&b| b != 0)
    {
        return None;
    }
    if cfg.export_len > 0 && !export_ok(cfg.export_bytes()) {
        return None;
    }
    Some(cfg)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Idle,
    Mount,
    Unmount,
    Refresh,
    Create,
    Delete,
    RwRead,
    RwWrite,
    Export,
    Import,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Idle,
    Connect,
    Send,
    Recv,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rpc {
    None,
    PmapMount,
    PmapNfs,
    MountMnt,
    MountUmnt,
    Fsstat,
    Readdir,
    Lookup,
    Getattr,
    Create,
    Remove,
    Write,
    Read,
    Commit,
}

struct Job {
    op: Op,
    step: Step,
    rpc: Rpc,
    port: u16,
    xid: u32,
    tx_len: usize,
    tx_off: usize,
    rx_len: usize,
    started_ms: u64,
    last_progress_ms: u64,
    connect_armed: bool,
    name: [u8; NAME_MAX],
    name_len: u8,
    fh: [u8; FHSIZE3],
    fh_len: u8,
    disk_off: u64,
    disk_bytes: u64,
    done_bytes: u64,
    file_off: u64,
    slice_len: usize,
    rw_len: usize,
    cookie: u64,
    cookieverf: [u8; 8],
    hasher: Option<Sha256>,
}

impl Job {
    const fn idle() -> Self {
        Self {
            op: Op::Idle,
            step: Step::Idle,
            rpc: Rpc::None,
            port: 0,
            xid: 1,
            tx_len: 0,
            tx_off: 0,
            rx_len: 0,
            started_ms: 0,
            last_progress_ms: 0,
            connect_armed: false,
            name: [0; NAME_MAX],
            name_len: 0,
            fh: [0; FHSIZE3],
            fh_len: 0,
            disk_off: 0,
            disk_bytes: 0,
            done_bytes: 0,
            file_off: 0,
            slice_len: 0,
            rw_len: 0,
            cookie: 0,
            cookieverf: [0; 8],
            hasher: None,
        }
    }

    fn running(&self) -> bool {
        self.op != Op::Idle
    }

    fn name_bytes(&self) -> &[u8] {
        &self.name[..usize::from(self.name_len)]
    }

    fn fh_bytes(&self) -> &[u8] {
        &self.fh[..usize::from(self.fh_len)]
    }
}

struct Mounted {
    on: bool,
    root: [u8; FHSIZE3],
    root_len: u8,
    nfs_port: u16,
    mount_port: u16,
    tbytes: u64,
    fbytes: u64,
    abytes: u64,
    files: [DirEnt; LIST_MAX],
    file_n: usize,
}

impl Mounted {
    const fn empty() -> Self {
        Self {
            on: false,
            root: [0; FHSIZE3],
            root_len: 0,
            nfs_port: 0,
            mount_port: 0,
            tbytes: 0,
            fbytes: 0,
            abytes: 0,
            files: [DirEnt::empty(); LIST_MAX],
            file_n: 0,
        }
    }

    fn root_bytes(&self) -> &[u8] {
        &self.root[..usize::from(self.root_len)]
    }
}

struct Last {
    ok: bool,
    err: [u8; ERR_MAX],
    sha: [u8; 32],
    bytes: u64,
    rw_ready: bool,
    rw_write: bool,
    rw_name: [u8; NAME_MAX],
    rw_name_len: u8,
    rw_len: usize,
}

impl Last {
    const fn empty() -> Self {
        Self {
            ok: false,
            err: [0; ERR_MAX],
            sha: [0; 32],
            bytes: 0,
            rw_ready: false,
            rw_write: false,
            rw_name: [0; NAME_MAX],
            rw_name_len: 0,
            rw_len: 0,
        }
    }
}

struct Shared {
    cfg: Config,
    mnt: Mounted,
    job: Job,
    last: Last,
    gen: u32,
    dirty: bool,
}

struct Cell<T>(UnsafeCell<T>);
// SAFETY: `SHARED` is reached only under `NFS_LOCK`. Large buffers are
// reached only by the core-0 stepper or serialized host tests.
unsafe impl<T> Sync for Cell<T> {}

static NFS_LOCK: AtomicBool = AtomicBool::new(false);
/// Set by `fail()` so the LOM stepper can abort the socket after the job is idle.
static SOCK_ABORT: AtomicBool = AtomicBool::new(false);
static SHARED: Cell<Shared> = Cell(UnsafeCell::new(Shared {
    cfg: Config::empty(),
    mnt: Mounted::empty(),
    job: Job {
        op: Op::Idle,
        step: Step::Idle,
        rpc: Rpc::None,
        port: 0,
        xid: 1,
        tx_len: 0,
        tx_off: 0,
        rx_len: 0,
        started_ms: 0,
        last_progress_ms: 0,
        connect_armed: false,
        name: [0; NAME_MAX],
        name_len: 0,
        fh: [0; FHSIZE3],
        fh_len: 0,
        disk_off: 0,
        disk_bytes: 0,
        done_bytes: 0,
        file_off: 0,
        slice_len: 0,
        rw_len: 0,
        cookie: 0,
        cookieverf: [0; 8],
        hasher: None,
    },
    last: Last::empty(),
    gen: 0,
    dirty: false,
}));
static RPC_TX: Cell<[u8; RECORD_CAP]> = Cell(UnsafeCell::new([0; RECORD_CAP]));
static RPC_RX: Cell<[u8; RECORD_CAP]> = Cell(UnsafeCell::new([0; RECORD_CAP]));
static RPC_ASM: Cell<[u8; RECORD_CAP]> = Cell(UnsafeCell::new([0; RECORD_CAP]));
static RPC_ENC: Cell<[u8; RECORD_CAP]> = Cell(UnsafeCell::new([0; RECORD_CAP]));
static SLICE_BUF: Cell<[u8; SLICE]> = Cell(UnsafeCell::new([0; SLICE]));
static RW_BUF: Cell<[u8; RW_MAX]> = Cell(UnsafeCell::new([0; RW_MAX]));
static DECODE_BUF: Cell<[u8; RW_MAX]> = Cell(UnsafeCell::new([0; RW_MAX]));
static LIST_SCRATCH: Cell<[DirEnt; LIST_MAX]> = Cell(UnsafeCell::new([DirEnt::empty(); LIST_MAX]));

fn with_nfs<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    while NFS_LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    // SAFETY: NFS_LOCK is held, so this is the only live `&mut Shared`.
    let out = unsafe { f(&mut *SHARED.0.get()) };
    NFS_LOCK.store(false, Ordering::Release);
    out
}

fn rpc_tx() -> &'static mut [u8; RECORD_CAP] {
    // SAFETY: only the core-0 stepper or a serialized host test uses this,
    // and never while another RPC buffer borrow is live.
    unsafe { &mut *RPC_TX.0.get() }
}
fn rpc_rx() -> &'static mut [u8; RECORD_CAP] {
    // SAFETY: same exclusive stepper / test ownership as `rpc_tx`.
    unsafe { &mut *RPC_RX.0.get() }
}
fn rpc_asm() -> &'static mut [u8; RECORD_CAP] {
    // SAFETY: same exclusive stepper / test ownership as `rpc_tx`.
    unsafe { &mut *RPC_ASM.0.get() }
}
fn rpc_enc() -> &'static mut [u8; RECORD_CAP] {
    // SAFETY: TX encoding uses this buffer exclusively so RX reassembly in
    // RPC_ASM can keep a live `&[u8]` into the reply body.
    unsafe { &mut *RPC_ENC.0.get() }
}
fn slice_buf() -> &'static mut [u8; SLICE] {
    // SAFETY: same exclusive stepper / test ownership as `rpc_tx`.
    unsafe { &mut *SLICE_BUF.0.get() }
}
fn rw_buf() -> &'static mut [u8; RW_MAX] {
    // SAFETY: same exclusive stepper / test ownership as `rpc_tx`.
    unsafe { &mut *RW_BUF.0.get() }
}
fn decode_buf() -> &'static mut [u8; RW_MAX] {
    // SAFETY: REST decode runs on the same core-0 / serialized-test path.
    unsafe { &mut *DECODE_BUF.0.get() }
}
fn list_scratch() -> &'static mut [DirEnt; LIST_MAX] {
    // SAFETY: READDIR decode runs on the same core-0 / serialized-test path.
    unsafe { &mut *LIST_SCRATCH.0.get() }
}

fn mark_dirty(sh: &mut Shared) {
    sh.gen = sh.gen.wrapping_add(1);
    sh.dirty = true;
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

pub fn restore(sector: &[u8]) -> bool {
    match decode(sector) {
        Some(cfg) => {
            with_nfs(|sh| {
                sh.cfg = cfg;
                sh.mnt = Mounted::empty();
                sh.job = Job::idle();
                sh.last = Last::empty();
                sh.dirty = false;
            });
            true
        }
        None => {
            with_nfs(|sh| {
                sh.cfg = Config::empty();
                sh.mnt = Mounted::empty();
                sh.job = Job::idle();
                sh.last = Last::empty();
                sh.dirty = false;
            });
            false
        }
    }
}

pub fn copy_dirty() -> Option<(u32, [u8; 512])> {
    with_nfs(|sh| {
        if !sh.dirty {
            return None;
        }
        let mut sector = [0u8; 512];
        encode(&sh.cfg, &mut sector).then(|| (sh.gen, sector))
    })
}

pub fn ack_dirty(gen: u32) {
    with_nfs(|sh| {
        if sh.gen == gen {
            sh.dirty = false;
        }
    });
}

pub fn config() -> Config {
    with_nfs(|sh| sh.cfg.clone())
}

pub fn is_running() -> bool {
    with_nfs(|sh| sh.job.running())
}

pub fn is_mounted() -> bool {
    with_nfs(|sh| sh.mnt.on)
}

/// True while export-disk or import-disk is using `off`.
pub fn is_busy_disk(off: u64) -> bool {
    with_nfs(|sh| {
        sh.job.running()
            && matches!(sh.job.op, Op::Export | Op::Import)
            && sh.job.disk_off == off
    })
}

pub fn is_busy(off: u64) -> bool {
    is_busy_disk(off)
}

#[cfg(test)]
pub fn reset_for_test() {
    restore(&[0u8; 512]);
    SOCK_ABORT.store(false, Ordering::Release);
}

#[cfg(test)]
pub fn set_mounted_for_test() {
    with_nfs(|sh| sh.mnt.on = true);
}

/// True when `fail()` asked the LOM stepper to abort the NFS socket.
pub fn take_sock_abort() -> bool {
    SOCK_ABORT.swap(false, Ordering::AcqRel)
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

/// Why a disk cannot be exported or imported right now.
pub fn disk_guard(off: u64) -> Option<&'static str> {
    if off == 0 || crate::mgmt::disk_store::disk_size(off).is_none() {
        return Some("nodisk");
    }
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
    if crate::mgmt::iscsi_store::is_busy_disk(off) {
        return Some("iscsi_busy");
    }
    None
}

pub fn save_config(
    enabled: bool,
    host: [u8; 4],
    nfs_port: u16,
    mount_port: u16,
    uid: u32,
    gid: u32,
    export: &[u8],
) -> Result<(), &'static str> {
    if host == [0; 4] {
        return Err("badip");
    }
    if !export_ok(export) {
        return Err("badexport");
    }
    with_nfs(|sh| {
        if sh.job.running() {
            return Err("busy");
        }
        let target_changed = sh.cfg.host != host
            || sh.cfg.nfs_port != nfs_port
            || sh.cfg.mount_port != mount_port
            || sh.cfg.export_bytes() != export;
        sh.cfg.enabled = enabled;
        sh.cfg.host = host;
        sh.cfg.nfs_port = nfs_port;
        sh.cfg.mount_port = mount_port;
        sh.cfg.uid = uid;
        sh.cfg.gid = gid;
        sh.cfg.export.fill(0);
        sh.cfg.export[..export.len()].copy_from_slice(export);
        sh.cfg.export_len = export.len() as u8;
        if sh.mnt.on && target_changed {
            sh.mnt = Mounted::empty();
        }
        mark_dirty(sh);
        Ok(())
    })?;
    crate::mgmt::megaraid::flush_nfs();
    Ok(())
}

fn begin_op(op: Op) -> Result<(), &'static str> {
    with_nfs(|sh| {
        if sh.job.running() {
            return Err("busy");
        }
        if !sh.cfg.ready() {
            return Err("unconfigured");
        }
        let xid = sh.job.xid.wrapping_add(1).max(1);
        sh.job = Job::idle();
        sh.job.xid = xid;
        sh.job.op = op;
        sh.job.step = Step::Connect;
        sh.last.rw_ready = false;
        Ok(())
    })
}

pub fn start_mount() -> Result<(), &'static str> {
    begin_op(Op::Mount)?;
    with_nfs(|sh| {
        if sh.cfg.mount_port == 0 {
            sh.job.rpc = Rpc::PmapMount;
            sh.job.port = nfs_wire::PMAP_PORT;
        } else {
            sh.job.rpc = Rpc::MountMnt;
            sh.job.port = sh.cfg.mount_port;
            sh.mnt.mount_port = sh.cfg.mount_port;
        }
    });
    audit("NfsMountStarted", "");
    Ok(())
}

pub fn start_unmount() -> Result<(), &'static str> {
    let mounted = with_nfs(|sh| sh.mnt.on || sh.cfg.ready());
    if !mounted {
        return Err("unconfigured");
    }
    begin_op(Op::Unmount)?;
    with_nfs(|sh| {
        let port = if sh.mnt.mount_port != 0 {
            sh.mnt.mount_port
        } else if sh.cfg.mount_port != 0 {
            sh.cfg.mount_port
        } else {
            nfs_wire::PMAP_PORT
        };
        if sh.cfg.mount_port == 0 && sh.mnt.mount_port == 0 {
            sh.job.rpc = Rpc::PmapMount;
            sh.job.port = nfs_wire::PMAP_PORT;
        } else {
            sh.job.rpc = Rpc::MountUmnt;
            sh.job.port = port;
        }
    });
    Ok(())
}

pub fn start_refresh() -> Result<(), &'static str> {
    if !is_mounted() {
        return Err("unmounted");
    }
    begin_op(Op::Refresh)?;
    with_nfs(|sh| {
        sh.job.rpc = Rpc::Fsstat;
        sh.job.port = sh.mnt.nfs_port;
    });
    Ok(())
}

fn set_job_name(name: &[u8]) -> Result<(), &'static str> {
    if !name_ok(name) {
        return Err("badname");
    }
    with_nfs(|sh| {
        sh.job.name.fill(0);
        sh.job.name[..name.len()].copy_from_slice(name);
        sh.job.name_len = name.len() as u8;
    });
    Ok(())
}

pub fn start_create(name: &[u8]) -> Result<(), &'static str> {
    if !is_mounted() {
        return Err("unmounted");
    }
    if !name_ok(name) {
        return Err("badname");
    }
    begin_op(Op::Create)?;
    set_job_name(name)?;
    with_nfs(|sh| {
        sh.job.rpc = Rpc::Create;
        sh.job.port = sh.mnt.nfs_port;
    });
    Ok(())
}

pub fn start_delete(name: &[u8]) -> Result<(), &'static str> {
    if !is_mounted() {
        return Err("unmounted");
    }
    if !name_ok(name) {
        return Err("badname");
    }
    begin_op(Op::Delete)?;
    set_job_name(name)?;
    with_nfs(|sh| {
        sh.job.rpc = Rpc::Remove;
        sh.job.port = sh.mnt.nfs_port;
    });
    Ok(())
}

pub fn start_rw_read(name: &[u8]) -> Result<(), &'static str> {
    if !is_mounted() {
        return Err("unmounted");
    }
    if !name_ok(name) {
        return Err("badname");
    }
    begin_op(Op::RwRead)?;
    set_job_name(name)?;
    with_nfs(|sh| {
        sh.job.rpc = Rpc::Lookup;
        sh.job.port = sh.mnt.nfs_port;
    });
    Ok(())
}

pub fn start_rw_write(name: &[u8], data: &[u8]) -> Result<(), &'static str> {
    if !is_mounted() {
        return Err("unmounted");
    }
    if !name_ok(name) {
        return Err("badname");
    }
    if data.is_empty() || data.len() > RW_MAX {
        return Err("badlen");
    }
    begin_op(Op::RwWrite)?;
    set_job_name(name)?;
    rw_buf()[..data.len()].copy_from_slice(data);
    with_nfs(|sh| {
        sh.job.rw_len = data.len();
        sh.job.rpc = Rpc::Lookup;
        sh.job.port = sh.mnt.nfs_port;
    });
    Ok(())
}

pub fn start_export(name: &[u8], disk_off: u64) -> Result<(), &'static str> {
    if !is_mounted() {
        return Err("unmounted");
    }
    if !name_ok(name) {
        return Err("badname");
    }
    if let Some(why) = disk_guard(disk_off) {
        return Err(why);
    }
    if crate::mgmt::disk_store::is_template(disk_off) {
        return Err("template");
    }
    let bytes = crate::mgmt::disk_store::disk_size(disk_off).ok_or("nodisk")?;
    if bytes == 0 || bytes % 512 != 0 {
        return Err("nodisk");
    }
    begin_op(Op::Export)?;
    set_job_name(name)?;
    with_nfs(|sh| {
        sh.job.disk_off = disk_off;
        sh.job.disk_bytes = bytes;
        sh.job.hasher = Some(Sha256::new());
        sh.job.rpc = Rpc::Create;
        sh.job.port = sh.mnt.nfs_port;
    });
    audit("NfsExportStarted", "");
    Ok(())
}

pub fn start_import(name: &[u8], disk_off: u64) -> Result<(), &'static str> {
    if !is_mounted() {
        return Err("unmounted");
    }
    if !name_ok(name) {
        return Err("badname");
    }
    if let Some(why) = disk_guard(disk_off) {
        return Err(why);
    }
    if crate::mgmt::disk_store::is_template(disk_off) {
        return Err("template");
    }
    let bytes = crate::mgmt::disk_store::disk_size(disk_off).ok_or("nodisk")?;
    begin_op(Op::Import)?;
    set_job_name(name)?;
    with_nfs(|sh| {
        sh.job.disk_off = disk_off;
        sh.job.disk_bytes = bytes;
        sh.job.hasher = Some(Sha256::new());
        sh.job.rpc = Rpc::Lookup;
        sh.job.port = sh.mnt.nfs_port;
    });
    audit("NfsImportStarted", "");
    Ok(())
}

/// Host LOM client used by one NFS poll step. Callers hold no NFS_LOCK.
pub trait NfsIo {
    fn connect(&mut self, ip: [u8; 4], port: u16) -> Result<(), &'static str>;
    fn is_up(&self) -> bool;
    fn send(&mut self, data: &[u8]) -> Result<usize, &'static str>;
    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, &'static str>;
    fn peer_closed(&self) -> bool;
    fn abort(&mut self);
    fn close(&mut self);
    fn read_disk(&mut self, spare_off: u64, at: u64, buf: &mut [u8]) -> bool;
    fn write_disk(&mut self, spare_off: u64, at: u64, buf: &[u8]) -> bool;
    fn now_ms(&self) -> u64;
}

fn finish(io: &mut impl NfsIo, ok: bool, err: &str, sha: [u8; 32], bytes: u64) {
    io.close();
    with_nfs(|sh| {
        sh.job = Job::idle();
        sh.last.ok = ok;
        sh.last.sha = sha;
        sh.last.bytes = bytes;
        put_err(&mut sh.last.err, if ok { "" } else { err });
    });
    if ok {
        audit("NfsOpFinished", "");
    } else {
        audit("NfsOpFailed", err);
    }
}

fn fail(io: &mut impl NfsIo, err: &str) {
    io.abort();
    SOCK_ABORT.store(true, Ordering::Release);
    let (op, bytes) = with_nfs(|sh| (sh.job.op, sh.job.done_bytes));
    if op == Op::Unmount {
        with_nfs(|sh| {
            sh.mnt = Mounted::empty();
        });
        finish(io, true, "", [0; 32], 0);
        return;
    }
    finish(io, false, err, [0; 32], bytes);
}

fn succeed(io: &mut impl NfsIo) {
    let (sha, bytes) = with_nfs(|sh| {
        let sha: [u8; 32] = sh
            .job
            .hasher
            .take()
            .map(|h| h.finalize().into())
            .unwrap_or([0; 32]);
        (sha, sh.job.done_bytes)
    });
    finish(io, true, "", sha, bytes);
}

fn next_xid() -> u32 {
    with_nfs(|sh| {
        sh.job.xid = sh.job.xid.wrapping_add(1).max(1);
        sh.job.xid
    })
}

fn arm_rpc(io: &mut impl NfsIo, rpc: Rpc, port: u16) {
    with_nfs(|sh| {
        let same = sh.job.port == port;
        sh.job.rpc = rpc;
        sh.job.port = port;
        sh.job.step = if same { Step::Send } else { Step::Connect };
        sh.job.connect_armed = same;
        sh.job.tx_len = 0;
        sh.job.tx_off = 0;
        sh.job.rx_len = 0;
    });
    if with_nfs(|sh| sh.job.step) == Step::Send {
        let _ = next_xid();
        if encode_current().is_err() {
            fail(io, "encode");
        }
    }
}

fn encode_current() -> Result<(), &'static str> {
    let (rpc, xid, uid, gid, export, root, fh, name, cookie, verf, off, slice_len, rw_len, op, disk_bytes) =
        with_nfs(|sh| {
            (
                sh.job.rpc,
                sh.job.xid,
                sh.cfg.uid,
                sh.cfg.gid,
                {
                    let mut e = [0u8; EXPORT_MAX];
                    let n = usize::from(sh.cfg.export_len);
                    e[..n].copy_from_slice(sh.cfg.export_bytes());
                    (e, n)
                },
                {
                    let mut r = [0u8; FHSIZE3];
                    let n = usize::from(sh.mnt.root_len);
                    r[..n].copy_from_slice(sh.mnt.root_bytes());
                    (r, n)
                },
                {
                    let mut f = [0u8; FHSIZE3];
                    let n = usize::from(sh.job.fh_len);
                    f[..n].copy_from_slice(sh.job.fh_bytes());
                    (f, n)
                },
                {
                    let mut nbuf = [0u8; NAME_MAX];
                    let n = usize::from(sh.job.name_len);
                    nbuf[..n].copy_from_slice(sh.job.name_bytes());
                    (nbuf, n)
                },
                sh.job.cookie,
                sh.job.cookieverf,
                sh.job.file_off,
                sh.job.slice_len,
                sh.job.rw_len,
                sh.job.op,
                sh.job.disk_bytes,
            )
        });
    let payload = rpc_enc();
    let n = match rpc {
        Rpc::PmapMount => nfs_wire::encode_pmap_getport(
            payload,
            xid,
            nfs_wire::MOUNT_PROG,
            nfs_wire::MOUNT_VERS,
            uid,
            gid,
        ),
        Rpc::PmapNfs => nfs_wire::encode_pmap_getport(
            payload,
            xid,
            nfs_wire::NFS_PROG,
            nfs_wire::NFS_VERS,
            uid,
            gid,
        ),
        Rpc::MountMnt => nfs_wire::encode_mount_mnt(payload, xid, &export.0[..export.1], uid, gid),
        Rpc::MountUmnt => nfs_wire::encode_mount_umnt(payload, xid, &export.0[..export.1], uid, gid),
        Rpc::Fsstat => nfs_wire::encode_nfs_fsstat(payload, xid, &root.0[..root.1], uid, gid),
        Rpc::Readdir => nfs_wire::encode_nfs_readdirplus(
            payload,
            xid,
            &root.0[..root.1],
            cookie,
            &verf,
            uid,
            gid,
        ),
        Rpc::Lookup => {
            nfs_wire::encode_nfs_lookup(payload, xid, &root.0[..root.1], &name.0[..name.1], uid, gid)
        }
        Rpc::Getattr => nfs_wire::encode_nfs_getattr(payload, xid, &fh.0[..fh.1], uid, gid),
        Rpc::Create => {
            if matches!(op, Op::Export) {
                nfs_wire::encode_nfs_create_trunc(
                    payload,
                    xid,
                    &root.0[..root.1],
                    &name.0[..name.1],
                    uid,
                    gid,
                )
            } else {
                nfs_wire::encode_nfs_create(
                    payload,
                    xid,
                    &root.0[..root.1],
                    &name.0[..name.1],
                    uid,
                    gid,
                )
            }
        }
        Rpc::Remove => {
            nfs_wire::encode_nfs_remove(payload, xid, &root.0[..root.1], &name.0[..name.1], uid, gid)
        }
        Rpc::Write => {
            let data = if matches!(op, Op::RwWrite) {
                &rw_buf()[..rw_len]
            } else {
                &slice_buf()[..slice_len]
            };
            nfs_wire::encode_nfs_write(payload, xid, &fh.0[..fh.1], off, data, uid, gid)
        }
        Rpc::Read => {
            let want = if matches!(op, Op::RwRead) {
                RW_MAX as u32
            } else {
                let remain = disk_bytes.saturating_sub(off).min(SLICE as u64);
                if remain == 0 {
                    return Err("short");
                }
                remain as u32
            };
            nfs_wire::encode_nfs_read(payload, xid, &fh.0[..fh.1], off, want, uid, gid)
        }
        Rpc::Commit => {
            nfs_wire::encode_nfs_commit(payload, xid, &fh.0[..fh.1], 0, 0, uid, gid)
        }
        Rpc::None => None,
    }
    .ok_or("encode")?;
    let tx = rpc_tx();
    let framed = nfs_wire::encode_record(&payload[..n], tx).ok_or("encode")?;
    with_nfs(|sh| {
        sh.job.tx_len = framed;
        sh.job.tx_off = 0;
        sh.job.rx_len = 0;
        sh.job.step = Step::Send;
    });
    Ok(())
}

fn after_reply(io: &mut impl NfsIo, body: &[u8]) {
    let rpc = with_nfs(|sh| sh.job.rpc);
    match rpc {
        Rpc::PmapMount => match nfs_wire::decode_pmap_getport(body) {
            Some(port) => {
                with_nfs(|sh| sh.mnt.mount_port = port);
                let op = with_nfs(|sh| sh.job.op);
                if op == Op::Unmount {
                    arm_rpc(io, Rpc::MountUmnt, port);
                } else {
                    arm_rpc(io, Rpc::MountMnt, port);
                }
            }
            None => fail(io, "portmap"),
        },
        Rpc::PmapNfs => {
            let port = nfs_wire::decode_pmap_getport(body).unwrap_or(nfs_wire::NFS_PORT_DEFAULT);
            with_nfs(|sh| sh.mnt.nfs_port = port);
            arm_rpc(io, Rpc::Fsstat, port);
        }
        Rpc::MountMnt => {
            let mut fh = [0u8; FHSIZE3];
            match nfs_wire::decode_mount_mnt(body, &mut fh) {
                Some((0, n)) if n > 0 => {
                    with_nfs(|sh| {
                        sh.mnt.root = fh;
                        sh.mnt.root_len = n;
                    });
                    let (cfg_nfs, uid_unused) = with_nfs(|sh| (sh.cfg.nfs_port, sh.cfg.uid));
                    let _ = uid_unused;
                    if cfg_nfs == 0 {
                        arm_rpc(io, Rpc::PmapNfs, nfs_wire::PMAP_PORT);
                    } else {
                        with_nfs(|sh| sh.mnt.nfs_port = cfg_nfs);
                        arm_rpc(io, Rpc::Fsstat, cfg_nfs);
                    }
                }
                Some((st, _)) => fail(io, nfs_wire::nfs_err_str(st)),
                None => fail(io, "mount"),
            }
        }
        Rpc::MountUmnt => {
            with_nfs(|sh| {
                sh.mnt = Mounted::empty();
            });
            succeed(io);
        }
        Rpc::Fsstat => match nfs_wire::decode_nfs_fsstat(body) {
            Some((0, t, f, a)) => {
                with_nfs(|sh| {
                    sh.mnt.tbytes = t;
                    sh.mnt.fbytes = f;
                    sh.mnt.abytes = a;
                    sh.job.cookie = 0;
                    sh.job.cookieverf = [0; 8];
                });
                let port = with_nfs(|sh| sh.mnt.nfs_port);
                arm_rpc(io, Rpc::Readdir, port);
            }
            Some((st, _, _, _)) => fail(io, nfs_wire::nfs_err_str(st)),
            None => fail(io, "fsstat"),
        },
        Rpc::Readdir => {
            let files = list_scratch();
            *files = [DirEnt::empty(); LIST_MAX];
            let mut verf = [0u8; 8];
            match nfs_wire::decode_readdirplus(body, files, &mut verf) {
                Some((0, n, _eof)) => {
                    with_nfs(|sh| {
                        sh.mnt.files = *files;
                        sh.mnt.file_n = n;
                        sh.mnt.on = true;
                    });
                    succeed(io);
                }
                Some((st, _, _)) => fail(io, nfs_wire::nfs_err_str(st)),
                None => fail(io, "readdir"),
            }
        }
        Rpc::Lookup => {
            let mut fh = [0u8; FHSIZE3];
            match nfs_wire::decode_nfs_lookup(body, &mut fh) {
                Some((0, n, size)) if n > 0 => {
                    with_nfs(|sh| {
                        sh.job.fh = fh;
                        sh.job.fh_len = n;
                        if sh.job.op == Op::Import {
                            sh.job.disk_bytes = sh.job.disk_bytes; // keep target size
                            let _ = size;
                        }
                    });
                    let op = with_nfs(|sh| sh.job.op);
                    let port = with_nfs(|sh| sh.mnt.nfs_port);
                    match op {
                        Op::RwRead => arm_rpc(io, Rpc::Read, port),
                        Op::RwWrite => arm_rpc(io, Rpc::Write, port),
                        Op::Export => {
                            prepare_export_slice(io);
                        }
                        Op::Import => arm_rpc(io, Rpc::Getattr, port),
                        _ => fail(io, "lookup"),
                    }
                }
                Some((nfs_wire::NFS3ERR_NOENT, _, _)) => {
                    fail(io, "noent");
                }
                Some((st, _, _)) => fail(io, nfs_wire::nfs_err_str(st)),
                None => fail(io, "lookup"),
            }
        }
        Rpc::Getattr => match nfs_wire::decode_nfs_getattr(body) {
            Some((0, size, _)) => {
                let disk = with_nfs(|sh| sh.job.disk_bytes);
                if size == 0 || size % 512 != 0 || size > disk {
                    fail(io, "badsize");
                    return;
                }
                with_nfs(|sh| {
                    sh.job.file_off = 0;
                    sh.job.done_bytes = 0;
                    sh.job.disk_bytes = size; // import length is the file size
                });
                let port = with_nfs(|sh| sh.mnt.nfs_port);
                arm_rpc(io, Rpc::Read, port);
            }
            Some((st, _, _)) => fail(io, nfs_wire::nfs_err_str(st)),
            None => fail(io, "getattr"),
        },
        Rpc::Create => {
            let mut fh = [0u8; FHSIZE3];
            match nfs_wire::decode_nfs_create(body, &mut fh) {
                Some((0, n)) => {
                    let op = with_nfs(|sh| sh.job.op);
                    if op == Op::Export {
                        if n == 0 {
                            let port = with_nfs(|sh| sh.mnt.nfs_port);
                            arm_rpc(io, Rpc::Lookup, port);
                            return;
                        }
                        with_nfs(|sh| {
                            sh.job.fh = fh;
                            sh.job.fh_len = n;
                        });
                        prepare_export_slice(io);
                    } else {
                        let port = with_nfs(|sh| sh.mnt.nfs_port);
                        with_nfs(|sh| {
                            sh.job.cookie = 0;
                            sh.job.op = Op::Refresh;
                        });
                        arm_rpc(io, Rpc::Fsstat, port);
                    }
                }
                Some((st, _)) => fail(io, nfs_wire::nfs_err_str(st)),
                None => fail(io, "create"),
            }
        }
        Rpc::Remove => match nfs_wire::decode_nfs_remove(body) {
            Some(0) => {
                let port = with_nfs(|sh| sh.mnt.nfs_port);
                with_nfs(|sh| sh.job.op = Op::Refresh);
                arm_rpc(io, Rpc::Fsstat, port);
            }
            Some(st) => fail(io, nfs_wire::nfs_err_str(st)),
            None => fail(io, "remove"),
        },
        Rpc::Write => match nfs_wire::decode_nfs_write(body) {
            Some((0, count)) => {
                let op = with_nfs(|sh| sh.job.op);
                if op == Op::RwWrite {
                    let data_len = with_nfs(|sh| sh.job.rw_len);
                    let mut sha = [0u8; 32];
                    sha.copy_from_slice(&Sha256::digest(&rw_buf()[..data_len]));
                    with_nfs(|sh| {
                        sh.last.rw_ready = true;
                        sh.last.rw_write = true;
                        sh.last.rw_name = sh.job.name;
                        sh.last.rw_name_len = sh.job.name_len;
                        sh.last.rw_len = data_len;
                        sh.job.done_bytes = count as u64;
                        sh.job.hasher = None;
                    });
                    finish(io, true, "", sha, count as u64);
                } else {
                    let slice = with_nfs(|sh| sh.job.slice_len);
                    if count == 0 || (count as usize) > slice {
                        fail(io, "write");
                        return;
                    }
                    with_nfs(|sh| {
                        if let Some(h) = sh.job.hasher.as_mut() {
                            h.update(&slice_buf()[..count as usize]);
                        }
                        sh.job.done_bytes = sh.job.done_bytes.saturating_add(u64::from(count));
                        sh.job.file_off = sh.job.file_off.saturating_add(u64::from(count));
                    });
                    let (done, total) = with_nfs(|sh| (sh.job.done_bytes, sh.job.disk_bytes));
                    if done >= total {
                        let port = with_nfs(|sh| sh.mnt.nfs_port);
                        arm_rpc(io, Rpc::Commit, port);
                    } else {
                        prepare_export_slice(io);
                    }
                }
            }
            Some((st, _)) => fail(io, nfs_wire::nfs_err_str(st)),
            None => fail(io, "write"),
        },
        Rpc::Read => match nfs_wire::decode_nfs_read(body) {
            Some((0, eof, data)) => {
                let op = with_nfs(|sh| sh.job.op);
                if op == Op::RwRead {
                    let n = data.len().min(RW_MAX);
                    rw_buf()[..n].copy_from_slice(&data[..n]);
                    let mut sha = [0u8; 32];
                    sha.copy_from_slice(&Sha256::digest(&rw_buf()[..n]));
                    with_nfs(|sh| {
                        sh.last.rw_ready = true;
                        sh.last.rw_write = false;
                        sh.last.rw_name = sh.job.name;
                        sh.last.rw_name_len = sh.job.name_len;
                        sh.last.rw_len = n;
                        sh.job.done_bytes = n as u64;
                    });
                    finish(io, true, "", sha, n as u64);
                } else {
                    let (disk_off, at, done, total) = with_nfs(|sh| {
                        (
                            sh.job.disk_off,
                            sh.job.file_off,
                            sh.job.done_bytes,
                            sh.job.disk_bytes,
                        )
                    });
                    if data.is_empty() {
                        if eof && done == total {
                            succeed(io);
                        } else {
                            fail(io, "short");
                        }
                        return;
                    }
                    if data.len() % 512 != 0 {
                        fail(io, "align");
                        return;
                    }
                    if at
                        .checked_add(data.len() as u64)
                        .is_none_or(|end| end > total)
                    {
                        fail(io, "oversize");
                        return;
                    }
                    // NFS_LOCK is not held. PercLock lives inside write_disk.
                    if !io.write_disk(disk_off, at, data) {
                        fail(io, "write");
                        return;
                    }
                    with_nfs(|sh| {
                        if let Some(h) = sh.job.hasher.as_mut() {
                            h.update(data);
                        }
                        sh.job.done_bytes = sh.job.done_bytes.saturating_add(data.len() as u64);
                        sh.job.file_off = sh.job.file_off.saturating_add(data.len() as u64);
                    });
                    let (done, total) = with_nfs(|sh| (sh.job.done_bytes, sh.job.disk_bytes));
                    if eof || done >= total {
                        if done != total {
                            fail(io, "short");
                        } else {
                            succeed(io);
                        }
                    } else {
                        let port = with_nfs(|sh| sh.mnt.nfs_port);
                        arm_rpc(io, Rpc::Read, port);
                    }
                }
            }
            Some((st, _, _)) => fail(io, nfs_wire::nfs_err_str(st)),
            None => fail(io, "read"),
        },
        Rpc::Commit => match nfs_wire::decode_nfs_commit(body) {
            Some(0) => succeed(io),
            Some(st) => fail(io, nfs_wire::nfs_err_str(st)),
            None => fail(io, "commit"),
        },
        Rpc::None => fail(io, "rpc"),
    }
}

fn prepare_export_slice(io: &mut impl NfsIo) {
    let (disk_off, at, total) = with_nfs(|sh| (sh.job.disk_off, sh.job.file_off, sh.job.disk_bytes));
    if at >= total {
        let port = with_nfs(|sh| sh.mnt.nfs_port);
        arm_rpc(io, Rpc::Commit, port);
        return;
    }
    let remain = total.saturating_sub(at);
    let mut want = (remain as usize).min(SLICE);
    want -= want % 512;
    if want == 0 {
        fail(io, "short");
        return;
    }
    let buf = slice_buf();
    // NFS_LOCK is not held. PercLock lives inside read_disk.
    if !io.read_disk(disk_off, at, &mut buf[..want]) {
        fail(io, "read");
        return;
    }
    with_nfs(|sh| {
        sh.job.slice_len = want;
    });
    let port = with_nfs(|sh| sh.mnt.nfs_port);
    arm_rpc(io, Rpc::Write, port);
}

/// Firmware PERC read used by the LOM stepper.
pub fn perc_read_slice(spare_off: u64, at: u64, buf: &mut [u8]) -> bool {
    crate::mgmt::backup::perc_read_slice(spare_off, at, buf)
}

/// Firmware PERC bulk write. Never a per-sector `perc_spare_write`.
pub fn perc_write_slice(spare_off: u64, at: u64, buf: &[u8]) -> bool {
    if buf.is_empty() || buf.len() % 512 != 0 {
        return false;
    }
    if spare_off % 512 != 0 || at % 512 != 0 {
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

/// One bounded NFS step. Idle when no op is active.
pub fn tick_nfs(io: &mut impl NfsIo) {
    let snap = with_nfs(|sh| {
        if !sh.job.running() {
            return None;
        }
        Some((
            sh.job.step,
            sh.cfg.host,
            sh.job.port,
            sh.job.tx_off,
            sh.job.tx_len,
            sh.job.rx_len,
            sh.job.last_progress_ms,
            sh.job.started_ms,
            sh.job.connect_armed,
            sh.job.xid,
        ))
    });
    let Some((step, ip, port, tx_off, tx_len, rx_len, last_progress, started, armed, xid)) = snap
    else {
        return;
    };
    let now = io.now_ms();
    if started == 0 {
        with_nfs(|sh| {
            if sh.job.running() && sh.job.started_ms == 0 {
                sh.job.started_ms = now;
                sh.job.last_progress_ms = now;
            }
        });
    }
    if last_progress != 0 && now.saturating_sub(last_progress) > STALL_MS {
        fail(io, "timeout");
        return;
    }

    match step {
        Step::Idle => {}
        Step::Connect => {
            if !armed {
                if let Err(why) = io.connect(ip, port) {
                    fail(io, why);
                    return;
                }
                with_nfs(|sh| {
                    if sh.job.running() {
                        sh.job.connect_armed = true;
                        sh.job.last_progress_ms = now;
                    }
                });
            }
            let armed_now = with_nfs(|sh| sh.job.connect_armed);
            if armed_now && io.is_up() {
                let _ = next_xid();
                if encode_current().is_err() {
                    fail(io, "encode");
                } else {
                    with_nfs(|sh| {
                        if sh.job.running() {
                            sh.job.last_progress_ms = now;
                        }
                    });
                }
            } else if io.peer_closed() {
                fail(io, "connect");
            }
        }
        Step::Send => {
            if !io.is_up() {
                if io.peer_closed() {
                    fail(io, "reset");
                }
                return;
            }
            if tx_off < tx_len {
                match io.send(&rpc_tx()[tx_off..tx_len]) {
                    Ok(0) => {}
                    Ok(n) => with_nfs(|sh| {
                        if sh.job.running() {
                            sh.job.tx_off = sh.job.tx_off.saturating_add(n);
                            sh.job.last_progress_ms = now;
                            if sh.job.tx_off >= sh.job.tx_len {
                                sh.job.step = Step::Recv;
                            }
                        }
                    }),
                    Err(why) => fail(io, why),
                }
            } else {
                with_nfs(|sh| {
                    if sh.job.running() {
                        sh.job.step = Step::Recv;
                    }
                });
            }
        }
        Step::Recv => {
            let mut tmp = [0u8; 512];
            match io.recv(&mut tmp) {
                Ok(0) => {}
                Ok(n) => {
                    let rx = rpc_rx();
                    let room = RECORD_CAP.saturating_sub(rx_len);
                    let take = n.min(room);
                    if take < n {
                        fail(io, "oversize");
                        return;
                    }
                    rx[rx_len..rx_len + take].copy_from_slice(&tmp[..take]);
                    with_nfs(|sh| {
                        if sh.job.running() {
                            sh.job.rx_len = sh.job.rx_len.saturating_add(take);
                            sh.job.last_progress_ms = now;
                        }
                    });
                }
                Err(why) => {
                    fail(io, why);
                    return;
                }
            }
            let have = with_nfs(|sh| sh.job.rx_len);
            match nfs_wire::take_record(&rpc_rx()[..have], rpc_asm()) {
                nfs_wire::RecordTake::NeedMore => {
                    if io.peer_closed() {
                        fail(io, "eof");
                    }
                }
                nfs_wire::RecordTake::Oversized => fail(io, "oversize"),
                nfs_wire::RecordTake::Bad => fail(io, "record"),
                nfs_wire::RecordTake::Ready { payload, .. } => {
                    let reply = {
                        let asm = rpc_asm();
                        nfs_wire::decode_reply(&asm[..payload], xid)
                    };
                    match reply {
                        Some(r) => {
                            // Copy body out of the assemble buffer before the next encode.
                            let mut body = [0u8; 512];
                            // READ/READDIRPLUS bodies can exceed 512. Handle those
                            // from the assemble buffer directly.
                            if r.body.len() <= body.len() {
                                body[..r.body.len()].copy_from_slice(r.body);
                                after_reply(io, &body[..r.body.len()]);
                            } else {
                                after_reply(io, r.body);
                            }
                        }
                        None => fail(io, "rpc"),
                    }
                }
            }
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

fn op_name(op: Op) -> &'static str {
    match op {
        Op::Idle => "",
        Op::Mount => "mount",
        Op::Unmount => "unmount",
        Op::Refresh => "refresh",
        Op::Create => "create",
        Op::Delete => "delete",
        Op::RwRead | Op::RwWrite => "rw",
        Op::Export => "export",
        Op::Import => "import",
    }
}

fn json_escape(w: &mut JsonBuf<'_>, bytes: &[u8]) {
    for &c in bytes {
        match c {
            b'"' => w.s("\\\""),
            b'\\' => w.s("\\\\"),
            0x20..=0x7e => {
                let one = [c];
                if let Ok(s) = core::str::from_utf8(&one) {
                    w.s(s);
                }
            }
            _ => {}
        }
    }
}

pub fn status_json(out: &mut [u8]) -> usize {
    let (cfg, mnt_on, tbytes, fbytes, abytes, file_n, running, op, done, total, last, rw) =
        with_nfs(|sh| {
            (
                sh.cfg.clone(),
                sh.mnt.on,
                sh.mnt.tbytes,
                sh.mnt.fbytes,
                sh.mnt.abytes,
                sh.mnt.file_n,
                sh.job.running(),
                sh.job.op,
                sh.job.done_bytes,
                sh.job.disk_bytes,
                (
                    sh.last.ok,
                    sh.last.sha,
                    sh.last.bytes,
                    sh.last.err,
                    sh.last.rw_ready,
                    sh.last.rw_write,
                    sh.last.rw_name,
                    sh.last.rw_name_len,
                    sh.last.rw_len,
                ),
                sh.last.rw_ready,
            )
        });
    let _ = rw;
    let mut w = JsonBuf::new(out);
    w.s("{\"ok\":true,\"enabled\":");
    w.s(if cfg.enabled { "true" } else { "false" });
    w.s(",\"host\":\"");
    let _ = write!(
        w,
        "{}.{}.{}.{}",
        cfg.host[0], cfg.host[1], cfg.host[2], cfg.host[3]
    );
    w.s("\",\"nfs_port\":");
    w.u(u64::from(cfg.nfs_port));
    w.s(",\"mount_port\":");
    w.u(u64::from(cfg.mount_port));
    w.s(",\"uid\":");
    w.u(u64::from(cfg.uid));
    w.s(",\"gid\":");
    w.u(u64::from(cfg.gid));
    w.s(",\"export\":\"");
    if let Ok(p) = core::str::from_utf8(cfg.export_bytes()) {
        w.s(p);
    }
    w.s("\",\"mounted\":");
    w.s(if mnt_on { "true" } else { "false" });
    w.s(",\"tbytes\":");
    w.u(tbytes);
    w.s(",\"fbytes\":");
    w.u(fbytes);
    w.s(",\"abytes\":");
    w.u(abytes);
    w.s(",\"busy\":");
    w.s(if running { "true" } else { "false" });
    w.s(",\"op\":\"");
    w.s(op_name(op));
    w.s("\",\"bytes_done\":");
    w.u(done);
    w.s(",\"bytes_total\":");
    w.u(total);
    w.s(",\"last_ok\":");
    w.s(if last.0 { "true" } else { "false" });
    w.s(",\"last_bytes\":");
    w.u(last.2);
    w.s(",\"last_sha256\":\"");
    let mut hex = [0u8; 64];
    hex32(&last.1, &mut hex);
    w.s(core::str::from_utf8(&hex).unwrap_or(""));
    w.s("\",\"last_err\":\"");
    w.s(err_str(&last.3));
    w.s("\",\"files\":[");
    for i in 0..file_n {
        if i > 0 {
            w.s(",");
        }
        let ent = with_nfs(|sh| sh.mnt.files[i]);
        w.s("{\"name\":\"");
        json_escape(&mut w, ent.name_bytes());
        w.s("\",\"fileid\":");
        w.u(ent.fileid);
        w.s(",\"size\":");
        w.u(ent.size);
        w.s("}");
    }
    w.s("]");
    if last.4 {
        w.s(",\"rw\":{\"name\":\"");
        json_escape(&mut w, &last.6[..usize::from(last.7)]);
        w.s("\",\"write\":");
        w.s(if last.5 { "true" } else { "false" });
        w.s(",\"bytes\":");
        w.u(last.8 as u64);
        w.s(",\"sha256\":\"");
        w.s(core::str::from_utf8(&hex).unwrap_or(""));
        w.s("\"");
        if !last.5 {
            w.s(",\"data\":\"");
            let n = last.8.min(RW_MAX);
            let need = n.div_ceil(3) * 4;
            // Encode into the remaining JSON room via a small stack window
            // only when n is 0; otherwise stream 3-byte groups.
            let mut i = 0usize;
            const T: &[u8; 64] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let src = &rw_buf()[..n];
            while i < n {
                let b0 = src[i];
                let b1 = if i + 1 < n { src[i + 1] } else { 0 };
                let b2 = if i + 2 < n { src[i + 2] } else { 0 };
                let c0 = T[usize::from(b0 >> 2)];
                let c1 = T[usize::from(((b0 & 0x03) << 4) | (b1 >> 4))];
                let c2 = if i + 1 < n {
                    T[usize::from(((b1 & 0x0f) << 2) | (b2 >> 6))]
                } else {
                    b'='
                };
                let c3 = if i + 2 < n {
                    T[usize::from(b2 & 0x3f)]
                } else {
                    b'='
                };
                let quad = [c0, c1, c2, c3];
                if let Ok(s) = core::str::from_utf8(&quad) {
                    w.s(s);
                }
                i += 3;
            }
            let _ = need;
            w.s("\"");
        }
        w.s("}");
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

pub fn base64_decode(input: &[u8], out: &mut [u8]) -> Option<usize> {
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
    if input.len() % 4 != 0 {
        return None;
    }
    let mut o = 0usize;
    let mut i = 0usize;
    while i < input.len() {
        let a = val(input[i])?;
        let b = val(input[i + 1])?;
        let pad2 = input[i + 2] == b'=';
        let pad3 = input[i + 3] == b'=';
        if pad2 && !pad3 {
            return None;
        }
        if (pad2 || pad3) && i + 4 != input.len() {
            return None;
        }
        if input[i] == b'=' || input[i + 1] == b'=' {
            return None;
        }
        let c = if pad2 { 0 } else { val(input[i + 2])? };
        let d = if pad3 { 0 } else { val(input[i + 3])? };
        if o >= out.len() {
            return None;
        }
        out[o] = (a << 2) | (b >> 4);
        o += 1;
        if !pad2 {
            if o >= out.len() {
                return None;
            }
            out[o] = (b << 4) | (c >> 2);
            o += 1;
        }
        if !pad3 {
            if o >= out.len() {
                return None;
            }
            out[o] = (c << 6) | d;
            o += 1;
        }
        i += 4;
    }
    Some(o)
}

fn parse_object<'a>(
    body: &'a str,
    keys: &mut [(&'a [u8], Option<JsonVal<'a>>)],
) -> Result<(), &'static str> {
    if body.len() > BODY_MAX {
        return Err("badjson");
    }
    let t = if body.trim().is_empty() { "{}" } else { body };
    let mut j = Json {
        b: t.as_bytes(),
        i: 0,
    };
    j.need(b'{')?;
    if !j.eat(b'}') {
        loop {
            let key = j.string()?;
            j.need(b':')?;
            let mut hit = false;
            for slot in keys.iter_mut() {
                if slot.0 == key && slot.1.is_none() {
                    slot.1 = Some(parse_val(&mut j)?);
                    hit = true;
                    break;
                }
            }
            if !hit {
                return Err("badjson");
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
    Ok(())
}

#[derive(Clone, Copy)]
enum JsonVal<'a> {
    Str(&'a [u8]),
    Num(u64),
    Bool(bool),
}

fn parse_val<'a>(j: &mut Json<'a>) -> Result<JsonVal<'a>, &'static str> {
    j.ws();
    match j.b.get(j.i) {
        Some(b'"') => Ok(JsonVal::Str(j.string()?)),
        Some(b't') | Some(b'f') => Ok(JsonVal::Bool(j.bool()?)),
        Some(c) if c.is_ascii_digit() => Ok(JsonVal::Num(j.u64()?)),
        _ => Err("badjson"),
    }
}

fn as_str(v: JsonVal<'_>) -> Result<&str, &'static str> {
    match v {
        JsonVal::Str(s) => core::str::from_utf8(s).map_err(|_| "badjson"),
        _ => Err("badjson"),
    }
}
fn as_u64(v: JsonVal<'_>) -> Result<u64, &'static str> {
    match v {
        JsonVal::Num(n) => Ok(n),
        _ => Err("badjson"),
    }
}
fn as_bool(v: JsonVal<'_>) -> Result<bool, &'static str> {
    match v {
        JsonVal::Bool(b) => Ok(b),
        _ => Err("badjson"),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum NfsHttp {
    NotMine,
    Unauthorized,
    BadMethod,
    Ready { status: u16, len: usize, body: [u8; JSON_CAP] },
    ReadyList,
}

fn refused(status: u16, why: &str) -> NfsHttp {
    let mut body = [0u8; JSON_CAP];
    let mut w = JsonBuf::new(&mut body);
    w.s("{\"ok\":false,\"reason\":\"");
    w.s(why);
    w.s("\"}");
    NfsHttp::Ready {
        status,
        len: w.done(),
        body,
    }
}

fn started() -> NfsHttp {
    let mut body = [0u8; JSON_CAP];
    let reply = b"{\"ok\":true,\"started\":true}";
    body[..reply.len()].copy_from_slice(reply);
    NfsHttp::Ready {
        status: 200,
        len: reply.len(),
        body,
    }
}

fn status_for(why: &str) -> u16 {
    match why {
        "nodisk" => 404,
        "busy" | "running" | "cloning" | "snapshotting" | "thin" | "template" | "backing_up"
        | "nfs_busy" | "iscsi_busy" => 409,
        _ => 400,
    }
}

fn mine(path: &str) -> bool {
    matches!(
        path,
        GET_PATH
            | CONFIG_PATH
            | MOUNT_PATH
            | UNMOUNT_PATH
            | REFRESH_PATH
            | CREATE_PATH
            | DELETE_PATH
            | RW_PATH
            | EXPORT_PATH
            | IMPORT_PATH
    )
}

/// REST for `/perc/nfs` and the C19 POSTs.
pub fn nfs_rest(
    method: crate::mgmt::api::RestMethod,
    path: &str,
    authed: bool,
    body: &str,
) -> NfsHttp {
    use crate::mgmt::api::RestMethod;
    if !mine(path) {
        return NfsHttp::NotMine;
    }
    if !authed {
        return NfsHttp::Unauthorized;
    }
    match (method, path) {
        (RestMethod::Get, GET_PATH) => NfsHttp::ReadyList,
        (RestMethod::Post, CONFIG_PATH) => {
            let mut keys = [
                (b"enabled".as_slice(), None),
                (b"host".as_slice(), None),
                (b"nfs_port".as_slice(), None),
                (b"mount_port".as_slice(), None),
                (b"uid".as_slice(), None),
                (b"gid".as_slice(), None),
                (b"export".as_slice(), None),
            ];
            if parse_object(body, &mut keys).is_err() {
                return refused(400, "badjson");
            }
            let enabled = match keys[0].1 {
                None => true,
                Some(v) => match as_bool(v) {
                    Ok(b) => b,
                    Err(_) => return refused(400, "badjson"),
                },
            };
            let Some(host_s) = keys[1].1.and_then(|v| as_str(v).ok()) else {
                return refused(400, "badip");
            };
            let Some(ip) = parse_ipv4(host_s) else {
                return refused(400, "badip");
            };
            let nfs_port = match keys[2].1 {
                None => 0,
                Some(v) => match as_u64(v) {
                    Ok(n) if n <= 65535 => n,
                    _ => return refused(400, "badport"),
                },
            };
            let mount_port = match keys[3].1 {
                None => 0,
                Some(v) => match as_u64(v) {
                    Ok(n) if n <= 65535 => n,
                    _ => return refused(400, "badport"),
                },
            };
            let uid = match keys[4].1 {
                None => 0,
                Some(v) => match as_u64(v) {
                    Ok(n) if n <= u64::from(u32::MAX) => n as u32,
                    _ => return refused(400, "baduid"),
                },
            };
            let gid = match keys[5].1 {
                None => 0,
                Some(v) => match as_u64(v) {
                    Ok(n) if n <= u64::from(u32::MAX) => n as u32,
                    _ => return refused(400, "badgid"),
                },
            };
            let Some(export) = keys[6].1.and_then(|v| as_str(v).ok()) else {
                return refused(400, "badexport");
            };
            match save_config(
                enabled,
                ip,
                nfs_port as u16,
                mount_port as u16,
                uid,
                gid,
                export.as_bytes(),
            ) {
                Ok(()) => NfsHttp::ReadyList,
                Err(why) => refused(status_for(why), why),
            }
        }
        (RestMethod::Post, MOUNT_PATH) => match start_mount() {
            Ok(()) => started(),
            Err(why) => refused(status_for(why), why),
        },
        (RestMethod::Post, UNMOUNT_PATH) => match start_unmount() {
            Ok(()) => started(),
            Err(why) => refused(status_for(why), why),
        },
        (RestMethod::Post, REFRESH_PATH) => match start_refresh() {
            Ok(()) => started(),
            Err(why) => refused(status_for(why), why),
        },
        (RestMethod::Post, CREATE_PATH) | (RestMethod::Post, DELETE_PATH) => {
            let mut keys = [(b"name".as_slice(), None)];
            if parse_object(body, &mut keys).is_err() {
                return refused(400, "badjson");
            }
            let Some(name) = keys[0].1.and_then(|v| as_str(v).ok()) else {
                return refused(400, "badname");
            };
            let r = if path == CREATE_PATH {
                start_create(name.as_bytes())
            } else {
                start_delete(name.as_bytes())
            };
            match r {
                Ok(()) => started(),
                Err(why) => refused(status_for(why), why),
            }
        }
        (RestMethod::Post, RW_PATH) => {
            let mut keys = [
                (b"name".as_slice(), None),
                (b"op".as_slice(), None),
                (b"data".as_slice(), None),
            ];
            if parse_object(body, &mut keys).is_err() {
                return refused(400, "badjson");
            }
            let Some(name) = keys[0].1.and_then(|v| as_str(v).ok()) else {
                return refused(400, "badname");
            };
            let op = keys[1]
                .1
                .and_then(|v| as_str(v).ok())
                .unwrap_or("read");
            if op == "write" {
                let Some(data_s) = keys[2].1.and_then(|v| as_str(v).ok()) else {
                    return refused(400, "baddata");
                };
                if is_running() {
                    return refused(409, "busy");
                }
                let raw = decode_buf();
                let Some(n) = base64_decode(data_s.as_bytes(), raw) else {
                    return refused(400, "baddata");
                };
                match start_rw_write(name.as_bytes(), &raw[..n]) {
                    Ok(()) => started(),
                    Err(why) => refused(status_for(why), why),
                }
            } else if op == "read" {
                match start_rw_read(name.as_bytes()) {
                    Ok(()) => started(),
                    Err(why) => refused(status_for(why), why),
                }
            } else {
                refused(400, "badop")
            }
        }
        (RestMethod::Post, EXPORT_PATH) | (RestMethod::Post, IMPORT_PATH) => {
            let mut keys = [(b"name".as_slice(), None), (b"disk_off".as_slice(), None)];
            if parse_object(body, &mut keys).is_err() {
                return refused(400, "badjson");
            }
            let Some(name) = keys[0].1.and_then(|v| as_str(v).ok()) else {
                return refused(400, "badname");
            };
            let Some(off) = keys[1].1.and_then(|v| as_u64(v).ok()) else {
                return refused(400, "nodisk");
            };
            let r = if path == EXPORT_PATH {
                start_export(name.as_bytes(), off)
            } else {
                start_import(name.as_bytes(), off)
            };
            match r {
                Ok(()) => started(),
                Err(why) => refused(status_for(why), why),
            }
        }
        _ => NfsHttp::BadMethod,
    }
}

#[cfg(test)]
#[path = "nfs_store_test.rs"]
mod nfs_store_test;
