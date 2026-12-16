//! Host parity for the live HPA span table and large-leaf encoding.
//! This binary is `cargo test` only. It is not linked into `r640-hypervisor.efi`.

use std::sync::Mutex;

use r640_hypervisor::memory::ept::{
    register_hpa_span, unregister_hpa_slot, HpaSpanClass, HpaSpanError,
};
use r640_hypervisor::memory::ept_hw::ept_leaf_large;

const MODEL: &str = include_str!("../ept_model/src/live_refine.rs");
const TWO_M: u64 = 2 * 1024 * 1024;

fn model_has(snippet: &str) {
    assert!(
        MODEL.contains(snippet),
        "live_refine dropped the proved fragment: {snippet}"
    );
}

fn span_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn clear() {
    unregister_hpa_slot(0);
    unregister_hpa_slot(1);
    unregister_hpa_slot(2);
}

fn leaf_decodes(hpa: u64) {
    let pte = ept_leaf_large(hpa, 6);
    assert_eq!(pte & !0xfff, hpa);
    assert_ne!(pte & (1 << 7), 0);
    assert_eq!(pte & 0x7, 0x7);
}

#[test]
fn live_span_matches_the_refinement() {
    let _guard = span_lock();
    clear();
    let base = 0x1_0000_0000u64;
    register_hpa_span(0, base, TWO_M, HpaSpanClass::Exclusive).unwrap();
    assert_eq!(
        register_hpa_span(1, base + 0x1000, 0x1000, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );
    assert_eq!(
        register_hpa_span(1, base, TWO_M, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );
    register_hpa_span(0, base + 0x1000, 0x1000, HpaSpanClass::Exclusive).unwrap();
    assert_eq!(
        register_hpa_span(1, base + 0x2000, 0x1000, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );

    let h0 = base + 0x40_0000;
    let h1 = h0 + TWO_M;
    register_hpa_span(0, h0, TWO_M, HpaSpanClass::Exclusive).unwrap();
    register_hpa_span(1, h1, TWO_M, HpaSpanClass::Exclusive).unwrap();
    leaf_decodes(h0);
    leaf_decodes(h1);

    let shared = base + 0x80_0000;
    register_hpa_span(0, shared, 0x1000, HpaSpanClass::SharedReadOnly).unwrap();
    register_hpa_span(1, shared, 0x1000, HpaSpanClass::SharedReadOnly).unwrap();
    assert_eq!(
        register_hpa_span(1, shared, 0x1000, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );

    let again = base + 0xC0_0000;
    register_hpa_span(0, again, TWO_M, HpaSpanClass::Exclusive).unwrap();
    register_hpa_span(1, again + TWO_M, TWO_M, HpaSpanClass::Exclusive).unwrap();
    unregister_hpa_slot(0);
    assert_eq!(
        register_hpa_span(0, again + TWO_M, 0x1000, HpaSpanClass::Exclusive),
        Err(HpaSpanError::Overlap)
    );
    register_hpa_span(0, again, TWO_M, HpaSpanClass::Exclusive).unwrap();
    clear();

    model_has("spans_cover_ept");
    model_has("lemma_span_admits_implies_cross_guest_free");
    model_has("theorem_live_cross_guest_overlap_blocked");
    model_has("theorem_live_2m_split_to_4k_preserves_exclusive");
    model_has("theorem_live_shared_ro_never_grants_write");
    model_has("theorem_framebuffer_pair");
    model_has("theorem_live_unregister_preserves_others");
    model_has("theorem_live_reattach_after_unregister");
}
