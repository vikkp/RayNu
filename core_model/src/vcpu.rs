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

#[derive(PartialEq, Eq, Clone, Copy)]
pub struct LiveCell {
    pub present: bool,
    pub vcpu: Vcpu,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub struct LiveTable {
    pub cells: [LiveCell; 16],
}

impl LiveTable {
    pub fn empty() -> (t: Self) {
        LiveTable {
            cells: [LiveCell { present: false, vcpu: Vcpu::new(0) }; 16],
        }
    }

    pub fn live_enter(&mut self, slot: usize, vcpu: usize)
        ensures
            slot == 0 && vcpu == 0 && !old(self).cells[0].present ==> final(self).cells[0].present
                && final(self).cells[0].vcpu.state == VcpuState::Running,
    {
        if slot == 0 && vcpu == 0 {
            let mut cell = self.cells[0];
            if !cell.present {
                cell.vcpu = Vcpu::new(0);
                cell.present = true;
            }
            match cell.vcpu.state {
                VcpuState::Created => {
                    cell.vcpu.make_runnable();
                    cell.vcpu.enter_running();
                },
                VcpuState::TornDown => {
                    cell.vcpu.rearm();
                    cell.vcpu.enter_running();
                },
                VcpuState::Runnable | VcpuState::Halted => {
                    cell.vcpu.enter_running();
                },
                VcpuState::Running => {},
            }
            self.cells[0] = cell;
            return;
        }
        if slot >= SLOTS || vcpu >= VCPUS {
            return;
        }
        let i = slot * VCPUS + vcpu;
        if !self.cells[i].present {
            self.cells[i].vcpu = Vcpu::new((slot as u32) * 4 + vcpu as u32);
            self.cells[i].present = true;
        }
        match self.cells[i].vcpu.state {
            VcpuState::Created => {
                self.cells[i].vcpu.make_runnable();
                self.cells[i].vcpu.enter_running();
            },
            VcpuState::TornDown => {
                self.cells[i].vcpu.rearm();
                self.cells[i].vcpu.enter_running();
            },
            VcpuState::Runnable | VcpuState::Halted => {
                self.cells[i].vcpu.enter_running();
            },
            VcpuState::Running => {},
        }
    }

    pub fn live_exit(&mut self, slot: usize, vcpu: usize) {
        if slot >= SLOTS || vcpu >= VCPUS {
            return;
        }
        let i = slot * VCPUS + vcpu;
        assert(i == slot * 4 + vcpu);
        let mut cell = self.cells[i];
        if cell.present && cell.vcpu.state == VcpuState::Running {
            cell.vcpu.halt();
        }
        self.cells[i] = cell;
    }

    pub fn live_halt(&mut self, slot: usize, vcpu: usize) {
        self.live_exit(slot, vcpu);
    }

    pub fn live_stop(&mut self, slot: usize, vcpu: usize)
        ensures
            slot == 0 && vcpu == 0 && old(self).cells[0].present
                && old(self).cells[0].vcpu.state == VcpuState::Running ==> final(self).cells[0].present
                && final(self).cells[0].vcpu.state == VcpuState::TornDown
                && final(self).cells[4] == old(self).cells[4],
            slot == 0 && (vcpu == 1 || vcpu == 2 || vcpu == 3) ==> final(self).cells[0] == old(self).cells[0]
                && final(self).cells[4] == old(self).cells[4],
    {
        if slot == 0 && vcpu == 0 {
            if self.cells[0].present {
                let _ = self.cells[0].vcpu.tear_down();
            }
            return;
        }
        if slot == 0 && (vcpu == 1 || vcpu == 2 || vcpu == 3) {
            if self.cells[vcpu].present {
                let _ = self.cells[vcpu].vcpu.tear_down();
            }
            return;
        }
        if slot >= SLOTS || vcpu >= VCPUS {
            return;
        }
        let i = slot * VCPUS + vcpu;
        if self.cells[i].present {
            let _ = self.cells[i].vcpu.tear_down();
        }
    }

    pub fn live_stop_slot(&mut self, slot: usize)
        ensures
            slot == 0 && old(self).cells[0].present && old(self).cells[0].vcpu.state == VcpuState::Running
                ==> final(self).cells[0].vcpu.state == VcpuState::TornDown
                && final(self).cells[4] == old(self).cells[4],
    {
        if slot == 0 {
            self.live_stop(0, 0);
            self.live_stop(0, 1);
            self.live_stop(0, 2);
            self.live_stop(0, 3);
            return;
        }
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

pub fn theorem_vcpu_live_enter_created_runs(mut t: LiveTable)
    requires
        !t.cells[0].present,
{
    t.live_enter(0, 0);
    assert(t.cells[0].present);
    assert(t.cells[0].vcpu.state == VcpuState::Running);
}

pub fn theorem_vcpu_live_stop_slot(mut t: LiveTable)
    requires
        t.cells[0].present,
        t.cells[0].vcpu.state == VcpuState::Running,
        t.cells[4].present,
        t.cells[4].vcpu.state == VcpuState::Running,
{
    t.live_stop_slot(0);
    assert(t.cells[0].vcpu.state == VcpuState::TornDown);
    assert(t.cells[4].vcpu.state == VcpuState::Running);
}

} // verus!
