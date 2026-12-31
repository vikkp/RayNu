#[allow(unused_imports)]
use super::*;

#[cfg(target_os = "uefi")]
pub(super) unsafe fn try_spa_product_iso_start_firmware() {
    if RAYNU_F_RAN.load(Ordering::Acquire) {
        serial::write_line(
            "boot: E4 SPA RayNu-F already ran (Phase B; not SHELL; not ISO-INSTALL-OK)",
        );
        return;
    }
    let vmcs = *SAVED_VMCS.p();
    let ram_hpa = RAM_HPA.load(Ordering::Acquire);
    if vmcs == 0 || ram_hpa == 0 {
        serial::write_line(
            "boot: E4 SPA RayNu-F skipped: no VMCS/slab (Phase B; not SHELL; not ISO-INSTALL-OK)",
        );
        return;
    }
    RAYNU_F_RAN.store(true, Ordering::Release);
    raynu_f_launch_on_stopped_vmcs();
}

/// F2b: reuse the halted private VMCS + identity slab to enter the RayNu-F
/// test app in long mode. No new allocations: identity PTs, tables, app,
/// stack, and a GDT (null + 64-bit code + data + 16-byte TSS) are written
/// into the slab we already own. Never returns; failures print a reason
/// and leave to E4.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_launch_on_stopped_vmcs() -> ! {
    if !crate::arch::host_smp::assert_core0("raynu_f_launch_on_stopped_vmcs") {
        loop {
            core::hint::spin_loop();
        }
    }
    smp_collapse();
    apply_vcpus_for_start();
    apply_profile_for_start();
    use crate::raynu_f::{
        build_firmware_image, build_test_app, load_pe32plus, plan_f2, IMAGE_BYTES,
        TESTAPP_FILE_BYTES,
    };
    let vmcs = *SAVED_VMCS.p();
    let ram_hpa = RAM_HPA.load(Ordering::Acquire);
    if vmcs == 0 || ram_hpa == 0 {
        serial::write_line("boot: RayNu-F launch skipped: no VMCS/slab (F2b)");
        leave_to_e4();
    }
    crate::mgmt::guest_stop::clear();
    crate::devices::lapic_virt::reset();
    // Stop's `b23_drop_slot` clears the bound bit and the HPA rows. Start
    // reuses this VMCS, so the rows have to be recorded again.
    let spans_dropped = crate::vmx::vmcs::live_bound_phys(slot::current(), 0).is_none();
    // Iron `59ac070`: report the guard and the VMCS revision dword *before*
    // touching the VMCS so a host-stack overflow names itself on COM2.
    let guard_ok = guest_uefi_host_stack_guard_intact();
    // SAFETY: SAVED_VMCS is the HV-owned identity-mapped private VMCS page.
    // KANI-TARGET: RayNu-F F7 VMCS revision peek (outside Proven Core).
    let rev_seen = core::ptr::read_volatile(vmcs as *const u32);
    let rev_want = (cpu::rdmsr(IA32_VMX_BASIC) & 0x7FFF_FFFF) as u32;
    if !guard_ok {
        serial::write_line(
            "boot: guest-UEFI WARN host stack guard breached (guest-UEFI host stack guard; F7)",
        );
    }
    if ops::vmclear(vmcs).is_err() {
        raynu_f_launch_vmcs_fail("VMCLEAR", rev_seen, rev_want, guard_ok);
        leave_to_e4();
    }
    crate::vmx::vmcs::live_on_vmclear(slot::current(), 0);
    if ops::vmptrld(vmcs).is_err() {
        raynu_f_launch_vmcs_fail("VMPTRLD", rev_seen, rev_want, guard_ok);
        leave_to_e4();
    }
    let Ok(plan) = plan_f2(GUEST_UEFI_LOW_RAM_BYTES) else {
        serial::write_line("boot: RayNu-F launch failed: plan (F2b)");
        leave_to_e4();
    };
    // SAFETY: exclusive guest-firmware slab; the OVMF guest is halted and
    // its VMCS was just cleared. Every write below stays inside the slab.
    // KANI-TARGET: RayNu-F F2 slab image (outside Proven Core).
    let slab = core::slice::from_raw_parts_mut(ram_hpa as *mut u8, GUEST_UEFI_LOW_RAM_BYTES as usize);
    if crate::vmx::guest_pt::build_identity_4g(ram_hpa, GUEST_UEFI_LOW_RAM_BYTES, plan.cr3).is_err() {
        serial::write_line("boot: RayNu-F launch failed: identity PT (F2b)");
        leave_to_e4();
    }
    let tb = plan.tables_base as usize;
    let layout = match build_firmware_image(plan.tables_base, &mut slab[tb..tb + IMAGE_BYTES]) {
        Ok(l) => l,
        Err(_) => {
            serial::write_line("boot: RayNu-F launch failed: tables (F2b)");
            leave_to_e4();
        }
    };
    {
        // SAFETY: BSP-only firmware state; guest not yet launched (see decl).
        // KANI-TARGET: RayNu-F table GPAs into state (outside Proven Core).
        let st = unsafe { &mut *RAYNU_F_STATE.p() };
        st.system_table = layout.system_table;
        st.config_table = layout.config_table;
        crate::mgmt::fb_console::clear_fb(slot::current());
        let _ = st.protocols.install_gop(layout.gop, layout.con_out);
        let _ = st.protocols.install(
            crate::raynu_f::tables::HANDLE_CONOUT,
            crate::raynu_f::protocol::GUID_DEVICE_PATH,
            layout.gop_device_path,
        );
        let _ = st.protocols.install(
            crate::raynu_f::rng::HANDLE_RNG,
            crate::raynu_f::rng::GUID_RNG,
            layout.base + crate::raynu_f::tables::IMAGE_RNG_OFF as u64,
        );
    }
    // Map above-4 GiB RAM before SMBIOS so Type 17 sees the real size.
    // SAFETY: slot RAM is exclusive; guest not yet launched.
    unsafe { ensure_above4g_slab() };
    let above = crate::vmx::guest_uefi::ABOVE4G_BYTES.load(Ordering::Acquire);
    if above != 0 {
        let gibs = above.div_ceil(1 << 30);
        let mut pds = [0u64; 128];
        if gibs == 0 || gibs > pds.len() as u64 {
            serial::write_line("boot: B13-B WARN identity PD count above 4 GiB");
        } else {
        let st = unsafe { &mut *RAYNU_F_STATE.p() };
        let (status, pd) = st.pool.allocate_pages(
            crate::raynu_f::memory::ALLOCATE_ANY_PAGES,
            crate::raynu_f::memory::EFI_BOOT_SERVICES_DATA,
            gibs,
            0,
        );
        if status != crate::raynu_f::services::EFI_SUCCESS {
            serial::write_line("boot: B13-B WARN no identity PD pages above 4 GiB");
        } else {
            for i in 0..gibs as usize {
                pds[i] = pd + (i as u64) * 4096;
            }
            // SAFETY: identity tables and the new PD pages sit in the guest slab.
            if !crate::vmx::guest_pt::extend_identity_above4g(
                ram_hpa,
                GUEST_UEFI_LOW_RAM_BYTES,
                plan.cr3,
                above,
                &pds[..gibs as usize],
            ) {
                serial::write_line("boot: B13-B WARN identity map above 4 GiB failed");
            }
        }
        }
    }
    // M8.9.5 / ADR-021 D7: the saved address rides to the guest as a systemd
    // credential in SMBIOS Type 11, found through `EFI_SMBIOS3_TABLE_GUID`
    // in the configuration table. Architected input; the disk is not written.
    // SMBIOS 3.0 is published even when this Start has no saved NIC.
    raynu_f_publish_guest_address(&layout, &mut slab[tb..tb + IMAGE_BYTES]);
    raynu_f_publish_acpi(&layout, &mut slab[tb..tb + IMAGE_BYTES]);
    // F4: publish BlockIo for the retained CD and the virtio-blk install
    // target, with real media geometry, then bind the backing stores.
    raynu_f_publish_block_devices(&layout, &mut slab[tb..tb + IMAGE_BYTES]);
    let mut file = [0u8; TESTAPP_FILE_BYTES];
    if build_test_app(&mut file).is_err() {
        serial::write_line("boot: RayNu-F launch failed: test app (F2b)");
        leave_to_e4();
    }
    let ab = plan.app_load_base as usize;
    let loaded = match load_pe32plus(&file, plan.app_load_base, &mut slab[ab..ab + plan.app_size as usize]) {
        Ok(l) => l,
        Err(_) => {
            serial::write_line("boot: RayNu-F launch failed: PE load (F2b)");
            leave_to_e4();
        }
    };
    // F6-prep: hand the loader real RAM. The product-ISO path already EPT
    // pre-mapped report-RAM contiguously from 32 MiB; RayNu-F's allocator
    // owns exactly that much (capped) and its memory map advertises nothing
    // it cannot allocate. Nested 7ee3a3b: GRUB's 32 MiB heap drained the
    // 20 MiB slab pool and hit AllocateAddress NOT_FOUND on unmanaged gaps.
    raynu_f_configure_high_ram();
    let owner = crate::raynu_f::nvram::active_disk_owner_key();
    // ADR-027: drop GuestLock around PERC pool carve and NVRAM header scan.
    let nv_slot = slot::current();
    let mut nv_img = [0u8; crate::raynu_f::nvram::NVRAM_IMAGE_BYTES];
    let (pool_slot, nv_ok) = without_guest_lock(|| {
        let _ = crate::mgmt::disk_store::ensure_nvram_pool();
        crate::raynu_f::nvram::fetch_owner_image(owner, &mut nv_img)
    });
    crate::raynu_f::nvram::install_owner_image(nv_slot, owner, pool_slot, nv_ok, &nv_img);
    serial::write_str("boot: RayNu-F below-1M conventional base=0x");
    write_hex(crate::raynu_f::memory::BELOW1M_BASE);
    serial::write_str(" pages=");
    write_dec(crate::raynu_f::memory::BELOW1M_PAGES as u64);
    serial::write_line(" (Linux trampoline; not ISO-INSTALL-OK)");
    // F7 / keep=1 SPA: prefer the install disk's GPT ESP when present.
    // First boot the disk is zeros, so El Torito still wins.
    // `raynu_f_boot_source` is the pure decision; the stager still runs on a
    // written non-GPT disk so it can print one honest F7 line.
    // Iron guest8g SPA Start (`b661808c`): peek `keep=1` `installed=1`, then
    // GPT array CRC + cold BOT after coexist idle → `image=ISO-BOOTX64` and
    // `vda` I/O error. Prime USB, skip array CRC, and honor sticky keep.
    RAYNU_F_STAGED_FROM_DISK.store(false, Ordering::Release);
    crate::mgmt::durable_lun::durable_lun_diskprime();
    let sticky = crate::mgmt::disk_persist::persist_lun_sticky_keep();
    // Iron `08202468`: peek `gpt=1 fit=1` then FAT `usb_err=8`. The pin
    // still holds LBA0–LBA33. Staging the ISO made `vda` I/O errors and
    // an RCU stall, and the auto-answer can wipe the closed install.
    let pin = crate::mgmt::disk_persist::persist_lun_gpt_pin_valid();
    // Phase 0 fail-safe (iron `15e3d665`): the peek read `EFI PART` at LBA1
    // but FAT/ext4 and the 34-sector pin store timed out on USB, so pin
    // and sticky were both false and RayNu-F staged the installer ISO over
    // the closed install. One good `EFI PART` on a serving LUN is enough
    // to forbid the ISO for this boot, whatever the other probes said.
    let iso_forbidden = crate::mgmt::disk_persist::persist_lun_iso_forbidden(
        crate::mgmt::durable_lun::durable_lun_serving(),
        crate::mgmt::disk_persist::persist_lun_efi_part_seen(),
    );
    let disk_has = crate::raynu_f::disk_has_gpt_esp(&DiskFatVol { base: 0 })
        || sticky
        || pin
        || iso_forbidden;
    if RAYNU_F_RESET_N.load(Ordering::Acquire) > 0
        && disk_has
        && crate::mgmt::perc_boot_choice::tail_install_chosen()
    {
        let _ = crate::mgmt::perc_boot_choice::promote_tail_install_to_boot();
    }
    // SPA clean reinstall forces the ISO even when this disk already has
    // an ESP. Steady state keeps disk-before-ISO.
    let force_iso = crate::mgmt::perc_boot_choice::installer_iso_forced();
    if crate::mgmt::perc_boot_choice::tail_install_chosen() {
        serial::write_line(
            "boot: perc SPA tail — stage ISO; vda is the free tail; the 8 GiB window stays (not ISO-INSTALL-OK)",
        );
    } else if crate::mgmt::perc_boot_choice::armed_tail().is_some() {
        serial::write_line(
            "boot: perc SPA tail boot — vda is the free tail; setup-disk withheld; the 8 GiB window stays (not ISO-INSTALL-OK)",
        );
    } else if crate::mgmt::perc_boot_choice::clean_reinstall_chosen() {
        serial::write_line(
            "boot: perc SPA reinstall — stage ISO, not the installed ESP (8 GiB window; not ISO-INSTALL-OK)",
        );
    }
    let try_disk = crate::mgmt::perc_boot_choice::prefer_installed_disk(
        crate::raynu_f::raynu_f_boot_source(disk_has) == crate::raynu_f::BootSource::Disk
            || crate::devices::guest_virtio_blk::disk_bytes_written() != 0
            || sticky
            || pin
            || iso_forbidden,
        force_iso,
    );
    let disk_entry = if try_disk {
        let mut e = None;
        for _ in 0..3 {
            crate::mgmt::durable_lun::durable_lun_diskprime();
            e = raynu_f_stage_disk_bootloader(&layout, ram_hpa);
            if e.is_some() {
                break;
            }
        }
        e
    } else {
        None
    };
    // keep=1 BOOTX64 miss; skip ISO (do not wipe persist). Iron b5e290be
    // found DISK BOOTX64 then FAT read failed → image=ISO-BOOTX64; auto-answer
    // setup-disk can wipe the 8 GiB slice.
    let iso_entry = if crate::mgmt::perc_boot_choice::stage_installer_iso(
        disk_entry.is_none(),
        sticky,
        pin,
        iso_forbidden,
        force_iso,
    ) {
        raynu_f_stage_iso_bootloader(&layout, ram_hpa)
    } else {
        if disk_entry.is_none() && sticky {
            serial::write_line(
                "boot: WARN keep=1 BOOTX64 miss; skip ISO (do not wipe persist)",
            );
        } else if disk_entry.is_none() && pin {
            serial::write_line(
                "boot: WARN GPT pin holds; skip ISO (do not wipe persist)",
            );
        } else if disk_entry.is_none() && iso_forbidden {
            serial::write_line(
                "boot: WARN LUN saw EFI PART; skip ISO (do not wipe persist)",
            );
        }
        if disk_entry.is_none() {
            serial::write_line(
                "boot: HINT — installed LUN unreadable this boot; RayNu-F holds with the SPA alive; Force Off to retry; do not setup-disk",
            );
        }
        None
    };
    if force_iso && iso_entry.is_none() {
        serial::write_line(
            "boot: WARN perc SPA installer ISO miss; not booting the installed window (not ISO-INSTALL-OK)",
        );
    }
    let (entry, image_handle) = match crate::mgmt::perc_boot_choice::pick_staged_entry(
        disk_entry.is_some(),
        iso_entry.is_some(),
        force_iso,
    ) {
        crate::mgmt::perc_boot_choice::StagedPick::Disk => match disk_entry {
            Some(e) => (e, crate::raynu_f::protocol::HANDLE_IMAGE),
            None => (loaded.entry, plan.rcx),
        },
        crate::mgmt::perc_boot_choice::StagedPick::Iso => match iso_entry {
            Some(e) => (e, crate::raynu_f::protocol::HANDLE_IMAGE),
            None => (loaded.entry, plan.rcx),
        },
        crate::mgmt::perc_boot_choice::StagedPick::Fallback => (loaded.entry, plan.rcx),
    };
    // Stack (zeroed; RSP slot holds a 0 return address) and GDT just above it.
    let sb = plan.stack_base as usize;
    let st = plan.stack_top as usize;
    for b in slab[sb..st + 4096].iter_mut() {
        *b = 0;
    }
    // GDT: null, 64-bit code (G L P S code RA), flat data (G B P S data WA),
    // 16-byte busy TSS at 0x18 (F7: leftover Linux TR is invalid vs a 3-entry GDT).
    slab[st + 8..st + 16].copy_from_slice(&0x00AF_9B00_0000_FFFFu64.to_le_bytes());
    slab[st + 16..st + 24].copy_from_slice(&0x00CF_9300_0000_FFFFu64.to_le_bytes());
    let tss_base = plan.stack_top + RAYNU_F_TSS_OFF;
    let tss_desc = raynu_f_tss64_desc(tss_base, RAYNU_F_TSS_LIMIT);
    slab[st + 24..st + 40].copy_from_slice(&tss_desc);

    // Long-mode guest state overlay on the already-programmed VMCS.
    if !raynu_f_reset_vmcs_guest_state(&plan, entry) {
        serial::write_line("boot: RayNu-F launch failed: VMWRITE overlay (F2b)");
        let _ = ops::vmclear(vmcs);
        crate::vmx::vmcs::live_on_vmclear(slot::current(), 0);
        leave_to_e4();
    }
    let expect_rsp = crate::arch::host_smp::stack_top_of(0);
    if expect_rsp != 0 && ops::vmwrite(HOST_RSP, expect_rsp).is_err() {
        serial::write_line("boot: RayNu-F launch failed: HOST_RSP bind");
        leave_to_e4();
    }
    let host_rip = ops::vmread(HOST_RIP).unwrap_or(0);
    let host_rsp = ops::vmread(HOST_RSP).unwrap_or(0);
    if !b23_bind_vmcs(vmcs, host_rip, host_rsp) {
        serial::write_line("boot: B23 vmcs rebind failed (Stop then Start)");
        leave_to_e4();
    }
    if spans_dropped && !b23_reregister_retained() {
        serial::write_line("boot: B23 hpa span re-register overlap (Stop then Start)");
        leave_to_e4();
    }
    // MS x64 ABI entry: RCX = ImageHandle, RDX = *SystemTable.
    *fgpr(0) = 0;
    *fgpr(1) = 0;
    *fgpr(2) = image_handle;
    *fgpr(3) = plan.rdx;
    *fgpr(4) = 0;
    *fgpr(5) = 0;
    *fgpr(6) = 0;
    *fgpr(7) = 0;
    *fgpr(8) = 0;
    *fgpr(9) = 0;
    *fgpr(10) = 0;
    *fgpr(11) = 0;
    *fgpr(12) = 0;
    *fgpr(13) = 0;
    *fgpr(14) = 0;
    RAYNU_F_EXITS.store(0, Ordering::Release);
    crate::devices::guest_platform::raynu_f_pit2_reset();
    RAYNU_F_LAUNCH_TSC.store(cpu::rdtsc().max(1), Ordering::Release);
    RAYNU_F_ENTRY.store(entry, Ordering::Release);
    RAYNU_F_LINUX_HANDOFF.store(false, Ordering::Release);
    LINUX_EFER_NX_HOLD.store(false, Ordering::Release);
    b13d6_reset_breadcrumbs();
    RAYNU_F_MODE.store(true, Ordering::Release);
    // Before shim/GRUB/the kernel. Guest CR4.OSXSAVE and XCR0 must already
    // match the CPUID bit or XGETBV #UDs.
    publish_linux_xsave();
    serial::write_str("boot: RayNu-F VMLAUNCH entry=0x");
    write_hex(entry);
    serial::write_str(" system_table=0x");
    write_hex(plan.rdx);
    serial::write_str(" relocs=");
    write_dec(u64::from(loaded.relocs_applied));
    serial::write_str(if disk_entry.is_some() {
        " image=DISK-BOOTX64"
    } else if iso_entry.is_some() {
        " image=ISO-BOOTX64"
    } else {
        " image=test-app"
    });
    serial::write_str(" wall_cap_s=");
    write_dec(RAYNU_F_WALL_CAP_S);
    serial::write_line(" (F2b/F5; not ISO-INSTALL-OK)");
    // The slot is on from here: the scheduler may give it the CPU and a
    // leave is a guest that ran (ADR-022).
    arm_pin_for_start();
    crate::mgmt::guest_quota::arm_for_launch(slot::current(), GUEST_RAM_BYTES.load(Ordering::Acquire));
    guest_sched::mark_running();
    // This VMLAUNCH is the BSP's first entry. Home it on core 0 so a later
    // switch on core 0 does not treat the VMCS as cleared.
    crate::arch::host_smp::set_home(slot::unit(slot::current(), slot::current_vcpu()), 0);
    AP_NEEDS_LAUNCH.store(false, Ordering::Release);
    if !b23_note_enter() {
        leave_to_e4();
    }
    b13d19_apply_vmcs(crate::devices::guest_hyperv::enabled());
    let lock = crate::arch::host_smp::monitor_leave();
    raynu_f_vmlaunch(exit_frame_ptr(), lock);
}

/// F6-prep: give RayNu-F's allocator the report-RAM that is already
/// EPT-mapped (WB, 2 MiB leaves) contiguously above the slab. Only
/// pre-mapped slots count — the RayNu-F exit path stops on an EPT violation,
/// so a lazily-mapped page must never appear in the guest's memory map.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_configure_high_ram() {
    let n = report_ram_slots_alloc();
    let bytes = guest_uefi_report_ram_premapped_contiguous_bytes(
        |i| REPORT_RAM_GPA[i].load(Ordering::Acquire),
        n,
    );
    // SAFETY: BSP-only firmware state; guest not yet launched (see decl).
    // KANI-TARGET: RayNu-F high-RAM region configure (outside Proven Core).
    let st = unsafe { &mut *RAYNU_F_STATE.p() };
    if bytes == 0 {
        serial::write_line(
            "boot: RayNu-F WARN no pre-mapped report-RAM; loader gets the slab pool only (F6-prep)",
        );
        return;
    }
    let base = crate::devices::guest_platform::PLATFORM_RAM_BYTES;
    let pages = st.pool.set_high_region(base, (bytes / 4096) as usize);
    serial::write_str("boot: RayNu-F high RAM base=0x");
    write_hex(base);
    serial::write_str(" bytes=");
    write_dec((pages as u64) * 4096);
    serial::write_str(" tail=");
    write_dec(st.pool.tail_pages().saturating_mul(4096));
    serial::write_str(" premapped=");
    write_dec(bytes);
    serial::write_line(" (F6-prep; not ISO-INSTALL-OK)");
}

/// F6b: the guest called `ExitBootServices` on RayNu-F — the firmware phase
/// is over and a kernel owns the machine. Hand the VMCS to the Stage-46
/// Linux exit path (MSR/CR/xAPIC/virtio/PIT emulation that already booted
/// Alpine on iron under the OVMF leg) and retire the RayNu-F fast path.
///
/// Nested `449f638`: `EBS-OK` then `unexpected exit reason=0x20` (WRMSR) at
/// `rip=0x300013f` — the kernel's relocated entry code.
///
/// Exception intercepts drop to the Linux bitmap first: the firmware-phase
/// `#PF` handler repairs OVMF's identity tables at `0x400000` (our own CR3
/// region), which must never run against a kernel we launched.
/// Zero the HPET main counter in the kept sink. A reboot keeps `SINK_HPA`,
/// and the live counter will not step backward (ADR-025).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn zero_hpet_main_for_boot() {
    let sink = SINK_HPA.load(Ordering::Acquire);
    if sink == 0 {
        return;
    }
    // SAFETY: 2 MiB exclusive sink allocated at launch. The guest is stopped
    // at handoff or at F7 relaunch. The main counter is 8 bytes.
    // KANI-TARGET: B9 HPET main zero on reboot (outside Proven Core).
    let bytes = unsafe { core::slice::from_raw_parts_mut(sink as *mut u8, 2 * 1024 * 1024) };
    let _ = crate::devices::guest_platform::hpet_reset_main_sink(bytes);
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_linux_handoff() {
    crate::devices::guest_irq::note_linux_dev_irq();
    let _ = ops::vmwrite(
        EXCEPTION_BITMAP,
        u64::from(guest_uefi_raynu_f_handoff_exception_bitmap()),
    );
    // Re-publish before the kernel's own XSETBV. The line has to land
    // before earlycon share, which drops blocking HV writes.
    publish_linux_xsave();
    // Kernel printk (earlycon on the guest UART) and hypervisor lines now
    // share COM; identity-RIP earlycon would otherwise be cut (iron b983ef8).
    serial::set_linux_earlycon_share(true);
    RAYNU_F_LINUX_HANDOFF.store(true, Ordering::Release);
    if crate::devices::guest_hyperv::enabled() {
        crate::devices::guest_hyperv::note_post_ebs();
    }
    LINUX_EFER_NX_HOLD.store(true, Ordering::Release);
    RAYNU_F_MODE.store(false, Ordering::Release);
    // ADR-025: one TSC base from this handoff. Pre-Linux keeps the step.
    // The sink is kept across reboot; zero the main counter before the new base.
    zero_hpet_main_for_boot();
    crate::devices::guest_platform::arm_linux_clock(cpu::rdtsc());
    note_firmware_phase(slot::current(), false);
    serial::write_str("boot: RayNu-F EBS hand-off to Stage-46 Linux exit path exits=");
    write_dec(u64::from(RAYNU_F_EXITS.load(Ordering::Acquire)));
    serial::write_str(" svc=");
    write_dec(u64::from(RAYNU_F_CALLS.load(Ordering::Acquire)));
    serial::write_line(" (F6b; not ISO-INSTALL-OK)");
}

/// F7: classify a Linux reset request, print the serial line, cap at one
/// relaunch, then jump to [`raynu_f_reset_relaunch`].
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_on_guest_reset(src: crate::devices::guest_platform::ResetSrc) -> ! {
    crate::audit_log!(crate::audit::AuditEvent::GuestRestarted {
        guest_id: slot::current() as u64,
        reason: guest_sched::RESTART_REBOOT,
    });
    crate::mgmt::fb_console::clear_fb(slot::current());
    RAYNU_F_RESET_PENDING.store(true, Ordering::Release);
    let n = RAYNU_F_RESET_N.fetch_add(1, Ordering::AcqRel) + 1;
    // Linux earlycon share is still on here: blocking HV writes are dropped
    // (nested `fe4785a` lost this line and the relaunch banner), so use the
    // nowait path like ISO-INSTALL-OK does.
    serial::write_str_nowait("boot: RayNu-F guest reset requested src=");
    serial::write_str_nowait(src.as_str());
    serial::write_str_nowait(" n=");
    write_dec_nowait(u64::from(n));
    serial::write_line_nowait(" (F7; not ISO-INSTALL-OK)");
    if n > reset_limit(crate::devices::guest_hyperv::enabled()) {
        raynu_f_stop("reset-cap");
    }
    raynu_f_reset_relaunch(src);
}

/// F7: VMCS guest-state overlay for RayNu-F long-mode entry.
///
/// First launch ran on a VMCS left by halted OVMF (TR selector 0 was
/// tolerated). After 64-bit Linux the leftover TR/GDT/EFER/exception
/// bitmap/CR masks are illegal vs the firmware GDT we install. This
/// writes every field launch assumes. Called from the one launch path
/// (first boot and F7 relaunch).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_reset_vmcs_guest_state(plan: &crate::raynu_f::LaunchPlan, entry: u64) -> bool {
    let cr0_fixed0 = cpu::rdmsr(IA32_VMX_CR0_FIXED0);
    let cr0_fixed1 = cpu::rdmsr(IA32_VMX_CR0_FIXED1);
    let cr0 = (plan.cr0 | cr0_fixed0) & cr0_fixed1;
    let cr4 = guest_cr4_real() | plan.cr4;
    let entry_ctls = ops::vmread(VM_ENTRY_CONTROLS).unwrap_or(0);
    let tss_base = plan.stack_top + RAYNU_F_TSS_OFF;
    let ok = [
        ops::vmwrite(GUEST_CR0, cr0),
        ops::vmwrite(GUEST_CR3, plan.cr3),
        ops::vmwrite(GUEST_CR4, cr4),
        ops::vmwrite(GUEST_IA32_EFER, plan.efer),
        ops::vmwrite(VM_ENTRY_CONTROLS, guest_uefi_ia32e_entry_ctls(entry_ctls, true)),
        ops::vmwrite(GUEST_CS_SELECTOR, 0x08),
        ops::vmwrite(GUEST_SS_SELECTOR, 0x10),
        ops::vmwrite(GUEST_DS_SELECTOR, 0x10),
        ops::vmwrite(GUEST_ES_SELECTOR, 0x10),
        ops::vmwrite(GUEST_FS_SELECTOR, 0x10),
        ops::vmwrite(GUEST_GS_SELECTOR, 0x10),
        ops::vmwrite(GUEST_CS_BASE, 0),
        ops::vmwrite(GUEST_SS_BASE, 0),
        ops::vmwrite(GUEST_DS_BASE, 0),
        ops::vmwrite(GUEST_ES_BASE, 0),
        ops::vmwrite(GUEST_FS_BASE, 0),
        ops::vmwrite(GUEST_GS_BASE, 0),
        ops::vmwrite(GUEST_CS_LIMIT, 0xFFFF_FFFF),
        ops::vmwrite(GUEST_SS_LIMIT, 0xFFFF_FFFF),
        ops::vmwrite(GUEST_DS_LIMIT, 0xFFFF_FFFF),
        ops::vmwrite(GUEST_ES_LIMIT, 0xFFFF_FFFF),
        ops::vmwrite(GUEST_FS_LIMIT, 0xFFFF_FFFF),
        ops::vmwrite(GUEST_GS_LIMIT, 0xFFFF_FFFF),
        ops::vmwrite(GUEST_CS_ACCESS_RIGHTS, plan.cs_ar),
        ops::vmwrite(GUEST_SS_ACCESS_RIGHTS, plan.ds_ar),
        ops::vmwrite(GUEST_DS_ACCESS_RIGHTS, plan.ds_ar),
        ops::vmwrite(GUEST_ES_ACCESS_RIGHTS, plan.ds_ar),
        ops::vmwrite(GUEST_FS_ACCESS_RIGHTS, plan.ds_ar),
        ops::vmwrite(GUEST_GS_ACCESS_RIGHTS, plan.ds_ar),
        ops::vmwrite(GUEST_LDTR_SELECTOR, 0),
        ops::vmwrite(GUEST_LDTR_BASE, 0),
        ops::vmwrite(GUEST_LDTR_LIMIT, 0),
        ops::vmwrite(GUEST_LDTR_ACCESS_RIGHTS, 1 << 16),
        ops::vmwrite(GUEST_TR_SELECTOR, RAYNU_F_TR_SELECTOR),
        ops::vmwrite(GUEST_TR_BASE, tss_base),
        ops::vmwrite(GUEST_TR_LIMIT, u64::from(RAYNU_F_TSS_LIMIT)),
        ops::vmwrite(GUEST_TR_ACCESS_RIGHTS, RAYNU_F_TR_AR),
        ops::vmwrite(GUEST_GDTR_BASE, plan.stack_top),
        ops::vmwrite(GUEST_GDTR_LIMIT, RAYNU_F_GDT_LIMIT),
        ops::vmwrite(GUEST_IDTR_BASE, 0),
        ops::vmwrite(GUEST_IDTR_LIMIT, 0),
        ops::vmwrite(GUEST_RIP, entry),
        ops::vmwrite(GUEST_RSP, plan.rsp),
        ops::vmwrite(GUEST_RFLAGS, plan.rflags),
        ops::vmwrite(GUEST_DR7, 0x400),
        ops::vmwrite(GUEST_IA32_PAT, IA32_PAT_RESET),
        ops::vmwrite(GUEST_IA32_SYSENTER_CS, 0),
        ops::vmwrite(GUEST_IA32_SYSENTER_ESP, 0),
        ops::vmwrite(GUEST_IA32_SYSENTER_EIP, 0),
        ops::vmwrite(GUEST_ACTIVITY_STATE, 0),
        ops::vmwrite(GUEST_INTERRUPTIBILITY_STATE, 0),
        ops::vmwrite(GUEST_PENDING_DBG_EXCEPTIONS, 0),
        ops::vmwrite(EXCEPTION_BITMAP, 0xFFFF_FFFF),
        ops::vmwrite(VM_ENTRY_INTERRUPTION_INFO, 0),
        ops::vmwrite(CR0_GUEST_HOST_MASK, 0),
        ops::vmwrite(CR4_GUEST_HOST_MASK, GUEST_UEFI_CR4_HOST_OWNED),
        ops::vmwrite(VMX_PREEMPTION_TIMER_VALUE, VMX_PREEMPTION_TIMER_TICKS),
        ops::vmwrite(VMCS_TSC_OFFSET, 0),
    ];
    ok.iter().all(|r| r.is_ok())
}

/// F7: re-apply captured host XCR0/CR4.OSXSAVE without marking restored.
/// `leave_to_e4` still needs [`restore_host_xsave_after_guest_uefi`].
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_reapply_host_xsave() {
    if !HOST_XSAVE_CAPTURED.load(Ordering::Acquire) {
        return;
    }
    let host_mask = {
        let r = cpu::cpuid(0xD, 0);
        ((r.edx as u64) << 32) | (r.eax as u64)
    };
    let want = e4_restore_xcr0_value(HOST_XCR0_SAVED.load(Ordering::Acquire), true, host_mask);
    let had_osxsave = HOST_OSXSAVE_SAVED.load(Ordering::Acquire) != 0;
    let cr4 = cpu::read_cr4();
    if cr4 & cpu::CR4_OSXSAVE == 0 {
        // SAFETY: OSXSAVE is not CR4-fixed0-forbidden; required for XSETBV.
        // KANI-TARGET: RayNu-F F7 reapply host OSXSAVE (outside Proven Core).
        cpu::write_cr4(cr4 | cpu::CR4_OSXSAVE);
    }
    // SAFETY: CR4.OSXSAVE is set; want is masked to CPUID.0D:0 with x87 set.
    // KANI-TARGET: RayNu-F F7 reapply host XCR0 (outside Proven Core).
    cpu::xsetbv(0, want);
    let after = e4_restore_cr4_osxsave(cpu::read_cr4(), had_osxsave);
    if after != cpu::read_cr4() {
        // SAFETY: OSXSAVE restored to the captured host value.
        // KANI-TARGET: RayNu-F F7 reapply host CR4.OSXSAVE (outside Proven Core).
        cpu::write_cr4(after);
    }
}

/// F7: guest reset → RayNu-F relaunch with the install disk preserved.
///
/// RESET / KEEP / N/A for `vmx/guest_uefi.rs` statics (~3609–3906) and
/// device globals:
///
/// | Symbol | Class | Why |
/// |---|---|---|
/// | `RAYNU_F_STATE` | RESET | `memcpy` from `RAYNU_F_STATE_TEMPLATE` (`.rdata`) — never a stack temporary (iron `59ac070`) |
/// | `RAYNU_F_MODE` | RESET | launch sets true |
/// | `RAYNU_F_LINUX_HANDOFF` | RESET | false until next EBS |
/// | `LINUX_EFER_NX_HOLD` | RESET | false until next EBS |
/// | `RAYNU_F_EXITS/CALLS/SVC_ERRS/ENTRY` | RESET | firmware counters |
/// | `RAYNU_F_*_LOGGED` (CONOUT/TIMER/MEM/EBS/BLOCKIO/FS/START_IMAGE/GRUB_OPEN/BLKRD/PIT2/SERIAL/GRUBCFG) | RESET | DISK-BOOT-OK must print again |
/// | `RAYNU_F_STAGED_FROM_DISK` | RESET | launch decides disk vs ISO |
/// | `RAYNU_F_START_CTX` / `PENDING_RX` / `CLOCK_WARNED` | RESET | StartImage/ConIn latches |
/// | `RAYNU_F_CPUID_LOGGED` | RESET | firmware CPUID log cap |
/// | exit-frame GPRs and XMMs | RESET | launch preloads RCX/RDX |
/// | `EXIT_COUNT` / `NON_TF_EXITS` / `DXE_AT_N` / `ATAPI_AT_N` | RESET | product-ISO resume cap headroom |
/// | Linux latches (`PF_LINUX_*`, `LINUX_*`, `UART_HPET_LOG`) | RESET | second boot logs |
/// | `FIRMWARE_*` WFE/ConIn/PIT | RESET | leftover OVMF forcing |
/// | `INJECT_N` / `HLT_*` / `SPIN_*` / `CR_ACCESSES` / `PCI_BDF_*` / `LAST_*` | RESET | diagnostics |
/// | `IO_UNHANDLED_N` / `HPET_TICKS` / `PREEMPT_*` / `IO_STRING_N` / `KBC_WR_N` | RESET | diagnostics |
/// | `MSR_SEEN*` / `WRMSR_SEEN*` / `CPUID_SEEN*` / `DBG_*` / `LAST_EFER` | RESET | diagnostics |
/// | `CONTINUE_GUEST` | RESET | not mid-resume |
/// | `RAYNU_F_RESET_PENDING` | RESET | consumed |
/// | `MTRR`/`MISC_ENABLE` shadows | RESET | `guest_uefi_mtrr_reset` |
/// | `guest_uart` / `guest_irq` / `guest_platform` | RESET | `guest_platform::reset` (does not drop ide_cdrom window or PCI BAR we need for virtio re-enum) |
/// | `lapic_virt` | RESET | `lapic_virt::reset` |
/// | virtio queues/PCI | RESET | `reset_keep_disk` then `present` |
/// | `guest_serial_answer` | RESET | then `begin_second_boot` (never SETUP on second boot) |
/// | `serial` earlycon/high-half share | RESET | false until next Linux |
/// | `SAVED_VMCS` | KEEP | same private VMCS; AP VMCS words stay allocated |
/// | `AP_STATE` / `AP_NEEDS_LAUNCH` / `AP_SAW_*` | RESET | `smp_collapse` before relaunch |
/// | `RAM_HPA` | KEEP | same 32 MiB slab (contents zeroed, then launch rebuilds) |
/// | `EPT_PML4` / `SINK_HPA` / `HOLE_ZERO_HPA` / `MMIO_SCRATCH_*` / `REPORT_RAM_*` | KEEP | EPT maps stay. HPET main counter is zeroed; do not zero 1 GiB extra |
/// | `FLASH_HPA`/`FLASH_LEN` | KEEP | retained OVMF copy unused on this path |
/// | `E4_ALLOC`/`E4_LIFE`/`E4_RSP`/`E4_RESUME` | KEEP | leave_to_e4 continuation |
/// | `HOST_XCR0_SAVED` / `HOST_OSXSAVE_SAVED` / `HOST_XSAVE_CAPTURED` | KEEP | do **not** set `HOST_XSAVE_RESTORED` |
/// | `RAYNU_F_RAN` | KEEP | relaunch calls launch directly |
/// | `RAYNU_F_RESET_N` | KEEP | cap across the session |
/// | `MARKER_PRINTED` / El Torito / DXE/BOTH/ATAPI one-shots | KEEP | do not re-print OVMF markers |
/// | `SEC_IDENTITY_REBUILT` / `CPU_FLUSH_*` / `LIVE_*_PT` | KEEP | EPT already painted |
/// | `ide_cdrom` product-ISO window | KEEP | do not call `ide_cdrom::reset` |
/// | `DISK_HPA`/`DISK_LEN`/`BYTES_WRITTEN` / `ISO_PTR`/`ISO_LEN`/`ISO_OK` | KEEP | `reset_keep_disk` |
/// | `guest_virtio_blk::reset` | N/A | **must not** call — it clears the disk |
/// | Proven Core / EPT builders | N/A | not touched |
///
/// Zeroes the low-RAM slab (`GUEST_UEFI_LOW_RAM_BYTES`) then
/// [`raynu_f_launch_on_stopped_vmcs`] (it `vmclear`s/`vmptrld`s first).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_reset_relaunch(_src: crate::devices::guest_platform::ResetSrc) -> ! {
    note_firmware_phase(slot::current(), true);
    if crate::arch::host_smp::this_core() != 0 {
        hand_back_to_core0(true);
    }
    crate::arch::host_smp::enter_lifecycle(slot::current());
    smp_collapse();
    let relaunch_slot = slot::current();
    b13d19_disarm_slot(relaunch_slot);
    guest_sched::recall_slot(relaunch_slot);
    crate::mgmt::guest_pause::reset_on_start(relaunch_slot);
    if let Some(block) = crate::arch::host_smp::slot_launch_block(relaunch_slot) {
        crate::arch::host_smp::report_launch_refused(relaunch_slot, block);
        slot::set_on(relaunch_slot, false);
        leave_to_e4();
    }
    // Push the queued `guest reset requested src=` line (and the guest's
    // own `reboot: Restarting`) to COM2 before leaving share mode — iron
    // `59ac070` lost it because no VM exit drained the ring in between.
    let _ = serial::flush_guest_tx();
    // Leave Linux share mode first or this banner is dropped (nested `fe4785a`).
    serial::set_linux_earlycon_share(false);
    serial::set_linux_high_half(false);
    serial::write_line("boot: RayNu-F relaunch after reset (F7; not ISO-INSTALL-OK)");
    RAYNU_F_RESET_PENDING.store(false, Ordering::Release);
    RAYNU_F_MODE.store(false, Ordering::Release);
    RAYNU_F_LINUX_HANDOFF.store(false, Ordering::Release);
    LINUX_EFER_NX_HOLD.store(false, Ordering::Release);
    RAYNU_F_EXITS.store(0, Ordering::Release);
    RAYNU_F_CALLS.store(0, Ordering::Release);
    RAYNU_F_SVC_ERRS.store(0, Ordering::Release);
    RAYNU_F_SMALL_ERRS.store(0, Ordering::Release);
    RAYNU_F_BLK_TRACE.store(0, Ordering::Release);
    RAYNU_F_FILE_TRACE.store(0, Ordering::Release);
    RAYNU_F_LOAD_IMAGE_LOGS.store(0, Ordering::Release);
    RAYNU_F_ENTRY.store(0, Ordering::Release);
    RAYNU_F_CONOUT_LOGGED.store(false, Ordering::Release);
    RAYNU_F_TIMER_LOGGED.store(false, Ordering::Release);
    RAYNU_F_MEM_LOGGED.store(false, Ordering::Release);
    RAYNU_F_POOL0_LOGGED.store(false, Ordering::Release);
    RAYNU_F_SETVAR_LOGGED.store(false, Ordering::Release);
    RAYNU_F_GRUB_OPEN_LOGGED.store(false, Ordering::Release);
    RAYNU_F_GRUB_PREFIX_LOGGED.store(false, Ordering::Release);
    RAYNU_F_BLKRD_LOGGED.store(false, Ordering::Release);
    RAYNU_F_INITRD_DP_LOGGED.store(false, Ordering::Release);
    RAYNU_F_INITRD_LF_LOGS.store(0, Ordering::Release);
    RAYNU_F_BLKFAIL_LOGGED.store(false, Ordering::Release);
    RAYNU_F_PIT2_LOGGED.store(false, Ordering::Release);
    RAYNU_F_SERIAL_LOGGED.store(false, Ordering::Release);
    RAYNU_F_GRUBCFG_LOGGED.store(false, Ordering::Release);
    RAYNU_F_GRUBCFG_SKIP_LOGGED.store(false, Ordering::Release);
    RAYNU_F_CD_LINUX_LOGGED.store(false, Ordering::Release);
    RAYNU_F_CD_LINUX_SKIP_LOGGED.store(false, Ordering::Release);
    crate::raynu_f::filesystem::reset_library_grub_cfg_view();
    crate::raynu_f::cd_serial::reset_cd_linux_view();
    RAYNU_F_EBS_LOGGED.store(false, Ordering::Release);
    RAYNU_F_BLOCKIO_LOGGED.store(false, Ordering::Release);
    RAYNU_F_FS_LOGGED.store(false, Ordering::Release);
    RAYNU_F_START_IMAGE_LOGGED.store(false, Ordering::Release);
    RAYNU_F_STAGED_FROM_DISK.store(false, Ordering::Release);
    RAYNU_F_CPUID_LOGGED.store(0, Ordering::Release);
    RAYNU_F_CLOCK_WARNED.store(false, Ordering::Release);
    RAYNU_F_PENDING_RX.store(0x100, Ordering::Release);
    RAYNU_F_START_CTX.rsp.store(0, Ordering::Release);
    RAYNU_F_START_CTX.rbx.store(0, Ordering::Release);
    RAYNU_F_START_CTX.rbp.store(0, Ordering::Release);
    RAYNU_F_START_CTX.rsi.store(0, Ordering::Release);
    RAYNU_F_START_CTX.rdi.store(0, Ordering::Release);
    RAYNU_F_START_CTX.r12.store(0, Ordering::Release);
    RAYNU_F_START_CTX.r13.store(0, Ordering::Release);
    RAYNU_F_START_CTX.r14.store(0, Ordering::Release);
    RAYNU_F_START_CTX.r15.store(0, Ordering::Release);
    EXIT_COUNT.store(0, Ordering::Release);
    NON_TF_EXITS.store(0, Ordering::Release);
    DXE_AT_N.store(0, Ordering::Release);
    ATAPI_AT_N.store(0, Ordering::Release);
    CONTINUE_GUEST.store(false, Ordering::Release);
    INJECT_N.store(0, Ordering::Release);
    HLT_SKIPS.store(0, Ordering::Release);
    HLT_STALL_LOGGED.store(false, Ordering::Release);
    SKIP_AFTER_INJECT_LOGGED.store(false, Ordering::Release);
    WAIT_FOR_IRQ_LOGGED.store(false, Ordering::Release);
    SKIP_AFTER_ONESHOT_LOGGED.store(false, Ordering::Release);
    FIRMWARE_PIT_ONESHOT.store(false, Ordering::Release);
    FIRMWARE_CONIN_CR.store(false, Ordering::Release);
    FIRMWARE_WFE_RETURN.store(false, Ordering::Release);
    FIRMWARE_WFE_STATE4.store(false, Ordering::Release);
    FIRMWARE_WFE_EVENT_PF.store(false, Ordering::Release);
    FIRMWARE_ZEROMEM_EPT.store(false, Ordering::Release);
    SPIN_JMP_SKIPS.store(0, Ordering::Release);
    LAST_PREEMPT_RIP.store(u64::MAX, Ordering::Release);
    PREEMPT_SAME_RIP.store(0, Ordering::Release);
    CR_ACCESSES.store(0, Ordering::Release);
    PCI_BDF_SEEN0.store(0, Ordering::Release);
    PCI_BDF_SEEN1.store(0, Ordering::Release);
    PCI_BDF_SEEN2.store(0, Ordering::Release);
    PCI_BDF_SEEN3.store(0, Ordering::Release);
    LAST_IO_PORT.store(0, Ordering::Release);
    LAST_CF8.store(0, Ordering::Release);
    LAST_CF8_EN.store(0, Ordering::Release);
    LAST_CF8_IDE.store(0, Ordering::Release);
    LAST_HLT_RET.store(0, Ordering::Release);
    LAST_HLT_CALL.store(0, Ordering::Release);
    HPET_TICKS.store(0, Ordering::Release);
    LAST_HPET_TSC.store(0, Ordering::Release);
    PREEMPT_RELOAD.store(0, Ordering::Release);
    PREEMPT_NOMINAL_DUE_TSC.store(0, Ordering::Release);
    NET_TRACE_STAGE.store(0, Ordering::Release);
    NET_TRACE_TX_TSC.store(0, Ordering::Release);
    REINJECT_INFO.store(0, Ordering::Release);
    NET_TRACE_TX_SEEN.store(
        crate::devices::guest_virtio_net::net_counts().0,
        Ordering::Release,
    );
    PREEMPT_UART_PACED.store(false, Ordering::Release);
    LAPIC_WAKE_PACE.store(false, Ordering::Release);
    PREEMPT_TICK_TAKEN.store(false, Ordering::Release);
    PREEMPT_SHARED_ARMED.store(false, Ordering::Release);
    UART_PACE_EXIT.store(false, Ordering::Release);
    UART_PACE_EXITS.store(0, Ordering::Release);
    UART_PACE_LOG.store(false, Ordering::Release);
    IO_UNHANDLED_N.store(0, Ordering::Release);
    for v in 0..slot::MAX_VCPUS {
        MMIO_INSN_LEN.at(slot::current(), v).store(0, Ordering::Release);
    }
    FWCFG_OVERLAY_PENDING.store(false, Ordering::Release);
    FWCFG_OVERLAY_GPA.store(0, Ordering::Release);
    FWCFG_OVERLAY_N.store(0, Ordering::Release);
    IO_STRING_N.store(0, Ordering::Release);
    KBC_WR_N.store(0, Ordering::Release);
    SYSCALL_WRMSR_LOG_N.store(0, Ordering::Release);
    XSETBV_N.store(0, Ordering::Release);
    UD_XSAVE_RETRY.store(0, Ordering::Release);
    UD2_SKIPS.store(0, Ordering::Release);
    ASSERT_DEADLOOP_DUMP.store(0, Ordering::Release);
    PF_FIXUPS.store(0, Ordering::Release);
    PF_LINUX_DELIVER.store(0, Ordering::Release);
    PF_LINUX_CR2.store(0, Ordering::Release);
    LINUX_EXC_INJECT.store(false, Ordering::Release);
    LINUX_CPUID.store(0, Ordering::Release);
    LINUX_HV_SCAN_BUMP.store(false, Ordering::Release);
    LINUX_DELAY_LOOP_SKIP.store(false, Ordering::Release);
    UART_HPET_LOG.store(false, Ordering::Release);
    LINUX_VIRTIO_DRIVER_OK_LOG.store(false, Ordering::Release);
    LINUX_PIT_DURING_APK_LOG.store(false, Ordering::Release);
    LINUX_PIT_HOLD_LOG.store(false, Ordering::Release);
    LINUX_PIT_PACED_LOG.store(false, Ordering::Release);
    LINUX_PIT_RESUME_TSC.store(0, Ordering::Release);
    LAST_VIRTIO_MMIO_TSC.store(0, Ordering::Release);
    LAST_VIRTIO_MMIO_HIT.store(0, Ordering::Release);
    VIRTIO_STALL_DUMPED.store(false, Ordering::Release);
    VIRTIO_STALL_PIT_HOLD_LOG.store(false, Ordering::Release);
    VIRTIO_STALL_PIT_HOLD_TSC.store(0, Ordering::Release);
    VIRTIO_STALL_DUMP_TSC.store(0, Ordering::Release);
    VIRTIO_STALL_PROBE_STEP.store(0, Ordering::Release);
    VIRTIO_STALL_FROZEN_N.store(0, Ordering::Release);
    VIRTIO_STALL_FROZEN_HITS.store(0, Ordering::Release);
    LINUX_PIC_LEFTOVER_GSI2_LOG.store(false, Ordering::Release);
    LINUX_VIRTIO_REASSERT_LOG.store(false, Ordering::Release);
    LINUX_VIRTIO_PIC_LOG.store(false, Ordering::Release);
    LINUX_PIC_IRQ0_LOG.store(false, Ordering::Release);
    LINUX_GSI2_LOG.store(false, Ordering::Release);
    LINUX_LEAF4.store(0, Ordering::Release);
    LINUX_SKIP2.store(0, Ordering::Release);
    LINUX_UNHANDLED_SKIP.store(0, Ordering::Release);
    LINUX_INVLPG_MISS.store(0, Ordering::Release);
    MSR_SEEN_N.store(0, Ordering::Release);
    WRMSR_SEEN_N.store(0, Ordering::Release);
    LAST_GUEST_MSR.store(0, Ordering::Release);
    LAST_EFER.store(0, Ordering::Release);
    CPUID_SEEN_N.store(0, Ordering::Release);
    DBG_LEN.store(0, Ordering::Release);
    DBG_LINES.store(0, Ordering::Release);
    *fgpr(0) = 0;
    *fgpr(1) = 0;
    *fgpr(2) = 0;
    *fgpr(3) = 0;
    *fgpr(4) = 0;
    *fgpr(5) = 0;
    *fgpr(6) = 0;
    *fgpr(7) = 0;
    *fgpr(8) = 0;
    *fgpr(9) = 0;
    *fgpr(10) = 0;
    *fgpr(11) = 0;
    *fgpr(12) = 0;
    *fgpr(13) = 0;
    *fgpr(14) = 0;
    xmm_image().fill(0);
    // SAFETY: BSP-only firmware state; guest is halted for relaunch. A
    // `.rdata` template copy — never `= FirmwareState::new()`, which built
    // an 81,024-byte stack temporary and overflowed the host stack into the
    // VMCS on iron `59ac070` (RayNu-F F7 template reset).
    // KANI-TARGET: RayNu-F F7 FirmwareState reset (outside Proven Core).
    core::ptr::copy_nonoverlapping(
        core::ptr::addr_of!(RAYNU_F_STATE_TEMPLATE),
        RAYNU_F_STATE.p(),
        1,
    );
    guest_uefi_mtrr_reset();
    zero_hpet_main_for_boot();
    crate::devices::guest_platform::reset();
    crate::devices::guest_hyperv::reset_runtime();
    crate::devices::guest_nvme::reset_runtime();
    crate::devices::guest_e1000e::reset_runtime();
    crate::devices::lapic_virt::reset();
    b13d6_reset_breadcrumbs();
    crate::devices::guest_virtio_blk::reset_keep_disk();
    let _ = slot::bump_slot_gen(slot::current());
    crate::devices::guest_virtio_net::reset_keep_config();
    crate::devices::guest_virtio_net::reset_msix_slot();
    crate::devices::guest_serial_answer::begin_second_boot();
    raynu_f_reapply_host_xsave();
    let ram_hpa = RAM_HPA.load(Ordering::Acquire);
    if ram_hpa != 0 {
        // SAFETY: exclusive guest-firmware slab; guest is halted.
        // KANI-TARGET: RayNu-F F7 slab zero (outside Proven Core).
        core::ptr::write_bytes(
            ram_hpa as *mut u8,
            0,
            GUEST_UEFI_LOW_RAM_BYTES as usize,
        );
    }
    raynu_f_launch_on_stopped_vmcs();
}

/// F4: retained product ISO bytes (CD backing store), if any.
#[cfg(target_os = "uefi")]
pub(super) fn raynu_f_cd_bytes() -> Option<&'static [u8]> {
    crate::mgmt::iso_install::product_iso_retained_bytes()
}

/// F4 backing-store reader. `media_id` selects CD vs install disk; `off` is a
/// byte offset the dispatcher already validated against media geometry.
#[cfg(target_os = "uefi")]
pub(super) fn raynu_f_read_backing(media_id: u32, off: u64, buf: &mut [u8]) -> bool {
    match media_id {
        crate::raynu_f::MEDIA_ID_CD => {
            if crate::mgmt::iso_library::present_as_cd() {
                return crate::mgmt::iso_library::read_bytes(off, buf);
            }
            let Some(iso) = raynu_f_cd_bytes() else {
                return false;
            };
            let Ok(start) = usize::try_from(off) else {
                return false;
            };
            let Some(end) = start.checked_add(buf.len()) else {
                return false;
            };
            if end > iso.len() {
                return false;
            }
            buf.copy_from_slice(&iso[start..end]);
            true
        }
        crate::raynu_f::MEDIA_ID_DISK => {
            crate::devices::guest_virtio_blk::raynu_f_disk_read(off, buf)
        }
        _ => false,
    }
}

/// F4 backing-store writer. The CD is read-only (the dispatcher already
/// rejects writes via `EFI_WRITE_PROTECTED`).
#[cfg(target_os = "uefi")]
pub(super) fn raynu_f_write_backing(media_id: u32, off: u64, buf: &[u8]) -> bool {
    match media_id {
        crate::raynu_f::MEDIA_ID_DISK => {
            crate::devices::guest_virtio_blk::raynu_f_disk_write(off, buf)
        }
        _ => false,
    }
}

/// `VolumeRead` over the retained ISO, offset to the El Torito boot image.
#[cfg(target_os = "uefi")]
pub(super) struct IsoFatVol<'a> {
    pub(super) iso: &'a [u8],
    pub(super) base: u64,
}

#[cfg(target_os = "uefi")]
impl crate::raynu_f::fat::VolumeRead for IsoFatVol<'_> {
    fn read_at(&self, off: u64, buf: &mut [u8]) -> bool {
        let Ok(start) = usize::try_from(self.base.saturating_add(off)) else {
            return false;
        };
        let Some(end) = start.checked_add(buf.len()) else {
            return false;
        };
        if end > self.iso.len() {
            return false;
        }
        buf.copy_from_slice(&self.iso[start..end]);
        true
    }
}

/// `VolumeRead` over the virtio-blk install disk. `base` is a byte offset
/// (0 for GPT, ESP start for FAT).
#[cfg(target_os = "uefi")]
pub(super) struct DiskFatVol {
    pub(super) base: u64,
}

#[cfg(target_os = "uefi")]
impl crate::raynu_f::fat::VolumeRead for DiskFatVol {
    fn read_at(&self, off: u64, buf: &mut [u8]) -> bool {
        crate::devices::guest_virtio_blk::raynu_f_disk_read(self.base.saturating_add(off), buf)
    }
}

/// `GuestMem` over the identity-mapped guest slab (F5 launch-time loading).
#[cfg(target_os = "uefi")]
pub(super) struct SlabMem {
    pub(super) hpa: u64,
    pub(super) len: u64,
}

#[cfg(target_os = "uefi")]
impl crate::raynu_f::GuestMem for SlabMem {
    fn read(&self, addr: u64, buf: &mut [u8]) -> usize {
        let Some(end) = addr.checked_add(buf.len() as u64) else {
            return 0;
        };
        if end > self.len {
            return 0;
        }
        // SAFETY: exclusive guest slab; range checked against its length.
        // KANI-TARGET: RayNu-F slab read (outside Proven Core).
        unsafe {
            core::ptr::copy_nonoverlapping(
                (self.hpa + addr) as *const u8,
                buf.as_mut_ptr(),
                buf.len(),
            );
        }
        buf.len()
    }
    fn write(&self, addr: u64, buf: &[u8]) -> usize {
        let Some(end) = addr.checked_add(buf.len() as u64) else {
            return 0;
        };
        if end > self.len {
            return 0;
        }
        // SAFETY: exclusive guest slab; range checked against its length.
        // KANI-TARGET: RayNu-F slab write (outside Proven Core).
        unsafe {
            core::ptr::copy_nonoverlapping(
                buf.as_ptr(),
                (self.hpa + addr) as *mut u8,
                buf.len(),
            );
        }
        buf.len()
    }
}

/// One pool page holding the Media/FilePath node for `path`.
/// The device handle keeps its own device path. Shim reads this node, not that
/// device path, when it builds `grubx64.efi` in the same directory.
#[cfg(target_os = "uefi")]
pub(super) fn raynu_f_alloc_file_path(
    st: &mut crate::raynu_f::FirmwareState,
    mem: &SlabMem,
    path: &[u8],
) -> Option<u64> {
    crate::raynu_f::diskboot::publish_loader_filepath(st, mem, path)
}
