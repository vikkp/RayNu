use super::*;
use crate::mgmt::megaraid::{HIGH_META_RESERVE, IRON_LD1_BYTES, LAB_SPARE_BYTES};
use crate::mgmt::operator::{self, Role};

const GIB: u64 = 1024 * 1024 * 1024;

fn sample_user(name: &str, role: Role, password: &str) -> User {
    let salt = [9u8; 16];
    let mut user = User::EMPTY;
    user.name[..name.len()].copy_from_slice(name.as_bytes());
    user.name_len = name.len() as u8;
    user.role = role;
    user.salt = salt;
    user.hash = operator::password_hash(&salt, password);
    user
}

#[test]
fn sector_round_trip_and_checksum() {
    let users = [
        sample_user("alice", Role::Auditor, "correct-horse"),
        sample_user("bob.ops", Role::Operator, "correct-horse"),
        sample_user("carol", Role::Admin, "correct-horse"),
    ];
    let mut buf = [0u8; 512];
    assert!(encode(&users, &mut buf));
    assert_eq!(&buf[..8], MAGIC);
    assert_eq!(buf[8], 1);
    assert_eq!(buf[9], 3);
    let decoded = decode(&buf).expect("decode");
    assert_eq!(decoded[0].name_str(), "alice");
    assert_eq!(decoded[0].role, Role::Auditor);
    assert_eq!(decoded[1].name_str(), "bob.ops");
    assert_eq!(decoded[2].role, Role::Admin);
    buf[20] ^= 1;
    assert!(decode(&buf).is_none());
    assert!(!encode(&[User::EMPTY], &mut [0u8; 512]));
}

#[test]
fn rbac_lba_sits_eight_below_the_seeds_and_stays_disjoint() {
    use crate::mgmt::*;
    for bytes in [
        16 * GIB,
        16 * GIB + 512,
        LAB_SPARE_BYTES,
        IRON_LD1_BYTES,
        16 * 1024 * GIB,
    ] {
        let lba = rbac_lba(bytes).unwrap();
        let seed = cloud_init::seed_lba(bytes).unwrap();
        assert_eq!(lba, seed - 8);
        assert_eq!(iscsi_store::iscsi_lba(bytes), Some(seed - 7));
        assert!(lba > 0);
        let last = megaraid::spare_last_lba(bytes).unwrap();
        assert!(lba >= last + 1 - HIGH_META_RESERVE / 512);
        let fw = fw_update::fw_map(bytes).unwrap();
        assert!(fw.header_lba < lba);
        let fw_len = fw_update::SLOT_BYTES as u64 / 512;
        let spans = [
            ("name", guest_name::name_lba(bytes).unwrap(), 1),
            ("backup", backup::backup_lba(bytes).unwrap(), 1),
            ("nfs", nfs_store::nfs_lba(bytes).unwrap(), 1),
            ("iscsi", iscsi_store::iscsi_lba(bytes).unwrap(), 1),
            ("seed", seed, cloud_init::SEED_TOTAL_SECTORS as u64),
            ("pin", guest_pin::pin_lba(bytes).unwrap(), 1),
            ("quota", guest_quota::quota_lba(bytes).unwrap(), 1),
            ("snap", guest_snap::snap_lba(bytes).unwrap(), 1),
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
    }
    assert_eq!(rbac_lba(0), None);
    assert_eq!(rbac_lba(8 * GIB), None);
    assert_eq!(rbac_lba(IRON_LD1_BYTES + 1), None);
}

#[test]
fn restore_verify_and_password_round_trip() {
    reset_for_test();
    operator::reset_for_test();
    let users = [sample_user("alice", Role::Operator, "correct-horse")];
    let mut buf = [0u8; 512];
    assert!(encode(&users, &mut buf));
    assert!(restore(&buf));
    assert_eq!(verify("alice", "correct-horse"), Some(Role::Operator));
    assert_eq!(verify("alice", "wrong-password"), None);
    assert_eq!(verify("nobody", "correct-horse"), None);
    assert!(restore(&[0; 512]) == false);
    assert_eq!(verify("alice", "correct-horse"), None);
}

fn token_of(reply: crate::mgmt::operator::OperatorHttp) -> String {
    match reply {
        crate::mgmt::operator::OperatorHttp::Json { status, len, body } => {
            assert_eq!(status, 200);
            let s = core::str::from_utf8(&body[..len]).unwrap();
            s.split("\"token\":\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap()
                .to_string()
        }
        _ => panic!("expected token"),
    }
}

fn save_primary() -> String {
    operator::reset_for_test();
    token_of(crate::mgmt::operator::operator_rest(
        crate::mgmt::api::RestMethod::Post,
        "/auth/operator",
        Some(crate::mgmt::api::BRINGUP_AUTH_TOKEN),
        "vikkp\ncorrect-horse",
    ))
}

fn operator_status(path: &str, token: &str, body: &str) -> (u16, String) {
    match crate::mgmt::operator::operator_rest(
        crate::mgmt::api::RestMethod::Post,
        path,
        Some(token),
        body,
    ) {
        crate::mgmt::operator::OperatorHttp::Json { status, len, body } => {
            (status, String::from_utf8(body[..len].to_vec()).unwrap())
        }
        crate::mgmt::operator::OperatorHttp::Unauthorized => (401, "unauthorized".into()),
        crate::mgmt::operator::OperatorHttp::Forbidden { role, required } => (
            403,
            format!(
                "{{\"ok\":false,\"reason\":\"forbidden\",\"role\":\"{}\",\"required\":\"{}\"}}",
                role.as_str(),
                required.as_str()
            ),
        ),
        crate::mgmt::operator::OperatorHttp::Bad => (400, "bad request".into()),
        crate::mgmt::operator::OperatorHttp::NotMine => (404, String::new()),
    }
}

#[test]
fn non_primary_admin_cannot_overwrite_primary_account() {
    let primary = save_primary();
    match rbac_rest(
        crate::mgmt::api::RestMethod::Post,
        "/auth/users",
        Some(&primary),
        "{\"name\":\"deputy\",\"password\":\"correct-horse\",\"role\":\"admin\"}",
    ) {
        RbacHttp::Json { status, .. } => assert_eq!(status, 200),
        _ => panic!("create deputy"),
    }
    let deputy = token_of(crate::mgmt::operator::operator_rest(
        crate::mgmt::api::RestMethod::Post,
        "/auth/login",
        None,
        "deputy\ncorrect-horse",
    ));
    let denied = operator_status("/auth/operator", &deputy, "vikkp\nnew-password");
    assert_eq!(denied.0, 403);
    assert!(denied.1.contains("primary_only"), "{}", denied.1);
    let ok = operator_status("/auth/operator", &primary, "vikkp\ncorrect-horse");
    assert_eq!(ok.0, 200, "{}", ok.1);
}

#[test]
fn primary_rename_cannot_shadow_rbac_user() {
    let primary = save_primary();
    match rbac_rest(
        crate::mgmt::api::RestMethod::Post,
        "/auth/users",
        Some(&primary),
        "{\"name\":\"alice\",\"password\":\"correct-horse\",\"role\":\"auditor\"}",
    ) {
        RbacHttp::Json { status, .. } => assert_eq!(status, 200),
        _ => panic!("create alice"),
    }
    let clash = operator_status("/auth/operator", &primary, "alice\ncorrect-horse");
    assert_eq!(clash.0, 409);
    assert!(clash.1.contains("user_exists"), "{}", clash.1);
    let keep = operator_status("/auth/operator", &primary, "vikkp\ncorrect-horse");
    assert_eq!(keep.0, 200, "{}", keep.1);
}

#[test]
fn decode_rejects_duplicate_usernames() {
    let users = [
        sample_user("alice", Role::Auditor, "correct-horse"),
        sample_user("alice", Role::Operator, "correct-horse"),
    ];
    let mut buf = [0u8; 512];
    assert!(encode(&users, &mut buf));
    assert!(decode(&buf).is_none());
}

#[test]
fn rbac_names_reject_leading_dot_and_dash() {
    assert!(name_ok(b"alice"));
    assert!(name_ok(b"a.b_c-1"));
    assert!(!name_ok(b""));
    assert!(!name_ok(b".alice"));
    assert!(!name_ok(b"-alice"));
    assert!(!name_ok(b"0123456789abcdefg"));
}

#[test]
fn flush_rbac_is_called_from_tick_loops() {
    let coexist = include_str!("host_nic_coexist.rs");
    let listen = include_str!("host_nic_listen.rs");
    let wait = include_str!("perc_boot_choice.rs");
    let mega = include_str!("megaraid.rs");
    assert!(mega.contains("pub fn flush_rbac("));
    assert!(coexist.contains("flush_rbac()"));
    assert!(listen.contains("flush_rbac()"));
    assert!(wait.contains("flush_rbac()"));
}
