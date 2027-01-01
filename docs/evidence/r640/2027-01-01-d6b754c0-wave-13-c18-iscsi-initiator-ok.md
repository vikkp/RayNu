# 2027-01-01 — Wave 13 C18 lived (external 3-tier SAN storage: native host-side iSCSI initiator with CHAP and MPIO)

STATUS=closed

**C18 lived.** Native RFC 7143 iSCSI initiator with CHAP and dual-path MPIO lived on the R640 over HTTPS under UEFI Secure Boot through the REST API and the Datastore page. Wave 13 stays current and open (7 lived / 0 in flight / 3 planned: `C12`, `C13`, `C14`, `C15`, `C16`, `C18`, and `C19` lived; `C9`, `C10`, and `C11` planned). S1 stays 68 of 68. Final is 94 of 134 (0 in flight, 40 planned). GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). HDA stays **99%** and **0.0 months**. This is not a tag and not Final GA.

PR [#554](https://github.com/vikkp/RayNu/pull/554) (`cursor/wave-13-c18-iscsi-initiator`) merged to `main` with a regular merge as `97f855ed490ebb64751cbb93eae99a8e8d96a718` (parent 1: `0972e20995f52524a25c624aed66e065b175384d` PR #556, parent 2: audited source `38d9cf1b1f427d1a19750cd62af2fa2de4fba0b0`). The audited source HEAD `38d9cf1b1f427d1a19750cd62af2fa2de4fba0b0` is a parent of that merge (Nindak Pass-3 GO + Sync Re-Audit GO + Post-Iron FINAL GO FOR MERGE).

## Build

| Field | Value |
|-------|-------|
| Feature PR | PR #554 (`cursor/wave-13-c18-iscsi-initiator`) |
| Merged `main` | `97f855ed490ebb64751cbb93eae99a8e8d96a718` (regular merge; parent 1 `0972e20995f52524a25c624aed66e065b175384d` PR #556, parent 2 `38d9cf1b1f427d1a19750cd62af2fa2de4fba0b0`) |
| Audited source HEAD | `38d9cf1b1f427d1a19750cd62af2fa2de4fba0b0` |
| Live R640 build | SPA / COM2 stamp `build_sha=d6b754c07049` |
| CI | run [`53146121506`](https://github.com/vikkp/RayNu/actions/runs/53146121506) (PR merge-ref build for HEAD `38d9cf1b`) |
| Unsigned EFI | 4,674,560 B, SHA-256 `bafc91c54828dc3a07d3c41b1bb4a1ebee9f01bbc15fe40d83af02bda256bf5a` |
| Signed EFI | 4,676,128 B, SHA-256 `e9ca4f2c37b162f46eef66fcccc79bca3eae0e8c336777457122fb9c9ed11ea6` |
| Cruzer `/mnt/EFI/BOOT/BOOTX64.EFI` SHA-256 | `e9ca4f2c37b162f46eef66fcccc79bca3eae0e8c336777457122fb9c9ed11ea6` (identical to the signed EFI) |
| Secure Boot | `sbverify`: `Signature verification OK` |
| `/app2.js` | `GET /app2.js` HTTP 200, `bytes=56068`, exact match to `38d9cf1b:assets/app2.js` |
| Size | within ADR-003 15 MB cap and A7 v2 8 MiB OTA slot |

## Live R640 target

| Field | Value |
|-------|-------|
| Host | Dell PowerEdge R640, service tag `D0324Y2` |
| Secure Boot | UEFI Secure Boot (RayNu-F 2.0) |
| Endpoint | `https://10.99.99.201:8443` |
| Running build | `build_sha=d6b754c07049`, CI run `53146121506` |
| Clock | `1798812560` |
| Update | `active 1 / pending none / durable no / saved` |
| Guests | All 9 standing thick guests intact: `#3 raynusrv2` running on Node 0 `c0`/`c1`. PR #542 custom names `Alpine 2 8192` and `RayNuSrv3` restored across reboot. |
| C16 iDRAC9 | `Thermal 4 max 22C · fans 16 · PSU 2/2 · 165 W · Storage OK 2 VDs · 5 drives` |
| LOM | dual LOM 3/4 UP |
| C19 | `RAYNUNFS` config restored across reboot (`10.6.0.6:/exports/raynu`, ports `2049`/`20048`) |

## Live REST proof

Live REST (`https://10.99.99.201:8443`) against a local RFC 7143 dual-portal target on `10.6.0.6:3260` and `10.6.0.6:3261`.

| Request | Live reply |
|---------|------------|
| Unauthenticated `GET /perc/iscsi` | HTTP `401 unauthorized` |
| Passive `GET /perc/iscsi` (`X-Raynu-Idle: 1`) | HTTP `200` clean defaults (`logged_in: false`, `busy: false`, `has_chap: false`, path0/path1 `disconnected`) |
| `POST /perc/iscsi/config` half-CHAP (`chap_user` without `chap_secret`) | HTTP `400 badchap` |
| `POST /perc/iscsi/config` `lun=20000` | HTTP `400 badlun` |
| `POST /perc/iscsi/config` trailing JSON | HTTP `400 badjson` |

## Dual-portal SendTargets discovery

`POST /perc/iscsi/discover` (`SendTargets=All`) returned both portals under `iqn.2026-09.io.raynu:lab-lun0` (`10.6.0.6:3260` and `10.6.0.6:3261`), `last_ok: true`, and a clean server logout.

## CHAP and multi-PDU login

| Step | Live reply |
|------|------------|
| Wrong secret (`wrong-secret`) | Target logged `chap_fail` on path 0. Host `logged_in: false`, `last_ok: false`, `last_err: "auth"`, `path0.state: "failed"` |
| Valid secret (`c18-chap-secret`) | Target logged `chap_ok` + `login_full` on **both** path 0 (multi-PDU OperRecv T=0 → OperConfirm T=1 → STAGE_FULL) and path 1. Host `logged_in: true`, `vendor: "RAYNU"`, `product: "C18-MPIO-SAN"`, `capacity: 67108864`, `block_size: 512`, `has_chap: true` (secret redacted), `active_path: 0`, `failover_count: 0`, `path0.state: "ready"`, `path1.state: "ready"` |
| Logged-in `POST /perc/iscsi/discover` | HTTP `409 logged_in` |
| Logged-in `POST /perc/iscsi/config` | HTTP `409 logged_in` |

## Live 4 KiB SCSI WRITE and READ

Expected SHA-256 `10912fc03b3b23cb3e1dbd95ace73ee04389751bd651e06ed5b9ee0c0cb303c4`.

| Request | Live reply |
|---------|------------|
| `WRITE(10)` lba=0 4096 B on path 0 | `last_ok: true`, `path_used: 0`, exact SHA-256 |
| `READ(10)` lba=0 4096 B on path 0 | `last_ok: true`, `path_used: 0`, exact SHA-256 |

## Dual-path MPIO failover and Probe recovery

Dropped Path 0 (`3260`) while logged in and issued `READ(10)` lba=0 4096 B. The R640 marked `path0` `degraded`, failed over to Path 1 (`3261`), and retried transparently: `last_ok: true`, `path_used: 1`, `active_path: 1`, `failover_count: 1`, identical SHA-256 `10912fc03b3b23cb3e1dbd95ace73ee04389751bd651e06ed5b9ee0c0cb303c4` (zero data loss). Restored Path 0 (`3260`) and ran `POST /perc/iscsi/probe`. The target logged fresh `chap_ok` + `login_full` on path 0. Host restored `path0.state: "ready"` alongside `path1.state: "ready"`.

## Cross-feature guards and bit-exact 64 MiB import

iSCSI LUN → LD1 `off=137440002048`.

| Request | Live reply |
|---------|------------|
| `POST /perc/iscsi/export-disk` on running `#3` (`19327352832`) | HTTP `409 running` |
| `POST /perc/iscsi/import-disk` on template `#5` (`73015492608`) | HTTP `409 template` |
| `POST /perc/iscsi/import-disk` `disk_off=0` | HTTP `404 nodisk` |
| `POST /perc/iscsi/import-disk` `lun_lba=1000` | HTTP `400 badlba` |
| Mid-import C14 `GET /chunk` | HTTP `409 iscsi_busy` |
| Mid-import `POST /perc/disks/137440002048/template` | HTTP `409 iscsi_busy` |
| Mid-import `POST /perc/backup/run` | HTTP `409 iscsi_busy` |
| Completed import | 67,108,864 B (8,192 SCSI `READ(10)` commands on Path 1, `path1.cmds_ok: 8195`, `cmds_err: 0`) |
| Host `last_sha256` | `b613b0e880a4021240f7f8fd038270d11908d6f28aac66d3a95ccd45aba81940` == server `lun_sha256` |

## Datastore UI

The live Datastore page rendered the **iSCSI SAN (MPIO)** card between **NFSv3 Datastore** and **Disk & Controller Health (iDRAC Redfish)**:

`RAYNU C18-MPIO-SAN 64 MiB · P0 ready 8/2 · P1 ready 350/0 · active 1 · fo 1 · 10912fc03b3b23cb · iqn.2026-09.io.raynu:lab-lun0,iqn.2026-09.io.raynu:lab-lun0`

## Teardown

`POST /perc/iscsi/logout` returned HTTP `200`. The target logged logout on **both** path 0 and path 1. Host `logged_in: false`, `last_ok: true`, path0/path1 `disconnected`. `POST /perc/disks/137440002048/delete` returned HTTP `200 deleted`. E10 `POST /auth/logout` returned `200 revoked:1`.

## Scope honesty

- Live R640 iron verified dual-portal RFC 7143 iSCSI over LOM 3 against a local Python RFC 7143 dual-portal target on 10.6.0.6:3260/3261 (SendTargets discovery, CHAP failure and success, multi-PDU operational login, INQUIRY, READ CAPACITY(10), 4 KiB WRITE+R2T+Data-Out & READ, live Path-0 drop MPIO failover to Path 1 with transparent retry and Probe reconnect recovery, bit-exact 64 MiB import-disk with mid-transfer 409 iscsi_busy guards, visual rendering of the Datastore iSCSI card, and dual-path Logout).
- Commercial 3-tier SAN array interop (PowerStore/ME4/ME5/Pure/NetApp), MPIO round_robin policy, export-disk with SYNCHRONIZE CACHE(10), READ CAPACITY(16) (>2 TiB LUNs), cross-reboot RAYNUISC (seed_lba - 7) restore, interactive clicks of Datastore card buttons, live mutual C18 x C19 409 contention, and silently blackholed STALL_MS timeout failover/probe/logout paths were verified by host unit tests (mgmt/iscsi_store_test.rs and mgmt/nfs_store_test.rs) rather than fault-injected on live iron.

## What this close does not do

**C18 lived.** Wave 13 stays current and open (7 lived / 0 in flight / 3 planned: `C12`, `C13`, `C14`, `C15`, `C16`, `C18`, and `C19` lived; `C9`, `C10`, and `C11` planned). S1 stays 68 of 68. Final is 94 of 134 (0 in flight, 40 planned). GitHub Latest stays `v0.1.9-wave9-closed`. HDA stays `99%` / `0.0 months`. Not a tag.
