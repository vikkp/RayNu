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

pub fn theorem_ipi_cross_slot(
    sender: u64,
    target: u64,
    vcpu: u32,
    count: u32,
    vector: u8,
    apic: u32,
)
    requires
        sender != target,
        apic != 0xffff_ffff,
{
    let r = validate_guest_ipi(sender, target, vcpu, count, vector);
    assert(r == Err(IpiError::TargetNotOwned));
    let t = validate_ipi_target(sender, target, apic);
    assert(t == Err(IpiError::TargetNotOwned));
}

pub fn theorem_ipi_kick_rejected(guest: u64, vcpu: u32, count: u32, vector: u8, apic: u32)
    requires
        vcpu >= count || vector == KICK_VECTOR,
        apic == 0xffff_ffff,
{
    let r = validate_guest_ipi(guest, guest, vcpu, count, vector);
    assert(r == Err(IpiError::InvalidTarget));
    let b = validate_ipi_target(guest, guest, apic);
    assert(b == Err(IpiError::InvalidTarget));
}

pub fn theorem_ipi_same_slot_ok(guest: u64, vcpu: u32, count: u32, vector: u8, apic: u32)
    requires
        vcpu < count,
        vector != KICK_VECTOR,
        apic != 0xffff_ffff,
{
    let r = validate_guest_ipi(guest, guest, vcpu, count, vector);
    assert(r == Ok(()));
    let t = validate_ipi_target(guest, guest, apic);
    assert(t == Ok(()));
}

} // verus!
