# 2026-12-25 — Wave 12 `B13` lived (Windows guests)

STATUS=closed

**B13 lived.** R640 under UEFI Secure Boot. Wave 12 stays open. `B11`, `B12`, `B14`–`B18` stay planned. S1 stays 68 of 68. Final catalog moves from 76 to 77 of 134. HDA stays **99%** and **0.0 months**. GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). This is not a tag and not Final GA.

PR [#506](https://github.com/vikkp/RayNu/pull/506) merged to `main` as `0aebbe57dbe6f20718ca0c7b36cdd55f6c0f5120`. The flashed source HEAD `07774c0a6c71515b5cc12106692c453d430e5274` is a parent of that merge. The B13 arc is `B13-A` through `B13-D21`, PRs #479–#506 (including PR #485 BCM5720 burst window for the 4.7 GiB ISO upload).

## Build

| Field | Value |
|-------|-------|
| Merged `main` | `0aebbe57dbe6f20718ca0c7b36cdd55f6c0f5120` |
| Flashed source HEAD | `07774c0a6c71515b5cc12106692c453d430e5274` (`cursor/wave12-b13d21-e1000e-dual-queue-rss`) |
| SPA build stamp | `c7880e2009c1` |
| CI | pull-request run [`51876647931`](https://github.com/vikkp/RayNu/actions/runs/51876647931) |
| Unsigned SHA-256 | `e6327bbe4d94865c8379e3bc6b6526f54963748590608eef0d37aad2268a45fb` |
| Signed stick SHA-256 | `213683c0c2e75748da3ba36513086fe87d53639a6ba4988d148d0369f1feb1cf` |
| Secure Boot | signed and `sbverify` `Signature verification OK` |

A rebuild of the source commit does not stamp `c7880e2009c1` unless `GITHUB_SHA` and `GITHUB_RUN_ID` are those values.

Host: Dell PowerEdge R640, service tag D0324Y2. Windows guest at `10.99.99.204`. Ubuntu guest `raynusrv2` at `10.99.99.200`. SPA `https://10.99.99.201:8443/`.

## ADR-026 §11 Stage 3 provenance

The unmodified Windows Server 2022 Standard Evaluation ISO (`4.7 GiB`, SHA-256 `3e4fa6d8507b554856fc9ca6079cc402df11a8b79344871669f0251535255325`) was installed onto this 40 GiB C4 PERC NVMe virtual disk via E11 canvas keyboard/mouse earlier in the `B13-D` bring-up (PR #499 `B13-D14`). That ISO size, hash, and canvas install are operator-side.

This `c7880e2009c1` boot is a host-reboot return of that persisted 40 GiB NVMe disk. COM2 printed `RT.GetVariable` `UnlockIDCopy` `status=0x0`. COM2 booted Windows via `\EFI\BOOT\BOOTX64.EFI`; it does not prove `Boot0001` selection.

After clean ACPI `B4 power off` (`wall_ms=3538528`), the operator cold-restarted Windows on the same `c7880e2009c1` boot straight back into macOS Windows App RDP (`10.99.99.204:3389`). That cold restart is operator-side; the pasted COM2 ends at the first `B4 power off` with Ubuntu still on.

## COM2 (`build: sha=c7880e2009c1 run=51876647931`)

Host: `boot: F4 hw topo dimms=4/24 ram_mib=65536 numa=2 slit=1`, `boot: B21 host cores online=16 of 16`, `boot: HOST-NIC coexist listening on 10.99.99.201:8443`.

Ubuntu slot 0: `boot: RayNu-F found \EFI\ubuntu\grubx64.efi`, `Linux version 7.0.0-48-generic`, `DMI: RayNu-V RayNu-V Virtual Machine, BIOS RayNu-F 2.0`, `smp: Brought up 1 node, 2 CPUs`, `tsc: Refined TSC clocksource calibration: 2095.072 MHz`, `clocksource: Switched to clocksource tsc`, `raynusrv2 login:`.

Windows slot 1 start: `boot: guest slot 1 disk bytes=42949672960`, `boot: B7 guest slot 1 vcpus=2`, `boot: B13-A above4g hpa=0x22ba00000 bytes=2147483648`, `report_ram_mib=2016` plus that 2 GiB above-4G window. `boot: RayNu-F GPT ESP lba=2048 sectors=204800 part=1`, `boot: B13-D15 win disk boot path=\EFI\BOOT\BOOTX64.EFI esp_part=1 extra_parts=3`, `boot: B13-D19 win vmx tpr_shadow=1 vpid=5 msr_pass=1`, `RAYNU-V-RAYNU-F-EBS-OK`. Concurrent placement: `boot: B21 cores 0:[1.0] 1:[0.1] 2:[0.0] 3:[1.1]`. Dual-guest lock: `lock_wait_max_us=28197` (28.2 ms, under the 50 ms cap), `recalls=0`.

Devices after EBS: `boot: B13-D6 win hit nvme`, NVMe admin identify and I/O reads, `boot: B13-D6 win hit e1000e`, four MSI-X vectors programmed, `boot: B13-D16 win e1000e rx first len=004a`, `boot: B13-D16 win e1000e tx first len=004e`. Dual-queue arm: `boot: B13-D20 win e1000e sw_rst n=5 tdh=0 tdt=0 rdh=0 rdt=255 tdh1=0 tdt1=0 rdh1=0 rdt1=255`. `BugCheckCode` and `BugCheckProgress` returned not found.

`boot: guests on=2` with `g1 runs=` climbing through `15219780` and `g1 cpu_ms=458028`. Stop: `boot: B13-D13 win nvme cc=0x00464001 csts=0x00000009`, `boot: B4 power off`, `boot: RayNu-F stop home-leave exits=7079 wall_ms=3538528` (58 min 58.5 s), `RAYNU-V-AUDIT: VmStopped guest_id=1`, `boot: guest slot 1 is off; 1 guest(s) still on`. Ubuntu stayed on: `boot: guests on=1` and `0:[0.0] 1:[0.1]`. Lifetime guest-NIC wire at stop: `boot: M8.9 net tx=0 rx=0 sent=30835 held=0`.

COM2 also printed `boot: B13-D20 win e1000e sw_rst n=2` through `n=7` after the first bring-up (`n=0` / `n=1`). Those are hypervisor `CTRL.RST` breadcrumbs. Windows kept running after them.

## Guest and boot path

Unmodified **Windows Server 2022 Standard Evaluation** (`Build 20348.fe_release.210507-1500`), 2 vCPUs (`1.0` / `1.1` on host cores `0` / `3`), installed and booted from GPT NVMe through **RayNu-F 2.0** (`\EFI\BOOT\BOOTX64.EFI`). Zero OVMF. Zero driver slipstreaming. Inbox `stornvme.sys` and inbox `e1i68x64.sys` (Intel 82574L). The Windows build string is operator-side; COM2 shows RayNu-F 2.0, GPT NVMe, and `\EFI\BOOT\BOOTX64.EFI`.

## VMX acceleration and X-Ray

`B13-D19` TPR shadow, VPID, FS/GS/`KERNEL_GS_BASE` MSR passthrough, and the Hyper-V Reference TSC page.

COM2 quiet idle after `sw_rst n=7` (211 samples with `tso=0`, `tx<=5`, `hlt>=1680000`, `ept=0`, `nvme<=50`): `cr8=190–1659 / 10s` (median `591`), `e1000e=32–453 / 10s` (median `86`), `held=0`, `rdrop=0`. First post-bring-up X-Ray on this boot: `cr8=11789`. Pre-`B13-D19` iron sat near `1.7M` CR8 exits / 10s. Peak burst on this COM2: `tx=11509 rx=23254 held=0 rdrop=0`. Peak TSO: `tso=2238`. Dual-guest `lock_wait_max_us=28197`, `recalls=0`.

## Networking, RSS, updates, and RDP

Operator-side, not printed on COM2:

2-queue RSS enabled: `Enabled : True`, `NumberOfReceiveQueues : 2`, `0:0/0 0:1/0`.

Static IPv4 `10.99.99.204/24`, gateway and DNS `10.99.99.1`. `10.99.99.138` was the prior DHCP lease before that static switch.

From `5:49:33 PM` to `6:34 PM` (45+ minutes): **0** `NDIS 10400` resets and **0** NCSI `CapabilityReset` flips.

Post-restart Windows Event Log (`Get-WinEvent -FilterHashtable @{LogName='System'; Id=10400,27,30,32} -MaxEvents 6`): `5:49:26 PM` Event 27 (`Enable-NetAdapterRss` bounce) → `5:49:33 PM` Event 32 (`1Gbps full duplex`) → `2:50:05 AM` `bootmgr` → `2:50:17 AM` Event 32 (`1Gbps full duplex` on cold restart into macOS RDP `10.99.99.204`). **0** `NDIS 10400` resets and **0** `e1i68x64 30` warnings across the 59-minute run and the cold restart.

Windows Update `KB4052623` (Microsoft Defender Antivirus antimalware platform `4.18.26110.10`) downloaded and installed.

`curl.exe -4 --ssl-no-revoke -I https://github.com` returned `HTTP/2 200`.

Peer ping Windows (`10.99.99.204`, prior DHCP `10.99.99.138`) to Ubuntu (`10.99.99.200`): `4/4`, `0%` loss, `<1ms`.

Native-resolution macOS Windows App RDP session over WireGuard to `10.99.99.204:3389` (TLS + CredSSP NLA).

COM2-side LAN: e1000e RX/TX, X-Ray `tx`/`rx` moving, `held=0`, `rdrop=0`, Queue 1 `rdt1=255` after `sw_rst n=5`. COM2 `wall_ms=3538528` covers 58 min 58.5 s of the Windows guest.

## Concurrent Linux regression

2-vCPU Ubuntu 26.04 LTS (`raynusrv2`, slot 0, `10.99.99.200`, vCPUs `0.0` / `0.1` on host cores `1` / `2`) ran on the same R640 boot. COM2: `raynusrv2 login:`, `clocksource: Switched to clocksource tsc` at `2095.072 MHz`, `guests on=2`, `lock_wait_max_us=28197`, `recalls=0`, then after Windows `B4 power off` `guest slot 1 is off; 1 guest(s) still on`.

Operator-side from `raynusrv2` (`10.99.99.200`) while Windows RDP was connected after the cold restart: `PEER_TCP_3389_OK`, `10.99.99.204 dev enp0s5 lladdr 52:54:00:12:34:57 REACHABLE`, `current_clocksource = tsc`.

## What this close does not do

GitHub Latest stays `v0.1.9-wave9-closed`. No release and no tag. Shipment 1 stays 68 of 68. HDA stays 99% and 0.0 months. Wave 12 stays open. `B11`, `B12`, `B14`–`B18` stay planned. COM2 does not prove `Boot0001`. The cold restart, Event Log query, ISO hash, and post-restart Ubuntu peer check are operator-side.
