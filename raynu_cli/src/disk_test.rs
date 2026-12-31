use super::*;
use crate::disk::{detect, Format};
use crate::tls::{hex, sha256};
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let mut p = std::env::temp_dir();
    p.push(format!(
        "raynu-c14-{}-{}-{name}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    p
}

fn pattern(size: usize) -> Vec<u8> {
    let mut v = vec![0u8; size];
    for i in (0..size).step_by(4096) {
        v[i] = 0xa5;
        if i + 1 < size {
            v[i + 1] = (i / 4096) as u8;
        }
    }
    v[size - 1] = 0x5a;
    v
}

fn hash(b: &[u8]) -> String {
    hex(&sha256(b))
}

fn decode(path: &std::path::Path, fmt: Format, size: u64) -> Vec<u8> {
    let mut out = vec![0u8; size as usize];
    let mut off = 0usize;
    while off < out.len() {
        let n = (out.len() - off).min(48 * 1024);
        match fmt {
            Format::Raw => crate::raw::read_at(path, off as u64, &mut out[off..off + n]).unwrap(),
            Format::Qcow2 => crate::qcow2::read_at(path, off as u64, &mut out[off..off + n]).unwrap(),
            Format::Vmdk => crate::vmdk::read_at(path, off as u64, &mut out[off..off + n]).unwrap(),
        }
        off += n;
    }
    out
}

#[test]
fn detect_magic_and_descriptor() {
    let raw_p = tmp("a.raw");
    std::fs::write(&raw_p, vec![0u8; 512]).unwrap();
    assert_eq!(detect(&raw_p).unwrap(), Format::Raw);

    let qcow = tmp("a.qcow2");
    let img = pattern(128 * 1024);
    crate::qcow2::write_from_reader(&qcow, img.len() as u64, |off, buf| {
        buf.copy_from_slice(&img[off as usize..off as usize + buf.len()]);
        Ok(())
    })
    .unwrap();
    assert_eq!(detect(&qcow).unwrap(), Format::Qcow2);

    let vmdk = tmp("a.vmdk");
    crate::vmdk::write_from_reader(&vmdk, img.len() as u64, |off, buf| {
        let start = off as usize;
        let end = (start + buf.len()).min(img.len());
        buf[..end - start].copy_from_slice(&img[start..end]);
        if end - start < buf.len() {
            buf[end - start..].fill(0);
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(detect(&vmdk).unwrap(), Format::Vmdk);

    let desc = tmp("a.desc");
    std::fs::write(&desc, "# Disk DescriptorFile\nversion=1\nRW 1024 FLAT \"x.raw\"\n").unwrap();
    assert_eq!(detect(&desc).unwrap(), Format::Vmdk);

    let _ = std::fs::remove_file(raw_p);
    let _ = std::fs::remove_file(qcow);
    let _ = std::fs::remove_file(vmdk);
    let _ = std::fs::remove_file(desc);
}

#[test]
fn qcow2_and_vmdk_round_trip_sparse_pattern() {
    let img = pattern(256 * 1024);
    let want = hash(&img);

    let qcow = tmp("rt.qcow2");
    crate::qcow2::write_from_reader(&qcow, img.len() as u64, |off, buf| {
        buf.copy_from_slice(&img[off as usize..off as usize + buf.len()]);
        Ok(())
    })
    .unwrap();
    let got = decode(&qcow, Format::Qcow2, img.len() as u64);
    assert_eq!(hash(&got), want);
    assert_eq!(got, img);

    let vmdk = tmp("rt.vmdk");
    crate::vmdk::write_from_reader(&vmdk, img.len() as u64, |off, buf| {
        let start = off as usize;
        buf.copy_from_slice(&img[start..start + buf.len()]);
        Ok(())
    })
    .unwrap();
    let got = decode(&vmdk, Format::Vmdk, img.len() as u64);
    assert_eq!(hash(&got), want);
    assert_eq!(got, img);

    let raw_p = tmp("rt.raw");
    std::fs::write(&raw_p, &img).unwrap();
    assert_eq!(hash(&decode(&raw_p, Format::Raw, img.len() as u64)), want);

    let _ = std::fs::remove_file(qcow);
    let _ = std::fs::remove_file(vmdk);
    let _ = std::fs::remove_file(raw_p);
}

#[test]
fn rejects_bad_magic_and_bounds() {
    let p = tmp("bad.qcow2");
    std::fs::write(&p, b"QFI\xfb\x00\x00\x00\x09").unwrap();
    assert!(crate::qcow2::virtual_size(&p).is_err());
    let p2 = tmp("short.raw");
    std::fs::write(&p2, [1u8; 100]).unwrap();
    assert!(crate::raw::virtual_size(&p2).is_err());
    let _ = std::fs::remove_file(p);
    let _ = std::fs::remove_file(p2);
}
