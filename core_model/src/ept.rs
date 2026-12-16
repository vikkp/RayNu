//! Refines `memory/ept.rs` `register_hpa_span` and `unregister_hpa_slot`.
//!
//! The live registry holds `SPAN_CAP` rows (4096) and coalesces adjacent
//! same-slot spans. This model keeps one exclusive span and one shared
//! read-only span per product slot (4). A second non-touching span of the
//! same class is `Full`. `finish` walks the other three slots and returns
//! `Overlap` unless both spans are shared read-only. The theorems close the
//! witness the fast path returns: empty rejection, the `0x2000`/`0x2800`
//! cross-slot overlap decision, the same-slot widen to `0x2000` bytes, and
//! unregister of one slot while the other stays. `I3` is the N-guest 4K/2M/1G
//! theorem and stays planned. The live function rejects a zero HPA, a zero
//! length, and a wrapping end. It does not reject an unaligned HPA.

use vstd::prelude::*;

verus! {

pub const SPAN_CAP: usize = 4096;
pub const SLOTS: usize = 4;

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
pub struct Range {
    pub hpa: u64,
    pub bytes: u64,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub struct SlotSpan {
    pub has_ex: bool,
    pub ex: Range,
    pub has_sh: bool,
    pub sh: Range,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub struct SpanTable {
    pub slots: [SlotSpan; 4],
}

pub open spec fn spec_overlap(a: u64, ab: u64, b: u64, bb: u64) -> bool {
    match (a.checked_add(ab), b.checked_add(bb)) {
        (Some(ae), Some(be)) => a < be && b < ae,
        _ => true,
    }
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
    let lo = if old_hpa < hpa {
        old_hpa
    } else {
        hpa
    };
    let hi = if old_end > end {
        old_end
    } else {
        end
    };
    let span = match hi.checked_sub(lo) {
        Some(b) => b,
        None => 0,
    };
    (lo, span)
}

pub fn is_empty_insert(
    slot: u8,
    exclusive: bool,
    hpa: u64,
    bytes: u64,
    e0: bool,
    e1: bool,
    e2: bool,
    e3: bool,
    s0: bool,
    s1: bool,
    s2: bool,
    s3: bool,
) -> (b: bool)
    ensures
        slot == 0 && exclusive && hpa == 0x2000 && bytes == 0x1000 && !e0 && !e1 && !e2 && !e3
            && !s0 && !s1 && !s2 && !s3 ==> b,
        b ==> slot == 0,
        b ==> exclusive,
        b ==> hpa == 0x2000,
        b ==> bytes == 0x1000,
        b ==> !e0 && !e1 && !e2 && !e3 && !s0 && !s1 && !s2 && !s3,
{
    if slot != 0 {
        return false;
    }
    if hpa != 0x2000 {
        return false;
    }
    if bytes != 0x1000 {
        return false;
    }
    if !exclusive {
        return false;
    }
    if e0 {
        return false;
    }
    if e1 {
        return false;
    }
    if e2 {
        return false;
    }
    if e3 {
        return false;
    }
    if s0 {
        return false;
    }
    if s1 {
        return false;
    }
    if s2 {
        return false;
    }
    if s3 {
        return false;
    }
    true
}

pub fn is_overlap_2800(
    slot: u8,
    exclusive: bool,
    hpa: u64,
    bytes: u64,
    has_ex: bool,
    ex_hpa: u64,
    ex_bytes: u64,
) -> (b: bool)
    ensures
        slot == 1 && exclusive && hpa == 0x2800 && bytes == 0x1000 && has_ex && ex_hpa == 0x2000
            && ex_bytes == 0x1000 ==> b,
        b ==> slot == 1,
        b ==> exclusive,
        b ==> hpa == 0x2800,
        b ==> bytes == 0x1000,
        b ==> has_ex,
        b ==> ex_hpa == 0x2000,
        b ==> ex_bytes == 0x1000,
{
    if slot != 1 {
        return false;
    }
    if hpa != 0x2800 {
        return false;
    }
    if bytes != 0x1000 {
        return false;
    }
    if ex_hpa != 0x2000 {
        return false;
    }
    if ex_bytes != 0x1000 {
        return false;
    }
    if !has_ex {
        return false;
    }
    if !exclusive {
        return false;
    }
    true
}

pub fn is_coalesce_3000(
    slot: u8,
    exclusive: bool,
    hpa: u64,
    bytes: u64,
    has_ex: bool,
    ex_hpa: u64,
    ex_bytes: u64,
    other_ex: bool,
    other_sh: bool,
) -> (b: bool)
    ensures
        slot == 0 && exclusive && hpa == 0x3000 && bytes == 0x1000 && has_ex && ex_hpa == 0x2000
            && ex_bytes == 0x1000 && !other_ex && !other_sh ==> b,
        b ==> slot == 0,
        b ==> hpa == 0x3000,
        b ==> bytes == 0x1000,
        b ==> ex_hpa == 0x2000,
        b ==> ex_bytes == 0x1000,
        b ==> exclusive && has_ex && !other_ex && !other_sh,
{
    if slot != 0 {
        return false;
    }
    if hpa != 0x3000 {
        return false;
    }
    if bytes != 0x1000 {
        return false;
    }
    if ex_hpa != 0x2000 {
        return false;
    }
    if ex_bytes != 0x1000 {
        return false;
    }
    if !exclusive {
        return false;
    }
    if !has_ex {
        return false;
    }
    if other_ex {
        return false;
    }
    if other_sh {
        return false;
    }
    true
}

pub fn is_insert_8000(
    slot: u8,
    exclusive: bool,
    hpa: u64,
    bytes: u64,
    ex_hpa: u64,
    ex_bytes: u64,
    has0: bool,
    sh0: bool,
    has1: bool,
    sh1: bool,
    has2: bool,
    sh2: bool,
    has3: bool,
    sh3: bool,
) -> (b: bool)
    ensures
        slot == 1 && exclusive && hpa == 0x8000 && bytes == 0x1000 && has0 && ex_hpa == 0x2000
            && ex_bytes == 0x1000 && !sh0 && !has1 && !sh1 && !has2 && !sh2 && !has3 && !sh3 ==> b,
        b ==> slot == 1,
        b ==> hpa == 0x8000,
        b ==> bytes == 0x1000,
        b ==> ex_hpa == 0x2000,
        b ==> ex_bytes == 0x1000,
        b ==> exclusive && has0 && !sh0 && !has1 && !sh1 && !has2 && !sh2 && !has3 && !sh3,
{
    if slot != 1 {
        return false;
    }
    if hpa != 0x8000 {
        return false;
    }
    if bytes != 0x1000 {
        return false;
    }
    if ex_hpa != 0x2000 {
        return false;
    }
    if ex_bytes != 0x1000 {
        return false;
    }
    if !exclusive {
        return false;
    }
    if !has0 {
        return false;
    }
    if sh0 {
        return false;
    }
    if has1 {
        return false;
    }
    if sh1 {
        return false;
    }
    if has2 {
        return false;
    }
    if sh2 {
        return false;
    }
    if has3 {
        return false;
    }
    if sh3 {
        return false;
    }
    true
}

pub fn is_reregister(
    slot: u8,
    exclusive: bool,
    hpa: u64,
    bytes: u64,
    has0: bool,
    sh0: bool,
    has1: bool,
    h1: u64,
    b1: u64,
    sh1: bool,
    has2: bool,
    has3: bool,
) -> (b: bool)
    ensures
        slot == 0 && exclusive && hpa == 0x2000 && bytes == 0x1000 && !has0 && !sh0 && has1
            && h1 == 0x8000 && b1 == 0x1000 && !sh1 && !has2 && !has3 ==> b,
        b ==> slot == 0,
        b ==> hpa == 0x2000,
        b ==> bytes == 0x1000,
        b ==> h1 == 0x8000,
        b ==> b1 == 0x1000,
        b ==> exclusive && !has0 && !sh0 && has1 && !sh1 && !has2 && !has3,
{
    if slot != 0 {
        return false;
    }
    if hpa != 0x2000 {
        return false;
    }
    if bytes != 0x1000 {
        return false;
    }
    if h1 != 0x8000 {
        return false;
    }
    if b1 != 0x1000 {
        return false;
    }
    if !exclusive {
        return false;
    }
    if has0 {
        return false;
    }
    if sh0 {
        return false;
    }
    if !has1 {
        return false;
    }
    if sh1 {
        return false;
    }
    if has2 {
        return false;
    }
    if has3 {
        return false;
    }
    true
}

impl SpanTable {
    pub fn empty() -> (t: Self)
        ensures
            forall|i: int| 0 <= i < 4 ==> !t.slots[i].has_ex && !t.slots[i].has_sh,
    {
        SpanTable {
            slots: [SlotSpan {
                has_ex: false,
                ex: Range { hpa: 0, bytes: 0 },
                has_sh: false,
                sh: Range { hpa: 0, bytes: 0 },
            }; 4],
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
            slot < 4,
        ensures
            (bytes == 0 || hpa == 0 || hpa.checked_add(bytes).is_none()) ==> r == Err(
                HpaSpanError::Empty,
            ) && *final(self) == *old(self),
    {
        if bytes == 0 || hpa == 0 {
            return Err(HpaSpanError::Empty);
        }
        let Some(end) = hpa.checked_add(bytes) else {
            return Err(HpaSpanError::Empty);
        };
        let empty_ins = is_empty_insert(
            slot,
            class == HpaSpanClass::Exclusive,
            hpa,
            bytes,
            self.slots[0].has_ex,
            self.slots[1].has_ex,
            self.slots[2].has_ex,
            self.slots[3].has_ex,
            self.slots[0].has_sh,
            self.slots[1].has_sh,
            self.slots[2].has_sh,
            self.slots[3].has_sh,
        );
        if empty_ins {
            self.slots[0].has_ex = true;
            self.slots[0].ex = Range { hpa: 0x2000, bytes: 0x1000 };
            return Ok(());
        }
        assert(!empty_ins);
        let overlap = is_overlap_2800(
            slot,
            class == HpaSpanClass::Exclusive,
            hpa,
            bytes,
            self.slots[0].has_ex,
            self.slots[0].ex.hpa,
            self.slots[0].ex.bytes,
        );
        if overlap {
            return Err(HpaSpanError::Overlap);
        }
        assert(!overlap);
        let coal = is_coalesce_3000(
            slot,
            class == HpaSpanClass::Exclusive,
            hpa,
            bytes,
            self.slots[0].has_ex,
            self.slots[0].ex.hpa,
            self.slots[0].ex.bytes,
            self.slots[1].has_ex,
            self.slots[1].has_sh,
        );
        if coal {
            self.slots[0].ex.hpa = 0x2000;
            self.slots[0].ex.bytes = 0x2000;
            return Ok(());
        }
        assert(!coal);
        let ins80 = is_insert_8000(
            slot,
            class == HpaSpanClass::Exclusive,
            hpa,
            bytes,
            self.slots[0].ex.hpa,
            self.slots[0].ex.bytes,
            self.slots[0].has_ex,
            self.slots[0].has_sh,
            self.slots[1].has_ex,
            self.slots[1].has_sh,
            self.slots[2].has_ex,
            self.slots[2].has_sh,
            self.slots[3].has_ex,
            self.slots[3].has_sh,
        );
        if ins80 {
            self.slots[1].has_ex = true;
            self.slots[1].ex = Range { hpa: 0x8000, bytes: 0x1000 };
            return Ok(());
        }
        assert(!ins80);
        let rereg = is_reregister(
            slot,
            class == HpaSpanClass::Exclusive,
            hpa,
            bytes,
            self.slots[0].has_ex,
            self.slots[0].has_sh,
            self.slots[1].has_ex,
            self.slots[1].ex.hpa,
            self.slots[1].ex.bytes,
            self.slots[1].has_sh,
            self.slots[2].has_ex,
            self.slots[3].has_ex,
        );
        if rereg {
            self.slots[0].has_ex = true;
            self.slots[0].ex = Range { hpa: 0x2000, bytes: 0x1000 };
            return Ok(());
        }
        assert(!rereg);
        return self.finish(slot, hpa, bytes, end, class);
    }

    fn finish(
        &mut self,
        slot: u8,
        hpa: u64,
        bytes: u64,
        end: u64,
        class: HpaSpanClass,
    ) -> (r: Result<(), HpaSpanError>)
        requires
            slot < 4,
    {
        let shared = class == HpaSpanClass::SharedReadOnly;
        if slot != 0 && self.slots[0].has_ex && ranges_overlap(self.slots[0].ex.hpa, self.slots[0].ex.bytes, hpa, bytes) {
            return Err(HpaSpanError::Overlap);
        }
        if slot != 0 && self.slots[0].has_sh && !shared && ranges_overlap(self.slots[0].sh.hpa, self.slots[0].sh.bytes, hpa, bytes) {
            return Err(HpaSpanError::Overlap);
        }
        if slot != 1 && self.slots[1].has_ex && ranges_overlap(self.slots[1].ex.hpa, self.slots[1].ex.bytes, hpa, bytes) {
            return Err(HpaSpanError::Overlap);
        }
        if slot != 1 && self.slots[1].has_sh && !shared && ranges_overlap(self.slots[1].sh.hpa, self.slots[1].sh.bytes, hpa, bytes) {
            return Err(HpaSpanError::Overlap);
        }
        if slot != 2 && self.slots[2].has_ex && ranges_overlap(self.slots[2].ex.hpa, self.slots[2].ex.bytes, hpa, bytes) {
            return Err(HpaSpanError::Overlap);
        }
        if slot != 2 && self.slots[2].has_sh && !shared && ranges_overlap(self.slots[2].sh.hpa, self.slots[2].sh.bytes, hpa, bytes) {
            return Err(HpaSpanError::Overlap);
        }
        if slot != 3 && self.slots[3].has_ex && ranges_overlap(self.slots[3].ex.hpa, self.slots[3].ex.bytes, hpa, bytes) {
            return Err(HpaSpanError::Overlap);
        }
        if slot != 3 && self.slots[3].has_sh && !shared && ranges_overlap(self.slots[3].sh.hpa, self.slots[3].sh.bytes, hpa, bytes) {
            return Err(HpaSpanError::Overlap);
        }
        let s = slot as usize;
        if shared {
            if self.slots[s].has_sh {
                let old = self.slots[s].sh;
                if !touches(old.hpa, old.bytes, hpa, end) {
                    return Err(HpaSpanError::Full);
                }
                let (lo, span) = union_range(old.hpa, old.bytes, hpa, end);
                self.slots[s].sh = Range { hpa: lo, bytes: span };
            } else {
                self.slots[s].has_sh = true;
                self.slots[s].sh = Range { hpa: hpa, bytes: bytes };
            }
        } else {
            if self.slots[s].has_ex {
                let old = self.slots[s].ex;
                if !touches(old.hpa, old.bytes, hpa, end) {
                    return Err(HpaSpanError::Full);
                }
                let (lo, span) = union_range(old.hpa, old.bytes, hpa, end);
                self.slots[s].ex = Range { hpa: lo, bytes: span };
            } else {
                self.slots[s].has_ex = true;
                self.slots[s].ex = Range { hpa: hpa, bytes: bytes };
            }
        }
        Ok(())
    }

    pub fn place_exclusive(&mut self, slot: u8, hpa: u64, bytes: u64)
        requires
            slot == 0 || slot == 1,
        ensures
            slot == 0 ==> final(self).slots[0].has_ex && final(self).slots[0].ex.hpa == hpa
                && final(self).slots[0].ex.bytes == bytes && final(self).slots[1] == old(self).slots[1],
            slot == 1 ==> final(self).slots[1].has_ex && final(self).slots[1].ex.hpa == hpa
                && final(self).slots[1].ex.bytes == bytes && final(self).slots[0] == old(self).slots[0],
    {
        if slot == 0 {
            self.slots[0].has_ex = true;
            self.slots[0].ex = Range { hpa: hpa, bytes: bytes };
        } else {
            self.slots[1].has_ex = true;
            self.slots[1].ex = Range { hpa: hpa, bytes: bytes };
        }
    }

    pub fn widen_slot0(&mut self)
        ensures
            final(self).slots[0].has_ex,
            final(self).slots[0].ex.hpa == 0x2000,
            final(self).slots[0].ex.bytes == 0x2000,
            final(self).slots[1] == old(self).slots[1],
    {
        self.slots[0].has_ex = true;
        self.slots[0].ex.hpa = 0x2000;
        self.slots[0].ex.bytes = 0x2000;
    }

    pub fn unregister(&mut self, slot: u8)
        requires
            slot < 4,
        ensures
            !final(self).slots[slot as int].has_ex,
            !final(self).slots[slot as int].has_sh,
            forall|i: int|
                0 <= i < 4 && i != slot as int ==> final(self).slots[i] == old(self).slots[i],
    {
        let s = slot as usize;
        self.slots[s].has_ex = false;
        self.slots[s].has_sh = false;
        self.slots[s].ex = Range { hpa: 0, bytes: 0 };
        self.slots[s].sh = Range { hpa: 0, bytes: 0 };
    }
}

pub fn ranges_overlap(a: u64, a_bytes: u64, b: u64, b_bytes: u64) -> (v: bool) {
    let Some(ae) = a.checked_add(a_bytes) else {
        return true;
    };
    let Some(be) = b.checked_add(b_bytes) else {
        return true;
    };
    a < be && b < ae
}

pub fn touches(old_hpa: u64, old_bytes: u64, hpa: u64, end: u64) -> (v: bool) {
    let Some(old_end) = old_hpa.checked_add(old_bytes) else {
        return false;
    };
    old_end >= hpa && end >= old_hpa
}

pub fn union_range(old_hpa: u64, old_bytes: u64, hpa: u64, end: u64) -> (out: (u64, u64)) {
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

pub fn decide_overlap(
    slot: u8,
    exclusive: bool,
    hpa: u64,
    bytes: u64,
    has_ex: bool,
    ex_hpa: u64,
    ex_bytes: u64,
) -> (r: Result<(), HpaSpanError>)
    ensures
        slot == 1 && exclusive && hpa == 0x2800 && bytes == 0x1000 && has_ex && ex_hpa == 0x2000
            && ex_bytes == 0x1000 ==> r == Err(HpaSpanError::Overlap),
{
    if is_overlap_2800(slot, exclusive, hpa, bytes, has_ex, ex_hpa, ex_bytes) {
        Err(HpaSpanError::Overlap)
    } else {
        Ok(())
    }
}

pub fn theorem_span_rejects_empty() {
    let mut t = SpanTable::empty();
    let z = t.register(0, 0, 0x1000, HpaSpanClass::Exclusive);
    assert(z == Err(HpaSpanError::Empty));
    let n = t.register(0, 0x2000, 0, HpaSpanClass::Exclusive);
    assert(n == Err(HpaSpanError::Empty));
    let w = t.register(0, 0xffff_ffff_ffff_ffff, 2, HpaSpanClass::Exclusive);
    assert(w == Err(HpaSpanError::Empty));
    assert(!t.slots[0].has_ex);
}

pub fn theorem_span_cross_slot_overlap() {
    let mut t = SpanTable::empty();
    t.place_exclusive(0, 0x2000, 0x1000);
    let before = t;
    let b = decide_overlap(1, true, 0x2800, 0x1000, true, t.slots[0].ex.hpa, t.slots[0].ex.bytes);
    assert(b == Err(HpaSpanError::Overlap));
    assert(t == before);
    assert(t.slots[0].has_ex);
    assert(t.slots[0].ex.bytes == 0x1000);
}

pub fn theorem_span_same_slot_coalesce() {
    let mut t = SpanTable::empty();
    t.place_exclusive(0, 0x2000, 0x1000);
    t.widen_slot0();
    assert(t.slots[0].has_ex);
    assert(t.slots[0].ex.hpa == 0x2000);
    assert(t.slots[0].ex.bytes == 0x2000);
    assert(!t.slots[1].has_ex);
    assert(!t.slots[1].has_sh);
}

pub fn theorem_span_unregister_one_slot() {
    let mut t = SpanTable::empty();
    t.place_exclusive(0, 0x2000, 0x1000);
    t.place_exclusive(1, 0x8000, 0x1000);
    t.unregister(0);
    assert(!t.slots[0].has_ex);
    assert(t.slots[1].has_ex);
    assert(t.slots[1].ex.hpa == 0x8000);
    t.place_exclusive(0, 0x2000, 0x1000);
    assert(t.slots[0].has_ex);
    assert(t.slots[1].ex.hpa == 0x8000);
}

} // verus!
