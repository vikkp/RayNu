use super::*;
use crate::memory::PhysFrame;

fn span_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn exclusive_ownership() {
    let mut ept = EptMap::new();
    ept.map(1, 0x1000, PhysFrame(3), EptPermissions::READ_WRITE)
        .unwrap();
    assert_eq!(ept.owner_of(PhysFrame(3)), Some(1));
    assert_eq!(
        ept.map(2, 0x2000, PhysFrame(3), EptPermissions::READ_WRITE),
        Err(EptError::AlreadyOwned)
    );
    assert!(ept.check_invariants());
}

#[test]
fn unmap_releases_frame() {
    let mut ept = EptMap::new();
    ept.map(1, 0x1000, PhysFrame(3), EptPermissions::READ_WRITE)
        .unwrap();
    assert_eq!(ept.unmap(1, 0x1000).unwrap(), PhysFrame(3));
    ept.map(2, 0x2000, PhysFrame(3), EptPermissions::READ_WRITE)
        .unwrap();
    assert_eq!(ept.len(), 1);
}

#[test]
fn rejects_guest_zero() {
    let mut ept = EptMap::new();
    assert_eq!(
        ept.map(0, 0x1000, PhysFrame(1), EptPermissions::READ_WRITE),
        Err(EptError::InvalidGuest)
    );
}

#[test]
fn from_phys_roundtrip() {
    let f = PhysFrame::from_phys(0x1784000);
    assert_eq!(f.0, 0x1784);
    assert_eq!(f.to_phys(), 0x1784000);
}

#[test]
fn ownership_selftest_happy_path() {
    assert!(run_ownership_selftest(0x2000, 0x3000, 0x4000).is_ok());
    assert!(ownership_selftest_ok());
}

#[test]
fn marker_stable() {
    assert_eq!(M2_OWN_OK_MARKER, "RAYNU-V-M2-OWN-OK");
    assert_eq!(M2_BRINGUP_GUEST_ID, 1);
}

#[test]
fn precise_range_claim() {
    assert!(claim_precise_identity_ranges().is_ok());
    assert!(precise_ranges_ok());
    let ranges = core::ptr::addr_of!(PRECISE_RANGES);
    // SAFETY: single-threaded test; ranges filled by claim above.
    unsafe {
        assert!((*ranges).contains_gpa(M2_BRINGUP_GUEST_ID, 0));
        assert!((*ranges).contains_gpa(
            M2_BRINGUP_GUEST_ID,
            crate::guest::linux_boot::GUEST_RAM_BYTES - 0x1000
        ));
        assert!(!(*ranges).contains_gpa(
            M2_BRINGUP_GUEST_ID,
            crate::arch::apic::DEFAULT_APIC_PHYS
        ));
    }
}

#[test]
fn precise_range_claim_with_g1_hole() {
    use super::{claim_precise_with_guest1_hole, M4_GUEST1_ID};
    use crate::memory::ept_hw::TWO_MIB;
    let guest_ram = crate::guest::linux_boot::GUEST_RAM_BYTES;
    let g1 = guest_ram; // 256 MiB — above e820, inside precise window
    assert!(claim_precise_with_guest1_hole(g1, TWO_MIB).is_ok());
    let ranges = core::ptr::addr_of!(PRECISE_RANGES);
    // SAFETY: single-threaded test.
    unsafe {
        assert!((*ranges).contains_gpa(M2_BRINGUP_GUEST_ID, 0));
        assert!((*ranges).contains_gpa(M2_BRINGUP_GUEST_ID, guest_ram - 0x1000));
        assert!((*ranges).contains_gpa(M4_GUEST1_ID, g1));
        assert!(!(*ranges).contains_gpa(M2_BRINGUP_GUEST_ID, g1));
        assert!(!(*ranges).contains_gpa(M4_GUEST1_ID, 0));
    }
}

#[test]
fn precise_range_claim_with_shell_holes() {
    use super::{
        claim_precise_with_shell_holes, M4_GUEST1_ID, M4_GUEST2_ID, M4_GUEST3_ID,
    };
    use crate::memory::ept_hw::TWO_MIB;
    let guest_ram = crate::guest::linux_boot::GUEST_RAM_BYTES;
    let g1 = guest_ram;
    let g2 = guest_ram + TWO_MIB;
    let g3 = guest_ram + 2 * TWO_MIB;
    assert!(claim_precise_with_shell_holes(&[
        (g1, TWO_MIB, M4_GUEST1_ID),
        (g2, TWO_MIB, M4_GUEST2_ID),
        (g3, TWO_MIB, M4_GUEST3_ID),
    ])
    .is_ok());
    let ranges = core::ptr::addr_of!(PRECISE_RANGES);
    // SAFETY: single-threaded test.
    unsafe {
        assert!((*ranges).contains_gpa(M2_BRINGUP_GUEST_ID, 0));
        assert!((*ranges).contains_gpa(M4_GUEST1_ID, g1));
        assert!((*ranges).contains_gpa(M4_GUEST2_ID, g2));
        assert!((*ranges).contains_gpa(M4_GUEST3_ID, g3));
        assert!(!(*ranges).contains_gpa(M2_BRINGUP_GUEST_ID, g2));
    }
}

/// Bounded ADR-004 check: two guests cannot own the same HPA.
///
/// Concrete GPAs keep CBMC inside the Kani `MAP_CAP=8` unwind budget.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(16)]
fn kani_no_double_map_same_hpa() {
    let mut ept = EptMap::new();
    let frame = PhysFrame(3);
    assert!(ept
        .map(1, 0x1000, frame, EptPermissions::READ_WRITE)
        .is_ok());
    assert_eq!(
        ept.map(2, 0x2000, frame, EptPermissions::READ_WRITE),
        Err(EptError::AlreadyOwned)
    );
    assert_eq!(ept.owner_of(frame), Some(1));
    assert!(ept.check_invariants());
}

#[test]
fn hpa_span_overlap_stop_and_reregister() {
    let _g = span_lock();
    reset_hpa_spans_for_test();
    let two_m = 2 * 1024 * 1024;
    register_hpa_span(0, 0x200000, two_m, HpaSpanClass::Exclusive).unwrap();
    register_hpa_span(0, 0x200000, two_m, HpaSpanClass::Exclusive).unwrap();
    assert_eq!(hpa_span_count_for_test(), 1);
    assert_eq!(
        register_hpa_span(1, 0x200000, two_m, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );
    assert_eq!(
        register_hpa_span(1, 0x280000, 4096, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );
    unregister_hpa_slot(0);
    assert_eq!(hpa_span_count_for_test(), 0);
    register_hpa_span(1, 0x200000, two_m, HpaSpanClass::Exclusive).unwrap();
    unregister_hpa_slot(1);
    register_hpa_span(0, 0x400000, two_m, HpaSpanClass::SharedReadOnly).unwrap();
    register_hpa_span(1, 0x400000, two_m, HpaSpanClass::SharedReadOnly).unwrap();
    assert_eq!(
        register_hpa_span(1, 0x400000, 4096, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );
    assert_eq!(
        register_hpa_span(0, 0, 4096, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Empty)
    );
    unregister_hpa_slot(0);
    unregister_hpa_slot(1);
    assert_eq!(hpa_span_count_for_test(), 0);
}

#[test]
fn bridged_three_span_chain_is_one_row() {
    let _g = span_lock();
    reset_hpa_spans_for_test();
    let chain = 0xE000_1000u64;
    register_hpa_span(0, chain, 0x1000, HpaSpanClass::Exclusive).unwrap();
    register_hpa_span(0, chain + 0x2000, 0x1000, HpaSpanClass::Exclusive).unwrap();
    assert_eq!(hpa_span_count_for_test(), 2);
    register_hpa_span(0, chain + 0x1000, 0x1000, HpaSpanClass::Exclusive).unwrap();
    assert_eq!(hpa_span_count_for_test(), 1);
    assert_eq!(
        register_hpa_span(1, chain, 0x3000, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );
    unregister_hpa_slot(0);
    unregister_hpa_slot(1);
    assert_eq!(hpa_span_count_for_test(), 0);
}

#[test]
fn two_guests_coalesce_a_thousand_report_ram_pages() {
    let _g = span_lock();
    reset_hpa_spans_for_test();
    let two_m = 2 * 1024 * 1024;
    let base0 = 0x2_0000_0000u64;
    let base1 = base0 + 1008 * two_m + two_m;
    for i in 0..1008u64 {
        register_hpa_span(0, base0 + i * two_m, two_m, HpaSpanClass::Exclusive).unwrap();
        register_hpa_span(1, base1 + i * two_m, two_m, HpaSpanClass::Exclusive).unwrap();
    }
    register_hpa_span(0, base0 + 4096, 4096, HpaSpanClass::Exclusive).unwrap();
    assert!(hpa_span_count_for_test() < 16);
    assert_eq!(
        register_hpa_span(1, base0, two_m, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );
}

#[cfg(kani)]
fn span_class(shared: bool) -> HpaSpanClass {
    if shared {
        HpaSpanClass::SharedReadOnly
    } else {
        HpaSpanClass::Exclusive
    }
}

/// Live span lock: empty and wrapping ranges fail closed, a cross-slot
/// exclusive overlap fails closed, shared-read-only overlap is accepted,
/// same-slot neighbors coalesce, and unregister keeps the other slot.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(10)]
fn kani_ept_hpa_span_register_overlap_and_unregister() {
    reset_hpa_spans_for_test();
    let slot1: u8 = kani::any();
    let slot2: u8 = kani::any();
    let h1: u64 = kani::any();
    let b1: u64 = kani::any();
    let h2: u64 = kani::any();
    let b2: u64 = kani::any();
    let class1 = span_class(kani::any());
    let class2 = span_class(kani::any());
    // The table scan is `SPAN_CAP` (8 under Kani). Values stay in a 2-slot,
    // 4-byte window so empty, overlap, shared-read-only, and coalesce are
    // all reachable without a free `u64` range.
    kani::assume(slot1 < 2 && slot2 < 2);
    kani::assume((h1 == 0 || h1 == 1) && (b1 == 0 || b1 == 2));
    kani::assume((h2 == 0 || h2 == 1 || h2 == 3) && (b2 == 0 || b2 == 2));

    let r1 = register_hpa_span(slot1, h1, b1, class1);
    if h1 == 0 || b1 == 0 {
        assert_eq!(r1, Err(HpaSpanError::Empty));
    } else {
        assert!(r1.is_ok());
    }
    let r2 = register_hpa_span(slot2, h2, b2, class2);
    let both_shared =
        class1 == HpaSpanClass::SharedReadOnly && class2 == HpaSpanClass::SharedReadOnly;
    let overlap = h1 < h2 + b2 && h2 < h1 + b1;
    if h2 == 0 || b2 == 0 || h2 == u64::MAX {
        assert_eq!(r2, Err(HpaSpanError::Empty));
    } else if r1.is_ok() && slot1 != slot2 && overlap && !both_shared {
        assert_eq!(r2, Err(HpaSpanError::Overlap));
    } else {
        assert!(r2.is_ok());
    }
    if r1.is_ok() && r2.is_ok() && slot1 == slot2 && class1 == class2 && (h1 + b1 == h2 || overlap)
    {
        assert_eq!(hpa_span_count_for_test(), 1);
    }
    if r1.is_ok() && r2.is_ok() && slot1 != slot2 {
        unregister_hpa_slot(slot1);
        assert!(register_hpa_span(slot2, h2, b2, class2).is_ok());
        assert_eq!(
            register_hpa_span(slot1, h2, b2, HpaSpanClass::Exclusive),
            Err(HpaSpanError::Overlap)
        );
    }

    reset_hpa_spans_for_test();
    assert_eq!(
        register_hpa_span(0, u64::MAX, 2, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Empty)
    );
}

/// `claim_precise_with_shell_holes` writes the precise-range static. An empty
/// claim and one in-window hole both set the latch. A zero-length hole does not.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(20)]
fn kani_ept_precise_ranges_selftest() {
    let with_hole: bool = kani::any();
    if with_hole {
        let hpa = crate::guest::linux_boot::GUEST_RAM_BYTES;
        assert!(claim_precise_with_shell_holes(&[(hpa, 0x1000, 2)]).is_ok());
    } else {
        assert!(claim_precise_with_shell_holes(&[]).is_ok());
    }
    assert!(precise_ranges_ok());
    assert!(claim_precise_with_shell_holes(&[(0, 0, 2)]).is_err());
}

/// Ownership self-test maps three distinct frames and latches the flag
/// through the unsafe static.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(16)]
fn kani_ept_ownership_selftest() {
    // Two fixed valid triples. A free frame number makes `check_invariants`
    // (called from every `map`) too large for the CI budget. Each triple is
    // three distinct 4 KiB pages, which is what the self-test requires.
    assert!(run_ownership_selftest(0x2000, 0x3000, 0x4000).is_ok());
    assert!(ownership_selftest_ok());
    assert!(run_ownership_selftest(0x5000, 0x6000, 0x7000).is_ok());
    assert!(ownership_selftest_ok());
}
