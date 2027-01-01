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
enum CloneIo {
    Idle,
    Reading {
        token: crate::mgmt::megaraid::PercToken,
        rel_off: u64,
        len: usize,
    },
    WriteReady {
        rel_off: u64,
        len: usize,
    },
    Writing {
        token: crate::mgmt::megaraid::PercToken,
        rel_off: u64,
        len: usize,
    },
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
    io: CloneIo,
    cancel_pending: bool,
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
            io: CloneIo::Idle,
            cancel_pending: false,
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

/// True while any clone is copying.
pub fn is_any_busy() -> bool {
    with_clone(|j| j.state == CloneState::Cloning)
}

pub fn reset_for_test() {
    let token = with_clone(|j| {
        let token = match j.io {
            CloneIo::Reading { token, .. } | CloneIo::Writing { token, .. } => Some(token),
            _ => None,
        };
        *j = CloneJob::idle();
        token
    });
    if let Some(token) = token {
        crate::mgmt::megaraid::perc_async_orphan(token);
    }
}

/// Next copy offset. Chunk 0 is last so a crash never leaves a bootable header
/// on a half-copied destination.
fn next_chunk(total: u64, copied: u64) -> Option<(u64, usize)> {
    if copied >= total || total < CHUNK as u64 || total % CHUNK as u64 != 0 {
        return None;
    }
    let n = total / CHUNK as u64;
    let done = copied / CHUNK as u64;
    if done + 1 < n {
        Some(((done + 1) * CHUNK as u64, CHUNK))
    } else if done + 1 == n {
        Some((0, CHUNK))
    } else {
        None
    }
}

fn rollback_dst(dst_off: u64, dst_has_profile: bool, dst_has_seed: bool) {
    if dst_off == 0 {
        return;
    }
    let _ = crate::mgmt::disk_store::delete_disk(dst_off);
    crate::mgmt::guest_tools::forget(dst_off);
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
        crate::mgmt::megaraid::perc_spare_flush()
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        true
    }
}

/// Carve a writable copy of `src_off` and start the incremental copy.
/// Returns `(dst_off, total_bytes)`. Does not copy vNIC, autostart, NVRAM,
/// the template flag, or a B17 CPU pin. The clone starts on auto placement
/// so two clones never share the source's pinned cores.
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
    if crate::mgmt::guest_snap::is_any_busy() {
        return Err("snap_busy");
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
    if crate::mgmt::thin_store::is_thin(src_off) {
        return Err("thin");
    }
    if is_busy(src_off) || crate::mgmt::disk_store::is_cloning_extent(src_off) {
        return Err("cloning");
    }
    if crate::mgmt::backup::is_busy(src_off) {
        return Err("backing_up");
    }
    if crate::mgmt::nfs_store::is_busy_disk(src_off) {
        return Err("nfs_busy");
    }
    if crate::mgmt::iscsi_store::is_busy_disk(src_off) {
        return Err("iscsi_busy");
    }
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        if !crate::mgmt::megaraid::perc_async_ready() {
            return Err("unready");
        }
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
    let made = crate::mgmt::disk_store::carve_cloning(total_bytes / MIB)?;
    let dst_off = made.spare_off;
    crate::mgmt::guest_pin::forget(dst_off);
    // B18: a clone starts unlimited, even when a stale quota names `dst_off`.
    crate::mgmt::guest_quota::forget(dst_off);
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
        j.io = CloneIo::Idle;
        j.cancel_pending = false;
        false
    });
    if raced {
        rollback_dst(dst_off, need_profile, seed.is_some());
        return Err("busy");
    }
    crate::mgmt::guest_tools::forget(src_off);
    crate::mgmt::guest_tools::forget(dst_off);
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
        let Some((rel_off, chunk)) = next_chunk(total_bytes, copied_bytes) else {
            return finish_clone(src_off, dst_off, total_bytes, dst_has_profile, dst_has_seed);
        };
        let buf = clone_buf();
        match copy_chunk(
            src_off,
            dst_off,
            total_bytes,
            rel_off,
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
    if !flush_clone() || crate::mgmt::disk_store::finish_cloning(dst_off).is_err() {
        with_clone(|j| {
            if j.state == CloneState::Cloning && j.dst_off == dst_off {
                j.state = CloneState::Failed;
                j.io = CloneIo::Idle;
            }
        });
        rollback_dst(dst_off, dst_has_profile, dst_has_seed);
        return false;
    }
    let finished = with_clone(|j| {
        if j.state == CloneState::Cloning && j.dst_off == dst_off {
            j.state = CloneState::Done;
            j.io = CloneIo::Idle;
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
    enum CancelNow {
        No,
        Defer,
        Now {
            dst_off: u64,
            profile: bool,
            seed: bool,
            token: Option<crate::mgmt::megaraid::PercToken>,
        },
    }
    let action = with_clone(|j| {
        if j.state != CloneState::Cloning {
            return CancelNow::No;
        }
        match j.io {
            CloneIo::Writing { .. } => {
                j.cancel_pending = true;
                CancelNow::Defer
            }
            CloneIo::Reading { token, .. } => {
                j.state = CloneState::Canceled;
                j.io = CloneIo::Idle;
                j.cancel_pending = false;
                CancelNow::Now {
                    dst_off: j.dst_off,
                    profile: j.dst_has_profile,
                    seed: j.dst_has_seed,
                    token: Some(token),
                }
            }
            CloneIo::Idle | CloneIo::WriteReady { .. } => {
                j.state = CloneState::Canceled;
                j.io = CloneIo::Idle;
                j.cancel_pending = false;
                CancelNow::Now {
                    dst_off: j.dst_off,
                    profile: j.dst_has_profile,
                    seed: j.dst_has_seed,
                    token: None,
                }
            }
        }
    });
    match action {
        CancelNow::No => false,
        CancelNow::Defer => true,
        CancelNow::Now {
            dst_off,
            profile,
            seed,
            token,
        } => {
            if let Some(token) = token {
                crate::mgmt::megaraid::perc_async_orphan(token);
            }
            rollback_dst(dst_off, profile, seed);
            log_clone("canceled", 0, dst_off, 0);
            true
        }
    }
}

fn any_guest_running() -> bool {
    (0..crate::guest::slot::MAX_GUESTS).any(crate::guest::slot::is_on)
}

/// Advance an in-flight clone. Idle when nothing is copying.
pub fn tick_clone() {
    if !with_clone(|j| j.state == CloneState::Cloning) {
        return;
    }
    let max_steps = if any_guest_running() { 1 } else { 16 };
    #[cfg(any(feature = "uefi-bin", test))]
    {
        if crate::mgmt::megaraid::perc_async_ready() {
            for _ in 0..max_steps {
                if !tick_clone_once() {
                    break;
                }
            }
        }
    }
    #[cfg(not(any(feature = "uefi-bin", test)))]
    {
        let _ = max_steps;
    }
}

fn fail_clone() {
    let failed = with_clone(|j| {
        if j.state != CloneState::Cloning {
            return None;
        }
        j.state = CloneState::Failed;
        j.io = CloneIo::Idle;
        j.cancel_pending = false;
        Some((j.dst_off, j.dst_has_profile, j.dst_has_seed))
    });
    if let Some((dst, profile, seed)) = failed {
        rollback_dst(dst, profile, seed);
    }
}

fn cancel_after_write() {
    let captured = with_clone(|j| {
        if j.state != CloneState::Cloning {
            return None;
        }
        j.state = CloneState::Canceled;
        j.io = CloneIo::Idle;
        j.cancel_pending = false;
        Some((j.dst_off, j.dst_has_profile, j.dst_has_seed))
    });
    if let Some((dst, profile, seed)) = captured {
        rollback_dst(dst, profile, seed);
        log_clone("canceled", 0, dst, 0);
    }
}

/// One non-blocking clone step. `false` means stop this tick.
fn tick_clone_once() -> bool {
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
                j.io,
                j.cancel_pending,
            ))
        }
    });
    let Some((src_off, dst_off, total_bytes, copied_bytes, dst_has_profile, dst_has_seed, io, cancel_pending)) =
        snap
    else {
        return false;
    };
    match io {
        CloneIo::Idle => {
            let Some((rel_off, len)) = next_chunk(total_bytes, copied_bytes) else {
                let _ = finish_clone(src_off, dst_off, total_bytes, dst_has_profile, dst_has_seed);
                return false;
            };
            match crate::mgmt::megaraid::perc_async_submit_extent_read(
                src_off, total_bytes, rel_off, len,
            ) {
                Ok(token) => {
                    with_clone(|j| {
                        if j.state == CloneState::Cloning && j.dst_off == dst_off {
                            j.io = CloneIo::Reading {
                                token,
                                rel_off,
                                len,
                            };
                        }
                    });
                    true
                }
                Err(crate::mgmt::megaraid::PercSubmitErr::Full) => false,
                Err(_) => {
                    fail_clone();
                    false
                }
            }
        }
        CloneIo::Reading { token, rel_off, len } => {
            match crate::mgmt::megaraid::perc_async_poll(token) {
                crate::mgmt::megaraid::PercPoll::Pending => false,
                crate::mgmt::megaraid::PercPoll::TimedOut => {
                    crate::mgmt::megaraid::perc_async_orphan(token);
                    fail_clone();
                    false
                }
                crate::mgmt::megaraid::PercPoll::Done { ok } => {
                    let buf = clone_buf();
                    let copied = crate::mgmt::megaraid::perc_async_finish_and_release(
                        token,
                        Some(&mut buf[..len]),
                    );
                    if !ok || !copied {
                        fail_clone();
                        return false;
                    }
                    if cancel_pending {
                        cancel_after_write();
                        return false;
                    }
                    submit_clone_write(dst_off, total_bytes, rel_off, len)
                }
            }
        }
        CloneIo::WriteReady { rel_off, len } => {
            submit_clone_write(dst_off, total_bytes, rel_off, len)
        }
        CloneIo::Writing { token, len, .. } => {
            match crate::mgmt::megaraid::perc_async_poll(token) {
                crate::mgmt::megaraid::PercPoll::Pending => false,
                crate::mgmt::megaraid::PercPoll::TimedOut => {
                    crate::mgmt::megaraid::perc_async_orphan(token);
                    fail_clone();
                    false
                }
                crate::mgmt::megaraid::PercPoll::Done { ok } => {
                    let finished =
                        crate::mgmt::megaraid::perc_async_finish_and_release(token, None);
                    if cancel_pending {
                        cancel_after_write();
                        return false;
                    }
                    if !ok || !finished {
                        fail_clone();
                        return false;
                    }
                    let done = with_clone(|j| {
                        if j.state == CloneState::Cloning && j.dst_off == dst_off {
                            j.copied_bytes = j.copied_bytes.saturating_add(len as u64);
                            j.io = CloneIo::Idle;
                            j.copied_bytes >= j.total_bytes
                        } else {
                            false
                        }
                    });
                    if done {
                        let _ = finish_clone(
                            src_off,
                            dst_off,
                            total_bytes,
                            dst_has_profile,
                            dst_has_seed,
                        );
                        return false;
                    }
                    true
                }
            }
        }
    }
}

fn submit_clone_write(dst_off: u64, total_bytes: u64, rel_off: u64, len: usize) -> bool {
    let buf = clone_buf();
    match crate::mgmt::megaraid::perc_async_submit_extent_write(
        dst_off,
        total_bytes,
        rel_off,
        &buf[..len],
    ) {
        Ok(token) => {
            with_clone(|j| {
                if j.state == CloneState::Cloning && j.dst_off == dst_off {
                    j.io = CloneIo::Writing {
                        token,
                        rel_off,
                        len,
                    };
                }
            });
            true
        }
        Err(crate::mgmt::megaraid::PercSubmitErr::Full) => {
            with_clone(|j| {
                if j.state == CloneState::Cloning && j.dst_off == dst_off {
                    j.io = CloneIo::WriteReady { rel_off, len };
                }
            });
            false
        }
        Err(_) => {
            fail_clone();
            false
        }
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
