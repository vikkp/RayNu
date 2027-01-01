//! Mapping from subcommands to the firmware's REST routes
//! (`mgmt/http.rs`, `mgmt/disk_store.rs`, `mgmt/guest_catalog.rs`, ...).

use crate::cli::Invocation;
use crate::error::{Error, Result};
use crate::http::{Method, Request};
use crate::json::Json;
use std::net::Ipv4Addr;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub req: Request,
    /// Question asked before a destructive request is sent.
    pub confirm: Option<String>,
}

fn num(what: &str, s: &str) -> Result<u64> {
    if s.is_empty() || s.len() > 20 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::usage(format!(
            "invalid {what} '{s}': expected a non-negative integer"
        )));
    }
    s.parse()
        .map_err(|_| Error::usage(format!("invalid {what} '{s}': out of range")))
}

fn ranged(what: &str, s: &str, lo: u64, hi: u64) -> Result<u64> {
    let n = num(what, s)?;
    if n < lo || n > hi {
        return Err(Error::usage(format!(
            "invalid {what} '{s}': expected {lo}..={hi}"
        )));
    }
    Ok(n)
}

fn ipv4(what: &str, s: &str) -> Result<Ipv4Addr> {
    s.parse()
        .map_err(|_| Error::usage(format!("invalid {what} '{s}': expected an IPv4 address")))
}

fn get(p: impl Into<String>) -> Option<Route> {
    Some(Route {
        req: Request::get(p),
        confirm: None,
    })
}
fn post(p: impl Into<String>) -> Option<Route> {
    Some(Route {
        req: Request::post(p),
        confirm: None,
    })
}
fn danger(p: impl Into<String>, q: impl Into<String>) -> Option<Route> {
    Some(Route {
        req: Request::post(p),
        confirm: Some(q.into()),
    })
}

/// `/perc/guests/<tail>` or `/perc/guests/disk/<off>/<tail>`.
fn guest_path(off: Option<&str>, tail: &str) -> Result<String> {
    Ok(match off {
        Some(o) => format!("/perc/guests/disk/{}/{tail}", num("off", o)?),
        None => format!("/perc/guests/{tail}"),
    })
}

fn addr_tail(inv: &Invocation, at: usize) -> Result<String> {
    Ok(format!(
        "{}/{}/{}/{}",
        ipv4("ip", inv.arg(at))?,
        ranged("prefix", inv.arg(at + 1), 0, 32)?,
        ipv4("gateway", inv.arg(at + 2))?,
        ipv4("dns", inv.arg(at + 3))?
    ))
}

/// The single request behind a simple subcommand, or `None` when the
/// subcommand has its own handler.
pub fn route(inv: &Invocation) -> Result<Option<Route>> {
    let off = || num("off", inv.arg(0));
    let opt = inv.opt_arg(0);
    Ok(match inv.cmd {
        "host overview" => get("/host/overview"),
        "host clock" => get("/host/clock"),
        "host hardware" => get("/host/hardware"),
        "host metrics" => get("/metrics"),
        "host hardware-poll" => post("/host/hardware/poll"),
        "host idrac get" => get("/host/idrac"),
        "host idrac clear" => danger("/host/idrac/clear", "Clear the iDRAC configuration?"),
        "host addr get" => get("/host/addr"),
        "host addr set" => {
            let name = inv.arg(4);
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            {
                return Err(Error::usage(format!("invalid host name '{name}'")));
            }
            post(format!("/host/addr/{}/{name}", addr_tail(inv, 0)?))
        }
        "host addr clear" => danger("/host/addr/clear", "Clear the static management address?"),
        "host cert get" => get("/host/cert"),
        "host cert clear" => danger("/host/cert/clear", "Remove the operator TLS certificate?"),
        "host ports get" => get("/host/ports"),
        "host ports dual" => post(format!(
            "/host/ports/dual/{}/{}",
            ranged("mgmt port", inv.arg(0), 0, 1)?,
            ranged("guest port", inv.arg(1), 0, 1)?
        )),
        "host ports single" => post(format!(
            "/host/ports/single/{}",
            ranged("port", inv.arg(0), 0, 1)?
        )),
        "host ports reset" => post("/host/ports/reset"),
        "host update status" => get("/host/update"),
        "host update confirm" => post("/host/update/confirm"),
        "host update rollback" => post("/host/update/rollback"),
        "host poweroff" => danger("/host/poweroff", "Power off the host?"),
        "host panic" => danger("/host/panic", "Trigger a host panic?"),

        "vd list" => get("/perc/vds"),
        "vd attach" => {
            let id = ranged("id", inv.arg(0), 0, 255)?;
            // Without /force the firmware refuses a disk with foreign data.
            if inv.has("force") {
                danger(
                    format!("/perc/vds/{id}/attach/force"),
                    format!("Force-attach virtual disk {id} and overwrite any foreign data on it?"),
                )
            } else {
                post(format!("/perc/vds/{id}/attach"))
            }
        }
        "disk list" => get("/perc/disks"),
        "disk create" => post(format!("/perc/disks/create/{}", num("mib", inv.arg(0))?)),
        "disk grow" => post(format!(
            "/perc/disks/{}/grow/{}",
            off()?,
            num("mib", inv.arg(1))?
        )),
        "disk delete" => {
            let o = off()?;
            danger(
                format!("/perc/disks/{o}/delete"),
                format!("Delete disk {o}?"),
            )
        }
        "disk install" => {
            let o = off()?;
            danger(
                format!("/perc/disks/{o}/install"),
                format!("Install onto disk {o} and overwrite its contents?"),
            )
        }
        "disk template" => post(format!("/perc/disks/{}/template", off()?)),
        "disk untemplate" => post(format!("/perc/disks/{}/untemplate", off()?)),
        "disk clone" => post(format!("/perc/disks/{}/clone", off()?)),
        "disk clone-status" => get("/perc/clone/status"),
        "disk clone-cancel" => post("/perc/clone/cancel"),
        "iso status" => get("/perc/library/status"),
        "iso clear" => danger("/perc/library/clear", "Clear the ISO library?"),

        "guest list" => get("/perc/guests"),
        // The firmware accepts at most seven digits here.
        "guest create-linux" => post(format!(
            "/perc/guests/1/linux/{}",
            ranged("mib", inv.arg(0), 0, 9_999_999)?
        )),
        // Disk offsets are MiB-aligned, so 1 and 2 are unambiguous. Offset 0
        // names the window on every other guest route.
        "guest start" => match off()? {
            0 => post("/perc/guests/1/start"),
            n @ (1 | 2) => post(format!("/perc/guests/{n}/start")),
            n => post(format!("/perc/guests/disk/{n}/start")),
        },
        "guest stop" => post(guest_path(opt, "stop")?),
        "guest pause" => post(guest_path(opt, "pause")?),
        "guest resume" => post(guest_path(opt, "resume")?),
        "guest cpu" => post(format!(
            "/perc/cpu/{}/{}",
            off()?,
            ranged("vcpus", inv.arg(1), 1, 255)?
        )),
        "guest nic set" => {
            let mode = match inv.arg(1) {
                "manual" | "m" => "m",
                "dhcp-pinned" | "d" => "d",
                other => {
                    return Err(Error::usage(format!(
                        "invalid NIC mode '{other}': expected manual or dhcp-pinned"
                    )))
                }
            };
            post(format!(
                "/perc/nic/{}/{mode}/{}",
                off()?,
                addr_tail(inv, 2)?
            ))
        }
        "guest nic dhcp" => post(format!("/perc/nic/{}/dhcp", off()?)),
        "guest nic detach" => post(format!("/perc/nic/{}/detach", off()?)),
        "guest seed get" => get(guest_path(opt, "seed")?),
        "guest seed set" => post(guest_path(opt, "seed")?),
        "guest seed delete" => Some(Route {
            req: Request::new(Method::Delete, guest_path(opt, "seed")?),
            confirm: None,
        }),
        "guest agent status" => get(guest_path(opt, "agent")?),
        "guest agent shutdown" => post(guest_path(opt, "agent/shutdown")?),
        "guest agent reboot" => post(guest_path(opt, "agent/reboot")?),
        "guest agent time-sync" => post(guest_path(opt, "agent/time-sync")?),
        "guest power status" => get("/perc/guests/power"),
        "guest power shutdown" => post(guest_path(opt, "power/shutdown")?),
        "guest power reboot" => post(guest_path(opt, "power/reboot")?),
        "guest boot status" => get("/perc/boot"),
        "guest boot installed" => post("/perc/boot/installed"),
        "guest boot reinstall" => danger(
            "/perc/boot/reinstall",
            "Reinstall and wipe the installed image?",
        ),
        "guest boot-next set" => {
            let delay = match inv.opt_arg(1) {
                Some(d) => ranged("delay", d, 0, 65535)?,
                None => 0,
            };
            post(boot_next(off()?, &delay.to_string()))
        }
        "guest boot-next clear" => match opt {
            Some(_) => post(boot_next(off()?, "clear")),
            None => post("/perc/guests/boot-next/clear"),
        },
        "vm list" => get("/vms"),
        "image list" => get("/images"),
        _ => None,
    })
}

/// Offset 0 is the 8 GiB window, which only has the `/1/` form.
fn boot_next(off: u64, tail: &str) -> String {
    match off {
        0 | 1 => format!("/perc/guests/1/boot-next/{tail}"),
        _ => format!("/perc/guests/disk/{off}/boot-next/{tail}"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedArgs {
    pub hostname: String,
    pub user: String,
    pub ssh_key: String,
    pub mode: Option<&'static str>,
}

/// `mgmt/cloud_init.rs` needs hostname, username, and ssh_key together and
/// names the modes `cloud` and `autoinstall`.
pub fn seed_args(inv: &Invocation) -> Result<Option<SeedArgs>> {
    if !matches!(
        inv.cmd,
        "disk clone" | "guest create-linux" | "guest seed set"
    ) {
        return Ok(None);
    }
    let mode = match inv.flag("mode") {
        None => None,
        Some("cloud-init" | "cloud") => Some("cloud"),
        Some("auto" | "autoinstall") => Some("autoinstall"),
        Some(m) => {
            return Err(Error::usage(format!(
                "invalid --mode '{m}': expected cloud-init or auto"
            )))
        }
    };
    let fields = ["hostname", "user", "ssh-key"];
    let given = fields.iter().filter(|f| inv.has(f)).count();
    if given == 0 && mode.is_none() && inv.cmd != "guest seed set" {
        return Ok(None);
    }
    if given < 3 {
        let missing: Vec<String> = fields
            .iter()
            .filter(|f| !inv.has(f))
            .map(|f| format!("--{f}"))
            .collect();
        return Err(Error::usage(format!(
            "a cloud-init seed needs --hostname, --user, and --ssh-key (missing {})",
            missing.join(", ")
        )));
    }
    Ok(Some(SeedArgs {
        hostname: inv.require("hostname")?.into(),
        user: inv.require("user")?.into(),
        ssh_key: inv.require("ssh-key")?.into(),
        mode,
    }))
}

impl SeedArgs {
    pub fn body(&self) -> Result<String> {
        let key = match self.ssh_key.strip_prefix('@') {
            Some(path) => std::fs::read_to_string(path)
                .map_err(|e| Error::io(format!("cannot read SSH key {path}"), e))?,
            None => self.ssh_key.clone(),
        };
        let key = key.trim();
        if key.contains("PRIVATE KEY") {
            return Err(Error::usage(
                "--ssh-key looks like a private key; pass the .pub file",
            ));
        }
        if key.is_empty() || key.contains('\n') {
            return Err(Error::usage("--ssh-key must be exactly one SSH public key"));
        }
        let mut j = Json::object()
            .with("hostname", self.hostname.as_str())
            .with("username", self.user.as_str())
            .with("ssh_key", key);
        if let Some(m) = self.mode {
            j = j.with("mode", m);
        }
        Ok(j.compact())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdracFields {
    pub ip: Ipv4Addr,
    pub port: u16,
    pub user: String,
    pub persist: bool,
    pub pin: String,
}

/// Limits from `idrac/hw_events.rs::save_idrac_body`.
pub fn idrac_fields(inv: &Invocation) -> Result<IdracFields> {
    let ip = ipv4("--ip", inv.require("ip")?)?;
    let port = match inv.flag("port") {
        Some(p) => ranged("--port", p, 1, 65535)? as u16,
        None => 443,
    };
    let user = inv.require("user")?.trim();
    if user.is_empty() || user.len() > 48 || user.chars().any(char::is_control) {
        return Err(Error::usage("invalid --user: expected 1 to 48 characters"));
    }
    let pin = match inv.flag("pin") {
        Some(p) => crate::tls::hex(&crate::tls::parse_pin(p)?),
        None => String::new(),
    };
    Ok(IdracFields {
        ip,
        port,
        user: user.into(),
        persist: inv.has("persist"),
        pin,
    })
}

impl IdracFields {
    pub fn body(&self, pass: &str) -> Result<String> {
        let p = pass.trim();
        if p.is_empty() || p.len() > 64 || pass.contains(['\n', '\r']) {
            return Err(Error::usage(
                "iDRAC password must be 1 to 64 bytes on one line",
            ));
        }
        Ok(format!(
            "{}\n{}\n{}\n{}\n{}\n{}",
            self.ip,
            self.port,
            self.user,
            pass,
            u8::from(self.persist),
            self.pin
        ))
    }
}

pub fn log_target(inv: &Invocation) -> Result<(String, Option<Duration>)> {
    let path = match (inv.cmd, inv.opt_arg(0)) {
        ("logs host", _) => "/logs/serial".to_string(),
        (_, Some(s)) => format!("/logs/guest/{}", num("slot", s)?),
        (_, None) => "/logs/guest".to_string(),
    };
    let ms = match inv.flag("interval") {
        Some(v) => ranged("--interval", v, 200, 3_600_000)?,
        None => 1000,
    };
    if inv.has("interval") && !inv.has("follow") {
        return Err(Error::usage("--interval requires --follow"));
    }
    Ok((path, inv.has("follow").then(|| Duration::from_millis(ms))))
}

pub fn audit_path(inv: &Invocation) -> Result<&'static str> {
    match inv.flag("format").unwrap_or("json") {
        "json" => Ok("/audit/export.json"),
        "csv" => Ok("/audit/export.csv"),
        f => Err(Error::usage(format!(
            "invalid --format '{f}': expected json or csv"
        ))),
    }
}
