//! Windows-only Hyper-V CPUID leaves and synthetic MSRs.
//!
//! Pillar: [Z]
//! Proven Core: **outside** (ADR-002 / ADR-026)
//! VERIFICATION: L1 (host tests)
//!
//! Linux guests keep `enabled() == false`. CPUID and MSR behavior then
//! matches the pre-B13-C1 path: leaf 1 ECX bit 31 stays clear on the Linux
//! filter, and `0x4000_0000..0x4000_FFFF` stay zero. Windows Setup opts in
//! per guest; `reset_runtime` keeps that opt-in across install reboots.
//!
//! ADR-028 P1-B: SynIC and Direct Synthetic Timers (`STIMER0`–`STIMER3`)
//! on the Windows guest only. `HV_X64_MSR_APIC_ASSIST_PAGE` (`0x4000_0073`)
//! stays unimplemented; CPUID `0x4000_0003.EAX` bit 4 stays clear.

use crate::guest::slot::{self, PerGuest, PerVcpu};
use crate::{per_guest, per_vcpu};
use crate::sched::msr_firewall::CpuidRegs;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static ENABLED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static GUEST_OS_ID: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static HYPERCALL_MSR: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static LAST_TIME_REF: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static REF_TSC_MSR: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));

/// TLFS reset: bit 16 `Masked = 1`.
pub const HV_SINT_MASKED: u64 = 0x0001_0000;
/// TLFS `HV_SINT_POLLING`: message is queued, no interrupt is requested.
pub const HV_SINT_POLLING: u64 = 1 << 18;
const STIMER_ENABLE: u64 = 1 << 0;
const STIMER_PERIODIC: u64 = 1 << 1;
const STIMER_AUTO_ENABLE: u64 = 1 << 3;
const STIMER_DIRECT: u64 = 1 << 12;
const TIME_REF_HZ: u128 = 10_000_000;
/// `HV_MESSAGE_TYPE` for a synthetic-timer expiry.
pub const HV_MESSAGE_TYPE_TIMER_EXPIRED: u32 = 0x8000_0010;
const SIMP_SLOT_BYTES: u64 = 256;

static SCONTROL: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(0));
static SIEFP: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(0));
static SIMP: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(0));
static SINT: PerVcpu<[AtomicU64; 16]> = per_vcpu!([
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
    const { AtomicU64::new(HV_SINT_MASKED) },
]);
static STIMER_CONFIG: PerVcpu<[AtomicU64; 4]> = per_vcpu!([
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
]);
static STIMER_COUNT: PerVcpu<[AtomicU64; 4]> = per_vcpu!([
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
]);
static STIMER_NEXT: PerVcpu<[AtomicU64; 4]> = per_vcpu!([
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
]);
static STIMER_PENDING_EXPIRE: PerVcpu<[AtomicU64; 4]> = per_vcpu!([
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
    const { AtomicU64::new(0) },
]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SimpWrite {
    Written,
    Occupied,
    Unmapped,
}

#[cfg(all(test, not(target_os = "uefi")))]
static FORCE_SIMP_OCCUPIED: AtomicBool = AtomicBool::new(false);

pub const HV_MSR_GUEST_OS_ID: u32 = 0x4000_0000;
pub const HV_MSR_HYPERCALL: u32 = 0x4000_0001;
pub const HV_MSR_VP_INDEX: u32 = 0x4000_0002;
pub const HV_MSR_TIME_REF_COUNT: u32 = 0x4000_0020;
pub const HV_MSR_REFERENCE_TSC: u32 = 0x4000_0021;
pub const HV_MSR_TSC_FREQUENCY: u32 = 0x4000_0022;
pub const HV_MSR_APIC_FREQUENCY: u32 = 0x4000_0023;
/// Intentionally unimplemented (ADR-028 P1-B). Conflicts with P1-C APICv VID.
pub const HV_MSR_APIC_ASSIST_PAGE: u32 = 0x4000_0073;
pub const HV_MSR_SCONTROL: u32 = 0x4000_0080;
pub const HV_MSR_SVERSION: u32 = 0x4000_0081;
pub const HV_MSR_SIEFP: u32 = 0x4000_0082;
pub const HV_MSR_SIMP: u32 = 0x4000_0083;
pub const HV_MSR_EOM: u32 = 0x4000_0084;
pub const HV_MSR_SINT0: u32 = 0x4000_0090;
pub const HV_MSR_SINT15: u32 = 0x4000_009F;
pub const HV_MSR_STIMER0_CONFIG: u32 = 0x4000_00B0;
pub const HV_MSR_STIMER0_COUNT: u32 = 0x4000_00B1;
pub const HV_MSR_STIMER3_COUNT: u32 = 0x4000_00B7;

/// `vmcall; ret`, padded to 16 B. The VM-exit handler returns the status.
pub const HYPERCALL_STUB: [u8; 16] = [
    0x0F, 0x01, 0xC1, 0xC3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

pub const HV_STATUS_SUCCESS: u64 = 0x0000;
pub const HV_STATUS_INVALID_HYPERCALL_CODE: u64 = 0x0002;
pub const HV_STATUS_INVALID_HYPERCALL_INPUT: u64 = 0x0003;
pub const HV_STATUS_INVALID_PARAMETER: u64 = 0x0005;
pub const HV_STATUS_INVALID_ALIGNMENT: u64 = 0x000B;

const HV_FLUSH_ALL_PROCESSORS: u64 = 1 << 0;
const HV_GENERIC_SET_ALL: u64 = 1;

/// Side effect the VM-exit path performs after a decoded hypercall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HypercallAction {
    Done(u64),
    SpinWaitYield,
    FlushTlb { target_mask: u64, status: u64 },
    ClusterIpi { vector: u8, target_mask: u64, status: u64 },
}

fn valid_vp_mask(vcpus: usize) -> u64 {
    if vcpus >= 64 {
        u64::MAX
    } else if vcpus == 0 {
        0
    } else {
        (1u64 << vcpus) - 1
    }
}

fn reps_completed(rep_count: u16) -> u64 {
    (u64::from(rep_count) << 32) | HV_STATUS_SUCCESS
}

fn read_input(rdx: u64, off: u64, read_u64: &impl Fn(u64) -> Option<u64>) -> Result<u64, u64> {
    let gpa = rdx.checked_add(off).ok_or(HV_STATUS_INVALID_PARAMETER)?;
    if (gpa & !0xFFF) != (rdx & !0xFFF) {
        return Err(HV_STATUS_INVALID_PARAMETER);
    }
    read_u64(gpa).ok_or(HV_STATUS_INVALID_PARAMETER)
}

/// Decode one Hyper-V hypercall. Pure: guest memory is read only through `read_u64`.
pub fn decode_hypercall(
    rcx: u64,
    rdx: u64,
    r8: u64,
    vcpus: usize,
    read_u64: impl Fn(u64) -> Option<u64>,
) -> (u16, HypercallAction) {
    let code = (rcx & 0xFFFF) as u16;
    let fast = (rcx & (1 << 16)) != 0;
    let var_head = ((rcx >> 17) & 0x3FF) as u16;
    let rep_count = ((rcx >> 32) & 0xFFF) as u16;
    let rep_start = ((rcx >> 48) & 0xFFF) as u16;
    let valid_mask = valid_vp_mask(vcpus);
    let action = match code {
        0x0008 => decode_spin_wait(fast, rdx, var_head, rep_count, rep_start, &read_u64),
        0x0002 | 0x0003 => decode_flush(
            code, fast, rdx, var_head, rep_count, rep_start, valid_mask, &read_u64,
        ),
        0x0013 | 0x0014 => decode_flush_ex(
            code, fast, rdx, var_head, rep_count, rep_start, valid_mask, &read_u64,
        ),
        0x000B => decode_cluster_ipi(
            fast, rdx, r8, var_head, rep_count, rep_start, valid_mask, &read_u64,
        ),
        0x0015 => decode_cluster_ipi_ex(
            fast, rdx, var_head, rep_count, rep_start, valid_mask, &read_u64,
        ),
        _ => HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_CODE),
    };
    (code, action)
}

fn decode_spin_wait(
    fast: bool,
    rdx: u64,
    var_head: u16,
    rep_count: u16,
    rep_start: u16,
    read_u64: &impl Fn(u64) -> Option<u64>,
) -> HypercallAction {
    if var_head != 0 || rep_count != 0 || rep_start != 0 {
        return HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT);
    }
    if !fast {
        if rdx & 7 != 0 {
            return HypercallAction::Done(HV_STATUS_INVALID_ALIGNMENT);
        }
        if read_u64(rdx).is_none() {
            return HypercallAction::Done(HV_STATUS_INVALID_PARAMETER);
        }
    }
    HypercallAction::SpinWaitYield
}

fn decode_flush(
    code: u16,
    fast: bool,
    rdx: u64,
    var_head: u16,
    rep_count: u16,
    rep_start: u16,
    valid_mask: u64,
    read_u64: &impl Fn(u64) -> Option<u64>,
) -> HypercallAction {
    if var_head != 0 {
        return HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT);
    }
    if code == 0x0002 {
        if rep_count != 0 || rep_start != 0 {
            return HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT);
        }
    } else if rep_count == 0 || rep_start >= rep_count {
        return HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT);
    }
    if fast {
        return HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT);
    }
    if rdx & 7 != 0 {
        return HypercallAction::Done(HV_STATUS_INVALID_ALIGNMENT);
    }
    let flags = match read_input(rdx, 0x08, read_u64) {
        Ok(v) => v,
        Err(s) => return HypercallAction::Done(s),
    };
    if read_input(rdx, 0x00, read_u64).is_err() {
        return HypercallAction::Done(HV_STATUS_INVALID_PARAMETER);
    }
    let proc_mask = match read_input(rdx, 0x10, read_u64) {
        Ok(v) => v,
        Err(s) => return HypercallAction::Done(s),
    };
    let target_mask = if flags & HV_FLUSH_ALL_PROCESSORS != 0 {
        valid_mask
    } else {
        proc_mask & valid_mask
    };
    let status = if code == 0x0003 {
        reps_completed(rep_count)
    } else {
        HV_STATUS_SUCCESS
    };
    HypercallAction::FlushTlb {
        target_mask,
        status,
    }
}

fn decode_flush_ex(
    code: u16,
    fast: bool,
    rdx: u64,
    var_head: u16,
    rep_count: u16,
    rep_start: u16,
    valid_mask: u64,
    read_u64: &impl Fn(u64) -> Option<u64>,
) -> HypercallAction {
    if code == 0x0013 {
        if rep_count != 0 || rep_start != 0 {
            return HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT);
        }
    } else if rep_count == 0 || rep_start >= rep_count {
        return HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT);
    }
    if fast {
        return HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT);
    }
    if rdx & 7 != 0 {
        return HypercallAction::Done(HV_STATUS_INVALID_ALIGNMENT);
    }
    if read_input(rdx, 0x00, read_u64).is_err() {
        return HypercallAction::Done(HV_STATUS_INVALID_PARAMETER);
    }
    let flags = match read_input(rdx, 0x08, read_u64) {
        Ok(v) => v,
        Err(s) => return HypercallAction::Done(s),
    };
    let status = if code == 0x0014 {
        reps_completed(rep_count)
    } else {
        HV_STATUS_SUCCESS
    };
    // HV_FLUSH_ALL_PROCESSORS ignores ProcessorSet, including format and banks.
    if flags & HV_FLUSH_ALL_PROCESSORS != 0 {
        return HypercallAction::FlushTlb {
            target_mask: valid_mask,
            status,
        };
    }
    let format = match read_input(rdx, 0x10, read_u64) {
        Ok(v) => v,
        Err(s) => return HypercallAction::Done(s),
    };
    let valid_bank_mask = match read_input(rdx, 0x18, read_u64) {
        Ok(v) => v,
        Err(s) => return HypercallAction::Done(s),
    };
    if format > HV_GENERIC_SET_ALL {
        return HypercallAction::Done(HV_STATUS_INVALID_PARAMETER);
    }
    if format == 0 && u32::from(var_head) < valid_bank_mask.count_ones() {
        return HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT);
    }
    let target_mask = if format == HV_GENERIC_SET_ALL {
        valid_mask
    } else if valid_bank_mask & 1 != 0 {
        match read_input(rdx, 0x20, read_u64) {
            Ok(v) => v & valid_mask,
            Err(s) => return HypercallAction::Done(s),
        }
    } else {
        0
    };
    HypercallAction::FlushTlb {
        target_mask,
        status,
    }
}

fn ipi_vector(w0: u64) -> Result<u8, u64> {
    let vector = (w0 & 0xFFFF_FFFF) as u32;
    let reserved = (w0 >> 32) as u32;
    if reserved != 0 || !(16..=255).contains(&vector) {
        Err(HV_STATUS_INVALID_PARAMETER)
    } else {
        Ok(vector as u8)
    }
}

fn decode_cluster_ipi(
    fast: bool,
    rdx: u64,
    r8: u64,
    var_head: u16,
    rep_count: u16,
    rep_start: u16,
    valid_mask: u64,
    read_u64: &impl Fn(u64) -> Option<u64>,
) -> HypercallAction {
    if var_head != 0 || rep_count != 0 || rep_start != 0 {
        return HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT);
    }
    let (w0, proc_mask) = if fast {
        (rdx, r8)
    } else {
        if rdx & 7 != 0 {
            return HypercallAction::Done(HV_STATUS_INVALID_ALIGNMENT);
        }
        let w0 = match read_input(rdx, 0, read_u64) {
            Ok(v) => v,
            Err(s) => return HypercallAction::Done(s),
        };
        let proc_mask = match read_input(rdx, 8, read_u64) {
            Ok(v) => v,
            Err(s) => return HypercallAction::Done(s),
        };
        (w0, proc_mask)
    };
    let vector = match ipi_vector(w0) {
        Ok(v) => v,
        Err(s) => return HypercallAction::Done(s),
    };
    HypercallAction::ClusterIpi {
        vector,
        target_mask: proc_mask & valid_mask,
        status: HV_STATUS_SUCCESS,
    }
}

fn decode_cluster_ipi_ex(
    fast: bool,
    rdx: u64,
    var_head: u16,
    rep_count: u16,
    rep_start: u16,
    valid_mask: u64,
    read_u64: &impl Fn(u64) -> Option<u64>,
) -> HypercallAction {
    if rep_count != 0 || rep_start != 0 {
        return HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT);
    }
    if fast {
        return HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT);
    }
    if rdx & 7 != 0 {
        return HypercallAction::Done(HV_STATUS_INVALID_ALIGNMENT);
    }
    let w0 = match read_input(rdx, 0, read_u64) {
        Ok(v) => v,
        Err(s) => return HypercallAction::Done(s),
    };
    let format = match read_input(rdx, 8, read_u64) {
        Ok(v) => v,
        Err(s) => return HypercallAction::Done(s),
    };
    let valid_bank_mask = match read_input(rdx, 16, read_u64) {
        Ok(v) => v,
        Err(s) => return HypercallAction::Done(s),
    };
    let vector = match ipi_vector(w0) {
        Ok(v) => v,
        Err(s) => return HypercallAction::Done(s),
    };
    if format > HV_GENERIC_SET_ALL {
        return HypercallAction::Done(HV_STATUS_INVALID_PARAMETER);
    }
    if format == 0 && u32::from(var_head) < valid_bank_mask.count_ones() {
        return HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT);
    }
    let target_mask = if format == HV_GENERIC_SET_ALL {
        valid_mask
    } else if valid_bank_mask & 1 != 0 {
        match read_input(rdx, 24, read_u64) {
            Ok(v) => v & valid_mask,
            Err(s) => return HypercallAction::Done(s),
        }
    } else {
        0
    };
    HypercallAction::ClusterIpi {
        vector,
        target_mask,
        status: HV_STATUS_SUCCESS,
    }
}

/// Compatibility wrapper for callers that only have `RCX`.
/// Memory forms fail closed because this wrapper cannot read guest RAM.
pub fn dispatch_hypercall(rcx: u64) -> (u16, u64) {
    let (code, action) = decode_hypercall(rcx, 0, 0, slot::MAX_VCPUS, |_| None);
    let status = match action {
        HypercallAction::Done(status) => status,
        HypercallAction::SpinWaitYield => HV_STATUS_SUCCESS,
        HypercallAction::FlushTlb { status, .. } | HypercallAction::ClusterIpi { status, .. } => {
            status
        }
    };
    (code, status)
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

pub fn enable() {
    ENABLED.store(true, Ordering::Release);
}

/// Windows kernel hand-off. Storage breadcrumbs stay quiet before this.
static POST_EBS: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));

pub fn note_post_ebs() {
    POST_EBS.store(true, Ordering::Release);
}

pub fn windows_post_ebs() -> bool {
    enabled() && POST_EBS.load(Ordering::Acquire)
}

fn reset_synic_stimer_slot(s: usize) {
    for v in 0..slot::MAX_VCPUS {
        SCONTROL.at(s, v).store(0, Ordering::Release);
        SIEFP.at(s, v).store(0, Ordering::Release);
        SIMP.at(s, v).store(0, Ordering::Release);
        for i in 0..16 {
            SINT.at(s, v)[i].store(HV_SINT_MASKED, Ordering::Release);
        }
        for i in 0..4 {
            STIMER_CONFIG.at(s, v)[i].store(0, Ordering::Release);
            STIMER_COUNT.at(s, v)[i].store(0, Ordering::Release);
            STIMER_NEXT.at(s, v)[i].store(0, Ordering::Release);
            STIMER_PENDING_EXPIRE.at(s, v)[i].store(0, Ordering::Release);
        }
    }
}

/// Clear runtime MSRs. Keep [`ENABLED`] so Windows Setup survives reboot.
pub fn reset_runtime() {
    GUEST_OS_ID.store(0, Ordering::Release);
    HYPERCALL_MSR.store(0, Ordering::Release);
    LAST_TIME_REF.store(0, Ordering::Release);
    REF_TSC_MSR.store(0, Ordering::Release);
    POST_EBS.store(false, Ordering::Release);
    reset_synic_stimer_slot(slot::current());
}

/// Stop / fresh slot: drop the opt-in and the runtime MSRs.
pub fn reset() {
    ENABLED.store(false, Ordering::Release);
    reset_runtime();
}

fn tsc_hz() -> u64 {
    let hz = crate::boot::raynu_f_flag::tsc_hz();
    if hz == 0 {
        crate::devices::lapic_virt::TSC_HZ_FALLBACK
    } else {
        hz
    }
}

/// Overlay Hyper-V leaves when this guest opted in. Identity when disabled.
pub fn apply_cpuid(leaf: u32, mut r: CpuidRegs) -> CpuidRegs {
    if !enabled() {
        return r;
    }
    match leaf {
        1 => {
            r.ecx |= 1 << 31;
        }
        0x4000_0000 => {
            r.eax = 0x4000_0005;
            r.ebx = 0x7263_694D;
            r.ecx = 0x666F_736F;
            r.edx = 0x7648_2074;
        }
        0x4000_0001 => {
            r.eax = 0x3123_7648;
            r.ebx = 0;
            r.ecx = 0;
            r.edx = 0;
        }
        0x4000_0002 => {
            r.eax = 0;
            r.ebx = 0;
            r.ecx = 0;
            r.edx = 0;
        }
        0x4000_0003 => {
            // Bits 1, 2, 3, 5, 6, 9, 11. Bit 4 AccessApicRegs stays 0.
            r.eax = (1 << 1) | (1 << 2) | (1 << 3) | (1 << 5) | (1 << 6) | (1 << 9) | (1 << 11);
            r.ebx = 0;
            r.ecx = 0;
            r.edx = (1 << 8) | (1 << 19);
        }
        0x4000_0004 => {
            // RecommendRemoteTlbFlush | RecommendRelaxedTiming | DeprecatingAutoEoi
            // | RecommendClusterIpi | RecommendExProcessorMasks.
            // Bits 0, 1, and 3 stay clear.
            r.eax = (1 << 2) | (1 << 5) | (1 << 9) | (1 << 10) | (1 << 11);
            r.ebx = 0x0000_0FFF;
            r.ecx = 0;
            r.edx = 0;
        }
        0x4000_0005 => {
            r.eax = slot::MAX_VCPUS as u32;
            r.ebx = slot::MAX_VCPUS as u32;
            r.ecx = 0;
            r.edx = 0;
        }
        _ => {}
    }
    r
}

pub fn time_ref_count_at(now: u64, base: u64, hz: u64) -> u64 {
    if hz == 0 {
        return LAST_TIME_REF.load(Ordering::Acquire);
    }
    let base = if base == 0 {
        crate::devices::guest_platform::arm_hpet_base(now);
        crate::devices::guest_platform::hpet_base_tsc()
    } else {
        base
    };
    // Signed distance: `base` may wrap below zero after a cross-reboot revert.
    if base == 0 || (now.wrapping_sub(base) as i64) < 0 {
        return LAST_TIME_REF.load(Ordering::Acquire);
    }
    let delta = now.wrapping_sub(base) as u128;
    let ticks = ((delta * TIME_REF_HZ) / u128::from(hz)) as u64;
    let prev = LAST_TIME_REF.load(Ordering::Acquire);
    let v = ticks.max(prev);
    LAST_TIME_REF.store(v, Ordering::Release);
    v
}

/// Read-only time-ref. Does not arm HPET and does not store `LAST_TIME_REF`.
/// Clamps to the last published count so a deadline never lags `time_ref_count_at`.
fn time_ref_count_ro(s: usize, now: u64, base: u64, hz: u64) -> u64 {
    let ticks = if hz == 0 || base == 0 || (now.wrapping_sub(base) as i64) < 0 {
        0
    } else {
        let delta = now.wrapping_sub(base) as u128;
        ((delta * TIME_REF_HZ) / u128::from(hz)) as u64
    };
    ticks.max(LAST_TIME_REF.of(s).load(Ordering::Acquire))
}

/// Format one SIMP slot as `HV_MESSAGE_HEADER` + `HV_TIMER_MESSAGE_PAYLOAD`.
/// Returns `false` when the slot was occupied (`MessagePending` is set).
pub fn format_stimer_expired_slot(
    slot: &mut [u8],
    timer_index: u32,
    expire: u64,
    now_ref: u64,
) -> bool {
    if slot.len() < 40 {
        return false;
    }
    let msg_type = u32::from_le_bytes(slot[0..4].try_into().unwrap_or([0; 4]));
    if msg_type != 0 {
        slot[5] |= 1;
        return false;
    }
    slot[0..4].copy_from_slice(&HV_MESSAGE_TYPE_TIMER_EXPIRED.to_le_bytes());
    slot[4] = 24;
    slot[5] = 0;
    slot[6..8].copy_from_slice(&0u16.to_le_bytes());
    slot[8..16].copy_from_slice(&0u64.to_le_bytes());
    slot[16..20].copy_from_slice(&timer_index.to_le_bytes());
    slot[20..24].copy_from_slice(&0u32.to_le_bytes());
    slot[24..32].copy_from_slice(&expire.to_le_bytes());
    slot[32..40].copy_from_slice(&now_ref.to_le_bytes());
    true
}

fn now_ref_mut() -> u64 {
    time_ref_count_at(
        crate::arch::cpu::rdtsc(),
        crate::devices::guest_platform::hpet_base_tsc(),
        tsc_hz(),
    )
}

pub fn guest_os_id() -> u64 {
    GUEST_OS_ID.load(Ordering::Acquire)
}

pub fn hypercall_msr() -> u64 {
    HYPERCALL_MSR.load(Ordering::Acquire)
}

pub fn ref_tsc_msr() -> u64 {
    REF_TSC_MSR.load(Ordering::Acquire)
}

/// Plan a Reference TSC page write. `Ok(None)` disables the page.
/// `Ok(Some((gpa, hdr)))` means zero the 4 KiB page at `gpa` and write `hdr`.
pub fn ref_tsc_write_plan(
    val: u64,
    host_now: u64,
    guest_now: u64,
    base: u64,
    hz: u64,
) -> Result<Option<(u64, [u8; 24])>, ()> {
    if val & 1 == 0 {
        REF_TSC_MSR.store(val, Ordering::Release);
        return Ok(None);
    }
    let mut hdr = [0u8; 24];
    if hz < 1_000_000 {
        return Ok(Some((val & !0xFFF, hdr)));
    }
    let scale = (((10_000_000u128) << 64) / u128::from(hz)) as u64;
    let scaled_now = ((u128::from(guest_now) * u128::from(scale)) >> 64) as u64;
    let ref_now = time_ref_count_at(host_now, base, hz);
    let offset = (ref_now as i64).wrapping_sub(scaled_now as i64);
    hdr[0..4].copy_from_slice(&1u32.to_le_bytes());
    hdr[8..16].copy_from_slice(&scale.to_le_bytes());
    hdr[16..24].copy_from_slice(&offset.to_le_bytes());
    Ok(Some((val & !0xFFF, hdr)))
}

pub fn commit_ref_tsc_msr(val: u64) {
    REF_TSC_MSR.store(val, Ordering::Release);
}

/// Decide the hypercall MSR write. `Ok(gpa)` means write [`HYPERCALL_STUB`]
/// at that page-aligned GPA, then store `val`. `Ok` is never used for a
/// rejected enable: those return `Err(())` after clearing bit 0.
pub fn hypercall_write_plan(val: u64) -> Result<Option<u64>, ()> {
    if guest_os_id() == 0 {
        HYPERCALL_MSR.store(val & !1, Ordering::Release);
        return Ok(None);
    }
    if val & 1 == 0 {
        HYPERCALL_MSR.store(val, Ordering::Release);
        return Ok(None);
    }
    Ok(Some(val & !0xFFF))
}

pub fn hypercall_commit(val: u64, wrote: bool) {
    if wrote {
        HYPERCALL_MSR.store(val, Ordering::Release);
    } else {
        HYPERCALL_MSR.store(val & !1, Ordering::Release);
    }
}

pub fn is_synic_page_msr(msr: u32) -> bool {
    msr == HV_MSR_SIEFP || msr == HV_MSR_SIMP
}

fn synic_page_cell(msr: u32) -> Option<&'static AtomicU64> {
    match msr {
        HV_MSR_SIEFP => Some(&SIEFP),
        HV_MSR_SIMP => Some(&SIMP),
        _ => None,
    }
}

/// Plan a SIEFP/SIMP page write. `Ok(None)` disables the page.
/// `Ok(Some(gpa))` means zero the 4 KiB writable guest RAM page, then commit.
pub fn synic_page_write_plan(msr: u32, val: u64) -> Result<Option<u64>, ()> {
    if !enabled() {
        return Err(());
    }
    let Some(cell) = synic_page_cell(msr) else {
        return Err(());
    };
    if val & 1 == 0 {
        cell.store(val, Ordering::Release);
        if msr == HV_MSR_SIMP {
            clear_stimer_pending_vcpu(slot::current(), slot::current_vcpu());
        }
        return Ok(None);
    }
    Ok(Some(val & !0xFFF))
}

pub fn synic_page_commit(msr: u32, val: u64, wrote: bool) {
    let Some(cell) = synic_page_cell(msr) else {
        return;
    };
    if wrote {
        cell.store(val, Ordering::Release);
    } else {
        cell.store(val & !1, Ordering::Release);
        if msr == HV_MSR_SIMP {
            clear_stimer_pending_vcpu(slot::current(), slot::current_vcpu());
        }
    }
}

fn clear_stimer_pending_vcpu(s: usize, v: usize) {
    for i in 0..4 {
        STIMER_PENDING_EXPIRE.at(s, v)[i].store(0, Ordering::Release);
    }
}

fn clear_stimer_pending(s: usize, v: usize, i: usize) {
    STIMER_PENDING_EXPIRE.at(s, v)[i].store(0, Ordering::Release);
}

fn sint_index(msr: u32) -> Option<usize> {
    if (HV_MSR_SINT0..=HV_MSR_SINT15).contains(&msr) {
        Some((msr - HV_MSR_SINT0) as usize)
    } else {
        None
    }
}

fn stimer_index(msr: u32) -> Option<(usize, bool)> {
    if (HV_MSR_STIMER0_CONFIG..=HV_MSR_STIMER3_COUNT).contains(&msr) {
        let off = msr - HV_MSR_STIMER0_CONFIG;
        Some(((off / 2) as usize, off % 2 == 1))
    } else {
        None
    }
}

fn apply_stimer_config_rules(mut cfg: u64) -> u64 {
    let direct = cfg & STIMER_DIRECT != 0;
    if !direct {
        let sint = ((cfg >> 16) & 0xF) as usize;
        if sint == 0 {
            cfg &= !STIMER_ENABLE;
        }
    } else if ((cfg >> 4) & 0xFF) < 16 {
        cfg &= !STIMER_ENABLE;
    }
    cfg
}

fn arm_stimer(s: usize, v: usize, i: usize, cfg: u64, count: u64, now_ref: u64) {
    if cfg & STIMER_ENABLE == 0 || count == 0 {
        STIMER_NEXT.at(s, v)[i].store(0, Ordering::Release);
        return;
    }
    let expire = if cfg & STIMER_PERIODIC != 0 {
        now_ref.saturating_add(count)
    } else {
        count
    };
    STIMER_NEXT.at(s, v)[i].store(expire, Ordering::Release);
}

fn write_stimer_config(i: usize, val: u64) {
    let s = slot::current();
    let v = slot::current_vcpu();
    let cfg = apply_stimer_config_rules(val);
    STIMER_CONFIG.at(s, v)[i].store(cfg, Ordering::Release);
    if cfg & STIMER_ENABLE == 0 || cfg & STIMER_DIRECT != 0 {
        clear_stimer_pending(s, v, i);
    }
    let count = STIMER_COUNT.at(s, v)[i].load(Ordering::Acquire);
    arm_stimer(s, v, i, cfg, count, now_ref_mut());
}

fn write_stimer_count(i: usize, val: u64) {
    let s = slot::current();
    let v = slot::current_vcpu();
    STIMER_COUNT.at(s, v)[i].store(val, Ordering::Release);
    if val == 0 {
        let cfg = STIMER_CONFIG.at(s, v)[i].load(Ordering::Acquire) & !STIMER_ENABLE;
        STIMER_CONFIG.at(s, v)[i].store(cfg, Ordering::Release);
        STIMER_NEXT.at(s, v)[i].store(0, Ordering::Release);
        clear_stimer_pending(s, v, i);
        return;
    }
    let mut cfg = STIMER_CONFIG.at(s, v)[i].load(Ordering::Acquire);
    if cfg & STIMER_AUTO_ENABLE != 0 {
        cfg |= STIMER_ENABLE;
        cfg = apply_stimer_config_rules(cfg);
        STIMER_CONFIG.at(s, v)[i].store(cfg, Ordering::Release);
    }
    arm_stimer(s, v, i, cfg, val, now_ref_mut());
}

/// `Some` when this guest opted in and `msr` is a Hyper-V synthetic MSR.
pub fn rdmsr(msr: u32) -> Option<u64> {
    if !enabled() {
        return None;
    }
    match msr {
        HV_MSR_GUEST_OS_ID => Some(GUEST_OS_ID.load(Ordering::Acquire)),
        HV_MSR_HYPERCALL => Some(HYPERCALL_MSR.load(Ordering::Acquire)),
        HV_MSR_VP_INDEX => Some(slot::current_vcpu() as u64),
        HV_MSR_TIME_REF_COUNT => Some(time_ref_count_at(
            crate::arch::cpu::rdtsc(),
            crate::devices::guest_platform::hpet_base_tsc(),
            tsc_hz(),
        )),
        HV_MSR_REFERENCE_TSC => Some(ref_tsc_msr()),
        HV_MSR_TSC_FREQUENCY => Some(tsc_hz()),
        HV_MSR_APIC_FREQUENCY => Some(crate::devices::lapic_virt::APIC_BUS_HZ),
        HV_MSR_SCONTROL => Some(SCONTROL.load(Ordering::Acquire)),
        HV_MSR_SVERSION => Some(1),
        HV_MSR_SIEFP => Some(SIEFP.load(Ordering::Acquire)),
        HV_MSR_SIMP => Some(SIMP.load(Ordering::Acquire)),
        HV_MSR_EOM => Some(0),
        _ => {
            if let Some(i) = sint_index(msr) {
                return Some(SINT[i].load(Ordering::Acquire));
            }
            if let Some((i, count)) = stimer_index(msr) {
                if count {
                    return Some(STIMER_COUNT[i].load(Ordering::Acquire));
                }
                return Some(STIMER_CONFIG[i].load(Ordering::Acquire));
            }
            None
        }
    }
}

/// Handle a Hyper-V MSR write that does not need a guest-RAM stub.
/// Hypercall enable is planned separately so the VMX path can `guest_copy`.
pub fn wrmsr_simple(msr: u32, val: u64) -> Option<bool> {
    if !enabled() {
        return None;
    }
    match msr {
        HV_MSR_GUEST_OS_ID => {
            GUEST_OS_ID.store(val, Ordering::Release);
            if val == 0 {
                HYPERCALL_MSR.fetch_and(!1, Ordering::AcqRel);
            }
            Some(true)
        }
        HV_MSR_VP_INDEX | HV_MSR_TIME_REF_COUNT | HV_MSR_TSC_FREQUENCY | HV_MSR_APIC_FREQUENCY => {
            Some(true)
        }
        HV_MSR_HYPERCALL | HV_MSR_REFERENCE_TSC => None,
        HV_MSR_SCONTROL => {
            SCONTROL.store(val, Ordering::Release);
            Some(true)
        }
        HV_MSR_SVERSION => Some(true),
        HV_MSR_EOM => {
            redeliver_pending_stimers();
            Some(true)
        }
        HV_MSR_SIEFP | HV_MSR_SIMP => {
            if val & 1 == 0 {
                synic_page_cell(msr)?.store(val, Ordering::Release);
                if msr == HV_MSR_SIMP {
                    clear_stimer_pending_vcpu(slot::current(), slot::current_vcpu());
                }
                Some(true)
            } else {
                #[cfg(not(target_os = "uefi"))]
                {
                    synic_page_cell(msr)?.store(val, Ordering::Release);
                    return Some(true);
                }
                #[cfg(target_os = "uefi")]
                {
                    None
                }
            }
        }
        _ => {
            if let Some(i) = sint_index(msr) {
                SINT[i].store(val, Ordering::Release);
                return Some(true);
            }
            if let Some((i, count)) = stimer_index(msr) {
                if count {
                    write_stimer_count(i, val);
                } else {
                    write_stimer_config(i, val);
                }
                return Some(true);
            }
            None
        }
    }
}

fn deadline_from_expire(now: u64, now_ref: u64, expire: u64, hz: u64) -> u64 {
    if expire <= now_ref {
        return now;
    }
    if hz == 0 {
        return now;
    }
    let rem = u128::from(expire - now_ref);
    let rem_tsc = rem
        .saturating_mul(u128::from(hz))
        .div_ceil(TIME_REF_HZ)
        .min(u128::from(u64::MAX)) as u64;
    now.saturating_add(rem_tsc)
}

/// Earliest armed STIMER deadline for `(s, v)` as a host TSC stamp.
///
/// Read-only and independent of `slot::current()`. Safe from
/// `core0_halt_pause` with `GuestLock[s]` dropped and from
/// `guest_irq_waiting_ro`.
pub fn next_stimer_deadline_tsc_for(s: usize, v: usize, now: u64) -> Option<u64> {
    if s >= slot::MAX_GUESTS || v >= slot::MAX_VCPUS {
        return None;
    }
    if !ENABLED.of(s).load(Ordering::Acquire) {
        return None;
    }
    let hz = tsc_hz();
    let base = crate::devices::guest_platform::hpet_base_tsc_of(s);
    let now_ref = time_ref_count_ro(s, now, base, hz);
    let mut best: Option<u64> = None;
    for i in 0..4 {
        let cfg = STIMER_CONFIG.at(s, v)[i].load(Ordering::Acquire);
        if cfg & STIMER_ENABLE == 0 {
            continue;
        }
        let expire = STIMER_NEXT.at(s, v)[i].load(Ordering::Acquire);
        if expire == 0 {
            continue;
        }
        let cand = deadline_from_expire(now, now_ref, expire, hz);
        best = Some(match best {
            Some(prev) => prev.min(cand),
            None => cand,
        });
    }
    best
}

fn try_write_simp_timer_expired(
    s: usize,
    v: usize,
    i: usize,
    sint: usize,
    expire: u64,
    now_ref: u64,
) -> SimpWrite {
    let simp = SIMP.at(s, v).load(Ordering::Acquire);
    if simp & 1 == 0 {
        return SimpWrite::Unmapped;
    }
    let gpa = (simp & !0xFFF).wrapping_add((sint as u64).saturating_mul(SIMP_SLOT_BYTES));
    #[cfg(target_os = "uefi")]
    {
        let Some(hpa) = crate::vmx::guest_uefi::guest_uefi_gpa_to_hpa(gpa) else {
            return SimpWrite::Unmapped;
        };
        // SAFETY: SIMP enable already required a writable 4 KiB guest RAM page.
        // Each SINT slot is 256 B inside that page. Outside Proven Core.
        unsafe {
            let mut slot = [0u8; 40];
            core::ptr::copy_nonoverlapping(hpa as *const u8, slot.as_mut_ptr(), 40);
            if format_stimer_expired_slot(&mut slot, i as u32, expire, now_ref) {
                // Payload and header tail first. MessageType last so a guest
                // poll never observes a half-written message.
                core::ptr::copy_nonoverlapping(slot.as_ptr().add(4), (hpa as *mut u8).add(4), 36);
                core::sync::atomic::fence(Ordering::Release);
                core::ptr::write_unaligned(hpa as *mut u32, HV_MESSAGE_TYPE_TIMER_EXPIRED);
                SimpWrite::Written
            } else {
                core::ptr::write_unaligned((hpa as *mut u8).add(5), slot[5]);
                SimpWrite::Occupied
            }
        }
    }
    #[cfg(not(target_os = "uefi"))]
    {
        let _ = (gpa, i, expire, now_ref);
        #[cfg(test)]
        {
            if FORCE_SIMP_OCCUPIED.load(Ordering::Acquire) {
                SimpWrite::Occupied
            } else {
                SimpWrite::Written
            }
        }
        #[cfg(not(test))]
        {
            SimpWrite::Written
        }
    }
}

fn latch_sint_irq(s: usize, v: usize, sint_msr: u64) {
    if sint_msr & HV_SINT_POLLING != 0 {
        return;
    }
    let vec = (sint_msr & 0xFF) as u8;
    if vec >= 16 {
        crate::devices::lapic_virt::latch_irr(vec);
        slot::wake_vcpu(s, v);
    }
}

fn deliver_message_stimer(s: usize, v: usize, i: usize, cfg: u64, expire: u64, now_ref: u64) -> bool {
    if SIMP.at(s, v).load(Ordering::Acquire) & 1 == 0 {
        return false;
    }
    let sint = ((cfg >> 16) & 0xF) as usize;
    if sint == 0 {
        return false;
    }
    let sint_msr = SINT.at(s, v)[sint].load(Ordering::Acquire);
    if sint_msr & HV_SINT_MASKED != 0 {
        return false;
    }
    let polling = sint_msr & HV_SINT_POLLING != 0;
    let vec = (sint_msr & 0xFF) as u8;
    if !polling && vec < 16 {
        return false;
    }
    match try_write_simp_timer_expired(s, v, i, sint, expire, now_ref) {
        SimpWrite::Written => {
            STIMER_PENDING_EXPIRE.at(s, v)[i].store(0, Ordering::Release);
            latch_sint_irq(s, v, sint_msr);
            true
        }
        SimpWrite::Occupied => {
            STIMER_PENDING_EXPIRE.at(s, v)[i].store(expire.max(1), Ordering::Release);
            false
        }
        SimpWrite::Unmapped => false,
    }
}

fn deliver_stimer(s: usize, v: usize, i: usize, cfg: u64, expire: u64, now_ref: u64) {
    if cfg & STIMER_DIRECT != 0 {
        let vec = ((cfg >> 4) & 0xFF) as u8;
        if vec >= 16 {
            crate::devices::lapic_virt::latch_irr(vec);
            slot::wake_vcpu(s, v);
        }
        return;
    }
    // Early Windows HAL arms SIMP + SINTx + STIMER before SCONTROL.Enable.
    let _ = deliver_message_stimer(s, v, i, cfg, expire, now_ref);
}

fn redeliver_pending_stimers() {
    let s = slot::current();
    let v = slot::current_vcpu();
    let now_ref = now_ref_mut();
    for i in 0..4 {
        let expire = STIMER_PENDING_EXPIRE.at(s, v)[i].load(Ordering::Acquire);
        if expire == 0 {
            continue;
        }
        let cfg = STIMER_CONFIG.at(s, v)[i].load(Ordering::Acquire);
        if cfg & STIMER_DIRECT != 0 {
            continue;
        }
        if deliver_message_stimer(s, v, i, cfg, expire, now_ref) {
            STIMER_PENDING_EXPIRE.at(s, v)[i].store(0, Ordering::Release);
        }
    }
}

/// Fire due synthetic timers on the current vCPU. `false` when Hyper-V is off.
pub fn poll_stimer_expiry() -> bool {
    if !enabled() {
        return false;
    }
    let s = slot::current();
    let v = slot::current_vcpu();
    let now_ref = now_ref_mut();
    let mut fired = false;
    for i in 0..4 {
        let mut cfg = STIMER_CONFIG.at(s, v)[i].load(Ordering::Acquire);
        if cfg & STIMER_ENABLE == 0 {
            continue;
        }
        let expire = STIMER_NEXT.at(s, v)[i].load(Ordering::Acquire);
        if expire == 0 || now_ref < expire {
            continue;
        }
        let count = STIMER_COUNT.at(s, v)[i].load(Ordering::Acquire);
        if cfg & STIMER_PERIODIC == 0 {
            cfg &= !STIMER_ENABLE;
            STIMER_CONFIG.at(s, v)[i].store(cfg, Ordering::Release);
            STIMER_COUNT.at(s, v)[i].store(0, Ordering::Release);
            STIMER_NEXT.at(s, v)[i].store(0, Ordering::Release);
        } else if count == 0 {
            cfg &= !STIMER_ENABLE;
            STIMER_CONFIG.at(s, v)[i].store(cfg, Ordering::Release);
            STIMER_NEXT.at(s, v)[i].store(0, Ordering::Release);
        } else {
            let missed = (now_ref - expire) / count + 1;
            let next = expire.saturating_add(missed.saturating_mul(count));
            STIMER_NEXT.at(s, v)[i].store(next, Ordering::Release);
        }
        deliver_stimer(s, v, i, cfg | STIMER_ENABLE, expire, now_ref);
        fired = true;
    }
    fired
}

/// Test helper: programmed `STIMERn_NEXT_EXPIRE` on the current vCPU.
#[cfg(test)]
pub fn stimer_next_expire(i: usize) -> u64 {
    STIMER_NEXT[i].load(Ordering::Acquire)
}

/// Test helper: rewind a periodic expiry so catch-up can be asserted.
#[cfg(test)]
pub fn stimer_force_next_for_test(i: usize, expire: u64) {
    STIMER_NEXT[i].store(expire, Ordering::Release);
}

/// Test helper: drop the published time-ref so a synthetic `now` can be used.
#[cfg(test)]
pub fn clear_last_time_ref_for_test() {
    LAST_TIME_REF.store(0, Ordering::Release);
}

/// Test helper: pending Message Mode expiry waiting for EOM.
#[cfg(test)]
pub fn stimer_pending_expire(i: usize) -> u64 {
    STIMER_PENDING_EXPIRE[i].load(Ordering::Acquire)
}

/// Test helper: force the next host SIMP write to report an occupied slot.
#[cfg(all(test, not(target_os = "uefi")))]
pub fn force_simp_occupied_for_test(on: bool) {
    FORCE_SIMP_OCCUPIED.store(on, Ordering::Release);
}

crate::devices::snap_codec::snap_hooks!(b"HYPV");

/// B16: partition MSRs and every vCPU's SynIC and synthetic timers. The
/// pages these MSRs name live in guest RAM and travel with it.
fn snap_walk(io: &mut crate::devices::snap_codec::SnapIo<'_>) {
    use crate::devices::snap_codec::snap_a;
    io.same(enabled());
    snap_a!(io, GUEST_OS_ID, HYPERCALL_MSR, LAST_TIME_REF, REF_TSC_MSR, POST_EBS);
    let s = slot::current();
    for v in 0..slot::MAX_VCPUS {
        snap_a!(
            io,
            SCONTROL.at(s, v),
            SIEFP.at(s, v),
            SIMP.at(s, v),
            SINT.at(s, v),
            STIMER_CONFIG.at(s, v),
            STIMER_COUNT.at(s, v),
            STIMER_NEXT.at(s, v),
            STIMER_PENDING_EXPIRE.at(s, v),
        );
    }
}

#[cfg(test)]
mod snap_test {
    use super::*;

    #[test]
    fn hyperv_snapshot_round_trips() {
        slot::with_vcpu(2, 1, || {
            reset();
            enable();
            note_post_ebs();
            GUEST_OS_ID.store(0x8100, Ordering::Release);
            HYPERCALL_MSR.store(0x7001, Ordering::Release);
            STIMER_NEXT[2].store(99, Ordering::Release);
            SINT[3].store(0x40, Ordering::Release);
            crate::devices::snap_codec::testkit::round_trip(
                snapshot_save,
                snapshot_check,
                snapshot_restore,
                reset_runtime,
            );
            assert_eq!(stimer_next_expire(2), 99);
            reset();
        });
    }
}

#[cfg(test)]
#[path = "guest_hyperv_test.rs"]
mod guest_hyperv_test;
