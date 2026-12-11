#!/usr/bin/env bash
# ADR-027 §4 host/CI smoke: cargo verus verify -p core_model, no admit().
# Does not build r640-hypervisor.efi and does not mark I2 lived.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MARKER="${MARKER_CORE_LIVE:-RAYNU-V-W10-CORE-LIVE-OK}"
VERUS_HOME="${VERUS_HOME:-$ROOT/target/verus}"
MODEL_DIR="$ROOT/core_model/src"

"$ROOT/tools/install-verus.sh"
export PATH="$VERUS_HOME:$PATH"

if [[ ! -f "$ROOT/core_model/Cargo.toml" ]]; then
  echo "error: missing core_model crate" >&2
  exit 1
fi
if ! grep -q 'verify = true' "$ROOT/core_model/Cargo.toml"; then
  echo "error: core_model must set package.metadata.verus.verify = true" >&2
  exit 1
fi
if ! grep -q 'vstd = "=0.0.0-2026-06-14-0213"' "$ROOT/core_model/Cargo.toml"; then
  echo "error: core_model vstd pin must match ept_model" >&2
  exit 1
fi
if ! grep -q '0.2026.07.12.0b42f4c' "$ROOT/verus-version.toml"; then
  echo "error: verus-version.toml is not the frozen pin" >&2
  exit 1
fi

shopt -s nullglob
srcs=("$MODEL_DIR"/*.rs)
if [[ ${#srcs[@]} -eq 0 ]]; then
  echo "error: no sources under $MODEL_DIR" >&2
  exit 1
fi

# Reject a statement admit(. Comment lines (// and //!) are not statements.
if grep -nE '^[[:space:]]*admit[[:space:]]*\(' "${srcs[@]}"; then
  echo "error: core_model still contains admit( — ADR-027 §4 requires full discharge" >&2
  exit 1
fi

for thm in \
  theorem_vmx_off_to_root \
  theorem_vmx_double_enable_invalid \
  theorem_vmx_disable_when_off_invalid \
  theorem_vmx_msr_blocked \
  theorem_leaf1_hides_vmx \
  theorem_shadow_write_isolates \
  theorem_audit_empty_genesis \
  theorem_audit_append_preserves_chain \
  theorem_audit_tamper_breaks_chain \
  theorem_alloc_count_eq_bitmap \
  theorem_alloc_aligned_run
do
  if ! grep -q "$thm" "${srcs[@]}"; then
    echo "error: missing $thm" >&2
    exit 1
  fi
done
if ! grep -q "$MARKER" "${srcs[@]}"; then
  echo "error: core_model must embed marker $MARKER" >&2
  exit 1
fi

echo "==> cargo verus verify -p core_model (ADR-027 §4, no admit)"
cargo clean -p core_model >/dev/null 2>&1 || true
out="$(cargo verus verify -p core_model 2>&1)"
echo "$out"
if ! grep -q '0 errors' <<<"$out"; then
  echo "error: core_model verification reported errors" >&2
  exit 1
fi
if ! grep -qE '[1-9][0-9]* verified' <<<"$out"; then
  echo "error: core_model verification produced no positive verified count" >&2
  exit 1
fi

echo "$MARKER"
echo "==> Verus core-live smoke PASSED (ADR-027 §4, I2 not lived)"
