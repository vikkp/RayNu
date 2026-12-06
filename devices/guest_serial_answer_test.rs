use super::{
    apk_media_mounted, apk_overlay_needs_pit, apk_packages_overlay_active, begin_second_boot,
    lab_power_off_after_prove, note_tx, queued, reset, second_boot, setup_wipe_allowed, take_rx, take_setup_withheld_line,
    take_setup_withheld_log, BOOTLOADER, DISK, GRUB_ENTER, GUESTS_ISO_SETUP_NOTE, LAB_POWEROFF,
    MOUNT_EXIT, NO, PROVE, REBOOT, ROOT, SETUP, SETUP_WITHHELD_NOTE, SYS, YES,
};

#[test]
fn login_queues_root_then_setup_disk() {
    reset();
    assert_eq!(queued(), 0);
    for &b in b"localhost login:" {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, ROOT);
    reset();
    for &b in b"login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"/ # " {
        note_tx(b);
    }
    got.clear();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, SETUP);
    reset();
    for &b in b"login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    got.clear();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, SETUP);
    assert!(SETUP.len() <= 768);
    assert!(core::str::from_utf8(SETUP).unwrap().contains("KERNELOPTS="));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("console=ttyS0"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("earlycon=uart8250,io,0x3f8"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("efi=noruntime"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("/dev/vda"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("virtio_pci"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("sr_mod"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("isofs"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("modprobe -a"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("mdev -s"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("sleep 1"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("[ -b /dev/vda ]"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("mkdir -p /media/cdrom"));
    assert!(
        core::str::from_utf8(SETUP).unwrap().contains("for d in /media/*"),
        "discover nlplug mount (/media/vdb) before remount"
    );
    assert!(
        core::str::from_utf8(SETUP).unwrap().contains("{ mkdir"),
        "BusyBox ash needs space after {{ (nested 50ed61c unexpected }})"
    );
    assert!(
        core::str::from_utf8(SETUP).unwrap().contains("apks; }"),
        "BusyBox ash needs space before }}"
    );
    assert!(
        core::str::from_utf8(SETUP).unwrap().contains("/media/*/apks"),
        "ISO media repo is bare …/apks (apk appends arch; not …/apks/main)"
    );
    assert!(
        !core::str::from_utf8(SETUP).unwrap().contains("apks/main"),
        "4536b72 …/apks/main was a regression (mirror layout)"
    );
    assert!(core::str::from_utf8(SETUP).unwrap().contains("mount -t iso9660 /dev/vdb"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("||mount -t iso9660 /dev/sr0"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("/media/cdrom/apks"));
    assert!(
        core::str::from_utf8(SETUP).unwrap().contains("[ -d $R ]&&echo $R>/etc/apk/repositories"),
        "do not clobber live-init repos when discovery+mount fail"
    );
    assert!(!core::str::from_utf8(SETUP).unwrap().contains(">>"));
    assert!(
        !core::str::from_utf8(SETUP).unwrap().contains("apk update"),
        "setup-disk before apk update"
    );
    assert!(core::str::from_utf8(SETUP).unwrap().contains("BOOTLOADER=grub"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("USE_EFI=1"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("BOOT_SIZE=48"));
    assert!(core::str::from_utf8(SETUP).unwrap().contains("-s 0"));
    reset();
    assert_eq!(queued(), 0);
}

#[test]
fn apk_overlay_needs_pit_until_login() {
    reset();
    assert!(
        apk_overlay_needs_pit(),
        "linux PIT after DRIVER_OK until login"
    );
    for &b in b"login:" {
        note_tx(b);
    }
    assert!(
        !apk_overlay_needs_pit(),
        "getty login: UART first for auto-answer"
    );
    reset();
    assert!(apk_overlay_needs_pit());
    for &b in b"/ # " {
        note_tx(b);
    }
    assert!(
        apk_overlay_needs_pit(),
        "emergency / # stays PHASE_LOGIN so overlay still needs PIT"
    );
    reset();
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    assert!(
        !apk_overlay_needs_pit(),
        "live ~# SETUP: UART first"
    );
    reset();
}

#[test]
fn apk_media_mounted_latches_boot_media_ok() {
    reset();
    assert!(!apk_media_mounted());
    for &b in b"Mounting boot media: ok." {
        note_tx(b);
    }
    assert!(
        apk_media_mounted(),
        "linux PIC IRQ11 yield until mount"
    );
    reset();
    assert!(!apk_media_mounted());
    for &b in b"Installing packages to root filesystem..." {
        note_tx(b);
    }
    assert!(
        apk_media_mounted(),
        "linux PIC IRQ11 yield until mount"
    );
    reset();
    assert!(!apk_media_mounted());
    assert!(!apk_packages_overlay_active());
}

#[test]
fn apk_packages_overlay_latches_installing_not_media_ok() {
    reset();
    assert!(!apk_packages_overlay_active());
    for &b in b"Mounting boot media: ok." {
        note_tx(b);
    }
    assert!(apk_media_mounted(), "linux PIC IRQ11 yield until mount");
    assert!(
        !apk_packages_overlay_active(),
        "virtio stall dump notify reset"
    );
    for &b in b"Installing packages to root filesystem..." {
        note_tx(b);
    }
    assert!(
        apk_packages_overlay_active(),
        "virtio stall dump notify reset"
    );
    reset();
    assert!(!apk_packages_overlay_active());
}

#[test]
fn emergency_shell_without_login_queues_mount_exit() {
    reset();
    for &b in b"/ # " {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, MOUNT_EXIT);
    assert!(core::str::from_utf8(MOUNT_EXIT).unwrap().contains("exit"));
    assert!(core::str::from_utf8(MOUNT_EXIT).unwrap().contains("for d in /media/*"));
    assert!(core::str::from_utf8(MOUNT_EXIT).unwrap().contains("/media/*/apks"));
    assert!(!core::str::from_utf8(MOUNT_EXIT).unwrap().contains("apks/main"));
    assert!(
        !core::str::from_utf8(MOUNT_EXIT).unwrap().contains("setup-disk"),
        "emergency mount+exit: initramfs has no setup-disk"
    );
    for &b in b"/ # " {
        note_tx(b);
    }
    assert_eq!(take_rx(), None, "MOUNT_EXIT once");
    for &b in b"localhost login:" {
        note_tx(b);
    }
    got.clear();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, ROOT);
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    got.clear();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, SETUP);
    reset();
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    got.clear();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, SETUP);
    reset();
}

#[test]
fn gnu_grub_queues_enter_once() {
    reset();
    for &b in b"GNU GRUB" {
        note_tx(b);
    }
    assert_eq!(take_rx(), Some(GRUB_ENTER[0]));
    assert_eq!(queued(), 0);
    for &b in b"GNU GRUB" {
        note_tx(b);
    }
    assert_eq!(take_rx(), None);
    reset();
}

#[test]
fn confirm_queues_yes_then_stops() {
    reset();
    for &b in b"login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"~# " {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for _ in 0..6 {
        for &b in b"(y/n)" {
            note_tx(b);
        }
    }
    let mut n = 0u32;
    while take_rx() == Some(b'y') {
        assert_eq!(take_rx(), Some(b'\r'));
        n += 1;
    }
    assert_eq!(n, 4);
    assert_eq!(queued(), 0);
    for &b in b"Which bootloader?" {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, BOOTLOADER);
    reset();
}

#[test]
fn bootloader_prompt_queues_grub() {
    reset();
    for &b in b"login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"~# " {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"Which bootloader?" {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, BOOTLOADER);
    reset();
}

#[test]
fn confirm_bracket_yn_queues_yes() {
    reset();
    for &b in b"login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"~# " {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"WARNING: Erase the above disk(s) and continue? [y/N]: " {
        note_tx(b);
    }
    assert_eq!(take_rx(), Some(b'y'));
    assert_eq!(take_rx(), Some(b'\r'));
    assert_eq!(queued(), 0);
    reset();
}

#[test]
fn which_disk_queues_vda() {
    reset();
    for &b in b"login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"~# " {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"Which disk" {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, DISK);
    reset();
}

#[test]
fn like_to_use_queues_sys() {
    reset();
    for &b in b"login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"~# " {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"How would you like to use it? ('sys', 'data' or 'lvm')" {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, SYS);
    for &b in b"Which bootloader?" {
        note_tx(b);
    }
    got.clear();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, BOOTLOADER);
    reset();
}

#[test]
fn which_disk_would_you_like_does_not_queue_sys() {
    reset();
    for &b in b"login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"~# " {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"Which disk(s) would you like to use?" {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, DISK);
    reset();
}

#[test]
fn no_disks_available_answers_n_not_y() {
    reset();
    for &b in b"login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"~# " {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"No disks available. Try boot media? (y/n)" {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, NO);
    reset();
}

#[test]
fn please_reboot_then_shell_queues_reboot_once() {
    reset();
    for &b in b"login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"Installation is complete. Please reboot." {
        note_tx(b);
    }
    assert_eq!(queued(), 0, "Please reboot itself does not enqueue");
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, REBOOT);
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    assert_eq!(take_rx(), None, "reboot once");
    reset();
}

#[test]
fn please_reboot_after_bootloader_prompt() {
    reset();
    for &b in b"login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"~# " {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"Which bootloader?" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"Please reboot." {
        note_tx(b);
    }
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, REBOOT);
    reset();
}

#[test]
fn second_boot_answers_root_then_prove_never_setup() {
    begin_second_boot();
    assert!(second_boot());
    for &b in b"localhost login:" {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, ROOT);
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    got.clear();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, PROVE);
    assert!(core::str::from_utf8(PROVE).unwrap().contains("/proc/cmdline"));
    assert!(!got.windows(SETUP.len()).any(|w| w == SETUP));
    reset();
    assert!(!second_boot());
}

#[test]
fn lab_second_guest_types_poweroff_once_after_the_proof() {
    begin_second_boot();
    lab_power_off_after_prove();
    for &b in b"localhost login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    let mut want = PROVE.to_vec();
    want.extend_from_slice(LAB_POWEROFF);
    assert_eq!(got, want);
    assert_eq!(
        crate::mgmt::guest_power::pending(),
        Some(crate::mgmt::guest_power::PowerAsk::Shutdown)
    );
    crate::mgmt::guest_power::clear();

    // The flag is one-shot: the restarted guest proves and stays up.
    begin_second_boot();
    for &b in b"localhost login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    got.clear();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, PROVE);
    assert_eq!(crate::mgmt::guest_power::pending(), None);
    reset();
}

#[test]
fn never_prints_iso_install_ok() {
    let s = include_str!("guest_serial_answer.rs");
    assert!(!s.contains("RAYNU-V-M7-ISO-INSTALL-OK"));
    assert!(s.contains("fn note_tx("));
    let _ = YES;
}

/// Phase 0 wipe policy (iron `15e3d665`): a durable LUN never gets
/// `setup-disk` from a flag-file boot, and never once `EFI PART` was read.
#[test]
fn setup_wipe_policy_fails_safe_on_a_durable_lun() {
    // Leftover DRAM / nested file: unchanged.
    assert!(setup_wipe_allowed(false, false, false));
    assert!(setup_wipe_allowed(false, true, true));
    // LUN serving, flag-file boot: withheld.
    assert!(!setup_wipe_allowed(true, false, false));
    // LUN serving, explicit SPA Start, blank media: allowed (first install).
    assert!(setup_wipe_allowed(true, true, false));
    // LUN serving and EFI PART seen this boot: never, even after Start.
    assert!(!setup_wipe_allowed(true, true, true));
    assert!(!setup_wipe_allowed(true, false, true));
    assert!(SETUP_WITHHELD_NOTE.contains("WITHHELD"));
    assert!(!SETUP_WITHHELD_NOTE.contains("RAYNU-V-M7-ISO-INSTALL-OK"));
    assert!(GUESTS_ISO_SETUP_NOTE.contains("setup-disk withheld"));
    assert!(!GUESTS_ISO_SETUP_NOTE.contains("RAYNU-V-M7-ISO-INSTALL-OK"));
}

#[test]
fn guests_linux_iso_stops_at_the_iso_prompt() {
    use crate::mgmt::megaraid::IRON_LD1_BYTES;
    use crate::mgmt::perc_boot_choice::{
        apply_spa_choice, apply_tail_choice, clear_perc_spa_choice_for_test, guests_linux_iso_chosen,
        PercChoiceApply, CHOICE_REINSTALL,
    };
    clear_perc_spa_choice_for_test();
    assert!(!guests_linux_iso_chosen());
    assert_eq!(
        apply_spa_choice(true, CHOICE_REINSTALL),
        PercChoiceApply::Accepted
    );
    assert!(guests_linux_iso_chosen());
    reset();
    for &b in b"localhost login:" {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, ROOT);
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    got.clear();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert!(got.is_empty(), "{}", core::str::from_utf8(&got).unwrap_or(""));
    assert_eq!(
        take_setup_withheld_line(),
        Some(GUESTS_ISO_SETUP_NOTE)
    );
    clear_perc_spa_choice_for_test();
    let ten = 10_240u64 * 1024 * 1024;
    assert_eq!(
        apply_tail_choice(
            true,
            IRON_LD1_BYTES,
            crate::mgmt::megaraid::PERC_IMAGE_BYTES,
            ten
        ),
        PercChoiceApply::Accepted
    );
    reset();
    for &b in b"login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"~# " {
        note_tx(b);
    }
    got.clear();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert!(got.is_empty());
    assert_eq!(
        take_setup_withheld_line(),
        Some(GUESTS_ISO_SETUP_NOTE)
    );
    clear_perc_spa_choice_for_test();
    reset();
    for &b in b"login:" {
        note_tx(b);
    }
    while take_rx().is_some() {}
    for &b in b"~# " {
        note_tx(b);
    }
    got.clear();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    let text = core::str::from_utf8(&got).unwrap_or("");
    assert!(text.contains("setup-disk"), "{text}");
    clear_perc_spa_choice_for_test();
    reset();
}

#[test]
fn library_cd_does_not_type_root_or_setup_disk() {
    use crate::mgmt::iso_library::{
        arm_cd_boot, begin_library, clear_library_for_test, answerer_quiet,
    };
    use crate::mgmt::megaraid::{IRON_LD1_BYTES, PERC_IMAGE_BYTES};
    let _iso = crate::mgmt::iso_library::iso_test_lock();
    clear_library_for_test();
    let ten = 10_240u64 * 1024 * 1024;
    let iso = 2u64 * 1024 * 1024 * 1024;
    begin_library(IRON_LD1_BYTES, PERC_IMAGE_BYTES + ten, iso).unwrap();
    assert!(arm_cd_boot());
    assert!(answerer_quiet());
    reset();
    for &b in b"localhost login:" {
        note_tx(b);
    }
    assert!(take_rx().is_none());
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    assert!(take_rx().is_none());
    assert!(take_setup_withheld_line().is_none());
    clear_library_for_test();
    reset();
}

/// Host has no durable LUN, so the live shell still queues SETUP and the
/// withheld note is not armed.
#[test]
fn shell_prompt_still_queues_setup_without_a_lun() {
    reset();
    crate::mgmt::durable_lun::durable_lun_clear();
    for &b in b"localhost:~# " {
        note_tx(b);
    }
    let mut got = Vec::new();
    while let Some(b) = take_rx() {
        got.push(b);
    }
    assert_eq!(got, SETUP);
    assert!(!take_setup_withheld_log());
    reset();
}
