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
