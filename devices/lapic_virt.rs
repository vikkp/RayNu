//! Virtual local APIC for M3.11/M3.12 (x2APIC MSRs + xAPIC MMIO via EPT hole).
//!
//! Pillar: [Z] · Proven Core: **outside** (ADR-002)
//!
//! M3.12:
//! - Real `CUR_COUNT` so `calibrate_APIC_clock` can succeed.
//! - IRR → ISR on deliver, EOI clears ISR (fixes Latitude
//!   `Fatal exception in interrupt` from bare VM-entry inject).
//! - Host LAPIC one-shot still wakes the hypervisor; guest sees LVT vector
//!   only through the IRR/ISR path (`RAYNU-V-M3-APIC-OK`).

use crate::guest::slot::{self, PerVcpu, PerVcpuCell};
use crate::{per_vcpu, per_vcpu_cell};
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};

use crate::arch::apic::DEFAULT_APIC_PHYS;
use crate::arch::cpu;

/// COM1 marker when the virtual APIC timer model has been exercised.
pub const M3_GTIMER3_OK_MARKER: &str = "RAYNU-V-M3-GTIMER3-OK";

/// COM1 marker when an LVT timer vector was delivered via IRR/ISR.
pub const M3_APIC_OK_MARKER: &str = "RAYNU-V-M3-APIC-OK";

/// Guest APIC GPA (identity hole).
pub const APIC_GPA: u64 = DEFAULT_APIC_PHYS;

/// x2APIC MSR base (IA32_X2APIC_APICID = 0x802, …).
pub const X2APIC_MSR_BASE: u32 = 0x800;
pub const X2APIC_MSR_LAST: u32 = 0x83F;

// MMIO / x2APIC register offsets (same numbering).
const REG_ID: u32 = 0x20;
const REG_VERSION: u32 = 0x30;
const REG_TPR: u32 = 0x80;
const REG_PPR: u32 = 0xA0;
const REG_EOI: u32 = 0xB0;
const REG_SVR: u32 = 0xF0;
const REG_ISR_BASE: u32 = 0x100;
const REG_IRR_BASE: u32 = 0x200;
const REG_ESR: u32 = 0x280;
const REG_LVT_CMCI: u32 = 0x2F0;
const REG_LVT_TIMER: u32 = 0x320;
const REG_LVT_THERMAL: u32 = 0x330;
const REG_LVT_PERF: u32 = 0x340;
const REG_LVT_LINT0: u32 = 0x350;
const REG_LVT_LINT1: u32 = 0x360;
const REG_LVT_ERROR: u32 = 0x370;
const REG_INIT_COUNT: u32 = 0x380;
const REG_CUR_COUNT: u32 = 0x390;
const REG_DIVIDE: u32 = 0x3E0;
/// ICR low triggers a send. ICR high holds the destination (xAPIC bits 31:24).
const REG_ICR_LOW: u32 = 0x300;
const REG_ICR_HIGH: u32 = 0x310;
const REG_LDR: u32 = 0xD0;
const REG_DFR: u32 = 0xE0;

const LVT_MASKED: u32 = 1 << 16;
const LVT_PERIODIC: u32 = 1 << 17;
const SVR_ENABLED: u32 = 1 << 8;
/// Version 0x14, 6 LVT entries (Intel xAPIC). Sink zeros made this 0.
pub const XAPIC_VERSION: u32 = 0x0005_0014;

/// Virtual local-APIC bus. 100 MHz, so one bus cycle is 10 ns (ADR-025).
pub const APIC_BUS_HZ: u64 = 100_000_000;
/// Used when [`crate::boot::raynu_f_flag::tsc_hz`] is still 0.
pub const TSC_HZ_FALLBACK: u64 = 2_100_000_000;

/// TSC ticks in one undivided APIC-bus cycle. `u128` so a 72 h product
/// of count × divide × this ratio does not wrap a `u64`.
pub fn tsc_per_bus_cycle(tsc_hz: u64) -> u64 {
    let hz = if tsc_hz == 0 { TSC_HZ_FALLBACK } else { tsc_hz };
    let n = u128::from(hz) / u128::from(APIC_BUS_HZ);
    n.max(1) as u64
}

/// TSC ticks from `INIT_COUNT` through one period at the current divider.
///
/// `init * divide * tsc_hz / 100 MHz` in `u128`. Dividing `tsc_hz` by the
/// bus rate first drops the remainder (~4.8% on a Stall rate that is not
/// a multiple of 100 MHz).
pub fn timer_period_tsc(init: u32, divide: u32, tsc_hz: u64) -> u64 {
    if init == 0 || divide == 0 {
        return 1;
    }
    let hz = if tsc_hz == 0 { TSC_HZ_FALLBACK } else { tsc_hz };
    let ticks = u128::from(init) * u128::from(divide) * u128::from(hz) / u128::from(APIC_BUS_HZ);
    ticks.max(1) as u64
}

/// APIC counts elapsed. `elapsed * bus_hz / (tsc_hz * divide)` in `u128`.
pub fn apic_counts_from_tsc(elapsed_tsc: u64, divide: u32, tsc_hz: u64) -> u64 {
    if divide == 0 {
        return 0;
    }
    let hz = if tsc_hz == 0 { TSC_HZ_FALLBACK } else { tsc_hz };
    if hz == 0 {
        return 0;
    }
    (u128::from(elapsed_tsc) * u128::from(APIC_BUS_HZ) / (u128::from(hz) * u128::from(divide))) as u64
}

/// Next periodic deadline on the original grid. A late sample jumps by
/// `k * period`, so the phase error is zero.
pub fn advance_periodic_deadline(deadline: u64, now: u64, period: u64) -> u64 {
    let period = period.max(1);
    if now < deadline {
        return deadline;
    }
    let late = now.wrapping_sub(deadline) as u128;
    let k = late / u128::from(period) + 1;
    deadline.wrapping_add((k * u128::from(period)) as u64)
}

/// Minimum TSC between stalled-vector relatches. 50 ms.
pub fn relatch_gap_tsc(tsc_hz: u64) -> u64 {
    let hz = if tsc_hz == 0 { TSC_HZ_FALLBACK } else { tsc_hz };
    hz / 20
}

/// Shrink a VMX preemption count so it expires at `deadline` when that is
/// sooner than `current`. At least 1. A missing deadline leaves `current`.
pub fn clamp_preempt_to_deadline(
    current: u32,
    now: u64,
    deadline: Option<u64>,
    shift: u32,
) -> u32 {
    if current == 0 {
        return 0;
    }
    let Some(dl) = deadline else {
        return current;
    };
    if dl <= now {
        return 1;
    }
    let remain = ((dl - now) >> shift.min(31)).min(u64::from(u32::MAX)) as u32;
    current.min(remain.max(1))
}

static APIC_ID: PerVcpuCell<u32> = per_vcpu_cell!(0);
static APIC_TPR: PerVcpuCell<u32> = per_vcpu_cell!(0);
/// Virtual-APIC page for Windows TPR shadow. 4 KiB aligned, `.bss` zeros.
#[repr(C, align(4096))]
struct VirtApicPage([u8; 4096]);
static VIRT_APIC: PerVcpuCell<VirtApicPage> = per_vcpu_cell!(VirtApicPage([0; 4096]));
static TPR_SHADOW_ON: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
/// Intel APICv is armed on this vCPU. `VIRT_APIC` is then the IRR/ISR/TPR source.
static APICV_ON: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
/// Last IOAPIC EOI-bitmap generation written into this vCPU's VMCS.
static APICV_EOI_GEN: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(u64::MAX));
static APIC_SVR: PerVcpuCell<u32> = per_vcpu_cell!(0xFF | SVR_ENABLED);
static APIC_LVT_TIMER: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(LVT_MASKED | 0xEF));
static APIC_ESR: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(0));
static APIC_LVT_CMCI: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(LVT_MASKED));
static APIC_LVT_THERMAL: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(LVT_MASKED));
static APIC_LVT_PERF: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(LVT_MASKED));
static APIC_LVT_LINT0: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(LVT_MASKED));
static APIC_LVT_LINT1: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(LVT_MASKED));
static APIC_LVT_ERROR: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(LVT_MASKED));
static APIC_DIVIDE: PerVcpuCell<u32> = per_vcpu_cell!(0b0011); // ÷16 (Linux calibrate default)
static APIC_INIT_COUNT: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(0));
/// In-service and request registers (8×32 = 256 vectors).
static APIC_ISR: PerVcpuCell<[u32; 8]> = per_vcpu_cell!([0; 8]);
static APIC_IRR: PerVcpu<[AtomicU32; 8]> = per_vcpu!([
    const { AtomicU32::new(0) },
    const { AtomicU32::new(0) },
    const { AtomicU32::new(0) },
    const { AtomicU32::new(0) },
    const { AtomicU32::new(0) },
    const { AtomicU32::new(0) },
    const { AtomicU32::new(0) },
    const { AtomicU32::new(0) },
]);
/// Host one-shot armed on behalf of guest (LVT unmasked + counting).
static HOST_TIMER_FOR_GUEST: PerVcpuCell<bool> = per_vcpu_cell!(false);
static GTIMER3_OK: PerVcpuCell<bool> = per_vcpu_cell!(false);
static GTIMER3_PRINT: PerVcpuCell<bool> = per_vcpu_cell!(false);
static APIC_OK: PerVcpuCell<bool> = per_vcpu_cell!(false);
static APIC_OK_PRINT: PerVcpuCell<bool> = per_vcpu_cell!(false);
/// Vector latched when the guest last armed delivery (for host-fire → IRR).
static PENDING_VECTOR: PerVcpuCell<Option<u8>> = per_vcpu_cell!(None);
/// TSC of the last stalled-timer relatch. 0 means not yet.
static TIMER_RELA_TSC: PerVcpuCell<u64> = per_vcpu_cell!(0);
/// TSC when INIT_COUNT was last written (countdown base).
static TIMER_START_TSC: PerVcpuCell<u64> = per_vcpu_cell!(0);
/// TSC at which the current period expires. Periodic mode adds `k * period`.
static TIMER_DEADLINE_TSC: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(0));
/// The timer vector was latched and has not been EOI'd.
static TIMER_OWED: PerVcpuCell<bool> = per_vcpu_cell!(false);
static TIMER_RUNNING: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
/// Last ICR high (destination). A following ICR low sends the IPI.
static APIC_ICR_HIGH: PerVcpuCell<u32> = per_vcpu_cell!(0);
/// B13-D10: last eight Windows IPIs. Silent; printed only on stop.
const IPI_RING: usize = 8;
static IPI_N: crate::guest::slot::PerGuest<AtomicU32> =
    crate::per_guest!(AtomicU32::new(0));
static IPI_SRC: crate::guest::slot::PerGuest<[AtomicU32; IPI_RING]> =
    crate::per_guest!([const { AtomicU32::new(0) }; IPI_RING]);
static IPI_HIGH: crate::guest::slot::PerGuest<[AtomicU32; IPI_RING]> =
    crate::per_guest!([const { AtomicU32::new(0) }; IPI_RING]);
static IPI_LOW: crate::guest::slot::PerGuest<[AtomicU32; IPI_RING]> =
    crate::per_guest!([const { AtomicU32::new(0) }; IPI_RING]);
static IPI_MASK: crate::guest::slot::PerGuest<[AtomicU32; IPI_RING]> =
    crate::per_guest!([const { AtomicU32::new(0) }; IPI_RING]);
static APIC_LDR: PerVcpuCell<u32> = per_vcpu_cell!(0);
static APIC_DFR: PerVcpuCell<u32> = per_vcpu_cell!(0xFFFF_FFFF);
/// NMI accepted by this vCPU and not yet injected.
static NMI_PENDING: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
/// INIT accepted for this vCPU (an AP). Drained once by the exit path.
static AP_INIT: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
/// SIPI page for this vCPU, or `0xFFFF` when none is waiting.
static AP_SIPI: PerVcpu<AtomicU16> = per_vcpu!(AtomicU16::new(0xFFFF));
/// Vectors latched by a fixed self-IPI. Linux 7 `irq_work` starts SRCU
/// grace periods this way (`1b01c2d8`: fsnotify workers never woke).
static SELF_IPI_MASK: PerVcpuCell<[u32; 8]> = per_vcpu_cell!([0; 8]);

pub fn is_x2apic_msr(index: u32) -> bool {
    (X2APIC_MSR_BASE..=X2APIC_MSR_LAST).contains(&index)
}

fn reg_from_msr(index: u32) -> u32 {
    (index - X2APIC_MSR_BASE) << 4
}

fn reg_from_gpa(gpa: u64) -> Option<u32> {
    if !is_xapic_mmio_gpa(gpa) {
        return None;
    }
    Some((gpa - APIC_GPA) as u32)
}

/// Guest-UEFI product ISO leaves this 4 KiB unmapped (trap-and-emulate).
pub fn is_xapic_mmio_gpa(gpa: u64) -> bool {
    gpa >= APIC_GPA && gpa < APIC_GPA + 0x1000
}

fn divide_value(dcr: u32) -> u32 {
    match dcr & 0b1011 {
        0b0000 => 2,
        0b0001 => 4,
        0b0010 => 8,
        0b0011 => 16,
        0b1000 => 1,
        0b1001 => 32,
        0b1010 => 64,
        0b1011 => 128,
        _ => 16,
    }
}

fn timer_should_deliver() -> bool {
    // SAFETY: VMEXIT path.
    unsafe { (APIC_LVT_TIMER.load(Ordering::Acquire) & LVT_MASKED) == 0 && ((*APIC_SVR.p()) & SVR_ENABLED) != 0 }
}

fn lvt_timer_vector() -> u8 {
    // SAFETY: VMEXIT path.
    unsafe { (APIC_LVT_TIMER.load(Ordering::Acquire) & 0xFF) as u8 }
}

fn bit_set(regs: *mut [u32; 8], vec: u8) {
    // SAFETY: caller passes exclusive APIC_IRR/ISR pointer on VMEXIT path.
    unsafe {
        let w = &mut (*regs)[(vec / 32) as usize];
        *w |= 1u32 << (vec % 32);
    }
}

fn bit_clear(regs: *mut [u32; 8], vec: u8) {
    // SAFETY: caller passes exclusive APIC_IRR/ISR pointer on VMEXIT path.
    unsafe {
        let w = &mut (*regs)[(vec / 32) as usize];
        *w &= !(1u32 << (vec % 32));
    }
}

fn highest_bit(regs: *const [u32; 8]) -> Option<u8> {
    // SAFETY: caller passes APIC_IRR/ISR pointer on VMEXIT path.
    unsafe {
        for i in (0..8).rev() {
            let w = (*regs)[i];
            if w != 0 {
                let bit = 31 - w.leading_zeros();
                return Some((i as u8) * 32 + bit as u8);
            }
        }
        None
    }
}

fn bit_is_set(regs: *const [u32; 8], vec: u8) -> bool {
    // SAFETY: caller passes APIC_IRR/ISR pointer on VMEXIT path.
    unsafe {
        let w = (*regs)[(vec / 32) as usize];
        (w & (1u32 << (vec % 32))) != 0
    }
}

fn vapic_word_ptr(slot: usize, vcpu: usize, off: u32) -> *mut u32 {
    let page = VIRT_APIC.p_at(slot, vcpu) as *mut u8;
    // SAFETY: `off` is a 4-byte-aligned xAPIC offset inside the 4 KiB page.
    unsafe { page.add(off as usize) as *mut u32 }
}

fn vapic_atomic_word(slot: usize, vcpu: usize, off: u32) -> &'static AtomicU32 {
    // SAFETY: the Virtual-APIC page lives for the process; IRR words are
    // 4-byte aligned at `0x200 + n*0x10`. Remote posts use these atomics.
    unsafe { &*vapic_word_ptr(slot, vcpu, off).cast::<AtomicU32>() }
}

fn vapic_load(slot: usize, vcpu: usize, off: u32) -> u32 {
    // SAFETY: same page as [`vapic_word_ptr`].
    unsafe { core::ptr::read_volatile(vapic_word_ptr(slot, vcpu, off) as *const u32) }
}

fn vapic_store(slot: usize, vcpu: usize, off: u32, val: u32) {
    // SAFETY: same page as [`vapic_word_ptr`].
    unsafe {
        core::ptr::write_volatile(vapic_word_ptr(slot, vcpu, off), val);
    }
}

fn irr_word_load(slot: usize, vcpu: usize, word: usize) -> u32 {
    if apicv_active_for(slot, vcpu) {
        return vapic_atomic_word(slot, vcpu, 0x200 + (word as u32) * 0x10).load(Ordering::Acquire);
    }
    APIC_IRR.at(slot, vcpu)[word].load(Ordering::Acquire)
}

fn isr_word_load(slot: usize, vcpu: usize, word: usize) -> u32 {
    if apicv_active_for(slot, vcpu) {
        return vapic_load(slot, vcpu, 0x100 + (word as u32) * 0x10);
    }
    // SAFETY: VMEXIT / host-test path; ISR bank belongs to this vCPU.
    unsafe { (*APIC_ISR.p_at(slot, vcpu))[word] }
}

fn irr_or(slot: usize, vcpu: usize, vec: u8) {
    let bit = 1u32 << (vec % 32);
    if apicv_active_for(slot, vcpu) {
        vapic_atomic_word(slot, vcpu, 0x200 + u32::from(vec / 32) * 0x10)
            .fetch_or(bit, Ordering::Release);
        return;
    }
    APIC_IRR.at(slot, vcpu)[(vec / 32) as usize].fetch_or(bit, Ordering::Release);
}

fn irr_clear(slot: usize, vcpu: usize, vec: u8) {
    let bit = 1u32 << (vec % 32);
    if apicv_active_for(slot, vcpu) {
        vapic_atomic_word(slot, vcpu, 0x200 + u32::from(vec / 32) * 0x10)
            .fetch_and(!bit, Ordering::Release);
        return;
    }
    APIC_IRR.at(slot, vcpu)[(vec / 32) as usize].fetch_and(!bit, Ordering::Release);
}

fn irr_highest(slot: usize, vcpu: usize) -> Option<u8> {
    for i in (0..8).rev() {
        let w = irr_word_load(slot, vcpu, i);
        if w != 0 {
            let bit = 31 - w.leading_zeros();
            return Some((i as u8) * 32 + bit as u8);
        }
    }
    None
}

fn irr_is_set(slot: usize, vcpu: usize, vec: u8) -> bool {
    let bit = 1u32 << (vec % 32);
    irr_word_load(slot, vcpu, (vec / 32) as usize) & bit != 0
}

fn isr_highest(slot: usize, vcpu: usize) -> Option<u8> {
    for i in (0..8).rev() {
        let w = isr_word_load(slot, vcpu, i);
        if w != 0 {
            let bit = 31 - w.leading_zeros();
            return Some((i as u8) * 32 + bit as u8);
        }
    }
    None
}

fn set_irr(vec: u8) {
    irr_or(slot::current(), slot::current_vcpu(), vec)
}

/// Fixed ICR send aimed at this CPU. Linux 7 queues `process_srcu` from
/// `irq_work`, and x86 raises that with a local-APIC self-IPI. Dropping
/// the write left fsnotify in `synchronize_srcu` (`1b01c2d8`).
/// Not `ISO-INSTALL-OK`.
/// Delivery mode in ICR low bits 10:8.
pub fn icr_mode(low: u32) -> u32 {
    (low >> 8) & 0x7
}

/// Startup-IPI page (the vector field). Meaningful when [`icr_mode`] is 6.
pub fn icr_startup_page(low: u32) -> u8 {
    (low & 0xFF) as u8
}

/// One LAPIC accepts `dest`. Physical: its ID or 0xFF. Logical flat: LDR
/// bit test. Logical cluster (`DFR[31:28] == 0`): same cluster and a set bit.
pub fn dest_hit(dest: u8, logical: bool, apic_id: u8, ldr: u32, dfr: u32) -> bool {
    if !logical {
        return dest == 0xFF || dest == apic_id;
    }
    let ldr_log = (ldr >> 24) as u8;
    if (dfr >> 28) == 0 {
        let same_cluster = (dest & 0xF0) == (ldr_log & 0xF0);
        let bit = (dest & 0x0F) & (ldr_log & 0x0F) != 0;
        return same_cluster && bit;
    }
    dest & ldr_log != 0
}

/// Bit v set means vCPU v of the current slot accepts `dest`. Only `v < vcpus()`.
///
/// The architectural APIC ID of vCPU v is v (ADR-023 D7). The ID register is
/// written when that vCPU is reset; a SIPI arrives before the AP has run, so
/// the match uses the index.
pub fn dest_mask(dest: u8, logical: bool) -> u8 {
    let n = slot::vcpus();
    let s = slot::current();
    let mut mask = 0u8;
    for v in 0..n {
        // SAFETY: VMEXIT or host-test path; read of this slot's LAPIC bank.
        // KANI-TARGET: virtual LAPIC destination read (outside Proven Core).
        let (ldr, dfr) = if apicv_active_for(s, v) {
            (vapic_load(s, v, REG_LDR), vapic_load(s, v, REG_DFR))
        } else {
            unsafe { (*APIC_LDR.p_at(s, v), *APIC_DFR.p_at(s, v)) }
        };
        if dest_hit(dest, logical, v as u8, ldr, dfr) {
            mask |= 1u8 << v;
        }
    }
    mask
}

/// The one vCPU a device interrupt goes to: lowest set bit of
/// `dest_mask & up_mask`. 0 when nothing matches.
pub fn pick_target(dest: u8, logical: bool) -> usize {
    let m = dest_mask(dest, logical) & slot::up_mask(slot::current());
    if m == 0 {
        0
    } else {
        m.trailing_zeros() as usize
    }
}

/// Post `vector` to vCPU `v` of slot `s`, which is not on the CPU.
///
/// One host core today, so these are plain stores (the PerVcpuCell argument).
/// B21: an atomic store, then a host IPI to the core running (s, v).
fn post_remote(s: usize, v: usize, vector: u8, ipi: bool) {
    // SAFETY: VMEXIT path on the one CPU that runs guests. `s`/`v` name a
    // bank entry; the target vCPU is not executing.
    // KANI-TARGET: remote LAPIC post (outside Proven Core).
    unsafe {
        irr_or(s, v, vector);
        if ipi {
            bit_set(SELF_IPI_MASK.p_at(s, v), vector);
        }
    }
    slot::wake_vcpu(s, v);
}

/// Live ICR high. APICv virtualizes `ICR_HIGH` (`0x310`) into `VIRT_APIC`
/// with no VM-exit, so the software copy stays stale until `ICR_LOW`.
fn icr_high_live() -> u32 {
    if apicv_active() {
        vapic_read_reg(REG_ICR_HIGH)
    } else {
        // SAFETY: VMEXIT / host-test path.
        unsafe { *APIC_ICR_HIGH.p() }
    }
}

fn accept_icr_low(val: u32) {
    if slot::vcpus() == 1 {
        accept_icr_low_uniprocessor(val);
        return;
    }
    let me = slot::current_vcpu();
    let s = slot::current();
    // SAFETY: VMEXIT path; ICR high was stored by the preceding write.
    // KANI-TARGET: virtual LAPIC ICR high read (outside Proven Core).
    let high = icr_high_live();
    let all = ((1u16 << slot::vcpus()) - 1) as u8;
    let mut mask = match (val >> 18) & 3 {
        1 => 1u8 << me,
        2 => all,
        3 => all & !(1u8 << me),
        _ => dest_mask((high >> 24) as u8, val & (1 << 11) != 0),
    };
    note_win_ipi(me as u8, high, val, mask);
    let vector = icr_startup_page(val);
    match icr_mode(val) {
        0 | 1 => {
            if vector < 32 || vector == crate::arch::host_smp::KICK_VECTOR {
                return;
            }
            if icr_mode(val) == 1 {
                mask &= mask.wrapping_neg();
            }
            for v in 0..slot::vcpus() {
                if mask & (1u8 << v) == 0 {
                    continue;
                }
                if v == me {
                    set_irr(vector);
                    bit_set(SELF_IPI_MASK.p(), vector);
                } else if slot::vcpu_up(s, v)
                    && crate::sched::ipi::validate_guest_ipi(
                        s as u64,
                        s as u64,
                        v as u32,
                        slot::vcpus() as u32,
                        vector,
                    )
                    .is_ok()
                {
                    post_remote(s, v, vector, true);
                }
            }
        }
        4 => {
            for v in 0..slot::vcpus() {
                if mask & (1u8 << v) == 0 || !slot::vcpu_up(s, v) {
                    continue;
                }
                NMI_PENDING.at(s, v).store(true, Ordering::Release);
                slot::wake_vcpu(s, v);
            }
        }
        5 => {
            if val & (1 << 15) != 0 && val & (1 << 14) == 0 {
                return;
            }
            for v in 0..slot::vcpus() {
                if mask & (1u8 << v) == 0 || v == me || v == 0 {
                    continue;
                }
                AP_INIT.at(s, v).store(true, Ordering::Release);
            }
        }
        6 => {
            for v in 0..slot::vcpus() {
                if mask & (1u8 << v) == 0 || v == me || v == 0 {
                    continue;
                }
                AP_SIPI.at(s, v).store(u16::from(vector), Ordering::Release);
            }
        }
        _ => {}
    }
}

/// N=1 ICR: the path `main` had, without a recorded remote INIT/SIPI.
fn accept_icr_low_uniprocessor(val: u32) {
    let shorthand = (val >> 18) & 0x3;
    let mode = icr_mode(val);
    let vector = icr_startup_page(val);
    // SAFETY: VMEXIT path; ICR high was stored by the preceding write.
    // KANI-TARGET: virtual LAPIC uniprocessor ICR (outside Proven Core).
    let to_self = unsafe {
        let dest = icr_high_live() >> 24;
        let apic_id = (*APIC_ID.p()) >> 24;
        shorthand == 0b01 || shorthand == 0b10 || (shorthand == 0 && dest == apic_id)
    };
    if !to_self && (mode == 5 || mode == 6) {
        return;
    }
    if mode != 0 || vector < 32 || !to_self {
        return;
    }
    let s = slot::current();
    if crate::sched::ipi::validate_guest_ipi(
        s as u64,
        s as u64,
        0,
        slot::vcpus().max(1) as u32,
        vector,
    )
    .is_err()
    {
        return;
    }
    // SAFETY: VMEXIT path.
    // KANI-TARGET: virtual LAPIC self-IPI latch (outside Proven Core).
    unsafe {
        set_irr(vector);
        bit_set(SELF_IPI_MASK.p(), vector);
    }
}

/// INIT latched for vCPU `v` of the current slot, once.
pub fn take_ap_init(v: usize) -> bool {
    if v >= slot::MAX_VCPUS {
        return false;
    }
    AP_INIT.at(slot::current(), v).swap(false, Ordering::AcqRel)
}

/// INIT or SIPI is latched for an AP of `slot_n`. Takes nothing.
pub fn ap_request_pending_on(slot_n: usize) -> bool {
    for v in 1..slot::MAX_VCPUS {
        if AP_INIT.at(slot_n, v).load(Ordering::Acquire) {
            return true;
        }
        if AP_SIPI.at(slot_n, v).load(Ordering::Acquire) != 0xFFFF {
            return true;
        }
    }
    false
}

/// INIT or SIPI is latched for an AP of the current slot. Takes nothing.
pub fn ap_request_pending() -> bool {
    ap_request_pending_on(slot::current())
}

/// SIPI page latched for vCPU `v` of the current slot, once.
pub fn take_ap_sipi(v: usize) -> Option<u8> {
    if v >= slot::MAX_VCPUS {
        return None;
    }
    let page = AP_SIPI
        .at(slot::current(), v)
        .swap(0xFFFF, Ordering::AcqRel);
    if page == 0xFFFF {
        None
    } else {
        Some(page as u8)
    }
}

/// NMI waiting on the current vCPU, once.
pub fn take_nmi() -> bool {
    NMI_PENDING.swap(false, Ordering::AcqRel)
}

/// NMI waiting on the current vCPU.
pub fn nmi_pending() -> bool {
    NMI_PENDING.load(Ordering::Acquire)
}

fn highest_self_ipi() -> Option<u8> {
    // SAFETY: VMEXIT path.
    unsafe {
        for i in (0..8).rev() {
            let w = (*SELF_IPI_MASK.p())[i]
                & irr_word_load(slot::current(), slot::current_vcpu(), i);
            if w != 0 {
                let bit = 31 - w.leading_zeros();
                return Some((i as u8) * 32 + bit as u8);
            }
        }
        None
    }
}

/// Move one pending self-IPI from IRR into ISR. PIC timer stays pending.
/// Not `ISO-INSTALL-OK`.
pub fn take_self_ipi() -> Option<u32> {
    let vec = highest_self_ipi()?;
    // SAFETY: VMEXIT path.
    let blocked = unsafe {
        let ppr = processor_priority() & 0xF0;
        ((vec as u32) & 0xF0) <= ppr
    };
    if blocked {
        return None;
    }
    // SAFETY: VMEXIT path.
    unsafe {
        bit_clear(SELF_IPI_MASK.p(), vec);
    }
    take_irr_vec(vec, false)
}

/// 4 KiB-aligned physical address of `(slot, vcpu)`'s Virtual-APIC page.
pub fn vapic_page_phys(slot: usize, vcpu: usize) -> u64 {
    let addr = VIRT_APIC.p_at(slot, vcpu) as u64;
    debug_assert!(addr != 0 && addr & 0xFFF == 0);
    addr
}

/// Arm or drop TPR shadow for one vCPU. VMCS setup owns this flag so
/// `reset()` does not desync an AP whose VMCS still has TPR shadow.
pub fn set_tpr_shadow(slot: usize, vcpu: usize, on: bool) {
    TPR_SHADOW_ON.at(slot, vcpu).store(on, Ordering::Release);
    if on {
        let tpr = unsafe { (*APIC_TPR.p_at(slot, vcpu)) & 0xFF };
        vapic_write_tpr(slot, vcpu, tpr);
    }
}

pub fn tpr_shadow_active() -> bool {
    TPR_SHADOW_ON
        .at(slot::current(), slot::current_vcpu())
        .load(Ordering::Acquire)
}

/// Arm or drop APICv for one vCPU. Seeding writes architectural xAPIC
/// values into `VIRT_APIC` so register virtualization does not read zeros.
pub fn set_apicv(slot: usize, vcpu: usize, on: bool) {
    if slot >= slot::MAX_GUESTS || vcpu >= slot::MAX_VCPUS {
        return;
    }
    if !on && APICV_ON.at(slot, vcpu).load(Ordering::Acquire) {
        copy_vapic_to_software(slot, vcpu);
    }
    if on {
        seed_vapic_page(slot, vcpu);
    }
    APICV_ON.at(slot, vcpu).store(on, Ordering::Release);
    APICV_EOI_GEN.at(slot, vcpu).store(u64::MAX, Ordering::Release);
    if on {
        drain_software_irr_into_vapic(slot, vcpu);
    }
}

/// `(SVI << 8) | RVI` from this vCPU's live ISR/IRR after APICv seed.
pub fn guest_intr_status_seed(slot: usize, vcpu: usize) -> u16 {
    let svi = isr_highest(slot, vcpu).unwrap_or(0);
    let rvi = irr_highest(slot, vcpu).unwrap_or(0);
    (u16::from(svi) << 8) | u16::from(rvi)
}

fn drain_software_irr_into_vapic(slot: usize, vcpu: usize) {
    for i in 0..8 {
        let irr = APIC_IRR.at(slot, vcpu)[i].swap(0, Ordering::AcqRel);
        if irr != 0 {
            vapic_atomic_word(slot, vcpu, 0x200 + (i as u32) * 0x10)
                .fetch_or(irr, Ordering::Release);
        }
    }
}

pub fn apicv_active() -> bool {
    apicv_active_for(slot::current(), slot::current_vcpu())
}

pub fn apicv_active_for(slot: usize, vcpu: usize) -> bool {
    if slot >= slot::MAX_GUESTS || vcpu >= slot::MAX_VCPUS {
        return false;
    }
    APICV_ON.at(slot, vcpu).load(Ordering::Acquire)
}

/// Read one `VIRT_APIC` register of the current vCPU.
pub fn vapic_read_reg(offset: u32) -> u32 {
    vapic_load(slot::current(), slot::current_vcpu(), offset & 0xFF0)
}

/// Write one `VIRT_APIC` register of the current vCPU.
pub fn vapic_write_reg(offset: u32, val: u32) {
    vapic_store(slot::current(), slot::current_vcpu(), offset & 0xFF0, val);
}

/// Mirror the level-triggered IOAPIC vector bitmap into `VIRT_APIC` TMR.
pub fn vapic_sync_tmr(slot: usize, vcpu: usize, bitmap: [u64; 4]) {
    for i in 0..8 {
        let word64 = bitmap[i / 2];
        let word = if i % 2 == 0 {
            word64 as u32
        } else {
            (word64 >> 32) as u32
        };
        vapic_store(slot, vcpu, 0x180 + (i as u32) * 0x10, word);
    }
}

/// Side effects after hardware stored `val` at `VIRT_APIC[offset]`.
pub fn handle_apicv_write(offset: u32, val: u32) {
    let offset = offset & 0xFF0;
    match offset {
        REG_SVR => {
            // SAFETY: VMEXIT path.
            unsafe {
                (*APIC_SVR.p()) = val;
            }
            arm_guest_delivery_if_needed();
        }
        REG_LDR => {
            // SAFETY: VMEXIT path.
            unsafe {
                (*APIC_LDR.p()) = val & 0xFF00_0000;
            }
            vapic_write_reg(REG_LDR, val & 0xFF00_0000);
        }
        REG_DFR => {
            // SAFETY: VMEXIT path.
            unsafe {
                (*APIC_DFR.p()) = val | 0x0FFF_FFFF;
            }
            vapic_write_reg(REG_DFR, val | 0x0FFF_FFFF);
        }
        REG_ID => {
            // SAFETY: VMEXIT path. APIC ID is read-only; restore the
            // architectural value hardware just overwrote.
            vapic_write_reg(REG_ID, unsafe { *APIC_ID.p() });
        }
        REG_ESR => {
            APIC_ESR.store(0, Ordering::Release);
            vapic_write_reg(REG_ESR, 0);
        }
        REG_ICR_HIGH => {
            // SAFETY: VMEXIT path.
            unsafe {
                (*APIC_ICR_HIGH.p()) = val;
            }
        }
        REG_ICR_LOW => {
            // SAFETY: VMEXIT path. ICR_HIGH is a zero-exit virtualized
            // write; copy the live VIRT_APIC destination before decode.
            unsafe {
                *APIC_ICR_HIGH.p() = vapic_read_reg(REG_ICR_HIGH);
            }
            accept_icr_low(val);
            let cur = vapic_read_reg(REG_ICR_LOW);
            vapic_write_reg(REG_ICR_LOW, cur & !(1 << 12));
        }
        REG_LVT_CMCI => APIC_LVT_CMCI.store(val, Ordering::Release),
        REG_LVT_TIMER => {
            APIC_LVT_TIMER.store(val, Ordering::Release);
            arm_guest_delivery_if_needed();
        }
        REG_LVT_THERMAL => APIC_LVT_THERMAL.store(val, Ordering::Release),
        REG_LVT_PERF => APIC_LVT_PERF.store(val, Ordering::Release),
        REG_LVT_LINT0 => APIC_LVT_LINT0.store(val, Ordering::Release),
        REG_LVT_LINT1 => APIC_LVT_LINT1.store(val, Ordering::Release),
        REG_LVT_ERROR => APIC_LVT_ERROR.store(val, Ordering::Release),
        REG_INIT_COUNT => {
            start_countdown(val);
            vapic_refresh_cur_count();
        }
        REG_DIVIDE => {
            // SAFETY: VMEXIT path.
            unsafe {
                (*APIC_DIVIDE.p()) = val & 0b1011;
            }
            vapic_write_reg(REG_DIVIDE, val & 0b1011);
        }
        _ => {}
    }
}

/// After hardware cleared `ISR[vec]` and updated SVI/PPR.
pub fn handle_apicv_eoi_induced(vec: u8) {
    if vec == lvt_timer_vector() {
        // SAFETY: VMEXIT path. One vCPU's owed bit.
        unsafe {
            (*TIMER_OWED.p()) = false;
        }
    }
    crate::devices::guest_irq::ioapic_eoi(vec);
}

/// Refresh `EOI_EXIT_BITMAP*` and TMR when the IOAPIC level bitmap changes.
pub fn sync_apicv_eoi_bitmap() {
    if !apicv_active() {
        return;
    }
    let gen = crate::devices::guest_irq::ioapic_eoi_bitmap_gen();
    let s = slot::current();
    let v = slot::current_vcpu();
    if APICV_EOI_GEN.at(s, v).load(Ordering::Acquire) == gen {
        return;
    }
    let bits = crate::devices::guest_irq::ioapic_level_eoi_bitmap();
    vapic_sync_tmr(s, v, bits);
    #[cfg(target_os = "uefi")]
    {
        // SAFETY: VM-exit path; this vCPU's VMCS is current.
        unsafe {
            let _ = crate::vmx::ops::vmwrite(crate::vmx::fields::EOI_EXIT_BITMAP0, bits[0]);
            let _ = crate::vmx::ops::vmwrite(crate::vmx::fields::EOI_EXIT_BITMAP1, bits[1]);
            let _ = crate::vmx::ops::vmwrite(crate::vmx::fields::EOI_EXIT_BITMAP2, bits[2]);
            let _ = crate::vmx::ops::vmwrite(crate::vmx::fields::EOI_EXIT_BITMAP3, bits[3]);
        }
    }
    APICV_EOI_GEN.at(s, v).store(gen, Ordering::Release);
}

fn vapic_refresh_cur_count() {
    if !apicv_active() {
        return;
    }
    vapic_write_reg(REG_CUR_COUNT, current_count_raw());
}

fn seed_vapic_page(slot: usize, vcpu: usize) {
    // SAFETY: seeding this vCPU's Virtual-APIC page from its software bank.
    unsafe {
        // Capture live TPR before the page is wiped. TPR-shadow keeps the
        // guest's last CR8/TPR write on this page.
        let tpr = if TPR_SHADOW_ON.at(slot, vcpu).load(Ordering::Acquire) {
            vapic_read_tpr(slot, vcpu)
        } else {
            (*APIC_TPR.p_at(slot, vcpu)) & 0xFF
        };
        core::ptr::write_bytes(VIRT_APIC.p_at(slot, vcpu) as *mut u8, 0, 4096);
        vapic_store(slot, vcpu, REG_ID, (vcpu as u32) << 24);
        vapic_store(slot, vcpu, REG_VERSION, XAPIC_VERSION);
        vapic_store(slot, vcpu, REG_TPR, tpr);
        vapic_store(slot, vcpu, REG_LDR, *APIC_LDR.p_at(slot, vcpu));
        vapic_store(slot, vcpu, REG_DFR, *APIC_DFR.p_at(slot, vcpu));
        vapic_store(slot, vcpu, REG_SVR, *APIC_SVR.p_at(slot, vcpu));
        vapic_store(slot, vcpu, REG_ESR, 0);
        vapic_store(slot, vcpu, REG_ICR_HIGH, *APIC_ICR_HIGH.p_at(slot, vcpu));
        vapic_store(slot, vcpu, REG_LVT_CMCI, APIC_LVT_CMCI.at(slot, vcpu).load(Ordering::Acquire));
        vapic_store(
            slot,
            vcpu,
            REG_LVT_TIMER,
            APIC_LVT_TIMER.at(slot, vcpu).load(Ordering::Acquire),
        );
        vapic_store(
            slot,
            vcpu,
            REG_LVT_THERMAL,
            APIC_LVT_THERMAL.at(slot, vcpu).load(Ordering::Acquire),
        );
        vapic_store(
            slot,
            vcpu,
            REG_LVT_PERF,
            APIC_LVT_PERF.at(slot, vcpu).load(Ordering::Acquire),
        );
        vapic_store(
            slot,
            vcpu,
            REG_LVT_LINT0,
            APIC_LVT_LINT0.at(slot, vcpu).load(Ordering::Acquire),
        );
        vapic_store(
            slot,
            vcpu,
            REG_LVT_LINT1,
            APIC_LVT_LINT1.at(slot, vcpu).load(Ordering::Acquire),
        );
        vapic_store(
            slot,
            vcpu,
            REG_LVT_ERROR,
            APIC_LVT_ERROR.at(slot, vcpu).load(Ordering::Acquire),
        );
        vapic_store(
            slot,
            vcpu,
            REG_INIT_COUNT,
            APIC_INIT_COUNT.at(slot, vcpu).load(Ordering::Acquire),
        );
        vapic_store(slot, vcpu, REG_DIVIDE, *APIC_DIVIDE.p_at(slot, vcpu));
        for i in 0..8 {
            vapic_atomic_word(slot, vcpu, 0x200 + (i as u32) * 0x10).store(0, Ordering::Release);
        }
        drain_software_irr_into_vapic(slot, vcpu);
        for i in 0..8 {
            vapic_store(slot, vcpu, 0x100 + (i as u32) * 0x10, (*APIC_ISR.p_at(slot, vcpu))[i]);
        }
        vapic_store(slot, vcpu, REG_PPR, processor_priority_software(slot, vcpu, tpr));
        // Seed CUR_COUNT now. `vapic_refresh_cur_count` returns while
        // `APICV_ON` is still false, which is the case on this path.
        vapic_store(
            slot,
            vcpu,
            REG_CUR_COUNT,
            slot::with_vcpu(slot, vcpu, current_count_raw),
        );
    }
    vapic_sync_tmr(slot, vcpu, crate::devices::guest_irq::ioapic_level_eoi_bitmap());
}

/// Recompute `VIRT_APIC` PPR from live TPR and ISR (Intel SDM Vol. 3
/// §10.8.3.1). APICv reads this word; a stale PPR hides or invents a
/// deliverable IRQ after a software TPR/EOI fallback.
fn vapic_recompute_ppr(slot: usize, vcpu: usize) {
    let tpr = vapic_read_tpr(slot, vcpu) & 0xFF;
    let isr_class = isr_highest(slot, vcpu).map_or(0, |v| u32::from(v) & 0xF0);
    let ppr = if isr_class > (tpr & 0xF0) {
        isr_class
    } else {
        tpr
    };
    vapic_store(slot, vcpu, REG_PPR, ppr);
}

fn processor_priority_software(slot: usize, vcpu: usize, tpr: u32) -> u32 {
    // SAFETY: seed path; software ISR of this vCPU. `tpr` is the live
    // TPR-shadow value when that control is already armed.
    unsafe {
        let tpr = tpr & 0xFF;
        let isr = match highest_bit(APIC_ISR.p_at(slot, vcpu).cast_const()) {
            Some(v) => (v as u32) & 0xF0,
            None => 0,
        };
        if isr > (tpr & 0xF0) {
            isr
        } else {
            tpr
        }
    }
}

fn copy_vapic_to_software(slot: usize, vcpu: usize) {
    // SAFETY: disarm path; copy hardware-visible state back before software owns it.
    unsafe {
        (*APIC_TPR.p_at(slot, vcpu)) = vapic_load(slot, vcpu, REG_TPR) & 0xFF;
        (*APIC_SVR.p_at(slot, vcpu)) = vapic_load(slot, vcpu, REG_SVR);
        (*APIC_LDR.p_at(slot, vcpu)) = vapic_load(slot, vcpu, REG_LDR);
        (*APIC_DFR.p_at(slot, vcpu)) = vapic_load(slot, vcpu, REG_DFR);
        (*APIC_ICR_HIGH.p_at(slot, vcpu)) = vapic_load(slot, vcpu, REG_ICR_HIGH);
        for i in 0..8 {
            let irr = vapic_atomic_word(slot, vcpu, 0x200 + (i as u32) * 0x10).load(Ordering::Acquire);
            APIC_IRR.at(slot, vcpu)[i].store(irr, Ordering::Release);
            (*APIC_ISR.p_at(slot, vcpu))[i] = vapic_load(slot, vcpu, 0x100 + (i as u32) * 0x10);
        }
    }
}

fn apicv_note_timer_eoi() {
    if !apicv_active() {
        return;
    }
    let vec = lvt_timer_vector();
    let set = isr_word_load(slot::current(), slot::current_vcpu(), (vec / 32) as usize)
        & (1u32 << (vec % 32))
        != 0;
    if !set {
        // SAFETY: VMEXIT path.
        unsafe {
            if *TIMER_OWED.p() && !irr_is_set(slot::current(), slot::current_vcpu(), vec) {
                *TIMER_OWED.p() = false;
            }
        }
    }
}

/// Poll the virtual LAPIC timer and keep `CUR_COUNT` live under APICv.
pub fn poll_timer() -> bool {
    let fired = poll_timer_expiry();
    if apicv_active() {
        vapic_refresh_cur_count();
        apicv_note_timer_eoi();
    }
    fired
}

fn vapic_write_tpr(slot: usize, vcpu: usize, val: u32) {
    let page = VIRT_APIC.p_at(slot, vcpu) as *mut u8;
    // SAFETY: page is 4 KiB and owned by this vCPU; TPR is the u32 at 0x80.
    unsafe {
        core::ptr::write_volatile(page.add(0x80) as *mut u32, val & 0xFF);
    }
}

fn vapic_read_tpr(slot: usize, vcpu: usize) -> u32 {
    let page = VIRT_APIC.p_at(slot, vcpu) as *const u8;
    // SAFETY: same page as [`vapic_write_tpr`].
    unsafe { core::ptr::read_volatile(page.add(0x80) as *const u32) & 0xFF }
}

/// Highest IRR class that TPR is blocking, or 0 when idle / deliverable.
/// The result is always `<= VTPR[7:4]` (Intel SDM §26.2.1.1).
pub fn blocked_irr_tpr_threshold() -> u32 {
    let s = slot::current();
    let vcpu = slot::current_vcpu();
    let Some(v) = irr_highest(s, vcpu) else {
        return 0;
    };
    let tpr = tpr();
    if (tpr & 0xF0) >= (u32::from(v) & 0xF0) {
        u32::from(v >> 4).min((tpr >> 4) & 0xF)
    } else {
        0
    }
}

/// APIC TPR (8-bit). CR8 is bits 7:4.
pub fn tpr() -> u32 {
    if tpr_shadow_active() || apicv_active() {
        return vapic_read_tpr(slot::current(), slot::current_vcpu());
    }
    // SAFETY: VMEXIT / host-test path.
    unsafe { (*APIC_TPR.p()) & 0xFF }
}

pub fn set_tpr(val: u32) {
    // SAFETY: VMEXIT / host-test path.
    unsafe {
        (*APIC_TPR.p()) = val & 0xFF;
    }
    if tpr_shadow_active() || apicv_active() {
        vapic_write_tpr(slot::current(), slot::current_vcpu(), val);
    }
    if apicv_active() {
        vapic_recompute_ppr(slot::current(), slot::current_vcpu());
    }
}

/// Guest CR8 (TPR class 0..15). Linux `write_cr8` / `read_cr8`.
pub fn cr8() -> u64 {
    u64::from((tpr() >> 4) & 0xF)
}

pub fn set_cr8(val: u64) {
    set_tpr(((val as u32) & 0xF) << 4);
}

/// Deliver one Hyper-V cluster IPI vector to every set bit of `target_mask`.
///
/// Proven Core `validate_guest_ipi` confines each target to this slot and
/// rejects the host kick vector. Self sets IRR on this vCPU. A remote
/// target that is up is posted and woken.
pub fn send_cluster_ipi(target_mask: u64, vector: u8) {
    if vector < 16 {
        return;
    }
    let s = slot::current();
    let me = slot::current_vcpu();
    for v in 0..slot::vcpus() {
        if target_mask & (1u64 << v) == 0 {
            continue;
        }
        if crate::sched::ipi::validate_guest_ipi(
            s as u64,
            s as u64,
            v as u32,
            slot::vcpus() as u32,
            vector,
        )
        .is_err()
        {
            continue;
        }
        if v == me {
            set_irr(vector);
            // SAFETY: VMEXIT path; SELF_IPI_MASK is this vCPU's bank.
            unsafe {
                bit_set(SELF_IPI_MASK.p(), vector);
            }
            slot::wake_vcpu(s, v);
        } else if slot::vcpu_up(s, v) {
            post_remote(s, v, vector, true);
        }
    }
}

/// Latch a device IRQ (IOAPIC vector) into IRR. Stage 46 product ISO uses
/// this so Linux `ack_APIC_irq` EOI matches; bare VM-entry inject of the
/// same vector is the M3.12 `Fatal exception in interrupt` path.
pub fn latch_irr(vec: u8) {
    if vec >= 16 {
        set_irr(vec);
    }
}

/// MSI-X message. With one vCPU this is [`latch_irr`]. With more, the
/// address names the vCPU (destination in bits 19:12, logical when bit 2
/// is set).
pub fn latch_irr_msi(addr: u64, vec: u8) {
    let s = slot::current();
    if slot::vcpus() == 1 {
        latch_irr(vec);
        // A parked vCPU 0 waits on WAKE. IRR alone does not clear that wait
        // until the 200 µs AP poll (ADR-028 P1-A).
        slot::wake_vcpu(s, 0);
        return;
    }
    let v = pick_target(((addr >> 12) & 0xFF) as u8, addr & 4 != 0);
    if v == slot::current_vcpu() {
        latch_irr(vec);
        slot::wake_vcpu(s, v);
    } else if vec >= 16 {
        post_remote(s, v, vec, false);
    }
}

fn processor_priority() -> u32 {
    if apicv_active() {
        return vapic_load(slot::current(), slot::current_vcpu(), 0xA0);
    }
    // SAFETY: VMEXIT path.
    unsafe {
        let tpr = tpr();
        let isr = match highest_bit(APIC_ISR.p().cast_const()) {
            Some(v) => (v as u32) & 0xF0,
            None => 0,
        };
        let tpr_class = tpr & 0xF0;
        if isr > tpr_class {
            isr
        } else {
            tpr
        }
    }
}

/// Processor priority. APICv reads `VIRT_APIC` PPR at `0xA0`.
pub fn ppr() -> u32 {
    processor_priority()
}

/// Highest IRR vector, or `None` when IRR is empty.
pub fn highest_irr_vec() -> Option<u8> {
    irr_highest(slot::current(), slot::current_vcpu())
}

fn isr_reg_index(reg: u32) -> Option<usize> {
    if (REG_ISR_BASE..REG_ISR_BASE + 0x80).contains(&reg) && (reg & 0xF) == 0 {
        Some(((reg - REG_ISR_BASE) / 0x10) as usize)
    } else {
        None
    }
}

fn irr_reg_index(reg: u32) -> Option<usize> {
    if (REG_IRR_BASE..REG_IRR_BASE + 0x80).contains(&reg) && (reg & 0xF) == 0 {
        Some(((reg - REG_IRR_BASE) / 0x10) as usize)
    } else {
        None
    }
}

fn arm_guest_delivery_if_needed() {
    // SAFETY: VMEXIT path. INIT_COUNT is this vCPU's countdown.
    // KANI-TARGET: LAPIC one-shot arm (outside Proven Core).
    unsafe {
        // A count of 1 at divide 1 can expire between the TSC sample in
        // start_countdown and a CUR_COUNT read. INIT_COUNT still says the
        // guest armed a timer.
        if TIMER_RUNNING.load(Ordering::Acquire) && timer_should_deliver() && APIC_INIT_COUNT.load(Ordering::Acquire) != 0 {
            (*HOST_TIMER_FOR_GUEST.p()) = true;
            (*PENDING_VECTOR.p()) = Some(lvt_timer_vector());
        }
    }
}

/// Elapsed APIC timer counts since INIT_COUNT write (may exceed INIT).
fn elapsed_counts() -> u64 {
    // SAFETY: VMEXIT path. The countdown words belong to this vCPU.
    // KANI-TARGET: LAPIC countdown from the TSC (outside Proven Core).
    unsafe {
        if !TIMER_RUNNING.load(Ordering::Acquire) || APIC_INIT_COUNT.load(Ordering::Acquire) == 0 {
            return 0;
        }
        let elapsed_tsc = cpu::rdtsc().wrapping_sub((*TIMER_START_TSC.p()));
        apic_counts_from_tsc(
            elapsed_tsc,
            divide_value((*APIC_DIVIDE.p())),
            crate::boot::raynu_f_flag::tsc_hz(),
        )
    }
}

fn current_count_raw() -> u32 {
    // SAFETY: VMEXIT path.
    unsafe {
        if !TIMER_RUNNING.load(Ordering::Acquire) || APIC_INIT_COUNT.load(Ordering::Acquire) == 0 {
            return 0;
        }
        let init = APIC_INIT_COUNT.load(Ordering::Acquire) as u64;
        let elapsed = elapsed_counts();
        if (APIC_LVT_TIMER.load(Ordering::Acquire) & LVT_PERIODIC) != 0 {
            if init == 0 {
                return 0;
            }
            let phase = elapsed % init;
            (init - phase) as u32
        } else if elapsed >= init {
            0
        } else {
            (init - elapsed) as u32
        }
    }
}

fn handle_eoi() {
    let v = if apicv_active() {
        isr_highest(slot::current(), slot::current_vcpu())
    } else {
        highest_bit(APIC_ISR.p().cast_const())
    };
    if let Some(v) = v {
        if apicv_active() {
            let s = slot::current();
            let vcpu = slot::current_vcpu();
            let off = 0x100 + u32::from(v / 32) * 0x10;
            let word = vapic_load(s, vcpu, off) & !(1u32 << (v % 32));
            vapic_store(s, vcpu, off, word);
            vapic_recompute_ppr(s, vcpu);
            #[cfg(target_os = "uefi")]
            {
                let svi = isr_highest(s, vcpu).unwrap_or(0);
                // SAFETY: VM-exit path; this vCPU's VMCS is current.
                unsafe {
                    let gis = crate::vmx::ops::vmread(crate::vmx::fields::GUEST_INTR_STATUS)
                        .unwrap_or(0);
                    let _ = crate::vmx::ops::vmwrite(
                        crate::vmx::fields::GUEST_INTR_STATUS,
                        (gis & 0xFF) | (u64::from(svi) << 8),
                    );
                }
            }
        } else {
            bit_clear(APIC_ISR.p(), v);
        }
        // An EOI of the timer vector without a new INIT_COUNT is NO_HZ_IDLE.
        // Relatch must not put that vector back.
        if v == lvt_timer_vector() {
            // SAFETY: VMEXIT path. One vCPU's owed bit.
            // KANI-TARGET: LAPIC timer EOI clears the owed vector (outside Proven Core).
            unsafe {
                (*TIMER_OWED.p()) = false;
            }
        }
        crate::devices::guest_irq::ioapic_eoi(v);
    }
}

fn read_reg(reg: u32) -> u32 {
    // SAFETY: single-threaded VMEXIT path.
    unsafe {
        if let Some(i) = isr_reg_index(reg) {
            return isr_word_load(slot::current(), slot::current_vcpu(), i);
        }
        if let Some(i) = irr_reg_index(reg) {
            return irr_word_load(slot::current(), slot::current_vcpu(), i);
        }
        match reg {
            REG_ID => (*APIC_ID.p()),
            REG_VERSION => XAPIC_VERSION,
            REG_TPR => tpr(),
            REG_PPR => processor_priority(),
            REG_EOI => 0,
            REG_SVR => (*APIC_SVR.p()),
            REG_ESR => 0,
            REG_LVT_CMCI => APIC_LVT_CMCI.load(Ordering::Acquire),
            REG_LVT_TIMER => APIC_LVT_TIMER.load(Ordering::Acquire),
            REG_LVT_THERMAL => APIC_LVT_THERMAL.load(Ordering::Acquire),
            REG_LVT_PERF => APIC_LVT_PERF.load(Ordering::Acquire),
            REG_LVT_LINT0 => APIC_LVT_LINT0.load(Ordering::Acquire),
            REG_LVT_LINT1 => APIC_LVT_LINT1.load(Ordering::Acquire),
            REG_LVT_ERROR => APIC_LVT_ERROR.load(Ordering::Acquire),
            REG_INIT_COUNT => APIC_INIT_COUNT.load(Ordering::Acquire),
            REG_CUR_COUNT => current_count_raw(),
            REG_DIVIDE => (*APIC_DIVIDE.p()),
            REG_ICR_HIGH => icr_high_live(),
            REG_LDR => {
                if slot::vcpus() > 1 {
                    *APIC_LDR.p()
                } else {
                    0
                }
            }
            REG_DFR => {
                if slot::vcpus() > 1 {
                    *APIC_DFR.p()
                } else {
                    0
                }
            }
            _ => 0,
        }
    }
}

/// Start / restart the virtual countdown from `val`.
fn start_countdown(val: u32) {
    // SAFETY: VMEXIT path.
    unsafe {
        APIC_INIT_COUNT.store(val, Ordering::Release);
        if val == 0 {
            TIMER_RUNNING.store(false, Ordering::Release);
            (*HOST_TIMER_FOR_GUEST.p()) = false;
            (*PENDING_VECTOR.p()) = None;
            TIMER_DEADLINE_TSC.store(0, Ordering::Release);
            (*TIMER_OWED.p()) = false;
            return;
        }
        let now = cpu::rdtsc();
        (*TIMER_START_TSC.p()) = now;
        let period = timer_period_tsc(
            val,
            divide_value((*APIC_DIVIDE.p())),
            crate::boot::raynu_f_flag::tsc_hz(),
        );
        TIMER_DEADLINE_TSC.store(now.wrapping_add(period), Ordering::Release);
        (*TIMER_OWED.p()) = false;
        TIMER_RUNNING.store(true, Ordering::Release);
        arm_guest_delivery_if_needed();
    }
    if apicv_active() {
        vapic_write_reg(REG_INIT_COUNT, val);
        vapic_refresh_cur_count();
    }
}

fn vapic_software_mirror_ok(reg: u32) -> bool {
    let reg = reg & 0xFF0;
    if matches!(
        reg,
        REG_EOI | REG_TPR | REG_PPR | REG_ID | REG_VERSION | REG_CUR_COUNT
    ) {
        return false;
    }
    // ISR / TMR / IRR are hardware-owned while APICv is on.
    if (0x100..0x280).contains(&reg) {
        return false;
    }
    true
}

fn write_reg(reg: u32, val: u32) {
    // SAFETY: single-threaded VMEXIT path.
    unsafe {
        match reg {
            REG_TPR => set_tpr(val),
            REG_EOI => handle_eoi(),
            REG_SVR => {
                (*APIC_SVR.p()) = val;
                arm_guest_delivery_if_needed();
            }
            REG_ESR => APIC_ESR.store(0, Ordering::Release),
            REG_LVT_CMCI => APIC_LVT_CMCI.store(val, Ordering::Release),
            REG_LVT_TIMER => {
                APIC_LVT_TIMER.store(val, Ordering::Release);
                arm_guest_delivery_if_needed();
            }
            REG_LVT_THERMAL => APIC_LVT_THERMAL.store(val, Ordering::Release),
            REG_LVT_PERF => APIC_LVT_PERF.store(val, Ordering::Release),
            REG_LVT_LINT0 => APIC_LVT_LINT0.store(val, Ordering::Release),
            REG_LVT_LINT1 => APIC_LVT_LINT1.store(val, Ordering::Release),
            REG_LVT_ERROR => APIC_LVT_ERROR.store(val, Ordering::Release),
            REG_DIVIDE => (*APIC_DIVIDE.p()) = val & 0b1011,
            REG_INIT_COUNT => start_countdown(val),
            REG_ICR_HIGH => (*APIC_ICR_HIGH.p()) = val,
            REG_ICR_LOW => accept_icr_low(val),
            REG_LDR => (*APIC_LDR.p()) = val & 0xFF00_0000,
            REG_DFR => (*APIC_DFR.p()) = val | 0x0FFF_FFFF,
            REG_ID | REG_VERSION | REG_CUR_COUNT | REG_PPR => {}
            _ => {
                // ISR/IRR are read-only; ignore guest stores.
            }
        }
        if apicv_active() && vapic_software_mirror_ok(reg) {
            // ICR_HIGH, SVR, LDR, and DFR read back from VIRT_APIC while
            // APICv is on, so mirroring `read_reg` would rewrite the old page.
            let mirrored = match reg & 0xFF0 {
                REG_ICR_HIGH => val,
                REG_SVR => val,
                REG_LDR => val & 0xFF00_0000,
                REG_DFR => val | 0x0FFF_FFFF,
                _ => read_reg(reg),
            };
            vapic_store(slot::current(), slot::current_vcpu(), reg & 0xFF0, mirrored);
        }
    }
}

/// True when the hypervisor should arm a host one-shot for the guest timer.
pub fn host_timer_armed_for_guest() -> bool {
    // SAFETY: VMEXIT path.
    unsafe { (*HOST_TIMER_FOR_GUEST.p()) }
}

/// Guest-UEFI has no host LAPIC one-shot. Poll CUR_COUNT on VMX preempt/HLT
/// and latch IRR when the virtual countdown reaches zero. Does not inject.
pub fn poll_timer_expiry() -> bool {
    // SAFETY: VMEXIT path. The deadline word is this vCPU's.
    // KANI-TARGET: LAPIC deadline poll (outside Proven Core).
    unsafe {
        if !(*HOST_TIMER_FOR_GUEST.p()) || !TIMER_RUNNING.load(Ordering::Acquire) || APIC_INIT_COUNT.load(Ordering::Acquire) == 0 {
            return false;
        }
        let deadline = TIMER_DEADLINE_TSC.load(Ordering::Acquire);
        if deadline != 0 {
            if cpu::rdtsc() < deadline {
                return false;
            }
        } else if elapsed_counts() < APIC_INIT_COUNT.load(Ordering::Acquire) as u64 {
            return false;
        }
    }
    on_host_timer_fire()
}

/// HLT-exiting spends no guest time, so `poll_timer_expiry` never sees
/// CUR_COUNT hit 0 while BDS CpuSleeps. Force LVT expiry into IRR.
/// If LVT is still masked (reset `0xEF`), use vec 0x20 (iron `eac424b`
/// IDT[0x20] writes CR8). If OVMF already unmasked, keep that vector.
/// firmware LAPIC timer expiry. Not `ISO-INSTALL-OK`.
pub fn force_firmware_lapic_timer_expiry() -> bool {
    // SAFETY: VMEXIT / host-test path.
    unsafe {
        let masked = (APIC_LVT_TIMER.load(Ordering::Acquire) & LVT_MASKED) != 0;
        if masked {
            let next = (APIC_LVT_TIMER.load(Ordering::Acquire) & !0xFF & !LVT_MASKED)
                | 0x20
                | LVT_PERIODIC;
            APIC_LVT_TIMER.store(next, Ordering::Release);
        } else {
            APIC_LVT_TIMER.store((APIC_LVT_TIMER.load(Ordering::Acquire) & !LVT_MASKED) | LVT_PERIODIC, Ordering::Release);
        }
        (*APIC_SVR.p()) |= SVR_ENABLED;
        if APIC_INIT_COUNT.load(Ordering::Acquire) == 0 {
            APIC_INIT_COUNT.store(1, Ordering::Release);
        }
        (*TIMER_START_TSC.p()) = 0;
        TIMER_DEADLINE_TSC.store(0, Ordering::Release);
        TIMER_RUNNING.store(true, Ordering::Release);
        (*HOST_TIMER_FOR_GUEST.p()) = true;
        (*PENDING_VECTOR.p()) = Some(lvt_timer_vector());
    }
    on_host_timer_fire()
}

/// True when IRR holds a vector deliverable against the current PPR.
pub fn has_deliverable_irr() -> bool {
    let Some(vec) = irr_highest(slot::current(), slot::current_vcpu()) else {
        return false;
    };
    let ppr = processor_priority() & 0xF0;
    ((vec as u32) & 0xF0) > ppr
}

/// True when IRR has any latched vector, ignoring TPR/PPR.
/// firmware HLT ignores TPR. Not `ISO-INSTALL-OK`.
pub fn has_pending_irr() -> bool {
    irr_highest(slot::current(), slot::current_vcpu()).is_some()
}

/// True when IRR holds `vec` (does not consult TPR/PPR).
/// firmware prefer ATA IRR. Not `ISO-INSTALL-OK`.
pub fn has_irr_vec(vec: u8) -> bool {
    if vec < 16 {
        return false;
    }
    irr_is_set(slot::current(), slot::current_vcpu(), vec)
}

/// LVT timer vector is sitting in IRR. Does not consume it.
pub fn timer_vector_pending() -> bool {
    has_irr_vec(lvt_timer_vector())
}

/// One-shot mode latches IRR once. If that vector is never taken, the
/// guest does not write `INIT_COUNT` again and the clock stops.
/// A write of 0 is a cancel and stays idle. Iron `4ed6522c`: `sleep 1`
/// returned, then `timeout` did not.
pub fn relatch_if_idle(now: u64) -> bool {
    let gap = relatch_gap_tsc(crate::boot::raynu_f_flag::tsc_hz());
    // SAFETY: VMEXIT / host-test path. LVT and IRR are the virtual APIC.
    // KANI-TARGET: stalled one-shot relatch (outside Proven Core).
    unsafe {
        if !timer_should_deliver() || timer_vector_pending() {
            return false;
        }
        if APIC_INIT_COUNT.load(Ordering::Acquire) == 0 || (TIMER_RUNNING.load(Ordering::Acquire) && (*HOST_TIMER_FOR_GUEST.p())) {
            return false;
        }
        // The guest EOI'd this vector and did not write INIT_COUNT again.
        if !(*TIMER_OWED.p()) {
            return false;
        }
        if (*TIMER_RELA_TSC.p()) != 0 && now.wrapping_sub((*TIMER_RELA_TSC.p())) < gap {
            return false;
        }
        (*TIMER_RELA_TSC.p()) = now;
        set_irr(lvt_timer_vector());
        true
    }
}

/// TSC deadline of the running, unmasked local-APIC timer.
pub fn next_deadline_tsc() -> Option<u64> {
    next_deadline_tsc_at(slot::current(), slot::current_vcpu())
}

/// Slot- and vCPU-named LAPIC deadline. Safe with `GuestLock` dropped.
pub fn next_deadline_tsc_at(s: usize, v: usize) -> Option<u64> {
    if s >= slot::MAX_GUESTS || v >= slot::MAX_VCPUS {
        return None;
    }
    if !TIMER_RUNNING.at(s, v).load(Ordering::Acquire)
        || APIC_INIT_COUNT.at(s, v).load(Ordering::Acquire) == 0
    {
        return None;
    }
    if (APIC_LVT_TIMER.at(s, v).load(Ordering::Acquire) & LVT_MASKED) != 0 {
        return None;
    }
    let d = TIMER_DEADLINE_TSC.at(s, v).load(Ordering::Acquire);
    if d == 0 {
        None
    } else {
        Some(d)
    }
}

/// Move the LVT timer vector from IRR into ISR.
/// A higher device bit stays pending. Not `ISO-INSTALL-OK`.
pub fn take_timer_vector() -> Option<u32> {
    let vec = lvt_timer_vector();
    take_irr_vec(vec, false)
}

/// Host LAPIC one-shot expired for a guest-armed virtual timer.
/// Latches IRR (and GTIMER3); does **not** by itself program VM-entry inject.
pub fn on_host_timer_fire() -> bool {
    // SAFETY: VMEXIT path. Deadline and owed bit are this vCPU's.
    // KANI-TARGET: periodic LAPIC deadline advance (outside Proven Core).
    unsafe {
        if !(*HOST_TIMER_FOR_GUEST.p()) {
            return false;
        }
        (*HOST_TIMER_FOR_GUEST.p()) = false;
        let v = (*PENDING_VECTOR.p()).unwrap_or(lvt_timer_vector());
        (*PENDING_VECTOR.p()) = None;
        if timer_should_deliver() {
            set_irr(v);
            (*TIMER_OWED.p()) = true;
        }
        if !(*GTIMER3_OK.p()) {
            (*GTIMER3_OK.p()) = true;
            (*GTIMER3_PRINT.p()) = true;
        }
        if (APIC_LVT_TIMER.load(Ordering::Acquire) & LVT_PERIODIC) != 0
            && APIC_INIT_COUNT.load(Ordering::Acquire) != 0
            && timer_should_deliver()
        {
            let period = timer_period_tsc(
                APIC_INIT_COUNT.load(Ordering::Acquire),
                divide_value(*APIC_DIVIDE.p()),
                crate::boot::raynu_f_flag::tsc_hz(),
            );
            let now = cpu::rdtsc();
            let prev = TIMER_DEADLINE_TSC.load(Ordering::Acquire);
            let base = if prev == 0 { now } else { prev };
            let next = advance_periodic_deadline(base, now, period);
            TIMER_DEADLINE_TSC.store(next, Ordering::Release);
            // Phase base is one period before the new deadline, so the
            // count reads the remainder of this period.
            (*TIMER_START_TSC.p()) = next.wrapping_sub(period);
            TIMER_RUNNING.store(true, Ordering::Release);
            arm_guest_delivery_if_needed();
        } else {
            TIMER_RUNNING.store(false, Ordering::Release);
            TIMER_DEADLINE_TSC.store(0, Ordering::Release);
        }
        if apicv_active() {
            vapic_refresh_cur_count();
        }
        true
    }
}

fn take_irr_vector(ignore_tpr: bool) -> Option<u32> {
    // SAFETY: VMEXIT path.
    unsafe {
        let vec = irr_highest(slot::current(), slot::current_vcpu())?;
        if !ignore_tpr {
            let ppr = processor_priority() & 0xF0;
            if ((vec as u32) & 0xF0) <= ppr {
                return None;
            }
        }
        irr_clear(slot::current(), slot::current_vcpu(), vec);
        if apicv_active() {
            let s = slot::current();
            let vcpu = slot::current_vcpu();
            let off = 0x100 + u32::from(vec / 32) * 0x10;
            let word = vapic_load(s, vcpu, off) | (1u32 << (vec % 32));
            vapic_store(s, vcpu, off, word);
        } else {
            bit_set(APIC_ISR.p(), vec);
        }
        // Timer LVT vector (typically 0xEF) → M3.12 APIC-OK.
        if vec == lvt_timer_vector() || vec == 0xEF {
            if !(*APIC_OK.p()) {
                (*APIC_OK.p()) = true;
                (*APIC_OK_PRINT.p()) = true;
            }
        }
        Some(vec as u32)
    }
}

/// Move the highest deliverable IRR bit into ISR and return its vector.
pub fn take_deliverable_vector() -> Option<u32> {
    take_irr_vector(false)
}

/// IRR→ISR ignoring TPR/PPR. Firmware BDS CpuSleep after BOTH-OK.
/// firmware HLT ignores TPR. Not `ISO-INSTALL-OK`.
pub fn take_highest_irr() -> Option<u32> {
    take_irr_vector(true)
}

/// Move one chosen IRR bit into ISR. Firmware PACKET prefers ATA `0x2E`
/// over LVT `0xEF` so ignore-TPR does not livelock the timer ISR
/// (iron `ea30da1`). After ataio, `has_deliverable_irr` drops class `0x20`
/// while CR8>=2 (iron `084430f`). firmware prefer ATA IRR.
/// Not `ISO-INSTALL-OK`.
pub fn take_irr_vec(vec: u8, ignore_tpr: bool) -> Option<u32> {
    if vec < 16 {
        return None;
    }
    // SAFETY: VMEXIT / host-test path.
    unsafe {
        if !irr_is_set(slot::current(), slot::current_vcpu(), vec) {
            return None;
        }
        if !ignore_tpr {
            let ppr = processor_priority() & 0xF0;
            if ((vec as u32) & 0xF0) <= ppr {
                return None;
            }
        }
        irr_clear(slot::current(), slot::current_vcpu(), vec);
        if apicv_active() {
            let s = slot::current();
            let vcpu = slot::current_vcpu();
            let off = 0x100 + u32::from(vec / 32) * 0x10;
            let word = vapic_load(s, vcpu, off) | (1u32 << (vec % 32));
            vapic_store(s, vcpu, off, word);
        } else {
            bit_set(APIC_ISR.p(), vec);
        }
        if vec == lvt_timer_vector() || vec == 0xEF {
            if !(*APIC_OK.p()) {
                (*APIC_OK.p()) = true;
                (*APIC_OK_PRINT.p()) = true;
            }
        }
        Some(vec as u32)
    }
}

/// True once after GTIMER3 latches; caller should print the COM1 marker.
pub fn take_gtimer3_latch() -> bool {
    // SAFETY: VMEXIT path.
    unsafe {
        if (*GTIMER3_PRINT.p()) {
            (*GTIMER3_PRINT.p()) = false;
            true
        } else {
            false
        }
    }
}

/// True once after the first IRR/ISR LVT deliver; caller prints APIC-OK.
pub fn take_apic_ok_latch() -> bool {
    // SAFETY: VMEXIT path.
    unsafe {
        if (*APIC_OK_PRINT.p()) {
            (*APIC_OK_PRINT.p()) = false;
            true
        } else {
            false
        }
    }
}

pub fn gtimer3_ok() -> bool {
    // SAFETY: written on VMEXIT; read for gate.
    unsafe { (*GTIMER3_OK.p()) }
}

pub fn apic_ok() -> bool {
    // SAFETY: written on VMEXIT; read for gate / IRQ0 drop.
    unsafe { (*APIC_OK.p()) }
}

pub fn rdmsr(index: u32) -> Option<u64> {
    if !is_x2apic_msr(index) {
        return None;
    }
    Some(read_reg(reg_from_msr(index)) as u64)
}

/// Handle x2APIC WRMSR. Returns whether the host one-shot should be armed.
pub fn wrmsr(index: u32, value: u64) -> Option<bool> {
    if !is_x2apic_msr(index) {
        return None;
    }
    write_reg(reg_from_msr(index), value as u32);
    Some(unsafe { (*HOST_TIMER_FOR_GUEST.p()) })
}

/// Stamp a 4 KiB xAPIC MMIO image (version ≠ 0, LVTs masked, flat DFR).
///
/// Guest-UEFI maps this at GPA `0xFEE00000` so OVMF `MmioRead32` of
/// the version register is not the 2 MiB platform-sink zero page.
pub fn fill_xapic_page(page: &mut [u8]) {
    if page.len() < 0x400 {
        return;
    }
    page[..0x400].fill(0);
    fn poke(page: &mut [u8], off: usize, v: u32) {
        page[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
    poke(page, REG_VERSION as usize, XAPIC_VERSION);
    poke(page, 0xE0, 0xFFFF_FFFF); // DFR flat
    poke(page, REG_SVR as usize, 0xFF | SVR_ENABLED);
    for off in [0x320usize, 0x330, 0x340, 0x350, 0x360, 0x370] {
        poke(page, off, LVT_MASKED);
    }
}

/// Handle APIC MMIO access at `gpa`.
pub fn mmio_access(gpa: u64, is_write: bool, write_val: u32) -> Option<Option<u32>> {
    let reg = reg_from_gpa(gpa)?;
    if is_write {
        write_reg(reg, write_val);
        Some(None)
    } else {
        Some(Some(read_reg(reg)))
    }
}

/// Per-vCPU LAPIC snapshot for B13-D10 stop telemetry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LapicDiag {
    pub svr: u32,
    pub lvt_timer: u32,
    pub tpr: u32,
    pub isr_hi: u32,
    pub irr_hi: u32,
    pub ldr: u32,
    pub dfr: u32,
    pub init_count: u32,
    pub cur_count: u32,
}

fn highest_vec_in_words(words: [u32; 8]) -> u32 {
    for i in (0..8).rev() {
        let w = words[i];
        if w != 0 {
            return (i as u32) * 32 + (31 - w.leading_zeros());
        }
    }
    0
}

/// Record one Windows IPI. Linux (`guest_hyperv` off) stays a no-op.
fn note_win_ipi(src: u8, high: u32, low: u32, mask: u8) {
    if !crate::devices::guest_hyperv::enabled() {
        return;
    }
    let i = (IPI_N.fetch_add(1, Ordering::AcqRel) as usize) % IPI_RING;
    IPI_SRC[i].store(u32::from(src), Ordering::Release);
    IPI_HIGH[i].store(high, Ordering::Release);
    IPI_LOW[i].store(low, Ordering::Release);
    IPI_MASK[i].store(u32::from(mask), Ordering::Release);
}

/// Clear the Windows IPI ring for this slot.
pub fn reset_ipi_ring() {
    IPI_N.store(0, Ordering::Release);
    for i in 0..IPI_RING {
        IPI_SRC[i].store(0, Ordering::Release);
        IPI_HIGH[i].store(0, Ordering::Release);
        IPI_LOW[i].store(0, Ordering::Release);
        IPI_MASK[i].store(0, Ordering::Release);
    }
}

/// Oldest-to-newest IPI ring: `(src, high, low, mask)` and the live count.
pub fn ipi_ring_snap() -> ([(u8, u32, u32, u8); IPI_RING], u32) {
    let n = IPI_N.load(Ordering::Acquire);
    let mut out = [(0u8, 0u32, 0u32, 0u8); IPI_RING];
    let (start, count) = if n <= IPI_RING as u32 {
        (0usize, n as usize)
    } else {
        ((n as usize) % IPI_RING, IPI_RING)
    };
    for k in 0..count {
        let i = (start + k) % IPI_RING;
        out[k] = (
            IPI_SRC[i].load(Ordering::Acquire) as u8,
            IPI_HIGH[i].load(Ordering::Acquire),
            IPI_LOW[i].load(Ordering::Acquire),
            IPI_MASK[i].load(Ordering::Acquire) as u8,
        );
    }
    (out, n)
}

/// Post-EBS stop snapshot: SVR, LVT timer, TPR, init count, current count,
/// and the highest IRR vector (0 when IRR is empty).
pub fn diag_snap() -> (u32, u32, u32, u32, u32, u32) {
    // SAFETY: VMEXIT / stop path; this vCPU's APIC words.
    unsafe {
        let mut irr = 0u32;
        for i in (0..8).rev() {
            let w = irr_word_load(slot::current(), slot::current_vcpu(), i);
            if w != 0 {
                irr = (i as u32) * 32 + (31 - w.leading_zeros());
                break;
            }
        }
        (
            if apicv_active() {
                vapic_read_reg(REG_SVR)
            } else {
                *APIC_SVR.p()
            },
            APIC_LVT_TIMER.load(Ordering::Acquire),
            tpr(),
            APIC_INIT_COUNT.load(Ordering::Acquire),
            current_count_raw(),
            irr,
        )
    }
}

/// Snapshot one vCPU's LAPIC. Callable from stop while `GuestLock[slot]` is
/// held and `raynu_f_stop` has not yet called `smp_collapse`.
///
/// # Safety
/// `raynu_f_post_ebs_stop_summary` runs inside `raynu_f_stop` before
/// `leave_to_e4` / `smp_collapse`. `GuestLock[slot]` is held, so no AP of
/// this slot is inside a VMEXIT handler: APs are in guest mode, spinning
/// on `GuestLock[slot]`, or sleeping in `ap_halt_pause`. `ap_halt_pause`
/// reads `next_deadline_tsc` before `yield_guest_until` drops the lock and
/// does not touch LAPIC cells afterwards. `home.rs` LAPIC access runs only
/// on the exit path while that core holds `GuestLock`. `PerVcpuCell` words
/// of `vcpu != 0` are therefore not concurrently mutated during this read.
pub fn diag_snap_vcpu(slot_n: usize, vcpu: usize) -> LapicDiag {
    slot::with_vcpu(slot_n, vcpu, || {
        // SAFETY: see the function comment. Stop holds GuestLock[slot].
        unsafe {
            let mut isr = [0u32; 8];
            let mut irr_words = [0u32; 8];
            for i in 0..8 {
                isr[i] = isr_word_load(slot_n, vcpu, i);
                irr_words[i] = irr_word_load(slot_n, vcpu, i);
            }
            let apicv = apicv_active_for(slot_n, vcpu);
            LapicDiag {
                svr: if apicv {
                    vapic_load(slot_n, vcpu, REG_SVR)
                } else {
                    *APIC_SVR.p()
                },
                lvt_timer: APIC_LVT_TIMER.load(Ordering::Acquire),
                tpr: tpr(),
                isr_hi: highest_vec_in_words(isr),
                irr_hi: highest_vec_in_words(irr_words),
                ldr: if apicv {
                    vapic_load(slot_n, vcpu, REG_LDR)
                } else {
                    *APIC_LDR.p()
                },
                dfr: if apicv {
                    vapic_load(slot_n, vcpu, REG_DFR)
                } else {
                    *APIC_DFR.p()
                },
                init_count: APIC_INIT_COUNT.load(Ordering::Acquire),
                cur_count: current_count_raw(),
            }
        }
    })
}

/// F7: restore power-on LAPIC statics for a RayNu-F relaunch. Does not
/// touch EPT or the xAPIC MMIO GPA. Not `ISO-INSTALL-OK`.
pub fn reset() {
    // SAFETY: BSP-only guest-UEFI path; the guest is halted for relaunch.
    // KANI-TARGET: guest-UEFI LAPIC reset (outside Proven Core).
    unsafe {
        (*APIC_ID.p()) = (slot::current_vcpu() as u32) << 24;
        (*APIC_LDR.p()) = 0;
        (*APIC_DFR.p()) = 0xFFFF_FFFF;
        (*APIC_TPR.p()) = 0;
        core::ptr::write_bytes(VIRT_APIC.p() as *mut u8, 0, 4096);
        (*APIC_SVR.p()) = 0xFF | SVR_ENABLED;
        APIC_LVT_TIMER.store(LVT_MASKED | 0xEF, Ordering::Release);
        APIC_ESR.store(0, Ordering::Release);
        APIC_LVT_CMCI.store(LVT_MASKED, Ordering::Release);
        APIC_LVT_THERMAL.store(LVT_MASKED, Ordering::Release);
        APIC_LVT_PERF.store(LVT_MASKED, Ordering::Release);
        APIC_LVT_LINT0.store(LVT_MASKED, Ordering::Release);
        APIC_LVT_LINT1.store(LVT_MASKED, Ordering::Release);
        APIC_LVT_ERROR.store(LVT_MASKED, Ordering::Release);
        (*APIC_DIVIDE.p()) = 0b0011;
        APIC_INIT_COUNT.store(0, Ordering::Release);
        (*APIC_ISR.p()) = [0; 8];
        for w in APIC_IRR.iter() { w.store(0, Ordering::Release); }
        (*APIC_ICR_HIGH.p()) = 0;
        (*SELF_IPI_MASK.p()) = [0; 8];
        (*HOST_TIMER_FOR_GUEST.p()) = false;
        (*GTIMER3_OK.p()) = false;
        (*GTIMER3_PRINT.p()) = false;
        (*APIC_OK.p()) = false;
        (*APIC_OK_PRINT.p()) = false;
        (*PENDING_VECTOR.p()) = None;
        (*TIMER_START_TSC.p()) = 0;
        TIMER_DEADLINE_TSC.store(0, Ordering::Release);
        (*TIMER_OWED.p()) = false;
        (*TIMER_RELA_TSC.p()) = 0;
        TIMER_RUNNING.store(false, Ordering::Release);
    }
    NMI_PENDING.store(false, Ordering::Release);
    AP_INIT.store(false, Ordering::Release);
    AP_SIPI.store(0xFFFF, Ordering::Release);
    if apicv_active() {
        seed_vapic_page(slot::current(), slot::current_vcpu());
    }
}

/// Wrapping-add `delta` to a non-zero LAPIC TSC stamp. Zero stays zero.
pub fn shift_deadline(stamp: u64, delta: u64) -> u64 {
    crate::mgmt::guest_pause::shift_tsc_stamp(stamp, delta)
}

/// Shift every vCPU timer of `slot` by the pause duration. Caller holds
/// `GuestLock[slot]`. One-shot, periodic, and the stalled-timer relatch
/// stamp all move so they do not burst-expire on resume.
pub fn shift_timers_for_pause(slot: usize, delta: u64) {
    if delta == 0 {
        return;
    }
    for v in 0..slot::MAX_VCPUS {
        slot::with_vcpu(slot, v, || {
            let d = TIMER_DEADLINE_TSC.load(Ordering::Acquire);
            TIMER_DEADLINE_TSC.store(shift_deadline(d, delta), Ordering::Release);
            // SAFETY: GuestLock[slot] is held; these cells are this vCPU's.
            // KANI-TARGET: LAPIC pause deadline shift (outside Proven Core).
            unsafe {
                *TIMER_START_TSC.p() = shift_deadline(*TIMER_START_TSC.p(), delta);
                *TIMER_RELA_TSC.p() = shift_deadline(*TIMER_RELA_TSC.p(), delta);
            }
        });
    }
}

/// Trap x2APIC MSRs in a zeroed MSR bitmap page (read + write maps).
///
/// SAFETY: `bitmap` is a writable zeroed 4K frame.
pub unsafe fn trap_x2apic_msrs(bitmap: u64) {
    let base = bitmap as *mut u8;
    for msr in X2APIC_MSR_BASE..=X2APIC_MSR_LAST {
        set_msr_bit(base, msr, true);
        set_msr_bit(base, msr, false);
    }
    set_msr_bit(base, 0x1B, true);
    set_msr_bit(base, 0x1B, false);
}

unsafe fn set_msr_bit(bitmap: *mut u8, msr: u32, read: bool) {
    let region = if read { 0usize } else { 1024 };
    let idx = region + (msr as usize) / 8;
    let bit = (msr % 8) as u8;
    let p = bitmap.add(idx);
    let cur = core::ptr::read_volatile(p);
    core::ptr::write_volatile(p, cur | (1 << bit));
}

crate::devices::snap_codec::snap_hooks!(b"LAPC");

/// B16: every vCPU's local APIC of the current slot. TPR shadow and APICv
/// belong to the live VMCS, so a record taken under other controls is refused.
fn snap_walk(io: &mut crate::devices::snap_codec::SnapIo<'_>) {
    let s = slot::current();
    for v in 0..slot::MAX_VCPUS {
        slot::with_vcpu(s, v, || snap_vcpu(io, s, v));
    }
}

fn snap_vcpu(io: &mut crate::devices::snap_codec::SnapIo<'_>, s: usize, v: usize) {
    use crate::devices::snap_codec::{snap_a, snap_f};
    {
        io.same(TPR_SHADOW_ON.at(s, v).load(Ordering::Acquire));
        io.same(APICV_ON.at(s, v).load(Ordering::Acquire));
        for i in 0..64u32 {
            let off = i * 0x10;
            let w = io.val(vapic_load(s, v, off));
            if io.loading() {
                vapic_store(s, v, off, w);
            }
        }
        snap_a!(
            io,
            APIC_LVT_TIMER.at(s, v),
            APIC_ESR.at(s, v),
            APIC_LVT_CMCI.at(s, v),
            APIC_LVT_THERMAL.at(s, v),
            APIC_LVT_PERF.at(s, v),
            APIC_LVT_LINT0.at(s, v),
            APIC_LVT_LINT1.at(s, v),
            APIC_LVT_ERROR.at(s, v),
            APIC_INIT_COUNT.at(s, v),
            APIC_IRR.at(s, v),
            TIMER_DEADLINE_TSC.at(s, v),
            TIMER_RUNNING.at(s, v),
            NMI_PENDING.at(s, v),
            AP_INIT.at(s, v),
            AP_SIPI.at(s, v),
        );
        // SAFETY: the slot is paused and GuestLock[slot] is held (host
        // tests are serialized). Each cell is this vCPU's own bank entry.
        // KANI-TARGET: LAPIC snapshot walk (outside Proven Core).
        unsafe {
            snap_f!(
                io,
                *APIC_ID.p(),
                *APIC_TPR.p(),
                *APIC_SVR.p(),
                *APIC_DIVIDE.p(),
                *APIC_ISR.p(),
                *HOST_TIMER_FOR_GUEST.p(),
                *TIMER_RELA_TSC.p(),
                *TIMER_START_TSC.p(),
                *TIMER_OWED.p(),
                *APIC_ICR_HIGH.p(),
                *APIC_LDR.p(),
                *APIC_DFR.p(),
                *SELF_IPI_MASK.p(),
            );
            io.opt(&mut *PENDING_VECTOR.p(), 0);
        }
        if io.loading() {
            APICV_EOI_GEN.at(s, v).store(u64::MAX, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod snap_test {
    use super::*;

    #[test]
    fn lapic_snapshot_round_trips() {
        slot::with_vcpu(2, 1, || {
            reset();
            latch_irr(0x41);
            set_tpr(0x20);
            TIMER_DEADLINE_TSC.store(123_456, Ordering::Release);
            // SAFETY: serialized host test.
            unsafe { *PENDING_VECTOR.p() = Some(0xEF) };
            crate::devices::snap_codec::testkit::round_trip(
                snapshot_save,
                snapshot_check,
                snapshot_restore,
                reset,
            );
            assert!(has_irr_vec(0x41));
            let mut rec = vec![0u8; 8192];
            let n = snapshot_save(&mut rec).unwrap();
            set_tpr_shadow(2, 1, true);
            assert!(!snapshot_restore(&rec[..n]), "controls must match");
            set_tpr_shadow(2, 1, false);
            reset();
        });
    }
}

#[cfg(test)]
#[path = "lapic_virt_test.rs"]
mod lapic_virt_test;
