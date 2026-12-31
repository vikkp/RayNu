//! QCOW2 v2/v3 reader and v3 sparse writer. 64 KiB clusters. No encryption.

use crate::error::{Error, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

const MAGIC: &[u8; 4] = b"QFI\xfb";
const CLUSTER_BITS: u32 = 16;
const CLUSTER: u64 = 1 << CLUSTER_BITS;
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
    let _ = version;
    Ok(Header {
        cluster_bits,
        size: be64(&buf[24..]),
        l1_size: be32(&buf[36..]),
        l1_off: be64(&buf[40..]),
    })
}

pub fn virtual_size(path: &Path) -> Result<u64> {
    let mut f = File::open(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
    let mut hdr = [0u8; 104];
    f.read_exact(&mut hdr)
        .map_err(|e| Error::general(format!("qcow2 header: {e}")))?;
    let h = parse_header(&hdr)?;
    if h.size == 0 || h.size % 512 != 0 {
        return Err(Error::general("qcow2 virtual size must be a multiple of 512"));
    }
    Ok(h.size)
}

pub fn read_at(path: &Path, off: u64, buf: &mut [u8]) -> Result<()> {
    let mut f = File::open(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
    let mut hdr = [0u8; 104];
    read_exact_at(&mut f, 0, &mut hdr)?;
    let h = parse_header(&hdr)?;
    let cluster = 1u64 << h.cluster_bits;
    let l2_entries = cluster / L2_ENTRY;
    let mut done = 0usize;
    while done < buf.len() {
        let pos = off + done as u64;
        if pos >= h.size {
            return Err(Error::general("qcow2 read past virtual size"));
        }
        let cluster_idx = pos / cluster;
        let in_cluster = pos % cluster;
        let n = ((cluster - in_cluster) as usize)
            .min(buf.len() - done)
            .min((h.size - pos) as usize);
        let l1_idx = cluster_idx / l2_entries;
        if l1_idx >= u64::from(h.l1_size) {
            buf[done..done + n].fill(0);
            done += n;
            continue;
        }
        let mut l1e = [0u8; 8];
        read_exact_at(&mut f, h.l1_off + l1_idx * 8, &mut l1e)?;
        let l2_off = be64(&l1e) & 0x00ff_ffff_ffff_fe00;
        if l2_off == 0 {
            buf[done..done + n].fill(0);
            done += n;
            continue;
        }
        let l2_idx = cluster_idx % l2_entries;
        let mut l2e = [0u8; 8];
        read_exact_at(&mut f, l2_off + l2_idx * 8, &mut l2e)?;
        let entry = be64(&l2e);
        if entry & COMPRESSED != 0 {
            return Err(Error::general(
                "compressed qcow2 clusters are not supported",
            ));
        }
        if entry & ZERO_FLAG != 0 || entry & 0x00ff_ffff_ffff_fe00 == 0 {
            buf[done..done + n].fill(0);
        } else {
            let data_off = (entry & 0x00ff_ffff_ffff_fe00) + in_cluster;
            read_exact_at(&mut f, data_off, &mut buf[done..done + n])?;
        }
        done += n;
    }
    Ok(())
}

fn all_zero(buf: &[u8]) -> bool {
    buf.iter().all(|&b| b == 0)
}

/// Write a QCOW2 v3 image from a callback that fills one cluster at a time.
pub fn write_from_reader(
    path: &Path,
    size: u64,
    mut read_cluster: impl FnMut(u64, &mut [u8]) -> Result<()>,
) -> Result<()> {
    if size == 0 || size % 512 != 0 {
        return Err(Error::general("qcow2 virtual size must be a multiple of 512"));
    }
    let nb_clusters = size.div_ceil(CLUSTER);
    let l2_entries = CLUSTER / L2_ENTRY;
    let l1_size = nb_clusters.div_ceil(l2_entries) as u32;

    let mut clusters: Vec<Option<Vec<u8>>> = vec![None; nb_clusters as usize];
    let mut data = vec![0u8; CLUSTER as usize];
    for i in 0..nb_clusters {
        let off = i * CLUSTER;
        let n = (size - off).min(CLUSTER) as usize;
        data[..n].fill(0);
        read_cluster(off, &mut data[..n])?;
        if n < CLUSTER as usize {
            data[n..].fill(0);
        }
        if !all_zero(&data) {
            clusters[i as usize] = Some(data.clone());
        }
    }

    let mut l2_needed = vec![false; l1_size as usize];
    for i in 0..nb_clusters {
        if clusters[i as usize].is_some() {
            l2_needed[(i / l2_entries) as usize] = true;
        }
    }
    let l2_count = l2_needed.iter().filter(|x| **x).count() as u64;

    // Layout in clusters: header, reftable, refblocks..., L1, L2s..., data...
    let header_clusters = 1u64;
    let l1_bytes = u64::from(l1_size) * 8;
    let l1_clusters = l1_bytes.div_ceil(CLUSTER).max(1);
    // First guess metadata without refcount blocks, then iterate.
    let mut refcount_blocks = 1u64;
    let mut data_start;
    loop {
        let meta = header_clusters + 1 + refcount_blocks + l1_clusters + l2_count;
        data_start = meta;
        let data_clusters = clusters.iter().filter(|c| c.is_some()).count() as u64;
        let total = data_start + data_clusters;
        let entries_per_block = CLUSTER / 2;
        let need_blocks = total.div_ceil(entries_per_block).max(1);
        if need_blocks == refcount_blocks {
            break;
        }
        refcount_blocks = need_blocks;
    }

    let reftable_off = CLUSTER;
    let refblock_off = reftable_off + CLUSTER;
    let l1_off = refblock_off + refcount_blocks * CLUSTER;
    let mut l2_off = l1_off + l1_clusters * CLUSTER;
    let mut next_data = data_start * CLUSTER;

    let mut file = File::create(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
    let total_clusters = next_data / CLUSTER
        + clusters.iter().filter(|c| c.is_some()).count() as u64;
    file.set_len(total_clusters * CLUSTER)
        .map_err(|e| Error::general(e.to_string()))?;

    let mut hdr = vec![0u8; CLUSTER as usize];
    hdr[..4].copy_from_slice(MAGIC);
    put_be32(&mut hdr[4..], 3);
    put_be32(&mut hdr[20..], CLUSTER_BITS);
    put_be64(&mut hdr[24..], size);
    put_be32(&mut hdr[32..], 0);
    put_be32(&mut hdr[36..], l1_size);
    put_be64(&mut hdr[40..], l1_off);
    put_be64(&mut hdr[48..], reftable_off);
    put_be32(&mut hdr[56..], 1);
    put_be32(&mut hdr[96..], 4);
    put_be32(&mut hdr[100..], 104);
    file.write_all(&hdr).map_err(|e| Error::general(e.to_string()))?;

    let mut reftable = vec![0u8; CLUSTER as usize];
    for i in 0..refcount_blocks {
        put_be64(&mut reftable[(i as usize) * 8..], refblock_off + i * CLUSTER);
    }
    file.seek(SeekFrom::Start(reftable_off))
        .map_err(|e| Error::general(e.to_string()))?;
    file.write_all(&reftable)
        .map_err(|e| Error::general(e.to_string()))?;

    let mut l1 = vec![0u8; (l1_clusters * CLUSTER) as usize];
    let mut l2_tables: Vec<(u64, Vec<u8>)> = Vec::new();
    for l1_idx in 0..l1_size as usize {
        if !l2_needed[l1_idx] {
            continue;
        }
        let mut l2 = vec![0u8; CLUSTER as usize];
        for l2_idx in 0..l2_entries as usize {
            let cidx = l1_idx as u64 * l2_entries + l2_idx as u64;
            if cidx >= nb_clusters {
                break;
            }
            if clusters[cidx as usize].is_some() {
                put_be64(&mut l2[l2_idx * 8..], next_data | COPIED);
                next_data += CLUSTER;
            }
        }
        put_be64(&mut l1[l1_idx * 8..], l2_off | COPIED);
        l2_tables.push((l2_off, l2));
        l2_off += CLUSTER;
    }
    file.seek(SeekFrom::Start(l1_off))
        .map_err(|e| Error::general(e.to_string()))?;
    file.write_all(&l1).map_err(|e| Error::general(e.to_string()))?;
    for (off, table) in &l2_tables {
        file.seek(SeekFrom::Start(*off))
            .map_err(|e| Error::general(e.to_string()))?;
        file.write_all(table)
            .map_err(|e| Error::general(e.to_string()))?;
    }
    let mut data_off = data_start * CLUSTER;
    for c in &clusters {
        if let Some(bytes) = c {
            file.seek(SeekFrom::Start(data_off))
                .map_err(|e| Error::general(e.to_string()))?;
            file.write_all(bytes)
                .map_err(|e| Error::general(e.to_string()))?;
            data_off += CLUSTER;
        }
    }

    // Refcounts: every allocated cluster has ref 1.
    let mut refblocks = vec![0u8; (refcount_blocks * CLUSTER) as usize];
    for i in 0..total_clusters {
        let byte = (i as usize) * 2;
        if byte + 1 < refblocks.len() {
            refblocks[byte] = 0;
            refblocks[byte + 1] = 1;
        }
    }
    file.seek(SeekFrom::Start(refblock_off))
        .map_err(|e| Error::general(e.to_string()))?;
    file.write_all(&refblocks)
        .map_err(|e| Error::general(e.to_string()))?;
    file.flush().map_err(|e| Error::general(e.to_string()))?;
    Ok(())
}
