//! Concatenates the `guest_uefi` module sources into `OUT_DIR` only.
//! Missing files are skipped. Nothing is written under `CARGO_MANIFEST_DIR`.
//! The crate reads it with `include_str!(concat!(env!("OUT_DIR"), ...))`.

use std::fs;
use std::path::{Path, PathBuf};

const MODULES: &[&str] = &[
    "policy_resume",
    "policy_cpuid",
    "policy_mtrr",
    "policy_clock",
    "policy_firmware",
    "policy_pt",
    "policy_exit",
    "state",
    "launch",
    "smp",
    "home",
    "raynu_f_launch",
    "raynu_f_boot",
    "raynu_f_exit",
    "guest_copy",
    "except",
    "pf",
    "cr_mmio",
    "dump",
    "skip",
    "service",
    "pio",
    "pci_ept",
    "inject",
    "ept_map",
    "uart_msr",
    "slot_machine",
];

const MARKER: &str = "// B23 step 1: contiguous slices live in the submodules below.\n";
const TEST_TAIL: &str = "#[cfg(test)]\n#[path = \"guest_uefi_test.rs\"]\nmod guest_uefi_test;\n";

fn reconstruct(root: &Path) -> String {
    let dir = root.join("vmx/guest_uefi");
    let mut out = String::new();
    if let Ok(mod_rs) = fs::read_to_string(dir.join("mod.rs")) {
        let preamble = mod_rs.split(MARKER).next().unwrap_or(mod_rs.as_str());
        out.push_str(preamble);
    }
    for name in MODULES {
        let Ok(text) = fs::read_to_string(dir.join(format!("{name}.rs"))) else {
            continue;
        };
        out.push_str(&text);
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    if !out.contains("mod guest_uefi_test;") {
        out.push_str(TEST_TAIL);
    }
    out
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    println!("cargo:rerun-if-changed=vmx/guest_uefi/mod.rs");
    for name in MODULES {
        println!("cargo:rerun-if-changed=vmx/guest_uefi/{name}.rs");
    }
    let text = reconstruct(root);
    let dest =
        PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("guest_uefi_concat.rs");
    let same = fs::read_to_string(&dest).ok().as_deref() == Some(text.as_str());
    if !same {
        fs::write(&dest, text).expect("write OUT_DIR/guest_uefi_concat.rs");
    }
}
