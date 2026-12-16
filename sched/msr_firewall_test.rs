use super::*;
use crate::arch::cpu::CPUID_ECX_VMX;

#[test]
fn fail_closed_sensitive() {
    assert_eq!(
        check_msr(MSR_FEATURE_CONTROL, MsrAccess::Write),
        FirewallDecision::Block
    );
    assert_eq!(
        check_msr(MSR_APIC_BASE, MsrAccess::Write),
        FirewallDecision::Allow
    );
    assert_eq!(
        classify_msr(MSR_VMX_BASIC, MsrAccess::Read),
        MsrAction::InjectGp
    );
}

#[test]
fn allow_list_early_linux() {
    assert_eq!(
        classify_msr(MSR_TSC, MsrAccess::Read),
        MsrAction::HostPassthrough
    );
    assert_eq!(classify_msr(MSR_EFER, MsrAccess::Write), MsrAction::VmcsEfer);
    assert_eq!(classify_msr(MSR_FS_BASE, MsrAccess::Read), MsrAction::VmcsFsBase);
    assert_eq!(
        classify_msr(MSR_LSTAR, MsrAccess::Write),
        MsrAction::HostPassthrough
    );
    assert_eq!(
        classify_msr(MSR_KERNEL_GS_BASE, MsrAccess::Write),
        MsrAction::HostPassthrough
    );
    assert_eq!(
        classify_msr(MSR_STAR, MsrAccess::Write),
        MsrAction::HostPassthrough
    );
    assert_eq!(
        classify_msr(MSR_SFMASK, MsrAccess::Write),
        MsrAction::HostPassthrough
    );
    assert_eq!(
        classify_msr(MSR_CSTAR, MsrAccess::Write),
        MsrAction::HostPassthrough
    );
    assert_eq!(
        classify_msr(MSR_TSC_AUX, MsrAccess::Write),
        MsrAction::HostPassthrough
    );
    assert_eq!(
        classify_msr(MSR_APIC_BASE, MsrAccess::Read),
        MsrAction::Shadow
    );
    assert_eq!(
        classify_msr(0xDEAD_BEEF, MsrAccess::Read),
        MsrAction::ReadZero
    );
}

#[test]
fn shadow_roundtrip() {
    shadow_write(MSR_SPEC_CTRL, 0x2);
    assert_eq!(shadow_read(MSR_SPEC_CTRL), 0x2);
    note_msr_emulated();
    assert!(msr_firewall_ok());
}

#[test]
fn marker_stable() {
    assert_eq!(M3_CPUID_OK_MARKER, "RAYNU-V-M3-CPUID-OK");
}

#[test]
fn filter_leaf1_hides_vmx() {
    let r = filter_cpuid(1, 0);
    assert!(vmx_hidden(&r));
    assert_eq!(r.ecx & CPUID_ECX_VMX, 0);
    assert_ne!(r.edx & crate::arch::cpu::CPUID_EDX_APIC, 0);
    assert_ne!(r.ecx & crate::arch::cpu::CPUID_ECX_X2APIC, 0);
    assert_eq!(r.ecx & crate::arch::cpu::CPUID_ECX_TSC_DEADLINE, 0);
    assert!(cpuid_filter_ok());
}

#[test]
fn filter_leaf0_passthrough_vendor() {
    let r = filter_cpuid(0, 0);
    // Host vendor string non-empty (GenuineIntel / AuthenticAMD / …).
    assert!(r.ebx != 0 || r.ecx != 0 || r.edx != 0);
}

#[test]
fn apic_base_bsp_bit_follows_the_vcpu() {
    use crate::guest::slot::with_vcpu;
    let bsp = shadow_read(MSR_APIC_BASE);
    assert_eq!(bsp & (1 << 8), 1 << 8, "vCPU 0 is the BSP");
    let ap = with_vcpu(0, 1, || shadow_read(MSR_APIC_BASE));
    assert_eq!(ap & (1 << 8), 0, "vCPU 1 is not the BSP");
    assert_eq!(ap & (1 << 11), 1 << 11);
}

#[test]
fn filter_leaf7_hides_la57() {
    let r = filter_cpuid(7, 0);
    assert_eq!(r.ecx & crate::arch::cpu::CPUID_LEAF7_ECX_LA57, 0);
    assert_eq!(r.ebx & crate::arch::cpu::CPUID_LEAF7_EBX_CLFLUSHOPT, 0);
    assert_eq!(r.ebx & crate::arch::cpu::CPUID_LEAF7_EBX_CLWB, 0);
    assert_eq!(r.ecx & crate::arch::cpu::CPUID_LEAF7_ECX_WAITPKG, 0);
}

// `filter_cpuid` executes `cpuid` in `arch/cpu.rs`. That instruction is not
// a CBMC operation, so these harnesses cover the MSR shadow and classify
// paths and leave leaf filtering to the host `cargo test`.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(2)]
fn kani_msr_shadow_isolates() {
    let index: u32 = kani::any();
    let value: u64 = kani::any();
    let spec: u64 = kani::any();
    let apic: u64 = kani::any();
    shadow_write(MSR_SPEC_CTRL, spec);
    shadow_write(MSR_APIC_BASE, apic);
    assert_eq!(shadow_read(MSR_SPEC_CTRL), spec);
    assert_eq!(shadow_read(MSR_APIC_BASE), apic);
    shadow_write(index, value);
    if index == MSR_SPEC_CTRL {
        assert_eq!(shadow_read(MSR_SPEC_CTRL), value);
        assert_eq!(shadow_read(MSR_APIC_BASE), apic);
    } else if index == MSR_APIC_BASE {
        assert_eq!(shadow_read(MSR_APIC_BASE), value);
        assert_eq!(shadow_read(MSR_SPEC_CTRL), spec);
    } else {
        assert_eq!(shadow_read(index), 0);
        assert_eq!(shadow_read(MSR_SPEC_CTRL), spec);
        assert_eq!(shadow_read(MSR_APIC_BASE), apic);
    }
}

#[cfg(kani)]
#[kani::proof]
fn kani_msr_vmx_and_feature_block() {
    let index: u32 = kani::any();
    // `MsrAccess` has no `kani::Arbitrary` derive; a bool covers both variants.
    let access = if kani::any::<bool>() {
        MsrAccess::Read
    } else {
        MsrAccess::Write
    };
    if (index >= MSR_VMX_BASIC && index <= MSR_VMX_VMFUNC) || index == MSR_FEATURE_CONTROL {
        assert_eq!(classify_msr(index, access), MsrAction::InjectGp);
        assert_eq!(check_msr(index, access), FirewallDecision::Block);
    }
}

#[cfg(kani)]
#[kani::proof]
fn kani_msr_note_emulated() {
    note_msr_emulated();
    assert!(msr_firewall_ok());
}

/// Symbolic stand-in for `arch::cpu::cpuid`. The instruction is not a CBMC
/// operation. `filter_cpuid` still applies the live leaf policy to the result.
#[cfg(kani)]
unsafe fn kani_any_cpuid(_leaf: u32, _subleaf: u32) -> crate::arch::cpu::CpuidResult {
    crate::arch::cpu::CpuidResult {
        eax: kani::any(),
        ebx: kani::any(),
        ecx: kani::any(),
        edx: kani::any(),
    }
}

#[cfg(kani)]
#[kani::proof]
#[kani::stub(crate::arch::cpu::cpuid, kani_any_cpuid)]
fn kani_msr_filter_cpuid() {
    use crate::arch::cpu::{
        CPUID_ECX_TSC_DEADLINE, CPUID_ECX_VMX, CPUID_ECX_X2APIC, CPUID_EDX_APIC,
        CPUID_LEAF7_EBX_CLFLUSHOPT, CPUID_LEAF7_EBX_CLWB, CPUID_LEAF7_ECX_LA57,
        CPUID_LEAF7_ECX_WAITPKG,
    };
    let leaf: u32 = kani::any();
    let subleaf: u32 = kani::any();
    let regs = filter_cpuid(leaf, subleaf);
    if leaf == 1 {
        assert_eq!(regs.ecx & CPUID_ECX_VMX, 0);
        assert_eq!(regs.ecx & CPUID_ECX_TSC_DEADLINE, 0);
        assert_ne!(regs.ecx & CPUID_ECX_X2APIC, 0);
        assert_ne!(regs.edx & CPUID_EDX_APIC, 0);
        assert!(cpuid_filter_ok());
    }
    if leaf == 7 && subleaf == 0 {
        assert_eq!(regs.ecx & (CPUID_LEAF7_ECX_LA57 | CPUID_LEAF7_ECX_WAITPKG), 0);
        assert_eq!(
            regs.ebx & (CPUID_LEAF7_EBX_CLFLUSHOPT | CPUID_LEAF7_EBX_CLWB),
            0
        );
    }
}
