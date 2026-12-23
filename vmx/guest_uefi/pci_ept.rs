#[allow(unused_imports)]
use super::*;

/// After PEIMs LZMA-decompress into low RAM, patch `cmp bx, 0x1237` there too.
/// Kept for the Stage 43 source gate. Not called: PEI HostBridgeDevId is
/// i440FX `0x1237` (stock QEMU MemMap VGA HOB). Remap would fork the merged
/// `[0, LowMemory)` SystemMemory range. Not two-phase DID in the flash copy.
#[cfg(target_os = "uefi")]
#[allow(dead_code)]
pub(super) unsafe fn maybe_remap_guest_ram() {
    if RAM_REMAP_N.load(Ordering::Acquire) > 0 {
        return;
    }
    let tries = RAM_REMAP_TRIES.fetch_add(1, Ordering::AcqRel);
    if tries >= 8 {
        return;
    }
    let hpa = RAM_HPA.load(Ordering::Acquire);
    if hpa == 0 {
        return;
    }
    // SAFETY: exclusive guest-UEFI 32 MiB RAM slab; firmware is halted in VMX.
    // KANI-TARGET: remap decompressed OVMF in guest RAM (outside Proven Core).
    let n = crate::boot::ovmf_esp::remap_i440fx_did_imm(core::slice::from_raw_parts_mut(
        hpa as *mut u8,
        GUEST_UEFI_LOW_RAM_BYTES as usize,
    ));
    if n > 0 {
        RAM_REMAP_N.store(n, Ordering::Release);
        serial::write_str("boot: guest-UEFI ram remap i440FX DID->virtio n=");
        write_dec(n as u64);
        serial::write_byte(b'\n');
    } else if tries == 0 {
        serial::write_line("boot: guest-UEFI ram remap i440FX DID->virtio n=0");
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_pci(port: u16, is_in: bool, size: u8) {
    if port == 0xCF8 {
        if is_in {
            let mask = if size == 1 {
                0xffu64
            } else if size == 2 {
                0xffff
            } else {
                0xffff_ffff
            };
            let v = u64::from(crate::devices::ide_cdrom::pci_read_addr());
            *fgpr(0) = (*fgpr(0) & !mask) | (v & mask);
        } else {
            let addr = *fgpr(0) as u32;
            crate::devices::ide_cdrom::pci_write_addr(addr);
            crate::devices::guest_platform::pci_write_addr(addr);
            crate::devices::guest_virtio_blk::pci_write_addr(addr);
            crate::devices::guest_virtio_net::pci_write_addr(addr);
            crate::devices::guest_nvme::pci_write_addr(addr);
            crate::devices::guest_e1000e::pci_write_addr(addr);
            LAST_CF8.store(addr, Ordering::Release);
            if (addr & 0x8000_0000) != 0 {
                LAST_CF8_EN.store(addr, Ordering::Release);
                if crate::devices::ide_cdrom::pci_addr_selects_cd(addr) {
                    LAST_CF8_IDE.store(addr, Ordering::Release);
                }
            }
            note_pci_cf8(addr);
        }
        return;
    }
    if crate::devices::ide_cdrom::is_pci_data_port(port) {
        if is_in {
            let mask = if size == 1 {
                0xffu64
            } else if size == 2 {
                0xffff
            } else {
                0xffff_ffff
            };
            let v = if let Some(p) = crate::devices::guest_platform::pci_read_data(port, size) {
                u64::from(p)
            } else if crate::devices::guest_virtio_net::pci_selects(
                crate::devices::ide_cdrom::pci_read_addr(),
            ) {
                u64::from(crate::devices::guest_virtio_net::pci_read_data(port, size))
            } else if crate::devices::guest_virtio_blk::pci_addr_selects_owned(
                crate::devices::guest_virtio_blk::pci_read_addr(),
            ) {
                u64::from(crate::devices::guest_virtio_blk::pci_read_data(port, size))
            } else if crate::devices::guest_nvme::pci_selects(
                crate::devices::guest_nvme::pci_read_addr(),
            ) {
                u64::from(crate::devices::guest_nvme::pci_read_data(port, size))
            } else if crate::devices::guest_e1000e::pci_selects(
                crate::devices::guest_e1000e::pci_read_addr(),
            ) {
                u64::from(crate::devices::guest_e1000e::pci_read_data(port, size))
            } else {
                u64::from(crate::devices::ide_cdrom::pci_read_data(port, size))
            };
            *fgpr(0) = (*fgpr(0) & !mask) | (v & mask);
            let cfg = crate::devices::ide_cdrom::pci_read_addr()
                | u32::from(port.wrapping_sub(0xCFC) & 3);
            trace_pci_cfg(cfg, v as u32, size, false);
        } else {
            crate::devices::guest_platform::pci_write_data(port, size, *fgpr(0) as u32);
            crate::devices::ide_cdrom::pci_write_data(port, size, *fgpr(0) as u32);
            crate::devices::guest_virtio_blk::pci_write_data(port, size, *fgpr(0) as u32);
            crate::devices::guest_virtio_net::pci_write_data(port, size, *fgpr(0) as u32);
            crate::devices::guest_nvme::pci_write_data(port, size, *fgpr(0) as u32);
            crate::devices::guest_e1000e::pci_write_data(port, size, *fgpr(0) as u32);
            let cfg = crate::devices::ide_cdrom::pci_read_addr()
                | u32::from(port.wrapping_sub(0xCFC) & 3);
            trace_pci_cfg(cfg, *fgpr(0) as u32, size, true);
            // virtio BAR trap over scratch: OVMF/Linux BAR0 write onto the
            // 0x80000000 UC 2MiB leaf must unmap 4K so MMIO EPT-traps.
            let bar_off = crate::devices::guest_platform::pci_cfg_offset(
                crate::devices::guest_virtio_blk::pci_read_addr(),
                port,
            );
            if (bar_off & 0xFC) == 0x10 || (bar_off & 0xFC) == 0x14 || (bar_off & 0xFC) == 0x1C {
                ept_trap_programmed_virtio_bars();
            }
        }
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn merge_mmio_gpr(old: u64, val: u64, size: u8, zero_ext: bool, sign_ext: bool) -> u64 {
    if sign_ext {
        return match size {
            1 => val as i8 as i64 as u64,
            2 => val as i16 as i64 as u64,
            4 => val as i32 as i64 as u64,
            _ => val,
        };
    }
    if zero_ext {
        return match size {
            1 => val & 0xff,
            2 => val & 0xffff,
            4 => val & 0xffff_ffff,
            _ => val,
        };
    }
    match size {
        1 => (old & !0xff) | (val & 0xff),
        2 => (old & !0xffff) | (val & 0xffff),
        4 => val & 0xffff_ffff,
        _ => val,
    }
}

/// Decode BAR/IOAPIC/xAPIC MMIO. If VMCS length is 0 or longer than the
/// peek, retry with [`virtio_mmio_retry_decode_len`] so Linux `ioread`
/// (`"=r"`) is not an EAX guess. linux MMIO decode retry.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn decode_mmio_or_retry(
    buf: &[u8],
    n: usize,
    insn_len: u64,
) -> Option<crate::devices::guest_virtio_blk::MmioInsn> {
    let slice = &buf[..n];
    if let Some(op) =
        crate::devices::guest_virtio_blk::decode_mmio_insn(slice, insn_len as usize)
    {
        return Some(op);
    }
    let cap = virtio_mmio_retry_decode_len(n, insn_len);
    if cap == 0 {
        return None;
    }
    let op = crate::devices::guest_virtio_blk::decode_mmio_insn(slice, cap as usize)?;
    let ar = ops::vmread(GUEST_CS_ACCESS_RIGHTS).unwrap_or(0);
    let long64 = guest_uefi_cs_ar_is_long(ar);
    let skip = crate::devices::guest_virtio_blk::mmio_decoded_len(slice, long64)
        .map(|d| d as u64)
        .filter(|d| *d >= 1 && *d <= 15)
        .unwrap_or(cap);
    MMIO_INSN_LEN.store(skip, Ordering::Relaxed);
    Some(op)
}

/// Trap-and-emulate virtio-pci BAR MMIO (product ISO queues only).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_virtio_bar_ept(gpa: u64, qual: u64) -> bool {
    let is_write = (qual & 2) != 0;
    let Some(bar) = crate::devices::guest_virtio_blk::mmio_bar_base_for_gpa(gpa) else {
        return false;
    };
    // Iron 80c70e9f: Linux enumerated 1af4:1041, then the first MMIO on
    // 0xFE003000 returned false here (reason=0x30) and Stage 46 held the
    // guest. The net BAR now resolves, so this access is emulated.
    if crate::devices::guest_virtio_net::covers(gpa) {
        static NET_MMIO: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
        if !NET_MMIO.swap(true, Ordering::AcqRel) {
            serial::write_line_nowait(
                "boot: M8.9 virtio-net MMIO (guest keeps running; not ISO-INSTALL-OK)",
            );
        }
    }
    let linux = guest_uefi_linux_guest_active(
        serial::linux_earlycon_share(),
        guest_uefi_pf_should_deliver_to_guest(ops::vmread(GUEST_RIP).unwrap_or(0)),
        PF_LINUX_DELIVER.load(Ordering::Acquire) != 0,
    );
    if guest_uefi_linux_virtio_mmio_raises_pit(
        linux,
        crate::devices::ide_cdrom::product_iso_window_armed(),
        crate::devices::guest_virtio_blk::virtio_needs_pit_over_uart(),
    ) {
        if raise_pit_for_jiffies() {
            linux_prefer_pit_during_apk();
        }
    }
    if guest_uefi_virtio_mmio_polls_lapic(
        linux,
        crate::devices::ide_cdrom::product_iso_window_armed(),
    ) {
        let _ = crate::devices::lapic_virt::poll_timer_expiry();
    }
    static HIT_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
    let n = HIT_N.fetch_add(1, Ordering::AcqRel);
    LAST_VIRTIO_MMIO_TSC.store(guest_sched::guest_tsc(cpu::rdtsc()), Ordering::Release);
    LAST_VIRTIO_MMIO_HIT.store(n.saturating_add(1), Ordering::Release);
    let off = gpa.wrapping_sub(bar);
    if guest_uefi_virtio_stall_dump_reset_on_notify(off, is_write) {
        if VIRTIO_STALL_DUMPED.swap(false, Ordering::AcqRel) {
            VIRTIO_STALL_PIT_HOLD_LOG.store(false, Ordering::Release);
            VIRTIO_STALL_PIT_HOLD_TSC.store(0, Ordering::Release);
            VIRTIO_STALL_DUMP_TSC.store(0, Ordering::Release);
            VIRTIO_STALL_PROBE_STEP.store(0, Ordering::Release);
            VIRTIO_STALL_FROZEN_N.store(0, Ordering::Release);
            VIRTIO_STALL_FROZEN_HITS.store(0, Ordering::Release);
            serial::write_line_nowait(
                "boot: guest-UEFI virtio stall dump notify reset (apk harvest; not ISO-INSTALL-OK)",
            );
        }
    }
    let overlay = crate::devices::guest_serial_answer::apk_media_mounted();
    static LAST_KICK_LINE_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
    let now = cpu::rdtsc();
    let kick_due = guest_uefi_virtio_mmio_kick_line_due(
        now,
        LAST_KICK_LINE_TSC.load(Ordering::Acquire),
        VIRTIO_MMIO_KICK_LINE_MIN_TSC,
    );
    // After the installer is up, these lines share COM2 with urwid and
    // scroll the language screen off. The early probe lines stay.
    let handoff = RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire);
    let off16 = (gpa.wrapping_sub(bar)) as u16;
    let installer_quiet = guest_uefi_installer_console_quiet(handoff, n);
    if !guest_uefi_virtio_mmio_notify_quiet(handoff, n, off16)
        && !installer_quiet
        && guest_uefi_virtio_mmio_heartbeat_kick(n, off16, overlay, kick_due)
    {
        LAST_KICK_LINE_TSC.store(now, Ordering::Release);
        serial::write_str_nowait("boot: guest-UEFI virtio MMIO gpa=0x");
        write_hex_nowait(gpa);
        serial::write_str_nowait(" off=0x");
        write_hex_nowait(gpa.wrapping_sub(bar));
        serial::write_str_nowait(" wr=");
        write_dec_nowait(u64::from(is_write));
        if n >= 32 {
            serial::write_str_nowait(" n=");
            write_dec_nowait(u64::from(n) + 1);
        }
        serial::write_byte_nowait(b'\n');
    }
    let mut buf = [0u8; 16];
    let (n, insn_len) = copy_mmio_insn(&mut buf);
    let Some(op) = decode_mmio_or_retry(&buf, n, insn_len) else {
        static FAIL_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
        if FAIL_N.fetch_add(1, Ordering::AcqRel) < 8 {
            serial::write_str_nowait("boot: guest-UEFI virtio MMIO decode fail gpa=0x");
            write_hex_nowait(gpa);
            serial::write_str_nowait(" n=");
            write_dec_nowait(n as u64);
            serial::write_str_nowait(" len=");
            write_dec_nowait(insn_len);
            serial::write_byte_nowait(b'\n');
        }
        let skip = virtio_mmio_eax_fallback_len(linux, n, insn_len);
        if skip != 0 {
            if FAIL_N.load(Ordering::Acquire) <= 8 {
                serial::write_line_nowait(
                    "boot: guest-UEFI virtio MMIO eax fallback (not ISO-INSTALL-OK)",
                );
            }
            MMIO_INSN_LEN.store(skip, Ordering::Relaxed);
            let sz = virtio_mmio_eax_fallback_size((gpa.wrapping_sub(bar)) as u16);
            if is_write {
                crate::devices::guest_virtio_blk::mmio_write_at(gpa, sz, cr_gpr(0));
                let wrote = crate::devices::guest_virtio_blk::drain_queue(guest_uefi_gpa_to_hpa);
                if wrote != 0 {
                    serial::write_str("boot: Stage 46 virtio-blk OUT bytes=");
                    write_dec(u64::from(wrote));
                    serial::write_line(" (not ISO-INSTALL-OK)");
                }
                if let Some(n) = crate::devices::guest_virtio_blk::take_iso_read_note() {
                    serial::write_str("boot: Stage 46 virtio-iso IN bytes=");
                    write_dec(n);
                    serial::write_line(" (not ISO-INSTALL-OK)");
                }
                if !guest_uefi_host_hypervisor_present()
                    && crate::devices::guest_virtio_blk::take_iso_install_ok()
                {
                    serial::write_line_nowait(crate::mgmt::iso_install::M7_ISO_INSTALL_OK_MARKER);
                }
            } else {
                if guest_uefi_virtio_drain_on_isr(false) {
                    drain_virtio_product_iso();
                }
                let mem = crate::devices::guest_virtio_blk::mmio_read_at(gpa, sz);
                set_cr_gpr(0, mem);
            }
            return skip_insn();
        }
        return false;
    };
    if crate::devices::guest_virtio_blk::mmio_alu_is_hint(op.alu) {
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_sse(op.alu) {
        if op.is_write {
            crate::devices::guest_virtio_blk::mmio_write_sse_at(gpa, mmio_xmm_in(op.reg), op.size);
            let wrote = crate::devices::guest_virtio_blk::drain_queue(guest_uefi_gpa_to_hpa);
            if wrote != 0 {
                serial::write_str("boot: Stage 46 virtio-blk OUT bytes=");
                write_dec(u64::from(wrote));
                serial::write_line(" (not ISO-INSTALL-OK)");
            }
            if let Some(n) = crate::devices::guest_virtio_blk::take_iso_read_note() {
                serial::write_str("boot: Stage 46 virtio-iso IN bytes=");
                write_dec(n);
                serial::write_line(" (not ISO-INSTALL-OK)");
            }
            if !guest_uefi_host_hypervisor_present()
                && crate::devices::guest_virtio_blk::take_iso_install_ok()
            {
                serial::write_line_nowait(crate::mgmt::iso_install::M7_ISO_INSTALL_OK_MARKER);
            }
        } else {
            let mem = crate::devices::guest_virtio_blk::mmio_read_sse_at(gpa, op.size);
            mmio_xmm_out(
                op.reg,
                crate::devices::guest_virtio_blk::mmio_sse_from_mem(mem, op.size),
            );
        }
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_string(op.alu) {
        let ept_write = is_write;
        let Some(done) = mmio_string_step(
            op,
            ept_write,
            || crate::devices::guest_virtio_blk::mmio_read_at(gpa, op.size),
            |val| crate::devices::guest_virtio_blk::mmio_write_at(gpa, op.size, val),
            gpa,
        ) else {
            return false;
        };
        let bar_write = crate::devices::guest_virtio_blk::mmio_alu_is_stos(op.alu)
            || (crate::devices::guest_virtio_blk::mmio_alu_is_movs(op.alu) && ept_write);
        if bar_write {
            let wrote = crate::devices::guest_virtio_blk::drain_queue(guest_uefi_gpa_to_hpa);
            if wrote != 0 {
                serial::write_str("boot: Stage 46 virtio-blk OUT bytes=");
                write_dec(u64::from(wrote));
                serial::write_line(" (not ISO-INSTALL-OK)");
            }
            if let Some(n) = crate::devices::guest_virtio_blk::take_iso_read_note() {
                serial::write_str("boot: Stage 46 virtio-iso IN bytes=");
                write_dec(n);
                serial::write_line(" (not ISO-INSTALL-OK)");
            }
            if !guest_uefi_host_hypervisor_present()
                && crate::devices::guest_virtio_blk::take_iso_install_ok()
            {
                serial::write_line_nowait(crate::mgmt::iso_install::M7_ISO_INSTALL_OK_MARKER);
            }
        }
        if done {
            return skip_insn();
        }
        return true;
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_push(op.alu) {
        let size = mmio_stack_op_size(op);
        let val = crate::devices::guest_virtio_blk::mmio_read_at(gpa, size);
        if !mmio_stack_push(val, size) {
            return false;
        }
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_pop(op.alu) {
        let size = mmio_stack_op_size(op);
        let Some(val) = mmio_stack_pop(size) else {
            return false;
        };
        crate::devices::guest_virtio_blk::mmio_write_at(gpa, size, val);
        let wrote = crate::devices::guest_virtio_blk::drain_queue(guest_uefi_gpa_to_hpa);
        if wrote != 0 {
            serial::write_str("boot: Stage 46 virtio-blk OUT bytes=");
            write_dec(u64::from(wrote));
            serial::write_line(" (not ISO-INSTALL-OK)");
        }
        if let Some(n) = crate::devices::guest_virtio_blk::take_iso_read_note() {
            serial::write_str("boot: Stage 46 virtio-iso IN bytes=");
            write_dec(n);
            serial::write_line(" (not ISO-INSTALL-OK)");
        }
        if !guest_uefi_host_hypervisor_present()
            && crate::devices::guest_virtio_blk::take_iso_install_ok()
        {
            serial::write_line_nowait(crate::mgmt::iso_install::M7_ISO_INSTALL_OK_MARKER);
        }
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_call(op.alu)
        || crate::devices::guest_virtio_blk::mmio_alu_is_jmp(op.alu)
    {
        let size = mmio_stack_op_size(op);
        let target = crate::devices::guest_virtio_blk::mmio_read_at(gpa, size);
        if !mmio_near_xfer(
            op,
            target,
            crate::devices::guest_virtio_blk::mmio_alu_is_call(op.alu),
        ) {
            return false;
        }
        return true;
    }
    if op.xchg {
        let oldr = mmio_gpr_in(op);
        let oldm = crate::devices::guest_virtio_blk::mmio_read_at(gpa, op.size);
        crate::devices::guest_virtio_blk::mmio_write_at(gpa, op.size, oldr);
        mmio_gpr_out(op, oldm);
        let wrote = crate::devices::guest_virtio_blk::drain_queue(guest_uefi_gpa_to_hpa);
        if wrote != 0 {
            serial::write_str("boot: Stage 46 virtio-blk OUT bytes=");
            write_dec(u64::from(wrote));
            serial::write_line(" (not ISO-INSTALL-OK)");
        }
        if let Some(n) = crate::devices::guest_virtio_blk::take_iso_read_note() {
            serial::write_str("boot: Stage 46 virtio-iso IN bytes=");
            write_dec(n);
            serial::write_line(" (not ISO-INSTALL-OK)");
        }
        if !guest_uefi_host_hypervisor_present()
            && crate::devices::guest_virtio_blk::take_iso_install_ok()
        {
            serial::write_line_nowait(crate::mgmt::iso_install::M7_ISO_INSTALL_OK_MARKER);
        }
        return skip_insn();
    }
    if op.atomic != 0 {
        let cur = crate::devices::guest_virtio_blk::mmio_read_at(gpa, op.size);
        if let Some(val) = mmio_apply_atomic(op, cur) {
            crate::devices::guest_virtio_blk::mmio_write_at(gpa, op.size, val);
            let wrote = crate::devices::guest_virtio_blk::drain_queue(guest_uefi_gpa_to_hpa);
            if wrote != 0 {
                serial::write_str("boot: Stage 46 virtio-blk OUT bytes=");
                write_dec(u64::from(wrote));
                serial::write_line(" (not ISO-INSTALL-OK)");
            }
            if let Some(n) = crate::devices::guest_virtio_blk::take_iso_read_note() {
                serial::write_str("boot: Stage 46 virtio-iso IN bytes=");
                write_dec(n);
                serial::write_line(" (not ISO-INSTALL-OK)");
            }
            if !guest_uefi_host_hypervisor_present()
                && crate::devices::guest_virtio_blk::take_iso_install_ok()
            {
                serial::write_line_nowait(crate::mgmt::iso_install::M7_ISO_INSTALL_OK_MARKER);
            }
        }
        return skip_insn();
    }
    if op.cc != 0 {
        let cur = crate::devices::guest_virtio_blk::mmio_read_at(gpa, op.size);
        if let Some(val) = mmio_apply_cc(op, cur) {
            crate::devices::guest_virtio_blk::mmio_write_at(gpa, op.size, val);
            let wrote = crate::devices::guest_virtio_blk::drain_queue(guest_uefi_gpa_to_hpa);
            if wrote != 0 {
                serial::write_str("boot: Stage 46 virtio-blk OUT bytes=");
                write_dec(u64::from(wrote));
                serial::write_line(" (not ISO-INSTALL-OK)");
            }
            if let Some(n) = crate::devices::guest_virtio_blk::take_iso_read_note() {
                serial::write_str("boot: Stage 46 virtio-iso IN bytes=");
                write_dec(n);
                serial::write_line(" (not ISO-INSTALL-OK)");
            }
            if !guest_uefi_host_hypervisor_present()
                && crate::devices::guest_virtio_blk::take_iso_install_ok()
            {
                serial::write_line_nowait(crate::mgmt::iso_install::M7_ISO_INSTALL_OK_MARKER);
            }
        }
        return skip_insn();
    }
    if op.test || op.cmp {
        let cur = crate::devices::guest_virtio_blk::mmio_read_at(gpa, op.size);
        if mmio_apply_test_cmp(op, cur) {
            return skip_insn();
        }
    }
    if op.bt != 0 {
        let cur = crate::devices::guest_virtio_blk::mmio_read_at(gpa, op.size);
        let val = mmio_apply_bt(op, cur);
        if op.is_write {
            crate::devices::guest_virtio_blk::mmio_write_at(gpa, op.size, val);
            let wrote = crate::devices::guest_virtio_blk::drain_queue(guest_uefi_gpa_to_hpa);
            if wrote != 0 {
                serial::write_str("boot: Stage 46 virtio-blk OUT bytes=");
                write_dec(u64::from(wrote));
                serial::write_line(" (not ISO-INSTALL-OK)");
            }
            if let Some(n) = crate::devices::guest_virtio_blk::take_iso_read_note() {
                serial::write_str("boot: Stage 46 virtio-iso IN bytes=");
                write_dec(n);
                serial::write_line(" (not ISO-INSTALL-OK)");
            }
            if !guest_uefi_host_hypervisor_present()
                && crate::devices::guest_virtio_blk::take_iso_install_ok()
            {
                serial::write_line_nowait(crate::mgmt::iso_install::M7_ISO_INSTALL_OK_MARKER);
            }
        }
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_div_pair(op.alu) {
        let cur = crate::devices::guest_virtio_blk::mmio_read_at(gpa, op.size);
        if mmio_div_pair_commit(op, cur) {
            return skip_insn();
        }
        return inject_mmio_div_de();
    }
    if op.alu != 0 && (op.alu_reg_left || !op.is_write) {
        let cur = crate::devices::guest_virtio_blk::mmio_read_at(gpa, op.size);
        let val = mmio_alu_result(op, cur);
        if !crate::devices::guest_virtio_blk::mmio_alu_is_mul_pair(op.alu) {
            mmio_gpr_out(op, val);
        }
        return skip_insn();
    }
    if op.is_write != is_write {
        return false;
    }
    if is_write {
        let val = if op.alu != 0 {
            let cur = crate::devices::guest_virtio_blk::mmio_read_at(gpa, op.size);
            mmio_alu_result(op, cur)
        } else if op.has_imm {
            op.imm
        } else {
            mmio_gpr_in(op)
        };
        crate::devices::guest_virtio_blk::mmio_write_at(gpa, op.size, val);
        let wrote = crate::devices::guest_virtio_blk::drain_queue(guest_uefi_gpa_to_hpa);
        if wrote != 0 {
            serial::write_str("boot: Stage 46 virtio-blk OUT bytes=");
            write_dec(u64::from(wrote));
            serial::write_line(" (not ISO-INSTALL-OK)");
        }
        if let Some(n) = crate::devices::guest_virtio_blk::take_iso_read_note() {
            serial::write_str("boot: Stage 46 virtio-iso IN bytes=");
            write_dec(n);
            serial::write_line(" (not ISO-INSTALL-OK)");
        }
        if !guest_uefi_host_hypervisor_present()
            && crate::devices::guest_virtio_blk::take_iso_install_ok()
        {
            serial::write_line_nowait(crate::mgmt::iso_install::M7_ISO_INSTALL_OK_MARKER);
        }
    } else {
        if guest_uefi_virtio_drain_on_isr(false) {
            drain_virtio_product_iso();
        }
        let val = crate::devices::guest_virtio_blk::mmio_read_at(gpa, op.size);
        mmio_gpr_out(op, val);
    }
    skip_insn()
}

/// Latch Linux IOAPIC pin-2 writes so leftover firmware GSI 2 does not count.
#[cfg(target_os = "uefi")]
pub(super) fn ioapic_linux_write(off: u16, val: u32, linux: bool) {
    crate::devices::guest_irq::ioapic_write(off, val);
    if linux {
        crate::devices::guest_irq::note_linux_ioapic_write(off);
    }
    if (off & 0xff) == 0x10 && b13d6_win_post_ebs() {
        let sel = crate::devices::guest_irq::ioapic_read(0) as u8;
        b13d8_note_win_ioapic(sel, val, true);
    }
}

#[cfg(target_os = "uefi")]
fn ioapic_read_d8(off: u16) -> u32 {
    let val = crate::devices::guest_irq::ioapic_read(off);
    if (off & 0xff) == 0x10 && b13d6_win_post_ebs() {
        let sel = crate::devices::guest_irq::ioapic_read(0) as u8;
        b13d8_note_win_ioapic(sel, val, false);
    }
    val
}

/// Trap-and-emulate IOAPIC MMIO (product ISO only).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_ioapic_ept(gpa: u64, qual: u64) -> bool {
    b13d6_note_win_hit(&B13D6_HIT_IOAPIC, "ioapic");
    let is_write = (qual & 2) != 0;
    let off = (gpa.wrapping_sub(crate::devices::guest_irq::IOAPIC_GPA)) as u16;
    let linux = guest_uefi_linux_guest_active(
        serial::linux_earlycon_share(),
        guest_uefi_pf_should_deliver_to_guest(ops::vmread(GUEST_RIP).unwrap_or(0)),
        PF_LINUX_DELIVER.load(Ordering::Acquire) != 0,
    );
    let mut buf = [0u8; 16];
    let (n, insn_len) = copy_mmio_insn(&mut buf);
    let Some(op) = decode_mmio_or_retry(&buf, n, insn_len) else {
        // IOAPIC decode fail nowait (share hushes write_str).
        static FAIL_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
        if FAIL_N.fetch_add(1, Ordering::AcqRel) < 8 {
            serial::write_str_nowait("boot: guest-UEFI IOAPIC decode fail gpa=0x");
            write_hex_nowait(gpa);
            serial::write_str_nowait(" n=");
            write_dec_nowait(n as u64);
            serial::write_str_nowait(" len=");
            write_dec_nowait(insn_len);
            serial::write_byte_nowait(b'\n');
        }
        let skip = virtio_mmio_eax_fallback_len(linux, n, insn_len);
        if skip != 0 {
            MMIO_INSN_LEN.store(skip, Ordering::Relaxed);
            if is_write {
                ioapic_linux_write(off, cr_gpr(0) as u32, linux);
            } else {
                set_cr_gpr(0, u64::from(ioapic_read_d8(off)));
            }
            return skip_insn();
        }
        return skip_insn();
    };
    if crate::devices::guest_virtio_blk::mmio_alu_is_hint(op.alu) {
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_sse(op.alu) {
        if op.is_write {
            ioapic_linux_write(off, mmio_xmm_in(op.reg) as u32, linux);
        } else {
            let mem = u128::from(ioapic_read_d8(off));
            mmio_xmm_out(
                op.reg,
                crate::devices::guest_virtio_blk::mmio_sse_from_mem(mem, op.size.min(4)),
            );
        }
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_string(op.alu) {
        let Some(done) = mmio_string_step(
            op,
            is_write,
            || u64::from(ioapic_read_d8(off)),
            |val| ioapic_linux_write(off, val as u32, linux),
            gpa,
        ) else {
            return skip_insn();
        };
        if done {
            return skip_insn();
        }
        return true;
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_push(op.alu) {
        let size = mmio_stack_op_size(op);
        let val = u64::from(ioapic_read_d8(off));
        if !mmio_stack_push(val, size) {
            return skip_insn();
        }
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_pop(op.alu) {
        let size = mmio_stack_op_size(op);
        if let Some(val) = mmio_stack_pop(size) {
            ioapic_linux_write(off, val as u32, linux);
        }
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_call(op.alu)
        || crate::devices::guest_virtio_blk::mmio_alu_is_jmp(op.alu)
    {
        let target = u64::from(ioapic_read_d8(off));
        if !mmio_near_xfer(
            op,
            target,
            crate::devices::guest_virtio_blk::mmio_alu_is_call(op.alu),
        ) {
            return skip_insn();
        }
        return true;
    }
    if op.xchg {
        let oldr = mmio_gpr_in(op);
        let oldm = u64::from(ioapic_read_d8(off));
        ioapic_linux_write(off, oldr as u32, linux);
        mmio_gpr_out(op, oldm);
        return skip_insn();
    }
    if op.atomic != 0 {
        let cur = u64::from(ioapic_read_d8(off));
        if let Some(val) = mmio_apply_atomic(op, cur) {
            ioapic_linux_write(off, val as u32, linux);
        }
        return skip_insn();
    }
    if op.cc != 0 {
        let cur = u64::from(ioapic_read_d8(off));
        if let Some(val) = mmio_apply_cc(op, cur) {
            ioapic_linux_write(off, val as u32, linux);
        }
        return skip_insn();
    }
    if op.test || op.cmp {
        let cur = u64::from(ioapic_read_d8(off));
        if mmio_apply_test_cmp(op, cur) {
            return skip_insn();
        }
    }
    if op.bt != 0 {
        let cur = u64::from(ioapic_read_d8(off));
        let val = mmio_apply_bt(op, cur);
        if op.is_write {
            ioapic_linux_write(off, val as u32, linux);
        }
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_div_pair(op.alu) {
        let cur = u64::from(ioapic_read_d8(off));
        if mmio_div_pair_commit(op, cur) {
            return skip_insn();
        }
        return inject_mmio_div_de();
    }
    if op.alu != 0 && (op.alu_reg_left || !op.is_write) {
        let cur = u64::from(ioapic_read_d8(off));
        let val = mmio_alu_result(op, cur);
        if !crate::devices::guest_virtio_blk::mmio_alu_is_mul_pair(op.alu) {
            mmio_gpr_out(op, val);
        }
        return skip_insn();
    }
    if op.is_write != is_write {
        return skip_insn();
    }
    if is_write {
        let val = if op.alu != 0 {
            let cur = u64::from(ioapic_read_d8(off));
            mmio_alu_result(op, cur)
        } else if op.has_imm {
            op.imm
        } else {
            mmio_gpr_in(op)
        };
        ioapic_linux_write(off, val as u32, linux);
    } else {
        let val = u64::from(ioapic_read_d8(off));
        mmio_gpr_out(op, val);
    }
    skip_insn()
}

/// Trap-and-emulate local APIC MMIO (product ISO 4 KiB hole).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_xapic_ept(gpa: u64, qual: u64) -> bool {
    if crate::devices::lapic_virt::mmio_access(gpa, false, 0).is_none() {
        return false;
    }
    b13d6_note_win_hit(&B13D6_HIT_XAPIC, "xapic");
    let is_write = (qual & 2) != 0;
    let mut buf = [0u8; 16];
    let (n, insn_len) = copy_mmio_insn(&mut buf);
    let Some(op) = decode_mmio_or_retry(&buf, n, insn_len)
    else {
        static FAIL_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
        if FAIL_N.fetch_add(1, Ordering::AcqRel) < 8 {
            serial::write_str("boot: guest-UEFI xAPIC MMIO decode fail gpa=0x");
            write_hex(gpa);
            serial::write_str(" insn=");
            let show = n.min(8);
            let mut i = 0usize;
            while i < show {
                write_hex_u8(buf[i]);
                i += 1;
            }
            serial::write_str(" n=");
            write_dec(n as u64);
            serial::write_str(" len=");
            write_dec(insn_len);
            serial::write_byte(b'\n');
        }
        if xapic_fetch_miss_eax_fallback(n, insn_len) {
            if is_write {
                let val = cr_gpr(0) as u32;
                let _ = crate::devices::lapic_virt::mmio_access(gpa, true, val);
            } else {
                let mem = crate::devices::lapic_virt::mmio_access(gpa, false, 0)
                    .and_then(|v| v)
                    .unwrap_or(0);
                set_cr_gpr(0, u64::from(mem));
            }
            if FAIL_N.load(Ordering::Acquire) <= 8 {
                serial::write_line("boot: guest-UEFI xAPIC MMIO eax fallback (not ISO-INSTALL-OK)");
            }
            if skip_insn() {
                return true;
            }
            let skip = xapic_eax_fallback_skip_len(insn_len);
            if skip != 0 {
                let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
                return ops::vmwrite(GUEST_RIP, rip.wrapping_add(skip)).is_ok();
            }
        }
        serial::write_str_nowait("boot: guest-UEFI xAPIC decode fail stop gpa=0x");
        write_hex_nowait(gpa);
        serial::write_str_nowait(" len=");
        write_dec_nowait(insn_len);
        serial::write_byte_nowait(b'\n');
        return false;
    };
    if crate::devices::guest_virtio_blk::mmio_alu_is_hint(op.alu) {
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_sse(op.alu) {
        if op.is_write {
            let _ = crate::devices::lapic_virt::mmio_access(gpa, true, mmio_xmm_in(op.reg) as u32);
        } else {
            let mem = u128::from(
                crate::devices::lapic_virt::mmio_access(gpa, false, 0)
                    .and_then(|v| v)
                    .unwrap_or(0),
            );
            mmio_xmm_out(
                op.reg,
                crate::devices::guest_virtio_blk::mmio_sse_from_mem(mem, op.size.min(4)),
            );
        }
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_string(op.alu) {
        let Some(done) = mmio_string_step(
            op,
            is_write,
            || {
                u64::from(
                    crate::devices::lapic_virt::mmio_access(gpa, false, 0)
                        .and_then(|v| v)
                        .unwrap_or(0),
                )
            },
            |val| {
                let _ = crate::devices::lapic_virt::mmio_access(gpa, true, val as u32);
            },
            gpa,
        ) else {
            return false;
        };
        if done {
            return skip_insn();
        }
        return true;
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_push(op.alu) {
        let size = mmio_stack_op_size(op);
        let val = u64::from(
            crate::devices::lapic_virt::mmio_access(gpa, false, 0)
                .and_then(|v| v)
                .unwrap_or(0),
        );
        if !mmio_stack_push(val, size) {
            return false;
        }
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_pop(op.alu) {
        let size = mmio_stack_op_size(op);
        let Some(val) = mmio_stack_pop(size) else {
            return false;
        };
        let _ = crate::devices::lapic_virt::mmio_access(gpa, true, val as u32);
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_call(op.alu)
        || crate::devices::guest_virtio_blk::mmio_alu_is_jmp(op.alu)
    {
        let target = u64::from(
            crate::devices::lapic_virt::mmio_access(gpa, false, 0)
                .and_then(|v| v)
                .unwrap_or(0),
        );
        if !mmio_near_xfer(
            op,
            target,
            crate::devices::guest_virtio_blk::mmio_alu_is_call(op.alu),
        ) {
            return false;
        }
        return true;
    }
    if op.xchg {
        let oldr = mmio_gpr_in(op) as u32;
        let oldm = crate::devices::lapic_virt::mmio_access(gpa, false, 0)
            .and_then(|v| v)
            .unwrap_or(0);
        let _ = crate::devices::lapic_virt::mmio_access(gpa, true, oldr);
        mmio_gpr_out(op, u64::from(oldm));
        return skip_insn();
    }
    if op.atomic != 0 {
        let cur = u64::from(
            crate::devices::lapic_virt::mmio_access(gpa, false, 0)
                .and_then(|v| v)
                .unwrap_or(0),
        );
        if let Some(val) = mmio_apply_atomic(op, cur) {
            let _ = crate::devices::lapic_virt::mmio_access(gpa, true, val as u32);
        }
        return skip_insn();
    }
    if op.cc != 0 {
        let cur = u64::from(
            crate::devices::lapic_virt::mmio_access(gpa, false, 0)
                .and_then(|v| v)
                .unwrap_or(0),
        );
        if let Some(val) = mmio_apply_cc(op, cur) {
            let _ = crate::devices::lapic_virt::mmio_access(gpa, true, val as u32);
        }
        return skip_insn();
    }
    if op.test || op.cmp {
        let cur = u64::from(
            crate::devices::lapic_virt::mmio_access(gpa, false, 0)
                .and_then(|v| v)
                .unwrap_or(0),
        );
        if mmio_apply_test_cmp(op, cur) {
            return skip_insn();
        }
    }
    if op.bt != 0 {
        let cur = u64::from(
            crate::devices::lapic_virt::mmio_access(gpa, false, 0)
                .and_then(|v| v)
                .unwrap_or(0),
        );
        let val = mmio_apply_bt(op, cur);
        if op.is_write {
            let _ = crate::devices::lapic_virt::mmio_access(gpa, true, val as u32);
        }
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_div_pair(op.alu) {
        let cur = u64::from(
            crate::devices::lapic_virt::mmio_access(gpa, false, 0)
                .and_then(|v| v)
                .unwrap_or(0),
        );
        if mmio_div_pair_commit(op, cur) {
            return skip_insn();
        }
        return inject_mmio_div_de();
    }
    if op.alu != 0 {
        let cur = u64::from(
            crate::devices::lapic_virt::mmio_access(gpa, false, 0)
                .and_then(|v| v)
                .unwrap_or(0),
        );
        let val = mmio_alu_result(op, cur);
        if op.alu_reg_left || !op.is_write {
            if !crate::devices::guest_virtio_blk::mmio_alu_is_mul_pair(op.alu) {
                mmio_gpr_out(op, val);
            }
        } else {
            let _ = crate::devices::lapic_virt::mmio_access(gpa, true, val as u32);
        }
        return skip_insn();
    }
    if op.is_write != is_write {
        return false;
    }
    if is_write {
        let val = if op.has_imm {
            op.imm
        } else {
            mmio_gpr_in(op)
        };
        let _ = crate::devices::lapic_virt::mmio_access(gpa, true, val as u32);
    } else {
        let val = u64::from(
            crate::devices::lapic_virt::mmio_access(gpa, false, 0)
                .and_then(|v| v)
                .unwrap_or(0),
        );
        mmio_gpr_out(op, val);
    }
    skip_insn()
}

/// Trap-and-emulate live HPET MMIO (`0xFED0_0000`, 4 KiB).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_hpet_ept(gpa: u64, qual: u64) -> bool {
    b13d6_note_win_hit(&B13D6_HIT_HPET, "hpet");
    let is_write = (qual & 2) != 0;
    let off = (gpa.wrapping_sub(crate::devices::guest_platform::HPET_GPA)) as u16;
    let mut buf = [0u8; 16];
    let (n, insn_len) = copy_mmio_insn(&mut buf);
    let Some(op) = decode_mmio_or_retry(&buf, n, insn_len) else {
        return skip_insn();
    };
    if op.size != 4 && op.size != 8 {
        return skip_insn();
    }
    if op.test || op.cmp {
        let cur = crate::devices::guest_platform::hpet_mmio_read(off, op.size);
        b13d8_note_win_hpet(off, cur, false);
        let _ = mmio_apply_test_cmp(op, cur);
        return skip_insn();
    }
    if op.alu != 0 {
        let cur = crate::devices::guest_platform::hpet_mmio_read(off, op.size);
        let val = mmio_alu_result(op, cur);
        if op.alu_reg_left || !op.is_write {
            b13d8_note_win_hpet(off, cur, false);
            if !crate::devices::guest_virtio_blk::mmio_alu_is_mul_pair(op.alu) {
                mmio_gpr_out(op, val);
            }
        } else {
            crate::devices::guest_platform::hpet_mmio_write(off, op.size, val);
            b13d8_note_win_hpet(off, val, true);
        }
        return skip_insn();
    }
    if op.is_write != is_write {
        return skip_insn();
    }
    if is_write {
        let val = if op.has_imm {
            op.imm
        } else {
            mmio_gpr_in(op)
        };
        crate::devices::guest_platform::hpet_mmio_write(off, op.size, val);
        b13d8_note_win_hpet(off, val, true);
    } else {
        let val = crate::devices::guest_platform::hpet_mmio_read(off, op.size);
        b13d8_note_win_hpet(off, val, false);
        mmio_gpr_out(op, val);
    }
    skip_insn()
}

/// Trap-and-emulate PCIe ECAM (`0xB000_0000`, 16 MiB).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_ecam_ept(gpa: u64, qual: u64) -> bool {
    b13d6_note_win_hit(&B13D6_HIT_ECAM, "ecam");
    let is_write = (qual & 2) != 0;
    let mut buf = [0u8; 16];
    let (n, insn_len) = copy_mmio_insn(&mut buf);
    let Some(op) = decode_mmio_or_retry(&buf, n, insn_len) else {
        return skip_insn();
    };
    if op.size != 1 && op.size != 2 && op.size != 4 {
        return skip_insn();
    }
    if op.test || op.cmp {
        let cur = u64::from(crate::devices::guest_platform::ecam_read(gpa, op.size));
        let _ = mmio_apply_test_cmp(op, cur);
        return skip_insn();
    }
    if op.alu != 0 {
        let cur = u64::from(crate::devices::guest_platform::ecam_read(gpa, op.size));
        let val = mmio_alu_result(op, cur);
        if op.alu_reg_left || !op.is_write {
            if !crate::devices::guest_virtio_blk::mmio_alu_is_mul_pair(op.alu) {
                mmio_gpr_out(op, val);
            }
        } else if crate::devices::guest_platform::ecam_write(gpa, op.size, val as u32) {
            ept_trap_programmed_virtio_bars();
        }
        return skip_insn();
    }
    if op.is_write != is_write {
        return skip_insn();
    }
    if is_write {
        let val = if op.has_imm {
            op.imm as u32
        } else {
            mmio_gpr_in(op) as u32
        };
        if crate::devices::guest_platform::ecam_write(gpa, op.size, val) {
            ept_trap_programmed_virtio_bars();
        }
    } else {
        let val = u64::from(crate::devices::guest_platform::ecam_read(gpa, op.size));
        mmio_gpr_out(op, val);
    }
    skip_insn()
}

/// Trap-and-emulate NVMe BAR0 (`16 KiB`).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_nvme_bar_ept(gpa: u64, qual: u64) -> bool {
    b13d6_note_win_hit(&B13D6_HIT_NVME, "nvme");
    let is_write = (qual & 2) != 0;
    let mut buf = [0u8; 16];
    let (n, insn_len) = copy_mmio_insn(&mut buf);
    let Some(op) = decode_mmio_or_retry(&buf, n, insn_len) else {
        b13d13_note_nvme_mmio_miss(gpa, is_write, 0, 0);
        return skip_insn();
    };
    if crate::devices::guest_virtio_blk::mmio_alu_is_hint(op.alu) {
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_sse(op.alu) {
        if op.size != 4 && op.size != 8 && op.size != 16 {
            b13d13_note_nvme_mmio_miss(gpa, is_write, op.size, op.alu);
            return skip_insn();
        }
        if op.is_write {
            let v = mmio_xmm_in(op.reg);
            if let Some(qid) = crate::devices::guest_nvme::mmio_write_sse(gpa, op.size, v) {
                if crate::devices::guest_nvme::drain_sq(qid, guest_uefi_gpa_to_hpa)
                    == crate::devices::guest_nvme::DrainOutcome::Discarded
                {
                    return true;
                }
            }
        } else {
            let mem = crate::devices::guest_nvme::mmio_read_sse(gpa, op.size);
            mmio_xmm_out(
                op.reg,
                crate::devices::guest_virtio_blk::mmio_sse_from_mem(mem, op.size),
            );
        }
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_string(op.alu) {
        let mut drain = None;
        let Some(done) = mmio_string_step(
            op,
            is_write,
            || crate::devices::guest_nvme::mmio_read(gpa, op.size),
            |val| {
                drain = crate::devices::guest_nvme::mmio_write(gpa, op.size, val);
            },
            gpa,
        ) else {
            return false;
        };
        if let Some(qid) = drain {
            if crate::devices::guest_nvme::drain_sq(qid, guest_uefi_gpa_to_hpa)
                == crate::devices::guest_nvme::DrainOutcome::Discarded
            {
                return true;
            }
        }
        if done {
            return skip_insn();
        }
        return true;
    }
    if op.size != 1 && op.size != 2 && op.size != 4 && op.size != 8 {
        b13d13_note_nvme_mmio_miss(gpa, is_write, op.size, op.alu);
        return skip_insn();
    }
    if op.xchg {
        let oldr = mmio_gpr_in(op);
        let oldm = crate::devices::guest_nvme::mmio_read(gpa, op.size);
        if nvme_mmio_write_drain(gpa, op.size, oldr) {
            return true;
        }
        mmio_gpr_out(op, oldm);
        return skip_insn();
    }
    if op.atomic != 0 {
        let cur = crate::devices::guest_nvme::mmio_read(gpa, op.size);
        if let Some(val) = mmio_apply_atomic(op, cur) {
            if nvme_mmio_write_drain(gpa, op.size, val) {
                return true;
            }
        }
        return skip_insn();
    }
    if op.cc != 0 {
        let cur = crate::devices::guest_nvme::mmio_read(gpa, op.size);
        if let Some(val) = mmio_apply_cc(op, cur) {
            if nvme_mmio_write_drain(gpa, op.size, val) {
                return true;
            }
        }
        return skip_insn();
    }
    if op.test || op.cmp {
        let cur = crate::devices::guest_nvme::mmio_read(gpa, op.size);
        let _ = mmio_apply_test_cmp(op, cur);
        return skip_insn();
    }
    if op.bt != 0 {
        let cur = crate::devices::guest_nvme::mmio_read(gpa, op.size);
        let val = mmio_apply_bt(op, cur);
        if op.is_write && nvme_mmio_write_drain(gpa, op.size, val) {
            return true;
        }
        return skip_insn();
    }
    if op.alu != 0 {
        let cur = crate::devices::guest_nvme::mmio_read(gpa, op.size);
        let val = mmio_alu_result(op, cur);
        if op.alu_reg_left || !op.is_write {
            if !crate::devices::guest_virtio_blk::mmio_alu_is_mul_pair(op.alu) {
                mmio_gpr_out(op, val);
            }
        } else if nvme_mmio_write_drain(gpa, op.size, val) {
            return true;
        }
        return skip_insn();
    }
    if op.is_write != is_write {
        b13d13_note_nvme_mmio_miss(gpa, is_write, op.size, op.alu);
        return skip_insn();
    }
    if is_write {
        let val = if op.has_imm {
            op.imm
        } else {
            mmio_gpr_in(op)
        };
        if nvme_mmio_write_drain(gpa, op.size, val) {
            return true;
        }
    } else {
        let val = crate::devices::guest_nvme::mmio_read(gpa, op.size);
        mmio_gpr_out(op, val);
    }
    skip_insn()
}

#[cfg(target_os = "uefi")]
fn nvme_mmio_write_drain(gpa: u64, size: u8, val: u64) -> bool {
    if let Some(qid) = crate::devices::guest_nvme::mmio_write(gpa, size, val) {
        return crate::devices::guest_nvme::drain_sq(qid, guest_uefi_gpa_to_hpa)
            == crate::devices::guest_nvme::DrainOutcome::Discarded;
    }
    false
}

#[cfg(target_os = "uefi")]
fn b13d13_note_nvme_mmio_miss(gpa: u64, is_write: bool, size: u8, alu: u8) {
    if !b13d6_win_post_ebs() {
        return;
    }
    let n = B13D13_NVME_MMIO_MISS_N.fetch_add(1, Ordering::AcqRel);
    if n >= 8 {
        return;
    }
    serial::write_str_nowait("boot: B13-D13 win nvme mmio miss gpa=0x");
    write_hex_nowait(gpa);
    serial::write_str_nowait(" is_wr=");
    serial::write_byte_nowait(if is_write { b'1' } else { b'0' });
    serial::write_str_nowait(" sz=");
    write_dec_nowait(u64::from(size));
    serial::write_str_nowait(" alu=");
    write_dec_nowait(u64::from(alu));
    serial::write_byte_nowait(b'\n');
}

/// Trap-and-emulate e1000e BAR0 / BAR3.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_e1000e_bar_ept(gpa: u64, qual: u64) -> bool {
    b13d6_note_win_hit(&B13D6_HIT_E1000E, "e1000e");
    let is_write = (qual & 2) != 0;
    let mut buf = [0u8; 16];
    let (n, insn_len) = copy_mmio_insn(&mut buf);
    let Some(op) = decode_mmio_or_retry(&buf, n, insn_len) else {
        b13d16_note_e1000e_mmio_miss(gpa, is_write, 0, 0);
        return skip_insn();
    };
    if crate::devices::guest_virtio_blk::mmio_alu_is_hint(op.alu) {
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_sse(op.alu) {
        if op.size != 4 && op.size != 8 && op.size != 16 {
            b13d16_note_e1000e_mmio_miss(gpa, is_write, op.size, op.alu);
            return skip_insn();
        }
        if op.is_write {
            let v = mmio_xmm_in(op.reg);
            if crate::devices::guest_e1000e::mmio_write_sse(gpa, op.size, v) {
                if crate::devices::guest_e1000e::drain_tx(guest_uefi_gpa_to_hpa)
                    == crate::devices::guest_e1000e::DrainOutcome::Discarded
                {
                    return true;
                }
            }
        } else {
            let mem = crate::devices::guest_e1000e::mmio_read_sse(gpa, op.size);
            mmio_xmm_out(
                op.reg,
                crate::devices::guest_virtio_blk::mmio_sse_from_mem(mem, op.size),
            );
        }
        return skip_insn();
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_string(op.alu) {
        let mut drain = false;
        let Some(done) = mmio_string_step(
            op,
            is_write,
            || crate::devices::guest_e1000e::mmio_read(gpa, op.size),
            |val| {
                drain = crate::devices::guest_e1000e::mmio_write(gpa, op.size, val);
            },
            gpa,
        ) else {
            return false;
        };
        if drain
            && crate::devices::guest_e1000e::drain_tx(guest_uefi_gpa_to_hpa)
                == crate::devices::guest_e1000e::DrainOutcome::Discarded
        {
            return true;
        }
        if done {
            return skip_insn();
        }
        return true;
    }
    if op.size != 1 && op.size != 2 && op.size != 4 && op.size != 8 {
        b13d16_note_e1000e_mmio_miss(gpa, is_write, op.size, op.alu);
        return skip_insn();
    }
    if op.xchg {
        let oldr = mmio_gpr_in(op);
        let oldm = crate::devices::guest_e1000e::mmio_read(gpa, op.size);
        if e1000e_mmio_write_drain(gpa, op.size, oldr) {
            return true;
        }
        mmio_gpr_out(op, oldm);
        return skip_insn();
    }
    if op.atomic != 0 {
        let cur = crate::devices::guest_e1000e::mmio_read(gpa, op.size);
        if let Some(val) = mmio_apply_atomic(op, cur) {
            if e1000e_mmio_write_drain(gpa, op.size, val) {
                return true;
            }
        }
        return skip_insn();
    }
    if op.cc != 0 {
        let cur = crate::devices::guest_e1000e::mmio_read(gpa, op.size);
        if let Some(val) = mmio_apply_cc(op, cur) {
            if e1000e_mmio_write_drain(gpa, op.size, val) {
                return true;
            }
        }
        return skip_insn();
    }
    if op.test || op.cmp {
        let cur = crate::devices::guest_e1000e::mmio_read(gpa, op.size);
        let _ = mmio_apply_test_cmp(op, cur);
        return skip_insn();
    }
    if op.bt != 0 {
        let cur = crate::devices::guest_e1000e::mmio_read(gpa, op.size);
        let val = mmio_apply_bt(op, cur);
        if op.is_write && e1000e_mmio_write_drain(gpa, op.size, val) {
            return true;
        }
        return skip_insn();
    }
    if op.alu != 0 {
        let cur = crate::devices::guest_e1000e::mmio_read(gpa, op.size);
        let val = mmio_alu_result(op, cur);
        if op.alu_reg_left || !op.is_write {
            if !crate::devices::guest_virtio_blk::mmio_alu_is_mul_pair(op.alu) {
                mmio_gpr_out(op, val);
            }
        } else if e1000e_mmio_write_drain(gpa, op.size, val) {
            return true;
        }
        return skip_insn();
    }
    if op.is_write != is_write {
        b13d16_note_e1000e_mmio_miss(gpa, is_write, op.size, op.alu);
        return skip_insn();
    }
    if is_write {
        let val = if op.has_imm {
            op.imm
        } else {
            mmio_gpr_in(op)
        };
        if e1000e_mmio_write_drain(gpa, op.size, val) {
            return true;
        }
    } else {
        let val = crate::devices::guest_e1000e::mmio_read(gpa, op.size);
        mmio_gpr_out(op, val);
    }
    skip_insn()
}

#[cfg(target_os = "uefi")]
fn e1000e_mmio_write_drain(gpa: u64, size: u8, val: u64) -> bool {
    if crate::devices::guest_e1000e::mmio_write(gpa, size, val) {
        return crate::devices::guest_e1000e::drain_tx(guest_uefi_gpa_to_hpa)
            == crate::devices::guest_e1000e::DrainOutcome::Discarded;
    }
    false
}

#[cfg(target_os = "uefi")]
fn b13d16_note_e1000e_mmio_miss(gpa: u64, is_write: bool, size: u8, alu: u8) {
    if !b13d6_win_post_ebs() {
        return;
    }
    let n = B13D16_E1000E_MMIO_MISS_N.fetch_add(1, Ordering::AcqRel);
    if n >= 8 {
        return;
    }
    serial::write_str_nowait("boot: B13-D16 win e1000e mmio miss gpa=0x");
    write_hex_nowait(gpa);
    serial::write_str_nowait(" is_wr=");
    serial::write_byte_nowait(if is_write { b'1' } else { b'0' });
    serial::write_str_nowait(" sz=");
    write_dec_nowait(u64::from(size));
    serial::write_str_nowait(" alu=");
    write_dec_nowait(u64::from(alu));
    serial::write_byte_nowait(b'\n');
}
