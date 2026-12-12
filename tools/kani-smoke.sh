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

cargo kani setup
# --lib --tests: library unit-test modules only (skip [[bin]] uefi-bin).
# Unwind budget matches #[kani::unwind(16)] + MAP_CAP=8 under cfg(kani).
# `-Z stubbing` lets the boot-ring harness replace the 8 KiB staged-image
# copy. That fill and checksum cannot finish under a tight unwind. The
# harness still enters the boot-ring spinlock and `UnsafeCell`.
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
  --harness kani_vmx_lifecycle_sequences

echo "$MARKER"
echo "==> Kani smoke PASSED (M3.21)"
