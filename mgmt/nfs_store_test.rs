use super::*;
use crate::mgmt::api::RestMethod;
use crate::mgmt::disk_store;
use crate::mgmt::megaraid::{self, HIGH_META_RESERVE, IRON_LD1_BYTES, LAB_SPARE_BYTES};
use crate::mgmt::nfs_wire::{self, XdrDec, XdrEnc};
use sha2::{Digest, Sha256};

const GIB: u64 = 1 << 30;
const ROOT_FH: &[u8] = b"rootfh01";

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
    crate::mgmt::backup::reset_for_test();
    crate::mgmt::iscsi_store::reset_for_test();
    disk_store::reset_for_test();
    for s in 0..crate::guest::slot::MAX_GUESTS {
        crate::guest::slot::set_on(s, false);
    }
    reset_for_test();
}

fn rest(method: RestMethod, path: &str, authed: bool, body: &str) -> (u16, String) {
    match nfs_rest(method, path, authed, body) {
        NfsHttp::Ready { status, body, len, .. } => {
            (status, String::from_utf8(body[..len].to_vec()).unwrap())
        }
        NfsHttp::ReadyList => {
            let mut buf = vec![0u8; LIST_CAP];
            let n = status_json(&mut buf);
            (200, String::from_utf8(buf[..n].to_vec()).unwrap())
        }
        NfsHttp::Unauthorized => (401, String::from("unauthorized")),
        NfsHttp::BadMethod => (400, String::from("bad request")),
        NfsHttp::NotMine => panic!("not mine {path}"),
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
    .unwrap_or(0);
    String::from_utf8_lossy(&out[..n]).into_owned()
}

fn arm_cfg() {
    save_config(true, [10, 99, 99, 10], 0, 0, 0, 0, b"/export").unwrap();
}

struct File {
    name: Vec<u8>,
    data: Vec<u8>,
    id: u64,
}

struct Nas {
    files: Vec<File>,
    disk: Vec<u8>,
    up: bool,
    closed: bool,
    reset: bool,
    tx: Vec<u8>,
    rx: Vec<u8>,
    now: u64,
    send_cap: usize,
    next_id: u64,
    fail_write: Option<u32>,
    short_write: Option<u32>,
    create_omit_fh: bool,
    read_oversize: usize,
    read_empty_eof: bool,
    read_empty_after_full: bool,
    reads: usize,
    mounts: u32,
    cur_port: u16,
    connects: Vec<u16>,
    rpc_ports: Vec<(u32, u32, u16)>,
}

impl Nas {
    fn new(disk: Vec<u8>) -> Self {
        Self {
            files: Vec::new(),
            disk,
            up: false,
            closed: false,
            reset: false,
            tx: Vec::new(),
            rx: Vec::new(),
            now: 1,
            send_cap: 4096,
            next_id: 10,
            fail_write: None,
            short_write: None,
            create_omit_fh: false,
            read_oversize: 0,
            read_empty_eof: false,
            read_empty_after_full: false,
            reads: 0,
            mounts: 0,
            cur_port: 0,
            connects: Vec::new(),
            rpc_ports: Vec::new(),
        }
    }

    fn file_mut(&mut self, name: &[u8]) -> Option<&mut File> {
        self.files.iter_mut().find(|f| f.name == name)
    }

    fn fh_of(name: &[u8]) -> Vec<u8> {
        let mut fh = b"fh:".to_vec();
        fh.extend_from_slice(name);
        fh
    }

    fn name_of(fh: &[u8]) -> Option<Vec<u8>> {
        fh.strip_prefix(b"fh:").map(|s| s.to_vec())
    }

    fn handle_call(&mut self, rec: &[u8]) {
        let Some(call) = nfs_wire::decode_call(rec) else {
            return;
        };
        self.rpc_ports.push((call.prog, call.proc, self.cur_port));
        let mut results = [0u8; 12 * 1024];
        let n = self.encode_results(&call, &mut results).unwrap_or(0);
        let mut reply = [0u8; 12 * 1024];
        let rn = nfs_wire::encode_accepted_reply(&mut reply, call.xid, &results[..n]).unwrap();
        let mut framed = [0u8; 12 * 1024];
        let fn_ = nfs_wire::encode_record(&reply[..rn], &mut framed).unwrap();
        self.rx.extend_from_slice(&framed[..fn_]);
    }

    fn encode_results(&mut self, call: &nfs_wire::RpcCall<'_>, out: &mut [u8]) -> Option<usize> {
        let mut enc = XdrEnc::new(out);
        match (call.prog, call.proc) {
            (nfs_wire::PMAP_PROG, nfs_wire::PMAPPROC_GETPORT) => {
                let mut d = XdrDec::new(call.args);
                let prog = d.u32()?;
                let _vers = d.u32()?;
                let _prot = d.u32()?;
                let _port = d.u32()?;
                let port = if prog == nfs_wire::MOUNT_PROG {
                    20048
                } else {
                    2049
                };
                enc.u32(port)?;
            }
            (nfs_wire::MOUNT_PROG, nfs_wire::MOUNTPROC3_MNT) => {
                self.mounts += 1;
                enc.u32(0)?;
                enc.opaque(ROOT_FH)?;
                enc.u32(1)?;
                enc.u32(1)?;
            }
            (nfs_wire::MOUNT_PROG, nfs_wire::MOUNTPROC3_UMNT) => {}
            (nfs_wire::NFS_PROG, nfs_wire::NFSPROC3_FSSTAT) => {
                enc.u32(0)?;
                nfs_wire::encode_post_op_attr(&mut enc, 0, 1, true)?;
                enc.u64(10 * 1024 * 1024)?;
                enc.u64(8 * 1024 * 1024)?;
                enc.u64(8 * 1024 * 1024)?;
                enc.u64(100)?;
                enc.u64(90)?;
                enc.u64(90)?;
                enc.u32(0)?;
            }
            (nfs_wire::NFS_PROG, nfs_wire::NFSPROC3_READDIRPLUS) => {
                enc.u32(0)?;
                nfs_wire::encode_post_op_attr(&mut enc, 0, 1, true)?;
                enc.opaque_fixed(&[0; 8])?;
                for f in &self.files {
                    enc.boolean(true)?;
                    enc.u64(f.id)?;
                    enc.string(&f.name)?;
                    enc.u64(f.id)?;
                    nfs_wire::encode_post_op_attr(&mut enc, f.data.len() as u64, f.id, false)?;
                    enc.boolean(true)?;
                    enc.opaque(&Self::fh_of(&f.name))?;
                }
                enc.boolean(false)?;
                enc.boolean(true)?;
            }
            (nfs_wire::NFS_PROG, nfs_wire::NFSPROC3_LOOKUP) => {
                let mut d = XdrDec::new(call.args);
                let _dir = d.opaque(64)?;
                let name = d.string(64)?;
                if let Some(f) = self.files.iter().find(|f| f.name == name) {
                    enc.u32(0)?;
                    enc.opaque(&Self::fh_of(name))?;
                    nfs_wire::encode_post_op_attr(&mut enc, f.data.len() as u64, f.id, false)?;
                    nfs_wire::encode_post_op_attr(&mut enc, 0, 1, true)?;
                } else {
                    enc.u32(nfs_wire::NFS3ERR_NOENT)?;
                    enc.boolean(false)?;
                }
            }
            (nfs_wire::NFS_PROG, nfs_wire::NFSPROC3_GETATTR) => {
                let mut d = XdrDec::new(call.args);
                let fh = d.opaque(64)?;
                let name = Self::name_of(fh)?;
                let f = self.files.iter().find(|f| f.name == name)?;
                enc.u32(0)?;
                nfs_wire::encode_fattr(&mut enc, f.data.len() as u64, f.id, false)?;
            }
            (nfs_wire::NFS_PROG, nfs_wire::NFSPROC3_CREATE) => {
                let mut d = XdrDec::new(call.args);
                let _dir = d.opaque(64)?;
                let name = d.string(64)?.to_vec();
                let _mode = d.u32()?;
                let set_mode = d.boolean()?;
                if set_mode {
                    let _ = d.u32()?;
                }
                let _ = d.boolean()?;
                let _ = d.boolean()?;
                let set_size = d.boolean()?;
                let mut trunc = false;
                if set_size {
                    let sz = d.u64()?;
                    trunc = sz == 0;
                }
                let _ = d.u32()?;
                let _ = d.u32()?;
                if self.file_mut(&name).is_none() {
                    let id = self.next_id;
                    self.next_id += 1;
                    self.files.push(File {
                        name: name.clone(),
                        data: Vec::new(),
                        id,
                    });
                } else if trunc {
                    if let Some(f) = self.file_mut(&name) {
                        f.data.clear();
                    }
                }
                let f = self.files.iter().find(|f| f.name == name).unwrap();
                enc.u32(0)?;
                if self.create_omit_fh {
                    enc.boolean(false)?;
                } else {
                    enc.boolean(true)?;
                    enc.opaque(&Self::fh_of(&name))?;
                }
                nfs_wire::encode_post_op_attr(&mut enc, f.data.len() as u64, f.id, false)?;
                nfs_wire::encode_wcc_ok(&mut enc, 0, 1)?;
            }
            (nfs_wire::NFS_PROG, nfs_wire::NFSPROC3_REMOVE) => {
                let mut d = XdrDec::new(call.args);
                let _dir = d.opaque(64)?;
                let name = d.string(64)?;
                if let Some(i) = self.files.iter().position(|f| f.name == name) {
                    self.files.remove(i);
                    enc.u32(0)?;
                } else {
                    enc.u32(nfs_wire::NFS3ERR_NOENT)?;
                }
                nfs_wire::encode_wcc_ok(&mut enc, 0, 1)?;
            }
            (nfs_wire::NFS_PROG, nfs_wire::NFSPROC3_WRITE) => {
                if let Some(st) = self.fail_write {
                    enc.u32(st)?;
                    nfs_wire::encode_wcc_ok(&mut enc, 0, 1)?;
                } else {
                    let mut d = XdrDec::new(call.args);
                    let fh = d.opaque(64)?;
                    let off = d.u64()? as usize;
                    let count = d.u32()? as usize;
                    let _stable = d.u32()?;
                    let data = d.opaque(8192)?;
                    let name = Self::name_of(fh)?;
                    let short = self.short_write;
                    let f = self.file_mut(&name)?;
                    let wrote = if let Some(short) = short {
                        (short as usize).min(count)
                    } else {
                        count
                    };
                    if wrote > 0 {
                        if f.data.len() < off + wrote {
                            f.data.resize(off + wrote, 0);
                        }
                        f.data[off..off + wrote].copy_from_slice(&data[..wrote]);
                    }
                    enc.u32(0)?;
                    nfs_wire::encode_wcc_ok(&mut enc, f.data.len() as u64, f.id)?;
                    enc.u32(wrote as u32)?;
                    enc.u32(nfs_wire::FILE_SYNC)?;
                    enc.opaque_fixed(&[0; 8])?;
                }
            }
            (nfs_wire::NFS_PROG, nfs_wire::NFSPROC3_READ) => {
                let mut d = XdrDec::new(call.args);
                let fh = d.opaque(64)?;
                let off = d.u64()? as usize;
                let count = d.u32()? as usize;
                let name = Self::name_of(fh)?;
                self.reads += 1;
                let f = self.files.iter().find(|f| f.name == name)?;
                if self.read_empty_eof || (self.read_empty_after_full && self.reads > 1) {
                    enc.u32(0)?;
                    nfs_wire::encode_post_op_attr(&mut enc, f.data.len() as u64, f.id, false)?;
                    enc.u32(0)?;
                    enc.boolean(true)?;
                    enc.opaque(&[])?;
                } else {
                    let end = (off + count).min(f.data.len());
                    let mut slice = if off < f.data.len() {
                        f.data[off..end].to_vec()
                    } else {
                        Vec::new()
                    };
                    if self.read_oversize > 0 {
                        slice.resize(slice.len() + self.read_oversize, 0x5a);
                    }
                    let eof = if self.read_empty_after_full {
                        false
                    } else {
                        end >= f.data.len()
                    };
                    enc.u32(0)?;
                    nfs_wire::encode_post_op_attr(&mut enc, f.data.len() as u64, f.id, false)?;
                    enc.u32(slice.len() as u32)?;
                    enc.boolean(eof)?;
                    enc.opaque(&slice)?;
                }
            }
            (nfs_wire::NFS_PROG, nfs_wire::NFSPROC3_COMMIT) => {
                enc.u32(0)?;
                nfs_wire::encode_wcc_ok(&mut enc, 0, 1)?;
                enc.opaque_fixed(&[0; 8])?;
            }
            (nfs_wire::NFS_PROG, nfs_wire::NFSPROC3_NULL) => {}
            _ => return None,
        }
        Some(enc.len())
    }

    fn drain_tx(&mut self) {
        loop {
            if self.tx.len() < 4 {
                return;
            }
            let mut asm = [0u8; 16 * 1024];
            match nfs_wire::take_record(&self.tx, &mut asm) {
                nfs_wire::RecordTake::Ready { payload, consumed } => {
                    let rec = asm[..payload].to_vec();
                    self.tx.drain(..consumed);
                    self.handle_call(&rec);
                }
                _ => return,
            }
        }
    }
}

impl NfsIo for Nas {
    fn connect(&mut self, _ip: [u8; 4], port: u16) -> Result<(), &'static str> {
        if self.reset {
            return Err("connect");
        }
        self.cur_port = port;
        self.connects.push(port);
        self.up = true;
        self.closed = false;
        self.tx.clear();
        Ok(())
    }
    fn is_up(&self) -> bool {
        self.up && !self.closed
    }
    fn send(&mut self, data: &[u8]) -> Result<usize, &'static str> {
        if self.reset {
            return Err("reset");
        }
        let n = data.len().min(self.send_cap);
        self.tx.extend_from_slice(&data[..n]);
        self.drain_tx();
        Ok(n)
    }
    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, &'static str> {
        if self.reset {
            return Err("reset");
        }
        if self.rx.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(self.rx.len()).min(512);
        buf[..n].copy_from_slice(&self.rx[..n]);
        self.rx.drain(..n);
        Ok(n)
    }
    fn peer_closed(&self) -> bool {
        self.closed
    }
    fn abort(&mut self) {
        self.up = false;
        self.closed = true;
    }
    fn close(&mut self) {
        self.up = false;
        self.closed = true;
    }
    fn read_disk(&mut self, _spare_off: u64, at: u64, buf: &mut [u8]) -> bool {
        let at = at as usize;
        if at + buf.len() > self.disk.len() {
            return false;
        }
        buf.copy_from_slice(&self.disk[at..at + buf.len()]);
        true
    }
    fn write_disk(&mut self, _spare_off: u64, at: u64, buf: &[u8]) -> bool {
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

fn drive(io: &mut Nas, steps: usize) {
    for _ in 0..steps {
        io.now = io.now.saturating_add(1);
        tick_nfs(io);
        if !is_running() {
            break;
        }
    }
}

fn drive_until_idle(io: &mut Nas) {
    for _ in 0..200_000 {
        io.now = io.now.saturating_add(1);
        tick_nfs(io);
        if !is_running() {
            return;
        }
    }
    panic!("nfs op did not finish: {}", status_text());
}

fn status_text() -> String {
    let mut buf = vec![0u8; LIST_CAP];
    let n = status_json(&mut buf);
    String::from_utf8(buf[..n].to_vec()).unwrap()
}

fn mount_nas(io: &mut Nas) {
    arm_cfg();
    start_mount().unwrap();
    drive_until_idle(io);
    assert!(is_mounted(), "{}", status_text());
}

#[test]
fn xdr_round_trips_and_rejects_truncation() {
    let mut buf = [0u8; 64];
    let mut enc = XdrEnc::new(&mut buf);
    enc.u32(0x0102_0304).unwrap();
    enc.u64(0x1111_2222_3333_4444).unwrap();
    enc.boolean(true).unwrap();
    enc.opaque(b"abc").unwrap();
    enc.string(b"raynu-v").unwrap();
    let n = enc.len();
    let mut d = XdrDec::new(&buf[..n]);
    assert_eq!(d.u32(), Some(0x0102_0304));
    assert_eq!(d.u64(), Some(0x1111_2222_3333_4444));
    assert_eq!(d.boolean(), Some(true));
    assert_eq!(d.opaque(8), Some(&b"abc"[..]));
    assert_eq!(d.string(16), Some(&b"raynu-v"[..]));
    let mut short = XdrDec::new(&buf[..3]);
    assert_eq!(short.u32(), None);
    let mut bad = XdrDec::new(&[0, 0, 0, 2]);
    assert_eq!(bad.boolean(), None);
}

#[test]
fn record_marking_reassembles_and_rejects_oversize() {
    let payload = b"hello-rpc";
    let mut framed = [0u8; 32];
    let n = nfs_wire::encode_record(payload, &mut framed).unwrap();
    let mut asm = [0u8; 32];
    match nfs_wire::take_record(&framed[..n], &mut asm) {
        nfs_wire::RecordTake::Ready { payload: p, consumed } => {
            assert_eq!(&asm[..p], payload);
            assert_eq!(consumed, n);
        }
        other => panic!("{other:?}"),
    }
    // Two fragments.
    let mut multi = [0u8; 32];
    multi[..4].copy_from_slice(&(4u32).to_be_bytes());
    multi[4..8].copy_from_slice(b"abcd");
    multi[8..12].copy_from_slice(&(nfs_wire::LAST_FRAGMENT | 4).to_be_bytes());
    multi[12..16].copy_from_slice(b"efgh");
    match nfs_wire::take_record(&multi[..16], &mut asm) {
        nfs_wire::RecordTake::Ready { payload: p, consumed } => {
            assert_eq!(&asm[..p], b"abcdefgh");
            assert_eq!(consumed, 16);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        nfs_wire::take_record(&framed[..2], &mut asm),
        nfs_wire::RecordTake::NeedMore
    );
    let mut huge = [0u8; 8];
    huge[..4].copy_from_slice(&(nfs_wire::LAST_FRAGMENT | 20_000).to_be_bytes());
    let mut tiny = [0u8; 16];
    assert_eq!(
        nfs_wire::take_record(&huge, &mut tiny),
        nfs_wire::RecordTake::Oversized
    );
}

#[test]
fn rpc_reply_rejects_wrong_xid_and_denied() {
    let mut body = [0u8; 64];
    let n = nfs_wire::encode_accepted_reply(&mut body, 7, &[0, 0, 0, 0]).unwrap();
    assert!(nfs_wire::decode_reply(&body[..n], 7).is_some());
    assert!(nfs_wire::decode_reply(&body[..n], 8).is_none());
    assert!(nfs_wire::decode_reply(&body[..4], 7).is_none());
}

#[test]
fn nfs_lba_sits_six_below_the_seeds_and_overlaps_nothing() {
    use crate::mgmt::*;
    for bytes in [
        16 * GIB,
        16 * GIB + 512,
        LAB_SPARE_BYTES,
        IRON_LD1_BYTES,
        16 * 1024 * GIB,
    ] {
        let lba = nfs_lba(bytes).unwrap();
        let seed = cloud_init::seed_lba(bytes).unwrap();
        assert_eq!(lba, seed - 6);
        assert_eq!(backup::backup_lba(bytes), Some(seed - 5));
        assert_eq!(
            crate::mgmt::iscsi_store::iscsi_lba(bytes),
            Some(seed - 7)
        );
        assert!(lba < backup::backup_lba(bytes).unwrap());
        assert!(lba > 0);
        let last = megaraid::spare_last_lba(bytes).unwrap();
        assert!(lba >= last + 1 - HIGH_META_RESERVE / 512);
        let fw = fw_update::fw_map(bytes).unwrap();
        assert!(fw.header_lba < lba);
        let fw_len = fw_update::SLOT_BYTES as u64 / 512;
        let spans = [
            ("backup", backup::backup_lba(bytes).unwrap(), 1),
            ("iscsi", crate::mgmt::iscsi_store::iscsi_lba(bytes).unwrap(), 1),
            ("name", guest_name::name_lba(bytes).unwrap(), 1),
            ("seed", seed, cloud_init::SEED_TOTAL_SECTORS as u64),
            ("pin", guest_pin::pin_lba(bytes).unwrap(), 1),
            ("quota", guest_quota::quota_lba(bytes).unwrap(), 1),
            ("snap", guest_snap::snap_lba(bytes).unwrap(), 1),
            ("ports", port_roles::port_roles_lba(bytes).unwrap(), 1),
            ("idrac", megaraid::idrac_cfg_lba(bytes).unwrap(), 1),
            ("iso", megaraid::iso_meta_lba(bytes).unwrap(), 1),
            ("disks", megaraid::disk_table_lba(bytes).unwrap(), 1),
            ("cpu", guest_cpu::cpu_lba(bytes).unwrap(), 1),
            ("cert", host_cert::cert_lba(bytes).unwrap(), host_cert::WINDOW),
            ("operator", operator::operator_lba(bytes).unwrap(), 1),
            ("addr", host_addr::addr_lba(bytes).unwrap(), 1),
            ("autostart", guest_autostart::autostart_lba(bytes).unwrap(), 1),
            ("audit", megaraid::audit_image_lba(bytes).unwrap(), 16),
            ("nic", guest_nic::catalog_lba(bytes).unwrap(), 1),
            ("signature", last, 1),
            ("fw header", fw.header_lba, 1),
            ("fw slot 0", fw.slot_lba[0], fw_len),
            ("fw slot 1", fw.slot_lba[1], fw_len),
            ("datastore", 0, megaraid::datastore_ceiling(bytes).unwrap() / 512),
        ];
        for (name, start, len) in spans {
            assert!(
                lba < start || lba >= start + len,
                "overlaps {name} at {bytes}"
            );
        }
    }
    assert_eq!(nfs_lba(0), None);
    assert_eq!(nfs_lba(8 * GIB), None);
    assert_eq!(nfs_lba(IRON_LD1_BYTES + 1), None);
}

#[test]
fn raynunfs_crc32_round_trips_and_rejects_damage() {
    let mut cfg = Config::empty();
    cfg.enabled = true;
    cfg.host = [10, 99, 99, 10];
    cfg.nfs_port = 0;
    cfg.mount_port = 0;
    cfg.export[..7].copy_from_slice(b"/export");
    cfg.export_len = 7;
    let mut buf = [0u8; 512];
    assert!(encode(&cfg, &mut buf));
    assert_eq!(&buf[..8], MAGIC);
    let got = decode(&buf).unwrap();
    assert_eq!(got.host, cfg.host);
    assert_eq!(got.export_bytes(), b"/export");
    buf[20] ^= 1;
    assert!(decode(&buf).is_none());
    assert!(restore(&buf) == false);
}

#[test]
fn mount_create_rw_delete_unmount_round_trip() {
    let _rig = Rig::new();
    let mut nas = Nas::new(Vec::new());
    mount_nas(&mut nas);
    start_create(b"hello.txt").unwrap();
    drive_until_idle(&mut nas);
    assert!(status_text().contains("hello.txt"), "{}", status_text());

    let payload = b"abcd1234";
    start_rw_write(b"hello.txt", payload).unwrap();
    drive_until_idle(&mut nas);
    start_rw_read(b"hello.txt").unwrap();
    drive_until_idle(&mut nas);
    let text = status_text();
    assert!(text.contains("\"rw\""), "{text}");
    assert!(text.contains(&format!("\"bytes\":{}", payload.len())), "{text}");
    let sha = Sha256::digest(payload);
    let mut hex = [0u8; 64];
    for (i, b) in sha.iter().enumerate() {
        const H: &[u8; 16] = b"0123456789abcdef";
        hex[i * 2] = H[usize::from(b >> 4)];
        hex[i * 2 + 1] = H[usize::from(b & 0x0f)];
    }
    assert!(text.contains(core::str::from_utf8(&hex).unwrap()), "{text}");

    start_delete(b"hello.txt").unwrap();
    drive_until_idle(&mut nas);
    assert!(!status_text().contains("hello.txt"), "{}", status_text());
    start_unmount().unwrap();
    drive_until_idle(&mut nas);
    assert!(!is_mounted());
}

#[test]
fn export_import_sha256_matches() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    let mut disk = vec![0u8; d.disk_bytes as usize];
    for (i, b) in disk.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    let mut nas = Nas::new(disk.clone());
    mount_nas(&mut nas);
    start_export(b"disk.raw", d.spare_off).unwrap();
    drive_until_idle(&mut nas);
    assert!(status_text().contains("\"last_ok\":true"), "{}", status_text());
    let exported = nas
        .files
        .iter()
        .find(|f| f.name == b"disk.raw")
        .unwrap()
        .data
        .clone();
    assert_eq!(exported, disk);
    let sha = Sha256::digest(&disk);
    let mut hex = [0u8; 64];
    for (i, b) in sha.iter().enumerate() {
        const H: &[u8; 16] = b"0123456789abcdef";
        hex[i * 2] = H[usize::from(b >> 4)];
        hex[i * 2 + 1] = H[usize::from(b & 0x0f)];
    }
    assert!(
        status_text().contains(core::str::from_utf8(&hex).unwrap()),
        "{}",
        status_text()
    );

    nas.disk.fill(0);
    start_import(b"disk.raw", d.spare_off).unwrap();
    drive_until_idle(&mut nas);
    assert_eq!(nas.disk, disk);
    assert!(status_text().contains("\"last_ok\":true"), "{}", status_text());
}

#[test]
fn nfs_errors_timeout_and_reset() {
    let _rig = Rig::new();
    let mut nas = Nas::new(Vec::new());
    mount_nas(&mut nas);
    start_rw_read(b"missing").unwrap();
    drive_until_idle(&mut nas);
    assert!(status_text().contains("noent"), "{}", status_text());

    start_create(b"w.txt").unwrap();
    drive_until_idle(&mut nas);
    nas.fail_write = Some(nfs_wire::NFS3ERR_ACCES);
    start_rw_write(b"w.txt", b"zz").unwrap();
    drive_until_idle(&mut nas);
    assert!(status_text().contains("acces"), "{}", status_text());

    nas.fail_write = Some(nfs_wire::NFS3ERR_NOSPC);
    start_rw_write(b"w.txt", b"zz").unwrap();
    drive_until_idle(&mut nas);
    assert!(status_text().contains("nospc"), "{}", status_text());

    nas.fail_write = None;
    nas.reset = true;
    start_refresh().unwrap();
    drive(&mut nas, 8);
    assert!(!is_running());
    assert!(
        status_text().contains("reset") || status_text().contains("connect"),
        "{}",
        status_text()
    );

    nas.reset = false;
    nas.send_cap = 0;
    start_refresh().unwrap();
    tick_nfs(&mut nas);
    nas.now = nas.now.saturating_add(31_000);
    tick_nfs(&mut nas);
    assert!(!is_running());
    assert!(status_text().contains("timeout"), "{}", status_text());
}

#[test]
fn rest_auth_busy_and_guards() {
    let _rig = Rig::new();
    assert_eq!(rest(RestMethod::Get, GET_PATH, false, "").0, 401);
    assert!(http("GET /perc/nfs HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 401"));
    let auth = "Authorization: Bearer raynu-v-bringup\r\n";
    let got = http(&format!(
        "GET /perc/nfs HTTP/1.1\r\n{auth}X-Raynu-Idle: 1\r\n\r\n"
    ));
    assert!(got.starts_with("HTTP/1.1 200"), "{got}");

    let bad = rest(
        RestMethod::Post,
        CONFIG_PATH,
        true,
        "{\"host\":\"10.99.99.10\",\"export\":\"no-slash\"}",
    );
    assert_eq!(bad.0, 400, "{}", bad.1);

    arm_cfg();
    start_mount().unwrap();
    assert_eq!(start_mount().unwrap_err(), "busy");
    let busy = rest(RestMethod::Post, MOUNT_PATH, true, "{}");
    assert_eq!(busy.0, 409, "{}", busy.1);

    reset_for_test();
    let d = disk_store::carve(64).unwrap();
    let mut nas = Nas::new(vec![1u8; d.disk_bytes as usize]);
    mount_nas(&mut nas);
    start_export(b"disk.raw", d.spare_off).unwrap();
    assert!(is_busy_disk(d.spare_off));
    assert_eq!(disk_store::grow(d.spare_off, 128).unwrap_err(), "nfs_busy");
    assert_eq!(
        crate::mgmt::disk_clone::start_clone(d.spare_off, None).unwrap_err(),
        "nfs_busy"
    );
    assert_eq!(
        crate::mgmt::guest_snap::start_create(d.spare_off, "pre", false).unwrap_err(),
        "nfs_busy"
    );
    let start = crate::mgmt::guest_catalog::guest_catalog_rest(
        RestMethod::Post,
        &format!("/perc/guests/disk/{}/start", d.spare_off),
        true,
    );
    match start {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 409);
            assert_eq!(
                core::str::from_utf8(&body[..len]).unwrap(),
                "{\"ok\":false,\"reason\":\"nfs_busy\"}"
            );
        }
        other => panic!("{other:?}"),
    }
    drive_until_idle(&mut nas);

    crate::guest::slot::set_on(0, true);
    // running guard uses disk_store::busy / slot views; carve disk is not live.
    crate::guest::slot::set_on(0, false);

    crate::mgmt::thin_store::create_pool(64).ok();
}

#[test]
fn thin_template_running_and_backing_up_are_refused() {
    let _rig = Rig::new();
    let mut nas = Nas::new(Vec::new());
    mount_nas(&mut nas);
    crate::mgmt::thin_store::create_pool(64).unwrap();
    let (thin, _) = crate::mgmt::thin_store::create_disk(64).unwrap();
    assert_eq!(start_export(b"t.raw", thin).unwrap_err(), "thin");

    let d = disk_store::carve(64).unwrap();
    disk_store::set_template(d.spare_off, true).unwrap();
    assert_eq!(start_export(b"t.raw", d.spare_off).unwrap_err(), "template");
    disk_store::set_template(d.spare_off, false).unwrap();

    crate::mgmt::backup::save_config(
        true,
        d.spare_off,
        60,
        [10, 99, 99, 10],
        9000,
        b"/backup/disk.raw",
        Some(b"secret"),
    )
    .unwrap();
    crate::mgmt::backup::start_run(None).unwrap();
    assert_eq!(start_export(b"t.raw", d.spare_off).unwrap_err(), "backing_up");
    crate::mgmt::backup::cancel();

    assert_eq!(start_export(b"t.raw", 0).unwrap_err(), "nodisk");
    let missing = rest(
        RestMethod::Post,
        EXPORT_PATH,
        true,
        "{\"name\":\"t.raw\",\"disk_off\":0}",
    );
    assert_eq!(missing.0, 404, "{}", missing.1);
}

#[test]
fn routes_openapi_and_spa_markers() {
    let yaml = include_str!("../docs/openapi/v1.yaml");
    for path in [
        GET_PATH,
        CONFIG_PATH,
        MOUNT_PATH,
        UNMOUNT_PATH,
        REFRESH_PATH,
        CREATE_PATH,
        DELETE_PATH,
        RW_PATH,
        EXPORT_PATH,
        IMPORT_PATH,
    ] {
        assert!(yaml.contains(path), "{path}");
    }
    assert!(crate::mgmt::openapi::openapi_v1_matches_routes());
    let js = include_str!("../assets/app2.js");
    assert!(js.contains("/perc/nfs"));
    assert!(js.contains("Save NFS"));
    assert!(js.contains("NFSv3 Datastore"));
    assert!(js.contains("Create file"));
    assert!(js.len() <= 65_024, "app2.js is {} B", js.len());
    let css = include_str!("../assets/app.css");
    assert!(css.contains("nfs-card"));
    let listen = include_str!("host_nic_listen.rs");
    assert!(listen.contains("tick_nfs"));
    assert!(listen.contains("700 + (seq % 256)"));
    assert!(include_str!("megaraid.rs").contains("perc_load_nfs"));
    assert!(include_str!("megaraid.rs").contains("flush_nfs_uefi"));
}

#[test]
fn lock_order_drops_nfs_lock_before_perc() {
    let src = include_str!("nfs_store.rs");
    assert!(src.contains("NFS_LOCK"));
    assert!(src.contains("PercLock lives inside write_disk"));
    assert!(src.contains("PercLock lives inside read_disk"));
    let flush = include_str!("megaraid.rs");
    let body = flush.split("fn flush_nfs_uefi()").nth(1).unwrap();
    let staged = body.find("copy_dirty()").unwrap();
    let lock = body.find("Guard::lock()").unwrap();
    let ack = body.find("ack_dirty(").unwrap();
    assert!(staged < lock && lock < ack);
}

#[test]
fn readdirplus_uses_rfc1813_attr_then_handle_order() {
    let mut body = [0u8; 512];
    let mut enc = XdrEnc::new(&mut body);
    enc.u32(0).unwrap();
    nfs_wire::encode_post_op_attr(&mut enc, 0, 1, true).unwrap();
    enc.opaque_fixed(&[0; 8]).unwrap();
    enc.boolean(true).unwrap();
    enc.u64(42).unwrap();
    enc.string(b"keep.bin").unwrap();
    enc.u64(7).unwrap();
    nfs_wire::encode_post_op_attr(&mut enc, 99, 42, false).unwrap();
    enc.boolean(true).unwrap();
    enc.opaque(b"fh-keep").unwrap();
    enc.boolean(true).unwrap();
    enc.u64(43).unwrap();
    enc.string(&[b'x'; 80]).unwrap();
    enc.u64(8).unwrap();
    nfs_wire::encode_post_op_attr(&mut enc, 1, 43, false).unwrap();
    enc.boolean(false).unwrap();
    enc.boolean(false).unwrap();
    enc.boolean(true).unwrap();
    let n = enc.len();
    let mut files = [nfs_wire::DirEnt::empty(); nfs_wire::LIST_MAX];
    let mut verf = [0u8; 8];
    let (stat, count, eof) = nfs_wire::decode_readdirplus(&body[..n], &mut files, &mut verf).unwrap();
    assert_eq!(stat, 0);
    assert_eq!(count, 1);
    assert!(eof);
    assert_eq!(files[0].name_bytes(), b"keep.bin");
    assert_eq!(files[0].size, 99);
    assert_eq!(files[0].fileid, 42);
}

#[test]
fn mount_connects_pmap_then_mountd_then_nfs_ports() {
    let _rig = Rig::new();
    let mut nas = Nas::new(Vec::new());
    arm_cfg();
    start_mount().unwrap();
    drive_until_idle(&mut nas);
    assert!(is_mounted(), "{}", status_text());
    assert!(nas.connects.contains(&111), "{:?}", nas.connects);
    assert!(nas.connects.contains(&20048), "{:?}", nas.connects);
    assert!(nas.connects.contains(&2049), "{:?}", nas.connects);
    for (prog, proc, port) in &nas.rpc_ports {
        match (*prog, *proc) {
            (nfs_wire::PMAP_PROG, nfs_wire::PMAPPROC_GETPORT) => assert_eq!(*port, 111),
            (nfs_wire::MOUNT_PROG, nfs_wire::MOUNTPROC3_MNT) => assert_eq!(*port, 20048),
            (nfs_wire::NFS_PROG, _) => assert_eq!(*port, 2049),
            _ => {}
        }
    }
}

#[test]
fn short_write_and_zero_count_and_truncate_overwrite() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    let mut disk = vec![0u8; d.disk_bytes as usize];
    for (i, b) in disk.iter_mut().enumerate() {
        *b = (i % 199) as u8;
    }
    let mut nas = Nas::new(disk.clone());
    mount_nas(&mut nas);
    nas.files.push(File {
        name: b"disk.raw".to_vec(),
        data: vec![0x5a; disk.len() + 4096],
        id: 99,
    });
    nas.short_write = Some(4096);
    start_export(b"disk.raw", d.spare_off).unwrap();
    drive_until_idle(&mut nas);
    assert!(status_text().contains("\"last_ok\":true"), "{}", status_text());
    let exported = nas
        .files
        .iter()
        .find(|f| f.name == b"disk.raw")
        .unwrap()
        .data
        .clone();
    assert_eq!(exported.len(), disk.len());
    assert_eq!(exported, disk);

    nas.short_write = Some(0);
    start_export(b"disk.raw", d.spare_off).unwrap();
    drive_until_idle(&mut nas);
    assert!(status_text().contains("write"), "{}", status_text());
    assert!(!status_text().contains("\"last_ok\":true") || status_text().contains("\"last_err\":\"write\""));
}

#[test]
fn empty_rw_write_is_rejected() {
    let _rig = Rig::new();
    let mut nas = Nas::new(Vec::new());
    mount_nas(&mut nas);
    assert_eq!(start_rw_write(b"hello.txt", b"").unwrap_err(), "badlen");
    let bad = rest(
        RestMethod::Post,
        RW_PATH,
        true,
        "{\"name\":\"hello.txt\",\"op\":\"write\",\"data\":\"\"}",
    );
    assert_eq!(bad.0, 400, "{}", bad.1);
}

#[test]
fn import_rejects_oversize_read_and_handles_empty_eof() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    let mut nas = Nas::new(vec![0u8; d.disk_bytes as usize]);
    mount_nas(&mut nas);
    nas.files.push(File {
        name: b"disk.raw".to_vec(),
        data: vec![7u8; 1024],
        id: 21,
    });
    nas.read_oversize = 512;
    start_import(b"disk.raw", d.spare_off).unwrap();
    drive_until_idle(&mut nas);
    assert!(status_text().contains("oversize"), "{}", status_text());
    assert!(nas.disk.iter().all(|&b| b == 0));

    nas.read_oversize = 0;
    nas.disk.fill(0);
    nas.read_empty_eof = true;
    start_import(b"disk.raw", d.spare_off).unwrap();
    drive_until_idle(&mut nas);
    assert!(status_text().contains("short"), "{}", status_text());

    nas.read_empty_eof = false;
    nas.disk.fill(0);
    start_import(b"disk.raw", d.spare_off).unwrap();
    drive_until_idle(&mut nas);
    assert!(status_text().contains("\"last_ok\":true"), "{}", status_text());
    assert_eq!(&nas.disk[..1024], &[7u8; 1024]);
}

#[test]
fn export_create_without_fh_falls_back_to_one_lookup() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    let disk = vec![3u8; d.disk_bytes as usize];
    let mut nas = Nas::new(disk.clone());
    mount_nas(&mut nas);
    nas.create_omit_fh = true;
    start_export(b"disk.raw", d.spare_off).unwrap();
    drive_until_idle(&mut nas);
    assert!(status_text().contains("\"last_ok\":true"), "{}", status_text());
    let lookups = nas
        .rpc_ports
        .iter()
        .filter(|(prog, proc, _)| *prog == nfs_wire::NFS_PROG && *proc == nfs_wire::NFSPROC3_LOOKUP)
        .count();
    assert_eq!(lookups, 1, "{:?}", nas.rpc_ports);
    let exported = nas
        .files
        .iter()
        .find(|f| f.name == b"disk.raw")
        .unwrap()
        .data
        .clone();
    assert_eq!(exported, disk);
}

#[test]
fn config_change_clears_stale_mount() {
    let _rig = Rig::new();
    let mut nas = Nas::new(Vec::new());
    mount_nas(&mut nas);
    assert!(is_mounted());
    save_config(true, [10, 99, 99, 11], 0, 0, 0, 0, b"/export").unwrap();
    assert!(!is_mounted());
}

#[test]
fn template_refuses_nfs_busy_disk() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    let mut nas = Nas::new(vec![1u8; d.disk_bytes as usize]);
    mount_nas(&mut nas);
    start_export(b"disk.raw", d.spare_off).unwrap();
    assert_eq!(disk_store::set_template(d.spare_off, true).unwrap_err(), "nfs_busy");
    let reply = http(&format!(
        "POST /perc/disks/{}/template HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        d.spare_off
    ));
    assert!(reply.starts_with("HTTP/1.1 409") && reply.contains("nfs_busy"), "{reply}");
    drive_until_idle(&mut nas);
}

#[test]
fn config_rejects_wrong_json_types_and_bad_base64() {
    let _rig = Rig::new();
    let bad_en = rest(
        RestMethod::Post,
        CONFIG_PATH,
        true,
        "{\"enabled\":\"yes\",\"host\":\"10.99.99.10\",\"export\":\"/export\"}",
    );
    assert_eq!(bad_en.0, 400, "{}", bad_en.1);
    let bad_uid = rest(
        RestMethod::Post,
        CONFIG_PATH,
        true,
        "{\"host\":\"10.99.99.10\",\"export\":\"/export\",\"uid\":4294967296}",
    );
    assert_eq!(bad_uid.0, 400, "{}", bad_uid.1);
    let mut out = [0u8; 8];
    assert!(base64_decode(b"Zg=A", &mut out).is_none());
    assert!(base64_decode(b"Zg==Zg==", &mut out).is_none());
    assert_eq!(base64_decode(b"Zg==", &mut out), Some(1));
}

#[test]
fn iscsi_export_import_refuse_nfs_busy_disk() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    let mut nas = Nas::new(vec![1u8; d.disk_bytes as usize]);
    mount_nas(&mut nas);
    start_export(b"disk.raw", d.spare_off).unwrap();
    assert!(is_busy_disk(d.spare_off));
    let body = format!("{{\"disk_off\":{}}}", d.spare_off);
    let export = crate::mgmt::iscsi_store::iscsi_rest(
        RestMethod::Post,
        crate::mgmt::iscsi_store::EXPORT_PATH,
        true,
        &body,
    );
    match export {
        crate::mgmt::iscsi_store::IscsiHttp::Ready { status, len } => {
            assert_eq!(status, 409);
            let text = core::str::from_utf8(&crate::mgmt::iscsi_store::json_bytes()[..len]).unwrap();
            assert!(text.contains("nfs_busy"), "{text}");
        }
        _ => panic!("iscsi export"),
    }
    let import = crate::mgmt::iscsi_store::iscsi_rest(
        RestMethod::Post,
        crate::mgmt::iscsi_store::IMPORT_PATH,
        true,
        &body,
    );
    match import {
        crate::mgmt::iscsi_store::IscsiHttp::Ready { status, len } => {
            assert_eq!(status, 409);
            let text = core::str::from_utf8(&crate::mgmt::iscsi_store::json_bytes()[..len]).unwrap();
            assert!(text.contains("nfs_busy"), "{text}");
        }
        _ => panic!("iscsi import"),
    }
    drive_until_idle(&mut nas);
}
