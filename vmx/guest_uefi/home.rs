#[allow(unused_imports)]
use super::*;

/// Drop `GuestLock` for `f`, then restore the slot, vCPU, and pending INVEPT.
#[cfg(target_os = "uefi")]
pub(super) fn without_guest_lock<R>(f: impl FnOnce() -> R) -> R {
    let core = crate::arch::host_smp::this_core();
    let Some(s) = crate::arch::host_smp::held_slot(core) else {
        return f();
    };
    let v = slot::current_vcpu();
    crate::arch::host_smp::release_guest(s);
    let out = f();
    crate::arch::host_smp::acquire_guest(s);
    slot::set_current(s);
    slot::set_current_vcpu(v);
    // SAFETY: this core's pending INVEPT bit. The guest is not loaded.
    unsafe { crate::arch::host_smp::take_pending_invept() };
    out
}

/// Core 0 ticks the standing SPA with no `GuestLock` held.
#[cfg(target_os = "uefi")]
pub(super) fn tick_spa_outside_guest_lock() {
    if !crate::arch::host_smp::on_core0() {
        return;
    }
    let core = crate::arch::host_smp::this_core();
    let Some(s) = crate::arch::host_smp::held_slot(core) else {
        crate::mgmt::maybe_tick_standing_spa();
        return;
    };
    let v = slot::current_vcpu();
    crate::arch::host_smp::release_guest(s);
    crate::mgmt::maybe_tick_standing_spa();
    crate::arch::host_smp::acquire_guest(s);
    slot::set_current(s);
    slot::set_current_vcpu(v);
    // SAFETY: this core's pending INVEPT bit. The guest is not loaded.
    unsafe { crate::arch::host_smp::take_pending_invept() };
}

/// A non-zero core parked a slot on core 0. Leave and reset switch onto
/// that slot's VMCS first. Service is only cleared: the unit is already
/// back on core 0's queue, and its next exit here runs `smp_service`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn take_core0_home() {
    let Some((s, req)) = crate::arch::host_smp::take_home_req() else {
        return;
    };
    if req == crate::arch::host_smp::REQ_SERVICE {
        return;
    }
    if req == crate::arch::host_smp::REQ_PAUSE {
        if !crate::mgmt::guest_pause::pause_pending(s) {
            return;
        }
        let cur = slot::current();
        if cur == s {
            freeze_paused_slot(s, false);
            enter_runnable_or_pause_idle();
        }
        let cu = slot::unit(cur, slot::current_vcpu());
        guest_sched::switch_out(cu, false, cpu::rdtsc());
        if crate::arch::host_smp::held_slot(0) == Some(cur) {
            crate::arch::host_smp::release_guest(cur);
        }
        crate::arch::host_smp::acquire_guest(s);
        freeze_paused_slot(s, true);
        enter_runnable_or_pause_idle();
    }
    let on = guest_sched::adopt_for_home(s);
    slot::set_current(s);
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

fn unit_runnable_on_core0(u: usize) -> bool {
    let s = slot::unit_slot(u);
    let v = slot::unit_vcpu(u);
    slot::is_on(s)
        && slot::vcpu_up(s, v)
        && !crate::mgmt::guest_pause::frozen(s)
        && crate::arch::host_smp::assigned(u) == 0
}

/// True when core 0 has an on, up, unfrozen unit assigned to it.
pub fn has_runnable_unit_on_core0() -> bool {
    guest_sched::any_runnable_on_core(
        0,
        crate::arch::host_smp::assigned,
        unit_runnable_on_core0,
    )
}

pub fn find_runnable_unit_on_core0() -> Option<usize> {
    guest_sched::find_runnable_on_core(
        0,
        crate::arch::host_smp::assigned,
        unit_runnable_on_core0,
    )
}

/// After a freeze, enter another runnable unit on core 0 or idle.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn enter_runnable_or_pause_idle() -> ! {
    if let Some(u) = find_runnable_unit_on_core0() {
        let s = slot::unit_slot(u);
        if crate::arch::host_smp::held_slot(0) != Some(s) {
            if let Some(h) = crate::arch::host_smp::held_slot(0) {
                crate::arch::host_smp::release_guest(h);
            }
            crate::arch::host_smp::acquire_guest(s);
        }
        slot::set_current(s);
        if guest_sched::switch_in(u, cpu::rdtsc()) {
            enter_guest();
        }
        leave_to_e4();
    }
    pause_core0_idle();
}

/// Save context if needed, recall remotes, VMCLEAR every up vCPU, Paused.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn freeze_paused_slot(s: usize, already_saved: bool) {
    if !crate::arch::host_smp::assert_core0("freeze_paused_slot") {
        return;
    }
    if !crate::mgmt::guest_pause::pause_pending(s) {
        return;
    }
    // Freezing another slot leaves the parked slot's hold in place.
    if (0..slot::MAX_VCPUS).any(|v| guest_sched::is_quota_held(slot::unit(s, v))) {
        guest_sched::clear_quota_hold();
    }
    let _life = crate::arch::host_smp::LifecycleGuard::enter(s);
    slot::set_current(s);
    if !already_saved && slot::current() == s {
        let u = slot::unit(s, slot::current_vcpu());
        guest_sched::switch_out(u, false, cpu::rdtsc());
    }
    let mut homes = [0usize; slot::MAX_VCPUS * 2];
    let mut n = 0usize;
    for v in 0..slot::MAX_VCPUS {
        let u = slot::unit(s, v);
        let assigned = crate::arch::host_smp::assigned(u);
        let home = crate::arch::host_smp::home_of(u);
        if assigned != 0 && n < homes.len() && !homes[..n].contains(&assigned) {
            homes[n] = assigned;
            n += 1;
        }
        if home != crate::arch::host_smp::NO_CORE as usize
            && home != 0
            && n < homes.len()
            && !homes[..n].contains(&home)
        {
            homes[n] = home;
            n += 1;
        }
    }
    if n > 0 {
        recall_cores(&homes[..n]);
    }
    crate::arch::host_smp::clear_home_req_if(s, crate::arch::host_smp::REQ_PAUSE);
    for v in 0..slot::MAX_VCPUS {
        if !slot::vcpu_up(s, v) {
            continue;
        }
        let vmcs = *SAVED_VMCS.p_at(s, v);
        if vmcs != 0 {
            let _ = ops::vmptrld(vmcs);
            let _ = ops::vmclear(vmcs);
            crate::vmx::vmcs::live_on_vmclear(s, v);
        }
        let u = slot::unit(s, v);
        crate::arch::host_smp::set_home(u, crate::arch::host_smp::NO_CORE);
        AP_NEEDS_LAUNCH
            .at(s, v)
            .store(true, core::sync::atomic::Ordering::Release);
        crate::arch::host_smp::assign_unit(u, 0);
    }
    crate::mgmt::guest_pause::complete_pause(s, cpu::rdtsc());
}

/// Write TSC offset, leave every VMCS cleared and ready for `switch_in`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn resume_paused_slot(s: usize) -> bool {
    if !crate::arch::host_smp::assert_core0("resume_paused_slot") {
        return false;
    }
    if !crate::mgmt::guest_pause::is_paused(s) || !crate::mgmt::guest_pause::take_resume(s) {
        return false;
    }
    let _life = crate::arch::host_smp::LifecycleGuard::enter(s);
    slot::set_current(s);
    let resume_tsc = cpu::rdtsc();
    let delta = crate::mgmt::guest_pause::complete_resume(s, resume_tsc);
    let offset = crate::mgmt::guest_pause::TSC_OFFSET_ACCUM
        .of(s)
        .load(core::sync::atomic::Ordering::Acquire);
    for v in 0..slot::MAX_VCPUS {
        if !slot::vcpu_up(s, v) {
            continue;
        }
        let vmcs = *SAVED_VMCS.p_at(s, v);
        if vmcs == 0 {
            continue;
        }
        if ops::vmptrld(vmcs).is_err() {
            continue;
        }
        let _ = ops::vmwrite(VMCS_TSC_OFFSET, offset);
        let _ = ops::vmclear(vmcs);
        crate::vmx::vmcs::live_on_vmclear(s, v);
        let u = slot::unit(s, v);
        crate::arch::host_smp::set_home(u, crate::arch::host_smp::NO_CORE);
        AP_NEEDS_LAUNCH
            .at(s, v)
            .store(true, core::sync::atomic::Ordering::Release);
        if v == 0 {
            crate::arch::host_smp::assign_unit(u, 0);
        }
    }
    crate::devices::lapic_virt::shift_timers_for_pause(s, delta);
    crate::devices::guest_platform::shift_clocks_for_pause(s, delta);
    guest_sched::shift_deadlines_for_pause(s, delta);
    slot::set_current_vcpu(0);
    for v in 1..slot::MAX_VCPUS {
        if slot::vcpu_up(s, v) {
            let vmcs = *SAVED_VMCS.p_at(s, v);
            if vmcs != 0 {
                place_running_vcpu(s, v, vmcs);
            }
        }
    }
    true
}

/// Core 0 idle while every on slot is paused. No GuestLock in the loop.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn pause_core0_idle() -> ! {
    if let Some(h) = crate::arch::host_smp::held_slot(0) {
        crate::arch::host_smp::release_guest(h);
    }
    loop {
        crate::mgmt::maybe_tick_standing_spa();
        let _ = serial::drain_guest_tx(4);
        crate::arch::host_smp::note_core0_exit(0, 0);
        crate::arch::host_smp::note_exit_phase(2);
        if let Some((s, req)) = crate::arch::host_smp::take_home_req() {
            if req == crate::arch::host_smp::REQ_PAUSE {
                crate::arch::host_smp::acquire_guest(s);
                freeze_paused_slot(s, true);
                crate::arch::host_smp::release_guest(s);
            } else if req == crate::arch::host_smp::REQ_RESET {
                crate::arch::host_smp::acquire_guest(s);
                slot::set_current(s);
                raynu_f_reset_relaunch(crate::devices::guest_platform::ResetSrc::Acpi);
            } else if req == crate::arch::host_smp::REQ_LEAVE {
                crate::arch::host_smp::acquire_guest(s);
                slot::set_current(s);
                serial::set_linux_earlycon_share(false);
                serial::set_linux_high_half(false);
                raynu_f_stop("home-leave");
            }
        }
        for s in 0..slot::MAX_GUESTS {
            if crate::mgmt::guest_pause::resume_pending(s) {
                crate::arch::host_smp::acquire_guest(s);
                if resume_paused_slot(s) {
                    slot::set_current(s);
                    if guest_sched::switch_in(slot::unit(s, 0), cpu::rdtsc()) {
                        enter_guest();
                    }
                    crate::arch::host_smp::release_guest(s);
                    leave_to_e4();
                }
                crate::arch::host_smp::release_guest(s);
                continue;
            }
        }
        for s in 0..slot::MAX_GUESTS {
            if slot::is_on(s) && slot::with_slot(s, crate::mgmt::perc_boot_choice::stop_pending)
            {
                crate::arch::host_smp::acquire_guest(s);
                slot::set_current(s);
                crate::mgmt::guest_pause::note_stopped(s);
                let _ = slot::with_slot(s, crate::mgmt::perc_boot_choice::take_guest_stop);
                raynu_f_stop("spa-stop");
            }
        }
        if guest_sched::start_waiting() {
            guest_sched::start_pending_from_idle();
        }
        if let Some(u) = find_runnable_unit_on_core0() {
            let s = slot::unit_slot(u);
            crate::arch::host_smp::acquire_guest(s);
            slot::set_current(s);
            if guest_sched::switch_in(u, cpu::rdtsc()) {
                enter_guest();
            }
            crate::arch::host_smp::release_guest(s);
            leave_to_e4();
        }
        core::hint::spin_loop();
    }
}

#[cfg(not(target_os = "uefi"))]
pub(super) unsafe fn freeze_paused_slot(_s: usize, _already_saved: bool) {}

#[cfg(not(target_os = "uefi"))]
pub(super) unsafe fn resume_paused_slot(_s: usize) -> bool {
    false
}

#[cfg(not(target_os = "uefi"))]
pub(super) unsafe fn enter_runnable_or_pause_idle() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

#[cfg(not(target_os = "uefi"))]
pub(super) unsafe fn pause_core0_idle() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// Read one aligned guest `u64`. An 8-byte aligned address stays inside one page.
#[cfg(target_os = "uefi")]
fn read_guest_u64(gpa: u64) -> Option<u64> {
    if gpa & 7 != 0 {
        return None;
    }
    let hpa = guest_uefi_gpa_to_hpa(gpa)?;
    // SAFETY: the GPA translated to a mapped host page, and the load is
    // 8-byte aligned so it cannot cross a 4 KiB boundary.
    Some(unsafe { core::ptr::read_volatile(hpa as *const u64) })
}

/// `VMCALL` (basic exit 18). `RAX` is the hypercall number, `RDI` is `arg0`.
///
/// `Nop` writes 0 to `RAX`. Any other number writes `u64::MAX` and logs a
/// short COM2 line. The guest RIP advances by the exit instruction length
/// and the guest resumes. RayNu-F port `0x5246` is not this path.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_vmcall() -> bool {
    if crate::devices::guest_hyperv::enabled() {
        let hc_msr = crate::devices::guest_hyperv::hypercall_msr();
        if (hc_msr & 1) != 0 {
            let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
            let pg = (ops::vmread(GUEST_CR0).unwrap_or(0) & GUEST_UEFI_CR0_PG) != 0;
            let rip_gpa = if pg {
                guest_linear_to_gpa(rip)
            } else {
                Some(rip)
            };
            if let Some(rip_gpa) = rip_gpa {
                if (rip_gpa & !0xFFF) == (hc_msr & !0xFFF) {
                    let rcx = *fgpr(2);
                    let rdx = *fgpr(3);
                    let r8 = *fgpr(7);
                    let (code, action) = crate::devices::guest_hyperv::decode_hypercall(
                        rcx,
                        rdx,
                        r8,
                        slot::vcpus(),
                        read_guest_u64,
                    );
                    let status = match action {
                        crate::devices::guest_hyperv::HypercallAction::SpinWaitYield => {
                            without_guest_lock(|| {
                                for _ in 0..64 {
                                    core::hint::spin_loop();
                                }
                            });
                            crate::devices::guest_hyperv::HV_STATUS_SUCCESS
                        }
                        crate::devices::guest_hyperv::HypercallAction::FlushTlb {
                            target_mask,
                            status,
                        } => {
                            crate::arch::host_smp::invvpid_shootdown(
                                slot::current(),
                                slot::current_vcpu(),
                                target_mask,
                            );
                            status
                        }
                        crate::devices::guest_hyperv::HypercallAction::ClusterIpi {
                            vector,
                            target_mask,
                            status,
                        } => {
                            crate::devices::lapic_virt::send_cluster_ipi(target_mask, vector);
                            status
                        }
                        crate::devices::guest_hyperv::HypercallAction::Done(status) => status,
                    };
                    *fgpr(0) = status;
                    b13d7_note_win_hvcall(code, rcx, status);
                    let len = ops::vmread(VM_EXIT_INSTRUCTION_LEN).unwrap_or(3);
                    let step = if (1..=15).contains(&len) { len } else { 3 };
                    let _ = ops::vmwrite(GUEST_RIP, rip.wrapping_add(step));
                    return true;
                }
            }
        }
    }
    let nr = *fgpr(0);
    let arg0 = *fgpr(5);
    let (rax, err) = crate::sched::hypercall::vmcall_guest_rax(nr, arg0);
    *fgpr(0) = rax;
    if let Some(e) = err {
        note_vmcall_err(nr, e);
    }
    let len = ops::vmread(VM_EXIT_INSTRUCTION_LEN).unwrap_or(3);
    let step = if (1..=15).contains(&len) { len } else { 3 };
    let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
    let _ = ops::vmwrite(GUEST_RIP, rip.wrapping_add(step));
    true
}

#[cfg(target_os = "uefi")]
fn note_vmcall_err(nr: u64, err: crate::sched::hypercall::HypercallError) {
    static LOGS: AtomicU32 = AtomicU32::new(0);
    if LOGS.fetch_add(1, Ordering::AcqRel) >= 4 {
        return;
    }
    let name = match err {
        crate::sched::hypercall::HypercallError::UnknownNr => "UnknownNr",
        crate::sched::hypercall::HypercallError::InvalidArg => "InvalidArg",
    };
    serial::write_str_nowait("boot: B23 vmcall slot=");
    write_dec_nowait(slot::current() as u64);
    serial::write_str_nowait(" nr=");
    write_dec_nowait(nr);
    serial::write_str_nowait(" err=");
    serial::write_line_nowait(name);
}

/// Copy the on-stack exit frame into the per-vCPU cell and the handler image.
///
/// `frame` arrives in RCX (UEFI C ABI). The 32-byte home space sits below it.
///
/// The monitor ticket is already held. `enter_hardware` has named this core's
/// slot and vCPU.
#[cfg(target_os = "uefi")]
unsafe fn copy_exit_frame(frame: *mut ExitFrame) {
    // SAFETY: the stack frame is the landing's ExitFrame. The cell is this vCPU's.
    // KANI-TARGET: per-vCPU exit-frame copy (outside Proven Core).
    core::ptr::copy_nonoverlapping(frame, EXIT_FRAME.p(), 1);
}

/// HOST_RIP continuation for the private guest-UEFI VMCS. Not the E4 SHELL landing.
#[cfg(target_os = "uefi")]
pub unsafe extern "C" fn guest_uefi_vmexit(frame: *mut ExitFrame) -> ! {
    crate::arch::host_smp::monitor_enter((*frame).gpr[15]);
    copy_exit_frame(frame);
    crate::sched::vcpu::live_exit(slot::current(), slot::current_vcpu());
    let core_now = crate::arch::host_smp::this_core();
    if crate::arch::host_smp::running_remote(core_now)
        && crate::arch::host_smp::recall_waiting(core_now)
    {
        remote_recall_and_park(false);
    }
    if core_now == 0 {
        take_core0_home();
    }
    LAUNCH_ENTERED.store(true, Ordering::Release);
    MMIO_INSN_LEN.store(0, Ordering::Relaxed);
    let reason = ops::vmread(EXIT_REASON).unwrap_or(0xFFFF) as u32;
    let qual = ops::vmread(EXIT_QUALIFICATION).unwrap_or(0);
    let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
    // Checkpoint 1 stores this exit's reason and RIP before any dispatch.
    crate::arch::host_smp::note_core0_exit(reason, rip);
    crate::arch::host_smp::note_exit_phase(1);
    // Console exits take the same path as gate 1 (`dc1bcc800c1e`), which
    // reached login. A separate fast path was not that path.
    if slot::current_vcpu() != 0 {
        ap_breadcrumb(reason, rip);
    }
    let cs_base = ops::vmread(GUEST_CS_BASE).unwrap_or(0);
    let gpa = ops::vmread(GUEST_PHYSICAL_ADDRESS).unwrap_or(0);
    let intr = ops::vmread(VM_EXIT_INTR_INFO).unwrap_or(0);
    crate::arch::host_smp::note_kick_exit(reason, intr);
    // ADR-016 F2b: the RayNu-F test app owns the VMCS now — none of the OVMF
    // heuristics below apply to a guest whose firmware we authored.
    if RAYNU_F_MODE.load(Ordering::Acquire) {
        tick_spa_outside_guest_lock();
        raynu_f_vmexit(reason, qual, rip, intr);
    }
    tick_spa_outside_guest_lock();
    crate::arch::host_smp::note_exit_phase(2);
    // After EBS, RAYNU_F_MODE is clear and Linux owns this exit path.
    // SPA Stop is posted inside the tick above. Consume it here or the
    // flag sits until the next hypervisor boot (iron f44ba647).
    if guest_sched::take_stop_on_exit(
        crate::arch::host_smp::running_remote(crate::arch::host_smp::this_core()),
        slot::current_vcpu(),
    ) && crate::mgmt::perc_boot_choice::take_guest_stop()
    {
        crate::mgmt::guest_pause::note_stopped(slot::current());
        serial::set_linux_earlycon_share(false);
        serial::set_linux_high_half(false);
        raynu_f_stop("spa-stop");
    }
    let pause_slot = slot::current();
    if crate::mgmt::guest_pause::pause_pending(pause_slot) {
        if crate::arch::host_smp::running_remote(crate::arch::host_smp::this_core()) {
            crate::arch::host_smp::post_home_req(pause_slot, crate::arch::host_smp::REQ_PAUSE);
            remote_recall_and_park(false);
        }
        freeze_paused_slot(pause_slot, false);
        enter_runnable_or_pause_idle();
    }
    if crate::arch::host_smp::this_core() == 0 {
        for s in 0..slot::MAX_GUESTS {
            if !crate::mgmt::guest_pause::resume_pending(s) {
                continue;
            }
            let held = crate::arch::host_smp::held_slot(0);
            if held == Some(s) {
                if resume_paused_slot(s) {
                    slot::set_current(s);
                    if guest_sched::switch_in(slot::unit(s, 0), cpu::rdtsc()) {
                        enter_guest();
                    }
                    leave_to_e4();
                }
                continue;
            }
            let prev_vcpu = slot::current_vcpu();
            let h = held.unwrap_or(slot::current());
            let h_vmcs = *SAVED_VMCS.p_at(h, prev_vcpu);
            if let Some(cur) = held {
                crate::arch::host_smp::release_guest(cur);
            }
            crate::arch::host_smp::acquire_guest(s);
            let _ = resume_paused_slot(s);
            crate::arch::host_smp::release_guest(s);
            if let Some(cur) = held {
                crate::arch::host_smp::acquire_guest(cur);
            }
            slot::set_current(h);
            slot::set_current_vcpu(prev_vcpu);
            if h_vmcs != 0 {
                let _ = ops::vmptrld(h_vmcs);
            }
            // SAFETY: this core's pending INVEPT bit. Guest h is current again.
            unsafe { crate::arch::host_smp::take_pending_invept() };
        }
        let cur = slot::current();
        for s in 0..slot::MAX_GUESTS {
            if s == cur
                || !slot::is_on(s)
                || !crate::mgmt::guest_pause::frozen(s)
                || !slot::with_slot(s, crate::mgmt::perc_boot_choice::stop_pending)
            {
                continue;
            }
            let cu = slot::unit(cur, slot::current_vcpu());
            guest_sched::switch_out(cu, false, cpu::rdtsc());
            if let Some(h) = crate::arch::host_smp::held_slot(0) {
                crate::arch::host_smp::release_guest(h);
            }
            crate::arch::host_smp::acquire_guest(s);
            slot::set_current(s);
            crate::mgmt::guest_pause::note_stopped(s);
            let _ = slot::with_slot(s, crate::mgmt::perc_boot_choice::take_guest_stop);
            raynu_f_stop("spa-stop");
        }
    }
    b4_service();
    // A TX completion armed on the previous exit. Serial I/O exits are the
    // ones Linux takes while the watchdog is printing (iron 03906000).
    crate::devices::guest_virtio_net::raise_deferred_tx_irq(0);
    // Iron 272c6db6 sat in poll_idle during the connect. A reply on :39
    // has to land while the vCPU is idle, not only when it kicks virtio.
    crate::devices::guest_virtio_net::poll_rx(guest_uefi_gpa_to_hpa);
    if guest_uefi_linux_earlycon_share_on_bootimg(
        crate::devices::ide_cdrom::product_iso_window_armed(),
        crate::devices::ide_cdrom::eltorito_boot_image_read(),
    ) || guest_uefi_linux_earlycon_share_on_vmexit(
        rip,
        crate::devices::ide_cdrom::product_iso_window_armed(),
    ) {
        // linux earlycon share first bootimg (iron b983ef8 Loaded initrd
        // then `[` at identity RIP; high-half share was too late).
        // linux earlycon share first high-half (iron 202312f e820 tick /
        // scan bump before share; 9a3cbfa printk vs HV write_byte).
        // linux earlycon pace LSR THRE (iron 029ac8f/3dc7d11 hush-on-bootimg
        // still cut at `[` after two e820 lines; guest LSR always THRE).
        serial::set_linux_earlycon_share(true);
    }
    if guest_uefi_linux_earlycon_share_on_vmexit(
        rip,
        crate::devices::ide_cdrom::product_iso_window_armed(),
    ) {
        // GRUB still needs PIIX ATAPI at bootimg share. Hide PIIX only
        // after Linux high-half. linux high-half hides PIIX.
        serial::set_linux_high_half(true);
    }
    // guest UART line-rate pace: a preemption exit that fired because the
    // last resume clamped the timer for the TX ring is a drain+inject tick
    // only. It steps no HPET, raises no PIT and does not count as an exit.
    let pace_exit = (reason & 0xFFFF) == EXIT_REASON_PREEMPTION_TIMER
        && PREEMPT_UART_PACED.load(Ordering::Acquire);
    UART_PACE_EXIT.store(pace_exit, Ordering::Release);
    if pace_exit {
        UART_PACE_EXITS.fetch_add(1, Ordering::AcqRel);
    } else if (reason & 0xFFFF) == EXIT_REASON_PREEMPTION_TIMER {
        PREEMPT_TICK_TAKEN.store(true, Ordering::Release);
    }
    note_linux_exit_kind(reason & 0xFFFF, pace_exit);
    // An exit in the middle of delivering an injected external interrupt
    // drops it unless we queue it again (iron 0dcc1cea lost IRQ 11).
    let idtv = ops::vmread(IDT_VECTORING_INFO).unwrap_or(0) as u32;
    if idtv & (1 << 31) != 0 {
        IDTV_SEEN.fetch_add(1, Ordering::AcqRel);
        if let Some(info) = guest_uefi_idt_vectoring_reinject(idtv) {
            REINJECT_INFO.store(info, Ordering::Release);
        }
    }
    tick_hpet_on_exit(reason & 0xFFFF, gpa, qual);
    net_trace_tick(reason & 0xFFFF, rip);
    // linux earlycon hush HV (do not drain CHUNK on every exit).
    let _ = serial::drain_guest_tx(if pace_exit {
        serial::GUEST_TX_DRAIN_PACE
    } else {
        guest_uefi_linux_earlycon_drain(serial::linux_earlycon_share())
    });
    LAST_EXIT_REASON.store(reason, Ordering::Release);
    LAST_GUEST_RIP.store(rip, Ordering::Release);
    LAST_GUEST_PHYS.store(gpa, Ordering::Release);
    if b13d6_win_post_ebs() {
        b13d10_note_exit(
            rip,
            ops::vmread(GUEST_RSP).unwrap_or(0),
            ops::vmread(GUEST_RFLAGS).unwrap_or(0),
            ops::vmread(GUEST_CR3).unwrap_or(0),
            reason,
            (reason & 0xFFFF) == EXIT_REASON_HLT,
        );
    }
    if crate::devices::guest_hyperv::windows_post_ebs() {
        b13d18_note_win_exit(reason, qual, gpa);
    }
    restore_fwcfg_identity_overlay();

    let linux_handoff = RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire);
    let n = if pace_exit {
        EXIT_COUNT.load(Ordering::Acquire)
    } else {
        bump_exit_counter(&EXIT_COUNT, linux_handoff)
    };
    let basic = reason & 0xFFFF;
    if let Some(bmp) = guest_uefi_firmware_wfe_event_pf_restore_bitmap(
        FIRMWARE_WFE_EVENT_PF.load(Ordering::Acquire),
        guest_uefi_exit_is_page_fault(basic, intr),
        ops::vmread(EXCEPTION_BITMAP).unwrap_or(0),
    ) {
        let _ = ops::vmwrite(EXCEPTION_BITMAP, bmp);
    }
    let quiet_hlt_tick = guest_uefi_hlt_stall_quiet_tick(
        n,
        basic,
        guest_uefi_product_iso_pci_ready(
            crate::devices::ide_cdrom::pci_enumerated(),
            crate::devices::guest_virtio_blk::pci_enumerated(),
        ),
        crate::devices::ide_cdrom::ata_io_accesses(),
    );
    let entry_fail = (reason & 0x8000_0000) != 0
        || basic == EXIT_REASON_VMENTRY_GUEST_STATE
        || basic == EXIT_REASON_VMENTRY_MSR_LOAD;
    let tf = basic == EXIT_REASON_TRIPLE_FAULT;
    if tf
        && linux_handoff
        && crate::devices::ide_cdrom::product_iso_window_armed()
        && RAYNU_F_RESET_PENDING.load(Ordering::Acquire)
    {
        // Linux tried KBC/CF9 then triple-faulted. Treat as the reset, not a dump.
        raynu_f_reset_relaunch(crate::devices::guest_platform::ResetSrc::Tf);
    }
    let fetch_fail = basic == EXIT_REASON_EPT_VIOLATION && gpa == GUEST_UEFI_RESET_VECTOR_GPA;
    let linear = cs_base.wrapping_add(rip);
    LAST_LINEAR.store(linear, Ordering::Release);
    sync_guest_efer_lma();
    if linear_left_sec_tail(linear) {
        LEFT_SEC.store(true, Ordering::Release);
    }
    if basic == EXIT_REASON_PREEMPTION_TIMER {
        let prev = LAST_PREEMPT_RIP.swap(rip, Ordering::AcqRel);
        if prev == rip {
            PREEMPT_SAME_RIP.fetch_add(1, Ordering::AcqRel);
        } else {
            PREEMPT_SAME_RIP.store(1, Ordering::Release);
        }
    }

    if n <= 16 {
        serial::write_str("boot: guest-UEFI VMEXIT n=");
        write_dec(n as u64);
        serial::write_str(" reason=0x");
        write_hex_u32(reason);
        serial::write_str(" rip=0x");
        write_hex(rip);
        serial::write_str(" cs_base=0x");
        write_hex(cs_base);
        serial::write_str(" qual=0x");
        write_hex(qual);
        serial::write_str(" gpa=0x");
        write_hex(gpa);
        if basic == EXIT_REASON_EXCEPTION_NMI {
            serial::write_str(" intr=0x");
            write_hex(intr);
        }
        serial::write_byte(b'\n');
    } else if (!quiet_hlt_tick || n % 65_536 == 0)
        && guest_uefi_tick_should_print(
            n,
            crate::devices::ide_cdrom::eltorito_boot_image_read(),
            PF_LINUX_DELIVER.load(Ordering::Acquire) != 0,
            serial::linux_earlycon_share(),
        )
    {
        // Iron COM2 0be7283 flooded SOL with a tick every 256 I/O exits
        // (same=1 PCI/ATA poll). Keep dense ticks through BOTH/ATAPI, then
        // every 4096 so RN-ELT / ELTORITO-OK stay readable. After bootimg
        // every 1024 (iron Loaded initrd had no further tick). After Linux
        // #PF deliver, every 4096 (iron 115e5ee every-256 UART split PAT)
        // unless share (linux earlycon quiet ticks).
        // Do not skip ebecc9c3.
        serial::write_str("boot: guest-UEFI tick n=");
        write_dec(n as u64);
        serial::write_str(" reason=0x");
        write_hex_u32(reason);
        serial::write_str(" rip=0x");
        write_hex(rip);
        serial::write_str(" hpet=");
        write_dec(HPET_TICKS.load(Ordering::Acquire) as u64);
        serial::write_str(" pci_ide=");
        write_dec(crate::devices::ide_cdrom::pci_enumerated() as u64);
        serial::write_str(" ataio=");
        write_dec(crate::devices::ide_cdrom::ata_io_accesses() as u64);
        serial::write_str(" spin=");
        write_dec(SPIN_JMP_SKIPS.load(Ordering::Acquire) as u64);
        serial::write_str(" same=");
        write_dec(PREEMPT_SAME_RIP.load(Ordering::Acquire) as u64);
        serial::write_str(" ram=");
        write_dec(REPORT_RAM_MAPS.load(Ordering::Acquire) as u64);
        serial::write_str(" msr=0x");
        write_hex(u64::from(LAST_GUEST_MSR.load(Ordering::Acquire)));
        // tick port=: iron 8663f56 stop only had last port=0xcf8 while Delay
        // was IN EAX,DX (0xAF00 PM timer / 0xB000 dword timer). Print this
        // exit's I/O port.
        if basic == EXIT_REASON_IO_INSTRUCTION {
            serial::write_str(" port=0x");
            write_hex_u32(u32::from(io_port_from_qual(qual)));
        }
        if basic == EXIT_REASON_EPT_VIOLATION {
            serial::write_str(" gpa=0x");
            write_hex(gpa);
            serial::write_str(" qual=0x");
            write_hex(qual);
        }
        if basic == EXIT_REASON_HLT {
            let rflags = ops::vmread(GUEST_RFLAGS).unwrap_or(0);
            serial::write_str(" if=");
            write_dec(((rflags & (1 << 9)) != 0) as u64);
            serial::write_str(" inj=");
            write_dec(INJECT_N.load(Ordering::Acquire) as u64);
            serial::write_str(" pic=");
            write_dec(crate::devices::guest_irq::pic_has_deliverable() as u64);
            serial::write_str(" gsi2=");
            write_dec(crate::devices::guest_irq::ioapic_gsi2_armed() as u64);
            serial::write_str(" pin14=");
            write_dec(crate::devices::guest_irq::ioapic_ata_ready() as u64);
            serial::write_str(" nien=");
            write_dec(crate::devices::ide_cdrom::ata_nien() as u64);
            serial::write_str(" cmd=0x");
            write_hex_u8(crate::devices::ide_cdrom::last_ata_cmd());
            serial::write_str(" irr2e=");
            write_dec(
                crate::devices::lapic_virt::has_irr_vec(
                    crate::devices::guest_irq::firmware_ata_vec(),
                ) as u64,
            );
            serial::write_str(" ata_vec=0x");
            write_hex_u8(crate::devices::guest_irq::firmware_ata_vec());
        }
        serial::write_str(" insn=");
        dump_low_ram_insn(linear);
        serial::write_byte(b'\n');
        let _ = serial::drain_guest_tx(serial::GUEST_TX_DRAIN_CHUNK);
    }
    // cpu_flush on tick cadence even when share (nested e0019a3 / 4f875d6
    // skipped CpuFlush patches after a high-half RIP latched share).
    // cpu_flush skip leftover pre-map on tick (iron `abfb008` scanned
    // 64 leftover heap slots after skip n=944 and hung at tick n=256).
    // HLT stall quiet tick is print-only: nested 9ce65ae lost ATAPI-OK
    // when quiet also skipped leftover CpuFlush after BOTH-OK HLT.
    if guest_uefi_tick_should_print(
        n,
        crate::devices::ide_cdrom::eltorito_boot_image_read(),
        PF_LINUX_DELIVER.load(Ordering::Acquire) != 0,
        false,
    ) && guest_uefi_cpu_flush_tick_scans_mapped(REPORT_RAM_MAPS.load(Ordering::Acquire))
    {
        guest_uefi_patch_cpu_flush_all_mapped();
    }

    if guest_uefi_post_cd_non_io(
        crate::devices::ide_cdrom::eltorito_boot_image_read(),
        POST_CD_NON_IO.load(Ordering::Acquire),
        basic == EXIT_REASON_IO_INSTRUCTION,
    ) && !POST_CD_NON_IO.swap(true, Ordering::AcqRel)
    {
        serial::write_str("boot: guest-UEFI post-CD non-io n=");
        write_dec(n as u64);
        serial::write_str(" reason=0x");
        write_hex_u32(reason);
        serial::write_str(" rip=0x");
        write_hex(rip);
        serial::write_str(" ram=");
        write_dec(REPORT_RAM_MAPS.load(Ordering::Acquire) as u64);
        serial::write_byte(b'\n');
    }

    if !entry_fail && !fetch_fail {
        if !MARKER_PRINTED.swap(true, Ordering::AcqRel) {
            serial::write_line(M7_E5_OVMF_VMLAUNCH_OK_MARKER);
            serial::write_str("boot: guest-UEFI linear=0x");
            write_hex(linear);
            serial::write_byte(b'\n');
        }
        if n == 1 {
            audit_log!(AuditEvent::OvmfGuestUefiVmlaunched {
                exit_reason: reason as u64,
                guest_rip: rip,
            });
        }
        if !tf {
            // After Linux handoff this counter is not a firmware progress
            // meter. Leave it where it is so a multi-day soak cannot wrap it.
            let nt = if linux_handoff {
                NON_TF_EXITS.load(Ordering::Acquire)
            } else {
                NON_TF_EXITS.fetch_add(1, Ordering::AcqRel).saturating_add(1)
            };
            if nt >= 2 || basic == EXIT_REASON_HLT {
                maybe_print_alive(basic);
            }
            maybe_print_past_sec(basic == EXIT_REASON_HLT);
        }
    } else {
        serial::write_line_nowait("boot: guest-UEFI VM-entry/fetch failed — marker not claimed");
    }

    let mut resume = false;
    let resume_cap = guest_uefi_raynu_f_resume_cap(
        guest_uefi_raynu_f_collapse_ovmf_leg(
            crate::boot::raynu_f_flag::requested(),
            RAYNU_F_RAN.load(Ordering::Acquire),
        ) || phase_b_skip_ovmf_to_e4_now(),
        guest_uefi_resume_cap(guest_uefi_host_hypervisor_present()),
    );
    if !entry_fail && !tf && !fetch_fail
        && (guest_uefi_exit_cap_unbounded(linux_handoff) || n < resume_cap)
    {
        resume = match basic {
            EXIT_REASON_IO_INSTRUCTION => handle_io(qual),
            EXIT_REASON_CPUID => handle_cpuid(),
            EXIT_REASON_VMCALL => handle_vmcall(),
            EXIT_REASON_MSR_READ => handle_rdmsr(),
            EXIT_REASON_MSR_WRITE => handle_wrmsr(),
            EXIT_REASON_HLT => {
                maybe_print_alive(basic);
                maybe_print_past_sec(true);
                // B11: Linux `cli; hlt` after the guest agent accepted
                // SHUTDOWN. Zero ACPI SCI. BSP only; NMI still injects.
                if RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire)
                    && crate::mgmt::guest_agent::shutdown_in_flight()
                    && slot::current_vcpu() == 0
                    && (ops::vmread(GUEST_RFLAGS).unwrap_or(0) & (1 << 9)) == 0
                    && !crate::devices::lapic_virt::nmi_pending()
                {
                    serial::write_line_nowait("boot: B11 agent power off (halt)");
                    crate::mgmt::perc_boot_choice::note_guest_off();
                    raynu_f_stop("agent-halt");
                }
                // Skip, do not stop: a firmware HLT would otherwise cut the
                // post-DXE tail before PciBus walks IDE `00:00.1`.
                if hlt_should_resume() {
                    let linux = guest_uefi_linux_guest_active(
                        serial::linux_earlycon_share(),
                        guest_uefi_pf_should_deliver_to_guest(rip),
                        PF_LINUX_DELIVER.load(Ordering::Acquire) != 0,
                    );
                    let pci_ide = guest_uefi_product_iso_pci_ready(
                        crate::devices::ide_cdrom::pci_enumerated(),
                        crate::devices::guest_virtio_blk::pci_enumerated(),
                    );
                    let ataio = crate::devices::ide_cdrom::ata_io_accesses();
                    if guest_uefi_firmware_hlt_heuristic(
                        linux,
                        guest_uefi_firmware_conin_cr_on_hlt(
                            crate::devices::ide_cdrom::product_iso_window_armed(),
                            pci_ide,
                            ataio,
                            FIRMWARE_CONIN_CR.load(Ordering::Acquire),
                        ),
                    ) && FIRMWARE_CONIN_CR
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        let _ = crate::devices::guest_uart::push_host_rx(b'\r');
                        serial::write_line(
                            "boot: guest-UEFI firmware ConIn CR (Stage 46; not ISO-INSTALL-OK)",
                        );
                    }
                    let wait_irq = guest_uefi_firmware_hlt_heuristic(
                        linux,
                        guest_uefi_firmware_hlt_wait_for_irq(
                            crate::devices::ide_cdrom::product_iso_window_armed(),
                            n,
                            basic,
                            pci_ide,
                            ataio,
                        ),
                    );
                    if guest_uefi_firmware_virtual_wire_pic(linux, pci_ide, ataio) && wait_irq
                    {
                        crate::devices::guest_irq::arm_firmware_virtual_wire();
                        if guest_uefi_firmware_lapic_timer_expiry(linux, pci_ide, ataio)
                        {
                            let _ = crate::devices::lapic_virt::force_firmware_lapic_timer_expiry();
                        }
                        let rflags = ops::vmread(GUEST_RFLAGS).unwrap_or(0);
                        let _ = ops::vmwrite(
                            GUEST_RFLAGS,
                            guest_uefi_firmware_hlt_force_if(linux, pci_ide, ataio, rflags),
                        );
                        let _ = ops::vmwrite(GUEST_INTERRUPTIBILITY_STATE, 0);
                    }
                    let mut wfe_ok = false;
                    // ADR-016: do not force OVMF's WaitForEvent to return
                    // (unwinding without writing *Index self-inflicted the
                    // NULL-event #PF on 9474ab6). note_hlt_retaddr() is a
                    // read-only peek and stays for diagnostics.
                    let _ = note_hlt_retaddr();
                    if !RAYNU_F_NO_FW_STATE_MUTATION
                        && guest_uefi_waitforevent_force_return(
                        crate::devices::ide_cdrom::product_iso_window_armed(),
                        pci_ide,
                        ataio,
                        FIRMWARE_WFE_RETURN.load(Ordering::Acquire),
                        note_hlt_retaddr(),
                    ) && FIRMWARE_WFE_RETURN
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        // SAFETY: guest-UEFI is VMX-halted in CpuSleep;
                        // RBP is the WaitForEvent frame (callsite uses
                        // [rbp-0x48]). Unwind is leave+ret + RAX=0.
                        // KANI-TARGET: WaitForEvent force return
                        // (outside Proven Core).
                        let caller = unsafe { apply_waitforevent_return() };
                        match caller {
                            Some(rip) => {
                                serial::write_str(
                                    "boot: guest-UEFI firmware WaitForEvent return caller=0x",
                                );
                                write_hex(rip);
                                serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
                                wfe_ok = true;
                            }
                            None => {
                                serial::write_line(
                                    "boot: guest-UEFI firmware WaitForEvent return miss (Stage 46; not ISO-INSTALL-OK)",
                                );
                            }
                        }
                    }
                    if !linux
                        && pci_ide
                        && HLT_STALL_LOGGED
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                    {
                        let rflags = ops::vmread(GUEST_RFLAGS).unwrap_or(0);
                        serial::write_str("boot: guest-UEFI HLT if=");
                        write_dec(((rflags & (1 << 9)) != 0) as u64);
                        serial::write_str(" tpr=0x");
                        write_hex(u64::from(crate::devices::lapic_virt::tpr()));
                        serial::write_str(" pic=");
                        write_dec(crate::devices::guest_irq::pic_has_deliverable() as u64);
                        serial::write_str(" gsi2=");
                        write_dec(crate::devices::guest_irq::ioapic_gsi2_armed() as u64);
                        serial::write_str(" pin14=");
                        write_dec(crate::devices::guest_irq::ioapic_ata_ready() as u64);
                        serial::write_str(" nien=");
                        write_dec(crate::devices::ide_cdrom::ata_nien() as u64);
                        serial::write_str(" cmd=0x");
                        write_hex_u8(crate::devices::ide_cdrom::last_ata_cmd());
                        serial::write_str(" irr2e=");
                        write_dec(
                            crate::devices::lapic_virt::has_irr_vec(
                                crate::devices::guest_irq::firmware_ata_vec(),
                            ) as u64,
                        );
                        serial::write_str(" ata_vec=0x");
                        write_hex_u8(crate::devices::guest_irq::firmware_ata_vec());
                        serial::write_str(" cmdwr=");
                        write_dec(crate::devices::ide_cdrom::pci_cmd_writes() as u64);
                        serial::write_str(" pcicmd=0x");
                        write_hex(u64::from(crate::devices::ide_cdrom::pci_cmd()));
                        serial::write_str(" wr=0x");
                        write_hex(u64::from(crate::devices::ide_cdrom::last_pci_cmd_wr()));
                        serial::write_str(" seq=");
                        let seq_n = crate::devices::ide_cdrom::pci_cmd_writes().min(8);
                        for i in 0..seq_n {
                            if i > 0 {
                                serial::write_str(",");
                            }
                            write_hex(u64::from(crate::devices::ide_cdrom::pci_cmd_wr_at(
                                i as usize,
                            )));
                        }
                        // Iron COM2 61991be: HLT cf8=0x0 (CONFIG_ADDRESS
                        // cleared). Print last enabled CF8 (bit 31).
                        serial::write_str(" cf8=0x");
                        write_hex_u32(LAST_CF8.load(Ordering::Acquire));
                        serial::write_str(" cf8en=0x");
                        write_hex_u32(LAST_CF8_EN.load(Ordering::Acquire));
                        serial::write_str(" cf8ide=0x");
                        write_hex_u32(LAST_CF8_IDE.load(Ordering::Acquire));
                        serial::write_str(" romwr=0x");
                        write_hex_u32(crate::devices::ide_cdrom::last_pci_rom_wr());
                        serial::write_str(" ret=0x");
                        write_hex(note_hlt_retaddr());
                        serial::write_str(" rethx=0x");
                        write_hex(note_hlt_callsite());
                        serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
                    }
                    if wfe_ok {
                        true
                    } else if guest_uefi_firmware_hlt_heuristic(
                        linux,
                        guest_uefi_firmware_hlt_skip_after_inject(
                            crate::devices::ide_cdrom::product_iso_window_armed(),
                            n,
                            basic,
                            pci_ide,
                            ataio,
                        ),
                    ) {
                        // firmware HLT skip after ataio. Skip HLT +
                        // activity Active so ConnectAll and PACKET continue
                        // after ataio>0. Do not inject PIT: iron COM2
                        // ea30da1 vec=0x20 livelock. firmware HLT skip
                        // without inject. iron COM2 eac424b IRET-to-HLT.
                        // do not F11 90da03d. do not F11 8e81c2e.
                        if !skip_hlt() {
                            let hlt_rip = ops::vmread(GUEST_RIP).unwrap_or(0);
                            let extra = guest_uefi_firmware_hlt_skip_len(true);
                            let _ = ops::vmwrite(GUEST_RIP, hlt_rip.wrapping_add(extra));
                        }
                        // firmware HLT activity active. HLT completed.
                        let _ = ops::vmwrite(
                            GUEST_ACTIVITY_STATE,
                            guest_uefi_firmware_hlt_activity_active(),
                        );
                        if SKIP_AFTER_INJECT_LOGGED
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                        {
                            let after = ops::vmread(GUEST_RIP).unwrap_or(0);
                            serial::write_str("boot: guest-UEFI HLT skip-after-inject rip=0x");
                            write_hex(after);
                            serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
                        }
                        true
                    } else if wait_irq {
                        // Iron COM2 b5c3a9c: skip-after-inject + skip-PIT
                        // burned CpuSleep at rip=0x7f0680d0 ataio=0. Stay
                        // halted; virtual-wire + PIT wake BDS so ATA can
                        // start. Do not set activity Active (that RET-parks).
                        if WAIT_FOR_IRQ_LOGGED
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                        {
                            serial::write_str("boot: guest-UEFI HLT wait-for-irq rip=0x");
                            write_hex(ops::vmread(GUEST_RIP).unwrap_or(0));
                            serial::write_str(" cf8=0x");
                            write_hex_u32(LAST_CF8.load(Ordering::Acquire));
                            serial::write_str(" cf8en=0x");
                            write_hex_u32(LAST_CF8_EN.load(Ordering::Acquire));
                            serial::write_str(" cf8ide=0x");
                            write_hex_u32(LAST_CF8_IDE.load(Ordering::Acquire));
                            serial::write_str(" romwr=0x");
                            write_hex_u32(crate::devices::ide_cdrom::last_pci_rom_wr());
                            serial::write_str(" ret=0x");
                            write_hex(note_hlt_retaddr());
                            serial::write_str(" rethx=0x");
                            write_hex(note_hlt_callsite());
                            serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
                        }
                        true
                    } else {
                        // Iron COM2 e3cbfa5: after PIT one-shot, wait-for-irq
                        // stayed true and CpuSleep hung (reason=0xc same RIP).
                        // Skip HLT without more PIT so ConnectAll can move.
                        if !linux
                            && FIRMWARE_PIT_ONESHOT.load(Ordering::Acquire)
                            && SKIP_AFTER_ONESHOT_LOGGED
                                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                                .is_ok()
                        {
                            serial::write_line(
                                "boot: guest-UEFI HLT skip after PIT one-shot (Stage 46; not ISO-INSTALL-OK)",
                            );
                        }
                        let k = HLT_SKIPS.fetch_add(1, Ordering::AcqRel);
                        if k < 4 {
                            serial::write_line("boot: guest-UEFI HLT skip");
                        }
                        // firmware HLT insn_len 0 skip: nested iso=0
                        // skip_after_inject is false; skip_hlt alone
                        // parked CpuSleep at f4c3 (ataio=0).
                        if !skip_hlt() {
                            let hlt_rip = ops::vmread(GUEST_RIP).unwrap_or(0);
                            let extra = guest_uefi_firmware_hlt_insn_len0_skip(linux);
                            let _ = ops::vmwrite(GUEST_RIP, hlt_rip.wrapping_add(extra));
                        }
                        if linux {
                            // HLT VM-exits before retiring, so Blocking by STI
                            // stays set and the next IRQ cannot inject. RIP is
                            // already past HLT; clear that shadow. Activity
                            // stays 0 (Active) from the HLT exit.
                            let int_state =
                                ops::vmread(GUEST_INTERRUPTIBILITY_STATE).unwrap_or(0);
                            let next = guest_uefi_hlt_clear_interruptibility(int_state);
                            if next != int_state {
                                let _ = ops::vmwrite(GUEST_INTERRUPTIBILITY_STATE, next);
                            }
                        }
                        if !linux {
                            let _ = ops::vmwrite(
                                GUEST_ACTIVITY_STATE,
                                guest_uefi_firmware_hlt_activity_active(),
                            );
                        }
                        true
                    }
                } else {
                    false
                }
            }
            EXIT_REASON_EPT_VIOLATION => handle_ept(gpa, qual),
            EXIT_REASON_APIC_WRITE => {
                let offset = (qual & 0xFFF) as u32;
                let val = crate::devices::lapic_virt::vapic_read_reg(offset);
                crate::devices::lapic_virt::handle_apicv_write(offset, val);
                true
            }
            EXIT_REASON_EOI_INDUCED => {
                let vec = (qual & 0xFF) as u8;
                crate::devices::lapic_virt::handle_apicv_eoi_induced(vec);
                true
            }
            EXIT_REASON_APIC_ACCESS => {
                let offset = qual & 0xFFF;
                let access_type = (qual >> 12) & 0xF;
                match access_type {
                    0 | 1 => handle_xapic_ept(
                        crate::devices::lapic_virt::APIC_GPA + offset,
                        if access_type == 1 { 2 } else { 0 },
                    ),
                    _ => false,
                }
            }
            EXIT_REASON_CR_ACCESS => handle_cr(qual),
            EXIT_REASON_TPR_BELOW_THRESHOLD => true,
            EXIT_REASON_EXCEPTION_NMI => handle_exception_nmi(intr, rip, linear, qual),
            EXIT_REASON_EXTERNAL_INTERRUPT => true,
            EXIT_REASON_INTERRUPT_WINDOW => true,
            EXIT_REASON_PREEMPTION_TIMER => {
                crate::devices::guest_virtio_net::raise_deferred_tx_irq(cpu::rdtsc());
                // Iron 19b0c11: between tick 1024 (RIP still 0x1f6ba35 in
                // 32MiB) and 1280 (RIP 0x27e22d5 execute-from-zero) firmware
                // installed a 1GiB PDPTE. Split while RIP is still in RAM.
                // guest UART line-rate pace ticks skip the walk.
                let ram_hpa = RAM_HPA.load(Ordering::Acquire);
                let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0);
                if ovmf_should_split_low_ram_1g(
                    RAYNU_F_MODE.load(Ordering::Acquire),
                    RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire),
                    crate::devices::guest_hyperv::enabled(),
                ) && !UART_PACE_EXIT.load(Ordering::Acquire)
                    && ram_hpa != 0
                    && cr3 != 0
                    && !guest_uefi_rip_is_hole_execute(rip)
                {
                    guest_uefi_split_low_ram_1g(cr3, ram_hpa);
                }
                true
            }
            EXIT_REASON_XSETBV => handle_xsetbv(),
            // INVD / RDTSC / PAUSE / WBINVD — 2 bytes. INVLPG is skip-decoded
            // (variable length); empty fetch does not guess. Do not clear
            // CPU_BASED_INVLPG_EXITING (Xeon allowed0=1). Do not raise PIT on
            // Linux PAUSE (iron MADT stop). virtio MMIO / HLT / preempt still
            // raise so poll_idle jiffies can move after DRIVER_OK.
            13 | 16 | 40 | 54 => skip_cpuid_msr(),
            14 => skip_invlpg(),
            // linux unhandled nowait stop: MOV DR (29) / GDTR-IDTR (46) /
            // LDTR-TR (47) / INVPCID (58) / XSAVES (63) / XRSTORS (64)
            // skip via VMCS length so iron 1a2544d does not drop to E4 hold.
            // VMCS len 0 still tries skip_insn (high-half MOV DR).
            _ => {
                let linux = guest_uefi_linux_guest_active(
                    serial::linux_earlycon_share(),
                    guest_uefi_pf_should_deliver_to_guest(rip),
                    PF_LINUX_DELIVER.load(Ordering::Acquire) != 0,
                );
                let len = ops::vmread(VM_EXIT_INSTRUCTION_LEN).unwrap_or(0);
                if guest_uefi_linux_unhandled_try_skip(linux, len, basic) {
                    let k = LINUX_UNHANDLED_SKIP.fetch_add(1, Ordering::AcqRel);
                    if k < 8 {
                        serial::write_str_nowait(
                            "boot: guest-UEFI linux unhandled resume reason=0x",
                        );
                        write_hex_u32_nowait(reason);
                        serial::write_str_nowait(" len=");
                        write_dec_nowait(len);
                        serial::write_str_nowait(" rip=0x");
                        write_hex_nowait(rip);
                        serial::write_byte_nowait(b'\n');
                    }
                    skip_insn()
                } else {
                    false
                }
            }
        };
        // Checkpoint 3: the exit-reason dispatch returned. Arming is 4.
        crate::arch::host_smp::note_exit_phase(3);
        if resume {
            // Preemption (and any other resume) is not always an instruction
            // exit. CpuDeadLoop `pause` / `jmp $` never does I/O; skip those
            // so firmware can fall through. Delay `jcc` on I/O stays.
            // Iron `eb ec` + `leave; ret`: dump only. `aee545f` DXE-RAM
            // skip then #UD at 0x109d (same as 891eb5b). QEMU keeps eb f3.
            // Iron d5f9431: pause+jcc deadloop at 0x6e81ca only on
            // preemption (HPET +256 per 256 exits, no PCI/ATA).
            let skipped = if basic == EXIT_REASON_EXCEPTION_NMI {
                false
            } else if basic == EXIT_REASON_PREEMPTION_TIMER {
                let linux = guest_uefi_linux_guest_active(
                    serial::linux_earlycon_share(),
                    guest_uefi_pf_should_deliver_to_guest(rip),
                    PF_LINUX_DELIVER.load(Ordering::Acquire) != 0,
                );
                if guest_uefi_linux_preempt_deadloop_noskip(
                    linux,
                    crate::devices::ide_cdrom::product_iso_window_armed(),
                ) {
                    false
                } else {
                    skip_preempt_deadloop(linear, rip)
                }
            } else if guest_uefi_pf_should_deliver_to_guest(rip) {
                // Identity peek of high-half is empty or leftover DRAM.
                // Do not let firmware `eb f3` skip rewrite Linux RIP.
                false
            } else if slot::current_vcpu() != 0 {
                false
            } else if !guest_uefi_allow_skip_spin_short_jmp(
                linux_handoff,
                crate::devices::guest_hyperv::enabled(),
            ) {
                false
            } else {
                skip_spin_short_jmp(linear, rip)
            };
            if skipped {
                let k = SPIN_JMP_SKIPS.fetch_add(1, Ordering::AcqRel);
                if k < 8 {
                    serial::write_str("boot: guest-UEFI spin jmp skip insn=");
                    dump_low_ram_insn(linear);
                    serial::write_byte(b'\n');
                }
            } else if basic == EXIT_REASON_PREEMPTION_TIMER {
                let same = PREEMPT_SAME_RIP.load(Ordering::Acquire);
                if ASSERT_DEADLOOP_DUMP.load(Ordering::Acquire) == 0 && (same == 8 || same == 64)
                {
                    serial::write_str("boot: guest-UEFI preempt noskip same=");
                    write_dec(same as u64);
                    serial::write_str(" rip=0x");
                    write_hex(rip);
                    serial::write_str(" insn=");
                    dump_low_ram_insn(linear);
                    serial::write_byte(b'\n');
                }
            }
        }
        if resume
            && post_atapi_should_stop(
                DXE_PRINTED.load(Ordering::Acquire),
                n,
                DXE_AT_N.load(Ordering::Acquire),
                ATAPI_AT_N.load(Ordering::Acquire),
                crate::devices::ide_cdrom::sectors_read(),
                crate::devices::ide_cdrom::eltorito_catalog_read(),
                crate::devices::ide_cdrom::eltorito_boot_image_read(),
                eltorito_boot_evidence(
                    crate::devices::ide_cdrom::eltorito_catalog_read(),
                    crate::devices::ide_cdrom::eltorito_boot_image_read(),
                    eltorito_payload_ran(ELTORITO_COM_MATCH.load(Ordering::Acquire)),
                ),
            )
        {
            resume = false;
        }
    }

    if resume {
        drain_virtio_product_iso();
        if crate::arch::host_smp::this_core() != 0
            && slot::current_vcpu() == 0
            && crate::devices::lapic_virt::ap_request_pending()
        {
            crate::arch::host_smp::ap_hand_home(crate::arch::host_smp::REQ_SERVICE);
        }
        if slot::vcpus() > 1 {
            smp_service();
        }
        try_inject_guest_irq();
        if guest_uefi_poll_iso_install_ok(guest_uefi_host_hypervisor_present())
            && crate::devices::guest_virtio_blk::take_iso_install_ok()
        {
            serial::write_line_nowait(crate::mgmt::iso_install::M7_ISO_INSTALL_OK_MARKER);
        }
        arm_preempt_on_resume();
        let linux_cr2 = PF_LINUX_CR2.swap(0, Ordering::AcqRel);
        if linux_cr2 != 0 {
            // SAFETY: VMX-root; restore guest #PF linear after any host walk.
            // KANI-TARGET: guest-UEFI Linux #PF CR2 restore (outside Proven Core).
            cpu::write_cr2(linux_cr2);
        }
        CONTINUE_GUEST.store(true, Ordering::Release);
        // One guest on: a plain VMRESUME. More than one: the scheduler
        // decides who enters (ADR-022). A guest that halted with nothing
        // to deliver gives the CPU up at once.
        let mut idle_info = ops::vmread(VM_ENTRY_INTERRUPTION_INFO).unwrap_or(0);
        if vid_irq_deliverable_now() {
            idle_info |= 1 << 31;
        }
        guest_sched::resume(guest_sched::guest_idle(
            (reason & 0xFFFF) == EXIT_REASON_HLT,
            idle_info,
        ));
    }
    if serial::linux_earlycon_share() {
        serial::write_line_nowait("boot: guest-UEFI stop during earlycon share");
    }
    // linux unhandled nowait stop (iron 1a2544d Freeing initrd then
    // restore host xcr0; share hushes HV `write_str` stop n=).
    crate::mgmt::guest_stop::note_exit(
        reason,
        rip,
        n as u64,
        resume_cap as u64,
        tf,
        entry_fail,
        intr,
    );
    serial::write_str_nowait("boot: guest-UEFI stop n=");
    write_dec_nowait(n as u64);
    serial::write_str_nowait(" cap=");
    write_dec_nowait(resume_cap as u64);
    serial::write_str_nowait(" reason=0x");
    write_hex_u32_nowait(reason);
    serial::write_str_nowait(" rip=0x");
    write_hex_nowait(rip);
    serial::write_str_nowait(" tf=");
    write_dec_nowait(u64::from(tf));
    serial::write_str_nowait(" entry=");
    write_dec_nowait(u64::from(entry_fail));
    serial::write_str_nowait(" intr=0x");
    write_hex_nowait(intr);
    if tf {
        // Triple fault: the guest could not deliver its own #DF. Print the
        // state that decides deliverability (nested 5a9e8e4 after EBS).
        serial::write_str_nowait(" cr0=0x");
        write_hex_nowait(ops::vmread(GUEST_CR0).unwrap_or(0));
        serial::write_str_nowait(" cr3=0x");
        write_hex_nowait(ops::vmread(GUEST_CR3).unwrap_or(0));
        serial::write_str_nowait(" cr4=0x");
        write_hex_nowait(ops::vmread(GUEST_CR4).unwrap_or(0));
        serial::write_str_nowait(" cr2=0x");
        write_hex_nowait(cpu::read_cr2());
        serial::write_str_nowait(" rsp=0x");
        write_hex_nowait(ops::vmread(GUEST_RSP).unwrap_or(0));
        serial::write_str_nowait(" idtr=0x");
        write_hex_nowait(ops::vmread(GUEST_IDTR_BASE).unwrap_or(0));
        serial::write_str_nowait("/0x");
        write_hex_nowait(ops::vmread(GUEST_IDTR_LIMIT).unwrap_or(0));
        serial::write_str_nowait(" gdtr=0x");
        write_hex_nowait(ops::vmread(GUEST_GDTR_BASE).unwrap_or(0));
        serial::write_str_nowait(" tr=0x");
        write_hex_nowait(ops::vmread(GUEST_TR_BASE).unwrap_or(0));
        serial::write_str_nowait(" efer=0x");
        write_hex_nowait(ops::vmread(GUEST_IA32_EFER).unwrap_or(0));
    }
    serial::write_byte_nowait(b'\n');
    // Iron 2026-09-07: EBS hand-off turns earlycon share on, so this
    // blocking dump is dropped (COM2 went `oo` + `restore host xcr0` with
    // no `stop n=`). Skip it when share is on; the nowait line above is
    // the diagnostic. iso=0 / firmware keep the full dump.
    if !serial::linux_earlycon_share() {
    serial::write_str("boot: guest-UEFI stop n=");
    write_dec(n as u64);
    serial::write_str(" reason=0x");
    write_hex_u32(reason);
    serial::write_str(" rip=0x");
    write_hex(rip);
    serial::write_str(" left_sec=");
    write_dec(LEFT_SEC.load(Ordering::Acquire) as u64);
    serial::write_str(" pci=");
    write_dec(PCI_CONFIG_SEEN.load(Ordering::Acquire) as u64);
    serial::write_str(" com=");
    write_dec(COM_BYTES.load(Ordering::Acquire) as u64);
    serial::write_str(" past_sec=");
    write_dec(PAST_SEC_PRINTED.load(Ordering::Acquire) as u64);
    serial::write_str(" cd=");
    write_dec(crate::devices::ide_cdrom::is_visible() as u64);
    serial::write_str(" pci_ide=");
    write_dec(crate::devices::ide_cdrom::pci_enumerated() as u64);
    serial::write_str(" virtio=");
    write_dec(crate::devices::guest_virtio_blk::pci_enumerated() as u64);
    serial::write_str(" sectors=");
    write_dec(crate::devices::ide_cdrom::sectors_read() as u64);
    serial::write_str(" catalog=");
    write_dec(crate::devices::ide_cdrom::eltorito_catalog_read() as u64);
    serial::write_str(" bootimg=");
    write_dec(crate::devices::ide_cdrom::eltorito_boot_image_read() as u64);
    serial::write_str(" readlba=");
    write_dec(crate::devices::ide_cdrom::last_read_lba() as u64);
    serial::write_str(" elt=");
    write_dec(ELTORITO_PRINTED.load(Ordering::Acquire) as u64);
    serial::write_str(" packet=");
    write_dec(crate::devices::ide_cdrom::packet_commands() as u64);
    serial::write_str(" scsi=0x");
    write_hex_u32(u32::from(crate::devices::ide_cdrom::last_scsi()));
    serial::write_str(" ata=0x");
    write_hex_u32(u32::from(crate::devices::ide_cdrom::last_ata_cmd()));
    serial::write_str(" ataio=");
    write_dec(crate::devices::ide_cdrom::ata_io_accesses() as u64);
    serial::write_str(" cmdwr=");
    write_dec(crate::devices::ide_cdrom::pci_cmd_writes() as u64);
    serial::write_str(" pcicmd=0x");
    write_hex(u64::from(crate::devices::ide_cdrom::pci_cmd()));
    serial::write_str(" wr=0x");
    write_hex(u64::from(crate::devices::ide_cdrom::last_pci_cmd_wr()));
    serial::write_str(" seq=");
    let seq_n = crate::devices::ide_cdrom::pci_cmd_writes().min(8);
    for i in 0..seq_n {
        if i > 0 {
            serial::write_str(",");
        }
        write_hex(u64::from(crate::devices::ide_cdrom::pci_cmd_wr_at(i as usize)));
    }
    serial::write_str(" unh=");
    write_dec(IO_UNHANDLED_N.load(Ordering::Acquire) as u64);
    serial::write_str(" plat=");
    write_dec(crate::devices::guest_platform::platform_memory_served() as u64);
    serial::write_str(" dxe=");
    write_dec(DXE_PRINTED.load(Ordering::Acquire) as u64);
    serial::write_str(" cf8=0x");
    write_hex_u32(LAST_CF8.load(Ordering::Acquire));
    serial::write_str(" cf8en=0x");
    write_hex_u32(LAST_CF8_EN.load(Ordering::Acquire));
    serial::write_str(" cf8ide=0x");
    write_hex_u32(LAST_CF8_IDE.load(Ordering::Acquire));
    serial::write_str(" romwr=0x");
    write_hex_u32(crate::devices::ide_cdrom::last_pci_rom_wr());
    serial::write_str(" ret=0x");
    write_hex(note_hlt_retaddr());
    serial::write_str(" rethx=0x");
    write_hex(note_hlt_callsite());
    serial::write_str(" port=0x");
    write_hex_u32(LAST_IO_PORT.load(Ordering::Acquire));
    serial::write_str(" bdfs=");
    write_dec(
        u64::from(PCI_BDF_SEEN0.load(Ordering::Acquire).count_ones())
            + u64::from(PCI_BDF_SEEN1.load(Ordering::Acquire).count_ones())
            + u64::from(PCI_BDF_SEEN2.load(Ordering::Acquire).count_ones())
            + u64::from(PCI_BDF_SEEN3.load(Ordering::Acquire).count_ones()),
    );
    serial::write_str(" hlt=");
    write_dec(HLT_SKIPS.load(Ordering::Acquire) as u64);
    serial::write_str(" spin=");
    write_dec(SPIN_JMP_SKIPS.load(Ordering::Acquire) as u64);
    serial::write_str(" cr=");
    write_dec(CR_ACCESSES.load(Ordering::Acquire) as u64);
    serial::write_str(" acpi=");
    write_dec(crate::devices::guest_platform::acpi_pm_timer_reads() as u64);
    serial::write_str(" ramr=");
    write_dec(RAM_REMAP_N.load(Ordering::Acquire) as u64);
    serial::write_str(" cmos=0x");
    write_hex_u32(u32::from(crate::devices::guest_platform::last_cmos_index()));
    serial::write_str(" hpet=");
    write_dec(HPET_TICKS.load(Ordering::Acquire) as u64);
    serial::write_str(" pre=");
    dump_low_ram_insn(linear.saturating_sub(16));
    serial::write_str(" insn=");
    dump_low_ram_insn(linear);
    serial::write_byte(b'\n');
    }
    // ADR-016 F2b: with the OVMF leg stopped and the slab/EPT/VMCS still
    // owned, run the RayNu-F test app on the same VMCS before leaving to E4.
    if crate::boot::raynu_f_flag::requested()
        && !RAYNU_F_RAN.swap(true, Ordering::AcqRel)
    {
        if n <= GUEST_UEFI_RAYNU_F_DIRECT_CAP {
            serial::write_line(M7_E5_RAYNU_F_DIRECT_NOTE);
        }
        raynu_f_launch_on_stopped_vmcs();
    }
    if phase_b_skip_ovmf_to_e4_now() {
        serial::write_line(M7_E5_PHASE_B_SKIP_OVMF_OK_MARKER);
        serial::write_line(M7_E5_PHASE_B_SKIP_OVMF_NOTE);
        crate::mgmt::iso_install::phase_b_continue_e4_for_spa();
    }
    leave_to_e4();
}

/// Printed when `raynuf.txt` stopped the OVMF leg at its first exit so
/// RayNu-F takes the VMCS without waiting for OVMF to fault or hit the cap.
pub const M7_E5_RAYNU_F_DIRECT_NOTE: &str =
    "boot: RayNu-F direct — OVMF leg bypassed at first exit (ADR-016; not ISO-INSTALL-OK)";

/// Printed when iron product ISO is present, `raynuf.txt` is absent, and
/// the retained-OVMF leg is skipped so E4 can take SPA Start. Host/COM2
/// evidence of the skip, **not** Phase B iron close. Not `ISO-INSTALL-OK`.
pub const M7_E5_PHASE_B_SKIP_OVMF_NOTE: &str =
    "boot: guest-UEFI skip OVMF — product ISO on CD; wait for SPA Start (Phase B; not ISO-INSTALL-OK)";

/// Host/COM2 marker for the Phase B skip. Not an iron close.
pub const M7_E5_PHASE_B_SKIP_OVMF_OK_MARKER: &str = "RAYNU-V-M7-PHASE-B-SKIP-OVMF-OK";

/// Runtime form of [`guest_uefi_phase_b_skip_ovmf_to_e4`].
#[cfg(target_os = "uefi")]
pub(super) fn phase_b_skip_ovmf_to_e4_now() -> bool {
    guest_uefi_phase_b_skip_ovmf_to_e4(
        crate::boot::raynu_f_flag::requested(),
        crate::devices::ide_cdrom::product_iso_window_armed(),
        RAYNU_F_RAN.load(Ordering::Acquire),
        guest_uefi_host_hypervisor_present(),
    )
}

/// Pure form of the host-stack guard check: every guard byte still reads
/// [`GUEST_UEFI_HOST_STACK_GUARD_BYTE`]. guest-UEFI host stack guard.
pub fn guest_uefi_host_stack_guard_ok(guard: &[u8]) -> bool {
    !guard.is_empty() && guard.iter().all(|&b| b == GUEST_UEFI_HOST_STACK_GUARD_BYTE)
}

/// Bytes the guest-UEFI host stack offers above `frame_bytes` of a single
/// exit's deepest frame (negative = overflow into the guard/VMCS). Pure
/// form so host tests pin the F7 `59ac070` arithmetic: 81,024 bytes on a
/// 16 KiB stack overflowed by ~64 KiB; on 32 pages it fits.
pub fn guest_uefi_host_stack_headroom(stack_pages: u64, frame_bytes: u64) -> i64 {
    (stack_pages * 4096) as i64 - frame_bytes as i64
}

/// RayNu-F wall cap: elapsed ms since `start_tsc` at `tsc_hz` (0 Hz → the
/// 1 GHz fallback the service clock also uses). Pure; host-tested.
pub fn raynu_f_wall_elapsed_ms(start_tsc: u64, now_tsc: u64, tsc_hz: u64) -> u64 {
    let hz = if tsc_hz == 0 { 1_000_000_000 } else { tsc_hz };
    let d = now_tsc.saturating_sub(start_tsc);
    (d / hz).saturating_mul(1000) + ((d % hz).saturating_mul(1000)) / hz
}

/// True when the RayNu-F firmware phase has run longer than `cap_s` seconds.
/// The exit **count** is not the bound (iron `975f8fc`: GRUB's menu poll
/// loop made 1 M exits in under 2 s); this is.
pub fn raynu_f_wall_cap_hit(start_tsc: u64, now_tsc: u64, tsc_hz: u64, cap_s: u64) -> bool {
    start_tsc != 0 && raynu_f_wall_elapsed_ms(start_tsc, now_tsc, tsc_hz) > cap_s.saturating_mul(1000)
}

/// True when this exit index should sample `rdtsc` for the wall cap.
pub fn raynu_f_wall_check_due(n: u32) -> bool {
    n & RAYNU_F_WALL_CHECK_MASK == 0
}

/// True when the private VMCS revision still matches `IA32_VMX_BASIC`.
/// A dirty canary with a matching revision can still `VMRESUME`.
pub fn host_vmcs_revision_ok() -> bool {
    #[cfg(target_os = "uefi")]
    {
        guest_uefi_host_vmcs_revision_ok()
    }
    #[cfg(not(target_os = "uefi"))]
    {
        true
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn guest_uefi_host_vmcs_revision_ok() -> bool {
    let vmcs = unsafe { *SAVED_VMCS.p() };
    if vmcs == 0 {
        return false;
    }
    let rev_seen = unsafe { core::ptr::read_volatile(vmcs as *const u32) };
    let rev_want = (unsafe { cpu::rdmsr(IA32_VMX_BASIC) } & 0x7FFF_FFFF) as u32;
    rev_seen == rev_want
}

/// True when the guard page below the host stack is untouched (or not armed).
pub fn host_stack_guard_intact() -> bool {
    #[cfg(target_os = "uefi")]
    {
        guest_uefi_host_stack_guard_intact()
    }
    #[cfg(not(target_os = "uefi"))]
    {
        true
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn guest_uefi_host_stack_guard_intact() -> bool {
    let guard = HOST_STACK_GUARD.load(Ordering::Acquire);
    if guard == 0 {
        return true;
    }
    // SAFETY: HV-owned identity-mapped guard page(s) written at launch.
    // KANI-TARGET: guest-UEFI host stack guard read (outside Proven Core).
    let bytes = unsafe {
        core::slice::from_raw_parts(
            guard as *const u8,
            (GUEST_UEFI_HOST_STACK_GUARD_PAGES * 4096) as usize,
        )
    };
    guest_uefi_host_stack_guard_ok(bytes)
}

/// One line naming which VMX instruction refused the private VMCS on the
/// RayNu-F launch path and why it plausibly did (iron `59ac070`: the
/// revision dword no longer matched `IA32_VMX_BASIC` after a host-stack
/// overflow). RayNu-F launch VMCS fail.
#[cfg(target_os = "uefi")]
pub(super) fn raynu_f_launch_vmcs_fail(which: &str, rev_seen: u32, rev_want: u32, guard_ok: bool) {
    serial::write_str("boot: RayNu-F launch failed: ");
    serial::write_str(which);
    serial::write_str(" rev=0x");
    write_hex_u32(rev_seen);
    serial::write_str(" want=0x");
    write_hex_u32(rev_want);
    serial::write_str(" guard=");
    serial::write_str(if guard_ok { "ok" } else { "BREACHED" });
    serial::write_line(" (F2b/F7; guest-UEFI host stack guard; not ISO-INSTALL-OK)");
}

/// Phase B: SPA product-ISO start. Arms RayNu-F (same latch as `raynuf.txt`).
/// Firmware: takes the stopped guest-UEFI VMCS; never falls through to SHELL.
/// Missing slab / already-ran → return to the coexist scheduler (G0).
/// Host: arms the flag only. Never prints `ISO-INSTALL-OK`.
pub fn try_spa_product_iso_start() {
    crate::boot::raynu_f_flag::request_from_spa();
    #[cfg(target_os = "uefi")]
    unsafe {
        try_spa_product_iso_start_firmware();
    }
}

/// A Start is waiting for a guest slot. The idle loop boots it.
pub fn guest_start_waiting() -> bool {
    if !crate::arch::host_smp::assert_core0("guest_start_waiting") {
        return false;
    }
    #[cfg(target_os = "uefi")]
    {
        guest_sched::start_waiting()
    }
    #[cfg(not(target_os = "uefi"))]
    {
        false
    }
}

/// Lab only (`twoguest.txt` on the ESP): boot the retained product ISO in
/// slot 1 beside the first guest. Nested QEMU has no PERC catalog to start
/// a second guest from. Host and iron do nothing with it.
pub fn request_second_lab_guest() {
    #[cfg(target_os = "uefi")]
    {
        guest_sched::request_lab_start(1);
    }
}

/// Guest switches since boot (ADR-022). Host builds return 0.
pub fn guest_switches() -> u64 {
    #[cfg(target_os = "uefi")]
    {
        guest_sched::switches()
    }
    #[cfg(not(target_os = "uefi"))]
    {
        0
    }
}

/// No guest is on the CPU: boot the first slot that has a Start waiting.
/// Host does nothing. Called from the idle loops; returns when no slot is
/// waiting or the waiting slot could not boot.
pub fn relaunch_perc_guest_from_spa() {
    #[cfg(target_os = "uefi")]
    unsafe {
        guest_sched::start_pending_from_idle();
    }
}
