#!/usr/bin/env bash
# ADR-021 A8. The support matrix names what booted on the lab R640.
# Later chassis and NICs stay under "Not in this shipment".
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DOC="${ROOT}/docs/customer/support-matrix.md"
fail=0

if [[ ! -f "$DOC" ]]; then
  echo "error: missing docs/customer/support-matrix.md" >&2
  exit 1
fi

need() {
  local pat="$1"
  if ! grep -q -F -- "$pat" "$DOC"; then
    echo "error: docs/customer/support-matrix.md missing: $pat" >&2
    fail=1
  fi
}

need "R640"
need "R650"
need "R660"
need "BCM5720"
need "BCM57416"
need "X710"
need "H740P"
need "H750"
need "NVMe"
need "4f581a4dcd93"
need "caf9ad37a9c4"
need "bd75a134e47e"
need "## Not in this shipment"
need "secureboot: Secure boot disabled"

heading="$(grep -n -F '## Not in this shipment' "$DOC" | head -1 | cut -d: -f1)"
if [[ -z "$heading" ]]; then
  echo "error: missing ## Not in this shipment" >&2
  exit 1
fi

supported="$(sed -n "1,$((heading - 1))p" "$DOC")"
for pat in R650 R660 BCM57416 X710 H750 NVMe; do
  if printf '%s\n' "$supported" | grep -q -F -- "$pat"; then
    echo "error: $pat is in the Supported section; it belongs under ## Not in this shipment" >&2
    fail=1
  fi
done

if [[ "$fail" -ne 0 ]]; then
  exit 1
fi
echo "A8 support matrix OK"
