//! Guest disk and memory snapshots with revert (ADR-021 B16).
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests. Host/CI never print an iron marker.
//!
//! One snapshot is one hidden `DISK_FLAG_SNAPSHOT` extent:
//! `[0, disk)` guest disk, then for a live snapshot `[disk, disk + 1 MiB)`
//! `RAYNUMEM` envelope and `[disk + 1 MiB, ..)` guest RAM. The catalog is
//! one sector at [`snap_lba`].
//!
//! One job at a time, stepped from core 0 like `disk_clone`. The 64 KiB
//! scratch and the 1 MiB envelope live in `.bss`.
//!
//! `SNAP_LOCK` is a leaf: it is never held across PercLock,
//! `disk_store::LOCK`, `CLONE_LOCK`, or a `GuestLock`.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::guest::slot;
use crate::mgmt::megaraid::{PercPoll, PercSubmitErr, PercToken};
use crate::mgmt::{disk_clone, disk_store, guest_pause, megaraid};
use crate::vmx::guest_uefi::{self as vm, SnapShape};

const CHUNK: usize = vm::SNAP_CHUNK;
const MIB: u64 = 1024 * 1024;
/// Longest wait for a pause and its in-flight I/O.
const PAUSE_WAIT_SECS: u64 = 30;

// ── Catalog sector ──────────────────────────────────────────────────────

pub const MAX_SNAPS: usize = 8;
pub const NAME_MAX: usize = 12;
pub const HAS_MEM: u16 = 1 << 0;
pub const WINDOWS: u16 = 1 << 1;
const MAGIC: &[u8; 8] = b"RAYNUSNP";
const VERSION: u8 = 1;
const ROWS_OFF: usize = 16;
const ROW: usize = 60;
const SUM_OFF: usize = 508;
const _: () = assert!(ROWS_OFF + MAX_SNAPS * ROW <= SUM_OFF);

/// LBA of the catalog. `seed_lba - 1` is B17 `guest_pin` and
/// `seed_lba - 2` is B18 `guest_quota`. Inside the high metadata reserve,
/// never LBA 0.
pub fn snap_lba(spare_bytes: u64) -> Option<u64> {
    let lba = crate::mgmt::cloud_init::seed_lba(spare_bytes)?.checked_sub(3)?;
    let floor = (megaraid::spare_last_lba(spare_bytes)? + 1)
        .checked_sub(megaraid::HIGH_META_RESERVE / 512)?;
    (lba != 0 && lba >= floor).then_some(lba)
}

fn fnv1a(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0x811C_9DC5u32, |h, &b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

fn rd<const N: usize>(b: &[u8], at: usize) -> [u8; N] {
    let mut o = [0u8; N];
    o.copy_from_slice(&b[at..at + N]);
    o
}
fn rd16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(rd(b, at))
}
fn rd32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(rd(b, at))
}
fn rd64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(rd(b, at))
}
fn wr(b: &mut [u8], at: usize, v: &[u8]) {
    b[at..at + v.len()].copy_from_slice(v);
}

/// 1–12 bytes of `[A-Za-z0-9._-]`.
pub fn name_ok(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= NAME_MAX
        && name
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapRow {
    pub id: u32,
    pub guest_off: u64,
    pub snap_off: u64,
    pub created_unix: u64,
    pub disk_mib: u32,
    /// RAM image size. Zero for a disk-only snapshot.
    pub mem_mib: u32,
    pub flags: u16,
    pub vcpus: u8,
    pub name_len: u8,
    pub name: [u8; NAME_MAX],
}

impl SnapRow {
    pub const EMPTY: SnapRow = SnapRow {
        id: 0,
        guest_off: 0,
        snap_off: 0,
        created_unix: 0,
        disk_mib: 0,
        mem_mib: 0,
        flags: 0,
        vcpus: 0,
        name_len: 0,
        name: [0; NAME_MAX],
    };

    pub fn has_mem(&self) -> bool {
        self.flags & HAS_MEM != 0
    }
    pub fn windows(&self) -> bool {
        self.flags & WINDOWS != 0
    }
    pub fn name_str(&self) -> &str {
        core::str::from_utf8(&self.name[..(self.name_len as usize).min(NAME_MAX)]).unwrap_or("")
    }
    pub fn disk_bytes(&self) -> u64 {
        u64::from(self.disk_mib) * MIB
    }
    pub fn mem_bytes(&self) -> u64 {
        u64::from(self.mem_mib) * MIB
    }
    /// Bytes of the extent this row owns.
    pub fn extent_bytes(&self) -> u64 {
        if self.has_mem() {
            self.disk_bytes() + MIB + self.mem_bytes()
        } else {
            self.disk_bytes()
        }
    }

    fn valid(&self) -> bool {
        let n = self.name_len as usize;
        self.id != 0
            && disk_store::extent_lba0(self.guest_off).is_some()
            && disk_store::extent_lba0(self.snap_off).is_some()
            && self.guest_off != self.snap_off
            && self.disk_mib != 0
            && self.flags & !(HAS_MEM | WINDOWS) == 0
            && self.has_mem() == (self.mem_mib != 0)
            && (1..=slot::MAX_VCPUS as u8).contains(&self.vcpus)
            && n <= NAME_MAX
            && name_ok(&self.name[..n])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapTable {
    pub next_id: u32,
    pub count: u8,
    pub rows: [SnapRow; MAX_SNAPS],
}

impl SnapTable {
    pub const fn empty() -> Self {
        Self {
            next_id: 1,
            count: 0,
            rows: [SnapRow::EMPTY; MAX_SNAPS],
        }
    }

    pub fn rows(&self) -> &[SnapRow] {
        &self.rows[..self.count as usize]
    }

    pub fn insert(&mut self, row: SnapRow) -> Result<(), &'static str> {
        if self.count as usize >= MAX_SNAPS {
            return Err("snapfull");
        }
        if !row.valid() || self.rows().iter().any(|r| r.id == row.id || r.snap_off == row.snap_off) {
            return Err("bad");
        }
        self.rows[self.count as usize] = row;
        self.count += 1;
        Ok(())
    }

    pub fn remove(&mut self, id: u32) -> Option<SnapRow> {
        let n = self.count as usize;
        let i = self.rows().iter().position(|r| r.id == id)?;
        let row = self.rows[i];
        self.rows.copy_within(i + 1..n, i);
        self.rows[n - 1] = SnapRow::EMPTY;
        self.count -= 1;
        Some(row)
    }
}

pub fn encode_table(t: &SnapTable, buf: &mut [u8; 512]) -> bool {
    if t.count as usize > MAX_SNAPS || t.next_id == 0 {
        return false;
    }
    buf.fill(0);
    wr(buf, 0, MAGIC);
    buf[8] = VERSION;
    buf[9] = t.count;
    wr(buf, 12, &t.next_id.to_le_bytes());
    for (i, r) in t.rows().iter().enumerate() {
        if !r.valid() {
            return false;
        }
        let o = &mut buf[ROWS_OFF + i * ROW..ROWS_OFF + (i + 1) * ROW];
        wr(o, 0, &r.id.to_le_bytes());
        wr(o, 4, &r.guest_off.to_le_bytes());
        wr(o, 12, &r.snap_off.to_le_bytes());
        wr(o, 20, &r.created_unix.to_le_bytes());
        wr(o, 28, &r.disk_mib.to_le_bytes());
        wr(o, 32, &r.mem_mib.to_le_bytes());
        wr(o, 36, &r.flags.to_le_bytes());
        o[38] = r.vcpus;
        o[39] = r.name_len;
        wr(o, 40, &r.name[..r.name_len as usize]);
    }
    let sum = fnv1a(&buf[..SUM_OFF]);
    wr(buf, SUM_OFF, &sum.to_le_bytes());
    true
}

pub fn decode_table(buf: &[u8]) -> Option<SnapTable> {
    if buf.len() < 512 || &buf[..8] != MAGIC || buf[8] != VERSION {
        return None;
    }
    if rd32(buf, SUM_OFF) != fnv1a(&buf[..SUM_OFF]) {
        return None;
    }
    let count = buf[9] as usize;
    let mut t = SnapTable::empty();
    t.next_id = rd32(buf, 12);
    if count > MAX_SNAPS || t.next_id == 0 {
        return None;
    }
    for i in 0..count {
        let o = &buf[ROWS_OFF + i * ROW..ROWS_OFF + (i + 1) * ROW];
        let row = SnapRow {
            id: rd32(o, 0),
            guest_off: rd64(o, 4),
            snap_off: rd64(o, 12),
            created_unix: rd64(o, 20),
            disk_mib: rd32(o, 28),
            mem_mib: rd32(o, 32),
            flags: rd16(o, 36),
            vcpus: o[38],
            name_len: o[39],
            name: rd(o, 40),
        };
        if row.id >= t.next_id {
            return None;
        }
        t.insert(row).ok()?;
    }
    Some(t)
}

// ── RAYNUMEM envelope ───────────────────────────────────────────────────

pub const ENV_BYTES: usize = MIB as usize;
pub const ENV_HEADER: usize = 128;
const ENV_MAGIC: &[u8; 8] = b"RAYNUMEM";
const ENV_VERSION: u32 = 1;
const ENV_SUM: usize = 124;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Envelope {
    pub shape: SnapShape,
    pub pause_tsc: u64,
    pub tsc_offset_accum: u64,
    pub tsc_hz: u64,
    pub guest_off: u64,
    pub snap_id: u32,
    pub sections: u32,
    pub payload_len: u32,
}

fn env_crc(buf: &[u8], len: usize) -> u32 {
    use crate::raynu_f::tables::{crc32_feed, crc32_finish, crc32_start};
    crc32_finish(crc32_feed(crc32_feed(crc32_start(), &buf[..ENV_SUM]), &buf[ENV_HEADER..ENV_HEADER + len]))
}

/// Write the header over a payload already at `buf[ENV_HEADER..]`.
/// Returns the used length.
pub fn seal_envelope(e: &Envelope, buf: &mut [u8]) -> Option<usize> {
    let len = e.payload_len as usize;
    if buf.len() < ENV_HEADER || len > buf.len() - ENV_HEADER || ENV_HEADER + len > ENV_BYTES {
        return None;
    }
    buf[..ENV_HEADER].fill(0);
    wr(buf, 0, ENV_MAGIC);
    wr(buf, 8, &ENV_VERSION.to_le_bytes());
    wr(buf, 12, &(ENV_HEADER as u32).to_le_bytes());
    wr(buf, 16, &e.shape.ram_bytes.to_le_bytes());
    wr(buf, 24, &e.shape.above4g_bytes.to_le_bytes());
    wr(buf, 32, &e.pause_tsc.to_le_bytes());
    wr(buf, 40, &e.tsc_offset_accum.to_le_bytes());
    buf[48] = e.shape.up_mask;
    buf[49] = u8::from(e.shape.windows);
    buf[50] = u8::from(e.shape.handoff);
    buf[51] = u8::from(e.shape.firmware);
    buf[52] = e.shape.vcpus;
    wr(buf, 56, &e.sections.to_le_bytes());
    wr(buf, 60, &e.payload_len.to_le_bytes());
    wr(buf, 64, &e.shape.low_bytes.to_le_bytes());
    wr(buf, 72, &e.tsc_hz.to_le_bytes());
    wr(buf, 80, &e.guest_off.to_le_bytes());
    wr(buf, 88, &e.snap_id.to_le_bytes());
    let sum = env_crc(buf, len);
    wr(buf, ENV_SUM, &sum.to_le_bytes());
    Some(ENV_HEADER + len)
}

/// Used length named by a header, before the payload is read.
fn env_used(buf: &[u8]) -> Option<usize> {
    if buf.len() < ENV_HEADER
        || &buf[..8] != ENV_MAGIC
        || rd32(buf, 8) != ENV_VERSION
        || rd32(buf, 12) != ENV_HEADER as u32
    {
        return None;
    }
    let len = rd32(buf, 60) as usize;
    (len <= ENV_BYTES - ENV_HEADER).then_some(ENV_HEADER + len)
}

/// Verify magic, version, bounds, and CRC32.
pub fn open_envelope(buf: &[u8]) -> Option<Envelope> {
    let used = env_used(buf)?;
    if used > buf.len() || rd32(buf, ENV_SUM) != env_crc(buf, used - ENV_HEADER) {
        return None;
    }
    if buf[49..52].iter().any(|&b| b > 1) {
        return None;
    }
    let e = Envelope {
        shape: SnapShape {
            ram_bytes: rd64(buf, 16),
            above4g_bytes: rd64(buf, 24),
            low_bytes: rd64(buf, 64),
            up_mask: buf[48],
            windows: buf[49] == 1,
            handoff: buf[50] == 1,
            firmware: buf[51] == 1,
            vcpus: buf[52],
        },
        pause_tsc: rd64(buf, 32),
        tsc_offset_accum: rd64(buf, 40),
        sections: rd32(buf, 56),
        payload_len: rd32(buf, 60),
        tsc_hz: rd64(buf, 72),
        guest_off: rd64(buf, 80),
        snap_id: rd32(buf, 88),
    };
    let s = &e.shape;
    let sane = (1..=slot::MAX_VCPUS as u8).contains(&s.vcpus)
        && s.up_mask & 1 == 1
        && u32::from(s.up_mask) >> s.vcpus == 0
        && s.handoff
        && !s.firmware
        && s.low_bytes <= vm::SNAP_LOW_BYTES
        && s.above4g_bytes <= 1 << 40;
    sane.then_some(e)
}

/// TSC calibration moves slightly between host boots. 1% apart is another CPU.
fn tsc_hz_close(a: u64, b: u64) -> bool {
    a.abs_diff(b) <= a.max(b) / 100
}

fn mem_mib_of(shape: &SnapShape) -> u32 {
    shape.image_bytes().div_ceil(MIB) as u32
}

// ── Shared state ────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapState {
    Idle,
    Pausing,
    Disk,
    State,
    Memory,
    Done,
    Failed,
    Canceled,
}

impl SnapState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Pausing => "pausing",
            Self::Disk => "disk",
            Self::State => "state",
            Self::Memory => "memory",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
        }
    }

    fn active(self) -> bool {
        matches!(self, Self::Pausing | Self::Disk | Self::State | Self::Memory)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapOp {
    Create,
    Revert,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Io {
    Idle,
    Reading(PercToken),
    WriteReady,
    Writing(PercToken),
}

/// How a job that is winding down ends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Abort {
    None,
    Cancel,
    Fail(&'static str),
}

#[derive(Clone, Copy)]
struct Job {
    state: SnapState,
    op: SnapOp,
    row: SnapRow,
    /// The job holds a frozen guest and moves its memory.
    live: bool,
    slot: usize,
    slot_gen: u64,
    was_running: bool,
    shape: SnapShape,
    env: Envelope,
    /// Bytes of the envelope still to move. Zero until known.
    env_used: u64,
    /// Offset inside the current phase.
    at: u64,
    copied: u64,
    total: u64,
    io: Io,
    abort: Abort,
    /// A revert has started overwriting the guest disk.
    overwriting: bool,
    started_tsc: u64,
    reason: &'static str,
}

const NO_SHAPE: SnapShape = SnapShape {
    ram_bytes: 0,
    above4g_bytes: 0,
    low_bytes: 0,
    vcpus: 0,
    up_mask: 0,
    windows: false,
    handoff: false,
    firmware: false,
};

impl Job {
    const fn idle() -> Self {
        Self {
            state: SnapState::Idle,
            op: SnapOp::Create,
            row: SnapRow::EMPTY,
            live: false,
            slot: 0,
            slot_gen: 0,
            was_running: false,
            shape: NO_SHAPE,
            env: Envelope {
                shape: NO_SHAPE,
                pause_tsc: 0,
                tsc_offset_accum: 0,
                tsc_hz: 0,
                guest_off: 0,
                snap_id: 0,
                sections: 0,
                payload_len: 0,
            },
            env_used: 0,
            at: 0,
            copied: 0,
            total: 0,
            io: Io::Idle,
            abort: Abort::None,
            overwriting: false,
            started_tsc: 0,
            reason: "",
        }
    }

    fn enter(&mut self, state: SnapState) {
        self.state = state;
        self.at = 0;
        self.io = Io::Idle;
    }

    fn irreversible(&self) -> bool {
        self.op == SnapOp::Revert && self.overwriting
    }

    fn mode(&self) -> &'static str {
        if self.live {
            "live"
        } else {
            "disk_only"
        }
    }

    fn phase_len(&self) -> u64 {
        match self.state {
            SnapState::Disk => disk_span(self.row.disk_bytes()),
            SnapState::State => {
                if self.env_used == 0 {
                    CHUNK as u64
                } else {
                    self.env_used.next_multiple_of(CHUNK as u64)
                }
            }
            SnapState::Memory => self.row.mem_bytes(),
            _ => 0,
        }
    }

    /// Offset of the current phase inside the snapshot extent.
    fn phase_base(&self) -> u64 {
        match self.state {
            SnapState::State => self.row.disk_bytes(),
            SnapState::Memory => self.row.disk_bytes() + MIB,
            _ => 0,
        }
    }
}

struct Shared {
    table: SnapTable,
    job: Job,
    gen: u32,
    dirty: bool,
    /// The catalog sector could not be read. Creating would overwrite it.
    locked_out: bool,
}

struct Cell<T>(UnsafeCell<T>);
// SAFETY: `SHARED` is reached only under `SNAP_LOCK`. The two buffers are
// reached only by the core-0 stepper or serialized host tests.
// KANI-TARGET: snapshot shared cells (outside Proven Core).
unsafe impl<T> Sync for Cell<T> {}

// JUSTIFICATION: REST handlers, `disk_store`, and the stepper share one
// catalog and one job. Leaf spinlock, held for copies only.
static SNAP_LOCK: AtomicBool = AtomicBool::new(false);
static SHARED: Cell<Shared> = Cell(UnsafeCell::new(Shared {
    table: SnapTable::empty(),
    job: Job::idle(),
    gen: 0,
    dirty: false,
    locked_out: false,
}));
static SCRATCH: Cell<[u8; CHUNK]> = Cell(UnsafeCell::new([0; CHUNK]));
static ENVELOPE: Cell<[u8; ENV_BYTES]> = Cell(UnsafeCell::new([0; ENV_BYTES]));

fn with_snap<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    while SNAP_LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: SNAP_LOCK is held.
    // KANI-TARGET: snapshot mutex (outside Proven Core).
    let out = unsafe { f(&mut *SHARED.0.get()) };
    SNAP_LOCK.store(false, Ordering::Release);
    out
}

fn scratch() -> &'static mut [u8; CHUNK] {
    // SAFETY: only the core-0 stepper (or a serialized host test) uses it,
    // and never re-entrantly.
    // KANI-TARGET: snapshot scratch buffer (outside Proven Core).
    unsafe { &mut *SCRATCH.0.get() }
}

fn envelope() -> &'static mut [u8; ENV_BYTES] {
    // SAFETY: as `scratch`.
    // KANI-TARGET: snapshot envelope buffer (outside Proven Core).
    unsafe { &mut *ENVELOPE.0.get() }
}

fn mark_dirty(sh: &mut Shared) {
    sh.gen = sh.gen.wrapping_add(1);
    sh.dirty = true;
}

pub fn table() -> SnapTable {
    with_snap(|sh| sh.table)
}

pub fn count_for(off: u64) -> usize {
    with_snap(|sh| sh.table.rows().iter().filter(|r| r.guest_off == off).count())
}

pub fn has_snapshots(off: u64) -> bool {
    count_for(off) > 0
}

/// True while a job reads or writes the guest disk at `off`.
pub fn is_busy(off: u64) -> bool {
    with_snap(|sh| sh.job.state.active() && sh.job.row.guest_off == off)
}

/// True while a job holds `slot` frozen.
pub fn holds_slot(s: usize) -> bool {
    with_snap(|sh| sh.job.state.active() && sh.job.live && sh.job.slot == s)
}

pub fn is_any_busy() -> bool {
    with_snap(|sh| sh.job.state.active())
}

pub fn copy_dirty() -> Option<(u32, [u8; 512])> {
    let (gen, t) = with_snap(|sh| sh.dirty.then_some((sh.gen, sh.table)))?;
    let mut sector = [0u8; 512];
    encode_table(&t, &mut sector).then_some((gen, sector))
}

pub fn ack_dirty(gen: u32) {
    with_snap(|sh| {
        if sh.gen == gen {
            sh.dirty = false;
        }
    });
}

fn is_dirty() -> bool {
    with_snap(|sh| sh.dirty)
}

/// Boot load, after the disk table. `None` is a failed read. Returns the
/// rows kept. A row whose extents are gone is dropped. An extent no row
/// names is left from an interrupted create and is reclaimed, but only
/// when the catalog itself was read cleanly.
pub fn restore(sector: Option<&[u8; 512]>) -> usize {
    let decoded = sector.and_then(|b| decode_table(b));
    let foreign = sector.is_some_and(|b| &b[..8] == MAGIC) && decoded.is_none();
    if sector.is_none() || foreign {
        with_snap(|sh| {
            sh.table = SnapTable::empty();
            sh.dirty = false;
            sh.locked_out = true;
        });
        return 0;
    }
    let found = decoded.unwrap_or(SnapTable::empty());
    let mut kept = SnapTable::empty();
    kept.next_id = found.next_id;
    for r in found.rows() {
        if disk_store::snapshot_size(r.snap_off) == Some(r.extent_bytes())
            && disk_store::disk_size(r.guest_off).is_some()
        {
            let _ = kept.insert(*r);
        }
    }
    with_snap(|sh| {
        sh.table = kept;
        sh.dirty = false;
        sh.locked_out = false;
        if kept.count != found.count {
            mark_dirty(sh);
        }
    });
    let (exts, n) = disk_store::snapshot_extents();
    for &off in &exts[..n] {
        if !kept.rows().iter().any(|r| r.snap_off == off) {
            let _ = disk_store::delete_snapshot(off);
        }
    }
    kept.count as usize
}

/// The catalog could not be read at boot, so no job may start.
pub fn locked_out() -> bool {
    with_snap(|sh| sh.locked_out)
}

// ── Audit ───────────────────────────────────────────────────────────────

fn audit_line(event: &str, r: &SnapRow, mode: &str, buf: &mut [u8]) -> usize {
    let mut w = Out::new(buf);
    w.s("RAYNU-V-AUDIT: ");
    w.s(event);
    w.s(" id=");
    w.u(u64::from(r.id));
    w.s(" off=");
    w.u(r.guest_off);
    w.s(" name=");
    w.s(r.name_str());
    w.s(" mode=");
    w.s(mode);
    w.done()
}

fn audit(event: &str, r: &SnapRow, mode: &str) {
    let mut buf = [0u8; 160];
    let n = audit_line(event, r, mode, &mut buf);
    let line = core::str::from_utf8(&buf[..n]).unwrap_or("");
    #[cfg(feature = "uefi-bin")]
    crate::boot::serial::write_line_nowait(line);
    #[cfg(test)]
    test_io::AUDITS.lock().unwrap_or_else(|e| e.into_inner()).push(line.into());
    let _ = line;
}

fn row_mode(r: &SnapRow) -> &'static str {
    if r.has_mem() {
        "live"
    } else {
        "disk_only"
    }
}

// ── Block I/O ───────────────────────────────────────────────────────────

/// Non-blocking extent I/O. Production is the PERC MFI pool.
trait SnapIo {
    fn read(&mut self, ext: u64, size: u64, rel: u64, len: usize) -> Result<PercToken, PercSubmitErr>;
    fn write(&mut self, ext: u64, size: u64, rel: u64, data: &[u8]) -> Result<PercToken, PercSubmitErr>;
    fn poll(&mut self, t: PercToken) -> PercPoll;
    fn finish(&mut self, t: PercToken, dst: Option<&mut [u8]>) -> bool;
    fn orphan(&mut self, t: PercToken);
    fn flush(&mut self) -> bool;
    fn flush_catalog(&mut self) -> bool;
}

struct PercIo;

impl SnapIo for PercIo {
    fn read(&mut self, ext: u64, size: u64, rel: u64, len: usize) -> Result<PercToken, PercSubmitErr> {
        megaraid::perc_async_submit_extent_read(ext, size, rel, len)
    }
    fn write(&mut self, ext: u64, size: u64, rel: u64, data: &[u8]) -> Result<PercToken, PercSubmitErr> {
        megaraid::perc_async_submit_extent_write(ext, size, rel, data)
    }
    fn poll(&mut self, t: PercToken) -> PercPoll {
        megaraid::perc_async_poll(t)
    }
    fn finish(&mut self, t: PercToken, dst: Option<&mut [u8]>) -> bool {
        megaraid::perc_async_finish_and_release(t, dst)
    }
    fn orphan(&mut self, t: PercToken) {
        megaraid::perc_async_orphan(t);
    }
    fn flush(&mut self) -> bool {
        if cfg!(all(target_os = "uefi", feature = "uefi-bin")) {
            megaraid::perc_spare_flush()
        } else {
            true
        }
    }
    fn flush_catalog(&mut self) -> bool {
        flush_catalog()
    }
}

fn flush_catalog() -> bool {
    megaraid::flush_guest_snap();
    !is_dirty()
}

// ── Starting a job ──────────────────────────────────────────────────────

fn slot_of(off: u64) -> Option<usize> {
    crate::mgmt::guest_slots::slot_running(crate::mgmt::perc_boot_choice::VmcsGuest::Tail(off))
}

fn admit() -> Result<(), &'static str> {
    if is_any_busy() {
        return Err("busy");
    }
    if disk_clone::is_any_busy() {
        return Err("clone_busy");
    }
    if locked_out() {
        return Err("catalog");
    }
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    if !megaraid::perc_async_ready() {
        return Err("unready");
    }
    Ok(())
}

fn guest_disk(off: u64) -> Result<u64, &'static str> {
    let bytes = disk_store::disk_size(off).ok_or("nodisk")?;
    if disk_store::is_template(off) {
        return Err("template");
    }
    if crate::mgmt::thin_store::is_thin(off) {
        return Err("thin");
    }
    if disk_clone::is_busy(off) || disk_store::is_cloning_extent(off) {
        return Err("cloning");
    }
    if crate::mgmt::backup::is_busy(off) {
        return Err("backing_up");
    }
    if crate::mgmt::nfs_store::is_busy_disk(off) {
        return Err("nfs_busy");
    }
    if crate::mgmt::iscsi_store::is_busy_disk(off) {
        return Err("iscsi_busy");
    }
    if bytes == 0 || bytes % MIB != 0 || bytes / MIB > u64::from(u32::MAX) {
        return Err("align");
    }
    Ok(bytes)
}

fn live_shape(s: usize) -> Result<SnapShape, &'static str> {
    if !vm::snap_os_ready(s) || guest_pause::in_firmware_phase(s) {
        return Err("firmware");
    }
    if !guest_pause::tsc_ok() {
        return Err("tsc");
    }
    if slot::with_slot(s, crate::mgmt::perc_boot_choice::stop_pending) {
        return Err("stopped");
    }
    Ok(vm::snap_shape(s))
}

/// Freeze `s` for `job`. A guest the operator paused stays paused after.
fn freeze(job: &mut Job, s: usize, shape: SnapShape) -> Result<(), &'static str> {
    use guest_pause::{PauseRefuse, PauseState};
    let st = guest_pause::state_of(s);
    job.was_running = match st {
        PauseState::Stopped => return Err("stopped"),
        PauseState::Running => {
            guest_pause::request_pause(s, true).map_err(|e| match e {
                PauseRefuse::Firmware => "firmware",
                PauseRefuse::Tsc => "tsc",
                _ => "busy",
            })?;
            true
        }
        PauseState::Pausing => false,
        // A resume the operator just asked for has not run yet. Take it
        // over so the guest is released when the job ends.
        PauseState::Paused => guest_pause::take_resume(s),
    };
    job.live = true;
    job.slot = s;
    job.slot_gen = slot::slot_gen(s);
    job.shape = shape;
    job.enter(SnapState::Pausing);
    Ok(())
}

/// Bytes of the disk phase. Host tests that boot a guest need a disk past
/// 8 GiB and copy only its head.
fn disk_span(bytes: u64) -> u64 {
    #[cfg(test)]
    {
        let cap = test_io::DISK_CAP.load(Ordering::Acquire);
        if cap != 0 {
            return bytes.min(cap);
        }
    }
    bytes
}

fn install(mut job: Job) {
    job.started_tsc = crate::arch::cpu::rdtsc();
    with_snap(|sh| sh.job = job);
}

/// Start a snapshot of the guest disk at `off`. Returns its id.
pub fn start_create(off: u64, name: &str, memory: bool) -> Result<u32, &'static str> {
    if !name_ok(name.as_bytes()) {
        return Err("name");
    }
    let disk_bytes = guest_disk(off)?;
    admit()?;
    let running = slot_of(off);
    let live = match (memory, running) {
        (true, None) => return Err("stopped"),
        (false, Some(_)) => return Err("running"),
        (false, None) if disk_store::busy(off) => return Err("running"),
        (false, None) => None,
        (true, Some(s)) => Some((s, live_shape(s)?)),
    };
    let t = table();
    if t.count as usize >= MAX_SNAPS || t.next_id == u32::MAX {
        return Err("snapfull");
    }
    let mut job = Job::idle();
    job.op = SnapOp::Create;
    job.row = SnapRow {
        id: t.next_id,
        guest_off: off,
        created_unix: crate::mgmt::host_clock::wall_unix_now().unwrap_or(0),
        disk_mib: (disk_bytes / MIB) as u32,
        vcpus: crate::mgmt::guest_cpu::count(off).clamp(1, slot::MAX_VCPUS as u8),
        flags: if crate::mgmt::guest_cpu::is_windows(off) { WINDOWS } else { 0 },
        name_len: name.len() as u8,
        ..SnapRow::EMPTY
    };
    job.row.name[..name.len()].copy_from_slice(name.as_bytes());
    if let Some((_, shape)) = live {
        job.row.mem_mib = mem_mib_of(&shape);
        job.row.vcpus = shape.vcpus;
        job.row.flags = HAS_MEM | if shape.windows { WINDOWS } else { 0 };
    }
    let total = job.row.extent_bytes();
    let ext = disk_store::carve_snapshot(total / MIB).map_err(|e| match e {
        "unattached" => "nodisk",
        "commit" | "zero" => "io",
        _ => "full",
    })?;
    job.row.snap_off = ext.spare_off;
    job.total = total;
    job.enter(SnapState::Disk);
    if let Some((s, shape)) = live {
        if let Err(e) = freeze(&mut job, s, shape) {
            let _ = disk_store::delete_snapshot(ext.spare_off);
            return Err(e);
        }
    }
    with_snap(|sh| sh.table.next_id = t.next_id + 1);
    install(job);
    Ok(t.next_id)
}

fn find(id: u32) -> Option<SnapRow> {
    with_snap(|sh| sh.table.rows().iter().find(|r| r.id == id).copied())
}

/// Start reverting snapshot `id`. Returns the mode: `live` or `disk_only`.
pub fn start_revert(id: u32, disk_only: bool) -> Result<&'static str, &'static str> {
    let row = find(id).ok_or("nosnap")?;
    admit()?;
    if guest_disk(row.guest_off)? != row.disk_bytes() {
        return Err("mismatch");
    }
    if disk_store::snapshot_size(row.snap_off) != Some(row.extent_bytes()) {
        return Err("mismatch");
    }
    let mut job = Job::idle();
    job.op = SnapOp::Revert;
    job.row = row;
    job.total = row.disk_bytes();
    job.enter(SnapState::Disk);
    match slot_of(row.guest_off) {
        Some(_) if disk_only || !row.has_mem() => return Err("running"),
        Some(s) => {
            let shape = live_shape(s)?;
            if shape.vcpus != row.vcpus
                || shape.windows != row.windows()
                || mem_mib_of(&shape) != row.mem_mib
            {
                return Err("mismatch");
            }
            job.total = row.extent_bytes();
            freeze(&mut job, s, shape)?;
        }
        None if disk_store::busy(row.guest_off) => return Err("running"),
        None => {}
    }
    install(job);
    Ok(job.mode())
}

pub fn delete(id: u32) -> Result<(), &'static str> {
    let row = find(id).ok_or("nosnap")?;
    if with_snap(|sh| sh.job.state.active() && sh.job.row.id == id) {
        return Err("busy");
    }
    // The row goes first, so a crash leaves an orphan extent, never a row
    // that names freed space.
    with_snap(|sh| {
        sh.table.remove(id);
        mark_dirty(sh);
    });
    if !flush_catalog() {
        with_snap(|sh| {
            let _ = sh.table.insert(row);
            mark_dirty(sh);
        });
        return Err("io");
    }
    let _ = disk_store::delete_snapshot(row.snap_off);
    audit("GuestSnapshotDeleted", &row, row_mode(&row));
    Ok(())
}

/// Cancel the job. A revert cannot stop once it overwrites the disk.
pub fn cancel() -> Result<(), &'static str> {
    cancel_with(&mut PercIo)
}

fn cancel_with(io: &mut dyn SnapIo) -> Result<(), &'static str> {
    let mut job = with_snap(|sh| sh.job);
    if !job.state.active() {
        return Err("idle");
    }
    if job.irreversible() {
        return Err("revert_irreversible");
    }
    if job.abort == Abort::None {
        job.abort = Abort::Cancel;
    }
    wind_down(&mut job, io);
    with_snap(|sh| sh.job = job);
    Ok(())
}

// ── Ending a job ────────────────────────────────────────────────────────

fn same_guest(job: &Job) -> bool {
    slot::is_on(job.slot)
        && slot::slot_gen(job.slot) == job.slot_gen
        && slot_of(job.row.guest_off) == Some(job.slot)
}

/// Give the guest back. False while a pause this job asked for is landing.
fn release(job: &Job) -> bool {
    if !job.live || !job.was_running || !same_guest(job) {
        return true;
    }
    if guest_pause::pause_pending(job.slot) {
        return false;
    }
    let _ = guest_pause::request_resume(job.slot, true);
    true
}

/// Finish an aborted job once no write is in flight.
fn wind_down(job: &mut Job, io: &mut dyn SnapIo) -> bool {
    match job.io {
        Io::Writing(t) => match io.poll(t) {
            PercPoll::Pending => return false,
            PercPoll::TimedOut => io.orphan(t),
            PercPoll::Done { .. } => {
                let _ = io.finish(t, None);
            }
        },
        Io::Reading(t) => io.orphan(t),
        Io::Idle | Io::WriteReady => {}
    }
    job.io = Io::Idle;
    if let Abort::Fail(why) = job.abort {
        job.reason = why;
    }
    if job.irreversible() {
        // The guest is half reverted. Leave it frozen for the operator.
        if job.live {
            job.reason = "torn";
        }
    } else if !release(job) {
        if !pause_expired(job) {
            return false;
        }
        guest_pause::withdraw_pause(job.slot);
    }
    if job.op == SnapOp::Create {
        let _ = disk_store::delete_snapshot(job.row.snap_off);
    }
    job.state = if job.abort == Abort::Cancel {
        SnapState::Canceled
    } else {
        SnapState::Failed
    };
    true
}

fn fail(job: &mut Job, io: &mut dyn SnapIo, why: &'static str) -> bool {
    job.abort = Abort::Fail(why);
    wind_down(job, io);
    false
}

fn complete(job: &mut Job, io: &mut dyn SnapIo) -> bool {
    if !io.flush() {
        return fail(job, io, "io");
    }
    if job.op == SnapOp::Create {
        let row = job.row;
        if with_snap(|sh| {
            sh.table.insert(row)?;
            mark_dirty(sh);
            Ok::<(), &'static str>(())
        })
        .is_err()
        {
            return fail(job, io, "snapfull");
        }
        if !io.flush_catalog() {
            with_snap(|sh| {
                sh.table.remove(row.id);
                mark_dirty(sh);
            });
            return fail(job, io, "io");
        }
        audit("GuestSnapshotCreated", &row, job.mode());
    } else {
        audit("GuestSnapshotReverted", &job.row, job.mode());
    }
    release(job);
    job.copied = job.total;
    job.state = SnapState::Done;
    false
}

// ── Stepping a job ──────────────────────────────────────────────────────

fn pause_expired(job: &Job) -> bool {
    #[cfg(test)]
    if test_io::EXPIRE.load(Ordering::Acquire) {
        return true;
    }
    let hz = crate::boot::raynu_f_flag::tsc_hz();
    let hz = if hz == 0 { 2_100_000_000 } else { hz };
    crate::arch::cpu::rdtsc().wrapping_sub(job.started_tsc) > hz * PAUSE_WAIT_SECS
}

/// Advance the job by at most `max_steps` chunks.
fn run(max_steps: usize, io: &mut dyn SnapIo) {
    let mut job = with_snap(|sh| sh.job);
    if !job.state.active() {
        return;
    }
    for _ in 0..max_steps {
        if !step(&mut job, io) {
            break;
        }
    }
    with_snap(|sh| sh.job = job);
}

/// One step. False ends this tick.
fn step(job: &mut Job, io: &mut dyn SnapIo) -> bool {
    if job.abort != Abort::None {
        wind_down(job, io);
        return false;
    }
    if job.live {
        if !same_guest(job) {
            return fail(job, io, "stopped");
        }
        if job.state != SnapState::Pausing && !guest_pause::is_paused(job.slot) {
            return fail(job, io, "unpaused");
        }
        if !vm::snap_can_enter() {
            return false;
        }
    }
    match job.state {
        SnapState::Pausing => step_pause(job, io),
        SnapState::State if job.op == SnapOp::Create && job.env_used == 0 => capture(job, io),
        _ if job.at >= job.phase_len() => next_phase(job, io),
        _ => step_io(job, io),
    }
}

fn step_pause(job: &mut Job, io: &mut dyn SnapIo) -> bool {
    let ready = guest_pause::is_paused(job.slot) && vm::snap_drain(job.slot) == Some(0);
    if !ready {
        if pause_expired(job) {
            return fail(job, io, "pause_timeout");
        }
        return false;
    }
    let shape = vm::snap_shape(job.slot);
    if shape.image_bytes() != job.shape.image_bytes() || shape.vcpus != job.shape.vcpus {
        return fail(job, io, "mismatch");
    }
    job.shape = shape;
    // A revert proves the envelope before it overwrites the disk.
    job.enter(if job.op == SnapOp::Create {
        SnapState::Disk
    } else {
        SnapState::State
    });
    true
}

fn capture(job: &mut Job, io: &mut dyn SnapIo) -> bool {
    let buf = envelope();
    let Some(n) = vm::snap_capture(job.slot, &mut buf[ENV_HEADER..]) else {
        return fail(job, io, "state");
    };
    let env = Envelope {
        shape: job.shape,
        pause_tsc: guest_pause::PAUSE_TSC.of(job.slot).load(Ordering::Acquire),
        tsc_offset_accum: guest_pause::TSC_OFFSET_ACCUM.of(job.slot).load(Ordering::Acquire),
        tsc_hz: crate::boot::raynu_f_flag::tsc_hz(),
        guest_off: job.row.guest_off,
        snap_id: job.row.id,
        sections: vm::SNAP_SECTIONS,
        payload_len: n as u32,
    };
    let Some(used) = seal_envelope(&env, buf) else {
        return fail(job, io, "state");
    };
    buf[used..used.next_multiple_of(CHUNK)].fill(0);
    job.env = env;
    job.env_used = used as u64;
    true
}

fn verify(job: &mut Job) -> Result<(), &'static str> {
    let buf = envelope();
    let env = open_envelope(buf).ok_or("corrupt")?;
    if env.guest_off != job.row.guest_off
        || env.snap_id != job.row.id
        || mem_mib_of(&env.shape) != job.row.mem_mib
    {
        return Err("corrupt");
    }
    if env.sections != vm::SNAP_SECTIONS {
        return Err("version");
    }
    if env.shape != job.shape || !tsc_hz_close(env.tsc_hz, crate::boot::raynu_f_flag::tsc_hz()) {
        return Err("mismatch");
    }
    let payload = &buf[ENV_HEADER..ENV_HEADER + env.payload_len as usize];
    if vm::snap_check(job.slot, payload) != Some(true) {
        return Err("mismatch");
    }
    job.env = env;
    Ok(())
}

fn next_phase(job: &mut Job, io: &mut dyn SnapIo) -> bool {
    match (job.op, job.state) {
        (_, SnapState::Disk) if !job.live => complete(job, io),
        (SnapOp::Create, SnapState::Disk) => {
            job.enter(SnapState::State);
            true
        }
        (SnapOp::Create, SnapState::State) => {
            job.copied += MIB - job.at;
            job.enter(SnapState::Memory);
            true
        }
        (SnapOp::Revert, SnapState::State) => {
            if let Err(why) = verify(job) {
                return fail(job, io, why);
            }
            job.copied += MIB - job.at;
            job.enter(SnapState::Disk);
            true
        }
        (SnapOp::Revert, SnapState::Disk) => {
            job.enter(SnapState::Memory);
            true
        }
        (SnapOp::Create, _) => complete(job, io),
        (SnapOp::Revert, _) => {
            let payload = &envelope()[ENV_HEADER..ENV_HEADER + job.env.payload_len as usize];
            // Flush last so it also covers the EPT BAR traps `snap_apply` sets.
            if vm::snap_apply(job.slot, payload, job.env.pause_tsc, job.env.tsc_offset_accum)
                != Some(true)
                || vm::snap_flush_tlb(job.slot).is_none()
            {
                return fail(job, io, "state");
            }
            complete(job, io)
        }
    }
}

/// Bytes of this chunk that hold guest RAM. The tail of the last chunk is pad.
fn ram_len(job: &Job) -> usize {
    job.shape.image_bytes().saturating_sub(job.at).min(CHUNK as u64) as usize
}

fn advance(job: &mut Job) -> bool {
    job.at += CHUNK as u64;
    job.copied += CHUNK as u64;
    job.io = Io::Idle;
    true
}

fn submitted(job: &mut Job, io: &mut dyn SnapIo, r: Result<PercToken, PercSubmitErr>, write: bool) -> Option<bool> {
    match r {
        Ok(t) => {
            job.io = if write { Io::Writing(t) } else { Io::Reading(t) };
            None
        }
        Err(PercSubmitErr::Full) => Some(false),
        Err(_) => Some(fail(job, io, "io")),
    }
}

/// `(extent, size, offset)` this chunk is read from, or `None` when the
/// bytes come from memory.
fn source(job: &Job) -> Option<(u64, u64, u64)> {
    let r = &job.row;
    match (job.op, job.state) {
        (SnapOp::Revert, _) => Some((r.snap_off, r.extent_bytes(), job.phase_base() + job.at)),
        (SnapOp::Create, SnapState::Disk) => Some((r.guest_off, r.disk_bytes(), job.at)),
        _ => None,
    }
}

fn target(job: &Job) -> Option<(u64, u64, u64)> {
    let r = &job.row;
    match (job.op, job.state) {
        (SnapOp::Create, _) => Some((r.snap_off, r.extent_bytes(), job.phase_base() + job.at)),
        (SnapOp::Revert, SnapState::Disk) => Some((r.guest_off, r.disk_bytes(), job.at)),
        _ => None,
    }
}

fn step_io(job: &mut Job, io: &mut dyn SnapIo) -> bool {
    let buf = scratch();
    let at = job.at as usize;
    loop {
        match job.io {
            Io::Idle => {
                if let Some((ext, size, rel)) = source(job) {
                    let r = io.read(ext, size, rel, CHUNK);
                    if let Some(stop) = submitted(job, io, r, false) {
                        return stop;
                    }
                    continue;
                }
                if job.state == SnapState::State {
                    buf.copy_from_slice(&envelope()[at..at + CHUNK]);
                } else {
                    let n = ram_len(job);
                    buf[n..].fill(0);
                    if n > 0 && vm::snap_read_ram(job.slot, &job.shape, job.at, &mut buf[..n]) != Some(true) {
                        return fail(job, io, "memory");
                    }
                }
                job.io = Io::WriteReady;
            }
            Io::Reading(t) => match io.poll(t) {
                PercPoll::Pending => return false,
                PercPoll::TimedOut => {
                    io.orphan(t);
                    job.io = Io::Idle;
                    return fail(job, io, "io");
                }
                PercPoll::Done { ok } => {
                    let got = io.finish(t, Some(&mut buf[..]));
                    job.io = Io::Idle;
                    if !ok || !got {
                        return fail(job, io, "io");
                    }
                    job.io = Io::WriteReady;
                }
            },
            Io::WriteReady => {
                if let Some((ext, size, rel)) = target(job) {
                    let r = io.write(ext, size, rel, &buf[..]);
                    if r.is_ok() && job.op == SnapOp::Revert {
                        job.overwriting = true;
                    }
                    if let Some(stop) = submitted(job, io, r, true) {
                        return stop;
                    }
                    continue;
                }
                if job.state == SnapState::State {
                    let env = envelope();
                    env[at..at + CHUNK].copy_from_slice(&buf[..]);
                    if at == 0 {
                        let Some(used) = env_used(&env[..]) else {
                            return fail(job, io, "corrupt");
                        };
                        job.env_used = used as u64;
                    }
                } else {
                    let n = ram_len(job);
                    if n > 0 && vm::snap_write_ram(job.slot, &job.shape, job.at, &buf[..n]) != Some(true) {
                        return fail(job, io, "memory");
                    }
                }
                return advance(job);
            }
            Io::Writing(t) => match io.poll(t) {
                PercPoll::Pending => return false,
                PercPoll::TimedOut => {
                    io.orphan(t);
                    job.io = Io::Idle;
                    return fail(job, io, "io");
                }
                PercPoll::Done { ok } => {
                    let done = io.finish(t, None);
                    job.io = Io::Idle;
                    if !ok || !done {
                        return fail(job, io, "io");
                    }
                    return advance(job);
                }
            },
        }
    }
}

/// Steps per tick: one while any guest is executing, sixteen otherwise.
pub fn steps_per_tick(guests_running: bool) -> usize {
    if guests_running {
        1
    } else {
        16
    }
}

fn any_guest_running() -> bool {
    (0..slot::MAX_GUESTS).any(|s| slot::is_on(s) && !guest_pause::is_paused(s))
}

/// Advance the background job. Cheap when idle.
pub fn tick_snap() {
    if !is_any_busy() {
        return;
    }
    let steps = steps_per_tick(any_guest_running());
    #[cfg(any(feature = "uefi-bin", test))]
    if megaraid::perc_async_ready() {
        run(steps, &mut PercIo);
    }
    #[cfg(not(any(feature = "uefi-bin", test)))]
    let _ = steps;
}

// ── JSON ────────────────────────────────────────────────────────────────

/// Room for eight worst-case rows and the job.
pub const LIST_CAP: usize = 3072;
pub const STATUS_CAP: usize = 384;
pub const BODY_MAX: usize = 256;

struct Out<'a> {
    b: &'a mut [u8],
    n: usize,
    fit: bool,
}

impl<'a> Out<'a> {
    fn new(b: &'a mut [u8]) -> Self {
        Self { b, n: 0, fit: true }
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
    fn u(&mut self, mut v: u64) {
        let mut tmp = [b'0'; 20];
        let mut i = 19;
        while v > 0 {
            tmp[i] = b'0' + (v % 10) as u8;
            v /= 10;
            if v > 0 {
                i -= 1;
            }
        }
        self.s(core::str::from_utf8(&tmp[i..]).unwrap_or("0"));
    }
    fn key(&mut self, k: &str) {
        self.s(",\"");
        self.s(k);
        self.s("\":");
    }
    fn num(&mut self, k: &str, v: u64) {
        self.key(k);
        self.u(v);
    }
    fn flag(&mut self, k: &str, v: bool) {
        self.key(k);
        self.s(if v { "true" } else { "false" });
    }
    fn text(&mut self, k: &str, v: &str) {
        self.key(k);
        self.s("\"");
        self.s(v);
        self.s("\"");
    }
    fn done(&self) -> usize {
        if self.fit {
            self.n
        } else {
            0
        }
    }
}

fn write_job(w: &mut Out<'_>, j: &Job) {
    w.text("state", j.state.as_str());
    w.text("op", if j.op == SnapOp::Create { "create" } else { "revert" });
    w.text("mode", j.mode());
    w.num("off", j.row.guest_off);
    w.num("snap_id", u64::from(j.row.id));
    w.num("copied_bytes", j.copied);
    w.num("total_bytes", j.total);
    w.flag("cancelable", j.state.active() && !j.irreversible() && j.abort == Abort::None);
    w.text("reason", j.reason);
}

/// `GET /perc/snapshot/status`.
pub fn status_json(buf: &mut [u8]) -> usize {
    let job = with_snap(|sh| sh.job);
    let mut w = Out::new(buf);
    w.s("{\"ok\":true");
    write_job(&mut w, &job);
    w.s("}");
    w.done()
}

/// `GET /perc/snapshots`.
pub fn list_json(buf: &mut [u8]) -> usize {
    let (t, job) = with_snap(|sh| (sh.table, sh.job));
    let mut w = Out::new(buf);
    w.s("{\"ok\":true,\"max\":");
    w.u(MAX_SNAPS as u64);
    w.s(",\"snapshots\":[");
    for (i, r) in t.rows().iter().enumerate() {
        if i > 0 {
            w.s(",");
        }
        w.s("{\"id\":");
        w.u(u64::from(r.id));
        w.num("off", r.guest_off);
        w.text("name", r.name_str());
        w.num("disk_mib", u64::from(r.disk_mib));
        w.num("mem_mib", u64::from(r.mem_mib));
        w.flag("has_memory", r.has_mem());
        w.flag("windows", r.windows());
        w.num("vcpus", u64::from(r.vcpus));
        w.num("created_unix", r.created_unix);
        w.s("}");
    }
    w.s("],\"job\":{\"ok\":true");
    write_job(&mut w, &job);
    w.s("}}");
    w.done()
}

/// Strict reader for one flat JSON object.
struct Body<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Body<'a> {
    fn peek(&mut self) -> u8 {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
        self.b.get(self.i).copied().unwrap_or(0)
    }
    fn eat(&mut self, c: u8) -> Result<(), &'static str> {
        if self.peek() != c {
            return Err("json");
        }
        self.i += 1;
        Ok(())
    }
    /// A string with no escapes or control bytes.
    fn string(&mut self) -> Result<&'a str, &'static str> {
        self.eat(b'"')?;
        let start = self.i;
        while let Some(&c) = self.b.get(self.i) {
            match c {
                b'"' => {
                    self.i += 1;
                    return core::str::from_utf8(&self.b[start..self.i - 1]).map_err(|_| "json");
                }
                b'\\' | 0..=0x1F => return Err("json"),
                _ => self.i += 1,
            }
        }
        Err("json")
    }
    fn boolean(&mut self) -> Result<bool, &'static str> {
        self.peek();
        let rest = &self.b[self.i..];
        for (word, v) in [(&b"true"[..], true), (&b"false"[..], false)] {
            if rest.starts_with(word) {
                self.i += word.len();
                return Ok(v);
            }
        }
        Err("json")
    }
}

fn parse_object<'a>(
    body: &'a str,
    mut field: impl FnMut(&'a str, &mut Body<'a>) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    if body.len() > BODY_MAX {
        return Err("json");
    }
    let mut p = Body { b: body.as_bytes(), i: 0 };
    p.eat(b'{')?;
    if p.peek() != b'}' {
        loop {
            let k = p.string()?;
            p.eat(b':')?;
            field(k, &mut p)?;
            if p.peek() != b',' {
                break;
            }
            p.i += 1;
        }
    }
    p.eat(b'}')?;
    p.peek();
    if p.i != p.b.len() {
        return Err("json");
    }
    Ok(())
}

/// `{"name":"pre-patch","memory":true}`. `memory` defaults to false.
pub fn parse_create(body: &str) -> Result<(&str, bool), &'static str> {
    let (mut name, mut memory) = (None, None);
    parse_object(body, |k, p| match k {
        "name" if name.is_none() => {
            name = Some(p.string()?);
            Ok(())
        }
        "memory" if memory.is_none() => {
            memory = Some(p.boolean()?);
            Ok(())
        }
        _ => Err("json"),
    })?;
    match name {
        Some(n) if name_ok(n.as_bytes()) => Ok((n, memory.unwrap_or(false))),
        _ => Err("name"),
    }
}

/// Optional `{"disk_only":true}`.
pub fn parse_revert(body: &str) -> Result<bool, &'static str> {
    if body.trim().is_empty() {
        return Ok(false);
    }
    let mut disk_only = None;
    parse_object(body, |k, p| match k {
        "disk_only" if disk_only.is_none() => {
            disk_only = Some(p.boolean()?);
            Ok(())
        }
        _ => Err("json"),
    })?;
    Ok(disk_only.unwrap_or(false))
}

#[cfg(test)]
pub fn reset_for_test() {
    let io = with_snap(|sh| {
        let io = sh.job.io;
        sh.table = SnapTable::empty();
        sh.job = Job::idle();
        sh.dirty = false;
        sh.locked_out = false;
        io
    });
    if let Io::Reading(t) | Io::Writing(t) = io {
        megaraid::perc_async_orphan(t);
    }
    test_io::EXPIRE.store(false, Ordering::Release);
    test_io::DISK_CAP.store(0, Ordering::Release);
    test_io::AUDITS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Put a row straight into the catalog.
#[cfg(test)]
pub fn insert_for_test(mut row: SnapRow) -> u32 {
    with_snap(|sh| {
        row.id = sh.table.next_id;
        sh.table.next_id += 1;
        sh.table.insert(row).unwrap();
        row.id
    })
}

#[cfg(test)]
mod test_io {
    pub static AUDITS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    pub static DISK_CAP: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
    pub static EXPIRE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
}

#[cfg(test)]
#[path = "guest_snap_test.rs"]
mod guest_snap_test;
