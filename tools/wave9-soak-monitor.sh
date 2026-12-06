#!/usr/bin/env bash
# Wave 9 (H3) soak monitor. Polls the page and one guest.
#
# Credentials stay in the environment. This script never writes
# RAYNU_PASS or RAYNU_TOKEN into the JSONL file or the summary.
#
#   RAYNU_HOST     host:port of the page, if --host is omitted
#   RAYNU_GUEST    user@guest, if --guest is omitted
#   RAYNU_TOKEN    bearer from a previous login, optional
#   RAYNU_USER     operator name, with RAYNU_PASS
#   RAYNU_PASS     operator password, with RAYNU_USER
#
# macOS and Linux bash. Uses curl, ssh, python3, and date only.
set -euo pipefail

HOURS="72"
INTERVAL="300"
OUT=""
HOST="${RAYNU_HOST:-}"
GUEST="${RAYNU_GUEST:-}"
CACERT=""
SELF_TEST=0

usage() {
  cat <<'EOF'
usage: wave9-soak-monitor.sh [options]

  --host ip:port     page (or RAYNU_HOST), for example 10.99.99.201:8443
  --guest user@ip    SSH target (or RAYNU_GUEST)
  --hours N          duration, default 72
  --interval secs    pause between samples, default 300
  --out path         JSONL log, default soak-wave9-<UTC>.jsonl
  --cacert path      TLS CA file. Without it, curl uses -k
  --self-test        check the parser and exit. No network.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --host) HOST="${2:-}"; shift 2 ;;
    --guest) GUEST="${2:-}"; shift 2 ;;
    --hours) HOURS="${2:-}"; shift 2 ;;
    --interval) INTERVAL="${2:-}"; shift 2 ;;
    --out) OUT="${2:-}"; shift 2 ;;
    --cacert) CACERT="${2:-}"; shift 2 ;;
    --self-test) SELF_TEST=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown argument: $1" >&2; usage; exit 2 ;;
  esac
done

if ! command -v python3 >/dev/null 2>&1; then
  echo "python3 is required" >&2
  exit 2
fi

py() {
  python3 - "$@" <<'PY'
import json, sys
cmd = sys.argv[1]
if cmd == "elapsed_done":
    start = int(sys.argv[2])
    now = int(sys.argv[3])
    hours = float(sys.argv[4])
    sys.exit(0 if (now - start) >= hours * 3600.0 else 1)
if cmd == "hours":
    start = int(sys.argv[2])
    now = int(sys.argv[3])
    print("%.1f" % ((now - start) / 3600.0))
    sys.exit(0)
if cmd == "self":
    overview = json.loads(sys.argv[2])
    hardware = json.loads(sys.argv[3])
    guests = json.loads(sys.argv[4])
    clock = overview.get("clock") or {}
    rf = hardware.get("redfish") or {}
    temps = [t.get("c") or 0 for t in (rf.get("temps") or [])]
    psus = rf.get("psus") or []
    ok = sum(1 for p in psus if p.get("present") and p.get("health") == "ok")
    events = hardware.get("events") or []
    running = 0
    blob = json.dumps(guests)
    running = blob.count('"state": "running"') + blob.count('"state":"running"')
    assert clock.get("unix") == 1796560157
    assert rf.get("ok") is True
    assert max(temps) == 29
    assert len(rf.get("fans") or []) == 16
    assert ok == 2 and len(psus) == 2
    assert rf.get("watts") == 177
    assert len(events) == 3
    assert running == 1
    print("self-test ok")
    sys.exit(0)
if cmd == "sample":
    def load(path):
        try:
            with open(path, "r", encoding="utf-8", errors="replace") as f:
                return json.load(f)
        except Exception:
            return {}
    overview = load(sys.argv[2])
    hardware = load(sys.argv[3])
    guests = load(sys.argv[4])
    clock = overview.get("clock") if isinstance(overview, dict) else {}
    if not isinstance(clock, dict):
        clock = {}
    rf = hardware.get("redfish") if isinstance(hardware, dict) else {}
    if not isinstance(rf, dict):
        rf = {}
    temps = []
    for t in rf.get("temps") or []:
        if isinstance(t, dict):
            try:
                temps.append(int(t.get("c") or 0))
            except Exception:
                temps.append(0)
    fans = rf.get("fans") or []
    psus = rf.get("psus") or []
    psu_ok = 0
    for p in psus:
        if isinstance(p, dict) and p.get("present") and p.get("health") == "ok":
            psu_ok += 1
    events = hardware.get("events") if isinstance(hardware, dict) else []
    if not isinstance(events, list):
        events = []
    text = json.dumps(guests)
    running = text.count('"state":"running"') + text.count('"state": "running"')
    unix = clock.get("unix")
    try:
        unix = int(unix) if unix is not None else 0
    except Exception:
        unix = 0
    watts = rf.get("watts") or 0
    try:
        watts = int(watts)
    except Exception:
        watts = 0
    print("clock_unix=%d" % unix)
    print("redfish_ok=%s" % ("1" if rf.get("ok") is True else "0"))
    print("max_c=%d" % (max(temps) if temps else 0))
    print("fans=%d" % (len(fans) if isinstance(fans, list) else 0))
    print("psu_ok=%d" % psu_ok)
    print("psu_n=%d" % (len(psus) if isinstance(psus, list) else 0))
    print("watts=%d" % watts)
    print("events=%d" % len(events))
    print("guests_on=%d" % running)
    sys.exit(0)
if cmd == "summary":
    path = sys.argv[2]
    hours = float(sys.argv[3])
    rows = []
    with open(path, "r", encoding="utf-8", errors="replace") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            try:
                rows.append(json.loads(line))
            except Exception:
                continue
    total = len(rows)
    ok = 0
    reboots = 0
    disk_errs = 0
    max_drift = 0
    max_temp = 0
    rf_ok = 0
    elapsed = 0.0
    for r in rows:
        if r.get("sample_ok"):
            ok += 1
        if r.get("reboot"):
            reboots += 1
        if r.get("disk") not in ("ok", ""):
            disk_errs += 1
        try:
            max_drift = max(max_drift, int(r.get("drift_s") or 0))
        except Exception:
            pass
        try:
            max_temp = max(max_temp, int(r.get("max_c") or 0))
        except Exception:
            pass
        if r.get("redfish_ok"):
            rf_ok += 1
        try:
            elapsed = float(r.get("elapsed_h") or elapsed)
        except Exception:
            pass
    complete = elapsed + 1e-6 >= hours
    passed = complete and total > 0 and reboots == 0 and disk_errs == 0 and ok == total
    print("| field | value |")
    print("|---|---|")
    print("| elapsed_h | %.1f |" % elapsed)
    print("| samples_ok/total | %d/%d |" % (ok, total))
    print("| reboots | %d |" % reboots)
    print("| disk_errs | %d |" % disk_errs)
    print("| max_drift_s | %d |" % max_drift)
    print("| max_temp_c | %d |" % max_temp)
    print("| redfish_ok/total | %d/%d |" % (rf_ok, total))
    print("| pass | %s |" % ("yes" if passed else "no"))
    sys.exit(0 if passed else 1)
print("bad py command", file=sys.stderr)
sys.exit(2)
PY
}

if [[ "$SELF_TEST" -eq 1 ]]; then
  overview='{"clock":{"unix":1796560157,"synced":true},"guests":{"guests":[{"state":"running"}]}}'
  hardware='{"redfish":{"ok":true,"watts":177,"temps":[{"c":28},{"c":29}],"fans":[{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}],"psus":[{"present":true,"health":"ok"},{"present":true,"health":"ok"}]},"events":[{"k":"dimm"},{"k":"thermal"},{"k":"psu"}]}'
  guests='{"guests":[{"state":"running"}]}'
  py self "$overview" "$hardware" "$guests"
  exit 0
fi

if [[ -z "$HOST" || -z "$GUEST" ]]; then
  echo "--host and --guest are required (or RAYNU_HOST and RAYNU_GUEST)" >&2
  exit 2
fi
if ! command -v curl >/dev/null 2>&1 || ! command -v ssh >/dev/null 2>&1; then
  echo "curl and ssh are required" >&2
  exit 2
fi
case "$INTERVAL" in
  ''|*[!0-9]*) echo "--interval must be seconds" >&2; exit 2 ;;
esac
if [[ "$INTERVAL" -lt 1 ]]; then
  echo "--interval must be at least 1" >&2
  exit 2
fi

if [[ -z "$OUT" ]]; then
  OUT="soak-wave9-$(date -u +%Y%m%dT%H%M%SZ).jsonl"
fi

if [[ -n "$CACERT" ]]; then
  CURL_TLS=(--cacert "$CACERT")
else
  CURL_TLS=(-k)
fi

TOKEN="${RAYNU_TOKEN:-}"
WORKDIR=$(mktemp -d "${TMPDIR:-/tmp}/wave9-soak.XXXXXX")
cleanup() {
  rm -rf "$WORKDIR"
}
trap cleanup EXIT

login() {
  TOKEN=""
  if [[ -n "${RAYNU_TOKEN:-}" ]]; then
    TOKEN="$RAYNU_TOKEN"
    return 0
  fi
  if [[ -z "${RAYNU_USER:-}" || -z "${RAYNU_PASS:-}" ]]; then
    echo "set RAYNU_TOKEN, or RAYNU_USER and RAYNU_PASS" >&2
    return 1
  fi
  local body code
  body="$WORKDIR/login.body"
  umask 077
  printf '%s\n%s' "$RAYNU_USER" "$RAYNU_PASS" >"$WORKDIR/login.req"
  code=$(curl -sS --max-time 15 "${CURL_TLS[@]}" -o "$body" -w '%{http_code}' \
    -X POST --data-binary @"$WORKDIR/login.req" \
    "https://${HOST}/auth/login" || echo 000)
  rm -f "$WORKDIR/login.req"
  if [[ "$code" != "200" ]]; then
    echo "login HTTP $code" >&2
    return 1
  fi
  TOKEN=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("token",""))' "$body")
  if [[ -z "$TOKEN" ]]; then
    echo "login returned no token" >&2
    return 1
  fi
  return 0
}

last3() {
  local s="$1" n
  n=${#s}
  if [[ "$n" -le 3 ]]; then
    printf '%s' "$s"
  else
    printf '%s' "${s:$((n - 3)):3}"
  fi
}

http_get() {
  local path="$1" dest="$2" code
  code=$(curl -sS --max-time 15 "${CURL_TLS[@]}" -o "$dest" -w '%{http_code}' \
    -H "Authorization: Bearer ${TOKEN}" \
    "https://${HOST}${path}" || true)
  code=$(last3 "$code")
  if [[ "$code" != "200" && "$code" != "401" ]]; then
    code="000"
  fi
  if [[ "$code" == "401" ]]; then
    if login; then
      code=$(curl -sS --max-time 15 "${CURL_TLS[@]}" -o "$dest" -w '%{http_code}' \
        -H "Authorization: Bearer ${TOKEN}" \
        "https://${HOST}${path}" || true)
      code=$(last3 "$code")
      if [[ "$code" != "200" ]]; then
        code="000"
      fi
    else
      code="000"
    fi
  fi
  printf '%s' "$code"
}

guest_probe() {
  local dest="$1"
  if ssh -o BatchMode=yes -o ConnectTimeout=10 -o StrictHostKeyChecking=accept-new \
    "$GUEST" bash -s >"$dest" 2>"$WORKDIR/ssh.err" <<'EOS'
set -eu
home="$HOME"
up=$(awk '{print int($1)}' /proc/uptime)
now=$(date +%s)
pidf="$home/.raynu-soak-load.pid"
load=down
if [ -f "$pidf" ]; then
  pid=$(cat "$pidf" 2>/dev/null || true)
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
    load=ok
  fi
fi
probe="$home/.raynu-soak-probe.bin"
chk="$home/.raynu-soak-probe.chk"
dd if=/dev/urandom of="$probe" bs=1048576 count=1 status=none
sync
h1=$(sha256sum "$probe" | awk '{print $1}')
dd if="$probe" of="$chk" bs=1048576 count=1 status=none
sync
h2=$(sha256sum "$chk" | awk '{print $1}')
rm -f "$chk"
disk=err
if [ -n "$h1" ] && [ "$h1" = "$h2" ]; then
  disk=ok
fi
printf 'uptime_s=%s\nguest_unix=%s\nload=%s\ndisk=%s\n' "$up" "$now" "$load" "$disk"
EOS
  then
    return 0
  fi
  return 1
}

STOP=0
on_stop() {
  STOP=1
}
trap on_stop INT TERM

if ! login; then
  exit 1
fi

START=$(date +%s)
PREV_UP=""
: >"$OUT"

echo "soak log $OUT host=$HOST guest=$GUEST hours=$HOURS interval=${INTERVAL}s"

while [[ "$STOP" -eq 0 ]]; do
  NOW=$(date +%s)
  if py elapsed_done "$START" "$NOW" "$HOURS"; then
    break
  fi
  ELAPSED_H=$(py hours "$START" "$NOW")
  OV="$WORKDIR/overview.json"
  HW="$WORKDIR/hardware.json"
  GS="$WORKDIR/guests.json"
  GP="$WORKDIR/guest.txt"
  : >"$OV"; : >"$HW"; : >"$GS"; : >"$GP"
  C_OV=$(http_get /host/overview "$OV")
  C_HW=$(http_get /host/hardware "$HW")
  C_GS=$(http_get /perc/guests "$GS")
  py sample "$OV" "$HW" "$GS" >"$WORKDIR/parsed.txt" || true
  # shellcheck disable=SC1090
  clock_unix=0; redfish_ok=0; max_c=0; fans=0; psu_ok=0; psu_n=0; watts=0; events=0; guests_on=0
  while IFS='=' read -r key val; do
    case "$key" in
      clock_unix) clock_unix=$val ;;
      redfish_ok) redfish_ok=$val ;;
      max_c) max_c=$val ;;
      fans) fans=$val ;;
      psu_ok) psu_ok=$val ;;
      psu_n) psu_n=$val ;;
      watts) watts=$val ;;
      events) events=$val ;;
      guests_on) guests_on=$val ;;
    esac
  done <"$WORKDIR/parsed.txt"

  ssh_ok=0
  uptime_s=0
  guest_unix=0
  load=down
  disk=err
  reboot=0
  if guest_probe "$GP"; then
    ssh_ok=1
    while IFS='=' read -r key val; do
      case "$key" in
        uptime_s) uptime_s=$val ;;
        guest_unix) guest_unix=$val ;;
        load) load=$val ;;
        disk) disk=$val ;;
      esac
    done <"$GP"
    if [[ -n "$PREV_UP" && "$uptime_s" -lt "$PREV_UP" ]]; then
      reboot=1
    fi
    PREV_UP=$uptime_s
  fi
  MAC_UNIX=$(date +%s)
  drift_s=0
  if [[ "$ssh_ok" -eq 1 ]]; then
    drift_s=$(( MAC_UNIX - guest_unix ))
    if [[ "$drift_s" -lt 0 ]]; then
      drift_s=$(( -drift_s ))
    fi
  fi
  sample_ok=0
  if [[ "$C_OV" == "200" && "$C_HW" == "200" && "$C_GS" == "200" && "$ssh_ok" -eq 1 && "$disk" == "ok" ]]; then
    sample_ok=1
  fi
  rf_word=down
  if [[ "$redfish_ok" -eq 1 ]]; then
    rf_word=ok
  fi
  python3 -c 'import json,sys; json.dump({
    "elapsed_h": float(sys.argv[1]),
    "http_overview": int(sys.argv[2]),
    "http_hardware": int(sys.argv[3]) if sys.argv[3].isdigit() else 0,
    "http_guests": int(sys.argv[4]) if sys.argv[4].isdigit() else 0,
    "clock_unix": int(sys.argv[5]),
    "redfish_ok": sys.argv[6]=="1",
    "max_c": int(sys.argv[7]),
    "fans": int(sys.argv[8]),
    "psu_ok": int(sys.argv[9]),
    "psu_n": int(sys.argv[10]),
    "watts": int(sys.argv[11]),
    "events": int(sys.argv[12]),
    "guests_on": int(sys.argv[13]),
    "uptime_s": int(sys.argv[14]),
    "reboot": sys.argv[15]=="1",
    "drift_s": int(sys.argv[16]),
    "disk": sys.argv[17],
    "load": sys.argv[18],
    "ssh_ok": sys.argv[19]=="1",
    "sample_ok": sys.argv[20]=="1",
  }, sys.stdout); sys.stdout.write("\n")' \
    "$ELAPSED_H" "$C_OV" "$C_HW" "$C_GS" "$clock_unix" "$redfish_ok" \
    "$max_c" "$fans" "$psu_ok" "$psu_n" "$watts" "$events" "$guests_on" \
    "$uptime_s" "$reboot" "$drift_s" "$disk" "$load" "$ssh_ok" "$sample_ok" \
    >>"$OUT"
  printf '[H %s/%s] spa=%s rf=%s %sC %sW psu=%s/%s guest_up=%ss drift=%ss disk=%s load=%s\n' \
    "$ELAPSED_H" "$HOURS" "$C_OV" "$rf_word" "$max_c" "$watts" \
    "$psu_ok" "$psu_n" "$uptime_s" "$drift_s" "$disk" "$load"
  if [[ "$STOP" -eq 1 ]]; then
    break
  fi
  NOW=$(date +%s)
  if py elapsed_done "$START" "$NOW" "$HOURS"; then
    break
  fi
  sleep "$INTERVAL" || true
done

echo
echo "Wave 9 soak summary"
if py summary "$OUT" "$HOURS"; then
  exit 0
fi
exit 1
