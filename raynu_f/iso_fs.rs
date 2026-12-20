//! Read-only ISO9660 and UDF 1.02 volume reader. Outside Proven Core.
//!
//! Offsets are absolute bytes on the CD. Paths are case-insensitive and an
//! ISO9660 `;1` suffix is ignored.

use super::fat::VolumeRead;

pub const ISO_SECTOR: u64 = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IsoKind {
    Iso9660,
    Udf,
}

#[derive(Clone, Copy, Debug)]
pub struct IsoVolume {
    pub kind: IsoKind,
    pub root_lba: u32,
    pub root_len: u32,
    pub part_start: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IsoFile {
    pub extent: u32,
    pub len: u64,
    pub dir: bool,
    pub inline: bool,
    pub part: u32,
    /// Absolute sector of the UDF File Entry. `0` for ISO9660.
    pub udf_fe_lba: u64,
    pub ad_off: u16,
    pub ad_len: u16,
    pub ad_kind: u8,
}

fn read_sector<R: VolumeRead>(r: &R, lba: u64, buf: &mut [u8; 2048]) -> bool {
    let Some(off) = lba.checked_mul(ISO_SECTOR) else {
        return false;
    };
    r.read_at(off, buf)
}

fn sector_of(a: u32, b: u32) -> Option<u64> {
    u64::from(a).checked_add(u64::from(b))
}

fn eq_name(stored: &[u8], want: &[u8]) -> bool {
    let mut s = stored;
    if let Some(i) = s.iter().position(|&b| b == b';') {
        s = &s[..i];
    }
    if s.len() != want.len() {
        return false;
    }
    s.iter().zip(want.iter()).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// Mount ISO9660 if the primary volume descriptor is present.
pub fn mount_iso9660<R: VolumeRead>(r: &R) -> Option<IsoVolume> {
    let mut sec = [0u8; 2048];
    if !read_sector(r, 16, &mut sec) || sec[0] != 1 || &sec[1..6] != b"CD001" {
        return None;
    }
    let rec = &sec[156..156 + 34];
    if rec[0] < 34 {
        return None;
    }
    Some(IsoVolume {
        kind: IsoKind::Iso9660,
        root_lba: u32::from_le_bytes(rec[2..6].try_into().ok()?),
        root_len: u32::from_le_bytes(rec[10..14].try_into().ok()?),
        part_start: 0,
    })
}

fn udf_tag(sec: &[u8]) -> u16 {
    u16::from_le_bytes([sec[0], sec[1]])
}

/// Mount UDF 1.02 from the anchor at sector 256.
pub fn mount_udf<R: VolumeRead>(r: &R) -> Option<IsoVolume> {
    let mut sec = [0u8; 2048];
    if !read_sector(r, 256, &mut sec) || udf_tag(&sec) != 2 {
        return None;
    }
    let vds_len = u32::from_le_bytes(sec[16..20].try_into().ok()?);
    let vds_loc = u32::from_le_bytes(sec[20..24].try_into().ok()?);
    let mut part_start = 0u32;
    let mut fsd_lba = 0u32;
    let steps = (vds_len / 2048).max(1).min(32);
    for i in 0..steps {
        let vds_lba = u64::from(vds_loc).checked_add(u64::from(i))?;
        if !read_sector(r, vds_lba, &mut sec) {
            return None;
        }
        match udf_tag(&sec) {
            5 => part_start = u32::from_le_bytes(sec[188..192].try_into().ok()?),
            6 => fsd_lba = u32::from_le_bytes(sec[252..256].try_into().ok()?),
            8 => break,
            _ => {}
        }
    }
    if !read_sector(r, sector_of(part_start, fsd_lba)?, &mut sec) || udf_tag(&sec) != 256 {
        return None;
    }
    // Root ICB long_ad at offset 400: length, lbn, partition.
    let root_lbn = u32::from_le_bytes(sec[404..408].try_into().ok()?);
    Some(IsoVolume {
        kind: IsoKind::Udf,
        root_lba: root_lbn,
        root_len: 2048,
        part_start,
    })
}

pub fn mount<R: VolumeRead>(r: &R) -> Option<IsoVolume> {
    mount_udf(r).or_else(|| mount_iso9660(r))
}

fn iso_find<R: VolumeRead>(r: &R, dir_lba: u32, dir_len: u32, name: &[u8]) -> Option<IsoFile> {
    let mut off = 0u32;
    let mut sec = [0u8; 2048];
    while off < dir_len {
        let lba = u64::from(dir_lba).checked_add(u64::from(off / 2048))?;
        if !read_sector(r, lba, &mut sec) {
            return None;
        }
        let mut p = (off % 2048) as usize;
        while p < 2048 && off < dir_len {
            let len = sec[p] as usize;
            if len == 0 {
                off = (off + 2048) & !2047;
                break;
            }
            if p + len > 2048 || len < 34 {
                return None;
            }
            let nlen = sec[p + 32] as usize;
            if p + 33 + nlen <= 2048 {
                let raw = &sec[p + 33..p + 33 + nlen];
                if eq_name(raw, name) || (nlen == 1 && (raw[0] == 0 || raw[0] == 1) && name.is_empty()) {
                    return Some(IsoFile {
                        extent: u32::from_le_bytes(sec[p + 2..p + 6].try_into().ok()?),
                        len: u64::from(u32::from_le_bytes(sec[p + 10..p + 14].try_into().ok()?)),
                        dir: sec[p + 25] & 2 != 0,
                        inline: false,
                        part: 0,
                        udf_fe_lba: 0,
                        ad_off: 0,
                        ad_len: 0,
                        ad_kind: 0,
                    });
                }
            }
            p += len;
            off += len as u32;
        }
    }
    None
}

fn cs0_name(raw: &[u8], out: &mut [u8; 128]) -> usize {
    if raw.is_empty() {
        return 0;
    }
    let mut n = 0usize;
    if raw[0] == 16 {
        let mut i = 1;
        while i + 1 < raw.len() && n < out.len() {
            out[n] = if raw[i] == 0 { raw[i + 1] } else { b'?' };
            n += 1;
            i += 2;
        }
    } else {
        let start = if raw[0] == 8 { 1 } else { 0 };
        for &b in &raw[start..] {
            if n < out.len() {
                out[n] = b;
                n += 1;
            }
        }
    }
    n
}

fn udf_fe<R: VolumeRead>(vol: &IsoVolume, r: &R, lbn: u32) -> Option<IsoFile> {
    let mut sec = [0u8; 2048];
    let fe_lba = sector_of(vol.part_start, lbn)?;
    if !read_sector(r, fe_lba, &mut sec) {
        return None;
    }
    let tag = udf_tag(&sec);
    if tag != 261 && tag != 266 {
        return None;
    }
    let (flags_off, len_off, ea_off, ad_off, ad_base) = if tag == 266 {
        (0x22usize, 0x38usize, 0xD0usize, 0xD4usize, 0xD8usize)
    } else {
        (0x22, 0x38, 0xA8, 0xAC, 0xB0)
    };
    let flags = u16::from_le_bytes(sec[flags_off..flags_off + 2].try_into().ok()?);
    let len = u64::from_le_bytes(sec[len_off..len_off + 8].try_into().ok()?);
    let ea = u32::from_le_bytes(sec[ea_off..ea_off + 4].try_into().ok()?) as usize;
    let ad_len = u32::from_le_bytes(sec[ad_off..ad_off + 4].try_into().ok()?) as usize;
    let ad = ad_base.checked_add(ea)?;
    if ad > sec.len() {
        return None;
    }
    let kind = flags & 7;
    let dir = sec[27] == 4;
    if kind == 3 {
        if ad > sec.len() || ad.checked_add(ad_len).is_none_or(|end| end > sec.len()) {
            return None;
        }
        return Some(IsoFile {
            extent: vol.part_start.checked_add(lbn)?,
            len,
            dir,
            inline: true,
            part: ad as u32,
            udf_fe_lba: fe_lba,
            ad_off: ad as u16,
            ad_len: ad_len as u16,
            ad_kind: 3,
        });
    }
    let step = match kind {
        0 => 8usize,
        1 => 16usize,
        _ => return None,
    };
    if ad_len < step || ad.checked_add(ad_len).is_none_or(|end| end > sec.len()) {
        return None;
    }
    Some(IsoFile {
        extent: u32::from_le_bytes(sec[ad + 4..ad + 8].try_into().ok()?),
        len,
        dir,
        inline: false,
        part: vol.part_start,
        udf_fe_lba: fe_lba,
        ad_off: ad as u16,
        ad_len: ad_len as u16,
        ad_kind: kind as u8,
    })
}

/// Read UDF bytes through inline data or the allocation-descriptor list.
pub fn read_udf_bytes<R: VolumeRead>(r: &R, file: &IsoFile, pos: u64, out: &mut [u8]) -> Option<usize> {
    if pos >= file.len {
        return Some(0);
    }
    let want = out.len().min((file.len - pos) as usize);
    if want == 0 {
        return Some(0);
    }
    if file.inline {
        let mut sec = [0u8; 2048];
        if !read_sector(r, file.udf_fe_lba, &mut sec) {
            return None;
        }
        let start = usize::from(file.ad_off).checked_add(pos as usize)?;
        let end = start.checked_add(want)?;
        if end > sec.len() {
            return None;
        }
        out[..want].copy_from_slice(&sec[start..end]);
        return Some(want);
    }
    if file.ad_kind != 0 && file.ad_kind != 1 {
        return None;
    }
    let mut sec = [0u8; 2048];
    if !read_sector(r, file.udf_fe_lba, &mut sec) {
        return None;
    }
    let step = if file.ad_kind == 0 { 8usize } else { 16usize };
    let ad_end = usize::from(file.ad_off).checked_add(usize::from(file.ad_len))?;
    if ad_end > sec.len() {
        return None;
    }
    let mut p = usize::from(file.ad_off);
    let mut extent_pos = 0u64;
    let mut done = 0usize;
    while p + step <= ad_end && done < want {
        let raw_len = u32::from_le_bytes(sec[p..p + 4].try_into().ok()?);
        let ext_type = raw_len >> 30;
        if ext_type == 3 {
            return None;
        }
        let ext_len = u64::from(raw_len & 0x3FFF_FFFF);
        if ext_len == 0 {
            break;
        }
        let ext_lbn = u32::from_le_bytes(sec[p + 4..p + 8].try_into().ok()?);
        let ext_end = extent_pos.checked_add(ext_len)?;
        let cursor = pos.checked_add(done as u64)?;
        if cursor >= extent_pos && cursor < ext_end {
            let in_ext = cursor - extent_pos;
            let chunk = (want - done).min((ext_end - cursor) as usize);
            if ext_type == 0 {
                let abs = u64::from(file.part)
                    .checked_add(u64::from(ext_lbn))?
                    .checked_mul(ISO_SECTOR)?
                    .checked_add(in_ext)?;
                if !r.read_at(abs, &mut out[done..done + chunk]) {
                    return None;
                }
            } else {
                out[done..done + chunk].fill(0);
            }
            done += chunk;
        }
        extent_pos = ext_end;
        p += step;
    }
    if done < want {
        return None;
    }
    Some(done)
}

fn udf_find<R: VolumeRead>(vol: &IsoVolume, r: &R, dir: IsoFile, name: &[u8]) -> Option<IsoFile> {
    let mut done = 0u64;
    let mut win = [0u8; 4096];
    while done < dir.len {
        let remain = dir.len - done;
        let want = remain.min(win.len() as u64) as usize;
        if want < 38 || read_udf_bytes(r, &dir, done, &mut win[..want])? < want {
            return None;
        }
        if udf_tag(&win) != 257 {
            let next = ((done / 2048) + 1) * 2048;
            if next <= done {
                return None;
            }
            done = next;
            continue;
        }
        let chars = win[18];
        let l_fi = win[19] as usize;
        let l_iu = u16::from_le_bytes(win[36..38].try_into().ok()?) as usize;
        let fid_len = 38usize.checked_add(l_iu)?.checked_add(l_fi)?;
        let pad = (4 - (fid_len % 4)) % 4;
        let step = fid_len.checked_add(pad)?;
        if step == 0 || step > want {
            return None;
        }
        let skip = chars & 4 != 0 || chars & 8 != 0;
        if !skip && !name.is_empty() && l_fi > 0 {
            let mut decoded = [0u8; 128];
            let n = cs0_name(&win[38 + l_iu..38 + l_iu + l_fi], &mut decoded);
            if eq_name(&decoded[..n], name) {
                let icb = u32::from_le_bytes(win[24..28].try_into().ok()?);
                return udf_fe(vol, r, icb);
            }
        }
        done = done.checked_add(step as u64)?;
    }
    None
}

fn root_file<R: VolumeRead>(vol: &IsoVolume, r: &R) -> Option<IsoFile> {
    if vol.kind == IsoKind::Udf {
        udf_fe(vol, r, vol.root_lba)
    } else {
        Some(IsoFile {
            extent: vol.root_lba,
            len: u64::from(vol.root_len),
            dir: true,
            inline: false,
            part: 0,
            udf_fe_lba: 0,
            ad_off: 0,
            ad_len: 0,
            ad_kind: 0,
        })
    }
}

/// Resolve `path` from `start`, or from the volume root when `path` is absolute.
pub fn resolve_from<R: VolumeRead>(
    vol: &IsoVolume,
    r: &R,
    start: IsoFile,
    path: &[u8],
) -> Option<IsoFile> {
    let absolute = path.first() == Some(&b'\\') || path.first() == Some(&b'/');
    let mut dir = if absolute { root_file(vol, r)? } else { start };
    let mut rest = path;
    while rest.first() == Some(&b'\\') || rest.first() == Some(&b'/') {
        rest = &rest[1..];
    }
    if rest.is_empty() {
        return Some(dir);
    }
    while !rest.is_empty() {
        let end = rest.iter().position(|&b| b == b'\\' || b == b'/').unwrap_or(rest.len());
        let comp = &rest[..end];
        rest = if end < rest.len() { &rest[end + 1..] } else { &[] };
        if comp.is_empty() {
            continue;
        }
        if !dir.dir {
            return None;
        }
        dir = if vol.kind == IsoKind::Udf {
            udf_find(vol, r, dir, comp)?
        } else {
            iso_find(r, dir.extent, dir.len as u32, comp)?
        };
    }
    Some(dir)
}

/// Resolve an absolute path. `\` and `/` both separate components.
pub fn resolve<R: VolumeRead>(vol: &IsoVolume, r: &R, path: &[u8]) -> Option<IsoFile> {
    let root = root_file(vol, r)?;
    resolve_from(vol, r, root, path)
}

/// Read file bytes at `pos`.
pub fn read_file<R: VolumeRead>(r: &R, file: &IsoFile, pos: u64, out: &mut [u8]) -> Option<usize> {
    if file.dir || pos >= file.len {
        return Some(0);
    }
    if file.udf_fe_lba != 0 {
        return read_udf_bytes(r, file, pos, out);
    }
    let want = out.len().min((file.len - pos) as usize);
    let base = u64::from(file.part)
        .checked_add(u64::from(file.extent))?
        .checked_mul(ISO_SECTOR)?
        .checked_add(pos)?;
    if !r.read_at(base, &mut out[..want]) {
        return None;
    }
    Some(want)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mem<'a>(&'a [u8]);
    impl VolumeRead for Mem<'_> {
        fn read_at(&self, off: u64, buf: &mut [u8]) -> bool {
            let at = off as usize;
            if at + buf.len() > self.0.len() {
                return false;
            }
            buf.copy_from_slice(&self.0[at..at + buf.len()]);
            true
        }
    }

    fn put_dirent(dir: &mut [u8], at: usize, name: &[u8], lba: u32, len: u32, is_dir: bool) -> usize {
        let nlen = name.len();
        let mut rec = 33 + nlen;
        if rec % 2 == 1 {
            rec += 1;
        }
        dir[at] = rec as u8;
        dir[at + 2..at + 6].copy_from_slice(&lba.to_le_bytes());
        dir[at + 10..at + 14].copy_from_slice(&len.to_le_bytes());
        dir[at + 25] = if is_dir { 2 } else { 0 };
        dir[at + 32] = nlen as u8;
        dir[at + 33..at + 33 + nlen].copy_from_slice(name);
        rec
    }

    fn iso_image() -> Vec<u8> {
        let mut img = vec![0u8; 32 * 2048];
        let pvd = 16 * 2048;
        img[pvd] = 1;
        img[pvd + 1..pvd + 6].copy_from_slice(b"CD001");
        img[pvd + 156] = 34;
        img[pvd + 158..pvd + 162].copy_from_slice(&20u32.to_le_bytes());
        img[pvd + 166..pvd + 170].copy_from_slice(&2048u32.to_le_bytes());
        let root = 20 * 2048;
        let mut n = 0;
        n += put_dirent(&mut img[root..root + 2048], n, &[0], 20, 2048, true);
        n += put_dirent(&mut img[root..root + 2048], n, b"EFI", 21, 2048, true);
        let efi = 21 * 2048;
        let mut m = 0;
        m += put_dirent(&mut img[efi..efi + 2048], m, &[0], 21, 2048, true);
        m += put_dirent(&mut img[efi..efi + 2048], m, b"MICROSOFT", 22, 2048, true);
        let ms = 22 * 2048;
        let mut k = 0;
        k += put_dirent(&mut img[ms..ms + 2048], k, &[0], 22, 2048, true);
        k += put_dirent(&mut img[ms..ms + 2048], k, b"BOOT", 23, 2048, true);
        let boot = 23 * 2048;
        let mut b = 0;
        b += put_dirent(&mut img[boot..boot + 2048], b, &[0], 23, 2048, true);
        b += put_dirent(&mut img[boot..boot + 2048], b, b"BCD;1", 24, 3000, false);
        for i in 0..3000 {
            img[24 * 2048 + i] = (i % 199) as u8;
        }
        n += put_dirent(&mut img[root..root + 2048], n, b"SOURCES", 26, 2048, true);
        let src = 26 * 2048;
        let mut s = 0;
        s += put_dirent(&mut img[src..src + 2048], s, &[0], 26, 2048, true);
        s += put_dirent(&mut img[src..src + 2048], s, b"BOOT.WIM;1", 27, 16, false);
        img[27 * 2048..27 * 2048 + 16].copy_from_slice(b"wim-bytes-here!!");
        img
    }

    #[test]
    fn iso9660_nested_case_and_missing() {
        let img = iso_image();
        let r = Mem(&img);
        let vol = mount_iso9660(&r).unwrap();
        let bcd = resolve(&vol, &r, b"\\EFI\\Microsoft\\Boot\\BCD").unwrap();
        assert!(!bcd.dir);
        assert_eq!(bcd.len, 3000);
        let mut buf = [0u8; 3000];
        assert_eq!(read_file(&r, &bcd, 0, &mut buf), Some(3000));
        assert_eq!(buf[0], 0);
        assert_eq!(buf[199], 0);
        let wim = resolve(&vol, &r, b"/sources/boot.wim").unwrap();
        let mut w = [0u8; 16];
        assert_eq!(read_file(&r, &wim, 0, &mut w), Some(16));
        assert_eq!(&w, b"wim-bytes-here!!");
        assert!(resolve(&vol, &r, b"\\EFI\\missing").is_none());
    }

    fn udf_image() -> Vec<u8> {
        let mut img = vec![0u8; 280 * 2048];
        // AVDP at 256: tag 2, main VDS at sector 257 length 2048.
        let avdp = 256 * 2048;
        img[avdp..avdp + 2].copy_from_slice(&2u16.to_le_bytes());
        img[avdp + 16..avdp + 20].copy_from_slice(&2048u32.to_le_bytes());
        img[avdp + 20..avdp + 24].copy_from_slice(&257u32.to_le_bytes());
        // Partition descriptor tag 5, start sector 260.
        let pd = 257 * 2048;
        img[pd..pd + 2].copy_from_slice(&5u16.to_le_bytes());
        img[pd + 188..pd + 192].copy_from_slice(&260u32.to_le_bytes());
        // Logical volume tag 6, FSD at lbn 0.
        let lvd = 258 * 2048;
        img[lvd..lvd + 2].copy_from_slice(&6u16.to_le_bytes());
        img[lvd + 252..lvd + 256].copy_from_slice(&0u32.to_le_bytes());
        let term = 259 * 2048;
        img[term..term + 2].copy_from_slice(&8u16.to_le_bytes());
        // FSD tag 256, root ICB lbn 1.
        let fsd = 260 * 2048;
        img[fsd..fsd + 2].copy_from_slice(&256u16.to_le_bytes());
        img[fsd + 404..fsd + 408].copy_from_slice(&1u32.to_le_bytes());
        // Root FE tag 261 at partition lbn 1 (sector 261), short AD to dir data lbn 2.
        let fe = 261 * 2048;
        img[fe..fe + 2].copy_from_slice(&261u16.to_le_bytes());
        img[fe + 0x22..fe + 0x24].copy_from_slice(&0u16.to_le_bytes());
        img[fe + 0x38..fe + 0x40].copy_from_slice(&2048u64.to_le_bytes());
        img[fe + 0xA8..fe + 0xAC].copy_from_slice(&0u32.to_le_bytes());
        img[fe + 0xAC..fe + 0xB0].copy_from_slice(&8u32.to_le_bytes());
        img[fe + 0xB0..fe + 0xB4].copy_from_slice(&2048u32.to_le_bytes());
        img[fe + 0xB4..fe + 0xB8].copy_from_slice(&2u32.to_le_bytes());
        img[fe + 27] = 4;
        // Directory data: one FID for BOOT.WIM pointing at ICB lbn 3.
        let dir = 262 * 2048;
        img[dir..dir + 2].copy_from_slice(&257u16.to_le_bytes());
        let name = b"BOOT.WIM";
        img[dir + 19] = (name.len() + 1) as u8;
        img[dir + 24..dir + 28].copy_from_slice(&3u32.to_le_bytes());
        img[dir + 38] = 8;
        img[dir + 39..dir + 39 + name.len()].copy_from_slice(name);
        // File FE inline.
        let file = 263 * 2048;
        img[file..file + 2].copy_from_slice(&261u16.to_le_bytes());
        img[file + 0x22..file + 0x24].copy_from_slice(&3u16.to_le_bytes());
        img[file + 0x38..file + 0x40].copy_from_slice(&4u64.to_le_bytes());
        img[file + 0xA8..file + 0xAC].copy_from_slice(&0u32.to_le_bytes());
        img[file + 0xAC..file + 0xB0].copy_from_slice(&4u32.to_le_bytes());
        img[file + 0xB0..file + 0xB4].copy_from_slice(b"udf!");
        img
    }

    #[test]
    fn udf_inline_file_and_case() {
        let img = udf_image();
        let r = Mem(&img);
        let vol = mount_udf(&r).expect("udf");
        let f = resolve(&vol, &r, b"\\boot.wim").expect("file");
        let mut buf = [0u8; 4];
        assert_eq!(read_file(&r, &f, 0, &mut buf), Some(4));
        assert_eq!(&buf, b"udf!");
        assert!(resolve(&vol, &r, b"\\nope").is_none());
    }

    fn put_fid(dir: &mut [u8], at: usize, name: &[u8], icb: u32, chars: u8) -> usize {
        let l_fi = name.len() + 1;
        let fid_len = 38 + l_fi;
        let pad = (4 - (fid_len % 4)) % 4;
        dir[at..at + 2].copy_from_slice(&257u16.to_le_bytes());
        dir[at + 18] = chars;
        dir[at + 19] = l_fi as u8;
        dir[at + 24..at + 28].copy_from_slice(&icb.to_le_bytes());
        dir[at + 38] = 8;
        dir[at + 39..at + 39 + name.len()].copy_from_slice(name);
        fid_len + pad
    }

    fn put_fe261(img: &mut [u8], sector: usize, flags: u16, len: u64, dir: bool, ad_lbn: u32, inline: &[u8]) {
        let fe = sector * 2048;
        img[fe..fe + 2].copy_from_slice(&261u16.to_le_bytes());
        img[fe + 0x22..fe + 0x24].copy_from_slice(&flags.to_le_bytes());
        img[fe + 0x38..fe + 0x40].copy_from_slice(&len.to_le_bytes());
        img[fe + 27] = if dir { 4 } else { 5 };
        if flags & 7 == 3 {
            img[fe + 0xA8..fe + 0xAC].copy_from_slice(&0u32.to_le_bytes());
            img[fe + 0xAC..fe + 0xB0].copy_from_slice(&(inline.len() as u32).to_le_bytes());
            img[fe + 0xB0..fe + 0xB0 + inline.len()].copy_from_slice(inline);
        } else {
            img[fe + 0xA8..fe + 0xAC].copy_from_slice(&0u32.to_le_bytes());
            img[fe + 0xAC..fe + 0xB0].copy_from_slice(&8u32.to_le_bytes());
            img[fe + 0xB0..fe + 0xB4].copy_from_slice(&2048u32.to_le_bytes());
            img[fe + 0xB4..fe + 0xB8].copy_from_slice(&ad_lbn.to_le_bytes());
        }
    }

    #[test]
    fn udf_extended_file_entry_and_skipped_fids() {
        let mut img = udf_image();
        // Replace the file ICB with a tag 266 Extended File Entry, inline "ext!".
        let file = 263 * 2048;
        img[file..file + 2048].fill(0);
        img[file..file + 2].copy_from_slice(&266u16.to_le_bytes());
        img[file + 0x22..file + 0x24].copy_from_slice(&3u16.to_le_bytes());
        img[file + 0x38..file + 0x40].copy_from_slice(&4u64.to_le_bytes());
        img[file + 27] = 5;
        img[file + 0xD0..file + 0xD4].copy_from_slice(&0u32.to_le_bytes());
        img[file + 0xD4..file + 0xD8].copy_from_slice(&4u32.to_le_bytes());
        img[file + 0xD8..file + 0xDC].copy_from_slice(b"ext!");
        // Deleted and parent FIDs sit in front of BOOT.WIM.
        let dir = 262 * 2048;
        img[dir..dir + 2048].fill(0);
        let mut at = 0;
        at += put_fid(&mut img[dir..dir + 2048], at, b"GONE", 9, 4);
        at += put_fid(&mut img[dir..dir + 2048], at, b"..", 1, 8);
        let _ = put_fid(&mut img[dir..dir + 2048], at, b"BOOT.WIM", 3, 0);
        let r = Mem(&img);
        let vol = mount_udf(&r).unwrap();
        assert!(resolve(&vol, &r, b"\\GONE").is_none());
        let f = resolve(&vol, &r, b"\\boot.wim").unwrap();
        let mut buf = [0u8; 4];
        assert_eq!(read_file(&r, &f, 0, &mut buf), Some(4));
        assert_eq!(&buf, b"ext!");
    }

    #[test]
    fn udf_inline_directory_nested_bcd() {
        let mut img = vec![0u8; 280 * 2048];
        let avdp = 256 * 2048;
        img[avdp..avdp + 2].copy_from_slice(&2u16.to_le_bytes());
        img[avdp + 16..avdp + 20].copy_from_slice(&2048u32.to_le_bytes());
        img[avdp + 20..avdp + 24].copy_from_slice(&257u32.to_le_bytes());
        let pd = 257 * 2048;
        img[pd..pd + 2].copy_from_slice(&5u16.to_le_bytes());
        img[pd + 188..pd + 192].copy_from_slice(&260u32.to_le_bytes());
        let lvd = 258 * 2048;
        img[lvd..lvd + 2].copy_from_slice(&6u16.to_le_bytes());
        img[259 * 2048..259 * 2048 + 2].copy_from_slice(&8u16.to_le_bytes());
        let fsd = 260 * 2048;
        img[fsd..fsd + 2].copy_from_slice(&256u16.to_le_bytes());
        img[fsd + 404..fsd + 408].copy_from_slice(&1u32.to_le_bytes());
        // Root directory is inline and holds EFI -> ICB 2.
        let mut root_fids = [0u8; 64];
        let n = put_fid(&mut root_fids, 0, b"EFI", 2, 2);
        put_fe261(&mut img, 261, 3, n as u64, true, 0, &root_fids[..n]);
        let mut efi_fids = [0u8; 64];
        let n = put_fid(&mut efi_fids, 0, b"MICROSOFT", 3, 2);
        put_fe261(&mut img, 262, 3, n as u64, true, 0, &efi_fids[..n]);
        let mut ms_fids = [0u8; 64];
        let n = put_fid(&mut ms_fids, 0, b"BOOT", 4, 2);
        put_fe261(&mut img, 263, 3, n as u64, true, 0, &ms_fids[..n]);
        let mut boot_fids = [0u8; 64];
        let n = put_fid(&mut boot_fids, 0, b"BCD", 5, 0);
        put_fe261(&mut img, 264, 3, n as u64, true, 0, &boot_fids[..n]);
        put_fe261(&mut img, 265, 3, 3, false, 0, b"bcd");
        let r = Mem(&img);
        let vol = mount_udf(&r).unwrap();
        let efi = resolve(&vol, &r, b"\\EFI").unwrap();
        let bcd = resolve_from(&vol, &r, efi, b"Microsoft\\Boot\\BCD").unwrap();
        let mut buf = [0u8; 3];
        assert_eq!(read_file(&r, &bcd, 0, &mut buf), Some(3));
        assert_eq!(&buf, b"bcd");
    }

    fn udf_shell() -> Vec<u8> {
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
        img
    }

    #[test]
    fn udf_two_extent_file_reads_across_boundary() {
        let mut img = udf_shell();
        let mut root = [0u8; 64];
        let n = put_fid(&mut root, 0, b"SPAN", 2, 0);
        put_fe261(&mut img, 261, 3, n as u64, true, 0, &root[..n]);
        let fe = 262 * 2048;
        img[fe..fe + 2].copy_from_slice(&261u16.to_le_bytes());
        img[fe + 0x22..fe + 0x24].copy_from_slice(&0u16.to_le_bytes());
        img[fe + 0x38..fe + 0x40].copy_from_slice(&8u64.to_le_bytes());
        img[fe + 27] = 5;
        img[fe + 0xAC..fe + 0xB0].copy_from_slice(&16u32.to_le_bytes());
        img[fe + 0xB0..fe + 0xB4].copy_from_slice(&4u32.to_le_bytes());
        img[fe + 0xB4..fe + 0xB8].copy_from_slice(&3u32.to_le_bytes());
        img[fe + 0xB8..fe + 0xBC].copy_from_slice(&4u32.to_le_bytes());
        img[fe + 0xBC..fe + 0xC0].copy_from_slice(&5u32.to_le_bytes());
        img[263 * 2048..263 * 2048 + 4].copy_from_slice(b"abcd");
        img[265 * 2048..265 * 2048 + 4].copy_from_slice(b"efgh");
        let r = Mem(&img);
        let vol = mount_udf(&r).unwrap();
        let f = resolve(&vol, &r, b"\\SPAN").unwrap();
        let mut buf = [0u8; 8];
        assert_eq!(read_file(&r, &f, 0, &mut buf), Some(8));
        assert_eq!(&buf, b"abcdefgh");
        // Same file described with long_ad.
        img[fe + 0x22..fe + 0x24].copy_from_slice(&1u16.to_le_bytes());
        img[fe + 0xAC..fe + 0xB0].copy_from_slice(&32u32.to_le_bytes());
        img[fe + 0xB0..fe + 0xD0].fill(0);
        img[fe + 0xB0..fe + 0xB4].copy_from_slice(&4u32.to_le_bytes());
        img[fe + 0xB4..fe + 0xB8].copy_from_slice(&3u32.to_le_bytes());
        img[fe + 0xC0..fe + 0xC4].copy_from_slice(&4u32.to_le_bytes());
        img[fe + 0xC4..fe + 0xC8].copy_from_slice(&5u32.to_le_bytes());
        let r = Mem(&img);
        let f = resolve(&vol, &r, b"\\SPAN").unwrap();
        assert_eq!(f.ad_kind, 1);
        assert_eq!(read_file(&r, &f, 2, &mut buf), Some(6));
        assert_eq!(&buf[..6], b"cdefgh");
    }

    #[test]
    fn udf_len_above_4gib_and_rejects_ext_ad() {
        let mut img = udf_shell();
        let mut root = [0u8; 64];
        let n = put_fid(&mut root, 0, b"BIG", 2, 0);
        put_fe261(&mut img, 261, 3, n as u64, true, 0, &root[..n]);
        put_fe261(&mut img, 262, 0, 5 * 1024 * 1024 * 1024, false, 3, &[]);
        let r = Mem(&img);
        let vol = mount_udf(&r).unwrap();
        let f = resolve(&vol, &r, b"\\BIG").unwrap();
        assert_eq!(f.len, 5 * 1024 * 1024 * 1024);
        img[262 * 2048 + 0x22..262 * 2048 + 0x24].copy_from_slice(&2u16.to_le_bytes());
        let r = Mem(&img);
        assert!(resolve(&vol, &r, b"\\BIG").is_none());
    }

    #[test]
    fn cs0_16bit_does_not_alias_ascii() {
        let mut img = udf_shell();
        let dir_fe = 261 * 2048;
        // Inline root FID: compression 16, char U+0141, not ASCII 'A'.
        let mut fid = [0u8; 44];
        fid[0..2].copy_from_slice(&257u16.to_le_bytes());
        fid[19] = 3;
        fid[24..28].copy_from_slice(&2u32.to_le_bytes());
        fid[38] = 16;
        fid[39] = 0x01;
        fid[40] = b'A';
        put_fe261(&mut img, 261, 3, 44, true, 0, &fid);
        put_fe261(&mut img, 262, 3, 1, false, 0, b"x");
        let r = Mem(&img);
        let vol = mount_udf(&r).unwrap();
        assert!(resolve(&vol, &r, b"\\A").is_none());
        assert!(resolve(&vol, &r, b"\\?").is_some());
        let _ = dir_fe;
    }
}
