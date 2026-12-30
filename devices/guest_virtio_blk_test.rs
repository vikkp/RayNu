use super::{
    attach_disk, attach_disk_keep, blk_sector_rw, decode_mmio_insn, disk_bytes, disk_bytes_written,
    flush_status, force_flush_fail_for_test, is_virtio_bar_2m_gpa, is_virtio_bar_gpa, iso_visible,
    latch_dxe_virtio_did, mmio_decoded_len, mmio_effective_len, mmio_insn_bytes_this_page,
    mmio_read, mmio_read_iso, mmio_write, mmio_write_iso, pci_addr_selects_owned,
    pci_addr_selects_slot0, pci_addr_selects_virtio, pci_addr_selects_virtio_iso,
    pci_addr_selects_virtio_spare, pci_config_addr, pci_config_addr_iso, pci_config_addr_slot0,
    pci_config_addr_spare, pci_enumerated, pci_read_data, pci_write_addr, pci_write_data,
    pei_host_bridge_did, present, process_blk_queue_in, process_iso_queue_in,
    process_spare_queue_in, queues_armed,
    has_completed_inflight, poll_completions, raynu_f_disk_read, raynu_f_disk_write, reset,
    reset_keep_disk, set_test_perc_async, take_marker,
    virtio_disk_evidence, virtio_needs_pit_over_uart, GUEST_VIRTIO_BAR0_DEFAULT,
    GUEST_VIRTIO_BAR0_SIZE_MASK, GUEST_VIRTIO_ISO_BAR0_DEFAULT, GUEST_VIRTIO_PCI_DEVICE,
    GUEST_VIRTIO_PCI_VENDOR, M7_E5_OVMF_VIRTIO_OK_MARKER, VIRTIO_BLK_F_RO, VIRTIO_BLK_S_IOERR,
    VIRTIO_BLK_S_OK, VIRTIO_BLK_T_FLUSH, VIRTIO_BLK_T_IN, VIRTIO_BLK_T_OUT, VIRTIO_F_VERSION_1,
    VIRTIO_PCI_CAP_COMMON, VIRTIO_PCI_CAP_NOTIFY, VIRTIO_PCI_CAP_VNDR, VIRTIO_XFER_CHUNK,
};
use crate::devices::guest_platform::{
    boot_order_cd_then_disk, pci_bdf, HOST_BRIDGE_DEVICE, HOST_BRIDGE_VENDOR,
};
use crate::devices::ide_cdrom;

#[test]
fn pci_bdf_is_probe_slot_not_ide() {
    let addr = pci_config_addr();
    assert_eq!(pci_bdf(addr), (0, 2, 0, 0));
    assert!(pci_addr_selects_virtio(addr));
    assert_eq!(pci_config_addr_slot0(), 0x8000_0000);
    assert!(pci_addr_selects_slot0(0x8000_0000));
    assert!(pci_addr_selects_owned(0x8000_0000));
    assert!(!pci_addr_selects_virtio(0x8000_0000));
    assert!(!pci_addr_selects_virtio(0x8000_0900)); // 00:01.1 IDE
    assert!(!pci_addr_selects_virtio(0x8000_0100)); // 00:00.1 IDE
    assert!(!pci_addr_selects_virtio(0x8000_4000)); // 00:08.0 host
    assert!(!pci_addr_selects_virtio(0x8000_0800)); // 00:01.0 ISA
    assert_eq!(pci_bdf(pci_config_addr_iso()), (0, 3, 0, 0));
    assert!(pci_addr_selects_virtio_iso(pci_config_addr_iso()));
    assert!(pci_addr_selects_owned(pci_config_addr_iso()));
    assert_eq!(pci_bdf(pci_config_addr_spare()), (0, 4, 0, 0));
    assert!(pci_addr_selects_virtio_spare(pci_config_addr_spare()));
    assert!(pci_addr_selects_owned(pci_config_addr_spare()));
}

#[test]
fn lab_stub_keeps_enum_cap_product_iso_gets_vendor_caps() {
    use crate::devices::ide_cdrom::{
        present as present_iso, reset as reset_cd, write_placeholder_iso, ISO_SECTOR,
        MOCK_EFI_ISO_BYTES,
    };
    reset();
    reset_cd();
    assert!(present());
    assert!(latch_dxe_virtio_did());
    pci_write_addr(pci_config_addr() | 0x40);
    assert_eq!(pci_read_data(0xCFC, 4), 0x0001_0010, "lab enum stub cap");
    assert!(!queues_armed());
    assert!(
        !virtio_needs_pit_over_uart(),
        "iso=0 queues off does not prefer PIT over UART"
    );
    reset();
    reset_cd();
    let extra = MOCK_EFI_ISO_BYTES + ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    assert!(present_iso(&iso, 9));
    assert!(present());
    assert!(queues_armed());
    assert!(latch_dxe_virtio_did());
    pci_write_addr(pci_config_addr() | 0x40);
    let cap0 = pci_read_data(0xCFC, 4);
    assert_eq!(cap0 as u8, VIRTIO_PCI_CAP_VNDR);
    assert_eq!((cap0 >> 24) as u8, VIRTIO_PCI_CAP_COMMON);
    pci_write_addr(pci_config_addr() | 0x50);
    let cap1 = pci_read_data(0xCFC, 4);
    assert_eq!(cap1 as u8, VIRTIO_PCI_CAP_VNDR);
    assert_eq!((cap1 >> 24) as u8, VIRTIO_PCI_CAP_NOTIFY);
    pci_write_addr(pci_config_addr() | 0x10);
    pci_write_data(0xCFC, 4, 0xFFFF_FFFF);
    let sz = pci_read_data(0xCFC, 4);
    assert_eq!(sz, GUEST_VIRTIO_BAR0_SIZE_MASK);
    pci_write_data(0xCFC, 4, GUEST_VIRTIO_BAR0_DEFAULT);
    assert!(is_virtio_bar_gpa(u64::from(GUEST_VIRTIO_BAR0_DEFAULT)));
    pci_write_data(0xCFC, 4, 0x8000_1000);
    assert!(
        is_virtio_bar_gpa(0x8000_1000),
        "virtio BAR trap over scratch"
    );
    assert!(!is_virtio_bar_gpa(u64::from(GUEST_VIRTIO_BAR0_DEFAULT)));
    pci_write_data(0xCFC, 4, GUEST_VIRTIO_BAR0_DEFAULT);
    assert!(is_virtio_bar_gpa(u64::from(GUEST_VIRTIO_BAR0_DEFAULT)));
    pci_write_addr(pci_config_addr() | 0x3C);
    assert_eq!(
        pci_read_data(0xCFC, 1) as u8,
        crate::devices::guest_irq::VIRTIO_PIC_IRQ
    );
    assert!(is_virtio_bar_2m_gpa(
        u64::from(GUEST_VIRTIO_BAR0_DEFAULT) + 0x1000
    ));
    assert!(iso_visible());
    assert!(pci_addr_selects_virtio_iso(pci_config_addr_iso()));
    pci_write_addr(pci_config_addr_iso());
    let iso_id = pci_read_data(0xCFC, 4);
    assert_eq!(iso_id as u16, GUEST_VIRTIO_PCI_VENDOR);
    assert_eq!((iso_id >> 16) as u16, GUEST_VIRTIO_PCI_DEVICE);
    assert!(is_virtio_bar_gpa(u64::from(GUEST_VIRTIO_ISO_BAR0_DEFAULT)));
    assert_eq!(mmio_read(0x10, 2), 0xFFFF, "msix_config 16-bit");
    assert_eq!(mmio_read(0x10, 4), 0x0001_FFFF, "packed num_queues=1");
    assert_eq!(
        mmio_read(0x18, 4),
        0xFFFF_0080,
        "packed virtio common cfg queue_msix"
    );
    assert_eq!(mmio_read(0x1A, 2), 0xFFFF);
    assert_eq!(mmio_read_iso(0x04, 4) & VIRTIO_BLK_F_RO, VIRTIO_BLK_F_RO);
    let cap = mmio_read_iso(0x200, 8);
    assert_eq!(cap, (extra / 512) as u64);
    pci_write_addr(pci_config_addr_spare());
    assert_eq!(
        pci_read_data(0xCFC, 4),
        0xFFFF_FFFF,
        "unarmed spare stays hidden"
    );
    assert!(!crate::devices::guest_platform::is_platform_sink_gpa(
        u64::from(GUEST_VIRTIO_BAR0_DEFAULT)
    ));
    reset();
    reset_cd();
    assert!(!queues_armed());
    assert!(!iso_visible());
    assert!(!is_virtio_bar_gpa(u64::from(GUEST_VIRTIO_BAR0_DEFAULT)));
}

/// Linux 6.12 `virtio_pci_modern` probe: reset, ACK/DRIVER, VERSION_1
/// features, FEATURES_OK, queue enable, DRIVER_OK, capacity.
#[test]
fn linux_virtio_pci_modern_probe_reaches_capacity() {
    use crate::devices::ide_cdrom::{
        present as present_iso, reset as reset_cd, write_placeholder_iso, ISO_SECTOR,
        MOCK_EFI_ISO_BYTES,
    };
    const ACK: u8 = 1;
    const DRIVER: u8 = 2;
    const DRIVER_OK: u8 = 4;
    const FEATURES_OK: u8 = 8;
    reset();
    reset_cd();
    let extra = MOCK_EFI_ISO_BYTES + ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    assert!(present_iso(&iso, 9));
    assert!(present());
    assert!(queues_armed());
    assert!(
        virtio_needs_pit_over_uart(),
        "linux PIT prefer until DRIVER_OK"
    );

    mmio_write(0x14, 1, 0);
    assert_eq!(mmio_read(0x14, 1), 0, "vp_reset status byte");
    assert_eq!(mmio_read(0x14, 4) & 0xff, 0, "vp_reset packed 32-bit");

    mmio_write(0x14, 1, u64::from(ACK));
    mmio_write(0x14, 1, u64::from(ACK | DRIVER));
    assert_eq!(mmio_read(0x14, 1), u64::from(ACK | DRIVER));

    mmio_write(0x00, 4, 0);
    let lo = mmio_read(0x04, 4);
    mmio_write(0x00, 4, 1);
    let hi = mmio_read(0x04, 4);
    let feat = lo | (hi << 32);
    assert_eq!(feat & VIRTIO_F_VERSION_1, VIRTIO_F_VERSION_1);
    mmio_write(0x08, 4, 0);
    mmio_write(0x0C, 4, lo);
    mmio_write(0x08, 4, 1);
    mmio_write(0x0C, 4, hi);
    mmio_write(0x14, 1, u64::from(ACK | DRIVER | FEATURES_OK));
    assert_eq!(
        mmio_read(0x14, 1) & u64::from(FEATURES_OK),
        u64::from(FEATURES_OK),
        "FEATURES_OK sticks"
    );

    mmio_write(0x16, 2, 0);
    let qsz = mmio_read(0x18, 2);
    assert!(qsz >= 1 && qsz <= 128);
    assert_eq!(mmio_read(0x18, 4) >> 16, 0xFFFF, "queue_msix packed");
    mmio_write(0x1A, 2, 0xFFFF);
    assert_eq!(mmio_read(0x1A, 2), 0xFFFF);
    mmio_write(0x20, 8, 0x1000);
    mmio_write(0x28, 8, 0x2000);
    mmio_write(0x30, 8, 0x3000);
    mmio_write(0x1C, 2, 1);
    assert_eq!(mmio_read(0x1C, 2), 1, "queue_enable");

    mmio_write(0x14, 1, u64::from(ACK | DRIVER | FEATURES_OK | DRIVER_OK));
    assert_eq!(
        mmio_read(0x14, 1),
        u64::from(ACK | DRIVER | FEATURES_OK | DRIVER_OK)
    );
    assert!(
        virtio_needs_pit_over_uart(),
        "ISO 00:03.0 still pending DRIVER_OK"
    );
    mmio_write_iso(0x14, 1, u64::from(ACK | DRIVER | FEATURES_OK | DRIVER_OK));
    assert!(
        !virtio_needs_pit_over_uart(),
        "linux PIT prefer until DRIVER_OK"
    );
    assert_eq!(mmio_read(0x200, 8), 0, "host test has no install HPA");
    let iso_cap = mmio_read_iso(0x200, 8);
    assert!(iso_cap > 0, "ISO virtio capacity");
    assert_eq!(iso_cap, (extra / 512) as u64);

    reset();
    reset_cd();
}

#[test]
fn packed_common_cfg_write_rmw_bytes() {
    use crate::devices::ide_cdrom::{
        present as present_iso, reset as reset_cd, write_placeholder_iso, ISO_SECTOR,
        MOCK_EFI_ISO_BYTES,
    };
    reset();
    reset_cd();
    let extra = MOCK_EFI_ISO_BYTES + ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    assert!(present_iso(&iso, 9));
    assert!(present());
    mmio_write(0x00, 4, 0x0102_0304);
    mmio_write(0x00, 1, 0xAA);
    assert_eq!(
        mmio_read(0x00, 4),
        0x0102_03AA,
        "packed virtio common cfg write"
    );
    mmio_write(0x16, 2, 1);
    mmio_write(0x14, 1, 3);
    assert_eq!(mmio_read(0x14, 1), 3);
    assert_eq!(
        mmio_read(0x16, 2),
        1,
        "byte status store keeps queue_select"
    );
    reset();
    reset_cd();
}

#[test]
fn blk_sector_rw_roundtrip_and_queue_out() {
    let mut disk = vec![0u8; 4096];
    let mut buf = [0xABu8; 512];
    assert_eq!(
        blk_sector_rw(&mut disk, VIRTIO_BLK_T_OUT, 0, &mut buf),
        VIRTIO_BLK_S_OK
    );
    let mut back = [0u8; 512];
    assert_eq!(
        blk_sector_rw(&mut disk, VIRTIO_BLK_T_IN, 0, &mut back),
        VIRTIO_BLK_S_OK
    );
    assert_eq!(back, buf);
    assert_eq!(
        blk_sector_rw(&mut disk, VIRTIO_BLK_T_FLUSH, 0, &mut buf),
        VIRTIO_BLK_S_OK
    );

    // Split virtqueue: header + data + status in a flat GPA image.
    let mut guest = vec![0u8; 4096];
    let qsize = 4u16;
    let desc = 0u64;
    let avail = 256u64;
    let used = 512u64;
    // desc0 header at GPA 0x300
    let hdr_gpa = 0x300u64;
    guest[hdr_gpa as usize..hdr_gpa as usize + 4].copy_from_slice(&VIRTIO_BLK_T_OUT.to_le_bytes());
    guest[hdr_gpa as usize + 8..hdr_gpa as usize + 16].copy_from_slice(&0u64.to_le_bytes());
    // desc1 data at 0x400
    let data_gpa = 0x400u64;
    guest[data_gpa as usize..data_gpa as usize + 512].fill(0x5A);
    // desc2 status at 0x700
    let st_gpa = 0x700u64;
    guest[st_gpa as usize] = 0xFF;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 0, hdr_gpa, 16, 1, 1);
    put_desc(&mut guest, 1, data_gpa, 512, 1, 2);
    put_desc(&mut guest, 2, st_gpa, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    let mut last = 0u16;
    let mut disk2 = vec![0u8; 4096];
    let n = process_blk_queue_in(&mut guest, &mut disk2, qsize, &mut last, desc, avail, used);
    assert_eq!(n, 512);
    assert_eq!(guest[st_gpa as usize], VIRTIO_BLK_S_OK);
    assert_eq!(disk2[0], 0x5A);
}

#[test]
fn p3a_virtio_async_qd_flush_and_reset() {
    reset();
    crate::mgmt::megaraid::perc_async_test_disarm();
    crate::mgmt::megaraid::perc_async_test_arm();
    let mut disk = vec![0u8; 8192];
    disk[0..512].fill(0x11);
    disk[512..1024].fill(0x22);
    crate::mgmt::megaraid::perc_async_test_set_backing(&mut disk);
    crate::mgmt::megaraid::perc_async_test_set_extent(
        crate::mgmt::megaraid::PERC_IMAGE_BYTES,
        disk.len() as u64,
    );
    set_test_perc_async(true);

    let mut guest = vec![0u8; 0x2000];
    let qsize = 8u16;
    let desc = 0u64;
    let avail = 0x400u64;
    let used = 0x600u64;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    // Request 0: IN sector 0 into 0x800, status 0xA00. Descriptors 0..2.
    guest[0x700..0x704].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
    guest[0x708..0x710].copy_from_slice(&0u64.to_le_bytes());
    put_desc(&mut guest, 0, 0x700, 16, 1, 1);
    put_desc(&mut guest, 1, 0x800, 512, 1 | 2, 2);
    put_desc(&mut guest, 2, 0xA00, 1, 2, 0);
    guest[0xA00] = 0xFF;
    // Request 1: IN sector 1 into 0x900, status 0xA01. Descriptors 3..5.
    guest[0x720..0x724].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
    guest[0x728..0x730].copy_from_slice(&1u64.to_le_bytes());
    put_desc(&mut guest, 3, 0x720, 16, 1, 4);
    put_desc(&mut guest, 4, 0x900, 512, 1 | 2, 5);
    put_desc(&mut guest, 5, 0xA01, 1, 2, 0);
    guest[0xA01] = 0xFF;
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&2u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    guest[avail as usize + 6..avail as usize + 8].copy_from_slice(&3u16.to_le_bytes());
    let mut last = 0u16;
    let mut ram = vec![0u8; 8192];
    let n = process_blk_queue_in(&mut guest, &mut ram, qsize, &mut last, desc, avail, used);
    assert_eq!(n, 0);
    assert_eq!(last, 2);
    assert_eq!(guest[0xA00], 0xFF);
    assert_eq!(
        u16::from_le_bytes(guest[used as usize + 2..used as usize + 4].try_into().unwrap()),
        0
    );

    crate::mgmt::megaraid::perc_async_test_complete(1, true);
    let base = guest.as_mut_ptr() as u64;
    let len = guest.len() as u64;
    let translate = |gpa: u64| {
        if gpa < len {
            Some(base + gpa)
        } else {
            None
        }
    };
    assert!(has_completed_inflight(crate::guest::slot::current()));
    assert!(poll_completions(&translate));
    assert_eq!(guest[0xA01], VIRTIO_BLK_S_OK);
    assert_eq!(&guest[0x900..0x900 + 4], &[0x22; 4]);
    crate::mgmt::megaraid::perc_async_test_complete(0, true);
    assert!(poll_completions(&translate));
    assert_eq!(guest[0xA00], VIRTIO_BLK_S_OK);
    assert_eq!(&guest[0x800..0x800 + 4], &[0x11; 4]);
    assert_eq!(
        u16::from_le_bytes(guest[used as usize + 2..used as usize + 4].try_into().unwrap()),
        2
    );

    // Flush waits until the in-flight write has completed.
    guest[0xB00..0xB04].copy_from_slice(&VIRTIO_BLK_T_OUT.to_le_bytes());
    guest[0xB08..0xB10].copy_from_slice(&2u64.to_le_bytes());
    guest[0xC00..0xC00 + 512].fill(0x33);
    put_desc(&mut guest, 0, 0xB00, 16, 1, 1);
    put_desc(&mut guest, 1, 0xC00, 512, 1, 2);
    put_desc(&mut guest, 2, 0xA02, 1, 2, 0);
    guest[0xA02] = 0xFF;
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&3u16.to_le_bytes());
    guest[avail as usize + 8..avail as usize + 10].copy_from_slice(&0u16.to_le_bytes());
    let n = process_blk_queue_in(&mut guest, &mut ram, qsize, &mut last, desc, avail, used);
    assert_eq!(n, 0);
    crate::mgmt::megaraid::perc_async_test_complete(0, true);
    guest[0xB20..0xB24].copy_from_slice(&VIRTIO_BLK_T_FLUSH.to_le_bytes());
    put_desc(&mut guest, 3, 0xB20, 16, 1, 4);
    put_desc(&mut guest, 4, 0xA03, 1, 2, 0);
    guest[0xA03] = 0xFF;
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&4u16.to_le_bytes());
    guest[avail as usize + 10..avail as usize + 12].copy_from_slice(&3u16.to_le_bytes());
    let _ = process_blk_queue_in(&mut guest, &mut ram, qsize, &mut last, desc, avail, used);
    assert_eq!(disk[1024], 0x33);
    assert_eq!(guest[0xA03], VIRTIO_BLK_S_OK);

    // Reset drops a later completion without touching the read buffer.
    guest[0x800..0x804].fill(0x44);
    guest[0x700..0x704].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
    put_desc(&mut guest, 0, 0x700, 16, 1, 1);
    put_desc(&mut guest, 1, 0x800, 512, 1 | 2, 2);
    put_desc(&mut guest, 2, 0xA00, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&5u16.to_le_bytes());
    guest[avail as usize + 12..avail as usize + 14].copy_from_slice(&0u16.to_le_bytes());
    let _ = process_blk_queue_in(&mut guest, &mut ram, qsize, &mut last, desc, avail, used);
    reset();
    crate::mgmt::megaraid::perc_async_test_complete(0, true);
    let base = guest.as_mut_ptr() as u64;
    let translate = |gpa: u64| {
        if gpa < guest.len() as u64 {
            Some(base + gpa)
        } else {
            None
        }
    };
    let _ = poll_completions(&translate);
    assert_eq!(&guest[0x800..0x804], &[0x44; 4]);
    crate::mgmt::megaraid::perc_async_reap_orphans();

    set_test_perc_async(false);
    crate::mgmt::megaraid::perc_async_test_disarm();
    reset();
}

#[test]
fn p3a_mixed_async_write_flush_then_sync_used_idx() {
    reset();
    crate::mgmt::megaraid::perc_async_test_disarm();
    crate::mgmt::megaraid::perc_async_test_arm();
    crate::mgmt::megaraid::perc_async_test_auto_complete(true);
    let mut disk = vec![0u8; 8192];
    crate::mgmt::megaraid::perc_async_test_set_backing(&mut disk);
    crate::mgmt::megaraid::perc_async_test_set_extent(
        crate::mgmt::megaraid::PERC_IMAGE_BYTES,
        disk.len() as u64,
    );
    set_test_perc_async(true);

    let mut guest = vec![0u8; 0x2000];
    let qsize = 8u16;
    let desc = 0u64;
    let avail = 0x400u64;
    let used = 0x600u64;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    // Async OUT sector 1.
    guest[0x700..0x704].copy_from_slice(&VIRTIO_BLK_T_OUT.to_le_bytes());
    guest[0x708..0x710].copy_from_slice(&1u64.to_le_bytes());
    guest[0x800..0x800 + 512].fill(0x5A);
    put_desc(&mut guest, 0, 0x700, 16, 1, 1);
    put_desc(&mut guest, 1, 0x800, 512, 1, 2);
    put_desc(&mut guest, 2, 0xA00, 1, 2, 0);
    guest[0xA00] = 0xFF;
    // Flush, then a synchronous GET_ID.
    guest[0x720..0x724].copy_from_slice(&VIRTIO_BLK_T_FLUSH.to_le_bytes());
    put_desc(&mut guest, 3, 0x720, 16, 1, 4);
    put_desc(&mut guest, 4, 0xA01, 1, 2, 0);
    guest[0xA01] = 0xFF;
    guest[0x740..0x744].copy_from_slice(&super::VIRTIO_BLK_T_GET_ID.to_le_bytes());
    put_desc(&mut guest, 5, 0x740, 16, 1, 6);
    put_desc(&mut guest, 6, 0x900, 20, 1 | 2, 7);
    put_desc(&mut guest, 7, 0xA02, 1, 2, 0);
    guest[0xA02] = 0xFF;
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&3u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    guest[avail as usize + 6..avail as usize + 8].copy_from_slice(&3u16.to_le_bytes());
    guest[avail as usize + 8..avail as usize + 10].copy_from_slice(&5u16.to_le_bytes());

    let before = disk_bytes_written();
    let mut last = 0u16;
    let mut ram = vec![0u8; 8192];
    let _ = process_blk_queue_in(&mut guest, &mut ram, qsize, &mut last, desc, avail, used);
    assert_eq!(last, 3);
    assert_eq!(guest[0xA00], VIRTIO_BLK_S_OK);
    assert_eq!(guest[0xA01], VIRTIO_BLK_S_OK);
    assert_eq!(guest[0xA02], VIRTIO_BLK_S_OK);
    assert_eq!(disk[512], 0x5A);
    assert_eq!(
        u16::from_le_bytes(guest[used as usize + 2..used as usize + 4].try_into().unwrap()),
        3
    );
    let head0 = u32::from_le_bytes(guest[used as usize + 4..used as usize + 8].try_into().unwrap());
    let head1 = u32::from_le_bytes(guest[used as usize + 12..used as usize + 16].try_into().unwrap());
    let head2 = u32::from_le_bytes(guest[used as usize + 20..used as usize + 24].try_into().unwrap());
    assert_eq!(head0, 0);
    assert_eq!(head1, 3);
    assert_eq!(head2, 5);
    assert_eq!(disk_bytes_written(), before + 512);

    set_test_perc_async(false);
    crate::mgmt::megaraid::perc_async_test_disarm();
    reset();
}

#[test]
fn p3a_virtio_inflight_cap_and_bad_direction() {
    reset();
    crate::mgmt::megaraid::perc_async_test_disarm();
    crate::mgmt::megaraid::perc_async_test_arm();
    let mut disk = vec![0x22u8; 32 * 512];
    crate::mgmt::megaraid::perc_async_test_set_backing(&mut disk);
    crate::mgmt::megaraid::perc_async_test_set_extent(
        crate::mgmt::megaraid::PERC_IMAGE_BYTES,
        disk.len() as u64,
    );
    set_test_perc_async(true);

    let mut guest = vec![0u8; 0x8000];
    let qsize = 64u16;
    let desc = 0u64;
    let avail = 0x800u64;
    let used = 0xA00u64;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    for i in 0..17u16 {
        let d = i * 3;
        let hdr = 0x1000 + u64::from(i) * 16;
        let data = 0x2000 + u64::from(i) * 512;
        let st = 0x5000 + u64::from(i);
        guest[hdr as usize..hdr as usize + 4].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
        guest[hdr as usize + 8..hdr as usize + 16].copy_from_slice(&u64::from(i).to_le_bytes());
        put_desc(&mut guest, d, hdr, 16, 1, d + 1);
        put_desc(&mut guest, d + 1, data, 512, 1 | 2, d + 2);
        put_desc(&mut guest, d + 2, st, 1, 2, 0);
        guest[st as usize] = 0xFF;
        let slot = avail as usize + 4 + (i as usize) * 2;
        guest[slot..slot + 2].copy_from_slice(&d.to_le_bytes());
    }
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&17u16.to_le_bytes());
    let mut last = 0u16;
    let mut ram = vec![0u8; 32 * 512];
    let _ = process_blk_queue_in(&mut guest, &mut ram, qsize, &mut last, desc, avail, used);
    assert_eq!(crate::mgmt::megaraid::perc_async_test_port_c0_writes(), 16);
    assert_eq!(crate::mgmt::megaraid::perc_async_test_orphan_count(), 0);

    for slot in 0..16u8 {
        crate::mgmt::megaraid::perc_async_test_complete(slot, true);
    }
    let base = guest.as_mut_ptr() as u64;
    let glen = guest.len() as u64;
    let translate = |gpa: u64| {
        if gpa < glen {
            Some(base + gpa)
        } else {
            None
        }
    };
    let _ = poll_completions(&translate);

    // IN with a read-only data descriptor must not post and must not write the buffer.
    reset();
    crate::mgmt::megaraid::perc_async_test_arm();
    crate::mgmt::megaraid::perc_async_test_set_backing(&mut disk);
    crate::mgmt::megaraid::perc_async_test_set_extent(
        crate::mgmt::megaraid::PERC_IMAGE_BYTES,
        disk.len() as u64,
    );
    set_test_perc_async(true);
    let c0 = crate::mgmt::megaraid::perc_async_test_port_c0_writes();
    guest[0x1000..0x1004].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
    guest[0x1008..0x1010].copy_from_slice(&0u64.to_le_bytes());
    guest[0x2000..0x2004].fill(0x44);
    put_desc(&mut guest, 0, 0x1000, 16, 1, 1);
    put_desc(&mut guest, 1, 0x2000, 512, 1, 2);
    put_desc(&mut guest, 2, 0x5000, 1, 2, 0);
    guest[0x5000] = 0xFF;
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    last = 0;
    let _ = process_blk_queue_in(&mut guest, &mut ram, qsize, &mut last, desc, avail, used);
    assert_eq!(crate::mgmt::megaraid::perc_async_test_port_c0_writes(), c0);
    assert_eq!(guest[0x5000], VIRTIO_BLK_S_IOERR);
    assert_eq!(&guest[0x2000..0x2004], &[0x44; 4]);

    set_test_perc_async(false);
    crate::mgmt::megaraid::perc_async_test_disarm();
    reset();
}

#[test]
fn blk_queue_out_writes_full_8k() {
    let mut guest = vec![0u8; 0x3200];
    let qsize = 4u16;
    let desc = 0u64;
    let avail = 256u64;
    let used = 512u64;
    let hdr_gpa = 0x300u64;
    guest[hdr_gpa as usize..hdr_gpa as usize + 4].copy_from_slice(&VIRTIO_BLK_T_OUT.to_le_bytes());
    guest[hdr_gpa as usize + 8..hdr_gpa as usize + 16].copy_from_slice(&0u64.to_le_bytes());
    let data_gpa = 0x1000u64;
    guest[data_gpa as usize..data_gpa as usize + 8192].fill(0x3C);
    let st_gpa = 0x3100u64;
    guest[st_gpa as usize] = 0xFF;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 0, hdr_gpa, 16, 1, 1);
    put_desc(&mut guest, 1, data_gpa, 8192, 1, 2);
    put_desc(&mut guest, 2, st_gpa, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    let mut last = 0u16;
    let mut disk = vec![0u8; 16384];
    let n = process_blk_queue_in(&mut guest, &mut disk, qsize, &mut last, desc, avail, used);
    assert_eq!(n, 8192, "installer OUT must not truncate at 4KiB");
    assert_eq!(guest[st_gpa as usize], VIRTIO_BLK_S_OK);
    assert_eq!(disk[0], 0x3C);
    assert_eq!(disk[8191], 0x3C);
}

#[test]
fn blk_queue_out_writes_one_64k_chunk() {
    assert_eq!(VIRTIO_XFER_CHUNK, 64 * 1024);
    let data_gpa = 0x1000u64;
    let st_gpa = data_gpa + VIRTIO_XFER_CHUNK as u64;
    let mut guest = vec![0u8; st_gpa as usize + 16];
    let qsize = 4u16;
    let desc = 0u64;
    let avail = 256u64;
    let used = 512u64;
    let hdr_gpa = 0x300u64;
    guest[hdr_gpa as usize..hdr_gpa as usize + 4].copy_from_slice(&VIRTIO_BLK_T_OUT.to_le_bytes());
    guest[hdr_gpa as usize + 8..hdr_gpa as usize + 16].copy_from_slice(&0u64.to_le_bytes());
    guest[data_gpa as usize..data_gpa as usize + VIRTIO_XFER_CHUNK].fill(0xA5);
    guest[st_gpa as usize] = 0xFF;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 0, hdr_gpa, 16, 1, 1);
    put_desc(&mut guest, 1, data_gpa, VIRTIO_XFER_CHUNK as u32, 1, 2);
    put_desc(&mut guest, 2, st_gpa, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    let mut last = 0u16;
    let mut disk = vec![0u8; VIRTIO_XFER_CHUNK];
    let n = process_blk_queue_in(&mut guest, &mut disk, qsize, &mut last, desc, avail, used);
    assert_eq!(n, VIRTIO_XFER_CHUNK as u32);
    assert_eq!(guest[st_gpa as usize], VIRTIO_BLK_S_OK);
    assert!(disk.iter().all(|b| *b == 0xA5));
}

#[test]
fn blk_queue_flush_completes_zero_bytes() {
    let mut guest = vec![0u8; 4096];
    let qsize = 4u16;
    let desc = 0u64;
    let avail = 256u64;
    let used = 512u64;
    let hdr_gpa = 0x300u64;
    guest[hdr_gpa as usize..hdr_gpa as usize + 4]
        .copy_from_slice(&VIRTIO_BLK_T_FLUSH.to_le_bytes());
    let st_gpa = 0x700u64;
    guest[st_gpa as usize] = 0xFF;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 0, hdr_gpa, 16, 1, 1);
    put_desc(&mut guest, 1, st_gpa, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    let mut last = 0u16;
    let mut disk = vec![0u8; 4096];
    let n = process_blk_queue_in(&mut guest, &mut disk, qsize, &mut last, desc, avail, used);
    assert_eq!(n, 0, "FLUSH has no data bytes");
    assert_eq!(last, 1, "virtio drain FLUSH still advances used idx");
    assert_eq!(guest[st_gpa as usize], VIRTIO_BLK_S_OK);
    assert_eq!(flush_status(true, false), VIRTIO_BLK_S_OK);
    assert_eq!(flush_status(false, true), VIRTIO_BLK_S_OK);
    assert_eq!(flush_status(false, false), VIRTIO_BLK_S_IOERR);
}

#[test]
fn blk_queue_flush_ioerr_does_not_report_ok() {
    let mut guest = vec![0u8; 4096];
    let qsize = 8u16;
    let desc = 0u64;
    let avail = 256u64;
    let used = 512u64;
    let hdr_gpa = 0x300u64;
    guest[hdr_gpa as usize..hdr_gpa as usize + 4].copy_from_slice(&VIRTIO_BLK_T_OUT.to_le_bytes());
    let data_gpa = 0x400u64;
    guest[data_gpa as usize..data_gpa as usize + 512].fill(0x5A);
    let st_out = 0x700u64;
    guest[st_out as usize] = 0xFF;
    let flush_gpa = 0x310u64;
    guest[flush_gpa as usize..flush_gpa as usize + 4]
        .copy_from_slice(&VIRTIO_BLK_T_FLUSH.to_le_bytes());
    let st_flush = 0x710u64;
    guest[st_flush as usize] = 0xFF;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 0, hdr_gpa, 16, 1, 1);
    put_desc(&mut guest, 1, data_gpa, 512, 1, 2);
    put_desc(&mut guest, 2, st_out, 1, 2, 0);
    put_desc(&mut guest, 3, flush_gpa, 16, 1, 4);
    put_desc(&mut guest, 4, st_flush, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&2u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    guest[avail as usize + 6..avail as usize + 8].copy_from_slice(&3u16.to_le_bytes());
    let mut last = 0u16;
    let mut disk = vec![0u8; 4096];
    force_flush_fail_for_test(true);
    let n = process_blk_queue_in(&mut guest, &mut disk, qsize, &mut last, desc, avail, used);
    force_flush_fail_for_test(false);
    assert_eq!(n, 512);
    assert_eq!(disk[0], 0x5A);
    assert_eq!(guest[st_out as usize], VIRTIO_BLK_S_OK);
    assert_eq!(guest[st_flush as usize], VIRTIO_BLK_S_IOERR);
    assert_eq!(last, 2);
}

#[test]
fn blk_queue_out_writes_split_data_descriptors() {
    let mut guest = vec![0u8; 4096];
    let qsize = 8u16;
    let desc = 0u64;
    let avail = 256u64;
    let used = 512u64;
    let hdr_gpa = 0x300u64;
    guest[hdr_gpa as usize..hdr_gpa as usize + 4].copy_from_slice(&VIRTIO_BLK_T_OUT.to_le_bytes());
    guest[hdr_gpa as usize + 8..hdr_gpa as usize + 16].copy_from_slice(&0u64.to_le_bytes());
    let d0 = 0x400u64;
    let d1 = 0x600u64;
    guest[d0 as usize..d0 as usize + 512].fill(0x5A);
    guest[d1 as usize..d1 as usize + 512].fill(0xA5);
    let st_gpa = 0x800u64;
    guest[st_gpa as usize] = 0xFF;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 0, hdr_gpa, 16, 1, 1);
    put_desc(&mut guest, 1, d0, 512, 1, 2);
    put_desc(&mut guest, 2, d1, 512, 1, 3);
    put_desc(&mut guest, 3, st_gpa, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    let mut last = 0u16;
    let mut disk = vec![0u8; 4096];
    let n = process_blk_queue_in(&mut guest, &mut disk, qsize, &mut last, desc, avail, used);
    assert_eq!(
        n, 1024,
        "installer OUT must not drop later bio_vec descriptors"
    );
    assert_eq!(guest[st_gpa as usize], VIRTIO_BLK_S_OK);
    assert_eq!(disk[0], 0x5A);
    assert_eq!(disk[511], 0x5A);
    assert_eq!(disk[512], 0xA5);
    assert_eq!(disk[1023], 0xA5);
}

#[test]
fn blk_queue_in_twenty_data_segs() {
    // virtio chain all segs. Iron `6cfabee` / `34218742196`: apk `n=1345`
    // after mount; DATA_SEGS=16 dropped the 17th bio_vec with status OK.
    const NSEG: usize = 20;
    const PAGE: usize = 512;
    let mut guest = vec![0u8; 0x8000];
    let qsize = 32u16;
    let desc = 0u64;
    let avail = 0x400u64;
    let used = 0x500u64;
    let hdr_gpa = 0x600u64;
    guest[hdr_gpa as usize..hdr_gpa as usize + 4].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
    guest[hdr_gpa as usize + 8..hdr_gpa as usize + 16].copy_from_slice(&0u64.to_le_bytes());
    let data0 = 0x1000u64;
    let st_gpa = 0x4000u64;
    guest[st_gpa as usize] = 0xFF;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 0, hdr_gpa, 16, 1, 1);
    for i in 0..NSEG {
        let next = (i as u16) + 2;
        put_desc(
            &mut guest,
            1 + i as u16,
            data0 + (i * PAGE) as u64,
            PAGE as u32,
            3,
            next,
        );
    }
    put_desc(&mut guest, 1 + NSEG as u16, st_gpa, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    let mut disk = vec![0u8; NSEG * PAGE];
    for (i, b) in disk.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    let mut last = 0u16;
    let n = process_iso_queue_in(&mut guest, &mut disk, qsize, &mut last, desc, avail, used);
    assert_eq!(n, (NSEG * PAGE) as u32, "virtio chain all segs");
    assert_eq!(guest[st_gpa as usize], VIRTIO_BLK_S_OK);
    let last_page = data0 as usize + (NSEG - 1) * PAGE;
    assert_eq!(
        guest[last_page],
        disk[(NSEG - 1) * PAGE],
        "17th+ bio_vec must copy (DATA_SEGS was 16)"
    );
    assert_eq!(guest[last_page + PAGE - 1], disk[NSEG * PAGE - 1]);
}

#[test]
fn blk_queue_used_write_fail_retries() {
    // virtio used idx. Iron `e717fb4` / `34220740109`: apk `n=1345`.
    let mut guest = vec![0u8; 4096];
    let qsize = 8u16;
    let desc = 0u64;
    let avail = 256u64;
    let used = 512u64;
    let hdr_gpa = 0x300u64;
    guest[hdr_gpa as usize..hdr_gpa as usize + 4]
        .copy_from_slice(&VIRTIO_BLK_T_FLUSH.to_le_bytes());
    let st_gpa = 0x700u64;
    guest[st_gpa as usize] = 0xFF;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 0, hdr_gpa, 16, 1, 1);
    put_desc(&mut guest, 1, st_gpa, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    let base = guest.as_ptr() as u64;
    let glen = guest.len() as u64;
    let translate = |gpa: u64| {
        if gpa >= used && gpa < used + 16 {
            None
        } else if gpa < glen {
            Some(base + gpa)
        } else {
            None
        }
    };
    let mut last = 0u16;
    let mut used_idx = 0u16;
    let mut disk = vec![0u8; 4096];
    let (_n, nreq, _avail) = super::process_blk_queue_for_test(
        qsize,
        &mut last,
        &mut used_idx,
        desc,
        avail,
        used,
        &mut disk,
        &translate,
        false,
        &mut super::LastReq::default(),
    );
    assert_eq!(last, 0, "virtio used idx");
    assert_eq!(used_idx, 0, "virtio used idx shadow");
    assert_eq!(nreq, 0);
}

#[test]
fn virtio_live_avail_idx_reads_driver_ring() {
    // virtio stall dump PIT. Iron `a580299` / `34227607779` n=1373.
    use crate::devices::ide_cdrom::{
        present as present_iso, reset as reset_cd, write_placeholder_iso, ISO_SECTOR,
        MOCK_EFI_ISO_BYTES,
    };
    reset();
    reset_cd();
    let extra = MOCK_EFI_ISO_BYTES + ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    assert!(present_iso(&iso, 9));
    assert!(present());
    assert!(super::queues_armed(), "virtio stall dump PIT");
    mmio_write(0x28, 8, 256);
    assert_eq!(mmio_read(0x28, 8), 256, "queue_driver GPA");
    let mut mem = vec![0u8; 4096];
    mem[258..260].copy_from_slice(&42u16.to_le_bytes());
    let base = mem.as_ptr() as u64;
    let live =
        super::virtio_live_avail_idx(
            false,
            |gpa| {
                if gpa < 4096 {
                    Some(base + gpa)
                } else {
                    None
                }
            },
        );
    assert_eq!(live, 42, "virtio stall dump PIT");
    reset();
    reset_cd();
}

#[test]
fn virtio_ring_live_reads_used_idx_and_last_status() {
    // virtio stall dump ring. Iron `09b5842` / `34302053558`: device-side
    // counters all matched at n=1373; this reads what Linux sees.
    let mut guest = vec![0u8; 4096];
    let qsize = 4u16;
    let (desc, avail, used) = (0u64, 256u64, 512u64);
    let hdr_gpa = 0x300u64;
    guest[hdr_gpa as usize..hdr_gpa as usize + 4].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
    guest[hdr_gpa as usize + 8..hdr_gpa as usize + 16].copy_from_slice(&7u64.to_le_bytes());
    let data_gpa = 0x800u64;
    let st_gpa = 0x700u64;
    guest[st_gpa as usize] = 0xFF;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 2, hdr_gpa, 16, 1, 3);
    put_desc(&mut guest, 3, data_gpa, 512, 3, 1);
    put_desc(&mut guest, 1, st_gpa, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&2u16.to_le_bytes());
    let base = guest.as_mut_ptr() as u64;
    let translate = |gpa: u64| if gpa < 4096 { Some(base + gpa) } else { None };
    let mut last = 0u16;
    let mut used_idx = 0u16;
    let mut disk = vec![0u8; 8192];
    let mut last_req = super::LastReq::default();
    let before = super::virtio_xlate_fail_count();
    let (_n, nreq, _avail) = super::process_blk_queue_for_test(
        qsize,
        &mut last,
        &mut used_idx,
        desc,
        avail,
        used,
        &mut disk,
        &translate,
        false,
        &mut last_req,
    );
    assert_eq!(nreq, 1);
    assert_eq!(super::virtio_xlate_fail_count(), before, "no GPA miss");
    assert_eq!(
        last_req,
        super::LastReq {
            head: 2,
            status_gpa: st_gpa,
            ty: VIRTIO_BLK_T_IN,
            sector: 7,
            any: true,
        },
        "virtio stall dump ring"
    );
    assert_eq!(guest[st_gpa as usize], VIRTIO_BLK_S_OK);
    let mem_used = u16::from_le_bytes([guest[used as usize + 2], guest[used as usize + 3]]);
    assert_eq!(mem_used, 1, "in-guest used.idx");
    let id = u32::from_le_bytes(
        guest[used as usize + 4..used as usize + 8]
            .try_into()
            .unwrap(),
    );
    let len = u32::from_le_bytes(
        guest[used as usize + 8..used as usize + 12]
            .try_into()
            .unwrap(),
    );
    assert_eq!((id, len), (2, 513));
    // A ring that does not translate is counted, not skipped silently.
    let mut last2 = 0u16;
    let none = |_gpa: u64| None;
    let (_n, nreq2, _a) = super::process_blk_queue_for_test(
        qsize,
        &mut last2,
        &mut used_idx,
        desc,
        avail,
        used,
        &mut disk,
        &none,
        false,
        &mut super::LastReq::default(),
    );
    assert_eq!(nreq2, 0);
    assert_eq!(
        super::virtio_xlate_fail_count(),
        before + 1,
        "virtio stall dump ring"
    );
    // Unarmed function: nothing to read, default snapshot.
    reset();
    let live = super::virtio_ring_live(true, |_gpa| None);
    assert_eq!(live.used_idx_mem, 0);
    assert_eq!(live.qsize, 128);
}

#[test]
fn virtio_stall_pulse_intx_latches_isr() {
    // virtio stall dump INTx. Iron `ba5bf8f` / `34290078274` n=1373.
    use crate::devices::ide_cdrom::{
        present as present_iso, reset as reset_cd, write_placeholder_iso, ISO_SECTOR,
        MOCK_EFI_ISO_BYTES,
    };
    reset();
    reset_cd();
    let extra = MOCK_EFI_ISO_BYTES + ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    assert!(present_iso(&iso, 9));
    assert!(present());
    super::virtio_stall_pulse_intx();
    assert_eq!(mmio_read(0x100, 1), 1, "virtio stall dump INTx");
    assert_eq!(mmio_read_iso(0x100, 1), 1, "virtio stall dump INTx");
    reset();
    reset_cd();
}

#[test]
fn blk_queue_get_id_ok() {
    // virtio GET_ID. Linux type 8 is not IOERR.
    let mut guest = vec![0u8; 4096];
    let qsize = 8u16;
    let desc = 0u64;
    let avail = 256u64;
    let used = 512u64;
    let hdr_gpa = 0x300u64;
    guest[hdr_gpa as usize..hdr_gpa as usize + 4]
        .copy_from_slice(&super::VIRTIO_BLK_T_GET_ID.to_le_bytes());
    let id_gpa = 0x400u64;
    guest[id_gpa as usize..id_gpa as usize + 20].fill(0xAA);
    let st_gpa = 0x700u64;
    guest[st_gpa as usize] = 0xFF;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 0, hdr_gpa, 16, 1, 1);
    put_desc(&mut guest, 1, id_gpa, 20, 3, 2);
    put_desc(&mut guest, 2, st_gpa, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    let mut last = 0u16;
    let mut disk = vec![0u8; 4096];
    let n = process_blk_queue_in(&mut guest, &mut disk, qsize, &mut last, desc, avail, used);
    assert_eq!(n, 0);
    assert_eq!(last, 1);
    assert_eq!(guest[st_gpa as usize], VIRTIO_BLK_S_OK, "virtio GET_ID");
    assert_eq!(&guest[id_gpa as usize..id_gpa as usize + 20], &[0u8; 20]);
}

#[test]
fn install_disk_partition_table_gpt_and_mbr() {
    use super::install_disk_has_partition_table;
    let mut z = vec![0u8; 4096];
    assert!(!install_disk_has_partition_table(&z));
    z[510] = 0x55;
    z[511] = 0xAA;
    z[0x1BE + 4] = 0x83;
    assert!(install_disk_has_partition_table(&z));
    let mut gpt = vec![0u8; 4096];
    gpt[512..520].copy_from_slice(b"EFI PART");
    assert!(install_disk_has_partition_table(&gpt));
    let mut esp = vec![0u8; 4096];
    esp[512..520].copy_from_slice(b"EFI PART");
    esp[1024..1040].copy_from_slice(&[
        0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9,
        0x3B,
    ]);
    assert!(install_disk_has_partition_table(&esp));
    reset();
    assert!(!super::take_iso_install_ok());
    assert_eq!(super::ISO_INSTALL_OK_MIN_OUT, 512);
    assert!(super::ISO_INSTALL_OK_MIN_OUT < 16 * 1024);
}

#[test]
fn each_guest_slot_keeps_the_size_of_its_own_spare_span() {
    use crate::guest::slot;
    const WINDOW: u64 = 8 << 30;
    const TAIL: u64 = 10 << 30;
    slot::with_slot(0, || {
        reset();
        assert!(!super::perc_span_is(0, WINDOW));
        assert!(!super::bind_perc_span(0, 0, true), "empty span");
        assert!(!super::bind_perc_span(0, 513, true), "not whole sectors");
        assert!(super::bind_perc_span(0, WINDOW, true));
        assert!(super::perc_span_is(0, WINDOW));
        assert!(super::disk_attached_keep());
    });
    slot::with_slot(1, || {
        reset();
        assert!(!super::perc_span_is(0, WINDOW), "slot 1 has no disk yet");
        assert!(super::bind_perc_span(WINDOW, TAIL, false));
        assert_eq!(disk_bytes(), TAIL);
        assert!(!super::disk_attached_keep());
        assert!(!super::perc_span_is(0, TAIL), "same size, other offset");
    });
    slot::with_slot(0, || {
        assert_eq!(disk_bytes(), WINDOW, "slot 0 kept its own size");
        assert!(super::perc_span_is(0, WINDOW));
        reset();
        assert!(!super::perc_span_is(0, WINDOW));
    });
    slot::with_slot(1, reset);
}

#[test]
fn keep_attach_never_takes_iso_install_ok() {
    reset();
    let mut disk = vec![0u8; 4096];
    disk[512..520].copy_from_slice(b"EFI PART");
    let hpa = disk.as_mut_ptr() as u64;
    unsafe {
        assert!(super::attach_disk_keep(hpa, disk.len()));
    }
    assert!(super::disk_attached_keep());
    assert!(!super::take_iso_install_ok());
    reset();
    assert!(!super::disk_attached_keep());
}

#[test]
fn decode_mmio_mov_encodings() {
    let r32 = decode_mmio_insn(&[0x8B, 0x01], 2).unwrap();
    assert!(!r32.is_write && r32.size == 4 && r32.reg == 0 && r32.zero_ext);
    let w32 = decode_mmio_insn(&[0x89, 0x11], 2).unwrap();
    assert!(w32.is_write && w32.size == 4 && w32.reg == 2);
    let r16 = decode_mmio_insn(&[0x66, 0x8B, 0x01], 3).unwrap();
    assert!(!r16.is_write && r16.size == 2 && !r16.zero_ext);
    let w8 = decode_mmio_insn(&[0x88, 0x01], 2).unwrap();
    assert!(w8.is_write && w8.size == 1 && w8.reg == 0);
    let r64 = decode_mmio_insn(&[0x48, 0x8B, 0x01], 3).unwrap();
    assert!(!r64.is_write && r64.size == 8 && !r64.zero_ext);
    let imm = decode_mmio_insn(&[0xC7, 0x01, 0x78, 0x56, 0x34, 0x12], 6).unwrap();
    assert!(imm.is_write && imm.has_imm && imm.imm == 0x1234_5678);
    let r8 = decode_mmio_insn(&[0x44, 0x8B, 0x01], 3).unwrap();
    assert!(!r8.is_write && r8.reg == 8 && r8.zero_ext);
    let gs = decode_mmio_insn(&[0x65, 0x8B, 0x01], 3).unwrap();
    assert!(!gs.is_write && gs.reg == 0 && gs.size == 4);
    let zx = decode_mmio_insn(&[0x0F, 0xB6, 0x01], 3).unwrap();
    assert!(!zx.is_write && zx.size == 1 && zx.zero_ext && !zx.sign_ext && !zx.xchg);
    let sx = decode_mmio_insn(&[0x0F, 0xBE, 0x01], 3).unwrap();
    assert!(!sx.is_write && sx.size == 1 && sx.sign_ext && !sx.zero_ext);
    let xchg = decode_mmio_insn(&[0x87, 0x01], 2).unwrap();
    assert!(xchg.xchg && xchg.is_write && xchg.size == 4 && xchg.reg == 0);
    let moffs = decode_mmio_insn(&[0xA1, 0, 0, 0, 0, 0, 0, 0, 0], 9).unwrap();
    assert!(!moffs.is_write && moffs.reg == 0 && moffs.size == 4 && moffs.zero_ext);
    let ah = decode_mmio_insn(&[0x88, 0x21], 2).unwrap();
    assert!(ah.is_write && ah.size == 1 && ah.reg == 4 && !ah.rex);
    let spl = decode_mmio_insn(&[0x40, 0x88, 0x21], 3).unwrap();
    assert!(spl.rex && spl.reg == 4 && spl.size == 1);
    let andb = decode_mmio_insn(&[0x80, 0x21, 0x0F], 3).unwrap();
    assert!(andb.is_write && andb.has_imm && andb.alu == super::MMIO_ALU_AND);
    assert_eq!(andb.imm, 0x0F);
    assert_eq!(andb.size, 1);
    let orl = decode_mmio_insn(&[0x83, 0x09, 0x01], 3).unwrap();
    assert!(orl.alu == super::MMIO_ALU_OR && orl.size == 4 && orl.imm == 1);
    let orb = decode_mmio_insn(&[0x08, 0x01], 2).unwrap();
    assert!(orb.is_write && orb.alu == super::MMIO_ALU_OR && orb.size == 1 && !orb.has_imm);
    let addl = decode_mmio_insn(&[0x81, 0x01, 0x01, 0, 0, 0], 6).unwrap();
    assert!(addl.alu == super::MMIO_ALU_ADD && addl.has_imm && addl.imm == 1);
    let testb = decode_mmio_insn(&[0xF6, 0x00, 0x01], 3).unwrap();
    assert!(testb.test && testb.has_imm && testb.imm == 1 && !testb.is_write && !testb.cmp);
    let testr = decode_mmio_insn(&[0x84, 0x01], 2).unwrap();
    assert!(testr.test && testr.reg == 0 && testr.size == 1);
    let cmpb = decode_mmio_insn(&[0x80, 0x38, 0x00], 3).unwrap();
    assert!(cmpb.cmp && cmpb.has_imm && !cmpb.is_write && !cmpb.test && !cmpb.cmp_reg_left);
    let cmpr = decode_mmio_insn(&[0x3B, 0x01], 2).unwrap();
    assert!(cmpr.cmp && cmpr.cmp_reg_left && cmpr.size == 4 && !cmpr.is_write);
    let subl = decode_mmio_insn(&[0x83, 0x29, 0x01], 3).unwrap();
    assert!(subl.alu == super::MMIO_ALU_SUB && subl.is_write && subl.imm == 1);
    let add_rm = decode_mmio_insn(&[0x03, 0x01], 2).unwrap();
    assert!(
        add_rm.alu == super::MMIO_ALU_ADD
            && add_rm.alu_reg_left
            && !add_rm.is_write
            && add_rm.size == 4
            && add_rm.zero_ext
    );
    let sub_rm = decode_mmio_insn(&[0x2B, 0x01], 2).unwrap();
    assert!(sub_rm.alu == super::MMIO_ALU_SUB && sub_rm.alu_reg_left && !sub_rm.is_write);
    let and_rm = decode_mmio_insn(&[0x23, 0x01], 2).unwrap();
    assert!(and_rm.alu == super::MMIO_ALU_AND && and_rm.alu_reg_left);
    let incb = decode_mmio_insn(&[0xFE, 0x00], 2).unwrap();
    assert!(incb.alu == super::MMIO_ALU_ADD && incb.is_write && incb.has_imm && incb.imm == 1);
    let decl = decode_mmio_insn(&[0xFF, 0x08], 2).unwrap();
    assert!(decl.alu == super::MMIO_ALU_SUB && decl.is_write && decl.imm == 1 && decl.size == 4);
    let notb = decode_mmio_insn(&[0xF6, 0x10], 2).unwrap();
    assert!(notb.alu == super::MMIO_ALU_NOT && notb.is_write && !notb.has_imm);
    let negl = decode_mmio_insn(&[0xF7, 0x18], 2).unwrap();
    assert!(negl.alu == super::MMIO_ALU_NEG && negl.is_write && negl.size == 4);
    let btimm = decode_mmio_insn(&[0x0F, 0xBA, 0x20, 0x05], 4).unwrap();
    assert!(btimm.bt == super::MMIO_BT && btimm.has_imm && btimm.imm == 5 && !btimm.is_write);
    let btsr = decode_mmio_insn(&[0x0F, 0xAB, 0x01], 3).unwrap();
    assert!(btsr.bt == super::MMIO_BTS && btsr.is_write && btsr.reg == 0 && !btsr.has_imm);
    let (new, was) = super::mmio_bt_apply(0x10, 4, 4, super::MMIO_BTS);
    assert!(was && new == 0x10);
    let (new2, was2) = super::mmio_bt_apply(0, 0, 4, super::MMIO_BTS);
    assert!(!was2 && new2 == 1);
    assert_eq!(super::mmio_bt_rflags(2, true) & 1, 1);
    assert_eq!(super::mmio_bt_rflags(3, false) & 1, 0);
    let cx = decode_mmio_insn(&[0x0F, 0xB1, 0x01], 3).unwrap();
    assert!(cx.atomic == super::MMIO_CMPXCHG && cx.is_write && cx.reg == 0 && cx.size == 4);
    let xa = decode_mmio_insn(&[0x0F, 0xC1, 0x01], 3).unwrap();
    assert!(xa.atomic == super::MMIO_XADD && xa.is_write && xa.zero_ext);
    let c8 = decode_mmio_insn(&[0x0F, 0xC7, 0x09], 3).unwrap();
    assert!(c8.atomic == super::MMIO_CMPXCHG8B && c8.is_write && c8.size == 8 && c8.reg == 0);
    let c8l = decode_mmio_insn(&[0xF0, 0x0F, 0xC7, 0x09], 4).unwrap();
    assert!(c8l.atomic == super::MMIO_CMPXCHG8B && c8l.size == 8);
    assert!(decode_mmio_insn(&[0x48, 0x0F, 0xC7, 0x09], 4).is_none());
    assert!(decode_mmio_insn(&[0x0F, 0xC7, 0x31], 3).is_none());
    assert!(decode_mmio_insn(&[0x0F, 0xC7, 0x28], 3).is_none());
    let (m, hit) = super::mmio_cmpxchg8b_apply(1, 1, 2);
    assert!(hit && m == 2);
    let (m2, hit2) = super::mmio_cmpxchg8b_apply(1, 0, 2);
    assert!(!hit2 && m2 == 1);
    let adcl = decode_mmio_insn(&[0x11, 0x01], 2).unwrap();
    assert!(adcl.alu == super::MMIO_ALU_ADC && adcl.is_write && !adcl.alu_reg_left);
    let adc_rm = decode_mmio_insn(&[0x13, 0x01], 2).unwrap();
    assert!(adc_rm.alu == super::MMIO_ALU_ADC && adc_rm.alu_reg_left && !adc_rm.is_write);
    let sbbi = decode_mmio_insn(&[0x83, 0x19, 0x01], 3).unwrap();
    assert!(sbbi.alu == super::MMIO_ALU_SBB && sbbi.has_imm && sbbi.imm == 1);
    let adci = decode_mmio_insn(&[0x80, 0x10, 0x01], 3).unwrap();
    assert!(adci.alu == super::MMIO_ALU_ADC && adci.has_imm && adci.is_write);
    assert_eq!(
        super::mmio_alu_apply_cf(0xff, 0, super::MMIO_ALU_ADC, true) & 0xff,
        0
    );
    assert_eq!(super::mmio_adc_rflags(3, 0xff, 0, 1) & 1, 1);
    assert_eq!(
        super::mmio_alu_apply_cf(1, 1, super::MMIO_ALU_SBB, true) & 0xff,
        0xff
    );
    assert_eq!(super::mmio_sbb_rflags(3, 1, 1, 1) & 1, 1);
    assert_eq!(super::mmio_adc_rflags(2, 1, 1, 1) & 1, 0);
    let shl = decode_mmio_insn(&[0xC1, 0x21, 0x01], 3).unwrap();
    assert!(shl.alu == super::MMIO_ALU_SHL && shl.has_imm && shl.imm == 1 && shl.is_write);
    let shr1 = decode_mmio_insn(&[0xD0, 0x29], 2).unwrap();
    assert!(shr1.alu == super::MMIO_ALU_SHR && shr1.has_imm && shr1.imm == 1 && shr1.size == 1);
    let sarcl = decode_mmio_insn(&[0xD3, 0x39], 2).unwrap();
    assert!(sarcl.alu == super::MMIO_ALU_SAR && !sarcl.has_imm);
    assert_eq!(
        super::mmio_shift_apply(1, 1, super::MMIO_ALU_SHL, 1, false) & 0xff,
        2
    );
    assert_eq!(
        super::mmio_shift_apply(0x80, 1, super::MMIO_ALU_SAR, 1, false) & 0xff,
        0xc0
    );
    assert_eq!(
        super::mmio_shift_rflags(2, 0x80, 1, 0, super::MMIO_ALU_SHL, 1) & 1,
        1
    );
    assert_eq!(
        super::mmio_shift_apply(0, 1, super::MMIO_ALU_RCL, 1, true) & 0xff,
        1
    );
    let cmovz = decode_mmio_insn(&[0x0F, 0x44, 0x01], 3).unwrap();
    assert!(cmovz.cc == 5 && !cmovz.is_write && cmovz.reg == 0 && cmovz.size == 4);
    let setnz = decode_mmio_insn(&[0x0F, 0x95, 0x01], 3).unwrap();
    assert!(setnz.cc == 6 && setnz.is_write && setnz.size == 1);
    assert!(super::mmio_cc_taken(5, 1 << 6));
    assert!(!super::mmio_cc_taken(6, 1 << 6));
    assert!(super::mmio_cc_taken(6, 2));
    let pref = decode_mmio_insn(&[0x0F, 0x18, 0x00], 3).unwrap();
    assert!(pref.alu == super::MMIO_ALU_HINT && !pref.is_write);
    let clflush = decode_mmio_insn(&[0x0F, 0xAE, 0x38], 3).unwrap();
    assert!(clflush.alu == super::MMIO_ALU_HINT);
    assert!(decode_mmio_insn(&[0x0F, 0xAE, 0x10], 3).is_none());
    let bsf = decode_mmio_insn(&[0x0F, 0xBC, 0x01], 3).unwrap();
    assert!(bsf.alu == super::MMIO_ALU_BSF && bsf.alu_reg_left && !bsf.is_write && bsf.size == 4);
    let bsr = decode_mmio_insn(&[0x48, 0x0F, 0xBD, 0x01], 4).unwrap();
    assert!(bsr.alu == super::MMIO_ALU_BSR && bsr.size == 8);
    let (idx, z) = super::mmio_scan_apply(0x10, 4, false);
    assert!(!z && idx == 4);
    let (idx2, z2) = super::mmio_scan_apply(0, 4, false);
    assert!(z2 && idx2 == 0);
    let (idx3, z3) = super::mmio_scan_apply(0x80, 1, true);
    assert!(!z3 && idx3 == 7);
    assert_eq!(super::mmio_scan_rflags(2, true) & (1 << 6), 1 << 6);
    assert_eq!(super::mmio_scan_rflags(2 | (1 << 6), false) & (1 << 6), 0);
    assert!(super::mmio_alu_is_hint(super::MMIO_ALU_HINT));
    assert!(super::mmio_alu_is_scan(super::MMIO_ALU_BSF));
    let tz = decode_mmio_insn(&[0xF3, 0x0F, 0xBC, 0x01], 4).unwrap();
    assert!(tz.alu == super::MMIO_ALU_TZCNT && tz.alu_reg_left && !tz.is_write && tz.size == 4);
    let lz = decode_mmio_insn(&[0xF3, 0x0F, 0xBD, 0x01], 4).unwrap();
    assert!(lz.alu == super::MMIO_ALU_LZCNT && lz.size == 4);
    let pc = decode_mmio_insn(&[0xF3, 0x0F, 0xB8, 0x01], 4).unwrap();
    assert!(pc.alu == super::MMIO_ALU_POPCNT && pc.alu_reg_left && pc.size == 4);
    let pcq = decode_mmio_insn(&[0xF3, 0x48, 0x0F, 0xB8, 0x01], 5).unwrap();
    assert!(pcq.size == 8 && pcq.alu == super::MMIO_ALU_POPCNT);
    let push = decode_mmio_insn(&[0xFF, 0x30], 2).unwrap();
    assert!(!push.is_write && push.alu == super::MMIO_ALU_PUSH && push.size == 4);
    let pushq = decode_mmio_insn(&[0x48, 0xFF, 0x30], 3).unwrap();
    assert!(pushq.size == 8 && pushq.alu == super::MMIO_ALU_PUSH);
    let pushw = decode_mmio_insn(&[0x66, 0xFF, 0x30], 3).unwrap();
    assert!(pushw.size == 2 && pushw.alu == super::MMIO_ALU_PUSH);
    let pop = decode_mmio_insn(&[0x8F, 0x00], 2).unwrap();
    assert!(pop.is_write && pop.alu == super::MMIO_ALU_POP && pop.size == 4);
    let popq = decode_mmio_insn(&[0x48, 0x8F, 0x00], 3).unwrap();
    assert!(popq.size == 8 && popq.alu == super::MMIO_ALU_POP);
    let popw = decode_mmio_insn(&[0x66, 0x8F, 0x00], 3).unwrap();
    assert!(popw.size == 2 && popw.alu == super::MMIO_ALU_POP);
    assert!(decode_mmio_insn(&[0x8F, 0x08], 2).is_none());
    let call = decode_mmio_insn(&[0xFF, 0x10], 2).unwrap();
    assert!(!call.is_write && call.alu == super::MMIO_ALU_CALL && call.size == 4);
    let callq = decode_mmio_insn(&[0x48, 0xFF, 0x10], 3).unwrap();
    assert!(callq.size == 8 && callq.alu == super::MMIO_ALU_CALL);
    let callw = decode_mmio_insn(&[0x66, 0xFF, 0x10], 3).unwrap();
    assert!(callw.size == 2 && callw.alu == super::MMIO_ALU_CALL);
    let jmp = decode_mmio_insn(&[0xFF, 0x20], 2).unwrap();
    assert!(!jmp.is_write && jmp.alu == super::MMIO_ALU_JMP && jmp.size == 4);
    let jmpq = decode_mmio_insn(&[0x48, 0xFF, 0x20], 3).unwrap();
    assert!(jmpq.size == 8 && jmpq.alu == super::MMIO_ALU_JMP);
    assert!(decode_mmio_insn(&[0xFF, 0x18], 2).is_none());
    assert!(decode_mmio_insn(&[0xFF, 0x28], 2).is_none());
    assert!(decode_mmio_insn(&[0xFE, 0x30], 2).is_none());
    assert_eq!(super::mmio_stack_width(4, true), 8);
    assert_eq!(super::mmio_stack_width(2, true), 2);
    assert_eq!(super::mmio_stack_width(4, false), 4);
    assert_eq!(super::mmio_stack_width(2, false), 2);
    assert!(super::mmio_alu_is_push(super::MMIO_ALU_PUSH));
    assert!(super::mmio_alu_is_pop(super::MMIO_ALU_POP));
    assert!(super::mmio_alu_is_call(super::MMIO_ALU_CALL));
    assert!(super::mmio_alu_is_jmp(super::MMIO_ALU_JMP));
    assert!(!super::mmio_alu_is_shift(super::MMIO_ALU_PUSH));
    assert!(!super::mmio_alu_is_shift(super::MMIO_ALU_POP));
    assert!(!super::mmio_alu_is_shift(super::MMIO_ALU_CALL));
    assert!(!super::mmio_alu_is_call(super::MMIO_ALU_PUSH));
    assert!(!super::mmio_alu_is_jmp(super::MMIO_ALU_CALL));
    let movsb = decode_mmio_insn(&[0xA4], 1).unwrap();
    assert!(movsb.alu == super::MMIO_ALU_MOVS && movsb.size == 1 && !movsb.has_imm);
    let rep_movsb = decode_mmio_insn(&[0xF3, 0xA4], 2).unwrap();
    assert!(rep_movsb.has_imm && rep_movsb.alu == super::MMIO_ALU_MOVS && rep_movsb.size == 1);
    let movsd = decode_mmio_insn(&[0xA5], 1).unwrap();
    assert!(movsd.alu == super::MMIO_ALU_MOVS && movsd.size == 4);
    let movsq = decode_mmio_insn(&[0x48, 0xA5], 2).unwrap();
    assert!(movsq.size == 8 && movsq.alu == super::MMIO_ALU_MOVS);
    let movsw = decode_mmio_insn(&[0x66, 0xA5], 2).unwrap();
    assert!(movsw.size == 2 && movsw.alu == super::MMIO_ALU_MOVS);
    let stosb = decode_mmio_insn(&[0xAA], 1).unwrap();
    assert!(stosb.is_write && stosb.alu == super::MMIO_ALU_STOS && stosb.size == 1);
    let stosq = decode_mmio_insn(&[0x48, 0xAB], 2).unwrap();
    assert!(stosq.size == 8 && stosq.alu == super::MMIO_ALU_STOS);
    let lodsd = decode_mmio_insn(&[0xAD], 1).unwrap();
    assert!(!lodsd.is_write && lodsd.alu == super::MMIO_ALU_LODS && lodsd.size == 4);
    let lodsb = decode_mmio_insn(&[0xAC], 1).unwrap();
    assert!(lodsb.alu == super::MMIO_ALU_LODS && lodsb.size == 1);
    let cmpsb = decode_mmio_insn(&[0xA6], 1).unwrap();
    assert!(cmpsb.alu == super::MMIO_ALU_CMPS && !cmpsb.is_write && cmpsb.size == 1);
    let cmpsd = decode_mmio_insn(&[0xA7], 1).unwrap();
    assert!(cmpsd.alu == super::MMIO_ALU_CMPS && cmpsd.size == 4);
    let repe = decode_mmio_insn(&[0xF3, 0xA7], 2).unwrap();
    assert!(repe.has_imm && repe.imm == 0 && repe.alu == super::MMIO_ALU_CMPS);
    let scasb = decode_mmio_insn(&[0xAE], 1).unwrap();
    assert!(scasb.alu == super::MMIO_ALU_SCAS && !scasb.is_write && scasb.size == 1);
    let repne = decode_mmio_insn(&[0xF2, 0xAE], 2).unwrap();
    assert!(repne.has_imm && repne.imm == 1 && repne.alu == super::MMIO_ALU_SCAS);
    assert!(super::mmio_alu_is_cmps(super::MMIO_ALU_CMPS));
    assert!(super::mmio_alu_is_scas(super::MMIO_ALU_SCAS));
    assert!(super::mmio_alu_is_string(super::MMIO_ALU_CMPS));
    assert!(super::mmio_alu_is_string(super::MMIO_ALU_SCAS));
    assert!(super::mmio_alu_is_string(super::MMIO_ALU_MOVS));
    assert!(super::mmio_alu_is_stos(super::MMIO_ALU_STOS));
    assert!(super::mmio_alu_is_lods(super::MMIO_ALU_LODS));
    assert!(!super::mmio_alu_is_string(super::MMIO_ALU_PUSH));
    let movups = decode_mmio_insn(&[0x0F, 0x10, 0x01], 3).unwrap();
    assert!(
        movups.alu == super::MMIO_ALU_SSE
            && !movups.is_write
            && movups.size == 16
            && movups.reg == 0
    );
    let movups_st = decode_mmio_insn(&[0x0F, 0x11, 0x01], 3).unwrap();
    assert!(movups_st.is_write && movups_st.alu == super::MMIO_ALU_SSE && movups_st.size == 16);
    let movdqu = decode_mmio_insn(&[0xF3, 0x0F, 0x6F, 0x01], 4).unwrap();
    assert!(movdqu.alu == super::MMIO_ALU_SSE && !movdqu.is_write && movdqu.size == 16);
    let movdqa_st = decode_mmio_insn(&[0x66, 0x0F, 0x7F, 0x01], 4).unwrap();
    assert!(movdqa_st.is_write && movdqa_st.size == 16 && movdqa_st.alu == super::MMIO_ALU_SSE);
    let movaps = decode_mmio_insn(&[0x0F, 0x28, 0x01], 3).unwrap();
    assert!(movaps.alu == super::MMIO_ALU_SSE && movaps.size == 16 && !movaps.is_write);
    let movss = decode_mmio_insn(&[0xF3, 0x0F, 0x10, 0x01], 4).unwrap();
    assert!(movss.alu == super::MMIO_ALU_SSE && movss.size == 4 && !movss.is_write);
    let movsd = decode_mmio_insn(&[0xF2, 0x0F, 0x10, 0x01], 4).unwrap();
    assert!(movsd.alu == super::MMIO_ALU_SSE && movsd.size == 8);
    let xmm8 = decode_mmio_insn(&[0x44, 0x0F, 0x10, 0x01], 4).unwrap();
    assert!(xmm8.reg == 8 && xmm8.alu == super::MMIO_ALU_SSE);
    assert!(decode_mmio_insn(&[0x0F, 0x6F, 0x01], 3).is_none());
    assert_eq!(
        super::mmio_sse_from_mem(0x1111_2222_3333_4444, 4),
        0x3333_4444
    );
    assert_eq!(
        super::mmio_sse_from_mem(0xaaaa_bbbb_cccc_dddd_1111_2222_3333_4444, 8),
        0x1111_2222_3333_4444
    );
    assert!(super::mmio_alu_is_sse(super::MMIO_ALU_SSE));
    assert!(!super::mmio_alu_is_sse(super::MMIO_ALU_MOVS));
    assert!(!super::mmio_alu_is_string(super::MMIO_ALU_SSE));
    let shld_ok = decode_mmio_insn(&[0x0F, 0xA4, 0x01, 0x08], 4).unwrap();
    assert!(shld_ok.alu == super::MMIO_ALU_SHLD);
    assert!(decode_mmio_insn(&[0x0F, 0xB8, 0x01], 3).is_none());
    let (t0, z0) = super::mmio_tzcnt_apply(0, 4);
    assert!(z0 && t0 == 32);
    let (t1, z1) = super::mmio_tzcnt_apply(0x10, 4);
    assert!(!z1 && t1 == 4);
    let (l0, lz0) = super::mmio_lzcnt_apply(0, 4);
    assert!(lz0 && l0 == 32);
    let (l1, lz1) = super::mmio_lzcnt_apply(1, 4);
    assert!(!lz1 && l1 == 31);
    let (l2, lz2) = super::mmio_lzcnt_apply(0x8000_0000, 4);
    assert!(!lz2 && l2 == 0);
    assert_eq!(super::mmio_popcnt_apply(0xF0, 1), 4);
    assert_eq!(super::mmio_tzcnt_rflags(2, 32, true) & 1, 1);
    assert_eq!(super::mmio_tzcnt_rflags(2, 0, false) & (1 << 6), 1 << 6);
    assert_eq!(super::mmio_popcnt_rflags(2, true) & (1 << 6), 1 << 6);
    assert!(super::mmio_alu_is_count_zero(super::MMIO_ALU_TZCNT));
    assert!(super::mmio_alu_is_popcnt(super::MMIO_ALU_POPCNT));
    assert!(!super::mmio_alu_is_scan(super::MMIO_ALU_TZCNT));
    let imul = decode_mmio_insn(&[0x0F, 0xAF, 0x01], 3).unwrap();
    assert!(
        imul.alu == super::MMIO_ALU_IMUL && imul.alu_reg_left && !imul.has_imm && imul.size == 4
    );
    let imuli = decode_mmio_insn(&[0x6B, 0x01, 0x03], 3).unwrap();
    assert!(imuli.alu == super::MMIO_ALU_IMUL && imuli.has_imm && imuli.imm == 3);
    let (p, ov) = super::mmio_imul_apply(4, 5, 4);
    assert!(!ov && p == 20);
    let (p2, ov2) = super::mmio_imul_apply(0x7fff_ffff, 2, 4);
    assert!(ov2 && p2 == 0xffff_fffe);
    assert_eq!(super::mmio_imul_rflags(2, true) & 1, 1);
    assert!(super::mmio_alu_is_imul(super::MMIO_ALU_IMUL));
    let mulb = decode_mmio_insn(&[0xF6, 0x20], 2).unwrap();
    assert!(mulb.alu == super::MMIO_ALU_MUL && mulb.size == 1 && mulb.alu_reg_left);
    let imul1 = decode_mmio_insn(&[0xF7, 0x29], 2).unwrap();
    assert!(imul1.alu == super::MMIO_ALU_IMUL1 && imul1.size == 4);
    let (lo, hi, ov) = super::mmio_mul_pair_apply(2, 3, 4, false);
    assert!(!ov && lo == 6 && hi == 0);
    let (lo2, hi2, ov2) = super::mmio_mul_pair_apply(0x8000_0000, 2, 4, false);
    assert!(ov2 && lo2 == 0 && hi2 == 1);
    let (lo3, _, ov3) = super::mmio_mul_pair_apply(0x80, 2, 1, false);
    assert!(ov3 && lo3 == 0x100);
    assert!(super::mmio_alu_is_mul_pair(super::MMIO_ALU_MUL));
    let divb = decode_mmio_insn(&[0xF6, 0x30], 2).unwrap();
    assert!(divb.alu == super::MMIO_ALU_DIV && divb.size == 1 && divb.alu_reg_left);
    let idiv = decode_mmio_insn(&[0xF7, 0x39], 2).unwrap();
    assert!(idiv.alu == super::MMIO_ALU_IDIV && idiv.size == 4);
    let idivq = decode_mmio_insn(&[0x48, 0xF7, 0x31], 3).unwrap();
    assert!(idivq.alu == super::MMIO_ALU_DIV && idivq.size == 8);
    let (q, r) = super::mmio_div_apply(10, 0, 3, 4, false).unwrap();
    assert_eq!(q, 3);
    assert_eq!(r, 1);
    let (axb, _) = super::mmio_div_apply(0x000A, 0, 3, 1, false).unwrap();
    assert_eq!(axb, 0x0103);
    assert!(super::mmio_div_apply(10, 0, 0, 4, false).is_none());
    assert!(super::mmio_div_apply(0x100, 0, 1, 1, false).is_none());
    assert!(super::mmio_div_apply(0, 1, 1, 4, false).is_none());
    let (qs, rs) = super::mmio_div_apply(0xFFFF_FFFF, 0xFFFF_FFFF, 1, 4, true).unwrap();
    assert_eq!(qs as i32, -1);
    assert_eq!(rs, 0);
    assert!(super::mmio_div_apply(0x8000, 0, 0xFF, 1, true).is_none());
    assert_eq!(super::MMIO_DIV_DE_INTR_INFO, 0x8000_0300);
    assert!(super::mmio_alu_is_div_pair(super::MMIO_ALU_DIV));
    let shld = decode_mmio_insn(&[0x0F, 0xA4, 0x01, 0x08], 4).unwrap();
    assert!(
        shld.alu == super::MMIO_ALU_SHLD
            && shld.is_write
            && shld.has_imm
            && shld.imm == 8
            && shld.size == 4
            && shld.reg == 0
    );
    let shrdcl = decode_mmio_insn(&[0x0F, 0xAD, 0x01], 3).unwrap();
    assert!(
        shrdcl.alu == super::MMIO_ALU_SHRD
            && shrdcl.is_write
            && !shrdcl.has_imm
            && shrdcl.size == 4
    );
    let shldq = decode_mmio_insn(&[0x48, 0x0F, 0xA4, 0x01, 0x04], 5).unwrap();
    assert!(shldq.size == 8 && shldq.alu == super::MMIO_ALU_SHLD && shldq.imm == 4);
    let shldw = decode_mmio_insn(&[0x66, 0x0F, 0xAC, 0x01, 0x01], 5).unwrap();
    assert!(shldw.size == 2 && shldw.alu == super::MMIO_ALU_SHRD && shldw.has_imm);
    let shldr = decode_mmio_insn(&[0x44, 0x0F, 0xA4, 0x01, 0x04], 5).unwrap();
    assert!(shldr.reg == 8 && shldr.alu == super::MMIO_ALU_SHLD);
    assert_eq!(
        super::mmio_double_shift_apply(0x1234_5678, 0xABCD_EF00, 8, super::MMIO_ALU_SHLD, 4),
        0x3456_78AB
    );
    assert_eq!(
        super::mmio_double_shift_apply(0x1234_5678, 0xABCD_EF9A, 8, super::MMIO_ALU_SHRD, 4),
        0x9A12_3456
    );
    assert_eq!(
        super::mmio_double_shift_apply(0x11, 0x22, 0, super::MMIO_ALU_SHLD, 4),
        0x11
    );
    assert_eq!(
        super::mmio_double_shift_apply(0xABCD, 0x1234, 8, super::MMIO_ALU_SHLD, 2),
        0xCD12
    );
    assert_eq!(
        super::mmio_double_shift_apply(0xABCD, 0x1234, 16, super::MMIO_ALU_SHLD, 2),
        0x1234
    );
    assert_eq!(
        super::mmio_double_shift_rflags(2, 0x8000_0000, 0, 1, 0, super::MMIO_ALU_SHLD, 4) & 1,
        1
    );
    assert_eq!(
        super::mmio_double_shift_rflags(2, 1, 0, 1, 0, super::MMIO_ALU_SHRD, 4) & 1,
        1
    );
    let bt_a3 = decode_mmio_insn(&[0x0F, 0xA3, 0x01], 3).unwrap();
    assert!(bt_a3.bt == super::MMIO_BT && bt_a3.alu == 0);
    assert!(super::mmio_alu_is_double_shift(super::MMIO_ALU_SHLD));
    assert!(!super::mmio_alu_is_shift(super::MMIO_ALU_SHLD));
    let nt = decode_mmio_insn(&[0x0F, 0xC3, 0x01], 3).unwrap();
    assert!(nt.is_write && nt.size == 4 && nt.reg == 0 && nt.alu == 0);
    let ntq = decode_mmio_insn(&[0x48, 0x0F, 0xC3, 0x01], 4).unwrap();
    assert!(ntq.is_write && ntq.size == 8);
    let nt16 = decode_mmio_insn(&[0x66, 0x0F, 0xC3, 0x01], 4).unwrap();
    assert!(nt16.size == 4);
    assert!(super::mmio_eq(0x100, 0, 1));
    assert!(!super::mmio_eq(1, 0, 1));
    assert_eq!(super::mmio_alu_apply(5, 2, super::MMIO_ALU_SUB), 3);
    assert_eq!(
        super::mmio_alu_apply(0, 0, super::MMIO_ALU_NOT) & 0xff,
        0xff
    );
    assert_eq!(
        super::mmio_alu_apply(1, 0, super::MMIO_ALU_NEG) & 0xff,
        0xff
    );
    assert_eq!(super::mmio_test_rflags(2, 0, 1) & (1 << 6), 1 << 6);
    assert_eq!(super::mmio_test_rflags(2, 1, 1) & (1 << 6), 0);
    assert_eq!(super::mmio_cmp_rflags(2, 1, 2, 1) & 1, 1);
    assert_eq!(super::mmio_add_rflags(2, 0xff, 1, 1) & 1, 1);
    assert_eq!(
        super::mmio_alu_rflags(2, 1, 2, 3, super::MMIO_ALU_ADD, 1) & (1 << 6),
        0
    );
    assert_eq!(super::mmio_alu_apply(0xF0, 0x0F, super::MMIO_ALU_AND), 0x00);
    assert_eq!(super::mmio_alu_apply(1, 2, super::MMIO_ALU_ADD), 3);
    assert_eq!(mmio_insn_bytes_this_page(0x1000, 16), 16);
    assert_eq!(mmio_insn_bytes_this_page(0x1FFC, 16), 4);
}

#[test]
fn mmio_write_queue_desc_keeps_high_half_on_writeq() {
    use crate::devices::ide_cdrom::{
        present as present_iso, reset as reset_cd, write_placeholder_iso, ISO_SECTOR,
        MOCK_EFI_ISO_BYTES,
    };
    reset();
    reset_cd();
    let extra = MOCK_EFI_ISO_BYTES + ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    assert!(present_iso(&iso, 9));
    assert!(present());
    assert!(queues_armed());
    let gpa = 0x0000_0001_2345_6000u64;
    mmio_write(0x20, 8, gpa);
    assert_eq!(mmio_read(0x20, 8), gpa);
    mmio_write(0x20, 4, 0xABCD_0000);
    mmio_write(0x24, 4, 0x0000_0002);
    assert_eq!(mmio_read(0x20, 8), 0x0000_0002_ABCD_0000);
    reset();
    reset_cd();
}

#[test]
fn present_enumerates_virtio_and_cd_then_disk() {
    reset();
    ide_cdrom::reset();
    assert!(boot_order_cd_then_disk());
    assert!(!virtio_disk_evidence(false, true, true));
    assert!(!virtio_disk_evidence(true, false, true));
    assert!(!virtio_disk_evidence(true, true, false));
    assert!(present());
    pci_write_addr(pci_config_addr_slot0());
    let pei_id = pci_read_data(0xCFC, 4);
    assert!(pei_host_bridge_did());
    assert_eq!(pei_id as u16, HOST_BRIDGE_VENDOR);
    assert_eq!((pei_id >> 16) as u16, HOST_BRIDGE_DEVICE);
    // PEI DID probe: CF8=0x80000002 + inw(CFC) at 00:00.0 — i440FX HostBridgeDevId.
    pci_write_addr(0x8000_0002);
    assert_eq!(
        pci_read_data(0xCFC, 2) & 0xffff,
        u32::from(HOST_BRIDGE_DEVICE)
    );
    assert!(!pci_enumerated(), "PEI i440FX DID is not virtio enum");
    pci_write_addr(pci_config_addr());
    assert_eq!(
        pci_read_data(0xCFC, 4),
        0xFFFF_FFFF,
        "virtio hidden until latch"
    );
    assert!(latch_dxe_virtio_did());
    assert!(!pei_host_bridge_did());
    // CpuDxe AcpiTimerLib still reads OVMF_HOSTBRIDGE_DID at 00:00.0.
    pci_write_addr(0x8000_0002);
    assert_eq!(
        pci_read_data(0xCFC, 2) & 0xffff,
        u32::from(HOST_BRIDGE_DEVICE)
    );
    pci_write_addr(pci_config_addr());
    let id = pci_read_data(0xCFC, 4);
    assert_eq!(id as u16, GUEST_VIRTIO_PCI_VENDOR);
    assert_eq!((id >> 16) as u16, GUEST_VIRTIO_PCI_DEVICE);
    assert!(virtio_disk_evidence(true, true, true));
    assert!(take_marker());
    assert!(!take_marker());
    assert_eq!(M7_E5_OVMF_VIRTIO_OK_MARKER, "RAYNU-V-M7-E5-OVMF-VIRTIO-OK");
    reset();
}

#[test]
fn virtio_fn0_is_multifunction() {
    use crate::devices::guest_platform::pci_header_is_multifunction;
    reset();
    assert!(present());
    assert!(latch_dxe_virtio_did());
    pci_write_addr(pci_config_addr() | 0x0C);
    let ht = pci_read_data(0xCFC, 4);
    assert!(pci_header_is_multifunction(ht));
    pci_write_addr(pci_config_addr_slot0() | 0x0C);
    let slot0_ht = pci_read_data(0xCFC, 4);
    assert!(pci_header_is_multifunction(slot0_ht));
    reset();
}

#[test]
fn unpresented_pci_is_empty() {
    reset();
    pci_write_addr(pci_config_addr());
    assert_eq!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF);
    pci_write_addr(pci_config_addr_iso());
    assert_eq!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF);
    reset();
}

#[test]
fn lab_stub_hides_iso_slot3() {
    reset();
    ide_cdrom::reset();
    assert!(present());
    assert!(latch_dxe_virtio_did());
    assert!(!iso_visible());
    pci_write_addr(pci_config_addr_iso());
    assert_eq!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF);
    reset();
}

#[test]
fn iso_queue_in_copies_and_rejects_out() {
    let mut guest = vec![0u8; 4096];
    let mut iso = vec![0u8; 2048];
    iso[..512].fill(0xAB);
    let qsize = 4u16;
    let desc = 0u64;
    let avail = 256u64;
    let used = 512u64;
    let hdr_gpa = 0x300u64;
    guest[hdr_gpa as usize..hdr_gpa as usize + 4].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
    let data_gpa = 0x400u64;
    let st_gpa = 0x700u64;
    guest[st_gpa as usize] = 0xFF;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 0, hdr_gpa, 16, 1, 1);
    put_desc(&mut guest, 1, data_gpa, 512, 3, 2); // NEXT | WRITE (device fills guest)
    put_desc(&mut guest, 2, st_gpa, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    let mut last = 0u16;
    let n = process_iso_queue_in(&mut guest, &mut iso, qsize, &mut last, desc, avail, used);
    assert_eq!(n, 512);
    assert_eq!(guest[st_gpa as usize], VIRTIO_BLK_S_OK);
    assert_eq!(guest[data_gpa as usize], 0xAB);
    guest[hdr_gpa as usize..hdr_gpa as usize + 4].copy_from_slice(&VIRTIO_BLK_T_OUT.to_le_bytes());
    put_desc(&mut guest, 1, data_gpa, 512, 1, 2); // NEXT, guest-to-device
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&2u16.to_le_bytes());
    guest[avail as usize + 6..avail as usize + 8].copy_from_slice(&0u16.to_le_bytes());
    guest[st_gpa as usize] = 0xFF;
    iso[0] = 0xAB;
    let n2 = process_iso_queue_in(&mut guest, &mut iso, qsize, &mut last, desc, avail, used);
    assert_eq!(n2, 0);
    assert_eq!(guest[st_gpa as usize], VIRTIO_BLK_S_IOERR);
    assert_eq!(iso[0], 0xAB, "read-only ISO must not take OUT");
}

#[test]
fn virtio_gpa_copy_stops_at_4k_so_report_ram_slots_do_not_bleed() {
    let mut lo = [0u8; 4096];
    let mut hi = [0u8; 4096];
    lo[4090..].fill(0x11);
    hi[..6].fill(0x22);
    let lo_p = lo.as_mut_ptr() as u64;
    let hi_p = hi.as_mut_ptr() as u64;
    let translate = |gpa: u64| {
        if gpa < 4096 {
            Some(lo_p + gpa)
        } else if gpa < 8192 {
            Some(hi_p + (gpa - 4096))
        } else {
            None
        }
    };
    let mut dst = [0u8; 12];
    assert!(super::read_bytes(&translate, 4090, &mut dst));
    assert_eq!(&dst[..6], &[0x11; 6]);
    assert_eq!(&dst[6..], &[0x22; 6]);
    let src = [0xABu8; 12];
    assert!(super::write_bytes(&translate, 4090, &src));
    assert_eq!(&lo[4090..], &[0xAB; 6]);
    assert_eq!(&hi[..6], &[0xAB; 6]);
}

#[test]
fn mmio_decoded_len_from_bytes_when_vmcs_len_is_zero() {
    // Iron hole: flash peek n>0 while VMCS insn_len is 0. decode_mmio_insn
    // used to refuse insn_len==0 even with a complete MOV [disp32], EAX.
    let mov_disp32 = [0x89u8, 0x05, 0, 0, 0, 0];
    assert!(decode_mmio_insn(&mov_disp32, 0).is_none());
    assert_eq!(mmio_decoded_len(&mov_disp32, false), Some(6));
    assert!(decode_mmio_insn(&mov_disp32, 6).unwrap().is_write);
    assert_eq!(mmio_decoded_len(&[0x8B, 0x00], false), Some(2));
    let moffs32 = [0xA3u8, 0xF0, 0x00, 0xE0, 0xFE];
    assert_eq!(mmio_decoded_len(&moffs32, false), Some(5));
    let imm32 = [0xC7u8, 0x01, 0x78, 0x56, 0x34, 0x12];
    assert_eq!(mmio_decoded_len(&imm32, false), Some(6));
    assert_eq!(mmio_effective_len(&mov_disp32, 6, false), 6);
    assert_eq!(mmio_effective_len(&mov_disp32, 0, false), 6);
    assert_eq!(mmio_effective_len(&mov_disp32, 99, false), 6);
    assert_eq!(
        mmio_effective_len(&mov_disp32, 2, false),
        2,
        "prefer valid VMCS"
    );
    assert_eq!(
        mmio_effective_len(&[], 5, false),
        5,
        "EAX fallback keeps VMCS len"
    );
    // 32-bit INC EAX is not REX; do not swallow it into the following MOV.
    assert_eq!(
        mmio_decoded_len(&[0x40, 0x89, 0x05, 0, 0, 0, 0], false),
        None
    );
    assert_eq!(
        mmio_decoded_len(&[0x40, 0x89, 0x05, 0, 0, 0, 0], true),
        Some(7)
    );
}

#[test]
fn reset_keep_disk_preserves_written_gpt() {
    reset();
    let mut mem = vec![0u8; 1024 * 1024];
    // SAFETY: `mem` is exclusive for this test; attach_disk zeros then we write.
    unsafe {
        assert!(attach_disk(mem.as_mut_ptr() as u64, mem.len()));
    }
    let sig = b"EFI PART";
    assert!(raynu_f_disk_write(512, sig));
    let written = disk_bytes_written();
    let len = disk_bytes();
    assert_eq!(len, 1024 * 1024);
    assert!(written >= 8);
    reset_keep_disk();
    assert_eq!(disk_bytes(), len, "DISK_LEN must survive reset_keep_disk");
    assert_eq!(disk_bytes_written(), written);
    let mut buf = [0u8; 8];
    assert!(raynu_f_disk_read(512, &mut buf));
    assert_eq!(&buf, sig);
    reset();
}

#[test]
fn attach_disk_zeros_attach_disk_keep_preserves() {
    reset();
    let mut mem = vec![0xAAu8; 1024 * 1024];
    // SAFETY: exclusive test allocation.
    unsafe {
        assert!(attach_disk_keep(mem.as_mut_ptr() as u64, mem.len()));
    }
    assert!(mem.iter().all(|&b| b == 0xAA), "keep must not wipe persist");
    assert_eq!(disk_bytes(), 1024 * 1024);
    unsafe {
        assert!(attach_disk(mem.as_mut_ptr() as u64, mem.len()));
    }
    assert!(
        mem.iter().all(|&b| b == 0),
        "first attach zeros so ISO wins"
    );
    reset();
}

/// ADR-021 B8. The guest can see an MSI-X capability, write a queue index,
/// and read that index back. Delivery into the local APIC is
/// `guest_msix::tests`. PIC IRQ 11 stays the path until MSI-X is enabled.
#[test]
fn b8_disk_msix_cap_and_queue_vector_round_trip() {
    use crate::devices::guest_msix::{CAP_OFF, TABLE_OFF};
    use crate::devices::ide_cdrom::{
        present as present_iso, reset as reset_cd, write_placeholder_iso, ISO_SECTOR,
        MOCK_EFI_ISO_BYTES,
    };
    reset();
    reset_cd();
    let extra = MOCK_EFI_ISO_BYTES + ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    assert!(present_iso(&iso, 9));
    assert!(present());
    assert!(queues_armed());
    assert!(latch_dxe_virtio_did());

    pci_write_addr(pci_config_addr() | 0x74);
    let dev_cap = pci_read_data(0xCFC, 4);
    assert_eq!(
        (dev_cap >> 8) & 0xff,
        u32::from(CAP_OFF),
        "device cap links to MSI-X"
    );
    pci_write_addr(pci_config_addr() | u32::from(CAP_OFF));
    assert_eq!(pci_read_data(0xCFC, 1), 0x11, "MSI-X cap id");

    mmio_write(TABLE_OFF, 4, 0xFEE0_0000);
    mmio_write(TABLE_OFF + 8, 4, 0x51);
    mmio_write(TABLE_OFF + 12, 4, 0);
    assert_eq!(mmio_read(TABLE_OFF + 8, 4), 0x51);
    mmio_write(0x1A, 2, 0);
    assert_eq!(mmio_read(0x1A, 2), 0, "queue 0 uses MSI-X entry 0");
    assert_eq!(mmio_read(0x1A, 2), 0);
    pci_write_addr(pci_config_addr() | u32::from(CAP_OFF) + 2);
    pci_write_data(0xCFC, 2, 0x8003);
    pci_write_addr(pci_config_addr() | u32::from(CAP_OFF));
    assert_ne!(pci_read_data(0xCFC, 4) & 0x8000_0000, 0, "MSI-X enable");
    reset();
}

fn put_desc(mem: &mut [u8], at: usize, addr: u64, len: u32, flags: u16, next: u16) {
    mem[at..at + 8].copy_from_slice(&addr.to_le_bytes());
    mem[at + 8..at + 12].copy_from_slice(&len.to_le_bytes());
    mem[at + 12..at + 14].copy_from_slice(&flags.to_le_bytes());
    mem[at + 14..at + 16].copy_from_slice(&next.to_le_bytes());
}

/// `next >= qsize` is not followed. The status byte is IOERR.
#[test]
fn descriptor_next_past_qsize_is_ioerr() {
    use core::sync::atomic::{AtomicU32, Ordering};
    const QSIZE: u16 = 8;
    let mut mem = vec![0u8; 0x4000];
    put_desc(&mut mem, 0, 0x3000, 16, 1, 1);
    put_desc(&mut mem, 16, 0x3100, 1, 2, 2);
    put_desc(&mut mem, 32, 0x0000, 512, 3, QSIZE);
    mem[0x1002] = 1;
    let hits = AtomicU32::new(0);
    let translate = |gpa: u64| {
        if gpa == u64::from(QSIZE) * 16 {
            hits.fetch_add(1, Ordering::Relaxed);
        }
        let g = gpa as usize;
        if g < mem.len() {
            Some(mem.as_ptr() as u64 + gpa)
        } else {
            None
        }
    };
    let mut last = 0u16;
    let mut used = 0u16;
    let mut disk = [0u8; 512];
    let mut req = super::LastReq::default();
    let (_w, nreq, _idx) = super::process_blk_queue_for_test(
        QSIZE,
        &mut last,
        &mut used,
        0,
        0x1000,
        0x2000,
        &mut disk,
        &translate,
        false,
        &mut req,
    );
    assert_eq!(nreq, 1);
    assert_eq!(mem[0x3100], VIRTIO_BLK_S_IOERR);
    assert_eq!(hits.load(Ordering::Relaxed), 0, "next >= qsize was followed");
    assert_eq!(disk, [0u8; 512]);
}

/// The sum of data-descriptor lengths above [`super::MAX_REQ_BYTES`] fails
/// the request and does not copy.
#[test]
fn request_longer_than_max_req_bytes_is_ioerr() {
    use core::sync::atomic::{AtomicU32, Ordering};
    const QSIZE: u16 = 8;
    let mut mem = vec![0u8; 0x4000];
    let huge = super::MAX_REQ_BYTES.saturating_add(1);
    put_desc(&mut mem, 0, 0x3000, 16, 1, 1);
    mem[0x3000..0x3004].copy_from_slice(&VIRTIO_BLK_T_OUT.to_le_bytes());
    put_desc(&mut mem, 16, 0x3100, 1, 3, 2);
    put_desc(&mut mem, 32, 0x3200, huge, 2, 0);
    mem[0x1002] = 1;
    let hits = AtomicU32::new(0);
    let translate = |gpa: u64| {
        if (0x3200..0x3300).contains(&gpa) {
            hits.fetch_add(1, Ordering::Relaxed);
        }
        let g = gpa as usize;
        if g < mem.len() {
            Some(mem.as_ptr() as u64 + gpa)
        } else {
            None
        }
    };
    let mut last = 0u16;
    let mut used = 0u16;
    let mut disk = [0u8; 512];
    let mut req = super::LastReq::default();
    let (_w, nreq, _) = super::process_blk_queue_for_test(
        QSIZE,
        &mut last,
        &mut used,
        0,
        0x1000,
        0x2000,
        &mut disk,
        &translate,
        false,
        &mut req,
    );
    assert_eq!(nreq, 1);
    assert_eq!(mem[0x3100], VIRTIO_BLK_S_IOERR);
    assert_eq!(hits.load(Ordering::Relaxed), 0, "oversized data was copied");
    assert_eq!(disk, [0u8; 512]);
}

#[test]
fn blk_recheck_drains_a_request_posted_during_the_first() {
    use core::sync::atomic::Ordering;
    use std::cell::Cell;
    let mut guest = vec![0u8; 4096];
    let mut disk = vec![0u8; 4096];
    disk[0] = 0x11;
    disk[512] = 0x22;
    let qsize = 8u16;
    let desc = 0u64;
    let avail = 0x200u64;
    let used = 0x280u64;
    let hdr0 = 0x300u64;
    let st0 = 0x320u64;
    let hdr1 = 0x340u64;
    let st1 = 0x360u64;
    let data0 = 0x800u64;
    let data1 = 0xC00u64;
    guest[hdr0 as usize..hdr0 as usize + 4].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
    guest[hdr1 as usize..hdr1 as usize + 4].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
    guest[hdr1 as usize + 8..hdr1 as usize + 16].copy_from_slice(&1u64.to_le_bytes());
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 0, hdr0, 16, 1, 1);
    put_desc(&mut guest, 1, data0, 512, 3, 2);
    put_desc(&mut guest, 2, st0, 1, 2, 0);
    put_desc(&mut guest, 3, hdr1, 16, 1, 4);
    put_desc(&mut guest, 4, data1, 512, 3, 5);
    put_desc(&mut guest, 5, st1, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    guest[avail as usize + 6..avail as usize + 8].copy_from_slice(&3u16.to_le_bytes());
    let posted = Cell::new(false);
    let base = guest.as_mut_ptr();
    let glen = guest.len() as u64;
    let translate = |gpa: u64| {
        if !posted.get() && gpa == data0 {
            posted.set(true);
            super::BLK_RECHECK_MASK.fetch_or(super::BIT_DISK, Ordering::AcqRel);
            unsafe {
                let idx = base.add(avail as usize + 2);
                idx.cast::<u16>().write_unaligned(2u16.to_le());
            }
        }
        if gpa < glen {
            Some(base as u64 + gpa)
        } else {
            None
        }
    };
    super::DISK_HPA.store(disk.as_mut_ptr() as u64, Ordering::Release);
    super::DISK_LEN.store(disk.len() as u64, Ordering::Release);
    super::with_virtio(|v| {
        v.queue_enable = 1;
        v.queue_size = qsize;
        v.last_avail = 0;
        v.used_idx = 0;
        v.queue_desc = desc;
        v.queue_driver = avail;
        v.queue_device = used;
    });
    let _ = super::drain_queue(&translate);
    assert!(posted.get());
    assert_eq!(guest[data0 as usize], 0x11);
    assert_eq!(guest[data1 as usize], 0x22);
}

#[test]
fn a_stale_slot_gen_discards_the_blk_completion() {
    use core::sync::atomic::Ordering;
    use crate::arch::host_smp::{
        acquire_guest, release_guest, reset_monitor_for_test, set_test_core,
    };
    use crate::guest::slot;
    slot::set_current(0);
    slot::set_on(0, true);
    reset_monitor_for_test();
    set_test_core(0);
    acquire_guest(0);
    super::TEST_BUMP_GEN_DURING_IO.store(true, Ordering::Release);
    let mut guest = vec![0u8; 4096];
    let mut disk = vec![0u8; 4096];
    disk[0] = 0xAB;
    let qsize = 4u16;
    let desc = 0u64;
    let avail = 0x200u64;
    let used = 0x280u64;
    let hdr = 0x300u64;
    let data = 0x400u64;
    let st = 0x500u64;
    guest[hdr as usize..hdr as usize + 4].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
    guest[st as usize] = 0xFF;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 0, hdr, 16, 1, 1);
    put_desc(&mut guest, 1, data, 512, 3, 2);
    put_desc(&mut guest, 2, st, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    let base = guest.as_mut_ptr();
    let glen = guest.len() as u64;
    let translate = |gpa: u64| {
        if gpa < glen {
            Some(base as u64 + gpa)
        } else {
            None
        }
    };
    let mut last = 0u16;
    let mut used_idx = 0u16;
    let outcome = super::process_blk_queue(
        qsize,
        &mut last,
        &mut used_idx,
        desc,
        avail,
        used,
        &mut disk,
        &translate,
        false,
        &mut super::LastReq::default(),
        super::BIT_DISK,
        false,
    );
    assert!(matches!(outcome, super::DrainOutcome::Discarded));
    assert_eq!(guest[st as usize], 0xFF);
    assert_eq!(guest[data as usize], 0);
    super::DISK_HPA.store(disk.as_mut_ptr() as u64, Ordering::Release);
    super::DISK_LEN.store(disk.len() as u64, Ordering::Release);
    super::with_virtio(|v| {
        v.queue_enable = 1;
        v.queue_size = qsize;
        v.last_avail = 9;
        v.used_idx = 9;
        v.queue_desc = desc;
        v.queue_driver = avail;
        v.queue_device = used;
    });
    super::TEST_BUMP_GEN_DURING_IO.store(true, Ordering::Release);
    assert_eq!(super::drain_disk(&translate), 0);
    super::with_virtio(|v| {
        assert_eq!(v.last_avail, 9);
        assert_eq!(v.used_idx, 9);
    });
    release_guest(0);
    slot::set_on(0, false);
}

#[test]
fn status_zero_bumps_reset_gen_and_discards_the_completion() {
    use core::sync::atomic::Ordering;
    use crate::arch::host_smp::{
        acquire_guest, release_guest, reset_monitor_for_test, set_test_core,
    };
    use crate::guest::slot;
    slot::set_current(0);
    slot::set_on(0, true);
    reset_monitor_for_test();
    set_test_core(0);
    let before = super::BLK_RESET_GEN.load(Ordering::Acquire);
    super::with_virtio(|v| {
        v.last_avail = 7;
        v.used_idx = 7;
        super::common_cfg_write_byte(v, 0x14, 0);
        assert_eq!(v.last_avail, 0);
        assert_eq!(v.used_idx, 0);
    });
    assert!(super::BLK_RESET_GEN.load(Ordering::Acquire) > before);
    acquire_guest(0);
    let mut guest = vec![0u8; 4096];
    let mut disk = vec![0xABu8; 512];
    let qsize = 4u16;
    let desc = 0u64;
    let avail = 0x200u64;
    let used = 0x280u64;
    guest[0x300..0x304].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
    guest[0x500] = 0xFF;
    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }
    put_desc(&mut guest, 0, 0x300, 16, 1, 1);
    put_desc(&mut guest, 1, 0x400, 512, 3, 2);
    put_desc(&mut guest, 2, 0x500, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    let base = guest.as_mut_ptr();
    let glen = guest.len() as u64;
    let translate = |gpa: u64| {
        if gpa < glen {
            Some(base as u64 + gpa)
        } else {
            None
        }
    };
    super::DISK_HPA.store(disk.as_mut_ptr() as u64, Ordering::Release);
    super::DISK_LEN.store(disk.len() as u64, Ordering::Release);
    super::with_virtio(|v| {
        v.queue_enable = 1;
        v.queue_size = qsize;
        v.last_avail = 0;
        v.used_idx = 0;
        v.queue_desc = desc;
        v.queue_driver = avail;
        v.queue_device = used;
    });
    super::TEST_BUMP_RESET_DURING_IO.store(true, Ordering::Release);
    assert_eq!(super::drain_disk(&translate), 0);
    super::with_virtio(|v| {
        assert_eq!(v.last_avail, 0);
        assert_eq!(v.used_idx, 0);
    });
    assert_eq!(guest[0x500], 0xFF);
    assert_eq!(guest[0x400], 0);
    release_guest(0);
    slot::set_on(0, false);
}

#[test]
fn perc_spare_flush_is_readonly_and_out_is_rejected() {
    let src = include_str!("guest_virtio_blk.rs");
    assert!(!src.contains("PERC_XFER"));
    let mut disk = vec![0u8; 512];
    let mut buf = [0x5Au8; 512];
    assert_eq!(
        super::blk_sector_rw_with(&mut disk, VIRTIO_BLK_T_FLUSH, 0, &mut buf, true, true),
        VIRTIO_BLK_S_OK
    );
    assert_eq!(
        super::blk_sector_rw_with(&mut disk, VIRTIO_BLK_T_OUT, 0, &mut buf, true, true),
        VIRTIO_BLK_S_IOERR
    );
    assert_eq!(disk, vec![0u8; 512]);
}

#[test]
fn cidata_seed_reuses_spare_as_readonly_iso() {
    use crate::devices::ide_cdrom::{
        present as present_iso, reset as reset_cd, write_placeholder_iso, ISO_SECTOR,
        MOCK_EFI_ISO_BYTES,
    };
    crate::mgmt::cloud_init::reset_for_test();
    reset();
    reset_cd();
    let extra = MOCK_EFI_ISO_BYTES + ISO_SECTOR;
    let mut iso = vec![0u8; extra];
    write_placeholder_iso(&mut iso[..MOCK_EFI_ISO_BYTES]);
    assert!(present_iso(&iso, 9));
    assert!(present());
    assert!(latch_dxe_virtio_did());
    pci_write_addr(pci_config_addr_spare());
    assert_eq!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF, "no seed keeps spare hidden");

    let spec = crate::mgmt::cloud_init::validate_seed(
        "web01",
        "ubuntu",
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab",
        crate::mgmt::cloud_init::SeedMode::Cloud,
    )
    .unwrap();
    crate::mgmt::cloud_init::save(42, spec).unwrap();
    crate::mgmt::cloud_init::on_accepted_start(42);
    assert!(present());
    assert!(latch_dxe_virtio_did());
    pci_write_addr(pci_config_addr_spare());
    assert_ne!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF, "seed shows 00:04.0");
    assert_eq!(
        super::with_spare(|v| (v.cap_kind, v.readonly, super::capacity_sectors_for(v))),
        (3, true, 128)
    );
    let mut disk = [0u8; 512];
    let mut pvd = [0u8; 512];
    assert_eq!(
        super::blk_sector_rw_with(&mut disk, VIRTIO_BLK_T_IN, 64, &mut pvd, false, true),
        VIRTIO_BLK_S_OK
    );
    assert_eq!(&pvd[1..6], b"CD001");
    assert_eq!(&pvd[40..46], b"CIDATA");
    let mut wr = [0u8; 512];
    assert_eq!(
        super::blk_sector_rw_with(&mut disk, VIRTIO_BLK_T_OUT, 0, &mut wr, false, true),
        VIRTIO_BLK_S_IOERR
    );
    assert_eq!(
        super::blk_sector_rw_with(&mut disk, VIRTIO_BLK_T_FLUSH, 0, &mut wr, false, true),
        VIRTIO_BLK_S_OK
    );
    crate::devices::guest_nvme::enable();
    assert!(present());
    assert!(latch_dxe_virtio_did());
    pci_write_addr(pci_config_addr_spare());
    assert_eq!(
        pci_read_data(0xCFC, 4),
        0xFFFF_FFFF,
        "Windows NVMe hides CIDATA"
    );
    crate::devices::guest_nvme::reset();
    crate::mgmt::cloud_init::clear_slot();
    assert!(present());
    assert!(latch_dxe_virtio_did());
    pci_write_addr(pci_config_addr_spare());
    assert_eq!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF, "clear hides 00:04.0");
    crate::mgmt::cloud_init::reset_for_test();
    reset();
    reset_cd();
}

#[test]
fn cidata_get_id_is_raynu_cidata_once_across_long_and_split_buffers() {
    crate::mgmt::cloud_init::reset_for_test();
    let spec = crate::mgmt::cloud_init::validate_seed(
        "web01",
        "ubuntu",
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab",
        crate::mgmt::cloud_init::SeedMode::Cloud,
    )
    .unwrap();
    crate::mgmt::cloud_init::save(42, spec).unwrap();
    crate::guest::slot::with_slot(0, || {
        crate::mgmt::cloud_init::on_accepted_start(42);
    });

    fn put_desc(mem: &mut [u8], i: u16, addr: u64, len: u32, flags: u16, next: u16) {
        let o = (i as usize) * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    }

    let mut guest = vec![0u8; 4096];
    let qsize = 8u16;
    let desc = 0u64;
    let avail = 256u64;
    let used = 512u64;
    let hdr_gpa = 0x300u64;
    guest[hdr_gpa as usize..hdr_gpa as usize + 4]
        .copy_from_slice(&super::VIRTIO_BLK_T_GET_ID.to_le_bytes());
    let id_gpa = 0x400u64;
    guest[id_gpa as usize..id_gpa as usize + 32].fill(0xAA);
    let st_gpa = 0x700u64;
    guest[st_gpa as usize] = 0xFF;
    put_desc(&mut guest, 0, hdr_gpa, 16, 1, 1);
    put_desc(&mut guest, 1, id_gpa, 32, 3, 2);
    put_desc(&mut guest, 2, st_gpa, 1, 2, 0);
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    guest[avail as usize + 4..avail as usize + 6].copy_from_slice(&0u16.to_le_bytes());
    let mut last = 0u16;
    let mut disk = vec![0u8; 512];
    let _ = process_spare_queue_in(&mut guest, &mut disk, qsize, &mut last, desc, avail, used);
    assert_eq!(guest[st_gpa as usize], VIRTIO_BLK_S_OK);
    assert_eq!(&guest[id_gpa as usize..id_gpa as usize + 12], b"raynu-cidata");
    assert_eq!(&guest[id_gpa as usize + 12..id_gpa as usize + 32], &[0u8; 20]);

    guest[id_gpa as usize..id_gpa as usize + 32].fill(0xAA);
    guest[st_gpa as usize] = 0xFF;
    put_desc(&mut guest, 0, hdr_gpa, 16, 1, 1);
    put_desc(&mut guest, 1, id_gpa, 16, 3, 2);
    put_desc(&mut guest, 2, id_gpa + 16, 16, 3, 3);
    put_desc(&mut guest, 3, st_gpa, 1, 2, 0);
    last = 0;
    guest[avail as usize + 2..avail as usize + 4].copy_from_slice(&1u16.to_le_bytes());
    let _ = process_spare_queue_in(&mut guest, &mut disk, qsize, &mut last, desc, avail, used);
    assert_eq!(guest[st_gpa as usize], VIRTIO_BLK_S_OK);
    assert_eq!(&guest[id_gpa as usize..id_gpa as usize + 12], b"raynu-cidata");
    assert_eq!(&guest[id_gpa as usize + 12..id_gpa as usize + 32], &[0u8; 20]);

    crate::mgmt::cloud_init::reset_for_test();
}

#[test]
fn cidata_spare_reads_are_not_hijacked_by_library_iso() {
    let _iso = crate::mgmt::iso_library::iso_test_lock();
    crate::mgmt::iso_library::clear_library_for_test();
    crate::mgmt::cloud_init::reset_for_test();
    let sector = [0xA5u8; 512];
    assert!(crate::mgmt::iso_library::accept_upload(0, 1024, &sector, b"").is_ok());
    assert!(crate::mgmt::iso_library::accept_upload(512, 1024, &sector, b"").is_ok());
    assert!(crate::mgmt::iso_library::choose_held_library());
    assert!(crate::mgmt::iso_library::present_as_cd());

    let spec = crate::mgmt::cloud_init::validate_seed(
        "web01",
        "ubuntu",
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab",
        crate::mgmt::cloud_init::SeedMode::Cloud,
    )
    .unwrap();
    crate::mgmt::cloud_init::save(42, spec).unwrap();
    crate::guest::slot::with_slot(0, || {
        crate::mgmt::cloud_init::on_accepted_start(42);
        assert!(crate::mgmt::cloud_init::slot_seed_present());

        let mut disk = [0x5Au8; 512];
        let mut cidata = [0u8; 512];
        assert_eq!(
            super::blk_sector_rw_with(&mut disk, VIRTIO_BLK_T_IN, 64, &mut cidata, false, true),
            VIRTIO_BLK_S_OK
        );
        assert_eq!(&cidata[1..6], b"CD001");
        assert_eq!(&cidata[40..46], b"CIDATA");
        assert_ne!(&cidata[..512], &[0xA5u8; 512]);

        let mut iso = [0x11u8; 512];
        let iso_status =
            super::blk_sector_rw_with(&mut disk, VIRTIO_BLK_T_IN, 0, &mut iso, false, false);
        // Host tests have no spare, so the library path returns IOERR.
        // The buffer must stay untouched: a disk read would have copied 0x5A.
        assert_eq!(iso_status, VIRTIO_BLK_S_IOERR);
        assert_eq!(iso, [0x11u8; 512]);
        assert_ne!(&iso[1..6], b"CD001");
    });

    crate::mgmt::cloud_init::reset_for_test();
    crate::mgmt::iso_library::clear_library_for_test();
}

#[test]
fn b18_quota_defers_a_request_and_redrains_without_a_kick() {
    use crate::mgmt::guest_quota::{self as q, GuestQuota};
    use core::sync::atomic::Ordering;
    crate::guest::slot::set_current(0);
    reset();
    q::arm_for_test(0, GuestQuota { disk_iops: 10, ..GuestQuota::unlimited(7) });
    let mut guest = vec![0u8; 4096];
    let mut disk = vec![0u8; 4096];
    disk[0] = 0x11;
    let (avail, used) = (0x200usize, 0x280usize);
    for i in 0..2usize {
        let (hdr, st, data) = (0x300 + i * 0x40, 0x320 + i * 0x40, 0x800 + i * 0x400);
        let ty = if i == 0 { VIRTIO_BLK_T_IN } else { VIRTIO_BLK_T_OUT };
        guest[hdr..hdr + 4].copy_from_slice(&ty.to_le_bytes());
        guest[hdr + 8] = i as u8;
        guest[st] = 0xEE;
        let d = i as u16 * 3;
        put_desc(&mut guest, d as usize * 16, hdr as u64, 16, 1, d + 1);
        put_desc(&mut guest, d as usize * 16 + 16, data as u64, 512, if i == 0 { 3 } else { 1 }, d + 2);
        put_desc(&mut guest, d as usize * 16 + 32, st as u64, 1, 2, 0);
        guest[avail + 4 + i * 2] = d as u8;
    }
    guest[0xC00] = 0x55;
    guest[avail + 2] = 2;
    let base = guest.as_mut_ptr() as u64;
    let translate = |gpa: u64| (gpa < 4096).then(|| base + gpa);
    super::DISK_HPA.store(disk.as_mut_ptr() as u64, Ordering::Release);
    super::DISK_LEN.store(4096, Ordering::Release);
    super::with_virtio(|v| {
        v.queue_enable = 1;
        v.queue_size = 8;
        v.queue_driver = avail as u64;
        v.queue_device = used as u64;
    });
    let _ = super::drain_queue(&translate);
    let _ = super::drain_queue(&translate);
    assert_eq!(guest[used + 2], 1, "one request fits the burst");
    assert_eq!(guest[0x360], 0xEE, "the deferred request has no status");
    assert_eq!(q::live(0).get("disk_throttled"), 1);
    assert!(!q::disk_wake(0));
    super::redrain_deferred(&translate);
    assert_eq!(guest[used + 2], 1);

    q::advance_ms_for_test(100);
    assert!(q::disk_wake(0));
    super::redrain_deferred(&translate);
    assert_eq!(guest[used + 2], 2);
    assert_eq!(guest[0x360], VIRTIO_BLK_S_OK);
    assert_eq!(disk[512], 0x55);
    let m = q::live(0);
    assert_eq!((m.get("disk_rd_ops"), m.get("disk_rd_bytes")), (1, 512));
    assert_eq!((m.get("disk_wr_ops"), m.get("disk_wr_bytes")), (1, 512));

    // A reset drops the deferred mark.
    guest[avail + 8] = 0;
    guest[avail + 2] = 3;
    let _ = super::drain_queue(&translate);
    assert!(q::needs_tick(0));
    reset();
    assert!(!q::needs_tick(0));
    q::reset_for_test();
}

#[test]
fn b16_restore_rearms_a_deferred_request_for_redrain() {
    use crate::mgmt::guest_quota::{self as q, GuestQuota};
    use core::sync::atomic::Ordering;
    crate::guest::slot::with_slot(0, || {
        reset();
        q::arm_for_test(0, GuestQuota { disk_iops: 10, ..GuestQuota::unlimited(7) });
        let mut guest = vec![0u8; 4096];
        let mut disk = vec![0u8; 4096];
        disk[0] = 0x11;
        let (avail, used) = (0x200usize, 0x280usize);
        for i in 0..2usize {
            let (hdr, st, data) = (0x300 + i * 0x40, 0x320 + i * 0x40, 0x800 + i * 0x400);
            guest[hdr..hdr + 4].copy_from_slice(&VIRTIO_BLK_T_IN.to_le_bytes());
            guest[hdr + 8] = i as u8;
            guest[st] = 0xEE;
            let d = i as u16 * 3;
            put_desc(&mut guest, d as usize * 16, hdr as u64, 16, 1, d + 1);
            put_desc(&mut guest, d as usize * 16 + 16, data as u64, 512, 3, d + 2);
            put_desc(&mut guest, d as usize * 16 + 32, st as u64, 1, 2, 0);
            guest[avail + 4 + i * 2] = d as u8;
        }
        guest[avail + 2] = 2;
        let base = guest.as_mut_ptr() as u64;
        let translate = |gpa: u64| (gpa < 4096).then(|| base + gpa);
        super::DISK_HPA.store(disk.as_mut_ptr() as u64, Ordering::Release);
        super::DISK_LEN.store(4096, Ordering::Release);
        super::with_virtio(|v| {
            v.queue_enable = 1;
            v.queue_size = 8;
            v.queue_desc = 0;
            v.queue_driver = avail as u64;
            v.queue_device = used as u64;
        });
        let _ = super::drain_queue(&translate);
        assert_eq!(guest[used + 2], 1, "one request fits the burst");
        assert!(q::needs_tick(0));
        let throttled = q::live(0).get("disk_throttled");

        let mut rec = vec![0u8; 16 * 1024];
        let n = super::snapshot_save(&mut rec).expect("capture");
        assert!(super::snapshot_restore(&rec[..n]));
        assert!(q::needs_tick(0), "the restored ring still holds the deferred request");
        assert_eq!(q::live(0).get("disk_throttled"), throttled, "re-arming is not a new throttle");

        super::redrain_deferred(&translate);
        assert_eq!(guest[used + 2], 1, "still held until the quota refills");
        q::advance_ms_for_test(100);
        assert!(q::disk_wake(0));
        super::redrain_deferred(&translate);
        assert_eq!(guest[used + 2], 2, "served without a new kick");
        assert_eq!(guest[0x360], VIRTIO_BLK_S_OK);
        assert_eq!(guest[0x800], 0x11);
        reset();
        q::reset_for_test();
    });
}

#[test]
fn b18_redrain_serves_a_kick_posted_during_the_drain() {
    use crate::mgmt::guest_quota::{self as q, GuestQuota};
    use core::sync::atomic::Ordering;
    crate::guest::slot::set_current(0);
    reset();
    super::BLK_RECHECK_MASK.store(0, Ordering::Release);
    q::arm_for_test(0, GuestQuota { disk_iops: 10, ..GuestQuota::unlimited(7) });
    let mut guest = vec![0u8; 4096];
    let mut disk = vec![0x11u8; 4096];
    let (avail, used) = (0x200usize, 0x280usize);
    for i in 0..3usize {
        let (hdr, st, data) = (0x300 + i * 0x40, 0x320 + i * 0x40, 0x800 + i * 0x200);
        let ty = if i == 2 { VIRTIO_BLK_T_FLUSH } else { VIRTIO_BLK_T_IN };
        guest[hdr..hdr + 4].copy_from_slice(&ty.to_le_bytes());
        guest[st] = 0xEE;
        let d = i as u16 * 3;
        let at = d as usize * 16;
        put_desc(&mut guest, at, hdr as u64, 16, 1, d + 1);
        put_desc(&mut guest, at + 16, data as u64, 512, 3, d + 2);
        put_desc(&mut guest, at + 32, st as u64, 1, 2, 0);
        guest[avail + 4 + i * 2] = d as u8;
    }
    guest[avail + 2] = 2;
    let base = guest.as_mut_ptr();
    let posted = std::cell::Cell::new(false);
    let translate = |gpa: u64| {
        if !posted.get() && gpa == 0xA00 {
            // Another vCPU kicks while this drain is in flight.
            posted.set(true);
            unsafe { base.add(avail + 2).write(3) };
            let _ = super::drain_disk(&|g: u64| Some(base as u64 + g));
            assert_ne!(super::BLK_RECHECK_MASK.load(Ordering::Acquire), 0);
        }
        (gpa < 4096).then(|| base as u64 + gpa)
    };
    super::DISK_HPA.store(disk.as_mut_ptr() as u64, Ordering::Release);
    super::DISK_LEN.store(4096, Ordering::Release);
    super::with_virtio(|v| {
        v.queue_enable = 1;
        v.queue_size = 16;
        v.queue_driver = avail as u64;
        v.queue_device = used as u64;
    });
    let _ = super::drain_queue(&translate);
    assert_eq!(guest[used + 2], 1);
    q::advance_ms_for_test(100);
    super::redrain_deferred(&translate);
    assert!(posted.get());
    assert_eq!(super::BLK_RECHECK_MASK.load(Ordering::Acquire), 0);
    assert_eq!(guest[used + 2], 3, "the concurrent kick was served");
    assert_eq!(guest[0x3A0], VIRTIO_BLK_S_OK);
    reset();
    q::reset_for_test();

    let src = include_str!("guest_virtio_blk.rs");
    let body = |name: &str| src.split_once(name).unwrap().1.split_once("\n}\n").unwrap().0;
    let drain = body("pub fn drain_queue(");
    assert!(drain.find("drain_blk_queues(&translate)").unwrap() < drain.find("guest_virtio_net::drain(&translate)").unwrap());
    assert!(body("fn drain_blk_queues(").contains("BLK_RECHECK_MASK.swap(0"));
    assert!(body("pub fn redrain_deferred(").contains("let _ = drain_blk_queues(translate);"));
}

/// One request through the live `drain_queue` path of `00:03.0`.
fn tools_iso_request(ty: u32, sector: u64) -> (u8, Vec<u8>) {
    let mut mem = vec![0u8; 0x2000];
    let (desc, avail, used, hdr, data, st) = (0x100u64, 0x200u64, 0x300u64, 0x400u64, 0x1000u64, 0x500u64);
    let put = |mem: &mut Vec<u8>, i: usize, addr: u64, len: u32, flags: u16, next: u16| {
        let o = desc as usize + i * 16;
        mem[o..o + 8].copy_from_slice(&addr.to_le_bytes());
        mem[o + 8..o + 12].copy_from_slice(&len.to_le_bytes());
        mem[o + 12..o + 14].copy_from_slice(&flags.to_le_bytes());
        mem[o + 14..o + 16].copy_from_slice(&next.to_le_bytes());
    };
    mem[hdr as usize..hdr as usize + 4].copy_from_slice(&ty.to_le_bytes());
    mem[hdr as usize + 8..hdr as usize + 16].copy_from_slice(&sector.to_le_bytes());
    mem[st as usize] = 0xFF;
    put(&mut mem, 0, hdr, 16, 1, 1);
    put(&mut mem, 1, data, 2048, if ty == VIRTIO_BLK_T_IN { 3 } else { 1 }, 2);
    put(&mut mem, 2, st, 1, 2, 0);
    mem[avail as usize + 2] = 1;
    mmio_write_iso(0x14, 1, 0);
    mmio_write_iso(0x18, 2, 8);
    mmio_write_iso(0x20, 8, desc);
    mmio_write_iso(0x28, 8, avail);
    mmio_write_iso(0x30, 8, used);
    mmio_write_iso(0x1C, 2, 1);
    mmio_write_iso(0x14, 1, 0x0F);
    mmio_write_iso(0x300, 2, 0);
    let base = mem.as_mut_ptr() as u64;
    let len = mem.len() as u64;
    super::drain_queue(|gpa| (gpa < len).then(|| base + gpa));
    (mem[st as usize], mem[data as usize..data as usize + 2048].to_vec())
}

fn tools_setup() {
    use crate::mgmt::{cloud_init, guest_tools, iso_library, megaraid};
    iso_library::clear_library_for_test();
    cloud_init::reset_for_test();
    guest_tools::reset_for_test();
    reset();
    ide_cdrom::reset();
    megaraid::set_perc_image_boot_latched_for_test(true);
    assert!(ide_cdrom::present_placeholder());
}

fn tools_teardown() {
    crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(false);
    crate::mgmt::cloud_init::reset_for_test();
    crate::mgmt::guest_tools::reset_for_test();
    crate::mgmt::iso_library::clear_library_for_test();
    crate::devices::guest_nvme::reset();
    reset();
    ide_cdrom::reset();
}

#[test]
fn tools_iso_is_readonly_beside_cidata() {
    use crate::mgmt::{cloud_init, guest_tools};
    let _iso = crate::mgmt::iso_library::iso_test_lock();
    tools_setup();
    let spec = cloud_init::validate_seed(
        "web01",
        "ubuntu",
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab",
        cloud_init::SeedMode::Cloud,
    )
    .unwrap();
    cloud_init::save(42, spec).unwrap();
    cloud_init::on_accepted_start(42);
    let spare = || super::with_spare(|v| (v.visible, v.cap_kind, v.readonly, v.bar0, super::capacity_sectors_for(v)));

    assert!(present());
    assert!(!iso_visible(), "no Tools device until armed");
    let before = spare();
    assert_eq!((before.0, before.1), (true, 3));

    assert!(guest_tools::arm(42));
    guest_tools::arm_for_slot(42);
    assert!(present());
    assert!(iso_visible());
    assert_eq!(spare(), before);
    assert!(latch_dxe_virtio_did());
    pci_write_addr(pci_config_addr_iso());
    assert_ne!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF);
    assert_eq!(super::with_iso(|v| (v.cap_kind, v.readonly)), (4, true));
    assert_eq!(mmio_read_iso(0x200, 8), guest_tools::TOOLS_ISO_SECTORS);
    assert_ne!(mmio_read_iso(0x04, 4) & VIRTIO_BLK_F_RO, 0);

    let (status, pvd) = tools_iso_request(VIRTIO_BLK_T_IN, 64);
    assert_eq!(status, VIRTIO_BLK_S_OK);
    assert_eq!(&pvd[1..6], b"CD001");
    assert_eq!(&pvd[40..50], b"RAYNUTOOLS");
    mmio_write(0x14, 1, 0x0F);
    assert!(!super::virtio_both_driver_ok(), "installer PIT policy stays off");
    assert!(!virtio_needs_pit_over_uart());
    assert_eq!(tools_iso_request(VIRTIO_BLK_T_OUT, 0).0, VIRTIO_BLK_S_IOERR);
    assert_eq!(tools_iso_request(VIRTIO_BLK_T_IN, guest_tools::TOOLS_ISO_SECTORS).0, VIRTIO_BLK_S_IOERR);

    let mut seed = [0u8; 512];
    assert_eq!(
        super::blk_sector_rw_with(&mut [], VIRTIO_BLK_T_IN, 64, &mut seed, false, true),
        VIRTIO_BLK_S_OK
    );
    assert_eq!(&seed[40..46], b"CIDATA");

    // The launch path settles Tools after `present`.
    guest_tools::clear_slot(0);
    super::sync_tools_iso();
    assert!(!iso_visible());
    guest_tools::arm_for_slot(42);
    super::sync_tools_iso();
    assert!(iso_visible());
    assert_eq!(spare(), before);
    crate::devices::guest_nvme::enable();
    super::sync_tools_iso();
    assert!(!iso_visible(), "Windows uses ATAPI");
    assert!(present());
    assert!(!iso_visible());
    tools_teardown();
}

#[test]
fn library_iso_wins_over_tools_iso() {
    use crate::mgmt::{guest_tools, iso_library};
    let _iso = iso_library::iso_test_lock();
    tools_setup();
    iso_library::begin_library(
        crate::mgmt::megaraid::IRON_LD1_BYTES,
        crate::mgmt::megaraid::PERC_IMAGE_BYTES,
        1 << 30,
    )
    .unwrap();
    assert!(iso_library::arm_cd_boot());
    assert!(guest_tools::arm(42));
    guest_tools::arm_for_slot(42);
    assert!(present());
    super::sync_tools_iso();
    assert_eq!(super::with_iso(|v| v.cap_kind), 1);
    assert_eq!(mmio_read_iso(0x200, 8), (1 << 30) / 512);
    // Host tests have no spare, so the library read fails untouched.
    let mut buf = [0x11u8; 512];
    assert_eq!(
        super::blk_sector_rw_with(&mut [], VIRTIO_BLK_T_IN, 64, &mut buf, false, false),
        VIRTIO_BLK_S_IOERR
    );
    assert_eq!(buf, [0x11u8; 512]);
    tools_teardown();
}

#[test]
fn sync_tools_iso_keeps_an_exposed_installer_iso() {
    use crate::mgmt::iso_library;
    use core::sync::atomic::Ordering;
    let _iso = iso_library::iso_test_lock();
    tools_setup();
    iso_library::begin_library(
        crate::mgmt::megaraid::IRON_LD1_BYTES,
        crate::mgmt::megaraid::PERC_IMAGE_BYTES,
        1 << 30,
    )
    .unwrap();
    assert!(iso_library::arm_cd_boot());
    assert!(present());
    super::ISO_IS_TOOLS.store(true, Ordering::Release);
    super::sync_tools_iso();
    assert!(!super::ISO_IS_TOOLS.load(Ordering::Acquire));
    assert!(iso_visible());
    assert_eq!(super::with_iso(|v| (v.visible, v.cap_kind)), (true, 1));
    assert_eq!(mmio_read_iso(0x200, 8), (1 << 30) / 512);
    tools_teardown();
}
