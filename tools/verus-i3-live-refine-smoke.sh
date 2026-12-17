#!/usr/bin/env bash
# I3 host/CI smoke: live span, bump, and leaf refinement. I3 lived. I4 lived. Wave 10 closed.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MARKER="${MARKER_I3_LIVE:-RAYNU-V-W10-I3-LIVE-REFINE-OK}"
VERUS_HOME="${VERUS_HOME:-$ROOT/target/verus}"
MODEL_DIR="$ROOT/ept_model/src"

"$ROOT/tools/install-verus.sh"
export PATH="$VERUS_HOME:$PATH"

if [[ ! -f "$ROOT/ept_model/Cargo.toml" ]]; then
  echo "error: missing ept_model crate" >&2
  exit 1
fi
if ! grep -q 'verify = true' "$ROOT/ept_model/Cargo.toml" ; then
  echo "error: ept_model must set package.metadata.verus.verify = true" >&2
  exit 1
fi
if ! grep -q 'vstd = "=0.0.0-2026-06-14-0213"' "$ROOT/ept_model/Cargo.toml"; then
  echo "error: ept_model vstd pin drifted" >&2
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
  spans_cover_ept \
  lemma_span_admits_implies_cross_guest_free \
  theorem_live_cross_guest_overlap_blocked \
  theorem_live_2m_split_to_4k_preserves_exclusive \
  theorem_live_shared_ro_never_grants_write \
  theorem_framebuffer_pair \
  theorem_live_unregister_preserves_others \
  theorem_live_reattach_after_unregister \
  theorem_live_register_rejects_empty \
  theorem_live_cross_slot_overlap \
  theorem_live_shared_ro_allows_overlap \
  theorem_live_attach_leaf \
  theorem_live_fold_leaves \
  theorem_n_guest_4k_map_unmap_exclusive \
  theorem_large_page_map_unmap_exclusive
do
  if ! grep -q "$thm" "${srcs[@]}"; then
    echo "error: missing $thm" >&2
    exit 1
  fi
done
if ! grep -q "$MARKER" "${srcs[@]}"; then
  echo "error: ept_model must embed marker $MARKER" >&2
  exit 1
fi

echo "==> cargo verus verify -p ept_model (I3 live refine, prior proofs still required)"
cargo clean -p ept_model >/dev/null 2>&1 || true
out="$(cargo verus verify -p ept_model 2>&1)"
echo "$out"
if ! grep -q '0 errors' <<<"$out"; then
  echo "error: ept_model verification reported errors" >&2
  exit 1
fi
if ! grep -qE '[1-9][0-9]* verified' <<<"$out"; then
  echo "error: ept_model verification produced no positive verified count" >&2
  exit 1
fi

echo "$MARKER"
echo "==> Verus I3 live-refine smoke PASSED (I3 lived; I4 lived; Wave 10 closed)"
