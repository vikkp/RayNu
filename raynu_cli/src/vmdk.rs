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
    Ok(Sparse {
        capacity,
        grain,
        flags,
        rgd_off: le64(&hdr[48..]),
        gd_off: le64(&hdr[56..]),
        overhead: le64(&hdr[64..]),
        num_gtes,
    })
}

fn descriptor_extent(text: &str, base: &Path) -> Result<(PathBuf, bool, u64)> {
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("RW ") {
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
            return Ok((path, sparse, size));
        }
    }
    Err(Error::general("VMDK descriptor has no RW extent"))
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
            let nb_grains = (s.capacity * 512).div_ceil(s.grain * 512);
            let gd_entries = nb_grains.div_ceil(u64::from(s.num_gtes));
            let mut gd = vec![0u8; (gd_entries as usize).saturating_mul(4)];
            if !gd.is_empty() {
                read_exact_at(&mut file, s.gd_off * 512, &mut gd)?;
            }
            let _ = (s.flags, s.rgd_off, s.overhead);
            return Ok(Self {
                extent: Extent::Sparse(SparseReader {
                    file,
                    grain_bytes: s.grain * 512,
                    size: s.capacity * 512,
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
    let mut index = vec![0u32; nb_grains as usize];

    let desc = format!(
        "# Disk DescriptorFile\nversion=1\nCID=fffffffe\nparentCID=ffffffff\ncreateType=\"monolithicSparse\"\n\nRW {capacity} SPARSE \"{}\"\n\nddb.adapterType = \"lsilogic\"\nddb.geometry.sectors = \"63\"\nddb.geometry.heads = \"255\"\nddb.virtualHWVersion = \"4\"\n",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("disk.vmdk")
    );
    let desc_sectors = (desc.len() as u64).div_ceil(512).max(1);
    let desc_off = 1u64;
    let data_sector = align_up(desc_off + desc_sectors, GRAIN);

    let mut file = File::create(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
    file.write_all(&[0u8; 512])
        .map_err(|e| Error::general(e.to_string()))?;
    let mut desc_buf = vec![0u8; (desc_sectors * 512) as usize];
    desc_buf[..desc.len()].copy_from_slice(desc.as_bytes());
    file.write_all(&desc_buf)
        .map_err(|e| Error::general(e.to_string()))?;
    let pad = (data_sector - (desc_off + desc_sectors)) * 512;
    if pad > 0 {
        file.write_all(&vec![0u8; pad as usize])
            .map_err(|e| Error::general(e.to_string()))?;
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
        file.seek(SeekFrom::Start(sector * 512))
            .map_err(|e| Error::general(e.to_string()))?;
        file.write_all(&grain)
            .map_err(|e| Error::general(e.to_string()))?;
        index[i as usize] = sector as u32;
        sector += GRAIN;
    }

    let gt_sectors = (u64::from(GT_ENTRIES) * 4).div_ceil(512);
    let gd_sectors = (gd_entries * 4).div_ceil(512).max(1);
    let mut gd = vec![0u8; (gd_sectors * 512) as usize];
    for gd_idx in 0..gd_entries as usize {
        let mut any = false;
        let mut gt = vec![0u8; (gt_sectors * 512) as usize];
        for gte in 0..GT_ENTRIES as usize {
            let gidx = gd_idx as u64 * u64::from(GT_ENTRIES) + gte as u64;
            if gidx >= nb_grains {
                break;
            }
            if index[gidx as usize] != 0 {
                gt[gte * 4..gte * 4 + 4].copy_from_slice(&index[gidx as usize].to_le_bytes());
                any = true;
            }
        }
        if !any {
            continue;
        }
        gd[gd_idx * 4..gd_idx * 4 + 4].copy_from_slice(&(sector as u32).to_le_bytes());
        file.seek(SeekFrom::Start(sector * 512))
            .map_err(|e| Error::general(e.to_string()))?;
        file.write_all(&gt).map_err(|e| Error::general(e.to_string()))?;
        sector += gt_sectors;
    }
    let gd_off = sector;
    file.seek(SeekFrom::Start(gd_off * 512))
        .map_err(|e| Error::general(e.to_string()))?;
    file.write_all(&gd).map_err(|e| Error::general(e.to_string()))?;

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
