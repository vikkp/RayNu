//! Host parity: live Proven Core constants and transitions against the
//! contract proved in `core_model/`. This binary is `cargo test` only.
//! It is not linked into `r640-hypervisor.efi`.

use r640_hypervisor::audit::integrity::{
    AuditEvent, AuditRing, Milestone, AUDIT_GENESIS_HASH, AUDIT_RING_CAP,
};
use r640_hypervisor::memory::frame_allocator::{AllocError, FrameAllocator, PhysFrame};
use r640_hypervisor::sched::msr_firewall::{
    check_msr, classify_msr, shadow_read, shadow_write, vmx_hidden, FirewallDecision, MsrAccess,
    MsrAction, MSR_APIC_BASE, MSR_BIOS_SIGN_ID, MSR_CSTAR, MSR_EFER, MSR_FEATURE_CONTROL,
    MSR_FS_BASE, MSR_GS_BASE, MSR_KERNEL_GS_BASE, MSR_LSTAR, MSR_MISC_ENABLE, MSR_MTRRCAP,
    MSR_MTRR_DEF_TYPE, MSR_PAT, MSR_PRED_CMD, MSR_SFMASK, MSR_SPEC_CTRL, MSR_STAR, MSR_SYSENTER_CS,
    MSR_SYSENTER_EIP, MSR_SYSENTER_ESP, MSR_TSC, MSR_TSC_AUX, MSR_VMX_BASIC, MSR_VMX_VMFUNC,
};
use r640_hypervisor::vmx::lifecycle::{VmxError, VmxLifecycle, VmxState};

const MODEL: &str = concat!(
    include_str!("../core_model/src/lib.rs"),
    include_str!("../core_model/src/lifecycle.rs"),
    include_str!("../core_model/src/msr.rs"),
    include_str!("../core_model/src/audit.rs"),
    include_str!("../core_model/src/frame.rs"),
    include_str!("../core_model/src/vmcs.rs"),
    include_str!("../core_model/src/vcpu.rs"),
    include_str!("../core_model/src/interrupt.rs"),
    include_str!("../core_model/src/ipi.rs"),
    include_str!("../core_model/src/hypercall.rs"),
    include_str!("../core_model/src/ept.rs"),
);

fn model_has(snippet: &str) {
    assert!(
        MODEL.contains(snippet),
        "core_model dropped the live contract fragment: {snippet}"
    );
}

#[test]
fn constants_match_the_proved_model() {
    assert_eq!(AUDIT_GENESIS_HASH, 0x5241_594E_552D_5630);
    assert_eq!(AUDIT_RING_CAP, 256);
    assert_eq!(MSR_APIC_BASE, 0x1B);
    assert_eq!(MSR_FEATURE_CONTROL, 0x3A);
    assert_eq!(MSR_SPEC_CTRL, 0x48);
    assert_eq!(MSR_VMX_BASIC, 0x480);
    assert_eq!(MSR_VMX_VMFUNC, 0x491);
    model_has("AUDIT_GENESIS_HASH: u64 = 0x5241_594E_552D_5630");
    model_has("AUDIT_RING_CAP: usize = 256");
    model_has("MSR_APIC_BASE: u32 = 0x1B");
    model_has("MSR_FEATURE_CONTROL: u32 = 0x3A");
    model_has("MSR_SPEC_CTRL: u32 = 0x48");
    model_has("MSR_VMX_BASIC: u32 = 0x480");
    model_has("MSR_VMX_VMFUNC: u32 = 0x491");
    model_has("CPUID_ECX_VMX: u32 = 1u32 << 5");
    model_has("TAMPER_XOR: u64 = 0xDEAD_BEEF_CAFE_BABE");
}

#[test]
fn vmx_transitions_match_the_host_state_machine() {
    let mut life = VmxLifecycle::new();
    assert_eq!(life.state(), VmxState::Off);
    assert_eq!(life.disable(), Err(VmxError::InvalidState));
    assert_eq!(life.state(), VmxState::Off);
    life.enable(0x1000).unwrap();
    assert_eq!(life.state(), VmxState::Root);
    assert_eq!(life.enable(0x1000), Err(VmxError::InvalidState));
    assert_eq!(life.state(), VmxState::Root);
    life.disable().unwrap();
    assert_eq!(life.state(), VmxState::Off);
    model_has("theorem_vmx_off_to_root");
    model_has("theorem_vmx_double_enable_invalid");
    model_has("theorem_vmx_disable_when_off_invalid");
}

#[test]
fn msr_block_and_shadow_isolation_match() {
    for index in MSR_VMX_BASIC..=MSR_VMX_VMFUNC {
        assert_eq!(
            classify_msr(index, MsrAccess::Read),
            MsrAction::InjectGp,
            "VMX MSR 0x{index:x} read"
        );
        assert_eq!(
            classify_msr(index, MsrAccess::Write),
            MsrAction::InjectGp,
            "VMX MSR 0x{index:x} write"
        );
        assert_eq!(check_msr(index, MsrAccess::Read), FirewallDecision::Block);
    }
    assert_eq!(
        classify_msr(MSR_FEATURE_CONTROL, MsrAccess::Write),
        MsrAction::InjectGp
    );
    assert_eq!(
        check_msr(MSR_FEATURE_CONTROL, MsrAccess::Read),
        FirewallDecision::Block
    );
    assert_eq!(classify_msr(MSR_SPEC_CTRL, MsrAccess::Read), MsrAction::Shadow);
    assert_eq!(classify_msr(MSR_SPEC_CTRL, MsrAccess::Write), MsrAction::Shadow);
    assert_eq!(classify_msr(MSR_APIC_BASE, MsrAccess::Read), MsrAction::Shadow);
    assert_eq!(classify_msr(MSR_APIC_BASE, MsrAccess::Write), MsrAction::Shadow);
    assert_eq!(
        classify_msr(MSR_TSC, MsrAccess::Read),
        MsrAction::HostPassthrough
    );
    assert_eq!(classify_msr(MSR_TSC, MsrAccess::Write), MsrAction::IgnoreWrite);
    for (index, action) in [
        (MSR_EFER, MsrAction::VmcsEfer),
        (MSR_PAT, MsrAction::VmcsPat),
        (MSR_SYSENTER_CS, MsrAction::VmcsSysenterCs),
        (MSR_SYSENTER_ESP, MsrAction::VmcsSysenterEsp),
        (MSR_SYSENTER_EIP, MsrAction::VmcsSysenterEip),
        (MSR_FS_BASE, MsrAction::VmcsFsBase),
        (MSR_GS_BASE, MsrAction::VmcsGsBase),
        (MSR_STAR, MsrAction::HostPassthrough),
        (MSR_LSTAR, MsrAction::HostPassthrough),
        (MSR_CSTAR, MsrAction::HostPassthrough),
        (MSR_SFMASK, MsrAction::HostPassthrough),
        (MSR_KERNEL_GS_BASE, MsrAction::HostPassthrough),
        (MSR_TSC_AUX, MsrAction::HostPassthrough),
    ] {
        assert_eq!(classify_msr(index, MsrAccess::Read), action, "0x{index:x} read");
        assert_eq!(
            classify_msr(index, MsrAccess::Write),
            action,
            "0x{index:x} write"
        );
    }
    assert_eq!(
        classify_msr(MSR_PRED_CMD, MsrAccess::Read),
        MsrAction::ReadZero
    );
    assert_eq!(
        classify_msr(MSR_PRED_CMD, MsrAccess::Write),
        MsrAction::IgnoreWrite
    );
    for index in [
        MSR_BIOS_SIGN_ID,
        MSR_MTRRCAP,
        MSR_MISC_ENABLE,
        MSR_MTRR_DEF_TYPE,
    ] {
        assert_eq!(
            classify_msr(index, MsrAccess::Read),
            MsrAction::HostPassthrough,
            "0x{index:x} read"
        );
        assert_eq!(
            classify_msr(index, MsrAccess::Write),
            MsrAction::IgnoreWrite,
            "0x{index:x} write"
        );
    }
    assert_eq!(
        classify_msr(0xDEAD_BEEF, MsrAccess::Read),
        MsrAction::ReadZero
    );
    assert_eq!(
        classify_msr(0xDEAD_BEEF, MsrAccess::Write),
        MsrAction::IgnoreWrite
    );

    let spec = 0x1111_2222_3333_4444u64;
    let apic = 0xFEE0_0000u64 | (1 << 8);
    shadow_write(MSR_SPEC_CTRL, spec);
    shadow_write(MSR_APIC_BASE, apic);
    assert_eq!(shadow_read(MSR_SPEC_CTRL), spec);
    assert_eq!(shadow_read(MSR_APIC_BASE), apic);
    shadow_write(0x10, 0xFFFF);
    assert_eq!(shadow_read(MSR_SPEC_CTRL), spec);
    assert_eq!(shadow_read(MSR_APIC_BASE), apic);
    assert_eq!(shadow_read(0x10), 0);

    let regs = r640_hypervisor::sched::msr_firewall::filter_cpuid(1, 0);
    assert!(vmx_hidden(&regs));
    assert_eq!(regs.ecx & (1 << 5), 0);
    let leaf7 = r640_hypervisor::sched::msr_firewall::filter_cpuid(7, 0);
    assert_eq!(leaf7.ecx & (1 << 16), 0, "LA57");
    assert_eq!(leaf7.ecx & (1 << 5), 0, "WAITPKG");
    assert_eq!(leaf7.ebx & (1 << 23), 0, "CLFLUSHOPT");
    assert_eq!(leaf7.ebx & (1 << 24), 0, "CLWB");
    model_has("theorem_vmx_msr_blocked");
    model_has("theorem_leaf1_hides_vmx");
    model_has("theorem_leaf7_hides_features");
    model_has("theorem_shadow_write_isolates");
    model_has("lemma_prefix_ok_append");
    model_has("lemma_card_ge_one");
}

#[test]
fn audit_chain_matches_genesis_cap_and_tamper() {
    let ring = AuditRing::new();
    assert_eq!(ring.len(), 0);
    assert_eq!(ring.tip_hash(), AUDIT_GENESIS_HASH);
    assert!(ring.verify_chain());

    let mut ring = AuditRing::new();
    ring.append(AuditEvent::BootStarted {
        milestone: Milestone::M0,
    })
    .unwrap();
    assert_eq!(ring.len(), 1);
    assert!(ring.verify_chain());
    assert_ne!(ring.tip_hash(), AUDIT_GENESIS_HASH);
    assert!(ring.tamper_hash_at(0));
    assert!(!ring.verify_chain());

    let mut full = AuditRing::new();
    for _ in 0..AUDIT_RING_CAP {
        full.append(AuditEvent::BootStarted {
            milestone: Milestone::M0,
        })
        .unwrap();
    }
    assert!(full.verify_chain());
    assert_eq!(full.len(), AUDIT_RING_CAP);
    assert!(full
        .append(AuditEvent::BootStarted {
            milestone: Milestone::M0,
        })
        .is_err());
    assert_eq!(full.len(), AUDIT_RING_CAP);
    assert!(full.verify_chain());
    model_has("theorem_audit_empty_genesis");
    model_has("theorem_audit_append_preserves_chain");
    model_has("theorem_audit_tamper_breaks_chain");
}

#[test]
fn frame_allocator_edges_match_the_bitmap_contract() {
    let mut words = [0u64; 4];
    let mut alloc = unsafe { FrameAllocator::new(0x2000, 16, words.as_mut_ptr() as u64).unwrap() };
    assert_eq!(alloc.allocated_count(), 0);
    assert!(alloc.allocate_contiguous_aligned(0, 1).is_none());
    assert!(alloc.allocate_contiguous_aligned(2, 0).is_none());
    assert!(alloc.allocate_contiguous_aligned(2, 3).is_none());
    assert_eq!(alloc.allocated_count(), 0);

    let frame = alloc.allocate_contiguous_aligned(4, 2).unwrap();
    assert_eq!(frame.0 & 1, 0, "align_pages 2 requires an even frame number");
    assert_eq!(alloc.allocated_count(), 4);
    for i in 0..4 {
        assert!(alloc.is_allocated(PhysFrame(frame.0 + i)));
    }
    let other = alloc.allocate_frame().unwrap();
    assert_ne!(other, frame);
    assert_eq!(alloc.allocated_count(), 5);

    alloc.free_frame(other).unwrap();
    assert_eq!(alloc.free_frame(other), Err(AllocError::DoubleFree));
    assert_eq!(alloc.free_frame(PhysFrame(0)), Err(AllocError::InvalidFrame));
    assert_eq!(alloc.allocated_count(), 4);
    model_has("theorem_alloc_count_eq_bitmap");
    model_has("theorem_alloc_aligned_run");
    model_has("theorem_alloc_double_free");
}

#[test]
fn vmcs_bind_and_live_table_match() {
    use r640_hypervisor::vmx::vmcs::{
        live_bind, live_drop_slot, live_is_launched, live_on_launch, live_on_vmclear,
        live_set_host_rsp, VmcsError, VmcsRegion,
    };
    // `reset_live_for_test` is `#[cfg(test)]` on the library, so this
    // integration crate cannot call it. `vmx/vmcs_test.rs` calls it.

    assert!(matches!(
        VmcsRegion::bind(0, 1, 1, 1),
        Err(VmcsError::Misaligned)
    ));
    assert!(matches!(
        VmcsRegion::bind(0x1001, 1, 1, 1),
        Err(VmcsError::Misaligned)
    ));
    assert!(matches!(
        VmcsRegion::bind(0x1000, 0, 1, 1),
        Err(VmcsError::BadRevision)
    ));
    assert!(matches!(
        VmcsRegion::bind(0x1000, 1 << 31, 1, 1),
        Err(VmcsError::BadRevision)
    ));
    assert!(matches!(
        VmcsRegion::bind(0x1000, 1, 0, 1),
        Err(VmcsError::BadHost)
    ));
    assert!(matches!(
        VmcsRegion::bind(0x1000, 1, 1, 0),
        Err(VmcsError::BadHost)
    ));
    let mut region = VmcsRegion::bind(0x1000, 1, 0x10, 0x20).unwrap();
    assert!(!region.is_launched());
    region.mark_launched();
    assert!(region.is_launched());
    region.clear_launched();
    assert!(!region.is_launched());

    assert_eq!(live_bind(4, 0, 0x2000, 1, 1, 1), Err(VmcsError::BadIndex));
    assert_eq!(live_bind(0, 0, 0, 1, 1, 1), Err(VmcsError::Misaligned));
    live_bind(0, 0, 0x3000, 1, 0x10, 0x20).unwrap();
    assert!(!live_is_launched(0, 0));
    live_on_launch(0, 0).unwrap();
    assert!(live_is_launched(0, 0));
    live_on_vmclear(0, 0);
    assert!(!live_is_launched(0, 0));
    assert_eq!(live_set_host_rsp(0, 0, 0), Err(VmcsError::BadHost));
    live_set_host_rsp(0, 0, 0x40).unwrap();
    live_drop_slot(0);
    assert_eq!(live_on_launch(0, 0), Err(VmcsError::NotBound));
    live_drop_slot(1);
    assert!(!live_is_launched(1, 0));
    model_has("theorem_vmcs_bind_rejects_misaligned");
    model_has("theorem_vmcs_bind_rejects_bad_revision");
    model_has("theorem_vmcs_bind_rejects_bad_host");
    model_has("theorem_vmcs_launch_bit_clears_on_vmclear");
    model_has("theorem_vmcs_drop_slot_keeps_other");
}

#[test]
fn vcpu_transitions_match_release_tear_down() {
    use r640_hypervisor::sched::vcpu::{
        live_enter, live_exit, live_state, live_stop, live_stop_slot, Vcpu, VcpuState,
    };
    // `reset_live_for_test` is `#[cfg(test)]` on the library. `sched/vcpu_test.rs` calls it.

    let mut v = Vcpu::new(7);
    assert_eq!(v.state(), VcpuState::Created);
    assert_eq!(v.tear_down(), Err(()));
    assert_eq!(v.state(), VcpuState::Created);
    v.make_runnable();
    assert_eq!(v.state(), VcpuState::Runnable);
    v.enter_running();
    assert_eq!(v.state(), VcpuState::Running);
    assert_eq!(v.tear_down(), Ok(()));
    assert_eq!(v.state(), VcpuState::TornDown);
    assert_eq!(v.tear_down(), Err(()));
    v.rearm();
    assert_eq!(v.state(), VcpuState::Runnable);
    v.enter_running();
    v.halt();
    assert_eq!(v.state(), VcpuState::Halted);
    assert_eq!(v.tear_down(), Ok(()));

    live_enter(9, 0);
    assert_eq!(live_state(9, 0), None);
    live_enter(2, 0);
    assert_eq!(live_state(2, 0), Some(VcpuState::Running));
    live_exit(2, 0);
    assert_eq!(live_state(2, 0), Some(VcpuState::Halted));
    live_enter(2, 0);
    assert_eq!(live_state(2, 0), Some(VcpuState::Running));
    live_stop(2, 0);
    assert_eq!(live_state(2, 0), Some(VcpuState::TornDown));
    live_enter(2, 1);
    assert_eq!(live_state(2, 1), Some(VcpuState::Running));
    live_stop_slot(2);
    assert_eq!(live_state(2, 0), Some(VcpuState::TornDown));
    assert_eq!(live_state(2, 1), Some(VcpuState::TornDown));
    assert_eq!(live_state(3, 0), None);
    model_has("theorem_vcpu_tear_down_running");
    model_has("theorem_vcpu_tear_down_refused_created");
    model_has("theorem_vcpu_live_enter_created_runs");
    model_has("theorem_vcpu_live_enter_torndown_runs");
    model_has("theorem_vcpu_live_stop_slot");
}

#[test]
fn interrupt_ipi_and_hypercall_match() {
    use r640_hypervisor::arch::host_smp::KICK_VECTOR;
    use r640_hypervisor::sched::hypercall::{dispatch, rax_from_dispatch, vmcall_guest_rax, HypercallError};
    use r640_hypervisor::sched::interrupt::{
        pack_entry_intr_info, prepare_external_inject, validate_vector, InjectError,
        INTR_INFO_VALID, INTR_TYPE_EXTERNAL,
    };
    use r640_hypervisor::sched::ipi::{validate_guest_ipi, validate_ipi_target, IpiError};

    assert_eq!(validate_vector(256), Err(InjectError::InvalidVector));
    assert_eq!(validate_vector(u32::MAX), Err(InjectError::InvalidVector));
    assert_eq!(validate_vector(32), Ok(32));
    assert_eq!(validate_vector(0), Ok(0));
    let word = prepare_external_inject(32).unwrap();
    assert_eq!(word, 32 | INTR_INFO_VALID);
    assert_eq!(word & INTR_INFO_VALID, INTR_INFO_VALID);
    assert_eq!((word >> 8) & 7, INTR_TYPE_EXTERNAL);
    assert_eq!(word & (1 << 11), 0);
    assert_eq!(word & 0xff, 32);
    assert_eq!(word & 0x7fff_f000, 0);
    assert_eq!(prepare_external_inject(255).unwrap() & 0xff, 255);
    assert_eq!(pack_entry_intr_info(32, 0), word);

    assert_eq!(KICK_VECTOR, 0xF2);
    assert_eq!(
        validate_guest_ipi(0, 1, 0, 2, 0x30),
        Err(IpiError::TargetNotOwned)
    );
    assert_eq!(
        validate_ipi_target(0, 1, 0),
        Err(IpiError::TargetNotOwned)
    );
    assert_eq!(
        validate_guest_ipi(0, 0, 0, 2, KICK_VECTOR),
        Err(IpiError::InvalidTarget)
    );
    assert_eq!(
        validate_guest_ipi(0, 0, 2, 2, 0x30),
        Err(IpiError::InvalidTarget)
    );
    assert_eq!(
        validate_ipi_target(0, 0, u32::MAX),
        Err(IpiError::InvalidTarget)
    );
    assert_eq!(validate_guest_ipi(1, 1, 0, 1, 0x40), Ok(()));
    assert_eq!(validate_ipi_target(3, 3, 1), Ok(()));

    assert_eq!(dispatch(0, 0x1234), Ok(0));
    assert_eq!(vmcall_guest_rax(0, 1), (0, None));
    assert_eq!(dispatch(99, 0), Err(HypercallError::UnknownNr));
    assert_eq!(
        vmcall_guest_rax(1, 0),
        (u64::MAX, Some(HypercallError::UnknownNr))
    );
    assert_eq!(rax_from_dispatch(Err(HypercallError::UnknownNr)), u64::MAX);
    assert_eq!(rax_from_dispatch(Ok(0)), 0);
    model_has("theorem_inject_rejects_above_255");
    model_has("theorem_inject_external_encoding");
    model_has("theorem_ipi_cross_slot");
    model_has("theorem_ipi_kick_rejected");
    model_has("theorem_ipi_same_slot_ok");
    model_has("theorem_hypercall_nop");
    model_has("theorem_hypercall_unknown");
    model_has("KICK_VECTOR: u8 = 0xF2");
}

#[test]
fn hpa_span_table_matches_live_register() {
    use r640_hypervisor::memory::ept::{
        register_hpa_span, unregister_hpa_slot, HpaSpanClass, HpaSpanError,
    };

    unregister_hpa_slot(0);
    unregister_hpa_slot(1);
    unregister_hpa_slot(2);
    assert_eq!(
        register_hpa_span(0, 0, 0x1000, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Empty)
    );
    assert_eq!(
        register_hpa_span(0, 0xA000_0000, 0, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Empty)
    );
    assert_eq!(
        register_hpa_span(0, u64::MAX, 2, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Empty)
    );
    register_hpa_span(0, 0xA000_0000, 0x1000, HpaSpanClass::Exclusive).unwrap();
    assert_eq!(
        register_hpa_span(1, 0xA000_0800, 0x1000, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );
    register_hpa_span(0, 0xA000_1000, 0x1000, HpaSpanClass::Exclusive).unwrap();
    register_hpa_span(1, 0xB000_0000, 0x1000, HpaSpanClass::Exclusive).unwrap();
    unregister_hpa_slot(0);
    register_hpa_span(0, 0xA000_0000, 0x1000, HpaSpanClass::Exclusive).unwrap();
    register_hpa_span(2, 0xD000_0010, 0x100, HpaSpanClass::Exclusive).unwrap();
    register_hpa_span(2, 0xC000_0000, 0x1000, HpaSpanClass::SharedReadOnly).unwrap();
    register_hpa_span(1, 0xC000_0000, 0x1000, HpaSpanClass::SharedReadOnly).unwrap();
    assert_eq!(
        register_hpa_span(1, 0xC000_0000, 0x1000, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );
    unregister_hpa_slot(0);
    unregister_hpa_slot(1);
    unregister_hpa_slot(2);
    let chain = 0xE000_1000u64;
    register_hpa_span(0, chain, 0x1000, HpaSpanClass::Exclusive).unwrap();
    register_hpa_span(0, chain + 0x2000, 0x1000, HpaSpanClass::Exclusive).unwrap();
    register_hpa_span(0, chain + 0x1000, 0x1000, HpaSpanClass::Exclusive).unwrap();
    assert_eq!(
        register_hpa_span(1, chain, 0x3000, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );
    assert_eq!(
        register_hpa_span(1, chain + 0x1000, 0x1000, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );
    unregister_hpa_slot(0);
    unregister_hpa_slot(1);
    unregister_hpa_slot(2);
    model_has("theorem_span_rejects_empty");
    model_has("theorem_span_cross_slot_overlap");
    model_has("theorem_span_same_slot_coalesce");
    model_has("theorem_span_shared_ro_allows_overlap");
    model_has("theorem_span_unregister_preserves_others");
    model_has("does not reject an unaligned HPA");
}
