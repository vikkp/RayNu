//! Refines `vmx/lifecycle.rs` `VmxLifecycle`.
//!
//! `root == false` is `VmxState::Off`. `root == true` is `VmxState::Root`.
//! The `hw` argument is the `?` on `hardware::vmxon` / `hardware::vmxoff`
//! in the UEFI build. `Err` returns before `root` changes. Host tests pass
//! `Ok(())`.

use vstd::prelude::*;

verus! {

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum VmxState {
    Off,
    Root,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum VmxError {
    InvalidState,
    NotSupported,
    FeatureControl,
    VmxonFailed,
    VmxoffFailed,
}

pub struct VmxLifecycle {
    pub root: bool,
}

impl VmxLifecycle {
    pub fn new() -> (s: Self)
        ensures
            !s.root,
    {
        VmxLifecycle { root: false }
    }

    pub fn state(&self) -> (s: VmxState)
        ensures
            s == VmxState::Off <==> !self.root,
            s == VmxState::Root <==> self.root,
    {
        if self.root {
            VmxState::Root
        } else {
            VmxState::Off
        }
    }

    /// `Off → Root` on `Ok`. Any `Err` leaves the state unchanged.
    /// Double-enable is `Err(InvalidState)`.
    pub fn enable(&mut self, hw: Result<(), VmxError>) -> (r: Result<(), VmxError>)
        ensures
            (!old(self).root && hw == Ok(())) ==> (r == Ok(()) && final(self).root),
            r != Ok(()) ==> final(self).root == old(self).root,
            old(self).root ==> r == Err(VmxError::InvalidState),
    {
        if self.root {
            return Err(VmxError::InvalidState);
        }
        match hw {
            Ok(()) => {
                self.root = true;
                Ok(())
            },
            Err(e) => Err(e),
        }
    }

    /// `Root → Off` on `Ok`. Disable while `Off` is `Err(InvalidState)`.
    pub fn disable(&mut self, hw: Result<(), VmxError>) -> (r: Result<(), VmxError>)
        ensures
            (old(self).root && hw == Ok(())) ==> (r == Ok(()) && !final(self).root),
            r != Ok(()) ==> final(self).root == old(self).root,
            !old(self).root ==> r == Err(VmxError::InvalidState),
    {
        if !self.root {
            return Err(VmxError::InvalidState);
        }
        match hw {
            Ok(()) => {
                self.root = false;
                Ok(())
            },
            Err(e) => Err(e),
        }
    }
}

pub fn theorem_vmx_off_to_root(mut life: VmxLifecycle)
    requires
        !life.root,
{
    let r = life.enable(Ok(()));
    assert(r == Ok(()));
    assert(life.root);
}

pub fn theorem_vmx_root_to_off(mut life: VmxLifecycle)
    requires
        life.root,
{
    let r = life.disable(Ok(()));
    assert(r == Ok(()));
    assert(!life.root);
}

pub fn theorem_vmx_double_enable_invalid(mut life: VmxLifecycle, hw: Result<(), VmxError>)
    requires
        life.root,
{
    let r = life.enable(hw);
    assert(r == Err(VmxError::InvalidState));
    assert(life.root);
}

pub fn theorem_vmx_disable_when_off_invalid(mut life: VmxLifecycle, hw: Result<(), VmxError>)
    requires
        !life.root,
{
    let r = life.disable(hw);
    assert(r == Err(VmxError::InvalidState));
    assert(!life.root);
}

} // verus!
