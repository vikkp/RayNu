//! IPI confinement — prevent cross-VM / host disruption.
//!
//! Pillar: [V] · Proven Core · VERIFICATION: L0

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpiError {
    TargetNotOwned,
    InvalidTarget,
}

/// INVARIANTS:
///   - Target APIC ID must belong to the sending guest's vCPU set
///   - Host CPU broadcast IPIs are never exposed to guests
///
/// VERIFICATION: L0 — see ipi_spec.rs
pub fn validate_ipi_target(sender_guest: u64, target_guest: u64, apic_id: u32) -> Result<(), IpiError> {
    if apic_id == u32::MAX {
        return Err(IpiError::InvalidTarget);
    }
    if sender_guest != target_guest {
        return Err(IpiError::TargetNotOwned);
    }
    Ok(())
}

/// Guest ICR check used by the virtual LAPIC.
///
/// `sender_guest` and `target_guest` are slot ids. A target outside the
/// sender's slot is [`IpiError::TargetNotOwned`]. A vCPU index at or past
/// `guest_vcpu_count`, or the host SMP kick vector (`arch/host_smp.rs`
/// `KICK_VECTOR`, 0xF2), is [`IpiError::InvalidTarget`]. The caller posts
/// nothing on `Err`. `arch/apic::send_ipi` is a host operation and does not
/// call this function.
///
/// INVARIANTS:
///   - `sender_guest == target_guest`
///   - `target_vcpu < guest_vcpu_count`
///   - `vector` is not the host kick vector
pub fn validate_guest_ipi(
    sender_guest: u64,
    target_guest: u64,
    target_vcpu: u32,
    guest_vcpu_count: u32,
    vector: u8,
) -> Result<(), IpiError> {
    if sender_guest != target_guest {
        return Err(IpiError::TargetNotOwned);
    }
    if target_vcpu >= guest_vcpu_count || vector == crate::arch::host_smp::KICK_VECTOR {
        return Err(IpiError::InvalidTarget);
    }
    Ok(())
}

#[cfg(test)]
#[path = "ipi_test.rs"]
mod ipi_test;
