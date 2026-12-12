//! Unit tests + future Kani targets for VMX lifecycle.

use super::*;

#[test]
fn enable_then_disable() {
    let mut vmx = VmxLifecycle::new();
    assert_eq!(vmx.state(), VmxState::Off);
    vmx.enable(0).unwrap();
    assert_eq!(vmx.state(), VmxState::Root);
    vmx.disable().unwrap();
    assert_eq!(vmx.state(), VmxState::Off);
}

#[test]
fn double_enable_rejected() {
    let mut vmx = VmxLifecycle::new();
    vmx.enable(0).unwrap();
    assert_eq!(vmx.enable(0), Err(VmxError::InvalidState));
}

// `hardware::vmxon` / `hardware::vmxoff` are `#[cfg(target_os = "uefi")]` inline
// asm. Host CBMC only runs the software state machine (`Ok` path).
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(6)]
fn kani_vmx_lifecycle_sequences() {
    let mut life = VmxLifecycle::new();
    assert_eq!(life.state(), VmxState::Off);
    let phys: u64 = kani::any();
    assert!(life.enable(phys).is_ok());
    assert_eq!(life.state(), VmxState::Root);
    assert_eq!(life.enable(phys), Err(VmxError::InvalidState));
    assert_eq!(life.state(), VmxState::Root);
    assert!(life.disable().is_ok());
    assert_eq!(life.state(), VmxState::Off);
    assert_eq!(life.disable(), Err(VmxError::InvalidState));
    assert_eq!(life.state(), VmxState::Off);

    let steps: u8 = kani::any();
    kani::assume(steps <= 3);
    let mut i = 0u8;
    while i < steps {
        let turn_on: bool = kani::any();
        let region: u64 = kani::any();
        let before = life.state();
        if turn_on {
            let r = life.enable(region);
            if before == VmxState::Off {
                assert!(r.is_ok());
                assert_eq!(life.state(), VmxState::Root);
            } else {
                assert_eq!(r, Err(VmxError::InvalidState));
                assert_eq!(life.state(), before);
            }
        } else {
            let r = life.disable();
            if before == VmxState::Root {
                assert!(r.is_ok());
                assert_eq!(life.state(), VmxState::Off);
            } else {
                assert_eq!(r, Err(VmxError::InvalidState));
                assert_eq!(life.state(), before);
            }
        }
        i += 1;
    }
}
