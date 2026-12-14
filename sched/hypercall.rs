//! Hypercall interface — sole intentional guest→host channel.
//!
//! Pillar: [V] · Proven Core · VERIFICATION: L0

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HypercallError {
    UnknownNr,
    InvalidArg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HypercallNr {
    Nop = 0,
    // Future: balloon, debug, etc. — each validated explicitly.
}

/// INVARIANTS:
///   - Unknown numbers are rejected (no fall-through to host memory)
///   - Arguments validated before any host-side effect
///
/// VERIFICATION: L0 — see hypercall_spec.rs
pub fn dispatch(nr: u64, arg0: u64) -> Result<u64, HypercallError> {
    match nr {
        0 => {
            let _ = arg0;
            Ok(0)
        }
        _ => Err(HypercallError::UnknownNr),
    }
}

/// Guest `RAX` for a dispatch result. `Ok` is the value. Both errors are
/// `u64::MAX` (`-1i64 as u64`). No host memory is read or written.
pub fn rax_from_dispatch(result: Result<u64, HypercallError>) -> u64 {
    match result {
        Ok(v) => v,
        Err(HypercallError::UnknownNr | HypercallError::InvalidArg) => u64::MAX,
    }
}

/// Guest `RAX` after a `VMCALL`, and the error to log when the number is refused.
///
/// `Nop` (0) yields `(0, None)`. [`HypercallError::UnknownNr`] and
/// [`HypercallError::InvalidArg`] yield `(u64::MAX, Some(err))`. This function
/// does not read or write host memory; [`dispatch`] has no memory operands.
pub fn vmcall_guest_rax(nr: u64, arg0: u64) -> (u64, Option<HypercallError>) {
    match dispatch(nr, arg0) {
        Ok(v) => (v, None),
        Err(e) => (rax_from_dispatch(Err(e)), Some(e)),
    }
}

#[cfg(test)]
#[path = "hypercall_test.rs"]
mod hypercall_test;
