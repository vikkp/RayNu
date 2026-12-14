# Wave 9 — 72-hour R640 soak (H3)

H3 lived on `ef68e1c6094e` / run `48376799739`. The record is
[`2026-12-13-ef68e1c6-wave-9-h3-soak-ok.md`](../evidence/r640/2026-12-13-ef68e1c6-wave-9-h3-soak-ok.md).
S1 is 68 of 68. Wave 10 is current. Planned tag `v0.1.9-wave9-closed` is not
pushed. GitHub Latest stays `v0.1.8-wave8-closed`. A rebuild of the tag
commit does not stamp `ef68e1c6094e`.

The single-guest baseline already ran on `build: sha=24b2ed35a90c run=47656182383`.
That record is [`2026-12-09-24b2ed35-wave-9-baseline-72h.md`](../evidence/r640/2026-12-09-24b2ed35-wave-9-baseline-72h.md).
It finished `bad=0` and does not close H3.

The combined EFI is booted: `build: sha=ef68e1c6094e run=48376799739`.
That stick is the tree that can run the two-guest Ubuntu + Alpine clock with the
core-0 heavy-event load. Do not reuse the `24b2ed35` baseline stick for that clock.
A host test, a nested boot, and this document do not print a soak marker.

## Before the clock starts

The boot that is up is `ef68e1c6094e`. On the Guests page, save iDRAC
**RAM-only** (Persist unchecked) with the real 64-hex SHA-256 pin of the
iDRAC leaf. COM2 must print `boot: F3 redfish ok` before the clock starts.
A sector left over from an older cleartext save is not this boot's credential.

Also on COM2:

- `boot: F4 hw topo dimms=4/24 ram_mib=65536 numa=2 slit=1`
- Ubuntu `raynusrv2` is running at 2 vCPUs, and Alpine is running at 1 vCPU

On the page, Overview shows the DIMM line, temperatures, fans, and both
power supplies. Both guest rows are running.

Turn NTP off on both guests and leave it off through hour 72.
`systemd-timesyncd`, `chrony` / `chronyd`, and `ntpd` stay inactive.
The observer is a wired host on `10.99.99.0/24`: the dedicated Ubuntu
Dell Latitude, or a Mac. On a Mac, start the session with
`caffeinate -dims` so the observer does not sleep. The Latitude does
not use `caffeinate`.

```bash
export RAYNU_USER='the operator name'
export RAYNU_PASS='the operator password'
./tools/wave9-soak-monitor.sh --self-test
```

`RAYNU_TOKEN` may be set instead of the name and password. The monitor
reads those variables and does not copy them into the JSONL log.

Run a 5-minute live dry run (`--hours 0.083 --interval 60`) after
`--self-test` and before the 72-hour clock. If that dry run is not clean,
do not start the 72 hours. Reset the JSONL when the real clock starts.

## Guest load

Each guest overwrites one status file in place. Neither file grows across
259,200 seconds. Nothing in these scripts writes under `/tmp`.

Ubuntu (2 vCPUs): one CPU-burn thread, one 1-second jitter thread, a
256 MiB touch, and a 4 MiB file rewritten, fsynced, and SHA-256 checked
about every 200 ms. Only the jitter thread writes the status file.

Save as `$HOME/raynu-soak-load.sh` on Ubuntu:

```bash
#!/bin/bash
set -u
echo $$ > "$HOME/.raynu-soak-load.pid"
bin="$HOME/.raynu-soak-load.bin"
dd if=/dev/urandom of="$bin" bs=1048576 count=4 status=none
exec python3 -u - "$bin" <<'PY'
import hashlib, os, sys, threading, time
path = sys.argv[1]
mem = bytearray(256 * 1024 * 1024)
stop = False
max_j = 0
stalls = 0

def publish():
    text = "max_jitter_ms=%d\nstalls_gt_2s=%d\n" % (max_j, stalls)
    dest = os.path.expanduser("~/.raynu-soak-jitter.txt")
    tmp = dest + ".tmp"
    with open(tmp, "w") as f:
        f.write(text)
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, dest)

def jitter():
    global max_j, stalls
    while not stop:
        t0 = time.monotonic()
        time.sleep(1.0)
        over_ms = int((time.monotonic() - t0 - 1.0) * 1000)
        if over_ms < 0:
            over_ms = 0
        if over_ms > max_j:
            max_j = over_ms
        if over_ms > 2000:
            stalls += 1
        publish()

def cpu_burn():
    i = 0
    x = 0
    while not stop:
        mem[i % len(mem)] = i & 0xFF
        i += 4096
        x = (x * 1103515245 + 12345) & 0x7FFFFFFF

threading.Thread(target=jitter, daemon=True).start()
threading.Thread(target=cpu_burn, daemon=True).start()
while True:
    blob = os.urandom(4 * 1024 * 1024)
    with open(path, "r+b") as f:
        f.seek(0)
        f.write(blob)
        f.flush()
        os.fsync(f.fileno())
    if os.path.getsize(path) != 4 * 1024 * 1024:
        raise SystemExit("load file changed size")
    digest = hashlib.sha256(blob).hexdigest()
    with open(path, "rb") as f:
        got = hashlib.sha256(f.read()).hexdigest()
    if got != digest:
        raise SystemExit("load file mismatch")
    time.sleep(0.2)
PY
```

Alpine (1 vCPU): one CPU loop, a 64 MiB touch, and a 1 MiB file rewritten,
synced, and SHA-256 checked. The 1-second jitter watchdog is its own
thread, so a slow `os.fsync` does not add into `over_ms`. The status
file is overwritten in place.

Save as `$HOME/raynu-soak-load.sh` on Alpine:

```bash
#!/bin/sh
set -u
echo $$ > "$HOME/.raynu-soak-load.pid"
bin="$HOME/.raynu-soak-load.bin"
dd if=/dev/urandom of="$bin" bs=1048576 count=1 2>/dev/null
exec python3 -u - "$bin" <<'PY'
import hashlib, os, sys, threading, time
path = sys.argv[1]
mem = bytearray(64 * 1024 * 1024)
max_j = 0
stalls = 0

def publish():
    dest = os.path.expanduser("~/.raynu-soak-jitter.txt")
    tmp = dest + ".tmp"
    with open(tmp, "w") as f:
        f.write("max_jitter_ms=%d\nstalls_gt_2s=%d\n" % (max_j, stalls))
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, dest)

def jitter():
    global max_j, stalls
    while True:
        t0 = time.monotonic()
        time.sleep(1.0)
        over_ms = int((time.monotonic() - t0 - 1.0) * 1000)
        if over_ms < 0:
            over_ms = 0
        if over_ms > max_j:
            max_j = over_ms
        if over_ms > 2000:
            stalls += 1
        publish()

threading.Thread(target=jitter, daemon=True).start()
i = 0
while True:
    mem[i % len(mem)] = i & 0xFF
    i += 4096
    if i % (1024 * 1024) == 0:
        blob = os.urandom(1 * 1024 * 1024)
        with open(path, "r+b") as f:
            f.seek(0)
            f.write(blob)
            f.flush()
            os.fsync(f.fileno())
        if os.path.getsize(path) != 1 * 1024 * 1024:
            raise SystemExit("load file changed size")
        digest = hashlib.sha256(blob).hexdigest()
        with open(path, "rb") as f:
            got = hashlib.sha256(f.read()).hexdigest()
        if got != digest:
            raise SystemExit("load file mismatch")
PY
```

```bash
chmod +x "$HOME/raynu-soak-load.sh"
nohup "$HOME/raynu-soak-load.sh" >"$HOME/raynu-soak-load.log" 2>&1 &
```

The disk files stay 4 MiB on Ubuntu and 1 MiB on Alpine. The jitter file
stays two lines.

## On the observer

The observer is either the wired Ubuntu Dell Latitude on
`10.99.99.0/24` or a Mac on that same switch. COM2 and the monitor are
two tmux sessions. COM2 is the SOL tee. The password for iDRAC stays in
`IDRAC_PASS` if you use SOL, and is not written here. On a Mac, start
`caffeinate -dims` before the tmux sessions. On the Latitude, leave the
machine awake on the wire and skip `caffeinate`.

```bash
# macOS only:
# caffeinate -dims &
tmux new-session -d -s wave9-com2 -- \
  ./tools/capture-idrac-serial.sh tee --out soak-wave9-com2.txt
tmux new-session -d -s wave9-mon -- \
  ./tools/wave9-soak-monitor.sh \
    --host 10.99.99.201:8443 \
    --guest vikkp@10.99.99.200 \
    --guest2 root@<alpine-ip> \
    --com2-log soak-wave9-com2.txt \
    --hours 72 \
    --interval 300 \
    --out soak-wave9.jsonl
```

`<alpine-ip>` is the address Alpine got on the guest network. `10.99.99.201` is the page, not Alpine.

Each sample, from the observer:

- `GET /host/overview`, `/host/hardware`, `/perc/guests`, `/audit/export.json`,
  and `/console/fb/0/0/0`, then `POST /host/hardware/poll`, each with
  `curl --max-time 15`
- SSH to both guests (`BatchMode`, `ConnectTimeout=10`,
  `ServerAliveInterval=5`): uptime, load PID, 1 MiB SHA-256 disk copy,
  raw drift versus the observer (each guest is timed as its own SSH
  returns), `dmesg` / `journalctl -k -b` new lines, the jitter file,
  and NTP still off. Each JSONL row stores `clock_unix`,
  `host_drift_s`, and `reasons`. A failing sample also prints `reasons`
  on the observer's stdout
- a fresh 4 MiB payload piped to each guest's `sha256sum`, so the `:39`
  path carries multi-megabyte TCP, not a 64-byte ping

Attach with `tmux attach -t wave9-mon`. A zero-watt sample is tagged
`watts=0` and counted as `watts_zero_n`. It is not hidden inside a minimum.

Ctrl-C prints the summary table and stops. The guest loads keep running
until you stop them.

The disk probe writes `$HOME/.raynu-soak-probe.bin` on the guest (ext4
on virtio-blk), then copies it once, checks SHA-256, and deletes the
copy. It does not use `/tmp`.

## Hour 72 — Wave 0 regression

Mark a row only from this soak's COM2 or the page. A host test does not
count. The filled list is
`docs/evidence/r640/2026-12-13-ef68e1c6-wave-9-h3-soak-ok.md`. C4 and the
post-soak B5 power-cycle were not re-run. A5 was not re-read.

While Ubuntu is still under load, stop Alpine and start it again. Ubuntu
must keep answering SSH, and its new `dmesg` lines must stay clear of the
stall patterns. Optionally carve and delete a small C4 disk during that
same window. Ubuntu staying up is the check. That stop/start is not a
guest failure.

| ID | What to see |
|----|-------------|
| A1, A2 | The same EFI is still the one that booted. The guest disk is still the installed tail. |
| A5 | Secure Boot is still the lab state you recorded before the soak. |
| A10 | The single binary is still the running hypervisor. |
| B1, B2, B3 | Both guests are still product guests on the one machine. |
| B5 | Autostart is still the saved choice if you power-cycle after the soak. Do that only when the 72 hours are done. |
| B6 | Alpine was stopped and started again while Ubuntu stayed up and kept answering SSH with no new stall lines. |
| C1, C2, C3, C5 | The PERC spare is still the datastore. The Ubuntu tail is still the disk that was running. |
| C4 | If a small disk was carved and deleted during the Alpine restart, Ubuntu's disk is unchanged. |
| C8 | A disk write from the guest is still readable after the probe. |
| D1, D2, D3 | Port 3 is still the page. Port 4 is still the guests. |
| D7, D9 | The guest addresses and the host address are still the ones saved before the soak. |
| E1, E2, E3, E4 | The page still loads over TLS with the operator certificate. |
| E6 | Sign-in still uses the operator account. |
| E11 | The browser display still shows a guest. The framebuffer fetch stayed non-empty. |
| E17 | The guest log and the host log are still separate. |
| F1, F2 | iDRAC SOL still shows COM2. The management NIC still leaves the APE lock with iDRAC. |
| F3, F4, F5 | Hardware on the page still matches the soak samples: DIMMs, NUMA, temperatures, fans, power supplies, and the audit events. `boot: F3 redfish ok` stayed the poll. |
| G1, G2, G4 | The audit export is still the chain the page serves. A soak sample is not itself an audit close. |

H3 is lived in
`docs/evidence/r640/2026-12-13-ef68e1c6-wave-9-h3-soak-ok.md`. C4 and the
post-soak B5 power-cycle were not re-run on that boot.
