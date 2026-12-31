//! Operator-assigned guest display names.
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests.
//!
//! One 512-byte sector four below the cloud-init seeds holds up to 16
//! rows. Each row is a guest disk `spare_off` and a 1..=22 character
//! printable ASCII name. A disk with no row keeps the generic catalog
//! label. The table is display-only: Start, pin, and quota do not read it.
//!
//! `NAME_LOCK` is a leaf. Nothing under it takes PercLock, another module
//! lock, or a guest slot lock.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

pub const MAGIC: &[u8; 8] = b"RAYNUNAM";
const VERSION: u8 = 1;
const HEADER: usize = 16;
/// `spare_off` (8) plus a 22-byte name. Length is the first zero, or 22.
const REC: usize = 30;
pub const MAX_ROWS: usize = crate::mgmt::disk_store::DATASTORE_DISK_MAX;
pub const NAME_MAX: usize = 22;
const CHECK_OFF: usize = 508;
const _: () = assert!(HEADER + REC * MAX_ROWS <= CHECK_OFF);
const _: () = assert!(REC == 8 + NAME_MAX);

/// OpenAPI contract path (E12). Firmware matches this exact path.
pub const NAME_PATH: &str = "/perc/guests/name";

/// Longest accepted `POST /perc/guests/name` body.
pub const BODY_MAX: usize = 256;

/// One saved row: disk offset and a validated name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameRow {
    pub spare_off: u64,
    pub len: u8,
    pub name: [u8; NAME_MAX],
}

impl NameRow {
    pub const EMPTY: Self = Self {
        spare_off: 0,
        len: 0,
        name: [0; NAME_MAX],
    };

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.name[..usize::from(self.len)]).unwrap_or("")
    }
}

/// LBA of the name sector: four below the seed sectors, inside the high
/// metadata reserve, never LBA 0, and strictly above the firmware header.
pub fn name_lba(spare_bytes: u64) -> Option<u64> {
    let lba = crate::mgmt::cloud_init::seed_lba(spare_bytes)?.checked_sub(4)?;
    let last = crate::mgmt::megaraid::spare_last_lba(spare_bytes)?;
    let floor = last
        .checked_add(1)?
        .checked_sub(crate::mgmt::megaraid::HIGH_META_RESERVE / 512)?;
    let header = crate::mgmt::fw_update::fw_map(spare_bytes)?.header_lba;
    (lba > 0 && lba >= floor && header < lba).then_some(lba)
}

fn checksum(bytes: &[u8]) -> u32 {
    crate::raynu_f::tables::crc32(bytes)
}

/// 1..=22 printable ASCII. Quotes, backslash, and HTML specials are refused
/// so a name can sit in JSON and in the page without escaping.
pub fn name_ok(name: &[u8]) -> bool {
    if name.is_empty() || name.len() > NAME_MAX {
        return false;
    }
    if name[0] == b' ' || name[name.len() - 1] == b' ' {
        return false;
    }
    name.iter().all(|&c| {
        (0x20..=0x7e).contains(&c) && !matches!(c, b'"' | b'\'' | b'<' | b'>' | b'&' | b'\\' | b'`')
    })
}

fn pack_name(name: &[u8]) -> Option<[u8; NAME_MAX]> {
    if !name_ok(name) {
        return None;
    }
    let mut out = [0u8; NAME_MAX];
    out[..name.len()].copy_from_slice(name);
    Some(out)
}

fn unpack_name(raw: &[u8]) -> Option<(u8, [u8; NAME_MAX])> {
    if raw.len() < NAME_MAX {
        return None;
    }
    let mut len = 0usize;
    while len < NAME_MAX && raw[len] != 0 {
        len += 1;
    }
    if !name_ok(&raw[..len]) {
        return None;
    }
    if raw[len..NAME_MAX].iter().any(|&b| b != 0) {
        return None;
    }
    let mut name = [0u8; NAME_MAX];
    name.copy_from_slice(&raw[..NAME_MAX]);
    Some((len as u8, name))
}

pub fn encode(rows: &[NameRow], buf: &mut [u8; 512]) -> bool {
    if rows.len() > MAX_ROWS {
        return false;
    }
    buf.fill(0);
    buf[..8].copy_from_slice(MAGIC);
    buf[8] = VERSION;
    buf[9] = rows.len() as u8;
    for (i, row) in rows.iter().enumerate() {
        if unpack_name(&row.name).is_none()
            || usize::from(row.len) == 0
            || row.as_str().len() != usize::from(row.len)
            || rows[..i].iter().any(|r| r.spare_off == row.spare_off)
        {
            return false;
        }
        let at = HEADER + i * REC;
        buf[at..at + 8].copy_from_slice(&row.spare_off.to_le_bytes());
        buf[at + 8..at + REC].copy_from_slice(&row.name);
    }
    let sum = checksum(&buf[..CHECK_OFF]);
    buf[CHECK_OFF..].copy_from_slice(&sum.to_le_bytes());
    true
}

/// Rows and their count. `None` on bad magic, version, checksum, count,
/// name, or a duplicate offset.
pub fn decode(buf: &[u8]) -> Option<([NameRow; MAX_ROWS], usize)> {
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
    let mut rows = [NameRow::EMPTY; MAX_ROWS];
    for i in 0..count {
        let at = HEADER + i * REC;
        let off = u64::from_le_bytes(buf[at..at + 8].try_into().ok()?);
        let (len, name) = unpack_name(&buf[at + 8..at + REC])?;
        if rows[..i].iter().any(|r| r.spare_off == off) {
            return None;
        }
        rows[i] = NameRow {
            spare_off: off,
            len,
            name,
        };
    }
    Some((rows, count))
}

// ---- saved rows -----------------------------------------------------------

/// Leaf lock over the saved rows. The REST route, disk delete, and the
/// PERC flush share them.
static NAME_LOCK: AtomicBool = AtomicBool::new(false);
static ROW_OFF: [AtomicU64; MAX_ROWS] = [const { AtomicU64::new(0) }; MAX_ROWS];
static ROW_LEN: [AtomicU8; MAX_ROWS] = [const { AtomicU8::new(0) }; MAX_ROWS];
static ROW_NAME: [[AtomicU8; NAME_MAX]; MAX_ROWS] =
    [const { [const { AtomicU8::new(0) }; NAME_MAX] }; MAX_ROWS];
static ROW_N: AtomicU8 = AtomicU8::new(0);
static GEN: AtomicU32 = AtomicU32::new(0);
static DIRTY: AtomicBool = AtomicBool::new(false);

struct Rows {
    rows: [NameRow; MAX_ROWS],
    n: usize,
}

impl Rows {
    fn load() -> Self {
        let n = usize::from(ROW_N.load(Ordering::Relaxed)).min(MAX_ROWS);
        let mut rows = [NameRow::EMPTY; MAX_ROWS];
        for (i, row) in rows.iter_mut().enumerate().take(n) {
            let mut name = [0u8; NAME_MAX];
            for (b, slot) in name.iter_mut().zip(ROW_NAME[i].iter()) {
                *b = slot.load(Ordering::Relaxed);
            }
            *row = NameRow {
                spare_off: ROW_OFF[i].load(Ordering::Relaxed),
                len: ROW_LEN[i].load(Ordering::Relaxed),
                name,
            };
        }
        Self { rows, n }
    }

    fn store(&self) {
        for (i, row) in self.rows[..self.n].iter().enumerate() {
            ROW_OFF[i].store(row.spare_off, Ordering::Relaxed);
            ROW_LEN[i].store(row.len, Ordering::Relaxed);
            for (slot, &b) in ROW_NAME[i].iter().zip(row.name.iter()) {
                slot.store(b, Ordering::Relaxed);
            }
        }
        ROW_N.store(self.n as u8, Ordering::Relaxed);
    }

    fn find(&self, off: u64) -> Option<usize> {
        self.rows[..self.n].iter().position(|r| r.spare_off == off)
    }
}

fn locked<R>(f: impl FnOnce(&mut Rows) -> R) -> R {
    while NAME_LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    let mut rows = Rows::load();
    let out = f(&mut rows);
    NAME_LOCK.store(false, Ordering::Release);
    out
}

fn commit(rows: &Rows) {
    rows.store();
    GEN.fetch_add(1, Ordering::Relaxed);
    DIRTY.store(true, Ordering::Relaxed);
}

/// Load the boot sector. A bad sector leaves every disk unnamed.
pub fn restore(sector: &[u8]) -> usize {
    let (rows, n) = decode(sector).unwrap_or(([NameRow::EMPTY; MAX_ROWS], 0));
    locked(|_| {
        Rows { rows, n }.store();
        DIRTY.store(false, Ordering::Relaxed);
    });
    n
}

/// Copy the saved name for `spare_off`. `None` when the disk has no row.
pub fn copy_name(spare_off: u64) -> Option<([u8; NAME_MAX], usize)> {
    locked(|r| {
        let i = r.find(spare_off)?;
        Some((r.rows[i].name, usize::from(r.rows[i].len)))
    })
}

/// Store `name` for `spare_off`. An empty `name` removes the row.
/// `Err` when the name is invalid or the table is full.
pub fn put(spare_off: u64, name: &[u8]) -> Result<(), &'static str> {
    if name.is_empty() {
        let _ = remove(spare_off);
        return Ok(());
    }
    let packed = pack_name(name).ok_or("badname")?;
    let len = name.len() as u8;
    locked(|r| {
        match r.find(spare_off) {
            Some(i) => {
                r.rows[i].len = len;
                r.rows[i].name = packed;
            }
            None if r.n < MAX_ROWS => {
                r.rows[r.n] = NameRow {
                    spare_off,
                    len,
                    name: packed,
                };
                r.n += 1;
            }
            None => return Err("namefull"),
        }
        commit(r);
        Ok(())
    })
}

/// Drop the row for `spare_off`. Returns whether a row was present.
pub fn remove(spare_off: u64) -> bool {
    locked(|r| {
        let Some(i) = r.find(spare_off) else {
            return false;
        };
        r.rows.copy_within(i + 1..r.n, i);
        r.n -= 1;
        r.rows[r.n] = NameRow::EMPTY;
        commit(r);
        true
    })
}

/// Drop the row and write the sector. Call with no other lock held.
pub fn forget(spare_off: u64) {
    if remove(spare_off) {
        crate::mgmt::megaraid::flush_guest_name();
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

#[cfg(test)]
pub fn reset_for_test() {
    restore(&[0u8; 512]);
}

// ---- request body ---------------------------------------------------------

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

    /// A non-negative integer. Overflow is refused.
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
                .ok_or("badoff")?;
            self.i += 1;
        }
        if self.i == start {
            return Err("badjson");
        }
        Ok(v)
    }
}

/// Parse `{"off": <u64>, "name": "<string>"}`. Unknown and repeated keys
/// are refused. An empty name is a clear.
pub fn parse_body(body: &str) -> Result<(u64, &str), &'static str> {
    if body.len() > BODY_MAX {
        return Err("badjson");
    }
    let mut j = Json {
        b: body.as_bytes(),
        i: 0,
    };
    let mut off: Option<u64> = None;
    let mut name: Option<&[u8]> = None;
    j.need(b'{')?;
    if !j.eat(b'}') {
        loop {
            let key = j.string()?;
            j.need(b':')?;
            match key {
                b"off" if off.is_none() => off = Some(j.u64()?),
                b"name" if name.is_none() => name = Some(j.string()?),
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
    let off = off.ok_or("badoff")?;
    let name = name.ok_or("badname")?;
    let name = core::str::from_utf8(name).map_err(|_| "badname")?;
    if !name.is_empty() && !name_ok(name.as_bytes()) {
        return Err("badname");
    }
    Ok((off, name))
}

/// `RAYNU-V-AUDIT:` line for a saved or cleared name. `AuditEvent` lives in
/// the Proven Core, so this record goes to the host log only.
pub fn format_audit(spare_off: u64, name: &str, out: &mut [u8]) -> usize {
    let mut n = 0usize;
    let put = |out: &mut [u8], n: &mut usize, s: &[u8]| {
        let room = out.len().saturating_sub(*n);
        let take = s.len().min(room);
        out[*n..*n + take].copy_from_slice(&s[..take]);
        *n += take;
    };
    if name.is_empty() {
        put(out, &mut n, b"RAYNU-V-AUDIT: GuestNameCleared off_mib=");
    } else {
        put(out, &mut n, b"RAYNU-V-AUDIT: GuestNameSaved off_mib=");
    }
    let mut tmp = [0u8; 20];
    let mib = spare_off >> 20;
    let digits = {
        let mut v = mib;
        let mut i = 20;
        if v == 0 {
            tmp[19] = b'0';
            1
        } else {
            while v > 0 {
                i -= 1;
                tmp[i] = b'0' + (v % 10) as u8;
                v /= 10;
            }
            20 - i
        }
    };
    let start = 20 - digits;
    put(out, &mut n, &tmp[start..]);
    if !name.is_empty() {
        put(out, &mut n, b" name=");
        put(out, &mut n, name.as_bytes());
    }
    n
}

/// Save or clear, flush, and log. Returns the reply body length.
pub fn apply(spare_off: u64, name: &str, out: &mut [u8]) -> Result<usize, &'static str> {
    put(spare_off, name.as_bytes())?;
    crate::mgmt::megaraid::flush_guest_name();
    let mut line = [0u8; 96];
    let n = format_audit(spare_off, name, &mut line);
    if let Ok(s) = core::str::from_utf8(&line[..n]) {
        crate::boot::serial::write_line_nowait(s);
    }
    let mut w = NameBuf::new(out);
    let _ = write!(w, "{{\"ok\":true,\"off\":{spare_off}");
    if name.is_empty() {
        let _ = w.write_str(",\"display_name\":null}");
    } else {
        let _ = write!(w, ",\"display_name\":\"{name}\"}}");
    }
    Ok(w.done())
}

/// `,"display_name":"…"` when a name is saved. Writes nothing when unset.
pub fn write_row(w: &mut impl Write, spare_off: u64) {
    let Some((name, len)) = copy_name(spare_off) else {
        return;
    };
    let Ok(text) = core::str::from_utf8(&name[..len]) else {
        return;
    };
    let _ = w.write_str(",\"display_name\":\"");
    let _ = w.write_str(text);
    let _ = w.write_char('"');
}

struct NameBuf<'a> {
    b: &'a mut [u8],
    n: usize,
    fit: bool,
}

impl<'a> NameBuf<'a> {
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
}

impl Write for NameBuf<'_> {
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

#[cfg(test)]
#[path = "guest_name_test.rs"]
mod guest_name_test;
