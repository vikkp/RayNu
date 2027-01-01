//! Per-guest resource limits and FinOps metering (ADR-021 B18, G5).
//!
//! Pillar: [A] [Z]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests.
//!
//! One 512-byte sector two below the cloud-init seeds holds up to 16
//! [`GuestQuota`] rows. A disk with no row is unlimited. The row is
//! published in per-slot atomics when the guest launches and again when
//! the operator changes it, so the scheduler and the devices enforce it
//! without a lock.
//!
//! Every guest is metered, limited or not. Live counters are per slot.
//! Stopping a guest folds them into a per-disk table that lasts for the
//! host's uptime.
//!
//! `QUOTA_LOCK` is a leaf. Nothing under it takes PercLock, another module
//! lock, or a guest slot lock.

use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, Ordering};

use crate::guest::slot::{self, MAX_GUESTS, MAX_UNITS, MAX_VCPUS};
use crate::mgmt::host_link::JsonSink;

pub const MAGIC: &[u8; 8] = b"RAYNUQTA";
const VERSION: u8 = 1;
const HEADER: usize = 16;
const REC: usize = 24;
pub const MAX_ROWS: usize = 16;
const CHECK_OFF: usize = 508;
const _: () = assert!(HEADER + REC * MAX_ROWS <= CHECK_OFF);

/// OpenAPI contract paths (E12).
pub const METERING_PATH: &str = "/perc/metering";
pub const QUOTA_PATH: &str = "/perc/quota/{off}";
pub const QUOTA_PREFIX: &str = "/perc/quota/";

/// Longest accepted `POST /perc/quota/{off}` body.
pub const BODY_MAX: usize = 512;
/// CPU accounting window.
pub const QUOTA_WINDOW_US: u64 = 100_000;
/// Traffic a disk bucket lets through at once, in milliseconds of its rate.
pub const DISK_BURST_MS: u64 = 100;
/// Traffic the network bucket lets through at once.
pub const NET_BURST_MS: u64 = 200;
/// Smallest network burst, so a low cap still passes a TCP window.
pub const NET_BURST_MIN: u64 = 32 * 1024;
/// Disks `GET /perc/metering` can list: the window and every tail disk.
pub const METER_DISKS: usize = crate::mgmt::disk_store::DATASTORE_DISK_MAX + 1;
/// Room for the largest `GET /perc/metering` body.
pub const METERING_BODY_CAP: usize = 20 * 1024;

const TSC_HZ_FALLBACK: u64 = 2_000_000_000;

// ---- policy ---------------------------------------------------------------

/// Limits of one disk. Zero is unlimited in every field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GuestQuota {
    pub spare_off: u64,
    /// Duty cycle of each vCPU over [`QUOTA_WINDOW_US`].
    pub cpu_pct: u8,
    /// Block reads and writes per second.
    pub disk_iops: u32,
    /// Block throughput in MiB/s.
    pub disk_mbps: u16,
    /// NIC bandwidth in Mbit/s, TX and RX together.
    pub net_mbps: u16,
    /// Largest RAM the disk may be given.
    pub ram_cap_mib: u32,
}

/// `(key, min, max, reason)` in wire order.
const FIELDS: [(&str, u32, u32, &str); 5] = [
    ("cpu_pct", 10, 100, "cpu_pct"),
    ("disk_iops", 10, 100_000, "disk_iops"),
    ("disk_mbps", 1, 2_000, "disk_mbps"),
    ("net_mbps", 1, 10_000, "net_mbps"),
    ("ram_cap_mib", 2048, 16384, "ram_cap_mib"),
];

fn field_ok(i: usize, v: u64) -> bool {
    let (_, lo, hi, _) = FIELDS[i];
    v == 0 || (u64::from(lo)..=u64::from(hi)).contains(&v)
}

impl GuestQuota {
    pub const fn unlimited(spare_off: u64) -> Self {
        Self { spare_off, cpu_pct: 0, disk_iops: 0, disk_mbps: 0, net_mbps: 0, ram_cap_mib: 0 }
    }

    fn values(&self) -> [u32; 5] {
        [
            u32::from(self.cpu_pct),
            self.disk_iops,
            u32::from(self.disk_mbps),
            u32::from(self.net_mbps),
            self.ram_cap_mib,
        ]
    }

    fn from_values(spare_off: u64, v: [u32; 5]) -> Self {
        Self {
            spare_off,
            cpu_pct: v[0] as u8,
            disk_iops: v[1],
            disk_mbps: v[2] as u16,
            net_mbps: v[3] as u16,
            ram_cap_mib: v[4],
        }
    }

    pub fn is_unlimited(&self) -> bool {
        self.values().iter().all(|&v| v == 0)
    }

    /// `Err` names the first field out of range.
    pub fn validate(&self) -> Result<(), &'static str> {
        for (i, v) in self.values().into_iter().enumerate() {
            if !field_ok(i, u64::from(v)) {
                return Err(FIELDS[i].3);
            }
        }
        Ok(())
    }

    /// `ram_mib` is above this disk's ceiling.
    pub fn ram_over(&self, ram_mib: u64) -> bool {
        self.ram_cap_mib > 0 && ram_mib > u64::from(self.ram_cap_mib)
    }

    fn write_json(&self, w: &mut dyn JsonSink, compact: bool) {
        w.s("{");
        let mut first = true;
        for (i, v) in self.values().into_iter().enumerate() {
            if compact && v == 0 {
                continue;
            }
            key(w, &mut first, FIELDS[i].0);
            w.u(u64::from(v));
        }
        w.s("}");
    }
}

// ---- output ---------------------------------------------------------------

fn key(w: &mut dyn JsonSink, first: &mut bool, k: &str) {
    w.s(if *first { "\"" } else { ",\"" });
    *first = false;
    w.s(k);
    w.s("\":");
}

/// Fixed output buffer. `fit` drops when text did not fit.
struct Buf<'a> {
    b: &'a mut [u8],
    n: usize,
    fit: bool,
}

impl<'a> Buf<'a> {
    fn new(b: &'a mut [u8]) -> Self {
        Self { b, n: 0, fit: true }
    }

    /// Bytes written, or 0 when anything was cut.
    fn done(&self) -> usize {
        if self.fit {
            self.n
        } else {
            0
        }
    }

    fn emit(&self) {
        if let Ok(s) = core::str::from_utf8(&self.b[..self.n]) {
            crate::boot::serial::write_line_nowait(s);
        }
    }
}

impl JsonSink for Buf<'_> {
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

// ---- sector ---------------------------------------------------------------

/// Sectors below the seeds. `seed_lba - 1` belongs to B17 `guest_pin`.
pub const B17_PIN_LBA_BELOW_SEED: u64 = 1;
pub const QUOTA_LBA_BELOW_SEED: u64 = 2;

/// LBA of the quota sector: two below the seed sectors, inside the high
/// metadata reserve, never LBA 0. The sector between them stays free for
/// the B17 pin policy.
pub fn quota_lba(spare_bytes: u64) -> Option<u64> {
    let lba = crate::mgmt::cloud_init::seed_lba(spare_bytes)?.checked_sub(QUOTA_LBA_BELOW_SEED)?;
    let last = crate::mgmt::megaraid::spare_last_lba(spare_bytes)?;
    let floor = last
        .checked_add(1)?
        .checked_sub(crate::mgmt::megaraid::HIGH_META_RESERVE / 512)?;
    (lba != 0 && lba >= floor).then_some(lba)
}

/// FNV-1a over the sector body.
fn checksum(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0x811C_9DC5u32, |a, &b| (a ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

/// Row: off u64, disk_iops u32, ram_cap_mib u32, disk_mbps u16,
/// net_mbps u16, cpu_pct u8, three zero bytes.
pub fn encode(rows: &[GuestQuota], buf: &mut [u8; 512]) -> bool {
    if rows.len() > MAX_ROWS {
        return false;
    }
    buf.fill(0);
    buf[..8].copy_from_slice(MAGIC);
    buf[8] = VERSION;
    buf[9] = rows.len() as u8;
    for (i, q) in rows.iter().enumerate() {
        if q.is_unlimited()
            || q.validate().is_err()
            || rows[..i].iter().any(|r| r.spare_off == q.spare_off)
        {
            return false;
        }
        let r = &mut buf[HEADER + i * REC..HEADER + (i + 1) * REC];
        r[0..8].copy_from_slice(&q.spare_off.to_le_bytes());
        r[8..12].copy_from_slice(&q.disk_iops.to_le_bytes());
        r[12..16].copy_from_slice(&q.ram_cap_mib.to_le_bytes());
        r[16..18].copy_from_slice(&q.disk_mbps.to_le_bytes());
        r[18..20].copy_from_slice(&q.net_mbps.to_le_bytes());
        r[20] = q.cpu_pct;
    }
    let sum = checksum(&buf[..CHECK_OFF]);
    buf[CHECK_OFF..].copy_from_slice(&sum.to_le_bytes());
    true
}

fn le<const N: usize>(b: &[u8], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    out.copy_from_slice(&b[at..at + N]);
    out
}

/// Rows and their count. `None` on bad magic, version, checksum, count,
/// limit, an empty row, or a duplicate offset.
pub fn decode(buf: &[u8]) -> Option<([GuestQuota; MAX_ROWS], usize)> {
    if buf.len() < 512 || &buf[..8] != MAGIC || buf[8] != VERSION {
        return None;
    }
    if u32::from_le_bytes(le(buf, CHECK_OFF)) != checksum(&buf[..CHECK_OFF]) {
        return None;
    }
    let count = usize::from(buf[9]);
    if count > MAX_ROWS {
        return None;
    }
    let mut rows = [GuestQuota::unlimited(0); MAX_ROWS];
    for i in 0..count {
        let r = &buf[HEADER + i * REC..HEADER + (i + 1) * REC];
        let q = GuestQuota {
            spare_off: u64::from_le_bytes(le(r, 0)),
            disk_iops: u32::from_le_bytes(le(r, 8)),
            ram_cap_mib: u32::from_le_bytes(le(r, 12)),
            disk_mbps: u16::from_le_bytes(le(r, 16)),
            net_mbps: u16::from_le_bytes(le(r, 18)),
            cpu_pct: r[20],
        };
        if q.is_unlimited()
            || q.validate().is_err()
            || rows[..i].iter().any(|p| p.spare_off == q.spare_off)
        {
            return None;
        }
        rows[i] = q;
    }
    Some((rows, count))
}

// ---- clock ----------------------------------------------------------------

#[cfg(test)]
static TEST_NOW: AtomicU64 = AtomicU64::new(0);

fn now() -> u64 {
    #[cfg(test)]
    {
        let t = TEST_NOW.load(Ordering::Relaxed);
        if t != 0 {
            return t;
        }
    }
    crate::arch::cpu::rdtsc()
}

fn hz() -> u64 {
    #[cfg(test)]
    if TEST_NOW.load(Ordering::Relaxed) != 0 {
        return 1_000_000_000;
    }
    match crate::boot::raynu_f_flag::tsc_hz() {
        h if h >= 1_000_000 => h,
        _ => TSC_HZ_FALLBACK,
    }
}

fn scale(v: u64, mul: u64, div: u64) -> u64 {
    (u128::from(v) * u128::from(mul) / u128::from(div.max(1))).min(u128::from(u64::MAX)) as u64
}

fn tsc_to_ms(t: u64) -> u64 {
    t / (hz() / 1000).max(1)
}

fn tsc_to_us(t: u64) -> u64 {
    t / (hz() / 1_000_000).max(1)
}

/// TSC at host boot. Written once.
static HOST_BOOT_TSC: AtomicU64 = AtomicU64::new(0);

/// Anchor `host_uptime_s`. Later calls keep the first stamp.
pub fn note_host_boot() {
    let _ = HOST_BOOT_TSC.compare_exchange(0, now().max(1), Ordering::AcqRel, Ordering::Relaxed);
}

pub fn host_uptime_s() -> u64 {
    note_host_boot();
    now().saturating_sub(HOST_BOOT_TSC.load(Ordering::Acquire)) / hz()
}

// ---- counters -------------------------------------------------------------

const C_RUN: usize = 0;
const C_UP: usize = 1;
const C_RAM: usize = 2;
const C_GIB: usize = 3;
const C_RD_OPS: usize = 4;
const C_WR_OPS: usize = 5;
const C_RD_BYTES: usize = 6;
const C_WR_BYTES: usize = 7;
const C_DISK_THR: usize = 8;
const C_TX_PKTS: usize = 9;
const C_RX_PKTS: usize = 10;
const C_TX_BYTES: usize = 11;
const C_RX_BYTES: usize = 12;
const C_NET_THR: usize = 13;
const C_CPU_THR: usize = 14;
const C_CPU_EVENTS: usize = 15;
const COUNTERS: usize = 16;

const COUNTER_KEYS: [&str; COUNTERS] = [
    "run_ms",
    "uptime_s",
    "ram_mib",
    "gib_ms",
    "disk_rd_ops",
    "disk_wr_ops",
    "disk_rd_bytes",
    "disk_wr_bytes",
    "disk_throttled",
    "net_tx_pkts",
    "net_rx_pkts",
    "net_tx_bytes",
    "net_rx_bytes",
    "net_throttled",
    "cpu_throttled_ms",
    "cpu_throttle_events",
];

/// One set of meters. Uptime is kept in ms and CPU throttle in µs, so
/// folding many short runs loses nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Meter([u64; COUNTERS]);

impl Meter {
    /// Value of a wire key, in wire units.
    pub fn get(&self, name: &str) -> u64 {
        COUNTER_KEYS.iter().position(|k| *k == name).map_or(0, |i| self.wire(i))
    }

    fn wire(&self, i: usize) -> u64 {
        match i {
            C_UP | C_CPU_THR => self.0[i] / 1000,
            _ => self.0[i],
        }
    }

    /// Add `o`. RAM is the newest known size.
    fn fold(&mut self, o: &Meter) {
        for i in 0..COUNTERS {
            if i == C_RAM {
                if o.0[i] != 0 {
                    self.0[i] = o.0[i];
                }
            } else {
                self.0[i] = self.0[i].saturating_add(o.0[i]);
            }
        }
    }

    fn write_json(&self, w: &mut dyn JsonSink) {
        w.s("{");
        let mut first = true;
        for (i, k) in COUNTER_KEYS.iter().enumerate() {
            key(w, &mut first, k);
            w.u(self.wire(i));
        }
        w.s("}");
    }
}

/// `ram_mib * uptime_ms / 1024`.
pub fn gib_ms(ram_mib: u64, uptime_ms: u64) -> u64 {
    scale(ram_mib, uptime_ms, 1024)
}

// ---- saved rows and totals ------------------------------------------------

/// Leaf lock over the saved rows, the totals, and slot binding. The REST
/// route, disk delete, launch, stop, and the PERC flush share them.
static QUOTA_LOCK: AtomicBool = AtomicBool::new(false);

struct Bank {
    rows: [GuestQuota; MAX_ROWS],
    n: usize,
    gen: u32,
    dirty: bool,
    totals: [(u64, Meter); METER_DISKS],
    totals_n: usize,
}

impl Bank {
    const fn empty() -> Self {
        Self {
            rows: [GuestQuota::unlimited(0); MAX_ROWS],
            n: 0,
            gen: 0,
            dirty: false,
            totals: [(0, Meter([0; COUNTERS])); METER_DISKS],
            totals_n: 0,
        }
    }

    fn find(&self, off: u64) -> Option<usize> {
        self.rows[..self.n].iter().position(|r| r.spare_off == off)
    }

    fn get(&self, off: u64) -> GuestQuota {
        self.find(off).map_or(GuestQuota::unlimited(off), |i| self.rows[i])
    }

    fn touch(&mut self) {
        self.gen = self.gen.wrapping_add(1);
        self.dirty = true;
    }

    fn put(&mut self, q: GuestQuota) -> Result<GuestQuota, &'static str> {
        let found = self.find(q.spare_off);
        let prev = found.map_or(GuestQuota::unlimited(q.spare_off), |i| self.rows[i]);
        match (found, q.is_unlimited()) {
            (None, true) => return Ok(prev),
            (Some(i), true) => {
                self.rows.copy_within(i + 1..self.n, i);
                self.n -= 1;
            }
            (Some(i), false) => self.rows[i] = q,
            (None, false) if self.n < MAX_ROWS => {
                self.rows[self.n] = q;
                self.n += 1;
            }
            (None, false) => return Err("quotafull"),
        }
        self.touch();
        Ok(prev)
    }

    fn total(&self, off: u64) -> Meter {
        self.totals[..self.totals_n]
            .iter()
            .find(|t| t.0 == off)
            .map_or(Meter::default(), |t| t.1)
    }

    fn fold(&mut self, off: u64, m: &Meter) {
        if let Some(t) = self.totals[..self.totals_n].iter_mut().find(|t| t.0 == off) {
            t.1.fold(m);
            return;
        }
        if self.totals_n == METER_DISKS {
            // Only disks that left without a delete can fill the table.
            self.totals.copy_within(1.., 0);
            self.totals_n -= 1;
        }
        self.totals[self.totals_n] = (off, *m);
        self.totals_n += 1;
    }

    fn drop_total(&mut self, off: u64) {
        if let Some(i) = self.totals[..self.totals_n].iter().position(|t| t.0 == off) {
            self.totals.copy_within(i + 1..self.totals_n, i);
            self.totals_n -= 1;
        }
    }
}

struct Cell(core::cell::UnsafeCell<Bank>);
// SAFETY: `BANK` is reached only through `locked`, which holds `QUOTA_LOCK`.
// KANI-TARGET: guest quota bank (outside Proven Core).
unsafe impl Sync for Cell {}

/// Written under `QUOTA_LOCK` only.
static BANK: Cell = Cell(core::cell::UnsafeCell::new(Bank::empty()));

fn locked<R>(f: impl FnOnce(&mut Bank) -> R) -> R {
    while QUOTA_LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    // SAFETY: the lock is held and `f` does not re-enter.
    // KANI-TARGET: guest quota leaf lock (outside Proven Core).
    let out = f(unsafe { &mut *BANK.0.get() });
    QUOTA_LOCK.store(false, Ordering::Release);
    out
}

/// Load the boot sector. A bad sector leaves every disk unlimited.
pub fn restore(sector: &[u8]) -> usize {
    let (rows, n) = decode(sector).unwrap_or(([GuestQuota::unlimited(0); MAX_ROWS], 0));
    locked(|b| {
        b.rows = rows;
        b.n = n;
        b.dirty = false;
    });
    n
}

pub fn get(spare_off: u64) -> GuestQuota {
    locked(|b| b.get(spare_off))
}

/// Store `q` and publish it to a running slot. An unlimited `q` removes
/// the row. Returns the previous limits.
pub fn put(q: GuestQuota) -> Result<GuestQuota, &'static str> {
    q.validate()?;
    locked(|b| {
        let prev = b.put(q)?;
        if let Some(s) = armed_slot(q.spare_off) {
            publish(s, &q);
        }
        Ok(prev)
    })
}

/// Drop the row and the totals of a disk that is gone, and write the
/// sector. Call with no other lock held.
pub fn forget(spare_off: u64) {
    let prev = locked(|b| {
        b.drop_total(spare_off);
        b.put(GuestQuota::unlimited(spare_off)).unwrap_or_default()
    });
    if !prev.is_unlimited() {
        crate::mgmt::megaraid::flush_guest_quota();
        audit(spare_off, &prev, &GuestQuota::unlimited(spare_off));
    }
}

pub fn copy_dirty() -> Option<(u32, [u8; 512])> {
    locked(|b| {
        if !b.dirty {
            return None;
        }
        let mut sector = [0u8; 512];
        encode(&b.rows[..b.n], &mut sector).then_some((b.gen, sector))
    })
}

pub fn ack_dirty(gen: u32) {
    locked(|b| {
        if b.gen == gen {
            b.dirty = false;
        }
    });
}

// ---- request body ---------------------------------------------------------

struct Json<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Json<'a> {
    fn ws(&mut self) {
        while matches!(self.b.get(self.i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.b.get(self.i).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        let hit = self.peek() == Some(c);
        if hit {
            self.i += 1;
        }
        hit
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
            self.i += 1;
            if c == b'"' {
                return Ok(&self.b[start..self.i - 1]);
            }
            if c == b'\\' || c < 0x20 {
                break;
            }
        }
        Err("badjson")
    }

    /// A non-negative JSON integer, saturated so a huge one fails its range.
    fn int(&mut self) -> Result<u64, &'static str> {
        match self.peek() {
            Some(b'-') => return Err("negative"),
            Some(c) if c.is_ascii_digit() => {}
            Some(_) => return Err("notint"),
            None => return Err("badjson"),
        }
        let start = self.i;
        let mut v = 0u64;
        while let Some(&c) = self.b.get(self.i) {
            if !c.is_ascii_digit() {
                break;
            }
            v = v.saturating_mul(10).saturating_add(u64::from(c - b'0'));
            self.i += 1;
        }
        if matches!(self.b.get(self.i), Some(b'.' | b'e' | b'E')) {
            return Err("notint");
        }
        if self.b[start] == b'0' && self.i - start > 1 {
            return Err("badjson");
        }
        Ok(v)
    }
}

/// Parse a flat object of limits. An omitted key is unlimited. At least
/// one key is required. Unknown and repeated keys are refused.
pub fn parse_body(spare_off: u64, body: &str) -> Result<GuestQuota, &'static str> {
    if body.len() > BODY_MAX {
        return Err("toolarge");
    }
    let mut j = Json { b: body.as_bytes(), i: 0 };
    let mut vals = [0u32; 5];
    let mut seen = 0u8;
    j.need(b'{')?;
    if j.eat(b'}') {
        return Err("empty");
    }
    loop {
        let k = j.string()?;
        let i = FIELDS.iter().position(|f| f.0.as_bytes() == k).ok_or("unknownkey")?;
        if seen & (1 << i) != 0 {
            return Err("dupkey");
        }
        seen |= 1 << i;
        j.need(b':')?;
        let v = j.int()?;
        if !field_ok(i, v) {
            return Err(FIELDS[i].3);
        }
        vals[i] = v as u32;
        if j.eat(b'}') {
            break;
        }
        j.need(b',')?;
    }
    j.ws();
    if j.i != j.b.len() {
        return Err("badjson");
    }
    Ok(GuestQuota::from_values(spare_off, vals))
}

// ---- per-slot state -------------------------------------------------------

macro_rules! per_slot {
    ($t:ident) => {
        [const { $t::new(0) }; MAX_GUESTS]
    };
}
macro_rules! per_unit {
    ($t:ident, $v:expr) => {
        [const { $t::new($v) }; MAX_UNITS]
    };
}

/// Active limits. Written under `QUOTA_LOCK`, read lock-free.
static SLOT_CPU_PCT: [AtomicU8; MAX_GUESTS] = per_slot!(AtomicU8);
static SLOT_DISK_IOPS: [AtomicU32; MAX_GUESTS] = per_slot!(AtomicU32);
static SLOT_DISK_MBPS: [AtomicU16; MAX_GUESTS] = per_slot!(AtomicU16);
static SLOT_NET_MBPS: [AtomicU16; MAX_GUESTS] = per_slot!(AtomicU16);
static SLOT_RAM_CAP_MIB: [AtomicU32; MAX_GUESTS] = per_slot!(AtomicU32);

/// Binding of a slot to a disk. Written under `QUOTA_LOCK`.
static SLOT_ARMED: [AtomicBool; MAX_GUESTS] = [const { AtomicBool::new(false) }; MAX_GUESTS];
static SLOT_OFF: [AtomicU64; MAX_GUESTS] = per_slot!(AtomicU64);
static SLOT_START: [AtomicU64; MAX_GUESTS] = per_slot!(AtomicU64);
static SLOT_RAM_BYTES: [AtomicU64; MAX_GUESTS] = per_slot!(AtomicU64);

/// Live counters. Any core running the slot adds to them. `C_RUN` holds
/// TSC ticks here.
static SLOT_COUNT: [[AtomicU64; COUNTERS]; MAX_GUESTS] =
    [const { [const { AtomicU64::new(0) }; COUNTERS] }; MAX_GUESTS];

fn add(s: usize, i: usize, v: u64) {
    SLOT_COUNT[s][i].fetch_add(v, Ordering::Relaxed);
}

fn armed_slot(off: u64) -> Option<usize> {
    (0..MAX_GUESTS)
        .find(|&s| SLOT_ARMED[s].load(Ordering::Acquire) && SLOT_OFF[s].load(Ordering::Acquire) == off)
}

fn publish(s: usize, q: &GuestQuota) {
    if SLOT_CPU_PCT[s].swap(q.cpu_pct, Ordering::AcqRel) != q.cpu_pct {
        for v in 0..MAX_VCPUS {
            reset_window(slot::unit(s, v));
        }
    }
    if SLOT_DISK_IOPS[s].swap(q.disk_iops, Ordering::AcqRel) != q.disk_iops {
        IOPS_TAT[s].store(0, Ordering::Release);
    }
    if SLOT_DISK_MBPS[s].swap(q.disk_mbps, Ordering::AcqRel) != q.disk_mbps {
        DISK_TAT[s].store(0, Ordering::Release);
    }
    if SLOT_NET_MBPS[s].swap(q.net_mbps, Ordering::AcqRel) != q.net_mbps {
        NET_TAT[s].store(0, Ordering::Release);
    }
    SLOT_RAM_CAP_MIB[s].store(q.ram_cap_mib, Ordering::Release);
}

/// Lock-free read of the limits a slot runs under.
pub fn slot_quota(s: usize) -> GuestQuota {
    if s >= MAX_GUESTS {
        return GuestQuota::unlimited(0);
    }
    GuestQuota {
        spare_off: SLOT_OFF[s].load(Ordering::Acquire),
        cpu_pct: SLOT_CPU_PCT[s].load(Ordering::Acquire),
        disk_iops: SLOT_DISK_IOPS[s].load(Ordering::Acquire),
        disk_mbps: SLOT_DISK_MBPS[s].load(Ordering::Acquire),
        net_mbps: SLOT_NET_MBPS[s].load(Ordering::Acquire),
        ram_cap_mib: SLOT_RAM_CAP_MIB[s].load(Ordering::Acquire),
    }
}

fn clear_live(s: usize) {
    for c in &SLOT_COUNT[s] {
        c.store(0, Ordering::Relaxed);
    }
    for tat in [&IOPS_TAT[s], &DISK_TAT[s], &NET_TAT[s]] {
        tat.store(0, Ordering::Release);
    }
    DEFERRED[s].store(0, Ordering::Release);
    for v in 0..MAX_VCPUS {
        let u = slot::unit(s, v);
        reset_window(u);
        RUN_MARK[u].store(0, Ordering::Release);
    }
}

fn sample(s: usize, t: u64) -> Meter {
    let mut m = Meter::default();
    for (i, c) in SLOT_COUNT[s].iter().enumerate() {
        m.0[i] = c.load(Ordering::Relaxed);
    }
    m.0[C_RUN] = tsc_to_ms(m.0[C_RUN]);
    m.0[C_UP] = tsc_to_ms(t.saturating_sub(SLOT_START[s].load(Ordering::Acquire)));
    m.0[C_RAM] = SLOT_RAM_BYTES[s].load(Ordering::Acquire) >> 20;
    m.0[C_GIB] = gib_ms(m.0[C_RAM], m.0[C_UP]);
    m
}

fn unbind(b: &mut Bank, s: usize) {
    if SLOT_ARMED[s].swap(false, Ordering::AcqRel) {
        b.fold(SLOT_OFF[s].load(Ordering::Acquire), &sample(s, now()));
    }
    publish(s, &GuestQuota::unlimited(0));
    SLOT_OFF[s].store(0, Ordering::Release);
    SLOT_RAM_BYTES[s].store(0, Ordering::Release);
    clear_live(s);
}

/// Bind `s` to `spare_off` with `ram_bytes` and arm the saved limits. A
/// guest that reboots in place keeps its live counters.
pub fn on_launch(s: usize, spare_off: u64, ram_bytes: u64) {
    if s >= MAX_GUESTS {
        return;
    }
    note_host_boot();
    let q = locked(|b| {
        if armed_slot(spare_off) != Some(s) {
            unbind(b, s);
            if let Some(stale) = armed_slot(spare_off) {
                unbind(b, stale);
            }
            SLOT_OFF[s].store(spare_off, Ordering::Release);
            SLOT_START[s].store(now(), Ordering::Release);
            SLOT_ARMED[s].store(true, Ordering::Release);
        } else {
            DEFERRED[s].store(0, Ordering::Release);
            for v in 0..MAX_VCPUS {
                let u = slot::unit(s, v);
                reset_window(u);
                RUN_MARK[u].store(0, Ordering::Release);
            }
        }
        SLOT_RAM_BYTES[s].store(ram_bytes, Ordering::Release);
        let q = b.get(spare_off);
        publish(s, &q);
        q
    });
    if !q.is_unlimited() {
        let mut line = [0u8; 160];
        let mut w = Buf::new(&mut line);
        w.s("boot: B18 quota slot=");
        w.u(s as u64);
        write_limits(&mut w, &q);
        w.emit();
    }
}

/// Arm the slot that is about to launch, from the disk it holds.
pub fn arm_for_launch(s: usize, ram_bytes: u64) {
    use crate::mgmt::perc_boot_choice::{vmcs_guest, VmcsGuest};
    match slot::with_slot(s, vmcs_guest) {
        VmcsGuest::Window => on_launch(s, 0, ram_bytes),
        VmcsGuest::Tail(off) => on_launch(s, off, ram_bytes),
        VmcsGuest::None => clear_slot(s),
    }
}

/// The guest in `s` stopped. Its counters move to the disk's totals.
pub fn clear_slot(s: usize) {
    if s < MAX_GUESTS {
        locked(|b| unbind(b, s));
    }
}

/// Live counters of `s`.
pub fn live(s: usize) -> Meter {
    if s < MAX_GUESTS && SLOT_ARMED[s].load(Ordering::Acquire) {
        sample(s, now())
    } else {
        Meter::default()
    }
}

fn total_in(b: &Bank, off: u64, t: u64) -> (Meter, Option<(usize, Meter)>) {
    let mut total = b.total(off);
    let run = armed_slot(off).map(|s| (s, sample(s, t)));
    if let Some((_, m)) = &run {
        total.fold(m);
    }
    (total, run)
}

/// Everything `spare_off` used since host boot, the current run included.
pub fn total(spare_off: u64) -> Meter {
    locked(|b| total_in(b, spare_off, now()).0)
}

/// Read-only meters of one disk. `live` is default when the disk is stopped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiskMeter {
    pub spare_off: u64,
    pub running: bool,
    pub live: Meter,
    pub total: Meter,
}

impl DiskMeter {
    pub const EMPTY: Self = Self {
        spare_off: 0,
        running: false,
        live: Meter([0; COUNTERS]),
        total: Meter([0; COUNTERS]),
    };
}

fn meter_of(b: &Bank, spare_off: u64, t: u64) -> DiskMeter {
    let (total, run) = total_in(b, spare_off, t);
    match run {
        Some((_, live)) => DiskMeter {
            spare_off,
            running: true,
            live,
            total,
        },
        None => DiskMeter {
            spare_off,
            running: false,
            live: Meter::default(),
            total,
        },
    }
}

/// Snapshot `spare_off` without changing counters or quotas.
pub fn disk_meter(spare_off: u64) -> DiskMeter {
    let t = now();
    locked(|b| meter_of(b, spare_off, t))
}

/// Snapshot every disk in `offs` under one clock read and one bank lock.
/// Returns the number of rows written.
pub fn snapshot_disks(offs: &[u64], out: &mut [DiskMeter]) -> usize {
    let t = now();
    let n = offs.len().min(out.len());
    locked(|b| {
        for i in 0..n {
            out[i] = meter_of(b, offs[i], t);
        }
    });
    n
}

// ---- RAM admission --------------------------------------------------------

/// `ram_mib` fits the ceiling of `spare_off`.
pub fn admit_ram(spare_off: u64, ram_mib: u32) -> Result<(), &'static str> {
    if get(spare_off).ram_over(u64::from(ram_mib)) {
        Err("ram_cap")
    } else {
        Ok(())
    }
}

// ---- CPU ------------------------------------------------------------------

/// Per-vCPU window. The core that runs the unit writes it.
static WIN_START: [AtomicU64; MAX_UNITS] = per_unit!(AtomicU64, 0);
/// TSC ticks the vCPU ran in the current window.
static WIN_RUN_TSC: [AtomicU64; MAX_UNITS] = per_unit!(AtomicU64, 0);
/// TSC at which a throttled vCPU may run again. 0 when it is not held.
static HELD_UNTIL: [AtomicU64; MAX_UNITS] = per_unit!(AtomicU64, 0);
/// TSC up to which the vCPU's time on the CPU is charged. 0 when off.
static RUN_MARK: [AtomicU64; MAX_UNITS] = per_unit!(AtomicU64, 0);

fn reset_window(u: usize) {
    WIN_START[u].store(0, Ordering::Release);
    WIN_RUN_TSC[u].store(0, Ordering::Release);
    HELD_UNTIL[u].store(0, Ordering::Release);
}

/// TSC ticks in one window.
pub fn window_tsc(hz: u64) -> u64 {
    scale(hz, QUOTA_WINDOW_US, 1_000_000)
}

/// TSC ticks a vCPU may run in one window. `None` when unlimited.
pub fn cpu_budget(window: u64, cpu_pct: u8) -> Option<u64> {
    (10..=100).contains(&cpu_pct).then(|| scale(window, u64::from(cpu_pct), 100))
}

/// One vCPU's window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuWindow {
    pub start: u64,
    pub used: u64,
}

impl CpuWindow {
    /// Move to the window holding `now`.
    pub fn roll(self, now: u64, window: u64) -> Self {
        if self.start == 0 || now < self.start {
            return Self { start: now.max(1), used: 0 };
        }
        let gone = now - self.start;
        if window == 0 || gone < window {
            return self;
        }
        Self { start: self.start + gone - gone % window, used: 0 }
    }

    /// Charge `ran` ticks that ended at `now`. Only the part inside the
    /// current window counts.
    pub fn charge(self, now: u64, ran: u64, window: u64) -> Self {
        let mut w = if self.start == 0 {
            Self { start: now.saturating_sub(ran.min(window / 2)).max(1), used: 0 }
        } else {
            self.roll(now, window)
        };
        w.used = w.used.saturating_add(ran.min(now.saturating_sub(w.start)));
        w
    }
}

/// The vCPU got the CPU at `t`.
pub fn cpu_enter(u: usize, t: u64) {
    if u < MAX_UNITS {
        RUN_MARK[u].store(t.max(1), Ordering::Release);
    }
}

/// Charge the vCPU's time since the last mark. `leave` stops the clock.
pub fn cpu_charge(u: usize, t: u64, leave: bool) {
    if u >= MAX_UNITS {
        return;
    }
    let mark = RUN_MARK[u].swap(if leave { 0 } else { t.max(1) }, Ordering::AcqRel);
    let ran = if mark == 0 { 0 } else { t.saturating_sub(mark) };
    let s = slot::unit_slot(u);
    if ran > 0 {
        add(s, C_RUN, ran);
    }
    let pct = SLOT_CPU_PCT[s].load(Ordering::Acquire);
    if pct == 0 {
        return;
    }
    let window = window_tsc(hz());
    let w = CpuWindow {
        start: WIN_START[u].load(Ordering::Acquire),
        used: WIN_RUN_TSC[u].load(Ordering::Acquire),
    }
    .charge(t, ran, window);
    WIN_START[u].store(w.start, Ordering::Release);
    WIN_RUN_TSC[u].store(w.used, Ordering::Release);
}

/// Whether `u` must stay off the CPU at `t`. The first call after the
/// budget runs out counts one throttle event and the time left in the
/// window. Called by the core that owns `u`.
pub fn cpu_throttled(u: usize, t: u64) -> bool {
    if u >= MAX_UNITS {
        return false;
    }
    let s = slot::unit_slot(u);
    let pct = SLOT_CPU_PCT[s].load(Ordering::Acquire);
    if pct == 0 {
        return false;
    }
    let held = HELD_UNTIL[u].load(Ordering::Acquire);
    if t < held {
        return true;
    }
    if held != 0 {
        HELD_UNTIL[u].store(0, Ordering::Release);
    }
    let window = window_tsc(hz());
    let Some(budget) = cpu_budget(window, pct) else {
        return false;
    };
    let w = CpuWindow {
        start: WIN_START[u].load(Ordering::Acquire),
        used: WIN_RUN_TSC[u].load(Ordering::Acquire),
    }
    .roll(t, window);
    if w.used < budget {
        return false;
    }
    let end = w.start.saturating_add(window);
    if end <= t {
        return false;
    }
    HELD_UNTIL[u].store(end, Ordering::Release);
    add(s, C_CPU_EVENTS, 1);
    add(s, C_CPU_THR, tsc_to_us(end - t));
    true
}

/// Read-only form of [`cpu_throttled`] for a core waiting without a lock.
pub fn cpu_held(u: usize, t: u64) -> bool {
    u < MAX_UNITS && t < HELD_UNTIL[u].load(Ordering::Acquire)
}

pub fn slot_capped(s: usize) -> bool {
    s < MAX_GUESTS && SLOT_CPU_PCT[s].load(Ordering::Relaxed) != 0
}

/// Any slot runs under a CPU cap.
pub fn any_cpu_cap() -> bool {
    SLOT_CPU_PCT.iter().any(|c| c.load(Ordering::Relaxed) != 0)
}

/// The slot needs a bounded preemption tick even when it runs alone.
pub fn needs_tick(s: usize) -> bool {
    s < MAX_GUESTS
        && ((10..100).contains(&SLOT_CPU_PCT[s].load(Ordering::Relaxed))
            || DEFERRED[s].load(Ordering::Relaxed) != 0)
}

// ---- token buckets --------------------------------------------------------

/// A token bucket kept as one word: the TSC at which everything charged
/// so far is paid off. A request passes while the bucket holds any credit
/// and may leave debt, so a request larger than the burst still runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bucket {
    /// Units per second.
    pub rate: u64,
    /// Burst allowance in TSC ticks.
    pub burst: u64,
    pub hz: u64,
}

impl Bucket {
    pub fn new(rate: u64, burst_ms: u64, min_burst: u64, hz: u64) -> Self {
        let units = scale(rate, burst_ms, 1000).max(min_burst).max(1);
        Self { rate, burst: scale(units, hz, rate), hz }
    }

    pub fn cost(&self, amount: u64) -> u64 {
        scale(amount, self.hz, self.rate)
    }

    pub fn ready(&self, tat: u64, now: u64) -> bool {
        tat.saturating_sub(now) < self.burst.max(1)
    }

    pub fn charge(&self, tat: u64, now: u64, amount: u64) -> u64 {
        tat.max(now).saturating_add(self.cost(amount))
    }

    /// Units available at `now`.
    pub fn tokens(&self, tat: u64, now: u64) -> u64 {
        scale(self.burst.saturating_sub(tat.saturating_sub(now)), self.rate, self.hz)
    }

    fn take(&self, tat: &AtomicU64, now: u64, amount: u64) -> bool {
        let mut cur = tat.load(Ordering::Acquire);
        loop {
            if !self.ready(cur, now) {
                return false;
            }
            let next = self.charge(cur, now, amount);
            match tat.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return true,
                Err(seen) => cur = seen,
            }
        }
    }
}

static IOPS_TAT: [AtomicU64; MAX_GUESTS] = per_slot!(AtomicU64);
static DISK_TAT: [AtomicU64; MAX_GUESTS] = per_slot!(AtomicU64);
static NET_TAT: [AtomicU64; MAX_GUESTS] = per_slot!(AtomicU64);
/// Queues of a slot that hold a deferred request. The draining core writes.
static DEFERRED: [AtomicU16; MAX_GUESTS] = per_slot!(AtomicU16);

/// Queue bits for [`disk_admit`].
pub const Q_VIRTIO: u16 = 1;
pub fn q_nvme(qid: usize) -> u16 {
    1 << (qid.min(7) + 1)
}
pub const Q_NVME_ALL: u16 = 0x01FE;

fn disk_buckets(s: usize) -> (Option<Bucket>, Option<Bucket>) {
    let iops = u64::from(SLOT_DISK_IOPS[s].load(Ordering::Acquire));
    let mbps = u64::from(SLOT_DISK_MBPS[s].load(Ordering::Acquire));
    if iops == 0 && mbps == 0 {
        return (None, None);
    }
    let hz = hz();
    (
        (iops > 0).then(|| Bucket::new(iops, DISK_BURST_MS, 1, hz)),
        (mbps > 0).then(|| Bucket::new(mbps << 20, DISK_BURST_MS, 4096, hz)),
    )
}

fn disk_ready(s: usize, t: u64) -> bool {
    let (iops, bytes) = disk_buckets(s);
    iops.map_or(true, |b| b.ready(IOPS_TAT[s].load(Ordering::Acquire), t))
        && bytes.map_or(true, |b| b.ready(DISK_TAT[s].load(Ordering::Acquire), t))
}

/// Only a guest past firmware handoff has the tick that re-drains a
/// deferred queue. A datastore host qualifies without the 8 GiB window.
pub fn defer_allowed(os_handoff: bool, firmware: bool, product_disk: bool) -> bool {
    os_handoff && !firmware && product_disk
}

fn product_disk() -> bool {
    crate::devices::ide_cdrom::product_iso_window_armed() || crate::mgmt::disk_store::attached()
}

/// Host tests defer unless this asks for the firmware rule.
#[cfg(test)]
static TEST_REAL_GATE: AtomicBool = AtomicBool::new(false);

fn may_defer() -> bool {
    #[cfg(test)]
    if !TEST_REAL_GATE.load(Ordering::Relaxed) {
        return true;
    }
    defer_allowed(
        crate::vmx::guest_uefi::raynu_f_os_handoff(),
        crate::vmx::guest_uefi::raynu_f_running(),
        product_disk(),
    )
}

/// Admit and meter one block request of the current slot. `false` leaves
/// the request queued: `queue` is marked deferred and the caller stops
/// draining it.
pub fn disk_admit(queue: u16, write: bool, bytes: u64) -> bool {
    let s = slot::current();
    if s >= MAX_GUESTS {
        return true;
    }
    let (iops, bw) = disk_buckets(s);
    if iops.is_some() || bw.is_some() {
        let t = now();
        if may_defer() {
            if !disk_ready(s, t) {
                if DEFERRED[s].fetch_or(queue, Ordering::AcqRel) & queue == 0 {
                    add(s, C_DISK_THR, 1);
                }
                return false;
            }
            if let Some(b) = iops {
                let _ = b.take(&IOPS_TAT[s], t, 1);
            }
            if let Some(b) = bw {
                let _ = b.take(&DISK_TAT[s], t, bytes);
            }
        }
    }
    if DEFERRED[s].load(Ordering::Relaxed) & queue != 0 {
        DEFERRED[s].fetch_and(!queue, Ordering::AcqRel);
    }
    let (ops, vol) = if write { (C_WR_OPS, C_WR_BYTES) } else { (C_RD_OPS, C_RD_BYTES) };
    add(s, ops, 1);
    add(s, vol, bytes);
    true
}

/// A deferred queue of `s` has tokens again. Lock-free.
pub fn disk_wake(s: usize) -> bool {
    s < MAX_GUESTS && DEFERRED[s].load(Ordering::Acquire) != 0 && disk_ready(s, now())
}

/// Take the deferred queues in `mask` that may drain now. A drain that
/// runs dry again marks its queue once more.
pub fn take_deferred(mask: u16) -> u16 {
    let s = slot::current();
    if s >= MAX_GUESTS || DEFERRED[s].load(Ordering::Acquire) & mask == 0 || !disk_ready(s, now()) {
        return 0;
    }
    DEFERRED[s].fetch_and(!mask, Ordering::AcqRel) & mask
}

/// The device still holds requests on these queues, for example after a
/// snapshot restore put back a ring the quota had held. Not a new throttle.
pub fn mark_deferred(mask: u16) {
    let s = slot::current();
    if s < MAX_GUESTS && mask != 0 {
        DEFERRED[s].fetch_or(mask, Ordering::AcqRel);
    }
}

/// The device dropped these queues.
pub fn drop_deferred(mask: u16) {
    let s = slot::current();
    if s < MAX_GUESTS {
        DEFERRED[s].fetch_and(!mask, Ordering::AcqRel);
    }
}

/// Meter one Ethernet frame of the current slot. `false` drops it.
pub fn net_admit(tx: bool, bytes: usize) -> bool {
    let s = slot::current();
    if s >= MAX_GUESTS {
        return true;
    }
    let bytes = bytes as u64;
    let mbps = u64::from(SLOT_NET_MBPS[s].load(Ordering::Acquire));
    if mbps > 0 {
        let b = Bucket::new(mbps * 125_000, NET_BURST_MS, NET_BURST_MIN, hz());
        if !b.take(&NET_TAT[s], now(), bytes) {
            add(s, C_NET_THR, 1);
            return false;
        }
    }
    let (pkts, vol) = if tx { (C_TX_PKTS, C_TX_BYTES) } else { (C_RX_PKTS, C_RX_BYTES) };
    add(s, pkts, 1);
    add(s, vol, bytes);
    true
}

// ---- audit and REST -------------------------------------------------------

fn write_limits(w: &mut dyn JsonSink, q: &GuestQuota) {
    for (i, v) in q.values().into_iter().enumerate() {
        w.s(" ");
        w.s(FIELDS[i].0);
        w.s("=");
        w.u(u64::from(v));
    }
}

/// `RAYNU-V-AUDIT:` line. `AuditEvent` lives in the Proven Core, so this
/// record goes to the host log only.
pub fn format_audit(spare_off: u64, prev: &GuestQuota, q: &GuestQuota, out: &mut [u8]) -> usize {
    let mut w = Buf::new(out);
    let shown = if q.is_unlimited() {
        w.s("RAYNU-V-AUDIT: GuestQuotaCleared off=");
        prev
    } else {
        w.s("RAYNU-V-AUDIT: GuestQuotaSaved off=");
        q
    };
    w.u(spare_off);
    write_limits(&mut w, shown);
    w.done()
}

fn audit(spare_off: u64, prev: &GuestQuota, q: &GuestQuota) {
    let mut line = [0u8; 192];
    let n = format_audit(spare_off, prev, q, &mut line);
    if let Ok(s) = core::str::from_utf8(&line[..n]) {
        crate::boot::serial::write_line_nowait(s);
    }
}

/// Save or clear, apply to a running guest, flush, and log. Returns the
/// length of the reply body.
pub fn apply(q: GuestQuota, out: &mut [u8]) -> Result<usize, &'static str> {
    q.validate()?;
    let off = q.spare_off;
    // A Start that was accepted and has not launched yet already holds
    // its RAM size.
    let pending = crate::mgmt::guest_slots::slot_of_row(off)
        .map(|s| slot::with_slot(s, crate::mgmt::guest_cpu::armed_ram_mib));
    let (prev, run) = locked(|b| {
        let run = armed_slot(off);
        let ram = match run {
            Some(s) => (SLOT_RAM_BYTES[s].load(Ordering::Acquire)).div_ceil(1 << 20),
            None => u64::from(pending.unwrap_or(0)),
        };
        if q.ram_over(ram) {
            return Err("ram_exceeds_cap");
        }
        let prev = b.put(q)?;
        if let Some(s) = run {
            publish(s, &q);
        }
        Ok((prev, run))
    })?;
    crate::mgmt::megaraid::flush_guest_quota();
    if prev != q {
        audit(off, &prev, &q);
    }
    let mut w = Buf::new(out);
    w.s("{\"ok\":true,\"off\":");
    w.u(off);
    w.s(if run.is_some() { ",\"live\":true" } else { ",\"live\":false" });
    w.s(",\"quota\":");
    q.write_json(&mut w, false);
    w.s("}");
    Ok(w.done())
}

/// `,"quota":{…}` with the limits that are set. Nothing when unlimited.
pub fn write_row(w: &mut dyn JsonSink, spare_off: u64) {
    let q = get(spare_off);
    if q.is_unlimited() {
        return;
    }
    w.s(",\"quota\":");
    q.write_json(w, true);
}

/// `GET /perc/metering` for `disks`. 0 when `out` is short.
///
/// `live` and `slot` are null for a stopped disk. In `total`, `ram_mib`
/// is the size of the latest run. In `totals` it is the RAM in use now.
pub fn metering_json(disks: &[u64], out: &mut [u8]) -> usize {
    let up = host_uptime_s();
    let t = now();
    let mut w = Buf::new(out);
    w.s("{\"ok\":true,\"host_uptime_s\":");
    w.u(up);
    w.s(",\"guests\":[");
    let mut all = Meter::default();
    for (i, &off) in disks.iter().enumerate() {
        let (q, (total, run)) = locked(|b| (b.get(off), total_in(b, off, t)));
        if i > 0 {
            w.s(",");
        }
        w.s("{\"off\":");
        w.u(off);
        match run {
            Some((s, _)) => {
                w.s(",\"running\":true,\"slot\":");
                w.u(s as u64);
            }
            None => w.s(",\"running\":false,\"slot\":null"),
        }
        w.s(",\"quota\":");
        q.write_json(&mut w, false);
        w.s(",\"live\":");
        let ram_now = all.0[C_RAM];
        all.fold(&total);
        all.0[C_RAM] = ram_now;
        match run {
            Some((_, m)) => {
                m.write_json(&mut w);
                all.0[C_RAM] += m.0[C_RAM];
            }
            None => w.s("null"),
        }
        w.s(",\"total\":");
        total.write_json(&mut w);
        w.s("}");
    }
    w.s("],\"totals\":");
    all.write_json(&mut w);
    w.s("}");
    w.done()
}

// ---- test hooks -----------------------------------------------------------

#[cfg(test)]
pub fn reset_for_test() {
    for s in 0..MAX_GUESTS {
        clear_slot(s);
    }
    locked(|b| *b = Bank::empty());
    TEST_NOW.store(0, Ordering::Relaxed);
    TEST_REAL_GATE.store(false, Ordering::Relaxed);
    HOST_BOOT_TSC.store(0, Ordering::Relaxed);
}

/// Freeze the clock at `t` with a 1 GHz TSC.
#[cfg(test)]
pub fn set_now_for_test(t: u64) {
    TEST_NOW.store(t, Ordering::Relaxed);
}

#[cfg(test)]
pub fn advance_ms_for_test(ms: u64) {
    TEST_NOW.fetch_add(ms * 1_000_000, Ordering::Relaxed);
}

/// Arm `s` with `q` on a frozen clock.
#[cfg(test)]
pub fn arm_for_test(s: usize, q: GuestQuota) {
    reset_for_test();
    set_now_for_test(1_000_000_000);
    put(q).unwrap();
    on_launch(s, q.spare_off, 2048 << 20);
}

/// Empty the network bucket of `s` for one second.
#[cfg(test)]
pub fn exhaust_net_for_test(s: usize) {
    NET_TAT[s].store(now() + hz(), Ordering::Relaxed);
}

#[cfg(test)]
pub fn fill_for_test(off: u64, v: u64) {
    locked(|b| {
        b.drop_total(off);
        b.fold(off, &Meter([v; COUNTERS]));
        if let Some(s) = armed_slot(off) {
            for c in &SLOT_COUNT[s] {
                c.store(v, Ordering::Relaxed);
            }
        }
    });
}

#[cfg(test)]
#[path = "guest_quota_test.rs"]
mod guest_quota_test;
