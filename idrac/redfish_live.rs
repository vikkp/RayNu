//! Durable iDRAC settings and Redfish Tier 1 JSON (ADR-021 F3, ADR-005).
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
    with_lock(|c, _, f| {
        *c = cfg;
        f.wipe = !persist;
        f.dirty_gen = f.dirty_gen.wrapping_add(1);
        f.dirty = true;
        f.legacy_v1 = false;
    });
    POLL_REQ.store(true, Ordering::Release);
}

pub fn clear_config() {
    with_lock(|c, _, f| {
        *c = IdracConfig::empty();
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
