#[allow(unused_imports)]
use super::*;

#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_uefi_rip_is_poison_fill(rip: u64) -> bool {
    let hpa = RAM_HPA.load(Ordering::Acquire);
    if hpa == 0 || rip >= GUEST_UEFI_LOW_RAM_BYTES {
        return false;
    }
    let mut buf = [0u8; 4];
    // SAFETY: exclusive guest-UEFI 32 MiB slab; VMX-halted dump.
    // KANI-TARGET: poison-fill RIP peek (outside Proven Core).
    let ram = core::slice::from_raw_parts(hpa as *const u8, GUEST_UEFI_LOW_RAM_BYTES as usize);
    let n = copy_low_ram_at(ram, rip, &mut buf);
    n >= 4 && guest_uefi_insn_is_poison_fill(buf[0], buf[1], buf[2], buf[3])
}

/// 16550-compatible COM1/COM2. THR bytes go to host serial (firmware evidence)
/// via [`crate::boot::serial::write_byte_nowait`] so a guest `out` cannot stall
/// the HV on iDRAC SOL THRE (guest UART nowait; do not clear COM2_LIVE).
/// Iron `f423d03`: enqueue + drain (guest UART TX ring drain) so HV ticks
/// do not drop Linux printk.
/// Product ISO uses a scratch/FIFO 16550 so Linux 8250 autoconfig can bind ttyS0.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_uart(port: u16, is_in: bool, size: u64) {
    // RayNu-F GRUB 16550 not stub LSR: Alpine `terminal_input serial
    // console` blocks on COM1 DR at grub>. Stub LSR is 0x60 (no DR), so
    // serial getkey never returns and ConIn is never polled.
    if crate::devices::ide_cdrom::product_iso_window_armed()
        || RAYNU_F_MODE.load(Ordering::Acquire)
    {
        handle_uart_product(port, is_in, size);
        return;
    }
    let off = port & 7;
    let com1 = (0x03F8..=0x03FF).contains(&port);
    let lcr_slot: &AtomicU8 = if com1 { &UART_LCR_COM1 } else { &UART_LCR_COM2 };
    let mask = if size == 1 {
        0xffu64
    } else if size == 2 {
        0xffff
    } else {
        0xffff_ffff
    };
    if is_in {
        let val = match off {
            2 => 0x01u64, // IIR: no interrupt
            5 => 0x60,    // LSR: THRE | TEMT
            _ => 0,
        };
        *fgpr(0) = (*fgpr(0) & !mask) | (val & mask);
    } else if off == 3 {
        lcr_slot.store(*fgpr(0) as u8, Ordering::Release);
    } else if com1 && off == 0 && (lcr_slot.load(Ordering::Acquire) & 0x80) == 0 {
        emit_guest_uart_byte(*fgpr(0) as u8);
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_uart_product(port: u16, is_in: bool, size: u64) {
    let com1 = (0x03F8..=0x03FF).contains(&port);
    if is_in && com1 {
        // RayNu-F GRUB 16550 not stub LSR: serial getkey polls COM1 DR.
        // Pace host COM2 inb; do not storm iDRAC on every LSR read.
        crate::devices::guest_uart::poll_host_rx_paced();
    }
    let mask = if size == 1 {
        0xffu64
    } else if size == 2 {
        0xffff
    } else {
        0xffff_ffff
    };
    let (out, thr, _) = crate::devices::guest_uart::pio(port, is_in, *fgpr(0) as u8);
    if is_in {
        *fgpr(0) = (*fgpr(0) & !mask) | (u64::from(out) & mask);
    } else if com1 {
        if let Some(b) = thr {
            emit_guest_uart_byte(b);
        }
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn emit_guest_uart_byte(b: u8) {
    if !COM_BANNER.swap(true, Ordering::AcqRel) {
        serial::write_line("boot: guest-UEFI firmware-serial begin");
    }
    // Guest UART nowait (do not clear COM2_LIVE): iron 115e5ee froze SOL
    // at PAT after blocking THR wait on this tee. Iron f423d03 dropped
    // Linux printk (guest UART TX ring drain retries when THRE returns).
    // Guest bytes stay in the SPA guest log. Host `boot:` lines do not.
    serial::write_guest_byte_nowait(b);
    COM_BYTES.fetch_add(1, Ordering::AcqRel);
    let m = eltorito_com_match_step(ELTORITO_COM_MATCH.load(Ordering::Acquire), b);
    ELTORITO_COM_MATCH.store(m, Ordering::Release);
    maybe_print_past_sec(false);
    maybe_print_eltorito();
}

/// CPUID clobbers EAX–EDX; alpine-virt keeps `base` in EBX and
/// `native_cpuid` pushes it. Patch the 8-byte RSP slot (not live RBX —
/// that is the CPUID EBX output). Also snap RBP/R10–R15 for inlined
/// scans. Firmware CPUID (low RIP) is not touched. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn linux_hypervisor_scan_bump_callee_gprs(leaf: u32) -> bool {
    let mut gprs = [
        *fgpr(6), *fgpr(9), *fgpr(10), *fgpr(11), *fgpr(12), *fgpr(13), *fgpr(14),
    ];
    let gpr_hit = guest_uefi_linux_hypervisor_scan_bump_gprs(leaf, &mut gprs);
    if gpr_hit {
        *fgpr(6) = gprs[0];
        *fgpr(9) = gprs[1];
        *fgpr(10) = gprs[2];
        *fgpr(11) = gprs[3];
        *fgpr(12) = gprs[4];
        *fgpr(13) = gprs[5];
        *fgpr(14) = gprs[6];
    }
    let stack_hit = linux_hypervisor_scan_bump_native_cpuid_rbx_slot(leaf);
    if !(gpr_hit || stack_hit) {
        return false;
    }
    if LINUX_HV_SCAN_BUMP
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        serial::write_str("boot: guest-UEFI linux hypervisor-scan bump leaf=0x");
        write_hex(u64::from(leaf));
        serial::write_str(" gpr=");
        write_dec(gpr_hit as u64);
        serial::write_str(" stack=");
        write_dec(stack_hit as u64);
        serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
    }
    true
}

/// alpine-virt `native_cpuid`: `push %rbx; …; cpuid`. RSP is the saved
/// `base`. Do not write *fgpr(1) (that stores into signature[0]).
/// Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn linux_hypervisor_scan_bump_native_cpuid_rbx_slot(leaf: u32) -> bool {
    if !guest_uefi_cpuid_leaf_is_hypervisor_scan(leaf) {
        return false;
    }
    let rsp = ops::vmread(GUEST_RSP).unwrap_or(0);
    let mut buf = [0u8; 8];
    if copy_guest_linear_bytes(rsp, &mut buf) < 8 {
        return false;
    }
    let word = u64::from_le_bytes(buf);
    let next = guest_uefi_linux_hypervisor_scan_bump_gpr(leaf, word);
    if next == word {
        return false;
    }
    write_guest_linear_bytes(rsp, &next.to_le_bytes())
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_cpuid() -> bool {
    let leaf = *fgpr(0) as u32;
    let sub = *fgpr(2) as u32;
    let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
    if guest_uefi_linux_earlycon_share_on_linux_deliver(
        guest_uefi_pf_should_deliver_to_guest(rip),
        crate::devices::ide_cdrom::product_iso_window_armed(),
    ) {
        // linux earlycon share first CPUID (iron 9a3cbfa n=1 before #PF;
        // blocking write_byte while printk is live).
        serial::set_linux_earlycon_share(true);
    }
    if guest_uefi_pf_should_deliver_to_guest(rip) {
        let k = LINUX_CPUID.fetch_add(1, Ordering::AcqRel);
        let n = k.saturating_add(1);
        if guest_uefi_linux_cpuid_should_log(n) {
            serial::write_str("boot: guest-UEFI linux cpuid n=");
            write_dec(u64::from(n));
            serial::write_str(" leaf=0x");
            write_hex(u64::from(leaf));
            serial::write_str(" sub=0x");
            write_hex(u64::from(sub));
            serial::write_str(" rip=0x");
            write_hex(rip);
            serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
        }
        if guest_uefi_should_bump_hypervisor_scan(crate::devices::guest_hyperv::enabled()) {
            linux_hypervisor_scan_bump_callee_gprs(leaf);
        }
    }
    if note_unique_cpuid(leaf, sub) {
        serial::write_str("boot: guest-UEFI CPUID leaf=0x");
        write_hex(u64::from(leaf));
        serial::write_str(" sub=0x");
        write_hex(u64::from(sub));
        serial::write_byte(b'\n');
    }
    let linux_user = !guest_uefi_pf_should_deliver_to_guest(rip)
        && RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire);
    // Linux userspace (ld.so) must see the same CPU as the kernel.
    let mut r = if guest_uefi_pf_should_deliver_to_guest(rip) || linux_user {
        guest_uefi_filter_cpuid_for_linux(leaf, sub)
    } else {
        guest_uefi_filter_cpuid(leaf, sub)
    };
    if slot::vcpus() > 1 {
        r = guest_uefi_cpuid_smp(
            r,
            leaf,
            slot::current_vcpu() as u32,
            slot::vcpus() as u32,
        );
    }
    r = crate::devices::guest_hyperv::apply_cpuid(leaf, r);
    if linux_user && leaf == 0 && USER_CPUID_VENDOR_N.fetch_add(1, Ordering::AcqRel) < 2 {
        serial::write_str_nowait("boot: RayNu-F user cpuid vendor ebx=0x");
        write_hex_nowait(u64::from(r.ebx));
        serial::write_str_nowait(" edx=0x");
        write_hex_nowait(u64::from(r.edx));
        serial::write_str_nowait(" ecx=0x");
        write_hex_nowait(u64::from(r.ecx));
        serial::write_byte_nowait(b'\n');
    }
    *fgpr(0) = r.eax as u64;
    *fgpr(1) = r.ebx as u64;
    *fgpr(2) = r.ecx as u64;
    *fgpr(3) = r.edx as u64;
    let extra = guest_uefi_linux_cpuid_exit_skip(rip);
    if extra != 0 {
        let _ = ops::vmwrite(GUEST_RIP, rip.wrapping_add(extra));
        return true;
    }
    skip_cpuid_msr()
}

#[cfg(target_os = "uefi")]
pub(super) fn note_unique_cpuid(leaf: u32, sub: u32) -> bool {
    let key = (u64::from(leaf) << 32) | u64::from(sub);
    let n = CPUID_SEEN_N.load(Ordering::Acquire).min(16) as usize;
    for slot in CPUID_SEEN.iter().take(n) {
        if slot.load(Ordering::Acquire) == key {
            return false;
        }
    }
    let i = CPUID_SEEN_N.fetch_add(1, Ordering::AcqRel) as usize;
    if i >= 16 {
        return false;
    }
    CPUID_SEEN[i].store(key, Ordering::Release);
    true
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_debugcon(is_in: bool, size: u64) {
    if is_in {
        let mask = if size == 1 {
            0xffu64
        } else if size == 2 {
            0xffff
        } else {
            0xffff_ffff
        };
        *fgpr(0) &= !mask;
        return;
    }
    if DBG_LINES.load(Ordering::Acquire) >= 32 {
        return;
    }
    let b = *fgpr(0) as u8;
    if b == b'\n' || b == b'\r' {
        flush_debugcon();
        return;
    }
    if b < 0x20 || b > 0x7e {
        return;
    }
    let i = DBG_LEN.load(Ordering::Acquire) as usize;
    if i < 80 {
        DBG_BUF[i].store(b, Ordering::Release);
        DBG_LEN.store((i as u32) + 1, Ordering::Release);
        if i + 1 == 80 {
            flush_debugcon();
        }
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn flush_debugcon() {
    let n = DBG_LEN.swap(0, Ordering::AcqRel) as usize;
    if n == 0 {
        return;
    }
    if DBG_LINES.fetch_add(1, Ordering::AcqRel) >= 32 {
        return;
    }
    serial::write_str("boot: guest-dbg: ");
    for slot in DBG_BUF.iter().take(n) {
        serial::write_byte(slot.load(Ordering::Acquire));
    }
    serial::write_byte(b'\n');
}

/// Snapshot host XCR0 / CR4.OSXSAVE before OVMF XSETBV.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn capture_host_xsave_before_guest_uefi() {
    let cr4 = cpu::read_cr4();
    let had = (cr4 & cpu::CR4_OSXSAVE) != 0;
    HOST_OSXSAVE_SAVED.store(u32::from(had), Ordering::Release);
    let xcr0 = if had {
        // SAFETY: CR4.OSXSAVE is set; XGETBV(0) is architectural.
        // KANI-TARGET: guest-UEFI host XCR0 capture (outside Proven Core).
        cpu::xgetbv(0)
    } else {
        1
    };
    HOST_XCR0_SAVED.store(xcr0, Ordering::Release);
    HOST_XSAVE_CAPTURED.store(true, Ordering::Release);
    HOST_XSAVE_RESTORED.store(false, Ordering::Release);
}

#[cfg(not(target_os = "uefi"))]
#[allow(dead_code)]
pub(super) fn capture_host_xsave_before_guest_uefi() {}

/// Restore host XCR0 and CR4.OSXSAVE after guest-UEFI, before E4 Linux.
/// Nested Intel `73ed589`: ATAPI-OK then E4 `#DF` vec=8.
///
/// INVARIANTS:
/// - No-op if guest-UEFI never captured host XSAVE
/// - Idempotent (second call is a no-op)
/// - XSETBV happens with OSXSAVE set; OSXSAVE is then restored
///
/// VERIFICATION: L1 (host tests on the value helpers)
pub unsafe fn restore_host_xsave_after_guest_uefi() {
    crate::boot::serial::guest_tx_clear();
    crate::boot::serial::set_linux_earlycon_share(false);
    crate::boot::serial::set_linux_high_half(false);
    #[cfg(target_os = "uefi")]
    {
        restore_host_xsave_after_guest_uefi_inner();
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn restore_host_xsave_after_guest_uefi_inner() {
    if !HOST_XSAVE_CAPTURED.load(Ordering::Acquire) {
        return;
    }
    if HOST_XSAVE_RESTORED.swap(true, Ordering::AcqRel) {
        return;
    }
    let host_mask = {
        let r = cpu::cpuid(0xD, 0);
        ((r.edx as u64) << 32) | (r.eax as u64)
    };
    let want = e4_restore_xcr0_value(
        HOST_XCR0_SAVED.load(Ordering::Acquire),
        true,
        host_mask,
    );
    let had_osxsave = HOST_OSXSAVE_SAVED.load(Ordering::Acquire) != 0;
    let cr4 = cpu::read_cr4();
    if cr4 & cpu::CR4_OSXSAVE == 0 {
        // SAFETY: OSXSAVE is not CR4-fixed0-forbidden; required for XSETBV.
        // KANI-TARGET: guest-UEFI host OSXSAVE for restore XCR0 (outside Proven Core).
        cpu::write_cr4(cr4 | cpu::CR4_OSXSAVE);
    }
    // SAFETY: CR4.OSXSAVE is set; want is masked to CPUID.0D:0 with x87 set.
    // KANI-TARGET: guest-UEFI restore host XCR0 (outside Proven Core).
    cpu::xsetbv(0, want);
    let after = e4_restore_cr4_osxsave(cpu::read_cr4(), had_osxsave);
    if after != cpu::read_cr4() {
        // SAFETY: OSXSAVE cleared only after XCR0 is the captured value.
        // KANI-TARGET: guest-UEFI restore host CR4.OSXSAVE (outside Proven Core).
        cpu::write_cr4(after);
    }
    serial::write_str("boot: guest-UEFI restore host xcr0=0x");
    write_hex(want);
    serial::write_str(" osxsave=");
    write_dec(u64::from(had_osxsave));
    serial::write_str(" reason=0x");
    write_hex_u32(LAST_EXIT_REASON.load(Ordering::Acquire));
    serial::write_str(" rip=0x");
    write_hex(LAST_GUEST_RIP.load(Ordering::Acquire));
    serial::write_byte(b'\n');
    // Nested Intel 1a93cb8: after ATAPI-OK, E4 Linux `#DF` cr4=0x2060
    // (PAE+MCE+VMXE, no OSFXSR). Keep SSE on the host so E4 copies it.
    let sse = cpu::read_cr4() | cpu::CR4_OSFXSR | cpu::CR4_OSXMMEXCPT;
    if sse != cpu::read_cr4() {
        // SAFETY: OSFXSR/OSXMMEXCPT are not CR4-fixed0-forbidden on this CPU.
        // KANI-TARGET: guest-UEFI restore host OSFXSR for E4 Linux (outside Proven Core).
        cpu::write_cr4(sse);
    }
}

/// XSETBV always VM-exits. Skipping without writing XCR0 leaves XCR0=0,
/// then XSAVES #UD/#GP after INVPCID bits (iron COM2 next after RIP 0x109D).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_xsetbv() -> bool {
    let xcr = *fgpr(2) as u32;
    if !xsetbv_accepts_xcr(xcr) {
        return skip_insn();
    }
    let value = (*fgpr(0) & 0xffff_ffff) | ((*fgpr(3) & 0xffff_ffff) << 32);
    let host_mask = {
        let r = cpu::cpuid(0xD, 0);
        ((r.edx as u64) << 32) | (r.eax as u64)
    };
    // Keep x87|SSE|AVX when the host has them. A later XSETBV must not
    // drop YMM out from under glibc (`6a7e72b1`).
    let v = xsetbv_masked_xcr0(value | (host_mask & XCR0_X87_SSE_AVX), host_mask);
    force_guest_cr4_osxsave();
    // SAFETY: CR4.OSXSAVE is set; v is masked to CPUID.0D:0 with x87 set.
    // KANI-TARGET: guest-UEFI XSETBV XCR0 mask (outside Proven Core).
    cpu::xsetbv(0, v);
    let n = XSETBV_N.fetch_add(1, Ordering::AcqRel);
    if n < 2 {
        // nowait: earlycon share drops blocking writes, which hid the
        // kernel XSETBV on `6a7e72b1`.
        serial::write_str_nowait("boot: guest-UEFI XSETBV xcr0=0x");
        write_hex_nowait(v);
        serial::write_byte_nowait(b'\n');
    }
    skip_insn()
}

/// Guest CR4.OSXSAVE plus an XCR0 glibc can use for x86-64-v3.
///
/// HOST_CR4 is reloaded from the VMCS on every exit. If that field lacks
/// OSXSAVE, host CPUID hides the bit even after `write_cr4`. Set both.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn publish_linux_xsave() {
    let host_mask = {
        let r = cpu::cpuid(0xD, 0);
        ((r.edx as u64) << 32) | (r.eax as u64)
    };
    let xcr0 = linux_guest_xcr0(host_mask);
    let gcr4 = apply_guest_cr4_write(
        ops::vmread(GUEST_CR4).unwrap_or(0) | cpu::CR4_OSFXSR | cpu::CR4_OSXMMEXCPT,
    );
    let _ = ops::vmwrite(GUEST_CR4, gcr4);
    let _ = ops::vmwrite(CR4_READ_SHADOW, guest_cr4_read_shadow(gcr4));
    let hcr4 = ops::vmread(HOST_CR4).unwrap_or(0)
        | cpu::CR4_OSXSAVE
        | cpu::CR4_OSFXSR
        | cpu::CR4_OSXMMEXCPT;
    let _ = ops::vmwrite(HOST_CR4, hcr4);
    let live = cpu::read_cr4();
    if live & (cpu::CR4_OSXSAVE | cpu::CR4_OSFXSR | cpu::CR4_OSXMMEXCPT)
        != (cpu::CR4_OSXSAVE | cpu::CR4_OSFXSR | cpu::CR4_OSXMMEXCPT)
    {
        // SAFETY: these CR4 bits are not fixed0-forbidden on this CPU.
        // KANI-TARGET: RayNu-F publish host OSXSAVE (outside Proven Core).
        cpu::write_cr4(live | cpu::CR4_OSXSAVE | cpu::CR4_OSFXSR | cpu::CR4_OSXMMEXCPT);
    }
    // SAFETY: host CR4.OSXSAVE is set; xcr0 is masked to CPUID.0D:0.
    // KANI-TARGET: RayNu-F publish guest XCR0 (outside Proven Core).
    cpu::xsetbv(0, xcr0);
    serial::write_str("boot: RayNu-F linux xcr0=0x");
    write_hex(xcr0);
    serial::write_line(" (x86-64-v3 usable; not ISO-INSTALL-OK)");
}

/// High-half Linux, RayNu-F EBS handoff, `#PF` deliver, a prior hold, or
/// Windows (`guest_hyperv`) may keep EFER.NXE. Legacy OVMF still strips NXE.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_uefi_linux_allow_efer_nx() -> bool {
    let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
    let high_half_rip = guest_uefi_pf_should_deliver_to_guest(rip);
    let linux_sticky = PF_LINUX_DELIVER.load(Ordering::Acquire) != 0
        || RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire);
    let prev_hold = LINUX_EFER_NX_HOLD.load(Ordering::Acquire);
    let allow = guest_uefi_efer_nx_should_hold(
        high_half_rip,
        linux_sticky,
        prev_hold,
        crate::devices::guest_hyperv::enabled(),
    );
    if allow {
        LINUX_EFER_NX_HOLD.store(true, Ordering::Release);
    }
    guest_uefi_efer_allow_nx(allow)
}

/// CR0.PG does not exit. On every VM-exit, set LMA = LME && PG and match
/// the IA-32e VM-entry control so RDMSR EFER is architectural and the
/// next VMRESUME is legal (KVM vmx_set_efer).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn sync_guest_efer_lma() {
    let cr0 = ops::vmread(GUEST_CR0).unwrap_or(0);
    let efer = ops::vmread(GUEST_IA32_EFER).unwrap_or(0);
    let with = guest_uefi_efer_with_lma_allow_nx(
        efer,
        guest_uefi_cr0_is_paging(cr0),
        guest_uefi_linux_allow_efer_nx(),
    );
    LAST_EFER.store(with, Ordering::Release);
    let lma = (with & GUEST_UEFI_EFER_LMA) != 0;
    if with != efer {
        let _ = ops::vmwrite(GUEST_IA32_EFER, with);
        if lma {
            serial::write_line("boot: guest-UEFI EFER.LMA set (CR0.PG)");
        } else {
            serial::write_line("boot: guest-UEFI EFER.LMA cleared");
        }
    }
    let entry = ops::vmread(VM_ENTRY_CONTROLS).unwrap_or(0);
    let next = guest_uefi_ia32e_entry_ctls(entry, lma);
    if next != entry {
        let _ = ops::vmwrite(VM_ENTRY_CONTROLS, next);
        if lma {
            serial::write_line("boot: guest-UEFI IA-32e entry (EFER.LMA)");
        }
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_rdmsr() -> bool {
    let msr = *fgpr(2) as u32;
    LAST_GUEST_MSR.store(msr, Ordering::Release);
    let mut v = guest_uefi_rdmsr(msr);
    if msr == 0xC000_0080 {
        let cr0 = ops::vmread(GUEST_CR0).unwrap_or(0);
        v = guest_uefi_efer_with_lma_allow_nx(
            v,
            guest_uefi_cr0_is_paging(cr0),
            guest_uefi_linux_allow_efer_nx(),
        );
        LAST_EFER.store(v, Ordering::Release);
    }
    if msr != 0x10 && note_unique_rdmsr(msr) {
        serial::write_str("boot: guest-UEFI RDMSR index=0x");
        write_hex(u64::from(msr));
        serial::write_str(" val=0x");
        write_hex(v);
        serial::write_byte(b'\n');
    }
    if msr == 0x00FE || msr == 0x023F {
        guest_uefi_paint_live_uc_hole_now();
    }
    *fgpr(0) = v as u32 as u64;
    *fgpr(3) = (v >> 32) as u32 as u64;
    b13d7_note_win_rdmsr(msr, v);
    skip_cpuid_msr()
}

#[cfg(target_os = "uefi")]
pub(super) fn note_unique_rdmsr(msr: u32) -> bool {
    let n = MSR_SEEN_N.load(Ordering::Acquire).min(24) as usize;
    for slot in MSR_SEEN.iter().take(n) {
        if slot.load(Ordering::Acquire) == msr {
            return false;
        }
    }
    let i = MSR_SEEN_N.fetch_add(1, Ordering::AcqRel) as usize;
    if i >= 24 {
        return false;
    }
    MSR_SEEN[i].store(msr, Ordering::Release);
    true
}

#[cfg(target_os = "uefi")]
pub(super) fn note_unique_wrmsr(msr: u32) -> bool {
    let n = WRMSR_SEEN_N.load(Ordering::Acquire).min(16) as usize;
    for slot in WRMSR_SEEN.iter().take(n) {
        if slot.load(Ordering::Acquire) == msr {
            return false;
        }
    }
    let i = WRMSR_SEEN_N.fetch_add(1, Ordering::AcqRel) as usize;
    if i >= 16 {
        return false;
    }
    WRMSR_SEEN[i].store(msr, Ordering::Release);
    true
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_uefi_rdmsr(msr: u32) -> u64 {
    if msr == crate::arch::cpu::IA32_FEATURE_CONTROL {
        return GUEST_UEFI_FEATURE_CONTROL_VALUE;
    }
    if let Some(v) = guest_uefi_misc_enable_read(msr) {
        return v;
    }
    if let Some(v) = guest_uefi_mtrr_read(msr) {
        return v;
    }
    if let Some(v) = crate::devices::lapic_virt::rdmsr(msr) {
        return v;
    }
    if crate::devices::guest_hyperv::enabled() {
        if let Some(v) = crate::devices::guest_hyperv::rdmsr(msr) {
            return v;
        }
    }
    match msr_firewall::classify_msr(msr, msr_firewall::MsrAccess::Read) {
        msr_firewall::MsrAction::HostPassthrough => cpu::rdmsr(msr),
        msr_firewall::MsrAction::VmcsEfer => ops::vmread(GUEST_IA32_EFER).unwrap_or(0),
        msr_firewall::MsrAction::VmcsPat => ops::vmread(GUEST_IA32_PAT).unwrap_or(0),
        msr_firewall::MsrAction::VmcsSysenterCs => ops::vmread(GUEST_IA32_SYSENTER_CS).unwrap_or(0),
        msr_firewall::MsrAction::VmcsSysenterEsp => ops::vmread(GUEST_IA32_SYSENTER_ESP).unwrap_or(0),
        msr_firewall::MsrAction::VmcsSysenterEip => ops::vmread(GUEST_IA32_SYSENTER_EIP).unwrap_or(0),
        msr_firewall::MsrAction::VmcsFsBase => ops::vmread(GUEST_FS_BASE).unwrap_or(0),
        msr_firewall::MsrAction::VmcsGsBase => ops::vmread(GUEST_GS_BASE).unwrap_or(0),
        msr_firewall::MsrAction::Shadow => {
            if msr == 0x1B {
                let bsp = 1u64 << 8;
                let v = 0xFEE0_0000 | (1 << 11) | if slot::current_vcpu() == 0 { bsp } else { 0 };
                v
            } else {
                msr_firewall::shadow_read(msr)
            }
        }
        msr_firewall::MsrAction::InjectGp
        | msr_firewall::MsrAction::ReadZero
        | msr_firewall::MsrAction::IgnoreWrite => 0,
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_wrmsr() -> bool {
    let msr = *fgpr(2) as u32;
    LAST_GUEST_MSR.store(msr, Ordering::Release);
    let mut v = (*fgpr(0) & 0xffff_ffff) | ((*fgpr(3) & 0xffff_ffff) << 32);
    if msr == 0xC000_0080 {
        let cr0 = ops::vmread(GUEST_CR0).unwrap_or(0);
        v = guest_uefi_efer_with_lma_allow_nx(
            v,
            guest_uefi_cr0_is_paging(cr0),
            guest_uefi_linux_allow_efer_nx(),
        );
        LAST_EFER.store(v, Ordering::Release);
    }
    if msr != 0x10 && note_unique_wrmsr(msr) {
        serial::write_str("boot: guest-UEFI WRMSR index=0x");
        write_hex(u64::from(msr));
        serial::write_str(" val=0x");
        write_hex(v);
        serial::write_byte(b'\n');
    }
    b13d7_note_win_wrmsr(msr, v);
    if crate::devices::lapic_virt::wrmsr(msr, v).is_some() {
        return skip_cpuid_msr();
    }
    if crate::devices::guest_hyperv::enabled() {
        b13d6_note_win_hv_wrmsr(msr, v);
        if msr == crate::devices::guest_hyperv::HV_MSR_REFERENCE_TSC {
            let host_now = cpu::rdtsc();
            let guest_now = host_now.wrapping_add(ops::vmread(VMCS_TSC_OFFSET).unwrap_or(0));
            match crate::devices::guest_hyperv::ref_tsc_write_plan(
                v,
                host_now,
                guest_now,
                crate::devices::guest_platform::hpet_base_tsc(),
                {
                    let hz = crate::boot::raynu_f_flag::tsc_hz();
                    if hz == 0 {
                        crate::devices::lapic_virt::TSC_HZ_FALLBACK
                    } else {
                        hz
                    }
                },
            ) {
                Ok(None) => return skip_cpuid_msr(),
                Ok(Some((gpa, hdr))) => {
                    let flash = guest_uefi_flash_off(gpa).is_some();
                    let wrote = if !flash {
                        match (
                            guest_uefi_gpa_to_hpa(gpa),
                            guest_uefi_gpa_to_hpa(gpa.wrapping_add(4095)),
                        ) {
                            (Some(hpa), Some(_)) => {
                                // SAFETY: GPA is writable guest RAM, not flash.
                                unsafe {
                                    core::ptr::write_bytes(hpa as *mut u8, 0, 4096);
                                    core::ptr::copy_nonoverlapping(
                                        hdr.as_ptr(),
                                        hpa as *mut u8,
                                        hdr.len(),
                                    );
                                }
                                true
                            }
                            _ => false,
                        }
                    } else {
                        false
                    };
                    if wrote {
                        crate::devices::guest_hyperv::commit_ref_tsc_msr(v);
                    } else {
                        crate::devices::guest_hyperv::commit_ref_tsc_msr(v & !1);
                    }
                    return skip_cpuid_msr();
                }
                Err(()) => return skip_cpuid_msr(),
            }
        }
        if msr == crate::devices::guest_hyperv::HV_MSR_HYPERCALL {
            match crate::devices::guest_hyperv::hypercall_write_plan(v) {
                Ok(None) => return skip_cpuid_msr(),
                Ok(Some(gpa)) => {
                    let flash = guest_uefi_flash_off(gpa).is_some();
                    let wrote = if !flash {
                        match (
                            guest_uefi_gpa_to_hpa(gpa),
                            guest_uefi_gpa_to_hpa(gpa.wrapping_add(15)),
                        ) {
                            (Some(hpa), Some(_)) => {
                                // SAFETY: GPA is writable guest RAM, not flash;
                                // the 16-byte stub stays inside the same page.
                                // KANI-TARGET: Hyper-V hypercall stub GPA write (outside Proven Core).
                                unsafe {
                                    core::ptr::copy_nonoverlapping(
                                        crate::devices::guest_hyperv::HYPERCALL_STUB.as_ptr(),
                                        hpa as *mut u8,
                                        crate::devices::guest_hyperv::HYPERCALL_STUB.len(),
                                    );
                                }
                                true
                            }
                            _ => false,
                        }
                    } else {
                        false
                    };
                    crate::devices::guest_hyperv::hypercall_commit(v, wrote);
                    return skip_cpuid_msr();
                }
                Err(()) => return skip_cpuid_msr(),
            }
        }
        if crate::devices::guest_hyperv::is_synic_page_msr(msr) {
            match crate::devices::guest_hyperv::synic_page_write_plan(msr, v) {
                Ok(None) => return skip_cpuid_msr(),
                Ok(Some(gpa)) => {
                    let flash = guest_uefi_flash_off(gpa).is_some();
                    let wrote = if !flash {
                        match (
                            guest_uefi_gpa_to_hpa(gpa),
                            guest_uefi_gpa_to_hpa(gpa.wrapping_add(4095)),
                        ) {
                            (Some(hpa), Some(_)) => {
                                // SAFETY: GPA is writable guest RAM, not flash.
                                unsafe {
                                    core::ptr::write_bytes(hpa as *mut u8, 0, 4096);
                                }
                                true
                            }
                            _ => false,
                        }
                    } else {
                        false
                    };
                    crate::devices::guest_hyperv::synic_page_commit(msr, v, wrote);
                    return skip_cpuid_msr();
                }
                Err(()) => return skip_cpuid_msr(),
            }
        }
        if crate::devices::guest_hyperv::wrmsr_simple(msr, v).is_some() {
            b13d6_note_win_stimer(msr);
            return skip_cpuid_msr();
        }
    }
    if guest_uefi_misc_enable_write(msr, v) {
        return skip_cpuid_msr();
    }
    if guest_uefi_mtrr_write(msr, v) {
        return skip_cpuid_msr();
    }
    match msr_firewall::classify_msr(msr, msr_firewall::MsrAccess::Write) {
        msr_firewall::MsrAction::VmcsEfer => {
            let _ = ops::vmwrite(GUEST_IA32_EFER, v);
            sync_guest_efer_lma();
        }
        msr_firewall::MsrAction::VmcsPat => {
            let _ = ops::vmwrite(GUEST_IA32_PAT, v);
        }
        msr_firewall::MsrAction::VmcsSysenterCs => {
            let _ = ops::vmwrite(GUEST_IA32_SYSENTER_CS, v);
        }
        msr_firewall::MsrAction::VmcsSysenterEsp => {
            let _ = ops::vmwrite(GUEST_IA32_SYSENTER_ESP, v);
        }
        msr_firewall::MsrAction::VmcsSysenterEip => {
            let _ = ops::vmwrite(GUEST_IA32_SYSENTER_EIP, v);
        }
        msr_firewall::MsrAction::VmcsFsBase => {
            let _ = ops::vmwrite(GUEST_FS_BASE, v);
        }
        msr_firewall::MsrAction::VmcsGsBase => {
            let _ = ops::vmwrite(GUEST_GS_BASE, v);
        }
        msr_firewall::MsrAction::Shadow => msr_firewall::shadow_write(msr, v),
        msr_firewall::MsrAction::HostPassthrough => {
            // SAFETY: firewall allow-list (STAR/LSTAR/CSTAR/SFMASK/KERNEL_GS_BASE/TSC_AUX).
            // `syscall`/`sysret`/`swapgs` read these from hardware, not the VMCS.
            // Nested 8f62fea: silent `_ => {}` left LSTAR=0 → user helper
            // `syscall` at RIP=0 + user RSP → #DF. Mirror launch.rs.
            // KANI-TARGET: guest-UEFI WRMSR HostPassthrough (outside Proven Core).
            cpu::wrmsr(msr, v);
            if guest_uefi_wrmsr_syscall_passthrough(msr) {
                let seen = SYSCALL_WRMSR_LOG_N.fetch_add(1, Ordering::AcqRel);
                if guest_uefi_should_log_syscall_wrmsr(seen) {
                    // nowait: earlycon share hushes write_str (nested 659bb41).
                    serial::write_str_nowait("boot: guest-UEFI linux syscall WRMSR index=0x");
                    write_hex_nowait(u64::from(msr));
                    serial::write_str_nowait(" val=0x");
                    write_hex_nowait(v);
                    serial::write_line_nowait(" (passthrough; not ISO-INSTALL-OK)");
                }
            }
        }
        _ => {}
    }
    skip_cpuid_msr()
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn leave_to_e4() -> ! {
    if crate::arch::host_smp::this_core() != 0 {
        hand_back_to_core0(false);
    }
    let s = slot::current();
    crate::arch::host_smp::enter_lifecycle(s);
    smp_collapse();
    b13d19_disarm_slot(s);
    crate::devices::guest_virtio_net::reset_keep_config();
    crate::devices::guest_virtio_net::reset_msix_slot();
    crate::devices::guest_nvme::reset();
    crate::devices::guest_hyperv::reset();
    crate::devices::guest_e1000e::reset();
    b23_drop_slot(s);
    // The guest in the current slot is done. While another guest is on,
    // the CPU goes to it and this does not return (ADR-022).
    if !guest_sched::on_guest_left() {
        // Another guest is still on. Do not restore host XSAVE and do not
        // enter the stop-idle loop; that loop boots a slot that looks free.
        guest_sched::resume(false);
    }
    crate::arch::host_smp::release_held_if_any();
    restore_host_xsave_after_guest_uefi();
    let vmcs = *SAVED_VMCS.p();
    if vmcs != 0 {
        let _ = ops::vmclear(vmcs);
    }
    let rsp = E4_RSP;
    let rip_cont = E4_RESUME;
    if rsp != 0 && rip_cont != 0 {
        core::arch::asm!(
            "mov rsp, {rsp}",
            "jmp {rip}",
            rsp = in(reg) rsp,
            rip = in(reg) rip_cont,
            options(noreturn),
        );
    }
    loop {
        core::hint::spin_loop();
    }
}
