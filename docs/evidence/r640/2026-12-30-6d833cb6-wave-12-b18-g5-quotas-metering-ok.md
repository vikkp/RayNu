# 2026-12-30 — Wave 12 B18 and Wave 16 G5 lived (quotas and FinOps metering)

STATUS=closed

**B18 lived. G5 lived.** Per-guest resource limits, live enforcement, and FinOps metering ran on the R640 under UEFI Secure Boot. Wave 12 stays open (8 lived / 1 in flight / 0 planned: `B10`–`B15`, `B17`, and `B18` lived; `B16` in flight). Wave 16 stays open (1 lived / 0 in flight / 6 planned: `G5` lived). S1 stays 68 of 68. Final catalog moves from 83 to 85 of 134 (3 in flight, 46 planned). HDA stays **99%** and **0.0 months**. GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). This is not a tag and not Final GA.

PR [#528](https://github.com/vikkp/RayNu/pull/528) (`cursor/wave-12-b18-quotas-metering`) merged to `main` with a regular merge as `9dc05b1300e96736a19cb3351e0edf54bbd654af`. The audited source HEAD `222c289cd95a059f6f06496d42412a4ee28d9d3a` is a parent of that merge.

## Build

| Field | Value |
|-------|-------|
| Feature PR | PR #528 (`cursor/wave-12-b18-quotas-metering`) |
| Merged `main` | `9dc05b1300e96736a19cb3351e0edf54bbd654af` (regular merge) |
| Audited source HEAD | `222c289cd95a059f6f06496d42412a4ee28d9d3a` |
| Live R640 build | SPA / COM2 stamp `build_sha=6d833cb6b175` |
| CI | pull-request run [`52879596362`](https://github.com/vikkp/RayNu/actions/runs/52879596362) |
| Unsigned EFI SHA-256 | `58d23404269e33ba314660481f83b34ab892ac0edddba9c40b78c63db8ef908b` |
| Signed stick SHA-256 | `4b36dbc6e4dd0c3a4afc2f7ef9626d12bd2e6a9d87bd58eab91baabb40c951b4` |
| Cruzer `/mnt/EFI/BOOT/BOOTX64.EFI` SHA-256 | `4b36dbc6e4dd0c3a4afc2f7ef9626d12bd2e6a9d87bd58eab91baabb40c951b4` |
| Secure Boot | `sbverify`: `Signature verification OK` |

## Live R640 target

| Field | Value |
|-------|-------|
| Host | Dell PowerEdge R640, service tag `D0324Y2` |
| Secure Boot | UEFI Secure Boot |
| Running build | `build_sha=6d833cb6b175`, CI run `52879596362` |

## PERC persistence and RAM admission (`409 ram_cap`)

```
POST /perc/quota/124555100160 {"ram_cap_mib":2048}
```

wrote:

```
boot: B18 quota wr lba=6190268852 match
RAYNU-V-AUDIT: GuestQuotaSaved
```

LBA `6190268852` is `seed_lba - 2`. It does not overlap B17 `pin_lba=6190268853`.

Starting Rocky Linux 9.9 (#9, `off=124555100160`, 4096 MiB) was refused with HTTP `409` (`ram_cap`).

```
DELETE /perc/quota/124555100160
```

cleared cleanly (`lba=6190268852 match`, `GuestQuotaCleared`).

## Live enforcement and G5 FinOps metering

Guest `raynusrv2` (#3, `off=19327352832`, 2 vCPUs, 2048 MiB).

### Baseline, uncapped

120,000 × 4 KiB SHA-256 took 2.61 s. `GET /perc/metering` at `host_uptime_s=273` reported `run_ms=343313`, `uptime_s=174`, `ram_mib=2048`, `gib_ms=348874`, `disk_rd_ops=19528`, `disk_wr_ops=815`, `disk_rd_bytes=233229824`, `disk_wr_bytes=7729152`, and zero throttles. The Overview **Resource Metering (FinOps)** table matched live.

### Live apply

```
POST /perc/quota/19327352832 {"cpu_pct":25,"disk_iops":50,"net_mbps":1}
```

returned `live: true`, wrote `lba=6190268852 match`, and logged `GuestQuotaSaved`.

### CPU cap

The identical 120,000 × 4 KiB SHA-256 stretched from 2.61 s to 10.687 s (24.42% throughput). `GET /perc/metering` recorded `cpu_throttled_ms=44509`, `cpu_throttle_events=600`.

### Disk IOPS cap

virtio-blk deferral and re-drain recorded `disk_throttled=15` with zero stall (`disk_rd_ops=21370`, `disk_wr_ops=1102`, `disk_rd_bytes=243752448`, `disk_wr_bytes=9293824`).

### Network TX cap

Streaming 1,572,864 B over SSH (`net_tx_pkts=1310`, `net_tx_bytes=1680942`) recorded `net_throttled=140`.

### Live clear

```
DELETE /perc/quota/19327352832
```

returned `live: true` with an all-zero quota and logged `lba=6190268852 match` plus `GuestQuotaCleared`.

## S1, B17 coexistence, and audit chain

Overview rendered the live B17 2-socket SRAT grid (`c0`/`c1` `raynusrv2`, `c15` watchdog). After 44.5 s / 600 CPU throttle holds, `raynusrv2` (`10.99.99.200`) remained healthy with `nproc=2` and `current_clocksource=tsc` (`VMCS_TSC_OFFSET` untouched).

`/audit/export.json`: `tip_hash=0x12d60cf0f011a6ad`, `total=54` (`vmcs=1`, `other=53`), `chain_ok=true`.

## Scope honesty

1. disk_mbps cap, NVMe/e1000e Windows guest throttling, and cross-host-reboot B18 quota rd persistence were verified by host unit tests rather than separately re-booted in this 6d833cb6b175 session (O_SYNC writes inside /tmp hit tmpfs, while live ext4/virtio-blk traffic tripped disk_throttled=15).
2. GuestQuotaSaved / GuestQuotaCleared are host-log audit lines outside the chained audit export.

## What this close does not do

**B18 lived. G5 lived.** Wave 12 stays open (8 lived / 1 in flight / 0 planned: `B10`–`B15`, `B17`, and `B18` lived; `B16` in flight). Wave 16 stays open (1 lived / 0 in flight / 6 planned: `G5` lived). S1 stays 68 of 68. Final is 85 of 134 (3 in flight, 46 planned). GitHub Latest stays `v0.1.9-wave9-closed`. HDA stays `99%` / `0.0 months`. Not a tag.
