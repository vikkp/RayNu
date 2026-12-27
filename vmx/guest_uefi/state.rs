#[allow(unused_imports)]
use super::*;

pub(super) static LAUNCH_ENTERED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static MARKER_PRINTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static LAST_EXIT_REASON: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static LAST_GUEST_RIP: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static LAST_LINEAR: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static LAST_GUEST_PHYS: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static LAST_INSN_ERROR: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static FWCFG_OVERLAY_PENDING: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static FWCFG_OVERLAY_GPA: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static FWCFG_OVERLAY_N: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// Single-vCPU guest-UEFI overlay slot. Firmware is halted in VMX; only
/// [`save_fwcfg_identity_overlay`] / [`restore_fwcfg_identity_overlay`]
/// touch this buffer. fw_cfg identity overlay.
#[cfg(target_os = "uefi")]
pub(super) static FWCFG_OVERLAY_SAVED: PerGuestCell<[u8; GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_CAP as usize]> = per_guest_cell!([0; GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_CAP as usize]);
/// Decoded MMIO instruction length for this vCPU's exit. Another vCPU
/// of the same slot must not clear it while this vCPU has dropped
/// `GuestLock`. Zeroed for every vCPU at relaunch.
pub(super) static MMIO_INSN_LEN: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(0));
pub(super) static EXIT_COUNT: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static NON_TF_EXITS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static ALIVE_PRINTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static PAST_SEC_PRINTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static LEFT_SEC: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static PCI_CONFIG_SEEN: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static COM_BYTES: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static COM_BANNER: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static UART_LCR_COM1: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(0));
pub(super) static UART_LCR_COM2: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(0));
pub(super) static CONTINUE_GUEST: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static DXE_PRINTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static BOTH_PRINTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static ATAPI_PRINTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static ELTORITO_PRINTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static ELTORITO_CATALOG_PRINTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static ELTORITO_BOOTIMG_PRINTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static POST_CD_NON_IO: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static ELTORITO_COM_MATCH: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(0));
#[cfg(target_os = "uefi")]
pub(super) static GPA0_SPLIT_PRINTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static PDPT0_SPLIT_PRINTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static DXE_AT_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static ATAPI_AT_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static EPT_PML4: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// Contiguous above-4 GiB RAM slab for this slot. Zero when the guest is 2 GiB.
pub static ABOVE4G_HPA: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub static ABOVE4G_BYTES: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// Allocated slab size. Kept when a later map fails and `ABOVE4G_BYTES` returns to 0.
pub static ABOVE4G_ALLOC_BYTES: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub static ABOVE4G_PD_POOL: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// Configured guest RAM. Default is the lived 2 GiB map.
pub static GUEST_RAM_BYTES: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0x8000_0000));
pub(super) static SINK_HPA: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static HOLE_ZERO_HPA: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static MMIO_SCRATCH_HPA: PerGuest<[AtomicU64; GUEST_UEFI_MMIO_SCRATCH_SLOTS]> = per_guest!([const { AtomicU64::new(0) }; GUEST_UEFI_MMIO_SCRATCH_SLOTS]);
pub(super) static MMIO_SCRATCH_GPA: PerGuest<[AtomicU64; GUEST_UEFI_MMIO_SCRATCH_SLOTS]> = per_guest!([const { AtomicU64::new(u64::MAX) }; GUEST_UEFI_MMIO_SCRATCH_SLOTS]);
pub(super) static REPORT_RAM_HPA: PerGuest<[AtomicU64; REPORT_RAM_ARRAY]> = per_guest!([const { AtomicU64::new(0) }; REPORT_RAM_ARRAY]);
pub(super) static REPORT_RAM_GPA: PerGuest<[AtomicU64; REPORT_RAM_ARRAY]> = per_guest!([const { AtomicU64::new(u64::MAX) }; REPORT_RAM_ARRAY]);
pub(super) static REPORT_RAM_MAPS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static CPU_FLUSH_PATCHED: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static CPU_FLUSH_SKIP_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static LIVE_UC_PT_PAINTED: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static LIVE_GPA0_SPLIT: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static LIVE_VGA_PT_PAINTED: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static SINK_MAPS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static PCI_DID_TRACE: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static PCI_HT_TRACE: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static PCI_BAR_TRACE: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static HLT_SKIPS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static HLT_STALL_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static SKIP_AFTER_INJECT_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static WAIT_FOR_IRQ_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static SKIP_AFTER_ONESHOT_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static FIRMWARE_PIT_ONESHOT: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static FIRMWARE_CONIN_CR: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static FIRMWARE_WFE_RETURN: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static FIRMWARE_WFE_STATE4: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static FIRMWARE_WFE_EVENT_PF: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static FIRMWARE_ZEROMEM_EPT: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static INJECT_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) const ATOMIC_U32_ZERO: AtomicU32 = AtomicU32::new(0);
/// Why [`try_inject_guest_irq`] returned without a VM-entry inject.
/// 0 exception pending · 1 product window not armed · 2 nothing pending ·
/// 3 IF=0 / interrupt shadow (window armed) · 4 take returned none ·
/// 5 firmware skip-PIT · 6 `prepare_external_inject` failed.
/// M8.9 post-TX trace.
pub(super) static INJECT_SKIP: PerGuest<[AtomicU32; 7]> = per_guest!([ATOMIC_U32_ZERO; 7]);
pub(super) const INJECT_SKIP_EXC: usize = 0;
pub(super) const INJECT_SKIP_UNARMED: usize = 1;
pub(super) const INJECT_SKIP_IDLE: usize = 2;
pub(super) const INJECT_SKIP_WINDOW: usize = 3;
pub(super) const INJECT_SKIP_NONE: usize = 4;
pub(super) const INJECT_SKIP_PIT: usize = 5;
pub(super) const INJECT_SKIP_PREP: usize = 6;
/// Linux-phase exits by kind (RayNu-F exits are counted separately in
/// `RAYNU_F_EXITS`). 0 preempt tick · 1 preempt paced · 2 I/O · 3 EPT ·
/// 4 external interrupt · 5 interrupt window · 6 HLT · 7 other.
/// M8.9 post-TX trace.
pub(super) static LINUX_EXIT_KIND: PerGuest<[AtomicU32; 8]> = per_guest!([ATOMIC_U32_ZERO; 8]);
/// M8.9 post-TX trace: stage (see [`guest_uefi_net_trace_due`]), TSC of
/// the first guest frame, and the counter baseline captured at that time
/// so each line prints deltas since the TX.
pub(super) static NET_TRACE_STAGE: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static NET_TRACE_TX_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// `TX_DONE_N` at the last guest launch; the net counters are not reset
/// per Start, so a frame is "first" when the count moves past this.
pub(super) static NET_TRACE_TX_SEEN: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static NET_TRACE_BASE: PerGuest<[AtomicU32; NET_TRACE_N]> = per_guest!([ATOMIC_U32_ZERO; NET_TRACE_N]);
pub(super) const NET_TRACE_N: usize = 25;
/// VM exits that interrupted event delivery (`IDT_VECTORING_INFO` valid)
/// in the Linux phase, how many of those external-interrupt events were
/// re-queued for the next VM entry, and the re-queued entry info itself
/// (0 = none). Iron `0dcc1cea`: IRQ 11 was INTA'd (`take11=1 inj=2`) but
/// the guest never read the virtio-net ISR nor EOI'd the slave, so the
/// injected vector never ran. An exit during delivery is the one way VMX
/// drops an injected event unless the VMM re-injects it (SDM 27.2.4 /
/// 26.5.1.2); the old exit path never read the field.
pub(super) static IDTV_SEEN: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static REINJECT_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static REINJECT_INFO: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(0));
pub(super) static SPIN_JMP_SKIPS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static LAST_PREEMPT_RIP: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(u64::MAX));
pub(super) static PREEMPT_SAME_RIP: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(0));
pub(super) static CR_ACCESSES: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static PCI_BDF_SEEN0: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static PCI_BDF_SEEN1: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static PCI_BDF_SEEN2: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static PCI_BDF_SEEN3: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static LAST_IO_PORT: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static LAST_CF8: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// Last CF8 with CONFIG_ADDRESS enable (bit 31). Iron COM2 `61991be`
/// HLT `cf8=0x0` (deselect). Need the last live BDF before that write.
pub(super) static LAST_CF8_EN: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// Last enabled CF8 that selected IDE `00:00.1` / `00:01.1`.
/// Iron COM2 `5de9e1c` `cf8en=0x80004008` is i440FX host `00:08.0+08`.
pub(super) static LAST_CF8_IDE: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// CpuSleep `[RSP]` return address. Iron COM2 `6c4bfde` ConIn CR still
/// `ret=0x7ff0e055` `ataio=0`. print HLT callsite.
pub(super) static LAST_HLT_RET: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static LAST_HLT_CALL: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static RAM_HPA: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// Exclusive 4 MiB guest-private OVMF copy (`alias_gpa=0xFFC00000`).
pub(super) static FLASH_HPA: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static FLASH_LEN: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static RAM_REMAP_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static RAM_REMAP_TRIES: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static HPET_TICKS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static LAST_HPET_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static PREEMPT_RELOAD: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// IA32_VMX_MISC bits 4:0 read at launch (preemption timer = TSC >> shift).
pub(super) static PREEMPT_SHIFT: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(PREEMPT_SHIFT_DEFAULT));
/// TSC at which the nominal (HPET/PIT) preemption tick is owed while the
/// timer is clamped for UART pacing. 0 = not tracking.
pub(super) static PREEMPT_NOMINAL_DUE_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// The last resume armed a UART pacing clamp, not the nominal reload.
pub(super) static PREEMPT_UART_PACED: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
/// Halt woke because the local-APIC deadline passed. The next entry is
/// one paced preemption tick so the vector injects immediately (ADR-025).
pub(super) static LAPIC_WAKE_PACE: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
/// This VM exit is a UART pacing tick (drain + inject only; no HPET step,
/// no PIT raise, no exit-count bump). Cleared at resume.
pub(super) static UART_PACE_EXIT: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
/// The exit being handled is a nominal (HPET/PIT) preemption tick, not a
/// pacing or scheduling one. The next arm starts a new nominal period.
pub(super) static PREEMPT_TICK_TAKEN: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
/// The last arm clamped the timer for the guest scheduler (ADR-022). The
/// first arm after the guest has the CPU to itself again puts back the
/// value the VMCS held.
pub(super) static PREEMPT_SHARED_ARMED: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
/// Pacing ticks taken since reset (stall heartbeat `pace=`).
pub(super) static UART_PACE_EXITS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static UART_PACE_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static IO_UNHANDLED_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// RayNu-F service calls seen (ADR-016). First few are logged.
pub(super) static RAYNU_F_CALLS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// One-shot `RAYNU-V-RAYNU-F-CONOUT-OK` on the first live guest OutputString.
pub(super) static RAYNU_F_CONOUT_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// F2b: the private VMCS is running the RayNu-F test app (not OVMF). Routes
/// `guest_uefi_vmexit` to the small RayNu-F fast path.
pub(super) static RAYNU_F_MODE: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));

/// True after RayNu-F VMLAUNCH. Diskprime / GPT staging run before this.
pub fn raynu_f_running() -> bool {
    RAYNU_F_MODE.load(Ordering::Acquire)
}

/// True after RayNu-F `ExitBootServices` on the current slot. The flag is
/// the OS handoff for both Linux and Windows. Firmware (`RAYNU_F_MODE`)
/// is still a separate bit.
pub fn raynu_f_os_handoff() -> bool {
    RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire)
}

/// Set for the whole firmware phase of one slot, including the work before
/// `RAYNU_F_MODE` is stored. Any slot in that phase suppresses the stall pulse.
pub(super) static FIRMWARE_PHASE: [AtomicBool; crate::guest::slot::MAX_GUESTS] =
    [const { AtomicBool::new(false) }; crate::guest::slot::MAX_GUESTS];

pub fn note_firmware_phase(slot: usize, on: bool) {
    if slot < crate::guest::slot::MAX_GUESTS {
        FIRMWARE_PHASE[slot].store(on, Ordering::Release);
    }
}

pub fn any_firmware_phase() -> bool {
    (0..crate::guest::slot::MAX_GUESTS).any(|s| {
        FIRMWARE_PHASE[s].load(Ordering::Acquire) || RAYNU_F_MODE.of(s).load(Ordering::Acquire)
    })
}

/// True while `slot` is still in RayNu-F / firmware, before Linux owns exits.
pub fn slot_in_firmware_phase(slot: usize) -> bool {
    slot < crate::guest::slot::MAX_GUESTS
        && (FIRMWARE_PHASE[slot].load(Ordering::Acquire)
            || RAYNU_F_MODE.of(slot).load(Ordering::Acquire))
}
/// F2b one-shot: the RayNu-F launch has been attempted on this boot.
pub(super) static RAYNU_F_RAN: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// F2b exit counter (cap guards a runaway guest).
pub(super) static RAYNU_F_EXITS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// F2b/F5/F7: secondary exit-count cap. Iron `975f8fc` (run `34474850361`)
/// proved a count is not a time bound: GRUB's menu loop on the installed
/// disk polls `ReadKeyStroke` **and** the serial terminal's LSR with no idle
/// (`run_menu` → `grub_getkey_noblock`, no `grub_cpu_idle`), so on an R640
/// that is ~2 exits per µs and the old `1_048_576` cap fired
/// (`stop exit-cap exits=1048577 svc=492778`) before the 2 s GRUB timeout
/// elapsed — nested KVM exits are 10–50× slower, so the same loop never
/// reached the cap there. The wall clock is the bound now
/// ([`RAYNU_F_WALL_CAP_S`]); this count only guards a u32 wrap.
pub const RAYNU_F_EXIT_CAP: u32 = 1 << 30;
/// RayNu-F wall cap: seconds of firmware phase (launch → `ExitBootServices`)
/// before `raynu_f_stop("wall-cap")`. Alpine's menu is 2 s. Ubuntu's is 30 s.
/// Iron `90f64bcf` painted GNU GRUB 2.14 and was still counting (`22s`) when
/// `wall_ms=180007` stopped the guest (`blk_rd=17`, kernel not read). 600 s
/// covers that countdown plus `vmlinuz` and the initrd. Still bounded: a
/// runaway loader cannot sit on the host longer than this.
pub const RAYNU_F_WALL_CAP_S: u64 = 600;
/// Exits between wall-cap checks (`rdtsc` on the RayNu-F hot path only every
/// 4096 exits).
pub const RAYNU_F_WALL_CHECK_MASK: u32 = 0xFFF;
/// TSC at the RayNu-F launch/relaunch (wall cap base; `raynu_f_stop` prints
/// the elapsed ms).
pub(super) static RAYNU_F_LAUNCH_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// F2b: entry RIP of the launched app (decodes the HLT path on stop).
pub(super) static RAYNU_F_ENTRY: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// F3 one-shot markers.
pub(super) static RAYNU_F_TIMER_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static RAYNU_F_MEM_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One line when Ubuntu's loader asks for pool type 0 and receives memory.
pub(super) static RAYNU_F_POOL0_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One line when `SetVariable` stores a Mok variable.
pub(super) static RAYNU_F_SETVAR_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One line when shim's `File.Open` of `grubx64.efi` succeeds.
pub(super) static RAYNU_F_GRUB_OPEN_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One line when that open's path is published on GRUB's LoadedImage.
pub(super) static RAYNU_F_GRUB_PREFIX_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One line when the first `BlockIo` read completes (`blk_rd` leaves zero).
pub(super) static RAYNU_F_BLKRD_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One line when the stub's initrd `LocateDevicePath` returns.
pub(super) static RAYNU_F_INITRD_DP_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// How many initrd LoadFile entries have been logged (size query, then the copy).
pub(super) static RAYNU_F_INITRD_LF_LOGS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// One line for the first failed disk `ReadBlocks` (initrd extent).
pub(super) static RAYNU_F_BLKFAIL_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One line when GRUB's PIT channel-2 calibration wait completes.
pub(super) static RAYNU_F_PIT2_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One line when StartImage appends `console=ttyS0` for the library CD.
pub(super) static RAYNU_F_SERIAL_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One line when the library `grub.cfg` read view gains `console=ttyS0`.
pub(super) static RAYNU_F_GRUBCFG_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One line when that view is skipped because the file does not fit.
pub(super) static RAYNU_F_GRUBCFG_SKIP_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One line when a library-CD `ReadBlocks` grows the ISO9660 menu file.
pub(super) static RAYNU_F_CD_LINUX_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One line when that menu file does not fit in its last sector.
pub(super) static RAYNU_F_CD_LINUX_SKIP_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static RAYNU_F_EBS_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static RAYNU_F_BLOCKIO_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static RAYNU_F_FS_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static RAYNU_F_START_IMAGE_LOGGED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// Non-success service returns logged so far (bounded).
pub(super) static RAYNU_F_SVC_ERRS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// `EFI_BUFFER_TOO_SMALL` logs after the opening sequence (capped at 4).
pub(super) static RAYNU_F_SMALL_ERRS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// First `BlockIo.ReadBlocks` / `DiskIo.ReadDisk` calls logged per guest.
pub(super) static RAYNU_F_BLK_TRACE: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// First `File.Open` calls logged per guest.
pub(super) static RAYNU_F_FILE_TRACE: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// First `LoadImage` calls logged per guest.
pub(super) static RAYNU_F_LOAD_IMAGE_LOGS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// CPUID exits taken on the RayNu-F path (first 8 are logged).
pub(super) static RAYNU_F_CPUID_LOGGED: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// F6b: `ExitBootServices` on RayNu-F handed the VMCS to the Linux exit path.
pub(super) static RAYNU_F_LINUX_HANDOFF: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// F7: staged `\EFI\BOOT\BOOTX64.EFI` came from the install-disk GPT ESP.
pub(super) static RAYNU_F_STAGED_FROM_DISK: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// F7: Linux asked for a reset (CF9/KBC); consumed by relaunch or TF.
pub(super) static RAYNU_F_RESET_PENDING: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// F7: resets taken this QEMU session. Cap [`RAYNU_F_RESET_MAX`].
pub(super) static RAYNU_F_RESET_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// Sticky EFER.NXE after Linux was allowed NX this boot. Nested `2bebea7`:
/// RayNu-F never intercepts `#PF`, so `PF_LINUX_DELIVER` stays 0 and a
/// userspace RIP would otherwise strip NXE on the next VM-exit.
pub(super) static LINUX_EFER_NX_HOLD: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// `StartImage` caller context for `Exit`: guest RSP at the `out` (points at
/// the caller's return address) and the MS x64 callee-saved GPRs.
pub(super) struct RaynuFStartCtx {
    pub(super) rsp: AtomicU64,
    pub(super) rbx: AtomicU64,
    pub(super) rbp: AtomicU64,
    pub(super) rsi: AtomicU64,
    pub(super) rdi: AtomicU64,
    pub(super) r12: AtomicU64,
    pub(super) r13: AtomicU64,
    pub(super) r14: AtomicU64,
    pub(super) r15: AtomicU64,
}
pub(super) static RAYNU_F_START_CTX: PerGuest<RaynuFStartCtx> = per_guest!(RaynuFStartCtx {
    rsp: AtomicU64::new(0),
    rbx: AtomicU64::new(0),
    rbp: AtomicU64::new(0),
    rsi: AtomicU64::new(0),
    rdi: AtomicU64::new(0),
    r12: AtomicU64::new(0),
    r13: AtomicU64::new(0),
    r14: AtomicU64::new(0),
    r15: AtomicU64::new(0),
});
pub(super) static RAYNU_F_CLOCK_WARNED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One byte of host serial RX buffered for `ConIn` (`0x100` = none).
pub(super) static RAYNU_F_PENDING_RX: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0x100));
/// RayNu-F firmware state (pool, events, TPL). Single BSP-owned instance;
/// touched only from the guest-firmware VM-exit path while the guest is
/// halted, so no lock is needed (same discipline as the SAVED_* GPR slots).
#[cfg(target_os = "uefi")]
pub(super) static RAYNU_F_STATE: PerGuestCell<crate::raynu_f::FirmwareState> = per_guest_cell!(crate::raynu_f::FirmwareState::new());
/// Const-evaluated pristine [`crate::raynu_f::FirmwareState`] (`.rdata`).
/// F7 resets `RAYNU_F_STATE` by `copy_nonoverlapping` from here.
///
/// Iron `59ac070` / `34425781629`: `RAYNU_F_STATE = FirmwareState::new()`
/// compiled to an **81,024-byte stack frame** in `raynu_f_reset_relaunch`
/// (`__rust_probestack` then `memcpy` of the 79,704-byte `PagePool`), on a
/// 16 KiB host stack whose next-lower frame was the private VMCS — the
/// overflow rewrote the VMCS revision dword and `VMPTRLD` failed
/// (`launch failed: VMCLEAR/VMPTRLD`). A `.rdata` template is a plain
/// `memcpy` with no stack temporary. RayNu-F F7 template reset.
#[cfg(target_os = "uefi")]
pub(super) static RAYNU_F_STATE_TEMPLATE: crate::raynu_f::FirmwareState = crate::raynu_f::FirmwareState::new();
#[cfg(target_os = "uefi")]
pub(super) static IO_STRING_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static KBC_WR_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static SYSCALL_WRMSR_LOG_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// First post-EBS Windows access to the i8042. Stop then Start logs again.
pub(super) static B13D12_HIT_KBC: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static B13D12_KBC_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D13_NVME_MMIO_MISS_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D16_E1000E_MMIO_MISS_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_TOT: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_CR8: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_CR_OTH: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_MSR: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_IO: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_EPT_APIC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_EPT_E1000E: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_EPT_NVME: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_EPT_OTH: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_PRE: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_HLT: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_EXT: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_WIN: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_OTH: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_LAST_MSR: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_LAST_EPT_GPA: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_LAST_IO_PORT: PerGuest<core::sync::atomic::AtomicU16> =
    per_guest!(core::sync::atomic::AtomicU16::new(0));
/// HPA of this slot's MSR bitmap after Windows FS/GS passthrough was armed.
pub(super) static B13D19_MSR_BITMAP_HPA: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// Per-guest 4 KiB xAPIC PT that covers GPA `0xFEE0_0000`.
pub(super) static XAPIC_PT_HPA: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// Per-guest 4 KiB APIC-access page (the slot's `lapic` frame). Never shared.
pub(super) static APIC_ACCESS_HPA: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// `admit_hpa` of [`APIC_ACCESS_HPA`] has succeeded for this slot.
pub(super) static APIC_ACCESS_ADMITTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_LAST_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_NET_TX: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_NET_TSO: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_NET_HELD: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_NET_RX: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_NET_RDROP: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static B13D18_XRAY_NET_IRQ: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static XSETBV_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static USER_CPUID_VENDOR_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static UD_XSAVE_RETRY: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static UD2_SKIPS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static ASSERT_DEADLOOP_DUMP: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static PF_FIXUPS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static PF_LINUX_DELIVER: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static PF_LINUX_CR2: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_EXC_INJECT: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_CPUID: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_HV_SCAN_BUMP: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_DELAY_LOOP_SKIP: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static UART_HPET_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_VIRTIO_DRIVER_OK_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static LINUX_PIT_DURING_APK_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_PIT_HOLD_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_PIT_PACED_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_PIT_RESUME_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static LAST_VIRTIO_MMIO_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static LAST_VIRTIO_MMIO_HIT: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static VIRTIO_STALL_DUMPED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static VIRTIO_STALL_PIT_HOLD_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static VIRTIO_STALL_PIT_HOLD_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// TSC at the apk empty-ring dump (virtio stall probe schedule base).
#[cfg(target_os = "uefi")]
pub(super) static VIRTIO_STALL_DUMP_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// Next [`guest_uefi_virtio_stall_probe`] step after the dump.
#[cfg(target_os = "uefi")]
pub(super) static VIRTIO_STALL_PROBE_STEP: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(0));
/// Last `n=` printed by the stall heartbeat (frozen-n cap).
#[cfg(target_os = "uefi")]
pub(super) static VIRTIO_STALL_FROZEN_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static VIRTIO_STALL_FROZEN_HITS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_PIC_LEFTOVER_GSI2_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_VIRTIO_REASSERT_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_VIRTIO_PIC_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_PIC_IRQ0_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_GSI2_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_LEAF4: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_SKIP2: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_UNHANDLED_SKIP: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static LINUX_INVLPG_MISS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static SEC_IDENTITY_REBUILT: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(target_os = "uefi")]
pub(super) static MSR_SEEN: PerGuest<[AtomicU32; 24]> = per_guest!([const { AtomicU32::new(0xFFFF_FFFF) }; 24]);
#[cfg(target_os = "uefi")]
pub(super) static MSR_SEEN_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static WRMSR_SEEN: PerGuest<[AtomicU32; 16]> = per_guest!([const { AtomicU32::new(0xFFFF_FFFF) }; 16]);
#[cfg(target_os = "uefi")]
pub(super) static WRMSR_SEEN_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static LAST_GUEST_MSR: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// B13-D6: first eight unique Hyper-V WRMSRs after Windows EBS.
pub(super) static B13D6_HV_WRMSR: PerGuest<[AtomicU32; 8]> =
    per_guest!([const { AtomicU32::new(0xFFFF_FFFF) }; 8]);
pub(super) static B13D6_HV_WRMSR_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static B13D6_HIT_STIMER: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static B13D6_HIT_ECAM: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static B13D6_HIT_HPET: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static B13D6_HIT_XAPIC: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static B13D6_HIT_IOAPIC: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static B13D6_HIT_NVME: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static B13D6_HIT_E1000E: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static B13D6_HIT_AP: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static LAST_POST_EBS_RT_ID: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static LAST_POST_EBS_RT_STATUS: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static B13D7_RT_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static B13D7_PIO: PerGuest<[AtomicU32; 12]> =
    per_guest!([const { AtomicU32::new(0xFFFF_FFFF) }; 12]);
pub(super) static B13D7_PIO_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static B13D7_RDMSR: PerGuest<[AtomicU32; 12]> =
    per_guest!([const { AtomicU32::new(0xFFFF_FFFF) }; 12]);
pub(super) static B13D7_RDMSR_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static B13D7_WRMSR: PerGuest<[AtomicU32; 12]> =
    per_guest!([const { AtomicU32::new(0xFFFF_FFFF) }; 12]);
pub(super) static B13D7_WRMSR_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static B13D7_HVCALL: PerGuest<[AtomicU32; 8]> =
    per_guest!([const { AtomicU32::new(0xFFFF_FFFF) }; 8]);
pub(super) static B13D7_HVCALL_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// B13-D8: last six Windows post-EBS CMOS / HPET / IOAPIC accesses.
pub(super) static B13D8_CMOS: PerGuest<[AtomicU32; 6]> =
    per_guest!([const { AtomicU32::new(0) }; 6]);
pub(super) static B13D8_CMOS_I: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static B13D8_HPET_OFF: PerGuest<[AtomicU32; 6]> =
    per_guest!([const { AtomicU32::new(0) }; 6]);
pub(super) static B13D8_HPET_VAL: PerGuest<[AtomicU64; 6]> =
    per_guest!([const { AtomicU64::new(0) }; 6]);
pub(super) static B13D8_HPET_I: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static B13D8_IOAPIC: PerGuest<[AtomicU32; 6]> =
    per_guest!([const { AtomicU32::new(0) }; 6]);
pub(super) static B13D8_IOAPIC_VAL: PerGuest<[AtomicU32; 6]> =
    per_guest!([const { AtomicU32::new(0) }; 6]);
pub(super) static B13D8_IOAPIC_I: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// B13-D9: first Windows post-EBS RTC IRQ 8 raise.
pub(super) static B13D9_HIT_RTC_IRQ: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// B13-D10: per-vCPU last post-EBS exit image. Linux hot path does not write these.
pub(super) static VCPU_LAST_RIP: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(0));
pub(super) static VCPU_LAST_RSP: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(0));
pub(super) static VCPU_LAST_RFLAGS: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(0));
pub(super) static VCPU_LAST_CR3: PerVcpu<AtomicU64> = per_vcpu!(AtomicU64::new(0));
pub(super) static VCPU_LAST_REASON: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(0));
pub(super) static VCPU_EXITS: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(0));
pub(super) static VCPU_HLTS: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(0));
pub(super) static VCPU_INJECTS: PerVcpu<AtomicU32> = per_vcpu!(AtomicU32::new(0));
/// B13-D10: last eight Windows post-EBS injects `(vcpu, vec)`.
pub(super) const B13D10_INJ_RING: usize = 8;
pub(super) static B13D10_INJ_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static B13D10_INJ_VCPU: PerGuest<[AtomicU32; B13D10_INJ_RING]> =
    per_guest!([const { AtomicU32::new(0) }; B13D10_INJ_RING]);
pub(super) static B13D10_INJ_VEC: PerGuest<[AtomicU32; B13D10_INJ_RING]> =
    per_guest!([const { AtomicU32::new(0) }; B13D10_INJ_RING]);

/// Clear B13-D10 counters for every vCPU of the current slot.
pub(super) fn b13d10_reset() {
    let s = slot::current();
    for v in 0..slot::MAX_VCPUS {
        b13d10_reset_vcpu_at(s, v);
    }
    B13D10_INJ_N.store(0, Ordering::Release);
    for i in 0..B13D10_INJ_RING {
        B13D10_INJ_VCPU[i].store(0, Ordering::Release);
        B13D10_INJ_VEC[i].store(0, Ordering::Release);
    }
    crate::devices::lapic_virt::reset_ipi_ring();
}

/// Clear one vCPU's B13-D10 counters. Used at AP start.
pub(super) fn b13d10_reset_vcpu(v: usize) {
    b13d10_reset_vcpu_at(slot::current(), v);
}

fn b13d10_reset_vcpu_at(s: usize, v: usize) {
    if v >= slot::MAX_VCPUS {
        return;
    }
    VCPU_LAST_RIP.at(s, v).store(0, Ordering::Release);
    VCPU_LAST_RSP.at(s, v).store(0, Ordering::Release);
    VCPU_LAST_RFLAGS.at(s, v).store(0, Ordering::Release);
    VCPU_LAST_CR3.at(s, v).store(0, Ordering::Release);
    VCPU_LAST_REASON.at(s, v).store(0, Ordering::Release);
    VCPU_EXITS.at(s, v).store(0, Ordering::Release);
    VCPU_HLTS.at(s, v).store(0, Ordering::Release);
    VCPU_INJECTS.at(s, v).store(0, Ordering::Release);
}

/// Record one post-EBS Windows VMEXIT for the current vCPU.
pub(super) fn b13d10_note_exit(rip: u64, rsp: u64, rflags: u64, cr3: u64, reason: u32, hlt: bool) {
    VCPU_LAST_RIP.store(rip, Ordering::Release);
    VCPU_LAST_RSP.store(rsp, Ordering::Release);
    VCPU_LAST_RFLAGS.store(rflags, Ordering::Release);
    VCPU_LAST_CR3.store(cr3, Ordering::Release);
    VCPU_LAST_REASON.store(reason, Ordering::Release);
    VCPU_EXITS.fetch_add(1, Ordering::AcqRel);
    if hlt {
        VCPU_HLTS.fetch_add(1, Ordering::AcqRel);
    }
}

/// Record one post-EBS Windows inject.
pub(super) fn b13d10_note_inject(vcpu: usize, vec: u8) {
    let s = slot::current();
    if vcpu < slot::MAX_VCPUS {
        VCPU_INJECTS.at(s, vcpu).fetch_add(1, Ordering::AcqRel);
    }
    let i = (B13D10_INJ_N.fetch_add(1, Ordering::AcqRel) as usize) % B13D10_INJ_RING;
    B13D10_INJ_VCPU[i].store(vcpu as u32, Ordering::Release);
    B13D10_INJ_VEC[i].store(u32::from(vec), Ordering::Release);
}

/// Oldest-to-newest inject ring and the live count.
pub(super) fn b13d10_inject_snap() -> ([(u8, u8); B13D10_INJ_RING], u32) {
    let n = B13D10_INJ_N.load(Ordering::Acquire);
    let mut out = [(0u8, 0u8); B13D10_INJ_RING];
    let (start, count) = if n <= B13D10_INJ_RING as u32 {
        (0usize, n as usize)
    } else {
        ((n as usize) % B13D10_INJ_RING, B13D10_INJ_RING)
    };
    for k in 0..count {
        let i = (start + k) % B13D10_INJ_RING;
        out[k] = (
            B13D10_INJ_VCPU[i].load(Ordering::Acquire) as u8,
            B13D10_INJ_VEC[i].load(Ordering::Acquire) as u8,
        );
    }
    (out, n)
}
#[cfg(target_os = "uefi")]
pub(super) static LAST_EFER: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(target_os = "uefi")]
pub(super) static CPUID_SEEN: PerGuest<[AtomicU64; 16]> = per_guest!([const { AtomicU64::new(u64::MAX) }; 16]);
#[cfg(target_os = "uefi")]
pub(super) static CPUID_SEEN_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static DBG_LEN: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static DBG_LINES: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
#[cfg(target_os = "uefi")]
pub(super) static DBG_BUF: PerGuest<[AtomicU8; 80]> = per_guest!([const { AtomicU8::new(0) }; 80]);

/// GPRs then XMMs for one vCPU. `gpr[0..15]` is RAX, RBX, RCX, RDX, RSI,
/// RDI, RBP, R8–R15. `gpr[15]` is the pre-lock TSC pad. 384 bytes, 16-aligned.
#[cfg(target_os = "uefi")]
#[repr(C, align(16))]
pub(super) struct ExitFrame {
    pub gpr: [u64; 16],
    pub xmm: [u8; 256],
}

#[cfg(target_os = "uefi")]
impl ExitFrame {
    pub(super) const fn zero() -> Self {
        Self {
            gpr: [0; 16],
            xmm: [0; 256],
        }
    }
}

#[cfg(target_os = "uefi")]
const _: () = assert!(core::mem::size_of::<ExitFrame>() == 384);

/// Per-vCPU exit image. The monitor is held while a handler reads or writes it.
#[cfg(target_os = "uefi")]
pub(super) static EXIT_FRAME: PerVcpuCell<ExitFrame> = per_vcpu_cell!(ExitFrame::zero());

#[cfg(target_os = "uefi")]
#[inline(always)]
pub(super) fn exit_frame_ptr() -> *mut ExitFrame {
    EXIT_FRAME.p()
}

/// Word `i` of the current vCPU's frame. `i` is masked to 0..15.
#[cfg(target_os = "uefi")]
#[inline(always)]
pub(super) fn fgpr(i: usize) -> &'static mut u64 {
    // SAFETY: the monitor is held. The cell is this vCPU's exit frame.
    // KANI-TARGET: per-vCPU GPR word (outside Proven Core).
    unsafe { &mut (*EXIT_FRAME.p()).gpr[i & 15] }
}

/// XMM0–15 image of the current vCPU. 16-byte aligned with [`ExitFrame`].
#[cfg(target_os = "uefi")]
#[inline(always)]
pub(super) fn xmm_image() -> &'static mut [u8; 256] {
    // SAFETY: as [`fgpr`]. The image stays 16-byte aligned.
    // KANI-TARGET: per-vCPU XMM image (outside Proven Core).
    unsafe { &mut (*EXIT_FRAME.p()).xmm }
}


pub(super) static SAVED_VMCS: PerVcpuCell<u64> = per_vcpu_cell!(0);
/// GDT and TSS pages handed to an AP's `setup_guest_uefi_vmcs`.
/// `install_host_tss` ignores them once the host TSS is installed.
pub(super) static AP_SCRATCH: PerGuestCell<[u64; 2]> = per_guest_cell!([0; 2]);
/// 0 off, 1 waiting for SIPI, 2 running (ADR-023).
pub(super) static AP_STATE: PerVcpu<AtomicU8> = per_vcpu!(AtomicU8::new(0));
/// The next entry of this vCPU is VMLAUNCH, not VMRESUME.
pub(super) static AP_NEEDS_LAUNCH: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
/// First-exit and long-mode breadcrumbs, once per AP start.
pub(super) static AP_SAW_EXIT: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
pub(super) static AP_SAW_LONG: PerVcpu<AtomicBool> = per_vcpu!(AtomicBool::new(false));
/// Host stack pages for the guest-UEFI VM-exit path (`HOST_RSP` points at
/// the top). Every exit re-enters at the top, so only the deepest single
/// exit matters. Was 4 (16 KiB); iron `59ac070` / `34425781629` F7 relaunch
/// needed ~81 KiB (`FirmwareState::new()` stack temporary) and overflowed
/// into the private VMCS one frame below. 32 pages leaves headroom above
/// the largest release frame (~74 KiB) even if such a temporary returns.
/// guest-UEFI host stack pages.
/// 1 MiB. Core 0's VMCS names this stack as `HOST_RSP`. A vCPU homed on
/// another core gets that core's stack when it is loaded (ADR-024). Each
/// exit starts at the top of the stack it entered on.
pub const GUEST_UEFI_HOST_STACK_PAGES: u64 = 256;
/// One canary page below the host stack. Filled with
/// [`GUEST_UEFI_HOST_STACK_GUARD_BYTE`]; checked before F7 `VMCLEAR`.
/// guest-UEFI host stack guard.
/// 1 MiB of canary between the usable stack and the private VMCS. A
/// smash has to cross this before it can zero the VMCS revision.
pub const GUEST_UEFI_HOST_STACK_GUARD_PAGES: u64 = 256;
pub const GUEST_UEFI_HOST_STACK_GUARD_BYTE: u8 = 0x5A;
/// Physical base of the guard page (0 = not armed).
pub(super) static HOST_STACK_GUARD: AtomicU64 = AtomicU64::new(0);
/// `HOST_RSP` of the first guest's VMCS. A slot built later names the same
/// stack (ADR-022): one guest is in VMX non-root at a time.
pub(super) static HOST_RSP_SHARED: AtomicU64 = AtomicU64::new(0);
/// 4 KiB table pages of a slot built after boot: `[next, end)` inside one
/// 2 MiB chunk of leftover DRAM. Zero for slot 0 (its tables come from the
/// frame allocator).
pub(super) static SLOT_POOL_NEXT: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
pub(super) static SLOT_POOL_END: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// A build of this slot took DRAM and then failed. The bump has no free,
/// so the slot is not built again on this boot.
pub(super) static SLOT_BUILD_FAILED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static mut E4_ALLOC: *mut FrameAllocator = core::ptr::null_mut();
pub(super) static mut E4_LIFE: *mut crate::vmx::lifecycle::VmxLifecycle = core::ptr::null_mut();
pub(super) static mut E4_RSP: u64 = 0;
pub(super) static mut E4_RESUME: u64 = 0;
#[cfg(target_os = "uefi")]
pub(super) static HOST_XCR0_SAVED: AtomicU64 = AtomicU64::new(1);
#[cfg(target_os = "uefi")]
pub(super) static HOST_OSXSAVE_SAVED: AtomicU32 = AtomicU32::new(0);
#[cfg(target_os = "uefi")]
pub(super) static HOST_XSAVE_CAPTURED: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "uefi")]
pub(super) static HOST_XSAVE_RESTORED: AtomicBool = AtomicBool::new(false);

/// True after a real VMLAUNCH entered the guest (HOST_RIP reached).
pub fn guest_uefi_vmlaunch_entered() -> bool {
    LAUNCH_ENTERED.load(Ordering::Acquire)
}

/// Last recorded basic exit reason (0 if none).
pub fn last_exit_reason() -> u32 {
    LAST_EXIT_REASON.load(Ordering::Acquire)
}

/// QEMU/OVMF 4 MiB pflash base (`OVMF.fd` VARS at `0xFFC00000`, CODE on top).
pub const GUEST_UEFI_FLASH_BASE: u64 = 0xFFC0_0000;
/// Full flash window. Nested VT-x `1991a27` EPT-faulted at `gpa=0xffc00000`
/// because a CODE-only image was top-aligned at `0xFFC84000` (VARS gap).
pub const GUEST_UEFI_FLASH_WINDOW: u64 = 4 * 1024 * 1024;

/// Map any 1–4 MiB retained image into a 4 MiB window at [`GUEST_UEFI_FLASH_BASE`].
/// Pad is leading erased flash (`0xFF`); [`stamp_empty_ovmf_vars`] writes a
/// VARS `_FVH` when the pad is Debian 4M sized. Reset vector stays at `0xFFFF_FFF0`.
pub fn flash_window_gpa_and_pad(image_len: u64) -> Option<(u64, u64)> {
    const MIN: u64 = MIN_REAL_OVMF_BYTES as u64;
    if image_len < MIN || image_len > GUEST_UEFI_FLASH_WINDOW {
        return None;
    }
    Some((GUEST_UEFI_FLASH_BASE, GUEST_UEFI_FLASH_WINDOW - image_len))
}

/// Debian/QEMU 4M VARS firmware-volume size (`OVMF_VARS_4M.fd`).
pub const OVMF_VARS_FV_BYTES: usize = 0x84000;

/// Empty NV storage prefix: `EFI_FIRMWARE_VOLUME_HEADER` + authenticated
/// `VARIABLE_STORE_HEADER`. Byte-identical to the first 0x64 bytes of
/// Debian `OVMF_VARS_4M.fd`. Remainder of the FV is erased NOR (`0xFF`).
///
/// FileSystemGuid is `EFI_SYSTEM_NV_DATA_FV_GUID`. Store signature is
/// `gEfiAuthenticatedVariableGuid`. Format `0x5A` / State `0xFE` (healthy).
pub const OVMF_VARS_EMPTY_PREFIX: [u8; 0x64] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x8d, 0x2b, 0xf1, 0xff, 0x96, 0x76, 0x8b, 0x4c, 0xa9, 0x85, 0x27, 0x47, 0x07, 0x5b, 0x4f, 0x50,
    0x00, 0x40, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x5f, 0x46, 0x56, 0x48, 0xff, 0xfe, 0x04, 0x00,
    0x48, 0x00, 0xaf, 0xb8, 0x00, 0x00, 0x00, 0x02, 0x84, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x78, 0x2c, 0xf3, 0xaa, 0x7b, 0x94, 0x9a, 0x43,
    0xa1, 0x80, 0x2e, 0x14, 0x4e, 0xc3, 0x77, 0x92, 0xb8, 0xff, 0x03, 0x00, 0x5a, 0xfe, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00,
];

/// Stamp an empty VARS firmware volume into a CODE-only 4 MiB pad.
///
/// INVARIANTS:
/// - Writes only when `pad.len() == OVMF_VARS_FV_BYTES` (Debian 4M CODE-only)
/// - Prefix is `_FVH` + empty authenticated variable store
/// - Does not touch CODE (caller copies CODE after this)
/// - Does not fake PCI enum
///
/// VERIFICATION: L1 (host tests)
pub fn stamp_empty_ovmf_vars(pad: &mut [u8]) -> bool {
    if pad.len() != OVMF_VARS_FV_BYTES {
        return false;
    }
    let n = OVMF_VARS_EMPTY_PREFIX.len();
    pad[..n].copy_from_slice(&OVMF_VARS_EMPTY_PREFIX);
    true
}

/// Live alias window for a retained 1–4 MiB image: `4 GiB - len`.
///
/// Stage 15 [`crate::vmx::launch::firmware_alias_gpa`] stays 4 MiB-only
/// (bookkeeping contract). This helper is the real retain path.
pub fn live_firmware_alias_gpa(bytes_len: u64) -> Option<u64> {
    const MIN: u64 = MIN_REAL_OVMF_BYTES as u64;
    const MAX: u64 = 4 * 1024 * 1024;
    if bytes_len < MIN || bytes_len > MAX || (bytes_len & 0xfff) != 0 {
        return None;
    }
    let gpa = GUEST_UEFI_FIRMWARE_TOP_GPA - bytes_len;
    if alias_ept_covers_reset(gpa, bytes_len) {
        Some(gpa)
    } else {
        None
    }
}

/// xAPIC 2 MiB window is a live 4 KiB page (version 0x50014), not sink zeros.
/// Iron `ad78f12`: CPUID uniprocessor still ASSERT `ret=0x6e8946` after
/// seven `RDMSR 0x1B` — GetApicVersion() of a zero sink.
pub fn guest_uefi_xapic_is_not_sink() -> bool {
    crate::devices::guest_platform::is_xapic_2m_gpa(0xFEE0_0000)
        && !crate::devices::guest_platform::is_platform_sink_gpa(0xFEE0_0000)
        && crate::devices::lapic_virt::XAPIC_VERSION == 0x0005_0014
}

/// Iron `cc7d78a`: PCI-hole GPA is a 2 MiB sink, not a stop. Flash and xAPIC stay real.
pub fn guest_uefi_pci_hole_is_sink() -> bool {
    crate::devices::guest_platform::is_platform_sink_gpa(GUEST_UEFI_IRON_EPT_PCI_HOLE_GPA)
        && crate::devices::guest_platform::is_platform_sink_gpa(0xC000_0000)
        && crate::devices::guest_platform::is_platform_sink_gpa(0x8000_0000)
        && !crate::devices::guest_platform::is_platform_sink_gpa(0xFFC0_0000)
        && !crate::devices::guest_platform::is_platform_sink_gpa(0xFEE0_0000)
}

/// IA32_MTRRCAP: VCNT=32 (MtrrLib max), FIX, WC. Never passthrough the host.
/// Iron `10cb881`: VCNT=8 power-on still ASSERT `callerrip=0x1d25193`
/// `mtrrdef=0xc06` `mtrr0=0x80000000` (firmware UC at 2 GiB). Combined
/// power-on (`E=0`, no hole) with VCNT=32 so WorkingRangeCount can fit.
/// Iron `aee545f`: VCNT=32 + pre-enabled 1 GiB UC hole then skip `#UD` `0x109d`.
pub const GUEST_UEFI_MTRR_VCNT: u64 = 32;
pub const GUEST_UEFI_MTRRCAP: u64 = GUEST_UEFI_MTRR_VCNT | (1 << 8) | (1 << 10);
/// SDM reset: E=0, FE=0, default type UC.
pub const GUEST_UEFI_MTRR_DEF_DEFAULT: u64 = 0;
/// Eight packed UC types (Intel MTRR type 0). VGA hole FIX override.
pub const GUEST_UEFI_MTRR_UC_PACKED: u64 = 0;
/// Eight packed WB types (Intel MTRR type 6). Firmware WRMSR, not reset.
pub const GUEST_UEFI_MTRR_WB_PACKED: u64 = 0x0606_0606_0606_0606;
/// 32 variable pairs (`0x200`–`0x23F`).
pub const GUEST_UEFI_MTRR_VAR_MSRS: usize = 64;
/// SDM Vol. 3 Table 11-11: IA32_PAT RESET (PA0=WB, PA1=WT, PA2=UC-, PA3=UC).
/// Iron `44c56db`: VMCLEAR left `GUEST_IA32_PAT=0`; Xeon VM-entry LOAD_PAT
/// then PA0=UC vs MTRR WB and CpuDxe ASSERTs `callerrip=0x1d25193`.
pub const IA32_PAT_RESET: u64 = 0x0007_0406_0007_0406;

/// F7: GDT limit with null + 64-bit code + data + 16-byte TSS descriptor.
pub const RAYNU_F_GDT_LIMIT: u64 = 0x27;
/// F7: TR selector — TSS descriptor at GDT offset 0x18.
pub const RAYNU_F_TR_SELECTOR: u64 = 0x18;
/// F7: 64-bit TSS body lives at `stack_top + this`.
pub const RAYNU_F_TSS_OFF: u64 = 0x40;
/// F7: TSS limit (104-byte 64-bit TSS).
pub const RAYNU_F_TSS_LIMIT: u32 = 0x67;
/// F7: VMCS TR access rights — busy 32/64-bit TSS (type 11).
pub const RAYNU_F_TR_AR: u64 = 0x008B;
/// F7: at most one guest reset per QEMU session.
pub const RAYNU_F_RESET_MAX: u32 = 1;

/// F7: 16-byte IA-32e TSS descriptor (P=1, DPL=0, type=11 busy). Host-tested.
pub fn raynu_f_tss64_desc(base: u64, limit: u32) -> [u8; 16] {
    let mut d = [0u8; 16];
    d[0] = limit as u8;
    d[1] = (limit >> 8) as u8;
    d[2] = base as u8;
    d[3] = (base >> 8) as u8;
    d[4] = (base >> 16) as u8;
    d[5] = 0x8B;
    d[6] = ((limit >> 16) & 0x0F) as u8;
    d[7] = (base >> 24) as u8;
    d[8] = (base >> 32) as u8;
    d[9] = (base >> 40) as u8;
    d[10] = (base >> 48) as u8;
    d[11] = (base >> 56) as u8;
    d
}

/// PAT memory type at `pa_index` 0..7 (3 bits each, 8-bit stride).
pub fn ia32_pat_memory_type(pat: u64, pa_index: u32) -> u64 {
    (pat >> (pa_index.saturating_mul(8))) & 0x7
}

/// Historical pre-enabled UC hole (`aee545f`). Not programmed at reset.
pub const GUEST_UEFI_MTRR_PCI_UC_BASE: u64 = 0xC000_0000;
/// 36-bit physmask for that 1 GiB region plus Valid (bit 11).
pub const GUEST_UEFI_MTRR_PCI_UC_MASK: u64 = 0xF_C000_0800;

pub(super) static GUEST_MTRR_DEF: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(GUEST_UEFI_MTRR_DEF_DEFAULT));
pub(super) static GUEST_MTRR_VAR: PerGuest<[AtomicU64; GUEST_UEFI_MTRR_VAR_MSRS]> = per_guest!([const { AtomicU64::new(0) }; GUEST_UEFI_MTRR_VAR_MSRS]);
pub(super) static GUEST_MTRR_FIXED: PerGuest<[AtomicU64; 11]> = per_guest!([const { AtomicU64::new(0) }; 11]);
pub(super) static GUEST_MISC_ENABLE: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(GUEST_UEFI_MISC_ENABLE_DEFAULT));
/// Iron `f07a597`: PAT-UC+MTRR match still ASSERT. Hold valid UC variable
/// pairs so CpuDxe RefreshGcd sees default WB in one GCD range.
pub(super) static MTRR_ADMIT_UC: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
pub(super) static MTRR_UC_HELD: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
pub(super) static MTRR_VGA_FIX_WB_HELD: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));

/// True for IA32 MTRR MSRs (not PAT `0x277`).
pub fn guest_uefi_is_mtrr_msr(msr: u32) -> bool {
    matches!(msr, 0x00FE | 0x02FF | 0x0250 | 0x0258 | 0x0259)
        || (0x0200..=0x023F).contains(&msr)
        || (0x0268..=0x026F).contains(&msr)
}

pub(super) fn mtrr_fixed_index(msr: u32) -> Option<usize> {
    match msr {
        0x250 => Some(0),
        0x258 => Some(1),
        0x259 => Some(2),
        0x268..=0x26F => Some(3 + (msr as usize - 0x268)),
        _ => None,
    }
}

/// FIX covering `[0xA0000, 1MiB)` (`0x259`, `0x268`–`0x26F`).
/// Hold firmware WB against CpuDxe UC (iron `fd041bb` `mtrr268=0x0`).
/// `0x250`/`0x258` stay as written.
pub fn guest_uefi_mtrr_fixed_is_vga_hole(msr: u32) -> bool {
    msr == 0x259 || (0x268..=0x26F).contains(&msr)
}

/// SDM power-on MTRRs: disabled (`E=0`), no variable ranges, fixed 0.
pub fn guest_uefi_mtrr_reset() {
    GUEST_MTRR_DEF.store(GUEST_UEFI_MTRR_DEF_DEFAULT, Ordering::Release);
    for slot in GUEST_MTRR_VAR.iter() {
        slot.store(0, Ordering::Release);
    }
    for slot in GUEST_MTRR_FIXED.iter() {
        slot.store(0, Ordering::Release);
    }
    GUEST_MISC_ENABLE.store(GUEST_UEFI_MISC_ENABLE_DEFAULT, Ordering::Release);
    crate::vmx::guest_pt::identity_set_pat_uc_hole(false);
    MTRR_ADMIT_UC.store(false, Ordering::Release);
    MTRR_UC_HELD.store(0, Ordering::Release);
    MTRR_VGA_FIX_WB_HELD.store(0, Ordering::Release);
}

/// True when MTRRs are SDM power-on (disabled, no pre-cooked UC hole).
pub fn guest_uefi_mtrr_poweron_disabled() -> bool {
    guest_uefi_mtrr_read(0x2FF) == Some(0)
        && guest_uefi_mtrr_read(0x200) == Some(0)
        && guest_uefi_mtrr_read(0x201) == Some(0)
        && guest_uefi_mtrr_read(0x250) == Some(0)
        && (GUEST_UEFI_MTRRCAP & 0xFF) == GUEST_UEFI_MTRR_VCNT
}

/// Count variable pairs with Valid (mask bit 11). Power-on is 0.
pub fn guest_uefi_mtrr_valid_var_pairs() -> u32 {
    let vcnt = (GUEST_UEFI_MTRRCAP & 0xFF) as u32;
    let mut n = 0u32;
    let mut i = 0u32;
    while i < vcnt {
        let mask = guest_uefi_mtrr_read(0x201 + i * 2).unwrap_or(0);
        if (mask & (1 << 11)) != 0 {
            n = n.saturating_add(1);
        }
        i = i.saturating_add(1);
    }
    n
}

/// Historical: pre-enabled 1 GiB UC PCI hole. False at power-on reset.
pub fn guest_uefi_mtrr_pci_uc_hole() -> bool {
    guest_uefi_mtrr_read(0x200) == Some(GUEST_UEFI_MTRR_PCI_UC_BASE)
        && guest_uefi_mtrr_read(0x201) == Some(GUEST_UEFI_MTRR_PCI_UC_MASK)
}

/// Tests / P1 hold: `false` drops valid UC variable MTRRs. P2 admitted UC
/// after CMOS 2 GiB (`c70768b`). Iron `6334704` hold after FIX WB still
/// ASSERTed (`mtrrv=0` `pde8000=0x80000083`); live path admits UC again
/// and coerces VGA FIX to UC so GCD IoMemory matches. Iron `e368e86`
/// full UC still ASSERTed; live path holds FIX WB (`fd041bb`).
pub fn guest_uefi_mtrr_set_admit_uc(on: bool) {
    MTRR_ADMIT_UC.store(on, Ordering::Release);
}

/// How many UC variable WRMSRs were dropped (iron `f07a597` GCD experiment).
pub fn guest_uefi_mtrr_uc_held() -> u32 {
    MTRR_UC_HELD.load(Ordering::Acquire)
}

/// True when any valid variable MTRR is type UC (0).
pub fn guest_uefi_mtrr_any_valid_uc() -> bool {
    let vcnt = (GUEST_UEFI_MTRRCAP & 0xFF) as u32;
    let mut i = 0u32;
    while i < vcnt {
        let base = guest_uefi_mtrr_read(0x200 + i * 2).unwrap_or(0);
        let mask = guest_uefi_mtrr_read(0x201 + i * 2).unwrap_or(0);
        if (mask & (1 << 11)) != 0 && (base & 0xFF) == 0 {
            return true;
        }
        i = i.saturating_add(1);
    }
    false
}

/// True when a valid variable MTRR is UC at 2 GiB (iron `mtrr0=0x80000000`)
/// or the historical 3 GiB PCI hole. Arms [`identity_set_pat_uc_hole`].
pub fn guest_uefi_mtrr_uc_hole_live() -> bool {
    let vcnt = (GUEST_UEFI_MTRRCAP & 0xFF) as u32;
    let mut i = 0u32;
    while i < vcnt {
        let base = guest_uefi_mtrr_read(0x200 + i * 2).unwrap_or(0);
        let mask = guest_uefi_mtrr_read(0x201 + i * 2).unwrap_or(0);
        if (mask & (1 << 11)) != 0 && (base & 0xFF) == 0 {
            let b = base & !0xFFFu64;
            if b == crate::vmx::guest_pt::IDENTITY_MTRR_UC_FLOOR || b == GUEST_UEFI_MTRR_PCI_UC_BASE
            {
                return true;
            }
        }
        i = i.saturating_add(1);
    }
    false
}

pub(super) fn guest_uefi_maybe_arm_pat_uc_hole() {
    if !ovmf_should_split_low_ram_1g(
        RAYNU_F_MODE.load(Ordering::Acquire),
        RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire),
        crate::devices::guest_hyperv::enabled(),
    ) {
        return;
    }
    if !guest_uefi_mtrr_uc_hole_live() {
        return;
    }
    crate::vmx::guest_pt::identity_set_pat_uc_hole(true);
    #[cfg(target_os = "uefi")]
    {
        let ram_hpa = RAM_HPA.load(Ordering::Acquire);
        // SAFETY: guest-UEFI VMLAUNCH path; current VMCS is loaded.
        // identity_sync writes only the exclusive guest-UEFI slab.
        let cr3 = unsafe { ops::vmread(GUEST_CR3) }.unwrap_or(0);
        if ram_hpa != 0 && cr3 != 0 {
            let _ = unsafe {
                crate::vmx::guest_pt::identity_sync_live_mtrr_uc_hole(
                    ram_hpa,
                    GUEST_UEFI_LOW_RAM_BYTES,
                    cr3,
                )
            };
        }
        unsafe {
            guest_uefi_paint_live_uc_hole_now();
        }
    }
}

/// Host CPUID.80000008 phys width clamped for guest-UEFI MTRR masks.
pub fn guest_uefi_phys_width() -> u32 {
    guest_uefi_phys_bits(msr_firewall::filter_cpuid(0x8000_0008, 0).eax)
}

/// Shadowed MTRR read. `None` if `msr` is not an MTRR.
pub fn guest_uefi_mtrr_read(msr: u32) -> Option<u64> {
    if msr == 0x00FE {
        return Some(GUEST_UEFI_MTRRCAP);
    }
    if msr == 0x02FF {
        return Some(GUEST_MTRR_DEF.load(Ordering::Acquire));
    }
    if (0x0200..=0x023F).contains(&msr) {
        let raw = GUEST_MTRR_VAR[(msr - 0x0200) as usize].load(Ordering::Acquire);
        if (msr & 1) == 1 {
            return Some(guest_uefi_mtrr_var_mask_sanitize(raw, guest_uefi_phys_width()));
        }
        return Some(raw);
    }
    let i = mtrr_fixed_index(msr)?;
    Some(GUEST_MTRR_FIXED[i].load(Ordering::Acquire))
}

/// Shadowed MTRR write (CAP is read-only). `false` if not an MTRR.
pub fn guest_uefi_mtrr_write(msr: u32, value: u64) -> bool {
    if !guest_uefi_is_mtrr_msr(msr) {
        return false;
    }
    if msr == 0x00FE {
        return true;
    }
    if msr == 0x02FF {
        GUEST_MTRR_DEF.store(value, Ordering::Release);
        return true;
    }
    if (0x0200..=0x023F).contains(&msr) {
        let v = if (msr & 1) == 1 {
            guest_uefi_mtrr_var_mask_sanitize(value, guest_uefi_phys_width())
        } else {
            value
        };
        let idx = (msr - 0x0200) as usize;
        let prev = GUEST_MTRR_VAR[idx].load(Ordering::Acquire);
        GUEST_MTRR_VAR[idx].store(v, Ordering::Release);
        if guest_uefi_mtrr_any_valid_uc() && !MTRR_ADMIT_UC.load(Ordering::Acquire) {
            GUEST_MTRR_VAR[idx].store(prev, Ordering::Release);
            let n = MTRR_UC_HELD.fetch_add(1, Ordering::AcqRel);
            #[cfg(target_os = "uefi")]
            if n == 0 {
                serial::write_str("boot: guest-UEFI MTRR UC held (GCD)\n");
            }
            return true;
        }
        guest_uefi_maybe_arm_pat_uc_hole();
        return true;
    }
    if let Some(i) = mtrr_fixed_index(msr) {
        let prev = GUEST_MTRR_FIXED[i].load(Ordering::Acquire);
        let v = if guest_uefi_mtrr_fixed_is_vga_hole(msr)
            && value == GUEST_UEFI_MTRR_UC_PACKED
            && prev == GUEST_UEFI_MTRR_WB_PACKED
        {
            let n = MTRR_VGA_FIX_WB_HELD.fetch_add(1, Ordering::AcqRel);
            #[cfg(target_os = "uefi")]
            if n == 0 {
                serial::write_line("boot: guest-UEFI MTRR VGA FIX WB held (GCD)");
            }
            prev
        } else {
            value
        };
        GUEST_MTRR_FIXED[i].store(v, Ordering::Release);
        return true;
    }
    false
}

/// True for IA32_MISC_ENABLE (`0x1A0`). Host passthrough on iron exposes
/// Xeon Limit-CPUID / XD / SpeedStep bits that nested KVM does not.
pub fn guest_uefi_is_misc_enable(msr: u32) -> bool {
    msr == GUEST_UEFI_MISC_ENABLE_MSR
}

/// Shadowed MISC_ENABLE. `None` if `msr` is not `0x1A0`.
pub fn guest_uefi_misc_enable_read(msr: u32) -> Option<u64> {
    if msr == GUEST_UEFI_MISC_ENABLE_MSR {
        Some(GUEST_MISC_ENABLE.load(Ordering::Acquire))
    } else {
        None
    }
}

/// Shadowed MISC_ENABLE write. `false` if not `0x1A0`.
pub fn guest_uefi_misc_enable_write(msr: u32, value: u64) -> bool {
    if msr != GUEST_UEFI_MISC_ENABLE_MSR {
        return false;
    }
    GUEST_MISC_ENABLE.store(value, Ordering::Release);
    true
}

/// Host-test / reset helper. Does not VMCLEAR a live VMCS.
pub fn reset_guest_uefi_launch() {
    LAUNCH_ENTERED.store(false, Ordering::Release);
    MARKER_PRINTED.store(false, Ordering::Release);
    LAST_EXIT_REASON.store(0, Ordering::Release);
    LAST_GUEST_RIP.store(0, Ordering::Release);
    LAST_LINEAR.store(0, Ordering::Release);
    LAST_GUEST_PHYS.store(0, Ordering::Release);
    LAST_INSN_ERROR.store(0, Ordering::Release);
    #[cfg(target_os = "uefi")]
    {
        FWCFG_OVERLAY_PENDING.store(false, Ordering::Release);
        FWCFG_OVERLAY_GPA.store(0, Ordering::Release);
        FWCFG_OVERLAY_N.store(0, Ordering::Release);
    }
    EXIT_COUNT.store(0, Ordering::Release);
    NON_TF_EXITS.store(0, Ordering::Release);
    ALIVE_PRINTED.store(false, Ordering::Release);
    PAST_SEC_PRINTED.store(false, Ordering::Release);
    LEFT_SEC.store(false, Ordering::Release);
    PCI_CONFIG_SEEN.store(false, Ordering::Release);
    COM_BYTES.store(0, Ordering::Release);
    COM_BANNER.store(false, Ordering::Release);
    UART_LCR_COM1.store(0, Ordering::Release);
    UART_LCR_COM2.store(0, Ordering::Release);
    CONTINUE_GUEST.store(false, Ordering::Release);
    DXE_PRINTED.store(false, Ordering::Release);
    BOTH_PRINTED.store(false, Ordering::Release);
    ATAPI_PRINTED.store(false, Ordering::Release);
    ELTORITO_PRINTED.store(false, Ordering::Release);
    ELTORITO_CATALOG_PRINTED.store(false, Ordering::Release);
    ELTORITO_BOOTIMG_PRINTED.store(false, Ordering::Release);
    POST_CD_NON_IO.store(false, Ordering::Release);
    ELTORITO_COM_MATCH.store(0, Ordering::Release);
    DXE_AT_N.store(0, Ordering::Release);
    ATAPI_AT_N.store(0, Ordering::Release);
    EPT_PML4.store(0, Ordering::Release);
    SINK_HPA.store(0, Ordering::Release);
    HOLE_ZERO_HPA.store(0, Ordering::Release);
    for i in 0..GUEST_UEFI_MMIO_SCRATCH_SLOTS {
        MMIO_SCRATCH_HPA[i].store(0, Ordering::Release);
        MMIO_SCRATCH_GPA[i].store(u64::MAX, Ordering::Release);
    }
    for i in 0..REPORT_RAM_ARRAY {
        REPORT_RAM_HPA[i].store(0, Ordering::Release);
        REPORT_RAM_GPA[i].store(u64::MAX, Ordering::Release);
    }
    REPORT_RAM_MAPS.store(0, Ordering::Release);
    CPU_FLUSH_PATCHED.store(0, Ordering::Release);
    CPU_FLUSH_SKIP_LOG.store(false, Ordering::Release);
    SINK_MAPS.store(0, Ordering::Release);
    PCI_DID_TRACE.store(0, Ordering::Release);
    PCI_HT_TRACE.store(0, Ordering::Release);
    PCI_BAR_TRACE.store(0, Ordering::Release);
    HLT_SKIPS.store(0, Ordering::Release);
    HLT_STALL_LOGGED.store(false, Ordering::Release);
    SKIP_AFTER_INJECT_LOGGED.store(false, Ordering::Release);
    WAIT_FOR_IRQ_LOGGED.store(false, Ordering::Release);
    SKIP_AFTER_ONESHOT_LOGGED.store(false, Ordering::Release);
    FIRMWARE_PIT_ONESHOT.store(false, Ordering::Release);
    FIRMWARE_CONIN_CR.store(false, Ordering::Release);
    FIRMWARE_WFE_RETURN.store(false, Ordering::Release);
    FIRMWARE_WFE_STATE4.store(false, Ordering::Release);
    FIRMWARE_WFE_EVENT_PF.store(false, Ordering::Release);
    FIRMWARE_ZEROMEM_EPT.store(false, Ordering::Release);
    INJECT_N.store(0, Ordering::Release);
    SPIN_JMP_SKIPS.store(0, Ordering::Release);
    LAST_PREEMPT_RIP.store(u64::MAX, Ordering::Release);
    PREEMPT_SAME_RIP.store(0, Ordering::Release);
    CR_ACCESSES.store(0, Ordering::Release);
    PCI_BDF_SEEN0.store(0, Ordering::Release);
    PCI_BDF_SEEN1.store(0, Ordering::Release);
    PCI_BDF_SEEN2.store(0, Ordering::Release);
    PCI_BDF_SEEN3.store(0, Ordering::Release);
    LAST_IO_PORT.store(0, Ordering::Release);
    LAST_CF8.store(0, Ordering::Release);
    LAST_CF8_EN.store(0, Ordering::Release);
    LAST_CF8_IDE.store(0, Ordering::Release);
    RAM_HPA.store(0, Ordering::Release);
    FLASH_HPA.store(0, Ordering::Release);
    FLASH_LEN.store(0, Ordering::Release);
    RAM_REMAP_N.store(0, Ordering::Release);
    RAM_REMAP_TRIES.store(0, Ordering::Release);
    HPET_TICKS.store(0, Ordering::Release);
    LAST_HPET_TSC.store(0, Ordering::Release);
    PREEMPT_RELOAD.store(0, Ordering::Release);
    PREEMPT_NOMINAL_DUE_TSC.store(0, Ordering::Release);
    NET_TRACE_STAGE.store(0, Ordering::Release);
    NET_TRACE_TX_TSC.store(0, Ordering::Release);
    REINJECT_INFO.store(0, Ordering::Release);
    NET_TRACE_TX_SEEN.store(
        crate::devices::guest_virtio_net::net_counts().0,
        Ordering::Release,
    );
    PREEMPT_UART_PACED.store(false, Ordering::Release);
    LAPIC_WAKE_PACE.store(false, Ordering::Release);
    PREEMPT_TICK_TAKEN.store(false, Ordering::Release);
    PREEMPT_SHARED_ARMED.store(false, Ordering::Release);
    UART_PACE_EXIT.store(false, Ordering::Release);
    UART_PACE_EXITS.store(0, Ordering::Release);
    UART_PACE_LOG.store(false, Ordering::Release);
    IO_UNHANDLED_N.store(0, Ordering::Release);
    guest_uefi_mtrr_reset();
    crate::boot::serial::guest_tx_clear();
    crate::boot::serial::set_linux_earlycon_share(false);
    crate::boot::serial::set_linux_high_half(false);
    crate::devices::guest_platform::reset();
    crate::devices::guest_hyperv::reset();
    crate::devices::guest_nvme::reset();
    crate::devices::guest_e1000e::reset();
    crate::devices::guest_virtio_blk::reset();
    RAYNU_F_LINUX_HANDOFF.store(false, Ordering::Release);
    LINUX_EFER_NX_HOLD.store(false, Ordering::Release);
}

/// Exits after a successful entry that were not triple-fault / VM-entry fail.
pub fn guest_uefi_non_tf_exits() -> u32 {
    NON_TF_EXITS.load(Ordering::Acquire)
}

pub fn guest_uefi_alive() -> bool {
    ALIVE_PRINTED.load(Ordering::Acquire)
}

pub fn guest_uefi_past_sec() -> bool {
    PAST_SEC_PRINTED.load(Ordering::Acquire)
}

pub fn guest_uefi_com_bytes() -> u32 {
    COM_BYTES.load(Ordering::Acquire)
}

pub fn guest_uefi_dxe() -> bool {
    DXE_PRINTED.load(Ordering::Acquire)
}

pub fn guest_uefi_both() -> bool {
    BOTH_PRINTED.load(Ordering::Acquire)
}

pub fn guest_uefi_atapi() -> bool {
    ATAPI_PRINTED.load(Ordering::Acquire)
}

pub fn guest_uefi_eltorito() -> bool {
    ELTORITO_PRINTED.load(Ordering::Acquire)
}

#[cfg(target_os = "uefi")]
pub(super) fn alloc_phys(alloc: &mut FrameAllocator) -> Option<u64> {
    alloc.allocate_frame().map(|f| {
        crate::audit::integrity::record_event(AuditEvent::FrameAllocated { frame: f.0 });
        f.to_phys()
    })
}
