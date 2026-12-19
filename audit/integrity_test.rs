use super::*;

#[test]
fn host_port_roles_saved_is_kind_91_and_the_mirror_does_not_wait() {
    let ev = AuditEvent::HostPortRolesSaved {
        mode: 0,
        mgmt_func: 0,
        guest_func: 1,
    };
    assert_eq!(event_discriminant(ev), 91);
    assert_eq!(
        event_discriminant(AuditEvent::HostPortRolesSaved {
            mode: 1,
            mgmt_func: 1,
            guest_func: 1,
        }),
        91
    );
    assert!(matches!(
        crate::audit::persist::event_from_disc(91),
        Some(AuditEvent::HostPortRolesSaved {
            mode: 0,
            mgmt_func: 0,
            guest_func: 0,
        })
    ));
    let mut ring = AuditRing::new();
    ring.append(ev).unwrap();
    assert!(ring.verify_chain());
    let arm = include_str!("integrity.rs")
        .split_once("AuditEvent::HostPortRolesSaved {\n            mode,\n            mgmt_func,\n            guest_func,\n        } => {")
        .expect("mirror arm")
        .1
        .split_once("AuditEvent::GuestCpuSaved")
        .expect("end of arm")
        .0;
    assert!(arm.contains("write_str_nowait(\"RAYNU-V-AUDIT: HostPortRolesSaved mode=\")"));
    assert!(arm.contains("write_u32_nowait("));
    assert!(arm.contains("write_byte_nowait(b'\\n')"));
    assert!(!arm.contains("serial::write_str("), "{arm}");
    assert!(!arm.contains("serial::write_byte("), "{arm}");
    assert!(!arm.contains("serial::write_u32("), "{arm}");
    assert!(!arm.contains("unsafe"), "{arm}");
}

#[test]
fn vm_paused_and_resumed_are_kinds_92_and_93() {
    assert_eq!(
        event_discriminant(AuditEvent::VmPaused { guest_id: 1 }),
        92
    );
    assert_eq!(
        event_discriminant(AuditEvent::VmResumed { guest_id: 1 }),
        93
    );
    assert!(matches!(
        crate::audit::persist::event_from_disc(92),
        Some(AuditEvent::VmPaused { guest_id: 0 })
    ));
    assert!(matches!(
        crate::audit::persist::event_from_disc(93),
        Some(AuditEvent::VmResumed { guest_id: 0 })
    ));
    let mut ring = AuditRing::new();
    ring.append(AuditEvent::VmPaused { guest_id: 0 }).unwrap();
    ring.append(AuditEvent::VmResumed { guest_id: 0 }).unwrap();
    assert!(ring.verify_chain());
    let src = include_str!("integrity.rs");
    assert!(src.contains("RAYNU-V-AUDIT: VmPaused guest_id="));
    assert!(src.contains("RAYNU-V-AUDIT: VmResumed guest_id="));
}

#[test]
fn chain_verifies_after_append() {
    let mut ring = AuditRing::new();
    ring.append(AuditEvent::BootStarted {
        milestone: Milestone::M0,
    })
    .unwrap();
    ring.append(AuditEvent::FrameAllocated { frame: 3 })
        .unwrap();
    assert!(ring.verify_chain());
    assert_eq!(ring.len(), 2);
}

/// The staged audit image is 8192 bytes. Its fill and checksum are loops
/// CBMC cannot finish under a tight unwind. This stub replaces only that
/// copy. `record_event` still takes `BOOT_RING`'s spinlock and the
/// `UnsafeCell` pointer.
#[cfg_attr(not(kani), allow(dead_code))]
fn kani_skip_staged_image() {
    core::hint::black_box(0u8);
}

/// Boot-ring `UnsafeCell` plus the spinlock. Concrete events keep the FNV
/// walk inside a small unwind. A short buffer makes `encode_boot_ring`
/// return before the 8 KiB image fill, after it has entered the same lock.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(8)]
#[kani::stub(crate::audit::persist::stage_boot_ring, kani_skip_staged_image)]
fn kani_boot_ring_record_and_encode() {
    boot_ring_reset_for_test();
    assert_eq!(boot_ring_len(), 0);
    record_event(AuditEvent::BootStarted {
        milestone: Milestone::M0,
    });
    record_event(AuditEvent::VmxEnabled { vcpu_id: 1 });
    record_event(AuditEvent::VmcsCreated {
        vcpu_id: 1,
        vmcs_id: 2,
    });
    assert_eq!(boot_ring_len(), 3);
    assert!(boot_ring_verify());
    let mut short = [0u8; 16];
    assert!(!encode_boot_ring(&mut short));
    assert!(boot_ring_verify());
}

#[test]
fn audit_log_macro_records() {
    boot_ring_reset_for_test();
    let before = boot_ring_len_for_test();
    record_event(AuditEvent::BootStarted {
        milestone: Milestone::M0,
    });
    assert!(boot_ring_len_for_test() > before);
    assert!(boot_ring_verify_for_test());
}

#[test]
fn ring_rejects_when_full() {
    let mut ring = AuditRing::new();
    assert_eq!(ring.capacity(), AUDIT_RING_CAP);
    for i in 0..AUDIT_RING_CAP {
        ring.append(AuditEvent::FrameAllocated { frame: i as u64 })
            .expect("append within cap");
    }
    assert!(ring
        .append(AuditEvent::FrameAllocated {
            frame: AUDIT_RING_CAP as u64,
        })
        .is_err());
    assert!(ring.verify_chain());
}

#[test]
fn mandatory_events_chain() {
    assert!(prop_mandatory_events_chain());
}

#[test]
fn tamper_is_detected() {
    assert!(prop_tamper_detected());
}

#[test]
fn audit_integrity_gate_bundle() {
    assert!(prop_audit_integrity_gate());
    assert!(boot_ring_verify());
}
