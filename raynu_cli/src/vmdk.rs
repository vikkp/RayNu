//! VMDK monolithicSparse (KDMV) and hosted descriptor + flat extent.

use crate::error::{Error, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MAGIC: u32 = 0x564d_444b; // 'KDMV' little-endian
const GRAIN: u64 = 128; // sectors
const GRAIN_BYTES: u64 = GRAIN * 512;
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
    capacity: u64, // sectors
    grain: u64,    // sectors
    gd_off: u64,   // sectors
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
    let grain = le64(&hdr[20..]);
    if grain == 0 {
        return Err(Error::general("VMDK grain size is zero"));
    }
    Ok(Sparse {
        capacity: le64(&hdr[12..]),
        grain,
        gd_off: le64(&hdr[56..]),
        num_gtes: le32(&hdr[44..]),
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
            let name = parts
                .next()
                .unwrap_or("")
                .trim_matches('"');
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
            return Ok((path, sparse, sectors * 512));
        }
    }
    Err(Error::general("VMDK descriptor has no RW extent"))
}

pub fn virtual_size(path: &Path) -> Result<u64> {
    let mut f = File::open(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
    let mut head = vec![0u8; 512];
    let n = f.read(&mut head).map_err(|e| Error::general(e.to_string()))?;
    head.truncate(n);
    if is_sparse(&head) {
        let s = parse_sparse(&head)?;
        return Ok(s.capacity * 512);
    }
    if is_descriptor(&head) {
        let text = std::fs::read_to_string(path).map_err(|e| Error::general(e.to_string()))?;
        let (extent, sparse, size) = descriptor_extent(&text, path)?;
        if sparse {
            return virtual_size(&extent);
        }
        let _ = size;
        let meta = std::fs::metadata(&extent).map_err(|e| Error::general(e.to_string()))?;
        return Ok(meta.len());
    }
    Err(Error::general("not a VMDK image"))
}

pub fn read_at(path: &Path, off: u64, buf: &mut [u8]) -> Result<()> {
    let mut f = File::open(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
    let mut head = [0u8; 512];
    let n = f.read(&mut head).map_err(|e| Error::general(e.to_string()))?;
    if n >= 4 && is_sparse(&head) {
        return read_sparse(&mut f, &head, off, buf);
    }
    drop(f);
    let text = std::fs::read(path).map_err(|e| Error::general(e.to_string()))?;
    if is_descriptor(&text) {
        let text = String::from_utf8_lossy(&text);
        let (extent, sparse, _) = descriptor_extent(&text, path)?;
        if sparse {
            return read_at(&extent, off, buf);
        }
        return crate::raw::read_at(&extent, off, buf);
    }
    Err(Error::general("not a VMDK image"))
}

fn read_sparse(f: &mut File, hdr: &[u8], off: u64, buf: &mut [u8]) -> Result<()> {
    let s = parse_sparse(hdr)?;
    let grain_bytes = s.grain * 512;
    let size = s.capacity * 512;
    let mut done = 0usize;
    while done < buf.len() {
        let pos = off + done as u64;
        if pos >= size {
            return Err(Error::general("vmdk read past virtual size"));
        }
        let grain_idx = pos / grain_bytes;
        let in_grain = pos % grain_bytes;
        let n = ((grain_bytes - in_grain) as usize)
            .min(buf.len() - done)
            .min((size - pos) as usize);
        let gd_idx = grain_idx / u64::from(s.num_gtes);
        let gt_idx = grain_idx % u64::from(s.num_gtes);
        let mut gde = [0u8; 4];
        read_exact_at(f, s.gd_off * 512 + gd_idx * 4, &mut gde)?;
        let gt_sector = le32(&gde);
        if gt_sector == 0 {
            buf[done..done + n].fill(0);
            done += n;
            continue;
        }
        let mut gte = [0u8; 4];
        read_exact_at(f, u64::from(gt_sector) * 512 + gt_idx * 4, &mut gte)?;
        let grain_sector = le32(&gte);
        if grain_sector == 0 {
            buf[done..done + n].fill(0);
        } else {
            read_exact_at(
                f,
                u64::from(grain_sector) * 512 + in_grain,
                &mut buf[done..done + n],
            )?;
        }
        done += n;
    }
    Ok(())
}

fn all_zero(buf: &[u8]) -> bool {
    buf.iter().all(|&b| b == 0)
}

pub fn write_from_reader(
    path: &Path,
    size: u64,
    mut read_grain: impl FnMut(u64, &mut [u8]) -> Result<()>,
) -> Result<()> {
    if size == 0 || size % 512 != 0 {
        return Err(Error::general("VMDK virtual size must be a multiple of 512"));
    }
    let capacity = size / 512;
    let nb_grains = size.div_ceil(GRAIN_BYTES);
    let gd_entries = nb_grains.div_ceil(u64::from(GT_ENTRIES));
    let mut grains: Vec<Option<Vec<u8>>> = vec![None; nb_grains as usize];
    let mut buf = vec![0u8; GRAIN_BYTES as usize];
    for i in 0..nb_grains {
        let off = i * GRAIN_BYTES;
        let n = (size - off).min(GRAIN_BYTES) as usize;
        buf[..n].fill(0);
        read_grain(off, &mut buf[..n])?;
        if n < GRAIN_BYTES as usize {
            buf[n..].fill(0);
        }
        if !all_zero(&buf) {
            grains[i as usize] = Some(buf.clone());
        }
    }

    let desc = format!(
        "# Disk DescriptorFile\nversion=1\nCID=fffffffe\nparentCID=ffffffff\ncreateType=\"monolithicSparse\"\n\nRW {capacity} SPARSE \"{}\"\n\nddb.adapterType = \"lsilogic\"\nddb.geometry.sectors = \"63\"\nddb.geometry.heads = \"255\"\nddb.virtualHWVersion = \"4\"\n",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("disk.vmdk")
    );
    let desc_sectors = (desc.len() as u64).div_ceil(512).max(1);
    let desc_off = 1u64;
    let gt_sectors = (u64::from(GT_ENTRIES) * 4).div_ceil(512);
    let gd_sectors = (gd_entries * 4).div_ceil(512).max(1);
    let gd_off = desc_off + desc_sectors;
    let gt_off = gd_off + gd_sectors;
    let mut gt_needed = vec![false; gd_entries as usize];
    for i in 0..nb_grains {
        if grains[i as usize].is_some() {
            gt_needed[(i / u64::from(GT_ENTRIES)) as usize] = true;
        }
    }
    let gt_count = gt_needed.iter().filter(|x| **x).count() as u64;
    let data_off = gt_off + gt_count * gt_sectors;

    let mut file = File::create(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
    let mut hdr = [0u8; 512];
    put_le32(&mut hdr[0..], MAGIC);
    put_le32(&mut hdr[4..], 1);
    put_le32(&mut hdr[8..], 3); // valid newline + redundant grain
    put_le64(&mut hdr[12..], capacity);
    put_le64(&mut hdr[20..], GRAIN);
    put_le64(&mut hdr[28..], desc_off);
    put_le64(&mut hdr[36..], desc_sectors);
    put_le32(&mut hdr[44..], GT_ENTRIES);
    put_le64(&mut hdr[48..], gd_off); // rgd = gd for simplicity
    put_le64(&mut hdr[56..], gd_off);
    put_le64(&mut hdr[64..], data_off);
    hdr[73] = b'\n';
    hdr[74] = b' ';
    hdr[75] = b'\r';
    hdr[76] = b'\n';
    file.write_all(&hdr).map_err(|e| Error::general(e.to_string()))?;

    let mut desc_buf = vec![0u8; (desc_sectors * 512) as usize];
    desc_buf[..desc.len()].copy_from_slice(desc.as_bytes());
    file.write_all(&desc_buf)
        .map_err(|e| Error::general(e.to_string()))?;

    let mut gd = vec![0u8; (gd_sectors * 512) as usize];
    let mut next_gt = gt_off;
    let mut next_data = data_off;
    let mut gt_tables: Vec<(u64, Vec<u8>)> = Vec::new();
    for gd_idx in 0..gd_entries as usize {
        if !gt_needed[gd_idx] {
            continue;
        }
        gd[gd_idx * 4..gd_idx * 4 + 4].copy_from_slice(&(next_gt as u32).to_le_bytes());
        let mut gt = vec![0u8; (gt_sectors * 512) as usize];
        for gte in 0..GT_ENTRIES as usize {
            let gidx = gd_idx as u64 * u64::from(GT_ENTRIES) + gte as u64;
            if gidx >= nb_grains {
                break;
            }
            if grains[gidx as usize].is_some() {
                gt[gte * 4..gte * 4 + 4].copy_from_slice(&(next_data as u32).to_le_bytes());
                next_data += GRAIN;
            }
        }
        gt_tables.push((next_gt, gt));
        next_gt += gt_sectors;
    }
    file.seek(SeekFrom::Start(gd_off * 512))
        .map_err(|e| Error::general(e.to_string()))?;
    file.write_all(&gd).map_err(|e| Error::general(e.to_string()))?;
    for (sec, table) in &gt_tables {
        file.seek(SeekFrom::Start(*sec * 512))
            .map_err(|e| Error::general(e.to_string()))?;
        file.write_all(table)
            .map_err(|e| Error::general(e.to_string()))?;
    }
    for g in &grains {
        if let Some(bytes) = g {
            file.write_all(bytes)
                .map_err(|e| Error::general(e.to_string()))?;
        }
    }
    file.flush().map_err(|e| Error::general(e.to_string()))?;
    Ok(())
}
