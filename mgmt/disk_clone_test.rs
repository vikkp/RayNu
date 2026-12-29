use super::*;
use crate::mgmt::disk_store::{
    attach_vd, carve, delete_disk, disk_known, grow, is_template, reset_for_test, set_template,
};
use crate::mgmt::guest_nic::{panel_save, panel_snapshot, NicDraft, NicMode};
use crate::mgmt::megaraid::IRON_LD1_BYTES;

fn setup() {
    reset_for_test();
    reset_for_test_clone();
    crate::mgmt::guest_cpu::restore(&[0u8; 512]);
    crate::mgmt::cloud_init::reset_for_test();
    crate::mgmt::guest_nic::clear_panel_for_test();
    let _ = crate::mgmt::guest_autostart::clear();
    for slot in 0..crate::guest::slot::MAX_GUESTS {
        crate::guest::slot::set_on(slot, false);
    }
    attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
}

fn reset_for_test_clone() {
    crate::mgmt::disk_clone::reset_for_test();
}

fn fill_pattern(buf: &mut [u8], salt: u8) {
    for (i, b) in buf.iter_mut().enumerate() {
        *b = if i % 4096 < 64 {
            salt.wrapping_add((i / 4096) as u8)
        } else {
            0
        };
    }
}

fn copy_pair<'a>(
    src_off: u64,
    dst_off: u64,
    src: &'a mut [u8],
    dst: &'a mut [u8],
) -> impl FnMut(u64, u64, u64, u64, &mut [u8]) -> crate::mgmt::megaraid::CloneChunkOutcome + 'a {
    move |s, d, _total, rel, buf| {
        if s != src_off || d != dst_off {
            return crate::mgmt::megaraid::CloneChunkOutcome::Failed;
        }
        let at = rel as usize;
        if at + buf.len() > src.len() || at + buf.len() > dst.len() {
            return crate::mgmt::megaraid::CloneChunkOutcome::Failed;
        }
        buf.copy_from_slice(&src[at..at + buf.len()]);
        dst[at..at + buf.len()].copy_from_slice(buf);
        crate::mgmt::megaraid::CloneChunkOutcome::Copied
    }
}

fn run_clone(src_off: u64, dst_off: u64, src: &mut [u8], dst: &mut [u8]) {
    let mut guard = 0usize;
    while is_busy(src_off) || is_busy(dst_off) {
        assert!(step_clone_with(16, copy_pair(src_off, dst_off, src, dst)));
        guard += 1;
        assert!(guard < 10_000, "clone did not finish");
    }
}

#[test]
fn clone_copies_every_chunk_from_a_disk_and_a_template() {
    setup();
    let src = carve(64).unwrap();
    let bytes = src.disk_bytes as usize;
    let mut src_mem = vec![0u8; bytes];
    fill_pattern(&mut src_mem, 0xA5);
    let mut dst_mem = vec![0xFFu8; bytes];
    let (dst, total) = start_clone(src.spare_off, None).unwrap();
    assert_eq!(total, src.disk_bytes);
    assert!(is_busy(src.spare_off));
    assert!(is_busy(dst));
    assert!(!is_template(dst));
    run_clone(src.spare_off, dst, &mut src_mem, &mut dst_mem);
    assert_eq!(src_mem, dst_mem);
    assert!(disk_known(dst));
    assert!(!is_template(dst));

    set_template(src.spare_off, true).unwrap();
    fill_pattern(&mut src_mem, 0x3C);
    dst_mem.fill(0x11);
    let (dst2, _) = start_clone(src.spare_off, None).unwrap();
    assert!(!is_template(dst2), "clone of a template stays writable");
    run_clone(src.spare_off, dst2, &mut src_mem, &mut dst_mem);
    assert_eq!(src_mem, dst_mem);
    assert!(is_template(src.spare_off));
    setup();
}

#[test]
fn clone_copies_linux_and_windows_profiles_and_optional_seed() {
    setup();
    let linux = carve(64).unwrap();
    crate::mgmt::guest_cpu::save_profile(linux.spare_off, 2, false, 4096).unwrap();
    let spec = crate::mgmt::cloud_init::validate_seed(
        "clone01",
        "ubuntu",
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab",
        crate::mgmt::cloud_init::SeedMode::Cloud,
    )
    .unwrap();
    let (dst, _) = start_clone(linux.spare_off, Some(spec)).unwrap();
    assert_eq!(crate::mgmt::guest_cpu::count(dst), 2);
    assert_eq!(crate::mgmt::guest_cpu::ram_mib(dst), 4096);
    assert!(!crate::mgmt::guest_cpu::is_windows(dst));
    assert_eq!(
        crate::mgmt::cloud_init::get(dst)
            .unwrap()
            .spec
            .hostname_str(),
        "clone01"
    );
    cancel_clone();
    assert!(!disk_known(dst));
    assert!(crate::mgmt::cloud_init::get(dst).is_none());
    assert_eq!(crate::mgmt::guest_cpu::count(dst), 1);

    let win = carve(64).unwrap();
    crate::mgmt::guest_cpu::save_profile(win.spare_off, 2, true, 4096).unwrap();
    assert_eq!(
        start_clone(win.spare_off, Some(spec)).unwrap_err(),
        "windows"
    );
    let (wdst, _) = start_clone(win.spare_off, None).unwrap();
    assert!(crate::mgmt::guest_cpu::is_windows(wdst));
    assert_eq!(crate::mgmt::guest_cpu::count(wdst), 2);
    assert_eq!(crate::mgmt::guest_cpu::ram_mib(wdst), 4096);
    cancel_clone();
    setup();
}

#[test]
fn clone_does_not_copy_vnic_or_autostart() {
    setup();
    let _auto = crate::mgmt::guest_autostart::test_lock();
    let src = carve(64).unwrap();
    panel_save(
        IRON_LD1_BYTES,
        NicDraft {
            spare_off: src.spare_off,
            mode: NicMode::Manual,
            prefix: 24,
            ipv4: [10, 99, 99, 50],
            gateway: [10, 99, 99, 1],
            dns: [10, 99, 99, 1],
        },
    )
    .unwrap();
    assert!(crate::mgmt::guest_autostart::remember(
        crate::mgmt::guest_autostart::AutoEntry {
            spare_off: src.spare_off,
            disk_bytes: src.disk_bytes,
            kind: crate::mgmt::perc_boot_choice::CHOICE_TAIL_BOOT,
        },
        0,
    ));
    let (dst, _) = start_clone(src.spare_off, None).unwrap();
    assert!(panel_snapshot().get(src.spare_off).is_some());
    assert!(panel_snapshot().get(dst).is_none());
    assert!(crate::mgmt::guest_autostart::shown()
        .entries
        .iter()
        .flatten()
        .any(|e| e.spare_off == src.spare_off));
    assert!(!crate::mgmt::guest_autostart::shown()
        .entries
        .iter()
        .flatten()
        .any(|e| e.spare_off == dst));
    cancel_clone();
    let _ = crate::mgmt::guest_autostart::clear();
    setup();
}

#[test]
fn clone_busy_blocks_mutate_and_second_start_and_rolls_back() {
    setup();
    let src = carve(64).unwrap();
    let (dst, _) = start_clone(src.spare_off, None).unwrap();
    assert_eq!(start_clone(src.spare_off, None).unwrap_err(), "busy");
    assert_eq!(grow(src.spare_off, 128).unwrap_err(), "cloning");
    assert_eq!(grow(dst, 128).unwrap_err(), "cloning");
    assert_eq!(delete_disk(src.spare_off).unwrap_err(), "cloning");
    assert_eq!(delete_disk(dst).unwrap_err(), "cloning");
    assert_eq!(set_template(src.spare_off, true).unwrap_err(), "cloning");
    assert_eq!(set_template(dst, true).unwrap_err(), "cloning");

    let start = crate::mgmt::guest_catalog::guest_catalog_rest(
        crate::mgmt::api::RestMethod::Post,
        &format!("/perc/guests/disk/{}/start", src.spare_off),
        true,
    );
    match start {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready {
            status, body, len, ..
        } => {
            assert_eq!(status, 409);
            assert!(core::str::from_utf8(&body[..len])
                .unwrap()
                .contains("cloning"));
        }
        other => panic!("{other:?}"),
    }

    assert!(cancel_clone());
    assert!(!disk_known(dst));
    assert!(disk_known(src.spare_off));

    let (dst2, _) = start_clone(src.spare_off, None).unwrap();
    let mut fail = |_s, _d, _t, _r, _b: &mut [u8]| crate::mgmt::megaraid::CloneChunkOutcome::Failed;
    assert!(!step_clone_with(1, &mut fail));
    assert!(!disk_known(dst2));
    assert!(disk_known(src.spare_off));
    setup();
}

#[test]
fn clone_rest_auth_and_status() {
    setup();
    let src = carve(64).unwrap();
    for path in [
        format!("/perc/disks/{}/clone", src.spare_off),
        "/perc/clone/cancel".to_string(),
    ] {
        let denied = crate::mgmt::guest_catalog::guest_catalog_rest(
            crate::mgmt::api::RestMethod::Post,
            &path,
            false,
        );
        assert_eq!(
            denied,
            crate::mgmt::guest_catalog::GuestCatalogHttp::Unauthorized
        );
    }
    let denied = crate::mgmt::guest_catalog::guest_catalog_rest(
        crate::mgmt::api::RestMethod::Get,
        "/perc/clone/status",
        false,
    );
    assert_eq!(
        denied,
        crate::mgmt::guest_catalog::GuestCatalogHttp::Unauthorized
    );
    for action in ["template", "untemplate"] {
        let denied = crate::mgmt::disk_store::disk_store_rest(
            crate::mgmt::api::RestMethod::Post,
            &format!("/perc/disks/{}/{action}", src.spare_off),
            false,
        );
        assert!(matches!(
            denied,
            crate::mgmt::disk_store::StoreHttp::Unauthorized
        ));
    }
    let started = crate::mgmt::guest_catalog::guest_catalog_rest(
        crate::mgmt::api::RestMethod::Post,
        &format!("/perc/disks/{}/clone", src.spare_off),
        true,
    );
    match started {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready {
            status, body, len, ..
        } => {
            assert_eq!(status, 200);
            let text = core::str::from_utf8(&body[..len]).unwrap();
            assert!(text.contains("\"dst_off\":"), "{text}");
        }
        other => panic!("{other:?}"),
    }
    let status = crate::mgmt::guest_catalog::guest_catalog_rest(
        crate::mgmt::api::RestMethod::Get,
        "/perc/clone/status",
        true,
    );
    match status {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready {
            status, body, len, ..
        } => {
            assert_eq!(status, 200);
            let text = core::str::from_utf8(&body[..len]).unwrap();
            assert!(text.contains("\"state\":\"cloning\""), "{text}");
        }
        other => panic!("{other:?}"),
    }
    let cancel = crate::mgmt::guest_catalog::guest_catalog_rest(
        crate::mgmt::api::RestMethod::Post,
        "/perc/clone/cancel",
        true,
    );
    match cancel {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, .. } => {
            assert_eq!(status, 200);
        }
        other => panic!("{other:?}"),
    }
    setup();
}

#[test]
fn clone_busy_chunk_pauses_without_rollback_and_resumes() {
    setup();
    let src = carve(64).unwrap();
    let bytes = src.disk_bytes as usize;
    let mut src_mem = vec![0u8; bytes];
    fill_pattern(&mut src_mem, 0x5A);
    let mut dst_mem = vec![0xFFu8; bytes];
    let (dst, _) = start_clone(src.spare_off, None).unwrap();
    let mut paused = 0usize;
    let mut busy_once = |s, d, total, rel, buf: &mut [u8]| {
        if paused == 0 {
            paused = 1;
            return crate::mgmt::megaraid::CloneChunkOutcome::Busy;
        }
        copy_pair(src.spare_off, dst, &mut src_mem, &mut dst_mem)(s, d, total, rel, buf)
    };
    assert!(step_clone_with(16, &mut busy_once));
    assert!(is_busy(src.spare_off));
    assert!(is_busy(dst));
    assert!(disk_known(dst));
    let mut status = [0u8; 256];
    let n = status_json(&mut status);
    let text = core::str::from_utf8(&status[..n]).unwrap();
    assert!(text.contains("\"state\":\"cloning\""), "{text}");
    assert!(text.contains("\"copied_bytes\":0"), "{text}");
    run_clone(src.spare_off, dst, &mut src_mem, &mut dst_mem);
    assert_eq!(src_mem, dst_mem);
    assert!(disk_known(dst));
    setup();
}

#[test]
fn clone_refuses_autoinstall_seed_and_accepts_cloud_seed() {
    setup();
    let src = carve(64).unwrap();
    let auto = crate::mgmt::cloud_init::validate_seed(
        "cloneai",
        "ubuntu",
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab",
        crate::mgmt::cloud_init::SeedMode::Autoinstall,
    )
    .unwrap();
    assert_eq!(
        start_clone(src.spare_off, Some(auto)).unwrap_err(),
        "clone_autoinstall"
    );
    let cloud = crate::mgmt::cloud_init::validate_seed(
        "clonecl",
        "ubuntu",
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab",
        crate::mgmt::cloud_init::SeedMode::Cloud,
    )
    .unwrap();
    let (dst, _) = start_clone(src.spare_off, Some(cloud)).unwrap();
    assert_eq!(
        crate::mgmt::cloud_init::get(dst)
            .unwrap()
            .spec
            .hostname_str(),
        "clonecl"
    );
    assert_eq!(
        crate::mgmt::cloud_init::get(dst).unwrap().spec.mode,
        crate::mgmt::cloud_init::SeedMode::Cloud
    );
    cancel_clone();
    setup();
}

fn inflight_slot() -> u8 {
    for slot in 0..crate::mgmt::megaraid::MFI_POOL_SLOTS as u8 {
        if crate::mgmt::megaraid::perc_async_test_slot_state(slot) == 1 {
            return slot;
        }
    }
    panic!("no in-flight slot");
}

#[test]
fn clone_copies_chunk_zero_last_and_flips_cloning_flag() {
    setup();
    let src = carve(64).unwrap();
    let bytes = src.disk_bytes as usize;
    let mut src_mem = vec![0u8; bytes];
    fill_pattern(&mut src_mem, 0x91);
    let mut dst_mem = vec![0xFFu8; bytes];
    let (dst, _) = start_clone(src.spare_off, None).unwrap();
    assert!(crate::mgmt::disk_store::is_cloning_extent(dst));
    let mut order = [0u64; 2048];
    let mut n = 0usize;
    while is_busy(src.spare_off) || is_busy(dst) {
        let mut copy = copy_pair(src.spare_off, dst, &mut src_mem, &mut dst_mem);
        assert!(step_clone_with(1, |s, d, total, rel, buf| {
            if n < order.len() {
                order[n] = rel;
                n += 1;
            }
            copy(s, d, total, rel, buf)
        }));
    }
    assert!(n >= 2, "{n}");
    assert_ne!(order[0], 0);
    assert_eq!(order[n - 1], 0);
    assert_eq!(src_mem, dst_mem);
    assert!(!crate::mgmt::disk_store::is_cloning_extent(dst));
    assert!(disk_known(dst));
    setup();
}

#[test]
fn abandoned_cloning_extent_survives_reset_and_can_be_deleted() {
    setup();
    let src = carve(64).unwrap();
    let (dst, _) = start_clone(src.spare_off, None).unwrap();
    assert!(crate::mgmt::disk_store::is_cloning_extent(dst));
    crate::mgmt::disk_clone::reset_for_test();
    assert!(crate::mgmt::disk_store::is_cloning_extent(dst));
    assert!(disk_known(dst));
    assert_eq!(grow(dst, 128).unwrap_err(), "cloning");
    assert_eq!(set_template(dst, true).unwrap_err(), "cloning");
    assert_eq!(start_clone(dst, None).unwrap_err(), "cloning");
    let start = crate::mgmt::guest_catalog::guest_catalog_rest(
        crate::mgmt::api::RestMethod::Post,
        &format!("/perc/guests/disk/{dst}/start"),
        true,
    );
    match start {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 409);
            assert!(core::str::from_utf8(&body[..len]).unwrap().contains("cloning"));
        }
        other => panic!("{other:?}"),
    }
    let install = crate::mgmt::disk_store::disk_store_rest(
        crate::mgmt::api::RestMethod::Post,
        &format!("/perc/disks/{dst}/install"),
        true,
    );
    match install {
        crate::mgmt::disk_store::StoreHttp::Json { status, len, body } => {
            assert_eq!(status, 409);
            assert!(core::str::from_utf8(&body[..len]).unwrap().contains("cloning"));
        }
        _ => panic!("install"),
    }
    let next = crate::mgmt::guest_catalog::guest_catalog_rest(
        crate::mgmt::api::RestMethod::Post,
        &format!("/perc/guests/disk/{dst}/boot-next/0"),
        true,
    );
    match next {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 409);
            assert!(core::str::from_utf8(&body[..len]).unwrap().contains("cloning"));
        }
        other => panic!("{other:?}"),
    }
    delete_disk(dst).unwrap();
    assert!(!disk_known(dst));
    setup();
}

#[test]
fn clone_async_pending_full_and_deferred_write_cancel() {
    setup();
    let src = carve(64).unwrap();
    crate::mgmt::megaraid::perc_async_test_arm();
    crate::mgmt::megaraid::perc_async_test_auto_complete(false);
    let (dst, total) = start_clone(src.spare_off, None).unwrap();
    tick_clone();
    assert!(is_busy(dst));
    let mut status = [0u8; 256];
    let n = status_json(&mut status);
    let text = core::str::from_utf8(&status[..n]).unwrap();
    assert!(text.contains("\"copied_bytes\":0"), "{text}");
    crate::mgmt::megaraid::perc_async_test_complete(inflight_slot(), true);
    tick_clone();
    assert!(is_busy(dst));
    assert!(cancel_clone());
    assert!(is_busy(dst), "write DMA must finish before rollback");
    assert!(disk_known(dst));
    crate::mgmt::megaraid::perc_async_test_complete(inflight_slot(), true);
    tick_clone();
    assert!(!disk_known(dst));
    assert!(!is_busy(src.spare_off));

    crate::mgmt::megaraid::perc_async_test_disarm();
    crate::mgmt::megaraid::perc_async_test_arm();
    crate::mgmt::megaraid::perc_async_test_auto_complete(false);
    let mut held = [crate::mgmt::megaraid::PercToken { slot: 0, gen: 0 };
        crate::mgmt::megaraid::MFI_POOL_SLOTS];
    for i in 0..crate::mgmt::megaraid::MFI_POOL_SLOTS {
        held[i] = crate::mgmt::megaraid::perc_async_submit_extent_read(
            src.spare_off,
            total,
            0,
            512,
        )
        .expect("fill");
    }
    let (dst2, _) = start_clone(src.spare_off, None).unwrap();
    tick_clone();
    assert!(is_busy(dst2));
    assert!(disk_known(dst2));
    for token in held {
        crate::mgmt::megaraid::perc_async_orphan(token);
    }
    cancel_clone();
    crate::mgmt::megaraid::perc_async_test_disarm();
    setup();
}
