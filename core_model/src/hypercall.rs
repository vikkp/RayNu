//! Refines `sched/hypercall.rs` `dispatch`, `rax_from_dispatch`, and
//! `vmcall_guest_rax`.
//!
//! Number 0 is `Nop` and yields `Ok(0)` / `RAX == 0`. Every other number
//! is `UnknownNr` and yields `RAX == u64::MAX`. No host memory is touched.

use vstd::prelude::*;

verus! {

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum HypercallError {
    UnknownNr,
    InvalidArg,
}

pub fn dispatch(nr: u64, arg0: u64) -> (r: Result<u64, HypercallError>)
    ensures
        nr == 0 ==> r == Ok(0),
        nr != 0 ==> r == Err(HypercallError::UnknownNr),
{
    let _ = arg0;
    if nr == 0 {
        Ok(0)
    } else {
        Err(HypercallError::UnknownNr)
    }
}

pub fn rax_from_dispatch(result: Result<u64, HypercallError>) -> (rax: u64)
    ensures
        match result {
            Ok(v) => rax == v,
            Err(_) => rax == 0xffff_ffff_ffff_ffff,
        },
{
    match result {
        Ok(v) => v,
        Err(_) => 0xffff_ffff_ffff_ffff,
    }
}

pub fn vmcall_guest_rax(nr: u64, arg0: u64) -> (out: (u64, Option<HypercallError>))
    ensures
        nr == 0 ==> out == (0, None),
        nr != 0 ==> out == (0xffff_ffff_ffff_ffff, Some(HypercallError::UnknownNr)),
{
    match dispatch(nr, arg0) {
        Ok(v) => (v, None),
        Err(e) => (rax_from_dispatch(Err(e)), Some(e)),
    }
}

pub fn theorem_hypercall_nop() {
    let r = dispatch(0, 0x1234);
    assert(r == Ok(0)) by (compute);
    let g = vmcall_guest_rax(0, 1);
    assert(g == (0, None)) by (compute);
}

pub fn theorem_hypercall_unknown() {
    let r = dispatch(99, 0);
    assert(r == Err(HypercallError::UnknownNr)) by (compute);
    let g = vmcall_guest_rax(1, 0);
    assert(g == (0xffff_ffff_ffff_ffff, Some(HypercallError::UnknownNr))) by (compute);
    let rax = rax_from_dispatch(Err(HypercallError::UnknownNr));
    assert(rax == 0xffff_ffff_ffff_ffff) by (compute);
}

} // verus!
