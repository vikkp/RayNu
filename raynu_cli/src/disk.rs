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
/// Export fetch size. Two of these fill one 64 KiB cluster or grain.
pub const EXPORT_CHUNK: usize = 32 * 1024;
const ZERO_MAX: u64 = 4 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;
const MIN_MIB: u64 = 64;
const CLUSTER: u64 = 64 * 1024;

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

/// Opens an import image once and keeps parsed tables in RAM.
pub enum ImageReader {
    Raw(raw::Reader),
    Qcow2(qcow2::Reader),
    Vmdk(vmdk::Reader),
}

impl ImageReader {
    pub fn open(path: &Path, fmt: Format) -> Result<Self> {
        Ok(match fmt {
            Format::Raw => Self::Raw(raw::Reader::open(path)?),
            Format::Qcow2 => Self::Qcow2(qcow2::Reader::open(path)?),
            Format::Vmdk => Self::Vmdk(vmdk::Reader::open(path)?),
        })
    }

    pub fn size(&self) -> u64 {
        match self {
            Self::Raw(r) => r.size(),
            Self::Qcow2(r) => r.size(),
            Self::Vmdk(r) => r.size(),
        }
    }

    pub fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()> {
        match self {
            Self::Raw(r) => r.read_at(off, buf),
            Self::Qcow2(r) => r.read_at(off, buf),
            Self::Vmdk(r) => r.read_at(off, buf),
        }
    }
}

/// Retry a keep-alive request after a dropped connection. Two retries.
fn send_retry(c: &KeepAliveSession<'_>, req: &Request) -> Result<crate::http::Response> {
    let mut last = None;
    for attempt in 0..=2 {
        match c.send(req) {
            Ok(r) => return Ok(r),
            Err(e) if e.is_transient() && attempt < 2 => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| Error::network("keep-alive retry exhausted")))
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
    let r = send_retry(c, &Request::get(&path))?;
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
    let r = send_retry(c, &req)?;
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
        let r = send_retry(c, &Request::post(&path))?;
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

fn fetch_span(
    c: &KeepAliveSession<'_>,
    off: u64,
    byte_off: u64,
    buf: &mut [u8],
    hasher: &mut Sha256,
) -> Result<bool> {
    let mut filled = 0usize;
    let mut all_zero = true;
    while filled < buf.len() {
        let n = (buf.len() - filled).min(EXPORT_CHUNK);
        let (chunk, zero) = get_chunk(c, off, byte_off + filled as u64, n)?;
        hasher.update(&chunk);
        if !zero {
            all_zero = false;
        }
        buf[filled..filled + n].copy_from_slice(&chunk);
        filled += n;
    }
    Ok(all_zero)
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
    match fmt {
        Format::Raw => {
            let mut file = File::create(out).map_err(|e| Error::general(e.to_string()))?;
            let mut done = 0u64;
            while done < size {
                let n = ((size - done) as usize).min(CHUNK);
                let n = n - (n % 512);
                if n == 0 {
                    break;
                }
                let (chunk, _) = get_chunk(c, off, done, n)?;
                hasher.update(&chunk);
                file.write_all(&chunk)
                    .map_err(|e| Error::general(e.to_string()))?;
                done += n as u64;
                if done == size || done % (4 * MIB) < CHUNK as u64 {
                    progress(stderr, done, size);
                }
            }
            file.flush().map_err(|e| Error::general(e.to_string()))?;
        }
        Format::Qcow2 => {
            qcow2::write_stream(Path::new(out), size, |cluster_off, buf| {
                let zero = fetch_span(c, off, cluster_off, buf, &mut hasher)?;
                if cluster_off + CLUSTER >= size || (cluster_off / CLUSTER) % 64 == 0 {
                    progress(stderr, (cluster_off + CLUSTER).min(size), size);
                }
                Ok(zero)
            })?;
        }
        Format::Vmdk => {
            vmdk::write_stream(Path::new(out), size, |grain_off, buf| {
                let zero = fetch_span(c, off, grain_off, buf, &mut hasher)?;
                if grain_off + CLUSTER >= size || (grain_off / CLUSTER) % 64 == 0 {
                    progress(stderr, (grain_off + CLUSTER).min(size), size);
                }
                Ok(zero)
            })?;
        }
    }
    let digest = hex(&{
        let d: [u8; 32] = hasher.finalize().into();
        d
    });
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
    let mut image = ImageReader::open(path, fmt)?;
    let virt = image.size();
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
    let mut zero_start: Option<u64> = None;
    let mut zero_len = 0u64;
    let flush_zeros = |c: &KeepAliveSession<'_>, start: &mut Option<u64>, len: &mut u64| -> Result<()> {
        if let Some(s) = start.take() {
            if *len > 0 {
                post_zero(c, off, s, *len)?;
            }
            *len = 0;
        }
        Ok(())
    };
    while pos < disk_bytes {
        let n = ((disk_bytes - pos) as usize).min(CHUNK);
        if pos < virt {
            let take = ((virt - pos) as usize).min(n);
            image.read_at(pos, &mut buf[..take])?;
            hasher.update(&buf[..take]);
            if take < n {
                buf[take..n].fill(0);
            }
        } else {
            buf[..n].fill(0);
        }
        if buf[..n].iter().all(|&b| b == 0) {
            if zero_start.is_none() {
                zero_start = Some(pos);
            }
            zero_len += n as u64;
            if zero_len >= ZERO_MAX {
                flush_zeros(c, &mut zero_start, &mut zero_len)?;
            }
        } else {
            flush_zeros(c, &mut zero_start, &mut zero_len)?;
            post_chunk(c, off, pos, &buf[..n])?;
        }
        pos += n as u64;
        if pos == disk_bytes || pos % (4 * MIB) < CHUNK as u64 {
            progress(stderr, pos.min(virt), virt);
        }
    }
    flush_zeros(c, &mut zero_start, &mut zero_len)?;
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
        let body = Json::object().with("off", off).with("name", name).compact();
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
