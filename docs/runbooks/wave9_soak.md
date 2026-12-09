# Wave 9 — 72-hour R640 soak (H3)

H3 is in flight on `cursor/wave-9-soak-prep` (PR #450). This runbook does not close it.
GitHub Latest stays `v0.1.8-wave8-closed`.

The single-guest baseline already ran on `build: sha=24b2ed35a90c run=47656182383`.
That record is [`2026-12-09-24b2ed35-wave-9-baseline-72h.md`](../evidence/r640/2026-12-09-24b2ed35-wave-9-baseline-72h.md).
It does not close H3.

The soak that can close H3 is a new flash. Build it from PR #454 plus this
branch after #454 has passed on the R640 and merged, and after this branch
has been rebased onto that `main`. Flash that combined EFI before the
two-guest Ubuntu + Alpine clock with the core-0 heavy-event load. Do not
reuse the baseline stick for that clock.

A host test, a nested boot, and this document do not print a soak marker.

## Before the clock starts

On COM2 from the boot that is still up:

- `boot: F4 hw topo dimms=4/24 ram_mib=65536 numa=2 slit=1`
- `boot: F3 idrac rd lba=6190268887` and, after that, a poll that does not
  ask for the iDRAC password again (`boot: F3 redfish ok`)
- Ubuntu `raynusrv2` is the running guest, at 2 vCPUs

On the page, Overview shows the DIMM line, temperatures, fans, and both
power supplies. The guest row is running.

Export the page login in the shell that will start the monitor. Do not
write the password into a file in the repo.

```bash
export RAYNU_USER='the operator name'
export RAYNU_PASS='the operator password'
```

`RAYNU_TOKEN` may be set instead of the name and password. The monitor
reads those variables and does not copy them into the JSONL log.

## Guest load

On the guest, as the SSH user, save this as `$HOME/raynu-soak-load.sh`
and run it. The file it rewrites is 4 MiB and stays 4 MiB. The memory
touch is 256 MiB. Nothing in this script writes under `/tmp`.

```bash
#!/bin/bash
set -u
echo $$ > "$HOME/.raynu-soak-load.pid"
bin="$HOME/.raynu-soak-load.bin"
dd if=/dev/urandom of="$bin" bs=1048576 count=4 status=none
exec python3 -u - "$bin" <<'PY'
import hashlib, os, sys, time
path = sys.argv[1]
mem = bytearray(256 * 1024 * 1024)
i = 0
while True:
    mem[i % len(mem)] = i & 0xFF
    i += 4096
    if i % (8 * 1024 * 1024) == 0:
        x = 0
        for _ in range(200000):
            x = (x * 1103515245 + 12345) & 0x7FFFFFFF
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
        time.sleep(1)
PY
```

```bash
chmod +x "$HOME/raynu-soak-load.sh"
nohup "$HOME/raynu-soak-load.sh" >"$HOME/raynu-soak-load.log" 2>&1 &
```

The two vCPUs are the guest's. This one process is the load. It does not
fill the 10 GiB disk.

## On the Mac

COM2 and the monitor are two tmux sessions. COM2 is the paste or SOL tee
you already use. The password for iDRAC stays in `IDRAC_PASS` if you use
SOL, and is not written here.

```bash
tmux new-session -d -s wave9-com2 -- \
  ./tools/capture-idrac-serial.sh tee --out soak-wave9-com2.txt
tmux new-session -d -s wave9-mon -- \
  ./tools/wave9-soak-monitor.sh \
    --host 10.99.99.201:8443 \
    --guest vikkp@10.99.99.200 \
    --hours 72 \
    --interval 300 \
    --out soak-wave9.jsonl
```

Attach with `tmux attach -t wave9-mon`. A sample line looks like:

```text
[H 00.5/72.0] spa=200 rf=ok 29C 177W psu=2/2 guest_up=1802s drift=0s disk=ok load=ok
```

Ctrl-C prints the summary table and stops. The guest load keeps running
until you stop it.

The disk probe writes `$HOME/.raynu-soak-probe.bin` on the guest (ext4
on virtio-blk), then copies it once, checks SHA-256, and deletes the
copy. It does not use `/tmp`.

## Hour 72 — Wave 0 regression

Mark a row only from this soak's COM2 or the page. A host test does not
count. H3 stays open until this list and the 72-hour summary are in an
evidence note.

| ID | What to see |
|----|-------------|
| A1, A2 | The same EFI is still the one that booted. The guest disk is still the installed tail. |
| A5 | Secure Boot is still the lab state you recorded before the soak. |
| A10 | The single binary is still the running hypervisor. |
| B1, B2, B3 | The guest is still a product guest on the one machine. |
| B5 | Autostart is still the saved choice if you power-cycle after the soak. Do that only when the 72 hours are done. |
| B6 | A second guest can still be started beside the soak guest, then stopped, without losing the soak guest. |
| C1, C2, C3, C5 | The PERC spare is still the datastore. The Ubuntu tail is still the disk that was running. |
| C8 | A disk write from the guest is still readable after the probe. |
| D1, D2, D3 | Port 3 is still the page. Port 4 is still the guest. |
| D7, D9 | The guest address and the host address are still the ones saved before the soak. |
| E1, E2, E3, E4 | The page still loads over TLS with the operator certificate. |
| E6 | Sign-in still uses the operator account. |
| E11 | The browser display still shows the guest. |
| E17 | The guest log and the host log are still separate. |
| F1, F2 | iDRAC SOL still shows COM2. The management NIC still leaves the APE lock with iDRAC. |
| F3, F4, F5 | Hardware on the page still matches the soak samples: DIMMs, NUMA, temperatures, fans, power supplies, and the audit events. |
| G1, G2, G4 | The audit chain is still the one the page exports. A soak sample is not itself an audit close. |

When that list is filled from iron, H3 can be set to lived in a later
change. This branch does not do that.
