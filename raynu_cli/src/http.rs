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
    validate_path(&req.path)?;
    let has = |name: &str| {
        req.headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case(name))
    };
    let mut headers: Vec<(String, String)> = vec![
        ("Host".into(), t.host_header()),
        ("User-Agent".into(), USER_AGENT.into()),
        ("Connection".into(), "close".into()),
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
            return Ok(resp);
        }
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
        return Ok(resp);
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

    pub fn send(&self, req: &Request) -> Result<Response> {
        let (wire, log) = encode_request(&self.target, req, self.token.as_deref())?;
        self.trace(&log);
        let mut sock = Timed {
            sock: self.connect()?,
            deadline: Instant::now() + self.timeout,
        };
        let resp = match &self.tls {
            None => exchange(&mut sock, &wire)?,
            Some(setup) => {
                let name = tls::server_name(&self.target.host)?;
                let mut conn = rustls::ClientConnection::new(setup.config.clone(), name)
                    .map_err(|e| Error::tls(format!("TLS setup failed: {e}")))?;
                while conn.is_handshaking() {
                    if let Err(e) = conn.complete_io(&mut sock) {
                        if let Some(t) = e.get_ref().and_then(|i| i.downcast_ref::<rustls::Error>())
                        {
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
                let mut stream = rustls::Stream::new(&mut conn, &mut sock);
                exchange(&mut stream, &wire)?
            }
        };
        self.trace(&format!("< HTTP/1.1 {} {}\n", resp.status, resp.reason));
        Ok(resp)
    }
}

fn exchange<S: Read + Write>(s: &mut S, wire: &[u8]) -> Result<Response> {
    if let Err(e) = s.write_all(wire).and_then(|_| s.flush()) {
        let err = io_error("sending request", &e);
        // A server that rejects early may answer and close mid-write.
        if matches!(
            e.kind(),
            io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
        ) {
            if let Ok(r) = read_response(s) {
                return Ok(r);
            }
        }
        return Err(err);
    }
    read_response(s)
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
