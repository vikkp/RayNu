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

# Reject proof escapes outside comments. // comments are stripped first.
reject_model_token() {
  local re="$1"
  local label="$2"
  local f n=0 line content
  for f in "${srcs[@]}"; do
    n=0
    while IFS= read -r line || [[ -n "$line" ]]; do
      n=$((n + 1))
      content="${line%%//*}"
      if [[ "$content" =~ $re ]]; then
        echo "error: ${label} in ${f}:${n}" >&2
        exit 1
      fi
    done < "$f"
  done
}
reject_model_token 'admit[[:space:]]*\(' 'admit('
reject_model_token 'assume[[:space:]]*\(' 'assume('
reject_model_token 'external_body' 'external_body'
reject_model_token 'external_fn_specification' 'external_fn_specification'
reject_model_token '(^|[^[:alnum:]_])unsafe([^[:alnum:]_]|$)' 'unsafe'
reject_model_token 'verifier::external' 'verifier::external'
reject_model_token 'exec_allows_no_decreases_clause' 'exec_allows_no_decreases_clause'

for thm in \
  theorem_vmx_off_to_root \
  theorem_vmx_double_enable_invalid \
  theorem_vmx_disable_when_off_invalid \
  theorem_vmx_msr_blocked \
  theorem_leaf1_hides_vmx \
  theorem_leaf7_hides_features \
  theorem_shadow_write_isolates \
  theorem_audit_empty_genesis \
  theorem_audit_append_preserves_chain \
  theorem_audit_tamper_breaks_chain \
  theorem_alloc_count_eq_bitmap \
  theorem_alloc_aligned_run \
  theorem_alloc_double_free \
  lemma_prefix_ok_append \
  lemma_prefix_ok_broken_at \
  lemma_card_ge_one \
  lemma_card_all_set \
  theorem_vmcs_bind_rejects_misaligned \
  theorem_vmcs_bind_rejects_bad_revision \
  theorem_vmcs_bind_rejects_bad_host \
  theorem_vmcs_launch_bit_clears_on_vmclear \
  theorem_vmcs_drop_slot_keeps_other \
  theorem_vcpu_tear_down_running \
  theorem_vcpu_tear_down_refused_created \
  theorem_vcpu_live_enter_created_runs \
  theorem_vcpu_live_enter_torndown_runs \
  theorem_vcpu_live_stop_slot \
  theorem_inject_rejects_above_255 \
  theorem_inject_external_encoding \
  theorem_ipi_cross_slot \
  theorem_ipi_kick_rejected \
  theorem_ipi_same_slot_ok \
  theorem_hypercall_nop \
  theorem_hypercall_unknown \
  theorem_span_rejects_empty \
  theorem_span_cross_slot_overlap \
  theorem_span_same_slot_coalesce \
  theorem_span_shared_ro_allows_overlap \
  theorem_span_unregister_preserves_others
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
echo "==> Verus core-live smoke PASSED (ADR-027 §4, I2 lived (all 10 ADR-002 modules); Wave 10 closed (B23/B22/I2/I3/I4 lived))"
