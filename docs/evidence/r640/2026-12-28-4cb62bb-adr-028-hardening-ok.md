# 2026-12-28 — ADR-028 enterprise hardening lived

STATUS=closed

**ADR-028 Enterprise Hypervisor Hardening — all 7 execution slices lived on bare-metal Dell PowerEdge R640 (service tag D0324Y2) under UEFI Secure Boot.**

Series: PRs [#508](https://github.com/vikkp/RayNu/pull/508)–[#515](https://github.com/vikkp/RayNu/pull/515), ending at regular merge `4cb62bbffa2f2041d8ac9c7dadaf5179b3f7903e` (`origin/main`). EFI size `4,043,264` bytes, within the 15 MB cap per ADR-003. Zero Proven Core edits (ADR-002). Zero OVMF. RayNu-F 2.0 only.

S1 stays 68 of 68. Final stays 77 of 134 (`planned` 57). Wave 12 stays open: `B10` and `B13` lived; `B11`, `B12`, `B14`–`B18` stay planned. HDA stays **99%** and **0.0 months**. GitHub Latest and the rollback pin stay [`v0.1.9-wave9-closed`](https://github.com/vikkp/RayNu/releases/tag/v0.1.9-wave9-closed). This is not a tag and not a release.

Host: Dell PowerEdge R640, service tag D0324Y2. SPA `https://10.99.99.201:8443/`. Ubuntu 26.04 LTS slot 0 (`raynusrv2`, 2 vCPUs, `10.99.99.200`). Windows Server 2022 Standard Evaluation slot 1 (`raynusrv3`, 2 then 4 vCPUs, `10.99.99.204`).

COM2 lines below are hypervisor serial. PowerShell, SSH, Task Manager, `Get-NetAdapterRss`, disk SHA-256 checks, and the SPA audit JSON download are operator-side.

## Per-slice provenance

Git SHAs and CI run IDs below were checked against this repository and `gh run list` / `gh run view`. Signed-stick SHA-256 values and `sbverify` results are the Secure Boot flash records for those slices.

| PR | Slice | Source HEAD | Merge on `main` | Flash | Measured R640 outcome |
|----|-------|-------------|-----------------|-------|------------------------|
| [#508](https://github.com/vikkp/RayNu/pull/508) | `ADR-028-Doc` | `1a0e35121fa878678f406b0326ebf5006100ce8c` | `bb012d786afe4e1354710c30909d74df312eb2c7` | doc-only | ADR-028 text landed. No iron flash. |
| [#509](https://github.com/vikkp/RayNu/pull/509) | `P1-A` Core 0 + AP idle HLT parking | `420fc37b27c30cc7e0831c305ab2fe5009bba3da` | `a3e2e6617f362829b4b676449f9d5ab7ad56989d` | unsigned `fa9d33c89dda7fff16d8ff931cb596c29ffbaca936ebf90fa8916b74f0362414`; signed stick `6c88a90bf472a3ca5f78d55b72e9f63fa1a618910e3d9f9d6dd2ac61cacb3a1e`; `sbverify` OK; CI [`51953608810`](https://github.com/vikkp/RayNu/actions/runs/51953608810) | COM2: idle Windows `tot` dropped 12x (`1.86M` → `154k..160k / 10s`); `hlt` dropped 28x (`1.75M` → `61.5k..63k / 10s`); lifetime vCPU 0 HLT `1,569,376` < vCPU 1 `2,426,131`. SPA stop, ACPI power-off, and pause/resume lived. |
| [#510](https://github.com/vikkp/RayNu/pull/510) | `P2-A` shutdown lock spike elimination | `5b7f178ff91579c1aeebfe369e0ed79ace273ea3` | `3b087fede951e999b13d5166f7217cb60b60564b` | unsigned `145a6bc8d0d40db7d7560e4e857bcec7acc882e8bea8ea2a18d96526bfe4bf13`; signed stick `226d08130065a3fcc7b976052717ce58e7459c6ba75f2d40c3cb7cd4bef87d2c`; `sbverify` OK; CI [`52141409101`](https://github.com/vikkp/RayNu/actions/runs/52141409101) | COM2: `life_wait_max_us=2` on clean Windows ACPI shutdown while Ubuntu stayed live (pre-`P2-A` `187,900 us`). |
| [#511](https://github.com/vikkp/RayNu/pull/511) | `P1-B` Windows-only Hyper-V SynIC and STIMER0–3 | `1a99db508d98736e452be13074a809dfa149ea26` | `4b11f434e185bd24fa4ab4f903c8e248ad20513e` | unsigned `6747fc5da936fac8ccd156f6ef3911bee075564cb8da03570544b7e2290690c4`; signed stick `1fbb4608c3026f05ba0f0fd7fc07db8641f724002ce7f1f0656947def6093425`; `sbverify` OK; CI [`52166539913`](https://github.com/vikkp/RayNu/actions/runs/52166539913) | COM2: Windows armed `SIMP=0x16001`, `SINT3=0xd1`, `STIMER0 cfg=0x3000b cnt=0x2625a`. Quiet idle `io=0` vs ~`70,000 / 10s` CMOS RTC polling; quiet idle `tot=54.7k / 10s`. Linux leaf `0x4000_0000` stayed absent. |
| [#512](https://github.com/vikkp/RayNu/pull/512) | `P1-C` Windows-only Intel APICv, per-slot `I3` `APIC_ACCESS_PAGE` | `d2e1051109ed85b9e4cfed3d365f4b4a9a08129b` | `88d7a92ac167191bc678286b7c8599add1f07a55` | unsigned `f06e8c2a7a892550b05ca860c8ad8f53d965d81a0d01b5ab5ee9092ab660859a`; signed stick `2276f303426662186021331d36490f3bba9c1176e8b733e62f0b8dcf8e1b756f`; `sbverify` OK; CI [`52190166337`](https://github.com/vikkp/RayNu/actions/runs/52190166337) | COM2: `apicv=1`, lifetime `win=0`, `inj=0`, `cr8=0`, `io=0`, `ept=0` steady-state, `apic=2,085..2,662 / 10s`. `P1-D` Posted Interrupts stays deferred. |
| [#513](https://github.com/vikkp/RayNu/pull/513) | `P3-A` 32-slot PERC H740P Mini MFI pool, async NVMe / virtio-blk, `BlockBackend` | `2637677a3add9faa7a6f1f1862d7d70e2059a78b` | `a1ba3032b75bb6fb40b725bfa029f620e3fa9203` | unsigned `8256e0e0a509fce55851a5c67bf5c7d1feb0fbed7b47a10281224c11126477a0`; signed stick `6f209dc4b8ce549ec3b427d3435254a3fed89691fee682e73601cf81dfe70eb6`; `sbverify` OK; CI [`52325263217`](https://github.com/vikkp/RayNu/actions/runs/52325263217); `build sha=fcdbc4997d66` | COM2: `boot: P3-A perc mfi pool slots=32 phys=0x119000`, zero PERC resets, zero `perc image io fail`, `UBUNTU0` untouched, `life_wait_max_us=6`. Operator-side dual-guest SHA-256: Ubuntu virtio-blk async 16 MiB `fdatasync` at 139 MB/s; 64 MiB `O_DIRECT` solo and concurrent `SHA_MATCH_OK` at 32 MB/s. Windows NVMe async 32 MiB PowerShell double SHA-256 `True`. |
| [#514](https://github.com/vikkp/RayNu/pull/514) | `P2-B` Option A Hyper-V PV TLB flush, cluster IPI, spinlock yield at `MAX_VCPUS = 4` | `ebf919c7551e77f37e09d1eeb960aebac9679931` | `a02871fb955736fc360696dcab11ca191f4116d3` | unsigned `8315ba32f3f6ef5c048df83e1ac4f14839e1e4b92cf98e22b47f13c449687297`; signed stick `0933d8f7faf2e26c2cef28f7738724749a333c177106d4903a3135306c821b01`; `sbverify` OK; CI [`52337220741`](https://github.com/vikkp/RayNu/actions/runs/52337220741); `build 4e96ce1adecd` | COM2: concurrent 4-vCPU Windows + 2-vCPU Ubuntu `0:[1.0] 1:[0.1] 2:[0.0] 3:[1.1] 4:[1.2] 5:[1.3]`, 4 NVMe SQs (`SQ 1..4`), live `B13-D7 win hvcall` hits `0x8`, `0x3`, `0xb`, `0x2`, `life_wait_max_us=0`, `recalls=3`. Operator-side: Task Manager `Virtual processors: 4`; PowerShell 4-thread VM alloc/GC `4-vCPU TLB STRESS OK (CPUs=4)`; zero `0x1A` BSOD. Option A kept `MAX_VCPUS = 4` so Proven Core `sched/vcpu.rs` and `vmx/vmcs.rs` stayed untouched. |
| [#515](https://github.com/vikkp/RayNu/pull/515) | `P4-A` + `P5-A` NVRAM VFAT LFN and `e1000e` Toeplitz RSS | `622476a4de243582251c0d188f576feeb287f021` | `4cb62bbffa2f2041d8ac9c7dadaf5179b3f7903e` | Step 1 `5540e8b352c20389eac913cb459abf1ca8d2a6e0`, CI [`52347870789`](https://github.com/vikkp/RayNu/actions/runs/52347870789), unsigned `69d95f53d4418879195c7c60e383f32928802c1044b16972a881373b91bb87d7`, signed stick `ec544b416717c270c7c25d1c55a5fa8201ea009c3a718feb2da3239ac97581fb`. Step 2 `622476a4`, unsigned `afa404a61d57947a753daac6d27af209c93d44ce1de3f3816518523be16120ca`, signed stick `c08f70fb75e1bd17fa5e02c99660d3ec7b6ff13f2e9d145bbb8f0c443d07f8c8`, `sbverify` OK. CI for `622476a4`: pull-request [`52353891906`](https://github.com/vikkp/RayNu/actions/runs/52353891906) and push [`52353881884`](https://github.com/vikkp/RayNu/actions/runs/52353881884). | See `P4-A` and `P5-A` below. |

A rebuild of a source commit does not stamp that slice's CI run unless `GITHUB_SHA` and `GITHUB_RUN_ID` are those values.

## `P4-A` NVRAM and VFAT LFN

Step 1 COM2 on `5540e8b3` proved the PERC `NVRAM_POOL` loaded: `boot: P4-A nvram owner=0x700100000 pslot=0 nv_ok=1 dec=1 hmagic=1 hown=0x700100000 vars=11 gen=12 next=none order=[0] tries=[0:fatmiss] sel=cand_fb miss_path=\EFI\Microsoft\Boot\bootmgfw.efi`.

`Boot0000` decoded to `\EFI\Microsoft\Boot\bootmgfw.efi`. The miss was FAT lookup: `Microsoft` is 9 characters, stored as a VFAT LFN over SFN `MICROS~1`. `raynu_f/fat.rs` then skipped LFN slots.

Step 2 on `622476a4` added VFAT LFN matching in `find_in_dir`. COM2 proved `tries=[0:sel] sel=nvram:0x0`, then `RayNu-F found \EFI\Microsoft\Boot\bootmgfw.efi bytes=1993552`, across both a full R640 host reboot and a Windows guest cold reboot (`VmStopped` → `VmStarted` → `RayNu-F relaunch after reset`).

Windows persisted its boot entry as `Boot0000` (`order=[0]`, `sel=nvram:0x0`). That is the lived NVRAM boot-manager result on this chassis. ADR-028's plan text named `Boot0001`; this iron record keeps the COM2 names.

## `P5-A` e1000e Toeplitz RSS and BAR0

COM2 on the Step 2 flash: `boot: B13-D16 win e1000e rss mrqc=0x00030001 reta0=0x00000000 ivar=0x800a9898 type=2 q=0 cpu=00`.

Per-queue MSI-X reached distinct vCPUs: `RXQ0` `icr=0x00100080` → `iv=0` `0xfee0100c`; `RXQ1` `icr=0x00200080` → `iv=1` `0xfee0200c`.

Dual-queue RX ring activity on `B13-D20 win e1000e sw_rst`: Boot 1 `rdh=254 rdt=248` / `rdh1=216 rdt1=207`; after host reboot `rdh=102 rdt=96` / `rdh1=238 rdt1=235`. Zero `bar0 unk` across all 3 cycles. `rdrop=0`. `held=0`.

Operator-side `Get-NetAdapterRss`: `Enabled: True`, `NumberOfReceiveQueues: 2`, `BaseProcessorNumber: 0`, `MaxProcessors: 4`, `IndirectionTable` populated.

## Coexistence, lock hygiene, Linux S1, and audit on `622476a4`

COM2: 4-vCPU Windows + 2-vCPU Ubuntu, placement `0:[1.0] 1:[0.1] 2:[0.0] 3:[1.1] 4:[1.2] 5:[1.3]`. Quiet idle `cr8=0`, `msr=0`, `io=0`, `ept=0`, `win=0`, `inj=0`, `apic=853..1,231 / 10s`, `life_wait_max_us=1..313`, `recalls=3..4`.

Operator-side Ubuntu `10.99.99.200`: `clocksource=tsc`, `nproc=2`, GRUB path unchanged. SPA audit JSON export: `chain_ok: True`, `total: 99`, `vmcs: 8`, `lifecycle: 3`, `tip_hash: 0xf463d47195c9d6b8`.

## What this close does not do

`docs/adr/ADR-021.md`, `site/sku.json`, and HDA do not move. S1 stays 68 of 68. Final stays 77 of 134 (`planned` 57). Wave 12 stays open: `B10` and `B13` lived; `B11`, `B12`, `B14`–`B18` stay planned. HDA stays 99% and 0.0 months. GitHub Latest and the rollback pin stay `v0.1.9-wave9-closed`. No tag and no release.

`P1-D` Posted Interrupts remains deferred behind an ADR-024 D7 host `IF = 0` design.

`MAX_VCPUS = 4` → `8` / `MAX_UNITS = 32` decoupling in Proven Core `sched/vcpu.rs` and `vmx/vmcs.rs` remains deferred to a future standalone mechanical PR.

Virtual TPM 2.0 (ADR-029 / Wave 14 `A6`), 10G multi-queue `virtio-net` (Wave 15 `D19`), and the SPA Navigator UI refactor (deferred until after Wave 12 closes) stay out of scope.
