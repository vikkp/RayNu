#[allow(unused_imports)]
use super::*;

/// CPUID leaves a guest with `n` vCPUs sees. Leaves 0xB and 0x1F stay zero
/// so Linux and Windows fall back to leaves 1 and 4 (ADR-023 D7).
/// `n == 1` is unchanged: the uniprocessor filters stay the N=1 answer.
pub fn guest_uefi_cpuid_smp(mut r: CpuidRegs, leaf: u32, vcpu: u32, n: u32) -> CpuidRegs {
    if n <= 1 {
        return r;
    }
    match leaf {
        1 => {
            r.ebx = (r.ebx & 0x0000_FFFF) | (n << 16) | (vcpu << 24);
            r.edx |= CPUID_EDX_HTT;
        }
        4 if r.eax & 0x1F != 0 => {
            let level = (r.eax >> 5) & 7;
            let share = if level == 1 || level == 2 {
                0
            } else {
                n.next_power_of_two().saturating_sub(1)
            };
            let low = r.eax & 0x0000_3FFF;
            r.eax = low | (share << 14) | (n.saturating_sub(1) << 26);
        }
        _ => {}
    }
    r
}

/// Linux `cpuid_count(4, i)` terminator. Subleaf >= this returns type 0.
/// Not `ISO-INSTALL-OK`.
pub const GUEST_UEFI_CPUID_LEAF4_LAST_SUB: u32 = 4;

/// Linux-only leaf-4 probe cap. Windows (`hyperv`) keeps real subleaves.
pub fn guest_uefi_leaf4_linux_count_caps(hyperv: bool, linux_deliver: bool, seen: u32) -> bool {
    !hyperv && linux_deliver && seen >= GUEST_UEFI_CPUID_LEAF4_LAST_SUB
}

/// Cap CPUID.0 EAX so identify_cpu cannot walk a bogus max-leaf.
pub const GUEST_UEFI_CPUID_LEAF0_MAX: u32 = 0x1F;

/// KVM hypervisor CPUID leaf. Nested `-cpu host` exposes this; iron does not.
pub const GUEST_UEFI_KVM_CPUID_LEAF: u32 = 0x4000_0000;
/// `KVMK` in little-endian register bytes.
pub const GUEST_UEFI_KVM_EBX: u32 = 0x4B4D_564B;
/// `VMKV`.
pub const GUEST_UEFI_KVM_ECX: u32 = 0x564B_4D56;
/// `M\0\0\0`.
pub const GUEST_UEFI_KVM_EDX: u32 = 0x0000_004D;

/// IA32_MISC_ENABLE. Fast-Strings + TM1 + PerfMon + MONITOR (not Limit CPUID).
pub const GUEST_UEFI_MISC_ENABLE_MSR: u32 = 0x1A0;
pub const GUEST_UEFI_MISC_ENABLE_DEFAULT: u64 = 0x4_0089;

/// Filter guest-UEFI CPUID to a uniprocessor without VMX/x2APIC.
///
/// Iron `17449e2`: DXE CPUID at `rip=0x1cf11b5` then ASSERT `CpuDeadLoop`
/// `ret=0x6e8946` `rip=0x6e81ca`. Host passthrough advertised Xeon Silver
/// 4110 topology + VMX (16 threads). Nested QEMU is `-smp 1` without VMX
/// for L2, so BOTH-OK never hit this ASSERT.
/// Iron `408788c`: MTRR walk finished, then the same ASSERT after CPUID
/// `0x1cf11b5`. Nested KVM sets ECX.hypervisor (bit 31) and
/// `CPUID.40000000` = `KVMKVMKVM`; bare-metal iron did not.
/// Iron `8700cbb`: hypervisor CPUID + `KVMKVMKVM` still ASSERT
/// `callerrip=0x1d25193` after WRMSR then RDMSR spin. Not the KVM path.
/// Iron `0b7d647`: VCNT=32 (`0xfe=0x520`) and PCI UC hole present; firmware
/// then WRMSR-zeroed `0x200`/`0x201`. Same ASSERT `callerrip=0x1d25193`
/// `lastmsr=0xc0000080`. QEMU BOTH-OK skipped `eb f3` (not a real fix).
/// Iron `b4b4847`: EFER.LMA applied (`efer=0xd00` LME+LMA+NXE, `pg=1`
/// `csl=1`) — still the same ASSERT. Not EFER.LMA. `r8` bytes are
/// `gPcdDataBaseSignatureGuid`. Do not skip iron `eb ec`+`leave;ret`.
/// Iron `a9ffaa5`: MTRRs programmed (VCNT=32 power-on, firmware UC at
/// 2 GiB). `callerrip=0x1d25193` is DxeCore `CoreStartImage` after
/// `Image->EntryPoint` (`mov [img+0x18],1; call [img+0x20]`), `loc2s=ldri`.
/// `lastmsr=0xc0000080` is CpuDxe paging refresh reading EFER.NXE.
/// Iron `5f59c86`: NXE already off (`efer=0x500`) `imgentry=0x6e87d3`
/// CpuDxe still ASSERT `lastmsr=0x23f` (MtrrLib GetAll / GetMemoryAttributes,
/// not XP). Clip-36 left `[4GiB, 64GiB)` NP vs default WB — not a mask
/// bug vs `a9ffaa5`. Iron `be1b028` proved 0–4GiB guest PT (`pde20`
/// `pde4000` `pde8000`) then still ASSERT `maxpa=46` `mtrrdef=0xc06`
/// `pml4e=0x5a6f`. Cap iron width at 32 so GCD equals the 4GiB map;
/// nested 36/40 stays. Iron COM2 `84171aa`: GPA0 4K `pde0=0x20b027`
/// `pte0=0x67` `maxpa=32` still ASSERT `callerrip=0x1d25193` with
/// firmware 2 MiB `pde20=0x2000083` `pde40=0x4000083` (no USER).
/// keep_4k ORs `LARGE_2M_FLAGS` so those leaves become `0xE7`.
/// Iron COM2 `489d118`: GPA0 4K `pte0=0x67` `pte1m=0x100067` `pml4e1=0x0`
/// plus firmware 2 MiB `0xE7` still ASSERT — 0–4 GiB PT matches MTRR;
/// GCD untested `[32MiB, 4GiB)` spans PEI `Uc32Base` UC. `etc/e820`
/// reserved PCI UC `[2GiB, 4GiB)` did not split that descriptor
/// (iron `38481d9` same `pde8000=0x800000ff`). Iron `22e0cb2`: hold UC
/// (`MTRR UC held` `mtrrv=0` `pde8000=E7`) still ASSERT — mixed MTRR
/// disproved. Iron `f9a08c9` e820 type-2 mid-gap ignored (same dump).
/// CMOS/fw_cfg LowMemory 2 GiB (P5; not identity-map the gap).
/// Iron `fad19b2`: PEI used CMOS 2 GiB then EPT-stopped at `0x7bddd000`.
/// P6 lazy-maps 2 MiB WB HPA (not 2 GiB identity; not `89c3731`).
/// 4G paints 2–4GiB WB until firmware programs the UC pair
/// (`guest_uefi_mtrr_uc_hole_live`), then [`identity_set_pat_uc_hole`].
/// Iron `c70768b`: admit UC (`mtrrv=1` `mtrr0=0x80000000`) then ASSERT
/// `pde8000=0x80000083` `cr3=0x7fa01000` — live tables are report-RAM;
/// 32 MiB `identity_sync_live_mtrr_uc_hole` missed them. Peek/poke
/// [`guest_uefi_pt_paint_live_uc_hole`]. Do not skip `ebecc9c3`.
/// Keep NX/1G/TME hidden and NXE stripped;
/// 80000008 subleaf 0 with EAX[31:16] clear.
pub fn guest_uefi_filter_cpuid(leaf: u32, subleaf: u32) -> CpuidRegs {
    if leaf == GUEST_UEFI_KVM_CPUID_LEAF {
        return CpuidRegs {
            eax: GUEST_UEFI_KVM_CPUID_LEAF + 1,
            ebx: GUEST_UEFI_KVM_EBX,
            ecx: GUEST_UEFI_KVM_ECX,
            edx: GUEST_UEFI_KVM_EDX,
        };
    }
    if leaf == GUEST_UEFI_KVM_CPUID_LEAF + 1 {
        return CpuidRegs {
            eax: 0,
            ebx: 0,
            ecx: 0,
            edx: 0,
        };
    }
    let mut r = msr_firewall::filter_cpuid(leaf, subleaf);
    match leaf {
        1 => {
            // X2APIC is ECX bit 21 of leaf 1 only. Masking every leaf turned
            // leaf-0 "ntel" into "ntEl"; glibc then took `arch_kind_other`,
            // never read leaf 1, and `/init` died "CPU ISA level is lower
            // than required" (`6a7e72b1`, `8c6bfa85`).
            r.ecx &= !CPUID_ECX_X2APIC;
            r.ebx = (r.ebx & 0xFFFF) | (1 << 16);
            r.edx &= !CPUID_EDX_HTT;
            r.ecx |= CPUID_ECX_HYPERVISOR;
            // Userspace CPUID (RIP below the high half) uses this filter.
            // `6a7e72b1` hid OSXSAVE because host CR4 was clear, so glibc
            // never treated AVX as usable.
            r.ecx = cpuid_ecx_with_guest_osxsave(r.ecx);
        }
        // Linux `intel_cacheinfo` loops `cpuid_count(4, i)` until EAX[4:0]=0.
        // If ECX is stale (MSR leftover `0xc0000101` on n=1) every probe
        // returns a live cache type and identify_cpu never leaves native_cpuid.
        // Iron COM2 a8b3547: ticks 437248/437504 reason=0xa same helper.
        4 => {
            let stale = subleaf >= GUEST_UEFI_CPUID_LEAF4_LAST_SUB;
            // Windows walks real ECX subleaves; `stale` ends that loop.
            // LINUX_LEAF4 is a Linux leftover-ECX cap and must not zero
            // cache/topology on a Hyper-V guest (vCPU 1 or a repeat probe).
            #[cfg(target_os = "uefi")]
            let too_many = PF_LINUX_DELIVER.load(Ordering::Acquire) != 0
                && !crate::devices::guest_hyperv::enabled()
                && LINUX_LEAF4.fetch_add(1, Ordering::AcqRel) >= GUEST_UEFI_CPUID_LEAF4_LAST_SUB;
            #[cfg(not(target_os = "uefi"))]
            let too_many = false;
            if stale || too_many {
                r.eax = 0;
                r.ebx = 0;
                r.ecx = 0;
                r.edx = 0;
            } else {
                r.eax &= !(0x3F << 26);
            }
        }
        7 if subleaf == 0 => {
            if r.eax > 1 {
                r.eax = 1;
            }
            r.ebx &= !((1 << 2) | (1 << 12) | (1 << 15));
            r.ebx &= !(CPUID_LEAF7_EBX_CLFLUSHOPT | CPUID_LEAF7_EBX_CLWB);
            r.ecx &= !(CPUID_LEAF7_ECX_TME_EN | CPUID_LEAF7_ECX_LA57 | CPUID_LEAF7_ECX_WAITPKG);
        }
        7 if subleaf > 1 => {
            r.eax = 0;
            r.ebx = 0;
            r.ecx = 0;
            r.edx = 0;
        }
        0 => {
            if r.eax > GUEST_UEFI_CPUID_LEAF0_MAX {
                r.eax = GUEST_UEFI_CPUID_LEAF0_MAX;
            }
        }
        0x8000_0000 => {
            if r.eax > 0x8000_0008 {
                r.eax = 0x8000_0008;
            }
        }
        0x8000_0001 => {
            r.edx &= !(CPUID_80000001_EDX_NX | CPUID_80000001_EDX_PAGE1GB);
        }
        0xB | 0x1F => {
            r.eax = 0;
            r.ebx = 0;
            r.ecx = subleaf & 0xFF;
            r.edx = 0;
        }
        0x8000_0008 => {
            // Firmware often leaves ECX=0x80000008 from the previous leaf.
            let r8 = msr_firewall::filter_cpuid(0x8000_0008, 0);
            r.eax = guest_uefi_cpuid_80000008_eax(r8.eax);
            #[cfg(not(test))]
            if RAYNU_F_MODE.load(Ordering::Acquire) || RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire) {
                let virt = (r.eax >> 8) & 0xFF;
                r.eax = guest_uefi_phys_bits_raynu_f(r8.eax) | (virt << 8);
            }
            r.ebx = r8.ebx;
            r.ecx = r8.ecx;
            r.edx = r8.edx;
        }
        _ => {}
    }
    r
}

/// Linux `hypervisor_cpuid_base()` walks `[0x40000000, 0x40010000)` step `0x100`
/// (256 leaves per vendor: Xen, VMware, Hyper-V, KVM, …). Firmware still uses
/// [`guest_uefi_filter_cpuid`] so OVMF sees `KVMKVMKVM`. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_cpuid_leaf_is_hypervisor_scan(leaf: u32) -> bool {
    (GUEST_UEFI_KVM_CPUID_LEAF..GUEST_UEFI_KVM_CPUID_LEAF + 0x1_0000).contains(&leaf)
}

/// Last `base` in `hypervisor_cpuid_base` so the next `base += 0x100` exits.
/// Not `ISO-INSTALL-OK`.
pub const GUEST_UEFI_LINUX_HYPERVISOR_SCAN_LAST: u32 =
    GUEST_UEFI_KVM_CPUID_LEAF + 0x1_0000 - 0x100;

/// Snap a callee-saved GPR that still holds the scan `base` (CPUID clobbers
/// EAX–EDX) to [`GUEST_UEFI_LINUX_HYPERVISOR_SCAN_LAST`]. Zero leaves do not
/// exit the C loop; iron COM2 `90c85d5` still walked `n=256 leaf=0x4000bd00`
/// after `Loaded initrd` with HPET climbing. Firmware CPUID is unchanged.
///
/// alpine-virt 6.12.13 `hypervisor_cpuid_base.constprop.0` keeps `base` in
/// **EBX** and `native_cpuid` `push %rbx` before `0F A2` (iron RIP
/// `0xffffffffba081783` = KASLR of `ffffffff81081783`). The live RBX at
/// CPUID is the CPUID output (must stay 0); the loop copy is the 8-byte
/// slot at RSP. [`guest_uefi_linux_hypervisor_scan_bump_gpr`] also applies
/// to that stack word.
///
/// Match the **zero-extended** `u32` leaf only. Iron `73c2cab` logged
/// `hypervisor-scan bump leaf=0x40000000` then COM2 ended — a high-half
/// direct-map pointer `0xffff_8880_4000_0000` (GPA 1GiB) must not become
/// `0xffff_8880_4000_ff00`. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_hypervisor_scan_bump_gpr(leaf: u32, gpr: u64) -> u64 {
    if !guest_uefi_cpuid_leaf_is_hypervisor_scan(leaf) {
        return gpr;
    }
    if gpr != u64::from(leaf) {
        return gpr;
    }
    u64::from(GUEST_UEFI_LINUX_HYPERVISOR_SCAN_LAST)
}

/// Apply [`guest_uefi_linux_hypervisor_scan_bump_gpr`] to callee-saved GPRs.
/// Returns true when any register changed. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_hypervisor_scan_bump_gprs(leaf: u32, gprs: &mut [u64]) -> bool {
    let mut hit = false;
    for g in gprs.iter_mut() {
        let next = guest_uefi_linux_hypervisor_scan_bump_gpr(leaf, *g);
        if next != *g {
            *g = next;
            hit = true;
        }
    }
    hit
}

/// Linux `detect_hypervisor` ORs CPUID.1 ECX bit 31 then scans every
/// `0x4000_xx00` leaf per vendor. Iron COM2 after leftover+#PF: skip-2 works
/// (`rip=` / `n=16`/`32`/`64`) then `linux cpuid n=128 leaf=0x40003d00` and
/// `n=256 leaf=0x4000bd00` at frozen HPET -- looks dead, is an 8x256 walk.
/// Hide the hypervisor bit and return zeros in that range so `identify_cpu`
/// can leave `native_cpuid`. Firmware still uses [`guest_uefi_filter_cpuid`].
/// Iron `45aec97`: Linux printed `GenuineIntEl` unknown + `NX missing` then
/// froze at PAT — force GenuineIntel and restore NX on this path only.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_filter_cpuid_for_linux(leaf: u32, subleaf: u32) -> CpuidRegs {
    if guest_uefi_cpuid_leaf_is_hypervisor_scan(leaf) {
        return CpuidRegs {
            eax: 0,
            ebx: 0,
            ecx: 0,
            edx: 0,
        };
    }
    let mut r = guest_uefi_filter_cpuid(leaf, subleaf);
    if leaf == 1 {
        r.ecx &= !CPUID_ECX_HYPERVISOR;
    }
    if leaf == 0 {
        r.ebx = CPUID_GENUINEINTEL_EBX;
        r.edx = CPUID_GENUINEINTEL_EDX;
        r.ecx = CPUID_GENUINEINTEL_ECX;
    }
    if leaf == 0x8000_0001 {
        r.edx |= CPUID_80000001_EDX_NX;
        r.edx &= !CPUID_80000001_EDX_PAGE1GB;
    }
    r
}

/// IA32_EFER LME / LMA. Guest-UEFI launch is unrestricted real mode
/// (`GUEST_IA32_EFER=0`, IA-32e entry off). SEC WRMSR `val=0x100` sets
/// LME only. CR0.PG writes do not exit (mask 0). Architectural LMA is
/// LME && CR0.PG — not CS.L (compatibility mode has CS.L=0 with LMA=1).
/// Iron `0b7d647` last MSR before ASSERT was EFER (`0xc0000080`).
/// Iron `a9ffaa5`: MTRR hole programmed, then `lastmsr=EFER` again —
/// CpuDxe `RefreshGcdMemoryAttributesFromPaging` / `IsExecuteDisableEnabled`.
pub const GUEST_UEFI_EFER_LME: u64 = 1 << 8;
pub const GUEST_UEFI_EFER_LMA: u64 = 1 << 10;
/// CPUID.0 "GenuineIntel" (EBX `Genu`, EDX `ineI`, ECX `ntel`).
/// Iron `45aec97` printed `GenuineIntEl` unknown / generic init then PAT freeze.
pub const CPUID_GENUINEINTEL_EBX: u32 = 0x756e6547;
pub const CPUID_GENUINEINTEL_EDX: u32 = 0x49656e69;
pub const CPUID_GENUINEINTEL_ECX: u32 = 0x6c65746e;
/// IA32_EFER.NXE (SDM 2.2.1 bit 11). Firmware CpuDxe paging refresh ORs
/// `EFI_MEMORY_XP` into GCD when NXE=1, then `ASSERT_EFI_ERROR` on
/// `SetMemorySpaceAttributes`. Linux after high-half `#PF` keeps NXE.
pub const GUEST_UEFI_EFER_NXE: u64 = 1 << 11;
/// CPUID.80000001 EDX.NX (bit 20) and 1G pages (bit 26).
pub const CPUID_80000001_EDX_NX: u32 = 1 << 20;
pub const CPUID_80000001_EDX_PAGE1GB: u32 = 1 << 26;
/// CPUID.7.0 ECX.TME_EN (bit 13). MtrrLib subtracts KeyID bits from
/// MAXPHYADDR if this is set and `IA32_TME_ACTIVATE` enable is 1.
pub const CPUID_LEAF7_ECX_TME_EN: u32 = 1 << 13;
/// CPUID.7.0 ECX.LA57 (bit 16). Guest-UEFI is 4-level only; 5-level walks
/// would disagree with [`crate::vmx::guest_pt::identity_map_not_present`].
pub const CPUID_LEAF7_ECX_LA57: u32 = 1 << 16;
/// CPUID.7.0 EBX.CLFLUSHOPT (bit 23) / CLWB (bit 24). Nested KVM #UD at
/// `66 0F AE F1` while host CPUID still advertises them (CI `34b5767`).
pub const CPUID_LEAF7_EBX_CLFLUSHOPT: u32 = 1 << 23;
pub const CPUID_LEAF7_EBX_CLWB: u32 = 1 << 24;
/// CPUID.7.0 ECX.WAITPKG (bit 5). `TPAUSE`/`UMWAIT`/`UMONITOR` #UD in VMX
/// non-root without the user-wait-and-pause control (SDM 26.1.3); the
/// `66 0F AE F1` Oops (CI `34b5767`, `9511d4c`) is register-form `tpause`,
/// which Linux uses only when this bit is visible. Hide it on every leg.
pub const CPUID_LEAF7_ECX_WAITPKG: u32 = crate::arch::cpu::CPUID_LEAF7_ECX_WAITPKG;
/// i440FX / nested QEMU floor. Clip-36 (`5f59c86`) still left
/// `[4GiB, 64GiB)` NP vs MTRR default WB.
pub const GUEST_UEFI_PHYS_BITS_MIN: u32 = 36;
/// 4-level paging cap (5-level LA57 stays hidden). Nested 36/40 stays here.
pub const GUEST_UEFI_PHYS_BITS_MAX: u32 = 48;
/// Iron Xeon 4110 is 46. Identity is PDPT[0..3] (PAGE1GB hidden). Cap so
/// MtrrLib does not walk NP `[4GiB, 2^46)` vs default WB (`be1b028`).
pub const GUEST_UEFI_PHYS_BITS_IRON_CAP: u32 = 32;
/// RayNu-F guests may address 512 GiB of GPA space (39 bits).
pub const GUEST_UEFI_PHYS_BITS_RAYNU_F_CAP: u32 = 39;

/// MAXPHYADDR for guest-UEFI CPUID.80000008 / MTRR masks.
///
/// INVARIANTS:
/// - Nested 36/40 stays in [`GUEST_UEFI_PHYS_BITS_MIN`, [`GUEST_UEFI_PHYS_BITS_MAX`]]
/// - Host 46+ (iron) is [`GUEST_UEFI_PHYS_BITS_IRON_CAP`] (4GiB identity)
/// - Not clip-36: that still left `[4GiB, 64GiB)` unmapped
pub fn guest_uefi_phys_bits(host_eax: u32) -> u32 {
    let host = host_eax & 0xFF;
    if host >= 46 {
        GUEST_UEFI_PHYS_BITS_IRON_CAP
    } else {
        host.clamp(GUEST_UEFI_PHYS_BITS_MIN, GUEST_UEFI_PHYS_BITS_MAX)
    }
}

/// RayNu-F MAXPHYADDR: `min(host_phys_bits, 39)`. OVMF keeps the 32-bit cap.
pub fn guest_uefi_phys_bits_raynu_f(host_eax: u32) -> u32 {
    let host = host_eax & 0xFF;
    host.min(GUEST_UEFI_PHYS_BITS_RAYNU_F_CAP)
}

/// Iron-only: split the 2 MiB at GPA 0 so paging does not span the 1 MiB
/// fixed-MTRR boundary. Nested Intel `61f84c6`: GPA0 SPLIT4K then BOTH-OK
/// `pci_ide=1` `ataio=0` 3/3 (ATAPI-OK missing). Nested Intel `5811368`:
/// host MAXPHYADDR 46+ was capped to 32, GPA0 ran anyway, BOTH-OK
/// `ataio=0` again. Width `<= 32` is not enough — skip when the host
/// CPUID.1 ECX.hypervisor bit is set (KVM nested). Iron R640 is bare
/// metal (bit clear) and still splits. Iron COM2 `84171aa`: GPA0 4K ran
/// (`pde0=0x20b027` `pte0=0x67`) and still ASSERT — not sufficient alone.
pub fn guest_uefi_gpa0_fixed_mtrr_split(width: u32) -> bool {
    width <= GUEST_UEFI_PHYS_BITS_IRON_CAP
}

/// GPA0 4K only on bare-metal iron (`maxpa=32`). Nested hypervisor skips.
pub fn guest_uefi_gpa0_split_now(width: u32, host_hypervisor: bool) -> bool {
    guest_uefi_gpa0_fixed_mtrr_split(width) && !host_hypervisor
}

/// Linux hypervisor-scan GPR/stack bump. Windows (`hyperv_enabled`) keeps
/// the guest registers and `[RSP]` untouched across `0x4000_0000..0x4000_FF00`.
pub fn guest_uefi_should_bump_hypervisor_scan(hyperv_enabled: bool) -> bool {
    !hyperv_enabled
}

/// Host CPUID.1 ECX.hypervisor — set under nested KVM, clear on iron.
pub fn guest_uefi_host_hypervisor_present() -> bool {
    guest_uefi_cpuid_has_hypervisor(msr_firewall::filter_cpuid(1, 0).ecx)
}

/// CPUID.80000008 EAX: phys + virt, reserved [31:16] clear.
pub fn guest_uefi_cpuid_80000008_eax(host_eax: u32) -> u32 {
    let virt = (host_eax >> 8) & 0xFF;
    guest_uefi_phys_bits(host_eax) | (virt << 8)
}
