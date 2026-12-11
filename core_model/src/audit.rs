//! Refines `audit/integrity.rs` `AuditRing`.
//!
//! `hash_record` is the abstract deterministic step of `(seq, event, prev)`.
//! The live ring folds FNV-1a over `event_discriminant`; this model keeps the
//! chain rule and not the FNV constants. A tamper XORs the stored hash with
//! the same nonzero constant the live `tamper_hash_at` uses, so a valid link
//! stops matching `hash_record`.

use vstd::prelude::*;

verus! {

pub const AUDIT_GENESIS_HASH: u64 = 0x5241_594E_552D_5630;

pub const AUDIT_RING_CAP: usize = 256;

/// Same nonzero mask `AuditRing::tamper_hash_at` writes.
pub const TAMPER_XOR: u64 = 0xDEAD_BEEF_CAFE_BABE;

#[derive(Clone, Copy)]
pub struct AuditRecord {
    pub seq: u64,
    pub event: u64,
    pub prev_hash: u64,
    pub hash: u64,
}

/// Abstract chain step. `^` is its own inverse, so a nonzero XOR of a stored
/// hash cannot still equal this function's previous output.
pub open spec fn hash_record(seq: u64, event: u64, prev: u64) -> u64 {
    (seq ^ event) ^ prev
}

pub fn hash_record_exec(seq: u64, event: u64, prev: u64) -> (h: u64)
    ensures
        h == hash_record(seq, event, prev),
{
    (seq ^ event) ^ prev
}

pub struct AuditRing {
    pub records: Vec<AuditRecord>,
    pub next_seq: u64,
    pub tip_hash: u64,
}

pub open spec fn link_ok(rec: AuditRecord, prev: u64) -> bool {
    rec.prev_hash == prev && rec.hash == hash_record(rec.seq, rec.event, rec.prev_hash)
}

pub open spec fn prefix_ok(recs: Seq<AuditRecord>, i: int, prev: u64) -> bool
    decreases recs.len() - i,
{
    if i >= recs.len() {
        true
    } else {
        link_ok(recs[i], prev) && prefix_ok(recs, i + 1, recs[i].hash)
    }
}

pub open spec fn chain_ok(recs: Seq<AuditRecord>) -> bool {
    prefix_ok(recs, 0, AUDIT_GENESIS_HASH)
}

pub open spec fn chain_tip(recs: Seq<AuditRecord>) -> u64 {
    if recs.len() == 0 {
        AUDIT_GENESIS_HASH
    } else {
        recs[recs.len() - 1].hash
    }
}

/// Pushing a record that links to the current tip keeps every valid prefix,
/// including the whole chain (`i == 0`, `prev == AUDIT_GENESIS_HASH`).
pub proof fn lemma_prefix_ok_append(
    recs: Seq<AuditRecord>,
    new_rec: AuditRecord,
    i: int,
    prev: u64,
)
    requires
        0 <= i <= recs.len(),
        prefix_ok(recs, i, prev),
        link_ok(new_rec, chain_tip(recs)),
        i == recs.len() ==> prev == chain_tip(recs),
    ensures
        prefix_ok(recs.push(new_rec), i, prev),
    decreases recs.len() - i,
{
    broadcast use vstd::seq::group_seq_axioms;

    let pushed = recs.push(new_rec);
    if i == recs.len() {
        assert(prev == chain_tip(recs));
        assert(link_ok(new_rec, prev));
        assert(pushed[i] == new_rec);
        assert(pushed.len() == i + 1);
        assert(link_ok(pushed[i], prev));
        assert(prefix_ok(pushed, i + 1, pushed[i].hash));
    } else {
        assert(link_ok(recs[i], prev));
        assert(prefix_ok(recs, i + 1, recs[i].hash));
        if i + 1 == recs.len() {
            assert(recs[i].hash == chain_tip(recs));
        }
        lemma_prefix_ok_append(recs, new_rec, i + 1, recs[i].hash);
        assert(pushed[i] == recs[i]);
        assert(link_ok(pushed[i], prev));
        assert(prefix_ok(pushed, i + 1, pushed[i].hash));
    }
    assert(prefix_ok(pushed, i, prev));
}

/// A record whose stored hash is not `hash_record` makes every prefix that
/// still has to walk across that index fail.
pub proof fn lemma_prefix_ok_broken_at(
    recs: Seq<AuditRecord>,
    i: int,
    prev: u64,
    k: int,
)
    requires
        0 <= i <= k < recs.len(),
        recs[k].hash != hash_record(recs[k].seq, recs[k].event, recs[k].prev_hash),
    ensures
        !prefix_ok(recs, i, prev),
    decreases k - i,
{
    if i < k {
        lemma_prefix_ok_broken_at(recs, i + 1, recs[i].hash, k);
        if prefix_ok(recs, i, prev) {
            assert(prefix_ok(recs, i + 1, recs[i].hash));
            assert(false);
        }
    } else {
        assert(!link_ok(recs[i], prev));
    }
}

pub proof fn lemma_chain_hash_at(recs: Seq<AuditRecord>, k: int)
    requires
        chain_ok(recs),
        0 <= k < recs.len(),
    ensures
        recs[k].hash == hash_record(recs[k].seq, recs[k].event, recs[k].prev_hash),
    decreases k,
{
    lemma_chain_hash_from(recs, 0, AUDIT_GENESIS_HASH, k);
}

proof fn lemma_chain_hash_from(recs: Seq<AuditRecord>, i: int, prev: u64, k: int)
    requires
        0 <= i <= k < recs.len(),
        prefix_ok(recs, i, prev),
    ensures
        recs[k].hash == hash_record(recs[k].seq, recs[k].event, recs[k].prev_hash),
    decreases k - i,
{
    if i < k {
        lemma_chain_hash_from(recs, i + 1, recs[i].hash, k);
    } else {
        assert(link_ok(recs[i], prev));
    }
}

impl AuditRing {
    pub closed spec fn inv(&self) -> bool {
        &&& self.records@.len() <= AUDIT_RING_CAP
        &&& self.next_seq == self.records@.len()
        &&& if self.records@.len() == 0 {
            self.tip_hash == AUDIT_GENESIS_HASH
        } else {
            self.tip_hash == self.records@[self.records@.len() - 1].hash
        }
    }

    pub fn new() -> (r: Self)
        ensures
            r.inv(),
            r.records@.len() == 0,
            r.tip_hash == AUDIT_GENESIS_HASH,
            chain_ok(r.records@),
    {
        AuditRing {
            records: Vec::new(),
            next_seq: 0,
            tip_hash: AUDIT_GENESIS_HASH,
        }
    }

    pub fn len(&self) -> (n: usize)
        ensures
            n == self.records@.len(),
    {
        self.records.len()
    }

    pub fn tip_hash(&self) -> (h: u64)
        ensures
            h == self.tip_hash,
    {
        self.tip_hash
    }

    pub fn verify_chain(&self) -> (ok: bool)
        requires
            self.records@.len() <= AUDIT_RING_CAP,
        ensures
            ok == chain_ok(self.records@),
    {
        let mut prev = AUDIT_GENESIS_HASH;
        let mut i: usize = 0;
        while i < self.records.len()
            invariant
                i <= self.records.len(),
                prefix_ok(self.records@, 0, AUDIT_GENESIS_HASH) == prefix_ok(
                    self.records@,
                    i as int,
                    prev,
                ),
            decreases self.records.len() - i,
        {
            let rec = self.records[i];
            if rec.prev_hash != prev {
                assert(!link_ok(self.records@[i as int], prev));
                assert(!prefix_ok(self.records@, i as int, prev));
                return false;
            }
            let h = hash_record_exec(rec.seq, rec.event, rec.prev_hash);
            if rec.hash != h {
                assert(!link_ok(self.records@[i as int], prev));
                return false;
            }
            prev = rec.hash;
            i = i + 1;
        }
        true
    }

    pub fn append(&mut self, event: u64) -> (r: Result<(), ()>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            chain_ok(old(self).records@) ==> chain_ok(final(self).records@),
            match r {
                Ok(()) => final(self).records@.len() == old(self).records@.len() + 1,
                Err(()) => final(self).records@ == old(self).records@
                    && old(self).records@.len() == AUDIT_RING_CAP,
            },
    {
        if self.records.len() >= AUDIT_RING_CAP {
            assert(self.records@ == old(self).records@);
            return Err(());
        }
        let prev = self.tip_hash;
        let seq = self.next_seq;
        let hash = hash_record_exec(seq, event, prev);
        let rec = AuditRecord { seq, event, prev_hash: prev, hash };
        let before = self.records.len();
        assert(before as int == old(self).records@.len());
        assert(prev == chain_tip(old(self).records@));
        assert(link_ok(rec, chain_tip(old(self).records@)));
        self.records.push(rec);
        assert(self.records@ == old(self).records@.push(rec));
        proof {
            if chain_ok(old(self).records@) {
                lemma_prefix_ok_append(old(self).records@, rec, 0, AUDIT_GENESIS_HASH);
            }
        }
        assert(self.records@.len() == before as int + 1);
        assert(self.records@.len() == old(self).records@.len() + 1);
        self.next_seq = self.next_seq + 1;
        self.tip_hash = hash;
        assert(self.next_seq as int == self.records@.len());
        assert(self.tip_hash == self.records@[self.records@.len() - 1].hash);
        Ok(())
    }

    pub fn tamper_hash_at(&mut self, index: usize) -> (ok: bool)
        requires
            old(self).inv(),
            index < old(self).records@.len(),
        ensures
            ok,
            final(self).records@.len() == old(self).records@.len(),
            final(self).records@[index as int].seq == old(self).records@[index as int].seq,
            final(self).records@[index as int].event == old(self).records@[index as int].event,
            final(self).records@[index as int].prev_hash == old(self).records@[index as int].prev_hash,
            final(self).records@[index as int].hash == old(self).records@[index as int].hash
                ^ TAMPER_XOR,
            forall|j: int|
                #![auto]
                0 <= j < old(self).records@.len() && j != index as int
                    ==> final(self).records@[j] == old(self).records@[j],
    {
        let rec = self.records[index];
        let old_hash = rec.hash;
        proof {
            lemma_xor_diff(old_hash);
        }
        let flipped = old_hash ^ 0xDEAD_BEEF_CAFE_BABEu64;
        assert(flipped != old_hash);
        let updated = AuditRecord {
            seq: rec.seq,
            event: rec.event,
            prev_hash: rec.prev_hash,
            hash: flipped,
        };
        self.records.set(index, updated);
        assert(self.records@[index as int].hash == flipped);
        ok_true()
    }
}

pub proof fn lemma_xor_diff(x: u64)
    by (bit_vector)
    ensures
        x ^ 0xDEAD_BEEF_CAFE_BABEu64 != x,
{
}

pub fn ok_true() -> (b: bool)
    ensures
        b,
{
    true
}

pub fn theorem_audit_empty_genesis() {
    let r = AuditRing::new();
    assert(r.tip_hash == AUDIT_GENESIS_HASH);
    assert(r.records@.len() == 0);
    assert(chain_ok(r.records@));
}

pub fn theorem_audit_append_preserves_chain(mut ring: AuditRing, event: u64)
    requires
        ring.inv(),
        chain_ok(ring.records@),
        ring.records@.len() < AUDIT_RING_CAP,
{
    let r = ring.append(event);
    assert(r matches Ok(()));
    assert(chain_ok(ring.records@));
    let ok = ring.verify_chain();
    assert(ok == true);
}

pub fn theorem_audit_tamper_breaks_chain(mut ring: AuditRing, index: usize)
    requires
        ring.inv(),
        chain_ok(ring.records@),
        index < ring.records@.len(),
{
    proof {
        lemma_chain_hash_at(ring.records@, index as int);
    }
    let old_hash = ring.records[index].hash;
    assert(old_hash == hash_record(
        ring.records@[index as int].seq,
        ring.records@[index as int].event,
        ring.records@[index as int].prev_hash,
    ));
    let ok = ring.tamper_hash_at(index);
    assert(ok);
    proof {
        lemma_xor_diff(old_hash);
        assert(ring.records@[index as int].hash != hash_record(
            ring.records@[index as int].seq,
            ring.records@[index as int].event,
            ring.records@[index as int].prev_hash,
        ));
        lemma_prefix_ok_broken_at(ring.records@, 0, AUDIT_GENESIS_HASH, index as int);
    }
    assert(!chain_ok(ring.records@));
    let verified = ring.verify_chain();
    assert(verified == false);
}

} // verus!
