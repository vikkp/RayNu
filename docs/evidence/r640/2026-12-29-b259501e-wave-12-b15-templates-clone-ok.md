# 2026-12-29 — Wave 12 B15 lived (templates and clone)

STATUS=closed

**B15 lived.** R640 under UEFI Secure Boot. Wave 12 stays open. `B14`, `B16`–`B18` stay planned. S1 stays 68 of 68. Final catalog moves from 79 to 80 of 134 (planned 54). Area B Final is 18 of 23 (planned 5). Wave 12 is 5 of 9 lived / 4 planned, open. HDA stays **99%** and **0.0 months**. GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). This is not a tag and not Final GA.

PR [#522](https://github.com/vikkp/RayNu/pull/522) merged to `main` as `7b3573dbd4ee5c29019b6bf8e0fe45371dee8e6a`. The flashed source HEAD `a77ce75c2e43d48d914f2b28e789c60c783475d3` is a parent of that merge. COM2 stamped `build: sha=b259501e489d run=52647490851`, matching `refs/pull/522/merge` `b259501e489de45abdf8f31b472f2a7bd13c9bd1`.

## Build

| Field | Value |
|-------|-------|
| Merged `main` | `7b3573dbd4ee5c29019b6bf8e0fe45371dee8e6a` (PR #522) |
| Flashed source HEAD | `a77ce75c2e43d48d914f2b28e789c60c783475d3` (`cursor/wave-12-b15-templates-clone`) |
| COM2 build stamp | `build: sha=b259501e489d run=52647490851` |
| Pull-request merge ref | `refs/pull/522/merge` `b259501e489de45abdf8f31b472f2a7bd13c9bd1` |
| CI | pull-request run [`52647490851`](https://github.com/vikkp/RayNu/actions/runs/52647490851) |
| Unsigned SHA-256 | `fb4ad1570623a21cf8983a66aa76adf161b9eee07aed54cc73263b6928e05b88` |
| Signed stick SHA-256 | `52269f526bf10782dfe5b36d94466d53376ee9b70070ce7e3cef636d62e9648e` |
| Cruzer `/mnt/EFI/BOOT/BOOTX64.EFI` SHA-256 | `52269f526bf10782dfe5b36d94466d53376ee9b70070ce7e3cef636d62e9648e` |
| Secure Boot | signed and `sbverify` `Signature verification OK` |

A rebuild of the source commit does not stamp `b259501e489d` unless `GITHUB_SHA` and `GITHUB_RUN_ID` are those values.

Host: Dell PowerEdge R640, service tag D0324Y2. SPA `https://10.99.99.201:8443/`. Slot 0 Ubuntu `raynusrv2` at `10.99.99.200`. Template disk `b12test`. Clone guest `b15clone` at `10.99.99.206`.

## Template immutability and cross-reboot persistence

Tail disk #5 (`12.0` GiB at `69633` MiB, `off=73015492608`) was marked TEMPLATE. Start, Boot next, vCPUs, Grow, Install ISO, and Delete were disabled on that row.

The TEMPLATE flag, the cloned disk, and the seed survived reboot onto `b259501e489d`. COM2: `boot: C4 disk table rd lba=6190268889 n=6 start=8589934592`, `boot: B12 seed rd lba=6190268854 n=1`.

The 5th cloned tail disk #6 (`12.0` GiB at `81921` MiB, `off=85900394496`, seed `b15clone`) was discovered in Guests. Guests = 6.

## Non-blocking 12 GiB clone and concurrent boot

The 12 GiB async MFI-pool clone ran while `raynusrv2` (`10.99.99.200`, 2 vCPUs, `tsc`) stayed live and responsive (`load average 0.00`).

The cloned VM #6 then booted beside `raynusrv2`: fresh unique vNIC `02:52:4e:62:53:e3`, `10.99.99.206/24`, `clocksource=tsc`. COM2: `boot: guest slot 1 disk bytes=12884901888 spare_off=85900394496`, `guests on=2`, `B21 cores 0:[1.0] 1:[0.1] 2:[0.0]`, `recalls=0`, `steady_wait_max_us=47466`, `life_wait_max_us=0`. Slot 1 reached `b12test login:`.

## CIDATA seed on the booted clone

Inside the booted clone, `/dev/vdb` (`00:04.0`, `64K`, `RO=1`, `raynu-cidata`, CIDATA iso9660) was mounted read-only. `/mnt/meta-data` carried `instance-id: raynu-1400100000` and `local-hostname: b15clone`. `/mnt/user-data` carried `#cloud-config`, `hostname: b15clone`, `manage_etc_hosts: true`, and `users: - name: vikkp`.

## Live clone start and cancel rollback

While both guests ran:

```
RAYNU-V-AUDIT: DiskCarved off=98785296384 bytes=12884901888
boot: B15 clone start src=73015492608 dst=98785296384 bytes=12884901888
RAYNU-V-AUDIT: DiskDeleted off=98785296384
boot: B15 clone canceled dst=98785296384
```

Cancel rolled the destination back. Both guests stayed on.

## Audit export

`raynu-audit(19).json`: schema `iso_event_inventory/v1`, `chain_ok: true`, `total: 87`, `vmcs: 2`, `lifecycle: 1`, `other: 84`, `tip_hash: 0x025d761d1958966d`.

## Scope honesty

1. The full 12 GiB async clone copy completed on b0669576b290 (b5519a41); reboot persistence of TEMPLATE + cloned disk + seed, 5th-tail catalog discovery/boot, concurrent SeedMode::Cloud CIDATA verification, and live B15 clone start -> B15 clone canceled rollback ran on final Pass-3 SHA a77ce75c (b259501e489d).
2. Because the source template disk (#5, b12test) was an already-installed Ubuntu 26.04 disk rather than a cloud-init-cleaned cloud image, its OS hostname remained b12test on boot while /dev/vdb (00:04.0 CIDATA) was mounted and verified to carry #cloud-config for b15clone.
3. Windows template/clone guest_cpu profile copy and 00:04.0 hiding were verified by host unit tests only (not separately cloned on R640 iron).

## What this close does not do

**B15 lived.** Wave 12 stays open (`B14`, `B16`–`B18` planned). S1 stays 68 of 68. Final is 80 of 134 (planned 54). GitHub Latest stays `v0.1.9-wave9-closed`. HDA stays `99%` / `0.0 months`. Not a tag.
