//! Loopback server backed by the real firmware dispatchers.

#![allow(dead_code)]

use r640_hypervisor::mgmt::{self, api::RestMethod};
use raynu_cli::app::{run, Ctx};
use raynu_cli::tls::{hex, sha256, Versions};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

pub const LAB: &str = "raynu-v-bringup";
pub const LAB_KEY: &[u8] = include_bytes!("../../../assets/tls/lab.key.der");

/// Firmware state is process-global, so one server at a time.
static LOCK: Mutex<()> = Mutex::new(());

pub fn pem(label: &str, der: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::new();
    for c in der.chunks(3) {
        let v = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                b64.push(T[((v >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                b64.push('=');
            }
        }
    }
    let lines: Vec<&str> = b64
        .as_bytes()
        .chunks(64)
        .map(|l| std::str::from_utf8(l).unwrap())
        .collect();
    format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        lines.join("\n")
    )
}

/// The firmware only holds RSA-2048 keys and rcgen's ring backend cannot
/// generate those, so fresh certificates are minted over the lab key.
pub fn rsa_key() -> rcgen::KeyPair {
    let der = rustls_pki_types::PrivatePkcs8KeyDer::from(LAB_KEY.to_vec());
    rcgen::KeyPair::from_pkcs8_der_and_sign_algo(&der, &rcgen::PKCS_RSA_SHA256).unwrap()
}

pub fn params(cn: &str, sans: &[&str]) -> rcgen::CertificateParams {
    let mut p =
        rcgen::CertificateParams::new(sans.iter().map(|s| s.to_string()).collect::<Vec<_>>())
            .unwrap();
    p.distinguished_name.push(rcgen::DnType::CommonName, cn);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    p.serial_number = Some((nanos >> 1).into());
    p
}

pub fn self_signed() -> Vec<u8> {
    params("raynu-cli-test", &["127.0.0.1", "localhost"])
        .self_signed(&rsa_key())
        .unwrap()
        .der()
        .to_vec()
}

pub fn install_cert(der: &[u8]) {
    let body = pem("CERTIFICATE", der) + &pem("PRIVATE KEY", LAB_KEY);
    match mgmt::host_cert::host_cert_rest(RestMethod::Post, "/host/cert", true, &body) {
        mgmt::host_cert::HostCertHttp::Json { status: 200, .. } => {}
        _ => panic!("firmware refused the test certificate"),
    }
}

pub fn fingerprint(der: &[u8]) -> String {
    hex(&sha256(der))
}

#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub head: String,
    pub body: Vec<u8>,
    /// Index of the connection that carried this request, from 1.
    pub conn: usize,
}

impl Seen {
    fn parse(raw: &[u8]) -> Seen {
        let end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&raw[..end]).into_owned();
        let mut parts = head.split(' ');
        Seen {
            method: parts.next().unwrap().into(),
            path: parts.next().unwrap().into(),
            body: raw[end + 4..].to_vec(),
            head,
            conn: 0,
        }
    }
    pub fn header(&self, k: &str) -> Option<&str> {
        self.head
            .lines()
            .skip(1)
            .filter_map(|l| l.split_once(": "))
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v)
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

pub enum Act {
    Pass,
    /// Close without dispatching.
    Drop,
    /// Dispatch, then close without answering.
    DropAfter,
    Reply(Vec<u8>),
    Edit(Box<dyn FnOnce(Vec<u8>) -> Vec<u8>>),
    Hang,
    /// Dispatch, reply, then close without announcing it.
    PassThenClose,
}

type Hook = Box<dyn FnMut(&Seen) -> Act + Send>;

pub fn http(status: u16, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

#[derive(Default)]
struct State {
    seen: Vec<Seen>,
    hook: Option<Hook>,
    conns: usize,
}

fn dispatch(raw: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; mgmt::http::HTTP_RESPONSE_CAP];
    // Same order as `wrap_session_try_exchange` in mgmt/host_nic_listen.rs.
    let n = mgmt::fw_update::update_http_response(raw, &mut out)
        .or_else(|| mgmt::iso_library::library_http_response(raw, &mut out))
        .or_else(|| mgmt::disk_xfer::disk_xfer_http_response(raw, &mut out))
        .unwrap_or_else(|| {
            let mut t = mgmt::VmTable::new();
            let mut i = mgmt::datastore::ImageTable::new();
            let mut p = mgmt::iso::IsoDeployPlan::empty();
            let mut d = mgmt::iso_install::InstallToDiskPlan::empty();
            let s = std::str::from_utf8(raw).unwrap_or("");
            mgmt::http::handle_http_request(&mut t, &mut i, &mut p, &mut d, s, &mut out)
                .unwrap_or(0)
        });
    out.truncate(n);
    out
}

fn opened(st: &Mutex<State>) {
    st.lock().unwrap().conns += 1;
}

/// Reply bytes and whether to close afterwards.
fn handle(st: &Mutex<State>, raw: &[u8]) -> Option<(Vec<u8>, bool)> {
    let mut seen = Seen::parse(raw);
    let act = {
        let mut s = st.lock().unwrap();
        seen.conn = s.conns;
        s.seen.push(seen.clone());
        match s.hook.as_mut() {
            Some(h) => h(&seen),
            None => Act::Pass,
        }
    };
    // Mirrors `wrap_session_try_exchange`: upload routes stay open even
    // when the client asked to close.
    let upload =
        raw.starts_with(b"POST /perc/library/") || raw.starts_with(b"POST /host/update/chunk/");
    let close = !upload && mgmt::tls_coexist::http_request_wants_close(raw);
    let reply = match act {
        Act::Pass => dispatch(raw),
        Act::PassThenClose => return Some((dispatch(raw), true)),
        Act::Drop => return None,
        Act::DropAfter => {
            dispatch(raw);
            return None;
        }
        Act::Reply(r) => r,
        Act::Edit(f) => f(dispatch(raw)),
        Act::Hang => {
            std::thread::sleep(Duration::from_millis(1500));
            return None;
        }
    };
    Some((reply, close))
}

fn serve_plain(st: &Mutex<State>, mut sock: TcpStream) {
    opened(st);
    let mut buf = Vec::new();
    let mut tmp = [0u8; 16384];
    loop {
        let len = loop {
            if let Some(len) = mgmt::tls_coexist::first_request_len(&buf) {
                break len;
            }
            match sock.read(&mut tmp) {
                Ok(0) | Err(_) => return,
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
            }
        };
        let raw: Vec<u8> = buf.drain(..len).collect();
        let Some((r, close)) = handle(st, &raw) else {
            return;
        };
        if sock.write_all(&r).is_err() || close {
            return;
        }
    }
}

fn serve_tls(st: &Mutex<State>, tls: &mut crate::mgmt::tls12::Tls12Listen, mut sock: TcpStream) {
    tls.reset();
    let mut tmp = [0u8; 16384];
    let mut out = vec![0u8; mgmt::tls_coexist::COEXIST_TLS_TX_N];
    let mut counted = false;
    loop {
        while tls.take_http().is_none() {
            let n = match sock.read(&mut tmp) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            tls.feed_tcp(&tmp[..n]);
            let w = tls.drain_tcp(&mut out);
            if w > 0 && sock.write_all(&out[..w]).is_err() {
                return;
            }
            if tls.handshake_failed() {
                return;
            }
        }
        if !counted {
            // A request arrived, so this handshake completed.
            opened(st);
            counted = true;
        }
        let raw = tls.take_http().unwrap().to_vec();
        tls.clear_http();
        let Some((r, close)) = handle(st, &raw) else {
            return;
        };
        let w = tls.wrap_http(&r, &mut out);
        if sock.write_all(&out[..w]).is_err() || close {
            return;
        }
    }
}

fn reset_firmware() {
    mgmt::operator::restore(&[]);
    mgmt::rbac::restore(&[]);
    mgmt::host_cert::restore(&[]);
    for s in 0..4 {
        r640_hypervisor::guest::slot::with_slot(s, || {
            mgmt::perc_boot_choice::note_guest_off();
            mgmt::perc_boot_choice::rearm_guest_after_stop();
            mgmt::cloud_init::clear_slot();
            mgmt::guest_power::clear();
            r640_hypervisor::boot::serial::spa_guest_log_clear();
        });
        mgmt::guest_pause::reset_on_start(s);
    }
    mgmt::disk_clone::reset_for_test();
    mgmt::iso_library::clear_library_operator();
    mgmt::disk_store::reset_for_test();
    mgmt::cloud_init::reset_for_test();
    mgmt::guest_cpu::restore(&[0; 512]);
    mgmt::guest_autostart::clear();
    mgmt::host_addr::clear();
    mgmt::host_power::clear_spa_poweroff();
    mgmt::host_panic::clear_request();
    r640_hypervisor::idrac::hw_events::clear_idrac();
    r640_hypervisor::boot::serial::serial_log_clear();
    let mut hdr = [0u8; 512];
    mgmt::fw_update::encode(&mgmt::fw_update::FwRecord::empty(), &mut hdr);
    mgmt::fw_update::restore(&hdr);
}

pub struct Server {
    pub port: u16,
    pub url: String,
    pub dir: PathBuf,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    _lock: MutexGuard<'static, ()>,
}

impl Server {
    pub fn plain() -> Server {
        Self::start(None)
    }

    pub fn tls(cert: &[u8]) -> Server {
        Self::start(Some(cert))
    }

    fn start(cert: Option<&[u8]>) -> Server {
        let lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_firmware();
        let tls = cert.is_some();
        if let Some(c) = cert {
            install_cert(c);
        }
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (state.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .stack_size(32 << 20)
            .spawn(move || {
                let mut session = tls.then(|| Box::new(crate::mgmt::tls12::Tls12Listen::new()));
                for sock in l.incoming() {
                    if sp.load(Ordering::SeqCst) {
                        break;
                    }
                    let sock = sock.unwrap();
                    sock.set_read_timeout(Some(Duration::from_secs(20)))
                        .unwrap();
                    sock.set_nodelay(true).unwrap();
                    match session.as_mut() {
                        Some(s) => serve_tls(&st, s, sock),
                        None => serve_plain(&st, sock),
                    }
                }
            })
            .unwrap();
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "raynu-cli-it-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let scheme = if tls { "https" } else { "http" };
        Server {
            port,
            url: format!("{scheme}://127.0.0.1:{port}"),
            dir,
            state,
            stop,
            thread: Some(thread),
            _lock: lock,
        }
    }

    pub fn hook(&self, h: impl FnMut(&Seen) -> Act + Send + 'static) {
        self.state.lock().unwrap().hook = Some(Box::new(h));
    }

    pub fn unhook(&self) {
        self.state.lock().unwrap().hook = None;
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.state.lock().unwrap().seen.clone()
    }

    pub fn take(&self) -> Vec<Seen> {
        std::mem::take(&mut self.state.lock().unwrap().seen)
    }

    /// Connections served so far; for TLS, completed handshakes.
    pub fn connections(&self) -> usize {
        self.state.lock().unwrap().conns
    }

    pub fn last(&self) -> Seen {
        self.seen().pop().expect("a request")
    }

    pub fn file(&self, name: &str, data: impl AsRef<[u8]>) -> String {
        let p = self.dir.join(name);
        std::fs::write(&p, data).unwrap();
        p.to_str().unwrap().to_string()
    }

    pub fn config(&self) -> PathBuf {
        self.dir.join("cfg/config.toml")
    }

    /// A CLI with only the config path set.
    pub fn bare(&self) -> Cli {
        let mut env = HashMap::new();
        env.insert(
            "RAYNU_CONFIG".to_string(),
            self.config().to_str().unwrap().to_string(),
        );
        Cli {
            env,
            stdin: Vec::new(),
            tty: false,
            versions: Versions::Any,
            follow: Some(3),
        }
    }

    /// A CLI pointed at this server with the lab token.
    pub fn cli(&self) -> Cli {
        self.bare()
            .env("RAYNU_HOST", &self.url)
            .env("RAYNU_TOKEN", LAB)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[derive(Clone)]
pub struct Cli {
    env: HashMap<String, String>,
    stdin: Vec<u8>,
    tty: bool,
    versions: Versions,
    follow: Option<usize>,
}

#[derive(Clone, Default)]
struct Buf(Rc<RefCell<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Debug)]
pub struct Out {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Out {
    #[track_caller]
    pub fn code(self, want: i32) -> Out {
        assert_eq!(
            self.code, want,
            "stdout: {}\nstderr: {}",
            self.out, self.err
        );
        self
    }
    #[track_caller]
    pub fn ok(self) -> Out {
        self.code(0)
    }
    pub fn json(&self) -> raynu_cli::json::Json {
        raynu_cli::json::Json::parse(&self.out).unwrap_or_else(|e| panic!("{e}: {}", self.out))
    }
}

impl Cli {
    pub fn env(mut self, k: &str, v: &str) -> Self {
        self.env.insert(k.into(), v.into());
        self
    }
    pub fn stdin(mut self, s: &str) -> Self {
        self.stdin = s.as_bytes().to_vec();
        self
    }
    pub fn tty(mut self) -> Self {
        self.tty = true;
        self
    }
    pub fn versions(mut self, v: Versions) -> Self {
        self.versions = v;
        self
    }
    pub fn run(&self, line: &str) -> Out {
        self.args(&line.split_whitespace().collect::<Vec<_>>())
    }
    pub fn args(&self, args: &[&str]) -> Out {
        let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let (o, e) = (Buf::default(), Buf::default());
        let env = |k: &str| self.env.get(k).cloned();
        let mut ctx = Ctx {
            env: &env,
            stdin: Box::new(std::io::Cursor::new(self.stdin.clone())),
            stdout: Box::new(o.clone()),
            stderr: Box::new(e.clone()),
            tty: self.tty.then_some(-1),
            tls_versions: self.versions,
            retry_backoff: Duration::from_millis(5),
            clone_poll: Duration::from_millis(5),
            follow_limit: self.follow,
        };
        let code = run(&argv, &mut ctx);
        drop(ctx);
        let s = |b: &Buf| String::from_utf8_lossy(&b.0.borrow()).into_owned();
        Out {
            code,
            out: s(&o),
            err: s(&e),
        }
    }
}
