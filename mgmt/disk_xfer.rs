//! C14 chunked guest-disk transfer (ADR-021).
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests. Host/CI never print an iron marker.
//!
//! `GET`/`POST` 48 KiB chunks, sparse zero, and flush. The 48 KiB scratch
//! lives in all-zero `.bss`. PercLock is taken only inside `perc_spare_*`.
//! This module holds no leaf lock across that call.

use crate::mgmt::api::RestMethod;

/// Largest chunk that still fits in `HTTP_RESPONSE_CAP` with headers.
pub const CHUNK_MAX: usize = 48 * 1024;
/// Smallest aligned transfer.
pub const CHUNK_MIN: usize = 512;
/// Largest sparse-zero span per call.
pub const ZERO_MAX: u64 = 4 * 1024 * 1024;

const SECTOR: u64 = 512;

/// 48 KiB I/O scratch. All-zero so it stays in `.bss`.
static mut XFER_BUF: [u8; CHUNK_MAX] = [0; CHUNK_MAX];
/// Zero-fill source for sparse imports. All-zero `.bss`.
static mut ZERO_BUF: [u8; CHUNK_MAX] = [0; CHUNK_MAX];

/// OpenAPI path templates. Firmware matches the concrete forms.
pub const CHUNK_GET_PATH: &str = "/perc/disks/{off}/chunk/{byte_off}/{len}";
pub const CHUNK_PUT_PATH: &str = "/perc/disks/{off}/chunk/{byte_off}";
pub const ZERO_PATH: &str = "/perc/disks/{off}/zero/{byte_off}/{len}";
pub const FLUSH_PATH: &str = "/perc/disks/{off}/flush";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    GetChunk { off: u64, byte_off: u64, len: u64 },
    PutChunk { off: u64, byte_off: u64 },
    Zero { off: u64, byte_off: u64, len: u64 },
    Flush { off: u64 },
}

/// True when `path` is one of the four C14 routes.
pub fn is_xfer_path(path: &str) -> bool {
    parse_kind_path(path).is_some()
}

fn parse_u64(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 20 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn looks_like_xfer(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/perc/disks/") else {
        return false;
    };
    let Some((_, tail)) = rest.split_once('/') else {
        return false;
    };
    tail == "flush" || tail.starts_with("chunk/") || tail.starts_with("zero/")
}

fn parse_kind_path(path: &str) -> Option<Kind> {
    if !looks_like_xfer(path) {
        return None;
    }
    let rest = path.strip_prefix("/perc/disks/")?;
    let (off_s, tail) = rest.split_once('/')?;
    let off = parse_u64(off_s).unwrap_or(0);
    if tail == "flush" {
        return Some(Kind::Flush { off });
    }
    if let Some(rest) = tail.strip_prefix("chunk/") {
        if let Some((byte_s, len_s)) = rest.split_once('/') {
            return Some(Kind::GetChunk {
                off,
                byte_off: parse_u64(byte_s).unwrap_or(u64::MAX),
                len: parse_u64(len_s).unwrap_or(0),
            });
        }
        return Some(Kind::PutChunk {
            off,
            byte_off: parse_u64(rest).unwrap_or(u64::MAX),
        });
    }
    if let Some(rest) = tail.strip_prefix("zero/") {
        let (byte_s, len_s) = rest.split_once('/').unwrap_or((rest, ""));
        return Some(Kind::Zero {
            off,
            byte_off: parse_u64(byte_s).unwrap_or(u64::MAX),
            len: parse_u64(len_s).unwrap_or(0),
        });
    }
    None
}

fn aligned(v: u64) -> bool {
    v % SECTOR == 0
}

fn paused(off: u64) -> bool {
    for slot in 0..crate::guest::slot::MAX_GUESTS {
        if !crate::guest::slot::is_on(slot) {
            continue;
        }
        let hit = crate::guest::slot::with_slot(slot, || {
            crate::mgmt::perc_boot_choice::armed_tail().is_some_and(|(o, _)| o == off)
        });
        if hit && crate::mgmt::guest_pause::frozen(slot) {
            return true;
        }
    }
    false
}

fn export_guard(off: u64) -> Result<u64, (u16, &'static str)> {
    if crate::mgmt::thin_store::is_thin(off) {
        return Err((409, "thin"));
    }
    if crate::mgmt::backup::is_busy(off) {
        return Err((409, "backing_up"));
    }
    if crate::mgmt::nfs_store::is_busy_disk(off) {
        return Err((409, "nfs_busy"));
    }
    if crate::mgmt::iscsi_store::is_busy_disk(off) {
        return Err((409, "iscsi_busy"));
    }
    let Some(bytes) = crate::mgmt::disk_store::disk_size(off) else {
        return Err((404, "nodisk"));
    };
    if paused(off) {
        return Err((409, "paused"));
    }
    if crate::mgmt::disk_store::busy(off) {
        return Err((409, "running"));
    }
    if crate::mgmt::disk_clone::is_busy(off) || crate::mgmt::disk_store::is_cloning_extent(off) {
        return Err((409, "cloning"));
    }
    if crate::mgmt::guest_snap::is_busy(off) {
        return Err((409, "snapshotting"));
    }
    Ok(bytes)
}

fn import_guard(off: u64) -> Result<u64, (u16, &'static str)> {
    let bytes = export_guard(off)?;
    if crate::mgmt::disk_store::is_template(off) {
        return Err((409, "template"));
    }
    Ok(bytes)
}

fn range_ok(byte_off: u64, len: u64, disk_bytes: u64, min: u64, max: u64) -> bool {
    aligned(byte_off)
        && aligned(len)
        && len >= min
        && len <= max
        && byte_off
            .checked_add(len)
            .is_some_and(|end| end <= disk_bytes)
}

fn xfer_buf() -> &'static mut [u8; CHUNK_MAX] {
    // SAFETY: coexist HTTP is one request at a time. PercLock is not held.
    unsafe { &mut *core::ptr::addr_of_mut!(XFER_BUF) }
}

fn zero_buf() -> &'static [u8; CHUNK_MAX] {
    unsafe { &*core::ptr::addr_of!(ZERO_BUF) }
}

fn spare_read(lba: u64, buf: &mut [u8]) -> bool {
    if lba < 2048 {
        return false;
    }
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        crate::mgmt::megaraid::perc_spare_read(lba, buf)
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        host_read(lba, buf)
    }
}

fn spare_write(lba: u64, buf: &[u8]) -> bool {
    if lba < 2048 {
        return false;
    }
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        crate::mgmt::megaraid::perc_spare_write_bulk(lba, buf)
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        host_write(lba, buf)
    }
}

fn spare_lba(off: u64, byte_off: u64) -> Option<u64> {
    let abs = off.checked_add(byte_off)?;
    let lba = abs / SECTOR;
    (lba >= 2048).then_some(lba)
}

fn spare_flush() -> bool {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        crate::mgmt::megaraid::perc_spare_flush()
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        true
    }
}

/// Host and E2E builds have no PERC. Dirty sectors live in a fixed table
/// so a carved disk round-trips without touching iron I/O.
#[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
mod host_spare {
    use core::sync::atomic::{AtomicBool, Ordering};

    const SLOTS: usize = 16384;
    static LOCK: AtomicBool = AtomicBool::new(false);
    static mut LBA: [u64; SLOTS] = [0; SLOTS];
    static mut USED: [u8; SLOTS] = [0; SLOTS];
    static mut DATA: [[u8; 512]; SLOTS] = [[0; 512]; SLOTS];

    fn with<R>(f: impl FnOnce() -> R) -> R {
        while LOCK.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        let out = f();
        LOCK.store(false, Ordering::Release);
        out
    }

    pub fn reset() {
        with(|| {
            // SAFETY: the lock is held.
            unsafe {
                (*core::ptr::addr_of_mut!(USED)).fill(0);
                (*core::ptr::addr_of_mut!(LBA)).fill(0);
            }
        });
    }

    fn find(lba: u64) -> Option<usize> {
        // SAFETY: the lock is held.
        unsafe {
            let used = &*core::ptr::addr_of!(USED);
            let keys = &*core::ptr::addr_of!(LBA);
            let mut i = (lba as usize) % SLOTS;
            for _ in 0..SLOTS {
                if used[i] == 0 {
                    return None;
                }
                if used[i] == 1 && keys[i] == lba {
                    return Some(i);
                }
                i = (i + 1) % SLOTS;
            }
            None
        }
    }

    fn insert_slot(lba: u64) -> Option<usize> {
        if let Some(i) = find(lba) {
            return Some(i);
        }
        // SAFETY: the lock is held.
        unsafe {
            let used = &*core::ptr::addr_of!(USED);
            let mut i = (lba as usize) % SLOTS;
            let mut tomb = None;
            for _ in 0..SLOTS {
                if used[i] == 0 {
                    return Some(tomb.unwrap_or(i));
                }
                if used[i] == 2 && tomb.is_none() {
                    tomb = Some(i);
                }
                i = (i + 1) % SLOTS;
            }
            tomb
        }
    }

    pub fn read(lba: u64, buf: &mut [u8]) -> bool {
        if buf.is_empty() || buf.len() % 512 != 0 {
            return false;
        }
        with(|| {
            let mut off = 0usize;
            while off < buf.len() {
                let sector_lba = lba + (off as u64 / 512);
                if let Some(i) = find(sector_lba) {
                    // SAFETY: the lock is held.
                    unsafe {
                        buf[off..off + 512].copy_from_slice(&(*core::ptr::addr_of!(DATA))[i]);
                    }
                } else {
                    buf[off..off + 512].fill(0);
                }
                off += 512;
            }
            true
        })
    }

    pub fn write(lba: u64, buf: &[u8]) -> bool {
        if buf.is_empty() || buf.len() % 512 != 0 {
            return false;
        }
        with(|| {
            let mut off = 0usize;
            while off < buf.len() {
                let sector_lba = lba + (off as u64 / 512);
                let sector = &buf[off..off + 512];
                if sector.iter().all(|&b| b == 0) {
                    if let Some(i) = find(sector_lba) {
                        // SAFETY: the lock is held.
                        unsafe {
                            (*core::ptr::addr_of_mut!(USED))[i] = 2;
                        }
                    }
                    off += 512;
                    continue;
                }
                let Some(slot) = insert_slot(sector_lba) else {
                    return false;
                };
                // SAFETY: the lock is held.
                unsafe {
                    (*core::ptr::addr_of_mut!(LBA))[slot] = sector_lba;
                    (*core::ptr::addr_of_mut!(USED))[slot] = 1;
                    (*core::ptr::addr_of_mut!(DATA))[slot].copy_from_slice(sector);
                }
                off += 512;
            }
            true
        })
    }
}

#[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
fn host_read(lba: u64, buf: &mut [u8]) -> bool {
    host_spare::read(lba, buf)
}

#[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
fn host_write(lba: u64, buf: &[u8]) -> bool {
    host_spare::write(lba, buf)
}

/// Drop the host sector table. No-op on firmware.
pub fn reset_host_for_test() {
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    host_spare::reset();
}

fn all_zero(buf: &[u8]) -> bool {
    buf.iter().all(|&b| b == 0)
}

fn write_u64(out: &mut [u8], mut v: u64) -> usize {
    if out.is_empty() {
        return 0;
    }
    if v == 0 {
        out[0] = b'0';
        return 1;
    }
    let mut tmp = [0u8; 20];
    let mut i = 20;
    while v > 0 && i > 0 {
        i -= 1;
        tmp[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    let n = (20 - i).min(out.len());
    out[..n].copy_from_slice(&tmp[i..i + n]);
    n
}

fn json_reason(status: u16, reason: &str, out: &mut [u8]) -> Option<usize> {
    let mut body = [0u8; 64];
    let prefix = b"{\"ok\":false,\"reason\":\"";
    body[..prefix.len()].copy_from_slice(prefix);
    let mut n = prefix.len();
    let rb = reason.as_bytes();
    body[n..n + rb.len()].copy_from_slice(rb);
    n += rb.len();
    body[n] = b'"';
    body[n + 1] = b'}';
    n += 2;
    crate::mgmt::http::format_http_response(status, "application/json", &body[..n], out)
}

fn json_ok(body: &[u8], out: &mut [u8]) -> Option<usize> {
    crate::mgmt::http::format_http_response(200, "application/json", body, out)
}

fn octet_reply(body: &[u8], zero: bool, out: &mut [u8]) -> Option<usize> {
    let z = if zero { b'1' } else { b'0' };
    let mut hdr = [0u8; 256];
    let mut n = 0usize;
    let push = |hdr: &mut [u8], n: &mut usize, s: &[u8]| {
        hdr[*n..*n + s.len()].copy_from_slice(s);
        *n += s.len();
    };
    push(
        &mut hdr,
        &mut n,
        b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: ",
    );
    n += write_u64(&mut hdr[n..], body.len() as u64);
    push(
        &mut hdr,
        &mut n,
        b"\r\nConnection: keep-alive\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nX-Raynu-Zero: ",
    );
    hdr[n] = z;
    n += 1;
    push(&mut hdr, &mut n, b"\r\n\r\n");
    let need = n + body.len();
    if out.len() < need {
        return None;
    }
    out[..n].copy_from_slice(&hdr[..n]);
    out[n..need].copy_from_slice(body);
    Some(need)
}

fn read_chunk(off: u64, byte_off: u64, len: usize) -> Result<bool, (u16, &'static str)> {
    let disk_bytes = export_guard(off)?;
    if !range_ok(
        byte_off,
        len as u64,
        disk_bytes,
        CHUNK_MIN as u64,
        CHUNK_MAX as u64,
    ) {
        return Err((400, "badrange"));
    }
    let Some(lba) = spare_lba(off, byte_off) else {
        return Err((400, "badrange"));
    };
    let buf = &mut xfer_buf()[..len];
    if !spare_read(lba, buf) {
        return Err((409, "io"));
    }
    Ok(all_zero(buf))
}

fn write_chunk(off: u64, byte_off: u64, body: &[u8]) -> Result<(), (u16, &'static str)> {
    let disk_bytes = import_guard(off)?;
    if !range_ok(
        byte_off,
        body.len() as u64,
        disk_bytes,
        CHUNK_MIN as u64,
        CHUNK_MAX as u64,
    ) {
        return Err((400, "badrange"));
    }
    let Some(lba) = spare_lba(off, byte_off) else {
        return Err((400, "badrange"));
    };
    if !spare_write(lba, body) {
        return Err((409, "io"));
    }
    Ok(())
}

fn zero_span(off: u64, byte_off: u64, len: u64) -> Result<(), (u16, &'static str)> {
    let disk_bytes = import_guard(off)?;
    if !range_ok(byte_off, len, disk_bytes, SECTOR, ZERO_MAX) {
        return Err((400, "badrange"));
    }
    let zeros = zero_buf();
    let mut done = 0u64;
    while done < len {
        let n = ((len - done) as usize).min(CHUNK_MAX);
        let Some(rel) = byte_off.checked_add(done) else {
            return Err((400, "badrange"));
        };
        let Some(lba) = spare_lba(off, rel) else {
            return Err((400, "badrange"));
        };
        if !spare_write(lba, &zeros[..n]) {
            return Err((409, "io"));
        }
        done += n as u64;
    }
    Ok(())
}

fn flush_disk(off: u64) -> Result<(), (u16, &'static str)> {
    let bytes = import_guard(off)?;
    if !spare_flush() {
        return Err((409, "io"));
    }
    let mut line = [0u8; 80];
    let prefix = b"RAYNU-V-AUDIT: DiskFlushed off=";
    line[..prefix.len()].copy_from_slice(prefix);
    let mut n = prefix.len();
    n += write_u64(&mut line[n..], off);
    let mid = b" bytes=";
    line[n..n + mid.len()].copy_from_slice(mid);
    n += mid.len();
    n += write_u64(&mut line[n..], bytes);
    if let Ok(s) = core::str::from_utf8(&line[..n]) {
        crate::boot::serial::write_line_nowait(s);
    }
    Ok(())
}

fn content_length(head: &str) -> Option<usize> {
    for line in head.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            let v = value.trim();
            if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            return v.parse().ok();
        }
    }
    None
}

fn method_of(head: &str) -> Option<RestMethod> {
    let m = head.split_whitespace().next()?;
    match m {
        "GET" => Some(RestMethod::Get),
        "POST" => Some(RestMethod::Post),
        _ => None,
    }
}

fn authorized_head(head: &str) -> bool {
    let token = crate::mgmt::http::auth_token_from_headers(head);
    let idle = crate::mgmt::http::idle_from_headers(head);
    let get = head.starts_with("GET ");
    if idle && get {
        return crate::mgmt::api::auth_allows_passive(token);
    }
    crate::mgmt::api::auth_allows(token)
}

fn dispatch(method: RestMethod, kind: Kind, body: &[u8], out: &mut [u8]) -> Option<usize> {
    match (method, kind) {
        (RestMethod::Get, Kind::GetChunk { off, byte_off, len }) => {
            match read_chunk(off, byte_off, len as usize) {
                Ok(zero) => octet_reply(&xfer_buf()[..len as usize], zero, out),
                Err((st, why)) => json_reason(st, why, out),
            }
        }
        (RestMethod::Post, Kind::PutChunk { off, byte_off }) => {
            match write_chunk(off, byte_off, body) {
                Ok(()) => {
                    let mut msg = [0u8; 96];
                    let mut n = 0usize;
                    let p1 = b"{\"ok\":true,\"off\":";
                    msg[..p1.len()].copy_from_slice(p1);
                    n += p1.len();
                    n += write_u64(&mut msg[n..], off);
                    let p2 = b",\"byte_off\":";
                    msg[n..n + p2.len()].copy_from_slice(p2);
                    n += p2.len();
                    n += write_u64(&mut msg[n..], byte_off);
                    let p3 = b",\"len\":";
                    msg[n..n + p3.len()].copy_from_slice(p3);
                    n += p3.len();
                    n += write_u64(&mut msg[n..], body.len() as u64);
                    msg[n] = b'}';
                    n += 1;
                    json_ok(&msg[..n], out)
                }
                Err((st, why)) => json_reason(st, why, out),
            }
        }
        (RestMethod::Post, Kind::Zero { off, byte_off, len }) => {
            match zero_span(off, byte_off, len) {
                Ok(()) => {
                    let mut msg = [0u8; 48];
                    let p = b"{\"ok\":true,\"zeroed\":";
                    msg[..p.len()].copy_from_slice(p);
                    let mut n = p.len();
                    n += write_u64(&mut msg[n..], len);
                    msg[n] = b'}';
                    n += 1;
                    json_ok(&msg[..n], out)
                }
                Err((st, why)) => json_reason(st, why, out),
            }
        }
        (RestMethod::Post, Kind::Flush { off }) => match flush_disk(off) {
            Ok(()) => json_ok(b"{\"ok\":true}", out),
            Err((st, why)) => json_reason(st, why, out),
        },
        (_, _) => json_reason(400, "method", out),
    }
}

/// Raw HTTP entry. Binary POST bodies never pass through the UTF-8 parser.
pub fn disk_xfer_http_response(raw: &[u8], out: &mut [u8]) -> Option<usize> {
    let header_end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = core::str::from_utf8(&raw[..header_end]).ok()?;
    let line = head.lines().next()?;
    let path = line.split_whitespace().nth(1)?;
    let kind = parse_kind_path(path)?;
    let Some(method) = method_of(head) else {
        return json_reason(400, "method", out);
    };
    if let Some(n) = crate::mgmt::http::raw_authz(head, method, path, out) {
        return Some(n);
    }
    if !authorized_head(head) {
        return crate::mgmt::http::format_http_response(
            401,
            "text/plain; charset=utf-8",
            b"unauthorized",
            out,
        );
    }
    let body_start = header_end + 4;
    let avail = raw.len().saturating_sub(body_start);
    let needs_body = matches!(kind, Kind::PutChunk { .. });
    let content_len = match content_length(head) {
        Some(n) => n,
        None if needs_body => return json_reason(400, "badlen", out),
        None => 0,
    };
    if needs_body && content_len == 0 {
        return json_reason(400, "badlen", out);
    }
    if avail < content_len {
        return json_reason(400, "badlen", out);
    }
    dispatch(
        method,
        kind,
        &raw[body_start..body_start + content_len],
        out,
    )
}

/// UTF-8 HTTP path used by host tests that already parsed the request.
pub fn disk_xfer_rest(
    method: RestMethod,
    path: &str,
    auth: bool,
    body: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let kind = parse_kind_path(path)?;
    if !auth {
        return crate::mgmt::http::format_http_response(
            401,
            "text/plain; charset=utf-8",
            b"unauthorized",
            out,
        );
    }
    dispatch(method, kind, body, out)
}

#[cfg(test)]
#[path = "disk_xfer_test.rs"]
mod disk_xfer_test;
