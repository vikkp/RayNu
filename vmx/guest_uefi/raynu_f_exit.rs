#[allow(unused_imports)]
use super::*;

/// F2b vmexit fast path. Only what the test app can produce is handled; every
/// other exit is dumped and stopped. No OVMF heuristics run here.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_vmexit(reason: u32, qual: u64, rip: u64, intr: u64) -> ! {
    if guest_sched::take_stop_on_exit(
        crate::arch::host_smp::running_remote(crate::arch::host_smp::this_core()),
        slot::current_vcpu(),
    ) && crate::mgmt::perc_boot_choice::take_guest_stop()
    {
        raynu_f_stop("spa-stop");
    }
    b4_service();
    // Do not poll_host_rx / reassert_irq on every RayNu-F vmexit.
    // Iron b5e290be did host COM2 LSR+RBR inb at GRUB (~2M exits/s) and
    // the chassis powered off. RayNu-F SOL RX to guest COM1 (GRUB serial)
    // is paced (~10ms) from handle_uart_product COM1 IN and ConIn has_input.
    let n = RAYNU_F_EXITS.fetch_add(1, Ordering::AcqRel) + 1;
    let basic = reason & 0xFFFF;
    if reason & 0x8000_0000 != 0 {
        serial::write_str("boot: RayNu-F VM-entry failure reason=0x");
        write_hex_u32(reason);
        serial::write_str(" qual=0x");
        write_hex(qual);
        serial::write_byte(b'\n');
        raynu_f_stop("entry-fail");
    }
    if n > RAYNU_F_EXIT_CAP {
        raynu_f_stop("exit-cap");
    }
    // RayNu-F wall cap: time, not exits, bounds the loader phase (iron
    // `975f8fc` hit the old count cap inside GRUB's 2 s menu timeout).
    if raynu_f_wall_check_due(n)
        && raynu_f_wall_cap_hit(
            RAYNU_F_LAUNCH_TSC.load(Ordering::Acquire),
            cpu::rdtsc(),
            crate::boot::raynu_f_flag::tsc_hz(),
            RAYNU_F_WALL_CAP_S,
        )
    {
        raynu_f_stop("wall-cap");
    }
    match basic {
        EXIT_REASON_IO_INSTRUCTION => {
            let size = (qual & 7) + 1;
            let is_in = (qual & (1 << 3)) != 0;
            let port = io_port_from_qual(qual);
            let mut redirected = false;
            if crate::raynu_f::is_service_call(port, is_in, size) {
                redirected = handle_raynu_f_service();
            } else if is_com_uart_port(port) {
                handle_uart(port, is_in, size);
            } else if is_debugcon_port(port) {
                handle_debugcon(is_in, size);
            } else if let Some(new_rax) = crate::devices::guest_platform::raynu_f_pit2_io(
                port,
                is_in,
                size as u8,
                *fgpr(0),
                cpu::rdtsc(),
                crate::boot::raynu_f_flag::tsc_hz(),
            ) {
                if is_in {
                    *fgpr(0) = new_rax;
                    if new_rax & 0x20 != 0 && !RAYNU_F_PIT2_LOGGED.swap(true, Ordering::AcqRel) {
                        serial::write_line(
                            "boot: RayNu-F PIT2 55ms (GRUB clock; not ISO-INSTALL-OK)",
                        );
                    }
                }
            } else {
                if n < 16 {
                    serial::write_str("boot: RayNu-F io unhandled port=0x");
                    write_hex_u32(u32::from(port));
                    serial::write_str(" in=");
                    write_dec(is_in as u64);
                    serial::write_byte(b'\n');
                }
                if is_in {
                    *fgpr(0) |= if size == 1 { 0xff } else if size == 2 { 0xffff } else { 0xffff_ffff };
                }
            }
            if !redirected {
                let len = ops::vmread(VM_EXIT_INSTRUCTION_LEN).unwrap_or(0);
                if len == 0 || ops::vmwrite(GUEST_RIP, rip.wrapping_add(len)).is_err() {
                    raynu_f_stop("io-skip");
                }
            }
            guest_sched::resume(false);
        }
        EXIT_REASON_VMCALL => {
            handle_vmcall();
            guest_sched::resume(false);
        }
        EXIT_REASON_HLT => {
            let entry = RAYNU_F_ENTRY.load(Ordering::Acquire);
            serial::write_str("boot: RayNu-F guest HLT rip=0x");
            write_hex(rip);
            if rip == entry.wrapping_add(crate::raynu_f::TESTAPP_HLT_OK_OFF) {
                serial::write_str(" path=OK");
            } else if rip == entry.wrapping_add(crate::raynu_f::TESTAPP_HLT_FAIL_OFF) {
                serial::write_str(" path=FAIL (a service returned an error)");
            }
            serial::write_byte(b'\n');
            raynu_f_stop("hlt");
        }
        EXIT_REASON_PREEMPTION_TIMER => {
            let _ = ops::vmwrite(VMX_PREEMPTION_TIMER_VALUE, VMX_PREEMPTION_TIMER_TICKS);
            guest_sched::resume(false);
        }
        EXIT_REASON_EXTERNAL_INTERRUPT | EXIT_REASON_INTERRUPT_WINDOW => {
            guest_sched::resume(false);
        }
        EXIT_REASON_CPUID => {
            // CPUID always exits under VMX (SDM 25.1.2). GRUB's first one is
            // `grub_tsc_init` probing leaf 1 (nested 7ee3a3b+F6-prep stopped
            // here at rip=0xbb8ef7). Same firmware-phase filter as the OVMF
            // leg; this is a loader running on our tables, not Linux yet.
            let leaf = *fgpr(0) as u32;
            let sub = *fgpr(2) as u32;
            let k = RAYNU_F_CPUID_LOGGED.fetch_add(1, Ordering::AcqRel);
            if k < 8 {
                serial::write_str("boot: RayNu-F CPUID leaf=0x");
                write_hex(u64::from(leaf));
                serial::write_str(" sub=0x");
                write_hex(u64::from(sub));
                serial::write_str(" rip=0x");
                write_hex(rip);
                serial::write_line(" (F6-prep; not ISO-INSTALL-OK)");
            }
            let r = crate::devices::guest_hyperv::apply_cpuid(
                leaf,
                guest_uefi_filter_cpuid(leaf, sub),
            );
            *fgpr(0) = u64::from(r.eax);
            *fgpr(1) = u64::from(r.ebx);
            *fgpr(2) = u64::from(r.ecx);
            *fgpr(3) = u64::from(r.edx);
            // `0F A2` is two bytes; trust the VMCS length when it says so.
            let len = match ops::vmread(VM_EXIT_INSTRUCTION_LEN) {
                Ok(l) if (1..=15).contains(&l) => l,
                _ => 2,
            };
            if ops::vmwrite(GUEST_RIP, rip.wrapping_add(len)).is_err() {
                raynu_f_stop("cpuid-skip");
            }
            guest_sched::resume(false);
        }
        EXIT_REASON_MSR_READ => {
            let _ = handle_rdmsr();
            guest_sched::resume(false);
        }
        EXIT_REASON_MSR_WRITE => {
            let _ = handle_wrmsr();
            guest_sched::resume(false);
        }
        EXIT_REASON_CR_ACCESS => {
            if !handle_cr(qual) {
                raynu_f_stop("cr-access");
            }
            guest_sched::resume(false);
        }
        EXIT_REASON_XSETBV => {
            if !handle_xsetbv() {
                raynu_f_stop("xsetbv");
            }
            guest_sched::resume(false);
        }
        EXIT_REASON_TPR_BELOW_THRESHOLD => {
            guest_sched::resume(false);
        }
        EXIT_REASON_APIC_WRITE => {
            let offset = (qual & 0xFFF) as u32;
            let val = crate::devices::lapic_virt::vapic_read_reg(offset);
            crate::devices::lapic_virt::handle_apicv_write(offset, val);
            guest_sched::resume(false);
        }
        EXIT_REASON_EOI_INDUCED => {
            let vec = (qual & 0xFF) as u8;
            crate::devices::lapic_virt::handle_apicv_eoi_induced(vec);
            guest_sched::resume(false);
        }
        EXIT_REASON_APIC_ACCESS => {
            let offset = qual & 0xFFF;
            let access_type = (qual >> 12) & 0xF;
            match access_type {
                0 | 1 => {
                    if !handle_xapic_ept(
                        crate::devices::lapic_virt::APIC_GPA + offset,
                        if access_type == 1 { 2 } else { 0 },
                    ) {
                        raynu_f_stop("apic-access");
                    }
                }
                _ => raynu_f_stop("apic-access"),
            }
            guest_sched::resume(false);
        }
        13 | 16 | 40 | 54 => {
            if !skip_cpuid_msr() {
                raynu_f_stop("insn-skip");
            }
            guest_sched::resume(false);
        }
        14 => {
            if !skip_invlpg() {
                raynu_f_stop("invlpg");
            }
            guest_sched::resume(false);
        }
        EXIT_REASON_EXCEPTION_NMI => {
            let err = ops::vmread(VM_EXIT_INTR_ERROR_CODE).unwrap_or(0);
            let vec = (intr & 0xff) as u32;
            // #PF linear address is EXIT_QUALIFICATION. Host CR2 stays 0.
            let cr2 = if vec == 14 { qual } else { cpu::read_cr2() };
            serial::write_str("boot: RayNu-F guest exception vec=0x");
            write_hex_u32(vec);
            serial::write_str(" intr=0x");
            write_hex(intr);
            serial::write_str(" err=0x");
            write_hex(err);
            serial::write_str(" rip=0x");
            write_hex(rip);
            serial::write_str(" cr2=0x");
            write_hex(cr2);
            serial::write_str(" rsp=0x");
            write_hex(ops::vmread(GUEST_RSP).unwrap_or(0));
            serial::write_str(" rax=0x");
            write_hex(*fgpr(0));
            serial::write_str(" cr3=0x");
            write_hex(ops::vmread(GUEST_CR3).unwrap_or(0));
            serial::write_str(" efer=0x");
            write_hex(ops::vmread(GUEST_IA32_EFER).unwrap_or(0));
            serial::write_str(" idtr=0x");
            write_hex(ops::vmread(GUEST_IDTR_BASE).unwrap_or(0));
            serial::write_byte(b'/');
            write_hex(ops::vmread(GUEST_IDTR_LIMIT).unwrap_or(0));
            serial::write_str(" insn=");
            // Identity dump reads the GPA equal to RIP. Once CR3 is not the
            // F2 identity PML4, walk that CR3 first so a low-half fault RIP
            // dumps the mapped bytes. Fall back if the walk copies nothing.
            let pg = ops::vmread(GUEST_CR0).unwrap_or(0) & GUEST_UEFI_CR0_PG != 0;
            let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0);
            let mut walked = false;
            if raynu_f_should_walk_cr3(false, false, pg, cr3) {
                let mut buf = [0u8; 16];
                let n = read_gva_pages(
                    rip,
                    &mut buf,
                    cr3,
                    |gpa| read_guest_pte(gpa),
                    |gpa, out| copy_guest_gpa_bytes(gpa, out),
                );
                if n != 0 {
                    for i in 0..n {
                        write_hex2(buf[i]);
                    }
                    walked = true;
                }
            }
            if !walked {
                dump_low_ram_insn(rip);
            }
            serial::write_byte(b'\n');
            raynu_f_stop("exception");
        }
        EXIT_REASON_EPT_VIOLATION => {
            let gpa = ops::vmread(GUEST_PHYSICAL_ADDRESS).unwrap_or(0);
            if crate::devices::lapic_virt::is_xapic_mmio_gpa(gpa) && handle_xapic_ept(gpa, qual)
            {
                guest_sched::resume(false);
            }
            if gpa >= crate::devices::guest_irq::IOAPIC_GPA
                && gpa < crate::devices::guest_irq::IOAPIC_GPA + crate::devices::guest_irq::IOAPIC_SIZE
                && handle_ioapic_ept(gpa, qual)
            {
                guest_sched::resume(false);
            }
            if crate::devices::guest_platform::is_hpet_gpa(gpa) && handle_hpet_ept(gpa, qual) {
                guest_sched::resume(false);
            }
            if crate::devices::guest_platform::is_ecam_gpa(gpa) && handle_ecam_ept(gpa, qual) {
                guest_sched::resume(false);
            }
            if crate::devices::guest_nvme::covers(gpa) && handle_nvme_bar_ept(gpa, qual) {
                guest_sched::resume(false);
            }
            if crate::devices::guest_e1000e::covers(gpa) && handle_e1000e_bar_ept(gpa, qual) {
                guest_sched::resume(false);
            }
            serial::write_str("boot: RayNu-F EPT violation gpa=0x");
            write_hex(gpa);
            serial::write_str(" qual=0x");
            write_hex(qual);
            serial::write_str(" rip=0x");
            write_hex(rip);
            serial::write_byte(b'\n');
            raynu_f_stop("ept");
        }
        EXIT_REASON_TRIPLE_FAULT => {
            serial::write_str("boot: RayNu-F triple fault rip=0x");
            write_hex(rip);
            serial::write_byte(b'\n');
            raynu_f_stop("triple-fault");
        }
        _ => {
            serial::write_str("boot: RayNu-F unexpected exit reason=0x");
            write_hex_u32(reason);
            serial::write_str(" qual=0x");
            write_hex(qual);
            serial::write_str(" rip=0x");
            write_hex(rip);
            serial::write_byte(b'\n');
            raynu_f_stop("unexpected");
        }
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn maybe_print_alive(basic: u32) {
    if MARKER_PRINTED.load(Ordering::Acquire)
        && !ALIVE_PRINTED.swap(true, Ordering::AcqRel)
        && (NON_TF_EXITS.load(Ordering::Acquire) >= 2 || basic == EXIT_REASON_HLT)
    {
        serial::write_line(M7_E5_OVMF_ALIVE_OK_MARKER);
        serial::write_str("boot: guest-UEFI non-tf exits=");
        write_dec(NON_TF_EXITS.load(Ordering::Acquire) as u64);
        serial::write_byte(b'\n');
        audit_log!(AuditEvent::OvmfGuestUefiAlive {
            exits: NON_TF_EXITS.load(Ordering::Acquire) as u64,
            last_reason: LAST_EXIT_REASON.load(Ordering::Acquire) as u64,
        });
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn maybe_print_past_sec(guest_hlt: bool) {
    if !MARKER_PRINTED.load(Ordering::Acquire) || !ALIVE_PRINTED.load(Ordering::Acquire) {
        return;
    }
    if !past_sec_evidence(
        LEFT_SEC.load(Ordering::Acquire),
        PCI_CONFIG_SEEN.load(Ordering::Acquire),
        COM_BYTES.load(Ordering::Acquire),
        guest_hlt,
    ) {
        return;
    }
    if PAST_SEC_PRINTED.swap(true, Ordering::AcqRel) {
        return;
    }
    serial::write_line(M7_E5_OVMF_PAST_SEC_OK_MARKER);
    serial::write_str("boot: guest-UEFI past-SEC linear left 0xFFFF_0000 pci=");
    write_dec(PCI_CONFIG_SEEN.load(Ordering::Acquire) as u64);
    serial::write_str(" com=");
    write_dec(COM_BYTES.load(Ordering::Acquire) as u64);
    serial::write_byte(b'\n');
    audit_log!(AuditEvent::OvmfGuestUefiPastSec {
        exits: NON_TF_EXITS.load(Ordering::Acquire) as u64,
        linear: LAST_GUEST_RIP.load(Ordering::Acquire),
        com_bytes: COM_BYTES.load(Ordering::Acquire) as u64,
    });
    maybe_print_cdrom();
    maybe_print_virtio();
    maybe_print_both();
    maybe_print_atapi();
    maybe_print_dxe();
}

#[cfg(target_os = "uefi")]
pub(super) fn maybe_print_cdrom() {
    if !PAST_SEC_PRINTED.load(Ordering::Acquire) {
        return;
    }
    if crate::devices::ide_cdrom::take_marker() {
        serial::write_line(M7_E5_OVMF_CDROM_OK_MARKER);
        serial::write_str("boot: guest-UEFI CD visible pci_ide=");
        write_dec(crate::devices::ide_cdrom::pci_enumerated() as u64);
        serial::write_str(" sectors=");
        write_dec(crate::devices::ide_cdrom::sectors_read() as u64);
        serial::write_byte(b'\n');
        audit_log!(AuditEvent::OvmfGuestUefiCdrom {
            exits: NON_TF_EXITS.load(Ordering::Acquire) as u64,
            pci_enum: crate::devices::ide_cdrom::pci_enumerated() as u64,
            sectors: crate::devices::ide_cdrom::sectors_read() as u64,
        });
    }
    maybe_print_virtio();
    maybe_print_both();
    maybe_print_atapi();
    maybe_print_dxe();
}

#[cfg(target_os = "uefi")]
pub(super) fn maybe_print_virtio() {
    if !PAST_SEC_PRINTED.load(Ordering::Acquire) {
        return;
    }
    if crate::devices::guest_virtio_blk::take_marker() {
        serial::write_line(M7_E5_OVMF_VIRTIO_OK_MARKER);
        serial::write_str("boot: guest-UEFI virtio-blk pci=");
        write_dec(crate::devices::guest_virtio_blk::pci_enumerated() as u64);
        serial::write_str(" boot=CD,disk");
        serial::write_byte(b'\n');
        audit_log!(AuditEvent::OvmfGuestUefiVirtio {
            exits: NON_TF_EXITS.load(Ordering::Acquire) as u64,
            pci_enum: crate::devices::guest_virtio_blk::pci_enumerated() as u64,
        });
    }
    maybe_print_both();
    maybe_print_atapi();
    maybe_print_dxe();
}

#[cfg(target_os = "uefi")]
pub(super) fn maybe_print_both() {
    if !PAST_SEC_PRINTED.load(Ordering::Acquire) {
        return;
    }
    if !both_pci_evidence(
        crate::devices::guest_virtio_blk::pci_enumerated(),
        crate::devices::ide_cdrom::pci_enumerated(),
    ) {
        return;
    }
    if BOTH_PRINTED.swap(true, Ordering::AcqRel) {
        return;
    }
    serial::write_line(M7_E5_OVMF_BOTH_OK_MARKER);
    serial::write_str("boot: guest-UEFI both pci virtio=1 ide=1");
    serial::write_byte(b'\n');
    audit_log!(AuditEvent::OvmfGuestUefiBoth {
        exits: NON_TF_EXITS.load(Ordering::Acquire) as u64,
        virtio: 1,
        ide: 1,
    });
    maybe_print_atapi();
    maybe_print_dxe();
}

#[cfg(target_os = "uefi")]
pub(super) fn maybe_print_atapi() {
    if !PAST_SEC_PRINTED.load(Ordering::Acquire) {
        return;
    }
    let sectors = crate::devices::ide_cdrom::sectors_read();
    if atapi_read_evidence(sectors) {
        if ATAPI_AT_N.load(Ordering::Acquire) == 0 {
            ATAPI_AT_N.store(EXIT_COUNT.load(Ordering::Acquire), Ordering::Release);
        }
        if !ATAPI_PRINTED.swap(true, Ordering::AcqRel) {
            serial::write_line(M7_E5_OVMF_ATAPI_OK_MARKER);
            serial::write_str("boot: guest-UEFI atapi sectors=");
            write_dec(sectors as u64);
            serial::write_str(" catalog=");
            write_dec(crate::devices::ide_cdrom::eltorito_catalog_read() as u64);
            serial::write_str(" bootimg=");
            write_dec(crate::devices::ide_cdrom::eltorito_boot_image_read() as u64);
            serial::write_str(" packet=");
            write_dec(crate::devices::ide_cdrom::packet_commands() as u64);
            serial::write_str(" scsi=0x");
            write_hex_u32(u32::from(crate::devices::ide_cdrom::last_scsi()));
            serial::write_byte(b'\n');
            audit_log!(AuditEvent::OvmfGuestUefiAtapi {
                exits: NON_TF_EXITS.load(Ordering::Acquire) as u64,
                sectors: sectors as u64,
            });
        }
    }
    maybe_print_eltorito_progress();
    maybe_print_eltorito();
    maybe_print_dxe();
}

#[cfg(target_os = "uefi")]
pub(super) fn maybe_print_eltorito_progress() {
    if !PAST_SEC_PRINTED.load(Ordering::Acquire) {
        return;
    }
    let cat = crate::devices::ide_cdrom::eltorito_catalog_read();
    let img = crate::devices::ide_cdrom::eltorito_boot_image_read();
    if cat && !ELTORITO_CATALOG_PRINTED.swap(true, Ordering::AcqRel) {
        serial::write_str("boot: guest-UEFI eltorito-progress catalog=1 bootimg=");
        write_dec(img as u64);
        serial::write_byte(b'\n');
    }
    if img && !ELTORITO_BOOTIMG_PRINTED.swap(true, Ordering::AcqRel) {
        serial::write_str("boot: guest-UEFI eltorito-progress catalog=");
        write_dec(cat as u64);
        serial::write_str(" bootimg=1");
        serial::write_byte(b'\n');
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn maybe_print_eltorito() {
    if !PAST_SEC_PRINTED.load(Ordering::Acquire) {
        return;
    }
    if !eltorito_boot_evidence(
        crate::devices::ide_cdrom::eltorito_catalog_read(),
        crate::devices::ide_cdrom::eltorito_boot_image_read(),
        eltorito_payload_ran(ELTORITO_COM_MATCH.load(Ordering::Acquire)),
    ) {
        return;
    }
    if ELTORITO_PRINTED.swap(true, Ordering::AcqRel) {
        return;
    }
    serial::write_line(M7_E5_OVMF_ELTORITO_OK_MARKER);
    serial::write_str("boot: guest-UEFI eltorito catalog=1 bootimg=1 magic=1 sectors=");
    write_dec(crate::devices::ide_cdrom::sectors_read() as u64);
    serial::write_byte(b'\n');
    audit_log!(AuditEvent::OvmfGuestUefiEltorito {
        exits: NON_TF_EXITS.load(Ordering::Acquire) as u64,
        catalog: 1,
        boot_image: 1,
    });
}

#[cfg(target_os = "uefi")]
pub(super) fn maybe_print_dxe() {
    if !PAST_SEC_PRINTED.load(Ordering::Acquire) {
        return;
    }
    let linear = LAST_LINEAR.load(Ordering::Acquire);
    let cs_ok = exec_from_low_ram(linear);
    if !dxe_or_cd_boot_evidence(
        true,
        crate::devices::ide_cdrom::sectors_read(),
        crate::devices::guest_platform::platform_memory_served(),
        cs_ok,
    ) {
        return;
    }
    if DXE_PRINTED.swap(true, Ordering::AcqRel) {
        return;
    }
    DXE_AT_N.store(EXIT_COUNT.load(Ordering::Acquire), Ordering::Release);
    serial::write_line(M7_E5_OVMF_DXE_OK_MARKER);
    serial::write_str("boot: guest-UEFI past-PEI/DXE or CD boot attempt sectors=");
    write_dec(crate::devices::ide_cdrom::sectors_read() as u64);
    serial::write_str(" plat=");
    write_dec(crate::devices::guest_platform::platform_memory_served() as u64);
    serial::write_str(" ram_rip=");
    write_dec(cs_ok as u64);
    serial::write_byte(b'\n');
    audit_log!(AuditEvent::OvmfGuestUefiDxe {
        exits: NON_TF_EXITS.load(Ordering::Acquire) as u64,
        sectors: crate::devices::ide_cdrom::sectors_read() as u64,
        platform: crate::devices::guest_platform::platform_memory_served() as u64,
    });
}

#[cfg(target_os = "uefi")]
pub(super) fn note_pci_cf8(addr: u32) {
    if (addr & 0x8000_0000) == 0 {
        return;
    }
    let (bus, dev, fun, _) = crate::devices::guest_platform::pci_bdf(addr);
    if bus != 0 {
        return;
    }
    if dev != 0 || fun != 0 {
        if crate::devices::guest_virtio_blk::latch_dxe_virtio_did() {
            serial::write_str("boot: guest-UEFI DXE virtio DID latch 00:");
            write_hex_u8(dev);
            serial::write_byte(b'.');
            write_hex_u8(fun);
            serial::write_byte(b'\n');
        }
    }
    let Some((word, bit)) = pci_bdf_bit(dev, fun) else {
        return;
    };
    let slot = match word {
        0 => &PCI_BDF_SEEN0,
        1 => &PCI_BDF_SEEN1,
        2 => &PCI_BDF_SEEN2,
        _ => &PCI_BDF_SEEN3,
    };
    let prev = slot.fetch_or(bit, Ordering::AcqRel);
    if prev & bit != 0 {
        return;
    }
    serial::write_str("boot: guest-UEFI pci select 00:");
    write_hex_u8(dev);
    serial::write_byte(b'.');
    write_hex_u8(fun);
    serial::write_byte(b'\n');
}

/// First DID / Header Type / class+BAR config cycles (Stage 44: PciBus vs ATA).
#[cfg(target_os = "uefi")]
pub(super) fn trace_pci_cfg(cfg: u32, val: u32, size: u8, write: bool) {
    let aligned = (cfg as u8) & 0xFC;
    let (ctr, cap) = if aligned == 0 {
        (&PCI_DID_TRACE, 16u32)
    } else if aligned == 0x0C {
        (&PCI_HT_TRACE, 8u32)
    } else if aligned == 0x08 || (0x10..=0x20).contains(&aligned) {
        (&PCI_BAR_TRACE, 24u32)
    } else {
        return;
    };
    let n = ctr.fetch_add(1, Ordering::AcqRel);
    if n >= cap {
        return;
    }
    serial::write_str(if write {
        "boot: guest-UEFI pci wr=0x"
    } else {
        "boot: guest-UEFI pci cfg=0x"
    });
    write_hex_u32(cfg);
    serial::write_str(" val=0x");
    write_hex_u32(val);
    serial::write_str(" size=");
    write_dec(u64::from(size));
    if aligned == 0 && !write {
        serial::write_str(" pei_did=");
        write_dec(crate::devices::guest_virtio_blk::pei_host_bridge_did() as u64);
    }
    serial::write_byte(b'\n');
}

#[cfg(target_os = "uefi")]
pub(super) fn write_hex_u8(v: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    serial::write_byte(HEX[(v >> 4) as usize]);
    serial::write_byte(HEX[(v & 0xf) as usize]);
}
