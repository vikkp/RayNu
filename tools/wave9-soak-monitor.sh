#!/usr/bin/env bash
# Wave 9 (H3) soak monitor. Runs on the wired observer (Ubuntu Latitude or
# macOS). It does not run on the R640.
#
# Credentials stay in the environment. This script never writes
# RAYNU_PASS or RAYNU_TOKEN into the JSONL file or the summary.
#
#   RAYNU_HOST     host:port of the page, if --host is omitted
#   RAYNU_GUEST    Ubuntu user@ip, if --guest is omitted
#   RAYNU_GUEST2   Alpine user@ip, if --guest2 is omitted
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
GUEST2="${RAYNU_GUEST2:-}"
COM2_LOG=""
CACERT=""
SELF_TEST=0

usage() {
  cat <<'EOF'
usage: wave9-soak-monitor.sh [options]

  --host ip:port       page (or RAYNU_HOST), for example 10.99.99.201:8443
  --guest user@ip      Ubuntu SSH target (or RAYNU_GUEST)
  --guest2 user@ip     Alpine SSH target (or RAYNU_GUEST2)
  --com2-log path      soak-wave9-com2.txt from capture-idrac-serial.sh tee
  --hours N            duration, default 72
  --interval secs      pause between samples, default 300
  --out path           JSONL log, default soak-wave9-<UTC>.jsonl
  --cacert path        TLS CA file. Without it, curl uses -k
  --self-test          check the parser and exit. No network.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --host) HOST="${2:-}"; shift 2 ;;
    --guest) GUEST="${2:-}"; shift 2 ;;
    --guest2) GUEST2="${2:-}"; shift 2 ;;
    --com2-log) COM2_LOG="${2:-}"; shift 2 ;;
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
import json, re, sys
cmd = sys.argv[1]

DMESG_RE = re.compile(
    r"rcu_.*stall|soft lockup|hard LOCKUP|blocked for more than|hung_task|"
    r"clocksource.*unstable|Switching to clocksource|watchdog: BUG|"
    r"virtio.*timeout|I/O error"
)
B21_RE = re.compile(r"lock_wait_max_us=(\d+).*hold_max_us=(\d+)")

def b21_last(text):
    found = None
    for line in text.splitlines():
        if "boot: B21 cores" not in line:
            continue
        m = B21_RE.search(line)
        if m:
            found = (int(m.group(1)), int(m.group(2)))
    return found

def com2_bad(text):
    hits = []
    for line in text.splitlines():
        if "F3 redfish err=tls" in line:
            hits.append("tls")
        if "VM-entry/fetch failed" in line:
            hits.append("vm-entry")
        if "home-leave" in line:
            hits.append("home-leave")
        if "panic" in line and "drm panic" not in line:
            hits.append("panic")
    return hits

def judge(row):
    reasons = []
    for key in (
        "http_overview", "http_hardware", "http_guests",
        "http_audit", "http_fb", "http_poll",
    ):
        if int(row.get(key) or 0) != 200:
            reasons.append(key)
    if not row.get("audit_nonempty"):
        reasons.append("audit_empty")
    if not row.get("fb_nonempty"):
        reasons.append("fb_empty")
    if not row.get("redfish_ok"):
        reasons.append("redfish_ok")
    if int(row.get("psu_n") or 0) <= 0 or int(row.get("psu_ok") or 0) != int(row.get("psu_n") or 0):
        reasons.append("psu")
    if int(row.get("max_c") or 0) >= 85:
        reasons.append("max_c")
    if int(row.get("guests_on") or 0) != 2:
        reasons.append("guests_on")
    for g in ("g1", "g2"):
        if not row.get(g + "_ssh"):
            reasons.append(g + "_ssh")
        if row.get(g + "_disk") != "ok":
            reasons.append(g + "_disk")
        if row.get(g + "_load") != "ok":
            reasons.append(g + "_load")
        if row.get(g + "_reboot"):
            reasons.append(g + "_reboot")
        if int(row.get(g + "_dmesg_errs") or 0) != 0:
            reasons.append(g + "_dmesg")
        jv = row.get(g + "_jitter_ms")
        if jv is None or int(jv) > 2000:
            reasons.append(g + "_jitter")
        if int(row.get(g + "_stalls") or 0) != 0:
            reasons.append(g + "_stalls")
        if not row.get(g + "_ntp_off"):
            reasons.append(g + "_ntp")
        if row.get(g + "_clocksource") != "tsc":
            reasons.append(g + "_tsc")
    if not row.get("net_ok"):
        reasons.append("net")
    if not row.get("com2_ok"):
        reasons.append("com2")
    return (len(reasons) == 0, reasons)

if cmd == "judge":
    row = json.loads(sys.argv[2])
    ok, reasons = judge(row)
    print("sample_ok=%d" % (1 if ok else 0))
    print("reasons='%s'" % ",".join(reasons))
    sys.exit(0)
if cmd == "com2":
    path = sys.argv[2]
    offset = int(sys.argv[3])
    t0_lock = sys.argv[4]
    t0_hold = sys.argv[5]
    data = open(path, "rb").read()
    new = data[offset:].decode("utf-8", "replace")
    whole = data.decode("utf-8", "replace")
    last = b21_last(new) or b21_last(whole)
    lock = last[0] if last else 0
    hold = last[1] if last else 0
    if t0_lock == "-":
        t0_lock_i = lock
        t0_hold_i = hold
        baseline = True
    else:
        t0_lock_i = int(t0_lock)
        t0_hold_i = int(t0_hold)
        baseline = False
    bad = [] if baseline else com2_bad(new)
    ceiling = max(t0_lock_i, 2000000)
    ok = True
    if not last:
        ok = False
        bad.append("no-b21")
    if not baseline:
        if hold > t0_hold_i:
            ok = False
            bad.append("hold")
        if lock > ceiling:
            ok = False
            bad.append("lock")
        if bad:
            ok = False
    print("lock_wait_max_us=%d" % lock)
    print("hold_max_us=%d" % hold)
    print("lock_wait_max_us_t0=%d" % t0_lock_i)
    print("hold_max_us_t0=%d" % t0_hold_i)
    print("com2_ok=%d" % (1 if ok else 0))
    print("com2_bad=%s" % ",".join(bad))
    print("com2_off=%d" % len(data))
    sys.exit(0)
if cmd == "dmesg_count":
    text = sys.stdin.read()
    n = 0
    if text:
        n = text.count("\n")
        if not text.endswith("\n"):
            n += 1
    print(n)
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
    watts_zero = 0
    max_drift = 0
    max_host_drift = 0
    max_temp = 0
    rf_ok = 0
    elapsed = 0.0
    for r in rows:
        if r.get("sample_ok"):
            ok += 1
        if r.get("g1_reboot") or r.get("g2_reboot") or r.get("reboot"):
            reboots += 1
        if r.get("g1_disk", r.get("disk")) not in ("ok", "", None):
            disk_errs += 1
        if r.get("g2_disk") not in ("ok", "", None) and "g2_disk" in r:
            disk_errs += 1
        if int(r.get("watts") or 0) == 0:
            watts_zero += 1
        for key in ("g1_drift_s", "g2_drift_s", "drift_s"):
            try:
                max_drift = max(max_drift, abs(int(r.get(key) or 0)))
            except Exception:
                pass
        try:
            if r.get("host_drift_s") is not None:
                max_host_drift = max(max_host_drift, abs(int(r.get("host_drift_s"))))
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
    first = rows[0] if rows else {}
    last = rows[-1] if rows else {}
    complete = elapsed + 1e-6 >= hours
    passed = complete and total > 0 and reboots == 0 and disk_errs == 0 and ok == total
    def cell(row, key):
        if key not in row or row.get(key) is None:
            return ""
        return row.get(key)
    print("| field | value |")
    print("|---|---|")
    print("| elapsed_h | %.1f |" % elapsed)
    print("| samples_ok/total | %d/%d |" % (ok, total))
    print("| reboots | %d |" % reboots)
    print("| disk_errs | %d |" % disk_errs)
    print("| watts_zero_n | %d |" % watts_zero)
    print("| max_drift_s | %d |" % max_drift)
    print("| max_temp_c | %d |" % max_temp)
    print("| redfish_ok/total | %d/%d |" % (rf_ok, total))
    print("| ntp_off_g1_t0 | %s |" % cell(first, "g1_ntp_off"))
    print("| ntp_off_g2_t0 | %s |" % cell(first, "g2_ntp_off"))
    print("| ntp_off_g1_end | %s |" % cell(last, "g1_ntp_off"))
    print("| ntp_off_g2_end | %s |" % cell(last, "g2_ntp_off"))
    print("| drift_s_g1_t0 | %s |" % cell(first, "g1_drift_s"))
    print("| drift_s_g2_t0 | %s |" % cell(first, "g2_drift_s"))
    print("| drift_s_g1_end | %s |" % cell(last, "g1_drift_s"))
    print("| drift_s_g2_end | %s |" % cell(last, "g2_drift_s"))
    print("| clock_unix_t0 | %s |" % cell(first, "clock_unix"))
    print("| clock_unix_end | %s |" % cell(last, "clock_unix"))
    print("| host_drift_s_t0 | %s |" % cell(first, "host_drift_s"))
    print("| host_drift_s_end | %s |" % cell(last, "host_drift_s"))
    print("| max_host_drift_s | %d |" % max_host_drift)
    print("| reasons_end | %s |" % cell(last, "reasons"))
    print("| lock_wait_max_us_t0 | %s |" % cell(first, "lock_wait_max_us_t0"))
    print("| hold_max_us_t0 | %s |" % cell(first, "hold_max_us_t0"))
    print("| lock_wait_max_us | %s |" % cell(last, "lock_wait_max_us"))
    print("| hold_max_us | %s |" % cell(last, "hold_max_us"))
    print("| pass | %s |" % ("yes" if passed else "no"))
    sys.exit(0 if passed else 1)
if cmd == "self":
    good = {
        "http_overview": 200, "http_hardware": 200, "http_guests": 200,
        "http_audit": 200, "http_fb": 200, "http_poll": 200,
        "audit_nonempty": True, "fb_nonempty": True,
        "redfish_ok": True, "psu_ok": 2, "psu_n": 2, "max_c": 29,
        "guests_on": 2, "net_ok": True, "com2_ok": True,
    }
    for g in ("g1", "g2"):
        good[g + "_ssh"] = True
        good[g + "_disk"] = "ok"
        good[g + "_load"] = "ok"
        good[g + "_reboot"] = False
        good[g + "_dmesg_errs"] = 0
        good[g + "_jitter_ms"] = 40
        good[g + "_stalls"] = 0
        good[g + "_ntp_off"] = True
        good[g + "_clocksource"] = "tsc"
    ok, reasons = judge(good)
    assert ok and reasons == [], reasons
    zero = dict(good)
    zero["g1_jitter_ms"] = 0
    zero["g2_jitter_ms"] = 0
    ok, reasons = judge(zero)
    assert ok and reasons == [], reasons
    cases = [
        ("redfish_ok", False, "redfish_ok"),
        ("g1_load", "down", "g1_load"),
        ("g1_jitter_ms", 2500, "g1_jitter"),
        ("g1_dmesg_errs", 1, "g1_dmesg"),
        ("com2_ok", False, "com2"),
    ]
    for key, val, expect in cases:
        row = dict(good)
        row[key] = val
        ok, reasons = judge(row)
        assert (not ok) and reasons and expect in reasons, (key, reasons)
    text = "\n".join([
        "boot: B21 cores 0:[0.0] lock_wait_max_us=202211 hold_max_us=19893297 kicks=1/1",
        "simpledrm drm panic registration",
        "boot: F3 redfish err=tls",
        "boot: panic in vmexit",
        "VM-entry/fetch failed",
        "guest home-leave",
        "boot: B21 cores 0:[0.0] lock_wait_max_us=341000 hold_max_us=19893297 kicks=2/2",
        "boot: B21 cores 0:[0.0] lock_wait_max_us=2000001 hold_max_us=19893298 kicks=3/3",
    ])
    open("/tmp/wave9-self-com2.txt", "w").write(text + "\n")
    print("self-test ok")
    sys.exit(0)
if cmd == "elapsed_done":
    start = float(sys.argv[2])
    now = float(sys.argv[3])
    limit = float(sys.argv[4])
    if (now - start) >= limit * 3600.0:
        sys.exit(0)
    sys.exit(1)
if cmd == "hours":
    start = float(sys.argv[2])
    now = float(sys.argv[3])
    elapsed = (now - start) / 3600.0
    if elapsed < 0.0:
        elapsed = 0.0
    print("%.2f" % elapsed)
    sys.exit(0)
print("bad py command", file=sys.stderr)
sys.exit(2)
PY
}

# Stay unlatched until a sample actually parses a B21 line. An empty
# capture prints 0/0 with com2_ok=0 and must not become the ceiling.
maybe_latch_t0() {
  local cur_lock="$1" cur_hold="$2" ok="$3" lock_t0="$4" hold_t0="$5"
  if [[ "$cur_lock" == "-" && "$ok" == "1" ]]; then
    printf '%s %s\n' "$lock_t0" "$hold_t0"
  else
    printf '%s %s\n' "$cur_lock" "$cur_hold"
  fi
}

if [[ "$SELF_TEST" -eq 1 ]]; then
  py self
  tmp=$(mktemp)
  trap 'rm -f "$tmp" /tmp/wave9-self-com2.txt' EXIT
  py com2 /tmp/wave9-self-com2.txt 0 - - >"$tmp"
  grep -q 'lock_wait_max_us_t0=2000001' "$tmp"
  grep -q 'hold_max_us_t0=19893298' "$tmp"
  grep -q 'com2_ok=1' "$tmp"
  off=$(awk -F= '/^com2_off=/{print $2}' "$tmp")
  # New bytes: a harmless B21 under the 2s ceiling, then a hold increase,
  # a lock over 2s, and the forbidden lines.
  printf '%s\n' \
    'boot: B21 cores 0:[0.0] lock_wait_max_us=400000 hold_max_us=19893298 kicks=4/4' \
    >"$tmp.extra"
  cat /tmp/wave9-self-com2.txt "$tmp.extra" >"$tmp.log"
  py com2 "$tmp.log" "$off" 2000001 19893298 >"$tmp.mid"
  grep -q 'com2_ok=1' "$tmp.mid"
  printf '%s\n' \
    'boot: B21 cores 0:[0.0] lock_wait_max_us=400000 hold_max_us=19893299 kicks=5/5' \
    >>"$tmp.log"
  py com2 "$tmp.log" "$off" 2000001 19893298 >"$tmp.bad"
  grep -q 'com2_ok=0' "$tmp.bad"
  grep -q 'hold' "$tmp.bad"
  printf '%s\n' \
    'boot: B21 cores 0:[0.0] lock_wait_max_us=2000001 hold_max_us=19893298 kicks=6/6' \
    'boot: F3 redfish err=tls' \
    'boot: panic host' \
    'VM-entry/fetch failed' \
    'unexpected home-leave' \
    >"$tmp.only"
  cat /tmp/wave9-self-com2.txt "$tmp.only" >"$tmp.log2"
  py com2 "$tmp.log2" "$off" 202211 19893297 >"$tmp.bad2"
  grep -q 'com2_ok=0' "$tmp.bad2"
  grep -q 'lock' "$tmp.bad2"
  grep -q 'tls' "$tmp.bad2"
  grep -q 'panic' "$tmp.bad2"
  grep -q 'vm-entry' "$tmp.bad2"
  grep -q 'home-leave' "$tmp.bad2"
  # drm panic alone, after t0, is the framebuffer helper name.
  printf '%s\n' 'simpledrm drm panic registration' >"$tmp.drm"
  cat /tmp/wave9-self-com2.txt "$tmp.drm" >"$tmp.log3"
  py com2 "$tmp.log3" "$off" 2000001 19893298 >"$tmp.drmout"
  grep -q 'com2_ok=1' "$tmp.drmout"
  # Sample 0 is a fresh capture with no B21 line. The ceiling stays
  # unlatched. Sample 1 sees the first real line and latches it.
  : >"$tmp.fresh"
  py com2 "$tmp.fresh" 0 - - >"$tmp.s0"
  grep -q 'com2_ok=0' "$tmp.s0"
  grep -q 'no-b21' "$tmp.s0"
  read -r latched_lock latched_hold < <(maybe_latch_t0 - - 0 0 0)
  test "$latched_lock" = "-"
  test "$latched_hold" = "-"
  printf '%s\n' \
    'boot: B21 cores 0:[0.0] lock_wait_max_us=202211 hold_max_us=19893297 kicks=1/1' \
    >"$tmp.fresh"
  py com2 "$tmp.fresh" 0 "$latched_lock" "$latched_hold" >"$tmp.s1"
  grep -q 'com2_ok=1' "$tmp.s1"
  grep -q 'lock_wait_max_us=202211' "$tmp.s1"
  grep -q 'hold_max_us=19893297' "$tmp.s1"
  read -r latched_lock latched_hold < <(maybe_latch_t0 - - 1 202211 19893297)
  test "$latched_lock" = "202211"
  test "$latched_hold" = "19893297"
  read -r latched_lock latched_hold < <(maybe_latch_t0 202211 19893297 1 341000 19900000)
  test "$latched_lock" = "202211"
  test "$latched_hold" = "19893297"
  cat >"$tmp.jsonl" <<'EOF'
{"elapsed_h":0.0,"sample_ok":true,"watts":0,"g1_reboot":false,"g2_reboot":false,"g1_disk":"ok","g2_disk":"ok","g1_drift_s":1,"g2_drift_s":2,"g1_ntp_off":true,"g2_ntp_off":true,"lock_wait_max_us_t0":202211,"hold_max_us_t0":19893297,"lock_wait_max_us":202211,"hold_max_us":19893297,"redfish_ok":true,"max_c":23,"clock_unix":1796565836,"host_drift_s":1,"reasons":""}
{"elapsed_h":0.1,"sample_ok":false,"watts":166,"g1_reboot":false,"g2_reboot":false,"g1_disk":"ok","g2_disk":"ok","g1_drift_s":25,"g2_drift_s":4,"g1_ntp_off":true,"g2_ntp_off":true,"lock_wait_max_us_t0":202211,"hold_max_us_t0":19893297,"lock_wait_max_us":341000,"hold_max_us":19893297,"redfish_ok":false,"max_c":24,"clock_unix":1796565900,"host_drift_s":2,"reasons":"redfish_ok"}
EOF
  py summary "$tmp.jsonl" 72 >"$tmp.sum" || true
  grep -q '| watts_zero_n | 1 |' "$tmp.sum"
  grep -q '| lock_wait_max_us_t0 | 202211 |' "$tmp.sum"
  grep -q '| hold_max_us | 19893297 |' "$tmp.sum"
  grep -q '| clock_unix_t0 | 1796565836 |' "$tmp.sum"
  grep -q '| host_drift_s_t0 | 1 |' "$tmp.sum"
  grep -q '| host_drift_s_end | 2 |' "$tmp.sum"
  grep -q '| max_host_drift_s | 2 |' "$tmp.sum"
  grep -q '| reasons_end | redfish_ok |' "$tmp.sum"
  # 899s is under 0.25 h. 900s is exactly due. A backwards clock prints 0.00.
  if py elapsed_done 1000 1899 0.25; then
    echo "elapsed_done should stay running under 0.25h" >&2
    exit 1
  fi
  if ! py elapsed_done 1000 1900 0.25; then
    echo "elapsed_done should finish at 0.25h" >&2
    exit 1
  fi
  if py elapsed_done 0 0 72; then
    echo "elapsed_done should stay running at t=0" >&2
    exit 1
  fi
  test "$(py hours 1000 1900)" = "0.25"
  test "$(py hours 0 5400)" = "1.50"
  test "$(py hours 5000 4000)" = "0.00"
  echo "wave9 soak self-test passed"
  exit 0
fi

if [[ -z "$HOST" || -z "$GUEST" || -z "$GUEST2" || -z "$COM2_LOG" ]]; then
  echo "--host, --guest, --guest2, and --com2-log are required" >&2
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

SSH_BASE=(
  -o BatchMode=yes
  -o ConnectTimeout=10
  -o ServerAliveInterval=5
  -o StrictHostKeyChecking=accept-new
)

TOKEN="${RAYNU_TOKEN:-}"
WORKDIR=$(mktemp -d "${TMPDIR:-/tmp}/wave9-soak.XXXXXX")
cleanup() {
  rm -rf "$WORKDIR"
}
trap cleanup EXIT

write_token() {
  TOKEN="$1"
  umask 077
  printf '%s' "$1" >"$WORKDIR/token"
}

login() {
  TOKEN=""
  if [[ -n "${RAYNU_TOKEN:-}" ]]; then
    write_token "$RAYNU_TOKEN"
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
  write_token "$TOKEN"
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

http_call() {
  local method="$1" path="$2" dest="$3" code token
  token=""
  if [[ -f "$WORKDIR/token" ]]; then
    token=$(cat "$WORKDIR/token")
  fi
  code=$(curl -sS --max-time 15 "${CURL_TLS[@]}" -o "$dest" -w '%{http_code}' \
    -X "$method" -H "Authorization: Bearer ${token}" \
    "https://${HOST}${path}" || true)
  code=$(last3 "$code")
  if [[ "$code" == "401" ]]; then
    if login; then
      token=$(cat "$WORKDIR/token")
      code=$(curl -sS --max-time 15 "${CURL_TLS[@]}" -o "$dest" -w '%{http_code}' \
        -X "$method" -H "Authorization: Bearer ${token}" \
        "https://${HOST}${path}" || true)
      code=$(last3 "$code")
    fi
  fi
  if [[ ! "$code" =~ ^[0-9]{3}$ ]]; then
    code="000"
  fi
  printf '%s' "$code"
}

guest_probe() {
  local who="$1" dest="$2" base="$3" kind="$4"
  if ssh "${SSH_BASE[@]}" "$who" \
    "DMESG_BASE=$base KIND=$kind sh -s" >"$dest" 2>"$WORKDIR/ssh.err" <<'EOS'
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
dd if=/dev/urandom of="$probe" bs=1048576 count=1 2>/dev/null
sync
h1=$(sha256sum "$probe" | awk '{print $1}')
dd if="$probe" of="$chk" bs=1048576 count=1 2>/dev/null
sync
h2=$(sha256sum "$chk" | awk '{print $1}')
rm -f "$chk"
disk=err
if [ -n "$h1" ] && [ "$h1" = "$h2" ]; then
  disk=ok
fi
cs=$(cat /sys/devices/system/clocksource/clocksource0/current_clocksource 2>/dev/null || echo missing)
ntp_off=1
if command -v systemctl >/dev/null 2>&1; then
  for unit in systemd-timesyncd chrony chronyd ntpd; do
    st=$(systemctl is-active "$unit" 2>/dev/null || true)
    if [ "$st" = "active" ]; then
      ntp_off=0
    fi
  done
elif pgrep -x ntpd >/dev/null 2>&1 || pgrep -x chronyd >/dev/null 2>&1; then
  ntp_off=0
fi
jit="$home/.raynu-soak-jitter.txt"
max_jitter_ms=999999
stalls_gt_2s=1
if [ -f "$jit" ]; then
  max_jitter_ms=$(sed -n 's/^max_jitter_ms=//p' "$jit" | head -1)
  stalls_gt_2s=$(sed -n 's/^stalls_gt_2s=//p' "$jit" | head -1)
  [ -n "$max_jitter_ms" ] || max_jitter_ms=999999
  [ -n "$stalls_gt_2s" ] || stalls_gt_2s=1
fi
pat='rcu_.*stall|soft lockup|hard LOCKUP|blocked for more than|hung_task|clocksource.*unstable|Switching to clocksource|watchdog: BUG|virtio.*timeout|I/O error'
log=""
if [ "${KIND:-alpine}" = "ubuntu" ] && command -v journalctl >/dev/null 2>&1; then
  log=$(journalctl -k -b --no-pager -o cat 2>/dev/null || true)
fi
if [ -z "$log" ]; then
  log=$(sudo -n dmesg 2>/dev/null || dmesg 2>/dev/null || true)
fi
dmesg_n=$(printf '%s\n' "$log" | wc -l | awk '{print $1}')
base=${DMESG_BASE:-0}
if [ "$base" -le 0 ]; then
  dmesg_errs=0
else
  dmesg_errs=$(printf '%s\n' "$log" | awk -v b="$base" 'NR>b' | grep -Eic "$pat" || true)
  [ -n "$dmesg_errs" ] || dmesg_errs=0
fi
if [ "$dmesg_n" -lt 5 ]; then
  dmesg_errs=1
fi
printf 'uptime_s=%s\nguest_unix=%s\nload=%s\ndisk=%s\nclocksource=%s\nntp_off=%s\nmax_jitter_ms=%s\nstalls_gt_2s=%s\ndmesg_n=%s\ndmesg_errs=%s\n' \
  "$up" "$now" "$load" "$disk" "$cs" "$ntp_off" "$max_jitter_ms" "$stalls_gt_2s" "$dmesg_n" "$dmesg_errs"
EOS
  then
    return 0
  fi
  return 1
}

net_transfer() {
  local blob="$WORKDIR/xfer.bin" digest got1 got2 t0 t1
  python3 -c 'import os,sys; sys.stdout.buffer.write(os.urandom(4*1024*1024))' >"$blob"
  digest=$(python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$blob")
  t0=$(date +%s)
  got1=$(ssh "${SSH_BASE[@]}" "$GUEST" sha256sum <"$blob" | awk '{print $1}' || true)
  got2=$(ssh "${SSH_BASE[@]}" "$GUEST2" sha256sum <"$blob" | awk '{print $1}' || true)
  t1=$(date +%s)
  NET_SECS=$(( t1 - t0 ))
  if [[ "$NET_SECS" -lt 1 ]]; then
    NET_SECS=1
  fi
  # 8 MiB crosses :39: Mac to Ubuntu and Mac to Alpine.
  NET_MIB_S=$(( 8 / NET_SECS ))
  if [[ "$got1" == "$digest" && "$got2" == "$digest" ]]; then
    NET_OK=1
  else
    NET_OK=0
  fi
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
PREV1=""
PREV2=""
BASE1=0
BASE2=0
COM2_OFF=0
T0_LOCK="-"
T0_HOLD="-"
: >"$OUT"

echo "soak log $OUT host=$HOST ubuntu=$GUEST alpine=$GUEST2 com2=$COM2_LOG hours=$HOURS interval=${INTERVAL}s"

while [[ "$STOP" -eq 0 ]]; do
  NOW=$(date +%s)
  if py elapsed_done "$START" "$NOW" "$HOURS"; then
    break
  fi
  ELAPSED_H=$(py hours "$START" "$NOW")
  OV="$WORKDIR/overview.json"
  HW="$WORKDIR/hardware.json"
  GS="$WORKDIR/guests.json"
  AU="$WORKDIR/audit.json"
  FB="$WORKDIR/fb.bin"
  PO="$WORKDIR/poll.json"
  : >"$OV"; : >"$HW"; : >"$GS"; : >"$AU"; : >"$FB"; : >"$PO"
  C_OV=$(http_call GET /host/overview "$OV")
  OBS_OV=$(date +%s)
  C_HW=$(http_call GET /host/hardware "$HW")
  C_GS=$(http_call GET /perc/guests "$GS")
  C_AU=$(http_call GET /audit/export.json "$AU")
  C_FB=$(http_call GET /console/fb/0/0/0 "$FB")
  C_PO=$(http_call POST /host/hardware/poll "$PO")
  audit_nonempty=0
  fb_nonempty=0
  if [[ "$C_AU" == "200" ]] && python3 -c 'import json,sys; p=sys.argv[1]; d=open(p,"rb").read(); json.loads(d); assert len(d)>2' "$AU" 2>/dev/null; then
    audit_nonempty=1
  fi
  if [[ "$C_FB" == "200" && -s "$FB" ]]; then
    fb_nonempty=1
  fi
  clock_unix=0; redfish_ok=0; max_c=0; fans=0; psu_ok=0; psu_n=0; watts=0; events=0; guests_on=0
  python3 -c '
import json,sys
def load(p):
    try:
        return json.load(open(p))
    except Exception:
        return {}
overview, hardware, guests = load(sys.argv[1]), load(sys.argv[2]), load(sys.argv[3])
clock = overview.get("clock") if isinstance(overview, dict) else {}
if not isinstance(clock, dict):
    clock = {}
rf = hardware.get("redfish") if isinstance(hardware, dict) else {}
if not isinstance(rf, dict):
    rf = {}
temps=[]
for t in rf.get("temps") or []:
    if isinstance(t, dict):
        try: temps.append(int(t.get("c") or 0))
        except Exception: temps.append(0)
fans = rf.get("fans") or []
psus = rf.get("psus") or []
psu_ok=0
for p in psus:
    if isinstance(p, dict) and p.get("present") and p.get("health")=="ok":
        psu_ok += 1
events = hardware.get("events") if isinstance(hardware, dict) else []
if not isinstance(events, list):
    events=[]
text=json.dumps(guests)
running=text.count("\"state\":\"running\"")+text.count("\"state\": \"running\"")
unix=clock.get("unix")
try: unix=int(unix) if unix is not None else 0
except Exception: unix=0
watts=rf.get("watts") or 0
try: watts=int(watts)
except Exception: watts=0
print("clock_unix=%d"%unix)
print("redfish_ok=%d"%(1 if rf.get("ok") is True else 0))
print("max_c=%d"%(max(temps) if temps else 0))
print("fans=%d"%(len(fans) if isinstance(fans, list) else 0))
print("psu_ok=%d"%psu_ok)
print("psu_n=%d"%(len(psus) if isinstance(psus, list) else 0))
print("watts=%d"%watts)
print("events=%d"%len(events))
print("guests_on=%d"%running)
' "$OV" "$HW" "$GS" >"$WORKDIR/parsed.txt" || true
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

  probe_one() {
    local who="$1" dest="$2" base="$3" kind="$4"
    local ssh_ok=0 up=0 gunix=0 load=down disk=err cs=missing ntp=0 jit=999999 stalls=1 dn=0 de=0 obs=0
    if guest_probe "$who" "$dest" "$base" "$kind"; then
      obs=$(date +%s)
      ssh_ok=1
      while IFS='=' read -r key val; do
        case "$key" in
          uptime_s) up=$val ;;
          guest_unix) gunix=$val ;;
          load) load=$val ;;
          disk) disk=$val ;;
          clocksource) cs=$val ;;
          ntp_off) ntp=$val ;;
          max_jitter_ms) jit=$val ;;
          stalls_gt_2s) stalls=$val ;;
          dmesg_n) dn=$val ;;
          dmesg_errs) de=$val ;;
        esac
      done <"$dest"
    else
      obs=$(date +%s)
    fi
    printf '%s %s %s %s %s %s %s %s %s %s %s %s\n' \
      "$ssh_ok" "$up" "$gunix" "$load" "$disk" "$cs" "$ntp" "$jit" "$stalls" "$dn" "$de" "$obs"
  }

  read -r g1_ssh g1_up g1_unix g1_load g1_disk g1_cs g1_ntp g1_jit g1_stalls g1_dn g1_de g1_obs < <(probe_one "$GUEST" "$WORKDIR/g1.txt" "$BASE1" ubuntu)
  read -r g2_ssh g2_up g2_unix g2_load g2_disk g2_cs g2_ntp g2_jit g2_stalls g2_dn g2_de g2_obs < <(probe_one "$GUEST2" "$WORKDIR/g2.txt" "$BASE2" alpine)
  if [[ "$BASE1" -eq 0 && "$g1_dn" -gt 0 ]]; then
    BASE1=$g1_dn
  fi
  if [[ "$BASE2" -eq 0 && "$g2_dn" -gt 0 ]]; then
    BASE2=$g2_dn
  fi
  g1_reboot=0
  g2_reboot=0
  if [[ -n "$PREV1" && "$g1_ssh" -eq 1 && "$g1_up" -lt "$PREV1" ]]; then
    g1_reboot=1
  fi
  if [[ -n "$PREV2" && "$g2_ssh" -eq 1 && "$g2_up" -lt "$PREV2" ]]; then
    g2_reboot=1
  fi
  if [[ "$g1_ssh" -eq 1 ]]; then PREV1=$g1_up; fi
  if [[ "$g2_ssh" -eq 1 ]]; then PREV2=$g2_up; fi

  g1_drift=0
  g2_drift=0
  if [[ "$g1_ssh" -eq 1 ]]; then
    g1_drift=$(( g1_obs - g1_unix ))
  fi
  if [[ "$g2_ssh" -eq 1 ]]; then
    g2_drift=$(( g2_obs - g2_unix ))
  fi
  host_drift=$(( OBS_OV - clock_unix ))

  NET_OK=0
  NET_MIB_S=0
  net_transfer

  if [[ ! -f "$COM2_LOG" ]]; then
    : >"$WORKDIR/com2.none"
    printf 'lock_wait_max_us=0\nhold_max_us=0\nlock_wait_max_us_t0=0\nhold_max_us_t0=0\ncom2_ok=0\ncom2_off=%s\n' "$COM2_OFF" >"$WORKDIR/com2.txt"
  else
    py com2 "$COM2_LOG" "$COM2_OFF" "$T0_LOCK" "$T0_HOLD" >"$WORKDIR/com2.txt"
  fi
  lock_wait=0; hold_us=0; lock_t0=0; hold_t0=0; com2_ok=0
  while IFS='=' read -r key val; do
    case "$key" in
      lock_wait_max_us) lock_wait=$val ;;
      hold_max_us) hold_us=$val ;;
      lock_wait_max_us_t0) lock_t0=$val ;;
      hold_max_us_t0) hold_t0=$val ;;
      com2_ok) com2_ok=$val ;;
      com2_off) COM2_OFF=$val ;;
    esac
  done <"$WORKDIR/com2.txt"
  read -r T0_LOCK T0_HOLD < <(maybe_latch_t0 "$T0_LOCK" "$T0_HOLD" "$com2_ok" "$lock_t0" "$hold_t0")

  sample_ok=0
  reasons=""
  eval "$(py judge "$(python3 -c '
import json,sys
print(json.dumps({
 "http_overview": int(sys.argv[1]),
 "http_hardware": int(sys.argv[2]),
 "http_guests": int(sys.argv[3]),
 "http_audit": int(sys.argv[4]),
 "http_fb": int(sys.argv[5]),
 "http_poll": int(sys.argv[6]),
 "audit_nonempty": sys.argv[7]=="1",
 "fb_nonempty": sys.argv[8]=="1",
 "redfish_ok": sys.argv[9]=="1",
 "psu_ok": int(sys.argv[10]),
 "psu_n": int(sys.argv[11]),
 "max_c": int(sys.argv[12]),
 "guests_on": int(sys.argv[13]),
 "g1_ssh": sys.argv[14]=="1",
 "g2_ssh": sys.argv[15]=="1",
 "g1_disk": sys.argv[16],
 "g2_disk": sys.argv[17],
 "g1_load": sys.argv[18],
 "g2_load": sys.argv[19],
 "g1_reboot": sys.argv[20]=="1",
 "g2_reboot": sys.argv[21]=="1",
 "g1_dmesg_errs": int(sys.argv[22]),
 "g2_dmesg_errs": int(sys.argv[23]),
 "g1_jitter_ms": int(sys.argv[24]),
 "g2_jitter_ms": int(sys.argv[25]),
 "g1_stalls": int(sys.argv[26]),
 "g2_stalls": int(sys.argv[27]),
 "g1_ntp_off": sys.argv[28]=="1",
 "g2_ntp_off": sys.argv[29]=="1",
 "g1_clocksource": sys.argv[30],
 "g2_clocksource": sys.argv[31],
 "net_ok": sys.argv[32]=="1",
 "com2_ok": sys.argv[33]=="1",
}))
' "$C_OV" "$C_HW" "$C_GS" "$C_AU" "$C_FB" "$C_PO" \
    "$audit_nonempty" "$fb_nonempty" "$redfish_ok" "$psu_ok" "$psu_n" "$max_c" "$guests_on" \
    "$g1_ssh" "$g2_ssh" "$g1_disk" "$g2_disk" "$g1_load" "$g2_load" "$g1_reboot" "$g2_reboot" \
    "$g1_de" "$g2_de" "$g1_jit" "$g2_jit" "$g1_stalls" "$g2_stalls" "$g1_ntp" "$g2_ntp" \
    "$g1_cs" "$g2_cs" "$NET_OK" "$com2_ok")")"
  watts_tag=""
  if [[ "$watts" -eq 0 ]]; then
    watts_tag=" watts=0"
  fi
  python3 -c 'import json,sys; json.dump({
    "elapsed_h": float(sys.argv[1]),
    "http_overview": int(sys.argv[2]) if sys.argv[2].isdigit() else 0,
    "http_hardware": int(sys.argv[3]) if sys.argv[3].isdigit() else 0,
    "http_guests": int(sys.argv[4]) if sys.argv[4].isdigit() else 0,
    "http_audit": int(sys.argv[5]) if sys.argv[5].isdigit() else 0,
    "http_fb": int(sys.argv[6]) if sys.argv[6].isdigit() else 0,
    "http_poll": int(sys.argv[7]) if sys.argv[7].isdigit() else 0,
    "redfish_ok": sys.argv[8]=="1",
    "max_c": int(sys.argv[9]),
    "psu_ok": int(sys.argv[10]),
    "psu_n": int(sys.argv[11]),
    "watts": int(sys.argv[12]),
    "guests_on": int(sys.argv[13]),
    "g1_uptime_s": int(sys.argv[14]),
    "g2_uptime_s": int(sys.argv[15]),
    "g1_reboot": sys.argv[16]=="1",
    "g2_reboot": sys.argv[17]=="1",
    "g1_drift_s": int(sys.argv[18]),
    "g2_drift_s": int(sys.argv[19]),
    "g1_disk": sys.argv[20],
    "g2_disk": sys.argv[21],
    "g1_load": sys.argv[22],
    "g2_load": sys.argv[23],
    "g1_dmesg_errs": int(sys.argv[24]),
    "g2_dmesg_errs": int(sys.argv[25]),
    "g1_jitter_ms": int(sys.argv[26]),
    "g2_jitter_ms": int(sys.argv[27]),
    "g1_ntp_off": sys.argv[28]=="1",
    "g2_ntp_off": sys.argv[29]=="1",
    "net_ok": sys.argv[30]=="1",
    "net_mib_s": int(sys.argv[31]),
    "lock_wait_max_us": int(sys.argv[32]),
    "hold_max_us": int(sys.argv[33]),
    "lock_wait_max_us_t0": None if sys.argv[34] == "-" else int(sys.argv[34]),
    "hold_max_us_t0": None if sys.argv[35] == "-" else int(sys.argv[35]),
    "com2_ok": sys.argv[36]=="1",
    "sample_ok": sys.argv[37]=="1",
    "reasons": sys.argv[38],
    "clock_unix": int(sys.argv[39]),
    "host_drift_s": int(sys.argv[40]),
  }, sys.stdout); sys.stdout.write("\n")' \
    "$ELAPSED_H" "$C_OV" "$C_HW" "$C_GS" "$C_AU" "$C_FB" "$C_PO" \
    "$redfish_ok" "$max_c" "$psu_ok" "$psu_n" "$watts" "$guests_on" \
    "$g1_up" "$g2_up" "$g1_reboot" "$g2_reboot" "$g1_drift" "$g2_drift" \
    "$g1_disk" "$g2_disk" "$g1_load" "$g2_load" "$g1_de" "$g2_de" \
    "$g1_jit" "$g2_jit" "$g1_ntp" "$g2_ntp" "$NET_OK" "$NET_MIB_S" \
    "$lock_wait" "$hold_us" "$T0_LOCK" "$T0_HOLD" "$com2_ok" "$sample_ok" \
    "$reasons" "$clock_unix" "$host_drift" \
    >>"$OUT"
  reason_tag=""
  if [[ "$sample_ok" == "0" ]]; then
    reason_tag=" reasons=${reasons}"
  fi
  printf '[H %s/%s] spa=%s/%s/%s/%s/%s/%s rf=%s %sC %sW psu=%s/%s g=%s disk=%s/%s load=%s/%s jitter=%s/%s dmesg=%s/%s net=%s com2=%s%s%s\n' \
    "$ELAPSED_H" "$HOURS" "$C_OV" "$C_HW" "$C_GS" "$C_AU" "$C_FB" "$C_PO" \
    "$redfish_ok" "$max_c" "$watts" "$psu_ok" "$psu_n" "$guests_on" \
    "$g1_disk" "$g2_disk" "$g1_load" "$g2_load" "$g1_jit" "$g2_jit" \
    "$g1_de" "$g2_de" "$NET_OK" "$com2_ok" "$watts_tag" "$reason_tag"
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
