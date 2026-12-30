#[allow(unused_imports)]
use super::*;

/// Remember the E4 SHELL continuation (original UEFI stack).
pub unsafe fn arm_e4_resume(
    alloc: *mut FrameAllocator,
    life: *mut crate::vmx::lifecycle::VmxLifecycle,
    resume: extern "C" fn() -> !,
) {
    let _ept = crate::memory::ept::with_ept_alloc(|| unsafe {
        E4_ALLOC = alloc;
    });
    E4_LIFE = life;
    E4_RESUME = resume as usize as u64;
    let mut rsp: u64;
    core::arch::asm!("mov {rsp}, rsp", rsp = out(reg) rsp);
    E4_RSP = rsp;
}

pub fn e4_alloc() -> *mut FrameAllocator {
    crate::memory::ept::with_ept_alloc(|| unsafe { E4_ALLOC })
}

/// Run `f` on the boot `FrameAllocator` while `EptAllocLock` is held.
/// The lock drops when `f` returns, before a caller registers the HPA.
pub fn with_e4_alloc<R>(f: impl FnOnce(&mut FrameAllocator) -> R) -> Option<R> {
    crate::memory::ept::with_ept_alloc(|| {
        let alloc = unsafe { E4_ALLOC };
        if alloc.is_null() {
            None
        } else {
            Some(f(unsafe { &mut *alloc }))
        }
    })
}

pub fn e4_life() -> *mut crate::vmx::lifecycle::VmxLifecycle {
    unsafe { E4_LIFE }
}

// ── Guest slots built after boot (ADR-022) ──────────────────────────────
//
// Slot 0's machine is built once by `launch_uefi`. Every other slot gets
// the same machine here, from leftover DRAM, the first time it is started.
// The scheduler ([`guest_sched`]) is the only caller of the hooks below.

/// GPRs of the guest whose exit is being handled, in the trampoline's
/// order (RAX RBX RCX RDX RSI RDI RBP R8–R15).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn saved_gprs() -> [u64; 15] {
    [
        *fgpr(0), *fgpr(1), *fgpr(2), *fgpr(3), *fgpr(4), *fgpr(5), *fgpr(6), *fgpr(7),
        *fgpr(8), *fgpr(9), *fgpr(10), *fgpr(11), *fgpr(12), *fgpr(13), *fgpr(14),
    ]
}

/// Load the GPRs the resume trampoline hands to the next guest.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn load_saved_gprs(g: &[u64; 15]) {
    *fgpr(0) = g[0];
    *fgpr(1) = g[1];
    *fgpr(2) = g[2];
    *fgpr(3) = g[3];
    *fgpr(4) = g[4];
    *fgpr(5) = g[5];
    *fgpr(6) = g[6];
    *fgpr(7) = g[7];
    *fgpr(8) = g[8];
    *fgpr(9) = g[9];
    *fgpr(10) = g[10];
    *fgpr(11) = g[11];
    *fgpr(12) = g[12];
    *fgpr(13) = g[13];
    *fgpr(14) = g[14];
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn saved_xmm() -> [u8; 256] {
    // SAFETY: exit path only; the landing copied the image before the handler.
    // KANI-TARGET: guest scheduler XMM image read (outside Proven Core).
    *xmm_image()
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn load_saved_xmm(x: &[u8; 256]) {
    // SAFETY: as [`saved_xmm`]; the entry stub reads this cell next.
    // KANI-TARGET: guest scheduler XMM image write (outside Proven Core).
    *xmm_image() = *x;
}

/// Linux owns this slot: firmware has handed off, and RayNu-F is not the
/// guest on the VMCS. vCPU 0 may then leave core 0.
#[cfg(target_os = "uefi")]
pub(crate) fn bsp_past_firmware(slot_n: usize) -> bool {
    RAYNU_F_LINUX_HANDOFF.of(slot_n).load(Ordering::Acquire)
        && !RAYNU_F_MODE.of(slot_n).load(Ordering::Acquire)
}

/// VMCLEAR the VMCS that is current. False when there is none, or the
/// instruction refuses.
///
/// # Safety
/// VMX root. The caller holds the monitor. The current VMCS is ours.
#[cfg(target_os = "uefi")]
pub(crate) unsafe fn vmclear_current_vmcs() -> bool {
    let vmcs = slot_vmcs();
    // SAFETY: the slot VMCS is the HV-owned identity-mapped page.
    // KANI-TARGET: offload VMCLEAR (outside Proven Core).
    let ok = vmcs != 0 && ops::vmclear(vmcs).is_ok();
    if ok {
        crate::vmx::vmcs::live_on_vmclear(slot::current(), slot::current_vcpu());
    }
    ok
}

/// The current slot's VMCS, or 0 when the slot has no machine.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn slot_vmcs() -> u64 {
    *SAVED_VMCS.p()
}

/// The current slot has a machine (VMCS, EPT, low-RAM slab).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn slot_built() -> bool {
    *SAVED_VMCS.p() != 0 && RAM_HPA.load(Ordering::Acquire) != 0
}

/// An operator Start gets a fresh reset budget ([`RAYNU_F_RESET_MAX`]).
#[cfg(target_os = "uefi")]
pub(super) fn clear_guest_reset_count() {
    RAYNU_F_RESET_N.store(0, Ordering::Release);
}

/// The scheduler just made the current slot's VMCS current again. Arm its
/// preemption timer the way its own resume path would have.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn rearm_preempt_on_switch_in() {
    if RAYNU_F_MODE.load(Ordering::Acquire) {
        let value = match guest_sched::clamp_ticks(PREEMPT_SHIFT.load(Ordering::Acquire)) {
            Some(q) => u64::from(q),
            None => VMX_PREEMPTION_TIMER_TICKS,
        };
        let _ = ops::vmwrite(VMX_PREEMPTION_TIMER_VALUE, value);
    } else {
        arm_preempt_on_resume();
    }
}

/// A guest still in its firmware phase arms no timer of its own. While it
/// shares the CPU its timer is the scheduler's quantum.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn clamp_firmware_preempt() {
    if !RAYNU_F_MODE.load(Ordering::Acquire) {
        return;
    }
    if let Some(q) = guest_sched::clamp_ticks(PREEMPT_SHIFT.load(Ordering::Acquire)) {
        let _ = ops::vmwrite(VMX_PREEMPTION_TIMER_VALUE, u64::from(q));
    }
}

/// Read-only sibling of [`guest_irq_waiting`]. Does not poll the timer,
/// so a core that does not hold this slot's lock can ask it.
pub(super) fn guest_irq_waiting_ro(now: u64) -> bool {
    if crate::devices::lapic_virt::next_deadline_tsc().is_some_and(|d| now >= d)
        || crate::devices::guest_hyperv::next_stimer_deadline_tsc_for(
            slot::current(),
            slot::current_vcpu(),
            now,
        )
        .is_some_and(|d| now >= d)
        || crate::devices::lapic_virt::has_pending_irr()
        || crate::devices::lapic_virt::nmi_pending()
        || crate::devices::guest_irq::has_deliverable()
        || crate::devices::guest_nvme::has_completed_inflight(slot::current())
        || crate::devices::guest_virtio_blk::has_completed_inflight(slot::current())
        || crate::mgmt::guest_quota::disk_wake(slot::current())
    {
        return true;
    }
    if slot::current_vcpu() == 0 && crate::devices::guest_irq::pic_has_deliverable() {
        return true;
    }
    let due = PREEMPT_NOMINAL_DUE_TSC.load(Ordering::Acquire);
    due != 0 && now >= due
}

/// Something is waiting for the current slot's halted guest: a LAPIC timer
/// that ran out, a latched interrupt, or its nominal HPET/PIT tick. No
/// port I/O and no VMCS access; the scheduler asks this for a guest that
/// is off the CPU.
pub(super) fn guest_irq_waiting(now: u64) -> bool {
    let _ = crate::devices::lapic_virt::poll_timer_expiry();
    let _ = crate::devices::guest_hyperv::poll_stimer_expiry();
    if crate::devices::guest_hyperv::next_stimer_deadline_tsc_for(
        slot::current(),
        slot::current_vcpu(),
        now,
    )
    .is_some_and(|d| now >= d)
    {
        return true;
    }
    if crate::devices::lapic_virt::has_pending_irr()
        || crate::devices::lapic_virt::nmi_pending()
        || crate::devices::guest_nvme::has_completed_inflight(slot::current())
        || crate::devices::guest_virtio_blk::has_completed_inflight(slot::current())
        || crate::mgmt::guest_quota::disk_wake(slot::current())
    {
        return true;
    }
    if slot::current_vcpu() != 0 {
        return crate::devices::guest_irq::has_deliverable();
    }
    if crate::devices::guest_irq::pic_has_deliverable()
        || crate::devices::guest_irq::has_deliverable()
    {
        return true;
    }
    let due = PREEMPT_NOMINAL_DUE_TSC.load(Ordering::Acquire);
    due != 0 && now >= due
}

/// One zeroed 4 KiB table page from the current slot's pool.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn slot_pool_page() -> Option<u64> {
    let next = SLOT_POOL_NEXT.load(Ordering::Acquire);
    let end = SLOT_POOL_END.load(Ordering::Acquire);
    if next == 0 || next + 4096 > end {
        return None;
    }
    SLOT_POOL_NEXT.store(next + 4096, Ordering::Release);
    // SAFETY: `[next, next + 4096)` is inside the slot's exclusive 2 MiB
    // pool chunk (identity-mapped leftover DRAM) and was never handed out.
    // KANI-TARGET: guest slot table page zero (outside Proven Core).
    core::ptr::write_bytes(next as *mut u8, 0, 4096);
    crate::audit::integrity::record_event(AuditEvent::FrameAllocated { frame: next >> 12 });
    Some(next)
}

/// Bind the current slot's install disk to the disk it is started on.
///
/// With the PERC spare latched the bytes are the slot's own span of the
/// spare (its Guests-row choice), so only the geometry is set here. Without
/// it (nested QEMU) the disk is the DRAM the slot was built with.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn bind_slot_disk() {
    if !crate::mgmt::megaraid::perc_image_boot_latched() {
        return;
    }
    let tail = crate::mgmt::perc_boot_choice::armed_tail();
    let (spare_off, bytes) = match tail {
        Some((off, disk)) => (off, disk),
        None => (0, crate::mgmt::megaraid::PERC_IMAGE_BYTES),
    };
    if crate::devices::guest_virtio_blk::perc_span_is(spare_off, bytes) {
        return;
    }
    // Same rule as the boot-time attach: a tail disk never claims the
    // window's keep; the window keeps an installed GPT.
    let keep = tail.is_none() && crate::mgmt::disk_persist::persist_lun_keep();
    if crate::devices::guest_virtio_blk::bind_perc_span(spare_off, bytes, keep) {
        serial::write_str("boot: guest slot ");
        write_dec(crate::guest::slot::current() as u64);
        serial::write_str(" disk bytes=");
        write_dec(bytes);
        serial::write_str(" spare_off=");
        write_dec(spare_off);
        serial::write_str(" keep=");
        write_dec(u64::from(keep));
        serial::write_line(" (its own span of the spare; ADR-022; not ISO-INSTALL-OK)");
    }
}

/// Zero the current slot's report-RAM. An operator Start may boot a
/// different disk than the slot ran before; the new guest must not read
/// the old one's memory.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn zero_slot_report_ram() {
    for cell in REPORT_RAM_HPA.iter() {
        let hpa = cell.load(Ordering::Acquire);
        if hpa == 0 {
            break;
        }
        // SAFETY: an exclusive 2 MiB report-RAM frame of this slot; its
        // guest is not running. KANI-TARGET: guest slot report-RAM zero
        // (outside Proven Core).
        core::ptr::write_bytes(hpa as *mut u8, 0, GUEST_UEFI_REPORT_RAM_PAGE as usize);
    }
}

/// Build the machine of a guest slot other than slot 0: private flash,
/// low-RAM slab, EPT, platform pages, report-RAM, devices and VMCS. The
/// same machine `launch_uefi` builds for slot 0, from leftover DRAM
/// instead of the boot frame pool, and with the first guest's host stack.
///
/// INVARIANTS:
/// - Every frame comes from the leftover-DRAM bump, which hands out each
///   2 MiB chunk once: no frame is shared with another slot or the host
///   (ADR-004 ownership; the EPT builder itself is not changed)
/// - Nothing of another slot is read or written
/// - On `Err` the slot has no VMCS and is not entered
///
/// VERIFICATION: L1 (nested two-guest boot; host tests on the budget)
#[cfg(target_os = "uefi")]
pub(super) unsafe fn build_slot_machine(lab: bool) -> Result<(), &'static str> {
    use crate::boot::handoff::{
        report_ram_extra_remaining, take_report_ram_extra_2m, take_report_ram_extra_run,
    };
    const CHUNK: u64 = guest_sched::ARENA_CHUNK_BYTES;
    let s = crate::guest::slot::current();
    if s == 0 {
        return Err("slot 0 is built at boot");
    }
    if SLOT_BUILD_FAILED.load(Ordering::Acquire) {
        return Err("an earlier build of this slot failed; it is not built again on this boot");
    }
    let host_rsp = HOST_RSP_SHARED.load(Ordering::Acquire);
    if host_rsp == 0 {
        return Err("the first guest's machine was never built (no host stack)");
    }
    let perc = crate::mgmt::megaraid::perc_image_boot_latched();
    let nested = guest_uefi_host_hypervisor_present();
    if !perc && !(lab && nested) {
        return Err("no disk for this slot (the PERC spare is not latched)");
    }
    let Some((gpa, _pad)) = flash_window_gpa_and_pad(GUEST_UEFI_FLASH_WINDOW) else {
        return Err("flash window");
    };
    let fw_len = GUEST_UEFI_FLASH_WINDOW;
    let ept_need = frames_required_firmware_alias(gpa, fw_len);
    if ept_need > 8 {
        return Err("EPT table count");
    }

    // Budget first. The bump has no free, so nothing is taken unless the
    // whole machine fits.
    let overhead = guest_sched::slot_overhead_chunks(
        GUEST_UEFI_LOW_RAM_BYTES,
        fw_len,
        GUEST_UEFI_MMIO_SCRATCH_SLOTS as u64,
    );
    let arena = report_ram_extra_remaining() / CHUNK;
    let disk_bytes: u64 = if perc {
        0
    } else if arena >= overhead + (1 << 30) / CHUNK + REPORT_RAM_ARRAY as u64 {
        1 << 30
    } else {
        guest_sched::NESTED_SLOT_DISK_BYTES
    };
    let Some(report_want) = guest_sched::slot_report_chunks(
        arena,
        overhead,
        disk_bytes / CHUNK,
        REPORT_RAM_ARRAY as u64,
    ) else {
        return Err("not enough free DRAM for another guest");
    };

    // From here DRAM is taken. A failure latches the slot off.
    SLOT_BUILD_FAILED.store(true, Ordering::Release);
    let Some(pool) = take_report_ram_extra_2m() else {
        return Err("DRAM: table pool");
    };
    SLOT_POOL_NEXT.store(pool, Ordering::Release);
    SLOT_POOL_END.store(pool + CHUNK, Ordering::Release);

    guest_uefi_mtrr_reset();
    guest_uefi_mtrr_set_admit_uc(true);
    // No OVMF runs in this slot (RayNu-F is the firmware, ADR-016), but
    // the machine has a flash window like slot 0's: erased NOR, private.
    let Some(fw_hpa) = take_report_ram_extra_run(fw_len.div_ceil(CHUNK)) else {
        return Err("DRAM: flash window");
    };
    // SAFETY: exclusive run just taken from the bump; identity-mapped.
    // KANI-TARGET: guest slot flash fill (outside Proven Core).
    core::ptr::write_bytes(fw_hpa as *mut u8, 0xFF, fw_len as usize);
    let Some(ram_hpa) = take_report_ram_extra_run(GUEST_UEFI_LOW_RAM_BYTES / CHUNK) else {
        return Err("DRAM: low-RAM slab");
    };
    // SAFETY: as above. KANI-TARGET: guest slot slab zero (outside Proven Core).
    core::ptr::write_bytes(ram_hpa as *mut u8, 0, GUEST_UEFI_LOW_RAM_BYTES as usize);
    RAM_HPA.store(ram_hpa, Ordering::Release);
    FLASH_HPA.store(fw_hpa, Ordering::Release);
    FLASH_LEN.store(fw_len, Ordering::Release);

    let mut ept_frames = [0u64; 8];
    for f in ept_frames.iter_mut().take(ept_need) {
        let Some(p) = slot_pool_page() else {
            return Err("table pool: EPT");
        };
        *f = p;
    }
    if !b23_claim_exclusive(ram_hpa, GUEST_UEFI_LOW_RAM_BYTES)
        || !b23_claim_exclusive(fw_hpa, fw_len)
    {
        return Err("HPA span overlap");
    }
    let Ok(eptp) = ept_hw::build_firmware_alias_ept(
        gpa,
        fw_hpa,
        fw_len,
        ram_hpa,
        &mut ept_frames[..ept_need],
    ) else {
        return Err("alias EPT build");
    };
    let pml4 = ept_frames[0];
    if !ept_hw::gpa_is_mapped(pml4, GUEST_UEFI_RESET_VECTOR_GPA)
        || !ept_hw::gpa_is_mapped(pml4, gpa)
        || !ept_hw::gpa_is_mapped(pml4, 0)
        || !ept_hw::gpa_is_mapped(pml4, GUEST_UEFI_LOW_RAM_BYTES - 4096)
    {
        return Err("alias EPT walk");
    }
    crate::devices::guest_platform::reset();
    crate::devices::guest_hyperv::reset();
    crate::devices::guest_nvme::reset();
    crate::devices::guest_e1000e::reset();
    EPT_PML4.store(pml4, Ordering::Release);

    let Some(sink_hpa) = take_report_ram_extra_2m() else {
        return Err("DRAM: platform sink");
    };
    // SAFETY: exclusive 2 MiB sink; HPET sits at 0xFED00000 in this page.
    // KANI-TARGET: guest slot HPET sink (outside Proven Core).
    core::ptr::write_bytes(sink_hpa as *mut u8, 0, CHUNK as usize);
    let hpet_ok = crate::devices::guest_platform::hpet_init_sink(core::slice::from_raw_parts_mut(
        sink_hpa as *mut u8,
        CHUNK as usize,
    ));
    SINK_HPA.store(sink_hpa, Ordering::Release);
    let Some(hole_zero) = take_report_ram_extra_2m() else {
        return Err("DRAM: hole-zero page");
    };
    // SAFETY: exclusive chunk. KANI-TARGET: guest slot hole-zero (outside Proven Core).
    core::ptr::write_bytes(hole_zero as *mut u8, 0, CHUNK as usize);
    HOLE_ZERO_HPA.store(hole_zero, Ordering::Release);

    // Media and disk before the virtio functions are presented, in the
    // order `launch_uefi` uses.
    let _ = crate::mgmt::iso_install::present_boot_iso();
    if perc {
        bind_slot_disk();
    } else {
        let Some(disk_hpa) = take_report_ram_extra_run(disk_bytes / CHUNK) else {
            return Err("DRAM: install disk");
        };
        // SAFETY: exclusive run; `attach_disk` zeroes it and the guest
        // reaches it only through virtio-blk / RayNu-F BlockIo.
        // KANI-TARGET: guest slot DRAM install disk (outside Proven Core).
        if !crate::devices::guest_virtio_blk::attach_disk(disk_hpa, disk_bytes as usize) {
            return Err("install disk attach");
        }
    }

    for i in 0..GUEST_UEFI_MMIO_SCRATCH_SLOTS {
        let Some(h) = take_report_ram_extra_2m() else {
            return Err("DRAM: MMIO scratch");
        };
        // SAFETY: exclusive chunk. KANI-TARGET: guest slot scratch zero (outside Proven Core).
        core::ptr::write_bytes(h as *mut u8, 0, CHUNK as usize);
        MMIO_SCRATCH_HPA[i].store(h, Ordering::Release);
        MMIO_SCRATCH_GPA[i].store(u64::MAX, Ordering::Release);
    }
    let mut report_n = 0usize;
    for i in 0..report_want as usize {
        let Some(h) = take_report_ram_extra_2m() else {
            break;
        };
        // Leftover DRAM holds whatever the platform firmware left there.
        // SAFETY: exclusive chunk. KANI-TARGET: guest slot report-RAM zero (outside Proven Core).
        core::ptr::write_bytes(h as *mut u8, 0, CHUNK as usize);
        REPORT_RAM_HPA[i].store(h, Ordering::Release);
        REPORT_RAM_GPA[i].store(u64::MAX, Ordering::Release);
        report_n += 1;
    }
    if (report_n as u64) < guest_sched::SLOT_MIN_REPORT_CHUNKS {
        return Err("DRAM: report-RAM");
    }
    for i in 1usize..=2 {
        let Some(pd) = slot_pool_page() else {
            return Err("table pool: PD");
        };
        let _ = ept_link_empty_pd(i, pd);
    }
    let mut pre = 0u64;
    for i in 0..report_n {
        let Some(g) = guest_uefi_report_ram_premap_gpa(i, report_n) else {
            break;
        };
        let hpa = REPORT_RAM_HPA[i].load(Ordering::Acquire);
        REPORT_RAM_GPA[i].store(g, Ordering::Release);
        if ept_map_2m_hpa_mt(g, hpa, false, true, GUEST_UEFI_EPT_MT_WB, false, false) {
            pre += 1;
        } else {
            REPORT_RAM_GPA[i].store(u64::MAX, Ordering::Release);
        }
    }
    crate::arch::host_smp::invept_everywhere();
    REPORT_RAM_MAPS.store(pre as u32, Ordering::Release);
    arm_e11_framebuffer();

    let _ = crate::mgmt::iso_install::present_boot_iso();
    let _ = ept_map_2m_scratch(0x8000_0000);
    let ioapic_trapped = match slot_pool_page() {
        Some(pt) => ept_install_ioapic_trap(pt),
        None => false,
    };
    if !ioapic_trapped {
        for &mm in &[0xFEC0_0000u64, 0xFED0_0000] {
            if ept_map_2m_sink(mm) {
                SINK_MAPS.fetch_add(1, Ordering::AcqRel);
            }
        }
    }
    let (Some(xapic_pt), Some(lapic)) = (slot_pool_page(), slot_pool_page()) else {
        return Err("table pool: xAPIC");
    };
    // SAFETY: exclusive zeroed 4 KiB xAPIC image; not the host LAPIC.
    // KANI-TARGET: guest slot xAPIC fill (outside Proven Core).
    crate::devices::lapic_virt::fill_xapic_page(core::slice::from_raw_parts_mut(
        lapic as *mut u8,
        4096,
    ));
    if !ept_install_xapic_4k(xapic_pt, lapic, true) {
        return Err("xAPIC 4K EPT map");
    }
    note_xapic_pages(xapic_pt, lapic);

    let (Some(vmcs), Some(gdt), Some(tss), Some(io_a), Some(io_b), Some(msr_bmp)) = (
        slot_pool_page(),
        slot_pool_page(),
        slot_pool_page(),
        slot_pool_page(),
        slot_pool_page(),
        slot_pool_page(),
    ) else {
        return Err("table pool: VMCS");
    };
    let _ = crate::mgmt::iso_install::present_boot_iso();
    let _ = crate::devices::ide_cdrom::present_placeholder_if_idle();
    let _ = crate::devices::guest_virtio_blk::present();

    serial::write_str("boot: guest slot ");
    write_dec(s as u64);
    serial::write_str(" machine VMCS=0x");
    write_hex(vmcs);
    serial::write_str(" EPTP=0x");
    write_hex(eptp);
    serial::write_str(" slab=0x");
    write_hex(ram_hpa);
    serial::write_str(" report_ram_mib=");
    write_dec(pre * 2);
    serial::write_str(" disk_bytes=");
    write_dec(crate::devices::guest_virtio_blk::disk_bytes());
    serial::write_str(" ioapic_trap=");
    write_dec(u64::from(ioapic_trapped));
    serial::write_str(" hpet=");
    write_dec(u64::from(hpet_ok));
    serial::write_str(" dram_left_mib=");
    write_dec(report_ram_extra_remaining() >> 20);
    serial::write_line(" (ADR-022; not ISO-INSTALL-OK)");

    // The host stack, GDT and TSS are the ones slot 0's VMCS names. The
    // host state read here is live: in the idle loop it is the boot
    // context, in the exit path it is what the last VM exit loaded from a
    // VMCS that was written from that same context.
    *SAVED_VMCS.p() = vmcs;
    if setup_guest_uefi_vmcs(
        vmcs,
        host_rsp,
        gdt,
        tss,
        eptp,
        Some(io_a),
        Some(io_b),
        Some(msr_bmp),
        true,
    )
    .is_err()
    {
        *SAVED_VMCS.p() = 0;
        let _ = ops::vmclear(vmcs);
        return Err("VMCS setup");
    }
    store_ap_vmcs_pages(s, || unsafe { slot_pool_page() });
    crate::audit::integrity::record_event(AuditEvent::VmcsCreated {
        vcpu_id: s as u32,
        vmcs_id: vmcs,
    });
    SLOT_BUILD_FAILED.store(false, Ordering::Release);
    Ok(())
}

/// Boot the guest of the current slot on its own machine. The scheduler
/// made the slot current and loaded reset CPU state. `operator` is a Start
/// from the Guests row (or the lab flag), not the scheduler's own restart.
///
/// The first boot of a slot launches RayNu-F on the VMCS as built; every
/// later one goes through the same reset a guest reboot takes, so the two
/// paths cannot drift.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn launch_slot_guest(_operator: bool) -> ! {
    note_firmware_phase(slot::current(), true);
    if !crate::arch::host_smp::assert_core0("launch_slot_guest") {
        loop {
            core::hint::spin_loop();
        }
    }
    bind_slot_disk();
    if RAYNU_F_RAN.swap(true, Ordering::AcqRel) {
        serial::write_line(
            "boot: perc SPA start again (guest was stopped; hypervisor stays up; not ISO-INSTALL-OK)",
        );
        raynu_f_reset_relaunch(crate::devices::guest_platform::ResetSrc::Kbc);
    }
    raynu_f_launch_on_stopped_vmcs()
}

#[cfg(target_os = "uefi")]
pub(super) fn write_hex_inner(mut n: u64) {
    let mut buf = [0u8; 16];
    let mut i = 16;
    if n == 0 {
        serial::write_byte(b'0');
        return;
    }
    while n > 0 && i > 0 {
        i -= 1;
        let d = (n & 0xF) as u8;
        buf[i] = if d < 10 { b'0' + d } else { b'a' + (d - 10) };
        n >>= 4;
    }
    for &b in &buf[i..] {
        serial::write_byte(b);
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn write_hex(n: u64) {
    write_hex_inner(n);
}

#[cfg(target_os = "uefi")]
pub(super) fn write_hex_u32(n: u32) {
    write_hex_inner(n as u64);
}

#[cfg(target_os = "uefi")]
pub(super) fn write_dec(mut n: u64) {
    if n == 0 {
        serial::write_byte(b'0');
        return;
    }
    let mut buf = [0u8; 20];
    let mut i = 20;
    while n > 0 && i > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    for &b in &buf[i..] {
        serial::write_byte(b);
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn write_hex_inner_nowait(mut n: u64) {
    let mut buf = [0u8; 16];
    let mut i = 16;
    if n == 0 {
        serial::write_byte_nowait(b'0');
        return;
    }
    while n > 0 && i > 0 {
        i -= 1;
        let d = (n & 0xF) as u8;
        buf[i] = if d < 10 { b'0' + d } else { b'a' + (d - 10) };
        n >>= 4;
    }
    for &b in &buf[i..] {
        serial::write_byte_nowait(b);
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn write_hex_nowait(n: u64) {
    write_hex_inner_nowait(n);
}

#[cfg(target_os = "uefi")]
pub(super) fn write_hex_u32_nowait(n: u32) {
    write_hex_inner_nowait(n as u64);
}

#[cfg(target_os = "uefi")]
pub(super) fn write_dec_nowait(mut n: u64) {
    if n == 0 {
        serial::write_byte_nowait(b'0');
        return;
    }
    let mut buf = [0u8; 20];
    let mut i = 20;
    while n > 0 && i > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    for &b in &buf[i..] {
        serial::write_byte_nowait(b);
    }
}

