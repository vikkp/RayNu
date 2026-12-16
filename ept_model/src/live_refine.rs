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
use crate::{
    ept_hpa_from_pte, ept_leaf_large_enc, exclusive_ownership, frame_base_aligned, frames_covered,
    ghost_large_map, large_map_enabled, large_span_mapped, lemma_empty_exclusive,
    lemma_ept_leaf_large_decode, lemma_large_map_ok_exclusive, page_aligned, page_aligned_4k,
    page_size_bytes, FrameId, GhostEptMap, GhostPageSize, Gpa, GuestId, PAGE_1G, PAGE_2M, PAGE_4K,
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

pub open spec fn live_inv(st: LiveEptState) -> bool {
    span_table_inv(st.spans) && exclusive_ownership(st.ept)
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

pub open spec fn can_attach(st: LiveEptState, reg: LeafReg) -> bool {
    &&& live_inv(st)
    &&& leaf_bytes_ok(reg.hpa, reg.ps)
    &&& register_accepted(st, reg.slot, reg.hpa, page_size_bytes(reg.ps), LiveSpanClass::Exclusive)
    &&& large_map_enabled(st.ept, reg.slot, reg.gpa, frame_of(reg.hpa), reg.ps)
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

pub open spec fn unregister_slot(st: LiveEptState, slot: GuestId) -> LiveEptState {
    LiveEptState { spans: kept_prefix(st.spans, st.spans.len() as int, slot), ept: st.ept }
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
    lemma_push_span_inv(
        st.spans,
        LiveSpan {
            slot: reg.slot,
            class: LiveSpanClass::Exclusive,
            hpa: reg.hpa,
            bytes: page_size_bytes(reg.ps),
        },
    );
    lemma_large_map_ok_exclusive(st.ept, reg.slot, reg.gpa, frame_of(reg.hpa), reg.ps);
    match reg.ps {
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
        unregister_slot(st, slot).ept == st.ept,
        forall|i: int|
            0 <= i < unregister_slot(st, slot).spans.len()
                ==> unregister_slot(st, slot).spans[i].slot != slot,
        forall|i: int|
            0 <= i < st.spans.len() && st.spans[i].slot == other ==> exists|j: int|
                0 <= j < unregister_slot(st, slot).spans.len()
                    && unregister_slot(st, slot).spans[j] == st.spans[i],
{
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

pub proof fn theorem_framebuffer_pair(
    b: ReportRamBump,
    slot: GuestId,
    gpa0: Gpa,
)
    requires
        slot != 0,
        b.next != 0,
        (b.next as int) % (PAGE_2M as int) == 0,
        (b.next as int) + 2 * (PAGE_2M as int) <= (b.end as int),
        (b.next as int) + 2 * (PAGE_2M as int) <= (u64::MAX as int),
        page_aligned(GhostPageSize::TwoM, gpa0),
        page_aligned_4k(gpa0),
        (gpa0 as int) + 2 * (PAGE_2M as int) <= (u64::MAX as int),
        can_attach(
            empty_state(),
            LeafReg { slot: slot, gpa: gpa0, hpa: b.next, ps: GhostPageSize::TwoM },
        ),
        can_attach(
            attach_leaf(
                empty_state(),
                LeafReg { slot: slot, gpa: gpa0, hpa: b.next, ps: GhostPageSize::TwoM },
            ),
            LeafReg {
                slot: slot,
                gpa: (gpa0 + PAGE_2M) as u64,
                hpa: (b.next + PAGE_2M) as u64,
                ps: GhostPageSize::TwoM,
            },
        ),
    ensures
        take_2m(take_2m(b).unwrap().0).unwrap().1 == (b.next + PAGE_2M) as u64,
        !spec_overlap(b.next, PAGE_2M, (b.next + PAGE_2M) as u64, PAGE_2M),
        live_inv(attach_leaf(
            attach_leaf(
                empty_state(),
                LeafReg { slot: slot, gpa: gpa0, hpa: b.next, ps: GhostPageSize::TwoM },
            ),
            LeafReg {
                slot: slot,
                gpa: (gpa0 + PAGE_2M) as u64,
                hpa: (b.next + PAGE_2M) as u64,
                ps: GhostPageSize::TwoM,
            },
        )),
        exclusive_ownership(attach_leaf(
            attach_leaf(
                empty_state(),
                LeafReg { slot: slot, gpa: gpa0, hpa: b.next, ps: GhostPageSize::TwoM },
            ),
            LeafReg {
                slot: slot,
                gpa: (gpa0 + PAGE_2M) as u64,
                hpa: (b.next + PAGE_2M) as u64,
                ps: GhostPageSize::TwoM,
            },
        ).ept),
{
    theorem_bump_second_is_adjacent(b);
    theorem_live_attach_leaf(
        empty_state(),
        LeafReg { slot: slot, gpa: gpa0, hpa: b.next, ps: GhostPageSize::TwoM },
    );
    theorem_live_attach_leaf(
        attach_leaf(
            empty_state(),
            LeafReg { slot: slot, gpa: gpa0, hpa: b.next, ps: GhostPageSize::TwoM },
        ),
        LeafReg {
            slot: slot,
            gpa: (gpa0 + PAGE_2M) as u64,
            hpa: (b.next + PAGE_2M) as u64,
            ps: GhostPageSize::TwoM,
        },
    );
}

} // verus!
