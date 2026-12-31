# 2026-12-31 — Wave 13 C12 lived (thin provisioning)

STATUS=closed

**C12 lived.** Thin provisioning (one hidden pool extent on LD1, lazy 1 MiB slabs, virtual overcommit) lived on the R640 over HTTPS under UEFI Secure Boot through the REST API and the Datastore page. Wave 13 stays current and open (4 lived / 1 in flight / 5 planned: `C12`, `C13`, `C14`, and `C16` lived; `C15` in flight). S1 stays 68 of 68. Final is 91 of 134 (1 in flight, 43 planned). GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). HDA stays **99%** and **0.0 months**. This is not a tag and not Final GA.

PR [#547](https://github.com/vikkp/RayNu/pull/547) (`cursor/wave-13-c12-thin-provisioning`) merged to `main` with a regular merge as `ae59aa26c1a0e02a7f9df12dedcd1e9fa4558794`. The audited source HEAD `575b913aa1fb3377cabdf257cacc0aaf3b334334` is a parent of that merge.

## Build

| Field | Value |
|-------|-------|
| Feature PR | PR #547 (`cursor/wave-13-c12-thin-provisioning`) |
| Merged `main` | `ae59aa26c1a0e02a7f9df12dedcd1e9fa4558794` (regular merge) |
| Audited source HEAD | `575b913aa1fb3377cabdf257cacc0aaf3b334334` |
| Live R640 build | SPA / COM2 stamp `build_sha=85a6f9638bf2` |
| CI | run [`53043678258`](https://github.com/vikkp/RayNu/actions/runs/53043678258) |
| Unsigned EFI | 4,534,784 B, SHA-256 `07733c25f4493d6e836834fb9f5512af204ff4f3f958e0ed0a49f4ec639b7d45` |
| Signed EFI | 4,536,352 B, SHA-256 `64be09da126642ab87e303ccde53f34c9115500856ceef1667c9defe66673342` |
| Cruzer `/mnt/EFI/BOOT/BOOTX64.EFI` SHA-256 | `64be09da126642ab87e303ccde53f34c9115500856ceef1667c9defe66673342` (identical to the signed EFI) |
| Secure Boot | `sbverify`: `Signature verification OK` |
| `/app2.js` | `GET /app2.js` HTTP 200, `bytes=43596`, exact match to `575b913a:assets/app2.js` |

## Live R640 target

| Field | Value |
|-------|-------|
| Host | Dell PowerEdge R640, service tag `D0324Y2` |
| Secure Boot | UEFI Secure Boot |
| Endpoint | `https://10.99.99.201:8443` |
| Running build | `build_sha=85a6f9638bf2`, CI run `53043678258` |
| Clock | `1798758413` |
| Guests | All 9 existing thick guests intact: `#3 raynusrv2` running on Node 0 `c0`/`c1`, `#4 RayNuSrv3` Windows, `#5` template. |
| C16 iDRAC9 | `Thermal 4 max 23C · fans 16 · PSU 2/2 · 173 W · Storage OK 2 VDs · 5 drives` |

## Live REST proof

| Request | Live reply |
|---------|------------|
| Unauthenticated `GET /perc/thin` | HTTP `401 unauthorized` |
| Initial passive `GET /perc/thin` (`X-Raynu-Idle: 1`) | HTTP `200`, `exists=false`, `disks=[]` |
| `POST /perc/thin/pool {"pool_mib":16}` | HTTP `400 small` |
| `POST /perc/thin/pool {"pool_mib":128}` | HTTP `200`, `pool_off=137440002048`, `pool_bytes=134217728`, `data_bytes=133169152` |
| Duplicate `POST /perc/thin/pool` | HTTP `409 exists` |
| Carve thin disk `#10` (256 MiB) | `off=137574219776` `@131201 MiB` |
| Carve thin disk `#11` (256 MiB) | `off=137575268352` `@131202 MiB` (exact 1 MiB token separation from `#10`) |
| Passive `GET /perc/thin` with two thin disks | `virtual_total_bytes=536870912`, `allocated_bytes=0`, `free_bytes=133169152`, `overcommit_pct=403`, `used_pct=0`, `warn_80=false`, `warn_95=false` |
| `GET /perc/guests` | `thin=true`, `allocated_bytes=0` on both thin disks |

## Datastore UI

The live Datastore page rendered the **Thin Provisioning** card above the C16 **Disk & Controller Health** panel:

- `Pool 128 MiB · allocated 0 / virtual 512 MiB · overcommit 403%`
- `THIN @131201 MiB · 0 / 256 MiB`
- `THIN @131202 MiB · 0 / 256 MiB`

## Cross-feature and pool 409 guards

All 7 guards verified live:

| Action | Live reply |
|--------|------------|
| `POST /perc/thin/pool/delete` while thin disks exist | `409 busy` |
| `grow` on a thin disk | `409 thin` |
| `template` on a thin disk | `409 thin` |
| `clone` on a thin disk | `409 thin` |
| `snapshots` on a thin disk (`{"name":"s1","memory":false}`) | `409 thin` |
| C14 `GET /chunk` on a thin disk | `409 thin` |
| C14 `POST /flush` on a thin disk | `409 thin` |

## Teardown

Deleted both thin disks (`200 deleted`) and then the thin pool (`200 deleted`). `GET /perc/thin` returned `exists=false`, the Datastore card went back to `No thin pool`, and all 9 thick disks were untouched. Clean E10 `POST /auth/logout` returned `200 revoked:1`.

## Scope honesty

- Live iron verified pool creation on LD1, 403% virtual overcommit (512 MiB across two 256 MiB thin disks on a 128 MiB pool), Datastore UI, all 7 cross-feature/pool 409 guards, and full teardown without disturbing existing thick guests #1-#9.
- Lazy on-write 1 MiB slab allocation from a booted guest OS (`virtio-blk` / NVMe), sparse zero-read / zero-write no-alloc, `pool_full` I/O refusal and 80%/95% warning thresholds, A/B superblock recovery across host reboot, multi-vCPU concurrent slab allocation, >64 map-sector reclaim, 260-cycle `disk_id` reuse, and fail-closed CRC-error handling were verified by host unit tests (`mgmt/thin_store_test.rs`) rather than guest-OS-installed or fault-injected on live iron.

## What this close does not do

**C12 lived.** `C15` is in flight on PR #548. Wave 13 stays current and open (4 lived / 1 in flight / 5 planned: `C12`, `C13`, `C14`, and `C16` lived; `C15` in flight). S1 stays 68 of 68. Final is 91 of 134 (1 in flight, 43 planned). GitHub Latest stays `v0.1.9-wave9-closed`. HDA stays `99%` / `0.0 months`. Not a tag.
