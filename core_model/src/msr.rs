//! Refines `sched/msr_firewall.rs`.
//!
//! Shadows live in this struct. There is no host MSR field, so a shadow
//! write cannot store into the host `IA32_APIC_BASE` or `IA32_SPEC_CTRL`.

use vstd::prelude::*;

verus! {

pub const MSR_TSC: u32 = 0x10;
pub const MSR_APIC_BASE: u32 = 0x1B;
pub const MSR_FEATURE_CONTROL: u32 = 0x3A;
pub const MSR_SPEC_CTRL: u32 = 0x48;
pub const MSR_PRED_CMD: u32 = 0x49;
pub const MSR_BIOS_SIGN_ID: u32 = 0x8B;
pub const MSR_MTRRCAP: u32 = 0xFE;
pub const MSR_SYSENTER_CS: u32 = 0x174;
pub const MSR_SYSENTER_ESP: u32 = 0x175;
pub const MSR_SYSENTER_EIP: u32 = 0x176;
pub const MSR_MISC_ENABLE: u32 = 0x1A0;
pub const MSR_PAT: u32 = 0x277;
pub const MSR_MTRR_DEF_TYPE: u32 = 0x2FF;
pub const MSR_EFER: u32 = 0xC000_0080;
pub const MSR_STAR: u32 = 0xC000_0081;
pub const MSR_LSTAR: u32 = 0xC000_0082;
pub const MSR_CSTAR: u32 = 0xC000_0083;
pub const MSR_SFMASK: u32 = 0xC000_0084;
pub const MSR_FS_BASE: u32 = 0xC000_0100;
pub const MSR_GS_BASE: u32 = 0xC000_0101;
pub const MSR_KERNEL_GS_BASE: u32 = 0xC000_0102;
pub const MSR_TSC_AUX: u32 = 0xC000_0103;
pub const MSR_VMX_BASIC: u32 = 0x480;
pub const MSR_VMX_VMFUNC: u32 = 0x491;

/// CPUID.1:ECX bit 5. Same mask as `arch/cpu.rs`.
pub const CPUID_ECX_VMX: u32 = 1u32 << 5;
pub const CPUID_EDX_APIC: u32 = 1u32 << 9;
pub const CPUID_ECX_X2APIC: u32 = 1u32 << 21;
pub const CPUID_ECX_TSC_DEADLINE: u32 = 1u32 << 24;
pub const CPUID_LEAF7_ECX_LA57: u32 = 1u32 << 16;
pub const CPUID_LEAF7_EBX_CLFLUSHOPT: u32 = 1u32 << 23;
pub const CPUID_LEAF7_EBX_CLWB: u32 = 1u32 << 24;
pub const CPUID_LEAF7_ECX_WAITPKG: u32 = 1u32 << 5;

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum MsrAccess {
    Read,
    Write,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum FirewallDecision {
    Allow,
    Block,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum MsrAction {
    HostPassthrough,
    VmcsEfer,
    VmcsPat,
    VmcsSysenterCs,
    VmcsSysenterEsp,
    VmcsSysenterEip,
    VmcsFsBase,
    VmcsGsBase,
    Shadow,
    ReadZero,
    IgnoreWrite,
    InjectGp,
}

pub struct CpuidRegs {
    pub eax: u32,
    pub ebx: u32,
    pub ecx: u32,
    pub edx: u32,
}

pub struct MsrShadows {
    pub spec_ctrl: u64,
    pub apic_base: u64,
}

/// VMX capability MSRs and `IA32_FEATURE_CONTROL` are `#GP`.
pub open spec fn msr_blocked(index: u32) -> bool {
    (MSR_VMX_BASIC <= index && index <= MSR_VMX_VMFUNC) || index == MSR_FEATURE_CONTROL
}

pub fn classify_msr(index: u32, access: MsrAccess) -> (a: MsrAction)
    ensures
        msr_blocked(index) ==> a == MsrAction::InjectGp,
{
    if MSR_VMX_BASIC <= index && index <= MSR_VMX_VMFUNC {
        return MsrAction::InjectGp;
    }
    match (index, access) {
        (MSR_FEATURE_CONTROL, _) => MsrAction::InjectGp,
        (MSR_APIC_BASE, _) => MsrAction::Shadow,
        (MSR_TSC, MsrAccess::Read) => MsrAction::HostPassthrough,
        (MSR_TSC, MsrAccess::Write) => MsrAction::IgnoreWrite,
        (MSR_EFER, _) => MsrAction::VmcsEfer,
        (MSR_PAT, _) => MsrAction::VmcsPat,
        (MSR_SYSENTER_CS, _) => MsrAction::VmcsSysenterCs,
        (MSR_SYSENTER_ESP, _) => MsrAction::VmcsSysenterEsp,
        (MSR_SYSENTER_EIP, _) => MsrAction::VmcsSysenterEip,
        (MSR_FS_BASE, _) => MsrAction::VmcsFsBase,
        (MSR_GS_BASE, _) => MsrAction::VmcsGsBase,
        (MSR_STAR, _) | (MSR_LSTAR, _) | (MSR_CSTAR, _) | (MSR_SFMASK, _)
        | (MSR_KERNEL_GS_BASE, _) | (MSR_TSC_AUX, _) => MsrAction::HostPassthrough,
        (MSR_SPEC_CTRL, _) => MsrAction::Shadow,
        (MSR_PRED_CMD, MsrAccess::Write) => MsrAction::IgnoreWrite,
        (MSR_PRED_CMD, MsrAccess::Read) => MsrAction::ReadZero,
        (MSR_BIOS_SIGN_ID, MsrAccess::Read) | (MSR_MTRRCAP, MsrAccess::Read)
        | (MSR_MISC_ENABLE, MsrAccess::Read)
        | (MSR_MTRR_DEF_TYPE, MsrAccess::Read) => MsrAction::HostPassthrough,
        (MSR_BIOS_SIGN_ID, MsrAccess::Write) | (MSR_MTRRCAP, MsrAccess::Write)
        | (MSR_MISC_ENABLE, MsrAccess::Write)
        | (MSR_MTRR_DEF_TYPE, MsrAccess::Write) => MsrAction::IgnoreWrite,
        (_, MsrAccess::Read) => MsrAction::ReadZero,
        (_, MsrAccess::Write) => MsrAction::IgnoreWrite,
    }
}

pub fn check_msr(index: u32, access: MsrAccess) -> (d: FirewallDecision)
    ensures
        msr_blocked(index) ==> d == FirewallDecision::Block,
{
    match classify_msr(index, access) {
        MsrAction::InjectGp => FirewallDecision::Block,
        _ => FirewallDecision::Allow,
    }
}

impl MsrShadows {
    pub fn new() -> (s: Self)
        ensures
            s.spec_ctrl == 0,
            s.apic_base == (0xFEE0_0000u64 | (1u64 << 11)),
    {
        MsrShadows { spec_ctrl: 0, apic_base: 0xFEE0_0000u64 | (1u64 << 11) }
    }

    pub fn shadow_read(&self, index: u32) -> (v: u64)
        ensures
            index == MSR_SPEC_CTRL ==> v == self.spec_ctrl,
            index == MSR_APIC_BASE ==> v == self.apic_base,
            index != MSR_SPEC_CTRL && index != MSR_APIC_BASE ==> v == 0,
    {
        if index == MSR_SPEC_CTRL {
            self.spec_ctrl
        } else if index == MSR_APIC_BASE {
            self.apic_base
        } else {
            0
        }
    }

    pub fn shadow_write(&mut self, index: u32, value: u64)
        ensures
            index == MSR_SPEC_CTRL ==> final(self).spec_ctrl == value
                && final(self).apic_base == old(self).apic_base,
            index == MSR_APIC_BASE ==> final(self).apic_base == value
                && final(self).spec_ctrl == old(self).spec_ctrl,
            index != MSR_SPEC_CTRL && index != MSR_APIC_BASE ==> final(self).spec_ctrl
                == old(self).spec_ctrl && final(self).apic_base == old(self).apic_base,
    {
        if index == MSR_SPEC_CTRL {
            self.spec_ctrl = value;
        } else if index == MSR_APIC_BASE {
            self.apic_base = value;
        }
    }
}

pub proof fn lemma_clear_vmx_bit(x: u32)
    ensures
        ((x & !CPUID_ECX_VMX) & !CPUID_ECX_TSC_DEADLINE | CPUID_ECX_X2APIC) & CPUID_ECX_VMX
            == 0u32,
{
    assert(((x & !CPUID_ECX_VMX) & !CPUID_ECX_TSC_DEADLINE | CPUID_ECX_X2APIC) & CPUID_ECX_VMX
        == 0u32) by (bit_vector);
}

/// Leaf 1 of `filter_cpuid`: host ECX, then the same masks the live function
/// applies. ECX bit 5 is clear, which is `vmx_hidden`.
pub fn filter_cpuid_leaf1(host_ecx: u32, host_edx: u32) -> (out: (u32, u32))
    ensures
        out.0 & CPUID_ECX_VMX == 0,
{
    let ecx = (host_ecx & !CPUID_ECX_VMX) & !CPUID_ECX_TSC_DEADLINE | CPUID_ECX_X2APIC;
    let edx = host_edx | CPUID_EDX_APIC;
    assert(ecx & CPUID_ECX_VMX == 0) by {
        lemma_clear_vmx_bit(host_ecx);
    };
    (ecx, edx)
}

pub fn vmx_hidden(ecx: u32) -> (hidden: bool)
    ensures
        hidden == (ecx & CPUID_ECX_VMX == 0),
{
    ecx & CPUID_ECX_VMX == 0
}

pub fn theorem_vmx_msr_blocked(index: u32, access: MsrAccess)
    requires
        MSR_VMX_BASIC <= index && index <= MSR_VMX_VMFUNC,
{
    let action = classify_msr(index, access);
    let decision = check_msr(index, access);
    assert(action == MsrAction::InjectGp);
    assert(decision == FirewallDecision::Block);
}

pub fn theorem_feature_control_blocked(access: MsrAccess) {
    let action = classify_msr(MSR_FEATURE_CONTROL, access);
    let decision = check_msr(MSR_FEATURE_CONTROL, access);
    assert(action == MsrAction::InjectGp);
    assert(decision == FirewallDecision::Block);
}

pub proof fn lemma_clear_leaf7(ebx: u32, ecx: u32)
    ensures
        (ebx & !(CPUID_LEAF7_EBX_CLFLUSHOPT | CPUID_LEAF7_EBX_CLWB)) & CPUID_LEAF7_EBX_CLFLUSHOPT
            == 0,
        (ebx & !(CPUID_LEAF7_EBX_CLFLUSHOPT | CPUID_LEAF7_EBX_CLWB)) & CPUID_LEAF7_EBX_CLWB == 0,
        (ecx & !(CPUID_LEAF7_ECX_LA57 | CPUID_LEAF7_ECX_WAITPKG)) & CPUID_LEAF7_ECX_LA57 == 0,
        (ecx & !(CPUID_LEAF7_ECX_LA57 | CPUID_LEAF7_ECX_WAITPKG)) & CPUID_LEAF7_ECX_WAITPKG == 0,
{
    assert((ebx & !(CPUID_LEAF7_EBX_CLFLUSHOPT | CPUID_LEAF7_EBX_CLWB))
        & CPUID_LEAF7_EBX_CLFLUSHOPT == 0
        && (ebx & !(CPUID_LEAF7_EBX_CLFLUSHOPT | CPUID_LEAF7_EBX_CLWB)) & CPUID_LEAF7_EBX_CLWB
            == 0 && (ecx & !(CPUID_LEAF7_ECX_LA57 | CPUID_LEAF7_ECX_WAITPKG))
        & CPUID_LEAF7_ECX_LA57 == 0
        && (ecx & !(CPUID_LEAF7_ECX_LA57 | CPUID_LEAF7_ECX_WAITPKG)) & CPUID_LEAF7_ECX_WAITPKG
            == 0) by (bit_vector);
}

/// Leaf 7 subleaf 0 of `filter_cpuid`: clear LA57, WAITPKG, CLFLUSHOPT, and CLWB.
pub fn filter_cpuid_leaf7(host_ebx: u32, host_ecx: u32) -> (out: (u32, u32))
    ensures
        out.0 & CPUID_LEAF7_EBX_CLFLUSHOPT == 0,
        out.0 & CPUID_LEAF7_EBX_CLWB == 0,
        out.1 & CPUID_LEAF7_ECX_LA57 == 0,
        out.1 & CPUID_LEAF7_ECX_WAITPKG == 0,
{
    let ebx = host_ebx & !(CPUID_LEAF7_EBX_CLFLUSHOPT | CPUID_LEAF7_EBX_CLWB);
    let ecx = host_ecx & !(CPUID_LEAF7_ECX_LA57 | CPUID_LEAF7_ECX_WAITPKG);
    assert(ebx & CPUID_LEAF7_EBX_CLFLUSHOPT == 0 && ebx & CPUID_LEAF7_EBX_CLWB == 0
        && ecx & CPUID_LEAF7_ECX_LA57 == 0 && ecx & CPUID_LEAF7_ECX_WAITPKG == 0) by {
        lemma_clear_leaf7(host_ebx, host_ecx);
    };
    (ebx, ecx)
}

pub fn theorem_leaf1_hides_vmx(host_ecx: u32, host_edx: u32) {
    let (ecx, _edx) = filter_cpuid_leaf1(host_ecx, host_edx);
    let hidden = vmx_hidden(ecx);
    assert(hidden);
}

pub fn theorem_leaf7_hides_features(host_ebx: u32, host_ecx: u32) {
    let (ebx, ecx) = filter_cpuid_leaf7(host_ebx, host_ecx);
    assert(ebx & CPUID_LEAF7_EBX_CLFLUSHOPT == 0);
    assert(ebx & CPUID_LEAF7_EBX_CLWB == 0);
    assert(ecx & CPUID_LEAF7_ECX_LA57 == 0);
    assert(ecx & CPUID_LEAF7_ECX_WAITPKG == 0);
}

pub fn theorem_shadow_write_isolates(mut s: MsrShadows, value: u64) {
    let apic = s.apic_base;
    s.shadow_write(MSR_SPEC_CTRL, value);
    assert(s.spec_ctrl == value);
    assert(s.apic_base == apic);
}

} // verus!
