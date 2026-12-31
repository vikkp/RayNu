//! Host cores for B21 (ADR-024).
//!
//! Pillar: [D] [Z]
//! Proven Core: **outside**.
//!
//! Topology is read from EFI MP Services before ExitBootServices. No core is
//! started here. Core 0 writes the statics below once, before any other core
//! exists. Later cores read them.
//!
//! Invariants (plan section 5, WP5). `ASSIGNED[u]` is the core whose queue
//! holds unit `u`. A loaded VMCS is the one `note_loaded` recorded.
//!
//! - I1. A core switches in unit `u` only when `assigned(u)` is that core.
//! - I2. Only the core that loaded `u`'s VMCS executes VMX instructions on it.
//! - I3. That home changes only when the loaded core clears it, then the
//!   core that switches it in stores itself.
//! - I4. Core 0 keeps a unit whenever a slot is on. vCPU 0 leaves core 0
//!   only after Linux is up, and only when another unit stays.
//! - I5. A slot handed back to core 0 is not picked until that hand-off is taken.
//!
//! B17 pins narrow where a vCPU may go and never relax I1–I5. When the only
//! runnable unit on core 0 is pinned elsewhere and no other guest can take
//! its place, that unit stays on core 0. `pause_core0_idle` is not a
//! substitute: it assumes every slot is frozen and does not stage wire
//! traffic or adopt a live slot for reset and leave.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};

use crate::arch::cpu;

/// Same bound as `guest::slot::MAX_UNITS`. One schedulable unit per core.
pub const MAX_CORES: usize = 16;
pub const NO_CORE: u8 = 0xFF;
pub const KICK_VECTOR: u8 = 0xF2;
/// 2 MiB per non-zero core: VMXON page, canary, host stack.
pub const BLOCK_PAGES: usize = 512;
pub const BLOCK_BYTES: u64 = (BLOCK_PAGES * 4096) as u64;

/// One logical processor, as MP Services reports it.
#[derive(Clone, Copy)]
pub struct CpuInfo {
    pub apic_id: u32,
    pub package: u32,
    pub core: u32,
    pub thread: u32,
    pub enabled: bool,
    pub healthy: bool,
    pub bsp: bool,
}

/// `AP_BASE` is the block array. Written by core 0 in `probe_pre_ebs`.
static AP_BASE: AtomicU64 = AtomicU64::new(0);
/// Non-zero cores that have a block. Core index `i` (i ≥ 1) uses block `i - 1`.
static N_AP: AtomicUsize = AtomicUsize::new(0);
/// Cores we intend to start, including core 0. 1 until a multi-core probe sticks.
static USE: AtomicUsize = AtomicUsize::new(1);
/// Cores that reached VMXON. Stays 1 until `start_cores` (WP3).
static CORES_ONLINE: AtomicUsize = AtomicUsize::new(1);
static X2APIC: AtomicBool = AtomicBool::new(false);
static LOW_BASE: AtomicU64 = AtomicU64::new(0);
/// APIC id of each selected core, index 0 = BSP. Written by core 0 in the probe.
static APIC_IDS: [AtomicU32; MAX_CORES] = [const { AtomicU32::new(0) }; MAX_CORES];

/// No slot. [`CORE_HELD_SLOT`] uses this when the core holds no guest lock.
pub const NO_SLOT: u8 = 0xFF;

/// One guest slot's ticket. Cache-line aligned so two slots do not share a line.
///
/// `next` is +0, `owner` is +4, `holder` is +8, `last_holder` is +9.
/// The entry stub releases through `RDX`: it copies `holder` to
/// `last_holder`, stores `0xff` in `holder`, and `lock inc`s `owner`.
#[repr(C, align(64))]
pub struct GuestTicketLock {
    pub next: AtomicU32,
    pub owner: AtomicU32,
    pub holder: AtomicU8,
    pub last_holder: AtomicU8,
    _pad: [u8; 54],
}

impl GuestTicketLock {
    pub const fn new() -> Self {
        Self {
            next: AtomicU32::new(0),
            owner: AtomicU32::new(0),
            holder: AtomicU8::new(NO_CORE),
            last_holder: AtomicU8::new(NO_CORE),
            _pad: [0; 54],
        }
    }
}

const _: () = assert!(core::mem::offset_of!(GuestTicketLock, next) == 0);
const _: () = assert!(core::mem::offset_of!(GuestTicketLock, owner) == 4);
const _: () = assert!(core::mem::offset_of!(GuestTicketLock, holder) == 8);
const _: () = assert!(core::mem::offset_of!(GuestTicketLock, last_holder) == 9);

pub static GUEST_LOCKS: [GuestTicketLock; crate::guest::slot::MAX_GUESTS] =
    [const { GuestTicketLock::new() }; crate::guest::slot::MAX_GUESTS];
/// TSC when this core acquired the slot. One word per slot, not one global.
pub static GUEST_ENTER_TSC: [AtomicU64; crate::guest::slot::MAX_GUESTS] =
    [const { AtomicU64::new(0) }; crate::guest::slot::MAX_GUESTS];
/// Slot this core holds, or [`NO_SLOT`]. A core never holds two.
pub static CORE_HELD_SLOT: [AtomicU8; MAX_CORES] = [const { AtomicU8::new(NO_SLOT) }; MAX_CORES];
static HOLD_MAX: AtomicU64 = AtomicU64::new(0);
static WAIT_MAX: AtomicU64 = AtomicU64::new(0);
static STEADY_WAIT_MAX: AtomicU64 = AtomicU64::new(0);
static LIFE_WAIT_MAX: AtomicU64 = AtomicU64::new(0);
/// Nested lifecycle windows per slot. A wait while this is nonzero is not steady.
static LIFECYCLE_DEPTH: [AtomicU8; crate::guest::slot::MAX_GUESTS] =
    [const { AtomicU8::new(0) }; crate::guest::slot::MAX_GUESTS];
/// Exit reason and RIP last seen on each core. The wait snapshot is the
/// holder at the moment `lock_wait_max` grew.
static LAST_REASON: [AtomicU8; MAX_CORES] = [const { AtomicU8::new(0) }; MAX_CORES];
static LAST_RIP: [AtomicU64; MAX_CORES] = [const { AtomicU64::new(0) }; MAX_CORES];
static WAIT_CORE: AtomicU8 = AtomicU8::new(NO_CORE);
static WAIT_PREV: AtomicU8 = AtomicU8::new(NO_CORE);
static WAIT_REASON: AtomicU8 = AtomicU8::new(0);
static WAIT_RIP: AtomicU64 = AtomicU64::new(0);
static KICKS_TAKEN: AtomicU64 = AtomicU64::new(0);
static KICKS_SENT: AtomicU64 = AtomicU64::new(0);
static RECALLS: AtomicU64 = AtomicU64::new(0);
/// Core 0's host stack top, published when the guest VMCS is built.
static CORE0_STACK: AtomicU64 = AtomicU64::new(0);
/// Unit whose VMCS this core last entered. Written by that core as it leaves
/// the monitor, read by that core as it enters.
static CORE_UNIT: [AtomicU8; MAX_CORES] = [const { AtomicU8::new(0) }; MAX_CORES];
static IN_GUEST: [AtomicBool; MAX_CORES] = [const { AtomicBool::new(false) }; MAX_CORES];
/// Last checkpoint core 0 stored on its exit path. 0 until the first exit.
static EXIT_PHASE: AtomicU8 = AtomicU8::new(0);
/// `rdtsc` of that checkpoint. Core 1 treats a silent beat as a stalled exit.
static EXIT_BEAT: AtomicU64 = AtomicU64::new(0);
/// Low byte of the exit reason stored at checkpoint 1. Core 0 only.
static EXIT_REASON8: AtomicU8 = AtomicU8::new(0);
/// Guest RIP stored at checkpoint 1. Core 0 only.
static EXIT_RIP: AtomicU64 = AtomicU64::new(0);
/// Exits that stored checkpoint 1 on core 0.
static CORE0_EXITS: AtomicU64 = AtomicU64::new(0);
/// Set by the core that changed EPT. The target core flushes before its next entry.
static INVEPT_PENDING: [AtomicBool; MAX_CORES] = [const { AtomicBool::new(false) }; MAX_CORES];
/// Per-unit INVVPID request epoch. A remote TLB flush bumps this before it
/// looks at `IN_GUEST`, the Dekker twin of `INVEPT_PENDING`.
static INVVPID_REQ: [AtomicU64; crate::guest::slot::MAX_UNITS] =
    [const { AtomicU64::new(0) }; crate::guest::slot::MAX_UNITS];
/// Highest request epoch this unit has flushed.
static INVVPID_ACK: [AtomicU64; crate::guest::slot::MAX_UNITS] =
    [const { AtomicU64::new(0) }; crate::guest::slot::MAX_UNITS];
#[cfg(test)]
static INVVPID_COUNT: [AtomicU32; crate::guest::slot::MAX_UNITS + 1] =
    [const { AtomicU32::new(0) }; crate::guest::slot::MAX_UNITS + 1];
/// Work core 0 must do for a slot. Leave outranks reset so a stop is not
/// turned into a relaunch if both are posted. Service is the lowest: it
/// only brings vCPU 0 back so the next exit on core 0 can start an AP.
pub const REQ_NONE: u8 = 0;
pub const REQ_RESET: u8 = 1;
pub const REQ_LEAVE: u8 = 2;
pub const REQ_SERVICE: u8 = 3;
/// Pause: a remote vCPU hands the slot to core 0 so it can freeze.
/// Leave still outranks everything; reset outranks pause.
pub const REQ_PAUSE: u8 = 4;

static HOME_REQ: [AtomicU8; crate::guest::slot::MAX_GUESTS] =
    [const { AtomicU8::new(REQ_NONE) }; crate::guest::slot::MAX_GUESTS];

/// Higher rank wins. Leave, then reset, then pause, then service. The
/// numeric values are not the rank: service is 3 and still loses.
pub fn merge_home_req(cur: u8, req: u8) -> u8 {
    fn rank(r: u8) -> u8 {
        match r {
            REQ_LEAVE => 4,
            REQ_RESET => 3,
            REQ_PAUSE => 2,
            REQ_SERVICE => 1,
            _ => 0,
        }
    }
    if rank(req) > rank(cur) {
        req
    } else {
        cur
    }
}

pub fn post_home_req(slot: usize, req: u8) {
    if slot >= crate::guest::slot::MAX_GUESTS || req == REQ_NONE {
        return;
    }
    let cell = &HOME_REQ[slot];
    let mut cur = cell.load(Ordering::Acquire);
    loop {
        let next = merge_home_req(cur, req);
        if next == cur {
            return;
        }
        match cell.compare_exchange(cur, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return,
            Err(seen) => cur = seen,
        }
    }
}

/// Clear `req` only if it is still the posted request. A higher-ranked
/// `REQ_LEAVE` or `REQ_RESET` stays.
pub fn clear_home_req_if(slot: usize, req: u8) {
    if slot >= crate::guest::slot::MAX_GUESTS || req == REQ_NONE {
        return;
    }
    let _ = HOME_REQ[slot].compare_exchange(req, REQ_NONE, Ordering::AcqRel, Ordering::Acquire);
}

pub fn home_req_pending(slot: usize) -> bool {
    slot < crate::guest::slot::MAX_GUESTS && HOME_REQ[slot].load(Ordering::Acquire) != REQ_NONE
}

/// True when any slot has a posted home request. Does not consume it.
pub fn home_req_pending_any() -> bool {
    (0..crate::guest::slot::MAX_GUESTS).any(home_req_pending)
}

/// Lowest slot with a request. Clears it. Core 0 switches to that slot
/// before it stops or resets.
pub fn take_home_req() -> Option<(usize, u8)> {
    for s in 0..crate::guest::slot::MAX_GUESTS {
        let v = HOME_REQ[s].swap(REQ_NONE, Ordering::AcqRel);
        if v != REQ_NONE {
            return Some((s, v));
        }
    }
    None
}

/// Core whose queue holds the unit. 0 until placement. The monitor writes it.
static ASSIGNED: [AtomicU8; MAX_CORES] = [const { AtomicU8::new(0) }; MAX_CORES];
/// Core whose VMCS for this unit is active. [`NO_CORE`] when it is not.
static HOME: [AtomicU8; MAX_CORES] = [const { AtomicU8::new(NO_CORE) }; MAX_CORES];
/// Core 0 asked this core to VMCLEAR its VMCS and stop entering it.
static RECALL: [AtomicBool; MAX_CORES] = [const { AtomicBool::new(false) }; MAX_CORES];
/// The core has finished the recall. Starts finished so a wait is not stuck.
static RECALL_DONE: [AtomicBool; MAX_CORES] = [const { AtomicBool::new(true) }; MAX_CORES];
/// This core has VMPTRLDed a guest VMCS it must VMCLEAR before the VMCS moves.
static VMCS_LOADED: [AtomicBool; MAX_CORES] = [const { AtomicBool::new(false) }; MAX_CORES];

/// Slot this core holds, if any.
pub fn held_slot(core: usize) -> Option<usize> {
    if core >= MAX_CORES {
        return None;
    }
    let s = CORE_HELD_SLOT[core].load(Ordering::Acquire);
    if s == NO_SLOT || s as usize >= crate::guest::slot::MAX_GUESTS {
        None
    } else {
        Some(s as usize)
    }
}

/// Take `GuestLock[slot]`. Faults if this core already holds a slot.
pub fn acquire_guest(slot: usize) {
    let core = this_core().min(MAX_CORES - 1);
    let slot = slot.min(crate::guest::slot::MAX_GUESTS - 1);
    let held = CORE_HELD_SLOT[core].load(Ordering::Acquire);
    if held != NO_SLOT {
        direct_fault_line(b"boot: B22 core already holds a guest lock", core, held);
        loop {
            core::hint::spin_loop();
        }
    }
    let lock = &GUEST_LOCKS[slot];
    let ticket = lock.next.fetch_add(1, Ordering::AcqRel);
    while lock.owner.load(Ordering::Acquire) != ticket {
        core::hint::spin_loop();
    }
    lock.holder.store(core as u8, Ordering::Release);
    CORE_HELD_SLOT[core].store(slot as u8, Ordering::Release);
    GUEST_ENTER_TSC[slot].store(cpu::rdtsc(), Ordering::Release);
}

/// Drop `GuestLock[slot]`. Faults if this core does not hold it.
pub fn release_guest(slot: usize) {
    let core = this_core().min(MAX_CORES - 1);
    let slot = slot.min(crate::guest::slot::MAX_GUESTS - 1);
    if CORE_HELD_SLOT[core].load(Ordering::Acquire) != slot as u8 {
        direct_fault_line(
            b"boot: B22 release of a guest lock this core does not hold",
            core,
            CORE_HELD_SLOT[core].load(Ordering::Acquire),
        );
        loop {
            core::hint::spin_loop();
        }
    }
    let lock = &GUEST_LOCKS[slot];
    if lock.holder.load(Ordering::Acquire) != core as u8 {
        direct_fault_line(
            b"boot: B22 guest lock holder is another core",
            core,
            lock.holder.load(Ordering::Acquire),
        );
        loop {
            core::hint::spin_loop();
        }
    }
    note_hold(slot);
    lock.last_holder.store(core as u8, Ordering::Release);
    lock.holder.store(NO_CORE, Ordering::Release);
    CORE_HELD_SLOT[core].store(NO_SLOT, Ordering::Release);
    lock.owner.fetch_add(1, Ordering::Release);
}

/// Drop whatever slot this core holds. The E4 idle loop calls this.
pub fn release_held_if_any() {
    if let Some(slot) = held_slot(this_core()) {
        release_guest(slot);
    }
}

/// The entry stub already cleared `holder` and advanced `owner`.
/// [`monitor_leave`] has cleared [`CORE_HELD_SLOT`]. This finishes a
/// direct `VMLAUNCH` that does not go through that stub.
pub fn release_ticket_after_leave(slot: usize) {
    let slot = slot.min(crate::guest::slot::MAX_GUESTS - 1);
    let lock = &GUEST_LOCKS[slot];
    let prev = lock.holder.load(Ordering::Acquire);
    lock.last_holder.store(prev, Ordering::Release);
    lock.holder.store(NO_CORE, Ordering::Release);
    lock.owner.fetch_add(1, Ordering::Release);
}

/// `true` when `core` holds `slot`.
pub fn holder_is(core: usize, slot: usize) -> bool {
    slot < crate::guest::slot::MAX_GUESTS
        && core < MAX_CORES
        && GUEST_LOCKS[slot].holder.load(Ordering::Acquire) == core as u8
}

/// Checkpoint on core 0's exit path. Core 1 reads it and does not take the lock.
///
/// 1 reason and RIP stored, 2 the page tick returned, 3 exit dispatch
/// returned, 4 arming the preemption timer, 5 leaving the monitor,
/// 6 the host-stack check passed.
pub fn note_exit_phase(phase: u8) {
    EXIT_PHASE.store(phase, Ordering::Release);
    EXIT_BEAT.store(cpu::rdtsc(), Ordering::Release);
}

/// Core 0's exit reason and guest RIP, stored with checkpoint 1.
/// Counts one core 0 exit.
pub fn note_core0_exit(reason: u32, rip: u64) {
    let core = this_core().min(MAX_CORES - 1);
    LAST_REASON[core].store((reason & 0xFF) as u8, Ordering::Release);
    LAST_RIP[core].store(rip, Ordering::Release);
    if core != 0 {
        return;
    }
    EXIT_REASON8.store((reason & 0xFF) as u8, Ordering::Release);
    EXIT_RIP.store(rip, Ordering::Release);
    CORE0_EXITS.fetch_add(1, Ordering::Release);
}

pub fn core0_exits() -> u64 {
    CORE0_EXITS.load(Ordering::Acquire)
}

/// Highest online core, when there is one besides core 0. It writes the
/// pulse and is not a place for a vCPU.
pub fn watchdog_core(online: usize) -> Option<usize> {
    if online <= 1 {
        None
    } else {
        Some(online - 1)
    }
}

pub fn is_watchdog_core(core: usize) -> bool {
    watchdog_core(cores_online()) == Some(core)
}

/// One COM2 line once core 0 has been silent for two seconds.
///
/// `p` is the last checkpoint. `g` is core 0's in-guest flag. `h` is the
/// core that holds the ticket (`ff` is none; it changes with the ticket,
/// not in `monitor_leave`). `o` and `n` are the ticket counters:
/// `n - o` is 0 when the lock is free or a release left the counters equal,
/// 1 when one core holds it, and 2 or more when another core is queued.
/// `r` is the low byte of the exit reason at checkpoint 1. `rip` is the
/// guest RIP stored there. `x` is core 0's exit count, `t` is the guest TX
/// ring length, and `d` is bytes an earlier pulse did not get onto COM2.
pub fn format_b21_pulse(
    phase: u8,
    in_guest: bool,
    holder: u8,
    owner: u32,
    next: u32,
    reason: u8,
    rip: u64,
    exits: u64,
    ring: u64,
    dropped: u64,
    out: &mut [u8],
) -> usize {
    let mut n = push_bytes(out, 0, b"boot: B21 pulse p=");
    n = push_byte(out, n, b'0' + phase.min(9));
    n = push_bytes(out, n, b" g=");
    n = push_byte(out, n, if in_guest { b'1' } else { b'0' });
    n = push_bytes(out, n, b" h=");
    n = push_hex2(out, n, holder);
    n = push_bytes(out, n, b" o=");
    n = push_hex32(out, n, owner);
    n = push_bytes(out, n, b" n=");
    n = push_hex32(out, n, next);
    n = push_bytes(out, n, b" r=");
    n = push_hex2(out, n, reason);
    n = push_bytes(out, n, b" rip=");
    n = push_hex64(out, n, rip);
    n = push_bytes(out, n, b" x=");
    n = push_dec(out, n, exits);
    n = push_bytes(out, n, b" t=");
    n = push_dec(out, n, ring);
    n = push_bytes(out, n, b" d=");
    n = push_dec(out, n, dropped);
    push_bytes(out, n, b"\r\n")
}

fn push_bytes(out: &mut [u8], mut n: usize, bytes: &[u8]) -> usize {
    for &b in bytes {
        n = push_byte(out, n, b);
    }
    n
}

fn push_byte(out: &mut [u8], n: usize, b: u8) -> usize {
    if n < out.len() {
        out[n] = b;
    }
    n + 1
}

fn push_hex2(out: &mut [u8], n: usize, v: u8) -> usize {
    let hex = b"0123456789abcdef";
    let n = push_byte(out, n, hex[(v >> 4) as usize]);
    push_byte(out, n, hex[(v & 0xF) as usize])
}

fn push_hex32(out: &mut [u8], mut n: usize, v: u32) -> usize {
    let hex = b"0123456789abcdef";
    for i in (0..8).rev() {
        n = push_byte(out, n, hex[((v >> (i * 4)) & 0xF) as usize]);
    }
    n
}

fn push_hex64(out: &mut [u8], mut n: usize, v: u64) -> usize {
    let hex = b"0123456789abcdef";
    for i in (0..16).rev() {
        n = push_byte(out, n, hex[((v >> (i * 4)) & 0xF) as usize]);
    }
    n
}

/// Called from the watchdog core, which does not hold the monitor. One line
/// every time the caller asks, whether or not core 0 is still checkpointing.
/// Writes straight to COM2, not the guest ring. `d` is drops before this line.
/// Print the pulse when `pulse.txt` is present, or when core 0 has stalled.
/// RayNu-F (`raynu_f_running`) prints neither and does not spend the dump.
pub fn stall_report_due(
    pulse: bool,
    firmware: bool,
    prev: u64,
    exits: u64,
    ring: u64,
    already: bool,
) -> bool {
    if firmware {
        return false;
    }
    pulse || tx_dump_due(prev, exits, ring, already)
}

/// The exit count moved, so the one-shot dump may fire on the next stall.
pub fn stall_rearm(prev: u64, exits: u64) -> bool {
    prev != u64::MAX && exits != prev
}

pub fn emit_core0_pulse(_now: u64) {
    let exits = CORE0_EXITS.load(Ordering::Acquire);
    static PREV: AtomicU64 = AtomicU64::new(u64::MAX);
    static DONE: AtomicBool = AtomicBool::new(false);
    let prev = PREV.swap(exits, Ordering::AcqRel);
    if stall_rearm(prev, exits) {
        DONE.store(false, Ordering::Release);
    }
    let ring = crate::boot::serial::guest_tx_len() as u64;
    let firmware = crate::vmx::guest_uefi::any_firmware_phase();
    let already = DONE.load(Ordering::Acquire);
    if !stall_report_due(
        crate::boot::raynu_f_flag::host_pulse(),
        firmware,
        prev,
        exits,
        ring,
        already,
    ) {
        return;
    }
    let mut buf = [0u8; 160];
    let n = format_b21_pulse(
        EXIT_PHASE.load(Ordering::Acquire),
        IN_GUEST[0].load(Ordering::Acquire),
        pulse_holder(),
        pulse_owner(),
        pulse_next(),
        EXIT_REASON8.load(Ordering::Acquire),
        EXIT_RIP.load(Ordering::Acquire),
        exits,
        ring,
        u64::from(crate::boot::serial::com2_direct_dropped()),
        &mut buf,
    );
    let n = n.min(buf.len());
    let _ = crate::boot::serial::com2_bytes_direct(&buf[..n]);
    if tx_dump_due(prev, exits, ring, already) && DONE.swap(true, Ordering::AcqRel) == false {
        dump_guest_tx();
    }
}

/// `prev` is the exit count from the previous pulse. `u64::MAX` means there
/// was no previous pulse. A dump is due when that count has not moved and
/// either an exit has been recorded or the ring is holding bytes.
pub fn tx_dump_due(prev: u64, exits: u64, ring: u64, already: bool) -> bool {
    !already && prev != u64::MAX && prev == exits && (exits > 0 || ring > 0)
}

fn dump_guest_tx() {
    let mut hdr = [0u8; 24];
    let n = push_bytes(&mut hdr, 0, b"boot: B21 guest tx\r\n");
    let _ = crate::boot::serial::com2_bytes_direct(&hdr[..n.min(hdr.len())]);
    let mut buf = [0u8; 128];
    let mut off = 0usize;
    loop {
        let n = crate::boot::serial::guest_tx_copy_at(off, &mut buf);
        if n == 0 {
            break;
        }
        let _ = crate::boot::serial::com2_bytes_direct(&buf[..n]);
        off += n;
    }
    let _ = crate::boot::serial::com2_bytes_direct(b"\r\n");
}

pub fn kicks_taken() -> u64 {
    KICKS_TAKEN.load(Ordering::Acquire)
}

pub fn kicks_sent() -> u64 {
    KICKS_SENT.load(Ordering::Acquire)
}

pub fn recalls() -> u64 {
    RECALLS.load(Ordering::Acquire)
}

pub fn hold_max_ticks() -> u64 {
    HOLD_MAX.load(Ordering::Acquire)
}

pub fn wait_max_ticks() -> u64 {
    WAIT_MAX.load(Ordering::Acquire)
}

pub fn assigned(unit: usize) -> usize {
    if unit >= MAX_CORES {
        return 0;
    }
    ASSIGNED[unit].load(Ordering::Acquire) as usize
}

/// Home the unit on `core`. The monitor is the only writer.
/// Core that last loaded `unit`'s VMCS, or [`NO_CORE`] when none has.
pub fn home_of(unit: usize) -> usize {
    if unit >= MAX_CORES {
        return NO_CORE as usize;
    }
    HOME[unit].load(Ordering::Acquire) as usize
}

pub fn set_home(unit: usize, core: u8) {
    if unit < MAX_CORES {
        HOME[unit].store(core, Ordering::Release);
    }
}

/// `None` when every unit of `slot` is down, on core 0's queue, and not homed.
pub fn slot_launch_block(slot: usize) -> Option<crate::vmx::guest_uefi::guest_sched::LaunchBlock> {
    use crate::guest::slot;
    use crate::vmx::guest_uefi::guest_sched::launch_block;
    let mut assigned = [0u8; slot::MAX_VCPUS];
    let mut home = [NO_CORE; slot::MAX_VCPUS];
    for v in 0..slot::MAX_VCPUS {
        let u = slot::unit(slot, v);
        assigned[v] = self::assigned(u) as u8;
        home[v] = home_of(u) as u8;
    }
    launch_block(slot::up_mask(slot), &assigned, &home)
}

/// Drop bookkeeping for every unit of `slot`. The caller has already
/// recalled any core that still holds a VMCS.
pub fn release_slot_units(slot: usize) {
    let before = queue_counts();
    release_slot_units_with_before(slot, &before);
}

/// Same as [`release_slot_units`], with queue lengths taken before any
/// recall moved those units back to core 0.
pub fn release_slot_units_with_before(slot: usize, before: &[u8; MAX_CORES]) {
    clear_slot_units(slot);
    rebalance_after_release(before);
}

/// Clear `ASSIGNED`, `HOME`, `vcpu_up`, and `slot_vcpu` for `slot`.
/// Does not rebalance. The caller recalls first.
pub fn clear_slot_units(slot: usize) {
    use crate::guest::slot;
    for v in 0..slot::MAX_VCPUS {
        let u = slot::unit(slot, v);
        assign_unit(u, 0);
        set_home(u, NO_CORE);
        slot::set_vcpu_up(slot, v, false);
        if u < slot::MAX_UNITS {
            INVVPID_ACK[u].store(INVVPID_REQ[u].load(Ordering::Acquire), Ordering::Release);
        }
    }
    slot::set_slot_vcpu(slot, 0);
}

/// Queue lengths by core. Only a launched vCPU counts. An off unit stays
/// assigned to core 0, and counting it would make core 0 look full.
pub fn queue_counts() -> [u8; MAX_CORES] {
    use crate::guest::slot;
    let mut counts = [0u8; MAX_CORES];
    for s in 0..slot::MAX_GUESTS {
        if !slot::is_on(s) || crate::mgmt::guest_pause::frozen(s) {
            continue;
        }
        for v in 0..slot::MAX_VCPUS {
            if !slot::vcpu_up(s, v) {
                continue;
            }
            let core = assigned(slot::unit(s, v));
            if core < MAX_CORES {
                counts[core] = counts[core].saturating_add(1);
            }
        }
    }
    counts
}

/// Donor core for a vacated non-zero core. The watchdog is neither donor
/// nor target. A donor must already hold more than one unit.
pub fn pick_rebalance(counts: &[u8], vacated: usize, watchdog: Option<usize>) -> Option<usize> {
    if vacated == 0 || watchdog == Some(vacated) {
        return None;
    }
    if counts.get(vacated).copied().unwrap_or(1) != 0 {
        return None;
    }
    let mut donor = None;
    let mut best = 1u8;
    for (core, &n) in counts.iter().enumerate() {
        if core == vacated || watchdog == Some(core) {
            continue;
        }
        if n > best {
            donor = Some(core);
            best = n;
        }
    }
    donor
}

pub fn rebalance_after_release(before: &[u8; MAX_CORES]) {
    if this_core() != 0 {
        return;
    }
    let mut after = queue_counts();
    let watchdog = watchdog_core(cores_online());
    for vacated in 1..MAX_CORES {
        if before[vacated] == 0 || after[vacated] != 0 {
            continue;
        }
        let mut counts = after;
        let found = loop {
            let Some(donor) = pick_rebalance(&counts, vacated, watchdog) else {
                break None;
            };
            // Core 0's VMCS is current on this path. `offload` moves an excess
            // core-0 unit on the next `Pick::Switch`, after that VMCS is saved.
            if donor == 0 {
                break None;
            }
            match live_donor_unit(donor, vacated) {
                Some(unit) => break Some((donor, unit)),
                // No unit there may move (pinned elsewhere, or a vCPU 0
                // that must stay). Try the next donor. Each miss drops one
                // core, so the loop ends within `MAX_CORES` rounds.
                None => counts[donor] = 0,
            }
        };
        let Some((donor, unit)) = found else {
            continue;
        };
        let _life = LifecycleGuard::enter(crate::guest::slot::unit_slot(unit));
        #[cfg(target_os = "uefi")]
        unsafe {
            recall_unit(unit);
        }
        set_home(unit, NO_CORE);
        assign_unit(unit, vacated);
        wake_core(vacated);
        // The recall may also have sent the unit `donor` was running to
        // core 0, so count again. `donor` is parked: wake it for the rest.
        after = queue_counts();
        if after[donor] > 0 {
            wake_core(donor);
        }
        emit_place(crate::guest::slot::unit_slot(unit), crate::guest::slot::unit_vcpu(unit), vacated);
    }
}

/// A launched vCPU on `donor`. vCPU 0 moves only once Linux is up and no
/// home or AP request is waiting, the same rule as [`offload`]. A pinned
/// unit moves only inside its mask.
fn live_donor_unit(donor: usize, target: usize) -> Option<usize> {
    use crate::guest::slot;
    for s in 0..slot::MAX_GUESTS {
        if !slot::is_on(s) || crate::mgmt::guest_pause::frozen(s) {
            continue;
        }
        if !slot_allows(s, target) {
            continue;
        }
        for v in 0..slot::MAX_VCPUS {
            if !slot::vcpu_up(s, v) {
                continue;
            }
            let unit = slot::unit(s, v);
            if assigned(unit) != donor {
                continue;
            }
            if v == 0 && !bsp_rebalance_ok(s) {
                continue;
            }
            return Some(unit);
        }
    }
    None
}

fn bsp_rebalance_ok(slot: usize) -> bool {
    #[cfg(target_os = "uefi")]
    {
        crate::vmx::guest_uefi::bsp_past_firmware(slot)
            && !home_req_pending(slot)
            && !crate::devices::lapic_virt::ap_request_pending_on(slot)
    }
    #[cfg(not(target_os = "uefi"))]
    {
        let _ = slot;
        false
    }
}

/// `MONITOR`/`MWAIT` is safe only when no guest LAPIC deadline is armed.
/// Host `RFLAGS.IF` is 0, so MWAIT on the mailbox does not wake for a timer.
pub fn mwait_allowed(has_mwait: bool, deadline: Option<u64>) -> bool {
    has_mwait && deadline.is_none()
}

/// COM2: this start or relaunch is refused.
pub fn report_launch_refused(
    slot: usize,
    block: crate::vmx::guest_uefi::guest_sched::LaunchBlock,
) {
    use crate::vmx::guest_uefi::guest_sched::LaunchBlock;
    let (word, v, core) = match block {
        LaunchBlock::Up(v) => ("up", v, 0u8),
        LaunchBlock::Assigned(v, c) => ("assigned", v, c),
        LaunchBlock::Homed(v, c) => ("homed", v, c),
    };
    let mut buf = [0u8; 128];
    let mut n = push(&mut buf, 0, b"boot: B21 guest slot ");
    n = push_dec(&mut buf, n, slot as u64);
    n = push(&mut buf, n, b" not launched: vcpu ");
    n = push_dec(&mut buf, n, v as u64);
    n = push(&mut buf, n, b" ");
    n = push(&mut buf, n, word.as_bytes());
    if !matches!(block, LaunchBlock::Up(_)) {
        n = push(&mut buf, n, b" ");
        n = push_dec(&mut buf, n, u64::from(core));
    }
    n = push(&mut buf, n, b" (ADR-024)\r\n");
    let n = n.min(buf.len());
    let _ = crate::boot::serial::com2_bytes_direct(&buf[..n]);
}

pub fn assign_unit(unit: usize, core: usize) {
    if unit >= MAX_CORES {
        return;
    }
    ASSIGNED[unit].store(core.min(MAX_CORES - 1) as u8, Ordering::Release);
}

/// The core has a guest VMCS loaded. A later recall VMCLEARs it.
pub fn note_loaded(core: usize) {
    if core < MAX_CORES {
        VMCS_LOADED[core].store(true, Ordering::Release);
    }
}

/// `true` once, when this core had loaded a VMCS. The caller VMCLEARs it.
pub fn take_loaded(core: usize) -> bool {
    core < MAX_CORES && VMCS_LOADED[core].swap(false, Ordering::AcqRel)
}

/// Ask `core` to give its VMCS back. Core 0 is never recalled.
pub fn request_recall(core: usize) {
    if core == 0 || core >= MAX_CORES {
        return;
    }
    RECALL_DONE[core].store(false, Ordering::Release);
    RECALL[core].store(true, Ordering::Release);
    RECALLS.fetch_add(1, Ordering::Relaxed);
    poke_core(core);
}

pub fn recall_waiting(core: usize) -> bool {
    core < MAX_CORES && RECALL[core].load(Ordering::Acquire)
}

pub fn recall_finished(core: usize) -> bool {
    core >= MAX_CORES || RECALL_DONE[core].load(Ordering::Acquire)
}

pub fn finish_recall(core: usize) {
    if core >= MAX_CORES {
        return;
    }
    RECALL[core].store(false, Ordering::Release);
    RECALL_DONE[core].store(true, Ordering::Release);
}

/// A vCPU is homed on a core other than core 0.
pub fn remote_placed() -> bool {
    ASSIGNED.iter().any(|a| a.load(Ordering::Acquire) != 0)
}

pub fn vmcs_loaded_on(core: usize) -> bool {
    core < MAX_CORES && VMCS_LOADED[core].load(Ordering::Acquire)
}

/// This exit is a core that is running a placed vCPU.
///
/// Until that happens, every exit is core 0's. A stack pointer that falls
/// inside an AP block must not divert CPU 0 onto the AP resume path.
pub fn running_remote(core: usize) -> bool {
    core != 0 && (remote_placed() || vmcs_loaded_on(core))
}

/// `true` while some other core is in a guest and still owes an INVEPT.
pub fn invept_owed_by_a_guest() -> bool {
    let me = this_core();
    let n = cores_online().min(MAX_CORES);
    (0..n).any(|c| {
        c != me
            && IN_GUEST[c].load(Ordering::SeqCst)
            && INVEPT_PENDING[c].load(Ordering::SeqCst)
    })
}

/// Flush this core, then the pending bit on every other online core.
/// A core that is in a guest is kicked and this core waits until that
/// guest has exited and flushed.
///
/// # Safety
/// VMX root. The caller holds the monitor. `INVEPT` is valid.
pub unsafe fn invept_everywhere() {
    crate::memory::ept_hw::invept_global();
    if cores_online() <= 1 {
        return;
    }
    let me = this_core();
    let n = cores_online().min(MAX_CORES);
    let mut wait = false;
    for c in 0..n {
        if c == me {
            continue;
        }
        INVEPT_PENDING[c].store(true, Ordering::SeqCst);
        if IN_GUEST[c].load(Ordering::SeqCst) {
            poke_core(c);
            wait = true;
        }
    }
    if wait {
        #[cfg(target_os = "uefi")]
        yield_guest_until(None, || !invept_owed_by_a_guest());
    }
}

/// Flush this core's pending INVEPT. Called with the monitor held.
///
/// # Safety
/// VMX root. `INVEPT` is valid.
pub unsafe fn take_pending_invept() {
    let core = this_core().min(MAX_CORES - 1);
    if INVEPT_PENDING[core].swap(false, Ordering::AcqRel) {
        crate::memory::ept_hw::invept_global();
    }
}

/// Older name. The eight guest-UEFI sites call [`invept_everywhere`].
///
/// # Safety
/// Same as [`invept_everywhere`].
pub unsafe fn invept_guests() {
    invept_everywhere();
}

/// INVVPID one Windows VPID. Type 1 when the CPU advertises it, else type 2.
/// Host tests count the call per VPID and do not execute `invvpid`.
///
/// # Safety
/// VMX root on UEFI. `vpid == 0` is a no-op.
pub unsafe fn invvpid_context(vpid: u16) {
    if vpid == 0 {
        return;
    }
    #[cfg(test)]
    {
        let i = vpid as usize;
        if i < INVVPID_COUNT.len() {
            INVVPID_COUNT[i].fetch_add(1, Ordering::Relaxed);
        }
        return;
    }
    #[cfg(all(target_os = "uefi", not(test)))]
    {
        let cap = cpu::rdmsr(crate::arch::cpu::IA32_VMX_EPT_VPID_CAP);
        let typ = if cap & (1 << 41) != 0 {
            1u64
        } else if cap & (1 << 42) != 0 {
            2u64
        } else {
            return;
        };
        let desc = [u64::from(vpid), 0];
        core::arch::asm!(
            "invvpid {typ}, [{desc}]",
            typ = in(reg) typ,
            desc = in(reg) desc.as_ptr(),
            options(nostack),
        );
    }
    #[cfg(all(not(test), not(target_os = "uefi")))]
    {
        let _ = vpid;
    }
}

/// Flush this unit when a remote shootdown posted a newer epoch.
///
/// # Safety
/// VMX root. The caller is the core that owns `unit`.
pub unsafe fn flush_pending_invvpid(unit: usize) {
    if unit >= crate::guest::slot::MAX_UNITS {
        return;
    }
    let req = INVVPID_REQ[unit].load(Ordering::SeqCst);
    if INVVPID_ACK[unit].load(Ordering::Acquire) < req {
        invvpid_context((unit + 1) as u16);
        INVVPID_ACK[unit].fetch_max(req, Ordering::SeqCst);
    }
}

/// `true` when a remote core is still in a guest on a target unit whose
/// ACK is behind `need`. A parked target is not owed: it flushes on the
/// next [`monitor_leave`]. A non-target guest is never owed.
pub fn invvpid_owed(slot: usize, need: &[u64; crate::guest::slot::MAX_VCPUS]) -> bool {
    use crate::guest::slot;
    let me = this_core();
    let n = cores_online().min(MAX_CORES);
    for v in 0..slot::MAX_VCPUS {
        if need[v] == 0 {
            continue;
        }
        let u = slot::unit(slot, v);
        if u >= slot::MAX_UNITS {
            continue;
        }
        if INVVPID_ACK[u].load(Ordering::SeqCst) >= need[v] {
            continue;
        }
        let owed = (0..n).any(|c| {
            c != me
                && IN_GUEST[c].load(Ordering::SeqCst)
                && CORE_UNIT[c].load(Ordering::SeqCst) == u as u8
        });
        if owed {
            return true;
        }
    }
    false
}

fn kick_invvpid_targets(slot: usize, need: &[u64; crate::guest::slot::MAX_VCPUS]) {
    use crate::guest::slot;
    let me = this_core();
    let n = cores_online().min(MAX_CORES);
    for c in 0..n {
        if c == me || !IN_GUEST[c].load(Ordering::SeqCst) {
            continue;
        }
        let u = CORE_UNIT[c].load(Ordering::SeqCst) as usize;
        if slot::unit_slot(u) != slot {
            continue;
        }
        let v = slot::unit_vcpu(u);
        if v < slot::MAX_VCPUS
            && need[v] != 0
            && u < slot::MAX_UNITS
            && INVVPID_ACK[u].load(Ordering::SeqCst) < need[v]
        {
            poke_core(c);
        }
    }
}

/// Synchronous remote-INVVPID shootdown for one guest slot.
///
/// Self is flushed here. A target that is not `IN_GUEST` flushes on its
/// next entry. A target that is in a guest is kicked, and this core drops
/// `GuestLock` until that core exits and acknowledges.
///
/// # Safety
/// VMX root. The caller holds `GuestLock[slot]`.
pub unsafe fn invvpid_shootdown(slot: usize, me_vcpu: usize, target_mask: u64) {
    use crate::guest::slot;
    let mut need = [0u64; slot::MAX_VCPUS];
    let mut flush_self = false;
    let n = slot::vcpus_of(slot).min(slot::MAX_VCPUS);
    for v in 0..n {
        if target_mask & (1u64 << v) == 0 {
            continue;
        }
        if v == me_vcpu {
            flush_self = true;
        } else if slot::vcpu_up(slot, v) {
            let u = slot::unit(slot, v);
            if u < slot::MAX_UNITS {
                need[v] = INVVPID_REQ[u].fetch_add(1, Ordering::SeqCst).wrapping_add(1);
            }
        }
    }
    if flush_self && me_vcpu < slot::MAX_VCPUS {
        let me_u = slot::unit(slot, me_vcpu);
        let req = if me_u < slot::MAX_UNITS {
            INVVPID_REQ[me_u].load(Ordering::SeqCst)
        } else {
            0
        };
        invvpid_context((me_u + 1) as u16);
        if me_u < slot::MAX_UNITS && req != 0 {
            INVVPID_ACK[me_u].fetch_max(req, Ordering::SeqCst);
        }
    }
    if cores_online() <= 1 {
        return;
    }
    let me = this_core();
    let cores = cores_online().min(MAX_CORES);
    let mut wait = false;
    for c in 0..cores {
        if c == me || !IN_GUEST[c].load(Ordering::SeqCst) {
            continue;
        }
        let u = CORE_UNIT[c].load(Ordering::SeqCst) as usize;
        if slot::unit_slot(u) != slot {
            continue;
        }
        let v = slot::unit_vcpu(u);
        if v < slot::MAX_VCPUS
            && need[v] != 0
            && u < slot::MAX_UNITS
            && INVVPID_ACK[u].load(Ordering::SeqCst) < need[v]
        {
            poke_core(c);
            wait = true;
        }
    }
    if wait {
        let mut polls = 0u32;
        yield_guest_until(None, || {
            if !slot::is_on(slot) || !invvpid_owed(slot, &need) {
                return true;
            }
            polls = polls.wrapping_add(1);
            if polls & 0xFFF == 0 {
                kick_invvpid_targets(slot, &need);
            }
            false
        });
    }
}

#[cfg(test)]
pub fn set_in_guest_for_test(core: usize, on: bool) {
    if core < MAX_CORES {
        IN_GUEST[core].store(on, Ordering::SeqCst);
    }
}

#[cfg(test)]
pub fn set_core_unit_for_test(core: usize, unit: usize) {
    if core < MAX_CORES {
        CORE_UNIT[core].store(unit as u8, Ordering::SeqCst);
    }
}

#[cfg(test)]
pub fn invvpid_req_for_test(unit: usize) -> u64 {
    if unit < crate::guest::slot::MAX_UNITS {
        INVVPID_REQ[unit].load(Ordering::SeqCst)
    } else {
        0
    }
}

#[cfg(test)]
pub fn invvpid_ack_for_test(unit: usize) -> u64 {
    if unit < crate::guest::slot::MAX_UNITS {
        INVVPID_ACK[unit].load(Ordering::SeqCst)
    } else {
        0
    }
}

#[cfg(test)]
pub fn invvpid_count_for_test(vpid: u16) -> u32 {
    let i = vpid as usize;
    if i < INVVPID_COUNT.len() {
        INVVPID_COUNT[i].load(Ordering::Relaxed)
    } else {
        0
    }
}

#[cfg(test)]
pub fn bump_invvpid_req_for_test(unit: usize) -> u64 {
    if unit < crate::guest::slot::MAX_UNITS {
        INVVPID_REQ[unit].fetch_add(1, Ordering::SeqCst).wrapping_add(1)
    } else {
        0
    }
}

#[cfg(test)]
pub fn reset_invvpid_for_test() {
    for u in 0..crate::guest::slot::MAX_UNITS {
        INVVPID_REQ[u].store(0, Ordering::SeqCst);
        INVVPID_ACK[u].store(0, Ordering::SeqCst);
    }
    for c in &INVVPID_COUNT {
        c.store(0, Ordering::Relaxed);
    }
    for c in 0..MAX_CORES {
        IN_GUEST[c].store(false, Ordering::SeqCst);
        CORE_UNIT[c].store(0, Ordering::SeqCst);
    }
    set_cores_online_for_test(1);
    set_test_core(0);
}

/// Wake a sleeping core and, when it is in a guest, send the kick IPI.
///
/// One core online does not send. `EFI\\RayNu\\nokick.txt` does not send.
/// The mailbox store still happens, so correctness does not depend on the IPI.
pub fn poke_core(core: usize) {
    wake_core(core);
    if cores_online() <= 1 || core == this_core() || core >= MAX_CORES {
        return;
    }
    if !IN_GUEST[core].load(Ordering::Acquire) {
        return;
    }
    if crate::boot::raynu_f_flag::host_nokick() {
        return;
    }
    #[cfg(target_os = "uefi")]
    unsafe {
        let id = APIC_IDS[core].load(Ordering::Acquire);
        // SAFETY: this core holds the monitor; the destination is another
        // online core's APIC id. KANI-TARGET: host kick IPI (outside Proven Core).
        let _ = crate::arch::apic::send_ipi(id, KICK_VECTOR);
    }
    KICKS_SENT.fetch_add(1, Ordering::Relaxed);
}

/// Kick the core that owns unit `u`.
pub fn poke_unit(unit: usize) {
    if cores_online() <= 1 {
        return;
    }
    poke_core(assigned(unit));
}

/// Wake a sleeping core. A core in guest mode notices on its next exit.
pub fn wake_core(core: usize) {
    #[cfg(feature = "uefi-bin")]
    {
        start::wake_core(core);
    }
    #[cfg(not(feature = "uefi-bin"))]
    {
        let _ = core;
    }
}

/// Sleep until [`wake_core`] stores this core's mailbox.
///
/// # Safety
/// `core` is the caller. The caller does not hold the monitor.
pub unsafe fn wait_mailbox(core: usize) {
    #[cfg(feature = "uefi-bin")]
    {
        start::wait_mailbox(core);
    }
    #[cfg(not(feature = "uefi-bin"))]
    {
        let _ = core;
    }
}

/// Take `unit` back to core 0 and wait until no other core can hold it.
///
/// The unit leaves the remote queue first, so that core cannot pick it
/// again. Then the core that loaded it and the core it was assigned to
/// are both recalled. The second covers a core that is between picking
/// the unit and recording its home (ADR-024 I1/I2).
///
/// # Safety
/// Core 0 holds the monitor. The wait drops it until the other core finishes.
#[cfg(target_os = "uefi")]
pub unsafe fn recall_unit(unit: usize) {
    if this_core() != 0 || unit >= MAX_CORES {
        return;
    }
    let _life = LifecycleGuard::enter(crate::guest::slot::unit_slot(unit));
    let target = assigned(unit);
    let home = home_of(unit);
    if target != 0 && target < MAX_CORES {
        assign_unit(unit, 0);
    }
    if cores_online() > 1 {
        if home != 0 && home != NO_CORE as usize {
            request_recall(home);
            yield_guest_until(Some(home), || recall_finished(home));
        }
        if target != 0 && target < MAX_CORES && target != home {
            request_recall(target);
            yield_guest_until(Some(target), || recall_finished(target));
        }
    }
}

/// Move `unit` off core 0 when [`offload_dest`] names a core.
///
/// Called from a core-0 switch, after the unit is switched out and before
/// the next unit is loaded. vCPU 0 moves only once Linux is up, nothing is
/// latched for an AP, and no home request is waiting.
///
/// # Safety
/// Core 0 holds the monitor. The unit's VMCS is current.
#[cfg(target_os = "uefi")]
pub unsafe fn offload(unit: usize) {
    offload_inner(unit, 0);
}

/// Same as [`offload`], counting the slot core 0 is about to build.
///
/// `prepare_start` parks this core for the whole machine build. The
/// incoming guest is not `is_on` yet, so the plain load count leaves
/// Ubuntu's only unit on core 0 (`loads[2] + 1 >= loads[0]`). One extra
/// on core 0 is that guest.
///
/// # Safety
/// Same as [`offload`].
#[cfg(target_os = "uefi")]
pub unsafe fn offload_for_start(unit: usize) {
    offload_inner(unit, 1);
}

/// `extra_core0_load` is added to `loads[0]` before [`offload_dest`].
///
/// # Safety
/// Same as [`offload`].
#[cfg(target_os = "uefi")]
unsafe fn offload_inner(unit: usize, extra_core0_load: u8) {
    use crate::guest::slot;
    if this_core() != 0 || cores_online() <= 1 || unit >= MAX_CORES {
        return;
    }
    let s = slot::unit_slot(unit);
    let v = slot::unit_vcpu(unit);
    if assigned(unit) != 0
        || !slot::is_on(s)
        || !slot::vcpu_up(s, v)
        || crate::mgmt::guest_pause::frozen(s)
    {
        return;
    }
    let _life = LifecycleGuard::enter(s);
    let eligible_bsp = crate::vmx::guest_uefi::bsp_past_firmware(s)
        && !home_req_pending(s)
        && !crate::devices::lapic_virt::ap_request_pending_on(s);
    if v == 0 && !eligible_bsp {
        return;
    }
    let mut loads = [0u8; MAX_CORES];
    for s2 in 0..slot::MAX_GUESTS {
        if !slot::is_on(s2) || crate::mgmt::guest_pause::frozen(s2) {
            continue;
        }
        for v2 in 0..slot::MAX_VCPUS {
            if !slot::vcpu_up(s2, v2) {
                continue;
            }
            let c = assigned(slot::unit(s2, v2));
            if c < MAX_CORES {
                loads[c] = loads[c].saturating_add(1);
            }
        }
    }
    loads[0] = loads[0].saturating_add(extra_core0_load);
    if extra_core0_load == 0 && keep_as_anchor(unit) {
        return;
    }
    let online = cores_online();
    let pin = crate::mgmt::guest_pin::slot_policy(s).mask;
    let pref = if pin.is_none() { pref_for(s, v, &loads, online) } else { None };
    let Some(core) = offload_dest_with_policy(
        v,
        v != 0 || eligible_bsp,
        &loads,
        online,
        pin,
        pref,
        &core_numa_table(),
    ) else {
        return;
    };
    if !crate::vmx::guest_uefi::vmclear_current_vmcs() {
        crate::boot::serial::write_line_nowait(
            "boot: B21 VMCLEAR refused the vCPU; it stays on core 0 (ADR-024; not ISO-INSTALL-OK)",
        );
        return;
    }
    set_home(unit, NO_CORE);
    assign_unit(unit, core);
    poke_core(core);
    emit_offload(s, v, core);
    emit_place(s, v, core);
}

/// vCPU core 0 should enter for `slot_n`.
///
/// A started vCPU already on core 0 wins (vCPU 0 first). When none is,
/// vCPU 0 is recalled and the return line is printed.
///
/// # Safety
/// Core 0 holds the monitor.
#[cfg(target_os = "uefi")]
pub unsafe fn home_unit_for(slot_n: usize) -> usize {
    use crate::guest::slot;
    if slot_n >= slot::MAX_GUESTS {
        return 0;
    }
    let _life = LifecycleGuard::enter(slot_n);
    let mut assigned = [0u8; slot::MAX_VCPUS];
    for v in 0..slot::MAX_VCPUS {
        assigned[v] = self::assigned(slot::unit(slot_n, v)) as u8;
    }
    let up = slot::up_mask(slot_n);
    if let Some(v) = crate::vmx::guest_uefi::guest_sched::home_vcpu(up, &assigned) {
        slot::set_slot_vcpu(slot_n, v);
        return v;
    }
    if bsp_return_needed(up, &assigned) {
        let u = slot::unit(slot_n, 0);
        recall_unit(u);
        assign_unit(u, 0);
        set_home(u, NO_CORE);
        slot::set_slot_vcpu(slot_n, 0);
        emit_bsp_home(slot_n);
        return 0;
    }
    slot::set_slot_vcpu(slot_n, 0);
    0
}

/// Post `req` for the current slot and give its VMCS back to core 0.
///
/// Service is the lowest request. Core 0 clears it and does not stop the
/// guest: the unit is on core 0's queue, and its next exit there runs
/// `smp_service`.
///
/// # Safety
/// A non-zero core holds the monitor, on the exit path of vCPU 0.
#[cfg(target_os = "uefi")]
pub unsafe fn ap_hand_home(req: u8) -> ! {
    post_home_req(crate::guest::slot::current(), req);
    crate::vmx::guest_uefi::remote_recall_and_park(false)
}

#[cfg(target_os = "uefi")]
fn emit_dec(mut n: u64) {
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

#[cfg(target_os = "uefi")]
fn emit_offload(slot: usize, vcpu: usize, core: usize) {
    crate::boot::serial::write_str_nowait("boot: B21 vcpu ");
    emit_dec(slot as u64);
    crate::boot::serial::write_byte_nowait(b'.');
    emit_dec(vcpu as u64);
    crate::boot::serial::write_str_nowait(" on host core ");
    emit_dec(core as u64);
    crate::boot::serial::write_line_nowait(" (ADR-024; not ISO-INSTALL-OK)");
}

#[cfg(target_os = "uefi")]
fn emit_bsp_home(slot: usize) {
    crate::boot::serial::write_str_nowait("boot: B21 vcpu ");
    emit_dec(slot as u64);
    crate::boot::serial::write_line_nowait(".0 back on host core 0 (ADR-024; not ISO-INSTALL-OK)");
}

/// Remember core 0's `HOST_RSP`. Called when that stack is reserved.
pub fn note_core0_stack(top: u64) {
    CORE0_STACK.store(top, Ordering::Release);
}

pub fn stack_top_of(core: usize) -> u64 {
    if core == 0 {
        CORE0_STACK.load(Ordering::Acquire)
    } else {
        stack_top(core, ap_base(), 0)
    }
}

/// Last Rust before a guest entry. The entry stub releases the ticket
/// through the returned lock pointer. The holder byte stays this core
/// until that stub runs.
///
/// # Safety
/// Caller holds `GuestLock` for the current slot and is about to enter.
pub unsafe fn monitor_leave() -> *const GuestTicketLock {
    let core = this_core().min(MAX_CORES - 1);
    #[cfg(target_os = "uefi")]
    {
        leave_hardware(core);
    }
    let slot = crate::guest::slot::current().min(crate::guest::slot::MAX_GUESTS - 1);
    note_hold(slot);
    if core < MAX_CORES {
        let unit = crate::guest::slot::unit(
            crate::guest::slot::current(),
            crate::guest::slot::current_vcpu(),
        );
        // Publish the unit, then IN_GUEST, before this core looks at a
        // pending INVVPID. The shootdown stores REQ before it loads IN_GUEST.
        CORE_UNIT[core].store(unit as u8, Ordering::SeqCst);
        // SeqCst store, then the pending-bit swap: the core that posts
        // INVEPT stores the bit before it loads IN_GUEST.
        IN_GUEST[core].store(true, Ordering::SeqCst);
        if INVEPT_PENDING[core].swap(false, Ordering::SeqCst) {
            crate::memory::ept_hw::invept_global();
        }
        flush_pending_invvpid(unit);
    }
    let lock = &GUEST_LOCKS[slot];
    let prev = lock.holder.load(Ordering::Acquire);
    if prev != core as u8 {
        two_in_monitor(core, prev);
    }
    CORE_HELD_SLOT[core].store(NO_SLOT, Ordering::Release);
    lock as *const GuestTicketLock
}

/// First line of `guest_uefi_vmexit`. The landing stub did not take a lock.
/// `land_tsc` is the exit frame pad (`[rsp + 120]`).
///
/// INVEPT runs before `GuestLock`, so a core waiting on a flush is not
/// stuck behind the slot lock.
///
/// # Safety
/// Caller is the exit handler on the core that just left the guest.
pub unsafe fn monitor_enter(land_tsc: u64) {
    let core = this_core().min(MAX_CORES - 1);
    if core < MAX_CORES && INVEPT_PENDING[core].swap(false, Ordering::AcqRel) {
        crate::memory::ept_hw::invept_global();
    }
    if core < MAX_CORES {
        // Flush before clearing IN_GUEST and before GuestLock, so a waiter
        // is not stuck behind the slot lock and the initiator sees the ACK.
        flush_pending_invvpid(CORE_UNIT[core].load(Ordering::Acquire) as usize);
        IN_GUEST[core].store(false, Ordering::Release);
    }
    let slot = exit_slot(core);
    acquire_guest(slot);
    if land_tsc != 0 {
        note_wait(slot, cpu::rdtsc().wrapping_sub(land_tsc));
    }
    if cores_online() <= 1 {
        return;
    }
    #[cfg(target_os = "uefi")]
    {
        enter_hardware(core);
    }
}

/// VM-entry failed after the stub released the slot lock. Take it again
/// from `CORE_UNIT` and restore host state. One acquire, no second release.
///
/// # Safety
/// VMX root. This core holds no `GuestLock`.
#[cfg(target_os = "uefi")]
pub unsafe extern "C" fn reacquire_after_entry_fail() {
    let core = this_core().min(MAX_CORES - 1);
    if core < MAX_CORES && INVEPT_PENDING[core].swap(false, Ordering::AcqRel) {
        crate::memory::ept_hw::invept_global();
    }
    if core < MAX_CORES {
        flush_pending_invvpid(CORE_UNIT[core].load(Ordering::Acquire) as usize);
        IN_GUEST[core].store(false, Ordering::Release);
    }
    let slot = exit_slot(core);
    acquire_guest(slot);
    monitor_reenter();
}

/// After a failed VM-entry retook `GuestLock`. Does not take it again.
///
/// # Safety
/// Caller holds the slot lock.
pub unsafe fn monitor_reenter() {
    let core = this_core().min(MAX_CORES - 1);
    let Some(slot) = held_slot(core) else {
        two_in_monitor(core, NO_CORE);
    };
    let prev = GUEST_LOCKS[slot].holder.load(Ordering::Acquire);
    if prev != core as u8 {
        two_in_monitor(core, prev);
    }
    if core < MAX_CORES {
        IN_GUEST[core].store(false, Ordering::Release);
    }
    if cores_online() <= 1 {
        return;
    }
    #[cfg(target_os = "uefi")]
    {
        enter_hardware(core);
    }
}

fn exit_slot(core: usize) -> usize {
    if cores_online() <= 1 {
        return crate::guest::slot::current().min(crate::guest::slot::MAX_GUESTS - 1);
    }
    if core >= MAX_CORES {
        return 0;
    }
    let u = CORE_UNIT[core].load(Ordering::Acquire) as usize;
    crate::guest::slot::unit_slot(u).min(crate::guest::slot::MAX_GUESTS - 1)
}

fn pulse_holder() -> u8 {
    match held_slot(0) {
        Some(s) => GUEST_LOCKS[s].holder.load(Ordering::Acquire),
        None => NO_CORE,
    }
}

fn pulse_owner() -> u32 {
    match held_slot(0) {
        Some(s) => GUEST_LOCKS[s].owner.load(Ordering::Acquire),
        None => 0,
    }
}

fn pulse_next() -> u32 {
    match held_slot(0) {
        Some(s) => GUEST_LOCKS[s].next.load(Ordering::Acquire),
        None => 0,
    }
}

/// Drop `GuestLock` while `done` is false, then take the same slot back.
/// A core that holds nothing just waits. The 2 s line is the same text
/// the old monitor wait printed.
pub fn yield_guest_until(wait_core: Option<usize>, mut done: impl FnMut() -> bool) {
    let core = this_core().min(MAX_CORES - 1);
    let held = held_slot(core);
    let v = crate::guest::slot::current_vcpu();
    let hz = crate::boot::raynu_f_flag::tsc_hz().max(1);
    let start = cpu::rdtsc();
    let mut late = false;
    if let Some(s) = held {
        release_guest(s);
    }
    while !done() {
        if waited_2s_due(cpu::rdtsc().wrapping_sub(start), hz, late) {
            late = true;
            let mut buf = [0u8; 96];
            let n = format_waited_2s(core, wait_core.unwrap_or(0xff), &mut buf);
            let n = n.min(buf.len());
            let _ = crate::boot::serial::com2_bytes_direct(&buf[..n]);
        }
        core::hint::spin_loop();
    }
    if let Some(s) = held {
        acquire_guest(s);
        crate::guest::slot::set_current(s);
        crate::guest::slot::set_current_vcpu(v);
    }
    // SAFETY: a pending INVEPT is this core's bit. No guest is loaded.
    unsafe {
        take_pending_invept();
        if let Some(s) = held {
            flush_pending_invvpid(crate::guest::slot::unit(s, v));
        }
    };
}

/// `wait_core` is the core that just finished waiting. `prev` is the core
/// that released the monitor. Reason and RIP are that previous holder's
/// last exit, not the waiter's.
pub fn sample_wait(waiter: u8, prev: u8, reason: u8, rip: u64) -> (u8, u8, u8, u64) {
    if (prev as usize) < MAX_CORES {
        (waiter, prev, reason, rip)
    } else {
        (waiter, prev, 0, 0)
    }
}

/// Steady-state waits are post-firmware and outside a lifecycle window.
pub fn is_steady_wait(past_firmware: bool, lifecycle: bool) -> bool {
    past_firmware && !lifecycle
}

pub fn enter_lifecycle(slot: usize) {
    if slot < crate::guest::slot::MAX_GUESTS {
        let _ = LIFECYCLE_DEPTH[slot].fetch_update(Ordering::AcqRel, Ordering::Acquire, |d| {
            Some(d.saturating_add(1))
        });
    }
}

pub fn exit_lifecycle(slot: usize) {
    if slot < crate::guest::slot::MAX_GUESTS {
        let _ = LIFECYCLE_DEPTH[slot].fetch_update(Ordering::AcqRel, Ordering::Acquire, |d| {
            Some(d.saturating_sub(1))
        });
    }
}

pub fn clear_lifecycle(slot: usize) {
    if slot < crate::guest::slot::MAX_GUESTS {
        LIFECYCLE_DEPTH[slot].store(0, Ordering::Release);
    }
}

pub fn in_lifecycle(slot: usize) -> bool {
    slot < crate::guest::slot::MAX_GUESTS && LIFECYCLE_DEPTH[slot].load(Ordering::Acquire) != 0
}

/// RAII lifecycle window for a transition that returns.
pub struct LifecycleGuard {
    slot: usize,
}

impl LifecycleGuard {
    pub fn enter(slot: usize) -> Self {
        enter_lifecycle(slot);
        Self { slot }
    }
}

impl Drop for LifecycleGuard {
    fn drop(&mut self) {
        exit_lifecycle(self.slot);
    }
}

fn bump_wait_max(cell: &AtomicU64, wait: u64) {
    let mut cur = cell.load(Ordering::Acquire);
    while wait > cur {
        match cell.compare_exchange(cur, wait, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(v) => cur = v,
        }
    }
}

fn bsp_past_firmware_for_wait(slot: usize) -> bool {
    #[cfg(target_os = "uefi")]
    {
        crate::vmx::guest_uefi::bsp_past_firmware(slot)
    }
    #[cfg(not(target_os = "uefi"))]
    {
        let _ = slot;
        false
    }
}

fn note_wait(slot: usize, wait: u64) {
    let past = bsp_past_firmware_for_wait(slot);
    if is_steady_wait(past, in_lifecycle(slot)) {
        bump_wait_max(&STEADY_WAIT_MAX, wait);
    } else {
        bump_wait_max(&LIFE_WAIT_MAX, wait);
    }
    let mut cur = WAIT_MAX.load(Ordering::Acquire);
    while wait > cur {
        match WAIT_MAX.compare_exchange(cur, wait, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                let waiter = this_core().min(MAX_CORES - 1) as u8;
                let prev = GUEST_LOCKS[slot].last_holder.load(Ordering::Acquire);
                let (reason, rip) = if (prev as usize) < MAX_CORES {
                    (
                        LAST_REASON[prev as usize].load(Ordering::Acquire),
                        LAST_RIP[prev as usize].load(Ordering::Acquire),
                    )
                } else {
                    (0, 0)
                };
                let (waiter, prev, reason, rip) = sample_wait(waiter, prev, reason, rip);
                WAIT_CORE.store(waiter, Ordering::Release);
                WAIT_PREV.store(prev, Ordering::Release);
                WAIT_REASON.store(reason, Ordering::Release);
                WAIT_RIP.store(rip, Ordering::Release);
                break;
            }
            Err(v) => cur = v,
        }
    }
}

pub fn steady_wait_max_ticks() -> u64 {
    STEADY_WAIT_MAX.load(Ordering::Acquire)
}

pub fn life_wait_max_ticks() -> u64 {
    LIFE_WAIT_MAX.load(Ordering::Acquire)
}

pub fn wait_core() -> u8 {
    WAIT_CORE.load(Ordering::Acquire)
}

pub fn wait_prev() -> u8 {
    WAIT_PREV.load(Ordering::Acquire)
}

pub fn wait_reason() -> u8 {
    WAIT_REASON.load(Ordering::Acquire)
}

pub fn wait_rip() -> u64 {
    WAIT_RIP.load(Ordering::Acquire)
}

fn note_hold(slot: usize) {
    let enter = GUEST_ENTER_TSC[slot].load(Ordering::Acquire);
    if enter == 0 {
        return;
    }
    let held = cpu::rdtsc().wrapping_sub(enter);
    let mut cur = HOLD_MAX.load(Ordering::Acquire);
    while held > cur {
        match HOLD_MAX.compare_exchange(cur, held, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(v) => cur = v,
        }
    }
}

fn two_in_monitor(core: usize, prev: u8) -> ! {
    direct_fault_line(b"boot: B21 two cores in the monitor", core, prev);
    loop {
        core::hint::spin_loop();
    }
}

fn direct_fault_line(prefix: &[u8], core: usize, prev: u8) {
    let mut buf = [0u8; 96];
    let mut n = push_bytes(&mut buf, 0, prefix);
    n = push_bytes(&mut buf, n, b" core=");
    n = push_dec(&mut buf, n, core as u64);
    n = push_bytes(&mut buf, n, b" prev=");
    n = push_hex2(&mut buf, n, prev);
    n = push_bytes(&mut buf, n, b" (ADR-024; not ISO-INSTALL-OK)\r\n");
    let n = n.min(buf.len());
    let _ = crate::boot::serial::com2_bytes_direct(&buf[..n]);
}

#[cfg(target_os = "uefi")]
unsafe fn leave_hardware(core: usize) {
    // 5 is before the host-stack check. A spin on a mismatch stays here.
    note_exit_phase(5);
    let u = crate::guest::slot::unit(
        crate::guest::slot::current(),
        crate::guest::slot::current_vcpu(),
    );
    if core < MAX_CORES {
        CORE_UNIT[core].store(u as u8, Ordering::Release);
    }
    if cores_online() <= 1 {
        note_exit_phase(6);
        return;
    }
    let expect = stack_top_of(core);
    if expect != 0 {
        if let Ok(rsp) = crate::vmx::ops::vmread(crate::vmx::fields::HOST_RSP) {
            if rsp != expect {
                direct_fault_line(
                    b"boot: B21 wrong host stack",
                    core,
                    GUEST_LOCKS[crate::guest::slot::current().min(crate::guest::slot::MAX_GUESTS - 1)]
                        .holder
                        .load(Ordering::Acquire),
                );
                loop {
                    core::hint::spin_loop();
                }
            }
        }
    }
    note_exit_phase(6);
}

#[cfg(target_os = "uefi")]
unsafe fn enter_hardware(core: usize) {
    let u = CORE_UNIT[core].load(Ordering::Acquire) as usize;
    crate::guest::slot::set_current(crate::guest::slot::unit_slot(u));
    crate::guest::slot::set_current_vcpu(crate::guest::slot::unit_vcpu(u));
    if INVEPT_PENDING[core].swap(false, Ordering::AcqRel) {
        crate::memory::ept_hw::invept_global();
    }
}

/// Count a kick exit and acknowledge it. Other external interrupts are untouched.
pub fn note_kick_exit(reason: u32, intr: u64) {
    if reason & 0xFFFF != 1 {
        return;
    }
    if intr & (1 << 31) == 0 {
        return;
    }
    if (intr & 0xFF) as u8 != KICK_VECTOR {
        return;
    }
    #[cfg(target_os = "uefi")]
    unsafe {
        let _ = crate::arch::apic::eoi();
    }
    KICKS_TAKEN.fetch_add(1, Ordering::Relaxed);
}

/// One status line on core 0, at the scheduler's beat, once more than one
/// host core is online and a guest is on.
pub fn maybe_core_line(now: u64, period: u64) {
    if this_core() != 0 || cores_online() <= 1 || crate::guest::slot::on_count() == 0 {
        return;
    }
    static LAST: AtomicU64 = AtomicU64::new(0);
    let last = LAST.load(Ordering::Acquire);
    if last != 0 && now.wrapping_sub(last) < period {
        return;
    }
    LAST.store(now, Ordering::Release);
    let hz = crate::boot::raynu_f_flag::tsc_hz().max(1_000_000);
    let us = hz / 1_000_000;
    crate::boot::serial::write_str_nowait("boot: B21 cores");
    let n = cores_online().min(MAX_CORES);
    for c in 0..n {
        crate::boot::serial::write_str_nowait(" ");
        write_dec_local(c as u64);
        crate::boot::serial::write_str_nowait(":[");
        let mut any = false;
        for s in 0..crate::guest::slot::MAX_GUESTS {
            if !crate::guest::slot::is_on(s) {
                continue;
            }
            for v in 0..crate::guest::slot::MAX_VCPUS {
                if !crate::guest::slot::vcpu_up(s, v) {
                    continue;
                }
                let u = crate::guest::slot::unit(s, v);
                if assigned(u) != c {
                    continue;
                }
                if any {
                    crate::boot::serial::write_str_nowait(" ");
                }
                any = true;
                write_dec_local(s as u64);
                crate::boot::serial::write_str_nowait(".");
                write_dec_local(v as u64);
            }
        }
        crate::boot::serial::write_str_nowait("]");
    }
    crate::boot::serial::write_str_nowait(" lock_wait_max_us=");
    write_dec_local(wait_max_ticks() / us);
    crate::boot::serial::write_str_nowait(" wait_core=");
    write_dec_local(u64::from(wait_core()));
    crate::boot::serial::write_str_nowait(" prev_h=");
    write_dec_local(u64::from(wait_prev()));
    crate::boot::serial::write_str_nowait(" prev_r=");
    write_dec_local(u64::from(wait_reason()));
    crate::boot::serial::write_str_nowait(" prev_rip=0x");
    write_hex_local(wait_rip());
    crate::boot::serial::write_str_nowait(" hold_max_us=");
    write_dec_local(hold_max_ticks() / us);
    crate::boot::serial::write_str_nowait(" kicks=");
    write_dec_local(kicks_sent());
    crate::boot::serial::write_str_nowait("/");
    write_dec_local(kicks_taken());
    crate::boot::serial::write_str_nowait(" recalls=");
    write_dec_local(recalls());
    crate::boot::serial::write_str_nowait(" steady_wait_max_us=");
    write_dec_local(steady_wait_max_ticks() / us);
    crate::boot::serial::write_str_nowait(" life_wait_max_us=");
    write_dec_local(life_wait_max_ticks() / us);
    crate::boot::serial::write_line_nowait("");
}

fn write_hex_local(v: u64) {
    let hex = b"0123456789abcdef";
    for i in (0..16).rev() {
        crate::boot::serial::write_byte_nowait(hex[((v >> (i * 4)) & 0xF) as usize]);
    }
}

fn write_dec_local(mut v: u64) {
    let mut tmp = [0u8; 20];
    let mut k = tmp.len();
    if v == 0 {
        crate::boot::serial::write_byte_nowait(b'0');
        return;
    }
    while v > 0 && k > 0 {
        k -= 1;
        tmp[k] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    for &b in &tmp[k..] {
        crate::boot::serial::write_byte_nowait(b);
    }
}

#[cfg(test)]
pub fn reset_monitor_for_test() {
    for lock in &GUEST_LOCKS {
        lock.next.store(0, Ordering::Relaxed);
        lock.owner.store(0, Ordering::Relaxed);
        lock.holder.store(NO_CORE, Ordering::Relaxed);
        lock.last_holder.store(NO_CORE, Ordering::Relaxed);
    }
    for t in &GUEST_ENTER_TSC {
        t.store(0, Ordering::Relaxed);
    }
    for held in &CORE_HELD_SLOT {
        held.store(NO_SLOT, Ordering::Relaxed);
    }
}

#[cfg(test)]
thread_local! {
    static TEST_CORE: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

/// `true` on core 0. No COM2 line. For paths a non-zero core is allowed
/// to enter and must simply return: the standing-SPA poll and `smp_service`.
pub fn on_core0() -> bool {
    this_core() == 0
}

/// `true` on core 0. A non-zero core must not continue into `what`.
///
/// On failure, one line per call site goes straight to COM2 before the
/// caller spins or returns: `boot: B21 <what> on core <n> (ADR-024)`.
pub fn assert_core0(what: &str) -> bool {
    if this_core() == 0 {
        return true;
    }
    report_assert_core0(what);
    false
}

const ASSERT_SITES: usize = 16;
static ASSERT_SEEN: [AtomicUsize; ASSERT_SITES] = [const { AtomicUsize::new(0) }; ASSERT_SITES];
static ASSERT_REPORTS: AtomicU32 = AtomicU32::new(0);

fn claim_assert_site(key: usize) -> bool {
    if key == 0 {
        return false;
    }
    for slot in &ASSERT_SEEN {
        let cur = slot.load(Ordering::Acquire);
        if cur == key {
            return false;
        }
        if cur == 0 {
            match slot.compare_exchange(0, key, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return true,
                Err(seen) if seen == key => return false,
                Err(_) => continue,
            }
        }
    }
    false
}

fn report_assert_core0(what: &str) {
    if !claim_assert_site(what.as_ptr() as usize) {
        return;
    }
    ASSERT_REPORTS.fetch_add(1, Ordering::Relaxed);
    let mut buf = [0u8; 128];
    let n = format_assert_line(what, this_core(), &mut buf);
    let n = n.min(buf.len());
    let _ = crate::boot::serial::com2_bytes_direct(&buf[..n]);
}

/// The switch onto a guest that is still on failed. The guest stays on.
/// Straight to COM2: the caller does not retake a path that drains the ring.
pub fn report_switch_kept(slot: usize, vcpu: usize) {
    let mut buf = [0u8; 96];
    let mut n = push(&mut buf, 0, b"boot: B21 switch to guest ");
    n = push_dec(&mut buf, n, slot as u64);
    n = push(&mut buf, n, b" vcpu ");
    n = push_dec(&mut buf, n, vcpu as u64);
    n = push(&mut buf, n, b" failed; guest stays on (ADR-024)\r\n");
    let n = n.min(buf.len());
    let _ = crate::boot::serial::com2_bytes_direct(&buf[..n]);
}

/// `boot: B21 <what> on core <n> (ADR-024)`.
pub fn format_assert_line(what: &str, core: usize, out: &mut [u8]) -> usize {
    let mut n = push(out, 0, b"boot: B21 ");
    n = push(out, n, what.as_bytes());
    n = push(out, n, b" on core ");
    n = push_dec(out, n, core as u64);
    push(out, n, b" (ADR-024)\r\n")
}

/// `boot: B21 core <n> waited 2 s for core <m> (ADR-024; not ISO-INSTALL-OK)`.
pub fn format_waited_2s(core: usize, other: usize, out: &mut [u8]) -> usize {
    let mut n = push(out, 0, b"boot: B21 core ");
    n = push_dec(out, n, core as u64);
    n = push(out, n, b" waited 2 s for core ");
    n = push_dec(out, n, other as u64);
    push(out, n, b" (ADR-024; not ISO-INSTALL-OK)\r\n")
}

/// The wait has passed two seconds and the line has not been written yet.
pub fn waited_2s_due(elapsed_tsc: u64, hz: u64, already: bool) -> bool {
    !already && elapsed_tsc > hz.saturating_mul(2)
}

#[cfg(test)]
pub fn reset_assert_sites_for_test() {
    for slot in &ASSERT_SEEN {
        slot.store(0, Ordering::Relaxed);
    }
    ASSERT_REPORTS.store(0, Ordering::Relaxed);
}

#[cfg(test)]
pub fn assert_report_count() -> u32 {
    ASSERT_REPORTS.load(Ordering::Relaxed)
}

/// Core this thread is running on. Host tests use the override (default 0).
/// Core 0's stacks are outside the block array, so "not in a block" is core 0.

pub fn this_core() -> usize {
    #[cfg(test)]
    {
        return TEST_CORE.with(|c| c.get());
    }
    #[cfg(not(test))]
    {
        let rsp: u64;
        // SAFETY: reads RSP only. No memory, no stack change.
        // KANI-TARGET: host_smp this_core rsp
        unsafe {
            core::arch::asm!(
                "mov {}, rsp",
                out(reg) rsp,
                options(nomem, nostack, preserves_flags)
            );
        }
        core_of_rsp(rsp, ap_base(), n_ap())
    }
}

#[cfg(test)]
pub fn set_test_core(core: usize) {
    TEST_CORE.with(|c| c.set(core));
}

pub fn ap_base() -> u64 {
    AP_BASE.load(Ordering::Acquire)
}

pub fn n_ap() -> usize {
    N_AP.load(Ordering::Acquire)
}

pub fn cores_online() -> usize {
    CORES_ONLINE.load(Ordering::Acquire).max(1)
}

#[cfg(test)]
pub fn set_cores_online_for_test(n: usize) {
    set_cores_online(n);
}

pub(super) fn set_cores_online(n: usize) {
    CORES_ONLINE.store(n.max(1), Ordering::Release);
}

pub fn low_base() -> u64 {
    LOW_BASE.load(Ordering::Acquire)
}

pub fn x2apic() -> bool {
    X2APIC.load(Ordering::Acquire)
}

pub fn apic_id(core: usize) -> u32 {
    if core >= MAX_CORES {
        return 0;
    }
    APIC_IDS[core].load(Ordering::Acquire)
}

/// One thread per `(package, core)`. The BSP's core is index 0 and its
/// sibling is skipped. Disabled or unhealthy CPUs are skipped. In xAPIC mode
/// an APIC ID above 254 is skipped. At most [`MAX_CORES`].
pub fn select_cores(cpus: &[CpuInfo], x2apic: bool, out: &mut [u32; MAX_CORES]) -> usize {
    const CAP: usize = 64;
    #[derive(Clone, Copy)]
    struct Cand {
        apic: u32,
        package: u32,
        core: u32,
        thread: u32,
        bsp: bool,
    }
    let mut cands = [Cand {
        apic: 0,
        package: 0,
        core: 0,
        thread: 0,
        bsp: false,
    }; CAP];
    let mut n = 0usize;
    for cpu in cpus {
        if !cpu.enabled || !cpu.healthy {
            continue;
        }
        if !x2apic && cpu.apic_id > 254 {
            continue;
        }
        let mut found = None;
        for i in 0..n {
            if cands[i].package == cpu.package && cands[i].core == cpu.core {
                found = Some(i);
                break;
            }
        }
        let cand = Cand {
            apic: cpu.apic_id,
            package: cpu.package,
            core: cpu.core,
            thread: cpu.thread,
            bsp: cpu.bsp,
        };
        if let Some(i) = found {
            let keep_bsp = cands[i].bsp && !cpu.bsp;
            let replace = cpu.bsp || (!cands[i].bsp && cpu.thread < cands[i].thread);
            if replace && !keep_bsp {
                cands[i] = cand;
            }
        } else if n < CAP {
            cands[n] = cand;
            n += 1;
        }
    }
    if let Some(i) = (0..n).find(|&i| cands[i].bsp) {
        cands.swap(0, i);
    }
    if n > 1 {
        for i in 1..n {
            let mut j = i;
            while j > 1
                && (cands[j].package, cands[j].core) < (cands[j - 1].package, cands[j - 1].core)
            {
                cands.swap(j, j - 1);
                j -= 1;
            }
        }
    }
    let take = n.min(MAX_CORES);
    for i in 0..take {
        out[i] = cands[i].apic;
    }
    take
}

/// Core index from a stack pointer. 0 unless `rsp` is inside an AP block.
pub fn core_of_rsp(rsp: u64, ap_base: u64, n_ap: usize) -> usize {
    if n_ap == 0 || ap_base == 0 || rsp < ap_base {
        return 0;
    }
    let span = (n_ap as u64).saturating_mul(BLOCK_BYTES);
    if rsp >= ap_base.saturating_add(span) {
        return 0;
    }
    let idx = ((rsp - ap_base) / BLOCK_BYTES) as usize;
    if idx >= n_ap {
        0
    } else {
        idx + 1
    }
}

/// Host stack top for `core`. Core 0 keeps the stack it already has.
/// A non-zero core's top is the highest 16-byte-aligned address inside its
/// block, so the pointer is not the next block's base.
pub fn stack_top(core: usize, ap_base: u64, core0_top: u64) -> u64 {
    if core == 0 || ap_base == 0 {
        return core0_top;
    }
    let end = ap_base.wrapping_add((core as u64).wrapping_mul(BLOCK_BYTES));
    end.saturating_sub(16) & !0xF
}

/// xAPIC ID register: the id is bits 31:24.
pub fn xapic_id(reg: u32) -> u32 {
    reg >> 24
}

/// x2APIC IA32_X2APIC_APICID (MSR 0x802): the id is the low 32 bits.
pub fn x2apic_id(msr: u64) -> u32 {
    msr as u32
}

/// Signed difference added to another core's `IA32_TSC_ADJUST` so a later
/// `rdtsc` on that core matches `bsp`. The two arguments are one paired sample.
pub fn tsc_sync_delta(bsp: u64, ap: u64) -> u64 {
    bsp.wrapping_sub(ap)
}

/// vCPU cap. One core online, and `onecore.txt`, keep the B7 cap (`max_vcpus`).
/// More than one core online: `min(max_vcpus, cores)`.
pub fn cpu_cap(max_vcpus: u8, cores_online: usize, onecore_flag: bool) -> u8 {
    if onecore_flag || cores_online <= 1 {
        max_vcpus
    } else {
        let cores = cores_online.min(usize::from(u8::MAX)) as u8;
        max_vcpus.min(cores)
    }
}

/// Fewest units wins. On a tie a non-zero core wins over core 0, then the
/// lowest index.
pub fn pick_core(loads: &[u8], online: usize) -> usize {
    let n = online.min(loads.len());
    if n == 0 {
        return 0;
    }
    let watch = watchdog_core(n);
    let mut best = 0usize;
    for i in 1..n {
        if Some(i) == watch {
            continue;
        }
        if loads[i] < loads[best] || (loads[i] == loads[best] && best == 0) {
            best = i;
        }
    }
    best
}

/// Where a unit core 0 just switched out may move, if anywhere.
///
/// `loads[0]` still counts the unit. The move has to leave core 0 with a
/// unit, and the destination lighter than core 0 is now (`loads[c] + 1 <
/// loads[0]`). vCPU 0 moves only when `eligible_bsp` is set. One online
/// core never moves anyone.
pub fn offload_dest(
    vcpu: usize,
    eligible_bsp: bool,
    loads: &[u8],
    online: usize,
) -> Option<usize> {
    if online <= 1 || loads.is_empty() || vcpu >= crate::guest::slot::MAX_VCPUS {
        return None;
    }
    if vcpu == 0 && !eligible_bsp {
        return None;
    }
    let c = pick_core(loads, online);
    if c == 0 || c >= loads.len() {
        return None;
    }
    if loads[c].saturating_add(1) >= loads[0] {
        return None;
    }
    Some(c)
}

/// vCPU 0 is up, and every started vCPU of the slot sits on some other core.
pub fn bsp_return_needed(up_mask: u8, assigned: &[u8]) -> bool {
    if up_mask & 1 == 0 {
        return false;
    }
    let n = assigned.len().min(crate::guest::slot::MAX_VCPUS);
    for v in 0..n {
        if up_mask & (1u8 << v) != 0 && assigned.get(v).copied().unwrap_or(0) == 0 {
            return false;
        }
    }
    true
}

/// Core a vCPU is placed on when it comes up. vCPU 0 stays on core 0.
/// A later vCPU uses [`pick_core`] once more than one host core is online.
pub fn place_vcpu(vcpu: usize, loads: &[u8], online: usize) -> usize {
    if vcpu == 0 || online <= 1 {
        0
    } else {
        pick_core(loads, online)
    }
}

// ---- B17: topology and policy placement (ADR-021 B17) ---------------------

/// Package and compact NUMA node of each core, indexed like `APIC_IDS`.
/// Written by core 0 in `probe_pre_ebs`.
static CORE_PACKAGE: [AtomicU8; MAX_CORES] = [const { AtomicU8::new(0) }; MAX_CORES];
static CORE_NUMA: [AtomicU8; MAX_CORES] = [const { AtomicU8::new(0) }; MAX_CORES];
static NODE_COUNT: AtomicU8 = AtomicU8::new(1);
static NUMA_FROM_SRAT: AtomicBool = AtomicBool::new(false);
/// One "held on core 0" line per slot and launch.
static HELD_NOTED: [AtomicBool; crate::guest::slot::MAX_GUESTS] =
    [const { AtomicBool::new(false) }; crate::guest::slot::MAX_GUESTS];

const _: () = assert!(MAX_CORES <= 16);

/// Per-core package and node for the selected cores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoreTopo {
    pub package: [u8; MAX_CORES],
    pub numa: [u8; MAX_CORES],
    pub nodes: u8,
    pub srat: bool,
}

/// Map the first `n` selected cores to nodes. SRAT wins when it names every
/// core. Otherwise each package is a node, numbered in ascending order.
pub fn build_core_topo(
    cpus: &[CpuInfo],
    ids: &[u32; MAX_CORES],
    n: usize,
    topo: &crate::idrac::hw_topo::HwTopology,
) -> CoreTopo {
    let n = n.min(MAX_CORES);
    let mut out = CoreTopo {
        package: [0; MAX_CORES],
        numa: [0; MAX_CORES],
        nodes: 1,
        srat: false,
    };
    let mut raw = [0u32; MAX_CORES];
    for c in 0..n {
        raw[c] = cpus
            .iter()
            .find(|i| i.enabled && i.apic_id == ids[c])
            .map_or(0, |i| i.package);
        out.package[c] = raw[c].min(255) as u8;
    }
    if n > 0 && topo.srat_ok && ids[..n].iter().all(|&id| topo.node_for_apic(id).is_some()) {
        for c in 0..n {
            out.numa[c] = topo.node_for_apic(ids[c]).unwrap_or(0);
        }
        out.nodes = topo.numa_count.clamp(1, crate::idrac::hw_topo::HW_NUMA_CAP) as u8;
        out.srat = true;
        return out;
    }
    let cap = (crate::idrac::hw_topo::HW_NUMA_CAP - 1) as u8;
    for c in 0..n {
        let mut rank = 0u8;
        for k in 0..n {
            if raw[k] < raw[c] && !raw[..k].contains(&raw[k]) {
                rank += 1;
            }
        }
        out.numa[c] = rank.min(cap);
        out.nodes = out.nodes.max(out.numa[c] + 1);
    }
    out
}

fn store_core_topo(t: &CoreTopo) {
    for c in 0..MAX_CORES {
        CORE_PACKAGE[c].store(t.package[c], Ordering::Release);
        CORE_NUMA[c].store(t.numa[c], Ordering::Release);
    }
    NODE_COUNT.store(t.nodes.max(1), Ordering::Release);
    NUMA_FROM_SRAT.store(t.srat, Ordering::Release);
}

/// Two sockets of `online / 2` cores each, for host tests.
#[cfg(test)]
pub fn set_two_node_topo_for_test(online: usize, srat: bool) {
    let mut t = CoreTopo { package: [0; MAX_CORES], numa: [0; MAX_CORES], nodes: 2, srat };
    for c in 0..MAX_CORES {
        let node = u8::from(c >= online / 2);
        t.package[c] = node;
        t.numa[c] = node;
        APIC_IDS[c].store(if node == 0 { c as u32 * 2 } else { 0x40 + c as u32 * 2 }, Ordering::Release);
    }
    store_core_topo(&t);
    set_cores_online(online);
}

#[cfg(test)]
pub fn reset_topo_for_test() {
    store_core_topo(&CoreTopo { package: [0; MAX_CORES], numa: [0; MAX_CORES], nodes: 1, srat: false });
    for id in &APIC_IDS {
        id.store(0, Ordering::Release);
    }
    set_cores_online(1);
}

pub fn core_package(core: usize) -> u8 {
    CORE_PACKAGE.get(core).map_or(0, |v| v.load(Ordering::Acquire))
}

pub fn core_numa(core: usize) -> u8 {
    CORE_NUMA.get(core).map_or(0, |v| v.load(Ordering::Acquire))
}

pub fn apic_id_of(core: usize) -> u32 {
    apic_id(core)
}

pub fn node_count() -> u8 {
    NODE_COUNT.load(Ordering::Acquire).max(1)
}

pub fn numa_from_srat() -> bool {
    NUMA_FROM_SRAT.load(Ordering::Acquire)
}

fn core_numa_table() -> [u8; MAX_CORES] {
    core::array::from_fn(core_numa)
}

fn bit(core: usize) -> u16 {
    if core < MAX_CORES {
        1 << core
    } else {
        0
    }
}

/// Every online core except the watchdog.
pub fn placeable_core_mask(online: usize) -> u16 {
    let wd = watchdog_core(online);
    (0..online.min(MAX_CORES))
        .filter(|&c| Some(c) != wd)
        .fold(0, |m, c| m | bit(c))
}

fn node_mask_in(node: u8, online: usize, core_numa: &[u8; MAX_CORES]) -> u16 {
    let all = placeable_core_mask(online);
    (0..MAX_CORES)
        .filter(|&c| core_numa[c] == node)
        .fold(0, |m, c| m | bit(c))
        & all
}

/// Placeable cores on `node`. The watchdog is excluded.
pub fn node_core_mask(node: u8, online: usize) -> u16 {
    node_mask_in(node, online, &core_numa_table())
}

/// [`pick_core`] over the cores in `mask`.
fn lightest_in(loads: &[u8], mask: u16) -> Option<usize> {
    let mut best: Option<usize> = None;
    for c in 0..loads.len().min(MAX_CORES) {
        if mask & bit(c) == 0 {
            continue;
        }
        match best {
            Some(b) if loads[c] > loads[b] || (loads[c] == loads[b] && b != 0) => {}
            _ => best = Some(c),
        }
    }
    best
}

/// Core for one vCPU under a placement policy.
///
/// Candidates are online, not the watchdog, and in `allowed_mask`. `None`
/// when no candidate exists. An explicit mask takes its lightest core.
/// The full placeable mask is `Auto`: an idle or no-busier non-zero core
/// on `pref_numa`, else the lightest non-zero core elsewhere. With one
/// node, or no preference, the answer is [`pick_core`]'s.
pub fn pick_core_with_policy(
    loads: &[u8],
    online: usize,
    allowed_mask: u16,
    pref_numa: Option<u8>,
    core_numa: &[u8; MAX_CORES],
) -> Option<usize> {
    let n = online.min(loads.len()).min(MAX_CORES);
    let all = placeable_core_mask(n);
    let mask = allowed_mask & all;
    if mask == 0 {
        return None;
    }
    let Some(pref) = pref_numa.filter(|_| mask == all) else {
        return lightest_in(loads, mask);
    };
    let remote = mask & !1;
    let local = remote & node_mask_in(pref, n, core_numa);
    if local == 0 || local == remote {
        return lightest_in(loads, mask);
    }
    let near = lightest_in(loads, local)?;
    let any = lightest_in(loads, remote)?;
    Some(if loads[near] <= loads[any] { near } else { any })
}

/// [`offload_dest`] under a policy. `pin` is the explicit mask, if any.
///
/// I4 holds for every policy: the last unit on core 0 stays. A unit whose
/// pin excludes core 0 moves into its mask whenever another unit remains,
/// even onto a busy core. `Auto` keeps the load rule of [`offload_dest`].
pub fn offload_dest_with_policy(
    vcpu: usize,
    eligible_bsp: bool,
    loads: &[u8],
    online: usize,
    pin: Option<u16>,
    pref_numa: Option<u8>,
    core_numa: &[u8; MAX_CORES],
) -> Option<usize> {
    if online <= 1 || loads.is_empty() || vcpu >= crate::guest::slot::MAX_VCPUS {
        return None;
    }
    if vcpu == 0 && !eligible_bsp {
        return None;
    }
    let n = online.min(loads.len()).min(MAX_CORES);
    let all = placeable_core_mask(n);
    let c = match pin {
        Some(mask) => {
            if loads[0] < 2 {
                return None;
            }
            let c = pick_core_with_policy(loads, n, mask & !1, None, core_numa)?;
            if mask & 1 != 0 && loads[c].saturating_add(1) >= loads[0] {
                return None;
            }
            return Some(c);
        }
        None => pick_core_with_policy(loads, n, all, pref_numa, core_numa)?,
    };
    (c != 0 && loads[c].saturating_add(1) < loads[0]).then_some(c)
}

/// [`place_vcpu`] under a policy. vCPU 0 starts on core 0 (I4).
pub fn place_vcpu_with_policy(
    vcpu: usize,
    loads: &[u8],
    online: usize,
    pin: Option<u16>,
    pref_numa: Option<u8>,
    core_numa: &[u8; MAX_CORES],
) -> usize {
    if vcpu == 0 || online <= 1 {
        return 0;
    }
    let n = online.min(loads.len()).min(MAX_CORES);
    match pin {
        Some(mask) => pick_core_with_policy(loads, n, mask, None, core_numa).unwrap_or(0),
        None => pick_core_with_policy(loads, n, placeable_core_mask(n), pref_numa, core_numa)
            .unwrap_or_else(|| pick_core(loads, online)),
    }
}

/// Node an `Auto` vCPU prefers: the guest's RAM node while it has an idle
/// core, else the node a sibling vCPU already runs on.
fn pref_for(s: usize, v: usize, loads: &[u8], online: usize) -> Option<u8> {
    use crate::guest::slot;
    let ram = crate::mgmt::guest_pin::slot_policy(s).pref_numa;
    if node_count() <= 1 {
        return None;
    }
    let idle = |node: u8| {
        let m = node_core_mask(node, online) & !1;
        (1..MAX_CORES.min(loads.len())).any(|c| m & bit(c) != 0 && loads[c] == 0)
    };
    if ram.is_some_and(idle) {
        return ram;
    }
    let sibling = (0..slot::MAX_VCPUS)
        .filter(|&o| o != v && slot::vcpu_up(s, o))
        .map(|o| assigned(slot::unit(s, o)))
        .find(|&c| c != 0)
        .map(core_numa);
    sibling.or(ram)
}

/// True when `s` may run on `core` under its armed pin.
pub fn slot_allows(s: usize, core: usize) -> bool {
    crate::mgmt::guest_pin::slot_policy(s)
        .mask
        .is_none_or(|m| m & bit(core) != 0)
}

/// Core for a vCPU of slot `s` that is coming up.
pub fn ap_core_for(s: usize, v: usize, loads: &[u8], online: usize) -> usize {
    let pin = crate::mgmt::guest_pin::slot_policy(s).mask;
    place_vcpu_with_policy(v, loads, online, pin, pref_for(s, v, loads, online), &core_numa_table())
}

/// The unit is pinned and core 0 is outside its mask.
pub fn pinned_off_core0(unit: usize) -> bool {
    !slot_allows(crate::guest::slot::unit_slot(unit), 0)
}

/// Whether `offload` should leave `unit` on core 0 as the I4 anchor. True
/// when it is the only unit there allowed on core 0 and at least one unit
/// pinned elsewhere shares core 0 with it.
pub fn keep_as_anchor(unit: usize) -> bool {
    use crate::guest::slot;
    if pinned_off_core0(unit) {
        return false;
    }
    let mut other_allowed = 0;
    let mut pinned = false;
    for u in 0..slot::MAX_UNITS {
        if u == unit || assigned(u) != 0 || !unit_live(u) {
            continue;
        }
        if pinned_off_core0(u) {
            pinned = true;
        } else {
            other_allowed += 1;
        }
    }
    pinned && other_allowed == 0
}

fn unit_live(u: usize) -> bool {
    use crate::guest::slot;
    let s = slot::unit_slot(u);
    slot::is_on(s) && slot::vcpu_up(s, slot::unit_vcpu(u)) && !crate::mgmt::guest_pause::frozen(s)
}

/// Remote unit that can take over as core 0's anchor so `unit`, the only
/// unit on core 0 and pinned elsewhere, may leave. Only a unit of another
/// guest that allows core 0 and sits alone on its core qualifies.
pub fn anchor_candidate(unit: usize) -> Option<usize> {
    use crate::guest::slot;
    if !pinned_off_core0(unit) || !unit_live(unit) {
        return None;
    }
    let counts = queue_counts();
    if counts[0] != 1 {
        return None;
    }
    let me = slot::unit_slot(unit);
    let ok = |u: usize| {
        let s = slot::unit_slot(u);
        let c = assigned(u);
        s != me
            && c != 0
            && c < MAX_CORES
            && counts[c] == 1
            && unit_live(u)
            && slot_allows(s, 0)
            && !home_req_pending(s)
    };
    // An Auto guest first, vCPU 0 before its siblings.
    (0..slot::MAX_UNITS)
        .filter(|&u| ok(u))
        .min_by_key(|&u| {
            let pinned = crate::mgmt::guest_pin::slot_policy(slot::unit_slot(u)).mask.is_some();
            (pinned, slot::unit_vcpu(u), u)
        })
}

/// Slot core 0 should run after `cur` leaves. Prefers a guest that may
/// stay on core 0. `fallback` when none may.
pub fn home_slot_after_leave(cur: usize, fallback: usize) -> usize {
    use crate::guest::slot;
    if slot_allows(fallback, 0) {
        return fallback;
    }
    (0..slot::MAX_GUESTS)
        .find(|&s| {
            s != cur
                && slot::is_on(s)
                && !crate::mgmt::guest_pause::frozen(s)
                && slot_allows(s, 0)
        })
        .unwrap_or(fallback)
}

/// Bring a replacement anchor to core 0 for `unit`. Returns that unit once
/// it is on core 0's queue. Rate limited so a failing handoff cannot spin.
///
/// # Safety
/// Core 0 holds the guest lock of `unit`, whose VMCS is current.
#[cfg(target_os = "uefi")]
pub unsafe fn fetch_anchor(unit: usize) -> Option<usize> {
    use crate::guest::slot;
    static LAST: AtomicU64 = AtomicU64::new(0);
    if cores_online() <= 1 || !pinned_off_core0(unit) {
        return None;
    }
    let s = slot::unit_slot(unit);
    if !bsp_rebalance_ok(s) {
        return None;
    }
    let now = cpu::rdtsc();
    let gap = crate::boot::raynu_f_flag::tsc_hz().max(1_000_000) / 4;
    let last = LAST.load(Ordering::Relaxed);
    if last != 0 && now.wrapping_sub(last) < gap {
        return None;
    }
    LAST.store(now, Ordering::Relaxed);
    let Some(other) = anchor_candidate(unit) else {
        note_held_on_core0(unit);
        return None;
    };
    recall_unit(other);
    if assigned(other) != 0 || !unit_live(other) {
        return None;
    }
    set_home(other, NO_CORE);
    Some(other)
}

/// [`note_held_on_core0`] for the only vCPU on the host. That path returns
/// before [`fetch_anchor`] is reached.
#[cfg(target_os = "uefi")]
pub fn maybe_note_single_held(unit: usize) {
    if cores_online() <= 1 || !pinned_off_core0(unit) {
        return;
    }
    let s = crate::guest::slot::unit_slot(unit);
    if s >= HELD_NOTED.len() || HELD_NOTED[s].load(Ordering::Relaxed) {
        return;
    }
    if bsp_rebalance_ok(s) {
        note_held_on_core0(unit);
    }
}

/// One line per launch when I4 keeps a pinned unit on core 0.
#[cfg(target_os = "uefi")]
fn note_held_on_core0(unit: usize) {
    use core::fmt::Write;
    let s = crate::guest::slot::unit_slot(unit);
    if s >= HELD_NOTED.len() || HELD_NOTED[s].swap(true, Ordering::Relaxed) {
        return;
    }
    let mut b = [0u8; 128];
    let mut w = crate::mgmt::guest_pin::Buf::new(&mut b);
    let _ = write!(
        w,
        "boot: B17 hold slot={s} vcpu={} core=0 reason=i4-anchor mode={}",
        crate::guest::slot::unit_vcpu(unit),
        crate::mgmt::guest_pin::slot_policy(s).mode
    );
    crate::boot::serial::write_line_nowait(w.text());
}

/// Forget the per-launch note for `s`.
pub fn reset_held_note(s: usize) {
    if let Some(f) = HELD_NOTED.get(s) {
        f.store(false, Ordering::Relaxed);
    }
}

pub fn format_place_line(s: usize, v: usize, core: usize, out: &mut [u8]) -> usize {
    use core::fmt::Write;
    let p = crate::mgmt::guest_pin::slot_policy(s);
    let mut w = crate::mgmt::guest_pin::Buf::new(out);
    let _ = write!(w, "boot: B17 place slot={s} vcpu={v} core={core} numa={} ram_numa=", core_numa(core));
    let _ = match p.ram_numa {
        Some(n) => write!(w, "{n}"),
        None => w.write_str("none"),
    };
    let _ = write!(w, " mode={}", p.mode);
    w.done()
}

/// COM2 line for a placement that a pin or NUMA preference shaped.
pub fn emit_place(s: usize, v: usize, core: usize) {
    if node_count() <= 1 && crate::mgmt::guest_pin::slot_policy(s).mask.is_none() {
        return;
    }
    let mut b = [0u8; 96];
    let n = format_place_line(s, v, core, &mut b);
    if let Ok(line) = core::str::from_utf8(&b[..n]) {
        crate::boot::serial::write_line_nowait(line);
    }
}

pub fn format_numa_line(online: usize, out: &mut [u8]) -> usize {
    use core::fmt::Write;
    let nodes = node_count();
    let mut w = crate::mgmt::guest_pin::Buf::new(out);
    let _ = write!(w, "boot: B17 numa nodes={nodes}");
    for n in 0..nodes {
        let _ = write!(w, " n{n}_mask=0x{:04x}", node_core_mask(n, online));
    }
    let _ = match watchdog_core(online) {
        Some(c) => write!(w, " wd={c}"),
        None => w.write_str(" wd=none"),
    };
    let _ = w.write_str(if numa_from_srat() { " src=srat" } else { " src=package" });
    w.done()
}

#[cfg(feature = "uefi-bin")]
fn emit_numa_line(online: usize) {
    let mut b = [0u8; 192];
    let n = format_numa_line(online, &mut b);
    if let Ok(line) = core::str::from_utf8(&b[..n]) {
        crate::boot::serial::write_line(line);
    }
}

/// Read MP Services and reserve per-core blocks. Does not start a core.
///
/// # Safety
/// Core 0, before ExitBootServices, before any other core runs. Writes the
/// statics in this module.
#[cfg(feature = "uefi-bin")]
pub unsafe fn probe_pre_ebs() {
    let onecore = crate::boot::raynu_f_flag::host_onecore();
    let x2 = x2apic_enabled();
    X2APIC.store(x2, Ordering::Release);
    let mut infos = [CpuInfo {
        apic_id: 0,
        package: 0,
        core: 0,
        thread: 0,
        enabled: false,
        healthy: false,
        bsp: false,
    }; 128];
    let (logical, enabled_n, ninfo, mp_ok) = read_mp(&mut infos);
    let mut ids = [0u32; MAX_CORES];
    let selected = if mp_ok {
        select_cores(&infos[..ninfo], x2, &mut ids)
    } else {
        0
    };
    let mut packages = 0u32;
    let mut core_keys = 0u32;
    let mut eligible = 0usize;
    let mut seen_pkg = [0xFFFF_FFFFu32; 16];
    let mut seen_core = [(0xFFFF_FFFFu32, 0xFFFF_FFFFu32); 64];
    let mut np = 0usize;
    let mut nc = 0usize;
    for cpu in &infos[..ninfo] {
        if !cpu.enabled || !cpu.healthy {
            continue;
        }
        if !x2 && cpu.apic_id > 254 {
            continue;
        }
        eligible += 1;
        if np < seen_pkg.len() && !seen_pkg[..np].contains(&cpu.package) {
            seen_pkg[np] = cpu.package;
            np += 1;
        }
        let key = (cpu.package, cpu.core);
        if nc < seen_core.len() && !seen_core[..nc].contains(&key) {
            seen_core[nc] = key;
            nc += 1;
        }
    }
    packages = np as u32;
    core_keys = nc as u32;
    let threads_skipped = eligible.saturating_sub(selected);

    let mut use_n = if selected == 0 { 1 } else { selected };
    let mut reason: Option<&str> = None;
    if !mp_ok {
        reason = Some("no MP Services");
        use_n = 1;
    } else if onecore {
        reason = Some("onecore.txt");
        use_n = 1;
    } else if selected <= 1 {
        use_n = 1;
    } else if cpu::read_cr4() & cpu::CR4_LA57 != 0 {
        reason = Some("LA57");
        use_n = 1;
    } else if crate::boot::raynu_f_flag::tsc_hz() == 0 {
        reason = Some("tsc");
        use_n = 1;
    } else if !reserve_blocks(use_n, &ids) {
        reason = Some("memory");
        use_n = 1;
    }
    if let Some(why) = reason {
        crate::boot::serial::write_str("boot: B21 host cores stay 1: ");
        crate::boot::serial::write_str(why);
        crate::boot::serial::write_line(" (ADR-024)");
    }
    if use_n == 1 {
        for id in &APIC_IDS {
            id.store(0, Ordering::Release);
        }
        if mp_ok && selected >= 1 {
            APIC_IDS[0].store(ids[0], Ordering::Release);
        }
        AP_BASE.store(0, Ordering::Release);
        N_AP.store(0, Ordering::Release);
        LOW_BASE.store(0, Ordering::Release);
    }
    USE.store(use_n, Ordering::Release);
    let known = if mp_ok && selected >= 1 { use_n } else { 0 };
    let topo = crate::idrac::hw_topo::with_topo(|t| build_core_topo(&infos[..ninfo], &ids, known, t));
    store_core_topo(&topo);
    write_summary(logical, enabled_n, core_keys, packages, threads_skipped, x2, use_n);
}

#[cfg(not(feature = "uefi-bin"))]
pub unsafe fn probe_pre_ebs() {}

#[cfg(feature = "uefi-bin")]
fn x2apic_enabled() -> bool {
    const IA32_APIC_BASE: u32 = 0x1B;
    // SAFETY: RDMSR of the architectural APIC base. Core 0, pre-EBS.
    // KANI-TARGET: host_smp x2apic msr
    let base = unsafe { cpu::rdmsr(IA32_APIC_BASE) };
    base & (1 << 10) != 0
}

#[cfg(feature = "uefi-bin")]
fn read_mp(infos: &mut [CpuInfo; 128]) -> (usize, usize, usize, bool) {
    use uefi::boot;
    let Ok(handle) = boot::get_handle_for_protocol::<uefi::proto::pi::mp::MpServices>() else {
        return (0, 0, 0, false);
    };
    let Ok(mp) = (unsafe { boot::open_protocol_exclusive::<uefi::proto::pi::mp::MpServices>(handle) })
    else {
        return (0, 0, 0, false);
    };
    let Ok(count) = mp.get_number_of_processors() else {
        return (0, 0, 0, false);
    };
    let mut n = 0usize;
    let limit = count.total.min(infos.len());
    for i in 0..limit {
        let Ok(pi) = mp.get_processor_info(i) else {
            continue;
        };
        let id = pi.processor_id;
        if id > u64::from(u32::MAX) {
            continue;
        }
        infos[n] = CpuInfo {
            apic_id: id as u32,
            package: pi.location.package,
            core: pi.location.core,
            thread: pi.location.thread,
            enabled: pi.is_enabled(),
            healthy: pi.is_healthy(),
            bsp: pi.is_bsp(),
        };
        n += 1;
    }
    (count.total, count.enabled, n, true)
}

#[cfg(feature = "uefi-bin")]
fn reserve_blocks(use_n: usize, ids: &[u32; MAX_CORES]) -> bool {
    if use_n < 2 {
        return true;
    }
    let Some(low) = alloc_low() else {
        return false;
    };
    let pages = (use_n - 1).saturating_mul(BLOCK_PAGES);
    let Ok(blocks) = (unsafe {
        uefi::boot::allocate_pages(
            uefi::boot::AllocateType::AnyPages,
            uefi::boot::MemoryType::LOADER_DATA,
            pages,
        )
    }) else {
        return false;
    };
    let base = blocks.as_ptr() as u64;
    let bytes = pages.saturating_mul(4096);
    // SAFETY: the firmware just returned `bytes` of LOADER_DATA at `base`.
    // Core 0, no other core exists. KANI-TARGET: host_smp zero blocks
    unsafe {
        core::ptr::write_bytes(base as *mut u8, 0, bytes);
        for i in 0..(use_n - 1) {
            let block = base + (i as u64) * BLOCK_BYTES;
            let canary = (block + 4096) as *mut u8;
            core::ptr::write_bytes(canary, 0x5A, (1024 * 1024 - 4096) as usize);
        }
    }
    LOW_BASE.store(low, Ordering::Release);
    AP_BASE.store(base, Ordering::Release);
    N_AP.store(use_n - 1, Ordering::Release);
    for i in 0..use_n.min(MAX_CORES) {
        APIC_IDS[i].store(ids[i], Ordering::Release);
    }
    true
}

#[cfg(feature = "uefi-bin")]
fn alloc_low() -> Option<u64> {
    use uefi::boot::{self, AllocateType, MemoryType};
    let first = boot::allocate_pages(AllocateType::MaxAddress(0x9_F000), MemoryType::LOADER_DATA, 4)
        .ok()?;
    let addr = first.as_ptr() as u64;
    if addr != 0 {
        return Some(addr);
    }
    // SAFETY: `first` is the 4 pages just allocated. KANI-TARGET: host_smp free low
    let _ = unsafe { boot::free_pages(first, 4) };
    let second =
        boot::allocate_pages(AllocateType::MaxAddress(0x9_F000), MemoryType::LOADER_DATA, 4)
            .ok()?;
    let addr2 = second.as_ptr() as u64;
    if addr2 == 0 {
        let _ = unsafe { boot::free_pages(second, 4) };
        return None;
    }
    Some(addr2)
}

#[cfg(feature = "uefi-bin")]
fn write_summary(
    logical: usize,
    enabled: usize,
    cores: u32,
    packages: u32,
    threads_skipped: usize,
    x2: bool,
    use_n: usize,
) {
    let mut b = [0u8; 160];
    let mut n = 0usize;
    n = push(&mut b, n, b"boot: B21 host cpus logical=");
    n = push_dec(&mut b, n, logical as u64);
    n = push(&mut b, n, b" enabled=");
    n = push_dec(&mut b, n, enabled as u64);
    n = push(&mut b, n, b" cores=");
    n = push_dec(&mut b, n, u64::from(cores));
    n = push(&mut b, n, b" packages=");
    n = push_dec(&mut b, n, u64::from(packages));
    n = push(&mut b, n, b" threads_skipped=");
    n = push_dec(&mut b, n, threads_skipped as u64);
    n = push(&mut b, n, if x2 { b" x2apic=1 use=" } else { b" x2apic=0 use=" });
    n = push_dec(&mut b, n, use_n as u64);
    n = push(&mut b, n, b" (ADR-024)");
    let s = core::str::from_utf8(&b[..n]).unwrap_or("boot: B21 host cpus (ADR-024)");
    crate::boot::serial::write_line(s);
}

fn push(buf: &mut [u8], n: usize, s: &[u8]) -> usize {
    let mut i = n;
    for &c in s {
        if i < buf.len() {
            buf[i] = c;
            i += 1;
        }
    }
    i
}

fn push_dec(buf: &mut [u8], n: usize, mut v: u64) -> usize {
    let mut tmp = [0u8; 20];
    let mut k = tmp.len();
    if v == 0 {
        k -= 1;
        tmp[k] = b'0';
    }
    while v > 0 {
        k -= 1;
        tmp[k] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    push(buf, n, &tmp[k..])
}

const PTE_P: u64 = 1;
const PTE_RW: u64 = 1 << 1;
const PTE_PS: u64 = 1 << 7;
const PTE_ADDR: u64 = 0x000F_FFFF_FFFF_F000;

/// Clone the map of the first 2 MiB and share the rest with core 0.
/// `pd[0]` is an executable identity 2 MiB page so the trampoline can run
/// even when the firmware mapped low memory no-execute.
pub fn build_boot_tables(
    bsp_cr3: u64,
    pdpt_pa: u64,
    pd_pa: u64,
    read: impl Fn(u64) -> [u64; 512],
) -> Option<([u64; 512], [u64; 512], [u64; 512])> {
    let pml4_pa = bsp_cr3 & PTE_ADDR;
    let mut pml4 = read(pml4_pa);
    let pml4_0 = pml4[0];
    if pml4_0 & PTE_P == 0 {
        return None;
    }
    let pdpt_src = pml4_0 & PTE_ADDR;
    let mut pdpt = read(pdpt_src);
    let pdpt_0 = pdpt[0];
    if pdpt_0 & PTE_P == 0 {
        return None;
    }
    let mut pd = if pdpt_0 & PTE_PS != 0 {
        let base = pdpt_0 & 0x000F_FFFF_C000_0000;
        if base != 0 {
            return None;
        }
        let mut page = [0u64; 512];
        for i in 0..512 {
            page[i] = ((i as u64) << 21) | PTE_P | PTE_RW | PTE_PS;
        }
        page
    } else {
        read(pdpt_0 & PTE_ADDR)
    };
    pd[0] = PTE_P | PTE_RW | PTE_PS;
    pml4[0] = (pdpt_pa & PTE_ADDR) | PTE_P | PTE_RW;
    pdpt[0] = (pd_pa & PTE_ADDR) | PTE_P | PTE_RW;
    Some((pml4, pdpt, pd))
}

#[cfg(feature = "uefi-bin")]
#[path = "host_smp_start.rs"]
mod start;

#[cfg(feature = "uefi-bin")]
pub use start::start_cores;

#[cfg(not(feature = "uefi-bin"))]
pub unsafe fn start_cores() {}

#[cfg(test)]
#[path = "host_smp_test.rs"]
mod host_smp_test;
