#!/usr/bin/env bash
# M3.21 — hard-fail Kani smoke for M2.6 harnesses → RAYNU-V-M3-KANI-OK
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MARKER="${MARKER_KANI:-RAYNU-V-M3-KANI-OK}"
PIN_FILE="$ROOT/kani-version.toml"
VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$PIN_FILE" | head -1)"
if [[ -z "$VERSION" ]]; then
  echo "error: cannot parse kani version from $PIN_FILE" >&2
  exit 1
fi

echo "==> Kani pin: kani-verifier ${VERSION}"

# Install with stable so the repo rust-toolchain.toml nightly does not hijack build.
if ! cargo +stable install --list 2>/dev/null | grep -q "kani-verifier v${VERSION}"; then
  cargo +stable install --locked "kani-verifier@${VERSION}"
fi

# I4 census. A new `unsafe` in a live ADR-002 module fails this smoke
# until a harness covers it and the expected count is updated.
python3 - <<'PY'
import re, sys
from pathlib import Path
expected = {
    "vmx/lifecycle.rs": 2,
    "vmx/vmcs.rs": 2,
    "memory/frame_allocator.rs": 5,
    "memory/ept.rs": 6,
    "sched/vcpu.rs": 2,
    "sched/interrupt.rs": 0,
    "sched/ipi.rs": 0,
    "sched/hypercall.rs": 0,
    "sched/msr_firewall.rs": 1,
    "audit/integrity.rs": 2,
}
total = 0
parts = []
for path, want in expected.items():
    body = []
    for line in Path(path).read_text().splitlines():
        if "//" in line:
            line = line[: line.find("//")]
        body.append(line)
    got = len(re.findall(r"\bunsafe\b", "\n".join(body)))
    total += got
    name = Path(path).stem
    parts.append(f"{name}={got}")
    if got != want:
        print(f"error: {path} unsafe count {got}, census expects {want}", file=sys.stderr)
        sys.exit(1)
if total != 20:
    print(f"error: unsafe census {total}, expected 20", file=sys.stderr)
    sys.exit(1)
print("unsafe census 20/20: " + ", ".join(parts))
PY

cargo kani setup
# --lib --tests: library unit-test modules only (skip [[bin]] uefi-bin).
# Unwind budget matches #[kani::unwind(16)] + MAP_CAP=8 / SPAN_CAP=8 under cfg(kani).
# `-Z stubbing` lets the boot-ring harness replace the 8 KiB staged-image
# copy and lets leaf filtering replace `cpuid`. Those harnesses still enter
# the live `unsafe` blocks.
cargo kani --lib --tests \
  -Z stubbing \
  --default-unwind 16 \
  --harness kani_no_double_map_same_hpa \
  --harness kani_alloc_no_alias_double_free_rejected \
  --harness kani_alloc_multiword_boundary \
  --harness kani_alloc_selftest_sets_ok \
  --harness kani_boot_ring_record_and_encode \
  --harness kani_msr_shadow_isolates \
  --harness kani_msr_vmx_and_feature_block \
  --harness kani_msr_note_emulated \
  --harness kani_msr_filter_cpuid \
  --harness kani_vmx_lifecycle_sequences \
  --harness kani_vmcs_live_bind_launch_clear_drop \
  --harness kani_vmcs_live_set_host_rsp \
  --harness kani_vcpu_live_lifecycle_and_stop_slot \
  --harness kani_ept_hpa_span_register_overlap_and_unregister \
  --harness kani_ept_precise_ranges_selftest \
  --harness kani_ept_ownership_selftest \
  --harness kani_interrupt_external_inject \
  --harness kani_ipi_confinement \
  --harness kani_hypercall_dispatch

echo "$MARKER"
echo "==> Kani smoke PASSED (M3.21)"
