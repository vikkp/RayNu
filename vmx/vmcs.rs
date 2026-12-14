//! VMCS region allocation and host-state management.
//!
//! Pillar: [V] · Proven Core · VERIFICATION: L0
//! Incorrect host-state = #1 escape vector (ADR-002).

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Opaque handle for a VMCS region (physical address owned by HV).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VmcsHandle {
    /// Host-physical address of the 4K-aligned VMCS region (stub: opaque id).
    pub id: u64,
}

/// Why a live VMCS bind or launch note was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmcsError {
    /// Physical address is 0 or not 4 KiB aligned.
    Misaligned,
    /// Revision id is 0 or has the shadow-VMCS bit set.
    BadRevision,
    /// Host RIP or host RSP is 0.
    BadHost,
    /// `(slot, vcpu)` is outside the 4×4 product table.
    BadIndex,
    /// No region is bound for this `(slot, vcpu)`.
    NotBound,
}

/// VMCS region metadata. A live product VMCS is one of these.
///
/// INVARIANTS:
///   - A hardware region is 4 KiB aligned
///   - Revision id is the non-shadow value from `IA32_VMX_BASIC`
///   - `launched` is set only after a successful launch note, and cleared on VMCLEAR
///   - Host RIP and host RSP are recorded here and are not guest-readable
///
/// VERIFICATION: L0 — see vmcs_spec.rs
#[derive(Clone, Copy)]
pub struct VmcsRegion {
    handle: VmcsHandle,
    revision: u32,
    launched: bool,
    host_rip: u64,
    host_rsp: u64,
}

impl VmcsRegion {
    /// Create a software-only VMCS placeholder (no VMPTRLD yet).
    ///
    /// INVARIANTS:
    ///   - Returned region is not launched
    ///   - Handle id is uniquely associated with this region in software
    ///
    /// VERIFICATION: L0
    pub fn new(id: u64) -> Self {
        crate::audit_log!(crate::audit::AuditEvent::VmcsCreated {
            vcpu_id: 0,
            vmcs_id: id,
        });
        Self {
            handle: VmcsHandle { id },
            revision: 0,
            launched: false,
            host_rip: 0,
            host_rsp: 0,
        }
    }

    /// Bind a hardware VMCS page.
    ///
    /// INVARIANTS:
    ///   - `phys` is 4 KiB aligned and non-zero
    ///   - `revision` is non-zero and bit 31 (shadow VMCS) is clear
    ///   - Host RIP and host RSP are non-zero
    ///   - The region is not launched
    pub fn bind(
        phys: u64,
        revision: u32,
        host_rip: u64,
        host_rsp: u64,
    ) -> Result<Self, VmcsError> {
        if phys == 0 || phys & 0xfff != 0 {
            return Err(VmcsError::Misaligned);
        }
        if revision == 0 || revision & (1 << 31) != 0 {
            return Err(VmcsError::BadRevision);
        }
        if host_rip == 0 || host_rsp == 0 {
            return Err(VmcsError::BadHost);
        }
        // No audit event here. `vcpu_id: 0` would be wrong for slot 1 and
        // for an AP. Slot build and AP start already record `VmcsCreated`
        // with the real id. Stop then Start rebinds this same page.
        Ok(Self {
            handle: VmcsHandle { id: phys },
            revision,
            launched: false,
            host_rip,
            host_rsp,
        })
    }

    pub fn handle(&self) -> VmcsHandle {
        self.handle
    }

    pub fn revision(&self) -> u32 {
        self.revision
    }

    pub fn host_rip(&self) -> u64 {
        self.host_rip
    }

    pub fn host_rsp(&self) -> u64 {
        self.host_rsp
    }

    pub fn is_launched(&self) -> bool {
        self.launched
    }

    /// Mark region as launched after successful VMLAUNCH (M1 stub).
    ///
    /// INVARIANTS:
    ///   - Pre: !launched
    ///   - Post: launched
    ///
    /// VERIFICATION: L0
    pub fn mark_launched(&mut self) {
        debug_assert!(!self.launched);
        self.launched = true;
    }

    /// VMCLEAR: the region is no longer launched. It stays bound.
    pub fn clear_launched(&mut self) {
        self.launched = false;
    }
}

/// Product `(slot, vcpu)` table. Matches `guest::slot::MAX_GUESTS` × `MAX_VCPUS`.
const SLOTS: usize = 4;
const VCPUS: usize = 4;
const LIVE_N: usize = SLOTS * VCPUS;

#[derive(Clone, Copy)]
struct LiveSlot {
    bound: bool,
    region: VmcsRegion,
}

impl LiveSlot {
    const fn empty() -> Self {
        Self {
            bound: false,
            region: VmcsRegion {
                handle: VmcsHandle { id: 0 },
                revision: 0,
                launched: false,
                host_rip: 0,
                host_rsp: 0,
            },
        }
    }
}

struct Lock<T> {
    flag: AtomicBool,
    value: UnsafeCell<T>,
}

impl<T> Lock<T> {
    const fn new(value: T) -> Self {
        Self {
            flag: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        while self
            .flag
            .compare_exchange_weak(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            core::hint::spin_loop();
        }
        struct Unlock<'a>(&'a AtomicBool);
        impl Drop for Unlock<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _unlock = Unlock(&self.flag);
        // SAFETY: this flag is the only lock, and this caller holds it.
        // KANI-TARGET: live VMCS table
        f(unsafe { &mut *self.value.get() })
    }
}

// SAFETY: the flag is the mutual exclusion for `value`. `T: Send` so a
// reference can move to another thread while the lock is held.
// KANI-TARGET: live VMCS table
unsafe impl<T: Send> Sync for Lock<T> {}

static LIVE: Lock<[LiveSlot; LIVE_N]> = Lock::new([LiveSlot::empty(); LIVE_N]);

fn index(slot: usize, vcpu: usize) -> Result<usize, VmcsError> {
    if slot >= SLOTS || vcpu >= VCPUS {
        Err(VmcsError::BadIndex)
    } else {
        Ok(slot * VCPUS + vcpu)
    }
}

/// Record the hardware VMCS `setup_guest_uefi_vmcs` just programmed.
pub fn live_bind(
    slot: usize,
    vcpu: usize,
    phys: u64,
    revision: u32,
    host_rip: u64,
    host_rsp: u64,
) -> Result<(), VmcsError> {
    let region = VmcsRegion::bind(phys, revision, host_rip, host_rsp)?;
    let i = index(slot, vcpu)?;
    LIVE.with(|slots| {
        slots[i].region = region;
        slots[i].bound = true;
    });
    Ok(())
}

/// Note VMLAUNCH / VMRESUME. The launched bit lives only in [`VmcsRegion`].
pub fn live_on_launch(slot: usize, vcpu: usize) -> Result<(), VmcsError> {
    let i = index(slot, vcpu)?;
    let became = LIVE.with(|slots| {
        let cell = &mut slots[i];
        if !cell.bound {
            return Err(VmcsError::NotBound);
        }
        if cell.region.host_rip == 0 || cell.region.host_rsp == 0 {
            return Err(VmcsError::BadHost);
        }
        if cell.region.is_launched() {
            return Ok(false);
        }
        cell.region.mark_launched();
        Ok(true)
    })?;
    if became {
        say_launched(slot, vcpu);
    }
    Ok(())
}

/// VMCLEAR: clear the launched bit. The region stays bound until stop.
pub fn live_on_vmclear(slot: usize, vcpu: usize) {
    let Ok(i) = index(slot, vcpu) else {
        return;
    };
    LIVE.with(|slots| {
        if slots[i].bound {
            slots[i].region.clear_launched();
        }
    });
}

/// Guest stop: drop every vCPU record for `slot`.
pub fn live_drop_slot(slot: usize) {
    if slot >= SLOTS {
        return;
    }
    LIVE.with(|slots| {
        for v in 0..VCPUS {
            let cell = &mut slots[slot * VCPUS + v];
            cell.bound = false;
            cell.region.clear_launched();
        }
    });
}

pub fn live_is_launched(slot: usize, vcpu: usize) -> bool {
    let Ok(i) = index(slot, vcpu) else {
        return false;
    };
    LIVE.with(|slots| slots[i].bound && slots[i].region.is_launched())
}

/// Record the host stack this core just wrote into the current VMCS.
///
/// Core migration rewrites `HOST_RSP`. The launched-bit check reads the
/// value stored here, so it has to follow the VMWRITE.
pub fn live_set_host_rsp(slot: usize, vcpu: usize, host_rsp: u64) -> Result<(), VmcsError> {
    if host_rsp == 0 {
        return Err(VmcsError::BadHost);
    }
    let i = index(slot, vcpu)?;
    LIVE.with(|slots| {
        if !slots[i].bound {
            return Err(VmcsError::NotBound);
        }
        slots[i].region.host_rsp = host_rsp;
        Ok(())
    })
}

#[cfg(test)]
pub fn live_host_rsp_for_test(slot: usize, vcpu: usize) -> Option<u64> {
    let i = index(slot, vcpu).ok()?;
    LIVE.with(|slots| {
        if slots[i].bound {
            Some(slots[i].region.host_rsp())
        } else {
            None
        }
    })
}

pub fn live_bound_phys(slot: usize, vcpu: usize) -> Option<u64> {
    let i = index(slot, vcpu).ok()?;
    LIVE.with(|slots| {
        if slots[i].bound {
            Some(slots[i].region.handle().id)
        } else {
            None
        }
    })
}

#[cfg(target_os = "uefi")]
fn say_launched(slot: usize, vcpu: usize) {
    static SAID: AtomicU32 = AtomicU32::new(0);
    let bit = 1u32 << (slot * VCPUS + vcpu);
    if SAID.fetch_or(bit, Ordering::AcqRel) & bit != 0 {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B23 vmcs launched slot=");
    write_u(slot as u64);
    crate::boot::serial::write_str_nowait(" vcpu=");
    write_u(vcpu as u64);
    crate::boot::serial::write_byte_nowait(b'\n');
}

#[cfg(not(target_os = "uefi"))]
fn say_launched(_slot: usize, _vcpu: usize) {}

#[cfg(target_os = "uefi")]
fn write_u(mut n: u64) {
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

#[cfg(test)]
pub fn reset_live_for_test() {
    LIVE.with(|slots| {
        for cell in slots.iter_mut() {
            *cell = LiveSlot::empty();
        }
    });
}

#[cfg(test)]
#[path = "vmcs_test.rs"]
mod vmcs_test;
