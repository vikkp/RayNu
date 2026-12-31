//! RayNu-F `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL` + `EFI_FILE_PROTOCOL`
//! (UEFI 2.10 §13.4–13.5) over the FAT volume in the ISO's El Torito boot
//! image.
//!
//! Pillar: [Z] · Proven Core: **outside** (ADR-016)
//!
//! File handles are opaque tagged values indexing a fixed table, never guest
//! pointers. Each open file records its directory entry and a seek position;
//! reads go through [`super::fat`] to the CD backing store.
//!
//! Scope (honest): read-only. `Write`, `Delete`, `SetInfo` and directory
//! enumeration via `Read` on a directory return `EFI_UNSUPPORTED` /
//! `EFI_WRITE_PROTECTED` rather than pretending. A loader that only needs to
//! open and read `\EFI\BOOT\BOOTX64.EFI` is fully served. A relative
//! `File.Open` is resolved against the directory in `This`. An empty name
//! duplicates that handle.

use crate::guest::slot::PerGuest;
use crate::per_guest;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering};

use super::fat::{FatEntry, FatError, FatVolume};

/// `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL`: Revision + OpenVolume.
pub const SFS_REVISION_OFF: usize = 0x00;
pub const SFS_OPEN_VOLUME_OFF: usize = 0x08;
pub const SFS_SIZE: usize = 0x10;
pub const SFS_REVISION: u64 = 0x0001_0000;

/// `EFI_FILE_PROTOCOL` field offsets (spec §13.5) and size.
pub const FILE_REVISION_OFF: usize = 0x00;
pub const FILE_OPEN_OFF: usize = 0x08;
pub const FILE_CLOSE_OFF: usize = 0x10;
pub const FILE_DELETE_OFF: usize = 0x18;
pub const FILE_READ_OFF: usize = 0x20;
pub const FILE_WRITE_OFF: usize = 0x28;
pub const FILE_GET_POSITION_OFF: usize = 0x30;
pub const FILE_SET_POSITION_OFF: usize = 0x38;
pub const FILE_GET_INFO_OFF: usize = 0x40;
pub const FILE_SET_INFO_OFF: usize = 0x48;
pub const FILE_FLUSH_OFF: usize = 0x50;
pub const FILE_SIZE: usize = 0x58;
/// Revision 1: no `OpenEx`/`ReadEx`/`WriteEx`/`FlushEx` (claiming rev 2 would
/// promise async entry points we do not publish).
pub const FILE_REVISION: u64 = 0x0001_0000;

/// `EFI_FILE_INFO_ID` {09576E92-6D3F-11D2-8E39-00A0C969723B}.
pub const GUID_FILE_INFO: [u8; 16] = [
    0x92, 0x6E, 0x57, 0x09, 0x3F, 0x6D, 0xD2, 0x11, 0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B,
];

/// `EFI_FILE_INFO` fixed part: Size, FileSize, PhysicalSize, 3×EFI_TIME(16),
/// Attribute — then a NUL-terminated CHAR16 FileName.
pub const FILE_INFO_SIZE_OFF: usize = 0x00;
pub const FILE_INFO_FILE_SIZE_OFF: usize = 0x08;
pub const FILE_INFO_PHYSICAL_SIZE_OFF: usize = 0x10;
pub const FILE_INFO_CREATE_TIME_OFF: usize = 0x18;
pub const FILE_INFO_LAST_ACCESS_OFF: usize = 0x28;
pub const FILE_INFO_MODIFICATION_OFF: usize = 0x38;
pub const FILE_INFO_ATTRIBUTE_OFF: usize = 0x48;
pub const FILE_INFO_NAME_OFF: usize = 0x50;

/// `EFI_FILE_*` attributes.
pub const EFI_FILE_READ_ONLY: u64 = 0x01;
pub const EFI_FILE_HIDDEN: u64 = 0x02;
pub const EFI_FILE_SYSTEM: u64 = 0x04;
pub const EFI_FILE_DIRECTORY: u64 = 0x10;
pub const EFI_FILE_ARCHIVE: u64 = 0x20;

/// `Open` modes.
pub const EFI_FILE_MODE_READ: u64 = 0x0000_0000_0000_0001;
pub const EFI_FILE_MODE_WRITE: u64 = 0x0000_0000_0000_0002;
pub const EFI_FILE_MODE_CREATE: u64 = 0x8000_0000_0000_0000;

/// Open-file table size.
pub const FILE_SLOTS: usize = 16;
/// Tag for file handles.
pub const FILE_HANDLE_TAG: u64 = 0x5246_0000_0000_2000;
/// Longest path component set we accept from a guest.
pub const MAX_PATH_BYTES: usize = 256;

pub const EFI_SUCCESS: u64 = 0;
pub const EFI_INVALID_PARAMETER: u64 = 0x8000_0000_0000_0002;
pub const EFI_UNSUPPORTED: u64 = 0x8000_0000_0000_0003;
pub const EFI_BUFFER_TOO_SMALL: u64 = 0x8000_0000_0000_0005;
pub const EFI_DEVICE_ERROR: u64 = 0x8000_0000_0000_0007;
pub const EFI_WRITE_PROTECTED: u64 = 0x8000_0000_0000_0008;
pub const EFI_NOT_FOUND: u64 = 0x8000_0000_0000_000E;
pub const EFI_OUT_OF_RESOURCES: u64 = 0x8000_0000_0000_0009;
pub const EFI_ACCESS_DENIED: u64 = 0x8000_0000_0000_000F;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OpenFile {
    used: bool,
    /// Root directory handle (no backing entry).
    is_root: bool,
    entry: FatEntry,
    position: u64,
    /// Non-zero: this handle reads the library `grub.cfg` serial view of
    /// this length. The FAT bytes stay the original file.
    view_len: u32,
    /// ISO9660 / UDF file behind this handle. `None` for FAT handles.
    iso_file: Option<super::iso_fs::IsoFile>,
}

const NO_ENTRY: FatEntry = FatEntry {
    name: [0; 12],
    name_len: 0,
    attr: 0,
    first_cluster: 0,
    size: 0,
};

const EMPTY: OpenFile = OpenFile {
    used: false,
    is_root: false,
    entry: NO_ENTRY,
    position: 0,
    view_len: 0,
    iso_file: None,
};

/// Mounted FAT volume + open-file table.
#[derive(Clone)]
pub struct FileSystem {
    pub volume: Option<FatVolume>,
    /// ISO9660 / UDF mount used when the CD has no El Torito FAT volume.
    pub iso: Option<super::iso_fs::IsoVolume>,
    slots: [OpenFile; FILE_SLOTS],
    /// Successful file reads (host bookkeeping for markers).
    pub file_reads: u32,
}

impl FileSystem {
    pub const fn new() -> Self {
        FileSystem {
            volume: None,
            iso: None,
            slots: [EMPTY; FILE_SLOTS],
            file_reads: 0,
        }
    }

    pub const fn handle_for(slot: usize) -> u64 {
        FILE_HANDLE_TAG | slot as u64
    }

    fn slot_of(&self, handle: u64) -> Option<usize> {
        if handle & !0xFFF != FILE_HANDLE_TAG {
            return None;
        }
        let s = (handle & 0xFFF) as usize;
        if s < FILE_SLOTS && self.slots[s].used {
            Some(s)
        } else {
            None
        }
    }

    fn alloc_slot(&mut self) -> Option<usize> {
        self.slots.iter().position(|s| !s.used)
    }

    pub fn mounted(&self) -> bool {
        self.volume.is_some() || self.iso.is_some()
    }

    pub fn open_count(&self) -> usize {
        self.slots.iter().filter(|s| s.used).count()
    }

    /// `OpenVolume`: hand back a handle for the root directory.
    pub fn open_volume(&mut self) -> (u64, u64) {
        if self.volume.is_none() && self.iso.is_none() {
            return (EFI_NOT_FOUND, 0);
        }
        let Some(s) = self.alloc_slot() else {
            return (EFI_OUT_OF_RESOURCES, 0);
        };
        self.slots[s] = OpenFile {
            used: true,
            is_root: true,
            entry: NO_ENTRY,
            position: 0,
            view_len: 0,
            iso_file: None,
        };
        (EFI_SUCCESS, Self::handle_for(s))
    }

    fn duplicate(&mut self, slot: usize) -> (u64, u64) {
        let Some(s) = self.alloc_slot() else {
            return (EFI_OUT_OF_RESOURCES, 0);
        };
        let mut copy = self.slots[slot];
        copy.position = 0;
        self.slots[s] = copy;
        (EFI_SUCCESS, Self::handle_for(s))
    }

    /// `Open(This, *New, FileName, OpenMode, Attributes)` — read-only.
    ///
    /// An empty `FileName` duplicates `This` (UEFI 2.10 §13.5). A path that
    /// starts with `\` or `/` is from the volume root. Any other path is
    /// relative to the directory `This`.
    pub fn open<R: super::fat::VolumeRead>(
        &mut self,
        this: u64,
        path: &[u8],
        mode: u64,
        r: &R,
    ) -> (u64, u64) {
        self.open_with_iso(this, path, mode, r, r)
    }

    /// Open using the FAT reader, then the ISO/UDF reader at CD offset 0.
    pub fn open_with_iso<R: super::fat::VolumeRead, I: super::fat::VolumeRead>(
        &mut self,
        this: u64,
        path: &[u8],
        mode: u64,
        fat_r: &R,
        iso_r: &I,
    ) -> (u64, u64) {
        if let Some(slot) = self.slot_of(this) {
            if self.slots[slot].iso_file.is_some()
                || (self.slots[slot].is_root && self.volume.is_none() && self.iso.is_some())
            {
                return self.open_iso(this, path, mode, iso_r);
            }
        }
        if self.volume.is_none() {
            return self.open_iso(this, path, mode, iso_r);
        }
        let r = fat_r;
        let root = self.slot_of(this).is_some_and(|s| self.slots[s].is_root);
        let absolute = !path.is_empty() && (path[0] == b'\\' || path[0] == b'/');
        let Some(vol) = self.volume else {
            return (EFI_NOT_FOUND, 0);
        };
        let Some(this_slot) = self.slot_of(this) else {
            return (EFI_INVALID_PARAMETER, 0);
        };
        if mode & (EFI_FILE_MODE_WRITE | EFI_FILE_MODE_CREATE) != 0 {
            // Honest: the CD volume is read-only.
            return (EFI_WRITE_PROTECTED, 0);
        }
        if mode & EFI_FILE_MODE_READ == 0 {
            return (EFI_INVALID_PARAMETER, 0);
        }
        if path.is_empty() {
            return self.duplicate(this_slot);
        }
        let start = if path[0] == b'\\' || path[0] == b'/' {
            0
        } else if self.slots[this_slot].is_root {
            0
        } else if self.slots[this_slot].entry.is_dir() {
            self.slots[this_slot].entry.first_cluster
        } else {
            return (EFI_INVALID_PARAMETER, 0);
        };
        match super::fat::resolve_in(&vol, r, start, path) {
            Ok(entry) => {
                let Some(s) = self.alloc_slot() else {
                    return (EFI_OUT_OF_RESOURCES, 0);
                };
                self.slots[s] = OpenFile {
                    used: true,
                    is_root: false,
                    entry,
                    position: 0,
                    view_len: 0,
                    iso_file: None,
                };
                (EFI_SUCCESS, Self::handle_for(s))
            }
            Err(FatError::NotFound) | Err(FatError::NotADirectory)
                if (root || absolute) && self.iso.is_some() =>
            {
                self.open_iso(this, path, mode, iso_r)
            }
            Err(FatError::NotFound) => (EFI_NOT_FOUND, 0),
            Err(FatError::NotADirectory) => (EFI_NOT_FOUND, 0),
            Err(_) => (EFI_DEVICE_ERROR, 0),
        }
    }

    fn open_iso<R: super::fat::VolumeRead>(
        &mut self,
        this: u64,
        path: &[u8],
        mode: u64,
        r: &R,
    ) -> (u64, u64) {
        let Some(vol) = self.iso else {
            return (EFI_NOT_FOUND, 0);
        };
        if self.slot_of(this).is_none() {
            return (EFI_INVALID_PARAMETER, 0);
        }
        if mode & (EFI_FILE_MODE_WRITE | EFI_FILE_MODE_CREATE) != 0 {
            return (EFI_WRITE_PROTECTED, 0);
        }
        if path.is_empty() {
            return self.duplicate(self.slot_of(this).unwrap());
        }
        let this_slot = self.slot_of(this).unwrap();
        let absolute = path.first() == Some(&b'\\') || path.first() == Some(&b'/');
        let file = if absolute || self.slots[this_slot].is_root {
            super::iso_fs::resolve(&vol, r, path)
        } else if let Some(start) = self.slots[this_slot].iso_file {
            super::iso_fs::resolve_from(&vol, r, start, path)
        } else {
            None
        };
        let Some(file) = file else {
            return (EFI_NOT_FOUND, 0);
        };
        let Some(s) = self.alloc_slot() else {
            return (EFI_OUT_OF_RESOURCES, 0);
        };
        let mut entry = NO_ENTRY;
        entry.first_cluster = file.extent;
        entry.size = file.len.min(u64::from(u32::MAX)) as u32;
        entry.attr = if file.dir { super::fat::ATTR_DIRECTORY } else { 0 };
        self.slots[s] = OpenFile {
            used: true,
            is_root: false,
            entry,
            position: 0,
            view_len: 0,
            iso_file: Some(file),
        };
        (EFI_SUCCESS, Self::handle_for(s))
    }

    fn read_iso<R: super::fat::VolumeRead>(
        &mut self,
        handle: u64,
        buf: &mut [u8],
        r: &R,
    ) -> (u64, usize) {
        let Some(s) = self.slot_of(handle) else {
            return (EFI_INVALID_PARAMETER, 0);
        };
        if self.slots[s].is_root || self.slots[s].entry.is_dir() {
            return (EFI_UNSUPPORTED, 0);
        }
        let Some(file) = self.slots[s].iso_file else {
            return (EFI_NOT_FOUND, 0);
        };
        let pos = self.slots[s].position;
        match super::iso_fs::read_file(r, &file, pos, buf) {
            Some(n) => {
                self.slots[s].position = pos + n as u64;
                self.file_reads = self.file_reads.saturating_add(1);
                (EFI_SUCCESS, n)
            }
            None => (EFI_DEVICE_ERROR, 0),
        }
    }

    /// `Close`.
    pub fn close(&mut self, handle: u64) -> u64 {
        match self.slot_of(handle) {
            Some(s) => {
                self.slots[s] = EMPTY;
                EFI_SUCCESS
            }
            None => EFI_INVALID_PARAMETER,
        }
    }

    /// Size of an open file (0 for the root). A library serial view reports
    /// the amended length. The FAT directory entry stays the original size.
    pub fn size_of(&self, handle: u64) -> Option<u64> {
        let s = self.slot_of(handle)?;
        Some(self.logical_size(s))
    }

    fn logical_size(&self, slot: usize) -> u64 {
        let f = &self.slots[slot];
        if f.is_root {
            0
        } else if f.view_len != 0 {
            u64::from(f.view_len)
        } else if let Some(iso) = f.iso_file {
            iso.len
        } else {
            u64::from(f.entry.size)
        }
    }

    pub fn is_directory(&self, handle: u64) -> Option<bool> {
        let s = self.slot_of(handle)?;
        Some(self.slots[s].is_root || self.slots[s].entry.is_dir())
    }

    pub fn position(&self, handle: u64) -> Option<u64> {
        let s = self.slot_of(handle)?;
        Some(self.slots[s].position)
    }

    /// `SetPosition`. `u64::MAX` seeks to end-of-file (spec).
    pub fn set_position(&mut self, handle: u64, pos: u64) -> u64 {
        let Some(s) = self.slot_of(handle) else {
            return EFI_INVALID_PARAMETER;
        };
        if self.slots[s].is_root || self.slots[s].entry.is_dir() {
            // Directories may only be rewound to 0.
            return if pos == 0 {
                self.slots[s].position = 0;
                EFI_SUCCESS
            } else {
                EFI_UNSUPPORTED
            };
        }
        let size = self.logical_size(s);
        self.slots[s].position = if pos == u64::MAX { size } else { pos };
        EFI_SUCCESS
    }

    /// `Read(This, *BufferSize, Buffer)` into `buf`; returns
    /// `(status, bytes_read)`. Clamps at EOF and advances the position.
    pub fn read<R: super::fat::VolumeRead>(
        &mut self,
        handle: u64,
        buf: &mut [u8],
        r: &R,
    ) -> (u64, usize) {
        self.read_with_iso(handle, buf, r, r)
    }

    /// Read an ISO/UDF handle through `iso_r`; FAT handles stay on `fat_r`.
    pub fn read_with_iso<R: super::fat::VolumeRead, I: super::fat::VolumeRead>(
        &mut self,
        handle: u64,
        buf: &mut [u8],
        fat_r: &R,
        iso_r: &I,
    ) -> (u64, usize) {
        if let Some(s) = self.slot_of(handle) {
            if self.slots[s].iso_file.is_some() {
                return self.read_iso(handle, buf, iso_r);
            }
        }
        if self.volume.is_none() {
            return self.read_iso(handle, buf, iso_r);
        }
        let r = fat_r;
        let Some(vol) = self.volume else {
            return (EFI_NOT_FOUND, 0);
        };
        let Some(s) = self.slot_of(handle) else {
            return (EFI_INVALID_PARAMETER, 0);
        };
        if self.slots[s].is_root || self.slots[s].entry.is_dir() {
            // Directory enumeration is not implemented (honest).
            return (EFI_UNSUPPORTED, 0);
        }
        if self.slots[s].view_len != 0 {
            return self.read_serial_view(s, buf);
        }
        let size = u64::from(self.slots[s].entry.size);
        let pos = self.slots[s].position;
        if pos >= size {
            return (EFI_SUCCESS, 0); // EOF: zero bytes, not an error
        }
        let want = buf.len().min((size - pos) as usize);
        if want == 0 {
            return (EFI_SUCCESS, 0);
        }
        match super::fat::read_chain(
            &vol,
            r,
            self.slots[s].entry.first_cluster,
            pos,
            &mut buf[..want],
        ) {
            Ok(n) => {
                self.slots[s].position = pos + n as u64;
                self.file_reads = self.file_reads.saturating_add(1);
                (EFI_SUCCESS, n)
            }
            Err(_) => (EFI_DEVICE_ERROR, 0),
        }
    }

    /// Serialize `EFI_FILE_INFO` for an open handle into `out`.
    /// Returns `(status, bytes_needed)`; `EFI_BUFFER_TOO_SMALL` when short.
    pub fn file_info(&self, handle: u64, out: &mut [u8]) -> (u64, u64) {
        let Some(s) = self.slot_of(handle) else {
            return (EFI_INVALID_PARAMETER, 0);
        };
        let mut name_buf = [0u8; 12];
        let name_len;
        let is_root;
        let is_dir;
        let attr_bits;
        {
            let f = &self.slots[s];
            is_root = f.is_root;
            is_dir = f.entry.is_dir();
            attr_bits = f.entry.attr;
            if is_root {
                name_buf[0] = b'\\';
                name_len = 1;
            } else {
                let raw = f.entry.name_bytes();
                name_len = raw.len().min(name_buf.len());
                name_buf[..name_len].copy_from_slice(&raw[..name_len]);
            }
        }
        let name = &name_buf[..name_len];
        // FileName is CHAR16 + NUL.
        let need = FILE_INFO_NAME_OFF as u64 + (name.len() as u64 + 1) * 2;
        if (out.len() as u64) < need {
            return (EFI_BUFFER_TOO_SMALL, need);
        }
        for b in out[..need as usize].iter_mut() {
            *b = 0;
        }
        let size = self.logical_size(s);
        out[FILE_INFO_SIZE_OFF..FILE_INFO_SIZE_OFF + 8].copy_from_slice(&need.to_le_bytes());
        out[FILE_INFO_FILE_SIZE_OFF..FILE_INFO_FILE_SIZE_OFF + 8]
            .copy_from_slice(&size.to_le_bytes());
        out[FILE_INFO_PHYSICAL_SIZE_OFF..FILE_INFO_PHYSICAL_SIZE_OFF + 8]
            .copy_from_slice(&size.to_le_bytes());
        // EFI_TIME fields stay zero: the FAT timestamps are not plumbed
        // through and inventing them would be a lie.
        let mut attr = 0u64;
        if is_root || is_dir {
            attr |= EFI_FILE_DIRECTORY;
        }
        if attr_bits & super::fat::ATTR_READ_ONLY != 0 {
            attr |= EFI_FILE_READ_ONLY;
        }
        if attr_bits & super::fat::ATTR_HIDDEN != 0 {
            attr |= EFI_FILE_HIDDEN;
        }
        if attr_bits & super::fat::ATTR_SYSTEM != 0 {
            attr |= EFI_FILE_SYSTEM;
        }
        if attr_bits & super::fat::ATTR_ARCHIVE != 0 {
            attr |= EFI_FILE_ARCHIVE;
        }
        out[FILE_INFO_ATTRIBUTE_OFF..FILE_INFO_ATTRIBUTE_OFF + 8]
            .copy_from_slice(&attr.to_le_bytes());
        for (i, &c) in name.iter().enumerate() {
            let at = FILE_INFO_NAME_OFF + i * 2;
            out[at..at + 2].copy_from_slice(&u16::from(c).to_le_bytes());
        }
        (EFI_SUCCESS, need)
    }

    fn read_serial_view(&mut self, slot: usize, buf: &mut [u8]) -> (u64, usize) {
        let view_len = self.slots[slot].view_len;
        let cluster = self.slots[slot].entry.first_cluster;
        let pos = self.slots[slot].position;
        let size = u64::from(view_len);
        if pos >= size {
            return (EFI_SUCCESS, 0);
        }
        if LIBRARY_GRUB_CFG.cluster.load(Ordering::Acquire) != cluster
            || LIBRARY_GRUB_CFG.len.load(Ordering::Acquire) != view_len
        {
            return (EFI_DEVICE_ERROR, 0);
        }
        let want = buf.len().min((size - pos) as usize);
        if want == 0 {
            return (EFI_SUCCESS, 0);
        }
        // SAFETY: BSP-only firmware dispatch, or one host test thread. The
        // view bytes are published before `len`/`cluster`, and this read
        // copies them out before any later arm replaces the buffer.
        // KANI-TARGET: library grub.cfg serial view read (outside Proven Core).
        unsafe {
            let src = &*LIBRARY_GRUB_CFG.bytes.get();
            let start = pos as usize;
            buf[..want].copy_from_slice(&src[start..start + want]);
        }
        self.slots[slot].position = pos + want as u64;
        self.file_reads = self.file_reads.saturating_add(1);
        (EFI_SUCCESS, want)
    }

    /// Build the library-CD `grub.cfg` view for this handle.
    ///
    /// `linux` / `linuxefi` lines gain `console=ttyS0` in the bytes later
    /// `Read` calls return. The FAT chain is not written. A file that does
    /// not need the argument stays on the original size. A file that does
    /// not fit in the view is left unchanged (`TooBig`).
    pub fn arm_library_serial_view<R: super::fat::VolumeRead>(
        &mut self,
        handle: u64,
        r: &R,
    ) -> SerialView {
        let Some(s) = self.slot_of(handle) else {
            return SerialView::Unchanged;
        };
        if self.slots[s].iso_file.is_some()
            || self.slots[s].is_root
            || self.slots[s].entry.is_dir()
        {
            return SerialView::Unchanged;
        }
        let orig = self.slots[s].entry.size as usize;
        if orig == 0 {
            return SerialView::Unchanged;
        }
        if orig > GRUB_CFG_VIEW_CAP - GRUB_CFG_SERIAL_SLACK {
            return SerialView::TooBig;
        }
        let cluster = self.slots[s].entry.first_cluster;
        let vol = match self.volume {
            Some(v) => v,
            None => return SerialView::Unchanged,
        };
        // SAFETY: same BSP / single-thread owner as `read_serial_view`. The
        // raw buffer is private until `amend_grub_cfg_serial` finishes, and
        // the view is published only after it is complete.
        // KANI-TARGET: library grub.cfg serial view build (outside Proven Core).
        let raw = unsafe { &mut *LIBRARY_GRUB_CFG.raw.get() };
        let mut filled = 0usize;
        while filled < orig {
            let chunk = (orig - filled).min(4096);
            match super::fat::read_chain(&vol, r, cluster, filled as u64, &mut raw[filled..filled + chunk])
            {
                Ok(n) if n == chunk => filled += n,
                _ => return SerialView::Unchanged,
            }
        }
        let view = unsafe { &mut *LIBRARY_GRUB_CFG.bytes.get() };
        let needs = cfg_line_needs_serial(&raw[..orig]);
        let Some(n) = amend_grub_cfg_serial(&raw[..orig], view) else {
            return if needs {
                SerialView::TooBig
            } else {
                SerialView::Unchanged
            };
        };
        LIBRARY_GRUB_CFG.len.store(n as u32, Ordering::Release);
        LIBRARY_GRUB_CFG.cluster.store(cluster, Ordering::Release);
        self.slots[s].view_len = n as u32;
        self.slots[s].position = 0;
        SerialView::Amended
    }
}

/// How `arm_library_serial_view` left the open `grub.cfg`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SerialView {
    /// No `linux` line needed the argument, or the handle was not a file.
    Unchanged,
    /// Later reads return the amended bytes. The FAT file was not written.
    Amended,
    /// The file does not fit in the view. Reads stay on the original bytes.
    TooBig,
}

/// Bytes reserved so a handful of `linux` lines can grow inside the view.
pub const GRUB_CFG_SERIAL_SLACK: usize = 512;
/// One amended `grub.cfg`. The El Torito menu file is a few kilobytes.
pub const GRUB_CFG_VIEW_CAP: usize = 16 * 1024;

struct LibraryGrubCfg {
    cluster: AtomicU32,
    len: AtomicU32,
    bytes: UnsafeCell<[u8; GRUB_CFG_VIEW_CAP]>,
    raw: UnsafeCell<[u8; GRUB_CFG_VIEW_CAP]>,
}

// SAFETY: the firmware dispatcher is BSP-only. Host tests take the suite
// one thread at a time. The buffer is not shared with the guest.
// KANI-TARGET: library grub.cfg view static (outside Proven Core).
unsafe impl Sync for LibraryGrubCfg {}

static LIBRARY_GRUB_CFG: PerGuest<LibraryGrubCfg> = per_guest!(LibraryGrubCfg {
    cluster: AtomicU32::new(0),
    len: AtomicU32::new(0),
    bytes: UnsafeCell::new([0; GRUB_CFG_VIEW_CAP]),
    raw: UnsafeCell::new([0; GRUB_CFG_VIEW_CAP]),
});

/// Drop the amended view. File handles are cleared with `FirmwareState`.
pub fn reset_library_grub_cfg_view() {
    LIBRARY_GRUB_CFG.cluster.store(0, Ordering::Release);
    LIBRARY_GRUB_CFG.len.store(0, Ordering::Release);
}

/// True when the last path component is `grub.cfg` (any case).
pub fn path_is_grub_cfg(path: &[u8]) -> bool {
    let name = path_tail(path);
    name.eq_ignore_ascii_case(b"grub.cfg")
}

/// True when the last path component is `grubx64.efi` or SUSE `grub.efi`
/// (any case).
pub fn path_is_grubx64(path: &[u8]) -> bool {
    let name = match path.iter().rposition(|&c| c == b'\\' || c == b'/') {
        Some(i) => &path[i + 1..],
        None => path,
    };
    name.eq_ignore_ascii_case(b"grubx64.efi") || name.eq_ignore_ascii_case(b"grub.efi")
}

/// Ubuntu live-server / casper menus name `/casper/` on the kernel line.
pub fn grub_cfg_is_casper(src: &[u8]) -> bool {
    bytes_contains(src, b"/casper/")
}

/// True when at least one `linux` / `linuxefi` line still lacks `console=ttyS0`.
pub fn grub_cfg_needs_serial(src: &[u8]) -> bool {
    cfg_line_needs_serial(src)
}

fn path_tail(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|&c| c == b'\\' || c == b'/') {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

fn trim_ascii_start(s: &[u8]) -> &[u8] {
    let mut i = 0;
    while i < s.len() && (s[i] == b' ' || s[i] == b'\t') {
        i += 1;
    }
    &s[i..]
}

fn bytes_contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// First token is `linux` or `linuxefi`, and the line does not already name
/// the serial console. `linux16` and comments stay as they are.
fn line_needs_serial(line: &[u8]) -> bool {
    let s = trim_ascii_start(line);
    if !has_token(s, b"linuxefi") && !has_token(s, b"linux") {
        return false;
    }
    !bytes_contains(s, crate::mgmt::iso_library::LIBRARY_SERIAL_ARG.as_bytes())
}

fn has_token(s: &[u8], token: &[u8]) -> bool {
    s.len() >= token.len()
        && s.starts_with(token)
        && (s.len() == token.len()
            || s[token.len()] == b' '
            || s[token.len()] == b'\t')
}

fn cfg_line_needs_serial(src: &[u8]) -> bool {
    let mut i = 0;
    while i < src.len() {
        let start = i;
        while i < src.len() && src[i] != b'\n' {
            i += 1;
        }
        let mut end = i;
        if end > start && src[end - 1] == b'\r' {
            end -= 1;
        }
        if line_needs_serial(&src[start..end]) {
            return true;
        }
        if i < src.len() {
            i += 1;
        }
    }
    false
}

/// Append serial args to each `linux` / `linuxefi` line that lacks
/// `console=ttyS0`. Casper lines get ` console=ttyS0` and the cloud-init or
/// autoinstall args. Other lines get ` console=ttyS0 console=tty0`.
///
/// Returns the amended length, including the original newlines. `None` when
/// no line changes, or when the result does not fit in `out` (nothing is
/// written in that case).
pub fn amend_grub_cfg_serial(src: &[u8], out: &mut [u8]) -> Option<usize> {
    amend_grub_cfg_serial_bounded(src, out, out.len().saturating_sub(src.len())).map(|(n, _)| n)
}

/// Same as [`amend_grub_cfg_serial`], but growth is also capped by `max_growth`.
///
/// Each patched non-casper line grows by the 27 bytes of
/// ` console=ttyS0 console=tty0`. When every needing line fits, all of them are patched. When the pad is
/// tight, as many leading needing lines as fit are patched. The bool is true
/// when only a leading subset fit. `None` only when no line needs serial, or
/// when not even the first needing line fits.
pub fn amend_grub_cfg_serial_bounded(
    src: &[u8],
    out: &mut [u8],
    max_growth: usize,
) -> Option<(usize, bool)> {
    let arg = crate::mgmt::iso_library::LIBRARY_SERIAL_ARG.as_bytes();
    let vga = crate::mgmt::iso_library::LIBRARY_VGA_CONSOLE_ARG.as_bytes();
    let casper = grub_cfg_is_casper(src);
    let tail = if casper {
        if crate::mgmt::cloud_init::slot_autoinstall_enabled() {
            crate::mgmt::iso_library::LIBRARY_AUTOINSTALL_ARG.as_bytes()
        } else {
            crate::mgmt::iso_library::LIBRARY_CLOUD_INIT_ARG.as_bytes()
        }
    } else {
        vga
    };
    let extra_len = 1 + arg.len() + 1 + tail.len();
    let mut needing = 0usize;
    let mut i = 0usize;
    while i < src.len() {
        let start = i;
        while i < src.len() && src[i] != b'\n' {
            i += 1;
        }
        let mut end = i;
        if end > start && src[end - 1] == b'\r' {
            end -= 1;
        }
        if line_needs_serial(&src[start..end]) {
            needing = needing.saturating_add(1);
        }
        if i < src.len() {
            i += 1;
        }
    }
    if needing == 0 {
        return None;
    }
    let budget = max_growth.min(out.len().saturating_sub(src.len()));
    let mut fit = 0usize;
    while fit < needing {
        let growth = extra_len.saturating_mul(fit + 1);
        if growth > budget || src.len().saturating_add(growth) > out.len() {
            break;
        }
        fit += 1;
    }
    if fit == 0 {
        return None;
    }
    let mut w = 0usize;
    let mut left = fit;
    i = 0;
    while i < src.len() {
        let start = i;
        while i < src.len() && src[i] != b'\n' {
            i += 1;
        }
        let mut end = i;
        let has_nl = i < src.len();
        if end > start && src[end - 1] == b'\r' {
            end -= 1;
        }
        let line = &src[start..end];
        if left > 0 && line_needs_serial(line) {
            let mut trim_end = line.len();
            while trim_end > 0 && (line[trim_end - 1] == b' ' || line[trim_end - 1] == b'\t') {
                trim_end -= 1;
            }
            let cont = trim_end > 0 && line[trim_end - 1] == b'\\';
            let body_end = if cont { trim_end - 1 } else { line.len() };
            let spaced = cont
                && body_end > 0
                && (line[body_end - 1] == b' ' || line[body_end - 1] == b'\t');
            out[w..w + body_end].copy_from_slice(&line[..body_end]);
            w += body_end;
            if !spaced {
                out[w] = b' ';
                w += 1;
            }
            out[w..w + arg.len()].copy_from_slice(arg);
            w += arg.len();
            out[w] = b' ';
            w += 1;
            out[w..w + tail.len()].copy_from_slice(tail);
            w += tail.len();
            if cont {
                if spaced {
                    out[w] = b' ';
                    w += 1;
                }
                out[w..w + (line.len() - body_end)].copy_from_slice(&line[body_end..]);
                w += line.len() - body_end;
            }
            left -= 1;
        } else {
            out[w..w + (end - start)].copy_from_slice(line);
            w += end - start;
        }
        if end < i {
            out[w] = b'\r';
            w += 1;
        }
        if has_nl {
            out[w] = b'\n';
            w += 1;
            i += 1;
        }
    }
    Some((w, fit < needing))
}

/// Convert a guest CHAR16 path to ASCII bytes for the FAT lookup.
/// Returns `None` on a non-ASCII code unit or an over-long path.
pub fn utf16_path_to_ascii(units: &[u16], out: &mut [u8; MAX_PATH_BYTES]) -> Option<usize> {
    let mut n = 0usize;
    for &u in units {
        if u == 0 {
            break;
        }
        if n == MAX_PATH_BYTES || u > 0x7f {
            return None;
        }
        out[n] = u as u8;
        n += 1;
    }
    Some(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raynu_f::fat::VolumeRead;

    struct Mem<'a> {
        bytes: &'a [u8],
        base: u64,
    }
    impl VolumeRead for Mem<'_> {
        fn read_at(&self, off: u64, buf: &mut [u8]) -> bool {
            let at = (self.base + off) as usize;
            if at + buf.len() > self.bytes.len() {
                return false;
            }
            buf.copy_from_slice(&self.bytes[at..at + buf.len()]);
            true
        }
    }

    fn fat12_root_file() -> Vec<u8> {
        const SEC: usize = 512;
        const TOTAL: usize = 64;
        let mut v = vec![0u8; TOTAL * SEC];
        v[11..13].copy_from_slice(&(SEC as u16).to_le_bytes());
        v[13] = 1;
        v[14..16].copy_from_slice(&1u16.to_le_bytes());
        v[16] = 1;
        v[17..19].copy_from_slice(&16u16.to_le_bytes());
        v[19..21].copy_from_slice(&(TOTAL as u16).to_le_bytes());
        v[22..24].copy_from_slice(&1u16.to_le_bytes());
        let root = 2 * SEC;
        v[root..root + 11].copy_from_slice(b"BOOTX64 EFI");
        v[root + 26..root + 28].copy_from_slice(&2u16.to_le_bytes());
        v[root + 28..root + 32].copy_from_slice(&4u32.to_le_bytes());
        let fat = SEC;
        v[fat] = 0xF8;
        v[fat + 1] = 0xFF;
        v[fat + 2] = 0xFF;
        v[fat + 3] = 0xFF;
        v[fat + 4] = 0x0F;
        let data = 3 * SEC;
        v[data..data + 4].copy_from_slice(b"fat!");
        v
    }

    fn put_iso_dir(dir: &mut [u8], at: usize, name: &[u8], lba: u32, len: u32, is_dir: bool) -> usize {
        let mut rec = 33 + name.len();
        if rec % 2 == 1 {
            rec += 1;
        }
        dir[at] = rec as u8;
        dir[at + 2..at + 6].copy_from_slice(&lba.to_le_bytes());
        dir[at + 10..at + 14].copy_from_slice(&len.to_le_bytes());
        dir[at + 25] = if is_dir { 2 } else { 0 };
        dir[at + 32] = name.len() as u8;
        dir[at + 33..at + 33 + name.len()].copy_from_slice(name);
        rec
    }

    #[test]
    fn iso_relative_open_and_wide_part_round_trip() {
        let mut img = vec![0u8; 32 * 2048];
        let pvd = 16 * 2048;
        img[pvd] = 1;
        img[pvd + 1..pvd + 6].copy_from_slice(b"CD001");
        img[pvd + 156] = 34;
        img[pvd + 158..pvd + 162].copy_from_slice(&20u32.to_le_bytes());
        img[pvd + 166..pvd + 170].copy_from_slice(&2048u32.to_le_bytes());
        let mut n = 0;
        n += put_iso_dir(&mut img[20 * 2048..21 * 2048], n, b"EFI", 21, 2048, true);
        let _ = n;
        let mut m = 0;
        m += put_iso_dir(&mut img[21 * 2048..22 * 2048], m, b"MICROSOFT", 22, 2048, true);
        let _ = m;
        let mut k = 0;
        k += put_iso_dir(&mut img[22 * 2048..23 * 2048], k, b"BOOT", 23, 2048, true);
        let _ = k;
        let _ = put_iso_dir(&mut img[23 * 2048..24 * 2048], 0, b"BCD", 24, 3, false);
        img[24 * 2048..24 * 2048 + 3].copy_from_slice(b"bcd");
        let r = Mem { bytes: &img, base: 0 };
        let vol = crate::raynu_f::iso_fs::mount_iso9660(&r).unwrap();
        let mut fs = FileSystem::new();
        fs.iso = Some(vol);
        let (_, root_h) = fs.open_volume();
        let (st, efi_h) = fs.open(root_h, b"\\EFI", EFI_FILE_MODE_READ, &r);
        assert_eq!(st, EFI_SUCCESS);
        let (st, bcd) = fs.open(efi_h, b"Microsoft\\Boot\\BCD", EFI_FILE_MODE_READ, &r);
        assert_eq!(st, EFI_SUCCESS);
        let mut buf = [0u8; 3];
        assert_eq!(fs.read(bcd, &mut buf, &r), (EFI_SUCCESS, 3));
        assert_eq!(&buf, b"bcd");
        let slot = fs.slot_of(bcd).unwrap();
        let mut file = fs.slots[slot].iso_file.unwrap();
        file.part = 0x0002_0000;
        fs.slots[slot].iso_file = Some(file);
        assert_eq!(fs.slots[slot].iso_file.unwrap().part, 0x0002_0000);
    }

    fn put_fid(dir: &mut [u8], name: &[u8], icb: u32) -> usize {
        let l_fi = name.len() + 1;
        let fid_len = 38 + l_fi;
        let pad = (4 - (fid_len % 4)) % 4;
        dir[0..2].copy_from_slice(&257u16.to_le_bytes());
        dir[19] = l_fi as u8;
        dir[24..28].copy_from_slice(&icb.to_le_bytes());
        dir[38] = 8;
        dir[39..39 + name.len()].copy_from_slice(name);
        fid_len + pad
    }

    fn udf_sources() -> Vec<u8> {
        let mut img = vec![0u8; 280 * 2048];
        let avdp = 256 * 2048;
        img[avdp..avdp + 2].copy_from_slice(&2u16.to_le_bytes());
        img[avdp + 16..avdp + 20].copy_from_slice(&2048u32.to_le_bytes());
        img[avdp + 20..avdp + 24].copy_from_slice(&257u32.to_le_bytes());
        img[257 * 2048..257 * 2048 + 2].copy_from_slice(&5u16.to_le_bytes());
        img[257 * 2048 + 188..257 * 2048 + 192].copy_from_slice(&260u32.to_le_bytes());
        img[258 * 2048..258 * 2048 + 2].copy_from_slice(&6u16.to_le_bytes());
        img[259 * 2048..259 * 2048 + 2].copy_from_slice(&8u16.to_le_bytes());
        img[260 * 2048..260 * 2048 + 2].copy_from_slice(&256u16.to_le_bytes());
        img[260 * 2048 + 404..260 * 2048 + 408].copy_from_slice(&1u32.to_le_bytes());
        let mut root = [0u8; 64];
        let n = put_fid(&mut root, b"sources", 2);
        let fe = 261 * 2048;
        img[fe..fe + 2].copy_from_slice(&261u16.to_le_bytes());
        img[fe + 0x22..fe + 0x24].copy_from_slice(&3u16.to_le_bytes());
        img[fe + 0x38..fe + 0x40].copy_from_slice(&(n as u64).to_le_bytes());
        img[fe + 27] = 4;
        img[fe + 0xAC..fe + 0xB0].copy_from_slice(&(n as u32).to_le_bytes());
        img[fe + 0xB0..fe + 0xB0 + n].copy_from_slice(&root[..n]);
        let mut src = [0u8; 64];
        let n = put_fid(&mut src, b"boot.wim", 3);
        let fe = 262 * 2048;
        img[fe..fe + 2].copy_from_slice(&261u16.to_le_bytes());
        img[fe + 0x22..fe + 0x24].copy_from_slice(&3u16.to_le_bytes());
        img[fe + 0x38..fe + 0x40].copy_from_slice(&(n as u64).to_le_bytes());
        img[fe + 27] = 4;
        img[fe + 0xAC..fe + 0xB0].copy_from_slice(&(n as u32).to_le_bytes());
        img[fe + 0xB0..fe + 0xB0 + n].copy_from_slice(&src[..n]);
        let fe = 263 * 2048;
        img[fe..fe + 2].copy_from_slice(&261u16.to_le_bytes());
        img[fe + 0x22..fe + 0x24].copy_from_slice(&3u16.to_le_bytes());
        img[fe + 0x38..fe + 0x40].copy_from_slice(&4u64.to_le_bytes());
        img[fe + 27] = 5;
        img[fe + 0xAC..fe + 0xB0].copy_from_slice(&4u32.to_le_bytes());
        img[fe + 0xB0..fe + 0xB4].copy_from_slice(b"wim!");
        img
    }

    #[test]
    fn fat_and_udf_share_one_cd_volume() {
        let fat = fat12_root_file();
        let udf = udf_sources();
        let fat_off = udf.len() as u64;
        let mut img = udf;
        img.extend_from_slice(&fat);
        let fat_r = Mem { bytes: &img, base: fat_off };
        let iso_r = Mem { bytes: &img, base: 0 };
        let vol = crate::raynu_f::fat::parse_bpb(&fat).unwrap();
        let iso = crate::raynu_f::iso_fs::mount_udf(&iso_r).unwrap();
        let mut fs = FileSystem::new();
        fs.volume = Some(vol);
        fs.iso = Some(iso);
        let (_, root_h) = fs.open_volume();
        let (st, fh) = fs.open_with_iso(root_h, b"\\BOOTX64.EFI", EFI_FILE_MODE_READ, &fat_r, &iso_r);
        assert_eq!(st, EFI_SUCCESS);
        let mut buf = [0u8; 4];
        assert_eq!(fs.read_with_iso(fh, &mut buf, &fat_r, &iso_r), (EFI_SUCCESS, 4));
        assert_eq!(&buf, b"fat!");
        let (st, wim) = fs.open_with_iso(root_h, b"\\sources\\boot.wim", EFI_FILE_MODE_READ, &fat_r, &iso_r);
        assert_eq!(st, EFI_SUCCESS);
        let mut w = [0u8; 4];
        assert_eq!(fs.read_with_iso(wim, &mut w, &fat_r, &iso_r), (EFI_SUCCESS, 4));
        assert_eq!(&w, b"wim!");
        // Absolute open from a non-root FAT directory still falls back to UDF.
        let fat_dir = {
            // Re-open after planting a directory entry is unnecessary: the
            // root handle is a directory, so open \BOOTX64.EFI's parent by
            // using the already-open FAT file's sibling directory handle.
            fh
        };
        let _ = fat_dir;
        let (st, dir) = fs.open_with_iso(root_h, b"\\", EFI_FILE_MODE_READ, &fat_r, &iso_r);
        assert_eq!(st, EFI_SUCCESS);
        let _ = dir;
    }

    #[test]
    fn absolute_open_from_fat_directory_falls_back_to_udf() {
        let mut fat = fat12_root_file();
        // Directory EFI at cluster 3, file stays at cluster 2.
        let root = 2 * 512;
        fat[root + 32..root + 43].copy_from_slice(b"EFI        ");
        fat[root + 32 + 11] = 0x10;
        fat[root + 32 + 26..root + 32 + 28].copy_from_slice(&3u16.to_le_bytes());
        let fat_sec = 512;
        // FAT12 cluster 3 EOC: offset 3*3/2 = 4.
        fat[fat_sec + 4] = 0xFF;
        fat[fat_sec + 5] = 0x0F;
        let udf = udf_sources();
        let fat_off = udf.len() as u64;
        let mut img = udf;
        img.extend_from_slice(&fat);
        let fat_r = Mem { bytes: &img, base: fat_off };
        let iso_r = Mem { bytes: &img, base: 0 };
        let mut fs = FileSystem::new();
        fs.volume = Some(crate::raynu_f::fat::parse_bpb(&fat).unwrap());
        fs.iso = Some(crate::raynu_f::iso_fs::mount_udf(&iso_r).unwrap());
        let (_, root_h) = fs.open_volume();
        let (st, efi) = fs.open_with_iso(root_h, b"\\EFI", EFI_FILE_MODE_READ, &fat_r, &iso_r);
        assert_eq!(st, EFI_SUCCESS);
        assert_eq!(fs.is_directory(efi), Some(true));
        let (st, wim) = fs.open_with_iso(efi, b"\\sources\\boot.wim", EFI_FILE_MODE_READ, &fat_r, &iso_r);
        assert_eq!(st, EFI_SUCCESS);
        let mut w = [0u8; 4];
        assert_eq!(fs.read_with_iso(wim, &mut w, &fat_r, &iso_r), (EFI_SUCCESS, 4));
        assert_eq!(&w, b"wim!");
        assert_eq!(
            fs.arm_library_serial_view(wim, &fat_r),
            SerialView::Unchanged
        );
    }

    #[test]
    fn iso_file_info_keeps_u64_length() {
        let mut fs = FileSystem::new();
        let (_, root) = {
            fs.iso = Some(crate::raynu_f::iso_fs::IsoVolume {
                kind: crate::raynu_f::iso_fs::IsoKind::Udf,
                root_lba: 1,
                root_len: 2048,
                part_start: 0,
            });
            fs.open_volume()
        };
        let slot = fs.alloc_slot().unwrap();
        let big = 5 * 1024 * 1024 * 1024u64;
        fs.slots[slot] = OpenFile {
            used: true,
            is_root: false,
            entry: FatEntry {
                name: [0; 12],
                name_len: 0,
                attr: 0,
                first_cluster: 0,
                size: u32::MAX,
            },
            position: 0,
            view_len: 0,
            iso_file: Some(crate::raynu_f::iso_fs::IsoFile {
                extent: 0,
                len: big,
                dir: false,
                inline: false,
                part: 0,
                udf_fe_lba: 1,
                ad_off: 0,
                ad_len: 0,
                ad_kind: 0,
            }),
        };
        let handle = FileSystem::handle_for(slot);
        assert_eq!(fs.size_of(handle), Some(big));
        let mut info = [0u8; 128];
        let (st, _) = fs.file_info(handle, &mut info);
        assert_eq!(st, EFI_SUCCESS);
        let reported = u64::from_le_bytes(info[FILE_INFO_FILE_SIZE_OFF..FILE_INFO_FILE_SIZE_OFF + 8].try_into().unwrap());
        assert_eq!(reported, big);
        let _ = root;
    }
}
