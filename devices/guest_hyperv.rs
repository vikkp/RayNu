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

use crate::guest::slot::{self, PerGuest};
use crate::per_guest;
use crate::sched::msr_firewall::CpuidRegs;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static ENABLED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static GUEST_OS_ID: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static HYPERCALL_MSR: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static LAST_TIME_REF: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static REF_TSC_MSR: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));

pub const HV_MSR_GUEST_OS_ID: u32 = 0x4000_0000;
pub const HV_MSR_HYPERCALL: u32 = 0x4000_0001;
pub const HV_MSR_VP_INDEX: u32 = 0x4000_0002;
pub const HV_MSR_TIME_REF_COUNT: u32 = 0x4000_0020;
pub const HV_MSR_REFERENCE_TSC: u32 = 0x4000_0021;
pub const HV_MSR_TSC_FREQUENCY: u32 = 0x4000_0022;
pub const HV_MSR_APIC_FREQUENCY: u32 = 0x4000_0023;

/// `vmcall; ret`, padded to 16 B. The VM-exit handler returns the status.
pub const HYPERCALL_STUB: [u8; 16] = [
    0x0F, 0x01, 0xC1, 0xC3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

/// Hyper-V hypercall. `HvCallNotifyLongSpinWait` succeeds; every other code
/// is `HV_STATUS_INVALID_HYPERCALL_CODE`.
pub fn dispatch_hypercall(rcx: u64) -> (u16, u64) {
    let code = (rcx & 0xFFFF) as u16;
    if code == 0x0008 {
        (code, 0)
    } else {
        (code, 2)
    }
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

/// Clear runtime MSRs. Keep [`ENABLED`] so Windows Setup survives reboot.
pub fn reset_runtime() {
    GUEST_OS_ID.store(0, Ordering::Release);
    HYPERCALL_MSR.store(0, Ordering::Release);
    LAST_TIME_REF.store(0, Ordering::Release);
    REF_TSC_MSR.store(0, Ordering::Release);
    POST_EBS.store(false, Ordering::Release);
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
            r.eax = (1 << 1) | (1 << 5) | (1 << 6) | (1 << 9) | (1 << 11);
            r.ebx = 0;
            r.ecx = 0;
            r.edx = 1 << 8;
        }
        0x4000_0004 => {
            r.eax = 1 << 5;
            r.ebx = 0xFFFF_FFFF;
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
    if base == 0 || now < base {
        return LAST_TIME_REF.load(Ordering::Acquire);
    }
    let delta = now.wrapping_sub(base) as u128;
    let ticks = ((delta * 10_000_000u128) / u128::from(hz)) as u64;
    let prev = LAST_TIME_REF.load(Ordering::Acquire);
    let v = ticks.max(prev);
    LAST_TIME_REF.store(v, Ordering::Release);
    v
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
        _ => None,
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
        _ => None,
    }
}

#[cfg(test)]
#[path = "guest_hyperv_test.rs"]
mod guest_hyperv_test;
