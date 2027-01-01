use super::*;
use crate::mgmt::api::RestMethod;
use crate::mgmt::disk_store;
use crate::mgmt::guest_catalog::{guest_catalog_rest_with_body, GuestCatalogHttp};
use crate::mgmt::megaraid::{self, HIGH_META_RESERVE, IRON_LD1_BYTES, LAB_SPARE_BYTES};

const GIB: u64 = 1 << 30;

struct Rig;

impl Rig {
    fn new() -> Self {
        quiesce();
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
    crate::mgmt::guest_pause::reset_for_test();
    crate::mgmt::perc_boot_choice::clear_perc_spa_choice_for_test();
    crate::mgmt::disk_clone::reset_for_test();
    disk_store::reset_for_test();
    reset_for_test();
}

fn call(method: RestMethod, path: &str, authed: bool, body: &str) -> (u16, String) {
    match guest_catalog_rest_with_body(method, path, authed, body) {
        GuestCatalogHttp::Ready {
            status, body, len, ..
        } => (status, String::from_utf8(body[..len].to_vec()).unwrap()),
        GuestCatalogHttp::Unauthorized => (401, String::from("unauthorized")),
        GuestCatalogHttp::BadMethod => (400, String::from("bad request")),
        other => panic!("{other:?}"),
    }
}

fn post(body: &str) -> (u16, String) {
    call(RestMethod::Post, NAME_PATH, true, body)
}

fn refused(got: (u16, String), status: u16, why: &str) {
    assert_eq!(
        got,
        (status, format!("{{\"ok\":false,\"reason\":\"{why}\"}}"))
    );
}

fn row(off: u64, name: &str) -> NameRow {
    let packed = pack_name(name.as_bytes()).unwrap();
    NameRow {
        spare_off: off,
        len: name.len() as u8,
        name: packed,
    }
}

#[test]
fn name_lba_sits_four_below_the_seeds_and_overlaps_nothing() {
    use crate::mgmt::*;
    for bytes in [
        16 * GIB,
        16 * GIB + 512,
        LAB_SPARE_BYTES,
        IRON_LD1_BYTES,
        16 * 1024 * GIB,
    ] {
        let lba = name_lba(bytes).unwrap();
        let seed = cloud_init::seed_lba(bytes).unwrap();
        assert_eq!(lba, seed - 4);
        assert!(lba > 0);
        let last = megaraid::spare_last_lba(bytes).unwrap();
        assert!(lba >= last + 1 - HIGH_META_RESERVE / 512);
        let fw = fw_update::fw_map(bytes).unwrap();
        assert!(fw.header_lba < lba);
        let fw_len = fw_update::SLOT_BYTES as u64 / 512;
        let spans = [
            ("seed", seed, cloud_init::SEED_TOTAL_SECTORS as u64),
            ("pin", guest_pin::pin_lba(bytes).unwrap(), 1),
            ("quota", guest_quota::quota_lba(bytes).unwrap(), 1),
            ("snap", guest_snap::snap_lba(bytes).unwrap(), 1),
            ("backup", backup::backup_lba(bytes).unwrap(), 1),
            ("nfs", nfs_store::nfs_lba(bytes).unwrap(), 1),
            ("iscsi", iscsi_store::iscsi_lba(bytes).unwrap(), 1),
            ("ports", port_roles::port_roles_lba(bytes).unwrap(), 1),
            ("idrac", megaraid::idrac_cfg_lba(bytes).unwrap(), 1),
            ("iso", megaraid::iso_meta_lba(bytes).unwrap(), 1),
            ("disks", megaraid::disk_table_lba(bytes).unwrap(), 1),
            ("cpu", guest_cpu::cpu_lba(bytes).unwrap(), 1),
            (
                "cert",
                host_cert::cert_lba(bytes).unwrap(),
                host_cert::WINDOW,
            ),
            ("operator", operator::operator_lba(bytes).unwrap(), 1),
            ("addr", host_addr::addr_lba(bytes).unwrap(), 1),
            (
                "autostart",
                guest_autostart::autostart_lba(bytes).unwrap(),
                1,
            ),
            ("audit", megaraid::audit_image_lba(bytes).unwrap(), 16),
            ("nic", guest_nic::catalog_lba(bytes).unwrap(), 1),
            ("signature", last, 1),
            ("fw header", fw.header_lba, 1),
            ("fw slot 0", fw.slot_lba[0], fw_len),
            ("fw slot 1", fw.slot_lba[1], fw_len),
            (
                "datastore",
                0,
                megaraid::datastore_ceiling(bytes).unwrap() / 512,
            ),
        ];
        for (name, start, len) in spans {
            assert!(
                lba < start || lba >= start + len,
                "overlaps {name} at {bytes}"
            );
        }
        assert_eq!(guest_pin::pin_lba(bytes), Some(seed - 1));
        assert_eq!(guest_quota::quota_lba(bytes), Some(seed - 2));
        assert_eq!(guest_snap::snap_lba(bytes), Some(seed - 3));
    }
    assert_eq!(name_lba(0), None);
    assert_eq!(name_lba(8 * GIB), None);
    assert_eq!(name_lba(IRON_LD1_BYTES + 1), None);
}

#[test]
fn sector_round_trips_and_rejects_damage() {
    let mut rows = [NameRow::EMPTY; MAX_ROWS];
    for (i, r) in rows.iter_mut().enumerate() {
        *r = row(
            (i as u64) << 30,
            if i % 2 == 0 { "web-01" } else { "db primary" },
        );
    }
    let mut buf = [0u8; 512];
    assert!(encode(&rows, &mut buf));
    assert_eq!(&buf[..8], MAGIC);
    assert_eq!(buf[8], 1);
    assert_eq!(decode(&buf), Some((rows, MAX_ROWS)));
    assert_eq!(checksum(b"123456789"), 0xCBF4_3926);

    for at in [0, 8, 9, 20, CHECK_OFF] {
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
    assert!(
        reseal(&|b| b[HEADER + REC..HEADER + REC + 8].fill(0)).is_none(),
        "duplicate"
    );
    assert!(reseal(&|b| b[HEADER + 8] = b'"').is_none(), "quote");
    assert!(
        reseal(&|b| b[HEADER + 8..HEADER + REC].fill(0)).is_none(),
        "empty row"
    );
    assert!(reseal(&|b| b[9] = 17).is_none(), "count");
    assert!(reseal(&|b| b[8] = 2).is_none(), "version");
    assert!(reseal(&|b| b[HEADER + 8 + 7] = b'x').is_none(), "pad");

    assert!(!encode(&[row(1, "ok"), row(1, "again")], &mut buf));
    let mut long = NameRow::EMPTY;
    long.spare_off = 1;
    long.len = 23;
    assert!(!encode(&[long], &mut buf));
}

#[test]
fn names_are_sanitized() {
    assert!(name_ok(b"a"));
    assert!(name_ok(b"web-01.prod"));
    assert!(name_ok(b"db primary"));
    assert!(name_ok(&[b'x'; NAME_MAX]));
    assert!(!name_ok(b""));
    assert!(!name_ok(&[b'x'; NAME_MAX + 1]));
    assert!(!name_ok(b" leading"));
    assert!(!name_ok(b"trailing "));
    assert!(!name_ok(b"bad\"quote"));
    assert!(!name_ok(b"bad'quote"));
    assert!(!name_ok(b"no<tag>"));
    assert!(!name_ok(b"a&b"));
    assert!(!name_ok(b"a\\b"));
    assert!(!name_ok(b"a`b"));
    assert!(!name_ok(b"tab\there"));
    assert!(!name_ok(&[0x1f]));
    assert!(!name_ok(&[0x7f]));
    assert!(!name_ok("café".as_bytes()));
}

#[test]
fn saved_rows_survive_a_reboot_and_fill_at_sixteen() {
    let _rig = Rig::new();
    assert!(copy_name(5).is_none());
    assert!(copy_dirty().is_none());
    for i in 0..MAX_ROWS as u64 {
        put(i, b"guest").unwrap();
    }
    assert_eq!(put(99, b"extra"), Err("namefull"));
    put(3, b"renamed").unwrap();
    let (gen, sector) = copy_dirty().unwrap();
    ack_dirty(gen.wrapping_sub(1));
    assert!(copy_dirty().is_some());
    ack_dirty(gen);
    assert!(copy_dirty().is_none());
    reset_for_test();
    assert_eq!(restore(&sector), MAX_ROWS);
    let (name, n) = copy_name(3).unwrap();
    assert_eq!(&name[..n], b"renamed");
    assert!(remove(3));
    assert!(!remove(3));
    assert!(copy_name(4).is_some());
    put(4, b"").unwrap();
    assert!(copy_name(4).is_none());
}

#[test]
fn body_parser_is_strict() {
    assert_eq!(
        parse_body(r#"{"off":0,"name":"alpine"}"#),
        Ok((0, "alpine"))
    );
    assert_eq!(
        parse_body(" { \"name\": \"\", \"off\": 8192 } "),
        Ok((8192, ""))
    );
    assert_eq!(
        parse_body(r#"{"off":1,"name":"web-01"}"#),
        Ok((1, "web-01"))
    );
    assert_eq!(parse_body(r#"{"name":"x"}"#), Err("badoff"));
    assert_eq!(parse_body(r#"{"off":1}"#), Err("badname"));
    assert_eq!(parse_body(r#"{"off":1,"name":"bad\"x"}"#), Err("badjson"));
    assert_eq!(parse_body(r#"{"off":1,"name":"no<tag>"}"#), Err("badname"));
    assert_eq!(
        parse_body(r#"{"off":1,"name":"xxxxxxxxxxxxxxxxxxxxxxx"}"#),
        Err("badname")
    );
    for bad in [
        "",
        "[]",
        r#"{"off":1,"name":"a""#,
        r#"{"off":1,"name":"a"}x"#,
        r#"{"off":1,"off":2,"name":"a"}"#,
        r#"{"off":-1,"name":"a"}"#,
        r#"{"other":1}"#,
        r#"{"off":1.5,"name":"a"}"#,
    ] {
        assert_eq!(parse_body(bad), Err("badjson"), "{bad}");
    }
}

#[test]
fn rest_saves_refuses_and_clears() {
    let _rig = Rig::new();
    let d = disk_store::carve(10240).unwrap();
    let off = d.spare_off;
    assert_eq!(
        guest_catalog_rest_with_body(RestMethod::Post, NAME_PATH, false, "{}"),
        GuestCatalogHttp::Unauthorized
    );
    assert_eq!(call(RestMethod::Get, NAME_PATH, true, "").0, 400);
    refused(post(r#"{"off":1,"name":"x"}"#), 404, "nodisk");
    refused(post("nope"), 400, "badjson");
    refused(post(r#"{"name":"x"}"#), 400, "badoff");
    refused(
        post(&format!(r#"{{"off":{off},"name":"no<tag>"}}"#)),
        400,
        "badname",
    );
    refused(
        post(&format!(
            r#"{{"off":{off},"name":"xxxxxxxxxxxxxxxxxxxxxxx"}}"#
        )),
        400,
        "badname",
    );
    refused(
        post(&format!(r#"{{"off":{off},"name":"bad\"q"}}"#)),
        400,
        "badjson",
    );

    let (st, body) = post(&format!(r#"{{"off":{off},"name":"web-01"}}"#));
    assert_eq!(st, 200, "{body}");
    assert_eq!(
        body,
        format!("{{\"ok\":true,\"off\":{off},\"display_name\":\"web-01\"}}")
    );
    assert!(copy_dirty().is_some());
    let list = call(RestMethod::Get, "/perc/guests", true, "").1;
    assert!(list.contains("\"display_name\":\"web-01\""), "{list}");
    assert!(list.contains("\"name\":\"disk\""), "{list}");

    let (st, body) = post(r#"{"off":0,"name":"window"}"#);
    assert_eq!(st, 200, "{body}");
    let list = call(RestMethod::Get, "/perc/guests", true, "").1;
    assert!(list.contains("\"display_name\":\"window\""), "{list}");

    let (st, body) = post(&format!(r#"{{"off":{off},"name":""}}"#));
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("\"display_name\":null"), "{body}");
    assert!(copy_name(off).is_none());
    let list = call(RestMethod::Get, "/perc/guests", true, "").1;
    assert!(!list.contains("\"display_name\":\"web-01\""), "{list}");

    put(off, b"gone").unwrap();
    let (gen, _) = copy_dirty().unwrap();
    ack_dirty(gen);
    disk_store::delete_disk(off).unwrap();
    assert!(copy_name(off).is_none());
    assert!(copy_dirty().is_some(), "delete stages the sector");
}

#[test]
fn unnamed_guest_json_omits_display_name() {
    let _rig = Rig::new();
    let _ = disk_store::carve(10240).unwrap();
    let list = call(RestMethod::Get, "/perc/guests", true, "").1;
    assert!(!list.contains("display_name"), "{list}");
}

#[test]
fn sixteen_max_names_still_fit_the_catalog() {
    let _rig = Rig::new();
    put(0, b"xxxxxxxxxxxxxxxxxxxxxx").unwrap();
    for _ in 0..MAX_ROWS - 1 {
        let d = disk_store::carve(64).unwrap();
        put(d.spare_off, b"yyyyyyyyyyyyyyyyyyyyyy").unwrap();
    }
    let list = call(RestMethod::Get, "/perc/guests", true, "").1;
    assert!(
        list.contains("\"display_name\":\"xxxxxxxxxxxxxxxxxxxxxx\""),
        "{list}"
    );
    assert_eq!(
        list.matches("\"display_name\":").count(),
        MAX_ROWS,
        "{list}"
    );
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
    assert!(http("POST /perc/guests/name HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 401"));
    let auth = "Authorization: Bearer raynu-v-bringup\r\n";
    let body = r#"{"off":0,"name":"edge"}"#;
    let got = http(&format!(
        "POST /perc/guests/name HTTP/1.1\r\n{auth}Content-Length: {}\r\n\r\n{body}",
        body.len()
    ));
    assert!(
        got.starts_with("HTTP/1.1 200") && got.contains("\"display_name\":\"edge\""),
        "{got}"
    );
    let got = http(&format!("GET /perc/guests HTTP/1.1\r\n{auth}\r\n"));
    assert!(got.contains("\"display_name\":\"edge\""), "{got}");
}

#[test]
fn webui_and_openapi_carry_the_rename_surface() {
    let js = include_str!("../assets/app2.js");
    assert!(js.contains("window.__raynu_app2"));
    assert!(js.contains("/perc/guests/name"));
    assert!(js.contains("display_name"));
    assert!(js.contains("vm.display_name || (vm.agent && vm.agent.hostname)"));
    assert!(js.contains(":scope > .row"));
    assert!(js.contains("meta.dataset.base"));
    assert!(js.contains("Rename dropped"));
    assert!(js.contains("Rename"));
    assert!(js.contains("R.onSpare"));
    assert!(js.contains("R.getSpare"));
    assert!(js.contains("R.loadSpare"));
    let css = include_str!("../assets/app.css");
    assert!(css.contains("name-btn"));
    let yaml = include_str!("../docs/openapi/v1.yaml");
    assert!(yaml.contains("/perc/guests/name"));
    assert!(crate::mgmt::openapi::openapi_v1_matches_routes());
}

#[test]
fn audit_line_names_saved_and_cleared() {
    let mut b = [0u8; 96];
    let n = format_audit(8192 << 20, "web-01", &mut b);
    assert_eq!(
        &b[..n],
        b"RAYNU-V-AUDIT: GuestNameSaved off_mib=8192 name=web-01"
    );
    let n = format_audit(0, "", &mut b);
    assert_eq!(&b[..n], b"RAYNU-V-AUDIT: GuestNameCleared off_mib=0");
}
