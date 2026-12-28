#[allow(unused_imports)]
use super::*;

/// `true` means a library CD completion reset the slot. The caller must not
/// advance RIP or write the I/O result back into the guest.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn emulate_io_port(port: u16, is_in: bool, size: u64) -> bool {
    b13d7_note_win_pio(port, is_in, size);
    if RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire)
        && crate::devices::ide_cdrom::product_iso_window_armed()
    {
        if let Some(src) = crate::devices::guest_platform::reset_request_from_io(
            port,
            is_in,
            size,
            *fgpr(0),
        ) {
            raynu_f_on_guest_reset(src);
        }
    }
    if is_pci_config_port(port) || crate::devices::ide_cdrom::is_pci_data_port(port) {
        PCI_CONFIG_SEEN.store(true, Ordering::Release);
        maybe_print_past_sec(false);
        handle_pci(port, is_in, size as u8);
        maybe_print_cdrom();
        maybe_print_virtio();
        maybe_print_both();
        maybe_print_atapi();
        return false;
    }
    if crate::devices::ide_cdrom::is_ata_primary_port(port) {
        let before = crate::devices::ide_cdrom::ata_commands();
        *fgpr(0) = crate::devices::ide_cdrom::ata_io(port, is_in, size as u8, *fgpr(0));
        if finish_cd_library_read() {
            return true;
        }
        let n = crate::devices::ide_cdrom::ata_commands();
        // Windows post-EBS ATA/SCSI lines come from ide_cdrom nowait traces.
        if n > before && n <= 8 && !b13d6_win_post_ebs() {
            serial::write_str("boot: guest-UEFI ata cmd=0x");
            write_hex_u32(u32::from(crate::devices::ide_cdrom::last_ata_cmd()));
            serial::write_str(" n=");
            write_dec(n as u64);
            serial::write_byte(b'\n');
        }
        maybe_print_cdrom();
        maybe_print_atapi();
        return false;
    }
    if crate::devices::ide_cdrom::is_bmide_port(port) {
        *fgpr(0) = crate::devices::ide_cdrom::bmide_io(port, is_in, size as u8, *fgpr(0));
        return false;
    }
    if crate::devices::guest_platform::is_platform_io_port(port)
        || crate::devices::guest_platform::is_acpi_pm_timer_io(port, size as u8)
        || crate::devices::guest_platform::is_piix_pm_io(port)
    {
        let rax_before = *fgpr(0);
        *fgpr(0) = crate::devices::guest_platform::io(port, is_in, size as u8, rax_before);
        if port == 0x71 {
            let val = if is_in {
                *fgpr(0) as u8
            } else {
                rax_before as u8
            };
            b13d8_note_win_cmos(
                crate::devices::guest_platform::last_cmos_index(),
                val,
                is_in,
            );
        }
        if crate::devices::guest_platform::is_kbc_port(port) && !is_in {
            let n = KBC_WR_N.fetch_add(1, Ordering::AcqRel);
            if n < 8 {
                serial::write_str("boot: guest-UEFI kbc wr port=0x");
                write_hex_u32(u32::from(port));
                serial::write_str(" val=0x");
                write_hex2(*fgpr(0) as u8);
                serial::write_byte(b'\n');
            }
        }
        if crate::devices::guest_platform::is_kbc_port(port)
            && RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire)
            && crate::devices::guest_hyperv::enabled()
        {
            if B13D12_HIT_KBC
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                serial::write_line_nowait("boot: B13-D12 win hit kbc");
            }
            let n = B13D12_KBC_N.fetch_add(1, Ordering::AcqRel);
            if n < 16 {
                serial::write_str_nowait("boot: B13-D12 win kbc port=0x");
                write_hex_u32_nowait(u32::from(port));
                serial::write_str_nowait(" in=");
                write_dec_nowait(u64::from(is_in));
                serial::write_str_nowait(" val=0x");
                write_hex_nowait(u64::from(*fgpr(0) as u8));
                serial::write_byte_nowait(b'\n');
            }
            if crate::devices::guest_platform::take_mouse_reporting_enable() {
                serial::write_line_nowait("boot: B13-D12 win hit mouse");
            }
        }
        maybe_print_dxe();
        return false;
    }
    if is_com_uart_port(port) {
        handle_uart(port, is_in, size);
        return false;
    }
    if is_debugcon_port(port) {
        handle_debugcon(is_in, size);
        return false;
    }
    if crate::raynu_f::is_service_call(port, is_in, size) {
        let _ = handle_raynu_f_service();
        return false;
    }
    let k = IO_UNHANDLED_N.fetch_add(1, Ordering::AcqRel);
    if k < 12 {
        serial::write_str("boot: guest-UEFI io unhandled port=0x");
        write_hex_u32(u32::from(port));
        serial::write_str(" in=");
        write_dec(is_in as u64);
        serial::write_str(" size=");
        write_dec(size);
        serial::write_byte(b'\n');
    }
    if is_in {
        let mask = if size == 1 {
            0xffu64
        } else if size == 2 {
            0xffff
        } else {
            0xffff_ffff
        };
        *fgpr(0) = (*fgpr(0) & !mask) | mask;
    }
    false
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_io_string(qual: u64, port: u16, is_in: bool, size: u8) -> bool {
    let long = guest_uefi_cs_ar_is_long(ops::vmread(GUEST_CS_ACCESS_RIGHTS).unwrap_or(0));
    let count = guest_uefi_io_string_count(qual, guest_uefi_io_addr_reg(*fgpr(2), long));
    let rflags = ops::vmread(GUEST_RFLAGS).unwrap_or(0x2);
    let df = (rflags & (1 << 10)) != 0;
    let mut addr = guest_uefi_io_addr_reg(if is_in { *fgpr(5) } else { *fgpr(4) }, long);
    let nbytes = count.saturating_mul(u64::from(size));
    let dest0 = addr;
    let dest_ok_fill = is_in && guest_uefi_fwcfg_dest_ok_fill(port, dest0, nbytes, df);
    let overlay = is_in
        && guest_uefi_fwcfg_identity_overlay(port, addr, nbytes, df)
        && save_fwcfg_identity_overlay(addr, nbytes as usize);
    if overlay {
        static OV: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
        if !OV.swap(true, Ordering::AcqRel) {
            serial::write_str(GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_PREFIX);
            write_hex(addr);
            serial::write_str(" n=");
            write_dec(nbytes);
            serial::write_str(" (not ISO-INSTALL-OK)");
            serial::write_byte(b'\n');
        }
    }
    let nlog = IO_STRING_N.fetch_add(1, Ordering::AcqRel);
    if nlog < 4 {
        serial::write_str("boot: guest-UEFI io string port=0x");
        write_hex_u32(u32::from(port));
        serial::write_str(" n=");
        write_dec(count);
        // io string (rep insb): OVMF IoReadFifo8 is size=1; do not hardcode insw.
        serial::write_str(" (rep ");
        serial::write_str(if size == 1 {
            "insb)"
        } else if size == 2 {
            "insw)"
        } else {
            "insd)"
        });
        serial::write_byte(b'\n');
    }
    let mut filled = 0u64;
    // INS/OUTS never clobber RAX. Windows serial.sys / hal.dll can hold RAX
    // live across WRITE_PORT_BUFFER_UCHAR (`rep outsb` on 0x2F8 / 0x3F8).
    let saved_rax = *fgpr(0);
    // Windows (`guest_hyperv`) and RayNu-F Linux handoff both walk guest CR3
    // when paging is on. Pre-handoff OVMF stays on the identity path.
    let paged = (crate::devices::guest_hyperv::enabled()
        || RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire))
        && (ops::vmread(GUEST_CR0).unwrap_or(0) & (1 << 31)) != 0;
    let mut rem = count;
    // Paged `rep insw` from the ATAPI data FIFO. One lock and one
    // guest-linear write per page-capped chunk, instead of a lock and a
    // CR3 walk per word. Odd addresses, DF, overlay, OUT, and pre-handoff
    // OVMF paths stay on the per-word loop below.
    if paged
        && is_in
        && !df
        && size == 2
        && !overlay
        && count > 1
        && crate::devices::ide_cdrom::is_ata_data_port(port)
    {
        let mut chunk = [0u8; 1024];
        while rem > 0 {
            let page_left = (0x1000 - (addr & 0xFFF)) as usize;
            let want = page_left.min(1024).min((rem.min(512) as usize) * 2) & !1;
            if want < 2 {
                if emulate_io_port(port, is_in, u64::from(size)) {
                    *fgpr(0) = saved_rax;
                    return true;
                }
                let n = usize::from(size).min(4);
                let mut tmp = [0u8; 4];
                for i in 0..n {
                    tmp[i] = ((*fgpr(0) >> (8 * i)) & 0xff) as u8;
                }
                let _ = write_guest_linear_bytes(addr, &tmp[..n]);
                addr = guest_uefi_io_string_advance(addr, size, df);
                rem -= 1;
                continue;
            }
            let taken = crate::devices::ide_cdrom::take_data_bulk(port, &mut chunk[..want]);
            if taken == 0 {
                break;
            }
            let _ = write_guest_linear_bytes(addr, &chunk[..taken]);
            let last = u64::from(chunk[taken - 2]) | (u64::from(chunk[taken - 1]) << 8);
            *fgpr(0) = (*fgpr(0) & !0xffff) | last;
            addr = addr.wrapping_add(taken as u64);
            rem -= (taken / 2) as u64;
            if finish_cd_library_read() {
                *fgpr(0) = saved_rax;
                return true;
            }
        }
    }
    for _ in 0..rem {
        if !is_in {
            if paged {
                let mut tmp = [0u8; 4];
                let n = usize::from(size).min(4);
                if copy_guest_linear_bytes(addr, &mut tmp[..n]) == n {
                    let mut v = 0u64;
                    for i in 0..n {
                        v |= u64::from(tmp[i]) << (8 * i);
                    }
                    let mask = if size == 1 {
                        0xffu64
                    } else if size == 2 {
                        0xffff
                    } else {
                        0xffff_ffff
                    };
                    *fgpr(0) = (*fgpr(0) & !mask) | (v & mask);
                }
            } else if let Some(v) = load_guest_io(addr, size) {
                let mask = if size == 1 {
                    0xffu64
                } else if size == 2 {
                    0xffff
                } else {
                    0xffff_ffff
                };
                *fgpr(0) = (*fgpr(0) & !mask) | (v & mask);
            }
        }
        if emulate_io_port(port, is_in, u64::from(size)) {
            *fgpr(0) = saved_rax;
            return true;
        }
        if is_in {
            if overlay {
                if !store_guest_io(addr, size, *fgpr(0), true) {
                    static DROP: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
                    if !DROP.swap(true, Ordering::AcqRel) {
                        serial::write_str("boot: guest-UEFI string INS drop gpa=0x");
                        write_hex(addr);
                        serial::write_byte(b'\n');
                    }
                }
            } else if paged {
                let n = usize::from(size).min(4);
                let mut tmp = [0u8; 4];
                for i in 0..n {
                    tmp[i] = ((*fgpr(0) >> (8 * i)) & 0xff) as u8;
                }
                let _ = write_guest_linear_bytes(addr, &tmp[..n]);
            } else if !guest_uefi_io_string_dest_ok(addr) {
                static HV: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
                if !HV.swap(true, Ordering::AcqRel) {
                    serial::write_str(GUEST_UEFI_FWCFG_SKIP_HV_IDENTITY_PREFIX);
                    write_hex(addr);
                    serial::write_str(" n=");
                    write_dec(count);
                    serial::write_str(" (not ISO-INSTALL-OK)");
                    serial::write_byte(b'\n');
                }
            } else if !store_guest_io(addr, size, *fgpr(0), false) {
                static DROP: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
                if !DROP.swap(true, Ordering::AcqRel) {
                    serial::write_str("boot: guest-UEFI string INS drop gpa=0x");
                    write_hex(addr);
                    serial::write_byte(b'\n');
                }
            } else if dest_ok_fill {
                filled = filled.saturating_add(1);
            }
        }
        addr = guest_uefi_io_string_advance(addr, size, df);
    }
    if is_in {
        *fgpr(5) = if long { addr } else { (*fgpr(5) & !0xFFFF_FFFF) | (addr & 0xFFFF_FFFF) };
    } else {
        *fgpr(4) = if long { addr } else { (*fgpr(4) & !0xFFFF_FFFF) | (addr & 0xFFFF_FFFF) };
    }
    if guest_uefi_io_qual_is_rep(qual) {
        let left = guest_uefi_io_addr_reg(*fgpr(2), long).saturating_sub(count);
        *fgpr(2) = if long {
            left
        } else {
            (*fgpr(2) & !0xFFFF_FFFF) | (left & 0xFFFF_FFFF)
        };
        if left != 0 {
            *fgpr(0) = saved_rax;
            return true;
        }
    }
    if dest_ok_fill && filled != 0 {
        static FILL: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
        let n = FILL.fetch_add(1, Ordering::AcqRel);
        if guest_uefi_fwcfg_dest_ok_fill_should_log(n) {
            serial::write_str(GUEST_UEFI_FWCFG_DEST_OK_FILL_PREFIX);
            write_hex(dest0);
            serial::write_str(" n=");
            write_dec(nbytes);
            serial::write_str(" (not ISO-INSTALL-OK)");
            serial::write_byte(b'\n');
        }
    }
    *fgpr(0) = saved_rax;
    skip_insn()
}

/// COM2 dump when apk virtio MMIO goes quiet: device counters, live ring
/// state, then the paced PIT hold and the SysRq probe on later resumes.
/// virtio stall dump. virtio stall dump ring. virtio stall probe.
/// Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn maybe_virtio_stall_dump() {
    if !crate::devices::guest_serial_answer::apk_media_mounted() {
        return;
    }
    if VIRTIO_STALL_DUMPED.load(Ordering::Acquire) {
        maybe_virtio_stall_dump_pit_hold();
        return;
    }
    let hold_usb = guest_uefi_virtio_stall_dump_hold_for_usb_lun(
        crate::mgmt::usb_bot::usb_bot_io_ready(),
        crate::devices::guest_serial_answer::apk_packages_overlay_active(),
    );
    if !guest_uefi_virtio_stall_dump_ready(
        guest_sched::guest_tsc(cpu::rdtsc()),
        LAST_VIRTIO_MMIO_TSC.load(Ordering::Acquire),
        VIRTIO_STALL_DUMPED.load(Ordering::Acquire),
        hold_usb,
    ) {
        return;
    }
    if VIRTIO_STALL_DUMPED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let s = crate::devices::guest_virtio_blk::virtio_stall_snap();
    serial::write_str_nowait("boot: guest-UEFI virtio stall dump disk_last=");
    write_dec_nowait(u64::from(s.disk_last));
    serial::write_str_nowait(" iso_last=");
    write_dec_nowait(u64::from(s.iso_last));
    serial::write_str_nowait(" disk_used=");
    write_dec_nowait(u64::from(s.disk_used));
    serial::write_str_nowait(" iso_used=");
    write_dec_nowait(u64::from(s.iso_used));
    serial::write_str_nowait(" disk_avail=");
    write_dec_nowait(u64::from(s.disk_avail));
    serial::write_str_nowait(" iso_avail=");
    write_dec_nowait(u64::from(s.iso_avail));
    serial::write_str_nowait(" disk_isr=");
    write_dec_nowait(u64::from(s.disk_isr));
    serial::write_str_nowait(" iso_isr=");
    write_dec_nowait(u64::from(s.iso_isr));
    serial::write_str_nowait(" disk_kick=");
    write_dec_nowait(if s.disk_kick { 1 } else { 0 });
    serial::write_str_nowait(" iso_kick=");
    write_dec_nowait(if s.iso_kick { 1 } else { 0 });
    let disk_live = crate::devices::guest_virtio_blk::virtio_live_avail_idx(
        false,
        guest_uefi_gpa_to_hpa,
    );
    let iso_live = crate::devices::guest_virtio_blk::virtio_live_avail_idx(
        true,
        guest_uefi_gpa_to_hpa,
    );
    serial::write_str_nowait(" disk_live=");
    write_dec_nowait(u64::from(disk_live));
    serial::write_str_nowait(" iso_live=");
    write_dec_nowait(u64::from(iso_live));
    serial::write_str_nowait(" n=");
    write_dec_nowait(u64::from(LAST_VIRTIO_MMIO_HIT.load(Ordering::Acquire)));
    serial::write_str_nowait(" (not ISO-INSTALL-OK)\n");
    VIRTIO_STALL_DUMP_TSC.store(guest_sched::guest_tsc(cpu::rdtsc()), Ordering::Release);
    VIRTIO_STALL_PROBE_STEP.store(0, Ordering::Release);
    virtio_stall_dump_ring(false);
    virtio_stall_dump_ring(true);
    if guest_uefi_virtio_stall_dump_pit(true) && raise_pit_for_jiffies() {
        linux_prefer_pit_during_apk();
        serial::write_line_nowait(
            "boot: guest-UEFI virtio stall dump PIT (apk jiffies; not ISO-INSTALL-OK)",
        );
    }
    if guest_uefi_virtio_stall_dump_intx(
        true,
        guest_uefi_virtio_stall_empty(disk_live, s.disk_last, iso_live, s.iso_last),
    ) && crate::devices::guest_serial_answer::apk_packages_overlay_active()
    {
        crate::devices::guest_virtio_blk::virtio_stall_pulse_intx();
        serial::write_line_nowait(
            "boot: guest-UEFI virtio stall dump INTx (apk harvest; not ISO-INSTALL-OK)",
        );
    }
    serial::write_line_nowait(
        "boot: guest-UEFI virtio stall dump notify reset (apk harvest; not ISO-INSTALL-OK)",
    );
}

/// Keep overlay jiffies moving after an empty-ring dump, paced.
/// Iron `2b3cc1e` / `34300317331`: unpaced hold lived then `soft lockup`
/// in `handle_softirqs`. Share [`linux_raise_overlay_pit_paced`].
/// virtio stall dump PIT paced. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn maybe_virtio_stall_dump_pit_hold() {
    if !guest_uefi_virtio_stall_dump_pit_paced(
        true,
        crate::devices::guest_serial_answer::apk_packages_overlay_active(),
    ) {
        return;
    }
    linux_raise_overlay_pit_paced();
    linux_prefer_pit_during_apk();
    if VIRTIO_STALL_PIT_HOLD_LOG
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        serial::write_line_nowait(
            "boot: guest-UEFI virtio stall dump PIT paced (apk jiffies; not ISO-INSTALL-OK)",
        );
    }
    virtio_stall_probe_step();
    let now = cpu::rdtsc();
    let last = VIRTIO_STALL_PIT_HOLD_TSC.load(Ordering::Acquire);
    if last != 0 && now.wrapping_sub(last) < 4_000_000_000 {
        return;
    }
    VIRTIO_STALL_PIT_HOLD_TSC.store(now, Ordering::Release);
    let n = LAST_VIRTIO_MMIO_HIT.load(Ordering::Acquire);
    let prev = VIRTIO_STALL_FROZEN_N.load(Ordering::Acquire);
    let hits = if n == prev {
        VIRTIO_STALL_FROZEN_HITS
            .load(Ordering::Acquire)
            .saturating_add(1)
    } else {
        1
    };
    VIRTIO_STALL_FROZEN_N.store(n, Ordering::Release);
    VIRTIO_STALL_FROZEN_HITS.store(hits, Ordering::Release);
    if guest_uefi_virtio_stall_dump_frozen(hits) {
        return;
    }
    // Snapshot before this heartbeat's own bytes land in the shared ring,
    // otherwise `ring`/`pend` always show our text. UART THRE chain telemetry.
    let ring = serial::guest_tx_len();
    let com2_lsr = serial::com2_lsr_raw();
    let chain = crate::devices::guest_uart::thre_chain();
    let pic = crate::devices::guest_irq::pic_master_snap();
    serial::write_str_nowait("boot: guest-UEFI virtio stall dump PIT paced n=");
    write_dec_nowait(u64::from(n));
    serial::write_str_nowait(" (not ISO-INSTALL-OK)\n");
    virtio_stall_dump_thre_chain(ring, com2_lsr, &chain, &pic);
}

/// One line per heartbeat naming every link of the COM1 THRE chain as the
/// inject path sees it: device IER / latch / pending, shared TX ring and
/// host COM2 LSR, COM1 register-class counters, master 8259 IRR/IMR/ISR and
/// INTA counts for IRQ 0 / IRQ 4. Iron `8b6ed1a` / `34415711199` looked
/// identical to the `f229d14` probe, so the next flash must name the broken
/// link instead of guessing. UART THRE chain telemetry. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn virtio_stall_dump_thre_chain(
    ring: usize,
    com2_lsr: u8,
    t: &crate::devices::guest_uart::ThreChain,
    p: &crate::devices::guest_irq::PicMasterSnap,
) {
    serial::write_str_nowait("boot: guest-UEFI virtio stall dump thre ier=0x");
    write_hex_nowait(u64::from(t.ier));
    serial::write_str_nowait(" latch=");
    write_dec_nowait(u64::from(t.thre_irq));
    serial::write_str_nowait(" pend=");
    write_dec_nowait(u64::from(t.thre_pending));
    serial::write_str_nowait(" brk=");
    write_dec_nowait(u64::from(t.break_pending));
    serial::write_str_nowait(" rx=");
    write_dec_nowait(u64::from(t.rx_len));
    serial::write_str_nowait(" ring=");
    write_dec_nowait(ring as u64);
    serial::write_str_nowait(" com2_lsr=0x");
    write_hex_nowait(u64::from(com2_lsr));
    serial::write_str_nowait(" iir=");
    write_dec_nowait(u64::from(t.iir_rx));
    serial::write_str_nowait("/");
    write_dec_nowait(u64::from(t.iir_thre));
    serial::write_str_nowait("/");
    write_dec_nowait(u64::from(t.iir_none));
    serial::write_str_nowait(" lsr_thre=");
    write_dec_nowait(u64::from(t.lsr_thre_on));
    serial::write_str_nowait("/");
    write_dec_nowait(u64::from(t.lsr_thre_off));
    serial::write_str_nowait(" thr=");
    write_dec_nowait(u64::from(t.thr_wr));
    serial::write_str_nowait(" etbei=");
    write_dec_nowait(u64::from(t.ier_etbei_on));
    serial::write_str_nowait("/");
    write_dec_nowait(u64::from(t.ier_etbei_off));
    serial::write_str_nowait(" raise=");
    write_dec_nowait(u64::from(t.reassert_raise));
    serial::write_str_nowait("/");
    write_dec_nowait(u64::from(t.pio_raise));
    serial::write_str_nowait(" lower=");
    write_dec_nowait(u64::from(t.pio_lower));
    serial::write_str_nowait(" pic irr=0x");
    write_hex_nowait(u64::from(p.irr));
    serial::write_str_nowait(" imr=0x");
    write_hex_nowait(u64::from(p.imr));
    serial::write_str_nowait(" isr=0x");
    write_hex_nowait(u64::from(p.isr));
    serial::write_str_nowait(" rdy=");
    write_dec_nowait(u64::from(p.ready));
    serial::write_str_nowait(" take0=");
    write_dec_nowait(u64::from(p.take_irq0));
    serial::write_str_nowait(" take4=");
    write_dec_nowait(u64::from(p.take_irq4));
    // guest UART line-rate pace / COM2 FIFO burst telemetry.
    let (drained, windows) = serial::guest_tx_drain_stats();
    serial::write_str_nowait(" room=");
    write_dec_nowait(serial::GUEST_TX_CAP.saturating_sub(ring) as u64);
    serial::write_str_nowait(" pace=");
    write_dec_nowait(u64::from(UART_PACE_EXITS.load(Ordering::Acquire)));
    serial::write_str_nowait(" fifo=");
    write_dec_nowait(u64::from(serial::com2_fifo()));
    serial::write_str_nowait(" drained=");
    write_dec_nowait(u64::from(drained));
    serial::write_str_nowait(" win=");
    write_dec_nowait(u64::from(windows));
    serial::write_str_nowait(" (not ISO-INSTALL-OK)\n");
}

/// One line per function with what Linux sees in its own ring.
/// virtio stall dump ring. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn virtio_stall_dump_ring(iso: bool) {
    let r = crate::devices::guest_virtio_blk::virtio_ring_live(iso, guest_uefi_gpa_to_hpa);
    serial::write_str_nowait(if iso {
        "boot: guest-UEFI virtio stall dump ring iso qsize="
    } else {
        "boot: guest-UEFI virtio stall dump ring disk qsize="
    });
    write_dec_nowait(u64::from(r.qsize));
    serial::write_str_nowait(" mem_used=");
    write_dec_nowait(u64::from(r.used_idx_mem));
    serial::write_str_nowait(" avail_flags=0x");
    write_hex_nowait(u64::from(r.avail_flags));
    serial::write_str_nowait(" used_flags=0x");
    write_hex_nowait(u64::from(r.used_flags));
    serial::write_str_nowait(" last_head=");
    write_dec_nowait(u64::from(r.last_head));
    serial::write_str_nowait(" last_id=");
    write_dec_nowait(u64::from(r.last_id));
    serial::write_str_nowait(" last_len=");
    write_dec_nowait(u64::from(r.last_len));
    serial::write_str_nowait(" last_st=0x");
    write_hex_nowait(u64::from(r.last_status));
    serial::write_str_nowait(" last_ty=");
    write_dec_nowait(u64::from(r.last_ty));
    serial::write_str_nowait(" last_sec=");
    write_dec_nowait(r.last_sector);
    serial::write_str_nowait(" xlate_fail=");
    write_dec_nowait(u64::from(
        crate::devices::guest_virtio_blk::virtio_xlate_fail_count(),
    ));
    serial::write_str_nowait(" (not ISO-INSTALL-OK)\n");
}

/// Advance the post-dump probe: RIP samples, then SysRq `w`/`m`/`t`/`l`
/// through the COM1 BREAK path. A step that cannot inject yet (previous
/// BREAK unread) is retried on the next resume. virtio stall probe.
/// UART sysrq break. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn virtio_stall_probe_step() {
    let base = VIRTIO_STALL_DUMP_TSC.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let step = VIRTIO_STALL_PROBE_STEP.load(Ordering::Acquire);
    let elapsed = guest_sched::guest_tsc(cpu::rdtsc()).wrapping_sub(base);
    let Some(probe) = guest_uefi_virtio_stall_probe(elapsed, step) else {
        return;
    };
    match probe {
        StallProbe::Sample => {
            serial::write_str_nowait("boot: guest-UEFI virtio stall probe rip=0x");
            write_hex_nowait(ops::vmread(GUEST_RIP).unwrap_or(0));
            serial::write_str_nowait(" cs=0x");
            write_hex_nowait(ops::vmread(GUEST_CS_SELECTOR).unwrap_or(0));
            serial::write_str_nowait(" cr3=0x");
            write_hex_nowait(ops::vmread(GUEST_CR3).unwrap_or(0));
            serial::write_str_nowait(" rflags=0x");
            write_hex_nowait(ops::vmread(GUEST_RFLAGS).unwrap_or(0));
            serial::write_str_nowait(" step=");
            write_dec_nowait(u64::from(step));
            serial::write_str_nowait(" (not ISO-INSTALL-OK)\n");
        }
        StallProbe::Sysrq(key) => {
            if !crate::devices::guest_uart::inject_sysrq(key) {
                return;
            }
            serial::write_str_nowait("boot: guest-UEFI virtio stall dump sysrq ");
            serial::write_byte_nowait(key);
            serial::write_str_nowait(" (Linux task state; not ISO-INSTALL-OK)\n");
        }
    }
    VIRTIO_STALL_PROBE_STEP.store(step.saturating_add(1), Ordering::Release);
}

/// Drain pending virtio kicks then log OUT/IN. Called every product-ISO
/// resume so ISO-INSTALL-OK is not missed after an IN-only exit.
/// virtio drain every resume. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn drain_virtio_product_iso() {
    if !guest_uefi_virtio_drain_every_resume(
        crate::devices::ide_cdrom::product_iso_window_armed(),
    ) {
        return;
    }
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
    maybe_virtio_stall_dump();
}

/// Prefer PIT over UART only while virtio probe still needs kworker.
/// After both `00:02.0` and `00:03.0` reach DRIVER_OK, UART beats PIT
/// unless [`linux_prefer_pit_during_apk`] arms a one-shot.
/// linux PIT prefer until DRIVER_OK. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) fn linux_prefer_pit_until_driver_ok() {
    let virtio = crate::devices::guest_virtio_blk::virtio_needs_pit_over_uart();
    let overlay = crate::devices::guest_serial_answer::apk_overlay_needs_pit();
    let probe = crate::devices::guest_virtio_blk::virtio_linux_probe_started();
    let both_ok = crate::devices::guest_virtio_blk::virtio_both_driver_ok();
    let need = guest_uefi_linux_prefer_pit_hold(virtio, overlay, probe, both_ok);
    if !virtio
        && crate::devices::guest_virtio_blk::queues_armed()
        && LINUX_VIRTIO_DRIVER_OK_LOG
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    {
        serial::write_line_nowait(
            "boot: guest-UEFI linux virtio DRIVER_OK (Stage 46; not ISO-INSTALL-OK)",
        );
    }
    if need
        && overlay
        && !virtio
        && LINUX_PIT_HOLD_LOG
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    {
        serial::write_line_nowait(
            "boot: guest-UEFI linux PIT hold until login (idle=poll apk jiffies; not ISO-INSTALL-OK)",
        );
    }
}

/// Channel 0 for a jiffy. While the Linux clock is live this is the TSC
/// edge, and only if PIC IRQ 0 or IOAPIC GSI 2 is unmasked (ADR-025).
/// The stepped raise stays in place until that handoff.
#[cfg(target_os = "uefi")]
pub(super) fn raise_pit_for_jiffies() -> bool {
    match crate::devices::guest_platform::linux_pit_edge(cpu::rdtsc()) {
        None => {
            crate::devices::guest_irq::raise_pit();
            true
        }
        Some(raised) => raised,
    }
}

/// Raise overlay PIT at most once per [`LINUX_PIT_RESUME_MIN_TSC`].
/// linux PIT resume paced. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) fn linux_raise_overlay_pit_paced() {
    // guest UART line-rate pace ticks are not jiffies.
    if UART_PACE_EXIT.load(Ordering::Acquire) {
        return;
    }
    let now = cpu::rdtsc();
    if let Some(raised) = crate::devices::guest_platform::linux_pit_edge(now) {
        if raised
            && LINUX_PIT_PACED_LOG
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            serial::write_line_nowait(
                "boot: guest-UEFI linux PIT resume paced (apk jiffies; not ISO-INSTALL-OK)",
            );
        }
        return;
    }
    let last = LINUX_PIT_RESUME_TSC.load(Ordering::Acquire);
    if !guest_uefi_linux_pit_resume_elapsed(now, last, LINUX_PIT_RESUME_MIN_TSC) {
        return;
    }
    LINUX_PIT_RESUME_TSC.store(now, Ordering::Release);
    crate::devices::guest_irq::raise_pit();
    if LINUX_PIT_PACED_LOG
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        serial::write_line_nowait(
            "boot: guest-UEFI linux PIT resume paced (apk jiffies; not ISO-INSTALL-OK)",
        );
    }
}

/// After DRIVER_OK, arm PIT-once so apk overlay reads keep jiffies moving.
/// Called from virtio MMIO, preempt, HLT (until login:), and UART LSR.
/// UART still wins the following inject. linux PIT once after DRIVER_OK.
/// linux HLT PIT during apk. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) fn linux_prefer_pit_during_apk() {
    linux_prefer_pit_until_driver_ok();
    if guest_uefi_linux_prefer_pit_during_apk(
        crate::devices::guest_virtio_blk::virtio_needs_pit_over_uart(),
    ) && LINUX_PIT_DURING_APK_LOG
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        serial::write_line_nowait(
            "boot: guest-UEFI linux PIT once after DRIVER_OK (apk jiffies; not ISO-INSTALL-OK)",
        );
    }
}

/// Linux product-ISO general I/O does not raise PIT (iron MADT stop).
/// virtio MMIO / HLT / preempt still raise. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn linux_product_iso_raise_pit(uart: bool) {
    let need = crate::devices::guest_virtio_blk::virtio_needs_pit_over_uart();
    let overlay = crate::devices::guest_serial_answer::apk_overlay_needs_pit();
    if guest_uefi_linux_uart_prefer_pit_during_apk(uart, need, overlay) {
        linux_raise_overlay_pit_paced();
        linux_prefer_pit_during_apk();
        return;
    }
    if uart {
        return;
    }
    let linux = guest_uefi_linux_guest_active(
        serial::linux_earlycon_share(),
        guest_uefi_pf_should_deliver_to_guest(ops::vmread(GUEST_RIP).unwrap_or(0)),
        PF_LINUX_DELIVER.load(Ordering::Acquire) != 0,
    );
    if !guest_uefi_linux_io_raises_pit(
        linux,
        crate::devices::ide_cdrom::product_iso_window_armed(),
    ) {
        return;
    }
    if raise_pit_for_jiffies() {
        linux_prefer_pit_until_driver_ok();
    }
    let _ = crate::devices::lapic_virt::poll_timer_expiry();
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_io(qual: u64) -> bool {
    let size = (qual & 7) + 1;
    let is_in = (qual & (1 << 3)) != 0;
    let port = io_port_from_qual(qual);
    LAST_IO_PORT.store(u32::from(port), Ordering::Release);
    linux_product_iso_raise_pit(is_com_uart_port(port));
    if guest_uefi_io_qual_is_string(qual) && guest_uefi_io_string_fills_ram(port) {
        return handle_io_string(qual, port, is_in, size as u8);
    }
    if emulate_io_port(port, is_in, size) {
        return true;
    }
    maybe_print_fwcfg_pei();
    skip_insn()
}

/// Complete a library CD read outside `CD_LOCK` and `GuestLock`.
/// `true` means the caller must not advance RIP (slot reset).
#[cfg(target_os = "uefi")]
fn finish_cd_library_read() -> bool {
    if !crate::devices::ide_cdrom::library_read_pending() {
        return false;
    }
    let Some(_flight) = crate::devices::ide_cdrom::try_begin_cd_flight() else {
        return false;
    };
    let Some((off, bytes, gen, reset_gen)) = crate::devices::ide_cdrom::take_library_read() else {
        return false;
    };
    let ok = without_guest_lock(|| {
        let buf = crate::devices::ide_cdrom::cd_bounce_mut();
        let n = bytes.min(buf.len());
        crate::mgmt::iso_library::read_at(off, &mut buf[..n])
    });
    match crate::devices::ide_cdrom::cd_completion_state(gen, reset_gen) {
        crate::devices::ide_cdrom::CdCompletion::SlotReset => true,
        crate::devices::ide_cdrom::CdCompletion::CdReset => false,
        crate::devices::ide_cdrom::CdCompletion::Live => {
            crate::devices::ide_cdrom::commit_library_read(ok, bytes);
            false
        }
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn maybe_print_fwcfg_pei() {
    static DIR: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
    static E820: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
    if crate::devices::guest_platform::fwcfg_file_dir_served() && !DIR.swap(true, Ordering::AcqRel)
    {
        serial::write_line("boot: guest-UEFI fw_cfg file dir (PEI FindFile)");
    }
    if crate::devices::guest_platform::fwcfg_e820_served() && !E820.swap(true, Ordering::AcqRel) {
        serial::write_line("boot: guest-UEFI fw_cfg etc/e820 selected (PEI ScanE820)");
    }
}
