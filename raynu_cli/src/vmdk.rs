//! VMDK monolithicSparse (KDMV) and hosted descriptor + flat extent.

use crate::error::{Error, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MAGIC: u32 = 0x564d_444b; // 'KDMV' little-endian
const GRAIN: u64 = 128; // sectors
pub const GRAIN_BYTES: u64 = GRAIN * 512;
const GT_ENTRIES: u32 = 512;

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}
fn le64(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}
fn put_le32(b: &mut [u8], v: u32) {
    b[..4].copy_from_slice(&v.to_le_bytes());
}
fn put_le64(b: &mut [u8], v: u64) {
    b[..8].copy_from_slice(&v.to_le_bytes());
}

pub fn is_sparse(head: &[u8]) -> bool {
    head.len() >= 4 && le32(head) == MAGIC
}

pub fn is_descriptor(head: &[u8]) -> bool {
    let text = std::str::from_utf8(head).unwrap_or("");
    text.contains("# Disk DescriptorFile")
}

fn read_exact_at(f: &mut File, off: u64, buf: &mut [u8]) -> Result<()> {
    f.seek(SeekFrom::Start(off))
        .map_err(|e| Error::general(e.to_string()))?;
    f.read_exact(buf)
        .map_err(|e| Error::general(format!("vmdk read: {e}")))
}

struct Sparse {
    capacity: u64,
    grain: u64,
    flags: u32,
    rgd_off: u64,
    gd_off: u64,
    overhead: u64,
    num_gtes: u32,
}

fn parse_sparse(hdr: &[u8]) -> Result<Sparse> {
    if hdr.len() < 512 || !is_sparse(hdr) {
        return Err(Error::general("not a sparse VMDK"));
    }
    let version = le32(&hdr[4..]);
    if version != 1 && version != 2 && version != 3 {
        return Err(Error::general(format!("unsupported VMDK version {version}")));
    }
    let flags = le32(&hdr[8..]);
    if flags & (1 << 16) != 0 {
        return Err(Error::general("compressed VMDK grains are not supported"));
    }
    let capacity = le64(&hdr[12..]);
    let grain = le64(&hdr[20..]);
    let num_gtes = le32(&hdr[44..]);
    if capacity == 0 || grain == 0 || num_gtes == 0 {
        return Err(Error::general("VMDK capacity, grain, and numGTEsPerGT must be nonzero"));
    }
    if capacity.checked_mul(512).is_none() || grain.checked_mul(512).is_none() {
        return Err(Error::general("VMDK size overflow"));
    }
    let gd_off = le64(&hdr[56..]);
    if gd_off == u64::MAX {
        return Err(Error::general(
            "footer-based streamOptimized VMDK is not supported",
        ));
    }
    Ok(Sparse {
        capacity,
        grain,
        flags,
        rgd_off: le64(&hdr[48..]),
        gd_off,
        overhead: le64(&hdr[64..]),
        num_gtes,
    })
}

fn descriptor_extent(text: &str, base: &Path) -> Result<(PathBuf, bool, u64)> {
    let mut found: Option<(PathBuf, bool, u64)> = None;
    for line in text.lines() {
        let line = line.trim();
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("parentfilenamehint") {
            return Err(Error::general("delta/snapshot VMDK is not supported"));
        }
        if let Some(rest) = lower.strip_prefix("parentcid=") {
            if rest.trim() != "ffffffff" {
                return Err(Error::general("delta/snapshot VMDK is not supported"));
            }
        }
        if let Some(rest) = line.strip_prefix("RW ") {
            if found.is_some() {
                return Err(Error::general("multi-extent VMDK is not supported"));
            }
            let mut parts = rest.split_whitespace();
            let sectors: u64 = parts
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| Error::general("VMDK descriptor extent size missing"))?;
            let kind = parts.next().unwrap_or("");
            let name = parts.next().unwrap_or("").trim_matches('"');
            let path = if name.is_empty() {
                base.to_path_buf()
            } else {
                base.parent().unwrap_or(Path::new(".")).join(name)
            };
            let sparse = kind.eq_ignore_ascii_case("SPARSE");
            let flat = kind.eq_ignore_ascii_case("FLAT") || kind.eq_ignore_ascii_case("VMFS");
            if !sparse && !flat {
                return Err(Error::general(format!("unsupported VMDK extent type {kind}")));
            }
            let size = sectors
                .checked_mul(512)
                .ok_or_else(|| Error::general("VMDK extent size overflow"))?;
            found = Some((path, sparse, size));
        }
    }
    found.ok_or_else(|| Error::general("VMDK descriptor has no RW extent"))
}

enum Extent {
    Sparse(SparseReader),
    Flat { file: File, size: u64 },
}

/// Open VMDK reader. Header and grain directory stay in RAM.
pub struct Reader {
    extent: Extent,
}

struct SparseReader {
    file: File,
    grain_bytes: u64,
    size: u64,
    gd: Vec<u8>,
    num_gtes: u32,
    gt_sector: u32,
    gt: Vec<u8>,
}

impl Reader {
    pub fn open(path: &Path) -> Result<Self> {
        let mut file =
            File::open(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
        let mut head = [0u8; 512];
        let n = file.read(&mut head).map_err(|e| Error::general(e.to_string()))?;
        if n >= 4 && is_sparse(&head) {
            let s = parse_sparse(&head)?;
            let size = s
                .capacity
                .checked_mul(512)
                .ok_or_else(|| Error::general("VMDK size overflow"))?;
            let grain_bytes = s
                .grain
                .checked_mul(512)
                .ok_or_else(|| Error::general("VMDK grain overflow"))?;
            let nb_grains = size.div_ceil(grain_bytes);
            let gd_entries = nb_grains.div_ceil(u64::from(s.num_gtes));
            if gd_entries == 0 || gd_entries > 1_048_576 {
                return Err(Error::general("VMDK grain directory is out of range"));
            }
            let gd_bytes = gd_entries
                .checked_mul(4)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| Error::general("VMDK grain directory is out of range"))?;
            let gd_file_off = s
                .gd_off
                .checked_mul(512)
                .ok_or_else(|| Error::general("VMDK grain directory offset overflow"))?;
            let mut gd = vec![0u8; gd_bytes];
            if !gd.is_empty() {
                read_exact_at(&mut file, gd_file_off, &mut gd)?;
            }
            let _ = (s.flags, s.rgd_off, s.overhead);
            return Ok(Self {
                extent: Extent::Sparse(SparseReader {
                    file,
                    grain_bytes,
                    size,
                    gd,
                    num_gtes: s.num_gtes,
                    gt_sector: 0,
                    gt: Vec::new(),
                }),
            });
        }
        drop(file);
        let text = std::fs::read(path).map_err(|e| Error::general(e.to_string()))?;
        if is_descriptor(&text) {
            let text = String::from_utf8_lossy(&text);
            let (extent, sparse, size) = descriptor_extent(&text, path)?;
            if sparse {
                return Self::open(&extent);
            }
            let meta = std::fs::metadata(&extent).map_err(|e| Error::general(e.to_string()))?;
            if meta.len() < size || meta.len() % 512 != 0 {
                return Err(Error::general("VMDK flat extent is short or unaligned"));
            }
            let file = File::open(&extent).map_err(|e| Error::general(e.to_string()))?;
            return Ok(Self {
                extent: Extent::Flat { file, size },
            });
        }
        Err(Error::general("not a VMDK image"))
    }

    pub fn size(&self) -> u64 {
        match &self.extent {
            Extent::Sparse(s) => s.size,
            Extent::Flat { size, .. } => *size,
        }
    }

    pub fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()> {
        match &mut self.extent {
            Extent::Flat { file, size } => {
                if off + buf.len() as u64 > *size {
                    return Err(Error::general("vmdk read past virtual size"));
                }
                read_exact_at(file, off, buf)
            }
            Extent::Sparse(s) => s.read_at(off, buf),
        }
    }
}

impl SparseReader {
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()> {
        let mut done = 0usize;
        while done < buf.len() {
            let pos = off + done as u64;
            if pos >= self.size {
                return Err(Error::general("vmdk read past virtual size"));
            }
            let grain_idx = pos / self.grain_bytes;
            let in_grain = pos % self.grain_bytes;
            let n = ((self.grain_bytes - in_grain) as usize)
                .min(buf.len() - done)
                .min((self.size - pos) as usize);
            let gd_idx = (grain_idx / u64::from(self.num_gtes)) as usize;
            let gt_idx = grain_idx % u64::from(self.num_gtes);
            if gd_idx * 4 + 4 > self.gd.len() {
                buf[done..done + n].fill(0);
                done += n;
                continue;
            }
            let gt_sector = le32(&self.gd[gd_idx * 4..]);
            if gt_sector == 0 {
                buf[done..done + n].fill(0);
                done += n;
                continue;
            }
            if self.gt_sector != gt_sector {
                let gt_bytes = (u64::from(self.num_gtes) * 4).div_ceil(512) * 512;
                self.gt.resize(gt_bytes as usize, 0);
                read_exact_at(&mut self.file, u64::from(gt_sector) * 512, &mut self.gt)?;
                self.gt_sector = gt_sector;
            }
            let grain_sector = le32(&self.gt[(gt_idx as usize) * 4..]);
            if grain_sector == 0 {
                buf[done..done + n].fill(0);
            } else {
                read_exact_at(
                    &mut self.file,
                    u64::from(grain_sector) * 512 + in_grain,
                    &mut buf[done..done + n],
                )?;
            }
            done += n;
        }
        Ok(())
    }
}

pub fn virtual_size(path: &Path) -> Result<u64> {
    Ok(Reader::open(path)?.size())
}

pub fn read_at(path: &Path, off: u64, buf: &mut [u8]) -> Result<()> {
    Reader::open(path)?.read_at(off, buf)
}

fn align_up(v: u64, a: u64) -> u64 {
    v.div_ceil(a) * a
}

/// Stream a monolithicSparse VMDK. `next` fills one grain and returns true
/// when the grain is all zeros. Only grain sector offsets stay in RAM.
pub fn write_stream(
    path: &Path,
    size: u64,
    mut next: impl FnMut(u64, &mut [u8]) -> Result<bool>,
) -> Result<()> {
    if size == 0 || size % 512 != 0 {
        return Err(Error::general("VMDK virtual size must be a multiple of 512"));
    }
    let capacity = size / 512;
    let nb_grains = size.div_ceil(GRAIN_BYTES);
    let gd_entries = nb_grains.div_ceil(u64::from(GT_ENTRIES));

    let cylinders = (capacity / (255 * 63)).max(1);
    let desc = format!(
        "# Disk DescriptorFile\nversion=1\nCID=fffffffe\nparentCID=ffffffff\ncreateType=\"monolithicSparse\"\n\nRW {capacity} SPARSE \"{}\"\n\nddb.adapterType = \"lsilogic\"\nddb.geometry.cylinders = \"{cylinders}\"\nddb.geometry.sectors = \"63\"\nddb.geometry.heads = \"255\"\nddb.virtualHWVersion = \"4\"\n",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("disk.vmdk")
    );
    let desc_sectors = (desc.len() as u64).div_ceil(512).max(1);
    let desc_off = 1u64;
    let gd_off = desc_off + desc_sectors;
    let gt_sectors = (u64::from(GT_ENTRIES) * 4).div_ceil(512);
    let gd_sectors = (gd_entries * 4).div_ceil(512).max(1);
    let gt_base = gd_off
        .checked_add(gd_sectors)
        .ok_or_else(|| Error::general("VMDK metadata overflow"))?;
    let meta_end = gt_base
        .checked_add(
            gd_entries
                .checked_mul(gt_sectors)
                .ok_or_else(|| Error::general("VMDK metadata overflow"))?,
        )
        .ok_or_else(|| Error::general("VMDK metadata overflow"))?;
    let data_sector = align_up(meta_end, GRAIN);

    let mut file = File::create(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
    file.write_all(&[0u8; 512])
        .map_err(|e| Error::general(e.to_string()))?;
    let mut desc_buf = vec![0u8; (desc_sectors * 512) as usize];
    desc_buf[..desc.len()].copy_from_slice(desc.as_bytes());
    file.write_all(&desc_buf)
        .map_err(|e| Error::general(e.to_string()))?;
    let reserved = data_sector
        .checked_sub(gd_off)
        .and_then(|n| n.checked_mul(512))
        .ok_or_else(|| Error::general("VMDK metadata overflow"))?;
    file.write_all(&vec![0u8; reserved as usize])
        .map_err(|e| Error::general(e.to_string()))?;

    let mut gts = vec![0u8; (gd_entries * gt_sectors * 512) as usize];
    let mut gd = vec![0u8; (gd_sectors * 512) as usize];
    for gd_idx in 0..gd_entries {
        let gt_sector = gt_base + gd_idx * gt_sectors;
        if gt_sector > u64::from(u32::MAX) {
            return Err(Error::general("VMDK grain table sector exceeds u32"));
        }
        gd[(gd_idx as usize) * 4..(gd_idx as usize) * 4 + 4]
            .copy_from_slice(&(gt_sector as u32).to_le_bytes());
    }

    let mut grain = vec![0u8; GRAIN_BYTES as usize];
    let mut sector = data_sector;
    for i in 0..nb_grains {
        let off = i * GRAIN_BYTES;
        let n = (size - off).min(GRAIN_BYTES) as usize;
        grain[..n].fill(0);
        let zero = next(off, &mut grain[..n])?;
        if n < GRAIN_BYTES as usize {
            grain[n..].fill(0);
        }
        if zero || grain.iter().all(|&b| b == 0) {
            continue;
        }
        if sector > u64::from(u32::MAX) {
            return Err(Error::general("VMDK grain sector exceeds u32"));
        }
        file.seek(SeekFrom::Start(sector * 512))
            .map_err(|e| Error::general(e.to_string()))?;
        file.write_all(&grain)
            .map_err(|e| Error::general(e.to_string()))?;
        let gd_idx = (i / u64::from(GT_ENTRIES)) as usize;
        let gte = (i % u64::from(GT_ENTRIES)) as usize;
        let gt_off = gd_idx * (gt_sectors as usize) * 512 + gte * 4;
        gts[gt_off..gt_off + 4].copy_from_slice(&(sector as u32).to_le_bytes());
        sector += GRAIN;
    }

    file.seek(SeekFrom::Start(gd_off * 512))
        .map_err(|e| Error::general(e.to_string()))?;
    file.write_all(&gd).map_err(|e| Error::general(e.to_string()))?;
    file.seek(SeekFrom::Start(gt_base * 512))
        .map_err(|e| Error::general(e.to_string()))?;
    file.write_all(&gts).map_err(|e| Error::general(e.to_string()))?;

    let mut hdr = [0u8; 512];
    put_le32(&mut hdr[0..], MAGIC);
    put_le32(&mut hdr[4..], 1);
    put_le32(&mut hdr[8..], 1); // NL_DETECT, no redundant grain table
    put_le64(&mut hdr[12..], capacity);
    put_le64(&mut hdr[20..], GRAIN);
    put_le64(&mut hdr[28..], desc_off);
    put_le64(&mut hdr[36..], desc_sectors);
    put_le32(&mut hdr[44..], GT_ENTRIES);
    put_le64(&mut hdr[48..], 0); // rgd unused
    put_le64(&mut hdr[56..], gd_off);
    put_le64(&mut hdr[64..], data_sector);
    hdr[73] = b'\n';
    hdr[74] = b' ';
    hdr[75] = b'\r';
    hdr[76] = b'\n';
    file.seek(SeekFrom::Start(0))
        .map_err(|e| Error::general(e.to_string()))?;
    file.write_all(&hdr).map_err(|e| Error::general(e.to_string()))?;
    file.flush().map_err(|e| Error::general(e.to_string()))?;
    Ok(())
}

pub fn write_from_reader(
    path: &Path,
    size: u64,
    mut read_grain: impl FnMut(u64, &mut [u8]) -> Result<()>,
) -> Result<()> {
    write_stream(path, size, |off, buf| {
        read_grain(off, buf)?;
        Ok(buf.iter().all(|&b| b == 0))
    })
}

/// Header fields used by unit tests.
pub fn inspect_header(path: &Path) -> Result<(u32, u64, u64, u32)> {
    let mut f = File::open(path).map_err(|e| Error::general(e.to_string()))?;
    let mut hdr = [0u8; 512];
    f.read_exact(&mut hdr)
        .map_err(|e| Error::general(e.to_string()))?;
    let s = parse_sparse(&hdr)?;
    Ok((s.flags, s.rgd_off, s.overhead, s.num_gtes))
}

/// Grain-directory layout used by unit tests: `(gd_off, overhead, gd_entries, zero_gdes)`.
pub fn inspect_layout(path: &Path) -> Result<(u64, u64, u64, usize)> {
    let mut f = File::open(path).map_err(|e| Error::general(e.to_string()))?;
    let mut hdr = [0u8; 512];
    f.read_exact(&mut hdr)
        .map_err(|e| Error::general(e.to_string()))?;
    let s = parse_sparse(&hdr)?;
    let size = s.capacity.checked_mul(512).unwrap_or(0);
    let grain_bytes = s.grain.checked_mul(512).unwrap_or(1);
    let nb_grains = size.div_ceil(grain_bytes);
    let gd_entries = nb_grains.div_ceil(u64::from(s.num_gtes));
    let mut gd = vec![0u8; (gd_entries as usize).saturating_mul(4)];
    let gd_file_off = s
        .gd_off
        .checked_mul(512)
        .ok_or_else(|| Error::general("VMDK grain directory offset overflow"))?;
    read_exact_at(&mut f, gd_file_off, &mut gd)?;
    let zeros = gd
        .chunks_exact(4)
        .filter(|e| le32(e) == 0)
        .count();
    Ok((s.gd_off, s.overhead, gd_entries, zeros))
}
