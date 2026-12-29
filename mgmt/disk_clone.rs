//! Non-blocking guest-disk clone (ADR-021 B15).
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests. Host/CI never print an iron marker.
//!
//! One clone at a time. The 64 KiB scratch buffer lives in `.bss`.
//! `CLONE_LOCK` is never held while taking PercLock, `disk_store::LOCK`,
//! `guest_cpu::LOCK`, `cloud_init::SEED_LOCK`, or a guest slot lock.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

const CHUNK: usize = 64 * 1024;
const MIB: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloneState {
    Idle,
    Cloning,
    Done,
    Failed,
    Canceled,
}

impl CloneState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Cloning => "cloning",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
        }
    }
}

#[derive(Clone, Copy)]
struct CloneJob {
    state: CloneState,
    src_off: u64,
    dst_off: u64,
    total_bytes: u64,
    copied_bytes: u64,
    dst_has_profile: bool,
    dst_has_seed: bool,
}

impl CloneJob {
    const fn idle() -> Self {
        Self {
            state: CloneState::Idle,
            src_off: 0,
            dst_off: 0,
            total_bytes: 0,
            copied_bytes: 0,
            dst_has_profile: false,
            dst_has_seed: false,
        }
    }
}

static CLONE_LOCK: AtomicBool = AtomicBool::new(false);
static mut JOB: CloneJob = CloneJob::idle();

struct CloneBuf(UnsafeCell<[u8; CHUNK]>);
// SAFETY: the coexist stepper and serialized host tests are the only users.
unsafe impl Sync for CloneBuf {}
static CLONE_BUF: CloneBuf = CloneBuf(UnsafeCell::new([0; CHUNK]));

fn with_clone<R>(f: impl FnOnce(&mut CloneJob) -> R) -> R {
    while CLONE_LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: the lock is held. One writer.
    let out = unsafe { f(&mut JOB) };
    CLONE_LOCK.store(false, Ordering::Release);
    out
}

fn clone_buf() -> &'static mut [u8; CHUNK] {
    // SAFETY: only the single-threaded core-0 stepper and serialized host
    // tests touch this buffer, and never while `CLONE_LOCK` is held.
    unsafe { &mut *CLONE_BUF.0.get() }
}

/// True while a clone is copying `off` as source or destination.
pub fn is_busy(off: u64) -> bool {
    with_clone(|j| j.state == CloneState::Cloning && (off == j.src_off || off == j.dst_off))
}

pub fn reset_for_test() {
    with_clone(|j| *j = CloneJob::idle());
}

fn rollback_dst(dst_off: u64, dst_has_profile: bool, dst_has_seed: bool) {
    if dst_off == 0 {
        return;
    }
    let _ = crate::mgmt::disk_store::delete_disk(dst_off);
    if dst_has_profile {
        crate::mgmt::guest_cpu::remove(dst_off);
        crate::mgmt::megaraid::flush_guest_cpu();
    }
    if dst_has_seed {
        let _ = crate::mgmt::cloud_init::remove(dst_off);
        crate::mgmt::megaraid::flush_seeds();
    }
}

fn log_clone(kind: &str, src: u64, dst: u64, bytes: u64) {
    #[cfg(feature = "uefi-bin")]
    {
        use crate::boot::serial;
        serial::write_str_nowait("boot: B15 clone ");
        serial::write_str_nowait(kind);
        if kind != "canceled" {
            serial::write_str_nowait(" src=");
            write_dec(src);
        }
        serial::write_str_nowait(" dst=");
        write_dec(dst);
        if kind != "canceled" {
            serial::write_str_nowait(" bytes=");
            write_dec(bytes);
        }
        serial::write_line_nowait("");
    }
    #[cfg(not(feature = "uefi-bin"))]
    {
        let _ = (kind, src, dst, bytes);
    }
}

#[cfg(feature = "uefi-bin")]
fn write_dec(v: u64) {
    let mut buf = [0u8; 20];
    let s = crate::boot::raynu_f_flag::fmt_dec(v, &mut buf);
    crate::boot::serial::write_str_nowait(s);
}

fn flush_clone() -> bool {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        crate::mgmt::megaraid::perc_image_flush()
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        true
    }
}

/// Carve a writable copy of `src_off` and start the incremental copy.
/// Returns `(dst_off, total_bytes)`. Does not copy vNIC, autostart, NVRAM,
/// or the template flag.
pub fn start_clone(
    src_off: u64,
    seed: Option<crate::mgmt::cloud_init::SeedSpec>,
) -> Result<(u64, u64), &'static str> {
    if !crate::mgmt::disk_store::attached() {
        return Err("unattached");
    }
    if with_clone(|j| j.state == CloneState::Cloning) {
        return Err("busy");
    }
    if src_off == 0 {
        return Err("protected");
    }
    let Some(total_bytes) = crate::mgmt::disk_store::disk_size(src_off) else {
        return Err("missing");
    };
    if crate::mgmt::disk_store::busy(src_off) {
        return Err("running");
    }
    if is_busy(src_off) {
        return Err("cloning");
    }
    let is_win = crate::mgmt::guest_cpu::is_windows(src_off);
    let vcpus = crate::mgmt::guest_cpu::count(src_off);
    let ram = crate::mgmt::guest_cpu::ram_mib(src_off);
    if seed.is_some() && is_win {
        return Err("windows");
    }
    if seed.is_some_and(|s| s.mode == crate::mgmt::cloud_init::SeedMode::Autoinstall) {
        return Err("clone_autoinstall");
    }
    if total_bytes == 0 || total_bytes % MIB != 0 {
        return Err("align");
    }
    let need_profile = is_win || vcpus != 1 || ram != crate::mgmt::guest_cpu::DEFAULT_RAM_MIB;
    if need_profile && !crate::mgmt::guest_cpu::has_capacity_for(u64::MAX) {
        return Err("cpu");
    }
    if seed.is_some() && !crate::mgmt::cloud_init::has_capacity_for(u64::MAX) {
        return Err("seedfull");
    }
    let made = crate::mgmt::disk_store::carve(total_bytes / MIB)?;
    let dst_off = made.spare_off;
    if need_profile {
        if crate::mgmt::guest_cpu::save_profile(dst_off, vcpus, is_win, ram).is_err() {
            rollback_dst(dst_off, false, false);
            return Err("cpu");
        }
        crate::mgmt::megaraid::flush_guest_cpu();
    }
    if let Some(spec) = seed {
        if crate::mgmt::cloud_init::save(dst_off, spec).is_err() {
            rollback_dst(dst_off, need_profile, false);
            return Err("seedfull");
        }
        crate::mgmt::megaraid::flush_seeds();
    }
    let raced = with_clone(|j| {
        if j.state == CloneState::Cloning {
            return true;
        }
        j.state = CloneState::Cloning;
        j.src_off = src_off;
        j.dst_off = dst_off;
        j.total_bytes = total_bytes;
        j.copied_bytes = 0;
        j.dst_has_profile = need_profile;
        j.dst_has_seed = seed.is_some();
        false
    });
    if raced {
        rollback_dst(dst_off, need_profile, seed.is_some());
        return Err("busy");
    }
    log_clone("start", src_off, dst_off, total_bytes);
    Ok((dst_off, total_bytes))
}

/// Copy up to `max_chunks` of 64 KiB. `CLONE_LOCK` is released around I/O.
pub fn step_clone_with<F>(max_chunks: usize, mut copy_chunk: F) -> bool
where
    F: FnMut(u64, u64, u64, u64, &mut [u8]) -> crate::mgmt::megaraid::CloneChunkOutcome,
{
    let mut stepped = 0usize;
    while stepped < max_chunks {
        let snap = with_clone(|j| {
            if j.state != CloneState::Cloning {
                None
            } else {
                Some((
                    j.src_off,
                    j.dst_off,
                    j.total_bytes,
                    j.copied_bytes,
                    j.dst_has_profile,
                    j.dst_has_seed,
                ))
            }
        });
        let Some((src_off, dst_off, total_bytes, copied_bytes, dst_has_profile, dst_has_seed)) =
            snap
        else {
            return false;
        };
        if copied_bytes >= total_bytes {
            return finish_clone(src_off, dst_off, total_bytes, dst_has_profile, dst_has_seed);
        }
        let remain = total_bytes - copied_bytes;
        let chunk = if remain > CHUNK as u64 {
            CHUNK
        } else {
            remain as usize
        };
        let buf = clone_buf();
        match copy_chunk(
            src_off,
            dst_off,
            total_bytes,
            copied_bytes,
            &mut buf[..chunk],
        ) {
            crate::mgmt::megaraid::CloneChunkOutcome::Busy => {
                return with_clone(|j| j.state == CloneState::Cloning);
            }
            crate::mgmt::megaraid::CloneChunkOutcome::Failed => {
                let failed = with_clone(|j| {
                    if j.state == CloneState::Cloning && j.dst_off == dst_off {
                        j.state = CloneState::Failed;
                        Some((j.dst_off, j.dst_has_profile, j.dst_has_seed))
                    } else {
                        None
                    }
                });
                if let Some((dst, profile, seed)) = failed {
                    rollback_dst(dst, profile, seed);
                }
                return false;
            }
            crate::mgmt::megaraid::CloneChunkOutcome::Copied => {}
        }
        let done = with_clone(|j| {
            if j.state == CloneState::Cloning && j.dst_off == dst_off {
                j.copied_bytes = j.copied_bytes.saturating_add(chunk as u64);
                j.copied_bytes >= j.total_bytes
            } else {
                false
            }
        });
        stepped += 1;
        if done {
            return finish_clone(src_off, dst_off, total_bytes, dst_has_profile, dst_has_seed);
        }
    }
    with_clone(|j| j.state == CloneState::Cloning)
}

fn finish_clone(
    src_off: u64,
    dst_off: u64,
    total_bytes: u64,
    dst_has_profile: bool,
    dst_has_seed: bool,
) -> bool {
    let still = with_clone(|j| j.state == CloneState::Cloning && j.dst_off == dst_off);
    if !still {
        return false;
    }
    if !flush_clone() {
        with_clone(|j| {
            if j.state == CloneState::Cloning && j.dst_off == dst_off {
                j.state = CloneState::Failed;
            }
        });
        rollback_dst(dst_off, dst_has_profile, dst_has_seed);
        return false;
    }
    let finished = with_clone(|j| {
        if j.state == CloneState::Cloning && j.dst_off == dst_off {
            j.state = CloneState::Done;
            true
        } else {
            false
        }
    });
    if finished {
        log_clone("done", src_off, dst_off, total_bytes);
    }
    finished
}

/// Cancel an in-flight clone and roll the destination back.
pub fn cancel_clone() -> bool {
    let captured = with_clone(|j| {
        if j.state != CloneState::Cloning {
            return None;
        }
        j.state = CloneState::Canceled;
        Some((j.dst_off, j.dst_has_profile, j.dst_has_seed))
    });
    let Some((dst_off, profile, seed)) = captured else {
        return false;
    };
    rollback_dst(dst_off, profile, seed);
    log_clone("canceled", 0, dst_off, 0);
    true
}

fn any_guest_running() -> bool {
    (0..crate::guest::slot::MAX_GUESTS).any(crate::guest::slot::is_on)
}

/// Advance an in-flight clone. Idle when nothing is copying.
pub fn tick_clone() {
    if !with_clone(|j| j.state == CloneState::Cloning) {
        return;
    }
    let max_chunks = if any_guest_running() { 2 } else { 16 };
    #[cfg(feature = "uefi-bin")]
    {
        let _ = step_clone_with(max_chunks, |src, dst, total, rel, buf| {
            crate::mgmt::megaraid::perc_extent_copy_chunk(src, dst, total, rel, buf)
        });
    }
    #[cfg(not(feature = "uefi-bin"))]
    {
        let _ = max_chunks;
    }
}

/// `{"ok":true,"state":"...","src_off":...,"dst_off":...,"copied_bytes":...,"total_bytes":...}`
pub fn status_json(buf: &mut [u8]) -> usize {
    let job = with_clone(|j| *j);
    let mut n = 0usize;
    if !put(buf, &mut n, b"{\"ok\":true,\"state\":\"") {
        return 0;
    }
    if !put(buf, &mut n, job.state.as_str().as_bytes()) {
        return 0;
    }
    if !put(buf, &mut n, b"\",\"src_off\":") || !put_u64(buf, &mut n, job.src_off) {
        return 0;
    }
    if !put(buf, &mut n, b",\"dst_off\":") || !put_u64(buf, &mut n, job.dst_off) {
        return 0;
    }
    if !put(buf, &mut n, b",\"copied_bytes\":") || !put_u64(buf, &mut n, job.copied_bytes) {
        return 0;
    }
    if !put(buf, &mut n, b",\"total_bytes\":") || !put_u64(buf, &mut n, job.total_bytes) {
        return 0;
    }
    if !put(buf, &mut n, b"}") {
        return 0;
    }
    n
}

fn put(buf: &mut [u8], n: &mut usize, bytes: &[u8]) -> bool {
    if n.saturating_add(bytes.len()) > buf.len() {
        return false;
    }
    buf[*n..*n + bytes.len()].copy_from_slice(bytes);
    *n += bytes.len();
    true
}

fn put_u64(buf: &mut [u8], n: &mut usize, mut v: u64) -> bool {
    if v == 0 {
        return put(buf, n, b"0");
    }
    let mut tmp = [0u8; 20];
    let mut i = tmp.len();
    while v > 0 {
        i -= 1;
        tmp[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    put(buf, n, &tmp[i..])
}

#[cfg(test)]
#[path = "disk_clone_test.rs"]
mod disk_clone_test;
