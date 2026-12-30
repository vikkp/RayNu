//! B10 pause / resume policy (ADR-021). Outside the Proven Core.
//!
//! Pillar: [Z]
//! Proven Core: **outside** (ADR-002)
//! VERIFICATION: L1 (host tests on the state machine and TSC math)
//!
//! A paused slot stays on (`slot::is_on`) so a Start cannot overwrite it.
//! The scheduler treats Pausing and Paused units as not runnable. Shut down
//! and Reboot are refused while frozen: ACPI SCI cannot run.

use crate::guest::slot::{self, PerGuest, MAX_GUESTS};
use crate::per_guest;
use crate::vmx::fields::CPU_BASED_USE_TSC_OFFSETTING;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};

const ST_RUNNING: u8 = 0;
const ST_PAUSING: u8 = 1;
const ST_PAUSED: u8 = 2;
const ST_STOPPED: u8 = 3;

/// Slot pause state. `Stopped` is the moment Stop lands on a frozen slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseState {
    Running,
    Pausing,
    Paused,
    Stopped,
}

/// Why Pause or Resume does not proceed. HTTP maps these onto 409 bodies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseRefuse {
    Idle,
    AlreadyPaused,
    NotPaused,
    Tsc,
    Firmware,
}

static STATE: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(ST_RUNNING));
/// Accumulated VMCS TSC offset. Reset to 0 on a fresh Start or reboot.
pub static TSC_OFFSET_ACCUM: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// Host TSC recorded when the slot entered Paused.
pub static PAUSE_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static RESUME_ASK: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// Host tests default true. UEFI launch stores whether bit 3 won.
static TSC_OK: AtomicBool = AtomicBool::new(true);
#[cfg(test)]
static FIRMWARE_TEST: AtomicBool = AtomicBool::new(false);

fn code(s: PauseState) -> u8 {
    match s {
        PauseState::Running => ST_RUNNING,
        PauseState::Pausing => ST_PAUSING,
        PauseState::Paused => ST_PAUSED,
        PauseState::Stopped => ST_STOPPED,
    }
}

fn decode(v: u8) -> PauseState {
    match v {
        ST_PAUSING => PauseState::Pausing,
        ST_PAUSED => PauseState::Paused,
        ST_STOPPED => PauseState::Stopped,
        _ => PauseState::Running,
    }
}

/// True when primary proc-based controls kept "use TSC offsetting".
pub fn tsc_offsetting_allowed(primary: u32) -> bool {
    primary & CPU_BASED_USE_TSC_OFFSETTING != 0
}

/// Record whether this guest-UEFI VMCS may pause. Called after VMCS setup.
pub fn note_tsc_offsetting(primary: u32) {
    TSC_OK.store(tsc_offsetting_allowed(primary), Ordering::Release);
}

pub fn tsc_ok() -> bool {
    TSC_OK.load(Ordering::Acquire)
}

/// Guest TSC is host TSC plus the VMCS offset (two's complement).
pub fn guest_tsc(host_tsc: u64, offset: u64) -> u64 {
    host_tsc.wrapping_add(offset)
}

/// Resume offset: `prev.wrapping_sub(resume.wrapping_sub(pause))`.
/// Guest TSC at resume then equals guest TSC at pause, including wrap.
pub fn next_tsc_offset(prev: u64, pause_tsc: u64, resume_tsc: u64) -> u64 {
    prev.wrapping_sub(resume_tsc.wrapping_sub(pause_tsc))
}

/// Wrapping-add `delta` to a non-zero TSC stamp. Zero stays zero.
pub fn shift_tsc_stamp(stamp: u64, delta: u64) -> u64 {
    if stamp == 0 {
        0
    } else {
        stamp.wrapping_add(delta)
    }
}

pub fn state_of(slot: usize) -> PauseState {
    if slot >= MAX_GUESTS {
        return PauseState::Running;
    }
    decode(STATE.of(slot).load(Ordering::Acquire))
}

pub fn is_paused(slot: usize) -> bool {
    matches!(state_of(slot), PauseState::Paused)
}

/// Pausing or Paused: the scheduler must not run this slot.
pub fn frozen(slot: usize) -> bool {
    matches!(
        state_of(slot),
        PauseState::Pausing | PauseState::Paused
    )
}

pub fn pause_pending(slot: usize) -> bool {
    state_of(slot) == PauseState::Pausing
}

pub fn resume_pending(slot: usize) -> bool {
    slot < MAX_GUESTS && RESUME_ASK.of(slot).load(Ordering::Acquire)
}

/// Every slot that is on is Paused. Used by the core-0 idle loop.
pub fn all_on_paused() -> bool {
    let mut any = false;
    for s in 0..MAX_GUESTS {
        if slot::is_on(s) {
            any = true;
            if !is_paused(s) {
                return false;
            }
        }
    }
    any
}

pub fn any_resume_or_stop() -> bool {
    for s in 0..MAX_GUESTS {
        if resume_pending(s) {
            return true;
        }
        if slot::with_slot(s, crate::mgmt::perc_boot_choice::stop_pending) {
            return true;
        }
    }
    false
}

/// Pure transition. `running` is whether the catalog still holds the guest.
pub fn decide_pause(st: PauseState, running: bool, tsc_ok: bool) -> Result<PauseState, PauseRefuse> {
    if !running {
        return Err(PauseRefuse::Idle);
    }
    if !tsc_ok {
        return Err(PauseRefuse::Tsc);
    }
    match st {
        PauseState::Running => Ok(PauseState::Pausing),
        PauseState::Pausing | PauseState::Paused => Err(PauseRefuse::AlreadyPaused),
        PauseState::Stopped => Err(PauseRefuse::Idle),
    }
}

pub fn decide_resume(st: PauseState, running: bool) -> Result<PauseState, PauseRefuse> {
    if !running {
        return Err(PauseRefuse::Idle);
    }
    match st {
        PauseState::Paused => Ok(PauseState::Running),
        _ => Err(PauseRefuse::NotPaused),
    }
}

/// Shut down / Reboot cannot run while the slot is frozen.
pub fn power_refused(st: PauseState) -> bool {
    matches!(st, PauseState::Pausing | PauseState::Paused)
}

pub fn decide_stop(st: PauseState) -> PauseState {
    match st {
        PauseState::Pausing | PauseState::Paused | PauseState::Running => PauseState::Stopped,
        PauseState::Stopped => PauseState::Stopped,
    }
}

fn store(slot: usize, st: PauseState) {
    if slot < MAX_GUESTS {
        STATE.of(slot).store(code(st), Ordering::Release);
    }
}

/// True while this slot is still in RayNu-F / firmware. Linux exits have
/// not started, so Pause cannot freeze a VMCS the firmware loop owns.
pub fn in_firmware_phase(slot: usize) -> bool {
    #[cfg(test)]
    {
        if FIRMWARE_TEST.load(Ordering::Acquire) {
            return true;
        }
    }
    crate::vmx::guest_uefi::slot_in_firmware_phase(slot)
}

/// Latch Pause. Host tests complete to Paused at once (no VMX).
pub fn request_pause(slot: usize, running: bool) -> Result<(), PauseRefuse> {
    if in_firmware_phase(slot) {
        return Err(PauseRefuse::Firmware);
    }
    let _ = decide_pause(state_of(slot), running, tsc_ok())?;
    if slot >= MAX_GUESTS {
        return Err(PauseRefuse::Idle);
    }
    if STATE
        .of(slot)
        .compare_exchange(ST_RUNNING, ST_PAUSING, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(match state_of(slot) {
            PauseState::Pausing | PauseState::Paused => PauseRefuse::AlreadyPaused,
            _ => PauseRefuse::Idle,
        });
    }
    slot::wake(slot);
    #[cfg(not(target_os = "uefi"))]
    {
        complete_pause(slot, 1);
    }
    Ok(())
}

/// Drop a Pause that has not landed. B16 calls this on core 0, which is
/// the only core that completes a pause.
pub fn withdraw_pause(slot: usize) {
    if slot < MAX_GUESTS {
        let _ = STATE
            .of(slot)
            .compare_exchange(ST_PAUSING, ST_RUNNING, Ordering::AcqRel, Ordering::Acquire);
    }
}

#[cfg(test)]
pub fn set_pausing_for_test(slot: usize) {
    store(slot, PauseState::Pausing);
}

/// Latch Resume. Host tests apply the TSC math and return to Running.
pub fn request_resume(slot: usize, running: bool) -> Result<(), PauseRefuse> {
    let _ = decide_resume(state_of(slot), running)?;
    if slot < MAX_GUESTS {
        RESUME_ASK.of(slot).store(true, Ordering::Release);
    }
    slot::wake(slot);
    #[cfg(not(target_os = "uefi"))]
    {
        let _ = complete_resume(slot, 2);
    }
    Ok(())
}

/// Core 0, under GuestLock: record PAUSE_TSC and enter Paused.
pub fn complete_pause(slot: usize, pause_tsc: u64) {
    if slot >= MAX_GUESTS {
        return;
    }
    PAUSE_TSC.of(slot).store(pause_tsc, Ordering::Release);
    store(slot, PauseState::Paused);
    crate::audit_log!(crate::audit::AuditEvent::VmPaused {
        guest_id: slot as u64
    });
}

/// Apply resume TSC math. Returns `delta` so timers can shift.
pub fn complete_resume(slot: usize, resume_tsc: u64) -> u64 {
    if slot >= MAX_GUESTS {
        return 0;
    }
    let pause = PAUSE_TSC.of(slot).load(Ordering::Acquire);
    let prev = TSC_OFFSET_ACCUM.of(slot).load(Ordering::Acquire);
    let delta = resume_tsc.wrapping_sub(pause);
    let next = next_tsc_offset(prev, pause, resume_tsc);
    TSC_OFFSET_ACCUM.of(slot).store(next, Ordering::Release);
    RESUME_ASK.of(slot).store(false, Ordering::Release);
    store(slot, PauseState::Running);
    crate::audit_log!(crate::audit::AuditEvent::VmResumed {
        guest_id: slot as u64
    });
    crate::mgmt::guest_agent::on_b10_resume(slot, delta);
    delta
}

pub fn take_resume(slot: usize) -> bool {
    slot < MAX_GUESTS && RESUME_ASK.of(slot).swap(false, Ordering::AcqRel)
}

/// Stop of a frozen or running slot. Clears pause TSC state.
pub fn note_stopped(slot: usize) {
    if slot >= MAX_GUESTS {
        return;
    }
    store(slot, PauseState::Stopped);
    RESUME_ASK.of(slot).store(false, Ordering::Release);
    PAUSE_TSC.of(slot).store(0, Ordering::Release);
    TSC_OFFSET_ACCUM.of(slot).store(0, Ordering::Release);
}

/// Fresh Start or reboot: offset 0, state Running. B9 TSC stays unchanged.
pub fn reset_on_start(slot: usize) {
    if slot >= MAX_GUESTS {
        return;
    }
    store(slot, PauseState::Running);
    RESUME_ASK.of(slot).store(false, Ordering::Release);
    PAUSE_TSC.of(slot).store(0, Ordering::Release);
    TSC_OFFSET_ACCUM.of(slot).store(0, Ordering::Release);
}

pub fn refuse_body(err: PauseRefuse) -> &'static [u8] {
    match err {
        PauseRefuse::Idle => b"{\"ok\":false,\"reason\":\"idle\"}",
        PauseRefuse::AlreadyPaused => b"{\"ok\":false,\"reason\":\"already_paused\"}",
        PauseRefuse::NotPaused => b"{\"ok\":false,\"reason\":\"not_paused\"}",
        PauseRefuse::Tsc => b"{\"ok\":false,\"reason\":\"tsc\"}",
        PauseRefuse::Firmware => b"{\"ok\":false,\"reason\":\"firmware\"}",
    }
}

#[cfg(test)]
pub fn reset_for_test() {
    TSC_OK.store(true, Ordering::Release);
    FIRMWARE_TEST.store(false, Ordering::Release);
    for s in 0..MAX_GUESTS {
        reset_on_start(s);
        store(s, PauseState::Running);
    }
}

#[cfg(test)]
pub fn set_tsc_ok_for_test(ok: bool) {
    TSC_OK.store(ok, Ordering::Release);
}

#[cfg(test)]
pub fn set_firmware_for_test(on: bool) {
    FIRMWARE_TEST.store(on, Ordering::Release);
}

#[cfg(test)]
#[path = "guest_pause_test.rs"]
mod guest_pause_test;
