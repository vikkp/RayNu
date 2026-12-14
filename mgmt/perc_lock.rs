//! PercLock (ADR-027 order 4). Mailbox, catalog, `bind_perc_span`, and the
//! virtio transfer bounce.
//!
//! Same-core reentry is counted. `xfer_data_seg` holds the lock and then
//! calls `perc_image_read`, which takes it again on that core. A second
//! core still waits. SerialLock is later in the order, so a perc path may
//! print while it holds this lock. It must not take NicLock.

use core::sync::atomic::{AtomicU32, AtomicU8, Ordering};

const NO_CORE: u8 = 0xff;

struct Ticket {
    next: AtomicU32,
    owner: AtomicU32,
    holder: AtomicU8,
    depth: AtomicU32,
}

static PERC: Ticket = Ticket {
    next: AtomicU32::new(0),
    owner: AtomicU32::new(0),
    holder: AtomicU8::new(NO_CORE),
    depth: AtomicU32::new(0),
};

pub struct Guard {
    release: bool,
}

impl Guard {
    pub fn lock() -> Self {
        let core = crate::arch::host_smp::this_core().min(254) as u8;
        if PERC.holder.load(Ordering::Acquire) == core {
            PERC.depth.fetch_add(1, Ordering::AcqRel);
            return Guard { release: false };
        }
        let ticket = PERC.next.fetch_add(1, Ordering::AcqRel);
        while PERC.owner.load(Ordering::Acquire) != ticket {
            core::hint::spin_loop();
        }
        PERC.holder.store(core, Ordering::Release);
        PERC.depth.store(1, Ordering::Release);
        Guard { release: true }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if !self.release {
            PERC.depth.fetch_sub(1, Ordering::AcqRel);
            return;
        }
        let left = PERC.depth.fetch_sub(1, Ordering::AcqRel);
        if left == 1 {
            PERC.holder.store(NO_CORE, Ordering::Release);
            PERC.owner.fetch_add(1, Ordering::Release);
        }
    }
}
