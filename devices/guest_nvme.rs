//! Virtual PCIe NVMe 1.4 controller for Windows inbox `stornvme.sys`.
//!
//! Pillar: [Z]
//! Proven Core: **outside** (ADR-002 / ADR-026)
//! VERIFICATION: L1 (host tests)
//!
//! Linux guests keep `enabled() == false`. PCI `00:06.0`, the BAR window,
//! and the 2 MiB sink exclusion stay absent until a Windows guest opts in.

use crate::guest::slot::{self, PerGuest, PerGuestCell};
use crate::per_guest;
use crate::per_guest_cell;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};

pub const GUEST_NVME_PCI_DEV: u8 = 6;
pub const GUEST_NVME_PCI_FN: u8 = 0;
pub const GUEST_NVME_VENDOR: u16 = 0x1B36;
pub const GUEST_NVME_DEVICE: u16 = 0x0010;
pub const GUEST_NVME_BAR0_DEFAULT: u64 = 0xFE00_4000;
pub const GUEST_NVME_BAR0_SIZE: u64 = 0x4000;
pub const GUEST_NVME_BAR0_MASK: u32 = 0xFFFF_C000;
pub const MAX_IO_QUEUES: u16 = 4;
pub const MAX_XFER_BYTES: usize = 65536;
const MAX_Q: usize = 5;
const QMAX: u16 = 256;
const PAGE: u64 = 4096;
const SQE: u64 = 64;
const CQE: u64 = 16;
const PCI_CMD_MASK: u16 = 0x0002 | 0x0004 | 0x0400;
const MSIX_EN: u16 = 1 << 15;
const MSIX_FM: u16 = 1 << 14;

static ENABLED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static NVME_RESET_GEN: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static NVME_IN_FLIGHT: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static NVME_RECHECK_MASK: PerGuest<AtomicU16> = per_guest!(AtomicU16::new(0));
static NVME_LOCK: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static B13D13_CC_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static B13D13_MSIX_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static B13D13_ADM_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static B13D13_IO_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static B13D13_XLATE_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static B13D14_MSIX_WR_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static B13D14_MSIX_FIRE_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));

struct Bounce([u8; MAX_XFER_BYTES]);
static XFER_BOUNCE: PerGuestCell<Bounce> = per_guest_cell!(Bounce([0; MAX_XFER_BYTES]));
static STATE: PerGuestCell<Nvme> = per_guest_cell!(Nvme::empty());

#[cfg(test)]
static TEST_DISK_PTR: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static TEST_DISK_LEN: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
pub(super) static TEST_BUMP_GEN_DURING_IO: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
pub(super) static TEST_BUMP_RESET_DURING_IO: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
pub(super) static TEST_SAW_GUEST_LOCK: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
pub(super) static TEST_REENTER_DOORBELL: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
pub(super) static TEST_POST_RESET_ADMIN: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
struct Sq {
    base: u64,
    size: u16,
    head: u16,
    tail: u16,
    cqid: u16,
    active: bool,
}

#[derive(Clone, Copy)]
struct Cq {
    base: u64,
    size: u16,
    head: u16,
    tail: u16,
    phase: bool,
    iv: u8,
    ien: bool,
    active: bool,
}

#[derive(Clone, Copy)]
struct MsixEnt {
    addr: u64,
    data: u32,
    masked: bool,
}

#[derive(Clone, Copy)]
struct Aer {
    cid: u16,
    sq_head: u16,
}

#[derive(Clone, Copy)]
struct Nvme {
    pci_addr: u32,
    pci_cmd: u16,
    bar_lo: u32,
    bar_hi: u32,
    bar0_probing: bool,
    bar1_probing: bool,
    irq_line: u8,
    pmcsr: u16,
    msix_ctrl: u16,
    msix: [MsixEnt; 4],
    pba: u8,
    intms: u32,
    cc: u32,
    csts: u32,
    aqa: u32,
    asq: u64,
    acq: u64,
    sq: [Sq; MAX_Q],
    cq: [Cq; MAX_Q],
    aer: [Aer; 4],
    aer_n: u8,
    feat: [u32; 12],
    devctl: u16,
    lnkctl: u16,
    intx: bool,
}

impl Nvme {
    const fn empty() -> Self {
        Self {
            pci_addr: 0,
            pci_cmd: 0,
            bar_lo: GUEST_NVME_BAR0_DEFAULT as u32,
            bar_hi: 0,
            bar0_probing: false,
            bar1_probing: false,
            irq_line: crate::devices::guest_irq::NVME_GSI,
            pmcsr: 0x0008,
            msix_ctrl: 0,
            msix: [MsixEnt {
                addr: 0,
                data: 0,
                masked: true,
            }; 4],
            pba: 0,
            intms: 0,
            cc: 0,
            csts: 0,
            aqa: 0,
            asq: 0,
            acq: 0,
            sq: [Sq {
                base: 0,
                size: 0,
                head: 0,
                tail: 0,
                cqid: 0,
                active: false,
            }; MAX_Q],
            cq: [Cq {
                base: 0,
                size: 0,
                head: 0,
                tail: 0,
                phase: true,
                iv: 0,
                ien: false,
                active: false,
            }; MAX_Q],
            aer: [Aer { cid: 0, sq_head: 0 }; 4],
            aer_n: 0,
            feat: [0, 0, 0, 0, 0, 0, 1, 0x0003_0003, 0, 0, 0, 0],
            devctl: 0,
            lnkctl: 0,
            intx: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IrqBatch {
    pub intx: Option<bool>,
    pub msix: [(u64, u8); 4],
    pub msix_n: usize,
}

impl IrqBatch {
    fn push_msix(&mut self, addr: u64, vec: u8) {
        if self.msix_n < 4 {
            self.msix[self.msix_n] = (addr, vec);
            self.msix_n += 1;
        }
    }

    fn merge(&mut self, other: IrqBatch) {
        if other.intx.is_some() {
            self.intx = other.intx;
        }
        for i in 0..other.msix_n {
            self.push_msix(other.msix[i].0, other.msix[i].1);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrainOutcome {
    Done,
    Discarded,
}

#[derive(Clone, Copy)]
struct Sqe {
    opc: u8,
    cid: u16,
    nsid: u32,
    prp1: u64,
    prp2: u64,
    cdw10: u32,
    cdw11: u32,
    cdw12: u32,
    cdw13: u32,
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

pub fn enable() {
    ENABLED.store(true, Ordering::Release);
}

fn bump_reset_gen() {
    NVME_RESET_GEN.fetch_add(1, Ordering::AcqRel);
    crate::mgmt::guest_quota::drop_deferred(crate::mgmt::guest_quota::Q_NVME_ALL);
}

fn with_nvme<R>(f: impl FnOnce(&mut Nvme) -> R) -> R {
    while NVME_LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: NVME_LOCK held; this slot's cell is exclusive.
    // KANI-TARGET: guest NVMe mutex (outside Proven Core).
    let out = unsafe { f(&mut *STATE.p()) };
    NVME_LOCK.store(false, Ordering::Release);
    out
}

fn apply_irq(batch: IrqBatch) {
    match batch.intx {
        Some(true) => crate::devices::guest_irq::raise_nvme(),
        Some(false) => crate::devices::guest_irq::lower_nvme(),
        None => {}
    }
    for i in 0..batch.msix_n {
        let (addr, vec) = batch.msix[i];
        crate::devices::lapic_virt::latch_irr_msi(addr, vec);
    }
}

/// Byte-accurate RMW of a 16-bit PCI config register. Leaves the other byte alone.
fn write_u16_cfg(reg: &mut u16, reg_off: u8, off: u8, size: u8, val: u32) -> bool {
    let mut hit = false;
    let mut i = 0u8;
    while i < size {
        let byte_off = off.saturating_add(i);
        let byte = ((val >> (8 * u32::from(i))) & 0xFF) as u8;
        if byte_off == reg_off {
            *reg = (*reg & 0xFF00) | u16::from(byte);
            hit = true;
        } else if byte_off == reg_off.saturating_add(1) {
            *reg = (*reg & 0x00FF) | (u16::from(byte) << 8);
            hit = true;
        }
        i += 1;
    }
    hit
}

fn disk_bytes() -> u64 {
    #[cfg(test)]
    {
        let n = TEST_DISK_LEN.load(Ordering::Acquire);
        if n != 0 {
            return n;
        }
    }
    crate::devices::guest_virtio_blk::disk_bytes()
}

fn backing_read(off: u64, buf: &mut [u8]) -> bool {
    #[cfg(test)]
    {
        if TEST_REENTER_DOORBELL.swap(false, Ordering::AcqRel) {
            with_nvme(|n| {
                for q in 1..MAX_Q {
                    if n.sq[q].active && n.sq[q].size != 0 {
                        let size = n.sq[q].size;
                        n.sq[q].tail = if n.sq[q].tail + 1 == size {
                            0
                        } else {
                            n.sq[q].tail + 1
                        };
                        NVME_RECHECK_MASK.fetch_or(1 << q, Ordering::AcqRel);
                    }
                }
            });
        }
        let ptr = TEST_DISK_PTR.load(Ordering::Acquire);
        let len = TEST_DISK_LEN.load(Ordering::Acquire);
        if ptr != 0 && off.saturating_add(buf.len() as u64) <= len {
            // SAFETY: test disk stays alive for the test.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    (ptr + off) as *const u8,
                    buf.as_mut_ptr(),
                    buf.len(),
                );
            }
            return true;
        }
    }
    if crate::mgmt::thin_store::guest_thin_off().is_some() {
        crate::mgmt::thin_store::guest_read(off, buf)
    } else if crate::mgmt::megaraid::perc_image_boot_latched() {
        crate::mgmt::megaraid::perc_image_read(off, buf)
    } else {
        false
    }
}

fn backing_write(off: u64, buf: &[u8]) -> bool {
    #[cfg(test)]
    {
        let ptr = TEST_DISK_PTR.load(Ordering::Acquire);
        let len = TEST_DISK_LEN.load(Ordering::Acquire);
        if ptr != 0 && off.saturating_add(buf.len() as u64) <= len {
            unsafe {
                core::ptr::copy_nonoverlapping(buf.as_ptr(), (ptr + off) as *mut u8, buf.len());
            }
            return true;
        }
    }
    if crate::mgmt::thin_store::guest_thin_off().is_some() {
        crate::mgmt::thin_store::guest_write(off, buf)
    } else if crate::mgmt::megaraid::perc_image_boot_latched() {
        crate::mgmt::megaraid::perc_image_write(off, buf)
    } else {
        false
    }
}

fn backing_flush() -> bool {
    #[cfg(test)]
    {
        if TEST_DISK_PTR.load(Ordering::Acquire) != 0 {
            return true;
        }
    }
    if crate::mgmt::megaraid::perc_image_boot_latched() {
        crate::mgmt::megaraid::perc_image_flush()
    } else {
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IoState {
    Live,
    ControllerReset,
    SlotReset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrainStep {
    Done,
    Deferred,
    CtrlReset,
    SlotDiscarded,
}

/// Drop `GuestLock` around blocking PERC I/O.
fn outside_guest_lock<R>(f: impl FnOnce() -> R) -> (R, IoState) {
    let core = crate::arch::host_smp::this_core();
    let Some(s) = crate::arch::host_smp::held_slot(core) else {
        #[cfg(test)]
        {
            TEST_SAW_GUEST_LOCK.store(false, Ordering::Release);
        }
        return (f(), IoState::Live);
    };
    let v = slot::current_vcpu();
    let gen = slot::slot_gen(s);
    let reset_gen = NVME_RESET_GEN.of(s).load(Ordering::Acquire);
    crate::arch::host_smp::release_guest(s);
    let out = f();
    #[cfg(test)]
    {
        TEST_SAW_GUEST_LOCK.store(
            crate::arch::host_smp::held_slot(crate::arch::host_smp::this_core()).is_some(),
            Ordering::Release,
        );
        if TEST_BUMP_GEN_DURING_IO.swap(false, Ordering::AcqRel) {
            slot::bump_slot_gen(s);
        }
        if TEST_BUMP_RESET_DURING_IO.swap(false, Ordering::AcqRel) {
            bump_reset_gen();
        }
        if TEST_POST_RESET_ADMIN.swap(false, Ordering::AcqRel) {
            if let Some(bar) = bar_gpa() {
                let _ = mmio_write(bar + 0x14, 4, 0);
                let _ = mmio_write(bar + 0x14, 4, 1);
            }
            with_nvme(|n| {
                if n.sq[0].active {
                    n.sq[0].tail = 1;
                }
            });
            NVME_RECHECK_MASK.fetch_or(1, Ordering::AcqRel);
        }
    }
    crate::arch::host_smp::acquire_guest(s);
    slot::set_current(s);
    slot::set_current_vcpu(v);
    unsafe { crate::arch::host_smp::take_pending_invept() };
    let state = if !crate::devices::guest_virtio_blk::completion_still_live(s, gen) {
        IoState::SlotReset
    } else if NVME_RESET_GEN.of(s).load(Ordering::Acquire) != reset_gen {
        IoState::ControllerReset
    } else {
        IoState::Live
    };
    (out, state)
}

fn io_state_step(state: IoState) -> Option<DrainStep> {
    match state {
        IoState::Live => None,
        IoState::ControllerReset => Some(DrainStep::CtrlReset),
        IoState::SlotReset => Some(DrainStep::SlotDiscarded),
    }
}

fn bounce_mut() -> &'static mut [u8] {
    // SAFETY: this slot's bounce; drain does not re-enter the buffer.
    unsafe { &mut (*XFER_BOUNCE.p()).0 }
}

const NVME_MAX_INFLIGHT: usize = 32;

#[derive(Clone, Copy)]
struct NvmeInflight {
    live: bool,
    slot_gen: u64,
    reset_gen: u64,
    sqid: u16,
    cqid: u16,
    cid: u16,
    is_write: bool,
    prp_segs: [(u64, usize); 17],
    seg_n: u8,
    bytes: u32,
    token: crate::mgmt::megaraid::PercToken,
    orphan: bool,
}

impl NvmeInflight {
    const fn empty() -> Self {
        Self {
            live: false,
            slot_gen: 0,
            reset_gen: 0,
            sqid: 0,
            cqid: 0,
            cid: 0,
            is_write: false,
            prp_segs: [(0, 0); 17],
            seg_n: 0,
            bytes: 0,
            token: crate::mgmt::megaraid::PercToken { slot: 0, gen: 0 },
            orphan: false,
        }
    }
}

struct NvmeInflightTable([NvmeInflight; NVME_MAX_INFLIGHT]);
static NVME_INFLIGHT: PerGuestCell<NvmeInflightTable> =
    per_guest_cell!(NvmeInflightTable([NvmeInflight::empty(); NVME_MAX_INFLIGHT]));
static INFLIGHT_COUNT: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// Packed token (`gen << 8 | slot`) or 0. Halt wake reads this without a lock.
static INFLIGHT_TOKEN: PerGuest<[core::sync::atomic::AtomicU64; NVME_MAX_INFLIGHT]> =
    per_guest!([const { core::sync::atomic::AtomicU64::new(0) }; NVME_MAX_INFLIGHT]);

fn pack_token(token: crate::mgmt::megaraid::PercToken) -> u64 {
    (u64::from(token.gen) << 8) | u64::from(token.slot) | (1 << 40)
}

fn unpack_token(v: u64) -> Option<crate::mgmt::megaraid::PercToken> {
    if v & (1 << 40) == 0 {
        return None;
    }
    Some(crate::mgmt::megaraid::PercToken {
        slot: (v & 0xFF) as u8,
        gen: (v >> 8) as u32,
    })
}

fn nvme_async_ready() -> bool {
    crate::mgmt::megaraid::perc_async_ready()
        && crate::mgmt::megaraid::perc_guest_extent().is_some()
}

fn inflight_table() -> &'static mut [NvmeInflight; NVME_MAX_INFLIGHT] {
    // SAFETY: current slot's table. Callers run on the slot that owns it.
    unsafe { &mut (*NVME_INFLIGHT.p()).0 }
}

fn orphan_inflight(pred: impl Fn(&NvmeInflight) -> bool) {
    let table = inflight_table();
    for (i, ent) in table.iter_mut().enumerate() {
        if !ent.live || !pred(ent) {
            continue;
        }
        ent.orphan = true;
        crate::mgmt::megaraid::perc_async_orphan(ent.token);
        INFLIGHT_TOKEN.of(slot::current())[i].store(0, Ordering::Release);
        ent.live = false;
        INFLIGHT_COUNT.fetch_sub(1, Ordering::AcqRel);
    }
}

fn orphan_all_inflight() {
    orphan_inflight(|_| true);
}

/// Harvest completed PERC commands. Fast path returns false when idle.
pub fn poll_completions(translate: &impl Fn(u64) -> Option<u64>) -> bool {
    if INFLIGHT_COUNT.load(Ordering::Acquire) == 0 {
        return false;
    }
    let s = slot::current();
    let gen = slot::slot_gen(s);
    let reset_gen = NVME_RESET_GEN.of(s).load(Ordering::Acquire);
    let mut any = false;
    for i in 0..NVME_MAX_INFLIGHT {
        let ent = inflight_table()[i];
        if !ent.live {
            continue;
        }
        let stale = ent.orphan || ent.slot_gen != gen || ent.reset_gen != reset_gen;
        let poll = crate::mgmt::megaraid::perc_async_poll(ent.token);
        if stale {
            crate::mgmt::megaraid::perc_async_orphan(ent.token);
            if !matches!(poll, crate::mgmt::megaraid::PercPoll::Pending) {
                let _ = crate::mgmt::megaraid::perc_async_finish_and_release(ent.token, None);
            }
            inflight_table()[i].live = false;
            INFLIGHT_TOKEN.of(s)[i].store(0, Ordering::Release);
            INFLIGHT_COUNT.of(s).fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        match poll {
            crate::mgmt::megaraid::PercPoll::Pending => {}
            crate::mgmt::megaraid::PercPoll::TimedOut => {
                crate::mgmt::megaraid::perc_async_orphan(ent.token);
                inflight_table()[i].live = false;
                INFLIGHT_TOKEN.of(s)[i].store(0, Ordering::Release);
                INFLIGHT_COUNT.of(s).fetch_sub(1, Ordering::AcqRel);
                let sq_head = with_nvme(|n| n.sq[ent.sqid as usize].head);
                let _ = finish(
                    translate,
                    ent.cqid,
                    ent.sqid,
                    sq_head,
                    0,
                    0,
                    0x04,
                    ent.cid,
                );
                any = true;
            }
            crate::mgmt::megaraid::PercPoll::Done { ok } => {
                let mut status_ok = ok;
                if ok && !ent.is_write {
                    let segs = ent.prp_segs;
                    let seg_n = ent.seg_n as usize;
                    status_ok = crate::mgmt::megaraid::perc_async_finish_with(ent.token, |src| {
                        copy_to_prps(translate, &segs, seg_n, src)
                    });
                } else {
                    let released =
                        crate::mgmt::megaraid::perc_async_finish_and_release(ent.token, None);
                    status_ok = ok && released;
                }
                inflight_table()[i].live = false;
                INFLIGHT_TOKEN.of(s)[i].store(0, Ordering::Release);
                INFLIGHT_COUNT.of(s).fetch_sub(1, Ordering::AcqRel);
                let sc = if status_ok { 0 } else { 0x04 };
                let sq_head = with_nvme(|n| n.sq[ent.sqid as usize].head);
                let _ = finish(
                    translate,
                    ent.cqid,
                    ent.sqid,
                    sq_head,
                    0,
                    0,
                    sc,
                    ent.cid,
                );
                any = true;
            }
        }
    }
    any
}

/// Lock-free: a completed PERC command is waiting for this slot.
pub fn has_completed_inflight(s: usize) -> bool {
    if s >= slot::MAX_GUESTS || INFLIGHT_COUNT.of(s).load(Ordering::Acquire) == 0 {
        return false;
    }
    for i in 0..NVME_MAX_INFLIGHT {
        let packed = INFLIGHT_TOKEN.of(s)[i].load(Ordering::Acquire);
        if let Some(token) = unpack_token(packed) {
            if crate::mgmt::megaraid::perc_async_is_ready_ro(token) {
                return true;
            }
        }
    }
    false
}

fn inflight_writes_live() -> bool {
    inflight_table()
        .iter()
        .any(|e| e.live && e.is_write && !e.orphan)
}

fn wait_inflight_writes(translate: &impl Fn(u64) -> Option<u64>) -> Option<DrainStep> {
    let mut rounds = 0u32;
    while inflight_writes_live() && rounds < 1_000_000 {
        let _ = poll_completions(translate);
        if !inflight_writes_live() {
            return None;
        }
        let s = slot::current();
        let (_, state) = outside_guest_lock(|| {
            let mut n = 0u32;
            while n < 4096 && !has_completed_inflight(s) {
                core::hint::spin_loop();
                n = n.saturating_add(1);
            }
        });
        if let Some(step) = io_state_step(state) {
            return Some(step);
        }
        rounds = rounds.saturating_add(1);
    }
    if inflight_writes_live() {
        Some(DrainStep::SlotDiscarded)
    } else {
        None
    }
}

fn try_async_rw(
    off: u64,
    bytes: usize,
    write: bool,
    segs: &[(u64, usize); 17],
    seg_n: usize,
    sqid: u16,
    cqid: u16,
    cid: u16,
) -> Option<bool> {
    if !nvme_async_ready() {
        return None;
    }
    let Some(idx) = inflight_table().iter().position(|e| !e.live) else {
        return Some(false);
    };
    let (spare_off, disk_bytes) = crate::mgmt::megaraid::perc_guest_extent()?;
    let mut backend = crate::mgmt::block_backend::PercBlockBackend::new();
    let extent = crate::mgmt::block_backend::DiskExtent {
        spare_off,
        disk_bytes,
        flags: crate::mgmt::disk_store::DISK_FLAG_GUEST_DISK,
    };
    let submitted = if write {
        crate::mgmt::block_backend::BlockBackend::submit_write(
            &mut backend,
            extent,
            off,
            &bounce_mut()[..bytes],
        )
    } else {
        crate::mgmt::block_backend::BlockBackend::submit_read(&mut backend, extent, off, bytes)
    };
    let token = match submitted {
        Ok(t) => t.perc,
        Err(crate::mgmt::block_backend::BlockErr::Full) => return Some(false),
        Err(_) => return None,
    };
    let table = inflight_table();
    let s = slot::current();
    table[idx] = NvmeInflight {
        live: true,
        slot_gen: slot::slot_gen(s),
        reset_gen: NVME_RESET_GEN.of(s).load(Ordering::Acquire),
        sqid,
        cqid,
        cid,
        is_write: write,
        prp_segs: *segs,
        seg_n: seg_n as u8,
        bytes: bytes as u32,
        token,
        orphan: false,
    };
    INFLIGHT_TOKEN.of(s)[idx].store(pack_token(token), Ordering::Release);
    INFLIGHT_COUNT.of(s).fetch_add(1, Ordering::AcqRel);
    let _ = sqid;
    Some(true)
}

/// Stop / fresh slot: drop the opt-in and the controller.
pub fn reset() {
    ENABLED.store(false, Ordering::Release);
    reset_runtime();
}

/// Keep [`ENABLED`]. Restore BAR, queues, MSI-X, and INTx.
pub fn reset_runtime() {
    bump_reset_gen();
    orphan_all_inflight();
    with_nvme(|n| {
        let addr = n.pci_addr;
        *n = Nvme::empty();
        n.pci_addr = addr;
    });
    NVME_RECHECK_MASK.store(0, Ordering::Release);
    crate::devices::guest_irq::lower_nvme();
    reset_b13d13_trace();
}

pub fn reset_b13d13_trace() {
    B13D13_CC_N.store(0, Ordering::Release);
    B13D13_MSIX_N.store(0, Ordering::Release);
    B13D13_ADM_N.store(0, Ordering::Release);
    B13D13_IO_N.store(0, Ordering::Release);
    B13D13_XLATE_N.store(0, Ordering::Release);
    B13D14_MSIX_WR_N.store(0, Ordering::Release);
    B13D14_MSIX_FIRE_N.store(0, Ordering::Release);
}

fn b13d13_win_trace() -> bool {
    crate::devices::guest_hyperv::windows_post_ebs()
}

fn b13d13_hex(v: u64, digits: u32) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut shift = digits.saturating_mul(4);
    while shift > 0 {
        shift -= 4;
        let nibble = ((v >> shift) & 0xf) as usize;
        crate::boot::serial::write_byte_nowait(HEX[nibble]);
    }
}

fn b13d13_note_cc(n: &Nvme) {
    if !b13d13_win_trace() {
        return;
    }
    let seen = B13D13_CC_N.fetch_add(1, Ordering::AcqRel);
    if seen >= 8 {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B13-D13 win nvme cc=0x");
    b13d13_hex(u64::from(n.cc), 8);
    crate::boot::serial::write_str_nowait(" csts=0x");
    b13d13_hex(u64::from(n.csts), 8);
    crate::boot::serial::write_str_nowait(" aqa=0x");
    b13d13_hex(u64::from(n.aqa), 8);
    crate::boot::serial::write_str_nowait(" asq=0x");
    b13d13_hex(n.asq, 16);
    crate::boot::serial::write_str_nowait(" acq=0x");
    b13d13_hex(n.acq, 16);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn nvme_bar_of(n: &Nvme) -> u64 {
    (u64::from(n.bar_hi) << 32) | u64::from(n.bar_lo & GUEST_NVME_BAR0_MASK)
}

fn b13d13_note_msix_ctrl(n: &Nvme) {
    if !b13d13_win_trace() {
        return;
    }
    let seen = B13D13_MSIX_N.fetch_add(1, Ordering::AcqRel);
    if seen >= 8 {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B13-D13 win nvme msix ctrl=0x");
    b13d13_hex(u64::from(n.msix_ctrl), 4);
    crate::boot::serial::write_str_nowait(" bar=0x");
    b13d13_hex(nvme_bar_of(n), 16);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn b13d14_note_msix_wr(off: u32, size: u8, val: u128, entry: MsixEnt) {
    if !b13d13_win_trace() {
        return;
    }
    let seen = B13D14_MSIX_WR_N.fetch_add(1, Ordering::AcqRel);
    if seen >= 16 {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B13-D14 win nvme msix wr off=0x");
    b13d13_hex(u64::from(off), 4);
    crate::boot::serial::write_str_nowait(" sz=");
    if size >= 10 {
        crate::boot::serial::write_byte_nowait(b'0' + size / 10);
    }
    crate::boot::serial::write_byte_nowait(b'0' + size % 10);
    crate::boot::serial::write_str_nowait(" val=0x");
    b13d13_hex(val as u64, 16);
    crate::boot::serial::write_str_nowait(" mask=");
    crate::boot::serial::write_byte_nowait(if entry.masked { b'1' } else { b'0' });
    crate::boot::serial::write_str_nowait(" addr=0x");
    b13d13_hex(entry.addr, 16);
    crate::boot::serial::write_str_nowait(" data=0x");
    b13d13_hex(u64::from(entry.data), 8);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn b13d14_note_msix_fire(n: &Nvme, iv: u8, sent: bool) {
    if !b13d13_win_trace() {
        return;
    }
    let seen = B13D14_MSIX_FIRE_N.fetch_add(1, Ordering::AcqRel);
    if seen >= 8 {
        return;
    }
    let i = iv as usize;
    let (mask, addr, data) = if i < 4 {
        (n.msix[i].masked, n.msix[i].addr, n.msix[i].data)
    } else {
        (true, 0, 0)
    };
    crate::boot::serial::write_str_nowait("boot: B13-D14 win nvme msix fire iv=");
    b13d13_hex(u64::from(iv), 1);
    crate::boot::serial::write_str_nowait(" ctrl=0x");
    b13d13_hex(u64::from(n.msix_ctrl), 4);
    crate::boot::serial::write_str_nowait(" mask=");
    crate::boot::serial::write_byte_nowait(if mask { b'1' } else { b'0' });
    crate::boot::serial::write_str_nowait(" addr=0x");
    b13d13_hex(addr, 16);
    crate::boot::serial::write_str_nowait(" data=0x");
    b13d13_hex(u64::from(data), 8);
    crate::boot::serial::write_str_nowait(" sent=");
    crate::boot::serial::write_byte_nowait(if sent { b'1' } else { b'0' });
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn msix_table_bytes(n: &Nvme) -> [u8; 64] {
    let mut raw = [0u8; 64];
    for i in 0..4 {
        let at = i * 16;
        raw[at..at + 8].copy_from_slice(&n.msix[i].addr.to_le_bytes());
        raw[at + 8..at + 12].copy_from_slice(&n.msix[i].data.to_le_bytes());
        raw[at + 12] = u8::from(n.msix[i].masked);
    }
    raw
}

fn msix_apply_table_write(n: &mut Nvme, off: u32, bytes: &[u8]) -> IrqBatch {
    let mut irq = IrqBatch::default();
    let start = (off - 0x2000) as usize;
    if start >= 64 || bytes.is_empty() || start + bytes.len() > 64 {
        return irq;
    }
    let mut raw = msix_table_bytes(n);
    raw[start..start + bytes.len()].copy_from_slice(bytes);
    let mut unmasked = [false; 4];
    for i in 0..4 {
        let at = i * 16;
        let was = n.msix[i].masked;
        n.msix[i].addr = u64::from_le_bytes(raw[at..at + 8].try_into().unwrap());
        n.msix[i].data = u32::from_le_bytes(raw[at + 8..at + 12].try_into().unwrap());
        n.msix[i].masked = raw[at + 12] & 1 != 0;
        unmasked[i] = was && !n.msix[i].masked;
    }
    let log_i = (start / 16).min(3);
    let mut shown = 0u128;
    for (k, b) in bytes.iter().enumerate().take(16) {
        shown |= u128::from(*b) << (8 * k);
    }
    b13d14_note_msix_wr(off, bytes.len() as u8, shown, n.msix[log_i]);
    if !n.msix[log_i].masked {
        b13d13_note_msix(n.msix[log_i].addr, n.msix[log_i].data);
    }
    for i in 0..4 {
        if unmasked[i]
            && n.pba & (1 << i) != 0
            && (n.msix_ctrl & MSIX_EN) != 0
            && (n.msix_ctrl & MSIX_FM) == 0
        {
            irq.merge(fire_msix(n, i as u8));
        }
    }
    irq
}

fn b13d13_note_msix(addr: u64, data: u32) {
    if !b13d13_win_trace() {
        return;
    }
    let seen = B13D13_MSIX_N.fetch_add(1, Ordering::AcqRel);
    if seen >= 8 {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B13-D13 win nvme msix addr=0x");
    b13d13_hex(addr, 16);
    crate::boot::serial::write_str_nowait(" data=0x");
    b13d13_hex(u64::from(data), 8);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn b13d13_note_admin(sqe: Sqe, sct: u8, sc: u8, dw0: u32) {
    if !b13d13_win_trace() {
        return;
    }
    let seen = B13D13_ADM_N.fetch_add(1, Ordering::AcqRel);
    if seen >= 24 {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B13-D13 win nvme adm opc=0x");
    b13d13_hex(u64::from(sqe.opc), 2);
    crate::boot::serial::write_str_nowait(" cdw10=0x");
    b13d13_hex(u64::from(sqe.cdw10), 8);
    crate::boot::serial::write_str_nowait(" cdw11=0x");
    b13d13_hex(u64::from(sqe.cdw11), 8);
    crate::boot::serial::write_str_nowait(" -> sct=");
    b13d13_hex(u64::from(sct), 1);
    crate::boot::serial::write_str_nowait(" sc=");
    b13d13_hex(u64::from(sc), 2);
    crate::boot::serial::write_str_nowait(" dw0=0x");
    b13d13_hex(u64::from(dw0), 8);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn b13d13_note_io(qid: u16, sqe: Sqe, sct: u8, sc: u8) {
    if !b13d13_win_trace() {
        return;
    }
    let seen = B13D13_IO_N.fetch_add(1, Ordering::AcqRel);
    if seen >= 4 {
        return;
    }
    let lba = u64::from(sqe.cdw10) | (u64::from(sqe.cdw11) << 32);
    let nlb = u64::from(sqe.cdw12 & 0xFFFF) + 1;
    crate::boot::serial::write_str_nowait("boot: B13-D13 win nvme io q=");
    b13d13_hex(u64::from(qid), 1);
    crate::boot::serial::write_str_nowait(" opc=0x");
    b13d13_hex(u64::from(sqe.opc), 2);
    crate::boot::serial::write_str_nowait(" lba=");
    b13d13_hex(lba, 8);
    crate::boot::serial::write_str_nowait(" nlb=");
    b13d13_hex(nlb, 4);
    crate::boot::serial::write_str_nowait(" -> sct=");
    b13d13_hex(u64::from(sct), 1);
    crate::boot::serial::write_str_nowait(" sc=");
    b13d13_hex(u64::from(sc), 2);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn b13d13_note_xlate(qid: u16, gpa: u64) {
    if !b13d13_win_trace() {
        return;
    }
    let seen = B13D13_XLATE_N.fetch_add(1, Ordering::AcqRel);
    if seen >= 8 {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B13-D13 win nvme xlate fail qid=");
    b13d13_hex(u64::from(qid), 1);
    crate::boot::serial::write_str_nowait(" gpa=0x");
    b13d13_hex(gpa, 16);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn pci_bdf_match(addr: u32) -> bool {
    (addr & 0x8000_0000) != 0
        && ((addr >> 16) & 0xFF) == 0
        && ((addr >> 11) & 0x1F) as u8 == GUEST_NVME_PCI_DEV
        && ((addr >> 8) & 7) as u8 == GUEST_NVME_PCI_FN
}

pub fn pci_write_addr(addr: u32) {
    with_nvme(|n| n.pci_addr = addr);
}

pub fn pci_read_addr() -> u32 {
    with_nvme(|n| n.pci_addr)
}

pub fn pci_selects(addr: u32) -> bool {
    enabled() && pci_bdf_match(addr)
}

fn shift_cfg(dword: u32, off: u8, size: u8) -> u32 {
    let shifted = dword >> ((off & 3) * 8);
    match size {
        1 => shifted & 0xFF,
        2 => shifted & 0xFFFF,
        _ => shifted,
    }
}

fn cfg_dword(n: &Nvme, off: u8) -> u32 {
    match off {
        0x00 => u32::from(GUEST_NVME_VENDOR) | (u32::from(GUEST_NVME_DEVICE) << 16),
        0x04 => {
            let mut st = 0x0010u16;
            if n.intx {
                st |= 0x0008;
            }
            u32::from(n.pci_cmd) | (u32::from(st) << 16)
        }
        0x08 => 0x0108_0202,
        0x0C => 0,
        0x10 => {
            if n.bar0_probing {
                GUEST_NVME_BAR0_MASK | 0x04
            } else {
                (n.bar_lo & GUEST_NVME_BAR0_MASK) | 0x04
            }
        }
        0x14 => {
            if n.bar1_probing {
                0xFFFF_FFFF
            } else {
                n.bar_hi
            }
        }
        0x2C => u32::from(GUEST_NVME_VENDOR) | (u32::from(GUEST_NVME_DEVICE) << 16),
        0x34 => 0x40,
        0x3C => u32::from(n.irq_line) | 0x0000_0100,
        0x40 => 0x0003_5001,
        0x44 => u32::from(n.pmcsr),
        0x50 => (u32::from(n.msix_ctrl | 0x0003) << 16) | 0x6011,
        0x54 => 0x0000_2000,
        0x58 => 0x0000_3000,
        0x60 => 0x0002_0010,
        0x64 => 0,
        0x68 => u32::from(n.devctl),
        0x6C => 0x0003_FC43,
        0x70 => 0x0043_0000 | u32::from(n.lnkctl),
        0x84 => 0x0000_0010,
        _ => 0,
    }
}

pub fn pci_read_data(port: u16, size: u8) -> u32 {
    with_nvme(|n| {
        if !enabled() || !pci_bdf_match(n.pci_addr) {
            return 0xFFFF_FFFF;
        }
        let off = crate::devices::guest_platform::pci_cfg_offset(n.pci_addr, port);
        shift_cfg(cfg_dword(n, off & 0xFC), off, size)
    })
}

fn cfg_write_bytes(n: &mut Nvme, off: u8, size: u8, val: u32) -> IrqBatch {
    let mut batch = IrqBatch::default();
    if write_u16_cfg(&mut n.pci_cmd, 0x04, off, size, val) {
        n.pci_cmd &= PCI_CMD_MASK;
        batch.merge(reeval_intx(n));
    }
    if size == 4 && off == 0x10 {
        if (val & GUEST_NVME_BAR0_MASK) == GUEST_NVME_BAR0_MASK {
            n.bar0_probing = true;
        } else {
            n.bar0_probing = false;
            n.bar_lo = val & GUEST_NVME_BAR0_MASK;
        }
    }
    if size == 4 && off == 0x14 {
        if val == 0xFFFF_FFFF {
            n.bar1_probing = true;
        } else {
            n.bar1_probing = false;
            n.bar_hi = val;
        }
    }
    if off <= 0x3C && off.saturating_add(size) > 0x3C {
        n.irq_line = (val >> ((0x3C - off) * 8)) as u8;
    }
    if off <= 0x44 && off.saturating_add(size) > 0x44 {
        let ps = ((val >> ((0x44 - off) * 8)) as u16) & 3;
        n.pmcsr = (n.pmcsr & !3) | ps | 0x0008;
    }
    let _ = write_u16_cfg(&mut n.devctl, 0x68, off, size, val);
    let _ = write_u16_cfg(&mut n.lnkctl, 0x70, off, size, val);
    let mut ctrl = n.msix_ctrl;
    if write_u16_cfg(&mut ctrl, 0x52, off, size, val) {
        let old = n.msix_ctrl;
        n.msix_ctrl = ctrl & (MSIX_EN | MSIX_FM | 0x0003);
        if (old & MSIX_EN) != 0 && (n.msix_ctrl & MSIX_EN) == 0 {
            n.pba = 0;
        }
        batch.merge(reeval_intx(n));
        let enabled_now = (old & MSIX_EN) == 0 && (n.msix_ctrl & MSIX_EN) != 0;
        let unmasked_fn = (n.msix_ctrl & MSIX_FM) == 0 && (old & MSIX_FM) != 0;
        if (n.msix_ctrl & MSIX_EN) != 0 && (n.msix_ctrl & MSIX_FM) == 0 && (enabled_now || unmasked_fn)
        {
            flush_msix(n, &mut batch);
        }
        b13d13_note_msix_ctrl(n);
    }
    batch
}

pub fn pci_write_data(port: u16, size: u8, val: u32) {
    let irq = with_nvme(|n| {
        if !enabled() || !pci_bdf_match(n.pci_addr) {
            return IrqBatch::default();
        }
        let off = crate::devices::guest_platform::pci_cfg_offset(n.pci_addr, port);
        cfg_write_bytes(n, off, size, val)
    });
    apply_irq(irq);
}

pub fn bar_gpa() -> Option<u64> {
    with_nvme(|n| {
        if !enabled() || n.bar0_probing || n.bar1_probing || (n.bar_lo == 0 && n.bar_hi == 0) {
            None
        } else {
            Some((u64::from(n.bar_hi) << 32) | u64::from(n.bar_lo & GUEST_NVME_BAR0_MASK))
        }
    })
}

pub fn covers(gpa: u64) -> bool {
    match bar_gpa() {
        Some(b) => gpa >= b && gpa < b + GUEST_NVME_BAR0_SIZE,
        None => false,
    }
}

pub fn is_nvme_bar_2m_gpa(gpa: u64) -> bool {
    match bar_gpa() {
        Some(b) if b < 0x1_0000_0000 => (gpa & !0x1F_FFFF) == (b & !0x1F_FFFF),
        _ => false,
    }
}

fn any_cq_pending(n: &Nvme) -> bool {
    n.cq.iter().any(|c| c.active && c.ien && c.head != c.tail)
}

fn reeval_intx(n: &mut Nvme) -> IrqBatch {
    let mut batch = IrqBatch::default();
    if (n.msix_ctrl & MSIX_EN) != 0 {
        if n.intx {
            n.intx = false;
            batch.intx = Some(false);
        }
        return batch;
    }
    let want = (n.pci_cmd & 0x0400) == 0 && (n.intms & 1) == 0 && any_cq_pending(n);
    if want && !n.intx {
        n.intx = true;
        batch.intx = Some(true);
    } else if !want && n.intx {
        n.intx = false;
        batch.intx = Some(false);
    }
    batch
}

fn fire_msix(n: &mut Nvme, iv: u8) -> IrqBatch {
    let mut batch = IrqBatch::default();
    let i = iv as usize;
    if i >= 4 {
        b13d14_note_msix_fire(n, iv, false);
        return batch;
    }
    if (n.msix_ctrl & MSIX_FM) != 0 || n.msix[i].masked {
        n.pba |= 1 << i;
        b13d14_note_msix_fire(n, iv, false);
        return batch;
    }
    n.pba &= !(1 << i);
    let vec = (n.msix[i].data & 0xFF) as u8;
    if (n.msix[i].addr & !0xF_FFFF) != 0xFEE0_0000 || vec < 32 {
        b13d14_note_msix_fire(n, iv, false);
        return batch;
    }
    batch.push_msix(n.msix[i].addr, vec);
    b13d14_note_msix_fire(n, iv, true);
    batch
}

fn flush_msix(n: &mut Nvme, batch: &mut IrqBatch) {
    let bits = n.pba;
    for i in 0..4u8 {
        if bits & (1 << i) != 0 && !n.msix[i as usize].masked {
            batch.merge(fire_msix(n, i));
        }
    }
}

fn mmio_read_u32(n: &Nvme, off: u32) -> u32 {
    match off {
        0x0000 => 0x1401_00FF,
        0x0004 => 0x0000_0020,
        0x0008 => 0x0001_0400,
        0x000C | 0x0010 => n.intms,
        0x0014 => n.cc,
        0x001C => n.csts,
        0x0024 => n.aqa,
        0x0028 => n.asq as u32,
        0x002C => (n.asq >> 32) as u32,
        0x0030 => n.acq as u32,
        0x0034 => (n.acq >> 32) as u32,
        0x2000..=0x203F => {
            let i = ((off - 0x2000) / 16) as usize;
            let b = (off - 0x2000) % 16;
            let e = n.msix[i];
            match b {
                0 => e.addr as u32,
                4 => (e.addr >> 32) as u32,
                8 => e.data,
                _ => u32::from(e.masked),
            }
        }
        0x3000 => u32::from(n.pba),
        0x3004 => 0,
        _ => 0,
    }
}

pub fn mmio_read_sse(gpa: u64, size: u8) -> u128 {
    if size != 4 && size != 8 && size != 16 {
        return 0;
    }
    let Some(bar) = bar_gpa() else {
        return 0;
    };
    if gpa < bar || gpa + u64::from(size) > bar + GUEST_NVME_BAR0_SIZE {
        return 0;
    }
    let mut v = 0u128;
    let mut i = 0u8;
    while i < size {
        v |= u128::from(mmio_read(gpa + u64::from(i), 1) as u8) << (8 * u32::from(i));
        i += 1;
    }
    v
}

pub fn mmio_write_sse(gpa: u64, size: u8, val: u128) -> Option<u16> {
    if size != 4 && size != 8 && size != 16 {
        return None;
    }
    let bar = bar_gpa()?;
    if gpa < bar || gpa + u64::from(size) > bar + GUEST_NVME_BAR0_SIZE {
        return None;
    }
    let off = (gpa - bar) as u32;
    if off >= 0x2000 && off + u32::from(size) <= 0x2040 {
        let bytes = val.to_le_bytes();
        let irq = with_nvme(|n| msix_apply_table_write(n, off, &bytes[..size as usize]));
        apply_irq(irq);
        return None;
    }
    let mut drain = None;
    let mut at = 0u8;
    while at < size {
        let chunk = (size - at).min(8);
        let mut word = 0u64;
        let mut i = 0u8;
        while i < chunk {
            word |= u64::from(((val >> (8 * u32::from(at + i))) & 0xFF) as u8) << (8 * u32::from(i));
            i += 1;
        }
        if let Some(qid) = mmio_write(gpa + u64::from(at), chunk, word) {
            drain = Some(qid);
        }
        at += chunk;
    }
    drain
}

pub fn mmio_read(gpa: u64, size: u8) -> u64 {
    let Some(bar) = bar_gpa() else {
        return 0;
    };
    if gpa < bar || gpa + u64::from(size) > bar + GUEST_NVME_BAR0_SIZE {
        return 0;
    }
    let off = (gpa - bar) as u32;
    with_nvme(|n| {
        let mut v = 0u64;
        let mut i = 0u8;
        while i < size {
            let o = off + u32::from(i);
            let d = mmio_read_u32(n, o & !3);
            v |= u64::from((d >> ((o & 3) * 8)) as u8) << (8 * i);
            i += 1;
        }
        v
    })
}

fn q_ok(size: u16) -> bool {
    (2..=QMAX).contains(&size)
}

fn enable_ctrl(n: &mut Nvme) -> bool {
    let mps = (n.cc >> 7) & 0xF;
    let css = (n.cc >> 4) & 7;
    let asqs = ((n.aqa & 0xFFF) + 1) as u16;
    let acqs = (((n.aqa >> 16) & 0xFFF) + 1) as u16;
    if mps != 0 || css != 0 || n.asq == 0 || n.acq == 0 || n.asq & 0xFFF != 0 || n.acq & 0xFFF != 0
    {
        return false;
    }
    if !(2..=4096).contains(&asqs) || !(2..=4096).contains(&acqs) {
        return false;
    }
    n.sq[0] = Sq {
        base: n.asq,
        size: asqs,
        head: 0,
        tail: 0,
        cqid: 0,
        active: true,
    };
    n.cq[0] = Cq {
        base: n.acq,
        size: acqs,
        head: 0,
        tail: 0,
        phase: true,
        iv: 0,
        ien: true,
        active: true,
    };
    n.csts = (n.csts & !0x0D) | 1;
    true
}

fn disable_ctrl(n: &mut Nvme) -> IrqBatch {
    bump_reset_gen();
    orphan_all_inflight();
    n.csts &= !0x0D;
    for i in 0..MAX_Q {
        n.sq[i].active = false;
        n.cq[i].active = false;
    }
    n.sq[0].head = 0;
    n.sq[0].tail = 0;
    n.cq[0].head = 0;
    n.cq[0].tail = 0;
    n.cq[0].phase = true;
    n.intms = 0;
    n.aer_n = 0;
    NVME_RECHECK_MASK.store(0, Ordering::Release);
    reeval_intx(n)
}

/// MMIO write. `Some(qid)` means the caller must drain that SQ outside the lock.
pub fn mmio_write(gpa: u64, size: u8, val: u64) -> Option<u16> {
    let bar = bar_gpa()?;
    if gpa < bar || gpa + u64::from(size) > bar + GUEST_NVME_BAR0_SIZE {
        return None;
    }
    let off = (gpa - bar) as u32;
    let mut drain = None;
    let irq = with_nvme(|n| {
        let mut irq = IrqBatch::default();
        if (0x1000..0x1000 + 8 * MAX_Q as u32).contains(&off)
            && (size == 2 || size == 4)
            && (off & 3) == 0
        {
            let qid = ((off - 0x1000) / 8) as usize;
            let tail = (off - 0x1000) % 8 == 0;
            let v = val as u16;
            if tail {
                if n.sq[qid].active && v < n.sq[qid].size {
                    n.sq[qid].tail = v;
                    drain = Some(qid as u16);
                }
            } else if n.cq[qid].active && v < n.cq[qid].size {
                n.cq[qid].head = v;
                irq = reeval_intx(n);
            }
            return irq;
        }
        if (0x2000..0x2040).contains(&off) && matches!(size, 1 | 2 | 4 | 8) {
            let bytes = val.to_le_bytes();
            irq = msix_apply_table_write(n, off, &bytes[..size as usize]);
            return irq;
        }
        match off {
            0x000C => {
                n.intms |= val as u32;
                irq = reeval_intx(n);
            }
            0x0010 => {
                n.intms &= !(val as u32);
                irq = reeval_intx(n);
            }
            0x0014 => {
                let old = n.cc;
                n.cc = val as u32;
                let was = old & 1;
                let now = n.cc & 1;
                if was == 0 && now == 1 {
                    let _ = enable_ctrl(n);
                } else if was == 1 && now == 0 {
                    irq = disable_ctrl(n);
                }
                if (n.cc & 1) != 0 && ((n.cc >> 14) & 3) != 0 {
                    n.csts = (n.csts & !0x0C) | 0x08;
                }
                b13d13_note_cc(n);
            }
            0x0024 => n.aqa = val as u32,
            0x0028 => {
                n.asq = if size == 8 {
                    val & !0xFFF
                } else {
                    (n.asq & !0xFFFF_FFFF) | u64::from((val as u32) & !0xFFF)
                };
            }
            0x002C => n.asq = (n.asq & 0xFFFF_FFFF) | ((val & 0xFFFF_FFFF) << 32),
            0x0030 => {
                n.acq = if size == 8 {
                    val & !0xFFF
                } else {
                    (n.acq & !0xFFFF_FFFF) | u64::from((val as u32) & !0xFFF)
                };
            }
            0x0034 => n.acq = (n.acq & 0xFFFF_FFFF) | ((val & 0xFFFF_FFFF) << 32),
            _ => {}
        }
        irq
    });
    apply_irq(irq);
    drain
}

fn read_bytes(translate: &impl Fn(u64) -> Option<u64>, gpa: u64, dst: &mut [u8]) -> bool {
    let mut done = 0usize;
    while done < dst.len() {
        let g = gpa.wrapping_add(done as u64);
        let Some(hpa) = translate(g) else {
            return false;
        };
        let take = (dst.len() - done).min((PAGE - (g & 0xFFF)) as usize);
        if take == 0 {
            return false;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(hpa as *const u8, dst[done..].as_mut_ptr(), take);
        }
        done += take;
    }
    true
}

fn write_bytes(translate: &impl Fn(u64) -> Option<u64>, gpa: u64, src: &[u8]) -> bool {
    let mut done = 0usize;
    while done < src.len() {
        let g = gpa.wrapping_add(done as u64);
        let Some(hpa) = translate(g) else {
            return false;
        };
        let take = (src.len() - done).min((PAGE - (g & 0xFFF)) as usize);
        if take == 0 {
            return false;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(src[done..].as_ptr(), hpa as *mut u8, take);
        }
        done += take;
    }
    true
}

fn read_u64(translate: &impl Fn(u64) -> Option<u64>, gpa: u64) -> Option<u64> {
    let mut b = [0u8; 8];
    if read_bytes(translate, gpa, &mut b) {
        Some(u64::from_le_bytes(b))
    } else {
        None
    }
}

/// Resolve PRP1/PRP2 into at most 17 segments. `Err` is `(sct, sc)`.
pub fn resolve_prps(
    translate: &impl Fn(u64) -> Option<u64>,
    prp1: u64,
    prp2: u64,
    bytes: usize,
) -> Result<([(u64, usize); 17], usize), (u8, u8)> {
    let mut segs = [(0u64, 0usize); 17];
    if bytes == 0 {
        return Ok((segs, 0));
    }
    let first = (PAGE - (prp1 & 0xFFF)) as usize;
    let n0 = bytes.min(first);
    segs[0] = (prp1, n0);
    let mut n = 1usize;
    let mut left = bytes - n0;
    if left == 0 {
        return Ok((segs, n));
    }
    if left <= PAGE as usize {
        if prp2 & 0xFFF != 0 {
            return Err((0, 0x13));
        }
        segs[1] = (prp2, left);
        return Ok((segs, 2));
    }
    if prp2 & 7 != 0 {
        return Err((0, 0x13));
    }
    let mut list = prp2;
    let mut chains = 0u8;
    while left > 0 {
        if n >= 17 {
            return Err((0, 0x13));
        }
        let page_off = list & 0xFFF;
        if page_off == 0xFF8 && left > PAGE as usize {
            let Some(next) = read_u64(translate, list) else {
                return Err((0, 0x04));
            };
            if next & 0xFFF != 0 {
                return Err((0, 0x13));
            }
            chains = chains.saturating_add(1);
            if chains > 4 {
                return Err((0, 0x13));
            }
            list = next;
            continue;
        }
        let Some(entry) = read_u64(translate, list) else {
            return Err((0, 0x04));
        };
        if entry & 0xFFF != 0 {
            return Err((0, 0x13));
        }
        let take = left.min(PAGE as usize);
        segs[n] = (entry, take);
        n += 1;
        left -= take;
        list = list.wrapping_add(8);
    }
    Ok((segs, n))
}

fn copy_to_prps(
    translate: &impl Fn(u64) -> Option<u64>,
    segs: &[(u64, usize)],
    n: usize,
    src: &[u8],
) -> bool {
    let mut at = 0usize;
    for i in 0..n {
        let (gpa, len) = segs[i];
        if !write_bytes(translate, gpa, &src[at..at + len]) {
            return false;
        }
        at += len;
    }
    true
}

fn copy_from_prps(
    translate: &impl Fn(u64) -> Option<u64>,
    segs: &[(u64, usize)],
    n: usize,
    dst: &mut [u8],
) -> bool {
    let mut at = 0usize;
    for i in 0..n {
        let (gpa, len) = segs[i];
        if !read_bytes(translate, gpa, &mut dst[at..at + len]) {
            return false;
        }
        at += len;
    }
    true
}

fn status_dword(sct: u8, sc: u8, phase: bool, cid: u16) -> u32 {
    let st = (u32::from(sct) << 8) | u32::from(sc);
    (st << 17) | (u32::from(phase) << 16) | u32::from(cid)
}

fn nguid() -> [u8; 16] {
    let key = crate::raynu_f::nvram::active_disk_owner_key();
    let slot = slot::current() as u64;
    let mut g = [0u8; 16];
    g[..8].copy_from_slice(&key.to_le_bytes());
    g[8..].copy_from_slice(&(slot + 1).to_le_bytes());
    if g.iter().all(|&b| b == 0) {
        g[0] = 1;
    }
    g
}

fn fill_identify_ctrl(buf: &mut [u8]) {
    buf.fill(0);
    buf[0..2].copy_from_slice(&GUEST_NVME_VENDOR.to_le_bytes());
    buf[2..4].copy_from_slice(&GUEST_NVME_VENDOR.to_le_bytes());
    let mut sn = [b' '; 20];
    let key = crate::raynu_f::nvram::active_disk_owner_key();
    let s = slot::current();
    let txt = [
        b'R',
        b'N',
        b'V',
        b'M',
        b'0' + (s as u8),
        b'-',
        hex_digit((key >> 4) as u8),
        hex_digit(key as u8),
    ];
    sn[..8].copy_from_slice(&txt);
    buf[4..24].copy_from_slice(&sn);
    let mn = b"RayNu-V Virtual NVMe Controller         ";
    buf[24..64].copy_from_slice(mn);
    buf[64..72].copy_from_slice(b"1.0     ");
    buf[77] = 4; // MDTS
    buf[78..80].copy_from_slice(&1u16.to_le_bytes());
    buf[80..84].copy_from_slice(&0x0001_0400u32.to_le_bytes());
    buf[111] = 1; // CNTRLTYPE: I/O controller
    buf[258] = 3; // ACL
    buf[259] = 3; // AERL
    buf[260] = 0x02; // FRMW
    buf[261] = 0x06; // LPA: Commands Supported and Effects, extended Get Log Page
    buf[262] = 3; // ELPE: 4 error log entries
    buf[263] = 0; // NPSS
    buf[512] = 0x66;
    buf[513] = 0x44;
    buf[516..520].copy_from_slice(&1u32.to_le_bytes()); // NN
    buf[520..522].copy_from_slice(&0u16.to_le_bytes()); // ONCS
    buf[525] = 0x01; // VWC
    let nqn = match slot::current() {
        0 => b"nqn.2026-01.io.raynu:nvme:slot0\0".as_slice(),
        1 => b"nqn.2026-01.io.raynu:nvme:slot1\0".as_slice(),
        2 => b"nqn.2026-01.io.raynu:nvme:slot2\0".as_slice(),
        _ => b"nqn.2026-01.io.raynu:nvme:slot3\0".as_slice(),
    };
    buf[768..768 + nqn.len()].copy_from_slice(nqn);
    buf[2048..2050].copy_from_slice(&2500u16.to_le_bytes());
}

fn hex_digit(v: u8) -> u8 {
    let n = v & 0xF;
    if n < 10 {
        b'0' + n
    } else {
        b'A' + (n - 10)
    }
}

fn fill_identify_ns(buf: &mut [u8]) {
    buf.fill(0);
    let sectors = disk_bytes() / 512;
    buf[0..8].copy_from_slice(&sectors.to_le_bytes());
    buf[8..16].copy_from_slice(&sectors.to_le_bytes());
    buf[16..24].copy_from_slice(&sectors.to_le_bytes());
    buf[25] = 0;
    buf[26] = 0;
    buf[104..120].copy_from_slice(&nguid());
    buf[128..132].copy_from_slice(&0x0009_0000u32.to_le_bytes());
}

fn admin_identify(translate: &impl Fn(u64) -> Option<u64>, sqe: Sqe) -> (u32, u8, u8) {
    let cns = sqe.cdw10 & 0xFF;
    {
        let buf = &mut bounce_mut()[..4096];
        buf.fill(0);
        match cns {
            0x01 => fill_identify_ctrl(buf),
            0x00 => {
                if sqe.nsid != 1 {
                    return (0, 0, 0x0B);
                }
                fill_identify_ns(buf);
            }
            0x02 => {
                if sqe.nsid == 0 && disk_bytes() >= 512 {
                    buf[0..4].copy_from_slice(&1u32.to_le_bytes());
                }
            }
            0x03 => {
                if sqe.nsid != 1 {
                    return (0, 0, 0x0B);
                }
                buf[0] = 2;
                buf[1] = 16;
                buf[4..20].copy_from_slice(&nguid());
            }
            _ => return (0, 0, 0x02),
        }
    }
    match resolve_prps(translate, sqe.prp1, sqe.prp2, 4096) {
        Ok((segs, n)) => {
            if copy_to_prps(translate, &segs, n, &bounce_mut()[..4096]) {
                (0, 0, 0)
            } else {
                (0, 0, 0x04)
            }
        }
        Err((sct, sc)) => (0, sct, sc),
    }
}

fn admin_create_cq(sqe: Sqe) -> (u32, u8, u8) {
    let qid = (sqe.cdw10 & 0xFFFF) as u16;
    let qsize_u32 = ((sqe.cdw10 >> 16) & 0xFFFF) + 1;
    let pc = sqe.cdw11 & 1;
    let ien = sqe.cdw11 & 2 != 0;
    let iv_u32 = (sqe.cdw11 >> 16) & 0xFFFF;
    if qid == 0 || qid > MAX_IO_QUEUES {
        return (0, 1, 0x01);
    }
    if !(2..=u32::from(QMAX)).contains(&qsize_u32) {
        return (0, 1, 0x02);
    }
    let qsize = qsize_u32 as u16;
    if pc != 1 || sqe.prp1 == 0 || sqe.prp1 & 0xFFF != 0 {
        return (0, 0, 0x02);
    }
    if iv_u32 >= 4 {
        return (0, 1, 0x08);
    }
    let iv = iv_u32 as u8;
    with_nvme(|n| {
        if n.cq[qid as usize].active {
            return (0, 1, 0x01);
        }
        n.cq[qid as usize] = Cq {
            base: sqe.prp1,
            size: qsize,
            head: 0,
            tail: 0,
            phase: true,
            iv,
            ien,
            active: true,
        };
        (0, 0, 0)
    })
}

fn admin_create_sq(sqe: Sqe) -> (u32, u8, u8) {
    let qid = (sqe.cdw10 & 0xFFFF) as u16;
    let qsize_u32 = ((sqe.cdw10 >> 16) & 0xFFFF) + 1;
    let pc = sqe.cdw11 & 1;
    let cqid = ((sqe.cdw11 >> 16) & 0xFFFF) as u16;
    if qid == 0 || qid > MAX_IO_QUEUES {
        return (0, 1, 0x01);
    }
    if !(2..=u32::from(QMAX)).contains(&qsize_u32) {
        return (0, 1, 0x02);
    }
    let qsize = qsize_u32 as u16;
    if pc != 1 || sqe.prp1 == 0 || sqe.prp1 & 0xFFF != 0 {
        return (0, 0, 0x02);
    }
    if cqid == 0 || cqid > MAX_IO_QUEUES {
        return (0, 1, 0x01);
    }
    with_nvme(|n| {
        if n.sq[qid as usize].active || !n.cq[cqid as usize].active {
            return (0, 1, 0x01);
        }
        n.sq[qid as usize] = Sq {
            base: sqe.prp1,
            size: qsize,
            head: 0,
            tail: 0,
            cqid,
            active: true,
        };
        (0, 0, 0)
    })
}

fn admin_delete_sq(sqe: Sqe) -> (u32, u8, u8) {
    let qid = (sqe.cdw10 & 0xFFFF) as usize;
    if qid == 0 || qid > MAX_IO_QUEUES as usize {
        return (0, 1, 0x01);
    }
    let out = with_nvme(|n| {
        if !n.sq[qid].active {
            return (0, 1, 0x01);
        }
        n.sq[qid].active = false;
        (0, 0, 0)
    });
    if out.2 == 0 {
        orphan_inflight(|e| e.sqid as usize == qid);
        crate::mgmt::guest_quota::drop_deferred(crate::mgmt::guest_quota::q_nvme(qid));
    }
    out
}

fn admin_delete_cq(sqe: Sqe) -> (u32, u8, u8) {
    let qid = (sqe.cdw10 & 0xFFFF) as usize;
    if qid == 0 || qid > MAX_IO_QUEUES as usize {
        return (0, 1, 0x01);
    }
    let out = with_nvme(|n| {
        if !n.cq[qid].active {
            return (0, 1, 0x01);
        }
        if n.sq.iter().any(|s| s.active && s.cqid as usize == qid) {
            return (0, 1, 0x0C);
        }
        n.cq[qid].active = false;
        (0, 0, 0)
    });
    if out.2 == 0 {
        orphan_inflight(|e| e.cqid as usize == qid);
    }
    out
}

fn admin_features(sqe: Sqe, set: bool) -> (u32, u8, u8) {
    let fid = (sqe.cdw10 & 0xFF) as usize;
    if fid == 0x07 {
        return (0x0003_0003, 0, 0);
    }
    if ![0x01, 0x02, 0x04, 0x05, 0x06, 0x08, 0x09, 0x0A, 0x0B].contains(&(fid as u8)) {
        return (0, 0, 0x02);
    }
    with_nvme(|n| {
        if set {
            n.feat[fid] = sqe.cdw11;
            if fid == 0x06 {
                n.feat[fid] = 1;
            }
        }
        (n.feat[fid], 0, 0)
    })
}

fn admin_log(translate: &impl Fn(u64) -> Option<u64>, sqe: Sqe) -> (u32, u8, u8) {
    let lid = sqe.cdw10 & 0xFF;
    let numd = (u64::from(sqe.cdw11 & 0xFFFF) << 16) | u64::from((sqe.cdw10 >> 16) & 0xFFFF);
    let len = ((numd + 1).saturating_mul(4)).min(4096) as usize;
    let lpo = u64::from(sqe.cdw12) | (u64::from(sqe.cdw13) << 32);
    if lpo >= 4096 {
        return (0, 0, 0x02);
    }
    {
        let page = &mut bounce_mut()[..4096];
        page.fill(0);
        match lid {
            0x01 => {}
            0x02 => {
                page[1] = 0x2C;
                page[2] = 0x01;
            }
            0x03 => {
                page[0] = 0x01;
                page[8..16].copy_from_slice(b"1.0     ");
            }
            0x04 => {}
            0x05 => {
                const ADMIN: [u8; 11] = [
                    0x00, 0x01, 0x02, 0x04, 0x05, 0x06, 0x08, 0x09, 0x0A, 0x0C, 0x18,
                ];
                for opc in ADMIN {
                    let at = usize::from(opc) * 4;
                    page[at] = 1;
                }
                for opc in [0x00u8, 0x01, 0x02] {
                    let at = 1024 + usize::from(opc) * 4;
                    page[at] = 1;
                }
            }
            0x06 => {}
            _ => return (0, 0, 0x02),
        }
    }
    let off = lpo as usize;
    let take = len.min(4096 - off);
    match resolve_prps(translate, sqe.prp1, sqe.prp2, take) {
        Ok((segs, n)) => {
            if copy_to_prps(translate, &segs, n, &bounce_mut()[off..off + take]) {
                (0, 0, 0)
            } else {
                (0, 0, 0x04)
            }
        }
        Err((sct, sc)) => (0, sct, sc),
    }
}

fn admin_aer(sqe: Sqe, sq_head: u16) -> Option<(u32, u8, u8)> {
    with_nvme(|n| {
        if n.aer_n >= 4 {
            Some((0, 1, 0x05))
        } else {
            n.aer[n.aer_n as usize] = Aer {
                cid: sqe.cid,
                sq_head,
            };
            n.aer_n += 1;
            None
        }
    })
}

enum IoRw {
    Done(u32, u8, u8),
    Pending,
}

fn io_rw(
    translate: &impl Fn(u64) -> Option<u64>,
    sqe: Sqe,
    write: bool,
    sqid: u16,
    sq_head: u16,
    cqid: u16,
) -> Result<IoRw, DrainStep> {
    if sqe.nsid != 1 {
        return Ok(IoRw::Done(0, 0, 0x0B));
    }
    let slba = u64::from(sqe.cdw10) | (u64::from(sqe.cdw11) << 32);
    let nlb = u64::from(sqe.cdw12 & 0xFFFF) + 1;
    let bytes = (nlb as usize).saturating_mul(512);
    if bytes > MAX_XFER_BYTES {
        return Ok(IoRw::Done(0, 0, 0x02));
    }
    let total = disk_bytes() / 512;
    if slba.checked_add(nlb).map(|e| e > total).unwrap_or(true) {
        return Ok(IoRw::Done(0, 0, 0x80));
    }
    let (segs, n) = match resolve_prps(translate, sqe.prp1, sqe.prp2, bytes) {
        Ok(v) => v,
        Err((sct, sc)) => return Ok(IoRw::Done(0, sct, sc)),
    };
    let off = slba.saturating_mul(512);
    if !crate::mgmt::guest_quota::disk_admit(
        crate::mgmt::guest_quota::q_nvme(sqid as usize),
        write,
        bytes as u64,
    ) {
        // B18: put the command back at the head of its queue.
        with_nvme(|n| {
            let q = &mut n.sq[sqid as usize];
            q.head = if sq_head == 0 { q.size.saturating_sub(1) } else { sq_head - 1 };
        });
        return Err(DrainStep::Deferred);
    }
    if write {
        if !copy_from_prps(translate, &segs, n, &mut bounce_mut()[..bytes]) {
            return Ok(IoRw::Done(0, 0, 0x04));
        }
    }
    if nvme_async_ready() && crate::mgmt::thin_store::guest_thin_off().is_none() {
        let _ = poll_completions(translate);
        match try_async_rw(off, bytes, write, &segs, n, sqid, cqid, sqe.cid) {
            Some(true) => return Ok(IoRw::Pending),
            Some(false) => {
                let _ = poll_completions(translate);
                if try_async_rw(off, bytes, write, &segs, n, sqid, cqid, sqe.cid) == Some(true)
                {
                    return Ok(IoRw::Pending);
                }
            }
            None => {}
        }
    }
    if write {
        let (ok, state) = outside_guest_lock(|| backing_write(off, &bounce_mut()[..bytes]));
        if let Some(step) = io_state_step(state) {
            return Err(step);
        }
        if !ok {
            return Ok(IoRw::Done(0, 0, 0x04));
        }
    } else {
        let (ok, state) = outside_guest_lock(|| backing_read(off, &mut bounce_mut()[..bytes]));
        if let Some(step) = io_state_step(state) {
            return Err(step);
        }
        if !ok {
            return Ok(IoRw::Done(0, 0, 0x04));
        }
        if !copy_to_prps(translate, &segs, n, &bounce_mut()[..bytes]) {
            return Ok(IoRw::Done(0, 0, 0x04));
        }
    }
    Ok(IoRw::Done(0, 0, 0))
}

fn fetch_sqe(translate: &impl Fn(u64) -> Option<u64>, qid: usize) -> Option<(Sqe, u16, u16)> {
    let (base, head, tail, size, cqid) = with_nvme(|n| {
        let q = n.sq[qid];
        (q.base, q.head, q.tail, q.size, q.cqid)
    });
    if size == 0 || head == tail {
        return None;
    }
    let mut raw = [0u8; 64];
    let gpa = base + u64::from(head) * SQE;
    if !read_bytes(translate, gpa, &mut raw) {
        b13d13_note_xlate(qid as u16, gpa);
        return None;
    }
    let sqe = Sqe {
        opc: raw[0],
        cid: u16::from_le_bytes([raw[2], raw[3]]),
        nsid: u32::from_le_bytes(raw[4..8].try_into().unwrap()),
        prp1: u64::from_le_bytes(raw[24..32].try_into().unwrap()),
        prp2: u64::from_le_bytes(raw[32..40].try_into().unwrap()),
        cdw10: u32::from_le_bytes(raw[40..44].try_into().unwrap()),
        cdw11: u32::from_le_bytes(raw[44..48].try_into().unwrap()),
        cdw12: u32::from_le_bytes(raw[48..52].try_into().unwrap()),
        cdw13: u32::from_le_bytes(raw[52..56].try_into().unwrap()),
    };
    let next = if head + 1 == size { 0 } else { head + 1 };
    with_nvme(|n| n.sq[qid].head = next);
    Some((sqe, next, cqid))
}

fn write_cqe(
    translate: &impl Fn(u64) -> Option<u64>,
    cqid: u16,
    sqid: u16,
    sq_head: u16,
    dw0: u32,
    sct: u8,
    sc: u8,
    cid: u16,
) -> Option<IrqBatch> {
    let (base, tail, size, phase, iv, ien, active) = with_nvme(|n| {
        let c = n.cq[cqid as usize];
        (c.base, c.tail, c.size, c.phase, c.iv, c.ien, c.active)
    });
    if !active || size == 0 {
        return Some(IrqBatch::default());
    }
    let mut raw = [0u8; 16];
    raw[0..4].copy_from_slice(&dw0.to_le_bytes());
    raw[8..12].copy_from_slice(&((u32::from(sqid) << 16) | u32::from(sq_head)).to_le_bytes());
    raw[12..16].copy_from_slice(&status_dword(sct, sc, phase, cid).to_le_bytes());
    let gpa = base + u64::from(tail) * CQE;
    if !write_bytes(translate, gpa, &raw) {
        b13d13_note_xlate(cqid, gpa);
        return None;
    }
    let next = if tail + 1 == size { 0 } else { tail + 1 };
    Some(with_nvme(|n| {
        n.cq[cqid as usize].tail = next;
        if next == 0 {
            n.cq[cqid as usize].phase = !phase;
        }
        if (n.msix_ctrl & MSIX_EN) != 0 {
            if ien {
                fire_msix(n, iv)
            } else {
                IrqBatch::default()
            }
        } else {
            reeval_intx(n)
        }
    }))
}

fn process_one(
    translate: &impl Fn(u64) -> Option<u64>,
    qid: usize,
    sqe: Sqe,
    sq_head: u16,
    cqid: u16,
) -> DrainStep {
    if qid == 0 {
        if sqe.opc == 0x0C {
            if admin_aer(sqe, sq_head).is_none() {
                b13d13_note_admin(sqe, 0, 0, 0);
                return DrainStep::Done;
            }
            let (dw0, sct, sc) = (0, 1, 0x05);
            b13d13_note_admin(sqe, sct, sc, dw0);
            return finish(translate, cqid, 0, sq_head, dw0, sct, sc, sqe.cid);
        }
        let (dw0, sct, sc) = match sqe.opc {
            0x06 => admin_identify(translate, sqe),
            0x05 => admin_create_cq(sqe),
            0x01 => admin_create_sq(sqe),
            0x00 => admin_delete_sq(sqe),
            0x04 => admin_delete_cq(sqe),
            0x09 => admin_features(sqe, true),
            0x0A => admin_features(sqe, false),
            0x02 => admin_log(translate, sqe),
            0x08 => (1, 0, 0),
            0x18 => (0, 0, 0),
            _ => (0, 0, 0x01),
        };
        b13d13_note_admin(sqe, sct, sc, dw0);
        finish(translate, cqid, 0, sq_head, dw0, sct, sc, sqe.cid)
    } else {
        let result = match sqe.opc {
            0x00 => {
                if sqe.nsid != 1 {
                    Ok(IoRw::Done(0, 0, 0x0B))
                } else {
                    if let Some(step) = wait_inflight_writes(translate) {
                        return step;
                    }
                    let (ok, state) = outside_guest_lock(backing_flush);
                    if let Some(step) = io_state_step(state) {
                        Err(step)
                    } else if ok {
                        Ok(IoRw::Done(0, 0, 0))
                    } else {
                        Ok(IoRw::Done(0, 0, 0x04))
                    }
                }
            }
            0x02 => io_rw(translate, sqe, false, qid as u16, sq_head, cqid),
            0x01 => io_rw(translate, sqe, true, qid as u16, sq_head, cqid),
            _ => Ok(IoRw::Done(0, 0, 0x01)),
        };
        match result {
            Err(o) => o,
            Ok(IoRw::Pending) => DrainStep::Done,
            Ok(IoRw::Done(dw0, sct, sc)) => {
                b13d13_note_io(qid as u16, sqe, sct, sc);
                finish(translate, cqid, qid as u16, sq_head, dw0, sct, sc, sqe.cid)
            }
        }
    }
}

fn finish(
    translate: &impl Fn(u64) -> Option<u64>,
    cqid: u16,
    sqid: u16,
    sq_head: u16,
    dw0: u32,
    sct: u8,
    sc: u8,
    cid: u16,
) -> DrainStep {
    match write_cqe(translate, cqid, sqid, sq_head, dw0, sct, sc, cid) {
        Some(irq) => {
            apply_irq(irq);
            DrainStep::Done
        }
        None => DrainStep::Done,
    }
}

/// Drain SQ `qid`. Completions discarded after a slot/reset change return [`DrainOutcome::Discarded`].
pub fn drain_sq(qid: u16, translate: impl Fn(u64) -> Option<u64>) -> DrainOutcome {
    if (qid as usize) >= MAX_Q {
        return DrainOutcome::Done;
    }
    let _ = poll_completions(&translate);
    if NVME_IN_FLIGHT.swap(true, Ordering::AcqRel) {
        NVME_RECHECK_MASK.fetch_or(1 << qid, Ordering::AcqRel);
        return DrainOutcome::Done;
    }
    struct ClearFlight;
    impl Drop for ClearFlight {
        fn drop(&mut self) {
            NVME_IN_FLIGHT.store(false, Ordering::Release);
        }
    }
    let _flight = ClearFlight;
    let mut work = 1u16 << qid;
    for _ in 0..8 {
        let mut ctrl_reset = false;
        for q in 0..MAX_Q {
            if work & (1 << q) != 0 {
                while let Some((sqe, head, cqid)) = fetch_sqe(&translate, q) {
                    match process_one(&translate, q, sqe, head, cqid) {
                        DrainStep::SlotDiscarded => return DrainOutcome::Discarded,
                        DrainStep::Deferred => break,
                        DrainStep::CtrlReset => {
                            ctrl_reset = true;
                            break;
                        }
                        DrainStep::Done => {}
                    }
                }
            }
            if ctrl_reset {
                break;
            }
        }
        work = NVME_RECHECK_MASK.swap(0, Ordering::AcqRel) & ((1u16 << MAX_Q) - 1);
        if work == 0 {
            break;
        }
    }
    DrainOutcome::Done
}

/// B18: drain queues a quota held back, once their tokens refilled.
pub fn redrain_deferred(translate: &impl Fn(u64) -> Option<u64>) {
    use crate::mgmt::guest_quota::{q_nvme, take_deferred, Q_NVME_ALL};
    if NVME_IN_FLIGHT.load(Ordering::Acquire) {
        return;
    }
    let mask = take_deferred(Q_NVME_ALL);
    if mask == 0 {
        return;
    }
    let mut work = 0u16;
    for q in 1..MAX_Q {
        if mask & q_nvme(q) != 0 {
            work |= 1 << q;
        }
    }
    if work != 0 {
        NVME_RECHECK_MASK.fetch_or(work, Ordering::AcqRel);
        let _ = drain_sq(work.trailing_zeros() as u16, translate);
    }
}

#[cfg(test)]
pub fn set_test_disk(disk: &mut [u8]) {
    TEST_DISK_PTR.store(disk.as_mut_ptr() as u64, Ordering::Release);
    TEST_DISK_LEN.store(disk.len() as u64, Ordering::Release);
}

#[cfg(test)]
pub fn clear_test_disk() {
    TEST_DISK_PTR.store(0, Ordering::Release);
    TEST_DISK_LEN.store(0, Ordering::Release);
}

#[cfg(test)]
pub fn csts() -> u32 {
    with_nvme(|n| n.csts)
}

#[cfg(test)]
pub fn aer_pending() -> u8 {
    with_nvme(|n| n.aer_n)
}

#[cfg(test)]
pub fn cq_phase(qid: u16) -> bool {
    with_nvme(|n| n.cq[qid as usize].phase)
}

#[cfg(test)]
pub fn cq_tail(qid: u16) -> u16 {
    with_nvme(|n| n.cq[qid as usize].tail)
}

#[cfg(test)]
pub fn sq_tail(qid: u16) -> u16 {
    with_nvme(|n| n.sq[qid as usize].tail)
}

#[cfg(test)]
pub fn pba() -> u8 {
    with_nvme(|n| n.pba)
}

#[cfg(test)]
pub fn in_flight() -> bool {
    NVME_IN_FLIGHT.load(Ordering::Acquire)
}

#[cfg(test)]
pub fn recheck_mask() -> u16 {
    NVME_RECHECK_MASK.load(Ordering::Acquire)
}

crate::devices::snap_codec::snap_hooks!(b"NVME");
crate::devices::snap_codec::snap_struct!(Sq { base, size, head, tail, cqid, active });
crate::devices::snap_codec::snap_struct!(Cq { base, size, head, tail, phase, iv, ien, active });
crate::devices::snap_codec::snap_struct!(MsixEnt { addr, data, masked });
crate::devices::snap_codec::snap_struct!(Aer { cid, sq_head });

/// Async PERC commands this slot still owes a completion.
pub fn inflight_count(s: usize) -> u32 {
    if s >= slot::MAX_GUESTS {
        return 0;
    }
    INFLIGHT_COUNT.of(s).load(Ordering::Acquire)
        + u32::from(NVME_IN_FLIGHT.of(s).load(Ordering::Acquire))
}

fn snap_ring_ok(active: bool, size: u16, head: u16, tail: u16) -> bool {
    !active || ((2..=4096).contains(&size) && head < size && tail < size)
}

/// B16: controller registers, queues, and MSI-X. In-flight commands are
/// drained before a capture and dropped on restore.
fn snap_walk(io: &mut crate::devices::snap_codec::SnapIo<'_>) {
    use crate::devices::snap_codec::snap_f;
    io.same(enabled());
    if io.loading() {
        bump_reset_gen();
        orphan_all_inflight();
        NVME_RECHECK_MASK.store(0, Ordering::Release);
    }
    let held = with_nvme(|n| {
        io.fv(&mut n.aer_n, |k| k <= 4);
        for q in n.sq.iter_mut() {
            io.fv(q, |q| {
                q.cqid <= MAX_IO_QUEUES && snap_ring_ok(q.active, q.size, q.head, q.tail)
            });
        }
        for q in n.cq.iter_mut() {
            io.fv(q, |q| q.iv < 4 && snap_ring_ok(q.active, q.size, q.head, q.tail));
        }
        snap_f!(io, n.pci_addr, n.pci_cmd, n.bar_lo, n.bar_hi, n.bar0_probing, n.bar1_probing,
            n.irq_line, n.pmcsr, n.msix_ctrl, n.msix, n.pba, n.intms, n.cc, n.csts, n.aqa, n.asq,
            n.acq, n.aer, n.feat, n.devctl, n.lnkctl, n.intx);
        n.sq
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, q)| q.active && q.head != q.tail)
            .fold(0u16, |m, (qid, _)| m | crate::mgmt::guest_quota::q_nvme(qid))
    });
    // A restored queue may hold a command the quota deferred. The reset
    // above dropped that mark, and no guest doorbell will come for it.
    if io.loading() && held != 0 {
        crate::mgmt::guest_quota::mark_deferred(held);
    }
}

#[cfg(test)]
mod snap_test {
    use super::*;

    #[test]
    fn nvme_snapshot_round_trips_and_drops_inflight() {
        slot::with_slot(2, || {
            reset();
            enable();
            with_nvme(|n| {
                n.aqa = 0x003F_003F;
                n.asq = 0x10000;
                n.acq = 0x11000;
                assert!(enable_ctrl(n));
                n.sq[0].head = 3;
                n.sq[0].tail = 3;
                n.msix[1].data = 0x51;
                n.aer_n = 1;
            });
            crate::devices::snap_codec::testkit::round_trip(
                snapshot_save,
                snapshot_check,
                snapshot_restore,
                reset_runtime,
            );
            assert_eq!(aer_pending(), 1);
            let mut rec = vec![0u8; 2048];
            let len = snapshot_save(&mut rec).unwrap();
            INFLIGHT_COUNT.store(1, Ordering::Release);
            inflight_table()[0].live = true;
            assert_eq!(inflight_count(2), 1);
            assert!(snapshot_restore(&rec[..len]));
            assert_eq!(inflight_count(2), 0);
            rec[12] = 9; // aer_n past the table
            assert!(!snapshot_check(&rec[..len]));
            reset();
        });
    }
}

#[cfg(test)]
#[path = "guest_nvme_test.rs"]
mod guest_nvme_test;
