#[allow(unused_imports)]
use super::*;

/// VM-entry inject of virtio INTx / ATA IRQ 14 / LAPIC LVT when the product ISO is armed.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn try_inject_guest_irq() {
    struct SyncTpr {
        injected: bool,
    }
    impl Drop for SyncTpr {
        fn drop(&mut self) {
            if !crate::devices::lapic_virt::tpr_shadow_active()
                || crate::devices::lapic_virt::apicv_active()
            {
                return;
            }
            let thr = if self.injected {
                0
            } else {
                crate::devices::lapic_virt::blocked_irr_tpr_threshold()
                    .min((crate::devices::lapic_virt::tpr() >> 4) & 0xF)
            };
            // SAFETY: VMX-root resume; this vCPU's VMCS is current.
            let _ = unsafe { ops::vmwrite(TPR_THRESHOLD, u64::from(thr)) };
        }
    }
    let mut sync = SyncTpr { injected: false };
    // An IPI that arrived while this vCPU was running still posted WAKE.
    // Leaving that bit set silences every later `wake_vcpu` poke, including
    // vCPU 0 after a core-0 halt park (ADR-028 P1-A).
    let _ = slot::take_wake_vcpu(slot::current(), slot::current_vcpu());
    if guest_uefi_linux_exc_blocks_irq(
        PF_LINUX_CR2.load(Ordering::Acquire),
        LINUX_EXC_INJECT.swap(false, Ordering::AcqRel),
    ) {
        INJECT_SKIP[INJECT_SKIP_EXC].fetch_add(1, Ordering::AcqRel);
        return;
    }
    // The last VM exit interrupted delivery of an external interrupt we
    // had already INTA'd out of the 8259. Queue that same vector again
    // before taking anything new (iron 0dcc1cea; SDM 26.5.1.2).
    let reinject = REINJECT_INFO.swap(0, Ordering::AcqRel);
    if reinject != 0 {
        let _ = set_guest_uefi_interrupt_window(false);
        let _ = ops::vmwrite(VM_ENTRY_INTERRUPTION_INFO, u64::from(reinject));
        let _ = ops::vmwrite(GUEST_INTERRUPTIBILITY_STATE, 0);
        let _ = ops::vmwrite(GUEST_ACTIVITY_STATE, 0);
        REINJECT_N.fetch_add(1, Ordering::AcqRel);
        return;
    }
    let intr_state = ops::vmread(GUEST_INTERRUPTIBILITY_STATE).unwrap_or(0);
    if crate::devices::lapic_virt::nmi_pending() {
        if intr_state & 0xB == 0 {
            if crate::devices::lapic_virt::take_nmi() {
                let _ = ops::vmwrite(
                    VM_ENTRY_INTERRUPTION_INFO,
                    u64::from(guest_uefi_nmi_entry_info()),
                );
                let _ = ops::vmwrite(GUEST_ACTIVITY_STATE, 0);
                return;
            }
        }
    }
    if !crate::devices::ide_cdrom::product_iso_window_armed() {
        INJECT_SKIP[INJECT_SKIP_UNARMED].fetch_add(1, Ordering::AcqRel);
        // B18 also defers on a datastore host with no product window.
        crate::devices::guest_nvme::redrain_deferred(&guest_uefi_gpa_to_hpa);
        crate::devices::guest_virtio_blk::redrain_deferred(&guest_uefi_gpa_to_hpa);
        return;
    }
    crate::devices::guest_platform::poll_hpet_timers();
    if crate::devices::guest_platform::poll_rtc_timer() {
        b13d9_note_win_rtc_irq();
    }
    let _ = crate::devices::guest_hyperv::poll_stimer_expiry();
    let _ = crate::devices::guest_nvme::poll_completions(&guest_uefi_gpa_to_hpa);
    let _ = crate::devices::guest_virtio_blk::poll_completions(&guest_uefi_gpa_to_hpa);
    crate::devices::guest_nvme::redrain_deferred(&guest_uefi_gpa_to_hpa);
    crate::devices::guest_virtio_blk::redrain_deferred(&guest_uefi_gpa_to_hpa);
    crate::mgmt::megaraid::perc_async_reap_orphans();
    // Paced. Unpaced poll_host_rx() on this resume is per-exit COM2 inb
    // (iron b5e290be chassis off). RayNu-F already uses the paced wrapper.
    crate::devices::guest_uart::poll_host_rx_paced();
    crate::devices::guest_uart::reassert_irq();
    if crate::devices::lapic_virt::apicv_active() {
        let _ = crate::devices::lapic_virt::poll_timer();
        for _ in 0..4 {
            let Some(vec) = crate::devices::guest_irq::take_ioapic_vector() else {
                break;
            };
            crate::devices::lapic_virt::latch_irr(vec);
        }
        crate::devices::lapic_virt::sync_apicv_eoi_bitmap();
        let rvi = crate::devices::lapic_virt::highest_irr_vec().unwrap_or(0);
        let gis = ops::vmread(GUEST_INTR_STATUS).unwrap_or(0);
        if (gis & 0xFF) as u8 != rvi {
            let _ = ops::vmwrite(GUEST_INTR_STATUS, (gis & 0xFF00) | u64::from(rvi));
        }
        let _ = set_guest_uefi_interrupt_window(false);
        if vid_irq_deliverable_now() {
            let _ = ops::vmwrite(GUEST_ACTIVITY_STATE, 0);
            sync.injected = true;
        }
        return;
    }
    // Firmware PIC before leftover IOAPIC pin 2 (BDS CpuSleep needs PIC IRQ 0).
    // Linux after MADT still prefers GSI 2 (iron `a525340`: PIC 0x20 into the
    // IOAPIC IDT at rest_init). firmware PIC before GSI 2.
    // linux GSI 2 before PIC. linux PIC before LAPIC. Not `ISO-INSTALL-OK`.
    // Arm virtual-wire only from the HLT handler so PciBus walks after BOTH-OK
    // do not take IRQ 0 mid-CF8. firmware virtual-wire PIC.
    // firmware virtual-wire AEOI. firmware virtual-wire GSI 2.
    // firmware HLT force IF. firmware HLT skip after inject.
    // firmware HLT activity active. firmware LAPIC timer expiry.
    // IOAPIC I/O over PIT. firmware virtual-wire GSI 14.
    // do not F11 daf3195. do not F11 b26c86a.
    // do not F11 eac424b. do not F11 8e81c2e. iron COM2 eac424b. iron COM2 eac424b IRET-to-HLT.
    let linux = guest_uefi_linux_guest_active(
        serial::linux_earlycon_share(),
        guest_uefi_pf_should_deliver_to_guest(ops::vmread(GUEST_RIP).unwrap_or(0)),
        PF_LINUX_DELIVER.load(Ordering::Acquire) != 0,
    );
    if linux {
        let overlay = crate::devices::guest_serial_answer::apk_overlay_needs_pit();
        let virtio_need = crate::devices::guest_virtio_blk::virtio_needs_pit_over_uart();
        let probe = crate::devices::guest_virtio_blk::virtio_linux_probe_started();
        let both_ok = crate::devices::guest_virtio_blk::virtio_both_driver_ok();
        if let Some(note) = crate::devices::guest_serial_answer::take_setup_withheld_line() {
            serial::write_line_nowait(note);
        }
        if crate::devices::guest_serial_answer::take_media_mounted_log() {
            serial::write_line_nowait(
                "boot: guest-UEFI linux PIC IRQ11 yield until mount (apk; not ISO-INSTALL-OK)",
            );
        }
        if guest_uefi_linux_reassert_virtio_intx(
            overlay,
            both_ok,
            crate::devices::guest_virtio_blk::virtio_isr_latched(),
        ) {
            crate::devices::guest_virtio_blk::reassert_virtio_shared_intx();
            if LINUX_VIRTIO_REASSERT_LOG
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                serial::write_line_nowait(
                    "boot: guest-UEFI linux virtio INTx reassert (apk; not ISO-INSTALL-OK)",
                );
            }
        }
        if guest_uefi_linux_raise_pit_on_resume(overlay, virtio_need, probe, both_ok) {
            linux_raise_overlay_pit_paced();
        }
        linux_prefer_pit_until_driver_ok();
    }
    // firmware skip PIT inject: do not early-return all firmware inject.
    // skip_without_inject stays true for firmware (no PIT wakeup) but ATA
    // 14 / virtio INTx must still VM-entry when unmasked. wait_for_irq
    // stays false (no virtual-wire). do not F11 e70a295.
    let pci_ide = guest_uefi_product_iso_pci_ready(
        crate::devices::ide_cdrom::pci_enumerated(),
        crate::devices::guest_virtio_blk::pci_enumerated(),
    );
    let ataio = crate::devices::ide_cdrom::ata_io_accesses();
    if guest_uefi_firmware_virtual_wire_pic(linux, pci_ide, ataio)
        && crate::devices::guest_irq::firmware_virtual_wire_armed()
    {
        let rflags = ops::vmread(GUEST_RFLAGS).unwrap_or(0);
        let _ = ops::vmwrite(
            GUEST_RFLAGS,
            guest_uefi_firmware_hlt_force_if(linux, pci_ide, ataio, rflags),
        );
        let _ = ops::vmwrite(GUEST_INTERRUPTIBILITY_STATE, 0);
    }
    // firmware arm ATA GSI 14. wait_for_irq stays false so virtual-wire
    // never unmasks pin 14; force-IF cannot inject 0x2E while masked.
    // Do not arm PIT GSI 2 / IRQ 0. do not F11 77f5866.
    if guest_uefi_firmware_arm_ata_gsi14(linux) {
        crate::devices::guest_irq::arm_firmware_ata_gsi14();
    }
    // firmware OVMF ATA vector: EDK2 8259 0x70+6=0x76, not leftover 0x2E.
    // do not inject leftover 0x2E. do not clobber PIC ICW2.
    let ata_vec = crate::devices::guest_irq::firmware_ata_vec();
    let leftover_gsi2 = crate::devices::guest_irq::ioapic_gsi2_armed();
    let linux_gsi2 = crate::devices::guest_irq::linux_ioapic_gsi2_programmed();
    let gsi2_armed = if linux { linux_gsi2 } else { leftover_gsi2 };
    let pic_ready = crate::devices::guest_irq::pic_has_deliverable() && slot::current_vcpu() == 0;
    let mut use_pic = guest_uefi_pic_before_lapic(pic_ready, gsi2_armed, linux);
    if linux
        && leftover_gsi2
        && !linux_gsi2
        && use_pic
        && LINUX_PIC_LEFTOVER_GSI2_LOG
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    {
        serial::write_line_nowait(
            "boot: guest-UEFI linux PIC before leftover GSI 2 (Stage 46; not ISO-INSTALL-OK)",
        );
    }
    let ignore_tpr = guest_uefi_firmware_hlt_ignores_tpr(linux, pci_ide, ataio);
    let prefer_ata = guest_uefi_firmware_prefer_ata_irr(linux, ataio);
    // firmware ATA over PIC: HLT raise_pit PIC IRQ 0 must not skip pin 14
    // or ATA already latched into IRR after take_ioapic.
    let ata_ready = crate::devices::guest_irq::ioapic_ata_ready()
        || crate::devices::lapic_virt::has_irr_vec(ata_vec);
    // firmware PIC ATA: IdeBus EOIs the 8259. Do not skip take_pic when
    // IRQ 14 is the PIC vector (8e581c7 unmask was dead in try_inject).
    if guest_uefi_firmware_ata_over_pic(linux, ata_ready)
        && !guest_uefi_firmware_pic_ata(linux, crate::devices::guest_irq::pic_ata_ready())
    {
        use_pic = false;
    }
    let timer_first = guest_uefi_linux_timer_before_virtio_pic(
        linux,
        crate::devices::lapic_virt::timer_vector_pending(),
    );
    if timer_first {
        use_pic = false;
    }
    // A higher virtio vector latched on this same exit would be taken
    // instead of the timer. Leave the IOAPIC pin for the next exit.
    if !use_pic && !timer_first {
        if prefer_ata && guest_uefi_firmware_take_ioapic_ata(linux) {
        // firmware take IOAPIC ATA: do not latch virtio/UART into IRR
        // that ata_irr_only will not inject. IOAPIC edge no remote IRR:
        // PACKET after IDENTIFY must take pin 14 again without IOAPIC EOI.
            if let Some(vec) = crate::devices::guest_irq::take_ioapic_ata_vector() {
                crate::devices::lapic_virt::latch_irr(vec);
            }
        } else if let Some(vec) = crate::devices::guest_irq::take_ioapic_vector() {
            crate::devices::lapic_virt::latch_irr(vec);
        }
    }
    // firmware prefer ATA IRR: pin 14 is already accepted; 0x2E sits in
    // IRR while CR8>=2 blocks has_deliverable_irr. Do not take_highest_irr
    // (LVT 0xEF). wait_for_irq stays false. flash 489d938.
    let lapic = if prefer_ata && crate::devices::lapic_virt::has_irr_vec(ata_vec) {
        true
    } else if prefer_ata && guest_uefi_firmware_ata_irr_only(linux) {
        // firmware ATA IRR only: LVT 0xEF in IRR is not a firmware inject.
        false
    } else if ignore_tpr {
        crate::devices::lapic_virt::has_pending_irr()
    } else {
        crate::devices::lapic_virt::has_deliverable_irr()
    };
    if !use_pic && !lapic && !timer_first {
        if pic_ready {
            use_pic = true;
        } else {
            INJECT_SKIP[INJECT_SKIP_IDLE].fetch_add(1, Ordering::AcqRel);
            let _ = set_guest_uefi_interrupt_window(false);
            return;
        }
    }
    // firmware force IF for inject. PACKET nIEN=0 after ataio>0 still
    // needs IF so ATA 14 / virtio can VM-entry. Do not arm virtual-wire.
    // skip_pit still drops 0x20. do not F11 77f5866.
    let rflags = guest_uefi_firmware_force_if_for_inject(
        linux,
        ops::vmread(GUEST_RFLAGS).unwrap_or(0),
    );
    if !linux {
        let _ = ops::vmwrite(GUEST_RFLAGS, rflags);
        let _ = ops::vmwrite(GUEST_INTERRUPTIBILITY_STATE, 0);
    }
    let int_state = ops::vmread(GUEST_INTERRUPTIBILITY_STATE).unwrap_or(0);
    if (rflags & (1 << 9)) == 0 || (int_state & 0x3) != 0 {
        INJECT_SKIP[INJECT_SKIP_WINDOW].fetch_add(1, Ordering::AcqRel);
        let _ = set_guest_uefi_interrupt_window(true);
        return;
    }
    // Linux 7 starts an SRCU grace period with irq_work → self-IPI.
    // PIC stays pending; this vector is the one fsnotify is waiting on.
    // A pending LVT timer is taken first. Iron `4ed6522c` cleared the PIC
    // and then injected the higher bit, so `timeout` still never printed.
    let self_vec = if linux && !timer_first {
        crate::devices::lapic_virt::take_self_ipi()
    } else {
        None
    };
    let from_self = self_vec.is_some();
    let Some(vec) = (if timer_first {
        match crate::devices::lapic_virt::take_timer_vector() {
            Some(v) => Some(v),
            None => {
                INJECT_SKIP[INJECT_SKIP_NONE].fetch_add(1, Ordering::AcqRel);
                let _ = set_guest_uefi_interrupt_window(false);
                return;
            }
        }
    } else if let Some(v) = self_vec {
        Some(v)
    } else if use_pic {
        crate::devices::guest_irq::take_pic_vector().map(u32::from)
    } else if prefer_ata {
        crate::devices::lapic_virt::take_irr_vec(ata_vec, true).or_else(|| {
            if guest_uefi_firmware_ata_irr_only(linux) {
                // firmware ATA IRR only. Do not take_highest_irr (LVT 0xEF).
                None
            } else if ignore_tpr {
                crate::devices::lapic_virt::take_highest_irr()
            } else {
                crate::devices::lapic_virt::take_deliverable_vector()
            }
        })
    } else if ignore_tpr {
        crate::devices::lapic_virt::take_highest_irr()
    } else {
        crate::devices::lapic_virt::take_deliverable_vector()
    }) else {
        INJECT_SKIP[INJECT_SKIP_NONE].fetch_add(1, Ordering::AcqRel);
        let _ = set_guest_uefi_interrupt_window(false);
        return;
    };
    if guest_uefi_firmware_skip_pit_inject(linux, vec, ataio) {
        // firmware skip PIT inject. Consumed vec=0x20; do not VM-entry it.
        // PIC prefers slave IRQ 14 over PIT when both pending. Linux still
        // injects 0x20. firmware force IF for inject. do not F11 77f5866.
        // flash 5227ad9. flash 489d938. flash bce5bbb. flash eaa580d. flash 12926eb.
        // firmware prefer ATA IRR. firmware ATA over PIC. firmware ATA IRR only.
        // firmware take IOAPIC ATA. firmware PIC ATA. do not F11 eaa580d.
        // do not F11 bce5bbb.
        // do not F11 489d938. do not F11 e70a295.
        // firmware PIT one-shot after first wake. do not F11 24c5fa6.
        // Not ISO-INSTALL-OK.
        INJECT_SKIP[INJECT_SKIP_PIT].fetch_add(1, Ordering::AcqRel);
        let _ = set_guest_uefi_interrupt_window(false);
        return;
    }
    if let Ok(info) = crate::sched::interrupt::prepare_external_inject(vec) {
        let _ = set_guest_uefi_interrupt_window(false);
        let _ = ops::vmwrite(VM_ENTRY_INTERRUPTION_INFO, info as u64);
        let _ = ops::vmwrite(GUEST_INTERRUPTIBILITY_STATE, 0);
        let _ = ops::vmwrite(GUEST_ACTIVITY_STATE, 0);
        if crate::devices::lapic_virt::tpr_shadow_active() {
            let _ = ops::vmwrite(TPR_THRESHOLD, 0);
        }
        sync.injected = true;
        if guest_uefi_firmware_note_pit_injected(linux, vec, ataio) {
            serial::write_line_nowait(
                "boot: Stage 46 PIT one-shot (not ISO-INSTALL-OK)",
            );
        }
        let n = INJECT_N.fetch_add(1, Ordering::AcqRel);
        if b13d6_win_post_ebs() {
            b13d10_note_inject(slot::current_vcpu(), vec as u8);
        }
        if n < 8 {
            serial::write_str_nowait("boot: Stage 46 inject vec=0x");
            write_hex_nowait(u64::from(vec));
            serial::write_line_nowait(" (not ISO-INSTALL-OK)");
        }
        if from_self {
            static SELF_IPI_LOG: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
            if SELF_IPI_LOG.fetch_add(1, Ordering::AcqRel) < 4 {
                serial::write_str_nowait("boot: RayNu-F lapic self-ipi vec=0x");
                write_hex_nowait(u64::from(vec));
                serial::write_byte_nowait(b'\n');
            }
        }
        if linux
            && use_pic
            && guest_uefi_linux_pic_irq0_vec(vec)
            && LINUX_PIC_IRQ0_LOG
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            serial::write_line_nowait(
                "boot: guest-UEFI linux PIC IRQ0 (Stage 46; not ISO-INSTALL-OK)",
            );
        }
        if linux
            && use_pic
            && guest_uefi_linux_virtio_pic_vec(vec)
            && LINUX_VIRTIO_PIC_LOG
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            serial::write_line_nowait(
                "boot: guest-UEFI linux virtio PIC 11 (Stage 46; not ISO-INSTALL-OK)",
            );
        }
        if linux
            && gsi2_armed
            && guest_uefi_linux_gsi2_before_pic(true)
            && LINUX_GSI2_LOG
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            serial::write_line_nowait(
                "boot: guest-UEFI linux PIT GSI 2 (Stage 46; not ISO-INSTALL-OK)",
            );
        }
    } else {
        INJECT_SKIP[INJECT_SKIP_PREP].fetch_add(1, Ordering::AcqRel);
        let _ = set_guest_uefi_interrupt_window(true);
    }
}

/// After a vCPU is loaded, refresh EOI-exit bitmap and `GUEST_INTR_STATUS.RVI`
/// from this vCPU's live IRR. VID uses RVI on VM-entry; a stale RVI from the
/// previous occupant would hide or invent a deliverable IRQ.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn sync_apicv_on_switch_in() {
    if !crate::devices::lapic_virt::apicv_active() {
        return;
    }
    crate::devices::lapic_virt::sync_apicv_eoi_bitmap();
    let rvi = crate::devices::lapic_virt::highest_irr_vec().unwrap_or(0);
    let gis = ops::vmread(GUEST_INTR_STATUS).unwrap_or(0);
    if (gis & 0xFF) as u8 != rvi {
        let _ = ops::vmwrite(GUEST_INTR_STATUS, (gis & 0xFF00) | u64::from(rvi));
    }
}

/// True when VID can deliver a pending IRQ on this VM-entry: APICv is on,
/// IRR beats PPR, `RFLAGS.IF` is 1, and STI/MOV-SS blocking is clear.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn vid_irq_deliverable_now() -> bool {
    crate::devices::lapic_virt::apicv_active()
        && crate::devices::lapic_virt::has_deliverable_irr()
        && (ops::vmread(GUEST_RFLAGS).unwrap_or(0) & (1 << 9)) != 0
        && (ops::vmread(GUEST_INTERRUPTIBILITY_STATE).unwrap_or(0) & 0x3) == 0
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn set_guest_uefi_interrupt_window(on: bool) -> Result<(), ()> {
    let cur = ops::vmread(PRIMARY_PROC_BASED_VM_EXEC_CONTROL).map_err(|_| ())? as u32;
    let next = if on {
        cur | CPU_BASED_INTERRUPT_WINDOW_EXITING
    } else {
        cur & !CPU_BASED_INTERRUPT_WINDOW_EXITING
    };
    ops::vmwrite(PRIMARY_PROC_BASED_VM_EXEC_CONTROL, next as u64).map_err(|_| ())
}
