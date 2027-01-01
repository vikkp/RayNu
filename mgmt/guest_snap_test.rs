use super::*;
use crate::mgmt::api::RestMethod;
use crate::mgmt::guest_catalog::{guest_catalog_rest_with_body, GuestCatalogHttp};
use crate::mgmt::megaraid::{HIGH_META_RESERVE, IRON_LD1_BYTES};
use crate::mgmt::perc_boot_choice::{apply_tail_boot_at, clear_perc_spa_choice_for_test, PercChoiceApply};
use crate::vmx::fields::GUEST_RIP;
use crate::vmx::guest_uefi::{guest_sched, snap_mock};
use std::collections::HashMap;

/// Sparse in-memory extents. A chunk is stored whole only when written.
#[derive(Default)]
struct Mem {
    data: HashMap<(u64, u64), Vec<u8>>,
    pending: Option<(u64, u64, Option<Vec<u8>>)>,
    hold: bool,
    full: bool,
    ops: usize,
    fail_at: Option<usize>,
    fail_flush: bool,
    fail_catalog: bool,
    writes: Vec<u64>,
}

impl Mem {
    fn put(&mut self, ext: u64, rel: u64, b: u8) {
        self.data.insert((ext, rel), vec![b; CHUNK]);
    }
    fn get(&self, ext: u64, rel: u64) -> u8 {
        self.data.get(&(ext, rel)).map_or(0, |d| d[0])
    }
    fn submit(&mut self, ext: u64, size: u64, rel: u64, w: Option<Vec<u8>>) -> Result<PercToken, PercSubmitErr> {
        assert!(rel + CHUNK as u64 <= size, "I/O past the extent");
        assert!(self.pending.is_none());
        if self.full {
            return Err(PercSubmitErr::Full);
        }
        self.pending = Some((ext, rel, w));
        Ok(PercToken { slot: 0, gen: 1 })
    }
}

impl SnapIo for Mem {
    fn read(&mut self, ext: u64, size: u64, rel: u64, _: usize) -> Result<PercToken, PercSubmitErr> {
        self.submit(ext, size, rel, None)
    }
    fn write(&mut self, ext: u64, size: u64, rel: u64, d: &[u8]) -> Result<PercToken, PercSubmitErr> {
        self.submit(ext, size, rel, Some(d.to_vec()))
    }
    fn poll(&mut self, _: PercToken) -> PercPoll {
        if self.hold {
            return PercPoll::Pending;
        }
        PercPoll::Done { ok: self.fail_at != Some(self.ops) }
    }
    fn finish(&mut self, _: PercToken, dst: Option<&mut [u8]>) -> bool {
        let (ext, rel, w) = self.pending.take().unwrap();
        let ok = self.fail_at != Some(self.ops);
        self.ops += 1;
        if !ok {
            return false;
        }
        match (w, dst) {
            (Some(d), None) => {
                self.writes.push(ext);
                if d.iter().all(|&b| b == 0) {
                    self.data.remove(&(ext, rel));
                } else {
                    self.data.insert((ext, rel), d);
                }
            }
            (None, Some(out)) => match self.data.get(&(ext, rel)) {
                Some(d) => out.copy_from_slice(d),
                None => out.fill(0),
            },
            _ => panic!("io direction"),
        }
        true
    }
    fn orphan(&mut self, _: PercToken) {
        self.pending = None;
    }
    fn flush(&mut self) -> bool {
        !self.fail_flush
    }
    fn flush_catalog(&mut self) -> bool {
        !self.fail_catalog && flush_catalog()
    }
}

fn setup() -> u64 {
    teardown();
    disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
    disk_store::carve(64).unwrap().spare_off
}

/// A bootable tail disk. Jobs copy its first 4 MiB.
fn setup_bootable() -> u64 {
    teardown();
    megaraid::set_perc_image_boot_latched_for_test(true);
    disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
    test_io::DISK_CAP.store(4 * MIB, Ordering::Release);
    disk_store::carve(BOOT_MIB).unwrap().spare_off
}

const BOOT_MIB: u64 = 8193;
const BOOT_BYTES: u64 = BOOT_MIB * MIB;

fn teardown() {
    reset_for_test();
    megaraid::set_perc_image_boot_latched_for_test(false);
    disk_clone::reset_for_test();
    disk_store::reset_for_test();
    clear_perc_spa_choice_for_test();
    guest_pause::reset_for_test();
    crate::mgmt::guest_cpu::restore(&[0u8; 512]);
    for s in 0..slot::MAX_GUESTS {
        snap_mock::halt(s);
        slot::with_slot(s, crate::mgmt::guest_power::clear);
    }
}

fn boot(off: u64, s: usize, vcpus: usize) {
    let bytes = disk_store::disk_size(off).unwrap();
    let r = slot::with_slot(s, || apply_tail_boot_at(true, IRON_LD1_BYTES, off, bytes));
    assert_eq!(r, PercChoiceApply::Accepted);
    snap_mock::boot(s, vcpus, true);
}

fn stop(s: usize) {
    snap_mock::halt(s);
    slot::with_slot(s, crate::mgmt::perc_boot_choice::note_guest_off);
    guest_pause::note_stopped(s);
}

fn job() -> Job {
    with_snap(|sh| sh.job)
}

fn finish(io: &mut Mem) -> SnapState {
    for _ in 0..10_000 {
        if !is_any_busy() {
            return job().state;
        }
        run(16, io);
    }
    panic!("job stuck in {:?}", job().state);
}

fn run_until(io: &mut Mem, st: SnapState) {
    for _ in 0..10_000 {
        if job().state == st {
            return;
        }
        run(1, io);
    }
    panic!("never reached {st:?}");
}

fn extents() -> usize {
    disk_store::snapshot_extents().1
}

fn audits() -> Vec<String> {
    test_io::AUDITS.lock().unwrap().clone()
}

fn status() -> String {
    let mut b = [0u8; STATUS_CAP];
    let n = status_json(&mut b);
    String::from_utf8(b[..n].to_vec()).unwrap()
}

fn row(id: u32, guest: u64, snap: u64) -> SnapRow {
    let mut r = SnapRow {
        id,
        guest_off: guest,
        snap_off: snap,
        created_unix: 1_800_000_000,
        disk_mib: 64,
        vcpus: 1,
        name_len: 9,
        ..SnapRow::EMPTY
    };
    r.name[..9].copy_from_slice(b"pre-patch");
    r
}

fn rest(m: RestMethod, path: &str, body: &str) -> (u16, String) {
    match guest_catalog_rest_with_body(m, path, true, body) {
        GuestCatalogHttp::Ready { status, body, len, .. } => {
            (status, String::from_utf8(body[..len].to_vec()).unwrap())
        }
        GuestCatalogHttp::BadMethod => (400, "method".into()),
        other => panic!("{path}: {other:?}"),
    }
}

fn refused(m: RestMethod, path: &str, body: &str, code: u16, why: &str) {
    let (st, text) = rest(m, path, body);
    assert_eq!((st, text.as_str()), (code, format!("{{\"ok\":false,\"reason\":\"{why}\"}}").as_str()), "{path} {body}");
}

#[test]
fn snap_lba_is_three_below_the_seeds_and_overlaps_nothing() {
    use crate::mgmt::*;
    let gib = 1u64 << 30;
    for bytes in [16 * gib, 16 * gib + 512, 400 * gib, IRON_LD1_BYTES, 16 * 1024 * gib] {
        let lba = snap_lba(bytes).unwrap();
        let seed = cloud_init::seed_lba(bytes).unwrap();
        assert_eq!(lba, seed - 3);
        assert_ne!(lba, 0);
        let last = megaraid::spare_last_lba(bytes).unwrap();
        assert!(lba > last - HIGH_META_RESERVE / 512);
        let fw = fw_update::fw_map(bytes).unwrap();
        let fw_len = fw_update::SLOT_BYTES as u64 / 512;
        let spans = [
            ("guest_pin", seed - 1, 1),
            ("guest_quota", seed - 2, 1),
            ("guest_name", seed - 4, 1),
            ("backup", seed - 5, 1),
            ("nfs", seed - 6, 1),
            ("iscsi", seed - 7, 1),
            ("seeds", seed, cloud_init::SEED_TOTAL_SECTORS as u64),
            ("ports", port_roles::port_roles_lba(bytes).unwrap(), 1),
            ("idrac", megaraid::idrac_cfg_lba(bytes).unwrap(), 1),
            ("iso", megaraid::iso_meta_lba(bytes).unwrap(), 1),
            ("disks", megaraid::disk_table_lba(bytes).unwrap(), 1),
            ("cpu", guest_cpu::cpu_lba(bytes).unwrap(), 1),
            ("cert", host_cert::cert_lba(bytes).unwrap(), 16),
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
            assert!(lba < start || lba >= start + len, "overlaps {name}");
        }
    }
    assert_eq!(snap_lba(0), None);
    assert_eq!(snap_lba(8 * gib), None);
}

#[test]
fn catalog_sector_round_trips_and_rejects_damage() {
    let mut t = SnapTable::empty();
    t.next_id = 20;
    for i in 0..MAX_SNAPS as u32 {
        let mut r = row(i + 1, 100 * MIB, (200 + u64::from(i)) * MIB);
        if i % 2 == 1 {
            r.flags = HAS_MEM | WINDOWS;
            r.mem_mib = 4096;
            r.vcpus = 4;
        }
        t.insert(r).unwrap();
    }
    assert_eq!(t.insert(row(15, 100 * MIB, 900 * MIB)), Err("snapfull"));
    let mut b = [0u8; 512];
    assert!(encode_table(&t, &mut b));
    assert_eq!(&b[..8], b"RAYNUSNP");
    assert_eq!(b[8], 1);
    assert_eq!(rd32(&b, 12), 20);
    assert_eq!(rd32(&b, 508), fnv1a(&b[..508]));
    assert_eq!(fnv1a(b"a"), 0xE40C_292C);
    assert_eq!(decode_table(&b), Some(t));
    for at in [0, 8, 9, 12, 20, 300, 508] {
        let mut d = b;
        d[at] ^= 1;
        assert_eq!(decode_table(&d), None, "byte {at}");
    }
    let reseal = |f: &dyn Fn(&mut [u8; 512])| {
        let mut d = b;
        f(&mut d);
        let sum = fnv1a(&d[..508]);
        wr(&mut d, 508, &sum.to_le_bytes());
        decode_table(&d)
    };
    assert!(reseal(&|d| d[8] = 2).is_none());
    assert!(reseal(&|d| d[9] = 9).is_none());
    assert!(reseal(&|d| wr(d, 12, &3u32.to_le_bytes())).is_none(), "id past next_id");
    assert!(reseal(&|d| wr(d, ROWS_OFF + ROW, &1u32.to_le_bytes())).is_none(), "duplicate id");
    assert!(reseal(&|d| d[ROWS_OFF + 40] = b'"').is_none());
    assert!(reseal(&|d| d[ROWS_OFF + 39] = 13).is_none());
    assert!(reseal(&|d| d[ROWS_OFF + 36] = 0x80).is_none());
    assert!(decode_table(&[0u8; 512]).is_none());
    assert_eq!(t.remove(3).unwrap().id, 3);
    assert_eq!(t.rows()[2].id, 4);
}

fn sample_env() -> Envelope {
    Envelope {
        shape: SnapShape {
            ram_bytes: 4 << 30,
            above4g_bytes: 2 << 30,
            low_bytes: 2 << 30,
            vcpus: 2,
            up_mask: 3,
            windows: true,
            handoff: true,
            firmware: false,
        },
        pause_tsc: 123,
        tsc_offset_accum: u64::MAX - 5,
        tsc_hz: 2_100_000_000,
        guest_off: 8 << 30,
        snap_id: 7,
        sections: vm::SNAP_SECTIONS,
        payload_len: 1000,
    }
}

#[test]
fn envelope_round_trips_and_rejects_tampering() {
    let e = sample_env();
    let mut b = vec![0u8; 4096];
    b[ENV_HEADER..ENV_HEADER + 1000].fill(0xA5);
    let n = seal_envelope(&e, &mut b).unwrap();
    assert_eq!(n, ENV_HEADER + 1000);
    assert_eq!(&b[..8], b"RAYNUMEM");
    assert_eq!(open_envelope(&b), Some(e));
    assert_eq!(open_envelope(&b[..n - 1]), None);
    for at in [0, 8, 12, 16, 33, 48, 60, ENV_SUM, ENV_HEADER, n - 1] {
        let mut d = b.clone();
        d[at] ^= 0x10;
        assert_eq!(open_envelope(&d), None, "byte {at}");
    }
    let mut bad = e;
    bad.shape.firmware = true;
    seal_envelope(&bad, &mut b).unwrap();
    assert_eq!(open_envelope(&b), None);
    bad = e;
    bad.payload_len = ENV_BYTES as u32;
    assert_eq!(seal_envelope(&bad, &mut b), None);
    assert!(tsc_hz_close(2_100_000_000, 2_101_000_000));
    assert!(!tsc_hz_close(2_100_000_000, 2_400_000_000));
}

#[test]
fn disk_only_snapshot_and_revert_keep_every_byte() {
    let off = setup();
    let mut io = Mem::default();
    let last = 64 * MIB - CHUNK as u64;
    io.put(off, 0, 0x11);
    io.put(off, 5 * MIB, 0x22);
    io.put(off, last, 0x33);
    let id = start_create(off, "pre-patch", false).unwrap();
    assert_eq!(job().phase_len(), 64 * MIB);
    assert!(is_busy(off) && is_any_busy() && !has_snapshots(off));
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    let r = find(id).unwrap();
    assert_eq!(disk_store::snapshot_size(r.snap_off), Some(64 * MIB));
    assert_eq!(disk_store::disk_size(r.snap_off), None, "hidden from guests");
    assert_eq!(disk_store::delete_disk(r.snap_off), Err("protected_extent"));
    assert_eq!(io.get(r.snap_off, last), 0x33);
    assert!(!is_dirty());
    assert!(audits()[0].starts_with("RAYNU-V-AUDIT: GuestSnapshotCreated id=1 "));

    io.put(off, 0, 0x99);
    io.put(off, 9 * MIB, 0x99);
    io.put(off, last, 0x99);
    assert_eq!(start_revert(id, false), Ok("disk_only"));
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    assert_eq!(
        [io.get(off, 0), io.get(off, 5 * MIB), io.get(off, 9 * MIB), io.get(off, last)],
        [0x11, 0x22, 0, 0x33]
    );
    assert!(audits()[1].contains("GuestSnapshotReverted id=1"));
    assert!(status().contains("\"state\":\"done\",\"op\":\"revert\",\"mode\":\"disk_only\""));
    delete(id).unwrap();
    assert_eq!(extents(), 0);
    assert!(audits()[2].contains("GuestSnapshotDeleted id=1"));
    assert_eq!(start_create(off, "again", false), Ok(id + 1), "ids only grow");
    teardown();
}

#[test]
fn create_refusals() {
    let off = setup_bootable();
    for bad in ["", "thirteen-char", "a b", "a/b", "é"] {
        assert_eq!(start_create(off, bad, false), Err("name"));
    }
    assert_eq!(start_create(off + 1, "x", false), Err("nodisk"));
    assert_eq!(start_create(0, "x", false), Err("nodisk"));
    assert_eq!(start_create(off, "x", true), Err("stopped"));
    disk_store::set_template(off, true).unwrap();
    assert_eq!(start_create(off, "x", false), Err("template"));
    disk_store::set_template(off, false).unwrap();
    let half = disk_store::carve_cloning(64).unwrap().spare_off;
    assert_eq!(start_create(half, "x", false), Err("cloning"));
    boot(off, 0, 1);
    assert_eq!(start_create(off, "x", false), Err("running"));
    snap_mock::set_handoff(0, false);
    assert_eq!(start_create(off, "x", true), Err("firmware"));
    snap_mock::set_handoff(0, true);
    assert!(slot::with_slot(0, crate::mgmt::perc_boot_choice::request_guest_stop));
    assert_eq!(start_create(off, "x", true), Err("stopped"));
    assert_eq!(extents(), 0);
    stop(0);
    for i in 0..8 {
        insert_for_test(row(0, off, (1000 + i) * MIB));
    }
    assert_eq!(start_create(off, "x", false), Err("snapfull"));
    reset_for_test();
    while disk_store::carve(64).is_ok() {}
    assert_eq!(start_create(off, "x", false), Err("full"));
    teardown();
}

#[test]
fn datastore_guards_and_clone_exclusion() {
    let off = setup();
    let other = disk_store::carve(64).unwrap().spare_off;
    assert_eq!(disk_store::delete_snapshot(off), Err("not_snapshot"));
    assert_eq!(disk_store::delete_snapshot(1 << 40), Err("missing"));
    disk_clone::start_clone(other, None).unwrap();
    assert!(disk_clone::is_any_busy());
    assert_eq!(start_create(off, "x", false), Err("clone_busy"));
    assert_eq!(start_create(other, "x", false), Err("cloning"));
    disk_clone::cancel_clone();
    let mut io = Mem::default();
    let id = start_create(off, "x", false).unwrap();
    assert_eq!(start_create(other, "y", false), Err("busy"));
    assert_eq!(disk_clone::start_clone(other, None), Err("snap_busy"));
    refused(RestMethod::Post, &format!("/perc/disks/{other}/clone"), "", 409, "snap_busy");
    assert_eq!(disk_store::delete_disk(off), Err("snapshotting"));
    assert_eq!(disk_store::grow(off, 128), Err("snapshotting"));
    refused(RestMethod::Post, &format!("/perc/guests/disk/{off}/start"), "", 409, "snapshotting");
    match disk_store::disk_store_rest(RestMethod::Post, &format!("/perc/disks/{off}/install"), true) {
        disk_store::StoreHttp::Json { status, len, body } => {
            assert_eq!(status, 409);
            assert!(core::str::from_utf8(&body[..len]).unwrap().contains("snapshotting"));
        }
        _ => panic!("install"),
    }
    finish(&mut io);
    assert_eq!(disk_store::delete_disk(off), Err("has_snapshots"));
    assert_eq!(disk_store::grow(off, 128), Err("has_snapshots"));
    assert_eq!(disk_store::set_template(off, true), Err("has_snapshots"));
    match disk_store::disk_store_rest(RestMethod::Post, &format!("/perc/disks/{off}/delete"), true) {
        disk_store::StoreHttp::Json { status, len, body } => {
            assert_eq!(status, 409);
            assert!(core::str::from_utf8(&body[..len]).unwrap().contains("has_snapshots"));
        }
        _ => panic!("delete"),
    }
    start_revert(id, false).unwrap();
    assert_eq!(delete(id), Err("busy"));
    cancel_with(&mut io).unwrap();
    disk_clone::start_clone(other, None).unwrap();
    assert_eq!(start_revert(id, false), Err("clone_busy"));
    disk_clone::cancel_clone();
    delete(id).unwrap();
    disk_store::delete_disk(off).unwrap();
    teardown();
}

#[test]
fn busy_disk_refuses_cpu_autostart_and_seed_edits() {
    use crate::mgmt::{cloud_init, guest_autostart, guest_cpu};
    use RestMethod::*;
    let _auto = guest_autostart::test_lock();
    let off = setup();
    let other = disk_store::carve(64).unwrap().spare_off;
    cloud_init::reset_for_test();
    guest_autostart::clear();
    let cpu = |o: u64| format!("/perc/cpu/{o}/2");
    let next = |o: u64| format!("/perc/guests/disk/{o}/boot-next/0");
    let seed = |o: u64| format!("/perc/guests/disk/{o}/seed");
    let body = |h: &str| {
        format!(r#"{{"hostname":"{h}","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab"}}"#)
    };
    let host = || cloud_init::get(off).map(|r| r.spec.hostname_str().to_string());
    let cpus = guest_cpu::count(off);
    assert_ne!(cpus, 2);
    assert_eq!(rest(Post, &seed(off), &body("web01")).0, 200);
    let guarded = || {
        assert!(is_busy(off));
        refused(Post, &cpu(off), "", 409, "snapshotting");
        refused(Post, &next(off), "", 409, "snapshotting");
        refused(Post, &seed(off), &body("web02"), 409, "snapshotting");
        refused(Delete, &seed(off), "", 409, "snapshotting");
        assert_eq!(guest_cpu::count(off), cpus);
        assert_eq!(host().as_deref(), Some("web01"));
        assert!(rest(Get, &seed(off), "").1.contains("web01"), "reads stay open");
    };

    let mut io = Mem::default();
    let id = start_create(off, "x", false).unwrap();
    guarded();
    assert_eq!(guest_autostart::shown().count, 0);
    // Only the disk under the job is guarded.
    for (m, p) in [(Post, cpu(other)), (Post, next(other)), (Post, seed(other)), (Delete, seed(other))] {
        assert_eq!(rest(m, &p, &body("db01")).0, 200, "{p}");
    }
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    start_revert(id, false).unwrap();
    guarded();
    assert_eq!(guest_autostart::shown().count, 1);
    cancel_with(&mut io).unwrap();

    assert_eq!(rest(Post, &cpu(off), "").0, 200);
    assert_eq!(guest_cpu::count(off), 2);
    assert_eq!(rest(Post, &next(off), "").0, 200);
    assert_eq!(guest_autostart::shown().count, 2);
    assert_eq!(rest(Post, &seed(off), &body("web02")).0, 200);
    assert_eq!(host().as_deref(), Some("web02"));
    assert_eq!(rest(Delete, &seed(off), "").0, 200);
    assert_eq!(host(), None);
    cloud_init::reset_for_test();
    guest_autostart::clear();
    teardown();
}

#[test]
fn busy_disk_refuses_nic_save_and_detach() {
    use crate::mgmt::guest_nic;
    use RestMethod::Post;
    let off = setup();
    let other = disk_store::carve(64).unwrap().spare_off;
    guest_nic::clear_panel_for_test();
    let save = |o: u64, ip: u8| format!("/perc/nic/{o}/m/10.99.99.{ip}/24/10.99.99.1/1.1.1.1");
    let detach = |o: u64| format!("/perc/nic/{o}/detach");
    let ip = || guest_nic::panel_snapshot().get(off).map(|r| r.ipv4[3]);
    assert_eq!(rest(Post, &save(off, 40), "").0, 200);
    let guarded = || {
        assert!(is_busy(off));
        refused(Post, &save(off, 41), "", 409, "snapshotting");
        refused(Post, &detach(off), "", 409, "snapshotting");
        assert_eq!(ip(), Some(40));
    };

    let mut io = Mem::default();
    let id = start_create(off, "x", false).unwrap();
    guarded();
    assert_eq!(rest(Post, &save(other, 50), "").0, 200);
    assert_eq!(rest(Post, &detach(other), "").0, 200);
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    start_revert(id, false).unwrap();
    guarded();
    cancel_with(&mut io).unwrap();

    assert_eq!(rest(Post, &save(off, 41), "").0, 200);
    assert_eq!(ip(), Some(41));
    assert_eq!(rest(Post, &detach(off), "").0, 200);
    assert_eq!(ip(), None);
    guest_nic::clear_panel_for_test();
    teardown();
}

#[test]
fn busy_disk_refuses_pin_and_quota_edits() {
    use crate::mgmt::{guest_pin, guest_quota};
    use RestMethod::*;
    let off = setup();
    let other = disk_store::carve(64).unwrap().spare_off;
    guest_pin::reset_for_test();
    guest_quota::reset_for_test();
    let pin = |o: u64| format!("/perc/pin/{o}");
    let quota = |o: u64| format!("/perc/quota/{o}");
    let auto = r#"{"mode":"auto"}"#;
    let half = r#"{"cpu_pct":50}"#;
    let guarded = || {
        assert!(is_busy(off));
        refused(Post, &pin(off), auto, 409, "snapshotting");
        refused(Delete, &pin(off), "", 409, "snapshotting");
        refused(Post, &quota(off), half, 409, "snapshotting");
        refused(Delete, &quota(off), "", 409, "snapshotting");
    };

    let mut io = Mem::default();
    let id = start_create(off, "x", false).unwrap();
    guarded();
    // Only the disk under the job is guarded.
    for (m, p, b) in [(Post, pin(other), auto), (Delete, pin(other), ""), (Post, quota(other), half), (Delete, quota(other), "")] {
        assert_eq!(rest(m, &p, b).0, 200, "{p}");
    }
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    start_revert(id, false).unwrap();
    guarded();
    cancel_with(&mut io).unwrap();

    assert_eq!(rest(Post, &pin(off), auto).0, 200);
    assert_eq!(rest(Delete, &pin(off), "").0, 200);
    assert_eq!(rest(Post, &quota(off), half).0, 200);
    assert_eq!(rest(Delete, &quota(off), "").0, 200);
    guest_pin::reset_for_test();
    guest_quota::reset_for_test();
    teardown();
}

#[test]
fn live_snapshot_pauses_drains_captures_and_resumes() {
    let off = setup_bootable();
    let mut io = Mem::default();
    io.put(off, MIB, 0x44);
    boot(off, 0, 2);
    snap_mock::set_inflight(3, true);
    snap_mock::poke(0, 0x2000, 0xAB);
    snap_mock::poke(0, vm::SNAP_HIGH_GPA + 0x3000, 0xCD);
    snap_mock::set_vmcs(0, 1, GUEST_RIP, 0x7777);
    guest_sched::snap_poke_for_test(0, 1, 55);
    slot::with_slot(0, || crate::devices::lapic_virt::latch_irr(0x51));

    let id = start_create(off, "live", true).unwrap();
    assert!(guest_pause::is_paused(0) && holds_slot(0));
    run(16, &mut io);
    assert_eq!(job().state, SnapState::Pausing, "waits for in-flight I/O");
    assert_eq!(io.ops, 0);
    for act in ["resume", "pause", "stop"] {
        refused(RestMethod::Post, &format!("/perc/guests/disk/{off}/{act}"), "", 409, "snapshotting");
    }
    snap_mock::set_inflight(2, false);
    run(1, &mut io);
    assert_eq!(job().state, SnapState::Pausing);
    run(1, &mut io);
    assert_eq!(snap_mock::inflight(), 0);
    assert_eq!(job().state, SnapState::Disk);
    snap_mock::block(true);
    run(4, &mut io);
    assert_eq!(io.ops, 0, "no step while a guest lock is held");
    snap_mock::block(false);
    run_until(&mut io, SnapState::State);
    run_until(&mut io, SnapState::Memory);
    assert!(guest_pause::is_paused(0));
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    assert_eq!(guest_pause::state_of(0), guest_pause::PauseState::Running);
    let r = find(id).unwrap();
    assert!(r.has_mem() && r.vcpus == 2 && r.mem_mib == 2);
    assert_eq!(disk_store::snapshot_size(r.snap_off), Some(BOOT_BYTES + 3 * MIB));
    assert_eq!(&io.data[&(r.snap_off, BOOT_BYTES)][..8], b"RAYNUMEM");
    assert_eq!(io.data[&(r.snap_off, BOOT_BYTES + MIB)][0x2000], 0xAB);

    // Drift, then revert.
    io.put(off, MIB, 0x01);
    snap_mock::poke(0, 0x2000, 0);
    snap_mock::poke(0, vm::SNAP_HIGH_GPA + 0x3000, 0);
    snap_mock::set_vmcs(0, 1, GUEST_RIP, 0x1111);
    guest_sched::snap_poke_for_test(0, 1, 0);
    slot::with_slot(0, crate::devices::lapic_virt::reset);
    guest_pause::TSC_OFFSET_ACCUM.of(0).store(777, Ordering::Release);
    let flushes = snap_mock::flushes();
    refused(RestMethod::Post, &format!("/perc/snapshots/{id}/revert"), "{\"disk_only\":true}", 409, "running");
    assert_eq!(start_revert(id, false), Ok("live"));
    guest_pause::complete_pause(0, 5000);
    run_until(&mut io, SnapState::State);
    assert_eq!(io.get(off, MIB), 0x01, "envelope is read before the disk");
    run_until(&mut io, SnapState::Disk);
    run(1, &mut io);
    assert_eq!(cancel_with(&mut io), Err("revert_irreversible"));
    refused(RestMethod::Post, "/perc/snapshot/cancel", "", 409, "revert_irreversible");
    assert!(status().contains("\"cancelable\":false"));
    run_until(&mut io, SnapState::Memory);
    assert_eq!(snap_mock::vmcs(0, 1, GUEST_RIP), 0x1111);
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    assert_eq!(io.get(off, MIB), 0x44);
    assert_eq!(snap_mock::peek(0, 0x2000), 0xAB);
    assert_eq!(snap_mock::peek(0, vm::SNAP_HIGH_GPA + 0x3000), 0xCD);
    assert_eq!(snap_mock::vmcs(0, 1, GUEST_RIP), 0x7777);
    assert_eq!(guest_sched::snap_peek_for_test(0, 1), 55);
    assert!(slot::with_slot(0, || crate::devices::lapic_virt::has_irr_vec(0x51)));
    assert_eq!(snap_mock::flushes(), flushes + 1);
    // Captured at host TSC 1 with offset 0; the host resume lands at 2.
    assert_eq!(guest_pause::PAUSE_TSC.of(0).load(Ordering::Acquire), 1);
    let offset = guest_pause::TSC_OFFSET_ACCUM.of(0).load(Ordering::Acquire);
    assert_eq!(guest_pause::guest_tsc(2, offset), 1);
    assert_eq!(guest_pause::state_of(0), guest_pause::PauseState::Running);
    assert!(audits()[1].ends_with("mode=live"));
    slot::with_slot(0, crate::devices::lapic_virt::reset);
    guest_sched::snap_poke_for_test(0, 1, 0);
    teardown();
}

#[test]
fn live_revert_applies_state_before_flushing_the_tlb() {
    let off = setup_bootable();
    let mut io = Mem::default();
    boot(off, 0, 1);
    guest_pause::request_pause(0, true).unwrap();
    guest_pause::TSC_OFFSET_ACCUM.of(0).store(321, Ordering::Release);
    let id = start_create(off, "order", true).unwrap();
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    guest_pause::TSC_OFFSET_ACCUM.of(0).store(654, Ordering::Release);
    let flushes = snap_mock::flushes();
    assert_eq!(start_revert(id, false), Ok("live"));
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    assert_eq!(snap_mock::flushes(), flushes + 1);
    assert_eq!(snap_mock::offset_at_flush(), 321, "state was restored before the flush");

    let src = include_str!("guest_snap.rs");
    let body = src.split_once("fn next_phase(").unwrap().1.split_once("\n}\n").unwrap().0;
    let apply = body.find("vm::snap_apply(").unwrap();
    let flush = body.find("vm::snap_flush_tlb(").unwrap();
    assert!(apply < flush, "the TLB flush must cover the BAR traps snap_apply sets");
    teardown();
}

#[test]
fn live_revert_after_host_reboot_keeps_clocks_running() {
    use crate::boot::raynu_f_flag::{force_tsc_hz_for_test, tsc_hz};
    use crate::devices::{guest_hyperv as hv, guest_platform as plat};
    const HZ: u64 = 2_000_000_000;
    const SEC_HPET: u64 = 100_000_000;
    const SEC_REF: u64 = 10_000_000;
    let off = setup_bootable();
    let mut io = Mem::default();
    let old_hz = tsc_hz();
    force_tsc_hz_for_test(HZ);
    let on = |f: &dyn Fn()| slot::with_vcpu(0, 0, f);
    let hpet = |now| slot::with_vcpu(0, 0, || plat::hpet_mmio_read_at(0xF0, 8, now));
    let tref = |now| slot::with_vcpu(0, 0, || hv::time_ref_count_at(now, plat::hpet_base_tsc(), HZ));
    let fresh = |base: u64| {
        on(&|| {
            plat::reset();
            hv::reset();
            hv::enable();
            plat::arm_linux_clock(base);
            plat::hpet_mmio_write_at(0x10, 8, 1, base);
        })
    };

    // Boot 1: the guest has run 600 s when the snapshot is taken.
    let base1 = 100 * HZ;
    let pause = base1 + 600 * HZ;
    let expire = 610 * SEC_REF;
    boot(off, 0, 1);
    fresh(base1);
    on(&|| {
        hv::wrmsr_simple(hv::HV_MSR_STIMER0_CONFIG, 1 | (1 << 3) | (0xC1 << 4) | (1 << 12));
        hv::wrmsr_simple(hv::HV_MSR_STIMER0_COUNT, expire);
        hv::stimer_force_next_for_test(0, expire);
        hv::clear_last_time_ref_for_test();
    });
    assert_eq!((hpet(pause), tref(pause)), (600 * SEC_HPET, 600 * SEC_REF));
    guest_pause::request_pause(0, true).unwrap();
    guest_pause::complete_pause(0, pause);
    let id = start_create(off, "boot1", true).unwrap();
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);

    // Boot 2: the host has been up for less time than the guest ran.
    stop(0);
    clear_perc_spa_choice_for_test();
    guest_pause::reset_on_start(0);
    boot(off, 0, 1);
    fresh(20 * HZ);
    guest_pause::request_pause(0, true).unwrap();
    guest_pause::complete_pause(0, 25 * HZ);
    assert_eq!(start_revert(id, false), Ok("live"));
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    assert_eq!(guest_pause::PAUSE_TSC.of(0).load(Ordering::Acquire), pause);
    assert_eq!(plat::hpet_base_tsc_of(0), base1);

    // The host resume path leaves clock shifting to the caller.
    let resume = 30 * HZ;
    assert!(resume < pause);
    let delta = guest_pause::complete_resume(0, resume);
    plat::shift_clocks_for_pause(0, delta);
    let base2 = plat::hpet_base_tsc_of(0);
    assert!(base2 > 1 << 63, "base wrapped below zero: {base2:#x}");
    assert_eq!(base2, resume.wrapping_sub(600 * HZ));

    for k in 0..5 {
        let now = resume + k * HZ;
        // Read-only STIMER view first, before `tref` publishes the count.
        assert_eq!(hv::next_stimer_deadline_tsc_for(0, 0, now), Some(resume + 10 * HZ));
        assert_eq!(hpet(now), (600 + k) * SEC_HPET);
        assert_eq!(tref(now), (600 + k) * SEC_REF);
    }
    // A sample just before the wrapped base neither jumps nor rewinds.
    let skew = base2.wrapping_sub(1000);
    assert_eq!((hpet(skew), tref(skew)), (604 * SEC_HPET, 604 * SEC_REF));

    // A shift that lands exactly on the unarmed sentinel steps off it.
    plat::shift_clocks_for_pause(0, 0u64.wrapping_sub(base2));
    assert_eq!(plat::hpet_base_tsc_of(0), 1);

    on(&|| {
        plat::reset();
        hv::reset();
    });
    force_tsc_hz_for_test(old_hz);
    teardown();
}

#[test]
fn a_paused_guest_stays_paused() {
    let off = setup_bootable();
    let mut io = Mem::default();
    boot(off, 1, 1);
    guest_pause::request_pause(1, true).unwrap();
    let id = start_create(off, "held", true).unwrap();
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    assert!(guest_pause::is_paused(1));
    start_revert(id, false).unwrap();
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    assert!(guest_pause::is_paused(1));
    start_create(off, "held2", true).unwrap();
    run(8, &mut io);
    cancel_with(&mut io).unwrap();
    assert!(guest_pause::is_paused(1));
    teardown();
}

#[test]
fn cancel_and_errors_roll_back_and_resume() {
    let off = setup_bootable();
    let mut io = Mem::default();
    boot(off, 0, 1);
    let clean = || {
        assert_eq!(extents(), 0);
        assert_eq!(table().count, 0);
        assert_eq!(guest_pause::state_of(0), guest_pause::PauseState::Running);
    };
    for st in [SnapState::Pausing, SnapState::Disk, SnapState::State, SnapState::Memory] {
        start_create(off, "c", true).unwrap();
        run_until(&mut io, st);
        cancel_with(&mut io).unwrap();
        assert_eq!(job().state, SnapState::Canceled);
        clean();
    }
    // A write in flight lands before the extent is freed.
    start_create(off, "c", true).unwrap();
    run_until(&mut io, SnapState::Memory);
    io.hold = true;
    run(1, &mut io);
    cancel_with(&mut io).unwrap();
    assert!(is_any_busy() && extents() == 1);
    io.hold = false;
    assert_eq!(finish(&mut io), SnapState::Canceled);
    clean();
    // Cancel while the pause is still landing.
    start_create(off, "c", true).unwrap();
    guest_pause::set_pausing_for_test(0);
    cancel_with(&mut io).unwrap();
    assert!(is_any_busy());
    guest_pause::complete_pause(0, 1);
    assert_eq!(finish(&mut io), SnapState::Canceled);
    clean();

    for k in [0, 1, 128, 130] {
        io.fail_at = Some(io.ops + k);
        start_create(off, "e", true).unwrap();
        assert_eq!(finish(&mut io), SnapState::Failed);
        assert_eq!(job().reason, "io");
        clean();
    }
    io.fail_at = None;
    io.fail_flush = true;
    start_create(off, "e", true).unwrap();
    assert_eq!(finish(&mut io), SnapState::Failed);
    clean();
    io.fail_flush = false;
    io.fail_catalog = true;
    start_create(off, "e", true).unwrap();
    assert_eq!(finish(&mut io), SnapState::Failed);
    clean();
    io.fail_catalog = false;
    snap_mock::set_inflight(1, true);
    start_create(off, "e", true).unwrap();
    test_io::EXPIRE.store(true, Ordering::Release);
    assert_eq!(finish(&mut io), SnapState::Failed);
    assert_eq!(job().reason, "pause_timeout");
    clean();
    test_io::EXPIRE.store(false, Ordering::Release);
    snap_mock::set_inflight(0, false);
    // Backpressure only delays.
    io.full = true;
    start_create(off, "ok", true).unwrap();
    run(16, &mut io);
    assert!(is_any_busy());
    io.full = false;
    stop(0);
    assert_eq!(finish(&mut io), SnapState::Failed);
    assert_eq!(job().reason, "stopped");
    assert_eq!(extents(), 0);
    teardown();
}

#[test]
fn revert_checks_shape_and_envelope_before_touching_the_guest() {
    let off = setup_bootable();
    let mut io = Mem::default();
    io.put(off, 0, 7);
    boot(off, 0, 2);
    let id = start_create(off, "m", true).unwrap();
    finish(&mut io);
    let r = find(id).unwrap();
    io.put(off, 0, 9);
    io.writes.clear();

    slot::with_slot(0, || slot::set_vcpus(3));
    refused(RestMethod::Post, &format!("/perc/snapshots/{id}/revert"), "", 409, "mismatch");
    slot::with_slot(0, || slot::set_vcpus(2));
    let ram = vm::GUEST_RAM_BYTES.of(0).swap(4 << 30, Ordering::AcqRel);
    start_revert(id, false).unwrap();
    assert_eq!(finish(&mut io), SnapState::Failed);
    assert_eq!(job().reason, "mismatch");
    vm::GUEST_RAM_BYTES.of(0).store(ram, Ordering::Release);
    slot::set_vcpu_up(0, 1, false);
    start_revert(id, false).unwrap();
    assert_eq!(finish(&mut io), SnapState::Failed);
    assert_eq!(job().reason, "mismatch");
    slot::set_vcpu_up(0, 1, true);

    let key = (r.snap_off, BOOT_BYTES);
    io.data.get_mut(&key).unwrap()[ENV_HEADER + 100] ^= 1;
    start_revert(id, false).unwrap();
    assert_eq!(finish(&mut io), SnapState::Failed);
    assert_eq!(job().reason, "corrupt");
    io.data.get_mut(&key).unwrap()[ENV_HEADER + 100] ^= 1;
    assert!(io.writes.is_empty());
    assert_eq!(guest_pause::state_of(0), guest_pause::PauseState::Running);

    start_revert(id, false).unwrap();
    run_until(&mut io, SnapState::State);
    cancel_with(&mut io).unwrap();
    assert_eq!(job().state, SnapState::Canceled);

    // An error after overwriting began leaves the guest frozen.
    start_revert(id, false).unwrap();
    run_until(&mut io, SnapState::Disk);
    run(2, &mut io);
    io.fail_at = Some(io.ops);
    assert_eq!(finish(&mut io), SnapState::Failed);
    assert_eq!(job().reason, "torn");
    assert!(guest_pause::is_paused(0));
    io.fail_at = None;
    start_revert(id, false).unwrap();
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    assert_eq!(io.get(off, 0), 7);

    stop(0);
    io.put(off, 0, 9);
    let (st, text) = rest(RestMethod::Post, &format!("/perc/snapshots/{id}/revert"), "");
    assert_eq!(st, 200);
    assert!(text.contains("\"mode\":\"disk_only\""));
    assert_eq!(finish(&mut io), SnapState::Done, "{}", job().reason);
    assert!(status().contains("\"mode\":\"disk_only\""));
    assert_eq!(io.get(off, 0), 7);
    teardown();
}

#[test]
fn boot_restore_reconciles_rows_and_extents() {
    let off = setup();
    let mut io = Mem::default();
    let id = start_create(off, "keep", false).unwrap();
    finish(&mut io);
    let mut sector = [0u8; 512];
    assert!(encode_table(&table(), &mut sector));
    let orphan = disk_store::carve_snapshot(64).unwrap().spare_off;

    reset_for_test();
    assert_eq!(restore(None), 0);
    assert_eq!(start_create(off, "x", false), Err("catalog"));
    let mut bad = sector;
    bad[30] ^= 1;
    assert_eq!(restore(Some(&bad)), 0);
    assert!(locked_out());
    assert_eq!(extents(), 2, "an unreadable catalog reclaims nothing");

    assert_eq!(restore(Some(&sector)), 1);
    assert!(find(id).is_some());
    assert!(disk_store::snapshot_size(orphan).is_none());
    assert_eq!(start_create(off, "next", false), Ok(id + 1));
    cancel_with(&mut io).unwrap();

    disk_store::delete_snapshot(find(id).unwrap().snap_off).unwrap();
    assert_eq!(restore(Some(&sector)), 0);
    assert!(copy_dirty().is_some());
    let (gen, _) = copy_dirty().unwrap();
    ack_dirty(gen.wrapping_add(1));
    assert!(is_dirty());
    ack_dirty(gen);
    assert!(!is_dirty());
    teardown();
}

#[test]
fn tick_drives_the_async_perc_path() {
    let off = setup();
    assert_eq!(steps_per_tick(true), 1);
    assert_eq!(steps_per_tick(false), 16);
    megaraid::perc_async_test_arm();
    let inflight = || (0..megaraid::MFI_POOL_SLOTS as u8).find(|&i| megaraid::perc_async_test_slot_state(i) == 1);
    start_create(off, "perc", false).unwrap();
    tick_snap();
    assert_eq!(job().copied, 0);
    megaraid::perc_async_test_complete(inflight().unwrap(), true);
    tick_snap();
    assert!(matches!(job().io, Io::Writing(_)));
    megaraid::perc_async_test_complete(inflight().unwrap(), true);
    tick_snap();
    assert_eq!(job().copied, CHUNK as u64);
    megaraid::perc_async_test_timeout(inflight().unwrap());
    tick_snap();
    assert_eq!(job().state, SnapState::Failed);
    assert_eq!(extents(), 0);
    megaraid::perc_async_test_disarm();
    for src in [include_str!("host_nic_coexist.rs"), include_str!("perc_boot_choice.rs"), include_str!("host_nic_listen.rs")] {
        assert!(src.contains("crate::mgmt::guest_snap::tick_snap();"));
        assert!(src.contains("crate::mgmt::megaraid::flush_guest_snap();"));
    }
    assert!(include_str!("megaraid.rs").contains("perc_load_guest_snap(bar, target, bytes, frame, data, table_read);"));
    teardown();
}

#[test]
fn request_bodies_are_strict() {
    assert_eq!(parse_create(r#"{"name":"pre-patch","memory":true}"#), Ok(("pre-patch", true)));
    assert_eq!(parse_create(" { \"memory\" : false , \"name\":\"a.b_C\" } "), Ok(("a.b_C", false)));
    assert_eq!(parse_create(r#"{"name":"x"}"#), Ok(("x", false)));
    assert_eq!(parse_create("{}"), Err("name"));
    assert_eq!(parse_create(r#"{"name":"no way"}"#), Err("name"));
    for bad in [
        "",
        "[]",
        r#"{"name":"x",}"#,
        r#"{"name":"x","name":"y"}"#,
        r#"{"name":"x","memory":1}"#,
        r#"{"name":"x","memory":"true"}"#,
        r#"{"name":"x","extra":true}"#,
        r#"{"name":"x\"y"}"#,
        r#"{"name":"x"}{}"#,
        r#"{"name":"x""#,
    ] {
        assert_eq!(parse_create(bad), Err("json"), "{bad}");
    }
    let long = format!("{{\"name\":\"x\"{}}}", " ".repeat(300));
    assert_eq!(parse_create(&long), Err("json"));
    assert_eq!(parse_revert(""), Ok(false));
    assert_eq!(parse_revert("{}"), Ok(false));
    assert_eq!(parse_revert(r#"{"disk_only":true}"#), Ok(true));
    assert_eq!(parse_revert(r#"{"disk_only":true,"disk_only":false}"#), Err("json"));
    assert_eq!(parse_revert(r#"{"x":1}"#), Err("json"));
}

fn http(req: &str) -> String {
    let mut out = vec![0u8; crate::mgmt::http::HTTP_RESPONSE_CAP];
    let n = crate::mgmt::http::handle_http_request(
        &mut crate::mgmt::VmTable::new(),
        &mut crate::mgmt::datastore::ImageTable::new(),
        &mut crate::mgmt::iso::IsoDeployPlan::empty(),
        &mut crate::mgmt::iso_install::InstallToDiskPlan::empty(),
        req,
        &mut out,
    )
    .unwrap();
    String::from_utf8(out[..n].to_vec()).unwrap()
}

#[test]
fn rest_requires_auth_and_maps_errors() {
    use RestMethod::*;
    let off = setup_bootable();
    let create = format!("/perc/disks/{off}/snapshots");
    for (m, p) in [
        (Get, "/perc/snapshots"),
        (Get, "/perc/snapshot/status"),
        (Post, "/perc/snapshot/cancel"),
        (Post, create.as_str()),
        (Post, "/perc/snapshots/1/revert"),
        (Delete, "/perc/snapshots/1"),
    ] {
        assert_eq!(guest_catalog_rest_with_body(m, p, false, ""), GuestCatalogHttp::Unauthorized);
        let verb = match m {
            Get => "GET",
            Post => "POST",
            _ => "DELETE",
        };
        assert!(http(&format!("{verb} {p} HTTP/1.1\r\n\r\n")).starts_with("HTTP/1.1 401"), "{p}");
    }
    let auth = "Authorization: Bearer raynu-v-bringup\r\n";
    let body = r#"{"name":"web"}"#;
    let resp = http(&format!("POST {create} HTTP/1.1\r\n{auth}Content-Length: {}\r\n\r\n{body}", body.len()));
    assert!(resp.ends_with("{\"ok\":true,\"snap_id\":1}"), "{resp}");
    refused(Post, &create, body, 409, "busy");
    let mut io = Mem::default();
    finish(&mut io);
    let resp = http(&format!("GET /perc/snapshots HTTP/1.1\r\n{auth}\r\n"));
    let (head, json) = resp.split_once("\r\n\r\n").unwrap();
    assert!(head.contains(&format!("Content-Length: {}\r\n", json.len())), "{resp}");
    assert!(json.contains(&format!(
        "{{\"id\":1,\"off\":{off},\"name\":\"web\",\"disk_mib\":8193,\"mem_mib\":0,\"has_memory\":false,\"windows\":false,\"vcpus\":1,\"created_unix\":"
    )), "{json}");
    assert!(json.contains("\"job\":{\"ok\":true,\"state\":\"done\",\"op\":\"create\""));
    let resp = http(&format!("GET /perc/snapshot/status HTTP/1.1\r\n{auth}\r\n"));
    for k in ["state", "op", "off", "snap_id", "copied_bytes", "total_bytes", "reason"] {
        assert!(resp.contains(&format!("\"{k}\":")), "{k}");
    }
    assert!(rest(Get, "/perc/guests", "").1.contains("\"snaps\":1"));

    refused(Post, &create, r#"{"name":"bad name"}"#, 400, "name");
    refused(Post, &create, "nope", 400, "json");
    refused(Post, "/perc/disks/12345/snapshots", body, 409, "nodisk");
    refused(Post, &create, r#"{"name":"m","memory":true}"#, 409, "stopped");
    refused(Post, "/perc/snapshots/99/revert", "", 404, "nosnap");
    refused(Post, "/perc/snapshots/99999999999/revert", "", 404, "nosnap");
    refused(Post, "/perc/snapshots/1/revert", "{", 400, "json");
    refused(Delete, "/perc/snapshots/99", "", 404, "nosnap");
    refused(Post, "/perc/snapshot/cancel", "", 409, "idle");
    assert_eq!(rest(Post, "/perc/snapshots/1", "").0, 400);
    assert_eq!(rest(Get, &create, "").0, 400);

    boot(off, 0, 1);
    refused(Post, &create, body, 409, "running");
    refused(Post, "/perc/snapshots/1/revert", "", 409, "running");
    snap_mock::set_handoff(0, false);
    refused(Post, &create, r#"{"name":"m","memory":true}"#, 409, "firmware");
    snap_mock::set_handoff(0, true);
    assert_eq!(rest(Post, &create, r#"{"name":"m","memory":true}"#).0, 200);
    assert_eq!(rest(Post, "/perc/snapshot/cancel", "").0, 200);
    assert!(!guest_pause::is_paused(0));
    let resp = http(&format!("DELETE /perc/snapshots/1 HTTP/1.1\r\n{auth}\r\n"));
    assert!(resp.ends_with("{\"ok\":true,\"deleted\":1}"), "{resp}");
    assert!(!rest(Get, "/perc/guests", "").1.contains("\"snaps\""));
    assert!(crate::mgmt::openapi::openapi_v1_matches_routes());
    teardown();
}

#[test]
fn worst_case_json_fits() {
    let off = setup();
    let mut offs = vec![off];
    for _ in 1..16 {
        offs.push(disk_store::carve(64).unwrap().spare_off);
    }
    for (i, &o) in offs[..8].iter().enumerate() {
        insert_for_test(row(0, o, (5000 + i as u64) * MIB));
    }
    let (st, text) = rest(RestMethod::Get, "/perc/guests", "");
    assert_eq!(st, 200);
    assert_eq!(text.matches("\"snaps\":1").count(), 8);
    assert!(text.len() + 4096 < 12288, "{}", text.len());

    with_snap(|sh| {
        for r in sh.table.rows.iter_mut() {
            r.id = u32::MAX;
            r.guest_off = u64::MAX;
            r.created_unix = u64::MAX;
            r.disk_mib = u32::MAX;
            r.mem_mib = u32::MAX;
            r.name = [b'W'; NAME_MAX];
            r.name_len = NAME_MAX as u8;
        }
        sh.job.state = SnapState::Canceled;
        sh.job.op = SnapOp::Revert;
        sh.job.row = sh.table.rows[0];
        sh.job.copied = u64::MAX;
        sh.job.total = u64::MAX;
        sh.job.reason = "pause_timeout";
    });
    let mut b = [0u8; LIST_CAP];
    let n = list_json(&mut b);
    assert!(n > 0 && n + 512 < LIST_CAP, "{n}");
    let mut s = [0u8; STATUS_CAP];
    let n = status_json(&mut s);
    assert!(n > 0 && n + 64 < STATUS_CAP, "{n}");
    assert_eq!(list_json(&mut [0u8; 64]), 0);
    teardown();
}
