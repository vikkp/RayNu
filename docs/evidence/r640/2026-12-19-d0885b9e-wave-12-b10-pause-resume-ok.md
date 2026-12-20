# 2026-12-19 — Wave 12 `B10` lived (pause / resume a guest)

STATUS=closed

**B10 lived.** R640 under UEFI Secure Boot. Wave 12 stays open. `B11`–`B18` stay planned. S1 stays 68 of 68. Final catalog moves from 75 to 76 of 134. HDA stays **99%** and **0.0 months**. GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). This is not a tag and not Final GA.

PR [#476](https://github.com/vikkp/RayNu/pull/476) merged to `main` as `3bfd5b5f195e4b98a4f4e59b7a17ccd813809896`. The branch tip `c4e747b217eefe5ef6032dfed74a0a4424f5701b` is a parent of that merge.

## Two builds

Gates 1, 2, and 3a–3c ran on one PR merge build. Gates 3c/3d and Gate 4 ran on a later PR merge build. Gate 2 (`409 firmware` / `409 paused`) lived on `fe87b010` and was not re-run on the 7-line `c4e747b2` delta. Gate 3d on `fe87b010` hit `boot: B21 wrong host stack core=0 prev=00` and was fixed in `c4e747b2`.

| Field | Gates 1–2 and 3a–3c | Gates 3c/3d and Gate 4 |
|-------|---------------------|------------------------|
| Source commit | `fe87b01099a1aabe19f79bbc562fab191cab75c6` | `c4e747b217eefe5ef6032dfed74a0a4424f5701b` |
| COM2 stamp | `build: sha=3def7241c203 run=50550886471` | `build: sha=d0885b9ed1f3 run=50554603594` |
| CI | pull-request run [`50550886471`](https://github.com/vikkp/RayNu/actions/runs/50550886471) | pull-request run [`50554603594`](https://github.com/vikkp/RayNu/actions/runs/50554603594) |
| Unsigned SHA-256 | not recorded in session | `8ecd3fd4a8468576d5e80e9e2c38aac75ba316fa1580fe80236b998cc8cc1419` |
| Signed stick SHA-256 | not recorded in session | `f870ca31f87fdf1ee871f3b1b52b6271f353d9a86a3e219bf0e7fa3062ae8e6c` |
| Size | not recorded in session | unsigned `3,742,720` bytes |
| Secure Boot | signed and verified | signed and `sbverify` OK |

A rebuild of either source commit does not stamp the merge SHA unless `GITHUB_SHA` and `GITHUB_RUN_ID` are those values.

Host: Dell PowerEdge R640, service tag D0324Y2. Guests: Ubuntu at `10.99.99.200` and Alpine at `10.99.99.203`. SPA `https://10.99.99.201:8443/`.

## Run #1 — Gates 1, 2, and 3a–3c on `fe87b010`

COM2 `build: sha=3def7241c203 run=50550886471`. Unsigned and signed stick SHA-256: not recorded in session.

### Gate 1 — single 2-vCPU Ubuntu pause / resume

Ubuntu 26.04 LTS at `.200`. Pause about 84 s, then Resume. `time.monotonic()` moved `193.449 → 244.405` (`+50.96 s` over about 135 s wall). `current_clocksource=tsc` (`2095.074 MHz`). `sudo dmesg` showed zero `clocksource` unstable, RCU stall, soft-lockup, or hung-task warnings. SSH survived.

### Gate 2 — guardrails

Pause during the Alpine firmware phase was refused (`409 firmware`). Shut down while `PAUSED` was refused (`409 paused`). COM2 printed exact 1:1 `RAYNU-V-AUDIT: VmPaused guest_id=0` then `VmResumed guest_id=0`. The AP was re-placed on Core 1. `lock_wait_max_us=1725`.

Gate 2 `409 firmware` / `409 paused` guardrails lived on `fe87b010` and were not re-run on the 7-line `c4e747b2` delta.

### Gate 3a–3c — paused Ubuntu beside live Alpine

Alpine `.203` stayed live on `tsc` (3/3 pings to `10.99.99.1`, `3.67 ms` avg) while Ubuntu `.200` was `PAUSED`. Stop of the paused Ubuntu transitioned cleanly to stopped. Alpine stayed untouched.

### Gate 3d on this build — wrong host stack

Start after Pause+Stop, after Ubuntu vCPU 0 had previously been offloaded to Core 2, printed `boot: B21 wrong host stack core=0 prev=00` right after `RayNu-F VMLAUNCH`. That is the bug fixed in `c4e747b2`: `HOST_RSP` rebind in `raynu_f_launch_on_stopped_vmcs`, hardware `VMCS_TSC_OFFSET` zeroing in `raynu_f_reset_vmcs_guest_state`, and `serial::drain_guest_tx(4)` in `pause_core0_idle`.

## Run #2 — Gates 3c/3d and Gate 4 on `c4e747b2`

COM2 `build: sha=d0885b9ed1f3 run=50554603594`. Unsigned EFI SHA-256 `8ecd3fd4a8468576d5e80e9e2c38aac75ba316fa1580fe80236b998cc8cc1419`. Signed `BOOTX64.EFI` SHA-256 `f870ca31f87fdf1ee871f3b1b52b6271f353d9a86a3e219bf0e7fa3062ae8e6c`. UEFI Secure Boot signed and `sbverify` OK.

Boot: `F4 hw topo dimms=4/24 ram_mib=65536 numa=2 slit=1`, 16/16 host cores, Ubuntu `.200` on `0:[0.0] 1:[0.1]`, `tsc` `2095.057 MHz`, `lock_wait_max_us=276`.

### Gate 3a–3c — stop a paused Ubuntu while Alpine stays up

Alpine `.203` started beside Ubuntu `.200` (`0:[1.0] 1:[0.1] 2:[0.0]`, `0.0` offloaded to Core 2). Pause Ubuntu printed `RAYNU-V-AUDIT: VmPaused guest_id=0` immediately and recalled to `0:[0.0 0.1 1.0]`. Stop Ubuntu while paused printed `guest slot 0 is off; 1 guest(s) still on`. Alpine was untouched (`up 4 min`, `tsc`, 2/2 pings to `10.99.99.1`, `4.78 ms` avg).

### Gate 3d — restart Ubuntu after the Core 2 offload

Ubuntu started again. Zero `wrong host stack`. RayNu-F relaunch printed `RAYNU-V-RAYNU-F-EBS-OK`. Two vCPUs were live (`0:[0.0] 1:[1.0] 2:[0.1]`). `tsc` `2095.070 MHz`. SSH alive.

### Gate 3e — pause both, idle, resume both, bidirectional TCP

Pre: `ubuntu_pre=171.288 (tsc)`, `alpine_pre=565.19 (tsc)`.

Both paused: `VmPaused guest_id=0` and `VmPaused guest_id=1` printed immediately on COM2. The SPA refreshed live showing both `PAUSED`.

Both resumed: `VmResumed guest_id=1` and `VmResumed guest_id=0` (1:1). Re-placed across `0:[0.0] 1:[0.1] 2:[1.0]`.

Post (about 173 s wall): `ubuntu_post=237.568` (`+66.28 s`, about 107 s paused subtracted, `tsc`), `alpine_post=674.80` (`+109.61 s`, about 63 s paused subtracted, `tsc`).

Bidirectional TCP: Ubuntu → Alpine `:22` (`SSH-2.0-OpenSSH_9.9`) and Alpine → Ubuntu `:22` (`open`) both passed.

### Gate 4 — reboot after pause/resume, then a second pause/resume

`sudo reboot` inside Ubuntu after about 107 s accumulated negative `TSC_OFFSET` rebooted cleanly (`reboot_pre=68.908`, `tsc`).

Paused about 20–25 s, then resumed (`VmPaused guest_id=0` → `VmResumed guest_id=0`, AP re-placed on Core 1).

Post: `reboot_post=102.14` (`+33.232 s` across about 60 s wall — zero backward snap, zero forward jump). `current_clocksource=tsc` (`2095.078 MHz`). `sudo dmesg` showed zero `clocksource` unstable, RCU stall, soft-lockup, or hung-task warnings.

### Contention and audit chain

`lock_wait_max_us=14376` (14.4 ms, under the 50 ms cap), `recalls=4`.

`GET /audit/export.json` (`iso_event_inventory/v1`):

```
{"report":"iso_event_inventory","schema":"iso_event_inventory/v1","tip_hash":"0xb7d708e442e146f8","total":141,"vmcs":4,"ept_map":0,"ept_unmap":0,"msr_block":0,"lifecycle":10,"other":127,"chain_ok":true}
```

`lifecycle=10` is exact 1:1: `2 VmStarted + 1 VmStopped + 4 VmPaused + 3 VmResumed`, zero duplicates.

## Host and Proven Core

- `cargo test --no-default-features -- --test-threads=1`: `1225 passed / 0 failed`
- `cargo test --test core_model_parity`: `9/9`
- `./tools/verus-core-live-smoke.sh`: `242 verified, 0 errors`, `RAYNU-V-W10-CORE-LIVE-OK`
- `./tools/kani-smoke.sh`: `20/20` Proven Core unsafe census, `19/19` harnesses, `RAYNU-V-M3-KANI-OK`

## What this close does not do

GitHub Latest stays `v0.1.9-wave9-closed`. No release and no tag. Shipment 1 stays 68 of 68. HDA stays 99% and 0.0 months. Wave 12 stays open. `B11`–`B18` stay planned. B13 remains the Wave 12 iron thread.
