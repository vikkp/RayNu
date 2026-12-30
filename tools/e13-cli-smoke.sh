#!/usr/bin/env bash
# ADR-021 E13 host/CI smoke: the `raynu` operator CLI → RAYNU-V-E13-CLI-HOST-OK.
# Host-only. E13 stays planned until the CLI is verified live against the
# R640 over HTTPS. This script never prints an iron marker.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MARKER="RAYNU-V-E13-CLI-HOST-OK"

if ! grep -q '^default-members = \["\."\]' "$ROOT/Cargo.toml"; then
  echo "error: root default-members must stay [\".\"]" >&2
  exit 1
fi
if grep -q 'raynu-cli\|raynu_cli' "$ROOT/tools/build.sh"; then
  echo "error: tools/build.sh must not build raynu-cli" >&2
  exit 1
fi

# The loopback tests share the firmware's process-global state.
cargo test -p raynu-cli -- --test-threads=1
cargo build --release -p raynu-cli

BIN="${CARGO_TARGET_DIR:-$ROOT/target}/release/raynu"
HELP="$("$BIN" --help)"
echo "$HELP"
if ! grep -q 'Usage: raynu' <<<"$HELP"; then
  echo "error: unexpected --help output" >&2
  exit 1
fi
VERSION="$("$BIN" --version)"
echo "$VERSION"
if [[ "$VERSION" != raynu\ * ]]; then
  echo "error: unexpected --version output" >&2
  exit 1
fi

echo "$MARKER"
