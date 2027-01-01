//! Command execution.

use crate::cli::{self, Invocation, Parsed};
use crate::config::{config_path, env_get, Config, Env, Profile, REDACTED};
use crate::error::{Error, Result, EXIT_OK};
use crate::http::{Client, KeepAliveSession, Method, Request, Response};
use crate::json::Json;
use crate::render::{self, clean};
use crate::settings::{self, Settings};
use crate::upload::{self, Api, IsoMode, IsoUpload, Sessions};
use crate::{logs, routes, tls, tty};
use std::cell::RefCell;
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

/// Everything the CLI touches outside the filesystem and network.
pub struct Ctx<'a> {
    pub env: Env<'a>,
    pub stdin: Box<dyn BufRead + 'a>,
    pub stdout: Box<dyn Write + 'a>,
    pub stderr: Box<dyn Write>,
    /// Terminal descriptor when stdin is interactive.
    pub tty: Option<i32>,
    pub tls_versions: tls::Versions,
    pub retry_backoff: Duration,
    pub clone_poll: Duration,
    /// Stop `--follow` after this many polls.
    pub follow_limit: Option<usize>,
}

#[derive(Clone)]
struct Shared(Rc<RefCell<Box<dyn Write>>>);

impl Write for Shared {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.borrow_mut().flush()
    }
}

pub fn run(argv: &[String], ctx: &mut Ctx<'_>) -> i32 {
    let inv = match cli::parse(argv) {
        Ok(Parsed::Help(h)) => {
            let _ = ctx.stdout.write_all(h.as_bytes());
            return EXIT_OK;
        }
        Ok(Parsed::Version) => {
            let _ = writeln!(ctx.stdout, "raynu {}", env!("CARGO_PKG_VERSION"));
            return EXIT_OK;
        }
        Ok(Parsed::Run(inv)) => inv,
        Err(e) => {
            let _ = writeln!(ctx.stderr, "error: {}", e.msg);
            return e.exit_code();
        }
    };
    let err = Shared(Rc::new(RefCell::new(std::mem::replace(
        &mut ctx.stderr,
        Box::new(std::io::sink()),
    ))));
    let mut app = App {
        inv: &inv,
        ctx,
        err: err.clone(),
    };
    let res = app.dispatch();
    let mut errw = err.clone();
    let code = match res {
        Ok(()) => EXIT_OK,
        Err(e) => {
            if inv.global.json {
                if let Some(b) = e.body.as_deref().filter(|b| Json::parse_bytes(b).is_ok()) {
                    let _ = write_line_terminated(&mut ctx.stdout, b);
                }
            }
            let _ = writeln!(errw, "error: {}", e.msg);
            e.exit_code()
        }
    };
    let _ = ctx.stdout.flush();
    ctx.stderr = err.0.replace(Box::new(std::io::sink()));
    code
}

fn write_line_terminated(w: &mut dyn Write, b: &[u8]) -> std::io::Result<()> {
    w.write_all(b)?;
    if !b.is_empty() && !b.ends_with(b"\n") {
        w.write_all(b"\n")?;
    }
    w.flush()
}

fn reason_of(resp: &Response) -> String {
    if let Ok(j) = Json::parse_bytes(&resp.body) {
        if let Some(r) = j
            .str_of("reason")
            .or(j.str_of("error"))
            .or(j.str_of("message"))
        {
            return clean(r);
        }
    }
    let text: String = String::from_utf8_lossy(&resp.body)
        .trim()
        .chars()
        .take(200)
        .collect();
    if text.is_empty() {
        clean(&resp.reason)
    } else {
        clean(&text)
    }
}

fn check_status(req: &Request, resp: Response) -> Result<Response> {
    if resp.is_success() {
        return Ok(resp);
    }
    let what = format!(
        "{} {} failed: HTTP {} ({})",
        req.method.as_str(),
        req.path,
        resp.status,
        reason_of(&resp)
    );
    let mut e = if resp.status == 401 {
        Error::auth(format!("{what}; run `raynu login`"))
    } else if resp.status == 403 {
        Error::api(format!("{what}; Forbidden"))
    } else {
        Error::api(what)
    };
    e.body = Some(resp.body);
    Err(e)
}

/// Typed commands also honor refusals the firmware sends with HTTP 200:
/// `{"ok":false,...}` (no DHCP offer) and `{"ok":true,"busy":true}` (no free slot).
struct Typed<'c>(&'c Client);

impl Api for Typed<'_> {
    fn call(&self, req: &Request) -> Result<Response> {
        check_typed(req, self.0.send(req)?)
    }
}

impl Sessions for Typed<'_> {
    fn keep_alive(&self) -> Box<dyn Api + '_> {
        Box::new(TypedSession(self.0.keep_alive()))
    }
}

struct TypedSession<'c>(KeepAliveSession<'c>);

impl Api for TypedSession<'_> {
    fn call(&self, req: &Request) -> Result<Response> {
        check_typed(req, self.0.send(req)?)
    }
}

fn check_typed(req: &Request, resp: Response) -> Result<Response> {
    let resp = check_status(req, resp)?;
    if let Ok(j) = Json::parse_bytes(&resp.body) {
        let why = if j.bool_of("ok") == Some(false) {
            Some(reason_of(&resp))
        } else if req.method == Method::Post && j.bool_of("busy") == Some(true) {
            Some("busy: no free guest slot".to_string())
        } else {
            None
        };
        if let Some(why) = why {
            let mut e = Error::api(format!(
                "{} {} refused: {why}",
                req.method.as_str(),
                req.path
            ));
            e.body = Some(resp.body);
            return Err(e);
        }
    }
    Ok(resp)
}

struct App<'r, 'a> {
    inv: &'r Invocation,
    ctx: &'r mut Ctx<'a>,
    err: Shared,
}

impl App<'_, '_> {
    fn out(&mut self, b: &[u8]) -> Result<()> {
        self.ctx
            .stdout
            .write_all(b)
            .and_then(|_| self.ctx.stdout.flush())
            .map_err(|e| Error::io("cannot write output", e))
    }

    fn note(&mut self, s: &str) {
        let _ = writeln!(self.err, "{s}");
    }

    /// Print an API response.
    fn emit(&mut self, resp: &Response) -> Result<()> {
        if self.inv.global.json {
            return write_line_terminated(&mut self.ctx.stdout, &resp.body)
                .map_err(|e| Error::io("cannot write output", e));
        }
        match Json::parse_bytes(&resp.body) {
            Ok(j) => self.out(render::render(&j).as_bytes()),
            Err(_) => write_line_terminated(&mut self.ctx.stdout, &resp.body)
                .map_err(|e| Error::io("cannot write output", e)),
        }
    }

    /// Print a locally produced result.
    fn emit_local(&mut self, j: Json, human: &str) -> Result<()> {
        if self.inv.global.json {
            self.out(format!("{}\n", j.compact()).as_bytes())
        } else {
            self.out(human.as_bytes())
        }
    }

    fn cfg_path(&self) -> Result<PathBuf> {
        config_path(self.inv.global.config.as_deref(), self.ctx.env)
    }

    fn load(&self) -> Result<(PathBuf, Config)> {
        let p = self.cfg_path()?;
        let c = Config::load(&p)?;
        Ok((p, c))
    }

    fn client(&mut self, s: &Settings, token: Option<String>) -> Result<Client> {
        if s.insecure && s.target.tls {
            self.note("WARNING: TLS certificate verification is disabled (--insecure); this connection can be intercepted");
        }
        let mut c = Client::new(
            s.target.clone(),
            token,
            s.timeout,
            &s.trust()?,
            self.ctx.tls_versions,
        )?;
        if self.inv.global.verbose {
            c.log = Some(RefCell::new(Box::new(self.err.clone())));
        }
        Ok(c)
    }

    fn authed(&mut self) -> Result<Client> {
        let (_, cfg) = self.load()?;
        let s = settings::resolve(&self.inv.global, self.ctx.env, &cfg)?;
        if s.token.is_none() {
            let why = if s.withheld {
                format!(
                    "the token saved in profile '{}' is for a different host",
                    s.profile_name
                )
            } else {
                "no session token".to_string()
            };
            return Err(Error::auth(format!(
                "{why}; run `raynu login --host {}` or pass --token",
                s.target.url()
            )));
        }
        self.client(&s, s.token.clone())
    }

    fn password(&mut self, env: &str, prompt: &str) -> Result<String> {
        if self.inv.has("password-stdin") {
            return tty::read_piped(&mut self.ctx.stdin);
        }
        if let Some(p) = env_get(self.ctx.env, env) {
            return Ok(p);
        }
        match self.ctx.tty {
            Some(fd) => tty::prompt_hidden(fd, &mut self.ctx.stdin, &mut self.err, prompt),
            None => Err(Error::usage(format!(
                "no password: pass --password-stdin or set {env}"
            ))),
        }
    }

    fn confirm(&mut self, question: &str) -> Result<()> {
        if self.inv.has("yes") {
            return Ok(());
        }
        if self.ctx.tty.is_none() {
            return Err(Error::usage(format!(
                "`raynu {}` needs confirmation; pass --yes in non-interactive mode",
                self.inv.cmd
            )));
        }
        let _ = write!(self.err, "{question} [y/N] ");
        let _ = self.err.flush();
        let mut line = String::new();
        self.ctx
            .stdin
            .read_line(&mut line)
            .map_err(|e| Error::io("cannot read confirmation", e))?;
        match line.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => Ok(()),
            _ => Err(Error::general("aborted")),
        }
    }

    fn dispatch(&mut self) -> Result<()> {
        let inv = self.inv;
        match inv.cmd {
            "login" => self.login(),
            "logout" => self.logout(),
            "whoami" => self.whoami(),
            "auth me" => self.auth_me(),
            "auth users list" => self.auth_users_list(),
            "auth users add" => self.auth_users_add(),
            "auth users delete" => self.auth_users_delete(),
            c if c.starts_with("profile ") => self.profile(),
            "host idrac set" => {
                let f = routes::idrac_fields(inv)?;
                let c = self.authed()?;
                let pass = self.password(
                    "RAYNU_IDRAC_PASSWORD",
                    &format!("iDRAC password for {}@{}: ", f.user, f.ip),
                )?;
                let req = Request::post("/host/idrac").body("text/plain", f.body(&pass)?);
                let r = Typed(&c).call(&req)?;
                self.emit(&r)
            }
            "host cert set" => {
                let body = cert_body(inv.require("cert")?, inv.require("key")?)?;
                let c = self.authed()?;
                let r = Typed(&c).call(&Request::post("/host/cert").body("text/plain", body))?;
                self.emit(&r)
            }
            "host update upload" => {
                let img = upload::load_firmware(inv.arg(0))?;
                let c = self.authed()?;
                let r = upload::upload_firmware(
                    &Typed(&c),
                    &img,
                    self.ctx.retry_backoff,
                    &mut self.err,
                )?;
                self.emit(&r)
            }
            "iso upload" => {
                let c = self.authed()?;
                let mode = if inv.has("force") {
                    IsoMode::Force
                } else if inv.has("resume") {
                    IsoMode::Resume
                } else {
                    IsoMode::Auto
                };
                let up = IsoUpload {
                    path: inv.arg(0),
                    name: inv.flag("name"),
                    mode,
                    backoff: self.ctx.retry_backoff,
                };
                let r = upload::upload_iso(&Typed(&c), &up, &mut self.err)?;
                self.emit(&r)
            }
            "logs host" | "logs guest" => self.logs(),
            "audit export" => self.audit(),
            "api" => self.api(),
            "disk export" => {
                let c = self.authed()?;
                crate::disk::export_disk(&c, inv, &mut self.ctx.stdout, &mut self.err)
            }
            "disk import" => {
                if let Some(off) = inv.flag("off") {
                    self.confirm(&format!(
                        "Import onto disk {off} and overwrite its contents?"
                    ))?;
                }
                let c = self.authed()?;
                crate::disk::import_disk(&c, inv, &mut self.ctx.stdout, &mut self.err)
            }
            _ => {
                let route = routes::route(inv)?
                    .ok_or_else(|| Error::general(format!("unhandled command '{}'", inv.cmd)))?;
                let mut req = route.req;
                if let Some(seed) = routes::seed_args(inv)? {
                    req = req.body("application/json", seed.body()?);
                }
                if let Some(q) = &route.confirm {
                    if self.ctx.tty.is_none() {
                        self.confirm(q)?;
                    }
                }
                let c = self.authed()?;
                if let Some(q) = &route.confirm {
                    self.confirm(q)?;
                }
                let r = Typed(&c).call(&req)?;
                if inv.cmd == "disk clone" && inv.has("wait") {
                    let r = self.wait_clone(&c, &r)?;
                    return self.emit(&r);
                }
                self.emit(&r)
            }
        }
    }

    fn wait_clone(&mut self, c: &Client, started: &Response) -> Result<Response> {
        let dst = started.json()?.u64_of("dst_off");
        let mut last = None;
        loop {
            let r = Typed(c).call(&Request::get("/perc/clone/status"))?;
            let j = r.json()?;
            if dst.is_some() && j.u64_of("dst_off") != dst {
                return Err(Error::general(
                    "another clone replaced this one while waiting",
                ));
            }
            match j.str_of("state").unwrap_or("") {
                "done" => return Ok(r),
                "cloning" => {
                    let (done, total) = (
                        j.u64_of("copied_bytes").unwrap_or(0),
                        j.u64_of("total_bytes").unwrap_or(0),
                    );
                    let pct = (u128::from(done) * 100 / u128::from(total.max(1))) as u64;
                    if last != Some(pct) {
                        self.note(&format!("clone: {pct:3}% ({done}/{total} bytes)"));
                        last = Some(pct);
                    }
                    std::thread::sleep(self.ctx.clone_poll);
                }
                other => {
                    let mut e = Error::general(format!("clone ended in state '{}'", clean(other)));
                    e.body = Some(r.body);
                    return Err(e);
                }
            }
        }
    }

    fn login(&mut self) -> Result<()> {
        let (path, mut cfg) = self.load()?;
        let s = settings::resolve(&self.inv.global, self.ctx.env, &cfg)?;
        let c = self.client(&s, None)?;
        let known = self
            .inv
            .flag("user")
            .map(str::to_string)
            .or_else(|| s.saved.as_ref().and_then(|p| p.user.clone()));
        let user = match known {
            Some(u) => u,
            None => {
                let j = Typed(&c).call(&Request::get("/auth/operator"))?.json()?;
                if j.bool_of("set") == Some(false) {
                    return Err(Error::auth(
                        "no operator account is set on this host; create one in the web UI or pass --token",
                    ));
                }
                j.str_of("name")
                    .filter(|n| !n.is_empty())
                    .map(str::to_string)
                    .ok_or_else(|| Error::usage("pass --user <name>"))?
            }
        };
        if user.is_empty() || user.chars().any(char::is_control) {
            return Err(Error::usage("invalid user name"));
        }
        let prompt = format!("Password for {}@{}: ", clean(&user), s.target.host);
        let pass = self.password("RAYNU_PASSWORD", &prompt)?;
        if pass.contains(['\n', '\r']) {
            return Err(Error::usage("password must be a single line"));
        }
        let req = Request::post("/auth/login").body("text/plain", format!("{user}\n{pass}"));
        let resp = check_status(&req, c.send(&req)?).map_err(|mut e| {
            if e.kind == crate::error::Kind::Auth {
                e.msg = format!(
                    "login failed for '{}': wrong user name or password",
                    clean(&user)
                );
            }
            // Never echo a login response body; it may carry a token.
            e.body = None;
            e
        })?;
        let j = resp.json()?;
        let token = j
            .str_of("token")
            .ok_or_else(|| Error::general("login response carried no token"))?;
        crate::http::validate_token(token)?;
        let cacert = match &s.cacert {
            Some(p) => Some(
                std::path::absolute(p)
                    .map_err(|e| Error::io(format!("bad path {p}"), e))?
                    .to_string_lossy()
                    .into_owned(),
            ),
            None => None,
        };
        let name = j.str_of("name").unwrap_or(&user).to_string();
        cfg.profiles.insert(
            s.profile_name.clone(),
            Profile {
                host: s.target.url(),
                cacert,
                pin_sha256: s
                    .pin
                    .as_deref()
                    .map(tls::parse_pin)
                    .transpose()?
                    .map(|p| tls::hex(&p)),
                insecure: s.insecure,
                user: Some(name.clone()),
                token: Some(token.to_string()),
            },
        );
        cfg.save(&path)?;
        let host = s.target.url();
        let msg = format!(
            "Logged in to {host} as {} (profile '{}')\n",
            clean(&name),
            s.profile_name
        );
        // The token stays in the config file, out of terminals and CI logs.
        let j = Json::object()
            .with("ok", true)
            .with("profile", s.profile_name)
            .with("host", host)
            .with("user", name)
            .with("token", REDACTED);
        self.emit_local(j, &msg)
    }

    fn logout(&mut self) -> Result<()> {
        let (path, mut cfg) = self.load()?;
        let name = settings::profile_name(&self.inv.global, self.ctx.env, &cfg)?;
        let p = cfg
            .profiles
            .get_mut(&name)
            .ok_or_else(|| Error::general(format!("no such profile '{name}'")))?;
        // E10 keeps sessions side by side, so forgetting the token is not
        // enough: revoke this session on the host. A session the host no
        // longer knows (401) is already gone.
        if let Some(token) = p.token.clone() {
            let s = settings::resolve(&self.inv.global, self.ctx.env, &cfg)?;
            if !s.withheld {
                let c = self.client(&s, Some(token))?;
                let req = Request::post("/auth/logout");
                let resp = c.send(&req)?;
                if resp.status != 401 {
                    check_status(&req, resp)?;
                }
            }
        }
        let p = cfg.profiles.get_mut(&name).expect("profile checked above");
        let had = p.token.take().is_some();
        if had {
            cfg.save(&path)?;
        }
        let msg = if had {
            format!("Logged out of profile '{name}'\n")
        } else {
            format!("Profile '{name}' has no saved token\n")
        };
        self.emit_local(
            Json::object()
                .with("ok", true)
                .with("profile", name)
                .with("cleared", had),
            &msg,
        )
    }

    fn whoami(&mut self) -> Result<()> {
        let (_, cfg) = self.load()?;
        let s = settings::resolve(&self.inv.global, self.ctx.env, &cfg)?;
        let c = self.client(&s, None)?;
        let r = Typed(&c).call(&Request::get("/auth/operator"))?;
        if self.inv.global.json {
            return self.emit(&r);
        }
        let j = r.json()?;
        let trust = match (&s.cacert, &s.pin, s.insecure) {
            _ if !s.target.tls => "none (plaintext http)".to_string(),
            (_, _, true) => "insecure".into(),
            (Some(ca), Some(pin), _) => format!("cacert {ca} + pin {pin}"),
            (Some(ca), None, _) => format!("cacert {ca}"),
            (None, Some(pin), _) => format!("pin {pin}"),
            _ => "system roots".into(),
        };
        let operator = match (j.bool_of("set"), j.str_of("name")) {
            (Some(true), Some(n)) => n.to_string(),
            _ => "(no operator account)".into(),
        };
        let pairs = [
            ("operator", operator),
            ("profile", s.profile_name.clone()),
            ("host", s.target.url()),
            (
                "user",
                s.saved
                    .as_ref()
                    .and_then(|p| p.user.clone())
                    .unwrap_or_else(|| "-".into()),
            ),
            (
                "token",
                if s.token.is_some() {
                    "present".into()
                } else {
                    "none".into()
                },
            ),
            ("tls", trust),
        ]
        .map(|(k, v)| (k.to_string(), v));
        self.out(render::kv(&pairs).as_bytes())
    }

    fn auth_me(&mut self) -> Result<()> {
        let c = self.authed()?;
        let r = Typed(&c).call(&Request::get("/auth/me"))?;
        if self.inv.global.json {
            return self.emit(&r);
        }
        let j = r.json()?;
        let user = j.str_of("user").unwrap_or("-");
        let role = j.str_of("role").unwrap_or("-");
        let primary = j.bool_of("primary").unwrap_or(false);
        let pairs = [
            ("user", user.to_string()),
            ("role", role.to_string()),
            ("primary", if primary { "yes" } else { "no" }.to_string()),
        ]
        .map(|(k, v)| (k.to_string(), v));
        self.out(render::kv(&pairs).as_bytes())
    }

    fn auth_users_list(&mut self) -> Result<()> {
        let c = self.authed()?;
        let r = Typed(&c).call(&Request::get("/auth/users"))?;
        if self.inv.global.json {
            return self.emit(&r);
        }
        let j = r.json()?;
        let users = j.get("users").and_then(|u| u.as_array()).unwrap_or(&[]);
        if users.is_empty() {
            return self.out(b"No local users\n");
        }
        let head = ["NAME", "ROLE", "PRIMARY"].map(String::from);
        let rows: Vec<Vec<String>> = users
            .iter()
            .map(|u| {
                vec![
                    u.str_of("name").unwrap_or("-").to_string(),
                    u.str_of("role").unwrap_or("-").to_string(),
                    if u.bool_of("primary").unwrap_or(false) {
                        "yes".into()
                    } else {
                        "no".into()
                    },
                ]
            })
            .collect();
        self.out(render::table(&head, &rows).as_bytes())
    }

    fn auth_users_add(&mut self) -> Result<()> {
        let name = self
            .inv
            .opt_arg(0)
            .ok_or_else(|| Error::usage("pass a user name"))?;
        let role = self.inv.require("role")?;
        if !matches!(role, "admin" | "operator" | "auditor") {
            return Err(Error::usage("role must be admin, operator, or auditor"));
        }
        let pass = if let Some(p) = self.inv.flag("password") {
            p.to_string()
        } else {
            self.password("RAYNU_PASSWORD", &format!("Password for {name}: "))?
        };
        let body = Json::object()
            .with("name", name)
            .with("password", pass)
            .with("role", role)
            .compact();
        let c = self.authed()?;
        let r = Typed(&c).call(&Request::post("/auth/users").body("application/json", body))?;
        self.emit(&r)
    }

    fn auth_users_delete(&mut self) -> Result<()> {
        let name = self
            .inv
            .opt_arg(0)
            .ok_or_else(|| Error::usage("pass a user name"))?;
        if !rbac_user_name_ok(name) {
            return Err(Error::usage("invalid user name"));
        }
        let c = self.authed()?;
        let path = format!("/auth/users/{name}");
        let r = Typed(&c).call(&Request::delete(&path))?;
        self.emit(&r)
    }

    fn profile(&mut self) -> Result<()> {
        let inv = self.inv;
        let (path, mut cfg) = self.load()?;
        let current = settings::profile_name(&inv.global, self.ctx.env, &cfg)?;
        let missing = |n: &str| Error::general(format!("no such profile '{n}'"));
        let view = |n: &str, p: &Profile| {
            Json::object()
                .with("name", n)
                .with("host", p.host.as_str())
                .with("user", p.user.as_deref())
                .with("cacert", p.cacert.as_deref())
                .with("pin_sha256", p.pin_sha256.as_deref())
                .with("insecure", p.insecure)
                .with("token", p.token.as_ref().map(|_| REDACTED))
        };
        match inv.cmd {
            "profile list" => {
                let list = cfg
                    .profiles
                    .iter()
                    .map(|(n, p)| view(n, p).with("active", *n == current))
                    .collect();
                let human = if cfg.profiles.is_empty() {
                    "No profiles saved. Run `raynu login --host <url>`.\n".to_string()
                } else {
                    let head = ["", "NAME", "HOST", "USER", "TOKEN"].map(String::from);
                    let rows: Vec<Vec<String>> = cfg
                        .profiles
                        .iter()
                        .map(|(n, p)| {
                            vec![
                                if *n == current {
                                    "*".into()
                                } else {
                                    String::new()
                                },
                                n.clone(),
                                clean(&p.host),
                                clean(p.user.as_deref().unwrap_or("-")),
                                if p.token.is_some() {
                                    "saved".into()
                                } else {
                                    "-".into()
                                },
                            ]
                        })
                        .collect();
                    render::table(&head, &rows)
                };
                self.emit_local(Json::Arr(list), &human)
            }
            "profile show" => {
                let n = inv.opt_arg(0).unwrap_or(&current);
                let j = view(n, cfg.profiles.get(n).ok_or_else(|| missing(n))?);
                let human = render::render(&j);
                self.emit_local(j, &human)
            }
            "profile use" => {
                let n = inv.arg(0);
                if !cfg.profiles.contains_key(n) {
                    return Err(missing(n));
                }
                cfg.active = Some(n.into());
                cfg.save(&path)?;
                self.emit_local(
                    Json::object().with("ok", true).with("active", n),
                    &format!("Active profile is now '{n}'\n"),
                )
            }
            _ => {
                let n = inv.arg(0);
                cfg.profiles.remove(n).ok_or_else(|| missing(n))?;
                if cfg.active.as_deref() == Some(n) {
                    cfg.active = None;
                }
                cfg.save(&path)?;
                self.emit_local(
                    Json::object().with("ok", true).with("deleted", n),
                    &format!("Deleted profile '{n}'\n"),
                )
            }
        }
    }

    fn emit_log(&mut self, b: &[u8]) -> Result<()> {
        if self.inv.global.json {
            let j = Json::object().with("log", String::from_utf8_lossy(b).into_owned());
            self.out(format!("{}\n", j.compact()).as_bytes())
        } else {
            self.out(b)
        }
    }

    fn logs(&mut self) -> Result<()> {
        let (path, follow) = routes::log_target(self.inv)?;
        let c = self.authed()?;
        let req = Request::get(path);
        let mut prev = Typed(&c).call(&req)?.body;
        self.emit_log(&prev)?;
        let Some(interval) = follow else {
            return Ok(());
        };
        let mut polls = 1;
        let mut failures = 0;
        while self.ctx.follow_limit.is_none_or(|l| polls < l) {
            std::thread::sleep(interval);
            polls += 1;
            let next = match Typed(&c).call(&req) {
                Ok(r) => r.body,
                Err(e) if e.is_transient() && failures < 3 => {
                    failures += 1;
                    self.note(&format!("{}; retrying", e.msg));
                    continue;
                }
                Err(e) => return Err(e),
            };
            failures = 0;
            let new = logs::appended(&prev, &next);
            if !new.is_empty() {
                self.emit_log(new)?;
            }
            prev = next;
        }
        Ok(())
    }

    fn audit(&mut self) -> Result<()> {
        let path = routes::audit_path(self.inv)?;
        let c = self.authed()?;
        let r = Typed(&c).call(&Request::get(path))?;
        if let Some(out) = self.inv.flag("out") {
            std::fs::write(out, &r.body)
                .map_err(|e| Error::io(format!("cannot write {out}"), e))?;
            let n = r.body.len() as u64;
            return self.emit_local(
                Json::object()
                    .with("ok", true)
                    .with("out", out)
                    .with("bytes", n),
                &format!("Wrote {n} bytes to {out}\n"),
            );
        }
        if self.inv.global.json && path.ends_with(".csv") {
            let j = Json::object().with("csv", String::from_utf8_lossy(&r.body).into_owned());
            return self.emit_local(j, "");
        }
        self.emit(&r)
    }

    fn api(&mut self) -> Result<()> {
        let inv = self.inv;
        let method = cli::parse_method(inv.arg(0))?;
        let mut req = Request::new(method, inv.arg(1));
        for h in inv.flags.get("header").into_iter().flatten() {
            req.headers.push(cli::parse_header(h)?);
        }
        req.body = match (inv.flag("body"), inv.flag("body-file")) {
            (Some(b), _) => b.as_bytes().to_vec(),
            (_, Some("-")) => {
                let mut b = Vec::new();
                self.ctx
                    .stdin
                    .read_to_end(&mut b)
                    .map_err(|e| Error::io("cannot read stdin", e))?;
                b
            }
            (_, Some(f)) => {
                std::fs::read(f).map_err(|e| Error::io(format!("cannot read {f}"), e))?
            }
            _ => Vec::new(),
        };
        let ct = match inv.flag("content-type") {
            Some(ct) => Some(ct),
            None if req.body.is_empty() => None,
            None if matches!(
                Json::parse_bytes(&req.body),
                Ok(Json::Obj(_) | Json::Arr(_))
            ) =>
            {
                Some("application/json")
            }
            None => Some("application/octet-stream"),
        };
        if let Some(ct) = ct {
            req = req.header("Content-Type", ct);
        }
        let (_, cfg) = self.load()?;
        let s = settings::resolve(&inv.global, self.ctx.env, &cfg)?;
        // The escape hatch sends whatever credentials exist; the server decides.
        let c = self.client(&s, s.token.clone())?;
        let r = check_status(&req, c.send(&req)?)?;
        if inv.global.json {
            return self.emit(&r);
        }
        self.out(&r.body)?;
        if !r.body.is_empty() && !r.body.ends_with(b"\n") && std::str::from_utf8(&r.body).is_ok() {
            self.out(b"\n")?;
        }
        Ok(())
    }
}

fn rbac_user_name_ok(name: &str) -> bool {
    let b = name.as_bytes();
    if b.is_empty() || b.len() > 16 {
        return false;
    }
    b.iter()
        .all(|&c| c.is_ascii_alphanumeric() || c == b'.' || c == b'_' || c == b'-')
        && b[0] != b'.'
        && b[0] != b'-'
}

fn read_pem(path: &str) -> Result<String> {
    let b = std::fs::read(path).map_err(|e| Error::io(format!("cannot read {path}"), e))?;
    String::from_utf8(b).map_err(|_| Error::general(format!("{path} is not a PEM text file")))
}

/// Certificate PEM followed by the PKCS#8 key PEM (`mgmt/host_cert.rs`).
fn cert_body(cert: &str, key: &str) -> Result<String> {
    let c = read_pem(cert)?;
    if !c.contains("-----BEGIN CERTIFICATE-----") || !c.contains("-----END CERTIFICATE-----") {
        return Err(Error::general(format!(
            "{cert} does not contain a PEM certificate"
        )));
    }
    let k = read_pem(key)?;
    if !k.contains("-----BEGIN PRIVATE KEY-----") || !k.contains("-----END PRIVATE KEY-----") {
        let hint = if k.contains("BEGIN RSA PRIVATE KEY") {
            "; convert it with `openssl pkcs8 -topk8 -nocrypt`"
        } else {
            ""
        };
        return Err(Error::general(format!(
            "{key} does not contain a PKCS#8 PEM private key{hint}"
        )));
    }
    Ok(format!("{}\n{}\n", c.trim_end(), k.trim_end()))
}
