# 2026-12-29 — Wave 12 B12 lived (cloud-init NoCloud seed)

STATUS=closed

**B12 lived.** R640 under UEFI Secure Boot. Wave 12 stays open. `B14`–`B18` stay planned. S1 stays 68 of 68. Final catalog moves from 78 to 79 of 134 (planned 55). HDA stays **99%** and **0.0 months**. GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). This is not a tag and not Final GA.

PR [#519](https://github.com/vikkp/RayNu/pull/519) merged to `main` as `08e0ed4aac16e1ba5ae2781ca2a52f328b5096c5`. The flashed source HEAD `7d3d5b02488e28300886d43feafdbec442ae7df4` is a parent of that merge. COM2 stamped `build: sha=159b45118839 run=52429895887`.

## Build

| Field | Value |
|-------|-------|
| Merged `main` | `08e0ed4aac16e1ba5ae2781ca2a52f328b5096c5` (PR #519) |
| Flashed source HEAD | `7d3d5b02488e28300886d43feafdbec442ae7df4` (`cursor/wave-12-b12-cloud-init-seed`) |
| COM2 build stamp | `build: sha=159b45118839 run=52429895887` |
| CI | pull-request run [`52429895887`](https://github.com/vikkp/RayNu/actions/runs/52429895887) |
| Unsigned SHA-256 | `7da24cf31c932ef08216493a21b43a151c59008bb442d0216841d47dda2e2b94` |
| Signed stick SHA-256 | `987457471b48fb6bc3f1d55cf9dfb757c84802432430dfc1e2c31794c954ca6c` |
| Cruzer `/mnt/EFI/BOOT/BOOTX64.EFI` SHA-256 | `987457471b48fb6bc3f1d55cf9dfb757c84802432430dfc1e2c31794c954ca6c` |
| Secure Boot | signed and `sbverify` `Signature verification OK` |

A rebuild of the source commit does not stamp `159b45118839` unless `GITHUB_SHA` and `GITHUB_RUN_ID` are those values.

Host: Dell PowerEdge R640, service tag D0324Y2. SPA `https://10.99.99.162:8443/`. Slot 0 Ubuntu `raynusrv2` at `10.99.99.200`. Seeded guest `b12test` at `10.99.99.205`.

## Host bring-up and PERC persistence

COM2: `RAYNU-V-M0-BOOT-OK`, `B9 tsc_hz=2095077280 src=pmtmr stall_hz=2095136080`, `host rtc unix=1798562792`, `D10 ntp 162.159.200.123 unix=1798562889 rtt_ms=26`, `B21 host cores online=16 of 16`.

Disjoint high-metadata LBAs: `boot: B12 seed rd lba=6190268854 n=1` (persisted across R640 host reboot from prior boot), `boot: D12 port roles rd lba=6190268886 set`, `boot: audit chain rd lba=6190268910 n=207` and `boot: audit chain wr lba=6190268910 match`.

## Disk-delete seed cleanup

`RAYNU-V-AUDIT: DiskDeleted off=73015492608` then `boot: B12 seed wr lba=6190268854 match`.

## Hands-free SPA Create guest to Ubuntu 26.04 LTS Subiquity autoinstall

Library ISO `ubuntu-26.04-live-server-amd64.iso` (`2918598656` B, SHA-256 `dec49008a71f6098d0bcfc822021f4d042d5f2db279e4d75bdd981304f1ca5d9`). SPA Create of a `12288` MiB Linux ISO tail disk at `off=73015492608` with Host=`b12test`, User=`vikkp`, Seed=`autoinstall`, and an `ssh-ed25519` pubkey.

COM2: `RAYNU-V-AUDIT: DiskCarved off=73015492608 bytes=12884901888`, `boot: B12 seed wr lba=6190268854 match` (zero SSH key bytes logged by hypervisor on COM2), `boot: RayNu-F CD grub.cfg console=ttyS0 autoinstall ds=nocloud len=394->517`.

Slot 1 enumerated `00:02.0` (`vda` 12 GiB), `00:03.0` (`vdb` 2.72 GiB ISO), `00:04.0` (`vdc` 128 512-byte sectors / 64.0 KiB, BAR0 `0xfe002000`).

100% hands-free Subiquity/curtin install, then `mode=REBOOT`, `[  659.807343] reboot: Restarting system`, `RAYNU-V-AUDIT: GuestRestarted guest_id=1 reason=2` (`src=cf9 n=1`), automatic `perc SPA tail boot` (`sel=nvram:0x0`, `\EFI\ubuntu\shimx64.efi`, `tsc` `2095.078 MHz`), then `Ubuntu 26.04 LTS b12test ttyS0` / `b12test login:`.

## Live passwordless SSH and CIDATA verification

After assigning vNIC `10.99.99.205/24` and restarting `b12test`, `ssh -o StrictHostKeyChecking=accept-new -o BatchMode=yes vikkp@10.99.99.205` succeeded on first attempt (`hostname=b12test`, `uid=1000(vikkp) groups=1000(vikkp),4(adm),27(sudo)`, `sudo -n whoami=root`, `~/.ssh/authorized_keys` exact match, `current_clocksource=tsc`, `lsblk` `vdc` `64K` `RO=1` `SERIAL=raynu-cidata` `LABEL=CIDATA` `FSTYPE=iso9660`, `lspci` `00:02.0`/`00:03.0`/`00:04.0`/`00:05.0`).

## Clear seed and post-clear boot

Clean ACPI shutdown: `boot: B4 sci` then `boot: B4 power off` then `guest slot 1 is off; 1 guest(s) still on`. SPA Clear seed: `boot: B12 seed wr lba=6190268854 match`. Restart confirmed `00:04.0` / `vdc` / `CIDATA` absent (`00:02.0`, `00:03.0`, `00:05.0` only), `tsc` `2095.077 MHz`, passwordless `BatchMode=yes` SSH intact.

## Unseeded coexistence, lock metrics and audit chain

Slot 0 Ubuntu `raynusrv2` (`10.99.99.200`, 2 vCPUs, `00:04.0` hidden, `B11 agent hello os=linux`, `tsc` `2095.090 MHz`) ran unbroken throughout. Final SSH confirmed `raynusrv2`, `current_clocksource=tsc`, `nproc=2`.

COM2: `guests on=2`, `B21 cores 0:[1.0] 1:[0.1] 2:[0.0]`, `lock_wait_max_us=28010`, `steady_wait_max_us=28010`, `life_wait_max_us=0`, `recalls=0` during install (`recalls=2` after two clean stops).

`/audit/export.json`: `chain_ok=true`, `total=256`, `vmcs=6`, `ept_map=0`, `ept_unmap=0`, `msr_block=0`, `lifecycle=6`, `other=244`, `tip_hash=0x795b0cf72b5caf77`.

## Scope honesty

1. Standalone SeedMode::Cloud (cloud-image first-boot without autoinstall) was verified by host unit tests only (not separately booted on R640 iron).
2. Unseeded Windows Server 2022 (RAUNUSRV3, 4 vCPUs) regression was exercised on Pass-2 boot 5beeaf9dab89 / CI 52408821382 (not re-run on 159b45118839).
3. Zero hypervisor logging of SSH keys on COM2; guest cloud-init printed only the guest-side SSH summary on ttyS0.

## What this close does not do

**B12 lived.** Wave 12 stays open (`B14`–`B18` planned). S1 stays 68 of 68. Final is 79 of 134 (planned 55). GitHub Latest stays `v0.1.9-wave9-closed`. HDA stays `99%` / `0.0 months`. Not a tag.
