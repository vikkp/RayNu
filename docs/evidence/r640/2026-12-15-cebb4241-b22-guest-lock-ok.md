# 2026-12-15 — `cebb4241` B22 lived (per-guest locks, Gate 3)

**B22 lived** on the R640 under UEFI Secure Boot. Wave 10 stays open. `I2`, `I3`, and `I4` stay planned. S1 stays 68 of 68. HDA stays **99%** and **0.0 months**. GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). This is not a tag and not Final GA.

## Provenance

| Field | Value |
|-------|-------|
| Date (CT) | Tuesday 15 December 2026, America/Chicago |
| Host | Dell PowerEdge R640, service tag D0324Y2 (UEFI Secure Boot enabled) |
| EFI stamp | `build: sha=cebb42413cdc run=49545626488` |
| Source commit | `cebb42413cdc59f95af1424ba4633297a2db5187` |
| Merge | PR #466 merged as `332e51120be0477d37c476443a75d5a183d7b290`. `cebb4241` stays in that history. Phase 1 ([#463](https://github.com/vikkp/RayNu/pull/463)), Phase 2A ([#464](https://github.com/vikkp/RayNu/pull/464)), and Phase 2B-1 ([#465](https://github.com/vikkp/RayNu/pull/465)) landed on `main` ahead of #466 |
| CI | push run [`49545626488`](https://github.com/vikkp/RayNu/actions/runs/49545626488), UEFI release job [`152546032319`](https://github.com/vikkp/RayNu/actions/runs/49545626488/job/152546032319). CI UEFI artifact 3,719,680 bytes (`./tools/check-size.sh` OK). 1,195 host tests passed and 5 `core_model_parity`. Verus 110 verified, 0 errors. Kani `RAYNU-V-M3-KANI-OK`. The Boot media maker job on that run failed in `apt-get` (HTTP 403 from `packages.microsoft.com`) before it built media. That failure is the runner image, not this EFI |
| Unsigned SHA-256 | `7c2c51f1208235bdef484d5796d6013467f4c8185190e96bb97548e612516b25` |
| Signed stick SHA-256 | `5836f6ff05a511f8c85e0384971dbf9d6b7ae467d3a14f99f6127c9cde91068a` |
| Proven Core | 4,463 / 15,000 lines (10 ADR-002 modules + their `*_spec.rs`) |
| Guests | Ubuntu 26.04 at `10.99.99.200` (2 vCPUs) and Alpine 3.21 at `10.99.99.203` (1 vCPU) |

A rebuild of `cebb4241` does not stamp `cebb42413cdc` unless `GITHUB_SHA` and `GITHUB_RUN_ID` are those values.

## Wave 9 vs Wave 10 B22 Gate 3

| Measure | Wave 9 (`ef68e1c6`) | B22 (`cebb4241`) | ADR-027 bar |
|---------|---------------------|------------------|-------------|
| COM2 `lock_wait_max_us` | `10,941,407` µs (10.94 s) | `21,576` µs (Boot #1 + `:39` `arm_egress`) / `48,865` µs (after Alpine Stop + Boot #2) | `< 50,000` µs (PASS, 224× reduction) |
| Ubuntu `max_jitter_ms` (1 s watchdog) | `10,844` ms | `20` ms (Boot #1) / `37` ms (across 8 min, `356` samples, Stop then Start + `1,421` PERC fsyncs) | `< 500` ms (PASS, 293× reduction) |
| Ubuntu `stalls_gt_2s` | `2` | `0` (`last_jitter_ms=0`) | `0` (PASS) |
| IPI kicks / faults / rebalance | `recalls=3`, no rebalance | `1350/1350` kicks (0 drops), `recalls=1` (`0:[1.0] 1:[0.1] 2:[0.0]` then Stop `0:[0.0] 1:[0.1]` then Boot #2 `0:[1.0] 1:[0.1] 2:[0.0]`), `0` `B22` faults, `0` EPT/VMCS errors, `16 of 16` host cores online | guests stay up |
| Peer TCP and guest logs | Ubuntu stayed up; jitter failed the bar | `Ubuntu <-> Alpine` SSH banners green (`SSH-2.0-OpenSSH_9.9` / `SSH-2.0-OpenSSH_10.2p1 Ubuntu-2ubuntu3.8`). `journalctl -k -b` clean. Alpine Boot #1 and Boot #2 `dmesg` clean of `apply_retpolines` / `missing return thunk` / `Oops`. Fresh zeroed virtio-net counters on Boot #2 (`vtx=1 vrx=0 sent=1 held=0`). COM2 shows lockless `arm_egress()`: `M8.9 net post-tx t0 ... wire=unarmed` interleaved with `M8.9 egress discovered` | both guests answer |

COM2 on this stick printed `build: sha=cebb42413cdc run=49545626488`, `boot: B21 host cores online=16 of 16`, Ubuntu `raynusrv2 login:`, and Alpine `localhost login:`. After Alpine Stop, COM2 printed `boot: guest slot 1 is off; 1 guest(s) still on` and `lock_wait_max_us=48865 wait_core=1 prev_h=2 prev_r=52`. Boot #2 kept that same `48865` through `kicks=1350/1350 recalls=1`, and the first Alpine virtio-net line of that boot was `vtx=1 vrx=0 sent=1 held=0`.

## Honest disclosures

1. `lock_wait_max_us=48865` cleared `< 50,000` µs with `1,135` µs margin (stepped once from `21,576` µs during Alpine Stop `wait_core=1 prev_h=2 prev_r=52`, then stayed flat through all of Boot #2).
2. `hold_max_us=17504270` is the uncontended single-vCPU early boot/setup hold (pre-SMP / `launch_slot_guest` with zero waiters blocked on it).
3. Non-blocking residual: `PERC_XFER` static in `devices/guest_virtio_blk.rs::drain_spare()` (unreachable while `perc_spare_bytes() == 0`; queued for follow-up cleanup).

`note_vmcall_err` switching to `_nowait` landed in B22 Phase 1 PR #463 and printed live on COM2 during Phase 1 iron smoke.
