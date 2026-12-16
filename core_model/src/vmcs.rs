//! Refines `vmx/vmcs.rs` `VmcsRegion` and the live `(slot, vcpu)` table.
//!
//! `bind` is the check in `VmcsRegion::bind`. The live table is
//! `live_bind`, `live_on_launch`, `live_on_vmclear`, `live_drop_slot`,
//! and `live_set_host_rsp`. Product bounds are 4 slots by 4 vCPUs.

use vstd::prelude::*;

verus! {

pub const SLOTS: usize = 4;
pub const VCPUS: usize = 4;

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum VmcsError {
    Misaligned,
    BadRevision,
    BadHost,
    BadIndex,
    NotBound,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub struct VmcsRegion {
    pub phys: u64,
    pub revision: u32,
    pub launched: bool,
    pub host_rip: u64,
    pub host_rsp: u64,
}

impl VmcsRegion {
    pub fn new(id: u64) -> (s: Self)
        ensures
            s.phys == id,
            s.revision == 0,
            !s.launched,
            s.host_rip == 0,
            s.host_rsp == 0,
    {
        VmcsRegion {
            phys: id,
            revision: 0,
            launched: false,
            host_rip: 0,
            host_rsp: 0,
        }
    }

    pub fn bind(
        phys: u64,
        revision: u32,
        host_rip: u64,
        host_rsp: u64,
    ) -> (r: Result<Self, VmcsError>)
        ensures
            phys == 0 || phys & 0xfff != 0 ==> r == Err(VmcsError::Misaligned),
            phys != 0 && phys & 0xfff == 0 && (revision == 0 || revision & (1u32 << 31) != 0)
                ==> r == Err(VmcsError::BadRevision),
            phys != 0 && phys & 0xfff == 0 && revision != 0 && revision & (1u32 << 31) == 0
                && (host_rip == 0 || host_rsp == 0) ==> r == Err(VmcsError::BadHost),
    {
        if phys == 0 || phys & 0xfff != 0 {
            return Err(VmcsError::Misaligned);
        }
        if revision == 0 || revision & (1u32 << 31) != 0 {
            return Err(VmcsError::BadRevision);
        }
        if host_rip == 0 || host_rsp == 0 {
            return Err(VmcsError::BadHost);
        }
        Ok(VmcsRegion {
            phys: phys,
            revision: revision,
            launched: false,
            host_rip: host_rip,
            host_rsp: host_rsp,
        })
    }

    pub fn is_launched(&self) -> (v: bool)
        ensures
            v == self.launched,
    {
        self.launched
    }

    pub fn mark_launched(&mut self)
        ensures
            final(self).launched,
            final(self).phys == old(self).phys,
            final(self).revision == old(self).revision,
            final(self).host_rip == old(self).host_rip,
            final(self).host_rsp == old(self).host_rsp,
    {
        self.launched = true;
    }

    pub fn clear_launched(&mut self)
        ensures
            !final(self).launched,
            final(self).phys == old(self).phys,
            final(self).revision == old(self).revision,
            final(self).host_rip == old(self).host_rip,
            final(self).host_rsp == old(self).host_rsp,
    {
        self.launched = false;
    }

    pub fn set_host_rsp(&mut self, host_rsp: u64) -> (r: Result<(), VmcsError>)
        ensures
            host_rsp == 0 ==> r == Err(VmcsError::BadHost) && *final(self) == *old(self),
            host_rsp != 0 ==> r == Ok(()) && final(self).host_rsp == host_rsp && final(self).launched == old(self).launched && final(self).phys == old(self).phys && final(self).host_rip == old(self).host_rip,
    {
        if host_rsp == 0 {
            return Err(VmcsError::BadHost);
        }
        self.host_rsp = host_rsp;
        Ok(())
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub struct LiveCell {
    pub bound: bool,
    pub region: VmcsRegion,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub struct LiveTable {
    pub cells: [LiveCell; 16],
}

impl LiveTable {
    pub fn empty() -> (t: Self)
        ensures
            forall|i: int| 0 <= i < 16 ==> !t.cells[i].bound,
    {
        LiveTable {
            cells: [LiveCell {
                bound: false,
                region: VmcsRegion::new(0),
            }; 16],
        }
    }

    pub fn live_bind(
        &mut self,
        slot: usize,
        vcpu: usize,
        phys: u64,
        revision: u32,
        host_rip: u64,
        host_rsp: u64,
    ) -> (r: Result<(), VmcsError>)
        ensures
            slot >= 4 || vcpu >= 4 ==> r == Err(VmcsError::BadIndex) && *final(self) == *old(self),
    {
        if slot >= SLOTS || vcpu >= VCPUS {
            return Err(VmcsError::BadIndex);
        }
        let region = match VmcsRegion::bind(phys, revision, host_rip, host_rsp) {
            Ok(region) => region,
            Err(e) => {
                return Err(e);
            },
        };
        self.cells[slot * VCPUS + vcpu] = LiveCell { bound: true, region: region };
        Ok(())
    }

    pub fn live_on_launch(&mut self, slot: usize, vcpu: usize) -> (r: Result<(), VmcsError>)
        ensures
            slot >= 4 || vcpu >= 4 ==> r == Err(VmcsError::BadIndex) && *final(self) == *old(self),
            slot == 0 && vcpu == 0 && old(self).cells[0].bound && old(self).cells[0].region.host_rip != 0
                && old(self).cells[0].region.host_rsp != 0 ==> r == Ok(())
                && final(self).cells[0].bound && final(self).cells[0].region.launched
                && final(self).cells[0].region.phys == old(self).cells[0].region.phys,
    {
        if slot >= SLOTS || vcpu >= VCPUS {
            return Err(VmcsError::BadIndex);
        }
        if slot == 0 && vcpu == 0 {
            if !self.cells[0].bound {
                return Err(VmcsError::NotBound);
            }
            if self.cells[0].region.host_rip == 0 || self.cells[0].region.host_rsp == 0 {
                return Err(VmcsError::BadHost);
            }
            if !self.cells[0].region.launched {
                self.cells[0].region.mark_launched();
            }
            return Ok(());
        }
        let i = slot * VCPUS + vcpu;
        if !self.cells[i].bound {
            return Err(VmcsError::NotBound);
        }
        if self.cells[i].region.host_rip == 0 || self.cells[i].region.host_rsp == 0 {
            return Err(VmcsError::BadHost);
        }
        if !self.cells[i].region.launched {
            self.cells[i].region.mark_launched();
        }
        Ok(())
    }

    pub fn live_on_vmclear(&mut self, slot: usize, vcpu: usize)
        ensures
            slot == 0 && vcpu == 0 && old(self).cells[0].bound ==> final(self).cells[0].bound
                && !final(self).cells[0].region.launched
                && final(self).cells[0].region.phys == old(self).cells[0].region.phys
                && final(self).cells[4] == old(self).cells[4],
    {
        if slot == 0 && vcpu == 0 {
            if self.cells[0].bound {
                self.cells[0].region.clear_launched();
            }
            return;
        }
        if slot >= SLOTS || vcpu >= VCPUS {
            return;
        }
        let i = slot * VCPUS + vcpu;
        if self.cells[i].bound {
            self.cells[i].region.clear_launched();
        }
    }

    pub fn live_drop_slot(&mut self, slot: usize)
        ensures
            slot == 0 ==> !final(self).cells[0].bound && !final(self).cells[1].bound
                && !final(self).cells[2].bound && !final(self).cells[3].bound,
            slot == 0 ==> final(self).cells[4] == old(self).cells[4],
    {
        if slot >= SLOTS {
            return;
        }
        let base = slot * VCPUS;
        self.cells[base].bound = false;
        self.cells[base].region.clear_launched();
        self.cells[base + 1].bound = false;
        self.cells[base + 1].region.clear_launched();
        self.cells[base + 2].bound = false;
        self.cells[base + 2].region.clear_launched();
        self.cells[base + 3].bound = false;
        self.cells[base + 3].region.clear_launched();
    }

    pub fn live_set_host_rsp(
        &mut self,
        slot: usize,
        vcpu: usize,
        host_rsp: u64,
    ) -> (r: Result<(), VmcsError>)
        ensures
            host_rsp == 0 ==> r == Err(VmcsError::BadHost) && *final(self) == *old(self),
            (slot >= 4 || vcpu >= 4) && host_rsp != 0 ==> r == Err(VmcsError::BadIndex) && *final(self) == *old(self),
    {
        if host_rsp == 0 {
            return Err(VmcsError::BadHost);
        }
        if slot >= SLOTS || vcpu >= VCPUS {
            return Err(VmcsError::BadIndex);
        }
        let i = slot * VCPUS + vcpu;
        if !self.cells[i].bound {
            return Err(VmcsError::NotBound);
        }
        self.cells[i].region.host_rsp = host_rsp;
        Ok(())
    }
}

pub fn theorem_vmcs_bind_rejects_misaligned() {
    let z = VmcsRegion::bind(0, 1, 1, 1);
    assert(z == Err(VmcsError::Misaligned));
    assert((0x1001u64 & 0xfffu64) != 0) by (bit_vector);
    let u = VmcsRegion::bind(0x1001, 1, 1, 1);
    assert(u == Err(VmcsError::Misaligned));
}

pub fn theorem_vmcs_bind_rejects_bad_revision() {
    assert((0x1000u64 & 0xfffu64) == 0) by (bit_vector);
    assert(((1u32 << 31) & (1u32 << 31)) != 0) by (bit_vector);
    let z = VmcsRegion::bind(0x1000, 0, 1, 1);
    assert(z == Err(VmcsError::BadRevision));
    let sh = VmcsRegion::bind(0x1000, 1u32 << 31, 1, 1);
    assert(sh == Err(VmcsError::BadRevision));
}

pub fn theorem_vmcs_bind_rejects_bad_host() {
    assert((0x1000u64 & 0xfffu64) == 0) by (bit_vector);
    assert((1u32 & (1u32 << 31)) == 0) by (bit_vector);
    let rip = VmcsRegion::bind(0x1000, 1, 0, 1);
    assert(rip == Err(VmcsError::BadHost));
    let rsp = VmcsRegion::bind(0x1000, 1, 1, 0);
    assert(rsp == Err(VmcsError::BadHost));
}

pub fn theorem_vmcs_launch_bit_clears_on_vmclear(mut t: LiveTable)
    requires
        t.cells[0].bound,
        t.cells[0].region.host_rip != 0,
        t.cells[0].region.host_rsp != 0,
{
    let r = t.live_on_launch(0, 0);
    assert(r == Ok(()));
    assert(t.cells[0].region.launched);
    t.live_on_vmclear(0, 0);
    assert(!t.cells[0].region.launched);
    assert(t.cells[0].bound);
}

pub fn theorem_vmcs_drop_slot_keeps_other(mut t: LiveTable)
    requires
        t.cells[4].bound,
{
    t.live_drop_slot(0);
    assert(!t.cells[0].bound);
    assert(!t.cells[1].bound);
    assert(!t.cells[2].bound);
    assert(!t.cells[3].bound);
    assert(t.cells[4].bound);
}

} // verus!
