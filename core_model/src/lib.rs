//! Host-only Verus model for the four Proven Core modules the live R640
//! guest path already calls (ADR-027 §4).
//!
//! Not linked into `r640-hypervisor.efi`. `I2` is not lived by this crate.
//! Marker: `RAYNU-V-W10-CORE-LIVE-OK`
//!
//! The proofs name the functions they refine:
//! - `vmx/lifecycle.rs` — `VmxLifecycle::{new, enable, disable}`
//! - `sched/msr_firewall.rs` — `classify_msr`, `check_msr`, `shadow_read`,
//!   `shadow_write`, `filter_cpuid`, `vmx_hidden`
//! - `audit/integrity.rs` — `AuditRing::{append, verify_chain, tamper_hash_at}`
//! - `memory/frame_allocator.rs` — `allocate_frame`, `allocate_contiguous`,
//!   `allocate_contiguous_aligned`, `free_frame`

mod audit;
mod frame;
mod lifecycle;
mod msr;
