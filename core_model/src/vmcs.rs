//! Refines `vmx/vmcs.rs` `VmcsRegion` and the live `(slot, vcpu)` table.
//!
//! `bind` is the check in `VmcsRegion::bind`. The live table is
//! `live_bind`, `live_on_launch`, `live_on_vmclear`, `live_drop_slot`,
//! and `live_set_host_rsp`. Product bounds are 4 slots by 4 vCPUs.
//! The table is a `Vec` of length `SLOTS * VCPUS`. Every postcondition
//! is for an arbitrary index in that range.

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

pub open spec fn idx(slot: int, vcpu: int) -> int {
    slot * (VCPUS as int) + vcpu
}

pub open spec fn table_len() -> int {
    (SLOTS as int) * (VCPUS as int)
}

pub open spec fn aligned_phys(phys: u64) -> bool {
    phys != 0 && phys & 0xfff == 0
}

pub open spec fn good_revision(revision: u32) -> bool {
    revision != 0 && revision & (1u32 << 31) == 0
}

pub open spec fn good_host(host_rip: u64, host_rsp: u64) -> bool {
    host_rip != 0 && host_rsp != 0
}

pub open spec fn at(cells: Seq<LiveCell>, slot: int, vcpu: int) -> LiveCell {
    cells[idx(slot, vcpu)]
}

pub open spec fn fresh_region(phys: u64, revision: u32, host_rip: u64, host_rsp: u64) -> VmcsRegion {
    VmcsRegion {
        phys: phys,
        revision: revision,
        launched: false,
        host_rip: host_rip,
        host_rsp: host_rsp,
    }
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
            !aligned_phys(phys) ==> r == Err(VmcsError::Misaligned),
            aligned_phys(phys) && !good_revision(revision) ==> r == Err(VmcsError::BadRevision),
            aligned_phys(phys) && good_revision(revision) && !good_host(host_rip, host_rsp) ==> r
                == Err(VmcsError::BadHost),
            aligned_phys(phys) && good_revision(revision) && good_host(host_rip, host_rsp) ==> r
                == Ok(fresh_region(phys, revision, host_rip, host_rsp)),
    {
        if phys == 0 || phys & 0xfff != 0 {
            Err(VmcsError::Misaligned)
        } else if revision == 0 || revision & (1u32 << 31) != 0 {
            Err(VmcsError::BadRevision)
        } else if host_rip == 0 || host_rsp == 0 {
            Err(VmcsError::BadHost)
        } else {
            Ok(VmcsRegion {
                phys: phys,
                revision: revision,
                launched: false,
                host_rip: host_rip,
                host_rsp: host_rsp,
            })
        }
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
            host_rsp != 0 ==> r == Ok(()) && final(self).host_rsp == host_rsp && final(self).launched
                == old(self).launched && final(self).phys == old(self).phys && final(self).revision
                == old(self).revision && final(self).host_rip == old(self).host_rip,
    {
        if host_rsp == 0 {
            Err(VmcsError::BadHost)
        } else {
            self.host_rsp = host_rsp;
            Ok(())
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub struct LiveCell {
    pub bound: bool,
    pub region: VmcsRegion,
}

pub struct LiveTable {
    pub cells: Vec<LiveCell>,
}

impl LiveTable {
    pub open spec fn inv(&self) -> bool {
        self.cells@.len() == table_len()
    }

    pub fn empty() -> (t: Self)
        ensures
            t.inv(),
    {
        let mut cells: Vec<LiveCell> = Vec::new();
        let mut n: usize = 0;
        while n < SLOTS * VCPUS
            invariant
                n <= SLOTS * VCPUS,
                cells@.len() == n as int,
            decreases SLOTS * VCPUS - n,
        {
            let blank = LiveCell { bound: false, region: VmcsRegion::new(0) };
            cells.push(blank);
            n = n + 1;
        }
        LiveTable { cells: cells }
    }

    pub proof fn lemma_index_lt(slot: usize, vcpu: usize)
        requires
            slot < SLOTS,
            vcpu < VCPUS,
        ensures
            slot * VCPUS + vcpu < SLOTS * VCPUS,
            (slot * VCPUS + vcpu) as int == idx(slot as int, vcpu as int),
    {
        Self::lemma_slot_bound(slot);
        assert(slot * VCPUS <= 12);
        assert(slot * VCPUS + vcpu < SLOTS * VCPUS);
        assert((slot * VCPUS + vcpu) as int == idx(slot as int, vcpu as int));
    }

    proof fn lemma_slot_bound(slot: usize)
        requires
            slot < SLOTS,
        ensures
            slot * VCPUS <= 12,
        decreases slot,
    {
        if slot > 0 {
            Self::lemma_slot_bound((slot - 1) as usize);
            assert((slot - 1) * VCPUS <= 12);
            assert(slot * VCPUS == (slot - 1) * VCPUS + VCPUS);
        }
    }

    pub fn index_of(slot: usize, vcpu: usize) -> (i: usize)
        requires
            slot < SLOTS,
            vcpu < VCPUS,
        ensures
            i < SLOTS * VCPUS,
            i as int == idx(slot as int, vcpu as int),
    {
        proof {
            Self::lemma_index_lt(slot, vcpu);
        }
        slot * VCPUS + vcpu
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
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            !aligned_phys(phys) ==> r == Err(VmcsError::Misaligned) && final(self).cells@
                == old(self).cells@,
            aligned_phys(phys) && !good_revision(revision) ==> r == Err(VmcsError::BadRevision)
                && final(self).cells@ == old(self).cells@,
            aligned_phys(phys) && good_revision(revision) && !good_host(host_rip, host_rsp) ==> r
                == Err(VmcsError::BadHost) && final(self).cells@ == old(self).cells@,
            aligned_phys(phys) && good_revision(revision) && good_host(host_rip, host_rsp) && (
            slot >= SLOTS || vcpu >= VCPUS) ==> r == Err(VmcsError::BadIndex) && final(self).cells@
                == old(self).cells@,
            aligned_phys(phys) && good_revision(revision) && good_host(host_rip, host_rsp) && slot
                < SLOTS && vcpu < VCPUS ==> r == Ok(()) && final(self).cells@[idx(
                slot as int,
                vcpu as int,
            )].bound && final(self).cells@[idx(slot as int, vcpu as int)].region == fresh_region(
                phys,
                revision,
                host_rip,
                host_rsp,
            ) && forall|k: int|
                0 <= k < table_len() && k != idx(slot as int, vcpu as int) ==> final(self).cells@[
                    k] == old(self).cells@[k],
    {
        let region = match VmcsRegion::bind(phys, revision, host_rip, host_rsp) {
            Ok(region) => region,
            Err(e) => {
                return Err(e);
            },
        };
        if slot >= SLOTS || vcpu >= VCPUS {
            return Err(VmcsError::BadIndex);
        }
        let i = Self::index_of(slot, vcpu);
        self.cells.set(
            i,
            LiveCell { bound: true, region: region },
        );
        proof {
            broadcast use vstd::seq::group_seq_axioms;
        }
        Ok(())
    }

    pub fn live_on_launch(&mut self, slot: usize, vcpu: usize) -> (r: Result<(), VmcsError>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            slot >= SLOTS || vcpu >= VCPUS ==> r == Err(VmcsError::BadIndex) && final(self).cells@ == old(self).cells@,
            slot < SLOTS && vcpu < VCPUS && !at(old(self).cells@, slot as int, vcpu as int).bound ==> r == Err(VmcsError::NotBound) && final(self).cells@ == old(self).cells@,
            slot < SLOTS && vcpu < VCPUS && at(old(self).cells@, slot as int, vcpu as int).bound && !good_host(at(old(self).cells@, slot as int, vcpu as int).region.host_rip, at(old(self).cells@, slot as int, vcpu as int).region.host_rsp) ==> r == Err(VmcsError::BadHost) && final(self).cells@ == old(self).cells@,
            slot < SLOTS && vcpu < VCPUS && at(old(self).cells@, slot as int, vcpu as int).bound && good_host(at(old(self).cells@, slot as int, vcpu as int).region.host_rip, at(old(self).cells@, slot as int, vcpu as int).region.host_rsp) ==> r == Ok(()) && at(final(self).cells@, slot as int, vcpu as int).bound && at(final(self).cells@, slot as int, vcpu as int).region.launched && at(final(self).cells@, slot as int, vcpu as int).region.phys == at(old(self).cells@, slot as int, vcpu as int).region.phys && at(final(self).cells@, slot as int, vcpu as int).region.host_rip == at(old(self).cells@, slot as int, vcpu as int).region.host_rip && at(final(self).cells@, slot as int, vcpu as int).region.host_rsp == at(old(self).cells@, slot as int, vcpu as int).region.host_rsp && forall|k: int| 0 <= k < table_len() && k != idx(slot as int, vcpu as int) ==> final(self).cells@[k] == old(self).cells@[k],
    {
        if slot >= SLOTS || vcpu >= VCPUS {
            return Err(VmcsError::BadIndex);
        }
        let i = Self::index_of(slot, vcpu);
        let mut cell = self.cells[i];
        if !cell.bound {
            return Err(VmcsError::NotBound);
        }
        if cell.region.host_rip == 0 || cell.region.host_rsp == 0 {
            return Err(VmcsError::BadHost);
        }
        if !cell.region.launched {
            cell.region.mark_launched();
        }
        self.cells.set(i, cell);
        proof {
            broadcast use vstd::seq::group_seq_axioms;
        }
        Ok(())
    }

    pub fn live_on_vmclear(&mut self, slot: usize, vcpu: usize)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            slot >= SLOTS || vcpu >= VCPUS ==> final(self).cells@ == old(self).cells@,
            slot < SLOTS && vcpu < VCPUS && !at(old(self).cells@, slot as int, vcpu as int).bound ==> final(self).cells@ == old(self).cells@,
            slot < SLOTS && vcpu < VCPUS && at(old(self).cells@, slot as int, vcpu as int).bound ==> !at(final(self).cells@, slot as int, vcpu as int).region.launched && at(final(self).cells@, slot as int, vcpu as int).bound && at(final(self).cells@, slot as int, vcpu as int).region.phys == at(old(self).cells@, slot as int, vcpu as int).region.phys && at(final(self).cells@, slot as int, vcpu as int).region.host_rip == at(old(self).cells@, slot as int, vcpu as int).region.host_rip && at(final(self).cells@, slot as int, vcpu as int).region.host_rsp == at(old(self).cells@, slot as int, vcpu as int).region.host_rsp && forall|k: int| 0 <= k < table_len() && k != idx(slot as int, vcpu as int) ==> final(self).cells@[k] == old(self).cells@[k],
    {
        if slot >= SLOTS || vcpu >= VCPUS {
            return;
        }
        let i = Self::index_of(slot, vcpu);
        let mut cell = self.cells[i];
        if cell.bound {
            cell.region.clear_launched();
            assert(!cell.region.launched);
            self.cells.set(i, cell);
            proof {
                broadcast use vstd::seq::group_seq_axioms;
            }
            assert(self.cells@[i as int] == cell);
        }
    }

    pub fn clear_at(&mut self, i: usize)
        requires
            old(self).inv(),
            i < SLOTS * VCPUS,
        ensures
            final(self).inv(),
            !final(self).cells@[i as int].bound,
            !final(self).cells@[i as int].region.launched,
            forall|k: int| 0 <= k < table_len() && k != i as int ==> final(self).cells@[k] == old(self).cells@[k],
    {
        let mut cell = self.cells[i];
        cell.bound = false;
        cell.region.clear_launched();
        self.cells.set(i, cell);
        proof {
            broadcast use vstd::seq::group_seq_axioms;
        }
    }

    pub fn live_drop_slot(&mut self, slot: usize)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            slot >= SLOTS ==> final(self).cells@ == old(self).cells@,
            slot < SLOTS ==> forall|v: int| 0 <= v < VCPUS as int ==> !at(final(self).cells@, slot as int, v).bound && !at(final(self).cells@, slot as int, v).region.launched,
            slot < SLOTS ==> forall|k: int| 0 <= k < table_len() && (k < idx(slot as int, 0) || k >= idx(slot as int, 0) + (VCPUS as int)) ==> final(self).cells@[k] == old(self).cells@[k],
    {
        if slot >= SLOTS {
            return;
        }
        let b = Self::index_of(slot, 0);
        self.clear_at(b);
        self.clear_at(b + 1);
        self.clear_at(b + 2);
        self.clear_at(b + 3);
    }

    pub fn live_set_host_rsp(
        &mut self,
        slot: usize,
        vcpu: usize,
        host_rsp: u64,
    ) -> (r: Result<(), VmcsError>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            host_rsp == 0 ==> r == Err(VmcsError::BadHost) && final(self).cells@ == old(self).cells@,
            host_rsp != 0 && (slot >= SLOTS || vcpu >= VCPUS) ==> r == Err(VmcsError::BadIndex) && final(self).cells@ == old(self).cells@,
            host_rsp != 0 && slot < SLOTS && vcpu < VCPUS && !at(old(self).cells@, slot as int, vcpu as int).bound ==> r == Err(VmcsError::NotBound) && final(self).cells@ == old(self).cells@,
            host_rsp != 0 && slot < SLOTS && vcpu < VCPUS && at(old(self).cells@, slot as int, vcpu as int).bound ==> r == Ok(()) && at(final(self).cells@, slot as int, vcpu as int).bound && at(final(self).cells@, slot as int, vcpu as int).region.host_rsp == host_rsp && at(final(self).cells@, slot as int, vcpu as int).region.launched == at(old(self).cells@, slot as int, vcpu as int).region.launched && at(final(self).cells@, slot as int, vcpu as int).region.phys == at(old(self).cells@, slot as int, vcpu as int).region.phys && forall|k: int| 0 <= k < table_len() && k != idx(slot as int, vcpu as int) ==> final(self).cells@[k] == old(self).cells@[k],
    {
        if host_rsp == 0 {
            return Err(VmcsError::BadHost);
        }
        if slot >= SLOTS || vcpu >= VCPUS {
            return Err(VmcsError::BadIndex);
        }
        let i = Self::index_of(slot, vcpu);
        let mut cell = self.cells[i];
        if !cell.bound {
            return Err(VmcsError::NotBound);
        }
        let set = cell.region.set_host_rsp(host_rsp);
        if set.is_err() {
            return Err(VmcsError::BadHost);
        }
        self.cells.set(i, cell);
        proof {
            broadcast use vstd::seq::group_seq_axioms;
        }
        Ok(())
    }
}

pub fn theorem_vmcs_bind_rejects_misaligned(
    phys: u64,
    revision: u32,
    host_rip: u64,
    host_rsp: u64,
)
    requires
        !aligned_phys(phys),
{
    let r = VmcsRegion::bind(phys, revision, host_rip, host_rsp);
    assert(r == Err(VmcsError::Misaligned));
}

pub fn theorem_vmcs_bind_rejects_bad_revision(
    phys: u64,
    revision: u32,
    host_rip: u64,
    host_rsp: u64,
)
    requires
        aligned_phys(phys),
        !good_revision(revision),
{
    let r = VmcsRegion::bind(phys, revision, host_rip, host_rsp);
    assert(r == Err(VmcsError::BadRevision));
}

pub fn theorem_vmcs_bind_rejects_bad_host(
    phys: u64,
    revision: u32,
    host_rip: u64,
    host_rsp: u64,
)
    requires
        aligned_phys(phys),
        good_revision(revision),
        !good_host(host_rip, host_rsp),
{
    let r = VmcsRegion::bind(phys, revision, host_rip, host_rsp);
    assert(r == Err(VmcsError::BadHost));
}

pub fn theorem_vmcs_launch_bit_clears_on_vmclear(
    mut t: LiveTable,
    slot: usize,
    vcpu: usize,
)
    requires
        t.inv(),
        slot < SLOTS,
        vcpu < VCPUS,
        t.cells@[idx(slot as int, vcpu as int)].bound,
        t.cells@[idx(slot as int, vcpu as int)].region.host_rip != 0,
        t.cells@[idx(slot as int, vcpu as int)].region.host_rsp != 0,
{
    let r = t.live_on_launch(slot, vcpu);
    assert(r == Ok(()));
    assert(t.cells@[idx(slot as int, vcpu as int)].region.launched);
    assert(t.cells@[idx(slot as int, vcpu as int)].bound);
    t.live_on_vmclear(slot, vcpu);
    assert(!t.cells@[idx(slot as int, vcpu as int)].region.launched);
    assert(t.cells@[idx(slot as int, vcpu as int)].bound);
}

pub fn theorem_vmcs_drop_slot_keeps_other(
    mut t: LiveTable,
    slot: usize,
    other_slot: usize,
    other_vcpu: usize,
)
    requires
        t.inv(),
        slot < SLOTS,
        other_slot < SLOTS,
        other_vcpu < VCPUS,
        slot != other_slot,
{
    let ghost before = t.cells@;
    t.live_drop_slot(slot);
    assert(!at(t.cells@, slot as int, 0).bound);
    assert(!at(t.cells@, slot as int, other_vcpu as int).bound);
    proof {
        lemma_other_index(slot, other_slot, other_vcpu);
    }
    assert(at(t.cells@, other_slot as int, other_vcpu as int) == at(before, other_slot as int, other_vcpu as int));
}

proof fn lemma_other_index(slot: usize, other: usize, ov: usize)
    requires
        slot < SLOTS,
        other < SLOTS,
        ov < VCPUS,
        slot != other,
    ensures
        idx(other as int, ov as int) < idx(slot as int, 0) || idx(other as int, ov as int) >= idx(slot as int, 0) + (VCPUS as int),
{
    if other < slot {
        assert(idx(other as int, ov as int) < idx(slot as int, 0));
    } else {
        assert(other > slot);
        assert(idx(other as int, ov as int) >= idx(slot as int, 0) + (VCPUS as int));
    }
}

} // verus!
