# 2026-12-30 — Wave 12 B14 lived (Debian, RHEL-family, SUSE)

STATUS=closed

**B14 lived.** openSUSE Leap 15.6, Debian GNU/Linux 13 (trixie), and Rocky Linux 9.9 (Blue Onyx) each installed from unmodified ISO media and cold-booted from disk through RayNu-F 2.0 on the R640 under UEFI Secure Boot. Wave 12 stays open (6 lived / 3 in flight / 0 planned: `B10`–`B15` lived; `B16`–`B18` in flight). S1 stays 68 of 68. Final catalog moves from 81 to 82 of 134 (6 in flight, 46 planned). HDA stays **99%** and **0.0 months**. GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). This is not a tag and not Final GA.

PR [#521](https://github.com/vikkp/RayNu/pull/521) (`cursor/wave-12-b14-linux-distros`) merged to `main` with a regular merge as `8f7d4a9d4e8779adf8c673468393163add3cf3a1`. The audited source HEAD `d6883aabb73c7b7c270699aee14137f0203e13f0` is a parent of that merge.

## Build

| Field | Value |
|-------|-------|
| Feature PR | PR #521 (`cursor/wave-12-b14-linux-distros`) |
| Merged `main` | `8f7d4a9d4e8779adf8c673468393163add3cf3a1` (regular merge) |
| Audited source HEAD | `d6883aabb73c7b7c270699aee14137f0203e13f0` |
| Live R640 build | SPA / COM2 stamp `build_sha=8e13c3780cb4`, `build_run=52744800140` |
| CI | run [`52744800140`](https://github.com/vikkp/RayNu/actions/runs/52744800140) |
| Signed stick SHA-256 | `723e55e7137581fbcda2dd5e8a7406ba5763fd43960ffa4513ec773a7bfa6791` |
| Secure Boot | UEFI Secure Boot |

The unsigned artifact SHA-256 was not recorded for this run.

## Live R640 target

| Field | Value |
|-------|-------|
| Host | Dell PowerEdge R640, service tag `D0324Y2` |
| Secure Boot | UEFI Secure Boot |
| Running build | `build_sha=8e13c3780cb4`, `build_run=52744800140` |

## openSUSE Leap 15.6

Disk #7, `off=98785296384`, 12288 MiB disk, 2 vCPUs, 2048 MiB RAM.

The ISO installed, then a cold disk-only boot through RayNu-F 2.0 used `\EFI\opensuse\`. SSH to `10.99.99.124` verified openSUSE Leap 15.6, kernel `6.4.0-150600.21-default`, `nproc=2`, `Mem=1967 MiB`, and `current_clocksource=tsc`.

## Debian GNU/Linux 13 (trixie)

Disk #8, `off=111670198272`, 12288 MiB disk, 2 vCPUs, 2048 MiB RAM.

The ISO installed, then a cold disk-only boot through RayNu-F 2.0 printed `RAYNU-V-RAYNU-F-EBS-OK` and loaded `initrd.img` (52,135,717 B). SSH to `10.99.99.119` verified Debian GNU/Linux 13 (trixie), `VERSION_ID="13"`, kernel `6.12.122+deb13-amd64`, `nproc=2`, `Mem=1968 MiB`, and `current_clocksource=tsc`.

## Rocky Linux 9.9 (Blue Onyx)

Disk #9, `off=124555100160`, 12288 MiB disk, 2 vCPUs, 4096 MiB RAM. This is the B14 4 GiB Linux RAM path.

Installed from `Rocky-9.9-x86_64-minimal.iso` (SHA-256 `56772c6c07464ea8e55b64cb5ec2448d16e1b4673b8041678dacfd540131401c`), then a cold disk-only boot through RayNu-F 2.0. SSH to `10.99.99.133` verified Rocky Linux 9.9 (Blue Onyx), `VERSION_ID="9.9"`, kernel `5.14.0-741.22.1.el9_9.x86_64`, `nproc=2`, `Mem=3650 MiB`, and `current_clocksource=tsc`. `/boot/efi/EFI/rocky/` listed `grubx64.efi`, `grub.cfg`, `shimx64.efi`, and `BOOTX64.CSV`.

## Coexistence and S1 regression

Ubuntu 26.04 `raynusrv2` (disk #3, `off=19327352832`, `10.99.99.200`, kernel `7.0.0-48-generic`, `current_clocksource=tsc`, guest agent online) ran concurrently with Rocky 9.9 (#9). COM2: `on=2`, `B21 cores 0:[1.0] 1:[0.1] 2:[0.0] 3:[1.1]`, `lock_wait_max_us=33572`, `life_wait_max_us=0`. Peer TCP `:22` from Ubuntu to Rocky returned `SSH-2.0-OpenSSH_9.9` and `PEER_TCP_22_OK`.

## Audit export

`/audit/export.json`: `tip_hash=0xe2f1415b2a1ed7d9`, `total=256` (`vmcs=4`, `lifecycle=4`, `other=248`), `chain_ok=true`.

## Scope honesty

1. Windows Server 2022 (#4, `RAUNUSRV3`) was not separately booted during this `8e13c3780cb4` session.
2. Debian 13 `/boot/efi/EFI` returned Permission denied as unprivileged `vikkp` (Rocky `/boot/efi/EFI/rocky` was listed via `sudo`).

## What this close does not do

**B14 lived.** Wave 12 stays open (6 lived / 3 in flight / 0 planned: `B10`–`B15` lived; `B16`–`B18` in flight). S1 stays 68 of 68. Final is 82 of 134 (6 in flight, 46 planned). GitHub Latest stays `v0.1.9-wave9-closed`. HDA stays `99%` / `0.0 months`. Not a tag.
