use super::*;
use crate::idrac::hw_topo::{self, HwTopology};
use crate::idrac::redfish_live::{
    self, DriveRow, PowerSnap, RedfishSnapshot, StorageSnap, TempRow, ThermalSnap, VolumeRow,
};
use crate::idrac::HealthState;
use crate::mgmt::api::RestMethod;
use crate::mgmt::disk_store;
use crate::mgmt::guest_cpu;
use crate::mgmt::guest_name;
use crate::mgmt::guest_quota::{
    self, advance_ms_for_test, fill_for_test, note_host_boot, on_launch, set_now_for_test,
};
use crate::mgmt::megaraid::{self, IRON_LD1_BYTES};
use crate::mgmt::operator;

const AUTH: &str = "Authorization: Bearer raynu-v-bringup\r\n";

struct Rig;

impl Rig {
    fn new() -> Self {
        quiesce();
        set_now_for_test(1_000_000_000);
        note_host_boot();
        megaraid::set_perc_image_boot_latched_for_test(true);
        disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        Rig
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        quiesce();
        megaraid::set_perc_image_boot_latched_for_test(false);
        operator::reset_for_test();
    }
}

fn quiesce() {
    crate::guest::slot::set_current(0);
    for s in 0..crate::guest::slot::MAX_GUESTS {
        guest_quota::clear_slot(s);
        crate::guest::slot::set_on(s, false);
    }
    disk_store::reset_for_test();
    guest_cpu::restore(&[0u8; 512]);
    guest_name::reset_for_test();
    guest_quota::reset_for_test();
    redfish_live::publish_snapshot(RedfishSnapshot::empty());
    hw_topo::install_for_test(HwTopology::empty());
}

fn http(raw: &str) -> String {
    let mut out = vec![0u8; crate::mgmt::http::HTTP_RESPONSE_CAP];
    let n = crate::mgmt::http::handle_http_request(
        &mut crate::mgmt::VmTable::new(),
        &mut crate::mgmt::ImageTable::new(),
        &mut crate::mgmt::iso::IsoDeployPlan::empty(),
        &mut crate::mgmt::iso_install::InstallToDiskPlan::empty(),
        raw,
        &mut out,
    )
    .unwrap_or(0);
    String::from_utf8_lossy(&out[..n]).into_owned()
}

fn body_of(resp: &str) -> &str {
    resp.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("")
}

fn exposition() -> String {
    let mut b = vec![0u8; METRICS_BODY_CAP];
    let n = render_metrics(&mut b);
    assert!(n > 0, "metrics render");
    String::from_utf8(b[..n].to_vec()).unwrap()
}

fn metric_ok(name: &str) -> bool {
    let b = name.as_bytes();
    if b.is_empty() {
        return false;
    }
    let first = b[0];
    if !(first.is_ascii_alphabetic() || first == b'_' || first == b':') {
        return false;
    }
    b.iter()
        .all(|&c| c.is_ascii_alphanumeric() || c == b'_' || c == b':')
}

fn validate_prometheus(text: &str) {
    assert!(!text.contains("NaN") && !text.contains("Inf"), "{text}");
    assert!(!text.contains("nan") && !text.contains("+Inf") && !text.contains("-Inf"));
    let mut help = std::collections::BTreeSet::new();
    let mut typ = std::collections::BTreeSet::new();
    let mut samples = std::collections::BTreeSet::new();
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("# HELP ") {
            let name = rest.split_once(' ').map(|(n, _)| n).unwrap_or(rest);
            assert!(metric_ok(name), "{line}");
            help.insert(name.to_string());
            continue;
        }
        if let Some(rest) = line.strip_prefix("# TYPE ") {
            let mut parts = rest.split_whitespace();
            let name = parts.next().unwrap_or("");
            let kind = parts.next().unwrap_or("");
            assert!(metric_ok(name), "{line}");
            assert!(kind == "gauge" || kind == "counter", "{line}");
            typ.insert(name.to_string());
            continue;
        }
        assert!(!line.starts_with('#'), "{line}");
        let (left, value) = line.rsplit_once(' ').expect(line);
        assert!(!value.is_empty(), "{line}");
        assert!(
            value.bytes().all(|c| c.is_ascii_digit() || c == b'.' || c == b'-'),
            "{line}"
        );
        assert_eq!(value.matches('.').count() <= 1, true, "{line}");
        let name = left.split('{').next().unwrap();
        assert!(metric_ok(name), "{line}");
        samples.insert(name.to_string());
        if let Some(labels) = left.split_once('{') {
            let labels = labels.1.strip_suffix('}').expect(line);
            let mut rest = labels;
            while !rest.is_empty() {
                let (pair, next) = match rest.split_once(',') {
                    Some((p, n)) if p.matches('"').count() >= 2 => (p, n),
                    _ => (rest, ""),
                };
                let (k, v) = pair.split_once('=').expect(pair);
                assert!(metric_ok(k), "{pair}");
                assert!(v.starts_with('"') && v.ends_with('"'), "{pair}");
                rest = next;
            }
        }
    }
    for name in &samples {
        assert!(help.contains(name), "missing HELP {name}");
        assert!(typ.contains(name), "missing TYPE {name}");
    }
    for name in &help {
        assert!(typ.contains(name), "HELP without TYPE {name}");
    }
}

fn sample_line<'a>(text: &'a str, prefix: &str) -> &'a str {
    text.lines()
        .find(|l| l.starts_with(prefix))
        .unwrap_or_else(|| panic!("missing {prefix} in {text}"))
}

#[test]
fn escape_covers_backslash_quote_and_newline() {
    let mut dst = [0u8; 32];
    let n = escape_label(br#"a\b"c"#, &mut dst);
    assert_eq!(&dst[..n], br#"a\\b\"c"#);
    let n = escape_label(b"a\nb", &mut dst);
    assert_eq!(&dst[..n], b"a\\nb");
    let n = escape_label(b"ok", &mut dst);
    assert_eq!(&dst[..n], b"ok");
}

#[test]
fn exposition_matches_prometheus_grammar() {
    let _rig = Rig::new();
    let text = exposition();
    validate_prometheus(&text);
    for name in [
        "raynu_host_uptime_seconds",
        "raynu_host_cores_online",
        "raynu_host_ram_bytes_total",
        "raynu_host_ram_bytes_guests_allocated",
        "raynu_host_guests_defined",
        "raynu_host_guests_running",
        "raynu_host_audit_events_total",
        "raynu_host_audit_chain_ok",
        "raynu_guest_up",
        "raynu_guest_vcpus",
        "raynu_guest_ram_bytes",
        "raynu_guest_uptime_seconds",
        "raynu_guest_cpu_run_seconds_total",
        "raynu_guest_cpu_throttled_seconds_total",
        "raynu_guest_cpu_throttle_events_total",
        "raynu_guest_disk_read_bytes_total",
        "raynu_guest_disk_write_bytes_total",
        "raynu_guest_disk_read_ops_total",
        "raynu_guest_disk_write_ops_total",
        "raynu_guest_disk_throttled_total",
        "raynu_guest_net_tx_bytes_total",
        "raynu_guest_net_rx_bytes_total",
        "raynu_guest_net_tx_packets_total",
        "raynu_guest_net_rx_packets_total",
        "raynu_guest_net_throttled_total",
    ] {
        assert!(text.contains(&format!("# HELP {name} ")), "{name}");
        assert!(text.contains(&format!("# TYPE {name} ")), "{name}");
    }
    let again = exposition();
    assert_eq!(text, again);
}

#[test]
fn live_and_stopped_guest_counters() {
    let _rig = Rig::new();
    let d = disk_store::carve(10240).unwrap();
    let off = d.spare_off;
    guest_name::put(off, b"web").unwrap();
    on_launch(0, 0, 2048 << 20);
    advance_ms_for_test(2000);
    guest_quota::clear_slot(0);
    on_launch(1, off, 4096 << 20);
    crate::guest::slot::with_slot(1, || guest_quota::net_admit(true, 300));
    advance_ms_for_test(3000);
    fill_for_test(0, 7);
    let text = exposition();
    validate_prometheus(&text);
    assert!(text.contains("raynu_guest_up{guest=\"disk-0\",off=\"0\"} 0"), "{text}");
    assert!(
        text.contains(&format!("raynu_guest_up{{guest=\"web\",off=\"{off}\"}} 1")),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "raynu_guest_ram_bytes{{guest=\"web\",off=\"{off}\"}} {}",
            4096u64 * 1_048_576
        )),
        "{text}"
    );
    let up = sample_line(&text, &format!("raynu_guest_uptime_seconds{{guest=\"web\",off=\"{off}\"}}"));
    assert!(up.ends_with(" 3"), "{up}");
    let stopped_up = sample_line(&text, "raynu_guest_uptime_seconds{guest=\"disk-0\",off=\"0\"}");
    assert!(stopped_up.ends_with(" 0"), "{stopped_up}");
    assert!(text.contains("raynu_host_guests_running 1"), "{text}");
    assert!(text.contains("raynu_host_guests_defined 2"), "{text}");
    let tx = sample_line(
        &text,
        &format!("raynu_guest_net_tx_bytes_total{{guest=\"web\",off=\"{off}\"}}"),
    );
    assert!(tx.ends_with(" 300"), "{tx}");
}

#[test]
fn cumulative_totals_survive_stop() {
    let _rig = Rig::new();
    on_launch(0, 0, 2048 << 20);
    crate::guest::slot::with_slot(0, || guest_quota::net_admit(true, 150));
    advance_ms_for_test(1000);
    guest_quota::clear_slot(0);
    on_launch(0, 0, 2048 << 20);
    crate::guest::slot::with_slot(0, || guest_quota::net_admit(true, 50));
    advance_ms_for_test(1000);
    let text = exposition();
    let tx = sample_line(&text, "raynu_guest_net_tx_bytes_total{guest=\"disk-0\",off=\"0\"}");
    assert!(tx.ends_with(" 200"), "{tx}");
}

#[test]
fn storage_labels_are_escaped() {
    let _rig = Rig::new();
    let mut snap = RedfishSnapshot::empty();
    snap.ok = true;
    snap.power = PowerSnap::empty();
    snap.power.total_watts = 177;
    snap.thermal = ThermalSnap::empty();
    snap.thermal.temp_n = 1;
    snap.thermal.temps[0] = TempRow {
        name: [0; 32],
        name_len: 0,
        reading_celsius: 29,
        upper_critical: 0,
        health: HealthState::Ok,
    };
    snap.storage = StorageSnap::empty();
    snap.storage.ok = true;
    snap.storage.vol_n = 1;
    snap.storage.volumes[0] = VolumeRow::empty();
    snap.storage.volumes[0].name.set("VD\"0\\A");
    snap.storage.volumes[0].capacity_bytes = 1024;
    snap.storage.volumes[0].health = HealthState::Ok;
    snap.storage.drive_n = 1;
    snap.storage.drives[0] = DriveRow::empty();
    snap.storage.drives[0].name.set("Disk\n1");
    snap.storage.drives[0].slot = Some(3);
    snap.storage.drives[0].health = HealthState::Warning;
    snap.storage.drives[0].failure_predicted = true;
    redfish_live::publish_snapshot(snap);
    let mut topo = HwTopology::empty();
    topo.total_ram_mib = 65536;
    hw_topo::install_for_test(topo);
    let text = exposition();
    validate_prometheus(&text);
    assert!(text.contains("raynu_host_power_watts 177"), "{text}");
    assert!(text.contains("raynu_host_thermal_celsius 29"), "{text}");
    assert!(text.contains("raynu_host_ram_bytes_total 68719476736"), "{text}");
    assert!(
        text.contains("raynu_storage_vd_bytes{vd=\"VD\\\"0\\\\A\"} 1024"),
        "{text}"
    );
    assert!(text.contains("raynu_storage_vd_ok{vd=\"VD\\\"0\\\\A\"} 1"), "{text}");
    assert!(
        text.contains("raynu_storage_drive_ok{drive=\"Disk\\n1\",slot=\"3\"} 0"),
        "{text}"
    );
    assert!(
        text.contains("raynu_storage_drive_predictive_failure{drive=\"Disk\\n1\",slot=\"3\"} 1"),
        "{text}"
    );
}

#[test]
fn thermal_omitted_when_no_sensors_and_keeps_negative_celsius() {
    let _rig = Rig::new();
    let mut snap = RedfishSnapshot::empty();
    snap.ok = true;
    snap.power.total_watts = 12;
    snap.thermal.temp_n = 0;
    redfish_live::publish_snapshot(snap);
    let empty = exposition();
    validate_prometheus(&empty);
    assert!(empty.contains("raynu_host_power_watts 12"), "{empty}");
    assert!(
        !empty.contains("raynu_host_thermal_celsius"),
        "{empty}"
    );

    snap.thermal.temp_n = 2;
    snap.thermal.temps[0].reading_celsius = -7;
    snap.thermal.temps[1].reading_celsius = -3;
    redfish_live::publish_snapshot(snap);
    let cold = exposition();
    validate_prometheus(&cold);
    assert!(cold.contains("raynu_host_thermal_celsius -3"), "{cold}");
}

#[test]
fn long_escaped_storage_label_still_renders() {
    let _rig = Rig::new();
    let mut snap = RedfishSnapshot::empty();
    snap.ok = true;
    snap.storage.ok = true;
    snap.storage.vol_n = 1;
    snap.storage.volumes[0] = VolumeRow::empty();
    // 40-byte RowName of quotes doubles past the old 128-byte escape scratch
    // only if every byte escaped; 20 quotes already exceed a naive 32-byte cap
    // and must still appear in the scrape.
    snap.storage.volumes[0]
        .name
        .set("\"\"\"\"\"\"\"\"\"\"\"\"\"\"\"\"\"\"\"\"");
    snap.storage.volumes[0].capacity_bytes = 8;
    snap.storage.volumes[0].health = HealthState::Ok;
    redfish_live::publish_snapshot(snap);
    let text = exposition();
    validate_prometheus(&text);
    let line = sample_line(&text, "raynu_storage_vd_bytes{vd=");
    assert!(line.ends_with(" 8"), "{line}");
    assert_eq!(line.matches("\\\"").count(), 20, "{line}");
}

#[test]
fn http_auth_idle_and_methods() {
    let _rig = Rig::new();
    let unauth = http("GET /metrics HTTP/1.1\r\n\r\n");
    assert!(unauth.starts_with("HTTP/1.1 401"), "{unauth}");
    let post = http(&format!("POST /metrics HTTP/1.1\r\n{AUTH}\r\n"));
    assert!(post.starts_with("HTTP/1.1 400"), "{post}");
    let got = http(&format!("GET /metrics HTTP/1.1\r\n{AUTH}\r\n"));
    assert!(got.starts_with("HTTP/1.1 200"), "{got}");
    assert!(
        got.contains("Content-Type: text/plain; version=0.0.4; charset=utf-8"),
        "{got}"
    );
    validate_prometheus(body_of(&got));

    operator::reset_for_test();
    let saved = operator::operator_rest(
        RestMethod::Post,
        "/auth/operator",
        Some(crate::mgmt::api::BRINGUP_AUTH_TOKEN),
        "vikkp\ncorrect-horse",
    );
    let token = match saved {
        crate::mgmt::operator::OperatorHttp::Json { status: 200, body, len, .. } => {
            let s = core::str::from_utf8(&body[..len]).unwrap();
            let key = "\"token\":\"";
            let i = s.find(key).unwrap() + key.len();
            s[i..].split('"').next().unwrap().to_string()
        }
        _ => panic!("operator save"),
    };
    let seen = operator::last_seen_for_test(&token).unwrap();
    operator::advance_for_test(60);
    let idle = http(&format!(
        "GET /metrics HTTP/1.1\r\nAuthorization: Bearer {token}\r\nX-Raynu-Idle: 1\r\n\r\n"
    ));
    assert!(idle.starts_with("HTTP/1.1 200"), "{idle}");
    assert_eq!(operator::last_seen_for_test(&token), Some(seen));
}

#[test]
fn short_buffer_returns_zero_and_http_refuses_size() {
    let _rig = Rig::new();
    assert_eq!(render_metrics(&mut [0u8; 32]), 0);
    let mut tiny = [0u8; 300];
    let n = crate::mgmt::http::handle_http_request(
        &mut crate::mgmt::VmTable::new(),
        &mut crate::mgmt::ImageTable::new(),
        &mut crate::mgmt::iso::IsoDeployPlan::empty(),
        &mut crate::mgmt::iso_install::InstallToDiskPlan::empty(),
        &format!("GET /metrics HTTP/1.1\r\n{AUTH}\r\n"),
        &mut tiny,
    )
    .unwrap();
    let got = core::str::from_utf8(&tiny[..n]).unwrap();
    assert!(
        got.starts_with("HTTP/1.1 409") || got.starts_with("HTTP/1.1 500"),
        "{got}"
    );
}

#[test]
fn sixteen_guest_worst_case_fits() {
    let _rig = Rig::new();
    let mut offs = vec![0u64];
    for _ in 0..16 {
        offs.push(disk_store::carve(64).unwrap().spare_off);
    }
    for (i, &off) in offs.iter().enumerate() {
        let name = format!("guestname{i:02}xxxx");
        let _ = guest_name::put(off, name.as_bytes());
        if i < crate::guest::slot::MAX_GUESTS {
            on_launch(i, off, 16384 << 20);
        }
        fill_for_test(off, u64::MAX);
    }
    let mut snap = RedfishSnapshot::empty();
    snap.ok = true;
    snap.power.total_watts = u32::MAX;
    snap.thermal.temp_n = 1;
    snap.thermal.temps[0].reading_celsius = 99;
    snap.storage.ok = true;
    snap.storage.vol_n = 8;
    for i in 0..8 {
        snap.storage.volumes[i].name.set("VDNAME-0123456789ABCDEFGHIJKLMNOPQ");
        snap.storage.volumes[i].capacity_bytes = u64::MAX;
        snap.storage.volumes[i].health = HealthState::Ok;
    }
    snap.storage.drive_n = 16;
    for i in 0..16 {
        snap.storage.drives[i].name.set("DRIVE-0123456789ABCDEFGHIJKLMNOPQRST");
        snap.storage.drives[i].slot = Some(99);
        snap.storage.drives[i].health = HealthState::Ok;
    }
    redfish_live::publish_snapshot(snap);
    let text = exposition();
    validate_prometheus(&text);
    println!("e14 worst-case metrics bytes: {} of {METRICS_BODY_CAP}", text.len());
    assert!(
        text.len() + 4096 < METRICS_BODY_CAP,
        "metrics headroom {}",
        text.len()
    );
    let got = http(&format!("GET /metrics HTTP/1.1\r\n{AUTH}\r\n"));
    assert!(got.starts_with("HTTP/1.1 200"), "{got}");
    assert_eq!(body_of(&got), text);
}

#[test]
fn metrics_source_has_no_floating_point() {
    let src = include_str!("metrics.rs");
    assert!(!src.contains("f32") && !src.contains("f64"), "UEFI float guard");
}
