//! vCPU state save/restore.
//!
//! Pillar: [V] · Proven Core · VERIFICATION: L0
//! Incomplete save/restore leaks host pointers to guest.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Explicit vCPU runstate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VcpuState {
    Created,
    Runnable,
    Running,
    Halted,
    TornDown,
}

/// Software vCPU control block (registers omitted until M1/M2).
///
/// INVARIANTS:
///   - state transitions follow Created→Runnable→Running↔Halted→TornDown
///   - Host-only fields must never be guest-readable (enforced when regs land)
///
/// VERIFICATION: L0 — see vcpu_spec.rs
#[derive(Clone, Copy)]
pub struct Vcpu {
    pub id: u32,
    state: VcpuState,
}

impl Vcpu {
    pub const fn new(id: u32) -> Self {
        Self {
            id,
            state: VcpuState::Created,
        }
    }

    pub fn state(&self) -> VcpuState {
        self.state
    }

    /// INVARIANTS: Pre Created; Post Runnable
    pub fn make_runnable(&mut self) {
        debug_assert_eq!(self.state, VcpuState::Created);
        self.state = VcpuState::Runnable;
    }

    /// INVARIANTS: Pre Runnable|Halted; Post Running
    pub fn enter_running(&mut self) {
        debug_assert!(matches!(
            self.state,
            VcpuState::Runnable | VcpuState::Halted
        ));
        self.state = VcpuState::Running;
    }

    /// INVARIANTS: Pre Running; Post Halted
    pub fn halt(&mut self) {
        debug_assert_eq!(self.state, VcpuState::Running);
        self.state = VcpuState::Halted;
    }

    /// Kill / tear down a live vCPU (M6.7 fault injection).
    ///
    /// INVARIANTS: Pre Runnable|Running|Halted; Post TornDown.
    /// Created or already TornDown → Err (fail-closed).
    pub fn tear_down(&mut self) -> Result<(), ()> {
        match self.state {
            VcpuState::Runnable | VcpuState::Running | VcpuState::Halted => {
                self.state = VcpuState::TornDown;
                Ok(())
            }
            VcpuState::Created | VcpuState::TornDown => Err(()),
        }
    }

    /// After stop, a later Start of the same slot may run again.
    ///
    /// INVARIANTS: Pre Created|TornDown; Post Runnable.
    pub fn rearm(&mut self) {
        debug_assert!(matches!(
            self.state,
            VcpuState::Created | VcpuState::TornDown
        ));
        self.state = VcpuState::Runnable;
    }
}

/// Product `(slot, vcpu)` table. Matches `guest::slot::MAX_GUESTS` × `MAX_VCPUS`.
const SLOTS: usize = 4;
const VCPUS: usize = 4;
const LIVE_N: usize = SLOTS * VCPUS;

#[derive(Clone, Copy)]
struct Cell {
    present: bool,
    vcpu: Vcpu,
}

impl Cell {
    const fn empty() -> Self {
        Self {
            present: false,
            vcpu: Vcpu::new(0),
        }
    }
}

struct Lock<T> {
    flag: AtomicBool,
    value: UnsafeCell<T>,
}

impl<T> Lock<T> {
    const fn new(value: T) -> Self {
        Self {
            flag: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        while self
            .flag
            .compare_exchange_weak(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            core::hint::spin_loop();
        }
        struct Unlock<'a>(&'a AtomicBool);
        impl Drop for Unlock<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _unlock = Unlock(&self.flag);
        // SAFETY: this flag is the only lock, and this caller holds it.
        // KANI-TARGET: live vCPU table
        f(unsafe { &mut *self.value.get() })
    }
}

// SAFETY: the flag is the mutual exclusion for `value`. `T: Send` so a
// reference can move to another thread while the lock is held.
// KANI-TARGET: live vCPU table
unsafe impl<T: Send> Sync for Lock<T> {}

static LIVE: Lock<[Cell; LIVE_N]> = Lock::new([Cell::empty(); LIVE_N]);

fn index(slot: usize, vcpu: usize) -> Option<usize> {
    if slot >= SLOTS || vcpu >= VCPUS {
        None
    } else {
        Some(slot * VCPUS + vcpu)
    }
}

fn ensure(cell: &mut Cell, slot: usize, vcpu: usize) -> &mut Vcpu {
    if !cell.present {
        cell.vcpu = Vcpu::new((slot as u32) * (VCPUS as u32) + vcpu as u32);
        cell.present = true;
    }
    &mut cell.vcpu
}

/// Real guest entry. `Created` or `TornDown` becomes `Runnable`, then `Running`.
pub fn live_enter(slot: usize, vcpu: usize) {
    let Some(i) = index(slot, vcpu) else {
        return;
    };
    let say = LIVE.with(|cells| {
        let v = ensure(&mut cells[i], slot, vcpu);
        match v.state() {
            VcpuState::Created => {
                v.make_runnable();
                v.enter_running();
                true
            }
            VcpuState::TornDown => {
                v.rearm();
                v.enter_running();
                true
            }
            VcpuState::Runnable | VcpuState::Halted => {
                v.enter_running();
                false
            }
            VcpuState::Running => false,
        }
    });
    if say {
        say_running(slot, vcpu);
    }
}

/// VM exit. `Running` becomes `Halted`. Already halted is unchanged.
pub fn live_exit(slot: usize, vcpu: usize) {
    let Some(i) = index(slot, vcpu) else {
        return;
    };
    LIVE.with(|cells| {
        if !cells[i].present {
            return;
        }
        if cells[i].vcpu.state() == VcpuState::Running {
            cells[i].vcpu.halt();
        }
    });
}

/// `ap_halt_pause`. Same transition as an exit when the vCPU is still running.
pub fn live_halt(slot: usize, vcpu: usize) {
    live_exit(slot, vcpu);
}

/// Guest stop. A later [`live_enter`] rearms from `TornDown`.
pub fn live_stop(slot: usize, vcpu: usize) {
    let Some(i) = index(slot, vcpu) else {
        return;
    };
    LIVE.with(|cells| {
        if cells[i].present {
            let _ = cells[i].vcpu.tear_down();
        }
    });
}

/// Drop every vCPU of `slot` (stop / teardown).
pub fn live_stop_slot(slot: usize) {
    if slot >= SLOTS {
        return;
    }
    for v in 0..VCPUS {
        live_stop(slot, v);
    }
}

pub fn live_state(slot: usize, vcpu: usize) -> Option<VcpuState> {
    let i = index(slot, vcpu)?;
    LIVE.with(|cells| {
        if cells[i].present {
            Some(cells[i].vcpu.state())
        } else {
            None
        }
    })
}

#[cfg(target_os = "uefi")]
fn say_running(slot: usize, vcpu: usize) {
    static SAID: AtomicU32 = AtomicU32::new(0);
    let bit = 1u32 << (slot * VCPUS + vcpu);
    if SAID.fetch_or(bit, Ordering::AcqRel) & bit != 0 {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B23 vcpu running slot=");
    write_u(slot as u64);
    crate::boot::serial::write_str_nowait(" vcpu=");
    write_u(vcpu as u64);
    crate::boot::serial::write_byte_nowait(b'\n');
}

#[cfg(not(target_os = "uefi"))]
fn say_running(_slot: usize, _vcpu: usize) {}

#[cfg(target_os = "uefi")]
fn write_u(mut n: u64) {
    if n == 0 {
        crate::boot::serial::write_byte_nowait(b'0');
        return;
    }
    let mut buf = [0u8; 20];
    let mut i = 20;
    while n > 0 && i > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    for &b in &buf[i..] {
        crate::boot::serial::write_byte_nowait(b);
    }
}

#[cfg(test)]
pub fn reset_live_for_test() {
    LIVE.with(|cells| {
        for cell in cells.iter_mut() {
            *cell = Cell::empty();
        }
    });
}

#[cfg(test)]
#[path = "vcpu_test.rs"]
mod vcpu_test;
