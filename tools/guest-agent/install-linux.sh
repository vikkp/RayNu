#!/usr/bin/env bash
# Install the RayNu-V guest agent. Offline and safe to rerun.
set -euo pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"
UNIT=raynu-guest-agent.service
BIN=/usr/local/bin/raynu-guest-agent.py

if [ "$(id -u)" -ne 0 ]; then
  echo "Root is required. Run: sudo bash $DIR/install-linux.sh" >&2
  exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
  echo "python3 is missing. Install it from your distribution media, then rerun." >&2
  exit 1
fi
if ! command -v systemctl >/dev/null 2>&1; then
  echo "systemd is required to run $UNIT." >&2
  exit 1
fi
if [ ! -e /dev/ttyS1 ]; then
  echo "Note: /dev/ttyS1 (COM2) is missing. The agent retries until the host exposes COM2." >&2
fi

install -D -m 0755 "$DIR/raynu-guest-agent.py" "$BIN"
# The shipped unit runs /usr/local/sbin/raynu-guest-agent.py.
mkdir -p /usr/local/sbin
if [ ! /usr/local/sbin -ef /usr/local/bin ]; then
  ln -sfn "$BIN" /usr/local/sbin/raynu-guest-agent.py
fi
install -D -m 0644 "$DIR/$UNIT" "/etc/systemd/system/$UNIT"

# Pick up a replaced agent when rerun.
if systemctl is-active --quiet "$UNIT"; then
  systemctl stop "$UNIT"
fi
systemctl daemon-reload && systemctl enable --now raynu-guest-agent.service
systemctl --no-pager status "$UNIT" || true
