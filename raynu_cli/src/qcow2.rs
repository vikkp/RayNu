//! QCOW2 v2/v3 reader and v3 sparse writer. 64 KiB clusters. No encryption.

use crate::error::{Error, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

const MAGIC: &[u8; 4] = b"QFI\xfb";
const CLUSTER_BITS: u32 = 16;
pub const CLUSTER: u64 = 1 << CLUSTER_BITS;
const L2_ENTRY: u64 = 8;
const COPIED: u64 = 1 << 63;
const COMPRESSED: u64 = 1 << 62;
const ZERO_FLAG: u64 = 1;

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes(b[..4].try_into().unwrap())
}
fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes(b[..8].try_into().unwrap())
}
fn put_be32(b: &mut [u8], v: u32) {
    b[..4].copy_from_slice(&v.to_be_bytes());
}
fn put_be64(b: &mut [u8], v: u64) {
    b[..8].copy_from_slice(&v.to_be_bytes());
}

fn read_exact_at(f: &mut File, off: u64, buf: &mut [u8]) -> Result<()> {
    f.seek(SeekFrom::Start(off))
        .map_err(|e| Error::general(e.to_string()))?;
    f.read_exact(buf)
        .map_err(|e| Error::general(format!("qcow2 read: {e}")))
}

pub fn is_qcow2(head: &[u8]) -> bool {
    head.len() >= 4 && &head[..4] == MAGIC
}

struct Header {
    cluster_bits: u32,
    size: u64,
    l1_size: u32,
    l1_off: u64,
}

fn parse_header(buf: &[u8]) -> Result<Header> {
    if buf.len() < 72 || !is_qcow2(buf) {
        return Err(Error::general("not a qcow2 image"));
    }
    let version = be32(&buf[4..]);
    if version != 2 && version != 3 {
        return Err(Error::general(format!("unsupported qcow2 version {version}")));
    }
    let cluster_bits = be32(&buf[20..]);
    if !(9..=21).contains(&cluster_bits) {
        return Err(Error::general("qcow2 cluster_bits out of range"));
    }
    let backing_off = be64(&buf[8..16]);
    let backing_size = be32(&buf[16..20]);
    if backing_off != 0 || backing_size != 0 {
        return Err(Error::general("qcow2 backing files are not supported"));
    }
    let crypt = be32(&buf[32..]);
    if crypt != 0 {
        return Err(Error::general("encrypted qcow2 images are not supported"));
    }
    if version >= 3 && buf.len() >= 80 {
        let incompat = be64(&buf[72..]);
        if incompat & !1 != 0 {
            return Err(Error::general("unsupported qcow2 incompatible features"));
        }
    }
    Ok(Header {
        cluster_bits,
        size: be64(&buf[24..]),
        l1_size: be32(&buf[36..]),
        l1_off: be64(&buf[40..]),
    })
}

/// Open qcow2 reader. Header and L1 table stay in RAM.
pub struct Reader {
    file: File,
    cluster: u64,
    size: u64,
    l1_size: u32,
    l1: Vec<u8>,
    l2_off: u64,
    l2: Vec<u8>,
}

impl Reader {
    pub fn open(path: &Path) -> Result<Self> {
        let mut file =
            File::open(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
        let mut hdr = [0u8; 104];
        file.read_exact(&mut hdr)
            .map_err(|e| Error::general(format!("qcow2 header: {e}")))?;
        let h = parse_header(&hdr)?;
        if h.size == 0 || h.size % 512 != 0 {
            return Err(Error::general("qcow2 virtual size must be a multiple of 512"));
        }
        let cluster = 1u64 << h.cluster_bits;
        let min_l1 = h.size.div_ceil(cluster).div_ceil(cluster / L2_ENTRY);
        let l1_cap = min_l1.max(1024).min(1_048_576);
        if u64::from(h.l1_size) < min_l1 || u64::from(h.l1_size) > l1_cap {
            return Err(Error::general("qcow2 l1_size is out of range"));
        }
        let l1_bytes = usize::try_from(u64::from(h.l1_size).saturating_mul(8))
            .map_err(|_| Error::general("qcow2 l1_size is out of range"))?;
        let mut l1 = vec![0u8; l1_bytes];
        if !l1.is_empty() {
            read_exact_at(&mut file, h.l1_off, &mut l1)?;
        }
        Ok(Self {
            file,
            cluster: 1u64 << h.cluster_bits,
            size: h.size,
            l1_size: h.l1_size,
            l1,
            l2_off: 0,
            l2: Vec::new(),
        })
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()> {
        let cluster = self.cluster;
        let l2_entries = cluster / L2_ENTRY;
        let mut done = 0usize;
        while done < buf.len() {
            let pos = off + done as u64;
            if pos >= self.size {
                return Err(Error::general("qcow2 read past virtual size"));
            }
            let cluster_idx = pos / cluster;
            let in_cluster = pos % cluster;
            let n = ((cluster - in_cluster) as usize)
                .min(buf.len() - done)
                .min((self.size - pos) as usize);
            let l1_idx = cluster_idx / l2_entries;
            if l1_idx >= u64::from(self.l1_size) {
                buf[done..done + n].fill(0);
                done += n;
                continue;
            }
            let l1_byte = (l1_idx as usize)
                .checked_mul(8)
                .ok_or_else(|| Error::general("qcow2 L1 offset overflow"))?;
            let l2_off = be64(&self.l1[l1_byte..]) & 0x00ff_ffff_ffff_fe00;
            if l2_off == 0 {
                buf[done..done + n].fill(0);
                done += n;
                continue;
            }
            if self.l2_off != l2_off {
                self.l2.resize(cluster as usize, 0);
                read_exact_at(&mut self.file, l2_off, &mut self.l2)?;
                self.l2_off = l2_off;
            }
            let l2_idx = (cluster_idx % l2_entries) as usize;
            let entry_off = l2_idx
                .checked_mul(8)
                .ok_or_else(|| Error::general("qcow2 L2 offset overflow"))?;
            let entry = be64(&self.l2[entry_off..]);
            if entry & COMPRESSED != 0 {
                return Err(Error::general(
                    "compressed qcow2 clusters are not supported",
                ));
            }
            if entry & ZERO_FLAG != 0 || entry & 0x00ff_ffff_ffff_fe00 == 0 {
                buf[done..done + n].fill(0);
            } else {
                let data_off = (entry & 0x00ff_ffff_ffff_fe00)
                    .checked_add(in_cluster)
                    .ok_or_else(|| Error::general("qcow2 data offset overflow"))?;
                read_exact_at(&mut self.file, data_off, &mut buf[done..done + n])?;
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

/// Stream a QCOW2 v3 image. `next` fills one cluster and returns true when
/// the cluster is all zeros. Only allocated cluster offsets stay in RAM.
pub fn write_stream(
    path: &Path,
    size: u64,
    mut next: impl FnMut(u64, &mut [u8]) -> Result<bool>,
) -> Result<()> {
    if size == 0 || size % 512 != 0 {
        return Err(Error::general("qcow2 virtual size must be a multiple of 512"));
    }
    let nb_clusters = size.div_ceil(CLUSTER);
    let l2_entries = CLUSTER / L2_ENTRY;
    let l1_size = nb_clusters.div_ceil(l2_entries) as usize;
    let mut index = vec![0u64; nb_clusters as usize];

    let mut file = File::create(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
    file.write_all(&vec![0u8; CLUSTER as usize])
        .map_err(|e| Error::general(e.to_string()))?;
    let mut data = vec![0u8; CLUSTER as usize];
    let mut pos = CLUSTER;
    for i in 0..nb_clusters {
        let off = i * CLUSTER;
        let n = (size - off).min(CLUSTER) as usize;
        data[..n].fill(0);
        let zero = next(off, &mut data[..n])?;
        if n < CLUSTER as usize {
            data[n..].fill(0);
        }
        if zero || data.iter().all(|&b| b == 0) {
            continue;
        }
        file.seek(SeekFrom::Start(pos))
            .map_err(|e| Error::general(e.to_string()))?;
        file.write_all(&data)
            .map_err(|e| Error::general(e.to_string()))?;
        index[i as usize] = pos;
        pos += CLUSTER;
    }

    pos = align_up(pos, CLUSTER);
    let mut l2_needed = vec![false; l1_size];
    for (i, &data_off) in index.iter().enumerate() {
        if data_off != 0 {
            l2_needed[i / l2_entries as usize] = true;
        }
    }
    let mut l1 = vec![0u8; l1_size * 8];
    let mut l2_offs = vec![0u64; l1_size];
    for l1_idx in 0..l1_size {
        if !l2_needed[l1_idx] {
            continue;
        }
        let mut l2 = vec![0u8; CLUSTER as usize];
        for l2_idx in 0..l2_entries as usize {
            let cidx = l1_idx * l2_entries as usize + l2_idx;
            if cidx >= index.len() {
                break;
            }
            if index[cidx] != 0 {
                put_be64(&mut l2[l2_idx * 8..], index[cidx] | COPIED);
            }
        }
        file.seek(SeekFrom::Start(pos))
            .map_err(|e| Error::general(e.to_string()))?;
        file.write_all(&l2).map_err(|e| Error::general(e.to_string()))?;
        l2_offs[l1_idx] = pos;
        put_be64(&mut l1[l1_idx * 8..], pos | COPIED);
        pos += CLUSTER;
    }
    let l1_off = pos;
    let l1_bytes = align_up((l1_size * 8) as u64, CLUSTER).max(CLUSTER);
    let mut l1_pad = vec![0u8; l1_bytes as usize];
    l1_pad[..l1.len()].copy_from_slice(&l1);
    file.seek(SeekFrom::Start(l1_off))
        .map_err(|e| Error::general(e.to_string()))?;
    file.write_all(&l1_pad)
        .map_err(|e| Error::general(e.to_string()))?;
    pos += l1_bytes;

    let total_clusters = pos / CLUSTER;
    let entries_per_block = CLUSTER / 2;
    let mut refcount_blocks = total_clusters.div_ceil(entries_per_block).max(1);
    loop {
        let meta = refcount_blocks + 1;
        let need = (total_clusters + meta).div_ceil(entries_per_block).max(1);
        if need == refcount_blocks {
            break;
        }
        refcount_blocks = need;
    }
    let refblock_off = pos;
    pos += refcount_blocks * CLUSTER;
    let reftable_off = pos;
    pos += CLUSTER;
    let total_clusters = pos / CLUSTER;

    let mut allocated = vec![false; total_clusters as usize];
    allocated[0] = true;
    for &data_off in &index {
        if data_off != 0 {
            allocated[(data_off / CLUSTER) as usize] = true;
        }
    }
    for &l2 in &l2_offs {
        if l2 != 0 {
            allocated[(l2 / CLUSTER) as usize] = true;
        }
    }
    for i in 0..(l1_bytes / CLUSTER) {
        allocated[(l1_off / CLUSTER + i) as usize] = true;
    }
    for i in 0..refcount_blocks {
        allocated[(refblock_off / CLUSTER + i) as usize] = true;
    }
    allocated[(reftable_off / CLUSTER) as usize] = true;

    let mut refblocks = vec![0u8; (refcount_blocks * CLUSTER) as usize];
    for (i, &used) in allocated.iter().enumerate() {
        if used {
            let byte = i * 2;
            if byte + 1 < refblocks.len() {
                refblocks[byte + 1] = 1;
            }
        }
    }
    file.seek(SeekFrom::Start(refblock_off))
        .map_err(|e| Error::general(e.to_string()))?;
    file.write_all(&refblocks)
        .map_err(|e| Error::general(e.to_string()))?;

    let mut reftable = vec![0u8; CLUSTER as usize];
    for i in 0..refcount_blocks {
        put_be64(
            &mut reftable[(i as usize) * 8..],
            refblock_off + i * CLUSTER,
        );
    }
    file.seek(SeekFrom::Start(reftable_off))
        .map_err(|e| Error::general(e.to_string()))?;
    file.write_all(&reftable)
        .map_err(|e| Error::general(e.to_string()))?;

    let mut hdr = vec![0u8; CLUSTER as usize];
    hdr[..4].copy_from_slice(MAGIC);
    put_be32(&mut hdr[4..], 3);
    put_be32(&mut hdr[20..], CLUSTER_BITS);
    put_be64(&mut hdr[24..], size);
    put_be32(&mut hdr[32..], 0);
    put_be32(&mut hdr[36..], l1_size as u32);
    put_be64(&mut hdr[40..], l1_off);
    put_be64(&mut hdr[48..], reftable_off);
    put_be32(&mut hdr[56..], 1);
    put_be32(&mut hdr[96..], 4);
    put_be32(&mut hdr[100..], 104);
    file.seek(SeekFrom::Start(0))
        .map_err(|e| Error::general(e.to_string()))?;
    file.write_all(&hdr).map_err(|e| Error::general(e.to_string()))?;
    file.flush().map_err(|e| Error::general(e.to_string()))?;
    Ok(())
}

/// Write a QCOW2 v3 image from a callback that fills one cluster at a time.
pub fn write_from_reader(
    path: &Path,
    size: u64,
    mut read_cluster: impl FnMut(u64, &mut [u8]) -> Result<()>,
) -> Result<()> {
    write_stream(path, size, |off, buf| {
        read_cluster(off, buf)?;
        Ok(buf.iter().all(|&b| b == 0))
    })
}
