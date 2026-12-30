//! Saved CPU pinning and NUMA policy for a guest disk (ADR-021 B17).
//!
//! Pillar: [D] [Z] [A]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests.
//!
//! One 512-byte sector below the cloud-init seeds holds up to 16 rows. A
//! disk with no row is [`PinMode::Auto`]. The policy is read when the guest
//! launches and published in per-slot atomics, so `arch/host_smp.rs` places
//! vCPUs without taking a lock.
//!
//! `PIN_LOCK` is a leaf. Nothing under it takes PercLock, another module
//! lock, or a guest slot lock.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, Ordering};

use crate::arch::host_smp;
use crate::guest::slot::{self, MAX_GUESTS, MAX_VCPUS};
use crate::idrac::hw_topo;

pub const MAGIC: &[u8; 8] = b"RAYNUPIN";
const VERSION: u8 = 1;
const HEADER: usize = 16;
const REC: usize = 16;
pub const MAX_ROWS: usize = crate::mgmt::disk_store::DATASTORE_DISK_MAX;
const CHECK_OFF: usize = 508;
const _: () = assert!(HEADER + REC * MAX_ROWS <= CHECK_OFF);

const MODE_AUTO: u8 = 0;
const MODE_NUMA: u8 = 1;
const MODE_CORES: u8 = 2;
/// No NUMA node recorded.
pub const NO_NODE: u8 = 0xFF;

/// OpenAPI contract paths (E12).
pub const TOPOLOGY_PATH: &str = "/perc/topology";
pub const PIN_PATH: &str = "/perc/pin/{off}";
pub const PIN_PREFIX: &str = "/perc/pin/";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinMode {
    /// NUMA-aware placement near the guest's RAM.
    Auto,
    /// Every vCPU on the cores of one NUMA node.
    Numa(u8),
    /// Every vCPU on the host cores in this mask.
    Cores(u16),
}

impl PinMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Numa(_) => "numa",
            Self::Cores(_) => "cores",
        }
    }

    fn code(self) -> (u8, u16) {
        match self {
            Self::Auto => (MODE_AUTO, 0),
            Self::Numa(n) => (MODE_NUMA, u16::from(n)),
            Self::Cores(m) => (MODE_CORES, m),
        }
    }

    /// Structural check only. The host topology is checked by [`validate`].
    fn decode(mode: u8, arg: u16) -> Option<Self> {
        match mode {
            MODE_NUMA if usize::from(arg) < hw_topo::HW_NUMA_CAP => Some(Self::Numa(arg as u8)),
            MODE_CORES if arg != 0 => Some(Self::Cores(arg)),
            _ => None,
        }
    }

    /// `auto`, `numa:0`, or `cores:8,9`.
    pub fn write_compact(self, w: &mut impl Write) {
        let _ = w.write_str(self.name());
        match self {
            Self::Auto => {}
            Self::Numa(n) => {
                let _ = write!(w, ":{n}");
            }
            Self::Cores(m) => {
                let _ = w.write_char(':');
                write_mask(w, m);
            }
        }
    }
}

fn write_mask(w: &mut impl Write, mask: u16) {
    let mut first = true;
    for c in 0..16 {
        if mask & (1 << c) != 0 {
            if !first {
                let _ = w.write_char(',');
            }
            first = false;
            let _ = write!(w, "{c}");
        }
    }
}

/// Fixed output buffer. `fit` drops when text did not fit.
pub struct Buf<'a> {
    b: &'a mut [u8],
    n: usize,
    fit: bool,
}

impl<'a> Buf<'a> {
    pub fn new(b: &'a mut [u8]) -> Self {
        Self { b, n: 0, fit: true }
    }

    /// Bytes written, or 0 when anything was cut.
    pub fn done(&self) -> usize {
        if self.fit {
            self.n
        } else {
            0
        }
    }

    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.b[..self.n]).unwrap_or("")
    }
}

impl Write for Buf<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.n + s.len();
        if end > self.b.len() {
            self.fit = false;
            return Err(core::fmt::Error);
        }
        self.b[self.n..end].copy_from_slice(s.as_bytes());
        self.n = end;
        Ok(())
    }
}

// ---- sector ---------------------------------------------------------------

/// One saved row. `Auto` rows are never stored.
pub type PinRow = (u64, PinMode);

/// LBA of the pin sector: one below the seed sectors, inside the high
/// metadata reserve, never LBA 0.
pub fn pin_lba(spare_bytes: u64) -> Option<u64> {
    let lba = crate::mgmt::cloud_init::seed_lba(spare_bytes)?.checked_sub(1)?;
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

pub fn encode(rows: &[PinRow], buf: &mut [u8; 512]) -> bool {
    if rows.len() > MAX_ROWS {
        return false;
    }
    buf.fill(0);
    buf[..8].copy_from_slice(MAGIC);
    buf[8] = VERSION;
    buf[9] = rows.len() as u8;
    for (i, &(off, mode)) in rows.iter().enumerate() {
        let (code, arg) = mode.code();
        if PinMode::decode(code, arg).is_none() || rows[..i].iter().any(|r| r.0 == off) {
            return false;
        }
        let at = HEADER + i * REC;
        buf[at..at + 8].copy_from_slice(&off.to_le_bytes());
        buf[at + 8] = code;
        buf[at + 10..at + 12].copy_from_slice(&arg.to_le_bytes());
    }
    let sum = checksum(&buf[..CHECK_OFF]);
    buf[CHECK_OFF..].copy_from_slice(&sum.to_le_bytes());
    true
}

/// Rows and their count. `None` on bad magic, version, checksum, count,
/// mode, or a duplicate offset.
pub fn decode(buf: &[u8]) -> Option<([PinRow; MAX_ROWS], usize)> {
    if buf.len() < 512 || &buf[..8] != MAGIC || buf[8] != VERSION {
        return None;
    }
    let sum = u32::from_le_bytes(buf[CHECK_OFF..512].try_into().ok()?);
    if sum != checksum(&buf[..CHECK_OFF]) {
        return None;
    }
    let count = usize::from(buf[9]);
    if count > MAX_ROWS {
        return None;
    }
    let mut rows = [(0u64, PinMode::Auto); MAX_ROWS];
    for i in 0..count {
        let at = HEADER + i * REC;
        let off = u64::from_le_bytes(buf[at..at + 8].try_into().ok()?);
        let arg = u16::from_le_bytes([buf[at + 10], buf[at + 11]]);
        let mode = PinMode::decode(buf[at + 8], arg)?;
        if rows[..i].iter().any(|r| r.0 == off) {
            return None;
        }
        rows[i] = (off, mode);
    }
    Some((rows, count))
}

// ---- saved rows -----------------------------------------------------------

/// Leaf lock over the saved rows. The REST route, disk delete, and the
/// PERC flush share them.
static PIN_LOCK: AtomicBool = AtomicBool::new(false);
static ROW_OFF: [AtomicU64; MAX_ROWS] = [const { AtomicU64::new(0) }; MAX_ROWS];
static ROW_VAL: [AtomicU32; MAX_ROWS] = [const { AtomicU32::new(0) }; MAX_ROWS];
static ROW_N: AtomicU8 = AtomicU8::new(0);
static GEN: AtomicU32 = AtomicU32::new(0);
static DIRTY: AtomicBool = AtomicBool::new(false);

struct Rows {
    rows: [PinRow; MAX_ROWS],
    n: usize,
}

impl Rows {
    fn load() -> Self {
        let n = usize::from(ROW_N.load(Ordering::Relaxed)).min(MAX_ROWS);
        let mut rows = [(0u64, PinMode::Auto); MAX_ROWS];
        for (i, row) in rows.iter_mut().enumerate().take(n) {
            let v = ROW_VAL[i].load(Ordering::Relaxed);
            let mode = PinMode::decode((v >> 16) as u8, v as u16).unwrap_or(PinMode::Auto);
            *row = (ROW_OFF[i].load(Ordering::Relaxed), mode);
        }
        Self { rows, n }
    }

    fn store(&self) {
        for (i, &(off, mode)) in self.rows[..self.n].iter().enumerate() {
            let (code, arg) = mode.code();
            ROW_OFF[i].store(off, Ordering::Relaxed);
            ROW_VAL[i].store((u32::from(code) << 16) | u32::from(arg), Ordering::Relaxed);
        }
        ROW_N.store(self.n as u8, Ordering::Relaxed);
    }

    fn find(&self, off: u64) -> Option<usize> {
        self.rows[..self.n].iter().position(|r| r.0 == off)
    }
}

fn locked<R>(f: impl FnOnce(&mut Rows) -> R) -> R {
    while PIN_LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    let mut rows = Rows::load();
    let out = f(&mut rows);
    PIN_LOCK.store(false, Ordering::Release);
    out
}

fn commit(rows: &Rows) {
    rows.store();
    GEN.fetch_add(1, Ordering::Relaxed);
    DIRTY.store(true, Ordering::Relaxed);
}

/// Load the boot sector. A bad sector leaves every disk on `Auto`.
pub fn restore(sector: &[u8]) -> usize {
    let (rows, n) = decode(sector).unwrap_or(([(0, PinMode::Auto); MAX_ROWS], 0));
    locked(|_| {
        Rows { rows, n }.store();
        DIRTY.store(false, Ordering::Relaxed);
    });
    n
}

pub fn get(spare_off: u64) -> PinMode {
    locked(|r| r.find(spare_off).map_or(PinMode::Auto, |i| r.rows[i].1))
}

/// Store `mode` for `spare_off` without a topology check. `Auto` removes
/// the row. `Err` when the table is full.
pub fn put(spare_off: u64, mode: PinMode) -> Result<PinMode, &'static str> {
    if mode == PinMode::Auto {
        return Ok(remove(spare_off).unwrap_or(PinMode::Auto));
    }
    let (code, arg) = mode.code();
    if PinMode::decode(code, arg).is_none() {
        return Err("badpin");
    }
    locked(|r| {
        let prev = match r.find(spare_off) {
            Some(i) => core::mem::replace(&mut r.rows[i].1, mode),
            None if r.n < MAX_ROWS => {
                r.rows[r.n] = (spare_off, mode);
                r.n += 1;
                PinMode::Auto
            }
            None => return Err("pinfull"),
        };
        commit(r);
        Ok(prev)
    })
}

/// Drop the row for `spare_off`. Returns what it held.
pub fn remove(spare_off: u64) -> Option<PinMode> {
    locked(|r| {
        let i = r.find(spare_off)?;
        let prev = r.rows[i].1;
        r.rows.copy_within(i + 1..r.n, i);
        r.n -= 1;
        commit(r);
        Some(prev)
    })
}

/// Drop the row and write the sector. Call with no other lock held.
pub fn forget(spare_off: u64) {
    if remove(spare_off).is_some() {
        crate::mgmt::megaraid::flush_guest_pin();
    }
}

pub fn copy_dirty() -> Option<(u32, [u8; 512])> {
    locked(|r| {
        if !DIRTY.load(Ordering::Relaxed) {
            return None;
        }
        let mut sector = [0u8; 512];
        encode(&r.rows[..r.n], &mut sector).then(|| (GEN.load(Ordering::Relaxed), sector))
    })
}

pub fn ack_dirty(gen: u32) {
    locked(|_| {
        if GEN.load(Ordering::Relaxed) == gen {
            DIRTY.store(false, Ordering::Relaxed);
        }
    });
}

// ---- validation and request body ------------------------------------------

/// Check `mode` against the host cores online now.
pub fn validate(mode: PinMode) -> Result<(), &'static str> {
    let online = host_smp::cores_online();
    match mode {
        PinMode::Auto => Ok(()),
        PinMode::Numa(n) => {
            if n >= host_smp::node_count() {
                Err("badnode")
            } else if host_smp::node_core_mask(n, online) == 0 {
                Err("emptynode")
            } else {
                Ok(())
            }
        }
        PinMode::Cores(mask) => {
            if mask == 0 {
                return Err("nocores");
            }
            for c in 0..host_smp::MAX_CORES {
                if mask & (1 << c) == 0 {
                    continue;
                }
                if c >= online {
                    return Err("offline");
                }
                if host_smp::watchdog_core(online) == Some(c) {
                    return Err("watchdog");
                }
            }
            Ok(())
        }
    }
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

    /// A non-negative integer, saturated so a huge one fails validation.
    fn int(&mut self) -> Result<u32, &'static str> {
        self.ws();
        let start = self.i;
        let mut v = 0u32;
        while let Some(&c) = self.b.get(self.i) {
            if !c.is_ascii_digit() {
                break;
            }
            v = v.saturating_mul(10).saturating_add(u32::from(c - b'0'));
            self.i += 1;
        }
        if self.i == start {
            return Err("badjson");
        }
        Ok(v)
    }
}

/// Parse `{"mode":"auto"}`, `{"mode":"numa","node":0}`, or
/// `{"mode":"cores","cores":[2,3]}`. Unknown and repeated keys are refused.
pub fn parse_body(body: &str) -> Result<PinMode, &'static str> {
    if body.len() > 512 {
        return Err("badjson");
    }
    let mut j = Json { b: body.as_bytes(), i: 0 };
    let mut mode: Option<&[u8]> = None;
    let mut node: Option<u32> = None;
    let mut cores: Option<(u16, bool)> = None;
    j.need(b'{')?;
    if !j.eat(b'}') {
        loop {
            let key = j.string()?;
            j.need(b':')?;
            match key {
                b"mode" if mode.is_none() => mode = Some(j.string()?),
                b"node" if node.is_none() => node = Some(j.int()?),
                b"cores" if cores.is_none() => {
                    j.need(b'[')?;
                    let (mut mask, mut beyond) = (0u16, false);
                    if !j.eat(b']') {
                        loop {
                            let c = j.int()?;
                            if (c as usize) < host_smp::MAX_CORES {
                                mask |= 1 << c;
                            } else {
                                beyond = true;
                            }
                            if j.eat(b']') {
                                break;
                            }
                            j.need(b',')?;
                        }
                    }
                    cores = Some((mask, beyond));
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
    match (mode, node, cores) {
        (Some(b"auto"), None, None) => Ok(PinMode::Auto),
        (Some(b"numa"), Some(n), None) => {
            if n >= u32::from(host_smp::node_count()) {
                Err("badnode")
            } else {
                Ok(PinMode::Numa(n as u8))
            }
        }
        (Some(b"cores"), None, Some((_, true))) => Err("offline"),
        (Some(b"cores"), None, Some((mask, false))) => Ok(PinMode::Cores(mask)),
        _ => Err("badmode"),
    }
}

// ---- per-slot runtime policy ----------------------------------------------

/// Explicit core mask of each slot. 0 means `Auto`.
static SLOT_PIN_MASK: [AtomicU16; MAX_GUESTS] = [const { AtomicU16::new(0) }; MAX_GUESTS];
static SLOT_PREF_NUMA: [AtomicU8; MAX_GUESTS] = [const { AtomicU8::new(NO_NODE) }; MAX_GUESTS];
static SLOT_RAM_NUMA: [AtomicU8; MAX_GUESTS] = [const { AtomicU8::new(NO_NODE) }; MAX_GUESTS];
static SLOT_MODE: [AtomicU8; MAX_GUESTS] = [const { AtomicU8::new(MODE_AUTO) }; MAX_GUESTS];

/// What placement reads for one slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinPolicy {
    /// `Some` for an explicit `Numa` or `Cores` pin.
    pub mask: Option<u16>,
    pub pref_numa: Option<u8>,
    pub ram_numa: Option<u8>,
    pub mode: &'static str,
}

fn node(v: u8) -> Option<u8> {
    (v != NO_NODE).then_some(v)
}

/// The HPA that stands for a guest's RAM: the first sample on the node
/// holding most samples. `fallback` when no sample maps to a node.
pub fn dominant_ram_hpa(samples: impl Iterator<Item = u64>, fallback: u64) -> u64 {
    let mut seen = [(0u32, 0u64); hw_topo::HW_NUMA_CAP];
    hw_topo::with_topo(|t| {
        if t.mem_count == 0 {
            return;
        }
        for hpa in samples {
            if hpa == 0 {
                continue;
            }
            if let Some(n) = t.node_for_hpa(hpa) {
                let e = &mut seen[usize::from(n) % hw_topo::HW_NUMA_CAP];
                if e.0 == 0 {
                    e.1 = hpa;
                }
                e.0 += 1;
            }
        }
    });
    let mut best = (0u32, fallback);
    for e in seen {
        if e.0 > best.0 {
            best = e;
        }
    }
    best.1
}

/// Arm `slot` with the saved policy of `spare_off`. A saved policy this
/// boot cannot honor (fewer cores or nodes online) runs as `Auto`.
pub fn on_accepted_start(slot: usize, spare_off: u64, ram_hpa: u64) {
    if slot >= MAX_GUESTS {
        return;
    }
    let saved = get(spare_off);
    let mode = match validate(saved) {
        Ok(()) => saved,
        Err(why) => {
            let mut b = [0u8; 96];
            let mut w = Buf::new(&mut b);
            let _ = write!(w, "boot: B17 pin slot={slot} ignored reason={why} pin=");
            saved.write_compact(&mut w);
            crate::boot::serial::write_line_nowait(w.text());
            PinMode::Auto
        }
    };
    let ram = if ram_hpa == 0 {
        None
    } else {
        hw_topo::numa_domain_for_hpa(ram_hpa)
    };
    let online = host_smp::cores_online();
    let (mask, pref) = match mode {
        PinMode::Auto => (0, ram),
        PinMode::Numa(n) => (host_smp::node_core_mask(n, online), Some(n)),
        PinMode::Cores(m) => (m, None),
    };
    SLOT_RAM_NUMA[slot].store(ram.unwrap_or(NO_NODE), Ordering::Release);
    SLOT_PREF_NUMA[slot].store(pref.unwrap_or(NO_NODE), Ordering::Release);
    SLOT_MODE[slot].store(mode.code().0, Ordering::Release);
    SLOT_PIN_MASK[slot].store(mask, Ordering::Release);
}

/// Arm the slot that is about to launch, from the disk it holds.
pub fn arm_for_launch(slot: usize, ram_hpa: u64) {
    use crate::mgmt::perc_boot_choice::{vmcs_guest, VmcsGuest};
    match slot::with_slot(slot, vmcs_guest) {
        VmcsGuest::Window => on_accepted_start(slot, 0, ram_hpa),
        VmcsGuest::Tail(off) => on_accepted_start(slot, off, ram_hpa),
        VmcsGuest::None => clear_slot(slot),
    }
}

pub fn clear_slot(slot: usize) {
    if slot >= MAX_GUESTS {
        return;
    }
    SLOT_PIN_MASK[slot].store(0, Ordering::Release);
    SLOT_PREF_NUMA[slot].store(NO_NODE, Ordering::Release);
    SLOT_RAM_NUMA[slot].store(NO_NODE, Ordering::Release);
    SLOT_MODE[slot].store(MODE_AUTO, Ordering::Release);
}

/// Lock-free read of the armed policy.
pub fn slot_policy(slot: usize) -> PinPolicy {
    if slot >= MAX_GUESTS {
        return PinPolicy { mask: None, pref_numa: None, ram_numa: None, mode: "auto" };
    }
    let mask = SLOT_PIN_MASK[slot].load(Ordering::Acquire);
    PinPolicy {
        mask: (mask != 0).then_some(mask),
        pref_numa: node(SLOT_PREF_NUMA[slot].load(Ordering::Acquire)),
        ram_numa: node(SLOT_RAM_NUMA[slot].load(Ordering::Acquire)),
        mode: match SLOT_MODE[slot].load(Ordering::Acquire) {
            MODE_NUMA => "numa",
            MODE_CORES => "cores",
            _ => "auto",
        },
    }
}

#[cfg(test)]
pub fn reset_for_test() {
    restore(&[0u8; 512]);
    for s in 0..MAX_GUESTS {
        clear_slot(s);
    }
}

// ---- audit and JSON -------------------------------------------------------

/// `RAYNU-V-AUDIT:` line for a saved or cleared pin. `AuditEvent` lives in
/// the Proven Core, so this record goes to the host log only.
pub fn format_audit(spare_off: u64, prev: PinMode, now: PinMode, out: &mut [u8]) -> usize {
    let mut w = Buf::new(out);
    let _ = w.write_str(if now == PinMode::Auto {
        "RAYNU-V-AUDIT: GuestPinCleared off_mib="
    } else {
        "RAYNU-V-AUDIT: GuestPinSaved off_mib="
    });
    let _ = write!(w, "{} prev=", spare_off >> 20);
    prev.write_compact(&mut w);
    let _ = w.write_str(" pin=");
    now.write_compact(&mut w);
    w.done()
}

/// Save or clear after [`validate`], flush, and log. Returns the reply body.
pub fn apply(spare_off: u64, mode: PinMode, out: &mut [u8]) -> Result<usize, &'static str> {
    let prev = put(spare_off, mode)?;
    crate::mgmt::megaraid::flush_guest_pin();
    if prev != mode {
        let mut line = [0u8; 160];
        let n = format_audit(spare_off, prev, mode, &mut line);
        if let Ok(s) = core::str::from_utf8(&line[..n]) {
            crate::boot::serial::write_line_nowait(s);
        }
    }
    let mut w = Buf::new(out);
    let _ = write!(w, "{{\"ok\":true,\"off\":{spare_off},\"pin\":\"");
    mode.write_compact(&mut w);
    let _ = w.write_str("\"}");
    Ok(w.done())
}

fn write_opt(w: &mut impl Write, v: Option<u8>) {
    let _ = match v {
        Some(n) => write!(w, "{n}"),
        None => w.write_str("null"),
    };
}

/// `,"pin":"…"`, plus `,"placement":{…}` for a running slot.
pub fn write_row(w: &mut impl Write, spare_off: u64, running: Option<usize>) {
    let _ = w.write_str(",\"pin\":\"");
    get(spare_off).write_compact(w);
    let _ = w.write_char('"');
    let Some(s) = running else {
        return;
    };
    let _ = w.write_str(",\"placement\":{\"ram_numa\":");
    write_opt(w, slot_policy(s).ram_numa);
    let _ = w.write_str(",\"cores\":[");
    let mut first = true;
    for v in 0..MAX_VCPUS {
        if !slot::is_on(s) || !slot::vcpu_up(s, v) {
            continue;
        }
        if !first {
            let _ = w.write_char(',');
        }
        first = false;
        let _ = write!(w, "{}", host_smp::assigned(slot::unit(s, v)));
    }
    let _ = w.write_str("]}");
}

/// `GET /perc/topology`. 0 when `out` is short.
pub fn topology_json(out: &mut [u8]) -> usize {
    use crate::mgmt::perc_boot_choice::{vmcs_guest, VmcsGuest};
    let online = host_smp::cores_online().min(host_smp::MAX_CORES);
    let nodes = host_smp::node_count();
    let srat = host_smp::numa_from_srat();
    let wd = host_smp::watchdog_core(online);
    let mut disks = [None; MAX_GUESTS];
    for (s, d) in disks.iter_mut().enumerate() {
        if slot::is_on(s) {
            *d = match slot::with_slot(s, vmcs_guest) {
                VmcsGuest::Window => Some(0),
                VmcsGuest::Tail(off) => Some(off),
                VmcsGuest::None => None,
            };
        }
    }
    let mut w = Buf::new(out);
    let _ = write!(w, "{{\"ok\":true,\"source\":\"{}\",\"nodes\":[", if srat { "srat" } else { "package" });
    for n in 0..nodes {
        let cpus = (0..online).filter(|&c| host_smp::core_numa(c) == n).count();
        let ram = hw_topo::with_topo(|t| {
            if srat && usize::from(n) < t.numa_count {
                t.numa[usize::from(n)].ram_mib
            } else if nodes == 1 {
                t.total_ram_mib
            } else {
                0
            }
        });
        if n > 0 {
            let _ = w.write_char(',');
        }
        let _ = write!(
            w,
            "{{\"id\":{n},\"ram_mib\":{ram},\"cpus\":{cpus},\"core_mask\":{},\"distances\":[",
            host_smp::node_core_mask(n, online)
        );
        if srat && hw_topo::slit_distance(n, n).is_some() {
            for m in 0..nodes {
                if m > 0 {
                    let _ = w.write_char(',');
                }
                write_opt(&mut w, hw_topo::slit_distance(n, m));
            }
        }
        let _ = w.write_str("]}");
    }
    let _ = w.write_str("],\"watchdog_core\":");
    write_opt(&mut w, wd.map(|c| c as u8));
    let _ = w.write_str(",\"cores\":[");
    for c in 0..online {
        if c > 0 {
            let _ = w.write_char(',');
        }
        let _ = write!(
            w,
            "{{\"core\":{c},\"apic_id\":{},\"package\":{},\"numa\":{},\"watchdog\":{},\"units\":[",
            host_smp::apic_id_of(c),
            host_smp::core_package(c),
            host_smp::core_numa(c),
            wd == Some(c)
        );
        let mut first = true;
        for (s, disk) in disks.iter().enumerate() {
            if !slot::is_on(s) {
                continue;
            }
            for v in 0..MAX_VCPUS {
                if !slot::vcpu_up(s, v) || host_smp::assigned(slot::unit(s, v)) != c {
                    continue;
                }
                if !first {
                    let _ = w.write_char(',');
                }
                first = false;
                let _ = write!(
                    w,
                    "{{\"slot\":{s},\"vcpu\":{v},\"mode\":\"{}\",\"paused\":{}",
                    slot_policy(s).mode,
                    crate::mgmt::guest_pause::frozen(s)
                );
                if let Some(off) = disk {
                    let _ = write!(w, ",\"off\":{off}");
                }
                let _ = w.write_char('}');
            }
        }
        let _ = w.write_str("]}");
    }
    let _ = w.write_str("]}");
    w.done()
}

#[cfg(test)]
#[path = "guest_pin_test.rs"]
pub(crate) mod guest_pin_test;
