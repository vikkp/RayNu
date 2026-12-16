//! Refines `sched/vcpu.rs`.
//!
//! Release `Vcpu::{make_runnable, enter_running, halt, rearm}` assign the
//! next state. `tear_down` returns `Ok` from `Runnable`, `Running`, and
//! `Halted`, and `Err` from `Created` and `TornDown`. A running vCPU is
//! torn down, not refused. `live_enter`, `live_exit`, `live_halt`,
//! `live_stop`, and `live_stop_slot` are the product table.

use vstd::prelude::*;

verus! {

pub const SLOTS: usize = 4;
pub const VCPUS: usize = 4;

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum VcpuState {
    Created,
    Runnable,
    Running,
    Halted,
    TornDown,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub struct Vcpu {
    pub id: u32,
    pub state: VcpuState,
}

impl Vcpu {
    pub fn new(id: u32) -> (v: Self)
        ensures
            v.id == id,
            v.state == VcpuState::Created,
    {
        Vcpu { id: id, state: VcpuState::Created }
    }

    pub fn make_runnable(&mut self)
        ensures
            final(self).state == VcpuState::Runnable,
            final(self).id == old(self).id,
    {
        self.state = VcpuState::Runnable;
    }

    pub fn enter_running(&mut self)
        ensures
            final(self).state == VcpuState::Running,
            final(self).id == old(self).id,
    {
        self.state = VcpuState::Running;
    }

    pub fn halt(&mut self)
        ensures
            final(self).state == VcpuState::Halted,
            final(self).id == old(self).id,
    {
        self.state = VcpuState::Halted;
    }

    /// Live release body: `Runnable | Running | Halted` become `TornDown`.
    /// `Created` and `TornDown` stay and return `Err`.
    pub fn tear_down(&mut self) -> (r: Result<(), ()>)
        ensures
            (old(self).state == VcpuState::Runnable || old(self).state == VcpuState::Running
                || old(self).state == VcpuState::Halted) ==> r == Ok(()) && final(self).state
                == VcpuState::TornDown,
            (old(self).state == VcpuState::Created || old(self).state == VcpuState::TornDown)
                ==> r == Err(()) && final(self).state == old(self).state,
            final(self).id == old(self).id,
    {
        match self.state {
            VcpuState::Runnable | VcpuState::Running | VcpuState::Halted => {
                self.state = VcpuState::TornDown;
                Ok(())
            },
            VcpuState::Created | VcpuState::TornDown => Err(()),
        }
    }

    pub fn rearm(&mut self)
        ensures
            final(self).state == VcpuState::Runnable,
            final(self).id == old(self).id,
    {
        self.state = VcpuState::Runnable;
    }
}

pub open spec fn can_tear(state: VcpuState) -> bool {
    state == VcpuState::Runnable || state == VcpuState::Running || state == VcpuState::Halted
}

impl Vcpu {
    pub fn drive_running(&mut self)
        ensures
            final(self).state == VcpuState::Running,
            final(self).id == old(self).id,
    {
        match self.state {
            VcpuState::Created => {
                self.make_runnable();
                self.enter_running();
            },
            VcpuState::TornDown => {
                self.rearm();
                self.enter_running();
            },
            VcpuState::Runnable | VcpuState::Halted => {
                self.enter_running();
            },
            VcpuState::Running => {},
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub struct LiveCell {
    pub present: bool,
    pub vcpu: Vcpu,
}

pub open spec fn idx(slot: int, vcpu: int) -> int {
    slot * (VCPUS as int) + vcpu
}

pub open spec fn table_len() -> int {
    (SLOTS as int) * (VCPUS as int)
}

pub open spec fn guest_id(slot: int, vcpu: int) -> int {
    slot * 4 + vcpu
}

pub open spec fn at(cells: Seq<LiveCell>, slot: int, vcpu: int) -> LiveCell {
    cells[idx(slot, vcpu)]
}

pub struct LiveTable {
    pub cells: Vec<LiveCell>,
}

impl LiveTable {
    pub open spec fn inv(&self) -> bool {
        self.cells@.len() == table_len()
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
            assert(slot * VCPUS == (slot - 1) * VCPUS + VCPUS);
        }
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
            let blank = LiveCell { present: false, vcpu: Vcpu::new(0) };
            cells.push(blank);
            n = n + 1;
        }
        LiveTable { cells: cells }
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

    pub fn fresh_id(slot: usize, vcpu: usize) -> (id: u32)
        requires
            slot < SLOTS,
            vcpu < VCPUS,
        ensures
            id as int == guest_id(slot as int, vcpu as int),
    {
        (slot as u32) * 4 + (vcpu as u32)
    }

    pub fn live_enter(&mut self, slot: usize, vcpu: usize)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            slot >= SLOTS || vcpu >= VCPUS ==> final(self).cells@ == old(self).cells@,
            slot < SLOTS && vcpu < VCPUS ==> at(final(self).cells@, slot as int, vcpu as int).present && at(final(self).cells@, slot as int, vcpu as int).vcpu.state == VcpuState::Running && (at(old(self).cells@, slot as int, vcpu as int).present ==> at(final(self).cells@, slot as int, vcpu as int).vcpu.id == at(old(self).cells@, slot as int, vcpu as int).vcpu.id) && (!at(old(self).cells@, slot as int, vcpu as int).present ==> at(final(self).cells@, slot as int, vcpu as int).vcpu.id as int == guest_id(slot as int, vcpu as int)) && forall|k: int| 0 <= k < table_len() && k != idx(slot as int, vcpu as int) ==> final(self).cells@[k] == old(self).cells@[k],
    {
        if slot >= SLOTS || vcpu >= VCPUS {
            return;
        }
        let i = Self::index_of(slot, vcpu);
        let id = Self::fresh_id(slot, vcpu);
        let mut cell = self.cells[i];
        if !cell.present {
            cell.vcpu = Vcpu::new(id);
            cell.present = true;
        }
        cell.vcpu.drive_running();
        assert(cell.vcpu.state == VcpuState::Running);
        assert(cell.present);
        self.cells.set(i, cell);
        proof {
            broadcast use vstd::seq::group_seq_axioms;
        }
        assert(self.cells@[i as int] == cell);
    }

    pub fn live_exit(&mut self, slot: usize, vcpu: usize)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            slot >= SLOTS || vcpu >= VCPUS ==> final(self).cells@ == old(self).cells@,
            slot < SLOTS && vcpu < VCPUS && at(old(self).cells@, slot as int, vcpu as int).present && at(old(self).cells@, slot as int, vcpu as int).vcpu.state == VcpuState::Running ==> at(final(self).cells@, slot as int, vcpu as int).present && at(final(self).cells@, slot as int, vcpu as int).vcpu.state == VcpuState::Halted && at(final(self).cells@, slot as int, vcpu as int).vcpu.id == at(old(self).cells@, slot as int, vcpu as int).vcpu.id && forall|k: int| 0 <= k < table_len() && k != idx(slot as int, vcpu as int) ==> final(self).cells@[k] == old(self).cells@[k],
            slot < SLOTS && vcpu < VCPUS && !(at(old(self).cells@, slot as int, vcpu as int).present && at(old(self).cells@, slot as int, vcpu as int).vcpu.state == VcpuState::Running) ==> final(self).cells@ == old(self).cells@,
    {
        if slot >= SLOTS || vcpu >= VCPUS {
            return;
        }
        let ghost before = self.cells@;
        proof {
            assert(before == old(self).cells@);
        }
        let i = Self::index_of(slot, vcpu);
        let mut cell = self.cells[i];
        let state = cell.vcpu.state;
        let present = cell.present;
        let id_now = cell.vcpu.id;
        proof {
            assert(i as int == idx(slot as int, vcpu as int));
            assert(cell == before[i as int]);
            assert(state == before[i as int].vcpu.state);
            assert(present == before[i as int].present);
            assert(id_now == before[i as int].vcpu.id);
            assert(before == old(self).cells@);
        }
        match state {
            VcpuState::Running => {
            if !present {
                return;
            }
            proof {
                assert(state == VcpuState::Running);
                assert(present);
                assert(before[i as int].vcpu.state == state);
                assert(before[i as int].present == present);
                assert(at(old(self).cells@, slot as int, vcpu as int).vcpu.state == VcpuState::Running);
                assert(at(old(self).cells@, slot as int, vcpu as int).present);
                assert(at(old(self).cells@, slot as int, vcpu as int).vcpu.id == id_now);
            }
            let kept_id = cell.vcpu.id;
            cell.vcpu.halt();
            assert(cell.vcpu.state == VcpuState::Halted);
            assert(cell.present);
            assert(cell.vcpu.id == kept_id);
            self.cells.set(i, cell);
            proof {
                broadcast use vstd::seq::group_seq_axioms;
                assert(before == old(self).cells@);
                assert(self.cells@ == before.update(i as int, cell));
                assert(self.cells@.len() == before.len());
                assert(self.cells@.len() == table_len());
                assert(self.cells@[i as int] == cell);
                assert(i as int == idx(slot as int, vcpu as int));
                assert forall|k: int| 0 <= k < table_len() && k != idx(slot as int, vcpu as int) implies self.cells@[k] == old(self).cells@[k] by {
                    assert(k != i as int);
                    assert(self.cells@[k] == before.update(i as int, cell)[k]);
                    assert(before.update(i as int, cell)[k] == before[k]);
                };
            }
            assert(at(self.cells@, slot as int, vcpu as int).vcpu.state == VcpuState::Halted);
            assert(at(self.cells@, slot as int, vcpu as int).present);
            assert(at(self.cells@, slot as int, vcpu as int).vcpu.id == kept_id);
            assert(at(old(self).cells@, slot as int, vcpu as int).vcpu.id == kept_id);
            assert(forall|k: int| 0 <= k < table_len() && k != idx(slot as int, vcpu as int) ==> self.cells@[k] == old(self).cells@[k]);
            return;
            },
            _ => {},
        }
    }

    pub fn live_halt(&mut self, slot: usize, vcpu: usize)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            slot >= SLOTS || vcpu >= VCPUS ==> final(self).cells@ == old(self).cells@,
            slot < SLOTS && vcpu < VCPUS && at(old(self).cells@, slot as int, vcpu as int).present && at(old(self).cells@, slot as int, vcpu as int).vcpu.state == VcpuState::Running ==> at(final(self).cells@, slot as int, vcpu as int).present && at(final(self).cells@, slot as int, vcpu as int).vcpu.state == VcpuState::Halted && at(final(self).cells@, slot as int, vcpu as int).vcpu.id == at(old(self).cells@, slot as int, vcpu as int).vcpu.id && forall|k: int| 0 <= k < table_len() && k != idx(slot as int, vcpu as int) ==> final(self).cells@[k] == old(self).cells@[k],
            slot < SLOTS && vcpu < VCPUS && !(at(old(self).cells@, slot as int, vcpu as int).present && at(old(self).cells@, slot as int, vcpu as int).vcpu.state == VcpuState::Running) ==> final(self).cells@ == old(self).cells@,
    {
        self.live_exit(slot, vcpu);
    }

    pub fn live_stop(&mut self, slot: usize, vcpu: usize)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            slot >= SLOTS || vcpu >= VCPUS ==> final(self).cells@ == old(self).cells@,
            slot < SLOTS && vcpu < VCPUS ==> at(final(self).cells@, slot as int, vcpu as int).present == at(old(self).cells@, slot as int, vcpu as int).present && at(final(self).cells@, slot as int, vcpu as int).vcpu.id == at(old(self).cells@, slot as int, vcpu as int).vcpu.id && (at(old(self).cells@, slot as int, vcpu as int).present && can_tear(at(old(self).cells@, slot as int, vcpu as int).vcpu.state) ==> at(final(self).cells@, slot as int, vcpu as int).vcpu.state == VcpuState::TornDown) && (at(old(self).cells@, slot as int, vcpu as int).present && !can_tear(at(old(self).cells@, slot as int, vcpu as int).vcpu.state) ==> at(final(self).cells@, slot as int, vcpu as int).vcpu.state == at(old(self).cells@, slot as int, vcpu as int).vcpu.state) && forall|k: int| 0 <= k < table_len() && k != idx(slot as int, vcpu as int) ==> final(self).cells@[k] == old(self).cells@[k],
    {
        if slot >= SLOTS || vcpu >= VCPUS {
            return;
        }
        let i = Self::index_of(slot, vcpu);
        let mut cell = self.cells[i];
        if cell.present {
            let _ = cell.vcpu.tear_down();
            self.cells.set(i, cell);
            proof {
                broadcast use vstd::seq::group_seq_axioms;
            }
            assert(self.cells@[i as int] == cell);
        }
    }

    pub fn live_stop_slot(&mut self, slot: usize)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            slot >= SLOTS ==> final(self).cells@ == old(self).cells@,
            slot < SLOTS ==> forall|v: int| 0 <= v < VCPUS as int ==> at(final(self).cells@, slot as int, v).present == at(old(self).cells@, slot as int, v).present && at(final(self).cells@, slot as int, v).vcpu.id == at(old(self).cells@, slot as int, v).vcpu.id && (at(old(self).cells@, slot as int, v).present && can_tear(at(old(self).cells@, slot as int, v).vcpu.state) ==> at(final(self).cells@, slot as int, v).vcpu.state == VcpuState::TornDown) && (at(old(self).cells@, slot as int, v).present && !can_tear(at(old(self).cells@, slot as int, v).vcpu.state) ==> at(final(self).cells@, slot as int, v).vcpu.state == at(old(self).cells@, slot as int, v).vcpu.state),
            slot < SLOTS ==> forall|os: int, ov: int| 0 <= os < SLOTS as int && 0 <= ov < VCPUS as int && os != slot as int ==> at(final(self).cells@, os, ov) == at(old(self).cells@, os, ov),
    {
        if slot >= SLOTS {
            return;
        }
        self.live_stop(slot, 0);
        self.live_stop(slot, 1);
        self.live_stop(slot, 2);
        self.live_stop(slot, 3);
    }
}

pub fn theorem_vcpu_tear_down_running(mut v: Vcpu)
    requires
        v.state == VcpuState::Running,
{
    let r = v.tear_down();
    assert(r == Ok(()));
    assert(v.state == VcpuState::TornDown);
}

pub fn theorem_vcpu_tear_down_refused_created(mut v: Vcpu)
    requires
        v.state == VcpuState::Created,
{
    let r = v.tear_down();
    assert(r == Err(()));
    assert(v.state == VcpuState::Created);
}

pub fn theorem_vcpu_live_enter_created_runs(mut t: LiveTable, slot: usize, vcpu: usize)
    requires
        t.inv(),
        slot < SLOTS,
        vcpu < VCPUS,
        !at(t.cells@, slot as int, vcpu as int).present || at(t.cells@, slot as int, vcpu as int).vcpu.state == VcpuState::Created,
{
    t.live_enter(slot, vcpu);
    assert(at(t.cells@, slot as int, vcpu as int).present);
    assert(at(t.cells@, slot as int, vcpu as int).vcpu.state == VcpuState::Running);
}

pub fn theorem_vcpu_live_enter_torndown_runs(mut t: LiveTable, slot: usize, vcpu: usize)
    requires
        t.inv(),
        slot < SLOTS,
        vcpu < VCPUS,
        at(t.cells@, slot as int, vcpu as int).present,
        at(t.cells@, slot as int, vcpu as int).vcpu.state == VcpuState::TornDown,
{
    let ghost id = at(t.cells@, slot as int, vcpu as int).vcpu.id;
    t.live_enter(slot, vcpu);
    assert(at(t.cells@, slot as int, vcpu as int).present);
    assert(at(t.cells@, slot as int, vcpu as int).vcpu.state == VcpuState::Running);
    assert(at(t.cells@, slot as int, vcpu as int).vcpu.id == id);
}

pub fn theorem_vcpu_live_stop_slot(
    mut t: LiveTable,
    slot: usize,
    vcpu: usize,
    other_slot: usize,
    other_vcpu: usize,
)
    requires
        t.inv(),
        slot < SLOTS,
        vcpu < VCPUS,
        other_slot < SLOTS,
        other_vcpu < VCPUS,
        slot != other_slot,
        at(t.cells@, slot as int, vcpu as int).present,
        can_tear(at(t.cells@, slot as int, vcpu as int).vcpu.state),
        at(t.cells@, other_slot as int, other_vcpu as int).present,
        at(t.cells@, other_slot as int, other_vcpu as int).vcpu.state == VcpuState::Running,
{
    let ghost other = at(t.cells@, other_slot as int, other_vcpu as int);
    t.live_stop_slot(slot);
    assert(at(t.cells@, slot as int, vcpu as int).vcpu.state == VcpuState::TornDown);
    assert(at(t.cells@, other_slot as int, other_vcpu as int) == other);
}

} // verus!
