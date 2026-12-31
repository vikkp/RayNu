//! Guest scheduler: N product guests on one physical CPU (ADR-022).
//!
//! Pillar: [Z] · Outside the Proven Core.
//!
//! Every guest is the same machine in its own slot ([`crate::guest::slot`]).
//! One guest is in VMX non-root at a time. At the end of each VM exit the
//! exit path asks [`resume`] which guest runs next; a switch saves the
//! leaving guest's CPU state that the VMCS does not hold and loads the next
//! guest's. The exit handlers, the devices and RayNu-F do not know there is
//! more than one guest.
//!
//! INVARIANTS:
//!   - A guest's registers, extended state, debug registers and passthrough
//!     MSRs are loaded from its own context before it enters, and from
//!     nowhere else. A guest never enters with another guest's values.
//!   - A slot is entered only while it is on, and its VMCS is the current
//!     VMCS when it enters.
//!   - The policy ([`pick`]) is pure. It never starves an on guest for more
//!     than [`STARVE_US`] plus one quantum.
//!   - With one guest on, [`resume`] is a plain `VMRESUME` of that guest.
//!
//! What is per guest and what is not: the VMCS holds RIP/RSP/RFLAGS,
//! segments, control registers, DR7 and the VMCS-backed MSRs, so those need
//! no work here. This module carries the rest: GPRs, XMM (saved by the exit
//! trampoline), the XSAVE image, XCR0, CR2, DR0–DR3, DR6, the syscall MSRs
//! the firewall passes to hardware, and the two shadowed MSRs.
//!
//! VERIFICATION: L1 (host tests on the policy and the arithmetic).

use crate::guest::slot::{MAX_GUESTS, MAX_UNITS};

/// Longest a busy guest runs before another runnable guest gets the CPU.
pub const QUANTUM_US: u64 = 2_000;
/// A halted guest with no known work still runs this often. It is the
/// backstop for an event the scheduler cannot see (a paced console byte,
/// a device timer inside the guest's own exit path).
pub const STARVE_US: u64 = 10_000;
/// A guest that leaves the CPU on its own is booted again this many times
/// for each operator Start.
pub const RESTARTS_PER_START: u32 = 1;
/// One XSAVE image per slot. AVX-512 needs about 2.7 KiB and AMX about
/// 11 KiB; a CPU that reports more than this runs one guest at a time.
pub const XSAVE_AREA_BYTES: usize = 16 * 1024;
/// Chunk size of the leftover-DRAM bump the extra slots are built from.
pub const ARENA_CHUNK_BYTES: u64 = 2 * 1024 * 1024;
/// Smallest report-RAM a second guest is built with (448 MiB + the slab).
pub const SLOT_MIN_REPORT_CHUNKS: u64 = 224;
/// Install disk a nested (no PERC) extra slot gets from the bump.
pub const NESTED_SLOT_DISK_BYTES: u64 = 256 * 1024 * 1024;
/// Period of the COM2 status line while guests share the CPU.
pub const BEAT_US: u64 = 30_000_000;

/// What the scheduler knows about a guest that is not on the CPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Other {
    /// Launched and not yet left.
    pub on: bool,
    /// It was idle (HLT with nothing to deliver) when it left the CPU.
    pub halted: bool,
    /// Something is waiting for it: an interrupt, a Stop, a device event.
    pub work: bool,
    /// TSC ticks since it left the CPU.
    pub waited_tsc: u64,
    /// Pausing or Paused. `slot::is_on` stays true; this unit is not runnable.
    pub paused: bool,
}

/// Outcome of [`pick`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Stay,
    Switch(usize),
}

/// A guest off the CPU that should get it now.
pub fn runnable(o: Other, starve_tsc: u64) -> bool {
    o.on && !o.paused && (!o.halted || o.work || o.waited_tsc >= starve_tsc)
}

/// True when `core` has at least one unit that `unit_runnable` accepts
/// and that is assigned to `core`.
pub fn any_runnable_on_core(
    core: usize,
    assigned: impl FnMut(usize) -> usize,
    unit_runnable: impl FnMut(usize) -> bool,
) -> bool {
    find_runnable_on_core(core, assigned, unit_runnable).is_some()
}

/// First unit on `core` that `unit_runnable` accepts.
pub fn find_runnable_on_core(
    core: usize,
    mut assigned: impl FnMut(usize) -> usize,
    mut unit_runnable: impl FnMut(usize) -> bool,
) -> Option<usize> {
    (0..MAX_UNITS).find(|&u| assigned(u) == core && unit_runnable(u))
}

/// After `cur` leaves, the next on slot that is not frozen.
pub fn next_runnable_after_leave(
    cur: usize,
    mut is_on: impl FnMut(usize) -> bool,
    mut frozen: impl FnMut(usize) -> bool,
) -> Option<usize> {
    (0..MAX_GUESTS).find(|&s| s != cur && is_on(s) && !frozen(s))
}

/// Which unit runs next. A unit is `(slot, vcpu)` (ADR-023).
///
/// A busy unit keeps the CPU for one quantum and `other` is not called.
/// After that, or when the unit is idle, the units are asked in
/// round-robin order starting after `cur` and the first runnable one wins.
/// A 4-vCPU guest has four units to a 1-vCPU guest's one.
///
/// INVARIANTS:
///   - Never returns `Switch(cur)`.
///   - Returns `Stay` when no other unit is runnable.
pub fn pick(
    cur: usize,
    cur_idle: bool,
    slice_used_tsc: u64,
    quantum_tsc: u64,
    starve_tsc: u64,
    mut other: impl FnMut(usize) -> Other,
) -> Pick {
    if !cur_idle && slice_used_tsc < quantum_tsc {
        return Pick::Stay;
    }
    for k in 1..MAX_UNITS {
        let u = (cur + k) % MAX_UNITS;
        if runnable(other(u), starve_tsc) {
            return Pick::Switch(u);
        }
    }
    Pick::Stay
}

/// [`pick`] limited to the units whose home is `core`. A unit homed
/// elsewhere is invisible, so a core does not run another core's vCPU.
pub fn pick_on_core(
    core: usize,
    cur: usize,
    cur_idle: bool,
    slice_used_tsc: u64,
    quantum_tsc: u64,
    starve_tsc: u64,
    mut other: impl FnMut(usize) -> Other,
    mut home: impl FnMut(usize) -> usize,
) -> Pick {
    pick(
        cur,
        cur_idle,
        slice_used_tsc,
        quantum_tsc,
        starve_tsc,
        |u| {
            if home(u) == core {
                other(u)
            } else {
                Other::default()
            }
        },
    )
}

/// [`pick_on_core`] under B18 CPU caps. A throttled unit is deferred until
/// its window ends. When `cur` is throttled it gives the CPU up at once,
/// and `Stay` means no unthrottled unit on `core` is runnable.
///
/// INVARIANTS:
///   - Never returns `Switch(u)` for a throttled `u`.
///   - With no unit throttled the answer is that of [`pick_on_core`].
pub fn pick_capped(
    core: usize,
    cur: usize,
    cur_idle: bool,
    slice_used_tsc: u64,
    quantum_tsc: u64,
    starve_tsc: u64,
    mut other: impl FnMut(usize) -> Other,
    mut home: impl FnMut(usize) -> usize,
    mut throttled: impl FnMut(usize) -> bool,
) -> Pick {
    let yield_now = cur_idle || throttled(cur);
    pick_on_core(core, cur, yield_now, slice_used_tsc, quantum_tsc, starve_tsc, |u| {
        if throttled(u) {
            Other::default()
        } else {
            other(u)
        }
    }, &mut home)
}

/// What core 0's park does on one pass for a unit a CPU cap holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    /// An ordinary idle park.
    Free,
    /// Keep waiting.
    Wait,
    /// The window ended. Run the unit.
    Release,
}

pub fn hold_step(held: bool, still_throttled: bool) -> Hold {
    match (held, still_throttled) {
        (false, _) => Hold::Free,
        (true, true) => Hold::Wait,
        (true, false) => Hold::Release,
    }
}

/// An AP keeps `unit` parked, without reloading its context, while a CPU
/// cap holds it and no other unit assigned to `core` is ready to run.
/// `sibling` describes another unit. One that is throttled, frozen, or
/// handed back to core 0 (I5) is passed as not runnable.
pub fn hold_continues(
    core: usize,
    unit: usize,
    held: bool,
    starve_tsc: u64,
    mut home: impl FnMut(usize) -> usize,
    mut throttled: impl FnMut(usize) -> bool,
    mut sibling: impl FnMut(usize) -> Other,
) -> bool {
    held && !(0..MAX_UNITS).any(|u| {
        u != unit && home(u) == core && !throttled(u) && runnable(sibling(u), starve_tsc)
    })
}

/// TSC ticks in `us` microseconds. `tsc_hz == 0` uses `fallback_hz`.
pub fn us_to_tsc(us: u64, tsc_hz: u64, fallback_hz: u64) -> u64 {
    let hz = if tsc_hz == 0 { fallback_hz } else { tsc_hz };
    hz.saturating_mul(us) / 1_000_000
}

/// VMX-preemption-timer ticks in one quantum. Never zero.
pub fn quantum_ticks(tsc_hz: u64, fallback_hz: u64, shift: u32) -> u32 {
    let tsc = us_to_tsc(QUANTUM_US, tsc_hz, fallback_hz);
    (tsc >> shift.min(31)).clamp(1, u64::from(u32::MAX)) as u32
}

/// The guest is idle: it executed HLT and this resume delivers nothing.
/// Linux HLT exits are skipped, so an idle guest returns here at once;
/// that is the moment another guest can have the CPU.
pub fn guest_idle(exit_was_hlt: bool, entry_intr_info: u64) -> bool {
    exit_was_hlt && (entry_intr_info & (1 << 31)) == 0
}

/// Core 0 may park a post-EBS halted vCPU instead of immediately
/// `VMRESUME`ing the `HLT`. Firmware (`raynu_f_mode`) and a second
/// runnable unit on core 0 stay on the existing resume path.
///
/// True only when `core == 0 && idle && linux_handoff && !raynu_f_mode
/// && !has_other_runnable_on_core0`.
pub fn core0_should_halt_park(
    core: usize,
    idle: bool,
    linux_handoff: bool,
    raynu_f_mode: bool,
    has_other_runnable_on_core0: bool,
) -> bool {
    core == 0 && idle && linux_handoff && !raynu_f_mode && !has_other_runnable_on_core0
}

/// Preemption-timer value for a resume while more than one guest is on.
///
/// Returns `(value, paced, due)`. `paced` exits are scheduling (or UART
/// pace) ticks only: they step no HPET and raise no PIT. `due` is the TSC
/// at which the guest's nominal HPET/PIT tick is owed.
///
/// A guest that was off the CPU when its nominal tick came due gets it at
/// once (`value == 1`, not paced) instead of losing it: with one guest the
/// tick is lost only when the host itself ran past it, with two it would
/// be lost every time the deadline fell in the other guest's quantum.
///
/// INVARIANTS:
///   - `value >= 1` and `value <= reload`.
///   - `value <= quantum` whenever `paced`.
pub fn shared_preempt_arm(
    reload: u32,
    prev_due: u64,
    now: u64,
    shift: u32,
    real_tick: bool,
    uart_pace: Option<u32>,
    quantum: u32,
) -> (u32, bool, u64) {
    let reload = reload.max(1);
    if prev_due != 0 && now >= prev_due && !real_tick {
        return (1, false, prev_due);
    }
    let period = u64::from(reload) << shift.min(31);
    let due = if prev_due == 0 || now >= prev_due {
        now.wrapping_add(period)
    } else {
        prev_due
    };
    let pace = uart_pace.map_or(quantum, |u| u.min(quantum)).max(1);
    let remaining = if due > now {
        ((due - now) >> shift.min(31)).min(u64::from(reload)) as u32
    } else {
        0
    };
    if remaining > pace {
        (pace, true, due)
    } else {
        (remaining.max(1), false, due)
    }
}

/// What happens to a guest that left the CPU while another is still on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    /// The operator stopped it (or it powered itself off). It stays off.
    StayOff,
    /// It left on its own. Boot it again.
    Restart,
    /// It left on its own again. It is marked off; Start boots it.
    Off,
}

pub fn leave_plan(operator_stopped: bool, restarts: u32) -> Leave {
    if operator_stopped {
        Leave::StayOff
    } else if restarts < RESTARTS_PER_START {
        Leave::Restart
    } else {
        Leave::Off
    }
}

/// The CPU's largest XSAVE image fits a slot's area.
pub fn xsave_fits(cpuid_d0_ecx: u32) -> bool {
    cpuid_d0_ecx as usize <= XSAVE_AREA_BYTES && cpuid_d0_ecx >= 576
}

/// 2 MiB chunks an extra slot needs besides its report-RAM and its disk:
/// the low-RAM slab, a private flash image, the HPET sink, the hole-zero
/// page, the MMIO scratch pool, and one chunk of 4 KiB table pages.
pub fn slot_overhead_chunks(low_ram_bytes: u64, flash_bytes: u64, scratch_slots: u64) -> u64 {
    let c = ARENA_CHUNK_BYTES;
    low_ram_bytes.div_ceil(c) + flash_bytes.div_ceil(c) + 1 + 1 + scratch_slots + 1
}

/// Report-RAM chunks an extra slot is built with, or `None` when the bump
/// cannot hold the smallest guest.
pub fn slot_report_chunks(
    arena_chunks: u64,
    overhead_chunks: u64,
    disk_chunks: u64,
    want_chunks: u64,
) -> Option<u64> {
    let left = arena_chunks.checked_sub(overhead_chunks + disk_chunks)?;
    if left < SLOT_MIN_REPORT_CHUNKS {
        return None;
    }
    Some(left.min(want_chunks))
}

/// Why a slot must not be launched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchBlock {
    /// vCPU index still marked up.
    Up(usize),
    /// vCPU index assigned to a core other than 0.
    Assigned(usize, u8),
    /// vCPU index whose VMCS is active on `core`.
    Homed(usize, u8),
}

/// A slot may be launched only when every unit is down, not assigned away
/// from core 0, and not homed on any core. `home[v] == 0xFF` means not homed.
pub fn launch_block(up_mask: u8, assigned: &[u8], home: &[u8]) -> Option<LaunchBlock> {
    let n = assigned.len().min(home.len()).min(4);
    for v in 0..n {
        if up_mask & (1u8 << v) != 0 {
            return Some(LaunchBlock::Up(v));
        }
        if assigned[v] != 0 {
            return Some(LaunchBlock::Assigned(v, assigned[v]));
        }
        if home[v] != 0xFF {
            return Some(LaunchBlock::Homed(v, home[v]));
        }
    }
    None
}

/// Scheduler booted the guest again after the guest left on its own.
pub const RESTART_SCHEDULER: u8 = 1;
/// Guest asked to reboot (CF9 / keyboard / ACPI reset).
pub const RESTART_REBOOT: u8 = 2;

/// `VmStarted` is the operator Start and autostart. A restart the
/// hypervisor performs on its own is `GuestRestarted`.
pub fn start_audit_is_vm_started(operator_or_autostart: bool) -> bool {
    operator_or_autostart
}

/// The VMCS last ran on another core, or has not been launched on this one.
/// The next entry is `VMLAUNCH`. `NO_CORE` counts: that is a VMCLEAR.
pub fn moved_vmcs_needs_launch(prev_home: usize, core: usize) -> bool {
    prev_home != core
}

/// Rewrite `HOST_RSP` for this core. A VMCS recalled from somewhere else
/// still names that core's stack, including when this core is core 0.
/// With more than one core online, every load rewrites it.
pub fn rewrite_host_rsp(prev_home: usize, core: usize, online: usize) -> bool {
    prev_home != core || online > 1
}

/// SPA Stop is taken on core 0, and on a non-zero core when that exit is
/// vCPU 0. A later vCPU leaves the flag for vCPU 0.
pub fn take_stop_on_exit(remote: bool, vcpu: usize) -> bool {
    !remote || vcpu == 0
}

/// Recall and a home hand-off still have the exit image in the stub.
/// Halt-pause already copied it.
pub fn save_context_before_clear(already_saved: bool) -> bool {
    !already_saved
}

/// vCPU of a slot that core 0 may `VMPTRLD`.
///
/// `assigned[v]` is the core that holds vCPU `v` (0 is core 0). vCPU 0
/// first, then any later vCPU still on core 0. `None` when every started
/// vCPU sits on another core: the caller recalls vCPU 0.
pub fn home_vcpu(up_mask: u8, assigned: &[u8]) -> Option<usize> {
    let n = assigned.len().min(4);
    if up_mask & 1 != 0 && assigned.first().copied().unwrap_or(1) == 0 {
        return Some(0);
    }
    for v in 1..n {
        if up_mask & (1u8 << v) != 0 && assigned[v] == 0 {
            return Some(v);
        }
    }
    None
}

/// Saved vCPU context. Compiled on the host too, so the B16 snapshot codec
/// below walks the same storage the scheduler switches.
mod ctx {
    use super::XSAVE_AREA_BYTES;
    use crate::guest::slot::{PerGuest, PerVcpu, PerVcpuCell};
    use crate::{per_guest, per_vcpu, per_vcpu_cell};
    use core::sync::atomic::{AtomicBool, AtomicU64};

    pub(super) const APIC_BASE_RESET: u64 = 0xFEE0_0000 | (1 << 11);
    pub(super) const DR6_RESET: u64 = 0xFFFF_0FF0;
    pub(super) const MXCSR_RESET: u32 = 0x1F80;

    #[repr(C, align(64))]
    pub(super) struct XsaveArea(pub(super) [u8; XSAVE_AREA_BYTES]);

    /// CPU state of a guest that is off the CPU and that its VMCS does not
    /// hold.
    pub(super) struct VcpuCtx {
        pub(super) gpr: [u64; 15],
        pub(super) xmm: [u8; 256],
        pub(super) cr2: u64,
        pub(super) dr: [u64; 4],
        pub(super) dr6: u64,
        pub(super) msr: [u64; 5],
        pub(super) tsc_aux: u64,
        pub(super) spec_ctrl: u64,
        pub(super) apic_base: u64,
        pub(super) xcr0: u64,
    }

    pub(super) static CTX: PerVcpuCell<VcpuCtx> = per_vcpu_cell!(VcpuCtx {
        gpr: [0; 15],
        xmm: [0; 256],
        cr2: 0,
        dr: [0; 4],
        dr6: DR6_RESET,
        msr: [0; 5],
        tsc_aux: 0,
        spec_ctrl: 0,
        apic_base: APIC_BASE_RESET,
        xcr0: 1,
    });
    pub(super) static XSAVE: PerVcpuCell<XsaveArea> = per_vcpu_cell!(XsaveArea([0; XSAVE_AREA_BYTES]));

    /// The vCPU was idle when it left the CPU.
    pub(super) static HALTED: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
    /// TSC when the vCPU left the CPU.
    pub(super) static OFF_TSC: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(0));
    /// TSC when this guest last left the CPU for another guest.
    pub(super) static SLOT_OFF_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
    /// TSC ticks the guest has spent off the CPU while another guest ran.
    pub(super) static AWAY_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
    /// TSC ticks the vCPU has held the CPU while it shared it.
    pub(super) static RUN_TSC: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(0));
}

/// `(XCR0 mask, XSAVE bytes)` this CPU switches. The host build has no
/// guest XSAVE, so it uses a fixed x87+SSE+AVX layout.
fn snap_xsave_shape() -> (u64, usize) {
    #[cfg(target_os = "uefi")]
    {
        // SAFETY: CPUID leaf 0xD is architectural on a CPU that has XSAVE.
        // KANI-TARGET: snapshot CPUID.0xD read (outside Proven Core).
        let r = unsafe { crate::arch::cpu::cpuid(0xD, 0) };
        let mask = ((u64::from(r.edx) << 32) | u64::from(r.eax)) | 1;
        (mask, (r.ecx as usize).clamp(576, XSAVE_AREA_BYTES))
    }
    #[cfg(not(target_os = "uefi"))]
    {
        (0x7, 832)
    }
}

/// Guests run 4-level paging (CPUID hides LA57), so `WRMSR` takes 48 bits.
const SNAP_VA_BITS: u32 = 48;

/// True when `v` is canonical for a `bits`-wide linear address.
pub fn snap_canonical(v: u64, bits: u32) -> bool {
    let shift = 64 - bits.clamp(1, 63);
    (((v << shift) as i64) >> shift) as u64 == v
}

/// `XSETBV` accepts `xcr0` (Intel SDM Vol. 1 §13.3): x87 set, AVX needs
/// SSE, MPX bits pair, AVX-512 bits group and need AVX, AMX bits pair.
pub fn snap_xcr0_ok(xcr0: u64, mask: u64) -> bool {
    let group = |g: u64| xcr0 & g == 0 || xcr0 & g == g;
    xcr0 & 1 == 1
        && xcr0 & !mask == 0
        && (xcr0 & 0x4 == 0 || xcr0 & 0x2 != 0)
        && group(0x18)
        && group(0xE0)
        && (xcr0 & 0xE0 == 0 || xcr0 & 0x6 == 0x6)
        && group(0x6_0000)
}

/// `XRSTOR` accepts this standard-form image (Intel SDM Vol. 1 §13.4.2,
/// §13.8.1): no reserved MXCSR bit, XSTATE_BV inside XCR0, and the rest of
/// the 64-byte XSAVE header (bytes 520..576) zero.
pub fn snap_xsave_ok(img: &[u8], mask: u64) -> bool {
    if img.len() < 576 {
        return false;
    }
    let mxcsr = u32::from_le_bytes([img[24], img[25], img[26], img[27]]);
    let mut bv = [0u8; 8];
    bv.copy_from_slice(&img[512..520]);
    mxcsr & 0xFFFF_0000 == 0
        && u64::from_le_bytes(bv) & !mask == 0
        && img[520..576].iter().all(|&b| b == 0)
}

crate::devices::snap_codec::snap_hooks!(b"SCHD");

/// B16: `CTX`, `XSAVE`, `HALTED`, `RUN_TSC`, `OFF_TSC`, and `AWAY_TSC` of
/// the current slot. `switch_in` loads these into host registers, so every
/// value that could fault in VMX root is checked first.
fn snap_walk(io: &mut crate::devices::snap_codec::SnapIo<'_>) {
    use crate::devices::snap_codec::{snap_a, snap_f};
    use crate::guest::slot;
    let s = slot::current();
    let (mask, len) = snap_xsave_shape();
    let va = SNAP_VA_BITS;
    io.same(mask);
    io.same(len);
    snap_a!(io, ctx::SLOT_OFF_TSC.of(s), ctx::AWAY_TSC.of(s));
    for v in 0..slot::MAX_VCPUS {
        snap_a!(io, ctx::HALTED.at(s, v), ctx::RUN_TSC.at(s, v), ctx::OFF_TSC.at(s, v));
        // SAFETY: the slot is paused with every vCPU switched out and
        // GuestLock[slot] held. Host tests are serialized.
        // KANI-TARGET: scheduler snapshot walk (outside Proven Core).
        let (c, area) = unsafe { (&mut *ctx::CTX.p_at(s, v), &mut (*ctx::XSAVE.p_at(s, v)).0) };
        snap_f!(io, c.gpr, c.cr2, c.dr, c.dr6, c.tsc_aux, c.spec_ctrl, c.apic_base);
        io.bytes(&mut c.xmm);
        // STAR, LSTAR, CSTAR, SFMASK, KERNEL_GS_BASE (SDM Vol. 4 ch. 2).
        io.f(&mut c.msr[0]);
        io.fv(&mut c.msr[1], |m| snap_canonical(m, va));
        io.fv(&mut c.msr[2], |m| snap_canonical(m, va));
        io.fv(&mut c.msr[3], |m| m >> 32 == 0);
        io.fv(&mut c.msr[4], |m| snap_canonical(m, va));
        io.fv(&mut c.xcr0, |x| snap_xcr0_ok(x, mask));
        if let Some(img) = io.peek_bytes(len) {
            io.require(snap_xsave_ok(img, mask));
        }
        io.bytes(&mut area[..len]);
    }
}

#[cfg(test)]
pub fn snap_poke_for_test(s: usize, v: usize, val: u64) {
    // SAFETY: serialized host test.
    unsafe {
        let c = &mut *ctx::CTX.p_at(s, v);
        c.gpr[3] = val;
        c.xmm[17] = val as u8;
        (*ctx::XSAVE.p_at(s, v)).0[600] = val as u8;
    }
}

#[cfg(test)]
pub fn snap_peek_for_test(s: usize, v: usize) -> u64 {
    // SAFETY: serialized host test.
    unsafe { (*ctx::CTX.p_at(s, v)).gpr[3] }
}

#[cfg(test)]
mod snap_test {
    use super::*;
    use crate::guest::slot;
    use core::sync::atomic::Ordering;

    #[test]
    fn sched_snapshot_round_trips() {
        slot::with_slot(2, || {
            snap_poke_for_test(2, 1, 0x1234);
            ctx::HALTED.at(2, 1).store(true, Ordering::Release);
            ctx::RUN_TSC.at(2, 1).store(10, Ordering::Release);
            ctx::OFF_TSC.at(2, 1).store(20, Ordering::Release);
            ctx::AWAY_TSC.of(2).store(30, Ordering::Release);
            let n = crate::devices::snap_codec::testkit::round_trip(
                snapshot_save,
                snapshot_check,
                snapshot_restore,
                || {
                    snap_poke_for_test(2, 1, 0);
                    ctx::HALTED.at(2, 1).store(false, Ordering::Release);
                    ctx::AWAY_TSC.of(2).store(0, Ordering::Release);
                },
            );
            assert_eq!(snap_peek_for_test(2, 1), 0x1234);
            assert_eq!(ctx::AWAY_TSC.of(2).load(Ordering::Acquire), 30);
            let mut rec = vec![0u8; n];
            // SAFETY: serialized host test.
            unsafe { (*ctx::CTX.p_at(2, 0)).msr[1] = 0x0001_0000_0000_0000 };
            snapshot_save(&mut rec).unwrap();
            // SAFETY: serialized host test.
            unsafe { (*ctx::CTX.p_at(2, 0)).msr[1] = 0 };
            assert!(!snapshot_restore(&rec), "non-canonical LSTAR would #GP the host");
        });
    }

    #[test]
    fn sched_snapshot_guards_xsave() {
        assert!(snap_xcr0_ok(0x7, 0xE7));
        assert!(snap_xcr0_ok(0xE7, 0xE7));
        assert!(!snap_xcr0_ok(0x5, 0xE7));
        assert!(!snap_xcr0_ok(0x27, 0xE7));
        assert!(!snap_xcr0_ok(0x207, 0xE7));
        let mut img = [0u8; 832];
        assert!(snap_xsave_ok(&img, 7));
        img[26] = 1;
        assert!(!snap_xsave_ok(&img, 7));
        img[26] = 0;
        img[512] = 0x20;
        assert!(!snap_xsave_ok(&img, 7));
        img[512] = 0;
        img[527] = 0x80;
        assert!(!snap_xsave_ok(&img, 7));
        img[527] = 0;
        for i in [536, 575] {
            img[i] = 1;
            assert!(!snap_xsave_ok(&img, 7), "reserved header byte {i}");
            img[i] = 0;
        }
        img[576] = 1;
        assert!(snap_xsave_ok(&img, 7), "extended state starts after the header");
    }
}

#[cfg(target_os = "uefi")]
pub(super) use hw::*;

#[cfg(target_os = "uefi")]
mod hw {
    use super::*;
    use crate::arch::cpu;
    use crate::audit::AuditEvent;
    use crate::audit_log;
    use crate::boot::serial;
    use crate::guest::slot::{self, PerGuest, PerVcpu, PerVcpuCell};
    use crate::mgmt::guest_quota;
    use crate::sched::msr_firewall;
    use crate::vmx::ops;
    use crate::{per_guest, per_vcpu};
    use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};

    const MSR_STAR: u32 = 0xC000_0081;
    const MSR_LSTAR: u32 = 0xC000_0082;
    const MSR_CSTAR: u32 = 0xC000_0083;
    const MSR_SFMASK: u32 = 0xC000_0084;
    const MSR_KERNEL_GS_BASE: u32 = 0xC000_0102;
    const MSR_TSC_AUX: u32 = 0xC000_0103;
    const MSR_SPEC_CTRL: u32 = 0x48;
    const MSR_APIC_BASE: u32 = 0x1B;
    const MSR_PRED_CMD: u32 = 0x49;
    /// Syscall-path MSRs the firewall passes to hardware (`HostPassthrough`).
    const PASS_MSRS: [u32; 5] = [
        MSR_STAR,
        MSR_LSTAR,
        MSR_CSTAR,
        MSR_SFMASK,
        MSR_KERNEL_GS_BASE,
    ];
    use super::ctx::*;

    /// Times the guest was booted again since the operator's Start.
    static RESTARTS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
    /// The pending start is the scheduler's own restart, not the operator.
    static AUTO_RESTART: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
    static RESTART_REASON: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(0));
    /// The guest takes COM2 when it launches (an operator Start).
    static TAKE_CONSOLE: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
    /// TSC when the guest on this core got the CPU. `load` and `store` keep
    /// the call text; the word is chosen by [`crate::arch::host_smp::this_core`].
    struct SliceClock;
    impl SliceClock {
        fn load(&self, _order: Ordering) -> u64 {
            let i = crate::arch::host_smp::this_core()
                .min(crate::arch::host_smp::MAX_CORES - 1);
            SLICE_CLOCKS[i].load(Ordering::Acquire)
        }
        fn store(&self, val: u64, _order: Ordering) {
            let i = crate::arch::host_smp::this_core()
                .min(crate::arch::host_smp::MAX_CORES - 1);
            SLICE_CLOCKS[i].store(val, Ordering::Release);
        }
    }
    /// TSC when the guest on this core got the CPU. One word per host core.
    static SLICE_START: SliceClock = SliceClock;
    static SLICE_CLOCKS: [AtomicU64; crate::arch::host_smp::MAX_CORES] =
        [const { AtomicU64::new(0) }; crate::arch::host_smp::MAX_CORES];
    /// Lab only (`twoguest.txt`): slot + 1 that boots the retained product
    /// ISO beside slot 0. Zero when nothing is asked. Nested QEMU has no
    /// PERC catalog to start a second guest from.
    static LAB_START: AtomicUsize = AtomicUsize::new(0);
    /// Lab only: slot + 1 that is started once more after it powers off,
    /// so nested QEMU runs "one guest leaves, the other keeps running"
    /// and "Start of a slot that already has a machine".
    static LAB_AGAIN: AtomicUsize = AtomicUsize::new(0);
    static SWITCHES: AtomicU64 = AtomicU64::new(0);
    static SWITCH_LOGGED: AtomicBool = AtomicBool::new(false);
    /// Printed once when a switch stays inside one slot (vCPUs share the core).
    static VCPU_SHARE_LOGGED: AtomicBool = AtomicBool::new(false);
    /// The scheduler is booting this slot and it has not entered yet. A
    /// leave in that window is a launch that failed.
    static LAUNCHING: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
    /// Unit + 1 that a B18 CPU cap holds in this core's park. 0 when none.
    /// Each core writes its own word.
    static QUOTA_HOLD: [AtomicUsize; crate::arch::host_smp::MAX_CORES] =
        [const { AtomicUsize::new(0) }; crate::arch::host_smp::MAX_CORES];
    /// Times the vCPU was given the CPU by a switch.
    static RUNS: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(0));
    /// TSC of the last shared-CPU status line.
    static BEAT_TSC: AtomicU64 = AtomicU64::new(0);

    /// Ask for the lab second guest. Host tests and iron never call this.
    pub fn request_lab_start(slot: usize) {
        if slot != 0 && slot < MAX_GUESTS {
            LAB_START.store(slot + 1, Ordering::Release);
            LAB_AGAIN.store(slot + 1, Ordering::Release);
            slot::with_slot(
                slot,
                crate::devices::guest_serial_answer::lab_power_off_after_prove,
            );
        }
    }

    /// Guest switches since boot.
    pub fn switches() -> u64 {
        SWITCHES.load(Ordering::Acquire)
    }

    /// The TSC with the current guest's time off the CPU taken out.
    ///
    /// A watchdog that asks "has this guest been quiet for N ticks" must
    /// not count the ticks another guest ran. With one guest this is `now`.
    pub fn guest_tsc(now: u64) -> u64 {
        now.wrapping_sub(AWAY_TSC.load(Ordering::Acquire))
    }

    /// A slot has a Start waiting. The idle loop boots it.
    pub fn start_waiting() -> bool {
        pending_start(MAX_GUESTS).is_some()
    }

    fn tsc_hz() -> u64 {
        crate::boot::raynu_f_flag::tsc_hz()
    }

    fn host_xcr0_mask() -> u64 {
        // SAFETY: CPUID leaf 0xD is architectural on a CPU that has XSAVE.
        // KANI-TARGET: guest scheduler CPUID.0xD read (outside Proven Core).
        let r = unsafe { cpu::cpuid(0xD, 0) };
        (((r.edx as u64) << 32) | (r.eax as u64)) | 1
    }

    /// More than one guest can be on: the CPU's XSAVE image fits a slot.
    pub fn can_share() -> bool {
        // SAFETY: as above.
        // KANI-TARGET: guest scheduler CPUID.0xD size read (outside Proven Core).
        let r = unsafe { cpu::cpuid(0xD, 0) };
        xsave_fits(r.ecx)
    }

    /// Scheduling clamp for the preemption timer, when more than one guest
    /// is on.
    pub fn clamp_ticks(shift: u32) -> Option<u32> {
        // B18: a capped lone guest still exits once per quantum, so its
        // budget is checked and deferred I/O is drained.
        if !slot::cpu_shared() && guest_quota::needs_tick(slot::current()) && quota_live() {
            return Some(quantum_ticks(
                tsc_hz(),
                super::super::UART_PACE_TSC_HZ_FALLBACK,
                shift,
            ));
        }
        if slot::cpu_shared() {
            Some(quantum_ticks(
                tsc_hz(),
                super::super::UART_PACE_TSC_HZ_FALLBACK,
                shift,
            ))
        } else {
            None
        }
    }

    unsafe fn read_dr(n: u8) -> u64 {
        let v: u64;
        // SAFETY: CPL0; MOV from a debug register has no side effect.
        // KANI-TARGET: guest scheduler DR read (outside Proven Core).
        match n {
            0 => {
                core::arch::asm!("mov {}, dr0", out(reg) v, options(nomem, nostack, preserves_flags))
            }
            1 => {
                core::arch::asm!("mov {}, dr1", out(reg) v, options(nomem, nostack, preserves_flags))
            }
            2 => {
                core::arch::asm!("mov {}, dr2", out(reg) v, options(nomem, nostack, preserves_flags))
            }
            3 => {
                core::arch::asm!("mov {}, dr3", out(reg) v, options(nomem, nostack, preserves_flags))
            }
            _ => {
                core::arch::asm!("mov {}, dr6", out(reg) v, options(nomem, nostack, preserves_flags))
            }
        }
        v
    }

    unsafe fn write_dr(n: u8, v: u64) {
        // SAFETY: CPL0. The host arms no breakpoint (DR7 is loaded from the
        // VMCS on entry and reset to 0x400 on exit), so DR0–DR3/DR6 are
        // guest values only. DR6 reserved bits are forced to their fixed
        // values so the write cannot #GP.
        // KANI-TARGET: guest scheduler DR write (outside Proven Core).
        match n {
            0 => {
                core::arch::asm!("mov dr0, {}", in(reg) v, options(nomem, nostack, preserves_flags))
            }
            1 => {
                core::arch::asm!("mov dr1, {}", in(reg) v, options(nomem, nostack, preserves_flags))
            }
            2 => {
                core::arch::asm!("mov dr2, {}", in(reg) v, options(nomem, nostack, preserves_flags))
            }
            3 => {
                core::arch::asm!("mov dr3, {}", in(reg) v, options(nomem, nostack, preserves_flags))
            }
            _ => {
                let v = (v & 0xFFFF_FFFF) | DR6_RESET;
                core::arch::asm!("mov dr6, {}", in(reg) v, options(nomem, nostack, preserves_flags))
            }
        }
    }

    fn has_rdtscp() -> bool {
        // SAFETY: extended CPUID leaf; architectural.
        // KANI-TARGET: guest scheduler CPUID RDTSCP read (outside Proven Core).
        let r = unsafe { cpu::cpuid(0x8000_0001, 0) };
        r.edx & (1 << 27) != 0
    }

    fn has_ibpb() -> bool {
        // SAFETY: CPUID leaf 7; architectural.
        // KANI-TARGET: guest scheduler CPUID IBPB read (outside Proven Core).
        let r = unsafe { cpu::cpuid(7, 0) };
        r.edx & (1 << 26) != 0
    }

    unsafe fn ensure_osxsave() {
        let cr4 = cpu::read_cr4();
        if cr4 & cpu::CR4_OSXSAVE == 0 {
            // SAFETY: OSXSAVE is not fixed-0 under VMX; XSETBV/XSAVE need it.
            // KANI-TARGET: guest scheduler CR4.OSXSAVE (outside Proven Core).
            cpu::write_cr4(cr4 | cpu::CR4_OSXSAVE);
        }
    }

    unsafe fn xsave_all(area: *mut XsaveArea, mask: u64) {
        // SAFETY: `area` is a 64-byte-aligned image at least as large as
        // CPUID.0xD.0:ECX (checked by `can_share`); XCR0 == `mask`.
        // KANI-TARGET: guest scheduler XSAVE (outside Proven Core).
        core::arch::asm!(
            "xsave64 [{p}]",
            p = in(reg) area,
            in("eax") mask as u32,
            in("edx") (mask >> 32) as u32,
            options(nostack),
        );
    }

    unsafe fn xrstor_all(area: *const XsaveArea, mask: u64) {
        // SAFETY: `area` holds an image this CPU wrote with XSAVE under the
        // same mask, or a zero image with a valid MXCSR (standard form,
        // XCOMP_BV zero); XCR0 == `mask`.
        // KANI-TARGET: guest scheduler XRSTOR (outside Proven Core).
        core::arch::asm!(
            "xrstor64 [{p}]",
            p = in(reg) area,
            in("eax") mask as u32,
            in("edx") (mask >> 32) as u32,
            // The host is built soft-float and keeps nothing in vector
            // registers; the clobbers say so to the compiler as well.
            out("xmm0") _, out("xmm1") _, out("xmm2") _, out("xmm3") _,
            out("xmm4") _, out("xmm5") _, out("xmm6") _, out("xmm7") _,
            out("xmm8") _, out("xmm9") _, out("xmm10") _, out("xmm11") _,
            out("xmm12") _, out("xmm13") _, out("xmm14") _, out("xmm15") _,
            options(nostack),
        );
    }

    fn cur_unit() -> usize {
        slot::unit(slot::current(), slot::current_vcpu())
    }

    /// Caps apply once the guest OS runs. Firmware keeps its own pace.
    fn quota_live() -> bool {
        super::super::raynu_f_os_handoff() && !super::super::raynu_f_running()
    }

    fn hold_word() -> &'static AtomicUsize {
        &QUOTA_HOLD[crate::arch::host_smp::this_core().min(crate::arch::host_smp::MAX_CORES - 1)]
    }

    fn capped(u: usize, now: u64) -> bool {
        let s = slot::unit_slot(u);
        guest_quota::slot_capped(s)
            && slot::with_slot(s, quota_live)
            && guest_quota::cpu_throttled(u, now)
    }

    /// [`capped`] for the unit on the CPU.
    fn cur_capped(cu: usize, now: u64) -> bool {
        guest_quota::any_cpu_cap() && quota_live() && guest_quota::cpu_throttled(cu, now)
    }

    fn pick_quota(
        core: usize,
        cu: usize,
        idle: bool,
        used: u64,
        quantum: u64,
        starve: u64,
        now: u64,
    ) -> Pick {
        pick_capped(
            core,
            cu,
            idle,
            used,
            quantum,
            starve,
            // SAFETY: the caller holds the monitor on the exit path.
            |u| unsafe { other(u, now) },
            crate::arch::host_smp::assigned,
            |u| capped(u, now),
        )
    }

    /// A CPU cap put `unit` into this core's park.
    pub fn is_quota_held(unit: usize) -> bool {
        hold_word().load(Ordering::Acquire) == unit + 1
    }

    /// Forget this core's hold.
    pub fn clear_quota_hold() {
        hold_word().store(0, Ordering::Release);
    }

    /// Lock-free: `u` was idle when it left the CPU.
    pub fn is_halted(u: usize) -> bool {
        HALTED.at(slot::unit_slot(u), slot::unit_vcpu(u)).load(Ordering::Acquire)
    }

    /// One pass of core 0's park for `unit`.    /// One pass of core 0's park for `unit`. `Release` ends the hold.
    pub fn quota_hold_step(unit: usize) -> Hold {
        let held = is_quota_held(unit);
        let step = hold_step(held, held && guest_quota::cpu_throttled(unit, cpu::rdtsc()));
        if step == Hold::Release {
            hold_word().store(0, Ordering::Release);
        }
        step
    }

    /// While core 0 holds `unit`, finish the park slice, then wake another
    /// unit on core 0 that may run
    /// now, so the park's own switch takes it. No `GuestLock` is held, so
    /// only lock-free state is read.
    pub fn quota_park_pace(unit: usize, start: u64, pace: u64, slice: u64) {
        if hold_word().load(Ordering::Acquire) != unit + 1 {
            return;
        }
        // A wake that is already due would otherwise spin this pass.
        let mut last = cpu::rdtsc();
        loop {
            let now = cpu::rdtsc();
            if now.wrapping_sub(start) >= slice
                || !guest_quota::cpu_held(unit, now)
                || crate::arch::host_smp::home_req_pending_any()
            {
                break;
            }
            if now.wrapping_sub(last) >= pace {
                crate::mgmt::maybe_tick_standing_spa();
                crate::devices::guest_virtio_net::poll_wire_to_staging();
                let _ = serial::drain_guest_tx(4);
                crate::arch::host_smp::note_core0_exit(0, 0);
                last = now;
            }
            core::hint::spin_loop();
        }
        let now = cpu::rdtsc();
        let starve = us_to_tsc(STARVE_US, tsc_hz(), super::super::UART_PACE_TSC_HZ_FALLBACK);
        for u in 0..MAX_UNITS {
            if u == unit || crate::arch::host_smp::assigned(u) != 0 {
                continue;
            }
            let (s, v) = (slot::unit_slot(u), slot::unit_vcpu(u));
            if !slot::is_on(s)
                || !slot::vcpu_up(s, v)
                || crate::mgmt::guest_pause::frozen(s)
                || crate::arch::host_smp::home_req_pending(s)
                || capped(u, now)
            {
                continue;
            }
            let o = Other {
                on: true,
                halted: HALTED.at(s, v).load(Ordering::Acquire),
                work: guest_quota::disk_wake(s)
                    || (v == 0 && slot::with_slot(s, crate::mgmt::perc_boot_choice::stop_pending)),
                waited_tsc: now.wrapping_sub(OFF_TSC.at(s, v).load(Ordering::Acquire)),
                paused: false,
            };
            if runnable(o, starve) {
                slot::wake_vcpu(s, v);
                return;
            }
        }
    }

    /// `u` may be entered from a park: no CPU cap holds it.
    pub fn quota_allows(u: usize) -> bool {
        !guest_quota::cpu_held(u, cpu::rdtsc())
    }

    /// What a parked core can see of unit `u` without a lock or a side
    /// effect. Every reason given here is one [`other`] accepts too.
    fn peek_sibling(u: usize, now: u64) -> Other {
        let (s, v) = (slot::unit_slot(u), slot::unit_vcpu(u));
        if !slot::is_on(s) || !slot::vcpu_up(s, v) || crate::arch::host_smp::home_req_pending(s) {
            return Other::default();
        }
        if crate::mgmt::guest_pause::frozen(s) {
            return Other { on: true, paused: true, ..Other::default() };
        }
        let halted = HALTED.at(s, v).load(Ordering::Acquire);
        let work = halted
            && (slot::wake_vcpu_pending(s, v)
                || crate::devices::lapic_virt::next_deadline_tsc_at(s, v).is_some_and(|d| now >= d)
                || crate::devices::guest_hyperv::next_stimer_deadline_tsc_for(s, v, now)
                    .is_some_and(|d| now >= d)
                || crate::devices::guest_nvme::has_completed_inflight(s)
                || crate::devices::guest_virtio_blk::has_completed_inflight(s)
                || guest_quota::disk_wake(s));
        Other {
            on: true,
            halted,
            work,
            waited_tsc: now.wrapping_sub(OFF_TSC.at(s, v).load(Ordering::Acquire)),
            paused: false,
        }
    }

    /// Lock-free: `core` should keep `unit` parked.
    pub fn ap_quota_still_held(core: usize, unit: usize) -> bool {
        let held = is_quota_held(unit) && !quota_allows(unit);
        if !held {
            return false;
        }
        let now = cpu::rdtsc();
        hold_continues(
            core,
            unit,
            held,
            us_to_tsc(STARVE_US, tsc_hz(), super::super::UART_PACE_TSC_HZ_FALLBACK),
            crate::arch::host_smp::assigned,
            |u| capped(u, now),
            |u| peek_sibling(u, now),
        )
    }

    /// One 2 ms slice of an AP hold, outside the lock. Ends early on a
    /// recall, a pause, or the end of the window.
    pub fn quota_ap_wait(core: usize, unit: usize) {
        let s = slot::unit_slot(unit);
        let start = cpu::rdtsc();
        let bound = us_to_tsc(QUANTUM_US, tsc_hz(), super::super::UART_PACE_TSC_HZ_FALLBACK);
        loop {
            let now = cpu::rdtsc();
            if !guest_quota::cpu_held(unit, now)
                || now.wrapping_sub(start) >= bound
                || crate::arch::host_smp::recall_waiting(core)
                || crate::mgmt::guest_pause::frozen(s)
            {
                return;
            }
            core::hint::spin_loop();
        }
    }

    /// Hold `cu` in core 0's park until its window ends.
    unsafe fn core0_quota_hold(cu: usize) -> ! {
        hold_word().store(cu + 1, Ordering::Release);
        super::super::core0_halt_pause(cu)
    }

    /// Bring every unit of `slot` back, then clear up/assigned/home.
    /// Core 0: recall this slot's remote units, then clear them.
    pub unsafe fn recall_slot(slot_n: usize) {
        recall_and_release(slot_n);
    }

    fn recall_and_release(slot_n: usize) {
        let before = crate::arch::host_smp::queue_counts();
        recall_slot_cores(slot_n);
        crate::arch::host_smp::release_slot_units_with_before(slot_n, &before);
    }

    fn recall_slot_cores(slot_n: usize) {
        let mut homes = [0usize; slot::MAX_VCPUS];
        let mut n = 0usize;
        for v in 0..slot::MAX_VCPUS {
            let u = slot::unit(slot_n, v);
            let c = crate::arch::host_smp::assigned(u);
            let homed = crate::arch::host_smp::home_of(u) != crate::arch::host_smp::NO_CORE as usize;
            if c != 0 && (slot::vcpu_up(slot_n, v) || homed) && !homes[..n].contains(&c) {
                homes[n] = c;
                n += 1;
            }
        }
        for &core in &homes[..n] {
            crate::arch::host_smp::request_recall(core);
            // SAFETY: caller holds the monitor on the exit path.
            unsafe {
                super::super::yield_guest_until(Some(core), || {
                    crate::arch::host_smp::recall_finished(core)
                });
            }
        }
    }

    fn select_home_vcpu(slot_n: usize) -> usize {
        // SAFETY: caller is core 0 on the leave path and holds the monitor.
        unsafe { crate::arch::host_smp::home_unit_for(slot_n) }
    }

    /// Make `slot_n` the guest on this core, with a VMCS core 0 can load.
    ///
    /// The unit that is on the CPU is switched out first. vCPU 0 is recalled
    /// when it is the only way back onto core 0.
    ///
    /// # Safety
    /// Core 0 holds the monitor, on an exit, before the exit is dispatched.
    pub unsafe fn adopt_for_home(slot_n: usize) -> bool {
        if !crate::arch::host_smp::assert_core0("adopt_for_home") {
            return false;
        }
        let cu = cur_unit();
        if slot::unit_slot(cu) == slot_n
            && slot::unit_vcpu(cu) == 0
            && crate::arch::host_smp::assigned(cu) == 0
        {
            return true;
        }
        let now = cpu::rdtsc();
        let cur = slot::unit_slot(cu);
        switch_out(cu, false, now);
        crate::arch::host_smp::offload(cu);
        if crate::arch::host_smp::held_slot(crate::arch::host_smp::this_core()) == Some(cur) {
            crate::arch::host_smp::release_guest(cur);
        }
        let v = crate::arch::host_smp::home_unit_for(slot_n);
        crate::arch::host_smp::acquire_guest(slot_n);
        slot::set_current(slot_n);
        switch_in(slot::unit(slot_n, v), cpu::rdtsc())
    }

    /// Save the vCPU on the CPU. Its VMCS stays loaded and launched.
    /// `cur` is a unit, `(slot, vcpu)`.
    pub unsafe fn switch_out(cur: usize, idle: bool, now: u64) {
        let s = slot::unit_slot(cur);
        let v = slot::unit_vcpu(cur);
        serial::side_break_stale(now);
        let c = &mut *CTX.p_at(s, v);
        c.gpr = super::super::saved_gprs();
        c.xmm = super::super::saved_xmm();
        c.cr2 = cpu::read_cr2();
        for (i, d) in c.dr.iter_mut().enumerate() {
            *d = read_dr(i as u8);
        }
        c.dr6 = read_dr(6);
        for (i, m) in PASS_MSRS.iter().enumerate() {
            c.msr[i] = cpu::rdmsr(*m);
        }
        if has_rdtscp() {
            c.tsc_aux = cpu::rdmsr(MSR_TSC_AUX);
        }
        c.spec_ctrl = msr_firewall::shadow_read(MSR_SPEC_CTRL);
        c.apic_base = msr_firewall::shadow_read(MSR_APIC_BASE);
        ensure_osxsave();
        let mask = host_xcr0_mask();
        c.xcr0 = cpu::xgetbv(0);
        // Every component the CPU has, not only the ones this guest
        // enabled: the next guest must not find this one's values in a
        // component it enables later.
        cpu::xsetbv(0, mask);
        xsave_all(XSAVE.p_at(s, v), mask);
        HALTED.at(s, v).store(idle, Ordering::Release);
        OFF_TSC.at(s, v).store(now, Ordering::Release);
        SLOT_OFF_TSC.of(s).store(now, Ordering::Release);
        RUN_TSC.at(s, v).fetch_add(
            now.wrapping_sub(SLICE_START.load(Ordering::Acquire)),
            Ordering::AcqRel,
        );
        guest_quota::cpu_charge(cur, now, true);
    }

    /// Load unit `next` and make it current. Its VMCS becomes current.
    /// Returns false when the VMCS cannot be loaded.
    pub unsafe fn switch_in(next: usize, now: u64) -> bool {
        let s = slot::unit_slot(next);
        let v = slot::unit_vcpu(next);
        let prev_slot = slot::current();
        let prev_vcpu = slot::slot_vcpu(prev_slot);
        slot::set_current(s);
        slot::set_current_vcpu(v);
        let vmcs = super::super::slot_vmcs();
        if vmcs == 0 || ops::vmptrld(vmcs).is_err() {
            // The switch did not happen. Put the names back so a later
            // leave does not treat `s` as the guest that was running.
            slot::set_slot_vcpu(prev_slot, prev_vcpu);
            slot::set_current(prev_slot);
            return false;
        }
        let core = crate::arch::host_smp::this_core();
        // Read the old home before this load records itself. A cleared
        // VMCS (home `NO_CORE`) and a VMCS that last ran on another core
        // both need `VMLAUNCH`, and both need this core's `HOST_RSP`.
        let prev_home = crate::arch::host_smp::home_of(next);
        if super::moved_vmcs_needs_launch(prev_home, core) {
            super::super::AP_NEEDS_LAUNCH.at(s, v).store(true, Ordering::Release);
        }
        if super::rewrite_host_rsp(prev_home, core, crate::arch::host_smp::cores_online())
            && !super::super::bind_host_rsp()
        {
            return false;
        }
        if core != 0 {
            crate::arch::host_smp::note_loaded(core);
        }
        let c = &*CTX.p_at(s, v);
        ensure_osxsave();
        let mask = host_xcr0_mask();
        cpu::xsetbv(0, mask);
        xrstor_all(XSAVE.p_at(s, v), mask);
        cpu::xsetbv(0, (c.xcr0 & mask) | 1);
        super::super::load_saved_gprs(&c.gpr);
        super::super::load_saved_xmm(&c.xmm);
        for (i, d) in c.dr.iter().enumerate() {
            write_dr(i as u8, *d);
        }
        write_dr(6, c.dr6);
        for (i, m) in PASS_MSRS.iter().enumerate() {
            cpu::wrmsr(*m, c.msr[i]);
        }
        if has_rdtscp() {
            cpu::wrmsr(MSR_TSC_AUX, c.tsc_aux & 0xFFFF_FFFF);
        }
        msr_firewall::shadow_write(MSR_SPEC_CTRL, c.spec_ctrl);
        msr_firewall::shadow_write(MSR_APIC_BASE, c.apic_base);
        cpu::write_cr2(c.cr2);
        if has_ibpb() {
            // The next guest must not steer on this one's branch history.
            cpu::wrmsr(MSR_PRED_CMD, 1);
        }
        if prev_slot != s {
            AWAY_TSC.of(s).fetch_add(
                now.wrapping_sub(SLOT_OFF_TSC.of(s).load(Ordering::Acquire)),
                Ordering::AcqRel,
            );
        }
        SLICE_START.store(now, Ordering::Release);
        guest_quota::cpu_enter(next, now);
        SWITCHES.fetch_add(1, Ordering::AcqRel);
        RUNS.at(s, v).fetch_add(1, Ordering::AcqRel);
        crate::arch::host_smp::set_home(next, core as u8);
        super::super::rearm_preempt_on_switch_in();
        super::super::sync_apicv_on_switch_in();
        true
    }

    /// Memory image of a vCPU that has not run. Does not touch live
    /// registers: the caller may still be on another vCPU.
    unsafe fn fill_fresh_ctx(s: usize, v: usize) {
        let c = &mut *CTX.p_at(s, v);
        c.gpr = [0; 15];
        c.xmm = [0; 256];
        c.cr2 = 0;
        c.dr = [0; 4];
        c.dr6 = DR6_RESET;
        c.msr = [0; 5];
        c.tsc_aux = 0;
        c.spec_ctrl = 0;
        c.apic_base = APIC_BASE_RESET;
        c.xcr0 = 1;
        let area = XSAVE.p_at(s, v);
        core::ptr::write_bytes(area as *mut u8, 0, XSAVE_AREA_BYTES);
        // Legacy region offset 24: MXCSR. XRSTOR loads it whenever SSE or
        // AVX is in the mask, and a reserved bit is #GP.
        core::ptr::write_unaligned((area as *mut u8).add(24) as *mut u32, MXCSR_RESET);
    }

    /// Reset state for a guest that is about to boot: no register, debug
    /// register, MSR or extended-state value of the guest that ran before
    /// it survives. The launch path loads RIP/RCX/RDX itself. vCPU 0.
    unsafe fn load_fresh_cpu_state(slot_n: usize) {
        fill_fresh_ctx(slot_n, 0);
        ensure_osxsave();
        let mask = host_xcr0_mask();
        if can_share() {
            cpu::xsetbv(0, mask);
            xrstor_all(XSAVE.p_at(slot_n, 0), mask);
        }
        for i in 0..4u8 {
            write_dr(i, 0);
        }
        write_dr(6, DR6_RESET);
        for m in PASS_MSRS.iter() {
            cpu::wrmsr(*m, 0);
        }
        if has_rdtscp() {
            cpu::wrmsr(MSR_TSC_AUX, 0);
        }
        msr_firewall::shadow_write(MSR_SPEC_CTRL, 0);
        msr_firewall::shadow_write(MSR_APIC_BASE, APIC_BASE_RESET);
        cpu::write_cr2(0);
        if has_ibpb() {
            cpu::wrmsr(MSR_PRED_CMD, 1);
        }
    }

    /// A vCPU that is about to be started by INIT/SIPI. Fills its saved
    /// context and marks it not halted. Does not touch live registers: the
    /// sender is still on the CPU.
    pub unsafe fn ap_unit_ready(s: usize, v: usize, now: u64) {
        fill_fresh_ctx(s, v);
        HALTED.at(s, v).store(false, Ordering::Release);
        OFF_TSC.at(s, v).store(now, Ordering::Release);
    }

    /// A slot other than `not` is waiting to boot.
    fn pending_start(not: usize) -> Option<usize> {
        let lab = LAB_START.load(Ordering::Acquire);
        (0..MAX_GUESTS).find(|&s| {
            s != not
                && !slot::is_on(s)
                && (lab == s + 1
                    || slot::with_slot(s, crate::mgmt::perc_boot_choice::relaunch_pending))
        })
    }

    fn write_dec(mut n: u64) {
        let mut buf = [0u8; 20];
        let mut i = 20;
        if n == 0 {
            serial::write_byte(b'0');
            return;
        }
        while n > 0 && i > 0 {
            i -= 1;
            buf[i] = b'0' + (n % 10) as u8;
            n /= 10;
        }
        for &b in &buf[i..] {
            serial::write_byte(b);
        }
    }

    /// What [`prepare_start`] decided about the slot it readied.
    struct Start {
        /// The scheduler's own restart, not an operator Start.
        auto: bool,
        /// [`super::RESTART_SCHEDULER`] or [`super::RESTART_REBOOT`].
        reason: u8,
    }

    /// Ready the current slot to boot: consume the request, build the
    /// machine if the slot has none, and load reset CPU state. `None` when
    /// the slot cannot boot; it is then marked off so Start can try again.
    unsafe fn prepare_start() -> Option<Start> {
        if !crate::arch::host_smp::assert_core0("prepare_start") {
            return None;
        }
        let s = slot::current();
        crate::arch::host_smp::enter_lifecycle(s);
        crate::mgmt::guest_pause::reset_on_start(s);
        let lab = LAB_START.load(Ordering::Acquire) == s + 1;
        if lab {
            LAB_START.store(0, Ordering::Release);
        }
        let _ = crate::mgmt::perc_boot_choice::take_perc_relaunch();
        let auto = AUTO_RESTART.swap(false, Ordering::AcqRel);
        let reason = RESTART_REASON.swap(0, Ordering::AcqRel);
        if !auto {
            RESTARTS.store(0, Ordering::Release);
            super::super::clear_guest_reset_count();
            TAKE_CONSOLE.store(true, Ordering::Release);
        }
        if slot::on_count() != 0 && !can_share() {
            serial::write_line(
                "boot: guest slot refused: the CPU's XSAVE image is larger than a slot holds (ADR-022)",
            );
            crate::mgmt::perc_boot_choice::note_guest_off();
            crate::arch::host_smp::clear_lifecycle(s);
            return None;
        }
        if let Some(block) = crate::arch::host_smp::slot_launch_block(s) {
            crate::arch::host_smp::report_launch_refused(s, block);
            crate::mgmt::perc_boot_choice::note_guest_off();
            crate::arch::host_smp::clear_lifecycle(s);
            return None;
        }
        if !super::super::slot_built() {
            if let Err(why) = super::super::build_slot_machine(lab) {
                serial::write_str("boot: guest slot ");
                write_dec(s as u64);
                serial::write_str(" not built: ");
                serial::write_line(why);
                crate::mgmt::perc_boot_choice::note_guest_off();
                crate::arch::host_smp::clear_lifecycle(s);
                return None;
            }
        }
        #[cfg(target_os = "uefi")]
        if !auto {
            super::super::zero_slot_report_ram();
        }
        Some(Start { auto, reason })
    }

    /// Release `GuestLock` of `cu`'s slot before taking `next`'s slot.
    unsafe fn handoff_slot(cu: usize, next: usize) {
        let old = slot::unit_slot(cu);
        let new = slot::unit_slot(next);
        if old == new {
            return;
        }
        if crate::arch::host_smp::held_slot(crate::arch::host_smp::this_core()) == Some(old) {
            crate::arch::host_smp::release_guest(old);
        }
        crate::arch::host_smp::acquire_guest(new);
        slot::set_current(new);
    }

    /// Boot the slot [`prepare_start`] readied. Ends in VM entry.
    unsafe fn launch(start: Start) -> ! {
        if !crate::arch::host_smp::assert_core0("launch") {
            loop {
                core::hint::spin_loop();
            }
        }
        let s = slot::current();
        LAUNCHING.store(true, Ordering::Release);
        if start.auto {
            audit_log!(AuditEvent::GuestRestarted {
                guest_id: s as u64,
                reason: start.reason,
            });
        } else {
            audit_log!(AuditEvent::VmStarted { guest_id: s as u64 });
        }
        serial::write_str("boot: guest slot ");
        write_dec(s as u64);
        serial::write_str(if start.auto { " boots again" } else { " start" });
        serial::write_str(" guests_on=");
        write_dec(slot::on_count() as u64);
        serial::write_line(" (one guest model, ADR-022; not ISO-INSTALL-OK)");
        super::super::launch_slot_guest(!start.auto)
    }

    /// The idle loop (no guest on the CPU) boots the first slot with a
    /// Start waiting. Returns when nothing is waiting, or when that slot
    /// could not boot.
    pub unsafe fn start_pending_from_idle() {
        let prev = slot::current();
        let Some(s) = pending_start(MAX_GUESTS) else {
            return;
        };
        slot::set_current(s);
        match prepare_start() {
            Some(start) => {
                crate::arch::host_smp::acquire_guest(s);
                load_fresh_cpu_state(s);
                launch(start)
            }
            None => {
                slot::set_current(prev);
            }
        }
    }

    /// A non-zero core runs only the units homed on it. It does not boot a
    /// slot, tick the page, or leave to the idle loop.
    unsafe fn resume_on_ap(idle: bool) -> ! {
        let core = crate::arch::host_smp::this_core();
        if crate::arch::host_smp::recall_waiting(core) {
            super::super::remote_recall_and_park(false);
        }
        if crate::mgmt::guest_pause::pause_pending(slot::current()) {
            crate::arch::host_smp::post_home_req(
                slot::current(),
                crate::arch::host_smp::REQ_PAUSE,
            );
            super::super::remote_recall_and_park(false);
        }
        let cu = cur_unit();
        let now = cpu::rdtsc();
        hold_word().store(0, Ordering::Release);
        let hz = tsc_hz();
        let fb = super::super::UART_PACE_TSC_HZ_FALLBACK;
        let used = now.wrapping_sub(SLICE_START.load(Ordering::Acquire));
        let quantum = us_to_tsc(QUANTUM_US, hz, fb);
        let starve = us_to_tsc(STARVE_US, hz, fb);
        let home = |u: usize| crate::arch::host_smp::assigned(u);
        guest_quota::cpu_charge(cu, now, false);
        let held = cur_capped(cu, now);
        let choice = if guest_quota::any_cpu_cap() {
            pick_quota(core, cu, idle, used, quantum, starve, now)
        } else {
            pick_on_core(core, cu, idle, used, quantum, starve, |u| other(u, now), home)
        };
        match choice {
            Pick::Stay => {
                if held {
                    switch_out(cu, idle, now);
                    hold_word().store(cu + 1, Ordering::Release);
                    super::super::ap_halt_pause(core, cu);
                }
                if idle {
                    switch_out(cu, true, now);
                    super::super::ap_halt_pause(core, cu);
                }
                super::super::clamp_firmware_preempt();
                super::super::enter_guest()
            }
            Pick::Switch(next) => {
                switch_out(cu, idle, now);
                // Clear `cu`'s VMCS while its slot lock is held. After the
                // handoff this core no longer owns it, and core 0 may take
                // `cu` back. `cu` stays on this core's queue, and its next
                // load sees `NO_CORE` and uses `VMLAUNCH` (ADR-024 I1/I2).
                let vmcs = super::super::slot_vmcs();
                if vmcs != 0 {
                    // SAFETY: VMX root, and this core loaded `cu`'s VMCS.
                    // KANI-TARGET: AP switch VMCLEAR (outside Proven Core).
                    let _ = ops::vmclear(vmcs);
                    crate::vmx::vmcs::live_on_vmclear(slot::unit_slot(cu), slot::unit_vcpu(cu));
                }
                let _ = crate::arch::host_smp::take_loaded(core);
                crate::arch::host_smp::set_home(cu, crate::arch::host_smp::NO_CORE);
                handoff_slot(cu, next);
                // `next` was picked before its slot lock was held.
                let sn = slot::unit_slot(next);
                let vn = slot::unit_vcpu(next);
                if crate::arch::host_smp::recall_waiting(core) {
                    super::super::remote_recall_and_park(true);
                } else if crate::arch::host_smp::assigned(next) != core
                    || !slot::is_on(sn)
                    || !slot::vcpu_up(sn, vn)
                    || crate::mgmt::guest_pause::frozen(sn)
                {
                    // Scan the rest of this core's queue at once.
                    crate::arch::host_smp::wake_core(core);
                    super::super::remote_recall_and_park(true);
                }
                if !switch_in(next, now) {
                    crate::arch::host_smp::wake_core(core);
                    super::super::remote_recall_and_park(true);
                }
                super::super::enter_guest()
            }
        }
    }

    /// Load `unit` and enter it. The caller holds the monitor.
    pub unsafe fn launch_on_core(core: usize) -> bool {
        if crate::arch::host_smp::recall_waiting(core) {
            super::super::remote_recall_and_park(true);
        }
        let Some(unit) = (0..MAX_UNITS).find(|&u| {
            crate::arch::host_smp::assigned(u) == core
                && slot::is_on(slot::unit_slot(u))
                && slot::vcpu_up(slot::unit_slot(u), slot::unit_vcpu(u))
                && !crate::mgmt::guest_pause::frozen(slot::unit_slot(u))
        }) else {
            return false;
        };
        let s = slot::unit_slot(unit);
        let v = slot::unit_vcpu(unit);
        crate::arch::host_smp::acquire_guest(s);
        if crate::arch::host_smp::recall_waiting(core)
            || crate::arch::host_smp::assigned(unit) != core
            || !slot::is_on(s)
            || !slot::vcpu_up(s, v)
            || crate::mgmt::guest_pause::frozen(s)
        {
            crate::arch::host_smp::release_guest(s);
            if crate::arch::host_smp::recall_waiting(core) {
                super::super::remote_recall_and_park(true);
            }
            return false;
        }
        if !switch_in(unit, cpu::rdtsc()) {
            crate::arch::host_smp::release_guest(s);
            return false;
        }
        resume(false)
    }

    /// After a halt pause, load `unit` again and enter it.
    pub unsafe fn reenter(unit: usize) -> ! {
        if !switch_in(unit, cpu::rdtsc()) {
            super::super::remote_recall_and_park(true);
        }
        if hold_word().swap(0, Ordering::AcqRel) == unit + 1 {
            // A CPU cap held this unit. The scheduler waits again or
            // chooses who runs. An event queued before the hold is kept.
            if !cur_capped(unit, cpu::rdtsc()) {
                super::super::inject_after_quota_hold();
            }
            resume_on_ap(false);
        }
        if crate::devices::lapic_virt::apicv_active() {
            super::super::try_inject_guest_irq();
        }
        super::super::enter_guest()
    }

    /// End of a VM exit: enter the guest that should run now.
    ///
    /// `idle` is [`guest_idle`] for the guest that took the exit. With one
    /// guest on and no Start waiting this is `VMRESUME`.
    pub unsafe fn resume(idle: bool) -> ! {
        let core_now = crate::arch::host_smp::this_core();
        if crate::arch::host_smp::running_remote(core_now) {
            resume_on_ap(idle);
        }
        let cu = cur_unit();
        if let Some(s) = pending_start(slot::current()) {
            let now = cpu::rdtsc();
            let cur_slot = slot::unit_slot(cu);
            switch_out(cu, idle, now);
            crate::arch::host_smp::offload_for_start(cu);
            if crate::arch::host_smp::held_slot(core_now) == Some(cur_slot) {
                crate::arch::host_smp::release_guest(cur_slot);
            }
            let _ = serial::flush_guest_tx();
            slot::set_current(s);
            if let Some(start) = prepare_start() {
                crate::arch::host_smp::acquire_guest(s);
                load_fresh_cpu_state(s);
                launch(start)
            }
            if crate::arch::host_smp::assigned(cu) == 0 {
                crate::arch::host_smp::acquire_guest(cur_slot);
                slot::set_current(cur_slot);
                if switch_in(cu, cpu::rdtsc()) {
                    super::super::enter_guest()
                }
            } else if slot::is_on(cur_slot) {
                let v = crate::arch::host_smp::home_unit_for(cur_slot);
                crate::arch::host_smp::acquire_guest(cur_slot);
                slot::set_current(cur_slot);
                if switch_in(slot::unit(cur_slot, v), cpu::rdtsc()) {
                    super::super::enter_guest()
                }
            }
            super::super::leave_to_e4()
        }
        if crate::mgmt::guest_pause::frozen(slot::current()) {
            // Freeze already saved CTX and cleared the VMCS. Do not
            // switch_out again. Pick another runnable unit or idle.
            let now = cpu::rdtsc();
            let starve = us_to_tsc(STARVE_US, tsc_hz(), super::super::UART_PACE_TSC_HZ_FALLBACK);
            if let Some(next) = (0..MAX_UNITS).find(|&u| {
                u != cu
                    && crate::arch::host_smp::assigned(u) == 0
                    && runnable(other(u, now), starve)
            }) {
                handoff_slot(cu, next);
                if !switch_in(next, now) {
                    super::super::leave_to_e4()
                }
                super::super::enter_guest()
            }
            super::super::pause_core0_idle();
        }
        hold_word().store(0, Ordering::Release);
        let charged = cpu::rdtsc();
        guest_quota::cpu_charge(cu, charged, false);
        let held = cur_capped(cu, charged);
        if held && !slot::cpu_shared() {
            core0_quota_hold(cu);
        }
        if !slot::cpu_shared() {
            crate::arch::host_smp::maybe_note_single_held(cu);
            // Post-EBS idle HLT on core 0 parks instead of spinning
            // VMRESUME → HLT. Firmware and pre-EBS stay on enter_guest.
            if super::core0_should_halt_park(
                0,
                idle,
                super::super::raynu_f_os_handoff(),
                super::super::raynu_f_running(),
                false,
            ) {
                super::super::core0_halt_pause(cu);
            }
            super::super::enter_guest()
        }
        let now = cpu::rdtsc();
        let hz = tsc_hz();
        let fb = super::super::UART_PACE_TSC_HZ_FALLBACK;
        let used = now.wrapping_sub(SLICE_START.load(Ordering::Acquire));
        let quantum = us_to_tsc(QUANTUM_US, hz, fb);
        let starve = us_to_tsc(STARVE_US, hz, fb);
        beat(slot::current(), now, us_to_tsc(BEAT_US, hz, fb));
        crate::arch::host_smp::maybe_core_line(now, us_to_tsc(BEAT_US, hz, fb));
        let home = |u: usize| crate::arch::host_smp::assigned(u);
        let mut choice = if guest_quota::any_cpu_cap() {
            pick_quota(0, cu, idle, used, quantum, starve, now)
        } else {
            pick_on_core(0, cu, idle, used, quantum, starve, |u| other(u, now), home)
        };
        // B17: hand core 0 to a guest that may stay there, so a pinned
        // unit can leave without breaking I4.
        if matches!(choice, Pick::Stay) && crate::arch::host_smp::pinned_off_core0(cu) {
            if let Some(anchor) = crate::arch::host_smp::fetch_anchor(cu) {
                choice = Pick::Switch(anchor);
            }
        }
        match choice {
            Pick::Stay => {
                if held {
                    core0_quota_hold(cu);
                }
                let other_runnable = (0..MAX_UNITS).any(|u| {
                    u != cu
                        && crate::arch::host_smp::assigned(u) == 0
                        && !capped(u, now)
                        && runnable(other(u, now), starve)
                });
                if super::core0_should_halt_park(
                    0,
                    idle,
                    super::super::raynu_f_os_handoff(),
                    super::super::raynu_f_running(),
                    other_runnable,
                ) {
                    super::super::core0_halt_pause(cu);
                }
                super::super::clamp_firmware_preempt();
                super::super::enter_guest()
            }
            Pick::Switch(next) => {
                switch_out(cu, idle, now);
                crate::arch::host_smp::offload(cu);
                handoff_slot(cu, next);
                if !switch_in(next, now) {
                    serial::write_line_nowait(
                        "boot: guest switch failed: VMPTRLD refused the next guest's VMCS",
                    );
                    super::super::leave_to_e4()
                }
                if slot::unit_slot(next) != slot::unit_slot(cu) {
                    if !SWITCH_LOGGED.swap(true, Ordering::AcqRel) {
                        serial::write_line_nowait(
                            "boot: guest scheduler: two guests share the CPU (2 ms quantum; ADR-022; not ISO-INSTALL-OK)",
                        );
                    }
                } else if !VCPU_SHARE_LOGGED.swap(true, Ordering::AcqRel) {
                    serial::write_line_nowait(
                        "boot: guest scheduler: vCPUs share the CPU (2 ms quantum; ADR-023; not ISO-INSTALL-OK)",
                    );
                }
                super::super::enter_guest()
            }
        }
    }

    /// Core-0 halt park: print the guest beat and the B21 cores line when due.
    pub fn beat_if_due(now: u64) {
        let hz = tsc_hz();
        let fb = super::super::UART_PACE_TSC_HZ_FALLBACK;
        beat(
            slot::console_owner(),
            now,
            us_to_tsc(BEAT_US, hz, fb),
        );
        crate::arch::host_smp::maybe_core_line(now, us_to_tsc(BEAT_US, hz, fb));
    }

    /// One COM2 line every [`BEAT_US`] while guests share the CPU: how
    /// often each one ran and for how long. Written only while the console
    /// owner is on the CPU so it is not printed as another guest's line.
    fn beat(cur: usize, now: u64, period: u64) {
        if cur != slot::console_owner() {
            return;
        }
        let last = BEAT_TSC.load(Ordering::Acquire);
        if last == 0 {
            BEAT_TSC.store(now, Ordering::Release);
            return;
        }
        if now.wrapping_sub(last) < period {
            return;
        }
        BEAT_TSC.store(now, Ordering::Release);
        let hz = match tsc_hz() {
            0 => super::super::UART_PACE_TSC_HZ_FALLBACK,
            h => h,
        };
        serial::write_str_nowait("boot: guests on=");
        write_dec_nowait(slot::on_count() as u64);
        serial::write_str_nowait(" switches=");
        write_dec_nowait(switches());
        for s in 0..MAX_GUESTS {
            if !slot::is_on(s) {
                continue;
            }
            serial::write_str_nowait(" g");
            write_dec_nowait(s as u64);
            let mut runs = 0u64;
            let mut run_tsc = 0u64;
            for v in 0..slot::MAX_VCPUS {
                runs = runs.wrapping_add(RUNS.at(s, v).load(Ordering::Acquire));
                run_tsc = run_tsc.wrapping_add(RUN_TSC.at(s, v).load(Ordering::Acquire));
            }
            serial::write_str_nowait(" runs=");
            write_dec_nowait(runs);
            serial::write_str_nowait(" cpu_ms=");
            write_dec_nowait(run_tsc / (hz / 1000).max(1));
        }
        serial::write_line_nowait(" (ADR-022; not ISO-INSTALL-OK)");
    }

    fn write_dec_nowait(mut n: u64) {
        let mut buf = [0u8; 20];
        let mut i = 20;
        if n == 0 {
            serial::write_byte_nowait(b'0');
            return;
        }
        while n > 0 && i > 0 {
            i -= 1;
            buf[i] = b'0' + (n % 10) as u8;
            n /= 10;
        }
        for &b in &buf[i..] {
            serial::write_byte_nowait(b);
        }
    }

    unsafe fn other(u: usize, now: u64) -> Other {
        if crate::arch::host_smp::assigned(u) != crate::arch::host_smp::this_core() {
            return Other::default();
        }
        let s = slot::unit_slot(u);
        let v = slot::unit_vcpu(u);
        if crate::arch::host_smp::home_req_pending(s) {
            return Other::default();
        }
        if !slot::is_on(s) || !slot::vcpu_up(s, v) {
            return Other::default();
        }
        if crate::mgmt::guest_pause::frozen(s) {
            return Other {
                on: true,
                paused: true,
                ..Other::default()
            };
        }
        let halted = HALTED.at(s, v).load(Ordering::Acquire);
        let waited_tsc = now.wrapping_sub(OFF_TSC.at(s, v).load(Ordering::Acquire));
        let work = halted
            && (slot::take_wake_vcpu(s, v)
                || (v == 0 && crate::devices::lapic_virt::ap_request_pending_on(s))
                || (s == slot::current()
                    && slot::with_vcpu(s, v, || {
                        (v == 0 && crate::mgmt::perc_boot_choice::stop_pending())
                            || super::super::guest_irq_waiting(now)
                    }))
                || (s != slot::current()
                    && slot::with_vcpu(s, v, || {
                        (v == 0 && crate::mgmt::perc_boot_choice::stop_pending())
                            || super::super::guest_irq_waiting_ro(now)
                    })));
        Other {
            on: true,
            halted,
            work,
            waited_tsc,
            paused: false,
        }
    }

    /// Resume: wrapping-add `delta` to this slot's scheduler TSC stamps so a
    /// pause does not look like starvation or a guest that sat off the CPU.
    pub fn shift_deadlines_for_pause(s: usize, delta: u64) {
        if delta == 0 || s >= MAX_GUESTS {
            return;
        }
        for v in 0..slot::MAX_VCPUS {
            let off = OFF_TSC.at(s, v).load(Ordering::Acquire);
            OFF_TSC
                .at(s, v)
                .store(crate::mgmt::guest_pause::shift_tsc_stamp(off, delta), Ordering::Release);
        }
        let slot_off = SLOT_OFF_TSC.of(s).load(Ordering::Acquire);
        SLOT_OFF_TSC.of(s).store(
            crate::mgmt::guest_pause::shift_tsc_stamp(slot_off, delta),
            Ordering::Release,
        );
        let away = AWAY_TSC.of(s).load(Ordering::Acquire);
        AWAY_TSC
            .of(s)
            .store(away.wrapping_add(delta), Ordering::Release);
        let due = super::super::PREEMPT_NOMINAL_DUE_TSC.of(s).load(Ordering::Acquire);
        super::super::PREEMPT_NOMINAL_DUE_TSC.of(s).store(
            crate::mgmt::guest_pause::shift_tsc_stamp(due, delta),
            Ordering::Release,
        );
    }

    /// The launch path is about to enter the current slot's guest.
    pub fn mark_running() {
        let cur = slot::current();
        crate::arch::host_smp::clear_lifecycle(cur);
        LAUNCHING.store(false, Ordering::Release);
        slot::set_on(cur, true);
        let owner = slot::console_owner();
        if TAKE_CONSOLE.swap(false, Ordering::AcqRel) || owner == cur || !slot::is_on(owner) {
            slot::set_console_owner(cur);
        }
        HALTED.store(false, Ordering::Release);
        SLICE_START.store(cpu::rdtsc(), Ordering::Release);
        guest_quota::cpu_enter(cur_unit(), cpu::rdtsc());
    }

    /// The current slot's guest is leaving the CPU for good (Stop, power
    /// off, a fault, a launch that failed).
    ///
    /// A product guest that the operator did not stop is booted again once
    /// for each Start ([`leave_plan`]); after that it is marked off and
    /// Start boots it. When another guest is still on, the CPU goes to it
    /// and this never returns. When it was the last guest this returns and
    /// the caller leaves to the idle loop, which boots a waiting slot.
    ///
    /// The lab guest (no product media) and a slot the scheduler never
    /// launched are not touched: the caller continues as it always did.
    ///
    /// Returns whether the caller should idle. `false` means another guest
    /// is still on and the switch onto it failed: that guest stays on.
    pub unsafe fn on_guest_left() -> bool {
        if !crate::arch::host_smp::assert_core0("on_guest_left") {
            return true;
        }
        let cur = slot::current();
        let was_on = slot::is_on(cur);
        let failed_launch = LAUNCHING.swap(false, Ordering::AcqRel);
        // Recall every core that still holds this slot, then drop the
        // unit words. set_on(false) is the on-bit only. Rebalance and the
        // COM2 stop flush run after GuestLock[cur] is released.
        let before = crate::arch::host_smp::queue_counts();
        recall_slot_cores(cur);
        crate::arch::host_smp::clear_slot_units(cur);
        crate::mgmt::guest_pin::clear_slot(cur);
        if was_on {
            guest_quota::cpu_charge(cur_unit(), cpu::rdtsc(), true);
        }
        clear_quota_hold();
        guest_quota::clear_slot(cur);
        crate::mgmt::guest_pause::note_stopped(cur);
        crate::mgmt::guest_tools::clear_slot(cur);
        slot::set_on(cur, false);
        let vmcs_cur = super::super::slot_vmcs();
        if vmcs_cur != 0 {
            let _ = ops::vmclear(vmcs_cur);
        }
        if crate::arch::host_smp::held_slot(crate::arch::host_smp::this_core()) == Some(cur) {
            crate::arch::host_smp::release_guest(cur);
        }
        crate::arch::host_smp::clear_lifecycle(cur);
        crate::arch::host_smp::rebalance_after_release(&before);
        serial::side_break();
        // SAFETY: core 0, GuestLock[cur] released. Staged stop lines only.
        unsafe { super::super::emit_pending_stop_summary() };
        if !was_on && !failed_launch && slot::first_on_except(cur).is_none() {
            return true;
        }
        let next = next_runnable_after_leave(
            cur,
            slot::is_on,
            crate::mgmt::guest_pause::frozen,
        )
        .map(|n| crate::arch::host_smp::home_slot_after_leave(cur, n));
        if next.is_none()
            && slot::first_on_except(cur).is_none()
            && !crate::devices::ide_cdrom::product_iso_window_armed()
        {
            return true;
        }
        let plan = if was_on {
            leave_plan(
                crate::mgmt::perc_boot_choice::guest_stopped(),
                RESTARTS.load(Ordering::Acquire),
            )
        } else {
            // It never entered. Do not loop on it.
            Leave::Off
        };
        match plan {
            Leave::StayOff => {}
            Leave::Restart => {
                RESTARTS.fetch_add(1, Ordering::AcqRel);
                RESTART_REASON.store(super::RESTART_SCHEDULER, Ordering::Release);
                AUTO_RESTART.store(true, Ordering::Release);
                crate::mgmt::perc_boot_choice::note_perc_relaunch();
            }
            Leave::Off => crate::mgmt::perc_boot_choice::note_guest_off(),
        }
        audit_log!(AuditEvent::VmStopped {
            guest_id: cur as u64
        });
        if was_on
            && LAB_AGAIN
                .compare_exchange(cur + 1, 0, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            // What the Guests page does on Start of a stopped row.
            let _ = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
            LAB_START.store(cur + 1, Ordering::Release);
            serial::write_line(
                "boot: lab second guest powered off and is started again (twoguest.txt; ADR-022; not ISO-INSTALL-OK)",
            );
        }
        let Some(next) = next else {
            if let Some(paused) = slot::first_on_except(cur) {
                serial::write_str("boot: guest slot ");
                serial::write_byte(b'0' + cur as u8);
                serial::write_line(" is off; remaining guests are paused (B10; not ISO-INSTALL-OK)");
                if slot::console_owner() == cur {
                    slot::set_console_owner(paused);
                }
                super::super::pause_core0_idle();
            }
            serial::write_str("boot: guest slot ");
            serial::write_byte(b'0' + cur as u8);
            serial::write_line(match plan {
                Leave::StayOff => " is off (ADR-022; not ISO-INSTALL-OK)",
                Leave::Restart => " left the CPU and boots again (ADR-022; not ISO-INSTALL-OK)",
                Leave::Off => {
                    " left the CPU and is off; Start boots it (ADR-022; not ISO-INSTALL-OK)"
                }
            });
            return true;
        };
        serial::set_linux_earlycon_share(false);
        serial::set_linux_high_half(false);
        if slot::console_owner() == cur {
            slot::set_console_owner(next);
        }
        let now = cpu::rdtsc();
        let home_v = select_home_vcpu(next);
        crate::arch::host_smp::acquire_guest(next);
        slot::set_current(next);
        if !switch_in(slot::unit(next, home_v), now) {
            // Keep GuestLock[next]. resume() enters the guest and
            // monitor_leave expects this slot's lock.
            crate::arch::host_smp::report_switch_kept(next, home_v);
            slot::set_current(next);
            return false;
        }
        serial::write_str_nowait("boot: guest slot ");
        serial::write_byte_nowait(b'0' + cur as u8);
        serial::write_str_nowait(match plan {
            Leave::StayOff => " is off; ",
            Leave::Restart => " left the CPU and boots again; ",
            Leave::Off => " left the CPU and is off; ",
        });
        serial::write_byte_nowait(b'0' + slot::on_count() as u8);
        serial::write_line_nowait(" guest(s) still on (ADR-022; not ISO-INSTALL-OK)");
        super::super::enter_guest()
    }
}

#[cfg(test)]
#[path = "guest_sched_test.rs"]
mod guest_sched_test;
