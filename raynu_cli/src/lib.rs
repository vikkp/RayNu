//! `raynu`: operator CLI for the RayNu-V REST API (ADR-021 E13).
//!
//! Pillars: [Z] [A]. Runs on the operator's machine; the hypervisor host
//! stays shell-less. Outside the Proven Core.

pub mod app;
pub mod cli;
pub mod config;
pub mod disk;
pub mod error;
pub mod http;
pub mod json;
pub mod logs;
pub mod qcow2;
pub mod raw;
pub mod render;
pub mod routes;
pub mod settings;
pub mod tls;
pub mod tty;
pub mod upload;
pub mod vmdk;

#[cfg(test)]
mod cli_test;
#[cfg(test)]
mod disk_test;
