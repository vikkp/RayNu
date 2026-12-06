# R640 B9 guest-clock evidence template

Copy this file to `docs/evidence/r640/YYYY-MM-DD-<sha12>-wave-7-b9.md` and fill
every field from the pasted COM2, `dmesg`, interrupt snapshots, paired
timestamps, and the reboot check. An empty template does not close B9.
Host tests and a guest clock compared with itself do not close B9.

The stick under test is push run `47546735748`, `build: sha=c349eda0f283`.
COM2 must print that line. B9 stays `in flight` until this checklist is filled
from that boot.

| Field | Value |
|-------|-------|
| Date (UTC) | |
| Operator | |
| Host (service tag / hostname) | D0324Y2 / `raynusrv1` |
| Boot method | USB (front USB, label `RAYNUV`) |
| EFI path on media | `\EFI\BOOT\BOOTX64.EFI` |
| `r640-hypervisor.efi` SHA256 | |
| Signed `BOOTX64.EFI` SHA256 | |
| Branch / tip | `cursor/wave-7-b9-guest-clock` / `c349eda0f283` |
| CI run | `47546735748` (push) |
| iDRAC firmware | 3.34.34.34 |
| BIOS / boot mode | UEFI, one-time F11 |
| Serial channel | iDRAC virtual COM2 |
| Guest | Guest 3, Ubuntu, `ssh vikkp@10.99.99.200` |
| External clock | Mac workstation |

## Required serial markers

- [ ] `build: sha=c349eda0f283 run=47546735748`
- [ ] `boot: B9 tsc_hz=<hz> src=pmtmr stall_hz=<hz> (ADR-025; not ISO-INSTALL-OK)`
- [ ] `stall_hz` is within 5% of `tsc_hz`. On this R640 `src=cpuid15` means the host PM timer was not used.
- [ ] `boot: B9 host rtc unix=<n> (ADR-025; not ISO-INSTALL-OK)`
- [ ] `date -u -d @<n>` on the Mac is the time written down before F11, within a few seconds
- [ ] Guest 3 reaches `raynusrv2 login:` and SSH answers
- [ ] The boot log contains no `PM-Timer had inconsistent results`

## NTP off before any timing sample

Stop guest NTP before the 60 s smoke, the `sleep 60` over SSH, and the one-hour
hold. A steered clock is not the hypervisor clock.

On the guest:

```bash
sudo timedatectl set-ntp false
sudo systemctl stop chrony.service chronyd.service systemd-timesyncd.service
timedatectl show -p NTP -p NTPSynchronized --no-pager
systemctl is-active chrony.service chronyd.service systemd-timesyncd.service
```

Paste that output. `NTP=no` and each unit `inactive` or `not-found` is the
required state. Leave NTP off through the reboot check.

## What the guest accepted

```bash
date -u
cat /sys/devices/system/clocksource/clocksource0/current_clocksource
sudo dmesg | grep -iE "PM-Timer|clocksource|tsc|inconsistent|unstable"
grep -E "timer|LOC" /proc/interrupts
```

- [ ] `dmesg` has no `inconsistent` line and no `Marking clocksource 'tsc' as unstable`
- [ ] After Linux is on the local-APIC timer, a 30 s idle interval leaves IRQ 0 flat and `LOC` counting

```bash
grep -E '^ *0:|LOC' /proc/interrupts
sleep 30
grep -E '^ *0:|LOC' /proc/interrupts
```

## Paired timestamps

The external clock is the Mac. Take each pair from the Mac so the guest sample
sits between two Mac samples. Record all three lines.

```bash
python3 - <<'PY'
import subprocess, time
t_a = time.time()
guest = subprocess.check_output(
    ["ssh", "-o", "BatchMode=yes", "vikkp@10.99.99.200", "date -u +%s.%N"],
    text=True,
).strip()
t_b = time.time()
print(f"mac_before {t_a:.3f}")
print(f"guest {guest}")
print(f"mac_after {t_b:.3f}")
PY
```

`mac_T` for the drift formula is `(mac_before + mac_after) / 2`. The same
command at the start of the idle hour is T0. Leave the guest at its prompt.
One hour later, run it again for T1.

```text
drift_s = (guest_T1 - guest_T0) - (mac_T1 - mac_T0)
```

| | mac_before | guest `date -u +%s.%N` | mac_after | mac_T |
|--|--:|--:|--:|--:|
| T0 | | | | |
| T1 (T0 + 1 h) | | | | |
| drift_s | | | | |

Also, from the Mac, before the hour:

```bash
time ssh -o BatchMode=yes vikkp@10.99.99.200 'sleep 60'
```

| `real` | `real - 60` |
|--:|--:|
| | |

- [ ] NTP was off for the 60 s SSH sleep and for the whole hour
- [ ] `drift_s` is filled in from the Mac and the guest, not from two guest `date` lines
- [ ] `real - 60` is filled in

A guest `date` pair taken only inside the guest does not measure drift.

## Second boot

`sudo reboot` on guest 3. After login, stop NTP again with the same commands,
then repeat the `dmesg` check and one paired timestamp. This is the HPET
counter on the next boot.

- [ ] Second boot has no `PM-Timer had inconsistent results`
- [ ] Second paired timestamp is within a few seconds of the Mac

## Close

B9 stays `in flight` until this file is filled from COM2 on `c349eda0f283`.
The close is an idle hour against the Mac with NTP off, the PM timer accepted,
and IRQ 0 quiet after the local-APIC timer is running. Paste the COM2 excerpt,
`dmesg`, both interrupt snapshots, the T0/T1 table, `time ssh` output, and the
reboot check into the copy of this file. Do not mark the catalog row lived
from this template alone.
