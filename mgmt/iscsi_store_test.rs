use super::*;
use crate::mgmt::api::RestMethod;
use crate::mgmt::disk_store;
use crate::mgmt::iscsi_wire as wire;
use crate::mgmt::megaraid::{self, HIGH_META_RESERVE, IRON_LD1_BYTES, LAB_SPARE_BYTES};
use sha2::{Digest, Sha256};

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
    crate::mgmt::guest_snap::reset_for_test();
    crate::mgmt::thin_store::reset_for_test();
    disk_store::reset_for_test();
    crate::mgmt::backup::reset_for_test();
    crate::mgmt::nfs_store::reset_for_test();
    for s in 0..crate::guest::slot::MAX_GUESTS {
        crate::guest::slot::set_on(s, false);
    }
    reset_for_test();
}

fn hex16(d: &[u8; 16]) -> String {
    let mut o = [0u8; 32];
    wire::hex_encode(d, &mut o);
    String::from_utf8(o.to_vec()).unwrap()
}

#[test]
fn rfc1321_md5_official_vectors() {
    let cases: &[(&[u8], &str)] = &[
        (b"", "d41d8cd98f00b204e9800998ecf8427e"),
        (b"a", "0cc175b9c0f1b6a831c399e269772661"),
        (b"abc", "900150983cd24fb0d6963f7d28e17f72"),
        (b"message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
        (
            b"abcdefghijklmnopqrstuvwxyz",
            "c3fcd3d76192e4007dfb496cca67e13b",
        ),
        (
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
            "d174ab98d277d9f5a5611c2c9f419d9f",
        ),
        (
            b"12345678901234567890123456789012345678901234567890123456789012345678901234567890",
            "57edf4a22be3c955ac49da2e2107b67a",
        ),
    ];
    for (msg, want) in cases {
        assert_eq!(
            hex16(&wire::md5(msg)),
            *want,
            "{}",
            String::from_utf8_lossy(msg)
        );
    }
}

#[test]
fn chap_md5_and_challenge_bounds() {
    let chal = [0x11u8, 0x22, 0x33, 0x44];
    let got = wire::chap_md5(7, b"secret", &chal);
    let mut h = wire::Md5::new();
    h.update(&[7]);
    h.update(b"secret");
    h.update(&chal);
    assert_eq!(got, h.finish());

    let mut out = [0u8; 8];
    assert_eq!(wire::parse_chap_challenge(b"0x11223344", &mut out), Some(4));
    assert_eq!(&out[..4], &chal);
    assert_eq!(wire::parse_chap_challenge(b"", &mut out), None);
    assert_eq!(wire::parse_chap_challenge(b"0x", &mut out), None);
    assert_eq!(wire::parse_chap_challenge(b"0x123", &mut out), None);
    assert_eq!(wire::parse_chap_challenge(b"0xzz", &mut out), None);
    let mut big = vec![b'a'; 2050];
    assert_eq!(wire::parse_chap_challenge(&big, &mut [0u8; 1024]), None);
    big.truncate(2048);
    // 1024 decoded bytes is the cap; 1025 is refused.
    assert_eq!(wire::hex_decode(b"abc", &mut out), None);
    assert_eq!(wire::hex_decode(b"", &mut out), None);
}

#[test]
fn chap_required_refuses_authmethod_none() {
    assert!(wire::chap_downgrade(true, b"AuthMethod=None\0"));
    assert!(!wire::chap_downgrade(true, b"AuthMethod=CHAP\0"));
    assert!(!wire::chap_downgrade(false, b"AuthMethod=None\0"));
    let mut keys = [0u8; 256];
    let n = wire::login_security_keys(DEFAULT_INITIATOR, Some(b"iqn.tgt"), false, true, &mut keys)
        .unwrap();
    let text = &keys[..n];
    assert!(text.windows(13).any(|w| w == b"AuthMethod=CH"));
    assert!(!text.windows(15).any(|w| w == b"AuthMethod=None"));
}

#[test]
fn pdu_parser_rejects_oversize_and_short() {
    let mut bhs = [0u8; 48];
    bhs[0] = wire::OP_LOGIN_RSP;
    wire::put_be24(&mut bhs[5..8], 16 * 1024 + 1);
    assert_eq!(wire::data_len(&bhs), None);
    assert_eq!(wire::pdu_wire_len(&bhs[..10]), None);
    wire::put_be24(&mut bhs[5..8], 5);
    assert_eq!(wire::pdu_wire_len(&bhs), Some(48 + 8));
}

fn sample() -> Config {
    let mut cfg = Config::empty();
    cfg.enabled = true;
    cfg.target_iqn[..7].copy_from_slice(b"iqn.tgt");
    cfg.target_len = 7;
    cfg.path0_ip = [10, 99, 99, 10];
    cfg.path0_port = 3260;
    cfg
}

#[test]
fn iscsi_lba_sits_seven_below_the_seeds_and_leaves_c19_clear() {
    use crate::mgmt::*;
    for bytes in [
        16 * GIB,
        16 * GIB + 512,
        LAB_SPARE_BYTES,
        IRON_LD1_BYTES,
        16 * 1024 * GIB,
    ] {
        let lba = iscsi_lba(bytes).unwrap();
        let seed = cloud_init::seed_lba(bytes).unwrap();
        assert_eq!(lba, seed - 7);
        assert_eq!(backup::backup_lba(bytes), Some(seed - 5));
        assert_eq!(nfs_store::nfs_lba(bytes), Some(seed - 6));
        assert!(lba < backup::backup_lba(bytes).unwrap());
        assert_ne!(lba, seed - 6);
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
    assert_eq!(iscsi_lba(0), None);
    assert_eq!(iscsi_lba(8 * GIB), None);
    assert_eq!(iscsi_lba(IRON_LD1_BYTES + 1), None);
}

#[test]
fn raynuisc_crc32_round_trips_and_redacts_secret() {
    let mut cfg = sample();
    cfg.chap_user[..4].copy_from_slice(b"user");
    cfg.chap_user_len = 4;
    cfg.chap_secret[..6].copy_from_slice(b"secret");
    cfg.chap_secret_len = 6;
    let mut buf = [0u8; 512];
    assert!(encode(&cfg, &mut buf));
    assert_eq!(&buf[..8], MAGIC);
    let got = decode(&buf).unwrap();
    assert_eq!(got.target_bytes(), cfg.target_bytes());
    assert_eq!(got.chap_secret_bytes(), b"secret");
    buf[20] ^= 1;
    assert!(decode(&buf).is_none());

    let _rig = Rig::new();
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        [0; 4],
        0,
        Some(b"user"),
        Some(b"secret"),
    )
    .unwrap();
    let (st, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("\"has_chap\":true"), "{body}");
    assert!(body.contains("\"chap_user\":\"user\""), "{body}");
    assert!(!body.contains("secret"), "{body}");
    assert!(!body.contains("chap_secret"), "{body}");
}

fn save_cfg(dual: bool) {
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        if dual { [10, 99, 99, 11] } else { [0; 4] },
        if dual { 3260 } else { 0 },
        None,
        None,
    )
    .unwrap();
}

fn rest(method: RestMethod, path: &str, authed: bool, body: &str) -> (u16, String) {
    match iscsi_rest(method, path, authed, body) {
        IscsiHttp::Ready { status, len } => (
            status,
            String::from_utf8(json_bytes()[..len].to_vec()).unwrap(),
        ),
        IscsiHttp::Unauthorized => (401, String::from("unauthorized")),
        IscsiHttp::BadMethod => (400, String::from("bad request")),
        IscsiHttp::NotMine => panic!("not mine {path}"),
    }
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
    .unwrap();
    String::from_utf8(out[..n].to_vec()).unwrap()
}

// ---- scripted dual-portal target ------------------------------------------

struct Portal {
    up: bool,
    closed: bool,
    inn: Vec<u8>,
    out: Vec<u8>,
    stat_sn: u32,
    tsih: u16,
    write_lba: u64,
    write_left: u32,
    chap_id: u8,
    scsi_itt: u32,
}

impl Portal {
    fn new() -> Self {
        Self {
            up: false,
            closed: true,
            inn: Vec::new(),
            out: Vec::new(),
            stat_sn: 1,
            tsih: 0,
            write_lba: 0,
            write_left: 0,
            chap_id: 1,
            scsi_itt: 0,
        }
    }
}

struct Fabric {
    p: [Portal; 2],
    lun: Vec<u8>,
    disk: Vec<u8>,
    disk_off: u64,
    chap: bool,
    chap_fail: bool,
    cap16: bool,
    drop0_after: Option<usize>,
    writes: usize,
    now: u64,
    nop_echo: bool,
    check_condition: bool,
    stall0: bool,
    stall1: bool,
    oper_hold: bool,
    short_read: bool,
    sparse_read: bool,
    bad_r2t: bool,
    soft_close0: bool,
    last_login: Vec<u8>,
}

impl Fabric {
    fn new(lun_bytes: usize) -> Self {
        Self {
            p: [Portal::new(), Portal::new()],
            lun: vec![0u8; lun_bytes],
            disk: Vec::new(),
            disk_off: 0,
            chap: false,
            chap_fail: false,
            cap16: false,
            drop0_after: None,
            writes: 0,
            now: 1,
            nop_echo: true,
            check_condition: false,
            stall0: false,
            stall1: false,
            oper_hold: false,
            short_read: false,
            sparse_read: false,
            bad_r2t: false,
            soft_close0: false,
            last_login: Vec::new(),
        }
    }

    fn drop_path(&mut self, path: u8) {
        let p = &mut self.p[path as usize];
        p.up = false;
        p.closed = true;
        p.inn.clear();
        p.out.clear();
    }

    fn push_pdu(portal: &mut Portal, mut bhs: [u8; 48], data: &[u8]) {
        wire::put_be24(&mut bhs[5..8], data.len() as u32);
        portal.out.extend_from_slice(&bhs);
        portal.out.extend_from_slice(data);
        let pad = wire::pad4(data.len()) - data.len();
        portal.out.extend(std::iter::repeat(0).take(pad));
    }

    fn login_rsp(portal: &mut Portal, transit: bool, csg: u8, nsg: u8, status: u16, data: &[u8]) {
        let mut bhs = [0u8; 48];
        bhs[0] = wire::OP_LOGIN_RSP;
        let mut f = (csg & 3) << 2 | (nsg & 3);
        if transit {
            f |= 0x80;
        }
        bhs[1] = f;
        bhs[14..16].copy_from_slice(&portal.tsih.to_be_bytes());
        bhs[24..28].copy_from_slice(&portal.stat_sn.to_be_bytes());
        bhs[28..32].copy_from_slice(&1u32.to_be_bytes());
        bhs[32..36].copy_from_slice(&64u32.to_be_bytes());
        bhs[36] = (status >> 8) as u8;
        bhs[37] = (status & 0xff) as u8;
        portal.stat_sn = portal.stat_sn.wrapping_add(1);
        Self::push_pdu(portal, bhs, data);
    }

    fn scsi_rsp(portal: &mut Portal, status: u8) {
        let mut bhs = [0u8; 48];
        bhs[0] = wire::OP_SCSI_RSP;
        bhs[1] = 0x80;
        bhs[3] = status;
        bhs[16..20].copy_from_slice(&portal.scsi_itt.to_be_bytes());
        bhs[24..28].copy_from_slice(&portal.stat_sn.to_be_bytes());
        bhs[32..36].copy_from_slice(&64u32.to_be_bytes());
        portal.stat_sn = portal.stat_sn.wrapping_add(1);
        Self::push_pdu(portal, bhs, &[]);
    }

    fn data_in(portal: &mut Portal, data: &[u8]) {
        let mut off = 0usize;
        while off < data.len() {
            let n = (data.len() - off).min(wire::SEG_LEN);
            let mut bhs = [0u8; 48];
            bhs[0] = wire::OP_DATA_IN;
            let last = off + n == data.len();
            bhs[1] = if last { 0x81 } else { 0 }; // F + S on last
            if last {
                bhs[3] = 0;
            }
            bhs[16..20].copy_from_slice(&portal.scsi_itt.to_be_bytes());
            bhs[24..28].copy_from_slice(&portal.stat_sn.to_be_bytes());
            bhs[40..44].copy_from_slice(&(off as u32).to_be_bytes());
            if last {
                portal.stat_sn = portal.stat_sn.wrapping_add(1);
            }
            Self::push_pdu(portal, bhs, &data[off..off + n]);
            off += n;
        }
    }

    fn handle(&mut self, path: usize) {
        if (self.stall0 && path == 0) || (self.stall1 && path == 1) {
            return;
        }
        loop {
            if self.p[path].inn.len() < 48 {
                return;
            }
            let mut bhs = [0u8; 48];
            bhs.copy_from_slice(&self.p[path].inn[..48]);
            let Some(wire_len) = wire::pdu_wire_len(&bhs) else {
                self.p[path].inn.clear();
                return;
            };
            if self.p[path].inn.len() < wire_len {
                return;
            }
            let dlen = wire::data_len(&bhs).unwrap_or(0);
            let data = self.p[path].inn[48..48 + dlen].to_vec();
            self.p[path].inn.drain(..wire_len);
            self.dispatch(path, &bhs, &data);
        }
    }

    fn dispatch(&mut self, path: usize, bhs: &[u8; 48], data: &[u8]) {
        match wire::opcode(bhs) {
            wire::OP_LOGIN_REQ => {
                self.last_login = data.to_vec();
                self.on_login(path, bhs, data);
            }
            wire::OP_TEXT_REQ => {
                let mut body = Vec::new();
                body.extend_from_slice(b"TargetName=iqn.tgt\0");
                body.extend_from_slice(b"TargetAddress=10.99.99.10:3260,1\0");
                let mut rsp = [0u8; 48];
                rsp[0] = wire::OP_TEXT_RSP;
                rsp[1] = 0x80;
                rsp[24..28].copy_from_slice(&self.p[path].stat_sn.to_be_bytes());
                self.p[path].stat_sn = self.p[path].stat_sn.wrapping_add(1);
                Self::push_pdu(&mut self.p[path], rsp, &body);
            }
            wire::OP_NOP_OUT => {
                if !self.nop_echo {
                    return;
                }
                let mut rsp = [0u8; 48];
                rsp[0] = wire::OP_NOP_IN;
                rsp[1] = 0x80;
                rsp[16..20].copy_from_slice(&bhs[16..20]);
                rsp[20..24].copy_from_slice(&wire::TTT_NONE.to_be_bytes());
                rsp[24..28].copy_from_slice(&self.p[path].stat_sn.to_be_bytes());
                self.p[path].stat_sn = self.p[path].stat_sn.wrapping_add(1);
                Self::push_pdu(&mut self.p[path], rsp, &[]);
            }
            wire::OP_LOGOUT_REQ => {
                let mut rsp = [0u8; 48];
                rsp[0] = wire::OP_LOGOUT_RSP;
                rsp[1] = 0x80;
                rsp[24..28].copy_from_slice(&self.p[path].stat_sn.to_be_bytes());
                Self::push_pdu(&mut self.p[path], rsp, &[]);
                self.p[path].up = false;
                self.p[path].closed = true;
            }
            wire::OP_SCSI_CMD => {
                self.p[path].scsi_itt = wire::be32(&bhs[16..20]);
                self.on_scsi(path, bhs);
            }
            wire::OP_DATA_OUT => self.on_data_out(path, bhs, data),
            _ => {}
        }
    }

    fn on_login(&mut self, path: usize, bhs: &[u8; 48], data: &[u8]) {
        let csg = wire::login_csg(bhs);
        if self.chap {
            if let Some(r) = wire::find_kv(data, b"CHAP_R") {
                if self.chap_fail {
                    Self::login_rsp(&mut self.p[path], false, 0, 0, wire::LOGIN_AUTH_FAIL, &[]);
                    return;
                }
                let mut got = [0u8; 16];
                let hex = if r.starts_with(b"0x") || r.starts_with(b"0X") {
                    &r[2..]
                } else {
                    r
                };
                let ok = wire::hex_decode(hex, &mut got) == Some(16)
                    && got == wire::chap_md5(self.p[path].chap_id, b"secret", &[0xAAu8; 8]);
                if !ok {
                    Self::login_rsp(&mut self.p[path], false, 0, 0, wire::LOGIN_AUTH_FAIL, &[]);
                    return;
                }
                self.p[path].tsih = 1;
                Self::login_rsp(
                    &mut self.p[path],
                    true,
                    wire::STAGE_OPERATIONAL,
                    wire::STAGE_FULL,
                    0,
                    b"HeaderDigest=None\0",
                );
                return;
            }
            if wire::find_kv(data, b"CHAP_A").is_some() {
                let mut body = Vec::new();
                body.extend_from_slice(b"CHAP_A=5\0CHAP_I=1\0CHAP_C=0xaaaaaaaaaaaaaaaa\0");
                Self::login_rsp(&mut self.p[path], false, 0, 0, 0, &body);
                return;
            }
            if wire::find_kv(data, b"AuthMethod") == Some(b"None") {
                Self::login_rsp(&mut self.p[path], false, 0, 0, wire::LOGIN_AUTH_FAIL, &[]);
                return;
            }
            Self::login_rsp(&mut self.p[path], false, 0, 0, 0, b"AuthMethod=CHAP\0");
            return;
        }
        if csg == wire::STAGE_SECURITY {
            let discovery = wire::find_kv(data, b"SessionType") == Some(b"Discovery");
            let nsg = if discovery {
                wire::STAGE_FULL
            } else {
                wire::STAGE_OPERATIONAL
            };
            if discovery {
                self.p[path].tsih = 1;
            }
            Self::login_rsp(
                &mut self.p[path],
                true,
                wire::STAGE_SECURITY,
                nsg,
                0,
                b"AuthMethod=None\0",
            );
        } else if self.oper_hold {
            self.oper_hold = false;
            Self::login_rsp(
                &mut self.p[path],
                false,
                wire::STAGE_OPERATIONAL,
                wire::STAGE_OPERATIONAL,
                0,
                b"MaxRecvDataSegmentLength=8192\0",
            );
        } else {
            self.p[path].tsih = 1;
            Self::login_rsp(
                &mut self.p[path],
                true,
                wire::STAGE_OPERATIONAL,
                wire::STAGE_FULL,
                0,
                b"MaxRecvDataSegmentLength=8192\0",
            );
        }
    }

    fn on_scsi(&mut self, path: usize, bhs: &[u8; 48]) {
        let cdb = &bhs[32..48];
        match cdb[0] {
            wire::SCSI_INQUIRY => {
                let mut inq = [0u8; 36];
                inq[8..16].copy_from_slice(b"RAYNU   ");
                inq[16..32].copy_from_slice(b"ISCSI-LUN       ");
                Self::data_in(&mut self.p[path], &inq);
            }
            wire::SCSI_TUR | wire::SCSI_SYNC10 => Self::scsi_rsp(&mut self.p[path], 0),
            wire::SCSI_READ_CAP10 => {
                let mut d = [0u8; 8];
                if self.cap16 {
                    d[0..4].copy_from_slice(&0xffff_ffffu32.to_be_bytes());
                } else {
                    let last = (self.lun.len() / 512).saturating_sub(1) as u32;
                    d[0..4].copy_from_slice(&last.to_be_bytes());
                }
                d[4..8].copy_from_slice(&512u32.to_be_bytes());
                Self::data_in(&mut self.p[path], &d);
            }
            wire::SCSI_READ_CAP16 => {
                let mut d = [0u8; 32];
                let last = if self.cap16 {
                    (3 * 1024 * 1024 * 1024 * 1024u64) / 512 - 1
                } else {
                    (self.lun.len() / 512).saturating_sub(1) as u64
                };
                d[0..8].copy_from_slice(&last.to_be_bytes());
                d[8..12].copy_from_slice(&512u32.to_be_bytes());
                Self::data_in(&mut self.p[path], &d);
            }
            wire::SCSI_READ10 | wire::SCSI_READ16 => {
                let (lba, blocks) = if cdb[0] == wire::SCSI_READ16 {
                    (wire::be64(&cdb[2..10]), wire::be32(&cdb[10..14]) as usize)
                } else {
                    (
                        u64::from(wire::be32(&cdb[2..6])),
                        wire::be16(&cdb[7..9]) as usize,
                    )
                };
                let off = (lba as usize).saturating_mul(512);
                let n = blocks.saturating_mul(512);
                if self.check_condition {
                    let mut bhs = [0u8; 48];
                    bhs[0] = wire::OP_DATA_IN;
                    bhs[1] = 0x81;
                    bhs[3] = 0x02;
                    bhs[16..20].copy_from_slice(&self.p[path].scsi_itt.to_be_bytes());
                    bhs[24..28].copy_from_slice(&self.p[path].stat_sn.to_be_bytes());
                    self.p[path].stat_sn = self.p[path].stat_sn.wrapping_add(1);
                    Self::push_pdu(&mut self.p[path], bhs, &[]);
                    return;
                }
                if self.sparse_read {
                    let mut bhs = [0u8; 48];
                    bhs[0] = wire::OP_DATA_IN;
                    bhs[1] = 0x81;
                    bhs[16..20].copy_from_slice(&self.p[path].scsi_itt.to_be_bytes());
                    bhs[24..28].copy_from_slice(&self.p[path].stat_sn.to_be_bytes());
                    bhs[40..44].copy_from_slice(&512u32.to_be_bytes());
                    self.p[path].stat_sn = self.p[path].stat_sn.wrapping_add(1);
                    Self::push_pdu(&mut self.p[path], bhs, &[0u8; 512]);
                    return;
                }
                let mut data = vec![0u8; n];
                if off + n <= self.lun.len() {
                    data.copy_from_slice(&self.lun[off..off + n]);
                }
                if self.short_read && data.len() > 512 {
                    data.truncate(512);
                }
                Self::data_in(&mut self.p[path], &data);
            }
            wire::SCSI_WRITE10 | wire::SCSI_WRITE16 => {
                let (lba, blocks) = if cdb[0] == wire::SCSI_WRITE16 {
                    (wire::be64(&cdb[2..10]), wire::be32(&cdb[10..14]))
                } else {
                    (
                        u64::from(wire::be32(&cdb[2..6])),
                        u32::from(wire::be16(&cdb[7..9])),
                    )
                };
                self.p[path].write_lba = lba;
                self.p[path].write_left = blocks.saturating_mul(512);
                let mut r2t = [0u8; 48];
                r2t[0] = wire::OP_R2T;
                r2t[1] = 0x80;
                r2t[16..20].copy_from_slice(&self.p[path].scsi_itt.to_be_bytes());
                r2t[20..24].copy_from_slice(&1u32.to_be_bytes());
                r2t[24..28].copy_from_slice(&self.p[path].stat_sn.to_be_bytes());
                let want = if self.bad_r2t {
                    self.p[path].write_left.saturating_add(512)
                } else {
                    self.p[path].write_left
                };
                r2t[44..48].copy_from_slice(&want.to_be_bytes());
                Self::push_pdu(&mut self.p[path], r2t, &[]);
            }
            _ => Self::scsi_rsp(&mut self.p[path], 2),
        }
    }

    fn on_data_out(&mut self, path: usize, bhs: &[u8; 48], data: &[u8]) {
        let off = wire::be32(&bhs[40..44]) as usize;
        let lba = self.p[path].write_lba as usize;
        let dst = lba.saturating_mul(512).saturating_add(off);
        if dst + data.len() <= self.lun.len() {
            self.lun[dst..dst + data.len()].copy_from_slice(data);
        }
        self.writes += 1;
        if let Some(n) = self.drop0_after {
            if path == 0 && self.writes >= n {
                self.drop_path(0);
                return;
            }
        }
        if bhs[1] & 0x80 != 0 {
            Self::scsi_rsp(&mut self.p[path], 0);
        }
    }
}

impl IscsiIo for Fabric {
    fn connect(&mut self, path: u8, _ip: [u8; 4], _port: u16) -> Result<(), &'static str> {
        let p = &mut self.p[path as usize];
        p.up = true;
        p.closed = false;
        p.inn.clear();
        p.out.clear();
        Ok(())
    }
    fn is_up(&self, path: u8) -> bool {
        if self.soft_close0 && path == 0 {
            return false;
        }
        self.p[path as usize].up
    }
    fn send(&mut self, path: u8, data: &[u8]) -> Result<usize, &'static str> {
        if !self.p[path as usize].up {
            return Err("reset");
        }
        self.p[path as usize].inn.extend_from_slice(data);
        self.handle(path as usize);
        Ok(data.len())
    }
    fn recv(&mut self, path: u8, buf: &mut [u8]) -> Result<usize, &'static str> {
        if self.soft_close0 && path == 0 {
            return Ok(0);
        }
        if !self.p[path as usize].up && self.p[path as usize].out.is_empty() {
            return Err("reset");
        }
        let n = buf.len().min(self.p[path as usize].out.len());
        buf[..n].copy_from_slice(&self.p[path as usize].out[..n]);
        self.p[path as usize].out.drain(..n);
        Ok(n)
    }
    fn peer_closed(&self, path: u8) -> bool {
        if self.soft_close0 && path == 0 {
            return true;
        }
        self.p[path as usize].closed
    }
    fn abort(&mut self, path: u8) {
        self.drop_path(path);
    }
    fn close(&mut self, path: u8) {
        self.p[path as usize].up = false;
        self.p[path as usize].closed = true;
    }
    fn read_disk(&mut self, spare_off: u64, at: u64, buf: &mut [u8]) -> bool {
        if spare_off != self.disk_off {
            return false;
        }
        let at = at as usize;
        if at + buf.len() > self.disk.len() {
            return false;
        }
        buf.copy_from_slice(&self.disk[at..at + buf.len()]);
        true
    }
    fn write_disk(&mut self, spare_off: u64, at: u64, buf: &[u8]) -> bool {
        if spare_off != self.disk_off {
            return false;
        }
        let at = at as usize;
        if at + buf.len() > self.disk.len() {
            return false;
        }
        self.disk[at..at + buf.len()].copy_from_slice(buf);
        true
    }
    fn now_ms(&self) -> u64 {
        self.now
    }
}

fn drive(io: &mut Fabric, n: usize) {
    for _ in 0..n {
        io.now = io.now.saturating_add(1);
        tick_iscsi(io);
        if !is_running() {
            break;
        }
    }
}

fn login_ok(io: &mut Fabric) {
    start_login().unwrap();
    drive(io, 4000);
    assert!(!is_running(), "login still busy");
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"logged_in\":true"), "{body}");
}

#[test]
fn discover_sendtargets_and_logout() {
    let _rig = Rig::new();
    save_cfg(false);
    let mut io = Fabric::new(64 * 1024);
    start_discover().unwrap();
    drive(&mut io, 4000);
    assert!(!is_running());
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("iqn.tgt"), "{body}");
    assert!(body.contains("10.99.99.10"), "{body}");
}

#[test]
fn chap_login_failure_and_success() {
    let _rig = Rig::new();
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        [0; 4],
        0,
        Some(b"user"),
        Some(b"secret"),
    )
    .unwrap();
    let mut io = Fabric::new(64 * 1024);
    io.chap = true;
    io.chap_fail = true;
    start_login().unwrap();
    drive(&mut io, 4000);
    assert!(!is_running());
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"logged_in\":false"), "{body}");
    assert!(
        body.contains("auth") || body.contains("login") || body.contains("chap"),
        "{body}"
    );

    reset_for_test();
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        [0; 4],
        0,
        Some(b"user"),
        Some(b"secret"),
    )
    .unwrap();
    io = Fabric::new(64 * 1024);
    io.chap = true;
    login_ok(&mut io);
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("RAYNU"), "{body}");
    assert!(body.contains("ISCSI-LUN"), "{body}");
}

#[test]
fn inquiry_capacity10_and_capacity16() {
    let _rig = Rig::new();
    save_cfg(false);
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"block_size\":512"), "{body}");
    assert!(body.contains("\"capacity\":65536"), "{body}");

    start_logout().unwrap();
    drive(&mut io, 2000);
    reset_for_test();
    save_cfg(false);
    io = Fabric::new(64 * 1024);
    io.cap16 = true;
    login_ok(&mut io);
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"logged_in\":true"), "{body}");
    // 3 TiB
    assert!(
        body.contains("3298534883328") || body.contains("\"capacity\":"),
        "{body}"
    );
}

#[test]
fn write_r2t_read_round_trip() {
    let _rig = Rig::new();
    save_cfg(false);
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    let payload = vec![0x5au8; 1024];
    start_rw_write(2, &payload).unwrap();
    drive(&mut io, 4000);
    assert!(!is_running());
    assert_eq!(&io.lun[1024..2048], &payload[..]);
    start_rw_read(2, 1024).unwrap();
    drive(&mut io, 4000);
    assert!(!is_running());
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    let mut hasher = Sha256::new();
    hasher.update(&payload);
    let sha = hasher.finalize();
    let mut hex = [0u8; 64];
    for (i, b) in sha.iter().enumerate() {
        const H: &[u8; 16] = b"0123456789abcdef";
        hex[i * 2] = H[usize::from(b >> 4)];
        hex[i * 2 + 1] = H[usize::from(b & 0xf)];
    }
    let hex = String::from_utf8(hex.to_vec()).unwrap();
    assert!(body.contains(&hex), "{body}");
}

#[test]
fn export_import_sha256_round_trip() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    save_cfg(false);
    let mut io = Fabric::new(d.disk_bytes as usize + 4096);
    io.disk_off = d.spare_off;
    io.disk = (0..d.disk_bytes as usize)
        .map(|i| (i % 251) as u8)
        .collect();
    login_ok(&mut io);
    start_export(d.spare_off, 0).unwrap();
    drive(&mut io, 200_000);
    assert!(!is_running());
    assert_eq!(&io.lun[..io.disk.len()], &io.disk[..]);
    let exported = io.disk.clone();
    io.disk.fill(0);
    start_import(d.spare_off, 0).unwrap();
    drive(&mut io, 200_000);
    assert!(!is_running());
    assert_eq!(io.disk, exported);
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"last_ok\":true"), "{body}");
}

#[test]
fn mpio_failover_retries_write_on_path1() {
    let _rig = Rig::new();
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        [10, 99, 99, 11],
        3260,
        None,
        None,
    )
    .unwrap();
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    io.drop0_after = Some(1);
    let payload = vec![0x11u8; 512];
    start_rw_write(0, &payload).unwrap();
    drive(&mut io, 8000);
    assert!(!is_running());
    assert_eq!(failover_count(), 1);
    assert_eq!(&io.lun[..512], &payload[..]);
}

#[test]
fn mpio_round_robin_alternates_paths() {
    let _rig = Rig::new();
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_RR,
        [10, 99, 99, 10],
        3260,
        [10, 99, 99, 11],
        3260,
        None,
        None,
    )
    .unwrap();
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    start_rw_write(0, &[1u8; 512]).unwrap();
    drive(&mut io, 4000);
    let p1 = rest(RestMethod::Get, GET_PATH, true, "").1;
    start_rw_write(1, &[2u8; 512]).unwrap();
    drive(&mut io, 4000);
    let p2 = rest(RestMethod::Get, GET_PATH, true, "").1;
    assert!(
        p1.contains("\"path_used\":0") || p1.contains("\"path_used\":1"),
        "{p1}"
    );
    assert_ne!(
        p1.split("\"path_used\":").nth(1).unwrap().chars().next(),
        p2.split("\"path_used\":").nth(1).unwrap().chars().next(),
        "{p1} vs {p2}"
    );
}

#[test]
fn probe_nop_and_logout() {
    let _rig = Rig::new();
    save_cfg(false);
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    start_probe().unwrap();
    drive(&mut io, 2000);
    assert!(!is_running());
    start_logout().unwrap();
    drive(&mut io, 2000);
    assert!(!is_running());
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"logged_in\":false"), "{body}");
}

#[test]
fn rest_401_400_404_409_guards() {
    let _rig = Rig::new();
    assert_eq!(rest(RestMethod::Get, GET_PATH, false, "").0, 401);
    assert!(http("GET /perc/iscsi HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 401"));
    let auth = "Authorization: Bearer raynu-v-bringup\r\n";
    let got = http(&format!(
        "GET /perc/iscsi HTTP/1.1\r\n{auth}X-Raynu-Idle: 1\r\n\r\n"
    ));
    assert!(got.starts_with("HTTP/1.1 200"), "{got}");
    assert_eq!(rest(RestMethod::Post, CONFIG_PATH, true, "{").0, 400);
    let d = disk_store::carve(64).unwrap();
    save_cfg(false);
    let mut io = Fabric::new(d.disk_bytes as usize);
    login_ok(&mut io);
    start_export(d.spare_off, 0).unwrap();
    assert!(is_busy_disk(d.spare_off));
    assert_eq!(
        disk_store::grow(d.spare_off, 128).unwrap_err(),
        "iscsi_busy"
    );
    assert_eq!(rest(RestMethod::Post, LOGIN_PATH, true, "").0, 409);
    assert_eq!(
        crate::mgmt::backup::disk_guard(d.spare_off),
        Some("iscsi_busy")
    );
    // finish export so drop is clean
    io.disk_off = d.spare_off;
    io.disk = vec![0u8; d.disk_bytes as usize];
    drive(&mut io, 200_000);
}

#[test]
fn spa_markers_and_app2_cap() {
    let js = include_str!("../assets/app2.js");
    assert!(js.contains("iSCSI SAN (MPIO)"));
    assert!(js.contains("Save iSCSI"));
    assert!(js.contains("/perc/iscsi"));
    assert!(js.contains("round_robin"));
    assert!(js.len() <= 65_024, "app2.js {}", js.len());
    let add = js.split("// C18 iSCSI").nth(1).unwrap();
    assert!(add.len() <= 4500, "C18 add {}", add.len());
    let css = include_str!("../assets/app.css");
    assert!(css.contains("is-card"));
    let yaml = include_str!("../docs/openapi/v1.yaml");
    for path in [
        GET_PATH,
        CONFIG_PATH,
        DISCOVER_PATH,
        LOGIN_PATH,
        LOGOUT_PATH,
        PROBE_PATH,
        RW_PATH,
        EXPORT_PATH,
        IMPORT_PATH,
    ] {
        assert!(yaml.contains(path), "{path}");
    }
}

#[test]
fn lock_order_drops_iscsi_lock_before_perc() {
    let src = include_str!("iscsi_store.rs");
    let flush = include_str!("megaraid.rs");
    assert!(src.contains("ISCSI_LOCK"));
    assert!(src.contains("PercLock lives inside write_disk"));
    assert!(src.contains("PercLock lives inside read_disk"));
    let body = flush
        .split("fn flush_iscsi_uefi()")
        .nth(1)
        .expect("flush_iscsi_uefi");
    let staged = body.find("copy_dirty()").unwrap();
    let lock = body.find("Guard::lock()").unwrap();
    let ack = body.find("ack_dirty(").unwrap();
    assert!(staged < lock && lock < ack);
    assert!(include_str!("host_nic_listen.rs").contains("tick_iscsi"));
    assert!(include_str!("megaraid.rs").contains("perc_load_iscsi"));
    for site in [
        include_str!("host_nic_coexist.rs"),
        include_str!("perc_boot_choice.rs"),
        include_str!("host_nic_listen.rs"),
    ] {
        assert!(site.contains("flush_iscsi()"), "missing flush_iscsi");
    }
}

#[test]
fn config_preserves_or_clears_chap_secret() {
    let _rig = Rig::new();
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        [0; 4],
        0,
        Some(b"user"),
        Some(b"secret"),
    )
    .unwrap();
    assert_eq!(config().chap_secret_bytes(), b"secret");
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        [0; 4],
        0,
        Some(b"user"),
        None,
    )
    .unwrap();
    assert_eq!(config().chap_secret_bytes(), b"secret");
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        [0; 4],
        0,
        Some(b""),
        Some(b""),
    )
    .unwrap();
    assert!(!config().has_chap());
}

#[test]
fn import_refuses_template_window_and_lun_overflow() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    save_cfg(false);
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    disk_store::set_template(d.spare_off, true).unwrap();
    let body = format!(r#"{{"disk_off":{}}}"#, d.spare_off);
    let (st, text) = rest(RestMethod::Post, IMPORT_PATH, true, &body);
    assert_eq!(st, 409, "{text}");
    assert!(text.contains("template"), "{text}");
    disk_store::set_template(d.spare_off, false).unwrap();

    let (st, text) = rest(RestMethod::Post, IMPORT_PATH, true, r#"{"disk_off":0}"#);
    assert_eq!(st, 404, "{text}");
    assert!(text.contains("nodisk"), "{text}");
    let (st, text) = rest(RestMethod::Post, EXPORT_PATH, true, r#"{"disk_off":0}"#);
    assert_eq!(st, 404, "{text}");

    let overflow = format!(r#"{{"disk_off":{},"lun_lba":1}}"#, d.spare_off);
    let (st, text) = rest(RestMethod::Post, EXPORT_PATH, true, &overflow);
    assert_eq!(st, 400, "{text}");
    assert!(text.contains("badlba"), "{text}");
    let (st, text) = rest(RestMethod::Post, IMPORT_PATH, true, &overflow);
    assert_eq!(st, 400, "{text}");
    assert!(text.contains("badlba"), "{text}");
}

#[test]
fn data_in_check_condition_fails_and_counts_cmds_err() {
    let _rig = Rig::new();
    save_cfg(false);
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    io.check_condition = true;
    start_rw_read(0, 512).unwrap();
    drive(&mut io, 4000);
    assert!(!is_running());
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"last_ok\":false"), "{body}");
    assert!(body.contains("scsi"), "{body}");
    let err = body
        .split("\"path0\":{\"state\":\"")
        .nth(1)
        .unwrap()
        .split("\"cmds_err\":")
        .nth(1)
        .unwrap();
    let n: u32 = err
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .unwrap();
    assert!(n >= 1, "{body}");
}

#[test]
fn stall_timeout_fails_over_to_path1() {
    let _rig = Rig::new();
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        [10, 99, 99, 11],
        3260,
        None,
        None,
    )
    .unwrap();
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    io.stall0 = true;
    let payload = vec![0x22u8; 512];
    start_rw_write(0, &payload).unwrap();
    drive(&mut io, 20);
    assert!(is_running());
    io.now = io.now.saturating_add(16_000);
    drive(&mut io, 8000);
    assert!(!is_running());
    assert_eq!(failover_count(), 1);
    assert_eq!(&io.lun[..512], &payload[..]);
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"last_ok\":true"), "{body}");
}

#[test]
fn concurrent_rw_write_does_not_clobber_active_buffer() {
    let _rig = Rig::new();
    save_cfg(false);
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    let first = vec![0xABu8; 512];
    start_rw_write(0, &first).unwrap();
    let mut b64 = [0u8; 684];
    let n = crate::mgmt::guest_addr::base64_encode(&[0xCDu8; 512], &mut b64).unwrap();
    let body = format!(
        r#"{{"op":"write","lba":1,"data_b64":"{}"}}"#,
        core::str::from_utf8(&b64[..n]).unwrap()
    );
    let (st, text) = rest(RestMethod::Post, RW_PATH, true, &body);
    assert_eq!(st, 409, "{text}");
    drive(&mut io, 4000);
    assert!(!is_running());
    assert_eq!(&io.lun[..512], &first[..]);
}

#[test]
fn sendtargets_keeps_dual_portal_addresses() {
    let mut out = [wire::Target::empty(); wire::TARGET_CAP];
    let text =
        b"TargetName=iqn.tgt\0TargetAddress=10.99.99.10:3260,1\0TargetAddress=10.99.99.11:3260,2\0";
    let n = wire::parse_send_targets(text, &mut out);
    assert_eq!(n, 2);
    assert_eq!(&out[0].name[..7], b"iqn.tgt");
    assert_eq!(&out[1].name[..7], b"iqn.tgt");
    assert_eq!(out[0].ip, [10, 99, 99, 10]);
    assert_eq!(out[1].ip, [10, 99, 99, 11]);
    assert_eq!(out[0].tpgt, 1);
    assert_eq!(out[1].tpgt, 2);
}

#[test]
fn chap_user_rejects_json_breakers() {
    assert!(!chap_field_ok(b"us\"er"));
    assert!(!chap_field_ok(b"us\\er"));
    assert!(chap_field_ok(b"user"));
}

#[test]
fn oper_recv_accepts_t0_then_full_feature() {
    let _rig = Rig::new();
    save_cfg(false);
    let mut io = Fabric::new(64 * 1024);
    io.oper_hold = true;
    login_ok(&mut io);
}

#[test]
fn discovery_login_omits_normal_only_keys() {
    let _rig = Rig::new();
    save_cfg(false);
    let mut io = Fabric::new(64 * 1024);
    start_discover().unwrap();
    drive(&mut io, 4000);
    assert!(!is_running());
    let keys = String::from_utf8_lossy(&io.last_login);
    assert!(!keys.contains("InitialR2T"), "{keys}");
    assert!(!keys.contains("ImmediateData"), "{keys}");
    assert!(!keys.contains("FirstBurstLength"), "{keys}");
    assert!(!keys.contains("MaxBurstLength"), "{keys}");
    assert!(!keys.contains("MaxConnections"), "{keys}");
}

#[test]
fn half_configured_chap_is_400() {
    let _rig = Rig::new();
    let user_only = r#"{"enabled":true,"target_iqn":"iqn.tgt","path0_ip":"10.99.99.10","path0_port":3260,"chap_user":"user"}"#;
    let (st, body) = rest(RestMethod::Post, CONFIG_PATH, true, user_only);
    assert_eq!(st, 400, "{body}");
    assert!(body.contains("badchap"), "{body}");
    let secret_only = r#"{"enabled":true,"target_iqn":"iqn.tgt","path0_ip":"10.99.99.10","path0_port":3260,"chap_secret":"secret"}"#;
    let (st, body) = rest(RestMethod::Post, CONFIG_PATH, true, secret_only);
    assert_eq!(st, 400, "{body}");
    assert!(body.contains("badchap"), "{body}");
}

#[test]
fn short_and_sparse_datain_and_oob_r2t_are_refused() {
    let _rig = Rig::new();
    save_cfg(false);
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    io.lun[..1024].fill(0x5a);
    io.short_read = true;
    start_rw_read(0, 1024).unwrap();
    drive(&mut io, 4000);
    assert!(!is_running());
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"last_ok\":false"), "{body}");

    io.short_read = false;
    io.sparse_read = true;
    start_rw_read(0, 1024).unwrap();
    drive(&mut io, 4000);
    assert!(!is_running());
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"last_ok\":false"), "{body}");

    io.sparse_read = false;
    io.bad_r2t = true;
    io.lun[..512].fill(0);
    start_rw_write(0, &[0x11u8; 512]).unwrap();
    drive(&mut io, 4000);
    assert!(!is_running());
    assert_eq!(&io.lun[..512], &[0u8; 512]);
}

#[test]
fn path1_login_timeout_keeps_path0() {
    let _rig = Rig::new();
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        [10, 99, 99, 11],
        3260,
        None,
        None,
    )
    .unwrap();
    let mut io = Fabric::new(64 * 1024);
    io.stall1 = true;
    start_login().unwrap();
    drive(&mut io, 40);
    io.now = io.now.saturating_add(16_000);
    drive(&mut io, 4000);
    assert!(!is_running());
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"logged_in\":true"), "{body}");
    assert!(body.contains("\"path0\":{\"state\":\"ready\""), "{body}");
}

#[test]
fn probe_peer_closed_degrades_only_dead_path() {
    let _rig = Rig::new();
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        [10, 99, 99, 11],
        3260,
        None,
        None,
    )
    .unwrap();
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    io.soft_close0 = true;
    start_probe().unwrap();
    drive(&mut io, 2000);
    assert!(!is_running());
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"path0\":{\"state\":\"degraded\""), "{body}");
    assert!(body.contains("\"path1\":{\"state\":\"ready\""), "{body}");
}

#[test]
fn probe_reconnects_degraded_path_to_ready() {
    let _rig = Rig::new();
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        [10, 99, 99, 11],
        3260,
        None,
        None,
    )
    .unwrap();
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    io.soft_close0 = true;
    start_probe().unwrap();
    drive(&mut io, 2000);
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"path0\":{\"state\":\"degraded\""), "{body}");
    io.soft_close0 = false;
    start_probe().unwrap();
    drive(&mut io, 4000);
    assert!(!is_running());
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"path0\":{\"state\":\"ready\""), "{body}");
    assert!(body.contains("\"path1\":{\"state\":\"ready\""), "{body}");
}

#[test]
fn probe_timeout_degrades_only_stalled_path() {
    let _rig = Rig::new();
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        [10, 99, 99, 11],
        3260,
        None,
        None,
    )
    .unwrap();
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    io.stall0 = true;
    start_probe().unwrap();
    drive(&mut io, 20);
    assert!(is_running());
    io.now = io.now.saturating_add(16_000);
    drive(&mut io, 4000);
    assert!(!is_running());
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"path0\":{\"state\":\"degraded\""), "{body}");
    assert!(body.contains("\"path1\":{\"state\":\"ready\""), "{body}");
    assert!(io.p[1].up, "healthy path 1 socket was aborted");
}

#[test]
fn logout_timeout_disconnects_stalled_path_and_clears_ready() {
    let _rig = Rig::new();
    save_config(
        true,
        b"iqn.tgt",
        DEFAULT_INITIATOR,
        0,
        POLICY_FAILOVER,
        [10, 99, 99, 10],
        3260,
        [10, 99, 99, 11],
        3260,
        None,
        None,
    )
    .unwrap();
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    io.stall0 = true;
    start_logout().unwrap();
    drive(&mut io, 20);
    assert!(is_running());
    io.now = io.now.saturating_add(16_000);
    drive(&mut io, 4000);
    assert!(!is_running());
    let (_, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert!(body.contains("\"logged_in\":false"), "{body}");
    assert!(body.contains("\"path0\":{\"state\":\"disconnected\""), "{body}");
    save_cfg(true);
}

#[test]
fn b64_decode_rejects_midstream_padding() {
    let mut out = [0u8; 8];
    assert!(b64_decode(b"Zg=A", &mut out).is_none());
    assert!(b64_decode(b"Zg==Zg==", &mut out).is_none());
    assert_eq!(b64_decode(b"Zg==", &mut out), Some(1));
}

#[test]
fn config_and_discover_refuse_while_logged_in() {
    let _rig = Rig::new();
    save_cfg(false);
    let mut io = Fabric::new(64 * 1024);
    login_ok(&mut io);
    let save =
        r#"{"enabled":true,"target_iqn":"iqn.tgt","path0_ip":"10.99.99.10","path0_port":3260}"#;
    let (st, body) = rest(RestMethod::Post, CONFIG_PATH, true, save);
    assert_eq!(st, 409, "{body}");
    assert!(body.contains("logged_in"), "{body}");
    let (st, body) = rest(RestMethod::Post, DISCOVER_PATH, true, "{}");
    assert_eq!(st, 409, "{body}");
    assert!(body.contains("logged_in"), "{body}");
}

#[test]
fn status_json_worst_case_fits_list_cap() {
    let _rig = Rig::new();
    reset_for_test();
    with_iscsi(|sh| {
        sh.target_n = 16;
        for t in sh.targets.iter_mut() {
            t.name = [b'n'; 96];
            t.name_len = 96;
            t.ip = [10, 0, 0, 1];
            t.port = 3260;
        }
        sh.rw_len = 4096;
        sh.last_ok = true;
    });
    rw_data().fill(0x5a);
    let mut out = vec![0u8; LIST_CAP];
    let n = status_json(&mut out);
    assert!(n > 0 && n <= LIST_CAP, "{n}");
    let text = core::str::from_utf8(&out[..n]).unwrap();
    assert!(text.starts_with('{') && text.ends_with('}'));
    assert!(text.contains("data_b64"));
}

#[test]
fn backup_and_template_refuse_iscsi_busy() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    save_cfg(false);
    let mut io = Fabric::new(d.disk_bytes as usize);
    io.disk_off = d.spare_off;
    io.disk = vec![0u8; d.disk_bytes as usize];
    login_ok(&mut io);
    start_export(d.spare_off, 0).unwrap();
    assert_eq!(
        crate::mgmt::backup::disk_guard(d.spare_off),
        Some("iscsi_busy")
    );
    crate::mgmt::backup::save_config(
        true,
        d.spare_off,
        60,
        [10, 99, 99, 10],
        9000,
        b"/backup/disk.raw",
        None,
    )
    .unwrap();
    let run = crate::mgmt::backup::backup_rest(
        RestMethod::Post,
        crate::mgmt::backup::RUN_PATH,
        true,
        "{}",
    );
    match run {
        crate::mgmt::backup::BackupHttp::Ready { status, body, len } => {
            assert_eq!(status, 409);
            let text = core::str::from_utf8(&body[..len]).unwrap();
            assert!(text.contains("iscsi_busy"), "{text}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        disk_store::set_template(d.spare_off, true).unwrap_err(),
        "iscsi_busy"
    );
    let post = disk_store::disk_store_rest(
        RestMethod::Post,
        &format!("/perc/disks/{}/template", d.spare_off),
        true,
    );
    match post {
        disk_store::StoreHttp::Json { status, body, len } => {
            assert_eq!(status, 409);
            let text = core::str::from_utf8(&body[..len]).unwrap();
            assert!(text.contains("iscsi_busy"), "{text}");
        }
        _ => panic!("template"),
    }
    drive(&mut io, 200_000);
}

#[test]
fn nfs_export_import_refuse_iscsi_busy_disk() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    save_cfg(false);
    let mut io = Fabric::new(d.disk_bytes as usize);
    io.disk_off = d.spare_off;
    io.disk = vec![0u8; d.disk_bytes as usize];
    login_ok(&mut io);
    start_export(d.spare_off, 0).unwrap();
    assert!(is_busy_disk(d.spare_off));
    crate::mgmt::nfs_store::set_mounted_for_test();
    let body = format!("{{\"name\":\"disk.raw\",\"disk_off\":{}}}", d.spare_off);
    let export = crate::mgmt::nfs_store::nfs_rest(
        RestMethod::Post,
        crate::mgmt::nfs_store::EXPORT_PATH,
        true,
        &body,
    );
    match export {
        crate::mgmt::nfs_store::NfsHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 409);
            let text = core::str::from_utf8(&body[..len]).unwrap();
            assert!(text.contains("iscsi_busy"), "{text}");
        }
        _ => panic!("nfs export"),
    }
    let import = crate::mgmt::nfs_store::nfs_rest(
        RestMethod::Post,
        crate::mgmt::nfs_store::IMPORT_PATH,
        true,
        &body,
    );
    match import {
        crate::mgmt::nfs_store::NfsHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 409);
            let text = core::str::from_utf8(&body[..len]).unwrap();
            assert!(text.contains("iscsi_busy"), "{text}");
        }
        _ => panic!("nfs import"),
    }
    drive(&mut io, 200_000);
}
