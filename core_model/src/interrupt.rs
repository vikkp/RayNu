//! Refines `sched/interrupt.rs` `validate_vector`, `pack_entry_intr_info`,
//! and `prepare_external_inject`.
//!
//! The live check rejects `vector > 255` only. Vectors `0..=255` pack.
//! An external injection uses type 0: bit 31 set, bits 10:8 clear, bit 11
//! clear, bits 30:12 clear, bits 7:0 the vector.

use vstd::prelude::*;

verus! {

pub const INTR_INFO_VALID: u32 = 1u32 << 31;
pub const INTR_TYPE_EXTERNAL: u32 = 0;
pub const M2_IRQ_VECTOR: u32 = 0x21;

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum InjectError {
    InvalidVector,
    NotRunning,
}

pub fn validate_vector(vector: u32) -> (r: Result<u8, InjectError>)
    ensures
        vector > 255 ==> r == Err(InjectError::InvalidVector),
        vector <= 255 ==> r == Ok(vector as u8),
{
    if vector > 255 {
        Err(InjectError::InvalidVector)
    } else {
        Ok(vector as u8)
    }
}

pub fn pack_entry_intr_info(vector: u8, type_: u32) -> (w: u32)
    ensures
        w == (vector as u32) | ((type_ & 7) << 8) | INTR_INFO_VALID,
{
    (vector as u32) | ((type_ & 7) << 8) | INTR_INFO_VALID
}

pub fn prepare_external_inject(vector: u32) -> (r: Result<u32, InjectError>)
    ensures
        vector > 255 ==> r == Err(InjectError::InvalidVector),
        vector <= 255 ==> r == Ok((vector as u32) | ((INTR_TYPE_EXTERNAL & 7) << 8) | INTR_INFO_VALID),
{
    match validate_vector(vector) {
        Ok(v) => Ok(pack_entry_intr_info(v, INTR_TYPE_EXTERNAL)),
        Err(e) => Err(e),
    }
}

pub fn theorem_inject_rejects_above_255() {
    let hi = prepare_external_inject(256);
    assert(hi == Err(InjectError::InvalidVector)) by (compute);
    let max = prepare_external_inject(0xffff_ffff);
    assert(max == Err(InjectError::InvalidVector)) by (compute);
}

pub proof fn lemma_external_word(vector: u32)
    requires
        vector <= 255,
    ensures
        (vector | ((INTR_TYPE_EXTERNAL & 7) << 8) | INTR_INFO_VALID) & INTR_INFO_VALID
            == INTR_INFO_VALID,
        ((vector | ((INTR_TYPE_EXTERNAL & 7) << 8) | INTR_INFO_VALID) >> 8) & 7 == 0,
        (vector | ((INTR_TYPE_EXTERNAL & 7) << 8) | INTR_INFO_VALID) & (1u32 << 11) == 0,
        (vector | ((INTR_TYPE_EXTERNAL & 7) << 8) | INTR_INFO_VALID) & 0xff == vector,
        (vector | ((INTR_TYPE_EXTERNAL & 7) << 8) | INTR_INFO_VALID) & 0x7fff_f000 == 0,
{
    assert(INTR_TYPE_EXTERNAL == 0);
    assert(INTR_INFO_VALID == 1u32 << 31);
    assert(((vector | ((INTR_TYPE_EXTERNAL & 7) << 8) | INTR_INFO_VALID) & INTR_INFO_VALID)
        == INTR_INFO_VALID) by (bit_vector)
        requires
            vector <= 255,
            INTR_TYPE_EXTERNAL == 0,
            INTR_INFO_VALID == 1u32 << 31,
    ;
    assert((((vector | ((INTR_TYPE_EXTERNAL & 7) << 8) | INTR_INFO_VALID) >> 8) & 7) == 0)
        by (bit_vector)
        requires
            vector <= 255,
            INTR_TYPE_EXTERNAL == 0,
            INTR_INFO_VALID == 1u32 << 31,
    ;
    assert(((vector | ((INTR_TYPE_EXTERNAL & 7) << 8) | INTR_INFO_VALID) & (1u32 << 11)) == 0)
        by (bit_vector)
        requires
            vector <= 255,
            INTR_TYPE_EXTERNAL == 0,
            INTR_INFO_VALID == 1u32 << 31,
    ;
    assert(((vector | ((INTR_TYPE_EXTERNAL & 7) << 8) | INTR_INFO_VALID) & 0xff) == vector)
        by (bit_vector)
        requires
            vector <= 255,
            INTR_TYPE_EXTERNAL == 0,
            INTR_INFO_VALID == 1u32 << 31,
    ;
    assert(((vector | ((INTR_TYPE_EXTERNAL & 7) << 8) | INTR_INFO_VALID) & 0x7fff_f000) == 0)
        by (bit_vector)
        requires
            vector <= 255,
            INTR_TYPE_EXTERNAL == 0,
            INTR_INFO_VALID == 1u32 << 31,
    ;
}

pub fn theorem_inject_external_encoding() {
    let lo = prepare_external_inject(32);
    assert(lo == Ok(32u32 | ((INTR_TYPE_EXTERNAL & 7) << 8) | INTR_INFO_VALID));
    let top = prepare_external_inject(255);
    assert(top == Ok(255u32 | ((INTR_TYPE_EXTERNAL & 7) << 8) | INTR_INFO_VALID));
    proof {
        lemma_external_word(32);
        lemma_external_word(255);
    }
}

} // verus!
