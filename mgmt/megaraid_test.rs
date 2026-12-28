//! M8.7 host pack. Not a doorbell. Not iron `RAYNU-V-M8-PERC-LUN-OK`.

use super::{
    cdb_is_single_read16, classify_ld_bytes, dcmd_is_allowed, frame_is_read,
    fw_state_allows_mailbox, fwstate_may_load, h740p_mini_singleton,
    host_never_prints_iron_perc_ok, memory_bar64, pack_ld_get_list, pack_ld_read16, parse_ld_list,
    pci_cmd_for_fwstate_load, pci_cmd_newly_bus_master, pick_spare, prop_perc_host_package,
    FrameError, LdClass, LdEntry, LAB_SPARE_BYTES, LAB_UBUNTU0_BYTES, M8_PERC_HOST_OK_MARKER,
    M8_PERC_LUN_OK_MARKER, MFI_CMD_DCMD, MFI_CMD_LD_SCSI_IO, MFI_CMD_LD_WRITE, MR_DCMD_LD_GET_LIST,
    PCI_CMD_BUS_MASTER, PCI_CMD_MEMORY, PCI_DEVICE_H740P_HARPOON, PCI_VENDOR_LSI,
    PERC_HOST_RESIDUAL_NOTE, PERC_SCAN_BUS_LAST, SCSI_READ_16, SCSI_WRITE_16,
};

fn lab_list_bytes() -> [u8; 8 + 32] {
    let mut buf = [0u8; 40];
    buf[0] = 2;
    buf[8] = 0;
    let ubuntu_blocks = LAB_UBUNTU0_BYTES / 512;
    buf[16..24].copy_from_slice(&ubuntu_blocks.to_le_bytes());
    buf[24] = 1;
    let spare_blocks = LAB_SPARE_BYTES / 512;
    buf[32..40].copy_from_slice(&spare_blocks.to_le_bytes());
    buf
}

#[test]
fn lab_ld_list_picks_the_spare_and_refuses_ubuntu() {
    let buf = lab_list_bytes();
    let list = parse_ld_list(&buf, 512).unwrap();
    assert_eq!(list.count, 2);
    assert_eq!(
        classify_ld_bytes(list.entries[0].size_bytes),
        LdClass::Ubuntu
    );
    assert_eq!(
        classify_ld_bytes(list.entries[1].size_bytes),
        LdClass::Spare
    );
    let pick = pick_spare(&list.entries[..list.count]).unwrap();
    assert_eq!(pick.target_id, 1);
    assert_eq!(pick.size_bytes, LAB_SPARE_BYTES);
    assert!(host_never_prints_iron_perc_ok());
    assert!(PERC_HOST_RESIDUAL_NOTE.contains("skip PERC"));
}

#[test]
fn dcmd_frame_is_the_ld_list_read() {
    let frame = pack_ld_get_list(7, 0x1000, 40);
    assert_eq!(frame[0], MFI_CMD_DCMD);
    assert_eq!(frame[7], 1);
    assert!(frame_is_read(&frame));
    assert_eq!(
        u32::from_le_bytes(frame[0x18..0x1C].try_into().unwrap()),
        MR_DCMD_LD_GET_LIST
    );
    assert!(dcmd_is_allowed(MR_DCMD_LD_GET_LIST));
    assert_eq!(
        u64::from_le_bytes(frame[0x28..0x30].try_into().unwrap()),
        0x1000
    );
}

#[test]
fn iron_scratch_pad_is_ready_and_ioc_init_is_one_mfa() {
    use super::{
        pack_ioc_init_request, pack_ld_get_list_polled, pack_mfa_descriptor, pack_mfi_init_frame,
        pack_rdpq_entry, IRON_FUSION_S0, IRON_FUSION_S1, LD_LIST_FW_BYTES, MFA_REQUEST_FLAGS,
        MFI_CMD_INIT, MFI_CMD_STATUS_POLL, MFI_FRAME_DIR_READ, MFI_FRAME_DIR_WRITE,
        MFI_FRAME_DONT_POST_IN_REPLY_QUEUE, MFI_INBOUND_LOW_QUEUE_PORT, MPI2_FUNCTION_IOC_INIT,
        MPI2_HEADER_VERSION, MPI2_IOC_INIT_BYTES, MPI2_VERSION, MPI2_WHOINIT_HOST_DRIVER,
    };
    assert_eq!(super::fw_state(IRON_FUSION_S0), super::MFI_STATE_READY);
    assert!(!super::fw_state_allows_mailbox(IRON_FUSION_S0));
    assert!(super::fusion_post_is_allowed(IRON_FUSION_S0));
    assert!(!super::fusion_post_is_allowed(super::MFI_STATE_OPERATIONAL));
    assert_eq!(super::fusion_max_cmds(IRON_FUSION_S0), 0x0fed);
    assert_eq!(super::fusion_reply_queues_ventura(IRON_FUSION_S1), 128);
    assert!(super::fusion_rdpq(IRON_FUSION_S1));
    assert_eq!(MFI_INBOUND_LOW_QUEUE_PORT, 0xC0);
    assert_eq!(
        pack_mfa_descriptor(0x20_0000),
        Some(0x20_0000 | MFA_REQUEST_FLAGS)
    );
    let msg = pack_ioc_init_request(0x30_0000, 0x40_0000).unwrap();
    assert_eq!(msg.len(), MPI2_IOC_INIT_BYTES);
    assert_eq!(msg[0x00], MPI2_WHOINIT_HOST_DRIVER);
    assert_eq!(msg[0x02], 0);
    assert_eq!(msg[0x03], MPI2_FUNCTION_IOC_INIT);
    assert_eq!(msg[0x07], 0x01);
    assert_eq!(
        u16::from_le_bytes(msg[0x0C..0x0E].try_into().unwrap()),
        MPI2_VERSION
    );
    assert_eq!(
        u16::from_le_bytes(msg[0x0E..0x10].try_into().unwrap()),
        MPI2_HEADER_VERSION
    );
    assert_eq!(msg[0x16], 12);
    assert_eq!(msg[0x17], 1);
    assert_eq!(u16::from_le_bytes(msg[0x1A..0x1C].try_into().unwrap()), 64);
    assert_eq!(u16::from_le_bytes(msg[0x1C..0x1E].try_into().unwrap()), 16);
    assert_eq!(
        u64::from_le_bytes(msg[0x28..0x30].try_into().unwrap()),
        0x30_0000
    );
    assert_eq!(
        u64::from_le_bytes(msg[0x30..0x38].try_into().unwrap()),
        0x40_0000
    );
    assert!(pack_ioc_init_request(0x1_0000_0000, 0x40_0000).is_none());
    let entry = pack_rdpq_entry(0x50_0000).unwrap();
    assert_eq!(
        u64::from_le_bytes(entry[0..8].try_into().unwrap()),
        0x50_0000
    );
    let init = pack_mfi_init_frame(0x30_0100).unwrap();
    assert_eq!(init[0], MFI_CMD_INIT);
    assert_eq!(init[2], MFI_CMD_STATUS_POLL);
    assert_eq!(init[4], 0, "driver_operations stays 0");
    let flags = u16::from_le_bytes(init[0x10..0x12].try_into().unwrap());
    assert_eq!(flags, MFI_FRAME_DONT_POST_IN_REPLY_QUEUE);
    assert_eq!(flags & MFI_FRAME_DIR_WRITE, 0);
    assert_eq!(
        u32::from_le_bytes(init[0x14..0x18].try_into().unwrap()),
        MPI2_IOC_INIT_BYTES as u32
    );
    let dcmd = pack_ld_get_list_polled(1, 0x60_0000, LD_LIST_FW_BYTES).unwrap();
    assert_eq!(dcmd[2], MFI_CMD_STATUS_POLL);
    let dflags = u16::from_le_bytes(dcmd[0x10..0x12].try_into().unwrap());
    assert_ne!(dflags & MFI_FRAME_DONT_POST_IN_REPLY_QUEUE, 0);
    assert_ne!(dflags & MFI_FRAME_DIR_READ, 0);
    assert_eq!(dflags & MFI_FRAME_DIR_WRITE, 0);
    assert_eq!(LD_LIST_FW_BYTES, 4104);
    assert!(pack_ld_get_list_polled(1, 0x60_0000, 2048).is_none());
    assert!(super::fusion_poll_cycles(2_095_684_400, super::FUSION_POLL_SECS) > 4_000_000_000);
    assert!(!super::adapter_reset_is_allowed());
    assert!(!super::doorbell_transition_is_allowed());
}

#[test]
fn read16_is_one_block_on_the_spare_target() {
    let frame = pack_ld_read16(1, 0, 1, 0x2000, 512).unwrap();
    assert_eq!(frame[0], MFI_CMD_LD_SCSI_IO);
    assert_eq!(frame[4], 1);
    assert!(frame_is_read(&frame));
    assert!(cdb_is_single_read16(&frame[0x20..0x30]));
    assert_eq!(frame[0x20], SCSI_READ_16);
    assert_ne!(frame[0], MFI_CMD_LD_WRITE);
    assert!(pack_ld_read16(1, 0, 2, 0x2000, 512).is_err());
    assert_eq!(
        pack_ld_read16(1, 0, 1, 0x2000, 4096),
        Err(FrameError::Length)
    );
    let mut write = [0u8; 16];
    write[0] = SCSI_WRITE_16;
    write[13] = 1;
    assert!(!cdb_is_single_read16(&write));
}

#[test]
fn two_harpoons_and_a_faulted_fw_stop() {
    assert!(h740p_mini_singleton(
        PCI_VENDOR_LSI,
        PCI_DEVICE_H740P_HARPOON,
        1
    ));
    assert!(!h740p_mini_singleton(
        PCI_VENDOR_LSI,
        PCI_DEVICE_H740P_HARPOON,
        2
    ));
    assert!(!fw_state_allows_mailbox(super::MFI_STATE_FAULT));
    assert!(prop_perc_host_package());
    assert_ne!(M8_PERC_HOST_OK_MARKER, M8_PERC_LUN_OK_MARKER);
    let _ = LdEntry {
        target_id: 0,
        size_bytes: LAB_UBUNTU0_BYTES,
    };
    println!("{M8_PERC_HOST_OK_MARKER}");
}

fn image_header_sector(alt: u64) -> [u8; 512] {
    use crate::raynu_f::gpt::{GPT_HEADER_SIZE_MIN, GPT_REVISION_1_0, GPT_SIGNATURE};
    use crate::raynu_f::tables::crc32;
    let mut hdr = [0u8; 512];
    hdr[0..8].copy_from_slice(GPT_SIGNATURE);
    hdr[8..12].copy_from_slice(&GPT_REVISION_1_0.to_le_bytes());
    hdr[12..16].copy_from_slice(&GPT_HEADER_SIZE_MIN.to_le_bytes());
    hdr[24..32].copy_from_slice(&1u64.to_le_bytes());
    hdr[32..40].copy_from_slice(&alt.to_le_bytes());
    hdr[72..80].copy_from_slice(&2u64.to_le_bytes());
    hdr[80..84].copy_from_slice(&128u32.to_le_bytes());
    hdr[84..88].copy_from_slice(&128u32.to_le_bytes());
    let c = crc32(&hdr[..GPT_HEADER_SIZE_MIN as usize]);
    hdr[16..20].copy_from_slice(&c.to_le_bytes());
    hdr
}

#[test]
fn fwstate_load_is_one_harpoon_and_does_not_bus_master() {
    assert!(fwstate_may_load(1, memory_bar64(0xF000_0000, 0)));
    assert!(!fwstate_may_load(0, memory_bar64(0xF000_0000, 0)));
    assert!(!fwstate_may_load(2, memory_bar64(0xF000_0000, 0)));
    assert!(!fwstate_may_load(1, None));
    let above4g = memory_bar64(0x0000_0004, 0x1).unwrap();
    assert_eq!(above4g, 0x1_0000_0000);
    assert!(fwstate_may_load(1, Some(above4g)));
    assert!(memory_bar64(0x0000_1000, 0).is_none());
    assert!(memory_bar64(0x0000_0001, 0).is_none());
    let enabled = pci_cmd_for_fwstate_load(0);
    assert_eq!(enabled, PCI_CMD_MEMORY);
    assert!(!pci_cmd_newly_bus_master(0, enabled));
    let already = pci_cmd_for_fwstate_load(PCI_CMD_BUS_MASTER | PCI_CMD_MEMORY);
    assert_eq!(already & PCI_CMD_BUS_MASTER, PCI_CMD_BUS_MASTER);
    assert!(!pci_cmd_newly_bus_master(
        PCI_CMD_BUS_MASTER,
        pci_cmd_for_fwstate_load(PCI_CMD_BUS_MASTER)
    ));
    assert!(PERC_SCAN_BUS_LAST >= 0x18);
    assert!(PERC_SCAN_BUS_LAST < 0xFF);
    assert!(PERC_HOST_RESIDUAL_NOTE.contains("no doorbell"));
    assert!(PERC_HOST_RESIDUAL_NOTE.contains("outbound_msg_0"));
    assert!(PERC_HOST_RESIDUAL_NOTE.contains("scratch_pad_0"));
    assert_eq!(super::harpoon_fw_status_offset(), super::MFI_SCRATCH_PAD_0);
    assert!(super::fusion_dma_base_ok(0x1000000));
    assert!(super::fusion_dma_base_ok(0xFFFF_8000));
    assert!(!super::fusion_dma_base_ok(0));
    assert!(!super::fusion_dma_base_ok(0x1_0000_0000));
    assert!(!super::fusion_dma_base_ok(0xFFFF_F000));
    assert_eq!(super::FUSION_DMA_PAGES, 8);
    assert_eq!(
        super::classify_ld_bytes(super::IRON_LD0_BYTES),
        super::LdClass::Ubuntu
    );
    assert_eq!(
        super::classify_ld_bytes(super::IRON_LD1_BYTES),
        super::LdClass::Spare
    );
    assert_eq!(
        super::spare_read_target(super::pick_spare(&[
            super::LdEntry {
                target_id: 0,
                size_bytes: super::IRON_LD0_BYTES,
            },
            super::LdEntry {
                target_id: 1,
                size_bytes: super::IRON_LD1_BYTES,
            },
        ])),
        Some(1)
    );
    assert!(super::spare_read_target(Err(super::PickError::UbuntuOnly)).is_none());
    let rd = super::pack_ld_read16_polled(1, 0, 0x1006000).unwrap();
    assert_eq!(rd[0], super::MFI_CMD_LD_SCSI_IO);
    assert_eq!(rd[1], 32);
    assert_eq!(rd[2], super::MFI_CMD_STATUS_POLL);
    assert_eq!(rd[4], 1);
    assert!(super::cdb_is_single_read16(&rd[0x20..0x30]));
    assert!(super::frame_is_read(&rd));
    let flags = u16::from_le_bytes(rd[0x10..0x12].try_into().unwrap());
    assert_eq!(flags & super::MFI_FRAME_DIR_WRITE, 0);
    assert_ne!(flags & super::MFI_FRAME_DIR_READ, 0);
    assert_ne!(flags & super::MFI_FRAME_DONT_POST_IN_REPLY_QUEUE, 0);
    assert_eq!(
        u64::from_le_bytes(rd[0x18..0x20].try_into().unwrap()),
        0x1006200
    );
    assert_eq!(
        u64::from_le_bytes(rd[0x30..0x38].try_into().unwrap()),
        0x1006000
    );
    assert_eq!(u32::from_le_bytes(rd[0x38..0x3C].try_into().unwrap()), 512);
    assert!(super::pack_ld_read16_polled(1, 0, 0).is_none());
    let last = super::spare_last_lba(super::IRON_LD1_BYTES).unwrap();
    assert!(last > 0);
    let tail = super::pack_ld_read16_polled(1, last, 0x1006000).unwrap();
    assert_eq!(
        u64::from_be_bytes(tail[0x22..0x2A].try_into().unwrap()),
        last
    );
    let wr = super::pack_ld_write16_last_polled(1, super::IRON_LD1_BYTES, 0x1006000).unwrap();
    assert_eq!(wr[0], super::MFI_CMD_LD_SCSI_IO);
    assert_eq!(wr[2], super::MFI_CMD_STATUS_POLL);
    assert!(super::cdb_is_single_write16(&wr[0x20..0x30]));
    assert!(super::frame_is_write(&wr));
    assert!(!super::frame_is_read(&wr));
    assert_eq!(u64::from_be_bytes(wr[0x22..0x2A].try_into().unwrap()), last);
    let cat = last - 1;
    let cat_wr = super::pack_ld_write16_one_polled(1, cat, 0x1006000).unwrap();
    assert_eq!(cat_wr[2], super::MFI_CMD_STATUS_POLL);
    assert_eq!(
        u64::from_be_bytes(cat_wr[0x22..0x2A].try_into().unwrap()),
        cat
    );
    assert!(super::pack_ld_write16_one_polled(1, 0, 0x1006000).is_none());
    let wflags = u16::from_le_bytes(wr[0x10..0x12].try_into().unwrap());
    assert_ne!(wflags & super::MFI_FRAME_DIR_WRITE, 0);
    assert_eq!(wflags & super::MFI_FRAME_DIR_READ, 0);
    assert!(super::pack_ld_write16_last_polled(1, super::IRON_LD0_BYTES, 0x1006000).is_none());
    assert_eq!(
        super::pack_ld_write16(1, 0, 1, 0x1006000, 512),
        Err(super::FrameError::Lba0)
    );
    let sector = super::perc_write_sector();
    assert!(super::perc_write_readback_matches(&sector));
    assert_eq!(&sector[..16], b"RAYNU-SPARE-WR16");
    assert!(sector[16..].iter().all(|b| *b == 0));
    assert!(!super::perc_write_readback_matches(&[0u8; 512]));
    let plan = super::image_copy_plan(super::IRON_LD1_BYTES, super::PERC_IMAGE_BYTES).unwrap();
    assert_eq!(plan.sectors, 16_777_216);
    assert_eq!(plan.chunk_sectors, 8);
    assert!(plan.sectors - 1 < last);
    assert!(super::image_copy_plan(super::IRON_LD0_BYTES, super::PERC_IMAGE_BYTES).is_none());
    assert!(super::image_copy_plan(super::IRON_LD1_BYTES, 512).is_none());
    let image = super::pack_ld_write16_image(super::IRON_LD1_BYTES, 1, 0, 8, 0x1006000).unwrap();
    assert_eq!(image[0], super::MFI_CMD_LD_SCSI_IO);
    assert!(super::frame_is_write(&image));
    assert!(!super::frame_is_read(&image));
    assert_eq!(u64::from_be_bytes(image[0x22..0x2A].try_into().unwrap()), 0);
    assert_eq!(u32::from_be_bytes(image[0x2A..0x2E].try_into().unwrap()), 8);
    assert_eq!(
        u64::from_le_bytes(image[0x18..0x20].try_into().unwrap()),
        0x1006000 + 4096
    );
    assert!(super::pack_ld_write16_image(super::IRON_LD0_BYTES, 1, 0, 1, 0x1006000).is_none());
    assert!(super::pack_ld_write16_image(super::IRON_LD1_BYTES, 1, 1, 8, 0x1006000).is_none());
    let mut peek = [0u8; 1024];
    peek[512..520].copy_from_slice(b"EFI PART");
    assert!(super::gpt_header_is_efi_part(&peek));
    assert!(!super::gpt_header_is_efi_part(&[0u8; 1024]));
    let entry0 = super::image_read_slice(1024, 128, 0).unwrap();
    assert_eq!((entry0.lba, entry0.skip, entry0.take), (2, 0, 128));
    let entry1 = super::image_read_slice(1152, 128, 0).unwrap();
    assert_eq!((entry1.lba, entry1.skip, entry1.take), (2, 128, 128));
    let span0 = super::image_read_slice(400, 200, 0).unwrap();
    assert_eq!((span0.lba, span0.skip, span0.take), (0, 400, 112));
    let span1 = super::image_read_slice(400, 200, 112).unwrap();
    assert_eq!((span1.lba, span1.skip, span1.take), (1, 0, 88));
    assert!(super::image_read_in_window(1024, 128));
    assert!(!super::image_io_in_window(1024, 128));
    assert!(super::image_read_slice(0, 0, 0).is_none());
    assert!(super::image_read_slice(super::PERC_IMAGE_BYTES - 1, 2, 0).is_none());
    let ten = 10_240u64 * 1024 * 1024;
    let place =
        super::place_in_free_tail(super::IRON_LD1_BYTES, super::PERC_IMAGE_BYTES, true, ten)
            .unwrap();
    assert_eq!(place.spare_off, super::PERC_IMAGE_BYTES);
    assert_eq!(place.disk_bytes, ten);
    assert_eq!(
        super::tail_guest_to_lba(place, 0, 512),
        Some(super::PERC_IMAGE_BYTES / 512)
    );
    assert!(super::tail_guest_to_lba(place, 0, 511).is_none());
    assert!(super::tail_guest_to_lba(place, ten, 512).is_none());
    assert!(super::place_in_free_tail(
        super::IRON_LD1_BYTES,
        super::PERC_IMAGE_BYTES,
        true,
        super::PERC_IMAGE_BYTES
    )
    .is_none());
    assert!(
        super::place_in_free_tail(super::IRON_LD1_BYTES, super::PERC_IMAGE_BYTES, false, ten)
            .is_none()
    );
    assert!(super::place_in_free_tail(
        super::DATASTORE_TOO_SMALL_BYTES,
        super::PERC_IMAGE_BYTES,
        true,
        ten
    )
    .is_none());
    let free = super::IRON_LD1_BYTES
        - super::PERC_IMAGE_BYTES
        - super::SPARE_HIGH_RESERVE
        - super::AUDIT_PERSIST_BYTES;
    assert!(
        super::place_in_free_tail(super::IRON_LD1_BYTES, super::PERC_IMAGE_BYTES, true, free)
            .is_some()
    );
    assert!(super::place_in_free_tail(
        super::IRON_LD1_BYTES,
        super::PERC_IMAGE_BYTES,
        true,
        free + 512
    )
    .is_none());
    assert!(super::place_in_free_tail(
        super::IRON_LD1_BYTES,
        super::PERC_IMAGE_BYTES,
        true,
        super::IRON_LD1_BYTES - super::PERC_IMAGE_BYTES
    )
    .is_none());
    let tail_lba = super::PERC_IMAGE_BYTES / 512;
    assert!(super::pack_ld_write16_tail(
        super::IRON_LD1_BYTES,
        1,
        0,
        1,
        0x1006000,
        place.spare_off,
        place.disk_bytes
    )
    .is_none());
    assert!(super::pack_ld_write16_tail(
        super::IRON_LD1_BYTES,
        1,
        tail_lba - 1,
        1,
        0x1006000,
        place.spare_off,
        place.disk_bytes
    )
    .is_none());
    let packed = super::pack_ld_write16_tail(
        super::IRON_LD1_BYTES,
        1,
        tail_lba,
        1,
        0x1006000,
        place.spare_off,
        place.disk_bytes,
    )
    .unwrap();
    assert!(super::pack_ld_write16_tail(
        super::IRON_LD1_BYTES,
        1,
        tail_lba,
        super::PERC_IMAGE_CHUNK_SECTORS,
        0x1006000,
        place.spare_off,
        place.disk_bytes,
    )
    .is_some());
    assert!(super::pack_ld_write16_tail(
        super::IRON_LD1_BYTES,
        1,
        tail_lba + 1,
        super::PERC_IMAGE_CHUNK_SECTORS,
        0x1006000,
        place.spare_off,
        place.disk_bytes,
    )
    .is_some());
    assert!(super::pack_ld_write16_tail(
        super::IRON_LD1_BYTES,
        1,
        tail_lba,
        super::LIBRARY_WRITE_SECTORS,
        0x1006000,
        place.spare_off,
        place.disk_bytes,
    )
    .is_some());
    assert!(super::pack_ld_write16_tail(
        super::IRON_LD1_BYTES,
        1,
        tail_lba + 1,
        super::LIBRARY_WRITE_SECTORS,
        0x1006000,
        place.spare_off,
        place.disk_bytes,
    )
    .is_some());
    assert_eq!(
        u64::from_be_bytes(packed[0x22..0x2A].try_into().unwrap()),
        tail_lba
    );
    assert!(super::pack_ld_write16_tail(
        super::DATASTORE_TOO_SMALL_BYTES,
        1,
        tail_lba,
        1,
        0x1006000,
        place.spare_off,
        place.disk_bytes
    )
    .is_none());
    let guest0 = super::image_guest_read_slice(ten, super::PERC_IMAGE_BYTES, 0, 512, 0).unwrap();
    assert_eq!(guest0.lba, tail_lba);
    assert!(
        super::image_guest_read_slice(ten, 0, 0, 512, 0).is_none()
            || super::image_guest_read_slice(ten, 0, 0, 512, 0)
                .unwrap()
                .lba
                == 0
    );
    assert!(super::image_guest_read_slice(
        super::PERC_IMAGE_BYTES,
        super::PERC_IMAGE_BYTES / 2,
        0,
        512,
        0
    )
    .is_none());
    let alt = (super::PERC_IMAGE_BYTES / 512) - 1;
    let lba1 = image_header_sector(alt);
    assert_eq!(super::image_backup_lba(&lba1), Some(alt));
    assert!(super::image_backup_lba(&[0u8; 512]).is_none());
    assert!(super::image_backup_lba(&image_header_sector(1)).is_none());
    assert!(super::image_backup_lba(&image_header_sector(super::PERC_IMAGE_BYTES / 512)).is_none());
    assert!(super::image_backup_is_efi_part(b"EFI PART"));
    assert!(!super::image_backup_is_efi_part(&[0u8; 8]));
    assert!(!super::perc_image_boot_latched());
    assert!(super::spare_virtio_offered(512, false));
    assert!(super::spare_virtio_offered(3_169_417_691_136, false));
    assert!(!super::spare_virtio_offered(3_169_417_691_136, true));
    assert!(!super::spare_virtio_offered(511, false));
    assert!(!super::spare_virtio_offered(0, true));
    assert_eq!(super::perc_spare_bytes(), 0);
    let mut scratch = [0u8; 512];
    assert!(!super::perc_spare_read(0, &mut scratch));
    assert!(super::fusion_post_is_allowed(super::IRON_FUSION_S0));
    assert!(!super::fusion_post_is_allowed(super::MFI_STATE_OPERATIONAL));
    assert!(!super::fusion_post_is_allowed(super::MFI_STATE_FAULT));
    assert!(!super::doorbell_transition_is_allowed());
    assert!(super::fusion_regs_look_unmapped(0, 0, 0, 0));
    assert!(super::h740p_mini_subsys(0x1028, 0x1fcd));
    assert!(super::h740p_mini_subsys(0x1028, 0x1fcf));
    assert!(!super::h740p_mini_subsys(0x1028, 0x1fc9));
    assert!(!super::h740p_mini_subsys(0x1028, 0x1fcb));
}

#[test]
fn perc_io_chunk_steps_64k_then_4k_then_sector() {
    let big = super::PERC_GUEST_XFER_MAX;
    let mid = super::PERC_IMAGE_CHUNK_BYTES as usize;
    assert_eq!(big, 64 * 1024);
    assert_eq!(mid, 4096);
    assert_eq!(super::perc_io_chunk(0, big, big), big);
    assert_eq!(super::perc_io_chunk(128, big, big), big);
    assert_eq!(super::perc_io_chunk(8, big, big), mid);
    assert_eq!(super::perc_io_chunk(1, big, big), 512);
    assert_eq!(super::perc_io_chunk(0, big, mid), mid);
    assert_eq!(super::perc_io_chunk(0, mid, big), mid);
    assert_eq!(super::perc_io_chunk(0, 512, big), 512);
    assert_eq!(super::perc_io_chunk(0, 1000, big), 0);
    assert_eq!(super::perc_io_chunk(0, 0, big), 0);
}

#[test]
fn pack_ld_read16_chunk_is_a_read_of_one_4k_or_64k() {
    let one = super::pack_ld_read16_chunk(1, 7, 1, 0x1006000).unwrap();
    assert!(super::frame_is_read(&one));
    assert!(!super::frame_is_write(&one));
    assert_eq!(one[0], super::MFI_CMD_LD_SCSI_IO);
    assert_eq!(one[0x20], super::SCSI_READ_16);
    assert_eq!(u32::from_le_bytes(one[0x38..0x3C].try_into().unwrap()), 512);
    let four =
        super::pack_ld_read16_chunk(1, 16, super::PERC_IMAGE_CHUNK_SECTORS, 0x1006000).unwrap();
    assert_eq!(
        u32::from_le_bytes(four[0x38..0x3C].try_into().unwrap()),
        super::PERC_IMAGE_CHUNK_BYTES
    );
    assert!(
        super::pack_ld_read16_chunk(1, 1, super::PERC_IMAGE_CHUNK_SECTORS, 0x1006000).is_some()
    );
    let big = super::pack_ld_read16_chunk(1, 256, super::LIBRARY_WRITE_SECTORS, 0x2000000).unwrap();
    assert!(super::frame_is_read(&big));
    assert_eq!(
        u32::from_le_bytes(big[0x38..0x3C].try_into().unwrap()),
        super::PERC_GUEST_XFER_MAX as u32
    );
    assert_eq!(
        u64::from_le_bytes(big[0x18..0x20].try_into().unwrap()),
        0x2000000 + 65536
    );
    assert!(super::pack_ld_read16_chunk(1, 64, super::LIBRARY_WRITE_SECTORS, 0x2000000).is_some());
    assert!(super::pack_ld_read16_chunk(1, 0, 2, 0x1006000).is_some());
    assert!(super::pack_ld_read16_chunk(1, 0, 1, 0).is_none());
}

#[test]
fn perc_io_chunk_var_takes_any_512_multiple_up_to_max() {
    let big = super::PERC_GUEST_XFER_MAX;
    let mid = super::PERC_IMAGE_CHUNK_BYTES as usize;
    assert_eq!(super::perc_io_chunk_var(512, big), 512);
    assert_eq!(super::perc_io_chunk_var(1536, big), 1536);
    assert_eq!(super::perc_io_chunk_var(16 * 1024, big), 16 * 1024);
    assert_eq!(super::perc_io_chunk_var(62 * 1024, big), 62 * 1024);
    assert_eq!(super::perc_io_chunk_var(big, big), big);
    assert_eq!(super::perc_io_chunk_var(big + 512, big), big);
    assert_eq!(super::perc_io_chunk_var(big, mid), mid);
    assert_eq!(super::perc_io_chunk_var(1536, mid), 1536);
    assert_eq!(super::perc_io_chunk_var(1000, big), 0);
    assert_eq!(super::perc_io_chunk_var(0, big), 0);
    assert_eq!(super::perc_io_chunk_var(512, 256), 0);
    assert_eq!(
        super::FUSION_DMA_PAGES - 6,
        2,
        "LD DMA page is the last two fusion pages"
    );
}

#[test]
fn pack_ld_read16_and_write16_tail_accept_variable_blocks() {
    let ten = 10_240u64 * 1024 * 1024;
    let place =
        super::place_in_free_tail(super::IRON_LD1_BYTES, super::PERC_IMAGE_BYTES, true, ten)
            .unwrap();
    let tail_lba = super::PERC_IMAGE_BYTES / 512;
    for blocks in [1u32, 3, 17, 64, 124, 128] {
        let rd = super::pack_ld_read16_chunk(1, 7, blocks, 0x2000000).unwrap();
        assert!(super::frame_is_read(&rd));
        assert_eq!(
            u32::from_le_bytes(rd[0x38..0x3C].try_into().unwrap()),
            blocks * 512
        );
        assert_eq!(u64::from_be_bytes(rd[0x22..0x2A].try_into().unwrap()), 7);
        let wr = super::pack_ld_write16_tail(
            super::IRON_LD1_BYTES,
            1,
            tail_lba + 1,
            blocks,
            0x2000000,
            place.spare_off,
            place.disk_bytes,
        )
        .unwrap();
        assert!(super::frame_is_write(&wr));
        assert_eq!(
            u32::from_be_bytes(wr[0x2A..0x2E].try_into().unwrap()),
            blocks
        );
    }
    assert!(super::pack_ld_read16_chunk(1, 0, 0, 0x1006000).is_none());
    assert!(super::pack_ld_read16_chunk(1, 0, 129, 0x2000000).is_none());
    assert!(super::pack_ld_write16_tail(
        super::IRON_LD1_BYTES,
        1,
        tail_lba,
        0,
        0x1006000,
        place.spare_off,
        place.disk_bytes,
    )
    .is_none());
    assert!(super::pack_ld_write16_tail(
        super::IRON_LD1_BYTES,
        1,
        tail_lba,
        129,
        0x2000000,
        place.spare_off,
        place.disk_bytes,
    )
    .is_none());
    let last = tail_lba + (ten / 512) - 1;
    assert!(super::pack_ld_write16_tail(
        super::IRON_LD1_BYTES,
        1,
        last,
        2,
        0x1006000,
        place.spare_off,
        place.disk_bytes,
    )
    .is_none());
    assert!(super::pack_ld_write16_tail(
        super::DATASTORE_TOO_SMALL_BYTES,
        1,
        tail_lba,
        3,
        0x1006000,
        place.spare_off,
        place.disk_bytes,
    )
    .is_none());
    assert!(super::pack_ld_write16_tail(
        super::IRON_LD1_BYTES,
        1,
        0,
        3,
        0x1006000,
        place.spare_off,
        place.disk_bytes,
    )
    .is_none());
}

#[test]
fn sync_cache10_is_not_a_write() {
    let f = super::pack_ld_sync_cache10_polled(1, 0x1006000).unwrap();
    assert_eq!(f[0], super::MFI_CMD_LD_SCSI_IO);
    assert_eq!(f[2], super::MFI_CMD_STATUS_POLL);
    assert_eq!(f[4], 1);
    assert_eq!(f[6], 10);
    assert_eq!(f[7], 0);
    assert!(super::cdb_is_sync_cache10(&f[0x20..0x30]));
    assert!(!super::frame_is_write(&f));
    assert!(!super::frame_is_read(&f));
    assert!(!super::cdb_is_single_write16(&f[0x20..0x30]));
    let flags = u16::from_le_bytes(f[0x10..0x12].try_into().unwrap());
    assert_eq!(flags & super::MFI_FRAME_DIR_WRITE, 0);
    assert_eq!(flags & super::MFI_FRAME_DIR_READ, 0);
    assert_ne!(flags & super::MFI_FRAME_DONT_POST_IN_REPLY_QUEUE, 0);
    assert_eq!(u32::from_le_bytes(f[0x14..0x18].try_into().unwrap()), 0);
    assert_eq!(
        u64::from_le_bytes(f[0x18..0x20].try_into().unwrap()),
        0x1006000
    );
    assert!(super::classify_ld_bytes(super::IRON_LD1_BYTES) == super::LdClass::Spare);
    assert!(super::classify_ld_bytes(super::IRON_LD0_BYTES) == super::LdClass::Ubuntu);
    assert!(super::pack_ld_sync_cache10_polled(1, 0).is_none());
    assert!(!super::perc_image_flush());
}

#[test]
fn p3a_pool_claim_harvest_timeout_and_fences() {
    super::perc_async_test_disarm();
    super::perc_async_test_arm();
    assert_eq!(super::MFI_POOL_SLOTS, 32);
    assert_eq!(super::MFI_POOL_PAGES_PER_SLOT, 18);
    assert_eq!(super::MFI_POOL_TOTAL_PAGES, 576);
    let spare = super::PERC_IMAGE_BYTES;
    let disk = 1024 * 1024;
    let mut tokens = [super::PercToken { slot: 0, gen: 0 }; 32];
    for i in 0..32 {
        tokens[i] = super::perc_async_submit_read(spare, disk, (i as u64) * 512, 512).expect("claim");
    }
    assert_eq!(
        super::perc_async_submit_read(spare, disk, 0, 512),
        Err(super::PercSubmitErr::Full)
    );
    // Out-of-order harvest: finish slot 7 before slot 0.
    super::perc_async_test_complete(tokens[7].slot, true);
    assert_eq!(
        super::perc_async_poll(tokens[7]),
        super::PercPoll::Done { ok: true }
    );
    assert!(super::perc_async_finish_and_release(tokens[7], None));
    assert_eq!(
        super::perc_async_poll(tokens[0]),
        super::PercPoll::Pending
    );
    // Stale token cannot release the reused slot.
    let reused = super::perc_async_submit_read(spare, disk, 0, 512).expect("reuse");
    assert_ne!(reused.gen, tokens[7].gen);
    assert!(!super::perc_async_finish_and_release(tokens[7], None));
    super::perc_async_test_complete(reused.slot, true);
    assert!(super::perc_async_finish_and_release(reused, None));

    // Timeout quarantine: status stays 0xFF, slot is not reused.
    super::perc_async_test_timeout(tokens[1].slot);
    assert_eq!(super::perc_async_poll(tokens[1]), super::PercPoll::TimedOut);
    assert_eq!(super::perc_async_test_slot_state(tokens[1].slot), 2);
    assert!(!super::perc_async_finish_and_release(tokens[1], None));
    assert_eq!(super::perc_async_test_slot_state(tokens[1].slot), 2);
    super::perc_async_test_complete(tokens[1].slot, true);
    super::perc_async_reap_orphans();
    assert_eq!(super::perc_async_test_slot_state(tokens[1].slot), 0);

    // LBA 0 write and a span past the disk are refused.
    assert_eq!(
        super::perc_async_submit_write(0, super::PERC_IMAGE_BYTES, 0, &[0u8; 512]),
        Err(super::PercSubmitErr::BadRange)
    );
    assert_eq!(
        super::perc_async_submit_read(spare, disk, disk, 512),
        Err(super::PercSubmitErr::BadRange)
    );
    assert_eq!(super::perc_async_test_doorbell_writes(), 0);
    assert!(super::perc_async_test_port_c0_writes() >= 32);
    assert_eq!(super::MFI_DOORBELL, 0);
    assert_eq!(super::MFI_INBOUND_LOW_QUEUE_PORT, 0xC0);

    for t in tokens {
        if super::perc_async_poll(t) == super::PercPoll::Pending {
            super::perc_async_test_complete(t.slot, true);
            let _ = super::perc_async_finish_and_release(t, None);
        }
    }
    super::perc_async_test_disarm();
}

#[test]
fn p3a_release_zero_copy_and_window_write_chunks() {
    super::perc_async_test_disarm();
    super::perc_async_test_arm();
    let spare = super::PERC_IMAGE_BYTES;
    let disk_bytes = 64 * 1024;
    let token = super::perc_async_submit_write_with(spare, disk_bytes, 512, 512, |dst| {
        dst.fill(0x5A);
        true
    })
    .expect("write_with");
    super::perc_async_test_complete(token.slot, true);
    assert!(super::perc_async_finish_with(token, |_| true));
    assert!(!super::perc_async_finish_and_release(token, None));
    assert_eq!(super::perc_async_test_free_count(), 32);

    let read = super::perc_async_submit_read(spare, disk_bytes, 512, 512).expect("read");
    super::perc_async_test_complete(read.slot, true);
    let mut saw = 0usize;
    assert!(super::perc_async_finish_with(read, |src| {
        saw = src.len();
        true
    }));
    assert_eq!(saw, 512);

    let timed = super::perc_async_submit_read(spare, disk_bytes, 1024, 512).expect("timed");
    super::perc_async_orphan(timed);
    super::perc_async_test_timeout(timed.slot);
    assert_eq!(super::perc_async_poll(timed), super::PercPoll::TimedOut);
    super::perc_async_test_complete(timed.slot, true);
    super::perc_async_reap_orphans();
    assert_eq!(super::perc_async_test_orphan_count(), 0);
    assert_eq!(super::perc_async_test_slot_state(timed.slot), 0);
    assert_eq!(super::perc_async_test_free_count(), 32);

    let mut backing = vec![0u8; 16 * 1024];
    super::perc_async_test_set_backing(&mut backing);
    super::perc_async_test_set_extent(0, super::PERC_IMAGE_BYTES);
    super::perc_async_test_auto_complete(true);
    let payload = vec![0x3Cu8; 8192];
    assert_eq!(super::perc_pool_sync_write(4096, &payload), Some(true));
    assert_eq!(&backing[4096..4096 + 16], &[0x3C; 16]);
    assert_eq!(backing[4096 + 8191], 0x3C);
    super::perc_async_test_disarm();
}

#[test]
fn p3a_stale_token_and_window_write_shapes() {
    super::perc_async_test_disarm();
    super::perc_async_test_arm();
    let spare = super::PERC_IMAGE_BYTES;
    let disk_bytes = 64 * 1024;
    let first = super::perc_async_submit_read(spare, disk_bytes, 512, 512).expect("first");
    super::perc_async_test_complete(first.slot, true);
    assert!(super::perc_async_finish_and_release(first, None));
    let second = super::perc_async_submit_read(spare, disk_bytes, 1024, 512).expect("reclaim");
    assert_eq!(second.slot, first.slot);
    assert_ne!(second.gen, first.gen);
    super::perc_async_orphan(first);
    assert!(!super::perc_async_finish_and_release(first, None));
    assert_eq!(super::perc_async_test_orphan_count(), 0);
    assert_eq!(super::perc_async_test_slot_state(second.slot), 1);
    super::perc_async_test_complete(second.slot, true);
    assert!(super::perc_async_finish_and_release(second, None));
    assert_eq!(super::perc_async_test_free_count(), 32);

    assert_eq!(
        super::perc_async_submit_write(0, super::PERC_IMAGE_BYTES, 4096, &[0u8; 1536]),
        Err(super::PercSubmitErr::BadRange)
    );
    assert_eq!(
        super::perc_async_submit_write(0, super::PERC_IMAGE_BYTES, 512, &[0u8; 4096]),
        Err(super::PercSubmitErr::BadRange)
    );
    assert_eq!(super::perc_async_test_free_count(), 32);

    let mut backing = vec![0u8; 16 * 1024];
    super::perc_async_test_set_backing(&mut backing);
    super::perc_async_test_set_extent(0, super::PERC_IMAGE_BYTES);
    super::perc_async_test_auto_complete(true);
    let unaligned = vec![0xA5u8; 4096];
    assert_eq!(super::perc_pool_sync_write(512, &unaligned), Some(true));
    assert!(backing[512..512 + 4096].iter().all(|&b| b == 0xA5));
    let odd = vec![0x5Cu8; 5120];
    assert_eq!(super::perc_pool_sync_write(4096, &odd), Some(true));
    assert!(backing[4096..4096 + 5120].iter().all(|&b| b == 0x5C));
    super::perc_async_test_disarm();
}

#[test]
fn p3a_mfi_context_is_unique_per_slot() {
    for slot in 0..32usize {
        let mut frame = [0xFFu8; 64];
        super::mfi_pool::stamp_mfi_context(&mut frame, slot);
        let ctx = u32::from_le_bytes(frame[0x08..0x0C].try_into().unwrap());
        assert_eq!(ctx, (slot as u32) + 1);
        assert_ne!(ctx, 0);
        assert_eq!(&frame[0x0C..0x10], &[0, 0, 0, 0]);
    }
}
