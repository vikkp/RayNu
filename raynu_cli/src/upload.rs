//! Chunked uploads for the ISO library and firmware updates.

use crate::error::{Error, Result};
use crate::http::{Request, Response};
use crate::json::Json;
use crate::tls::hex;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, Instant};

/// `LIBRARY_HTTP_CHUNK` in `mgmt/iso_library.rs`.
pub const CHUNK: usize = 64 * 1024;
/// `SLOT_BYTES` in `mgmt/fw_update.rs`.
pub const SLOT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_RETRIES: u32 = 3;
const OCTET: &str = "application/octet-stream";

/// Sends a request and turns rejections into errors.
pub trait Api {
    fn call(&self, req: &Request) -> Result<Response>;
}

/// Opens a persistent connection for a run of upload requests.
pub trait Sessions {
    /// An `Api` that reuses one connection until it is dropped.
    fn keep_alive(&self) -> Box<dyn Api + '_>;
}

/// Same filter the firmware applies to `X-Raynu-Filename`.
pub fn sanitize_name(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name);
    base.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(64)
        .collect()
}

pub fn sha256_stream(r: &mut dyn Read) -> std::io::Result<[u8; 32]> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return Ok(h.finalize().into()),
            Ok(n) => h.update(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

struct Progress<'a> {
    out: &'a mut dyn Write,
    label: &'static str,
    total: u64,
    last: Option<(u64, Instant)>,
}

impl Progress<'_> {
    fn show(&mut self, done: u64) {
        let pct = (u128::from(done) * 100 / u128::from(self.total.max(1))) as u64;
        // One line per 10%, or every 10 s on a slow transfer.
        let step = pct / 10;
        if let Some((prev, at)) = self.last {
            if prev == step && at.elapsed() < Duration::from_secs(10) {
                return;
            }
        }
        self.last = Some((step, Instant::now()));
        let _ = writeln!(
            self.out,
            "{}: {pct:3}% ({done}/{} bytes)",
            self.label, self.total
        );
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibStatus {
    pub state: String,
    pub name: String,
    pub received: u64,
    pub total: u64,
    pub sha256: String,
}

impl LibStatus {
    pub fn from_json(j: &Json) -> Result<Self> {
        let bad = || Error::general("unexpected /perc/library/status response");
        let state = j.str_of("state").ok_or_else(bad)?;
        if !matches!(state, "none" | "partial" | "ready") {
            return Err(bad());
        }
        Ok(Self {
            state: state.into(),
            name: j.str_of("name").unwrap_or("").into(),
            received: j.u64_of("received").ok_or_else(bad)?,
            total: j.u64_of("total").ok_or_else(bad)?,
            sha256: j.str_of("sha256").unwrap_or("").to_ascii_lowercase(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsoMode {
    Auto,
    Resume,
    Force,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    Start,
    ResumeAt(u64),
    ClearFirst,
    AlreadyPresent,
}

pub fn plan(st: &LibStatus, name: &str, total: u64, sha: &str, mode: IsoMode) -> Result<Plan> {
    let held = if st.name.is_empty() {
        "<unnamed>"
    } else {
        &st.name
    };
    match (st.state.as_str(), mode) {
        ("none", IsoMode::Resume) => Err(Error::general(
            "nothing to resume: the ISO library is empty",
        )),
        ("none", _) => Ok(Plan::Start),
        (_, IsoMode::Force) => Ok(Plan::ClearFirst),
        ("partial", _) => {
            let same_size = st.total == total && st.received < total;
            if same_size && (mode == IsoMode::Resume || st.name == name) {
                return Ok(Plan::ResumeAt(st.received));
            }
            Err(Error::general(format!(
                "the ISO library holds a partial upload of {held} ({}/{} bytes); pass --force to replace it{}",
                st.received,
                st.total,
                if same_size { " or --resume to continue it" } else { "" }
            )))
        }
        _ if st.total == total && st.sha256 == sha => Ok(Plan::AlreadyPresent),
        _ => Err(Error::general(format!(
            "the ISO library already holds {held} ({} bytes); pass --force to replace it",
            st.total
        ))),
    }
}

fn status(api: &dyn Api) -> Result<(LibStatus, Response)> {
    let r = api.call(&Request::get("/perc/library/status"))?;
    Ok((LibStatus::from_json(&r.json()?)?, r))
}

fn verify(local: &str, remote: Option<&str>) -> Result<()> {
    match remote {
        Some(r) if r.eq_ignore_ascii_case(local) => Ok(()),
        Some(r) if !r.is_empty() => Err(Error::general(format!(
            "SHA-256 mismatch after upload: local {local}, server {}",
            crate::render::clean(r)
        ))),
        _ => Err(Error::general(
            "server did not report a SHA-256 for the uploaded ISO",
        )),
    }
}

fn open(path: &str) -> Result<(File, u64)> {
    let f = File::open(path).map_err(|e| Error::io(format!("cannot open {path}"), e))?;
    let m = f
        .metadata()
        .map_err(|e| Error::io(format!("cannot stat {path}"), e))?;
    if !m.is_file() {
        return Err(Error::general(format!("{path} is not a regular file")));
    }
    Ok((f, m.len()))
}

pub struct IsoUpload<'a> {
    pub path: &'a str,
    pub name: Option<&'a str>,
    pub mode: IsoMode,
    pub backoff: Duration,
}

pub fn upload_iso(api: &dyn Sessions, up: &IsoUpload<'_>, err: &mut dyn Write) -> Result<Response> {
    let path = up.path;
    let (mut file, total) = open(path)?;
    if total == 0 {
        return Err(Error::general(format!("{path} is empty")));
    }
    if total % 512 != 0 {
        return Err(Error::general(format!(
            "{path} is {total} bytes; the ISO library requires a multiple of 512"
        )));
    }
    let raw_name = match up.name {
        Some(n) => n.to_string(),
        None => Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    let name = sanitize_name(&raw_name);
    if name.is_empty() {
        return Err(Error::usage(
            "ISO name needs at least one of [A-Za-z0-9._-]; pass --name",
        ));
    }
    let io = |e| Error::io(format!("cannot read {path}"), e);

    // One TLS handshake for the status query and every chunk. The firmware
    // holds upload connections open (`mgmt/host_nic_listen.rs`).
    let session = api.keep_alive();
    let api = &*session;
    let (st, st_resp) = status(api)?;
    let sha = hex(&sha256_stream(&mut file).map_err(io)?);
    let mut off = match plan(&st, &name, total, &sha, up.mode)? {
        Plan::Start => 0,
        Plan::ResumeAt(o) => {
            let _ = writeln!(err, "resuming upload of {name} at byte {o}");
            o
        }
        Plan::ClearFirst => {
            let _ = writeln!(err, "clearing the ISO library");
            api.call(&Request::post("/perc/library/clear"))?;
            0
        }
        Plan::AlreadyPresent => {
            let _ = writeln!(err, "{name} is already in the ISO library (sha256 {sha})");
            return Ok(st_resp);
        }
    };

    let mut buf = vec![0u8; CHUNK];
    let mut failures = 0u32;
    let mut progress = Progress {
        out: err,
        label: "iso upload",
        total,
        last: None,
    };
    progress.show(off);
    loop {
        let n = (total - off).min(CHUNK as u64) as usize;
        file.seek(SeekFrom::Start(off)).map_err(io)?;
        file.read_exact(&mut buf[..n]).map_err(io)?;
        let req = Request::post(format!("/perc/library/{off}/{total}"))
            .header("X-Raynu-Filename", &name)
            .body(OCTET, &buf[..n]);
        let mut failure = match api.call(&req) {
            Ok(resp) => {
                let j = resp.json()?;
                let got = j
                    .u64_of("received")
                    .filter(|g| *g >= off + n as u64 && *g <= total)
                    .ok_or_else(|| Error::general("server reported unexpected upload progress"))?;
                off = got;
                failures = 0;
                progress.show(off);
                if off == total {
                    if j.bool_of("done") != Some(true) {
                        return Err(Error::general("server did not mark the upload done"));
                    }
                    verify(&sha, j.str_of("sha256"))?;
                    let _ = writeln!(progress.out, "verified sha256 {sha}");
                    return Ok(resp);
                }
                continue;
            }
            Err(e) if e.is_transient() => e,
            Err(e) => return Err(e),
        };
        // The chunk may or may not have landed; ask where the server is.
        loop {
            if failures == MAX_RETRIES {
                return Err(Error::network(format!(
                    "upload failed after {MAX_RETRIES} retries: {}; rerun the command to resume",
                    failure.msg
                )));
            }
            failures += 1;
            let _ = writeln!(
                progress.out,
                "{}; retry {failures}/{MAX_RETRIES}",
                failure.msg
            );
            std::thread::sleep(up.backoff * failures);
            match status(api) {
                Ok((st, resp)) => {
                    match st.state.as_str() {
                        "none" if off == 0 => {}
                        "partial" if st.total == total && st.received <= total => {
                            if st.received > off {
                                failures = 0;
                            }
                            off = st.received;
                            if off == total {
                                return Err(Error::general(
                                    "server reported inconsistent upload state",
                                ));
                            }
                        }
                        "ready" if st.total == total => {
                            verify(&sha, Some(&st.sha256))?;
                            progress.show(total);
                            let _ = writeln!(progress.out, "verified sha256 {sha}");
                            return Ok(resp);
                        }
                        _ => {
                            return Err(Error::general("the ISO library changed during the upload"))
                        }
                    }
                    break;
                }
                Err(e) if e.is_transient() => failure = e,
                Err(e) => return Err(e),
            }
        }
    }
}

/// Same checks as `mgmt/fw_update.rs`, run before anything is sent.
pub fn load_firmware(path: &str) -> Result<Vec<u8>> {
    let (file, len) = open(path)?;
    if len == 0 {
        return Err(Error::general(format!("{path} is empty")));
    }
    if len > SLOT_BYTES {
        return Err(Error::general(format!(
            "{path} is {len} bytes; firmware slots hold at most {SLOT_BYTES} bytes (8 MiB)"
        )));
    }
    let mut img = Vec::with_capacity(len as usize);
    file.take(SLOT_BYTES + 1)
        .read_to_end(&mut img)
        .map_err(|e| Error::io(format!("cannot read {path}"), e))?;
    if img.len() as u64 > SLOT_BYTES {
        return Err(Error::general(format!(
            "{path} grew past 8 MiB while reading"
        )));
    }
    if !img.starts_with(b"MZ") {
        return Err(Error::general(format!(
            "{path} is not a PE image (missing MZ header)"
        )));
    }
    let pe_ok = img.len() >= 0x40 && {
        let e = u32::from_le_bytes([img[0x3c], img[0x3d], img[0x3e], img[0x3f]]) as usize;
        img.get(e..e.saturating_add(4)) == Some(b"PE\0\0")
    };
    if !pe_ok {
        return Err(Error::general(format!(
            "{path} is not a PE image (missing PE signature)"
        )));
    }
    Ok(img)
}

pub fn upload_firmware(
    api: &dyn Sessions,
    img: &[u8],
    backoff: Duration,
    err: &mut dyn Write,
) -> Result<Response> {
    let total = img.len();
    if total == 0 {
        return Err(Error::general("empty firmware image"));
    }
    let session = api.keep_alive();
    let mut progress = Progress {
        out: err,
        label: "firmware upload",
        total: total as u64,
        last: None,
    };
    let mut restarts = 0u32;
    'attempt: loop {
        let mut off = 0;
        loop {
            let end = (off + CHUNK).min(total);
            let req = Request::post(format!("/host/update/chunk/{off}/{total}"))
                .body(OCTET, &img[off..end]);
            match session.call(&req) {
                Ok(resp) => {
                    progress.show(end as u64);
                    if end == total {
                        return Ok(resp);
                    }
                    off = end;
                }
                // `accept_chunk` only takes the next offset and reports no
                // progress, so a lost reply is recovered by starting over.
                // Offset 0 discards whatever was staged.
                Err(e) if e.is_transient() => {
                    if restarts == MAX_RETRIES {
                        return Err(Error::network(format!(
                            "firmware upload failed after {MAX_RETRIES} retries: {}; check `raynu host update status` and rerun the command",
                            e.msg
                        )));
                    }
                    restarts += 1;
                    let _ = writeln!(
                        progress.out,
                        "{}; restarting firmware upload, retry {restarts}/{MAX_RETRIES}",
                        e.msg
                    );
                    std::thread::sleep(backoff * restarts);
                    progress.last = None;
                    continue 'attempt;
                }
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(state: &str, name: &str, received: u64, total: u64, sha: &str) -> LibStatus {
        LibStatus {
            state: state.into(),
            name: name.into(),
            received,
            total,
            sha256: sha.into(),
        }
    }

    #[test]
    fn names() {
        assert_eq!(sanitize_name("dir/My ISO (1).iso"), "MyISO1.iso");
        assert_eq!(sanitize_name("a\r\nX: y"), "aXy");
        assert_eq!(sanitize_name(&"a".repeat(100)).len(), 64);
    }

    #[test]
    fn plans() {
        use IsoMode::*;
        let none = st("none", "", 0, 0, "");
        let part = st("partial", "a.iso", 512, 1024, "");
        let ready = st("ready", "a.iso", 1024, 1024, "aa");
        assert_eq!(plan(&none, "a.iso", 1024, "aa", Auto).unwrap(), Plan::Start);
        assert!(plan(&none, "a.iso", 1024, "aa", Resume).is_err());
        assert_eq!(
            plan(&part, "a.iso", 1024, "aa", Auto).unwrap(),
            Plan::ResumeAt(512)
        );
        assert!(plan(&part, "b.iso", 1024, "aa", Auto).is_err());
        assert_eq!(
            plan(&part, "b.iso", 1024, "aa", Resume).unwrap(),
            Plan::ResumeAt(512)
        );
        assert!(plan(&part, "a.iso", 2048, "aa", Resume).is_err());
        assert_eq!(
            plan(&part, "a.iso", 1024, "aa", Force).unwrap(),
            Plan::ClearFirst
        );
        assert_eq!(
            plan(&ready, "a.iso", 1024, "aa", Auto).unwrap(),
            Plan::AlreadyPresent
        );
        assert!(plan(&ready, "a.iso", 1024, "bb", Auto).is_err());
        assert_eq!(
            plan(&ready, "a.iso", 1024, "bb", Force).unwrap(),
            Plan::ClearFirst
        );
    }

    #[test]
    fn streaming_hash() {
        let data = vec![7u8; 600_000];
        assert_eq!(
            sha256_stream(&mut &data[..]).unwrap(),
            crate::tls::sha256(&data)
        );
    }
}
