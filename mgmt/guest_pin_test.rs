use super::*;
use crate::mgmt::api::RestMethod;
use crate::mgmt::disk_store;
use crate::mgmt::guest_catalog::{guest_catalog_rest_with_body, GuestCatalogHttp};
use crate::mgmt::megaraid::{self, IRON_LD1_BYTES};
use crate::mgmt::perc_boot_choice::{apply_tail_boot_at, clear_perc_spa_choice_for_test};

const GIB: u64 = 1 << 30;
pub(crate) const NODE0_HPA: u64 = 8 * GIB;
pub(crate) const NODE1_HPA: u64 = 40 * GIB;

/// Two-node SRAT: 32 GiB at 4 GiB on node 0, 32 GiB at 36 GiB on node 1.
pub(crate) fn two_node_srat() -> hw_topo::HwTopology {
    let mut t = hw_topo::HwTopology::empty();
    t.srat_ok = true;
    t.numa_count = 2;
    for i in 0..2 {
        t.numa[i] = hw_topo::NumaDomain { domain_id: i as u32, cpu_count: 16, ram_mib: 32768 };
        t.mem[i] = hw_topo::MemRange { base: (4 + 32 * i as u64) * GIB, len: 32 * GIB, domain: i as u32 };
    }
    t.mem_count = 2;
    t.slit_ok = true;
    t.slit_n = 2;
    t.slit[0][..2].copy_from_slice(&[10, 21]);
    t.slit[1][..2].copy_from_slice(&[21, 10]);
    t
}

struct Rig(hw_topo::HwTopology);

impl Rig {
    fn new() -> Self {
        let prev = hw_topo::with_topo(|t| *t);
        quiesce();
        hw_topo::install_for_test(two_node_srat());
        host_smp::set_two_node_topo_for_test(16, true);
        megaraid::set_perc_image_boot_latched_for_test(true);
        disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        Rig(prev)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        quiesce();
        megaraid::set_perc_image_boot_latched_for_test(false);
        host_smp::reset_topo_for_test();
        hw_topo::install_for_test(self.0);
    }
}

fn quiesce() {
    for s in 0..MAX_GUESTS {
        host_smp::clear_slot_units(s);
        slot::set_on(s, false);
    }
    crate::mgmt::guest_pause::reset_for_test();
    clear_perc_spa_choice_for_test();
    crate::mgmt::disk_clone::reset_for_test();
    disk_store::reset_for_test();
    reset_for_test();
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
    call(RestMethod::Post, &format!("/perc/pin/{off}"), body)
}

fn refused(got: (u16, String), status: u16, why: &str) {
    assert_eq!(got, (status, format!("{{\"ok\":false,\"reason\":\"{why}\"}}")));
}

fn compact(mode: PinMode) -> String {
    let mut s = String::new();
    mode.write_compact(&mut s);
    s
}

#[test]
fn pin_lba_sits_below_the_seeds_and_overlaps_nothing() {
    use crate::mgmt::cloud_init::{seed_lba, SEED_TOTAL_SECTORS};
    for bytes in [IRON_LD1_BYTES, megaraid::DATASTORE_MIN_BYTES] {
        let lba = pin_lba(bytes).unwrap();
        let seed = seed_lba(bytes).unwrap();
        assert_eq!(lba, seed - 1);
        let last = megaraid::spare_last_lba(bytes).unwrap();
        assert!(lba > 0 && lba >= last + 1 - megaraid::HIGH_META_RESERVE / 512);
        let spans = [
            (seed, SEED_TOTAL_SECTORS as u64),
            (crate::mgmt::port_roles::port_roles_lba(bytes).unwrap(), 1),
            (megaraid::idrac_cfg_lba(bytes).unwrap(), 1),
            (megaraid::iso_meta_lba(bytes).unwrap(), 1),
            (megaraid::disk_table_lba(bytes).unwrap(), 1),
            (crate::mgmt::guest_cpu::cpu_lba(bytes).unwrap(), 1),
            (crate::mgmt::host_cert::cert_lba(bytes).unwrap(), crate::mgmt::host_cert::WINDOW),
            (crate::mgmt::operator::operator_lba(bytes).unwrap(), 1),
            (crate::mgmt::host_addr::addr_lba(bytes).unwrap(), 1),
            (crate::mgmt::guest_autostart::autostart_lba(bytes).unwrap(), 1),
            (megaraid::audit_image_lba(bytes).unwrap(), 16),
            (crate::mgmt::guest_nic::catalog_lba(bytes).unwrap(), 1),
            (crate::mgmt::guest_quota::quota_lba(bytes).unwrap(), 1),
            (crate::mgmt::guest_snap::snap_lba(bytes).unwrap(), 1),
            (crate::mgmt::guest_name::name_lba(bytes).unwrap(), 1),
            (crate::mgmt::backup::backup_lba(bytes).unwrap(), 1),
            (crate::mgmt::nfs_store::nfs_lba(bytes).unwrap(), 1),
            (crate::mgmt::iscsi_store::iscsi_lba(bytes).unwrap(), 1),
            (last, 1),
        ];
        for (start, len) in spans {
            assert!(!(start..start + len).contains(&lba), "overlap with {start}");
        }
        assert_eq!(crate::mgmt::guest_snap::snap_lba(bytes), Some(seed - 3));
        let map = crate::mgmt::fw_update::fw_map(bytes).unwrap();
        assert!(map.header_lba < lba && map.slot_lba[1] < lba);
    }
    assert_eq!(pin_lba(0), None);
    assert_eq!(pin_lba(IRON_LD1_BYTES + 1), None);
}

#[test]
fn sector_round_trips_and_rejects_damage() {
    let mut rows = [(0u64, PinMode::Auto); MAX_ROWS];
    for (i, r) in rows.iter_mut().enumerate() {
        let mode = if i % 2 == 0 { PinMode::Numa(1) } else { PinMode::Cores(0x0300) };
        *r = ((i as u64) << 30, mode);
    }
    let mut buf = [0u8; 512];
    assert!(encode(&rows, &mut buf));
    assert_eq!(decode(&buf), Some((rows, MAX_ROWS)));

    for at in [0, 8, 9, 20, CHECK_OFF] {
        let mut bad = buf;
        bad[at] ^= 0x40;
        assert!(decode(&bad).is_none(), "byte {at}");
    }
    assert!(decode(&buf[..100]).is_none());
    let reseal = |b: &mut [u8; 512]| {
        let sum = checksum(&b[..CHECK_OFF]);
        b[CHECK_OFF..].copy_from_slice(&sum.to_le_bytes());
    };
    let mut dup = buf;
    dup[HEADER + REC..HEADER + REC + 8].fill(0);
    reseal(&mut dup);
    assert!(decode(&dup).is_none());
    let mut mode = buf;
    mode[HEADER + 8] = 9;
    reseal(&mut mode);
    assert!(decode(&mode).is_none());
    let mut count = buf;
    count[9] = 17;
    reseal(&mut count);
    assert!(decode(&count).is_none());

    assert!(!encode(&[(1, PinMode::Auto)], &mut buf));
    assert!(!encode(&[(1, PinMode::Cores(0))], &mut buf));
    assert!(!encode(&[(1, PinMode::Numa(0)), (1, PinMode::Numa(1))], &mut buf));
}

#[test]
fn saved_rows_survive_a_reboot_and_fill_at_sixteen() {
    let _rig = Rig::new();
    assert_eq!(get(5), PinMode::Auto);
    assert!(copy_dirty().is_none());
    for i in 0..MAX_ROWS as u64 {
        assert_eq!(put(i, PinMode::Numa(1)), Ok(PinMode::Auto));
    }
    assert_eq!(put(99, PinMode::Numa(0)), Err("pinfull"));
    assert_eq!(put(3, PinMode::Cores(0x0c)), Ok(PinMode::Numa(1)));
    let (gen, sector) = copy_dirty().unwrap();
    ack_dirty(gen.wrapping_sub(1));
    assert!(copy_dirty().is_some());
    ack_dirty(gen);
    assert!(copy_dirty().is_none());
    reset_for_test();
    assert_eq!(restore(&sector), MAX_ROWS);
    assert_eq!(get(3), PinMode::Cores(0x0c));
    assert_eq!(remove(3), Some(PinMode::Cores(0x0c)));
    assert_eq!(remove(3), None);
    assert_eq!(get(4), PinMode::Numa(1));
}

#[test]
fn body_parser_is_strict() {
    let _rig = Rig::new();
    assert_eq!(parse_body(r#"{"mode":"auto"}"#), Ok(PinMode::Auto));
    assert_eq!(parse_body(" { \"node\": 1, \"mode\": \"numa\" } "), Ok(PinMode::Numa(1)));
    assert_eq!(parse_body(r#"{"mode":"cores","cores":[2, 3]}"#), Ok(PinMode::Cores(0x000c)));
    assert_eq!(parse_body(r#"{"mode":"numa","node":99999999999}"#), Err("badnode"));
    assert_eq!(parse_body(r#"{"mode":"cores","cores":[16]}"#), Err("offline"));
    assert_eq!(parse_body(r#"{"mode":"numa"}"#), Err("badmode"));
    assert_eq!(parse_body(r#"{"mode":"auto","node":0}"#), Err("badmode"));
    assert_eq!(parse_body(r#"{"mode":"fast"}"#), Err("badmode"));
    for bad in [
        "",
        "[]",
        r#"{"mode":"auto""#,
        r#"{"mode":"auto"}x"#,
        r#"{"mode":"auto","mode":"auto"}"#,
        r#"{"mode":"numa","node":-1}"#,
        r#"{"mode":"cores","cores":[1,]}"#,
        r#"{"other":1}"#,
    ] {
        assert_eq!(parse_body(bad), Err("badjson"), "{bad}");
    }
    assert_eq!(compact(PinMode::Auto), "auto");
    assert_eq!(compact(PinMode::Numa(0)), "numa:0");
    assert_eq!(compact(PinMode::Cores(0x0300)), "cores:8,9");
}

#[test]
fn arming_publishes_policy_and_ram_node() {
    let _rig = Rig::new();
    on_accepted_start(1, 7, NODE1_HPA);
    let p = slot_policy(1);
    assert_eq!((p.mask, p.pref_numa, p.ram_numa, p.mode), (None, Some(1), Some(1), "auto"));
    put(7, PinMode::Numa(0)).unwrap();
    on_accepted_start(1, 7, NODE1_HPA);
    let p = slot_policy(1);
    assert_eq!((p.mask, p.pref_numa, p.ram_numa, p.mode), (Some(0x00ff), Some(0), Some(1), "numa"));
    put(7, PinMode::Cores(0x0300)).unwrap();
    on_accepted_start(1, 7, 0);
    let p = slot_policy(1);
    assert_eq!((p.mask, p.ram_numa, p.mode), (Some(0x0300), None, "cores"));
    // A later boot with fewer cores cannot honor the pin.
    host_smp::set_cores_online_for_test(4);
    on_accepted_start(1, 7, NODE0_HPA);
    assert_eq!(slot_policy(1).mask, None);
    assert_eq!(slot_policy(1).mode, "auto");
    clear_slot(1);
    assert_eq!(slot_policy(1).ram_numa, None);

    let samples = [NODE0_HPA, NODE1_HPA, NODE1_HPA + GIB, 0];
    assert_eq!(dominant_ram_hpa(samples.into_iter(), 5), NODE1_HPA);
    assert_eq!(dominant_ram_hpa([1u64].into_iter(), 5), 5);
}

#[test]
fn rest_saves_refuses_and_resets() {
    let _rig = Rig::new();
    let d = disk_store::carve(10240).unwrap();
    let off = d.spare_off;
    let path = format!("/perc/pin/{off}");
    assert_eq!(
        guest_catalog_rest_with_body(RestMethod::Post, &path, false, "{}"),
        GuestCatalogHttp::Unauthorized
    );
    assert_eq!(
        guest_catalog_rest_with_body(RestMethod::Get, &path, true, ""),
        GuestCatalogHttp::BadMethod
    );
    refused(call(RestMethod::Post, "/perc/pin/x", "{}"), 400, "badoff");
    refused(post(off + 512, r#"{"mode":"auto"}"#), 409, "nodisk");
    refused(post(off, "nope"), 400, "badjson");
    refused(post(off, r#"{"mode":"numa","node":2}"#), 400, "badnode");
    refused(post(off, r#"{"mode":"cores","cores":[]}"#), 400, "nocores");
    refused(post(off, r#"{"mode":"cores","cores":[3,15]}"#), 400, "watchdog");
    refused(post(off, r#"{"mode":"cores","cores":[20]}"#), 400, "offline");
    host_smp::set_cores_online_for_test(9);
    refused(post(off, r#"{"mode":"cores","cores":[10]}"#), 400, "offline");
    refused(post(off, r#"{"mode":"numa","node":1}"#), 400, "emptynode");
    host_smp::set_cores_online_for_test(16);
    assert_eq!(get(off), PinMode::Auto);

    let (st, body) = post(off, r#"{"mode":"cores","cores":[8,9]}"#);
    assert_eq!(st, 200, "{body}");
    assert_eq!(body, format!("{{\"ok\":true,\"off\":{off},\"pin\":\"cores:8,9\"}}"));
    assert!(copy_dirty().is_some());
    assert!(call(RestMethod::Get, "/perc/guests", "").1.contains("\"pin\":\"cores:8,9\""));
    assert_eq!(post(0, r#"{"mode":"numa","node":1}"#).0, 200);
    assert_eq!(get(0), PinMode::Numa(1));

    slot::with_slot(1, || apply_tail_boot_at(true, IRON_LD1_BYTES, off, d.disk_bytes));
    slot::set_on(1, true);
    arm_for_launch(1, NODE0_HPA);
    assert_eq!(slot_policy(1).mask, Some(0x0300));
    slot::set_vcpu_up(1, 1, true);
    host_smp::assign_unit(slot::unit(1, 0), 8);
    host_smp::assign_unit(slot::unit(1, 1), 9);
    let list = call(RestMethod::Get, "/perc/guests", "").1;
    assert!(list.contains("\"placement\":{\"ram_numa\":0,\"cores\":[8,9]}"), "{list}");
    refused(post(off, r#"{"mode":"auto"}"#), 409, "running");
    crate::mgmt::guest_pause::request_pause(1, true).unwrap();
    assert!(crate::mgmt::guest_pause::frozen(1));
    refused(call(RestMethod::Delete, &path, ""), 409, "running");
    crate::mgmt::guest_pause::reset_for_test();
    host_smp::clear_slot_units(1);
    slot::set_on(1, false);
    clear_perc_spa_choice_for_test();

    disk_store::set_template(off, true).unwrap();
    refused(post(off, r#"{"mode":"auto"}"#), 409, "template");
    disk_store::set_template(off, false).unwrap();

    let (dst, _) = crate::mgmt::disk_clone::start_clone(off, None).unwrap();
    assert_eq!(get(dst), PinMode::Auto, "a clone does not inherit a pin");
    refused(post(off, r#"{"mode":"auto"}"#), 409, "cloning");
    refused(post(dst, r#"{"mode":"auto"}"#), 409, "cloning");
    assert!(crate::mgmt::disk_clone::cancel_clone());

    let (st, body) = call(RestMethod::Delete, &path, "");
    assert_eq!(st, 200);
    assert!(body.contains("\"pin\":\"auto\""), "{body}");
    assert_eq!(get(off), PinMode::Auto);

    assert_eq!(post(off, r#"{"mode":"numa","node":0}"#).0, 200);
    let (gen, _) = copy_dirty().unwrap();
    ack_dirty(gen);
    disk_store::delete_disk(off).unwrap();
    assert_eq!(get(off), PinMode::Auto);
    assert!(copy_dirty().is_some(), "delete stages the sector");
}

#[test]
fn topology_reports_nodes_cores_and_units() {
    let _rig = Rig::new();
    assert_eq!(
        guest_catalog_rest_with_body(RestMethod::Get, TOPOLOGY_PATH, false, ""),
        GuestCatalogHttp::Unauthorized
    );
    let d = disk_store::carve(10240).unwrap();
    put(d.spare_off, PinMode::Numa(1)).unwrap();
    slot::with_slot(2, || apply_tail_boot_at(true, IRON_LD1_BYTES, d.spare_off, d.disk_bytes));
    slot::set_on(2, true);
    arm_for_launch(2, NODE1_HPA);
    host_smp::assign_unit(slot::unit(2, 0), 9);
    let (st, body) = call(RestMethod::Get, TOPOLOGY_PATH, "");
    assert_eq!(st, 200);
    assert!(body.contains("{\"id\":0,\"ram_mib\":32768,\"cpus\":8,\"core_mask\":255,\"distances\":[10,21]}"), "{body}");
    assert!(body.contains("{\"id\":1,\"ram_mib\":32768,\"cpus\":8,\"core_mask\":32512,\"distances\":[21,10]}"), "{body}");
    assert!(body.contains("\"watchdog_core\":15"), "{body}");
    assert!(body.contains("{\"core\":15,\"apic_id\":94,\"package\":1,\"numa\":1,\"watchdog\":true,\"units\":[]}"), "{body}");
    assert!(
        body.contains(&format!("{{\"slot\":2,\"vcpu\":0,\"mode\":\"numa\",\"paused\":false,\"off\":{}}}", d.spare_off)),
        "{body}"
    );
    assert_eq!(body.matches("\"apic_id\"").count(), 16);
    assert_eq!(topology_json(&mut [0u8; 64]), 0);

    host_smp::reset_topo_for_test();
    let (_, one) = call(RestMethod::Get, TOPOLOGY_PATH, "");
    assert!(one.contains("\"watchdog_core\":null"), "{one}");
}

#[test]
fn routes_pass_through_http_with_auth() {
    let _rig = Rig::new();
    let http = |raw: &str| {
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
    };
    assert!(http("GET /perc/topology HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 401"));
    let auth = "Authorization: Bearer raynu-v-bringup\r\n";
    let got = http(&format!("GET /perc/topology HTTP/1.1\r\n{auth}\r\n"));
    assert!(got.starts_with("HTTP/1.1 200") && got.contains("\"watchdog_core\":15"), "{got}");
    let body = r#"{"mode":"numa","node":1}"#;
    let got = http(&format!("POST /perc/pin/0 HTTP/1.1\r\n{auth}Content-Length: {}\r\n\r\n{body}", body.len()));
    assert!(got.contains("\"pin\":\"numa:1\""), "{got}");
    let got = http(&format!("DELETE /perc/pin/0 HTTP/1.1\r\n{auth}\r\n"));
    assert!(got.contains("\"pin\":\"auto\""), "{got}");
}

#[test]
fn audit_line_names_old_and_new_policy() {
    let mut b = [0u8; 160];
    let n = format_audit(8192 << 20, PinMode::Auto, PinMode::Numa(1), &mut b);
    assert_eq!(&b[..n], b"RAYNU-V-AUDIT: GuestPinSaved off_mib=8192 prev=auto pin=numa:1");
    let n = format_audit(8192 << 20, PinMode::Cores(0x7fff), PinMode::Auto, &mut b);
    assert!(core::str::from_utf8(&b[..n]).unwrap().starts_with("RAYNU-V-AUDIT: GuestPinCleared"));
}
