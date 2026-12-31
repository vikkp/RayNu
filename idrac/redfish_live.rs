//! Durable iDRAC settings, Redfish Tier 1 JSON (ADR-021 F3, ADR-005), and
//! the optional Tier 2 storage walk (ADR-021 C16).
//!
//! Pillar: [D]
//! Proven Core: **outside**
//!
//! The sector sits one LBA under the ISO checkpoint, which already occupies
//! `disk_table_lba - 1`. Guest carving stays below the firmware images.
//! The password is stored on that sector only when the operator opts in, and
//! it is never returned on the page. The bytes are unencrypted until A6 seals
//! them with the TPM. Unpinned iDRAC TLS is opportunistic encryption only.
//! A version-1 sector is still cleartext from an older build. Boot logs
//! `legacy-v1-cleartext` when that sector is loaded.

use crate::idrac::HealthState;
use core::sync::atomic::{AtomicBool, Ordering};

pub const MAGIC: &[u8; 8] = b"RAYNUIDR";
const VERSION: u8 = 1;
const VERSION_PERSIST: u8 = 2;
const CHECK_OFF: usize = 508;

pub const TEMP_CAP: usize = 16;
pub const FAN_CAP: usize = 16;
pub const PSU_CAP: usize = 4;
pub const NAME_N: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdracConfig {
    pub configured: bool,
    pub host: [u8; 4],
    pub port: u16,
    pub user: [u8; 48],
    pub user_len: u8,
    pub pass: [u8; 64],
    pub pass_len: u8,
    pub cert_pin: [u8; 32],
    /// True when this record was written to `idrac_cfg_lba` on purpose.
    pub persist: bool,
}

impl IdracConfig {
    pub const fn empty() -> Self {
        Self {
            configured: false,
            host: [0; 4],
            port: 443,
            user: [0; 48],
            user_len: 0,
            pass: [0; 64],
            pass_len: 0,
            cert_pin: [0; 32],
            persist: false,
        }
    }

    pub fn pin_active(&self) -> bool {
        self.cert_pin != [0; 32]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TempRow {
    pub name: [u8; NAME_N],
    pub name_len: u8,
    pub reading_celsius: i16,
    pub upper_critical: i16,
    pub health: HealthState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FanRow {
    pub name: [u8; NAME_N],
    pub name_len: u8,
    pub reading_rpm: u32,
    pub health: HealthState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PsuRow {
    pub name: [u8; NAME_N],
    pub name_len: u8,
    pub watts: u32,
    pub input_volts: u16,
    pub health: HealthState,
    pub present: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThermalSnap {
    pub temps: [TempRow; TEMP_CAP],
    pub temp_n: u8,
    pub fans: [FanRow; FAN_CAP],
    pub fan_n: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerSnap {
    pub psus: [PsuRow; PSU_CAP],
    pub psu_n: u8,
    pub total_watts: u32,
}

impl ThermalSnap {
    pub const fn empty() -> Self {
        Self {
            temps: [TempRow {
                name: [0; NAME_N],
                name_len: 0,
                reading_celsius: 0,
                upper_critical: 0,
                health: HealthState::Unknown,
            }; TEMP_CAP],
            temp_n: 0,
            fans: [FanRow {
                name: [0; NAME_N],
                name_len: 0,
                reading_rpm: 0,
                health: HealthState::Unknown,
            }; FAN_CAP],
            fan_n: 0,
        }
    }
}

impl PowerSnap {
    pub const fn empty() -> Self {
        Self {
            psus: [PsuRow {
                name: [0; NAME_N],
                name_len: 0,
                watts: 0,
                input_volts: 0,
                health: HealthState::Unknown,
                present: false,
            }; PSU_CAP],
            psu_n: 0,
            total_watts: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RedfishSnapshot {
    pub ok: bool,
    pub err: [u8; 24],
    pub err_len: u8,
    pub thermal: ThermalSnap,
    pub power: PowerSnap,
    pub last_poll_unix: u64,
    pub cert: [u8; 32],
    pub have_cert: bool,
    /// Tier 2. Its `ok` and `err` never feed the Tier 1 fields.
    pub storage: StorageSnap,
}

impl RedfishSnapshot {
    pub const fn empty() -> Self {
        Self {
            ok: false,
            err: [0; 24],
            err_len: 0,
            thermal: ThermalSnap::empty(),
            power: PowerSnap::empty(),
            last_poll_unix: 0,
            cert: [0; 32],
            have_cert: false,
            storage: StorageSnap::empty(),
        }
    }
}

struct CfgCell(core::cell::UnsafeCell<IdracConfig>);
struct SnapCell(core::cell::UnsafeCell<RedfishSnapshot>);
// SAFETY: `LOCK` covers both cells. The poller and the page take turns
// on the management core.
// KANI-TARGET: F3 iDRAC config (outside Proven Core).
unsafe impl Sync for CfgCell {}
unsafe impl Sync for SnapCell {}

struct DiskFlags {
    dirty: bool,
    wipe: bool,
    dirty_gen: u32,
    legacy_v1: bool,
}

impl DiskFlags {
    const fn empty() -> Self {
        Self {
            dirty: false,
            wipe: false,
            dirty_gen: 0,
            legacy_v1: false,
        }
    }
}

struct FlagCell(core::cell::UnsafeCell<DiskFlags>);
// SAFETY: `LOCK` covers this cell together with the config and snapshot.
unsafe impl Sync for FlagCell {}

static CFG: CfgCell = CfgCell(core::cell::UnsafeCell::new(IdracConfig::empty()));
static SNAP: SnapCell = SnapCell(core::cell::UnsafeCell::new(RedfishSnapshot::empty()));
static FLAGS: FlagCell = FlagCell(core::cell::UnsafeCell::new(DiskFlags::empty()));
static LOCK: AtomicBool = AtomicBool::new(false);
static POLL_REQ: AtomicBool = AtomicBool::new(false);

fn with_lock<R>(f: impl FnOnce(&mut IdracConfig, &mut RedfishSnapshot, &mut DiskFlags) -> R) -> R {
    while LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: lock held.
    // KANI-TARGET: F3 config lock (outside Proven Core).
    let out = unsafe { f(&mut *CFG.0.get(), &mut *SNAP.0.get(), &mut *FLAGS.0.get()) };
    LOCK.store(false, Ordering::Release);
    out
}

pub fn config() -> IdracConfig {
    with_lock(|c, _, _| *c)
}

pub fn snapshot() -> RedfishSnapshot {
    with_lock(|_, s, _| *s)
}

pub fn legacy_v1_loaded() -> bool {
    with_lock(|_, _, f| f.legacy_v1)
}

/// `persist` writes the password to `idrac_cfg_lba`. The default is RAM only.
/// A RAM-only save stages an empty sector so a previous opt-in does not
/// come back on the next boot.
pub fn store_config(mut cfg: IdracConfig, persist: bool) {
    cfg.persist = persist;
    with_lock(|c, s, f| {
        if c.host != cfg.host || c.port != cfg.port {
            s.storage.clear();
        }
        *c = cfg;
        f.wipe = !persist;
        f.dirty_gen = f.dirty_gen.wrapping_add(1);
        f.dirty = true;
        f.legacy_v1 = false;
    });
    POLL_REQ.store(true, Ordering::Release);
}

pub fn clear_config() {
    with_lock(|c, s, f| {
        *c = IdracConfig::empty();
        s.storage.clear();
        f.wipe = true;
        f.dirty_gen = f.dirty_gen.wrapping_add(1);
        f.dirty = true;
        f.legacy_v1 = false;
    });
    POLL_REQ.store(false, Ordering::Release);
}

pub fn request_poll() {
    POLL_REQ.store(true, Ordering::Release);
}

pub fn take_poll_request() -> bool {
    POLL_REQ.swap(false, Ordering::AcqRel)
}

pub fn poll_due(now_ms: u64, last_ms: u64, interval_ms: u64) -> bool {
    last_ms == 0 || now_ms.saturating_sub(last_ms) >= interval_ms
}

pub fn publish_snapshot(snap: RedfishSnapshot) {
    with_lock(|_, s, _| *s = snap);
}

/// Read the snapshot in place. The firmware stack is too small for copies.
pub fn with_snapshot<R>(f: impl FnOnce(&RedfishSnapshot) -> R) -> R {
    with_lock(|_, s, _| f(s))
}

pub fn is_configured() -> bool {
    with_lock(|c, _, _| c.configured)
}

/// Publish Tier 1 in place. The last storage result stays until the
/// storage walk that follows replaces it.
pub fn publish_tier1(thermal: &ThermalSnap, power: &PowerSnap, unix: u64, cert: Option<[u8; 32]>) {
    with_lock(|_, s, _| {
        s.ok = true;
        s.err = [0; 24];
        s.err_len = 0;
        s.thermal = *thermal;
        s.power = *power;
        s.last_poll_unix = unix;
        s.cert = cert.unwrap_or([0; 32]);
        s.have_cert = cert.is_some();
    });
}

/// Replace the Tier 2 storage result. Tier 1 fields are not written.
pub fn publish_storage(storage: &StorageSnap) {
    with_lock(|_, s, _| s.storage = *storage);
}

/// Record a Tier 2 failure and drop the rows. Tier 1 fields are not written.
pub fn set_storage_error(msg: &[u8]) {
    with_lock(|_, s, _| s.storage.fail(msg));
}

pub fn set_error(msg: &[u8]) {
    with_lock(|_, s, _| {
        s.ok = false;
        let n = msg.len().min(s.err.len());
        s.err[..n].copy_from_slice(&msg[..n]);
        if n < s.err.len() {
            s.err[n..].fill(0);
        }
        s.err_len = n as u8;
    });
}

pub fn copy_dirty() -> Option<(u32, [u8; 512])> {
    with_lock(|c, _, f| {
        if !f.dirty {
            return None;
        }
        let gen = f.dirty_gen;
        let cfg = if f.wipe { IdracConfig::empty() } else { *c };
        let mut sector = [0u8; 512];
        if !encode_config(&cfg, &mut sector) {
            return None;
        }
        Some((gen, sector))
    })
}

pub fn ack_dirty(gen: u32) {
    with_lock(|_, _, f| {
        if f.dirty_gen == gen {
            f.dirty = false;
        }
    });
}

pub fn restore(sector: &[u8]) {
    let Some(cfg) = decode_config(sector) else {
        return;
    };
    let legacy = cfg.configured && sector.get(8) == Some(&VERSION);
    if !cfg.configured || cfg.persist {
        with_lock(|c, _, f| {
            *c = cfg;
            f.legacy_v1 = legacy;
        });
    }
}

pub fn encode_config(cfg: &IdracConfig, buf: &mut [u8; 512]) -> bool {
    if cfg.user_len as usize > cfg.user.len() || cfg.pass_len as usize > cfg.pass.len() {
        return false;
    }
    buf.fill(0);
    buf[..8].copy_from_slice(MAGIC);
    buf[8] = VERSION_PERSIST;
    buf[9] = u8::from(cfg.configured);
    buf[163] = u8::from(cfg.persist);
    buf[10..14].copy_from_slice(&cfg.host);
    buf[14..16].copy_from_slice(&cfg.port.to_le_bytes());
    buf[16] = cfg.user_len;
    let ul = cfg.user_len as usize;
    buf[17..17 + ul].copy_from_slice(&cfg.user[..ul]);
    buf[65] = cfg.pass_len;
    let pl = cfg.pass_len as usize;
    buf[66..66 + pl].copy_from_slice(&cfg.pass[..pl]);
    buf[130..162].copy_from_slice(&cfg.cert_pin);
    let sum = crc32(&buf[..CHECK_OFF]);
    buf[CHECK_OFF..CHECK_OFF + 4].copy_from_slice(&sum.to_le_bytes());
    true
}

pub fn decode_config(buf: &[u8]) -> Option<IdracConfig> {
    if buf.len() < 512 || &buf[..8] != MAGIC {
        return None;
    }
    let version = buf[8];
    if version != VERSION && version != VERSION_PERSIST {
        return None;
    }
    let sum = u32::from_le_bytes(buf[CHECK_OFF..CHECK_OFF + 4].try_into().ok()?);
    if sum != crc32(&buf[..CHECK_OFF]) {
        return None;
    }
    let mut cfg = IdracConfig::empty();
    cfg.configured = buf[9] == 1;
    cfg.host.copy_from_slice(&buf[10..14]);
    cfg.port = u16::from_le_bytes(buf[14..16].try_into().ok()?);
    if cfg.port == 0 {
        cfg.port = 443;
    }
    cfg.user_len = buf[16];
    if cfg.user_len as usize > cfg.user.len() {
        return None;
    }
    cfg.user[..cfg.user_len as usize].copy_from_slice(&buf[17..17 + cfg.user_len as usize]);
    cfg.pass_len = buf[65];
    if cfg.pass_len as usize > cfg.pass.len() {
        return None;
    }
    cfg.pass[..cfg.pass_len as usize].copy_from_slice(&buf[66..66 + cfg.pass_len as usize]);
    cfg.cert_pin.copy_from_slice(&buf[130..162]);
    cfg.persist = version == VERSION || (version == VERSION_PERSIST && buf[163] == 1);
    Some(cfg)
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            let mask = (c & 1).wrapping_neg();
            c = (c >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !c
}

/// `Authorization: Basic ...` value, not the header name.
pub fn basic_token(user: &[u8], pass: &[u8], out: &mut [u8]) -> Option<usize> {
    if user.len() + 1 + pass.len() > 128 {
        return None;
    }
    let mut raw = [0u8; 128];
    let n = user.len();
    raw[..n].copy_from_slice(user);
    raw[n] = b':';
    raw[n + 1..n + 1 + pass.len()].copy_from_slice(pass);
    b64(&raw[..n + 1 + pass.len()], out)
}

fn b64(src: &[u8], out: &mut [u8]) -> Option<usize> {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let need = src.len().div_ceil(3) * 4;
    if out.len() < need {
        return None;
    }
    let mut o = 0;
    let mut i = 0;
    while i + 3 <= src.len() {
        let n = (u32::from(src[i]) << 16) | (u32::from(src[i + 1]) << 8) | u32::from(src[i + 2]);
        out[o] = T[((n >> 18) & 63) as usize];
        out[o + 1] = T[((n >> 12) & 63) as usize];
        out[o + 2] = T[((n >> 6) & 63) as usize];
        out[o + 3] = T[(n & 63) as usize];
        o += 4;
        i += 3;
    }
    if i < src.len() {
        let mut n = u32::from(src[i]) << 16;
        out[o] = T[((n >> 18) & 63) as usize];
        if i + 1 < src.len() {
            n |= u32::from(src[i + 1]) << 8;
            out[o + 1] = T[((n >> 12) & 63) as usize];
            out[o + 2] = T[((n >> 6) & 63) as usize];
            out[o + 3] = b'=';
        } else {
            out[o + 1] = T[((n >> 12) & 63) as usize];
            out[o + 2] = b'=';
            out[o + 3] = b'=';
        }
        o += 4;
    }
    Some(o)
}

/// Split an HTTP/1.1 response. Handles `Content-Length` and chunked bodies.
pub fn http_complete(raw: &[u8], body_out: &mut [u8]) -> Option<(u16, usize)> {
    http_complete_eof(raw, false, body_out)
}

/// Like [`http_complete`]. When `eof` is set and the header names neither
/// chunked encoding nor a content length, the bytes after the header are
/// the body (`Connection: close`).
pub fn http_complete_eof(raw: &[u8], eof: bool, body_out: &mut [u8]) -> Option<(u16, usize)> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = core::str::from_utf8(&raw[..split]).ok()?;
    let rest = &raw[split + 4..];
    let status = status_of(head)?;
    if header_has(head, "transfer-encoding", "chunked") {
        let n = dechunk(rest, body_out)?;
        return Some((status, n));
    }
    if let Some(len) = header_value(head, "content-length") {
        let len = parse_u64(len.trim())? as usize;
        if rest.len() < len || len > body_out.len() {
            return None;
        }
        body_out[..len].copy_from_slice(&rest[..len]);
        return Some((status, len));
    }
    if eof {
        let n = rest.len().min(body_out.len());
        body_out[..n].copy_from_slice(&rest[..n]);
        return Some((status, n));
    }
    None
}

fn status_of(head: &str) -> Option<u16> {
    let line = head.lines().next()?;
    let mut parts = line.split(' ');
    let _ = parts.next()?;
    parts.next()?.parse().ok()
}

fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    for line in head.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case(name) {
                return Some(v.trim());
            }
        }
    }
    None
}

fn header_has(head: &str, name: &str, needle: &str) -> bool {
    header_value(head, name)
        .map(|v| {
            v.as_bytes()
                .windows(needle.len())
                .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
        })
        .unwrap_or(false)
}

fn dechunk(src: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut i = 0usize;
    let mut o = 0usize;
    loop {
        let nl = src[i..].windows(2).position(|w| w == b"\r\n")?;
        let line = core::str::from_utf8(&src[i..i + nl]).ok()?;
        let hex = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex, 16).ok()?;
        i += nl + 2;
        if size == 0 {
            return Some(o);
        }
        if i + size > src.len() || o + size > out.len() {
            return None;
        }
        out[o..o + size].copy_from_slice(&src[i..i + size]);
        o += size;
        i += size;
        if src.get(i) != Some(&b'\r') || src.get(i + 1) != Some(&b'\n') {
            return None;
        }
        i += 2;
    }
}

fn parse_u64(s: &str) -> Option<u64> {
    let mut n = 0u64;
    if s.is_empty() {
        return None;
    }
    for c in s.bytes() {
        if !c.is_ascii_digit() {
            return None;
        }
        n = n.saturating_mul(10).saturating_add(u64::from(c - b'0'));
    }
    Some(n)
}

pub fn parse_thermal_json(body: &str) -> Result<ThermalSnap, &'static str> {
    let mut snap = ThermalSnap::empty();
    if let Some(arr) = keyed_array(body, "Temperatures") {
        for obj in objects(arr) {
            if state_absent(obj) {
                continue;
            }
            let Some(reading) = json_i32(obj, "ReadingCelsius") else {
                continue;
            };
            if snap.temp_n as usize >= TEMP_CAP {
                break;
            }
            let i = snap.temp_n as usize;
            copy_name(&mut snap.temps[i].name, &mut snap.temps[i].name_len, json_str(obj, "Name"));
            snap.temps[i].reading_celsius = reading as i16;
            snap.temps[i].upper_critical = json_i32(obj, "UpperThresholdCritical").unwrap_or(0) as i16;
            snap.temps[i].health = health_of(obj);
            snap.temp_n += 1;
        }
    }
    if let Some(arr) = keyed_array(body, "Fans") {
        for obj in objects(arr) {
            if state_absent(obj) {
                continue;
            }
            let Some(rpm) = json_i32(obj, "Reading") else {
                continue;
            };
            if rpm < 0 || snap.fan_n as usize >= FAN_CAP {
                continue;
            }
            let i = snap.fan_n as usize;
            let name = json_str(obj, "FanName").or_else(|| json_str(obj, "Name"));
            copy_name(&mut snap.fans[i].name, &mut snap.fans[i].name_len, name);
            snap.fans[i].reading_rpm = rpm as u32;
            snap.fans[i].health = health_of(obj);
            snap.fan_n += 1;
        }
    }
    Ok(snap)
}

pub fn parse_power_json(body: &str) -> Result<PowerSnap, &'static str> {
    let mut snap = PowerSnap::empty();
    if let Some(arr) = keyed_array(body, "PowerSupplies") {
        for obj in objects(arr) {
            if snap.psu_n as usize >= PSU_CAP {
                break;
            }
            let absent = state_absent(obj);
            let i = snap.psu_n as usize;
            copy_name(&mut snap.psus[i].name, &mut snap.psus[i].name_len, json_str(obj, "Name"));
            let watts = json_i32(obj, "PowerOutputWatts").or_else(|| json_i32(obj, "LastPowerOutputWatts"));
            snap.psus[i].watts = watts.unwrap_or(0).max(0) as u32;
            snap.psus[i].input_volts = json_i32(obj, "LineInputVoltage").unwrap_or(0).max(0) as u16;
            snap.psus[i].health = if absent { HealthState::Unknown } else { health_of(obj) };
            snap.psus[i].present = !absent;
            snap.psu_n += 1;
        }
    }
    if let Some(arr) = keyed_array(body, "PowerControl") {
        if let Some(obj) = objects(arr).next() {
            if let Some(w) = json_i32(obj, "PowerConsumedWatts") {
                snap.total_watts = w.max(0) as u32;
            }
        }
    }
    Ok(snap)
}

fn state_absent(obj: &str) -> bool {
    json_str(obj, "State").map(|s| s.eq_ignore_ascii_case("Absent")).unwrap_or(false)
}

fn health_of(obj: &str) -> HealthState {
    match json_str(obj, "Health") {
        Some(s) if s.eq_ignore_ascii_case("OK") => HealthState::Ok,
        Some(s) if s.eq_ignore_ascii_case("Warning") => HealthState::Warning,
        Some(s) if s.eq_ignore_ascii_case("Critical") => HealthState::Critical,
        _ => HealthState::Unknown,
    }
}

fn copy_name(dst: &mut [u8], len: &mut u8, src: Option<&str>) {
    let s = src.unwrap_or("");
    let n = s.len().min(dst.len());
    dst[..n].copy_from_slice(&s.as_bytes()[..n]);
    if n < dst.len() {
        dst[n..].fill(0);
    }
    *len = n as u8;
}

fn keyed_array<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let bytes = body.as_bytes();
    let k = key.as_bytes();
    let mut i = 0usize;
    while i + k.len() + 2 < bytes.len() {
        if bytes[i] == b'"'
            && bytes.get(i + 1..i + 1 + k.len()) == Some(k)
            && bytes.get(i + 1 + k.len()) == Some(&b'"')
        {
            let rest = &body[i + 2 + k.len()..];
            let b = rest.find('[')?;
            return bracket(&rest[b..]);
        }
        i += 1;
    }
    None
}

fn bracket(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    if b.first() != Some(&b'[') {
        return None;
    }
    let mut d = 0i32;
    let mut in_str = false;
    let mut escape = false;
    for (i, c) in b.iter().enumerate() {
        if in_str {
            if escape {
                escape = false;
            } else if *c == b'\\' {
                escape = true;
            } else if *c == b'"' {
                in_str = false;
            }
            continue;
        }
        if *c == b'"' {
            in_str = true;
            continue;
        }
        if *c == b'[' {
            d += 1;
        } else if *c == b']' {
            d -= 1;
            if d == 0 {
                return Some(&s[..=i]);
            }
        }
    }
    None
}

fn objects(arr: &str) -> ObjIter<'_> {
    ObjIter { s: arr, i: 0 }
}

struct ObjIter<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> Iterator for ObjIter<'a> {
    type Item = &'a str;
    fn next(&mut self) -> Option<Self::Item> {
        let b = self.s.as_bytes();
        let mut in_str = false;
        let mut escape = false;
        while self.i < b.len() {
            let c = b[self.i];
            if in_str {
                if escape {
                    escape = false;
                } else if c == b'\\' {
                    escape = true;
                } else if c == b'"' {
                    in_str = false;
                }
                self.i += 1;
                continue;
            }
            if c == b'"' {
                in_str = true;
                self.i += 1;
                continue;
            }
            if c == b'{' {
                let start = self.i;
                let mut d = 0i32;
                let mut ins = false;
                let mut esc = false;
                while self.i < b.len() {
                    let c = b[self.i];
                    if ins {
                        if esc {
                            esc = false;
                        } else if c == b'\\' {
                            esc = true;
                        } else if c == b'"' {
                            ins = false;
                        }
                        self.i += 1;
                        continue;
                    }
                    if c == b'"' {
                        ins = true;
                        self.i += 1;
                        continue;
                    }
                    if c == b'{' {
                        d += 1;
                    } else if c == b'}' {
                        d -= 1;
                        if d == 0 {
                            self.i += 1;
                            return Some(&self.s[start..self.i]);
                        }
                    }
                    self.i += 1;
                }
                return None;
            }
            self.i += 1;
        }
        None
    }
}

fn json_str<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let bytes = obj.as_bytes();
    let k = key.as_bytes();
    let mut i = 0usize;
    while i + k.len() + 2 < bytes.len() {
        if bytes[i] == b'"'
            && bytes.get(i + 1..i + 1 + k.len()) == Some(k)
            && bytes.get(i + 1 + k.len()) == Some(&b'"')
        {
            let rest = &obj[i + 2 + k.len()..];
            let colon = rest.find(':')?;
            let after = rest[colon + 1..].trim_start();
            if !after.starts_with('"') {
                return None;
            }
            let inner = &after[1..];
            let end = inner.find('"')?;
            return Some(&inner[..end]);
        }
        i += 1;
    }
    None
}

fn json_i32(obj: &str, key: &str) -> Option<i32> {
    let bytes = obj.as_bytes();
    let k = key.as_bytes();
    let mut i = 0usize;
    while i + k.len() + 2 < bytes.len() {
        if bytes[i] == b'"'
            && bytes.get(i + 1..i + 1 + k.len()) == Some(k)
            && bytes.get(i + 1 + k.len()) == Some(&b'"')
        {
            let rest = &obj[i + 2 + k.len()..];
            let colon = rest.find(':')?;
            let after = rest[colon + 1..].trim_start();
            return parse_i32(after);
        }
        i += 1;
    }
    None
}

fn parse_i32(s: &str) -> Option<i32> {
    let b = s.as_bytes();
    let mut i = 0usize;
    let mut neg = false;
    if b.first() == Some(&b'-') {
        neg = true;
        i = 1;
    }
    if i >= b.len() || !b[i].is_ascii_digit() {
        return None;
    }
    let mut n = 0i32;
    while i < b.len() && b[i].is_ascii_digit() {
        n = n.saturating_mul(10).saturating_add(i32::from(b[i] - b'0'));
        i += 1;
    }
    Some(if neg { -n } else { n })
}

// ---------------------------------------------------------------------------
// ADR-021 C16: Tier 2 storage health (ADR-005). DMTF Storage, Volume, and
// Drive schemas plus the Dell iDRAC9 OEM extensions.
// ---------------------------------------------------------------------------

pub const CTRL_CAP: usize = 4;
pub const VOL_CAP: usize = 8;
pub const DRIVE_CAP: usize = 16;
/// Longest `@odata.id` followed. A Dell drive path is about 130 bytes.
pub const PATH_N: usize = 192;
pub const STORAGE_PATH: &str = "/redfish/v1/Systems/System.Embedded.1/Storage";
const REDFISH_PREFIX: &str = "/redfish/v1/";

/// Fixed-capacity UTF-8 text. Longer input is cut on a character boundary.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FixedStr<const N: usize> {
    buf: [u8; N],
    len: u8,
}

impl<const N: usize> FixedStr<N> {
    pub const fn empty() -> Self {
        assert!(N <= 255);
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    pub fn from_text(s: &str) -> Self {
        let mut out = Self::empty();
        out.set(s);
        out
    }

    pub fn set(&mut self, s: &str) {
        self.clear();
        for c in s.chars() {
            if !self.push(c) {
                break;
            }
        }
    }

    fn clear(&mut self) {
        self.buf = [0; N];
        self.len = 0;
    }

    fn push(&mut self, c: char) -> bool {
        let at = self.len as usize;
        let n = c.len_utf8();
        if at + n > N {
            return false;
        }
        c.encode_utf8(&mut self.buf[at..at + n]);
        self.len += n as u8;
        true
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..(self.len as usize).min(N)]
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).unwrap_or("")
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn is(&self, other: &str) -> bool {
        same_word(self.as_str(), other)
    }
}

impl<const N: usize> core::fmt::Debug for FixedStr<N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(self.as_str(), f)
    }
}

pub type CtrlId = FixedStr<32>;
pub type RowId = FixedStr<64>;
pub type RowName = FixedStr<40>;
pub type StateText = FixedStr<20>;
pub type RaidText = FixedStr<16>;
pub type RedfishPath = FixedStr<PATH_N>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControllerRow {
    pub id: CtrlId,
    pub name: RowName,
    pub model: RowName,
    pub firmware: FixedStr<24>,
    pub health: HealthState,
    pub state: StateText,
}

impl ControllerRow {
    pub const fn empty() -> Self {
        Self {
            id: FixedStr::empty(),
            name: FixedStr::empty(),
            model: FixedStr::empty(),
            firmware: FixedStr::empty(),
            health: HealthState::Unknown,
            state: FixedStr::empty(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumeRow {
    pub id: RowId,
    pub name: RowName,
    pub controller_id: CtrlId,
    pub raid_type: FixedStr<24>,
    pub capacity_bytes: u64,
    pub health: HealthState,
    pub state: StateText,
    pub raid_status: RaidText,
    /// Progress of the operation named in `op_name`.
    pub rebuild_pct: Option<u8>,
    pub op_name: FixedStr<24>,
    pub remaining_redundancy: Option<u8>,
}

impl VolumeRow {
    pub const fn empty() -> Self {
        Self {
            id: FixedStr::empty(),
            name: FixedStr::empty(),
            controller_id: FixedStr::empty(),
            raid_type: FixedStr::empty(),
            capacity_bytes: 0,
            health: HealthState::Unknown,
            state: FixedStr::empty(),
            raid_status: FixedStr::empty(),
            rebuild_pct: None,
            op_name: FixedStr::empty(),
            remaining_redundancy: None,
        }
    }

    pub fn rebuilding(&self) -> bool {
        self.raid_status.is("Rebuilding") || is_rebuild_op(self.op_name.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DriveRow {
    pub id: RowId,
    pub name: RowName,
    pub controller_id: CtrlId,
    pub model: RowName,
    pub media_type: FixedStr<8>,
    pub protocol: FixedStr<8>,
    pub capacity_bytes: u64,
    pub health: HealthState,
    pub state: StateText,
    pub raid_status: RaidText,
    /// Empty when the drive is not a hot spare.
    pub hotspare: FixedStr<16>,
    pub failure_predicted: bool,
    pub life_left_pct: Option<u8>,
    pub rebuild_pct: Option<u8>,
    pub slot: Option<u16>,
}

impl DriveRow {
    pub const fn empty() -> Self {
        Self {
            id: FixedStr::empty(),
            name: FixedStr::empty(),
            controller_id: FixedStr::empty(),
            model: FixedStr::empty(),
            media_type: FixedStr::empty(),
            protocol: FixedStr::empty(),
            capacity_bytes: 0,
            health: HealthState::Unknown,
            state: FixedStr::empty(),
            raid_status: FixedStr::empty(),
            hotspare: FixedStr::empty(),
            failure_predicted: false,
            life_left_pct: None,
            rebuild_pct: None,
            slot: None,
        }
    }

    pub fn rebuilding(&self) -> bool {
        self.rebuild_pct.is_some() || self.raid_status.is("Rebuilding")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageSnap {
    pub ok: bool,
    pub err: [u8; 24],
    pub err_len: u8,
    pub controllers: [ControllerRow; CTRL_CAP],
    pub ctrl_n: u8,
    pub volumes: [VolumeRow; VOL_CAP],
    pub vol_n: u8,
    pub drives: [DriveRow; DRIVE_CAP],
    pub drive_n: u8,
}

impl StorageSnap {
    pub const fn empty() -> Self {
        Self {
            ok: false,
            err: [0; 24],
            err_len: 0,
            controllers: [ControllerRow::empty(); CTRL_CAP],
            ctrl_n: 0,
            volumes: [VolumeRow::empty(); VOL_CAP],
            vol_n: 0,
            drives: [DriveRow::empty(); DRIVE_CAP],
            drive_n: 0,
        }
    }

    /// Reset in place, one row at a time.
    pub fn clear(&mut self) {
        self.ok = false;
        self.err = [0; 24];
        self.err_len = 0;
        for row in self.controllers.iter_mut() {
            *row = ControllerRow::empty();
        }
        for row in self.volumes.iter_mut() {
            *row = VolumeRow::empty();
        }
        for row in self.drives.iter_mut() {
            *row = DriveRow::empty();
        }
        self.ctrl_n = 0;
        self.vol_n = 0;
        self.drive_n = 0;
    }

    pub fn fail(&mut self, msg: &[u8]) {
        self.clear();
        let n = msg.len().min(self.err.len());
        self.err[..n].copy_from_slice(&msg[..n]);
        self.err_len = n as u8;
    }

    pub fn err_bytes(&self) -> &[u8] {
        &self.err[..(self.err_len as usize).min(self.err.len())]
    }

    pub fn ctrl_rows(&self) -> &[ControllerRow] {
        &self.controllers[..(self.ctrl_n as usize).min(CTRL_CAP)]
    }

    pub fn vol_rows(&self) -> &[VolumeRow] {
        &self.volumes[..(self.vol_n as usize).min(VOL_CAP)]
    }

    pub fn drive_rows(&self) -> &[DriveRow] {
        &self.drives[..(self.drive_n as usize).min(DRIVE_CAP)]
    }

    pub fn pred_fail_count(&self) -> u8 {
        self.drive_rows().iter().filter(|d| d.failure_predicted).count() as u8
    }

    /// Virtual disks and drives with a rebuild in progress.
    pub fn rebuild_count(&self) -> u8 {
        let v = self.vol_rows().iter().filter(|v| v.rebuilding()).count();
        let d = self.drive_rows().iter().filter(|d| d.rebuilding()).count();
        (v + d) as u8
    }
}

/// Validated `@odata.id` paths. `rejected` counts links that failed
/// [`valid_redfish_path`] and will never be fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathList<const N: usize> {
    paths: [RedfishPath; N],
    n: u8,
    pub rejected: u8,
}

impl<const N: usize> PathList<N> {
    pub const fn empty() -> Self {
        Self {
            paths: [FixedStr::empty(); N],
            n: 0,
            rejected: 0,
        }
    }

    fn clear(&mut self) {
        self.n = 0;
        self.rejected = 0;
    }

    pub fn as_slice(&self) -> &[RedfishPath] {
        &self.paths[..(self.n as usize).min(N)]
    }

    pub fn len(&self) -> usize {
        self.as_slice().len()
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    pub fn get(&self, i: usize) -> Option<&RedfishPath> {
        self.as_slice().get(i)
    }

    fn contains(&self, p: &str) -> bool {
        self.as_slice().iter().any(|q| q.as_str() == p)
    }

    fn push(&mut self, p: &str) {
        let i = self.n as usize;
        if i < N && !self.contains(p) {
            self.paths[i].set(p);
            self.n += 1;
        }
    }
}

/// True when `path` is safe to place in a `GET <path> HTTP/1.1` line.
/// Only origin-form paths under `/redfish/v1/` pass. The allowlist leaves
/// out whitespace, control bytes, backslashes, quotes, and fragments.
pub fn valid_redfish_path(path: &str) -> bool {
    let b = path.as_bytes();
    if !path.starts_with(REDFISH_PREFIX) || b.len() <= REDFISH_PREFIX.len() || b.len() > PATH_N {
        return false;
    }
    if path.contains("..") || path.contains("//") {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => {}
            b'/' | b'.' | b'_' | b'-' | b':' | b'~' | b'?' | b'=' | b'$' | b'(' | b')' | b'*'
            | b',' => {}
            b'%' => {
                let (Some(hi), Some(lo)) = (hex_val(b.get(i + 1)), hex_val(b.get(i + 2))) else {
                    return false;
                };
                let c = (hi << 4) | lo;
                if c <= 0x20 || c >= 0x7f || matches!(c, b'/' | b'\\' | b'.' | b'%' | b'"') {
                    return false;
                }
                i += 2;
            }
            _ => return false,
        }
        i += 1;
    }
    true
}

fn hex_val(c: Option<&u8>) -> Option<u8> {
    (*c? as char).to_digit(16).map(|v| v as u8)
}

fn last_segment(path: &str) -> &str {
    let p = path.split('?').next().unwrap_or(path).trim_end_matches('/');
    p.rsplit('/').next().unwrap_or(p)
}

fn has_prefix(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// Lower is fetched first. iDRAC lists up to six or more controllers, and
/// the chipset `AHCI.Embedded.*` pair is usually empty. `CPU.*` carries
/// the direct-attached NVMe drives on iDRAC9.
fn ctrl_rank(id: &str) -> u8 {
    if has_prefix(id, "RAID.") {
        0
    } else if has_prefix(id, "PCIeSSD.")
        || has_prefix(id, "NonRAID.")
        || has_prefix(id, "CPU.")
        || (has_prefix(id, "AHCI.") && !has_prefix(id, "AHCI.Embedded."))
    {
        1
    } else if has_prefix(id, "AHCI.") {
        2
    } else {
        3
    }
}

// --- Structural JSON reader. The Tier 1 `json_str` finds the first key at
// any depth, and Dell nests `Name`, `Id`, and `RAIDType` under `Oem`. ---

fn ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    i
}

/// Index just past the string that opens at `i`.
fn str_end(b: &[u8], i: usize) -> Option<usize> {
    if b.get(i) != Some(&b'"') {
        return None;
    }
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            b'"' => return Some(j + 1),
            _ => j += 1,
        }
    }
    None
}

/// Index just past the value that starts at `i`. Iterative, so nesting
/// depth costs no stack.
fn val_end(b: &[u8], i: usize) -> Option<usize> {
    match *b.get(i)? {
        b'"' => str_end(b, i),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut j = i;
            while j < b.len() {
                match b[j] {
                    b'"' => {
                        j = str_end(b, j)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(j + 1);
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            None
        }
        b'}' | b']' | b',' | b':' => None,
        _ => {
            let mut j = i;
            while j < b.len() && !matches!(b[j], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
                j += 1;
            }
            Some(j)
        }
    }
}

/// The one complete JSON object in `body`.
fn root_obj(body: &str) -> Result<&str, &'static str> {
    let b = body.as_bytes();
    let start = ws(b, 0);
    if b.get(start) != Some(&b'{') {
        return Err("parse");
    }
    let end = val_end(b, start).ok_or("parse")?;
    if b[end - 1] != b'}' || ws(b, end) != b.len() {
        return Err("parse");
    }
    Ok(&body[start..end])
}

/// Raw value of a direct member of `obj`.
fn member<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let b = obj.as_bytes();
    if b.first() != Some(&b'{') {
        return None;
    }
    let mut i = ws(b, 1);
    loop {
        let kend = str_end(b, i)?;
        let k = &b[i + 1..kend - 1];
        i = ws(b, kend);
        if b.get(i) != Some(&b':') {
            return None;
        }
        i = ws(b, i + 1);
        let vend = val_end(b, i)?;
        if k == key.as_bytes() {
            return obj.get(i..vend);
        }
        i = ws(b, vend);
        if b.get(i) != Some(&b',') {
            return None;
        }
        i = ws(b, i + 1);
    }
}

fn child<'a>(obj: &'a str, key: &str) -> &'a str {
    match member(obj, key) {
        Some(v) if v.starts_with('{') => v,
        _ => "",
    }
}

fn array<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    member(obj, key).filter(|v| v.starts_with('['))
}

struct Items<'a> {
    s: &'a str,
    i: usize,
}

fn items(arr: &str) -> Items<'_> {
    Items { s: arr, i: 1 }
}

impl<'a> Iterator for Items<'a> {
    type Item = &'a str;
    fn next(&mut self) -> Option<&'a str> {
        let b = self.s.as_bytes();
        let i = ws(b, self.i);
        let end = val_end(b, i)?;
        let after = ws(b, end);
        self.i = if b.get(after) == Some(&b',') { after + 1 } else { b.len() };
        self.s.get(i..end)
    }
}

fn obj_items<'a>(obj: &'a str, key: &str) -> impl Iterator<Item = &'a str> {
    items(array(obj, key).unwrap_or("")).filter(|v| v.starts_with('{'))
}

fn raw_str(v: &str) -> Option<&str> {
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        Some(&v[1..v.len() - 1])
    } else {
        None
    }
}

/// Undecoded string member. `null` and the empty string read as absent.
fn text<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    raw_str(member(obj, key)?).filter(|s| !s.is_empty())
}

/// String member that carries information. Dell fills gaps with
/// `"None"`, `"Unknown"`, and `"NotApplicable"`.
fn known<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    text(obj, key).filter(|s| {
        !["None", "Unknown", "NotApplicable", "N/A", "NA", "No", "Null"]
            .iter()
            .any(|w| s.eq_ignore_ascii_case(w))
    })
}

/// Non-negative integer. A fraction (`99.0`) is dropped.
fn uint(obj: &str, key: &str) -> Option<u64> {
    let v = member(obj, key)?;
    let (int, frac) = match v.split_once('.') {
        Some((a, f)) => (a, Some(f)),
        None => (v, None),
    };
    if let Some(f) = frac {
        if f.is_empty() || !f.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    parse_u64(int)
}

fn flag(obj: &str, key: &str) -> bool {
    member(obj, key) == Some("true")
}

fn pct(obj: &str, key: &str) -> Option<u8> {
    uint(obj, key).filter(|v| *v <= 100).map(|v| v as u8)
}

fn hex4(b: &[u8]) -> Option<u32> {
    let mut v = 0u32;
    for i in 0..4 {
        v = (v << 4) | u32::from(hex_val(b.get(i))?);
    }
    Some(v)
}

/// Decode a JSON string body into `dst`. Control characters are dropped.
fn put_text<const N: usize>(dst: &mut FixedStr<N>, raw: Option<&str>) {
    dst.clear();
    let raw = raw.unwrap_or("").trim();
    let b = raw.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let (c, used) = if b[i] == b'\\' {
            match b.get(i + 1) {
                Some(b'u') => {
                    let hi = hex4(&b[i + 2..]);
                    match hi {
                        Some(h @ 0xD800..=0xDBFF) => {
                            let lo = if b.get(i + 6..i + 8) == Some(b"\\u") {
                                hex4(&b[i + 8..])
                            } else {
                                None
                            };
                            match lo {
                                Some(l @ 0xDC00..=0xDFFF) => (
                                    char::from_u32(0x10000 + ((h - 0xD800) << 10) + (l - 0xDC00)),
                                    12,
                                ),
                                _ => (Some('\u{fffd}'), 6),
                            }
                        }
                        Some(v) => (char::from_u32(v).or(Some('\u{fffd}')), 6),
                        None => (Some('?'), 2),
                    }
                }
                Some(b'"') => (Some('"'), 2),
                Some(b'\\') => (Some('\\'), 2),
                Some(b'/') => (Some('/'), 2),
                Some(b'n' | b'r' | b't' | b'b' | b'f') => (None, 2),
                _ => (Some('?'), 1),
            }
        } else {
            let c = raw.get(i..).and_then(|s| s.chars().next());
            match c {
                Some(c) => (Some(c), c.len_utf8()),
                None => break,
            }
        };
        i += used;
        if let Some(c) = c {
            if !c.is_control() && !dst.push(c) {
                break;
            }
        }
    }
}

/// Case-insensitive match that ignores spaces, dashes, and underscores.
/// iDRAC writes both `CheckConsistency` and `Check Consistency`.
fn same_word(a: &str, b: &str) -> bool {
    fn norm(s: &str) -> impl Iterator<Item = u8> + '_ {
        s.bytes()
            .filter(|c| !matches!(c, b' ' | b'-' | b'_'))
            .map(|c| c.to_ascii_lowercase())
    }
    norm(a).eq(norm(b))
}

fn any_word(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| same_word(s, w))
}

fn is_rebuild_op(s: &str) -> bool {
    any_word(s, &["Rebuild", "Rebuilding"])
}

fn is_tracked_op(s: &str) -> bool {
    is_rebuild_op(s)
        || any_word(
            s,
            &[
                "BackgroundInitialization",
                "BackgroundInit",
                "CheckConsistency",
                "ConsistencyCheck",
            ],
        )
}

fn health_word(s: Option<&str>) -> HealthState {
    match s {
        Some(s) if s.eq_ignore_ascii_case("OK") => HealthState::Ok,
        Some(s) if s.eq_ignore_ascii_case("Warning") => HealthState::Warning,
        Some(s) if s.eq_ignore_ascii_case("Critical") => HealthState::Critical,
        _ => HealthState::Unknown,
    }
}

fn status_health(obj: &str) -> HealthState {
    let st = child(obj, "Status");
    match health_word(text(st, "Health")) {
        HealthState::Unknown => health_word(text(st, "HealthRollup")),
        h => h,
    }
}

fn status_state(obj: &str) -> Option<&str> {
    text(child(obj, "Status"), "State")
}

fn dell(obj: &str) -> &str {
    child(child(obj, "Oem"), "Dell")
}

fn derived_status(health: HealthState, state: Option<&str>) -> &'static str {
    match health {
        HealthState::Critical => "Failed",
        HealthState::Warning => "Degraded",
        _ if state.is_some_and(|s| any_word(s, &["UnavailableOffline", "Disabled"])) => "Offline",
        HealthState::Ok => "Online",
        HealthState::Unknown => "Unknown",
    }
}

fn set_raid_status(dst: &mut RaidText, s: &str) {
    if is_rebuild_op(s) {
        dst.set("Rebuilding");
    } else if same_word(s, "HotSpare") {
        dst.set("HotSpare");
    } else {
        put_text(dst, Some(s));
    }
}

/// Active tracked operation. A rebuild wins over a background task.
/// Reads `Operations[]`, then the Dell `OperationName` pair, then the
/// newer Dell `OperationalStates` and `ProgressPercent`.
fn find_op<'a>(obj: &'a str, oem: &[&'a str], rebuild_only: bool) -> Option<(&'a str, Option<u8>)> {
    let mut best: Option<(&'a str, Option<u8>)> = None;
    let mut offer = |name: Option<&'a str>, done: Option<u8>| {
        let Some(name) = name else { return };
        let rebuild = is_rebuild_op(name);
        if !rebuild && (rebuild_only || !is_tracked_op(name)) {
            return;
        }
        match best {
            None => best = Some((name, done)),
            Some((cur, cur_done)) => {
                let cur_rebuild = is_rebuild_op(cur);
                if (rebuild && !cur_rebuild) || (rebuild == cur_rebuild && cur_done.is_none()) {
                    best = Some((name, done));
                }
            }
        }
    };
    for op in obj_items(obj, "Operations") {
        let name = text(op, "OperationName").or_else(|| text(op, "Operation"));
        offer(name, pct(op, "PercentageComplete"));
    }
    for o in oem {
        let done = pct(o, "OperationPercentComplete")
            .or_else(|| pct(o, "OperationPercentCompletePercent"))
            .or_else(|| pct(o, "ProgressPercent"));
        offer(text(o, "OperationName"), done);
        for st in items(array(o, "OperationalStates").unwrap_or("")) {
            offer(raw_str(st), pct(o, "ProgressPercent").or(done));
        }
    }
    best
}

fn link(obj: &str) -> Option<&str> {
    text(obj, "@odata.id")
}

fn resource_id(obj: &str) -> Option<&str> {
    text(obj, "Id").or_else(|| link(obj).map(last_segment).filter(|s| !s.is_empty()))
}

/// Controller paths, RAID controllers first, capped at [`CTRL_CAP`].
pub fn parse_storage_collection_json(body: &str) -> Result<PathList<CTRL_CAP>, &'static str> {
    let mut out = PathList::empty();
    fill_storage_collection(body, &mut out)?;
    Ok(out)
}

fn fill_storage_collection(body: &str, out: &mut PathList<CTRL_CAP>) -> Result<(), &'static str> {
    out.clear();
    let root = root_obj(body)?;
    array(root, "Members").ok_or("parse")?;
    for m in obj_items(root, "Members") {
        if !link(m).is_some_and(valid_redfish_path) {
            out.rejected = out.rejected.saturating_add(1);
        }
    }
    for rank in 0..4 {
        for p in obj_items(root, "Members").filter_map(link) {
            if valid_redfish_path(p) && ctrl_rank(last_segment(p)) == rank {
                out.push(p);
            }
        }
    }
    if out.is_empty() && out.rejected > 0 {
        return Err("path");
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControllerDoc {
    pub controller: ControllerRow,
    pub volumes_path: Option<RedfishPath>,
    pub drives: PathList<DRIVE_CAP>,
}

pub fn parse_storage_controller_json(body: &str) -> Result<ControllerDoc, &'static str> {
    let mut doc = ControllerDoc {
        controller: ControllerRow::empty(),
        volumes_path: None,
        drives: PathList::empty(),
    };
    doc.volumes_path = fill_controller(body, &mut doc.controller, &mut doc.drives)?;
    Ok(doc)
}

/// Appends drive links to `drives` until it is full.
fn fill_controller(
    body: &str,
    row: &mut ControllerRow,
    drives: &mut PathList<DRIVE_CAP>,
) -> Result<Option<RedfishPath>, &'static str> {
    let root = root_obj(body)?;
    let id = resource_id(root).ok_or("parse")?;
    let inner = obj_items(root, "StorageControllers").next().unwrap_or("");
    let oem = child(dell(root), "DellController");
    put_text(&mut row.id, Some(id));
    put_text(&mut row.name, text(root, "Name").or_else(|| text(inner, "Name")));
    put_text(
        &mut row.model,
        text(inner, "Model")
            .or_else(|| text(root, "Model"))
            .or_else(|| text(inner, "Name")),
    );
    put_text(
        &mut row.firmware,
        text(inner, "FirmwareVersion")
            .or_else(|| text(root, "FirmwareVersion"))
            .or_else(|| text(oem, "ControllerFirmwareVersion")),
    );
    row.health = match status_health(root) {
        HealthState::Unknown => status_health(inner),
        h => h,
    };
    put_text(&mut row.state, status_state(root).or_else(|| status_state(inner)));

    let volumes = match link(child(root, "Volumes")) {
        Some(p) if valid_redfish_path(p) => Some(RedfishPath::from_text(p)),
        _ => None,
    };
    for d in obj_items(root, "Drives") {
        match link(d) {
            Some(p) if valid_redfish_path(p) => drives.push(p),
            _ => drives.rejected = drives.rejected.saturating_add(1),
        }
    }
    Ok(volumes)
}

/// Expanded members land in `inline`. Plain links land in `paths`.
/// Together they hold at most [`VOL_CAP`] volumes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumesCollection {
    pub inline: [VolumeRow; VOL_CAP],
    pub inline_n: u8,
    pub paths: PathList<VOL_CAP>,
}

impl VolumesCollection {
    pub fn inline_rows(&self) -> &[VolumeRow] {
        &self.inline[..(self.inline_n as usize).min(VOL_CAP)]
    }
}

pub fn parse_volumes_collection_json(body: &str) -> Result<VolumesCollection, &'static str> {
    let mut out = VolumesCollection {
        inline: [VolumeRow::empty(); VOL_CAP],
        inline_n: 0,
        paths: PathList::empty(),
    };
    let n = fill_volumes(body, "", &mut out.inline, &mut out.paths)?;
    out.inline_n = n as u8;
    Ok(out)
}

fn fill_volumes(
    body: &str,
    ctrl_id: &str,
    rows: &mut [VolumeRow],
    paths: &mut PathList<VOL_CAP>,
) -> Result<usize, &'static str> {
    paths.clear();
    let root = root_obj(body)?;
    array(root, "Members").ok_or("parse")?;
    let mut n = 0usize;
    for m in obj_items(root, "Members") {
        let expanded = ["CapacityBytes", "Status", "RAIDType", "VolumeType"]
            .iter()
            .any(|k| member(m, k).is_some());
        let room = n + paths.len() < rows.len().min(VOL_CAP);
        if expanded {
            if room {
                rows[n] = volume_row(m, ctrl_id)?;
                n += 1;
            }
            continue;
        }
        match link(m) {
            Some(p) if valid_redfish_path(p) => {
                if room {
                    paths.push(p);
                }
            }
            _ => paths.rejected = paths.rejected.saturating_add(1),
        }
    }
    if n == 0 && paths.is_empty() && paths.rejected > 0 && !rows.is_empty() {
        return Err("path");
    }
    Ok(n)
}

pub fn parse_volume_json(body: &str, ctrl_id: &str) -> Result<VolumeRow, &'static str> {
    volume_row(root_obj(body)?, ctrl_id)
}

fn raid_type_of(obj: &str) -> Option<&str> {
    match text(obj, "RAIDType") {
        Some(t) if t.eq_ignore_ascii_case("None") => return Some("NonRAID"),
        Some(t) => return Some(t),
        None => {}
    }
    // iDRAC 3.x has only `VolumeType`. Dell reports RAID 5 and RAID 6
    // alike as `StripedWithParity`, so that name is kept as sent.
    Some(match text(obj, "VolumeType")? {
        "RawDevice" => "NonRAID",
        "NonRedundant" => "RAID0",
        "Mirrored" => "RAID1",
        "SpannedMirrors" => "RAID10",
        other => other,
    })
}

fn volume_row(obj: &str, ctrl_id: &str) -> Result<VolumeRow, &'static str> {
    let id = resource_id(obj).ok_or("parse")?;
    let d = dell(obj);
    // iDRAC9 serves this object as `DellVirtualDisk`.
    let oem = [child(d, "DellVolume"), child(d, "DellVirtualDisk")];
    let oem_text = |k: &str| oem.iter().find_map(|o| known(o, k));

    let mut row = VolumeRow::empty();
    put_text(&mut row.id, Some(id));
    put_text(&mut row.name, text(obj, "Name").or_else(|| text(obj, "Description")));
    row.controller_id.set(ctrl_id);
    put_text(&mut row.raid_type, raid_type_of(obj));
    row.capacity_bytes = uint(obj, "CapacityBytes").unwrap_or(0);
    row.health = status_health(obj);
    let state = status_state(obj);
    put_text(&mut row.state, state);
    row.remaining_redundancy = oem
        .iter()
        .find_map(|o| uint(o, "RemainingRedundancy"))
        .map(|v| v.min(255) as u8);

    let mut rebuilding = false;
    if let Some((name, done)) = find_op(obj, &oem, false) {
        put_text(&mut row.op_name, Some(name));
        row.rebuild_pct = done;
        rebuilding = is_rebuild_op(name);
    }
    // Dell's `RaidStatus` enum has no rebuild value. A rebuilding volume
    // reads `Degraded` there with a `Rebuild` operation beside it.
    let status = oem_text("RAIDStatus").or_else(|| oem_text("RaidStatus"));
    match status {
        Some(s) if rebuilding && !same_word(s, "Failed") => row.raid_status.set("Rebuilding"),
        Some(s) => set_raid_status(&mut row.raid_status, s),
        None if rebuilding && row.health != HealthState::Critical => {
            row.raid_status.set("Rebuilding")
        }
        None => row.raid_status.set(derived_status(row.health, state)),
    }
    Ok(row)
}

pub fn parse_drive_json(body: &str, ctrl_id: &str) -> Result<DriveRow, &'static str> {
    let obj = root_obj(body)?;
    let id = resource_id(obj).ok_or("parse")?;
    let d = dell(obj);
    let oem = [
        child(d, "DellPhysicalDisk"),
        child(d, "DellPCIeSSD"),
        child(d, "DellDrive"),
    ];
    let oem_text = |k: &str| oem.iter().find_map(|o| known(o, k));
    let oem_uint = |k: &str| oem.iter().find_map(|o| uint(o, k));

    let mut row = DriveRow::empty();
    put_text(&mut row.id, Some(id));
    put_text(&mut row.name, text(obj, "Name").or_else(|| text(obj, "Description")));
    row.controller_id.set(ctrl_id);
    put_text(&mut row.model, text(obj, "Model"));
    let media = match text(obj, "MediaType").or_else(|| oem_text("MediaType")) {
        Some("SolidStateDrive") => Some("SSD"),
        Some("HardDiskDrive") => Some("HDD"),
        other => other,
    };
    put_text(&mut row.media_type, media);
    let nvme = oem_text("DeviceProtocol").is_some_and(|p| has_prefix(p, "NVMe"));
    let proto = match text(obj, "Protocol") {
        Some(p) if nvme && p.eq_ignore_ascii_case("PCIe") => Some("NVMe"),
        other => other,
    };
    put_text(&mut row.protocol, proto);
    row.capacity_bytes = uint(obj, "CapacityBytes").unwrap_or(0);
    row.health = status_health(obj);
    let state = status_state(obj);
    put_text(&mut row.state, state);

    put_text(
        &mut row.hotspare,
        known(obj, "HotspareType")
            .or_else(|| oem_text("HotspareStatus"))
            .or_else(|| oem_text("HotSpareStatus")),
    );
    row.failure_predicted = flag(obj, "FailurePredicted")
        || oem_text("PredictiveFailureState").is_some_and(|s| same_word(s, "SmartAlertPresent"));
    // 255 is the Dell "not available" wear value.
    row.life_left_pct = pct(obj, "PredictedMediaLifeLeftPercent").or_else(|| {
        oem.iter()
            .find_map(|o| pct(o, "RemainingRatedWriteEndurancePercent"))
    });
    let indicator = text(obj, "StatusIndicator").unwrap_or("");
    let op = find_op(obj, &oem, true);
    row.rebuild_pct = op.and_then(|(_, done)| done);
    let rebuilding = op.is_some() || is_rebuild_op(indicator);

    let status = oem_text("RaidStatus").or_else(|| oem_text("RAIDStatus"));
    let spare = !row.hotspare.is_empty() || same_word(indicator, "Hotspare");
    let failed = match status {
        Some(s) => same_word(s, "Failed"),
        None => row.health == HealthState::Critical || same_word(indicator, "Fail"),
    };
    if rebuilding && !failed {
        row.raid_status.set("Rebuilding");
    } else if spare && status.map_or(!failed, |s| any_word(s, &["Ready", "Online"])) {
        row.raid_status.set("HotSpare");
    } else if let Some(s) = status {
        set_raid_status(&mut row.raid_status, s);
    } else if failed {
        row.raid_status.set("Failed");
    } else {
        row.raid_status.set(derived_status(row.health, state));
    }

    row.slot = oem_uint("Slot")
        .or_else(|| uint(child(child(obj, "PhysicalLocation"), "PartLocation"), "LocationOrdinalValue"))
        .or_else(|| bay_of(id))
        .and_then(|v| u16::try_from(v).ok());
    Ok(row)
}

/// `Disk.Bay.3:Enclosure...` names bay 3 on iDRAC releases without `Slot`.
fn bay_of(id: &str) -> Option<u64> {
    let rest = id.strip_prefix("Disk.Bay.")?;
    parse_u64(rest.split(':').next()?)
}

/// Step of one storage walk. [`WalkPhase::code`] is the `F3_PHASE` value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkPhase {
    Idle,
    Collection,
    Controller,
    Volumes,
    Volume,
    Drive,
}

impl WalkPhase {
    pub fn code(self) -> u8 {
        match self {
            WalkPhase::Idle => 0,
            WalkPhase::Collection => 3,
            WalkPhase::Controller => 4,
            WalkPhase::Volumes | WalkPhase::Volume => 5,
            WalkPhase::Drive => 6,
        }
    }

    fn label(self) -> &'static str {
        match self {
            WalkPhase::Idle | WalkPhase::Collection => "storage",
            WalkPhase::Controller => "ctrl",
            WalkPhase::Volumes => "volumes",
            WalkPhase::Volume => "volume",
            WalkPhase::Drive => "drive",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkStep {
    /// Fetch [`StorageWalk::path`] next.
    Next,
    /// [`StorageWalk::snap`] holds a complete result.
    Done,
    /// [`StorageWalk::snap`] holds `ok = false` and the reason.
    Failed,
}

/// Transport-free storage walk. The caller owns the socket and the
/// per-request timeout. A failed step ends the walk, except the optional
/// 404 and 501 replies that [`StorageWalk::on_response`] steps over.
pub struct StorageWalk {
    phase: WalkPhase,
    ctrls: PathList<CTRL_CAP>,
    /// Index into `ctrls` in the Controller phase, and into the densely
    /// packed `snap.controllers` and `vol_colls` after it.
    ctrl_i: usize,
    vol_colls: [RedfishPath; CTRL_CAP],
    vols: PathList<VOL_CAP>,
    vol_i: usize,
    drives: PathList<DRIVE_CAP>,
    drive_owner: [u8; DRIVE_CAP],
    drive_i: usize,
    snap: StorageSnap,
}

impl StorageWalk {
    pub const fn empty() -> Self {
        Self {
            phase: WalkPhase::Idle,
            ctrls: PathList::empty(),
            ctrl_i: 0,
            vol_colls: [FixedStr::empty(); CTRL_CAP],
            vols: PathList::empty(),
            vol_i: 0,
            drives: PathList::empty(),
            drive_owner: [0; DRIVE_CAP],
            drive_i: 0,
            snap: StorageSnap::empty(),
        }
    }

    pub fn start(&mut self) {
        self.ctrls.clear();
        self.vols.clear();
        self.drives.clear();
        self.vol_colls = [FixedStr::empty(); CTRL_CAP];
        self.ctrl_i = 0;
        self.vol_i = 0;
        self.drive_i = 0;
        self.snap.clear();
        self.phase = WalkPhase::Collection;
    }

    pub fn stop(&mut self) {
        self.phase = WalkPhase::Idle;
    }

    pub fn phase(&self) -> WalkPhase {
        self.phase
    }

    pub fn snap(&self) -> &StorageSnap {
        &self.snap
    }

    /// Path of the request in flight. Empty when idle.
    pub fn path(&self) -> &str {
        let p = match self.phase {
            WalkPhase::Idle => return "",
            WalkPhase::Collection => return STORAGE_PATH,
            WalkPhase::Controller => self.ctrls.get(self.ctrl_i),
            WalkPhase::Volumes => self.vol_colls.get(self.ctrl_i),
            WalkPhase::Volume => self.vols.get(self.vol_i),
            WalkPhase::Drive => self.drives.get(self.drive_i),
        };
        p.map_or("", |p| p.as_str())
    }

    /// End the walk. The reason reads like `ctrl http 404`.
    pub fn fail(&mut self, reason: &str, status: Option<u16>) -> WalkStep {
        let mut msg = FixedStr::<24>::empty();
        for c in self.phase.label().chars().chain(" ".chars()).chain(reason.chars()) {
            msg.push(c);
        }
        if let Some(code) = status {
            let code = code.min(999);
            msg.push(' ');
            for div in [100, 10, 1] {
                msg.push(char::from(b'0' + ((code / div) % 10) as u8));
            }
        }
        self.snap.fail(msg.as_bytes());
        self.phase = WalkPhase::Idle;
        WalkStep::Failed
    }

    /// Consume the response to [`Self::path`].
    ///
    /// iDRAC9 can answer 404 or 501 for the `Volumes` link of a chipset
    /// AHCI, `NonRAID.*`, or `PCIeSSD.*` controller. That reply counts as
    /// zero volumes. The same reply for a non-RAID controller skips it.
    pub fn on_response(&mut self, status: u16, body: &[u8]) -> WalkStep {
        if self.phase == WalkPhase::Idle {
            return WalkStep::Failed;
        }
        if status == 404 || status == 501 {
            match self.phase {
                WalkPhase::Volumes => {
                    self.vols.clear();
                    self.ctrl_i += 1;
                    return self.advance();
                }
                WalkPhase::Controller if ctrl_rank(last_segment(self.path())) != 0 => {
                    self.ctrl_i += 1;
                    return self.advance();
                }
                _ => {}
            }
        }
        if status != 200 {
            return self.fail("http", Some(status));
        }
        let Ok(text) = core::str::from_utf8(body) else {
            return self.fail("parse", None);
        };
        if let Err(e) = self.consume(text) {
            return self.fail(e, None);
        }
        self.advance()
    }

    fn consume(&mut self, body: &str) -> Result<(), &'static str> {
        match self.phase {
            WalkPhase::Idle => {}
            WalkPhase::Collection => {
                fill_storage_collection(body, &mut self.ctrls)?;
                self.ctrl_i = 0;
                self.phase = WalkPhase::Controller;
            }
            WalkPhase::Controller => {
                let i = self.snap.ctrl_n as usize;
                let before = self.drives.len();
                let vols = fill_controller(body, &mut self.snap.controllers[i], &mut self.drives)?;
                self.vol_colls[i] = vols.unwrap_or(FixedStr::empty());
                for owner in &mut self.drive_owner[before..self.drives.len()] {
                    *owner = i as u8;
                }
                self.snap.ctrl_n += 1;
                self.ctrl_i += 1;
            }
            WalkPhase::Volumes => {
                let id = self.snap.controllers[self.ctrl_i].id;
                let at = self.snap.vol_n as usize;
                let n = fill_volumes(body, id.as_str(), &mut self.snap.volumes[at..], &mut self.vols)?;
                self.snap.vol_n += n as u8;
                self.vol_i = 0;
                self.phase = WalkPhase::Volume;
            }
            WalkPhase::Volume => {
                let id = self.snap.controllers[self.ctrl_i].id;
                let at = self.snap.vol_n as usize;
                self.snap.volumes[at] = parse_volume_json(body, id.as_str())?;
                self.snap.vol_n += 1;
                self.vol_i += 1;
            }
            WalkPhase::Drive => {
                let owner = self.drive_owner[self.drive_i] as usize;
                let id = self.snap.controllers[owner].id;
                self.snap.drives[self.drive_i] = parse_drive_json(body, id.as_str())?;
                self.drive_i += 1;
                self.snap.drive_n = self.drive_i as u8;
            }
        }
        Ok(())
    }

    fn advance(&mut self) -> WalkStep {
        loop {
            match self.phase {
                WalkPhase::Controller => {
                    if self.ctrl_i < self.ctrls.len() {
                        return WalkStep::Next;
                    }
                    self.ctrl_i = 0;
                    self.phase = WalkPhase::Volumes;
                }
                WalkPhase::Volumes => {
                    if self.ctrl_i >= self.snap.ctrl_n as usize || self.snap.vol_n as usize >= VOL_CAP {
                        self.drive_i = 0;
                        self.phase = WalkPhase::Drive;
                    } else if self.vol_colls[self.ctrl_i].is_empty() {
                        self.ctrl_i += 1;
                    } else {
                        return WalkStep::Next;
                    }
                }
                WalkPhase::Volume => {
                    if self.vol_i < self.vols.len() {
                        return WalkStep::Next;
                    }
                    self.vols.clear();
                    self.ctrl_i += 1;
                    self.phase = WalkPhase::Volumes;
                }
                WalkPhase::Drive => {
                    if self.drive_i < self.drives.len() {
                        return WalkStep::Next;
                    }
                    self.drop_empty_controllers();
                    self.snap.ok = true;
                    self.phase = WalkPhase::Idle;
                    return WalkStep::Done;
                }
                WalkPhase::Idle | WalkPhase::Collection => return WalkStep::Next,
            }
        }
    }

    /// Hide non-RAID controllers that have neither volumes nor drives.
    fn drop_empty_controllers(&mut self) {
        let n = self.snap.ctrl_n as usize;
        let mut kept = 0usize;
        for i in 0..n {
            let id = self.snap.controllers[i].id;
            let used = ctrl_rank(id.as_str()) == 0
                || self.drive_owner[..self.drives.len()].contains(&(i as u8))
                || self.snap.vol_rows().iter().any(|v| v.controller_id == id);
            if used {
                self.snap.controllers[kept] = self.snap.controllers[i];
                kept += 1;
            }
        }
        for row in &mut self.snap.controllers[kept..n] {
            *row = ControllerRow::empty();
        }
        self.snap.ctrl_n = kept as u8;
    }
}

/// `boot: C16 storage ok ctrls=1 vds=2 drives=5 pred_fail=0 rebuild=0`
/// or `boot: C16 storage err=storage http 404`.
pub fn format_c16_line(s: &StorageSnap, out: &mut [u8]) -> usize {
    fn put(out: &mut [u8], n: &mut usize, b: &[u8]) {
        let k = b.len().min(out.len() - *n);
        out[*n..*n + k].copy_from_slice(&b[..k]);
        *n += k;
    }
    let mut n = 0usize;
    if !s.ok {
        put(out, &mut n, b"boot: C16 storage err=");
        put(out, &mut n, s.err_bytes());
        return n;
    }
    put(out, &mut n, b"boot: C16 storage ok");
    let fields: [(&[u8], u8); 5] = [
        (b" ctrls=", s.ctrl_n),
        (b" vds=", s.vol_n),
        (b" drives=", s.drive_n),
        (b" pred_fail=", s.pred_fail_count()),
        (b" rebuild=", s.rebuild_count()),
    ];
    for (label, v) in fields {
        put(out, &mut n, label);
        let digits = [b'0' + v / 100, b'0' + (v / 10) % 10, b'0' + v % 10];
        let skip = if v >= 100 { 0 } else if v >= 10 { 1 } else { 2 };
        put(out, &mut n, &digits[skip..]);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    const THERMAL: &str = r#"{
      "Temperatures": [
        {"Name": "CPU1 Temp", "ReadingCelsius": 41, "UpperThresholdCritical": 95,
         "Status": {"State": "Enabled", "Health": "OK"}},
        {"Name": "Exhaust", "ReadingCelsius": 38, "UpperThresholdCritical": 75,
         "Status": {"State": "Enabled", "Health": "Warning"}},
        {"Name": "Empty", "Status": {"State": "Absent", "Health": "OK"}}
      ],
      "Fans": [
        {"FanName": "System Fan 1A", "Reading": 4200,
         "Status": {"State": "Enabled", "Health": "OK"}},
        {"Name": "System Fan 2A", "Reading": 1800,
         "Status": {"State": "Enabled", "Health": "Critical"}},
        {"FanName": "Missing", "Status": {"State": "Absent"}}
      ]
    }"#;

    const POWER: &str = r#"{
      "PowerSupplies": [
        {"Name": "PS1 Status", "PowerOutputWatts": 140, "LineInputVoltage": 208,
         "Status": {"State": "Enabled", "Health": "OK"}},
        {"Name": "PS2 Status", "LastPowerOutputWatts": 0,
         "Status": {"State": "Absent", "Health": "Critical"}}
      ],
      "PowerControl": [
        {"Name": "System Power Control", "PowerConsumedWatts": 186}
      ]
    }"#;

    #[test]
    fn thermal_and_power_match_idrac9_shapes() {
        let t = parse_thermal_json(THERMAL).unwrap();
        assert_eq!(t.temp_n, 2);
        assert_eq!(&t.temps[0].name[..t.temps[0].name_len as usize], b"CPU1 Temp");
        assert_eq!(t.temps[0].reading_celsius, 41);
        assert_eq!(t.temps[0].upper_critical, 95);
        assert_eq!(t.temps[0].health, HealthState::Ok);
        assert_eq!(t.temps[1].health, HealthState::Warning);
        assert_eq!(t.fan_n, 2);
        assert_eq!(&t.fans[0].name[..t.fans[0].name_len as usize], b"System Fan 1A");
        assert_eq!(t.fans[0].reading_rpm, 4200);
        assert_eq!(t.fans[1].reading_rpm, 1800);
        assert_eq!(t.fans[1].health, HealthState::Critical);

        let p = parse_power_json(POWER).unwrap();
        assert_eq!(p.psu_n, 2);
        assert!(p.psus[0].present);
        assert_eq!(p.psus[0].watts, 140);
        assert_eq!(p.psus[0].input_volts, 208);
        assert_eq!(p.psus[0].health, HealthState::Ok);
        assert!(!p.psus[1].present);
        assert_eq!(p.total_watts, 186);
    }

    #[test]
    fn chunked_http_and_basic_token_and_sector() {
        let _g = crate::idrac::hw_events::lock_hw_for_test();
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
        let mut body = [0u8; 64];
        let (st, n) = http_complete(raw, &mut body).unwrap();
        assert_eq!(st, 200);
        assert_eq!(&body[..n], b"hello");
        let cl = b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\ntrueEXTRA";
        let (st, n) = http_complete(cl, &mut body).unwrap();
        assert_eq!(st, 200);
        assert_eq!(&body[..n], b"true");

        let mut tok = [0u8; 64];
        let n = basic_token(b"Aladdin", b"open sesame", &mut tok).unwrap();
        assert_eq!(&tok[..n], b"QWxhZGRpbjpvcGVuIHNlc2FtZQ==");

        let mut cfg = IdracConfig::empty();
        cfg.configured = true;
        cfg.host = [10, 1, 2, 3];
        cfg.port = 443;
        cfg.user[..4].copy_from_slice(b"root");
        cfg.user_len = 4;
        cfg.pass[..6].copy_from_slice(b"calvin");
        cfg.pass_len = 6;
        let mut sector = [0u8; 512];
        assert!(encode_config(&cfg, &mut sector));
        let back = decode_config(&sector).unwrap();
        assert_eq!(back.host, [10, 1, 2, 3]);
        assert_eq!(&back.user[..4], b"root");
        assert_eq!(&back.pass[..6], b"calvin");
        assert!(!back.persist);
        let mut v1 = sector;
        v1[8] = VERSION;
        v1[163] = 0;
        let sum = crc32(&v1[..CHECK_OFF]);
        v1[CHECK_OFF..CHECK_OFF + 4].copy_from_slice(&sum.to_le_bytes());
        let old = decode_config(&v1).unwrap();
        assert!(old.persist);
        assert_eq!(&old.pass[..6], b"calvin");
        restore(&v1);
        assert!(legacy_v1_loaded());
        clear_config();
        assert!(!legacy_v1_loaded());
        sector[20] ^= 1;
        assert!(decode_config(&sector).is_none());
    }

    #[test]
    fn chunk_extensions_and_eof_without_content_length() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5;ext=1\r\nhello\r\n0;done\r\n\r\n";
        let mut body = [0u8; 64];
        let (st, n) = http_complete(raw, &mut body).unwrap();
        assert_eq!(st, 200);
        assert_eq!(&body[..n], b"hello");

        let close = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"ok\":true}";
        assert!(http_complete(close, &mut body).is_none());
        let (st, n) = http_complete_eof(close, true, &mut body).unwrap();
        assert_eq!(st, 200);
        assert_eq!(&body[..n], b"{\"ok\":true}");
    }

    #[test]
    fn large_thermal_json_keeps_braces_inside_names() {
        let mut s = String::from(
            r#"{"Temperatures":[{"Name":"CPU]1 {x}","ReadingCelsius":40,"UpperThresholdCritical":90,"Status":{"State":"Enabled","Health":"OK"}}],"Fans":["#,
        );
        for i in 0..16 {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&format!(
                r#"{{"FanName":"Fan{{{i}}}","Reading":{rpm},"Status":{{"State":"Enabled","Health":"OK"}}}}"#,
                rpm = 1000 + i
            ));
        }
        s.push_str(r#"],"pad":""#);
        s.push_str(&" ".repeat(20 * 1024));
        s.push_str(r#""}"#);
        assert!(s.len() >= 20 * 1024);
        let t = parse_thermal_json(&s).unwrap();
        assert_eq!(t.temp_n, 1);
        assert_eq!(&t.temps[0].name[..t.temps[0].name_len as usize], b"CPU]1 {x}");
        assert_eq!(t.fan_n, 16);
        assert_eq!(&t.fans[15].name[..t.fans[15].name_len as usize], b"Fan{15}");
        assert_eq!(t.fans[15].reading_rpm, 1015);
    }

    #[test]
    fn ram_only_save_stages_an_empty_sector() {
        let _g = crate::idrac::hw_events::lock_hw_for_test();
        let mut cfg = IdracConfig::empty();
        cfg.configured = true;
        cfg.pass[..6].copy_from_slice(b"calvin");
        cfg.pass_len = 6;
        store_config(cfg, false);
        let (gen, sector) = copy_dirty().unwrap();
        let staged = decode_config(&sector).unwrap();
        assert!(!staged.configured);
        assert!(staged.pass.iter().all(|b| *b == 0));
        assert!(config().configured);
        ack_dirty(gen);
        clear_config();
        let (gen, _) = copy_dirty().unwrap();
        ack_dirty(gen);
    }
}
