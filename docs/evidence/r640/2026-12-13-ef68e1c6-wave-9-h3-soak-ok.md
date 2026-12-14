# 2026-12-13 — `ef68e1c6094e` Wave 9 lived (`H3`)

Shipment 1 is closed. **68 of 68** Shipment 1 rows lived on the R640. Wave 9 is closed. Wave 10 is current. `B22`, `B23`, `I2`, `I3`, and `I4` stay planned ([ADR-027](../../adr/ADR-027.md)).

This is not Final GA. This is not a finished formal proof. HDA stays **99%** and **0.0 months**.

GitHub Latest is [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed), on merge `f48459d716cf766bc388838fb1a4397a957bb83b`. The release attaches this run's EFI, not a rebuild. **A rebuild of the tag commit does not stamp `ef68e1c6094e`.** Previous rollback is [`v0.1.8-wave8-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.8-wave8-closed).

## Build and CI artifact

| Field | Value |
|-------|-------|
| Date (CT) | Thu Dec 10 ~20:37 through Sun Dec 13 ~20:47, America/Chicago |
| Host | Dell PowerEdge R640, service tag D0324Y2 |
| EFI stamp | `build: sha=ef68e1c6094e run=48376799739` |
| Source commit | `ef68e1c6094e4b4d31a594c3891f0b8d952244e2` |
| What that commit contains | PR #454 crypto hardening (merge `d346e6b7`, ancestor of this stamp) plus the PR #450 unbounded post-handoff VMEXIT cap (`29223ff2`) |
| CI | push run [`48376799739`](https://github.com/vikkp/RayNu/actions/runs/48376799739), completed success |
| CI artifact | `r640-hypervisor.efi` from that run, 3,678,208 bytes |
| CI artifact SHA256 | `4f90eb39b6d446a0f7d0b063a92352f41637718b08cfa76ba133e07b6229eabd` |
| Kit sidecar | the same SHA256 in `raynu-v-0.1.0/r640-hypervisor.efi.sha256` and `SHA256SUMS` (`git=ef68e1c`, `built_utc=2026-12-09T18:46:49Z`) |
| Signed SHA256 | not recorded |
| Page | `https://10.99.99.201:8443/` static `10.99.99.201/24` |
| Observer script that ran | `tools/wave9-soak-monitor.sh` at `46c79f55` (`--hours 72.1 --interval 300`). A later rebase of PR #450 keeps that script blob and does not change the stamp |

Rebuilding the post-rebase commit produces a different `build: sha=`. The stick that lived this soak is the CI artifact above.

The single-guest baseline `24b2ed35` / run `47656182383` (`bad=0`, 72.0 h) is not this close. See [`2026-12-09-24b2ed35-wave-9-baseline-72h.md`](2026-12-09-24b2ed35-wave-9-baseline-72h.md).

## Observer

Wired, AC-powered, NTP-synced Ubuntu Dell Latitude `VikkpDell1` at `10.99.99.132`. It ran `tools/wave9-soak-monitor.sh` at `46c79f55` with `--hours 72.1 --interval 300`. iDRAC SOL session `wave9-com2` auto-reconnected and captured COM2 continuously (3.5 MiB; the archived file is 3,515 KB).

## Window and summary

| Field | Value |
|-------|-------|
| Window | Thu Dec 10 ~20:37 CT → Sun Dec 13 ~20:47 CT |
| `elapsed_h` | `72.2` |
| Hours gate | `H 72.17/72.1` |
| Host `clock_unix` | `1796956628` → `1797216406` (`259,778 s`) |
| `samples_ok/total` | `849/849` |
| `bad` | `0` |
| pass | `yes` |
| `reboots` | `0` |
| `disk_errs` | `0` |
| `watts_zero_n` | `0` |
| `reasons_end` | empty |

## Core-0 TLS 1.3 burst

Each sample fetched six endpoints: `/host/overview`, `/host/hardware`, `/perc/guests`, `/audit/export.json`, `/console/fb/0/0/0`, and `POST /host/hardware/poll`.

`5,094/5,094` HTTP 200s. Audit JSON was non-empty on all 849 samples. The E11 framebuffer body was non-empty on all 849 samples. The operator certificate on the page is 790 bytes. TLS is 1.3.

## Pinned TLS 1.2 Redfish

RAM-only iDRAC session, `PERSIST` unchecked, leaf pin `7582c77d...e791`. `849/849` samples. `watts_zero_n = 0`. Chassis temperatures stayed in `25–31 C`. Power stayed in `170–184 W`. `psu = 2/2`.

The page snapshot recorded with the Wave 0 pass: Hardware `4/24 DIMMs`, `64 GiB`, `2 NUMA`. Thermal `4` temperatures, max `27 C`, `16` fans, PSU `2/2`, `170 W`. PERC `VD 1` is `2.9 TiB`.

## Dual-guest shared `:39` vNIC

`poll_rx_shared` plus `deliver_to_peers`. `849/849` samples. `6,792 MiB` (`6.63 GiB`) of SHA-256-verified TCP payload across Ubuntu and Alpine.

## Guest 0 — Ubuntu

Address `10.99.99.200`. 2 vCPUs. Bounded CPU, RAM, and a 4 MiB fsync plus SHA-256 load.

| Field | Value |
|-------|-------|
| Uptime | `93,282` → `353,062` s, strictly monotonic |
| `uptime` | `up 4 days, 2:08` |
| Load | `load average: 1.44, 1.28, 1.24` |
| `max_jitter_ms` | `195` across the 849 samples |
| `stalls_gt_2s` | `0` across the 849 samples |
| `dmesg` | `0` new lines. `journalctl -k -b` clean |
| Clocksource | held `tsc` at `2095.059 MHz` |
| NTP | off at `t0` and at the end (`ntp_off = True`) |
| Raw drift | `8` → `27` s (`+19 s`, ~73 ppm) |

## Guest 1 — Alpine

Address `10.99.99.203`. 1 vCPU. Bounded CPU, RAM, and a 1 MiB fsync plus SHA-256 load.

| Field | Value |
|-------|-------|
| Uptime | `3,516` → `263,294` s, strictly monotonic through the soak window |
| `uptime` | `up 3 days, 1:12` |
| Load | `load average: 1.02, 1.07, 1.08` |
| `max_jitter_ms` | `155` across the 849 samples |
| `stalls_gt_2s` | `0` across the 849 samples |
| `dmesg` | `0` new lines. `dmesg` clean after `t=5.23 s` |
| Clocksource | held `tsc` at `2095.074 MHz` |
| NTP | off at `t0` and at the end (`ntp_off = True`) |
| Raw drift | `9` → `30` s (`+21 s`, ~81 ppm) |

## Host drift and COM2 ceilings

Host B9 drift: `8` → `29` s (`+21 s`, ~81 ppm). `max_host_drift_s = 30`.

COM2 high-water marks on all `849/849` samples:

| Counter | Start | End | Change |
|---------|------:|----:|-------:|
| `lock_wait_max_us` | `10941407` | `10941407` | `0` |
| `hold_max_us` | `21433532` | `21433532` | `0` |

Those ceilings did not rise across the 72.17 hours. `10941407` µs is 10.94 s.

## Hour-72 live lifecycle (`B6`) and the before-`B22` yardstick

Ubuntu stayed under full load. From the SPA, Row 2 (Alpine) was stopped and started again.

Stop: `RAYNU-V-AUDIT: VmStopped guest_id=1`. Page line `Stopped from the Guests page. reason=0x34 rip=0xffffffffaac73c11`.

Start: `boot: guest slot 1 start guests_on=1`.

Ubuntu Row 3 stayed up the whole time: `up 4 days, 2:11`, `load=ok`, and `journalctl -k -b` gained no stall, lockup, timeout, or I/O error line. Alpine came back on `:39` and answered SSH: `up 1 min`, `clocksource = tsc`.

This is the before-`B22` yardstick ([ADR-027](../../adr/ADR-027.md)). During that Alpine stop and start, under B21's global monitor lock, Ubuntu's `max_jitter_ms` went from `195` to `10,844`. `stalls_gt_2s` went from `0` to `2`. `10,844` ms is the same stall the check matches to `lock_wait_max_us = 10941407` (10.94 s). The 849-sample ceiling itself did not increase. COM2 printed `boot: B21 cores 0:[0.0 1.0] 1:[0.1] 2:[] ... recalls=3`. There was no rebalance. `B22` stays planned.

## Wave 0 regression (`A1`–`G4`)

Marked only from this boot's SPA, COM2, and SSH. A host test does not count.

| ID | Seen on this boot |
|----|-------------------|
| A1, A2 | Same EFI still booted: `reboots = 0`, stamp still `ef68e1c6094e`. Ubuntu uptime stayed strictly monotonic, so its installed tail is the disk that was running. |
| A5 | Not re-read. The chassis did not reboot, so the pre-soak Secure Boot lab state was not entered again. This boot is not a new Secure Boot close. |
| A7 | Page `active 1 · pending 0 · durable yes · saved`. |
| A10 | The running hypervisor is still the one binary. The stamp did not change. |
| B1, B2, B3 | Ubuntu and Alpine stayed product guests on the one machine for the whole window. |
| B5 | Not re-run. No host power-cycle autostart after the soak. |
| B6 | Alpine stopped and started from the SPA while Ubuntu stayed up and kept answering SSH, with no new stall line in `journalctl -k -b`. The jitter jump above is recorded, not hidden. |
| C1, C2, C3, C5 | PERC `VD 1` still `2.9 TiB`. The Ubuntu tail is still the disk that was running. |
| C4 | Not re-run. No carve or delete during the Alpine restart. |
| C8 | The guest disk probes kept reading back: Ubuntu 4 MiB and Alpine 1 MiB fsync plus SHA-256, and the `:39` payloads checked SHA-256, on 849 samples. `disk_errs = 0`. |
| D1, D2, D3 | The page stayed on port 3 at `10.99.99.201`. Both guests stayed on port 4 (`:39`). |
| D7, D9 | Guest addresses stayed `10.99.99.200` and `10.99.99.203`. The host address stayed static `10.99.99.201/24`. |
| E1, E2, E3, E4 | The page kept loading over TLS 1.3 with the 790-byte operator certificate. `5,094/5,094` HTTP 200s. |
| E6 | Sign-in stayed the operator account `vikkp`. |
| E11 | `/console/fb/0/0/0` was non-empty on `849/849` samples. |
| E17 | Guest `journalctl` / `dmesg` came back over SSH. Host COM2 came back over iDRAC SOL. The two streams stayed separate. |
| F1, F2 | iDRAC SOL COM2 ran continuously (3.5 MiB) while the management page answered on `10.99.99.201`. |
| F3, F4, F5 | Page hardware matched the soak samples: `4/24 DIMMs`, `64 GiB`, `2 NUMA`, Thermal `4` max `27 C`, `16` fans, PSU `2/2`, `170 W`. Redfish stayed `849/849` inside `25–31 C` and `170–184 W`. |
| G1, G2, G4 | `/audit/export.json` was valid JSON on `849/849` samples. A soak sample is not a new audit-chain close. |

## What this boot did not re-run

- Optional `C4` carve and delete.
- Post-soak `B5` host power-cycle autostart.
- A fresh Secure Boot entry (`A5`).

## Local evidence archive

Archived off-repo. About 4.3 MiB total. These files are not in the git tree.

| File | Size | SHA-256 |
|------|------|---------|
| `soak-wave9.out` | 108 KB | `3b835c7cdbe2415c57415f1578940cd354a78c27043239d696b05296b14843c5` |
| `soak-wave9.jsonl` | 648 KB | `48beb564c5c3459986eb64d97400a9c71852c878b1e88fa49d0c873e91bf38b2` |
| `soak-wave9-com2.txt` | 3,515 KB | `a47512fa40ba698d0ade2901f26b0bda4a79fff713ca4ad41c9b9f8337735efb` |
