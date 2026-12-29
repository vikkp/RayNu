//! ADR-028 P3-A: 32-slot lock-free-wait PERC MFI pool.
//!
//! Pillar: [Z] [D]
//! Proven Core: **outside** (ADR-002).
//!
//! Hardware contract stays the lived one: `MFI_FRAME_DONT_POST_IN_REPLY_QUEUE`,
//! `cmd_status = 0xFF` RAM poll, and one 64-bit MFA store to inbound port
//! `0xC0`. This module never writes `MFI_DOORBELL` (`0x00`), never posts
//! `IOC_INIT`, and never resets the adapter.
//!
//! A slot that times out while `cmd_status == 0xFF` stays `TIMED_OUT`.
//! Hardware DMA may still touch its pages, so the slot returns to `FREE`
//! only after a later poll sees `cmd_status != 0xFF`.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

use super::{
    image_io_in_window, tail_guest_to_lba, TailPlacement, LIBRARY_DMA_PAGES, MFI_CMD_STATUS_POLL,
    MFI_STAT_OK, PERC_GUEST_XFER_MAX, PERC_IMAGE_BYTES,
};

pub const MFI_POOL_SLOTS: usize = 32;
/// One dedicated 4 KiB MFI frame page plus the 17-page 64 KiB payload + sense.
pub const MFI_POOL_PAGES_PER_SLOT: u64 = 1 + LIBRARY_DMA_PAGES;
pub const MFI_POOL_TOTAL_PAGES: u64 = (MFI_POOL_SLOTS as u64) * MFI_POOL_PAGES_PER_SLOT;

const _: () = assert!(MFI_POOL_PAGES_PER_SLOT == 18);
const _: () = assert!(MFI_POOL_TOTAL_PAGES == 576);
const _: () = assert!(LIBRARY_DMA_PAGES * 4096 >= (PERC_GUEST_XFER_MAX as u64) + 32);

pub const SLOT_FREE: u8 = 0;
pub const SLOT_IN_FLIGHT: u8 = 1;
pub const SLOT_TIMED_OUT: u8 = 2;
pub const SLOT_RELEASING: u8 = 3;
pub const SLOT_CLAIMING: u8 = 4;
const STATE_MASK: u8 = 0x0F;
const FLAG_ORPHAN: u8 = 0x10;

fn pack_sg(gen: u32, flags: u8, state: u8) -> u64 {
    ((gen as u64) << 8) | u64::from(flags) | u64::from(state)
}

fn sg_gen(sg: u64) -> u32 {
    (sg >> 8) as u32
}

fn sg_flags(sg: u64) -> u8 {
    (sg as u8) & !STATE_MASK
}

fn sg_state(sg: u64) -> u8 {
    (sg as u8) & STATE_MASK
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PercToken {
    pub slot: u8,
    pub gen: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PercPoll {
    Pending,
    Done { ok: bool },
    TimedOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PercSubmitErr {
    Full,
    BadRange,
    NotReady,
    Io,
}

struct SlotMeta {
    state_gen: AtomicU64,
    len: AtomicU32,
    guest_off: AtomicU64,
    is_write: AtomicBool,
    timed: AtomicBool,
    start_tsc: AtomicU64,
}

impl SlotMeta {
    const fn new() -> Self {
        Self {
            state_gen: AtomicU64::new(0),
            len: AtomicU32::new(0),
            guest_off: AtomicU64::new(0),
            is_write: AtomicBool::new(false),
            timed: AtomicBool::new(false),
            start_tsc: AtomicU64::new(0),
        }
    }
}

static POOL_BASE: AtomicU64 = AtomicU64::new(0);
static ORPHAN_COUNT: AtomicU32 = AtomicU32::new(0);
static SLOTS: [SlotMeta; MFI_POOL_SLOTS] = [const { SlotMeta::new() }; MFI_POOL_SLOTS];

/// Host mock. Status `0xFF` means the command is still in flight.
#[cfg(test)]
static TEST_ARMED: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static TEST_STATUS: [AtomicU8; MFI_POOL_SLOTS] = [const { AtomicU8::new(MFI_CMD_STATUS_POLL) }; MFI_POOL_SLOTS];
#[cfg(test)]
static mut TEST_DATA: [[u8; PERC_GUEST_XFER_MAX]; MFI_POOL_SLOTS] = [[0; PERC_GUEST_XFER_MAX]; MFI_POOL_SLOTS];
#[cfg(test)]
static TEST_BACK_PTR: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static TEST_BACK_LEN: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static TEST_AUTO: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static TEST_DOORBELL_WRITES: AtomicU32 = AtomicU32::new(0);
#[cfg(test)]
static TEST_PORT_C0_WRITES: AtomicU32 = AtomicU32::new(0);

/// Remember the `< 4 GiB` pool. Zero disarms it.
pub fn perc_mfi_pool_store(base: u64) {
    if base == 0 || base & 0xFFF != 0 {
        POOL_BASE.store(0, Ordering::Release);
        return;
    }
    let end = base.saturating_add(MFI_POOL_TOTAL_PAGES.saturating_mul(4096));
    if end > 0x1_0000_0000 {
        POOL_BASE.store(0, Ordering::Release);
        return;
    }
    POOL_BASE.store(base, Ordering::Release);
}

pub fn perc_mfi_pool_base() -> u64 {
    POOL_BASE.load(Ordering::Acquire)
}

pub fn perc_async_ready() -> bool {
    #[cfg(test)]
    {
        if TEST_ARMED.load(Ordering::Acquire) {
            return true;
        }
    }
    POOL_BASE.load(Ordering::Acquire) != 0
}

pub fn frame_phys(slot: usize) -> u64 {
    let base = POOL_BASE.load(Ordering::Acquire);
    if base == 0 || slot >= MFI_POOL_SLOTS {
        return 0;
    }
    base + (slot as u64) * MFI_POOL_PAGES_PER_SLOT * 4096
}

pub fn data_phys(slot: usize) -> u64 {
    let frame = frame_phys(slot);
    if frame == 0 {
        0
    } else {
        frame + 4096
    }
}

fn slot_ok(token: PercToken) -> Option<usize> {
    let i = token.slot as usize;
    if i >= MFI_POOL_SLOTS {
        return None;
    }
    let sg = SLOTS[i].state_gen.load(Ordering::Acquire);
    if sg_gen(sg) != token.gen {
        return None;
    }
    let st = sg_state(sg);
    if st != SLOT_IN_FLIGHT && st != SLOT_TIMED_OUT {
        return None;
    }
    Some(i)
}

fn read_cmd_status(slot: usize) -> u8 {
    #[cfg(test)]
    {
        if TEST_ARMED.load(Ordering::Acquire) || POOL_BASE.load(Ordering::Acquire) == 0 {
            if TEST_AUTO.load(Ordering::Acquire)
                && TEST_STATUS[slot].load(Ordering::Acquire) == MFI_CMD_STATUS_POLL
                && sg_state(SLOTS[slot].state_gen.load(Ordering::Acquire)) == SLOT_IN_FLIGHT
            {
                perc_async_test_complete(slot as u8, true);
            }
            return TEST_STATUS[slot].load(Ordering::Acquire);
        }
    }
    let frame = frame_phys(slot);
    if frame == 0 {
        return MFI_CMD_STATUS_POLL;
    }
    // SAFETY: each slot owns a dedicated frame page. cmd_status is byte 2.
    // The poll is a volatile RAM read. No lock and no MMIO.
    unsafe { core::ptr::read_volatile((frame as *const u8).add(2)) }
}

fn poll_budget_expired(slot: usize) -> bool {
    if SLOTS[slot].timed.load(Ordering::Acquire) {
        return true;
    }
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        let start = SLOTS[slot].start_tsc.load(Ordering::Acquire);
        if start == 0 {
            return false;
        }
        let budget = super::fusion_poll_cycles(crate::boot::raynu_f_flag::tsc_hz(), super::FUSION_POLL_SECS);
        return crate::arch::cpu::rdtsc().wrapping_sub(start) >= budget;
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        false
    }
}

/// Map one aligned guest range onto a spare LBA. Writes that land on spare
/// LBA 0 are refused. A range past the placed disk is refused.
pub fn async_map_lba(
    spare_off: u64,
    disk_bytes: u64,
    guest_off: u64,
    len: usize,
    write: bool,
) -> Option<u64> {
    if len == 0 || len > PERC_GUEST_XFER_MAX || len % 512 != 0 || guest_off % 512 != 0 {
        return None;
    }
    let lba = if spare_off == 0 {
        if disk_bytes != 0 && disk_bytes != PERC_IMAGE_BYTES {
            return None;
        }
        if !image_io_in_window(guest_off, len) {
            return None;
        }
        guest_off / 512
    } else {
        tail_guest_to_lba(
            TailPlacement {
                spare_off,
                disk_bytes,
            },
            guest_off,
            len,
        )?
    };
    if write && lba == 0 {
        return None;
    }
    Some(lba)
}

fn claim_slot() -> Option<PercToken> {
    reap_completed_timeouts();
    for i in 0..MFI_POOL_SLOTS {
        let sg = SLOTS[i].state_gen.load(Ordering::Acquire);
        if sg_state(sg) != SLOT_FREE || sg_flags(sg) != 0 {
            continue;
        }
        let gen = sg_gen(sg);
        let next = gen.wrapping_add(1);
        if SLOTS[i]
            .state_gen
            .compare_exchange(
                pack_sg(gen, 0, SLOT_FREE),
                pack_sg(next, 0, SLOT_CLAIMING),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            SLOTS[i].timed.store(false, Ordering::Release);
            SLOTS[i].len.store(0, Ordering::Release);
            return Some(PercToken {
                slot: i as u8,
                gen: next,
            });
        }
    }
    None
}

fn publish_in_flight(i: usize, gen: u32) -> bool {
    SLOTS[i]
        .state_gen
        .compare_exchange(
            pack_sg(gen, 0, SLOT_CLAIMING),
            pack_sg(gen, 0, SLOT_IN_FLIGHT),
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok()
}

/// Drop a slot that never reached `SLOT_IN_FLIGHT`.
fn abort_claiming_slot(i: usize, gen: u32) {
    let _ = SLOTS[i].state_gen.compare_exchange(
        pack_sg(gen, 0, SLOT_CLAIMING),
        pack_sg(gen.wrapping_add(1), 0, SLOT_FREE),
        Ordering::AcqRel,
        Ordering::Acquire,
    );
}

/// Called only by the winner of `SLOT_RELEASING`.
fn release_slot(i: usize, gen: u32, was_orphan: bool) {
    if was_orphan {
        ORPHAN_COUNT.fetch_sub(1, Ordering::AcqRel);
    }
    SLOTS[i].timed.store(false, Ordering::Release);
    SLOTS[i].len.store(0, Ordering::Release);
    SLOTS[i]
        .state_gen
        .store(pack_sg(gen.wrapping_add(1), 0, SLOT_FREE), Ordering::Release);
}

/// Win exclusive release of `IN_FLIGHT` or `TIMED_OUT` for `expected_gen`.
fn try_begin_release(i: usize, expected_gen: u32) -> Option<bool> {
    let sg = SLOTS[i].state_gen.load(Ordering::Acquire);
    if sg_gen(sg) != expected_gen {
        return None;
    }
    let st = sg_state(sg);
    if st != SLOT_IN_FLIGHT && st != SLOT_TIMED_OUT {
        return None;
    }
    let flags = sg_flags(sg);
    if SLOTS[i]
        .state_gen
        .compare_exchange(
            pack_sg(expected_gen, flags, st),
            pack_sg(expected_gen, flags, SLOT_RELEASING),
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_err()
    {
        return None;
    }
    Some(flags & FLAG_ORPHAN != 0)
}

fn reap_completed_timeouts() {
    for i in 0..MFI_POOL_SLOTS {
        let sg = SLOTS[i].state_gen.load(Ordering::Acquire);
        if sg_state(sg) != SLOT_TIMED_OUT {
            continue;
        }
        if read_cmd_status(i) == MFI_CMD_STATUS_POLL {
            continue;
        }
        let gen = sg_gen(sg);
        if let Some(was_orphan) = try_begin_release(i, gen) {
            release_slot(i, gen, was_orphan);
        }
    }
}

fn mark_timeout(i: usize, gen: u32) {
    let sg = SLOTS[i].state_gen.load(Ordering::Acquire);
    if sg_gen(sg) != gen || sg_state(sg) != SLOT_IN_FLIGHT {
        return;
    }
    let flags = sg_flags(sg);
    if SLOTS[i]
        .state_gen
        .compare_exchange(
            pack_sg(gen, flags, SLOT_IN_FLIGHT),
            pack_sg(gen, flags, SLOT_TIMED_OUT),
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok()
    {
        SLOTS[i].timed.store(true, Ordering::Release);
    }
}

fn note_orphan(i: usize, gen: u32) {
    loop {
        let sg = SLOTS[i].state_gen.load(Ordering::Acquire);
        if sg_gen(sg) != gen {
            return;
        }
        let st = sg_state(sg);
        if st != SLOT_IN_FLIGHT && st != SLOT_TIMED_OUT {
            return;
        }
        let flags = sg_flags(sg);
        if flags & FLAG_ORPHAN != 0 {
            return;
        }
        if SLOTS[i]
            .state_gen
            .compare_exchange(
                pack_sg(gen, flags, st),
                pack_sg(gen, flags | FLAG_ORPHAN, st),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            ORPHAN_COUNT.fetch_add(1, Ordering::AcqRel);
            return;
        }
    }
}

/// Submit one read. The caller copies the payload later with
/// [`perc_async_finish_and_release`].
pub fn perc_async_submit_read(
    spare_off: u64,
    disk_bytes: u64,
    guest_off: u64,
    len: usize,
) -> Result<PercToken, PercSubmitErr> {
    submit(spare_off, disk_bytes, guest_off, len, None)
}

/// Submit one write. `data` is copied into the slot before the MFA post.
pub fn perc_async_submit_write(
    spare_off: u64,
    disk_bytes: u64,
    guest_off: u64,
    data: &[u8],
) -> Result<PercToken, PercSubmitErr> {
    perc_async_submit_write_with(spare_off, disk_bytes, guest_off, data.len(), |dst| {
        dst.copy_from_slice(data);
        true
    })
}

/// Claim a slot and let `fill` write the DMA buffer before the MFA post.
pub fn perc_async_submit_write_with<F: FnOnce(&mut [u8]) -> bool>(
    spare_off: u64,
    disk_bytes: u64,
    guest_off: u64,
    len: usize,
    fill: F,
) -> Result<PercToken, PercSubmitErr> {
    submit_write_filled(spare_off, disk_bytes, guest_off, len, fill)
}

fn submit(
    spare_off: u64,
    disk_bytes: u64,
    guest_off: u64,
    len: usize,
    data: Option<&[u8]>,
) -> Result<PercToken, PercSubmitErr> {
    if data.is_some() {
        return Err(PercSubmitErr::Io);
    }
    submit_inner(spare_off, disk_bytes, guest_off, len, false, None::<fn(&mut [u8]) -> bool>)
}

fn submit_write_filled<F: FnOnce(&mut [u8]) -> bool>(
    spare_off: u64,
    disk_bytes: u64,
    guest_off: u64,
    len: usize,
    fill: F,
) -> Result<PercToken, PercSubmitErr> {
    submit_inner(spare_off, disk_bytes, guest_off, len, true, Some(fill))
}

fn submit_inner<F: FnOnce(&mut [u8]) -> bool>(
    spare_off: u64,
    disk_bytes: u64,
    guest_off: u64,
    len: usize,
    write: bool,
    fill: Option<F>,
) -> Result<PercToken, PercSubmitErr> {
    if !perc_async_ready() {
        return Err(PercSubmitErr::NotReady);
    }
    // `pack_ld_write16_image` posts 512 bytes, or 4096 on an 8-sector boundary.
    if write && spare_off == 0 && !(len == 512 || (len == 4096 && guest_off % 4096 == 0)) {
        return Err(PercSubmitErr::BadRange);
    }
    let Some(lba) = async_map_lba(spare_off, disk_bytes, guest_off, len, write) else {
        return Err(PercSubmitErr::BadRange);
    };
    submit_mapped(spare_off, disk_bytes, guest_off, len, write, fill, lba)
}

/// Map a carved extent that may sit below the 8 GiB window. Leaves
/// [`async_map_lba`] and `tail_guest_to_lba` unchanged.
fn extent_map_lba(spare_off: u64, disk_bytes: u64, rel_off: u64, len: usize) -> Option<u64> {
    if spare_off < 2048 * 512 || spare_off % 512 != 0 {
        return None;
    }
    if len == 0 || len > PERC_GUEST_XFER_MAX || len % 512 != 0 || rel_off % 512 != 0 {
        return None;
    }
    let end = rel_off.checked_add(len as u64)?;
    if end > disk_bytes {
        return None;
    }
    let abs = spare_off.checked_add(rel_off)?;
    let abs_end = abs.checked_add(len as u64)?;
    let spare = super::perc_spare_bytes();
    if spare != 0 && abs_end > spare {
        return None;
    }
    let lba = abs / 512;
    if lba < 2048 {
        return None;
    }
    Some(lba)
}

/// Async read of a carved guest extent, including a clean VD below 8 GiB.
pub fn perc_async_submit_extent_read(
    spare_off: u64,
    disk_bytes: u64,
    rel_off: u64,
    len: usize,
) -> Result<PercToken, PercSubmitErr> {
    if !perc_async_ready() {
        return Err(PercSubmitErr::NotReady);
    }
    let Some(lba) = extent_map_lba(spare_off, disk_bytes, rel_off, len) else {
        return Err(PercSubmitErr::BadRange);
    };
    submit_mapped(
        spare_off,
        disk_bytes,
        rel_off,
        len,
        false,
        None::<fn(&mut [u8]) -> bool>,
        lba,
    )
}

/// Async write of a carved guest extent, including a clean VD below 8 GiB.
pub fn perc_async_submit_extent_write(
    spare_off: u64,
    disk_bytes: u64,
    rel_off: u64,
    data: &[u8],
) -> Result<PercToken, PercSubmitErr> {
    if !perc_async_ready() {
        return Err(PercSubmitErr::NotReady);
    }
    let Some(lba) = extent_map_lba(spare_off, disk_bytes, rel_off, data.len()) else {
        return Err(PercSubmitErr::BadRange);
    };
    submit_mapped(
        spare_off,
        disk_bytes,
        rel_off,
        data.len(),
        true,
        Some(|dst: &mut [u8]| {
            dst.copy_from_slice(data);
            true
        }),
        lba,
    )
}

fn submit_mapped<F: FnOnce(&mut [u8]) -> bool>(
    spare_off: u64,
    disk_bytes: u64,
    guest_off: u64,
    len: usize,
    write: bool,
    fill: Option<F>,
    lba: u64,
) -> Result<PercToken, PercSubmitErr> {
    let Some(token) = claim_slot() else {
        return Err(PercSubmitErr::Full);
    };
    let i = token.slot as usize;
    let gen = token.gen;
    SLOTS[i].len.store(len as u32, Ordering::Release);
    SLOTS[i].guest_off.store(guest_off, Ordering::Release);
    SLOTS[i].is_write.store(write, Ordering::Release);
    SLOTS[i].timed.store(false, Ordering::Release);
    SLOTS[i]
        .start_tsc
        .store(crate::arch::cpu::rdtsc(), Ordering::Release);

    if write {
        let Some(fill) = fill else {
            abort_claiming_slot(i, gen);
            return Err(PercSubmitErr::Io);
        };
        let filled = slot_data_mut(i, len).is_some_and(fill);
        if !filled {
            abort_claiming_slot(i, gen);
            return Err(PercSubmitErr::Io);
        }
        #[cfg(test)]
        {
            if TEST_ARMED.load(Ordering::Acquire) {
                let ptr = TEST_BACK_PTR.load(Ordering::Acquire);
                let blen = TEST_BACK_LEN.load(Ordering::Acquire);
                if ptr != 0 && guest_off.saturating_add(len as u64) <= blen {
                    // SAFETY: test backing and this slot's mock buffer.
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            TEST_DATA[i].as_ptr(),
                            (ptr + guest_off) as *mut u8,
                            len,
                        );
                    }
                }
            }
        }
    }

    #[cfg(test)]
    {
        if TEST_ARMED.load(Ordering::Acquire) {
            TEST_STATUS[i].store(MFI_CMD_STATUS_POLL, Ordering::Release);
            if !publish_in_flight(i, gen) {
                abort_claiming_slot(i, gen);
                return Err(PercSubmitErr::Io);
            }
            TEST_PORT_C0_WRITES.fetch_add(1, Ordering::AcqRel);
            let _ = lba;
            return Ok(token);
        }
    }

    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        let Some((bar, desc)) = prepare_uefi(i, spare_off, disk_bytes, lba, len, write) else {
            abort_claiming_slot(i, gen);
            return Err(PercSubmitErr::Io);
        };
        if !publish_in_flight(i, gen) {
            abort_claiming_slot(i, gen);
            return Err(PercSubmitErr::Io);
        }
        post_mfa(bar, desc);
        Ok(token)
    }

    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = lba;
        abort_claiming_slot(i, gen);
        Err(PercSubmitErr::NotReady)
    }
}

/// Stamp a unique non-zero MFI context for this pool slot.
pub(crate) fn stamp_mfi_context(frame: &mut [u8; super::MFI_FRAME_BYTES], slot: usize) {
    let ctx = (slot as u32).saturating_add(1);
    frame[0x08..0x0C].copy_from_slice(&ctx.to_le_bytes());
    frame[0x0C..0x10].copy_from_slice(&[0; 4]);
}

fn slot_data_mut(slot: usize, len: usize) -> Option<&'static mut [u8]> {
    if len == 0 || len > PERC_GUEST_XFER_MAX {
        return None;
    }
    #[cfg(test)]
    {
        if TEST_ARMED.load(Ordering::Acquire) || POOL_BASE.load(Ordering::Acquire) == 0 {
            // SAFETY: claimed slot is exclusive until release.
            return Some(unsafe { &mut TEST_DATA[slot][..len] });
        }
    }
    let data = data_phys(slot);
    if data == 0 {
        return None;
    }
    // SAFETY: this slot owns `len` bytes of its DMA pages until release.
    Some(unsafe { core::slice::from_raw_parts_mut(data as *mut u8, len) })
}

fn slot_data(slot: usize, len: usize) -> Option<&'static [u8]> {
    if len == 0 || len > PERC_GUEST_XFER_MAX {
        return None;
    }
    #[cfg(test)]
    {
        if TEST_ARMED.load(Ordering::Acquire) || POOL_BASE.load(Ordering::Acquire) == 0 {
            // SAFETY: claimed slot stays live until the release winner frees it.
            return Some(unsafe { &TEST_DATA[slot][..len] });
        }
    }
    let data = data_phys(slot);
    if data == 0 {
        return None;
    }
    // SAFETY: firmware wrote `len` bytes at this slot's DMA pages.
    Some(unsafe { core::slice::from_raw_parts(data as *const u8, len) })
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn prepare_uefi(
    slot: usize,
    spare_off: u64,
    disk_bytes: u64,
    lba: u64,
    len: usize,
    write: bool,
) -> Option<(u64, u64)> {
    let bar = super::PERC_SPARE_BAR.load(Ordering::Acquire);
    let target = super::PERC_SPARE_TARGET.load(Ordering::Acquire);
    let spare = super::PERC_SPARE_BYTES.load(Ordering::Acquire);
    let frame = frame_phys(slot);
    let data_phys = data_phys(slot);
    if bar == 0 || frame == 0 || data_phys == 0 || spare < PERC_IMAGE_BYTES {
        return None;
    }
    let blocks = (len / 512) as u32;
    let packed = if write {
        if spare_off == 0 {
            super::pack_ld_write16_image(spare, target, lba, blocks, data_phys)
        } else {
            super::pack_ld_write16_tail(
                spare, target, lba, blocks, data_phys, spare_off, disk_bytes,
            )
        }
    } else {
        super::pack_ld_read16_chunk(target, lba, blocks, data_phys)
    };
    let Some(mut frame_bytes) = packed else {
        return None;
    };
    stamp_mfi_context(&mut frame_bytes, slot);
    // SAFETY: this slot's frame and data pages are identity-mapped and stay
    // below 4 GiB. The write payload is already in the DMA pages. Sense is
    // the 32 bytes after the payload. Prepared before PercLock. No doorbell.
    unsafe {
        let fp = frame as *mut u8;
        core::ptr::write_bytes(fp, 0, 4096);
        core::ptr::copy_nonoverlapping(frame_bytes.as_ptr(), fp, frame_bytes.len());
        core::ptr::write_bytes((data_phys + len as u64) as *mut u8, 0, 32);
    }
    let desc = super::pack_mfa_descriptor(frame)?;
    Some((bar, desc))
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn post_mfa(bar: u64, desc: u64) {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    core::sync::atomic::fence(Ordering::SeqCst);
    // SAFETY: one 64-bit store to inbound port 0xC0. Not doorbell 0x00.
    unsafe {
        core::ptr::write_volatile(
            (bar + u64::from(super::MFI_INBOUND_LOW_QUEUE_PORT)) as *mut u64,
            desc,
        );
    }
}

pub fn perc_async_poll(token: PercToken) -> PercPoll {
    let Some(i) = slot_ok(token) else {
        return PercPoll::Done { ok: false };
    };
    let st = read_cmd_status(i);
    if st != MFI_CMD_STATUS_POLL {
        return PercPoll::Done {
            ok: st == MFI_STAT_OK,
        };
    }
    if poll_budget_expired(i) {
        mark_timeout(i, token.gen);
        return PercPoll::TimedOut;
    }
    PercPoll::Pending
}

/// Lock-free readiness. Safe from halt loops.
pub fn perc_async_is_ready_ro(token: PercToken) -> bool {
    let Some(i) = slot_ok(token) else {
        return false;
    };
    read_cmd_status(i) != MFI_CMD_STATUS_POLL || poll_budget_expired(i)
}

/// Copy a finished read into `dst` when given, then free the slot.
/// A timed-out slot whose status is still `0xFF` stays quarantined.
pub fn perc_async_finish_and_release(token: PercToken, dst: Option<&mut [u8]>) -> bool {
    match dst {
        Some(out) => perc_async_finish_with(token, |src| {
            if out.len() < src.len() {
                return false;
            }
            out[..src.len()].copy_from_slice(src);
            true
        }),
        None => perc_async_finish_with(token, |_| true),
    }
}

/// After winning release, pass the slot DMA bytes to `f`, then free the slot.
pub fn perc_async_finish_with<F: FnOnce(&[u8]) -> bool>(token: PercToken, f: F) -> bool {
    let Some(i) = slot_ok(token) else {
        return false;
    };
    let st = read_cmd_status(i);
    if st == MFI_CMD_STATUS_POLL {
        let state = sg_state(SLOTS[i].state_gen.load(Ordering::Acquire));
        if state == SLOT_TIMED_OUT || poll_budget_expired(i) {
            mark_timeout(i, token.gen);
            note_orphan(i, token.gen);
            return false;
        }
        return false;
    }
    let Some(was_orphan) = try_begin_release(i, token.gen) else {
        return false;
    };
    let st = read_cmd_status(i);
    let ok = st == MFI_STAT_OK;
    let len = SLOTS[i].len.load(Ordering::Acquire) as usize;
    let is_write = SLOTS[i].is_write.load(Ordering::Acquire);
    let mut copied = true;
    if ok && !is_write {
        core::sync::atomic::fence(Ordering::Acquire);
        copied = slot_data(i, len).is_some_and(f);
    }
    release_slot(i, token.gen, was_orphan);
    ok && copied
}

/// Hand a live token to orphan reaping. Does not touch guest memory.
pub fn perc_async_orphan(token: PercToken) {
    let Some(i) = slot_ok(token) else {
        return;
    };
    note_orphan(i, token.gen);
}

/// Reclaim orphans and timed-out slots whose firmware status has moved.
pub fn perc_async_reap_orphans() {
    if ORPHAN_COUNT.load(Ordering::Acquire) == 0 {
        reap_completed_timeouts();
        return;
    }
    for i in 0..MFI_POOL_SLOTS {
        let sg = SLOTS[i].state_gen.load(Ordering::Acquire);
        let st = sg_state(sg);
        let gen = sg_gen(sg);
        let is_orphan = sg_flags(sg) & FLAG_ORPHAN != 0;
        if st != SLOT_IN_FLIGHT && st != SLOT_TIMED_OUT {
            continue;
        }
        if !is_orphan && st != SLOT_TIMED_OUT {
            continue;
        }
        if read_cmd_status(i) == MFI_CMD_STATUS_POLL {
            if st == SLOT_IN_FLIGHT && poll_budget_expired(i) {
                mark_timeout(i, gen);
            }
            continue;
        }
        if st == SLOT_IN_FLIGHT && !is_orphan {
            continue;
        }
        if let Some(was_orphan) = try_begin_release(i, gen) {
            release_slot(i, gen, was_orphan);
        }
    }
}

/// Current guest disk extent. `None` when the image latch is clear.
pub fn perc_guest_extent() -> Option<(u64, u64)> {
    #[cfg(test)]
    {
        if TEST_EXTENT_SET.load(Ordering::Acquire) {
            let spare = TEST_EXTENT_SPARE.load(Ordering::Acquire);
            let bytes = TEST_EXTENT_BYTES.load(Ordering::Acquire);
            return Some((spare, bytes));
        }
    }
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        if !super::perc_image_boot_latched() {
            return None;
        }
        let (guest_end, spare_base) = super::guest_io_span();
        return Some((spare_base, guest_end));
    }
    #[cfg(not(any(test, all(target_os = "uefi", feature = "uefi-bin"))))]
    {
        return None;
    }
    #[allow(unreachable_code)]
    None
}

#[cfg(test)]
static TEST_EXTENT_SET: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static TEST_EXTENT_SPARE: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static TEST_EXTENT_BYTES: AtomicU64 = AtomicU64::new(0);

/// One synchronous pool transfer. `None` means the pool is full or unarmed
/// and the caller should use the single-frame path.
pub fn perc_pool_sync_read(off: u64, buf: &mut [u8]) -> Option<bool> {
    pool_sync(off, buf.len(), None, Some(buf))
}

pub fn perc_pool_sync_write(off: u64, buf: &[u8]) -> Option<bool> {
    pool_sync(off, buf.len(), Some(buf), None)
}

fn pool_sync(
    off: u64,
    len: usize,
    write_src: Option<&[u8]>,
    mut read_dst: Option<&mut [u8]>,
) -> Option<bool> {
    if !perc_async_ready() || POOL_BASE.load(Ordering::Acquire) == 0 {
        #[cfg(not(test))]
        {
            return None;
        }
        #[cfg(test)]
        {
            if !TEST_ARMED.load(Ordering::Acquire) {
                return None;
            }
        }
    }
    let (spare_off, disk_bytes) = perc_guest_extent()?;
    if len == 0 || len % 512 != 0 || off % 512 != 0 {
        return None;
    }
    let mut done = 0usize;
    while done < len {
        let pos = off + done as u64;
        let n = if write_src.is_some() && spare_off == 0 {
            if pos % 4096 == 0 && (len - done) >= 4096 {
                4096
            } else {
                512
            }
        } else {
            (len - done).min(PERC_GUEST_XFER_MAX)
        };
        let submitted = if let Some(src) = write_src {
            perc_async_submit_write(spare_off, disk_bytes, pos, &src[done..done + n])
        } else {
            perc_async_submit_read(spare_off, disk_bytes, pos, n)
        };
        let token = match submitted {
            Ok(t) => t,
            Err(PercSubmitErr::Full) => return None,
            Err(_) => return Some(false),
        };
        loop {
            match perc_async_poll(token) {
                PercPoll::Pending => core::hint::spin_loop(),
                PercPoll::TimedOut => {
                    perc_async_orphan(token);
                    return Some(false);
                }
                PercPoll::Done { ok } => {
                    let copied = if let Some(dst) = read_dst.as_mut() {
                        perc_async_finish_and_release(token, Some(&mut dst[done..done + n]))
                    } else {
                        perc_async_finish_and_release(token, None)
                    };
                    if !ok || !copied {
                        return Some(false);
                    }
                    break;
                }
            }
        }
        done += n;
    }
    Some(true)
}

#[cfg(test)]
pub fn perc_async_test_arm() {
    TEST_ARMED.store(true, Ordering::Release);
    TEST_DOORBELL_WRITES.store(0, Ordering::Release);
    TEST_PORT_C0_WRITES.store(0, Ordering::Release);
    for i in 0..MFI_POOL_SLOTS {
        SLOTS[i].state_gen.store(pack_sg(0, 0, SLOT_FREE), Ordering::Release);
        SLOTS[i].timed.store(false, Ordering::Release);
        TEST_STATUS[i].store(MFI_CMD_STATUS_POLL, Ordering::Release);
    }
    ORPHAN_COUNT.store(0, Ordering::Release);
}

#[cfg(test)]
pub fn perc_async_test_disarm() {
    TEST_ARMED.store(false, Ordering::Release);
    TEST_AUTO.store(false, Ordering::Release);
    TEST_BACK_PTR.store(0, Ordering::Release);
    TEST_BACK_LEN.store(0, Ordering::Release);
    TEST_EXTENT_SET.store(false, Ordering::Release);
    for i in 0..MFI_POOL_SLOTS {
        SLOTS[i].state_gen.store(pack_sg(0, 0, SLOT_FREE), Ordering::Release);
        TEST_STATUS[i].store(MFI_CMD_STATUS_POLL, Ordering::Release);
    }
    ORPHAN_COUNT.store(0, Ordering::Release);
}

#[cfg(test)]
pub fn perc_async_test_set_backing(disk: &mut [u8]) {
    TEST_BACK_PTR.store(disk.as_mut_ptr() as u64, Ordering::Release);
    TEST_BACK_LEN.store(disk.len() as u64, Ordering::Release);
}

#[cfg(test)]
pub fn perc_async_test_set_extent(spare_off: u64, disk_bytes: u64) {
    TEST_EXTENT_SPARE.store(spare_off, Ordering::Release);
    TEST_EXTENT_BYTES.store(disk_bytes, Ordering::Release);
    TEST_EXTENT_SET.store(true, Ordering::Release);
}

#[cfg(test)]
pub fn perc_async_test_complete(slot: u8, ok: bool) {
    let i = slot as usize;
    if i >= MFI_POOL_SLOTS {
        return;
    }
    if !SLOTS[i].is_write.load(Ordering::Acquire) {
        let off = SLOTS[i].guest_off.load(Ordering::Acquire);
        let len = SLOTS[i].len.load(Ordering::Acquire) as usize;
        let ptr = TEST_BACK_PTR.load(Ordering::Acquire);
        let blen = TEST_BACK_LEN.load(Ordering::Acquire);
        if ptr != 0 && len > 0 && off.saturating_add(len as u64) <= blen {
            // SAFETY: test backing and mock slot buffer.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    (ptr + off) as *const u8,
                    TEST_DATA[i].as_mut_ptr(),
                    len,
                );
            }
        }
    }
    TEST_STATUS[i].store(if ok { MFI_STAT_OK } else { 1 }, Ordering::Release);
}

#[cfg(test)]
pub fn perc_async_test_timeout(slot: u8) {
    let i = slot as usize;
    if i < MFI_POOL_SLOTS {
        SLOTS[i].timed.store(true, Ordering::Release);
    }
}

#[cfg(test)]
pub fn perc_async_test_slot_state(slot: u8) -> u8 {
    (SLOTS[slot as usize].state_gen.load(Ordering::Acquire) & u64::from(STATE_MASK)) as u8
}

#[cfg(test)]
pub fn perc_async_test_doorbell_writes() -> u32 {
    TEST_DOORBELL_WRITES.load(Ordering::Acquire)
}

#[cfg(test)]
pub fn perc_async_test_port_c0_writes() -> u32 {
    TEST_PORT_C0_WRITES.load(Ordering::Acquire)
}

#[cfg(test)]
pub fn perc_async_test_orphan_count() -> u32 {
    ORPHAN_COUNT.load(Ordering::Acquire)
}

#[cfg(test)]
pub fn perc_async_test_auto_complete(on: bool) {
    TEST_AUTO.store(on, Ordering::Release);
}

#[cfg(test)]
pub fn perc_async_test_free_count() -> usize {
    SLOTS
        .iter()
        .filter(|s| sg_state(s.state_gen.load(Ordering::Acquire)) == SLOT_FREE)
        .count()
}
