//! VMCS field encodings (Intel SDM Vol. 3D Appendix B).
//!
//! Pillar: [V]
//! Proven Core: **inside** (ADR-002)
//! VERIFICATION: L0 — encodings are architectural constants

#![allow(dead_code)]

// ── 16-bit control ──────────────────────────────────────────────────
/// VPID (SDM Appendix B). 0 is reserved; Windows VPIDs start at 1.
pub const VIRTUAL_PROCESSOR_ID: u64 = 0x0000_0000;

// ── 16-bit guest state ──────────────────────────────────────────────
pub const GUEST_ES_SELECTOR: u64 = 0x0000_0800;
pub const GUEST_CS_SELECTOR: u64 = 0x0000_0802;
pub const GUEST_SS_SELECTOR: u64 = 0x0000_0804;
pub const GUEST_DS_SELECTOR: u64 = 0x0000_0806;
pub const GUEST_FS_SELECTOR: u64 = 0x0000_0808;
pub const GUEST_GS_SELECTOR: u64 = 0x0000_080A;
pub const GUEST_LDTR_SELECTOR: u64 = 0x0000_080C;
pub const GUEST_TR_SELECTOR: u64 = 0x0000_080E;

// ── 16-bit host state ───────────────────────────────────────────────
pub const HOST_ES_SELECTOR: u64 = 0x0000_0C00;
pub const HOST_CS_SELECTOR: u64 = 0x0000_0C02;
pub const HOST_SS_SELECTOR: u64 = 0x0000_0C04;
pub const HOST_DS_SELECTOR: u64 = 0x0000_0C06;
pub const HOST_FS_SELECTOR: u64 = 0x0000_0C08;
pub const HOST_GS_SELECTOR: u64 = 0x0000_0C0A;
pub const HOST_TR_SELECTOR: u64 = 0x0000_0C0C;

// ── 64-bit control ──────────────────────────────────────────────────
/// TSC offset (SDM Appendix B). Added to the host TSC when offsetting is on.
pub const VMCS_TSC_OFFSET: u64 = 0x0000_2010;
pub const IO_BITMAP_A: u64 = 0x0000_2000;
pub const IO_BITMAP_B: u64 = 0x0000_2002;
pub const MSR_BITMAP: u64 = 0x0000_2004;
/// Virtual-APIC page (SDM Appendix B). Windows TPR shadow only.
pub const VIRTUAL_APIC_PAGE_ADDR: u64 = 0x0000_2012;
/// APIC-access page HPA (SDM Appendix B). APICv only; not in `VMCS_CLONE_FIELDS`.
pub const APIC_ACCESS_ADDR: u64 = 0x0000_2014;
/// EOI-exit bitmap words (SDM Appendix B). APICv VID only; not cloned.
pub const EOI_EXIT_BITMAP0: u64 = 0x0000_201C;
pub const EOI_EXIT_BITMAP1: u64 = 0x0000_201E;
pub const EOI_EXIT_BITMAP2: u64 = 0x0000_2020;
pub const EOI_EXIT_BITMAP3: u64 = 0x0000_2022;
/// EPT pointer (EPTP).
pub const EPT_POINTER: u64 = 0x0000_201A;
pub const VMCS_LINK_POINTER: u64 = 0x0000_2800;
pub const GUEST_IA32_DEBUGCTL: u64 = 0x0000_2802;
pub const GUEST_IA32_PAT: u64 = 0x0000_2804;
pub const GUEST_IA32_EFER: u64 = 0x0000_2806;

// ── 64-bit host state ───────────────────────────────────────────────
pub const HOST_IA32_PAT: u64 = 0x0000_2C00;
pub const HOST_IA32_EFER: u64 = 0x0000_2C02;

// ── 32-bit control ──────────────────────────────────────────────────
pub const PIN_BASED_VM_EXEC_CONTROL: u64 = 0x0000_4000;
pub const PRIMARY_PROC_BASED_VM_EXEC_CONTROL: u64 = 0x0000_4002;
pub const EXCEPTION_BITMAP: u64 = 0x0000_4004;
pub const PAGE_FAULT_ERROR_CODE_MASK: u64 = 0x0000_4006;
pub const PAGE_FAULT_ERROR_CODE_MATCH: u64 = 0x0000_4008;
pub const CR3_TARGET_COUNT: u64 = 0x0000_400A;
pub const VM_EXIT_CONTROLS: u64 = 0x0000_400C;
pub const VM_EXIT_MSR_STORE_COUNT: u64 = 0x0000_400E;
pub const VM_EXIT_MSR_LOAD_COUNT: u64 = 0x0000_4010;
pub const VM_ENTRY_CONTROLS: u64 = 0x0000_4012;
pub const VM_ENTRY_MSR_LOAD_COUNT: u64 = 0x0000_4014;
pub const VM_ENTRY_INTERRUPTION_INFO: u64 = 0x0000_4016;
pub const VM_ENTRY_EXCEPTION_ERROR_CODE: u64 = 0x0000_4018;
pub const TPR_THRESHOLD: u64 = 0x0000_401C;
pub const SECONDARY_VM_EXEC_CONTROL: u64 = 0x0000_401E;

// ── 32-bit read-only data ───────────────────────────────────────────
pub const VM_INSTRUCTION_ERROR: u64 = 0x0000_4400;
pub const EXIT_REASON: u64 = 0x0000_4402;
/// VM-exit interruption information (valid when ack-interrupt-on-exit).
pub const VM_EXIT_INTR_INFO: u64 = 0x0000_4404;
/// VM-exit interruption error code (when bit 11 of intr info is set).
pub const VM_EXIT_INTR_ERROR_CODE: u64 = 0x0000_4406;
/// IDT-vectoring information (which exception was being delivered when this exit occurred).
pub const IDT_VECTORING_INFO: u64 = 0x0000_4408;
/// IDT-vectoring error code (when bit 11 of IDT-vectoring info is set).
pub const IDT_VECTORING_ERROR_CODE: u64 = 0x0000_440A;
pub const VM_EXIT_INSTRUCTION_LEN: u64 = 0x0000_440C;
pub const EXIT_QUALIFICATION: u64 = 0x0000_6400;

// ── 32-bit guest state ──────────────────────────────────────────────
pub const GUEST_ES_LIMIT: u64 = 0x0000_4800;
pub const GUEST_CS_LIMIT: u64 = 0x0000_4802;
pub const GUEST_SS_LIMIT: u64 = 0x0000_4804;
pub const GUEST_DS_LIMIT: u64 = 0x0000_4806;
pub const GUEST_FS_LIMIT: u64 = 0x0000_4808;
pub const GUEST_GS_LIMIT: u64 = 0x0000_480A;
pub const GUEST_LDTR_LIMIT: u64 = 0x0000_480C;
pub const GUEST_TR_LIMIT: u64 = 0x0000_480E;
pub const GUEST_GDTR_LIMIT: u64 = 0x0000_4810;
pub const GUEST_IDTR_LIMIT: u64 = 0x0000_4812;
pub const GUEST_ES_ACCESS_RIGHTS: u64 = 0x0000_4814;
pub const GUEST_CS_ACCESS_RIGHTS: u64 = 0x0000_4816;
pub const GUEST_SS_ACCESS_RIGHTS: u64 = 0x0000_4818;
pub const GUEST_DS_ACCESS_RIGHTS: u64 = 0x0000_481A;
pub const GUEST_FS_ACCESS_RIGHTS: u64 = 0x0000_481C;
pub const GUEST_GS_ACCESS_RIGHTS: u64 = 0x0000_481E;
pub const GUEST_LDTR_ACCESS_RIGHTS: u64 = 0x0000_4820;
pub const GUEST_TR_ACCESS_RIGHTS: u64 = 0x0000_4822;
pub const GUEST_INTERRUPTIBILITY_STATE: u64 = 0x0000_4824;
pub const GUEST_ACTIVITY_STATE: u64 = 0x0000_4826;
/// Guest interrupt status (SDM Appendix B). RVI in bits 7:0, SVI in 15:8.
/// APICv VID only; not in `VMCS_CLONE_FIELDS`.
pub const GUEST_INTR_STATUS: u64 = 0x0000_0810;
pub const GUEST_IA32_SYSENTER_CS: u64 = 0x0000_482A;

// ── 32-bit host state ───────────────────────────────────────────────
pub const HOST_IA32_SYSENTER_CS: u64 = 0x0000_4C00;

// ── natural-width control ───────────────────────────────────────────
pub const CR0_GUEST_HOST_MASK: u64 = 0x0000_6000;
pub const CR4_GUEST_HOST_MASK: u64 = 0x0000_6002;
pub const CR0_READ_SHADOW: u64 = 0x0000_6004;
pub const CR4_READ_SHADOW: u64 = 0x0000_6006;

// ── natural-width guest state ───────────────────────────────────────
pub const GUEST_CR0: u64 = 0x0000_6800;
pub const GUEST_CR3: u64 = 0x0000_6802;
pub const GUEST_CR4: u64 = 0x0000_6804;
pub const GUEST_ES_BASE: u64 = 0x0000_6806;
pub const GUEST_CS_BASE: u64 = 0x0000_6808;
pub const GUEST_SS_BASE: u64 = 0x0000_680A;
pub const GUEST_DS_BASE: u64 = 0x0000_680C;
pub const GUEST_FS_BASE: u64 = 0x0000_680E;
pub const GUEST_GS_BASE: u64 = 0x0000_6810;
pub const GUEST_LDTR_BASE: u64 = 0x0000_6812;
pub const GUEST_TR_BASE: u64 = 0x0000_6814;
pub const GUEST_GDTR_BASE: u64 = 0x0000_6816;
pub const GUEST_IDTR_BASE: u64 = 0x0000_6818;
pub const GUEST_DR7: u64 = 0x0000_681A;
pub const GUEST_RSP: u64 = 0x0000_681C;
pub const GUEST_RIP: u64 = 0x0000_681E;
pub const GUEST_RFLAGS: u64 = 0x0000_6820;
pub const GUEST_PENDING_DBG_EXCEPTIONS: u64 = 0x0000_6822;
pub const GUEST_IA32_SYSENTER_ESP: u64 = 0x0000_6824;
pub const GUEST_IA32_SYSENTER_EIP: u64 = 0x0000_6826;

// ── natural-width host state ────────────────────────────────────────
pub const HOST_CR0: u64 = 0x0000_6C00;
pub const HOST_CR3: u64 = 0x0000_6C02;
pub const HOST_CR4: u64 = 0x0000_6C04;
pub const HOST_FS_BASE: u64 = 0x0000_6C06;
pub const HOST_GS_BASE: u64 = 0x0000_6C08;
pub const HOST_TR_BASE: u64 = 0x0000_6C0A;
pub const HOST_GDTR_BASE: u64 = 0x0000_6C0C;
pub const HOST_IDTR_BASE: u64 = 0x0000_6C0E;
pub const HOST_IA32_SYSENTER_ESP: u64 = 0x0000_6C10;
pub const HOST_IA32_SYSENTER_EIP: u64 = 0x0000_6C12;
pub const HOST_RSP: u64 = 0x0000_6C14;
pub const HOST_RIP: u64 = 0x0000_6C16;

// ── pin-based control bits ──────────────────────────────────────────
/// External-interrupt exiting (SDM Vol. 3C).
pub const PIN_BASED_EXTERNAL_INTERRUPT_EXITING: u32 = 1 << 0;

// ── primary proc-based control bits ─────────────────────────────────
/// Interrupt-window exiting (inject when guest IF becomes 1).
pub const CPU_BASED_INTERRUPT_WINDOW_EXITING: u32 = 1 << 2;
/// Use TSC offsetting (primary bit 3). Guest-UEFI VMCS only (B10).
/// Guest TSC is host TSC plus `VMCS_TSC_OFFSET`. Do not OR into the E4 SHELL VMCS.
pub const CPU_BASED_USE_TSC_OFFSETTING: u32 = 1 << 3;
pub const CPU_BASED_HLT_EXITING: u32 = 1 << 7;
/// INVLPG exiting (primary bit 9). Often allowed0=1 (cannot clear). Linux
/// INVLPG is then skip-decoded; do not use stale MMIO `insn_len`.
pub const CPU_BASED_INVLPG_EXITING: u32 = 1 << 9;
/// CR8-load exiting (MOV from CR8). Guest-UEFI only; reads lapic_virt TPR class.
/// Do not OR into the E4 SHELL VMCS in `launch.rs`.
pub const CPU_BASED_CR8_LOAD_EXITING: u32 = 1 << 19;
/// CR8-store exiting (MOV to CR8). Guest-UEFI only; writes lapic_virt TPR.
/// Do not OR into the E4 SHELL VMCS in `launch.rs`.
pub const CPU_BASED_CR8_STORE_EXITING: u32 = 1 << 20;
/// Use TPR shadow (primary bit 21). Not CPUID — CPUID always exits in VMX.
/// Kept named for the bit position only; do not set unless Virtual-APIC is armed.
pub const CPU_BASED_USE_TPR_SHADOW: u32 = 1 << 21;
/// Unconditional I/O exiting (ignored if USE_IO_BITMAPS is 1).
pub const CPU_BASED_UNCONDITIONAL_IO: u32 = 1 << 24;
pub const CPU_BASED_USE_IO_BITMAPS: u32 = 1 << 25;
pub const CPU_BASED_USE_MSR_BITMAPS: u32 = 1 << 28;
pub const CPU_BASED_ACTIVATE_SECONDARY: u32 = 1 << 31;

/// Secondary proc-based: enable EPT.
pub const SECONDARY_ENABLE_EPT: u32 = 1 << 1;
/// Secondary proc-based: allow RDTSCP in guest (else #UD — Linux clocksource).
pub const SECONDARY_ENABLE_RDTSCP: u32 = 1 << 3;
/// Secondary proc-based: allow INVPCID in guest (else #UD — Linux PCID TLB shootdown).
pub const SECONDARY_ENABLE_INVPCID: u32 = 1 << 12;
/// Secondary proc-based: allow XSAVES/XRSTORS (else #UD — compacted XSAVE on iron).
pub const SECONDARY_ENABLE_XSAVES: u32 = 1 << 20;
/// Secondary proc-based: unrestricted guest (Intel SDM Vol. 3C Table 24-7 bit 7).
/// Guest-UEFI contract only (ADR-014 Stage 15). Do not OR into the E4 SHELL VMCS.
pub const SECONDARY_ENABLE_UNRESTRICTED_GUEST: u32 = 1 << 7;
/// Secondary proc-based: enable VPID (bit 5). Windows guests only (B13-D19).
pub const SECONDARY_ENABLE_VPID: u32 = 1 << 5;
/// Secondary proc-based: virtualize APIC accesses (bit 0). APICv.
pub const SECONDARY_VIRTUALIZE_APIC_ACCESSES: u32 = 1 << 0;
/// Secondary proc-based: APIC-register virtualization (bit 8). APICv.
pub const SECONDARY_APIC_REGISTER_VIRTUALIZATION: u32 = 1 << 8;
/// Secondary proc-based: virtual-interrupt delivery (bit 9). APICv VID.
pub const SECONDARY_VIRTUAL_INTR_DELIVERY: u32 = 1 << 9;

// ── VM-exit / VM-entry control bits ─────────────────────────────────
pub const VM_EXIT_HOST_ADDR_SPACE_SIZE: u32 = 1 << 9;
/// Acknowledge interrupt on exit (vector in VM_EXIT_INTR_INFO).
pub const VM_EXIT_ACK_INTERRUPT_ON_EXIT: u32 = 1 << 15;
pub const VM_EXIT_SAVE_IA32_EFER: u32 = 1 << 20;
pub const VM_EXIT_LOAD_IA32_EFER: u32 = 1 << 21;
/// Exit-control: save IA32_PAT (often forced in allowed1 on Xeon).
pub const VM_EXIT_SAVE_IA32_PAT: u32 = 1 << 18;
/// Exit-control: load IA32_PAT into host (must pair with HOST_IA32_PAT).
pub const VM_EXIT_LOAD_IA32_PAT: u32 = 1 << 19;
pub const VM_ENTRY_IA32E_MODE: u32 = 1 << 9;
pub const VM_ENTRY_LOAD_IA32_EFER: u32 = 1 << 15;
/// Entry-control: load IA32_PAT from GUEST_IA32_PAT (often forced in allowed1).
pub const VM_ENTRY_LOAD_IA32_PAT: u32 = 1 << 14;

/// Basic exit reason: exception or NMI.
pub const EXIT_REASON_EXCEPTION_NMI: u32 = 0;
/// Basic exit reason: external interrupt.
pub const EXIT_REASON_EXTERNAL_INTERRUPT: u32 = 1;
/// Basic exit reason: triple fault.
pub const EXIT_REASON_TRIPLE_FAULT: u32 = 2;
/// Basic exit reason: interrupt window.
pub const EXIT_REASON_INTERRUPT_WINDOW: u32 = 7;
/// Basic exit reason: CPUID.
pub const EXIT_REASON_CPUID: u32 = 10;
/// Basic exit reason: HLT.
pub const EXIT_REASON_HLT: u32 = 12;
/// Basic exit reason: VMCALL (SDM Vol. 3D Appendix C).
pub const EXIT_REASON_VMCALL: u32 = 18;
/// Basic exit reason: control-register access.
pub const EXIT_REASON_CR_ACCESS: u32 = 28;
/// Basic exit reason: I/O instruction.
pub const EXIT_REASON_IO_INSTRUCTION: u32 = 30;
/// RDMSR
pub const EXIT_REASON_MSR_READ: u32 = 31;
/// WRMSR
pub const EXIT_REASON_MSR_WRITE: u32 = 32;
/// VM-entry failure due to invalid guest state.
pub const EXIT_REASON_VMENTRY_GUEST_STATE: u32 = 33;
/// VM-entry failure due to MSR loading.
pub const EXIT_REASON_VMENTRY_MSR_LOAD: u32 = 34;
/// TPR below threshold. MOV CR8 already retired (SDM 25.1.3 / Appendix C).
pub const EXIT_REASON_TPR_BELOW_THRESHOLD: u32 = 43;
/// APIC access (fault-like). Guest accessed the APIC-access page.
pub const EXIT_REASON_APIC_ACCESS: u32 = 44;
/// EOI induced (trap-like). Level vector EOI with `EOI_EXIT_BITMAP` bit set.
pub const EXIT_REASON_EOI_INDUCED: u32 = 45;
/// EPT violation.
pub const EXIT_REASON_EPT_VIOLATION: u32 = 48;
/// IA32_VMX_EPT_VPID_CAP. Also named in `arch/cpu.rs`.
pub const IA32_VMX_EPT_VPID_CAP: u32 = 0x48C;
/// XSETBV (always exits from non-root).
pub const EXIT_REASON_XSETBV: u32 = 55;
/// APIC write (trap-like). Hardware already stored the virtual-APIC register.
pub const EXIT_REASON_APIC_WRITE: u32 = 56;

/// Guest-physical address (EPT violation / misconfig).
pub const GUEST_PHYSICAL_ADDRESS: u64 = 0x0000_2400;

/// Exception bitmap: catch fatal faults before they escalate to triple fault.
///
/// Do **not** intercept `#PF`: ZO demand-maps identity ranges.
/// Do **not** intercept `#GP`: MSR firewall injects `#GP(0)` for blocked MSRs
/// and Linux has a stage2 IDT handler after relocate.
/// Do **not** intercept `#UD`: Linux uses it for feature probes / alternatives;
/// intercepting after IDT install killed boot at serial8250 (M3.10).
pub const LINUX_EXCEPTION_BITMAP: u32 = (1 << 0) // #DE
    | (1 << 8) // #DF
    | (1 << 10) // #TS
    | (1 << 11) // #NP
    | (1 << 12) // #SS
    | (1 << 17) // #AC
    | (1 << 19); // #XF

/// Writable VMCS fields used to clone G0 (SDM: VMCS data is implementation-specific;
/// `memcpy` of a `VMCLEAR`'d region is not a valid relocate). Skip `VMREAD` failures
/// for optional components (PAT, TPR threshold, …).
pub const VMCS_CLONE_FIELDS: &[u64] = &[
    GUEST_ES_SELECTOR,
    GUEST_CS_SELECTOR,
    GUEST_SS_SELECTOR,
    GUEST_DS_SELECTOR,
    GUEST_FS_SELECTOR,
    GUEST_GS_SELECTOR,
    GUEST_LDTR_SELECTOR,
    GUEST_TR_SELECTOR,
    HOST_ES_SELECTOR,
    HOST_CS_SELECTOR,
    HOST_SS_SELECTOR,
    HOST_DS_SELECTOR,
    HOST_FS_SELECTOR,
    HOST_GS_SELECTOR,
    HOST_TR_SELECTOR,
    IO_BITMAP_A,
    IO_BITMAP_B,
    MSR_BITMAP,
    EPT_POINTER,
    VMCS_LINK_POINTER,
    GUEST_IA32_DEBUGCTL,
    GUEST_IA32_PAT,
    GUEST_IA32_EFER,
    HOST_IA32_PAT,
    HOST_IA32_EFER,
    PIN_BASED_VM_EXEC_CONTROL,
    PRIMARY_PROC_BASED_VM_EXEC_CONTROL,
    EXCEPTION_BITMAP,
    PAGE_FAULT_ERROR_CODE_MASK,
    PAGE_FAULT_ERROR_CODE_MATCH,
    CR3_TARGET_COUNT,
    VM_EXIT_CONTROLS,
    VM_EXIT_MSR_STORE_COUNT,
    VM_EXIT_MSR_LOAD_COUNT,
    VM_ENTRY_CONTROLS,
    VM_ENTRY_MSR_LOAD_COUNT,
    VM_ENTRY_INTERRUPTION_INFO,
    VM_ENTRY_EXCEPTION_ERROR_CODE,
    TPR_THRESHOLD,
    SECONDARY_VM_EXEC_CONTROL,
    GUEST_ES_LIMIT,
    GUEST_CS_LIMIT,
    GUEST_SS_LIMIT,
    GUEST_DS_LIMIT,
    GUEST_FS_LIMIT,
    GUEST_GS_LIMIT,
    GUEST_LDTR_LIMIT,
    GUEST_TR_LIMIT,
    GUEST_GDTR_LIMIT,
    GUEST_IDTR_LIMIT,
    GUEST_ES_ACCESS_RIGHTS,
    GUEST_CS_ACCESS_RIGHTS,
    GUEST_SS_ACCESS_RIGHTS,
    GUEST_DS_ACCESS_RIGHTS,
    GUEST_FS_ACCESS_RIGHTS,
    GUEST_GS_ACCESS_RIGHTS,
    GUEST_LDTR_ACCESS_RIGHTS,
    GUEST_TR_ACCESS_RIGHTS,
    GUEST_INTERRUPTIBILITY_STATE,
    GUEST_ACTIVITY_STATE,
    GUEST_IA32_SYSENTER_CS,
    HOST_IA32_SYSENTER_CS,
    CR0_GUEST_HOST_MASK,
    CR4_GUEST_HOST_MASK,
    CR0_READ_SHADOW,
    CR4_READ_SHADOW,
    GUEST_CR0,
    GUEST_CR3,
    GUEST_CR4,
    GUEST_ES_BASE,
    GUEST_CS_BASE,
    GUEST_SS_BASE,
    GUEST_DS_BASE,
    GUEST_FS_BASE,
    GUEST_GS_BASE,
    GUEST_LDTR_BASE,
    GUEST_TR_BASE,
    GUEST_GDTR_BASE,
    GUEST_IDTR_BASE,
    GUEST_DR7,
    GUEST_RSP,
    GUEST_RIP,
    GUEST_RFLAGS,
    GUEST_PENDING_DBG_EXCEPTIONS,
    GUEST_IA32_SYSENTER_ESP,
    GUEST_IA32_SYSENTER_EIP,
    HOST_CR0,
    HOST_CR3,
    HOST_CR4,
    HOST_FS_BASE,
    HOST_GS_BASE,
    HOST_TR_BASE,
    HOST_GDTR_BASE,
    HOST_IDTR_BASE,
    HOST_IA32_SYSENTER_ESP,
    HOST_IA32_SYSENTER_EIP,
    HOST_RSP,
    HOST_RIP,
];

#[cfg(test)]
mod fields_test {
    use super::*;

    #[test]
    fn encodings_match_sdm_appendix_b() {
        assert_eq!(GUEST_RIP, 0x681E);
        assert_eq!(HOST_RIP, 0x6C16);
        assert_eq!(EPT_POINTER, 0x201A);
        assert_eq!(EXIT_REASON, 0x4402);
        assert_eq!(VM_EXIT_INTR_ERROR_CODE, 0x4406);
        assert_eq!(IDT_VECTORING_INFO, 0x4408);
        assert_eq!(IDT_VECTORING_ERROR_CODE, 0x440A);
        assert_eq!(PIN_BASED_VM_EXEC_CONTROL, 0x4000);
        assert_eq!(EXIT_REASON_HLT, 12);
        assert_eq!(SECONDARY_ENABLE_EPT, 1 << 1);
        assert_eq!(SECONDARY_ENABLE_RDTSCP, 1 << 3);
        assert_eq!(SECONDARY_ENABLE_INVPCID, 1 << 12);
        assert_eq!(SECONDARY_ENABLE_XSAVES, 1 << 20);
        assert_eq!(SECONDARY_ENABLE_UNRESTRICTED_GUEST, 1 << 7);
        assert_eq!(CPU_BASED_INTERRUPT_WINDOW_EXITING, 1 << 2);
        assert_eq!(CPU_BASED_USE_TSC_OFFSETTING, 1 << 3);
        assert_eq!(VMCS_TSC_OFFSET, 0x2010);
        assert_eq!(CPU_BASED_INVLPG_EXITING, 1 << 9);
        assert_eq!(EXIT_REASON_INTERRUPT_WINDOW, 7);
        assert_eq!(GUEST_INTR_STATUS, 0x0000_0810);
        assert_eq!(APIC_ACCESS_ADDR, 0x0000_2014);
        assert_eq!(EOI_EXIT_BITMAP0, 0x0000_201C);
        assert_eq!(EOI_EXIT_BITMAP1, 0x0000_201E);
        assert_eq!(EOI_EXIT_BITMAP2, 0x0000_2020);
        assert_eq!(EOI_EXIT_BITMAP3, 0x0000_2022);
        assert_eq!(SECONDARY_VIRTUALIZE_APIC_ACCESSES, 1 << 0);
        assert_eq!(SECONDARY_APIC_REGISTER_VIRTUALIZATION, 1 << 8);
        assert_eq!(SECONDARY_VIRTUAL_INTR_DELIVERY, 1 << 9);
        assert_eq!(EXIT_REASON_APIC_ACCESS, 44);
        assert_eq!(EXIT_REASON_EOI_INDUCED, 45);
        assert_eq!(EXIT_REASON_APIC_WRITE, 56);
        assert!(!VMCS_CLONE_FIELDS.contains(&GUEST_INTR_STATUS));
        assert!(!VMCS_CLONE_FIELDS.contains(&APIC_ACCESS_ADDR));
        assert!(!VMCS_CLONE_FIELDS.contains(&EOI_EXIT_BITMAP0));
        assert!(!VMCS_CLONE_FIELDS.contains(&EOI_EXIT_BITMAP1));
        assert!(!VMCS_CLONE_FIELDS.contains(&EOI_EXIT_BITMAP2));
        assert!(!VMCS_CLONE_FIELDS.contains(&EOI_EXIT_BITMAP3));
    }

    #[test]
    fn vmcs_clone_fields_unique_and_include_rip() {
        assert!(VMCS_CLONE_FIELDS.len() >= 60);
        assert!(VMCS_CLONE_FIELDS.contains(&GUEST_RIP));
        assert!(VMCS_CLONE_FIELDS.contains(&GUEST_RSP));
        assert!(VMCS_CLONE_FIELDS.contains(&GUEST_CR3));
        assert!(VMCS_CLONE_FIELDS.contains(&EPT_POINTER));
        assert!(VMCS_CLONE_FIELDS.contains(&HOST_RIP));
        assert!(VMCS_CLONE_FIELDS.contains(&CR4_GUEST_HOST_MASK));
        assert!(VMCS_CLONE_FIELDS.contains(&EXCEPTION_BITMAP));
        // Read-only exit info: cloning would be a VMWRITE of a RO field.
        assert!(!VMCS_CLONE_FIELDS.contains(&IDT_VECTORING_INFO));
        assert!(!VMCS_CLONE_FIELDS.contains(&IDT_VECTORING_ERROR_CODE));
        for (i, &a) in VMCS_CLONE_FIELDS.iter().enumerate() {
            for (j, &b) in VMCS_CLONE_FIELDS.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b, "duplicate VMCS clone encoding 0x{a:x}");
                }
            }
        }
    }
}
