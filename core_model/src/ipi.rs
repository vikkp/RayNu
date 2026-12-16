//! Refines `sched/ipi.rs` `validate_ipi_target` and `validate_guest_ipi`.
//!
//! A different guest id is `TargetNotOwned`. `apic_id == u32::MAX`, a vCPU
//! index at or past `guest_vcpu_count`, and the host kick vector `0xF2`
//! are `InvalidTarget`.

use vstd::prelude::*;

verus! {

pub const KICK_VECTOR: u8 = 0xF2;

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum IpiError {
    TargetNotOwned,
    InvalidTarget,
}

pub fn validate_ipi_target(
    sender_guest: u64,
    target_guest: u64,
    apic_id: u32,
) -> (r: Result<(), IpiError>)
    ensures
        apic_id == 0xffff_ffff ==> r == Err(IpiError::InvalidTarget),
        apic_id != 0xffff_ffff && sender_guest != target_guest ==> r == Err(
            IpiError::TargetNotOwned,
        ),
        apic_id != 0xffff_ffff && sender_guest == target_guest ==> r == Ok(()),
{
    if apic_id == u32::MAX {
        return Err(IpiError::InvalidTarget);
    }
    if sender_guest != target_guest {
        return Err(IpiError::TargetNotOwned);
    }
    Ok(())
}

pub fn validate_guest_ipi(
    sender_guest: u64,
    target_guest: u64,
    target_vcpu: u32,
    guest_vcpu_count: u32,
    vector: u8,
) -> (r: Result<(), IpiError>)
    ensures
        sender_guest != target_guest ==> r == Err(IpiError::TargetNotOwned),
        sender_guest == target_guest && (target_vcpu >= guest_vcpu_count || vector == KICK_VECTOR)
            ==> r == Err(IpiError::InvalidTarget),
        sender_guest == target_guest && target_vcpu < guest_vcpu_count && vector != KICK_VECTOR
            ==> r == Ok(()),
{
    if sender_guest != target_guest {
        return Err(IpiError::TargetNotOwned);
    }
    if target_vcpu >= guest_vcpu_count || vector == KICK_VECTOR {
        return Err(IpiError::InvalidTarget);
    }
    Ok(())
}

pub fn theorem_ipi_cross_slot() {
    let r = validate_guest_ipi(0, 1, 0, 2, 0x30);
    assert(r == Err(IpiError::TargetNotOwned)) by (compute);
    let t = validate_ipi_target(0, 1, 0);
    assert(t == Err(IpiError::TargetNotOwned)) by (compute);
}

pub fn theorem_ipi_kick_rejected() {
    let kick = validate_guest_ipi(0, 0, 0, 2, KICK_VECTOR);
    assert(kick == Err(IpiError::InvalidTarget)) by (compute);
    let past = validate_guest_ipi(0, 0, 2, 2, 0x30);
    assert(past == Err(IpiError::InvalidTarget)) by (compute);
    let bcast = validate_ipi_target(0, 0, 0xffff_ffff);
    assert(bcast == Err(IpiError::InvalidTarget)) by (compute);
}

pub fn theorem_ipi_same_slot_ok() {
    let r = validate_guest_ipi(1, 1, 0, 1, 0x40);
    assert(r == Ok(()));
    let t = validate_ipi_target(3, 3, 1);
    assert(t == Ok(()));
}

} // verus!
