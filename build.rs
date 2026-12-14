//! Writes the reconstructed pre-split `guest_uefi.rs` text to `OUT_DIR` only.
//! Reconstruction drops `use super::*;`, `pub(super) ` added so sibling
//! modules compile, and the `guest_sched` path adjustment.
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
const HEADER: &str = "#[allow(unused_imports)]\nuse super::*;\n";
const TEST_TAIL: &str = "#[cfg(test)]\n#[path = \"guest_uefi_test.rs\"]\nmod guest_uefi_test;\n";

fn strip_pub_super(body: &str) -> String {
    // The pre-split file had no `pub(super)`. Every one in a slice was added
    // so a sibling module can see the item or field.
    body.replace("pub(super) ", "")
}

fn reconstruct(root: &Path) -> String {
    let dir = root.join("vmx/guest_uefi");
    let mod_rs = fs::read_to_string(dir.join("mod.rs")).expect("mod.rs");
    let preamble = mod_rs.split(MARKER).next().expect("preamble marker");
    let mut out = String::new();
    out.push_str(preamble);
    for name in MODULES {
        let text = fs::read_to_string(dir.join(format!("{name}.rs"))).expect(name);
        let body = text.strip_prefix(HEADER).unwrap_or_else(|| {
            panic!("{name}.rs missing `{HEADER:?}` header");
        });
        let body = strip_pub_super(body).replace(
            "#[path = \"../guest_sched.rs\"]\n",
            "#[path = \"guest_sched.rs\"]\n",
        );
        out.push_str(&body);
    }
    out.push_str(TEST_TAIL);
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
