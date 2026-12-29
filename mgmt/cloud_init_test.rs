use super::*;
use crate::mgmt::megaraid::{
    audit_image_lba, idrac_cfg_lba, spare_last_lba, HIGH_META_RESERVE, IRON_LD1_BYTES,
};

const ED25519: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab raynu@lab";
const RSA: &str = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQC7testblob0123456789+/== comment";
const ECDSA: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBKtestblob012345";

#[test]
fn validate_seed_accepts_common_keys_and_rejects_injection() {
    assert!(validate_seed("raynu-1", "ubuntu", ED25519, SeedMode::Cloud).is_ok());
    assert!(validate_seed("web01", "ops_user", RSA, SeedMode::Autoinstall).is_ok());
    assert!(validate_seed("db-2", "svc", ECDSA, SeedMode::Cloud).is_ok());
    assert!(validate_seed(
        "box",
        "a",
        "sk-ssh-ed25519@openssh.com AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab",
        SeedMode::Cloud
    )
    .is_ok());
    assert!(validate_seed("raynu", "root", ED25519, SeedMode::Cloud).is_err());
    assert!(validate_seed("-foo", "ubuntu", ED25519, SeedMode::Cloud).is_err());
    assert!(validate_seed("foo-", "ubuntu", ED25519, SeedMode::Cloud).is_err());
    assert!(validate_seed("a.b", "ubuntu", ED25519, SeedMode::Cloud).is_err());
    assert!(validate_seed("", "ubuntu", ED25519, SeedMode::Cloud).is_err());
    assert!(validate_seed(&"a".repeat(64), "ubuntu", ED25519, SeedMode::Cloud).is_err());
    assert!(validate_seed("ok", "ubuntu", "ssh-ed25519 AAAA\nnext", SeedMode::Cloud).is_err());
    assert!(validate_seed("ok", "ubuntu", "ssh-ed25519 AAAA:bbbbbbbbbbbb", SeedMode::Cloud).is_err());
    assert!(validate_seed("ok", "ubuntu", "ssh-ed25519 AAAA'bbbbbbbbbbbb", SeedMode::Cloud).is_err());
    assert!(validate_seed("ok", "ubuntu", "ssh-ed25519 AAAA\"bbbbbbbbbbbb", SeedMode::Cloud).is_err());
    assert!(validate_seed("ok", "ubuntu", "ssh-ed25519 AAAA#bbbbbbbbbbbb", SeedMode::Cloud).is_err());
    assert!(validate_seed("ok", "ubuntu", "ssh-ed25519 short", SeedMode::Cloud).is_err());
}

#[test]
fn parse_seed_json_defaults_mode_and_rejects_escapes() {
    let body = r#"{"hostname":"web01","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab"}"#;
    let got = parse_seed_json(body, SeedMode::Autoinstall).unwrap();
    assert_eq!(got.spec.mode, SeedMode::Autoinstall);
    assert_eq!(got.spec.hostname_str(), "web01");
    let cloud = parse_seed_json(
        r#"{"hostname":"web01","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab","mode":"cloud"}"#,
        SeedMode::Autoinstall,
    )
    .unwrap();
    assert_eq!(cloud.spec.mode, SeedMode::Cloud);
    assert!(parse_seed_json(r#"{"hostname":"web01"}"#, SeedMode::Cloud).is_err());
    assert!(parse_seed_json(
        r#"{"hostname":"web01","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab","extra":"x"}"#,
        SeedMode::Cloud
    )
    .is_err());
    assert!(parse_seed_json(
        r#"{"hostname":"web01","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab",}"#,
        SeedMode::Cloud
    )
    .is_err());
    assert!(parse_seed_json(
        r#"{"hostname":"web01","hostname":"web02","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab"}"#,
        SeedMode::Cloud
    )
    .is_err());
}

#[test]
fn persist_round_trip_and_bad_checksum() {
    let spec = validate_seed("web01", "ubuntu", ED25519, SeedMode::Cloud).unwrap();
    let rec = SeedRecord {
        spare_off: 0x1234_0000,
        spec,
    };
    let mut buf = [0u8; 1024];
    assert!(encode_slot(&rec, &mut buf));
    let back = decode_slot(&buf).unwrap();
    assert_eq!(back.spare_off, rec.spare_off);
    assert_eq!(back.spec.hostname_str(), "web01");
    buf[40] ^= 0xff;
    assert!(decode_slot(&buf).is_none());
}

#[test]
fn seed_lba_sits_in_high_reserve_below_port_roles() {
    let bytes = IRON_LD1_BYTES;
    let lba = seed_lba(bytes).unwrap();
    let ports = crate::mgmt::port_roles::port_roles_lba(bytes).unwrap();
    let last = spare_last_lba(bytes).unwrap();
    let floor = last + 1 - HIGH_META_RESERVE / 512;
    assert!(lba >= floor);
    assert!(lba + SEED_TOTAL_SECTORS as u64 == ports);
    assert!(lba < ports);
    let others = [
        ports,
        idrac_cfg_lba(bytes).unwrap(),
        crate::mgmt::megaraid::iso_meta_lba(bytes).unwrap(),
        crate::mgmt::megaraid::disk_table_lba(bytes).unwrap(),
        crate::mgmt::guest_cpu::cpu_lba(bytes).unwrap(),
        crate::mgmt::host_cert::cert_lba(bytes).unwrap(),
        crate::mgmt::operator::operator_lba(bytes).unwrap(),
        crate::mgmt::host_addr::addr_lba(bytes).unwrap(),
        crate::mgmt::guest_autostart::autostart_lba(bytes).unwrap(),
        audit_image_lba(bytes).unwrap(),
        crate::mgmt::guest_nic::catalog_lba(bytes).unwrap(),
        last,
    ];
    for other in others {
        assert!(
            lba + SEED_TOTAL_SECTORS as u64 <= other || other + 16 <= lba,
            "overlap {lba} vs {other}"
        );
        assert_ne!(lba, other);
    }
    let map = crate::mgmt::fw_update::fw_map(bytes).unwrap();
    assert!(map.header_lba < lba);
}

fn sample_record(mode: SeedMode) -> SeedRecord {
    SeedRecord {
        spare_off: 0xabc,
        spec: validate_seed("web01", "ubuntu", ED25519, mode).unwrap(),
    }
}

#[test]
fn cidata_iso_has_pvd_joliet_rock_ridge_and_file_contents() {
    for mode in [SeedMode::Cloud, SeedMode::Autoinstall] {
        let rec = sample_record(mode);
        let mut img = [0u8; SEED_IMAGE_BYTES];
        synthesize_image(&rec, &mut img);
        let pvd = &img[16 * 2048..17 * 2048];
        assert_eq!(pvd[0], 1);
        assert_eq!(&pvd[1..6], b"CD001");
        assert_eq!(&pvd[40..46], b"CIDATA");
        assert_eq!(img[16 * 2048 + 881], 1);
        let svd = &img[17 * 2048..18 * 2048];
        assert_eq!(svd[0], 2);
        assert_eq!(img[17 * 2048 + 881], 1);
        assert_eq!(&svd[88..91], &[0x25, 0x2F, 0x45]);
        assert_eq!(svd[41], b'C');
        let term = &img[18 * 2048..19 * 2048];
        assert_eq!(term[0], 0xFF);
        let root = &img[21 * 2048..22 * 2048];
        assert!(root.windows(2).any(|w| w == b"SP"));
        assert!(root.windows(9).any(|w| w == b"meta-data"));
        assert!(root.windows(9).any(|w| w == b"user-data"));
        assert!(root.windows(11).any(|w| w == b"vendor-data"));
        let joliet = &img[24 * 2048..25 * 2048];
        assert!(joliet.windows(2).any(|w| w == [0, b'm']));
        let meta = core::str::from_utf8(&img[25 * 2048..26 * 2048]).unwrap();
        assert!(meta.contains("instance-id: raynu-abc"));
        assert!(meta.contains("local-hostname: web01"));
        let user = core::str::from_utf8(&img[26 * 2048..28 * 2048]).unwrap();
        assert!(user.starts_with("#cloud-config\n"));
        if mode == SeedMode::Cloud {
            assert!(user.contains("hostname: web01"));
            assert!(user.contains("name: ubuntu"));
        } else {
            assert!(user.contains("autoinstall:"));
            assert!(user.contains("user-data:"));
            assert!(user.contains("hostname: web01"));
            assert!(user.contains("lock_passwd: true"));
            assert!(user.contains("ssh_authorized_keys:"));
            assert!(user.contains("shutdown: reboot"));
            assert!(!user.contains("identity:"));
            assert!(!user.contains("password: '!'"));
        }
        assert!(user.contains(ED25519));
    }
}

#[test]
fn read_slot_sectors_refuses_inactive_and_oob() {
    reset_for_test();
    let mut buf = [0u8; 512];
    assert!(!read_slot_sectors(0, &mut buf));
    let spec = validate_seed("web01", "ubuntu", ED25519, SeedMode::Cloud).unwrap();
    save(9, spec).unwrap();
    on_accepted_start(9);
    assert!(read_slot_sectors(64, &mut buf));
    assert_eq!(&buf[1..6], b"CD001");
    assert!(!read_slot_sectors(128, &mut buf));
    assert!(!read_slot_sectors(0, &mut [0u8; 100]));
    let mut two = [0u8; 1024];
    assert!(read_slot_sectors(64, &mut two));
    clear_slot();
    reset_for_test();
}

#[test]
fn save_updates_in_place_and_full_is_refused() {
    reset_for_test();
    let spec = validate_seed("web01", "ubuntu", ED25519, SeedMode::Cloud).unwrap();
    assert_eq!(save(1, spec).unwrap(), 0);
    assert_eq!(save(1, spec).unwrap(), 0);
    for off in 2..=16 {
        save(off, spec).unwrap();
    }
    assert_eq!(save(17, spec).unwrap_err(), SeedErr::Full);
    assert_eq!(count(), 16);
    assert!(remove(1).is_some());
    reset_for_test();
}

#[test]
fn restore_slot_rejects_duplicate_spare_off() {
    reset_for_test();
    let spec = validate_seed("web01", "ubuntu", ED25519, SeedMode::Cloud).unwrap();
    save(9, spec).unwrap();
    let rec = capture_slot(0);
    assert!(!restore_slot(1, &rec));
    assert_eq!(count(), 1);
    reset_for_test();
}

#[test]
fn dirty_mask_sets_bumps_and_acks_only_matching_gen() {
    reset_for_test();
    assert!(!has_dirty());
    let spec = validate_seed("web01", "ubuntu", ED25519, SeedMode::Cloud).unwrap();
    save(3, spec).unwrap();
    assert!(has_dirty());
    let (idx, rec, gen) = copy_dirty().unwrap();
    assert_eq!(idx, 0);
    assert_eq!(&rec[..8], b"RAYNUCID");
    save(3, spec).unwrap();
    ack_dirty(idx, gen);
    assert!(has_dirty(), "a later save must keep the slot dirty");
    let (idx2, _, gen2) = copy_dirty().unwrap();
    assert_eq!(idx2, idx);
    assert_ne!(gen2, gen);
    ack_dirty(idx2, gen2);
    assert!(!has_dirty());
    remove(3).unwrap();
    let (idx3, zeros, gen3) = copy_dirty().unwrap();
    assert_eq!(idx3, 0);
    assert_eq!(zeros, [0u8; 1024]);
    ack_dirty(idx3, gen3);
    assert!(!has_dirty());
    reset_for_test();
}
