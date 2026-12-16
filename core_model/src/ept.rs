//! Refines `memory/ept.rs` `register_hpa_span` and `unregister_hpa_slot`.
//!
//! The live registry is a fixed table of `SPAN_CAP` rows. This model keeps
//! the used rows in a `Vec`, in the same `Seq` style as `audit.rs`. A row is
//! valid when its HPA and length are nonzero and do not wrap. Two rows on
//! different slots are disjoint when either is exclusive. Shared-read-only
//! rows may overlap. Touching same-`(slot, class)` rows fold into one span,
//! including a chain that only meets after the window grows. The live
//! function does not reject an unaligned HPA.

use vstd::prelude::*;

verus! {

pub const SPAN_CAP: usize = 4096;

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum HpaSpanClass {
    Exclusive,
    SharedReadOnly,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum HpaSpanError {
    Empty,
    Overlap,
    Full,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub struct HpaSpanRec {
    pub slot: u8,
    pub class: HpaSpanClass,
    pub hpa: u64,
    pub bytes: u64,
}

pub open spec fn entry_valid(e: HpaSpanRec) -> bool {
    e.hpa != 0 && e.bytes != 0 && e.hpa.checked_add(e.bytes).is_some()
}

pub open spec fn spec_overlap(a: u64, ab: u64, b: u64, bb: u64) -> bool {
    match (a.checked_add(ab), b.checked_add(bb)) {
        (Some(ae), Some(be)) => a < be && b < ae,
        _ => true,
    }
}

pub open spec fn spec_end(hpa: u64, bytes: u64) -> u64
    recommends
        hpa.checked_add(bytes).is_some(),
{
    hpa.checked_add(bytes).unwrap()
}

pub open spec fn spec_touches(old_hpa: u64, old_bytes: u64, hpa: u64, end: u64) -> bool {
    match old_hpa.checked_add(old_bytes) {
        Some(old_end) => old_end >= hpa && end >= old_hpa,
        None => false,
    }
}

pub open spec fn spec_union(old_hpa: u64, old_bytes: u64, hpa: u64, end: u64) -> (u64, u64) {
    let old_end = match old_hpa.checked_add(old_bytes) {
        Some(e) => e,
        None => end,
    };
    let lo = if old_hpa < hpa { old_hpa } else { hpa };
    let hi = if old_end > end { old_end } else { end };
    let span = match hi.checked_sub(lo) {
        Some(b) => b,
        None => 0,
    };
    (lo, span)
}

pub open spec fn is_shared(c: HpaSpanClass) -> bool {
    match c {
        HpaSpanClass::SharedReadOnly => true,
        HpaSpanClass::Exclusive => false,
    }
}

pub open spec fn is_exclusive(c: HpaSpanClass) -> bool {
    !is_shared(c)
}

pub open spec fn same_class_spec(a: HpaSpanClass, b: HpaSpanClass) -> bool {
    is_shared(a) == is_shared(b)
}

pub open spec fn both_shared(a: HpaSpanClass, b: HpaSpanClass) -> bool {
    is_shared(a) && is_shared(b)
}

pub fn class_is_shared(c: HpaSpanClass) -> (v: bool)
    ensures
        v == is_shared(c),
{
    match c {
        HpaSpanClass::SharedReadOnly => true,
        HpaSpanClass::Exclusive => false,
    }
}

pub open spec fn covers_rec(e: HpaSpanRec, slot: u8, hpa: u64, bytes: u64, class: HpaSpanClass) -> bool {
    e.slot == slot && same_class_spec(e.class, class) && e.hpa <= hpa && match (
        e.hpa.checked_add(e.bytes),
        hpa.checked_add(bytes),
    ) {
        (Some(end), Some(hend)) => hend <= end,
        _ => false,
    }
}

pub open spec fn blocks_rec(e: HpaSpanRec, slot: u8, hpa: u64, bytes: u64, class: HpaSpanClass) -> bool {
    e.slot != slot && spec_overlap(e.hpa, e.bytes, hpa, bytes) && !both_shared(e.class, class)
}

pub open spec fn any_cover(s: Seq<HpaSpanRec>, slot: u8, hpa: u64, bytes: u64, class: HpaSpanClass) -> bool {
    exists|i: int| 0 <= i < s.len() && covers_rec(s[i], slot, hpa, bytes, class)
}

pub open spec fn any_block(s: Seq<HpaSpanRec>, slot: u8, hpa: u64, bytes: u64, class: HpaSpanClass) -> bool {
    exists|i: int| 0 <= i < s.len() && blocks_rec(s[i], slot, hpa, bytes, class)
}

pub open spec fn pairwise_exclusive(s: Seq<HpaSpanRec>) -> bool {
    forall|i: int, j: int|
        0 <= i < s.len() && 0 <= j < s.len() && s[i].slot != s[j].slot && (
        is_exclusive(s[i].class) || is_exclusive(s[j].class))
            ==> !spec_overlap(s[i].hpa, s[i].bytes, s[j].hpa, s[j].bytes)
}

pub open spec fn seq_inv(s: Seq<HpaSpanRec>) -> bool {
    &&& s.len() <= SPAN_CAP as int
    &&& forall|i: int| 0 <= i < s.len() ==> entry_valid(#[trigger] s[i])
    &&& pairwise_exclusive(s)
}

pub open spec fn kept_prefix(s: Seq<HpaSpanRec>, n: int, slot: u8) -> Seq<HpaSpanRec>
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

pub open spec fn kept(s: Seq<HpaSpanRec>, slot: u8) -> Seq<HpaSpanRec> {
    kept_prefix(s, s.len() as int, slot)
}

pub open spec fn touches_rec(e: HpaSpanRec, slot: u8, class: HpaSpanClass, hpa: u64, end: u64) -> bool {
    e.slot == slot && same_class_spec(e.class, class) && spec_touches(e.hpa, e.bytes, hpa, end)
}

pub open spec fn any_touch(s: Seq<HpaSpanRec>, slot: u8, class: HpaSpanClass, hpa: u64, end: u64) -> bool {
    exists|i: int| 0 <= i < s.len() && #[trigger] touches_rec(s[i], slot, class, hpa, end)
}

pub open spec fn contains_range(outer_h: u64, outer_b: u64, inner_h: u64, inner_b: u64) -> bool {
    &&& outer_h <= inner_h
    &&& outer_h.checked_add(outer_b).is_some()
    &&& inner_h.checked_add(inner_b).is_some()
    &&& inner_h.checked_add(inner_b).unwrap() <= outer_h.checked_add(outer_b).unwrap()
}

pub open spec fn removed_prefix(s: Seq<HpaSpanRec>, n: int, idx: int) -> Seq<HpaSpanRec>
    decreases n,
{
    if n <= 0 {
        Seq::empty()
    } else {
        let rest = removed_prefix(s, n - 1, idx);
        if n - 1 == idx {
            rest
        } else {
            rest.push(s[n - 1])
        }
    }
}

pub open spec fn removed_at(s: Seq<HpaSpanRec>, idx: int) -> Seq<HpaSpanRec> {
    removed_prefix(s, s.len() as int, idx)
}

pub struct SpanTable {
    pub entries: Vec<HpaSpanRec>,
}

impl SpanTable {
    pub open spec fn inv(&self) -> bool {
        seq_inv(self.entries@)
    }

    pub fn empty() -> (t: Self)
        ensures
            t.inv(),
            t.entries@.len() == 0,
    {
        SpanTable { entries: Vec::new() }
    }

    pub fn ranges_overlap(a: u64, a_bytes: u64, b: u64, b_bytes: u64) -> (v: bool)
        ensures
            v == spec_overlap(a, a_bytes, b, b_bytes),
    {
        let Some(ae) = a.checked_add(a_bytes) else {
            return true;
        };
        let Some(be) = b.checked_add(b_bytes) else {
            return true;
        };
        a < be && b < ae
    }

    pub fn touches(old_hpa: u64, old_bytes: u64, hpa: u64, end: u64) -> (v: bool)
        ensures
            v == spec_touches(old_hpa, old_bytes, hpa, end),
    {
        let Some(old_end) = old_hpa.checked_add(old_bytes) else {
            return false;
        };
        old_end >= hpa && end >= old_hpa
    }

    pub fn union_range(old_hpa: u64, old_bytes: u64, hpa: u64, end: u64) -> (out: (u64, u64))
        ensures
            out == spec_union(old_hpa, old_bytes, hpa, end),
    {
        let old_end = match old_hpa.checked_add(old_bytes) {
            Some(e) => e,
            None => end,
        };
        let lo = if old_hpa < hpa { old_hpa } else { hpa };
        let hi = if old_end > end { old_end } else { end };
        let span = match hi.checked_sub(lo) {
            Some(b) => b,
            None => 0,
        };
        (lo, span)
    }

    pub fn read_at(&self, i: usize) -> (e: HpaSpanRec)
        requires
            i < self.entries.len(),
        ensures
            e == self.entries@[i as int],
    {
        self.entries[i]
    }

    pub fn covers_one(e: HpaSpanRec, slot: u8, hpa: u64, bytes: u64, class: HpaSpanClass) -> (v: bool)
        ensures
            v == covers_rec(e, slot, hpa, bytes, class),
    {
        let same = class_is_shared(e.class) == class_is_shared(class);
        proof {
            assert(same == same_class_spec(e.class, class));
        }
        e.slot == slot && same && e.hpa <= hpa && match (
            e.hpa.checked_add(e.bytes),
            hpa.checked_add(bytes),
        ) {
            (Some(end), Some(hend)) => hend <= end,
            _ => false,
        }
    }

    pub fn blocks_one(e: HpaSpanRec, slot: u8, hpa: u64, bytes: u64, class: HpaSpanClass) -> (v: bool)
        ensures
            v == blocks_rec(e, slot, hpa, bytes, class),
    {
        let overlap = Self::ranges_overlap(e.hpa, e.bytes, hpa, bytes);
        let shared = class_is_shared(e.class) && class_is_shared(class);
        proof {
            assert(overlap == spec_overlap(e.hpa, e.bytes, hpa, bytes));
            assert(shared == both_shared(e.class, class));
        }
        e.slot != slot && overlap && !shared
    }

    pub fn find_cover(&self, slot: u8, hpa: u64, bytes: u64, class: HpaSpanClass) -> (found: bool)
        ensures
            found == any_cover(self.entries@, slot, hpa, bytes, class),
    {
        let mut i: usize = 0;
        while i < self.entries.len()
            invariant
                i <= self.entries.len(),
                forall|j: int| 0 <= j < i as int ==> !covers_rec(#[trigger] self.entries@[j], slot, hpa, bytes, class),
            decreases self.entries.len() - i,
        {
            let e = self.read_at(i);
            if Self::covers_one(e, slot, hpa, bytes, class) {
                assert(covers_rec(self.entries@[i as int], slot, hpa, bytes, class));
                return true;
            }
            assert(!covers_rec(self.entries@[i as int], slot, hpa, bytes, class));
            i = i + 1;
        }
        assert forall|j: int| 0 <= j < self.entries@.len() implies !covers_rec(self.entries@[j], slot, hpa, bytes, class) by {
        };
        false
    }

    pub fn find_block(&self, slot: u8, hpa: u64, bytes: u64, class: HpaSpanClass) -> (found: bool)
        ensures
            found == any_block(self.entries@, slot, hpa, bytes, class),
    {
        let mut i: usize = 0;
        while i < self.entries.len()
            invariant
                i <= self.entries.len(),
                forall|j: int| 0 <= j < i as int ==> !blocks_rec(#[trigger] self.entries@[j], slot, hpa, bytes, class),
            decreases self.entries.len() - i,
        {
            let e = self.read_at(i);
            if Self::blocks_one(e, slot, hpa, bytes, class) {
                assert(blocks_rec(self.entries@[i as int], slot, hpa, bytes, class));
                return true;
            }
            assert(!blocks_rec(self.entries@[i as int], slot, hpa, bytes, class));
            i = i + 1;
        }
        assert forall|j: int| 0 <= j < self.entries@.len() implies !blocks_rec(self.entries@[j], slot, hpa, bytes, class) by {
        };
        false
    }

    pub fn push_entry(&mut self, rec: HpaSpanRec)
        requires
            old(self).inv(),
            old(self).entries@.len() < SPAN_CAP as int,
            entry_valid(rec),
            !any_block(old(self).entries@, rec.slot, rec.hpa, rec.bytes, rec.class),
        ensures
            final(self).inv(),
            final(self).entries@ == old(self).entries@.push(rec),
    {
        self.entries.push(rec);
        proof {
            broadcast use vstd::seq::group_seq_axioms;
            lemma_push_keeps_inv(old(self).entries@, rec);
        }
    }

    pub fn register(
        &mut self,
        slot: u8,
        hpa: u64,
        bytes: u64,
        class: HpaSpanClass,
    ) -> (r: Result<(), HpaSpanError>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            (hpa == 0 || bytes == 0 || hpa.checked_add(bytes).is_none()) ==> r == Err(HpaSpanError::Empty) && final(self).entries@ == old(self).entries@,
            hpa != 0 && bytes != 0 && hpa.checked_add(bytes).is_some() && any_cover(old(self).entries@, slot, hpa, bytes, class) ==> r == Ok(()) && final(self).entries@ == old(self).entries@,
            hpa != 0 && bytes != 0 && hpa.checked_add(bytes).is_some() && !any_cover(old(self).entries@, slot, hpa, bytes, class) && any_block(old(self).entries@, slot, hpa, bytes, class) ==> r == Err(HpaSpanError::Overlap) && final(self).entries@ == old(self).entries@,
            hpa != 0 && bytes != 0 && hpa.checked_add(bytes).is_some() && !any_cover(old(self).entries@, slot, hpa, bytes, class) && !any_block(old(self).entries@, slot, hpa, bytes, class) && old(self).entries@.len() == 0 ==> r == Ok(()) && final(self).entries@ == old(self).entries@.push(HpaSpanRec { slot: slot, class: class, hpa: hpa, bytes: bytes }),
            hpa != 0 && bytes != 0 && hpa.checked_add(bytes).is_some() && !any_cover(old(self).entries@, slot, hpa, bytes, class) && !any_block(old(self).entries@, slot, hpa, bytes, class) && !any_touch(old(self).entries@, slot, class, hpa, spec_end(hpa, bytes)) && old(self).entries@.len() > 0 && old(self).entries@.len() < SPAN_CAP as int && !(old(self).entries@.len() == 1 && old(self).entries@[0].slot == slot && same_class_spec(old(self).entries@[0].class, class) && spec_touches(old(self).entries@[0].hpa, old(self).entries@[0].bytes, hpa, spec_end(hpa, bytes))) ==> r == Ok(()) && final(self).entries@ == old(self).entries@.push(HpaSpanRec { slot: slot, class: class, hpa: hpa, bytes: bytes }),
            hpa != 0 && bytes != 0 && hpa.checked_add(bytes).is_some() && !any_cover(old(self).entries@, slot, hpa, bytes, class) && !any_block(old(self).entries@, slot, hpa, bytes, class) && !any_touch(old(self).entries@, slot, class, hpa, spec_end(hpa, bytes)) && old(self).entries@.len() >= SPAN_CAP as int ==> r == Err(HpaSpanError::Full) && final(self).entries@ == old(self).entries@,
            hpa != 0 && bytes != 0 && hpa.checked_add(bytes).is_some() && !any_cover(old(self).entries@, slot, hpa, bytes, class) && !any_block(old(self).entries@, slot, hpa, bytes, class) && any_touch(old(self).entries@, slot, class, hpa, spec_end(hpa, bytes)) && old(self).entries@.len() > 1 ==> r == Ok(()) && (exists|i: int| 0 <= i < final(self).entries@.len() && covers_rec(final(self).entries@[i], slot, hpa, bytes, class)) && (forall|j: int| 0 <= j < old(self).entries@.len() && old(self).entries@[j].slot != slot ==> exists|k: int| 0 <= k < final(self).entries@.len() && final(self).entries@[k] == old(self).entries@[j]),
            hpa != 0 && bytes != 0 && hpa.checked_add(bytes).is_some() && !any_cover(old(self).entries@, slot, hpa, bytes, class) && !any_block(old(self).entries@, slot, hpa, bytes, class) && old(self).entries@.len() == 1 && old(self).entries@[0].slot == slot && old(self).entries@[0].class == class && spec_touches(old(self).entries@[0].hpa, old(self).entries@[0].bytes, hpa, spec_end(hpa, bytes)) ==> r == Ok(()) && final(self).entries@.len() == 1 && final(self).entries@[0].slot == slot && final(self).entries@[0].class == class && final(self).entries@[0].hpa == spec_union(old(self).entries@[0].hpa, old(self).entries@[0].bytes, hpa, spec_end(hpa, bytes)).0 && final(self).entries@[0].bytes == spec_union(old(self).entries@[0].hpa, old(self).entries@[0].bytes, hpa, spec_end(hpa, bytes)).1,
    {
        if hpa == 0 || bytes == 0 {
            return Err(HpaSpanError::Empty);
        }
        let Some(end) = hpa.checked_add(bytes) else {
            return Err(HpaSpanError::Empty);
        };
        if self.find_cover(slot, hpa, bytes, class) {
            return Ok(());
        }
        if self.find_block(slot, hpa, bytes, class) {
            return Err(HpaSpanError::Overlap);
        }
        let rec = HpaSpanRec { slot: slot, class: class, hpa: hpa, bytes: bytes };
        if self.entries.len() == 0 {
            self.push_entry(rec);
            return Ok(());
        }
        if self.entries.len() == 1 {
            let e = self.read_at(0);
            if e.slot == slot && class_is_shared(e.class) == class_is_shared(class) && Self::touches(e.hpa, e.bytes, hpa, end) {
                let (lo, span) = Self::union_range(e.hpa, e.bytes, hpa, end);
                self.entries.set(0, HpaSpanRec { slot: slot, class: class, hpa: lo, bytes: span });
                return Ok(());
            }
        }
        let ghost before = self.entries@;
        let orig_end = end;
        let mut h = hpa;
        let mut b = bytes;
        let mut win = end;
        let mut merged = false;
        let mut i: usize = 0;
        proof {
            assert(entry_valid(rec));
            assert(contains_range(hpa, bytes, hpa, bytes));
            assert(!any_block(before, slot, hpa, bytes, class));
            assert(seq_inv(before));
        }
        while i < self.entries.len()
            invariant
                self.inv(),
                seq_inv(before),
                before.len() <= SPAN_CAP as int,
                i <= self.entries.len(),
                entry_valid(HpaSpanRec { slot: slot, class: class, hpa: h, bytes: b }),
                h.checked_add(b) == Some(win),
                !any_block(self.entries@, slot, h, b, class),
                contains_range(h, b, hpa, bytes),
                self.entries@.len() <= before.len(),
                merged ==> self.entries@.len() < before.len(),
                merged ==> any_touch(before, slot, class, hpa, orig_end),
                !merged ==> h == hpa && b == bytes && win == orig_end && self.entries@ == before,
                !merged ==> forall|j: int| 0 <= j < i as int ==> !touches_rec(#[trigger] before[j], slot, class, hpa, orig_end),
                forall|j: int|
                    0 <= j < before.len() && before[j].slot != slot ==> exists|k: int|
                        0 <= k < self.entries@.len() && self.entries@[k] == before[j],
            decreases self.entries.len(), self.entries.len() - i,
        {
            let e = self.read_at(i);
            if e.slot == slot && class_is_shared(e.class) == class_is_shared(class)
                && Self::touches(e.hpa, e.bytes, h, win)
            {
                let (lo, span) = Self::union_range(e.hpa, e.bytes, h, win);
                let ghost pre = self.entries@;
                let ghost pre_i = i as int;
                let ghost old_h = h;
                let ghost old_b = b;
                proof {
                    assert(same_class_spec(e.class, class));
                    assert(touches_rec(pre[pre_i], slot, class, h, win));
                    assert((lo, span) == spec_union(e.hpa, e.bytes, h, win));
                    lemma_merge_clear(pre, pre_i, slot, class, h, b);
                }
                let ghost old_len = pre.len();
                self.remove_at(i);
                proof {
                    lemma_removed_count(pre, pre.len() as int, pre_i);
                    assert(self.entries@ == removed_at(pre, pre_i));
                    assert(self.entries@.len() == old_len - 1);
                    assert(self.entries.len() < old_len);
                    assert(self.entries@.len() <= before.len());
                    assert(self.entries@.len() < before.len());
                    assert forall|j: int|
                        0 <= j < before.len() && before[j].slot != slot implies exists|k: int|
                        0 <= k < self.entries@.len() && self.entries@[k] == before[j] by {
                        let p = choose|p: int| 0 <= p < pre.len() && pre[p] == before[j];
                        assert(pre[pre_i].slot == slot);
                        assert(p != pre_i);
                        lemma_removed_keeps(pre, pre.len() as int, pre_i, p);
                    };
                    lemma_contains_trans(lo, span, old_h, old_b, hpa, bytes);
                }
                h = lo;
                b = span;
                let win2 = match lo.checked_add(span) {
                    Some(v) => v,
                    None => {
                        proof {
                            assert(lo.checked_add(span).is_some());
                        }
                        win
                    },
                };
                win = win2;
                merged = true;
                i = 0;
            } else {
                proof {
                    assert(!touches_rec(self.entries@[i as int], slot, class, h, win));
                }
                i = i + 1;
            }
        }
        if merged {
            let grown = HpaSpanRec { slot: slot, class: class, hpa: h, bytes: b };
            let ghost kept_rows = self.entries@;
            proof {
                assert(self.entries@.len() < before.len());
                assert(self.entries.len() < SPAN_CAP);
                assert(covers_rec(grown, slot, hpa, bytes, class));
                assert(any_touch(before, slot, class, hpa, orig_end));
            }
            self.push_entry(grown);
            proof {
                broadcast use vstd::seq::group_seq_axioms;
                assert(self.entries@ == kept_rows.push(grown));
                let last = kept_rows.len() as int;
                assert(self.entries@[last] == grown);
                assert(covers_rec(self.entries@[last], slot, hpa, bytes, class));
                assert forall|j: int|
                    0 <= j < before.len() && before[j].slot != slot implies exists|k: int|
                    0 <= k < self.entries@.len() && self.entries@[k] == before[j] by {
                    let p = choose|p: int| 0 <= p < kept_rows.len() && kept_rows[p] == before[j];
                    assert(self.entries@[p] == kept_rows[p]);
                };
            }
            return Ok(());
        }
        proof {
            assert(self.entries@ == before);
            assert forall|j: int| 0 <= j < before.len() implies !touches_rec(before[j], slot, class, hpa, orig_end) by {
            };
            assert(!any_touch(before, slot, class, hpa, orig_end));
        }
        if self.entries.len() >= SPAN_CAP {
            return Err(HpaSpanError::Full);
        }
        self.push_entry(rec);
        Ok(())
    }

    pub fn remove_at(&mut self, idx: usize)
        requires
            old(self).inv(),
            idx < old(self).entries.len(),
        ensures
            final(self).inv(),
            final(self).entries@ == removed_at(old(self).entries@, idx as int),
    {
        let ghost src = self.entries@;
        let ghost gi = idx as int;
        let mut out: Vec<HpaSpanRec> = Vec::new();
        let mut i: usize = 0;
        while i < self.entries.len()
            invariant
                i <= self.entries.len(),
                self.entries@ == src,
                gi == idx as int,
                gi < src.len(),
                out@ == removed_prefix(src, i as int, gi),
            decreases self.entries.len() - i,
        {
            let ghost prev = i as int;
            if i != idx {
                let e = self.read_at(i);
                out.push(e);
                proof {
                    broadcast use vstd::seq::group_seq_axioms;
                    assert(prev == i as int);
                    assert(gi == idx as int);
                    lemma_usize_neq(i, idx);
                    assert(i as int != idx as int);
                    assert(prev != gi);
                    lemma_removed_step(src, prev + 1, gi);
                    assert(removed_prefix(src, prev + 1, gi) == removed_prefix(src, prev, gi).push(src[prev]));
                    assert(out@ == removed_prefix(src, prev, gi).push(src[prev]));
                    assert(out@ == removed_prefix(src, prev + 1, gi));
                }
            } else {
                proof {
                    assert(prev == i as int);
                    assert(gi == idx as int);
                    lemma_usize_eq(i, idx);
                    assert(i as int == idx as int);
                    assert(prev == gi);
                    lemma_removed_step(src, prev + 1, gi);
                    assert(removed_prefix(src, prev + 1, gi) == removed_prefix(src, prev, gi));
                    assert(out@ == removed_prefix(src, prev + 1, gi));
                }
            }
            i = i + 1;
            proof {
                assert(i as int == prev + 1);
                assert(out@ == removed_prefix(src, i as int, gi));
            }
        }
        self.entries = out;
        proof {
            lemma_removed_prefix_inv(src, src.len() as int, gi);
        }
    }

    pub fn unregister(&mut self, slot: u8)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).entries@ == kept(old(self).entries@, slot),
    {
        let ghost src = self.entries@;
        let mut out: Vec<HpaSpanRec> = Vec::new();
        let mut i: usize = 0;
        while i < self.entries.len()
            invariant
                i <= self.entries.len(),
                self.entries@ == src,
                out@ == kept_prefix(src, i as int, slot),
            decreases self.entries.len() - i,
        {
            let e = self.read_at(i);
            if e.slot != slot {
                out.push(e);
                proof {
                    broadcast use vstd::seq::group_seq_axioms;
                }
            }
            i = i + 1;
        }
        self.entries = out;
        proof {
            lemma_kept_inv(src, slot);
        }
    }
}

proof fn lemma_push_keeps_inv(s: Seq<HpaSpanRec>, rec: HpaSpanRec)
    requires
        seq_inv(s),
        s.len() < SPAN_CAP as int,
        entry_valid(rec),
        !any_block(s, rec.slot, rec.hpa, rec.bytes, rec.class),
    ensures
        seq_inv(s.push(rec)),
{
    broadcast use vstd::seq::group_seq_axioms;
    let pushed = s.push(rec);
    assert(pushed.len() == s.len() + 1);
    assert forall|i: int| 0 <= i < pushed.len() implies entry_valid(pushed[i]) by {
        if i < s.len() {
            assert(pushed[i] == s[i]);
        } else {
            assert(pushed[i] == rec);
        }
    };
    assert(pairwise_exclusive(pushed));
}

proof fn lemma_kept_len(s: Seq<HpaSpanRec>, n: int, slot: u8)
    requires
        0 <= n <= s.len(),
    ensures
        kept_prefix(s, n, slot).len() <= n,
    decreases n,
{
    if n > 0 {
        lemma_kept_len(s, n - 1, slot);
    }
}

proof fn lemma_kept_elem(s: Seq<HpaSpanRec>, n: int, slot: u8, i: int)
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

proof fn lemma_kept_prefix_inv(s: Seq<HpaSpanRec>, n: int, slot: u8)
    requires
        seq_inv(s),
        0 <= n <= s.len(),
    ensures
        seq_inv(kept_prefix(s, n, slot)),
    decreases n,
{
    if n > 0 {
        lemma_kept_prefix_inv(s, n - 1, slot);
        let rest = kept_prefix(s, n - 1, slot);
        if s[n - 1].slot != slot {
            lemma_kept_len(s, n - 1, slot);
            assert forall|i: int| 0 <= i < rest.len() implies !blocks_rec(rest[i], s[n - 1].slot, s[n - 1].hpa, s[n - 1].bytes, s[n - 1].class) by {
                lemma_kept_elem(s, n - 1, slot, i);
            };
            assert(!any_block(rest, s[n - 1].slot, s[n - 1].hpa, s[n - 1].bytes, s[n - 1].class));
            lemma_push_keeps_inv(rest, s[n - 1]);
        }
    }
}

proof fn lemma_kept_inv(s: Seq<HpaSpanRec>, slot: u8)
    requires
        seq_inv(s),
    ensures
        seq_inv(kept(s, slot)),
{
    lemma_kept_prefix_inv(s, s.len() as int, slot);
}

proof fn lemma_other_survives(s: Seq<HpaSpanRec>, n: int, slot: u8, other: u8, i: int)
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
        assert(0 <= j < out.len());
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
            assert(out[j] == s[i]);
        }
    }
}

proof fn lemma_usize_eq(a: usize, b: usize)
    requires
        a == b,
    ensures
        a as int == b as int,
{
}

proof fn lemma_usize_neq(a: usize, b: usize)
    requires
        a != b,
    ensures
        a as int != b as int,
{
}

proof fn lemma_removed_step(s: Seq<HpaSpanRec>, n: int, idx: int)
    requires
        0 < n <= s.len(),
    ensures
        n - 1 == idx ==> removed_prefix(s, n, idx) == removed_prefix(s, n - 1, idx),
        n - 1 != idx ==> removed_prefix(s, n, idx) == removed_prefix(s, n - 1, idx).push(s[n - 1]),
{
}

proof fn lemma_removed_len(s: Seq<HpaSpanRec>, n: int, idx: int)
    requires
        0 <= n <= s.len(),
    ensures
        removed_prefix(s, n, idx).len() <= n,
    decreases n,
{
    if n > 0 {
        lemma_removed_len(s, n - 1, idx);
        broadcast use vstd::seq::group_seq_axioms;
    }
}

proof fn lemma_removed_count(s: Seq<HpaSpanRec>, n: int, idx: int)
    requires
        0 <= n <= s.len(),
        0 <= idx,
    ensures
        idx >= n ==> removed_prefix(s, n, idx).len() == n,
        idx < n ==> removed_prefix(s, n, idx).len() == n - 1,
    decreases n,
{
    if n > 0 {
        lemma_removed_count(s, n - 1, idx);
        broadcast use vstd::seq::group_seq_axioms;
    }
}

proof fn lemma_removed_elem(s: Seq<HpaSpanRec>, n: int, idx: int, i: int)
    requires
        0 <= n <= s.len(),
        0 <= idx < s.len(),
        0 <= i < removed_prefix(s, n, idx).len(),
    ensures
        exists|k: int| 0 <= k < n && k != idx && removed_prefix(s, n, idx)[i] == s[k],
    decreases n,
{
    broadcast use vstd::seq::group_seq_axioms;
    if n > 0 {
        let rest = removed_prefix(s, n - 1, idx);
        if n - 1 == idx {
            lemma_removed_elem(s, n - 1, idx, i);
        } else if i < rest.len() {
            lemma_removed_elem(s, n - 1, idx, i);
        } else {
            assert(removed_prefix(s, n, idx)[i] == s[n - 1]);
            assert(n - 1 != idx);
        }
    }
}

proof fn lemma_removed_prefix_inv(s: Seq<HpaSpanRec>, n: int, idx: int)
    requires
        seq_inv(s),
        0 <= n <= s.len(),
        0 <= idx < s.len(),
    ensures
        seq_inv(removed_prefix(s, n, idx)),
    decreases n,
{
    if n > 0 {
        lemma_removed_prefix_inv(s, n - 1, idx);
        if n - 1 != idx {
            let rest = removed_prefix(s, n - 1, idx);
            lemma_removed_len(s, n - 1, idx);
            assert(rest.len() < SPAN_CAP as int);
            assert forall|i: int|
                0 <= i < rest.len() implies !blocks_rec(
                    rest[i],
                    s[n - 1].slot,
                    s[n - 1].hpa,
                    s[n - 1].bytes,
                    s[n - 1].class,
                ) by {
                lemma_removed_elem(s, n - 1, idx, i);
                let k = choose|k: int| 0 <= k < n - 1 && k != idx && rest[i] == s[k];
                let rec = s[n - 1];
                if rest[i].slot != rec.slot && !both_shared(rest[i].class, rec.class) {
                    assert(is_exclusive(s[k].class) || is_exclusive(rec.class));
                    assert(!spec_overlap(s[k].hpa, s[k].bytes, rec.hpa, rec.bytes));
                }
            };
            assert(!any_block(rest, s[n - 1].slot, s[n - 1].hpa, s[n - 1].bytes, s[n - 1].class));
            lemma_push_keeps_inv(rest, s[n - 1]);
        }
    }
}

proof fn lemma_removed_keeps(s: Seq<HpaSpanRec>, n: int, idx: int, j: int)
    requires
        0 <= j < n <= s.len(),
        0 <= idx < s.len(),
        j != idx,
    ensures
        exists|k: int| 0 <= k < removed_prefix(s, n, idx).len() && removed_prefix(s, n, idx)[k] == s[j],
    decreases n - j,
{
    broadcast use vstd::seq::group_seq_axioms;
    let rest = removed_prefix(s, n - 1, idx);
    if j == n - 1 {
        assert(n - 1 != idx);
        let out = removed_prefix(s, n, idx);
        assert(out == rest.push(s[n - 1]));
        let k = rest.len() as int;
        assert(out[k] == s[j]);
        assert(0 <= k < out.len());
        assert(exists|t: int| 0 <= t < out.len() && out[t] == s[j]);
    } else {
        lemma_removed_keeps(s, n - 1, idx, j);
        if n - 1 == idx {
            assert(removed_prefix(s, n, idx) == rest);
        } else {
            let out = removed_prefix(s, n, idx);
            assert(out == rest.push(s[n - 1]));
            let k = choose|k: int| 0 <= k < rest.len() && rest[k] == s[j];
            assert(out[k] == rest[k]);
            assert(out[k] == s[j]);
        }
    }
}

proof fn lemma_union_valid(a: u64, ab: u64, b: u64, bb: u64)
    requires
        a != 0,
        ab != 0,
        a.checked_add(ab).is_some(),
        b != 0,
        bb != 0,
        b.checked_add(bb).is_some(),
        spec_touches(a, ab, b, spec_end(b, bb)),
    ensures
        ({
            let u = spec_union(a, ab, b, spec_end(b, bb));
            &&& u.0 != 0
            &&& u.1 != 0
            &&& u.0.checked_add(u.1).is_some()
            &&& u.0 <= a
            &&& u.0 <= b
            &&& contains_range(u.0, u.1, a, ab)
            &&& contains_range(u.0, u.1, b, bb)
        }),
{
    let ae = a.checked_add(ab).unwrap();
    let be = b.checked_add(bb).unwrap();
    assert(a + ab <= u64::MAX);
    assert(b + bb <= u64::MAX);
    assert(ae == (a + ab) as u64);
    assert(be == (b + bb) as u64);
    assert(ae > a);
    assert(be > b);
    assert(spec_end(a, ab) == ae);
    assert(spec_end(b, bb) == be);
    let u = spec_union(a, ab, b, be);
    let lo = if a < b {
        a
    } else {
        b
    };
    let hi = if ae > be {
        ae
    } else {
        be
    };
    assert(u.0 == lo);
    assert(lo != 0);
    if a <= b {
        assert(lo == a);
        assert(ae >= b);
        assert(hi >= ae);
        assert(hi > lo);
    } else {
        assert(be >= a);
        assert(hi >= be);
        assert(hi > lo);
    }
    assert(hi - lo > 0);
    assert(hi - lo <= u64::MAX);
    assert(lo + (hi - lo) == hi);
    assert(u.1 == (hi - lo) as u64);
    assert(u.0.checked_add(u.1) == Some(hi));
}

proof fn lemma_parts_cover_union(a: u64, ae: u64, b: u64, be: u64, c: u64, ce: u64)
    requires
        a < ae,
        b < be,
        c < ce,
        ae >= b,
        be >= a,
        (if a < b {
            a
        } else {
            b
        }) < ce,
        c < (if ae > be {
            ae
        } else {
            be
        }),
    ensures
        (a < ce && c < ae) || (b < ce && c < be),
{
    if a <= b {
        assert(a < ce);
        if c < ae {
            assert(a < ce && c < ae);
        } else {
            assert(c >= ae);
            assert(c >= b);
            if c < be {
                if b >= ce {
                    assert(c >= ce);
                    assert(false);
                } else {
                    assert(b < ce && c < be);
                }
            } else {
                assert(c >= (if ae > be {
                    ae
                } else {
                    be
                }));
                assert(false);
            }
        }
    } else {
        assert(b < ce);
        if c < be {
            assert(b < ce && c < be);
        } else {
            assert(c >= be);
            assert(c >= a);
            if c < ae {
                if a >= ce {
                    assert(c >= ce);
                    assert(false);
                } else {
                    assert(a < ce && c < ae);
                }
            } else {
                assert(c >= (if ae > be {
                    ae
                } else {
                    be
                }));
                assert(false);
            }
        }
    }
}

proof fn lemma_contains_trans(oh: u64, ob: u64, mh: u64, mb: u64, ih: u64, ib: u64)
    requires
        contains_range(oh, ob, mh, mb),
        contains_range(mh, mb, ih, ib),
    ensures
        contains_range(oh, ob, ih, ib),
{
    let ie = ih.checked_add(ib).unwrap();
    let me = mh.checked_add(mb).unwrap();
    let oe = oh.checked_add(ob).unwrap();
    assert(oh <= ih);
    assert(ie <= oe);
}

proof fn lemma_merge_clear(
    s: Seq<HpaSpanRec>,
    idx: int,
    slot: u8,
    class: HpaSpanClass,
    h: u64,
    b: u64,
)
    requires
        seq_inv(s),
        0 <= idx < s.len(),
        entry_valid(HpaSpanRec { slot: slot, class: class, hpa: h, bytes: b }),
        !any_block(s, slot, h, b, class),
        touches_rec(s[idx], slot, class, h, spec_end(h, b)),
        same_class_spec(s[idx].class, class),
    ensures
        ({
            let u = spec_union(s[idx].hpa, s[idx].bytes, h, spec_end(h, b));
            &&& entry_valid(HpaSpanRec { slot: slot, class: class, hpa: u.0, bytes: u.1 })
            &&& u.0.checked_add(u.1).is_some()
            &&& !any_block(removed_at(s, idx), slot, u.0, u.1, class)
            &&& contains_range(u.0, u.1, h, b)
            &&& contains_range(u.0, u.1, s[idx].hpa, s[idx].bytes)
        }),
{
    let e = s[idx];
    lemma_union_valid(e.hpa, e.bytes, h, b);
    let u = spec_union(e.hpa, e.bytes, h, spec_end(h, b));
    let r = removed_at(s, idx);
    assert forall|j: int| 0 <= j < r.len() implies !blocks_rec(r[j], slot, u.0, u.1, class) by {
        lemma_removed_elem(s, s.len() as int, idx, j);
        let oi = choose|k: int| 0 <= k < s.len() && k != idx && r[j] == s[k];
        let f = s[oi];
        if f.slot == slot || both_shared(f.class, class) {
            assert(!blocks_rec(f, slot, u.0, u.1, class));
        } else {
            assert(!spec_overlap(f.hpa, f.bytes, h, b));
            assert(!both_shared(f.class, e.class));
            assert(is_exclusive(f.class) || is_exclusive(e.class));
            assert(!spec_overlap(e.hpa, e.bytes, f.hpa, f.bytes));
            let ae = e.hpa.checked_add(e.bytes).unwrap();
            let be = spec_end(h, b);
            let ce = f.hpa.checked_add(f.bytes).unwrap();
            let ue = u.0.checked_add(u.1).unwrap();
            if spec_overlap(u.0, u.1, f.hpa, f.bytes) {
                assert(u.0 < ce && f.hpa < ue);
                lemma_parts_cover_union(e.hpa, ae, h, be, f.hpa, ce);
                assert(false);
            }
            assert(!blocks_rec(f, slot, u.0, u.1, class));
        }
    };
    assert(!any_block(r, slot, u.0, u.1, class));
}

pub fn theorem_span_rejects_empty(
    mut t: SpanTable,
    slot: u8,
    hpa: u64,
    bytes: u64,
    class: HpaSpanClass,
)
    requires
        t.inv(),
        hpa == 0 || bytes == 0 || hpa.checked_add(bytes).is_none(),
{
    let ghost before = t.entries@;
    let r = t.register(slot, hpa, bytes, class);
    assert(r == Err(HpaSpanError::Empty));
    assert(t.entries@ == before);
    assert(t.inv());
}

pub fn theorem_span_cross_slot_overlap(
    mut t: SpanTable,
    s1: u8,
    s2: u8,
    h1: u64,
    b1: u64,
    h2: u64,
    b2: u64,
    c1: HpaSpanClass,
    c2: HpaSpanClass,
)
    requires
        t.inv(),
        t.entries@.len() == 0,
        s1 != s2,
        entry_valid(HpaSpanRec { slot: s1, class: c1, hpa: h1, bytes: b1 }),
        entry_valid(HpaSpanRec { slot: s2, class: c2, hpa: h2, bytes: b2 }),
        spec_overlap(h1, b1, h2, b2),
        !both_shared(c1, c2),
{
    let r1 = t.register(s1, h1, b1, c1);
    assert(r1 == Ok(()));
    let ghost mid = t.entries@;
    let r2 = t.register(s2, h2, b2, c2);
    assert(r2 == Err(HpaSpanError::Overlap));
    assert(t.entries@ == mid);
    assert(t.inv());
}

pub fn theorem_span_shared_ro_allows_overlap(
    mut t: SpanTable,
    s1: u8,
    s2: u8,
    h1: u64,
    b1: u64,
    h2: u64,
    b2: u64,
)
    requires
        t.inv(),
        t.entries@.len() == 0,
        s1 != s2,
        entry_valid(HpaSpanRec { slot: s1, class: HpaSpanClass::SharedReadOnly, hpa: h1, bytes: b1 }),
        entry_valid(HpaSpanRec { slot: s2, class: HpaSpanClass::SharedReadOnly, hpa: h2, bytes: b2 }),
        spec_overlap(h1, b1, h2, b2),
{
    let r1 = t.register(s1, h1, b1, HpaSpanClass::SharedReadOnly);
    assert(r1 == Ok(()));
    let r2 = t.register(s2, h2, b2, HpaSpanClass::SharedReadOnly);
    assert(r2 == Ok(()));
    assert(t.inv());
    assert(t.entries@.len() == 2);
}

pub fn theorem_span_same_slot_coalesce(
    mut t: SpanTable,
    slot: u8,
    h1: u64,
    b1: u64,
    h2: u64,
    b2: u64,
    class: HpaSpanClass,
)
    requires
        t.inv(),
        t.entries@.len() == 0,
        entry_valid(HpaSpanRec { slot: slot, class: class, hpa: h1, bytes: b1 }),
        entry_valid(HpaSpanRec { slot: slot, class: class, hpa: h2, bytes: b2 }),
        h2.checked_add(b2).is_some(),
        spec_touches(h1, b1, h2, spec_end(h2, b2)),
{
    let r1 = t.register(slot, h1, b1, class);
    assert(r1 == Ok(()));
    let r2 = t.register(slot, h2, b2, class);
    assert(r2 == Ok(()));
    assert(t.inv());
    assert(t.entries@.len() == 1);
    assert(t.entries@[0].hpa == spec_union(h1, b1, h2, spec_end(h2, b2)).0);
    assert(t.entries@[0].bytes == spec_union(h1, b1, h2, spec_end(h2, b2)).1);
}

pub fn theorem_span_unregister_preserves_others(mut t: SpanTable, slot: u8, other: u8)
    requires
        t.inv(),
        slot != other,
{
    let ghost before = t.entries@;
    t.unregister(slot);
    assert(t.inv());
    assert(t.entries@ == kept(before, slot));
    assert forall|i: int| 0 <= i < t.entries@.len() implies t.entries@[i].slot != slot by {
        lemma_kept_elem(before, before.len() as int, slot, i);
    };
    assert forall|i: int| 0 <= i < before.len() && before[i].slot == other implies exists|j: int| 0 <= j < t.entries@.len() && t.entries@[j] == before[i] by {
        lemma_other_survives(before, before.len() as int, slot, other, i);
    };
}

} // verus!
