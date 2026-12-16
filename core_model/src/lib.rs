//! Host-only Verus model for the ten ADR-002 Proven Core modules the live
//! R640 guest path already calls (ADR-027 §4).
//!
//! Not linked into `r640-hypervisor.efi`. `I2` lived on host-only Verus
//! (all 10 live ADR-002 modules). Marker: `RAYNU-V-W10-CORE-LIVE-OK`
//!
//! The proofs name the functions they refine:
//! - `vmx/lifecycle.rs` — `VmxLifecycle::{new, enable, disable}`
//! - `vmx/vmcs.rs` — `VmcsRegion::{new, bind, mark_launched, clear_launched, set_host_rsp}`,
//!   `live_bind`, `live_on_launch`, `live_on_vmclear`, `live_drop_slot`, `live_set_host_rsp`
//! - `sched/vcpu.rs` — `Vcpu::{new, make_runnable, enter_running, halt, tear_down, rearm}`,
//!   `live_enter`, `live_exit`, `live_halt`, `live_stop`, `live_stop_slot`
//! - `sched/interrupt.rs` — `validate_vector`, `pack_entry_intr_info`, `prepare_external_inject`
//! - `sched/ipi.rs` — `validate_ipi_target`, `validate_guest_ipi`
//! - `sched/hypercall.rs` — `dispatch`, `rax_from_dispatch`, `vmcall_guest_rax`
//! - `sched/msr_firewall.rs` — `classify_msr`, `check_msr`, `shadow_read`,
//!   `shadow_write`, `filter_cpuid`, `vmx_hidden`
//! - `audit/integrity.rs` — `AuditRing::{append, verify_chain, tamper_hash_at}`
//! - `memory/frame_allocator.rs` — `allocate_frame`, `allocate_contiguous`,
//!   `allocate_contiguous_aligned`, `free_frame`
//! - `memory/ept.rs` — `register_hpa_span`, `unregister_hpa_slot`

mod audit;
mod ept;
mod frame;
mod hypercall;
mod interrupt;
mod ipi;
mod lifecycle;
mod msr;
mod vcpu;
mod vmcs;
