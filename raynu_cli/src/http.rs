//! HTTP/1.1 client over TCP or TLS. One request per connection.

use crate::config::REDACTED;
use crate::error::{Error, Result};
use crate::json::Json;
use crate::tls::{self, TlsSetup, Trust, Versions};
use std::cell::RefCell;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

pub const USER_AGENT: &str = concat!("raynu-cli/", env!("CARGO_PKG_VERSION"));
const MAX_HEAD: usize = 64 * 1024;
const MAX_BODY: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    explicit_port: bool,
}

impl Target {
    /// `https://host[:port]` or `http://host[:port]`. A bare host means https.
    pub fn parse(url: &str) -> Result<Target> {
        let bad = |why: &str| Error::usage(format!("invalid host URL '{url}': {why}"));
        let (tls, rest) = match url.split_once("://") {
            Some((s, r)) if s.eq_ignore_ascii_case("https") => (true, r),
            Some((s, r)) if s.eq_ignore_ascii_case("http") => (false, r),
            Some(_) => return Err(bad("scheme must be https:// or http://")),
            None => (true, url),
        };
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        if rest.contains(['/', '?', '#', '@']) {
            return Err(bad(
                "expected scheme://host[:port] with no path or credentials",
            ));
        }
        let (host, port) = if let Some(r) = rest.strip_prefix('[') {
            let (h, tail) = r.split_once(']').ok_or_else(|| bad("missing ']'"))?;
            if h.parse::<std::net::Ipv6Addr>().is_err() {
                return Err(bad("bad IPv6 address"));
            }
            match tail {
                "" => (h, None),
                t => (h, Some(t.strip_prefix(':').ok_or_else(|| bad("bad port"))?)),
            }
        } else {
            match rest.split_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (rest, None),
            }
        };
        if host.is_empty() {
            return Err(bad("missing host"));
        }
        let host = host.to_ascii_lowercase();
        tls::server_name(&host).map_err(|_| bad("bad host name"))?;
        let explicit_port = port.is_some();
        let port = match port {
            Some(p) => p
                .parse::<u16>()
                .ok()
                .filter(|n| *n != 0 && p.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| bad("bad port"))?,
            None if tls => 443,
            None => 80,
        };
        Ok(Target {
            tls,
            host,
            port,
            explicit_port,
        })
    }

    pub fn same_endpoint(&self, other: &Target) -> bool {
        self.tls == other.tls && self.host == other.host && self.port == other.port
    }

    fn authority(&self, with_port: bool) -> String {
        let h = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if with_port {
            format!("{h}:{}", self.port)
        } else {
            h
        }
    }

    pub fn host_header(&self) -> String {
        self.authority(self.explicit_port)
    }

    pub fn url(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{scheme}://{}", self.host_header())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Delete,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Delete => "DELETE",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

// Bodies can carry passwords and private keys.
impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {} ({} body bytes)",
            self.method.as_str(),
            self.path,
            self.body.len()
        )
    }
}

impl Request {
    pub fn new(method: Method, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            headers: Vec::new(),
            body: Vec::new(),
        }
    }
    pub fn get(path: impl Into<String>) -> Self {
        Self::new(Method::Get, path)
    }
    pub fn post(path: impl Into<String>) -> Self {
        Self::new(Method::Post, path)
    }
    pub fn delete(path: impl Into<String>) -> Self {
        Self::new(Method::Delete, path)
    }
    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }
    pub fn body(mut self, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self.header("Content-Type", content_type)
    }
}

pub fn validate_path(path: &str) -> Result<()> {
    if !path.starts_with('/') {
        return Err(Error::usage("API path must start with '/'"));
    }
    if path.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(Error::usage(
            "API path must not contain whitespace or control characters",
        ));
    }
    Ok(())
}

pub fn validate_header(k: &str, v: &str) -> Result<()> {
    let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
    if k.is_empty() || !k.bytes().all(token) {
        return Err(Error::usage(format!("invalid header name '{k}'")));
    }
    if v.chars().any(|c| c.is_control() && c != '\t') {
        return Err(Error::usage(format!("invalid value for header {k}")));
    }
    Ok(())
}

pub fn validate_token(t: &str) -> Result<()> {
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Error::auth(
            "bearer token is empty or contains invalid characters",
        ));
    }
    Ok(())
}

fn is_secret_header(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    ["auth", "cookie", "token", "secret", "password", "key"]
        .iter()
        .any(|s| k.contains(s))
}

pub fn redact_header(k: &str, v: &str) -> String {
    if !is_secret_header(k) {
        return format!("{k}: {v}");
    }
    match v.split_once(' ') {
        Some((scheme, _)) if k.eq_ignore_ascii_case("authorization") => {
            format!("{k}: {scheme} {REDACTED}")
        }
        _ => format!("{k}: {REDACTED}"),
    }
}

/// Serialize a request. Returns the wire bytes and the redacted head.
pub fn encode_request(t: &Target, req: &Request, token: Option<&str>) -> Result<(Vec<u8>, String)> {
    encode(t, req, token, "close")
}

fn encode(
    t: &Target,
    req: &Request,
    token: Option<&str>,
    connection: &str,
) -> Result<(Vec<u8>, String)> {
    validate_path(&req.path)?;
    let has = |name: &str| {
        req.headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case(name))
    };
    let mut headers: Vec<(String, String)> = vec![
        ("Host".into(), t.host_header()),
        ("User-Agent".into(), USER_AGENT.into()),
        ("Connection".into(), connection.into()),
    ];
    if let Some(tok) = token {
        if !has("authorization") {
            validate_token(tok)?;
            headers.push(("Authorization".into(), format!("Bearer {tok}")));
        }
    }
    for (k, v) in &req.headers {
        validate_header(k, v)?;
        // The firmware matches this header name case-sensitively.
        let k = if k.eq_ignore_ascii_case("authorization") {
            "Authorization".to_string()
        } else if k.eq_ignore_ascii_case("x-raynu-filename") {
            "X-Raynu-Filename".to_string()
        } else {
            k.clone()
        };
        headers.push((k, v.clone()));
    }
    if req.method != Method::Get || !req.body.is_empty() {
        headers.push(("Content-Length".into(), req.body.len().to_string()));
    }
    let line = format!("{} {} HTTP/1.1", req.method.as_str(), req.path);
    let mut wire = format!("{line}\r\n").into_bytes();
    let mut log = format!("> {line}\n");
    for (k, v) in &headers {
        wire.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
        log.push_str(&format!("> {}\n", redact_header(k, v)));
    }
    wire.extend_from_slice(b"\r\n");
    wire.extend_from_slice(&req.body);
    Ok((wire, log))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Result<Json> {
        Json::parse_bytes(&self.body)
            .map_err(|e| Error::general(format!("unexpected response from server: {}", e.msg)))
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

fn proto(msg: &str) -> Error {
    Error::network(format!("malformed HTTP response: {msg}"))
}

struct Reader<'a> {
    src: &'a mut dyn Read,
    buf: Vec<u8>,
    pos: usize,
    eof: bool,
}

impl Reader<'_> {
    fn avail(&self) -> &[u8] {
        &self.buf[self.pos..]
    }

    /// Read more bytes. False at end of stream.
    fn fill(&mut self) -> Result<bool> {
        if self.eof {
            return Ok(false);
        }
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let mut tmp = [0u8; 16 * 1024];
        loop {
            match self.src.read(&mut tmp) {
                Ok(0) => {
                    self.eof = true;
                    return Ok(false);
                }
                Ok(n) => {
                    self.buf.extend_from_slice(&tmp[..n]);
                    return Ok(true);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // The firmware closes TCP without a TLS close_notify.
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    self.eof = true;
                    return Ok(false);
                }
                Err(e) => return Err(io_error("reading response", &e)),
            }
        }
    }

    fn line(&mut self, limit: usize) -> Result<String> {
        loop {
            if let Some(i) = self.avail().iter().position(|&b| b == b'\n') {
                let mut l = &self.avail()[..i];
                if l.last() == Some(&b'\r') {
                    l = &l[..l.len() - 1];
                }
                let s = String::from_utf8_lossy(l).into_owned();
                self.pos += i + 1;
                return Ok(s);
            }
            if self.avail().len() > limit {
                return Err(proto("header too long"));
            }
            if !self.fill()? {
                return Err(Error::network(
                    "connection closed before the response was complete",
                ));
            }
        }
    }

    fn take(&mut self, n: usize, out: &mut Vec<u8>) -> Result<()> {
        let mut left = n;
        while left > 0 {
            if self.avail().is_empty() && !self.fill()? {
                return Err(Error::network(
                    "connection closed in the middle of the response body",
                ));
            }
            let k = left.min(self.avail().len());
            out.extend_from_slice(&self.avail()[..k]);
            self.pos += k;
            left -= k;
        }
        Ok(())
    }
}

pub fn read_response(src: &mut dyn Read) -> Result<Response> {
    read_framed(src).map(|(r, _)| r)
}

/// Whether the connection may carry another request after `resp`.
fn reusable(version: &str, resp: &Response, leftover: bool) -> bool {
    let all = |name: &'static str| {
        resp.headers
            .iter()
            .filter(move |(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    let has_token = |tok: &str| {
        all("connection")
            .flat_map(|v| v.split(','))
            .any(|t| t.trim().eq_ignore_ascii_case(tok))
    };
    if leftover || has_token("close") || (version == "HTTP/1.0" && !has_token("keep-alive")) {
        return false;
    }
    let te: Vec<&str> = all("transfer-encoding").collect();
    let cl: Vec<&str> = all("content-length").collect();
    // Ambiguous framing: never trust where the next response starts.
    match (te.as_slice(), cl.as_slice()) {
        ([], [_] | []) => true,
        ([t], []) => t.eq_ignore_ascii_case("chunked"),
        _ => false,
    }
}

/// Read one response and report whether the stream can be reused.
fn read_framed(src: &mut dyn Read) -> Result<(Response, bool)> {
    let mut r = Reader {
        src,
        buf: Vec::new(),
        pos: 0,
        eof: false,
    };
    loop {
        let status_line = r.line(MAX_HEAD)?;
        let mut parts = status_line.splitn(3, ' ');
        let version = parts.next().unwrap_or("");
        if !version.starts_with("HTTP/1.") {
            return Err(proto("not an HTTP/1.x status line"));
        }
        let status = parts
            .next()
            .filter(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(|| proto("bad status code"))?;
        let reason = parts.next().unwrap_or("").to_string();
        let mut headers = Vec::new();
        let mut used = status_line.len();
        loop {
            let l = r.line(MAX_HEAD)?;
            if l.is_empty() {
                break;
            }
            used += l.len();
            if used > MAX_HEAD {
                return Err(proto("headers too long"));
            }
            let (k, v) = l.split_once(':').ok_or_else(|| proto("bad header line"))?;
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
        if (100..200).contains(&status) {
            continue;
        }
        let mut resp = Response {
            status,
            reason,
            headers,
            body: Vec::new(),
        };
        if status == 204 || status == 304 {
            let keep = reusable(version, &resp, !r.avail().is_empty());
            return Ok((resp, keep));
        }
        let mut framed = true;
        let chunked = resp
            .header("transfer-encoding")
            .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
        let mut body = Vec::new();
        if chunked {
            loop {
                let l = r.line(1024)?;
                let size = l.split(';').next().unwrap_or("").trim();
                if size.is_empty() || !size.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(proto("bad chunk size"));
                }
                let n = usize::from_str_radix(size, 16).map_err(|_| proto("bad chunk size"))?;
                if n == 0 {
                    while !r.line(MAX_HEAD)?.is_empty() {}
                    break;
                }
                if n > MAX_BODY - body.len() {
                    return Err(proto("body too large"));
                }
                r.take(n, &mut body)?;
                if !r.line(2)?.is_empty() {
                    return Err(proto("bad chunk terminator"));
                }
            }
        } else if let Some(cl) = resp.header("content-length") {
            let n = Some(cl)
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or_else(|| proto("bad Content-Length"))?;
            if n > MAX_BODY {
                return Err(proto("body too large"));
            }
            // Stop here: the firmware may keep the connection open.
            r.take(n, &mut body)?;
        } else {
            framed = false;
            loop {
                body.extend_from_slice(r.avail());
                r.pos = r.buf.len();
                if body.len() > MAX_BODY {
                    return Err(proto("body too large"));
                }
                if !r.fill()? {
                    break;
                }
            }
        }
        resp.body = body;
        let keep = framed && reusable(version, &resp, !r.avail().is_empty());
        return Ok((resp, keep));
    }
}

fn io_error(what: &str, e: &io::Error) -> Error {
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
            Error::network(format!("timed out {what}"))
        }
        _ => Error::network(format!("error {what}: {e}")),
    }
}

/// Socket whose reads and writes share one deadline for the exchange.
struct Timed {
    sock: TcpStream,
    deadline: Instant,
}

impl Timed {
    fn left(&self) -> io::Result<Duration> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            Err(io::Error::new(io::ErrorKind::TimedOut, "deadline"))
        } else {
            Ok(left)
        }
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // macOS rejects setsockopt once the peer has closed; the read still works.
        let _ = self.sock.set_read_timeout(Some(self.left()?));
        self.sock.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = self.sock.set_write_timeout(Some(self.left()?));
        self.sock.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.sock.flush()
    }
}

pub struct Client {
    pub target: Target,
    token: Option<String>,
    timeout: Duration,
    tls: Option<TlsSetup>,
    addrs: RefCell<Vec<SocketAddr>>,
    pub log: Option<RefCell<Box<dyn Write>>>,
}

impl Client {
    pub fn new(
        target: Target,
        token: Option<String>,
        timeout: Duration,
        trust: &Trust,
        versions: Versions,
    ) -> Result<Client> {
        if let Some(t) = &token {
            validate_token(t)?;
        }
        let tls = if target.tls {
            Some(tls::setup(trust, versions)?)
        } else {
            None
        };
        Ok(Client {
            target,
            token,
            timeout,
            tls,
            addrs: RefCell::default(),
            log: None,
        })
    }

    pub fn has_token(&self) -> bool {
        self.token.is_some()
    }

    pub fn set_token(&mut self, token: Option<String>) {
        self.token = token;
    }

    fn trace(&self, s: &str) {
        if let Some(log) = &self.log {
            let _ = log.borrow_mut().write_all(s.as_bytes());
        }
    }

    fn resolve(&self) -> Result<Vec<SocketAddr>> {
        if !self.addrs.borrow().is_empty() {
            return Ok(self.addrs.borrow().clone());
        }
        let (host, port) = (self.target.host.clone(), self.target.port);
        let mut addrs = if let Ok(ip) = host.parse::<IpAddr>() {
            vec![SocketAddr::new(ip, port)]
        } else {
            let (tx, rx) = std::sync::mpsc::channel();
            let h = host.clone();
            std::thread::spawn(move || {
                let _ = tx.send(
                    (h.as_str(), port)
                        .to_socket_addrs()
                        .map(|a| a.collect::<Vec<_>>()),
                );
            });
            rx.recv_timeout(self.timeout)
                .map_err(|_| Error::network(format!("timed out resolving {host}")))?
                .map_err(|e| Error::network(format!("cannot resolve {host}: {e}")))?
        };
        if addrs.is_empty() {
            return Err(Error::network(format!("cannot resolve {host}")));
        }
        // The firmware listener is IPv4 only.
        addrs.sort_by_key(|a| a.is_ipv6());
        *self.addrs.borrow_mut() = addrs.clone();
        Ok(addrs)
    }

    fn connect(&self) -> Result<TcpStream> {
        let addrs = self.resolve()?;
        let mut last = None;
        // The firmware listener has no accept queue and can reset a SYN
        // that arrives right after the previous connection. Nothing has
        // been sent yet, so a short retry is safe for every method.
        for attempt in 0..3u64 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(100 * attempt));
            }
            for a in &addrs {
                match TcpStream::connect_timeout(a, self.timeout) {
                    Ok(s) => {
                        let _ = s.set_nodelay(true);
                        return Ok(s);
                    }
                    Err(e) => last = Some(e),
                }
            }
            let retry = matches!(
                last.as_ref().map(io::Error::kind),
                Some(io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionReset)
            );
            if !retry {
                break;
            }
        }
        let e = last.unwrap_or_else(|| io::Error::other("no address"));
        let mut err = io_error(&format!("connecting to {}", self.target.url()), &e);
        if self.target.tls && !self.target.explicit_port {
            err.msg.push_str(&format!(
                "\n  RayNu-V usually listens on port 8443: try --host {}:8443",
                self.target.url()
            ));
        }
        Err(err)
    }

    fn open(&self) -> Result<Conn> {
        let mut sock = Timed {
            sock: self.connect()?,
            deadline: Instant::now() + self.timeout,
        };
        let Some(setup) = &self.tls else {
            return Ok(Conn(Stream::Plain(sock)));
        };
        let name = tls::server_name(&self.target.host)?;
        let mut conn = rustls::ClientConnection::new(setup.config.clone(), name)
            .map_err(|e| Error::tls(format!("TLS setup failed: {e}")))?;
        while conn.is_handshaking() {
            if let Err(e) = conn.complete_io(&mut sock) {
                if let Some(t) = e.get_ref().and_then(|i| i.downcast_ref::<rustls::Error>()) {
                    return Err(setup.explain(&self.target.host, t));
                }
                return Err(io_error(
                    &format!("during TLS handshake with {}", self.target.url()),
                    &e,
                ));
            }
        }
        if let Some(v) = conn.protocol_version() {
            self.trace(&format!("* {v:?}\n"));
        }
        Ok(Conn(Stream::Tls(Box::new(rustls::StreamOwned::new(
            conn, sock,
        )))))
    }

    fn trace_status(&self, resp: &Response) {
        self.trace(&format!("< HTTP/1.1 {} {}\n", resp.status, resp.reason));
    }

    pub fn send(&self, req: &Request) -> Result<Response> {
        let (wire, log) = encode_request(&self.target, req, self.token.as_deref())?;
        self.trace(&log);
        let (resp, _) = exchange(&mut self.open()?.0, &wire)?;
        self.trace_status(&resp);
        Ok(resp)
    }

    /// A session that carries consecutive requests over one connection.
    pub fn keep_alive(&self) -> KeepAliveSession<'_> {
        KeepAliveSession {
            client: self,
            conn: RefCell::new(None),
        }
    }
}

enum Stream {
    Plain(Timed),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, Timed>>),
}

impl Stream {
    fn timed(&mut self) -> &mut Timed {
        match self {
            Stream::Plain(t) => t,
            Stream::Tls(s) => &mut s.sock,
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(t) => t.read(buf),
            Stream::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(t) => t.write(buf),
            Stream::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Stream::Plain(t) => t.flush(),
            Stream::Tls(s) => s.flush(),
        }
    }
}

struct Conn(Stream);

impl Conn {
    /// An idle connection should have nothing to read. EOF, an error, or
    /// stray bytes mean the server has closed it or is out of step.
    fn idle_alive(&self) -> bool {
        let sock = match &self.0 {
            Stream::Plain(t) => &t.sock,
            Stream::Tls(s) => &s.sock.sock,
        };
        if sock.set_nonblocking(true).is_err() {
            return false;
        }
        let alive =
            matches!(sock.peek(&mut [0u8; 1]), Err(e) if e.kind() == io::ErrorKind::WouldBlock);
        sock.set_nonblocking(false).is_ok() && alive
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        // A plain FIN, as on every other request. The firmware treats a TLS
        // close_notify as a failed handshake and logs a warning.
        let _ = self.0.timed().sock.shutdown(std::net::Shutdown::Write);
    }
}

/// Persistent HTTP/1.1 connection for a run of requests. The connection
/// opens on first use, is replaced after any transport error, and closes
/// when the session is dropped.
pub struct KeepAliveSession<'c> {
    client: &'c Client,
    conn: RefCell<Option<Conn>>,
}

impl KeepAliveSession<'_> {
    pub fn send(&self, req: &Request) -> Result<Response> {
        let c = self.client;
        let (wire, log) = encode(&c.target, req, c.token.as_deref(), "keep-alive")?;
        c.trace(&log);
        // Taken out so that any error below drops the connection.
        let cached = self.conn.borrow_mut().take();
        let mut conn = match cached.filter(|c| c.idle_alive()) {
            Some(mut conn) => {
                c.trace("* reusing connection\n");
                conn.0.timed().deadline = Instant::now() + c.timeout;
                conn
            }
            None => c.open()?,
        };
        let (resp, keep) = exchange(&mut conn.0, &wire)?;
        c.trace_status(&resp);
        if keep {
            *self.conn.borrow_mut() = Some(conn);
        }
        Ok(resp)
    }

    pub fn close(&self) {
        self.conn.borrow_mut().take();
    }
}

/// Returns the response and whether the stream can carry another request.
fn exchange<S: Read + Write>(s: &mut S, wire: &[u8]) -> Result<(Response, bool)> {
    if let Err(e) = s.write_all(wire).and_then(|_| s.flush()) {
        let err = io_error("sending request", &e);
        // A server that rejects early may answer and close mid-write.
        if matches!(
            e.kind(),
            io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
        ) {
            if let Ok(r) = read_response(s) {
                return Ok((r, false));
            }
        }
        return Err(err);
    }
    read_framed(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(raw: &[u8]) -> Result<Response> {
        read_response(&mut &raw[..])
    }

    #[test]
    fn urls() {
        let t = Target::parse("https://10.99.99.223").unwrap();
        assert_eq!(
            (t.tls, t.port, t.host_header()),
            (true, 443, "10.99.99.223".into())
        );
        let t = Target::parse("https://10.99.99.223:8443/").unwrap();
        assert_eq!(t.host_header(), "10.99.99.223:8443");
        assert_eq!(
            Target::parse("raynu.lab").unwrap().url(),
            "https://raynu.lab"
        );
        let t = Target::parse("http://[::1]:8080").unwrap();
        assert_eq!(
            (t.tls, t.host.as_str(), t.host_header()),
            (false, "::1", "[::1]:8080".into())
        );
        assert_eq!(Target::parse("http://h").unwrap().port, 80);
        for bad in [
            "ftp://h",
            "https://",
            "https://h/x",
            "https://u@h",
            "https://h:0",
            "https://h:x",
            "https://h:+1",
            "https://a b",
        ] {
            assert_eq!(Target::parse(bad).unwrap_err().exit_code(), 2, "{bad}");
        }
    }

    #[test]
    fn request_encoding_and_redaction() {
        let t = Target::parse("https://h:8443").unwrap();
        let (w, log) = encode_request(&t, &Request::get("/vms"), Some("sekrit")).unwrap();
        assert_eq!(
            String::from_utf8(w).unwrap(),
            "GET /vms HTTP/1.1\r\nHost: h:8443\r\nUser-Agent: raynu-cli/0.1.0\r\nConnection: close\r\nAuthorization: Bearer sekrit\r\n\r\n"
        );
        assert!(log.contains("Authorization: Bearer <redacted>"));
        assert!(!log.contains("sekrit"));
        for m in [Method::Post, Method::Delete] {
            let (w, _) = encode_request(&t, &Request::new(m, "/x"), None).unwrap();
            assert!(String::from_utf8(w)
                .unwrap()
                .ends_with("Content-Length: 0\r\n\r\n"));
        }
        let r = Request::post("/auth/login").body("text/plain", "u\nhunter22");
        let (w, log) = encode_request(&t, &r, None).unwrap();
        assert!(w.ends_with(b"Content-Length: 10\r\n\r\nu\nhunter22"));
        assert!(!log.contains("hunter22") && !format!("{r:?}").contains("hunter22"));
        assert!(encode_request(&t, &Request::get("/x"), Some("a\r\nb")).is_err());
        assert!(encode_request(&t, &Request::get("/x").header("A", "b\r\nC: d"), None).is_err());
        assert_eq!(redact_header("Cookie", "a=b"), "Cookie: <redacted>");
    }

    #[test]
    fn reuse_rules() {
        let keep = |raw: &str| read_framed(&mut raw.as_bytes()).unwrap().1;
        assert!(keep(
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\n{}"
        ));
        assert!(keep(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n"
        ));
        assert!(keep(
            "HTTP/1.0 200 OK\r\nContent-Length: 0\r\nConnection: Keep-Alive\r\n\r\n"
        ));
        for no in [
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: Close\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: keep-alive, close\r\n\r\n",
            "HTTP/1.1 200 OK\r\n\r\nbody",
            "HTTP/1.0 200 OK\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nab",
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nContent-Length: 5\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 0\r\n\r\n0\r\n\r\n",
        ] {
            assert!(!keep(no), "{no:?}");
        }
    }

    /// Serve scripted replies. `None` closes the connection without replying.
    fn scripted(
        script: Vec<Option<(&'static str, u64)>>,
    ) -> (Client, std::thread::JoinHandle<Vec<usize>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let t = Target::parse(&format!("http://{}", l.local_addr().unwrap())).unwrap();
        let h = std::thread::spawn(move || {
            let mut conns = Vec::new();
            let mut cur: Option<TcpStream> = None;
            let mut n = 0;
            for step in script {
                let mut buf = Vec::new();
                loop {
                    let s = cur.get_or_insert_with(|| {
                        n += 1;
                        l.accept().unwrap().0
                    });
                    let mut b = [0u8; 1024];
                    match s.read(&mut b) {
                        Ok(0) | Err(_) => cur = None,
                        Ok(k) => {
                            buf.extend_from_slice(&b[..k]);
                            if buf.ends_with(b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }
                assert!(String::from_utf8_lossy(&buf).contains("Connection: keep-alive"));
                conns.push(n);
                match step {
                    Some((reply, delay)) => {
                        std::thread::sleep(Duration::from_millis(delay));
                        let s = cur.as_mut().unwrap();
                        s.write_all(reply.as_bytes()).unwrap();
                        if !reply.contains("Content-Length") && !reply.contains("chunked") {
                            cur = None;
                        }
                    }
                    None => cur = None,
                }
            }
            // The client must close when the session ends.
            if let Some(mut s) = cur {
                s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                assert_eq!(s.read(&mut [0u8; 1]).unwrap(), 0);
            }
            conns
        });
        let c = Client::new(
            t,
            None,
            Duration::from_millis(600),
            &Trust::System,
            Versions::Any,
        )
        .unwrap();
        (c, h)
    }

    #[test]
    fn keep_alive_session() {
        const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        const CHUNKED: &str =
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n";
        const CLOSE: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
        const EOF: &str = "HTTP/1.1 200 OK\r\n\r\n{}";
        // Three 250 ms replies exceed the 600 ms timeout in total, so each
        // exchange needs its own deadline.
        let (c, h) = scripted(vec![
            Some((OK, 250)),
            Some((CHUNKED, 250)),
            Some((OK, 250)),
            None,
            Some((CLOSE, 0)),
            Some((EOF, 0)),
            Some((OK, 0)),
        ]);
        let s = c.keep_alive();
        let get = || s.send(&Request::get("/x"));
        for _ in 0..3 {
            assert_eq!(get().unwrap().body, b"{}");
        }
        assert!(get().unwrap_err().is_transient());
        for _ in 0..3 {
            assert_eq!(get().unwrap().body, b"{}");
        }
        drop(s);
        assert_eq!(h.join().unwrap(), [1, 1, 1, 1, 2, 3, 4]);
    }

    #[test]
    fn responses() {
        let r = resp(b"HTTP/1.1 409 OK\r\ncontent-LENGTH: 2\r\nX-A: b\r\n\r\nhiextra").unwrap();
        assert_eq!(
            (r.status, r.body.as_slice(), r.header("x-a")),
            (409, &b"hi"[..], Some("b"))
        );
        assert_eq!(
            resp(b"HTTP/1.0 200 OK\r\n\r\nall of it").unwrap().body,
            b"all of it"
        );
        let r = resp(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3;x=1\r\nabc\r\nA\r\n0123456789\r\n0\r\nT: 1\r\n\r\n").unwrap();
        assert_eq!(r.body, b"abc0123456789");
        assert_eq!(
            resp(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 204\r\n\r\n")
                .unwrap()
                .status,
            204
        );
        for bad in [
            &b""[..],
            b"SSH-2.0\r\n\r\n",
            b"HTTP/1.1 2000 OK\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nab",
            b"HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\n",
        ] {
            assert_eq!(resp(bad).unwrap_err().exit_code(), 4);
        }
    }
}
