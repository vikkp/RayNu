# 2026-12-31 — Wave 13 C16 lived (iDRAC9 disk, VD, and controller health)

STATUS=closed

**C16 lived.** iDRAC9 disk, virtual-disk, and controller health lived on the R640 over HTTPS under UEFI Secure Boot. Wave 13 stays current and open (2 lived / 0 in flight / 8 planned: `C13` and `C16` lived). `F6` stays planned. S1 stays 68 of 68. Final is 89 of 134 (0 in flight, 45 planned). GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). HDA stays **99%** and **0.0 months**. This is not a tag and not Final GA.

PR [#530](https://github.com/vikkp/RayNu/pull/530) (`cursor/wave-13-c16-disk-health`) merged to `main` with a regular merge as `5c0a25a4db949baf3ef0417725f9aaebf56083f7`. The audited source HEAD `92cf822aa5e598f6062bb3ab795dd1cfa948c223` is a parent of that merge.

## Build

| Field | Value |
|-------|-------|
| Feature PR | PR #530 (`cursor/wave-13-c16-disk-health`) |
| Merged `main` | `5c0a25a4db949baf3ef0417725f9aaebf56083f7` (regular merge) |
| Audited source HEAD | `92cf822aa5e598f6062bb3ab795dd1cfa948c223` |
| Live R640 build | SPA / COM2 stamp `build_sha=92cf822aa5e5` |
| CI | push run [`53001558394`](https://github.com/vikkp/RayNu/actions/runs/53001558394) |
| Unsigned EFI | 4,383,232 B, SHA-256 `f8fa09113fe46d46977625940daa4c18ecc5e5156ac2c7b23a15fe18a418f8f0` |
| Signed stick | 4,384,800 B, SHA-256 `81e52f6174b45cecb91676a2f420e5fadaac7e200d82591267c76d62b6bc9ecf` |
| Cruzer `/mnt/EFI/BOOT/BOOTX64.EFI` SHA-256 | `81e52f6174b45cecb91676a2f420e5fadaac7e200d82591267c76d62b6bc9ecf` |
| Secure Boot | `sbverify`: `Signature verification OK` |
| `/app2.js` | `GET /app2.js` HTTP 200, `bytes=24388`, exact match to `92cf822a:assets/app2.js` |

## Live R640 target

| Field | Value |
|-------|-------|
| Host | Dell PowerEdge R640, service tag `D0324Y2` |
| Secure Boot | UEFI Secure Boot |
| Endpoint | `https://10.99.99.201:8443` |
| Running build | `build_sha=92cf822aa5e5`, CI run `53001558394` |
| Clock | `1798737323` |
| Management | static `10.99.99.201/24` |
| Ports | Dual LOM 3 SPA / LOM 4 Guest LAN UP 100 FULL |
| Guests | `raynusrv2` running on Node 0 `c0`/`c1`. All 9 guests intact. |

## iDRAC9 Redfish

Live iDRAC9 Redfish was pinned TLS to `10.99.99.24:443` (user `root`, persisted on disk, cert `7582c77ddfa87309`).

## Datastore UI

The live Datastore page rendered the panel **Disk & Controller Health (iDRAC Redfish)** and the Overview summary badge **OK 2 VDs · 5 drives**.

| Item | Live value |
|------|------------|
| Controllers | PERC H840 Adapter (`50.5.0-1750`) and PERC H740P Mini (`51.16.0-4076`) |
| Virtual disks | `UBUNTOO` (429.5 GB) and `RAYNU-SPARE` (3.17 TB) |
| Physical disks | 5 disks `0:1:0`..`0:1:4`, `ST1200MM0099` HDD SAS 1.20 TB, Online, Predictive Failure OK, Health OK |

## HTTPS metrics

`POST /host/hardware/poll` returned HTTP 200 `{"ok":true}`.

Passive `GET /host/hardware` with `X-Raynu-Idle: 1`:

| Field | Value |
|-------|-------|
| `HW_BYTES` | 4536 |
| `redfish_ok` | true |
| `watts` | 165 |
| `storage.ok` | true |
| `storage.err` | `""` |
| Controllers | 2: `RAID.Slot.1-1` PERC H840 Adapter `50.5.0-1750` Enabled ok; `RAID.Integrated.1-1` PERC H740P Mini `51.16.0-4076` Enabled ok |
| Volumes | 2: `Disk.Virtual.0:RAID.Integrated.1-1` `UBUNTOO` 429496467456 B Online ok; `Disk.Virtual.1:RAID.Integrated.1-1` `RAYNU-SPARE` 3169417691136 B Online ok |
| Drives | 5: `Disk.Bay.0`..`4:Enclosure.Internal.0-1:RAID.Integrated.1-1` Physical Disk `0:1:0`..`4` `ST1200MM0099` HDD SAS 1199638052864 B Online `failure_predicted=false` `slot=0`..`4` |
| Tier 1 | events intact: DIMM 4/24 64 GiB, thermal 21 C, PSU 2/2 |

Clean E10 `POST /auth/logout` returned HTTP 200 `{"ok":true,"revoked":1}`.

## Scope honesty

Live R640 array is healthy with SAS HDDs only (failure_predicted=false, life_left_pct=null, rebuild_pct=null) and iDRAC9 returned empty raid_type ("") on both VDs; degraded VD state, active rebuild progress (rebuild_pct/op_name), predictive failure (failure_predicted=true), SSD wear (life_left_pct), and storage fault-event dedup transitions were verified by host unit tests (idrac/idrac_test.rs, idrac/hw_events.rs, idrac/redfish_live.rs) rather than fault-injected on live hardware.

## What this close does not do

**C16 lived.** `F6` stays planned. Wave 13 stays current and open (2 lived / 0 in flight / 8 planned: `C13` and `C16` lived). S1 stays 68 of 68. Final is 89 of 134 (0 in flight, 45 planned). GitHub Latest stays `v0.1.9-wave9-closed`. HDA stays `99%` / `0.0 months`. Not a tag.
