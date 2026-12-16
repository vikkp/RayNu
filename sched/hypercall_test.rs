use super::*;

#[test]
fn nop_ok_unknown_rejected() {
    assert_eq!(dispatch(0, 0).unwrap(), 0);
    assert_eq!(dispatch(99, 0), Err(HypercallError::UnknownNr));
    assert_eq!(vmcall_guest_rax(0, 5), (0, None));
    assert_eq!(
        vmcall_guest_rax(1, 0),
        (u64::MAX, Some(HypercallError::UnknownNr))
    );
    assert_eq!(
        rax_from_dispatch(Err(HypercallError::InvalidArg)),
        u64::MAX
    );
    assert_eq!(rax_from_dispatch(Ok(0)), 0);
}

/// `VMCALL` number 0 returns 0. Every other number is `u64::MAX` and
/// `UnknownNr`. Dispatch does not touch host memory.
#[cfg(kani)]
#[kani::proof]
fn kani_hypercall_dispatch() {
    let nr: u64 = kani::any();
    let arg0: u64 = kani::any();
    let (rax, err) = vmcall_guest_rax(nr, arg0);
    if nr == 0 {
        assert_eq!(rax, 0);
        assert!(err.is_none());
        assert_eq!(dispatch(nr, arg0), Ok(0));
    } else {
        assert_eq!(rax, u64::MAX);
        assert_eq!(err, Some(HypercallError::UnknownNr));
        assert_eq!(dispatch(nr, arg0), Err(HypercallError::UnknownNr));
    }
}
