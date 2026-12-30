#[allow(unused_imports)]
use super::*;

/// Windows VPID: nonzero and distinct for every `(slot, vcpu)` in `1..=16`.
pub fn win_vpid_for(slot: usize, vcpu: usize) -> u16 {
    (slot * slot::MAX_VCPUS + vcpu + 1) as u16
}

/// Enable TPR shadow and drop CR8 exiting when the capability MSRs allow it.
pub fn win_enable_tpr_shadow_primary(primary: u32, proc_msr: u64) -> Option<u32> {
    let allowed0 = proc_msr as u32;
    let allowed1 = (proc_msr >> 32) as u32;
    if allowed1 & crate::vmx::fields::CPU_BASED_USE_TPR_SHADOW == 0 {
        return None;
    }
    if allowed0 & crate::vmx::fields::CPU_BASED_CR8_LOAD_EXITING != 0
        || allowed0 & crate::vmx::fields::CPU_BASED_CR8_STORE_EXITING != 0
    {
        return None;
    }
    Some(
        (primary | crate::vmx::fields::CPU_BASED_USE_TPR_SHADOW)
            & !(crate::vmx::fields::CPU_BASED_CR8_LOAD_EXITING
                | crate::vmx::fields::CPU_BASED_CR8_STORE_EXITING),
    )
}

/// Enable the three APICv secondary controls when TPR shadow, ack-on-exit,
/// and external-interrupt exiting already succeeded and
/// `IA32_VMX_PROCBASED_CTLS2` allowed1 has every bit (Intel SDM Vol. 3C
/// §26.2.1.1).
pub fn win_enable_apicv_secondary(
    secondary: u32,
    proc2_msr: u64,
    tpr_on: bool,
    ack_on_exit: bool,
    ext_intr_exiting: bool,
) -> Option<u32> {
    if !tpr_on || !ack_on_exit || !ext_intr_exiting {
        return None;
    }
    let allowed1 = (proc2_msr >> 32) as u32;
    let need = crate::vmx::fields::SECONDARY_VIRTUALIZE_APIC_ACCESSES
        | crate::vmx::fields::SECONDARY_APIC_REGISTER_VIRTUALIZATION
        | crate::vmx::fields::SECONDARY_VIRTUAL_INTR_DELIVERY;
    if allowed1 & need != need {
        return None;
    }
    Some(secondary | need)
}

/// Enable VPID when secondary controls and INVVPID capabilities allow it.
pub fn win_enable_vpid_secondary(secondary: u32, proc2_msr: u64, vpid_cap: u64) -> Option<u32> {
    let allowed1 = (proc2_msr >> 32) as u32;
    if allowed1 & crate::vmx::fields::SECONDARY_ENABLE_VPID == 0 {
        return None;
    }
    if vpid_cap & (1 << 32) == 0 {
        return None;
    }
    if vpid_cap & ((1 << 41) | (1 << 42)) == 0 {
        return None;
    }
    Some(secondary | crate::vmx::fields::SECONDARY_ENABLE_VPID)
}

/// MSR-bitmap byte/bit for `0xC000_0100..0102`. `write` selects the write map.
pub fn win_fsgs_msr_bitmap_loc(msr: u32, write: bool) -> Option<(usize, u8)> {
    if !(0xC000_0100..=0xC000_0102).contains(&msr) {
        return None;
    }
    let base = if write { 3072 } else { 1024 };
    Some((base + ((msr - 0xC000_0000) / 8) as usize, (msr & 7) as u8))
}

/// INVVPID one Windows VPID. Shared with the Hyper-V remote shootdown.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn invvpid_context(vpid: u16) {
    crate::arch::host_smp::invvpid_context(vpid);
}

/// Arm or restore Windows-only TPR shadow, VPID, and FS/GS MSR passthrough
/// on the current VMCS. Linux guests keep the pre-B13-D19 controls.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn b13d19_apply_vmcs(windows: bool) {
    let s = slot::current();
    let v = slot::current_vcpu();
    if !windows {
        crate::devices::lapic_virt::set_tpr_shadow(s, v, false);
        crate::devices::lapic_virt::set_apicv(s, v, false);
        b13d19_restore_linux_controls();
        return;
    }
    let proc_msr = if true_ctl_msrs_supported() {
        cpu::rdmsr(IA32_VMX_TRUE_PROCBASED_CTLS)
    } else {
        cpu::rdmsr(IA32_VMX_PROCBASED_CTLS)
    };
    let proc2 = cpu::rdmsr(IA32_VMX_PROCBASED_CTLS2);
    let vpid_cap = cpu::rdmsr(IA32_VMX_EPT_VPID_CAP);
    let mut primary = ops::vmread(PRIMARY_PROC_BASED_VM_EXEC_CONTROL).unwrap_or(0) as u32;
    let mut secondary = ops::vmread(SECONDARY_VM_EXEC_CONTROL).unwrap_or(0) as u32;
    let mut tpr_on = false;
    let mut vpid_n = 0u16;
    if let Some(next) = win_enable_tpr_shadow_primary(primary, proc_msr) {
        let page = crate::devices::lapic_virt::vapic_page_phys(s, v);
        if page != 0 && page & 0xFFF == 0 {
            if ops::vmwrite(VIRTUAL_APIC_PAGE_ADDR, page).is_ok()
                && ops::vmwrite(TPR_THRESHOLD, 0).is_ok()
                && ops::vmwrite(PRIMARY_PROC_BASED_VM_EXEC_CONTROL, u64::from(next)).is_ok()
            {
                crate::devices::lapic_virt::set_tpr_shadow(s, v, true);
                primary = next;
                tpr_on = true;
            }
        }
    }
    if let Some(next) = win_enable_vpid_secondary(secondary, proc2, vpid_cap) {
        let id = win_vpid_for(s, v);
        if ops::vmwrite(VIRTUAL_PROCESSOR_ID, u64::from(id)).is_ok()
            && ops::vmwrite(SECONDARY_VM_EXEC_CONTROL, u64::from(next)).is_ok()
        {
            invvpid_context(id);
            secondary = next;
            vpid_n = id;
        }
    }
    let msr_pass = b13d19_set_fsgs_passthrough(true);
    let mut apicv_on = false;
    let exit_ctls = ops::vmread(VM_EXIT_CONTROLS).unwrap_or(0) as u32;
    let ack = exit_ctls & VM_EXIT_ACK_INTERRUPT_ON_EXIT != 0;
    let pin_ctls = ops::vmread(PIN_BASED_VM_EXEC_CONTROL).unwrap_or(0) as u32;
    let ext_intr_exiting = pin_ctls & PIN_BASED_EXTERNAL_INTERRUPT_EXITING != 0;
    if let Some(next) = win_enable_apicv_secondary(secondary, proc2, tpr_on, ack, ext_intr_exiting)
    {
        if let Some(access) = ept_set_xapic_apic_access_map_for(s, true) {
            let bits = crate::devices::guest_irq::ioapic_level_eoi_bitmap();
            crate::devices::lapic_virt::set_apicv(s, v, true);
            let gis = u64::from(crate::devices::lapic_virt::guest_intr_status_seed(s, v));
            if ops::vmwrite(APIC_ACCESS_ADDR, access).is_ok()
                && ops::vmwrite(EOI_EXIT_BITMAP0, bits[0]).is_ok()
                && ops::vmwrite(EOI_EXIT_BITMAP1, bits[1]).is_ok()
                && ops::vmwrite(EOI_EXIT_BITMAP2, bits[2]).is_ok()
                && ops::vmwrite(EOI_EXIT_BITMAP3, bits[3]).is_ok()
                && ops::vmwrite(GUEST_INTR_STATUS, gis).is_ok()
                && ops::vmwrite(SECONDARY_VM_EXEC_CONTROL, u64::from(next)).is_ok()
            {
                crate::devices::lapic_virt::vapic_sync_tmr(s, v, bits);
                secondary = next;
                apicv_on = true;
            } else {
                crate::devices::lapic_virt::set_apicv(s, v, false);
                let _ = ept_set_xapic_apic_access_map_for(s, false);
            }
        }
    }
    let apicv_bits = SECONDARY_VIRTUALIZE_APIC_ACCESSES
        | SECONDARY_APIC_REGISTER_VIRTUALIZATION
        | SECONDARY_VIRTUAL_INTR_DELIVERY;
    if !apicv_on && (secondary & apicv_bits) != 0 {
        secondary &= !apicv_bits;
        let _ = ops::vmwrite(SECONDARY_VM_EXEC_CONTROL, u64::from(secondary));
        let _ = ept_set_xapic_apic_access_map_for(s, false);
    }
    let _ = (primary, secondary);
    if v == 0 {
        serial::write_str("boot: B13-D19 win vmx tpr_shadow=");
        write_dec(u64::from(tpr_on));
        serial::write_str(" vpid=");
        write_dec(u64::from(vpid_n));
        serial::write_str(" msr_pass=");
        write_dec(u64::from(msr_pass));
        serial::write_str(" apicv=");
        write_dec(u64::from(apicv_on));
        serial::write_byte(b'\n');
    }
}

#[cfg(target_os = "uefi")]
unsafe fn b13d19_restore_linux_controls() {
    let primary = ops::vmread(PRIMARY_PROC_BASED_VM_EXEC_CONTROL).unwrap_or(0) as u32;
    if primary & CPU_BASED_USE_TPR_SHADOW != 0 {
        let proc_msr = if true_ctl_msrs_supported() {
            IA32_VMX_TRUE_PROCBASED_CTLS
        } else {
            IA32_VMX_PROCBASED_CTLS
        };
        let next = adjust_vmx_controls(
            (primary | CPU_BASED_CR8_LOAD_EXITING | CPU_BASED_CR8_STORE_EXITING)
                & !CPU_BASED_USE_TPR_SHADOW,
            proc_msr,
        );
        let _ = ops::vmwrite(PRIMARY_PROC_BASED_VM_EXEC_CONTROL, u64::from(next));
    }
    let secondary = ops::vmread(SECONDARY_VM_EXEC_CONTROL).unwrap_or(0) as u32;
    let apicv_bits = SECONDARY_VIRTUALIZE_APIC_ACCESSES
        | SECONDARY_APIC_REGISTER_VIRTUALIZATION
        | SECONDARY_VIRTUAL_INTR_DELIVERY;
    if secondary & (SECONDARY_ENABLE_VPID | apicv_bits) != 0 {
        let _ = ops::vmwrite(
            SECONDARY_VM_EXEC_CONTROL,
            u64::from(secondary & !(SECONDARY_ENABLE_VPID | apicv_bits)),
        );
    }
    let _ = ept_set_xapic_apic_access_map_for(slot::current(), false);
    if B13D19_MSR_BITMAP_HPA.load(Ordering::Acquire) != 0 {
        b13d19_set_fsgs_passthrough(false);
    }
}

#[cfg(target_os = "uefi")]
unsafe fn b13d19_set_fsgs_passthrough(passthrough: bool) -> bool {
    let bmp = if passthrough {
        let Ok(bmp) = ops::vmread(MSR_BITMAP) else {
            return false;
        };
        bmp
    } else {
        B13D19_MSR_BITMAP_HPA.swap(0, Ordering::AcqRel)
    };
    if bmp == 0 || bmp & 0xFFF != 0 {
        return false;
    }
    for msr in [0xC000_0100u32, 0xC000_0101, 0xC000_0102] {
        for write in [false, true] {
            let Some((byte, bit)) = win_fsgs_msr_bitmap_loc(msr, write) else {
                continue;
            };
            let p = (bmp as *mut u8).add(byte);
            let cur = core::ptr::read_volatile(p);
            let next = if passthrough {
                cur & !(1 << bit)
            } else {
                cur | (1 << bit)
            };
            core::ptr::write_volatile(p, next);
        }
    }
    if passthrough {
        B13D19_MSR_BITMAP_HPA.store(bmp, Ordering::Release);
    }
    true
}

/// After `lapic_virt::reset`, arm this AP's TPR shadow when the VMCS has it.
#[cfg(target_os = "uefi")]
pub(super) fn b13d19_ap_shadow_after_reset(s: usize, v: usize, primary: u64) {
    if primary & u64::from(CPU_BASED_USE_TPR_SHADOW) != 0 {
        crate::devices::lapic_virt::set_tpr_shadow(s, v, true);
    }
}

/// Write this AP's own Virtual-APIC page and VPID while its VMCS is current.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn b13d19_arm_ap_vmcs(s: usize, v: usize, primary: u64, secondary: u64) -> bool {
    if primary & u64::from(CPU_BASED_USE_TPR_SHADOW) != 0 {
        let vapic = crate::devices::lapic_virt::vapic_page_phys(s, v);
        if ops::vmwrite(VIRTUAL_APIC_PAGE_ADDR, vapic).is_err()
            || ops::vmwrite(TPR_THRESHOLD, 0).is_err()
        {
            return false;
        }
    }
    if secondary & u64::from(SECONDARY_ENABLE_VPID) != 0 {
        let id = win_vpid_for(s, v);
        if ops::vmwrite(VIRTUAL_PROCESSOR_ID, u64::from(id)).is_err() {
            return false;
        }
        invvpid_context(id);
    }
    if secondary & u64::from(SECONDARY_VIRTUAL_INTR_DELIVERY) != 0 {
        let access = APIC_ACCESS_HPA.of(s).load(Ordering::Acquire);
        let bits = crate::devices::guest_irq::ioapic_level_eoi_bitmap();
        if access == 0
            || ops::vmwrite(APIC_ACCESS_ADDR, access).is_err()
            || ops::vmwrite(EOI_EXIT_BITMAP0, bits[0]).is_err()
            || ops::vmwrite(EOI_EXIT_BITMAP1, bits[1]).is_err()
            || ops::vmwrite(EOI_EXIT_BITMAP2, bits[2]).is_err()
            || ops::vmwrite(EOI_EXIT_BITMAP3, bits[3]).is_err()
            || ops::vmwrite(
                GUEST_INTR_STATUS,
                u64::from(crate::devices::lapic_virt::guest_intr_status_seed(s, v)),
            )
            .is_err()
        {
            return false;
        }
    }
    true
}

/// Drop TPR shadow and INVVPID every vCPU of `s` on Stop / teardown.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn b13d19_disarm_slot(s: usize) {
    for v in 0..slot::MAX_VCPUS {
        crate::devices::lapic_virt::set_tpr_shadow(s, v, false);
        crate::devices::lapic_virt::set_apicv(s, v, false);
        invvpid_context(win_vpid_for(s, v));
    }
    let _ = ept_set_xapic_apic_access_map_for(s, false);
    APIC_ACCESS_ADMITTED.of(s).store(false, Ordering::Release);
    let bmp = B13D19_MSR_BITMAP_HPA.of(s).swap(0, Ordering::AcqRel);
    if bmp != 0 && bmp & 0xFFF == 0 {
        for msr in [0xC000_0100u32, 0xC000_0101, 0xC000_0102] {
            for write in [false, true] {
                let Some((byte, bit)) = win_fsgs_msr_bitmap_loc(msr, write) else {
                    continue;
                };
                let p = (bmp as *mut u8).add(byte);
                let cur = core::ptr::read_volatile(p);
                core::ptr::write_volatile(p, cur | (1 << bit));
            }
        }
    }
}

/// Launch retained ESP `OVMF.fd` on a private VMCS + EPT.
///
/// INVARIANTS:
/// - Refuses when [`ovmf_esp::bytes_present`] is false (fixtures stay out)
/// - Does not write the E4 SHELL VMCS or EPT
/// - Host `cargo test` never executes `ops::vmlaunch`
/// - On VMLAUNCH instruction failure, logs and returns (host stays alive)
///
/// On successful entry, HOST_RIP logs the first VMEXIT, prints the marker
/// when the exit is not a VM-entry failure, VMCLEARs the private VMCS, and
/// resumes the E4 SHELL path on the original stack.
pub unsafe fn run_retained_ovmf_vmlaunch(
    alloc: &mut FrameAllocator,
) -> Result<(), GuestUefiLaunchError> {
    if !ovmf_esp::bytes_present() {
        return Err(GuestUefiLaunchError::MissingEspFirmware);
    }
    let Some(bytes) = ovmf_esp::retained_bytes() else {
        return Err(GuestUefiLaunchError::MissingEspFirmware);
    };
    if bytes.len() < MIN_REAL_OVMF_BYTES || !ovmf_esp::accept_real_ovmf_bytes(bytes) {
        return Err(GuestUefiLaunchError::MissingEspFirmware);
    }
    let Some((gpa, _pad)) = flash_window_gpa_and_pad(bytes.len() as u64) else {
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    };
    if !alias_ept_covers_reset(gpa, GUEST_UEFI_FLASH_WINDOW) {
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    }
    let map_len = GUEST_UEFI_FLASH_WINDOW;

    #[cfg(not(target_os = "uefi"))]
    {
        let _ = (
            alloc,
            GUEST_UEFI_PRIVATE_VMCS_ID,
            E5_OVMF_VMLAUNCH_RESIDUAL_NOTE,
        );
        return Err(GuestUefiLaunchError::PrivateVmcsNotLaunched);
    }

    #[cfg(target_os = "uefi")]
    {
        match launch_uefi(alloc, bytes, gpa, map_len) {
            Ok(()) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

/// Product-ISO virtio-blk backing. No-op when the window is idle or a disk
/// is already attached. `warn` prints only when this call is the last chance.
/// The window is also armed by the latched PERC image (iron `ac1f8619`: no
/// ESP ISO, no attach, `disk_bytes=0`, GRUB `EFI_NO_MEDIA` at LBA 0).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn attach_product_iso_install_disk(alloc: &mut FrameAllocator, warn: bool) {
    if !crate::devices::ide_cdrom::product_iso_window_armed() {
        return;
    }
    if crate::devices::guest_virtio_blk::disk_bytes() != 0 {
        return;
    }
    if let Some(lun_bytes) = crate::mgmt::durable_lun::take_durable_lun_install_disk() {
        let tail = crate::mgmt::perc_boot_choice::armed_tail();
        let bytes = tail.map(|(_, disk)| disk).unwrap_or(lun_bytes);
        let keep = if tail.is_some() {
            false
        } else {
            crate::mgmt::disk_persist::persist_lun_keep()
        };
        crate::mgmt::disk_persist::set_install_disk_keep(keep);
        if crate::devices::guest_virtio_blk::attach_lun(bytes as usize, !keep) {
            if crate::mgmt::megaraid::perc_image_boot_latched() {
                // Remember which span of the spare this is, so a later
                // Start of the same disk in this slot is not a re-bind.
                let _ = crate::devices::guest_virtio_blk::bind_perc_span(
                    tail.map_or(0, |(off, _)| off),
                    bytes,
                    keep,
                );
            }
            serial::write_str("boot: Stage 46 virtio-blk install disk bytes=");
            write_dec(crate::devices::guest_virtio_blk::disk_bytes());
            serial::write_str(" keep=");
            write_dec(u64::from(keep));
            if let Some((spare_off, _)) = tail {
                serial::write_str(" tail_off=");
                write_dec(spare_off);
                serial::write_line(
                    " (free tail; 8 GiB window is not vda; not ISO-INSTALL-OK)",
                );
                return;
            }
            if crate::mgmt::nvme::nvme_io_ready() {
                serial::write_line(" (durable LUN nvme; not ISO-INSTALL-OK)");
            } else {
                serial::write_line(" (durable LUN usb; not ISO-INSTALL-OK)");
            }
            return;
        }
    }
    let nested = guest_uefi_host_hypervisor_present();
    let Some((frame, disk_bytes)) = try_alloc_product_iso_install_disk(alloc, nested) else {
        if warn {
            serial::write_line("boot: WARN — Stage 46 virtio-blk install disk alloc failed");
        }
        return;
    };
    let keep = crate::mgmt::disk_persist::take_install_disk_keep();
    // SAFETY: exclusive persist / leftover / FrameAllocator pages; guest-UEFI
    // owns them until stop. keep=1 must not zero an installed GPT.
    // KANI-TARGET: product ISO virtio-blk attach (outside Proven Core).
    let _ = if keep {
        crate::devices::guest_virtio_blk::attach_disk_keep(frame.to_phys(), disk_bytes)
    } else {
        crate::devices::guest_virtio_blk::attach_disk(frame.to_phys(), disk_bytes)
    };
    serial::write_str("boot: Stage 46 virtio-blk install disk bytes=");
    write_dec(crate::devices::guest_virtio_blk::disk_bytes());
    serial::write_str(" keep=");
    write_dec(u64::from(keep));
    if nested {
        serial::write_line(" (not ISO-INSTALL-OK)");
    } else {
        serial::write_line(" (leftover DRAM; durable LUN not ready; not ISO-INSTALL-OK)");
    }
}

/// Nested TCG / VMXON-SKIP: attach persist only when it already looks installed.
/// Empty persist/LUN stays unattached (Alpine install needs VMLAUNCH).
/// File RAM (`MODE=keep`) and DurableLun (`MODE=lunkeep`/`usbkeep`) share this
/// path. Not nested-OK. Not iron persist OK.
#[cfg(target_os = "uefi")]
pub unsafe fn attach_persist_keep_on_vmx_skip(alloc: &mut FrameAllocator) {
    if crate::mgmt::durable_lun::durable_lun_install_reserved() {
        #[cfg(feature = "uefi-bin")]
        crate::mgmt::durable_lun::durable_lun_serial_peek("skip");
        let keep = crate::mgmt::disk_persist::persist_lun_keep();
        if !keep {
            return;
        }
        let _ = crate::mgmt::iso_install::present_boot_iso();
        attach_product_iso_install_disk(alloc, true);
        if crate::devices::guest_virtio_blk::disk_bytes() != 0 {
            return;
        }
        let Some(bytes) = crate::mgmt::durable_lun::take_durable_lun_install_disk() else {
            return;
        };
        let _ = crate::devices::guest_virtio_blk::attach_lun(bytes as usize, false);
        serial::write_str("boot: Stage 46 virtio-blk install disk bytes=");
        write_dec(crate::devices::guest_virtio_blk::disk_bytes());
        serial::write_line(" keep=1 (durable LUN skip; not ISO-INSTALL-OK)");
        return;
    }
    let Some((hpa, bytes)) = crate::mgmt::disk_persist::persist_install_disk_region() else {
        return;
    };
    // SAFETY: persist HPA is identity-mapped leftover / file-RAM from handoff.
    // KANI-TARGET: skip-path persist peek (outside Proven Core).
    let keep = unsafe { crate::mgmt::disk_persist::persist_hpa_looks_installed(hpa, bytes) };
    if !keep {
        return;
    }
    // Guest-UEFI present happens on VMLAUNCH. Skip-path still needs the
    // product ISO window armed so virtio-blk attach is allowed.
    let _ = crate::mgmt::iso_install::present_boot_iso();
    attach_product_iso_install_disk(alloc, true);
    if crate::devices::guest_virtio_blk::disk_bytes() != 0 {
        return;
    }
    let Some((hpa, bytes)) = crate::mgmt::disk_persist::take_persist_install_disk() else {
        return;
    };
    // SAFETY: exclusive persist HPA; skip-path keep must not zero GPT.
    // KANI-TARGET: skip-path persist keep-attach (outside Proven Core).
    let _ = crate::devices::guest_virtio_blk::attach_disk_keep(hpa, bytes);
    serial::write_str("boot: Stage 46 virtio-blk install disk bytes=");
    write_dec(crate::devices::guest_virtio_blk::disk_bytes());
    serial::write_line(" keep=1 (VMXON-SKIP; not ISO-INSTALL-OK)");
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn launch_uefi(
    alloc: &mut FrameAllocator,
    bytes: &[u8],
    gpa: u64,
    fw_len: u64,
) -> Result<(), GuestUefiLaunchError> {
    if !crate::arch::host_smp::assert_core0("launch_uefi") {
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    }
    capture_host_xsave_before_guest_uefi();
    guest_uefi_mtrr_reset();
    // Iron `6334704`: hold after FIX WB still ASSERT `mtrrv=0`
    // `pde8000=0x80000083` `flushjnz=0`. Variable-UC mix is not the
    // RefreshGcd failure. Admit the 2GiB hole. Iron `e368e86` PAT-UC
    // VGA still ASSERTed; `fd041bb` CpuDxe UC'd `mtrr268`. Hold FIX WB.
    guest_uefi_mtrr_set_admit_uc(true);
    serial::write_line("boot: guest-UEFI MTRR UC admitted (GCD)");
    serial::write_line("boot: guest-UEFI MTRR VGA FIX WB hold armed (GCD)");
    let pages = (fw_len + 4095) / 4096;
    let Some(fw_frame) = alloc.allocate_contiguous(pages) else {
        serial::write_line("boot: guest-UEFI no frames for retained OVMF copy");
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    };
    let fw_hpa = fw_frame.to_phys();
    let pad = (fw_len as usize).saturating_sub(bytes.len());
    // SAFETY: exclusive 4 MiB guest-private flash copy; pad is in-range.
    // KANI-TARGET: pad CODE-only OVMF into 4MiB window (outside Proven Core).
    unsafe {
        core::ptr::write_bytes(fw_hpa as *mut u8, 0xFF, (pages * 4096) as usize);
    }
    // Empty VARS `_FVH` at 0xFFC00000 so PEI does not parse erased NOR.
    // Matches Debian OVMF_VARS_4M.fd prefix; remainder stays 0xFF.
    let vars_n = if pad > 0 {
        // SAFETY: pad bytes are the leading range of the exclusive 4 MiB copy.
        // KANI-TARGET: stamp empty VARS into CODE-only pad (outside Proven Core).
        let pad_slice = unsafe { core::slice::from_raw_parts_mut(fw_hpa as *mut u8, pad) };
        u32::from(stamp_empty_ovmf_vars(pad_slice))
    } else {
        0
    };
    // SAFETY: CODE image fits after `pad` in the exclusive 4 MiB copy.
    // KANI-TARGET: copy CODE-only OVMF after VARS pad (outside Proven Core).
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), (fw_hpa as *mut u8).add(pad), bytes.len());
    }
    // SAFETY: exclusive guest-private firmware copy; the retain buffer is
    // a different range. Do **not** remap `cmp bx, 0x1237` — PEI captures
    // HostBridgeDevId from i440FX DID `0x1237` at `00:00.0` (stock QEMU
    // PlatformMemMapInitialization). `remap_i440fx_did_imm` stays in-tree
    // for the Stage 43 source gate; maybe_remap_guest_ram is not called.
    // KANI-TARGET: guest-private OVMF copy (outside Proven Core).
    let remap_n = 0u32;
    let _ = crate::boot::ovmf_esp::remap_i440fx_did_imm;
    serial::write_str("boot: guest-UEFI 4MiB flash pad=0x");
    write_hex(pad as u64);
    serial::write_byte(b'\n');
    serial::write_str("boot: guest-UEFI empty VARS _FVH n=");
    write_dec(vars_n as u64);
    serial::write_byte(b'\n');
    serial::write_str("boot: guest-UEFI ovmf remap i440FX DID->virtio n=");
    write_dec(remap_n as u64);
    serial::write_byte(b'\n');

    let ram_pages = GUEST_UEFI_LOW_RAM_BYTES / 4096;
    let Some(ram_frame) = alloc.allocate_contiguous_aligned(ram_pages, 512) else {
        serial::write_line("boot: guest-UEFI no 32MiB RAM slab");
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    };
    let ram_hpa = ram_frame.to_phys();
    core::ptr::write_bytes(ram_hpa as *mut u8, 0, GUEST_UEFI_LOW_RAM_BYTES as usize);
    RAM_HPA.store(ram_hpa, Ordering::Release);
    FLASH_HPA.store(fw_hpa, Ordering::Release);
    FLASH_LEN.store(fw_len, Ordering::Release);
    // Report-RAM then takes every 2 MiB block. Iron `cc85e795` asked for
    // the 2 MiB host stack after that and `allocate_contiguous` failed, so
    // VMLAUNCH never ran. Reserve the stack while a contiguous run remains.
    let Some((guard, host_rsp)) = reserve_guest_uefi_host_stack(alloc) else {
        serial::write_line("boot: guest-UEFI no frames for host stack");
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    };
    HOST_RSP_SHARED.store(host_rsp, Ordering::Release);
    crate::arch::host_smp::note_core0_stack(host_rsp);

    let ept_need = frames_required_firmware_alias(gpa, fw_len);
    if ept_need > 8 {
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    }
    let mut ept_frames = [0u64; 8];
    for slot in ept_frames.iter_mut().take(ept_need) {
        let Some(f) = alloc_phys(alloc) else {
            serial::write_line("boot: guest-UEFI no EPT table frames");
            return Err(GuestUefiLaunchError::LaunchSetupFailed);
        };
        *slot = f;
    }
    if !b23_claim_exclusive(ram_hpa, GUEST_UEFI_LOW_RAM_BYTES)
        || !b23_claim_exclusive(fw_hpa, fw_len)
    {
        serial::write_line("boot: guest-UEFI HPA span overlap (low RAM or flash)");
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    }
    let eptp = match ept_hw::build_firmware_alias_ept(
        gpa,
        fw_hpa,
        fw_len,
        ram_hpa,
        &mut ept_frames[..ept_need],
    ) {
        Ok(v) => v,
        Err(_) => {
            serial::write_line("boot: guest-UEFI alias EPT build failed");
            return Err(GuestUefiLaunchError::LaunchSetupFailed);
        }
    };
    let pml4 = ept_frames[0];
    if !ept_hw::gpa_is_mapped(pml4, GUEST_UEFI_RESET_VECTOR_GPA)
        || !ept_hw::gpa_is_mapped(pml4, gpa)
        || !ept_hw::gpa_is_mapped(pml4, 0)
        || !ept_hw::gpa_is_mapped(pml4, GUEST_UEFI_LOW_RAM_BYTES - 4096)
    {
        serial::write_line("boot: guest-UEFI alias EPT walk failed");
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    }
    crate::devices::guest_platform::reset();
    crate::devices::guest_hyperv::reset();
    crate::devices::guest_nvme::reset();
    crate::devices::guest_e1000e::reset();
    EPT_PML4.store(pml4, Ordering::Release);
    if let Some(sink_frame) = alloc.allocate_contiguous_aligned(512, 512) {
        let sink_hpa = sink_frame.to_phys();
        core::ptr::write_bytes(sink_hpa as *mut u8, 0, 2 * 1024 * 1024);
        // SAFETY: exclusive 2 MiB sink; HPET sits at 0xFED00000 in this page.
        // KANI-TARGET: live HPET in guest-UEFI sink (outside Proven Core).
        let hpet_ok = crate::devices::guest_platform::hpet_init_sink(unsafe {
            core::slice::from_raw_parts_mut(sink_hpa as *mut u8, 2 * 1024 * 1024)
        });
        SINK_HPA.store(sink_hpa, Ordering::Release);
        // Iron f93caee: hole RO used SINK_HPA (live HPET). Firmware read
        // HPET as PTEs then leftover CR2 0x9896808086 RIP 0x300001
        // poison fill. Dedicated zero 2MiB; never hpet_init_sink.
        if let Some(zero_frame) = alloc.allocate_contiguous_aligned(512, 512) {
            let hole_zero = zero_frame.to_phys();
            core::ptr::write_bytes(hole_zero as *mut u8, 0, 2 * 1024 * 1024);
            debug_assert!(hole_zero != sink_hpa);
            HOLE_ZERO_HPA.store(hole_zero, Ordering::Release);
            serial::write_str("boot: guest-UEFI hole-zero hpa=0x");
            write_hex(hole_zero);
            serial::write_line(" (not HPET sink)");
        } else {
            serial::write_line("boot: guest-UEFI WARN — no hole-zero frame (will not RO-sink onto HPET)");
        }
        // Arm the product ISO window *before* disk attach. Iron COM2: first
        // attach was a no-op (window idle), then report-RAM ate the 512 MiB
        // pool and the late attach got 1 MiB.
        let _ = crate::mgmt::iso_install::present_boot_iso();
        // Reserve the install disk first (before scratch *and* report-RAM).
        // Do not invent HPA on GPA miss (ADR-004).
        attach_product_iso_install_disk(alloc, false);
        let mut scratch_n = 0u64;
        let mut scratch0 = 0u64;
        for i in 0..GUEST_UEFI_MMIO_SCRATCH_SLOTS {
            if let Some(scratch_frame) = alloc.allocate_contiguous_aligned(512, 512) {
                let scratch_hpa = scratch_frame.to_phys();
                core::ptr::write_bytes(scratch_hpa as *mut u8, 0, 2 * 1024 * 1024);
                MMIO_SCRATCH_HPA[i].store(scratch_hpa, Ordering::Release);
                MMIO_SCRATCH_GPA[i].store(u64::MAX, Ordering::Release);
                if i == 0 {
                    scratch0 = scratch_hpa;
                }
                scratch_n += 1;
            } else {
                break;
            }
        }
        if scratch0 != 0 {
            serial::write_str("boot: guest-UEFI mmio scratch_hpa=0x");
            write_hex(scratch0);
            serial::write_str(" pool=");
            write_dec(scratch_n);
            serial::write_byte(b'\n');
        }
        // Iron fad19b2: CMOS 2GiB then EPT unbacked report-RAM gpa=0x7bddd000.
        // Preallocate 2MiB WB frames; map on EPT. GPA need not equal HPA
        // (ADR-004). Separate from UC scratch. Do not identity-map 2GiB.
        let mut report_n = 0u64;
        let mut extra_n = 0u64;
        let report_slots = report_ram_slots_alloc();
        for i in 0..report_slots {
            let (report_hpa, extra) =
                if let Some(report_frame) = alloc.allocate_contiguous_aligned(512, 512) {
                    (report_frame.to_phys(), false)
                } else if let Some(h) = crate::boot::handoff::take_report_ram_extra_2m() {
                    extra_n += 1;
                    (h, true)
                } else {
                    break;
                };
            if !extra {
                core::ptr::write_bytes(report_hpa as *mut u8, 0, 2 * 1024 * 1024);
            }
            REPORT_RAM_HPA[i].store(report_hpa, Ordering::Release);
            REPORT_RAM_GPA[i].store(u64::MAX, Ordering::Release);
            report_n += 1;
        }
        if report_n != 0 {
            serial::write_str("boot: guest-UEFI report-RAM pool=");
            write_dec(report_n);
            if extra_n != 0 {
                serial::write_str(" extra=");
                write_dec(extra_n);
                serial::write_str(" no-zero");
            }
            serial::write_byte(b'\n');
        }
        // Do not 2MiB-sink 0xFEE00000: OVMF GetApicVersion() reads 0 and
        // DebugAssert (iron ad78f12, seven RDMSR 0x1B, then ret=0x6e8946).
        // Iron cc7d78a: 4G identity then EPT violation gpa=0xC01DF1B7
        // (PCI hole). PDPT[3] already exists for flash; link empty PDs for
        // 1–3GiB so later 4G walks can 2MiB-scratch. Do not pre-sink
        // 0xC0000000 (iron 577c9eb PT stores must persist).
        for i in 1u64..=2 {
            if let Some(pd) = alloc_phys(alloc) {
                let _ = ept_link_empty_pd(i as usize, pd);
            }
        }
        // report-RAM EPT pre-map: product ISO fills `[32MiB, 2GiB)` WB
        // leaves from leftover HPA so Linux `init_mem_mapping` after PAT
        // is not ~1000 EPT misses (iron `113a08a`). The PERC spare image
        // counts as product media too (iron `250dc961`, bare Lexar ESP);
        // iso=0 with no spare stays lazy.
        if guest_uefi_report_ram_should_premap(crate::mgmt::iso_install::product_guest_ram_armed())
        {
            let mut pre = 0u64;
            for i in 0..report_n as usize {
                let Some(gpa) = guest_uefi_report_ram_premap_gpa(i, report_n as usize) else {
                    break;
                };
                let hpa = REPORT_RAM_HPA[i].load(Ordering::Acquire);
                if hpa == 0 {
                    break;
                }
                REPORT_RAM_GPA[i].store(gpa, Ordering::Release);
                if ept_map_2m_hpa_mt(gpa, hpa, false, true, GUEST_UEFI_EPT_MT_WB, false, false) {
                    pre += 1;
                } else {
                    REPORT_RAM_GPA[i].store(u64::MAX, Ordering::Release);
                }
            }
            if pre != 0 {
                crate::arch::host_smp::invept_everywhere();
                REPORT_RAM_MAPS.store(pre as u32, Ordering::Release);
                serial::write_str("boot: guest-UEFI report-RAM EPT pre-map n=");
                write_dec(pre);
                serial::write_byte(b'\n');
            }
        }
        arm_e11_framebuffer();
        // Stage 46: present the retained product ISO before the HPET 2 MiB
        // leaf so IOAPIC can be a 4 KiB trap instead of sink zeros.
        let _ = crate::mgmt::iso_install::present_boot_iso();
        // Present EPT leaves so early hole walks do not EPT-fault.
        // Iron 5837243: pre-scratch of 0xC0000000..0xC0E00000 plus a
        // read-walk of 0xC1000000..0xC3A00000 filled pool=32; cap at
        // 0xC3C00000 then sink; RIP 0x3d00001. Only pre-scratch the
        // known PT-store GPA. Hole reads are R-only dedicated zero (not HPET
        // SINK_HPA; iron f93caee). Do not bulk 2–4GiB (73576cc).
        let _ = ept_map_2m_scratch(0x8000_0000);
        // Installed-disk Linux has no product ISO. A 2 MiB sink at
        // 0xFEC00000 drops IOAPIC routing, so virtio INTx never arrives
        // and poll_idle never sees a timer. Trap the 4 KiB for every boot.
        let mut hpet_2m = true;
        if let Some(pt) = alloc_phys(alloc) {
            if ept_install_ioapic_trap(pt) {
                hpet_2m = false;
                serial::write_line(
                    "boot: guest-UEFI IOAPIC trap 4K (Stage 46; not ISO-INSTALL-OK)",
                );
            }
        }
        if hpet_2m {
            for &mm in &[0xFEC0_0000u64, 0xFED0_0000] {
                if ept_map_2m_sink(mm) {
                    SINK_MAPS.fetch_add(1, Ordering::AcqRel);
                }
            }
        }
        serial::write_str("boot: guest-UEFI platform sink_hpa=0x");
        write_hex(sink_hpa);
        serial::write_str(" maps=");
        write_dec(SINK_MAPS.load(Ordering::Acquire) as u64);
        serial::write_str(" live HPET=");
        write_dec(hpet_ok as u64);
        serial::write_byte(b'\n');
        if let (Some(pt), Some(lapic)) = (alloc_phys(alloc), alloc_phys(alloc)) {
            core::ptr::write_bytes(lapic as *mut u8, 0, 4096);
            // SAFETY: exclusive 4KiB xAPIC image; not host LAPIC.
            // KANI-TARGET: guest-UEFI xAPIC 4K fill (outside Proven Core).
            crate::devices::lapic_virt::fill_xapic_page(unsafe {
                core::slice::from_raw_parts_mut(lapic as *mut u8, 4096)
            });
            // A RAM image of the APIC accepts INIT_COUNT and then never
            // counts. Iron `9a7cc63b` polled that idle timer, so `timeout`
            // never ran. Trap for the installed disk too.
            if ept_install_xapic_4k(pt, lapic, true) {
                note_xapic_pages(pt, lapic);
                serial::write_line(
                    "boot: guest-UEFI xAPIC 4K trap (Stage 46; not ISO-INSTALL-OK)",
                );
            } else {
                serial::write_line("boot: guest-UEFI WARN — xAPIC 4K EPT map failed");
            }
        } else {
            serial::write_line("boot: guest-UEFI WARN — no xAPIC 4K frames");
        }
    } else {
        serial::write_line("boot: guest-UEFI no 2MiB platform sink — CMOS/fw_cfg still live");
    }

    let Some(vmcs) = alloc_phys(alloc) else {
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    };
    let Some(gdt) = alloc_phys(alloc) else {
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    };
    let Some(tss) = alloc_phys(alloc) else {
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    };
    let io_a = alloc_phys(alloc);
    let io_b = alloc_phys(alloc);
    let msr_bmp = alloc_phys(alloc);

    *SAVED_VMCS.p() = vmcs;
    store_ap_vmcs_pages(0, || alloc_phys(alloc));
    let _ = GUEST_UEFI_PRIVATE_VMCS_ID;

    serial::write_str("boot: guest-UEFI private VMCS=0x");
    write_hex(vmcs);
    serial::write_str(" EPTP=0x");
    write_hex(eptp);
    serial::write_str(" alias_gpa=0x");
    write_hex(gpa);
    serial::write_str(" fw_hpa=0x");
    write_hex(fw_hpa);
    serial::write_str(" bytes=");
    write_dec(fw_len);
    serial::write_byte(b'\n');
    serial::write_str("boot: guest-UEFI host stack top=0x");
    write_hex(host_rsp);
    serial::write_str(" pages=");
    write_dec(GUEST_UEFI_HOST_STACK_PAGES);
    serial::write_str(" guard=0x");
    write_hex(guard);
    serial::write_line(" (guest-UEFI host stack guard; not ISO-INSTALL-OK)");

    let _ = crate::mgmt::iso_install::present_boot_iso();
    if crate::devices::ide_cdrom::present_placeholder_if_idle() {
        serial::write_str("boot: guest-UEFI CD GuestVisible iso=");
        write_dec(crate::devices::ide_cdrom::retained_iso_id());
        serial::write_str(" bytes=");
        write_dec(crate::devices::ide_cdrom::retained_len() as u64);
        serial::write_byte(b'\n');
        if crate::devices::ide_cdrom::retained_len() > crate::devices::ide_cdrom::GUEST_CD_ISO_CAP
        {
            serial::write_line(
                "boot: guest-UEFI product ISO window (Stage 46; not ISO-INSTALL-OK)",
            );
        } else if crate::devices::ide_cdrom::product_iso_window_armed() {
            serial::write_line(
                "boot: guest-UEFI product guest from the PERC image (no ESP ISO; lab stub CD; not ISO-INSTALL-OK)",
            );
        }
    }
    attach_product_iso_install_disk(alloc, true);
    if crate::devices::guest_virtio_blk::present() {
        if crate::devices::guest_virtio_blk::queues_armed() {
            serial::write_line(
                "boot: guest-UEFI virtio-pci queues (Stage 46; not ISO-INSTALL-OK)",
            );
            if crate::devices::guest_virtio_blk::iso_visible() {
                serial::write_line(
                    "boot: Stage 46 virtio-iso 00:03.0 read-only (not ISO-INSTALL-OK)",
                );
            }
        } else {
            serial::write_line("boot: guest-UEFI virtio-blk empty CD→disk order");
        }
    }
    if crate::devices::guest_platform::e820_splits_gcd_mid_gap() {
        serial::write_line("boot: guest-UEFI e820 mid-gap reserved (GCD)");
    }
    if crate::devices::guest_platform::e820_splits_vga_below_1m() {
        serial::write_line(
            "boot: guest-UEFI fw_cfg etc/e820 offered (PEI FindFile or CMOS HOBs)",
        );
    }
    serial::write_line(
        "boot: guest-UEFI PEI 00:00.0 DID i440FX 0x1237 (MemMap VGA HOB)",
    );
    if crate::devices::guest_platform::platform_reports_2g_lowmem() {
        serial::write_line("boot: guest-UEFI CMOS LowMemory 2GiB (GCD)");
    }

    if let Err(e) = setup_guest_uefi_vmcs(vmcs, host_rsp, gdt, tss, eptp, io_a, io_b, msr_bmp, true) {
        serial::write_str("boot: guest-UEFI VMCS setup failed: ");
        serial::write_line(match e {
            LaunchError::EptUnsupported => "EptUnsupported",
            LaunchError::PrepareFailed => "PrepareFailed",
            LaunchError::ClearFailed => "ClearFailed",
            LaunchError::PtrldFailed => "PtrldFailed",
            LaunchError::VmwriteFailed { .. } => "VmwriteFailed",
            LaunchError::LaunchFailed { .. } => "LaunchFailed",
            LaunchError::CpuidExitingUnsupported => "CpuidExitingUnsupported",
        });
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    }

    if phase_b_skip_ovmf_to_e4_now() {
        serial::write_line(M7_E5_PHASE_B_SKIP_OVMF_OK_MARKER);
        serial::write_line(M7_E5_PHASE_B_SKIP_OVMF_NOTE);
        crate::mgmt::iso_install::phase_b_continue_e4_for_spa();
        leave_to_e4();
    }

    serial::write_line("boot: guest-UEFI VMLAUNCH → reset vector 0xFFFF_FFF0");
    if !b23_note_enter() {
        return Err(GuestUefiLaunchError::LaunchSetupFailed);
    }
    let boot_slot = slot::current();
    if crate::arch::host_smp::held_slot(crate::arch::host_smp::this_core()).is_none() {
        crate::arch::host_smp::acquire_guest(boot_slot);
    }
    crate::arch::host_smp::monitor_leave();
    crate::arch::host_smp::release_ticket_after_leave(boot_slot);
    match ops::vmlaunch() {
        Ok(()) => {
            crate::arch::host_smp::acquire_guest(boot_slot);
            crate::arch::host_smp::monitor_reenter();
            serial::write_line("boot: ERROR — guest-UEFI VMLAUNCH returned Ok");
            Err(GuestUefiLaunchError::LaunchSetupFailed)
        }
        Err(_) => {
            crate::arch::host_smp::acquire_guest(boot_slot);
            crate::arch::host_smp::monitor_reenter();
            let ierr = ops::vmread(VM_INSTRUCTION_ERROR).unwrap_or(0xFFFF) as u32;
            LAST_INSN_ERROR.store(ierr, Ordering::Release);
            serial::write_str("boot: guest-UEFI VMLAUNCH failed insn_error=0x");
            write_hex_u32(ierr);
            serial::write_byte(b'\n');
            if ierr == 7 {
                serial::write_line("boot: hint: error 7 = invalid VMX control field(s)");
            } else if ierr == 8 {
                serial::write_line("boot: hint: error 8 = invalid host-state");
            }
            crate::vmx::vmcs::live_on_vmclear(slot::current(), slot::current_vcpu());
            crate::sched::vcpu::live_exit(slot::current(), slot::current_vcpu());
            let _ = ops::vmclear(vmcs);
            Err(GuestUefiLaunchError::LaunchSetupFailed)
        }
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn setup_guest_uefi_vmcs(
    vmcs: u64,
    host_rsp: u64,
    gdt: u64,
    tss: u64,
    eptp: u64,
    io_a: Option<u64>,
    io_b: Option<u64>,
    msr_bmp: Option<u64>,
    init_bitmaps: bool,
) -> Result<(), LaunchError> {
    let (gdt_base, gdt_limit, tr, tr_base) = install_host_tss(gdt, tss)?;
    let use_true = true_ctl_msrs_supported();
    let pin_msr = if use_true {
        IA32_VMX_TRUE_PINBASED_CTLS
    } else {
        IA32_VMX_PINBASED_CTLS
    };
    let proc_msr = if use_true {
        IA32_VMX_TRUE_PROCBASED_CTLS
    } else {
        IA32_VMX_PROCBASED_CTLS
    };
    let exit_msr = if use_true {
        IA32_VMX_TRUE_EXIT_CTLS
    } else {
        IA32_VMX_EXIT_CTLS
    };
    let entry_msr = if use_true {
        IA32_VMX_TRUE_ENTRY_CTLS
    } else {
        IA32_VMX_ENTRY_CTLS
    };

    let pin = adjust_vmx_controls(
        PIN_BASED_EXTERNAL_INTERRUPT_EXITING | PIN_BASED_VMX_PREEMPTION_TIMER,
        pin_msr,
    );
    // Same wanted bits as E4, plus CR8 load/store exiting so Linux
    // `write_cr8`/`read_cr8` syncs `lapic_virt` TPR (no VMCS GUEST_CR8).
    // Do not OR CR8 bits into the E4 SHELL VMCS. Then drop unconditional
    // I/O if bitmaps won (SDM: the two I/O-exit controls must not both be 1).
    let mut primary = adjust_vmx_controls(
        CPU_BASED_HLT_EXITING
            | CPU_BASED_CR8_LOAD_EXITING
            | CPU_BASED_CR8_STORE_EXITING
            | CPU_BASED_USE_IO_BITMAPS
            | CPU_BASED_UNCONDITIONAL_IO
            | CPU_BASED_USE_MSR_BITMAPS
            | CPU_BASED_ACTIVATE_SECONDARY
            | CPU_BASED_USE_TSC_OFFSETTING,
        proc_msr,
    );
    crate::mgmt::guest_pause::note_tsc_offsetting(primary);
    if primary & CPU_BASED_USE_IO_BITMAPS != 0 {
        primary &= !CPU_BASED_UNCONDITIONAL_IO;
    }
    if primary & CPU_BASED_USE_TPR_SHADOW != 0 {
        serial::write_line("boot: guest-UEFI WARN — TPR shadow forced (no virt-APIC; CR8 may not exit)");
    }
    if primary & CPU_BASED_CR8_LOAD_EXITING == 0
        || primary & CPU_BASED_CR8_STORE_EXITING == 0
    {
        serial::write_line("boot: guest-UEFI WARN — CR8 load/store exiting not allowed");
    }
    if primary & CPU_BASED_ACTIVATE_SECONDARY == 0 {
        serial::write_line("boot: guest-UEFI secondary controls not allowed");
        return Err(LaunchError::EptUnsupported);
    }
    let exit_wanted = VM_EXIT_HOST_ADDR_SPACE_SIZE
        | VM_EXIT_ACK_INTERRUPT_ON_EXIT
        | VM_EXIT_SAVE_IA32_EFER
        | VM_EXIT_LOAD_IA32_EFER
        | VM_EXIT_SAVE_IA32_PAT
        | VM_EXIT_LOAD_IA32_PAT;
    let entry_wanted = VM_ENTRY_LOAD_IA32_EFER | VM_ENTRY_LOAD_IA32_PAT; // no IA-32e — real mode
    let exit_ctls = adjust_vmx_controls(exit_wanted, exit_msr);
    let entry_ctls = adjust_vmx_controls(entry_wanted, entry_msr);
    if entry_ctls & VM_ENTRY_IA32E_MODE != 0 {
        serial::write_line(
            "boot: guest-UEFI ERROR — IA-32e entry forced (need unrestricted real mode)",
        );
        return Err(LaunchError::EptUnsupported);
    }
    // Iron COM2: host CPUID advertises INVPCID/XSAVES/RDTSCP (Xeon Silver
    // 4110); OVMF then executes them. Without these bits the insn #UD at
    // RIP 0x109D, DebugLib dumps COM1, CpuDeadLoop, pci_ide=0. Nested
    // QEMU CPUID often lacks them, so BOTH-OK never saw this. Same bits
    // as the E4 SHELL VMCS (launch.rs).
    let secondary = adjust_vmx_controls(
        SECONDARY_ENABLE_EPT
            | GUEST_UEFI_UNRESTRICTED_GUEST
            | SECONDARY_ENABLE_RDTSCP
            | SECONDARY_ENABLE_INVPCID
            | SECONDARY_ENABLE_XSAVES,
        IA32_VMX_PROCBASED_CTLS2,
    );
    if secondary & SECONDARY_ENABLE_EPT == 0 {
        serial::write_line("boot: guest-UEFI EPT not allowed");
        return Err(LaunchError::EptUnsupported);
    }
    if secondary & GUEST_UEFI_UNRESTRICTED_GUEST == 0 {
        serial::write_line("boot: guest-UEFI unrestricted guest not allowed");
        return Err(LaunchError::EptUnsupported);
    }
    if secondary & SECONDARY_ENABLE_RDTSCP == 0 {
        serial::write_line("boot: guest-UEFI WARN — RDTSCP not allowed; OVMF may #UD");
    }
    if secondary & SECONDARY_ENABLE_INVPCID == 0 {
        serial::write_line("boot: guest-UEFI WARN — INVPCID not allowed; OVMF may #UD");
    }
    if secondary & SECONDARY_ENABLE_XSAVES == 0 {
        serial::write_line("boot: guest-UEFI WARN — XSAVES not allowed; OVMF may #UD");
    }

    if primary & CPU_BASED_USE_IO_BITMAPS != 0 {
        let (Some(a), Some(b)) = (io_a, io_b) else {
            return Err(LaunchError::PrepareFailed);
        };
        if init_bitmaps {
            core::ptr::write_bytes(a as *mut u8, 0xFF, 4096);
            core::ptr::write_bytes(b as *mut u8, 0xFF, 4096);
        }
    }
    if primary & CPU_BASED_USE_MSR_BITMAPS != 0 {
        let Some(bmp) = msr_bmp else {
            return Err(LaunchError::PrepareFailed);
        };
        if init_bitmaps {
            core::ptr::write_bytes(bmp as *mut u8, 0xFF, 4096);
        }
    }

    let host_cr0 = cpu::read_cr0();
    let host_cr3 = cpu::read_cr3();
    let host_cr4 = cpu::read_cr4();
    let efer = cpu::rdmsr(IA32_EFER);
    let host_pat = cpu::rdmsr(IA32_PAT);
    let guest_pat = if host_pat != 0 {
        host_pat
    } else {
        IA32_PAT_RESET
    };
    let idtr = cpu::sidt();
    let cs = cpu::read_cs();
    let ss = cpu::read_ss();
    let ds = cpu::read_ds();
    let es = cpu::read_es();
    let fs = cpu::read_fs();
    let gs = cpu::read_gs();
    let fs_base = cpu::rdmsr(IA32_FS_BASE);
    let gs_base = cpu::rdmsr(IA32_GS_BASE);
    let sysenter_cs = cpu::rdmsr(IA32_SYSENTER_CS) as u32;
    let sysenter_esp = cpu::rdmsr(IA32_SYSENTER_ESP);
    let sysenter_eip = cpu::rdmsr(IA32_SYSENTER_EIP);

    let guest_cr0 = guest_cr0_real();
    let guest_cr4 = apply_guest_cr4_write(guest_cr4_real());

    prepare_vmcs_region(vmcs)?;
    ops::vmclear(vmcs).map_err(|_| LaunchError::ClearFailed)?;
    prepare_vmcs_region(vmcs)?;

    let host_rip = guest_uefi_vmexit_landing as *const () as u64;

    match ops::vmptrld_and_vmwrite(vmcs, VMCS_LINK_POINTER, !0u64) {
        Ok(()) => {}
        Err(_) => {
            return Err(LaunchError::VmwriteFailed {
                field: VMCS_LINK_POINTER,
            })
        }
    }

    vw(PIN_BASED_VM_EXEC_CONTROL, pin as u64)?;
    if pin & PIN_BASED_VMX_PREEMPTION_TIMER != 0 {
        vw(VMX_PREEMPTION_TIMER_VALUE, VMX_PREEMPTION_TIMER_TICKS)?;
        PREEMPT_RELOAD.store(VMX_PREEMPTION_TIMER_TICKS as u32, Ordering::Release);
        // SAFETY: VMX-root on a CPU that advertised VMX; IA32_VMX_MISC is
        // architectural (SDM A.6). KANI-TARGET: guest-UEFI timer rate read
        // (outside Proven Core).
        let shift = (unsafe { cpu::rdmsr(IA32_VMX_MISC) } & 0x1F) as u32;
        PREEMPT_SHIFT.store(shift, Ordering::Release);
        serial::write_str("boot: guest-UEFI VMX preemption timer for live HPET shift=");
        write_dec(u64::from(shift));
        serial::write_str(" pace_ticks=");
        write_dec(u64::from(guest_uefi_uart_pace_ticks(
            crate::boot::raynu_f_flag::tsc_hz(),
            shift,
        )));
        serial::write_line(" (guest UART line-rate pace; not ISO-INSTALL-OK)");
    }
    vw(PRIMARY_PROC_BASED_VM_EXEC_CONTROL, primary as u64)?;
    // Offset 0: B9 TSC is bit-for-bit unchanged until a Pause/Resume.
    vw(VMCS_TSC_OFFSET, 0)?;
    vw(VM_EXIT_CONTROLS, exit_ctls as u64)?;
    vw(VM_ENTRY_CONTROLS, entry_ctls as u64)?;
    // Catch #UD/#DF/#GP/#PF. #UD: iron 0ca02e6 XSAVE without OSXSAVE
    // dumped COM1 in the guest; intercept so we can set OSXSAVE and retry.
    // #PF: iron d5fceb1 err=0 CR2 0x80B000 MEMFD after CpuDxe; identity-map NP.
    const UEFI_EXC_BITMAP: u32 = (1 << 6) | (1 << 8) | (1 << 13) | (1 << 14);
    vw(EXCEPTION_BITMAP, UEFI_EXC_BITMAP as u64)?;
    vw(PAGE_FAULT_ERROR_CODE_MASK, 0)?;
    vw(PAGE_FAULT_ERROR_CODE_MATCH, 0)?;
    vw(CR3_TARGET_COUNT, 0)?;
    vw(VM_EXIT_MSR_STORE_COUNT, 0)?;
    vw(VM_EXIT_MSR_LOAD_COUNT, 0)?;
    vw(VM_ENTRY_MSR_LOAD_COUNT, 0)?;
    vw(VM_ENTRY_INTERRUPTION_INFO, 0)?;
    vw(CR0_GUEST_HOST_MASK, 0)?;
    // Host-own CR4.VMXE (E4 Linux path) and CR4.OSXSAVE (iron 0ca02e6).
    // OVMF SEC `mov cr4, 0x640` clears VMXE; CpuDxe `mov cr4, 0x668` clears OSXSAVE.
    vw(CR4_GUEST_HOST_MASK, GUEST_UEFI_CR4_HOST_OWNED)?;
    vw(CR0_READ_SHADOW, 0)?;
    vw(CR4_READ_SHADOW, guest_cr4_read_shadow(guest_cr4))?;
    vw(SECONDARY_VM_EXEC_CONTROL, secondary as u64)?;
    vw(EPT_POINTER, eptp)?;
    if primary & CPU_BASED_USE_MSR_BITMAPS != 0 {
        if let Some(bmp) = msr_bmp {
            vw(MSR_BITMAP, bmp)?;
        }
    }
    if primary & CPU_BASED_USE_IO_BITMAPS != 0 {
        if let (Some(a), Some(b)) = (io_a, io_b) {
            vw(IO_BITMAP_A, a)?;
            vw(IO_BITMAP_B, b)?;
        }
    }

    // Real-mode reset (SDM 9.1.4) + unrestricted guest.
    const AR_CODE16: u64 = 0x009B;
    const AR_DATA16: u64 = 0x0093;
    const AR_TR16: u64 = 0x008B;
    const AR_LDTR_UNUSABLE: u64 = 1 << 16;

    vw(GUEST_CS_SELECTOR, GUEST_UEFI_RESET_CS as u64)?;
    vw(GUEST_SS_SELECTOR, 0)?;
    vw(GUEST_DS_SELECTOR, 0)?;
    vw(GUEST_ES_SELECTOR, 0)?;
    vw(GUEST_FS_SELECTOR, 0)?;
    vw(GUEST_GS_SELECTOR, 0)?;
    vw(GUEST_LDTR_SELECTOR, 0)?;
    vw(GUEST_TR_SELECTOR, 0)?;

    vw(GUEST_CS_BASE, 0xFFFF_0000)?;
    vw(GUEST_SS_BASE, 0)?;
    vw(GUEST_DS_BASE, 0)?;
    vw(GUEST_ES_BASE, 0)?;
    vw(GUEST_FS_BASE, 0)?;
    vw(GUEST_GS_BASE, 0)?;
    vw(GUEST_LDTR_BASE, 0)?;
    vw(GUEST_TR_BASE, 0)?;
    vw(GUEST_GDTR_BASE, 0)?;
    vw(GUEST_IDTR_BASE, 0)?;

    vw(GUEST_CS_LIMIT, 0xFFFF)?;
    vw(GUEST_SS_LIMIT, 0xFFFF)?;
    vw(GUEST_DS_LIMIT, 0xFFFF)?;
    vw(GUEST_ES_LIMIT, 0xFFFF)?;
    vw(GUEST_FS_LIMIT, 0xFFFF)?;
    vw(GUEST_GS_LIMIT, 0xFFFF)?;
    vw(GUEST_LDTR_LIMIT, 0xFFFF)?;
    vw(GUEST_TR_LIMIT, 0xFFFF)?;
    vw(GUEST_GDTR_LIMIT, 0xFFFF)?;
    vw(GUEST_IDTR_LIMIT, 0xFFFF)?;

    vw(GUEST_CS_ACCESS_RIGHTS, AR_CODE16)?;
    vw(GUEST_SS_ACCESS_RIGHTS, AR_DATA16)?;
    vw(GUEST_DS_ACCESS_RIGHTS, AR_DATA16)?;
    vw(GUEST_ES_ACCESS_RIGHTS, AR_DATA16)?;
    vw(GUEST_FS_ACCESS_RIGHTS, AR_DATA16)?;
    vw(GUEST_GS_ACCESS_RIGHTS, AR_DATA16)?;
    vw(GUEST_LDTR_ACCESS_RIGHTS, AR_LDTR_UNUSABLE)?;
    vw(GUEST_TR_ACCESS_RIGHTS, AR_TR16)?;

    vw(GUEST_CR0, guest_cr0)?;
    vw(GUEST_CR3, 0)?;
    vw(GUEST_CR4, guest_cr4)?;
    vw(GUEST_DR7, 0x400)?;
    vw(GUEST_IA32_EFER, 0)?;
    // VMCLEAR leaves GUEST_IA32_PAT=0. Iron 44c56db dumped pat=0x0 after
    // GetAllMtrrs (lastmsr=0x23f): PA0=UC vs MTRR WB RAM. Iron COM2
    // 1a93cb8 proved PAT WB (`pat=0x7010600070406`); remaining ASSERT
    // is NP mid-gap vs MTRR WB. E4 launch.rs writes PAT when SAVE/LOAD
    // PAT is set; guest-UEFI RDMSR 0x277 is also VmcsPat, so the field
    // must be the SDM reset even if LOAD_PAT is not forced.
    vw(GUEST_IA32_PAT, guest_pat)?;
    vw(GUEST_RSP, 0)?;
    vw(GUEST_RIP, GUEST_UEFI_RESET_RIP)?;
    vw(GUEST_RFLAGS, 0x2)?;
    vw(GUEST_ACTIVITY_STATE, 0)?;
    vw(GUEST_INTERRUPTIBILITY_STATE, 0)?;
    vw(GUEST_PENDING_DBG_EXCEPTIONS, 0)?;
    vw(GUEST_IA32_SYSENTER_CS, 0)?;
    vw(GUEST_IA32_SYSENTER_ESP, 0)?;
    vw(GUEST_IA32_SYSENTER_EIP, 0)?;

    vw(HOST_ES_SELECTOR, (es & 0xF8) as u64)?;
    vw(HOST_CS_SELECTOR, (cs & 0xF8) as u64)?;
    vw(HOST_SS_SELECTOR, (ss & 0xF8) as u64)?;
    vw(HOST_DS_SELECTOR, (ds & 0xF8) as u64)?;
    vw(HOST_FS_SELECTOR, (fs & 0xF8) as u64)?;
    vw(HOST_GS_SELECTOR, (gs & 0xF8) as u64)?;
    vw(HOST_TR_SELECTOR, (tr & 0xF8) as u64)?;
    vw(HOST_CR0, host_cr0)?;
    vw(HOST_CR3, host_cr3)?;
    vw(HOST_CR4, host_cr4)?;
    vw(HOST_FS_BASE, fs_base)?;
    vw(HOST_GS_BASE, gs_base)?;
    vw(HOST_TR_BASE, tr_base)?;
    vw(HOST_GDTR_BASE, gdt_base)?;
    vw(HOST_IDTR_BASE, idtr.base)?;
    vw(HOST_IA32_SYSENTER_CS, sysenter_cs as u64)?;
    vw(HOST_IA32_SYSENTER_ESP, sysenter_esp)?;
    vw(HOST_IA32_SYSENTER_EIP, sysenter_eip)?;
    vw(HOST_IA32_EFER, efer)?;
    if exit_ctls & VM_EXIT_LOAD_IA32_PAT != 0 {
        vw(HOST_IA32_PAT, guest_pat)?;
    }
    serial::write_str("boot: guest-UEFI IA32_PAT guest=0x");
    write_hex(guest_pat);
    serial::write_str(" host=0x");
    write_hex(host_pat);
    serial::write_str(" entry=0x");
    write_hex(u64::from(entry_ctls));
    serial::write_byte(b'\n');
    vw(HOST_RSP, host_rsp)?;
    vw(HOST_RIP, host_rip)?;

    if !b23_bind_vmcs(vmcs, host_rip, host_rsp) {
        return Err(LaunchError::VmwriteFailed { field: HOST_RIP });
    }
    let _ = gdt_limit;
    Ok(())
}

#[cfg(target_os = "uefi")]
unsafe fn b23_owner(vmcs: u64) -> (usize, usize) {
    for s in 0..slot::MAX_GUESTS {
        for v in 0..slot::MAX_VCPUS {
            if *SAVED_VMCS.p_at(s, v) == vmcs {
                return (s, v);
            }
        }
    }
    (slot::current(), slot::current_vcpu())
}

/// The VMCS `setup_guest_uefi_vmcs` just programmed is the live `VmcsRegion`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn b23_bind_vmcs(vmcs: u64, host_rip: u64, host_rsp: u64) -> bool {
    if vmcs == 0 {
        return false;
    }
    // SAFETY: `vmcs` is the 4 KiB region `prepare_vmcs_region` just wrote.
    // KANI-TARGET: VMCS revision dword read (outside Proven Core).
    let rev = core::ptr::read_volatile(vmcs as *const u32) & 0x7fff_ffff;
    let (slot_n, vcpu) = b23_owner(vmcs);
    crate::vmx::vmcs::live_bind(slot_n, vcpu, vmcs, rev, host_rip, host_rsp).is_ok()
}

/// Record `[hpa, hpa+bytes)` as this slot's exclusive span. False on overlap.
#[cfg(target_os = "uefi")]
pub(super) fn b23_claim_exclusive(hpa: u64, bytes: u64) -> bool {
    hpa != 0
        && bytes != 0
        && crate::memory::ept::register_hpa_span(
            crate::guest::slot::current() as u8,
            hpa,
            bytes,
            crate::memory::ept::HpaSpanClass::Exclusive,
        )
        .is_ok()
}

/// After Stop dropped this slot, put the retained machine back in the registry.
///
/// The EPT tables are still the ones `build_firmware_alias_ept` and the
/// report-RAM pre-map wrote. Low RAM, flash, this slot's sink and hole-zero
/// pages, the GOP frames, each pre-mapped report-RAM chunk, and each live
/// MMIO scratch page are exclusive.
#[cfg(target_os = "uefi")]
pub(super) fn b23_reregister_retained() -> bool {
    const TWO_M: u64 = 2 * 1024 * 1024;
    let ram = RAM_HPA.load(Ordering::Acquire);
    let flash = FLASH_HPA.load(Ordering::Acquire);
    let flash_len = FLASH_LEN.load(Ordering::Acquire);
    let sink = SINK_HPA.load(Ordering::Acquire);
    let zero = HOLE_ZERO_HPA.load(Ordering::Acquire);
    if ram != 0 && !b23_claim_exclusive(ram, GUEST_UEFI_LOW_RAM_BYTES) {
        return false;
    }
    if flash != 0 && flash_len != 0 && !b23_claim_exclusive(flash, flash_len) {
        return false;
    }
    if sink != 0 && !b23_claim_exclusive(sink, TWO_M) {
        return false;
    }
    if zero != 0 && !b23_claim_exclusive(zero, TWO_M) {
        return false;
    }
    let (h0, h1) = crate::mgmt::fb_console::slot_hpas(crate::guest::slot::current());
    if h0 != 0 && !b23_claim_exclusive(h0, TWO_M) {
        return false;
    }
    if h1 != 0 && !b23_claim_exclusive(h1, TWO_M) {
        return false;
    }
    let above_hpa = ABOVE4G_HPA.load(Ordering::Acquire);
    let above_alloc = ABOVE4G_ALLOC_BYTES.load(Ordering::Acquire);
    if above_hpa != 0 && above_alloc != 0 && !b23_claim_exclusive(above_hpa, above_alloc) {
        return false;
    }
    let pd_pool = ABOVE4G_PD_POOL.load(Ordering::Acquire);
    if pd_pool != 0 && !b23_claim_exclusive(pd_pool, TWO_M) {
        return false;
    }
    for i in 0..REPORT_RAM_ARRAY {
        let hpa = REPORT_RAM_HPA[i].load(Ordering::Acquire);
        let gpa = REPORT_RAM_GPA[i].load(Ordering::Acquire);
        if hpa != 0 && gpa != u64::MAX && !b23_claim_exclusive(hpa, TWO_M) {
            return false;
        }
    }
    for i in 0..GUEST_UEFI_MMIO_SCRATCH_SLOTS {
        let hpa = MMIO_SCRATCH_HPA[i].load(Ordering::Acquire);
        let gpa = MMIO_SCRATCH_GPA[i].load(Ordering::Acquire);
        if hpa != 0 && gpa != u64::MAX && !b23_claim_exclusive(hpa, TWO_M) {
            return false;
        }
    }
    true
}

/// VMLAUNCH / VMRESUME of the current `(slot, vcpu)`.
///
/// False when the VMCS is not bound or the host state is refused. Callers
/// must not execute `VMLAUNCH` / `VMRESUME` after that.
#[cfg(target_os = "uefi")]
pub(super) fn b23_note_enter() -> bool {
    let s = slot::current();
    let v = slot::current_vcpu();
    if crate::vmx::vmcs::live_on_launch(s, v).is_err() {
        serial::write_line_nowait("boot: B23 vmcs launch refused (not bound or bad host)");
        return false;
    }
    crate::sched::vcpu::live_enter(s, v);
    true
}

/// Stop / teardown: drop this slot's VMCS records, vCPUs, and HPA spans.
#[cfg(target_os = "uefi")]
pub(super) fn b23_drop_slot(slot_n: usize) {
    crate::memory::ept::unregister_hpa_slot(slot_n as u8);
    crate::vmx::vmcs::live_drop_slot(slot_n);
    crate::sched::vcpu::live_stop_slot(slot_n);
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_cr0_real() -> u64 {
    let fixed0 = cpu::rdmsr(IA32_VMX_CR0_FIXED0);
    let fixed1 = cpu::rdmsr(IA32_VMX_CR0_FIXED1);
    // Unrestricted guest: PE and PG in FIXED0 are not enforced.
    let mut cr0 = 0x6000_0010u64; // CD | NW | ET
    cr0 |= fixed0 & !0x8000_0001;
    cr0 &= fixed1;
    cr0
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_cr4_real() -> u64 {
    let fixed0 = cpu::rdmsr(IA32_VMX_CR4_FIXED0);
    let fixed1 = cpu::rdmsr(IA32_VMX_CR4_FIXED1);
    fixed0 & fixed1
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn vw(field: u64, value: u64) -> Result<(), LaunchError> {
    ops::vmwrite(field, value).map_err(|_| LaunchError::VmwriteFailed { field })
}

/// HOST_RIP trampoline. The `ExitFrame` is stored before any shared static
/// and before the monitor ticket. The ticket is the same lock as before.
#[cfg(target_os = "uefi")]
#[unsafe(naked)]
pub unsafe extern "C" fn guest_uefi_vmexit_landing() -> ! {
    core::arch::naked_asm!(
        "sub rsp, 384",
        "mov [rsp], rax",
        "mov [rsp + 8], rbx",
        "mov [rsp + 16], rcx",
        "mov [rsp + 24], rdx",
        "mov [rsp + 32], rsi",
        "mov [rsp + 40], rdi",
        "mov [rsp + 48], rbp",
        "mov [rsp + 56], r8",
        "mov [rsp + 64], r9",
        "mov [rsp + 72], r10",
        "mov [rsp + 80], r11",
        "mov [rsp + 88], r12",
        "mov [rsp + 96], r13",
        "mov [rsp + 104], r14",
        "mov [rsp + 112], r15",
        "mov rax, cr4",
        "or rax, {osfxsr}",
        "mov cr4, rax",
        "movdqu [rsp + 128], xmm0",
        "movdqu [rsp + 144], xmm1",
        "movdqu [rsp + 160], xmm2",
        "movdqu [rsp + 176], xmm3",
        "movdqu [rsp + 192], xmm4",
        "movdqu [rsp + 208], xmm5",
        "movdqu [rsp + 224], xmm6",
        "movdqu [rsp + 240], xmm7",
        "movdqu [rsp + 256], xmm8",
        "movdqu [rsp + 272], xmm9",
        "movdqu [rsp + 288], xmm10",
        "movdqu [rsp + 304], xmm11",
        "movdqu [rsp + 320], xmm12",
        "movdqu [rsp + 336], xmm13",
        "movdqu [rsp + 352], xmm14",
        "movdqu [rsp + 368], xmm15",
        // Pre-lock TSC lives in the frame pad. The landing takes no ticket.
        "rdtsc",
        "shl rdx, 32",
        "or rax, rdx",
        "mov [rsp + 120], rax",
        // Win64: arg0 is RCX. HOST_RSP is 16-byte aligned, and `sub rsp, 384`
        // keeps it so. `call` then pushes the return address and enters
        // guest_uefi_vmexit with RSP 8 (mod 16). The 32-byte home space sits
        // below the ExitFrame, so the prologue cannot overwrite gpr[0..3].
        "mov rcx, rsp",
        "sub rsp, 32",
        "call {cont}",
        "ud2",
        osfxsr = const crate::arch::cpu::CR4_OSFXSR,
        cont = sym guest_uefi_vmexit,
    );
}

/// Enter the current vCPU. An AP's first entry is `VMLAUNCH` (ADR-023);
/// every later entry is `VMRESUME`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn enter_guest() -> ! {
    if !b23_note_enter() {
        leave_to_e4();
    }
    let ap_launch = AP_NEEDS_LAUNCH.swap(false, Ordering::AcqRel);
    if ap_launch
        && ops::vmread(SECONDARY_VM_EXEC_CONTROL).unwrap_or(0) & u64::from(SECONDARY_ENABLE_VPID)
            != 0
    {
        invvpid_context(win_vpid_for(slot::current(), slot::current_vcpu()));
    }
    let lock = crate::arch::host_smp::monitor_leave();
    let frame = exit_frame_ptr();
    if ap_launch {
        guest_uefi_vmlaunch(frame, lock)
    } else {
        guest_uefi_vmresume(frame, lock)
    }
}

#[cfg(target_os = "uefi")]
#[unsafe(naked)]
pub(super) unsafe extern "C" fn guest_uefi_vmresume(
    _frame: *const ExitFrame,
    _lock: *const crate::arch::host_smp::GuestTicketLock,
) -> ! {
    core::arch::naked_asm!(
        "sub rsp, 384",
        "xor eax, eax",
        "8:",
        "movdqu xmm0, [rcx + rax]",
        "movdqu [rsp + rax], xmm0",
        "add rax, 16",
        "cmp rax, 384",
        "jb 8b",
        "mov al, byte ptr [rdx + 8]",
        "mov byte ptr [rdx + 9], al",
        "mov byte ptr [rdx + 8], 0xff",
        "lock inc dword ptr [rdx + 4]",
        "mov rax, [rsp]",
        "mov rbx, [rsp + 8]",
        "mov rcx, [rsp + 16]",
        "mov rdx, [rsp + 24]",
        "mov rsi, [rsp + 32]",
        "mov rdi, [rsp + 40]",
        "mov rbp, [rsp + 48]",
        "mov r8, [rsp + 56]",
        "mov r9, [rsp + 64]",
        "mov r10, [rsp + 72]",
        "mov r11, [rsp + 80]",
        "mov r12, [rsp + 88]",
        "mov r13, [rsp + 96]",
        "mov r14, [rsp + 104]",
        "mov r15, [rsp + 112]",
        "movdqu xmm0, [rsp + 128]",
        "movdqu xmm1, [rsp + 144]",
        "movdqu xmm2, [rsp + 160]",
        "movdqu xmm3, [rsp + 176]",
        "movdqu xmm4, [rsp + 192]",
        "movdqu xmm5, [rsp + 208]",
        "movdqu xmm6, [rsp + 224]",
        "movdqu xmm7, [rsp + 240]",
        "movdqu xmm8, [rsp + 256]",
        "movdqu xmm9, [rsp + 272]",
        "movdqu xmm10, [rsp + 288]",
        "movdqu xmm11, [rsp + 304]",
        "movdqu xmm12, [rsp + 320]",
        "movdqu xmm13, [rsp + 336]",
        "movdqu xmm14, [rsp + 352]",
        "movdqu xmm15, [rsp + 368]",
        "vmresume",
        "sub rsp, 40",
        "call {reacquire}",
        "add rsp, 40",
        "jmp {fail}",
        reacquire = sym crate::arch::host_smp::reacquire_after_entry_fail,
        fail = sym guest_uefi_resume_failed,
    )
}

#[cfg(target_os = "uefi")]
pub(super) unsafe extern "C" fn guest_uefi_resume_failed() -> ! {
    let ierr = ops::vmread(VM_INSTRUCTION_ERROR).unwrap_or(0xFFFF);
    serial::write_str_nowait("boot: guest-UEFI VMRESUME failed insn_error=");
    write_dec_nowait(ierr);
    serial::write_byte_nowait(b'\n');
    leave_to_e4();
}

#[cfg(target_os = "uefi")]
#[unsafe(naked)]
pub(super) unsafe extern "C" fn guest_uefi_vmlaunch(
    _frame: *const ExitFrame,
    _lock: *const crate::arch::host_smp::GuestTicketLock,
) -> ! {
    core::arch::naked_asm!(
        "sub rsp, 384",
        "xor eax, eax",
        "8:",
        "movdqu xmm0, [rcx + rax]",
        "movdqu [rsp + rax], xmm0",
        "add rax, 16",
        "cmp rax, 384",
        "jb 8b",
        "mov al, byte ptr [rdx + 8]",
        "mov byte ptr [rdx + 9], al",
        "mov byte ptr [rdx + 8], 0xff",
        "lock inc dword ptr [rdx + 4]",
        "mov rax, [rsp]",
        "mov rbx, [rsp + 8]",
        "mov rcx, [rsp + 16]",
        "mov rdx, [rsp + 24]",
        "mov rsi, [rsp + 32]",
        "mov rdi, [rsp + 40]",
        "mov rbp, [rsp + 48]",
        "mov r8, [rsp + 56]",
        "mov r9, [rsp + 64]",
        "mov r10, [rsp + 72]",
        "mov r11, [rsp + 80]",
        "mov r12, [rsp + 88]",
        "mov r13, [rsp + 96]",
        "mov r14, [rsp + 104]",
        "mov r15, [rsp + 112]",
        "movdqu xmm0, [rsp + 128]",
        "movdqu xmm1, [rsp + 144]",
        "movdqu xmm2, [rsp + 160]",
        "movdqu xmm3, [rsp + 176]",
        "movdqu xmm4, [rsp + 192]",
        "movdqu xmm5, [rsp + 208]",
        "movdqu xmm6, [rsp + 224]",
        "movdqu xmm7, [rsp + 240]",
        "movdqu xmm8, [rsp + 256]",
        "movdqu xmm9, [rsp + 272]",
        "movdqu xmm10, [rsp + 288]",
        "movdqu xmm11, [rsp + 304]",
        "movdqu xmm12, [rsp + 320]",
        "movdqu xmm13, [rsp + 336]",
        "movdqu xmm14, [rsp + 352]",
        "movdqu xmm15, [rsp + 368]",
        "vmlaunch",
        "sub rsp, 40",
        "call {reacquire}",
        "add rsp, 40",
        "jmp {fail}",
        reacquire = sym crate::arch::host_smp::reacquire_after_entry_fail,
        fail = sym guest_uefi_launch_failed,
    )
}

#[cfg(target_os = "uefi")]
pub(super) unsafe extern "C" fn guest_uefi_launch_failed() -> ! {
    let ierr = ops::vmread(VM_INSTRUCTION_ERROR).unwrap_or(0xFFFF);
    serial::write_str_nowait("boot: B7 vcpu ");
    write_dec_nowait(slot::current_vcpu() as u64);
    serial::write_str_nowait(" VMLAUNCH failed insn_error=");
    write_dec_nowait(ierr);
    serial::write_byte_nowait(b'\n');
    leave_to_e4();
}

/// Zeroed AP VMCS pages and two scratch pages, or nothing when the pool
/// cannot hold them. A short pool leaves the slot at one vCPU.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn store_ap_vmcs_pages(slot_n: usize, mut next: impl FnMut() -> Option<u64>) {
    let n = slot::MAX_VCPUS - 1 + 2;
    let mut pages = [0u64; slot::MAX_VCPUS - 1 + 2];
    for p in pages.iter_mut().take(n) {
        let Some(pa) = next() else {
            return;
        };
        // SAFETY: `pa` is a fresh 4 KiB frame from the caller's pool.
        // KANI-TARGET: AP VMCS page zero (outside Proven Core).
        core::ptr::write_bytes(pa as *mut u8, 0, 4096);
        *p = pa;
    }
    for v in 1..slot::MAX_VCPUS {
        // SAFETY: the bank entry is this slot's AP VMCS word.
        // KANI-TARGET: AP VMCS word store (outside Proven Core).
        *SAVED_VMCS.p_at(slot_n, v) = pages[v - 1];
    }
    // SAFETY: scratch belongs to this slot; the guest is not running it.
    // KANI-TARGET: AP scratch pages (outside Proven Core).
    let scratch = AP_SCRATCH.p_of(slot_n);
    (*scratch)[0] = pages[slot::MAX_VCPUS - 1];
    (*scratch)[1] = pages[slot::MAX_VCPUS];
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn apply_profile_for_start() {
    // ADR-029 §3.1: first boot, Start and guest reboot all pass here.
    crate::devices::ide_cdrom::clear_tools(slot::current());
    crate::mgmt::guest_tools::arm_for_launch();
    let ram = crate::mgmt::guest_cpu::armed_ram_mib();
    crate::vmx::guest_uefi::GUEST_RAM_BYTES.store(u64::from(ram) * 1024 * 1024, Ordering::Release);
    if crate::mgmt::guest_cpu::armed_windows() {
        crate::devices::guest_hyperv::enable();
        crate::devices::guest_nvme::enable();
        crate::devices::guest_e1000e::enable();
        // SAFETY: Windows start owns this slot's EPT. A reused slot may have
        // sink-mapped the 2 MiB pages around the NVMe / e1000e BARs.
        ept_trap_programmed_virtio_bars();
        if crate::mgmt::iso_library::present_as_cd() {
            let _ = crate::devices::ide_cdrom::present_library();
        } else if crate::mgmt::guest_tools::slot_mounted() {
            let _ = crate::devices::ide_cdrom::present_tools();
        }
    } else {
        crate::devices::guest_hyperv::reset();
        crate::devices::guest_nvme::reset();
        crate::devices::guest_e1000e::reset();
    }
    crate::devices::guest_virtio_blk::sync_tools_iso();
}

/// B17: arm this slot's pin policy once its RAM is known.
#[cfg(target_os = "uefi")]
pub(super) fn arm_pin_for_start() {
    let s = slot::current();
    let above = ABOVE4G_HPA.load(Ordering::Acquire);
    let above_pages = (ABOVE4G_BYTES.load(Ordering::Acquire) >> 21).min(8192);
    let samples = (0..REPORT_RAM_ARRAY)
        .map(|i| REPORT_RAM_HPA[i].load(Ordering::Acquire))
        .chain((0..above_pages).filter(|_| above != 0).map(|i| above + (i << 21)));
    let hpa = crate::mgmt::guest_pin::dominant_ram_hpa(samples, RAM_HPA.load(Ordering::Acquire));
    crate::arch::host_smp::reset_held_note(s);
    crate::mgmt::guest_pin::arm_for_launch(s, hpa);
}

pub fn reset_limit(windows: bool) -> u32 {
    if windows {
        8
    } else {
        RAYNU_F_RESET_MAX
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn apply_vcpus_for_start() {
    let s = slot::current();
    let want = crate::boot::raynu_f_flag::lab_vcpus().max(crate::mgmt::guest_cpu::armed()) as usize;
    let mut n = want.clamp(1, slot::MAX_VCPUS);
    let cap = crate::mgmt::guest_cpu::cpu_max() as usize;
    if n > cap {
        if (crate::boot::raynu_f_flag::lab_vcpus() as usize) > cap {
            serial::write_str_nowait("boot: B21 guest slot ");
            write_dec_nowait(s as u64);
            serial::write_str_nowait(" asked for ");
            write_dec_nowait(want as u64);
            serial::write_str_nowait(" vCPUs; ");
            write_dec_nowait(cap as u64);
            serial::write_line_nowait(" host cores online");
        }
        n = cap.max(1);
    }
    let pages_ok = (1..n).all(|v| unsafe { *SAVED_VMCS.p_at(s, v) != 0 });
    if n > 1 && (!guest_sched::can_share() || !pages_ok) {
        n = 1;
    }
    slot::set_vcpus(n);
    if n > 1 {
        serial::write_str_nowait("boot: B7 guest slot ");
        write_dec_nowait(s as u64);
        serial::write_str_nowait(" vcpus=");
        write_dec_nowait(n as u64);
        if crate::arch::host_smp::cores_online() > 1 {
            serial::write_line_nowait(
                " (vCPUs are placed on host cores as they start; ADR-024; not ISO-INSTALL-OK)",
            );
        } else {
            serial::write_line_nowait(
                " (vCPUs share one host core; ADR-023; not ISO-INSTALL-OK)",
            );
        }
    }
}

/// Drop every AP back to off and make the BSP VMCS current.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn smp_collapse() {
    if !crate::arch::host_smp::assert_core0("smp_collapse") {
        return;
    }
    let s = slot::current();
    if slot::vcpus() == 1 && slot::current_vcpu() == 0 {
        return;
    }
    let mut homes = [0usize; slot::MAX_VCPUS];
    let mut n_homes = 0usize;
    for v in 1..slot::MAX_VCPUS {
        let home = crate::arch::host_smp::assigned(slot::unit(s, v));
        if home != 0 && !homes[..n_homes].contains(&home) {
            homes[n_homes] = home;
            n_homes += 1;
        }
    }
    if n_homes > 0 {
        recall_cores(&homes[..n_homes]);
    }
    for v in 1..slot::MAX_VCPUS {
        if AP_STATE.at(s, v).load(Ordering::Acquire) != AP_OFF {
            let vmcs = *SAVED_VMCS.p_at(s, v);
            if vmcs != 0 {
                let _ = ops::vmclear(vmcs);
                crate::vmx::vmcs::live_on_vmclear(s, v);
            }
            AP_STATE.at(s, v).store(AP_OFF, Ordering::Release);
            crate::arch::host_smp::assign_unit(slot::unit(s, v), 0);
            AP_NEEDS_LAUNCH.at(s, v).store(false, Ordering::Release);
            AP_SAW_EXIT.at(s, v).store(false, Ordering::Release);
            AP_SAW_LONG.at(s, v).store(false, Ordering::Release);
        }
    }
    slot::clear_aps(s);
    if slot::current_vcpu() != 0 {
        slot::set_current_vcpu(0);
        let bsp = *SAVED_VMCS.p();
        if bsp != 0 && ops::vmptrld(bsp).is_err() {
            serial::write_line_nowait(
                "boot: B7 collapse VMPTRLD refused the BSP VMCS (ADR-023; not ISO-INSTALL-OK)",
            );
        }
    }
}

/// A non-zero core cannot stop or reset the guest. It posts that slot's
/// [`host_smp::post_home_req`] and parks. Core 0 switches to the slot first.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn hand_back_to_core0(reset: bool) -> ! {
    let req = if reset {
        crate::arch::host_smp::REQ_RESET
    } else {
        crate::arch::host_smp::REQ_LEAVE
    };
    crate::arch::host_smp::post_home_req(slot::current(), req);
    remote_recall_and_park(false)
}

/// VMCLEAR the VMCS this core loaded, then sleep until core 0 hands it a unit.
///
/// `already_saved` is set when the caller ran `switch_out` (halt-pause).
/// A recall from an exit, and Service, still have the guest image only in
/// the exit stub, so it is copied into the slot context before VMCLEAR.
#[cfg(target_os = "uefi")]
pub unsafe fn remote_recall_and_park(already_saved: bool) -> ! {
    let core = crate::arch::host_smp::this_core();
    if crate::arch::host_smp::take_loaded(core) {
        let u = slot::unit(slot::current(), slot::current_vcpu());
        if guest_sched::save_context_before_clear(already_saved) {
            guest_sched::switch_out(u, false, cpu::rdtsc());
        }
        let vmcs = slot_vmcs();
        if vmcs != 0 {
            let _ = ops::vmclear(vmcs);
            crate::vmx::vmcs::live_on_vmclear(slot::current(), slot::current_vcpu());
        }
        crate::arch::host_smp::set_home(u, crate::arch::host_smp::NO_CORE);
        crate::arch::host_smp::assign_unit(u, 0);
    }
    crate::arch::host_smp::finish_recall(core);
    crate::arch::host_smp::release_held_if_any();
    loop {
        crate::arch::host_smp::wait_mailbox(core);
        if crate::arch::host_smp::recall_waiting(core) {
            crate::arch::host_smp::finish_recall(core);
            continue;
        }
        let _ = guest_sched::launch_on_core(core);
    }
}

/// The mailbox woke this core. The caller does not hold the monitor.
#[cfg(target_os = "uefi")]
pub unsafe fn on_ap_wake(core: usize) {
    if !crate::arch::host_smp::remote_placed()
        && !crate::arch::host_smp::recall_waiting(core)
    {
        return;
    }
    let _ = guest_sched::launch_on_core(core);
}

/// Point the current VMCS at this core's host stack.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn bind_host_rsp() -> bool {
    let core = crate::arch::host_smp::this_core();
    // A VMCS that last ran on another core still names that core's stack.
    // Core 0 included: `leave_hardware` compares `HOST_RSP` with
    // `stack_top_of(0)` and spins on `wrong host stack` when they differ.
    let top = crate::arch::host_smp::stack_top_of(core);
    if top == 0 {
        return true;
    }
    if ops::vmwrite(HOST_RSP, top).is_err() {
        return false;
    }
    crate::vmx::vmcs::live_set_host_rsp(slot::current(), slot::current_vcpu(), top).is_ok()
}

/// LAPIC deadline or halt slice expired. Kept beside [`ap_halt_pause`] so
/// the halt body stays inside the scheduler source window.
#[cfg(target_os = "uefi")]
fn ap_halt_timed_out(pause: bool, deadline: Option<u64>, start: u64, slice: u64) -> bool {
    (pause && deadline.is_some_and(|d| cpu::rdtsc() >= d))
        || cpu::rdtsc().wrapping_sub(start) >= slice
}

/// Peek `WAKE` before the atomic take. An idle AP must not `lock and`
/// `WAKE[s]` on every spin. Kept beside [`ap_halt_pause`] so the halt
/// body stays inside the scheduler source window.
#[cfg(target_os = "uefi")]
fn ap_halt_wake_ready(s: usize, v: usize) -> bool {
    slot::wake_vcpu_pending(s, v) && slot::take_wake_vcpu(s, v)
}

/// B18: one 2 ms slice of a CPU-cap hold, outside the lock.
#[cfg(target_os = "uefi")]
unsafe fn ap_quota_wait(core: usize, unit: usize) {
    yield_guest_until(None, || {
        guest_sched::quota_ap_wait(core, unit);
        true
    });
}

/// Inject for a unit a CPU cap held. An event already in the entry field
/// was queued before the hold and must not be overwritten.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn inject_after_quota_hold() {
    if ops::vmread(VM_ENTRY_INTERRUPTION_INFO).unwrap_or(0) & (1 << 31) == 0 {
        try_inject_guest_irq();
    }
}

/// A halted vCPU's core waits outside the monitor, then enters it again.
#[cfg(target_os = "uefi")]
pub unsafe fn ap_halt_pause(core: usize, unit: usize) -> ! {
    let hz = crate::boot::raynu_f_flag::tsc_hz().max(1_000_000);
    let slice = hz / 5_000;
    let start = cpu::rdtsc();
    let s = slot::unit_slot(unit);
    let v = slot::unit_vcpu(unit);
    let lapic_deadline = crate::devices::lapic_virt::next_deadline_tsc();
    let stimer_deadline = crate::devices::guest_hyperv::next_stimer_deadline_tsc_for(s, v, start);
    let deadline = min_deadline(lapic_deadline, stimer_deadline);
    let pause = !crate::arch::host_smp::mwait_allowed(true, deadline);
    yield_guest_until(None, || {
        crate::arch::host_smp::recall_waiting(core)
            || crate::mgmt::guest_pause::frozen(s)
            || ap_halt_wake_ready(s, v)
            || crate::devices::guest_nvme::has_completed_inflight(s)
            || crate::devices::guest_virtio_blk::has_completed_inflight(s)
            || crate::mgmt::guest_quota::disk_wake(s)
            || ap_halt_timed_out(pause, deadline, start, slice)
    });
    slot::set_current(s);
    slot::set_current_vcpu(v);
    if crate::arch::host_smp::recall_waiting(core) {
        remote_recall_and_park(true);
    }
    if crate::mgmt::guest_pause::pause_pending(s) {
        crate::arch::host_smp::post_home_req(s, crate::arch::host_smp::REQ_PAUSE);
        remote_recall_and_park(true);
    }
    // B18: wait out a CPU cap here. Reloading the context every slice
    // would cost an XRSTOR, an IBPB, and an XSAVE each time.
    while guest_sched::ap_quota_still_held(core, unit) {
        ap_quota_wait(core, unit);
        slot::set_current(s);
        slot::set_current_vcpu(v);
        if crate::arch::host_smp::recall_waiting(core) {
            remote_recall_and_park(true);
        }
        if crate::mgmt::guest_pause::pause_pending(s) {
            crate::arch::host_smp::post_home_req(s, crate::arch::host_smp::REQ_PAUSE);
            remote_recall_and_park(true);
        }
    }
    if lapic_deadline.is_some_and(|d| cpu::rdtsc() >= d) {
        LAPIC_WAKE_PACE.store(true, Ordering::Release);
    }
    crate::sched::vcpu::live_halt(slot::unit_slot(unit), slot::unit_vcpu(unit));
    guest_sched::reenter(unit)
}

/// Core 0 idle HLT park after OS handoff (ADR-028 P1-A).
///
/// Host `RFLAGS.IF` is 0. This loop uses `PAUSE` only: never host `HLT`,
/// never `MWAIT`. `GuestLock[slot]` is released so a sibling AP of the
/// same guest does not spin on that lock while vCPU 0 is idle.
///
/// The unit is saved once. Host control is serviced with the lock still
/// dropped, the same way [`pause_core0_idle`] does. The park slice is
/// `min(LAPIC deadline, 1 ms)`. SPA and wire staging run every ~50 µs.
/// Re-entry happens only when an interrupt was injected, an interrupt
/// window is armed, or the 50 ms heartbeat is due.
#[cfg(target_os = "uefi")]
pub unsafe fn core0_halt_pause(unit: usize) -> ! {
    let s = slot::unit_slot(unit);
    let v = slot::unit_vcpu(unit);
    let hz = crate::boot::raynu_f_flag::tsc_hz().max(1_000_000);
    let slice = hz / 1_000;
    let heartbeat = hz / 20;
    let pace = hz / 20_000;
    guest_sched::switch_out(unit, !guest_sched::is_quota_held(unit), cpu::rdtsc());
    if let Some(held) = crate::arch::host_smp::held_slot(0) {
        crate::arch::host_smp::release_guest(held);
    }
    let park_start = cpu::rdtsc();
    loop {
        let start = cpu::rdtsc();
        let lapic_deadline = crate::devices::lapic_virt::next_deadline_tsc_at(s, v);
        let stimer_deadline =
            crate::devices::guest_hyperv::next_stimer_deadline_tsc_for(s, v, start);
        let deadline = min_deadline(lapic_deadline, stimer_deadline);
        let mut last_pace = start;
        loop {
            let now = cpu::rdtsc();
            if now.wrapping_sub(last_pace) >= pace {
                crate::mgmt::maybe_tick_standing_spa();
                crate::devices::guest_virtio_net::poll_wire_to_staging();
                last_pace = now;
            }
            let _ = serial::drain_guest_tx(4);
            crate::arch::host_smp::note_core0_exit(0, 0);
            crate::arch::host_smp::note_exit_phase(2);
            guest_sched::beat_if_due(now);
            if core0_halt_wake(s, v, deadline, start, slice, now) {
                break;
            }
            core::hint::spin_loop();
        }
        guest_sched::quota_park_pace(unit, start, pace, slice);
        // Unit is already saved and GuestLock[s] is still dropped.
        core0_service_parked_control(unit);
        crate::arch::host_smp::acquire_guest(s);
        slot::set_current(s);
        slot::set_current_vcpu(v);
        // SAFETY: this core's pending INVEPT bit. The guest is not loaded.
        unsafe { crate::arch::host_smp::take_pending_invept() };
        // Cross-slot freeze/resume VMCLEARs on core 0. Reload this unit
        // before any VMREAD/VMWRITE in the inject path.
        let vmcs = slot_vmcs();
        if vmcs != 0 {
            let _ = ops::vmptrld(vmcs);
        }
        let _ = slot::take_wake_vcpu(s, v);
        b4_service();
        crate::devices::guest_virtio_net::poll_rx(guest_uefi_gpa_to_hpa);
        let _ = crate::devices::lapic_virt::poll_timer_expiry();
        let _ = crate::devices::guest_hyperv::poll_stimer_expiry();
        crate::devices::guest_platform::poll_hpet_timers();
        if crate::devices::guest_platform::poll_rtc_timer() {
            b13d9_note_win_rtc_irq();
        }
        if lapic_deadline.is_some_and(|d| cpu::rdtsc() >= d) {
            LAPIC_WAKE_PACE.store(true, Ordering::Release);
        }
        // B18: a unit held by a CPU cap stays parked until its window ends.
        let hold = guest_sched::quota_hold_step(unit);
        if hold == guest_sched::Hold::Wait {
            crate::arch::host_smp::release_guest(s);
            continue;
        }
        if hold == guest_sched::Hold::Release {
            inject_after_quota_hold();
        } else {
            try_inject_guest_irq();
        }
        let injected = ops::vmread(VM_ENTRY_INTERRUPTION_INFO).unwrap_or(0) & (1 << 31) != 0
            || vid_irq_deliverable_now();
        let primary = ops::vmread(PRIMARY_PROC_BASED_VM_EXEC_CONTROL).unwrap_or(0) as u32;
        let intr_window_armed = primary & CPU_BASED_INTERRUPT_WINDOW_EXITING != 0;
        let heartbeat_due = cpu::rdtsc().wrapping_sub(park_start) >= heartbeat
            || hold == guest_sched::Hold::Release;
        if injected || intr_window_armed || heartbeat_due {
            crate::sched::vcpu::live_halt(s, v);
            if !guest_sched::switch_in(unit, cpu::rdtsc()) {
                crate::arch::host_smp::release_guest(s);
                leave_to_e4();
            }
            clamp_firmware_preempt();
            enter_guest();
        }
        // Nothing deliverable. Drop the lock and park again.
        crate::arch::host_smp::release_guest(s);
    }
}

/// Host control while `unit` is saved and `GuestLock` is dropped.
/// Mirrors [`pause_core0_idle`]. The unit was saved once; this path does
/// not save it again.
#[cfg(target_os = "uefi")]
unsafe fn core0_service_parked_control(unit: usize) {
    let park_s = slot::unit_slot(unit);
    let park_v = slot::unit_vcpu(unit);
    if let Some((s, req)) = crate::arch::host_smp::take_home_req() {
        if req == crate::arch::host_smp::REQ_PAUSE {
            if crate::mgmt::guest_pause::pause_pending(s) {
                crate::arch::host_smp::acquire_guest(s);
                freeze_paused_slot(s, true);
                if s == park_s {
                    enter_runnable_or_pause_idle();
                }
                crate::arch::host_smp::release_guest(s);
            }
        } else if req == crate::arch::host_smp::REQ_RESET || req == crate::arch::host_smp::REQ_LEAVE
        {
            if s != park_s {
                core0_reload_and_offload(unit, true);
            }
            // Recall/adopt with no GuestLock held (ADR-024).
            let v = crate::arch::host_smp::home_unit_for(s);
            crate::arch::host_smp::acquire_guest(s);
            slot::set_current(s);
            slot::set_current_vcpu(v);
            let on = guest_sched::switch_in(slot::unit(s, v), cpu::rdtsc());
            if !on {
                leave_to_e4();
            }
            if req == crate::arch::host_smp::REQ_RESET {
                raynu_f_reset_relaunch(crate::devices::guest_platform::ResetSrc::Acpi);
            }
            serial::set_linux_earlycon_share(false);
            serial::set_linux_high_half(false);
            raynu_f_stop("home-leave");
        }
        // REQ_SERVICE: leave the request consumed and resume the parked slot below.
    }
    if crate::mgmt::guest_pause::pause_pending(park_s) {
        crate::arch::host_smp::acquire_guest(park_s);
        freeze_paused_slot(park_s, true);
        enter_runnable_or_pause_idle();
    }
    let mut resumed_other = false;
    let mut resumed_park = false;
    for t in 0..slot::MAX_GUESTS {
        if crate::mgmt::guest_pause::resume_pending(t) {
            crate::arch::host_smp::acquire_guest(t);
            let resumed = resume_paused_slot(t);
            crate::arch::host_smp::release_guest(t);
            if resumed {
                slot::wake_vcpu(t, 0);
                if t == park_s {
                    resumed_park = true;
                } else {
                    resumed_other = true;
                }
            }
        }
    }
    if resumed_other {
        core0_reload_and_offload(unit, false);
    }
    if resumed_park {
        crate::arch::host_smp::acquire_guest(park_s);
        slot::set_current(park_s);
        slot::set_current_vcpu(0);
        if guest_sched::switch_in(slot::unit(park_s, 0), cpu::rdtsc()) {
            enter_guest();
        }
        crate::arch::host_smp::release_guest(park_s);
    }
    for t in 0..slot::MAX_GUESTS {
        if !slot::is_on(t)
            || !(t == park_s || crate::mgmt::guest_pause::frozen(t))
            || !slot::with_slot(t, crate::mgmt::perc_boot_choice::stop_pending)
        {
            continue;
        }
        if !crate::mgmt::guest_pause::frozen(t)
            && crate::arch::host_smp::assigned(slot::unit(t, 0)) != 0
        {
            let _ = crate::arch::host_smp::home_unit_for(t);
        }
        crate::arch::host_smp::acquire_guest(t);
        slot::set_current(t);
        slot::set_current_vcpu(0);
        let vmcs = *SAVED_VMCS.p_at(t, 0);
        if vmcs != 0 {
            let _ = ops::vmptrld(vmcs);
        }
        crate::mgmt::guest_pause::note_stopped(t);
        let _ = slot::with_slot(t, crate::mgmt::perc_boot_choice::take_guest_stop);
        raynu_f_stop("spa-stop");
    }
    if guest_sched::start_waiting() {
        core0_reload_and_offload(unit, true);
        guest_sched::start_pending_from_idle();
        slot::set_current(park_s);
        slot::set_current_vcpu(park_v);
    }
    for u in 0..slot::MAX_UNITS {
        if u == unit || crate::arch::host_smp::assigned(u) != 0 {
            continue;
        }
        let ts = slot::unit_slot(u);
        let tv = slot::unit_vcpu(u);
        if !slot::is_on(ts)
            || !slot::vcpu_up(ts, tv)
            || crate::mgmt::guest_pause::frozen(ts)
            || !guest_sched::quota_allows(u)
            || !(slot::wake_vcpu_pending(ts, tv)
                || crate::devices::guest_virtio_net::staging_has_frames(ts)
                || !guest_sched::is_halted(u))
        {
            continue;
        }
        if crate::arch::host_smp::held_slot(0) != Some(ts) {
            if let Some(h) = crate::arch::host_smp::held_slot(0) {
                crate::arch::host_smp::release_guest(h);
            }
            crate::arch::host_smp::acquire_guest(ts);
        }
        slot::set_current(ts);
        slot::set_current_vcpu(tv);
        if guest_sched::switch_in(u, cpu::rdtsc()) {
            enter_guest();
        }
        crate::arch::host_smp::release_guest(ts);
        break;
    }
    // Start or a resumed sibling may have moved `unit` onto an AP. Core 0
    // must not VMPTRLD that unit again (ADR-024 I1/I2).
    if crate::arch::host_smp::assigned(unit) != 0 {
        if slot::is_on(park_s) && !crate::mgmt::guest_pause::frozen(park_s) {
            let v = crate::arch::host_smp::home_unit_for(park_s);
            crate::arch::host_smp::acquire_guest(park_s);
            slot::set_current(park_s);
            slot::set_current_vcpu(v);
            if guest_sched::switch_in(slot::unit(park_s, v), cpu::rdtsc()) {
                enter_guest();
            }
            leave_to_e4();
        }
        enter_runnable_or_pause_idle();
    }
}

/// Reload the parked unit's VMCS and move it off core 0 when a free core
/// exists. `for_start` counts the guest core 0 is about to build.
#[cfg(target_os = "uefi")]
unsafe fn core0_reload_and_offload(unit: usize, for_start: bool) {
    if crate::arch::host_smp::assigned(unit) != 0 {
        return;
    }
    let park_s = slot::unit_slot(unit);
    let park_v = slot::unit_vcpu(unit);
    crate::arch::host_smp::acquire_guest(park_s);
    slot::set_current(park_s);
    slot::set_current_vcpu(park_v);
    let vmcs = slot_vmcs();
    if vmcs != 0 {
        let _ = ops::vmptrld(vmcs);
    }
    if for_start {
        crate::arch::host_smp::offload_for_start(unit);
    } else {
        crate::arch::host_smp::offload(unit);
    }
    crate::arch::host_smp::release_guest(park_s);
}

/// Immediate wake conditions for [`core0_halt_pause`]. Peek only.
/// Raw IRR is not a wake: a TPR-masked vector would spin. Injectors post
/// `wake_vcpu`. Host COM1 is left to the 1 ms slice and paced RX poll.
#[cfg(target_os = "uefi")]
fn core0_halt_wake(
    s: usize,
    v: usize,
    deadline: Option<u64>,
    start: u64,
    slice: u64,
    now: u64,
) -> bool {
    if crate::arch::host_smp::home_req_pending_any() || guest_sched::start_waiting() {
        return true;
    }
    if crate::mgmt::guest_pause::pause_pending(s) {
        return true;
    }
    for t in 0..slot::MAX_GUESTS {
        if crate::mgmt::guest_pause::resume_pending(t) {
            return true;
        }
        if slot::is_on(t)
            && (t == s || crate::mgmt::guest_pause::frozen(t))
            && slot::with_slot(t, crate::mgmt::perc_boot_choice::stop_pending)
        {
            return true;
        }
    }
    if slot::wake_vcpu_pending(s, v) {
        return true;
    }
    if crate::devices::guest_nvme::has_completed_inflight(s)
        || crate::devices::guest_virtio_blk::has_completed_inflight(s)
        || crate::mgmt::guest_quota::disk_wake(s)
    {
        return true;
    }
    for u in 0..slot::MAX_UNITS {
        if u == slot::unit(s, v) || crate::arch::host_smp::assigned(u) != 0 {
            continue;
        }
        let ts = slot::unit_slot(u);
        let tv = slot::unit_vcpu(u);
        if slot::is_on(ts)
            && slot::vcpu_up(ts, tv)
            && !crate::mgmt::guest_pause::frozen(ts)
            && guest_sched::quota_allows(u)
            && (slot::wake_vcpu_pending(ts, tv)
                || crate::devices::guest_virtio_net::staging_has_frames(ts)
                || !guest_sched::is_halted(u))
        {
            return true;
        }
    }
    if crate::devices::guest_virtio_net::staging_has_frames(s)
        || crate::devices::guest_virtio_net::carrier_dirty_pending(s)
        || crate::devices::guest_e1000e::carrier_dirty_pending(s)
    {
        return true;
    }
    if deadline.is_some_and(|d| now >= d) {
        return true;
    }
    now.wrapping_sub(start) >= slice
}

/// Drop `GuestLock` until `done()`, then take the same slot back.
///
/// # Safety
/// Caller is on the exit path. A held slot is released for the wait.
#[cfg(target_os = "uefi")]
pub unsafe fn yield_guest_until(wait_core: Option<usize>, done: impl FnMut() -> bool) {
    crate::arch::host_smp::yield_guest_until(wait_core, done);
}

/// Wait until each core has VMCLEARed the VMCS it holds. Restores the
/// register image and the current slot around the wait.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn recall_cores(homes: &[usize]) {
    let _life = crate::arch::host_smp::LifecycleGuard::enter(slot::current());
    for &home in homes {
        if home == 0 || home == crate::arch::host_smp::this_core() {
            continue;
        }
        crate::arch::host_smp::request_recall(home);
        yield_guest_until(Some(home), || crate::arch::host_smp::recall_finished(home));
    }
}

/// Home a vCPU that just came up. vCPU 0 stays on core 0. A later vCPU is
/// VMCLEARed here and launched by the core [`place_vcpu`] chose.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn place_running_vcpu(s: usize, v: usize, vmcs: u64) {
    let u = slot::unit(s, v);
    let online = crate::arch::host_smp::cores_online();
    if v == 0 || online <= 1 {
        crate::arch::host_smp::assign_unit(u, 0);
        return;
    }
    let mut loads = [0u8; crate::arch::host_smp::MAX_CORES];
    for s2 in 0..slot::MAX_GUESTS {
        if !slot::is_on(s2) || crate::mgmt::guest_pause::frozen(s2) {
            continue;
        }
        for v2 in 0..slot::MAX_VCPUS {
            if s2 == s && v2 == v {
                continue;
            }
            if !slot::vcpu_up(s2, v2) {
                continue;
            }
            let c = crate::arch::host_smp::assigned(slot::unit(s2, v2));
            if c < loads.len() {
                loads[c] = loads[c].saturating_add(1);
            }
        }
    }
    let core = crate::arch::host_smp::ap_core_for(s, v, &loads, online);
    if core == 0 || ops::vmclear(vmcs).is_err() {
        crate::arch::host_smp::assign_unit(u, 0);
        if core != 0 {
            serial::write_line_nowait(
                "boot: B21 VMCLEAR refused the vCPU; it stays on core 0 (ADR-024; not ISO-INSTALL-OK)",
            );
        }
        return;
    }
    crate::vmx::vmcs::live_on_vmclear(s, v);
    crate::arch::host_smp::assign_unit(u, core);
    crate::arch::host_smp::poke_core(core);
    serial::write_str_nowait("boot: B21 vcpu ");
    write_dec_nowait(v as u64);
    serial::write_str_nowait(" on host core ");
    write_dec_nowait(core as u64);
    serial::write_line_nowait(" (ADR-024; not ISO-INSTALL-OK)");
    crate::arch::host_smp::emit_place(s, v, core);
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn ap_init(v: usize) {
    if !crate::arch::host_smp::assert_core0("ap_init") {
        return;
    }
    let s = slot::current();
    let home = crate::arch::host_smp::assigned(slot::unit(s, v));
    if home != 0 {
        recall_cores(&[home]);
    }
    if AP_STATE.at(s, v).load(Ordering::Acquire) == AP_RUNNING {
        slot::set_vcpu_up(s, v, false);
        let vmcs = *SAVED_VMCS.p_at(s, v);
        if vmcs != 0 {
            let _ = ops::vmclear(vmcs);
            crate::vmx::vmcs::live_on_vmclear(s, v);
        }
    }
    AP_STATE.at(s, v).store(ap_state_step(AP_STATE.at(s, v).load(Ordering::Acquire), true, false), Ordering::Release);
    serial::write_str_nowait("boot: B7 vcpu ");
    write_dec_nowait(v as u64);
    serial::write_line_nowait(" init");
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn ap_fail(sender: u64, v: usize) {
    if sender != 0 {
        let _ = ops::vmptrld(sender);
    }
    AP_STATE.at(slot::current(), v).store(AP_OFF, Ordering::Release);
    serial::write_str_nowait("boot: B7 vcpu ");
    write_dec_nowait(v as u64);
    serial::write_line_nowait(" start failed (ADR-023; not ISO-INSTALL-OK)");
}
