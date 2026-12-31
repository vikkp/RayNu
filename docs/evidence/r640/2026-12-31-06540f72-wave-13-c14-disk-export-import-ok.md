# 2026-12-31 — Wave 13 C14 lived (export / import guest disks: raw, qcow2, VMDK)

STATUS=closed

**C14 lived.** Export and import of a guest disk as `raw`, `qcow2`, and `vmdk` lived on the R640 over HTTPS under UEFI Secure Boot, driven by the `raynu` operator CLI. Wave 13 stays current and open (3 lived / 0 in flight / 7 planned: `C13`, `C14`, and `C16` lived). S1 stays 68 of 68. Final is 90 of 134 (0 in flight, 44 planned). GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). HDA stays **99%** and **0.0 months**. This is not a tag and not Final GA.

PR [#549](https://github.com/vikkp/RayNu/pull/549) (`cursor/wave-13-c14-disk-export-import`) merged to `main` with a regular merge as `0f36531a2272cfc14b159e370e8c24f9f381ad09`. The audited source HEAD `a4789b28884dc69f65e8511180a88590078eb8c9` is a parent of that merge.

## Build

| Field | Value |
|-------|-------|
| Feature PR | PR #549 (`cursor/wave-13-c14-disk-export-import`) |
| Merged `main` | `0f36531a2272cfc14b159e370e8c24f9f381ad09` (regular merge) |
| Audited source HEAD | `a4789b28884dc69f65e8511180a88590078eb8c9` |
| Live R640 build | SPA / COM2 stamp `build_sha=06540f72c46f` |
| CI | run [`53033309283`](https://github.com/vikkp/RayNu/actions/runs/53033309283) |
| Unsigned EFI | 4,442,624 B, SHA-256 `9d6b255cc97fd13a048f08dccb1689b87fbc03e57b6b5ffb780c97d32fabccba` |
| Signed EFI | 4,444,192 B, SHA-256 `d1b3b01706a913fbbd97c76d310dc5032be6f7374d4e4745a12846dfa55f3095` |
| Cruzer `/mnt/EFI/BOOT/BOOTX64.EFI` SHA-256 | `d1b3b01706a913fbbd97c76d310dc5032be6f7374d4e4745a12846dfa55f3095` (identical to the signed EFI) |
| Secure Boot | `sbverify`: `Signature verification OK` |
| `/app2.js` | `GET /app2.js` HTTP 200, `bytes=38893`, exact match to `a4789b28:assets/app2.js` |

## Live R640 target

| Field | Value |
|-------|-------|
| Host | Dell PowerEdge R640, service tag `D0324Y2` |
| Secure Boot | UEFI Secure Boot |
| Endpoint | `https://10.99.99.201:8443` |
| Running build | `build_sha=06540f72c46f`, CI run `53033309283` |
| Clock | `1798752279` |
| Guests | 9 guests intact. `#3 raynusrv2` running on Node 0 `c0`/`c1`. PR #542 custom names `Alpine 2 8192` and `RayNuSrv3` restored across reboot. |
| C16 iDRAC9 | `Thermal 4 max 25C · fans 16 · PSU 2/2 · 175 W · Storage OK 2 VDs · 5 drives` |

## Live `raynu` CLI round-trip

The `raynu` CLI was built from `a4789b28` on macOS and run against `https://10.99.99.201:8443` with `--insecure`.

| Step | Live result |
|------|-------------|
| Source image | 64 MiB (`67,108,864 B`) synthetic sparse `raw` image, `SRC_SHA=5913bef6370de5f5524c1053bfe7249ebf69581b746e4126c360c1b35da8e566` |
| `disk import` raw (auto-carve, `--name C14-Test`) | `off=137440002048`, `bytes=67108864`, `format="raw"`, `sha256=5913bef6370de5f5524c1053bfe7249ebf69581b746e4126c360c1b35da8e566` |
| `disk export --format raw` | `67,108,864 B`, raw `sha256=5913bef6370de5f5524c1053bfe7249ebf69581b746e4126c360c1b35da8e566` |
| `disk export --format qcow2` | sparse `qcow2`, `589,824 B`, raw `sha256=5913bef6370de5f5524c1053bfe7249ebf69581b746e4126c360c1b35da8e566` |
| `disk export --format vmdk` | sparse `vmdk`, `327,680 B`, raw `sha256=5913bef6370de5f5524c1053bfe7249ebf69581b746e4126c360c1b35da8e566` |
| Non-TTY `disk import --off 137440002048` without `--yes` | exited `rc=2` (`needs confirmation; pass --yes in non-interactive mode`) |
| Overwrite `disk import` of `qcow2` (`--off 137440002048 --yes`) | accepted |
| Overwrite `disk import` of `vmdk` (`--off 137440002048 --yes`) | accepted |
| Final `disk export --format raw` | `AFTER_VMDK_SHA=5913bef6370de5f5524c1053bfe7249ebf69581b746e4126c360c1b35da8e566` (matches the source) |

All three export formats and both overwrite imports reproduced the exact raw SHA-256 of the source image.

## Negative firmware guards

| Request | Live reply |
|---------|------------|
| Running guest `#3` (`19327352832`) `GET /chunk` | `409 running` |
| Template `#5` (`73015492608`) `POST /chunk` | `409 template` |
| Template `#5` (`73015492608`) `POST /flush` | `409 template` |
| Unknown disk `999999` | `404 nodisk` |
| Unauthenticated | `401 unauthorized` |
| Unaligned offset `123` | `400 badrange` |

## Cleanup

`POST /perc/disks/137440002048/delete` returned HTTP 200 `deleted`. Clean E10 `POST /auth/logout` returned HTTP 200 `revoked:1`.

## Scope honesty

- Live iron round-trip used a 64 MiB synthetic sparse test image with `--insecure` rather than booting an imported OS image or running external `qemu-img check` on the exported files.
- Paused/cloning/snapshotting 409 guards, pipelined keep-alive Content-Length slicing, QCOW2 backing-file/huge-L1 rejection, VMDK multi-extent/delta/footer rejection, hosted descriptor+flat VMDK import, and keep-alive transient retry were verified by unit/E2E tests in `mgmt/disk_xfer_test.rs` and `raynu_cli/` rather than fault-injected on live iron.
- `RAYNU-V-AUDIT: DiskFlushed` is a host-log audit line outside the chained audit export.

## What this close does not do

**C14 lived.** Wave 13 stays current and open (3 lived / 0 in flight / 7 planned: `C13`, `C14`, and `C16` lived). S1 stays 68 of 68. Final is 90 of 134 (0 in flight, 44 planned). GitHub Latest stays `v0.1.9-wave9-closed`. HDA stays `99%` / `0.0 months`. Not a tag.
