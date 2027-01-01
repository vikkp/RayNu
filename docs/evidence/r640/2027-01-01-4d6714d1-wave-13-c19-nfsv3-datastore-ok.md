# 2027-01-01 — Wave 13 C19 lived (external NAS datastore: stateless NFSv3 over host TCP/IP)

STATUS=closed

**C19 lived.** Stateless NFSv3 datastore (MOUNT v3, file CRUD, disk export/import) lived on the R640 over HTTPS under UEFI Secure Boot through the REST API and the Datastore page. Wave 13 stays current and open (6 lived / 1 in flight / 3 planned: `C12`, `C13`, `C14`, `C15`, `C16`, and `C19` lived; `C18` in flight; `C9`, `C10`, and `C11` planned). S1 stays 68 of 68. Final is 93 of 134 (1 in flight, 40 planned). GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). HDA stays **99%** and **0.0 months**. This is not a tag and not Final GA.

PR [#553](https://github.com/vikkp/RayNu/pull/553) (`cursor/wave-13-c19-nfsv3-datastore-5384`) merged to `main` with a regular merge as `da88cb3ed9cb6e6b87a28cd24b3567565c292c0c` (parent 1: `28682d6ece6eff519b894b64b67535faca95d798` PR #555, parent 2: audited source `139f95214b68a1d110cd4678bd6ef982ec9e7310`). The audited source HEAD `139f95214b68a1d110cd4678bd6ef982ec9e7310` is a parent of that merge (Nindak Pass-2 GO + Post-Iron FINAL GO FOR MERGE).

## Build

| Field | Value |
|-------|-------|
| Feature PR | PR #553 (`cursor/wave-13-c19-nfsv3-datastore-5384`) |
| Merged `main` | `da88cb3ed9cb6e6b87a28cd24b3567565c292c0c` (regular merge; parent 1 `28682d6ece6eff519b894b64b67535faca95d798` PR #555, parent 2 `139f95214b68a1d110cd4678bd6ef982ec9e7310`) |
| Audited source HEAD | `139f95214b68a1d110cd4678bd6ef982ec9e7310` |
| Live R640 build | SPA / COM2 stamp `build_sha=4d6714d1d990` |
| CI | run [`53134587836`](https://github.com/vikkp/RayNu/actions/runs/53134587836) (PR merge-ref build for HEAD `139f9521`) |
| Unsigned EFI | 4,612,608 B, SHA-256 `58a3fc41b885d2b66d090a4fb865e49a4ee2eb0b1d47da16ff07fba055d5863c` |
| Signed EFI | 4,614,176 B, SHA-256 `ed52c9c06c8da891c342bd822f0fa3f6244ef53f1e97385ff1f54ca649497e30` |
| Cruzer `/mnt/EFI/BOOT/BOOTX64.EFI` SHA-256 | `ed52c9c06c8da891c342bd822f0fa3f6244ef53f1e97385ff1f54ca649497e30` (identical to the signed EFI) |
| Secure Boot | `sbverify`: `Signature verification OK` |
| `/app2.js` | `GET /app2.js` HTTP 200, `bytes=51765`, exact match to `139f9521:assets/app2.js` |
| Size | within ADR-003 15 MB cap and A7 v2 8 MiB OTA slot |

## Live R640 target

| Field | Value |
|-------|-------|
| Host | Dell PowerEdge R640, service tag `D0324Y2` |
| Secure Boot | UEFI Secure Boot (RayNu-F 2.0) |
| Endpoint | `https://10.99.99.201:8443` |
| Running build | `build_sha=4d6714d1d990`, CI run `53134587836` |
| Clock | `1798808123` |
| Update | `active 1 / pending none / durable no / saved` |
| Guests | All 9 standing thick guests intact: `#3 raynusrv2` running on Node 0 `c0`/`c1`. PR #542 custom names `Alpine 2 8192` and `RayNuSrv3` restored across reboot. |
| C16 iDRAC9 | `Thermal 4 max 22C · fans 16 · PSU 2/2 · 165 W · Storage OK 2 VDs · 5 drives` |
| LOM | dual LOM 3/4 UP |

## Live REST proof

Live REST (`https://10.99.99.201:8443`) against a local RFC 1813/5531 dual-port server on `10.6.0.6` (`mount_port=20048`, `nfs_port=2049`).

| Request | Live reply |
|---------|------------|
| Unauthenticated `GET /perc/nfs` | HTTP `401 unauthorized` |
| Passive `GET /perc/nfs` (`X-Raynu-Idle: 1`) | HTTP `200` clean defaults (`mounted: false`, `busy: false`, `host: "0.0.0.0"`, `export: ""`, `files: []`) |
| `POST /perc/nfs/config` `export="no-slash"` | HTTP `400 badexport` |
| `POST /perc/nfs/config` `enabled="yes"` | HTTP `400 badjson` |
| `POST /perc/nfs/config` `nfs_port=99999` | HTTP `400 badport` |
| Valid `POST /perc/nfs/config` | HTTP `200` |
| `POST /perc/nfs/mount` | HTTP `200 {"ok":true,"started":true}` |
| `GET /perc/nfs` after mount | `mounted: true`, `tbytes: 10737418240`, `abytes: 8589934592`, `last_ok: true`, `files: [{"name":"seed1m.raw","fileid":100,"size":1048576}]` (server logged mnt `"/exports/raynu"`) |

## Stateless file CRUD

CREATE → WRITE(`FILE_SYNC`) → READ → REMOVE of `smoke.bin`.

| Step | Live reply |
|------|------------|
| `POST /perc/nfs/files/create` `{"name":"smoke.bin"}` | HTTP `200`; listed `smoke.bin` (`fileid 101`, `size 0`) |
| `POST /perc/nfs/files/rw` write 22 B (`RAYNU-C19-LIVE-IRON-OK`) | HTTP `200`, `sha256 d09508605a15e5f6ae5fc2e8e78b89a91fbee004ae1cecdc022abbdaee5ec915` |
| `POST /perc/nfs/files/rw` read | HTTP `200`, exact match `bytes=22`, identical `sha256`, Base64 `UkFZTlUtQzE5LUxJVkUtSVJPTi1PSw==` |
| `POST /perc/nfs/files/delete` `{"name":"smoke.bin"}` | HTTP `200`; files returned to `[seed1m.raw]` |

## Cross-feature guards

Carved temp 64 MiB disk (`off=137440002048`).

| Request | Live reply |
|---------|------------|
| `POST /perc/nfs/export-disk` on running `#3` (`19327352832`) | HTTP `409 running` |
| `POST /perc/nfs/import-disk` on template `#5` (`73015492608`) | HTTP `409 template` |
| `POST /perc/nfs/export-disk` `disk_off=0` | HTTP `404 nodisk` |

## Bit-exact 1 MiB import

NFSv3 `seed1m.raw` → LD1 `off=137440002048`.

| Field | Live value |
|-------|------------|
| `POST /perc/nfs/import-disk` | HTTP `200` |
| Host `GET /perc/nfs` after completion | `last_ok: true`, `last_bytes: 1048576`, `last_sha256: bbecb74c9064df7164c990addc7e1462df9b9f8b66d113a1431173d64ec6e39f` |
| Match | `last_sha256` equals the server seed SHA-256 |

## Bit-exact 64 MiB export

LD1 `off=137440002048` → NFSv3 `export64m.raw`. `POST /perc/nfs/export-disk` → HTTP `200`.

| Request | Live reply |
|---------|------------|
| Mid-export C14 `GET /perc/disks/137440002048/chunk/0/512` | HTTP `409 nfs_busy` |
| Mid-export `POST /perc/disks/137440002048/template` | HTTP `409 nfs_busy` |
| Mid-export `POST /perc/backup/run` | HTTP `409 nfs_busy` |
| Mid-export `POST /perc/nfs/unmount` | HTTP `409 busy` |
| Host `GET /perc/nfs` after completion | `last_ok: true`, `last_bytes: 67108864`, `last_sha256: ff525ba6e646cc0603bd7da7e4dd9b0cb08374c32e54301e0108e648bb259cc8` |
| Server COMMIT log | `bytes=67108864` `sha256=ff525ba6e646cc0603bd7da7e4dd9b0cb08374c32e54301e0108e648bb259cc8` |
| Match | host `last_sha256` equals the server COMMIT SHA-256 |

## Datastore UI

The live Datastore page rendered the **NFSv3 Datastore** card above **Disk & Controller Health (iDRAC Redfish)**:

- status `mounted · 8192 / 10240 MiB · ff525ba6e646cc06`
- file row `seed1m.raw 1048576 [Delete]`
- **Create file** controls

## Teardown

`POST /perc/disks/137440002048/delete` returned HTTP `200 deleted`. `POST /perc/nfs/unmount` returned HTTP `200` and `GET /perc/nfs` showed `mounted: false`, `last_ok: true`. E10 `POST /auth/logout` returned `200 revoked:1`.

## Scope honesty

- Live R640 iron verified dual-port RFC 1813/5531 MOUNT3 (20048) -> NFSv3 (2049) over LOM 3 against a local Python RFC 1813/5531 server on 10.6.0.6 (explicit ports), stateless CREATE/WRITE(FILE_SYNC)/READ/REMOVE/FSSTAT/READDIRPLUS, bit-exact 1 MiB import and 64 MiB export with COMMIT, mid-export 409 nfs_busy/busy guards, visual rendering of the Datastore NFSv3 card (not interactive clicking of card buttons), and best-effort unmount cleanup after server exit.
- Dynamic Portmapper v2 (TCP port 111 PMAP_GETPORT), live wire MOUNT3_UMNT reply while server is online, commercial NAS appliance interop, cross-reboot RAYNUNFS (seed_lba - 6) restore, CREATE n==0 LOOKUP fallback, oversize READ rejection, short-write SHA-256 handling, and remaining disk_store/clone/snap/start 409 guards were verified by host unit tests (mgmt/nfs_store_test.rs) rather than fault-injected on live iron.

## What this close does not do

**C19 lived.** Wave 13 stays current and open (6 lived / 1 in flight / 3 planned: `C12`, `C13`, `C14`, `C15`, `C16`, and `C19` lived; `C18` in flight; `C9`, `C10`, and `C11` planned). S1 stays 68 of 68. Final is 93 of 134 (1 in flight, 40 planned). GitHub Latest stays `v0.1.9-wave9-closed`. HDA stays `99%` / `0.0 months`. Not a tag.
