#[allow(unused_imports)]
use super::*;

/// Resume cap: iron lab stub 262144; nested lab stub 65536 (CI SHELL);
/// armed product ISO uses [`GUEST_UEFI_PRODUCT_ISO_RESUME_CAP`] on iron and
/// nested so QEMU `PRODUCT_ISO=` can pass OVMF StartImage. Lab `iso=0`
/// nested stays 65536.
pub fn guest_uefi_resume_cap(host_hypervisor: bool) -> u32 {
    if crate::devices::ide_cdrom::product_iso_window_armed() {
        GUEST_UEFI_PRODUCT_ISO_RESUME_CAP
    } else if host_hypervisor {
        GUEST_UEFI_NESTED_RESUME_CAP
    } else {
        GUEST_UEFI_RESUME_CAP
    }
}

/// ADR-016: with `raynuf.txt` the retained-OVMF leg is a scaffold only —
/// RayNu-F is entered from the stop path (`raynu_f_launch_on_stopped_vmcs`
/// reuses the halted VMCS + slab), so the leg **must stop** before RayNu-F
/// can run. Nested KVM stopped it for free at SEC (`788930c` `stop n=1043`
/// `reason=0x30` `rip=0xfffd4739`), which is why nested F7 `088ab25` went
/// straight to `image=ISO-BOOTX64`. Iron OVMF has no such fault: it runs
/// to BDS CpuSleep `rip=0x7f0680d0` `ataio=0` and only stops at the
/// 16_777_216 product cap (`ea30da1`), which is where the 2026-09-06 UDisk
/// F7 attempt sat printing ticks. Stop at the first exit instead. No OVMF
/// state is read or written (ADR-016 no third-party firmware mutation).
pub const GUEST_UEFI_RAYNU_F_DIRECT_CAP: u32 = 1;

/// Collapse the OVMF scaffold cap only **before** RayNu-F has taken the VMCS.
/// Iron 2026-09-07 (`55a3602`): `raynuf.txt` collapsed to 1 for the whole
/// guest-UEFI loop, so after `RAYNU-V-RAYNU-F-EBS-OK` the first Linux WRMSR
/// (`reason=0x20` `rip=0xb00013f`) saw `n=2 < cap=1` and `leave_to_e4`
/// (`restore host xcr0` + `product ISO hold`). Nested never hit this because
/// OVMF had already spent ~1043 exits. After `RAYNU_F_RAN` the Linux path
/// must get [`guest_uefi_resume_cap`] again (16M product ISO). F7 relaunch
/// calls `raynu_f_launch_on_stopped_vmcs` directly and is unaffected.
pub fn guest_uefi_raynu_f_collapse_ovmf_leg(requested: bool, already_launched: bool) -> bool {
    requested && !already_launched
}

/// Phase B iron: product ISO on the CD, no `raynuf.txt`, not nested KVM.
///
/// Iron `9061ffca` (flash without `--raynu-f`) VMLAUNCHed retained OVMF and
/// parked in Bds CpuSleep `rip=0x7f0680d0` `reason=0xc` `insn=f4`
/// `ataio=0` `pci_ide=1`, printing HLT ticks every 65536
/// ([`guest_uefi_hlt_stall_quiet_tick`]) toward the 16_777_216 product cap.
/// That never reaches E4 coexist HTTP, so SPA Start cannot consume
/// [`try_spa_product_iso_start`]. Skip OVMF after VMCS/slab setup and
/// leave to E4. Nested `PRODUCT_ISO=` without `RAYNU_F` still uses the
/// parked OVMF cap. `--raynu-f` still collapses at first exit and launches
/// RayNu-F (Phase A). Not `ISO-INSTALL-OK`.
pub fn guest_uefi_phase_b_skip_ovmf_to_e4(
    requested: bool,
    product_iso: bool,
    already_launched: bool,
    nested: bool,
) -> bool {
    product_iso && !requested && !already_launched && !nested
}

/// Resume cap actually applied: collapse to 1 only while
/// [`guest_uefi_raynu_f_collapse_ovmf_leg`] is true; otherwise `cap`.
pub fn guest_uefi_raynu_f_resume_cap(collapse_ovmf: bool, cap: u32) -> u32 {
    if collapse_ovmf {
        GUEST_UEFI_RAYNU_F_DIRECT_CAP
    } else {
        cap
    }
}

/// After RayNu-F `ExitBootServices`, a running OS is not bounded by the
/// firmware/OVMF exit-count cap ([`GUEST_UEFI_PRODUCT_ISO_RESUME_CAP`]).
pub fn guest_uefi_exit_cap_unbounded(raynu_f_linux_handoff: bool) -> bool {
    raynu_f_linux_handoff
}

/// Legacy OVMF may skip a firmware `jmp $`. After RayNu-F handoff, or on a
/// Windows guest, the kernel owns RIP and the skip stays off.
pub fn guest_uefi_allow_skip_spin_short_jmp(linux_handoff: bool, hyperv_enabled: bool) -> bool {
    !(linux_handoff || hyperv_enabled)
}

/// Next stored exit count. After Linux handoff the counter holds at
/// `u32::MAX` and does not wrap to 0 or 1.
pub fn guest_uefi_exit_count_after(current: u32, linux_handoff: bool) -> u32 {
    if linux_handoff && current == u32::MAX {
        u32::MAX
    } else {
        current.saturating_add(1)
    }
}

/// Advance `counter` by one. After Linux handoff a saturated counter is
/// left alone, so a long soak does not wrap it or contend on the atomic.
pub(super) fn bump_exit_counter(counter: &AtomicU32, linux_handoff: bool) -> u32 {
    if !linux_handoff {
        return counter.fetch_add(1, Ordering::AcqRel).saturating_add(1);
    }
    loop {
        let cur = counter.load(Ordering::Relaxed);
        let next = guest_uefi_exit_count_after(cur, true);
        if next == cur {
            return cur;
        }
        match counter.compare_exchange(cur, next, Ordering::AcqRel, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(_) => continue,
        }
    }
}

/// After DXE evidence, spend this many exits unless firmware read an ATAPI
/// sector. Nested VT-x `1b07692`: BOTH-OK at n=1111 then the private VMCS
/// stopped with `sectors=0` — PciBus never reached PACKET.
/// product ISO POST_DXE_TAIL skip: armed Stage 46 does not apply this
/// (iron COM2 `2d6b109` `stop n=33297` `sectors=0` never PACKET).
pub const GUEST_UEFI_POST_DXE_TAIL: u32 = 32768;

/// Named Stage 44 window (32768). Stage 45 live stop does **not** apply this
/// after the first ATAPI sector — that READ is often LBA 0 dummy / PVD, and
/// BDS catalog + FatDxe + StartImage needs the 131072-exit cap plus the
/// 262144 hard resume (iron+nested hit 131072 still in BDS).
pub const GUEST_UEFI_POST_ATAPI_TAIL: u32 = 32768;

/// Pin-based VMX-preemption timer (SDM 24.6.1 bit 6). Lets a HPET Delay
/// that never does I/O still VMEXIT so [`hpet_tick_sink`] can move time.
#[cfg(target_os = "uefi")]
pub(super) const PIN_BASED_VMX_PREEMPTION_TIMER: u32 = 1 << 6;
#[cfg(target_os = "uefi")]
pub(super) const VMX_PREEMPTION_TIMER_VALUE: u64 = 0x482E;
#[cfg(target_os = "uefi")]
pub(super) const VMX_PREEMPTION_TIMER_TICKS: u64 = 0x0010_0000;
#[cfg(target_os = "uefi")]
pub(super) const EXIT_REASON_PREEMPTION_TIMER: u32 = 52;

/// IA32_VMX_MISC (SDM A.6): bits 4:0 = X, the preemption timer counts down
/// once every 2^X TSC cycles.
#[cfg(target_os = "uefi")]
pub(super) const IA32_VMX_MISC: u32 = 0x485;
/// Preemption-timer rate shift used until IA32_VMX_MISC is read (Skylake-SP
/// reports 5).
pub(super) const PREEMPT_SHIFT_DEFAULT: u32 = 5;
/// TSC rate assumed when the pre-EBS `Stall` calibration is missing.
pub(super) const UART_PACE_TSC_HZ_FALLBACK: u64 = 2_000_000_000;
/// UART line-rate pacing period. While the shared guest TX ring holds bytes
/// the VMX preemption timer is clamped to this so the ring drains toward
/// iDRAC SOL at the port's pace even when the guest is `idle=poll` with no
/// other VM exit (iron `916af96`: ~15 exits/s, one byte each). 250 µs ×
/// 16-byte FIFO windows = 64 kB/s ceiling, above 115200 baud; without a
/// FIFO 4 kB/s, still 250× the stall. guest UART line-rate pace.
/// Not `ISO-INSTALL-OK`.
pub const UART_PACE_US: u64 = 250;

/// ADR-016: RayNu-F does not mutate a third-party firmware's internal control
/// state to manufacture progress. The Stage 46 `3k–3o` OVMF forcing
/// (WaitForEvent force-return, gState=4 poke, event-#PF inject) self-inflicted
/// the NULL-event `#PF cr2=0xffffffffffffffb8` + `CpuDeadLoop` on iron
/// `9474ab6` / `4e16b59`. Those mutations are disabled; the retained-OVMF
/// VMLAUNCH stays only as a read-only diagnostic/fallback. The E5 close path is
/// RayNu-F (be the guest firmware ourselves), not puppeting OVMF.
/// Not `ISO-INSTALL-OK`.
pub(super) const RAYNU_F_NO_FW_STATE_MUTATION: bool = true;

/// Guest-UEFI HLT must skip/resume. Stopping on HLT aborts the post-DXE
/// PciBus walk of IDE `00:00.1`. Not a timer inject. Not ATAPI.
pub fn hlt_should_resume() -> bool {
    true
}

/// Exit qualification for `MOV CR8` (SDM: CR number in bits 3:0).
pub fn cr_access_is_cr8(qual: u64) -> bool {
    (qual & 0xf) == 8
}

/// DebugLib `CpuDeadLoop` is `jmp rel8` −13 (`eb f3`) or `jmp $` (`eb fe`).
/// Nested VT-x `707a849`: 1s HPET left `rip=0x6e812d insn=ebf3…` `pci_ide=0`.
/// Do **not** skip every backward `jmp rel8` on I/O exits — iron COM2
/// skipped a retry then #UD-dumped COM1 until the cap (`pci_ide=0`).
/// Delay `jcc` on I/O stays.
pub fn spin_short_jmp_should_skip(b0: u8, b1: u8) -> bool {
    b0 == 0xEB && (b1 == 0xF3 || b1 == 0xFE)
}

/// Preemption-only CpuDeadLoop (iron `d5f9431` n=1280..8192 `reason=0x34`
/// `rip=0x6e81ca`, one tick `0x6e81b8`). Ubuntu OVMF `CpuDeadLoop` is
/// `for (;;) CpuPause()`. GCC `-O2` is often `pause` + `jmp rel8` −4
/// (`eb fc`); MSVC/near is `0F 84` rel32. `e2af81e` skipped only
/// `pause` / `jcc rel8` / `eb f3`/`eb fe`, so `eb fc` stayed stuck.
/// Not used on I/O exits (Delay `jcc` stays; never skip every
/// backward `jmp rel8` on I/O — that #UD-dumped COM1).
/// Two-byte match does **not** see `leave; ret` fallthrough — use
/// [`preempt_deadloop_skip_len`].
pub fn preempt_deadloop_should_skip(b0: u8, b1: u8) -> bool {
    if b0 == 0xF3 && b1 == 0x90 {
        return true;
    }
    if b0 == 0xEB || (0x70..=0x7F).contains(&b0) {
        let off = b1 as i8;
        if off <= -2 && off >= -32 {
            return true;
        }
    }
    false
}

/// Skipping this insn would land on `leave; ret` (`c9 c3`).
pub fn insn_fallthrough_is_leave_ret(bytes: &[u8], insn_len: usize) -> bool {
    bytes.len() >= insn_len + 2 && bytes[insn_len] == 0xC9 && bytes[insn_len + 1] == 0xC3
}

/// Iron `891eb5b`/`17449e2`: `jmp rel8` −20 (`eb ec`) then `leave; ret`.
/// QEMU CI `17449e2` failed BOTH/ATAPI: Ubuntu OVMF is `jmp rel8` −13
/// (`eb f3`) then `leave; ret` (`insn=ebf3c9c3` `rip=0x6e812d`). Nested
/// `1b07692` BOTH-OK needed that `eb f3` skip so PciBus could walk fn1.
/// Only the iron −20 encoding is the PE-header `#UD` ASSERT; keep `eb f3`.
pub fn preempt_deadloop_is_assert_epilogue(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && bytes[0] == 0xEB && bytes[1] == 0xEC && bytes[2] == 0xC9 && bytes[3] == 0xC3
}

/// First GPA treated as DXE RAM (above real-mode IVT / BIOS data).
/// Iron `c40f4a8` ASSERT RIP `0x6e81ca` and caller `0x1d25193` are in range;
/// PE-header `#UD` at `0x109D` is not.
pub const GUEST_UEFI_DXE_RAM_FLOOR: u64 = 0x10_0000;

/// True when `addr` is firmware DXE RAM, not flash and not the PE MZ stub.
///
/// INVARIANTS:
/// - `0x109D` (iron `891eb5b` `#UD`) is false
/// - Iron `c40f4a8` `callerrip=0x1d25193` is true
pub fn guest_uefi_assert_caller_is_dxe_ram(addr: u64) -> bool {
    addr >= GUEST_UEFI_DXE_RAM_FLOOR && addr < GUEST_UEFI_LOW_RAM_BYTES
}

/// Guarded skip of iron `eb ec` + `leave; ret`.
///
/// Iron `aee545f`: RIP/caller were in DXE RAM (`0x6e81ca` / `0x1d25193`);
/// skip then `#UD` at `0x109d` (same as unguarded `891eb5b`). Never skip
/// iron `ebecc9c3`. QEMU `eb f3` stays on [`preempt_deadloop_skip_len`].
pub fn preempt_deadloop_guarded_assert_skip_len(bytes: &[u8], rip: u64, caller: u64) -> u8 {
    let _ = (rip, caller);
    let _ = preempt_deadloop_is_assert_epilogue(bytes);
    0
}

/// Bytes to advance guest RIP on a preemption CpuDeadLoop match.
/// 2: `pause` / backward `jmp rel8` / backward `jcc rel8` (including QEMU
///    `eb f3` + `leave; ret`).
/// 5: Linux `delay_loop` inner or outer `REX.W DEC rax; JNZ rel8`
///    (`48 FF C8 75 xx`, rel8 < 0). Nested `f1afc27` after leftover DRAM:
///    `rip=0xffffffffb7ae5940` `insn=48ffc875fb` `preempt noskip` (identity
///    peek empty on high-half). Skip-5 alone lands on `3: dec; jnz 1b`,
///    which re-enters the inner loop. Pair with
///    [`preempt_deadloop_delay_loop_sets_rax_one`] so `3:` falls through.
/// 10: inner `75 FB` plus outer `48 FF C8 75 xx` in one fetch — skip to the
///     compiler `ret`. Do not skip DEC alone (RAX unchanged → infinite
///     `jnz`).
/// 6: near `jcc` (`0F 8x` rel32) with a small backward displacement.
/// 0: unknown, or iron `eb ec` + `leave; ret` without the DXE-RAM guard
///    ([`preempt_deadloop_guarded_assert_skip_len`]).
pub fn preempt_deadloop_skip_len(bytes: &[u8]) -> u8 {
    if bytes.len() < 2 {
        return 0;
    }
    if preempt_deadloop_is_assert_epilogue(bytes) {
        return 0;
    }
    if let Some(n) = preempt_deadloop_delay_loop_skip_len(bytes) {
        return n;
    }
    if preempt_deadloop_should_skip(bytes[0], bytes[1]) {
        return 2;
    }
    if bytes.len() >= 6 && bytes[0] == 0x0F && (0x80..=0x8F).contains(&bytes[1]) {
        let disp = i32::from_le_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]);
        if disp <= -2 && disp >= -64 {
            return 6;
        }
    }
    0
}

/// Linux `arch/x86/lib/delay.c` `delay_loop`: inner `2: dec %rax; jnz 2b`
/// (`48 FF C8 75 FB`) then outer `3: dec %rax; jnz 1b`. Not `ISO-INSTALL-OK`.
pub fn preempt_deadloop_delay_loop_skip_len(bytes: &[u8]) -> Option<u8> {
    if bytes.len() < 5
        || bytes[0] != 0x48
        || bytes[1] != 0xFF
        || bytes[2] != 0xC8
        || bytes[3] != 0x75
        || (bytes[4] as i8) >= 0
    {
        return None;
    }
    if bytes.len() >= 10
        && bytes[4] == 0xFB
        && bytes[5] == 0x48
        && bytes[6] == 0xFF
        && bytes[7] == 0xC8
        && bytes[8] == 0x75
        && (bytes[9] as i8) < 0
    {
        return Some(10);
    }
    Some(5)
}

/// True when a delay_loop skip must leave `RAX=1` so `3: dec; jnz` falls
/// through instead of re-entering the inner loop. Not `ISO-INSTALL-OK`.
pub fn preempt_deadloop_delay_loop_sets_rax_one(bytes: &[u8]) -> bool {
    preempt_deadloop_delay_loop_skip_len(bytes).is_some()
}

/// XSETBV only accepts XCR0. Other XCRs would #GP; we skip those.
pub fn xsetbv_accepts_xcr(xcr: u32) -> bool {
    xcr == 0
}

/// Mask guest XSETBV XCR0 to host CPUID.0D:0. Bit 0 (x87) stays set.
/// AVX (bit 2) requires SSE (bit 1). Same rule as E4 `handle_xsetbv_and_resume`.
pub fn xsetbv_masked_xcr0(value: u64, host_mask: u64) -> u64 {
    let mut v = (value & host_mask) | 1;
    if v & 0x6 == 0x4 {
        v |= 0x2;
    }
    v
}

/// CPUID.1:ECX bit 27. The processor raises it from CR4.OSXSAVE of whichever
/// CPU executes CPUID. A VM exit runs CPUID on the host, and HOST_CR4 is
/// captured once at VMCS setup, so the bit follows the host, not the guest.
/// Guest CR4.OSXSAVE is host-owned and kept set. Report that.
pub const CPUID_ECX_OSXSAVE: u32 = 1 << 27;

/// XCR0 x87 | SSE | AVX. glibc marks AVX usable only when XGETBV returns
/// bits 2:1 set. `6a7e72b1` unpacked the initrd, ran `/init`, then
/// `libc.so.6: CPU ISA level is lower than required`.
pub const XCR0_X87_SSE_AVX: u64 = 0x7;

/// XCR0 to publish for the Ubuntu guest: every bit host CPUID.0D:0 allows.
/// x87 stays set. AVX in the mask brings SSE with it.
pub fn linux_guest_xcr0(host_mask: u64) -> u64 {
    xsetbv_masked_xcr0(host_mask, host_mask)
}

/// Leaf-1 ECX with the guest OSXSAVE bit set. Other bits are unchanged.
pub fn cpuid_ecx_with_guest_osxsave(ecx: u32) -> u32 {
    ecx | CPUID_ECX_OSXSAVE
}

/// Host XCR0 to write after guest-UEFI. Uncaptured → x87 only (reset).
/// Nested Intel `73ed589`: ATAPI-OK then E4 Linux `#DF` vec=8 because
/// `handle_xsetbv` wrote host XCR0 and E4 copied host CR4.OSXSAVE.
pub fn e4_restore_xcr0_value(saved: u64, captured: bool, host_mask: u64) -> u64 {
    let v = if captured { saved } else { 1 };
    xsetbv_masked_xcr0(v, host_mask)
}

/// Host CR4 after guest-UEFI: OSXSAVE matches the pre-OVMF capture.
/// Clear only after XCR0 is restored (SDM: OSXSAVE off with AVX XCR0 is #GP).
pub fn e4_restore_cr4_osxsave(host_cr4: u64, had_osxsave: bool) -> u64 {
    if had_osxsave {
        host_cr4 | crate::arch::cpu::CR4_OSXSAVE
    } else {
        host_cr4 & !crate::arch::cpu::CR4_OSXSAVE
    }
}

/// IA32_FEATURE_CONTROL for guest-UEFI: locked, VMX off.
/// Raw `rdmsr` was 0 (unlocked); OVMF CpuDxe then ASSERTs. Nested QEMU
/// already presents a locked MSR. Do not `#GP` firmware.
pub const GUEST_UEFI_FEATURE_CONTROL_VALUE: u64 = 1;

/// CPUID.1:EDX bit 28 — HTT / multi-thread package.
pub const CPUID_EDX_HTT: u32 = 1 << 28;

/// Clear the STI / MOV-SS interrupt shadow after `HLT` retires.
///
/// Intel SDM Vol. 3C §24.4.2 / §26.6.4: bit 0 is blocking by STI and bit 1
/// is blocking by MOV SS. Retiring `HLT` ends that one-instruction shadow.
/// Bit 2 (SMI) and bit 3 (NMI blocking) stay as they were. `IF` in
/// `GUEST_RFLAGS` still gates IRQ injection, so `cli; hlt` stays masked.
pub const fn guest_uefi_hlt_clear_interruptibility(int_state: u64) -> u64 {
    int_state & !0x3
}
