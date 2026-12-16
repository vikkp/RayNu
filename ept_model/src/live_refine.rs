//! Host-only refinement of the live R640 EPT registration path.
//!
//! `memory/ept.rs` `register_hpa_span` / `unregister_hpa_slot` is the overlap
//! gate. `memory/ept_hw.rs` `ept_leaf_large` packs a 2 MiB or 1 GiB leaf.
//! `boot/handoff.rs` `take_report_ram_extra_2m` / `take_report_ram_extra_run`
//! hands each leftover-DRAM chunk out once. `arm_e11_framebuffer` stores the
//! next two of those chunks as `hpa0` and `hpa1` and maps them one 2 MiB GPA
//! apart. This module records that registration on `GhostEptMap` through
//! `ghost_large_map`. It does not flash the R640 and it is not linked into
//! `r640-hypervisor.efi`.

use vstd::prelude::*;
use vstd::set_lib::{lemma_map_size, lemma_set_disjoint_lens};
use crate::{
    ept_hpa_from_pte, ept_leaf_large_enc, exclusive_ownership, frame_base_aligned, frame_in_large_span,
    frames_covered, ghost_large_map, ghost_large_unmap, ghost_map_span, ghost_unmap_span, large_gpa_span_free,
    large_map_enabled, large_span_free, large_span_mapped, large_unmap_enabled, lemma_empty_exclusive,
    lemma_ept_leaf_large_decode, lemma_large_map_ok_exclusive, lemma_large_unmap_ok_exclusive,
    lemma_span_mapped_preserved_by_unmap, page_aligned, page_aligned_4k, page_size_bytes, span_gpas_free,
    span_mapped, FrameId, GhostEptMap, GhostPageSize,
    Gpa, GuestId,
    PAGE_1G, PAGE_2M, PAGE_4K,
};

verus! {

pub enum LiveSpanClass {
    Exclusive,
    SharedReadOnly,
}

pub struct LiveSpan {
    pub slot: GuestId,
    pub class: LiveSpanClass,
    pub hpa: u64,
    pub bytes: u64,
}

pub struct LiveEptState {
    pub spans: Seq<LiveSpan>,
    pub ept: GhostEptMap,
}

pub struct ReportRamBump {
    pub next: u64,
    pub end: u64,
}

pub struct LeafReg {
    pub slot: GuestId,
    pub gpa: Gpa,
    pub hpa: u64,
    pub ps: GhostPageSize,
}

pub open spec fn is_exclusive_class(c: LiveSpanClass) -> bool {
    match c {
        LiveSpanClass::Exclusive => true,
        LiveSpanClass::SharedReadOnly => false,
    }
}

pub open spec fn both_shared(a: LiveSpanClass, b: LiveSpanClass) -> bool {
    !is_exclusive_class(a) && !is_exclusive_class(b)
}

pub open spec fn span_end_ok(hpa: u64, bytes: u64) -> bool {
    hpa != 0 && bytes != 0 && (hpa as int) + (bytes as int) <= (u64::MAX as int)
}

pub open spec fn spec_overlap(a: u64, ab: u64, b: u64, bb: u64) -> bool {
    (a as int) < (b as int) + (bb as int) && (b as int) < (a as int) + (ab as int)
}

pub open spec fn span_blocked(
    s: Seq<LiveSpan>,
    slot: GuestId,
    hpa: u64,
    bytes: u64,
    class: LiveSpanClass,
) -> bool {
    exists|i: int|
        #![trigger s[i]]
        0 <= i < s.len() && s[i].slot != slot && spec_overlap(s[i].hpa, s[i].bytes, hpa, bytes)
            && !both_shared(s[i].class, class)
}

pub open spec fn span_table_inv(s: Seq<LiveSpan>) -> bool {
    &&& (forall|i: int| 0 <= i < s.len() ==> span_end_ok(s[i].hpa, s[i].bytes))
    &&& (forall|i: int, j: int|
        0 <= i < s.len() && 0 <= j < s.len() && s[i].slot != s[j].slot && (
        is_exclusive_class(s[i].class) || is_exclusive_class(s[j].class))
            ==> !spec_overlap(s[i].hpa, s[i].bytes, s[j].hpa, s[j].bytes))
}

pub open spec fn frame_in_span(f: FrameId, sp: LiveSpan) -> bool {
    (sp.hpa as int) <= (f as int) * (PAGE_4K as int) && (f as int) * (PAGE_4K as int) + (PAGE_4K as int)
        <= (sp.hpa as int) + (sp.bytes as int)
}

/// Every owned frame sits inside an exclusive span of its owner.
pub open spec fn spans_cover_ept(st: LiveEptState) -> bool {
    forall|f: FrameId|
        #[trigger] st.ept.owned.contains_key(f) ==> exists|i: int|
            0 <= i < st.spans.len() && st.spans[i].slot == st.ept.owned[f]
                && is_exclusive_class(st.spans[i].class) && frame_in_span(f, st.spans[i])
}

pub open spec fn live_inv(st: LiveEptState) -> bool {
    span_table_inv(st.spans) && exclusive_ownership(st.ept) && spans_cover_ept(st)
}

pub open spec fn bump_fresh(st: LiveEptState, b: ReportRamBump) -> bool {
    forall|i: int|
        0 <= i < st.spans.len() ==> (st.spans[i].hpa as int) + (st.spans[i].bytes as int) <= (
        b.next as int)
}

pub open spec fn empty_state() -> LiveEptState {
    LiveEptState { spans: Seq::empty(), ept: GhostEptMap::empty() }
}

pub open spec fn register_span(
    st: LiveEptState,
    slot: GuestId,
    hpa: u64,
    bytes: u64,
    class: LiveSpanClass,
) -> LiveEptState {
    if !span_end_ok(hpa, bytes) || span_blocked(st.spans, slot, hpa, bytes, class) {
        st
    } else {
        LiveEptState {
            spans: st.spans.push(LiveSpan { slot: slot, class: class, hpa: hpa, bytes: bytes }),
            ept: st.ept,
        }
    }
}

pub open spec fn register_accepted(
    st: LiveEptState,
    slot: GuestId,
    hpa: u64,
    bytes: u64,
    class: LiveSpanClass,
) -> bool {
    span_end_ok(hpa, bytes) && !span_blocked(st.spans, slot, hpa, bytes, class)
}

pub open spec fn leaf_bytes_ok(hpa: u64, ps: GhostPageSize) -> bool {
    &&& hpa != 0
    &&& page_aligned(ps, hpa)
    &&& page_aligned_4k(hpa)
    &&& (hpa as int) + (page_size_bytes(ps) as int) <= (u64::MAX as int)
}

pub open spec fn frame_of(hpa: u64) -> FrameId {
    hpa / PAGE_4K
}

pub open spec fn attach_leaf(st: LiveEptState, reg: LeafReg) -> LiveEptState {
    let with_span = register_span(
        st,
        reg.slot,
        reg.hpa,
        page_size_bytes(reg.ps),
        LiveSpanClass::Exclusive,
    );
    LiveEptState {
        spans: with_span.spans,
        ept: ghost_large_map(with_span.ept, reg.slot, reg.gpa, frame_of(reg.hpa), reg.ps),
    }
}

pub open spec fn same_guest_frames_free(st: LiveEptState, reg: LeafReg) -> bool {
    forall|f: FrameId|
        frame_in_large_span(frame_of(reg.hpa), reg.ps, f) && st.ept.owned.contains_key(f)
            ==> st.ept.owned[f] != reg.slot
}

/// Cross-guest `large_span_free` is not a requires. `theorem_live_attach_leaf` derives it.
pub open spec fn can_attach(st: LiveEptState, reg: LeafReg) -> bool {
    &&& live_inv(st)
    &&& reg.slot != 0
    &&& leaf_bytes_ok(reg.hpa, reg.ps)
    &&& page_aligned(reg.ps, reg.gpa)
    &&& page_aligned_4k(reg.gpa)
    &&& (reg.gpa as int) + (page_size_bytes(reg.ps) as int) <= (u64::MAX as int)
    &&& register_accepted(st, reg.slot, reg.hpa, page_size_bytes(reg.ps), LiveSpanClass::Exclusive)
    &&& large_gpa_span_free(st.ept, reg.slot, reg.gpa, reg.ps)
    &&& same_guest_frames_free(st, reg)
}

pub open spec fn kept_prefix(s: Seq<LiveSpan>, n: int, slot: GuestId) -> Seq<LiveSpan>
    decreases n,
{
    if n <= 0 {
        Seq::empty()
    } else {
        let rest = kept_prefix(s, n - 1, slot);
        if s[n - 1].slot == slot {
            rest
        } else {
            rest.push(s[n - 1])
        }
    }
}

pub open spec fn unmap_guest_ept(m: GhostEptMap, slot: GuestId) -> GhostEptMap {
    GhostEptMap {
        owned: m.owned.filter_keys(|f: FrameId| m.owned[f] != slot),
        by_gpa: m.by_gpa.filter_keys(|k: (GuestId, Gpa)| k.0 != slot),
    }
}

pub open spec fn unregister_slot(st: LiveEptState, slot: GuestId) -> LiveEptState {
    LiveEptState {
        spans: kept_prefix(st.spans, st.spans.len() as int, slot),
        ept: unmap_guest_ept(st.ept, slot),
    }
}

pub open spec fn ept_leaf_ro_enc(hpa: u64, mt: u64) -> u64 {
    (hpa & !0xfffu64) | ((mt & 0x7u64) << 3) | 0x5u64
}

pub open spec fn ept_write_bit(pte: u64) -> bool {
    (pte & 0x2u64) != 0
}

pub open spec fn leaf_inside_span(sp: LiveSpan, hpa: u64, ps: GhostPageSize) -> bool {
    (sp.hpa as int) <= (hpa as int) && (hpa as int) + (page_size_bytes(ps) as int) <= (sp.hpa as int)
        + (sp.bytes as int)
}

pub open spec fn take_2m(b: ReportRamBump) -> Option<(ReportRamBump, u64)> {
    if b.next == 0 || (b.next as int) + (PAGE_2M as int) > (b.end as int) || (b.next as int)
        + (PAGE_2M as int) > (u64::MAX as int) {
        None
    } else {
        Some((
            ReportRamBump { next: (b.next + PAGE_2M) as u64, end: b.end },
            b.next,
        ))
    }
}

pub open spec fn take_run(b: ReportRamBump, chunks: u64) -> Option<(ReportRamBump, u64)> {
    if chunks == 0 {
        None
    } else {
        let bytes = (chunks as int) * (PAGE_2M as int);
        if b.next == 0 || (b.next as int) + bytes > (b.end as int) || (b.next as int) + bytes
            > (u64::MAX as int) {
            None
        } else {
            Some((
                ReportRamBump { next: (b.next + (chunks * PAGE_2M)) as u64, end: b.end },
                b.next,
            ))
        }
    }
}

pub open spec fn ept_leaf_4k_enc(hpa: u64, mt: u64) -> u64 {
    (hpa & !0xfffu64) | ((mt & 0x7u64) << 3) | 0x7u64
}

pub open spec fn fold_leaves(st: LiveEptState, regs: Seq<LeafReg>) -> LiveEptState
    decreases regs.len(),
{
    if regs.len() == 0 {
        st
    } else {
        fold_leaves(attach_leaf(st, regs[0]), regs.skip(1))
    }
}

pub open spec fn leaves_ok(st: LiveEptState, regs: Seq<LeafReg>) -> bool
    decreases regs.len(),
{
    if regs.len() == 0 {
        true
    } else {
        &&& can_attach(st, regs[0])
        &&& leaves_ok(attach_leaf(st, regs[0]), regs.skip(1))
    }
}

proof fn lemma_overlap_sym(a: u64, ab: u64, b: u64, bb: u64)
    ensures
        spec_overlap(a, ab, b, bb) == spec_overlap(b, bb, a, ab),
{
}

proof fn lemma_push_span_inv(s: Seq<LiveSpan>, span: LiveSpan)
    requires
        span_table_inv(s),
        span_end_ok(span.hpa, span.bytes),
        !span_blocked(s, span.slot, span.hpa, span.bytes, span.class),
    ensures
        span_table_inv(s.push(span)),
{
    broadcast use vstd::seq::group_seq_axioms;
    let pushed = s.push(span);
    assert forall|i: int| 0 <= i < pushed.len() implies span_end_ok(pushed[i].hpa, pushed[i].bytes) by {
        if i < s.len() {
            assert(pushed[i] == s[i]);
        } else {
            assert(pushed[i] == span);
        }
    };
    assert forall|i: int, j: int|
        0 <= i < pushed.len() && 0 <= j < pushed.len() && pushed[i].slot != pushed[j].slot && (
        is_exclusive_class(pushed[i].class) || is_exclusive_class(pushed[j].class))
        implies !spec_overlap(pushed[i].hpa, pushed[i].bytes, pushed[j].hpa, pushed[j].bytes) by {
        if i < s.len() && j < s.len() {
            assert(pushed[i] == s[i]);
            assert(pushed[j] == s[j]);
        } else if i == s.len() && j < s.len() {
            assert(pushed[i] == span);
            assert(pushed[j] == s[j]);
            lemma_overlap_sym(span.hpa, span.bytes, s[j].hpa, s[j].bytes);
            if spec_overlap(span.hpa, span.bytes, s[j].hpa, s[j].bytes) {
                assert(!both_shared(s[j].class, span.class));
                assert(span_blocked(s, span.slot, span.hpa, span.bytes, span.class));
                assert(false);
            }
        } else if j == s.len() && i < s.len() {
            assert(pushed[j] == span);
            assert(pushed[i] == s[i]);
            if spec_overlap(s[i].hpa, s[i].bytes, span.hpa, span.bytes) {
                assert(!both_shared(s[i].class, span.class));
                assert(span_blocked(s, span.slot, span.hpa, span.bytes, span.class));
                assert(false);
            }
        }
    };
}

proof fn lemma_kept_len(s: Seq<LiveSpan>, n: int, slot: GuestId)
    requires
        0 <= n <= s.len(),
    ensures
        kept_prefix(s, n, slot).len() <= n,
    decreases n,
{
    if n > 0 {
        lemma_kept_len(s, n - 1, slot);
        broadcast use vstd::seq::group_seq_axioms;
    }
}

proof fn lemma_kept_elem(s: Seq<LiveSpan>, n: int, slot: GuestId, i: int)
    requires
        0 <= n <= s.len(),
        0 <= i < kept_prefix(s, n, slot).len(),
    ensures
        exists|k: int| 0 <= k < n && kept_prefix(s, n, slot)[i] == s[k] && s[k].slot != slot,
    decreases n,
{
    broadcast use vstd::seq::group_seq_axioms;
    if n > 0 {
        let rest = kept_prefix(s, n - 1, slot);
        if s[n - 1].slot == slot {
            lemma_kept_elem(s, n - 1, slot, i);
        } else if i < rest.len() {
            lemma_kept_elem(s, n - 1, slot, i);
        } else {
            assert(kept_prefix(s, n, slot)[i] == s[n - 1]);
            assert(s[n - 1].slot != slot);
        }
    }
}

proof fn lemma_kept_prefix_inv(s: Seq<LiveSpan>, n: int, slot: GuestId)
    requires
        span_table_inv(s),
        0 <= n <= s.len(),
    ensures
        span_table_inv(kept_prefix(s, n, slot)),
    decreases n,
{
    if n > 0 {
        lemma_kept_prefix_inv(s, n - 1, slot);
        if s[n - 1].slot != slot {
            let rest = kept_prefix(s, n - 1, slot);
            lemma_kept_len(s, n - 1, slot);
            assert(!span_blocked(rest, s[n - 1].slot, s[n - 1].hpa, s[n - 1].bytes, s[n - 1].class)) by {
                assert forall|i: int|
                    0 <= i < rest.len() implies !(rest[i].slot != s[n - 1].slot && spec_overlap(
                        rest[i].hpa,
                        rest[i].bytes,
                        s[n - 1].hpa,
                        s[n - 1].bytes,
                    ) && !both_shared(rest[i].class, s[n - 1].class)) by {
                    lemma_kept_elem(s, n - 1, slot, i);
                };
            };
            lemma_push_span_inv(rest, s[n - 1]);
        }
    }
}

proof fn lemma_other_survives(s: Seq<LiveSpan>, n: int, slot: GuestId, other: GuestId, i: int)
    requires
        0 <= i < n <= s.len(),
        slot != other,
        s[i].slot == other,
    ensures
        exists|j: int| 0 <= j < kept_prefix(s, n, slot).len() && kept_prefix(s, n, slot)[j] == s[i],
    decreases n - i,
{
    broadcast use vstd::seq::group_seq_axioms;
    let rest = kept_prefix(s, n - 1, slot);
    if i == n - 1 {
        assert(s[n - 1].slot != slot);
        let out = kept_prefix(s, n, slot);
        assert(out == rest.push(s[n - 1]));
        let j = rest.len() as int;
        assert(out[j] == s[i]);
        assert(exists|k: int| 0 <= k < out.len() && out[k] == s[i]);
    } else {
        lemma_other_survives(s, n - 1, slot, other, i);
        if s[n - 1].slot == slot {
            assert(kept_prefix(s, n, slot) == rest);
        } else {
            let out = kept_prefix(s, n, slot);
            assert(out == rest.push(s[n - 1]));
            let j = choose|j: int| 0 <= j < rest.len() && rest[j] == s[i];
            assert(out[j] == rest[j]);
        }
    }
}

proof fn lemma_push_preserves_cover(st: LiveEptState, span: LiveSpan)
    requires
        spans_cover_ept(st),
    ensures
        spans_cover_ept(LiveEptState { spans: st.spans.push(span), ept: st.ept }),
{
    broadcast use vstd::seq::group_seq_axioms;
    let pushed = st.spans.push(span);
    let st2 = LiveEptState { spans: pushed, ept: st.ept };
    assert(st2.ept == st.ept);
    assert(st2.spans == pushed);
    assert forall|f: FrameId| #[trigger] st2.ept.owned.contains_key(f) implies exists|i: int|
        0 <= i < st2.spans.len() && st2.spans[i].slot == st2.ept.owned[f] && is_exclusive_class(
            st2.spans[i].class,
        ) && frame_in_span(f, st2.spans[i]) by {
        let i = choose|i: int|
            0 <= i < st.spans.len() && st.spans[i].slot == st.ept.owned[f]
                && is_exclusive_class(st.spans[i].class) && frame_in_span(f, st.spans[i]);
        assert(st2.spans[i] == st.spans[i]);
        assert(0 <= i < st2.spans.len());
        assert(frame_in_span(f, st2.spans[i]));
        assert(st2.spans[i].slot == st2.ept.owned[f]);
        assert(exists|j: int|
            0 <= j < st2.spans.len() && st2.spans[j].slot == st2.ept.owned[f] && is_exclusive_class(
                st2.spans[j].class,
            ) && frame_in_span(f, st2.spans[j]));
    };
    assert(spans_cover_ept(st2));
}

proof fn lemma_shared_frame_overlaps(a: LiveSpan, b: LiveSpan, f: FrameId)
    requires
        frame_in_span(f, a),
        frame_in_span(f, b),
    ensures
        spec_overlap(a.hpa, a.bytes, b.hpa, b.bytes),
{
    let x = (f as int) * (PAGE_4K as int);
    let y = x + (PAGE_4K as int);
    assert(PAGE_4K > 0);
    assert(y > x);
    assert((a.hpa as int) <= x);
    assert(y <= (a.hpa as int) + (a.bytes as int));
    assert((b.hpa as int) <= x);
    assert(y <= (b.hpa as int) + (b.bytes as int));
    assert((a.hpa as int) < (b.hpa as int) + (b.bytes as int));
    assert((b.hpa as int) < (a.hpa as int) + (a.bytes as int));
}

proof fn lemma_leaf_geometry(hpa: u64, ps: GhostPageSize)
    requires
        leaf_bytes_ok(hpa, ps),
    ensures
        (frame_of(hpa) as int) * (PAGE_4K as int) == (hpa as int),
        (page_size_bytes(ps) as int) == (frames_covered(ps) as int) * (PAGE_4K as int),
        frame_base_aligned(ps, frame_of(hpa)),
        (frame_of(hpa) as int) + (frames_covered(ps) as int) <= (u64::MAX as int),
{
    assert(page_aligned_4k(hpa));
    assert((hpa as int) % (PAGE_4K as int) == 0);
    assert((frame_of(hpa) as int) * (PAGE_4K as int) == (hpa as int)) by (nonlinear_arith)
        requires
            (hpa as int) % (PAGE_4K as int) == 0,
            PAGE_4K == 4096,
            frame_of(hpa) == hpa / PAGE_4K,
    ;
    match ps {
        GhostPageSize::FourK => {
            assert(frames_covered(GhostPageSize::FourK) == 1);
            assert(page_size_bytes(GhostPageSize::FourK) == PAGE_4K);
            assert(frame_base_aligned(GhostPageSize::FourK, frame_of(hpa)));
        },
        GhostPageSize::TwoM => {
            assert(frames_covered(GhostPageSize::TwoM) == 512);
            assert(page_size_bytes(GhostPageSize::TwoM) == PAGE_2M);
            assert(PAGE_2M == 512 * PAGE_4K);
            assert((hpa as int) % (PAGE_2M as int) == 0);
            assert((frame_of(hpa) as int) % 512 == 0) by (nonlinear_arith)
                requires
                    (hpa as int) % ((512 as int) * (4096 as int)) == 0,
                    (frame_of(hpa) as int) * 4096 == (hpa as int),
                    PAGE_4K == 4096,
            ;
        },
        GhostPageSize::OneG => {
            assert(frames_covered(GhostPageSize::OneG) == 262144);
            assert(page_size_bytes(GhostPageSize::OneG) == PAGE_1G);
            assert(PAGE_1G == 262144 * PAGE_4K);
            assert((hpa as int) % (PAGE_1G as int) == 0);
            assert((frame_of(hpa) as int) % 262144 == 0) by (nonlinear_arith)
                requires
                    (hpa as int) % ((262144 as int) * (4096 as int)) == 0,
                    (frame_of(hpa) as int) * 4096 == (hpa as int),
                    PAGE_4K == 4096,
            ;
        },
    }
    assert((hpa as int) + (page_size_bytes(ps) as int) <= (u64::MAX as int));
    assert((frame_of(hpa) as int) + (frames_covered(ps) as int) <= (u64::MAX as int)) by (nonlinear_arith)
        requires
            (frame_of(hpa) as int) * (PAGE_4K as int) == (hpa as int),
            (page_size_bytes(ps) as int) == (frames_covered(ps) as int) * (PAGE_4K as int),
            (hpa as int) + (page_size_bytes(ps) as int) <= (u64::MAX as int),
            PAGE_4K == 4096,
    ;
}

proof fn lemma_leaf_frame_in_span(hpa: u64, ps: GhostPageSize, f: FrameId)
    requires
        leaf_bytes_ok(hpa, ps),
        frame_in_large_span(frame_of(hpa), ps, f),
    ensures
        frame_in_span(
            f,
            LiveSpan {
                slot: 0,
                class: LiveSpanClass::Exclusive,
                hpa: hpa,
                bytes: page_size_bytes(ps),
            },
        ),
{
    lemma_leaf_geometry(hpa, ps);
    let base = frame_of(hpa);
    let n = frames_covered(ps);
    assert((base as int) <= (f as int));
    assert((f as int) < (base as int) + (n as int));
    assert((hpa as int) <= (f as int) * (PAGE_4K as int)) by (nonlinear_arith)
        requires
            (base as int) * (PAGE_4K as int) == (hpa as int),
            (base as int) <= (f as int),
            PAGE_4K == 4096,
    ;
    assert((f as int) * (PAGE_4K as int) + (PAGE_4K as int) <= (hpa as int) + (page_size_bytes(ps) as int))
        by (nonlinear_arith)
        requires
            (f as int) + 1 <= (base as int) + (n as int),
            (base as int) * (PAGE_4K as int) == (hpa as int),
            (page_size_bytes(ps) as int) == (n as int) * (PAGE_4K as int),
            PAGE_4K == 4096,
    ;
}

pub proof fn lemma_span_admits_implies_cross_guest_free(
    st: LiveEptState,
    slot: GuestId,
    hpa: u64,
    ps: GhostPageSize,
    f: FrameId,
)
    requires
        live_inv(st),
        leaf_bytes_ok(hpa, ps),
        register_accepted(st, slot, hpa, page_size_bytes(ps), LiveSpanClass::Exclusive),
        frame_in_large_span(frame_of(hpa), ps, f),
        st.ept.owned.contains_key(f),
    ensures
        st.ept.owned[f] == slot,
{
    lemma_leaf_frame_in_span(hpa, ps, f);
    let leaf = LiveSpan {
        slot: slot,
        class: LiveSpanClass::Exclusive,
        hpa: hpa,
        bytes: page_size_bytes(ps),
    };
    assert(frame_in_span(f, leaf));
    let i = choose|i: int|
        0 <= i < st.spans.len() && st.spans[i].slot == st.ept.owned[f] && is_exclusive_class(st.spans[i].class)
            && frame_in_span(f, st.spans[i]);
    if st.ept.owned[f] != slot {
        lemma_shared_frame_overlaps(st.spans[i], leaf, f);
        assert(!both_shared(st.spans[i].class, LiveSpanClass::Exclusive));
        assert(span_blocked(st.spans, slot, hpa, page_size_bytes(ps), LiveSpanClass::Exclusive));
        assert(false);
    }
}

pub proof fn theorem_live_cross_guest_overlap_blocked(
    st: LiveEptState,
    g1: GuestId,
    g2: GuestId,
    hpa: u64,
    ps: GhostPageSize,
    f: FrameId,
)
    requires
        live_inv(st),
        g1 != g2,
        leaf_bytes_ok(hpa, ps),
        frame_in_large_span(frame_of(hpa), ps, f),
        st.ept.owned.contains_key(f),
        st.ept.owned[f] == g1,
    ensures
        !register_accepted(st, g2, hpa, page_size_bytes(ps), LiveSpanClass::Exclusive),
{
    if register_accepted(st, g2, hpa, page_size_bytes(ps), LiveSpanClass::Exclusive) {
        lemma_span_admits_implies_cross_guest_free(st, g2, hpa, ps, f);
        assert(st.ept.owned[f] == g2);
        assert(false);
    }
}

pub open spec fn in_added(base: FrameId, n: u64, f: FrameId) -> bool {
    (base as int) <= (f as int) && (f as int) < (base as int) + (n as int)
}

proof fn lemma_map_span_keeps_old(
    m: GhostEptMap,
    guest: GuestId,
    gpa: Gpa,
    base: FrameId,
    n: u64,
)
    requires
        (base as int) + (n as int) <= (u64::MAX as int),
        (gpa as int) + (n as int) * (PAGE_4K as int) <= (u64::MAX as int),
    ensures
        forall|f: FrameId|
            m.owned.contains_key(f) && !in_added(base, n, f) ==> ghost_map_span(
                m,
                guest,
                gpa,
                base,
                n,
            ).owned.contains_key(f) && ghost_map_span(m, guest, gpa, base, n).owned[f] == m.owned[f],
        forall|f: FrameId|
            ghost_map_span(m, guest, gpa, base, n).owned.contains_key(f) && !m.owned.contains_key(f)
                ==> in_added(base, n, f),
        forall|f: FrameId|
            in_added(base, n, f) ==> ghost_map_span(m, guest, gpa, base, n).owned.contains_key(f)
                && ghost_map_span(m, guest, gpa, base, n).owned[f] == guest,
    decreases n,
{
    broadcast use vstd::map::group_map_lemmas;
    if n == 0 {
        assert(ghost_map_span(m, guest, gpa, base, n) == m);
    } else {
        let m1 = m.ghost_map(guest, gpa, base);
        assert((base as int) + 1 <= (u64::MAX as int));
        assert((gpa as int) + (PAGE_4K as int) <= (u64::MAX as int));
        let gpa2 = (gpa + PAGE_4K) as u64;
        let base2 = (base + 1) as u64;
        let n2 = (n - 1) as u64;
        assert((base2 as int) == (base as int) + 1);
        assert((n2 as int) == (n as int) - 1);
        assert((gpa2 as int) == (gpa as int) + (PAGE_4K as int));
        let rest = ghost_map_span(m1, guest, gpa2, base2, n2);
        assert(ghost_map_span(m, guest, gpa, base, n) == rest);
        lemma_map_span_keeps_old(m1, guest, gpa2, base2, n2);
        assert(m1.owned == m.owned.insert(base, guest));
        assert forall|f: FrameId|
            m.owned.contains_key(f) && !in_added(base, n, f) implies rest.owned.contains_key(f)
                && rest.owned[f] == m.owned[f] by {
            assert(f != base);
            assert(m1.owned.dom() == m.owned.dom().insert(base));
            assert(m1.owned.contains_key(f));
            assert(m1.owned[f] == m.owned[f]);
            assert(!in_added(base2, n2, f));
        };
        assert forall|f: FrameId|
            rest.owned.contains_key(f) && !m.owned.contains_key(f) implies in_added(base, n, f) by {
            if m1.owned.contains_key(f) {
                assert(m1.owned.dom() == m.owned.dom().insert(base));
                assert(f == base);
            } else {
                assert(in_added(base2, n2, f));
            }
        };
        assert forall|f: FrameId| in_added(base, n, f) implies rest.owned.contains_key(f) && rest.owned[f]
            == guest by {
            if f == base {
                assert(m1.owned[base] == guest);
                assert(!in_added(base2, n2, f));
                assert(m1.owned.contains_key(base));
            } else {
                assert(in_added(base2, n2, f));
            }
        };
    }
}

pub proof fn theorem_live_register_rejects_empty(
    st: LiveEptState,
    slot: GuestId,
    hpa: u64,
    bytes: u64,
    class: LiveSpanClass,
)
    requires
        live_inv(st),
        !span_end_ok(hpa, bytes),
    ensures
        register_span(st, slot, hpa, bytes, class) == st,
        live_inv(register_span(st, slot, hpa, bytes, class)),
{
}

pub proof fn theorem_live_cross_slot_overlap(
    st: LiveEptState,
    s1: GuestId,
    s2: GuestId,
    h1: u64,
    b1: u64,
    h2: u64,
    b2: u64,
    c1: LiveSpanClass,
    c2: LiveSpanClass,
)
    requires
        live_inv(st),
        st.spans.len() == 0,
        s1 != s2,
        span_end_ok(h1, b1),
        span_end_ok(h2, b2),
        spec_overlap(h1, b1, h2, b2),
        !both_shared(c1, c2),
    ensures
        register_accepted(st, s1, h1, b1, c1),
        !register_accepted(register_span(st, s1, h1, b1, c1), s2, h2, b2, c2),
        register_span(register_span(st, s1, h1, b1, c1), s2, h2, b2, c2)
            == register_span(st, s1, h1, b1, c1),
        live_inv(register_span(st, s1, h1, b1, c1)),
{
    lemma_push_span_inv(
        st.spans,
        LiveSpan { slot: s1, class: c1, hpa: h1, bytes: b1 },
    );
    let mid = register_span(st, s1, h1, b1, c1);
    assert(mid.spans.len() == 1);
    assert(mid.spans[0] == LiveSpan { slot: s1, class: c1, hpa: h1, bytes: b1 });
    assert(span_blocked(mid.spans, s2, h2, b2, c2));
}

pub proof fn theorem_live_shared_ro_allows_overlap(
    st: LiveEptState,
    s1: GuestId,
    s2: GuestId,
    h1: u64,
    b1: u64,
    h2: u64,
    b2: u64,
)
    requires
        live_inv(st),
        st.spans.len() == 0,
        s1 != s2,
        span_end_ok(h1, b1),
        span_end_ok(h2, b2),
        spec_overlap(h1, b1, h2, b2),
    ensures
        register_accepted(st, s1, h1, b1, LiveSpanClass::SharedReadOnly),
        register_accepted(
            register_span(st, s1, h1, b1, LiveSpanClass::SharedReadOnly),
            s2,
            h2,
            b2,
            LiveSpanClass::SharedReadOnly,
        ),
        live_inv(
            register_span(
                register_span(st, s1, h1, b1, LiveSpanClass::SharedReadOnly),
                s2,
                h2,
                b2,
                LiveSpanClass::SharedReadOnly,
            ),
        ),
        register_span(
            register_span(st, s1, h1, b1, LiveSpanClass::SharedReadOnly),
            s2,
            h2,
            b2,
            LiveSpanClass::SharedReadOnly,
        ).ept == st.ept,
        register_span(
            register_span(st, s1, h1, b1, LiveSpanClass::SharedReadOnly),
            s2,
            h2,
            b2,
            LiveSpanClass::SharedReadOnly,
        ).spans.len() == 2,
{
    lemma_push_span_inv(
        st.spans,
        LiveSpan { slot: s1, class: LiveSpanClass::SharedReadOnly, hpa: h1, bytes: b1 },
    );
    let mid = register_span(st, s1, h1, b1, LiveSpanClass::SharedReadOnly);
    assert(!span_blocked(mid.spans, s2, h2, b2, LiveSpanClass::SharedReadOnly));
    lemma_push_span_inv(
        mid.spans,
        LiveSpan { slot: s2, class: LiveSpanClass::SharedReadOnly, hpa: h2, bytes: b2 },
    );
}

pub proof fn theorem_live_attach_leaf(
    st: LiveEptState,
    reg: LeafReg,
)
    requires
        can_attach(st, reg),
    ensures
        live_inv(attach_leaf(st, reg)),
        exclusive_ownership(attach_leaf(st, reg).ept),
        attach_leaf(st, reg).spans == st.spans.push(LiveSpan {
            slot: reg.slot,
            class: LiveSpanClass::Exclusive,
            hpa: reg.hpa,
            bytes: page_size_bytes(reg.ps),
        }),
        attach_leaf(st, reg).ept == ghost_large_map(st.ept, reg.slot, reg.gpa, frame_of(reg.hpa), reg.ps),
        large_span_mapped(attach_leaf(st, reg).ept, reg.slot, reg.gpa, frame_of(reg.hpa), reg.ps),
        frames_covered(reg.ps) == match reg.ps {
            GhostPageSize::FourK => 1u64,
            GhostPageSize::TwoM => 512u64,
            GhostPageSize::OneG => 262144u64,
        },
{
    let base = frame_of(reg.hpa);
    let ps = reg.ps;
    let n = frames_covered(ps);
    lemma_leaf_geometry(reg.hpa, ps);
    assert forall|f: FrameId| frame_in_large_span(base, ps, f) implies !st.ept.owned.contains_key(f) by {
        if st.ept.owned.contains_key(f) {
            lemma_span_admits_implies_cross_guest_free(st, reg.slot, reg.hpa, ps, f);
            assert(st.ept.owned[f] == reg.slot);
            assert(st.ept.owned[f] != reg.slot);
            assert(false);
        }
    };
    assert(large_span_free(st.ept, base, ps));
    assert(base <= 0xffff_ffff_ffff_ffff - n);
    assert(reg.gpa <= 0xffff_ffff_ffff_ffff - n * PAGE_4K);
    assert(large_map_enabled(st.ept, reg.slot, reg.gpa, base, ps));
    let span = LiveSpan {
        slot: reg.slot,
        class: LiveSpanClass::Exclusive,
        hpa: reg.hpa,
        bytes: page_size_bytes(ps),
    };
    lemma_push_span_inv(st.spans, span);
    lemma_push_preserves_cover(st, span);
    lemma_large_map_ok_exclusive(st.ept, reg.slot, reg.gpa, base, ps);
    assert((base as int) + (n as int) <= (u64::MAX as int));
    assert((reg.gpa as int) + (n as int) * (PAGE_4K as int) <= (u64::MAX as int));
    lemma_map_span_keeps_old(st.ept, reg.slot, reg.gpa, base, n);
    let out = attach_leaf(st, reg);
    assert(out.spans == st.spans.push(span));
    assert(out.ept == ghost_large_map(st.ept, reg.slot, reg.gpa, base, ps));
    assert(out.ept.owned == ghost_map_span(st.ept, reg.slot, reg.gpa, base, n).owned);
    assert forall|f: FrameId| out.ept.owned.contains_key(f) implies exists|i: int|
        0 <= i < out.spans.len() && out.spans[i].slot == out.ept.owned[f] && is_exclusive_class(
            out.spans[i].class,
        ) && frame_in_span(f, out.spans[i]) by {
        if st.ept.owned.contains_key(f) {
            assert(!in_added(base, n, f));
            assert(out.ept.owned[f] == st.ept.owned[f]);
            let i = choose|i: int|
                0 <= i < st.spans.len() && st.spans[i].slot == st.ept.owned[f]
                    && is_exclusive_class(st.spans[i].class) && frame_in_span(f, st.spans[i]);
            assert(out.spans[i] == st.spans[i]);
        } else {
            assert(in_added(base, n, f));
            assert(frame_in_large_span(base, ps, f));
            lemma_leaf_frame_in_span(reg.hpa, ps, f);
            let i = st.spans.len() as int;
            assert(out.spans[i] == span);
            assert(frame_in_span(f, span));
            assert(out.ept.owned[f] == reg.slot);
        }
    };
    match ps {
        GhostPageSize::FourK => {
            assert(frames_covered(GhostPageSize::FourK) == 1);
        },
        GhostPageSize::TwoM => {
            assert(frames_covered(GhostPageSize::TwoM) == 512);
        },
        GhostPageSize::OneG => {
            assert(frames_covered(GhostPageSize::OneG) == 262144);
        },
    }
}

pub proof fn theorem_live_fold_leaves(st: LiveEptState, regs: Seq<LeafReg>)
    requires
        live_inv(st),
        leaves_ok(st, regs),
    ensures
        live_inv(fold_leaves(st, regs)),
        exclusive_ownership(fold_leaves(st, regs).ept),
    decreases regs.len(),
{
    if regs.len() > 0 {
        theorem_live_attach_leaf(st, regs[0]);
        theorem_live_fold_leaves(attach_leaf(st, regs[0]), regs.skip(1));
    }
}

proof fn lemma_unmap_guest_exclusive(m: GhostEptMap, slot: GuestId)
    requires
        exclusive_ownership(m),
    ensures
        exclusive_ownership(unmap_guest_ept(m, slot)),
        forall|f: FrameId|
            unmap_guest_ept(m, slot).owned.contains_key(f) ==> m.owned.contains_key(f)
                && m.owned[f] != slot && unmap_guest_ept(m, slot).owned[f] == m.owned[f],
        forall|k: (GuestId, Gpa)|
            unmap_guest_ept(m, slot).by_gpa.contains_key(k) ==> m.by_gpa.contains_key(k) && k.0 != slot
                && unmap_guest_ept(m, slot).by_gpa[k] == m.by_gpa[k],
        forall|f: FrameId|
            m.owned.contains_key(f) && m.owned[f] != slot ==> unmap_guest_ept(m, slot).owned.contains_key(f),
        forall|k: (GuestId, Gpa)|
            m.by_gpa.contains_key(k) && k.0 != slot ==> unmap_guest_ept(m, slot).by_gpa.contains_key(k),
{
    let m2 = unmap_guest_ept(m, slot);
    let drop_f = m.owned.dom().filter(|f: FrameId| m.owned[f] == slot);
    let keep_f = m.owned.dom().filter(|f: FrameId| m.owned[f] != slot);
    let drop_g = m.by_gpa.dom().filter(|k: (GuestId, Gpa)| k.0 == slot);
    let keep_g = m.by_gpa.dom().filter(|k: (GuestId, Gpa)| k.0 != slot);
    let to_frame = |k: (GuestId, Gpa)| m.by_gpa[k];
    assert(drop_g.injective_on(to_frame)) by {
        assert forall|x: (GuestId, Gpa), y: (GuestId, Gpa)|
            drop_g.contains(x) && drop_g.contains(y) && x != y implies to_frame(x) != to_frame(y) by {
            assert(m.by_gpa.dom().contains(x));
            assert(m.by_gpa.dom().contains(y));
            if m.by_gpa[x] == m.by_gpa[y] {
                assert(x.0 == y.0 && x.1 == y.1);
                assert(false);
            }
        };
    };
    assert(drop_g.map(to_frame) =~= drop_f) by {
        assert forall|f: FrameId| drop_f.contains(f) implies drop_g.map(to_frame).contains(f) by {
            assert(m.owned.dom().contains(f));
            let g = m.owned[f];
            assert(g == slot);
            let pair = choose|gg: GuestId, a: Gpa|
                m.by_gpa.dom().contains((gg, a)) && m.by_gpa[(gg, a)] == f && m.owned[f] == gg;
            assert(pair.0 == slot);
            assert(drop_g.contains(pair));
            assert(to_frame(pair) == f);
        };
        assert forall|f: FrameId| drop_g.map(to_frame).contains(f) implies drop_f.contains(f) by {
            let k = choose|k: (GuestId, Gpa)| drop_g.contains(k) && to_frame(k) == f;
            assert(m.by_gpa.dom().contains((k.0, k.1)));
            assert(m.owned.dom().contains(m.by_gpa[(k.0, k.1)]));
            assert(m.owned[m.by_gpa[(k.0, k.1)]] == k.0);
            assert(m.by_gpa[(k.0, k.1)] == f);
            assert(m.owned.dom().contains(f));
            assert(m.owned[f] == k.0);
            assert(k.0 == slot);
            assert(drop_f.contains(f));
        };
    };
    lemma_map_size(drop_g, drop_f, to_frame);
    assert(m.owned.dom() =~= keep_f.union(drop_f));
    assert(keep_f.disjoint(drop_f));
    lemma_set_disjoint_lens(keep_f, drop_f);
    assert(m.by_gpa.dom() =~= keep_g.union(drop_g));
    assert(keep_g.disjoint(drop_g));
    lemma_set_disjoint_lens(keep_g, drop_g);
    assert(keep_f.len() == keep_g.len());
    assert(m2.owned.dom() =~= keep_f);
    assert(m2.by_gpa.dom() =~= keep_g);
    assert(m2.owned.len() == m2.by_gpa.len());
    assert forall|f: FrameId| m2.owned.contains_key(f) implies exists|g: GuestId, a: Gpa|
        #![trigger m2.by_gpa[(g, a)]]
        m2.by_gpa.dom().contains((g, a)) && m2.by_gpa[(g, a)] == f && m2.owned[f] == g by {
        assert(m.owned.contains_key(f));
        assert(m.owned[f] != slot);
        assert(m2.owned[f] == m.owned[f]);
        let pair = choose|g: GuestId, a: Gpa|
            m.by_gpa.dom().contains((g, a)) && m.by_gpa[(g, a)] == f && m.owned[f] == g;
        assert(pair.0 != slot);
        assert(m2.by_gpa.dom().contains(pair));
        assert(m2.by_gpa[pair] == f);
    };
    assert forall|g: GuestId, a: Gpa| m2.by_gpa.dom().contains((g, a)) implies m2.owned.dom().contains(
        m2.by_gpa[(g, a)],
    ) && m2.owned[m2.by_gpa[(g, a)]] == g by {
        assert(m.by_gpa.dom().contains((g, a)));
        assert(g != slot);
        assert(m2.by_gpa[(g, a)] == m.by_gpa[(g, a)]);
        let f = m.by_gpa[(g, a)];
        assert(m.owned[f] == g);
        assert(m2.owned.contains_key(f));
        assert(m2.owned[f] == g);
    };
    assert forall|g1: GuestId, a1: Gpa, g2: GuestId, a2: Gpa|
        m2.by_gpa.dom().contains((g1, a1)) && m2.by_gpa.dom().contains((g2, a2)) && m2.by_gpa[(g1, a1)]
            == m2.by_gpa[(g2, a2)] implies g1 == g2 && a1 == a2 by {
        assert(m.by_gpa[(g1, a1)] == m.by_gpa[(g2, a2)]);
    };
}

proof fn lemma_unregister_inv(st: LiveEptState, slot: GuestId)
    requires
        live_inv(st),
    ensures
        live_inv(unregister_slot(st, slot)),
{
    lemma_kept_prefix_inv(st.spans, st.spans.len() as int, slot);
    lemma_unmap_guest_exclusive(st.ept, slot);
    let st2 = unregister_slot(st, slot);
    assert forall|f: FrameId| #[trigger] st2.ept.owned.contains_key(f) implies exists|i: int|
        0 <= i < st2.spans.len() && st2.spans[i].slot == st2.ept.owned[f] && is_exclusive_class(
            st2.spans[i].class,
        ) && frame_in_span(f, st2.spans[i]) by {
        assert(st.ept.owned.contains_key(f));
        assert(st.ept.owned[f] != slot);
        assert(st2.ept.owned[f] == st.ept.owned[f]);
        let i = choose|i: int|
            0 <= i < st.spans.len() && st.spans[i].slot == st.ept.owned[f]
                && is_exclusive_class(st.spans[i].class) && frame_in_span(f, st.spans[i]);
        lemma_other_survives(st.spans, st.spans.len() as int, slot, st.ept.owned[f], i);
        let j = choose|j: int|
            0 <= j < st2.spans.len() && st2.spans[j] == st.spans[i];
        assert(frame_in_span(f, st2.spans[j]));
    };
}

pub proof fn theorem_live_unregister_preserves_others(
    st: LiveEptState,
    slot: GuestId,
    other: GuestId,
)
    requires
        live_inv(st),
        slot != other,
    ensures
        live_inv(unregister_slot(st, slot)),
        unregister_slot(st, slot).ept == unmap_guest_ept(st.ept, slot),
        forall|i: int|
            0 <= i < unregister_slot(st, slot).spans.len()
                ==> unregister_slot(st, slot).spans[i].slot != slot,
        forall|i: int|
            0 <= i < st.spans.len() && st.spans[i].slot == other ==> exists|j: int|
                0 <= j < unregister_slot(st, slot).spans.len()
                    && unregister_slot(st, slot).spans[j] == st.spans[i],
{
    lemma_unregister_inv(st, slot);
    lemma_kept_prefix_inv(st.spans, st.spans.len() as int, slot);
    assert forall|i: int|
        0 <= i < unregister_slot(st, slot).spans.len()
        implies unregister_slot(st, slot).spans[i].slot != slot by {
        lemma_kept_elem(st.spans, st.spans.len() as int, slot, i);
    };
    assert forall|i: int|
        0 <= i < st.spans.len() && st.spans[i].slot == other
        implies exists|j: int|
            0 <= j < unregister_slot(st, slot).spans.len()
                && unregister_slot(st, slot).spans[j] == st.spans[i] by {
        lemma_other_survives(st.spans, st.spans.len() as int, slot, other, i);
    };
}

pub proof fn theorem_bump_take_2m(b: ReportRamBump)
    requires
        b.next != 0,
        (b.next as int) % (PAGE_2M as int) == 0,
        (b.next as int) + (PAGE_2M as int) <= (b.end as int),
        (b.next as int) + (PAGE_2M as int) <= (u64::MAX as int),
    ensures
        take_2m(b) is Some,
        take_2m(b).unwrap().1 == b.next,
        take_2m(b).unwrap().0.next == (b.next + PAGE_2M) as u64,
        page_size_bytes(GhostPageSize::TwoM) == PAGE_2M,
        frames_covered(GhostPageSize::TwoM) == 512,
        PAGE_2M == 512 * PAGE_4K,
        !spec_overlap(b.next, PAGE_2M, (b.next + PAGE_2M) as u64, PAGE_2M),
{
    assert(frames_covered(GhostPageSize::TwoM) == 512);
    assert(page_size_bytes(GhostPageSize::TwoM) == PAGE_2M);
}

pub proof fn theorem_bump_second_is_adjacent(b: ReportRamBump)
    requires
        b.next != 0,
        (b.next as int) % (PAGE_2M as int) == 0,
        (b.next as int) + 2 * (PAGE_2M as int) <= (b.end as int),
        (b.next as int) + 2 * (PAGE_2M as int) <= (u64::MAX as int),
    ensures
        take_2m(b) is Some,
        take_2m(take_2m(b).unwrap().0) is Some,
        take_2m(take_2m(b).unwrap().0).unwrap().1 == (take_2m(b).unwrap().1 + PAGE_2M) as u64,
        !spec_overlap(
            take_2m(b).unwrap().1,
            PAGE_2M,
            take_2m(take_2m(b).unwrap().0).unwrap().1,
            PAGE_2M,
        ),
{
    theorem_bump_take_2m(b);
    let b2 = take_2m(b).unwrap().0;
    assert((b2.next as int) == (b.next as int) + (PAGE_2M as int));
    theorem_bump_take_2m(b2);
}

pub proof fn theorem_bump_run(b: ReportRamBump, chunks: u64)
    requires
        chunks != 0,
        b.next != 0,
        (b.next as int) + (chunks as int) * (PAGE_2M as int) <= (b.end as int),
        (b.next as int) + (chunks as int) * (PAGE_2M as int) <= (u64::MAX as int),
        (chunks as int) * (PAGE_2M as int) <= (u64::MAX as int),
    ensures
        take_run(b, chunks) is Some,
        take_run(b, chunks).unwrap().1 == b.next,
        (take_run(b, chunks).unwrap().0.next as int) == (b.next as int) + (chunks as int) * (PAGE_2M as int),
        !spec_overlap(b.next, (chunks * PAGE_2M) as u64, take_run(b, chunks).unwrap().0.next, PAGE_2M),
{
}

pub proof fn theorem_leaf_encodes_registered_hpa(hpa: u64, mt: u64, ps: GhostPageSize)
    requires
        leaf_bytes_ok(hpa, ps),
        mt <= 7,
    ensures
        page_size_bytes(ps) == match ps {
            GhostPageSize::FourK => PAGE_4K,
            GhostPageSize::TwoM => PAGE_2M,
            GhostPageSize::OneG => PAGE_1G,
        },
        match ps {
            GhostPageSize::FourK => ept_hpa_from_pte(ept_leaf_4k_enc(hpa, mt)) == hpa,
            GhostPageSize::TwoM => ept_hpa_from_pte(ept_leaf_large_enc(hpa, mt)) == hpa,
            GhostPageSize::OneG => ept_hpa_from_pte(ept_leaf_large_enc(hpa, mt)) == hpa,
        },
{
    match ps {
        GhostPageSize::FourK => {
            let pte = ept_leaf_4k_enc(hpa, mt);
            assert(hpa & !0xfffu64 == hpa) by (bit_vector)
                requires
                    hpa % 4096u64 == 0,
            ;
            assert((pte & !0xfffu64) == hpa) by (bit_vector)
                requires
                    pte == (hpa & !0xfffu64) | ((mt & 0x7u64) << 3) | 0x7u64,
                    hpa & !0xfffu64 == hpa,
                    mt <= 7u64,
            ;
        },
        GhostPageSize::TwoM => {
            lemma_ept_leaf_large_decode(hpa, mt);
        },
        GhostPageSize::OneG => {
            lemma_ept_leaf_large_decode(hpa, mt);
        },
    }
}

proof fn lemma_fresh_accepted(st: LiveEptState, b: ReportRamBump, slot: GuestId, hpa: u64, ps: GhostPageSize)
    requires
        live_inv(st),
        bump_fresh(st, b),
        leaf_bytes_ok(hpa, ps),
        (b.next as int) <= (hpa as int),
    ensures
        register_accepted(st, slot, hpa, page_size_bytes(ps), LiveSpanClass::Exclusive),
        large_span_free(st.ept, frame_of(hpa), ps),
        same_guest_frames_free(
            st,
            LeafReg { slot: slot, gpa: 0, hpa: hpa, ps: ps },
        ),
{
    if span_blocked(st.spans, slot, hpa, page_size_bytes(ps), LiveSpanClass::Exclusive) {
        let i = choose|i: int|
            0 <= i < st.spans.len() && st.spans[i].slot != slot && spec_overlap(
                st.spans[i].hpa,
                st.spans[i].bytes,
                hpa,
                page_size_bytes(ps),
            ) && !both_shared(st.spans[i].class, LiveSpanClass::Exclusive);
        assert((st.spans[i].hpa as int) + (st.spans[i].bytes as int) <= (b.next as int));
        assert((hpa as int) < (st.spans[i].hpa as int) + (st.spans[i].bytes as int));
        assert(false);
    }
    assert forall|f: FrameId| frame_in_large_span(frame_of(hpa), ps, f) implies !st.ept.owned.contains_key(f) by {
        if st.ept.owned.contains_key(f) {
            let i = choose|i: int|
                0 <= i < st.spans.len() && st.spans[i].slot == st.ept.owned[f]
                    && is_exclusive_class(st.spans[i].class) && frame_in_span(f, st.spans[i]);
            assert((st.spans[i].hpa as int) + (st.spans[i].bytes as int) <= (b.next as int));
            lemma_leaf_geometry(hpa, ps);
            assert((f as int) * (PAGE_4K as int) + (PAGE_4K as int) <= (hpa as int));
            assert((f as int) < (frame_of(hpa) as int));
            assert(false);
        }
    };
}

proof fn lemma_gpa_stays_free(
    m: GhostEptMap,
    guest: GuestId,
    gpa: Gpa,
    base: FrameId,
    n: u64,
    other: Gpa,
)
    requires
        !m.by_gpa.contains_key((guest, other)),
        (gpa as int) + (n as int) * (PAGE_4K as int) <= (other as int) || (other as int) + (PAGE_4K as int)
            <= (gpa as int),
        (base as int) + (n as int) <= (u64::MAX as int),
        (gpa as int) + (n as int) * (PAGE_4K as int) <= (u64::MAX as int),
    ensures
        !ghost_map_span(m, guest, gpa, base, n).by_gpa.contains_key((guest, other)),
    decreases n,
{
    if n > 0 {
        let m1 = m.ghost_map(guest, gpa, base);
        assert(!m1.by_gpa.contains_key((guest, other)));
        lemma_gpa_stays_free(
            m1,
            guest,
            (gpa + PAGE_4K) as u64,
            (base + 1) as u64,
            (n - 1) as u64,
            other,
        );
    }
}

proof fn lemma_chain_stays_free(
    m: GhostEptMap,
    guest: GuestId,
    gpa: Gpa,
    base: FrameId,
    n: u64,
    other: Gpa,
    other_n: u64,
)
    requires
        span_gpas_free(m, guest, other, other_n),
        (gpa as int) + (n as int) * (PAGE_4K as int) <= (other as int),
        (base as int) + (n as int) <= (u64::MAX as int),
        (gpa as int) + (n as int) * (PAGE_4K as int) <= (u64::MAX as int),
        (other as int) + (other_n as int) * (PAGE_4K as int) <= (u64::MAX as int),
    ensures
        span_gpas_free(ghost_map_span(m, guest, gpa, base, n), guest, other, other_n),
    decreases other_n,
{
    if other_n > 0 {
        assert(!m.by_gpa.contains_key((guest, other)));
        lemma_gpa_stays_free(m, guest, gpa, base, n, other);
        lemma_chain_stays_free(
            m,
            guest,
            gpa,
            base,
            n,
            (other + PAGE_4K) as u64,
            (other_n - 1) as u64,
        );
    }
}

proof fn lemma_can_attach_fresh(
    st: LiveEptState,
    b: ReportRamBump,
    slot: GuestId,
    gpa: Gpa,
    hpa: u64,
)
    requires
        live_inv(st),
        bump_fresh(st, b),
        slot != 0,
        (b.next as int) <= (hpa as int),
        leaf_bytes_ok(hpa, GhostPageSize::TwoM),
        page_aligned(GhostPageSize::TwoM, gpa),
        page_aligned_4k(gpa),
        (gpa as int) + (PAGE_2M as int) <= (u64::MAX as int),
        large_gpa_span_free(st.ept, slot, gpa, GhostPageSize::TwoM),
    ensures
        can_attach(st, LeafReg { slot: slot, gpa: gpa, hpa: hpa, ps: GhostPageSize::TwoM }),
{
    lemma_fresh_accepted(st, b, slot, hpa, GhostPageSize::TwoM);
}

pub proof fn theorem_framebuffer_pair(st: LiveEptState, b: ReportRamBump, slot: GuestId, gpa0: Gpa)
    requires
        live_inv(st),
        slot != 0,
        bump_fresh(st, b),
        b.next != 0,
        (b.next as int) % (PAGE_2M as int) == 0,
        (b.next as int) + 2 * (PAGE_2M as int) <= (b.end as int),
        (b.next as int) + 2 * (PAGE_2M as int) <= (u64::MAX as int),
        page_aligned(GhostPageSize::TwoM, gpa0),
        page_aligned_4k(gpa0),
        (gpa0 as int) + 2 * (PAGE_2M as int) <= (u64::MAX as int),
        large_gpa_span_free(st.ept, slot, gpa0, GhostPageSize::TwoM),
        large_gpa_span_free(st.ept, slot, (gpa0 + PAGE_2M) as u64, GhostPageSize::TwoM),
    ensures
        take_2m(b) is Some,
        take_2m(take_2m(b).unwrap().0) is Some,
        take_2m(b).unwrap().1 == b.next,
        take_2m(take_2m(b).unwrap().0).unwrap().1 == (b.next + PAGE_2M) as u64,
        can_attach(st, LeafReg { slot: slot, gpa: gpa0, hpa: b.next, ps: GhostPageSize::TwoM }),
        can_attach(
            attach_leaf(st, LeafReg { slot: slot, gpa: gpa0, hpa: b.next, ps: GhostPageSize::TwoM }),
            LeafReg {
                slot: slot,
                gpa: (gpa0 + PAGE_2M) as u64,
                hpa: (b.next + PAGE_2M) as u64,
                ps: GhostPageSize::TwoM,
            },
        ),
        live_inv(attach_leaf(
            attach_leaf(st, LeafReg { slot: slot, gpa: gpa0, hpa: b.next, ps: GhostPageSize::TwoM }),
            LeafReg {
                slot: slot,
                gpa: (gpa0 + PAGE_2M) as u64,
                hpa: (b.next + PAGE_2M) as u64,
                ps: GhostPageSize::TwoM,
            },
        )),
        exclusive_ownership(attach_leaf(
            attach_leaf(st, LeafReg { slot: slot, gpa: gpa0, hpa: b.next, ps: GhostPageSize::TwoM }),
            LeafReg {
                slot: slot,
                gpa: (gpa0 + PAGE_2M) as u64,
                hpa: (b.next + PAGE_2M) as u64,
                ps: GhostPageSize::TwoM,
            },
        ).ept),
        ept_hpa_from_pte(ept_leaf_large_enc(b.next, 6)) == b.next,
        ept_hpa_from_pte(ept_leaf_large_enc((b.next + PAGE_2M) as u64, 6)) == (b.next + PAGE_2M) as u64,
{
    theorem_bump_second_is_adjacent(b);
    let h0 = b.next;
    let h1 = (b.next + PAGE_2M) as u64;
    let gpa1 = (gpa0 + PAGE_2M) as u64;
    lemma_can_attach_fresh(st, b, slot, gpa0, h0);
    let reg0 = LeafReg { slot: slot, gpa: gpa0, hpa: h0, ps: GhostPageSize::TwoM };
    theorem_live_attach_leaf(st, reg0);
    let st1 = attach_leaf(st, reg0);
    assert(bump_fresh(st1, ReportRamBump { next: h1, end: b.end }));
    lemma_chain_stays_free(st.ept, slot, gpa0, frame_of(h0), 512, gpa1, 512);
    assert(large_gpa_span_free(st1.ept, slot, gpa1, GhostPageSize::TwoM));
    assert((gpa1 as int) == (gpa0 as int) + (PAGE_2M as int));
    assert((gpa1 as int) % (PAGE_2M as int) == 0) by (nonlinear_arith)
        requires
            (gpa0 as int) % (PAGE_2M as int) == 0,
            (gpa1 as int) == (gpa0 as int) + (PAGE_2M as int),
    ;
    assert(page_aligned(GhostPageSize::TwoM, gpa1));
    assert(page_aligned_4k(gpa1));
    assert((h1 as int) == (h0 as int) + (PAGE_2M as int));
    assert(leaf_bytes_ok(h1, GhostPageSize::TwoM));
    assert forall|i: int| 0 <= i < st1.spans.len() implies (st1.spans[i].hpa as int) + (st1.spans[i].bytes as int)
        <= (h1 as int) by {
        if i < st.spans.len() {
            assert(st1.spans[i] == st.spans[i]);
        } else {
            assert(st1.spans[i].hpa == h0);
            assert(st1.spans[i].bytes == PAGE_2M);
        }
    };
    lemma_can_attach_fresh(st1, ReportRamBump { next: h1, end: b.end }, slot, gpa1, h1);
    let reg1 = LeafReg { slot: slot, gpa: gpa1, hpa: h1, ps: GhostPageSize::TwoM };
    theorem_live_attach_leaf(st1, reg1);
    theorem_leaf_encodes_registered_hpa(h0, 6, GhostPageSize::TwoM);
    theorem_leaf_encodes_registered_hpa(h1, 6, GhostPageSize::TwoM);
}

proof fn lemma_unmap_span_keeps_absent(
    m: GhostEptMap,
    guest: GuestId,
    gpa: Gpa,
    n: u64,
    other_guest: GuestId,
    other_gpa: Gpa,
)
    requires
        !m.by_gpa.contains_key((other_guest, other_gpa)),
    ensures
        !ghost_unmap_span(m, guest, gpa, n).by_gpa.contains_key((other_guest, other_gpa)),
    decreases n,
{
    if n > 0 {
        let m1 = m.ghost_unmap(guest, gpa);
        assert(!m1.by_gpa.contains_key((other_guest, other_gpa)));
        lemma_unmap_span_keeps_absent(m1, guest, (gpa + PAGE_4K) as u64, (n - 1) as u64, other_guest, other_gpa);
    }
}

proof fn lemma_unmap_drops_offset(
    m: GhostEptMap,
    guest: GuestId,
    gpa: Gpa,
    base: FrameId,
    n: u64,
    j: u64,
)
    requires
        span_mapped(m, guest, gpa, base, n),
        j < n,
        (gpa as int) + (n as int) * (PAGE_4K as int) <= (u64::MAX as int),
        (base as int) + (n as int) <= (u64::MAX as int),
    ensures
        !ghost_unmap_span(m, guest, gpa, n).by_gpa.contains_key((guest, (gpa + (j * PAGE_4K)) as u64)),
    decreases j,
{
    if j == 0 {
        assert(m.by_gpa.dom().contains((guest, gpa)));
        let m1 = m.ghost_unmap(guest, gpa);
        assert(!m1.by_gpa.contains_key((guest, gpa)));
        lemma_unmap_span_keeps_absent(m1, guest, (gpa + PAGE_4K) as u64, (n - 1) as u64, guest, gpa);
    } else {
        let m1 = m.ghost_unmap(guest, gpa);
        let gpa2 = (gpa + PAGE_4K) as u64;
        let base2 = (base + 1) as u64;
        let n2 = (n - 1) as u64;
        let j2 = (j - 1) as u64;
        assert forall|k: u64|
            #![trigger (gpa2 as int) + (k as int) * (PAGE_4K as int)]
            k < n2 implies (gpa2 as int) + (k as int) * (PAGE_4K as int) != (gpa as int) by {
        };
        lemma_span_mapped_preserved_by_unmap(m, guest, gpa, gpa2, base2, n2);
        lemma_unmap_drops_offset(m1, guest, gpa2, base2, n2, j2);
        assert(ghost_unmap_span(m, guest, gpa, n) == ghost_unmap_span(m1, guest, gpa2, n2));
        assert((gpa + (j * PAGE_4K)) as u64 == (gpa2 + (j2 * PAGE_4K)) as u64);
    }
}

proof fn lemma_unmap_span_subset(
    m: GhostEptMap,
    guest: GuestId,
    gpa: Gpa,
    base: FrameId,
    n: u64,
)
    requires
        span_mapped(m, guest, gpa, base, n),
        (gpa as int) + (n as int) * (PAGE_4K as int) <= (u64::MAX as int),
        (base as int) + (n as int) <= (u64::MAX as int),
    ensures
        forall|f: FrameId|
            #[trigger] ghost_unmap_span(m, guest, gpa, n).owned.contains_key(f) ==> m.owned.contains_key(f)
                && ghost_unmap_span(m, guest, gpa, n).owned[f] == m.owned[f],
        forall|f: FrameId|
            #[trigger] in_added(base, n, f) ==> !ghost_unmap_span(m, guest, gpa, n).owned.contains_key(f),
    decreases n,
{
    broadcast use vstd::map::group_map_lemmas;
    if n == 0 {
        assert(ghost_unmap_span(m, guest, gpa, n) == m);
    } else {
        assert(m.by_gpa.dom().contains((guest, gpa)));
        assert(m.by_gpa[(guest, gpa)] == base);
        let m1 = m.ghost_unmap(guest, gpa);
        assert(m1.owned == m.owned.remove(base));
        let gpa2 = (gpa + PAGE_4K) as u64;
        let base2 = (base + 1) as u64;
        let n2 = (n - 1) as u64;
        assert forall|k: u64|
            #![trigger (gpa2 as int) + (k as int) * (PAGE_4K as int)]
            k < n2 implies (gpa2 as int) + (k as int) * (PAGE_4K as int) != (gpa as int) by {
            assert((k as int) + 1 > 0);
        };
        lemma_span_mapped_preserved_by_unmap(m, guest, gpa, gpa2, base2, n2);
        lemma_unmap_span_subset(m1, guest, gpa2, base2, n2);
        let rest = ghost_unmap_span(m1, guest, gpa2, n2);
        assert(ghost_unmap_span(m, guest, gpa, n) == rest);
        assert forall|f: FrameId| rest.owned.contains_key(f) implies m.owned.contains_key(f) && rest.owned[f]
            == m.owned[f] by {
            assert(m1.owned.contains_key(f));
            assert(f != base);
            assert(m1.owned[f] == m.owned[f]);
        };
        assert forall|f: FrameId| in_added(base, n, f) implies !rest.owned.contains_key(f) by {
            if f == base {
                assert(!m1.owned.contains_key(base));
            } else {
                assert(in_added(base2, n2, f));
            }
        };
    }
}

pub proof fn theorem_live_2m_split_to_4k_preserves_exclusive(
    st: LiveEptState,
    slot: GuestId,
    gpa: Gpa,
    hpa: u64,
    k: u64,
)
    requires
        live_inv(st),
        slot != 0,
        k < 512,
        leaf_bytes_ok(hpa, GhostPageSize::TwoM),
        page_aligned(GhostPageSize::TwoM, gpa),
        page_aligned_4k(gpa),
        (gpa as int) + (PAGE_2M as int) <= (u64::MAX as int),
        large_span_mapped(st.ept, slot, gpa, frame_of(hpa), GhostPageSize::TwoM),
        exists|i: int|
            0 <= i < st.spans.len() && st.spans[i].slot == slot && is_exclusive_class(st.spans[i].class)
                && leaf_inside_span(st.spans[i], hpa, GhostPageSize::TwoM),
    ensures
        large_unmap_enabled(st.ept, slot, gpa, frame_of(hpa), GhostPageSize::TwoM),
        live_inv(LiveEptState { spans: st.spans, ept: ghost_large_unmap(st.ept, slot, gpa, GhostPageSize::TwoM) }),
        live_inv(LiveEptState {
            spans: st.spans,
            ept: ghost_large_map(
                ghost_large_unmap(st.ept, slot, gpa, GhostPageSize::TwoM),
                slot,
                (gpa + (k * PAGE_4K)) as u64,
                (frame_of(hpa) + k) as u64,
                GhostPageSize::FourK,
            ),
        }),
        exclusive_ownership(ghost_large_map(
            ghost_large_unmap(st.ept, slot, gpa, GhostPageSize::TwoM),
            slot,
            (gpa + (k * PAGE_4K)) as u64,
            (frame_of(hpa) + k) as u64,
            GhostPageSize::FourK,
        )),
{
    lemma_leaf_geometry(hpa, GhostPageSize::TwoM);
    assert(large_unmap_enabled(st.ept, slot, gpa, frame_of(hpa), GhostPageSize::TwoM));
    lemma_large_unmap_ok_exclusive(st.ept, slot, gpa, frame_of(hpa), GhostPageSize::TwoM);
    lemma_unmap_span_subset(st.ept, slot, gpa, frame_of(hpa), 512);
    assert(frames_covered(GhostPageSize::TwoM) == 512);
    let cleared = ghost_large_unmap(st.ept, slot, gpa, GhostPageSize::TwoM);
    assert(cleared == ghost_unmap_span(st.ept, slot, gpa, 512));
    let st_u = LiveEptState { spans: st.spans, ept: cleared };
    assert(span_table_inv(st_u.spans));
    assert(exclusive_ownership(st_u.ept));
    assert forall|f: FrameId| #[trigger] st_u.ept.owned.contains_key(f) implies exists|i: int|
        0 <= i < st_u.spans.len() && st_u.spans[i].slot == st_u.ept.owned[f] && is_exclusive_class(
            st_u.spans[i].class,
        ) && frame_in_span(f, st_u.spans[i]) by {
        assert(st.ept.owned.contains_key(f));
        assert(st_u.ept.owned[f] == st.ept.owned[f]);
        let i = choose|i: int|
            0 <= i < st.spans.len() && st.spans[i].slot == st.ept.owned[f]
                && is_exclusive_class(st.spans[i].class) && frame_in_span(f, st.spans[i]);
        assert(st_u.spans[i] == st.spans[i]);
    };
    assert(spans_cover_ept(st_u));
    let gpa_k = (gpa + (k * PAGE_4K)) as u64;
    let frame_k = (frame_of(hpa) + k) as u64;
    assert((frame_k as int) == (frame_of(hpa) as int) + (k as int));
    assert(in_added(frame_of(hpa), 512, frame_k));
    assert(!cleared.owned.contains_key(frame_k));
    assert(large_span_free(cleared, frame_k, GhostPageSize::FourK));
    assert(page_aligned_4k(gpa_k));
    assert(page_aligned(GhostPageSize::FourK, gpa_k));
    assert(frame_base_aligned(GhostPageSize::FourK, frame_k));
    assert(span_mapped(st.ept, slot, gpa, frame_of(hpa), 512));
    lemma_unmap_drops_offset(st.ept, slot, gpa, frame_of(hpa), 512, k);
    assert(!cleared.by_gpa.dom().contains((slot, gpa_k)));
    assert(frames_covered(GhostPageSize::FourK) == 1);
    assert(span_gpas_free(cleared, slot, (gpa_k + PAGE_4K) as u64, 0));
    assert(span_gpas_free(cleared, slot, gpa_k, 1));
    assert(large_gpa_span_free(cleared, slot, gpa_k, GhostPageSize::FourK));
    assert(frame_k <= 0xffff_ffff_ffff_ffff - 1);
    assert(gpa_k <= 0xffff_ffff_ffff_ffff - PAGE_4K);
    assert(large_map_enabled(cleared, slot, gpa_k, frame_k, GhostPageSize::FourK));
    lemma_large_map_ok_exclusive(cleared, slot, gpa_k, frame_k, GhostPageSize::FourK);
    assert((frame_k as int) + 1 <= (u64::MAX as int));
    assert((gpa_k as int) + (PAGE_4K as int) <= (u64::MAX as int));
    lemma_map_span_keeps_old(cleared, slot, gpa_k, frame_k, 1);
    let st_m = LiveEptState {
        spans: st.spans,
        ept: ghost_large_map(cleared, slot, gpa_k, frame_k, GhostPageSize::FourK),
    };
    let cover = choose|i: int|
        0 <= i < st.spans.len() && st.spans[i].slot == slot && is_exclusive_class(st.spans[i].class)
            && leaf_inside_span(st.spans[i], hpa, GhostPageSize::TwoM);
    assert forall|f: FrameId| #[trigger] st_m.ept.owned.contains_key(f) implies exists|i: int|
        0 <= i < st_m.spans.len() && st_m.spans[i].slot == st_m.ept.owned[f] && is_exclusive_class(
            st_m.spans[i].class,
        ) && frame_in_span(f, st_m.spans[i]) by {
        if cleared.owned.contains_key(f) {
            assert(!in_added(frame_k, 1, f));
            assert(st_m.ept.owned[f] == cleared.owned[f]);
            let i = choose|i: int|
                0 <= i < st_u.spans.len() && st_u.spans[i].slot == cleared.owned[f]
                    && is_exclusive_class(st_u.spans[i].class) && frame_in_span(f, st_u.spans[i]);
            assert(st_m.spans[i] == st_u.spans[i]);
        } else {
            assert(in_added(frame_k, 1, f));
            assert((f as int) == (frame_k as int));
            assert(f == frame_k);
            assert(st_m.ept.owned[f] == slot);
            assert(frame_in_span(f, st.spans[cover]));
            assert(st_m.spans[cover] == st.spans[cover]);
        }
    };
    assert(spans_cover_ept(st_m));
    assert(live_inv(st_m));
}

pub proof fn theorem_live_shared_ro_never_grants_write(
    st: LiveEptState,
    slot: GuestId,
    hpa: u64,
    bytes: u64,
    mt: u64,
    f: FrameId,
)
    requires
        live_inv(st),
        register_accepted(st, slot, hpa, bytes, LiveSpanClass::SharedReadOnly),
        frame_in_span(f, LiveSpan { slot: slot, class: LiveSpanClass::SharedReadOnly, hpa: hpa, bytes: bytes }),
        mt <= 7,
        page_aligned_4k(hpa),
    ensures
        live_inv(register_span(st, slot, hpa, bytes, LiveSpanClass::SharedReadOnly)),
        register_span(st, slot, hpa, bytes, LiveSpanClass::SharedReadOnly).ept.owned.contains_key(f)
            ==> register_span(st, slot, hpa, bytes, LiveSpanClass::SharedReadOnly).ept.owned[f] == slot,
        !ept_write_bit(ept_leaf_ro_enc(hpa, mt)),
        ept_hpa_from_pte(ept_leaf_ro_enc(hpa, mt)) == hpa,
{
    let st2 = register_span(st, slot, hpa, bytes, LiveSpanClass::SharedReadOnly);
    lemma_push_span_inv(
        st.spans,
        LiveSpan { slot: slot, class: LiveSpanClass::SharedReadOnly, hpa: hpa, bytes: bytes },
    );
    lemma_push_preserves_cover(
        st,
        LiveSpan { slot: slot, class: LiveSpanClass::SharedReadOnly, hpa: hpa, bytes: bytes },
    );
    if st2.ept.owned.contains_key(f) {
        let i = choose|i: int|
            0 <= i < st2.spans.len() && st2.spans[i].slot == st2.ept.owned[f]
                && is_exclusive_class(st2.spans[i].class) && frame_in_span(f, st2.spans[i]);
        let shared = LiveSpan { slot: slot, class: LiveSpanClass::SharedReadOnly, hpa: hpa, bytes: bytes };
        lemma_shared_frame_overlaps(st2.spans[i], shared, f);
        if st2.ept.owned[f] != slot {
            assert(span_blocked(st.spans, slot, hpa, bytes, LiveSpanClass::SharedReadOnly));
            assert(false);
        }
    }
    let pte = ept_leaf_ro_enc(hpa, mt);
    assert(hpa & !0xfffu64 == hpa) by (bit_vector)
        requires
            hpa % 4096u64 == 0,
    ;
    assert((pte & 0x2u64) == 0) by (bit_vector)
        requires
            pte == (hpa & !0xfffu64) | ((mt & 0x7u64) << 3) | 0x5u64,
            mt <= 7u64,
            hpa & !0xfffu64 == hpa,
    ;
    assert((pte & !0xfffu64) == hpa) by (bit_vector)
        requires
            pte == (hpa & !0xfffu64) | ((mt & 0x7u64) << 3) | 0x5u64,
            mt <= 7u64,
            hpa & !0xfffu64 == hpa,
    ;
}

pub proof fn theorem_live_reattach_after_unregister(st: LiveEptState, reg: LeafReg)
    requires
        can_attach(st, reg),
    ensures
        live_inv(unregister_slot(st, reg.slot)),
        can_attach(unregister_slot(st, reg.slot), reg),
        live_inv(attach_leaf(unregister_slot(st, reg.slot), reg)),
{
    lemma_unregister_inv(st, reg.slot);
    lemma_unmap_guest_exclusive(st.ept, reg.slot);
    let st2 = unregister_slot(st, reg.slot);
    assert(st2.ept == unmap_guest_ept(st.ept, reg.slot));
    lemma_gpa_free_after_unmap(st.ept, reg.slot, reg.slot, reg.gpa, frames_covered(reg.ps));
    assert(large_gpa_span_free(st2.ept, reg.slot, reg.gpa, reg.ps));
    assert forall|f: FrameId|
        frame_in_large_span(frame_of(reg.hpa), reg.ps, f) && st2.ept.owned.contains_key(f) implies st2.ept.owned[f]
            != reg.slot by {
        assert(st.ept.owned.contains_key(f));
        assert(st.ept.owned[f] != reg.slot);
        assert(st2.ept.owned[f] == st.ept.owned[f]);
    };
    if span_blocked(st2.spans, reg.slot, reg.hpa, page_size_bytes(reg.ps), LiveSpanClass::Exclusive) {
        let j = choose|j: int|
            0 <= j < st2.spans.len() && st2.spans[j].slot != reg.slot && spec_overlap(
                st2.spans[j].hpa,
                st2.spans[j].bytes,
                reg.hpa,
                page_size_bytes(reg.ps),
            ) && !both_shared(st2.spans[j].class, LiveSpanClass::Exclusive);
        lemma_kept_elem(st.spans, st.spans.len() as int, reg.slot, j);
        assert(span_blocked(st.spans, reg.slot, reg.hpa, page_size_bytes(reg.ps), LiveSpanClass::Exclusive));
        assert(false);
    }
    assert(can_attach(st2, reg));
    theorem_live_attach_leaf(st2, reg);
}

proof fn lemma_gpa_free_after_unmap(
    m: GhostEptMap,
    slot: GuestId,
    guest: GuestId,
    gpa: Gpa,
    n: u64,
)
    requires
        exclusive_ownership(m),
        span_gpas_free(m, guest, gpa, n),
        (gpa as int) + (n as int) * (PAGE_4K as int) <= (u64::MAX as int),
    ensures
        span_gpas_free(unmap_guest_ept(m, slot), guest, gpa, n),
    decreases n,
{
    if n > 0 {
        lemma_unmap_guest_exclusive(m, slot);
        assert(!m.by_gpa.contains_key((guest, gpa)));
        assert(!unmap_guest_ept(m, slot).by_gpa.contains_key((guest, gpa)));
        lemma_gpa_free_after_unmap(m, slot, guest, (gpa + PAGE_4K) as u64, (n - 1) as u64);
    }
}

} // verus!
