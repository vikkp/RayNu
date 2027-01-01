use super::*;
use crate::mgmt::api::RestMethod;
use crate::mgmt::guest_catalog::{guest_catalog_rest_with_body, GuestCatalogHttp};
use crate::mgmt::megaraid::{self, IRON_LD1_BYTES};
use crate::mgmt::perc_boot_choice::{apply_tail_boot_at, clear_perc_spa_choice_for_test};
use crate::mgmt::{disk_clone, disk_store, guest_cpu};

const MS: u64 = 1_000_000;
const T0: u64 = 1_000 * MS;

struct Rig;

impl Rig {
    fn new() -> Self {
        quiesce();
        set_now_for_test(T0);
        megaraid::set_perc_image_boot_latched_for_test(true);
        disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        Rig
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        quiesce();
        megaraid::set_perc_image_boot_latched_for_test(false);
    }
}

fn quiesce() {
    slot::set_current(0);
    for s in 0..MAX_GUESTS {
        slot::set_on(s, false);
    }
    crate::mgmt::guest_pause::reset_for_test();
    clear_perc_spa_choice_for_test();
    disk_clone::reset_for_test();
    disk_store::reset_for_test();
    guest_cpu::restore(&[0u8; 512]);
    for s in 0..MAX_GUESTS {
        slot::with_slot(s, || guest_cpu::on_accepted_start(0));
    }
    reset_for_test();
}

fn max_quota(off: u64) -> GuestQuota {
    GuestQuota {
        spare_off: off,
        cpu_pct: 100,
        disk_iops: 100_000,
        disk_mbps: 2_000,
        net_mbps: 10_000,
        ram_cap_mib: 16384,
    }
}

fn q(off: u64) -> GuestQuota {
    GuestQuota::unlimited(off)
}

fn call(method: RestMethod, path: &str, body: &str) -> (u16, String) {
    match guest_catalog_rest_with_body(method, path, true, body) {
        GuestCatalogHttp::Ready { status, body, len, .. } => {
            (status, String::from_utf8(body[..len].to_vec()).unwrap())
        }
        other => panic!("{other:?}"),
    }
}

fn post(off: u64, body: &str) -> (u16, String) {
    call(RestMethod::Post, &format!("/perc/quota/{off}"), body)
}

fn del(off: u64) -> (u16, String) {
    call(RestMethod::Delete, &format!("/perc/quota/{off}"), "")
}

fn refused(got: (u16, String), status: u16, why: &str) {
    assert_eq!(got, (status, format!("{{\"ok\":false,\"reason\":\"{why}\"}}")));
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

fn metering() -> String {
    let mut b = vec![0u8; METERING_BODY_CAP];
    let n = crate::mgmt::guest_catalog::metering_json(&mut b);
    String::from_utf8(b[..n].to_vec()).unwrap()
}

fn run(s: usize, off: u64, bytes: u64, ram_mib: u64) {
    slot::with_slot(s, || apply_tail_boot_at(true, IRON_LD1_BYTES, off, bytes));
    slot::set_on(s, true);
    arm_for_launch(s, ram_mib << 20);
}

fn stop(s: usize) {
    clear_slot(s);
    slot::set_on(s, false);
    clear_perc_spa_choice_for_test();
}

#[test]
fn quota_lba_is_two_below_the_seeds_and_overlaps_nothing() {
    use crate::mgmt::cloud_init::{seed_lba, SEED_TOTAL_SECTORS};
    for bytes in [IRON_LD1_BYTES, megaraid::DATASTORE_MIN_BYTES, 500 << 30] {
        let lba = quota_lba(bytes).unwrap();
        let seed = seed_lba(bytes).unwrap();
        let pin = crate::mgmt::guest_pin::pin_lba(bytes).unwrap();
        assert_eq!(pin, seed - B17_PIN_LBA_BELOW_SEED);
        assert_eq!(pin, seed - 1);
        assert_eq!(lba, seed - 2);
        assert_ne!(lba, pin);
        assert_ne!(lba, 0);
        let last = megaraid::spare_last_lba(bytes).unwrap();
        assert!(lba >= last + 1 - megaraid::HIGH_META_RESERVE / 512 && lba <= last);
        let map = crate::mgmt::fw_update::fw_map(bytes).unwrap();
        let spans = [
            (pin, 1),
            (seed, SEED_TOTAL_SECTORS as u64),
            (crate::mgmt::port_roles::port_roles_lba(bytes).unwrap(), 1),
            (megaraid::idrac_cfg_lba(bytes).unwrap(), 1),
            (megaraid::iso_meta_lba(bytes).unwrap(), 1),
            (megaraid::disk_table_lba(bytes).unwrap(), 1),
            (guest_cpu::cpu_lba(bytes).unwrap(), 1),
            (crate::mgmt::host_cert::cert_lba(bytes).unwrap(), crate::mgmt::host_cert::WINDOW),
            (crate::mgmt::operator::operator_lba(bytes).unwrap(), 1),
            (crate::mgmt::host_addr::addr_lba(bytes).unwrap(), 1),
            (crate::mgmt::guest_autostart::autostart_lba(bytes).unwrap(), 1),
            (megaraid::audit_image_lba(bytes).unwrap(), 16),
            (crate::mgmt::guest_nic::catalog_lba(bytes).unwrap(), 1),
            (crate::mgmt::guest_snap::snap_lba(bytes).unwrap(), 1),
            (crate::mgmt::guest_name::name_lba(bytes).unwrap(), 1),
            (crate::mgmt::backup::backup_lba(bytes).unwrap(), 1),
            (crate::mgmt::nfs_store::nfs_lba(bytes).unwrap(), 1),
            (crate::mgmt::iscsi_store::iscsi_lba(bytes).unwrap(), 1),
            (last, 1),
            (map.slot_lba[0], map.header_lba - map.slot_lba[0] + 1),
        ];
        for (start, len) in spans {
            assert!(!(start..start + len).contains(&lba), "overlap with {start}");
        }
        assert_eq!(crate::mgmt::guest_snap::snap_lba(bytes), Some(seed - 3));
    }
    assert_eq!(quota_lba(0), None);
    assert_eq!(quota_lba(512), None);
    assert_eq!(quota_lba(IRON_LD1_BYTES + 1), None);
}

#[test]
fn sector_round_trips_and_rejects_damage() {
    let mut rows = [q(0); MAX_ROWS];
    for (i, r) in rows.iter_mut().enumerate() {
        *r = max_quota((i as u64) << 30);
        r.cpu_pct = 10 + i as u8;
    }
    let mut buf = [0u8; 512];
    assert!(encode(&rows, &mut buf));
    assert_eq!(&buf[..8], b"RAYNUQTA");
    assert_eq!(buf[8], 1);
    assert_eq!(decode(&buf), Some((rows, MAX_ROWS)));
    assert_eq!(checksum(b"a"), 0xE40C_292C, "FNV-1a");

    for at in [0, 8, 9, 20, 36, 508] {
        let mut bad = buf;
        bad[at] ^= 0x40;
        assert!(decode(&bad).is_none(), "byte {at}");
    }
    assert!(decode(&buf[..100]).is_none());
    assert!(decode(&[0u8; 512]).is_none());
    let reseal = |edit: &dyn Fn(&mut [u8; 512])| {
        let mut b = buf;
        edit(&mut b);
        let sum = checksum(&b[..CHECK_OFF]);
        b[CHECK_OFF..].copy_from_slice(&sum.to_le_bytes());
        decode(&b)
    };
    assert!(reseal(&|_| {}).is_some());
    assert!(reseal(&|b| b[HEADER + REC..HEADER + REC + 8].fill(0)).is_none(), "duplicate");
    assert!(reseal(&|b| b[HEADER + 20] = 5).is_none(), "range");
    assert!(reseal(&|b| b[HEADER + 8..HEADER + REC].fill(0)).is_none(), "empty row");
    assert!(reseal(&|b| b[9] = 17).is_none(), "count");
    assert!(reseal(&|b| b[8] = 2).is_none(), "version");

    assert!(!encode(&[q(1)], &mut buf));
    assert!(!encode(&[max_quota(1), max_quota(1)], &mut buf));
    assert!(!encode(&[max_quota(1); MAX_ROWS + 1], &mut buf));
}

#[test]
fn saved_rows_survive_a_reboot_and_fill_at_sixteen() {
    let _rig = Rig::new();
    assert!(get(5).is_unlimited());
    assert_eq!(put(q(5)), Ok(q(5)));
    assert!(copy_dirty().is_none(), "clearing nothing writes nothing");
    for i in 0..MAX_ROWS as u64 {
        assert_eq!(put(max_quota(i)), Ok(q(i)));
    }
    assert_eq!(put(max_quota(99)), Err("quotafull"));
    let half = GuestQuota { cpu_pct: 50, ..q(3) };
    assert_eq!(put(half), Ok(max_quota(3)));
    let (gen, sector) = copy_dirty().unwrap();
    ack_dirty(gen.wrapping_sub(1));
    assert!(copy_dirty().is_some());
    ack_dirty(gen);
    assert!(copy_dirty().is_none());
    reset_for_test();
    assert_eq!(restore(&sector), MAX_ROWS);
    assert_eq!(get(3), half);
    assert_eq!(put(q(3)), Ok(half));
    assert_eq!(decode(&copy_dirty().unwrap().1).unwrap().1, MAX_ROWS - 1);
    assert_eq!(get(4), max_quota(4));
    assert_eq!(restore(&[0u8; 512]), 0);
}

#[test]
fn body_parser_is_strict() {
    let all = r#"{"cpu_pct":100,"disk_iops":100000,"disk_mbps":2000,"net_mbps":10000,"ram_cap_mib":16384}"#;
    assert_eq!(parse_body(9, all), Ok(max_quota(9)));
    assert_eq!(parse_body(9, " { \"cpu_pct\" : 10 ,\n\"net_mbps\":0 } "), Ok(GuestQuota { cpu_pct: 10, ..q(9) }));
    assert!(parse_body(9, r#"{"cpu_pct":0}"#).unwrap().is_unlimited());
    for (k, lo, hi, why) in FIELDS {
        let one = |v: u64| parse_body(1, &format!("{{\"{k}\":{v}}}"));
        assert!(one(u64::from(lo)).is_ok() && one(u64::from(hi)).is_ok(), "{k}");
        assert_eq!(one(u64::from(hi) + 1), Err(why));
        if lo > 1 {
            assert_eq!(one(u64::from(lo) - 1), Err(why));
        }
        assert_eq!(one(u64::MAX), Err(why));
    }
    for (bad, why) in [
        ("", "badjson"),
        ("[]", "badjson"),
        ("{}", "empty"),
        (r#"{"cpu_pct":50"#, "badjson"),
        (r#"{"cpu_pct":50}x"#, "badjson"),
        (r#"{"cpu_pct":50,}"#, "badjson"),
        (r#"{"cpu_pct":050}"#, "badjson"),
        (r#"{"cpu":50}"#, "unknownkey"),
        (r#"{"cpu_pct":50,"cpu_pct":50}"#, "dupkey"),
        (r#"{"cpu_pct":-5}"#, "negative"),
        (r#"{"cpu_pct":50.5}"#, "notint"),
        (r#"{"cpu_pct":5e1}"#, "notint"),
        (r#"{"cpu_pct":"50"}"#, "notint"),
        (r#"{"cpu_pct":null}"#, "notint"),
        (r#"{"disk_iops":99999999999999999999999}"#, "disk_iops"),
    ] {
        assert_eq!(parse_body(1, bad), Err(why), "{bad}");
    }
    let pad = |n: usize| format!("{:<n$}", r#"{"cpu_pct":50}"#);
    assert!(parse_body(1, &pad(512)).is_ok());
    assert_eq!(parse_body(1, &pad(513)), Err("toolarge"));
}

#[test]
fn cpu_window_math() {
    assert_eq!(window_tsc(2_000_000_000), 200_000_000);
    assert_eq!(cpu_budget(1000, 0), None);
    assert_eq!(cpu_budget(1000, 9), None);
    assert_eq!(cpu_budget(1000, 10), Some(100));
    assert_eq!(cpu_budget(1000, 50), Some(500));
    assert_eq!(cpu_budget(1000, 100), Some(1000));
    let w = CpuWindow { start: 1000, used: 300 };
    assert_eq!(w.charge(1500, 100, 1000), CpuWindow { start: 1000, used: 400 });
    assert_eq!(w.charge(2050, 100, 1000), CpuWindow { start: 2000, used: 50 });
    assert_eq!(w.roll(7200, 1000), CpuWindow { start: 7000, used: 0 });
    assert_eq!(CpuWindow::default().charge(5000, 20, 1000), CpuWindow { start: 4980, used: 20 });
}

#[test]
fn cpu_cap_throttles_each_vcpu_until_the_window_ends() {
    let _rig = Rig::new();
    put(GuestQuota { cpu_pct: 30, ..q(7) }).unwrap();
    on_launch(1, 7, 2048 << 20);
    assert!(needs_tick(1) && any_cpu_cap());
    let (u0, u1) = (slot::unit(1, 0), slot::unit(1, 1));
    cpu_enter(u0, T0);
    cpu_enter(u1, T0);
    cpu_charge(u0, T0 + 20 * MS, false);
    assert!(!cpu_throttled(u0, T0 + 20 * MS));
    cpu_charge(u0, T0 + 30 * MS, false);
    cpu_charge(u1, T0 + 10 * MS, true);
    assert!(cpu_throttled(u0, T0 + 30 * MS));
    assert!(cpu_throttled(u0, T0 + 60 * MS));
    assert!(cpu_held(u0, T0 + 99 * MS));
    assert!(!cpu_throttled(u1, T0 + 30 * MS), "budgets are per vCPU");
    let m = live(1);
    assert_eq!(m.get("cpu_throttle_events"), 1);
    assert_eq!(m.get("cpu_throttled_ms"), 70);
    assert_eq!(m.get("run_ms"), 40);

    cpu_charge(u0, T0 + 30 * MS, true);
    assert!(!cpu_throttled(u0, T0 + 100 * MS));
    cpu_enter(u0, T0 + 100 * MS);
    cpu_charge(u0, T0 + 131 * MS, false);
    assert!(cpu_throttled(u0, T0 + 131 * MS));
    assert_eq!(live(1).get("cpu_throttle_events"), 2);
    // Raising the cap live releases the vCPU.
    put(GuestQuota { cpu_pct: 80, ..q(7) }).unwrap();
    assert!(!cpu_throttled(u0, T0 + 132 * MS));
    // A full share never throttles.
    put(GuestQuota { cpu_pct: 100, ..q(7) }).unwrap();
    for i in 1..=300 {
        let t = T0 + 131 * MS + i * MS;
        cpu_charge(u0, t, false);
        assert!(!cpu_throttled(u0, t));
    }
}

#[test]
fn bucket_refills_and_carries_debt() {
    let hz = 1_000_000_000;
    let b = Bucket::new(1000, 100, 1, hz);
    assert_eq!(b.tokens(0, T0), 100);
    let mut tat = 0;
    for _ in 0..100 {
        assert!(b.ready(tat, T0));
        tat = b.charge(tat, T0, 1);
    }
    assert!(!b.ready(tat, T0));
    assert_eq!(b.tokens(tat, T0 + 10 * MS), 10);
    assert_eq!(b.tokens(tat, T0 + 5000 * MS), 100, "refill stops at the burst");
    let big = b.charge(0, T0, 5000);
    assert!(!b.ready(big, T0 + 4000 * MS));
    assert!(b.ready(big, T0 + 5000 * MS));
}

#[test]
fn disk_limits_pace_and_meter() {
    let _rig = Rig::new();
    on_launch(0, 7, 2048 << 20);
    assert!(disk_admit(Q_VIRTIO, false, 4096) && disk_admit(Q_VIRTIO, true, 512));
    let m = live(0);
    assert_eq!((m.get("disk_rd_ops"), m.get("disk_rd_bytes")), (1, 4096));
    assert_eq!((m.get("disk_wr_ops"), m.get("disk_wr_bytes")), (1, 512));
    assert!(!needs_tick(0));

    // 100 IOPS for two seconds of 1 ms ticks.
    put(GuestQuota { disk_iops: 100, ..q(7) }).unwrap();
    let mut done = 0;
    for _ in 0..2000 {
        take_deferred(Q_VIRTIO);
        while disk_admit(Q_VIRTIO, false, 512) {
            done += 1;
        }
        advance_ms_for_test(1);
    }
    assert!((200..=212).contains(&done), "{done}");
    assert!(live(0).get("disk_throttled") >= 190);

    // 10 MiB/s in 64 KiB requests.
    put(GuestQuota { disk_mbps: 10, ..q(7) }).unwrap();
    assert!(disk_wake(0), "a changed limit releases the queue");
    let mut bytes = 0u64;
    for _ in 0..2000 {
        take_deferred(Q_VIRTIO);
        while disk_admit(Q_VIRTIO, true, 65536) {
            bytes += 65536;
        }
        advance_ms_for_test(1);
    }
    assert!((20 << 20..=(21 << 20) + 65536).contains(&bytes), "{bytes}");

    // Both limits: the tighter one wins, and queues are tracked apart.
    put(GuestQuota { disk_iops: 10, disk_mbps: 2000, ..q(7) }).unwrap();
    take_deferred(Q_VIRTIO);
    assert!(disk_admit(q_nvme(1), false, 512));
    assert!(!disk_admit(q_nvme(1), false, 512));
    assert!(!disk_admit(q_nvme(2), false, 512));
    assert_eq!(take_deferred(Q_NVME_ALL), 0);
    drop_deferred(q_nvme(2));
    advance_ms_for_test(100);
    assert_eq!(take_deferred(Q_VIRTIO), 0);
    assert_eq!(take_deferred(Q_NVME_ALL), q_nvme(1));
    assert!(!disk_wake(0));
}

#[test]
fn net_limit_polices_both_directions() {
    let _rig = Rig::new();
    on_launch(0, 7, 2048 << 20);
    assert!(net_admit(true, 100) && net_admit(false, 200));
    let m = live(0);
    assert_eq!((m.get("net_tx_pkts"), m.get("net_tx_bytes")), (1, 100));
    assert_eq!((m.get("net_rx_pkts"), m.get("net_rx_bytes")), (1, 200));

    put(GuestQuota { net_mbps: 8, ..q(7) }).unwrap(); // 1,000,000 B/s, 200 kB burst
    let mut passed = 0u64;
    for i in 0..4000u64 {
        if net_admit(i % 2 == 0, 1000) {
            passed += 1000;
        }
        TEST_NOW.fetch_add(MS / 2, Ordering::Relaxed);
    }
    assert!((2_190_000..=2_210_000).contains(&passed), "{passed}");
    assert_eq!(live(0).get("net_throttled"), 4000 - passed / 1000);
    put(q(7)).unwrap();
    assert!(net_admit(true, 1500));
}

#[test]
fn totals_survive_stop_and_start() {
    let _rig = Rig::new();
    on_launch(0, 7, 4096 << 20);
    cpu_enter(0, T0);
    cpu_charge(0, T0 + 500 * MS, true);
    disk_admit(Q_VIRTIO, false, 4096);
    advance_ms_for_test(1500);
    let m = live(0);
    assert_eq!((m.get("run_ms"), m.get("uptime_s"), m.get("ram_mib"), m.get("gib_ms")), (500, 1, 4096, 6000));
    assert_eq!(total(7), m);
    // A reboot in place keeps the live counters.
    on_launch(0, 7, 4096 << 20);
    assert_eq!(live(0), m);
    clear_slot(0);
    assert_eq!(live(0), Meter::default());
    assert_eq!(total(7), m);

    advance_ms_for_test(10_000);
    on_launch(2, 7, 2048 << 20);
    slot::with_slot(2, || disk_admit(Q_VIRTIO, false, 512));
    advance_ms_for_test(500);
    let t = total(7);
    assert_eq!(live(2).get("disk_rd_ops"), 1);
    assert_eq!((t.get("disk_rd_ops"), t.get("disk_rd_bytes")), (2, 4608));
    assert_eq!((t.get("uptime_s"), t.get("gib_ms"), t.get("ram_mib")), (2, 7000, 2048));
    clear_slot(2);
    assert_eq!(total(7), t);
    assert_eq!(host_uptime_s(), 12);
    forget(7);
    assert_eq!(total(7), Meter::default());
}

#[test]
fn rest_saves_refuses_and_clears() {
    let _rig = Rig::new();
    let off = disk_store::carve(10240).unwrap().spare_off;
    let path = format!("/perc/quota/{off}");
    for m in [RestMethod::Post, RestMethod::Delete] {
        assert_eq!(guest_catalog_rest_with_body(m, &path, false, "{}"), GuestCatalogHttp::Unauthorized);
    }
    assert_eq!(guest_catalog_rest_with_body(RestMethod::Get, &path, true, ""), GuestCatalogHttp::BadMethod);
    refused(call(RestMethod::Post, "/perc/quota/x", "{}"), 400, "badoff");
    refused(post(off + 512, r#"{"cpu_pct":50}"#), 409, "nodisk");
    refused(post(off, "nope"), 400, "badjson");
    refused(post(off, r#"{"cpu_pct":5}"#), 400, "cpu_pct");
    assert!(!call(RestMethod::Get, "/perc/guests", "").1.contains("\"quota\""));

    let (st, body) = post(off, r#"{"cpu_pct":50,"net_mbps":100}"#);
    assert_eq!(st, 200, "{body}");
    assert_eq!(
        body,
        format!("{{\"ok\":true,\"off\":{off},\"live\":false,\"quota\":{{\"cpu_pct\":50,\"disk_iops\":0,\"disk_mbps\":0,\"net_mbps\":100,\"ram_cap_mib\":0}}}}")
    );
    assert!(copy_dirty().is_some());
    assert!(call(RestMethod::Get, "/perc/guests", "").1.contains(",\"quota\":{\"cpu_pct\":50,\"net_mbps\":100},"));
    assert_eq!(post(0, r#"{"disk_iops":500}"#).0, 200);

    disk_store::set_template(off, true).unwrap();
    refused(post(off, r#"{"cpu_pct":50}"#), 409, "template");
    refused(del(off), 409, "template");
    disk_store::set_template(off, false).unwrap();

    let (dst, _) = disk_clone::start_clone(off, None).unwrap();
    refused(post(off, r#"{"cpu_pct":50}"#), 409, "cloning");
    refused(post(dst, r#"{"cpu_pct":50}"#), 409, "cloning");
    assert!(disk_clone::cancel_clone());

    assert_eq!(del(off).0, 200);
    assert!(get(off).is_unlimited());
    assert_eq!(del(off).0, 200, "clearing twice is fine");
    for i in 1..MAX_ROWS as u64 {
        put(max_quota(i)).unwrap();
    }
    refused(post(off, r#"{"cpu_pct":50}"#), 409, "quotafull");
}

#[test]
fn rest_applies_live_to_a_running_guest() {
    let _rig = Rig::new();
    let d = disk_store::carve(10240).unwrap();
    let off = d.spare_off;
    assert_eq!(post(off, r#"{"cpu_pct":40}"#).0, 200);
    run(1, off, d.disk_bytes, 2048);
    assert_eq!(slot_quota(1).cpu_pct, 40);
    let (st, body) = post(off, r#"{"cpu_pct":60,"disk_iops":200,"disk_mbps":20,"net_mbps":100,"ram_cap_mib":4096}"#);
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("\"live\":true"));
    assert_eq!(
        slot_quota(1),
        GuestQuota { spare_off: off, cpu_pct: 60, disk_iops: 200, disk_mbps: 20, net_mbps: 100, ram_cap_mib: 4096 }
    );
    assert!(slot_quota(0).is_unlimited());
    assert_eq!(del(off).0, 200);
    assert!(slot_quota(1).is_unlimited());
    assert_eq!(post(off, r#"{"net_mbps":5}"#).0, 200);
    stop(1);
    assert!(slot_quota(1).is_unlimited());
    assert_eq!(get(off).net_mbps, 5);
}

#[test]
fn ram_cap_gates_profiles_launches_and_live_changes() {
    let _rig = Rig::new();
    let d = disk_store::carve(10240).unwrap();
    let off = d.spare_off;
    guest_cpu::save_profile(off, 2, true, 8192).unwrap();
    assert_eq!(post(off, r#"{"ram_cap_mib":4096}"#).0, 200, "a stopped disk may be capped");
    assert!(guest_cpu::ram_refusal(off));
    assert_eq!(admit_ram(off, 4098), Err("ram_cap"));
    assert!(guest_cpu::save_profile(off, 2, true, 6144).is_err());
    assert_eq!(guest_cpu::ram_mib(off), 8192);
    refused(call(RestMethod::Post, &format!("/perc/guests/disk/{off}/start"), ""), 409, "ram_cap");
    assert_eq!(off, megaraid::PERC_IMAGE_BYTES);
    refused(call(RestMethod::Post, "/perc/guests/2/start", ""), 409, "ram_cap");
    {
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        crate::mgmt::iso_library::clear_library_for_test();
        let sector = [0x11u8; 512];
        crate::mgmt::iso_library::accept_upload(0, 1024, &sector, b"").unwrap();
        crate::mgmt::iso_library::accept_upload(512, 1024, &sector, b"").unwrap();
        let got = http(&format!("POST /perc/disks/{off}/install HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n"));
        assert!(got.starts_with("HTTP/1.1 409") && got.contains("ram_cap"), "{got}");
        // A stale ceiling on the offset a new Windows disk would take.
        let next = off + d.disk_bytes;
        put(GuestQuota { ram_cap_mib: 2048, ..q(next) }).unwrap();
        refused(call(RestMethod::Post, "/perc/guests/1/windows/10240/4096/2", ""), 409, "ram_cap");
        assert!(disk_store::disk_size(next).is_none());
        crate::mgmt::iso_library::clear_library_for_test();
    }
    guest_cpu::save_profile(off, 2, true, 4096).unwrap();
    assert!(!guest_cpu::ram_refusal(off));

    let (st, body) = call(RestMethod::Post, &format!("/perc/guests/disk/{off}/start"), "");
    assert_eq!(st, 200, "{body}");
    // Accepted and not launched yet.
    refused(post(off, r#"{"ram_cap_mib":2048}"#), 409, "ram_exceeds_cap");
    slot::set_on(0, true);
    arm_for_launch(0, 4096 << 20);
    refused(post(off, r#"{"ram_cap_mib":4000}"#), 409, "ram_exceeds_cap");
    assert_eq!(slot_quota(0).ram_cap_mib, 4096);
    assert_eq!(post(off, r#"{"ram_cap_mib":8192}"#).0, 200);
    assert_eq!(slot_quota(0).ram_cap_mib, 8192);
    stop(0);
}

#[test]
fn delete_and_clone_drop_stale_quotas() {
    let _rig = Rig::new();
    let d = disk_store::carve(10240).unwrap();
    let off = d.spare_off;
    guest_cpu::save_profile(off, 2, true, 8192).unwrap();
    put(max_quota(off)).unwrap();
    let stale = off + d.disk_bytes;
    put(GuestQuota { ram_cap_mib: 2048, ..q(stale) }).unwrap();
    let (dst, _) = disk_clone::start_clone(off, None).unwrap();
    assert_eq!(dst, stale);
    assert!(get(dst).is_unlimited());
    assert_eq!(guest_cpu::ram_mib(dst), 8192);
    assert!(disk_clone::cancel_clone());

    ack_dirty(copy_dirty().unwrap().0);
    disk_store::delete_disk(off).unwrap();
    assert!(get(off).is_unlimited());
    assert!(copy_dirty().is_some(), "delete stages the sector");
}

#[test]
fn metering_reports_live_and_total() {
    let _rig = Rig::new();
    let d = disk_store::carve(10240).unwrap();
    let off = d.spare_off;
    note_host_boot();
    put(GuestQuota { cpu_pct: 50, ..q(off) }).unwrap();
    on_launch(0, 0, 2048 << 20);
    advance_ms_for_test(2000);
    clear_slot(0);
    run(1, off, d.disk_bytes, 4096);
    slot::with_slot(1, || net_admit(true, 300));
    advance_ms_for_test(3000);
    let body = metering();
    assert!(body.starts_with("{\"ok\":true,\"host_uptime_s\":5,\"guests\":[{\"off\":0,\"running\":false,\"slot\":null,"), "{body}");
    assert!(body.contains(&format!("{{\"off\":{off},\"running\":true,\"slot\":1,\"quota\":{{\"cpu_pct\":50,")), "{body}");
    assert!(body.contains("\"live\":null,\"total\":{\"run_ms\":0,\"uptime_s\":2,\"ram_mib\":2048,\"gib_ms\":4000,"), "{body}");
    assert!(body.contains("\"live\":{\"run_ms\":0,\"uptime_s\":3,\"ram_mib\":4096,\"gib_ms\":12000,"), "{body}");
    let totals = body.split("\"totals\":").nth(1).unwrap();
    assert!(totals.starts_with("{\"run_ms\":0,\"uptime_s\":5,\"ram_mib\":4096,\"gib_ms\":16000,"), "{totals}");
    assert!(totals.contains("\"net_tx_bytes\":300,"), "{totals}");
    for k in COUNTER_KEYS {
        assert_eq!(body.matches(&format!("\"{k}\":")).count(), 4, "{k}");
    }
    assert_eq!(metering_json(&[0], &mut [0u8; 64]), 0);
}

#[test]
fn metering_worst_case_fits() {
    let _rig = Rig::new();
    let mut offs = vec![0u64];
    for _ in 0..16 {
        offs.push(disk_store::carve(64).unwrap().spare_off);
    }
    for (i, &off) in offs.iter().enumerate() {
        if i < MAX_ROWS {
            put(max_quota(off)).unwrap();
        }
        if i < MAX_GUESTS {
            on_launch(i, off, 16384 << 20);
        }
        fill_for_test(off, u64::MAX);
    }
    let mut b = vec![0u8; METERING_BODY_CAP];
    let n = metering_json(&offs, &mut b);
    assert!(n > 0);
    println!("b18 worst-case metering bytes: {n} of {METERING_BODY_CAP}");
    assert!(n + 4096 < METERING_BODY_CAP, "metering headroom {n}");
    let got = http("GET /perc/metering HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n");
    let (head, body) = got.split_once("\r\n\r\n").unwrap();
    assert!(head.contains(&format!("Content-Length: {n}\r\n")), "{head}");
    assert_eq!(body.as_bytes(), &b[..n]);
}

#[test]
fn routes_pass_through_http_with_auth() {
    let _rig = Rig::new();
    for line in ["GET /perc/metering", "POST /perc/quota/0", "DELETE /perc/quota/0"] {
        assert!(http(&format!("{line} HTTP/1.1\r\n\r\n")).starts_with("HTTP/1.1 401"), "{line}");
    }
    let auth = "Authorization: Bearer raynu-v-bringup\r\n";
    assert!(http(&format!("POST /perc/metering HTTP/1.1\r\n{auth}\r\n")).starts_with("HTTP/1.1 400"));
    let body = r#"{"cpu_pct":50}"#;
    let got = http(&format!("POST /perc/quota/0 HTTP/1.1\r\n{auth}Content-Length: {}\r\n\r\n{body}", body.len()));
    assert!(got.starts_with("HTTP/1.1 200") && got.contains("\"cpu_pct\":50"), "{got}");
    let got = http(&format!("GET /perc/metering HTTP/1.1\r\n{auth}\r\n"));
    assert!(got.starts_with("HTTP/1.1 200") && got.contains("\"quota\":{\"cpu_pct\":50"), "{got}");
    let got = http(&format!("DELETE /perc/quota/0 HTTP/1.1\r\n{auth}\r\n"));
    assert!(got.starts_with("HTTP/1.1 200") && got.contains("\"cpu_pct\":0"), "{got}");
}

#[test]
fn audit_lines_name_the_limits() {
    let mut b = [0u8; 192];
    let n = format_audit(u64::MAX, &q(0), &max_quota(u64::MAX), &mut b);
    assert_eq!(
        core::str::from_utf8(&b[..n]).unwrap(),
        "RAYNU-V-AUDIT: GuestQuotaSaved off=18446744073709551615 cpu_pct=100 disk_iops=100000 disk_mbps=2000 net_mbps=10000 ram_cap_mib=16384"
    );
    let n = format_audit(0, &max_quota(0), &q(0), &mut b);
    assert!(core::str::from_utf8(&b[..n]).unwrap().starts_with("RAYNU-V-AUDIT: GuestQuotaCleared off=0 cpu_pct=100"));
}

#[test]
fn deferral_covers_datastore_hosts_without_the_window() {
    let _rig = Rig::new();
    megaraid::set_perc_image_boot_latched_for_test(false);
    assert!(disk_store::attached());
    assert!(product_disk());
    assert!(defer_allowed(true, false, product_disk()));
    assert!(!defer_allowed(false, false, true), "before handoff");
    assert!(!defer_allowed(true, true, true), "firmware");
    assert!(!defer_allowed(true, false, false));

    // The real gate meters and never defers outside a running OS.
    arm_for_test(0, GuestQuota { disk_iops: 10, ..q(7) });
    TEST_REAL_GATE.store(true, Ordering::Relaxed);
    assert!(!may_defer());
    assert!(disk_admit(Q_VIRTIO, false, 512) && disk_admit(Q_VIRTIO, false, 512));
    assert_eq!(live(0).get("disk_rd_ops"), 2);
    assert!(!needs_tick(0));

    // Whatever may be deferred is re-drained on both inject paths.
    let inject = include_str!("../vmx/guest_uefi/inject.rs");
    let unarmed = inject
        .split_once("if !crate::devices::ide_cdrom::product_iso_window_armed() {")
        .unwrap()
        .1
        .split_once("return;")
        .unwrap()
        .0;
    assert!(unarmed.contains("guest_nvme::redrain_deferred("));
    assert!(unarmed.contains("guest_virtio_blk::redrain_deferred("));
}

#[test]
fn pending_start_checks_armed_ram_for_linux_too() {
    let _rig = Rig::new();
    let d = disk_store::carve(10240).unwrap();
    let off = d.spare_off;
    guest_cpu::save_profile(off, 2, false, 8192).unwrap();
    let (st, body) = call(RestMethod::Post, &format!("/perc/guests/disk/{off}/start"), "");
    assert_eq!(st, 200, "{body}");
    let s = crate::mgmt::guest_slots::slot_of_row(off).unwrap();
    assert!(!slot::with_slot(s, guest_cpu::armed_windows));
    assert_eq!(slot::with_slot(s, guest_cpu::armed_ram_mib), 8192);
    refused(post(off, r#"{"ram_cap_mib":4096}"#), 409, "ram_exceeds_cap");
    assert!(get(off).is_unlimited());
    assert_eq!(post(off, r#"{"ram_cap_mib":8192}"#).0, 200);
}
