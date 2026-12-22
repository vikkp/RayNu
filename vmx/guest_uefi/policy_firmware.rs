#[allow(unused_imports)]
use super::*;

pub fn last_hlt_retaddr() -> u64 {
    LAST_HLT_RET.load(Ordering::Acquire)
}

/// 8 bytes immediately before CpuSleep return (`ret-8`).
/// Iron COM2 `6c4bfde` ConIn CR fired; HLT `ret=0x7ff0e055` still
/// `ataio=0`. DxeCore WaitForEvent is a timer wait, not serial ConIn.
/// print HLT callsite. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_cpusleep_callsite(bytes: [u8; 8]) -> u64 {
    u64::from_le_bytes(bytes)
}

pub fn last_hlt_callsite() -> u64 {
    LAST_HLT_CALL.load(Ordering::Acquire)
}

/// Iron COM2 `2d4ab51` HLT `ret=0x7ff0e055` is DxeCore WaitForEvent
/// (same image as AcpiTimer `0x7ff635d2`), not PciBus `0x7f01xxxx`.
/// EnableAttributes + ROM probe already ran; IdeBus never issued ATA.
/// One CR into guest COM1 so a serial ConIn wait can return. Not HLT
/// policy. Not PIT. iso=0 does not push. firmware ConIn CR.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_conin_cr_on_hlt(
    product_iso: bool,
    pci_ide: bool,
    ataio: u32,
    already: bool,
) -> bool {
    product_iso && pci_ide && ataio == 0 && !already
}

/// Firmware HLT heuristics apply only before an OS kernel is running.
/// `linux` is any post-EBS kernel, Linux or Windows. OVMF (`linux == false`)
/// keeps the existing predicate.
pub const fn guest_uefi_firmware_hlt_heuristic(linux: bool, firmware: bool) -> bool {
    !linux && firmware
}

/// Iron COM2 `0b770cd` `rethx=0xe056ff41b84d8b48` =
/// `48 8b 4d b8 41 ff 56 e0` = `mov rcx,[rbp-0x48]; call [r14-0x20]`.
/// DxeCore WaitForEvent invokes CpuSleep that way. CpuSleep returns
/// (HLT skip after one-shot) and the wait loops — the event never
/// signals. PIT `0x20` and ConIn CR did not complete it.
pub const GUEST_UEFI_WFE_HLT_RET: u64 = 0x7ff0_e055;
pub const GUEST_UEFI_WFE_CALLSITE: u64 = 0xe056_ff41_b84d_8b48;

/// One-shot: unwind that WaitForEvent as `EFI_SUCCESS` (`xor eax,eax;
/// leave; ret`). Not HLT policy. Not another print. iso=0 does not
/// unwind. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_waitforevent_force_return(
    product_iso: bool,
    pci_ide: bool,
    ataio: u32,
    already: bool,
    retaddr: u64,
) -> bool {
    product_iso && pci_ide && ataio == 0 && !already && retaddr == GUEST_UEFI_WFE_HLT_RET
}

/// Iron COM2 `e0d5c55` WaitForEvent return `caller=0x7feffe28`, then
/// EPT `reason=0x34` `rip=0x7ec8f6ff`
/// `insn=31c031ff8903eb0348ffc7493b7e1873` still `ataio=0`.
/// `xor eax,eax; xor edi,edi; mov [rbx],eax` is firmware ZeroMem.
/// Not a second unwind. Not `ISO-INSTALL-OK`.
pub const GUEST_UEFI_WFE_CALLER: u64 = 0x7fef_fe28;
pub const GUEST_UEFI_ZEROMEM_EPT_RIP: u64 = 0x7ec8_f6ff;
pub const GUEST_UEFI_ZEROMEM_FILL_CAP: u64 = 16 * 1024 * 1024;

/// COM2 when the post-WFE ZeroMem EPT is filled host-side.
pub const GUEST_UEFI_ZEROMEM_EPT_PREFIX: &str = "boot: guest-UEFI firmware ZeroMem ept gpa=0x";

/// Named iron RIP after `e0d5c55` WFE return. iso=0 does not fill.
pub fn guest_uefi_firmware_zeromem_ept(
    product_iso: bool,
    pci_ide: bool,
    ataio: u32,
    wfe_done: bool,
    rip: u64,
) -> bool {
    product_iso && pci_ide && ataio == 0 && wfe_done && rip == GUEST_UEFI_ZEROMEM_EPT_RIP
}

/// `31 c0 31 ff 89 03` = `xor eax,eax; xor edi,edi; mov [rbx],eax`.
pub fn guest_uefi_firmware_zeromem_insn(b: [u8; 6]) -> bool {
    b == [0x31, 0xc0, 0x31, 0xff, 0x89, 0x03]
}

/// Dest must be low identity or leftover report-RAM. Cap 16 MiB so a
/// smashed `rbx` / `[r14+0x18]` cannot wipe the pool. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_zeromem_dest_ok(dest: u64, count: u64) -> bool {
    if dest == 0 || count == 0 || count > GUEST_UEFI_ZEROMEM_FILL_CAP {
        return false;
    }
    let end = dest.saturating_add(count);
    if end < dest || end == dest {
        return false;
    }
    if dest < GUEST_UEFI_LOW_RAM_BYTES {
        return end <= GUEST_UEFI_LOW_RAM_BYTES;
    }
    guest_uefi_report_ram_should_map(dest) && guest_uefi_report_ram_should_map(end.saturating_sub(1))
}

/// Iron COM2 `c8d504d`: after WFE return, preemption timer (`reason=0x34`,
/// not EPT `0x30`) at firmware report-RAM. Noskip
/// `insn=f30f1efa48833d4c9b00000448b80300` =
/// `endbr64; cmp qword [rip+disp], 4; mov rax, …`. Existing
/// [`preempt_deadloop_skip_len`] only skips pause / backward jcc /
/// delay_loop (`cmp [rip], 0`). Forward `je +0x6c` at `0x7ec8f639`
/// is not skipped. Not `ISO-INSTALL-OK`.
pub const GUEST_UEFI_WFE_PREEMPT_SKIP_PREFIX: &str =
    "boot: guest-UEFI firmware WFE preempt skip len=";

/// Bytes to advance after WFE when the named noskip pattern matches.
///
/// INVARIANTS:
/// - 0 unless product ISO + IDE enumerated + `ataio==0` + WFE already returned
/// - 12: `endbr64` + `cmp qword [rip+disp32], imm8`
/// - 4: `endbr64` alone
/// - 8: `cmp qword [rip+disp32], imm8` alone
/// - never a forward `jcc`
pub fn guest_uefi_firmware_wfe_preempt_skip_len(
    product_iso: bool,
    pci_ide: bool,
    ataio: u32,
    wfe_done: bool,
    bytes: &[u8],
) -> u8 {
    if !(product_iso && pci_ide && ataio == 0 && wfe_done) {
        return 0;
    }
    if bytes.len() >= 12
        && bytes[0] == 0xF3
        && bytes[1] == 0x0F
        && bytes[2] == 0x1E
        && bytes[3] == 0xFA
        && bytes[4] == 0x48
        && bytes[5] == 0x83
        && bytes[6] == 0x3D
    {
        return 12;
    }
    if bytes.len() >= 4
        && bytes[0] == 0xF3
        && bytes[1] == 0x0F
        && bytes[2] == 0x1E
        && bytes[3] == 0xFA
    {
        return 4;
    }
    if bytes.len() >= 8 && bytes[0] == 0x48 && bytes[1] == 0x83 && bytes[2] == 0x3D {
        return 8;
    }
    0
}

/// Iron COM2 `d0e44d4`: WFE preempt skip **hit**
/// (`len=12 rip=0x7ff0e7e8`) then the same `endbr64+cmp [rip],4`
/// re-entered (`spin jmp skip` ×8) still `ataio=0`. Skip-12 lands on
/// `mov rax, 3` (not-ready). Do not skip RIP. Host-store `4` at the
/// RIP-relative dest so the cmp can succeed. Not `ISO-INSTALL-OK`.
pub const GUEST_UEFI_WFE_STATE4_RIP: u64 = 0x7ff0_e7e8;
pub const GUEST_UEFI_WFE_STATE4_DEST: u64 = 0x7ff1_8340;
pub const GUEST_UEFI_WFE_STATE4_VAL: u64 = 4;
pub const GUEST_UEFI_WFE_STATE4_POKE_PREFIX: &str =
    "boot: guest-UEFI firmware WFE state4 poke dest=0x";

/// Dest of `endbr64; cmp qword [rip+disp32], 4`. `None` if the bytes
/// are not that encoding. Iron `d0e44d4` `rip=0x7ff0e7e8` → `0x7ff18340`.
pub fn guest_uefi_firmware_wfe_state4_dest(rip: u64, bytes: &[u8]) -> Option<u64> {
    if bytes.len() < 12 {
        return None;
    }
    if bytes[0] != 0xF3 || bytes[1] != 0x0F || bytes[2] != 0x1E || bytes[3] != 0xFA {
        return None;
    }
    if bytes[4] != 0x48 || bytes[5] != 0x83 || bytes[6] != 0x3D || bytes[11] != 0x04 {
        return None;
    }
    let disp = i32::from_le_bytes([bytes[7], bytes[8], bytes[9], bytes[10]]);
    Some(rip.wrapping_add(12).wrapping_add(disp as i64 as u64))
}

/// Iron COM2 `9474ab6`: `cr2=0xffffffffffffffb8` is `[r14-0x48]` with
/// `r14=0` (`cmp qword [r14-0x48], 'evnt'`). `identity_signext32_gpa`
/// would treat this as hole GPA `0xffffffb8`. Not a 32-bit MMIO leftover.
pub fn guest_uefi_pf_is_null_relative(cr2: u64) -> bool {
    let s = cr2 as i64;
    s < 0 && s > -0x1000
}

/// Iron COM2 `9474ab6` after state4 poke: HV printed
/// `#PF MMIO skip — RIP left 32MiB RAM` then stopped. RIP `0x7ff0e018`
/// is DxeCore in report-RAM (same image as WaitForEvent `0x7ff0e055`).
/// `insn=49817eb865766e74` = `cmp qword [r14-0x48], 0x746e7665` (`evnt`).
/// Deliver `#PF` to the guest IDT. Do not MMIO-map. Do not skip RIP.
/// Not `ISO-INSTALL-OK`.
pub const GUEST_UEFI_WFE_EVENT_PF_CR2: u64 = 0xffff_ffff_ffff_ffb8;
pub const GUEST_UEFI_WFE_EVENT_PF_RIP: u64 = 0x7ff0_e018;
pub const GUEST_UEFI_EVENT_SIG: u32 = 0x746e_7665;
pub const GUEST_UEFI_WFE_EVENT_PF_PREFIX: &str =
    "boot: guest-UEFI firmware WFE event #PF cr2=0x";

/// `cmp qword [r14-0x48], imm32` (CoreCheckEvent signature).
pub fn guest_uefi_firmware_wfe_event_pf_insn(b: [u8; 4]) -> bool {
    b == [0x49, 0x81, 0x7e, 0xb8]
}

/// Exception bitmap bit 14 (`#PF`). Firmware inject drops this so the
/// VM-entry event reaches the guest IDT; restore it on the next non-#PF
/// exit so later MMIO / identity-map `#PF`s still hit the HV.
pub const GUEST_UEFI_EXC_BITMAP_PF: u64 = 1 << 14;

/// Exception bitmap installed at the RayNu-F → Linux hand-off (F6b, ADR-016).
///
/// INVARIANTS:
/// - `#PF` (14), `#UD` (6), `#GP` (13) are **not** intercepted: the kernel
///   owns its faults; the firmware-phase `#PF` repair path (OVMF identity
///   rebuild at `0x400000`) must never run against a kernel we launched
/// - `#DF` (8) stays intercepted so a dead kernel is dumped, not silent
///
/// VERIFICATION: L1 (host tests)
pub fn guest_uefi_raynu_f_handoff_exception_bitmap() -> u32 {
    guest_uefi_linux_exception_bitmap()
}

/// `EXIT_REASON_EXCEPTION_NMI` (0) with valid vector 14.
pub fn guest_uefi_exit_is_page_fault(basic: u32, intr: u64) -> bool {
    basic == 0 && (intr & (1u64 << 31)) != 0 && (intr & 0xff) == 14
}

/// After the one-shot firmware event `#PF` inject, OR bit 14 back.
pub fn guest_uefi_firmware_wfe_event_pf_restore_bitmap(
    event_pf_done: bool,
    exit_is_pf: bool,
    bitmap: u64,
) -> Option<u64> {
    if event_pf_done && !exit_is_pf && (bitmap & GUEST_UEFI_EXC_BITMAP_PF) == 0 {
        Some(bitmap | GUEST_UEFI_EXC_BITMAP_PF)
    } else {
        None
    }
}

/// One-shot after WFE+state4. iso=0 does not deliver. RIP must be
/// leftover report-RAM (DxeCore), not the 32 MiB identity hole.
pub fn guest_uefi_firmware_wfe_event_pf(
    product_iso: bool,
    pci_ide: bool,
    ataio: u32,
    wfe_done: bool,
    state4_done: bool,
    cr2: u64,
    rip: u64,
) -> bool {
    product_iso
        && pci_ide
        && ataio == 0
        && wfe_done
        && state4_done
        && guest_uefi_pf_is_null_relative(cr2)
        && guest_uefi_report_ram_should_map(rip)
}

/// One-shot after WFE. Dest must already be a valid report-RAM / low-RAM
/// qword. iso=0 does not poke. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_wfe_state4_poke(
    product_iso: bool,
    pci_ide: bool,
    ataio: u32,
    wfe_done: bool,
    already: bool,
    dest: u64,
) -> bool {
    product_iso
        && pci_ide
        && ataio == 0
        && wfe_done
        && !already
        && dest != 0
        && guest_uefi_firmware_zeromem_dest_ok(dest, 8)
}

/// WaitForEvent frame: `[RBP]=prev`, `[RBP+8]=caller`, `leave` →
/// `RSP=RBP+16`. Reject a smashed or null frame.
pub fn guest_uefi_waitforevent_leave(rbp: u64, prev_rbp: u64, caller: u64) -> Option<(u64, u64)> {
    if rbp < 16 || prev_rbp == 0 || caller < 0x1000 {
        None
    } else {
        Some((caller, rbp.wrapping_add(16)))
    }
}

/// Firmware BDS CpuSleep after BOTH-OK: leftover IOAPIC pin 2 is often
/// latched into LAPIC IRR while CR8/TPR blocks `take_deliverable_vector`.
/// Iron COM2 `084430f` inject `vec=0x20` only after `CR access cr=8`.
/// PIC-first needs `pic_has_deliverable`; if the 8259 is still masked,
/// ignore TPR so the IOAPIC timer IRQ can enter. Linux keeps TPR.
/// firmware HLT ignores TPR. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_hlt_ignores_tpr(linux: bool, pci_ide: bool, ataio: u32) -> bool {
    !linux && pci_ide && ataio == 0
}

/// After BOTH-OK, `skip_hlt` without inject turns CpuSleep into a busy
/// `RET` loop so the timer ISR never runs as a wait (iron COM2 `b5c3a9c`:
/// `HLT skip-after-inject` `ataio=0` `cmd=0x00` through `n≈1.8M`).
/// Inject without skip IRETed to HLT until virtual-wire AEOI (`eac424b`).
/// `ea30da1` skip AND inject `vec=0x20` livelocked the timer ISR
/// (`pci_ide=0`). Product ISO + `pci_ide` + `ataio==0` waits in HLT
/// until the first PIT. Iron COM2 `e3cbfa5` / `--run 33558261624`:
/// one-shot `0x20` printed, firmware IRET'd to `rip=0x7f0680d0`
/// (`reason=0xc` `insn=f4c3` `inj=1` `ataio=0` through n>800k). Waiting
/// after that is a deadlock (further PIT is skipped). After the first
/// wake, do not wait — skip HLT without more PIT. Nested iso=0
/// (`pci_ide` false) still skips without inject. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_hlt_wait_for_irq(
    product_iso: bool,
    n: u32,
    reason: u32,
    pci_ide: bool,
    ataio: u32,
) -> bool {
    guest_uefi_firmware_hlt_wait_for_irq_oneshot(
        product_iso,
        n,
        reason,
        pci_ide,
        ataio,
        FIRMWARE_PIT_ONESHOT.load(Ordering::Acquire),
    )
}

/// Wait only before the first firmware PIT. `pit_oneshot` is iron
/// COM2 `e3cbfa5` (one inject, then HLT hang).
pub fn guest_uefi_firmware_hlt_wait_for_irq_oneshot(
    product_iso: bool,
    _n: u32,
    reason: u32,
    pci_ide: bool,
    ataio: u32,
    pit_oneshot: bool,
) -> bool {
    product_iso
        && reason == crate::vmx::fields::EXIT_REASON_HLT
        && pci_ide
        && ataio == 0
        && !pit_oneshot
}

/// Skip CpuSleep `HLT` and set activity Active so ConnectAll continues
/// **after** PACKET (`ataio>0`): IdeBus may HLT waiting for IRQ 14.
/// Iron COM2 `b5c3a9c` skipped before ATA (`ataio=0` `cmd=0x00`) and never
/// issued IDENTIFY. `skip_hlt` without activity Active parks at RET
/// (`daf3195`). Quiet tick stays `ataio==0` (print-only). Do not skip
/// before first ATA: wait-for-IRQ + PIT. `ea30da1` skip+inject was
/// `pci_ide=0`. skip-after-inject uses pci_ready. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_hlt_skip_after_inject(
    product_iso: bool,
    n: u32,
    reason: u32,
    pci_ide: bool,
    ataio: u32,
) -> bool {
    product_iso
        && reason == crate::vmx::fields::EXIT_REASON_HLT
        && pci_ide
        && ataio > 0
        && (n > 16384 || crate::devices::ide_cdrom::product_iso_window_armed())
}

/// Firmware BDS must not take PIT `vec=0x20`. Linux after MADT still injects.
/// Iron COM2 `ea30da1` stop n=16777216 `rip=0x7f03fbe5` `pci_ide=0` `hlt=0`.
/// Per-vector filter is [`guest_uefi_firmware_skip_pit_inject`]: ATA 14
/// (`0x2E`) and virtio INTx still inject when those pins are unmasked.
/// firmware HLT skip without inject. firmware skip PIT inject.
/// do not F11 ea30da1. do not F11 e70a295. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_hlt_skip_without_inject(linux: bool) -> bool {
    !linux
}

/// Drop firmware PIT `vec=0x20` after the first wake, or after ATA starts.
/// Iron COM2 `b5c3a9c` skip-PIT from the start left BDS in CpuSleep
/// (`ataio=0`). Allow the **first** `0x20` so virtual-wire can leave HLT.
/// Iron COM2 `24c5fa6` / `--run 33555104832`: wait-for-irq woke
/// `rip=0x7f0680d0`, then stacked `vec=0x20` livelocked APIC/CR8
/// (`rip=0x7f03f641` / `0x7f03fbe5` / `0x7f0697a9`, `ataio=0` through
/// `n>2.5M`). After that one wake, drop further PIT until PACKET.
/// After `ataio>0`, keep dropping PIT (`ea30da1` was `pci_ide=0`).
/// Linux still injects 0x20. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_skip_pit_inject(linux: bool, vec: u32, ataio: u32) -> bool {
    guest_uefi_firmware_skip_pit_inject_oneshot(
        linux,
        vec,
        ataio,
        FIRMWARE_PIT_ONESHOT.load(Ordering::Acquire),
    )
}

/// Pure PIT-skip predicate. `pit_oneshot` is the first firmware `0x20`
/// already injected while `ataio==0` (iron COM2 `24c5fa6` storm).
pub fn guest_uefi_firmware_skip_pit_inject_oneshot(
    linux: bool,
    vec: u32,
    ataio: u32,
    pit_oneshot: bool,
) -> bool {
    if linux || !crate::devices::guest_irq::firmware_is_pit_vec(vec as u8) {
        return false;
    }
    if ataio > 0 {
        return guest_uefi_firmware_hlt_skip_without_inject(linux);
    }
    pit_oneshot
}

/// Latch after the first firmware PIT inject before ATA. Host tests use
/// the pure [`guest_uefi_firmware_skip_pit_inject_oneshot`] flag.
pub fn guest_uefi_firmware_note_pit_injected(linux: bool, vec: u32, ataio: u32) -> bool {
    if linux || ataio != 0 || !crate::devices::guest_irq::firmware_is_pit_vec(vec as u8) {
        return false;
    }
    FIRMWARE_PIT_ONESHOT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

/// CpuSleep is `hlt; ret` (`f4c3`). Skip 1 byte when wait-for-IRQ skip
/// must advance past HLT even if VMCS `insn_len` is 0 (firmware RIP is
/// not Linux high-half). firmware HLT skip after inject. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_hlt_skip_len(wait: bool) -> u64 {
    if wait {
        1
    } else {
        0
    }
}

/// Nested iso=0 does not take skip_after_inject. skip_hlt uses VMCS
/// insn_len; when that is 0, firmware RIP is not Linux high-half so
/// linux_hlt_skip returns 0 and CpuSleep parks at `f4c3` (CI 33437881901
/// / 33438918646 `ataio=0 packet=0`). Skip 1 so Delay re-reads 0xB008.
/// firmware HLT insn_len 0 skip. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_hlt_insn_len0_skip(linux: bool) -> u64 {
    guest_uefi_firmware_hlt_skip_len(!linux)
}

/// Hardware HLT completion: activity Active (0), not HLT (1).
/// Skip RIP while leaving activity HLT keeps the vCPU halted at `RET`
/// (no further HLT exits; only preempt). Iron COM2 `eac424b` injected on
/// 6 of 16M HLT exits — skip without Active parks the rest at `RET`.
/// firmware HLT activity active. do not F11 daf3195. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_hlt_activity_active() -> u64 {
    0
}

/// HLT-exiting spends no guest time, so the virtual APIC countdown never
/// expires during CpuSleep. Force LVT expiry (vec 0x20 if still masked).
/// firmware LAPIC timer expiry. do not F11 b26c86a. flash 2ae4544.
/// IOAPIC I/O over PIT. firmware virtual-wire GSI 14. flash 5c0f7a2.
/// product ISO fw_cfg bootorder virtio-iso scsi@3 first.
/// product ISO fw_cfg bootorder El Torito ide@ first.
/// flash 90da03d. do not F11 56f31d3.
/// flash e70a295. do not F11 90da03d.
/// firmware skip PIT inject. do not F11 e70a295.
/// flash 77f5866. firmware force IF for inject. do not F11 77f5866.
/// flash 5227ad9.
/// flash d61dc7e. do not F11 5c0f7a2.
/// flash b824789. do not F11 d61dc7e.
/// flash ea30da1. do not F11 b824789.
/// product ISO hides PIIX IDE.
/// product ISO HLT stall before n=16384. do not F11 ea30da1.
/// do not F11 56f31d3.
/// do not F11 2ae4544. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_lapic_timer_expiry(linux: bool, pci_ide: bool, ataio: u32) -> bool {
    guest_uefi_firmware_virtual_wire_pic(linux, pci_ide, ataio)
}

/// Virtual-wire unmasks IOAPIC pin 2 and `raise_pit` latches it on every
/// product-ISO HLT. Sequential peek 0..23 would always inject PIT and
/// starve ATA 14 after CpuSleep returns. Prefer I/O pins.
/// IOAPIC I/O over PIT. firmware virtual-wire GSI 14. flash 5c0f7a2.
/// product ISO fw_cfg bootorder virtio-iso scsi@3 first.
/// product ISO fw_cfg bootorder El Torito ide@ first.
/// flash 90da03d. do not F11 56f31d3.
/// flash e70a295. do not F11 90da03d.
/// flash d61dc7e. do not F11 5c0f7a2.
/// flash b824789. do not F11 d61dc7e.
/// flash ea30da1. do not F11 b824789.
/// product ISO hides PIIX IDE.
/// product ISO HLT stall before n=16384. do not F11 ea30da1.
/// do not F11 56f31d3.
/// do not F11 2ae4544. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_ioapic_io_over_pit() -> bool {
    true
}

/// Firmware BDS never ICW2/unmasks the 8259 (`pic=0`) and never unmasks
/// IOAPIC pin 2 (`gsi2=0`). Iron COM2 `beb1576`: `HLT if=1 tpr=0x0 pic=0 gsi2=0`
/// then CpuSleep `rip=0x7f0680d0` `ataio=0` through the 16_777_216 cap.
/// PIC-first and TPR-ignore cannot inject: nothing is deliverable.
/// Arm 8259 virtual-wire (IRQ 0 → vec 0x20) so `raise_pit` on HLT/preempt
/// can `take_pic_vector`. AEOI so ISR[0] does not stick: OVMF IDT[0x20]
/// EOIs LAPIC, not PIC OCW2 (`eac424b` would inject once then HLT forever).
/// Linux keeps TPR/GSI2 and programs its own PIC.
/// firmware virtual-wire PIC. firmware virtual-wire AEOI.
/// firmware virtual-wire GSI 2. firmware HLT force IF. Not `ISO-INSTALL-OK`.
/// do not F11 eac424b. iron COM2 eac424b.
pub fn guest_uefi_firmware_virtual_wire_pic(linux: bool, pci_ide: bool, ataio: u32) -> bool {
    !linux && pci_ide && ataio == 0
}

/// Iron COM2 `d61dc7e`: scsi@3 first, then ConnectAll still Started PIIX
/// IDE (`pci_ide=1`, CpuSleep `rip=0x7f0680d0` `ataio=0`, no virtio-iso
/// IN). Product ISO hides both IDE functions so IdeBus cannot Start.
/// Virtual-wire then arms on virtio-blk `00:02.0` enum, not pci_ide.
/// iso=0 still uses pci_ide. product ISO hides PIIX IDE.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_product_iso_pci_ready(pci_ide: bool, virtio_enum: bool) -> bool {
    pci_ide || (crate::devices::ide_cdrom::product_iso_window_armed() && virtio_enum)
}

/// OVMF CpuSleep is `hlt` without `sti`. Iron COM2 `eac424b`: first inject
/// `vec=0x20` then CR8 and later HLT exits never take IRQ 0 (IF dropped).
/// Set RFLAGS.IF so VM-entry inject can enter. Linux keeps guest IF.
/// firmware HLT force IF. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_hlt_force_if(
    linux: bool,
    pci_ide: bool,
    ataio: u32,
    rflags: u64,
) -> u64 {
    if guest_uefi_firmware_virtual_wire_pic(linux, pci_ide, ataio) {
        rflags | (1 << 9)
    } else {
        rflags
    }
}

/// PACKET HLT with nIEN=0 needs VM-entry ATA 14. CpuSleep is `hlt` without
/// `sti` (iron `eac424b`). [`guest_uefi_firmware_hlt_force_if`] is gated on
/// virtual-wire + `ataio==0`, so IF stays 0 after PACKET starts and
/// `77f5866` never injects `0x2E`. Force IF for firmware inject without
/// arming virtual-wire and without injecting PIT. Linux keeps guest IF.
/// `wait_for_irq` stays false. firmware force IF for inject.
/// firmware arm ATA GSI 14. do not F11 77f5866. flash 5227ad9. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_force_if_for_inject(linux: bool, rflags: u64) -> u64 {
    if !linux {
        rflags | (1 << 9)
    } else {
        rflags
    }
}

/// Unmask firmware ATA GSI 14 without arming PIT virtual-wire.
/// `wait_for_irq` stays false (no IRQ 0). Linux programs its own RTEs.
/// firmware arm ATA GSI 14. flash 489d938. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_arm_ata_gsi14(linux: bool) -> bool {
    !linux
}

/// Take ATA `0x2E` from IRR ignoring TPR whenever firmware has it latched.
/// `hlt_ignores_tpr` is false after ataio, so `take_ioapic_vector` consumes
/// pin 14 then `has_deliverable_irr` drops class `0x20` while CR8>=2
/// (iron `084430f`). Do not `take_highest_irr`: LVT `0xEF` beats `0x2E`
/// (iron `ea30da1` timer ISR). Gating on `ataio>0` left IDENTIFY `0x2E`
/// under ignore-TPR `take_highest_irr`. wait_for_irq stays false. Linux
/// keeps TPR. firmware prefer ATA IRR. flash 489d938. flash bce5bbb.
/// flash eaa580d. flash 12926eb. do not F11 eaa580d. do not F11 bce5bbb. do not F11 489d938. firmware ATA over PIC. firmware ATA IRR only. firmware take IOAPIC ATA. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_prefer_ata_irr(linux: bool, _ataio: u32) -> bool {
    !linux
}

/// Firmware: ATA `0x2E` beats PIC IRQ 0.
/// Product HLT/`PREEMPT` always `raise_pit`. OVMF that unmasks PIC IRQ 0
/// while masking IRQ 14 makes `pic_before_lapic` skip `take_ioapic_vector`;
/// `skip_pit_inject` then drops `0x20` and PACKET never sees `0x2E`.
/// After `take_ioapic` accepts pin 14, IRR holds `0x2E` but pin 14 is no
/// longer ready: the next HLT `raise_pit` would steal PIC `0x20` unless
/// latched `0x2E` also counts. Linux keeps PIC-first / GSI 2.
/// wait_for_irq stays false. firmware ATA over PIC. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_ata_over_pic(linux: bool, ata_ready: bool) -> bool {
    !linux && ata_ready
}

/// Firmware: inject ATA `0x2E` only; do not `take_highest_irr` LVT `0xEF`.
///
/// `prefer_ata` or_else took `take_highest_irr` when pin 14 was not ready
/// (`ataio==0`, `ignore_tpr`). Product HLT/`PREEMPT` `poll_timer_expiry`
/// latches LVT `0xEF`; `skip_pit` only drops `0x20`. That is iron `ea30da1`
/// timer ISR with a different vector, before IDENTIFY, so `ataio` stays 0.
/// `skip_after_inject` already returns CpuSleep. Linux still takes LVT.
/// wait_for_irq stays false. firmware ATA IRR only. flash 12926eb.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_ata_irr_only(linux: bool) -> bool {
    !linux
}

/// Firmware: `take_ioapic` pin 14 only.
///
/// `take_ioapic_vector` prefers ATA when pin 14 is ready, else virtio/UART.
/// `ata_irr_only` then skips `take_highest_irr`, so a virtio latch is never
/// injected and the cycle falls through to PIC `0x20` / skip_pit. Pin 14
/// stays pending until a later exit. Linux still takes any IOAPIC pin.
/// wait_for_irq stays false. firmware take IOAPIC ATA. flash 0bb06a2. flash 30b78a0.
/// firmware PIC ATA. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_take_ioapic_ata(linux: bool) -> bool {
    !linux
}

/// Firmware: take PIC `0x2E` when the 8259 can deliver it.
///
/// `ata_over_pic` forced `use_pic=false` whenever IOAPIC pin 14 was ready,
/// so `arm_firmware_ata_gsi14`'s PIC IRQ 14 unmask never reached
/// `take_pic_vector`. IdeBus EOIs the 8259, not the IOAPIC. wait_for_irq
/// stays false. Linux keeps PIC-first / GSI 2. firmware PIC ATA.
/// firmware PIC ATA ICW2. firmware PIC ATA AEOI. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_firmware_pic_ata(linux: bool, pic_ata: bool) -> bool {
    !linux && pic_ata
}

/// Linux programmed IOAPIC pin 2 (MADT IRQ0 ISO). Prefer that path.
/// linux GSI 2 before PIC. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_gsi2_before_pic(gsi2_armed: bool) -> bool {
    gsi2_armed
}

/// Linux PIC IRQ 0. Firmware ICW2 0x20 → 0x20. Linux x86_64
/// `IRQ0_VECTOR` is 0x30 (iron `fcac0cd` / `34145652767` eight
/// `inject vec=0x30` during NMI selftest). linux PIC IRQ0.
/// linux PIC IRQ0 vec 0x30. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_pic_irq0_vec(vec: u32) -> bool {
    vec == 0x20 || vec == 0x30
}

/// PIT is PIC IRQ 0 + MADT GSI 2, never IOAPIC pin 0 (OVMF leftover RTE).
/// PIT skips IOAPIC pin 0. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_pit_skips_ioapic_pin0() -> bool {
    true
}

/// Do not raise PIT on general Linux I/O / CPUID / MSR / EPT / PAUSE.
///
/// Iron `bc6fb70`: `APIC: ACPI MADT or MP tables are not detected` then
/// `restore host xcr0` (PIC ICW2 + PIT IRR injects vector 0x20 before IDT
/// is ready). `4b0d96a` reached `Freeing initrd` without this flood.
/// virtio MMIO / HLT / VMX preemption still raise. iso=0 does not.
/// linux I/O does not raise PIT (iron MADT stop). Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_io_raises_pit(linux: bool, product_iso: bool) -> bool {
    let _ = (linux, product_iso);
    false
}

/// OVMF CpuDeadLoop skip stays. Linux `pause` / `delay_loop` must run so
/// `msleep` and `poll_idle` are not rewritten. iso=0 firmware still skips.
/// linux preempt deadloop noskip. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_preempt_deadloop_noskip(linux: bool, product_iso: bool) -> bool {
    linux && product_iso
}

/// GPA in the 2 GiB LowMemory lie that launch does not identity-map.
///
/// INVARIANTS:
/// - Iron `fad19b2` `0x7bddd000` is true
/// - `[0, 32MiB)` and `[2GiB, …)` are false
pub fn guest_uefi_report_ram_should_map(gpa: u64) -> bool {
    crate::devices::guest_platform::is_unbacked_report_ram_gpa(gpa)
}

/// `rep insw` / string INS into reported LowMemory that is not the 32 MiB
/// identity slab. The guest never EPT-walks that GPA; the emulator writes
/// host-side. An unmapped slot used to drop the FIFO bytes (zeros → EFI
/// stub `uncompression error`). Virtqueue already lazy-maps via
/// [`guest_uefi_gpa_to_hpa`]; string I/O must do the same.
///
/// INVARIANTS:
/// - Iron `fad19b2` `0x7bddd000` is true
/// - Low 32 MiB identity is false (already backed)
pub fn guest_uefi_string_ins_needs_report_ram_map(linear: u64) -> bool {
    linear >= GUEST_UEFI_LOW_RAM_BYTES && guest_uefi_report_ram_should_map(linear)
}

/// 2 MiB-align a report-RAM GPA. Iron `fad19b2`: `0x7bddd000` → `0x7BC00000`.
pub fn guest_uefi_report_ram_gpa_2m(gpa: u64) -> u64 {
    gpa & !(GUEST_UEFI_REPORT_RAM_PAGE - 1)
}

/// Product ISO pre-maps leftover-backed report-RAM EPT at launch.
///
/// Iron `113a08a`: hush-on-bootimg + LSR pacing printed a complete PAT
/// line, then COM2 went quiet. Linux `init_mem_mapping` after
/// `pat_bp_init` walks ~2 GiB; each first touch was an EPT miss, and an
/// EPT cap stop is hushed. Not GPA=HPA identity (`89c3731`). iso=0 without a
/// latched PERC spare stays lazy. The caller passes
/// [`crate::mgmt::iso_install::product_guest_ram_armed`] (ESP ISO **or**
/// spare image); iron `250dc961` on a bare Lexar ESP showed that keying this
/// off the ISO alone leaves GRUB with the 20 MiB slab pool. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_report_ram_should_premap(product_guest_armed: bool) -> bool {
    product_guest_armed
}

/// GPA for report-RAM slot `i` covering `[32MiB, 2GiB)` in order.
///
/// INVARIANTS:
/// - Slot 0 is [`crate::devices::guest_platform::PLATFORM_RAM_BYTES`]
/// - Last valid slot is 2 MiB below
///   [`crate::devices::guest_platform::PLATFORM_REPORT_RAM_BYTES`]
/// - `iso=0` (`n==32`) only covers `[32MiB, 96MiB)`
///
/// VERIFICATION: L1 (host tests)
pub fn guest_uefi_report_ram_premap_gpa(slot: usize, n: usize) -> Option<u64> {
    if slot >= n {
        return None;
    }
    let gpa = crate::devices::guest_platform::PLATFORM_RAM_BYTES.saturating_add(
        (slot as u64).saturating_mul(GUEST_UEFI_REPORT_RAM_PAGE),
    );
    if gpa < crate::devices::guest_platform::PLATFORM_REPORT_RAM_BYTES {
        Some(gpa)
    } else {
        None
    }
}

/// Offset within a 2 MiB report-RAM leaf. Iron `32e7d46`: `0x7f8e21ca` → `0xE21CA`.
pub fn guest_uefi_report_ram_page_off(gpa: u64) -> u64 {
    gpa & (GUEST_UEFI_REPORT_RAM_PAGE - 1)
}

/// Bytes of report-RAM contiguously EPT-mapped from slot 0 upward, given
/// each slot's recorded GPA (`u64::MAX` = not mapped). RayNu-F may only
/// advertise this much as conventional memory: its exit path stops on the
/// first EPT violation, so nothing lazily-mapped is allowed in its map.
///
/// INVARIANTS:
/// - Result is a multiple of [`GUEST_UEFI_REPORT_RAM_PAGE`]
/// - Stops at the first slot whose GPA is not the pre-map GPA for its index
///
/// VERIFICATION: L1 (host tests)
pub fn guest_uefi_report_ram_premapped_contiguous_bytes(
    slot_gpa: impl Fn(usize) -> u64,
    n: usize,
) -> u64 {
    let mut bytes = 0u64;
    for i in 0..n {
        let Some(want) = guest_uefi_report_ram_premap_gpa(i, n) else {
            break;
        };
        if slot_gpa(i) != want {
            break;
        }
        bytes = bytes.saturating_add(GUEST_UEFI_REPORT_RAM_PAGE);
    }
    bytes
}
