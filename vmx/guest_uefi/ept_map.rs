#[allow(unused_imports)]
use super::*;

#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_ept(gpa: u64, qual: u64) -> bool {
    if crate::devices::guest_virtio_blk::is_virtio_bar_gpa(gpa) {
        return handle_virtio_bar_ept(gpa, qual);
    }
    if crate::devices::guest_nvme::covers(gpa) {
        return handle_nvme_bar_ept(gpa, qual);
    }
    if crate::devices::guest_e1000e::covers(gpa) {
        return handle_e1000e_bar_ept(gpa, qual);
    }
    if crate::devices::guest_irq::is_ioapic_gpa(gpa) {
        return handle_ioapic_ept(gpa, qual);
    }
    if crate::devices::guest_platform::is_hpet_gpa(gpa) {
        return handle_hpet_ept(gpa, qual);
    }
    if crate::devices::guest_platform::is_ecam_gpa(gpa) {
        return handle_ecam_ept(gpa, qual);
    }
    if crate::devices::lapic_virt::is_xapic_mmio_gpa(gpa) {
        return handle_xapic_ept(gpa, qual);
    }
    if crate::devices::guest_platform::is_xapic_2m_gpa(gpa) {
        serial::write_str("boot: guest-UEFI EPT xAPIC gpa=0x");
        write_hex(gpa);
        serial::write_byte(b'\n');
        return false;
    }
    // Iron COM2 e0d5c55: WFE return hit, then EPT 0x34 at ZeroMem
    // rip=0x7ec8f6ff. Host-zero dest + RWE-replace report-RAM so the
    // dword loop does not stall. Not a second WaitForEvent unwind.
    let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
    let pci_ide = guest_uefi_product_iso_pci_ready(
        crate::devices::ide_cdrom::pci_enumerated(),
        crate::devices::guest_virtio_blk::pci_enumerated(),
    );
    if guest_uefi_firmware_zeromem_ept(
        crate::devices::ide_cdrom::product_iso_window_armed(),
        pci_ide,
        crate::devices::ide_cdrom::ata_io_accesses(),
        FIRMWARE_WFE_RETURN.load(Ordering::Acquire),
        rip,
    ) {
        firmware_zeromem_ept_fill(gpa, qual, rip);
    }
    // Iron b25d75b / 577c9eb: firmware PT stores in the MTRR/PCI hole must
    // land on a dedicated scratch HPA. Iron da2c9c4: bit 2 fetch + bit 8
    // walk (qual=0x184) is a PTE *read*; scratch only data-write (bit 1).
    let hole = guest_uefi_mmio_needs_scratch(gpa);
    // Iron 19b0c11: 1GiB PDPTE over 0-1GiB made RIP 0x27e22d5 present.
    // Split PDPT[0] back to RAM-only 2MiB. Do not load SEC CR3 here
    // (CR3=0 before 4G n=1 is a #PF path, not every EPT).
    let ram_hpa = RAM_HPA.load(Ordering::Acquire);
    let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0);
    if ram_hpa != 0 && cr3 != 0 {
        guest_uefi_split_low_ram_1g(cr3, ram_hpa);
    }
    if hole
        && guest_uefi_ept_qual_is_fetch(qual)
        && !guest_uefi_ept_qual_is_walk(qual)
    {
        serial::write_str("boot: guest-UEFI EPT fetch hole — not X gpa=0x");
        write_hex(guest_uefi_pf_gpa32(gpa) & !0x1F_FFFF);
        serial::write_str(" qual=0x");
        write_hex(qual);
        serial::write_byte(b'\n');
        return false;
    }
    if hole && guest_uefi_ept_scratch_on_qual(qual) {
        if ept_map_2m_scratch(gpa) {
            serial::write_str("boot: guest-UEFI EPT scratch gpa=0x");
            write_hex(guest_uefi_pf_gpa32(gpa) & !0x1F_FFFF);
            serial::write_str(" qual=0x");
            write_hex(qual);
            serial::write_byte(b'\n');
            maybe_print_dxe();
            return true;
        }
        serial::write_str("boot: guest-UEFI EPT scratch cap gpa=0x");
        write_hex(guest_uefi_pf_gpa32(gpa) & !0x1F_FFFF);
        serial::write_str(" qual=0x");
        write_hex(qual);
        serial::write_byte(b'\n');
        // Do not RW-sink a hole store onto the shared HPET zero page
        // (iron 577c9eb). Stop rather than discard PT writes.
        return false;
    }
    if hole
        && !guest_uefi_ept_scratch_on_qual(qual)
        && guest_uefi_ept_hole_ro_on_qual(qual)
        && ept_map_2m_hole_ro_sink(gpa)
    {
        let n = SINK_MAPS.fetch_add(1, Ordering::AcqRel);
        if n < 4 {
            serial::write_str("boot: guest-UEFI EPT hole ro gpa=0x");
            write_hex(guest_uefi_pf_gpa32(gpa) & !0x1F_FFFF);
            serial::write_str(" qual=0x");
            write_hex(qual);
            serial::write_byte(b'\n');
        }
        maybe_print_dxe();
        return true;
    }
    // Iron fad19b2: CMOS 2GiB LowMemory heap at gpa=0x7bddd000. Map a
    // dedicated 2MiB WB HPA (not UC scratch, not sink zeros). Cap stops.
    if guest_uefi_report_ram_should_map(gpa) {
        if ept_map_2m_report_ram(gpa) {
            let n = REPORT_RAM_MAPS.fetch_add(1, Ordering::AcqRel);
            if n < 8 {
                serial::write_str("boot: guest-UEFI EPT report-RAM gpa=0x");
                write_hex(gpa);
                serial::write_str(" hpa=0x");
                write_hex(report_ram_hpa_for(guest_uefi_report_ram_gpa_2m(gpa)));
                serial::write_byte(b'\n');
            }
            maybe_print_dxe();
            guest_uefi_paint_live_uc_hole_now();
            guest_uefi_patch_cpu_flush_all_mapped();
            return true;
        }
        // linux earlycon EPT cap nowait (share hushes write_str; iron
        // `113a08a` PAT then quiet would hide a cap stop).
        if serial::linux_earlycon_share() {
            serial::write_line_nowait("boot: guest-UEFI EPT report-RAM cap");
        } else {
            serial::write_str("boot: guest-UEFI EPT report-RAM cap gpa=0x");
            write_hex(gpa);
            serial::write_byte(b'\n');
        }
        return false;
    }
    // Iron cc7d78a: PCI-hole store (gpa=0xC01DF1B7) after 4G identity. Sink-resume
    // unbacked MMIO; do not identity-map as RAM (ADR-004).
    if crate::devices::guest_platform::is_platform_sink_gpa(gpa) && ept_map_2m_sink(gpa) {
        SINK_MAPS.fetch_add(1, Ordering::AcqRel);
        if SINK_MAPS.load(Ordering::Acquire) <= 8 {
            serial::write_str("boot: guest-UEFI EPT sink gpa=0x");
            write_hex(gpa);
            serial::write_byte(b'\n');
        }
        maybe_print_dxe();
        return true;
    }
    if serial::linux_earlycon_share() {
        serial::write_line_nowait("boot: guest-UEFI EPT violation");
    } else {
        serial::write_str("boot: guest-UEFI EPT violation gpa=0x");
        write_hex(gpa);
        serial::write_byte(b'\n');
    }
    false
}

/// Map a 4 KiB xAPIC page at `0xFEE00000` (rest of the 2 MiB → sink zeros).
/// Product ISO: PTE[0] stays empty so GetApicVersion / CUR_COUNT / EOI trap
/// into [`handle_xapic_ept`]. Lab stub keeps the filled static page.
///
/// INVARIANTS:
/// - Does not clobber an existing PD leaf (2 MiB sink must not already be there)
/// - Lab: version register in `lapic_hpa` is [`crate::devices::lapic_virt::XAPIC_VERSION`]
/// - Product: 4 KiB[0] unmapped (trap); not a zero sink (iron `ad78f12`)
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_install_xapic_4k(pt_hpa: u64, lapic_hpa: u64, trap: bool) -> bool {
    let pml4 = EPT_PML4.load(Ordering::Acquire);
    let sink = SINK_HPA.load(Ordering::Acquire);
    let gpa = crate::devices::lapic_virt::APIC_GPA;
    if pml4 == 0 || (pt_hpa & 0xfff) != 0 || (lapic_hpa & 0xfff) != 0 {
        return false;
    }
    let pml4_i = ((gpa >> 39) & 0x1ff) as usize;
    let e0 = core::ptr::read_volatile((pml4 as *const u64).add(pml4_i));
    if e0 & 0b111 == 0 {
        return false;
    }
    let pdpt = e0 & !0xfff;
    let pdpt_i = ((gpa >> 30) & 0x1ff) as usize;
    let e1 = core::ptr::read_volatile((pdpt as *const u64).add(pdpt_i));
    if e1 & 0b111 == 0 || (e1 & (1 << 7)) != 0 {
        return false;
    }
    let pd = e1 & !0xfff;
    let pd_i = ((gpa >> 21) & 0x1ff) as usize;
    let e2 = core::ptr::read_volatile((pd as *const u64).add(pd_i));
    if e2 & 0b111 != 0 {
        return false;
    }
    core::ptr::write_bytes(pt_hpa as *mut u8, 0, 4096);
    let pt = pt_hpa as *mut u64;
    let zero_hpa = if sink != 0 { sink } else { lapic_hpa };
    for i in 0..512u64 {
        if i == 0 && trap {
            continue;
        }
        let hpa = if i == 0 { lapic_hpa } else { zero_hpa };
        if !admit_hpa(hpa, 4096) {
            return false;
        }
        core::ptr::write_volatile(pt.add(i as usize), crate::memory::ept_hw::ept_leaf_4k(hpa, 0));
    }
    core::ptr::write_volatile((pd as *mut u64).add(pd_i), crate::memory::ept_hw::ept_link(pt_hpa));
    crate::arch::host_smp::invept_everywhere();
    true
}

/// Record this slot's xAPIC PT and APIC-access page after the trap map.
pub(super) fn note_xapic_pages(pt_hpa: u64, lapic_hpa: u64) {
    XAPIC_PT_HPA.store(pt_hpa, Ordering::Release);
    APIC_ACCESS_HPA.store(lapic_hpa, Ordering::Release);
    APIC_ACCESS_ADMITTED.store(false, Ordering::Release);
}

/// Map or trap slot `s`'s APIC-access page at GPA `0xFEE0_0000`.
///
/// Indexes `XAPIC_PT_HPA`, `APIC_ACCESS_HPA`, and `APIC_ACCESS_ADMITTED` by
/// `s`, never `slot::current()`. `enable == true` admits `lapic` once through
/// [`admit_hpa_for_slot`] and writes `xapic_pt[0]` R/W. `enable == false`
/// restores the trap PTE. Never shares one APIC-access HPA across slots (`I3`).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_set_xapic_apic_access_map_for(s: usize, enable: bool) -> Option<u64> {
    if s >= crate::guest::slot::MAX_GUESTS {
        return None;
    }
    let pt_hpa = XAPIC_PT_HPA.of(s).load(Ordering::Acquire);
    let lapic = APIC_ACCESS_HPA.of(s).load(Ordering::Acquire);
    if pt_hpa == 0 || lapic == 0 || (pt_hpa & 0xFFF) != 0 || (lapic & 0xFFF) != 0 {
        return None;
    }
    let pt = pt_hpa as *mut u64;
    if enable {
        if !APIC_ACCESS_ADMITTED.of(s).load(Ordering::Acquire) {
            if !admit_hpa_for_slot(s, lapic, 4096) {
                return None;
            }
            APIC_ACCESS_ADMITTED.of(s).store(true, Ordering::Release);
        }
        core::ptr::write_volatile(pt, crate::memory::ept_hw::ept_leaf_4k(lapic, 0));
        crate::arch::host_smp::invept_everywhere();
        Some(lapic)
    } else {
        core::ptr::write_volatile(pt, 0);
        crate::arch::host_smp::invept_everywhere();
        None
    }
}

/// Split the HPET 2 MiB sink: 4 KiB[0] unmapped (IOAPIC trap), rest UC sink.
///
/// INVARIANTS:
/// - Product ISO only; lab keeps the 2 MiB HPET leaf
/// - PD leaf at `0xFEC00000` must be empty (do not map 2 MiB first)
/// - HPET at `0xFED00000` stays on `SINK_HPA + HPET_SINK_OFF`
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_install_ioapic_trap(pt_hpa: u64) -> bool {
    let pml4 = EPT_PML4.load(Ordering::Acquire);
    let sink = SINK_HPA.load(Ordering::Acquire);
    let gpa = crate::devices::guest_platform::HPET_SINK_PAGE;
    if pml4 == 0 || sink == 0 || (pt_hpa & 0xfff) != 0 || (sink & 0x1F_FFFF) != 0 {
        return false;
    }
    let pml4_i = ((gpa >> 39) & 0x1ff) as usize;
    let e0 = core::ptr::read_volatile((pml4 as *const u64).add(pml4_i));
    if e0 & 0b111 == 0 {
        return false;
    }
    let pdpt = e0 & !0xfff;
    let pdpt_i = ((gpa >> 30) & 0x1ff) as usize;
    let e1 = core::ptr::read_volatile((pdpt as *const u64).add(pdpt_i));
    if e1 & 0b111 == 0 || (e1 & (1 << 7)) != 0 {
        return false;
    }
    let pd = e1 & !0xfff;
    let pd_i = ((gpa >> 21) & 0x1ff) as usize;
    let e2 = core::ptr::read_volatile((pd as *const u64).add(pd_i));
    if e2 & 0b111 != 0 {
        return false;
    }
    core::ptr::write_bytes(pt_hpa as *mut u8, 0, 4096);
    let pt = pt_hpa as *mut u64;
    // Index 0 is IOAPIC `0xFEC00000`. Index 256 is HPET `0xFED00000`.
    // Both stay unmapped so every guest access traps.
    for i in 1..512u64 {
        if i == 256 {
            continue;
        }
        let hpa = sink + i * 4096;
        if !admit_hpa(hpa, 4096) {
            return false;
        }
        core::ptr::write_volatile(pt.add(i as usize), crate::memory::ept_hw::ept_leaf_4k(hpa, 0));
    }
    core::ptr::write_volatile((pd as *mut u64).add(pd_i), crate::memory::ept_hw::ept_link(pt_hpa));
    crate::arch::host_smp::invept_everywhere();
    true
}

/// Unmap the 4 KiB virtio BAR inside a present 2 MiB EPT leaf (scratch).
///
/// INVARIANTS:
/// - Empty PD leaf already traps (return true)
/// - Large page is split to 4 KiB; BAR index is not-present
/// - Existing PT: only that PTE is cleared
/// - iso=0 never calls this (queues off → BAR GPA 0)
///
/// virtio BAR trap over scratch. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_split_2m_trap_4k(gpa: u64) -> bool {
    let pml4 = EPT_PML4.load(Ordering::Acquire);
    if pml4 == 0 || !guest_uefi_virtio_bar_should_trap(gpa) {
        return false;
    }
    let pml4_i = ((gpa >> 39) & 0x1ff) as usize;
    let e0 = core::ptr::read_volatile((pml4 as *const u64).add(pml4_i));
    if e0 & 0b111 == 0 {
        return true;
    }
    let pdpt = e0 & !0xfff;
    let pdpt_i = ((gpa >> 30) & 0x1ff) as usize;
    let e1 = core::ptr::read_volatile((pdpt as *const u64).add(pdpt_i));
    if e1 & 0b111 == 0 || (e1 & (1 << 7)) != 0 {
        return false;
    }
    let pd = e1 & !0xfff;
    let pd_i = ((gpa >> 21) & 0x1ff) as usize;
    let e2 = core::ptr::read_volatile((pd as *const u64).add(pd_i));
    let pt_i = ((gpa >> 12) & 0x1ff) as usize;
    if e2 & 0b111 == 0 {
        return true;
    }
    if (e2 & (1 << 7)) == 0 {
        let pt = e2 & !0xfff;
        core::ptr::write_volatile((pt as *mut u64).add(pt_i), 0);
        crate::arch::host_smp::invept_everywhere();
        return true;
    }
    // A slot built after boot splits from its own table pool; slot 0
    // from the boot frame pool, as before.
    let pt_hpa = match slot_pool_page() {
        Some(p) => p,
        None => {
            let Some(p) = with_e4_alloc(|alloc| alloc_phys(alloc)).flatten() else {
                return false;
            };
            p
        }
    };
    if (pt_hpa & 0xfff) != 0 {
        return false;
    }
    let hpa_2m = e2 & !0x1F_FFFF;
    let mt = (e2 >> 3) & 7;
    core::ptr::write_bytes(pt_hpa as *mut u8, 0, 4096);
    let pt = pt_hpa as *mut u64;
    for i in 0..512u64 {
        if i as usize == pt_i {
            continue;
        }
        let hpa = hpa_2m + i * 4096;
        if !admit_hpa(hpa, 4096) {
            return false;
        }
        core::ptr::write_volatile(pt.add(i as usize), crate::memory::ept_hw::ept_leaf_4k(hpa, mt));
    }
    core::ptr::write_volatile((pd as *mut u64).add(pd_i), crate::memory::ept_hw::ept_link(pt_hpa));
    crate::arch::host_smp::invept_everywhere();
    true
}

/// Trap programmed virtio BAR0 pages so Linux ioremap is not scratch RAM.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_trap_programmed_virtio_bars() {
    if let Some(bar) = crate::devices::guest_nvme::bar_gpa() {
        if bar < 0x1_0000_0000 {
            for p in 0..4u64 {
                let _ = ept_split_2m_trap_4k(bar + p * 0x1000);
            }
        }
    }
    if let Some(b0) = crate::devices::guest_e1000e::bar0_gpa() {
        for p in 0..32u64 {
            let _ = ept_split_2m_trap_4k(b0 + p * 0x1000);
        }
    }
    if let Some(b3) = crate::devices::guest_e1000e::bar3_gpa() {
        for p in 0..4u64 {
            let _ = ept_split_2m_trap_4k(b3 + p * 0x1000);
        }
    }
    if !crate::devices::guest_virtio_blk::queues_armed() {
        return;
    }
    if let Some(bar) = crate::devices::guest_virtio_net::bar_gpa() {
        let _ = ept_split_2m_trap_4k(bar);
    }
    for bar in crate::devices::guest_virtio_blk::mmio_programmed_bar_gpas() {
        if !guest_uefi_virtio_bar_should_trap(bar) {
            continue;
        }
        let ok = ept_split_2m_trap_4k(bar);
        if guest_uefi_virtio_bar_overlaps_scratch(bar) {
            static N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
            if N.fetch_add(1, Ordering::AcqRel) < 4 {
                serial::write_str_nowait("boot: guest-UEFI virtio BAR trap gpa=0x");
                write_hex_nowait(bar);
                serial::write_str_nowait(" ok=");
                write_dec_nowait(u64::from(ok));
                serial::write_line_nowait(" (not ISO-INSTALL-OK)");
            }
        }
    }
}

/// Link an empty PD under `pdpt_i` so 2 MiB sink-resume can fill leaves.
///
/// 4G identity CR3 (iron `cc7d78a`) makes 1–3 GiB present in guest PT;
/// firmware-alias EPT only had PDPT[0] (32 MiB RAM) and PDPT[3] (flash).
///
/// SAFETY: `pd_hpa` is an exclusive 4 KiB frame from the guest-UEFI allocator.
/// `EPT_PML4` is the private alias EPT (not E4 SHELL).
/// KANI-TARGET: guest-UEFI EPT PDPT link for PCI-hole sink (outside Proven Core).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_link_empty_pd(pdpt_i: usize, pd_hpa: u64) -> bool {
    let pml4 = EPT_PML4.load(Ordering::Acquire);
    if pml4 == 0 || pdpt_i > 511 || (pd_hpa & 0xfff) != 0 {
        return false;
    }
    let e0 = core::ptr::read_volatile((pml4 as *const u64).add(0));
    if e0 & 0b111 == 0 {
        return false;
    }
    let pdpt = e0 & !0xfff;
    let e1 = core::ptr::read_volatile((pdpt as *const u64).add(pdpt_i));
    if e1 & 0b111 != 0 {
        return true;
    }
    core::ptr::write_bytes(pd_hpa as *mut u8, 0, 4096);
    core::ptr::write_volatile((pdpt as *mut u64).add(pdpt_i), crate::memory::ept_hw::ept_link(pd_hpa));
    crate::arch::host_smp::invept_everywhere();
    true
}

/// Two 2 MiB WB frames at `0xE0000000`, PAT ignored, so a guest
/// `ioremap_wc` of the GOP surface stays coherent with host reads.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn arm_e11_framebuffer() {
    let slot = slot::current();
    let (mut h0, mut h1) = crate::mgmt::fb_console::slot_hpas(slot);
    if h0 == 0 || h1 == 0 {
        let Some(a) = crate::boot::handoff::take_report_ram_extra_2m() else {
            serial::write_line("boot: E11 gop fb skip");
            return;
        };
        let Some(b) = crate::boot::handoff::take_report_ram_extra_2m() else {
            serial::write_line("boot: E11 gop fb skip");
            return;
        };
        h0 = a;
        h1 = b;
    }
    // SAFETY: exclusive 2 MiB frames from the leftover-DRAM bump, or the
    // frames this slot already owns. KANI-TARGET: E11 framebuffer zero
    // (outside Proven Core).
    core::ptr::write_bytes(h0 as *mut u8, 0, 2 * 1024 * 1024);
    core::ptr::write_bytes(h1 as *mut u8, 0, 2 * 1024 * 1024);
    let ok0 = ept_map_2m_hpa_mt(0xE000_0000, h0, true, true, GUEST_UEFI_EPT_MT_WB, true, true);
    let ok1 = ept_map_2m_hpa_mt(0xE020_0000, h1, true, true, GUEST_UEFI_EPT_MT_WB, true, true);
    if !ok0 || !ok1 {
        serial::write_line("boot: E11 gop fb map failed");
        return;
    }
    crate::mgmt::fb_console::set_slot_hpas(slot, h0, h1);
    serial::write_str("boot: E11 gop fb gpa=0xe0000000 hpa0=0x");
    write_hex(h0);
    serial::write_str(" hpa1=0x");
    write_hex(h1);
    serial::write_line(" 1024x768x32");
}

/// Register the HPA before a leaf PTE is written.
///
/// Each slot owns its own `SINK_HPA` and `HOLE_ZERO_HPA` (both `PerGuest`,
/// 2 MiB aligned). A 4 KiB leaf inside either window is recorded as that
/// slot's one exclusive 2 MiB span, so an IOAPIC or xAPIC split stays one
/// row. Overlap with another slot does not write the PTE.
#[cfg(target_os = "uefi")]
fn admit_hpa(hpa: u64, bytes: u64) -> bool {
    admit_hpa_for_slot(crate::guest::slot::current(), hpa, bytes)
}

/// Admit `hpa` for slot `s` without consulting `slot::current()`.
#[cfg(target_os = "uefi")]
fn admit_hpa_for_slot(s: usize, hpa: u64, bytes: u64) -> bool {
    const TWO_M: u64 = 2 * 1024 * 1024;
    if s >= crate::guest::slot::MAX_GUESTS {
        return false;
    }
    let slot = s as u8;
    let sink = SINK_HPA.of(s).load(Ordering::Acquire);
    let zero = HOLE_ZERO_HPA.of(s).load(Ordering::Acquire);
    let (reg_hpa, reg_bytes) = if sink != 0
        && sink & (TWO_M - 1) == 0
        && hpa >= sink
        && hpa.saturating_add(bytes) <= sink.saturating_add(TWO_M)
    {
        (sink, TWO_M)
    } else if zero != 0
        && zero & (TWO_M - 1) == 0
        && hpa >= zero
        && hpa.saturating_add(bytes) <= zero.saturating_add(TWO_M)
    {
        (zero, TWO_M)
    } else {
        (hpa, bytes)
    };
    crate::memory::ept::register_hpa_span(
        slot,
        reg_hpa,
        reg_bytes,
        crate::memory::ept::HpaSpanClass::Exclusive,
    )
    .is_ok()
}

/// Map a 2 MiB EPT leaf for `gpa` to `hpa` (outside Proven Core).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_map_2m_hpa(gpa: u64, hpa: u64, replace: bool) -> bool {
    ept_map_2m_hpa_rwe(gpa, hpa, replace, true)
}

/// `write=false` is R only (no W, no X). Iron `19b0c11` R+X executed zeros.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_map_2m_hpa_rwe(gpa: u64, hpa: u64, replace: bool, write: bool) -> bool {
    ept_map_2m_hpa_mt(gpa, hpa, replace, write, 0, true, false)
}

/// `mt` is the EPT leaf memory type (0 = UC scratch/sink; 6 = WB RAM).
/// `invept=false` batches product-ISO report-RAM EPT pre-map (one INVEPT).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_map_2m_hpa_mt(
    gpa: u64,
    hpa: u64,
    replace: bool,
    write: bool,
    mt: u64,
    invept: bool,
    ignore_pat: bool,
) -> bool {
    let pml4 = EPT_PML4.load(Ordering::Acquire);
    if pml4 == 0 || hpa == 0 || (hpa & ((1 << 21) - 1)) != 0 {
        return false;
    }
    let pml4_i = ((gpa >> 39) & 0x1ff) as usize;
    let e0 = core::ptr::read_volatile((pml4 as *const u64).add(pml4_i));
    if e0 & 0b111 == 0 {
        return false;
    }
    let pdpt = e0 & !0xfff;
    let pdpt_i = ((gpa >> 30) & 0x1ff) as usize;
    let e1 = core::ptr::read_volatile((pdpt as *const u64).add(pdpt_i));
    if e1 & 0b111 == 0 || (e1 & (1 << 7)) != 0 {
        return false;
    }
    let pd = e1 & !0xfff;
    let pd_i = ((gpa >> 21) & 0x1ff) as usize;
    let e2 = core::ptr::read_volatile((pd as *const u64).add(pd_i));
    let mut want = crate::memory::ept_hw::ept_leaf_large(hpa, mt);
    if ignore_pat {
        // SDM 28.2.6 bit 6: ignore guest PAT so ioremap_wc stays WB-coherent
        // with host reads of the same frames.
        want |= 1 << 6;
    }
    if !write {
        // SDM 28.2.2: bit 0 read, bit 1 write, bit 2 execute.
        want &= !0b110;
        if guest_uefi_ept_hole_ro_allows_execute() {
            want |= 0b100;
        }
    }
    if e2 & 0b111 != 0 {
        if e2 == want {
            return admit_hpa(hpa, 2 * 1024 * 1024);
        }
        if !replace {
            return true;
        }
    }
    if !admit_hpa(hpa, 2 * 1024 * 1024) {
        return false;
    }
    core::ptr::write_volatile((pd as *mut u64).add(pd_i), want);
    if invept {
        crate::arch::host_smp::invept_everywhere();
    }
    true
}

/// Hole data-read: dedicated zero 2MiB as R (no X). Never SINK_HPA (live HPET).
/// Iron `f93caee`: RO-sink onto HPET then leftover CR2 `0x9896808086`
/// RIP `0x300001` poison fill. A store upgrades via scratch.
/// Iron `19b0c11`: R+X let fetch at `0x27e22d5` execute zeros.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_map_2m_hole_ro_sink(gpa: u64) -> bool {
    let zero = HOLE_ZERO_HPA.load(Ordering::Acquire);
    let sink = SINK_HPA.load(Ordering::Acquire);
    if !guest_uefi_hole_ro_uses_dedicated_zero(zero, sink) {
        return false;
    }
    let g = guest_uefi_pf_gpa32(gpa);
    ept_map_2m_hpa_rwe(g, zero, false, false)
}

/// Map a 2 MiB sink leaf for `gpa` in the private guest-UEFI EPT (outside Proven Core).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_map_2m_sink(gpa: u64) -> bool {
    let sink = SINK_HPA.load(Ordering::Acquire);
    ept_map_2m_hpa(gpa, sink, false)
}

/// Iron `b25d75b` / `577c9eb`: persist firmware stores in the MTRR/PCI hole
/// (not the HPET sink). One dedicated 2 MiB HPA per 2 MiB GPA.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_map_2m_scratch(gpa: u64) -> bool {
    if !guest_uefi_mmio_needs_scratch(gpa) {
        return false;
    }
    let g = guest_uefi_pf_gpa32(gpa);
    let hpa = mmio_scratch_hpa_for(g);
    if hpa == 0 {
        return false;
    }
    ept_map_2m_hpa(g, hpa, true)
}

/// Iron `d6b012a`: CpuFlush is LZMA in `OVMF.fd`. Patch decompressed report-RAM.
/// Map-time HPA is still empty (firmware memcpy fills after EPT resume). Scan
/// every mapped slot on later exits (tick / paint) before CpuDxe ASSERT.
/// Iron `f0781bb`: first slot `n=2` then return left CpuDxe unpatched.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_uefi_patch_cpu_flush_mapped(hpa: u64) {
    if hpa == 0 {
        return;
    }
    // SAFETY: exclusive 2 MiB report-RAM HPA already EPT-mapped WB.
    // KANI-TARGET: live CpuFlush jnz nop (outside Proven Core).
    let buf =
        core::slice::from_raw_parts_mut(hpa as *mut u8, GUEST_UEFI_REPORT_RAM_PAGE as usize);
    let n = guest_uefi_patch_cpu_flush_unsupported(buf);
    if n == 0 {
        return;
    }
    let total = CPU_FLUSH_PATCHED.fetch_add(n, Ordering::AcqRel);
    if total == 0 {
        serial::write_str("boot: guest-UEFI CpuFlush FlushType-any WBINVD n=");
        write_dec(u64::from(n));
        serial::write_byte(b'\n');
    } else {
        serial::write_str("boot: guest-UEFI CpuFlush extra WBINVD n=");
        write_dec(u64::from(n));
        serial::write_str(" total=");
        write_dec(u64::from(total.saturating_add(n)));
        serial::write_byte(b'\n');
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_uefi_patch_cpu_flush_all_mapped() {
    if !ovmf_should_split_low_ram_1g(
        RAYNU_F_MODE.load(Ordering::Acquire),
        RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire),
        crate::devices::guest_hyperv::enabled(),
    ) {
        return;
    }
    // cpu_flush leftover per walk; high GPA first (heap / iron 0x7EE68FA0).
    let mut patched = CPU_FLUSH_PATCHED.load(Ordering::Acquire) != 0;
    let mut budget = if patched {
        0
    } else {
        GUEST_UEFI_CPU_FLUSH_LEFTOVER_PER_WALK
    };
    let mut skipped = 0u32;
    for i in (0..REPORT_RAM_ARRAY).rev() {
        let hpa = REPORT_RAM_HPA[i].load(Ordering::Acquire);
        let gpa = REPORT_RAM_GPA[i].load(Ordering::Acquire);
        if hpa == 0 || gpa == u64::MAX {
            continue;
        }
        if guest_uefi_cpu_flush_skip_mapped(gpa, patched) || budget == 0 {
            skipped = skipped.saturating_add(1);
            continue;
        }
        budget = budget.saturating_sub(1);
        guest_uefi_patch_cpu_flush_mapped(hpa);
        if CPU_FLUSH_PATCHED.load(Ordering::Acquire) != 0 {
            patched = true;
            budget = 0;
        }
    }
    if skipped != 0 && !CPU_FLUSH_SKIP_LOG.swap(true, Ordering::AcqRel) {
        serial::write_str("boot: guest-UEFI cpu-flush skip leftover pre-map n=");
        write_dec(u64::from(skipped));
        serial::write_byte(b'\n');
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_uefi_count_cpu_flush_jnz_mapped() -> u32 {
    let mut n = 0u32;
    let patched = CPU_FLUSH_PATCHED.load(Ordering::Acquire) != 0;
    for i in 0..REPORT_RAM_ARRAY {
        let hpa = REPORT_RAM_HPA[i].load(Ordering::Acquire);
        let gpa = REPORT_RAM_GPA[i].load(Ordering::Acquire);
        if hpa == 0 || gpa == u64::MAX {
            continue;
        }
        if guest_uefi_cpu_flush_skip_mapped(gpa, patched)
            || gpa < GUEST_UEFI_CPU_FLUSH_HEAP_GPA
        {
            continue;
        }
        // SAFETY: exclusive 2 MiB report-RAM HPA already EPT-mapped WB.
        // KANI-TARGET: count leftover CpuFlush jnz (outside Proven Core).
        let buf =
            core::slice::from_raw_parts(hpa as *const u8, GUEST_UEFI_REPORT_RAM_PAGE as usize);
        n = n.saturating_add(guest_uefi_count_cpu_flush_jnz(buf));
    }
    n
}

/// Iron `fad19b2`: persist firmware stores in reported LowMemory that launch
/// did not identity-map. One dedicated 2 MiB WB HPA per 2 MiB GPA.
///
/// SAFETY: pool HPA is an exclusive 2 MiB frame from `launch_uefi`.
/// KANI-TARGET: guest-UEFI lazy report-RAM EPT (outside Proven Core).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_map_2m_report_ram(gpa: u64) -> bool {
    if !guest_uefi_report_ram_should_map(gpa) {
        return false;
    }
    let g = guest_uefi_report_ram_gpa_2m(gpa);
    let hpa = report_ram_hpa_for(g);
    if hpa == 0 {
        return false;
    }
    ept_map_2m_hpa_mt(g, hpa, false, true, GUEST_UEFI_EPT_MT_WB, true, false)
}

/// Iron `e0d5c55`: already-present report-RAM fetch/write may lack X.
/// Replace the 2 MiB WB leaf with RWE. firmware ZeroMem ept fill.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ept_map_2m_report_ram_replace(gpa: u64) -> bool {
    if !guest_uefi_report_ram_should_map(gpa) {
        return false;
    }
    let g = guest_uefi_report_ram_gpa_2m(gpa);
    let hpa = report_ram_hpa_for(g);
    if hpa == 0 {
        return false;
    }
    ept_map_2m_hpa_mt(g, hpa, true, true, GUEST_UEFI_EPT_MT_WB, true, false)
}

/// Host-zero firmware ZeroMem dest after WFE. Print once. Map dest and
/// the fault GPA as RWE report-RAM. Existing handle_ept still runs.
/// Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn firmware_zeromem_ept_fill(gpa: u64, qual: u64, rip: u64) {
    let dest = *fgpr(1);
    let mut cntb = [0u8; 8];
    let npeek = copy_guest_linear_bytes((*fgpr(13)).wrapping_add(0x18), &mut cntb);
    let count = if npeek >= 8 {
        u64::from_le_bytes(cntb)
    } else {
        0
    };
    if FIRMWARE_ZEROMEM_EPT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        serial::write_str(GUEST_UEFI_ZEROMEM_EPT_PREFIX);
        write_hex(gpa);
        serial::write_str(" qual=0x");
        write_hex(qual);
        serial::write_str(" rip=0x");
        write_hex(rip);
        serial::write_str(" rbx=0x");
        write_hex(dest);
        serial::write_str(" n=0x");
        write_hex(count);
        serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
    }
    if guest_uefi_firmware_zeromem_dest_ok(dest, count) {
        let _ = firmware_zeromem_store_zeros(dest, count);
        let mut page = dest;
        let end = dest.saturating_add(count);
        while page < end {
            if guest_uefi_report_ram_should_map(page) {
                let _ = ept_map_2m_report_ram_replace(page);
            }
            page = page.saturating_add(GUEST_UEFI_REPORT_RAM_PAGE);
        }
    }
    if guest_uefi_report_ram_should_map(gpa) {
        let _ = ept_map_2m_report_ram_replace(gpa);
    }
    if dest != 0 && guest_uefi_report_ram_should_map(dest) {
        let _ = ept_map_2m_report_ram_replace(dest);
    }
}

/// Zero `count` bytes at guest dest (identity or leftover report-RAM).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn firmware_zeromem_store_zeros(dest: u64, count: u64) -> u64 {
    let mut done = 0u64;
    while done < count {
        let gpa = dest.wrapping_add(done);
        let Some(hpa) = guest_uefi_gpa_to_hpa(gpa) else {
            break;
        };
        let chunk = (4096 - (gpa & 0xfff)).min(count - done);
        if chunk == 0 {
            break;
        }
        // SAFETY: dest_ok restricted this GPA to guest-UEFI RAM / report-RAM
        // already translated to an exclusive HPA.
        // KANI-TARGET: firmware ZeroMem host fill (outside Proven Core).
        core::ptr::write_bytes(hpa as *mut u8, 0, chunk as usize);
        done = done.saturating_add(chunk);
    }
    done
}

pub(super) fn report_ram_hpa_lookup(gpa: u64) -> u64 {
    let key = guest_uefi_report_ram_gpa_2m(gpa);
    for i in 0..REPORT_RAM_ARRAY {
        if REPORT_RAM_GPA[i].load(Ordering::Acquire) == key {
            return REPORT_RAM_HPA[i].load(Ordering::Acquire);
        }
    }
    0
}

/// Resolve a report-RAM HPA. Lazy 2MiB WB map like an EPT miss.
///
/// String INS, PUSH/POP, insn peek, and virtqueue do not EPT-walk the GPA.
/// A lookup miss used to drop bytes (iron EFI stub gzip zeros). Do not
/// invent HPA (ADR-004).
pub(super) fn report_ram_hpa_lookup_or_map(gpa: u64) -> u64 {
    let existing = report_ram_hpa_lookup(gpa);
    if existing != 0 {
        return existing;
    }
    #[cfg(target_os = "uefi")]
    {
        // SAFETY: exclusive report-RAM pool; guest is VM-exited.
        // KANI-TARGET: lazy report-RAM for string/PUSH/virtqueue (outside Proven Core).
        if unsafe { ept_map_2m_report_ram(gpa) } {
            let hpa = report_ram_hpa_lookup(gpa);
            if hpa != 0 {
                let n = REPORT_RAM_MAPS.fetch_add(1, Ordering::AcqRel);
                if n < 8 {
                    serial::write_str("boot: guest-UEFI lazy report-RAM gpa=0x");
                    write_hex(gpa);
                    serial::write_str(" hpa=0x");
                    write_hex(hpa);
                    serial::write_byte(b'\n');
                }
                return hpa;
            }
        }
    }
    0
}

/// GPA → HPA for guest-UEFI low RAM, OVMF flash, and mapped report-RAM.
pub fn guest_uefi_gpa_to_hpa(gpa: u64) -> Option<u64> {
    if gpa < GUEST_UEFI_LOW_RAM_BYTES {
        let hpa = RAM_HPA.load(Ordering::Acquire);
        if hpa == 0 {
            return None;
        }
        return Some(hpa + gpa);
    }
    if let Some(off) = guest_uefi_flash_off(gpa) {
        let hpa = FLASH_HPA.load(Ordering::Acquire);
        let len = FLASH_LEN.load(Ordering::Acquire);
        if hpa == 0 || off >= len {
            return None;
        }
        return Some(hpa + off);
    }
    if guest_uefi_report_ram_should_map(gpa) {
        let base = report_ram_hpa_lookup_or_map(gpa);
        if base != 0 {
            return Some(base + guest_uefi_report_ram_page_off(gpa));
        }
        return None;
    }
    let above = ABOVE4G_BYTES.load(Ordering::Acquire);
    let hpa = ABOVE4G_HPA.load(Ordering::Acquire);
    if above != 0 && hpa != 0 && gpa >= 0x1_0000_0000 && gpa < 0x1_0000_0000 + above {
        return Some(hpa + (gpa - 0x1_0000_0000));
    }
    None
}

/// PDPT index for a guest GPA. 4 GiB is index 4; 64 GiB is index 64.
pub fn above4g_pdpt_index(gpa: u64) -> usize {
    ((gpa >> 30) & 0x1ff) as usize
}

/// Clear one 2 MiB EPT leaf when the page tables are present.
#[cfg(target_os = "uefi")]
unsafe fn ept_unmap_2m(gpa: u64) {
    let pml4 = EPT_PML4.load(Ordering::Acquire);
    if pml4 == 0 {
        return;
    }
    let pml4_i = ((gpa >> 39) & 0x1ff) as usize;
    let e0 = core::ptr::read_volatile((pml4 as *const u64).add(pml4_i));
    if e0 & 0b111 == 0 {
        return;
    }
    let pdpt = e0 & !0xfff;
    let pdpt_i = ((gpa >> 30) & 0x1ff) as usize;
    let e1 = core::ptr::read_volatile((pdpt as *const u64).add(pdpt_i));
    if e1 & 0b111 == 0 || (e1 & (1 << 7)) != 0 {
        return;
    }
    let pd = e1 & !0xfff;
    let pd_i = ((gpa >> 21) & 0x1ff) as usize;
    core::ptr::write_volatile((pd as *mut u64).add(pd_i), 0);
}

#[cfg(target_os = "uefi")]
unsafe fn unmap_above4g_range(start: u64, end: u64) {
    const TWO_M: u64 = 2 * 1024 * 1024;
    let mut gpa = start;
    while gpa < end {
        ept_unmap_2m(gpa);
        gpa += TWO_M;
    }
}

/// Allocate, admit, and map the above-4 GiB slab when configured RAM exceeds 2 GiB.
/// A retained slab is reused. Stop→Start does not take a second run.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn ensure_above4g_slab() {
    const TWO_M: u64 = 2 * 1024 * 1024;
    let want = crate::raynu_f::memory::above4g_bytes_for(GUEST_RAM_BYTES.load(Ordering::Acquire));
    let publish = |bytes: u64| {
        ABOVE4G_BYTES.store(bytes, Ordering::Release);
        // SAFETY: current slot firmware state; guest not yet launched.
        unsafe { &mut *RAYNU_F_STATE.p() }.pool.set_above4g_bytes(bytes);
    };
    let prev_published = ABOVE4G_BYTES.load(Ordering::Acquire);
    if want == 0 {
        if prev_published != 0 {
            unmap_above4g_range(0x1_0000_0000, 0x1_0000_0000 + prev_published);
            crate::arch::host_smp::invept_everywhere();
        }
        publish(0);
        return;
    }
    let mut hpa = ABOVE4G_HPA.load(Ordering::Acquire);
    let alloc = ABOVE4G_ALLOC_BYTES.load(Ordering::Acquire);
    let need_alloc = hpa == 0 || alloc < want;
    if need_alloc {
        let chunks = want / TWO_M;
        let Some(run) = crate::boot::handoff::take_report_ram_extra_run(chunks) else {
            serial::write_line("boot: B13-A WARN no above-4GiB slab");
            publish(0);
            return;
        };
        hpa = run;
        ABOVE4G_HPA.store(hpa, Ordering::Release);
        ABOVE4G_ALLOC_BYTES.store(want, Ordering::Release);
    }
    let claimed = ABOVE4G_ALLOC_BYTES.load(Ordering::Acquire);
    if !b23_claim_exclusive(hpa, claimed) {
        serial::write_line("boot: B13-A WARN above-4GiB span overlap");
        publish(0);
        return;
    }
    // ADR-027: never hold GuestLock while zeroing a multi-GiB slab.
    // A reused Stop→Start slab is zeroed here too, after the exclusive claim.
    without_guest_lock(|| {
        core::ptr::write_bytes(hpa as *mut u8, 0, want as usize);
    });
    // One 2 MiB page holds the PD pages for PDPT[4..]. Retained across Stop.
    let mut pool = ABOVE4G_PD_POOL.load(Ordering::Acquire);
    if pool == 0 {
        let Some(p) = crate::boot::handoff::take_report_ram_extra_2m() else {
            serial::write_line("boot: B13-A WARN no PD pool");
            publish(0);
            return;
        };
        pool = p;
        ABOVE4G_PD_POOL.store(pool, Ordering::Release);
    }
    if !b23_claim_exclusive(pool, TWO_M) {
        serial::write_line("boot: B13-A WARN PD pool overlap");
        publish(0);
        return;
    }
    let mut next = pool;
    let end = 0x1_0000_0000 + want;
    let mut gpa = 0x1_0000_0000u64;
    // 2 MiB PD pool holds 512 pages; 128 covers a 64 GiB guest (PDPT[4..66]).
    let mut linked = [false; 128];
    let mut mapped = true;
    while gpa < end {
        let idx = above4g_pdpt_index(gpa);
        if idx >= linked.len() {
            mapped = false;
            break;
        }
        if !linked[idx] {
            if !ept_link_empty_pd(idx, next) {
                mapped = false;
                break;
            }
            next += 4096;
            linked[idx] = true;
        }
        if !ept_map_2m_hpa_mt(gpa, hpa + (gpa - 0x1_0000_0000), true, true, GUEST_UEFI_EPT_MT_WB, false, false) {
            serial::write_line("boot: B13-A WARN above-4GiB map failed");
            mapped = false;
            break;
        }
        gpa += TWO_M;
    }
    if prev_published > want {
        unmap_above4g_range(0x1_0000_0000 + want, 0x1_0000_0000 + prev_published);
    }
    crate::arch::host_smp::invept_everywhere();
    if !mapped || gpa < end {
        publish(0);
        return;
    }
    publish(want);
    serial::write_str("boot: B13-A above4g hpa=0x");
    write_hex(hpa);
    serial::write_str(" bytes=");
    write_dec(want);
    serial::write_line(" (not ISO-INSTALL-OK)");
}

pub(super) fn report_ram_hpa_for(gpa: u64) -> u64 {
    let existing = report_ram_hpa_lookup(gpa);
    if existing != 0 {
        return existing;
    }
    let key = guest_uefi_report_ram_gpa_2m(gpa);
    for i in 0..REPORT_RAM_ARRAY {
        if REPORT_RAM_GPA[i].load(Ordering::Acquire) == u64::MAX {
            let hpa = REPORT_RAM_HPA[i].load(Ordering::Acquire);
            if hpa == 0 {
                continue;
            }
            REPORT_RAM_GPA[i].store(key, Ordering::Release);
            return hpa;
        }
    }
    0
}

/// Nested KVM must not return firmware-scratched report-RAM to E4.
///
/// Nested `4225b4d`: freed slots became `load kernel=0x8200000` then
/// `/init` SIGSEGV CR2 `0x8a00000` (direct-map of a report-RAM HPA).
/// Nested `957e0ad` withhold loaded at `0xc400000` then `#DF` `rip=0x9e036`
/// (LA57 trampoline; now stripped by `E4_LINUX_CR4_FORBIDDEN`). Iron still
/// returns the frames (pool starts lower; SHELL at `0x7c00000`).
pub fn report_ram_return_to_e4(host_hypervisor: bool) -> bool {
    !host_hypervisor
}

/// Finish guest-UEFI report-RAM: zero each 2 MiB HPA, then free to E4
/// (iron) or withhold (nested KVM).
///
/// INVARIANTS:
/// - Slot tracking is cleared either way
/// - Nested: allocator bits stay allocated so bzImage cannot land on them
/// - Iron: frames return to the pool after zero
///
/// Nested Intel `957e0ad`: pool=32 stole 64 MiB so Linux loaded at
/// `0xc400000` then `#DF` `rip=0x9e036`. Guest-UEFI has finished.
pub fn release_report_ram_for_e4(alloc: &mut FrameAllocator, return_to_e4: bool) -> u32 {
    let mut n = 0u32;
    for i in 0..REPORT_RAM_ARRAY {
        let hpa = REPORT_RAM_HPA[i].swap(0, Ordering::AcqRel);
        REPORT_RAM_GPA[i].store(u64::MAX, Ordering::Release);
        if hpa == 0 {
            continue;
        }
        #[cfg(target_os = "uefi")]
        {
            // SAFETY: exclusive 2 MiB report-RAM HPA; guest-UEFI VMCS halted.
            // KANI-TARGET: zero report-RAM before E4 (outside Proven Core).
            unsafe {
                core::ptr::write_bytes(hpa as *mut u8, 0, GUEST_UEFI_REPORT_RAM_PAGE as usize);
            }
        }
        if return_to_e4 && alloc.owns_phys_range(hpa, GUEST_UEFI_REPORT_RAM_PAGE) {
            let mut off = 0u64;
            while off < GUEST_UEFI_REPORT_RAM_PAGE {
                let _ = alloc.free_frame(PhysFrame::from_phys(hpa + off));
                off += 4096;
            }
        }
        n = n.saturating_add(1);
    }
    REPORT_RAM_MAPS.store(0, Ordering::Release);
    n
}

pub(super) fn mmio_scratch_hpa_for(gpa: u64) -> u64 {
    let key = gpa & !0x1F_FFFF;
    for i in 0..GUEST_UEFI_MMIO_SCRATCH_SLOTS {
        if MMIO_SCRATCH_GPA[i].load(Ordering::Acquire) == key {
            return MMIO_SCRATCH_HPA[i].load(Ordering::Acquire);
        }
    }
    for i in 0..GUEST_UEFI_MMIO_SCRATCH_SLOTS {
        if MMIO_SCRATCH_GPA[i].load(Ordering::Acquire) == u64::MAX {
            let hpa = MMIO_SCRATCH_HPA[i].load(Ordering::Acquire);
            if hpa == 0 {
                continue;
            }
            MMIO_SCRATCH_GPA[i].store(key, Ordering::Release);
            return hpa;
        }
    }
    0
}
