//! `EFI_DISK_IO_PROTOCOL` (UEFI 2.10 §13.7). Outside Proven Core.
//!
//! Byte offsets may be unaligned. Reads and writes go through the same
//! sector backing store as BlockIo.

use super::blockio::{BlockMedia, EFI_INVALID_PARAMETER, EFI_MEDIA_CHANGED, EFI_SUCCESS, EFI_WRITE_PROTECTED};

pub const DISK_IO_REVISION: u64 = 0x0001_0000;
pub const DISK_IO_REVISION_OFF: usize = 0x00;
pub const DISK_IO_READ_OFF: usize = 0x08;
pub const DISK_IO_WRITE_OFF: usize = 0x10;
pub const DISK_IO_SIZE: usize = 0x18;

pub const EFI_DEVICE_ERROR: u64 = 0x8000_0000_0000_0007;

/// Validate a DiskIo transfer. `buffer` is the guest pointer.
pub fn validate(media: &BlockMedia, media_id: u32, offset: u64, size: u64, buffer: u64, write: bool) -> u64 {
    if !media.present {
        return super::blockio::EFI_NO_MEDIA;
    }
    if media_id != media.media_id {
        return EFI_MEDIA_CHANGED;
    }
    if size > 0 && buffer == 0 {
        return EFI_INVALID_PARAMETER;
    }
    let media_bytes = media
        .last_block
        .saturating_add(1)
        .saturating_mul(u64::from(media.block_size));
    match offset.checked_add(size) {
        Some(end) if end <= media_bytes => {}
        _ => return EFI_INVALID_PARAMETER,
    }
    if write && media.read_only {
        return EFI_WRITE_PROTECTED;
    }
    EFI_SUCCESS
}

/// Read `size` bytes at `offset`, including a partial first and last sector.
pub fn read_bytes(
    media: &BlockMedia,
    offset: u64,
    out: &mut [u8],
    mut read_sector: impl FnMut(u64, &mut [u8]) -> bool,
) -> bool {
    let bs = u64::from(media.block_size);
    if bs == 0 || bs > 4096 {
        return false;
    }
    let mut done = 0usize;
    let mut sector = [0u8; 4096];
    while done < out.len() {
        let at = offset + done as u64;
        let lba_off = at % bs;
        let remaining = out.len() - done;
        if lba_off == 0 && remaining >= bs as usize {
            let aligned_len = (remaining / bs as usize).min(4096 / bs as usize) * bs as usize;
            if !read_sector(at, &mut out[done..done + aligned_len]) {
                return false;
            }
            done += aligned_len;
            continue;
        }
        let chunk = remaining.min((bs - lba_off) as usize);
        if !read_sector(at - lba_off, &mut sector[..bs as usize]) {
            return false;
        }
        out[done..done + chunk].copy_from_slice(&sector[lba_off as usize..lba_off as usize + chunk]);
        done += chunk;
    }
    true
}

/// Write `size` bytes at `offset` with read-modify-write on partial sectors.
pub fn write_bytes(
    media: &BlockMedia,
    offset: u64,
    data: &[u8],
    mut read_sector: impl FnMut(u64, &mut [u8]) -> bool,
    mut write_sector: impl FnMut(u64, &[u8]) -> bool,
) -> bool {
    let bs = u64::from(media.block_size);
    if bs == 0 || bs > 4096 {
        return false;
    }
    let mut done = 0usize;
    let mut sector = [0u8; 4096];
    while done < data.len() {
        let at = offset + done as u64;
        let lba_off = at % bs;
        let remaining = data.len() - done;
        if lba_off == 0 && remaining >= bs as usize {
            let aligned_len = (remaining / bs as usize).min(4096 / bs as usize) * bs as usize;
            if !write_sector(at, &data[done..done + aligned_len]) {
                return false;
            }
            done += aligned_len;
            continue;
        }
        let chunk = remaining.min((bs - lba_off) as usize);
        let sec = at - lba_off;
        if !read_sector(sec, &mut sector[..bs as usize]) {
            return false;
        }
        sector[lba_off as usize..lba_off as usize + chunk].copy_from_slice(&data[done..done + chunk]);
        if !write_sector(sec, &sector[..bs as usize]) {
            return false;
        }
        done += chunk;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raynu_f::blockio::BlockMedia;

    fn disk_image() -> Vec<u8> {
        (0..2048).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn unaligned_read_crosses_sectors() {
        let img = disk_image();
        let media = BlockMedia::disk(img.len() as u64);
        let mut out = [0u8; 20];
        assert!(read_bytes(&media, 500, &mut out, |off, buf| {
            let at = off as usize;
            buf.copy_from_slice(&img[at..at + buf.len()]);
            true
        }));
        assert_eq!(&out, &img[500..520]);
    }

    #[test]
    fn media_id_mismatch_and_oob() {
        let media = BlockMedia::disk(1024);
        assert_eq!(validate(&media, 9, 0, 1, 0x1000, false), EFI_MEDIA_CHANGED);
        assert_eq!(validate(&media, media.media_id, 1000, 40, 0x1000, false), EFI_INVALID_PARAMETER);
        assert_eq!(validate(&media, media.media_id, u64::MAX - 1, 8, 0x1000, false), EFI_INVALID_PARAMETER);
        assert_eq!(validate(&media, media.media_id, 0, 4, 0, false), EFI_INVALID_PARAMETER);
    }

    #[test]
    fn cd_write_is_protected_and_disk_rmw_works() {
        let cd = BlockMedia::cd(4096);
        assert_eq!(validate(&cd, cd.media_id, 0, 1, 0x1000, true), EFI_WRITE_PROTECTED);
        let img = core::cell::RefCell::new(disk_image());
        let media = BlockMedia::disk(img.borrow().len() as u64);
        let payload = [0xAAu8; 10];
        assert!(write_bytes(
            &media,
            510,
            &payload,
            |off, buf| {
                let at = off as usize;
                buf.copy_from_slice(&img.borrow()[at..at + buf.len()]);
                true
            },
            |off, buf| {
                let at = off as usize;
                img.borrow_mut()[at..at + buf.len()].copy_from_slice(buf);
                true
            },
        ));
        let img = img.into_inner();
        assert_eq!(&img[510..520], &payload);
        assert_eq!(img[509], (509 % 251) as u8);
        assert_eq!(img[520], (520 % 251) as u8);
    }

    #[test]
    fn read_larger_than_64k() {
        let img: Vec<u8> = (0..80 * 1024).map(|i| (i % 251) as u8).collect();
        let media = BlockMedia::disk(img.len() as u64);
        let mut out = vec![0u8; 72 * 1024];
        assert!(read_bytes(&media, 3, &mut out, |off, buf| {
            let at = off as usize;
            buf.copy_from_slice(&img[at..at + buf.len()]);
            true
        }));
        assert_eq!(&out[..], &img[3..3 + 72 * 1024]);
    }

    #[test]
    fn aligned_4k_batches_one_backing_call() {
        let img = core::cell::RefCell::new(vec![0u8; 8192]);
        let media = BlockMedia::disk(8192);
        let reads = core::cell::Cell::new(0u32);
        let mut out = [0u8; 4096];
        assert!(read_bytes(&media, 0, &mut out, |off, buf| {
            reads.set(reads.get() + 1);
            let at = off as usize;
            buf.copy_from_slice(&img.borrow()[at..at + buf.len()]);
            true
        }));
        assert_eq!(reads.get(), 1);
        let writes = core::cell::Cell::new(0u32);
        let payload = [0x5Au8; 4096];
        assert!(write_bytes(
            &media,
            0,
            &payload,
            |off, buf| {
                let at = off as usize;
                buf.copy_from_slice(&img.borrow()[at..at + buf.len()]);
                true
            },
            |off, buf| {
                writes.set(writes.get() + 1);
                let at = off as usize;
                img.borrow_mut()[at..at + buf.len()].copy_from_slice(buf);
                true
            },
        ));
        assert_eq!(writes.get(), 1);
        assert_eq!(&img.borrow()[..4096], &payload);
        // Unaligned write still preserves the surrounding bytes.
        img.borrow_mut().fill(0x11);
        let patch = [0x22u8; 4];
        assert!(write_bytes(
            &media,
            510,
            &patch,
            |off, buf| {
                let at = off as usize;
                buf.copy_from_slice(&img.borrow()[at..at + buf.len()]);
                true
            },
            |off, buf| {
                let at = off as usize;
                img.borrow_mut()[at..at + buf.len()].copy_from_slice(buf);
                true
            },
        ));
        assert_eq!(img.borrow()[509], 0x11);
        assert_eq!(&img.borrow()[510..514], &patch);
        assert_eq!(img.borrow()[514], 0x11);
    }
}
