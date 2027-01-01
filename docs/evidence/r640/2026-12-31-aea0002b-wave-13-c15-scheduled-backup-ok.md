# 2026-12-31 — Wave 13 C15 lived (scheduled backup hook: export to a network target)

STATUS=closed

**C15 lived.** Scheduled backup (persist a target, stream a stopped thick disk over HTTP PUT on LOM 3) lived on the R640 over HTTPS under UEFI Secure Boot through the REST API and the Datastore page. Wave 13 stays current and open (5 lived / 0 in flight / 5 planned: `C12`, `C13`, `C14`, `C15`, and `C16` lived; `C9`, `C10`, `C11`, `C18`, and `C19` planned). S1 stays 68 of 68. Final is 92 of 134 (0 in flight, 42 planned). GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). HDA stays **99%** and **0.0 months**. This is not a tag and not Final GA.

PR [#548](https://github.com/vikkp/RayNu/pull/548) (`cursor/wave-13-c15-scheduled-backup`) merged to `main` with a regular merge as `071d1e9ff68f37b7014004c952a0b936b8380737` (parent 1: `81158e9985f4fba41d3a95d389418c093b757b70` PR #551, parent 2: audited source `aea0002b03fb9504c7949177fc16d0c445ce5a16`). The audited source HEAD `aea0002b03fb9504c7949177fc16d0c445ce5a16` is a parent of that merge (Nindak Pass-4 GO + Sync Re-Audit GO + Post-Iron FINAL GO FOR MERGE).

## Build

| Field | Value |
|-------|-------|
| Feature PR | PR #548 (`cursor/wave-13-c15-scheduled-backup`) |
| Merged `main` | `071d1e9ff68f37b7014004c952a0b936b8380737` (regular merge; parent 1 `81158e9985f4fba41d3a95d389418c093b757b70` PR #551, parent 2 `aea0002b03fb9504c7949177fc16d0c445ce5a16`) |
| Audited source HEAD | `aea0002b03fb9504c7949177fc16d0c445ce5a16` |
| Live R640 build | SPA / COM2 stamp `build_sha=aea0002b03fb` |
| CI | run [`53054622345`](https://github.com/vikkp/RayNu/actions/runs/53054622345) |
| Unsigned EFI | 4,564,992 B, SHA-256 `5834ac70fa1f85af198781b78060a264a0ee6699b72744db2c63bb475cdfadf8` |
| Signed EFI | 4,566,560 B, SHA-256 `dff0c1f9478bcb36a82086fac30164f0b64828e8617e1450490f213915ed47b0` |
| Cruzer `/mnt/EFI/BOOT/BOOTX64.EFI` SHA-256 | `dff0c1f9478bcb36a82086fac30164f0b64828e8617e1450490f213915ed47b0` (identical to the signed EFI) |
| Secure Boot | `sbverify`: `Signature verification OK` |
| `/app2.js` | `GET /app2.js` HTTP 200, `bytes=48217`, exact match to `aea0002b:assets/app2.js` |
| Size | within ADR-003 15 MB cap and A7 v2 8 MiB OTA slot |

## Live R640 target

| Field | Value |
|-------|-------|
| Host | Dell PowerEdge R640, service tag `D0324Y2` |
| Secure Boot | UEFI Secure Boot (RayNu-F 2.0) |
| Endpoint | `https://10.99.99.201:8443` |
| Running build | `build_sha=aea0002b03fb`, CI run `53054622345` |
| Clock | `1798760806` |
| Update | `active 1 / pending none / durable no / saved` |
| Guests | All 9 standing thick guests intact: `#3 raynusrv2` running on Node 0 `c0`/`c1`. PR #542 custom names `Alpine 2 8192` and `RayNuSrv3` restored across reboot. |
| C16 iDRAC9 | `Thermal 4 max 25C · fans 16 · PSU 2/2 · 175 W · Storage OK 2 VDs · 5 drives` |
| LOM | dual LOM 3/4 UP 100 FULL |

## Live REST proof

| Request | Live reply |
|---------|------------|
| Unauthenticated `GET /perc/backup` | HTTP `401 unauthorized` |
| Passive `GET /perc/backup` (`X-Raynu-Idle: 1`) | HTTP `200` clean defaults (`enabled: false`, `disk_off: 0`, `interval_mins: 60`, `host: "0.0.0.0"`, `port: 0`, `path: ""`, `has_token: false`, `running: false`) |
| `POST /perc/backup/config` `disk_off=0` | HTTP `404 nodisk` |
| `POST /perc/backup/config` `interval_mins=5` | HTTP `400 badinterval` |
| `POST /perc/backup/config` `path="/bad path"` | HTTP `400 badpath` |
| Valid `POST /perc/backup/config` | HTTP `200` with `has_token: true` (secret redacted, zero cleartext token returned) |
| `POST /perc/backup/run` `disk_off=0` | HTTP `404 nodisk` |
| `POST /perc/backup/run` running guest `#3` (`19327352832`) | HTTP `409 running` |
| Mid-backup C14 `GET /perc/disks/137440002048/chunk/0/512` while streaming `off=137440002048` | HTTP `409 backing_up` |
| Mid-backup `POST /perc/backup/config` | HTTP `409 busy` |
| Mid-backup `POST /perc/backup/run` | HTTP `409 busy` |

## Bit-exact 64 MiB HTTP PUT backup

Carved temp 64 MiB disk (`off=137440002048`, `bytes=67108864`), wrote 4096 B head pattern + flush (`200`), `POST /perc/backup/run` → `200 {"ok":true,"started":true}`. Streamed over LOM 3 to `10.6.0.6:9000/backup/c15-test.raw`.

| Field | Live value |
|-------|------------|
| Host `GET /perc/backup` after completion | `last_ok: true`, `last_bytes: 67108864`, `last_unix: 1798761037`, `last_err: ""`, `last_sha256: 079c9e9cd191ada77f00b696e04c2a0b6bf8a333b0a9afacfae113ca3a71c4e4` |
| Receiver log | `status 200`, path `"/backup/c15-test.raw"`, `auth_ok: true`, `disk_off "137440002048"`, `rx_bytes 67108864`, `rx_sha256: 079c9e9cd191ada77f00b696e04c2a0b6bf8a333b0a9afacfae113ca3a71c4e4` |
| Match | `last_sha256 == rx_sha256` |

## Live early-401 rejection

Pointed config at `10.6.0.6:9001/backup/reject.raw` returning HTTP 401. Host aborted early after `16,184 B` (`running: false`, `last_ok: false`, `last_err: "http 401"`, `last_bytes: 16184`).

## Datastore UI

The live Datastore page rendered the **Scheduled Backup** card between **Thin Provisioning** and **Disk & Controller Health (iDRAC Redfish)**:

- redacted `"saved"` token placeholder
- PR #542 custom name `"Alpine 2 8192"` in the Disk dropdown
- **Save backup** / **Run backup now** / **Cancel backup** buttons
- live red error badge (`Error http 401 1798761258 0000000000000000`)

## Teardown and forget_disk

`POST /perc/disks/137440002048/delete` returned HTTP `200 deleted`. `GET /perc/backup` confirmed `forget_disk` cleared `enabled: false` and `disk_off: 0`. E10 `POST /auth/logout` returned `200 revoked:1`.

## Scope honesty

- Live R640 iron verified manual on-demand `POST /perc/backup/run` of a carved 64 MiB disk (`off=137440002048`) over plaintext HTTP PUT with bearer auth, mid-stream C14/config/run 409 guards, early 401 rejection, `forget_disk` on delete, and visual rendering of the Datastore Scheduled Backup card (not interactive clicking of card buttons).
- Periodic interval-timer auto-firing (`tick_schedule`), cross-reboot `RAYNUBKP` (`seed_lba - 5`) restore, live mid-stream `POST /perc/backup/cancel`, 409 thin / grow / install / clone / snap / start mid-backup guards, and `save_config` accepting a thin disk at config time while `start_run` / `tick_schedule` fail closed with 409 thin were verified by host unit tests (`mgmt/backup_test.rs`) and code inspection rather than exercised live on iron.

## What this close does not do

**C15 lived.** Wave 13 stays current and open (5 lived / 0 in flight / 5 planned: `C12`, `C13`, `C14`, `C15`, and `C16` lived; `C9`, `C10`, `C11`, `C18`, and `C19` planned). S1 stays 68 of 68. Final is 92 of 134 (0 in flight, 42 planned). GitHub Latest stays `v0.1.9-wave9-closed`. HDA stays `99%` / `0.0 months`. Not a tag.
