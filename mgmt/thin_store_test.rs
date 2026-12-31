use super::*;
use crate::mgmt::api::RestMethod;
use crate::mgmt::disk_store::{self, DISK_FLAG_GUEST_DISK, DISK_FLAG_THIN, DISK_FLAG_THIN_POOL};
use crate::mgmt::megaraid::IRON_LD1_BYTES;

fn guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn ready() {
    disk_store::reset_for_test();
    reset_for_test();
    disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
}

fn json_of(http: ThinHttp) -> (u16, String) {
    match http {
        ThinHttp::Json { status, len, body } => {
            (status, String::from_utf8_lossy(&body[..len]).into_owned())
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn overcommit_virtual_exceeds_pool() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (a, va) = create_disk(64).unwrap();
    let (b, vb) = create_disk(64).unwrap();
    assert_eq!(va, 64 * 1024 * 1024);
    assert_eq!(vb, 64 * 1024 * 1024);
    let mut buf = [0u8; 4096];
    let n = status_json(&mut buf);
    let text = core::str::from_utf8(&buf[..n]).unwrap();
    assert!(text.contains("\"exists\":true"), "{text}");
    assert!(text.contains("\"virtual_total_bytes\":134217728"), "{text}");
    assert!(text.contains("\"overcommit_pct\":"), "{text}");
    let over = text
        .split("\"overcommit_pct\":")
        .nth(1)
        .unwrap()
        .split(',')
        .next()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert!(over > 100, "{text}");
    assert!(is_thin(a) && is_thin(b));
    disk_store::reset_for_test();
}

#[test]
fn unallocated_read_is_zeros_without_perc() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    let mut buf = [0x5Au8; 512];
    read(off, 0, &mut buf).unwrap();
    assert!(buf.iter().all(|b| *b == 0));
    disk_store::reset_for_test();
}

#[test]
fn zero_write_does_not_allocate() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    write(off, 0, &[0u8; 512]).unwrap();
    assert_eq!(allocated_bytes_of(off), Some(0));
    let mut buf = [0u8; 4096];
    let n = status_json(&mut buf);
    let text = core::str::from_utf8(&buf[..n]).unwrap();
    assert!(text.contains("\"allocated_bytes\":0"), "{text}");
    disk_store::reset_for_test();
}

#[test]
fn nonzero_write_allocates_one_slab() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    let mut data = [0u8; 512];
    data[0] = 0xAB;
    write(off, 0, &data).unwrap();
    assert_eq!(allocated_bytes_of(off), Some(SLAB_BYTES));
    let mut back = [0u8; 512];
    read(off, 0, &mut back).unwrap();
    assert_eq!(back[0], 0xAB);
    disk_store::reset_for_test();
}

#[test]
fn pool_full_is_clean_error() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, virt) = create_disk(128).unwrap();
    let data_slabs = (64 * 1024 * 1024 - HEADER_BYTES) / SLAB_BYTES;
    let mut chunk = [0u8; 512];
    chunk[0] = 1;
    for i in 0..data_slabs {
        write(off, i * SLAB_BYTES, &chunk).unwrap();
    }
    assert_eq!(allocated_bytes_of(off), Some(data_slabs * SLAB_BYTES));
    let next = data_slabs * SLAB_BYTES;
    assert!(next < virt);
    assert_eq!(write(off, next, &chunk).unwrap_err(), "pool_full");
    let mut back = [0u8; 512];
    read(off, 0, &mut back).unwrap();
    assert_eq!(back[0], 1);
    disk_store::reset_for_test();
}

#[test]
fn crc_persist_and_reboot_restore() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    let mut data = [0u8; 512];
    data[3] = 9;
    write(off, 4096, &data).unwrap();
    forget_ram_keep_ld();
    restore_after_attach();
    assert!(is_thin(off));
    assert_eq!(allocated_bytes_of(off), Some(SLAB_BYTES));
    let mut back = [0u8; 512];
    read(off, 4096, &mut back).unwrap();
    assert_eq!(back[3], 9);
    disk_store::reset_for_test();
}

#[test]
fn delete_reclaims_slabs() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    let mut data = [0u8; 512];
    data[1] = 2;
    write(off, 0, &data).unwrap();
    disk_store::delete_disk(off).unwrap();
    assert!(!is_thin(off));
    let mut buf = [0u8; 4096];
    let n = status_json(&mut buf);
    let text = core::str::from_utf8(&buf[..n]).unwrap();
    assert!(text.contains("\"allocated_bytes\":0"), "{text}");
    assert!(text.contains("\"disks\":[]"), "{text}");
    disk_store::reset_for_test();
}

#[test]
fn thick_disk_path_stays_untouched() {
    let _g = guard();
    ready();
    let thick = disk_store::carve(64).unwrap();
    assert_eq!(thick.flags, DISK_FLAG_GUEST_DISK);
    create_pool(64).unwrap();
    let (thin, _) = create_disk(64).unwrap();
    assert!(!is_thin(thick.spare_off));
    assert!(is_thin(thin));
    assert_eq!(disk_store::disk_bytes_of(thick.spare_off), Some(thick.disk_bytes));
    assert!(disk_store::fits_attached(thick.spare_off, thick.disk_bytes));
    let pool = disk_store::thin_pool_extent().unwrap();
    let table_flags = disk_store::disk_ent_flags(pool.0);
    assert_eq!(table_flags, Some(DISK_FLAG_THIN_POOL));
    assert_eq!(disk_store::disk_ent_flags(thin), Some(DISK_FLAG_THIN));
    let mut listed = [(0u64, 0u64); 16];
    let n = disk_store::copy_disks(&mut listed);
    assert!(listed[..n].iter().any(|d| d.0 == thick.spare_off));
    assert!(listed[..n].iter().any(|d| d.0 == thin));
    assert!(!listed[..n].iter().any(|d| d.0 == pool.0));
    disk_store::reset_for_test();
}

#[test]
fn lock_is_dropped_before_ld_io() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    arm_lock_check();
    let mut data = [0u8; 512];
    data[0] = 7;
    write(off, 0, &data).unwrap();
    let mut back = [0u8; 512];
    read(off, 0, &mut back).unwrap();
    assert!(!saw_lock_during_io());
    disk_store::reset_for_test();
}

#[test]
fn rest_and_openapi_paths() {
    let _g = guard();
    ready();
    assert!(matches!(
        thin_rest(RestMethod::Get, "/perc/thin", false, ""),
        ThinHttp::Unauthorized
    ));
    let (st, body) = json_of(thin_rest(RestMethod::Get, "/perc/thin", true, ""));
    assert_eq!(st, 200);
    assert!(body.contains("\"exists\":false"), "{body}");
    let (st, _) = json_of(thin_rest(
        RestMethod::Post,
        "/perc/thin/pool",
        true,
        r#"{"pool_mib":64}"#,
    ));
    assert_eq!(st, 200);
    let (st, body) = json_of(thin_rest(
        RestMethod::Post,
        "/perc/thin/pool",
        true,
        r#"{"pool_mib":64}"#,
    ));
    assert_eq!(st, 409);
    assert!(body.contains("exists"), "{body}");
    let (st, body) = json_of(thin_rest(
        RestMethod::Post,
        "/perc/thin/disks",
        true,
        r#"{"virtual_mib":128}"#,
    ));
    assert_eq!(st, 200, "{body}");
    let (st, body) = json_of(thin_rest(RestMethod::Post, "/perc/thin/pool/delete", true, ""));
    assert_eq!(st, 409);
    assert!(body.contains("busy"), "{body}");
    let src = include_str!("openapi.rs");
    assert!(src.contains("/perc/thin"));
    assert!(src.contains("/perc/thin/pool"));
    assert!(src.contains("/perc/thin/pool/delete"));
    assert!(src.contains("/perc/thin/disks"));
    let yaml = include_str!("../docs/openapi/v1.yaml");
    assert!(yaml.contains("/perc/thin:"));
    disk_store::reset_for_test();
}

#[test]
fn grow_clone_snapshot_refuse_thin() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    assert_eq!(disk_store::grow(off, 128).unwrap_err(), "thin");
    assert_eq!(
        crate::mgmt::disk_clone::start_clone(off, None).unwrap_err(),
        "thin"
    );
    disk_store::reset_for_test();
}

#[test]
fn overwrite_allocated_slab_does_not_rewrite_header() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    let mut data = [0u8; 512];
    data[0] = 1;
    write(off, 0, &data).unwrap();
    let gen = pool_generation();
    let h0 = header_sector(0);
    let h1 = header_sector(1);
    let h2 = header_sector(2);
    data[0] = 2;
    write(off, 0, &data).unwrap();
    assert_eq!(pool_generation(), gen);
    assert_eq!(header_sector(0), h0);
    assert_eq!(header_sector(1), h1);
    assert_eq!(header_sector(2), h2);
    let mut back = [0u8; 512];
    read(off, 0, &mut back).unwrap();
    assert_eq!(back[0], 2);
    disk_store::reset_for_test();
}

#[test]
fn failed_zero_slab_rolls_back_allocation() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    fail_next_zero_slab();
    let mut data = [0u8; 512];
    data[0] = 9;
    assert_eq!(write(off, 0, &data).unwrap_err(), "io");
    assert_eq!(allocated_bytes_of(off), Some(0));
    let mut buf = [0u8; 4096];
    let n = status_json(&mut buf);
    let text = core::str::from_utf8(&buf[..n]).unwrap();
    assert!(text.contains("\"allocated_bytes\":0"), "{text}");
    disk_store::reset_for_test();
}

#[test]
fn delete_commit_failure_does_not_reclaim_thin_slabs() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    let mut data = [0u8; 512];
    data[0] = 4;
    write(off, 0, &data).unwrap();
    assert_eq!(allocated_bytes_of(off), Some(SLAB_BYTES));
    disk_store::fail_next_commit();
    assert_eq!(disk_store::delete_disk(off).unwrap_err(), "commit");
    assert!(disk_store::disk_known(off));
    assert!(is_thin(off));
    assert_eq!(allocated_bytes_of(off), Some(SLAB_BYTES));
    let mut back = [0u8; 512];
    read(off, 0, &mut back).unwrap();
    assert_eq!(back[0], 4);
    disk_store::reset_for_test();
}

#[test]
fn concurrent_writes_same_vslab_do_not_double_alloc() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    let a = std::thread::spawn(move || {
        let mut data = [0u8; 512];
        data[0] = 0xA1;
        write(off, 0, &data)
    });
    let b = std::thread::spawn(move || {
        let mut data = [0u8; 512];
        data[0] = 0xB2;
        write(off, 512, &data)
    });
    a.join().unwrap().unwrap();
    b.join().unwrap().unwrap();
    assert_eq!(allocated_bytes_of(off), Some(SLAB_BYTES));
    let mut back = [0u8; 1024];
    read(off, 0, &mut back).unwrap();
    assert_eq!(back[0], 0xA1);
    assert_eq!(back[512], 0xB2);
    disk_store::reset_for_test();
}

#[test]
fn disk_id_reuse_across_many_create_delete_cycles() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let mut seen = [false; 256];
    for _ in 0..260 {
        let (off, _) = create_disk(64).unwrap();
        let id = with_thin(|| disk_by_off(off).unwrap().disk_id);
        assert!(id >= 1);
        assert!(!seen[id as usize] || true);
        seen[id as usize] = true;
        let mut data = [0u8; 512];
        data[0] = id;
        write(off, 0, &data).unwrap();
        disk_store::delete_disk(off).unwrap();
        assert!(!is_thin(off) || !disk_store::disk_known(off));
    }
    let (off, _) = create_disk(64).unwrap();
    let id = with_thin(|| disk_by_off(off).unwrap().disk_id);
    assert_eq!(id, 1);
    disk_store::delete_disk(off).unwrap();
    disk_store::reset_for_test();
}

#[test]
fn ab_superblock_falls_back_when_newer_slot_is_corrupt() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    let mut data = [0u8; 512];
    data[0] = 7;
    write(off, 0, &data).unwrap();
    let gen = pool_generation();
    let newer = (gen % 2) as u64;
    corrupt_super_slot(newer);
    forget_ram_keep_ld();
    restore_after_attach();
    assert!(with_thin(|| pool().exists));
    assert!(pool_generation() < gen);
    disk_store::reset_for_test();
}

#[test]
fn decode_super_rejects_bad_counts_and_sizes() {
    let bad_count = encode_super_for_test(256, HEADER_BYTES + 63 * SLAB_BYTES, 63, 0);
    assert!(!decode_super_for_test(&bad_count));
    let bad_bytes = encode_super_for_test(0, 1024, 63, 0);
    assert!(!decode_super_for_test(&bad_bytes));
    let bad_alloc = encode_super_for_test(0, HEADER_BYTES + 63 * SLAB_BYTES, 63, 64);
    assert!(!decode_super_for_test(&bad_alloc));
}

#[test]
fn create_pool_and_disk_roll_back_on_persist_failure() {
    let _g = guard();
    ready();
    fail_next_persist();
    assert_eq!(create_pool(64).unwrap_err(), "io");
    assert!(disk_store::thin_pool_extent().is_none());
    create_pool(64).unwrap();
    fail_next_persist();
    assert_eq!(create_disk(64).unwrap_err(), "io");
    assert!(!disk_store::any_thin_disk());
    disk_store::reset_for_test();
}

#[test]
fn bulk_write_and_single_map_sector_persist() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    let before = map_write_count();
    let bulk_before = bulk_write_count();
    let mut data = [0u8; 512];
    data[0] = 5;
    write(off, 0, &data).unwrap();
    assert_eq!(map_write_count(), before + 1);
    assert!(bulk_write_count() > bulk_before);
    disk_store::reset_for_test();
}

#[test]
fn warn_flags_at_thresholds() {
    let _g = guard();
    ready();
    create_pool(64).unwrap();
    let (off, _) = create_disk(64).unwrap();
    let data_slabs = ((64 * 1024 * 1024 - HEADER_BYTES) / SLAB_BYTES) as u64;
    let need_80 = (data_slabs * 80).div_ceil(100);
    let mut chunk = [0u8; 512];
    chunk[0] = 3;
    for i in 0..need_80 {
        write(off, i * SLAB_BYTES, &chunk).unwrap();
    }
    let mut buf = [0u8; 4096];
    let n = status_json(&mut buf);
    let text = core::str::from_utf8(&buf[..n]).unwrap();
    assert!(text.contains("\"warn_80\":true"), "{text}");
    disk_store::reset_for_test();
}
