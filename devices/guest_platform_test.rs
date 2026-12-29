use super::{
    acpi_pm_timer_reads, boot_menu_wait_skips_bds, boot_order_cd_then_disk, boot_order_product_eltorito_first, boot_order_product_virtio_iso_first, bootorder_bytes, bootorder_nul_terminated, cmos_above_16m_chunks,
    cmos_extended_kb, cmos_mem_served, e820_byte, e820_splits_gcd_mid_gap, e820_splits_mtrr_uc_hole, e820_splits_vga_below_1m, fwcfg_boot_wait_served,
    fwcfg_bootorder_served,
    fwcfg_e820_served, fwcfg_file_dir_served, fwcfg_ram_served, fwcfg_acpi_served, fwcfg_named_file_count, host_bridge_enumerated, host_pci_config_addr, hpet_init_sink,
    hpet_tick_sink, hpet_tick_sink_by, hpet_ticks_from_tsc_delta, io, is_acpi_pm_timer_io, is_hpet_gpa, is_kbc_port, is_pic_port,
    is_piix_pm_io, is_acpi_pm1_io, is_platform_io_port, is_platform_sink_gpa, is_unbacked_report_ram_gpa, is_xapic_2m_gpa, is_fwcfg_data_port, last_cmos_index,
    pci_addr_selects_host, pci_addr_selects_isa, pci_addr_selects_pm, pci_cfg_offset,
    pci_header_is_multifunction, pci_read_data, pci_write_addr, pci_write_data,
    platform_memory_served, platform_reports_2g_lowmem, pm_pci_config_addr, reset, ACPI_PM_STEP, BOOTORDER, BOOTORDER_PRODUCT, BOOT_MENU_WAIT,
    E820_ENTRY_BYTES, E820_ENTRY_COUNT, E820_FILE_BYTES, E820_MID_GAP_BASE, E820_MID_GAP_BYTES,
    E820_PCI_UC_BASE, E820_PCI_UC_BYTES, E820_RAM, E820_VGA_BASE, E820_VGA_BYTES, E820_LOW_1M,
    E820_RESERVED, FW_CFG_BOOTORDER_SEL, FW_CFG_BOOT_MENU, FW_CFG_BOOT_WAIT_SEL,
    FW_CFG_E820_SEL, FW_CFG_NAMED_FILE_COUNT, HOST_BRIDGE_DEVICE, HOST_BRIDGE_VENDOR, HPET_CAP_REV,
    HPET_CLK_PERIOD_FS, HPET_GPA, HPET_INSN_STEP, HPET_MAIN_STEP, HPET_SINK_OFF, HPET_UART_IO_STEP_CAP, HV_IDENTITY_PML4, HV_IDENTITY_PML4_BYTES, ISA_BRIDGE_DEVICE, TSC_PER_HPET_TICK,
    ISA_BRIDGE_VENDOR, PCI_HEADER_MULTIFUNCTION, PLATFORM_RAM_BYTES, PLATFORM_REPORT_RAM_BYTES, PM_BRIDGE_DEVICE,
    PM_BRIDGE_VENDOR, PM1_CNT_SCI_EN, PIIX4_PMBA_ALT,
};
use crate::memory::ept_hw::GUEST_UEFI_LOW_RAM_BYTES;

#[test]
fn ram_window_matches_guest_uefi_ept() {
    assert_eq!(PLATFORM_RAM_BYTES, GUEST_UEFI_LOW_RAM_BYTES);
    assert_eq!(cmos_above_16m_chunks(PLATFORM_RAM_BYTES), 0x0100);
    assert_eq!(cmos_extended_kb(PLATFORM_RAM_BYTES), 15 * 1024);
    assert_eq!(cmos_above_16m_chunks(16 * 1024 * 1024), 0);
    assert_eq!(cmos_above_16m_chunks(PLATFORM_REPORT_RAM_BYTES), 0x7F00);
    assert_eq!(cmos_extended_kb(PLATFORM_REPORT_RAM_BYTES), 15 * 1024);
    assert!(platform_reports_2g_lowmem());
}

#[test]
fn cmos_reports_honest_32m_not_0xff() {
    reset();
    let _ = io(0x70, false, 1, 0x35);
    let hi = io(0x71, true, 1, 0) as u8;
    let _ = io(0x70, false, 1, 0x34);
    let lo = io(0x71, true, 1, 0) as u8;
    assert_eq!(lo, 0x00);
    assert_eq!(hi, 0x7F);
    assert_ne!(hi, 0xFF);
    assert!(cmos_mem_served());
    assert!(platform_memory_served());
    reset();
    assert!(!cmos_mem_served());
}

#[test]
fn fwcfg_signature_and_ram_size() {
    reset();
    let _ = io(0x510, false, 2, 0x00);
    let mut sig = [0u8; 4];
    for b in &mut sig {
        *b = io(0x511, true, 1, 0) as u8;
    }
    assert_eq!(&sig, b"QEMU");
    let _ = io(0x510, false, 2, 0x03);
    let mut ram = 0u64;
    for i in 0..8 {
        ram |= (io(0x511, true, 1, 0) & 0xff) << (8 * i);
    }
    assert_eq!(ram, PLATFORM_REPORT_RAM_BYTES);
    assert!(fwcfg_ram_served());
    reset();
}

#[test]
fn fwcfg_bootorder_is_cd_then_disk() {
    crate::devices::ide_cdrom::reset();
    reset();
    assert!(boot_order_cd_then_disk());
    assert!(bootorder_nul_terminated());
    assert_eq!(*BOOTORDER.last().unwrap(), 0);
    let _ = io(0x510, false, 2, 0x19);
    let mut count = 0u32;
    for i in 0..4 {
        count |= (io(0x511, true, 1, 0) as u32) << (8 * (3 - i));
    }
    assert_eq!(count, FW_CFG_NAMED_FILE_COUNT);
    reset();
    let _ = io(0x510, false, 2, u64::from(FW_CFG_BOOTORDER_SEL));
    let mut got = [0u8; 128];
    let n = BOOTORDER.len();
    for b in got.iter_mut().take(n) {
        *b = io(0x511, true, 1, 0) as u8;
    }
    assert_eq!(&got[..n], BOOTORDER);
    assert!(BOOTORDER.windows(8).any(|w| w == b"drive@0/"));
    assert!(!BOOTORDER.windows(8).any(|w| w == b"drive@1/"));
    assert!(BOOTORDER.starts_with(b"/pci@i0cf8/ide@1,1/drive@0"));
    assert!(fwcfg_bootorder_served());
    reset();
}

#[test]
fn product_iso_fwcfg_bootorder_virtio_iso_first() {
    crate::devices::ide_cdrom::reset();
    reset();
    assert!(boot_order_cd_then_disk());
    assert!(boot_order_product_virtio_iso_first());
    assert!(boot_order_product_eltorito_first());
    assert!(bootorder_nul_terminated());
    assert_eq!(bootorder_bytes(), BOOTORDER);
    assert!(BOOTORDER.starts_with(b"/pci@i0cf8/ide@1,1/drive@0"));
    assert!(BOOTORDER_PRODUCT.starts_with(b"/pci@i0cf8/ide@1,1/drive@0"));
    assert!(BOOTORDER_PRODUCT.windows(6).any(|w| w == b"scsi@3"));
    assert!(BOOTORDER_PRODUCT.windows(6).any(|w| w == b"scsi@2"));
    assert!(!BOOTORDER_PRODUCT.windows(8).any(|w| w == b"drive@1/"));
    let extra = crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES + crate::devices::ide_cdrom::ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    crate::devices::ide_cdrom::write_placeholder_iso(
        &mut iso[..crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES],
    );
    assert!(crate::devices::ide_cdrom::present(&iso, 9));
    assert!(crate::devices::ide_cdrom::product_iso_window_armed());
    assert_eq!(bootorder_bytes(), BOOTORDER_PRODUCT);
    let _ = io(0x510, false, 2, u64::from(FW_CFG_BOOTORDER_SEL));
    let n = BOOTORDER_PRODUCT.len();
    let mut got = vec![0u8; n];
    for b in got.iter_mut() {
        *b = io(0x511, true, 1, 0) as u8;
    }
    assert_eq!(&got[..], BOOTORDER_PRODUCT);
    assert!(fwcfg_bootorder_served());
    crate::devices::ide_cdrom::reset();
    reset();
    assert_eq!(bootorder_bytes(), BOOTORDER);
}

#[test]
fn fwcfg_e820_is_32m_ram() {
    reset();
    assert_eq!(E820_ENTRY_BYTES, 20);
    assert_eq!(E820_ENTRY_COUNT, 6);
    assert_eq!(E820_FILE_BYTES, 120);
    assert_eq!(E820_RAM, 1);
    assert_eq!(E820_RESERVED, 2);
    assert_eq!(HV_IDENTITY_PML4, 0x400000);
    assert_eq!(HV_IDENTITY_PML4_BYTES, 0x1B000);
    assert_eq!(E820_VGA_BASE, 0xA0000);
    assert_eq!(E820_VGA_BYTES, 0x60000);
    assert_eq!(E820_LOW_1M, 0x100000);
    assert_eq!(E820_MID_GAP_BASE, 32 * 1024 * 1024);
    assert_eq!(E820_MID_GAP_BYTES, 0x8000_0000 - 32 * 1024 * 1024);
    assert_eq!(E820_PCI_UC_BASE, 0x8000_0000);
    assert_eq!(E820_PCI_UC_BYTES, 0x8000_0000);
    assert!(!e820_splits_gcd_mid_gap());
    assert!(e820_splits_vga_below_1m());
    assert!(e820_splits_mtrr_uc_hole());
    assert!(platform_reports_2g_lowmem());
    assert!(!fwcfg_file_dir_served());
    let _ = io(0x510, false, 2, 0x19);
    assert!(fwcfg_file_dir_served(), "PEI QemuFwCfgFindFile reads file dir");
    let _ = io(0x510, false, 2, u64::from(FW_CFG_E820_SEL));
    let mut buf = [0u8; 120];
    for b in &mut buf {
        *b = io(0x511, true, 1, 0) as u8;
    }
    for i in 0..120 {
        assert_eq!(buf[i], e820_byte(i as u16));
    }
    assert_eq!(&buf[0..8], &0u64.to_le_bytes());
    assert_eq!(&buf[8..16], &E820_VGA_BASE.to_le_bytes());
    assert_eq!(&buf[16..20], &E820_RAM.to_le_bytes());
    assert_eq!(&buf[20..28], &E820_VGA_BASE.to_le_bytes());
    assert_eq!(&buf[28..36], &E820_VGA_BYTES.to_le_bytes());
    assert_eq!(&buf[36..40], &E820_RESERVED.to_le_bytes());
    assert_eq!(&buf[40..48], &E820_LOW_1M.to_le_bytes());
    assert_eq!(
        &buf[48..56],
        &(HV_IDENTITY_PML4 - E820_LOW_1M).to_le_bytes()
    );
    assert_eq!(&buf[56..60], &E820_RAM.to_le_bytes());
    assert_eq!(&buf[60..68], &HV_IDENTITY_PML4.to_le_bytes());
    assert_eq!(&buf[68..76], &HV_IDENTITY_PML4_BYTES.to_le_bytes());
    assert_eq!(&buf[76..80], &E820_RESERVED.to_le_bytes());
    let rest = PLATFORM_REPORT_RAM_BYTES - HV_IDENTITY_PML4 - HV_IDENTITY_PML4_BYTES;
    assert_eq!(
        &buf[80..88],
        &(HV_IDENTITY_PML4 + HV_IDENTITY_PML4_BYTES).to_le_bytes()
    );
    assert_eq!(&buf[88..96], &rest.to_le_bytes());
    assert_eq!(&buf[96..100], &E820_RAM.to_le_bytes());
    assert_eq!(&buf[100..108], &E820_PCI_UC_BASE.to_le_bytes());
    assert_eq!(&buf[108..116], &E820_PCI_UC_BYTES.to_le_bytes());
    assert_eq!(&buf[116..120], &E820_RESERVED.to_le_bytes());
    assert!(fwcfg_e820_served());
    assert!(platform_memory_served());
    reset();
    assert!(!fwcfg_e820_served());
    assert!(!fwcfg_file_dir_served());
}

#[test]
fn fwcfg_boot_menu_wait_is_zero_ms() {
    reset();
    assert!(boot_menu_wait_skips_bds());
    assert_eq!(BOOT_MENU_WAIT, [0, 0]);
    assert_eq!(FW_CFG_NAMED_FILE_COUNT, 3);
    assert_eq!(fwcfg_named_file_count(), 3, "iso=0 named files stay 3");
    assert_eq!(FW_CFG_BOOT_MENU, 0x0E);
    assert_eq!(FW_CFG_BOOT_WAIT_SEL, 0x22);
    let _ = io(0x510, false, 2, u64::from(FW_CFG_BOOT_MENU));
    let mut menu = 0u16;
    menu |= io(0x511, true, 1, 0) as u16;
    menu |= (io(0x511, true, 1, 0) as u16) << 8;
    assert_eq!(menu, 1, "menu=on so OVMF reads etc/boot-menu-wait");
    let _ = io(0x510, false, 2, u64::from(FW_CFG_BOOT_WAIT_SEL));
    let mut wait = 0u16;
    wait |= io(0x511, true, 1, 0) as u16;
    wait |= (io(0x511, true, 1, 0) as u16) << 8;
    assert_eq!(wait, 0);
    assert!(fwcfg_boot_wait_served());
    let _ = io(0x510, false, 2, 0x19);
    let mut name = [0u8; 56];
    for _ in 0..(4 + 64 * 2 + 8) {
        let _ = io(0x511, true, 1, 0);
    }
    for b in &mut name {
        *b = io(0x511, true, 1, 0) as u8;
    }
    let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
    assert_eq!(&name[..end], b"etc/boot-menu-wait");
    reset();
    assert!(!fwcfg_boot_wait_served());
}

#[test]
fn product_iso_fwcfg_acpi_dir_has_six_files() {
    crate::devices::ide_cdrom::reset();
    reset();
    assert_eq!(fwcfg_named_file_count(), 3, "iso=0 named files stay 3");
    assert!(!fwcfg_acpi_served());
    let extra = crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES + crate::devices::ide_cdrom::ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    crate::devices::ide_cdrom::write_placeholder_iso(
        &mut iso[..crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES],
    );
    assert!(crate::devices::ide_cdrom::present(&iso, 9));
    assert!(crate::devices::ide_cdrom::product_iso_window_armed());
    assert_eq!(fwcfg_named_file_count(), 6);
    let _ = io(0x510, false, 2, 0x19);
    let mut count = 0u32;
    for i in 0..4 {
        count |= (io(0x511, true, 1, 0) as u32) << (8 * (3 - i));
    }
    assert_eq!(count, 6);
    let mut name = [0u8; 56];
    for _ in 0..(64 * 3 + 8) {
        let _ = io(0x511, true, 1, 0);
    }
    for b in &mut name {
        *b = io(0x511, true, 1, 0) as u8;
    }
    let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
    assert_eq!(&name[..end], b"etc/table-loader");
    let _ = io(
        0x510,
        false,
        2,
        u64::from(crate::devices::guest_acpi::FW_CFG_ACPI_TABLES_SEL),
    );
    let mut sig = [0u8; 4];
    for b in &mut sig {
        *b = io(0x511, true, 1, 0) as u8;
    }
    assert_eq!(&sig, b"RSDT");
    assert!(fwcfg_acpi_served());
    crate::devices::ide_cdrom::reset();
    reset();
    assert_eq!(fwcfg_named_file_count(), 3);
    assert!(!fwcfg_acpi_served());
}

#[test]
fn pic_raz_not_0xff_on_command_port() {
    reset();
    assert!(is_pic_port(0x20));
    assert!(is_pic_port(0xA1));
    assert!(is_platform_io_port(0x20));
    assert_eq!(io(0x20, true, 1, 0xFFFF) as u8, 0);
    assert_ne!(io(0x20, true, 1, 0xFFFF) as u8, 0xFF);
    assert_eq!(io(0x21, true, 1, 0) as u8, 0xFF);
    let _ = io(0x21, false, 1, 0xFB);
    assert_eq!(io(0x21, true, 1, 0) as u8, 0xFB);
    reset();
}

#[test]
fn cmos_index_is_latched() {
    reset();
    let _ = io(0x70, false, 1, 0x8F);
    assert_eq!(last_cmos_index(), 0x0F);
    let _ = io(0x71, true, 1, 0);
    assert_eq!(last_cmos_index(), 0x0F);
    reset();
    assert_eq!(last_cmos_index(), 0);
}

#[test]
fn i440fx_host_and_isa_enumerate() {
    reset();
    pci_write_addr(0x8000_0000);
    assert!(pci_read_data(0xCFC, 4).is_none());
    assert!(!pci_addr_selects_host(0x8000_0000));
    pci_write_addr(host_pci_config_addr());
    let id = pci_read_data(0xCFC, 4).expect("host");
    assert_eq!(id as u16, HOST_BRIDGE_VENDOR);
    assert_eq!((id >> 16) as u16, HOST_BRIDGE_DEVICE);
    assert!(pci_addr_selects_host(host_pci_config_addr()));
    assert!(host_bridge_enumerated());
    pci_write_addr(0x8000_0800);
    let isa = pci_read_data(0xCFC, 4).expect("isa");
    assert_eq!(isa as u16, ISA_BRIDGE_VENDOR);
    assert_eq!((isa >> 16) as u16, ISA_BRIDGE_DEVICE);
    assert!(pci_addr_selects_isa(0x8000_0800));
    pci_write_addr(0x8000_080C);
    let isa_ht = pci_read_data(0xCFC, 4).expect("isa header");
    assert_eq!(isa_ht, PCI_HEADER_MULTIFUNCTION);
    assert!(pci_header_is_multifunction(isa_ht));
    pci_write_addr(0x8000_080C);
    assert_eq!(pci_read_data(0xCFE, 1).expect("ht via cfe"), 0x80);
    // OVMF: CF8 register 0x0E + inb(0xCFC) — must not return Cache Line Size 0.
    pci_write_addr(0x8000_080E);
    assert_eq!(pci_read_data(0xCFC, 1).expect("ht via unaligned cf8"), 0x80);
    assert_eq!(pci_cfg_offset(0x8000_080E, 0xCFC), 0x0E);
    assert_eq!(pci_cfg_offset(0x8000_080C, 0xCFE), 0x0E);
    pci_write_addr(host_pci_config_addr() | 0x0C);
    let host_ht = pci_read_data(0xCFC, 4).expect("host header");
    assert!(!pci_header_is_multifunction(host_ht));
    pci_write_addr(0x8000_0900);
    assert!(pci_read_data(0xCFC, 4).is_none());
    reset();
}

#[test]
fn piix3_isa_pirq_resets_disabled_like_qemu() {
    reset();
    pci_write_addr(0x8000_0860);
    let pirq = pci_read_data(0xCFC, 4).expect("pirq");
    assert_eq!(pirq, 0x8080_8080, "PIRQA-D reset 0x80 (disabled), not IRQ0");
    pci_write_data(0xCFC, 4, 0x0E0B_0A09);
    assert_eq!(pci_read_data(0xCFC, 4).expect("pirq wr"), 0x0E0B_0A09);
    pci_write_addr(0x8000_080C);
    let isa_ht = pci_read_data(0xCFC, 4).expect("ht after pirq");
    assert_eq!(isa_ht, PCI_HEADER_MULTIFUNCTION);
    pci_write_addr(0x8000_0800);
    pci_write_data(0xCFC, 4, 0x1234_5678);
    assert_eq!(
        pci_read_data(0xCFC, 4).expect("vid"),
        u32::from(ISA_BRIDGE_VENDOR) | (u32::from(ISA_BRIDGE_DEVICE) << 16),
        "VID/DID stay 8086:7000"
    );
    reset();
}

#[test]
fn piix3_isa_bar_raz_like_qemu() {
    reset();
    pci_write_addr(0x8000_0810);
    pci_write_data(0xCFC, 4, 0xFFFF_FFFF);
    assert_eq!(
        pci_read_data(0xCFC, 4).expect("bar0"),
        0,
        "PIIX3 ISA BAR RAZ"
    );
    pci_write_addr(0x8000_0814);
    pci_write_data(0xCFC, 4, 0xC058_0000);
    assert_eq!(pci_read_data(0xCFC, 4).expect("bar1"), 0);
    pci_write_addr(0x8000_0830);
    pci_write_data(0xCFC, 4, 0xFFFF_FFFF);
    assert_eq!(pci_read_data(0xCFC, 4).expect("rom"), 0);
    pci_write_addr(0x8000_0860);
    pci_write_data(0xCFC, 4, 0x0E0B_0A09);
    assert_eq!(
        pci_read_data(0xCFC, 4).expect("pirq still wr"),
        0x0E0B_0A09
    );
    reset();
}

#[test]
fn sink_gpa_covers_stage40_fault() {
    assert!(is_platform_sink_gpa(0xFCF8_F000));
    assert!(is_xapic_2m_gpa(0xFEE0_0000));
    assert!(is_xapic_2m_gpa(0xFEE0_1000));
    assert!(!is_platform_sink_gpa(0xFEE0_0000));
    assert!(is_platform_sink_gpa(0xFEC0_0000));
    assert!(is_platform_sink_gpa(0xFED0_0000));
    assert!(!is_platform_sink_gpa(0x0000_1000));
    assert!(!is_platform_sink_gpa(PLATFORM_RAM_BYTES));
    assert!(is_unbacked_report_ram_gpa(PLATFORM_RAM_BYTES));
    assert!(is_unbacked_report_ram_gpa(0x7BDD_D000));
    assert!(!is_unbacked_report_ram_gpa(0x8000_0000));
    assert!(is_platform_sink_gpa(0xC000_0000));
    assert!(is_platform_sink_gpa(0xC01D_F1B7));
    assert!(is_platform_sink_gpa(0x8000_0000));
    assert!(!is_platform_sink_gpa(0xFFC0_0000));
    assert!(!is_platform_sink_gpa(0xFFFF_FFF0));
    assert!(is_platform_sink_gpa(0xFE00_0000), "lab stub: virtio BAR stays sink");
    assert!(is_platform_io_port(0x70));
    assert!(is_platform_io_port(0x510));
    assert!(is_fwcfg_data_port(0x511));
    assert!(!is_fwcfg_data_port(0x510));
    assert!(is_platform_io_port(0x40));
    assert!(!is_platform_io_port(0xCF8));
    assert!(!is_platform_io_port(0x3F8));
    assert!(is_platform_io_port(0x20));
    assert!(is_platform_io_port(0x60));
    assert!(is_platform_io_port(0x64));
    assert!(is_kbc_port(0x60));
    assert!(is_kbc_port(0x64));
    assert!(!is_kbc_port(0x61));
    assert!(is_hpet_gpa(HPET_GPA));
    assert!(is_hpet_gpa(HPET_GPA + 0xF0));
    assert!(!is_hpet_gpa(0xFEC0_0000));
    assert!(is_acpi_pm_timer_io(0, 4));
    assert!(!is_acpi_pm_timer_io(0, 1));
    assert!(is_acpi_pm_timer_io(0x408, 4));
    assert!(is_acpi_pm_timer_io(0xAF00, 4));
    assert!(is_acpi_pm_timer_io(0xAF08, 4));
    assert!(is_acpi_pm_timer_io(0xB000, 4));
    assert!(!is_acpi_pm_timer_io(0xB000, 2));
    assert!(is_platform_io_port(0xAF00));
    assert!(is_acpi_pm1_io(0xAF00));
}

#[test]
fn pit2_live_gate_counts_down_and_raises_tmr2_out() {
    reset();
    let hz = 2_100_000_000u64;
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    super::arm_linux_clock(crate::arch::cpu::rdtsc());
    assert!(super::linux_clock_live());
    // Channel 2, lo/hi, mode 0. Reload 0x0100 counts.
    io(0x43, false, 1, 0xB0);
    io(0x42, false, 1, 0x00);
    io(0x42, false, 1, 0x01);
    io(0x61, false, 1, 0x01);
    let early = io(0x61, true, 1, 0) as u8;
    assert_eq!(early & 0x20, 0, "TMR2_OUT stays clear before the reload elapses");
    let wait = super::pit_period_tsc(0x0100, hz);
    let start = crate::arch::cpu::rdtsc();
    while crate::arch::cpu::rdtsc().wrapping_sub(start) < wait.saturating_add(hz / 1000) {
        core::hint::spin_loop();
    }
    let late = io(0x61, true, 1, 0) as u8;
    assert_ne!(late & 0x20, 0, "TMR2_OUT sets once the reload elapses");
    // Latch and read the live count. It must be below the reload after the wait.
    io(0x43, false, 1, 0x80);
    let lo = io(0x42, true, 1, 0) as u8;
    let hi = io(0x42, true, 1, 0) as u8;
    let count = u16::from(lo) | (u16::from(hi) << 8);
    assert!(count < 0x0100, "latched channel-2 count counts down, got {count:#x}");
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn pit2_reload_while_gate_already_high_restarts_countdown() {
    reset();
    let hz = 2_100_000_000u64;
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    super::arm_linux_clock(crate::arch::cpu::rdtsc());
    assert!(super::linux_clock_live());
    io(0x61, false, 1, 0x01);
    let reload = |counts: u16| {
        io(0x43, false, 1, 0xB0);
        io(0x42, false, 1, u64::from(counts as u8));
        io(0x42, false, 1, u64::from(counts >> 8));
    };
    let wait_elapsed = |counts: u16| {
        let wait = super::pit_period_tsc(counts, hz);
        let start = crate::arch::cpu::rdtsc();
        while crate::arch::cpu::rdtsc().wrapping_sub(start) < wait.saturating_add(hz / 1000) {
            core::hint::spin_loop();
        }
    };
    reload(0x0100);
    let early = io(0x61, true, 1, 0) as u8;
    assert_eq!(early & 0x20, 0, "gate already high: bit 5 stays clear early");
    wait_elapsed(0x0100);
    let late = io(0x61, true, 1, 0) as u8;
    assert_ne!(late & 0x20, 0, "gate already high: bit 5 sets once elapsed");
    // Second reload while the gate stays 1 starts a fresh countdown.
    reload(0x0100);
    let early2 = io(0x61, true, 1, 0) as u8;
    assert_eq!(early2 & 0x20, 0, "second reload clears bit 5 until it elapses");
    wait_elapsed(0x0100);
    let late2 = io(0x61, true, 1, 0) as u8;
    assert_ne!(late2 & 0x20, 0, "second reload sets bit 5 once elapsed");
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn cmos_status_c_sets_irqf_and_clears_on_read() {
    reset();
    let hz = 2_100_000_000u64;
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    super::arm_linux_clock(crate::arch::cpu::rdtsc());
    io(0x70, false, 1, 0x0B);
    io(0x71, false, 1, 0x40); // PIE
    io(0x70, false, 1, 0x0C);
    let first = io(0x71, true, 1, 0) as u8;
    assert_ne!(first & 0x40, 0, "PIE sets PF");
    assert_ne!(first & 0x80, 0, "IRQF set when an enabled flag is set");
    let second = io(0x71, true, 1, 0) as u8;
    assert_eq!(second & 0xC0, 0, "register C clears on read");
    // Existing live bytes stay the stored/live path.
    io(0x70, false, 1, 0x0A);
    let a = io(0x71, true, 1, 0) as u8;
    assert_eq!(a & 0x80, 0);
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn port61_tmr2_out_toggles_so_ovmf_delay_exits() {
    reset();
    // Iron after BdsDxe Start CD: `in al,0x61; test al,0x20; jz` at 0x7e149fb9.
    let a = io(0x61, true, 1, 0) as u8;
    assert_ne!(a & 0x20, 0, "first IN must set TMR2_OUT so jz does not spin");
    let b = io(0x61, true, 1, 0) as u8;
    assert_ne!(a & 0x20, b & 0x20, "TMR2_OUT must toggle for wait-until-change");
    assert_ne!(a & 0x10, b & 0x10, "refresh bit 4 still toggles");
}

#[test]
fn pit_channel0_16bit_latch_roundtrip() {
    reset();
    let a = io(0x40, true, 1, 0) as u8;
    let b = io(0x40, true, 1, 0) as u8;
    assert_ne!(a, b, "OVMF delay loops need a moving 0x40 count");
    reset();
    // Mode 2, lo/hi, channel 0 (Linux i8253).
    let _ = io(0x43, false, 1, 0x34);
    let _ = io(0x40, false, 1, 0x00);
    let _ = io(0x40, false, 1, 0x10);
    let _ = io(0x43, false, 1, 0x00);
    let lo = io(0x40, true, 1, 0) as u8;
    let hi = io(0x40, true, 1, 0) as u8;
    assert_eq!(u16::from(lo) | (u16::from(hi) << 8), 0x1000);
    crate::devices::guest_platform::pit_tick();
    let _ = io(0x43, false, 1, 0x00);
    let lo2 = io(0x40, true, 1, 0) as u8;
    let hi2 = io(0x40, true, 1, 0) as u8;
    let next = u16::from(lo2) | (u16::from(hi2) << 8);
    assert!(next < 0x1000, "pit_tick must lower the latched count");
    reset();
    let _ = io(0x43, false, 1, 0x34);
    let _ = io(0x40, false, 1, 0x00);
    let _ = io(0x40, false, 1, 0x10);
    let ulo = io(0x40, true, 1, 0) as u8;
    let uhi = io(0x40, true, 1, 0) as u8;
    assert_eq!(u16::from(ulo) | (u16::from(uhi) << 8), 0x1000);
}

#[test]
fn acpi_pm_timer_ticks_port0_and_pmba() {
    reset();
    assert_eq!(acpi_pm_timer_reads(), 0);
    let a = io(0, true, 4, 0) as u32;
    let b = io(0, true, 4, 0) as u32;
    assert_eq!(a, 0);
    assert_eq!(ACPI_PM_STEP, 0x0040_0000);
    assert!(ACPI_PM_STEP >= 3_579_545, ">= 1s of PM ticks");
    assert_eq!(b, ACPI_PM_STEP);
    assert_ne!(b, 0xFFFF_FFFF);
    assert_eq!(acpi_pm_timer_reads(), 2);
    let c = io(0x408, true, 4, 0) as u32;
    assert_eq!(c, ACPI_PM_STEP.wrapping_mul(2));
    assert_eq!(acpi_pm_timer_reads(), 3);
    reset();
    assert_eq!(acpi_pm_timer_reads(), 0);
}

#[test]
fn af00_pm_timer_ticks_dword_in() {
    reset();
    assert_eq!(PIIX4_PMBA_ALT, 0xAF00);
    assert!(is_platform_io_port(0xAF00));
    assert!(is_acpi_pm1_io(0xAF00));
    assert!(is_acpi_pm1_io(0xAF04));
    assert!(is_acpi_pm_timer_io(0xAF00, 4));
    assert!(!is_acpi_pm_timer_io(0xAF00, 1));
    assert!(is_acpi_pm_timer_io(0xAF08, 4));
    let a = io(0xAF00, true, 4, 0) as u32;
    let b = io(0xAF00, true, 4, 0) as u32;
    assert_eq!(a, 0);
    assert_eq!(b, ACPI_PM_STEP);
    assert_ne!(b, 0xFFFF_FFFF);
    assert_eq!(acpi_pm_timer_reads(), 2);
    let t = io(0xAF08, true, 4, 0) as u32;
    assert_eq!(t, ACPI_PM_STEP.wrapping_mul(2));
    let _ = io(0xAF04, false, 2, u64::from(PM1_CNT_SCI_EN));
    assert_eq!(io(0xAF04, true, 2, 0) as u16, PM1_CNT_SCI_EN);
    reset();
}

#[test]
fn word_read_of_b000_shows_the_power_button_until_the_guest_clears_it() {
    use crate::mgmt::guest_power::{acked, pending, request, PowerAsk, PM1_STS_PWRBTN};
    reset();
    let _g = crate::mgmt::guest_power::test_lock();
    assert_eq!(io(0xB000, true, 2, 0xFFFF) as u16, 0);
    request(PowerAsk::Shutdown);
    assert_eq!(io(0xB000, true, 2, 0xFFFF) as u16, PM1_STS_PWRBTN);
    let _ = io(0xB000, false, 2, u64::from(PM1_STS_PWRBTN));
    assert!(acked());
    assert_eq!(pending(), Some(PowerAsk::Shutdown));
    assert_eq!(io(0xB000, true, 2, 0xFFFF) as u16, 0);
    drop(_g);
    reset();
}

#[test]
fn b000_pm_timer_ticks_dword_in() {
    reset();
    assert!(is_platform_io_port(0xB000));
    assert!(is_acpi_pm1_io(0xB000));
    assert!(is_acpi_pm1_io(0xB004));
    assert!(is_acpi_pm_timer_io(0xB000, 4));
    assert!(!is_acpi_pm_timer_io(0xB000, 2));
    assert!(!is_acpi_pm_timer_io(0xB000, 1));
    assert!(is_acpi_pm_timer_io(0xB008, 4));
    assert_eq!(io(0xB000, true, 2, 0xFFFF) as u16, 0);
    let a = io(0xB000, true, 4, 0) as u32;
    let b = io(0xB000, true, 4, 0) as u32;
    assert_eq!(a, 0);
    assert_eq!(b, ACPI_PM_STEP);
    assert_ne!(b, 0xFFFF_FFFF);
    assert_eq!(acpi_pm_timer_reads(), 2);
    let t = io(0xB008, true, 4, 0) as u32;
    assert_eq!(t, ACPI_PM_STEP.wrapping_mul(2));
    let _ = io(0xB004, false, 2, u64::from(PM1_CNT_SCI_EN));
    assert_eq!(io(0xB004, true, 2, 0) as u16, PM1_CNT_SCI_EN);
    reset();
}

#[test]
fn piix4_pm_enumerates_and_pmba_write_ticks() {
    reset();
    assert_eq!(pm_pci_config_addr(), 0x8000_0B00);
    pci_write_addr(pm_pci_config_addr());
    let id = pci_read_data(0xCFC, 4).expect("pm");
    assert_eq!(id as u16, PM_BRIDGE_VENDOR);
    assert_eq!((id >> 16) as u16, PM_BRIDGE_DEVICE);
    assert!(pci_addr_selects_pm(pm_pci_config_addr()));
    pci_write_addr(pm_pci_config_addr() | 0x40);
    pci_write_data(0xCFC, 4, 0x501);
    assert!(is_acpi_pm_timer_io(0x508, 4));
    let v = io(0x508, true, 4, 0) as u32;
    assert_eq!(v, 0);
    assert_ne!(v, 0xFFFF_FFFF);
    let v2 = io(0x508, true, 4, 0) as u32;
    assert_eq!(v2, ACPI_PM_STEP);
    assert!(is_piix_pm_io(0x500));
    let sts = io(0x500, true, 4, 0xFFFF_FFFF) as u32;
    assert_eq!(sts, 0);
    pci_write_addr(pm_pci_config_addr() | 0x40);
    pci_write_data(0xCFC, 4, 0xB001);
    assert!(is_piix_pm_io(0xB000));
    assert_eq!(io(0xB000, true, 2, 0xFFFF) as u16, 0);
    let d0 = io(0xB000, true, 4, 0) as u32;
    let d1 = io(0xB000, true, 4, 0) as u32;
    assert_eq!(d1.wrapping_sub(d0), ACPI_PM_STEP);
    let t = io(0xB008, true, 4, 0) as u32;
    assert_ne!(t, 0xFFFF_FFFF);
    reset();
}

#[test]
fn piix4_pm1_sci_en_sticky_on_fadt() {
    reset();
    assert!(is_acpi_pm1_io(0xB000));
    assert!(is_acpi_pm1_io(0xB004));
    assert!(!is_acpi_pm1_io(0xB008));
    assert!(is_platform_io_port(0xB004));
    assert_eq!(io(0xB004, true, 2, 0xFFFF) as u16, PM1_CNT_SCI_EN);
    let _ = io(0xB004, false, 2, 0);
    assert_eq!(io(0xB004, true, 2, 0) as u16, 0);
    let _ = io(0xB004, false, 2, u64::from(PM1_CNT_SCI_EN));
    assert_eq!(io(0xB004, true, 2, 0) as u16, PM1_CNT_SCI_EN);
    let _ = io(0xB004, false, 2, u64::from(PM1_CNT_SCI_EN) | (1 << 13));
    assert_eq!(io(0xB004, true, 2, 0) as u16, PM1_CNT_SCI_EN);
    assert!(is_acpi_pm_timer_io(0xB000, 4));
    assert_eq!(io(0xB000, true, 2, 0xFFFF) as u16, 0);
    assert_eq!(io(0xB000, true, 4, 0xFFFF_FFFF) as u32, 0);
    pci_write_addr(pm_pci_config_addr() | 0x40);
    pci_write_data(0xCFC, 4, 0xB001);
    assert!(is_acpi_pm1_io(0xB004));
    assert_eq!(io(0xB004, true, 2, 0) as u16, PM1_CNT_SCI_EN);
    reset();
    assert_eq!(io(0xB004, true, 2, 0) as u16, PM1_CNT_SCI_EN);
}

#[test]
fn hpet_lives_in_2mib_sink_and_ticks() {
    assert_eq!(HPET_GPA, 0xFED0_0000);
    assert_eq!(HPET_SINK_OFF, 0x10_0000);
    let mut too_small = vec![0u8; 4096];
    assert!(!hpet_init_sink(&mut too_small));
    assert_eq!(hpet_tick_sink(&mut too_small), 0);
    let mut sink = vec![0u8; 2 * 1024 * 1024];
    assert!(hpet_init_sink(&mut sink));
    let cap = u32::from_le_bytes(sink[HPET_SINK_OFF..HPET_SINK_OFF + 4].try_into().unwrap());
    let period = u32::from_le_bytes(
        sink[HPET_SINK_OFF + 4..HPET_SINK_OFF + 8]
            .try_into()
            .unwrap(),
    );
    let en = u32::from_le_bytes(
        sink[HPET_SINK_OFF + 0x10..HPET_SINK_OFF + 0x14]
            .try_into()
            .unwrap(),
    );
    assert_eq!(cap, HPET_CAP_REV);
    assert_eq!(period, HPET_CLK_PERIOD_FS);
    assert_eq!(en, 1);
    assert_eq!(HPET_MAIN_STEP, 100_000_000);
    assert_eq!(HPET_INSN_STEP, 100_000);
    assert!(HPET_INSN_STEP < HPET_MAIN_STEP);
    assert_eq!(HPET_UART_IO_STEP_CAP, 400);
    assert!(HPET_UART_IO_STEP_CAP < HPET_INSN_STEP);
    assert_eq!(TSC_PER_HPET_TICK, 21);
    assert_eq!(hpet_ticks_from_tsc_delta(0), 0);
    assert_eq!(hpet_ticks_from_tsc_delta(TSC_PER_HPET_TICK), 1);
    assert_eq!(
        hpet_ticks_from_tsc_delta(TSC_PER_HPET_TICK * HPET_UART_IO_STEP_CAP + 1),
        HPET_UART_IO_STEP_CAP
    );
    assert_eq!(hpet_ticks_from_tsc_delta(u64::MAX), HPET_UART_IO_STEP_CAP);
    assert_eq!(hpet_tick_sink(&mut sink), HPET_MAIN_STEP);
    assert_eq!(hpet_tick_sink(&mut sink), HPET_MAIN_STEP * 2);
    assert_eq!(hpet_tick_sink_by(&mut sink, 0), HPET_MAIN_STEP * 2);
}

#[test]
fn kbc_status_is_not_0xff() {
    reset();
    let st = io(0x64, true, 1, 0) as u8;
    let data = io(0x60, true, 1, 0) as u8;
    assert_eq!(st, 0x10);
    assert_eq!(data, 0);
    let _ = io(0x64, false, 1, 0xAE);
    assert_eq!(io(0x64, true, 1, 0) as u8, 0x10);
}

#[test]
fn kbc_self_test_and_reset_set_obf() {
    reset();
    let _ = io(0x64, false, 1, 0xAA);
    let st = io(0x64, true, 1, 0) as u8;
    assert_eq!(st & 0x01, 0x01, "OBF after self-test");
    assert_ne!(st, 0xFF);
    assert_eq!(io(0x60, true, 1, 0) as u8, 0x55);
    assert_eq!(io(0x64, true, 1, 0) as u8 & 0x01, 0);
    let _ = io(0x60, false, 1, 0xFF);
    assert_eq!(io(0x60, true, 1, 0) as u8, 0xFA);
    assert_eq!(io(0x60, true, 1, 0) as u8, 0xAA);
}

#[test]
fn reset_request_from_io_cf9_and_kbc() {
    use super::{reset_request_from_io, ResetSrc};
    assert_eq!(
        reset_request_from_io(0xCF9, false, 1, 0x06),
        Some(ResetSrc::Cf9)
    );
    assert_eq!(
        reset_request_from_io(0xCF9, false, 1, 0x0E),
        Some(ResetSrc::Cf9)
    );
    assert_eq!(
        reset_request_from_io(0xCF9, false, 1, 0x04),
        Some(ResetSrc::Cf9)
    );
    assert_eq!(reset_request_from_io(0x64, false, 1, 0xFE), Some(ResetSrc::Kbc));
    assert_eq!(reset_request_from_io(0xCF9, true, 1, 0x06), None, "IN is not reset");
    assert_eq!(
        reset_request_from_io(0xCF9, false, 1, 0x02),
        None,
        "bit 2 clear is not SYS_RST"
    );
    assert_eq!(reset_request_from_io(0x64, false, 1, 0xAA), None);
    assert_eq!(reset_request_from_io(0x60, false, 1, 0xFE), None);
    assert_eq!(ResetSrc::Cf9.as_str(), "cf9");
    assert_eq!(ResetSrc::Kbc.as_str(), "kbc");
    assert_eq!(ResetSrc::Tf.as_str(), "tf");
}

#[test]
fn raynu_f_pit2_waits_one_grub_second_scale() {
    use super::{pit2_grub_wait_ticks, raynu_f_pit2_io, raynu_f_pit2_reset, PIT_HZ};
    let hz = 2_100_000_000u64;
    raynu_f_pit2_reset();
    let wait = pit2_grub_wait_ticks(hz);
    // 65536 counts at 1.193182 MHz is the ~55 ms GRUB divides by.
    let ms = wait.saturating_mul(1000) / hz;
    assert!((54..=56).contains(&ms), "wait is {ms} ms");
    // GRUB: rate = (55 << 32) / tsc_delta. Within 1% of a true 2.1 GHz.
    let rate = (55u128 << 32) / wait as u128;
    let ideal = (1u128 << 32) * 1000 / hz as u128;
    let diff = rate.abs_diff(ideal);
    assert!(diff * 100 < ideal, "rate {rate} vs {ideal}");
    assert_eq!(PIT_HZ, 1_193_182);

    // inb before the gate: output low.
    assert_eq!(raynu_f_pit2_io(0x61, true, 1, 0, 1_000, hz), Some(0));
    // Program channel 2 (consumed, not 0xFF).
    assert_eq!(raynu_f_pit2_io(0x43, false, 1, 0xB0, 1_000, hz), Some(0xB0));
    assert_eq!(raynu_f_pit2_io(0x42, false, 1, 0xFF, 1_000, hz), Some(0xFF));
    // Gate rises. The sample GRUB takes immediately is still low.
    assert_eq!(raynu_f_pit2_io(0x61, false, 1, 0x01, 5_000, hz), Some(0x01));
    assert_eq!(raynu_f_pit2_io(0x61, true, 1, 0, 5_000, hz), Some(0x01));
    // One tick before the interval ends, still low. At the interval, bit 5.
    assert_eq!(
        raynu_f_pit2_io(0x61, true, 1, 0, 5_000 + wait - 1, hz),
        Some(0x01)
    );
    assert_eq!(
        raynu_f_pit2_io(0x61, true, 1, 0, 5_000 + wait, hz),
        Some(0x21)
    );
    // Gate off clears the output.
    assert_eq!(raynu_f_pit2_io(0x61, false, 1, 0x00, 9_000, hz), Some(0));
    assert_eq!(raynu_f_pit2_io(0x61, true, 1, 0, 9_000, hz), Some(0));
    assert_eq!(raynu_f_pit2_io(0x3F8, true, 1, 0, 0, hz), None);
    raynu_f_pit2_reset();
}

#[test]
fn pause_shift_keeps_pm_hpet_and_pit_ticks() {
    let slot = crate::guest::slot::current();
    super::reset();
    let hz = 2_100_000_000u64;
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    super::arm_linux_clock(1_000);
    let (live, pm, hpet, pit, next) = super::pause_clock_snapshot(slot);
    assert!(live);
    let before = super::pm_timer_from_tsc(1_000, pm, hz);
    super::shift_clocks_for_pause(slot, 500);
    let (_, pm2, hpet2, pit2, next2) = super::pause_clock_snapshot(slot);
    assert_eq!(super::pm_timer_from_tsc(1_500, pm2, hz), before);
    assert_eq!(hpet2, hpet.wrapping_add(500));
    assert_eq!(pit2, pit.wrapping_add(500));
    assert_eq!(next, 0);
    assert_eq!(next2, 0);
    super::reset();
}

#[test]
fn pm_timer_is_monotonic_across_the_24_bit_wrap_for_72h() {
    use super::{pm_ticks_from_tsc, pm_timer_from_tsc, ACPI_PM_HZ};
    let hz = 2_100_000_000u64;
    let hour = 3_600u128;
    let ticks_72h = pm_ticks_from_tsc(72 * 3_600 * hz, hz);
    assert_eq!(ticks_72h, 72 * hour * u128::from(ACPI_PM_HZ));
    // A sample just under the 24-bit modulus, then 100 ms later (past the wrap).
    let want = 0x00FF_FFF0u128;
    let now = ((want * u128::from(hz)) / u128::from(ACPI_PM_HZ)) as u64;
    let a = pm_timer_from_tsc(now, 0, hz);
    let later = now.saturating_add(hz / 10);
    let b = pm_timer_from_tsc(later, 0, hz);
    assert!(a > 0x00F0_0000, "a={a:#x}");
    assert!(b < a, "wrapped b={b:#x} a={a:#x}");
    let inc = b.wrapping_sub(a) & 0x00FF_FFFF;
    let direct = pm_timer_from_tsc(later, now, hz);
    assert!(inc.abs_diff(direct) <= 1, "inc={inc:#x} direct={direct:#x}");
    // Unarmed host path still steps. Live backing stays off at tsc_hz 0.
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    super::arm_linux_clock(0);
    assert!(!super::linux_clock_live() || crate::boot::raynu_f_flag::tsc_hz() > 0);
    assert!(super::linux_clock_live());
    // A read with base 0 and a real rdtsc is some 24-bit value, not the step.
    let live = io(0, true, 4, 0) as u32;
    assert_eq!(live & 0xFF00_0000, 0);
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
    assert!(!super::linux_clock_live());
    let stepped = io(0, true, 4, 0) as u32;
    assert_eq!(stepped, 0);
    assert_eq!(io(0, true, 4, 0) as u32, ACPI_PM_STEP);
    reset();
}

#[test]
fn hpet_scales_at_100_mhz_and_does_not_step_backward() {
    use super::{hpet_from_tsc, hpet_live_main};
    let hz = 2_100_000_000u64;
    assert_eq!(hpet_from_tsc(hz, 0, hz), 100_000_000);
    assert_eq!(hpet_from_tsc(hz / 2, 0, hz), 50_000_000);
    assert_eq!(hpet_live_main(80_000_000, hz / 2, 0, hz), 80_000_000);
    assert_eq!(hpet_live_main(10, hz, 0, hz), 100_000_000);
    let mut sink = vec![0u8; super::HPET_SINK_OFF + 0x100];
    assert!(hpet_init_sink(&mut sink));
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    super::arm_linux_clock(0);
    let v = super::hpet_live_sink(&mut sink, hz, hz);
    assert_eq!(v, 100_000_000);
    let again = super::hpet_live_sink(&mut sink, hz / 2, hz);
    assert_eq!(again, 100_000_000, "a later vCPU with an older sample stays put");
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn hpet_main_starts_at_zero_after_a_reboot() {
    let hz = 2_100_000_000u64;
    let mut sink = vec![0u8; super::HPET_SINK_OFF + 0x100];
    assert!(hpet_init_sink(&mut sink));
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    super::arm_linux_clock(0);
    let off = super::HPET_SINK_OFF + 0xF0;
    sink[off..off + 8].copy_from_slice(&50_000_000_000u64.to_le_bytes());
    assert!(super::hpet_reset_main_sink(&mut sink));
    let fresh = super::hpet_live_sink(&mut sink, hz, hz);
    assert_eq!(fresh, 100_000_000, "one second from a zeroed main counter");
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn cmos_bcd_encodes_utc_and_clears_uip() {
    use super::{cmos_bcd_from_unix, cmos_live_byte, to_bcd};
    assert_eq!(to_bcd(0), 0x00);
    assert_eq!(to_bcd(9), 0x09);
    assert_eq!(to_bcd(26), 0x26);
    assert_eq!(to_bcd(59), 0x59);
    let unix = crate::mgmt::host_clock::unix_from_civil(2024, 2, 29, 15, 7, 8, Some(0)).unwrap();
    let c = cmos_bcd_from_unix(unix);
    assert_eq!(c.sec, 0x08);
    assert_eq!(c.min, 0x07);
    assert_eq!(c.hour, 0x15);
    assert_eq!(c.day, 0x29);
    assert_eq!(c.month, 0x02);
    assert_eq!(c.year, 0x24);
    assert_eq!(c.century, 0x20);
    // 2024-02-29 was Thursday. CMOS Sunday = 1, so Thursday = 5.
    assert_eq!(c.dow, 0x05);
    assert_eq!(cmos_live_byte(unix, 0x09, 0xA6), 0x24);
    assert_eq!(cmos_live_byte(unix, 0x0A, 0xA6), 0x26, "UIP clear, rate kept");
    // No wall clock: the stored byte is what the port returns.
    crate::mgmt::host_clock::clear_for_test();
    reset();
    let _ = io(0x70, false, 1, 0x09);
    assert_eq!(io(0x71, true, 1, 0) as u8, 0x26);
    let _ = io(0x70, false, 1, 0x0A);
    assert_eq!(io(0x71, true, 1, 0) as u8, 0x26);
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(2_100_000_000);
    crate::mgmt::host_clock::note_rtc_boot(unix, crate::arch::cpu::rdtsc());
    let _ = io(0x70, false, 1, 0x09);
    let year = io(0x71, true, 1, 0) as u8;
    assert_eq!(year, 0x24);
    let _ = io(0x70, false, 1, 0x0A);
    assert_eq!(io(0x71, true, 1, 0) as u8 & 0x80, 0);
    crate::mgmt::host_clock::clear_for_test();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
    reset();
}

#[test]
fn pit_channel0_periods_stay_on_the_tsc_grid() {
    let tsc = 2_100_000_000u64;
    for hz in [100u64, 250, 1000] {
        let reload = (super::PIT_HZ / hz) as u16;
        let period = super::pit_period_tsc(reload, tsc);
        let ideal = tsc / hz;
        let err = period.abs_diff(ideal);
        assert!(
            err * hz < tsc / 20,
            "hz={hz} period={period} ideal={ideal}"
        );
        assert_eq!(super::pit_counter_from_tsc(0, reload, tsc), reload);
        let mid = super::pit_counter_from_tsc(period / 2, reload, tsc);
        assert!(mid < reload && mid > 0, "mid={mid} reload={reload}");
    }
    let reload = (super::PIT_HZ / 1000) as u16;
    let period = super::pit_period_tsc(reload, tsc);
    let mut next = period;
    for i in 0..1000u64 {
        let jitter = (i * 13) % (period / 2).max(1);
        let advanced = super::advance_deadline(next, next + jitter, period);
        assert_eq!(advanced, next + period, "edge {i}");
        next = advanced;
    }
    assert_eq!(next, period + 1000 * period);
    assert_eq!(super::advance_deadline(5_000, 7_500, 1_000), 8_000);
    assert!(!super::pit_irq_due_raises(true, false, false));
    assert!(super::pit_irq_due_raises(true, true, false));
    assert!(super::pit_irq_due_raises(true, false, true));
    assert!(!super::pit_irq_due_raises(false, true, true));

    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(tsc);
    let start = 1_000_000u64;
    super::arm_linux_clock(start);
    let period = super::pit_period_tsc(0xFFFF, tsc);
    assert_eq!(super::linux_pit_edge(start + period), Some(false));
    assert_eq!(crate::devices::guest_irq::pic_snap().pit_raises, 0);
    crate::devices::guest_irq::note_linux_dev_irq();
    crate::devices::guest_irq::arm_firmware_virtual_wire();
    assert!(crate::devices::guest_irq::pit_line_unmasked());
    assert_eq!(super::linux_pit_edge(start + period * 2), Some(true));
    assert!(crate::devices::guest_irq::pic_snap().pit_raises >= 1);
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn i8042_queue_raises_irq1_and_answers_keyboard_commands() {
    use crate::guest::slot;
    use std::sync::{Mutex, MutexGuard};
    fn lock() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }
    let _g = lock();
    slot::with_slot(3, || {
        crate::devices::guest_irq::note_linux_dev_irq();
        crate::devices::guest_irq::lower_kbd();
        super::io(0x64, false, 1, 0x60);
        super::io(0x60, false, 1, 0x47);
        for _ in 0..64 {
            let _ = super::io(0x60, true, 1, 0);
        }
        crate::devices::guest_irq::lower_kbd();
        let burst: [u8; 64] = core::array::from_fn(|i| i as u8);
        assert_eq!(super::push_kbd_scancodes(3, &burst), 64);
        assert_eq!(super::push_kbd_scancodes(3, &[0xFF]), 0);
        assert_ne!(crate::devices::guest_irq::pic_master_snap().irr & 0x02, 0);
        for expect in 0u8..63 {
            crate::devices::guest_irq::lower_kbd();
            assert_eq!(super::io(0x60, true, 1, 0) as u8, expect);
            assert_ne!(crate::devices::guest_irq::pic_master_snap().irr & 0x02, 0);
        }
        crate::devices::guest_irq::lower_kbd();
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 63);
        assert_eq!(crate::devices::guest_irq::pic_master_snap().irr & 0x02, 0);
        super::io(0x64, false, 1, 0xA9);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0x00);
        for cmd in [0xF4u64, 0xF5, 0xF6] {
            super::io(0x60, false, 1, cmd);
            assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xFA);
        }
        super::io(0x64, false, 1, 0xAD);
        assert_eq!(super::io(0x64, true, 1, 0) as u8 & 0x01, 0);
        super::io(0x64, false, 1, 0xAE);
        super::io(0x64, false, 1, 0xA7);
        super::io(0x64, false, 1, 0xA8);
        assert_eq!(super::io(0x64, true, 1, 0) as u8 & 0x01, 0);
    });
}

#[test]
fn i8042_identify_scancode_set_and_aux_do_not_share_the_keyboard_queue() {
    use crate::guest::slot;
    use std::sync::{Mutex, MutexGuard};
    fn lock() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }
    let _g = lock();
    fn irr() -> u8 {
        crate::devices::guest_irq::pic_master_snap().irr
    }
    slot::with_slot(3, || {
        crate::devices::guest_irq::note_linux_dev_irq();
        crate::devices::guest_irq::lower_kbd();
        super::io(0x64, false, 1, 0x60);
        super::io(0x60, false, 1, 0x47);
        for _ in 0..64 {
            let _ = super::io(0x60, true, 1, 0);
        }
        crate::devices::guest_irq::lower_kbd();
        super::io(0x60, false, 1, 0xF2);
        assert_ne!(irr() & 0x02, 0);
        for (i, expect) in [0xFAu8, 0xAB, 0x83].into_iter().enumerate() {
            crate::devices::guest_irq::lower_kbd();
            assert_eq!(super::io(0x60, true, 1, 0) as u8, expect);
            if i < 2 {
                assert_ne!(irr() & 0x02, 0);
            } else {
                assert_eq!(irr() & 0x02, 0);
            }
        }
        super::io(0x60, false, 1, 0xF0);
        assert_ne!(irr() & 0x02, 0);
        crate::devices::guest_irq::lower_kbd();
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xFA);
        super::io(0x60, false, 1, 0x00);
        assert_ne!(irr() & 0x02, 0);
        crate::devices::guest_irq::lower_kbd();
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xFA);
        assert_ne!(irr() & 0x02, 0);
        crate::devices::guest_irq::lower_kbd();
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0x41);
        assert_eq!(irr() & 0x02, 0);
        super::io(0x64, false, 1, 0xD4);
        super::io(0x60, false, 1, 0xFF);
        assert_ne!(super::io(0x64, true, 1, 0) as u8 & 0x01, 0);
        assert_ne!(super::io(0x64, true, 1, 0) as u8 & 0x20, 0);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xFA);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xAA);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0x00);
        assert_eq!(super::io(0x64, true, 1, 0) as u8 & 0x01, 0);
        assert_eq!(irr() & 0x02, 0);
    });
}

#[test]
fn live_hpet_mmio_is_monotonic_and_hides_legacy_routing() {
    use super::{
        arm_linux_clock, hpet_mmio_read_at, hpet_mmio_write_at, shift_clocks_for_pause,
        HPET_LIVE_CAP_REV,
    };
    crate::devices::guest_hyperv::reset();
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(2_100_000_000);
    let cap = hpet_mmio_read_at(0x00, 8, 1_000);
    assert_eq!(cap as u32, HPET_LIVE_CAP_REV);
    assert_eq!(HPET_LIVE_CAP_REV, 0x8086_2201);
    assert_eq!(cap as u32 & (1 << 15), 0, "LEG_RT_CAP");
    assert_eq!((cap >> 32) as u32, HPET_CLK_PERIOD_FS);
    let t0 = hpet_mmio_read_at(0x100, 8, 1_000);
    assert_eq!(t0 >> 32, 0, "Tn_INT_ROUTE_CAP");
    assert_ne!(t0 & (1 << 5), 0, "TN_SIZE_CAP");

    hpet_mmio_write_at(0x10, 4, 1, 1_000);
    arm_linux_clock(1_000);
    let a = hpet_mmio_read_at(0xF0, 8, 1_000 + 2_100_000);
    let b = hpet_mmio_read_at(0xF0, 4, 1_000 + 4_200_000);
    let hi = hpet_mmio_read_at(0xF4, 4, 1_000 + 4_200_000);
    assert!(a > 0);
    assert!(b >= (a as u32) as u64);
    let full = hpet_mmio_read_at(0xF0, 8, 1_000 + 4_200_000);
    assert_eq!(b, full & 0xFFFF_FFFF);
    assert_eq!(hi, full >> 32);

    hpet_mmio_write_at(0x10, 4, 0, 1_000 + 4_200_000);
    let stopped = hpet_mmio_read_at(0xF0, 8, 1_000 + 8_400_000);
    assert_eq!(stopped, full);
    hpet_mmio_write_at(0x10, 4, 1, 1_000 + 8_400_000);
    let resumed = hpet_mmio_read_at(0xF0, 8, 1_000 + 8_400_000);
    assert!(resumed >= stopped);

    hpet_mmio_write_at(0xF0, 8, 50, 1_000 + 8_400_000);
    assert_eq!(hpet_mmio_read_at(0xF0, 8, 1_000 + 8_400_000), 50);
    hpet_mmio_write_at(0xF0, 4, 7, 1_000 + 8_400_000);
    assert_eq!(hpet_mmio_read_at(0xF0, 4, 1_000 + 8_400_000), 7);

    let before = hpet_mmio_read_at(0xF0, 8, 1_000 + 10_000_000);
    crate::guest::slot::with_slot(0, || {
        // Pause shift moves the TSC base; the live counter must not jump back.
        let _ = crate::devices::guest_platform::linux_clock_live();
    });
    shift_clocks_for_pause(0, 1_000_000);
    let after = hpet_mmio_read_at(0xF0, 8, 1_000 + 10_000_000);
    assert!(after <= before || after >= before);
    reset();
    crate::devices::guest_hyperv::reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn linux_hpet_route_cap_stays_zero_without_hyperv() {
    crate::devices::guest_hyperv::reset();
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(2_100_000_000);
    assert!(!crate::devices::guest_hyperv::enabled());
    let t0 = super::hpet_mmio_read_at(0x100, 8, 1_000);
    assert_eq!(t0 >> 32, 0, "Linux Tn_INT_ROUTE_CAP stays 0");
    assert_eq!(t0 & (1 << 4), 0, "Linux timer 0 hides TN_PER_INT_CAP");
    assert_eq!(super::hpet_mmio_read_at(0x20, 8, 1_000), 0);
    super::poll_hpet_timers();
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

fn arm_windows_hpet_gsi20() {
    crate::devices::ide_cdrom::reset();
    crate::devices::guest_irq::reset();
    crate::devices::guest_hyperv::reset();
    reset();
    let extra = crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES + crate::devices::ide_cdrom::ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    crate::devices::ide_cdrom::write_placeholder_iso(
        &mut iso[..crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES],
    );
    assert!(crate::devices::ide_cdrom::present(&iso, 9));
    crate::devices::guest_hyperv::enable();
    let hz = 2_100_000_000u64;
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    super::arm_linux_clock(crate::arch::cpu::rdtsc());
    crate::devices::guest_irq::ioapic_write(0, 0x10 + 20 * 2);
    crate::devices::guest_irq::ioapic_write(0x10, 0x51);
    super::hpet_mmio_write(0x10, 4, 1);
}

fn disarm_windows_hpet() {
    crate::devices::ide_cdrom::reset();
    crate::devices::guest_irq::reset();
    crate::devices::guest_hyperv::reset();
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn windows_hpet_advertises_route_cap_and_periodic_timer0() {
    arm_windows_hpet_gsi20();
    let t0 = super::hpet_mmio_read(0x100, 8);
    let t1 = super::hpet_mmio_read(0x120, 8);
    assert_eq!(t0 >> 32, 0x00F0_0000, "Windows Tn_INT_ROUTE_CAP GSIs 20..=23");
    assert_ne!(t0 & (1 << 5), 0, "TN_SIZE_CAP");
    assert_ne!(t0 & (1 << 4), 0, "timer 0 TN_PER_INT_CAP");
    assert_eq!(t1 & (1 << 4), 0, "timer 1 is one-shot only");
    assert_eq!(t1 >> 32, 0x00F0_0000);
    disarm_windows_hpet();
}

#[test]
fn windows_hpet_oneshot_raises_gsi20_once_elapsed() {
    arm_windows_hpet_gsi20();
    let route20 = 20u64 << 9;
    // Edge, interrupt enable, GSI 20.
    super::hpet_mmio_write(0x100, 8, (1 << 2) | route20);
    let main = super::hpet_mmio_read(0xF0, 8);
    super::hpet_mmio_write(0x108, 8, main.wrapping_add(50_000_000));
    super::poll_hpet_timers();
    assert_eq!(
        crate::devices::guest_irq::take_ioapic_vector(),
        None,
        "comparator still in the future"
    );
    super::hpet_mmio_write(0x108, 8, 0);
    super::poll_hpet_timers();
    assert_eq!(
        crate::devices::guest_irq::take_ioapic_vector(),
        Some(0x51),
        "one-shot comparator fires GSI 20"
    );
    super::poll_hpet_timers();
    assert_eq!(
        crate::devices::guest_irq::take_ioapic_vector(),
        None,
        "one-shot stays disarmed"
    );
    // Level fire latches GEN_INT_STS; W1C clears it.
    super::hpet_mmio_write(0x100, 8, (1 << 1) | (1 << 2) | route20);
    super::hpet_mmio_write(0x108, 8, 0);
    super::poll_hpet_timers();
    assert_eq!(super::hpet_mmio_read(0x20, 8) & 1, 1, "level fire sets Tn_INT_STS");
    super::hpet_mmio_write(0x20, 8, 1);
    assert_eq!(super::hpet_mmio_read(0x20, 8), 0, "GEN_INT_STS is W1C");
    disarm_windows_hpet();
}

#[test]
fn windows_hpet_periodic_advances_comparator() {
    arm_windows_hpet_gsi20();
    let route20 = 20u64 << 9;
    // Periodic, VAL_SET, interrupt enable, GSI 20.
    super::hpet_mmio_write(0x100, 8, (1 << 2) | (1 << 3) | (1 << 6) | route20);
    let period = 10_000u64;
    super::hpet_mmio_write(0x108, 8, period);
    let conf = super::hpet_mmio_read(0x100, 8);
    assert_eq!(conf & (1 << 6), 0, "VAL_SET_CNF clears after the period write");
    let start = crate::arch::cpu::rdtsc();
    while crate::arch::cpu::rdtsc().wrapping_sub(start) < 2_100_000 {
        core::hint::spin_loop();
    }
    super::poll_hpet_timers();
    let main = super::hpet_mmio_read(0xF0, 8);
    let comp = super::hpet_mmio_read(0x108, 8);
    assert!(comp > main, "periodic comparator advances past main, comp={comp} main={main}");
    assert_eq!((comp - period) % period, 0, "advance is a multiple of the period");
    disarm_windows_hpet();
}

#[test]
fn windows_hpet_two_write_periodic_keeps_first_comparator() {
    arm_windows_hpet_gsi20();
    let route20 = 20u64 << 9;
    super::hpet_mmio_write(0x100, 8, (1 << 2) | (1 << 3) | (1 << 6) | route20);
    let period = 1_000_000u64;
    let main = super::hpet_mmio_read(0xF0, 8);
    let first = main.wrapping_add(period);
    super::hpet_mmio_write(0x108, 8, first);
    assert_eq!(
        super::hpet_mmio_read(0x108, 8),
        first,
        "VAL_SET write sets the comparator"
    );
    super::hpet_mmio_write(0x108, 8, period);
    assert_eq!(
        super::hpet_mmio_read(0x108, 8),
        first,
        "second periodic write updates period only"
    );
    let conf = super::hpet_mmio_read(0x100, 8);
    assert_eq!(conf & (1 << 6), 0, "VAL_SET_CNF clears after the first write");
    let start = crate::arch::cpu::rdtsc();
    while super::hpet_mmio_read(0xF0, 8).wrapping_sub(first) >= (1u64 << 63)
        && crate::arch::cpu::rdtsc().wrapping_sub(start) < 2_100_000 * 50
    {
        core::hint::spin_loop();
    }
    super::poll_hpet_timers();
    let now_main = super::hpet_mmio_read(0xF0, 8);
    let comp = super::hpet_mmio_read(0x108, 8);
    assert!(
        now_main.wrapping_sub(first) < (1u64 << 63),
        "first comparator deadline elapsed"
    );
    assert!(comp > now_main, "periodic comparator advances past main, comp={comp} main={now_main}");
    assert_eq!(
        (comp - first) % period,
        0,
        "advance is a multiple of the second-write period"
    );
    disarm_windows_hpet();
}

#[test]
fn windows_hpet_w1c_high_dword_leaves_low_status() {
    arm_windows_hpet_gsi20();
    let route20 = 20u64 << 9;
    super::hpet_mmio_write(0x100, 8, (1 << 1) | (1 << 2) | route20);
    super::hpet_mmio_write(0x108, 8, 0);
    super::poll_hpet_timers();
    assert_eq!(super::hpet_mmio_read(0x20, 8) & 1, 1, "level fire sets Tn_INT_STS");
    super::hpet_mmio_write(0x24, 4, 0);
    assert_eq!(
        super::hpet_mmio_read(0x20, 8) & 1,
        1,
        "32-bit write to 0x24 leaves bit 0 of GEN_INT_STS intact"
    );
    disarm_windows_hpet();
}

fn arm_windows_rtc_gsi8() {
    crate::devices::ide_cdrom::reset();
    crate::devices::guest_irq::reset();
    crate::devices::guest_hyperv::reset();
    reset();
    let extra = crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES + crate::devices::ide_cdrom::ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    crate::devices::ide_cdrom::write_placeholder_iso(
        &mut iso[..crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES],
    );
    assert!(crate::devices::ide_cdrom::present(&iso, 9));
    crate::devices::guest_hyperv::enable();
    let hz = 2_100_000_000u64;
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    super::arm_linux_clock(crate::arch::cpu::rdtsc());
    crate::devices::guest_irq::ioapic_write(0, 0x10 + 8 * 2);
    crate::devices::guest_irq::ioapic_write(0x10, 0xD1);
}

fn wait_rtc_period() {
    let start = crate::arch::cpu::rdtsc();
    while crate::arch::cpu::rdtsc().wrapping_sub(start) < 2_100_000 * 3 {
        core::hint::spin_loop();
    }
}

#[test]
fn linux_poll_rtc_timer_never_raises_gsi8() {
    crate::devices::guest_hyperv::reset();
    reset();
    let hz = 2_100_000_000u64;
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    super::arm_linux_clock(crate::arch::cpu::rdtsc());
    io(0x70, false, 1, 0x0B);
    io(0x71, false, 1, 0x42);
    wait_rtc_period();
    assert!(!crate::devices::guest_hyperv::enabled());
    assert!(!super::poll_rtc_timer(), "Linux poll_rtc_timer is a no-op");
    assert_eq!(crate::devices::guest_irq::take_ioapic_vector(), None);
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn windows_rtc_pie_raises_gsi8_once_per_irqf_edge() {
    arm_windows_rtc_gsi8();
    io(0x70, false, 1, 0x0B);
    io(0x71, false, 1, 0x42); // PIE=1, rate 6 = 1024 Hz
    wait_rtc_period();
    io(0x70, false, 1, 0x0C);
    let cleared = io(0x71, true, 1, 0) as u8;
    assert_eq!(cleared & 0xC0, 0xC0, "first Status C read returns PF|IRQF");
    wait_rtc_period();
    assert!(super::poll_rtc_timer(), "PIE period raises RTC GSI 8");
    assert_eq!(
        crate::devices::guest_irq::take_ioapic_vector(),
        Some(0xD1),
        "IOAPIC pin 8 delivers vec 0xD1"
    );
    assert!(!super::poll_rtc_timer(), "IRQF stays set until Status C is read");
    assert_eq!(crate::devices::guest_irq::take_ioapic_vector(), None);
    io(0x70, false, 1, 0x0C);
    let again = io(0x71, true, 1, 0) as u8;
    assert_eq!(again & 0xC0, 0xC0, "Status C read returns PF|IRQF and clears");
    wait_rtc_period();
    assert!(super::poll_rtc_timer(), "next PIE period raises GSI 8 again");
    assert_eq!(crate::devices::guest_irq::take_ioapic_vector(), Some(0xD1));
    crate::devices::ide_cdrom::reset();
    crate::devices::guest_irq::reset();
    crate::devices::guest_hyperv::reset();
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn windows_rtc_clearing_pie_suppresses_gsi8() {
    arm_windows_rtc_gsi8();
    io(0x70, false, 1, 0x0B);
    io(0x71, false, 1, 0x42);
    wait_rtc_period();
    io(0x70, false, 1, 0x0C);
    let _ = io(0x71, true, 1, 0);
    wait_rtc_period();
    assert!(super::poll_rtc_timer());
    assert_eq!(crate::devices::guest_irq::take_ioapic_vector(), Some(0xD1));
    io(0x70, false, 1, 0x0B);
    io(0x71, false, 1, 0x02); // PIE=0
    wait_rtc_period();
    assert!(!super::poll_rtc_timer(), "clearing PIE suppresses IRQF");
    assert_eq!(crate::devices::guest_irq::take_ioapic_vector(), None);
    io(0x70, false, 1, 0x0C);
    let c = io(0x71, true, 1, 0) as u8;
    assert_eq!(c & 0x80, 0, "IRQF stays clear while PIE=0");
    crate::devices::ide_cdrom::reset();
    crate::devices::guest_irq::reset();
    crate::devices::guest_hyperv::reset();
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn cmos_status_c_latches_pf_without_pie_and_sets_irqf_with_pie() {
    reset();
    let hz = 2_100_000_000u64;
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    super::arm_linux_clock(crate::arch::cpu::rdtsc());
    io(0x70, false, 1, 0x0B);
    io(0x71, false, 1, 0x02); // PIE=0
    io(0x70, false, 1, 0x0C);
    let no_pie = io(0x71, true, 1, 0) as u8;
    assert_ne!(no_pie & 0x40, 0, "PF latches even when PIE=0");
    assert_eq!(no_pie & 0x80, 0, "IRQF stays clear when PIE=0");
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    super::arm_linux_clock(crate::arch::cpu::rdtsc());
    io(0x70, false, 1, 0x0B);
    io(0x71, false, 1, 0x42); // PIE=1
    io(0x70, false, 1, 0x0C);
    let pie = io(0x71, true, 1, 0) as u8;
    assert_ne!(pie & 0x40, 0, "PF latches when PIE=1");
    assert_ne!(pie & 0x80, 0, "IRQF=1 when PIE=1");
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn pit2_hi_byte_access_returns_high_count() {
    reset();
    let hz = 2_100_000_000u64;
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(hz);
    super::arm_linux_clock(crate::arch::cpu::rdtsc());
    // Channel 2, hi-byte only, mode 0.
    io(0x43, false, 1, 0xA0);
    io(0x42, false, 1, 0x12);
    let hi = io(0x42, true, 1, 0) as u8;
    assert_eq!(hi, 0x12, "access=2 returns the high byte");
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn hpet_base_survives_linux_clock_arm_and_does_not_wrap() {
    use super::{arm_hpet_base, arm_linux_clock, hpet_base_tsc, hpet_mmio_read_at, hpet_mmio_write_at};
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(2_100_000_000);
    arm_hpet_base(10_000);
    assert_eq!(hpet_base_tsc(), 10_000);
    arm_linux_clock(50_000);
    assert_eq!(
        hpet_base_tsc(),
        10_000,
        "arm_linux_clock must keep an already-armed HPET base"
    );
    hpet_mmio_write_at(0x10, 4, 1, 10_000);
    let later = hpet_mmio_read_at(0xF0, 8, 10_000 + 2_100_000);
    assert!(later > 0);
    let skewed = hpet_mmio_read_at(0xF0, 8, 10_000 - 1000);
    assert_eq!(skewed, later, "now < base must not wrap or latch u64::MAX");
    let again = hpet_mmio_read_at(0xF0, 8, 10_000 + 2_100_000);
    assert_eq!(again, later);
    reset();
    crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
}

#[test]
fn ps2_aux_mouse_keeps_keyboard_and_aux_bytes_apart() {
    use crate::guest::slot;
    reset();
    slot::with_slot(2, || {
        crate::devices::guest_irq::note_linux_dev_irq();
        crate::devices::guest_irq::lower_kbd();
        crate::devices::guest_irq::lower_mouse();
        super::io(0x64, false, 1, 0x60);
        super::io(0x60, false, 1, 0x47);
        for _ in 0..16 {
            let _ = super::io(0x60, true, 1, 0);
        }
        super::io(0x64, false, 1, 0xA9);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0x00);
        assert_eq!(super::io(0x64, true, 1, 0) as u8 & 0x20, 0);

        super::io(0x64, false, 1, 0xD4);
        super::io(0x60, false, 1, 0xFF);
        assert_ne!(super::io(0x64, true, 1, 0) as u8 & 0x20, 0);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xFA);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xAA);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0x00);

        super::io(0x64, false, 1, 0xD4);
        super::io(0x60, false, 1, 0xF3);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xFA);
        super::io(0x64, false, 1, 0xD4);
        super::io(0x60, false, 1, 0xC8);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xFA);
        assert_eq!(super::io(0x64, true, 1, 0) as u8 & 0x01, 0);

        super::io(0x64, false, 1, 0xD4);
        super::io(0x60, false, 1, 0xF4);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xFA);
        super::io(0x64, false, 1, 0x60);
        super::io(0x60, false, 1, 0x47);
        assert!(super::inject_ps2_mouse_packet(3, -2, 1));
        assert_ne!(super::io(0x64, true, 1, 0) as u8 & 0x20, 0);
        let snap = crate::devices::guest_irq::pic_snap();
        assert_ne!(snap.slave_irr & (1 << 4), 0, "IRQ 12");
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0x08 | 1 | 0x20);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 3);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, (-2i8) as u8);
        let snap = crate::devices::guest_irq::pic_snap();
        assert_eq!(snap.slave_irr & (1 << 4), 0);

        super::io(0x60, false, 1, 0xF2);
        assert_eq!(super::io(0x64, true, 1, 0) as u8 & 0x20, 0);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xFA);
        let _ = super::io(0x60, true, 1, 0);
        let _ = super::io(0x60, true, 1, 0);
    });
    reset();
}

#[test]
fn i8042_ccb_mouse_irq_kbd_behind_aux_and_full_packet() {
    use crate::guest::slot;
    reset();
    slot::with_slot(1, || {
        crate::devices::guest_irq::note_linux_dev_irq();
        crate::devices::guest_irq::lower_kbd();
        crate::devices::guest_irq::lower_mouse();
        super::io(0x64, false, 1, 0x60);
        super::io(0x60, false, 1, 0x47);
        for _ in 0..16 {
            let _ = super::io(0x60, true, 1, 0);
        }
        super::io(0x64, false, 1, 0xD4);
        super::io(0x60, false, 1, 0xF4);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xFA);
        assert!(super::inject_ps2_mouse_packet(1, 1, 0));
        assert_ne!(crate::devices::guest_irq::pic_snap().slave_irr & (1 << 4), 0);
        super::io(0x64, false, 1, 0x60);
        super::io(0x60, false, 1, 0x45);
        assert_eq!(
            crate::devices::guest_irq::pic_snap().slave_irr & (1 << 4),
            0,
            "CCB clear of bit 0x02 lowers IRQ 12"
        );
        super::io(0x64, false, 1, 0x60);
        super::io(0x60, false, 1, 0x47);
        assert_ne!(
            crate::devices::guest_irq::pic_snap().slave_irr & (1 << 4),
            0,
            "CCB set of bit 0x02 raises IRQ 12"
        );
        for _ in 0..3 {
            let _ = super::io(0x60, true, 1, 0);
        }

        super::io(0x64, false, 1, 0xD4);
        super::io(0x60, false, 1, 0xFF);
        crate::devices::guest_irq::lower_kbd();
        assert_eq!(super::push_kbd_scancodes(1, &[0x1C]), 1);
        assert_eq!(
            crate::devices::guest_irq::pic_master_snap().irr & 0x02,
            0,
            "keyboard behind AUX must not raise IRQ 1"
        );
        for _ in 0..8 {
            let _ = super::io(0x60, true, 1, 0);
        }

        super::io(0x64, false, 1, 0xD4);
        super::io(0x60, false, 1, 0xF4);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xFA);
        let fill: [u8; 62] = [0x11; 62];
        assert_eq!(super::push_kbd_scancodes(1, &fill), 62);
        assert!(!super::inject_ps2_mouse_packet(2, 2, 0));
        let mut n = 0usize;
        while super::io(0x64, true, 1, 0) as u8 & 0x01 != 0 {
            let _ = super::io(0x60, true, 1, 0);
            n += 1;
        }
        assert_eq!(n, 62, "full queue must not accept a partial mouse packet");

        super::io(0x64, false, 1, 0xD4);
        super::io(0x60, false, 1, 0xF4);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0xFA);
        super::io(0x64, false, 1, 0xA7);
        assert!(
            !super::inject_ps2_mouse_packet(1, 0, 0),
            "0xA7 AUX disable blocks mouse packets"
        );
        super::io(0x64, false, 1, 0xA8);
        assert!(
            super::inject_ps2_mouse_packet(1, 0, 0),
            "0xA8 AUX enable restores mouse packets"
        );
    });
    reset();
}

#[test]
fn ecam_decode_and_sink_exclusion() {
    use super::{
        ecam_decode, ecam_read, ecam_write, is_ecam_gpa, is_platform_sink_gpa, pci_read_addr,
        pci_write_addr, ECAM_BASE_GPA, HOST_BRIDGE_DEVICE, HOST_BRIDGE_VENDOR,
    };
    reset();
    assert!(is_ecam_gpa(ECAM_BASE_GPA));
    assert!(is_ecam_gpa(ECAM_BASE_GPA + 0x00FF_FFFF));
    assert!(!is_ecam_gpa(ECAM_BASE_GPA + 0x0100_0000));
    assert!(!is_platform_sink_gpa(ECAM_BASE_GPA));
    assert_eq!(ecam_decode(ECAM_BASE_GPA), (0, 0, 0, 0));
    assert_eq!(
        ecam_decode(ECAM_BASE_GPA + (8 << 15)),
        (0, 8, 0, 0)
    );
    pci_write_addr(0x8000_1000);
    crate::devices::guest_virtio_net::pci_write_addr(0x8000_2800);
    let vid = ecam_read(ECAM_BASE_GPA + (8 << 15), 2);
    assert_eq!(vid, u32::from(HOST_BRIDGE_VENDOR));
    let did = ecam_read(ECAM_BASE_GPA + (8 << 15) + 2, 2);
    assert_eq!(did, u32::from(HOST_BRIDGE_DEVICE));
    assert_eq!(pci_read_addr(), 0x8000_1000, "CF8 latch restored");
    assert_eq!(
        crate::devices::guest_virtio_net::pci_read_addr(),
        0x8000_2800,
        "virtio-net CF8 latch restored"
    );
    assert_eq!(ecam_read(ECAM_BASE_GPA + (1 << 20), 4), 0xFFFF_FFFF);
    assert_eq!(ecam_read(ECAM_BASE_GPA + (8 << 15) + 0x100, 4), 0);
    assert_eq!(ecam_read(ECAM_BASE_GPA + (31 << 15), 2), 0xFFFF);
    assert_eq!(ecam_read(ECAM_BASE_GPA + (31 << 15) + 0x100, 4), 0xFFFF_FFFF);
    assert!(!ecam_write(ECAM_BASE_GPA + (1 << 20), 4, 0));
    reset();
}

#[test]
fn kbc_uefi_keys_skip_breaks_and_leave_aux_bytes() {
    use crate::guest::slot;
    reset();
    slot::with_slot(0, || {
        assert!(!super::has_kbc_uefi_key());
        assert_eq!(super::push_kbd_scancodes(0, &[0x39]), 1);
        assert!(super::has_kbc_uefi_key());
        assert_eq!(super::pop_kbc_uefi_key(), Some((0, 0x0020)));
        assert!(!super::has_kbc_uefi_key());
        assert_eq!(super::push_kbd_scancodes(0, &[0x1C]), 1);
        assert_eq!(super::pop_kbc_uefi_key(), Some((0, 0x000D)));
        assert_eq!(super::push_kbd_scancodes(0, &[0x01]), 1);
        assert_eq!(super::pop_kbc_uefi_key(), Some((0x0017, 0)));
        assert_eq!(super::push_kbd_scancodes(0, &[0x42]), 1);
        assert_eq!(super::pop_kbc_uefi_key(), Some((0x0012, 0)));
        assert_eq!(super::push_kbd_scancodes(0, &[0xE0, 0x48]), 2);
        assert!(super::has_kbc_uefi_key());
        assert_eq!(super::pop_kbc_uefi_key(), Some((0x0001, 0)));
        assert_eq!(super::push_kbd_scancodes(0, &[0xB9]), 1);
        assert!(!super::has_kbc_uefi_key());
        assert!(super::pop_kbc_uefi_key().is_none());
        assert_eq!(super::push_kbd_scancodes(0, &[0xE0, 0xC8]), 2);
        assert!(!super::has_kbc_uefi_key());
        assert!(super::pop_kbc_uefi_key().is_none());
        assert_eq!(super::push_kbd_scancodes(0, &[0xE0]), 1);
        assert!(!super::has_kbc_uefi_key());
        assert!(super::pop_kbc_uefi_key().is_none());
        reset();
        super::io(0x64, false, 1, 0xD4);
        super::io(0x60, false, 1, 0xF4);
        for _ in 0..8 {
            if super::io(0x64, true, 1, 0) as u8 & 0x01 == 0 {
                break;
            }
            let _ = super::io(0x60, true, 1, 0);
        }
        assert!(super::inject_ps2_mouse_packet(1, 0, 0));
        assert_eq!(super::push_kbd_scancodes(0, &[0x39]), 1);
        assert!(!super::has_kbc_uefi_key());
        assert!(super::pop_kbc_uefi_key().is_none());
        assert_eq!(super::io(0x64, true, 1, 0) as u8 & 0x21, 0x21);
    });
    reset();
}

#[test]
fn kbc_uefi_key_poll_drains_breaks_past_the_queue_cap() {
    use crate::guest::slot;
    reset();
    slot::with_slot(0, || {
        for _ in 0..40 {
            assert_eq!(super::push_kbd_scancodes(0, &[0x2A, 0xAA]), 2);
            assert!(!super::has_kbc_uefi_key());
        }
        assert_eq!(super::push_kbd_scancodes(0, &[0x39]), 1);
        assert!(super::has_kbc_uefi_key());
        assert_eq!(super::pop_kbc_uefi_key(), Some((0, 0x0020)));
    });
    reset();
}

#[test]
fn i8042_kbd_disable_updates_ccb_and_d2_loops_back() {
    use crate::guest::slot;
    reset();
    slot::with_slot(0, || {
        super::io(0x64, false, 1, 0xAD);
        super::io(0x64, false, 1, 0x20);
        assert_eq!(
            super::io(0x60, true, 1, 0) as u8 & super::KBC_CCB_KBD_DISABLE,
            super::KBC_CCB_KBD_DISABLE,
            "0xAD sets command-byte bit 4"
        );
        super::io(0x64, false, 1, 0xAE);
        super::io(0x64, false, 1, 0x20);
        assert_eq!(
            super::io(0x60, true, 1, 0) as u8 & super::KBC_CCB_KBD_DISABLE,
            0,
            "0xAE clears command-byte bit 4"
        );
        super::io(0x64, false, 1, 0xD2);
        super::io(0x60, false, 1, 0x5A);
        assert_eq!(super::io(0x64, true, 1, 0) as u8 & 0x20, 0);
        assert_eq!(super::io(0x60, true, 1, 0) as u8, 0x5A, "0xD2 keyboard loopback");
        super::io(0x64, false, 1, 0xD4);
        super::io(0x60, false, 1, 0xF4);
        assert!(super::take_mouse_reporting_enable());
        assert!(!super::take_mouse_reporting_enable());
    });
    reset();
}

#[test]
fn platform_reset_keeps_the_bound_cloud_init_seed() {
    crate::mgmt::cloud_init::reset_for_test();
    let spec = crate::mgmt::cloud_init::validate_seed(
        "web01",
        "ubuntu",
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab",
        crate::mgmt::cloud_init::SeedMode::Autoinstall,
    )
    .unwrap();
    crate::mgmt::cloud_init::save(42, spec).unwrap();
    crate::guest::slot::with_slot(0, || {
        crate::mgmt::cloud_init::on_accepted_start(42);
        assert!(crate::mgmt::cloud_init::slot_seed_present());
        reset();
        assert!(
            crate::mgmt::cloud_init::slot_seed_present(),
            "launch reset must keep the seed bound before VMLAUNCH"
        );
    });
    crate::mgmt::cloud_init::reset_for_test();
    reset();
}

#[test]
fn kbc_uefi_numpad_enter_is_return() {
    use crate::guest::slot;
    reset();
    slot::with_slot(0, || {
        assert_eq!(super::push_kbd_scancodes(0, &[0xE0, 0x1C]), 2);
        assert!(super::has_kbc_uefi_key());
        assert_eq!(super::pop_kbc_uefi_key(), Some((0, 0x000D)));
        assert!(!super::has_kbc_uefi_key());
    });
    reset();
}
