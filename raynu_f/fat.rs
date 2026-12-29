//! FAT12/16/32 reader for RayNu-F's `SimpleFileSystem`.
//!
//! Pillar: [Z] · Proven Core: **outside** (ADR-016)
//!
//! The volume is the El Torito EFI boot image embedded in the product ISO — a
//! FAT filesystem whose extent comes from [`crate::mgmt::el_torito`]. This
//! module reads it through a caller-supplied `read` closure so it works over
//! the CD `BlockIo` backing store, a host `Vec`, or the install disk.
//!
//! Scope is deliberate: enough to resolve `\EFI\BOOT\BOOTX64.EFI`, Ubuntu
//! `\EFI\ubuntu\grubx64.efi`, and Windows `\EFI\Microsoft\Boot\bootmgfw.efi`.
//! `find_in_dir` matches 8.3 short names and VFAT long names. `parse_dir_entry`
//! still skips LFN slots so directory walks keep returning short names.

/// Directory entry size.
pub const DIR_ENTRY_SIZE: usize = 32;
/// Attribute bits.
pub const ATTR_READ_ONLY: u8 = 0x01;
pub const ATTR_HIDDEN: u8 = 0x02;
pub const ATTR_SYSTEM: u8 = 0x04;
pub const ATTR_VOLUME_ID: u8 = 0x08;
pub const ATTR_DIRECTORY: u8 = 0x10;
pub const ATTR_ARCHIVE: u8 = 0x20;
/// An LFN entry has all four of RO|HIDDEN|SYSTEM|VOLUME_ID set.
pub const ATTR_LONG_NAME: u8 = 0x0F;
/// Deleted / end-of-directory markers.
pub const DIR_ENTRY_FREE: u8 = 0xE5;
pub const DIR_ENTRY_END: u8 = 0x00;
/// Cap on cluster-chain hops so a cyclic FAT cannot spin forever.
pub const MAX_CHAIN_HOPS: u32 = 1 << 20;
/// Longest path we resolve (components).
pub const MAX_PATH_COMPONENTS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FatKind {
    Fat12,
    Fat16,
    Fat32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FatError {
    ShortRead,
    BadBpb,
    NotFound,
    NotADirectory,
    IsADirectory,
    BadChain,
    PathTooLong,
}

/// Parsed BIOS Parameter Block plus derived geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FatVolume {
    pub kind: FatKind,
    pub bytes_per_sector: u32,
    pub sectors_per_cluster: u32,
    pub reserved_sectors: u32,
    pub num_fats: u32,
    pub root_entries: u32,
    pub total_sectors: u32,
    pub fat_sectors: u32,
    /// First sector of the FAT region.
    pub fat_start: u32,
    /// First sector of the fixed root directory (FAT12/16 only).
    pub root_start: u32,
    pub root_sectors: u32,
    /// First sector of the data region (cluster 2).
    pub data_start: u32,
    pub cluster_count: u32,
    /// FAT32 root directory first cluster.
    pub root_cluster: u32,
}

fn u16_at(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}
fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// Parse the BPB from the volume's first 512 bytes.
pub fn parse_bpb(boot: &[u8]) -> Result<FatVolume, FatError> {
    if boot.len() < 512 {
        return Err(FatError::ShortRead);
    }
    let bytes_per_sector = u32::from(u16_at(boot, 11));
    let sectors_per_cluster = u32::from(boot[13]);
    let reserved_sectors = u32::from(u16_at(boot, 14));
    let num_fats = u32::from(boot[16]);
    let root_entries = u32::from(u16_at(boot, 17));
    let total16 = u32::from(u16_at(boot, 19));
    let fat16_sectors = u32::from(u16_at(boot, 22));
    let total32 = u32_at(boot, 32);
    let fat32_sectors = u32_at(boot, 36);
    let root_cluster = u32_at(boot, 44);

    if !matches!(bytes_per_sector, 512 | 1024 | 2048 | 4096)
        || !sectors_per_cluster.is_power_of_two()
        || sectors_per_cluster == 0
        || sectors_per_cluster > 128
        || reserved_sectors == 0
        || !(1..=2).contains(&num_fats)
    {
        return Err(FatError::BadBpb);
    }
    let total_sectors = if total16 != 0 { total16 } else { total32 };
    let fat_sectors = if fat16_sectors != 0 {
        fat16_sectors
    } else {
        fat32_sectors
    };
    if total_sectors == 0 || fat_sectors == 0 {
        return Err(FatError::BadBpb);
    }
    // Root dir sectors (0 for FAT32).
    let root_sectors =
        (root_entries * DIR_ENTRY_SIZE as u32 + bytes_per_sector - 1) / bytes_per_sector;
    let fat_start = reserved_sectors;
    let root_start = fat_start + num_fats * fat_sectors;
    let data_start = root_start + root_sectors;
    if data_start >= total_sectors {
        return Err(FatError::BadBpb);
    }
    let cluster_count = (total_sectors - data_start) / sectors_per_cluster;
    // FAT type is defined by cluster count (Microsoft FAT spec).
    let kind = if cluster_count < 4085 {
        FatKind::Fat12
    } else if cluster_count < 65525 {
        FatKind::Fat16
    } else {
        FatKind::Fat32
    };
    if kind == FatKind::Fat32 && (root_entries != 0 || root_cluster < 2) {
        return Err(FatError::BadBpb);
    }
    if kind != FatKind::Fat32 && root_entries == 0 {
        return Err(FatError::BadBpb);
    }
    Ok(FatVolume {
        kind,
        bytes_per_sector,
        sectors_per_cluster,
        reserved_sectors,
        num_fats,
        root_entries,
        total_sectors,
        fat_sectors,
        fat_start,
        root_start,
        root_sectors,
        data_start,
        cluster_count,
        root_cluster,
    })
}

impl FatVolume {
    pub const fn cluster_bytes(&self) -> u32 {
        self.bytes_per_sector * self.sectors_per_cluster
    }

    /// Byte offset of a data cluster within the volume.
    pub const fn cluster_offset(&self, cluster: u32) -> u64 {
        let sector = self.data_start + (cluster - 2) * self.sectors_per_cluster;
        sector as u64 * self.bytes_per_sector as u64
    }

    /// End-of-chain test for this FAT width.
    pub const fn is_end_of_chain(&self, entry: u32) -> bool {
        match self.kind {
            FatKind::Fat12 => entry >= 0xFF8,
            FatKind::Fat16 => entry >= 0xFFF8,
            FatKind::Fat32 => (entry & 0x0FFF_FFFF) >= 0x0FFF_FFF8,
        }
    }

    /// Whether a cluster number can name real data.
    pub const fn cluster_is_valid(&self, cluster: u32) -> bool {
        cluster >= 2 && cluster < self.cluster_count + 2
    }
}

/// One resolved directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FatEntry {
    /// 8.3 name, upper-case, no padding, dot only when an extension exists.
    pub name: [u8; 12],
    pub name_len: usize,
    pub attr: u8,
    pub first_cluster: u32,
    pub size: u32,
}

impl FatEntry {
    pub fn is_dir(&self) -> bool {
        self.attr & ATTR_DIRECTORY != 0
    }
    pub fn name_bytes(&self) -> &[u8] {
        &self.name[..self.name_len]
    }
}

/// Render a raw 11-byte 8.3 field as `NAME.EXT`.
pub fn short_name(raw: &[u8]) -> ([u8; 12], usize) {
    let mut out = [0u8; 12];
    let mut n = 0usize;
    for &c in raw[..8].iter() {
        if c == b' ' {
            break;
        }
        out[n] = c.to_ascii_uppercase();
        n += 1;
    }
    let has_ext = raw[8..11].iter().any(|&c| c != b' ');
    if has_ext {
        out[n] = b'.';
        n += 1;
        for &c in raw[8..11].iter() {
            if c == b' ' {
                break;
            }
            out[n] = c.to_ascii_uppercase();
            n += 1;
        }
    }
    (out, n)
}

/// Decode a 32-byte directory entry. `None` for free/LFN/end entries.
pub fn parse_dir_entry(e: &[u8]) -> Option<FatEntry> {
    if e.len() < DIR_ENTRY_SIZE || e[0] == DIR_ENTRY_END || e[0] == DIR_ENTRY_FREE {
        return None;
    }
    let attr = e[11];
    if attr & ATTR_LONG_NAME == ATTR_LONG_NAME {
        return None; // LFN slot: skipped (we match short names)
    }
    if attr & ATTR_VOLUME_ID != 0 {
        return None; // volume label
    }
    let (name, name_len) = short_name(&e[..11]);
    let hi = u32::from(u16_at(e, 20));
    let lo = u32::from(u16_at(e, 26));
    Some(FatEntry {
        name,
        name_len,
        attr,
        first_cluster: (hi << 16) | lo,
        size: u32_at(e, 28),
    })
}

/// Volume reader: `read(offset, buf) -> bool`, offsets relative to the FAT
/// volume start (the El Torito boot image, not the ISO).
pub trait VolumeRead {
    fn read_at(&self, off: u64, buf: &mut [u8]) -> bool;
}

/// Next cluster in the chain.
pub fn next_cluster<R: VolumeRead>(
    vol: &FatVolume,
    r: &R,
    cluster: u32,
) -> Result<u32, FatError> {
    let fat_base = vol.fat_start as u64 * vol.bytes_per_sector as u64;
    match vol.kind {
        FatKind::Fat32 => {
            let off = fat_base + cluster as u64 * 4;
            let mut b = [0u8; 4];
            if !r.read_at(off, &mut b) {
                return Err(FatError::ShortRead);
            }
            Ok(u32::from_le_bytes(b) & 0x0FFF_FFFF)
        }
        FatKind::Fat16 => {
            let off = fat_base + cluster as u64 * 2;
            let mut b = [0u8; 2];
            if !r.read_at(off, &mut b) {
                return Err(FatError::ShortRead);
            }
            Ok(u32::from(u16::from_le_bytes(b)))
        }
        FatKind::Fat12 => {
            // 12 bits per entry: byte offset = cluster * 3 / 2.
            let off = fat_base + (cluster as u64 * 3) / 2;
            let mut b = [0u8; 2];
            if !r.read_at(off, &mut b) {
                return Err(FatError::ShortRead);
            }
            let raw = u16::from_le_bytes(b);
            Ok(u32::from(if cluster & 1 == 0 {
                raw & 0x0FFF
            } else {
                raw >> 4
            }))
        }
    }
}

/// Read `buf.len()` bytes starting `offset` bytes into a cluster chain.
pub fn read_chain<R: VolumeRead>(
    vol: &FatVolume,
    r: &R,
    first_cluster: u32,
    offset: u64,
    buf: &mut [u8],
) -> Result<usize, FatError> {
    if buf.is_empty() {
        return Ok(0);
    }
    let cbytes = vol.cluster_bytes() as u64;
    if cbytes == 0 {
        return Err(FatError::BadBpb);
    }
    // Walk to the cluster holding `offset`.
    let mut cluster = first_cluster;
    let mut skip = offset / cbytes;
    let mut hops = 0u32;
    while skip > 0 {
        if !vol.cluster_is_valid(cluster) {
            return Err(FatError::BadChain);
        }
        cluster = next_cluster(vol, r, cluster)?;
        if vol.is_end_of_chain(cluster) {
            return Ok(0); // offset past EOF
        }
        skip -= 1;
        hops += 1;
        if hops > MAX_CHAIN_HOPS {
            return Err(FatError::BadChain);
        }
    }
    let mut done = 0usize;
    let mut within = offset % cbytes;
    while done < buf.len() {
        if !vol.cluster_is_valid(cluster) {
            return Err(FatError::BadChain);
        }
        let take = ((cbytes - within) as usize).min(buf.len() - done);
        let at = vol.cluster_offset(cluster) + within;
        if !r.read_at(at, &mut buf[done..done + take]) {
            return Err(FatError::ShortRead);
        }
        done += take;
        within = 0;
        if done == buf.len() {
            break;
        }
        cluster = next_cluster(vol, r, cluster)?;
        if vol.is_end_of_chain(cluster) {
            break;
        }
        hops += 1;
        if hops > MAX_CHAIN_HOPS {
            return Err(FatError::BadChain);
        }
    }
    Ok(done)
}

/// VFAT LFN checksum of the 11-byte 8.3 field (Microsoft FAT spec).
pub fn lfn_checksum(raw11: &[u8]) -> u8 {
    let mut sum = 0u8;
    let mut i = 0usize;
    while i < 11 && i < raw11.len() {
        sum = sum.rotate_right(1).wrapping_add(raw11[i]);
        i += 1;
    }
    sum
}

/// Assembled VFAT long name. Allocation-free; 20 slots × 13 UTF-16 units.
struct LfnAccum {
    chars: [u16; 260],
    total_slots: u8,
    expected_seq: u8,
    checksum: u8,
}

impl LfnAccum {
    const fn empty() -> Self {
        Self {
            chars: [0; 260],
            total_slots: 0,
            expected_seq: 0,
            checksum: 0,
        }
    }

    fn reset(&mut self) {
        self.total_slots = 0;
        self.expected_seq = 0;
        self.checksum = 0;
    }

    fn is_lfn(e: &[u8]) -> bool {
        e.len() >= DIR_ENTRY_SIZE && e[11] == ATTR_LONG_NAME && e[12] == 0 && e[26] == 0 && e[27] == 0
    }

    fn decode_slot(e: &[u8], dst: &mut [u16]) {
        let offs = [1usize, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
        let mut i = 0usize;
        while i < 13 {
            dst[i] = u16::from_le_bytes([e[offs[i]], e[offs[i] + 1]]);
            i += 1;
        }
    }

    fn push(&mut self, e: &[u8]) {
        let ord = e[0];
        let seq = ord & 0x3F;
        if seq == 0 || seq > 20 {
            self.reset();
            return;
        }
        let start = (seq as usize - 1) * 13;
        if ord & 0x40 != 0 {
            self.reset();
            self.total_slots = seq;
            self.expected_seq = seq - 1;
            self.checksum = e[13];
            Self::decode_slot(e, &mut self.chars[start..start + 13]);
        } else if self.expected_seq != 0 && seq == self.expected_seq && e[13] == self.checksum {
            Self::decode_slot(e, &mut self.chars[start..start + 13]);
            self.expected_seq -= 1;
        } else {
            self.reset();
        }
    }

    fn ready(&self, sfn: &[u8]) -> bool {
        self.expected_seq == 0
            && self.total_slots != 0
            && sfn.len() >= 11
            && self.checksum == lfn_checksum(&sfn[..11])
    }

    fn matches(&self, name: &[u8]) -> bool {
        let max = self.total_slots as usize * 13;
        let mut idx = 0usize;
        let mut i = 0usize;
        while i < max {
            let c = self.chars[i];
            if c == 0 {
                break;
            }
            if c >= 128 || idx >= name.len() || !(c as u8).eq_ignore_ascii_case(&name[idx]) {
                return false;
            }
            idx += 1;
            i += 1;
        }
        idx == name.len()
    }
}

/// Match one directory slot. Updates `lfn` and always clears it after a
/// non-LFN entry so a stale long name cannot attach to a later file.
fn match_dir_slot(e: &[u8], name: &[u8], lfn: &mut LfnAccum) -> Option<FatEntry> {
    if e[0] == DIR_ENTRY_FREE {
        lfn.reset();
        return None;
    }
    if LfnAccum::is_lfn(e) {
        lfn.push(e);
        return None;
    }
    let lfn_ready = lfn.ready(e);
    let hit = if let Some(ent) = parse_dir_entry(e) {
        if ent.name_bytes().eq_ignore_ascii_case(name) || (lfn_ready && lfn.matches(name)) {
            Some(ent)
        } else {
            None
        }
    } else {
        None
    };
    lfn.reset();
    hit
}

/// Find `name` in a directory by 8.3 short name or VFAT long name.
/// `dir_cluster == 0` means the FAT12/16 fixed root.
pub fn find_in_dir<R: VolumeRead>(
    vol: &FatVolume,
    r: &R,
    dir_cluster: u32,
    name: &[u8],
) -> Result<FatEntry, FatError> {
    let mut e = [0u8; DIR_ENTRY_SIZE];
    let mut lfn = LfnAccum::empty();
    if dir_cluster == 0 && vol.kind != FatKind::Fat32 {
        let base = vol.root_start as u64 * vol.bytes_per_sector as u64;
        for i in 0..vol.root_entries as u64 {
            if !r.read_at(base + i * DIR_ENTRY_SIZE as u64, &mut e) {
                return Err(FatError::ShortRead);
            }
            if e[0] == DIR_ENTRY_END {
                break;
            }
            if let Some(ent) = match_dir_slot(&e, name, &mut lfn) {
                return Ok(ent);
            }
        }
        return Err(FatError::NotFound);
    }
    let start = if dir_cluster == 0 {
        vol.root_cluster
    } else {
        dir_cluster
    };
    let per_cluster = (vol.cluster_bytes() / DIR_ENTRY_SIZE as u32) as u64;
    let mut cluster = start;
    let mut hops = 0u32;
    loop {
        if !vol.cluster_is_valid(cluster) {
            return Err(FatError::BadChain);
        }
        let base = vol.cluster_offset(cluster);
        for i in 0..per_cluster {
            if !r.read_at(base + i * DIR_ENTRY_SIZE as u64, &mut e) {
                return Err(FatError::ShortRead);
            }
            if e[0] == DIR_ENTRY_END {
                return Err(FatError::NotFound);
            }
            if let Some(ent) = match_dir_slot(&e, name, &mut lfn) {
                return Ok(ent);
            }
        }
        cluster = next_cluster(vol, r, cluster)?;
        if vol.is_end_of_chain(cluster) {
            return Err(FatError::NotFound);
        }
        hops += 1;
        if hops > MAX_CHAIN_HOPS {
            return Err(FatError::BadChain);
        }
    }
}

/// Short names in one directory. `more` is set when `max` stopped the walk
/// before the end marker. `dir_cluster == 0` is the FAT12/16 fixed root.
pub fn visit_dir<R: VolumeRead>(
    vol: &FatVolume,
    r: &R,
    dir_cluster: u32,
    max: usize,
    mut visit: impl FnMut(&FatEntry),
) -> (usize, bool) {
    let mut seen = 0usize;
    let mut e = [0u8; DIR_ENTRY_SIZE];
    let mut one = |entry: &[u8], seen: &mut usize| -> bool {
        if *seen >= max {
            return false;
        }
        if let Some(ent) = parse_dir_entry(entry) {
            visit(&ent);
            *seen += 1;
        }
        true
    };
    if dir_cluster == 0 && vol.kind != FatKind::Fat32 {
        let base = vol.root_start as u64 * vol.bytes_per_sector as u64;
        for i in 0..vol.root_entries as u64 {
            if !r.read_at(base + i * DIR_ENTRY_SIZE as u64, &mut e) || e[0] == DIR_ENTRY_END {
                return (seen, false);
            }
            if !one(&e, &mut seen) {
                return (seen, true);
            }
        }
        return (seen, false);
    }
    let start = if dir_cluster == 0 {
        vol.root_cluster
    } else {
        dir_cluster
    };
    let per_cluster = (vol.cluster_bytes() / DIR_ENTRY_SIZE as u32) as u64;
    let mut cluster = start;
    let mut hops = 0u32;
    loop {
        if !vol.cluster_is_valid(cluster) || per_cluster == 0 {
            return (seen, false);
        }
        let base = vol.cluster_offset(cluster);
        for i in 0..per_cluster {
            if !r.read_at(base + i * DIR_ENTRY_SIZE as u64, &mut e) || e[0] == DIR_ENTRY_END {
                return (seen, false);
            }
            if !one(&e, &mut seen) {
                return (seen, true);
            }
        }
        cluster = match next_cluster(vol, r, cluster) {
            Ok(c) => c,
            Err(_) => return (seen, false),
        };
        if vol.is_end_of_chain(cluster) {
            return (seen, false);
        }
        hops += 1;
        if hops > MAX_CHAIN_HOPS {
            return (seen, false);
        }
    }
}

/// Resolve a `\`-separated path (e.g. `\EFI\BOOT\BOOTX64.EFI`) from the root.
/// Leading/duplicate separators are ignored; `/` is accepted too.
pub fn resolve_path<R: VolumeRead>(
    vol: &FatVolume,
    r: &R,
    path: &[u8],
) -> Result<FatEntry, FatError> {
    resolve_in(vol, r, 0, path)
}

/// Like [`resolve_path`], but the first component is looked up in `start_dir`.
/// `0` is the volume root. A relative `File.Open` passes the directory
/// handle's cluster so `grubx64.efi` is not searched from the root.
pub fn resolve_in<R: VolumeRead>(
    vol: &FatVolume,
    r: &R,
    start_dir: u32,
    path: &[u8],
) -> Result<FatEntry, FatError> {
    let mut dir_cluster = start_dir;
    let mut last: Option<FatEntry> = None;
    let mut comps = 0usize;
    let mut i = 0usize;
    while i < path.len() {
        while i < path.len() && (path[i] == b'\\' || path[i] == b'/') {
            i += 1;
        }
        let start = i;
        while i < path.len() && path[i] != b'\\' && path[i] != b'/' {
            i += 1;
        }
        if i == start {
            continue;
        }
        comps += 1;
        if comps > MAX_PATH_COMPONENTS {
            return Err(FatError::PathTooLong);
        }
        // A previous component must have been a directory.
        if let Some(prev) = last {
            if !prev.is_dir() {
                return Err(FatError::NotADirectory);
            }
            dir_cluster = prev.first_cluster;
        }
        let ent = find_in_dir(vol, r, dir_cluster, &path[start..i])?;
        last = Some(ent);
    }
    last.ok_or(FatError::NotFound)
}

/// `\EFI\BOOT\grub.cfg` on the ESP.
pub const GRUB_CFG_PATH_BOOT: &[u8] = b"\\EFI\\BOOT\\grub.cfg";
/// `\EFI\alpine\grub.cfg` on the ESP.
pub const GRUB_CFG_PATH_ALPINE: &[u8] = b"\\EFI\\alpine\\grub.cfg";
/// `\EFI\ubuntu\grub.cfg` on an installed Ubuntu ESP.
pub const GRUB_CFG_PATH_UBUNTU: &[u8] = b"\\EFI\\ubuntu\\grub.cfg";

/// Menu file from a directory walk. `\EFI\BOOT\grub.cfg` wins when it is a file.
/// A directory is not the menu. `None` means neither file is present.
pub fn pick_grub_cfg(
    boot: Option<&FatEntry>,
    alpine: Option<&FatEntry>,
) -> Option<(&'static [u8], u32)> {
    if let Some(e) = boot {
        if !e.is_dir() {
            return Some((GRUB_CFG_PATH_BOOT, e.size));
        }
    }
    if let Some(e) = alpine {
        if !e.is_dir() {
            return Some((GRUB_CFG_PATH_ALPINE, e.size));
        }
    }
    None
}

/// Installed Ubuntu shim. Its `LoadImage` of `grubx64.efi` is a buffer load.
pub const DISK_BOOT_UBUNTU_SHIM: &[u8] = b"\\EFI\\ubuntu\\shimx64.efi";
/// Installed Ubuntu GRUB. Staged directly so LoadedImage `FilePath` is this
/// file. Shim's buffer `LoadImage` clears that path (`9abd4870` reached `grub>`).
pub const DISK_BOOT_UBUNTU_GRUB: &[u8] = b"\\EFI\\ubuntu\\grubx64.efi";
/// Removable loader. Alpine GRUB lives here. Ubuntu also copies shim here,
/// and that copy opens `grubx64.efi` beside itself.
pub const DISK_BOOT_REMOVABLE: &[u8] = b"\\EFI\\BOOT\\BOOTX64.EFI";
/// Alpine's second ESP path.
pub const DISK_BOOT_ALPINE_GRUB: &[u8] = b"\\EFI\\alpine\\grubx64.efi";
/// Installed Debian GRUB.
pub const DISK_BOOT_DEBIAN_GRUB: &[u8] = b"\\EFI\\debian\\grubx64.efi";
/// Installed Debian shim.
pub const DISK_BOOT_DEBIAN_SHIM: &[u8] = b"\\EFI\\debian\\shimx64.efi";
/// Installed Red Hat GRUB.
pub const DISK_BOOT_REDHAT_GRUB: &[u8] = b"\\EFI\\redhat\\grubx64.efi";
/// Installed Red Hat shim.
pub const DISK_BOOT_REDHAT_SHIM: &[u8] = b"\\EFI\\redhat\\shimx64.efi";
/// Installed Rocky Linux GRUB.
pub const DISK_BOOT_ROCKY_GRUB: &[u8] = b"\\EFI\\rocky\\grubx64.efi";
/// Installed Rocky Linux shim.
pub const DISK_BOOT_ROCKY_SHIM: &[u8] = b"\\EFI\\rocky\\shimx64.efi";
/// Installed AlmaLinux GRUB.
pub const DISK_BOOT_ALMA_GRUB: &[u8] = b"\\EFI\\almalinux\\grubx64.efi";
/// Installed AlmaLinux shim.
pub const DISK_BOOT_ALMA_SHIM: &[u8] = b"\\EFI\\almalinux\\shimx64.efi";
/// Installed CentOS GRUB.
pub const DISK_BOOT_CENTOS_GRUB: &[u8] = b"\\EFI\\centos\\grubx64.efi";
/// Installed CentOS shim.
pub const DISK_BOOT_CENTOS_SHIM: &[u8] = b"\\EFI\\centos\\shimx64.efi";
/// Installed Fedora GRUB.
pub const DISK_BOOT_FEDORA_GRUB: &[u8] = b"\\EFI\\fedora\\grubx64.efi";
/// Installed Fedora shim.
pub const DISK_BOOT_FEDORA_SHIM: &[u8] = b"\\EFI\\fedora\\shimx64.efi";
/// Installed openSUSE GRUB (`grubx64.efi`).
pub const DISK_BOOT_OPENSUSE_GRUBX64: &[u8] = b"\\EFI\\opensuse\\grubx64.efi";
/// Installed openSUSE GRUB (`grub.efi`).
pub const DISK_BOOT_OPENSUSE_GRUB: &[u8] = b"\\EFI\\opensuse\\grub.efi";
/// Installed openSUSE shim.
pub const DISK_BOOT_OPENSUSE_SHIM: &[u8] = b"\\EFI\\opensuse\\shim.efi";
/// Installed SLES GRUB (`grubx64.efi`).
pub const DISK_BOOT_SLES_GRUBX64: &[u8] = b"\\EFI\\sles\\grubx64.efi";
/// Installed SLES GRUB (`grub.efi`).
pub const DISK_BOOT_SLES_GRUB: &[u8] = b"\\EFI\\sles\\grub.efi";
/// Installed SLES shim.
pub const DISK_BOOT_SLES_SHIM: &[u8] = b"\\EFI\\sles\\shim.efi";
/// Installed Windows Boot Manager. Checked only on the Windows disk path.
pub const DISK_BOOT_WIN_BOOTMGFW: &[u8] = b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi";

/// One disk-ESP loader. `publish_file_path` stores `path` as
/// `LoadedImage.FilePath` so a relative `grubx64.efi` open stays in that directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskBootCandidate {
    pub path: &'static [u8],
    pub publish_file_path: bool,
}

/// Ubuntu GRUB is ahead of the shim. `9abd4870` staged the shim, opened
/// `grubx64.efi`, and stopped at `grub>` because the buffer `LoadImage`
/// did not keep a file path. Alpine disks have neither ubuntu path, so
/// they still stage `BOOTX64.EFI` with no FilePath node.
pub const DISK_BOOT_CANDIDATES: &[DiskBootCandidate] = &[
    DiskBootCandidate {
        path: DISK_BOOT_UBUNTU_GRUB,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_UBUNTU_SHIM,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_DEBIAN_GRUB,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_DEBIAN_SHIM,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_REDHAT_GRUB,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_REDHAT_SHIM,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_ROCKY_GRUB,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_ROCKY_SHIM,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_ALMA_GRUB,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_ALMA_SHIM,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_CENTOS_GRUB,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_CENTOS_SHIM,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_FEDORA_GRUB,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_FEDORA_SHIM,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_OPENSUSE_GRUBX64,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_OPENSUSE_GRUB,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_OPENSUSE_SHIM,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_SLES_GRUBX64,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_SLES_GRUB,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_SLES_SHIM,
        publish_file_path: true,
    },
    DiskBootCandidate {
        path: DISK_BOOT_REMOVABLE,
        publish_file_path: false,
    },
    DiskBootCandidate {
        path: DISK_BOOT_ALPINE_GRUB,
        publish_file_path: false,
    },
];

/// First present file wins. `present` is true only for a non-directory file.
pub fn pick_disk_bootloader(
    mut present: impl FnMut(&[u8]) -> bool,
) -> Option<&'static DiskBootCandidate> {
    DISK_BOOT_CANDIDATES.iter().find(|c| present(c.path))
}

/// `<dir>\grub.cfg` beside `loader`. `\EFI\rocky\shimx64.efi` yields
/// `\EFI\rocky\grub.cfg`. `None` when `loader` has no directory or `out`
/// is too small.
pub fn sibling_grub_cfg_path(loader: &[u8], out: &mut [u8]) -> Option<usize> {
    let slash = loader.iter().rposition(|&c| c == b'\\' || c == b'/')?;
    let dir = &loader[..slash];
    if dir.is_empty() {
        return None;
    }
    let name = b"grub.cfg";
    let need = dir.len().checked_add(1)?.checked_add(name.len())?;
    if need > out.len() {
        return None;
    }
    for (i, &c) in dir.iter().enumerate() {
        out[i] = if c == b'/' { b'\\' } else { c };
    }
    out[dir.len()] = b'\\';
    out[dir.len() + 1..need].copy_from_slice(name);
    Some(need)
}

/// Menu file beside the staged loader. An Ubuntu loader looks in
/// `\EFI\ubuntu\` first. Alpine still prefers `\EFI\BOOT\grub.cfg`.
pub fn pick_grub_cfg_for_loader(
    loader: &[u8],
    ubuntu: Option<&FatEntry>,
    boot: Option<&FatEntry>,
    alpine: Option<&FatEntry>,
) -> Option<(&'static [u8], u32)> {
    if loader.starts_with(b"\\EFI\\ubuntu\\") || loader.starts_with(b"\\efi\\ubuntu\\") {
        if let Some(e) = ubuntu {
            if !e.is_dir() {
                return Some((GRUB_CFG_PATH_UBUNTU, e.size));
            }
        }
    }
    pick_grub_cfg(boot, alpine)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemVol(Vec<u8>);

    impl VolumeRead for MemVol {
        fn read_at(&self, off: u64, buf: &mut [u8]) -> bool {
            let o = off as usize;
            if o.saturating_add(buf.len()) > self.0.len() {
                return false;
            }
            buf.copy_from_slice(&self.0[o..o + buf.len()]);
            true
        }
    }

    fn fat32_vol() -> FatVolume {
        FatVolume {
            kind: FatKind::Fat32,
            bytes_per_sector: 512,
            sectors_per_cluster: 1,
            reserved_sectors: 1,
            num_fats: 1,
            root_entries: 0,
            total_sectors: 16,
            fat_sectors: 1,
            fat_start: 1,
            root_start: 2,
            root_sectors: 0,
            data_start: 2,
            cluster_count: 14,
            root_cluster: 2,
        }
    }

    fn fat12_vol() -> FatVolume {
        FatVolume {
            kind: FatKind::Fat12,
            bytes_per_sector: 512,
            sectors_per_cluster: 1,
            reserved_sectors: 1,
            num_fats: 1,
            root_entries: 16,
            total_sectors: 16,
            fat_sectors: 1,
            fat_start: 1,
            root_start: 2,
            root_sectors: 1,
            data_start: 3,
            cluster_count: 13,
            root_cluster: 0,
        }
    }

    fn put_fat32_eoc(img: &mut [u8], cluster: u32) {
        let off = 512 + cluster as usize * 4;
        img[off..off + 4].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
    }

    fn cluster_off(vol: &FatVolume, cluster: u32) -> usize {
        vol.cluster_offset(cluster) as usize
    }

    fn put_sfn(dst: &mut [u8], name11: &[u8; 11], attr: u8, cluster: u32) {
        dst[..11].copy_from_slice(name11);
        dst[11] = attr;
        dst[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
        dst[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
    }

    fn put_lfn(dst: &mut [u8], ord: u8, checksum: u8, text: &[u8], start: usize) {
        dst.fill(0xFF);
        dst[0] = ord;
        dst[11] = ATTR_LONG_NAME;
        dst[12] = 0;
        dst[13] = checksum;
        dst[26] = 0;
        dst[27] = 0;
        let mut chars = [0xFFFFu16; 13];
        let remain = text.len().saturating_sub(start);
        let n = remain.min(13);
        let mut i = 0usize;
        while i < n {
            chars[i] = u16::from(text[start + i]);
            i += 1;
        }
        if n < 13 {
            chars[n] = 0;
        }
        let offs = [1usize, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
        i = 0;
        while i < 13 {
            dst[offs[i]..offs[i] + 2].copy_from_slice(&chars[i].to_le_bytes());
            i += 1;
        }
    }

    fn windows_fat32() -> (FatVolume, MemVol) {
        let vol = fat32_vol();
        let mut img = vec![0u8; 16 * 512];
        for cl in 2..=6 {
            put_fat32_eoc(&mut img, cl);
        }
        let root = cluster_off(&vol, 2);
        put_sfn(&mut img[root..root + 32], b"EFI        ", ATTR_DIRECTORY, 3);
        let efi = cluster_off(&vol, 3);
        let sum = lfn_checksum(b"MICROS~1   ");
        put_lfn(&mut img[efi..efi + 32], 0x41, sum, b"Microsoft", 0);
        put_sfn(&mut img[efi + 32..efi + 64], b"MICROS~1   ", ATTR_DIRECTORY, 4);
        let ms = cluster_off(&vol, 4);
        put_sfn(&mut img[ms..ms + 32], b"BOOT       ", ATTR_DIRECTORY, 5);
        let boot = cluster_off(&vol, 5);
        put_sfn(&mut img[boot..boot + 32], b"BOOTMGFWEFI", ATTR_ARCHIVE, 6);
        (vol, MemVol(img))
    }

    #[test]
    fn fat32_lfn_resolves_microsoft_bootmgfw() {
        let (vol, img) = windows_fat32();
        let sum = lfn_checksum(b"MICROS~1   ");
        assert_eq!(img.0[cluster_off(&vol, 3) + 13], sum);
        let ent = resolve_path(&vol, &img, b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi").unwrap();
        assert_eq!(ent.name_bytes(), b"BOOTMGFW.EFI");
        let lower = resolve_path(&vol, &img, b"\\efi\\microsoft\\boot\\bootmgfw.efi").unwrap();
        assert_eq!(lower.first_cluster, ent.first_cluster);
        let sfn = resolve_path(&vol, &img, b"\\EFI\\MICROS~1\\Boot\\bootmgfw.efi").unwrap();
        assert_eq!(sfn.first_cluster, ent.first_cluster);
        assert!(parse_dir_entry(&img.0[cluster_off(&vol, 3)..cluster_off(&vol, 3) + 32]).is_none());
    }

    #[test]
    fn fat32_multislot_and_exact_13_lfn() {
        let vol = fat32_vol();
        let mut img = vec![0u8; 16 * 512];
        put_fat32_eoc(&mut img, 2);
        let root = cluster_off(&vol, 2);
        let long = b"LongBootloaderName.efi";
        assert_eq!(long.len(), 22);
        let sfn_long = b"LONGBO~1EFI";
        let sum_long = lfn_checksum(sfn_long);
        put_lfn(&mut img[root..root + 32], 0x42, sum_long, long, 13);
        put_lfn(&mut img[root + 32..root + 64], 0x01, sum_long, long, 0);
        put_sfn(&mut img[root + 64..root + 96], sfn_long, ATTR_ARCHIVE, 3);
        let exact = b"ABCDEFGHIJKLM";
        assert_eq!(exact.len(), 13);
        let sfn_exact = b"ABCDEF~1   ";
        let sum_exact = lfn_checksum(sfn_exact);
        put_lfn(&mut img[root + 96..root + 128], 0x41, sum_exact, exact, 0);
        put_sfn(&mut img[root + 128..root + 160], sfn_exact, ATTR_ARCHIVE, 4);
        let mem = MemVol(img);
        assert_eq!(
            find_in_dir(&vol, &mem, 0, b"LongBootloaderName.efi")
                .unwrap()
                .name_bytes(),
            b"LONGBO~1.EFI"
        );
        assert_eq!(
            find_in_dir(&vol, &mem, 0, b"longbootloadername.efi")
                .unwrap()
                .name_bytes(),
            b"LONGBO~1.EFI"
        );
        assert_eq!(
            find_in_dir(&vol, &mem, 0, b"ABCDEFGHIJKLM").unwrap().name_bytes(),
            b"ABCDEF~1"
        );
    }

    #[test]
    fn fat32_lfn_negative_checksum_order_and_reset() {
        let vol = fat32_vol();
        let mut img = vec![0u8; 16 * 512];
        put_fat32_eoc(&mut img, 2);
        let root = cluster_off(&vol, 2);
        let sum = lfn_checksum(b"MICROS~1   ");

        // Corrupted checksum: LFN must not match; 8.3 still does.
        put_lfn(&mut img[root..root + 32], 0x41, sum ^ 0xFF, b"Microsoft", 0);
        put_sfn(&mut img[root + 32..root + 64], b"MICROS~1   ", ATTR_DIRECTORY, 3);
        let mem = MemVol(img.clone());
        assert_eq!(find_in_dir(&vol, &mem, 0, b"Microsoft"), Err(FatError::NotFound));
        assert!(find_in_dir(&vol, &mem, 0, b"MICROS~1").is_ok());

        // Out-of-order / missing sequence.
        img[root..root + 160].fill(0);
        let long = b"LongBootloaderName.efi";
        let sfn_long = b"LONGBO~1EFI";
        let sum_long = lfn_checksum(sfn_long);
        put_lfn(&mut img[root..root + 32], 0x42, sum_long, long, 13);
        put_lfn(&mut img[root + 32..root + 64], 0x02, sum_long, long, 0);
        put_sfn(&mut img[root + 64..root + 96], sfn_long, ATTR_ARCHIVE, 3);
        let mem = MemVol(img.clone());
        assert_eq!(
            find_in_dir(&vol, &mem, 0, b"LongBootloaderName.efi"),
            Err(FatError::NotFound)
        );

        img[root..root + 160].fill(0);
        put_lfn(&mut img[root..root + 32], 0x42, sum_long, long, 13);
        put_sfn(&mut img[root + 32..root + 64], sfn_long, ATTR_ARCHIVE, 3);
        let mem = MemVol(img.clone());
        assert_eq!(
            find_in_dir(&vol, &mem, 0, b"LongBootloaderName.efi"),
            Err(FatError::NotFound)
        );

        // Deleted slot between LFN and SFN resets the accumulator.
        img[root..root + 160].fill(0);
        put_lfn(&mut img[root..root + 32], 0x41, sum, b"Microsoft", 0);
        img[root + 32] = DIR_ENTRY_FREE;
        put_sfn(&mut img[root + 64..root + 96], b"MICROS~1   ", ATTR_DIRECTORY, 3);
        let mem = MemVol(img.clone());
        assert_eq!(find_in_dir(&vol, &mem, 0, b"Microsoft"), Err(FatError::NotFound));
        assert!(find_in_dir(&vol, &mem, 0, b"MICROS~1").is_ok());

        // Intermediate SFN consumes the LFN so it cannot bleed forward.
        img[root..root + 160].fill(0);
        put_lfn(&mut img[root..root + 32], 0x41, sum, b"Microsoft", 0);
        put_sfn(&mut img[root + 32..root + 64], b"OTHER      ", ATTR_ARCHIVE, 4);
        put_sfn(&mut img[root + 64..root + 96], b"MICROS~1   ", ATTR_DIRECTORY, 3);
        let mem = MemVol(img);
        assert_eq!(find_in_dir(&vol, &mem, 0, b"Microsoft"), Err(FatError::NotFound));
        assert!(find_in_dir(&vol, &mem, 0, b"OTHER").is_ok());
        assert!(find_in_dir(&vol, &mem, 0, b"MICROS~1").is_ok());
    }

    #[test]
    fn fat12_root_lfn_matches_long_name() {
        let vol = fat12_vol();
        let mut img = vec![0u8; 16 * 512];
        let root = vol.root_start as usize * 512;
        let sum = lfn_checksum(b"MICROS~1   ");
        put_lfn(&mut img[root..root + 32], 0x41, sum, b"Microsoft", 0);
        put_sfn(&mut img[root + 32..root + 64], b"MICROS~1   ", ATTR_DIRECTORY, 3);
        let mem = MemVol(img);
        assert!(find_in_dir(&vol, &mem, 0, b"Microsoft").unwrap().is_dir());
        assert!(find_in_dir(&vol, &mem, 0, b"MICROS~1").unwrap().is_dir());
    }

    #[test]
    fn b14_disk_boot_candidates_and_sibling_grub_cfg() {
        let present = |names: &[&[u8]]| pick_disk_bootloader(|p| names.iter().any(|n| *n == p));
        let ubuntu = present(&[
            DISK_BOOT_UBUNTU_GRUB,
            DISK_BOOT_DEBIAN_GRUB,
            DISK_BOOT_REMOVABLE,
        ])
        .expect("ubuntu");
        assert_eq!(ubuntu.path, DISK_BOOT_UBUNTU_GRUB);
        let debian = present(&[DISK_BOOT_DEBIAN_SHIM, DISK_BOOT_REMOVABLE]).expect("debian");
        assert_eq!(debian.path, DISK_BOOT_DEBIAN_SHIM);
        assert!(debian.publish_file_path);
        let rocky = present(&[DISK_BOOT_ROCKY_GRUB]).expect("rocky");
        assert_eq!(rocky.path, DISK_BOOT_ROCKY_GRUB);
        let alma = present(&[DISK_BOOT_ALMA_SHIM]).expect("alma");
        assert_eq!(alma.path, DISK_BOOT_ALMA_SHIM);
        let redhat = present(&[DISK_BOOT_REDHAT_GRUB]).expect("redhat");
        assert_eq!(redhat.path, DISK_BOOT_REDHAT_GRUB);
        let suse = present(&[DISK_BOOT_OPENSUSE_GRUB, DISK_BOOT_OPENSUSE_SHIM]).expect("suse");
        assert_eq!(suse.path, DISK_BOOT_OPENSUSE_GRUB);
        let sles = present(&[DISK_BOOT_SLES_SHIM]).expect("sles");
        assert_eq!(sles.path, DISK_BOOT_SLES_SHIM);
        let alpine = present(&[DISK_BOOT_REMOVABLE, DISK_BOOT_ALPINE_GRUB]).expect("alpine");
        assert_eq!(alpine.path, DISK_BOOT_REMOVABLE);
        assert!(!alpine.publish_file_path);

        let mut out = [0u8; 64];
        let n = sibling_grub_cfg_path(b"\\EFI\\rocky\\shimx64.efi", &mut out).unwrap();
        assert_eq!(&out[..n], b"\\EFI\\rocky\\grub.cfg");
        let n = sibling_grub_cfg_path(b"/EFI/opensuse/shim.efi", &mut out).unwrap();
        assert_eq!(&out[..n], b"\\EFI\\opensuse\\grub.cfg");
        assert!(sibling_grub_cfg_path(b"grubx64.efi", &mut out).is_none());
        assert!(sibling_grub_cfg_path(b"\\EFI\\debian\\grubx64.efi", &mut [0u8; 4]).is_none());
    }
}
