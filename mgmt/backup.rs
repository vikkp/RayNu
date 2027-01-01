//! Scheduled guest-disk backup: persist a target and stream a raw export.
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests. Host/CI never print an iron marker.
//!
//! One 512-byte sector five below the cloud-init seeds holds the schedule,
//! the HTTP target, and the last-run summary. A run PUTs the disk to that
//! target over the host LOM. The 16 KiB slice lives in `.bss`.
//!
//! `BACKUP_LOCK` is a leaf. Nothing under it takes PercLock, talks to the
//! NIC, or calls PERC I/O.

use core::cell::UnsafeCell;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::mgmt::iso_library::Sha256Stream;

pub const MAGIC: &[u8; 8] = b"RAYNUBKP";
const VERSION: u8 = 1;
const CHECK_OFF: usize = 508;
pub const PATH_MAX: usize = 96;
pub const TOKEN_MAX: usize = 96;
pub const ERR_MAX: usize = 48;
pub const INTERVAL_MIN: u32 = 15;
pub const INTERVAL_MAX: u32 = 10_080;
/// Bytes read from LD1 and offered to TCP in one poll step.
pub const SLICE: usize = 16 * 1024;
const STALL_MS: u64 = 30_000;
const HDR_CAP: usize = 512;
const RX_CAP: usize = 256;

pub const GET_PATH: &str = "/perc/backup";
pub const CONFIG_PATH: &str = "/perc/backup/config";
pub const RUN_PATH: &str = "/perc/backup/run";
pub const CANCEL_PATH: &str = "/perc/backup/cancel";
pub const BODY_MAX: usize = 512;
pub const JSON_CAP: usize = 768;

/// LBA of the backup sector: five below the seed sectors, strictly below
/// `name_lba` (`seed_lba - 4`), inside the high metadata reserve, never
/// LBA 0, and strictly above the firmware header.
pub fn backup_lba(spare_bytes: u64) -> Option<u64> {
    let lba = crate::mgmt::cloud_init::seed_lba(spare_bytes)?.checked_sub(5)?;
    let last = crate::mgmt::megaraid::spare_last_lba(spare_bytes)?;
    let floor = last
        .checked_add(1)?
        .checked_sub(crate::mgmt::megaraid::HIGH_META_RESERVE / 512)?;
    let header = crate::mgmt::fw_update::fw_map(spare_bytes)?.header_lba;
    let name = crate::mgmt::guest_name::name_lba(spare_bytes)?;
    (lba > 0 && lba >= floor && header < lba && lba < name).then_some(lba)
}

fn checksum(bytes: &[u8]) -> u32 {
    crate::raynu_f::tables::crc32(bytes)
}

/// Saved schedule, target, and last-run summary.
#[derive(Clone)]
pub struct Config {
    pub enabled: bool,
    pub disk_off: u64,
    pub interval_mins: u32,
    pub host_ip: [u8; 4],
    pub port: u16,
    pub path_len: u8,
    pub path: [u8; PATH_MAX],
    pub token_len: u8,
    pub token: [u8; TOKEN_MAX],
    pub last_unix: u64,
    pub last_bytes: u64,
    pub last_ok: bool,
    pub last_sha256: [u8; 32],
    pub last_err: [u8; ERR_MAX],
}

impl Config {
    pub const fn empty() -> Self {
        Self {
            enabled: false,
            disk_off: 0,
            interval_mins: 60,
            host_ip: [0; 4],
            port: 0,
            path_len: 0,
            path: [0; PATH_MAX],
            token_len: 0,
            token: [0; TOKEN_MAX],
            last_unix: 0,
            last_bytes: 0,
            last_ok: false,
            last_sha256: [0; 32],
            last_err: [0; ERR_MAX],
        }
    }

    pub fn path_bytes(&self) -> &[u8] {
        &self.path[..usize::from(self.path_len)]
    }

    pub fn token_bytes(&self) -> &[u8] {
        &self.token[..usize::from(self.token_len)]
    }

    pub fn has_token(&self) -> bool {
        self.token_len > 0
    }

    pub fn target_ready(&self) -> bool {
        self.port != 0 && self.path_len > 0 && self.host_ip != [0; 4]
    }

    fn err_str(&self) -> &str {
        let n = self
            .last_err
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(ERR_MAX);
        core::str::from_utf8(&self.last_err[..n]).unwrap_or("")
    }
}

/// 1..=96 printable ASCII starting with `/`. Whitespace, controls, `"`, and
/// `\` are refused so a path cannot split an HTTP header or break JSON.
pub fn path_ok(path: &[u8]) -> bool {
    if path.is_empty() || path.len() > PATH_MAX || path[0] != b'/' {
        return false;
    }
    path.iter()
        .all(|&c| (0x21..=0x7e).contains(&c) && c != b'"' && c != b'\\')
}

/// 0..=96 printable ASCII. Empty is allowed. CR, LF, and controls are refused.
pub fn token_ok(token: &[u8]) -> bool {
    token.len() <= TOKEN_MAX && token.iter().all(|&c| (0x21..=0x7e).contains(&c))
}

pub fn interval_ok(mins: u32) -> bool {
    mins == 0 || (INTERVAL_MIN..=INTERVAL_MAX).contains(&mins)
}

pub fn parse_ipv4(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut parts = s.split('.');
    for slot in &mut out {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 3 || (p.len() > 1 && p.starts_with('0')) {
            return None;
        }
        let mut v = 0u16;
        for c in p.bytes() {
            if !c.is_ascii_digit() {
                return None;
            }
            v = v * 10 + u16::from(c - b'0');
        }
        if v > 255 {
            return None;
        }
        *slot = v as u8;
    }
    if parts.next().is_some() || out == [0; 4] {
        return None;
    }
    Some(out)
}

fn put_err(dst: &mut [u8; ERR_MAX], msg: &str) {
    dst.fill(0);
    let b = msg.as_bytes();
    let n = b.len().min(ERR_MAX);
    dst[..n].copy_from_slice(&b[..n]);
}

pub fn encode(cfg: &Config, buf: &mut [u8; 512]) -> bool {
    if !interval_ok(cfg.interval_mins) {
        return false;
    }
    if cfg.path_len > 0 && !path_ok(cfg.path_bytes()) {
        return false;
    }
    if !token_ok(cfg.token_bytes()) {
        return false;
    }
    buf.fill(0);
    buf[..8].copy_from_slice(MAGIC);
    buf[8] = VERSION;
    buf[9] = u8::from(cfg.enabled);
    buf[10..12].copy_from_slice(&cfg.port.to_le_bytes());
    buf[12..16].copy_from_slice(&cfg.interval_mins.to_le_bytes());
    buf[16..24].copy_from_slice(&cfg.disk_off.to_le_bytes());
    buf[24..28].copy_from_slice(&cfg.host_ip);
    buf[28] = cfg.path_len;
    buf[29] = cfg.token_len;
    buf[32..32 + PATH_MAX].copy_from_slice(&cfg.path);
    buf[128..128 + TOKEN_MAX].copy_from_slice(&cfg.token);
    buf[224..232].copy_from_slice(&cfg.last_unix.to_le_bytes());
    buf[232..240].copy_from_slice(&cfg.last_bytes.to_le_bytes());
    buf[240] = u8::from(cfg.last_ok);
    buf[241..273].copy_from_slice(&cfg.last_sha256);
    buf[273..273 + ERR_MAX].copy_from_slice(&cfg.last_err);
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
    if buf[9] > 1 || buf[240] > 1 {
        return None;
    }
    let mut cfg = Config::empty();
    cfg.enabled = buf[9] == 1;
    cfg.port = u16::from_le_bytes(buf[10..12].try_into().ok()?);
    cfg.interval_mins = u32::from_le_bytes(buf[12..16].try_into().ok()?);
    cfg.disk_off = u64::from_le_bytes(buf[16..24].try_into().ok()?);
    cfg.host_ip.copy_from_slice(&buf[24..28]);
    cfg.path_len = buf[28];
    cfg.token_len = buf[29];
    if usize::from(cfg.path_len) > PATH_MAX || usize::from(cfg.token_len) > TOKEN_MAX {
        return None;
    }
    cfg.path.copy_from_slice(&buf[32..32 + PATH_MAX]);
    cfg.token.copy_from_slice(&buf[128..128 + TOKEN_MAX]);
    if cfg.path[usize::from(cfg.path_len)..]
        .iter()
        .any(|&b| b != 0)
        || cfg.token[usize::from(cfg.token_len)..]
            .iter()
            .any(|&b| b != 0)
    {
        return None;
    }
    if cfg.path_len > 0 && !path_ok(cfg.path_bytes()) {
        return None;
    }
    if !token_ok(cfg.token_bytes()) || !interval_ok(cfg.interval_mins) {
        return None;
    }
    cfg.last_unix = u64::from_le_bytes(buf[224..232].try_into().ok()?);
    cfg.last_bytes = u64::from_le_bytes(buf[232..240].try_into().ok()?);
    cfg.last_ok = buf[240] == 1;
    cfg.last_sha256.copy_from_slice(&buf[241..273]);
    cfg.last_err.copy_from_slice(&buf[273..273 + ERR_MAX]);
    Some(cfg)
}

/// True when `enabled && interval_mins >= 15` and `now` has reached the next slot.
pub fn schedule_due(cfg: &Config, now_unix: u64) -> bool {
    if !cfg.enabled || cfg.interval_mins < INTERVAL_MIN || !cfg.target_ready() {
        return false;
    }
    if cfg.last_unix == 0 {
        return true;
    }
    let wait = u64::from(cfg.interval_mins).saturating_mul(60);
    now_unix >= cfg.last_unix.saturating_add(wait)
}

/// Write a PUT request. `None` when the path or token would break the header.
pub fn write_put_headers(
    cfg: &Config,
    disk_bytes: u64,
    disk_off: u64,
    out: &mut [u8],
) -> Option<usize> {
    if !path_ok(cfg.path_bytes()) || !token_ok(cfg.token_bytes()) || cfg.port == 0 {
        return None;
    }
    let mut w = HdrBuf { b: out, n: 0 };
    w.s("PUT ")?;
    w.bytes(cfg.path_bytes())?;
    w.s(" HTTP/1.1\r\nHost: ")?;
    w.ip(cfg.host_ip)?;
    w.s(":")?;
    w.u(u64::from(cfg.port))?;
    w.s("\r\nContent-Type: application/octet-stream\r\nContent-Length: ")?;
    w.u(disk_bytes)?;
    w.s("\r\nX-Raynu-Disk-Off: ")?;
    w.u(disk_off)?;
    w.s("\r\nConnection: close\r\n")?;
    if cfg.has_token() {
        w.s("Authorization: Bearer ")?;
        w.bytes(cfg.token_bytes())?;
        w.s("\r\n")?;
    }
    w.s("\r\n")?;
    Some(w.n)
}

/// Status code from an HTTP/1.x status line. `None` until the line is complete.
pub fn parse_http_status(buf: &[u8]) -> Option<u16> {
    let line = buf.split(|&b| b == b'\n').next()?;
    if !buf.contains(&b'\n') {
        return None;
    }
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let rest = line
        .strip_prefix(b"HTTP/1.1 ")
        .or_else(|| line.strip_prefix(b"HTTP/1.0 "))?;
    if rest.len() < 3 || !rest[..3].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let code = u16::from(rest[0] - b'0') * 100
        + u16::from(rest[1] - b'0') * 10
        + u16::from(rest[2] - b'0');
    Some(code)
}

pub fn status_ok(code: u16) -> bool {
    matches!(code, 200 | 201 | 204)
}

struct HdrBuf<'a> {
    b: &'a mut [u8],
    n: usize,
}

impl HdrBuf<'_> {
    fn s(&mut self, t: &str) -> Option<()> {
        self.bytes(t.as_bytes())
    }
    fn bytes(&mut self, t: &[u8]) -> Option<()> {
        let end = self.n.checked_add(t.len())?;
        if end > self.b.len() {
            return None;
        }
        self.b[self.n..end].copy_from_slice(t);
        self.n = end;
        Some(())
    }
    fn u(&mut self, v: u64) -> Option<()> {
        let mut tmp = [0u8; 20];
        let n = crate::mgmt::host_clock::fmt_u64(v, &mut tmp);
        self.bytes(&tmp[..n])
    }
    fn ip(&mut self, ip: [u8; 4]) -> Option<()> {
        for (i, oct) in ip.iter().enumerate() {
            if i > 0 {
                self.s(".")?;
            }
            self.u(u64::from(*oct))?;
        }
        Some(())
    }
}

// ---- live state -----------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Connecting,
    Headers,
    Stream,
    Status,
}

struct Job {
    phase: Phase,
    disk_off: u64,
    bytes_sent: u64,
    bytes_total: u64,
    hdr: [u8; HDR_CAP],
    hdr_len: usize,
    hdr_off: usize,
    slice_len: usize,
    slice_off: usize,
    hashed: u64,
    rx: [u8; RX_CAP],
    rx_len: usize,
    started_ms: u64,
    last_progress_ms: u64,
    cancel: bool,
    connect_armed: bool,
    hasher: Sha256Stream,
}

impl Job {
    const fn idle() -> Self {
        Self {
            phase: Phase::Idle,
            disk_off: 0,
            bytes_sent: 0,
            bytes_total: 0,
            hdr: [0; HDR_CAP],
            hdr_len: 0,
            hdr_off: 0,
            slice_len: 0,
            slice_off: 0,
            hashed: 0,
            rx: [0; RX_CAP],
            rx_len: 0,
            started_ms: 0,
            last_progress_ms: 0,
            cancel: false,
            connect_armed: false,
            hasher: Sha256Stream::new(),
        }
    }

    fn running(&self) -> bool {
        self.phase != Phase::Idle
    }
}

struct Shared {
    cfg: Config,
    job: Job,
    gen: u32,
    dirty: bool,
}

struct Cell<T>(UnsafeCell<T>);
// SAFETY: `SHARED` is reached only under `BACKUP_LOCK`. The slice buffer is
// reached only by the core-0 stepper or serialized host tests.
unsafe impl<T> Sync for Cell<T> {}

static BACKUP_LOCK: AtomicBool = AtomicBool::new(false);
/// Set by `cancel()` so the LOM stepper can abort the socket after the job is idle.
static SOCK_ABORT: AtomicBool = AtomicBool::new(false);
static SHARED: Cell<Shared> = Cell(UnsafeCell::new(Shared {
    cfg: Config::empty(),
    job: Job::idle(),
    gen: 0,
    dirty: false,
}));
static SLICE_BUF: Cell<[u8; SLICE]> = Cell(UnsafeCell::new([0; SLICE]));

fn with_backup<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    while BACKUP_LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    // SAFETY: BACKUP_LOCK is held.
    let out = unsafe { f(&mut *SHARED.0.get()) };
    BACKUP_LOCK.store(false, Ordering::Release);
    out
}

fn slice_buf() -> &'static mut [u8; SLICE] {
    // SAFETY: only the core-0 stepper (or a serialized host test) uses it,
    // and never while BACKUP_LOCK is held.
    unsafe { &mut *SLICE_BUF.0.get() }
}

fn mark_dirty(sh: &mut Shared) {
    sh.gen = sh.gen.wrapping_add(1);
    sh.dirty = true;
}

/// Load the boot sector. A bad sector leaves the schedule empty.
pub fn restore(sector: &[u8]) -> bool {
    match decode(sector) {
        Some(cfg) => {
            with_backup(|sh| {
                sh.cfg = cfg;
                sh.job = Job::idle();
                sh.dirty = false;
            });
            true
        }
        None => {
            with_backup(|sh| {
                sh.cfg = Config::empty();
                sh.job = Job::idle();
                sh.dirty = false;
            });
            false
        }
    }
}

pub fn copy_dirty() -> Option<(u32, [u8; 512])> {
    with_backup(|sh| {
        if !sh.dirty {
            return None;
        }
        let mut sector = [0u8; 512];
        encode(&sh.cfg, &mut sector).then(|| (sh.gen, sector))
    })
}

pub fn ack_dirty(gen: u32) {
    with_backup(|sh| {
        if sh.gen == gen {
            sh.dirty = false;
        }
    });
}

pub fn config() -> Config {
    with_backup(|sh| sh.cfg.clone())
}

pub fn is_running() -> bool {
    with_backup(|sh| sh.job.running())
}

/// True while a run is reading `off`.
pub fn is_busy(off: u64) -> bool {
    with_backup(|sh| sh.job.running() && sh.job.disk_off == off)
}

#[cfg(test)]
pub fn reset_for_test() {
    restore(&[0u8; 512]);
    SOCK_ABORT.store(false, Ordering::Release);
}

/// True when `cancel()` asked the LOM stepper to abort the backup socket.
pub fn take_sock_abort() -> bool {
    SOCK_ABORT.swap(false, Ordering::AcqRel)
}

fn disk_present(off: u64) -> bool {
    off != 0 && crate::mgmt::disk_store::disk_size(off).is_some()
}

fn disk_bytes(off: u64) -> Option<u64> {
    if off == 0 {
        return None;
    }
    crate::mgmt::disk_store::disk_size(off)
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

/// Why a disk cannot be exported right now.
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
    if crate::mgmt::nfs_store::is_busy_disk(off) {
        return Some("nfs_busy");
    }
    if crate::mgmt::iscsi_store::is_busy_disk(off) {
        return Some("iscsi_busy");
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

fn audit(event: &str, off: u64, bytes: u64, sha: Option<&[u8; 32]>, err: &str) {
    let mut buf = [0u8; 192];
    let mut w = JsonBuf::new(&mut buf);
    w.s("RAYNU-V-AUDIT: ");
    w.s(event);
    w.s(" off=");
    w.u(off);
    if bytes > 0 || event.contains("Finished") {
        w.s(" bytes=");
        w.u(bytes);
    }
    if let Some(dig) = sha {
        let mut hex = [0u8; 64];
        hex32(dig, &mut hex);
        w.s(" sha256=");
        w.s(core::str::from_utf8(&hex[..16]).unwrap_or(""));
    }
    if !err.is_empty() {
        w.s(" err=");
        w.s(err);
    }
    let n = w.done();
    if let Ok(line) = core::str::from_utf8(&buf[..n]) {
        crate::boot::serial::write_line_nowait(line);
        #[cfg(test)]
        test_audits()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(line.into());
    }
}

#[cfg(test)]
fn test_audits() -> &'static std::sync::Mutex<std::vec::Vec<std::string::String>> {
    static AUDITS: std::sync::Mutex<std::vec::Vec<std::string::String>> =
        std::sync::Mutex::new(std::vec::Vec::new());
    &AUDITS
}

#[cfg(test)]
pub fn take_audits() -> std::vec::Vec<std::string::String> {
    let mut g = test_audits().lock().unwrap_or_else(|e| e.into_inner());
    core::mem::take(&mut *g)
}

fn finish_locked(sh: &mut Shared, ok: bool, err: &str, sha: [u8; 32], bytes: u64) -> FinishNote {
    let now = crate::mgmt::host_clock::wall_unix_now().unwrap_or(sh.cfg.last_unix);
    sh.cfg.last_unix = now;
    sh.cfg.last_bytes = bytes;
    sh.cfg.last_ok = ok;
    sh.cfg.last_sha256 = sha;
    put_err(&mut sh.cfg.last_err, if ok { "" } else { err });
    let off = sh.job.disk_off;
    sh.job = Job::idle();
    mark_dirty(sh);
    let mut note_err = [0u8; ERR_MAX];
    put_err(&mut note_err, err);
    FinishNote {
        ok,
        off,
        bytes,
        sha,
        err: note_err,
    }
}

struct FinishNote {
    ok: bool,
    off: u64,
    bytes: u64,
    sha: [u8; 32],
    err: [u8; ERR_MAX],
}

fn emit_finish_audit(note: FinishNote) {
    let err = {
        let n = note.err.iter().position(|&b| b == 0).unwrap_or(ERR_MAX);
        core::str::from_utf8(&note.err[..n]).unwrap_or("")
    };
    if note.ok {
        audit("BackupFinished", note.off, note.bytes, Some(&note.sha), "");
    } else if err == "canceled" {
        audit("BackupCanceled", note.off, note.bytes, None, err);
    } else {
        audit("BackupFailed", note.off, note.bytes, None, err);
    }
    crate::mgmt::megaraid::flush_backup();
}

/// Save schedule and target. `token`: `None` keeps the saved token.
pub fn save_config(
    enabled: bool,
    disk_off: u64,
    interval_mins: u32,
    host_ip: [u8; 4],
    port: u16,
    path: &[u8],
    token: Option<&[u8]>,
) -> Result<(), &'static str> {
    if !interval_ok(interval_mins) {
        return Err("badinterval");
    }
    if port == 0 {
        return Err("badport");
    }
    if host_ip == [0; 4] {
        return Err("badip");
    }
    if !path_ok(path) {
        return Err("badpath");
    }
    if let Some(tok) = token {
        if !token_ok(tok) {
            return Err("badtoken");
        }
    }
    if enabled && !disk_present(disk_off) {
        return Err("nodisk");
    }
    with_backup(|sh| {
        if sh.job.running() {
            return Err("busy");
        }
        sh.cfg.enabled = enabled;
        sh.cfg.disk_off = disk_off;
        sh.cfg.interval_mins = interval_mins;
        sh.cfg.host_ip = host_ip;
        sh.cfg.port = port;
        sh.cfg.path.fill(0);
        sh.cfg.path[..path.len()].copy_from_slice(path);
        sh.cfg.path_len = path.len() as u8;
        if let Some(tok) = token {
            sh.cfg.token.fill(0);
            sh.cfg.token[..tok.len()].copy_from_slice(tok);
            sh.cfg.token_len = tok.len() as u8;
        }
        mark_dirty(sh);
        Ok(())
    })?;
    crate::mgmt::megaraid::flush_backup();
    Ok(())
}

fn begin_run(disk_off: u64, scheduled: bool) -> Result<(), &'static str> {
    let bytes = disk_bytes(disk_off).ok_or("nodisk")?;
    if bytes == 0 || bytes % 512 != 0 {
        return Err("nodisk");
    }
    if let Some(why) = disk_guard(disk_off) {
        return Err(why);
    }
    with_backup(|sh| {
        if sh.job.running() {
            return Err("busy");
        }
        if !sh.cfg.target_ready() {
            return Err("unconfigured");
        }
        let mut hdr = [0u8; HDR_CAP];
        let n = write_put_headers(&sh.cfg, bytes, disk_off, &mut hdr).ok_or("badpath")?;
        sh.job = Job::idle();
        sh.job.phase = Phase::Connecting;
        sh.job.disk_off = disk_off;
        sh.job.bytes_total = bytes;
        sh.job.hdr = hdr;
        sh.job.hdr_len = n;
        sh.job.hasher = Sha256Stream::new();
        Ok(())
    })?;
    audit(
        "BackupStarted",
        disk_off,
        bytes,
        None,
        if scheduled { "scheduled" } else { "" },
    );
    Ok(())
}

/// Start a run of `disk_off` (or the saved disk). Manual trigger.
pub fn start_run(disk_off: Option<u64>) -> Result<(), &'static str> {
    let off = match disk_off {
        Some(v) => v,
        None => with_backup(|sh| sh.cfg.disk_off),
    };
    if !with_backup(|sh| sh.cfg.target_ready()) {
        return Err("unconfigured");
    }
    if !disk_present(off) {
        return Err("nodisk");
    }
    begin_run(off, false)
}

/// Cancel an in-flight run. Returns whether a run was active.
pub fn cancel() -> bool {
    let note = with_backup(|sh| {
        if !sh.job.running() {
            return None;
        }
        let bytes = sh.job.bytes_sent;
        Some(finish_locked(sh, false, "canceled", [0; 32], bytes))
    });
    if let Some(note) = note {
        emit_finish_audit(note);
        SOCK_ABORT.store(true, Ordering::Release);
        true
    } else {
        false
    }
}

/// Drop the saved disk when that extent is deleted.
pub fn forget_disk(off: u64) {
    let changed = with_backup(|sh| {
        if sh.cfg.disk_off != off {
            return false;
        }
        sh.cfg.enabled = false;
        sh.cfg.disk_off = 0;
        mark_dirty(sh);
        true
    });
    if changed {
        crate::mgmt::megaraid::flush_backup();
    }
}

/// When the schedule is due and the job is idle, start a run or record skip.
pub fn tick_schedule() {
    if is_running() {
        return;
    }
    let Some(now) = crate::mgmt::host_clock::wall_unix_now() else {
        return;
    };
    let cfg = config();
    if !schedule_due(&cfg, now) {
        return;
    }
    if !disk_present(cfg.disk_off) {
        with_backup(|sh| {
            sh.cfg.last_unix = now;
            sh.cfg.last_ok = false;
            put_err(&mut sh.cfg.last_err, "nodisk");
            mark_dirty(sh);
        });
        crate::mgmt::megaraid::flush_backup();
        return;
    }
    if let Some(why) = disk_guard(cfg.disk_off) {
        with_backup(|sh| {
            sh.cfg.last_unix = now;
            sh.cfg.last_ok = false;
            put_err(&mut sh.cfg.last_err, why);
            mark_dirty(sh);
        });
        audit("BackupFailed", cfg.disk_off, 0, None, why);
        crate::mgmt::megaraid::flush_backup();
        return;
    }
    let _ = begin_run(cfg.disk_off, true);
}

/// Host LOM client used by one backup poll step. Callers hold no BACKUP_LOCK.
pub trait ExportIo {
    fn connect(&mut self, ip: [u8; 4], port: u16) -> Result<(), &'static str>;
    fn is_up(&self) -> bool;
    fn send(&mut self, data: &[u8]) -> Result<usize, &'static str>;
    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, &'static str>;
    fn peer_closed(&self) -> bool;
    fn abort(&mut self);
    fn close(&mut self);
    fn read_disk(&mut self, spare_off: u64, at: u64, buf: &mut [u8]) -> bool;
    fn now_ms(&self) -> u64;
}

fn fail_run(io: &mut impl ExportIo, err: &str) {
    io.abort();
    let note = with_backup(|sh| {
        if !sh.job.running() {
            return None;
        }
        let bytes = sh.job.bytes_sent;
        Some(finish_locked(sh, false, err, [0; 32], bytes))
    });
    if let Some(note) = note {
        emit_finish_audit(note);
    }
}

fn succeed_run(io: &mut impl ExportIo) {
    io.close();
    let note = with_backup(|sh| {
        if !sh.job.running() {
            return None;
        }
        let bytes = sh.job.bytes_total;
        let sha: [u8; 32] = sh.job.hasher.finalize();
        Some(finish_locked(sh, true, "", sha, bytes))
    });
    if let Some(note) = note {
        emit_finish_audit(note);
    }
}

/// One bounded export step. Idle when no run is active.
pub fn tick_export(io: &mut impl ExportIo) {
    let snap = with_backup(|sh| {
        if !sh.job.running() {
            return None;
        }
        Some((
            sh.job.phase,
            sh.job.cancel,
            sh.cfg.host_ip,
            sh.cfg.port,
            sh.job.disk_off,
            sh.job.bytes_sent,
            sh.job.bytes_total,
            sh.job.hdr_off,
            sh.job.hdr_len,
            sh.job.slice_len,
            sh.job.slice_off,
            sh.job.last_progress_ms,
            sh.job.started_ms,
        ))
    });
    let Some((
        phase,
        _cancel,
        ip,
        port,
        disk_off,
        bytes_sent,
        bytes_total,
        _hdr_off,
        _hdr_len,
        slice_len,
        slice_off,
        last_progress,
        started,
    )) = snap
    else {
        return;
    };
    let now = io.now_ms();
    if started == 0 {
        with_backup(|sh| {
            if sh.job.running() && sh.job.started_ms == 0 {
                sh.job.started_ms = now;
                sh.job.last_progress_ms = now;
            }
        });
    }
    if _cancel {
        fail_run(io, "canceled");
        return;
    }
    if last_progress != 0 && now.saturating_sub(last_progress) > STALL_MS {
        fail_run(io, "timeout");
        return;
    }

    match phase {
        Phase::Idle => {}
        Phase::Connecting => {
            let armed = with_backup(|sh| sh.job.connect_armed);
            if !armed {
                if let Err(why) = io.connect(ip, port) {
                    fail_run(io, why);
                    return;
                }
                with_backup(|sh| {
                    if sh.job.running() {
                        sh.job.connect_armed = true;
                        sh.job.last_progress_ms = now;
                    }
                });
            }
            if io.is_up() {
                with_backup(|sh| {
                    if sh.job.running() {
                        sh.job.phase = Phase::Headers;
                        sh.job.last_progress_ms = now;
                    }
                });
            } else if io.peer_closed() {
                fail_run(io, "connect");
            }
        }
        Phase::Headers => {
            if !io.is_up() {
                if io.peer_closed() {
                    fail_run(io, "reset");
                }
                return;
            }
            let hdr = with_backup(|sh| {
                let mut h = [0u8; HDR_CAP];
                h[..sh.job.hdr_len].copy_from_slice(&sh.job.hdr[..sh.job.hdr_len]);
                (h, sh.job.hdr_off, sh.job.hdr_len)
            });
            if hdr.1 < hdr.2 {
                match io.send(&hdr.0[hdr.1..hdr.2]) {
                    Ok(0) => {}
                    Ok(n) => with_backup(|sh| {
                        if sh.job.running() {
                            sh.job.hdr_off = sh.job.hdr_off.saturating_add(n);
                            sh.job.last_progress_ms = now;
                            if sh.job.hdr_off >= sh.job.hdr_len {
                                sh.job.phase = Phase::Stream;
                            }
                        }
                    }),
                    Err(why) => fail_run(io, why),
                }
            } else {
                with_backup(|sh| {
                    if sh.job.running() {
                        sh.job.phase = Phase::Stream;
                    }
                });
            }
        }
        Phase::Stream => {
            let mut tmp = [0u8; 128];
            match io.recv(&mut tmp) {
                Ok(0) => {}
                Ok(n) => {
                    with_backup(|sh| {
                        if !sh.job.running() {
                            return;
                        }
                        let room = RX_CAP.saturating_sub(sh.job.rx_len);
                        let take = n.min(room);
                        let at = sh.job.rx_len;
                        sh.job.rx[at..at + take].copy_from_slice(&tmp[..take]);
                        sh.job.rx_len += take;
                        sh.job.phase = Phase::Status;
                        sh.job.last_progress_ms = now;
                    });
                    return;
                }
                Err(why) => {
                    fail_run(io, why);
                    return;
                }
            }
            if io.peer_closed() && !io.is_up() {
                // The target may answer before the body ends.
                with_backup(|sh| {
                    if sh.job.running() {
                        sh.job.phase = Phase::Status;
                    }
                });
                return;
            }
            if slice_off < slice_len {
                let buf = slice_buf();
                match io.send(&buf[slice_off..slice_len]) {
                    Ok(0) => {}
                    Ok(n) => with_backup(|sh| {
                        if sh.job.running() {
                            sh.job.slice_off = sh.job.slice_off.saturating_add(n);
                            sh.job.bytes_sent = sh.job.bytes_sent.saturating_add(n as u64);
                            sh.job.last_progress_ms = now;
                        }
                    }),
                    Err(why) => fail_run(io, why),
                }
                return;
            }
            if bytes_sent >= bytes_total {
                with_backup(|sh| {
                    if sh.job.running() {
                        sh.job.phase = Phase::Status;
                    }
                });
                return;
            }
            let remain = bytes_total.saturating_sub(bytes_sent);
            let mut want = (remain as usize).min(SLICE);
            want -= want % 512;
            if want == 0 {
                fail_run(io, "short");
                return;
            }
            let buf = slice_buf();
            // BACKUP_LOCK is not held. PercLock lives inside read_disk.
            if !io.read_disk(disk_off, bytes_sent, &mut buf[..want]) {
                fail_run(io, "read");
                return;
            }
            with_backup(|sh| {
                if sh.job.running() {
                    sh.job.hasher.update(&buf[..want]);
                    sh.job.hashed = sh.job.hashed.saturating_add(want as u64);
                    sh.job.slice_len = want;
                    sh.job.slice_off = 0;
                    sh.job.last_progress_ms = now;
                }
            });
        }
        Phase::Status => {
            let mut tmp = [0u8; 128];
            match io.recv(&mut tmp) {
                Ok(0) => {}
                Ok(n) => {
                    with_backup(|sh| {
                        if !sh.job.running() {
                            return;
                        }
                        let room = RX_CAP.saturating_sub(sh.job.rx_len);
                        let take = n.min(room);
                        let at = sh.job.rx_len;
                        sh.job.rx[at..at + take].copy_from_slice(&tmp[..take]);
                        sh.job.rx_len += take;
                        sh.job.last_progress_ms = now;
                    });
                }
                Err(why) => {
                    fail_run(io, why);
                    return;
                }
            }
            let (rx, rx_len) = with_backup(|sh| (sh.job.rx, sh.job.rx_len));
            if let Some(code) = parse_http_status(&rx[..rx_len]) {
                if status_ok(code) {
                    let done = with_backup(|sh| sh.job.bytes_sent >= sh.job.bytes_total);
                    if done {
                        succeed_run(io);
                    } else {
                        fail_run(io, "short");
                    }
                } else {
                    let mut msg = [0u8; 16];
                    let n = {
                        let mut w = HdrBuf { b: &mut msg, n: 0 };
                        let _ = w.s("http ");
                        let _ = w.u(u64::from(code));
                        w.n
                    };
                    let err = core::str::from_utf8(&msg[..n]).unwrap_or("http");
                    fail_run(io, err);
                }
                return;
            }
            if io.peer_closed() {
                fail_run(io, "eof");
            }
        }
    }
}

/// Firmware PERC read used by the LOM stepper. Host tests inject their own.
pub fn perc_read_slice(spare_off: u64, at: u64, buf: &mut [u8]) -> bool {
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
    crate::mgmt::megaraid::perc_spare_read(lba, buf)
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

pub fn status_json(out: &mut [u8]) -> usize {
    let (cfg, running, sent, total) = with_backup(|sh| {
        (
            sh.cfg.clone(),
            sh.job.running(),
            sh.job.bytes_sent,
            sh.job.bytes_total,
        )
    });
    let pct = if total == 0 {
        0
    } else {
        sent.saturating_mul(100) / total
    };
    let mut w = JsonBuf::new(out);
    w.s("{\"ok\":true,\"enabled\":");
    w.s(if cfg.enabled { "true" } else { "false" });
    w.s(",\"disk_off\":");
    w.u(cfg.disk_off);
    w.s(",\"interval_mins\":");
    w.u(u64::from(cfg.interval_mins));
    w.s(",\"host\":\"");
    let _ = write!(
        w,
        "{}.{}.{}.{}",
        cfg.host_ip[0], cfg.host_ip[1], cfg.host_ip[2], cfg.host_ip[3]
    );
    w.s("\",\"port\":");
    w.u(u64::from(cfg.port));
    w.s(",\"path\":\"");
    if let Ok(p) = core::str::from_utf8(cfg.path_bytes()) {
        w.s(p);
    }
    w.s("\",\"has_token\":");
    w.s(if cfg.has_token() { "true" } else { "false" });
    w.s(",\"running\":");
    w.s(if running { "true" } else { "false" });
    w.s(",\"bytes_sent\":");
    w.u(sent);
    w.s(",\"bytes_total\":");
    w.u(total);
    w.s(",\"pct\":");
    w.u(pct);
    w.s(",\"last_unix\":");
    w.u(cfg.last_unix);
    w.s(",\"last_bytes\":");
    w.u(cfg.last_bytes);
    w.s(",\"last_ok\":");
    w.s(if cfg.last_ok { "true" } else { "false" });
    w.s(",\"last_sha256\":\"");
    let mut hex = [0u8; 64];
    hex32(&cfg.last_sha256, &mut hex);
    w.s(core::str::from_utf8(&hex).unwrap_or(""));
    w.s("\",\"last_err\":\"");
    w.s(cfg.err_str());
    w.s("\"}");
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

pub struct ConfigBody<'a> {
    pub enabled: bool,
    pub disk_off: u64,
    pub interval_mins: u32,
    pub host: &'a str,
    pub port: u16,
    pub path: &'a str,
    pub token: Option<&'a str>,
}

pub fn parse_config(body: &str) -> Result<ConfigBody<'_>, &'static str> {
    if body.len() > BODY_MAX {
        return Err("badjson");
    }
    let mut j = Json {
        b: body.as_bytes(),
        i: 0,
    };
    let mut enabled = None;
    let mut disk_off = None;
    let mut interval = None;
    let mut host = None;
    let mut port = None;
    let mut path = None;
    let mut token = None;
    j.need(b'{')?;
    if !j.eat(b'}') {
        loop {
            let key = j.string()?;
            j.need(b':')?;
            match key {
                b"enabled" if enabled.is_none() => enabled = Some(j.bool()?),
                b"disk_off" if disk_off.is_none() => disk_off = Some(j.u64()?),
                b"interval_mins" if interval.is_none() => {
                    let v = j.u64()?;
                    if v > u64::from(u32::MAX) {
                        return Err("badinterval");
                    }
                    interval = Some(v as u32);
                }
                b"host" if host.is_none() => {
                    host = Some(core::str::from_utf8(j.string()?).map_err(|_| "badip")?)
                }
                b"port" if port.is_none() => {
                    let v = j.u64()?;
                    if v == 0 || v > 65535 {
                        return Err("badport");
                    }
                    port = Some(v as u16);
                }
                b"path" if path.is_none() => {
                    path = Some(core::str::from_utf8(j.string()?).map_err(|_| "badpath")?)
                }
                b"token" if token.is_none() => {
                    token = Some(core::str::from_utf8(j.string()?).map_err(|_| "badtoken")?)
                }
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
    Ok(ConfigBody {
        enabled: enabled.ok_or("badjson")?,
        disk_off: disk_off.ok_or("badjson")?,
        interval_mins: interval.ok_or("badinterval")?,
        host: host.ok_or("badip")?,
        port: port.ok_or("badport")?,
        path: path.ok_or("badpath")?,
        token,
    })
}

pub fn parse_run(body: &str) -> Result<Option<u64>, &'static str> {
    let t = body.trim();
    if t.is_empty() || t == "{}" {
        return Ok(None);
    }
    if t.len() > BODY_MAX {
        return Err("badjson");
    }
    let mut j = Json {
        b: t.as_bytes(),
        i: 0,
    };
    let mut off = None;
    j.need(b'{')?;
    if !j.eat(b'}') {
        loop {
            let key = j.string()?;
            j.need(b':')?;
            match key {
                b"disk_off" if off.is_none() => off = Some(j.u64()?),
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
    Ok(off)
}

#[derive(Debug, PartialEq, Eq)]
pub enum BackupHttp {
    NotMine,
    Unauthorized,
    BadMethod,
    Ready {
        status: u16,
        len: usize,
        body: [u8; JSON_CAP],
    },
}

fn refused(status: u16, why: &str) -> BackupHttp {
    let mut body = [0u8; JSON_CAP];
    let mut w = JsonBuf::new(&mut body);
    w.s("{\"ok\":false,\"reason\":\"");
    w.s(why);
    w.s("\"}");
    BackupHttp::Ready {
        status,
        len: w.done(),
        body,
    }
}

fn status_for(why: &str) -> u16 {
    match why {
        "nodisk" => 404,
        "busy" | "running" | "cloning" | "snapshotting" | "thin" | "nfs_busy" | "iscsi_busy" => 409,
        _ => 400,
    }
}

/// REST for `/perc/backup`, `/config`, `/run`, and `/cancel`.
pub fn backup_rest(
    method: crate::mgmt::api::RestMethod,
    path: &str,
    authed: bool,
    body: &str,
) -> BackupHttp {
    use crate::mgmt::api::RestMethod;
    let mine = matches!(path, GET_PATH | CONFIG_PATH | RUN_PATH | CANCEL_PATH);
    if !mine {
        return BackupHttp::NotMine;
    }
    if !authed {
        return BackupHttp::Unauthorized;
    }
    match (method, path) {
        (RestMethod::Get, GET_PATH) => {
            let mut buf = [0u8; JSON_CAP];
            let n = status_json(&mut buf);
            BackupHttp::Ready {
                status: 200,
                len: n,
                body: buf,
            }
        }
        (RestMethod::Post, CONFIG_PATH) => {
            let parsed = match parse_config(body) {
                Ok(v) => v,
                Err(why) => return refused(status_for(why), why),
            };
            let Some(ip) = parse_ipv4(parsed.host) else {
                return refused(400, "badip");
            };
            if !path_ok(parsed.path.as_bytes()) {
                return refused(400, "badpath");
            }
            if let Some(tok) = parsed.token {
                if !token_ok(tok.as_bytes()) {
                    return refused(400, "badtoken");
                }
            }
            match save_config(
                parsed.enabled,
                parsed.disk_off,
                parsed.interval_mins,
                ip,
                parsed.port,
                parsed.path.as_bytes(),
                parsed.token.map(str::as_bytes),
            ) {
                Ok(()) => {
                    let mut buf = [0u8; JSON_CAP];
                    let n = status_json(&mut buf);
                    BackupHttp::Ready {
                        status: 200,
                        len: n,
                        body: buf,
                    }
                }
                Err(why) => refused(status_for(why), why),
            }
        }
        (RestMethod::Post, RUN_PATH) => {
            let over = match parse_run(body) {
                Ok(v) => v,
                Err(why) => return refused(400, why),
            };
            match start_run(over) {
                Ok(()) => {
                    let mut buf = [0u8; JSON_CAP];
                    let reply = b"{\"ok\":true,\"started\":true}";
                    buf[..reply.len()].copy_from_slice(reply);
                    BackupHttp::Ready {
                        status: 200,
                        len: reply.len(),
                        body: buf,
                    }
                }
                Err(why) => refused(status_for(why), why),
            }
        }
        (RestMethod::Post, CANCEL_PATH) => {
            let canceled = cancel();
            let mut buf = [0u8; JSON_CAP];
            let mut w = JsonBuf::new(&mut buf);
            w.s("{\"ok\":true,\"canceled\":");
            w.s(if canceled { "true" } else { "false" });
            w.s("}");
            BackupHttp::Ready {
                status: 200,
                len: w.done(),
                body: buf,
            }
        }
        _ => BackupHttp::BadMethod,
    }
}

#[cfg(test)]
#[path = "backup_test.rs"]
mod backup_test;
