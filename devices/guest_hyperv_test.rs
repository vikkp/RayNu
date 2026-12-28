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
    assert_eq!(hv3.eax, 0x0000_0A6E);
    assert_ne!(hv3.eax & (1 << 2), 0, "AccessSynicRegs");
    assert_ne!(hv3.eax & (1 << 3), 0, "AccessSyntheticTimerRegs");
    assert_eq!(hv3.eax & (1 << 4), 0, "AccessApicRegs stays clear");
    assert_ne!(hv3.eax & (1 << 9), 0);
    assert_eq!(hv3.edx, 0x0008_0100);
    assert_ne!(hv3.edx & (1 << 19), 0, "DirectSyntheticTimers");
    assert!(rdmsr(HV_MSR_APIC_ASSIST_PAGE).is_none());
    assert!(wrmsr_simple(HV_MSR_APIC_ASSIST_PAGE, 1).is_none());
    let hv4 = apply_cpuid(0x4000_0004, zero());
    assert_eq!(hv4.eax, 0x0000_0E24);
    assert_eq!(hv4.eax & (1 << 0), 0, "RecommendAddressSpaceSwitch stays clear");
    assert_eq!(hv4.eax & (1 << 1), 0, "RecommendLocalTlbFlush stays clear");
    assert_eq!(hv4.eax & (1 << 3), 0, "RecommendApicRegisters stays clear");
    assert_eq!(hv4.ebx, 0x0000_0FFF);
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
    let mem = |gpa: u64| if gpa == 0x1000 { Some(7) } else { None };
    assert_eq!(
        decode_hypercall(0x0008, 0x1000, 0, 1, mem),
        (0x0008, HypercallAction::SpinWaitYield)
    );
    assert_eq!(
        decode_hypercall(0x0008 | (1 << 16), 0, 0, 1, |_| None),
        (0x0008, HypercallAction::SpinWaitYield)
    );
    assert_eq!(dispatch_hypercall(0x0008_0001), (0x0001, HV_STATUS_INVALID_HYPERCALL_CODE));
    assert_eq!(dispatch_hypercall(0xFFFF), (0xFFFF, HV_STATUS_INVALID_HYPERCALL_CODE));
}

fn page(words: &[(u64, u64)]) -> impl Fn(u64) -> Option<u64> + '_ {
    move |gpa| words.iter().find(|(a, _)| *a == gpa).map(|(_, v)| *v)
}

#[test]
fn p2b_flush_and_cluster_ipi_decode() {
    let vcpus = slot::MAX_VCPUS;
    let base = 0x2000u64;
    let flush = [
        (base, 1u64),
        (base + 8, 0u64),
        (base + 0x10, 0b0011u64),
    ];
    assert_eq!(
        decode_hypercall(0x0002, base, 0, vcpus, page(&flush)),
        (
            0x0002,
            HypercallAction::FlushTlb {
                target_mask: 0b0011,
                status: HV_STATUS_SUCCESS
            }
        )
    );
    let all = [(base, 1u64), (base + 8, 1u64), (base + 0x10, 0u64)];
    match decode_hypercall(0x0002, base, 0, vcpus, page(&all)).1 {
        HypercallAction::FlushTlb { target_mask, .. } => {
            assert_eq!(target_mask, (1u64 << vcpus) - 1);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        decode_hypercall(0x0002 | (1 << 16), base, 0, vcpus, page(&flush)).1,
        HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT)
    );
    assert_eq!(
        decode_hypercall(0x0002, base + 1, 0, vcpus, page(&flush)).1,
        HypercallAction::Done(HV_STATUS_INVALID_ALIGNMENT)
    );

    let list_rcx = 0x0003 | (2u64 << 32);
    assert_eq!(
        decode_hypercall(list_rcx, base, 0, vcpus, page(&flush)).1,
        HypercallAction::FlushTlb {
            target_mask: 0b0011,
            status: (2u64 << 32) | HV_STATUS_SUCCESS
        }
    );
    assert_eq!(
        decode_hypercall(0x0003, base, 0, vcpus, page(&flush)).1,
        HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT)
    );
    let bad_start = 0x0003 | (2u64 << 32) | (2u64 << 48);
    assert_eq!(
        decode_hypercall(bad_start, base, 0, vcpus, page(&flush)).1,
        HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT)
    );

    assert_eq!(
        decode_hypercall(0x0008, 0x1001, 0, vcpus, |_| Some(0)).1,
        HypercallAction::Done(HV_STATUS_INVALID_ALIGNMENT)
    );
    assert_eq!(
        decode_hypercall(0x0008, 0x1000, 0, vcpus, |_| None).1,
        HypercallAction::Done(HV_STATUS_INVALID_PARAMETER)
    );

    let ipi_fast = 0x000B | (1 << 16);
    assert_eq!(
        decode_hypercall(ipi_fast, 0x40, 0b0101, vcpus, |_| None).1,
        HypercallAction::ClusterIpi {
            vector: 0x40,
            target_mask: 0b0101 & ((1u64 << vcpus) - 1),
            status: HV_STATUS_SUCCESS
        }
    );
    let ipi_mem = [(base, 0x41u64), (base + 8, 0b0010u64)];
    assert_eq!(
        decode_hypercall(0x000B, base, 0, vcpus, page(&ipi_mem)).1,
        HypercallAction::ClusterIpi {
            vector: 0x41,
            target_mask: 0b0010,
            status: HV_STATUS_SUCCESS
        }
    );
    assert_eq!(
        decode_hypercall(ipi_fast, 15, 1, vcpus, |_| None).1,
        HypercallAction::Done(HV_STATUS_INVALID_PARAMETER)
    );
    assert_eq!(
        decode_hypercall(ipi_fast, 256, 1, vcpus, |_| None).1,
        HypercallAction::Done(HV_STATUS_INVALID_PARAMETER)
    );
    assert_eq!(
        decode_hypercall(ipi_fast, 0x40 | (1u64 << 32), 1, vcpus, |_| None).1,
        HypercallAction::Done(HV_STATUS_INVALID_PARAMETER)
    );

    let ex = [
        (base, 1u64),
        (base + 8, 0u64),
        (base + 0x10, 0u64),
        (base + 0x18, 1u64),
        (base + 0x20, 0b0100u64),
    ];
    let ex_rcx = 0x0013 | (1u64 << 17);
    assert_eq!(
        decode_hypercall(ex_rcx, base, 0, vcpus, page(&ex)).1,
        HypercallAction::FlushTlb {
            target_mask: 0b0100 & ((1u64 << vcpus) - 1),
            status: HV_STATUS_SUCCESS
        }
    );
    let ex_all = [
        (base, 1u64),
        (base + 8, 0u64),
        (base + 0x10, 1u64),
        (base + 0x18, 0u64),
    ];
    match decode_hypercall(0x0013, base, 0, vcpus, page(&ex_all)).1 {
        HypercallAction::FlushTlb { target_mask, status } => {
            assert_eq!(target_mask, (1u64 << vcpus) - 1);
            assert_eq!(status, HV_STATUS_SUCCESS);
        }
        other => panic!("{other:?}"),
    }
    let empty = [
        (base, 1u64),
        (base + 8, 0u64),
        (base + 0x10, 0u64),
        (base + 0x18, 0u64),
    ];
    assert_eq!(
        decode_hypercall(0x0013, base, 0, vcpus, page(&empty)).1,
        HypercallAction::FlushTlb {
            target_mask: 0,
            status: HV_STATUS_SUCCESS
        }
    );
    let bad_fmt = [
        (base, 1u64),
        (base + 8, 0u64),
        (base + 0x10, 2u64),
        (base + 0x18, 0u64),
    ];
    assert_eq!(
        decode_hypercall(0x0013, base, 0, vcpus, page(&bad_fmt)).1,
        HypercallAction::Done(HV_STATUS_INVALID_PARAMETER)
    );
    assert_eq!(
        decode_hypercall(0x0013, base, 0, vcpus, page(&ex)).1,
        HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT)
    );
    assert_eq!(
        decode_hypercall(0x0013, base + 4, 0, vcpus, page(&ex)).1,
        HypercallAction::Done(HV_STATUS_INVALID_ALIGNMENT)
    );
    let list_ex = 0x0014 | (1u64 << 17) | (3u64 << 32);
    assert_eq!(
        decode_hypercall(list_ex, base, 0, vcpus, page(&ex)).1,
        HypercallAction::FlushTlb {
            target_mask: 0b0100 & ((1u64 << vcpus) - 1),
            status: (3u64 << 32) | HV_STATUS_SUCCESS
        }
    );

    let ipi_ex = [
        (base, 0x50u64),
        (base + 8, 0u64),
        (base + 16, 1u64),
        (base + 24, 0b1000u64),
    ];
    let ipi_ex_rcx = 0x0015 | (1u64 << 17);
    assert_eq!(
        decode_hypercall(ipi_ex_rcx, base, 0, vcpus, page(&ipi_ex)).1,
        HypercallAction::ClusterIpi {
            vector: 0x50,
            target_mask: 0b1000 & ((1u64 << vcpus) - 1),
            status: HV_STATUS_SUCCESS
        }
    );
    let ipi_ex_all = [(base, 0x51u64), (base + 8, 1u64), (base + 16, 0u64)];
    match decode_hypercall(0x0015, base, 0, vcpus, page(&ipi_ex_all)).1 {
        HypercallAction::ClusterIpi { vector, target_mask, status } => {
            assert_eq!(vector, 0x51);
            assert_eq!(target_mask, (1u64 << vcpus) - 1);
            assert_eq!(status, HV_STATUS_SUCCESS);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn p2b_flush_all_ignores_processor_set_and_rejects_bad_inputs() {
    let vcpus = slot::MAX_VCPUS;
    let valid_mask = (1u64 << vcpus) - 1;
    let base = 0x2000u64;
    let flush_all_garbage = [
        (base, 1u64),
        (base + 8, 1u64),
        (base + 0x10, 0xDEAD),
        (base + 0x18, 0xFF),
    ];
    assert_eq!(
        decode_hypercall(0x0013, base, 0, vcpus, page(&flush_all_garbage)).1,
        HypercallAction::FlushTlb {
            target_mask: valid_mask,
            status: HV_STATUS_SUCCESS
        }
    );
    let list_rcx = 0x0014 | (2u64 << 32);
    assert_eq!(
        decode_hypercall(list_rcx, base, 0, vcpus, page(&flush_all_garbage)).1,
        HypercallAction::FlushTlb {
            target_mask: valid_mask,
            status: (2u64 << 32) | HV_STATUS_SUCCESS
        }
    );

    let wrap = u64::MAX - 7;
    assert_eq!(
        decode_hypercall(0x0002, wrap, 0, vcpus, |_| Some(0)).1,
        HypercallAction::Done(HV_STATUS_INVALID_PARAMETER)
    );
    assert_eq!(
        decode_hypercall(0x0002, 0x2FF8, 0, vcpus, |_| Some(0)).1,
        HypercallAction::Done(HV_STATUS_INVALID_PARAMETER)
    );

    let var = 1u64 << 17;
    let flush = [
        (base, 1u64),
        (base + 8, 0u64),
        (base + 0x10, 0b0011u64),
    ];
    assert_eq!(
        decode_hypercall(0x0002 | var, base, 0, vcpus, page(&flush)).1,
        HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT)
    );
    assert_eq!(
        decode_hypercall(0x0003 | var | (1u64 << 32), base, 0, vcpus, page(&flush)).1,
        HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT)
    );
    assert_eq!(
        decode_hypercall(0x0008 | var, base, 0, vcpus, |_| Some(0)).1,
        HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT)
    );
    assert_eq!(
        decode_hypercall(0x000B | var, base, 0, vcpus, |_| Some(0x40)).1,
        HypercallAction::Done(HV_STATUS_INVALID_HYPERCALL_INPUT)
    );
}

#[test]
fn p2b_direct_stimer_config_clears_pending_expire() {
    reset();
    enable();
    crate::devices::lapic_virt::reset();
    slot::set_current(0);
    slot::set_current_vcpu(0);
    arm_windows_message_stimer(0xd1, 0x16001);
    force_simp_occupied_for_test(true);
    assert!(poll_stimer_expiry());
    assert_ne!(stimer_pending_expire(0), 0);
    let direct = (1 << 0) | (0xB0 << 4) | (1 << 12);
    assert_eq!(wrmsr_simple(HV_MSR_STIMER0_CONFIG, direct), Some(true));
    assert_eq!(stimer_pending_expire(0), 0);
    force_simp_occupied_for_test(false);
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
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

fn arm_clock(hz: u64) {
    crate::devices::guest_platform::reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    let now = crate::arch::cpu::rdtsc();
    crate::devices::guest_platform::arm_hpet_base(now.saturating_sub(hz));
}

fn direct_cfg(vec: u8) -> u64 {
    (1 << 0) | (1 << 3) | (u64::from(vec) << 4) | (1 << 12)
}

#[test]
fn linux_disabled_synic_stimer_is_noop() {
    reset();
    crate::devices::lapic_virt::reset();
    assert!(!enabled());
    assert!(rdmsr(HV_MSR_SCONTROL).is_none());
    assert!(rdmsr(HV_MSR_SINT0).is_none());
    assert!(rdmsr(HV_MSR_STIMER0_CONFIG).is_none());
    assert!(wrmsr_simple(HV_MSR_SCONTROL, 1).is_none());
    assert!(wrmsr_simple(HV_MSR_STIMER0_COUNT, 1).is_none());
    assert!(!poll_stimer_expiry());
    assert!(next_stimer_deadline_tsc_for(0, 0, crate::arch::cpu::rdtsc()).is_none());
    let leaf1 = apply_cpuid(1, zero());
    assert_eq!(leaf1.ecx & (1 << 31), 0);
    let scan = apply_cpuid(0x4000_0000, zero());
    assert_eq!(scan.eax | scan.ebx | scan.ecx | scan.edx, 0);
}

#[test]
fn synic_sint_reset_sversion_and_page_plan() {
    reset();
    enable();
    slot::set_current(0);
    slot::set_current_vcpu(0);
    assert_eq!(rdmsr(HV_MSR_SVERSION), Some(1));
    assert_eq!(wrmsr_simple(HV_MSR_SVERSION, 99), Some(true));
    assert_eq!(rdmsr(HV_MSR_SVERSION), Some(1));
    assert_eq!(rdmsr(HV_MSR_EOM), Some(0));
    assert_eq!(wrmsr_simple(HV_MSR_EOM, 1), Some(true));
    assert_eq!(rdmsr(HV_MSR_EOM), Some(0));
    for i in 0..16u32 {
        assert_eq!(rdmsr(HV_MSR_SINT0 + i), Some(HV_SINT_MASKED));
    }
    assert_eq!(synic_page_write_plan(HV_MSR_SIEFP, 0x5001), Ok(Some(0x5000)));
    synic_page_commit(HV_MSR_SIEFP, 0x5001, true);
    assert_eq!(rdmsr(HV_MSR_SIEFP), Some(0x5001));
    assert_eq!(synic_page_write_plan(HV_MSR_SIMP, 0x6001), Ok(Some(0x6000)));
    synic_page_commit(HV_MSR_SIMP, 0x6001, false);
    assert_eq!(rdmsr(HV_MSR_SIMP), Some(0x6000), "invalid GPA clears Enable");
    assert_eq!(synic_page_write_plan(HV_MSR_SIEFP, 0x7000), Ok(None));
    assert_eq!(rdmsr(HV_MSR_SIEFP), Some(0x7000));
    reset();
}

#[test]
fn stimer_direct_autoenable_oneshot_cancel_and_modes() {
    reset();
    enable();
    crate::devices::lapic_virt::reset();
    slot::set_current(0);
    slot::set_current_vcpu(0);
    let hz = 2_100_000_000u64;
    arm_clock(hz);

    let cfg = direct_cfg(0xB0) & !1; // AutoEnable, Direct, vec 0xB0, Enable clear
    assert_eq!(wrmsr_simple(HV_MSR_STIMER0_CONFIG, cfg), Some(true));
    assert_eq!(rdmsr(HV_MSR_STIMER0_CONFIG).unwrap() & 1, 0);
    assert_eq!(wrmsr_simple(HV_MSR_STIMER0_COUNT, 1), Some(true));
    assert_ne!(rdmsr(HV_MSR_STIMER0_CONFIG).unwrap() & 1, 0, "AutoEnable sets Enable");
    assert!(stimer_next_expire(0) != 0);
    assert!(poll_stimer_expiry(), "one-shot COUNT=1 is already due");
    assert_eq!(rdmsr(HV_MSR_STIMER0_CONFIG).unwrap() & 1, 0, "one-shot auto-disable");
    assert_eq!(rdmsr(HV_MSR_STIMER0_COUNT), Some(0));
    assert_eq!(stimer_next_expire(0), 0);
    assert!(crate::devices::lapic_virt::has_irr_vec(0xB0));

    crate::devices::lapic_virt::reset();
    let armed = direct_cfg(0xB1);
    wrmsr_simple(HV_MSR_STIMER0_CONFIG, armed);
    wrmsr_simple(HV_MSR_STIMER0_COUNT, 50);
    assert!(stimer_next_expire(0) != 0);
    wrmsr_simple(HV_MSR_STIMER0_COUNT, 0);
    assert_eq!(rdmsr(HV_MSR_STIMER0_CONFIG).unwrap() & 1, 0, "COUNT=0 cancels");
    assert_eq!(stimer_next_expire(0), 0);

    // Direct Mode ignores SINTx == 0.
    crate::devices::lapic_virt::reset();
    let direct_sint0 = (1 << 0) | (0xB2 << 4) | (1 << 12); // SINTx field 0
    wrmsr_simple(HV_MSR_STIMER1_CONFIG, direct_sint0);
    wrmsr_simple(HV_MSR_STIMER1_CONFIG + 1, 1);
    assert_ne!(rdmsr(HV_MSR_STIMER1_CONFIG).unwrap() & 1, 0);
    assert!(poll_stimer_expiry());
    assert!(crate::devices::lapic_virt::has_irr_vec(0xB2));

    // Message Mode with SINTx == 0 forces Enable off.
    let msg_sint0 = 1 << 0;
    wrmsr_simple(HV_MSR_STIMER2_CONFIG, msg_sint0);
    assert_eq!(rdmsr(HV_MSR_STIMER2_CONFIG).unwrap() & 1, 0);
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

const HV_MSR_STIMER1_CONFIG: u32 = 0x4000_00B2;
const HV_MSR_STIMER2_CONFIG: u32 = 0x4000_00B4;

#[test]
fn stimer_periodic_catchup_div_ceil_pause_shift_vcpu_and_reset() {
    reset();
    enable();
    crate::devices::lapic_virt::reset();
    slot::set_current(0);
    slot::set_current_vcpu(0);
    let hz = 2_100_000_000u64;
    arm_clock(hz);

    let periodic = direct_cfg(0xC0) | (1 << 1);
    wrmsr_simple(HV_MSR_STIMER0_CONFIG, periodic);
    wrmsr_simple(HV_MSR_STIMER0_COUNT, 1_000);
    let first = stimer_next_expire(0);
    assert!(first != 0);
    stimer_force_next_for_test(0, first.saturating_sub(50_000));
    assert!(poll_stimer_expiry());
    let now_ref = time_ref_count_at(
        crate::arch::cpu::rdtsc(),
        crate::devices::guest_platform::hpet_base_tsc(),
        hz,
    );
    let next = stimer_next_expire(0);
    assert!(next > now_ref, "periodic catch-up lands strictly after now");
    assert!(next - now_ref <= 1_000, "O(1) catch-up does not emit a tick storm");
    assert_ne!(rdmsr(HV_MSR_STIMER0_CONFIG).unwrap() & 1, 0);

    // div_ceil: remaining 1 time-ref tick at hz=3 must wake 1 TSC later, not now.
    reset();
    enable();
    crate::devices::guest_platform::reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(3);
    crate::devices::guest_platform::arm_hpet_base(1);
    slot::set_current(0);
    slot::set_current_vcpu(0);
    // base=1, now=4 => delta=3, now_ref = 3*10_000_000/3 = 10_000_000
    let now = 4u64;
    let now_ref = 10_000_000u64;
    wrmsr_simple(HV_MSR_STIMER0_CONFIG, direct_cfg(0xC1));
    wrmsr_simple(HV_MSR_STIMER0_COUNT, now_ref + 1);
    clear_last_time_ref_for_test();
    let deadline = next_stimer_deadline_tsc_for(0, 0, now).expect("armed");
    assert_eq!(deadline, now + 1, "div_ceil must not wake one TSC early");

    // Pause shifts HPET base and `now` together; remaining TSC stays put.
    reset();
    enable();
    crate::devices::guest_platform::reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    let base = 1_000_000u64;
    crate::devices::guest_platform::arm_hpet_base(base);
    let now = base + hz; // 1 s => now_ref = 10_000_000
    wrmsr_simple(HV_MSR_STIMER0_CONFIG, direct_cfg(0xC2));
    wrmsr_simple(HV_MSR_STIMER0_COUNT, 10_000_000 + 10_000);
    clear_last_time_ref_for_test();
    let d0 = next_stimer_deadline_tsc_for(0, 0, now).expect("armed");
    let delta = 50_000u64;
    crate::devices::guest_platform::reset();
    crate::devices::guest_platform::arm_hpet_base(base + delta);
    clear_last_time_ref_for_test();
    let d1 = next_stimer_deadline_tsc_for(0, 0, now + delta).expect("armed");
    assert_eq!(d1, d0 + delta, "pause-shifted base keeps the same remaining TSC");

    // Per-vCPU isolation.
    reset();
    enable();
    arm_clock(hz);
    slot::with_vcpu(0, 0, || {
        wrmsr_simple(HV_MSR_STIMER0_CONFIG, direct_cfg(0xC3));
        wrmsr_simple(HV_MSR_STIMER0_COUNT, 10);
    });
    slot::with_vcpu(0, 1, || {
        assert_eq!(rdmsr(HV_MSR_STIMER0_CONFIG), Some(0));
        assert!(next_stimer_deadline_tsc_for(0, 1, crate::arch::cpu::rdtsc()).is_none());
    });
    assert!(next_stimer_deadline_tsc_for(0, 0, crate::arch::cpu::rdtsc()).is_some());

    slot::with_vcpu(0, 1, || {
        wrmsr_simple(HV_MSR_SCONTROL, 1);
        wrmsr_simple(HV_MSR_STIMER3_COUNT, 7);
    });
    reset_runtime();
    assert!(enabled());
    for v in 0..slot::MAX_VCPUS {
        slot::with_vcpu(0, v, || {
            assert_eq!(rdmsr(HV_MSR_SCONTROL), Some(0));
            assert_eq!(rdmsr(HV_MSR_SIEFP), Some(0));
            assert_eq!(rdmsr(HV_MSR_SIMP), Some(0));
            assert_eq!(rdmsr(HV_MSR_SINT0), Some(HV_SINT_MASKED));
            for i in 0..4u32 {
                assert_eq!(rdmsr(HV_MSR_STIMER0_CONFIG + i * 2), Some(0));
                assert_eq!(rdmsr(HV_MSR_STIMER0_COUNT + i * 2), Some(0));
                assert_eq!(stimer_next_expire(i as usize), 0);
            }
        });
    }
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn stimer_message_payload_layout_and_pending_flag() {
    let mut slot = [0u8; 40];
    assert!(format_stimer_expired_slot(&mut slot, 2, 0x1111, 0x2222));
    assert_eq!(
        u32::from_le_bytes(slot[0..4].try_into().unwrap()),
        HV_MESSAGE_TYPE_TIMER_EXPIRED
    );
    assert_eq!(slot[4], 24, "PayloadSize is 24 bytes");
    assert_eq!(slot[5], 0);
    assert_eq!(u16::from_le_bytes(slot[6..8].try_into().unwrap()), 0);
    assert_eq!(u64::from_le_bytes(slot[8..16].try_into().unwrap()), 0);
    assert_eq!(u32::from_le_bytes(slot[16..20].try_into().unwrap()), 2);
    assert_eq!(u32::from_le_bytes(slot[20..24].try_into().unwrap()), 0);
    assert_eq!(u64::from_le_bytes(slot[24..32].try_into().unwrap()), 0x1111);
    assert_eq!(u64::from_le_bytes(slot[32..40].try_into().unwrap()), 0x2222);

    assert!(!format_stimer_expired_slot(&mut slot, 3, 9, 8));
    assert_eq!(slot[5] & 1, 1, "occupied slot sets MessagePending");
    assert_eq!(
        u32::from_le_bytes(slot[16..20].try_into().unwrap()),
        2,
        "occupied slot is not overwritten"
    );
}

#[test]
fn time_ref_count_ro_clamps_to_last_published_count() {
    reset();
    enable();
    slot::set_current(0);
    crate::devices::guest_platform::reset();
    let hz = 1_000_000_000u64;
    let base = 100u64;
    crate::devices::guest_platform::arm_hpet_base(base);
    let published = time_ref_count_at(base + hz, base, hz);
    assert!(published >= 10_000_000);
    let lagged = time_ref_count_ro(0, base + hz / 2, base, hz);
    assert_eq!(
        lagged, published,
        "read-only deadline math must not lag LAST_TIME_REF"
    );
    let early = time_ref_count_ro(0, base.saturating_sub(1), base, hz);
    assert_eq!(early, published);
    reset();
}

#[test]
fn stimer_deadline_saturates_instead_of_wrapping() {
    reset();
    enable();
    slot::set_current(0);
    slot::set_current_vcpu(0);
    crate::devices::guest_platform::reset();
    let hz = 2_100_000_000u64;
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    let base = 1u64;
    crate::devices::guest_platform::arm_hpet_base(base);
    let now = base + 3;
    for expire in [i64::MAX as u64, u64::MAX] {
        wrmsr_simple(HV_MSR_STIMER0_CONFIG, direct_cfg(0xD0));
        wrmsr_simple(HV_MSR_STIMER0_COUNT, expire);
        clear_last_time_ref_for_test();
        let deadline = next_stimer_deadline_tsc_for(0, 0, now).expect("armed");
        assert_eq!(deadline, u64::MAX, "far expiry saturates to u64::MAX");
        assert!(
            deadline >= now.saturating_add(hz),
            "saturated deadline must not wrap below now + hz"
        );
    }
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn stimer_direct_invalid_vector_does_not_arm() {
    reset();
    enable();
    slot::set_current(0);
    slot::set_current_vcpu(0);
    arm_clock(2_100_000_000);
    let cfg = (1 << 0) | (1 << 3) | (15u64 << 4) | (1 << 12);
    wrmsr_simple(HV_MSR_STIMER0_CONFIG, cfg);
    wrmsr_simple(HV_MSR_STIMER0_COUNT, 1);
    assert_eq!(rdmsr(HV_MSR_STIMER0_CONFIG).unwrap() & 1, 0);
    assert!(next_stimer_deadline_tsc_for(0, 0, crate::arch::cpu::rdtsc()).is_none());
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

fn arm_windows_message_stimer(sint3: u64, simp: u64) {
    reset();
    enable();
    force_simp_occupied_for_test(false);
    crate::devices::lapic_virt::reset();
    slot::set_current(0);
    slot::set_current_vcpu(0);
    arm_clock(2_100_000_000);
    assert_eq!(rdmsr(HV_MSR_SCONTROL), Some(0));
    assert_eq!(wrmsr_simple(HV_MSR_SIMP, simp), Some(true));
    assert_eq!(wrmsr_simple(HV_MSR_SINT0 + 3, sint3), Some(true));
    assert_eq!(wrmsr_simple(HV_MSR_STIMER0_CONFIG, 0x3000a), Some(true));
    assert_eq!(wrmsr_simple(HV_MSR_STIMER0_COUNT, 1), Some(true));
    stimer_force_next_for_test(0, 1);
}

#[test]
fn stimer_message_mode_delivers_without_scontrol() {
    arm_windows_message_stimer(0xd1, 0x16001);
    assert!(poll_stimer_expiry());
    assert!(crate::devices::lapic_virt::has_irr_vec(0xd1));
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn stimer_message_mode_polling_sint_skips_irr() {
    arm_windows_message_stimer(0xd1 | HV_SINT_POLLING, 0x16001);
    assert!(poll_stimer_expiry());
    assert!(!crate::devices::lapic_virt::has_irr_vec(0xd1));
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn stimer_message_mode_disabled_simp_skips_irr() {
    arm_windows_message_stimer(0xd1, 0);
    assert!(poll_stimer_expiry());
    assert!(!crate::devices::lapic_virt::has_irr_vec(0xd1));
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn stimer_eom_clears_pending_and_reset_clears_pending() {
    arm_windows_message_stimer(0xd1, 0x16001);
    force_simp_occupied_for_test(true);
    assert!(poll_stimer_expiry());
    assert_ne!(stimer_pending_expire(0), 0);
    assert!(!crate::devices::lapic_virt::has_irr_vec(0xd1));
    force_simp_occupied_for_test(false);
    assert_eq!(wrmsr_simple(HV_MSR_EOM, 0), Some(true));
    assert_eq!(stimer_pending_expire(0), 0);
    assert!(crate::devices::lapic_virt::has_irr_vec(0xd1));

    arm_windows_message_stimer(0xd1, 0x16001);
    force_simp_occupied_for_test(true);
    assert!(poll_stimer_expiry());
    assert_ne!(stimer_pending_expire(0), 0);
    wrmsr_simple(HV_MSR_STIMER0_COUNT, 0);
    assert_eq!(stimer_pending_expire(0), 0);

    arm_windows_message_stimer(0xd1, 0x16001);
    force_simp_occupied_for_test(true);
    assert!(poll_stimer_expiry());
    assert_ne!(stimer_pending_expire(0), 0);
    reset_runtime();
    assert_eq!(stimer_pending_expire(0), 0);
    force_simp_occupied_for_test(false);
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}
