use super::*;

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

#[test]
fn marker_and_range() {
    assert_eq!(M3_GTIMER3_OK_MARKER, "RAYNU-V-M3-GTIMER3-OK");
    assert_eq!(M3_APIC_OK_MARKER, "RAYNU-V-M3-APIC-OK");
    assert_eq!(APIC_GPA, 0xFEE0_0000);
    assert!(is_xapic_mmio_gpa(APIC_GPA));
    assert!(is_xapic_mmio_gpa(APIC_GPA + 0x30));
    assert!(!is_xapic_mmio_gpa(APIC_GPA + 0x1000));
    assert!(is_x2apic_msr(0x808));
    assert!(!is_x2apic_msr(0x1B));
}

#[test]
fn mmio_version_readable() {
    let _guard = lock();
    let r = mmio_access(APIC_GPA + 0x30, false, 0).unwrap().unwrap();
    assert_eq!(r & 0xFF, 0x14);
    assert_eq!(XAPIC_VERSION, 0x50014);
}

#[test]
fn reset_restores_masked_lvt_and_version() {
    let _guard = lock();
    assert!(wrmsr(0x80F, 0x1FF).is_some());
    assert!(wrmsr(0x832, 0x20).is_some());
    reset();
    let r = mmio_access(APIC_GPA + 0x30, false, 0).unwrap().unwrap();
    assert_eq!(r & 0xFF, 0x14);
    let lvt = mmio_access(APIC_GPA + 0x320, false, 0).unwrap().unwrap();
    assert_eq!(lvt & (1 << 16), 1 << 16, "LVT timer masked after reset");
}

#[test]
fn lvt_esr_reset_readback_and_diag_snap() {
    let _guard = lock();
    reset();
    for off in [0x2F0u64, 0x330, 0x340, 0x350, 0x360, 0x370] {
        let v = mmio_access(APIC_GPA + off, false, 0).unwrap().unwrap();
        assert_eq!(v, 0x0001_0000, "LVT {off:#x} masked at reset");
        assert!(mmio_access(APIC_GPA + off, true, 0x0001_00EF).is_some());
        let back = mmio_access(APIC_GPA + off, false, 0).unwrap().unwrap();
        assert_eq!(back, 0x0001_00EF);
    }
    assert!(mmio_access(APIC_GPA + 0x280, true, 0xFFFF_FFFF).is_some());
    assert_eq!(mmio_access(APIC_GPA + 0x280, false, 0).unwrap().unwrap(), 0);
    reset();
    for off in [0x2F0u64, 0x330, 0x340, 0x350, 0x360, 0x370] {
        assert_eq!(
            mmio_access(APIC_GPA + off, false, 0).unwrap().unwrap(),
            0x0001_0000
        );
    }
    let (svr, lvt, tpr, init, _cur, irr) = diag_snap();
    assert_eq!(svr & 0x1FF, 0x1FF);
    assert_eq!(lvt & (1 << 16), 1 << 16);
    assert_eq!(tpr, 0);
    assert_eq!(init, 0);
    assert_eq!(irr, 0);
}

#[test]
fn fill_xapic_page_version_not_zero() {
    let mut page = [0u8; 4096];
    fill_xapic_page(&mut page);
    let ver = u32::from_le_bytes(page[0x30..0x34].try_into().unwrap());
    assert_eq!(ver, XAPIC_VERSION);
    assert_ne!(ver, 0);
    let svr = u32::from_le_bytes(page[0xF0..0xF4].try_into().unwrap());
    assert_eq!(svr & (1 << 8), 1 << 8);
}

#[test]
fn real_countdown_decreases_cur_count() {
    let _guard = lock();
    assert!(wrmsr(0x80F, 0x1FF).is_some()); // SVR
    assert!(wrmsr(0x83E, 0x3).is_some()); // ÷16
    assert!(wrmsr(0x832, (LVT_MASKED | 0xEF) as u64).is_some());
    assert!(!wrmsr(0x838, 0x0FFF_FFFF).unwrap()); // masked → no host arm
    let tmcct = 0x800 + (0x390 >> 4);
    let start = crate::arch::cpu::rdtsc();
    while crate::arch::cpu::rdtsc().wrapping_sub(start) < 2_000_000 {
        core::hint::spin_loop();
    }
    let c = rdmsr(tmcct).unwrap() as u32;
    assert!(c < 0x0FFF_FFFF, "CUR_COUNT should decrease (got {c:#x})");
}

#[test]
fn irr_isr_eoi_delivery() {
    let _guard = lock();
    assert!(wrmsr(0x80F, 0x1FF).is_some());
    assert!(wrmsr(0x832, 0xEF_u64).is_some()); // unmasked 0xEF
    assert!(wrmsr(0x838, 0x1000).unwrap()); // arms host timer flag
    assert!(host_timer_armed_for_guest());
    assert!(on_host_timer_fire());
    assert!(gtimer3_ok());
    let _ = take_gtimer3_latch(); // may already be consumed by prior test
    assert!(has_deliverable_irr());
    let v = take_deliverable_vector().expect("IRR→ISR");
    assert_eq!(v, 0xEF);
    assert!(apic_ok());
    let _ = take_apic_ok_latch();
    // Vector 0xEF → ISR word 7 at MMIO 0x170 / MSR 0x817.
    let isr7 = rdmsr(0x817).unwrap() as u32;
    assert_ne!(isr7 & (1 << (0xEF % 32)), 0);
    assert!(wrmsr(0x80B, 0).is_some());
    let isr7b = rdmsr(0x817).unwrap() as u32;
    assert_eq!(isr7b & (1 << (0xEF % 32)), 0);
}

#[test]
fn poll_timer_expiry_latches_irr() {
    let _guard = lock();
    reset();
    assert!(wrmsr(0x80F, 0x1FF).is_some());
    assert!(wrmsr(0x83E, 0x3).is_some()); // ÷16
    assert!(wrmsr(0x832, 0xEF_u64).is_some());
    assert!(wrmsr(0x838, 0x1000).unwrap());
    let start = crate::arch::cpu::rdtsc();
    while crate::arch::cpu::rdtsc().wrapping_sub(start) < 8_000_000 {
        core::hint::spin_loop();
    }
    assert!(poll_timer_expiry());
    assert!(has_deliverable_irr());
}

#[test]
fn relatch_if_idle_arms_a_stalled_one_shot() {
    let _guard = lock();
    reset();
    assert!(wrmsr(0x80F, 0x1FF).is_some());
    assert!(wrmsr(0x832, 0xEF).is_some());
    assert!(!relatch_if_idle(0), "INIT_COUNT 0 is a cancelled timer");
    assert!(wrmsr(0x838, 1000).is_some());
    assert!(!relatch_if_idle(0), "countdown still running");
    assert!(on_host_timer_fire());
    assert!(timer_vector_pending());
    assert!(!relatch_if_idle(0));
    assert_eq!(take_timer_vector(), Some(0xEF));
    assert!(relatch_if_idle(0));
    assert!(timer_vector_pending());
    assert!(!relatch_if_idle(1));
}

#[test]
fn apic_bus_is_100_mhz_and_periodic_phase_does_not_drift() {
    assert_eq!(tsc_per_bus_cycle(2_100_000_000), 21);
    assert_eq!(tsc_per_bus_cycle(0), 21);
    assert_eq!(tsc_per_bus_cycle(3_200_000_000), 32);
    assert_eq!(timer_period_tsc(1_000, 16, 2_100_000_000), 1_000 * 16 * 21);
    // Stall-like rate that is not a multiple of 100 MHz. Truncating
    // `hz / 100 MHz` first (20) would give 320_000; the full product is 335_310.
    let odd = 2_095_691_200u64;
    let got = timer_period_tsc(1_000, 16, odd);
    let exact = u128::from(1_000u32) * u128::from(16u32) * u128::from(odd) / u128::from(APIC_BUS_HZ);
    assert!((got as u128).abs_diff(exact) <= 1, "got={got} exact={exact}");
    assert_eq!(got, 335_310);
    let truncated = 1_000u64 * 16 * (odd / APIC_BUS_HZ);
    assert_ne!(got as u64, truncated);
    let period = 1_000_000u64;
    let mut deadline = period;
    for i in 0..1000u64 {
        let jitter = (i * 17) % (period / 2);
        let next = advance_periodic_deadline(deadline, deadline + jitter, period);
        assert_eq!(next, deadline + period, "tick {i}");
        deadline = next;
    }
    assert_eq!(deadline, period * 1001);
    // 2.5 periods late is three exact periods, not "now plus one".
    assert_eq!(advance_periodic_deadline(5_000, 7_500, 1_000), 8_000);
}

#[test]
fn no_hz_idle_one_shot_stays_quiet_after_eoi() {
    let _guard = lock();
    reset();
    assert!(wrmsr(0x80F, 0x1FF).is_some());
    assert!(wrmsr(0x832, 0xEF).is_some());
    assert!(wrmsr(0x838, 1000).is_some());
    assert!(on_host_timer_fire());
    assert_eq!(take_timer_vector(), Some(0xEF));
    assert!(wrmsr(0x80B, 0).is_some(), "EOI");
    assert!(!relatch_if_idle(0));
    assert!(!relatch_if_idle(relatch_gap_tsc(0).saturating_add(10)));
    assert!(!timer_vector_pending());
}

#[test]
fn preemption_clamp_fires_at_the_sooner_deadline() {
    let shift = 5u32;
    let quantum = 1_000u32;
    let now = 1_000_000u64;
    assert_eq!(
        clamp_preempt_to_deadline(quantum, now, Some(now + 100), shift),
        3
    );
    assert_eq!(
        clamp_preempt_to_deadline(quantum, now, Some(now + 1_000_000), shift),
        quantum
    );
    assert_eq!(clamp_preempt_to_deadline(quantum, now, Some(now), shift), 1);
    assert_eq!(clamp_preempt_to_deadline(quantum, now, None, shift), quantum);
    assert_eq!(relatch_gap_tsc(2_100_000_000), 2_100_000_000 / 20);
    assert!(relatch_gap_tsc(0) > 2_000_000);
}

#[test]
fn take_timer_vector_leaves_a_higher_irr_bit() {
    let _guard = lock();
    reset();
    assert!(wrmsr(0x80F, 0x1FF).is_some());
    assert!(wrmsr(0x832, 0xEF).is_some());
    assert!(wrmsr(0x838, 1000).is_some());
    assert!(on_host_timer_fire());
    latch_irr(0xF0);
    assert_eq!(take_timer_vector(), Some(0xEF));
    assert!(has_irr_vec(0xF0));
    assert!(!timer_vector_pending());
}

#[test]
fn latch_irr_device_vector_then_eoi() {
    let _guard = lock();
    latch_irr(0x31);
    assert!(has_deliverable_irr());
    let v = take_deliverable_vector().expect("device IRR→ISR");
    assert_eq!(v, 0x31);
    assert!(wrmsr(0x80B, 0).is_some());
    assert!(!has_deliverable_irr());
}

#[test]
fn cr8_maps_to_tpr_class() {
    let _guard = lock();
    set_cr8(0);
    assert_eq!(cr8(), 0);
    assert_eq!(tpr() & 0xF0, 0);
    set_cr8(15);
    assert_eq!(cr8(), 15);
    assert_eq!(tpr(), 0xF0);
    set_tpr(0x20);
    assert_eq!(cr8(), 2);
    set_cr8(0);
    while take_deliverable_vector().is_some() {
        assert!(wrmsr(0x80B, 0).is_some());
    }
    latch_irr(0x31);
    assert!(has_deliverable_irr());
    set_cr8(3);
    assert!(!has_deliverable_irr());
    set_cr8(0);
    let v = take_deliverable_vector().expect("unmasked IRR");
    assert_eq!(v, 0x31);
    assert!(wrmsr(0x80B, 0).is_some());
    latch_irr(0x20);
    set_cr8(3);
    assert!(!has_deliverable_irr());
    assert!(has_pending_irr());
    let v = take_highest_irr().expect("firmware HLT ignores TPR");
    assert_eq!(v, 0x20);
    assert!(wrmsr(0x80B, 0).is_some());
    set_cr8(0);
}

#[test]
fn firmware_prefer_ata_irr_ignores_tpr() {
    let _guard = lock();
    while take_highest_irr().is_some() {
        assert!(wrmsr(0x80B, 0).is_some());
    }
    set_cr8(2);
    latch_irr(0x2E);
    assert!(has_irr_vec(0x2E), "firmware prefer ATA IRR");
    assert!(
        !has_deliverable_irr(),
        "0x2E class 0x20 is blocked when CR8=2"
    );
    assert!(take_deliverable_vector().is_none());
    let v = take_irr_vec(0x2E, true).expect("firmware prefer ATA IRR");
    assert_eq!(v, 0x2E);
    assert!(!has_irr_vec(0x2E));
    assert!(wrmsr(0x80B, 0).is_some());
    set_cr8(0);
}

#[test]
fn firmware_prefer_ata_irr_not_lvt() {
    let _guard = lock();
    while take_highest_irr().is_some() {
        assert!(wrmsr(0x80B, 0).is_some());
    }
    set_cr8(2);
    latch_irr(0x2E);
    latch_irr(0xEF);
    assert!(has_irr_vec(0x2E), "firmware prefer ATA IRR");
    assert!(has_irr_vec(0xEF));
    let v = take_irr_vec(0x2E, true).expect("firmware prefer ATA IRR not LVT");
    assert_eq!(v, 0x2E);
    assert!(has_irr_vec(0xEF), "LVT stays in IRR");
    assert!(!has_irr_vec(0x2E));
    let v = take_highest_irr().expect("LVT still pending");
    assert_eq!(v, 0xEF);
    assert!(wrmsr(0x80B, 0).is_some());
    set_cr8(0);
}

#[test]
fn firmware_lapic_timer_expiry_masked_uses_vec20() {
    let _guard = lock();
    assert!(wrmsr(0x80F, 0x1FF).is_some());
    assert!(wrmsr(0x832, (LVT_MASKED | 0xEF) as u64).is_some());
    while take_highest_irr().is_some() {
        assert!(wrmsr(0x80B, 0).is_some());
    }
    assert!(
        force_firmware_lapic_timer_expiry(),
        "firmware LAPIC timer expiry"
    );
    let v = take_highest_irr().expect("firmware LAPIC timer expiry IRR");
    assert_eq!(v, 0x20);
    assert!(wrmsr(0x80B, 0).is_some());
}

#[test]
fn firmware_lapic_timer_expiry_keeps_unmasked_vector() {
    let _guard = lock();
    assert!(wrmsr(0x80F, 0x1FF).is_some());
    assert!(wrmsr(0x832, 0x27u64).is_some());
    while take_highest_irr().is_some() {
        assert!(wrmsr(0x80B, 0).is_some());
    }
    assert!(
        force_firmware_lapic_timer_expiry(),
        "firmware LAPIC timer expiry"
    );
    let v = take_highest_irr().expect("keep OVMF LVT vector");
    assert_eq!(v, 0x27);
    assert!(wrmsr(0x80B, 0).is_some());
}

#[test]
fn icr_self_ipi_latches_irr_and_take_moves_to_isr() {
    let _guard = lock();
    reset();
    assert!(wrmsr(0x80F, 0x1FF).is_some());
    // Shorthand self (bit 18), assert (bit 14), fixed, vector 0xf6 (irq_work).
    let icr = (1u32 << 18) | (1 << 14) | 0xf6;
    assert!(mmio_access(APIC_GPA + 0x300, true, icr).is_some());
    let v = take_self_ipi().expect("self-IPI");
    assert_eq!(v, 0xf6);
    assert!(take_self_ipi().is_none());
    assert!(mmio_access(APIC_GPA + 0xB0, true, 0).is_some());
    // All-excluding-self is not this CPU.
    let excl = (3u32 << 18) | (1 << 14) | 0xfd;
    assert!(mmio_access(APIC_GPA + 0x300, true, excl).is_some());
    assert!(take_self_ipi().is_none());
    // INIT delivery is not a fixed interrupt.
    let init = (1u32 << 18) | (5 << 8) | 0xf6;
    assert!(mmio_access(APIC_GPA + 0x300, true, init).is_some());
    assert!(take_self_ipi().is_none());
    // No shorthand, destination APIC ID 0, is self.
    assert!(mmio_access(APIC_GPA + 0x310, true, 0).is_some());
    let noshort = (1u32 << 14) | 0xec;
    assert!(mmio_access(APIC_GPA + 0x300, true, noshort).is_some());
    assert_eq!(take_self_ipi(), Some(0xec));
    assert!(mmio_access(APIC_GPA + 0xB0, true, 0).is_some());
    reset();
}

#[test]
fn dest_hit_matches_physical_flat_and_cluster() {
    assert!(dest_hit(1, false, 1, 0, 0xFFFF_FFFF));
    assert!(dest_hit(0xFF, false, 3, 0, 0xFFFF_FFFF));
    assert!(!dest_hit(2, false, 1, 0, 0xFFFF_FFFF));
    // Flat: LDR bit 1, destination bit 1.
    assert!(dest_hit(0b0010, true, 1, 0b0010 << 24, 0xFFFF_FFFF));
    assert!(!dest_hit(0b0001, true, 1, 0b0010 << 24, 0xFFFF_FFFF));
    // Cluster model (DFR[31:28] == 0): cluster 0x1, logical bit 0b0010.
    let ldr = 0x12u32 << 24;
    assert!(dest_hit(0x12, true, 1, ldr, 0x0FFF_FFFF));
    assert!(!dest_hit(0x22, true, 1, ldr, 0x0FFF_FFFF), "other cluster");
    assert!(!dest_hit(0x11, true, 1, ldr, 0x0FFF_FFFF), "bit clear");
}

#[test]
fn smp_ipi_init_sipi_and_nmi_follow_the_destination() {
    let _guard = lock();
    let slot = crate::guest::slot::current();
    let reset_cpus = || {
        crate::guest::slot::set_vcpus(2);
        crate::guest::slot::set_vcpu_up(slot, 1, true);
        reset();
        crate::guest::slot::with_vcpu(slot, 1, reset);
    };
    reset_cpus();
    // Fixed IPI 0 → 1 sets vCPU 1's IRR and not vCPU 0's.
    assert!(mmio_access(APIC_GPA + 0x310, true, 1 << 24).is_some());
    assert!(mmio_access(APIC_GPA + 0x300, true, (1 << 14) | 0x30).is_some());
    let irr1 = crate::guest::slot::with_vcpu(slot, 1, || {
        mmio_access(APIC_GPA + 0x210, false, 0).unwrap().unwrap()
    });
    let irr0 = mmio_access(APIC_GPA + 0x210, false, 0).unwrap().unwrap();
    assert_ne!(irr1 & (1 << 16), 0, "vCPU 1 IRR");
    assert_eq!(irr0 & (1 << 16), 0, "vCPU 0 IRR");
    assert_eq!(
        crate::guest::slot::with_vcpu(slot, 1, take_self_ipi),
        Some(0x30)
    );

    // Shorthand 3 skips the sender. Shorthand 2 includes it.
    reset_cpus();
    assert!(mmio_access(APIC_GPA + 0x300, true, (3 << 18) | (1 << 14) | 0x31).is_some());
    assert!(take_self_ipi().is_none());
    assert_eq!(
        crate::guest::slot::with_vcpu(slot, 1, take_self_ipi),
        Some(0x31)
    );
    reset_cpus();
    assert!(mmio_access(APIC_GPA + 0x300, true, (2 << 18) | (1 << 14) | 0x32).is_some());
    assert_eq!(take_self_ipi(), Some(0x32));
    assert_eq!(
        crate::guest::slot::with_vcpu(slot, 1, take_self_ipi),
        Some(0x32)
    );

    // INIT assert then SIPI are latched for vCPU 1 and taken once.
    reset_cpus();
    assert!(mmio_access(APIC_GPA + 0x310, true, 1 << 24).is_some());
    assert!(mmio_access(APIC_GPA + 0x300, true, (5 << 8) | (1 << 14) | (1 << 15)).is_some());
    assert!(take_ap_init(1));
    assert!(!take_ap_init(1));
    assert!(mmio_access(APIC_GPA + 0x300, true, (6 << 8) | 0x08).is_some());
    assert_eq!(take_ap_sipi(1), Some(0x08));
    assert!(take_ap_sipi(1).is_none());

    // INIT de-assert is ignored. INIT and SIPI to vCPU 0 are ignored.
    assert!(mmio_access(APIC_GPA + 0x300, true, (5 << 8) | (1 << 15)).is_some());
    assert!(!take_ap_init(1));
    assert!(mmio_access(APIC_GPA + 0x310, true, 0).is_some());
    assert!(mmio_access(APIC_GPA + 0x300, true, (5 << 8) | (1 << 14)).is_some());
    assert!(!take_ap_init(0));
    assert!(mmio_access(APIC_GPA + 0x300, true, (6 << 8) | 0x09).is_some());
    assert!(take_ap_sipi(0).is_none());

    // NMI latches on the target.
    assert!(mmio_access(APIC_GPA + 0x310, true, 1 << 24).is_some());
    assert!(mmio_access(APIC_GPA + 0x300, true, (4 << 8) | (1 << 14)).is_some());
    assert!(crate::guest::slot::with_vcpu(slot, 1, nmi_pending));
    assert!(crate::guest::slot::with_vcpu(slot, 1, take_nmi));
    assert!(!crate::guest::slot::with_vcpu(slot, 1, nmi_pending));

    // reset under vCPU 1 gives ID 1 << 24.
    crate::guest::slot::with_vcpu(slot, 1, reset);
    let id = crate::guest::slot::with_vcpu(slot, 1, || {
        mmio_access(APIC_GPA + 0x20, false, 0).unwrap().unwrap()
    });
    assert_eq!(id, 1 << 24);

    // With one vCPU a remote fixed IPI does nothing and LDR reads 0.
    crate::guest::slot::set_vcpus(1);
    reset();
    assert!(mmio_access(APIC_GPA + 0xD0, true, 0xFF00_0000).is_some());
    assert_eq!(mmio_access(APIC_GPA + 0xD0, false, 0).unwrap().unwrap(), 0);
    assert!(mmio_access(APIC_GPA + 0x310, true, 1 << 24).is_some());
    assert!(mmio_access(APIC_GPA + 0x300, true, (1 << 14) | 0x33).is_some());
    assert!(take_self_ipi().is_none());

    crate::guest::slot::set_vcpus(1);
    crate::guest::slot::set_vcpu_up(slot, 1, false);
    reset();
}

#[test]
fn ap_request_pending_reads_the_latches_and_leaves_them() {
    let _guard = lock();
    let slot = crate::guest::slot::current();
    crate::guest::slot::set_vcpus(2);
    crate::guest::slot::set_vcpu_up(slot, 1, true);
    reset();
    crate::guest::slot::with_vcpu(slot, 1, reset);
    assert!(!ap_request_pending());
    assert!(mmio_access(APIC_GPA + 0x310, true, 1 << 24).is_some());
    assert!(mmio_access(APIC_GPA + 0x300, true, (5 << 8) | (1 << 14) | (1 << 15)).is_some());
    assert!(ap_request_pending());
    assert!(ap_request_pending(), "a second read still sees INIT");
    assert!(take_ap_init(1));
    assert!(!ap_request_pending());
    assert!(mmio_access(APIC_GPA + 0x300, true, (6 << 8) | 0x08).is_some());
    assert!(ap_request_pending());
    assert_eq!(take_ap_sipi(1), Some(0x08));
    assert!(!ap_request_pending());
    crate::guest::slot::set_vcpus(1);
    crate::guest::slot::set_vcpu_up(slot, 1, false);
    reset();
}

#[test]
fn pause_shift_moves_armed_deadlines_and_leaves_zero() {
    let _guard = lock();
    assert_eq!(shift_deadline(0, 50), 0);
    assert_eq!(shift_deadline(100, 50), 150);
    assert_eq!(shift_deadline(u64::MAX - 3, 10), 6);
    reset();
    TIMER_DEADLINE_TSC.store(1_000, Ordering::Release);
    unsafe {
        *TIMER_START_TSC.p() = 900;
        *TIMER_RELA_TSC.p() = 0;
    }
    shift_timers_for_pause(crate::guest::slot::current(), 25);
    assert_eq!(TIMER_DEADLINE_TSC.load(Ordering::Acquire), 1_025);
    unsafe {
        assert_eq!(*TIMER_START_TSC.p(), 925);
        assert_eq!(*TIMER_RELA_TSC.p(), 0);
    }
    reset();
}

#[test]
fn icr_high_write_reads_back() {
    let _guard = lock();
    reset();
    assert!(mmio_access(APIC_GPA + 0x310, true, 0x0100_0000).is_some());
    assert_eq!(
        mmio_access(APIC_GPA + 0x310, false, 0).unwrap().unwrap(),
        0x0100_0000
    );
    reset();
    assert_eq!(mmio_access(APIC_GPA + 0x310, false, 0).unwrap().unwrap(), 0);
}

#[test]
fn diag_snap_vcpu_reports_tpr_isr_irr_ldr_dfr_per_vcpu() {
    let _guard = lock();
    let slot = crate::guest::slot::current();
    crate::guest::slot::set_current_vcpu(0);
    crate::guest::slot::set_vcpus(2);
    crate::guest::slot::set_vcpu_up(slot, 1, true);
    reset();
    crate::guest::slot::with_vcpu(slot, 1, reset);
    reset_ipi_ring();

    assert!(mmio_access(APIC_GPA + 0x80, true, 0xC0).is_some());
    assert!(mmio_access(APIC_GPA + 0xD0, true, 0x0100_0000).is_some());
    assert!(mmio_access(APIC_GPA + 0xE0, true, 0xFFFF_FFFF).is_some());
    crate::guest::slot::with_vcpu(slot, 1, || {
        assert!(mmio_access(APIC_GPA + 0x80, true, 0x20).is_some());
        assert!(mmio_access(APIC_GPA + 0xD0, true, 0x0200_0000).is_some());
        assert!(mmio_access(APIC_GPA + 0xE0, true, 0x0FFF_FFFF).is_some());
    });

    // Fixed IPI 0 → 1 leaves IRR 0x30 on vCPU 1 only.
    assert!(mmio_access(APIC_GPA + 0x310, true, 1 << 24).is_some());
    assert!(mmio_access(APIC_GPA + 0x300, true, (1 << 14) | 0x30).is_some());
    let taken = crate::guest::slot::with_vcpu(slot, 1, take_deliverable_vector);
    assert_eq!(taken, Some(0x30));

    let d0 = diag_snap_vcpu(slot, 0);
    let d1 = diag_snap_vcpu(slot, 1);
    assert_eq!(d0.tpr, 0xC0);
    assert_eq!(d1.tpr, 0x20);
    assert_eq!(d0.ldr, 0x0100_0000);
    assert_eq!(d1.ldr, 0x0200_0000);
    assert_eq!(d0.dfr, 0xFFFF_FFFF);
    assert_eq!(d1.dfr, 0x0FFF_FFFF);
    assert_eq!(d0.isr_hi, 0);
    assert_eq!(d1.isr_hi, 0x30);
    assert_eq!(d0.irr_hi, 0);
    assert_eq!(d1.irr_hi, 0);

    crate::guest::slot::set_vcpus(1);
    crate::guest::slot::set_vcpu_up(slot, 1, false);
    crate::guest::slot::set_current_vcpu(0);
    reset();
}

#[test]
fn windows_ipi_ring_wraps_and_resets_linux_stays_quiet() {
    let _guard = lock();
    let slot = crate::guest::slot::current();
    crate::guest::slot::set_current_vcpu(0);
    crate::guest::slot::set_vcpus(2);
    crate::guest::slot::set_vcpu_up(slot, 1, true);
    reset();
    crate::guest::slot::with_vcpu(slot, 1, reset);
    crate::devices::guest_hyperv::reset();
    reset_ipi_ring();

    assert!(mmio_access(APIC_GPA + 0x310, true, 1 << 24).is_some());
    assert!(mmio_access(APIC_GPA + 0x300, true, (1 << 14) | 0x40).is_some());
    let (_linux, linux_n) = ipi_ring_snap();
    assert_eq!(linux_n, 0, "Linux must not record IPIs");

    crate::devices::guest_hyperv::enable();
    reset_ipi_ring();
    for vec in 0x50u32..0x5A {
        assert!(mmio_access(APIC_GPA + 0x310, true, 1 << 24).is_some());
        assert!(mmio_access(APIC_GPA + 0x300, true, (1 << 14) | vec).is_some());
    }
    let (ring, n) = ipi_ring_snap();
    assert_eq!(n, 10);
    assert_eq!(ring[0].2 & 0xFF, 0x52, "oldest kept IPI after wrap");
    assert_eq!(ring[7].2 & 0xFF, 0x59, "newest IPI");
    assert_eq!(ring[7].3 & 0b10, 0b10, "dest_mask includes vCPU 1");
    reset_ipi_ring();
    let (_cleared, cleared_n) = ipi_ring_snap();
    assert_eq!(cleared_n, 0);

    crate::devices::guest_hyperv::reset();
    crate::guest::slot::set_vcpus(1);
    crate::guest::slot::set_vcpu_up(slot, 1, false);
    reset();
}

#[test]
fn remote_lapic_writes_go_through_one_seam() {
    let src = include_str!("lapic_virt.rs");
    assert_eq!(src.matches("irr_or(s, v, vector)").count(), 1);
    assert_eq!(src.matches("SELF_IPI_MASK.p_at(").count(), 1);
    let irq = include_str!("guest_irq.rs");
    let msix = include_str!("guest_msix.rs");
    assert!(
        !irq.contains(".p_at("),
        "IOAPIC must not write a LAPIC bank"
    );
    assert!(
        !msix.contains(".p_at("),
        "MSI-X must not write a LAPIC bank"
    );
}

#[test]
fn b13d19_tpr_shadow_page_and_blocked_threshold() {
    let _guard = lock();
    reset();
    let s = crate::guest::slot::current();
    let v = crate::guest::slot::current_vcpu();
    let page = vapic_page_phys(s, v);
    assert_ne!(page, 0);
    assert_eq!(page & 0xFFF, 0);
    set_tpr_shadow(s, v, true);
    assert!(tpr_shadow_active());
    set_tpr(0x2A);
    assert_eq!(tpr(), 0x2A);
    // SAFETY: test reads the Virtual-APIC TPR word.
    let shadow = unsafe { core::ptr::read_volatile((page + 0x80) as *const u32) };
    assert_eq!(shadow & 0xFF, 0x2A);

    reset();
    set_tpr_shadow(s, v, true);
    assert_eq!(blocked_irr_tpr_threshold(), 0, "idle");
    latch_irr(0x40);
    set_tpr(0);
    assert_eq!(blocked_irr_tpr_threshold(), 0, "unblocked");
    set_tpr(0x40);
    let blocked = blocked_irr_tpr_threshold();
    assert_eq!(blocked, 4);
    assert!(blocked <= (tpr() >> 4) & 0xF);
    latch_irr(0x50);
    set_tpr(0x50);
    let blocked = blocked_irr_tpr_threshold();
    assert_eq!(blocked, 5, "highest IRR");
    assert!(blocked <= (tpr() >> 4) & 0xF);
    assert!(blocked_irr_tpr_threshold() <= (tpr() >> 4) & 0xF);

    set_tpr_shadow(s, v, false);
    reset();

    set_tpr_shadow(s, v, true);
    set_tpr(0x10);
    // SAFETY: simulate hardware MOV CR8 writing the Virtual-APIC TPR word.
    unsafe {
        core::ptr::write_volatile((page + 0x80) as *mut u32, 0x70);
    }
    assert_eq!(diag_snap_vcpu(s, v).tpr, 0x70);
    set_tpr_shadow(s, v, false);
    reset();
}

#[test]
fn latch_irr_msi_wakes_parked_vcpu0_when_uniprocessor() {
    let _guard = lock();
    use crate::guest::slot;
    slot::set_current(0);
    slot::set_current_vcpu(0);
    slot::set_vcpus(1);
    let _ = slot::take_wake_vcpu(0, 0);
    latch_irr_msi(0xFEE0_0000, 0x40);
    assert!(
        slot::wake_vcpu_pending(0, 0),
        "uniprocessor MSI-X must wake a parked vCPU 0"
    );
    let _ = slot::take_wake_vcpu(0, 0);
    reset();
}

#[test]
fn apicv_virt_apic_is_irr_isr_tpr_source() {
    let _guard = lock();
    reset();
    let s = crate::guest::slot::current();
    let v = crate::guest::slot::current_vcpu();
    set_apicv(s, v, true);
    assert!(apicv_active());
    assert_eq!(vapic_read_reg(0x20), (v as u32) << 24);
    assert_eq!(vapic_read_reg(0x30), XAPIC_VERSION);

    latch_irr(0x40);
    latch_irr(0x51);
    assert_eq!(highest_irr_vec(), Some(0x51));
    assert!(has_irr_vec(0x40));
    let irr2 = vapic_read_reg(0x220);
    assert_ne!(irr2 & (1u32 << (0x40 - 64)), 0);
    assert_ne!(irr2 & (1u32 << (0x51 - 64)), 0);

    set_tpr(0x20);
    assert_eq!(tpr(), 0x20);
    assert_eq!(vapic_read_reg(0x80) & 0xFF, 0x20);

    vapic_write_reg(0xD0, 0x0100_0000);
    handle_apicv_write(0xD0, 0x0100_0000);
    assert_eq!(vapic_read_reg(0xD0), 0x0100_0000);
    vapic_write_reg(0xE0, 0x0000_0000);
    handle_apicv_write(0xE0, 0x0000_0000);
    assert_eq!(vapic_read_reg(0xE0), 0x0FFF_FFFF);
    vapic_write_reg(0xF0, 0x1FF);
    handle_apicv_write(0xF0, 0x1FF);
    assert_eq!(vapic_read_reg(0xF0) & 0x1FF, 0x1FF);
    vapic_write_reg(0x320, 0x0001_00EF);
    handle_apicv_write(0x320, 0x0001_00EF);
    assert_eq!(vapic_read_reg(0x320), 0x0001_00EF);
    vapic_write_reg(0x3E0, 0b0011);
    handle_apicv_write(0x3E0, 0b0011);
    assert_eq!(vapic_read_reg(0x3E0) & 0b1011, 0b0011);
    vapic_write_reg(0x380, 0x20);
    handle_apicv_write(0x380, 0x20);
    assert_eq!(vapic_read_reg(0x380), 0x20);
    vapic_write_reg(0x310, 0);
    handle_apicv_write(0x310, 0);
    vapic_write_reg(0x300, 0x0000_4030 | (1 << 12));
    handle_apicv_write(0x300, 0x0000_4030);
    assert_eq!(vapic_read_reg(0x300) & (1 << 12), 0);

    let mut tmr = [0u64; 4];
    tmr[0x51 / 64] = 1u64 << (0x51 % 64);
    vapic_sync_tmr(s, v, tmr);
    assert_ne!(vapic_read_reg(0x1A0) & (1u32 << (0x51 - 64)), 0);

    // Hardware EOI of a level vector: ISR already clear, handler notifies IOAPIC.
    vapic_write_reg(0x100 + ((0x51 / 32) * 0x10), 0);
    handle_apicv_eoi_induced(0x51);

    set_apicv(s, v, false);
    reset();
}

#[test]
fn apicv_seed_keeps_live_tpr_ppr_and_drains_irr() {
    let _guard = lock();
    reset();
    let s = crate::guest::slot::current();
    let v = crate::guest::slot::current_vcpu();
    set_tpr_shadow(s, v, true);
    set_tpr(0x40);
    latch_irr(0x51);
    latch_irr(0x62);
    set_apicv(s, v, true);
    assert_eq!(vapic_read_reg(0x80) & 0xFF, 0x40);
    assert_eq!(vapic_read_reg(0xA0) & 0xFF, 0x40, "PPR follows live TPR shadow");
    assert!(has_irr_vec(0x51));
    assert!(has_irr_vec(0x62));
    assert_eq!(highest_irr_vec(), Some(0x62));
    assert_eq!(guest_intr_status_seed(s, v) & 0xFF, 0x62);
    set_apicv(s, v, false);
    set_tpr_shadow(s, v, false);
    reset();
}

#[test]
fn apicv_write_reg_does_not_nonatomic_store_irr() {
    let _guard = lock();
    reset();
    let s = crate::guest::slot::current();
    let v = crate::guest::slot::current_vcpu();
    set_apicv(s, v, true);
    latch_irr(0x51);
    let before = vapic_read_reg(0x220);
    assert_ne!(before & (1u32 << (0x51 - 64)), 0);
    assert!(mmio_access(APIC_GPA + 0x200, true, 0).is_some());
    assert_eq!(vapic_read_reg(0x220), before);
    assert!(has_irr_vec(0x51));
    set_apicv(s, v, false);
    reset();
}

#[test]
fn apicv_tpr_and_eoi_recompute_ppr() {
    let _guard = lock();
    reset();
    let s = crate::guest::slot::current();
    let v = crate::guest::slot::current_vcpu();
    set_apicv(s, v, true);
    // ISR 0x51 is class 0x50. TPR 0x20 is class 0x20, so PPR is the ISR class.
    // ISR word for vectors 64..=95 is at 0x120.
    vapic_write_reg(0x120, 1u32 << (0x51 % 32));
    set_tpr(0x20);
    assert_eq!(vapic_read_reg(0xA0) & 0xFF, 0x50, "ISR class > TPR class");
    // TPR class 0x60 >= ISR class 0x50, so PPR is the full TPR.
    set_tpr(0x60);
    assert_eq!(vapic_read_reg(0xA0) & 0xFF, 0x60, "TPR class >= ISR class");
    // A second in-service vector of class 0x40. EOI of 0x51 leaves 0x41.
    vapic_write_reg(0x120, vapic_read_reg(0x120) | (1u32 << (0x41 % 32)));
    set_tpr(0x20);
    assert_eq!(vapic_read_reg(0xA0) & 0xFF, 0x50);
    assert!(mmio_access(APIC_GPA + 0xB0, true, 0).is_some());
    assert_eq!(
        vapic_read_reg(0x120) & (1u32 << (0x51 % 32)),
        0,
        "EOI clears the highest ISR bit"
    );
    assert_eq!(
        vapic_read_reg(0xA0) & 0xFF,
        0x40,
        "EOI recomputes PPR from the remaining ISR class"
    );
    set_tpr(0x50);
    assert!(mmio_access(APIC_GPA + 0xB0, true, 0).is_some());
    assert_eq!(
        vapic_read_reg(0xA0) & 0xFF,
        0x50,
        "empty ISR leaves PPR equal to TPR"
    );
    set_apicv(s, v, false);
    reset();
}

#[test]
fn apicv_seed_zeroes_stale_page_and_seeds_cur_count() {
    let _guard = lock();
    reset();
    let s = crate::guest::slot::current();
    let v = crate::guest::slot::current_vcpu();
    assert!(wrmsr(0x80F, 0x1FF).is_some());
    assert!(wrmsr(0x83E, 0x3).is_some());
    assert!(wrmsr(0x832, (LVT_MASKED | 0xEF) as u64).is_some());
    assert!(wrmsr(0x838, 0x0FFF_FFFF).is_some());
    let page = vapic_page_phys(s, v);
    assert_ne!(page, 0);
    // SAFETY: poison reserved/stale offsets on this vCPU's Virtual-APIC page.
    unsafe {
        core::ptr::write_volatile((page + 0x300) as *mut u32, 0x0000_4030);
        core::ptr::write_volatile((page + 0x390) as *mut u32, 0xA5A5_A5A5);
    }
    assert!(!apicv_active(), "seed runs before APICV_ON is published");
    set_apicv(s, v, true);
    assert_eq!(vapic_read_reg(0x300), 0, "stale ICR_LOW is wiped");
    let cur = vapic_read_reg(0x390);
    assert_ne!(
        cur, 0xA5A5_A5A5,
        "CUR_COUNT is seeded while APICV_ON is still false"
    );
    assert_ne!(cur, 0, "running timer seeds a live CUR_COUNT");
    set_apicv(s, v, false);
    reset();
}

#[test]
fn apicv_write_restores_read_only_apic_id() {
    let _guard = lock();
    reset();
    let s = crate::guest::slot::current();
    let v = crate::guest::slot::current_vcpu();
    set_apicv(s, v, true);
    let id = vapic_read_reg(0x20);
    assert_eq!(id, (v as u32) << 24);
    vapic_write_reg(0x20, 0xAB00_0000);
    handle_apicv_write(0x20, 0xAB00_0000);
    assert_eq!(
        vapic_read_reg(0x20),
        id,
        "REG_ID stays the architectural APIC ID"
    );
    set_apicv(s, v, false);
    reset();
}

#[test]
fn apicv_icr_low_uses_zero_exit_vapic_icr_high_for_init_sipi() {
    let _guard = lock();
    let slot = crate::guest::slot::current();
    crate::guest::slot::set_current_vcpu(0);
    crate::guest::slot::set_vcpus(2);
    crate::guest::slot::set_vcpu_up(slot, 1, true);
    reset();
    crate::guest::slot::with_vcpu(slot, 1, reset);
    set_apicv(slot, 0, true);
    set_apicv(slot, 1, true);
    crate::guest::slot::set_vcpu_up(slot, 1, true);

    // Skylake-SP virtualizes ICR_HIGH with no VM-exit. Hardware stores the
    // destination in VIRT_APIC; the software copy stays 0.
    vapic_write_reg(0x310, 0x0100_0000);
    handle_apicv_write(0x300, 0x0000_4500);
    assert!(
        take_ap_init(1),
        "INIT must target APIC ID 1 from VIRT_APIC ICR_HIGH"
    );

    vapic_write_reg(0x310, 0x0100_0000);
    handle_apicv_write(0x300, 0x0000_4610);
    assert_eq!(take_ap_sipi(1), Some(0x10), "SIPI must target APIC ID 1");

    vapic_write_reg(0x310, 0x0100_0000);
    handle_apicv_write(0x300, 0x0000_402F);
    assert!(
        crate::guest::slot::with_vcpu(slot, 1, || has_irr_vec(0x2F)),
        "fixed IPI must land in vCPU 1 VIRT_APIC IRR"
    );
    assert!(
        !has_irr_vec(0x2F),
        "fixed IPI to APIC ID 1 must not land on vCPU 0"
    );

    set_apicv(slot, 0, false);
    set_apicv(slot, 1, false);
    crate::guest::slot::set_vcpus(1);
    crate::guest::slot::set_vcpu_up(slot, 1, false);
    crate::guest::slot::set_current_vcpu(0);
    reset();
}

#[test]
fn p2b_cluster_ipi_and_apicv_icr_high_mirror() {
    let _guard = lock();
    reset();
    let slot = crate::guest::slot::current();
    crate::guest::slot::set_current(slot);
    crate::guest::slot::set_current_vcpu(0);
    crate::guest::slot::set_vcpus(2);
    crate::guest::slot::set_vcpu_up(slot, 0, true);
    crate::guest::slot::set_vcpu_up(slot, 1, true);
    let _ = crate::guest::slot::take_wake_vcpu(slot, 0);
    let _ = crate::guest::slot::take_wake_vcpu(slot, 1);

    send_cluster_ipi(0b11, 0x40);
    assert!(has_irr_vec(0x40), "self IPI lands on the sender");
    assert!(crate::guest::slot::wake_vcpu_pending(slot, 0));
    assert!(
        crate::guest::slot::with_vcpu(slot, 1, || has_irr_vec(0x40)),
        "cluster IPI lands on the remote vCPU"
    );
    assert!(crate::guest::slot::wake_vcpu_pending(slot, 1));

    send_cluster_ipi(0b11, crate::arch::host_smp::KICK_VECTOR);
    assert!(!has_irr_vec(crate::arch::host_smp::KICK_VECTOR));
    assert!(!crate::guest::slot::with_vcpu(slot, 1, || {
        has_irr_vec(crate::arch::host_smp::KICK_VECTOR)
    }));

    set_apicv(slot, 0, true);
    assert!(mmio_access(APIC_GPA + 0x310, true, 0x0200_0000).is_some());
    assert_eq!(vapic_read_reg(0x310), 0x0200_0000);
    set_apicv(slot, 0, false);

    crate::guest::slot::set_vcpus(1);
    crate::guest::slot::set_vcpu_up(slot, 1, false);
    crate::guest::slot::set_current_vcpu(0);
    reset();
}
