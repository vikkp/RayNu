use super::*;

/// Build a tiny stack-backed allocator; bitmap storage must outlive `a`.
unsafe fn tiny_alloc(capacity: u64, words: &mut [u64; 64]) -> FrameAllocator {
    let base = 0x1000u64;
    FrameAllocator::new(base, capacity, words.as_mut_ptr() as u64).unwrap()
}

#[test]
fn allocate_then_free() {
    let mut words = [0u64; 64];
    let mut a = unsafe { tiny_alloc(4, &mut words) };
    let f = a.allocate_frame().unwrap();
    assert!(a.is_allocated(f));
    assert!(a.free_frame(f).is_ok());
    assert!(!a.is_allocated(f));
}

#[test]
fn no_double_alloc_same_frame() {
    let mut words = [0u64; 64];
    let mut a = unsafe { tiny_alloc(2, &mut words) };
    let f0 = a.allocate_frame().unwrap();
    let f1 = a.allocate_frame().unwrap();
    assert_ne!(f0, f1);
    assert!(a.allocate_frame().is_none());
}

#[test]
fn double_free_rejected() {
    let mut words = [0u64; 64];
    let mut a = unsafe { tiny_alloc(2, &mut words) };
    let f = a.allocate_frame().unwrap();
    a.free_frame(f).unwrap();
    assert_eq!(a.free_frame(f), Err(AllocError::DoubleFree));
}

#[test]
fn freelist_reuses_frame() {
    let mut words = [0u64; 64];
    let mut a = unsafe { tiny_alloc(2, &mut words) };
    let f0 = a.allocate_frame().unwrap();
    a.free_frame(f0).unwrap();
    let f1 = a.allocate_frame().unwrap();
    assert_eq!(f0, f1);
}

#[test]
fn selftest_ok() {
    let mut words = [0u64; 64];
    let mut a = unsafe { tiny_alloc(8, &mut words) };
    assert!(run_allocator_selftest(&mut a).is_ok());
    assert!(allocator_selftest_ok());
    assert_eq!(a.allocated_count(), 0);
}

/// Nested `4225b4d`: free-then-contiguous reused firmware-scratched
/// report-RAM as `load kernel=0x8200000`. Withhold keeps the run allocated.
#[test]
fn withheld_run_not_reused_by_contiguous() {
    let mut words = [0u64; 64];
    let mut a = unsafe { tiny_alloc(16, &mut words) };
    let report = a.allocate_contiguous(4).unwrap();
    let kernel = a.allocate_contiguous(4).unwrap();
    assert_ne!(kernel, report);
    assert_eq!(kernel.to_phys(), report.to_phys() + 4 * 4096);
}

#[test]
fn freed_run_is_reused_by_contiguous() {
    let mut words = [0u64; 64];
    let mut a = unsafe { tiny_alloc(16, &mut words) };
    let report = a.allocate_contiguous(4).unwrap();
    for i in 0..4 {
        a.free_frame(PhysFrame::from_phys(report.to_phys() + i * 4096))
            .unwrap();
    }
    let kernel = a.allocate_contiguous(4).unwrap();
    assert_eq!(kernel, report);
}

#[test]
fn marker_and_geometry() {
    assert_eq!(M2_ALLOC_OK_MARKER, "RAYNU-V-M2-ALLOC-OK");
    assert_eq!(FrameAllocator::bitmap_pages_needed(1), 1);
    assert_eq!(FrameAllocator::bitmap_pages_needed(32768), 1);
    assert_eq!(FrameAllocator::bitmap_pages_needed(32769), 2);
    let f = PhysFrame::from_phys(0x1784000);
    assert_eq!(f.to_phys(), 0x1784000);
}

/// Bounded ADR-002 check: distinct alloc + double-free rejected.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(16)]
fn kani_alloc_no_alias_double_free_rejected() {
    let mut words = [0u64; 64];
    // SAFETY: stack bitmap; capacity 4 fits in words.
    let mut a = unsafe { tiny_alloc(4, &mut words) };
    let f0 = a.allocate_frame().unwrap();
    let f1 = a.allocate_frame().unwrap();
    assert_ne!(f0, f1);
    assert!(a.is_allocated(f0) && a.is_allocated(f1));
    a.free_frame(f0).unwrap();
    assert_eq!(a.free_frame(f0), Err(AllocError::DoubleFree));
    let f2 = a.allocate_frame().unwrap();
    assert_eq!(f2, f0);
}

/// Multi-word bitmap: prefix `60..=63` then a 4-page, 4-aligned run that
/// crosses bit 63 (`words[0]`) into bit 64 (`words[1]`). The freed slot is
/// any index in that run. Length and alignment stay constant so CBMC can
/// unwind the scan; a symbolic length in this loop took minutes.
/// Kani rejects an out-of-bounds `wrapping_add` or `1u64 << bit`.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(80)]
fn kani_alloc_multiword_boundary() {
    let prefix_off: u8 = kani::any();
    kani::assume(prefix_off <= 3);
    let free_off: u8 = kani::any();
    kani::assume(free_off < 4);
    let n = 4u64;
    let align = 4u64;
    let prefix = 60u64 + u64::from(prefix_off);

    let mut words = [0u64; 2];
    // SAFETY: two qwords cover 128 bits; capacity 70 stays inside them.
    let mut a = unsafe { FrameAllocator::new(0x2000, 70, words.as_mut_ptr() as u64).unwrap() };
    let first = match prefix_off {
        0 => a.allocate_contiguous(60).unwrap(),
        1 => a.allocate_contiguous(61).unwrap(),
        2 => a.allocate_contiguous(62).unwrap(),
        _ => a.allocate_contiguous(63).unwrap(),
    };
    assert_eq!(first.0, 0x2000 >> 12);
    let Some(span) = a.allocate_contiguous_aligned(n, align) else {
        kani::assume(false);
        return;
    };
    let index = span.0 - first.0;
    // Include bit 63 and bit 64, and stay inside the 70-frame pool.
    if !(index <= 63 && index + n > 64 && index + n < 70) {
        kani::assume(false);
        return;
    }
    assert_eq!(span.0 & (align - 1), 0);
    for i in 0..4 {
        assert!(a.is_allocated(PhysFrame(span.0 + i)));
    }
    let across = PhysFrame(span.0 + u64::from(free_off));
    assert!(a.free_frame(across).is_ok());
    assert!(!a.is_allocated(across));
    assert_eq!(a.free_frame(across), Err(AllocError::DoubleFree));
    assert_eq!(a.free_frame(PhysFrame(0)), Err(AllocError::InvalidFrame));
    assert_eq!(a.allocated_count(), prefix + n - 1);
}

/// `run_allocator_selftest` writes `ALLOC_SELFTEST_OK` through the unsafe static.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(16)]
fn kani_alloc_selftest_sets_ok() {
    let mut words = [0u64; 1];
    // SAFETY: one qword covers capacity 8.
    let mut a = unsafe { FrameAllocator::new(0x1000, 8, words.as_mut_ptr() as u64).unwrap() };
    assert!(run_allocator_selftest(&mut a).is_ok());
    assert!(allocator_selftest_ok());
    assert_eq!(a.allocated_count(), 0);
}
