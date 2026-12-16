use super::*;

#[test]
fn confines_cross_guest() {
    assert!(validate_ipi_target(1, 1, 0).is_ok());
    assert_eq!(
        validate_ipi_target(1, 2, 0),
        Err(IpiError::TargetNotOwned)
    );
}

#[test]
fn guest_ipi_rejects_other_slot_and_host_kick() {
    assert!(validate_guest_ipi(0, 0, 1, 2, 0x30).is_ok());
    assert_eq!(
        validate_guest_ipi(0, 1, 0, 2, 0x30),
        Err(IpiError::TargetNotOwned)
    );
    assert_eq!(
        validate_guest_ipi(0, 0, 2, 2, 0x30),
        Err(IpiError::InvalidTarget)
    );
    assert_eq!(
        validate_guest_ipi(0, 0, 0, 2, crate::arch::host_smp::KICK_VECTOR),
        Err(IpiError::InvalidTarget)
    );
    assert_eq!(crate::arch::host_smp::KICK_VECTOR, 0xF2);
}

/// A guest IPI stays inside the sender's slot and off the host kick vector.
#[cfg(kani)]
#[kani::proof]
fn kani_ipi_confinement() {
    let sender: u64 = kani::any();
    let target: u64 = kani::any();
    let apic: u32 = kani::any();
    let vcpu: u32 = kani::any();
    let count: u32 = kani::any();
    let vector: u8 = kani::any();
    let owned = validate_ipi_target(sender, target, apic);
    if apic == u32::MAX {
        assert_eq!(owned, Err(IpiError::InvalidTarget));
    } else if sender != target {
        assert_eq!(owned, Err(IpiError::TargetNotOwned));
    } else {
        assert!(owned.is_ok());
    }
    let guest = validate_guest_ipi(sender, target, vcpu, count, vector);
    if sender != target {
        assert_eq!(guest, Err(IpiError::TargetNotOwned));
    } else if vcpu >= count || vector == crate::arch::host_smp::KICK_VECTOR {
        assert_eq!(guest, Err(IpiError::InvalidTarget));
    } else {
        assert!(guest.is_ok());
    }
}
