#[allow(unused_imports)]
use super::*;

/// Skip an unhandled VM-exit when Linux is active and VMCS length is 1–15.
///
/// Iron `1a2544d`: PAT / initrd then `restore host xcr0` with no
/// `guest-UEFI stop n=` (share hushes HV `write_str`). MOV DR / GDTR /
/// other mandatory exits must not drop to E4 hold. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_unhandled_should_skip(linux: bool, insn_len: u64) -> bool {
    linux && insn_len >= 1 && insn_len <= 15
}

/// Try skip on unhandled Linux exits, including VMCS length 0 (high-half
/// fetch via [`skip_insn`] / [`guest_uefi_linux_fixed_skip_len`]).
/// Triple-fault and VM-entry failure still stop. linux MOV DR skip.
pub fn guest_uefi_linux_unhandled_try_skip(linux: bool, insn_len: u64, reason: u32) -> bool {
    if !linux {
        return false;
    }
    if reason == crate::vmx::fields::EXIT_REASON_TRIPLE_FAULT
        || reason == crate::vmx::fields::EXIT_REASON_VMENTRY_GUEST_STATE
        || reason == crate::vmx::fields::EXIT_REASON_VMENTRY_MSR_LOAD
    {
        return false;
    }
    guest_uefi_linux_unhandled_should_skip(linux, insn_len) || insn_len == 0
}

/// Hardware exceptions that push an error code (SDM 6.13).
pub fn guest_uefi_linux_exc_error_code(vec: u8) -> bool {
    matches!(vec, 8 | 10 | 11 | 12 | 14 | 17)
}

/// `#DF/#TS/#NP/#SS` must stop, not re-inject. Nested `8f62fea`: LSTAR=0
/// `syscall` → RIP=0 + user RSP → `#DF` → inject → triple fault `reason=0x2`.
/// `#DE/#AC/#XF` still inject (iron `1a2544d` must not silent-stop after initrd).
pub fn guest_uefi_linux_fatal_class_exc_stops(vec: u8) -> bool {
    matches!(vec, 8 | 10 | 11 | 12)
}

/// Syscall-path MSRs Linux `syscall_init` writes. Guest-UEFI `handle_wrmsr`
/// must `cpu::wrmsr` them (G0 `launch.rs` already does). Nested `8f62fea`:
/// silent `_ => {}` left `LSTAR=0`; first user `syscall` landed at RIP 0.
pub fn guest_uefi_wrmsr_syscall_passthrough(msr: u32) -> bool {
    matches!(
        msr,
        msr_firewall::MSR_STAR
            | msr_firewall::MSR_LSTAR
            | msr_firewall::MSR_CSTAR
            | msr_firewall::MSR_SFMASK
            | msr_firewall::MSR_KERNEL_GS_BASE
            | msr_firewall::MSR_TSC_AUX
    )
}

/// First 16 syscall-path WRMSR notes. Windows writes `KERNEL_GS_BASE` on
/// every thread switch; later notes stay off COM2.
pub const fn guest_uefi_should_log_syscall_wrmsr(seen: u32) -> bool {
    seen < 16
}

/// Linux 64-bit `cpu_entry_area` read-only IDT (`CPU_ENTRY_AREA_RO_IDT`).
/// Nested `659bb41`: `#DF` `cs=0x33` `cr2=0xfffffe00000000e0` = IDT[#PF]
/// under the PTI user CR3 after syscall MSRs were live.
pub const GUEST_UEFI_LINUX_CEA_IDT_BASE: u64 = 0xfffffe0000000000;

/// Linear address of `IDT[vec]` in the Linux CEA RO IDT page.
pub fn guest_uefi_linux_cea_idt_entry_linear(vec: u8) -> u64 {
    GUEST_UEFI_LINUX_CEA_IDT_BASE.wrapping_add(u64::from(vec) * 16)
}

/// 4-level PML4 index for a canonical linear address.
pub fn guest_uefi_pt_pml4_index(linear: u64) -> u64 {
    (linear >> 39) & 0x1ff
}

/// PTI 8K PGD pair: user CR3 is `kernel_pgd+0x1000` with PCID bit 11.
/// Nested `659bb41` `cr3=0x2e1f804` → kernel PGD GPA `0x2e1e000`.
pub fn guest_uefi_pti_kernel_pgd_gpa(user_cr3: u64) -> u64 {
    (user_cr3 & !0xfff).wrapping_sub(0x1000)
}

/// Nested `2bebea7` CEA IDT[#PF] leaf: P=1 W=0 U=0 A=1 G=1 NX=1 GPA `0x708f000`.
pub const GUEST_UEFI_LINUX_CEA_IDT_LEAF_NESTED_2BEBEA7: u64 = 0x8000_0000_0708_f121;

pub fn guest_uefi_pte_present(pte: u64) -> bool {
    (pte & 1) != 0
}

pub fn guest_uefi_pte_writable(pte: u64) -> bool {
    (pte & (1 << 1)) != 0
}

pub fn guest_uefi_pte_user(pte: u64) -> bool {
    (pte & (1 << 2)) != 0
}

pub fn guest_uefi_pte_nx(pte: u64) -> bool {
    (pte & (1u64 << 63)) != 0
}

pub fn guest_uefi_pte_gpa(pte: u64) -> u64 {
    pte & 0x000f_ffff_ffff_f000
}

/// Nested `2bebea7`: CEA IDT leaf is NX; userspace VM-exit stripped NXE
/// because `allow_nx` was high-half RIP only (RayNu-F never intercepts `#PF`,
/// so `PF_LINUX_DELIVER` stays 0). Keep NXE after Linux handoff / once held.
pub fn guest_uefi_efer_nx_should_hold(
    high_half_rip: bool,
    linux_sticky: bool,
    prev_hold: bool,
    hyperv_enabled: bool,
) -> bool {
    high_half_rip || linux_sticky || prev_hold || hyperv_enabled
}

/// EPT leaf memory type WB. Scratch/sink stay UC (`ept_leaf_large(..., 0)`).
pub const GUEST_UEFI_EPT_MT_WB: u64 = 6;
/// Iron `0bad45d`: first hole GPA that hit the shared zero sink.
pub const GUEST_UEFI_IRON_SCRATCH_CAP_GPA: u64 = 0xC0C0_0000;
/// Iron `5837243`: first hole GPA that exhausted pool=32 (read walk).
pub const GUEST_UEFI_IRON_SCRATCH_WALK_GPA: u64 = 0xC3C0_0000;
/// Iron `da2c9c4`: fetch+walk (qual bit 8) exhausted pool=32.
pub const GUEST_UEFI_IRON_SCRATCH_FETCH_WALK_GPA: u64 = 0xC3E0_0000;
/// SDM 28.2.1: bit 2 fetch + bit 7 GLA valid + bit 8 paging-structure.
pub const GUEST_UEFI_IRON_EPT_QUAL_FETCH_WALK: u64 = 0x184;
/// Iron `f93caee`: A/D RMW walk (bits 0+1+3+5+7+8 = `0x1ab`). Scratch (bit 1).
pub const GUEST_UEFI_IRON_EPT_QUAL_AD_WALK: u64 = 0x1AB;
/// Iron `f93caee`: hole RO mapped live HPET `SINK_HPA`; leftover CR2 then this RIP.
pub const GUEST_UEFI_IRON_HOLE_RO_HPET_RIP: u64 = 0x300001;
/// Iron `06b011a` / `d757a0a`: present+write `#PF` after RAM 1GiB SPLIT.
pub const GUEST_UEFI_IRON_PF_WP_CR2: u64 = 0x1D1_ABB8;
pub const GUEST_UEFI_IRON_PF_WP_RIP: u64 = 0x1DE_592;
pub const GUEST_UEFI_IRON_PF_WP_ERR: u64 = 0x3;
pub const GUEST_UEFI_IRON_PF_WP_PDE: u64 = 0x1C0_00E7;
/// Iron `54a8708`: first SPLIT4K PDE (PT `0x219000` | table flags, no PS).
pub const GUEST_UEFI_IRON_PF_WP_SPLIT_PDE: u64 = 0x219067;
/// Iron `7413554`: stack `#PF` PML4E before walk R/W (`PDPT` at `0x5000`, R/W=0).
pub const GUEST_UEFI_IRON_PF_WP_PML4E_RO: u64 = 0x5A6D;
/// Iron `7413554`: `GetApicVersion` `MOV EAX,[RCX]` at xAPIC ID (`0xFEE00020`).
pub const GUEST_UEFI_IRON_PF_XAPIC_CR2: u64 = 0xFEE0_0020;
pub const GUEST_UEFI_IRON_PF_XAPIC_ERR: u64 = 0x9;
pub const GUEST_UEFI_IRON_PF_XAPIC_PDPTE: u64 = 0xC060_0083;
pub const GUEST_UEFI_IRON_PF_XAPIC_RIP: u64 = 0x1D8_4C7;

/// Iron `54a8708`: after SPLIT4K the 4K PTE is already RW; resuming
/// `AlreadyPresent` looped to the identity cap (`n=256`). Do not resume.
pub fn guest_uefi_pf_split4k_resume_already_rw() -> bool {
    false
}
/// Iron `19b0c11`: after MMIO n=2, preemption RIP `0x27e22d5` (empty insn).
/// Hole RO was R+X so fetch executed dedicated zeros.
pub const GUEST_UEFI_IRON_HOLE_X_RIP: u64 = 0x27E_22D5;
/// Iron `19b0c11`: leftover CR2 then this RIP; identity MMIO n=4..256.
pub const GUEST_UEFI_IRON_ZERO_FILL_RIP: u64 = 0x3ED0_0001;
/// SDM 28.2.1 I/O qualification bit 4 = string, bit 5 = REP.
pub const GUEST_UEFI_IO_QUAL_STRING: u64 = 1 << 4;
pub const GUEST_UEFI_IO_QUAL_REP: u64 = 1 << 5;
/// Cap one VMEXIT of `rep insw` (IDENTIFY is 256 words; CD sector is 1024).
pub const GUEST_UEFI_IO_STRING_CAP: u64 = 4096;
/// Nested Intel `06b011a`: `rep insw` IDENTIFY from ATA data `0x1F0`.
pub const GUEST_UEFI_IO_QUAL_REP_INSW_1F0: u64 =
    (0x1F0 << 16) | GUEST_UEFI_IO_QUAL_REP | GUEST_UEFI_IO_QUAL_STRING | (1 << 3) | 1;

/// Hole PT pages persist on scratch HPA. Live HPET/IOAPIC 2 MiB stays the
/// shared sink (`0xFEC00000`). Not bulk 2–4 GiB (`73576cc` ASSERT).
pub fn guest_uefi_mmio_needs_scratch(gpa: u64) -> bool {
    let g = guest_uefi_pf_gpa32(gpa);
    if crate::devices::guest_platform::is_ecam_gpa(g) {
        return false;
    }
    crate::devices::guest_platform::is_platform_sink_gpa(g)
        && (g & !0x1F_FFFF) != crate::devices::guest_platform::HPET_SINK_PAGE
}

/// True when a virtio BAR sits in the 2 MiB UC scratch at [`GUEST_UEFI_IRON_MMIO_SCRATCH_GPA`].
///
/// Iron `df0c118`: Linux assigned `00:02.0`/`00:03.0` BAR0 to
/// `0x80001000`/`0x80000000` (PCI hole start). That 2 MiB was already a
/// present scratch leaf for firmware PT stores (`b25d75b`), so virtio MMIO
/// was RAM and `handle_virtio_bar_ept` never ran (`Freeing initrd` then
/// silent; no `stop n=`). virtio BAR trap over scratch.
/// iso=0 default BAR stays `0xFE000000` (unmapped). Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_bar_overlaps_scratch(bar: u64) -> bool {
    bar != 0 && (bar & !0x1F_FFFF) == GUEST_UEFI_IRON_MMIO_SCRATCH_GPA
}

/// 4 KiB-aligned programmed BAR that should become an EPT trap.
pub fn guest_uefi_virtio_bar_should_trap(bar: u64) -> bool {
    bar != 0
        && (bar & 0xfff) == 0
        && bar != u64::from(crate::devices::guest_virtio_blk::GUEST_VIRTIO_BAR0_SIZE_MASK)
}

/// Linux `virtio_reset` / `msleep(1)` needs PIT IRQ 0. `idle=poll` never
/// HLT; VMX preempt is the only PIT source and is starved by tight BAR EPT.
/// Raise PIT on each Linux virtio MMIO so jiffies can move. iso=0 does not.
/// virtio MMIO raises PIT. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_mmio_raises_pit(linux: bool, product_iso: bool) -> bool {
    linux && product_iso
}

/// After DRIVER_OK, virtio MMIO must not raise unpaced PIT (iron `896424f`
/// `virtblk_probe` lockup). Probe still raises. Overlay jiffies come from
/// paced resume. linux virtio MMIO PIT until DRIVER_OK. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_virtio_mmio_raises_pit(
    linux: bool,
    product_iso: bool,
    need_until_driver_ok: bool,
) -> bool {
    guest_uefi_virtio_mmio_raises_pit(linux, product_iso) && need_until_driver_ok
}

/// After both virtio functions reach DRIVER_OK, still prefer PIT once so
/// Alpine apk overlay / `sleep` keep jiffies moving while UART THRE is
/// latched. UART wins the following inject (auto-answer / printk).
/// Call on virtio MMIO, VMX preempt, HLT (until login:), and UART I/O.
/// linux PIT once after DRIVER_OK. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_prefer_pit_during_apk(need_until_driver_ok: bool) -> bool {
    if need_until_driver_ok {
        crate::devices::guest_irq::prefer_pit_hold(true);
        false
    } else {
        crate::devices::guest_irq::prefer_pit_once();
        true
    }
}

/// When Linux product-ISO should prefer/raise PIT for jiffies.
///
/// Firmware queue-arm + PHASE_LOGIN is not enough: that is true from the
/// first Linux instruction. Iron `c815ccc` / `34078335291` injected PIT
/// during APIC setup (`MADT` then I/O `reason=0x1e` `leave_to_e4`).
/// Arm only after Linux writes DEVICE_STATUS, or after both DRIVER_OK
/// while overlay apk has not reached `login:`.
/// linux PIT after virtio probe. linux PIT hold after DRIVER_OK.
/// linux PIT hold until login. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_pit_jiffies_now(
    virtio_need: bool,
    overlay_needs_pit: bool,
    probe_started: bool,
    both_driver_ok: bool,
) -> bool {
    (virtio_need && probe_started) || (overlay_needs_pit && both_driver_ok)
}

/// Hold PIT over UART while Linux is probing virtio or apk overlay
/// (`idle=poll`) after DRIVER_OK. Iron `20e8b70` / `34076175624`: PIT-once
/// consumed, UART won, last virtio `n=1345`. linux PIT hold until login.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_prefer_pit_hold(
    virtio_need: bool,
    overlay_needs_pit: bool,
    probe_started: bool,
    both_driver_ok: bool,
) -> bool {
    let need = guest_uefi_linux_pit_jiffies_now(
        virtio_need,
        overlay_needs_pit,
        probe_started,
        both_driver_ok,
    );
    crate::devices::guest_irq::prefer_pit_hold(need);
    need
}

/// Raise PIT on Linux product-ISO resume only after both DRIVER_OK
/// while overlay apk has not reached `login:`. Iron `69102aa` /
/// `34080595540` raised on every resume as soon as Linux wrote
/// DEVICE_STATUS (`vp_set_status` / `iowrite8`); IRQ0 storm then
/// `watchdog: soft lockup` in `modprobe` virtio_pci_probe, then I/O
/// `reason=0x1e` `leave_to_e4`. Virtio MMIO / HLT / preempt still
/// raise during probe. `idle=poll` never HLT after DRIVER_OK.
/// Iron UDisk `896424f`: MADT + `DRIVER_OK` lived, then the same
/// `virtblk_probe` `iowrite8` / `handle_softirqs` lockup because
/// resume still raised PIT on every VM-entry. Callers must also
/// pass [`guest_uefi_linux_pit_resume_elapsed`].
/// linux PIT raise after DRIVER_OK not probe.
/// linux PIT raise on overlay resume. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_raise_pit_on_resume(
    overlay_needs_pit: bool,
    _virtio_need: bool,
    _probe_started: bool,
    both_driver_ok: bool,
) -> bool {
    overlay_needs_pit && both_driver_ok
}

/// ~1 ms at 2 GHz. Overlay `idle=poll` still needs periodic PIT
/// (iron `20e8b70` / `n=1345`); every-exit is a nested-IRQ livelock
/// (iron `896424f` `virtblk_probe`). linux PIT resume min tsc.
/// Not `ISO-INSTALL-OK`.
pub const LINUX_PIT_RESUME_MIN_TSC: u64 = 2_000_000;

/// True when `min_delta` host TSC ticks have passed since `last`.
/// `last == 0` is due (first overlay resume injects once).
/// linux PIT resume paced. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_pit_resume_elapsed(now: u64, last: u64, min_delta: u64) -> bool {
    last == 0 || now.wrapping_sub(last) >= min_delta
}

/// Policy [`guest_uefi_linux_raise_pit_on_resume`] and TSC cadence.
/// linux PIT resume paced. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_raise_pit_on_resume_due(
    overlay_needs_pit: bool,
    both_driver_ok: bool,
    tsc_now: u64,
    tsc_last: u64,
    min_delta: u64,
) -> bool {
    guest_uefi_linux_raise_pit_on_resume(overlay_needs_pit, false, false, both_driver_ok)
        && guest_uefi_linux_pit_resume_elapsed(tsc_now, tsc_last, min_delta)
}

/// HLT after DRIVER_OK still prefers PIT while overlay apk has not
/// reached getty `login:`. Iron `63c7e05` mounted media (jiffies via
/// virtio MMIO) then froze at `Installing packages` `n=1345` because
/// cpuidle HLT kept UART first. linux HLT PIT during apk.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_hlt_prefer_pit_during_apk(
    linux: bool,
    product_iso: bool,
    need_until_driver_ok: bool,
    overlay_needs_pit: bool,
) -> bool {
    linux && product_iso && !need_until_driver_ok && overlay_needs_pit
}

/// UART LSR/`IN` after DRIVER_OK must re-arm PIT-once: printk polls
/// LSR in a tight I/O loop that resets the VMX preempt timer.
/// linux UART PIT during apk. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_uart_prefer_pit_during_apk(
    uart: bool,
    need_until_driver_ok: bool,
    overlay_needs_pit: bool,
) -> bool {
    uart && !need_until_driver_ok && overlay_needs_pit
}

/// HLT after `login:` keeps UART ahead of PIT so auto-answer is not starved.
/// Overlay apk still prefers PIT (see [`guest_uefi_linux_hlt_prefer_pit_during_apk`]).
/// linux HLT UART after DRIVER_OK. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_hlt_uart_after_driver_ok(
    linux: bool,
    product_iso: bool,
    need_until_driver_ok: bool,
    overlay_needs_pit: bool,
) -> bool {
    linux && product_iso && !need_until_driver_ok && !overlay_needs_pit
}

/// After the first 32 virtio MMIO hits, heartbeat every 64 so iron SOL
/// still shows apk overlay I/O. virtio MMIO heartbeat 64.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_mmio_heartbeat(n: u32) -> bool {
    n < 32 || n % 64 == 0
}

/// Stop virtio MMIO COM2 lines once Linux has been handed the VMCS and the
/// probe log is long enough. Later lines share the SOL FIFO with Subiquity.
/// `5f24b74e` left the language screen under `HTTP keep-alive`.
pub fn guest_uefi_installer_console_quiet(handoff: bool, mmio_n: u32) -> bool {
    handoff && mmio_n >= 8192
}

/// Queue notify (`0x300`) and the ISR ack (`0x100`) are the virtio hot path.
/// After the probe window they share COM2 with the guest login. Iron
/// `8f69297c` was still printing `off=0x300 n=5828` at `raynusrv2 login:`.
/// virtio MMIO notify quiet.
pub fn guest_uefi_virtio_mmio_notify_quiet(handoff: bool, n: u32, off: u16) -> bool {
    handoff && n >= 1024 && (off == 0x100 || off == 0x300)
}

/// After usbdelay, print every ISR ACK and queue notify so apk overlay
/// I/O is not hidden in the 64-hit gap. Iron `34968f7` / `34224368343`
/// last printed `n=1345` disk ISR after ISO notify `n=1281`; silent hits
/// hid whether ISO ISR was ACKed. virtio MMIO heartbeat kick.
/// Not `ISO-INSTALL-OK`.
///
/// `kick_due` rate-limits the overlay kick lines
/// ([`guest_uefi_virtio_mmio_kick_line_due`]): iron `916af96` printed one
/// ~60-byte line per apk virtio hit and filled the shared TX ring
/// (`ring=2048`), evicting the guest's own console text. The every-64
/// heartbeat is never throttled. virtio MMIO kick throttle.
pub fn guest_uefi_virtio_mmio_heartbeat_kick(
    n: u32,
    off: u16,
    overlay: bool,
    kick_due: bool,
) -> bool {
    guest_uefi_virtio_mmio_heartbeat(n)
        || (overlay && kick_due && (off == 0x100 || off == 0x300))
}

/// Minimum TSC gap between two overlay kick lines (~250 ms at 2 GHz).
pub const VIRTIO_MMIO_KICK_LINE_MIN_TSC: u64 = 500_000_000;

/// One overlay kick line per [`VIRTIO_MMIO_KICK_LINE_MIN_TSC`]; the first
/// one (`last == 0`) is always due. virtio MMIO kick throttle.
pub fn guest_uefi_virtio_mmio_kick_line_due(now: u64, last: u64, min: u64) -> bool {
    last == 0 || now.wrapping_sub(last) >= min
}

/// Clamp the preemption timer to the UART pacing period only while Linux
/// earlycon share is on, the product ISO window is armed and the shared
/// guest TX ring holds bytes. iso=0 / firmware never pace.
/// guest UART line-rate pace. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_uart_pace_wanted(share: bool, product_iso: bool, ring_len: usize) -> bool {
    share && product_iso && ring_len > 0
}

/// Preemption-timer ticks for [`UART_PACE_US`] at `tsc_hz` with rate shift
/// `shift` (IA32_VMX_MISC bits 4:0). Never 0.
pub fn guest_uefi_uart_pace_ticks(tsc_hz: u64, shift: u32) -> u32 {
    let hz = if tsc_hz == 0 { UART_PACE_TSC_HZ_FALLBACK } else { tsc_hz };
    let tsc = hz.saturating_mul(UART_PACE_US) / 1_000_000;
    let ticks = tsc >> shift.min(31);
    ticks.clamp(1, u64::from(u32::MAX)) as u32
}

/// Value to arm on resume and whether that arming is a pacing clamp.
///
/// `due` is the TSC at which the nominal HPET/PIT preemption tick is owed
/// (set at the last un-paced resume). Paced exits fire early and must not
/// step HPET or raise PIT; when the nominal tick is closer than one pacing
/// period the remaining time is armed instead and that exit is a real tick.
/// guest UART line-rate pace.
pub fn guest_uefi_preempt_arm(
    reload: u32,
    pace: bool,
    pace_ticks: u32,
    now: u64,
    due: u64,
    shift: u32,
) -> (u32, bool) {
    if !pace || reload == 0 {
        return (reload, false);
    }
    let remaining = if due > now {
        ((due - now) >> shift.min(31)).min(u64::from(reload)) as u32
    } else {
        0
    };
    if remaining > pace_ticks {
        (pace_ticks, true)
    } else {
        (remaining.max(1), false)
    }
}

/// Wall-clock deadline of the next nominal PIT/HPET preemption tick.
///
/// The VMX preemption timer counts only in guest mode and was re-armed to
/// the full reload on every un-paced resume, so any exit stream closer
/// than one reload (~64 ms at shift 7) starved `raise_pit` for as long as
/// it lasted: jiffies stopped while the guest kept exiting. Keep the
/// deadline across resumes; start a new one only when there is none or
/// the old one has passed (the tick was delivered or is overdue).
/// M8.9 PIT wall deadline. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_preempt_nominal_due(prev_due: u64, now: u64, reload: u32, shift: u32) -> u64 {
    if prev_due == 0 || now >= prev_due {
        now.wrapping_add(u64::from(reload) << shift.min(31))
    } else {
        prev_due
    }
}

/// Preemption value for an un-paced resume: the remainder to `due`, never
/// more than `reload`, never zero. M8.9 PIT wall deadline.
pub fn guest_uefi_preempt_unpaced_value(reload: u32, now: u64, due: u64, shift: u32) -> u32 {
    if reload == 0 {
        return 0;
    }
    let remaining = if due > now {
        ((due - now) >> shift.min(31)).min(u64::from(reload)) as u32
    } else {
        0
    };
    remaining.max(1)
}

/// Clamp a preemption count down to a local-APIC deadline (ADR-025).
///
/// `wake_pace` is the one-tick exit after a halted vCPU's timer came due.
/// That exit is paced so the nominal PIT deadline stays where it was.
/// A deadline that is already sooner than `current` is the same kind of
/// exit. Firmware and a guest with no armed timer leave `current` alone.
pub fn guest_uefi_lapic_preempt_clamp(
    current: u32,
    paced: bool,
    now: u64,
    deadline: Option<u64>,
    shift: u32,
    wake_pace: bool,
    linux_live: bool,
) -> (u32, bool) {
    if wake_pace {
        return (1, true);
    }
    if !linux_live || current == 0 {
        return (current, paced);
    }
    let clamped =
        crate::devices::lapic_virt::clamp_preempt_to_deadline(current, now, deadline, shift);
    if clamped < current {
        (clamped, true)
    } else {
        (current, paced)
    }
}

/// M8.9 post-TX trace stage. 0 = no guest TX yet, 1 = TX seen (t0 line
/// printed), 2 = 2 s line printed, 3 = 10 s line printed. Returns the
/// stage whose line is due now, or `None`.
pub fn guest_uefi_net_trace_due(stage: u8, first_tx_tsc: u64, now: u64, tsc_hz: u64) -> Option<u8> {
    if stage == 0 || stage >= 3 || first_tx_tsc == 0 {
        return None;
    }
    let hz = if tsc_hz == 0 { UART_PACE_TSC_HZ_FALLBACK } else { tsc_hz };
    let elapsed_ms = now.wrapping_sub(first_tx_tsc) / (hz / 1000).max(1);
    match stage {
        1 if elapsed_ms >= 2_000 => Some(2),
        2 if elapsed_ms >= 10_000 => Some(3),
        _ => None,
    }
}

/// M8.9 post-TX trace: the first guest frame of this launch starts the
/// trace (`tx_seen` is the frame count when the guest was launched).
pub fn guest_uefi_net_trace_begins(stage: u8, tx_done: u32, tx_seen: u32) -> bool {
    stage == 0 && tx_done > tx_seen
}

/// Entry info to re-queue when a VM exit interrupted delivery of an event
/// we injected (SDM 27.2.4 IDT-vectoring information, 26.5.1.2).
///
/// INVARIANTS:
/// - `None` when bit 31 (valid) is clear
/// - `None` for anything but type 0 (external interrupt): exceptions and
///   NMIs during delivery are the reflect paths' business
/// - `Some(valid | vector)` otherwise, with no error code and type 0
///
/// Iron `0dcc1cea`: `take11=1 inj=2` but the guest never ran the IRQ 11
/// handler (virtio-net ISR unread, slave ISR still 0x08 at +10 s). Without
/// this the vector was INTA'd out of the 8259 and then lost on the first
/// EPT / #PF exit that landed during its delivery.
pub fn guest_uefi_idt_vectoring_reinject(idtv: u32) -> Option<u32> {
    if idtv & (1 << 31) == 0 {
        return None;
    }
    if (idtv >> 8) & 0x7 != 0 {
        return None;
    }
    // External interrupts are packed only by the Proven Core helper.
    crate::sched::interrupt::prepare_external_inject(idtv & 0xFF).ok()
}

/// Linux `clocksource=tsc` still uses the LAPIC timer for `jiffies` /
/// `msleep`. Tight virtio BAR EPT resets the VMX preemption timer, so
/// `poll_timer_expiry` on HLT/preempt never runs. Poll on each Linux
/// product-ISO virtio MMIO. iso=0 does not.
/// virtio MMIO polls lapic. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_mmio_polls_lapic(linux: bool, product_iso: bool) -> bool {
    linux && product_iso
}

/// Installed-disk Linux sits in `poll_idle` (`pause` then `sub $1,%eax`).
/// That loop never HLTs, and the product-ISO window is not armed, so the
/// old preempt/HLT gate never called `poll_timer_expiry`. `timeout` and
/// TCP retransmit timers never fired. Iron `cbaf2a99` stop
/// `rip=0xffffffff98f1c5e8` (same `0x11c5e8` as `272c6db6`).
/// Poll the LAPIC timer on those exits once Linux is up.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_idle_polls_lapic(linux: bool, preempt_or_hlt: bool) -> bool {
    linux && preempt_or_hlt
}

/// VM-entry injects PIC IRQ 0 before leftover IOAPIC→LAPIC **unless**
/// Linux has programmed MADT GSI 2 (ACPI timer). PIC-first while GSI 2 is
/// armed injects vector 0x20 into an IOAPIC IDT. linux PIC before LAPIC.
/// linux GSI 2 before PIC. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_pic_before_lapic(pic_ready: bool, gsi2_armed: bool) -> bool {
    pic_ready && !gsi2_armed
}

/// Firmware virtual-wire leftover GSI 2 must not steal Linux PIC virtio.
/// Iron `c61942b` / `34135448354`: `DRIVER_OK` + `linux PIT resume paced`,
/// `APIC: ACPI MADT or MP tables are not detected`, **no** `linux PIC IRQ0`,
/// apk overlay froze at virtio `n=1345`. `gsi2_armed` leftover is ignored
/// until Linux writes pin 2. linux PIC before leftover GSI 2.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_pic_before_leftover_gsi2(
    pic_ready: bool,
    leftover_gsi2: bool,
    linux_wrote_gsi2: bool,
) -> bool {
    let _ = leftover_gsi2;
    guest_uefi_linux_pic_before_lapic(pic_ready, linux_wrote_gsi2)
}

/// Overlay apk (`idle=poll`) must re-raise virtio INTx while ISR is still 1.
/// Iron `0a9b552` / `34141401594`: leftover GSI 2 was a no-op (RayNu-F never
/// armed pin 2); apk froze at virtio `n=1345` after a shared IRQ 11 ISR read
/// dropped the sibling. linux virtio INTx reassert. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_reassert_virtio_intx(
    overlay_needs_pit: bool,
    both_driver_ok: bool,
    isr_latched: bool,
) -> bool {
    overlay_needs_pit && both_driver_ok && isr_latched
}

/// Linux / firmware 8259 slave ICW2 + IRQ 11. linux virtio PIC 11.
///
/// Firmware/OVMF ICW2 0x28 → 0x2b. Linux x86_64 `IRQ0_VECTOR` is 0x30 so
/// slave ICW2 is 0x38 → IRQ 11 is 0x3b. Iron `fcac0cd` / `34145652767`:
/// eight `inject vec=0x30` during NMI selftest (PIC IRQ0), then
/// `linux virtio INTx reassert`, then apk freeze `n=1345` with **no**
/// `linux virtio PIC 11` because this predicate only matched 0x2b.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_virtio_pic_vec(vec: u32) -> bool {
    let irq = u32::from(crate::devices::guest_irq::VIRTIO_PIC_IRQ) - 8;
    vec == 0x28 + irq || vec == 0x38 + irq
}

/// Firmware BDS keeps PIC-first when leftover IOAPIC pin 2 is unmasked
/// **unless** we armed virtual-wire GSI 2 (iron `eac424b`: PIC inject hits
/// an APIC-mode IDT that writes CR8 and returns to CpuSleep). Linux after
/// MADT still uses [`guest_uefi_linux_pic_before_lapic`] so GSI 2 wins.
/// firmware PIC before GSI 2. firmware virtual-wire GSI 2. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_pic_before_lapic(pic_ready: bool, gsi2_armed: bool, linux: bool) -> bool {
    if linux {
        guest_uefi_linux_pic_before_lapic(pic_ready, gsi2_armed)
    } else if crate::devices::guest_irq::firmware_virtual_wire_armed() && gsi2_armed {
        false
    } else {
        pic_ready
    }
}

/// Iron `9cdf496c`: `sleep 1` returned, then `net tx=1` left IRQ 11
/// level-asserted. Every inject took the PIC line, the LAPIC timer stayed
/// pending, and `timeout 3` never printed `exit:`.
/// Iron `4ed6522c` cleared `use_pic` and still took the highest IRR bit
/// (virtio or a self-IPI). The LVT vector has to be the one injected.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_timer_before_virtio_pic(linux: bool, timer_pending: bool) -> bool {
    linux && timer_pending
}

/// HLT `CpuSleep` after BOTH-OK with no ATA I/O floods SOL (resume cap
/// 16_777_216; tick every 4096). Keep a sparse beat so the stall is still
/// visible. Print-only: leftover `cpu_flush` stays on the tick cadence
/// (nested `9ce65ae` ATAPI-OK missing after quiet skipped `cpu_flush`).
/// HLT stall quiet tick print-only. iso=0 keeps `n > 16384` (past Delay /
/// PCI enum). Product ISO hides PIIX IDE, so virtio enum and virtio-iso
/// CpuSleep happen at `n << 16384`; waiting for that floor parks `HLT; RET`
/// without inject. product ISO HLT stall before n=16384. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_hlt_stall_quiet_tick(n: u32, reason: u32, pci_ide: bool, ataio: u32) -> bool {
    reason == crate::vmx::fields::EXIT_REASON_HLT
        && pci_ide
        && ataio == 0
        && (n > 16384 || crate::devices::ide_cdrom::product_iso_window_armed())
}

/// CpuSleep is `hlt; ret` (`f4c3`). `[RSP]` is the caller.
/// Iron COM2 `27eda8c` hid slot-0 (CDROM-OK via PIIX) and still hung
/// `rip=0x7f0680d0` `ataio=0`. BAR conflict is closed. print HLT retaddr.
/// Iron COM2 `2d4ab51` `ret=0x7ff0e055` (DxeCore-range; AcpiTimer at
/// `0x7ff635d2`, not PciBus `0x7f01`) still `ataio=0`. firmware ConIn CR.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_cpusleep_retaddr(slot: u64, long_mode: bool) -> u64 {
    if long_mode {
        slot
    } else {
        slot & 0xffff_ffff
    }
}
