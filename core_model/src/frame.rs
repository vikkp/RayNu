//! Refines `memory/frame_allocator.rs` for one bitmap word (`capacity <= 64`).
//!
//! The live allocator stores the same bits in `ceil(capacity/64)` qwords.
//! `allocated_count` equals `card(bits, capacity)`, the number of set bits.
//! `scan_hint` in the live code only picks which free frame is returned
//! first. These postconditions are about the allocated set.

use vstd::prelude::*;

verus! {

pub struct PhysFrame(pub u64);

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum AllocError {
    Oom,
    InvalidFrame,
    DoubleFree,
    Bootstrap,
}

pub struct FrameAllocator {
    pub base_frame: u64,
    pub capacity: u64,
    pub bits: [bool; 64],
    pub allocated_count: u64,
}

pub open spec fn card(bits: [bool; 64], n: int) -> int
    decreases n,
{
    if n <= 0 {
        0
    } else {
        card(bits, n - 1) + (if bits[n - 1] { 1int } else { 0int })
    }
}

pub proof fn lemma_card_le(bits: [bool; 64], n: int)
    requires
        0 <= n <= 64,
    ensures
        card(bits, n) <= n,
    decreases n,
{
    if n > 0 {
        lemma_card_le(bits, n - 1);
    }
}

pub proof fn lemma_card_zero(bits: [bool; 64], n: int)
    requires
        0 <= n <= 64,
        forall|i: int| 0 <= i < n ==> !bits[i],
    ensures
        card(bits, n) == 0,
    decreases n,
{
    if n > 0 {
        lemma_card_zero(bits, n - 1);
    }
}

pub proof fn lemma_card_eq(b1: [bool; 64], b2: [bool; 64], n: int)
    requires
        0 <= n <= 64,
        forall|j: int| 0 <= j < n ==> b1[j] == b2[j],
    ensures
        card(b1, n) == card(b2, n),
    decreases n,
{
    if n > 0 {
        lemma_card_eq(b1, b2, n - 1);
    }
}

pub proof fn lemma_card_set(b1: [bool; 64], b2: [bool; 64], n: int, i: int)
    requires
        0 <= i < n <= 64,
        !b1[i],
        b2[i],
        forall|j: int| 0 <= j < n && j != i ==> b1[j] == b2[j],
    ensures
        card(b2, n) == card(b1, n) + 1,
    decreases n,
{
    if i < n - 1 {
        lemma_card_set(b1, b2, n - 1, i);
    } else {
        lemma_card_eq(b1, b2, n - 1);
    }
}

pub proof fn lemma_card_nonneg(bits: [bool; 64], n: int)
    requires
        0 <= n <= 64,
    ensures
        card(bits, n) >= 0,
    decreases n,
{
    if n > 0 {
        lemma_card_nonneg(bits, n - 1);
    }
}

pub proof fn lemma_card_ge_one(bits: [bool; 64], n: int, i: int)
    requires
        0 <= i < n <= 64,
        bits[i],
    ensures
        card(bits, n) >= 1,
    decreases n - i,
{
    if i + 1 < n {
        lemma_card_ge_one(bits, n - 1, i);
        assert(card(bits, n) >= card(bits, n - 1));
    } else {
        lemma_card_nonneg(bits, n - 1);
        assert(bits[n - 1]);
        assert(card(bits, n) == card(bits, n - 1) + 1);
    }
    assert(card(bits, n) >= 1);
}

pub proof fn lemma_card_all_set(bits: [bool; 64], n: int)
    requires
        0 <= n <= 64,
        forall|k: int| 0 <= k < n ==> bits[k],
    ensures
        card(bits, n) == n,
    decreases n,
{
    if n > 0 {
        lemma_card_all_set(bits, n - 1);
    }
}

pub proof fn lemma_card_clear(b1: [bool; 64], b2: [bool; 64], n: int, i: int)
    requires
        0 <= i < n <= 64,
        b1[i],
        !b2[i],
        forall|j: int| 0 <= j < n && j != i ==> b1[j] == b2[j],
    ensures
        card(b2, n) == card(b1, n) - 1,
    decreases n,
{
    if i < n - 1 {
        lemma_card_clear(b1, b2, n - 1, i);
    } else {
        lemma_card_eq(b1, b2, n - 1);
    }
}

impl FrameAllocator {
    pub closed spec fn inv(&self) -> bool {
        &&& 0 < self.capacity <= 64
        &&& self.base_frame <= 0xffff_ffff_ffff_ffc0
        &&& self.allocated_count as int == card(self.bits, self.capacity as int)
        &&& (forall|i: int| self.capacity as int <= i < 64 ==> !self.bits[i])
    }

    pub fn new(base_phys: u64, capacity: u64) -> (r: Result<Self, AllocError>)
        ensures
            match r {
                Ok(a) => a.inv() && a.allocated_count == 0 && a.base_frame == base_phys >> 12
                    && a.capacity == capacity,
                Err(AllocError::Bootstrap) => capacity == 0 || capacity > 64 || (base_phys & 0xfff)
                    != 0 || (base_phys >> 12) > 0xffff_ffff_ffff_ffc0,
                Err(_) => false,
            },
    {
        if capacity == 0 || capacity > 64 || (base_phys & 0xfff) != 0 {
            return Err(AllocError::Bootstrap);
        }
        let base = base_phys >> 12;
        if base > 0xffff_ffff_ffff_ffc0 {
            return Err(AllocError::Bootstrap);
        }
        let bits = [false; 64];
        proof {
            lemma_card_zero(bits, capacity as int);
        }
        Ok(FrameAllocator {
            base_frame: base,
            capacity,
            bits,
            allocated_count: 0,
        })
    }

    pub fn allocated_count(&self) -> (n: u64)
        ensures
            n == self.allocated_count,
    {
        self.allocated_count
    }

    fn index_of(&self, frame: u64) -> (r: Option<u64>)
        requires
            self.capacity <= 64,
        ensures
            match r {
                Some(i) => i < self.capacity && frame == self.base_frame + i,
                None => frame < self.base_frame || frame - self.base_frame >= self.capacity,
            },
    {
        if frame >= self.base_frame {
            let delta = frame - self.base_frame;
            if delta < self.capacity {
                Some(delta)
            } else {
                None
            }
        } else {
            None
        }
    }

    fn take(&mut self, i: u64)
        requires
            old(self).inv(),
            i < old(self).capacity,
            !old(self).bits[i as int],
        ensures
            final(self).inv(),
            final(self).base_frame == old(self).base_frame,
            final(self).capacity == old(self).capacity,
            final(self).bits[i as int],
            final(self).allocated_count == old(self).allocated_count + 1,
            forall|j: int|
                0 <= j < 64 && j != i as int ==> final(self).bits[j] == old(self).bits[j],
    {
        let prev = self.bits;
        self.bits[i as usize] = true;
        assert forall|j: int| 0 <= j < self.capacity as int && j != i as int implies self.bits[j]
            == prev[j] by {
        }
        proof {
            lemma_card_set(prev, self.bits, self.capacity as int, i as int);
            lemma_card_le(prev, self.capacity as int);
        }
        assert(self.allocated_count <= 64);
        self.allocated_count = self.allocated_count + 1;
    }

    fn find_free(&self, i: u64) -> (r: Option<u64>)
        requires
            self.inv(),
            i <= self.capacity,
        ensures
            match r {
                Some(k) => i <= k < self.capacity && !self.bits[k as int],
                None => forall|k: int|
                    #![auto]
                    i as int <= k < self.capacity as int ==> self.bits[k],
            },
        decreases self.capacity - i,
    {
        if i == self.capacity {
            None
        } else if !self.bits[i as usize] {
            Some(i)
        } else {
            let rest = self.find_free(i + 1);
            rest
        }
    }

    pub fn allocate_frame(&mut self) -> (r: Option<PhysFrame>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).base_frame == old(self).base_frame,
            final(self).capacity == old(self).capacity,
            old(self).allocated_count < old(self).capacity ==> r matches Some(_),
            match r {
                Some(PhysFrame(frame)) => {
                    let i = (frame - final(self).base_frame) as int;
                    &&& !old(self).bits[i]
                    &&& final(self).bits[i]
                    &&& final(self).allocated_count == old(self).allocated_count + 1
                    &&& frame == final(self).base_frame + (i as u64)
                    &&& forall|k: int|
                        #![auto]
                        0 <= k < 64 && k != i ==> final(self).bits[k] == old(self).bits[k]
                },
                None => final(self).allocated_count == old(self).allocated_count && final(self).bits
                    == old(self).bits,
            },
    {
        if self.allocated_count >= self.capacity {
            return None;
        }
        match self.find_free(0) {
            None => {
                assert forall|k: int| 0 <= k < self.capacity as int implies self.bits[k] by {
                }
                proof {
                    lemma_card_all_set(self.bits, self.capacity as int);
                }
                assert(self.allocated_count as int == self.capacity as int);
                assert(false);
                None
            },
            Some(i) => {
                self.take(i);
                assert(self.base_frame <= 0xffff_ffff_ffff_ffc0);
                assert(i < 64);
                Some(PhysFrame(self.base_frame + i))
            },
        }
    }

    fn run_free(&self, start: u64, n: u64) -> (ok: bool)
        requires
            self.capacity <= 64,
            start + n <= self.capacity,
        ensures
            ok == (forall|j: int| start as int <= j < start as int + n as int ==> !self.bits[j]),
        decreases n,
    {
        if n == 0 {
            true
        } else if self.bits[start as usize] {
            false
        } else {
            self.run_free(start + 1, (n - 1) as u64)
        }
    }

    fn find_run(&self, n: u64, align: u64, start: u64) -> (r: Option<u64>)
        requires
            self.inv(),
            0 < n <= self.capacity,
            align > 0,
            start <= self.capacity,
        ensures
            match r {
                Some(s) => s + n <= self.capacity && ((self.base_frame + s) as u64 & (align - 1) as u64)
                    == 0
                    && (forall|j: int|
                    s as int <= j < s as int + n as int ==> !self.bits[j]),
                None => true,
            },
        decreases self.capacity - start,
    {
        if start > self.capacity - n {
            None
        } else {
            assert(self.base_frame <= 0xffff_ffff_ffff_ffc0);
            assert(start < 64);
            let abs = self.base_frame + start;
            if (abs & (align - 1)) != 0 || !self.run_free(start, n) {
                self.find_run(n, align, start + 1)
            } else {
                Some(start)
            }
        }
    }

    fn mark_run(&mut self, start: u64, n: u64, j: u64)
        requires
            old(self).inv(),
            j <= n,
            start + n <= old(self).capacity,
            forall|k: int|
                start as int + j as int <= k < start as int + n as int ==> !old(self).bits[k],
            forall|k: int|
                start as int <= k < start as int + j as int ==> old(self).bits[k],
        ensures
            final(self).inv(),
            final(self).base_frame == old(self).base_frame,
            final(self).capacity == old(self).capacity,
            final(self).allocated_count == old(self).allocated_count + (n - j),
            forall|k: int|
                start as int <= k < start as int + n as int ==> final(self).bits[k],
            forall|k: int|
                #![auto]
                0 <= k < 64 && (k < start as int || k >= start as int + n as int)
                    ==> final(self).bits[k] == old(self).bits[k],
        decreases n - j,
    {
        if j == n {
            return;
        }
        let i = start + j;
        self.take(i);
        self.mark_run(start, n, j + 1);
    }

    pub fn allocate_contiguous(&mut self, n: u64) -> (r: Option<PhysFrame>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).base_frame == old(self).base_frame,
            final(self).capacity == old(self).capacity,
            match r {
                None => final(self).bits == old(self).bits && final(self).allocated_count
                    == old(self).allocated_count,
                Some(PhysFrame(f)) => {
                    let s = (f - final(self).base_frame) as int;
                    &&& n > 0
                    &&& (1u64 & (1u64 - 1) as u64) == 0
                    &&& (f & (1u64 - 1) as u64) == 0
                    &&& 0 <= s && s + (n as int) <= final(self).capacity as int
                    &&& forall|k: int|
                        #![auto]
                        s <= k < s + (n as int) ==> !old(self).bits[k] && final(self).bits[k]
                    &&& forall|k: int|
                        #![auto]
                        0 <= k < 64 && (k < s || k >= s + (n as int)) ==> final(self).bits[k]
                            == old(self).bits[k]
                    &&& final(self).allocated_count == old(self).allocated_count + n
                },
            },
    {
        self.allocate_contiguous_aligned(n, 1)
    }

    pub fn allocate_contiguous_aligned(&mut self, n: u64, align_pages: u64) -> (r: Option<PhysFrame>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).base_frame == old(self).base_frame,
            final(self).capacity == old(self).capacity,
            match r {
                None => final(self).bits == old(self).bits && final(self).allocated_count
                    == old(self).allocated_count,
                Some(PhysFrame(f)) => {
                    let s = (f - final(self).base_frame) as int;
                    &&& n > 0
                    &&& align_pages > 0
                    &&& (align_pages & (align_pages - 1) as u64) == 0
                    &&& (f & (align_pages - 1) as u64) == 0
                    &&& 0 <= s && s + (n as int) <= final(self).capacity as int
                    &&& forall|k: int|
                        #![auto]
                        s <= k < s + (n as int) ==> !old(self).bits[k] && final(self).bits[k]
                    &&& forall|k: int|
                        #![auto]
                        0 <= k < 64 && (k < s || k >= s + (n as int)) ==> final(self).bits[k]
                            == old(self).bits[k]
                    &&& final(self).allocated_count == old(self).allocated_count + n
                },
            },
    {
        if n == 0 || align_pages == 0 || (align_pages & (align_pages - 1)) != 0 {
            return None;
        }
        if n > self.capacity || self.allocated_count > self.capacity - n {
            return None;
        }
        match self.find_run(n, align_pages, 0) {
            None => None,
            Some(start) => {
                self.mark_run(start, n, 0);
                Some(PhysFrame(self.base_frame + start))
            },
        }
    }

    pub fn free_frame(&mut self, frame: PhysFrame) -> (r: Result<(), AllocError>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).base_frame == old(self).base_frame,
            final(self).capacity == old(self).capacity,
            match r {
                Err(AllocError::InvalidFrame) => final(self).allocated_count
                    == old(self).allocated_count && final(self).bits == old(self).bits,
                Err(AllocError::DoubleFree) => {
                    let PhysFrame(f) = frame;
                    let i = (f - old(self).base_frame) as int;
                    !old(self).bits[i] && final(self).allocated_count == old(self).allocated_count
                        && final(self).bits == old(self).bits
                },
                Ok(()) => {
                    let PhysFrame(f) = frame;
                    let i = (f - old(self).base_frame) as int;
                    &&& old(self).bits[i]
                    &&& !final(self).bits[i]
                    &&& final(self).allocated_count == old(self).allocated_count - 1
                    &&& forall|k: int|
                        #![auto]
                        0 <= k < 64 && k != i ==> final(self).bits[k] == old(self).bits[k]
                },
                Err(_) => false,
            },
            ({
                let PhysFrame(f) = frame;
                f >= old(self).base_frame && f - old(self).base_frame < old(self).capacity
                    && !old(self).bits[(f - old(self).base_frame) as int]
            }) ==> r == Err(AllocError::DoubleFree) && final(self).bits == old(self).bits
                && final(self).allocated_count == old(self).allocated_count,
    {
        let PhysFrame(f) = frame;
        let Some(i) = self.index_of(f) else {
            return Err(AllocError::InvalidFrame);
        };
        if !self.bits[i as usize] {
            return Err(AllocError::DoubleFree);
        }
        proof {
            lemma_card_ge_one(self.bits, self.capacity as int, i as int);
        }
        assert(self.allocated_count >= 1);
        let prev = self.bits;
        self.bits[i as usize] = false;
        proof {
            lemma_card_clear(prev, self.bits, self.capacity as int, i as int);
        }
        self.allocated_count = self.allocated_count - 1;
        Ok(())
    }
}

pub fn theorem_alloc_count_eq_bitmap(a: FrameAllocator)
    requires
        a.inv(),
{
    assert(a.allocated_count as int == card(a.bits, a.capacity as int));
}

pub fn theorem_alloc_no_double_alloc(mut a: FrameAllocator)
    requires
        a.inv(),
        a.allocated_count < a.capacity,
{
    let before = a.bits;
    let r = a.allocate_frame();
    assert(r matches Some(_));
    match r {
        Some(PhysFrame(frame)) => {
            assert(!before[(frame - a.base_frame) as int]);
            assert(a.bits[(frame - a.base_frame) as int]);
        },
        None => {
            assert(false);
        },
    }
}

pub fn theorem_alloc_double_free(mut a: FrameAllocator, frame: PhysFrame)
    requires
        a.inv(),
        ({
            let PhysFrame(f) = frame;
            f >= a.base_frame && f - a.base_frame < a.capacity && !a.bits[(f - a.base_frame) as int]
        }),
{
    let before_bits = a.bits;
    let before_count = a.allocated_count;
    let r = a.free_frame(frame);
    assert(r == Err(AllocError::DoubleFree));
    assert(a.bits == before_bits);
    assert(a.allocated_count == before_count);
}

pub fn theorem_alloc_aligned_run(mut a: FrameAllocator, n: u64, align_pages: u64)
    requires
        a.inv(),
{
    let before = a.allocated_count;
    let before_bits = a.bits;
    let base = a.base_frame;
    let cap = a.capacity;
    match a.allocate_contiguous_aligned(n, align_pages) {
        Some(PhysFrame(f)) => {
            assert(n > 0);
            assert(align_pages > 0 && (align_pages & (align_pages - 1) as u64) == 0);
            assert((f & (align_pages - 1) as u64) == 0);
            assert(0 <= (f - base) as int && (f - base) as int + (n as int) <= cap as int);
            assert forall|k: int|
                (f - base) as int <= k < (f - base) as int + (n as int) implies !before_bits[k]
                    && a.bits[k] by {
            }
            assert(a.allocated_count == before + n);
        },
        None => {
            assert(a.bits == before_bits);
            assert(a.allocated_count == before);
        },
    }
}

} // verus!
