//! PercLock (ADR-027 order 4). Mailbox, catalog, `bind_perc_span`, and the
//! virtio transfer bounce.
//!
//! Reentry is counted for one holder. On firmware the holder is the host
//! core. Host tests key it on the OS thread, because every test thread
//! reports core 0. `xfer_data_seg` holds the lock and then calls
//! `perc_image_read`, which takes it again on that same holder. A second
//! holder still waits. SerialLock is later in the order, so a perc path
//! may print while it holds this lock. It must not take NicLock.

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const NO_HOLDER: u64 = u64::MAX;

struct Ticket {
    next: AtomicU32,
    owner: AtomicU32,
    holder: AtomicU64,
    depth: AtomicU32,
}

static PERC: Ticket = Ticket {
    next: AtomicU32::new(0),
    owner: AtomicU32::new(0),
    holder: AtomicU64::new(NO_HOLDER),
    depth: AtomicU32::new(0),
};

#[cfg(not(test))]
fn holder_key() -> u64 {
    crate::arch::host_smp::this_core() as u64
}

#[cfg(test)]
fn holder_key() -> u64 {
    std::thread_local! {
        static KEY: u64 = {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            NEXT.fetch_add(1, Ordering::Relaxed)
        };
    }
    KEY.with(|key| *key)
}

pub struct Guard;

impl Guard {
    pub fn lock() -> Self {
        let key = holder_key();
        if PERC.holder.load(Ordering::Acquire) == key {
            PERC.depth.fetch_add(1, Ordering::AcqRel);
            return Guard;
        }
        let ticket = PERC.next.fetch_add(1, Ordering::AcqRel);
        while PERC.owner.load(Ordering::Acquire) != ticket {
            core::hint::spin_loop();
        }
        PERC.holder.store(key, Ordering::Release);
        PERC.depth.store(1, Ordering::Release);
        Guard
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let left = PERC.depth.fetch_sub(1, Ordering::AcqRel);
        if left == 1 {
            PERC.holder.store(NO_HOLDER, Ordering::Release);
            PERC.owner.fetch_add(1, Ordering::Release);
        }
    }
}
