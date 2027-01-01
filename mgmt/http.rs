//! M7.1 minimal HTTP/1.1 mgmt plane codec (outside Proven Core).
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002 / ADR-009)
//! VERIFICATION: N/A
//!
//! Parses plaintext HTTP/1.1 into the existing REST shapes and serves the
//! embedded SPA. Firmware coexist wraps that codec in TLS 1.2 (M8.1). Iron
//! HTTPS is not claimed until COM2. Firmware NIC listen is PRE-EBS Tcp4
//! (`http_listen` / ADR-012 / M7.6); host `cfg(test)` proves a
//! real TCP listener + browser-shaped exchange.

use super::api::{
    auth_allows, auth_allows_passive, authorize_min, dispatch_rest_authed, ApiReply, Authz,
    RestMethod, RestRequest, RestResponse, BRINGUP_AUTH_TOKEN,
};
use super::datastore::{dispatch_store_rest_authed, ImageTable};
use super::guest_fw::{dispatch_guest_fw_rest_authed, is_guest_fw_path};
use super::iso::{
    dispatch_iso_attach_locked_authed, dispatch_iso_firmware_locked_authed,
    dispatch_iso_rest_authed, dispatch_iso_uefi_locked_authed, is_iso_attach_path,
    is_iso_firmware_path, is_iso_uefi_path, IsoDeployPlan,
};
use super::iso_install::{dispatch_iso_install_rest_authed, InstallToDiskPlan};
use super::operator::Role;
use super::webui::{load_webui, webui_raw_bytes};
use super::VmTable;

/// Host / CI marker when the M7.1 HTTP mgmt gate passes.
pub const M7_HTTP_OK_MARKER: &str = "RAYNU-V-M7-HTTP-OK";

/// Network HTTPS/HTTP mgmt GAP closed in M7.1.
pub const HTTP_GAP_NOTE: &str = "GAP(CLOSED M7.1): Network HTTPS/HTTP mgmt";

/// Lab note: firmware coexist is TLS 1.2 in-tree; iron HTTPS is not claimed.
pub const HTTP_LAB_NOTE: &str =
    "lab MVP: firmware TLS 1.2 on coexist (M8.1; TLS 1.3 when the client offers it; plaintext HTTP remains a lab fallback; iron HTTPS closed on COM2 928d6224; ADR-003 size)";

/// Plaintext management reply, including the SPA and its headers.
///
/// ADR-013 (2026-10-13): was 20 KiB. The page is the management plane, so
/// the buffer is 64 KiB. TLS 1.2 still fragments at 16 KiB. Firmware copies
/// use [`http_reply_buf`], not a stack array of this size.
pub const HTTP_RESPONSE_CAP: usize = 64 * 1024;

/// Ciphertext room for one max reply. A TLS 1.2 record is 5 + 8 + plain + 16.
/// Four full 16384-byte records are 65652 bytes.
pub const HTTP_TLS_TX_CAP: usize = HTTP_RESPONSE_CAP + 4 * 1024;

const _: () = assert!(4 * (5 + 8 + 16384 + 16) <= HTTP_TLS_TX_CAP);

/// PRE-EBS SNP and Tcp4 reply scratch. Single-threaded firmware.
/// The post-EBS coexist path keeps its own static and does not use this one.
static mut HTTP_REPLY: [u8; HTTP_RESPONSE_CAP] = [0; HTTP_RESPONSE_CAP];

/// Firmware HTTP reply buffer. Not the coexist session buffer.
///
/// SAFETY: BSP-only. PRE-EBS listen is finished before the coexist statics run.
/// KANI-TARGET: management reply scratch (outside Proven Core).
pub fn http_reply_buf() -> &'static mut [u8] {
    unsafe { &mut *core::ptr::addr_of_mut!(HTTP_REPLY) }
}

/// Default lab bind (host tests / QEMU user-net docs).
pub const MGMT_HTTP_DEFAULT_PORT: u16 = 8443;

/// HTTP parse failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpParseError {
    Truncated,
    BadRequestLine,
    BadMethod,
    UnsupportedVersion,
}

/// One parsed HTTP/1.1 request (wire → REST / SPA).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedHttpRequest<'a> {
    pub method: RestMethod,
    pub path: &'a str,
    pub auth_token: Option<&'a str>,
    /// `GET /` or `GET /index.html` → serve SPA (no auth).
    pub is_spa: bool,
    /// `X-Raynu-Idle: 1` marks a background poll (E10).
    pub idle: bool,
}

/// Extract `Bearer` token from an `Authorization` header value.
pub fn extract_bearer_token(authorization_value: &str) -> Option<&str> {
    let v = authorization_value.trim();
    let rest = v
        .strip_prefix("Bearer ")
        .or_else(|| v.strip_prefix("bearer "))?;
    let tok = rest.trim();
    if tok.is_empty() {
        None
    } else {
        Some(tok)
    }
}

/// Scan raw header block for `Authorization:` and return Bearer token.
pub fn auth_token_from_headers(headers: &str) -> Option<&str> {
    for line in headers.lines() {
        let line = line.trim();
        if let Some(rest) = line
            .strip_prefix("Authorization:")
            .or_else(|| line.strip_prefix("authorization:"))
        {
            return extract_bearer_token(rest);
        }
    }
    None
}

/// True when the header block carries `X-Raynu-Idle: 1`.
pub fn idle_from_headers(headers: &str) -> bool {
    headers.lines().any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.trim().eq_ignore_ascii_case("x-raynu-idle") && value.trim() == "1"
        })
    })
}

/// Bearer check for one request. A background `GET` leaves the session
/// idle timer alone. Every other request restarts it.
fn request_authorized(parsed: &ParsedHttpRequest<'_>) -> bool {
    if parsed.idle && matches!(parsed.method, RestMethod::Get) {
        return auth_allows_passive(parsed.auth_token);
    }
    if !auth_allows(parsed.auth_token) {
        return false;
    }
    true
}

fn request_passive(parsed: &ParsedHttpRequest<'_>) -> bool {
    parsed.idle && matches!(parsed.method, RestMethod::Get)
}

/// Minimum role for one route. `None` is public.
pub fn required_role(method: RestMethod, path: &str) -> Option<Role> {
    if matches!(method, RestMethod::Get)
        && matches!(
            path,
            "/" | "/index.html"
                | "/app.js"
                | "/app2.js"
                | "/app3.js"
                | "/app.css"
                | "/auth/operator"
        )
    {
        return None;
    }
    if path == "/auth/login" && matches!(method, RestMethod::Post) {
        return None;
    }
    if path == "/auth/logout" && matches!(method, RestMethod::Post) {
        return Some(Role::Auditor);
    }
    if path == "/auth/me" && matches!(method, RestMethod::Get) {
        return Some(Role::Auditor);
    }
    if path == "/auth/users"
        || path.starts_with("/auth/users/")
        || path == "/auth/operator"
        || path == "/auth/session-policy"
        || path == "/auth/logout/all"
        || path.starts_with("/auth/totp/")
        || path == "/host/poweroff"
        || path == "/host/panic"
        || path.starts_with("/host/update/chunk/")
        || (path.starts_with("/perc/vds/") && path.contains("/attach"))
    {
        return Some(Role::Admin);
    }
    if matches!(method, RestMethod::Post)
        && (path.starts_with("/host/addr")
            || path.starts_with("/host/cert")
            || path.starts_with("/host/ports")
            || path.starts_with("/host/idrac")
            || path.starts_with("/host/update"))
    {
        return Some(Role::Admin);
    }
    if path.contains("/chunk/") && path.starts_with("/perc/disks/") {
        return Some(Role::Operator);
    }
    if path.starts_with("/perc/library/") && path != "/perc/library/status" {
        return Some(Role::Operator);
    }
    if matches!(method, RestMethod::Get) {
        return Some(Role::Auditor);
    }
    Some(Role::Operator)
}

fn forbidden_body(role: Role, required: Role, buf: &mut [u8; 96]) -> usize {
    let s = role.as_str();
    let r = required.as_str();
    let prefix = b"{\"ok\":false,\"reason\":\"forbidden\",\"role\":\"";
    let mid = b"\",\"required\":\"";
    let mut n = 0;
    buf[n..n + prefix.len()].copy_from_slice(prefix);
    n += prefix.len();
    buf[n..n + s.len()].copy_from_slice(s.as_bytes());
    n += s.len();
    buf[n..n + mid.len()].copy_from_slice(mid);
    n += mid.len();
    buf[n..n + r.len()].copy_from_slice(r.as_bytes());
    n += r.len();
    buf[n] = b'"';
    n += 1;
    buf[n] = b'}';
    n + 1
}

/// COM2 line for a 403. Never logs tokens, passwords, or secrets.
pub fn log_authz_denied(role: Role, required: Role) {
    let mut line = [0u8; 64];
    let prefix = b"boot: E7 authz denied role=";
    let mid = b" required=";
    let mut n = 0;
    line[n..n + prefix.len()].copy_from_slice(prefix);
    n += prefix.len();
    let rs = role.as_str().as_bytes();
    line[n..n + rs.len()].copy_from_slice(rs);
    n += rs.len();
    line[n..n + mid.len()].copy_from_slice(mid);
    n += mid.len();
    let qs = required.as_str().as_bytes();
    line[n..n + qs.len()].copy_from_slice(qs);
    n += qs.len();
    if let Ok(text) = core::str::from_utf8(&line[..n]) {
        crate::boot::serial::write_line_nowait(text);
    }
}

/// JSON 403 used by the UTF-8 codec and the raw binary handlers.
pub fn format_forbidden(role: Role, required: Role, out: &mut [u8]) -> Option<usize> {
    log_authz_denied(role, required);
    let mut body = [0u8; 96];
    let n = forbidden_body(role, required, &mut body);
    format_http_response(403, "application/json", &body[..n], out)
}

/// Role gate for a raw header block. `None` when the caller may proceed.
pub fn raw_authz(head: &str, method: RestMethod, path: &str, out: &mut [u8]) -> Option<usize> {
    let token = auth_token_from_headers(head);
    let idle = idle_from_headers(head);
    let passive = idle && matches!(method, RestMethod::Get);
    let path = path.split('?').next().unwrap_or(path);
    let Some(min) = required_role(method, path) else {
        return None;
    };
    match authorize_min(token, min, passive) {
        Authz::Allow => None,
        Authz::Unauthorized => {
            format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out)
        }
        Authz::Forbidden { role, required } => format_forbidden(role, required, out),
    }
}

/// Body after the header block (`\r\n\r\n` or `\n\n`). Empty when missing.
pub fn http_body(raw: &str) -> &str {
    if let Some((_, body)) = raw.split_once("\r\n\r\n") {
        body
    } else if let Some((_, body)) = raw.split_once("\n\n") {
        body
    } else {
        ""
    }
}

/// Parse a complete HTTP/1.1 request (headers ended; body via [`http_body`]).
pub fn parse_http_request(raw: &str) -> Result<ParsedHttpRequest<'_>, HttpParseError> {
    let raw = raw.trim_start_matches('\u{feff}');
    let (req_line, rest) = raw
        .split_once("\r\n")
        .or_else(|| raw.split_once('\n'))
        .ok_or(HttpParseError::Truncated)?;
    let mut parts = req_line.split_whitespace();
    let method_s = parts.next().ok_or(HttpParseError::BadRequestLine)?;
    let path = parts.next().ok_or(HttpParseError::BadRequestLine)?;
    let version = parts.next().ok_or(HttpParseError::BadRequestLine)?;
    if !version.starts_with("HTTP/1.") {
        return Err(HttpParseError::UnsupportedVersion);
    }
    let method = match method_s {
        "GET" => RestMethod::Get,
        "POST" => RestMethod::Post,
        "DELETE" => RestMethod::Delete,
        _ => return Err(HttpParseError::BadMethod),
    };
    let headers = rest.split("\r\n\r\n").next().unwrap_or(rest);
    let headers = headers.split("\n\n").next().unwrap_or(headers);
    let path_only = path.split('?').next().unwrap_or(path);
    let is_spa =
        matches!(method, RestMethod::Get) && (path_only == "/" || path_only == "/index.html");
    let auth_token = auth_token_from_headers(headers);
    Ok(ParsedHttpRequest {
        method,
        path: path_only,
        auth_token,
        is_spa,
        idle: idle_from_headers(&raw[..raw.len() - http_body(raw).len()]),
    })
}

fn status_text(code: u16) -> &'static str {
    match code {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

fn state_str(state: crate::mgmt::VmLifecycle) -> &'static str {
    match state {
        crate::mgmt::VmLifecycle::Defined => "defined",
        crate::mgmt::VmLifecycle::Running => "running",
        crate::mgmt::VmLifecycle::Stopped => "stopped",
        crate::mgmt::VmLifecycle::Destroyed => "destroyed",
    }
}

/// Format JSON reply into `buf`; returns the UTF-8 slice written.
fn format_reply_json<'a>(reply: Option<ApiReply>, buf: &'a mut [u8]) -> &'a [u8] {
    let s: &str = match reply {
        Some(ApiReply::Ok) => "{\"ok\":true}",
        Some(ApiReply::Listed { count }) => {
            // Fixed template with count digits.
            let mut tmp = [0u8; 48];
            let prefix = b"{\"ok\":true,\"listed\":true,\"count\":";
            let mut i = 0;
            tmp[i..i + prefix.len()].copy_from_slice(prefix);
            i += prefix.len();
            i += write_usize_digits(&mut tmp[i..], count);
            tmp[i] = b'}';
            i += 1;
            let n = i.min(buf.len());
            buf[..n].copy_from_slice(&tmp[..n]);
            return &buf[..n];
        }
        Some(ApiReply::Record {
            guest_id,
            state,
            cpu,
            ram_mib,
            disk_mib,
            iso_id,
            image_type,
        }) => {
            let st = state_str(state);
            let img = image_type.map(|t| t.as_str()).unwrap_or("");
            let fw = image_type.map(|t| t.firmware().as_str()).unwrap_or("none");
            let order = if image_type.is_some() { "cd,disk" } else { "" };
            // {"ok":true,"record":true,...,"image_type":"...","firmware":"...","boot_order":"cd,disk"}
            let mut tmp = [0u8; 320];
            let mut i = 0;
            macro_rules! push {
                ($bytes:expr) => {{
                    let b = $bytes;
                    let n = b.len().min(tmp.len().saturating_sub(i));
                    tmp[i..i + n].copy_from_slice(&b[..n]);
                    i += n;
                }};
            }
            push!(b"{\"ok\":true,\"record\":true,\"guest_id\":");
            i += write_u64_digits(&mut tmp[i..], guest_id);
            push!(b",\"state\":\"");
            push!(st.as_bytes());
            push!(b"\",\"cpu\":");
            i += write_usize_digits(&mut tmp[i..], cpu as usize);
            push!(b",\"ram_mib\":");
            i += write_u64_digits(&mut tmp[i..], ram_mib as u64);
            push!(b",\"disk_mib\":");
            i += write_u64_digits(&mut tmp[i..], disk_mib as u64);
            push!(b",\"iso_id\":");
            i += write_u64_digits(&mut tmp[i..], iso_id);
            push!(b",\"nics\":1,\"image_type\":\"");
            push!(img.as_bytes());
            push!(b"\",\"firmware\":\"");
            push!(fw.as_bytes());
            push!(b"\",\"boot_order\":\"");
            push!(order.as_bytes());
            push!(b"\"}");
            let n = i.min(buf.len());
            buf[..n].copy_from_slice(&tmp[..n]);
            return &buf[..n];
        }
        Some(ApiReply::Image {
            id,
            kind_tag,
            size_bytes,
        }) => {
            let mut tmp = [0u8; 96];
            let mut i = 0;
            let p1 = b"{\"ok\":true,\"image\":true,\"id\":";
            tmp[i..i + p1.len()].copy_from_slice(p1);
            i += p1.len();
            i += write_u64_digits(&mut tmp[i..], id);
            let p2 = b",\"kind\":";
            tmp[i..i + p2.len()].copy_from_slice(p2);
            i += p2.len();
            i += write_usize_digits(&mut tmp[i..], kind_tag as usize);
            let p3 = b",\"size_bytes\":";
            tmp[i..i + p3.len()].copy_from_slice(p3);
            i += p3.len();
            i += write_u64_digits(&mut tmp[i..], size_bytes);
            tmp[i] = b'}';
            i += 1;
            let n = i.min(buf.len());
            buf[..n].copy_from_slice(&tmp[..n]);
            return &buf[..n];
        }
        None => "",
    };
    let b = s.as_bytes();
    let n = b.len().min(buf.len());
    buf[..n].copy_from_slice(&b[..n]);
    &buf[..n]
}

fn write_usize_digits(out: &mut [u8], mut v: usize) -> usize {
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

fn write_u64_digits(out: &mut [u8], mut v: u64) -> usize {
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

fn reply_body(reply: Option<ApiReply>) -> &'static str {
    // Legacy static paths for Ok / empty — dynamic Record/Listed use format_reply_json.
    match reply {
        Some(ApiReply::Ok) => "{\"ok\":true}",
        Some(ApiReply::Listed { .. }) => "{\"ok\":true,\"listed\":true}",
        Some(ApiReply::Record {
            state: crate::mgmt::VmLifecycle::Defined,
            ..
        }) => "{\"ok\":true,\"record\":true,\"state\":\"defined\"}",
        Some(ApiReply::Record {
            state: crate::mgmt::VmLifecycle::Running,
            ..
        }) => "{\"ok\":true,\"record\":true,\"state\":\"running\"}",
        Some(ApiReply::Record {
            state: crate::mgmt::VmLifecycle::Stopped,
            ..
        }) => "{\"ok\":true,\"record\":true,\"state\":\"stopped\"}",
        Some(ApiReply::Record {
            state: crate::mgmt::VmLifecycle::Destroyed,
            ..
        }) => "{\"ok\":true,\"record\":true,\"state\":\"destroyed\"}",
        Some(ApiReply::Image { .. }) => "{\"ok\":true,\"image\":true}",
        None => "",
    }
}

/// Format a minimal HTTP/1.1 response into `out`. Returns bytes written.
pub fn format_http_response(
    status: u16,
    content_type: &str,
    body: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let reason = status_text(status);
    let header = HeaderBuf::new(status, reason, content_type, body.len());
    let need = header.len() + body.len();
    if out.len() < need {
        return None;
    }
    out[..header.len()].copy_from_slice(header.as_bytes());
    out[header.len()..need].copy_from_slice(body);
    Some(need)
}

fn format_http_html(status: u16, content_type: &str, body: &[u8], out: &mut [u8]) -> Option<usize> {
    let reason = status_text(status);
    let header = HeaderBuf::html(status, reason, content_type, body.len());
    let need = header.len() + body.len();
    if out.len() < need {
        return None;
    }
    out[..header.len()].copy_from_slice(header.as_bytes());
    out[header.len()..need].copy_from_slice(body);
    Some(need)
}

/// Render a 200 JSON body inside `out`, so a large body needs no stack copy.
fn render_json_in_place(
    out: &mut [u8],
    cap: usize,
    render: impl FnOnce(&mut [u8]) -> usize,
) -> Option<usize> {
    const ROOM: usize = 384;
    let end = out.len().min(ROOM + cap);
    let n = if end > ROOM {
        render(&mut out[ROOM..end])
    } else {
        0
    };
    if n == 0 {
        return format_http_response(
            409,
            "application/json",
            b"{\"ok\":false,\"reason\":\"size\"}",
            out,
        );
    }
    let header = HeaderBuf::new(200, status_text(200), "application/json", n);
    out[..header.len()].copy_from_slice(header.as_bytes());
    out.copy_within(ROOM..ROOM + n, header.len());
    Some(header.len() + n)
}

/// Tiny fixed header builder (no alloc).
struct HeaderBuf {
    buf: [u8; 384],
    len: usize,
}

impl HeaderBuf {
    fn new(status: u16, reason: &str, content_type: &str, body_len: usize) -> Self {
        Self::build(status, reason, content_type, body_len, false)
    }

    fn html(status: u16, reason: &str, content_type: &str, body_len: usize) -> Self {
        Self::build(status, reason, content_type, body_len, true)
    }

    fn build(status: u16, reason: &str, content_type: &str, body_len: usize, html: bool) -> Self {
        let mut h = Self {
            buf: [0u8; 384],
            len: 0,
        };
        h.push_str("HTTP/1.1 ");
        h.push_u16(status);
        h.push_str(" ");
        h.push_str(reason);
        h.push_str("\r\nContent-Type: ");
        h.push_str(content_type);
        h.push_str("\r\nContent-Length: ");
        h.push_usize(body_len);
        h.push_str("\r\nConnection: keep-alive\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\n");
        if html {
            h.push_str(
                "Content-Security-Policy: default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:\r\n",
            );
        }
        h.push_str("\r\n");
        h
    }
    fn push_str(&mut self, s: &str) {
        let b = s.as_bytes();
        let n = b.len().min(self.buf.len().saturating_sub(self.len));
        self.buf[self.len..self.len + n].copy_from_slice(&b[..n]);
        self.len += n;
    }
    fn push_u16(&mut self, mut v: u16) {
        let mut tmp = [0u8; 5];
        let mut i = 5;
        if v == 0 {
            self.push_str("0");
            return;
        }
        while v > 0 && i > 0 {
            i -= 1;
            tmp[i] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        let s = core::str::from_utf8(&tmp[i..]).unwrap_or("0");
        self.push_str(s);
    }
    fn push_usize(&mut self, mut v: usize) {
        let mut tmp = [0u8; 20];
        let mut i = 20;
        if v == 0 {
            self.push_str("0");
            return;
        }
        while v > 0 && i > 0 {
            i -= 1;
            tmp[i] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        let s = core::str::from_utf8(&tmp[i..]).unwrap_or("0");
        self.push_str(s);
    }
    fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
    fn len(&self) -> usize {
        self.len
    }
}

/// Handle one HTTP exchange against `VmTable` + image library + ISO plans (SPA or REST).
/// Writes the response into `out`; returns `Some(n)` bytes written.
pub fn handle_http_request(
    table: &mut VmTable,
    images: &mut ImageTable,
    iso_plan: &mut IsoDeployPlan,
    iso_install: &mut InstallToDiskPlan,
    raw: &str,
    out: &mut [u8],
) -> Option<usize> {
    let _ = (HTTP_GAP_NOTE, M7_HTTP_OK_MARKER, HTTP_LAB_NOTE);
    let parsed = match parse_http_request(raw) {
        Ok(p) => p,
        Err(_) => {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
    };
    if parsed.path == "/app.js" {
        if !matches!(parsed.method, RestMethod::Get) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        return format_http_response(
            200,
            "application/javascript; charset=utf-8",
            crate::mgmt::webui::app_js_raw_bytes(),
            out,
        );
    }
    if parsed.path == "/app2.js" {
        if !matches!(parsed.method, RestMethod::Get) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        return format_http_response(
            200,
            "application/javascript; charset=utf-8",
            crate::mgmt::webui::app2_js_raw_bytes(),
            out,
        );
    }
    if parsed.path == "/app3.js" {
        if !matches!(parsed.method, RestMethod::Get) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        return format_http_response(
            200,
            "application/javascript; charset=utf-8",
            crate::mgmt::webui::app3_js_raw_bytes(),
            out,
        );
    }
    if parsed.path == "/app.css" {
        if !matches!(parsed.method, RestMethod::Get) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        return format_http_response(
            200,
            "text/css; charset=utf-8",
            crate::mgmt::webui::app_css_raw_bytes(),
            out,
        );
    }
    if parsed.is_spa {
        let _ = load_webui();
        let body = webui_raw_bytes();
        return format_http_html(200, "text/html; charset=utf-8", body, out);
    }
    if let Some(min) = required_role(parsed.method, parsed.path) {
        match authorize_min(parsed.auth_token, min, request_passive(&parsed)) {
            Authz::Allow => {}
            Authz::Unauthorized => {
                return format_http_response(
                    401,
                    "text/plain; charset=utf-8",
                    b"unauthorized",
                    out,
                );
            }
            Authz::Forbidden { role, required } => {
                return format_forbidden(role, required, out);
            }
        }
    }
    let authorize = || request_authorized(&parsed);
    // C14: chunked disk transfer. Binary POST bodies are also handled on
    // the raw path before this UTF-8 parser.
    if crate::mgmt::disk_xfer::is_xfer_path(parsed.path) {
        return crate::mgmt::disk_xfer::disk_xfer_rest(
            parsed.method,
            parsed.path,
            authorize(),
            http_body(raw).as_bytes(),
            out,
        );
    }
    // E4: host serial log tail (Bearer). Not a guest console.
    if parsed.path == "/perc/library/status" {
        if !matches!(parsed.method, RestMethod::Get) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        let mut body = [0u8; 512];
        let n = crate::mgmt::iso_library::library_status_json(&mut body);
        return format_http_response(200, "application/json", &body[..n], out);
    }
    if parsed.path == "/logs/serial" {
        if !matches!(parsed.method, RestMethod::Get) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        let mut log = [0u8; crate::boot::serial::SERIAL_LOG_CAP];
        let n = crate::boot::serial::serial_log_snapshot(&mut log);
        return format_http_response(200, "text/plain; charset=utf-8", &log[..n], out);
    }
    // ADR-021 G3: the audit ring as JSON or CSV. Bearer required.
    if parsed.path == "/audit/export.json" || parsed.path == "/audit/export.csv" {
        if !matches!(parsed.method, RestMethod::Get) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        let snap = crate::audit::report::boot_snapshot();
        if !snap.chain_ok {
            return format_http_response(409, "text/plain; charset=utf-8", b"audit chain", out);
        }
        let json = parsed.path.ends_with(".json");
        let mut body = [0u8; 512];
        let rendered = crate::audit::report::render_report(
            crate::audit::report::ReportKind::IsoEventInventory,
            if json {
                crate::audit::report::ReportFormat::Json
            } else {
                crate::audit::report::ReportFormat::Csv
            },
            &snap,
            &mut body,
        );
        let Ok(n) = rendered else {
            return format_http_response(500, "text/plain; charset=utf-8", b"audit report", out);
        };
        let ctype = if json {
            "application/json"
        } else {
            "text/csv; charset=utf-8"
        };
        return format_http_response(200, ctype, &body[..n], out);
    }
    // Standing SPA: guest COM1 TX copy (survives SOL drain). Not iDRAC COM2.
    if parsed.path == "/logs/guest" {
        if !matches!(parsed.method, RestMethod::Get) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        let mut log = [0u8; crate::boot::serial::GUEST_TX_CAP];
        let n = crate::boot::serial::spa_guest_log_snapshot_of(
            crate::guest::slot::console_owner(),
            &mut log,
        );
        return format_http_response(200, "text/plain; charset=utf-8", &log[..n], out);
    }
    // GET /logs/guest/{slot} — one guest's console, not the host ring.
    if let Some(rest) = parsed.path.strip_prefix("/logs/guest/") {
        if !matches!(parsed.method, RestMethod::Get) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        let Ok(slot) = rest.parse::<usize>() else {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        };
        if slot >= crate::guest::slot::MAX_GUESTS {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        let mut log = [0u8; crate::boot::serial::GUEST_TX_CAP];
        let n = crate::boot::serial::spa_guest_log_snapshot_of(slot, &mut log);
        return format_http_response(200, "text/plain; charset=utf-8", &log[..n], out);
    }
    // Spare image is latched: Overview chooses boot-as-is or a clean
    // reinstall before RayNu-F. Host tests have no image latch, so POST
    // is 409. Not an iron marker.
    match crate::mgmt::perc_boot_choice::perc_choice_rest(parsed.method, parsed.path, authorize()) {
        crate::mgmt::perc_boot_choice::PercChoiceHttp::NotMine => {}
        crate::mgmt::perc_boot_choice::PercChoiceHttp::Unauthorized => {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::perc_boot_choice::PercChoiceHttp::BadMethod => {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        crate::mgmt::perc_boot_choice::PercChoiceHttp::Status(body) => {
            return format_http_response(200, "application/json", body, out);
        }
        crate::mgmt::perc_boot_choice::PercChoiceHttp::Accepted(body, choice) => {
            crate::audit_log!(crate::audit::AuditEvent::PercSpaChoice { choice });
            return format_http_response(200, "application/json", body, out);
        }
        crate::mgmt::perc_boot_choice::PercChoiceHttp::NoImage => {
            return format_http_response(
                409,
                "application/json",
                b"{\"ok\":false,\"reason\":\"noimage\"}",
                out,
            );
        }
        crate::mgmt::perc_boot_choice::PercChoiceHttp::AlreadyChosen => {
            return format_http_response(
                409,
                "application/json",
                b"{\"ok\":false,\"reason\":\"chosen\"}",
                out,
            );
        }
    }
    // ADR-019: Guests lists the latched spare image and posts the same
    // choice. A disk past the free tail is refused. The 8 GiB window is not
    // the tail disk. Not an iron marker.
    match crate::mgmt::thin_store::thin_rest(
        parsed.method,
        parsed.path,
        authorize(),
        http_body(raw),
    ) {
        crate::mgmt::thin_store::ThinHttp::NotMine => {}
        crate::mgmt::thin_store::ThinHttp::Unauthorized => {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::thin_store::ThinHttp::Json { status, len, body } => {
            return format_http_response(status, "application/json", &body[..len], out);
        }
    }
    match crate::mgmt::disk_store::disk_store_rest(parsed.method, parsed.path, authorize()) {
        crate::mgmt::disk_store::StoreHttp::NotMine => {}
        crate::mgmt::disk_store::StoreHttp::Unauthorized => {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::disk_store::StoreHttp::Json { status, len, body } => {
            if status == 200 && parsed.path.contains("/attach") {
                if let Some((id, bytes)) = crate::mgmt::disk_store::attached_target() {
                    crate::audit_log!(crate::audit::AuditEvent::DatastoreAttached {
                        target_id: id,
                        size_bytes: bytes,
                    });
                }
            }
            return format_http_response(status, "application/json", &body[..len], out);
        }
    }
    // ADR-021 B17: `/perc/topology` and `/perc/pin/{off}` are served here too.
    // ADR-021 B18. `/perc/quota/{off}` is served by the guest catalog. The
    // meters of every disk can outgrow its body, so they render in place.
    if parsed.path == crate::mgmt::guest_quota::METERING_PATH {
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        if !matches!(parsed.method, RestMethod::Get) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        return render_json_in_place(
            out,
            crate::mgmt::guest_quota::METERING_BODY_CAP,
            crate::mgmt::guest_catalog::metering_json,
        );
    }
    // ADR-021 B16: the polled snapshot reads render in place.
    if matches!(parsed.method, RestMethod::Get)
        && (parsed.path == "/perc/snapshots" || parsed.path == "/perc/snapshot/status")
    {
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        return if parsed.path == "/perc/snapshots" {
            render_json_in_place(
                out,
                crate::mgmt::guest_snap::LIST_CAP,
                crate::mgmt::guest_snap::list_json,
            )
        } else {
            render_json_in_place(
                out,
                crate::mgmt::guest_snap::STATUS_CAP,
                crate::mgmt::guest_snap::status_json,
            )
        };
    }
    match crate::mgmt::nfs_store::nfs_rest(parsed.method, parsed.path, authorize(), http_body(raw))
    {
        crate::mgmt::nfs_store::NfsHttp::NotMine => {}
        crate::mgmt::nfs_store::NfsHttp::Unauthorized => {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::nfs_store::NfsHttp::BadMethod => {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        crate::mgmt::nfs_store::NfsHttp::Ready { status, len, body } => {
            return format_http_response(status, "application/json", &body[..len], out);
        }
        crate::mgmt::nfs_store::NfsHttp::ReadyList => {
            return render_json_in_place(
                out,
                crate::mgmt::nfs_store::LIST_CAP,
                crate::mgmt::nfs_store::status_json,
            );
        }
    }
    match crate::mgmt::backup::backup_rest(parsed.method, parsed.path, authorize(), http_body(raw))
    {
        crate::mgmt::backup::BackupHttp::NotMine => {}
        crate::mgmt::backup::BackupHttp::Unauthorized => {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::backup::BackupHttp::BadMethod => {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        crate::mgmt::backup::BackupHttp::Ready { status, len, body } => {
            return format_http_response(status, "application/json", &body[..len], out);
        }
    }
    match crate::mgmt::iscsi_store::iscsi_rest(
        parsed.method,
        parsed.path,
        authorize(),
        http_body(raw),
    ) {
        crate::mgmt::iscsi_store::IscsiHttp::NotMine => {}
        crate::mgmt::iscsi_store::IscsiHttp::Unauthorized => {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::iscsi_store::IscsiHttp::BadMethod => {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        crate::mgmt::iscsi_store::IscsiHttp::Ready { status, len } => {
            if status == 200 && parsed.method == RestMethod::Get && parsed.path == "/perc/iscsi" {
                return render_json_in_place(
                    out,
                    crate::mgmt::iscsi_store::LIST_CAP,
                    crate::mgmt::iscsi_store::status_json,
                );
            }
            let body = crate::mgmt::iscsi_store::json_bytes();
            let _ = len;
            return format_http_response(status, "application/json", &body[..len], out);
        }
    }
    match crate::mgmt::guest_catalog::guest_catalog_rest_with_body(
        parsed.method,
        parsed.path,
        authorize(),
        http_body(raw),
    ) {
        crate::mgmt::guest_catalog::GuestCatalogHttp::NotMine => {}
        crate::mgmt::guest_catalog::GuestCatalogHttp::Unauthorized => {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::guest_catalog::GuestCatalogHttp::BadMethod => {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready {
            status,
            len,
            body,
            audit_choice,
        } => {
            if let Some(choice) = audit_choice {
                crate::audit_log!(crate::audit::AuditEvent::PercSpaChoice { choice });
            }
            return format_http_response(status, "application/json", &body[..len], out);
        }
    }
    // ADR-021 E6. GET needs no bearer. Login checks the password.
    // Save accepts the lab latch only until an account exists.
    match crate::mgmt::operator::operator_rest(
        parsed.method,
        parsed.path,
        parsed.auth_token,
        http_body(raw),
    ) {
        crate::mgmt::operator::OperatorHttp::NotMine => {}
        crate::mgmt::operator::OperatorHttp::Unauthorized => {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::operator::OperatorHttp::Forbidden { role, required } => {
            return format_forbidden(role, required, out);
        }
        crate::mgmt::operator::OperatorHttp::Bad => {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        crate::mgmt::operator::OperatorHttp::Json { status, len, body } => {
            return format_http_response(status, "application/json", &body[..len], out);
        }
    }
    match crate::mgmt::rbac::rbac_rest(
        parsed.method,
        parsed.path,
        parsed.auth_token,
        http_body(raw),
    ) {
        crate::mgmt::rbac::RbacHttp::NotMine => {}
        crate::mgmt::rbac::RbacHttp::Unauthorized => {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::rbac::RbacHttp::Forbidden { role, required } => {
            return format_forbidden(role, required, out);
        }
        crate::mgmt::rbac::RbacHttp::Bad => {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        crate::mgmt::rbac::RbacHttp::Json { status, len, body } => {
            return format_http_response(status, "application/json", &body[..len], out);
        }
    }
    // ADR-021 E4. A saved certificate is presented on the next handshake.
    // Browsers negotiate TLS 1.3. The lab millicert remains until Save.
    match crate::mgmt::host_cert::host_cert_rest(
        parsed.method,
        parsed.path,
        authorize(),
        http_body(raw),
    ) {
        crate::mgmt::host_cert::HostCertHttp::NotMine => {}
        crate::mgmt::host_cert::HostCertHttp::Unauthorized => {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::host_cert::HostCertHttp::Bad => {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        crate::mgmt::host_cert::HostCertHttp::Json { status, len, body } => {
            return format_http_response(status, "application/json", &body[..len], out);
        }
    }
    // ADR-021 A7. Stage, roll back, or keep a spare slot. The chunk body
    // is binary and is handled before this UTF-8 parser.
    match crate::mgmt::fw_update::host_update_rest(parsed.method, parsed.path, authorize()) {
        crate::mgmt::fw_update::UpdateHttp::NotMine => {}
        crate::mgmt::fw_update::UpdateHttp::Unauthorized => {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::fw_update::UpdateHttp::Bad => {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        crate::mgmt::fw_update::UpdateHttp::Json { status, len, body } => {
            return format_http_response(status, "application/json", &body[..len], out);
        }
    }
    // ADR-021 F3/F4/F5. Tier 1 Redfish and SMBIOS on the Overview page.
    // C16 adds Tier 2 storage health to the same document.
    // GET /host/hardware
    // GET /host/idrac
    // POST /host/idrac
    // POST /host/idrac/clear
    // POST /host/hardware/poll
    if parsed.path == "/host/hardware"
        || parsed.path == "/host/idrac"
        || parsed.path == "/host/idrac/clear"
        || parsed.path == "/host/hardware/poll"
    {
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        if parsed.path == "/host/hardware" {
            if !matches!(parsed.method, RestMethod::Get) {
                return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
            }
            return render_json_in_place(
                out,
                HTTP_RESPONSE_CAP,
                crate::idrac::hw_events::hardware_json,
            );
        }
        if parsed.path == "/host/idrac" && matches!(parsed.method, RestMethod::Get) {
            let mut body = [0u8; 512];
            let n = crate::idrac::hw_events::idrac_json(&mut body);
            return format_http_response(200, "application/json", &body[..n], out);
        }
        if parsed.path == "/host/idrac" && matches!(parsed.method, RestMethod::Post) {
            return match crate::idrac::hw_events::save_idrac_body(http_body(raw)) {
                Ok(()) => {
                    crate::mgmt::megaraid::flush_idrac();
                    format_http_response(200, "application/json", b"{\"ok\":true}", out)
                }
                Err(_) => {
                    format_http_response(400, "text/plain; charset=utf-8", b"bad request", out)
                }
            };
        }
        if parsed.path == "/host/idrac/clear" && matches!(parsed.method, RestMethod::Post) {
            crate::idrac::hw_events::clear_idrac();
            crate::mgmt::megaraid::flush_idrac();
            return format_http_response(200, "application/json", b"{\"ok\":true}", out);
        }
        if parsed.path == "/host/hardware/poll" && matches!(parsed.method, RestMethod::Post) {
            if !crate::idrac::hw_events::poll_now() {
                return format_http_response(
                    409,
                    "text/plain; charset=utf-8",
                    b"unconfigured",
                    out,
                );
            }
            return format_http_response(200, "application/json", b"{\"ok\":true}", out);
        }
        return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
    }
    if parsed.path == "/host/clock" {
        if !matches!(parsed.method, RestMethod::Get) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        let mut body = [0u8; 64];
        let n = crate::mgmt::host_clock::status_json(&mut body);
        return format_http_response(200, "application/json", &body[..n], out);
    }
    // One poll for the Overview page: guests, address, clock, operator,
    // certificate. The page used to fetch five routes every 2 s and the
    // browser used six connections for them.
    if parsed.path == crate::mgmt::host_overview::HOST_OVERVIEW_PATH {
        if !matches!(parsed.method, RestMethod::Get) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        let mut body = [0u8; crate::mgmt::host_overview::OVERVIEW_BODY_CAP];
        let n = crate::mgmt::host_overview::overview_json(&mut body);
        if n == 0 {
            return format_http_response(500, "text/plain; charset=utf-8", b"overview", out);
        }
        return format_http_response(200, "application/json", &body[..n], out);
    }
    if parsed.path == "/host/panic" {
        if !matches!(parsed.method, RestMethod::Post) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::host_panic::note_request();
        return format_http_response(
            200,
            "application/json",
            b"{\"ok\":true,\"panic\":\"dump\"}",
            out,
        );
    }
    // ADR-021 D9. Overview saves the management address for the next boot.
    // This listener stays on the address it already bound.
    match crate::mgmt::host_addr::host_addr_rest(parsed.method, parsed.path, authorize()) {
        crate::mgmt::host_addr::HostAddrHttp::NotMine => {}
        crate::mgmt::host_addr::HostAddrHttp::Unauthorized => {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::host_addr::HostAddrHttp::Bad => {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        crate::mgmt::host_addr::HostAddrHttp::Json { status, len, body } => {
            return format_http_response(status, "application/json", &body[..len], out);
        }
    }
    // ADR-021 D12. Overview saves port roles for the next boot.
    // This boot's rings stay on the functions they already bound.
    match crate::mgmt::port_roles::host_ports_rest(parsed.method, parsed.path, authorize()) {
        crate::mgmt::port_roles::HostPortsHttp::NotMine => {}
        crate::mgmt::port_roles::HostPortsHttp::Unauthorized => {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::port_roles::HostPortsHttp::Bad => {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        crate::mgmt::port_roles::HostPortsHttp::Json { status, len, body } => {
            return format_http_response(status, "application/json", &body[..len], out);
        }
    }
    // SPA Overview: turn this chassis off. 200 is queued here. Firmware
    // coexist drains it, then VMXOFF and ResetSystem. Not a guest command.
    if parsed.path == crate::mgmt::host_power::HOST_POWEROFF_PATH {
        if !matches!(parsed.method, RestMethod::Post) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        crate::mgmt::host_power::note_spa_poweroff();
        crate::audit_log!(crate::audit::AuditEvent::HostPowerOff {
            source: crate::mgmt::host_power::SPA_POWEROFF_SOURCE,
        });
        return format_http_response(
            200,
            "application/json",
            b"{\"ok\":true,\"power\":\"off\"}",
            out,
        );
    }
    // E11 framebuffer and PS/2. Serial keys stay on POST /console/keys.
    // GET /console/fb
    // GET /console/fb/{slot}/{y}/{hash}
    // POST /console/kbd
    // POST /console/kbd/{slot}
    // POST /console/mouse
    // POST /console/mouse/{slot}
    if let Some(kind) = crate::mgmt::fb_console::classify_console(parsed.path) {
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        match kind {
            crate::mgmt::fb_console::ConsolePath::Bad => {
                return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
            }
            crate::mgmt::fb_console::ConsolePath::Fb { slot, y, hash } => {
                if !matches!(parsed.method, RestMethod::Get) {
                    return format_http_response(
                        400,
                        "text/plain; charset=utf-8",
                        b"bad request",
                        out,
                    );
                }
                return match crate::mgmt::fb_console::with_frame(slot, y, hash, |body| {
                    format_http_response(200, "application/octet-stream", body, out)
                }) {
                    Some(n) => n,
                    None => format_http_response(
                        404,
                        "application/json",
                        b"{\"ok\":false,\"reason\":\"nofb\"}",
                        out,
                    ),
                };
            }
            crate::mgmt::fb_console::ConsolePath::Mouse { slot } => {
                if !matches!(parsed.method, RestMethod::Post) {
                    return format_http_response(
                        400,
                        "text/plain; charset=utf-8",
                        b"bad request",
                        out,
                    );
                }
                return match crate::mgmt::fb_console::take_mouse(slot, http_body(raw).as_bytes()) {
                    crate::mgmt::fb_console::KbdResult::Bad => {
                        format_http_response(400, "text/plain; charset=utf-8", b"bad mouse", out)
                    }
                    crate::mgmt::fb_console::KbdResult::Idle => {
                        format_http_response(409, "text/plain; charset=utf-8", b"idle", out)
                    }
                    crate::mgmt::fb_console::KbdResult::Pushed(n) => {
                        let mut body = [0u8; 32];
                        let len = crate::mgmt::fb_console::pushed_json(n, &mut body);
                        format_http_response(200, "application/json", &body[..len], out)
                    }
                };
            }
            crate::mgmt::fb_console::ConsolePath::Kbd { slot } => {
                if !matches!(parsed.method, RestMethod::Post) {
                    return format_http_response(
                        400,
                        "text/plain; charset=utf-8",
                        b"bad request",
                        out,
                    );
                }
                return match crate::mgmt::fb_console::take_scancodes(
                    slot,
                    http_body(raw).as_bytes(),
                ) {
                    crate::mgmt::fb_console::KbdResult::Bad => {
                        format_http_response(400, "text/plain; charset=utf-8", b"bad hex", out)
                    }
                    crate::mgmt::fb_console::KbdResult::Idle => {
                        format_http_response(409, "text/plain; charset=utf-8", b"idle", out)
                    }
                    crate::mgmt::fb_console::KbdResult::Pushed(n) => {
                        let mut body = [0u8; 32];
                        let len = crate::mgmt::fb_console::pushed_json(n, &mut body);
                        format_http_response(200, "application/json", &body[..len], out)
                    }
                };
            }
        }
    }
    // M8.3: SPA keyboard → guest COM1. GET /logs/serial stays HV UART.
    if parsed.path == "/console/keys" {
        if !matches!(parsed.method, RestMethod::Post) {
            return format_http_response(400, "text/plain; charset=utf-8", b"bad request", out);
        }
        if !authorize() {
            return format_http_response(401, "text/plain; charset=utf-8", b"unauthorized", out);
        }
        let keys = http_body(raw).as_bytes();
        if keys.is_empty() {
            return format_http_response(400, "text/plain; charset=utf-8", b"empty keys", out);
        }
        let n = crate::mgmt::console::inject_operator_keys(
            crate::mgmt::console::FIRMWARE_CONSOLE_MODE,
            keys,
        );
        crate::mgmt::console::note_spa_keys_injected(n);
        if n == 0 {
            return format_http_response(503, "text/plain; charset=utf-8", b"fifo full", out);
        }
        return format_http_response(200, "application/json", b"{\"ok\":true}", out);
    }
    let req = RestRequest {
        method: parsed.method,
        path: parsed.path,
        auth_token: parsed.auth_token,
    };
    let allowed = authorize();
    let resp: RestResponse = if parsed.path == "/images" || parsed.path.starts_with("/images/") {
        dispatch_store_rest_authed(images, req, allowed)
    } else if parsed.path == "/iso/install"
        || (parsed.path.starts_with("/iso/") && parsed.path.ends_with("/install"))
    {
        dispatch_iso_install_rest_authed(images, iso_install, req, allowed)
    } else if is_guest_fw_path(parsed.path) {
        dispatch_guest_fw_rest_authed(req, allowed)
    } else if is_iso_uefi_path(parsed.path) {
        dispatch_iso_uefi_locked_authed(images, req, allowed)
    } else if is_iso_firmware_path(parsed.path) {
        dispatch_iso_firmware_locked_authed(images, req, allowed)
    } else if is_iso_attach_path(parsed.path) {
        dispatch_iso_attach_locked_authed(images, req, allowed)
    } else if parsed.path == "/iso/deploy" || parsed.path.starts_with("/iso/") {
        dispatch_iso_rest_authed(images, iso_plan, req, allowed)
    } else {
        dispatch_rest_authed(table, req, allowed)
    };
    let mut json_buf = [0u8; 320];
    let body = match resp.reply {
        Some(ApiReply::Record { .. })
        | Some(ApiReply::Listed { .. })
        | Some(ApiReply::Image { .. }) => format_reply_json(resp.reply, &mut json_buf),
        other => reply_body(other).as_bytes(),
    };
    let ctype = if body.is_empty() {
        "text/plain; charset=utf-8"
    } else {
        "application/json"
    };
    format_http_response(resp.status, ctype, body, out)
}

/// True when HTTP package props hold (codec + auth wire + SPA + gap).
pub fn prop_http_mgmt_package() -> bool {
    let _ = BRINGUP_AUTH_TOKEN;
    let raw = "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let p = parse_http_request(raw).expect("spa get");
    if !p.is_spa {
        return false;
    }
    let raw_rest = "GET /vms HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n";
    let p2 = parse_http_request(raw_rest).expect("rest get");
    if p2.is_spa || p2.auth_token != Some(BRINGUP_AUTH_TOKEN) {
        return false;
    }
    if extract_bearer_token("Bearer raynu-v-bringup") != Some(BRINGUP_AUTH_TOKEN) {
        return false;
    }
    if !auth_allows(Some(BRINGUP_AUTH_TOKEN)) {
        return false;
    }
    let mut table = VmTable::new();
    let mut images = ImageTable::new();
    let mut iso_plan = IsoDeployPlan::empty();
    let mut iso_install = InstallToDiskPlan::empty();
    // SPA HTML can exceed 8 KiB; keep in sync with host/UEFI serve buffers.
    let mut out = [0u8; HTTP_RESPONSE_CAP];
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        raw,
        &mut out,
    )
    .unwrap_or(0);
    if n == 0 {
        return false;
    }
    let s = core::str::from_utf8(&out[..n]).unwrap_or("");
    s.contains("HTTP/1.1 200")
        && s.contains("text/html")
        && HTTP_GAP_NOTE.contains("CLOSED M7.1")
        && M7_HTTP_OK_MARKER == "RAYNU-V-M7-HTTP-OK"
        && HTTP_LAB_NOTE.contains("plaintext HTTP remains a lab fallback")
}

#[cfg(test)]
#[path = "http_test.rs"]
mod http_test;
