//! M8.7 PERC mailbox, host slice (outside Proven Core).
//!
//! Pillar: [Z] [D]
//! Proven Core: **outside** (ADR-002 / ADR-018). Do not touch VMX/EPT.
//! VERIFICATION: L1 host tests (frame bytes + size fence).
//!
//! Layout follows Linux `drivers/scsi/megaraid/megaraid_sas.h` (v6.12):
//! `megasas_dcmd_frame`, `megasas_pthru_frame`, `MR_LD_LIST`, `MFI_STATE_*`.
//! Device `1000:0016` is `PCI_DEVICE_ID_LSI_HARPOON` (PERC H740P Mini).
//!
//! This slice packs frames, chooses the spare logical disk, and on the EFI
//! loads the Fusion scratch pads for the one H740P Mini. `outbound_msg_0` is
//! printed because iron `2dd2b412` showed it as zero; it is not the Harpoon
//! status word. Iron `22ce3728` read scratch pad 0 as `0xb73c0fed` (READY,
//! max commands 4077). Iron `83ae471e` printed the same READY line and then
//! `perc ioc skip above4g`: the BSS static was not a 4 KiB address below
//! 4 GiB, and scratch pad 1 still has 64-bit DMA clear. This EFI takes eight
//! pages from the post-EBS frame pool (iron `phys=0x1000000`) and posts from
//! there. When the state nibble is READY and scratch pad 1 asks for RDPQ, the
//! EFI posts one IOC init and, only if that status is 0, one
//! `MR_DCMD_LD_GET_LIST`. Iron `7577f934` returned both statuses `0x00`:
//! target 0 is UBUNTU0 (`429496467456` bytes) and target 1 is RAYNU-SPARE
//! (`3169417691136` bytes, `pick=1`). This EFI then posts one READ(16) of
//! LBA 0 and, only if that status is 0, one READ(16) of the last LBA.
//! Both are one 512-byte block, spare only. If both return 0, this EFI
//! posts one WRITE(16) of the spare's last LBA, then reads that LBA back.
//! The payload is 16 bytes `RAYNU-SPARE-WR16` and 496 zeros. LBA 0 is not
//! written. A non-zero status or a mismatch does not retry. Until the
//! 8 GiB image is the install disk, the spare is still offered as a
//! read-only virtio-blk at `00:04.0`. Iron `40ec12fc` booted GRUB from
//! that image, then initramfs mounted read-only `vdc2` (same UUID as
//! `vda2`) and the journal replay failed. A hand mount of `vda2` came
//! up read-write. This EFI hides `00:04.0` once that latch is set.
//! Every post is a
//! single 64-bit store to the low inbound queue port (`0xC0`). It does
//! not ring the doorbell, and it does not change
//! [`crate::mgmt::durable_lun::pick_durable_lun`].
//! The boot disk stays the Toshiba until an image copy latches. Iron
//! `0739edd0` copied the 8 GiB Toshiba window (`perc copy done`,
//! `perc copy gpt ok`) and the guest then stopped at `gpt_err=1`: the GPT
//! walker reads 128-byte entries, and a 512-only window was a short read.
//! This EFI serves those byte ranges. When the spare already has a GPT
//! header whose backup sector is `EFI PART`, it prints
//! `boot: perc copy skip present` and does not rewrite the 8 GiB. Otherwise
//! it copies after a USB peek shows `EFI PART`. It is not `setup-disk` and
//! it does not touch UBUNTU0. The mailbox probe still does not write LBA 0.
//! `RAYNU-V-M8-PERC-LUN-OK` prints only after a guest read of the read-only
//! virtio device succeeds. `RAYNU-V-M8-PERC-WRITE-OK` prints only after the
//! last-LBA readback matches. `RAYNU-V-M8-PERC-BOOT-OK` prints only after
//! the guest starts from the copied image. All three use `write_line_nowait`
//! because Linux earlycon hushes `write_line`. Host/CI never print them.
//! Iron `40ec12fc` printed the boot marker at StartImage. Login did not
//! follow: initramfs chose read-only `vdc2`. This EFI hides that device
//! when the image latch is set. Login is still open.

/// Iron COM2 close: a READ of RAYNU-SPARE lived, and the LD was attached.
/// Host/CI/nested must never print this.
pub const M8_PERC_LUN_OK_MARKER: &str = "RAYNU-V-M8-PERC-LUN-OK";

/// Iron COM2 close: one WRITE(16) of the spare's last LBA read back the
/// lab signature. Host/CI/nested must never print this. LBA 0 is not this write.
pub const M8_PERC_WRITE_OK_MARKER: &str = "RAYNU-V-M8-PERC-WRITE-OK";

/// Iron COM2 close: the guest started from the 8 GiB image on RAYNU-SPARE.
/// Host/CI/nested must never print this. Packed until COM2 shows it.
pub const M8_PERC_BOOT_OK_MARKER: &str = "RAYNU-V-M8-PERC-BOOT-OK";

/// First 16 bytes of the one mailbox sector this image may write. The other 496 are zero.
pub const PERC_WRITE_SIG: [u8; 16] = *b"RAYNU-SPARE-WR16";

/// Bytes copied from the Toshiba guest window. Same size as
/// [`crate::mgmt::durable_lun::DURABLE_LUN_GUEST_USB_BYTES`].
pub const PERC_IMAGE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Sectors per image WRITE(16). Eight sectors is 4096 bytes, which fits
/// in the LD DMA page with 32 bytes of sense. USB still splits below this.
pub const PERC_IMAGE_CHUNK_SECTORS: u32 = 8;
pub const PERC_IMAGE_CHUNK_BYTES: u32 = PERC_IMAGE_CHUNK_SECTORS * 512;
/// One library POST. 64 KiB, so the PERC command matches the HTTPS body.
pub const LIBRARY_WRITE_SECTORS: u32 = 128;
/// Largest guest or library SCSI payload. Same 64 KiB as one library POST.
/// The 17-page library DMA buffer holds this plus 32 bytes of sense.
pub const PERC_GUEST_XFER_MAX: usize = (LIBRARY_WRITE_SECTORS as usize) * 512;
pub const LIBRARY_DMA_PAGES: u64 = 17;
/// COM2 heartbeat. One line per 64 MiB of the 8 GiB image.
pub const PERC_IMAGE_HEARTBEAT_SECTORS: u64 = (64 * 1024 * 1024) / 512;

const _: () = assert!(PERC_IMAGE_BYTES == crate::mgmt::durable_lun::DURABLE_LUN_GUEST_USB_BYTES);
const _: () = assert!(PERC_GUEST_XFER_MAX == 64 * 1024);
const _: () = assert!(LIBRARY_DMA_PAGES * 4096 >= (PERC_GUEST_XFER_MAX as u64) + 32);

/// Host/CI: frames pack, the size fence keeps UBUNTU0, and reset stays forbidden.
pub const M8_PERC_HOST_OK_MARKER: &str = "RAYNU-V-M8-PERC-HOST-OK";

/// Spare virtio backing. Zero until both host READs return status 0.
/// Host tests leave these at zero. The guest read path is UEFI-only.
static PERC_SPARE_BAR: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static PERC_SPARE_BYTES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static PERC_SPARE_DATA: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// 17 frame-pool pages for one 64 KiB library WRITE(16) plus sense.
static PERC_LIB_DATA: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static PERC_SPARE_FRAME: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static PERC_SPARE_TARGET: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
static PERC_SPARE_GUEST_OK: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
/// Set when LBA 1 of the spare reads back `EFI PART` after the image copy.
/// Cleared at the start of every fusion post. Host tests never set it.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
static PERC_IMAGE_GPT_OK: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
/// Set inside [`perc_spare_arm`] only after the spare bytes are stored and
/// [`PERC_IMAGE_GPT_OK`] is set. Install-disk I/O follows this latch.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
static PERC_IMAGE_BOOT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
static PERC_IMAGE_BOOT_TEST: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Bytes of the armed read-only spare. Zero when the host READs did not both
/// return status 0, and always zero in host tests.
pub fn perc_spare_bytes() -> u64 {
    PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire)
}

/// Write one or more 512-byte sectors to the armed spare. LBA 0 is refused.
/// Host and QEMU return false. Caller holds no `disk_store` lock.
/// PercLock is taken and released for each sector.
pub fn perc_spare_write(lba: u64, buf: &[u8]) -> bool {
    if buf.is_empty() || buf.len() % 512 != 0 {
        return false;
    }
    let mut off = 0usize;
    while off < buf.len() {
        let mut sector = [0u8; 512];
        sector.copy_from_slice(&buf[off..off + 512]);
        if !perc_spare_write_sector(lba + (off as u64 / 512), &sector) {
            return false;
        }
        off += 512;
    }
    true
}

/// Write one 512-byte sector. PercLock covers this sector only.
pub fn perc_spare_write_sector(lba: u64, sector: &[u8; 512]) -> bool {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        perc_spare_write_one_uefi(lba, sector)
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = (lba, sector);
        false
    }
}

/// Multi-sector WRITE(16) of the armed spare. Up to 64 KiB per command.
/// LBA 0 is refused. No per-sector readback. Host and QEMU return false.
/// PercLock is taken once for the whole buffer.
pub fn perc_spare_write_bulk(lba: u64, buf: &[u8]) -> bool {
    if buf.is_empty() || buf.len() % 512 != 0 || lba == 0 {
        return false;
    }
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        perc_spare_write_bulk_uefi(lba, buf)
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = (lba, buf);
        false
    }
}

/// One or more 512-byte sectors from the armed spare. Never a WRITE.
/// Host and QEMU return false. The iron marker prints on the first success.
pub fn perc_spare_read(lba: u64, buf: &mut [u8]) -> bool {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        perc_spare_read_uefi(lba, buf)
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = (lba, buf);
        false
    }
}

/// Result of one clone chunk copy. `Busy` is transient MFI pool backpressure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloneChunkOutcome {
    Copied,
    Busy,
    Failed,
}

/// True when install-disk I/O should use the copied 8 GiB image on the spare.
/// Host and QEMU stay false unless a host test sets the latch.
/// `00:04.0` does not use this latch.
pub fn perc_image_boot_latched() -> bool {
    #[cfg(test)]
    {
        PERC_IMAGE_BOOT_TEST.load(core::sync::atomic::Ordering::Acquire)
    }
    #[cfg(all(not(test), target_os = "uefi", feature = "uefi-bin"))]
    {
        PERC_IMAGE_BOOT.load(core::sync::atomic::Ordering::Acquire)
    }
    #[cfg(all(not(test), not(all(target_os = "uefi", feature = "uefi-bin"))))]
    {
        false
    }
}

#[cfg(test)]
pub fn set_perc_image_boot_latched_for_test(on: bool) {
    PERC_IMAGE_BOOT_TEST.store(on, core::sync::atomic::Ordering::Release);
}

/// Whole-spare virtio (`00:04.0` / `vdc`) stays hidden once the 8 GiB image
/// is the install disk. That second view shares the Alpine UUID and is
/// read-only, so initramfs cannot replay the ext4 journal. The install
/// disk remains, and it is read-write through the image latch.
pub fn spare_virtio_offered(spare_bytes: u64, image_latched: bool) -> bool {
    spare_bytes >= 512 && !image_latched
}

/// Read the latched image. Offsets outside the 8 GiB window fail.
/// Host and QEMU return false.
///
/// When the P3-A pool is armed, the MFA post holds `PercLock` only for the
/// inbound-port store and the status poll runs lock-free. A full or unarmed
/// pool falls back to the single-frame path, which still holds `PercLock`
/// across the poll.
pub fn perc_image_read(off: u64, buf: &mut [u8]) -> bool {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        if let Some(ok) = mfi_pool::perc_pool_sync_read(off, buf) {
            return ok;
        }
    }
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        perc_image_read_uefi(off, buf)
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = (off, buf);
        false
    }
}

/// Remember the 64 KiB library DMA page. Host tests leave it at zero.
pub fn perc_library_dma_store(phys: u64) {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    PERC_LIB_DATA.store(phys, core::sync::atomic::Ordering::Release);
}

/// Write one library chunk. `off` is the offset within the ISO.
/// 64 KiB uses the library DMA pages. Smaller chunks use the 4 KiB IO page.
/// Host and QEMU return false.
pub fn perc_library_write(off: u64, buf: &[u8]) -> bool {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        perc_library_write_uefi(off, buf)
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = (off, buf);
        false
    }
}

/// Write the latched image. Aligned runs post 64 KiB or 4 KiB, not one
/// sector. Offsets outside the window fail. Host and QEMU return false.
pub fn perc_image_write(off: u64, buf: &[u8]) -> bool {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        if let Some(ok) = mfi_pool::perc_pool_sync_write(off, buf) {
            return ok;
        }
    }
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        perc_image_write_uefi(off, buf)
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = (off, buf);
        false
    }
}

/// Flush the attached spare LD cache. Does not require the 8 GiB image latch.
/// Host and QEMU return false.
pub fn perc_spare_flush() -> bool {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        perc_spare_flush_uefi()
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        false
    }
}

/// Flush the latched spare LD's cache. Host and QEMU return false.
/// The virtio status byte is written only after this returns.
pub fn perc_image_flush() -> bool {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        perc_image_flush_uefi()
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        false
    }
}

/// Iron boot marker. Prints only when the image latch is set, and only from
/// the disk-boot path. Host and QEMU do not print it.
pub fn perc_note_disk_boot() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        if PERC_IMAGE_BOOT.load(core::sync::atomic::Ordering::Acquire) {
            crate::boot::serial::write_line_nowait(M8_PERC_BOOT_OK_MARKER);
        }
    }
}

/// Honesty: a firmware-state load is not a doorbell and not the iron marker.
pub const PERC_HOST_RESIDUAL_NOTE: &str =
    "residual: M8.7 Harpoon status is scratch_pad_0; outbound_msg_0 is the xscale register; READY nibble posts one IOC init and one LD list to inbound_low_queue_port; DMA is eight frame-pool pages below 4GiB; READ(16) of LBA 0 then the last LBA on the spare only; one WRITE(16) of that last LBA then a readback; mailbox probe LBA 0 is not written; read-only virtio 00:04.0 after both status 0; not iron RAYNU-V-M8-PERC-LUN-OK until a guest read; not iron RAYNU-V-M8-PERC-WRITE-OK until readback matches; not iron RAYNU-V-M8-PERC-BOOT-OK until the copied image boots; image copy of 8GiB onto spare LBA 0 lived on 0739edd0 then gpt_err=1; 40ec12fc skipped the copy and started GRUB from the image; a hand mount of vda2 recovered r/w; 00:04.0 hides when that latch is set; login still open; no doorbell; durable_lun still skip PERC; QEMU has no H740P; do not format UBUNTU0; do not setup-disk";

/// 64-byte MFI frame (`MEGAMFI_FRAME_SIZE`).
pub const MFI_FRAME_BYTES: usize = 64;

pub const MFI_CMD_INIT: u8 = 0x00;
pub const MFI_CMD_LD_READ: u8 = 0x01;
pub const MFI_CMD_LD_WRITE: u8 = 0x02;
pub const MFI_CMD_LD_SCSI_IO: u8 = 0x03;
pub const MFI_CMD_DCMD: u8 = 0x05;

pub const MFI_FRAME_SGL64: u16 = 0x0002;
pub const MFI_FRAME_DIR_WRITE: u16 = 0x0008;
pub const MFI_FRAME_DIR_READ: u16 = 0x0010;

/// `MR_DCMD_LD_GET_LIST`. The only DCMD this slice will encode.
pub const MR_DCMD_LD_GET_LIST: u32 = 0x0301_0000;
pub const MR_DCMD_CTRL_GET_INFO: u32 = 0x0101_0000;
pub const MR_DCMD_CTRL_CACHE_FLUSH: u32 = 0x0110_1000;
pub const MR_DCMD_CTRL_SHUTDOWN: u32 = 0x0105_0000;
pub const MR_DCMD_HIBERNATE_SHUTDOWN: u32 = 0x0106_0000;
pub const MR_DCMD_CLUSTER_RESET_ALL: u32 = 0x0801_0100;
pub const MR_DCMD_CLUSTER_RESET_LD: u32 = 0x0801_0200;

pub const MFI_STATE_MASK: u32 = 0xF000_0000;
pub const MFI_STATE_READY: u32 = 0xB000_0000;
pub const MFI_STATE_OPERATIONAL: u32 = 0xC000_0000;
pub const MFI_STATE_FAULT: u32 = 0xF000_0000;
pub const MFI_STATE_FLUSH_CACHE: u32 = 0xA000_0000;
pub const MFI_RESET_REQUIRED: u32 = 0x0000_0001;
/// Value Linux writes to reset the adapter. This slice never encodes a store of it.
pub const MFI_RESET_ADAPTER: u32 = 0x0000_0002;
pub const MFI_STATE_FORCE_OCR: u32 = 0x0000_0080;

/// Xscale / classic MFI status word (BAR0 + 0x18).
///
/// Iron `2dd2b412` loaded this on the H740P Mini and got `0`. Harpoon is
/// Ventura/Fusion. Linux `megasas_read_fw_status_reg_fusion` does not use
/// this offset. A zero here is not `MFI_STATE_UNDEFINED` and is not a reset.
pub const MFI_OUTBOUND_MSG_0: u32 = 0x18;

/// Fusion doorbell. Linux writes `MFI_RESET_FLAGS` here to leave OPERATIONAL.
/// This slice never stores it. Iron is already READY, so the transition is skipped.
pub const MFI_DOORBELL: u32 = 0x00;
/// Legacy MFI inbound port. Fusion does not post here.
/// This slice never stores it.
pub const MFI_INBOUND_QUEUE_PORT: u32 = 0x40;
/// Fusion MFA port. One 64-bit store covers `0xC0` and `0xC4`.
pub const MFI_INBOUND_LOW_QUEUE_PORT: u32 = 0xC0;
/// `ABORT | READY | MFIMODE`. Drops the previous owner's queues. Not OCR.
pub const MFI_RESET_FLAGS: u32 = 0x0000_0007;

/// Fusion firmware-status word. Upper nibble is `MFI_STATE_*`. Low 16 bits
/// are the max command count. Linux reads this for Harpoon.
pub const MFI_SCRATCH_PAD_0: u32 = 0xB0;
/// Reply-queue count and RDPQ live here. Ventura uses the extended field.
pub const MFI_SCRATCH_PAD_1: u32 = 0xB4;
/// Raid-map size hint. Loaded with the status word so IOC init is sized once.
pub const MFI_SCRATCH_PAD_2: u32 = 0xB8;
/// NVMe page-size hint on Ventura. Same snapshot, still a load.
pub const MFI_SCRATCH_PAD_3: u32 = 0xBC;

/// Bits 21:14 of scratch pad 1, plus one. Thunderbolt's 5-bit field is not this.
pub const MR_MAX_REPLY_QUEUES_EXT_OFFSET: u32 = 0x003F_C000;
pub const MR_MAX_REPLY_QUEUES_EXT_SHIFT: u32 = 14;
/// Scratch pad 1. Set means the firmware wants an RDPQ array.
pub const MR_RDPQ_MODE_OFFSET: u32 = 0x0080_0000;

/// `MEGASAS_REQ_DESCRIPT_FLAGS_MFA << TYPE_SHIFT`. Low byte of an MFA descriptor.
pub const MFA_REQUEST_FLAGS: u64 = 0x02;
pub const MPI2_FUNCTION_IOC_INIT: u8 = 0x02;
pub const MPI2_WHOINIT_HOST_DRIVER: u8 = 0x04;
pub const MPI2_VERSION: u16 = 0x0200;
pub const MPI2_HEADER_VERSION: u16 = 0x1000;
pub const MPI2_IOCINIT_MSGFLAG_RDPQ_ARRAY_MODE: u8 = 0x01;
/// `sizeof(MPI2_IOC_INIT_REQUEST)` in Linux v6.12.
pub const MPI2_IOC_INIT_BYTES: usize = 0x48;
pub const MEGA_MPI2_RAID_DEFAULT_IO_FRAME_SIZE: u16 = 256;
pub const MFI_CMD_STATUS_POLL: u8 = 0xFF;
pub const MFI_FRAME_DONT_POST_IN_REPLY_QUEUE: u16 = 0x0001;
pub const MFI_STAT_OK: u8 = 0x00;
/// One reply queue. Poll mode. Not the 128 the firmware can offer.
pub const FUSION_REPLY_Q_DEPTH: u16 = 16;
pub const FUSION_HOST_PAGE_SHIFT: u8 = 12;
pub const FUSION_HOST_MSIX_VECTORS: u8 = 1;
/// `sizeof(MR_LD_LIST)` with `MAX_LOGICAL_DRIVES_EXT` 256. A 64-entry buffer is too small.
pub const LD_LIST_FW_ENTRIES: usize = 256;
pub const LD_LIST_FW_BYTES: u32 =
    (LD_LIST_HEADER_BYTES + LD_LIST_FW_ENTRIES * LD_LIST_ENTRY_BYTES) as u32;
/// Bounded poll. Not Linux's 180s `MFI_IO_TIMEOUT_SECS`.
pub const FUSION_POLL_SECS: u64 = 4;
/// Init frame, IOC message, request frames, RDPQ, reply queue, DCMD, LD list.
/// Eight pages, taken from the frame pool. Not a BSS static: iron `83ae471e`
/// placed that static outside the 32-bit DMA window.
pub const FUSION_DMA_PAGES: u64 = 8;
pub const FUSION_DOORBELL_WAIT_SECS: u64 = 2;
/// Iron `22ce3728` scratch pads. Host tests pin the decode. Not a second load.
pub const IRON_FUSION_S0: u32 = 0xb73c_0fed;
pub const IRON_FUSION_S1: u32 = 0xb1df_c50f;

/// PCI command register. The only config dword the fwstate slice may write.
pub const PCI_CFG_COMMAND: u8 = 0x04;
pub const PCI_CFG_HEADER: u8 = 0x0C;
pub const PCI_CFG_BAR0: u8 = 0x10;
pub const PCI_CFG_BAR1: u8 = 0x14;
/// Subsystem vendor (low 16) and subsystem device (high 16). Header type 0.
pub const PCI_CFG_SUBSYS: u8 = 0x2C;
/// Memory Space Enable. Bus master is a different bit and stays as firmware left it.
pub const PCI_CMD_MEMORY: u16 = 1 << 1;
pub const PCI_CMD_BUS_MASTER: u16 = 1 << 2;

/// Inclusive last bus of the H740P walk. Lab BDF is `0000:18:00.0`.
/// `0x3F` covers that bus. This is not a 256-bus scan.
pub const PERC_SCAN_BUS_LAST: u8 = 0x3F;

pub const SCSI_READ_16: u8 = 0x88;
pub const SCSI_WRITE_16: u8 = 0x8A;
pub const SCSI_WRITE_10: u8 = 0x2A;
pub const SCSI_SYNCHRONIZE_CACHE_10: u8 = 0x35;

pub const PCI_VENDOR_LSI: u16 = 0x1000;
/// Linux `PCI_DEVICE_ID_LSI_HARPOON`. Lab H740P Mini.
pub const PCI_DEVICE_H740P_HARPOON: u16 = 0x0016;

pub const LD_LIST_HEADER_BYTES: usize = 8;
pub const LD_LIST_ENTRY_BYTES: usize = 16;
pub const LD_LIST_PARSE_MAX: usize = 64;

const GIB: u64 = 1024 * 1024 * 1024;
const TIB: u64 = GIB * 1024;

/// Lab UBUNTU0 is ~400 GiB. Anything in this window is the boot VD.
pub const PERC_UBUNTU_MIN_BYTES: u64 = 300 * GIB;
pub const PERC_UBUNTU_MAX_BYTES: u64 = 512 * GIB;
/// Lab RAYNU-SPARE is ~2.882 TiB. The full RAID-6 (~3.27 TiB) is outside.
pub const PERC_SPARE_MIN_BYTES: u64 = 5 * TIB / 2;
pub const PERC_SPARE_MAX_BYTES: u64 = 31 * TIB / 10;

pub const LAB_UBUNTU0_BYTES: u64 = 400 * GIB;
/// Smallest VD the datastore will attach. Anything smaller is refused.
pub const DATASTORE_MIN_BYTES: u64 = 16 * GIB;
/// High-end metadata reserve. Guest disks and the ISO stay below it.
pub const HIGH_META_RESERVE: u64 = 64 * 1024;
/// A size used by tests that must be refused. It is under [`DATASTORE_MIN_BYTES`].
pub const DATASTORE_TOO_SMALL_BYTES: u64 = 8 * GIB;
/// Iron `7577f934` LD 0. 400 GiB minus 256 KiB. Classifies as UBUNTU0.
pub const IRON_LD0_BYTES: u64 = 429_496_467_456;
/// Iron `7577f934` LD 1. ~2.882 TiB. Classifies as RAYNU-SPARE. `pick=1`.
pub const IRON_LD1_BYTES: u64 = 3_169_417_691_136;
/// Last sector of RAYNU-SPARE. The mailbox probe lives here. Do not place a guest disk on it.
pub const SPARE_PROBE_BYTES: u64 = 512;
/// One sector immediately before the probe. M8.9.1 NIC records live here.
pub const NIC_CATALOG_BYTES: u64 = 512;
/// Bytes at the high end of a spare that are not a guest disk and not a library file.
pub const SPARE_HIGH_RESERVE: u64 = SPARE_PROBE_BYTES + NIC_CATALOG_BYTES;
/// Audit image, 16 sectors, immediately before the NIC catalog. The catalog
/// LBA does not move. Guest placement stops before this image.
pub const AUDIT_PERSIST_BYTES: u64 = 8192;
/// ~2.882 TiB, rounded down to a 512-byte multiple so a sector round-trip matches.
pub const LAB_SPARE_BYTES: u64 = (2882 * (TIB / 512) / 1000) * 512;
/// Old single-VD usable capacity, 3351.75 GiB. Must not classify as the spare.
pub const LAB_WHOLE_ARRAY_BYTES: u64 = 335175 * GIB / 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LdClass {
    Ubuntu,
    Spare,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LdEntry {
    pub target_id: u8,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SparePick {
    pub target_id: u8,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickError {
    NoSpare,
    ManySpares,
    UbuntuOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    Short,
    Sector,
    TooMany,
    Overflow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    NotOneBlock,
    Length,
    /// WRITE(16) of LBA 0 is refused. The empty spare's first sector stays zero.
    Lba0,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LdList {
    pub count: usize,
    pub entries: [LdEntry; LD_LIST_PARSE_MAX],
}

/// Upper nibble of the firmware state register.
pub fn fw_state(raw: u32) -> u32 {
    raw & MFI_STATE_MASK
}

/// True only when firmware is already up and is not asking for a reset or OCR.
/// A false result means stop. It does not mean "reset the adapter".
pub fn fw_state_allows_mailbox(raw: u32) -> bool {
    if raw & (MFI_RESET_REQUIRED | MFI_STATE_FORCE_OCR) != 0 {
        return false;
    }
    matches!(fw_state(raw), MFI_STATE_READY | MFI_STATE_OPERATIONAL)
}

/// This module never stores `MFI_RESET_ADAPTER` to `inbound_msg_0`.
pub fn adapter_reset_is_allowed() -> bool {
    false
}

/// Harpoon (`1000:0016`, Ventura) status offset. Not [`MFI_OUTBOUND_MSG_0`].
pub fn harpoon_fw_status_offset() -> u32 {
    MFI_SCRATCH_PAD_0
}

/// Ventura reply-queue count from scratch pad 1. Meaningful only when the
/// four scratch pads are not all zero.
pub fn fusion_reply_queues_ventura(scratch_pad_1: u32) -> u32 {
    ((scratch_pad_1 & MR_MAX_REPLY_QUEUES_EXT_OFFSET) >> MR_MAX_REPLY_QUEUES_EXT_SHIFT) + 1
}

pub fn fusion_rdpq(scratch_pad_1: u32) -> bool {
    scratch_pad_1 & MR_RDPQ_MODE_OFFSET != 0
}

/// Low 16 bits of the fusion status word.
pub fn fusion_max_cmds(status: u32) -> u16 {
    status as u16
}

/// All four scratch pads zero: the BAR did not present a fusion register file.
/// The next step is to stop. It is not a walk of other offsets.
pub fn fusion_regs_look_unmapped(s0: u32, s1: u32, s2: u32, s3: u32) -> bool {
    s0 == 0 && s1 == 0 && s2 == 0 && s3 == 0
}

/// True only for the READY state nibble.
///
/// Low 16 bits of scratch pad 0 are `max_fw_cmds`. On iron they are `0x0fed`
/// (4077), which sets bit 0 and bit 7. Those bits are not `MFI_RESET_REQUIRED`
/// or `MFI_STATE_FORCE_OCR` on this register. OPERATIONAL does not post in
/// this image: that transition would store the doorbell, and this image never
/// does. FAULT and an all-zero pad do not post.
pub fn fusion_post_is_allowed(status: u32) -> bool {
    fw_state(status) == MFI_STATE_READY
}

/// True when `base` is a non-zero 4 KiB address whose eight pages end at or
/// below 4 GiB. Scratch pad 1 on iron `83ae471e` (`0xb1dfc50f`) has bit 25
/// clear, so a pointer at or above 4 GiB is not a DMA address for this Mini.
pub fn fusion_dma_base_ok(base: u64) -> bool {
    let bytes = FUSION_DMA_PAGES.saturating_mul(4096);
    base != 0 && bytes == 32768 && base & 0xFFF == 0 && base.saturating_add(bytes) <= 0x1_0000_0000
}

/// Doorbell write that moves OPERATIONAL → READY stays off in this image.
pub fn doorbell_transition_is_allowed() -> bool {
    false
}

/// Cycles to spin at `tsc_hz` (0 or a tiny calibration → 2.1 GHz).
pub fn fusion_poll_cycles(tsc_hz: u64, secs: u64) -> u64 {
    let hz = if tsc_hz < 1_000_000 {
        2_100_000_000
    } else {
        tsc_hz
    };
    hz.saturating_mul(secs)
}

/// MFA descriptor for a 256-byte-aligned frame below 4 GiB.
///
/// Low byte is [`MFA_REQUEST_FLAGS`]. An address that would occupy that byte,
/// or any address at or above 4 GiB, is rejected. Scratch pad 1 bit 25 was
/// clear on iron, so this image does not advertise 64-bit DMA.
pub fn pack_mfa_descriptor(frame_phys: u64) -> Option<u64> {
    if frame_phys & 0xFF != 0 || frame_phys >= 0x1_0000_0000 {
        return None;
    }
    Some(frame_phys | MFA_REQUEST_FLAGS)
}

/// MPI2 IOC INIT, RDPQ array mode, one MSI-X vector, poll depth 16.
///
/// `ChainOffset` stays 0. `driver_operations` is not this message.
/// Both physical addresses must sit below 4 GiB.
pub fn pack_ioc_init_request(
    io_frame_phys: u64,
    rdpq_array_phys: u64,
) -> Option<[u8; MPI2_IOC_INIT_BYTES]> {
    if io_frame_phys >= 0x1_0000_0000
        || rdpq_array_phys >= 0x1_0000_0000
        || io_frame_phys & 0xFF != 0
        || rdpq_array_phys & 0xF != 0
    {
        return None;
    }
    let mut m = [0u8; MPI2_IOC_INIT_BYTES];
    m[0x00] = MPI2_WHOINIT_HOST_DRIVER;
    m[0x03] = MPI2_FUNCTION_IOC_INIT;
    m[0x07] = MPI2_IOCINIT_MSGFLAG_RDPQ_ARRAY_MODE;
    put_u16(&mut m, 0x0C, MPI2_VERSION);
    put_u16(&mut m, 0x0E, MPI2_HEADER_VERSION);
    m[0x16] = FUSION_HOST_PAGE_SHIFT;
    m[0x17] = FUSION_HOST_MSIX_VECTORS;
    put_u16(&mut m, 0x1A, MEGA_MPI2_RAID_DEFAULT_IO_FRAME_SIZE / 4);
    put_u16(&mut m, 0x1C, FUSION_REPLY_Q_DEPTH);
    put_u64(&mut m, 0x28, io_frame_phys);
    put_u64(&mut m, 0x30, rdpq_array_phys);
    Some(m)
}

/// One RDPQ array entry: reply-queue physical address, then 8 reserved bytes.
pub fn pack_rdpq_entry(queue_phys: u64) -> Option<[u8; 16]> {
    if queue_phys >= 0x1_0000_0000 || queue_phys & 0xF != 0 {
        return None;
    }
    let mut e = [0u8; 16];
    put_u64(&mut e, 0, queue_phys);
    Some(e)
}

/// `MFI_CMD_INIT` header. `driver_operations` stays 0. Polled (`cmd_status` `0xFF`).
pub fn pack_mfi_init_frame(ioc_msg_phys: u64) -> Option<[u8; MFI_FRAME_BYTES]> {
    if ioc_msg_phys >= 0x1_0000_0000 || ioc_msg_phys & 0xF != 0 {
        return None;
    }
    let mut f = [0u8; MFI_FRAME_BYTES];
    f[0] = MFI_CMD_INIT;
    f[2] = MFI_CMD_STATUS_POLL;
    put_u16(&mut f, 0x10, MFI_FRAME_DONT_POST_IN_REPLY_QUEUE);
    put_u32(&mut f, 0x14, MPI2_IOC_INIT_BYTES as u32);
    put_u32(&mut f, 0x18, ioc_msg_phys as u32);
    put_u32(&mut f, 0x1C, (ioc_msg_phys >> 32) as u32);
    Some(f)
}

/// Polled `MR_DCMD_LD_GET_LIST`. Buffer length is the full 256-entry firmware struct.
pub fn pack_ld_get_list_polled(
    context: u32,
    reply_phys: u64,
    reply_bytes: u32,
) -> Option<[u8; MFI_FRAME_BYTES]> {
    if reply_bytes != LD_LIST_FW_BYTES || reply_phys >= 0x1_0000_0000 || reply_phys & 0xF != 0 {
        return None;
    }
    let mut f = pack_ld_get_list(context, reply_phys, reply_bytes);
    f[2] = MFI_CMD_STATUS_POLL;
    let flags = u16::from_le_bytes(f[0x10..0x12].try_into().unwrap());
    put_u16(&mut f, 0x10, flags | MFI_FRAME_DONT_POST_IN_REPLY_QUEUE);
    if !frame_is_read(&f) || f[0] != MFI_CMD_DCMD {
        return None;
    }
    Some(f)
}

/// Target id for one LBA-0 READ(16), only when [`pick_spare`] returned the spare.
pub fn spare_read_target(pick: Result<SparePick, PickError>) -> Option<u8> {
    match pick {
        Ok(p) if classify_ld_bytes(p.size_bytes) == LdClass::Spare => Some(p.target_id),
        _ => None,
    }
}

/// Last 512-byte LBA of a spare-sized LD. `None` when the size is not a
/// whole number of sectors, or there is no sector to read.
pub fn spare_last_lba(size_bytes: u64) -> Option<u64> {
    if size_bytes < 512 || size_bytes % 512 != 0 {
        return None;
    }
    Some(size_bytes / 512 - 1)
}

/// Last LBA of a spare-class LD, and only when that LBA is not 0.
/// UBUNTU0, the whole array, and a one-sector disk all return `None`.
pub fn spare_write_lba(size_bytes: u64) -> Option<u64> {
    if classify_ld_bytes(size_bytes) != LdClass::Spare {
        return None;
    }
    let lba = spare_last_lba(size_bytes)?;
    if lba == 0 {
        None
    } else {
        Some(lba)
    }
}

/// 512-byte payload for the one allowed write. Signature, then zeros.
pub fn perc_write_sector() -> [u8; 512] {
    let mut sector = [0u8; 512];
    sector[..PERC_WRITE_SIG.len()].copy_from_slice(&PERC_WRITE_SIG);
    sector
}

/// True when a readback begins with [`PERC_WRITE_SIG`].
pub fn perc_write_readback_matches(buf: &[u8]) -> bool {
    buf.len() >= PERC_WRITE_SIG.len() && buf[..PERC_WRITE_SIG.len()] == PERC_WRITE_SIG
}

/// How many sectors the image copy will post, and how often COM2 speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageCopyPlan {
    pub sectors: u64,
    pub chunk_sectors: u32,
    pub heartbeat_sectors: u64,
}

/// Plan for copying [`PERC_IMAGE_BYTES`] onto a spare-class LD.
///
/// `None` for UBUNTU0, the whole array, a source that is not exactly 8 GiB,
/// or a spare whose last LBA is not strictly after the image. The mailbox
/// signature at the spare's last LBA stays outside the image.
pub fn image_copy_plan(spare_bytes: u64, source_bytes: u64) -> Option<ImageCopyPlan> {
    if classify_ld_bytes(spare_bytes) != LdClass::Spare {
        return None;
    }
    if source_bytes != PERC_IMAGE_BYTES || source_bytes % 512 != 0 {
        return None;
    }
    let sectors = source_bytes / 512;
    if sectors == 0 || sectors % u64::from(PERC_IMAGE_CHUNK_SECTORS) != 0 {
        return None;
    }
    let spare_last = spare_last_lba(spare_bytes)?;
    if sectors - 1 >= spare_last {
        return None;
    }
    Some(ImageCopyPlan {
        sectors,
        chunk_sectors: PERC_IMAGE_CHUNK_SECTORS,
        heartbeat_sectors: PERC_IMAGE_HEARTBEAT_SECTORS,
    })
}

/// True when a 1024-byte USB peek has `EFI PART` at offset 512 (GPT LBA 1).
pub fn gpt_header_is_efi_part(buf: &[u8]) -> bool {
    buf.len() >= 520 && &buf[512..520] == b"EFI PART"
}

/// True when `off`/`len` is a 512-byte-aligned span inside the 8 GiB image.
/// Writes stay on this fence. A short write would need a read-modify-write.
/// Offsets past the image are refused. They do not fall through to USB.
pub fn image_io_in_window(off: u64, len: usize) -> bool {
    if len == 0 || off % 512 != 0 || len % 512 != 0 {
        return false;
    }
    off.checked_add(len as u64)
        .is_some_and(|end| end <= PERC_IMAGE_BYTES)
}

/// True when a byte range lies entirely inside the 8 GiB image.
/// GPT partition entries are 128 bytes and are not sector-aligned.
pub fn image_read_in_window(off: u64, len: usize) -> bool {
    if len == 0 {
        return false;
    }
    off.checked_add(len as u64)
        .is_some_and(|end| end <= PERC_IMAGE_BYTES)
}

/// One piece of an install-disk read, covered by a single 512-byte sector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageReadSlice {
    pub lba: u64,
    pub skip: usize,
    pub take: usize,
}

/// Next sector slice for a byte read. `done` is how many bytes are already
/// copied. `skip` is the offset inside that sector. `take` stops at the
/// sector end or at the end of the caller's buffer.
pub fn image_read_slice(off: u64, len: usize, done: usize) -> Option<ImageReadSlice> {
    if !image_read_in_window(off, len) || done >= len {
        return None;
    }
    let pos = off + done as u64;
    let lba = pos / 512;
    let skip = (pos % 512) as usize;
    let take = (512 - skip).min(len - done);
    if take == 0 || lba >= PERC_IMAGE_BYTES / 512 {
        return None;
    }
    Some(ImageReadSlice { lba, skip, take })
}

/// Alternate LBA from a CRC-valid GPT header, when that LBA sits inside the
/// 8 GiB image and is not the primary header. Host tests feed a sector.
/// A miss means the spare does not yet hold this image.
pub fn image_backup_lba(lba1: &[u8]) -> Option<u64> {
    let hdr = crate::raynu_f::gpt::parse_gpt_header(lba1).ok()?;
    if hdr.my_lba != 1 || lba1.len() < 40 {
        return None;
    }
    let alt = u64::from_le_bytes(lba1[32..40].try_into().ok()?);
    let sectors = PERC_IMAGE_BYTES / 512;
    if alt <= 1 || alt >= sectors {
        return None;
    }
    Some(alt)
}

/// True when a backup GPT sector starts with `EFI PART`.
pub fn image_backup_is_efi_part(backup: &[u8]) -> bool {
    backup.len() >= 8 && &backup[..8] == b"EFI PART"
}

/// A new guest disk in the free tail of a spare-class VD.
///
/// `spare_off` is the first byte the guest sees as LBA 0. It is the end of
/// the installed window, so the latched Alpine is not this disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TailPlacement {
    pub spare_off: u64,
    pub disk_bytes: u64,
}

/// Place `disk_bytes` at the start of the free tail.
///
/// `None` when the latch is clear, the disk is not larger than the window,
/// the size is not sector-aligned, the VD is not spare-class, or the disk
/// does not fit before the NIC catalog. The window itself is the slice-1
/// reinstall, not this placement.
pub fn place_in_free_tail(
    spare_bytes: u64,
    window_bytes: u64,
    installed: bool,
    disk_bytes: u64,
) -> Option<TailPlacement> {
    if !installed || spare_bytes == 0 || window_bytes == 0 {
        return None;
    }
    if disk_bytes <= window_bytes || disk_bytes % 512 != 0 || window_bytes % 512 != 0 {
        return None;
    }
    if !vd_size_usable(spare_bytes) {
        return None;
    }
    let spare_off = window_bytes;
    let end = spare_off.checked_add(disk_bytes)?;
    // Stop before the NIC catalog and the mailbox probe. A disk that fills
    // the VD would cover both.
    let limit = spare_bytes
        .checked_sub(SPARE_HIGH_RESERVE)?
        .checked_sub(AUDIT_PERSIST_BYTES)?;
    if end > limit {
        return None;
    }
    Some(TailPlacement {
        spare_off,
        disk_bytes,
    })
}

/// Spare LBA for one guest byte range on a tail disk.
///
/// Guest offset 0 is `spare_off`, never the installed window. A range that
/// runs past the placed disk, or a `spare_off` inside the window, is `None`.
pub fn tail_guest_to_lba(place: TailPlacement, guest_off: u64, len: usize) -> Option<u64> {
    if len == 0 || guest_off % 512 != 0 || len % 512 != 0 {
        return None;
    }
    if place.spare_off < PERC_IMAGE_BYTES || place.spare_off % 512 != 0 {
        return None;
    }
    let end = guest_off.checked_add(len as u64)?;
    if end > place.disk_bytes {
        return None;
    }
    let spare = place.spare_off.checked_add(guest_off)?;
    if spare < PERC_IMAGE_BYTES {
        return None;
    }
    Some(spare / 512)
}

/// One covering sector of a guest read, plus a spare-byte base.
///
/// `spare_base == 0` is the 8 GiB window. A tail base must be the window or
/// later. The returned LBA is on the spare, not the guest.
pub fn image_guest_read_slice(
    guest_end: u64,
    spare_base: u64,
    off: u64,
    len: usize,
    done: usize,
) -> Option<ImageReadSlice> {
    if len == 0 || done >= len || spare_base % 512 != 0 {
        return None;
    }
    if spare_base != 0 && spare_base < PERC_IMAGE_BYTES {
        return None;
    }
    if off
        .checked_add(len as u64)
        .is_none_or(|end| end > guest_end)
    {
        return None;
    }
    let pos = off + done as u64;
    let spare_pos = spare_base.checked_add(pos)?;
    let lba = spare_pos / 512;
    let skip = (spare_pos % 512) as usize;
    let take = (512 - skip).min(len - done);
    if take == 0 {
        return None;
    }
    if spare_base == 0 && lba >= PERC_IMAGE_BYTES / 512 {
        return None;
    }
    if spare_base != 0 && lba < spare_base / 512 {
        return None;
    }
    Some(ImageReadSlice { lba, skip, take })
}

/// Next SCSI length for one guest or library buffer.
///
/// 64 KiB when `max_bytes` allows it and `lba` is 128-sector aligned.
/// Else 4 KiB on an 8-sector boundary. Else 512. A length that is not a
/// multiple of 512 returns 0 so the caller fails the request instead of
/// posting a short command. `lba` is the spare LBA, not a guest offset.
pub fn perc_io_chunk(lba: u64, remain: usize, max_bytes: usize) -> usize {
    if remain < 512 || remain % 512 != 0 || max_bytes < 512 {
        return 0;
    }
    if max_bytes >= PERC_GUEST_XFER_MAX
        && remain >= PERC_GUEST_XFER_MAX
        && lba % u64::from(LIBRARY_WRITE_SECTORS) == 0
    {
        return PERC_GUEST_XFER_MAX;
    }
    let mid = PERC_IMAGE_CHUNK_BYTES as usize;
    if max_bytes >= mid && remain >= mid && lba % u64::from(PERC_IMAGE_CHUNK_SECTORS) == 0 {
        return mid;
    }
    512
}

/// Next SCSI length for one guest or library buffer, without LBA alignment.
///
/// Any 512-byte multiple up to `max_bytes`. 64 KiB when the library DMA
/// pages are armed, 4 KiB when only the spare LD page is armed. A length
/// that is not a multiple of 512 returns 0. [`perc_io_chunk`] stays the
/// aligned stepper for the 8 GiB image copy.
pub fn perc_io_chunk_var(remain: usize, max_bytes: usize) -> usize {
    if remain < 512 || remain % 512 != 0 || max_bytes < 512 {
        return 0;
    }
    remain.min(max_bytes) & !511
}

/// WRITE(16) of the image window. LBA 0 is allowed here. The mailbox packer
/// [`pack_ld_write16`] still refuses LBA 0. UBUNTU0 sizes return `None`.
/// `blocks` is 1 (guest I/O) or 8 (the copy, and only on an 8-sector boundary).
pub fn pack_ld_write16_image(
    spare_bytes: u64,
    target_id: u8,
    lba: u64,
    blocks: u32,
    data_phys: u64,
) -> Option<[u8; MFI_FRAME_BYTES]> {
    if classify_ld_bytes(spare_bytes) != LdClass::Spare {
        return None;
    }
    let plan = image_copy_plan(spare_bytes, PERC_IMAGE_BYTES)?;
    if blocks != 1 && blocks != PERC_IMAGE_CHUNK_SECTORS {
        return None;
    }
    if blocks == PERC_IMAGE_CHUNK_SECTORS && lba % u64::from(PERC_IMAGE_CHUNK_SECTORS) != 0 {
        return None;
    }
    let end = lba.checked_add(u64::from(blocks))?;
    if end > plan.sectors {
        return None;
    }
    encode_polled_write16(target_id, lba, blocks, data_phys)
}

/// WRITE(16) of one guest run in the free tail.
///
/// `spare_off` is the first byte of that disk and must be the 8 GiB window
/// or later. LBAs inside the window, including LBA 0, are refused. UBUNTU0
/// sizes return `None`. `blocks` is any count in `1..=128` at any LBA
/// inside the placed disk. The 8-sector image copy does not use this packer.
pub fn pack_ld_write16_tail(
    spare_bytes: u64,
    target_id: u8,
    lba: u64,
    blocks: u32,
    data_phys: u64,
    spare_off: u64,
    disk_bytes: u64,
) -> Option<[u8; MFI_FRAME_BYTES]> {
    if !vd_size_usable(spare_bytes) {
        return None;
    }
    if spare_off < 512 || spare_off % 512 != 0 || disk_bytes % 512 != 0 {
        return None;
    }
    if blocks == 0 || blocks > LIBRARY_WRITE_SECTORS {
        return None;
    }
    let lo = spare_off / 512;
    let nsec = disk_bytes / 512;
    if nsec == 0 {
        return None;
    }
    let end = lba.checked_add(u64::from(blocks))?;
    if lba < lo || end > lo.checked_add(nsec)? {
        return None;
    }
    let spare_sectors = spare_bytes / 512;
    if end > spare_sectors {
        return None;
    }
    encode_polled_write16(target_id, lba, blocks, data_phys)
}

fn encode_polled_write16(
    target_id: u8,
    lba: u64,
    blocks: u32,
    data_phys: u64,
) -> Option<[u8; MFI_FRAME_BYTES]> {
    let data_bytes = blocks.checked_mul(512)?;
    if data_phys == 0
        || data_phys >= 0x1_0000_0000
        || data_phys & 0x1FF != 0
        || data_phys.saturating_add(u64::from(data_bytes) + 32) > 0x1_0000_0000
    {
        return None;
    }
    let mut f = [0u8; MFI_FRAME_BYTES];
    f[0] = MFI_CMD_LD_SCSI_IO;
    f[1] = 32;
    f[2] = MFI_CMD_STATUS_POLL;
    f[4] = target_id;
    f[6] = 16;
    f[7] = 1;
    put_u16(
        &mut f,
        0x10,
        MFI_FRAME_SGL64 | MFI_FRAME_DIR_WRITE | MFI_FRAME_DONT_POST_IN_REPLY_QUEUE,
    );
    put_u16(&mut f, 0x12, 30);
    put_u32(&mut f, 0x14, data_bytes);
    put_u64(&mut f, 0x18, data_phys + u64::from(data_bytes));
    let mut cdb = [0u8; 16];
    cdb[0] = SCSI_WRITE_16;
    put_u64_be(&mut cdb, 2, lba);
    put_u32_be(&mut cdb, 10, blocks);
    f[0x20..0x30].copy_from_slice(&cdb);
    put_u64(&mut f, 0x30, data_phys);
    put_u32(&mut f, 0x38, data_bytes);
    if !frame_is_write(&f) || frame_is_read(&f) || f[0] != MFI_CMD_LD_SCSI_IO {
        return None;
    }
    Some(f)
}

/// Polled one-block READ(16). Sense stays inside the data page.
/// `data_phys` is the 512-byte payload. Sense is the next 32 bytes.
pub fn pack_ld_read16_polled(
    target_id: u8,
    lba: u64,
    data_phys: u64,
) -> Option<[u8; MFI_FRAME_BYTES]> {
    if data_phys == 0
        || data_phys >= 0x1_0000_0000
        || data_phys & 0x1FF != 0
        || data_phys.saturating_add(512 + 32) > 0x1_0000_0000
    {
        return None;
    }
    let mut f = pack_ld_read16(target_id, lba, 1, data_phys, 512).ok()?;
    f[1] = 32;
    f[2] = MFI_CMD_STATUS_POLL;
    put_u64(&mut f, 0x18, data_phys + 512);
    let flags = u16::from_le_bytes(f[0x10..0x12].try_into().unwrap());
    put_u16(&mut f, 0x10, flags | MFI_FRAME_DONT_POST_IN_REPLY_QUEUE);
    if !frame_is_read(&f) || f[0] != MFI_CMD_LD_SCSI_IO || !cdb_is_single_read16(&f[0x20..0x30]) {
        return None;
    }
    if flags & MFI_FRAME_DIR_WRITE != 0 {
        return None;
    }
    Some(f)
}

/// One-block WRITE(16). LBA 0 is refused. Direction is write, not read.
pub fn pack_ld_write16(
    target_id: u8,
    lba: u64,
    blocks: u32,
    data_phys: u64,
    data_bytes: u32,
) -> Result<[u8; MFI_FRAME_BYTES], FrameError> {
    if lba == 0 {
        return Err(FrameError::Lba0);
    }
    if blocks != 1 {
        return Err(FrameError::NotOneBlock);
    }
    if data_bytes != 512 {
        return Err(FrameError::Length);
    }
    let mut f = [0u8; MFI_FRAME_BYTES];
    f[0] = MFI_CMD_LD_SCSI_IO;
    f[4] = target_id;
    f[6] = 16;
    f[7] = 1;
    put_u16(&mut f, 0x10, MFI_FRAME_SGL64 | MFI_FRAME_DIR_WRITE);
    put_u16(&mut f, 0x12, 30);
    put_u32(&mut f, 0x14, data_bytes);
    let mut cdb = [0u8; 16];
    cdb[0] = SCSI_WRITE_16;
    put_u64_be(&mut cdb, 2, lba);
    put_u32_be(&mut cdb, 10, blocks);
    f[0x20..0x30].copy_from_slice(&cdb);
    put_u64(&mut f, 0x30, data_phys);
    put_u32(&mut f, 0x38, data_bytes);
    Ok(f)
}

/// Polled WRITE(16) of the spare's last LBA. UBUNTU0 sizes return `None`.
/// Sense stays in the 32 bytes after the 512-byte payload, same as the READ.
pub fn pack_ld_write16_last_polled(
    target_id: u8,
    size_bytes: u64,
    data_phys: u64,
) -> Option<[u8; MFI_FRAME_BYTES]> {
    let lba = spare_write_lba(size_bytes)?;
    if lba == 0
        || data_phys == 0
        || data_phys >= 0x1_0000_0000
        || data_phys & 0x1FF != 0
        || data_phys.saturating_add(512 + 32) > 0x1_0000_0000
    {
        return None;
    }
    let mut f = pack_ld_write16(target_id, lba, 1, data_phys, 512).ok()?;
    f[1] = 32;
    f[2] = MFI_CMD_STATUS_POLL;
    put_u64(&mut f, 0x18, data_phys + 512);
    let flags = u16::from_le_bytes(f[0x10..0x12].try_into().unwrap());
    put_u16(&mut f, 0x10, flags | MFI_FRAME_DONT_POST_IN_REPLY_QUEUE);
    if !frame_is_write(&f) || frame_is_read(&f) || f[0] != MFI_CMD_LD_SCSI_IO {
        return None;
    }
    if !cdb_is_single_write16(&f[0x20..0x30]) {
        return None;
    }
    let cdb_lba = u64::from_be_bytes(f[0x22..0x2A].try_into().ok()?);
    if cdb_lba != lba || cdb_lba == 0 {
        return None;
    }
    Some(f)
}

/// Polled SYNCHRONIZE CACHE (10) for one LD. No data SGL. Sense is 32 bytes
/// at `sense_phys`. IMMED is clear, so the command status stays poll until
/// that LD's cache is on media. Not a WRITE. Not a read. LBA 0 here is the
/// start of the range, not a write of LBA 0.
pub fn pack_ld_sync_cache10_polled(
    target_id: u8,
    sense_phys: u64,
) -> Option<[u8; MFI_FRAME_BYTES]> {
    if sense_phys == 0
        || sense_phys >= 0x1_0000_0000
        || sense_phys & 0x1FF != 0
        || sense_phys.saturating_add(32) > 0x1_0000_0000
    {
        return None;
    }
    let mut f = [0u8; MFI_FRAME_BYTES];
    f[0] = MFI_CMD_LD_SCSI_IO;
    f[1] = 32;
    f[2] = MFI_CMD_STATUS_POLL;
    f[4] = target_id;
    f[6] = 10;
    f[7] = 0;
    put_u16(&mut f, 0x10, MFI_FRAME_DONT_POST_IN_REPLY_QUEUE);
    put_u16(&mut f, 0x12, 30);
    put_u64(&mut f, 0x18, sense_phys);
    let mut cdb = [0u8; 16];
    cdb[0] = SCSI_SYNCHRONIZE_CACHE_10;
    f[0x20..0x30].copy_from_slice(&cdb);
    if frame_is_write(&f) || frame_is_read(&f) || f[0] != MFI_CMD_LD_SCSI_IO {
        return None;
    }
    if !cdb_is_sync_cache10(&f[0x20..0x30]) {
        return None;
    }
    Some(f)
}

/// Polled one-block WRITE(16) of `lba`. Same poll, sense, and reply-queue
/// bits as the spare-probe write. LBA 0 is refused. The catalog LBA uses
/// this; the probe write keeps [`pack_ld_write16_last_polled`].
pub fn pack_ld_write16_one_polled(
    target_id: u8,
    lba: u64,
    data_phys: u64,
) -> Option<[u8; MFI_FRAME_BYTES]> {
    if lba == 0
        || data_phys == 0
        || data_phys >= 0x1_0000_0000
        || data_phys & 0x1FF != 0
        || data_phys.saturating_add(512 + 32) > 0x1_0000_0000
    {
        return None;
    }
    let mut f = pack_ld_write16(target_id, lba, 1, data_phys, 512).ok()?;
    f[1] = 32;
    f[2] = MFI_CMD_STATUS_POLL;
    put_u64(&mut f, 0x18, data_phys + 512);
    let flags = u16::from_le_bytes(f[0x10..0x12].try_into().unwrap());
    put_u16(&mut f, 0x10, flags | MFI_FRAME_DONT_POST_IN_REPLY_QUEUE);
    if !frame_is_write(&f) || frame_is_read(&f) || f[0] != MFI_CMD_LD_SCSI_IO {
        return None;
    }
    if !cdb_is_single_write16(&f[0x20..0x30]) {
        return None;
    }
    let cdb_lba = u64::from_be_bytes(f[0x22..0x2A].try_into().ok()?);
    if cdb_lba != lba || cdb_lba == 0 {
        return None;
    }
    Some(f)
}

/// True for the one management opcode we encode.
pub fn dcmd_is_allowed(opcode: u32) -> bool {
    opcode == MR_DCMD_LD_GET_LIST
}

/// One H740P Mini by device id alone. Iron `cc03d01b` found two `1000:0016`
/// (the Mini and the H840). Use [`h740p_mini_subsys`] to tell them apart.
pub fn h740p_mini_singleton(vendor: u16, device: u16, count: u32) -> bool {
    count == 1 && vendor == PCI_VENDOR_LSI && device == PCI_DEVICE_H740P_HARPOON
}

pub const PCI_VENDOR_DELL: u16 = 0x1028;
/// pci.ids: PERC H840 Adapter. Config-space id only. Never map its BAR.
pub const PCI_SUBSYS_H840: u16 = 0x1fc9;
/// pci.ids: full-height PERC H740P Adapter. Not the integrated Mini.
pub const PCI_SUBSYS_H740P_ADAPTER: u16 = 0x1fcb;
/// pci.ids: PERC H740P Mini.
pub const PCI_SUBSYS_H740P_MINI_1FCD: u16 = 0x1fcd;
/// pci.ids: PERC H740P Mini (second Dell id).
pub const PCI_SUBSYS_H740P_MINI_1FCF: u16 = 0x1fcf;

/// Dell H740P Mini only. H840 (`1028:1fc9`) and the full-height adapter are false.
pub fn h740p_mini_subsys(subvendor: u16, subdevice: u16) -> bool {
    subvendor == PCI_VENDOR_DELL
        && matches!(
            subdevice,
            PCI_SUBSYS_H740P_MINI_1FCD | PCI_SUBSYS_H740P_MINI_1FCF
        )
}

/// OR in memory space. Leave every other command bit, including bus master.
pub fn pci_cmd_for_fwstate_load(cmd: u16) -> u16 {
    cmd | PCI_CMD_MEMORY
}

/// Memory space plus bus master. Used only on the H740P Mini, and only when
/// an MFA descriptor is about to be posted. Never applied to the H840.
pub fn pci_cmd_for_fusion_post(cmd: u16) -> u16 {
    cmd | PCI_CMD_MEMORY | PCI_CMD_BUS_MASTER
}

/// True when `after` turns bus master on and `before` had it off.
pub fn pci_cmd_newly_bus_master(before: u16, after: u16) -> bool {
    before & PCI_CMD_BUS_MASTER == 0 && after & PCI_CMD_BUS_MASTER != 0
}

/// 64-bit memory BAR. `None` for I/O space, a zero address, or anything below 1 MiB.
pub fn memory_bar64(bar0: u32, bar1: u32) -> Option<u64> {
    if bar0 & 1 != 0 {
        return None;
    }
    let lo = u64::from(bar0 & !0xF);
    let addr = if bar0 & 0x4 != 0 {
        lo | (u64::from(bar1) << 32)
    } else {
        lo
    };
    if addr < 0x10_0000 || addr & 0xF != 0 {
        None
    } else {
        Some(addr)
    }
}

/// True only for one H740P and a BAR [`memory_bar64`] already accepted.
/// A false result means skip the load. It does not mean "reset the adapter".
pub fn fwstate_may_load(count: u32, bar: Option<u64>) -> bool {
    bar.is_some() && h740p_mini_singleton(PCI_VENDOR_LSI, PCI_DEVICE_H740P_HARPOON, count)
}

/// A VD the datastore may attach. Size only. No signature is required.
pub fn vd_size_usable(bytes: u64) -> bool {
    bytes >= DATASTORE_MIN_BYTES && bytes % 512 == 0
}

/// Last LBA of an eligible VD. Never LBA 0.
pub fn datastore_last_lba(size_bytes: u64) -> Option<u64> {
    if !vd_size_usable(size_bytes) {
        return None;
    }
    let lba = size_bytes / 512 - 1;
    if lba == 0 {
        None
    } else {
        Some(lba)
    }
}

/// Datastore disk table. One sector under the vCPU-count sector.
pub fn disk_table_lba(size_bytes: u64) -> Option<u64> {
    let cpu = crate::mgmt::guest_cpu::cpu_lba(size_bytes)?;
    let lba = cpu.checked_sub(1)?;
    if lba == 0 {
        None
    } else {
        Some(lba)
    }
}

/// ISO upload checkpoint. One sector under the disk table.
pub fn iso_meta_lba(size_bytes: u64) -> Option<u64> {
    let disk = disk_table_lba(size_bytes)?;
    let lba = disk.checked_sub(1)?;
    if lba == 0 {
        None
    } else {
        Some(lba)
    }
}

/// iDRAC Redfish settings. The ISO checkpoint already owns
/// `disk_table_lba - 1`, so this is the next free sector under it.
pub fn idrac_cfg_lba(size_bytes: u64) -> Option<u64> {
    let iso = iso_meta_lba(size_bytes)?;
    let lba = iso.checked_sub(1)?;
    if lba == 0 {
        None
    } else {
        Some(lba)
    }
}

/// First byte past guest disks. Aligned down to 1 MiB, at the A7 slot.
pub fn datastore_ceiling(vd_bytes: u64) -> Option<u64> {
    let map = crate::mgmt::fw_update::fw_map(vd_bytes)?;
    let off = map.slot_lba[0].checked_mul(512)?;
    Some(off & !(1024 * 1024 - 1))
}

pub const DISCOVERED_MAX: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiscoveredVd {
    pub target_id: u8,
    pub size_bytes: u64,
    pub has_disk_table: bool,
    pub has_write_sig: bool,
    pub has_foreign_gpt: bool,
    pub attached: bool,
}

impl DiscoveredVd {
    pub const fn empty() -> Self {
        Self {
            target_id: 0,
            size_bytes: 0,
            has_disk_table: false,
            has_write_sig: false,
            has_foreign_gpt: false,
            attached: false,
        }
    }
}

static DISC_LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static mut DISCOVERED: [DiscoveredVd; DISCOVERED_MAX] = [DiscoveredVd::empty(); DISCOVERED_MAX];
static DISCOVERED_N: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

fn with_discovered<R>(f: impl FnOnce(&mut [DiscoveredVd; DISCOVERED_MAX], &mut u8) -> R) -> R {
    while DISC_LOCK.swap(true, core::sync::atomic::Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: lock held.
    let out = unsafe {
        let n = DISCOVERED_N.load(core::sync::atomic::Ordering::Relaxed);
        let mut count = n;
        let r = f(&mut DISCOVERED, &mut count);
        DISCOVERED_N.store(count, core::sync::atomic::Ordering::Release);
        r
    };
    DISC_LOCK.store(false, core::sync::atomic::Ordering::Release);
    out
}

pub fn store_discovered(vds: &[DiscoveredVd]) {
    with_discovered(|slot, n| {
        let take = vds.len().min(DISCOVERED_MAX);
        slot[..take].copy_from_slice(&vds[..take]);
        *n = take as u8;
    });
}

pub fn clear_discovered_for_test() {
    store_discovered(&[]);
}

pub fn note_attached_target(id: u8) {
    with_discovered(|slot, n| {
        for v in slot.iter_mut().take(*n as usize) {
            v.attached = v.target_id == id;
        }
    });
}

pub fn discovered_snapshot() -> [DiscoveredVd; DISCOVERED_MAX] {
    let mut out = [DiscoveredVd::empty(); DISCOVERED_MAX];
    with_discovered(|slot, n| {
        let take = *n as usize;
        out[..take].copy_from_slice(&slot[..take]);
    });
    // Callers use target_id 0 and size 0 as empty. The snapshot keeps holes
    // only past `discovered_len`.
    out
}

pub fn discovered_len() -> usize {
    DISCOVERED_N.load(core::sync::atomic::Ordering::Acquire) as usize
}

pub fn classify_ld_bytes(size_bytes: u64) -> LdClass {
    if (PERC_UBUNTU_MIN_BYTES..=PERC_UBUNTU_MAX_BYTES).contains(&size_bytes) {
        LdClass::Ubuntu
    } else if (PERC_SPARE_MIN_BYTES..=PERC_SPARE_MAX_BYTES).contains(&size_bytes) {
        LdClass::Spare
    } else {
        LdClass::Other
    }
}

/// Exactly one LD in the spare window. Ubuntu-sized LDs are never returned.
pub fn pick_spare(entries: &[LdEntry]) -> Result<SparePick, PickError> {
    let mut spare: Option<SparePick> = None;
    let mut ubuntu = 0u32;
    for e in entries {
        match classify_ld_bytes(e.size_bytes) {
            LdClass::Spare => {
                if spare.is_some() {
                    return Err(PickError::ManySpares);
                }
                spare = Some(SparePick {
                    target_id: e.target_id,
                    size_bytes: e.size_bytes,
                });
            }
            LdClass::Ubuntu => ubuntu = ubuntu.saturating_add(1),
            LdClass::Other => {}
        }
    }
    match spare {
        Some(p) => Ok(p),
        None if ubuntu > 0 => Err(PickError::UbuntuOnly),
        None => Err(PickError::NoSpare),
    }
}

/// `MR_LD_LIST`: `ldCount` + reserved, then 16-byte entries. `size` is in sectors.
pub fn parse_ld_list(buf: &[u8], sector_bytes: u32) -> Result<LdList, ParseError> {
    if sector_bytes != 512 && sector_bytes != 4096 {
        return Err(ParseError::Sector);
    }
    if buf.len() < LD_LIST_HEADER_BYTES {
        return Err(ParseError::Short);
    }
    let count = u32::from_le_bytes(buf[0..4].try_into().unwrap()) as usize;
    if count > LD_LIST_PARSE_MAX {
        return Err(ParseError::TooMany);
    }
    let need = LD_LIST_HEADER_BYTES + count * LD_LIST_ENTRY_BYTES;
    if buf.len() < need {
        return Err(ParseError::Short);
    }
    let mut entries = [LdEntry {
        target_id: 0,
        size_bytes: 0,
    }; LD_LIST_PARSE_MAX];
    for i in 0..count {
        let off = LD_LIST_HEADER_BYTES + i * LD_LIST_ENTRY_BYTES;
        let target_id = buf[off];
        let blocks = u64::from_le_bytes(buf[off + 8..off + 16].try_into().unwrap());
        let size_bytes = blocks
            .checked_mul(u64::from(sector_bytes))
            .ok_or(ParseError::Overflow)?;
        entries[i] = LdEntry {
            target_id,
            size_bytes,
        };
    }
    Ok(LdList { count, entries })
}

/// DCMD `MR_DCMD_LD_GET_LIST`. Direction is read. SGL64 at byte 0x28.
pub fn pack_ld_get_list(context: u32, reply_phys: u64, reply_bytes: u32) -> [u8; MFI_FRAME_BYTES] {
    let mut f = [0u8; MFI_FRAME_BYTES];
    f[0] = MFI_CMD_DCMD;
    f[7] = 1;
    put_u32(&mut f, 0x08, context);
    put_u16(&mut f, 0x10, MFI_FRAME_SGL64 | MFI_FRAME_DIR_READ);
    put_u16(&mut f, 0x12, 30);
    put_u32(&mut f, 0x14, reply_bytes);
    put_u32(&mut f, 0x18, MR_DCMD_LD_GET_LIST);
    put_u64(&mut f, 0x28, reply_phys);
    put_u32(&mut f, 0x30, reply_bytes);
    f
}

/// Polled READ(16) of 1 to 128 blocks at any LBA.
///
/// Sense is the 32 bytes after the payload. The spare size fence belongs
/// to the caller. This frame is a read.
pub fn pack_ld_read16_chunk(
    target_id: u8,
    lba: u64,
    blocks: u32,
    data_phys: u64,
) -> Option<[u8; MFI_FRAME_BYTES]> {
    if blocks == 0 || blocks > LIBRARY_WRITE_SECTORS {
        return None;
    }
    let data_bytes = blocks.checked_mul(512)?;
    if data_phys == 0
        || data_phys >= 0x1_0000_0000
        || data_phys & 0x1FF != 0
        || data_phys.saturating_add(u64::from(data_bytes) + 32) > 0x1_0000_0000
    {
        return None;
    }
    let mut f = [0u8; MFI_FRAME_BYTES];
    f[0] = MFI_CMD_LD_SCSI_IO;
    f[1] = 32;
    f[2] = MFI_CMD_STATUS_POLL;
    f[4] = target_id;
    f[6] = 16;
    f[7] = 1;
    put_u16(
        &mut f,
        0x10,
        MFI_FRAME_SGL64 | MFI_FRAME_DIR_READ | MFI_FRAME_DONT_POST_IN_REPLY_QUEUE,
    );
    put_u16(&mut f, 0x12, 30);
    put_u32(&mut f, 0x14, data_bytes);
    put_u64(&mut f, 0x18, data_phys + u64::from(data_bytes));
    let mut cdb = [0u8; 16];
    cdb[0] = SCSI_READ_16;
    put_u64_be(&mut cdb, 2, lba);
    put_u32_be(&mut cdb, 10, blocks);
    f[0x20..0x30].copy_from_slice(&cdb);
    put_u64(&mut f, 0x30, data_phys);
    put_u32(&mut f, 0x38, data_bytes);
    if !frame_is_read(&f) || frame_is_write(&f) || f[0] != MFI_CMD_LD_SCSI_IO {
        return None;
    }
    Some(f)
}

/// Polled WRITE(16) of 1 to 128 blocks. LBA 0 is refused. Sense is the
/// 32 bytes after the payload. No doorbell.
pub fn pack_ld_write16_chunk(
    target_id: u8,
    lba: u64,
    blocks: u32,
    data_phys: u64,
) -> Option<[u8; MFI_FRAME_BYTES]> {
    if lba == 0 || blocks == 0 || blocks > LIBRARY_WRITE_SECTORS {
        return None;
    }
    let f = encode_polled_write16(target_id, lba, blocks, data_phys)?;
    if !frame_is_write(&f) || frame_is_read(&f) || f[0] != MFI_CMD_LD_SCSI_IO {
        return None;
    }
    let cdb_lba = u64::from_be_bytes(f[0x22..0x2A].try_into().ok()?);
    if cdb_lba != lba || cdb_lba == 0 {
        return None;
    }
    Some(f)
}

/// One-block READ(16) to `target_id`. CDB sits at byte 0x20 (after the sense address).
pub fn pack_ld_read16(
    target_id: u8,
    lba: u64,
    blocks: u32,
    data_phys: u64,
    data_bytes: u32,
) -> Result<[u8; MFI_FRAME_BYTES], FrameError> {
    if blocks != 1 {
        return Err(FrameError::NotOneBlock);
    }
    if data_bytes != 512 {
        return Err(FrameError::Length);
    }
    let mut f = [0u8; MFI_FRAME_BYTES];
    f[0] = MFI_CMD_LD_SCSI_IO;
    f[4] = target_id;
    f[6] = 16;
    f[7] = 1;
    put_u16(&mut f, 0x10, MFI_FRAME_SGL64 | MFI_FRAME_DIR_READ);
    put_u16(&mut f, 0x12, 30);
    put_u32(&mut f, 0x14, data_bytes);
    let mut cdb = [0u8; 16];
    cdb[0] = SCSI_READ_16;
    put_u64_be(&mut cdb, 2, lba);
    put_u32_be(&mut cdb, 10, blocks);
    f[0x20..0x30].copy_from_slice(&cdb);
    put_u64(&mut f, 0x30, data_phys);
    put_u32(&mut f, 0x38, data_bytes);
    Ok(f)
}

/// True when the 16-byte CDB is a single-block READ(16).
pub fn cdb_is_single_read16(cdb: &[u8]) -> bool {
    cdb.len() >= 16
        && cdb[0] == SCSI_READ_16
        && u32::from_be_bytes(cdb[10..14].try_into().unwrap()) == 1
}

pub fn frame_is_read(frame: &[u8]) -> bool {
    if frame.len() < 0x12 {
        return false;
    }
    let flags = u16::from_le_bytes(frame[0x10..0x12].try_into().unwrap());
    flags & MFI_FRAME_DIR_READ != 0 && flags & MFI_FRAME_DIR_WRITE == 0
}

/// True when the 16-byte CDB is a single-block WRITE(16) and the LBA is not 0.
pub fn cdb_is_single_write16(cdb: &[u8]) -> bool {
    cdb.len() >= 16
        && cdb[0] == SCSI_WRITE_16
        && u64::from_be_bytes(cdb[2..10].try_into().unwrap()) != 0
        && u32::from_be_bytes(cdb[10..14].try_into().unwrap()) == 1
}

/// SYNCHRONIZE CACHE (10), IMMED clear, LBA 0, block count 0.
/// Block count 0 means from the LBA through the end of that LD.
pub fn cdb_is_sync_cache10(cdb: &[u8]) -> bool {
    cdb.len() >= 10
        && cdb[0] == SCSI_SYNCHRONIZE_CACHE_10
        && cdb[1] & 0x02 == 0
        && u32::from_be_bytes(cdb[2..6].try_into().unwrap()) == 0
        && u16::from_be_bytes(cdb[7..9].try_into().unwrap()) == 0
}

pub fn frame_is_write(frame: &[u8]) -> bool {
    if frame.len() < 0x12 {
        return false;
    }
    let flags = u16::from_le_bytes(frame[0x10..0x12].try_into().unwrap());
    flags & MFI_FRAME_DIR_WRITE != 0 && flags & MFI_FRAME_DIR_READ == 0
}

pub fn host_never_prints_iron_perc_ok() -> bool {
    M8_PERC_LUN_OK_MARKER == "RAYNU-V-M8-PERC-LUN-OK"
        && M8_PERC_WRITE_OK_MARKER == "RAYNU-V-M8-PERC-WRITE-OK"
        && M8_PERC_HOST_OK_MARKER == "RAYNU-V-M8-PERC-HOST-OK"
        && M8_PERC_HOST_OK_MARKER != M8_PERC_LUN_OK_MARKER
        && M8_PERC_HOST_OK_MARKER != M8_PERC_WRITE_OK_MARKER
        && M8_PERC_LUN_OK_MARKER != M8_PERC_WRITE_OK_MARKER
        && M8_PERC_BOOT_OK_MARKER == "RAYNU-V-M8-PERC-BOOT-OK"
        && M8_PERC_HOST_OK_MARKER != M8_PERC_BOOT_OK_MARKER
        && M8_PERC_LUN_OK_MARKER != M8_PERC_BOOT_OK_MARKER
        && M8_PERC_WRITE_OK_MARKER != M8_PERC_BOOT_OK_MARKER
        && !adapter_reset_is_allowed()
}

/// Lab fixture plus the plan text. Host tests call this. It does not touch hardware.
pub fn prop_perc_host_package() -> bool {
    let plan = include_str!("../docs/m8_plan.md");
    let ubuntu = LdEntry {
        target_id: 0,
        size_bytes: LAB_UBUNTU0_BYTES,
    };
    let spare = LdEntry {
        target_id: 1,
        size_bytes: LAB_SPARE_BYTES,
    };
    let picked = pick_spare(&[ubuntu, spare]);
    let whole = LdEntry {
        target_id: 0,
        size_bytes: LAB_WHOLE_ARRAY_BYTES,
    };
    picked
        == Ok(SparePick {
            target_id: 1,
            size_bytes: LAB_SPARE_BYTES,
        })
        && classify_ld_bytes(LAB_UBUNTU0_BYTES) == LdClass::Ubuntu
        && classify_ld_bytes(IRON_LD0_BYTES) == LdClass::Ubuntu
        && classify_ld_bytes(LAB_SPARE_BYTES) == LdClass::Spare
        && classify_ld_bytes(IRON_LD1_BYTES) == LdClass::Spare
        && spare_read_target(pick_spare(&[
            LdEntry {
                target_id: 0,
                size_bytes: IRON_LD0_BYTES,
            },
            LdEntry {
                target_id: 1,
                size_bytes: IRON_LD1_BYTES,
            },
        ])) == Some(1)
        && spare_read_target(Err(PickError::UbuntuOnly)).is_none()
        && spare_last_lba(IRON_LD1_BYTES).is_some()
        && pack_ld_read16_polled(1, 0, 0x1006000).is_some()
        && pack_ld_read16_polled(1, spare_last_lba(IRON_LD1_BYTES).unwrap_or(0), 0x1006000)
            .is_some()
        && spare_write_lba(IRON_LD1_BYTES) == spare_last_lba(IRON_LD1_BYTES)
        && spare_write_lba(IRON_LD0_BYTES).is_none()
        && spare_write_lba(LAB_UBUNTU0_BYTES).is_none()
        && spare_write_lba(LAB_WHOLE_ARRAY_BYTES).is_none()
        && pack_ld_write16(1, 0, 1, 0x1006000, 512) == Err(FrameError::Lba0)
        && pack_ld_write16_last_polled(1, IRON_LD1_BYTES, 0x1006000).is_some()
        && pack_ld_write16_last_polled(1, IRON_LD0_BYTES, 0x1006000).is_none()
        && pack_ld_write16_last_polled(1, IRON_LD1_BYTES, 0).is_none()
        && perc_write_readback_matches(&perc_write_sector())
        && !perc_write_readback_matches(&[0u8; 16])
        && pack_ld_read16_polled(1, 0, 0).is_none()
        && pack_ld_read16_polled(1, 0, 0x1_0000_0000).is_none()
        && classify_ld_bytes(LAB_WHOLE_ARRAY_BYTES) == LdClass::Other
        && pick_spare(&[ubuntu]) == Err(PickError::UbuntuOnly)
        && pick_spare(&[whole]) == Err(PickError::NoSpare)
        && pick_spare(&[spare, spare]) == Err(PickError::ManySpares)
        && dcmd_is_allowed(MR_DCMD_LD_GET_LIST)
        && !dcmd_is_allowed(MR_DCMD_CTRL_SHUTDOWN)
        && !dcmd_is_allowed(MR_DCMD_CTRL_CACHE_FLUSH)
        && !dcmd_is_allowed(MR_DCMD_HIBERNATE_SHUTDOWN)
        && !dcmd_is_allowed(MR_DCMD_CLUSTER_RESET_ALL)
        && !dcmd_is_allowed(MR_DCMD_CLUSTER_RESET_LD)
        && fw_state_allows_mailbox(MFI_STATE_OPERATIONAL)
        && fw_state_allows_mailbox(MFI_STATE_READY)
        && !fw_state_allows_mailbox(MFI_STATE_FAULT)
        && !fw_state_allows_mailbox(MFI_STATE_FLUSH_CACHE)
        && !fw_state_allows_mailbox(MFI_STATE_OPERATIONAL | MFI_RESET_REQUIRED)
        && !fw_state_allows_mailbox(MFI_STATE_READY | MFI_STATE_FORCE_OCR)
        && fwstate_may_load(1, Some(0xF000_0000))
        && !fwstate_may_load(2, Some(0xF000_0000))
        && !fwstate_may_load(1, None)
        && !fwstate_may_load(0, None)
        && memory_bar64(0xF000_0000, 0) == Some(0xF000_0000)
        && memory_bar64(1, 0).is_none()
        && pci_cmd_for_fwstate_load(0) == PCI_CMD_MEMORY
        && !pci_cmd_newly_bus_master(0, pci_cmd_for_fwstate_load(0))
        && pci_cmd_for_fwstate_load(PCI_CMD_BUS_MASTER) & PCI_CMD_BUS_MASTER != 0
        && PERC_SCAN_BUS_LAST >= 0x18
        && PERC_SCAN_BUS_LAST < 0xFF
        && h740p_mini_subsys(PCI_VENDOR_DELL, PCI_SUBSYS_H740P_MINI_1FCD)
        && h740p_mini_subsys(PCI_VENDOR_DELL, PCI_SUBSYS_H740P_MINI_1FCF)
        && !h740p_mini_subsys(PCI_VENDOR_DELL, PCI_SUBSYS_H840)
        && !h740p_mini_subsys(PCI_VENDOR_DELL, PCI_SUBSYS_H740P_ADAPTER)
        && !h740p_mini_subsys(PCI_VENDOR_LSI, PCI_SUBSYS_H740P_MINI_1FCD)
        && h740p_mini_singleton(PCI_VENDOR_LSI, PCI_DEVICE_H740P_HARPOON, 1)
        && !h740p_mini_singleton(PCI_VENDOR_LSI, PCI_DEVICE_H740P_HARPOON, 2)
        && !h740p_mini_singleton(PCI_VENDOR_LSI, 0x005d, 1)
        && harpoon_fw_status_offset() == MFI_SCRATCH_PAD_0
        && harpoon_fw_status_offset() != MFI_OUTBOUND_MSG_0
        && fusion_reply_queues_ventura(0) == 1
        && fusion_reply_queues_ventura(1 << MR_MAX_REPLY_QUEUES_EXT_SHIFT) == 2
        && fusion_rdpq(MR_RDPQ_MODE_OFFSET)
        && !fusion_rdpq(0)
        && fusion_max_cmds(MFI_STATE_OPERATIONAL | 0x03F8) == 0x03F8
        && fusion_regs_look_unmapped(0, 0, 0, 0)
        && !fusion_regs_look_unmapped(MFI_STATE_OPERATIONAL, 0, 0, 0)
        && fw_state(IRON_FUSION_S0) == MFI_STATE_READY
        && !fw_state_allows_mailbox(IRON_FUSION_S0)
        && fusion_max_cmds(IRON_FUSION_S0) == 0x0fed
        && fusion_reply_queues_ventura(IRON_FUSION_S1) == 128
        && fusion_rdpq(IRON_FUSION_S1)
        && fusion_post_is_allowed(IRON_FUSION_S0)
        && fusion_post_is_allowed(MFI_STATE_READY | MFI_RESET_REQUIRED)
        && !fusion_post_is_allowed(MFI_STATE_OPERATIONAL)
        && !fusion_post_is_allowed(MFI_STATE_OPERATIONAL | 0x0fed)
        && !fusion_post_is_allowed(MFI_STATE_FAULT)
        && !fusion_post_is_allowed(MFI_STATE_FLUSH_CACHE)
        && !fusion_post_is_allowed(0)
        && !doorbell_transition_is_allowed()
        && MFI_RESET_FLAGS == 0x7
        && MFI_DOORBELL == 0
        && MFI_INBOUND_QUEUE_PORT == 0x40
        && MFI_INBOUND_LOW_QUEUE_PORT == 0xC0
        && MFA_REQUEST_FLAGS == 0x02
        && LD_LIST_FW_BYTES == 4104
        && FUSION_POLL_SECS <= 8
        && FUSION_DOORBELL_WAIT_SECS <= 4
        && pack_mfa_descriptor(0x1000) == Some(0x1002)
        && pack_mfa_descriptor(0x1001).is_none()
        && pack_mfa_descriptor(0x1_0000_0000).is_none()
        && FUSION_DMA_PAGES == 8
        && fusion_dma_base_ok(0x1000000)
        && fusion_dma_base_ok(0xFFFF_8000)
        && !fusion_dma_base_ok(0)
        && !fusion_dma_base_ok(0x1_0000_0000)
        && !fusion_dma_base_ok(0xFFFF_F000)
        && !fusion_dma_base_ok(0x1000_1001)
        && pci_cmd_for_fusion_post(0) == PCI_CMD_MEMORY | PCI_CMD_BUS_MASTER
        && pci_cmd_newly_bus_master(0, pci_cmd_for_fusion_post(0))
        && !pci_cmd_newly_bus_master(0, pci_cmd_for_fwstate_load(0))
        && host_never_prints_iron_perc_ok()
        && PERC_HOST_RESIDUAL_NOTE.contains("not iron")
        && PERC_HOST_RESIDUAL_NOTE.contains("scratch_pad_0")
        && plan.contains("M8.7")
        && plan.contains(M8_PERC_HOST_OK_MARKER)
        && plan.contains("skip PERC")
        && plan.contains("scratch_pad_0")
        && plan.contains("IOC init")
        && plan.contains("WRITE(16)")
        && plan.contains("LBA 0 is not written")
        && plan.contains(M8_PERC_WRITE_OK_MARKER)
        && plan.contains(M8_PERC_BOOT_OK_MARKER)
        && plan.contains("image copy")
        && PERC_HOST_RESIDUAL_NOTE.contains("LBA 0 is not written")
        && PERC_HOST_RESIDUAL_NOTE.contains("do not setup-disk")
        && image_copy_plan(IRON_LD1_BYTES, PERC_IMAGE_BYTES).is_some_and(|p| {
            p.sectors == 16_777_216
                && p.chunk_sectors == PERC_IMAGE_CHUNK_SECTORS
                && p.sectors - 1 < spare_last_lba(IRON_LD1_BYTES).unwrap_or(0)
        })
        && image_copy_plan(IRON_LD0_BYTES, PERC_IMAGE_BYTES).is_none()
        && image_copy_plan(LAB_UBUNTU0_BYTES, PERC_IMAGE_BYTES).is_none()
        && image_copy_plan(LAB_WHOLE_ARRAY_BYTES, PERC_IMAGE_BYTES).is_none()
        && image_copy_plan(IRON_LD1_BYTES, 512).is_none()
        && pack_ld_write16_image(IRON_LD1_BYTES, 1, 0, 8, 0x1006000).is_some()
        && pack_ld_write16_image(IRON_LD1_BYTES, 1, 0, 1, 0x1006000).is_some()
        && pack_ld_write16_image(IRON_LD0_BYTES, 1, 0, 1, 0x1006000).is_none()
        && pack_ld_write16_image(IRON_LD1_BYTES, 1, 1, 8, 0x1006000).is_none()
        && pack_ld_write16_image(IRON_LD1_BYTES, 1, 16_777_216, 1, 0x1006000).is_none()
        && pack_ld_write16(1, 0, 1, 0x1006000, 512) == Err(FrameError::Lba0)
        && {
            let mut peek = [0u8; 1024];
            peek[512..520].copy_from_slice(b"EFI PART");
            gpt_header_is_efi_part(&peek)
        }
        && !gpt_header_is_efi_part(&[0u8; 1024])
        && image_io_in_window(0, 512)
        && !image_io_in_window(PERC_IMAGE_BYTES, 512)
        && !image_io_in_window(1024, 128)
        && image_read_in_window(1024, 128)
        && image_read_slice(1024, 128, 0)
            .is_some_and(|s| s.lba == 2 && s.skip == 0 && s.take == 128)
        && image_read_slice(1152, 128, 0)
            .is_some_and(|s| s.lba == 2 && s.skip == 128 && s.take == 128)
        && image_read_slice(400, 200, 0)
            .is_some_and(|s| s.lba == 0 && s.skip == 400 && s.take == 112)
        && image_read_slice(400, 200, 112)
            .is_some_and(|s| s.lba == 1 && s.skip == 0 && s.take == 88)
        && image_read_slice(0, 0, 0).is_none()
        && image_backup_lba(&[0u8; 512]).is_none()
        && !image_backup_is_efi_part(&[0u8; 8])
        && 24576 + PERC_IMAGE_CHUNK_BYTES as usize + 32 <= 32768
        && !perc_image_boot_latched()
}

fn put_u16(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn put_u64(buf: &mut [u8], off: usize, v: u64) {
    buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

fn put_u32_be(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_be_bytes());
}

fn put_u64_be(buf: &mut [u8], off: usize, v: u64) {
    buf[off..off + 8].copy_from_slice(&v.to_be_bytes());
}

/// Post-EBS read of the H740P Mini register file. Host and QEMU take the empty stub.
///
/// Walks PCI config for `1000:0016` through [`PERC_SCAN_BUS_LAST`] (lab bus
/// `0x18` is inside that window). Iron `cc03d01b` printed `refuse count=2`.
/// Iron `2dd2b412` mapped only the Mini (`18:00.0`, `1028:1fcd`, BAR
/// `0x9d800000`) and read `outbound_msg_0` as zero. That offset is the xscale
/// status word. This function still prints it, then loads scratch pads
/// `0xB0`–`0xBC`. `allow` on the fusion line is [`fusion_post_is_allowed`]:
/// the READY nibble only. Iron `22ce3728` printed `allow=0` because the
/// previous image used [`fw_state_allows_mailbox`], which treats max-command
/// bits 0 and 7 as a reset request. All-zero scratch pads print `mapped=0`
/// and stop. The H840 BAR is never mapped. A READY nibble with RDPQ set
/// arms one IOC init. The post runs after the frame pool exists, from eight
/// pages below 4 GiB, to [`MFI_INBOUND_LOW_QUEUE_PORT`]. The doorbell is
/// not stored. The durable-LUN pick is not changed.
#[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
pub fn perc_fwstate_probe() {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
}

#[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
pub fn perc_post_armed() -> bool {
    false
}

#[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
pub fn perc_post_disarm() {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
}

#[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
pub fn perc_fusion_post_low(_base: u64) {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
pub fn perc_fwstate_probe() {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    use crate::boot::serial;
    use crate::mgmt::e1000_mmio::{pci_read32, pci_write32};

    serial::write_str("boot: perc fwstate scan bus_last=");
    write_hex8(PERC_SCAN_BUS_LAST);
    serial::write_line(" (not PERC-LUN-OK)");

    let mut harpoon = 0u32;
    let mut mini_count = 0u32;
    let mut found = (0u8, 0u8, 0u8);
    for bus in 0u8..=PERC_SCAN_BUS_LAST {
        for dev in 0u8..32 {
            for func in 0u8..8 {
                let id = pci_read32(bus, dev, func, 0);
                if id == 0xFFFF_FFFF {
                    if func == 0 {
                        break;
                    }
                    continue;
                }
                let vendor = id as u16;
                let device = (id >> 16) as u16;
                if vendor == PCI_VENDOR_LSI && device == PCI_DEVICE_H740P_HARPOON {
                    let ss = pci_read32(bus, dev, func, PCI_CFG_SUBSYS);
                    let subvendor = ss as u16;
                    let subdevice = (ss >> 16) as u16;
                    let mini = h740p_mini_subsys(subvendor, subdevice);
                    harpoon = harpoon.saturating_add(1);
                    if mini {
                        if mini_count == 0 {
                            found = (bus, dev, func);
                        }
                        mini_count = mini_count.saturating_add(1);
                    }
                    serial::write_str("boot: perc fwstate cand bdf=");
                    write_bdf(bus, dev, func);
                    serial::write_str(" sub=");
                    write_hex16(subvendor);
                    serial::write_byte(b':');
                    write_hex16(subdevice);
                    serial::write_str(" mini=");
                    serial::write_byte(if mini { b'1' } else { b'0' });
                    serial::write_line(" (not PERC-LUN-OK)");
                }
                if func == 0 {
                    let ht = (pci_read32(bus, dev, func, PCI_CFG_HEADER) >> 16) as u8;
                    if ht & 0x80 == 0 {
                        break;
                    }
                }
            }
        }
    }

    // Dummy BAR: this only checks mini_count == 1. The real BAR is read below.
    if !fwstate_may_load(mini_count, Some(0x10_0000)) {
        serial::write_str("boot: perc fwstate refuse mini=");
        write_dec(mini_count);
        serial::write_str(" harpoon=");
        write_dec(harpoon);
        serial::write_line(" (not PERC-LUN-OK)");
        return;
    }

    let (bus, dev, func) = found;
    let bar0 = pci_read32(bus, dev, func, PCI_CFG_BAR0);
    let bar1 = if bar0 & 0x4 != 0 {
        pci_read32(bus, dev, func, PCI_CFG_BAR1)
    } else {
        0
    };
    let Some(bar) = memory_bar64(bar0, bar1) else {
        serial::write_str("boot: perc fwstate refuse bdf=");
        write_bdf(bus, dev, func);
        serial::write_line(" bar=0 (not PERC-LUN-OK)");
        return;
    };
    if !fwstate_may_load(mini_count, Some(bar)) {
        serial::write_str("boot: perc fwstate refuse bdf=");
        write_bdf(bus, dev, func);
        serial::write_line(" bar=0 (not PERC-LUN-OK)");
        return;
    }

    let cmd_dw = pci_read32(bus, dev, func, PCI_CFG_COMMAND);
    let cmd = cmd_dw as u16;
    let next = pci_cmd_for_fwstate_load(cmd);
    let mse = next != cmd;
    if mse {
        // High half stays 0 so RW1C status bits are not cleared.
        // Bus master is unchanged: `next` only ORs memory space.
        debug_assert!(!pci_cmd_newly_bus_master(cmd, next));
        pci_write32(bus, dev, func, PCI_CFG_COMMAND, u32::from(next));
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    }

    // SAFETY: firmware-assigned H740P BAR; offset is outbound_msg_0.
    // UEFI identity map is still installed. One load. No doorbell.
    // KANI-TARGET: host tests cover the allow gate, not this load.
    let raw =
        unsafe { core::ptr::read_volatile((bar + u64::from(MFI_OUTBOUND_MSG_0)) as *const u32) };
    let allow = fw_state_allows_mailbox(raw);

    serial::write_str("boot: perc fwstate bdf=");
    write_bdf(bus, dev, func);
    serial::write_str(" bar=0x");
    write_hex64(bar);
    serial::write_str(" raw=0x");
    write_hex32(raw);
    serial::write_str(" allow=");
    serial::write_byte(if allow { b'1' } else { b'0' });
    serial::write_str(" mse=");
    serial::write_byte(if mse { b'1' } else { b'0' });
    serial::write_line(" (not PERC-LUN-OK)");

    // SAFETY: same firmware-assigned Mini BAR. Linux maps 8 KiB of it and
    // reads outbound_scratch_pad_0 as the Harpoon status word. Four aligned
    // loads. These loads do not store the doorbell. No H840.
    // KANI-TARGET: host tests cover the allow gate and the queue decoder.
    let load = |off: u32| unsafe { core::ptr::read_volatile((bar + u64::from(off)) as *const u32) };
    let s0 = load(MFI_SCRATCH_PAD_0);
    let s1 = load(MFI_SCRATCH_PAD_1);
    let s2 = load(MFI_SCRATCH_PAD_2);
    let s3 = load(MFI_SCRATCH_PAD_3);
    debug_assert!(!doorbell_transition_is_allowed());
    debug_assert!(!adapter_reset_is_allowed());
    let fallow = fusion_post_is_allowed(s0);
    let unmapped = fusion_regs_look_unmapped(s0, s1, s2, s3);
    let rdpq = !unmapped && fusion_rdpq(s1);

    serial::write_str("boot: perc fusion bdf=");
    write_bdf(bus, dev, func);
    serial::write_str(" s0=0x");
    write_hex32(s0);
    serial::write_str(" s1=0x");
    write_hex32(s1);
    serial::write_str(" s2=0x");
    write_hex32(s2);
    serial::write_str(" s3=0x");
    write_hex32(s3);
    serial::write_str(" allow=");
    serial::write_byte(if fallow { b'1' } else { b'0' });
    serial::write_str(" nibble=");
    write_hex_digit((s0 >> 28) as u8);
    serial::write_str(" maxcmds=");
    write_dec(u32::from(fusion_max_cmds(s0)));
    if unmapped {
        serial::write_str(" queues=na");
    } else {
        serial::write_str(" queues=");
        write_dec(fusion_reply_queues_ventura(s1));
    }
    serial::write_str(" rdpq=");
    serial::write_byte(if rdpq { b'1' } else { b'0' });
    serial::write_str(" mapped=");
    serial::write_byte(if unmapped { b'0' } else { b'1' });
    serial::write_str(" post=0");
    serial::write_line(" (not PERC-LUN-OK)");

    if unmapped || !fallow || !rdpq {
        serial::write_str("boot: perc ioc skip");
        if unmapped {
            serial::write_str(" mapped=0");
        } else if !fallow {
            serial::write_str(" allow=0");
        } else {
            serial::write_str(" rdpq=0");
        }
        serial::write_line(" (not PERC-LUN-OK)");
        return;
    }
    // Iron `83ae471e` skipped here: the BSS static was not below 4 GiB.
    // The frame pool is carved a few lines later (`phys=0x1000000` on that
    // boot). Arm the post; `leave_firmware` supplies the pages.
    // Single-threaded: this is before the scheduler. No spinlock.
    unsafe {
        core::ptr::addr_of_mut!(PERC_POST).write(PercPost {
            bar,
            bus,
            dev,
            func,
            armed: true,
        });
    }
    serial::write_line("boot: perc ioc dma=pool (not PERC-LUN-OK)");
}

/// Mini selected for one IOC init. Filled by [`perc_fwstate_probe`], consumed
/// by [`perc_fusion_post_low`]. Single-threaded post-EBS path.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
#[derive(Clone, Copy)]
struct PercPost {
    bar: u64,
    bus: u8,
    dev: u8,
    func: u8,
    armed: bool,
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
static mut PERC_POST: PercPost = PercPost {
    bar: 0,
    bus: 0,
    dev: 0,
    func: 0,
    armed: false,
};

/// True when the scratch pads asked for a post and the pool has not run yet.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
pub fn perc_post_armed() -> bool {
    unsafe { core::ptr::addr_of!(PERC_POST).read().armed }
}

/// Drop a pending post without touching the BAR.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
pub fn perc_post_disarm() {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    let mut slot = unsafe { core::ptr::addr_of!(PERC_POST).read() };
    slot.armed = false;
    unsafe {
        core::ptr::addr_of_mut!(PERC_POST).write(slot);
    }
}

/// Post using `base`, eight pages from the frame pool.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
pub fn perc_fusion_post_low(base: u64) {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    let slot = unsafe { core::ptr::addr_of!(PERC_POST).read() };
    unsafe {
        core::ptr::addr_of_mut!(PERC_POST).write(PercPost {
            armed: false,
            ..slot
        });
    }
    if !slot.armed {
        return;
    }
    perc_fusion_post(slot.bar, slot.bus, slot.dev, slot.func, base);
}

/// Byte offsets inside the eight frame-pool pages. Each region starts on
/// its own page so the MFA low byte stays clear. The LD list is the full
/// 256-entry firmware struct (4104 bytes), not the 64-entry parser cap.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
const DMA_OFF_IOC: usize = 4096;
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
const DMA_OFF_IO: usize = 8192;
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
const DMA_OFF_RDPQ: usize = 12288;
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
const DMA_OFF_REPLY: usize = 16384;
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
const DMA_OFF_DCMD: usize = 20480;
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
const DMA_OFF_LD: usize = 24576;
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
const DMA_BYTES: usize = 32768;

/// One IOC init, then one LD list if that status is 0.
///
/// `base` is the physical address of eight frame-pool pages. Prints the post
/// line before the 64-bit store. A doorbell bit 0 that stays set skips the
/// post. The doorbell register is never written. Bus master is set on this
/// Mini only, and only after the skip checks pass.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_fusion_post(bar: u64, bus: u8, dev: u8, func: u8, base: u64) {
    use crate::boot::serial;
    use crate::mgmt::e1000_mmio::{pci_read32, pci_write32};

    PERC_IMAGE_GPT_OK.store(false, core::sync::atomic::Ordering::Release);
    PERC_IMAGE_BOOT.store(false, core::sync::atomic::Ordering::Release);

    debug_assert_eq!(DMA_OFF_IOC, 4096);
    debug_assert_eq!(DMA_BYTES, (FUSION_DMA_PAGES as usize) * 4096);
    if !fusion_dma_base_ok(base) {
        serial::write_str("boot: perc ioc skip above4g phys=0x");
        write_hex64(base);
        serial::write_line(" (not PERC-LUN-OK)");
        return;
    }
    serial::write_str("boot: perc ioc dma phys=0x");
    write_hex64(base);
    serial::write_line(" (not PERC-LUN-OK)");
    let dma = base as *mut u8;
    let init_phys = base;
    let ioc_phys = base + DMA_OFF_IOC as u64;
    let io_phys = base + DMA_OFF_IO as u64;
    let rdpq_phys = base + DMA_OFF_RDPQ as u64;
    let reply_phys = base + DMA_OFF_REPLY as u64;
    let dcmd_phys = base + DMA_OFF_DCMD as u64;
    let ld_phys = base + DMA_OFF_LD as u64;

    // SAFETY: firmware-assigned Mini BAR. One load of the doorbell. No store.
    // KANI-TARGET: host tests keep doorbell_transition_is_allowed false.
    let db = unsafe { core::ptr::read_volatile((bar + u64::from(MFI_DOORBELL)) as *const u32) };
    serial::write_str("boot: perc ioc db=0x");
    write_hex32(db);
    serial::write_line(" (not PERC-LUN-OK)");
    if db & 1 != 0 {
        let start = crate::arch::cpu::rdtsc();
        let budget = fusion_poll_cycles(
            crate::boot::raynu_f_flag::tsc_hz(),
            FUSION_DOORBELL_WAIT_SECS,
        );
        let mut still = db;
        while still & 1 != 0 && crate::arch::cpu::rdtsc().wrapping_sub(start) < budget {
            core::hint::spin_loop();
            // SAFETY: same doorbell load. Still no store.
            still =
                unsafe { core::ptr::read_volatile((bar + u64::from(MFI_DOORBELL)) as *const u32) };
        }
        if still & 1 != 0 {
            serial::write_line("boot: perc ioc skip dbbusy=1 (not PERC-LUN-OK)");
            return;
        }
    }

    let Some(desc) = pack_mfa_descriptor(init_phys) else {
        serial::write_line("boot: perc ioc skip frame (not PERC-LUN-OK)");
        return;
    };
    let Some(msg) = pack_ioc_init_request(io_phys, rdpq_phys) else {
        serial::write_line("boot: perc ioc skip frame (not PERC-LUN-OK)");
        return;
    };
    let Some(entry) = pack_rdpq_entry(reply_phys) else {
        serial::write_line("boot: perc ioc skip frame (not PERC-LUN-OK)");
        return;
    };
    let Some(frame) = pack_mfi_init_frame(ioc_phys) else {
        serial::write_line("boot: perc ioc skip frame (not PERC-LUN-OK)");
        return;
    };

    let cmd_dw = pci_read32(bus, dev, func, PCI_CFG_COMMAND);
    let next = pci_cmd_for_fusion_post(cmd_dw as u16);
    debug_assert!(
        pci_cmd_newly_bus_master(cmd_dw as u16, next) || cmd_dw as u16 & PCI_CMD_BUS_MASTER != 0
    );
    // High half stays 0 so RW1C status bits are not cleared.
    pci_write32(bus, dev, func, PCI_CFG_COMMAND, u32::from(next));
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);

    // SAFETY: eight frame-pool pages, identity-mapped, below 4 GiB. The bump
    // keeps them (they are not returned to a guest). Zero, then fill the
    // reply queue with 0xFF the way Linux does. No H840 pointer is formed.
    // KANI-TARGET: host tests cover the packed bytes, not this copy.
    unsafe {
        core::ptr::write_bytes(dma, 0, DMA_BYTES);
        let reply = dma.add(DMA_OFF_REPLY);
        core::ptr::write_bytes(reply, 0xFF, usize::from(FUSION_REPLY_Q_DEPTH) * 8);
        core::ptr::copy_nonoverlapping(entry.as_ptr(), dma.add(DMA_OFF_RDPQ), entry.len());
        core::ptr::copy_nonoverlapping(msg.as_ptr(), dma.add(DMA_OFF_IOC), msg.len());
        core::ptr::copy_nonoverlapping(frame.as_ptr(), dma, frame.len());
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);

    serial::write_str("boot: perc ioc post bdf=");
    write_bdf(bus, dev, func);
    serial::write_str(" port=c0 frame=0x");
    write_hex64(init_phys);
    serial::write_str(" desc=0x");
    write_hex64(desc);
    serial::write_str(" bm=1");
    serial::write_line(" (not PERC-LUN-OK)");

    // SAFETY: Mini BAR + 0xC0. One 64-bit store. Not the legacy port 0x40.
    // Not the doorbell. Ventura requires the 64-bit write.
    // KANI-TARGET: host tests reject an unaligned descriptor.
    unsafe {
        core::ptr::write_volatile(
            (bar + u64::from(MFI_INBOUND_LOW_QUEUE_PORT)) as *mut u64,
            desc,
        );
    }
    let (st, timed_out) = poll_mfi_status(dma);
    serial::write_str("boot: perc ioc status=0x");
    write_hex8(st);
    serial::write_str(" to=");
    serial::write_byte(if timed_out { b'1' } else { b'0' });
    serial::write_line(" (not PERC-LUN-OK)");
    if timed_out || st != MFI_STAT_OK {
        return;
    }

    let Some(dcmd) = pack_ld_get_list_polled(1, ld_phys, LD_LIST_FW_BYTES) else {
        serial::write_line("boot: perc ld skip frame (not PERC-LUN-OK)");
        return;
    };
    let Some(ld_desc) = pack_mfa_descriptor(dcmd_phys) else {
        serial::write_line("boot: perc ld skip frame (not PERC-LUN-OK)");
        return;
    };
    // SAFETY: same eight pages. The DCMD frame is a different page from the init frame.
    unsafe {
        let dcmd_ptr = dma.add(DMA_OFF_DCMD);
        core::ptr::write_bytes(dcmd_ptr, 0, 4096);
        core::ptr::copy_nonoverlapping(dcmd.as_ptr(), dcmd_ptr, dcmd.len());
        let ld_ptr = dma.add(DMA_OFF_LD);
        core::ptr::write_bytes(ld_ptr, 0, LD_LIST_FW_BYTES as usize);
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);

    serial::write_str("boot: perc ld post bdf=");
    write_bdf(bus, dev, func);
    serial::write_str(" port=c0 frame=0x");
    write_hex64(dcmd_phys);
    serial::write_str(" desc=0x");
    write_hex64(ld_desc);
    serial::write_str(" bytes=");
    write_dec(LD_LIST_FW_BYTES);
    serial::write_line(" (not PERC-LUN-OK)");

    // SAFETY: second MFA store to the same low queue port. Still not a doorbell.
    unsafe {
        core::ptr::write_volatile(
            (bar + u64::from(MFI_INBOUND_LOW_QUEUE_PORT)) as *mut u64,
            ld_desc,
        );
    }
    let dcmd_ptr = unsafe { dma.add(DMA_OFF_DCMD) };
    let (lst, lto) = poll_mfi_status(dcmd_ptr);
    let mut spare: Option<SparePick> = None;
    serial::write_str("boot: perc ld status=0x");
    write_hex8(lst);
    serial::write_str(" to=");
    serial::write_byte(if lto { b'1' } else { b'0' });
    if !lto && lst == MFI_STAT_OK {
        // DMA pages stay armed with BYTES still 0 so a later SPA attach
        // can write without another boot. A picked VD sets BYTES below.
        perc_note_dma(bar, dcmd_phys, base + DMA_OFF_LD as u64);
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        // SAFETY: firmware wrote at most LD_LIST_FW_BYTES into this page.
        let buf =
            unsafe { core::slice::from_raw_parts(dma.add(DMA_OFF_LD), LD_LIST_FW_BYTES as usize) };
        match parse_ld_list(buf, 512) {
            Ok(list) => {
                serial::write_str(" n=");
                write_dec(list.count as u32);
                let show = list.count.min(4);
                for i in 0..show {
                    let e = list.entries[i];
                    serial::write_str(" id=");
                    write_dec(u32::from(e.target_id));
                    serial::write_str(" class=");
                    serial::write_str(match classify_ld_bytes(e.size_bytes) {
                        LdClass::Ubuntu => "ubuntu",
                        LdClass::Spare => "spare",
                        LdClass::Other => "other",
                    });
                    serial::write_str(" bytes=");
                    write_dec64(e.size_bytes);
                }
                match pick_spare(&list.entries[..list.count]) {
                    Ok(p) => {
                        serial::write_str(" pick=");
                        write_dec(u32::from(p.target_id));
                        spare = Some(p);
                    }
                    Err(PickError::UbuntuOnly) => serial::write_str(" pick=ubuntu"),
                    Err(PickError::NoSpare) => serial::write_str(" pick=none"),
                    Err(PickError::ManySpares) => serial::write_str(" pick=many"),
                }
                spare = c4_choose_vd(bar, &list, dcmd_phys, base + DMA_OFF_LD as u64);
            }
            Err(_) => serial::write_str(" parse=0"),
        }
    }
    serial::write_line(" (not PERC-LUN-OK)");

    let Some(picked) = spare else {
        serial::write_line("boot: perc read skip pick (not PERC-LUN-OK)");
        return;
    };
    let Some(target) = spare_read_target(Ok(picked)) else {
        serial::write_line("boot: perc read skip pick (not PERC-LUN-OK)");
        return;
    };
    let data_phys = base + DMA_OFF_LD as u64;
    let bytes = picked.size_bytes;

    serial::write_str("boot: perc read post bdf=");
    write_bdf(bus, dev, func);
    serial::write_str(" port=c0 id=");
    write_dec(u32::from(target));
    serial::write_str(" lba=0 blocks=1 frame=0x");
    write_hex64(dcmd_phys);
    serial::write_str(" data=0x");
    write_hex64(data_phys);
    serial::write_line(" (not PERC-LUN-OK)");

    let Some((rst, rto)) = issue_ld_read16(bar, target, 0, dcmd_phys, data_phys) else {
        serial::write_line("boot: perc read skip frame (not PERC-LUN-OK)");
        return;
    };
    serial::write_str("boot: perc read status=0x");
    write_hex8(rst);
    serial::write_str(" to=");
    serial::write_byte(if rto { b'1' } else { b'0' });
    if !rto && rst == MFI_STAT_OK {
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        serial::write_str(" ok sig=");
        // SAFETY: firmware wrote at most 512 bytes at data_phys. Print 16.
        let sig = unsafe { core::slice::from_raw_parts(data_phys as *const u8, 16) };
        for b in sig {
            write_hex8(*b);
        }
    }
    serial::write_line(" (not PERC-LUN-OK)");
    if rto || rst != MFI_STAT_OK {
        serial::write_line("boot: perc read2 skip status (not PERC-LUN-OK)");
        return;
    }

    let Some(last) = spare_last_lba(bytes) else {
        serial::write_line("boot: perc read2 skip lba (not PERC-LUN-OK)");
        return;
    };
    serial::write_str("boot: perc read2 post bdf=");
    write_bdf(bus, dev, func);
    serial::write_str(" port=c0 id=");
    write_dec(u32::from(target));
    serial::write_str(" lba=");
    write_dec64(last);
    serial::write_str(" blocks=1 frame=0x");
    write_hex64(dcmd_phys);
    serial::write_str(" data=0x");
    write_hex64(data_phys);
    serial::write_line(" (not PERC-LUN-OK)");

    let Some((rst2, rto2)) = issue_ld_read16(bar, target, last, dcmd_phys, data_phys) else {
        serial::write_line("boot: perc read2 skip frame (not PERC-LUN-OK)");
        return;
    };
    serial::write_str("boot: perc read2 status=0x");
    write_hex8(rst2);
    serial::write_str(" to=");
    serial::write_byte(if rto2 { b'1' } else { b'0' });
    if !rto2 && rst2 == MFI_STAT_OK {
        serial::write_str(" ok");
    }
    serial::write_line(" (not PERC-LUN-OK)");
    if rto2 || rst2 != MFI_STAT_OK {
        serial::write_line("boot: perc virtio skip read2 (not PERC-LUN-OK)");
        return;
    }

    perc_load_nic_catalog(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_audit_chain(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_autostart(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_fw_update(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_host_addr(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_port_roles(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_seeds(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_operator(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_rbac(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_guest_cpu(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_guest_pin(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_guest_quota(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_guest_name(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_backup(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_idrac(bar, target, bytes, dcmd_phys, data_phys);
    perc_load_host_cert(bar, target, bytes, dcmd_phys, data_phys);

    // The read chain already lived. A write miss still arms read-only virtio.
    perc_spare_write_last(bar, bus, dev, func, target, bytes, dcmd_phys, data_phys);
    // Image copy may write spare LBA 0. A miss still arms read-only virtio.
    perc_image_copy(bar, target, bytes, dcmd_phys, data_phys);

    perc_spare_arm(bar, target, bytes, data_phys, dcmd_phys);
    perc_bind_disk_store(bar, target, bytes, dcmd_phys, data_phys);
    if perc_image_boot_latched() {
        serial::write_line(
            "boot: perc virtio ro hidden (vda is the 8 GiB image; not PERC-BOOT-OK)",
        );
        serial::write_line(
            "boot: perc image latched — HTTPS will wait for SPA boot or reinstall (not PERC-BOOT-OK)",
        );
    } else {
        serial::write_str("boot: perc virtio ro id=");
        write_dec(u32::from(target));
        serial::write_str(" bytes=");
        write_dec64(bytes);
        serial::write_line(" (not PERC-LUN-OK)");
    }
}

/// Read the NIC catalog sector into the SPA panel. One READ(16) of the
/// reserved LBA. A miss or a sector that is not a catalog leaves the panel
/// empty. Does not write. Does not print a PERC marker.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_nic_catalog(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::guest_nic::catalog_lba(bytes) else {
        serial::write_line("boot: perc nic catalog skip lba");
        return;
    };
    serial::write_str("boot: perc nic catalog rd lba=");
    write_dec64(lba);
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line(" skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_str(" status=0x");
        write_hex8(st);
        serial::write_line(" (panel stays empty)");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the 512-byte payload page. Copy
    // it out before the probe write reuses the page.
    // KANI-TARGET: host tests cover decode, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    crate::mgmt::guest_nic::restore_from_sector(&sector);
    let mut n = 0u32;
    let cat = crate::mgmt::guest_nic::panel_snapshot();
    for i in 0..8 {
        if cat.slot(i).is_some() {
            n += 1;
        }
    }
    serial::write_str(" n=");
    write_dec(n);
    serial::write_line("");
}

/// Read the 16-sector audit image that sits before the NIC catalog and
/// continue the boot ring from it. A missing or bad image leaves the ring
/// as this boot started it. Does not write. Does not print a PERC marker.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_audit_chain(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(base) = audit_image_lba(bytes) else {
        serial::write_line("boot: audit chain skip lba");
        return;
    };
    let mut image = [0u8; crate::audit::persist::IMAGE_BYTES];
    for i in 0..16u64 {
        let Some((st, timed_out)) = issue_ld_read16(bar, target, base + i, frame_phys, data_phys)
        else {
            serial::write_line("boot: audit chain rd skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line("boot: audit chain rd skip status");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        // SAFETY: the READ(16) completed into the 512-byte payload page.
        // KANI-TARGET: host tests cover the image, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(
                data_phys as *const u8,
                image.as_mut_ptr().add((i as usize) * 512),
                512,
            );
        }
    }
    if crate::audit::integrity::adopt_boot_image(&image) {
        serial::write_str("boot: audit chain rd lba=");
        write_dec64(base);
        serial::write_str(" n=");
        write_dec(crate::audit::integrity::boot_ring_len() as u32);
        serial::write_line("");
    } else {
        serial::write_line("boot: audit chain rd none");
    }
}

/// Read the autostart sector. A miss leaves the SPA wait in place.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_autostart(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::guest_autostart::autostart_lba(bytes) else {
        serial::write_line("boot: B5 autostart skip lba");
        return;
    };
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: B5 autostart rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: B5 autostart rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the sector, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    if crate::mgmt::guest_autostart::restore(&sector) {
        serial::write_str("boot: B5 autostart rd lba=");
        write_dec64(lba);
        serial::write_str(" n=");
        write_dec(u32::from(crate::mgmt::guest_autostart::saved_count()));
        serial::write_line("");
    } else {
        serial::write_line("boot: B5 autostart none");
    }
}

/// First LBA of the audit image. Sixteen sectors, ending where the NIC
/// catalog starts. `None` for anything that is not the spare.
pub fn audit_image_lba(size_bytes: u64) -> Option<u64> {
    let cat = crate::mgmt::guest_nic::catalog_lba(size_bytes)?;
    let lba = cat.checked_sub(AUDIT_PERSIST_BYTES / 512)?;
    if lba == 0 {
        None
    } else {
        Some(lba)
    }
}

/// Last TSC of an audit-image flush attempt. Zero means none yet.
/// The SPA wait and the coexist idle both call the flush on a tight loop,
/// and each HTTP accept records `AuthAllowed`, which stages the image again.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
static AUDIT_FLUSH_LAST_TSC: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Write the staged audit image while no product guest owns the CPU.
/// Sixteen WRITE(16)s, then sixteen READs. The NIC catalog LBA is not written.
/// A new stage sooner than two seconds is left for the next call.
pub fn flush_audit_chain() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_audit_chain_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_audit_chain_uefi() {
    use crate::boot::serial;
    if crate::mgmt::guest_slots::any_guest_on() || !crate::audit::persist::staged_on() {
        return;
    }
    let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
    let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
    let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
    let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
    let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
    let Some(base) = audit_image_lba(bytes) else {
        return;
    };
    if bar == 0 || frame == 0 || data == 0 {
        return;
    }
    let Some((gen, _)) = crate::audit::persist::staged_sector(0) else {
        return;
    };
    let now = crate::arch::cpu::rdtsc();
    let gap = crate::mgmt::xhci::usb_tsc_ticks_for_ms(crate::boot::raynu_f_flag::tsc_hz(), 2_000);
    let last = AUDIT_FLUSH_LAST_TSC.load(core::sync::atomic::Ordering::Acquire);
    if !crate::audit::persist::flush_interval_elapsed(last, now, gap) {
        return;
    }
    // Arm before the WRITEs so a poll that re-enters this function does not
    // start a second image while the first is still on the wire.
    AUDIT_FLUSH_LAST_TSC.store(now, core::sync::atomic::Ordering::Release);
    for i in 0..16usize {
        let Some((_, sector)) = crate::audit::persist::staged_sector(i) else {
            return;
        };
        // staged_sector has dropped the persist lock. One sector per hold
        // so a guest PERC transfer can run between sectors.
        let wrote = {
            let _perc = crate::mgmt::perc_lock::Guard::lock();
            let Some((st, timed_out)) =
                issue_ld_write16_sector(bar, target, base + i as u64, frame, data, &sector)
            else {
                return;
            };
            !(timed_out || st != MFI_STAT_OK)
        };
        if !wrote {
            serial::write_line("boot: audit chain wr skip status");
            return;
        }
    }
    for i in 0..16usize {
        let Some((_, sector)) = crate::audit::persist::staged_sector(i) else {
            return;
        };
        let matched = {
            let _perc = crate::mgmt::perc_lock::Guard::lock();
            let Some((st, timed_out)) = issue_ld_read16(bar, target, base + i as u64, frame, data)
            else {
                return;
            };
            if timed_out || st != MFI_STAT_OK {
                return;
            }
            core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
            let mut back = [0u8; 512];
            // SAFETY: the READ(16) completed into the payload page.
            // KANI-TARGET: host tests cover the image bytes, not this load.
            unsafe {
                core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
            }
            back == sector
        };
        if !matched {
            serial::write_line("boot: audit chain wr mismatch");
            return;
        }
    }
    crate::audit::persist::ack_staged(gen);
    serial::write_str("boot: audit chain wr lba=");
    write_dec64(base);
    serial::write_line(" match");
}

/// Write a staged NIC catalog while no product guest owns the CPU.
/// One WRITE(16) of the reserved LBA, then a READ. The probe LBA is not
/// this LBA. LBA 0 is not encoded. No doorbell.
pub fn flush_nic_catalog() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_nic_catalog_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_nic_catalog_uefi() {
    use crate::boot::serial;
    if crate::mgmt::guest_slots::any_guest_on() {
        return;
    }
    let Some((gen, sector)) = crate::mgmt::guest_nic::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = crate::mgmt::guest_nic::catalog_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str("boot: perc nic catalog wr lba=");
        write_dec64(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_str(" status=0x");
            write_hex8(st);
            serial::write_line(" (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::mgmt::guest_nic::ack_dirty(gen);
        serial::write_line(" match");
    }
}

/// Read the A7 header. A miss leaves slot 0 with nothing pending.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_fw_update(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(map) = crate::mgmt::fw_update::fw_map(bytes) else {
        serial::write_line("boot: A7 skip lba");
        return;
    };
    let lba = map.header_lba;
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: A7 rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: A7 rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the header, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    if crate::mgmt::fw_update::restore(&sector) {
        let rec = crate::mgmt::fw_update::record();
        serial::write_str("boot: A7 rd lba=");
        write_dec64(lba);
        serial::write_str(" slot=");
        write_dec(u32::from(rec.active));
        serial::write_str(" pending=");
        match rec.pending {
            None => serial::write_str("none"),
            Some(p) => write_dec(u32::from(p)),
        }
        serial::write_line("");
        if crate::mgmt::fw_update::ack_stick_write() {
            serial::write_line("boot: A7 stick clear");
        }
        if crate::mgmt::fw_update::ack_stick_restore() {
            serial::write_line("boot: A7 stick restore clear");
        }
    } else {
        serial::write_line("boot: A7 none");
    }
}

/// One A7 sector is on the PERC. A nested flush must not reuse the frame.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
static A7_FLUSH_BUSY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Write one staged A7 sector. The guest keeps running.
///
/// One WRITE(16) and its read-back finish before this returns, on the same
/// PERC frame the guest disk uses between VM exits. Image sectors go out
/// before the header. LBA 0 is not encoded. A nested call is skipped.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_fw_update_uefi() {
    use crate::boot::serial;
    if A7_FLUSH_BUSY.swap(true, core::sync::atomic::Ordering::AcqRel) {
        return;
    }
    struct ClearBusy;
    impl Drop for ClearBusy {
        fn drop(&mut self) {
            A7_FLUSH_BUSY.store(false, core::sync::atomic::Ordering::Release);
        }
    }
    let _clear = ClearBusy;
    let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
    let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
    let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
    let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
    let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
    if bar == 0 || frame == 0 || data == 0 {
        return;
    }
    let sector = if let Some((lba, sector)) = crate::mgmt::fw_update::next_image_sector(bytes) {
        (lba, sector, false)
    } else if let Some(sector) = crate::mgmt::fw_update::copy_header() {
        let Some(map) = crate::mgmt::fw_update::fw_map(bytes) else {
            return;
        };
        (map.header_lba, sector, true)
    } else {
        return;
    };
    let (lba, sector, header) = sector;
    // next_image_sector / copy_header have dropped the fw_update lock.
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            return;
        };
        if rto || rst != MFI_STAT_OK {
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        back == sector
    };
    if !matched {
        return;
    }
    if header {
        crate::mgmt::fw_update::ack_header();
        serial::write_str("boot: A7 wr lba=");
        write_dec64(lba);
        serial::write_line(" match");
    } else {
        crate::mgmt::fw_update::ack_image_sector();
    }
}

/// Write a staged autostart sector while no product guest owns the CPU.
/// One WRITE(16), then a READ. The audit image and the NIC catalog are not
/// this LBA. LBA 0 is not encoded. No doorbell.
pub fn flush_autostart() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_fw_update_uefi();
        flush_autostart_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_autostart_uefi() {
    use crate::boot::serial;
    if crate::mgmt::guest_slots::any_guest_on() {
        return;
    }
    let Some((gen, sector)) = crate::mgmt::guest_autostart::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = crate::mgmt::guest_autostart::autostart_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str("boot: B5 autostart wr lba=");
        write_dec64(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line(" (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::mgmt::guest_autostart::ack_dirty(gen);
        serial::write_line(" match");
    }
}

/// Read the host-address sector. A miss leaves DHCP in place.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_host_addr(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::host_addr::addr_lba(bytes) else {
        serial::write_line("boot: D9 host addr skip lba");
        return;
    };
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: D9 host addr rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: D9 host addr rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the sector, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    if crate::mgmt::host_addr::restore(&sector) {
        serial::write_str("boot: D9 host addr rd lba=");
        write_dec64(lba);
        serial::write_line(" static");
    } else {
        serial::write_line("boot: D9 host addr dhcp");
    }
}

/// Write a staged host-address sector. One WRITE(16), then a READ.
/// The autostart sector, the audit image, and the NIC catalog are not this
/// LBA. LBA 0 is not encoded. No doorbell.
///
/// The Save click usually arrives while Ubuntu is up. The guest disk is not
/// this LBA, and the WRITE is polled to completion on this VM exit before
/// the guest runs again, so the flush does not wait for the guest to stop.
pub fn flush_host_addr() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_host_addr_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_host_addr_uefi() {
    use crate::boot::serial;
    let Some((gen, sector)) = crate::mgmt::host_addr::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = crate::mgmt::host_addr::addr_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str_nowait("boot: D9 host addr wr lba=");
        write_dec64_nowait(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line_nowait(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line_nowait(" (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line_nowait(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line_nowait(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line_nowait(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::mgmt::host_addr::ack_dirty(gen);
        serial::write_line_nowait(" match");
    }
}

/// Read the port-role sector. A miss leaves dual function 0 / 1.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_port_roles(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::port_roles::port_roles_lba(bytes) else {
        serial::write_line("boot: D12 port roles skip lba");
        return;
    };
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: D12 port roles rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: D12 port roles rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the sector, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    if crate::mgmt::port_roles::restore(&sector) {
        serial::write_str("boot: D12 port roles rd lba=");
        write_dec64(lba);
        serial::write_line(" set");
    } else {
        serial::write_line("boot: D12 port roles default");
    }
}

/// Read the 16 cloud-init seed slots. A miss leaves that slot empty.
/// COM2 prints the count only. SSH keys stay off the wire.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_seeds(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(base) = crate::mgmt::cloud_init::seed_lba(bytes) else {
        serial::write_line("boot: B12 seed skip lba");
        return;
    };
    let mut n = 0u64;
    for i in 0..crate::mgmt::cloud_init::SEED_SLOTS {
        let lba = base + (i as u64) * (crate::mgmt::cloud_init::SEED_SLOT_SECTORS as u64);
        let Some(a) = read_ld_sector(bar, target, lba, frame_phys, data_phys) else {
            continue;
        };
        let Some(b) = read_ld_sector(bar, target, lba + 1, frame_phys, data_phys) else {
            continue;
        };
        let mut rec = [0u8; 1024];
        rec[..512].copy_from_slice(&a);
        rec[512..].copy_from_slice(&b);
        if crate::mgmt::cloud_init::restore_slot(i, &rec) {
            n += 1;
        }
    }
    serial::write_str("boot: B12 seed rd lba=");
    write_dec64(base);
    serial::write_str(" n=");
    write_dec64(n);
    serial::write_byte(b'\n');
}

#[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
fn perc_load_seeds(_bar: u64, _target: u8, _bytes: u64, _frame_phys: u64, _data_phys: u64) {}

/// Write dirty cloud-init seed slots. PercLock stays outside `SEED_LOCK`.
/// COM2 never prints the key. A mismatch leaves the slot dirty for retry.
pub fn flush_seeds() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_seeds_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_seeds_uefi() {
    use crate::boot::serial;
    loop {
        let Some((idx, rec, gen)) = crate::mgmt::cloud_init::copy_dirty() else {
            return;
        };
        // `copy_dirty` has dropped SEED_LOCK. PercLock covers the spare mailbox
        // only. `ack_dirty` takes SEED_LOCK again, so it stays outside this scope.
        let matched = {
            let _perc = crate::mgmt::perc_lock::Guard::lock();
            let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
            let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
            let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
            let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
            let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
            let Some(base) = crate::mgmt::cloud_init::seed_lba(bytes) else {
                return;
            };
            if bar == 0 || frame == 0 || data == 0 {
                return;
            }
            let lba = base + (idx as u64) * 2;
            serial::write_str_nowait("boot: B12 seed wr lba=");
            write_dec64_nowait(lba);
            let mut a = [0u8; 512];
            let mut b = [0u8; 512];
            a.copy_from_slice(&rec[..512]);
            b.copy_from_slice(&rec[512..]);
            let ok = write_sector_readback(bar, target, lba, frame, data, &a)
                && write_sector_readback(bar, target, lba + 1, frame, data, &b);
            if ok {
                serial::write_line_nowait(" match");
            } else {
                serial::write_line_nowait(" mismatch");
            }
            ok
        };
        if matched {
            crate::mgmt::cloud_init::ack_dirty(idx, gen);
        } else {
            return;
        }
    }
}

/// Write a staged port-role sector. One WRITE(16), then a READ.
/// The iDRAC sector, the host-address sector, and the NIC catalog are not
/// this LBA. LBA 0 is not encoded. No doorbell. The live rings stay bound.
pub fn flush_port_roles() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_port_roles_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_port_roles_uefi() {
    use crate::boot::serial;
    let Some((gen, sector)) = crate::mgmt::port_roles::copy_dirty() else {
        return;
    };
    // `copy_dirty` has dropped SLOT_LOCK. PercLock covers the spare mailbox
    // only. `ack_dirty` takes SLOT_LOCK again, so it stays outside this scope
    // (ADR-027: SlotTableLock before PercLock; never both).
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = crate::mgmt::port_roles::port_roles_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str_nowait("boot: D12 port roles wr lba=");
        write_dec64_nowait(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line_nowait(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line_nowait(" (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line_nowait(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line_nowait(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line_nowait(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::mgmt::port_roles::ack_dirty(gen);
        serial::write_line_nowait(" match");
    }
}

/// Read the operator sector. A miss leaves the lab latch in place.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_operator(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::operator::operator_lba(bytes) else {
        serial::write_line("boot: E6 operator skip lba");
        return;
    };
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: E6 operator rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: E6 operator rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the sector, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    if crate::mgmt::operator::restore(&sector) {
        serial::write_str("boot: E6 operator rd lba=");
        write_dec64(lba);
        serial::write_line(" set");
    } else {
        serial::write_line("boot: E6 operator absent");
    }
}

/// Read the E7 RBAC sector. A miss leaves the extra-account table empty.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_rbac(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::rbac::rbac_lba(bytes) else {
        serial::write_line("boot: E7 rbac skip lba");
        return;
    };
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: E7 rbac rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: E7 rbac rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the sector, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    if crate::mgmt::rbac::restore(&sector) {
        serial::write_str("boot: E7 rbac rd lba=");
        write_dec64(lba);
        serial::write_line(" set");
    } else {
        serial::write_line("boot: E7 rbac absent");
    }
}

/// Read the vCPU-count sector. A miss leaves every row at 1.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_guest_cpu(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::guest_cpu::cpu_lba(bytes) else {
        serial::write_line("boot: B7 cpu skip lba");
        return;
    };
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: B7 cpu rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: B7 cpu rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the sector, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    crate::mgmt::guest_cpu::restore(&sector);
    serial::write_str("boot: B7 cpu rd lba=");
    write_dec64(lba);
    serial::write_line(" set");
}

/// Read the B17 pin sector. A miss leaves every disk on auto placement.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_guest_pin(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::guest_pin::pin_lba(bytes) else {
        serial::write_line("boot: B17 pin skip lba");
        return;
    };
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: B17 pin rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: B17 pin rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the sector, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    let n = crate::mgmt::guest_pin::restore(&sector);
    serial::write_str("boot: B17 pin rd lba=");
    write_dec64(lba);
    serial::write_str(" n=");
    write_dec64(n as u64);
    serial::write_line("");
}

/// Read the B18 quota sector. A miss leaves every disk unlimited.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_guest_quota(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::guest_quota::quota_lba(bytes) else {
        serial::write_line("boot: B18 quota skip lba");
        return;
    };
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: B18 quota rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: B18 quota rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the sector, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    let n = crate::mgmt::guest_quota::restore(&sector);
    serial::write_str("boot: B18 quota rd lba=");
    write_dec64(lba);
    serial::write_str(" n=");
    write_dec64(n as u64);
    serial::write_line("");
}

/// Read the guest display-name sector. A miss leaves every disk unnamed.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_guest_name(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::guest_name::name_lba(bytes) else {
        serial::write_line("boot: guest name skip lba");
        return;
    };
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: guest name rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: guest name rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the sector, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    let n = crate::mgmt::guest_name::restore(&sector);
    serial::write_str("boot: guest name rd lba=");
    write_dec64(lba);
    serial::write_str(" n=");
    write_dec64(n as u64);
    serial::write_line("");
}

/// Read the C15 backup schedule sector. A miss leaves the schedule empty.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_backup(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::backup::backup_lba(bytes) else {
        serial::write_line("boot: C15 backup skip lba");
        return;
    };
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: C15 backup rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: C15 backup rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the sector, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    let ok = crate::mgmt::backup::restore(&sector);
    serial::write_str("boot: C15 backup rd lba=");
    write_dec64(lba);
    serial::write_line(if ok { " ok" } else { " empty" });
}

/// Read the C18 iSCSI portal sector. A miss leaves the portal empty.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_iscsi(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::iscsi_store::iscsi_lba(bytes) else {
        serial::write_line("boot: C18 iscsi skip lba");
        return;
    };
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: C18 iscsi rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: C18 iscsi rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the sector, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    let ok = crate::mgmt::iscsi_store::restore(&sector);
    serial::write_str("boot: C18 iscsi rd lba=");
    write_dec64(lba);
    serial::write_line(if ok { " ok" } else { " empty" });
}

/// Read the C19 NFS config sector. A miss leaves the NAS unconfigured.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_nfs(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::nfs_store::nfs_lba(bytes) else {
        serial::write_line("boot: C19 nfs skip lba");
        return;
    };
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: C19 nfs rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: C19 nfs rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the sector, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    let ok = crate::mgmt::nfs_store::restore(&sector);
    serial::write_str("boot: C19 nfs rd lba=");
    write_dec64(lba);
    serial::write_line(if ok { " ok" } else { " empty" });
}

/// Read the iDRAC settings sector. A miss leaves Redfish unconfigured.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_idrac(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba) = idrac_cfg_lba(bytes) else {
        serial::write_line("boot: F3 idrac skip lba");
        return;
    };
    let Some((st, timed_out)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: F3 idrac rd skip frame");
        return;
    };
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: F3 idrac rd skip status");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    // KANI-TARGET: host tests cover the sector, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sector.as_mut_ptr(), 512);
    }
    crate::idrac::redfish_live::restore(&sector);
    serial::write_str("boot: F3 idrac rd lba=");
    write_dec64(lba);
    if crate::idrac::redfish_live::legacy_v1_loaded() {
        serial::write_str(" legacy-v1-cleartext");
    }
    serial::write_line("");
}

/// Write a staged iDRAC settings sector. One WRITE(16), then a READ.
/// The password is not printed. No doorbell.
pub fn flush_idrac() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_idrac_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_idrac_uefi() {
    use crate::boot::serial;
    let Some((gen, sector)) = crate::idrac::redfish_live::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = idrac_cfg_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str_nowait("boot: F3 idrac wr lba=");
        write_dec64_nowait(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line_nowait(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line_nowait(" status (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line_nowait(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line_nowait(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line_nowait(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::idrac::redfish_live::ack_dirty(gen);
        serial::write_line_nowait(" match");
    }
}

/// Write a staged vCPU-count sector. One WRITE(16), then a READ.
/// Same shape as the operator sector. No doorbell.
pub fn flush_guest_cpu() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_guest_cpu_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_guest_cpu_uefi() {
    use crate::boot::serial;
    let Some((gen, sector)) = crate::mgmt::guest_cpu::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = crate::mgmt::guest_cpu::cpu_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str_nowait("boot: B7 cpu wr lba=");
        write_dec64_nowait(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line_nowait(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line_nowait(" status (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line_nowait(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line_nowait(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line_nowait(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::mgmt::guest_cpu::ack_dirty(gen);
        serial::write_line_nowait(" match");
    }
}

/// Write a staged B17 pin sector. One WRITE(16), then a READ.
/// Same shape as the operator sector. No doorbell.
pub fn flush_guest_pin() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_guest_pin_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_guest_pin_uefi() {
    use crate::boot::serial;
    let Some((gen, sector)) = crate::mgmt::guest_pin::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = crate::mgmt::guest_pin::pin_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str_nowait("boot: B17 pin wr lba=");
        write_dec64_nowait(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line_nowait(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line_nowait(" status (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line_nowait(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line_nowait(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line_nowait(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::mgmt::guest_pin::ack_dirty(gen);
        serial::write_line_nowait(" match");
    }
}

/// Write a staged B18 quota sector. One WRITE(16), then a READ.
/// Same shape as the operator sector. No doorbell.
pub fn flush_guest_quota() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_guest_quota_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_guest_quota_uefi() {
    use crate::boot::serial;
    let Some((gen, sector)) = crate::mgmt::guest_quota::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = crate::mgmt::guest_quota::quota_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str_nowait("boot: B18 quota wr lba=");
        write_dec64_nowait(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line_nowait(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line_nowait(" status (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line_nowait(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line_nowait(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line_nowait(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::mgmt::guest_quota::ack_dirty(gen);
        serial::write_line_nowait(" match");
    }
}

/// Write a staged guest display-name sector. One WRITE(16), then a READ.
/// Same shape as the pin sector. No doorbell.
pub fn flush_guest_name() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_guest_name_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_guest_name_uefi() {
    use crate::boot::serial;
    let Some((gen, sector)) = crate::mgmt::guest_name::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = crate::mgmt::guest_name::name_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str_nowait("boot: guest name wr lba=");
        write_dec64_nowait(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line_nowait(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line_nowait(" status (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line_nowait(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line_nowait(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line_nowait(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::mgmt::guest_name::ack_dirty(gen);
        serial::write_line_nowait(" match");
    }
}

/// Write a staged C15 backup sector. BACKUP_LOCK is dropped before PercLock.
pub fn flush_backup() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_backup_uefi();
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        if let Some((gen, _)) = crate::mgmt::backup::copy_dirty() {
            crate::mgmt::backup::ack_dirty(gen);
        }
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_backup_uefi() {
    use crate::boot::serial;
    let Some((gen, sector)) = crate::mgmt::backup::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = crate::mgmt::backup::backup_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str_nowait("boot: C15 backup wr lba=");
        write_dec64_nowait(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line_nowait(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line_nowait(" status (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line_nowait(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line_nowait(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line_nowait(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::mgmt::backup::ack_dirty(gen);
        serial::write_line_nowait(" match");
    }
}

/// Write a staged C18 iSCSI sector. ISCSI_LOCK is dropped before PercLock.
pub fn flush_iscsi() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_iscsi_uefi();
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        if let Some((gen, _)) = crate::mgmt::iscsi_store::copy_dirty() {
            crate::mgmt::iscsi_store::ack_dirty(gen);
        }
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_iscsi_uefi() {
    use crate::boot::serial;
    let Some((gen, sector)) = crate::mgmt::iscsi_store::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = crate::mgmt::iscsi_store::iscsi_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str_nowait("boot: C18 iscsi wr lba=");
        write_dec64_nowait(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line_nowait(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line_nowait(" status (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line_nowait(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line_nowait(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line_nowait(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::mgmt::iscsi_store::ack_dirty(gen);
        serial::write_line_nowait(" match");
    }
}

/// Write a staged C19 NFS sector. NFS_LOCK is dropped before PercLock.
pub fn flush_nfs() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_nfs_uefi();
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        if let Some((gen, _)) = crate::mgmt::nfs_store::copy_dirty() {
            crate::mgmt::nfs_store::ack_dirty(gen);
        }
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_nfs_uefi() {
    use crate::boot::serial;
    let Some((gen, sector)) = crate::mgmt::nfs_store::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = crate::mgmt::nfs_store::nfs_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str_nowait("boot: C19 nfs wr lba=");
        write_dec64_nowait(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line_nowait(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line_nowait(" status (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line_nowait(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line_nowait(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line_nowait(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::mgmt::nfs_store::ack_dirty(gen);
        serial::write_line_nowait(" match");
    }
}

/// Write a staged operator sector. One WRITE(16), then a READ.
/// The host-address sector is the next LBA up. LBA 0 is not encoded.
/// No doorbell. The password is not printed.
pub fn flush_operator() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_operator_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_operator_uefi() {
    use crate::boot::serial;
    let Some((gen, sector)) = crate::mgmt::operator::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = crate::mgmt::operator::operator_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str_nowait("boot: E6 operator wr lba=");
        write_dec64_nowait(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line_nowait(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line_nowait(" (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line_nowait(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line_nowait(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line_nowait(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::mgmt::operator::ack_dirty(gen);
        serial::write_line_nowait(" match");
    }
}

/// Write a staged E7 RBAC sector. One WRITE(16), then a READ.
/// No doorbell. Salts and hashes are not printed.
pub fn flush_rbac() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_rbac_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_rbac_uefi() {
    use crate::boot::serial;
    let Some((gen, sector)) = crate::mgmt::rbac::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let Some(lba) = crate::mgmt::rbac::rbac_lba(bytes) else {
            return;
        };
        if bar == 0 || frame == 0 || data == 0 {
            return;
        }
        serial::write_str_nowait("boot: E7 rbac wr lba=");
        write_dec64_nowait(lba);
        let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, &sector)
        else {
            serial::write_line_nowait(" skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line_nowait(" (staged, not acked)");
            return;
        }
        let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
            serial::write_line_nowait(" rd skip");
            return;
        };
        if rto || rst != MFI_STAT_OK {
            serial::write_line_nowait(" rd status (staged, not acked)");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut back = [0u8; 512];
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the sector bytes, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
        }
        if back == sector {
            true
        } else {
            serial::write_line_nowait(" mismatch (staged, not acked)");
            false
        }
    };
    if matched {
        crate::mgmt::rbac::ack_dirty(gen);
        serial::write_line_nowait(" match");
    }
}

/// Read the certificate image. A miss leaves the lab millicert.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_host_cert(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    let Some(lba0) = crate::mgmt::host_cert::cert_lba(bytes) else {
        serial::write_line("boot: E4 cert skip lba");
        return;
    };
    let mut image = [0u8; 16 * 512];
    for i in 0..crate::mgmt::host_cert::WINDOW {
        let Some((st, timed_out)) = issue_ld_read16(bar, target, lba0 + i, frame_phys, data_phys)
        else {
            serial::write_line("boot: E4 cert rd skip frame");
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            serial::write_line("boot: E4 cert rd skip status");
            return;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let off = (i as usize) * 512;
        // SAFETY: the READ(16) completed into the payload page.
        // KANI-TARGET: host tests cover the image, not this load.
        unsafe {
            core::ptr::copy_nonoverlapping(data_phys as *const u8, image[off..].as_mut_ptr(), 512);
        }
    }
    if crate::mgmt::host_cert::restore(&image) {
        serial::write_str("boot: E4 cert rd lba=");
        write_dec64(lba0);
        serial::write_line(" operator");
    } else {
        serial::write_line("boot: E4 cert millicert");
    }
}

/// Write a staged certificate image. Sixteen WRITE(16)s, each read back.
/// The operator-account sector is the next LBA up. LBA 0 is not encoded.
/// No doorbell. The private key is not printed. TLS stays 1.2.
pub fn flush_host_cert() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_host_cert_uefi();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_host_cert_uefi() {
    use crate::boot::serial;
    let Some((gen, image)) = crate::mgmt::host_cert::copy_dirty() else {
        return;
    };
    let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
    let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
    let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
    let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
    let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
    let Some(lba0) = crate::mgmt::host_cert::cert_lba(bytes) else {
        return;
    };
    if bar == 0 || frame == 0 || data == 0 {
        return;
    }
    serial::write_str_nowait("boot: E4 cert wr lba=");
    write_dec64_nowait(lba0);
    for i in 0..crate::mgmt::host_cert::WINDOW {
        let off = (i as usize) * 512;
        let mut sector = [0u8; 512];
        sector.copy_from_slice(&image[off..off + 512]);
        // One sector per hold. copy_dirty has already dropped the cert lock.
        let matched = {
            let _perc = crate::mgmt::perc_lock::Guard::lock();
            let Some((st, timed_out)) =
                issue_ld_write16_sector(bar, target, lba0 + i, frame, data, &sector)
            else {
                serial::write_line_nowait(" skip frame");
                return;
            };
            if timed_out || st != MFI_STAT_OK {
                serial::write_line_nowait(" (staged, not acked)");
                return;
            }
            let Some((rst, rto)) = issue_ld_read16(bar, target, lba0 + i, frame, data) else {
                serial::write_line_nowait(" rd skip");
                return;
            };
            if rto || rst != MFI_STAT_OK {
                serial::write_line_nowait(" rd status (staged, not acked)");
                return;
            }
            core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
            let mut back = [0u8; 512];
            // SAFETY: the READ(16) completed into the payload page.
            // KANI-TARGET: host tests cover the image bytes, not this load.
            unsafe {
                core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
            }
            back == sector
        };
        if !matched {
            serial::write_line_nowait(" mismatch (staged, not acked)");
            return;
        }
    }
    crate::mgmt::host_cert::ack_dirty(gen);
    serial::write_line_nowait(" match");
}

/// One polled WRITE(16) of `lba` with `sector` as the payload.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn issue_ld_write16_sector(
    bar: u64,
    target: u8,
    lba: u64,
    frame_phys: u64,
    data_phys: u64,
    sector: &[u8; 512],
) -> Option<(u8, bool)> {
    if lba == 0
        || data_phys == 0
        || data_phys >= 0x1_0000_0000
        || data_phys & 0x1FF != 0
        || frame_phys == 0
    {
        return None;
    }
    let wr = pack_ld_write16_one_polled(target, lba, data_phys)?;
    let desc = pack_mfa_descriptor(frame_phys)?;
    // SAFETY: frame and payload are the spare DMA pages stored at boot.
    // The CDB is one WRITE(16) of the catalog LBA. No doorbell. LBA 0 is
    // not in the frame.
    // KANI-TARGET: host tests cover the packed WRITE, not this copy.
    unsafe {
        let frame = frame_phys as *mut u8;
        core::ptr::write_bytes(frame, 0, 4096);
        core::ptr::copy_nonoverlapping(wr.as_ptr(), frame, wr.len());
        core::ptr::copy_nonoverlapping(sector.as_ptr(), data_phys as *mut u8, 512);
        core::ptr::write_bytes((data_phys + 512) as *mut u8, 0, 32);
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    // SAFETY: one 64-bit store to the low inbound queue port. Not doorbell 0x00.
    unsafe {
        core::ptr::write_volatile(
            (bar + u64::from(MFI_INBOUND_LOW_QUEUE_PORT)) as *mut u64,
            desc,
        );
    }
    Some(poll_mfi_status(frame_phys as *mut u8))
}

/// One polled WRITE(16) of the spare's last LBA, then a READ of that LBA.
///
/// LBA 0 is not posted. A failed pack, status, or readback returns without
/// the iron marker. The caller still arms read-only virtio.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_spare_write_last(
    bar: u64,
    bus: u8,
    dev: u8,
    func: u8,
    target: u8,
    bytes: u64,
    frame_phys: u64,
    data_phys: u64,
) {
    use crate::boot::serial;
    let Some(lba) = spare_write_lba(bytes) else {
        serial::write_line("boot: perc write skip lba (not PERC-WRITE-OK)");
        return;
    };
    serial::write_str("boot: perc write post bdf=");
    write_bdf(bus, dev, func);
    serial::write_str(" port=c0 id=");
    write_dec(u32::from(target));
    serial::write_str(" lba=");
    write_dec64(lba);
    serial::write_str(" blocks=1 frame=0x");
    write_hex64(frame_phys);
    serial::write_str(" data=0x");
    write_hex64(data_phys);
    serial::write_line(" (not PERC-WRITE-OK)");

    let Some((st, timed_out)) = issue_ld_write16_last(bar, target, bytes, frame_phys, data_phys)
    else {
        serial::write_line("boot: perc write skip frame (not PERC-WRITE-OK)");
        return;
    };
    serial::write_str("boot: perc write status=0x");
    write_hex8(st);
    serial::write_str(" to=");
    serial::write_byte(if timed_out { b'1' } else { b'0' });
    serial::write_line(" (not PERC-WRITE-OK)");
    if timed_out || st != MFI_STAT_OK {
        serial::write_line("boot: perc write rd skip status (not PERC-WRITE-OK)");
        return;
    }

    serial::write_str("boot: perc write rd post lba=");
    write_dec64(lba);
    serial::write_line(" (not PERC-WRITE-OK)");
    let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame_phys, data_phys) else {
        serial::write_line("boot: perc write rd skip frame (not PERC-WRITE-OK)");
        return;
    };
    serial::write_str("boot: perc write rd status=0x");
    write_hex8(rst);
    serial::write_str(" to=");
    serial::write_byte(if rto { b'1' } else { b'0' });
    serial::write_line(" (not PERC-WRITE-OK)");
    if rto || rst != MFI_STAT_OK {
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    // SAFETY: the READ(16) just completed into the 512-byte payload page.
    // Only the first 16 bytes are compared to the lab signature.
    // KANI-TARGET: host tests cover the signature compare, not this load.
    let sig = unsafe { core::slice::from_raw_parts(data_phys as *const u8, 16) };
    if perc_write_readback_matches(sig) {
        serial::write_str_nowait("boot: perc write rd lba=");
        write_dec64_nowait(lba);
        serial::write_line_nowait(" match");
        serial::write_line_nowait(M8_PERC_WRITE_OK_MARKER);
    } else {
        serial::write_str("boot: perc write rd mismatch sig=");
        for b in sig {
            write_hex8(*b);
        }
        serial::write_line(" (not PERC-WRITE-OK)");
    }
}

/// One polled WRITE(16) of [`spare_write_lba`]. Returns `(cmd_status, timed_out)`.
///
/// Copies the lab sector into the payload page before the MFA store.
/// Sense is the next 32 bytes. No doorbell. LBA 0 is not encoded.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn issue_ld_write16_last(
    bar: u64,
    target: u8,
    size_bytes: u64,
    frame_phys: u64,
    data_phys: u64,
) -> Option<(u8, bool)> {
    let lba = spare_write_lba(size_bytes)?;
    if lba == 0 {
        return None;
    }
    let wr = pack_ld_write16_last_polled(target, size_bytes, data_phys)?;
    let desc = pack_mfa_descriptor(frame_phys)?;
    let sector = perc_write_sector();
    // SAFETY: both addresses are pages inside the eight-page frame-pool
    // allocation, identity-mapped after EBS. The payload is the lab sector.
    // The CDB is WRITE(16) of the spare last LBA. No doorbell store. No H840
    // pointer. LBA 0 is not in the frame.
    // KANI-TARGET: host tests cover the packed WRITE, not this copy.
    unsafe {
        let frame = frame_phys as *mut u8;
        core::ptr::write_bytes(frame, 0, 4096);
        core::ptr::copy_nonoverlapping(wr.as_ptr(), frame, wr.len());
        core::ptr::copy_nonoverlapping(sector.as_ptr(), data_phys as *mut u8, 512);
        core::ptr::write_bytes((data_phys + 512) as *mut u8, 0, 32);
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    // SAFETY: one 64-bit store to the low inbound queue port. Not doorbell 0x00.
    unsafe {
        core::ptr::write_volatile(
            (bar + u64::from(MFI_INBOUND_LOW_QUEUE_PORT)) as *mut u64,
            desc,
        );
    }
    Some(poll_mfi_status(frame_phys as *mut u8))
}

/// Read-only signature probe. Zero writes. One signed VD attaches.
/// Zero or several stay unattached so the operator picks in the SPA.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn c4_choose_vd(bar: u64, list: &LdList, frame: u64, data: u64) -> Option<SparePick> {
    use crate::boot::serial;
    let mut found = [DiscoveredVd::empty(); DISCOVERED_MAX];
    let mut n = 0usize;
    for e in &list.entries[..list.count] {
        if !vd_size_usable(e.size_bytes) || n >= DISCOVERED_MAX {
            continue;
        }
        let mut vd = DiscoveredVd::empty();
        vd.target_id = e.target_id;
        vd.size_bytes = e.size_bytes;
        if let Some((st, to)) = issue_ld_read16(bar, e.target_id, 1, frame, data) {
            core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
            if !to && st == MFI_STAT_OK {
                // SAFETY: READ(16) of LBA 1 completed into the payload page.
                // The GPT signature is the first 8 bytes. No write was posted.
                let buf = unsafe { core::slice::from_raw_parts(data as *const u8, 8) };
                vd.has_foreign_gpt = buf == b"EFI PART";
            }
        }
        if let Some(lba) = disk_table_lba(e.size_bytes) {
            if let Some((st, to)) = issue_ld_read16(bar, e.target_id, lba, frame, data) {
                core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
                if !to && st == MFI_STAT_OK {
                    let mut sector = [0u8; 512];
                    // SAFETY: READ(16) of the disk-table LBA completed. The
                    // whole sector is checked, not the 8-byte magic alone.
                    unsafe {
                        core::ptr::copy_nonoverlapping(data as *const u8, sector.as_mut_ptr(), 512);
                    }
                    vd.has_disk_table = crate::mgmt::disk_store::decode_table(&sector).is_some();
                }
            }
        }
        if let Some(lba) = datastore_last_lba(e.size_bytes) {
            if let Some((st, to)) = issue_ld_read16(bar, e.target_id, lba, frame, data) {
                core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
                if !to && st == MFI_STAT_OK {
                    // SAFETY: READ(16) of the last LBA completed. The lab
                    // signature is the first 16 bytes. No write was posted.
                    let buf = unsafe { core::slice::from_raw_parts(data as *const u8, 16) };
                    vd.has_write_sig = perc_write_readback_matches(buf);
                }
            }
        }
        found[n] = vd;
        n += 1;
    }
    store_discovered(&found[..n]);
    let signed = crate::mgmt::disk_store::signed_count(&found[..n]);
    if signed == 1 {
        let id = crate::mgmt::disk_store::decide_attach(&found[..n])?;
        let bytes = found.iter().find(|v| v.target_id == id)?.size_bytes;
        // Do not set data_start here. The image copy and spare arm run
        // first. perc_bind_disk_store loads or adopts the table after that.
        return Some(SparePick {
            target_id: id,
            size_bytes: bytes,
        });
    }
    serial::write_str("boot: C4 datastore unattached (");
    write_dec(n as u32);
    serial::write_line(" VDs found; select one in SPA)");
    None
}

/// One polled READ(16). Returns `(cmd_status, timed_out)`.
///
/// Reuses the DCMD page for the frame and the LD page for 512 bytes plus
/// 32 bytes of sense. Reply queue and RDPQ stay. No doorbell. This function
/// posts READ(16) only.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn issue_ld_read16(
    bar: u64,
    target: u8,
    lba: u64,
    frame_phys: u64,
    data_phys: u64,
) -> Option<(u8, bool)> {
    let rd = pack_ld_read16_polled(target, lba, data_phys)?;
    let desc = pack_mfa_descriptor(frame_phys)?;
    // SAFETY: both addresses are pages inside the eight-page frame-pool
    // allocation, identity-mapped after EBS. One outstanding MFA. The CDB
    // is READ(16). No doorbell store. No H840 pointer.
    // KANI-TARGET: host tests cover the packed READ, not this copy.
    unsafe {
        let frame = frame_phys as *mut u8;
        core::ptr::write_bytes(frame, 0, 4096);
        core::ptr::copy_nonoverlapping(rd.as_ptr(), frame, rd.len());
        core::ptr::write_bytes(data_phys as *mut u8, 0, 512 + 32);
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    // SAFETY: one 64-bit store to the low inbound queue port. Not doorbell 0x00.
    unsafe {
        core::ptr::write_volatile(
            (bar + u64::from(MFI_INBOUND_LOW_QUEUE_PORT)) as *mut u64,
            desc,
        );
    }
    Some(poll_mfi_status(frame_phys as *mut u8))
}

/// Largest payload this boot can post. 64 KiB when the library DMA pages
/// are armed, otherwise 4 KiB on the LD page.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_guest_max_bytes() -> usize {
    if PERC_LIB_DATA.load(core::sync::atomic::Ordering::Acquire) != 0 {
        PERC_GUEST_XFER_MAX
    } else {
        PERC_IMAGE_CHUNK_BYTES as usize
    }
}

/// DMA page for one guest payload. More than 4 KiB uses the 17-page library
/// buffer (64 KiB plus sense). 4 KiB and below stay on the LD page, which
/// is the last two pages of the eight-page fusion DMA block (8 KiB), enough
/// for 4 KiB plus 32 sense bytes.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_io_data_phys(nbytes: usize) -> u64 {
    if nbytes > PERC_IMAGE_CHUNK_BYTES as usize {
        PERC_LIB_DATA.load(core::sync::atomic::Ordering::Acquire)
    } else {
        PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire)
    }
}

/// Polled READ(16) of 1 to 128 blocks. Sense is the 32 bytes after the
/// payload. The payload itself is left for firmware to fill. No doorbell.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn issue_ld_read16_n(
    bar: u64,
    target: u8,
    lba: u64,
    blocks: u32,
    frame_phys: u64,
    data_phys: u64,
) -> Option<(u8, bool)> {
    let rd = pack_ld_read16_chunk(target, lba, blocks, data_phys)?;
    let desc = pack_mfa_descriptor(frame_phys)?;
    let nbytes = usize::try_from(blocks).ok()?.checked_mul(512)?;
    // SAFETY: `frame_phys` is the DCMD page. `data_phys` is either the LD
    // page (512 or 4096 bytes) or the 17-page library buffer (64 KiB).
    // Both stay identity-mapped after EBS. One outstanding MFA. The CDB is
    // READ(16). No doorbell store. No H840 pointer.
    // KANI-TARGET: host tests cover pack_ld_read16_chunk, not this copy.
    unsafe {
        let frame = frame_phys as *mut u8;
        core::ptr::write_bytes(frame, 0, 4096);
        core::ptr::copy_nonoverlapping(rd.as_ptr(), frame, rd.len());
        core::ptr::write_bytes((data_phys + nbytes as u64) as *mut u8, 0, 32);
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    // SAFETY: one 64-bit store to the low inbound queue port. Not doorbell 0x00.
    unsafe {
        core::ptr::write_volatile(
            (bar + u64::from(MFI_INBOUND_LOW_QUEUE_PORT)) as *mut u64,
            desc,
        );
    }
    Some(poll_mfi_status(frame_phys as *mut u8))
}

/// Polled WRITE(16) of 1 to 128 blocks. Payload is copied into the DMA
/// page first. LBA 0 is refused by the packer. No readback.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn issue_ld_write16_n(
    bar: u64,
    target: u8,
    lba: u64,
    blocks: u32,
    frame_phys: u64,
    data_phys: u64,
    payload: &[u8],
) -> Option<(u8, bool)> {
    let nbytes = usize::try_from(blocks).ok()?.checked_mul(512)?;
    if payload.len() != nbytes {
        return None;
    }
    let wr = pack_ld_write16_chunk(target, lba, blocks, data_phys)?;
    post_ld_write16(bar, frame_phys, data_phys, &wr, payload)
}

/// Whether the spare already holds the copied image.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
enum ImagePresent {
    /// Backup GPT header at `alt` starts with `EFI PART`.
    Yes(u64),
    /// LBA 1 answered and is not this image.
    No,
    /// A READ(16) did not return status 0. Do not start the 8 GiB rewrite.
    Io,
}

/// READ(16) of LBA 1, then of the header's alternate LBA.
///
/// Iron `0739edd0` already finished `perc copy done`. A second boot must
/// not rewrite those 8 GiB before the guest walk. A timeout stops here.
/// An absent header falls through to the USB copy. No WRITE is posted.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_image_spare_present(bar: u64, target: u8, frame_phys: u64, data_phys: u64) -> ImagePresent {
    let Some((rst, rto)) = issue_ld_read16(bar, target, 1, frame_phys, data_phys) else {
        return ImagePresent::Io;
    };
    if rto || rst != MFI_STAT_OK {
        return ImagePresent::Io;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut lba1 = [0u8; 512];
    // SAFETY: READ(16) of LBA 1 just completed into the 512-byte payload.
    // KANI-TARGET: host tests cover image_backup_lba, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, lba1.as_mut_ptr(), 512);
    }
    let Some(alt) = image_backup_lba(&lba1) else {
        return ImagePresent::No;
    };
    let Some((rst, rto)) = issue_ld_read16(bar, target, alt, frame_phys, data_phys) else {
        return ImagePresent::Io;
    };
    if rto || rst != MFI_STAT_OK {
        return ImagePresent::Io;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut sig = [0u8; 8];
    // SAFETY: READ(16) of the alternate LBA just completed. The signature
    // is the first 8 bytes. No write CDB was posted.
    // KANI-TARGET: host tests cover image_backup_is_efi_part, not this load.
    unsafe {
        core::ptr::copy_nonoverlapping(data_phys as *const u8, sig.as_mut_ptr(), 8);
    }
    if image_backup_is_efi_part(&sig) {
        ImagePresent::Yes(alt)
    } else {
        ImagePresent::No
    }
}

/// Copy the 8 GiB Toshiba window onto the spare. A miss leaves the boot latch clear.
///
/// The mailbox probe already ran and did not write LBA 0. This path may.
/// If the spare already has the image, the copy is skipped. UBUNTU0 sizes
/// and a USB image without `EFI PART` skip the copy.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_image_copy(bar: u64, target: u8, bytes: u64, frame_phys: u64, data_phys: u64) {
    use crate::boot::serial;
    use crate::mgmt::durable_lun::{durable_lun_post_ebs_io_ready, durable_lun_rw};

    PERC_IMAGE_GPT_OK.store(false, core::sync::atomic::Ordering::Release);
    let Some(plan) = image_copy_plan(bytes, PERC_IMAGE_BYTES) else {
        serial::write_line("boot: perc copy skip plan (not PERC-BOOT-OK)");
        return;
    };
    match perc_image_spare_present(bar, target, frame_phys, data_phys) {
        ImagePresent::Yes(alt) => {
            serial::write_str("boot: perc copy skip present alt=");
            write_dec64(alt);
            serial::write_line(" (not PERC-BOOT-OK)");
            PERC_IMAGE_GPT_OK.store(true, core::sync::atomic::Ordering::Release);
            return;
        }
        ImagePresent::Io => {
            serial::write_line("boot: perc copy present skip status (not PERC-BOOT-OK)");
            return;
        }
        ImagePresent::No => {}
    }
    if !durable_lun_post_ebs_io_ready() {
        serial::write_line("boot: perc copy skip usb (not PERC-BOOT-OK)");
        return;
    }
    let mut peek = [0u8; 1024];
    if !durable_lun_rw(0, &mut peek, false) || !gpt_header_is_efi_part(&peek) {
        serial::write_line("boot: perc copy skip gpt (not PERC-BOOT-OK)");
        return;
    }
    serial::write_str("boot: perc copy start bytes=");
    write_dec64(PERC_IMAGE_BYTES);
    serial::write_line(" (not PERC-BOOT-OK)");

    let mut lba = 0u64;
    while lba < plan.sectors {
        if lba % plan.heartbeat_sectors == 0 {
            serial::write_str("boot: perc copy lba=");
            write_dec64(lba);
            serial::write_line(" (not PERC-BOOT-OK)");
        }
        let mut chunk = [0u8; PERC_IMAGE_CHUNK_BYTES as usize];
        let off = lba.saturating_mul(512);
        if !durable_lun_rw(off, &mut chunk, false) {
            perc_copy_stop(lba);
            return;
        }
        let Some((st, timed_out)) = issue_ld_write16_image(
            bar,
            target,
            bytes,
            lba,
            plan.chunk_sectors,
            frame_phys,
            data_phys,
            &chunk,
        ) else {
            perc_copy_stop(lba);
            return;
        };
        if timed_out || st != MFI_STAT_OK {
            perc_copy_stop(lba);
            return;
        }
        lba = lba.saturating_add(u64::from(plan.chunk_sectors));
    }

    serial::write_str("boot: perc copy done bytes=");
    write_dec64(PERC_IMAGE_BYTES);
    serial::write_line(" (not PERC-BOOT-OK)");

    let Some((rst, rto)) = issue_ld_read16(bar, target, 1, frame_phys, data_phys) else {
        serial::write_line("boot: perc copy gpt skip frame (not PERC-BOOT-OK)");
        return;
    };
    if rto || rst != MFI_STAT_OK {
        serial::write_line("boot: perc copy gpt skip status (not PERC-BOOT-OK)");
        return;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    // SAFETY: READ(16) of LBA 1 just completed into the 512-byte payload.
    // The GPT header signature is the first 8 bytes of that sector.
    // KANI-TARGET: host tests cover gpt_header_is_efi_part, not this load.
    let hdr = unsafe { core::slice::from_raw_parts(data_phys as *const u8, 8) };
    if hdr == b"EFI PART" {
        serial::write_line("boot: perc copy gpt ok (not PERC-BOOT-OK)");
        PERC_IMAGE_GPT_OK.store(true, core::sync::atomic::Ordering::Release);
    } else {
        serial::write_line("boot: perc copy gpt mismatch (not PERC-BOOT-OK)");
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_copy_stop(lba: u64) {
    use crate::boot::serial;
    serial::write_str("boot: perc copy stop lba=");
    write_dec64(lba);
    serial::write_line(" (not PERC-BOOT-OK)");
}

/// One polled image WRITE(16). `blocks` is 1 or 8. LBA 0 is allowed.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn issue_ld_write16_image(
    bar: u64,
    target: u8,
    spare_bytes: u64,
    lba: u64,
    blocks: u32,
    frame_phys: u64,
    data_phys: u64,
    payload: &[u8],
) -> Option<(u8, bool)> {
    let nbytes = usize::try_from(blocks).ok()?.checked_mul(512)?;
    if payload.len() != nbytes {
        return None;
    }
    let wr = pack_ld_write16_image(spare_bytes, target, lba, blocks, data_phys)?;
    post_ld_write16(bar, frame_phys, data_phys, &wr, payload)
}

/// Library file write. 512 bytes, or 4096 on an 8-sector boundary.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_library_write_uefi(off: u64, buf: &[u8]) -> bool {
    let big = (LIBRARY_WRITE_SECTORS as usize) * 512;
    if (buf.len() != 512 && buf.len() != PERC_IMAGE_CHUNK_BYTES as usize && buf.len() != big)
        || off % 512 != 0
    {
        return false;
    }
    let Some(place) = crate::mgmt::iso_library::held() else {
        return false;
    };
    let Some(lba) = crate::mgmt::iso_library::library_chunk_lba(off) else {
        return false;
    };
    let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
    let data = if buf.len() == big {
        PERC_LIB_DATA.load(core::sync::atomic::Ordering::Acquire)
    } else {
        PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire)
    };
    let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
    let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
    let spare = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
    if bar == 0 || data == 0 || frame == 0 || spare < PERC_IMAGE_BYTES {
        return false;
    }
    issue_ld_write16_tail(
        bar,
        target,
        spare,
        lba,
        frame,
        data,
        buf,
        place.spare_off,
        place.bytes,
    )
    .is_some_and(|(status, _)| status == 0)
}

/// One polled tail WRITE(16). The packed CDB cannot address the 8 GiB window.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn issue_ld_write16_tail(
    bar: u64,
    target: u8,
    spare_bytes: u64,
    lba: u64,
    frame_phys: u64,
    data_phys: u64,
    payload: &[u8],
    spare_off: u64,
    disk_bytes: u64,
) -> Option<(u8, bool)> {
    let blocks = u32::try_from(payload.len() / 512).ok()?;
    if payload.len() != blocks as usize * 512 {
        return None;
    }
    let wr = pack_ld_write16_tail(
        spare_bytes,
        target,
        lba,
        blocks,
        data_phys,
        spare_off,
        disk_bytes,
    )?;
    post_ld_write16(bar, frame_phys, data_phys, &wr, payload)
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn post_ld_write16(
    bar: u64,
    frame_phys: u64,
    data_phys: u64,
    wr: &[u8],
    payload: &[u8],
) -> Option<(u8, bool)> {
    let desc = pack_mfa_descriptor(frame_phys)?;
    // SAFETY: both addresses are pages inside the eight-page frame-pool
    // allocation, identity-mapped after EBS. The payload is one image chunk
    // or one guest sector. Sense is the next 32 bytes. The CDB was packed
    // by the image or tail fence. No doorbell store.
    // KANI-TARGET: host tests cover the packers, not this copy.
    unsafe {
        let frame = frame_phys as *mut u8;
        core::ptr::write_bytes(frame, 0, 4096);
        core::ptr::copy_nonoverlapping(wr.as_ptr(), frame, wr.len());
        core::ptr::copy_nonoverlapping(payload.as_ptr(), data_phys as *mut u8, payload.len());
        core::ptr::write_bytes((data_phys + payload.len() as u64) as *mut u8, 0, 32);
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    // SAFETY: one 64-bit store to the low inbound queue port. Not doorbell 0x00.
    unsafe {
        core::ptr::write_volatile(
            (bar + u64::from(MFI_INBOUND_LOW_QUEUE_PORT)) as *mut u64,
            desc,
        );
    }
    Some(poll_mfi_status(frame_phys as *mut u8))
}

/// Install-disk read of the latched image.
///
/// Iron `0739edd0` copied the image, then RayNu-F reported `gpt_err=1`.
/// The GPT walker reads 128-byte partition entries. A 512-only window
/// returned false before any READ(16). A sector-aligned run posts 64 KiB
/// or 4 KiB. A short slice still reads the covering sector.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_image_read_uefi(off: u64, buf: &mut [u8]) -> bool {
    if !PERC_IMAGE_BOOT.load(core::sync::atomic::Ordering::Acquire) {
        return false;
    }
    let (guest_end, spare_base) = guest_io_span();
    let in_span = if spare_base == 0 {
        image_read_in_window(off, buf.len())
    } else {
        image_guest_read_slice(guest_end, spare_base, off, buf.len(), 0).is_some()
    };
    if !in_span {
        return false;
    }
    let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
    let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
    let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
    let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
    let spare = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
    if bar == 0 || data == 0 || frame == 0 || spare < PERC_IMAGE_BYTES {
        return false;
    }
    if off % 512 == 0 && buf.len() % 512 == 0 {
        return perc_image_read_aligned(off, buf, bar, frame, target, guest_end, spare_base);
    }
    let mut done = 0usize;
    while done < buf.len() {
        let Some(slice) = (if spare_base == 0 {
            image_read_slice(off, buf.len(), done)
        } else {
            image_guest_read_slice(guest_end, spare_base, off, buf.len(), done)
        }) else {
            perc_image_io_fail(off / 512);
            return false;
        };
        let Some((st, timed_out)) = issue_ld_read16(bar, target, slice.lba, frame, data) else {
            perc_image_io_fail(slice.lba);
            return false;
        };
        if timed_out || st != MFI_STAT_OK {
            perc_image_io_fail(slice.lba);
            return false;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        // SAFETY: firmware wrote 512 bytes at `data`. `slice` stays inside
        // that sector and inside `buf`. No write CDB was posted.
        // KANI-TARGET: host tests cover image_read_slice, not this copy.
        unsafe {
            core::ptr::copy_nonoverlapping(
                (data + slice.skip as u64) as *const u8,
                buf[done..].as_mut_ptr(),
                slice.take,
            );
        }
        done += slice.take;
    }
    true
}

/// Sector-aligned install-disk read. One READ(16) of any 512-byte multiple
/// up to 64 KiB, including unaligned LBAs.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_image_read_aligned(
    off: u64,
    buf: &mut [u8],
    bar: u64,
    frame: u64,
    target: u8,
    guest_end: u64,
    spare_base: u64,
) -> bool {
    let max = perc_guest_max_bytes();
    let place = TailPlacement {
        spare_off: spare_base,
        disk_bytes: guest_end,
    };
    let mut done = 0usize;
    while done < buf.len() {
        let pos = off + done as u64;
        let lba = if spare_base == 0 {
            pos / 512
        } else {
            match tail_guest_to_lba(place, pos, 512) {
                Some(l) => l,
                None => {
                    perc_image_io_fail(pos / 512);
                    return false;
                }
            }
        };
        let n = perc_io_chunk_var(buf.len() - done, max);
        if n == 0 {
            perc_image_io_fail(lba);
            return false;
        }
        let in_chunk = if spare_base == 0 {
            image_read_in_window(pos, n)
        } else {
            tail_guest_to_lba(place, pos, n).is_some()
        };
        if !in_chunk {
            perc_image_io_fail(lba);
            return false;
        }
        let blocks = (n / 512) as u32;
        let data_phys = perc_io_data_phys(n);
        if data_phys == 0 {
            perc_image_io_fail(lba);
            return false;
        }
        let Some((st, timed_out)) = issue_ld_read16_n(bar, target, lba, blocks, frame, data_phys)
        else {
            perc_image_io_fail(lba);
            return false;
        };
        if timed_out || st != MFI_STAT_OK {
            perc_image_io_fail(lba);
            return false;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        // SAFETY: firmware wrote `n` bytes at `data_phys`. `n` fits in `buf`
        // and in the DMA page chosen for this chunk. No write CDB was posted.
        // KANI-TARGET: host tests cover perc_io_chunk_var, not this copy.
        unsafe {
            core::ptr::copy_nonoverlapping(data_phys as *const u8, buf[done..].as_mut_ptr(), n);
        }
        done += n;
    }
    true
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
static VIRTIO_FLUSH_SYNC_PRINTED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// SYNCHRONIZE CACHE (10) on the attached spare. Does not require the image latch.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_spare_flush_uefi() -> bool {
    let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
    let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
    let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
    let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
    let spare = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
    if classify_ld_bytes(spare) != LdClass::Spare || bar == 0 || data == 0 || frame == 0 {
        return false;
    }
    let Some(packed) = pack_ld_sync_cache10_polled(target, data) else {
        return false;
    };
    let Some(desc) = pack_mfa_descriptor(frame) else {
        return false;
    };
    // SAFETY: frame and sense are the spare DMA pages stored at attach.
    // The CDB is SYNCHRONIZE CACHE (10) for this LD, IMMED clear, no data SGL.
    unsafe {
        let dst = frame as *mut u8;
        core::ptr::write_bytes(dst, 0, 4096);
        core::ptr::copy_nonoverlapping(packed.as_ptr(), dst, packed.len());
        core::ptr::write_bytes(data as *mut u8, 0, 32);
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    // SAFETY: one 64-bit store to the low inbound queue port. Not doorbell 0x00.
    unsafe {
        core::ptr::write_volatile(
            (bar + u64::from(MFI_INBOUND_LOW_QUEUE_PORT)) as *mut u64,
            desc,
        );
    }
    let (st, timed_out) = poll_mfi_status(frame as *mut u8);
    !timed_out && st == MFI_STAT_OK
}

/// SYNCHRONIZE CACHE (10) on the latched spare. UBUNTU0 sizes are not posted.
/// IMMED is clear. The poll returns when firmware leaves the status byte.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_image_flush_uefi() -> bool {
    use crate::boot::serial;
    if !PERC_IMAGE_BOOT.load(core::sync::atomic::Ordering::Acquire) {
        return false;
    }
    let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
    let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
    let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
    let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
    let spare = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
    if classify_ld_bytes(spare) != LdClass::Spare || bar == 0 || data == 0 || frame == 0 {
        return false;
    }
    let Some(packed) = pack_ld_sync_cache10_polled(target, data) else {
        return false;
    };
    let Some(desc) = pack_mfa_descriptor(frame) else {
        return false;
    };
    // SAFETY: frame and sense are the spare DMA pages stored at boot.
    // The CDB is SYNCHRONIZE CACHE (10) for this LD, IMMED clear, no data
    // SGL. No doorbell. UBUNTU0 was refused above. LBA 0 is not a write.
    // KANI-TARGET: host tests cover the packed CDB, not this store.
    unsafe {
        let dst = frame as *mut u8;
        core::ptr::write_bytes(dst, 0, 4096);
        core::ptr::copy_nonoverlapping(packed.as_ptr(), dst, packed.len());
        core::ptr::write_bytes(data as *mut u8, 0, 32);
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    // SAFETY: one 64-bit store to the low inbound queue port. Not doorbell 0x00.
    unsafe {
        core::ptr::write_volatile(
            (bar + u64::from(MFI_INBOUND_LOW_QUEUE_PORT)) as *mut u64,
            desc,
        );
    }
    let (st, timed_out) = poll_mfi_status(frame as *mut u8);
    if !timed_out && st == MFI_STAT_OK {
        if !VIRTIO_FLUSH_SYNC_PRINTED.swap(true, core::sync::atomic::Ordering::AcqRel) {
            serial::write_line_nowait("boot: C7 virtio flush sync status=0x00");
        }
        true
    } else {
        let mut line = [0u8; 44];
        let prefix = b"boot: C7 virtio flush sync fail status=0x";
        line[..prefix.len()].copy_from_slice(prefix);
        const HEX: &[u8; 16] = b"0123456789abcdef";
        line[prefix.len()] = HEX[(st >> 4) as usize];
        line[prefix.len() + 1] = HEX[(st & 0x0f) as usize];
        let n = prefix.len() + 2;
        let text = core::str::from_utf8(&line[..n]).unwrap_or("boot: C7 virtio flush sync fail");
        serial::write_line_nowait(text);
        false
    }
}

/// Install-disk write of the latched image.
///
/// A tail disk posts any 512-byte multiple up to 64 KiB at any LBA. The
/// 8 GiB window stays at 4 KiB on [`perc_io_chunk`]: its packer refuses
/// 128 blocks.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_image_write_uefi(off: u64, buf: &[u8]) -> bool {
    if !PERC_IMAGE_BOOT.load(core::sync::atomic::Ordering::Acquire) {
        return false;
    }
    let (guest_end, spare_base) = guest_io_span();
    if spare_base == 0 && !image_io_in_window(off, buf.len()) {
        return false;
    }
    if spare_base != 0
        && tail_guest_to_lba(
            TailPlacement {
                spare_off: spare_base,
                disk_bytes: guest_end,
            },
            off,
            buf.len(),
        )
        .is_none()
    {
        return false;
    }
    let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
    let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
    let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
    let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
    let spare = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
    if bar == 0 || data == 0 || frame == 0 || spare < PERC_IMAGE_BYTES {
        return false;
    }
    let place = TailPlacement {
        spare_off: spare_base,
        disk_bytes: guest_end,
    };
    let max = if spare_base == 0 {
        PERC_IMAGE_CHUNK_BYTES as usize
    } else {
        perc_guest_max_bytes()
    };
    let mut done = 0usize;
    while done < buf.len() {
        let pos = off + done as u64;
        let remain = buf.len() - done;
        let lba = if spare_base == 0 {
            pos / 512
        } else {
            match tail_guest_to_lba(place, pos, 512) {
                Some(l) => l,
                None => {
                    perc_image_io_fail(pos / 512);
                    return false;
                }
            }
        };
        let n = if spare_base == 0 {
            perc_io_chunk(lba, remain, max)
        } else {
            perc_io_chunk_var(remain, max)
        };
        if n == 0 {
            perc_image_io_fail(lba);
            return false;
        }
        let data_phys = perc_io_data_phys(n);
        if data_phys == 0 {
            perc_image_io_fail(lba);
            return false;
        }
        let blocks = (n / 512) as u32;
        let payload = &buf[done..done + n];
        let posted = if spare_base == 0 {
            issue_ld_write16_image(bar, target, spare, lba, blocks, frame, data_phys, payload)
        } else {
            issue_ld_write16_tail(
                bar, target, spare, lba, frame, data_phys, payload, spare_base, guest_end,
            )
        };
        let Some((st, timed_out)) = posted else {
            perc_image_io_fail(lba);
            return false;
        };
        if timed_out || st != MFI_STAT_OK {
            perc_image_io_fail(lba);
            return false;
        }
        done += n;
    }
    true
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
/// Guest byte span for install-disk I/O.
///
/// No tail choice: the 8 GiB window at spare offset 0. A tail choice: the
/// placed disk, whose guest LBA 0 is `spare_off` (the free tail).
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn guest_io_span() -> (u64, u64) {
    if let Some((spare_off, disk_bytes)) = crate::mgmt::perc_boot_choice::armed_tail() {
        (disk_bytes, spare_off)
    } else {
        (PERC_IMAGE_BYTES, 0)
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_image_io_fail(lba: u64) {
    use crate::boot::serial;
    serial::write_str_nowait("boot: perc image io fail lba=");
    write_dec64_nowait(lba);
    serial::write_line_nowait(" (not PERC-BOOT-OK)");
}

/// Remember the Mini BAR and DMA pages once the LD list succeeds.
/// `PERC_SPARE_BYTES` stays 0 until a virtual disk is attached.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_note_dma(bar: u64, frame_phys: u64, data_phys: u64) {
    PERC_SPARE_BAR.store(bar, core::sync::atomic::Ordering::Release);
    PERC_SPARE_FRAME.store(frame_phys, core::sync::atomic::Ordering::Release);
    PERC_SPARE_DATA.store(data_phys, core::sync::atomic::Ordering::Release);
}

/// `(bar, target, frame, data, bytes)` when the armed VD is the datastore.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn datastore_dma() -> Option<(u64, u8, u64, u64, u64)> {
    let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
    let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
    let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
    let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
    let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
    if bar == 0 || frame == 0 || data == 0 || bytes == 0 {
        return None;
    }
    let (id, vd) = crate::mgmt::disk_store::attached_target()?;
    if id != target || vd != bytes {
        return None;
    }
    Some((bar, target, frame, data, bytes))
}

/// One WRITE(16) plus a READ that must match. LBA 0 is refused by the packer.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn write_sector_readback(
    bar: u64,
    target: u8,
    lba: u64,
    frame: u64,
    data: u64,
    sector: &[u8; 512],
) -> bool {
    if lba == 0 {
        return false;
    }
    let Some((st, timed_out)) = issue_ld_write16_sector(bar, target, lba, frame, data, sector)
    else {
        return false;
    };
    if timed_out || st != MFI_STAT_OK {
        return false;
    }
    let Some((rst, rto)) = issue_ld_read16(bar, target, lba, frame, data) else {
        return false;
    };
    if rto || rst != MFI_STAT_OK {
        return false;
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    let mut back = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    unsafe {
        core::ptr::copy_nonoverlapping(data as *const u8, back.as_mut_ptr(), 512);
    }
    back == *sector
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn read_ld_sector(bar: u64, target: u8, lba: u64, frame: u64, data: u64) -> Option<[u8; 512]> {
    let (st, timed_out) = issue_ld_read16(bar, target, lba, frame, data)?;
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    if timed_out || st != MFI_STAT_OK {
        return None;
    }
    let mut sector = [0u8; 512];
    // SAFETY: the READ(16) completed into the payload page.
    unsafe {
        core::ptr::copy_nonoverlapping(data as *const u8, sector.as_mut_ptr(), 512);
    }
    Some(sector)
}

/// Load a saved disk table, or adopt GPT tails without writing the sector.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_bind_disk_store(bar: u64, target: u8, bytes: u64, frame: u64, data: u64) {
    use crate::boot::serial;
    crate::mgmt::disk_store::mark_attached(target, bytes);
    note_attached_target(target);
    let Some(lba) = disk_table_lba(bytes) else {
        serial::write_line("boot: C4 disk table skip lba");
        return;
    };
    let start = if perc_image_boot_latched() {
        PERC_IMAGE_BYTES
    } else {
        1024 * 1024
    };
    let mut table_read = true;
    match read_ld_sector(bar, target, lba, frame, data) {
        Some(sector) => {
            if let Some(table) = crate::mgmt::disk_store::decode_table(&sector) {
                let n = table.count;
                let start_off = table.data_start_off;
                crate::mgmt::disk_store::restore_table(table);
                serial::write_str("boot: C4 disk table rd lba=");
                write_dec64(lba);
                serial::write_str(" n=");
                write_dec(u32::from(n));
                serial::write_str(" start=");
                write_dec64(start_off);
                serial::write_line("");
            } else {
                table_read = false;
                perc_adopt_gpt_disks(bar, target, bytes, frame, data, start);
            }
        }
        None => {
            table_read = false;
            crate::mgmt::disk_store::adopt_found_with_start(start, &[]);
            serial::write_line("boot: C4 disk table rd skip");
        }
    }
    perc_load_iso_meta(bar, target, bytes, frame, data);
    perc_load_guest_snap(bar, target, bytes, frame, data, table_read);
    perc_load_iscsi(bar, target, bytes, frame, data);
    crate::mgmt::thin_store::restore_after_attach();
    perc_load_nfs(bar, target, bytes, frame, data);
}

/// Read the B16 snapshot catalog once the disk table is bound. Without a
/// decoded table a saved catalog is left alone.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_guest_snap(bar: u64, target: u8, bytes: u64, frame: u64, data: u64, table_read: bool) {
    use crate::boot::serial;
    let Some(lba) = crate::mgmt::guest_snap::snap_lba(bytes) else {
        serial::write_line_nowait("boot: B16 snap skip lba");
        return;
    };
    let sector = read_ld_sector(bar, target, lba, frame, data);
    let usable = sector.filter(|s| table_read || &s[..8] != b"RAYNUSNP");
    let n = crate::mgmt::guest_snap::restore(usable.as_ref());
    serial::write_str_nowait("boot: B16 snap rd lba=");
    write_dec64_nowait(lba);
    if crate::mgmt::guest_snap::locked_out() {
        serial::write_line_nowait(" unreadable (snapshots off)");
        return;
    }
    serial::write_str_nowait(" n=");
    write_dec64_nowait(n as u64);
    serial::write_line_nowait("");
}

/// Write the staged B16 snapshot catalog. PercLock stays outside `SNAP_LOCK`.
pub fn flush_guest_snap() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        flush_guest_snap_uefi();
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        if let Some((gen, _)) = crate::mgmt::guest_snap::copy_dirty() {
            crate::mgmt::guest_snap::ack_dirty(gen);
        }
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn flush_guest_snap_uefi() {
    use crate::boot::serial;
    let Some((gen, sector)) = crate::mgmt::guest_snap::copy_dirty() else {
        return;
    };
    let matched = {
        let _perc = crate::mgmt::perc_lock::Guard::lock();
        let Some((bar, target, frame, data, bytes)) = datastore_dma() else {
            return;
        };
        let Some(lba) = crate::mgmt::guest_snap::snap_lba(bytes) else {
            return;
        };
        serial::write_str_nowait("boot: B16 snap wr lba=");
        write_dec64_nowait(lba);
        let ok = write_sector_readback(bar, target, lba, frame, data, &sector);
        serial::write_line_nowait(if ok {
            " match"
        } else {
            " mismatch (staged, not acked)"
        });
        ok
    };
    if matched {
        crate::mgmt::guest_snap::ack_dirty(gen);
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_adopt_gpt_disks(bar: u64, target: u8, bytes: u64, frame: u64, data: u64, start: u64) {
    use crate::boot::serial;
    let cap = datastore_ceiling(bytes).unwrap_or(start);
    let (found, n) = crate::mgmt::guest_catalog::walk_gpt_disks(start, cap, |cursor, sector| {
        let lba = cursor / 512 + 1;
        if lba <= 1 {
            return false;
        }
        let Some(got) = read_ld_sector(bar, target, lba, frame, data) else {
            return false;
        };
        *sector = got;
        true
    });
    let mut pairs = [(0u64, 0u64); crate::mgmt::guest_catalog::GUEST_DISK_MAX];
    for i in 0..n {
        pairs[i] = (found[i].spare_off, found[i].disk_bytes);
    }
    crate::mgmt::disk_store::adopt_found_with_start(start, &pairs[..n]);
    serial::write_str("boot: C4 disk table adopted start=");
    write_dec64(start);
    serial::write_str(" n=");
    write_dec(n as u32);
    serial::write_line("");
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_load_iso_meta(bar: u64, target: u8, bytes: u64, frame: u64, data: u64) {
    let Some(lba) = iso_meta_lba(bytes) else {
        return;
    };
    let occupied = crate::mgmt::guest_catalog::occupied_guest_end();
    let Some(sector) = read_ld_sector(bar, target, lba, frame, data) else {
        let _ = crate::mgmt::iso_library::adopt_stored_ubuntu(bytes, occupied);
        return;
    };
    if let Some(meta) = crate::mgmt::iso_library::decode_iso_meta(&sector) {
        let _ = crate::mgmt::iso_library::restore_iso_meta(&meta);
        return;
    }
    let _ = crate::mgmt::iso_library::adopt_stored_ubuntu(bytes, occupied);
}

/// Write the disk table when this VD is the armed datastore.
/// An unarmed Mini (`BYTES == 0`) returns true so SPA attach can persist
/// through [`perc_attach_vd_live`] after the in-memory commit.
pub fn perc_write_disk_table(sector: &[u8; 512]) -> bool {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        if PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire) == 0 {
            return true;
        }
        let Some((bar, target, frame, data, bytes)) = datastore_dma() else {
            return false;
        };
        let Some(lba) = disk_table_lba(bytes) else {
            return false;
        };
        write_sector_readback(bar, target, lba, frame, data, sector)
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = sector;
        true
    }
}

/// Zero guest LBA 0 and LBA 1 of a carved extent. Never VD LBA 0.
pub fn perc_zero_extent_header(spare_off: u64) -> bool {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        if spare_off < 1024 * 1024 || spare_off % 512 != 0 {
            return false;
        }
        let Some((bar, target, frame, data, bytes)) = datastore_dma() else {
            return false;
        };
        let lba = spare_off / 512;
        if lba == 0 {
            return false;
        }
        let zeros = [0u8; 512];
        for add in 0..2u64 {
            let posted = issue_ld_write16_tail(
                bar,
                target,
                bytes,
                lba + add,
                frame,
                data,
                &zeros,
                spare_off,
                1024,
            );
            let Some((st, timed_out)) = posted else {
                return false;
            };
            if timed_out || st != MFI_STAT_OK {
                return false;
            }
        }
        true
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = spare_off;
        true
    }
}

/// Write the signature and a fresh disk table, then arm the VD live.
pub fn perc_attach_vd_live(target_id: u8, bytes: u64, sector: &[u8; 512]) -> bool {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
        let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
        let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
        if bar == 0 || frame == 0 || data == 0 {
            return false;
        }
        let cur_b = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
        let cur_t = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
        if cur_b != 0 && (cur_t != target_id || cur_b != bytes) {
            return false;
        }
        let Some(last) = datastore_last_lba(bytes) else {
            return false;
        };
        let Some(table_lba) = disk_table_lba(bytes) else {
            return false;
        };
        if last == 0 || table_lba == 0 {
            return false;
        }
        let sig = perc_write_sector();
        if !write_sector_readback(bar, target_id, last, frame, data, &sig) {
            return false;
        }
        if !write_sector_readback(bar, target_id, table_lba, frame, data, sector) {
            return false;
        }
        PERC_SPARE_TARGET.store(target_id, core::sync::atomic::Ordering::Release);
        PERC_SPARE_BYTES.store(bytes, core::sync::atomic::Ordering::Release);
        true
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = (target_id, bytes, sector);
        true
    }
}

/// Persist the ISO checkpoint. Unarmed returns true so host tests stay local.
pub fn perc_flush_iso_meta() -> bool {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        if PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire) == 0 {
            return true;
        }
        let Some((bar, target, frame, data, bytes)) = datastore_dma() else {
            return false;
        };
        let Some(lba) = iso_meta_lba(bytes) else {
            return false;
        };
        let sector = crate::mgmt::iso_library::capture_iso_meta();
        write_sector_readback(bar, target, lba, frame, data, &sector)
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        true
    }
}

/// Zero the ISO checkpoint sector. Unarmed returns true.
pub fn perc_wipe_iso_meta() -> bool {
    let _perc = crate::mgmt::perc_lock::Guard::lock();
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        if PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire) == 0 {
            return true;
        }
        let Some((bar, target, frame, data, bytes)) = datastore_dma() else {
            return false;
        };
        let Some(lba) = iso_meta_lba(bytes) else {
            return false;
        };
        let zeros = [0u8; 512];
        write_sector_readback(bar, target, lba, frame, data, &zeros)
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        true
    }
}

/// Remember the Mini BAR and the spare DMA pages for later guest reads.
/// Bytes are stored last so an Acquire load of [`perc_spare_bytes`] sees them.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_spare_arm(bar: u64, target: u8, bytes: u64, data_phys: u64, frame_phys: u64) {
    PERC_SPARE_BAR.store(bar, core::sync::atomic::Ordering::Release);
    PERC_SPARE_TARGET.store(target, core::sync::atomic::Ordering::Release);
    PERC_SPARE_DATA.store(data_phys, core::sync::atomic::Ordering::Release);
    PERC_SPARE_FRAME.store(frame_phys, core::sync::atomic::Ordering::Release);
    PERC_SPARE_BYTES.store(bytes, core::sync::atomic::Ordering::Release);
    if PERC_IMAGE_GPT_OK.load(core::sync::atomic::Ordering::Acquire) {
        PERC_IMAGE_BOOT.store(true, core::sync::atomic::Ordering::Release);
    }
}

/// Guest IN path. Any 512-byte multiple up to 64 KiB per READ(16), at any
/// LBA. Never a WRITE. The iron marker prints once, after the first full
/// success.
///
/// One sector WRITE(16). LBA 0 is never posted. Caller holds PercLock
/// for this sector only ([`perc_spare_write_sector`]).
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_spare_write_one_uefi(lba: u64, sector: &[u8; 512]) -> bool {
    let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
    let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
    let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
    let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
    let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
    if lba == 0
        || bytes < 512
        || bar == 0
        || data == 0
        || frame == 0
        || lba
            .checked_mul(512)
            .and_then(|off| off.checked_add(512))
            .is_none_or(|end| end > bytes)
    {
        return false;
    }
    write_sector_readback(bar, target, lba, frame, data, sector)
}

/// Bulk spare WRITE(16). Up to [`perc_guest_max_bytes`] per command.
/// LBA 0 and any run past the LD are refused. No readback.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_spare_write_bulk_uefi(lba: u64, buf: &[u8]) -> bool {
    let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
    let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
    let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
    let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
    let ok_range = lba != 0
        && bytes >= 512
        && bar != 0
        && frame != 0
        && !buf.is_empty()
        && buf.len() % 512 == 0
        && lba
            .checked_mul(512)
            .and_then(|off| off.checked_add(buf.len() as u64))
            .is_some_and(|end| end <= bytes);
    if !ok_range {
        return false;
    }
    let max = perc_guest_max_bytes();
    let mut off = 0usize;
    while off < buf.len() {
        let sec = lba + (off as u64 / 512);
        if sec == 0 {
            return false;
        }
        let n = perc_io_chunk_var(buf.len() - off, max);
        if n == 0 {
            return false;
        }
        let data_phys = perc_io_data_phys(n);
        if data_phys == 0 {
            return false;
        }
        let blocks = (n / 512) as u32;
        let Some((st, timed_out)) = issue_ld_write16_n(
            bar,
            target,
            sec,
            blocks,
            frame,
            data_phys,
            &buf[off..off + n],
        ) else {
            return false;
        };
        if timed_out || st != MFI_STAT_OK {
            return false;
        }
        off += n;
    }
    true
}

/// Linux earlycon share drops [`crate::boot::serial::write_line`]. Iron
/// `985495be` lived both boot READs and Linux `vdc`, and COM2 never showed
/// this marker. These lines use the nowait UART path.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_spare_read_uefi(lba: u64, buf: &mut [u8]) -> bool {
    let bytes = PERC_SPARE_BYTES.load(core::sync::atomic::Ordering::Acquire);
    let bar = PERC_SPARE_BAR.load(core::sync::atomic::Ordering::Acquire);
    let data = PERC_SPARE_DATA.load(core::sync::atomic::Ordering::Acquire);
    let frame = PERC_SPARE_FRAME.load(core::sync::atomic::Ordering::Acquire);
    let target = PERC_SPARE_TARGET.load(core::sync::atomic::Ordering::Acquire);
    let ok_range = bytes >= 512
        && bar != 0
        && data != 0
        && frame != 0
        && !buf.is_empty()
        && buf.len() % 512 == 0
        && lba
            .checked_mul(512)
            .and_then(|off| off.checked_add(buf.len() as u64))
            .is_some_and(|end| end <= bytes);
    if !ok_range {
        perc_guest_rd_fail(lba);
        return false;
    }
    let max = perc_guest_max_bytes();
    let mut off = 0usize;
    while off < buf.len() {
        let sec = lba + (off as u64 / 512);
        let n = perc_io_chunk_var(buf.len() - off, max);
        if n == 0 {
            perc_guest_rd_fail(sec);
            return false;
        }
        let data_phys = perc_io_data_phys(n);
        if data_phys == 0 {
            perc_guest_rd_fail(sec);
            return false;
        }
        let blocks = (n / 512) as u32;
        let Some((st, timed_out)) = issue_ld_read16_n(bar, target, sec, blocks, frame, data_phys)
        else {
            perc_guest_rd_fail(sec);
            return false;
        };
        if timed_out || st != MFI_STAT_OK {
            perc_guest_rd_fail(sec);
            return false;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        // SAFETY: firmware wrote `n` bytes at `data_phys`. `n` fits in `buf`
        // and in the DMA page chosen for this chunk. No write CDB was posted.
        // KANI-TARGET: host tests cover perc_io_chunk_var, not this copy.
        unsafe {
            core::ptr::copy_nonoverlapping(data_phys as *const u8, buf[off..].as_mut_ptr(), n);
        }
        off += n;
    }
    if !PERC_SPARE_GUEST_OK.swap(true, core::sync::atomic::Ordering::AcqRel) {
        use crate::boot::serial;
        serial::write_str_nowait("boot: perc virtio rd lba=");
        write_dec64_nowait(lba);
        serial::write_line_nowait(" ok");
        serial::write_line_nowait(M8_PERC_LUN_OK_MARKER);
    }
    true
}

/// Guest-read failure on the nowait UART. Earlycon hushes `write_line`.
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn perc_guest_rd_fail(lba: u64) {
    use crate::boot::serial;
    serial::write_str_nowait("boot: perc virtio rd fail lba=");
    write_dec64_nowait(lba);
    serial::write_line_nowait(" (not PERC-LUN-OK)");
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn poll_mfi_status(frame: *mut u8) -> (u8, bool) {
    let start = crate::arch::cpu::rdtsc();
    let budget = fusion_poll_cycles(crate::boot::raynu_f_flag::tsc_hz(), FUSION_POLL_SECS);
    loop {
        // SAFETY: cmd_status is byte 2 of the frame we just posted.
        let st = unsafe { core::ptr::read_volatile(frame.add(2)) };
        if st != MFI_CMD_STATUS_POLL {
            return (st, false);
        }
        if crate::arch::cpu::rdtsc().wrapping_sub(start) >= budget {
            return (st, true);
        }
        core::hint::spin_loop();
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn write_dec(mut n: u32) {
    use crate::boot::serial;
    let mut buf = [0u8; 10];
    let mut i = buf.len();
    if n == 0 {
        serial::write_byte(b'0');
        return;
    }
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    for b in &buf[i..] {
        serial::write_byte(*b);
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn write_dec64(mut n: u64) {
    use crate::boot::serial;
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    if n == 0 {
        serial::write_byte(b'0');
        return;
    }
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    for b in &buf[i..] {
        serial::write_byte(*b);
    }
}

/// Decimal on the guest UART ring. Boot READs stay on [`write_dec64`].
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn write_dec64_nowait(mut n: u64) {
    use crate::boot::serial;
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    if n == 0 {
        serial::write_byte_nowait(b'0');
        return;
    }
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    for b in &buf[i..] {
        serial::write_byte_nowait(*b);
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn write_hex_digit(v: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    crate::boot::serial::write_byte(HEX[(v & 0xF) as usize]);
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn write_hex8(v: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    crate::boot::serial::write_byte(HEX[(v >> 4) as usize]);
    crate::boot::serial::write_byte(HEX[(v & 0xF) as usize]);
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn write_hex16(v: u16) {
    write_hex8((v >> 8) as u8);
    write_hex8(v as u8);
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn write_hex32(v: u32) {
    write_hex8((v >> 24) as u8);
    write_hex8((v >> 16) as u8);
    write_hex8((v >> 8) as u8);
    write_hex8(v as u8);
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn write_hex64(v: u64) {
    write_hex32((v >> 32) as u32);
    write_hex32(v as u32);
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn write_bdf(bus: u8, dev: u8, func: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    write_hex8(bus);
    crate::boot::serial::write_byte(b':');
    write_hex8(dev);
    crate::boot::serial::write_byte(b'.');
    crate::boot::serial::write_byte(HEX[(func & 0xF) as usize]);
}

#[path = "mfi_pool.rs"]
mod mfi_pool;

pub use mfi_pool::{
    perc_async_finish_and_release, perc_async_finish_with, perc_async_is_ready_ro,
    perc_async_orphan, perc_async_poll, perc_async_ready, perc_async_reap_orphans,
    perc_async_submit_extent_read, perc_async_submit_extent_write, perc_async_submit_read,
    perc_async_submit_write, perc_async_submit_write_with, perc_guest_extent, perc_mfi_pool_base,
    perc_mfi_pool_store, PercPoll, PercSubmitErr, PercToken, MFI_POOL_PAGES_PER_SLOT,
    MFI_POOL_SLOTS, MFI_POOL_TOTAL_PAGES,
};

#[cfg(test)]
pub use mfi_pool::{
    perc_async_test_arm, perc_async_test_auto_complete, perc_async_test_complete,
    perc_async_test_disarm, perc_async_test_doorbell_writes, perc_async_test_free_count,
    perc_async_test_orphan_count, perc_async_test_port_c0_writes, perc_async_test_set_backing,
    perc_async_test_set_extent, perc_async_test_slot_state, perc_async_test_timeout,
    perc_pool_sync_write,
};

#[cfg(test)]
#[path = "megaraid_test.rs"]
mod megaraid_test;

#[cfg(test)]
mod flush_perc_lock_test {
    fn flush_body<'a>(src: &'a str, sig: &str) -> &'a str {
        let rest = src
            .split_once(sig)
            .unwrap_or_else(|| panic!("missing {sig}"))
            .1;
        let mut end = rest.len();
        for marker in ["\nfn ", "\npub fn ", "\n/// "] {
            if let Some(at) = rest.find(marker) {
                end = end.min(at);
            }
        }
        &rest[..end]
    }

    #[test]
    fn all_flush_uefi_hold_perc_lock_outside_module_locks() {
        let src = include_str!("megaraid.rs");
        let singles = [
            ("fn flush_nic_catalog_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_fw_update_uefi()", "copy_header()", "ack_header()"),
            ("fn flush_autostart_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_host_addr_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_port_roles_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_idrac_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_guest_cpu_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_guest_pin_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_guest_quota_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_guest_name_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_backup_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_nfs_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_iscsi_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_seeds_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_guest_snap_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_operator_uefi()", "copy_dirty()", "ack_dirty("),
            ("fn flush_rbac_uefi()", "copy_dirty()", "ack_dirty("),
        ];
        for (sig, staged, ack) in singles {
            let body = flush_body(src, sig);
            let staged_at = body
                .find(staged)
                .unwrap_or_else(|| panic!("{sig} missing {staged}"));
            let lock_at = body
                .find("crate::mgmt::perc_lock::Guard::lock()")
                .unwrap_or_else(|| panic!("{sig} missing PercLock"));
            let ack_at = body
                .find(ack)
                .unwrap_or_else(|| panic!("{sig} missing {ack}"));
            assert!(staged_at < lock_at, "{sig} takes PercLock before {staged}");
            assert!(lock_at < ack_at, "{sig} acks before PercLock");
            let close = body[lock_at..].find("};").expect("PercLock scope");
            assert!(
                lock_at + close < ack_at,
                "{sig} still holds PercLock at {ack}"
            );
            assert!(
                !body[lock_at..lock_at + close].contains(ack),
                "{sig} calls {ack} under PercLock"
            );
        }
        let fw = flush_body(src, "fn flush_fw_update_uefi()");
        assert!(fw.contains("next_image_sector("));
        assert!(fw.find("next_image_sector(").unwrap() < fw.find("Guard::lock()").unwrap());
        assert!(fw.contains("ack_image_sector()"));
        assert!(fw.find("Guard::lock()").unwrap() < fw.find("ack_image_sector()").unwrap());

        for sig in ["fn flush_audit_chain_uefi()", "fn flush_host_cert_uefi()"] {
            let body = flush_body(src, sig);
            let loop_at = body.find("for i in").expect("sector loop");
            let lock_at = body
                .find("crate::mgmt::perc_lock::Guard::lock()")
                .expect("PercLock");
            assert!(
                loop_at < lock_at,
                "{sig} holds PercLock across the sector loop"
            );
            assert_eq!(
                body.matches("crate::mgmt::perc_lock::Guard::lock()")
                    .count(),
                if sig.contains("audit") { 2 } else { 1 },
                "{sig} lock count"
            );
        }
        let audit = flush_body(src, "fn flush_audit_chain_uefi()");
        let ack = audit.find("ack_staged(").expect("ack_staged");
        let last_lock = audit.rfind("Guard::lock()").unwrap();
        assert!(last_lock < ack, "audit acks while PercLock is held");
        let cert = flush_body(src, "fn flush_host_cert_uefi()");
        let ack = cert.find("ack_dirty(").expect("ack");
        let lock = cert.find("Guard::lock()").unwrap();
        let close = cert[lock..].find("};").expect("scope");
        assert!(lock + close < ack, "cert acks while PercLock is held");
    }
}
