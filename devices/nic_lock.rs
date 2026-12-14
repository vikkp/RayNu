//! NicLock (ADR-027 order 3). One ticket for the BCM5720 `:39` rings and
//! every guest's virtio-net RX staging ring.
//!
//! The hold is leaf-short. `egress_recv` drops it before `post_to_slots`
//! takes it again for `stage_push`. This lock is not reentrant.

use core::sync::atomic::{AtomicU32, Ordering};

struct Ticket {
    next: AtomicU32,
    owner: AtomicU32,
}

static NIC: Ticket = Ticket {
    next: AtomicU32::new(0),
    owner: AtomicU32::new(0),
};

pub struct Guard;

impl Guard {
    pub fn lock() -> Self {
        let ticket = NIC.next.fetch_add(1, Ordering::AcqRel);
        while NIC.owner.load(Ordering::Acquire) != ticket {
            core::hint::spin_loop();
        }
        Guard
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        NIC.owner.fetch_add(1, Ordering::Release);
    }
}
