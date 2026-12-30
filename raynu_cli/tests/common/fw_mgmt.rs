//! `mgmt/tls12.rs` only compiles under `cfg(test)` or `uefi-bin`, and
//! `uefi-bin` does not build for a host target. Compile the unmodified
//! firmware source here, wired to the library's modules.

#![allow(dead_code, unused_imports, clippy::all)]

pub use r640_hypervisor::mgmt::*;

#[rustfmt::skip]
#[path = "../../../mgmt/tls12.rs"]
pub mod tls12;
