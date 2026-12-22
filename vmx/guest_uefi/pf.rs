#[allow(unused_imports)]
use super::*;

#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_pf(rip: u64, linear: u64, cr2: u64) -> bool {
    let err = ops::vmread(VM_EXIT_INTR_ERROR_CODE).unwrap_or(0);
    let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0);
    let ram_hpa = RAM_HPA.load(Ordering::Acquire);
    let walk = if guest_uefi_pf_should_load_sec_cr3(cr3) {
        guest_uefi_pf_sec_cr3()
    } else {
        cr3
    };
    let pde = if ram_hpa != 0 {
        crate::vmx::guest_pt::identity_walk_pde(
            walk,
            cr2,
            ram_hpa,
            GUEST_UEFI_LOW_RAM_BYTES,
        )
    } else {
        0
    };
    let linux_iso = guest_uefi_linux_earlycon_share_on_linux_deliver(
        guest_uefi_pf_should_deliver_to_guest(rip),
        crate::devices::ide_cdrom::product_iso_window_armed(),
    );
    if linux_iso {
        // linux earlycon skip #PF dump (iron 9a3cbfa dump + cpuid shredded printk).
        serial::set_linux_earlycon_share(true);
    }
    if !linux_iso {
    serial::write_str("boot: guest-UEFI #PF cr2=0x");
    write_hex(cr2);
    serial::write_str(" err=0x");
    write_hex(err);
    serial::write_str(" cr3=0x");
    write_hex(cr3);
    serial::write_str(" cr0=0x");
    write_hex(ops::vmread(GUEST_CR0).unwrap_or(0));
    serial::write_str(" cr4=0x");
    write_hex(ops::vmread(GUEST_CR4).unwrap_or(0));
    serial::write_str(" efer=0x");
    write_hex(ops::vmread(GUEST_IA32_EFER).unwrap_or(0));
    serial::write_str(" pde=0x");
    write_hex(pde);
    serial::write_str(" pte=0x");
    write_hex(if ram_hpa != 0 {
        crate::vmx::guest_pt::identity_walk_pte(
            walk,
            cr2,
            ram_hpa,
            GUEST_UEFI_LOW_RAM_BYTES,
        )
    } else {
        0
    });
    serial::write_str(" pml4e=0x");
    write_hex(if ram_hpa != 0 {
        crate::vmx::guest_pt::identity_walk_pml4e(
            walk,
            cr2,
            ram_hpa,
            GUEST_UEFI_LOW_RAM_BYTES,
        )
    } else {
        0
    });
    serial::write_str(" pdpte=0x");
    write_hex(if ram_hpa != 0 {
        crate::vmx::guest_pt::identity_walk_pdpte(
            walk,
            cr2,
            ram_hpa,
            GUEST_UEFI_LOW_RAM_BYTES,
        )
    } else {
        0
    });
    serial::write_str(" pdpte2=0x");
    write_hex(if ram_hpa != 0 {
        crate::vmx::guest_pt::identity_walk_pdpte(
            walk,
            crate::vmx::guest_pt::IDENTITY_MTRR_UC_FLOOR,
            ram_hpa,
            GUEST_UEFI_LOW_RAM_BYTES,
        )
    } else {
        0
    });
    serial::write_str(" pdpte3=0x");
    write_hex(if ram_hpa != 0 {
        crate::vmx::guest_pt::identity_walk_pdpte(
            walk,
            crate::vmx::guest_pt::IDENTITY_MTRR_UC_3G,
            ram_hpa,
            GUEST_UEFI_LOW_RAM_BYTES,
        )
    } else {
        0
    });
    serial::write_str(" rip=0x");
    write_hex(rip);
    serial::write_str(" linear=0x");
    write_hex(linear);
    serial::write_str(" insn=");
    dump_low_ram_insn(linear);
    serial::write_byte(b'\n');
    }
    // ADR-016: injecting this #PF (steering firmware control flow) is a
    // foreign-firmware state mutation. On iron 4e16b59 it made OVMF's own
    // handler dump a real #PF then CpuDeadLoop. Disabled; the `#PF cr2=` dump
    // above already records the fault read-only, and the guest then stops
    // honestly instead of being steered into a NULL-event walk.
    if !RAYNU_F_NO_FW_STATE_MUTATION
        && guest_uefi_firmware_wfe_event_pf(
        crate::devices::ide_cdrom::product_iso_window_armed(),
        guest_uefi_product_iso_pci_ready(
            crate::devices::ide_cdrom::pci_enumerated(),
            crate::devices::guest_virtio_blk::pci_enumerated(),
        ),
        crate::devices::ide_cdrom::ata_io_accesses(),
        FIRMWARE_WFE_RETURN.load(Ordering::Acquire),
        FIRMWARE_WFE_STATE4.load(Ordering::Acquire),
        cr2,
        rip,
    ) {
        return deliver_firmware_wfe_event_pf(cr2, err, rip);
    }
    if guest_uefi_pf_should_deliver_to_guest(rip) {
        // Iron e40bee0: long-mode Linux #PF on the direct map after extra
        // DRAM + Loaded initrd. Do not rebuild OVMF identity tables.
        // Drop #PF/#UD/#GP intercept first (injected #PF would re-exit;
        // M3.10: leftover #UD intercept skips Linux ud2 / alternatives).
        // Restore CR2, then VM-entry inject vector 14 so PIC/LAPIC cannot
        // steal the entry. early_make_pgtable stays in the guest after this.
        // SAFETY: VMX-root; cr2 is the guest #PF linear (canonical).
        // KANI-TARGET: guest-UEFI Linux #PF CR2 restore (outside Proven Core).
        cpu::write_cr2(cr2);
        PF_LINUX_CR2.store(cr2, Ordering::Release);
        LINUX_EXC_INJECT.store(true, Ordering::Release);
        let _ = ops::vmwrite(
            EXCEPTION_BITMAP,
            u64::from(guest_uefi_linux_exception_bitmap()),
        );
        let _ = ops::vmwrite(VM_ENTRY_EXCEPTION_ERROR_CODE, err);
        let _ = ops::vmwrite(
            VM_ENTRY_INTERRUPTION_INFO,
            u64::from(guest_uefi_linux_pf_entry_info()),
        );
        let n = PF_LINUX_DELIVER.fetch_add(1, Ordering::AcqRel);
        if n == 0
            && guest_uefi_linux_earlycon_share_on_linux_deliver(
                true,
                crate::devices::ide_cdrom::product_iso_window_armed(),
            )
        {
            // linux earlycon share TX ring (iron 202312f e820 cut after
            // blocking hypervisor-scan bump).
            serial::set_linux_earlycon_share(true);
        }
        if n < 4 && !linux_iso {
            serial::write_str("boot: guest-UEFI #PF linux deliver n=");
            write_dec(u64::from(n) + 1);
            serial::write_str(" cr2=0x");
            write_hex(cr2);
            serial::write_str(" err=0x");
            write_hex(err);
            serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
        }
        return true;
    }
    if ram_hpa == 0 {
        return false;
    }
    if guest_uefi_pf_should_fix_ram_wp(err, cr2) {
        let k = PF_FIXUPS.fetch_add(1, Ordering::AcqRel);
        if k >= GUEST_UEFI_PF_IDENTITY_CAP {
            serial::write_line("boot: guest-UEFI #PF identity cap");
            return false;
        }
        let r = crate::vmx::guest_pt::identity_fix_ram_wp(
            walk,
            cr2,
            ram_hpa,
            GUEST_UEFI_LOW_RAM_BYTES,
        );
        match r {
            Ok(crate::vmx::guest_pt::IdentityMapKind::Split4K) => {
                // Same TLB shootdown as RAM 1GiB SPLIT n=2. VPID is off, but
                // iron 54a8708 still #PF'd the RW 4K leaf until the cap.
                let _ = ops::vmwrite(GUEST_CR3, walk);
                serial::write_str("boot: guest-UEFI #PF identity SPLIT4K n=");
                write_dec(u64::from(k) + 1);
                serial::write_str(" cr2=0x");
                write_hex(cr2);
                serial::write_byte(b'\n');
                return true;
            }
            Err(crate::vmx::guest_pt::IdentityMapError::AlreadyPresent) => {
                // Iron 54a8708: looping this hit the identity cap. Iron
                // 89c3731: leaf was already RW; identity_fix_ram_wp now
                // ORs R/W on PML4/PDPT first so this path is the true
                // residual (walker and CPU still disagree).
                serial::write_line(
                    "boot: guest-UEFI #PF identity SPLIT4K already RW — not looping",
                );
                return false;
            }
            _ => {
                serial::write_line("boot: guest-UEFI #PF identity SPLIT4K fail");
                return false;
            }
        }
    }
    if !guest_uefi_pf_should_identity_map(err, cr2) {
        if !guest_uefi_pf_should_map_mmio(err, cr2) {
            return false;
        }
        if guest_uefi_rip_is_hole_execute(rip) {
            serial::write_line("boot: guest-UEFI #PF MMIO skip — RIP left 32MiB RAM");
            return false;
        }
        if guest_uefi_rip_is_poison_fill(rip) {
            serial::write_line("boot: guest-UEFI #PF poison fill — not resume");
            return false;
        }
        let k = PF_FIXUPS.fetch_add(1, Ordering::AcqRel);
        if k >= GUEST_UEFI_PF_IDENTITY_CAP {
            serial::write_line("boot: guest-UEFI #PF identity cap");
            return false;
        }
        let mut r = crate::vmx::guest_pt::identity_map_mmio_2m(
            walk,
            cr2,
            ram_hpa,
            GUEST_UEFI_LOW_RAM_BYTES,
        );
        if !matches!(
            r,
            Ok(crate::vmx::guest_pt::IdentityMapKind::Mmio2M)
                | Err(crate::vmx::guest_pt::IdentityMapError::AlreadyPresent)
        ) {
            // Iron a428202: 1GiB PDPTE after firmware retargeted PDPT.
            let _ = guest_uefi_rebuild_sec_identity(ram_hpa, true);
            let sec = guest_uefi_pf_sec_cr3();
            let _ = ops::vmwrite(GUEST_CR3, sec);
            r = crate::vmx::guest_pt::identity_map_mmio_2m(
                sec,
                cr2,
                ram_hpa,
                GUEST_UEFI_LOW_RAM_BYTES,
            );
        } else {
            let _ = ops::vmwrite(GUEST_CR3, walk);
        }
        match r {
            Ok(crate::vmx::guest_pt::IdentityMapKind::Mmio2M)
            | Err(crate::vmx::guest_pt::IdentityMapError::AlreadyPresent) => {
                serial::write_str("boot: guest-UEFI #PF identity MMIO n=");
                write_dec(u64::from(k) + 1);
                serial::write_str(" cr2=0x");
                write_hex(cr2);
                serial::write_str(" pde=0x");
                write_hex(crate::vmx::guest_pt::identity_walk_pde(
                    walk,
                    cr2,
                    ram_hpa,
                    GUEST_UEFI_LOW_RAM_BYTES,
                ));
                serial::write_str(" pdpte2=0x");
                write_hex(crate::vmx::guest_pt::identity_walk_pdpte(
                    walk,
                    crate::vmx::guest_pt::IDENTITY_MTRR_UC_FLOOR,
                    ram_hpa,
                    GUEST_UEFI_LOW_RAM_BYTES,
                ));
                serial::write_str(" pdpte3=0x");
                write_hex(crate::vmx::guest_pt::identity_walk_pdpte(
                    walk,
                    crate::vmx::guest_pt::IDENTITY_MTRR_UC_3G,
                    ram_hpa,
                    GUEST_UEFI_LOW_RAM_BYTES,
                ));
                serial::write_byte(b'\n');
                let gpa32 = guest_uefi_pf_gpa32(cr2);
                if guest_uefi_mmio_needs_scratch(gpa32) {
                    let q = if (err & 2) != 0 {
                        2
                    } else if (err & (1 << 4)) != 0 {
                        4
                    } else {
                        1
                    };
                    if guest_uefi_ept_scratch_on_qual(q) && ept_map_2m_scratch(gpa32) {
                        serial::write_str("boot: guest-UEFI EPT scratch gpa=0x");
                        write_hex(gpa32 & !0x1F_FFFF);
                        serial::write_str(" pf-qual=0x");
                        write_hex(q);
                        serial::write_byte(b'\n');
                    } else if !guest_uefi_ept_scratch_on_qual(q) {
                        let _ = ept_map_2m_hole_ro_sink(gpa32);
                    }
                }
                guest_uefi_split_low_ram_1g(walk, ram_hpa);
                true
            }
            Ok(_) => true,
            Err(e) => {
                serial::write_str("boot: guest-UEFI #PF identity MMIO fail=");
                match e {
                    crate::vmx::guest_pt::IdentityMapError::OutOfRam => {
                        serial::write_str("oor");
                    }
                    crate::vmx::guest_pt::IdentityMapError::TableOutOfRam => {
                        serial::write_str("tbl");
                    }
                    crate::vmx::guest_pt::IdentityMapError::NeedAlloc => {
                        serial::write_str("alloc");
                    }
                    crate::vmx::guest_pt::IdentityMapError::AlreadyPresent => {
                        serial::write_str("present");
                    }
                }
                serial::write_byte(b'\n');
                false
            }
        }
    } else {
    let k = PF_FIXUPS.fetch_add(1, Ordering::AcqRel);
    if k >= GUEST_UEFI_PF_IDENTITY_CAP {
        serial::write_line("boot: guest-UEFI #PF identity cap");
        return false;
    }
    // Iron 471391f: CR3 already HV PML4, 1GiB PDPTE 0xc0000083 over RAM.
    // Split back to the SEC PD. Do not rebuild 4G (ASSERT lastmsr=0x23f).
    // Iron d757a0a: refill the PD (firmware 0xAF-filled it after 1GiB).
    if !guest_uefi_pf_should_load_sec_cr3(cr3) {
        let r = crate::vmx::guest_pt::identity_map_mmio_2m(
            walk,
            cr2,
            ram_hpa,
            GUEST_UEFI_LOW_RAM_BYTES,
        );
        if matches!(
            r,
            Ok(crate::vmx::guest_pt::IdentityMapKind::Mmio2M)
                | Err(crate::vmx::guest_pt::IdentityMapError::AlreadyPresent)
        ) {
            let _ = ops::vmwrite(GUEST_CR3, walk);
            serial::write_str("boot: guest-UEFI #PF identity SPLIT n=");
            write_dec(u64::from(k) + 1);
            serial::write_str(" cr2=0x");
            write_hex(cr2);
            serial::write_byte(b'\n');
            return true;
        }
    }
    let sec = guest_uefi_pf_sec_cr3();
    let used = sec;
    let r = guest_uefi_rebuild_sec_identity(ram_hpa, true);
    let rebuilt = matches!(r, Ok(crate::vmx::guest_pt::IdentityMapKind::Rebuild4G));
    if used != cr3 || rebuilt {
        let _ = ops::vmwrite(GUEST_CR3, used);
    }
    match r {
        Ok(kind) => {
            serial::write_str("boot: guest-UEFI #PF identity ");
            match kind {
                crate::vmx::guest_pt::IdentityMapKind::Large2M => {
                    serial::write_str("2M");
                }
                crate::vmx::guest_pt::IdentityMapKind::Page4K => {
                    serial::write_str("4K");
                }
                crate::vmx::guest_pt::IdentityMapKind::Cr3Sec => {
                    serial::write_str("CR3");
                }
                crate::vmx::guest_pt::IdentityMapKind::Rebuild4G => {
                    serial::write_str("4G");
                }
                crate::vmx::guest_pt::IdentityMapKind::Mmio2M => {
                    serial::write_str("MMIO");
                }
                crate::vmx::guest_pt::IdentityMapKind::Split4K => {
                    serial::write_str("SPLIT4K");
                }
            }
            serial::write_str(" n=");
            write_dec(u64::from(k) + 1);
            if used != cr3 || rebuilt {
                serial::write_str(" cr3=0x");
                write_hex(used);
            }
            if ovmf_should_split_low_ram_1g(
                RAYNU_F_MODE.load(Ordering::Acquire),
                RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire),
                crate::devices::guest_hyperv::enabled(),
            ) {
                let _ = crate::vmx::guest_pt::identity_sync_live_mtrr_uc_hole(
                    ram_hpa,
                    GUEST_UEFI_LOW_RAM_BYTES,
                    used,
                );
            }
            let _ = guest_uefi_split_gpa0_1m_mtrr(used, ram_hpa);
            serial::write_str(" pde0=0x");
            write_hex(crate::vmx::guest_pt::identity_walk_pde(
                used,
                0,
                ram_hpa,
                GUEST_UEFI_LOW_RAM_BYTES,
            ));
            serial::write_str(" pde20=0x");
            write_hex(crate::vmx::guest_pt::identity_walk_pde(
                used,
                GUEST_UEFI_LOW_RAM_BYTES,
                ram_hpa,
                GUEST_UEFI_LOW_RAM_BYTES,
            ));
            serial::write_str(" pde40=0x");
            write_hex(crate::vmx::guest_pt::identity_walk_pde(
                used,
                crate::vmx::guest_pt::IDENTITY_WB_64M,
                ram_hpa,
                GUEST_UEFI_LOW_RAM_BYTES,
            ));
            serial::write_str(" pde6e=0x");
            write_hex(crate::vmx::guest_pt::identity_walk_pde(
                used,
                crate::vmx::guest_pt::IDENTITY_CPU_DXE_IMG,
                ram_hpa,
                GUEST_UEFI_LOW_RAM_BYTES,
            ));
            serial::write_str(" pde4000=0x");
            write_hex(crate::vmx::guest_pt::identity_walk_pde(
                used,
                crate::vmx::guest_pt::IDENTITY_WB_1G,
                ram_hpa,
                GUEST_UEFI_LOW_RAM_BYTES,
            ));
            serial::write_str(" pdpte1=0x");
            write_hex(crate::vmx::guest_pt::identity_walk_pdpte(
                used,
                crate::vmx::guest_pt::IDENTITY_WB_1G,
                ram_hpa,
                GUEST_UEFI_LOW_RAM_BYTES,
            ));
            serial::write_str(" pde8000=0x");
            write_hex(crate::vmx::guest_pt::identity_walk_pde(
                used,
                crate::vmx::guest_pt::IDENTITY_MTRR_UC_FLOOR,
                ram_hpa,
                GUEST_UEFI_LOW_RAM_BYTES,
            ));
            serial::write_str(" pdpte3=0x");
            write_hex(crate::vmx::guest_pt::identity_walk_pdpte(
                used,
                crate::vmx::guest_pt::IDENTITY_MTRR_UC_3G,
                ram_hpa,
                GUEST_UEFI_LOW_RAM_BYTES,
            ));
            serial::write_byte(b'\n');
            guest_uefi_split_low_ram_1g(used, ram_hpa);
            true
        }
        Err(e) => {
            serial::write_str("boot: guest-UEFI #PF identity fail=");
            match e {
                crate::vmx::guest_pt::IdentityMapError::OutOfRam => {
                    serial::write_str("oor");
                }
                crate::vmx::guest_pt::IdentityMapError::TableOutOfRam => {
                    serial::write_str("tbl");
                }
                crate::vmx::guest_pt::IdentityMapError::NeedAlloc => {
                    serial::write_str("alloc");
                }
                crate::vmx::guest_pt::IdentityMapError::AlreadyPresent => {
                    serial::write_str("present");
                }
            }
            serial::write_byte(b'\n');
            false
        }
    }
    }
}
