use super::*;
use crate::guest::slot;
use crate::mgmt::guest_catalog::guest_catalog_rest;
use crate::mgmt::api::RestMethod;
use crate::mgmt::perc_boot_choice::{
    apply_spa_choice, apply_tail_boot_choice, clear_perc_spa_choice_for_test, CHOICE_BOOT,
};

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

#[test]
fn pause_state_machine_running_pausing_paused_running_and_stop() {
    let _g = lock();
    reset_for_test();
    assert_eq!(
        decide_pause(PauseState::Running, true, true),
        Ok(PauseState::Pausing)
    );
    assert_eq!(decide_stop(PauseState::Pausing), PauseState::Stopped);
    assert_eq!(decide_stop(PauseState::Paused), PauseState::Stopped);
    assert_eq!(
        decide_resume(PauseState::Paused, true),
        Ok(PauseState::Running)
    );
    assert_eq!(
        decide_pause(PauseState::Paused, true, true),
        Err(PauseRefuse::AlreadyPaused)
    );
    assert_eq!(
        decide_pause(PauseState::Pausing, true, true),
        Err(PauseRefuse::AlreadyPaused)
    );
    assert_eq!(
        decide_resume(PauseState::Running, true),
        Err(PauseRefuse::NotPaused)
    );
    assert_eq!(
        decide_pause(PauseState::Running, false, true),
        Err(PauseRefuse::Idle)
    );
    assert_eq!(
        decide_pause(PauseState::Running, true, false),
        Err(PauseRefuse::Tsc)
    );
    assert!(power_refused(PauseState::Paused));
    assert!(power_refused(PauseState::Pausing));
    assert!(!power_refused(PauseState::Running));
    reset_for_test();
    set_firmware_for_test(true);
    assert_eq!(request_pause(0, true), Err(PauseRefuse::Firmware));
    set_firmware_for_test(false);
    reset_for_test();
}

#[test]
fn tsc_offset_keeps_guest_tsc_across_three_cycles_and_wrap() {
    let _g = lock();
    let mut offset = 0u64;
    let mut host = 1_000u64;
    for pause_len in [50u64, 80, 120] {
        let guest_at_pause = guest_tsc(host, offset);
        let pause = host;
        host = host.wrapping_add(pause_len);
        offset = next_tsc_offset(offset, pause, host);
        assert_eq!(guest_tsc(host, offset), guest_at_pause);
        host = host.wrapping_add(10);
    }
    let pause = u64::MAX - 5;
    let resume = 10u64;
    let prev = 7u64;
    let next = next_tsc_offset(prev, pause, resume);
    assert_eq!(guest_tsc(resume, next), guest_tsc(pause, prev));
}

#[test]
fn request_pause_resume_and_stop_clear_slot_state() {
    let _g = lock();
    reset_for_test();
    slot::set_on(0, true);
    assert!(slot::is_on(0));
    request_pause(0, true).unwrap();
    assert!(is_paused(0));
    assert!(slot::is_on(0), "paused slot stays on");
    assert_eq!(request_pause(0, true), Err(PauseRefuse::AlreadyPaused));
    request_resume(0, true).unwrap();
    assert_eq!(state_of(0), PauseState::Running);
    assert_eq!(request_resume(0, true), Err(PauseRefuse::NotPaused));
    request_pause(0, true).unwrap();
    note_stopped(0);
    assert_eq!(state_of(0), PauseState::Stopped);
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn http_pause_resume_auth_target_and_409s() {
    let _g = lock();
    reset_for_test();
    clear_perc_spa_choice_for_test();
    let unauth = guest_catalog_rest(RestMethod::Post, "/perc/guests/pause", false);
    assert_eq!(unauth, crate::mgmt::guest_catalog::GuestCatalogHttp::Unauthorized);
    let idle = guest_catalog_rest(RestMethod::Post, "/perc/guests/pause", true);
    match idle {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 409);
            assert!(std::str::from_utf8(&body[..len]).unwrap().contains("idle"));
        }
        other => panic!("{other:?}"),
    }
    slot::with_slot(0, || apply_spa_choice(true, CHOICE_BOOT));
    let paused = guest_catalog_rest(RestMethod::Post, "/perc/guests/pause", true);
    match paused {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 200, "{}", std::str::from_utf8(&body[..len]).unwrap());
        }
        other => panic!("{other:?}"),
    }
    let again = guest_catalog_rest(RestMethod::Post, "/perc/guests/pause", true);
    match again {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 409);
            assert!(std::str::from_utf8(&body[..len])
                .unwrap()
                .contains("already_paused"));
        }
        other => panic!("{other:?}"),
    }
    let shut = guest_catalog_rest(RestMethod::Post, "/perc/guests/power/shutdown", true);
    match shut {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 409);
            assert!(std::str::from_utf8(&body[..len]).unwrap().contains("paused"));
        }
        other => panic!("{other:?}"),
    }
    let reboot = guest_catalog_rest(RestMethod::Post, "/perc/guests/disk/0/power/reboot", true);
    match reboot {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 409);
            assert!(std::str::from_utf8(&body[..len]).unwrap().contains("paused"));
        }
        other => panic!("{other:?}"),
    }
    let resumed = guest_catalog_rest(RestMethod::Post, "/perc/guests/resume", true);
    match resumed {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, .. } => {
            assert_eq!(status, 200);
        }
        other => panic!("{other:?}"),
    }
    let not_paused = guest_catalog_rest(RestMethod::Post, "/perc/guests/resume", true);
    match not_paused {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 409);
            assert!(std::str::from_utf8(&body[..len]).unwrap().contains("not_paused"));
        }
        other => panic!("{other:?}"),
    }
    let targeted = guest_catalog_rest(RestMethod::Post, "/perc/guests/disk/0/pause", true);
    match targeted {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, .. } => {
            assert_eq!(status, 200);
        }
        other => panic!("{other:?}"),
    }
    let tresume = guest_catalog_rest(RestMethod::Post, "/perc/guests/disk/0/resume", true);
    match tresume {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, .. } => {
            assert_eq!(status, 200);
        }
        other => panic!("{other:?}"),
    }
    slot::with_slot(1, || {
        apply_tail_boot_choice(true, crate::mgmt::megaraid::IRON_LD1_BYTES, 10_240 * 1024 * 1024)
    });
    let which = guest_catalog_rest(RestMethod::Post, "/perc/guests/pause", true);
    match which {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 409);
            assert!(std::str::from_utf8(&body[..len]).unwrap().contains("which"));
        }
        other => panic!("{other:?}"),
    }
    let named = guest_catalog_rest(
        RestMethod::Post,
        "/perc/guests/disk/8589934592/pause",
        true,
    );
    match named {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, .. } => {
            assert_eq!(status, 200);
        }
        other => panic!("{other:?}"),
    }
    set_firmware_for_test(true);
    let fw = guest_catalog_rest(RestMethod::Post, "/perc/guests/disk/0/pause", true);
    match fw {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 409);
            assert!(std::str::from_utf8(&body[..len]).unwrap().contains("firmware"));
        }
        other => panic!("{other:?}"),
    }
    set_firmware_for_test(false);
    set_tsc_ok_for_test(false);
    let _ = guest_catalog_rest(RestMethod::Post, "/perc/guests/disk/8589934592/resume", true);
    let tsc = guest_catalog_rest(RestMethod::Post, "/perc/guests/disk/0/pause", true);
    match tsc {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready { status, body, len, .. } => {
            assert_eq!(status, 409);
            assert!(std::str::from_utf8(&body[..len]).unwrap().contains("tsc"));
        }
        other => panic!("{other:?}"),
    }
    clear_perc_spa_choice_for_test();
    reset_for_test();
}
