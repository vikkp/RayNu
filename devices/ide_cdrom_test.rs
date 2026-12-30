    use super::{
    ata_io, ata_io_accesses, bmide_io, cdrom_visible_evidence, eltorito_boot_image_read,
    eltorito_catalog_read, eltorito_validation_checksum_ok, host_identify_word0, host_read10,
    is_ata_data_port, is_ata_primary_port, is_bmide_port, is_pci_data_port, last_ata_cmd, last_read_lba, last_scsi,
    take_data_bulk,
    last_pci_cmd_wr, last_pci_rom_wr, pci_addr_selects_cd, pci_bdf, pci_cmd, pci_cmd_writes, pci_cmd_wr_at,
    pci_config_addr,
    pci_read_data, pci_write_addr, pci_write_data,
    linux_hides_duplicate_slot0_ide, linux_hides_piix_ide, linux_ata_floating_bus,
    product_iso_hides_ide, product_iso_hides_duplicate_slot0_ide,
    present, present_library, present_placeholder, product_iso_window_armed, product_window_armed_from, is_lab_eltorito_media,
    is_lab_eltorito_stub_len, lba_to_msf, reset, retained_len, sectors_read, take_marker, write_eltorito_efi_pe,
    write_eltorito_fat12, edk2_eltorito_partition_blocks, edk2_fat12_bootx64_ok,
    edk2_iso9660_bootx64_ok, edk2_pe_loadimage_ok, write_placeholder_iso,
    ELTORITO_BOOTX64_OFF, ELTORITO_PAYLOAD_MAGIC, ELTORITO_SECTOR_COUNT, GUEST_CD_ISO_CAP,
    GUEST_CD_PCI_DEVICE,
    GUEST_CD_PCI_VENDOR, ISO_SECTOR, M7_E5_OVMF_CDROM_OK_MARKER, MOCK_EFI_ISO_BYTES,
};

#[test]
fn pci_bdf_and_ports() {
    reset();
    let addr = pci_config_addr();
    assert_eq!(pci_bdf(addr), (0, 0, 1, 0));
    assert!(pci_addr_selects_cd(addr));
    assert!(pci_addr_selects_cd(0x8000_0100)); // 00:00.1 IDE (virtio fn1)
    assert!(pci_addr_selects_cd(0x8000_0900)); // 00:01.1 same CD (PIIX fn1)
    assert!(!pci_addr_selects_cd(0x8000_0000)); // 00:00.0 virtio
    assert!(!pci_addr_selects_cd(0x8000_0800)); // 00:01.0 ISA
    assert!(!pci_addr_selects_cd(0x8000_4000)); // 00:08.0 host
    assert!(is_ata_primary_port(0x1F0));
    assert!(is_ata_data_port(0x1F0));
    assert!(is_ata_primary_port(0x1F7));
    assert!(!is_ata_data_port(0x1F7));
    assert!(is_ata_primary_port(0x3F6));
    assert!(!is_ata_data_port(0x3F6));
    assert!(is_ata_primary_port(0x170));
    assert!(is_ata_primary_port(0x177));
    assert!(is_ata_primary_port(0x376));
    assert!(!is_ata_primary_port(0x3F8));
    assert!(!is_bmide_port(0xC400));
    assert!(is_pci_data_port(0xCFC));
    assert!(is_pci_data_port(0xCFE));
    assert!(!is_pci_data_port(0xCF8));
}

#[test]
fn ide_pci_cmdwr_counts_firmware_command_write() {
    reset();
    assert!(present_placeholder());
    assert_eq!(pci_cmd(), 0x0005);
    assert_eq!(pci_cmd_writes(), 0);
    assert_eq!(last_pci_cmd_wr(), 0);
    pci_write_addr(0x8000_0104);
    pci_write_data(0xCFC, 2, 0x0005);
    assert_eq!(last_pci_cmd_wr(), 0x0005);
    assert_eq!(pci_cmd(), 0x0005);
    assert_eq!(pci_cmd_writes(), 1);
    assert_eq!(pci_cmd_wr_at(0), 0x0005);
    pci_write_data(0xCFC, 2, 0x0000);
    assert_eq!(last_pci_cmd_wr(), 0x0000);
    assert_eq!(
        pci_cmd(),
        0x0005,
        "EnableAttributes IO+BM after write-0; do not OR 0x0001"
    );
    assert_eq!(pci_cmd_writes(), 2);
    assert_eq!(pci_cmd_wr_at(1), 0x0000);
    reset();
    assert_eq!(pci_cmd_writes(), 0);
    assert_eq!(pci_cmd_wr_at(0), 0);
}

#[test]
fn ide_pci_rombar_is_raz_wi() {
    reset();
    assert!(present_placeholder());
    assert_eq!(pci_bdf(0x8000_0930), (0, 1, 1, 0x30));
    assert!(pci_addr_selects_cd(0x8000_0930));
    pci_write_addr(0x8000_0930);
    assert_eq!(pci_read_data(0xCFC, 4), 0, "no option ROM before probe");
    pci_write_addr(0x8000_0930);
    pci_write_data(0xCFC, 4, 0xFFFF_FFFF);
    assert_eq!(last_pci_rom_wr(), 0xFFFF_FFFF);
    pci_write_addr(0x8000_0930);
    assert_eq!(
        pci_read_data(0xCFC, 4),
        0,
        "size probe stays RAZ; do not map a ghost ROM"
    );
    pci_write_addr(0x8000_0930);
    pci_write_data(0xCFC, 4, 0x0000_0001);
    assert_eq!(last_pci_rom_wr(), 0x0000_0001);
    pci_write_addr(0x8000_0930);
    assert_eq!(pci_read_data(0xCFC, 4), 0);
    reset();
    assert_eq!(last_pci_rom_wr(), 0);
}

#[test]
fn linux_hides_duplicate_slot0_ide_not_piix() {
    reset();
    crate::boot::serial::set_linux_earlycon_share(false);
    assert!(!linux_hides_duplicate_slot0_ide(false, 0x8000_0100));
    assert!(linux_hides_duplicate_slot0_ide(true, 0x8000_0100));
    assert!(!linux_hides_duplicate_slot0_ide(true, 0x8000_0900));
    assert!(present_placeholder());
    pci_write_addr(0x8000_0100);
    assert_ne!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF);
    crate::boot::serial::set_linux_earlycon_share(true);
    pci_write_addr(0x8000_0100);
    assert_eq!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF);
    crate::boot::serial::set_linux_earlycon_share(false);
    reset();
}

#[test]
fn linux_hides_piix_ide_after_high_half() {
    reset();
    crate::boot::serial::set_linux_earlycon_share(false);
    crate::boot::serial::set_linux_high_half(false);
    assert!(!linux_hides_piix_ide(false, 0x8000_0900));
    assert!(linux_hides_piix_ide(true, 0x8000_0900));
    assert!(!linux_hides_piix_ide(true, 0x8000_0100));
    assert!(!linux_hides_piix_ide(true, 0x8000_0800));
    assert!(present_placeholder());
    pci_write_addr(0x8000_0900);
    crate::boot::serial::set_linux_earlycon_share(true);
    assert_ne!(
        pci_read_data(0xCFC, 4),
        0xFFFF_FFFF,
        "bootimg share must not hide PIIX (GRUB ATAPI)"
    );
    crate::boot::serial::set_linux_high_half(true);
    pci_write_addr(0x8000_0900);
    assert_eq!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF);
    crate::boot::serial::set_linux_earlycon_share(false);
    crate::boot::serial::set_linux_high_half(false);
    reset();
}

#[test]
fn product_iso_hides_ide_on_window_iso0_keeps_ide() {
    reset();
    crate::boot::serial::set_linux_earlycon_share(false);
    crate::boot::serial::set_linux_high_half(false);
    assert!(!product_iso_hides_ide(0x8000_0900));
    assert!(!product_iso_hides_ide(0x8000_0100));
    assert!(present_placeholder());
    pci_write_addr(0x8000_0900);
    assert_ne!(
        pci_read_data(0xCFC, 4),
        0xFFFF_FFFF,
        "iso=0 firmware still enumerates PIIX IDE"
    );
    pci_write_addr(0x8000_0100);
    assert_ne!(
        pci_read_data(0xCFC, 4),
        0xFFFF_FFFF,
        "iso=0 firmware still enumerates slot0 IDE"
    );
    reset();
    let extra = MOCK_EFI_ISO_BYTES + ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    assert!(present(&iso, 9));
    assert!(product_iso_window_armed());
    assert!(
        !product_iso_hides_ide(0x8000_0900),
        "firmware HLT skip without inject: OVMF El Torito needs PIIX ATAPI"
    );
    assert!(!product_iso_hides_ide(0x8000_0100));
    assert!(!product_iso_hides_ide(0x8000_0800), "do not hide PIIX ISA");
    assert!(!product_iso_hides_ide(0x8000_1000), "do not hide virtio-blk");
    assert!(
        product_iso_hides_duplicate_slot0_ide(0x8000_0100),
        "product ISO hides duplicate slot0 IDE (same I/O BARs as PIIX)"
    );
    assert!(
        !product_iso_hides_duplicate_slot0_ide(0x8000_0900),
        "keep PIIX 00:01.1 for El Torito"
    );
    pci_write_addr(0x8000_0900);
    assert_ne!(
        pci_read_data(0xCFC, 4),
        0xFFFF_FFFF,
        "product ISO still enumerates PIIX IDE for El Torito"
    );
    pci_write_addr(0x8000_0100);
    assert_eq!(
        pci_read_data(0xCFC, 4),
        0xFFFF_FFFF,
        "product ISO hides 00:00.1 so PciBus does not double-assign BARs"
    );
    reset();
}

#[test]
fn product_iso_hides_duplicate_slot0_keeps_piix() {
    reset();
    crate::boot::serial::set_linux_earlycon_share(false);
    crate::boot::serial::set_linux_high_half(false);
    assert!(!product_iso_hides_duplicate_slot0_ide(0x8000_0100));
    assert!(present_placeholder());
    assert!(!product_iso_window_armed());
    pci_write_addr(0x8000_0100);
    assert_ne!(
        pci_read_data(0xCFC, 4),
        0xFFFF_FFFF,
        "iso=0 keeps slot-0 IDE (nested / Stage 45)"
    );
    let extra = MOCK_EFI_ISO_BYTES + ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    assert!(present(&iso, 9));
    assert!(product_iso_window_armed());
    assert!(product_iso_hides_duplicate_slot0_ide(0x8000_0100));
    assert!(!product_iso_hides_duplicate_slot0_ide(0x8000_0900));
    assert!(!product_iso_hides_duplicate_slot0_ide(0x8000_0800));
    assert!(!product_iso_hides_duplicate_slot0_ide(0x8000_1000));
    pci_write_addr(0x8000_0100);
    pci_write_data(0xCFC, 2, 0x0000);
    assert_eq!(
        pci_cmd(),
        0x0005,
        "hidden slot-0 must not eat PIIX COMMAND writes"
    );
    pci_write_addr(0x8000_0900);
    pci_write_data(0xCFC, 2, 0x0000);
    assert_eq!(pci_cmd(), 0x0005, "PIIX write-0 still EnableAttributes");
    reset();
}

#[test]
fn windows_library_cd_stays_visible_and_capacity_uses_u64() {
    reset();
    crate::devices::guest_hyperv::reset();
    crate::mgmt::iso_library::clear_library_for_test();
    assert!(!crate::devices::ide_cdrom::present_library());
    crate::devices::guest_hyperv::enable();
    // Linux isolation: hyperv off keeps the high-half hide.
    crate::devices::guest_hyperv::reset();
    assert!(linux_hides_piix_ide(true, 0x8000_0900));
    assert!(linux_ata_floating_bus(true));
    reset();
}

#[test]
fn linux_ata_floating_bus_after_high_half() {
    reset();
    crate::boot::serial::set_linux_high_half(false);
    assert!(!linux_ata_floating_bus(false));
    assert!(linux_ata_floating_bus(true));
    assert!(present_placeholder());
    let st = ata_io(0x1F7, true, 1, 0) as u8;
    assert_ne!(st, 0xFF, "GRUB/OVMF still need live ATA status");
    crate::boot::serial::set_linux_high_half(true);
    assert_eq!(ata_io(0x1F7, true, 1, 0) as u8, 0xFF);
    assert_eq!(ata_io(0x3F6, true, 1, 0) as u8, 0xFF);
    let _ = ata_io(0x1F7, false, 1, 0xA1);
    assert_eq!(ata_io(0x1F7, true, 1, 0) as u8, 0xFF);
    crate::boot::serial::set_linux_high_half(false);
    reset();
}

#[test]
fn present_placeholder_enumerates_and_reads_pvd() {
    reset();
    assert!(!cdrom_visible_evidence(false, true, 1));
    assert!(!cdrom_visible_evidence(true, false, 0));
    assert!(present_placeholder());
    pci_write_addr(pci_config_addr());
    let id = pci_read_data(0xCFC, 4);
    assert_eq!(id as u16, GUEST_CD_PCI_VENDOR);
    assert_eq!((id >> 16) as u16, GUEST_CD_PCI_DEVICE);
    // IDE is 00:00.1 — virtio fn1; PEI DID probe is 00:00.0.
    pci_write_addr(0x8000_0102);
    assert_eq!(
        pci_read_data(0xCFC, 2) & 0xffff,
        u32::from(GUEST_CD_PCI_DEVICE)
    );
    pci_write_addr(0x8000_0902);
    assert_eq!(
        pci_read_data(0xCFC, 2) & 0xffff,
        u32::from(GUEST_CD_PCI_DEVICE)
    );
    pci_write_addr(pci_config_addr() | 0x0C);
    let ide_ht = pci_read_data(0xCFC, 4);
    assert_eq!((ide_ht >> 16) & 0xff, 0x00);
    assert_eq!(host_identify_word0(), Some(0x85C0));
    let pvd = host_read10(16).expect("READ(10) LBA 16");
    assert_eq!(&pvd[1..6], b"CD001");
    let br = host_read10(17).expect("READ(10) LBA 17");
    assert_eq!(&br[7..30], b"EL TORITO SPECIFICATION");
    assert!(cdrom_visible_evidence(true, true, 1));
    assert!(take_marker());
    assert!(!take_marker());
    assert_eq!(M7_E5_OVMF_CDROM_OK_MARKER, "RAYNU-V-M7-E5-OVMF-CDROM-OK");
    reset();
}

#[test]
fn atapi_signature_packet_reason_and_ata_identify_abort() {
    reset();
    assert!(present_placeholder());
    assert_eq!(ata_io_accesses(), 0);
    assert_eq!(ata_io(0x01F4, true, 1, 0) as u8, 0x14);
    assert_eq!(ata_io(0x01F5, true, 1, 0) as u8, 0xEB);
    assert_eq!(ata_io_accesses(), 2);
    let _ = ata_io(0x01F7, false, 1, 0xEC);
    assert_eq!(ata_io(0x01F7, true, 1, 0) as u8 & 0x01, 0x01);
    assert_eq!(ata_io(0x01F4, true, 1, 0) as u8, 0x14);
    let _ = ata_io(0x01F7, false, 1, 0xA0);
    assert_eq!(ata_io(0x01F2, true, 1, 0) as u8, 0x01);
    let _ = ata_io(0x01F7, false, 1, 0x90);
    assert_eq!(ata_io(0x01F4, true, 1, 0) as u8, 0x14);
    assert_eq!(ata_io(0x01F5, true, 1, 0) as u8, 0xEB);
    reset();
}

#[test]
fn pci_bar0_probe_reports_eight_byte_io() {
    reset();
    assert!(present_placeholder());
    pci_write_addr(pci_config_addr() | 0x10);
    pci_write_data(0xCFC, 4, 0xFFFF_FFFF);
    assert_eq!(
        pci_read_data(0xCFC, 4),
        0xFFFF_FFF9,
        "8-byte I/O BAR: mask 0xFFFFFFF8 | 1"
    );
    pci_write_addr(pci_config_addr() | 0x20);
    pci_write_data(0xCFC, 4, 0xFFFF_FFFF);
    assert_eq!(
        pci_read_data(0xCFC, 4),
        0xFFFF_FFF1,
        "16-byte I/O BMIDE: mask 0xFFFFFFF0 | 1"
    );
    reset();
}

#[test]
fn pci_bar0_relocated_packet_read10_counts_sector() {
    reset();
    assert!(present_placeholder());
    pci_write_addr(pci_config_addr() | 0x10);
    pci_write_data(0xCFC, 4, 0xC000);
    assert_eq!(pci_read_data(0xCFC, 4) & 0xFFF8, 0xC000);
    assert!(is_ata_primary_port(0xC000));
    assert!(is_ata_data_port(0xC000));
    assert!(is_ata_data_port(0x1F0), "legacy 1F0 stays a data FIFO");
    assert!(!is_ata_data_port(0xC007));
    assert!(!is_ata_data_port(0x1F7));
    assert!(is_ata_primary_port(0x1F0), "legacy 1F0 stays decoded");
    let _ = ata_io(0xC006, false, 1, 0xA0);
    let _ = ata_io(0xC007, false, 1, 0xA0);
    assert_eq!(ata_io(0xC002, true, 1, 0) as u8, 0x01);
    let cdb = [0x28u8, 0, 0, 0, 0, 16, 0, 0, 1, 0, 0, 0];
    for chunk in cdb.chunks(2) {
        let w = u64::from(chunk[0]) | (u64::from(chunk[1]) << 8);
        let _ = ata_io(0xC000, false, 2, w);
    }
    assert_eq!(last_scsi(), 0x28);
    assert_eq!(ata_io(0xC000, true, 1, 0) as u8, 1);
    assert!(sectors_read() >= 1);
    pci_write_addr(pci_config_addr() | 0x20);
    pci_write_data(0xCFC, 4, 0xC400);
    assert!(is_bmide_port(0xC400));
    assert_eq!(bmide_io(0xC400, true, 1, 0xFF) as u8, 0);
    assert!(!is_bmide_port(0x1F0));
    reset();
}

#[test]
fn set_features_succeeds_then_packet_read10() {
    reset();
    assert!(present_placeholder());
    assert_eq!(host_identify_word0(), Some(0x85C0));
    // Nested Intel 48c598a: OUT 0xEF then IN EAX,DX; ABRT never PACKET.
    let _ = ata_io(0x01F1, false, 1, 0x03);
    let _ = ata_io(0x01F7, false, 1, 0xEF);
    assert_eq!(last_ata_cmd(), 0xEF);
    let st = ata_io(0x01F7, true, 1, 0) as u8;
    assert_eq!(st & 0x01, 0, "SET FEATURES must not ABRT");
    assert_ne!(st & 0x40, 0, "DRDY");
    let pvd = host_read10(16).expect("READ(10) after SET FEATURES");
    assert_eq!(&pvd[1..6], b"CD001");
    assert_eq!(last_scsi(), 0x28);
    assert!(sectors_read() >= 1);
    reset();
}

#[test]
fn slave_absent_status_zero_identify_aborts() {
    reset();
    assert!(present_placeholder());
    // DEV bit 4: slave. Nested Intel f93caee identified four CDs (0xA1 x4).
    let _ = ata_io(0x01F6, false, 1, 0xB0);
    assert_eq!(ata_io(0x01F7, true, 1, 0) as u8, 0);
    let _ = ata_io(0x01F7, false, 1, 0xA1);
    assert_eq!(ata_io(0x01F7, true, 1, 0) as u8, 0);
    let _ = ata_io(0x01F6, false, 1, 0xA0);
    assert_eq!(host_identify_word0(), Some(0x85C0));
    reset();
}

#[test]
fn secondary_channel_packet_read10() {
    reset();
    assert!(present_placeholder());
    let _ = ata_io(0x0177, false, 1, 0xA0);
    let cdb = [0x28u8, 0, 0, 0, 0, 16, 0, 0, 1, 0, 0, 0];
    for chunk in cdb.chunks(2) {
        let w = u64::from(chunk[0]) | (u64::from(chunk[1]) << 8);
        let _ = ata_io(0x0170, false, 2, w);
    }
    assert_eq!(last_scsi(), 0x28);
    assert!(sectors_read() >= 1);
    reset();
}

#[test]
fn unpresented_pci_is_empty() {
    reset();
    pci_write_addr(pci_config_addr());
    assert_eq!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF);
    assert!(present(&[0u8; ISO_SECTOR], 2));
    pci_write_addr(0x8000_0800);
    assert_eq!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF);
    reset();
}

#[test]
fn placeholder_eltorito_pe_and_catalog_load_reads() {
    reset();
    let mut pe = [0u8; 0x800];
    assert!(write_eltorito_efi_pe(&mut pe) > 0);
    assert_eq!(&pe[0..2], b"MZ");
    assert_eq!(&pe[0x80..0x84], b"PE\0\0");
    assert_eq!(pe[0x98 + 0x44], 10, "EFI_APPLICATION subsystem");
    assert_eq!(
        u16::from_le_bytes([pe[0x96], pe[0x97]]),
        0x2022,
        "GenFw EFI app characteristics"
    );
    assert_eq!(
        &pe[0x200..0x200 + 8],
        &[0xBA, 0xFB, 0x03, 0x00, 0x00, 0xB0, 0x03, 0xEE],
        "entry clears COM1 LCR.DLAB before THR"
    );
    assert_eq!(u16::from_le_bytes([pe[0x86], pe[0x87]]), 2, ".text + .reloc");
    assert_eq!(
        u32::from_le_bytes(pe[0x98 + 0x20..0x98 + 0x24].try_into().unwrap()),
        0x1000,
        "SectionAlignment 0x1000 for ProtectUefiImage"
    );
    assert_eq!(
        u16::from_le_bytes(pe[0x98 + 0x46..0x98 + 0x48].try_into().unwrap()),
        0x0160,
        "NX_COMPAT | DYNAMIC_BASE | HIGH_ENTROPY_VA"
    );
    let dd5 = 0x98 + 0x70 + 5 * 8;
    assert_eq!(u32::from_le_bytes(pe[dd5..dd5 + 4].try_into().unwrap()), 0x2000);
    assert_eq!(u32::from_le_bytes(pe[dd5 + 4..dd5 + 8].try_into().unwrap()), 8);
    let mut fat = [0u8; 16384];
    assert_eq!(write_eltorito_fat12(&mut fat), 16384);
    assert_eq!(fat[510], 0x55);
    assert_eq!(fat[511], 0xAA);
    assert_eq!(&fat[ELTORITO_BOOTX64_OFF..ELTORITO_BOOTX64_OFF + 2], b"MZ");
    assert!(edk2_pe_loadimage_ok(&pe), "DxeCore LoadImage headers");
    assert!(edk2_fat12_bootx64_ok(&fat), "FatDxe OpenDevice + BOOTX64 walk");
    assert_eq!(edk2_eltorito_partition_blocks(ELTORITO_SECTOR_COUNT), 8);
    let mut iso_buf = [0u8; crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES];
    write_placeholder_iso(&mut iso_buf);
    assert!(edk2_iso9660_bootx64_ok(&iso_buf), "ISO9660 EFI/BOOT/BOOTX64");
    assert!(present_placeholder());
    assert!(!eltorito_catalog_read());
    assert!(!eltorito_boot_image_read());
    let pvd = host_read10(16).expect("PVD");
    assert_eq!(&pvd[1..6], b"CD001");
    assert!(!eltorito_catalog_read());
    assert!(!eltorito_boot_image_read());
    let cat = host_read10(20).expect("catalog");
    assert_eq!(cat[0], 0x01);
    assert_eq!(cat[30], 0x55);
    assert_eq!(cat[31], 0xAA);
    assert!(eltorito_validation_checksum_ok(&cat[..32]));
    assert_eq!(cat[32], 0x88);
    assert!(eltorito_catalog_read());
    assert!(!eltorito_boot_image_read());
    assert_eq!(last_read_lba(), 20);
    let img = host_read10(22).expect("load LBA FAT");
    assert_eq!(img[510], 0x55);
    assert_eq!(img[511], 0xAA);
    assert!(eltorito_boot_image_read());
    assert_eq!(last_read_lba(), 22);
    let pe_lba = 22 + (ELTORITO_BOOTX64_OFF / ISO_SECTOR) as u32;
    let file_sec = host_read10(pe_lba).expect("BOOTX64 ISO sector");
    assert_eq!(&file_sec[0..2], b"MZ");
    assert_eq!(&file_sec[0x80..0x84], b"PE\0\0");
    let mut found = false;
    for w in file_sec.windows(ELTORITO_PAYLOAD_MAGIC.len()) {
        if w == ELTORITO_PAYLOAD_MAGIC {
            found = true;
            break;
        }
    }
    assert!(found, "PE .text must embed RN-ELT immediates");
    let iso_pe = host_read10(33).expect("ISO9660 BOOTX64.EFI");
    assert_eq!(&iso_pe[0..2], b"MZ");
    reset();
}

#[test]
fn product_iso_window_does_not_truncate_and_is_not_lab_stub() {
    reset();
    assert!(is_lab_eltorito_stub_len(0));
    assert!(is_lab_eltorito_stub_len(MOCK_EFI_ISO_BYTES));
    assert!(!is_lab_eltorito_stub_len(MOCK_EFI_ISO_BYTES + ISO_SECTOR));
    assert!(present_placeholder());
    assert_eq!(retained_len(), MOCK_EFI_ISO_BYTES);
    assert_eq!(GUEST_CD_ISO_CAP, MOCK_EFI_ISO_BYTES);
    assert!(!product_iso_window_armed());
    assert!(is_lab_eltorito_media());
    reset();
    let extra = MOCK_EFI_ISO_BYTES + ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    iso[MOCK_EFI_ISO_BYTES] = 0x5A;
    iso[extra - 1] = 0xA5;
    assert!(present(&iso, 9));
    assert_eq!(retained_len(), extra);
    assert!(product_iso_window_armed());
    assert!(!is_lab_eltorito_media());
    let last_lba = (MOCK_EFI_ISO_BYTES / ISO_SECTOR) as u32;
    let last = host_read10(last_lba).expect("product window last sector");
    assert_eq!(last[0], 0x5A);
    assert_eq!(last[ISO_SECTOR - 1], 0xA5);
    reset();
    assert!(!product_iso_window_armed());
    assert!(is_lab_eltorito_media());
}

#[test]
fn product_window_arms_on_perc_image_latch_without_an_esp_iso() {
    // Iron ac1f8619: bare Lexar ESP, spare image latched, Ubuntu tail
    // started. The ISO-only window left disk_bytes=0 and GRUB at grub>.
    assert!(product_window_armed_from(0, true));
    assert!(product_window_armed_from(MOCK_EFI_ISO_BYTES, true));
    assert!(product_window_armed_from(MOCK_EFI_ISO_BYTES + ISO_SECTOR, false));
    assert!(!product_window_armed_from(0, false));
    assert!(!product_window_armed_from(MOCK_EFI_ISO_BYTES, false));
    // Host never latches, so the live predicate still follows the CD alone.
    assert!(!crate::mgmt::megaraid::perc_image_boot_latched());
    reset();
    assert!(present_placeholder());
    assert!(!product_iso_window_armed());
    reset();
}

fn host_read10_n(lba: u32, nsec: u8) -> Vec<u8> {
    host_read10_count(lba, u16::from(nsec), 0)
}

/// PACKET READ(10) of `nsec` CD sectors. `cyl` is the ATAPI byte-count
/// written to LBA mid/high before PACKET (0 / 0xFFFF = full 31-sector DRQ).
fn host_read10_count(lba: u32, nsec: u16, cyl: u16) -> Vec<u8> {
    let _ = ata_io(0x01F4, false, 1, u64::from(cyl as u8));
    let _ = ata_io(0x01F5, false, 1, u64::from((cyl >> 8) as u8));
    let _ = ata_io(0x01F7, false, 1, 0xA0);
    let cdb = [
        0x28u8,
        0,
        (lba >> 24) as u8,
        (lba >> 16) as u8,
        (lba >> 8) as u8,
        lba as u8,
        0,
        (nsec >> 8) as u8,
        nsec as u8,
        0,
        0,
        0,
    ];
    for chunk in cdb.chunks(2) {
        let w = u64::from(chunk[0]) | (u64::from(chunk.get(1).copied().unwrap_or(0)) << 8);
        let _ = ata_io(0x01F0, false, 2, w);
    }
    let bytes = nsec as usize * ISO_SECTOR;
    let mut out = vec![0u8; bytes];
    for i in 0..bytes / 2 {
        let w = ata_io(0x01F0, true, 2, 0);
        out[i * 2] = w as u8;
        out[i * 2 + 1] = (w >> 8) as u8;
    }
    out
}

#[test]
fn product_iso_read10_eight_sectors_is_not_short() {
    reset();
    let extra = MOCK_EFI_ISO_BYTES + 8 * ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    for i in 0..8 {
        iso[MOCK_EFI_ISO_BYTES + i * ISO_SECTOR] = 0xA0 + i as u8;
    }
    assert!(present(&iso, 9));
    assert!(product_iso_window_armed());
    let lba = (MOCK_EFI_ISO_BYTES / ISO_SECTOR) as u32;
    let buf = host_read10_n(lba, 8);
    assert_eq!(buf.len(), 8 * ISO_SECTOR);
    for i in 0..8 {
        assert_eq!(buf[i * ISO_SECTOR], 0xA0 + i as u8, "sector {i}");
    }
    reset();
}

#[test]
fn product_iso_read10_thirty_two_sectors_is_not_short() {
    reset();
    let extra = MOCK_EFI_ISO_BYTES + 32 * ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    for i in 0..32 {
        iso[MOCK_EFI_ISO_BYTES + i * ISO_SECTOR] = 0xB0 + i as u8;
        iso[MOCK_EFI_ISO_BYTES + i * ISO_SECTOR + ISO_SECTOR - 1] = 0x40 + i as u8;
    }
    assert!(present(&iso, 9));
    assert!(product_iso_window_armed());
    let lba = (MOCK_EFI_ISO_BYTES / ISO_SECTOR) as u32;
    // OVMF IdeMode MaxBlock = 0xFFFF/2048 = 31; cylinder 0xFFFF.
    let buf = host_read10_count(lba, 32, 0xFFFF);
    assert_eq!(buf.len(), 32 * ISO_SECTOR);
    for i in 0..32 {
        assert_eq!(buf[i * ISO_SECTOR], 0xB0 + i as u8, "sector {i} first");
        assert_eq!(
            buf[i * ISO_SECTOR + ISO_SECTOR - 1],
            0x40 + i as u8,
            "sector {i} last"
        );
    }
    reset();
}

#[test]
fn product_iso_read10_forty_sectors_two_drqs() {
    reset();
    let extra = MOCK_EFI_ISO_BYTES + 40 * ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    for i in 0..40 {
        iso[MOCK_EFI_ISO_BYTES + i * ISO_SECTOR] = 0xC0 + i as u8;
    }
    assert!(present(&iso, 9));
    let lba = (MOCK_EFI_ISO_BYTES / ISO_SECTOR) as u32;
    let buf = host_read10_count(lba, 40, 0xFFFF);
    assert_eq!(buf.len(), 40 * ISO_SECTOR);
    for i in 0..40 {
        assert_eq!(buf[i * ISO_SECTOR], 0xC0 + i as u8, "sector {i}");
    }
    reset();
}

#[test]
fn product_iso_read10_eight_sectors_four_sector_drq() {
    reset();
    let extra = MOCK_EFI_ISO_BYTES + 8 * ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    for i in 0..8 {
        iso[MOCK_EFI_ISO_BYTES + i * ISO_SECTOR] = 0xD0 + i as u8;
    }
    assert!(present(&iso, 9));
    let lba = (MOCK_EFI_ISO_BYTES / ISO_SECTOR) as u32;
    // Old 4-sector DRQ completed the CDB short; continue until count=8.
    let buf = host_read10_count(lba, 8, (4 * ISO_SECTOR) as u16);
    assert_eq!(buf.len(), 8 * ISO_SECTOR);
    for i in 0..8 {
        assert_eq!(buf[i * ISO_SECTOR], 0xD0 + i as u8, "sector {i}");
    }
    reset();
}

fn start_read10_count(lba: u32, nsec: u16, cyl: u16) {
    let _ = ata_io(0x01F4, false, 1, u64::from(cyl as u8));
    let _ = ata_io(0x01F5, false, 1, u64::from((cyl >> 8) as u8));
    let _ = ata_io(0x01F7, false, 1, 0xA0);
    let cdb = [
        0x28u8,
        0,
        (lba >> 24) as u8,
        (lba >> 16) as u8,
        (lba >> 8) as u8,
        lba as u8,
        0,
        (nsec >> 8) as u8,
        nsec as u8,
        0,
        0,
        0,
    ];
    for chunk in cdb.chunks(2) {
        let w = u64::from(chunk[0]) | (u64::from(chunk.get(1).copied().unwrap_or(0)) << 8);
        let _ = ata_io(0x01F0, false, 2, w);
    }
}

#[test]
fn take_data_bulk_matches_word_read10_across_drq_and_raises_irq14() {
    use crate::devices::guest_irq::{self, ioapic_write, take_inject_vector, ATA_GSI};
    use crate::devices::guest_platform;
    reset();
    guest_irq::reset();
    guest_platform::reset();
    let extra = MOCK_EFI_ISO_BYTES + 32 * ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    for i in 0..32 {
        iso[MOCK_EFI_ISO_BYTES + i * ISO_SECTOR] = 0xE0 + i as u8;
        iso[MOCK_EFI_ISO_BYTES + i * ISO_SECTOR + ISO_SECTOR - 1] = 0x50 + i as u8;
    }
    assert!(present(&iso, 9));
    let lba = (MOCK_EFI_ISO_BYTES / ISO_SECTOR) as u32;
    let words = host_read10_count(lba, 32, 0xFFFF);
    assert_eq!(words.len(), 32 * ISO_SECTOR);

    reset();
    guest_irq::reset();
    guest_platform::reset();
    assert!(present(&iso, 9));
    ioapic_write(0, 0x10 + 2 * u32::from(ATA_GSI));
    ioapic_write(0x10, 0x40);
    start_read10_count(lba, 32, 0xFFFF);
    let mut bulk = vec![0u8; 32 * ISO_SECTOR];
    let mut done = 0usize;
    let mut crossed = false;
    while done < bulk.len() {
        let want = (bulk.len() - done).min(1024);
        let taken = take_data_bulk(0x1F0, &mut bulk[done..done + want]);
        assert!(taken >= 2 && taken % 2 == 0, "taken={taken} done={done}");
        done += taken;
        if done == 31 * ISO_SECTOR {
            crossed = true;
        }
    }
    assert!(crossed, "must observe the 31-sector DRQ boundary");
    assert_eq!(bulk, words);
    assert_eq!(take_inject_vector(), Some(0x40));
    assert_eq!(take_data_bulk(0x1F7, &mut [0u8; 2]), 0);
    reset();
    guest_irq::reset();
    guest_platform::reset();
}

#[test]
fn product_iso_identify_is_pio_only_and_nien_masks_irq() {
    use crate::devices::guest_irq::{self, ioapic_write, take_inject_vector, ATA_GSI};
    use crate::devices::guest_platform;
    reset();
    guest_irq::reset();
    guest_platform::reset();
    let extra = MOCK_EFI_ISO_BYTES + ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    assert!(present(&iso, 9));
    let w0 = host_identify_word0().expect("IDENTIFY");
    assert_eq!(w0, 0x85C0);
    let mut w49 = 0u16;
    for n in 1..50 {
        let w = ata_io(0x01F0, true, 2, 0) as u16;
        if n == 49 {
            w49 = w;
        }
    }
    assert_eq!(w49, 0x0200, "IDENTIFY word 49 LBA, no DMA");
    guest_irq::reset();
    ioapic_write(0, 0x10 + 2 * u32::from(ATA_GSI));
    ioapic_write(0x10, 0x40);
    let _ = ata_io(0x03F6, false, 1, 0x02);
    assert!(
        crate::devices::ide_cdrom::ata_nien(),
        "nIEN latched on device control"
    );
    let _ = ata_io(0x01F7, false, 1, 0xA0);
    assert!(
        take_inject_vector().is_none(),
        "nIEN must suppress ATA IRQ 14"
    );
    let _ = ata_io(0x03F6, false, 1, 0x00);
    let _ = ata_io(0x01F7, false, 1, 0xA0);
    assert_eq!(take_inject_vector(), Some(0x40));
    reset();
    guest_irq::reset();
    guest_platform::reset();
}

#[test]
fn ata_srst_and_device_reset_invalidate_in_flight_cd_completion() {
    use crate::devices::ide_cdrom::{cd_completion_state, cd_reset_gen_for_test, CdCompletion};
    use crate::guest::slot;
    reset();
    assert!(present_placeholder());
    let s = slot::current();
    let was_on = slot::is_on(s);
    slot::set_on(s, true);
    let slot_gen = slot::slot_gen(s);
    let reset_gen = cd_reset_gen_for_test();
    assert_eq!(
        cd_completion_state(slot_gen, reset_gen),
        CdCompletion::Live
    );
    let _ = ata_io(0x03F6, false, 1, 0x04);
    assert_eq!(
        cd_completion_state(slot_gen, reset_gen),
        CdCompletion::CdReset
    );
    let _ = ata_io(0x03F6, false, 1, 0x00);
    let slot_gen = slot::slot_gen(s);
    let reset_gen = cd_reset_gen_for_test();
    assert_eq!(
        cd_completion_state(slot_gen, reset_gen),
        CdCompletion::Live
    );
    let _ = ata_io(0x01F7, false, 1, 0x08);
    assert_eq!(
        cd_completion_state(slot_gen, reset_gen),
        CdCompletion::CdReset
    );
    slot::set_on(s, false);
    assert_eq!(
        cd_completion_state(slot_gen, reset_gen),
        CdCompletion::SlotReset
    );
    slot::set_on(s, was_on);
    reset();
}

fn pci_cfg_read(off: u8, size: u8) -> u32 {
    // PIIX `00:01.1`. Library media hides the slot-0 duplicate at `00:00.1`.
    pci_write_addr(0x8000_0900 | u32::from(off));
    pci_read_data(0xCFC + u16::from(off & 3), size)
}

fn pci_cfg_write(off: u8, size: u8, val: u32) {
    pci_write_addr(0x8000_0900 | u32::from(off));
    pci_write_data(0xCFC + u16::from(off & 3), size, val);
}

fn arm_windows_library_cd() -> std::sync::MutexGuard<'static, ()> {
    let iso = crate::mgmt::iso_library::iso_test_lock();
    crate::mgmt::iso_library::clear_library_for_test();
    crate::devices::guest_hyperv::reset();
    let ten = 10_240u64 * 1024 * 1024;
    let bytes = 2u64 * 1024 * 1024 * 1024;
    crate::mgmt::iso_library::begin_library(
        crate::mgmt::megaraid::IRON_LD1_BYTES,
        crate::mgmt::megaraid::PERC_IMAGE_BYTES + ten,
        bytes,
    )
    .unwrap();
    assert!(crate::mgmt::iso_library::arm_cd_boot());
    crate::devices::guest_hyperv::enable();
    assert!(present_library());
    iso
}

fn disarm_windows_library_cd() {
    crate::mgmt::iso_library::clear_library_for_test();
    crate::devices::guest_hyperv::reset();
    reset();
}

fn packet_cdb(cdb: [u8; 12], out: &mut [u8]) {
    let _ = ata_io(0x01F4, false, 1, 0xFF);
    let _ = ata_io(0x01F5, false, 1, 0xFF);
    let _ = ata_io(0x01F7, false, 1, 0xA0);
    for chunk in cdb.chunks(2) {
        let w = u64::from(chunk[0]) | (u64::from(chunk[1]) << 8);
        let _ = ata_io(0x01F0, false, 2, w);
    }
    for slot in out.chunks_mut(2) {
        let w = ata_io(0x01F0, true, 2, 0);
        slot[0] = w as u8;
        if slot.len() > 1 {
            slot[1] = (w >> 8) as u8;
        }
    }
}

#[test]
fn idetim_defaults_to_primary_decode_and_rmw_keeps_the_other_channel() {
    reset();
    assert!(present_placeholder());
    assert_eq!(pci_cfg_read(0x40, 4), 0x0000_8000);
    pci_cfg_write(0x40, 2, 0x8001);
    assert_eq!(pci_cfg_read(0x40, 4), 0x0000_8001);
    pci_cfg_write(0x42, 2, 0x8000);
    assert_eq!(pci_cfg_read(0x40, 4), 0x8000_8001);
    pci_cfg_write(0x41, 1, 0x00);
    assert_eq!(pci_cfg_read(0x40, 4), 0x8000_0001);
    reset();
}

#[test]
fn windows_ide_compatibility_bars_are_zero_and_ovmf_bars_stay() {
    reset();
    crate::devices::guest_hyperv::reset();
    crate::mgmt::iso_library::clear_library_for_test();
    assert!(present_placeholder());
    assert_eq!(pci_cfg_read(0x10, 4), 0x1F1);
    assert_eq!(pci_cfg_read(0x3C, 4), 0x0000_010E);
    pci_cfg_write(0x10, 4, 0xFFFF_FFFF);
    assert_eq!(pci_cfg_read(0x10, 4), 0xFFFF_FFF9);
    reset();

    let _iso = arm_windows_library_cd();
    assert_eq!(pci_cfg_read(0x10, 4), 0);
    assert_eq!(pci_cfg_read(0x14, 4), 0);
    assert_eq!(pci_cfg_read(0x18, 4), 0);
    assert_eq!(pci_cfg_read(0x1C, 4), 0);
    assert_eq!(pci_cfg_read(0x3C, 4), 0);
    pci_cfg_write(0x10, 4, 0xFFFF_FFFF);
    assert_eq!(pci_cfg_read(0x10, 4), 0);
    pci_cfg_write(0x20, 4, 0xFFFF_FFFF);
    assert_eq!(pci_cfg_read(0x20, 4), 0xFFFF_FFF1);
    pci_cfg_write(0x04, 2, 0);
    assert_eq!(pci_cfg_read(0x04, 2) & 0xFFFF, 0);
    disarm_windows_library_cd();
}

#[test]
fn windows_secondary_ide_floats_while_primary_decode_stays() {
    let _iso = arm_windows_library_cd();
    assert_ne!(ata_io(0x01F7, true, 1, 0) as u8, 0xFF);
    assert_eq!(ata_io(0x0177, true, 1, 0) as u8, 0xFF);
    assert_eq!(ata_io(0x0376, true, 1, 0) as u8, 0xFF);
    let _ = ata_io(0x0177, false, 1, 0xA1);
    assert_eq!(ata_io(0x0177, true, 1, 0) as u8, 0xFF);
    pci_cfg_write(0x42, 2, 0x8000);
    assert_eq!(pci_cfg_read(0x40, 4) & 0x8000_0000, 0x8000_0000);
    assert_eq!(ata_io(0x0177, true, 1, 0) as u8, 0xFF);
    assert_eq!(ata_io(0x0376, true, 1, 0) as u8, 0xFF);
    disarm_windows_library_cd();
}

#[test]
fn get_event_requires_polled_media_class() {
    reset();
    assert!(present_placeholder());

    let mut nea = [0u8; 4];
    packet_cdb([0x4A, 1, 0, 0, 0x40, 0, 0, 0, 4, 0, 0, 0], &mut nea);
    assert_eq!(nea, [0x00, 0x02, 0x80, 0x10]);

    let _ = ata_io(0x01F4, false, 1, 0xFF);
    let _ = ata_io(0x01F5, false, 1, 0xFF);
    let _ = ata_io(0x01F7, false, 1, 0xA0);
    let async_cdb: [u8; 12] = [0x4A, 0, 0, 0, 0x10, 0, 0, 0, 8, 0, 0, 0];
    for chunk in async_cdb.chunks(2) {
        let w = u64::from(chunk[0]) | (u64::from(chunk[1]) << 8);
        let _ = ata_io(0x01F0, false, 2, w);
    }
    assert_ne!(ata_io(0x01F7, true, 1, 0) as u8 & 0x01, 0, "CHECK CONDITION");

    let mut sense = [0u8; 18];
    packet_cdb([0x03, 0, 0, 0, 18, 0, 0, 0, 0, 0, 0, 0], &mut sense);
    assert_eq!(sense[2] & 0x0F, 0x05);
    assert_eq!(sense[12], 0x24);
    reset();
}

#[test]
fn lba_to_msf_saturates_dvd_lead_out() {
    let lead_out = (4_700_000_000u64 / 2048) as u32;
    assert_eq!(lba_to_msf(lead_out), [0, 255, 59, 74]);
}

#[test]
fn identify_word80_and_mmc_toc_event_disc_info() {
    reset();
    assert!(present_placeholder());
    let _ = ata_io(0x01F7, false, 1, 0xA1);
    let mut ident = [0u8; 512];
    for i in 0..256 {
        let w = ata_io(0x01F0, true, 2, 0) as u16;
        ident[i * 2] = w as u8;
        ident[i * 2 + 1] = (w >> 8) as u8;
    }
    assert_eq!(u16::from_le_bytes([ident[160], ident[161]]), 0x001E);

    let mut event = [0u8; 8];
    packet_cdb([0x4A, 1, 0, 0, 0x10, 0, 0, 0, 8, 0, 0, 0], &mut event);
    assert_eq!(event, [0x00, 0x06, 0x04, 0x10, 0x00, 0x02, 0x00, 0x00]);

    let mut toc = [0u8; 20];
    packet_cdb([0x43, 0, 0, 0, 0, 0, 0, 0, 20, 0, 0, 0], &mut toc);
    assert_eq!(&toc[8..12], &0u32.to_be_bytes());
    assert_eq!(toc[14], 0xAA);

    let mut toc_msf = [0u8; 20];
    packet_cdb([0x43, 2, 0, 0, 0, 0, 0, 0, 20, 0, 0, 0], &mut toc_msf);
    assert_eq!(&toc_msf[8..12], &[0, 0, 2, 0]);

    let mut session = [0u8; 12];
    packet_cdb([0x43, 0, 1, 0, 0, 0, 0, 0, 12, 0, 0, 0], &mut session);
    assert_eq!(&session[0..4], &[0, 10, 1, 1]);
    assert_eq!(session[6], 1);
    assert_eq!(&session[8..12], &0u32.to_be_bytes());

    let mut session_msf = [0u8; 12];
    packet_cdb([0x43, 2, 1, 0, 0, 0, 0, 0, 12, 0, 0, 0], &mut session_msf);
    assert_eq!(&session_msf[8..12], &[0, 0, 2, 0]);

    let mut disc = [0u8; 34];
    packet_cdb([0x51, 0, 0, 0, 0, 0, 0, 0, 34, 0, 0, 0], &mut disc);
    assert_eq!(&disc[0..2], &32u16.to_be_bytes());
    assert_eq!(disc[2], 0x0E);
    assert_eq!(&disc[3..7], &[1, 1, 1, 1]);
    reset();
}

fn tools_cmd(op: u8, out: &mut [u8]) -> bool {
    let mut cdb = [0u8; 12];
    cdb[0] = op;
    match op {
        0x03 | 0x12 => cdb[4] = out.len() as u8,
        0x28 => {
            cdb[5] = 16;
            cdb[8] = 1;
        }
        0xA8 => {
            cdb[5] = 16;
            cdb[9] = 1;
        }
        0x4A => {
            cdb[1] = 1;
            cdb[4] = 0x10;
            cdb[8] = 8;
        }
        _ => cdb[8] = out.len() as u8,
    }
    let _ = ata_io(0x01F4, false, 1, 0xFF);
    let _ = ata_io(0x01F5, false, 1, 0xFF);
    let _ = ata_io(0x01F7, false, 1, 0xA0);
    for chunk in cdb.chunks(2) {
        let _ = ata_io(0x01F0, false, 2, u64::from(chunk[0]) | (u64::from(chunk[1]) << 8));
    }
    if ata_io(0x01F7, true, 1, 0) as u8 & 0x01 != 0 {
        return false;
    }
    for pair in out.chunks_mut(2) {
        let w = ata_io(0x01F0, true, 2, 0);
        pair[0] = w as u8;
        pair[1] = (w >> 8) as u8;
    }
    true
}

fn tools_sense(op: u8) -> (u8, u8) {
    assert!(!tools_cmd(op, &mut []), "{op:#x} must fail");
    let mut sense = [0u8; 18];
    assert!(tools_cmd(0x03, &mut sense));
    (sense[2] & 0x0F, sense[12])
}

fn tools_event() -> (u8, u8) {
    let mut ev = [0u8; 8];
    assert!(tools_cmd(0x4A, &mut ev));
    (ev[4], ev[5])
}

fn arm_tools_cd() {
    use crate::mgmt::guest_tools;
    reset();
    crate::mgmt::iso_library::clear_library_for_test();
    guest_tools::reset_for_test();
    assert!(present_placeholder());
    crate::devices::guest_hyperv::enable();
    assert!(guest_tools::arm(42));
    guest_tools::arm_for_slot(42);
    assert!(super::present_tools());
}

fn disarm_tools_cd() {
    crate::mgmt::guest_tools::reset_for_test();
    disarm_windows_library_cd();
}

#[test]
fn tools_cd_serves_raynutools_and_changes_media_live() {
    use crate::mgmt::guest_tools::{slot_mounted, TOOLS_ISO_BLOCKS};
    let _iso = crate::mgmt::iso_library::iso_test_lock();
    arm_tools_cd();
    assert!(super::windows_tools_cd());
    assert!(!linux_ata_floating_bus(true));
    assert_eq!(retained_len(), MOCK_EFI_ISO_BYTES, "product window switch untouched");
    assert_eq!(pci_cfg_read(0x10, 4), 0);

    let mut cap = [0u8; 8];
    assert!(tools_cmd(0x25, &mut cap));
    assert_eq!(cap[..4], (TOOLS_ISO_BLOCKS - 1).to_be_bytes());
    let mut toc = [0u8; 20];
    assert!(tools_cmd(0x43, &mut toc));
    assert_eq!(toc[16..20], TOOLS_ISO_BLOCKS.to_be_bytes());
    for op in [0x28, 0xA8] {
        let mut pvd = [0u8; 2048];
        assert!(tools_cmd(op, &mut pvd));
        assert_eq!(&pvd[40..50], b"RAYNUTOOLS");
    }
    assert!(!super::library_read_pending());
    let _ = host_read10(20).unwrap();
    let _ = host_read10(22).unwrap();
    assert!(!eltorito_catalog_read() && !eltorito_boot_image_read());
    assert_eq!(tools_event(), (0, 2));

    assert!(super::eject_tools_live(0));
    assert!(!slot_mounted());
    assert!(!linux_ata_floating_bus(true), "empty tray stays responsive");
    assert_eq!(tools_event(), (3, 0));
    assert_eq!(tools_event(), (0, 0));
    assert_eq!(tools_sense(0x00), (0x06, 0x28));
    for op in [0x00, 0x25, 0x28, 0xA8, 0x43] {
        assert_eq!(tools_sense(op), (0x02, 0x3A));
    }

    assert!(super::insert_tools_live(0));
    assert!(slot_mounted());
    assert_eq!(tools_sense(0x00), (0x06, 0x28));
    assert_eq!(tools_event(), (2, 2));
    assert_eq!(tools_event(), (0, 2));
    assert!(tools_cmd(0x00, &mut []));
    assert!(tools_cmd(0x25, &mut cap));
    assert_eq!(cap[..4], (TOOLS_ISO_BLOCKS - 1).to_be_bytes());

    assert!(super::eject_tools_live(0));
    reset();
    assert!(!super::windows_tools_cd() && !super::tools_tray_visible(0));
    assert!(!super::insert_tools_live(0));
    assert!(!super::eject_tools_live(99));
    disarm_tools_cd();
}

#[test]
fn library_iso_wins_over_tools_cd() {
    let _iso = arm_windows_library_cd();
    let lib = retained_len();
    crate::mgmt::guest_tools::set_slot_mounted(0, true);
    assert!(!super::present_tools());
    assert!(!super::windows_tools_cd());
    assert_eq!(retained_len(), lib);
    let _ = tools_cmd(0x28, &mut []);
    assert!(super::take_library_read().is_some(), "read goes to the library");
    disarm_tools_cd();
}
