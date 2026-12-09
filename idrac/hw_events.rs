//! Hardware audit events and the Overview JSON (ADR-021 F5).
//!
//! Pillar: [A] [D]
//! Proven Core: **outside**. `verify_chain`, `hash_record`, and `append` stay
//! as they are. These events are three more discriminants.

use crate::audit::integrity::{record_event, AuditEvent};
use crate::idrac::hw_topo::{self, HwTopology};
use crate::idrac::redfish_live::{self, IdracConfig, RedfishSnapshot};
use crate::idrac::HealthState;
use core::sync::atomic::{AtomicBool, Ordering};

const NOTES: usize = 16;

#[derive(Clone, Copy)]
struct Note {
    kind: u8,
    a: u16,
    b: u16,
    c: u16,
}

struct Ring {
    notes: [Note; NOTES],
    n: usize,
    dimm_once: bool,
    seen_poll: bool,
    last_thermal: u8,
    last_psu_health: u8,
    last_ok: u8,
}

impl Ring {
    const fn empty() -> Self {
        Self {
            notes: [Note {
                kind: 0,
                a: 0,
                b: 0,
                c: 0,
            }; NOTES],
            n: 0,
            dimm_once: false,
            seen_poll: false,
            last_thermal: 0,
            last_psu_health: 0,
            last_ok: 0,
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
        if r.n < NOTES {
            r.notes[r.n] = Note { kind, a, b, c };
            r.n += 1;
        } else {
            for i in 1..NOTES {
                r.notes[i - 1] = r.notes[i];
            }
            r.notes[NOTES - 1] = Note { kind, a, b, c };
        }
    });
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

#[cfg(test)]
fn reset_notes_for_test() {
    with_ring(|r| *r = Ring::empty());
}

pub fn hardware_json(out: &mut [u8]) -> usize {
    let topo = hw_topo::with_topo(|t| *t);
    let snap = redfish_live::snapshot();
    let mut n = 0usize;
    put(out, &mut n, b"{\"topo\":");
    write_topo(out, &mut n, &topo);
    put(out, &mut n, b",\"redfish\":");
    write_redfish(out, &mut n, &snap);
    put(out, &mut n, b",\"events\":[");
    with_ring(|r| {
        for i in 0..r.n {
            if i > 0 {
                put(out, &mut n, b",");
            }
            write_note(out, &mut n, &r.notes[i]);
        }
    });
    put(out, &mut n, b"]}");
    n
}

pub fn idrac_json(out: &mut [u8]) -> usize {
    let cfg = redfish_live::config();
    let snap = redfish_live::snapshot();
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
    if snap.have_cert {
        put_hex(out, &mut n, &snap.cert);
    }
    put(out, &mut n, b"\",\"err\":\"");
    put_json_str(out, &mut n, &snap.err[..snap.err_len as usize]);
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
    redfish_live::store_config(cfg, persist);
    Ok(())
}

pub fn clear_idrac() {
    redfish_live::clear_config();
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

fn write_redfish(out: &mut [u8], n: &mut usize, s: &RedfishSnapshot) {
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
    put(out, n, b"]}");
}

fn write_note(out: &mut [u8], n: &mut usize, note: &Note) {
    put(out, n, b"{\"k\":\"");
    put(
        out,
        n,
        match note.kind {
            1 => b"dimm",
            2 => b"thermal",
            _ => b"psu",
        },
    );
    put(out, n, b"\",\"a\":");
    put_u64(out, n, u64::from(note.a));
    put(out, n, b",\"b\":");
    put_u64(out, n, u64::from(note.b));
    put(out, n, b",\"c\":");
    put_u64(out, n, u64::from(note.c));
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
}
