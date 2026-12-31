//! `raynu disk export` / `raynu disk import` (ADR-021 C14).

use crate::cli::Invocation;
use crate::error::{Error, Result};
use crate::http::{Client, KeepAliveSession, Request};
use crate::json::Json;
use crate::tls::hex;
use crate::{qcow2, raw, vmdk};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

pub const CHUNK: usize = 48 * 1024;
const ZERO_MAX: u64 = 4 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;
const MIN_MIB: u64 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Raw,
    Qcow2,
    Vmdk,
}

impl Format {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "raw" => Ok(Self::Raw),
            "qcow2" => Ok(Self::Qcow2),
            "vmdk" => Ok(Self::Vmdk),
            _ => Err(Error::usage("format must be raw, qcow2, or vmdk")),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Qcow2 => "qcow2",
            Self::Vmdk => "vmdk",
        }
    }
}

pub fn detect(path: &Path) -> Result<Format> {
    let mut f = File::open(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
    let mut head = [0u8; 512];
    let n = f.read(&mut head).map_err(|e| Error::general(e.to_string()))?;
    if qcow2::is_qcow2(&head[..n]) {
        return Ok(Format::Qcow2);
    }
    if vmdk::is_sparse(&head[..n]) || vmdk::is_descriptor(&head[..n]) {
        return Ok(Format::Vmdk);
    }
    Ok(Format::Raw)
}

fn virtual_size(path: &Path, fmt: Format) -> Result<u64> {
    match fmt {
        Format::Raw => raw::virtual_size(path),
        Format::Qcow2 => qcow2::virtual_size(path),
        Format::Vmdk => vmdk::virtual_size(path),
    }
}

fn read_image(path: &Path, fmt: Format, off: u64, buf: &mut [u8]) -> Result<()> {
    match fmt {
        Format::Raw => raw::read_at(path, off, buf),
        Format::Qcow2 => qcow2::read_at(path, off, buf),
        Format::Vmdk => vmdk::read_at(path, off, buf),
    }
}

fn disk_bytes(c: &KeepAliveSession<'_>, off: u64) -> Result<u64> {
    let r = c.send(&Request::get("/perc/disks"))?;
    if r.status == 401 {
        return Err(Error::auth("unauthorized; run `raynu login`"));
    }
    if !r.is_success() {
        return Err(Error::api(format!("GET /perc/disks failed: HTTP {}", r.status)));
    }
    let j = Json::parse_bytes(&r.body)?;
    let disks = j
        .get("disks")
        .and_then(Json::as_array)
        .ok_or_else(|| Error::general("GET /perc/disks missing disks"))?;
    for d in disks {
        if d.u64_of("off") == Some(off) {
            return d
                .u64_of("bytes")
                .ok_or_else(|| Error::general("disk row missing bytes"));
        }
    }
    Err(Error::api(format!("disk {off} not found")))
}

fn get_chunk(c: &KeepAliveSession<'_>, off: u64, byte_off: u64, len: usize) -> Result<(Vec<u8>, bool)> {
    let path = format!("/perc/disks/{off}/chunk/{byte_off}/{len}");
    let r = c.send(&Request::get(&path))?;
    if r.status == 401 {
        return Err(Error::auth("unauthorized; run `raynu login`"));
    }
    if r.status == 404 {
        return Err(Error::api(format!("disk {off} not found")));
    }
    if r.status == 409 {
        return Err(Error::api(format!(
            "export refused: {}",
            String::from_utf8_lossy(&r.body)
        )));
    }
    if !r.is_success() {
        return Err(Error::api(format!("GET {path} failed: HTTP {}", r.status)));
    }
    if r.body.len() != len {
        return Err(Error::general("chunk length mismatch"));
    }
    let zero = r.header("x-raynu-zero") == Some("1");
    Ok((r.body, zero))
}

fn post_chunk(c: &KeepAliveSession<'_>, off: u64, byte_off: u64, body: &[u8]) -> Result<()> {
    let path = format!("/perc/disks/{off}/chunk/{byte_off}");
    let req = Request::post(&path).body("application/octet-stream", body.to_vec());
    let r = c.send(&req)?;
    if !r.is_success() {
        return Err(Error::api(format!(
            "POST {path} failed: HTTP {} {}",
            r.status,
            String::from_utf8_lossy(&r.body)
        )));
    }
    Ok(())
}

fn post_zero(c: &KeepAliveSession<'_>, off: u64, byte_off: u64, len: u64) -> Result<()> {
    let mut done = 0u64;
    while done < len {
        let n = (len - done).min(ZERO_MAX);
        let path = format!("/perc/disks/{off}/zero/{}/{n}", byte_off + done);
        let r = c.send(&Request::post(&path))?;
        if !r.is_success() {
            return Err(Error::api(format!(
                "POST {path} failed: HTTP {} {}",
                r.status,
                String::from_utf8_lossy(&r.body)
            )));
        }
        done += n;
    }
    Ok(())
}

fn carve(c: &KeepAliveSession<'_>, mib: u64) -> Result<(u64, u64)> {
    let path = format!("/perc/disks/create/{mib}");
    let r = c.send(&Request::post(&path))?;
    if !r.is_success() {
        return Err(Error::api(format!(
            "POST {path} failed: HTTP {} {}",
            r.status,
            String::from_utf8_lossy(&r.body)
        )));
    }
    let j = Json::parse_bytes(&r.body)?;
    let off = j
        .u64_of("off")
        .ok_or_else(|| Error::general("carve reply missing off"))?;
    let bytes = j.u64_of("bytes").unwrap_or(mib * MIB);
    Ok((off, bytes))
}

fn progress(err: &mut dyn Write, done: u64, total: u64) {
    let _ = writeln!(err, "  {done}/{total} bytes");
}

pub fn export_disk(
    c: &Client,
    inv: &Invocation,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<()> {
    let off: u64 = inv
        .arg(0)
        .parse()
        .map_err(|_| Error::usage("disk offset must be an integer"))?;
    let out = inv
        .flag("out")
        .ok_or_else(|| Error::usage("disk export needs --out <file>"))?;
    let fmt = Format::parse(inv.flag("format").unwrap_or("raw"))?;
    let session = c.keep_alive();
    let c = &session;
    let size = disk_bytes(c, off)?;
    let mut hasher = Sha256::new();
    let mut done = 0u64;
    let mut raw_bytes = Vec::with_capacity(size as usize);
    while done < size {
        let n = ((size - done) as usize).min(CHUNK);
        let n = n - (n % 512);
        if n == 0 {
            break;
        }
        let (chunk, _zero) = get_chunk(c, off, done, n)?;
        hasher.update(&chunk);
        raw_bytes.extend_from_slice(&chunk);
        done += n as u64;
        if done == size || done % (4 * MIB) < CHUNK as u64 {
            progress(stderr, done, size);
        }
    }
    let digest = hex(&{
        let d: [u8; 32] = hasher.finalize().into();
        d
    });
    match fmt {
        Format::Raw => {
            std::fs::write(out, &raw_bytes).map_err(|e| Error::general(e.to_string()))?;
        }
        Format::Qcow2 => {
            qcow2::write_from_reader(Path::new(out), size, |cluster_off, buf| {
                let start = cluster_off as usize;
                buf.copy_from_slice(&raw_bytes[start..start + buf.len()]);
                Ok(())
            })?;
        }
        Format::Vmdk => {
            vmdk::write_from_reader(Path::new(out), size, |grain_off, buf| {
                let start = grain_off as usize;
                let end = (start + buf.len()).min(raw_bytes.len());
                buf[..end - start].copy_from_slice(&raw_bytes[start..end]);
                if end - start < buf.len() {
                    buf[end - start..].fill(0);
                }
                Ok(())
            })?;
        }
    }
    if inv.global.json {
        let j = Json::object()
            .with("ok", true)
            .with("off", off)
            .with("bytes", size)
            .with("format", fmt.as_str())
            .with("out", out)
            .with("sha256", digest.clone());
        writeln!(stdout, "{}", j.compact()).map_err(|e| Error::general(e.to_string()))?;
    } else {
        writeln!(
            stdout,
            "exported disk {off} ({size} bytes) as {} to {out}\nsha256 {digest}",
            fmt.as_str()
        )
        .map_err(|e| Error::general(e.to_string()))?;
    }
    Ok(())
}

pub fn import_disk(
    c: &Client,
    inv: &Invocation,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<()> {
    let file = inv.arg(0);
    let path = Path::new(file);
    let fmt = match inv.flag("format").unwrap_or("auto") {
        "auto" => detect(path)?,
        other => Format::parse(other)?,
    };
    let virt = virtual_size(path, fmt)?;
    let session = c.keep_alive();
    let c = &session;
    let (off, disk_bytes) = if let Some(existing) = inv.flag("off") {
        let off: u64 = existing
            .parse()
            .map_err(|_| Error::usage("--off must be an integer"))?;
        let bytes = disk_bytes(c, off)?;
        if virt > bytes {
            return Err(Error::general(format!(
                "image is {virt} bytes; disk {off} is {bytes} bytes"
            )));
        }
        (off, bytes)
    } else {
        let mib = virt.div_ceil(MIB).max(MIN_MIB);
        carve(c, mib)?
    };

    let mut hasher = Sha256::new();
    let mut pos = 0u64;
    let mut buf = vec![0u8; CHUNK];
    while pos < disk_bytes {
        let n = ((disk_bytes - pos) as usize).min(CHUNK);
        if pos < virt {
            let take = ((virt - pos) as usize).min(n);
            read_image(path, fmt, pos, &mut buf[..take])?;
            hasher.update(&buf[..take]);
            if take < n {
                buf[take..n].fill(0);
            }
        } else {
            buf[..n].fill(0);
        }
        if buf[..n].iter().all(|&b| b == 0) {
            post_zero(c, off, pos, n as u64)?;
        } else {
            post_chunk(c, off, pos, &buf[..n])?;
        }
        pos += n as u64;
        if pos == disk_bytes || pos % (4 * MIB) < CHUNK as u64 {
            progress(stderr, pos.min(virt), virt);
        }
    }
    let digest = hex(&{
        let d: [u8; 32] = hasher.finalize().into();
        d
    });
    let r = c.send(&Request::post(format!("/perc/disks/{off}/flush")))?;
    if !r.is_success() {
        return Err(Error::api(format!(
            "flush failed: HTTP {} {}",
            r.status,
            String::from_utf8_lossy(&r.body)
        )));
    }
    if let Some(name) = inv.flag("name") {
        let body = format!("{{\"off\":{off},\"name\":\"{name}\"}}");
        let r = c.send(&Request::post("/perc/guests/name").body("application/json", body))?;
        if !r.is_success() {
            return Err(Error::api(format!(
                "name failed: HTTP {} {}",
                r.status,
                String::from_utf8_lossy(&r.body)
            )));
        }
    }
    if inv.global.json {
        let j = Json::object()
            .with("ok", true)
            .with("off", off)
            .with("bytes", virt)
            .with("format", fmt.as_str())
            .with("sha256", digest.clone());
        writeln!(stdout, "{}", j.compact()).map_err(|e| Error::general(e.to_string()))?;
    } else {
        writeln!(
            stdout,
            "imported {file} as {} onto disk {off}\nsha256 {digest}",
            fmt.as_str()
        )
        .map_err(|e| Error::general(e.to_string()))?;
    }
    Ok(())
}
