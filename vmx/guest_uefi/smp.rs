#[allow(unused_imports)]
use super::*;

/// Core-0 stop summary staging. Fixed, `no_std`, no heap. Overflow saturates.
pub const STOP_LOG_CAP: usize = 4096;

pub struct StopLogBuf {
    buf: [u8; STOP_LOG_CAP],
    len: usize,
}

impl StopLogBuf {
    pub const fn new() -> Self {
        Self {
            buf: [0; STOP_LOG_CAP],
            len: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    pub fn push_byte(&mut self, b: u8) {
        if self.len < STOP_LOG_CAP {
            self.buf[self.len] = b;
            self.len += 1;
        }
    }

    pub fn push_str(&mut self, s: &str) {
        for &b in s.as_bytes() {
            self.push_byte(b);
        }
    }

    pub fn push_line(&mut self, s: &str) {
        self.push_str(s);
        self.push_byte(b'\n');
    }

    pub fn push_dec(&mut self, mut n: u64) {
        if n == 0 {
            self.push_byte(b'0');
            return;
        }
        let mut tmp = [0u8; 20];
        let mut i = 20;
        while n > 0 && i > 0 {
            i -= 1;
            tmp[i] = b'0' + (n % 10) as u8;
            n /= 10;
        }
        for &b in &tmp[i..] {
            self.push_byte(b);
        }
    }

    pub fn push_hex(&mut self, mut n: u64) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        if n == 0 {
            self.push_byte(b'0');
            return;
        }
        let mut tmp = [0u8; 16];
        let mut i = 16;
        while n > 0 && i > 0 {
            i -= 1;
            tmp[i] = HEX[(n & 0xF) as usize];
            n >>= 4;
        }
        for &b in &tmp[i..] {
            self.push_byte(b);
        }
    }
}

struct StopLogCell(core::cell::UnsafeCell<StopLogBuf>);

// SAFETY: Core 0 is the only writer. Staging runs with sibling APs collapsed.
unsafe impl Sync for StopLogCell {}

static STOP_LOG: StopLogCell = StopLogCell(core::cell::UnsafeCell::new(StopLogBuf::new()));
static STOP_STAGING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn stop_log_core0() -> bool {
    crate::arch::host_smp::this_core() == 0
}

fn stop_log() -> &'static mut StopLogBuf {
    // SAFETY: callers return before this unless `this_core() == 0`.
    unsafe { &mut *STOP_LOG.0.get() }
}

pub fn stop_log_push_str(s: &str) {
    if !stop_log_core0() {
        return;
    }
    stop_log().push_str(s);
}

pub fn stop_log_push_dec(n: u64) {
    if !stop_log_core0() {
        return;
    }
    stop_log().push_dec(n);
}

pub fn stop_log_push_line(s: &str) {
    if !stop_log_core0() {
        return;
    }
    stop_log().push_line(s);
}

/// Begin staging the stop summary. Later host serial bytes land in the buffer.
pub fn stop_log_begin() {
    if !stop_log_core0() {
        return;
    }
    stop_log().clear();
    STOP_STAGING.store(true, core::sync::atomic::Ordering::Release);
}

/// End staging. Core 0 only. The buffer stays until [`stop_log_take`].
pub fn stop_log_end() {
    if !stop_log_core0() {
        return;
    }
    STOP_STAGING.store(false, core::sync::atomic::Ordering::Release);
}

pub fn stop_log_staging() -> bool {
    STOP_STAGING.load(core::sync::atomic::Ordering::Acquire)
        && crate::arch::host_smp::this_core() == 0
}

/// Called from host serial while staging. No UART I/O.
pub fn stop_log_byte(b: u8) {
    if stop_log_staging() {
        stop_log().push_byte(b);
    }
}

pub fn stop_log_staged() -> bool {
    if !stop_log_core0() {
        return false;
    }
    stop_log().len() != 0
}

/// Copy staged bytes out and clear the buffer. Staging ends.
pub fn stop_log_take(out: &mut [u8]) -> usize {
    if !stop_log_core0() {
        return 0;
    }
    STOP_STAGING.store(false, core::sync::atomic::Ordering::Release);
    let log = stop_log();
    let n = log.len().min(out.len());
    out[..n].copy_from_slice(&log.as_bytes()[..n]);
    log.clear();
    n
}

/// Drain the staged stop summary to COM2. Core 0 only. No-op when empty.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn emit_pending_stop_summary() {
    if crate::arch::host_smp::this_core() != 0 {
        return;
    }
    if !stop_log_staged() && !stop_log_staging() {
        return;
    }
    let _ = serial::flush_guest_tx();
    let mut buf = [0u8; STOP_LOG_CAP];
    let n = stop_log_take(&mut buf);
    if n == 0 {
        return;
    }
    let mut off = 0usize;
    while off < n {
        let mut end = (off + 256).min(n);
        while end > off && end < n && (buf[end] & 0xC0) == 0x80 {
            end -= 1;
        }
        if end == off {
            end = (off + 1).min(n);
        }
        if let Ok(s) = core::str::from_utf8(&buf[off..end]) {
            serial::write_str_nowait(s);
        } else {
            for &b in &buf[off..end] {
                serial::write_byte_nowait(b);
            }
        }
        let _ = serial::flush_guest_tx();
        off = end;
    }
}

#[cfg(not(target_os = "uefi"))]
pub(super) unsafe fn emit_pending_stop_summary() {}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn ap_start(v: usize, page: u8) {
    if !crate::arch::host_smp::assert_core0("ap_start") {
        return;
    }
    let s = slot::current();
    let sender = *SAVED_VMCS.p();
    let ap = *SAVED_VMCS.p_at(s, v);
    if sender == 0 || ap == 0 {
        ap_fail(sender, v);
        return;
    }
    let read = |enc: u64| ops::vmread(enc);
    let Ok(eptp) = read(EPT_POINTER) else { ap_fail(sender, v); return; };
    let Ok(io_a) = read(IO_BITMAP_A) else { ap_fail(sender, v); return; };
    let Ok(io_b) = read(IO_BITMAP_B) else { ap_fail(sender, v); return; };
    let Ok(msr_bmp) = read(MSR_BITMAP) else { ap_fail(sender, v); return; };
    let Ok(pin) = read(PIN_BASED_VM_EXEC_CONTROL) else { ap_fail(sender, v); return; };
    let Ok(primary) = read(PRIMARY_PROC_BASED_VM_EXEC_CONTROL) else { ap_fail(sender, v); return; };
    let Ok(secondary) = read(SECONDARY_VM_EXEC_CONTROL) else { ap_fail(sender, v); return; };
    let Ok(exc) = read(EXCEPTION_BITMAP) else { ap_fail(sender, v); return; };
    let Ok(pf_mask) = read(PAGE_FAULT_ERROR_CODE_MASK) else { ap_fail(sender, v); return; };
    let Ok(pf_match) = read(PAGE_FAULT_ERROR_CODE_MATCH) else { ap_fail(sender, v); return; };
    let Ok(cr0m) = read(CR0_GUEST_HOST_MASK) else { ap_fail(sender, v); return; };
    let Ok(cr4m) = read(CR4_GUEST_HOST_MASK) else { ap_fail(sender, v); return; };
    let Ok(exit_ctl) = read(VM_EXIT_CONTROLS) else { ap_fail(sender, v); return; };
    let Ok(entry_ctl) = read(VM_ENTRY_CONTROLS) else { ap_fail(sender, v); return; };
    let Ok(tsc_off) = read(VMCS_TSC_OFFSET) else { ap_fail(sender, v); return; };
    let scratch = *AP_SCRATCH.p();
    let host_rsp = HOST_RSP_SHARED.load(Ordering::Acquire);
    if setup_guest_uefi_vmcs(
        ap,
        host_rsp,
        scratch[0],
        scratch[1],
        eptp,
        Some(io_a),
        Some(io_b),
        Some(msr_bmp), false,
    )
    .is_err()
    {
        ap_fail(sender, v);
        return;
    }
    let primary = ap_mirror_primary(primary);
    let entry_ctl = ap_mirror_entry(entry_ctl);
    let writes = [
        (PIN_BASED_VM_EXEC_CONTROL, pin),
        (PRIMARY_PROC_BASED_VM_EXEC_CONTROL, primary),
        (SECONDARY_VM_EXEC_CONTROL, secondary),
        (EXCEPTION_BITMAP, exc),
        (PAGE_FAULT_ERROR_CODE_MASK, pf_mask),
        (PAGE_FAULT_ERROR_CODE_MATCH, pf_match),
        (CR0_GUEST_HOST_MASK, cr0m),
        (CR4_GUEST_HOST_MASK, cr4m),
        (VM_EXIT_CONTROLS, exit_ctl),
        (VM_ENTRY_CONTROLS, entry_ctl),
        (VMCS_TSC_OFFSET, tsc_off),
        (EPT_POINTER, eptp),
        (IO_BITMAP_A, io_a),
        (IO_BITMAP_B, io_b),
        (MSR_BITMAP, msr_bmp),
    ];
    for (enc, val) in writes {
        if ops::vmwrite(enc, val).is_err() {
            ap_fail(sender, v);
            return;
        }
    }
    let (sel, base, rip) = sipi_entry(page);
    if ops::vmwrite(GUEST_CS_SELECTOR, u64::from(sel)).is_err()
        || ops::vmwrite(GUEST_CS_BASE, base).is_err()
        || ops::vmwrite(GUEST_RIP, rip).is_err()
    {
        ap_fail(sender, v);
        return;
    }
    if !b13d19_arm_ap_vmcs(s, v, primary, secondary) { ap_fail(sender, v); return; }
    slot::with_vcpu(s, v, || {
        crate::devices::lapic_virt::reset();
        b13d19_ap_shadow_after_reset(s, v, primary);
        if secondary & u64::from(SECONDARY_VIRTUAL_INTR_DELIVERY) != 0 {
            crate::devices::lapic_virt::set_apicv(s, v, true);
            let gis = u64::from(crate::devices::lapic_virt::guest_intr_status_seed(s, v));
            let _ = ops::vmwrite(GUEST_INTR_STATUS, gis);
        }
        let reinject_clear = 0u32;
        REINJECT_INFO.store(reinject_clear, Ordering::Release);
        LINUX_EXC_INJECT.store(false, Ordering::Release);
        PF_LINUX_CR2.store(0, Ordering::Release);
        LAST_PREEMPT_RIP.store(u64::MAX, Ordering::Release);
        PREEMPT_SAME_RIP.store(0, Ordering::Release);
        PREEMPT_UART_PACED.store(false, Ordering::Release);
        LAPIC_WAKE_PACE.store(false, Ordering::Release);
        b13d10_reset_vcpu(v);
        UART_PACE_EXIT.store(false, Ordering::Release);
        PREEMPT_TICK_TAKEN.store(false, Ordering::Release);
        PREEMPT_SHARED_ARMED.store(false, Ordering::Release);
        AP_SAW_EXIT.store(false, Ordering::Release);
        AP_SAW_LONG.store(false, Ordering::Release);
    });
    if ops::vmptrld(sender).is_err() {
        serial::write_line_nowait(
            "boot: B7 VMPTRLD refused the sender VMCS (ADR-023; not ISO-INSTALL-OK)",
        );
        leave_to_e4();
    }
    guest_sched::ap_unit_ready(s, v, cpu::rdtsc());
    AP_NEEDS_LAUNCH.at(s, v).store(true, Ordering::Release);
    AP_STATE.at(s, v).store(AP_RUNNING, Ordering::Release);
    slot::set_vcpu_up(s, v, true);
    place_running_vcpu(s, v, ap);
    crate::audit::integrity::record_event(AuditEvent::VmcsCreated {
        vcpu_id: ((s as u32) << 8) | v as u32,
        vmcs_id: ap,
    });
    serial::write_str_nowait("boot: B7 vcpu ");
    write_dec_nowait(v as u64);
    serial::write_str_nowait(" start page=0x");
    write_hex_nowait(u64::from(page));
    serial::write_line_nowait(" (INIT then SIPI; ADR-023; not ISO-INSTALL-OK)");
    b13d6_note_win_hit(&B13D6_HIT_AP, "ap");
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn smp_service() {
    if !crate::arch::host_smp::on_core0() {
        return;
    }
    if crate::arch::host_smp::running_remote(crate::arch::host_smp::this_core()) {
        return;
    }
    let s = slot::current();
    for v in 1..slot::vcpus() {
        if crate::devices::lapic_virt::take_ap_init(v) {
            ap_init(v);
        }
        if let Some(page) = crate::devices::lapic_virt::take_ap_sipi(v) {
            if AP_STATE.at(s, v).load(Ordering::Acquire) == AP_WAIT_SIPI {
                ap_start(v, page);
            }
        }
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn ap_breadcrumb(reason: u32, rip: u64) {
    let s = slot::current();
    let v = slot::current_vcpu();
    if !AP_SAW_EXIT.at(s, v).swap(true, Ordering::AcqRel) {
        serial::write_str_nowait("boot: B7 vcpu ");
        write_dec_nowait(v as u64);
        serial::write_str_nowait(" first exit reason=0x");
        write_hex_nowait(u64::from(reason));
        serial::write_str_nowait(" rip=0x");
        write_hex_nowait(rip);
        serial::write_byte_nowait(b'\n');
    }
    let efer = ops::vmread(GUEST_IA32_EFER).unwrap_or(0);
    if efer & (1 << 10) != 0 && !AP_SAW_LONG.at(s, v).swap(true, Ordering::AcqRel) {
        serial::write_str_nowait("boot: B7 vcpu ");
        write_dec_nowait(v as u64);
        serial::write_line_nowait(" long mode");
    }
}

/// HPET main-counter step for this VM-exit.
///
/// INVARIANTS:
/// - Preemption / HLT / ACPI PM / HPET-EPT use [`crate::devices::guest_platform::HPET_MAIN_STEP`] (~1s)
/// - CPUID / RDMSR / WRMSR / non-HPET EPT use [`crate::devices::guest_platform::HPET_INSN_STEP`] (~1ms)
/// - UART COM I/O uses [`guest_uefi_hpet_uart_tsc_step`] (host TSC delta, capped)
/// - PCI config and ATA I/O stay 0
///
/// VERIFICATION: L1 (host tests)
pub fn guest_uefi_hpet_step_for_exit(basic: u32, hpet_ept: bool, acpi_io: bool) -> u64 {
    const CPUID: u32 = 10;
    const HLT: u32 = 12;
    const MSR_READ: u32 = 31;
    const MSR_WRITE: u32 = 32;
    const EPT: u32 = 48;
    const PREEMPT: u32 = 52;
    if basic == PREEMPT || basic == HLT || acpi_io || (basic == EPT && hpet_ept) {
        crate::devices::guest_platform::HPET_MAIN_STEP
    } else if basic == CPUID || basic == MSR_READ || basic == MSR_WRITE || basic == EPT {
        crate::devices::guest_platform::HPET_INSN_STEP
    } else {
        0
    }
}

/// HPET ticks for a COM1/COM2 I/O VM-exit from host TSC delta.
///
/// INVARIANTS:
/// - Not a fixed 1 ms (`HPET_INSN_STEP`); printk does several in/out per char
/// - One exit injects at most [`crate::devices::guest_platform::HPET_UART_IO_STEP_CAP`]
/// - PCI/ATA I/O does not call this
///
/// VERIFICATION: L1 (host tests)
pub fn guest_uefi_hpet_uart_tsc_step(tsc_delta: u64) -> u64 {
    crate::devices::guest_platform::hpet_ticks_from_tsc_delta(tsc_delta)
}

/// Earlier of two optional TSC deadlines.
pub(super) fn min_deadline(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

/// Apply a local-APIC deadline to a preemption count (ADR-025).
/// A halt that woke on the timer asks for one paced tick.
/// ADR-028 P1-B also clamps to the earliest Hyper-V STIMER deadline.
#[cfg(target_os = "uefi")]
pub(super) fn lapic_clamp_arm(value: u32, paced: bool, shift: u32) -> (u32, bool) {
    let wake = LAPIC_WAKE_PACE.swap(false, Ordering::AcqRel);
    let live = crate::devices::guest_platform::linux_clock_live();
    let now = cpu::rdtsc();
    let stimer = crate::devices::guest_hyperv::next_stimer_deadline_tsc_for(
        slot::current(),
        slot::current_vcpu(),
        now,
    );
    let deadline = if live || wake || stimer.is_some() {
        min_deadline(
            if live || wake {
                crate::devices::lapic_virt::next_deadline_tsc()
            } else {
                None
            },
            stimer,
        )
    } else {
        None
    };
    guest_uefi_lapic_preempt_clamp(value, paced, now, deadline, shift, wake, live || stimer.is_some())
}

/// Re-arm the VMX preemption timer for the next resume.
///
/// Nominal: [`PREEMPT_RELOAD`] ticks (live HPET / PIT cadence) measured
/// against a wall-clock deadline ([`guest_uefi_preempt_nominal_due`]) that
/// survives un-paced resumes. The countdown used to restart at every
/// resume, so a guest exiting more often than one reload never saw a
/// preemption exit and `raise_pit` never ran (M8.9 PIT wall deadline).
/// While [`guest_uefi_uart_pace_wanted`] the value is clamped to
/// [`guest_uefi_uart_pace_ticks`] so the shared guest TX ring drains toward
/// iDRAC SOL at the port's pace with no help from guest exits; the nominal
/// tick keeps its deadline through the clamps ([`guest_uefi_preempt_arm`]).
/// Host-side timer only — no guest state is touched (ADR-016).
/// guest UART line-rate pace. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) fn arm_preempt_on_resume() {
    crate::arch::host_smp::note_exit_phase(4);
    if slot::current_vcpu() != 0 {
        let shift = PREEMPT_SHIFT.load(Ordering::Acquire);
        let ticks = guest_sched::clamp_ticks(shift)
            .map(u64::from)
            .unwrap_or(VMX_PREEMPTION_TIMER_TICKS);
        let (ticks, paced) = lapic_clamp_arm(ticks as u32, true, shift);
        // SAFETY: VMX root, the AP's VMCS is current. Scheduling ticks only.
        // KANI-TARGET: AP preemption timer (outside Proven Core).
        let _ = unsafe { ops::vmwrite(VMX_PREEMPTION_TIMER_VALUE, u64::from(ticks)) };
        PREEMPT_UART_PACED.store(paced, Ordering::Release);
        return;
    }
    let reload = PREEMPT_RELOAD.load(Ordering::Acquire);
    UART_PACE_EXIT.store(false, Ordering::Release);
    let real_tick = PREEMPT_TICK_TAKEN.swap(false, Ordering::AcqRel);
    let shift = PREEMPT_SHIFT.load(Ordering::Acquire);
    if let Some(quantum) = guest_sched::clamp_ticks(shift) {
        // More than one guest is on (ADR-022). The timer is also the
        // scheduler's clock, so no guest runs past its quantum, and the
        // nominal tick keeps a wall deadline so time spent off the CPU
        // does not cost this guest its HPET/PIT cadence.
        let now = cpu::rdtsc();
        let pace = guest_uefi_uart_pace_wanted(
            serial::linux_earlycon_share(),
            crate::devices::ide_cdrom::product_iso_window_armed(),
            serial::guest_tx_len(),
        );
        let nominal = if reload == 0 {
            VMX_PREEMPTION_TIMER_TICKS as u32
        } else {
            reload
        };
        let uart = if pace {
            Some(guest_uefi_uart_pace_ticks(crate::boot::raynu_f_flag::tsc_hz(), shift))
        } else {
            None
        };
        let (value, paced, due) = guest_sched::shared_preempt_arm(
            nominal,
            PREEMPT_NOMINAL_DUE_TSC.load(Ordering::Acquire),
            now,
            shift,
            real_tick,
            uart,
            quantum,
        );
        PREEMPT_NOMINAL_DUE_TSC.store(due, Ordering::Release);
        let (value, paced) = lapic_clamp_arm(value, paced, shift);
        PREEMPT_UART_PACED.store(paced, Ordering::Release);
        PREEMPT_SHARED_ARMED.store(true, Ordering::Release);
        // SAFETY: VMX-root with this guest's VMCS current (resume path or
        // the scheduler's switch-in). KANI-TARGET: guest-UEFI preemption
        // timer arm, shared CPU (outside Proven Core).
        let _ = unsafe { ops::vmwrite(VMX_PREEMPTION_TIMER_VALUE, u64::from(value)) };
        return;
    }
    if PREEMPT_SHARED_ARMED.swap(false, Ordering::AcqRel) && reload == 0 {
        // The guest has the CPU to itself again and takes no nominal
        // arming of its own: put back the value its VMCS held.
        PREEMPT_NOMINAL_DUE_TSC.store(0, Ordering::Release);
        // SAFETY: as above. KANI-TARGET: guest-UEFI preemption timer
        // restore after sharing (outside Proven Core).
        let _ = unsafe { ops::vmwrite(VMX_PREEMPTION_TIMER_VALUE, VMX_PREEMPTION_TIMER_TICKS) };
    }
    if reload == 0 {
        let (value, paced) = lapic_clamp_arm(u32::MAX, false, shift);
        if paced || value != u32::MAX {
            PREEMPT_UART_PACED.store(paced, Ordering::Release);
            // SAFETY: VMX-root, this guest's VMCS is current. One tick when
            // the local-APIC deadline is already due. KANI-TARGET: B9
            // preemption clamp with no nominal reload (outside Proven Core).
            let _ = unsafe { ops::vmwrite(VMX_PREEMPTION_TIMER_VALUE, u64::from(value)) };
        } else {
            PREEMPT_UART_PACED.store(false, Ordering::Release);
        }
        return;
    }
    let now = cpu::rdtsc();
    let pace = guest_uefi_uart_pace_wanted(
        serial::linux_earlycon_share(),
        crate::devices::ide_cdrom::product_iso_window_armed(),
        serial::guest_tx_len(),
    );
    let due = guest_uefi_preempt_nominal_due(
        PREEMPT_NOMINAL_DUE_TSC.load(Ordering::Acquire),
        now,
        reload,
        shift,
    );
    PREEMPT_NOMINAL_DUE_TSC.store(due, Ordering::Release);
    let (value, paced) = if pace {
        guest_uefi_preempt_arm(
            reload,
            true,
            guest_uefi_uart_pace_ticks(crate::boot::raynu_f_flag::tsc_hz(), shift),
            now,
            due,
            shift,
        )
    } else {
        (guest_uefi_preempt_unpaced_value(reload, now, due, shift), false)
    };
    let (value, paced) = lapic_clamp_arm(value, paced, shift);
    PREEMPT_UART_PACED.store(paced, Ordering::Release);
    // SAFETY: VMX-root with the guest-UEFI VMCS current (called from the
    // resume path only). KANI-TARGET: guest-UEFI preemption timer arm
    // (outside Proven Core).
    let _ = unsafe { ops::vmwrite(VMX_PREEMPTION_TIMER_VALUE, u64::from(value)) };
    if paced
        && UART_PACE_LOG
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    {
        serial::write_str_nowait("boot: guest-UEFI guest UART line-rate pace ticks=");
        write_dec_nowait(u64::from(value));
        serial::write_str_nowait(" fifo=");
        write_dec_nowait(u64::from(serial::com2_fifo()));
        serial::write_str_nowait(" (ring drains on the preemption timer; not ISO-INSTALL-OK)\n");
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn tick_hpet_on_exit(basic: u32, gpa: u64, qual: u64) {
    // Before the sink/UART-pace returns. A paced exit is still the only
    // tick poll_idle gets, and the installed disk has no product ISO.
    let preempt_or_hlt =
        basic == EXIT_REASON_PREEMPTION_TIMER || basic == EXIT_REASON_HLT;
    let linux_up = serial::linux_earlycon_share() || serial::linux_high_half();
    if preempt_or_hlt
        && (crate::devices::ide_cdrom::product_iso_window_armed()
            || guest_uefi_linux_idle_polls_lapic(linux_up, true))
    {
        let _ = crate::devices::lapic_virt::poll_timer_expiry();
        crate::devices::guest_platform::poll_hpet_timers();
        if crate::devices::guest_platform::poll_rtc_timer() {
            b13d9_note_win_rtc_irq();
        }
        let _ = crate::devices::guest_hyperv::poll_stimer_expiry();
        if linux_up {
            let _ = crate::devices::lapic_virt::relatch_if_idle(cpu::rdtsc());
        }
    }
    if crate::devices::guest_platform::linux_clock_live() {
        let now = cpu::rdtsc();
        let hz = crate::boot::raynu_f_flag::tsc_hz();
        let sink = SINK_HPA.load(Ordering::Acquire);
        if sink != 0 {
            // SAFETY: 2 MiB exclusive sink allocated at launch. Every vCPU
            // exit writes the same main counter; the monitor serializes it.
            // KANI-TARGET: B9 live HPET main counter (outside Proven Core).
            let v = crate::devices::guest_platform::hpet_live_sink(
                unsafe { core::slice::from_raw_parts_mut(sink as *mut u8, 2 * 1024 * 1024) },
                now,
                hz,
            );
            if v != 0 {
                HPET_TICKS.fetch_add(1, Ordering::AcqRel);
            }
        }
        let preempt_or_hlt =
            basic == EXIT_REASON_PREEMPTION_TIMER || basic == EXIT_REASON_HLT;
        if crate::devices::guest_platform::linux_pit_edge(now) == Some(true)
            && crate::devices::ide_cdrom::product_iso_window_armed()
            && preempt_or_hlt
            && serial::linux_earlycon_share()
        {
            linux_prefer_pit_until_driver_ok();
            let overlay = crate::devices::guest_serial_answer::apk_overlay_needs_pit();
            let need = crate::devices::guest_virtio_blk::virtio_needs_pit_over_uart();
            if basic == EXIT_REASON_PREEMPTION_TIMER
                || (basic == EXIT_REASON_HLT
                    && guest_uefi_linux_hlt_prefer_pit_during_apk(true, true, need, overlay))
            {
                linux_prefer_pit_during_apk();
            }
        }
        return;
    }
    if slot::current_vcpu() != 0 {
        return;
    }
    let sink = SINK_HPA.load(Ordering::Acquire);
    if sink == 0 {
        return;
    }
    // guest UART line-rate pace: not a time tick.
    if UART_PACE_EXIT.load(Ordering::Acquire) {
        return;
    }
    let now = cpu::rdtsc();
    let prev = LAST_HPET_TSC.swap(now, Ordering::AcqRel);
    let tsc_delta = if prev == 0 {
        0
    } else {
        now.wrapping_sub(prev)
    };
    let port = io_port_from_qual(qual);
    let size = ((qual & 7) + 1) as u8;
    let acpi_io = basic == EXIT_REASON_IO_INSTRUCTION
        && crate::devices::guest_platform::is_acpi_pm_timer_io(port, size);
    let uart_io = basic == EXIT_REASON_IO_INSTRUCTION && is_com_uart_port(port);
    let step = if uart_io {
        let s = guest_uefi_hpet_uart_tsc_step(tsc_delta);
        if UART_HPET_LOG
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            serial::write_line(
                "boot: guest-UEFI UART HPET TSC delta (Stage 46; not ISO-INSTALL-OK)",
            );
        }
        s
    } else {
        guest_uefi_hpet_step_for_exit(
            basic,
            crate::devices::guest_platform::is_hpet_gpa(gpa),
            acpi_io,
        )
    };
    // SAFETY: 2 MiB exclusive sink allocated at launch.
    // KANI-TARGET: HPET tick in guest-UEFI sink (outside Proven Core).
    let v = crate::devices::guest_platform::hpet_tick_sink_by(
        unsafe { core::slice::from_raw_parts_mut(sink as *mut u8, 2 * 1024 * 1024) },
        step,
    );
    if step != 0 && v != 0 {
        HPET_TICKS.fetch_add(1, Ordering::AcqRel);
    }
    if crate::devices::ide_cdrom::product_iso_window_armed() && preempt_or_hlt {
        crate::devices::guest_irq::raise_pit();
        if serial::linux_earlycon_share() {
            linux_prefer_pit_until_driver_ok();
            let overlay = crate::devices::guest_serial_answer::apk_overlay_needs_pit();
            let need = crate::devices::guest_virtio_blk::virtio_needs_pit_over_uart();
            if basic == EXIT_REASON_PREEMPTION_TIMER
                || (basic == EXIT_REASON_HLT
                    && guest_uefi_linux_hlt_prefer_pit_during_apk(true, true, need, overlay))
            {
                linux_prefer_pit_during_apk();
            }
        }
    }
}

/// Every counter the M8.9 post-TX trace prints, in print order.
/// 0 exits · 1..=8 [`LINUX_EXIT_KIND`] · 9 PIT raises · 10 injects ·
/// 11..=17 [`INJECT_SKIP`] · 18 INTA IRQ 0 · 19 INTA IRQ 4 · 20 INTA IRQ 11 ·
/// 21 master EOIs · 22 slave EOIs · 23 exits during event delivery ·
/// 24 external interrupts re-injected after such an exit.
#[cfg(target_os = "uefi")]
pub(super) fn net_trace_counters() -> [u32; NET_TRACE_N] {
    let pic = crate::devices::guest_irq::pic_snap();
    let mut v = [0u32; NET_TRACE_N];
    v[0] = EXIT_COUNT.load(Ordering::Acquire);
    for (i, k) in LINUX_EXIT_KIND.iter().enumerate() {
        v[1 + i] = k.load(Ordering::Acquire);
    }
    v[9] = pic.pit_raises;
    v[10] = INJECT_N.load(Ordering::Acquire);
    for (i, k) in INJECT_SKIP.iter().enumerate() {
        v[11 + i] = k.load(Ordering::Acquire);
    }
    v[18] = pic.master.take_irq0;
    v[19] = pic.master.take_irq4;
    v[20] = pic.take_irq11;
    v[21] = pic.eoi_master;
    v[22] = pic.eoi_slave;
    v[23] = IDTV_SEEN.load(Ordering::Acquire);
    v[24] = REINJECT_N.load(Ordering::Acquire);
    v
}

/// One `boot: M8.9 net post-tx` COM2 line: counter deltas since the first
/// guest frame, both 8259s, virtio-net ISR, LAPIC IRR, guest IF and
/// interruptibility, and the exit this line was printed from.
///
/// Iron `ccf68f7c`: `ip link set enp0s5 up` returned, the first frame left
/// `:39` (`tx=1 sent=1`), and from then on neither IRQ 0 nor IRQ 4 was
/// seen in the guest while the vCPU sat in `poll_idle` (stop `0x34` at
/// `0x11c5e8`) and the SPA kept ticking. Nothing on COM2 told which link
/// of raise → 8259 → inject went dark. This line does. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn net_trace_dump(tag: &str, reason: u32, rip: u64) {
    const NAMES: [&str; NET_TRACE_N] = [
        " exits=", " pre=", " pace=", " io=", " ept=", " ext=", " win=", " hlt=", " oth=",
        " pit=", " inj=", " skip_exc=", " skip_unarmed=", " skip_idle=", " skip_if0=",
        " skip_none=", " skip_pit=", " skip_prep=", " take0=", " take4=", " take11=",
        " eoi_m=", " eoi_s=", " idtv=", " reinj=",
    ];
    let now = net_trace_counters();
    let hz = crate::boot::raynu_f_flag::tsc_hz();
    let hz = if hz == 0 { UART_PACE_TSC_HZ_FALLBACK } else { hz };
    serial::write_str_nowait("boot: M8.9 net post-tx ");
    serial::write_str_nowait(tag);
    serial::write_str_nowait(" ms=");
    write_dec_nowait(
        cpu::rdtsc().wrapping_sub(NET_TRACE_TX_TSC.load(Ordering::Acquire)) / (hz / 1000).max(1),
    );
    for (i, name) in NAMES.iter().enumerate() {
        serial::write_str_nowait(name);
        write_dec_nowait(u64::from(
            now[i].wrapping_sub(NET_TRACE_BASE[i].load(Ordering::Acquire)),
        ));
    }
    let pic = crate::devices::guest_irq::pic_snap();
    serial::write_str_nowait(" pic_m=");
    write_hex_nowait(u64::from(pic.master.irr));
    serial::write_byte_nowait(b'/');
    write_hex_nowait(u64::from(pic.master.imr));
    serial::write_byte_nowait(b'/');
    write_hex_nowait(u64::from(pic.master.isr));
    serial::write_str_nowait(" pic_s=");
    write_hex_nowait(u64::from(pic.slave_irr));
    serial::write_byte_nowait(b'/');
    write_hex_nowait(u64::from(pic.slave_imr));
    serial::write_byte_nowait(b'/');
    write_hex_nowait(u64::from(pic.slave_isr));
    serial::write_str_nowait(" ocw2=");
    write_hex_nowait(u64::from(pic.last_ocw2_master));
    serial::write_byte_nowait(b'/');
    write_hex_nowait(u64::from(pic.last_ocw2_slave));
    serial::write_str_nowait(" rdy=");
    write_dec_nowait(u64::from(pic.master.ready && pic.slave_ready));
    let (net_isr, net_arm) = crate::devices::guest_virtio_net::irq_state();
    serial::write_str_nowait(" netisr=");
    write_dec_nowait(u64::from(net_isr));
    serial::write_str_nowait(" netarm=");
    write_dec_nowait(u64::from(net_arm));
    serial::write_str_nowait(" lirr=");
    write_dec_nowait(u64::from(crate::devices::lapic_virt::has_pending_irr()));
    serial::write_str_nowait(" ltmr=");
    write_dec_nowait(u64::from(crate::devices::lapic_virt::timer_vector_pending()));
    let rflags = ops::vmread(GUEST_RFLAGS).unwrap_or(0);
    serial::write_str_nowait(" if=");
    write_dec_nowait(u64::from((rflags & (1 << 9)) != 0));
    serial::write_str_nowait(" ist=");
    write_hex_nowait(ops::vmread(GUEST_INTERRUPTIBILITY_STATE).unwrap_or(0));
    serial::write_str_nowait(" winx=");
    let ctl = ops::vmread(PRIMARY_PROC_BASED_VM_EXEC_CONTROL).unwrap_or(0) as u32;
    write_dec_nowait(u64::from((ctl & CPU_BASED_INTERRUPT_WINDOW_EXITING) != 0));
    serial::write_str_nowait(" armed=");
    write_dec_nowait(u64::from(crate::devices::ide_cdrom::product_iso_window_armed()));
    serial::write_str_nowait(" paced=");
    write_dec_nowait(u64::from(PREEMPT_UART_PACED.load(Ordering::Acquire)));
    serial::write_str_nowait(" txring=");
    write_dec_nowait(serial::guest_tx_len() as u64);
    net_wire_dump();
    serial::write_str_nowait(" reason=0x");
    write_hex_u32_nowait(reason);
    serial::write_str_nowait(" rip=0x");
    write_hex_nowait(rip);
    serial::write_line_nowait(" (not ISO-INSTALL-OK)");
}

/// `:39` as the wire sees it: PHY BMSR/BMCR/LPA, MAC status and mode, MAC
/// TX/RX frame and octet counters, ring producers. Iron `d7e2e24f`: guest
/// `TX 15 RX 0`, ARP `FAILED`; nothing on COM2 said whether those frames
/// reached the MAC, left on a live link, or whether anything came back.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn net_wire_dump() {
    let (tx_done, rx_posted, tx_sent, tx_held) = crate::devices::guest_virtio_net::net_counts();
    serial::write_str_nowait(" vtx=");
    write_dec_nowait(u64::from(tx_done));
    serial::write_str_nowait(" vrx=");
    write_dec_nowait(u64::from(rx_posted));
    serial::write_str_nowait(" sent=");
    write_dec_nowait(u64::from(tx_sent));
    serial::write_str_nowait(" held=");
    write_dec_nowait(u64::from(tx_held));
    let w = crate::mgmt::bcm5720_mmio::egress_wire();
    serial::write_str_nowait(" wire=");
    if !w.armed {
        serial::write_str_nowait("unarmed");
        return;
    }
    serial::write_str_nowait(if w.link_up { "up" } else { "down" });
    serial::write_str_nowait(" bmsr=");
    write_hex_nowait(u64::from(w.bmsr));
    serial::write_str_nowait(" bmcr=");
    write_hex_nowait(u64::from(w.bmcr));
    serial::write_str_nowait(" lpa=");
    write_hex_nowait(u64::from(w.lpa));
    serial::write_str_nowait(" macst=");
    write_hex_nowait(u64::from(w.mac_status));
    serial::write_str_nowait(" macmode=");
    write_hex_nowait(u64::from(w.mac_mode));
    serial::write_str_nowait(" wtx=");
    write_dec_nowait(u64::from(w.tx_frames));
    serial::write_byte_nowait(b'/');
    write_dec_nowait(u64::from(w.tx_octets));
    serial::write_str_nowait(" wrx=");
    write_dec_nowait(u64::from(w.rx_frames));
    serial::write_byte_nowait(b'/');
    write_dec_nowait(u64::from(w.rx_octets));
    serial::write_str_nowait(" fcs=");
    write_dec_nowait(u64::from(w.rx_fcs));
    serial::write_str_nowait(" txp=");
    write_dec_nowait(u64::from(w.tx_prod));
    serial::write_byte_nowait(b'/');
    write_dec_nowait(u64::from(w.tx_cons));
    serial::write_str_nowait(" rcb=");
    write_dec_nowait(u64::from(w.rx_rcb));
}

/// Linux-phase exit hook for the M8.9 post-TX trace: capture the baseline
/// at the first guest frame, then print at +2 s and +10 s.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn net_trace_tick(reason: u32, rip: u64) {
    let stage = NET_TRACE_STAGE.load(Ordering::Acquire) as u8;
    let (tx_done, _, _, _) = crate::devices::guest_virtio_net::net_counts();
    if guest_uefi_net_trace_begins(stage, tx_done, NET_TRACE_TX_SEEN.load(Ordering::Acquire)) {
        NET_TRACE_TX_TSC.store(cpu::rdtsc(), Ordering::Release);
        let base = net_trace_counters();
        for (slot, v) in NET_TRACE_BASE.iter().zip(base.iter()) {
            slot.store(*v, Ordering::Release);
        }
        NET_TRACE_STAGE.store(1, Ordering::Release);
        net_trace_dump("t0", reason, rip);
        return;
    }
    if let Some(next) = guest_uefi_net_trace_due(
        stage,
        NET_TRACE_TX_TSC.load(Ordering::Acquire),
        cpu::rdtsc(),
        crate::boot::raynu_f_flag::tsc_hz(),
    ) {
        NET_TRACE_STAGE.store(u32::from(next), Ordering::Release);
        net_trace_dump(if next == 2 { "t2s" } else { "t10s" }, reason, rip);
    }
}

/// Stop line companion: the same fields once the operator clicks Stop.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn net_trace_on_stop() {
    if NET_TRACE_STAGE.load(Ordering::Acquire) == 0 {
        return;
    }
    net_trace_dump(
        "stop",
        LAST_EXIT_REASON.load(Ordering::Acquire),
        LAST_GUEST_RIP.load(Ordering::Acquire),
    );
}

/// Bucket a Linux-phase exit for the M8.9 post-TX trace.
#[cfg(target_os = "uefi")]
pub(super) fn note_linux_exit_kind(basic: u32, pace_exit: bool) {
    let k = match basic {
        EXIT_REASON_PREEMPTION_TIMER if pace_exit => 1,
        EXIT_REASON_PREEMPTION_TIMER => 0,
        EXIT_REASON_IO_INSTRUCTION => 2,
        EXIT_REASON_EPT_VIOLATION => 3,
        EXIT_REASON_EXTERNAL_INTERRUPT => 4,
        EXIT_REASON_INTERRUPT_WINDOW => 5,
        EXIT_REASON_HLT => 6,
        _ => 7,
    };
    LINUX_EXIT_KIND[k].fetch_add(1, Ordering::AcqRel);
}

/// VM-exit interruption information is a valid hardware exception of `vector`.
pub fn vmexit_intr_is_hw_exception(intr: u64, vector: u8) -> bool {
    (intr & 0x8000_0000) != 0 && ((intr >> 8) & 7) == 3 && (intr as u8) == vector
}

/// I/O-bitmap A/B addresses must be nonzero and 4 KiB aligned or VM-entry
/// fails with instruction error 7 (invalid control field).
pub fn vmcs_io_bitmap_addr_ok(addr: u64) -> bool {
    addr != 0 && addr & 0xfff == 0
}

/// Canary below, usable stack above. Returns `(guard, host_rsp)`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn reserve_guest_uefi_host_stack(alloc: &mut FrameAllocator) -> Option<(u64, u64)> {
    let stack_total = GUEST_UEFI_HOST_STACK_GUARD_PAGES + GUEST_UEFI_HOST_STACK_PAGES;
    let frame = alloc.allocate_contiguous(stack_total)?;
    let guard = frame.to_phys();
    core::ptr::write_bytes(
        guard as *mut u8,
        GUEST_UEFI_HOST_STACK_GUARD_BYTE,
        (GUEST_UEFI_HOST_STACK_GUARD_PAGES * 4096) as usize,
    );
    HOST_STACK_GUARD.store(guard, Ordering::Release);
    let host_stack = guard + GUEST_UEFI_HOST_STACK_GUARD_PAGES * 4096;
    core::ptr::write_bytes(
        host_stack as *mut u8,
        0,
        (GUEST_UEFI_HOST_STACK_PAGES * 4096) as usize,
    );
    let host_rsp = (host_stack + GUEST_UEFI_HOST_STACK_PAGES * 4096) & !0xF;
    Some((guard, host_rsp))
}
