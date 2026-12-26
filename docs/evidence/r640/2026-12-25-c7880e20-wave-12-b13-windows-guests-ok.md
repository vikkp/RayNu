# 2026-12-25 — Wave 12 `B13` lived (Windows guests)

STATUS=closed

**B13 lived.** R640 under UEFI Secure Boot. Wave 12 stays open. `B11`, `B12`, `B14`–`B18` stay planned. S1 stays 68 of 68. Final catalog moves from 76 to 77 of 134. HDA stays **99%** and **0.0 months**. GitHub Latest stays [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). This is not a tag and not Final GA.

PR [#506](https://github.com/vikkp/RayNu/pull/506) merged to `main` as `0aebbe57dbe6f20718ca0c7b36cdd55f6c0f5120`. The flashed source HEAD `07774c0a6c71515b5cc12106692c453d430e5274` is a parent of that merge. The B13 arc is `B13-A` through `B13-D21`, PRs #500–#506.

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

## Guest and boot path

Unmodified **Windows Server 2022 Standard Evaluation** (`Build 20348.fe_release.210507-1500`), 2 vCPUs (`1.0` / `1.1` on host cores `0` / `3`), installed and booted from GPT NVMe through **RayNu-F 2.0** (`\EFI\BOOT\BOOTX64.EFI`). Zero OVMF. Zero driver slipstreaming. Inbox `stornvme.sys` and inbox `e1i68x64.sys` (Intel 82574L).

## VMX acceleration and X-Ray

`B13-D19` TPR shadow, VPID, FS/GS/`KERNEL_GS_BASE` MSR passthrough, and the Hyper-V Reference TSC page.

COM2 X-Ray settled to `cr8=238 / 10s` (down from `1.7M`), `msr=0`, `e1000e=43–113 / 10s`, `held=0`, `rdrop=0`, `ept=0`, `kicks=136293/136293 recalls=0`.

## Networking, RSS, updates, and RDP

2-queue RSS enabled: `Enabled : True`, `NumberOfReceiveQueues : 2`, `0:0/0 0:1/0`.

Static IPv4 `10.99.99.204/24`, gateway and DNS `10.99.99.1`.

From `5:49:33 PM` to `6:34 PM` (45+ minutes): **0** `NDIS 10400` resets and **0** NCSI `CapabilityReset` flips.

Windows Update `KB4052623` (Microsoft Defender Antivirus antimalware platform `4.18.26110.10`) downloaded and installed.

`curl.exe -4 --ssl-no-revoke -I https://github.com` returned `HTTP/2 200`.

Peer ping Windows (`10.99.99.204` / `10.99.99.138`) to Ubuntu (`10.99.99.200`): `4/4`, `0%` loss, `<1ms`.

Native-resolution macOS Windows App RDP session over WireGuard to `10.99.99.204:3389` (TLS + CredSSP NLA).

## Concurrent Linux regression

2-vCPU Ubuntu 26.04 LTS (`raynusrv2`, slot 0, `10.99.99.200`, vCPUs `0.0` / `0.1` on host cores `1` / `2`) ran on the same R640 boot with zero regressions.

## What this close does not do

GitHub Latest stays `v0.1.9-wave9-closed`. No release and no tag. Shipment 1 stays 68 of 68. HDA stays 99% and 0.0 months. Wave 12 stays open. `B11`, `B12`, `B14`–`B18` stay planned.
