//! RayNu-F handle / protocol database (UEFI 2.10 §7.3).
//!
//! Pillar: [Z] · Proven Core: **outside** (ADR-016)
//!
//! A fixed table of `(handle, guid, interface)` triples. Handles are opaque
//! tagged values, never guest pointers, so a stray dereference faults loudly.
//! This is what lets a real loader find `BlockIo` / `SimpleFileSystem` the
//! architected way instead of us guessing at its internals.
//!
//! Not implemented (honest): driver binding / `ConnectController`, protocol
//! notify registration, and the by-child / by-driver `OpenProtocol`
//! bookkeeping (we accept and ignore agent/controller handles).

/// `EFI_GUID` as raw little-endian bytes (Data1 LE, Data2 LE, Data3 LE, Data4).
pub type Guid = [u8; 16];

/// `EFI_GRAPHICS_OUTPUT_PROTOCOL_GUID` {9042A9DE-23DC-4A38-96FB-7ADED080516A}.
pub const GUID_GOP: Guid = [
    0xDE, 0xA9, 0x42, 0x90, 0xDC, 0x23, 0x38, 0x4A, 0x96, 0xFB, 0x7A, 0xDE, 0xD0, 0x80, 0x51, 0x6A,
];
/// `EFI_CONSOLE_OUT_DEVICE_GUID` {D3B36F2C-D551-11D4-9A46-0090273FC14D}.
pub const GUID_CONSOLE_OUT_DEVICE: Guid = [
    0x2C, 0x6F, 0xB3, 0xD3, 0x51, 0xD5, 0xD4, 0x11, 0x9A, 0x46, 0x00, 0x90, 0x27, 0x3F, 0xC1, 0x4D,
];

/// `EFI_DISK_IO_PROTOCOL_GUID` {CE345171-BA0B-11D2-8E4F-00A0C969723B}.
pub const GUID_DISK_IO: Guid = [
    0x71, 0x51, 0x34, 0xCE, 0x0B, 0xBA, 0xD2, 0x11, 0x8E, 0x4F, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B,
];
/// `EFI_BLOCK_IO_PROTOCOL_GUID` {964E5B21-6459-11D2-8E39-00A0C969723B}.
pub const GUID_BLOCK_IO: Guid = [
    0x21, 0x5B, 0x4E, 0x96, 0x59, 0x64, 0xD2, 0x11, 0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B,
];
/// `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL_GUID` {964E5B22-6459-11D2-8E39-00A0C969723B}.
pub const GUID_SIMPLE_FILE_SYSTEM: Guid = [
    0x22, 0x5B, 0x4E, 0x96, 0x59, 0x64, 0xD2, 0x11, 0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B,
];
/// `EFI_LOADED_IMAGE_PROTOCOL_GUID` {5B1B31A1-9562-11D2-8E3F-00A0C969723B}.
pub const GUID_LOADED_IMAGE: Guid = [
    0xA1, 0x31, 0x1B, 0x5B, 0x62, 0x95, 0xD2, 0x11, 0x8E, 0x3F, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B,
];
/// `EFI_DEVICE_PATH_PROTOCOL_GUID` {09576E91-6D3F-11D2-8E39-00A0C969723B}.
pub const GUID_DEVICE_PATH: Guid = [
    0x91, 0x6E, 0x57, 0x09, 0x3F, 0x6D, 0xD2, 0x11, 0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B,
];

/// `EFI_LOAD_FILE2_PROTOCOL_GUID` {4006C0C1-FCB3-403E-996D-4A6C8724E06D}.
/// GRUB installs this (with a vendor device path) so the Linux EFI stub can
/// fetch the initrd; the kernel then calls GRUB's `LoadFile` directly,
/// guest-to-guest — we only need to hold the handle and answer
/// `LocateDevicePath`.
pub const GUID_LOAD_FILE2: Guid = [
    0xC1, 0xC0, 0x06, 0x40, 0xB3, 0xFC, 0x3E, 0x40, 0x99, 0x6D, 0x4A, 0x6C, 0x87, 0x24, 0xE0, 0x6D,
];
/// `LINUX_EFI_INITRD_MEDIA_GUID` {5568E427-68FC-4F3D-AC74-CA555231CC68}.
/// Media/Vendor node on GRUB's initrd `LoadFile2` handle. The stub's
/// `LocateDevicePath` walks this, then calls `LoadFile` with the remainder.
pub const LINUX_EFI_INITRD_MEDIA_GUID: Guid = [
    0x27, 0xE4, 0x68, 0x55, 0xFC, 0x68, 0x3D, 0x4F, 0xAC, 0x74, 0xCA, 0x55, 0x52, 0x31, 0xCC, 0x68,
];

/// Handles RayNu-F publishes. Tagged like the console handles in `tables.rs`.
pub const HANDLE_CD: u64 = 0x5246_0000_0000_0020;
/// Whole-disk BlockIo (`MEDIA_LOGICAL_PARTITION=0`). Device path must be a
/// Hardware/Vendor node, **not** Media/HardDrive — GRUB `efidisk` skips
/// HD/CDROM nodes as partition children (nested `3492ebc`: `disk `,gpt2'`).
pub const HANDLE_DISK: u64 = 0x5246_0000_0000_0021;
/// Handle for the image `LoadImage` staged (F5).
pub const HANDLE_IMAGE: u64 = 0x5246_0000_0000_0022;
/// ESP of the install disk. Device path is the whole-disk vendor node plus
/// a Media/HardDrive node, so GRUB names it `hd0,gpt1` instead of reading
/// `\EFI\ubuntu` from LBA 0 of the raw disk.
pub const HANDLE_ESP: u64 = 0x5246_0000_0000_0023;
/// First handle minted for a guest `InstallMultipleProtocolInterfaces` with
/// `*Handle == NULL` (GRUB's initrd `LoadFile2` handle is the first).
pub const HANDLE_DYNAMIC_BASE: u64 = 0x5246_0000_0000_0100;
/// Dynamic handles we will mint before saying `EFI_OUT_OF_RESOURCES`.
pub const MAX_DYNAMIC_HANDLES: u64 = 0x100;

/// `EFI_LOADED_IMAGE_PROTOCOL` field offsets (x64) and size.
pub const LOADED_IMAGE_REVISION_OFF: usize = 0x00;
pub const LOADED_IMAGE_PARENT_OFF: usize = 0x08;
pub const LOADED_IMAGE_SYSTEM_TABLE_OFF: usize = 0x10;
pub const LOADED_IMAGE_DEVICE_HANDLE_OFF: usize = 0x18;
pub const LOADED_IMAGE_FILE_PATH_OFF: usize = 0x20;
pub const LOADED_IMAGE_RESERVED_OFF: usize = 0x28;
pub const LOADED_IMAGE_LOAD_OPTIONS_SIZE_OFF: usize = 0x30;
pub const LOADED_IMAGE_LOAD_OPTIONS_OFF: usize = 0x38;
pub const LOADED_IMAGE_IMAGE_BASE_OFF: usize = 0x40;
pub const LOADED_IMAGE_IMAGE_SIZE_OFF: usize = 0x48;
pub const LOADED_IMAGE_IMAGE_CODE_TYPE_OFF: usize = 0x50;
pub const LOADED_IMAGE_IMAGE_DATA_TYPE_OFF: usize = 0x54;
pub const LOADED_IMAGE_UNLOAD_OFF: usize = 0x58;
pub const LOADED_IMAGE_SIZE: usize = 0x60;
/// `EFI_LOADED_IMAGE_PROTOCOL_REVISION`.
pub const LOADED_IMAGE_REVISION: u32 = 0x1000;

/// A well-formed device path for the CD: a Media/CD-ROM node followed by the
/// End node. A loader reads `LoadedImage->DeviceHandle` and its device path to
/// find the volume it booted from, so a NULL here would strand it.
/// Media Device Path (type 4) / CD-ROM (subtype 2), length 0x18:
/// header(4) + BootEntry u32 + PartitionStart u64 + PartitionSize u64.
pub const DP_TYPE_MEDIA: u8 = 0x04;
pub const DP_SUBTYPE_CDROM: u8 = 0x02;
/// Media / Vendor (subtype 3). Header (4) + GUID (16). The Linux initrd
/// device path is this node plus End.
pub const DP_SUBTYPE_VENDOR_MEDIA: u8 = 0x03;
/// Media / File Path (subtype 4). Header (4) + NUL-terminated CHAR16 path.
/// This is `EFI_LOADED_IMAGE_PROTOCOL.FilePath`, not the device's path.
pub const DP_SUBTYPE_FILEPATH: u8 = 0x04;
/// Media / HardDrive (subtype 1), length 0x2A (UEFI 2.10 Table 10-12):
/// header(4) + PartitionNumber u32 + PartitionStart u64 + PartitionSize u64
/// + Signature[16] + MBRType u8 + SignatureType u8.
pub const DP_SUBTYPE_HD: u8 = 0x01;
/// Hardware Device Path (type 1) / Vendor (subtype 4), length 20:
/// header(4) + GUID[16] (UEFI 2.10 Table 10-3).
pub const DP_TYPE_HARDWARE: u8 = 0x01;
pub const DP_SUBTYPE_PCI: u8 = 0x01;
pub const DP_SUBTYPE_VENDOR: u8 = 0x04;
pub const DP_VENDOR_LEN: usize = 0x14;
/// ACPI Device Path (type 2) / ACPI (subtype 1), length 12:
/// header(4) + HID u32 + UID u32 (UEFI 2.10 §10.3.4).
pub const DP_TYPE_ACPI: u8 = 0x02;
pub const DP_SUBTYPE_ACPI: u8 = 0x01;
/// ACPI / `_ADR` (subtype 3), length 8: header(4) + ADR u32.
pub const DP_SUBTYPE_ACPI_ADR: u8 = 0x03;
pub const DP_ACPI_LEN: usize = 12;
pub const DP_ACPI_ADR_LEN: usize = 8;
/// `EISA_PNP_ID(0x0A03)` — `PNP0A03` PCI Root Bridge.
pub const DP_ACPI_HID_PCI_ROOT: u32 = 0x0A03_41D0;
/// Messaging Device Path (type 3).
pub const DP_TYPE_MESSAGING: u8 = 0x03;
pub const DP_SUBTYPE_ATAPI: u8 = 0x01;
pub const DP_SUBTYPE_NVME: u8 = 0x17;
pub const DP_ATAPI_LEN: usize = 8;
pub const DP_NVME_LEN: usize = 16;
/// Hardware / PCI node, length 6: header(4) + Function + Device
/// (UEFI 2.10 Table 10.3.2.1).
pub const DP_PCI_LEN: usize = 6;
/// `ACPI / PCI / ATAPI / End`.
pub const WIN_CD_DEVICE_PATH_BYTES: usize = DP_ACPI_LEN + DP_PCI_LEN + DP_ATAPI_LEN + DP_END_LEN;
/// `ACPI / PCI / NVMe / End`.
pub const WIN_NVME_DEVICE_PATH_BYTES: usize = DP_ACPI_LEN + DP_PCI_LEN + DP_NVME_LEN + DP_END_LEN;
/// `ACPI / PCI / NVMe / HD(GPT) / End`.
pub const WIN_NVME_HD_DEVICE_PATH_BYTES: usize =
    DP_ACPI_LEN + DP_PCI_LEN + DP_NVME_LEN + DP_HD_LEN + DP_END_LEN;
/// `ACPI / PCI / ACPI_ADR / End`.
pub const GOP_DEVICE_PATH_BYTES: usize = DP_ACPI_LEN + DP_PCI_LEN + DP_ACPI_ADR_LEN + DP_END_LEN;
/// GOP display `_ADR` used by the Windows path (`0x80010100`).
pub const GOP_DISPLAY_ADR: u32 = 0x8001_0100;
pub const DP_TYPE_END: u8 = 0x7F;
pub const DP_SUBTYPE_END_ENTIRE: u8 = 0xFF;
pub const DP_CDROM_LEN: usize = 0x18;
pub const DP_HD_LEN: usize = 0x2A;
pub const DP_END_LEN: usize = 0x04;
pub const CD_DEVICE_PATH_BYTES: usize = DP_CDROM_LEN + DP_END_LEN;
pub const HD_DEVICE_PATH_BYTES: usize = DP_HD_LEN + DP_END_LEN;
pub const WHOLE_DISK_DEVICE_PATH_BYTES: usize = DP_VENDOR_LEN + DP_END_LEN;
/// Vendor node + HardDrive node + End. Longer than the firmware image slot.
pub const ESP_DEVICE_PATH_BYTES: usize = DP_VENDOR_LEN + DP_HD_LEN + DP_END_LEN;
/// RayNu-F whole-disk vendor GUID `{52464E55-00F7-11D2-BA4B-5241594E5546}`
/// (`RFNU` + F7 + `RAYNUF`). Distinguishes `HANDLE_DISK` from a CDROM /
/// HardDrive *partition* node so GRUB `efidisk` names the disk `hd0`.
pub const GUID_RAYNU_F_DISK: Guid = [
    0x55, 0x4E, 0x46, 0x52, 0xF7, 0x00, 0xD2, 0x11, 0xBA, 0x4B, 0x52, 0x41, 0x59, 0x4E, 0x55, 0x46,
];
/// RayNu-F whole-CD vendor GUID `{52464E55-00C4-11D2-BA4B-5241594E5546}`
/// (`RFNU` + C4 + `RAYNUF`). Distinct from [`GUID_RAYNU_F_DISK`] so
/// `HANDLE_CD` and `HANDLE_DISK` never collide in GRUB `efidisk`.
pub const GUID_RAYNU_F_CD: Guid = [
    0x55, 0x4E, 0x46, 0x52, 0xC4, 0x00, 0xD2, 0x11, 0xBA, 0x4B, 0x52, 0x41, 0x59, 0x4E, 0x55, 0x46,
];
/// Firmware image slot is the max of CD (0x1C) and HD (0x2E) paths.
pub const DEVICE_PATH_BYTES: usize = HD_DEVICE_PATH_BYTES;
/// GPT (UEFI `MBRType`).
pub const DP_MBR_TYPE_GPT: u8 = 0x02;
/// GUID signature (UEFI `SignatureType`).
pub const DP_SIG_TYPE_GUID: u8 = 0x02;

/// Serialize the CD device path (`boot_entry`, and the El Torito extent in
/// 2048-byte CD blocks). The End node stays at [`DP_CDROM_LEN`]; extra bytes
/// in the (HD-sized) slot are left zero so existing CD encodings stay
/// byte-exact through the End node.
pub fn encode_cd_device_path(
    boot_entry: u32,
    partition_start: u64,
    partition_size: u64,
    out: &mut [u8; DEVICE_PATH_BYTES],
) {
    for b in out.iter_mut() {
        *b = 0;
    }
    out[0] = DP_TYPE_MEDIA;
    out[1] = DP_SUBTYPE_CDROM;
    out[2..4].copy_from_slice(&(DP_CDROM_LEN as u16).to_le_bytes());
    out[4..8].copy_from_slice(&boot_entry.to_le_bytes());
    out[8..16].copy_from_slice(&partition_start.to_le_bytes());
    out[16..24].copy_from_slice(&partition_size.to_le_bytes());
    out[DP_CDROM_LEN] = DP_TYPE_END;
    out[DP_CDROM_LEN + 1] = DP_SUBTYPE_END_ENTIRE;
    out[DP_CDROM_LEN + 2..DP_CDROM_LEN + 4]
        .copy_from_slice(&(DP_END_LEN as u16).to_le_bytes());
}

/// Serialize a GPT HardDrive device path (Media/HardDrive + End).
/// `signature` is the partition unique GUID. Byte-exact vs UEFI 2.10.
///
/// Do **not** install this on [`HANDLE_DISK`]. That handle's BlockIo is the
/// whole disk (`MEDIA_LOGICAL_PARTITION=0`). GRUB `efidisk` treats a
/// Media/HardDrive node as a partition child and skips it unless a parent
/// whole-disk handle exists. Nested `3492ebc` then printed
/// `disk `,gpt2' not found` / `grub rescue>`. Keep this encoder for tests
/// and a future partition handle.
pub fn encode_hd_device_path(
    partition_number: u32,
    start_lba: u64,
    size_lba: u64,
    signature: [u8; 16],
    out: &mut [u8; DEVICE_PATH_BYTES],
) {
    for b in out.iter_mut() {
        *b = 0;
    }
    out[0] = DP_TYPE_MEDIA;
    out[1] = DP_SUBTYPE_HD;
    out[2..4].copy_from_slice(&(DP_HD_LEN as u16).to_le_bytes());
    out[4..8].copy_from_slice(&partition_number.to_le_bytes());
    out[8..16].copy_from_slice(&start_lba.to_le_bytes());
    out[16..24].copy_from_slice(&size_lba.to_le_bytes());
    out[24..40].copy_from_slice(&signature);
    out[40] = DP_MBR_TYPE_GPT;
    out[41] = DP_SIG_TYPE_GUID;
    out[DP_HD_LEN] = DP_TYPE_END;
    out[DP_HD_LEN + 1] = DP_SUBTYPE_END_ENTIRE;
    out[DP_HD_LEN + 2..DP_HD_LEN + 4].copy_from_slice(&(DP_END_LEN as u16).to_le_bytes());
}

/// Whole-disk device path for [`HANDLE_DISK`]: Hardware/Vendor + End Entire.
/// Extra bytes in the HD-sized slot stay zero (same as the CD encoding).
pub fn encode_whole_disk_device_path(out: &mut [u8; DEVICE_PATH_BYTES]) {
    for b in out.iter_mut() {
        *b = 0;
    }
    out[0] = DP_TYPE_HARDWARE;
    out[1] = DP_SUBTYPE_VENDOR;
    out[2..4].copy_from_slice(&(DP_VENDOR_LEN as u16).to_le_bytes());
    out[4..20].copy_from_slice(&GUID_RAYNU_F_DISK);
    out[DP_VENDOR_LEN] = DP_TYPE_END;
    out[DP_VENDOR_LEN + 1] = DP_SUBTYPE_END_ENTIRE;
    out[DP_VENDOR_LEN + 2..DP_VENDOR_LEN + 4]
        .copy_from_slice(&(DP_END_LEN as u16).to_le_bytes());
}

/// Whole-CD device path for [`HANDLE_CD`] on a library ISO: Hardware/Vendor
/// + End Entire. `HANDLE_CD` publishes a whole-CD `BlockIo`
/// (`LogicalPartition = false`). A bare Media/CDROM node is a GRUB
/// `efidisk` partition child, so `LoadedImage->DeviceHandle` would not
/// yield `(cd0)` and `prefix` / `cmdpath` stay empty.
pub fn encode_whole_cd_device_path(out: &mut [u8; DEVICE_PATH_BYTES]) {
    for b in out.iter_mut() {
        *b = 0;
    }
    out[0] = DP_TYPE_HARDWARE;
    out[1] = DP_SUBTYPE_VENDOR;
    out[2..4].copy_from_slice(&(DP_VENDOR_LEN as u16).to_le_bytes());
    out[4..20].copy_from_slice(&GUID_RAYNU_F_CD);
    out[DP_VENDOR_LEN] = DP_TYPE_END;
    out[DP_VENDOR_LEN + 1] = DP_SUBTYPE_END_ENTIRE;
    out[DP_VENDOR_LEN + 2..DP_VENDOR_LEN + 4]
        .copy_from_slice(&(DP_END_LEN as u16).to_le_bytes());
}

/// ESP device path: the whole-disk vendor node, then Media/HardDrive, then End.
///
/// GRUB `efidisk` treats a path that ends in HardDrive as a partition and
/// links it to the disk whose path is the prefix (`hd0` + `hd0,gpt1`).
/// `\EFI\ubuntu\grub.cfg` lives on that partition, not at LBA 0.
/// Returns the number of bytes written, or `None` when `out` is short.
pub fn encode_esp_device_path(
    partition_number: u32,
    start_lba: u64,
    size_lba: u64,
    signature: [u8; 16],
    out: &mut [u8],
) -> Option<usize> {
    if out.len() < ESP_DEVICE_PATH_BYTES {
        return None;
    }
    for b in out[..ESP_DEVICE_PATH_BYTES].iter_mut() {
        *b = 0;
    }
    out[0] = DP_TYPE_HARDWARE;
    out[1] = DP_SUBTYPE_VENDOR;
    out[2..4].copy_from_slice(&(DP_VENDOR_LEN as u16).to_le_bytes());
    out[4..20].copy_from_slice(&GUID_RAYNU_F_DISK);
    let hd = DP_VENDOR_LEN;
    out[hd] = DP_TYPE_MEDIA;
    out[hd + 1] = DP_SUBTYPE_HD;
    out[hd + 2..hd + 4].copy_from_slice(&(DP_HD_LEN as u16).to_le_bytes());
    out[hd + 4..hd + 8].copy_from_slice(&partition_number.to_le_bytes());
    out[hd + 8..hd + 16].copy_from_slice(&start_lba.to_le_bytes());
    out[hd + 16..hd + 24].copy_from_slice(&size_lba.to_le_bytes());
    out[hd + 24..hd + 40].copy_from_slice(&signature);
    out[hd + 40] = DP_MBR_TYPE_GPT;
    out[hd + 41] = DP_SIG_TYPE_GUID;
    let end = hd + DP_HD_LEN;
    out[end] = DP_TYPE_END;
    out[end + 1] = DP_SUBTYPE_END_ENTIRE;
    out[end + 2..end + 4].copy_from_slice(&(DP_END_LEN as u16).to_le_bytes());
    Some(ESP_DEVICE_PATH_BYTES)
}

/// Media/FilePath node + End Entire for an ASCII `\` path (no trailing NUL).
///
/// `LoadedImage.FilePath` is this node alone. Shim's `DevicePathToStr`
/// joins every node with `/` and then uses that string as a directory
/// prefix. A CDROM node in front becomes `CDROM(...)/\EFI\BOOT\...`, and
/// the `grubx64.efi` open is not a FAT path (`8822dbfa`).
///
/// Returns the number of bytes written, or `None` when `out` is short.
pub fn encode_filepath_device_path(ascii: &[u8], out: &mut [u8]) -> Option<usize> {
    let chars = ascii.len().checked_add(1)?;
    let node_len = 4usize.checked_add(chars.checked_mul(2)?)?;
    let total = node_len.checked_add(DP_END_LEN)?;
    if node_len > u16::MAX as usize || out.len() < total {
        return None;
    }
    for b in out[..total].iter_mut() {
        *b = 0;
    }
    out[0] = DP_TYPE_MEDIA;
    out[1] = DP_SUBTYPE_FILEPATH;
    out[2..4].copy_from_slice(&(node_len as u16).to_le_bytes());
    for (i, &c) in ascii.iter().enumerate() {
        out[4 + i * 2] = c;
    }
    out[node_len] = DP_TYPE_END;
    out[node_len + 1] = DP_SUBTYPE_END_ENTIRE;
    out[node_len + 2..node_len + 4].copy_from_slice(&(DP_END_LEN as u16).to_le_bytes());
    Some(total)
}

fn write_acpi_root(out: &mut [u8]) {
    out[0] = DP_TYPE_ACPI;
    out[1] = DP_SUBTYPE_ACPI;
    out[2..4].copy_from_slice(&(DP_ACPI_LEN as u16).to_le_bytes());
    out[4..8].copy_from_slice(&DP_ACPI_HID_PCI_ROOT.to_le_bytes());
    out[8..12].copy_from_slice(&0u32.to_le_bytes());
}

fn write_pci(out: &mut [u8], fun: u8, dev: u8) {
    out[0] = DP_TYPE_HARDWARE;
    out[1] = DP_SUBTYPE_PCI;
    out[2..4].copy_from_slice(&(DP_PCI_LEN as u16).to_le_bytes());
    // UEFI 2.10 Table 10.3.2.1: Function then Device.
    out[4] = fun;
    out[5] = dev;
}

fn write_end(out: &mut [u8]) {
    out[0] = DP_TYPE_END;
    out[1] = DP_SUBTYPE_END_ENTIRE;
    out[2..4].copy_from_slice(&(DP_END_LEN as u16).to_le_bytes());
}

/// `ACPI(PNP0A03, 0) / PCI(fun, dev) / ATAPI(pri, slave, lun) / End`.
/// Zero-fills `out`. Returns `None` when `out` is shorter than 30 bytes.
pub fn encode_win_cd_device_path(
    dev: u8,
    fun: u8,
    primary_secondary: u8,
    slave_master: u8,
    lun: u16,
    out: &mut [u8],
) -> Option<usize> {
    if out.len() < WIN_CD_DEVICE_PATH_BYTES {
        return None;
    }
    for b in out.iter_mut() {
        *b = 0;
    }
    write_acpi_root(&mut out[..DP_ACPI_LEN]);
    let pci = DP_ACPI_LEN;
    write_pci(&mut out[pci..pci + DP_PCI_LEN], fun, dev);
    let atapi = pci + DP_PCI_LEN;
    out[atapi] = DP_TYPE_MESSAGING;
    out[atapi + 1] = DP_SUBTYPE_ATAPI;
    out[atapi + 2..atapi + 4].copy_from_slice(&(DP_ATAPI_LEN as u16).to_le_bytes());
    out[atapi + 4] = primary_secondary;
    out[atapi + 5] = slave_master;
    out[atapi + 6..atapi + 8].copy_from_slice(&lun.to_le_bytes());
    write_end(&mut out[atapi + DP_ATAPI_LEN..]);
    Some(WIN_CD_DEVICE_PATH_BYTES)
}

/// `ACPI(PNP0A03, 0) / PCI(fun, dev) / NVMe(nsid, eui64) / End`.
/// Zero-fills `out`. Returns `None` when `out` is shorter than 38 bytes.
pub fn encode_win_nvme_device_path(
    dev: u8,
    fun: u8,
    nsid: u32,
    eui64: u64,
    out: &mut [u8],
) -> Option<usize> {
    if out.len() < WIN_NVME_DEVICE_PATH_BYTES {
        return None;
    }
    for b in out.iter_mut() {
        *b = 0;
    }
    write_acpi_root(&mut out[..DP_ACPI_LEN]);
    let pci = DP_ACPI_LEN;
    write_pci(&mut out[pci..pci + DP_PCI_LEN], fun, dev);
    let nvme = pci + DP_PCI_LEN;
    out[nvme] = DP_TYPE_MESSAGING;
    out[nvme + 1] = DP_SUBTYPE_NVME;
    out[nvme + 2..nvme + 4].copy_from_slice(&(DP_NVME_LEN as u16).to_le_bytes());
    out[nvme + 4..nvme + 8].copy_from_slice(&nsid.to_le_bytes());
    out[nvme + 8..nvme + 16].copy_from_slice(&eui64.to_le_bytes());
    write_end(&mut out[nvme + DP_NVME_LEN..]);
    Some(WIN_NVME_DEVICE_PATH_BYTES)
}

/// `ACPI(PNP0A03, 0) / PCI(fun, dev) / NVMe(nsid, eui64) / HD(GPT) / End`.
/// Zero-fills `out`. Returns `None` when `out` is shorter than 80 bytes.
pub fn encode_win_nvme_hd_device_path(
    dev: u8,
    fun: u8,
    nsid: u32,
    eui64: u64,
    partition_number: u32,
    start_lba: u64,
    size_lba: u64,
    signature: [u8; 16],
    out: &mut [u8],
) -> Option<usize> {
    if out.len() < WIN_NVME_HD_DEVICE_PATH_BYTES {
        return None;
    }
    for b in out.iter_mut() {
        *b = 0;
    }
    write_acpi_root(&mut out[..DP_ACPI_LEN]);
    let pci = DP_ACPI_LEN;
    write_pci(&mut out[pci..pci + DP_PCI_LEN], fun, dev);
    let nvme = pci + DP_PCI_LEN;
    out[nvme] = DP_TYPE_MESSAGING;
    out[nvme + 1] = DP_SUBTYPE_NVME;
    out[nvme + 2..nvme + 4].copy_from_slice(&(DP_NVME_LEN as u16).to_le_bytes());
    out[nvme + 4..nvme + 8].copy_from_slice(&nsid.to_le_bytes());
    out[nvme + 8..nvme + 16].copy_from_slice(&eui64.to_le_bytes());
    let hd = nvme + DP_NVME_LEN;
    out[hd] = DP_TYPE_MEDIA;
    out[hd + 1] = DP_SUBTYPE_HD;
    out[hd + 2..hd + 4].copy_from_slice(&(DP_HD_LEN as u16).to_le_bytes());
    out[hd + 4..hd + 8].copy_from_slice(&partition_number.to_le_bytes());
    out[hd + 8..hd + 16].copy_from_slice(&start_lba.to_le_bytes());
    out[hd + 16..hd + 24].copy_from_slice(&size_lba.to_le_bytes());
    out[hd + 24..hd + 40].copy_from_slice(&signature);
    out[hd + 40] = DP_MBR_TYPE_GPT;
    out[hd + 41] = DP_SIG_TYPE_GUID;
    write_end(&mut out[hd + DP_HD_LEN..]);
    Some(WIN_NVME_HD_DEVICE_PATH_BYTES)
}

/// `ACPI(PNP0A03, 0) / PCI(fun, dev) / ACPI_ADR(adr) / End`.
/// Zero-fills `out`. Returns `None` when `out` is shorter than 30 bytes.
pub fn encode_gop_device_path(dev: u8, fun: u8, adr: u32, out: &mut [u8]) -> Option<usize> {
    if out.len() < GOP_DEVICE_PATH_BYTES {
        return None;
    }
    for b in out.iter_mut() {
        *b = 0;
    }
    write_acpi_root(&mut out[..DP_ACPI_LEN]);
    let pci = DP_ACPI_LEN;
    write_pci(&mut out[pci..pci + DP_PCI_LEN], fun, dev);
    let adr_off = pci + DP_PCI_LEN;
    out[adr_off] = DP_TYPE_ACPI;
    out[adr_off + 1] = DP_SUBTYPE_ACPI_ADR;
    out[adr_off + 2..adr_off + 4].copy_from_slice(&(DP_ACPI_ADR_LEN as u16).to_le_bytes());
    out[adr_off + 4..adr_off + 8].copy_from_slice(&adr.to_le_bytes());
    write_end(&mut out[adr_off + DP_ACPI_ADR_LEN..]);
    Some(GOP_DEVICE_PATH_BYTES)
}

/// Walk `path` looking for a Media/HardDrive or Media/CDROM node. GRUB
/// `efidisk` skips those handles as partition children (needs a parent).
pub fn device_path_is_grub_partition_child(path: &[u8]) -> bool {
    let mut off = 0usize;
    while off + 4 <= path.len() {
        let ty = path[off];
        let sub = path[off + 1];
        let len = u16::from_le_bytes([path[off + 2], path[off + 3]]) as usize;
        if len < 4 || off + len > path.len() {
            break;
        }
        if ty == DP_TYPE_MEDIA && (sub == DP_SUBTYPE_HD || sub == DP_SUBTYPE_CDROM) {
            return true;
        }
        if ty == DP_TYPE_END {
            break;
        }
        off += len;
    }
    false
}

/// `EFI_LOCATE_SEARCH_TYPE`.
pub const ALL_HANDLES: u32 = 0;
pub const BY_REGISTER_NOTIFY: u32 = 1;
pub const BY_PROTOCOL: u32 = 2;

/// Table capacity (2 devices × a few protocols, plus loader installs).
pub const PROTOCOL_SLOTS: usize = 64;
/// Max handles a `LocateHandle` result can hold.
pub const MAX_HANDLES: usize = 16;

pub const EFI_SUCCESS: u64 = 0;
pub const EFI_INVALID_PARAMETER: u64 = 0x8000_0000_0000_0002;
pub const EFI_UNSUPPORTED: u64 = 0x8000_0000_0000_0003;
pub const EFI_BUFFER_TOO_SMALL: u64 = 0x8000_0000_0000_0005;
pub const EFI_NOT_FOUND: u64 = 0x8000_0000_0000_000E;
pub const EFI_OUT_OF_RESOURCES: u64 = 0x8000_0000_0000_0009;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    used: bool,
    handle: u64,
    guid: Guid,
    interface: u64,
}

const EMPTY: Entry = Entry {
    used: false,
    handle: 0,
    guid: [0; 16],
    interface: 0,
};

/// Fixed protocol database.
#[derive(Clone)]
pub struct Protocols {
    slots: [Entry; PROTOCOL_SLOTS],
    /// Dynamic handles minted so far (see [`HANDLE_DYNAMIC_BASE`]).
    minted: u64,
}

impl Protocols {
    pub const fn new() -> Self {
        Protocols {
            slots: [EMPTY; PROTOCOL_SLOTS],
            minted: 0,
        }
    }

    /// Mint a fresh, never-before-used handle for a guest install with
    /// `*Handle == NULL`. Tagged and never a guest pointer.
    pub fn new_handle(&mut self) -> Option<u64> {
        if self.minted >= MAX_DYNAMIC_HANDLES {
            return None;
        }
        let h = HANDLE_DYNAMIC_BASE + self.minted;
        self.minted += 1;
        Some(h)
    }

    /// Remove `guid` from `handle` if `interface` matches what is installed
    /// (UEFI `UninstallProtocolInterface`). `EFI_NOT_FOUND` otherwise.
    pub fn uninstall(&mut self, handle: u64, guid: &Guid, interface: u64) -> u64 {
        for s in self.slots.iter_mut() {
            if s.used && s.handle == handle && &s.guid == guid {
                if s.interface != interface {
                    return EFI_NOT_FOUND;
                }
                *s = EMPTY;
                return EFI_SUCCESS;
            }
        }
        EFI_NOT_FOUND
    }

    /// Drop every protocol on `handle`. Used when a disk-boot retry
    /// replaces extra GPT partition handles minted on the previous attempt.
    pub fn uninstall_handle(&mut self, handle: u64) {
        if handle == 0 {
            return;
        }
        for s in self.slots.iter_mut() {
            if s.used && s.handle == handle {
                *s = EMPTY;
            }
        }
    }

    /// Whether `handle` has at least one protocol (i.e. still exists).
    pub fn handle_exists(&self, handle: u64) -> bool {
        self.slots.iter().any(|s| s.used && s.handle == handle)
    }

    /// GOP and the console-out device tag, both on the existing ConOut handle.
    pub fn install_gop(&mut self, gop: u64, con_out: u64) -> bool {
        self.install(super::tables::HANDLE_CONOUT, GUID_GOP, gop) == EFI_SUCCESS
            && self.install(super::tables::HANDLE_CONOUT, GUID_CONSOLE_OUT_DEVICE, con_out)
                == EFI_SUCCESS
    }

    /// Publish `guid` on `handle` pointing at `interface`. Replaces an
    /// existing (handle, guid) pair.
    pub fn install(&mut self, handle: u64, guid: Guid, interface: u64) -> u64 {
        if handle == 0 || interface == 0 {
            return EFI_INVALID_PARAMETER;
        }
        for s in self.slots.iter_mut() {
            if s.used && s.handle == handle && s.guid == guid {
                s.interface = interface;
                return EFI_SUCCESS;
            }
        }
        for s in self.slots.iter_mut() {
            if !s.used {
                *s = Entry {
                    used: true,
                    handle,
                    guid,
                    interface,
                };
                return EFI_SUCCESS;
            }
        }
        EFI_OUT_OF_RESOURCES
    }

    /// `HandleProtocol` / `OpenProtocol` lookup.
    pub fn interface_for(&self, handle: u64, guid: &Guid) -> Option<u64> {
        self.slots
            .iter()
            .find(|s| s.used && s.handle == handle && &s.guid == guid)
            .map(|s| s.interface)
    }

    /// First interface published for `guid` on any handle (`LocateProtocol`).
    pub fn first_interface(&self, guid: &Guid) -> Option<u64> {
        self.slots
            .iter()
            .find(|s| s.used && &s.guid == guid)
            .map(|s| s.interface)
    }

    /// Handles matching a search. Returns how many were written to `out`.
    pub fn locate(&self, search: u32, guid: Option<&Guid>, out: &mut [u64; MAX_HANDLES]) -> usize {
        let mut n = 0usize;
        for s in self.slots.iter().filter(|s| s.used) {
            let hit = match search {
                ALL_HANDLES => true,
                BY_PROTOCOL => guid.map_or(false, |g| &s.guid == g),
                _ => false,
            };
            if !hit {
                continue;
            }
            if out[..n].contains(&s.handle) {
                continue; // one entry per handle
            }
            if n == MAX_HANDLES {
                break;
            }
            out[n] = s.handle;
            n += 1;
        }
        n
    }

    /// Protocols published on `handle`.
    pub fn count_on_handle(&self, handle: u64) -> usize {
        self.slots
            .iter()
            .filter(|s| s.used && s.handle == handle)
            .count()
    }
}
