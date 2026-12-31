//! Hardware audit events and the Overview JSON (ADR-021 F5).
//!
//! Pillar: [A] [D]
//! Proven Core: **outside**. `verify_chain`, `hash_record`, and `append` stay
//! as they are. These events are three more discriminants.
//!
//! C16 storage events (`vd`, `drive`) live in the page ring only. The audit
//! chain has no storage discriminant and `audit/` is inside the Proven Core.

use crate::audit::integrity::{record_event, AuditEvent};
use crate::idrac::hw_topo::{self, HwTopology};
use crate::idrac::redfish_live::{
    self, DriveRow, FixedStr, IdracConfig, RedfishSnapshot, StorageSnap, VolumeRow, DRIVE_CAP,
    VOL_CAP,
};
use crate::idrac::HealthState;
use core::sync::atomic::{AtomicBool, Ordering};

const NOTES: usize = 16;
const SEEN: usize = VOL_CAP + DRIVE_CAP;

const KIND_VD: u8 = 4;
const KIND_DRIVE: u8 = 5;

/// Reason bits in `c` of a `vd` or `drive` event.
pub const EV_HEALTH: u16 = 1;
pub const EV_DEGRADED: u16 = 2;
pub const EV_FAILED: u16 = 4;
pub const EV_REBUILD: u16 = 8;
pub const EV_PRED_FAIL: u16 = 16;
pub const EV_LOW_LIFE: u16 = 32;
pub const LOW_LIFE_PCT: u8 = 10;

const REASONS: [(u16, &[u8]); 6] = [
    (EV_FAILED, b"failed"),
    (EV_DEGRADED, b"degraded"),
    (EV_REBUILD, b"rebuilding"),
    (EV_PRED_FAIL, b"predicted failure"),
    (EV_LOW_LIFE, b"low life"),
    (EV_HEALTH, b"health"),
];

type NoteId = FixedStr<40>;

#[derive(Clone, Copy)]
struct Note {
    kind: u8,
    a: u16,
    b: u16,
    c: u16,
    id: NoteId,
}

impl Note {
    const fn empty() -> Self {
        Self {
            kind: 0,
            a: 0,
            b: 0,
            c: 0,
            id: FixedStr::empty(),
        }
    }
}

/// Last fault seen on one virtual disk or drive.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Seen {
    key: u32,
    word: u32,
}

const UNSEEN: Seen = Seen { key: 0, word: 0 };

struct Ring {
    notes: [Note; NOTES],
    n: usize,
    dimm_once: bool,
    seen_poll: bool,
    last_thermal: u8,
    last_psu_health: u8,
    last_ok: u8,
    seen: [Seen; SEEN],
    seen_n: usize,
}

impl Ring {
    const fn empty() -> Self {
        Self {
            notes: [Note::empty(); NOTES],
            n: 0,
            dimm_once: false,
            seen_poll: false,
            last_thermal: 0,
            last_psu_health: 0,
            last_ok: 0,
            seen: [UNSEEN; SEEN],
            seen_n: 0,
        }
    }
}

struct Cell(core::cell::UnsafeCell<Ring>);
// SAFETY: `LOCK` covers the ring. The boot path and the page take turns.
// KANI-TARGET: F5 hardware notes (outside Proven Core).
unsafe impl Sync for Cell {}

static RING: Cell = Cell(core::cell::UnsafeCell::new(Ring::empty()));
static LOCK: AtomicBool = AtomicBool::new(false);

fn with_ring<R>(f: impl FnOnce(&mut Ring) -> R) -> R {
    while LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: lock held.
    let out = unsafe { f(&mut *RING.0.get()) };
    LOCK.store(false, Ordering::Release);
    out
}

fn push(kind: u8, a: u16, b: u16, c: u16) {
    with_ring(|r| {
        push_in(
            r,
            Note {
                kind,
                a,
                b,
                c,
                id: FixedStr::empty(),
            },
        )
    });
}

fn push_in(r: &mut Ring, note: Note) {
    if r.n < NOTES {
        r.notes[r.n] = note;
        r.n += 1;
    } else {
        r.notes.copy_within(1.., 0);
        r.notes[NOTES - 1] = note;
    }
}

/// One DIMM event after the SMBIOS walk. A second call does not append.
pub fn note_boot_topology() {
    let already = with_ring(|r| r.dimm_once);
    if already {
        return;
    }
    let (pop, slots, gib) = hw_topo::with_topo(|t| {
        (
            t.populated_slots.min(255) as u8,
            t.total_slots.min(255) as u8,
            (t.total_ram_mib / 1024).min(u64::from(u16::MAX)) as u16,
        )
    });
    if slots == 0 && pop == 0 {
        return;
    }
    record_event(AuditEvent::HardwareDimm {
        populated: pop,
        total_slots: slots,
        total_gib: gib,
    });
    push(1, u16::from(pop), u16::from(slots), gib);
    with_ring(|r| r.dimm_once = true);
}

/// First poll records both. Later, a thermal change does not emit a PSU
/// event, and a PSU change does not emit a thermal event.
pub fn note_redfish_snapshot(
    max_c: u16,
    thermal_health: u8,
    psu_health: u8,
    psu_ok: u8,
    psu_total: u8,
) {
    let (emit_t, emit_p) = with_ring(|r| {
        if !r.seen_poll {
            r.seen_poll = true;
            r.last_thermal = thermal_health;
            r.last_psu_health = psu_health;
            r.last_ok = psu_ok;
            (true, true)
        } else {
            let t = r.last_thermal != thermal_health;
            let p = r.last_psu_health != psu_health || r.last_ok != psu_ok;
            if t {
                r.last_thermal = thermal_health;
            }
            if p {
                r.last_psu_health = psu_health;
                r.last_ok = psu_ok;
            }
            (t, p)
        }
    });
    if emit_t {
        record_event(AuditEvent::HardwareThermal {
            max_celsius: max_c,
            health: thermal_health,
        });
        push(2, max_c, u16::from(thermal_health), 0);
    }
    if emit_p {
        record_event(AuditEvent::HardwarePsu {
            ok_count: psu_ok,
            total: psu_total,
            health: psu_health,
        });
        push(3, u16::from(psu_ok), u16::from(psu_total), u16::from(psu_health));
    }
}

/// Same scale as the Tier 1 events. `Unknown` is what iDRAC sends for
/// `Health: null`, so it raises nothing.
fn health_rank(h: HealthState) -> u16 {
    match h {
        HealthState::Critical => 2,
        HealthState::Warning => 1,
        HealthState::Ok | HealthState::Unknown => 0,
    }
}

fn status_bits(status: &FixedStr<16>) -> u16 {
    if status.is("Degraded") {
        EV_DEGRADED
    } else if ["Failed", "Offline", "Blocked", "Missing", "Unusable"]
        .iter()
        .any(|w| status.is(w))
    {
        EV_FAILED
    } else {
        0
    }
}

fn volume_bits(v: &VolumeRow) -> u16 {
    let mut bits = status_bits(&v.raid_status);
    if health_rank(v.health) > 0 {
        bits |= EV_HEALTH;
    }
    if v.rebuilding() {
        bits |= EV_REBUILD;
    }
    bits
}

fn drive_bits(d: &DriveRow) -> u16 {
    let mut bits = status_bits(&d.raid_status);
    if health_rank(d.health) > 0 {
        bits |= EV_HEALTH;
    }
    if d.rebuilding() {
        bits |= EV_REBUILD;
    }
    if d.failure_predicted {
        bits |= EV_PRED_FAIL;
    }
    if d.media_type.is("SSD") && d.life_left_pct.is_some_and(|p| p <= LOW_LIFE_PCT) {
        bits |= EV_LOW_LIFE;
    }
    bits
}

fn seen_key(kind: u8, ctrl: &[u8], id: &[u8]) -> u32 {
    let mut h = 0x811c_9dc5u32;
    for &b in [kind].iter().chain(ctrl).chain(&[0u8]).chain(id) {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    h
}

/// Publish a finished storage walk and note what changed.
pub fn publish_storage(snap: &StorageSnap) {
    redfish_live::publish_storage(snap);
    note_storage_snapshot(snap);
}

/// One event when a virtual disk or drive enters a fault or its fault
/// changes. Rebuild progress alone is not a change. A failed poll keeps
/// the memory, so recovery of the poll does not repeat old events.
///
/// `a` is the drive slot, or the row index. `b` is the health rank.
/// `c` holds the `EV_*` bits.
pub fn note_storage_snapshot(snap: &StorageSnap) {
    if !snap.ok {
        return;
    }
    with_ring(|r| {
        let mut next = [UNSEEN; SEEN];
        let mut n = 0usize;
        let mut visit = |r: &mut Ring, kind: u8, key: u32, a: u16, h: HealthState, bits: u16, id: &str| {
            if bits == 0 || n >= SEEN {
                return;
            }
            let b = health_rank(h);
            let now = Seen {
                key,
                word: (u32::from(b) << 16) | u32::from(bits),
            };
            next[n] = now;
            n += 1;
            if !r.seen[..r.seen_n].contains(&now) {
                push_in(
                    r,
                    Note {
                        kind,
                        a,
                        b,
                        c: bits,
                        id: FixedStr::from_text(id),
                    },
                );
            }
        };
        for (i, v) in snap.vol_rows().iter().enumerate() {
            let key = seen_key(KIND_VD, v.controller_id.as_bytes(), v.id.as_bytes());
            let label = if v.name.is_empty() { v.id.as_str() } else { v.name.as_str() };
            visit(r, KIND_VD, key, i as u16, v.health, volume_bits(v), label);
        }
        for (i, d) in snap.drive_rows().iter().enumerate() {
            let key = seen_key(KIND_DRIVE, d.controller_id.as_bytes(), d.id.as_bytes());
            let label = if d.name.is_empty() { d.id.as_str() } else { d.name.as_str() };
            let a = d.slot.unwrap_or(i as u16);
            visit(r, KIND_DRIVE, key, a, d.health, drive_bits(d), label);
        }
        r.seen = next;
        r.seen_n = n;
    });
}

#[cfg(test)]
fn reset_notes_for_test() {
    with_ring(|r| *r = Ring::empty());
}

/// Host tests share the snapshot, event ring, topology, and iDRAC config.
#[cfg(test)]
pub(crate) fn lock_hw_for_test() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn hardware_json(out: &mut [u8]) -> usize {
    let mut n = 0usize;
    put(out, &mut n, b"{\"topo\":");
    hw_topo::with_topo(|t| write_topo(out, &mut n, t));
    put(out, &mut n, b",\"redfish\":");
    let configured = redfish_live::is_configured();
    redfish_live::with_snapshot(|s| write_redfish(out, &mut n, s, configured));
    put(out, &mut n, b",\"events\":[");
    with_ring(|r| {
        for i in 0..r.n {
            if i > 0 {
                put(out, &mut n, b",");
            }
            write_note(out, &mut n, &r.notes[i]);
        }
    });
    // `put` drops a piece that does not fit, and no piece is 64 bytes.
    // Less room than that may hide a dropped piece, so report 0.
    if !put(out, &mut n, b"]}") || out.len() - n < 64 {
        return 0;
    }
    n
}

pub fn idrac_json(out: &mut [u8]) -> usize {
    let cfg = redfish_live::config();
    let (have_cert, cert, err, err_len) =
        redfish_live::with_snapshot(|s| (s.have_cert, s.cert, s.err, s.err_len));
    let mut n = 0usize;
    put(out, &mut n, b"{\"configured\":");
    put(out, &mut n, if cfg.configured { b"true" } else { b"false" });
    put(out, &mut n, b",\"host\":\"");
    let mut ip = [0u8; 32];
    let ipn = fmt_ip(&cfg.host, cfg.port, &mut ip);
    put(out, &mut n, &ip[..ipn]);
    put(out, &mut n, b"\",\"port\":");
    put_u64(out, &mut n, u64::from(cfg.port));
    put(out, &mut n, b",\"persisted\":");
    put(out, &mut n, if cfg.persist { b"true" } else { b"false" });
    put(out, &mut n, b",\"pinned\":");
    put(out, &mut n, if cfg.cert_pin != [0; 32] { b"true" } else { b"false" });
    put(out, &mut n, b",\"legacy_v1\":");
    put(
        out,
        &mut n,
        if redfish_live::legacy_v1_loaded() {
            b"true"
        } else {
            b"false"
        },
    );
    put(out, &mut n, b",\"user\":\"");
    put_json_str(out, &mut n, &cfg.user[..cfg.user_len as usize]);
    put(out, &mut n, b"\",\"cert_sha256\":\"");
    if have_cert {
        put_hex(out, &mut n, &cert);
    }
    put(out, &mut n, b"\",\"err\":\"");
    put_json_str(out, &mut n, &err[..err_len as usize]);
    put(out, &mut n, b"\"}");
    n
}

pub fn save_idrac_body(body: &str) -> Result<(), &'static str> {
    let mut lines = body.lines();
    let host = lines.next().unwrap_or("").trim();
    let port_s = lines.next().unwrap_or("").trim();
    let user = lines.next().unwrap_or("").trim();
    let pass = lines.next().unwrap_or("").trim();
    let persist = lines.next().unwrap_or("").trim() == "1";
    let pin = parse_pin(lines.next().unwrap_or("")).map_err(|_| "bad pin")?;
    let host = parse_ipv4(host).ok_or("bad host")?;
    let port: u16 = port_s.parse().map_err(|_| "bad port")?;
    if port == 0 || user.is_empty() || pass.is_empty() || user.len() > 48 || pass.len() > 64 {
        return Err("bad");
    }
    let mut cfg = IdracConfig::empty();
    cfg.configured = true;
    cfg.host = host;
    cfg.port = port;
    cfg.user[..user.len()].copy_from_slice(user.as_bytes());
    cfg.user_len = user.len() as u8;
    cfg.pass[..pass.len()].copy_from_slice(pass.as_bytes());
    cfg.pass_len = pass.len() as u8;
    cfg.cert_pin = pin;
    let prev = redfish_live::config();
    redfish_live::store_config(cfg, persist);
    if prev.host != host || prev.port != port {
        // Another BMC reuses the same Dell ids. Its faults are new.
        with_ring(|r| r.seen_n = 0);
    }
    Ok(())
}

pub fn clear_idrac() {
    redfish_live::clear_config();
    with_ring(|r| r.seen_n = 0);
}

pub fn poll_now() -> bool {
    if !redfish_live::config().configured {
        return false;
    }
    redfish_live::request_poll();
    true
}

fn parse_pin(s: &str) -> Result<[u8; 32], ()> {
    let s = s.trim();
    if s.is_empty() {
        return Ok([0; 32]);
    }
    if s.len() != 64 {
        return Err(());
    }
    let b = s.as_bytes();
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = hex_nibble(b[i * 2])?;
        let lo = hex_nibble(b[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(c: u8) -> Result<u8, ()> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        b'A'..=b'F' => Ok(c - b'A' + 10),
        _ => Err(()),
    }
}

fn parse_ipv4(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut n = 0usize;
    let mut cur = 0u16;
    let mut digits = 0u8;
    for c in s.bytes() {
        if c == b'.' {
            if digits == 0 || n == 3 {
                return None;
            }
            out[n] = cur as u8;
            n += 1;
            cur = 0;
            digits = 0;
        } else if c.is_ascii_digit() {
            digits = digits.saturating_add(1);
            cur = cur.saturating_mul(10).saturating_add(u16::from(c - b'0'));
            if cur > 255 || digits > 3 {
                return None;
            }
        } else {
            return None;
        }
    }
    if digits == 0 || n != 3 {
        return None;
    }
    out[3] = cur as u8;
    Some(out)
}

fn write_topo(out: &mut [u8], n: &mut usize, t: &HwTopology) {
    put(out, n, b"{\"product\":\"");
    put_json_str(out, n, &t.system_product[..t.system_product_len as usize]);
    put(out, n, b"\",\"populated\":");
    put_u64(out, n, u64::from(t.populated_slots));
    put(out, n, b",\"slots\":");
    put_u64(out, n, u64::from(t.total_slots));
    put(out, n, b",\"ram_mib\":");
    put_u64(out, n, t.total_ram_mib);
    put(out, n, b",\"numa\":");
    put_u64(out, n, t.numa_count as u64);
    put(out, n, b",\"dimms\":[");
    for i in 0..t.dimm_count {
        if i > 0 {
            put(out, n, b",");
        }
        let d = &t.dimms[i];
        put(out, n, b"{\"loc\":\"");
        put_json_str(out, n, &d.locator[..d.locator_len as usize]);
        put(out, n, b"\",\"mib\":");
        put_u64(out, n, u64::from(d.size_mib));
        put(out, n, b",\"mts\":");
        put_u64(out, n, u64::from(d.speed_mts));
        put(out, n, b",\"sock\":");
        put_u64(out, n, u64::from(d.socket));
        put(out, n, b"}");
    }
    put(out, n, b"],\"nodes\":[");
    for i in 0..t.numa_count.min(hw_topo::HW_NUMA_CAP) {
        if i > 0 {
            put(out, n, b",");
        }
        let node = &t.numa[i];
        put(out, n, b"{\"id\":");
        put_u64(out, n, u64::from(node.domain_id));
        put(out, n, b",\"cpu\":");
        put_u64(out, n, u64::from(node.cpu_count));
        put(out, n, b",\"ram_mib\":");
        put_u64(out, n, node.ram_mib);
        put(out, n, b",\"slit\":[");
        let cols = t.slit_n as usize;
        for c in 0..cols.min(hw_topo::HW_NUMA_CAP) {
            if c > 0 {
                put(out, n, b",");
            }
            put_u64(out, n, u64::from(t.slit[i][c]));
        }
        put(out, n, b"]}");
    }
    put(out, n, b"]}");
}

fn write_redfish(out: &mut [u8], n: &mut usize, s: &RedfishSnapshot, configured: bool) {
    put(out, n, b"{\"ok\":");
    put(out, n, if s.ok { b"true" } else { b"false" });
    put(out, n, b",\"err\":\"");
    put_json_str(out, n, &s.err[..s.err_len as usize]);
    put(out, n, b"\",\"unix\":");
    put_u64(out, n, s.last_poll_unix);
    put(out, n, b",\"watts\":");
    put_u64(out, n, u64::from(s.power.total_watts));
    put(out, n, b",\"temps\":[");
    for i in 0..s.thermal.temp_n as usize {
        if i > 0 {
            put(out, n, b",");
        }
        let t = &s.thermal.temps[i];
        put(out, n, b"{\"name\":\"");
        put_json_str(out, n, &t.name[..t.name_len as usize]);
        put(out, n, b"\",\"c\":");
        put_i16(out, n, t.reading_celsius);
        put(out, n, b",\"crit\":");
        put_i16(out, n, t.upper_critical);
        put(out, n, b",\"health\":\"");
        put(out, n, health_name(t.health));
        put(out, n, b"\"}");
    }
    put(out, n, b"],\"fans\":[");
    for i in 0..s.thermal.fan_n as usize {
        if i > 0 {
            put(out, n, b",");
        }
        let f = &s.thermal.fans[i];
        put(out, n, b"{\"name\":\"");
        put_json_str(out, n, &f.name[..f.name_len as usize]);
        put(out, n, b"\",\"rpm\":");
        put_u64(out, n, u64::from(f.reading_rpm));
        put(out, n, b",\"health\":\"");
        put(out, n, health_name(f.health));
        put(out, n, b"\"}");
    }
    put(out, n, b"],\"psus\":[");
    for i in 0..s.power.psu_n as usize {
        if i > 0 {
            put(out, n, b",");
        }
        let p = &s.power.psus[i];
        put(out, n, b"{\"name\":\"");
        put_json_str(out, n, &p.name[..p.name_len as usize]);
        put(out, n, b"\",\"w\":");
        put_u64(out, n, u64::from(p.watts));
        put(out, n, b",\"v\":");
        put_u64(out, n, u64::from(p.input_volts));
        put(out, n, b",\"present\":");
        put(out, n, if p.present { b"true" } else { b"false" });
        put(out, n, b",\"health\":\"");
        put(out, n, health_name(p.health));
        put(out, n, b"\"}");
    }
    put(out, n, b"],\"configured\":");
    put_bool(out, n, configured);
    put(out, n, b",\"storage\":");
    write_storage(out, n, &s.storage);
    put(out, n, b"}");
}

fn write_storage(out: &mut [u8], n: &mut usize, s: &StorageSnap) {
    put(out, n, b"{\"ok\":");
    put_bool(out, n, s.ok);
    put_str_field(out, n, b",\"err\":", s.err_bytes());
    put(out, n, b",\"controllers\":[");
    for (i, c) in s.ctrl_rows().iter().enumerate() {
        put(out, n, if i > 0 { b"," } else { b"" });
        put_str_field(out, n, b"{\"id\":", c.id.as_bytes());
        put_str_field(out, n, b",\"name\":", c.name.as_bytes());
        put_str_field(out, n, b",\"model\":", c.model.as_bytes());
        put_str_field(out, n, b",\"firmware\":", c.firmware.as_bytes());
        put_str_field(out, n, b",\"health\":", health_name(c.health));
        put_str_field(out, n, b",\"state\":", c.state.as_bytes());
        put(out, n, b"}");
    }
    put(out, n, b"],\"volumes\":[");
    for (i, v) in s.vol_rows().iter().enumerate() {
        put(out, n, if i > 0 { b"," } else { b"" });
        put_str_field(out, n, b"{\"id\":", v.id.as_bytes());
        put_str_field(out, n, b",\"name\":", v.name.as_bytes());
        put_str_field(out, n, b",\"controller_id\":", v.controller_id.as_bytes());
        put_str_field(out, n, b",\"raid_type\":", v.raid_type.as_bytes());
        put(out, n, b",\"capacity_bytes\":");
        put_u64(out, n, v.capacity_bytes);
        put_str_field(out, n, b",\"health\":", health_name(v.health));
        put_str_field(out, n, b",\"state\":", v.state.as_bytes());
        put_str_field(out, n, b",\"raid_status\":", v.raid_status.as_bytes());
        put_opt_field(out, n, b",\"rebuild_pct\":", v.rebuild_pct.map(u64::from));
        put_str_field(out, n, b",\"op_name\":", v.op_name.as_bytes());
        put_opt_field(
            out,
            n,
            b",\"remaining_redundancy\":",
            v.remaining_redundancy.map(u64::from),
        );
        put(out, n, b"}");
    }
    put(out, n, b"],\"drives\":[");
    for (i, d) in s.drive_rows().iter().enumerate() {
        put(out, n, if i > 0 { b"," } else { b"" });
        put_str_field(out, n, b"{\"id\":", d.id.as_bytes());
        put_str_field(out, n, b",\"name\":", d.name.as_bytes());
        put_str_field(out, n, b",\"controller_id\":", d.controller_id.as_bytes());
        put_str_field(out, n, b",\"model\":", d.model.as_bytes());
        put_str_field(out, n, b",\"media_type\":", d.media_type.as_bytes());
        put_str_field(out, n, b",\"protocol\":", d.protocol.as_bytes());
        put(out, n, b",\"capacity_bytes\":");
        put_u64(out, n, d.capacity_bytes);
        put_str_field(out, n, b",\"health\":", health_name(d.health));
        put_str_field(out, n, b",\"state\":", d.state.as_bytes());
        put_str_field(out, n, b",\"raid_status\":", d.raid_status.as_bytes());
        put_str_field(out, n, b",\"hotspare\":", d.hotspare.as_bytes());
        put(out, n, b",\"failure_predicted\":");
        put_bool(out, n, d.failure_predicted);
        put_opt_field(out, n, b",\"life_left_pct\":", d.life_left_pct.map(u64::from));
        put_opt_field(out, n, b",\"rebuild_pct\":", d.rebuild_pct.map(u64::from));
        put_opt_field(out, n, b",\"slot\":", d.slot.map(u64::from));
        put(out, n, b"}");
    }
    put(out, n, b"]}");
}

fn put_bool(out: &mut [u8], n: &mut usize, v: bool) {
    put(out, n, if v { b"true" } else { b"false" });
}

fn put_str_field(out: &mut [u8], n: &mut usize, key: &[u8], v: &[u8]) {
    put(out, n, key);
    put(out, n, b"\"");
    put_json_str(out, n, v);
    put(out, n, b"\"");
}

fn put_opt_field(out: &mut [u8], n: &mut usize, key: &[u8], v: Option<u64>) {
    put(out, n, key);
    match v {
        Some(v) => put_u64(out, n, v),
        None => put(out, n, b"null"),
    };
}

fn write_note(out: &mut [u8], n: &mut usize, note: &Note) {
    put(out, n, b"{\"k\":\"");
    put(
        out,
        n,
        match note.kind {
            1 => b"dimm",
            2 => b"thermal",
            KIND_VD => b"vd",
            KIND_DRIVE => b"drive",
            _ => b"psu",
        },
    );
    put(out, n, b"\",\"a\":");
    put_u64(out, n, u64::from(note.a));
    put(out, n, b",\"b\":");
    put_u64(out, n, u64::from(note.b));
    put(out, n, b",\"c\":");
    put_u64(out, n, u64::from(note.c));
    if note.kind == KIND_VD || note.kind == KIND_DRIVE {
        put_str_field(out, n, b",\"id\":", note.id.as_bytes());
        put(out, n, b",\"why\":\"");
        let mut first = true;
        for (bit, word) in REASONS {
            // The specific reason already explains a health bit.
            if note.c & bit == 0 || (bit == EV_HEALTH && !first) {
                continue;
            }
            if !first {
                put(out, n, b", ");
            }
            put_json_str(out, n, word);
            first = false;
        }
        put(out, n, b"\"");
    }
    put(out, n, b"}");
}

fn health_name(h: HealthState) -> &'static [u8] {
    match h {
        HealthState::Ok => b"ok",
        HealthState::Warning => b"warning",
        HealthState::Critical => b"critical",
        HealthState::Unknown => b"unknown",
    }
}

fn fmt_ip(host: &[u8; 4], port: u16, out: &mut [u8]) -> usize {
    let mut n = 0usize;
    for (i, oct) in host.iter().enumerate() {
        if i > 0 {
            let _ = put(out, &mut n, b".");
        }
        let _ = put_u64(out, &mut n, u64::from(*oct));
    }
    let _ = put(out, &mut n, b":");
    let _ = put_u64(out, &mut n, u64::from(port));
    n
}

fn put_json_str(out: &mut [u8], n: &mut usize, bytes: &[u8]) {
    for &b in bytes {
        if b < 0x20 {
            continue;
        }
        if b == b'"' || b == b'\\' {
            put(out, n, b"\\");
        }
        if *n < out.len() {
            out[*n] = b;
            *n += 1;
        }
    }
}

fn put(out: &mut [u8], n: &mut usize, s: &[u8]) -> bool {
    if *n + s.len() > out.len() {
        return false;
    }
    out[*n..*n + s.len()].copy_from_slice(s);
    *n += s.len();
    true
}

fn put_u64(out: &mut [u8], n: &mut usize, mut v: u64) -> bool {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    if v == 0 {
        i -= 1;
        buf[i] = b'0';
    } else {
        while v > 0 && i > 0 {
            i -= 1;
            buf[i] = b'0' + (v % 10) as u8;
            v /= 10;
        }
    }
    put(out, n, &buf[i..])
}

fn put_i16(out: &mut [u8], n: &mut usize, v: i16) {
    if v < 0 {
        put(out, n, b"-");
        let _ = put_u64(out, n, u64::from(v.unsigned_abs()));
    } else {
        let _ = put_u64(out, n, u64::from(v as u16));
    }
}

fn put_hex(out: &mut [u8], n: &mut usize, bytes: &[u8]) {
    const HEX: &[u8] = b"0123456789abcdef";
    for b in bytes {
        if *n + 2 > out.len() {
            return;
        }
        out[*n] = HEX[(b >> 4) as usize];
        out[*n + 1] = HEX[(b & 0xf) as usize];
        *n += 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::integrity::{AuditEvent, AuditRing};
    use crate::idrac::hw_topo::{parse_slit, parse_srat, HwTopology};

    #[test]
    fn dimm_event_keeps_the_chain_and_the_page_ring() {
        let _g = lock_hw_for_test();
        let mut ring = AuditRing::new();
        ring.append(AuditEvent::HardwareDimm {
            populated: 2,
            total_slots: 24,
            total_gib: 48,
        })
        .unwrap();
        ring.append(AuditEvent::HardwareThermal {
            max_celsius: 41,
            health: 0,
        })
        .unwrap();
        ring.append(AuditEvent::HardwarePsu {
            ok_count: 1,
            total: 2,
            health: 0,
        })
        .unwrap();
        assert!(ring.verify_chain());
        let mut topo = HwTopology::empty();
        topo.populated_slots = 2;
        topo.total_slots = 24;
        topo.total_ram_mib = 48 * 1024;
        hw_topo::install_for_test(topo);
        note_boot_topology();
        note_boot_topology();
        let mut body = [0u8; 4096];
        let n = hardware_json(&mut body);
        let s = core::str::from_utf8(&body[..n]).unwrap();
        assert!(s.contains("\"k\":\"dimm\""));
        assert_eq!(s.matches("\"k\":\"dimm\"").count(), 1);
        assert!(parse_ipv4("10.1.2.3") == Some([10, 1, 2, 3]));
        assert!(parse_ipv4("10.1.2").is_none());
        assert!(save_idrac_body("not-an-ip\n443\nroot\nx").is_err());
        let pin = "ab".repeat(32);
        assert!(save_idrac_body(&format!("10.1.2.3\n443\nroot\nx\n0\n{pin}")).is_ok());
        let saved = redfish_live::config();
        assert_eq!(saved.cert_pin, [0xab; 32]);
        let mut body = [0u8; 512];
        let n = idrac_json(&mut body);
        let text = core::str::from_utf8(&body[..n]).unwrap();
        assert!(text.contains("\"pinned\":true"));
        assert!(save_idrac_body("10.1.2.3\n443\nroot\nx\n0\n").is_ok());
        assert_eq!(redfish_live::config().cert_pin, [0; 32]);
        let n = idrac_json(&mut body);
        let text = core::str::from_utf8(&body[..n]).unwrap();
        assert!(text.contains("\"pinned\":false"));
        assert!(save_idrac_body("10.1.2.3\n443\nroot\nx\n0\nzzzz").is_err());
        assert!(save_idrac_body(&format!("10.1.2.3\n443\nroot\nx\n0\n{}", "ab".repeat(31))).is_err());
        clear_idrac();
        let _ = parse_srat;
        let _ = parse_slit;
    }

    #[test]
    fn thermal_change_does_not_emit_a_psu_event() {
        let _g = lock_hw_for_test();
        reset_notes_for_test();
        note_redfish_snapshot(40, 1, 0, 1, 2);
        note_redfish_snapshot(40, 1, 0, 1, 2);
        note_redfish_snapshot(41, 2, 0, 1, 2);
        note_redfish_snapshot(41, 2, 2, 0, 2);
        let mut body = [0u8; 2048];
        let n = hardware_json(&mut body);
        let s = core::str::from_utf8(&body[..n]).unwrap();
        assert_eq!(s.matches("\"k\":\"thermal\"").count(), 2);
        assert_eq!(s.matches("\"k\":\"psu\"").count(), 2);
        assert!(s.contains("\"k\":\"thermal\",\"a\":40,\"b\":1,\"c\":0"));
        assert!(s.contains("\"k\":\"psu\",\"a\":1,\"b\":2,\"c\":0"));
        assert!(s.contains("\"k\":\"thermal\",\"a\":41,\"b\":2,\"c\":0"));
        assert!(s.contains("\"k\":\"psu\",\"a\":0,\"b\":2,\"c\":2"));
    }

    #[test]
    fn json_escapes_quotes_and_skips_controls() {
        let _g = lock_hw_for_test();
        reset_notes_for_test();
        let mut topo = HwTopology::empty();
        let raw = b"A\"B\\C\nD";
        topo.system_product[..raw.len()].copy_from_slice(raw);
        topo.system_product_len = raw.len() as u8;
        hw_topo::install_for_test(topo);
        let mut body = [0u8; 1024];
        let n = hardware_json(&mut body);
        let s = core::str::from_utf8(&body[..n]).unwrap();
        assert!(s.contains(r#""product":"A\"B\\CD""#), "{s}");
        assert!(!s.contains('\n'));
    }

    use crate::idrac::redfish_live::{PowerSnap, ThermalSnap, CTRL_CAP, FAN_CAP, PSU_CAP, TEMP_CAP};

    fn hw_json() -> String {
        let mut body = vec![0u8; crate::mgmt::http::HTTP_RESPONSE_CAP];
        let n = hardware_json(&mut body);
        assert!(n > 0);
        body.truncate(n);
        String::from_utf8(body).unwrap()
    }

    fn healthy() -> StorageSnap {
        let mut s = StorageSnap::empty();
        s.ok = true;
        s.ctrl_n = 1;
        s.controllers[0].id.set("RAID.Integrated.1-1");
        s.controllers[0].health = HealthState::Ok;
        s.vol_n = 2;
        for i in 0..2 {
            let v = &mut s.volumes[i];
            v.id.set(&format!("Disk.Virtual.{i}"));
            v.name.set(&format!("VD{i}"));
            v.health = HealthState::Ok;
            v.raid_status.set("Online");
        }
        s.drive_n = 3;
        for i in 0..3 {
            let d = &mut s.drives[i];
            d.id.set(&format!("Disk.Bay.{i}"));
            d.name.set(&format!("Disk {i}"));
            d.health = HealthState::Ok;
            d.raid_status.set("Online");
            d.media_type.set("SSD");
            d.life_left_pct = Some(90);
            d.slot = Some(i as u16);
        }
        s
    }

    fn count(kind: &str) -> usize {
        hw_json().matches(&format!("\"k\":\"{kind}\"")).count()
    }

    #[test]
    fn vd_events_fire_once_per_change() {
        let _g = lock_hw_for_test();
        reset_notes_for_test();
        let mut s = healthy();
        note_storage_snapshot(&s);
        assert_eq!(count("vd") + count("drive"), 0);

        s.volumes[0].health = HealthState::Warning;
        s.volumes[0].raid_status.set("Degraded");
        note_storage_snapshot(&s);
        note_storage_snapshot(&s);
        assert_eq!(count("vd"), 1);
        assert!(hw_json().contains(r#"{"k":"vd","a":0,"b":1,"c":3,"id":"VD0","why":"degraded"}"#));

        s.volumes[0].raid_status.set("Rebuilding");
        s.volumes[0].rebuild_pct = Some(10);
        note_storage_snapshot(&s);
        s.volumes[0].rebuild_pct = Some(60);
        note_storage_snapshot(&s);
        assert_eq!(count("vd"), 2);
        assert!(hw_json().contains(r#""c":9,"id":"VD0","why":"rebuilding""#));

        // A failed poll in between does not repeat the event.
        let mut bad = StorageSnap::empty();
        bad.fail(b"storage timeout");
        note_storage_snapshot(&bad);
        note_storage_snapshot(&s);
        assert_eq!(count("vd"), 2);

        // OEM Failed and plain Critical both count.
        s.volumes[1].raid_status.set("Failed");
        note_storage_snapshot(&s);
        assert_eq!(count("vd"), 3);
        s.volumes[1].health = HealthState::Critical;
        note_storage_snapshot(&s);
        assert_eq!(count("vd"), 4);

        // Recovery is quiet, and a relapse is news again.
        note_storage_snapshot(&healthy());
        assert_eq!(count("vd"), 4);
        note_storage_snapshot(&s);
        assert_eq!(count("vd"), 6);
        assert_eq!(count("drive"), 0);
        reset_notes_for_test();
    }

    #[test]
    fn drive_events_fire_once_per_change() {
        let _g = lock_hw_for_test();
        reset_notes_for_test();
        let mut s = healthy();
        s.drives[0].failure_predicted = true;
        s.drives[1].life_left_pct = Some(10);
        s.drives[2].life_left_pct = Some(11);
        note_storage_snapshot(&s);
        note_storage_snapshot(&s);
        assert_eq!(count("drive"), 2);
        let j = hw_json();
        assert!(j.contains(r#"{"k":"drive","a":0,"b":0,"c":16,"id":"Disk 0","why":"predicted failure"}"#), "{j}");
        assert!(j.contains(r#"{"k":"drive","a":1,"b":0,"c":32,"id":"Disk 1","why":"low life"}"#), "{j}");

        s.drives[1].life_left_pct = Some(9);
        s.drives.swap(0, 2);
        note_storage_snapshot(&s);
        assert_eq!(count("drive"), 2);

        s.drives[0].rebuild_pct = Some(5);
        note_storage_snapshot(&s);
        assert_eq!(count("drive"), 3);
        s.drives[0].health = HealthState::Critical;
        note_storage_snapshot(&s);
        assert_eq!(count("drive"), 4);

        // Wear applies to SSDs only. Null health is not a fault.
        reset_notes_for_test();
        let mut s = healthy();
        s.drives[0].media_type.set("HDD");
        s.drives[0].life_left_pct = Some(0);
        s.drives[1].health = HealthState::Unknown;
        note_storage_snapshot(&s);
        assert_eq!(count("drive"), 0);
        s.drives[2].health = HealthState::Warning;
        note_storage_snapshot(&s);
        assert!(hw_json().contains(r#""why":"health""#));
        reset_notes_for_test();
    }

    #[test]
    fn new_idrac_target_resets_storage_dedup() {
        let _g = lock_hw_for_test();
        reset_notes_for_test();
        clear_idrac();
        let save = |host: &str, port: u16, user: &str| {
            save_idrac_body(&format!("{host}\n{port}\n{user}\nx\n0\n")).unwrap();
        };
        let seen = || with_ring(|r| r.seen_n);
        let mut s = healthy();
        s.drives[0].failure_predicted = true;

        save("10.1.2.3", 443, "root");
        note_storage_snapshot(&s);
        assert_eq!((seen(), count("drive")), (1, 1));

        // Same target, new login: memory stays.
        save("10.1.2.3", 443, "admin");
        assert_eq!(seen(), 1);
        note_storage_snapshot(&s);
        assert_eq!(count("drive"), 1);

        save("10.1.2.4", 443, "admin");
        assert_eq!(seen(), 0);
        note_storage_snapshot(&s);
        assert_eq!((seen(), count("drive")), (1, 2));

        save("10.1.2.4", 8443, "admin");
        assert_eq!(seen(), 0);
        note_storage_snapshot(&s);
        assert_eq!((seen(), count("drive")), (1, 3));

        clear_idrac();
        if let Some((gen, _)) = redfish_live::copy_dirty() {
            redfish_live::ack_dirty(gen);
        }
        reset_notes_for_test();
    }

    #[test]
    fn storage_json_and_tier1_isolation() {
        let _g = lock_hw_for_test();
        reset_notes_for_test();
        let mut t = ThermalSnap::empty();
        t.temp_n = 1;
        t.temps[0].reading_celsius = 33;
        let mut p = PowerSnap::empty();
        p.total_watts = 177;
        redfish_live::publish_tier1(&t, &p, 99, None);
        let mut s = healthy();
        s.volumes[0].name.set("a\"b\\c");
        s.volumes[0].rebuild_pct = Some(42);
        s.volumes[0].op_name.set("Rebuild");
        s.drives[0].failure_predicted = true;
        publish_storage(&s);
        let j = hw_json();
        check_json(&j);
        assert!(j.contains(r#""storage":{"ok":true,"err":"","controllers":[{"id":"RAID.Integrated.1-1""#), "{j}");
        assert!(j.contains(r#""name":"a\"b\\c""#));
        assert!(j.contains(r#""rebuild_pct":42,"op_name":"Rebuild","remaining_redundancy":null"#));
        assert!(j.contains(r#""failure_predicted":true,"life_left_pct":90,"rebuild_pct":null,"slot":0"#));

        redfish_live::set_storage_error(b"storage http 404");
        let j = hw_json();
        check_json(&j);
        assert!(j.contains(r#""redfish":{"ok":true,"err":"","unix":99,"watts":177"#), "{j}");
        assert!(j.contains(r#""c":33"#));
        assert!(j.contains(r#""storage":{"ok":false,"err":"storage http 404","controllers":[],"volumes":[],"drives":[]}"#));

        let mut small = [0u8; 200];
        assert_eq!(hardware_json(&mut small), 0);
        redfish_live::publish_snapshot(RedfishSnapshot::empty());
        reset_notes_for_test();
    }

    fn fill<const N: usize>(f: &mut FixedStr<N>, c: char, tag: usize) {
        let mut s = format!("{tag:02}");
        while s.len() < N {
            s.push(c);
        }
        f.set(&s);
    }

    /// Every table full, every string at capacity, every number widest.
    fn worst_case(c: char) -> usize {
        reset_notes_for_test();
        let b = c as u8;
        let mut topo = HwTopology::empty();
        topo.system_product = [b; 48];
        topo.system_product_len = 48;
        topo.total_slots = u16::MAX;
        topo.populated_slots = u16::MAX;
        topo.total_ram_mib = u64::MAX;
        topo.dimm_count = hw_topo::HW_DIMM_CAP;
        for d in topo.dimms.iter_mut() {
            d.locator = [b; 24];
            d.locator_len = 24;
            d.socket = u8::MAX;
            d.size_mib = u32::MAX;
            d.speed_mts = u16::MAX;
        }
        topo.numa_count = hw_topo::HW_NUMA_CAP;
        for n in topo.numa.iter_mut() {
            n.domain_id = u32::MAX;
            n.cpu_count = u16::MAX;
            n.ram_mib = u64::MAX;
        }
        topo.slit_n = hw_topo::HW_NUMA_CAP as u8;
        topo.slit = [[255; hw_topo::HW_NUMA_CAP]; hw_topo::HW_NUMA_CAP];
        hw_topo::install_for_test(topo);

        let mut snap = Box::new(RedfishSnapshot::empty());
        snap.err = [b; 24];
        snap.err_len = 24;
        snap.last_poll_unix = u64::MAX;
        snap.power.total_watts = u32::MAX;
        snap.thermal.temp_n = TEMP_CAP as u8;
        for t in snap.thermal.temps.iter_mut() {
            t.name = [b; 32];
            t.name_len = 32;
            t.reading_celsius = i16::MIN;
            t.upper_critical = i16::MIN;
            t.health = HealthState::Critical;
        }
        snap.thermal.fan_n = FAN_CAP as u8;
        for f in snap.thermal.fans.iter_mut() {
            f.name = [b; 32];
            f.name_len = 32;
            f.reading_rpm = u32::MAX;
            f.health = HealthState::Critical;
        }
        snap.power.psu_n = PSU_CAP as u8;
        for p in snap.power.psus.iter_mut() {
            p.name = [b; 32];
            p.name_len = 32;
            p.watts = u32::MAX;
            p.input_volts = u16::MAX;
            p.health = HealthState::Critical;
        }
        let s = &mut snap.storage;
        s.err = [b; 24];
        s.err_len = 24;
        s.ctrl_n = CTRL_CAP as u8;
        for (i, r) in s.controllers.iter_mut().enumerate() {
            fill(&mut r.id, c, i);
            fill(&mut r.name, c, i);
            fill(&mut r.model, c, i);
            fill(&mut r.firmware, c, i);
            fill(&mut r.state, c, i);
            r.health = HealthState::Critical;
        }
        s.vol_n = VOL_CAP as u8;
        for (i, r) in s.volumes.iter_mut().enumerate() {
            fill(&mut r.id, c, i);
            fill(&mut r.name, c, i);
            fill(&mut r.controller_id, c, i);
            fill(&mut r.raid_type, c, i);
            fill(&mut r.state, c, i);
            fill(&mut r.raid_status, c, i);
            fill(&mut r.op_name, c, i);
            r.capacity_bytes = u64::MAX;
            r.health = HealthState::Critical;
            r.rebuild_pct = Some(255);
            r.remaining_redundancy = Some(255);
        }
        s.drive_n = DRIVE_CAP as u8;
        for (i, r) in s.drives.iter_mut().enumerate() {
            fill(&mut r.id, c, i);
            fill(&mut r.name, c, i);
            fill(&mut r.controller_id, c, i);
            fill(&mut r.model, c, i);
            fill(&mut r.media_type, c, i);
            fill(&mut r.protocol, c, i);
            fill(&mut r.state, c, i);
            fill(&mut r.raid_status, c, i);
            fill(&mut r.hotspare, c, i);
            r.capacity_bytes = u64::MAX;
            r.health = HealthState::Critical;
            r.life_left_pct = Some(255);
            r.rebuild_pct = Some(255);
            r.slot = Some(u16::MAX);
        }
        redfish_live::publish_snapshot(*snap);
        with_ring(|r| {
            for i in 0..NOTES {
                let mut id = NoteId::empty();
                fill(&mut id, c, i);
                push_in(r, Note { kind: KIND_DRIVE, a: u16::MAX, b: u16::MAX, c: u16::MAX, id });
            }
        });

        let j = hw_json();
        check_json(&j);
        assert_eq!(j.matches("\"loc\":").count(), 32);
        assert_eq!(j.matches("\"slit\":").count(), 8);
        assert_eq!(j.matches("\"firmware\":").count(), 4);
        assert_eq!(j.matches("\"raid_type\":").count(), 8);
        assert_eq!(j.matches("\"failure_predicted\":").count(), 16);
        assert_eq!(j.matches("\"k\":").count(), NOTES);

        // The same document through the HTTP route.
        let _ = crate::mgmt::operator::restore(&[]);
        let mut out = vec![0u8; crate::mgmt::http::HTTP_RESPONSE_CAP];
        let n = crate::mgmt::http::handle_http_request(
            &mut crate::mgmt::VmTable::new(),
            &mut crate::mgmt::datastore::ImageTable::new(),
            &mut crate::mgmt::iso::IsoDeployPlan::empty(),
            &mut crate::mgmt::iso_install::InstallToDiskPlan::empty(),
            "GET /host/hardware HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
            &mut out,
        )
        .unwrap();
        let reply = core::str::from_utf8(&out[..n]).unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"));
        assert_eq!(reply.split_once("\r\n\r\n").unwrap().1, j);

        redfish_live::publish_snapshot(RedfishSnapshot::empty());
        hw_topo::install_for_test(HwTopology::empty());
        reset_notes_for_test();
        n
    }

    #[test]
    fn worst_case_hardware_json_fits_the_reply_buffer() {
        let _g = lock_hw_for_test();
        let cap = crate::mgmt::http::HTTP_RESPONSE_CAP;
        let plain = worst_case('x');
        // Every character escaped doubles each string.
        let escaped = worst_case('"');
        println!("C16 worst-case /host/hardware reply: {plain} bytes, {escaped} bytes all-escaped, cap {cap}");
        assert!(plain < cap / 2, "{plain}");
        assert!(escaped < cap * 3 / 4, "{escaped}");
    }

    /// Strict structural JSON check. The crate has no JSON dependency.
    fn check_json(s: &str) {
        fn val(b: &[u8], i: &mut usize) {
            match b[*i] {
                b'{' | b'[' => {
                    let obj = b[*i] == b'{';
                    let close = if obj { b'}' } else { b']' };
                    *i += 1;
                    if b[*i] == close {
                        *i += 1;
                        return;
                    }
                    loop {
                        if obj {
                            assert_eq!(b[*i], b'"', "key at {i}");
                            val(b, i);
                            assert_eq!(b[*i], b':', "colon at {i}");
                            *i += 1;
                        }
                        val(b, i);
                        let c = b[*i];
                        *i += 1;
                        if c == close {
                            return;
                        }
                        assert_eq!(c, b',', "comma at {i}");
                    }
                }
                b'"' => {
                    *i += 1;
                    while b[*i] != b'"' {
                        assert!(b[*i] >= 0x20);
                        if b[*i] == b'\\' {
                            *i += 1;
                            assert!(matches!(b[*i], b'"' | b'\\'));
                        }
                        *i += 1;
                    }
                    *i += 1;
                }
                b'-' | b'0'..=b'9' => {
                    if b[*i] == b'-' {
                        *i += 1;
                    }
                    let st = *i;
                    while *i < b.len() && b[*i].is_ascii_digit() {
                        *i += 1;
                    }
                    assert!(*i > st);
                }
                _ => {
                    let lit: &[u8] = [&b"true"[..], b"false", b"null"]
                        .into_iter()
                        .find(|l| b[*i..].starts_with(l))
                        .unwrap_or_else(|| panic!("bad value at {i}"));
                    *i += lit.len();
                }
            }
        }
        let mut i = 0;
        val(s.as_bytes(), &mut i);
        assert_eq!(i, s.len());
    }
}
