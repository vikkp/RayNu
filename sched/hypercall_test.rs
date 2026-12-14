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
