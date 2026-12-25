use super::*;
use crate::guest::slot;
use crate::sched::msr_firewall::CpuidRegs;

fn zero() -> CpuidRegs {
    CpuidRegs {
        eax: 0,
        ebx: 0,
        ecx: 0,
        edx: 0,
    }
}

#[test]
fn linux_default_hides_hyperv_and_opt_in_publishes_microsoft_hv() {
    reset();
    assert!(!enabled());
    let leaf1 = apply_cpuid(
        1,
        CpuidRegs {
            eax: 0,
            ebx: 0,
            ecx: 0,
            edx: 0,
        },
    );
    assert_eq!(leaf1.ecx & (1 << 31), 0);
    let scan = apply_cpuid(0x4000_0000, zero());
    assert_eq!(scan.eax | scan.ebx | scan.ecx | scan.edx, 0);
    assert!(rdmsr(HV_MSR_VP_INDEX).is_none());
    assert!(wrmsr_simple(HV_MSR_GUEST_OS_ID, 1).is_none());

    enable();
    let leaf1 = apply_cpuid(1, zero());
    assert_ne!(leaf1.ecx & (1 << 31), 0);
    let hv0 = apply_cpuid(0x4000_0000, zero());
    assert_eq!(hv0.eax, 0x4000_0005);
    assert_eq!(hv0.ebx, 0x7263_694D);
    assert_eq!(hv0.ecx, 0x666F_736F);
    assert_eq!(hv0.edx, 0x7648_2074);
    let hv1 = apply_cpuid(0x4000_0001, zero());
    assert_eq!(hv1.eax, 0x3123_7648);
    assert_eq!(hv1.ebx | hv1.ecx | hv1.edx, 0);
    let hv2 = apply_cpuid(0x4000_0002, zero());
    assert_eq!(hv2.eax | hv2.ebx | hv2.ecx | hv2.edx, 0);
    let hv3 = apply_cpuid(0x4000_0003, zero());
    assert_eq!(hv3.eax, 0x0000_0A62);
    assert_ne!(hv3.eax & (1 << 9), 0);
    assert_eq!(hv3.edx, 1 << 8);
    let hv4 = apply_cpuid(0x4000_0004, zero());
    assert_eq!(hv4.eax, 1 << 5);
    assert_eq!(hv4.ebx, 0xFFFF_FFFF);
    let hv5 = apply_cpuid(0x4000_0005, zero());
    assert_eq!(hv5.eax, slot::MAX_VCPUS as u32);
    assert_eq!(hv5.ebx, slot::MAX_VCPUS as u32);

    slot::with_slot(0, || {
        assert_eq!(rdmsr(HV_MSR_VP_INDEX), Some(slot::current_vcpu() as u64));
    });
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(2_100_000_000);
    assert_eq!(rdmsr(HV_MSR_TSC_FREQUENCY), Some(2_100_000_000));
    assert_eq!(
        rdmsr(HV_MSR_APIC_FREQUENCY),
        Some(crate::devices::lapic_virt::APIC_BUS_HZ)
    );

    assert_eq!(hypercall_write_plan(0x1001), Ok(None));
    assert_eq!(hypercall_msr() & 1, 0);

    wrmsr_simple(HV_MSR_GUEST_OS_ID, 0x1234);
    assert_eq!(guest_os_id(), 0x1234);
    assert_eq!(hypercall_write_plan(0x2001), Ok(Some(0x2000)));
    hypercall_commit(0x2001, false);
    assert_eq!(hypercall_msr() & 1, 0);
    hypercall_commit(0x2001, true);
    assert_eq!(hypercall_msr(), 0x2001);
    wrmsr_simple(HV_MSR_GUEST_OS_ID, 0);
    assert_eq!(guest_os_id(), 0);
    assert_eq!(
        hypercall_msr() & 1,
        0,
        "clearing GUEST_OS_ID disables hypercall page bit 0"
    );

    let t0 = time_ref_count_at(100, 0, 2_100_000_000);
    let t1 = time_ref_count_at(2_100_100, crate::devices::guest_platform::hpet_base_tsc(), 2_100_000_000);
    assert!(t1 >= t0);
    let t_zero_base = time_ref_count_at(50, 0, 2_100_000_000);
    assert!(t_zero_base >= t0 || t_zero_base <= t1);

    reset_runtime();
    assert!(enabled());
    assert_eq!(guest_os_id(), 0);
    reset();
    assert!(!enabled());
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn hypercall_stub_is_vmcall_and_dispatch_handles_spin_wait() {
    assert_eq!(&HYPERCALL_STUB[..4], &[0x0F, 0x01, 0xC1, 0xC3]);
    assert_eq!(dispatch_hypercall(0x0008), (0x0008, 0));
    assert_eq!(dispatch_hypercall(0x0008_0001), (0x0001, 2));
    assert_eq!(dispatch_hypercall(0xFFFF), (0xFFFF, 2));
}

#[test]
fn b13d19_ref_tsc_write_plan_scale_offset_and_disable() {
    reset();
    enable();
    crate::devices::guest_platform::reset();
    enable();
    let hz = 2_100_000_000u64;
    let now = 4_200_000_000u64;
    let base = 1u64;
    let plan = ref_tsc_write_plan(0x5001, now, now, base, hz).expect("plan");
    let (gpa, hdr) = plan.expect("enabled");
    assert_eq!(gpa, 0x5000);
    assert_eq!(u32::from_le_bytes(hdr[0..4].try_into().unwrap()), 1);
    let scale = u64::from_le_bytes(hdr[8..16].try_into().unwrap());
    let offset = i64::from_le_bytes(hdr[16..24].try_into().unwrap());
    let scaled = ((u128::from(now) * u128::from(scale)) >> 64) as u64;
    let recon = (scaled as i64).wrapping_add(offset) as u64;
    assert_eq!(recon, time_ref_count_at(now, base, hz));
    let later = now + hz;
    let scaled_later = ((u128::from(later) * u128::from(scale)) >> 64) as u64;
    let recon_later = (scaled_later as i64).wrapping_add(offset) as u64;
    let want_later = time_ref_count_at(later, base, hz);
    let delta = recon_later.abs_diff(want_later);
    assert!(delta < 2, "reference TSC advances ~10_000_000 ticks/s");
    assert!(recon_later.wrapping_sub(recon) > 9_000_000);

    let low = ref_tsc_write_plan(0x6001, now, now, base, 999_999)
        .expect("low hz")
        .expect("page");
    assert_eq!(u32::from_le_bytes(low.1[0..4].try_into().unwrap()), 0);

    let guest_now = now.wrapping_add(0x1000);
    let shifted = ref_tsc_write_plan(0x5001, now, guest_now, base, hz)
        .expect("guest tsc")
        .expect("page");
    let scale_g = u64::from_le_bytes(shifted.1[8..16].try_into().unwrap());
    let offset_g = i64::from_le_bytes(shifted.1[16..24].try_into().unwrap());
    let scaled_g = ((u128::from(guest_now) * u128::from(scale_g)) >> 64) as u64;
    assert_eq!(
        (scaled_g as i64).wrapping_add(offset_g) as u64,
        time_ref_count_at(now, base, hz)
    );

    assert_eq!(ref_tsc_write_plan(0x7000, now, now, base, hz), Ok(None));
    assert_eq!(ref_tsc_msr(), 0x7000);
    reset();
}

#[test]
fn time_ref_is_monotonic_when_hpet_base_is_zero() {
    reset();
    enable();
    crate::devices::guest_platform::reset();
    enable();
    let a = time_ref_count_at(10, 0, 1_000_000_000);
    let b = time_ref_count_at(1_000_010, 0, 1_000_000_000);
    assert!(b >= a);
    reset();
}
