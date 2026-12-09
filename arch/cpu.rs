//! Low-level x86_64 CPU helpers (CPUID, CR0/CR4, MSR).
//!
//! Pillar: [V] [D]
//! Proven Core: **outside** (helpers); callers in `vmx/` are Proven Core.
//! Intel SDM Vol. 2/3 — cited at call sites.

/// CPUID leaf 1 ECX bit 5 — VMX supported.
pub const CPUID_ECX_VMX: u32 = 1 << 5;
/// CPUID.1:EDX bit 9 — local APIC on chip (M3.11: shown; MMIO trapped via EPT hole).
pub const CPUID_EDX_APIC: u32 = 1 << 9;
/// CPUID.1:ECX bit 21 — x2APIC (prefer MSR path for timer emulate).
pub const CPUID_ECX_X2APIC: u32 = 1 << 21;
/// CPUID.1:ECX bit 24 — TSC deadline mode (cleared; classic APIC timer only).
pub const CPUID_ECX_TSC_DEADLINE: u32 = 1 << 24;
/// CPUID.1:ECX bit 30 — RDRAND. TCG `-cpu qemu64` clears this; executing
/// `_rdrand64_step` there is #UD (M7.8 HOST-NIC QEMU GET / on `1647a8d8`).
pub const CPUID_ECX_RDRAND: u32 = 1 << 30;
/// CPUID.1:ECX bit 31 — hypervisor present (KVM sets this; bare metal does not).
pub const CPUID_ECX_HYPERVISOR: u32 = 1 << 31;

/// CR4 bit 9 — OSFXSR (FXSAVE/FXRSTOR / SSE).
pub const CR4_OSFXSR: u64 = 1 << 9;
/// CR4 bit 10 — OSXMMEXCPT (unmasked SIMD FP exceptions).
pub const CR4_OSXMMEXCPT: u64 = 1 << 10;
/// CR4 bit 12 — LA57 (5-level paging). E4 guest PT/EPT are 4-level.
pub const CR4_LA57: u64 = 1 << 12;
/// CR4 bit 13 — VMXE (VMX enable).
pub const CR4_VMXE: u64 = 1 << 13;
/// CPUID.7.0:ECX bit 16 — LA57. Nested Intel `957e0ad` ATAPI-OK then
/// `#DF` `rip=0x9e036` (compressed `paging_prepare` trampoline).
pub const CPUID_LEAF7_ECX_LA57: u32 = 1 << 16;
/// CPUID.7.0:EBX bit 23 — CLFLUSHOPT. Nested KVM may #UD while host CPUID
/// still sets it (CI `34b5767` Oops `66 0F AE F1`).
pub const CPUID_LEAF7_EBX_CLFLUSHOPT: u32 = 1 << 23;
/// CPUID.7.0:EBX bit 24 — CLWB. Same nested #UD; Linux then kill-init.
pub const CPUID_LEAF7_EBX_CLWB: u32 = 1 << 24;
/// CPUID.7.0:ECX bit 5 — WAITPKG (`UMONITOR`/`UMWAIT`/`TPAUSE`). Those #UD in
/// VMX non-root unless the "enable user wait and pause" control is set (SDM
/// 26.1.3), which we do not do. CI `34b5767` / `9511d4c` Oops `66 0F AE F1`
/// is register-form `tpause ecx` in `delay_halt_tpause`, not CLWB; Linux
/// takes that path only when this bit is visible. Hide it.
pub const CPUID_LEAF7_ECX_WAITPKG: u32 = 1 << 5;
/// CR4 bit 18 — OSXSAVE (required before host `xsetbv`).
pub const CR4_OSXSAVE: u64 = 1 << 18;

/// IA32_FEATURE_CONTROL (MSR 0x3A).
pub const IA32_FEATURE_CONTROL: u32 = 0x3A;
pub const FEATURE_CONTROL_LOCK: u64 = 1 << 0;
pub const FEATURE_CONTROL_VMXON_OUTSIDE_SMX: u64 = 1 << 2;

/// VMX capability MSRs (Intel SDM Vol. 3D / Appendix A).
pub const IA32_VMX_BASIC: u32 = 0x480;
pub const IA32_VMX_PINBASED_CTLS: u32 = 0x481;
pub const IA32_VMX_PROCBASED_CTLS: u32 = 0x482;
pub const IA32_VMX_EXIT_CTLS: u32 = 0x483;
pub const IA32_VMX_ENTRY_CTLS: u32 = 0x484;
pub const IA32_VMX_CR0_FIXED0: u32 = 0x486;
pub const IA32_VMX_CR0_FIXED1: u32 = 0x487;
pub const IA32_VMX_CR4_FIXED0: u32 = 0x488;
pub const IA32_VMX_CR4_FIXED1: u32 = 0x489;
pub const IA32_VMX_PROCBASED_CTLS2: u32 = 0x48B;
/// EPT/VPID capability (SDM Appendix A.10).
pub const IA32_VMX_EPT_VPID_CAP: u32 = 0x48C;
pub const IA32_VMX_TRUE_PINBASED_CTLS: u32 = 0x48D;
pub const IA32_VMX_TRUE_PROCBASED_CTLS: u32 = 0x48E;
pub const IA32_VMX_TRUE_EXIT_CTLS: u32 = 0x48F;
pub const IA32_VMX_TRUE_ENTRY_CTLS: u32 = 0x490;

pub const IA32_EFER: u32 = 0xC000_0080;
pub const IA32_FS_BASE: u32 = 0xC000_0100;
pub const IA32_GS_BASE: u32 = 0xC000_0101;
pub const IA32_SYSENTER_CS: u32 = 0x174;
pub const IA32_SYSENTER_ESP: u32 = 0x175;
pub const IA32_SYSENTER_EIP: u32 = 0x176;
pub const IA32_PAT: u32 = 0x277;

/// Descriptor-table register pointer (SGDT/SIDT).
#[derive(Clone, Copy)]
#[repr(C, packed)]
pub struct DescriptorTablePtr {
    pub limit: u16,
    pub base: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuidResult {
    pub eax: u32,
    pub ebx: u32,
    pub ecx: u32,
    pub edx: u32,
}

/// Execute CPUID.
///
/// SAFETY: CPUID is a pure register instruction on x86_64.
/// KANI-TARGET: leaf bounds for known leaves used by RayNu-V.
#[inline]
pub unsafe fn cpuid(leaf: u32, subleaf: u32) -> CpuidResult {
    // Use the arch intrinsic — LLVM reserves RBX, so raw `asm!` with ebx fails.
    let r = core::arch::x86_64::__cpuid_count(leaf, subleaf);
    CpuidResult {
        eax: r.eax,
        ebx: r.ebx,
        ecx: r.ecx,
        edx: r.edx,
    }
}

/// True if CPUID.1:ECX.VMX is set.
pub fn vmx_supported() -> bool {
    // SAFETY: CPUID leaf 1 is architecturally defined.
    let r = unsafe { cpuid(1, 0) };
    (r.ecx & CPUID_ECX_VMX) != 0
}

/// True if CPUID.1:ECX.hypervisor is set (KVM nested). Bare-metal iron is clear.
pub fn host_hypervisor_present() -> bool {
    // SAFETY: CPUID leaf 1 is architecturally defined.
    let r = unsafe { cpuid(1, 0) };
    (r.ecx & CPUID_ECX_HYPERVISOR) != 0
}

/// True if CPUID.1:ECX.RDRAND is set. The host CSPRNG executes it when this
/// bit is set, including nested KVM. It skips the instruction only when the
/// hypervisor vendor leaf is QEMU TCG (`TCGTCGTCGTCG`).
pub fn rdrand_supported() -> bool {
    // SAFETY: CPUID leaf 1 is architecturally defined.
    let r = unsafe { cpuid(1, 0) };
    (r.ecx & CPUID_ECX_RDRAND) != 0
}

#[inline]
pub unsafe fn read_cr0() -> u64 {
    let v: u64;
    core::arch::asm!("mov {}, cr0", out(reg) v, options(nomem, nostack, preserves_flags));
    v
}

#[inline]
pub unsafe fn write_cr0(v: u64) {
    core::arch::asm!("mov cr0, {}", in(reg) v, options(nostack, preserves_flags));
}

#[inline]
pub unsafe fn read_cr4() -> u64 {
    let v: u64;
    core::arch::asm!("mov {}, cr4", out(reg) v, options(nomem, nostack, preserves_flags));
    v
}

#[inline]
pub unsafe fn write_cr4(v: u64) {
    core::arch::asm!("mov cr4, {}", in(reg) v, options(nostack, preserves_flags));
}

/// Read XCR0 (or other XCR). `xcr` is typically 0.
#[inline]
pub unsafe fn xgetbv(xcr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    core::arch::asm!(
        "xgetbv",
        in("ecx") xcr,
        out("eax") lo,
        out("edx") hi,
        options(nostack, preserves_flags),
    );
    ((hi as u64) << 32) | (lo as u64)
}

/// Write XCR (usually XCR0). Caller must ensure CR4.OSXSAVE and valid bits.
#[inline]
pub unsafe fn xsetbv(xcr: u32, value: u64) {
    let lo = value as u32;
    let hi = (value >> 32) as u32;
    core::arch::asm!(
        "xsetbv",
        in("ecx") xcr,
        in("eax") lo,
        in("edx") hi,
        options(nostack, preserves_flags),
    );
}

#[inline]
pub unsafe fn rdmsr(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    core::arch::asm!(
        "rdmsr",
        in("ecx") msr,
        out("eax") lo,
        out("edx") hi,
        options(nostack, preserves_flags),
    );
    ((hi as u64) << 32) | (lo as u64)
}

/// Read the host time-stamp counter (for virtual APIC CUR_COUNT, etc.).
#[inline]
pub fn rdtsc() -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: RDTSC is always available on our bring-up CPUs.
    unsafe {
        core::arch::asm!(
            "rdtsc",
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack, preserves_flags),
        );
    }
    ((hi as u64) << 32) | (lo as u64)
}

#[inline]
pub unsafe fn wrmsr(msr: u32, value: u64) {
    let lo = value as u32;
    let hi = (value >> 32) as u32;
    core::arch::asm!(
        "wrmsr",
        in("ecx") msr,
        in("eax") lo,
        in("edx") hi,
        options(nostack, preserves_flags),
    );
}

/// Apply VMX CR0 fixed bits: `(cr0 & fixed1) | fixed0`.
pub unsafe fn adjust_cr0_for_vmx() {
    let fixed0 = rdmsr(IA32_VMX_CR0_FIXED0);
    let fixed1 = rdmsr(IA32_VMX_CR0_FIXED1);
    let cr0 = read_cr0();
    write_cr0((cr0 & fixed1) | fixed0);
}

/// Apply VMX CR4 fixed bits and set CR4.VMXE.
pub unsafe fn adjust_cr4_for_vmx() {
    let fixed0 = rdmsr(IA32_VMX_CR4_FIXED0);
    let fixed1 = rdmsr(IA32_VMX_CR4_FIXED1);
    let cr4 = read_cr4();
    write_cr4(((cr4 & fixed1) | fixed0) | CR4_VMXE);
}

/// Ensure IA32_FEATURE_CONTROL allows VMXON outside SMX.
///
/// If unlocked, sets Enable-VMX-outside-SMX and Lock (BIOS-equivalent for QEMU).
pub unsafe fn enable_feature_control_vmx() -> Result<(), FeatureControlError> {
    let mut feat = rdmsr(IA32_FEATURE_CONTROL);
    if (feat & FEATURE_CONTROL_LOCK) == 0 {
        feat |= FEATURE_CONTROL_LOCK | FEATURE_CONTROL_VMXON_OUTSIDE_SMX;
        wrmsr(IA32_FEATURE_CONTROL, feat);
        Ok(())
    } else if (feat & FEATURE_CONTROL_VMXON_OUTSIDE_SMX) == 0 {
        Err(FeatureControlError::LockedWithoutVmx)
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatureControlError {
    /// Lock bit set but VMX outside SMX not enabled (BIOS config).
    LockedWithoutVmx,
}

#[inline]
pub unsafe fn cli() {
    core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
}

#[inline]
pub unsafe fn read_cr2() -> u64 {
    let v: u64;
    core::arch::asm!("mov {}, cr2", out(reg) v, options(nostack, nomem, preserves_flags));
    v
}

/// Restore guest CR2 before VM-entry. VMCS does not save CR2; a `#PF`
/// exit keeps the linear in `EXIT_QUALIFICATION` (CR2 may be stale after
/// a host walk). Linux `early_make_pgtable` reads CR2.
///
/// SAFETY: VMX-root; `v` is a canonical linear when the guest has paging.
/// KANI-TARGET: guest-UEFI write CR2 (outside Proven Core).
#[inline]
pub unsafe fn write_cr2(v: u64) {
    core::arch::asm!("mov cr2, {}", in(reg) v, options(nostack, preserves_flags));
}

pub unsafe fn read_cr3() -> u64 {
    let v: u64;
    core::arch::asm!("mov {}, cr3", out(reg) v, options(nomem, nostack, preserves_flags));
    v
}

#[inline]
pub unsafe fn write_cr3(v: u64) {
    core::arch::asm!("mov cr3, {}", in(reg) v, options(nostack, preserves_flags));
}

#[inline]
pub unsafe fn read_dr7() -> u64 {
    let v: u64;
    core::arch::asm!("mov {}, dr7", out(reg) v, options(nomem, nostack, preserves_flags));
    v
}

#[inline]
pub unsafe fn read_rflags() -> u64 {
    let v: u64;
    core::arch::asm!("pushfq; pop {}", out(reg) v, options(nostack));
    v
}

macro_rules! read_segment {
    ($name:ident, $seg:literal) => {
        #[inline]
        pub unsafe fn $name() -> u16 {
            let v: u16;
            core::arch::asm!(
                concat!("mov {0:x}, ", $seg),
                out(reg) v,
                options(nomem, nostack, preserves_flags)
            );
            v
        }
    };
}

read_segment!(read_cs, "cs");
read_segment!(read_ss, "ss");
read_segment!(read_ds, "ds");
read_segment!(read_es, "es");
read_segment!(read_fs, "fs");
read_segment!(read_gs, "gs");

#[inline]
pub unsafe fn read_tr() -> u16 {
    let v: u16;
    core::arch::asm!("str {0:x}", out(reg) v, options(nomem, nostack, preserves_flags));
    v
}

#[inline]
pub unsafe fn read_ldtr() -> u16 {
    let v: u16;
    core::arch::asm!("sldt {0:x}", out(reg) v, options(nomem, nostack, preserves_flags));
    v
}

#[inline]
pub unsafe fn sgdt() -> DescriptorTablePtr {
    let mut p = DescriptorTablePtr { limit: 0, base: 0 };
    core::arch::asm!("sgdt [{}]", in(reg) &mut p, options(nostack, preserves_flags));
    p
}

#[inline]
pub unsafe fn lgdt(ptr: &DescriptorTablePtr) {
    core::arch::asm!("lgdt [{}]", in(reg) ptr, options(readonly, nostack, preserves_flags));
}

#[inline]
pub unsafe fn sidt() -> DescriptorTablePtr {
    let mut p = DescriptorTablePtr { limit: 0, base: 0 };
    core::arch::asm!("sidt [{}]", in(reg) &mut p, options(nostack, preserves_flags));
    p
}

/// Load the task register (LTR). Descriptor type must be available TSS (9).
#[inline]
pub unsafe fn load_tr(selector: u16) {
    core::arch::asm!("ltr {0:x}", in(reg) selector, options(nostack, preserves_flags));
}

/// Segment limit via LSL (0 if unusable/null).
#[inline]
pub unsafe fn segment_limit(selector: u16) -> u32 {
    if selector & 0xFFFC == 0 {
        return 0;
    }
    let mut limit: u32;
    let mut ok: u8;
    core::arch::asm!(
        "lsl {0:e}, {1:x}",
        "setz {2}",
        out(reg) limit,
        in(reg) selector,
        out(reg_byte) ok,
        options(nomem, nostack),
    );
    if ok == 0 {
        0
    } else {
        limit
    }
}

/// VMCS access-rights encoding from a GDT/LDT descriptor (SDM Vol. 3C).
///
/// SAFETY: `gdt_base` must point at a valid GDT; selector must be in-range or 0.
pub unsafe fn segment_access_rights(gdt_base: u64, selector: u16) -> u32 {
    if selector & 0xFFFC == 0 {
        return 1 << 16; // unusable
    }
    let index = (selector >> 3) as u64;
    let desc = (gdt_base as *const u64).add(index as usize);
    let d0 = core::ptr::read_unaligned(desc);
    // Byte 5 = access; bits 55:52 = G,D/B,L,AVL → VMCS AR[15:12].
    let access = ((d0 >> 40) & 0xFF) as u32;
    let ar = access | (((d0 >> 52) as u32 & 0x0F) << 12);
    ar & 0xF0FF
}

/// Segment base from a legacy GDT descriptor (system descriptors use 16 bytes).
pub unsafe fn segment_base(gdt_base: u64, selector: u16) -> u64 {
    if selector & 0xFFFC == 0 {
        return 0;
    }
    let index = (selector >> 3) as usize;
    let desc = (gdt_base as *const u64).add(index);
    let d0 = core::ptr::read_unaligned(desc);
    let mut base = (d0 >> 16) & 0xFF_FFFF;
    base |= (d0 >> 32) & 0xFF00_0000;
    // TSS/LDT 64-bit system descriptors have base in next qword high half.
    let type_s = ((d0 >> 40) & 0x1F) as u8;
    let s_bit = ((d0 >> 44) & 1) as u8;
    if s_bit == 0 && (type_s == 0x9 || type_s == 0xB || type_s == 0x2) {
        let d1 = core::ptr::read_unaligned(desc.add(1));
        base |= (d1 & 0xFFFF_FFFF) << 32;
    }
    base
}

/// CR0.WP — supervisor write-protect (OVMF keeps this set; page tables are often RO).
const CR0_WP: u64 = 1 << 16;

/// Clear the NX bit on the identity-mapped page containing `phys`.
///
/// OVMF often marks conventional-memory frames non-executable. A guest that
/// shares host CR3 cannot `HLT` from a bump-allocated page until NX is cleared.
/// Page-table pages themselves are typically read-only under CR0.WP, so this
/// temporarily clears WP around the PTE store.
///
/// SAFETY: `phys` is identity-mapped; single-CPU bring-up (CR3 reload for TLB).
pub unsafe fn clear_nx_identity(phys: u64) -> bool {
    const NX: u64 = 1 << 63;
    const PRESENT: u64 = 1;
    const LARGE: u64 = 1 << 7;
    let va = phys;
    let cr3 = read_cr3() & !0xfff;
    let pml4e = *((cr3 + ((va >> 39) & 0x1ff) * 8) as *const u64);
    if pml4e & PRESENT == 0 {
        return false;
    }
    let pdpt = pml4e & 0x000f_ffff_ffff_f000;
    let pdpte = *((pdpt + ((va >> 30) & 0x1ff) * 8) as *const u64);
    if pdpte & PRESENT == 0 {
        return false;
    }

    let entry_ptr: *mut u64;
    let entry: u64;
    if pdpte & LARGE != 0 {
        entry_ptr = (pdpt + ((va >> 30) & 0x1ff) * 8) as *mut u64;
        entry = pdpte;
    } else {
        let pd = pdpte & 0x000f_ffff_ffff_f000;
        let pde = *((pd + ((va >> 21) & 0x1ff) * 8) as *const u64);
        if pde & PRESENT == 0 {
            return false;
        }
        if pde & LARGE != 0 {
            entry_ptr = (pd + ((va >> 21) & 0x1ff) * 8) as *mut u64;
            entry = pde;
        } else {
            let pt = pde & 0x000f_ffff_ffff_f000;
            entry_ptr = (pt + ((va >> 12) & 0x1ff) * 8) as *mut u64;
            entry = *entry_ptr;
            if entry & PRESENT == 0 {
                return false;
            }
        }
    }

    let cr0 = read_cr0();
    write_cr0(cr0 & !CR0_WP);
    core::ptr::write_volatile(entry_ptr, entry & !NX);
    write_cr0(cr0);
    write_cr3(read_cr3());
    true
}

/// Adjust VM-execution control word against allowed0/allowed1 in an MSR.
pub unsafe fn adjust_vmx_controls(wanted: u32, msr: u32) -> u32 {
    let v = rdmsr(msr);
    let allowed0 = v as u32;
    let allowed1 = (v >> 32) as u32;
    (wanted | allowed0) & allowed1
}

pub unsafe fn true_ctl_msrs_supported() -> bool {
    (rdmsr(IA32_VMX_BASIC) & (1u64 << 55)) != 0
}

#[cfg(test)]
mod cpu_test {
    use super::*;

    #[test]
    fn constants_match_sdm() {
        assert_eq!(IA32_FEATURE_CONTROL, 0x3A);
        assert_eq!(IA32_VMX_BASIC, 0x480);
        assert_eq!(IA32_VMX_EPT_VPID_CAP, 0x48C);
        assert_eq!(CR4_OSFXSR, 1 << 9);
        assert_eq!(CR4_OSXMMEXCPT, 1 << 10);
        assert_eq!(CR4_LA57, 1 << 12);
        assert_eq!(CR4_VMXE, 1 << 13);
        assert_eq!(CPUID_LEAF7_ECX_LA57, 1 << 16);
        assert_eq!(CPUID_LEAF7_EBX_CLFLUSHOPT, 1 << 23);
        assert_eq!(CPUID_LEAF7_EBX_CLWB, 1 << 24);
        assert_eq!(CPUID_LEAF7_ECX_WAITPKG, 1 << 5);
        assert_eq!(CR4_OSXSAVE, 1 << 18);
        assert_eq!(IA32_EFER, 0xC000_0080);
        assert_eq!(CPUID_ECX_RDRAND, 1 << 30);
    }

    #[test]
    fn rdrand_supported_does_not_panic() {
        let _ = rdrand_supported();
    }
}
