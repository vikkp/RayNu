//! Command-line parsing and help, driven by one table of commands.

use crate::error::{Error, Result};
use crate::http::{validate_header, validate_path, Method, Target};
use std::collections::BTreeMap;
use std::time::Duration;

pub struct Flag {
    pub name: &'static str,
    /// Value placeholder; empty for a boolean switch.
    pub value: &'static str,
    pub help: &'static str,
}

const fn sw(name: &'static str, help: &'static str) -> Flag {
    Flag {
        name,
        value: "",
        help,
    }
}
const fn opt(name: &'static str, value: &'static str, help: &'static str) -> Flag {
    Flag { name, value, help }
}

pub const GLOBALS: &[Flag] = &[
    opt(
        "host",
        "url",
        "Hypervisor URL, e.g. https://10.99.99.223:8443 (env RAYNU_HOST)",
    ),
    opt(
        "profile",
        "name",
        "Config profile (env RAYNU_PROFILE, default \"default\")",
    ),
    opt("config", "path", "Config file (env RAYNU_CONFIG)"),
    opt(
        "cacert",
        "path",
        "PEM/DER CA or host certificate to trust (env RAYNU_CACERT)",
    ),
    opt(
        "pin-sha256",
        "hex",
        "Expected SHA-256 of the host certificate (env RAYNU_PIN_SHA256)",
    ),
    sw(
        "insecure",
        "Skip certificate verification (prints a warning)",
    ),
    opt("token", "token", "Bearer token (env RAYNU_TOKEN)"),
    opt(
        "timeout",
        "secs",
        "Network timeout in seconds (env RAYNU_TIMEOUT, default 30)",
    ),
    sw("json", "Print the raw JSON response"),
    sw(
        "verbose",
        "Log HTTP requests to stderr with secrets redacted",
    ),
    sw("version", "Print version (-V)"),
    sw("help", "Print help (-h)"),
];

pub struct Spec {
    pub cmd: &'static str,
    /// Space-separated positionals; `[x]` is optional.
    pub args: &'static str,
    pub flags: &'static [Flag],
    pub help: &'static str,
}

const fn spec(
    cmd: &'static str,
    args: &'static str,
    flags: &'static [Flag],
    help: &'static str,
) -> Spec {
    Spec {
        cmd,
        args,
        flags,
        help,
    }
}

const YES: Flag = sw("yes", "Skip the confirmation prompt");
const PW: Flag = sw("password-stdin", "Read the password from stdin");
const HOSTNAME: Flag = opt("hostname", "name", "Guest hostname for the cloud-init seed");
const SEED_USER: Flag = opt("user", "name", "Guest user for the cloud-init seed");
const SSH_KEY: Flag = opt("ssh-key", "key|@file", "SSH public key, inline or @file");
const MODE: Flag = opt(
    "mode",
    "cloud-init|auto",
    "Seed mode: cloud-init or autoinstall",
);
const SEED: &[Flag] = &[HOSTNAME, SEED_USER, SSH_KEY, MODE];
const FOLLOW: &[Flag] = &[
    sw("follow", "Keep polling and print new output"),
    opt(
        "interval",
        "ms",
        "Poll interval with --follow (default 1000, minimum 200)",
    ),
];
const CONFIRM: &[Flag] = &[YES];

pub const GROUPS: &[(&str, &str)] = &[
    ("profile", "Manage saved connection profiles"),
    ("host", "Inspect and configure the hypervisor host"),
    ("host idrac", "iDRAC connection used for hardware health"),
    ("host addr", "Management address for the next boot"),
    ("host cert", "TLS certificate of the management listener"),
    ("host ports", "NIC port roles for the next boot"),
    ("host update", "Firmware update slots"),
    ("vd", "PERC virtual disks"),
    ("disk", "Guest disks on the datastore"),
    ("iso", "ISO library"),
    ("guest", "Manage guests"),
    ("guest nic", "Guest network interface"),
    ("guest seed", "Cloud-init seed of a guest disk"),
    ("guest agent", "In-guest agent"),
    ("guest power", "Graceful guest power control"),
    ("guest boot", "Boot choice for the installed image"),
    (
        "guest boot-next",
        "Guests started automatically on the next host boot",
    ),
    ("vm", "Legacy VM table"),
    ("image", "Legacy image table"),
    ("logs", "Host and guest serial logs"),
    ("audit", "Audit log export"),
    ("auth", "Signed-in role and local RBAC users"),
    ("auth users", "Local RBAC accounts"),
];

pub const COMMANDS: &[Spec] = &[
    spec(
        "login",
        "",
        &[opt("user", "name", "Operator user name"), PW],
        "Sign in and save the session token",
    ),
    spec(
        "logout",
        "",
        &[],
        "Revoke the session and forget the saved token",
    ),
    spec(
        "whoami",
        "",
        &[],
        "Show the operator account and active profile",
    ),
    spec("auth me", "", &[], "Show the signed-in user and role"),
    spec("auth users list", "", &[], "List local RBAC accounts"),
    spec(
        "auth users add",
        "name",
        &[
            opt(
                "role",
                "admin|operator|auditor",
                "Role for the local account",
            ),
            opt("password", "password", "Password for the local account"),
            PW,
        ],
        "Create or update a local RBAC account",
    ),
    spec(
        "auth users delete",
        "name",
        &[],
        "Delete a non-primary local RBAC account",
    ),
    spec("profile list", "", &[], "List profiles"),
    spec(
        "profile show",
        "[name]",
        &[],
        "Show a profile (token redacted)",
    ),
    spec("profile use", "name", &[], "Make a profile the default"),
    spec("profile delete", "name", &[], "Delete a profile"),
    spec(
        "host overview",
        "",
        &[],
        "Show guests, address, clock, and host settings",
    ),
    spec("host clock", "", &[], "Show host clock status"),
    spec(
        "host hardware",
        "",
        &[],
        "Show hardware topology and health",
    ),
    spec(
        "host hardware-poll",
        "",
        &[],
        "Request an immediate iDRAC poll",
    ),
    spec("host idrac get", "", &[], "Show the iDRAC configuration"),
    spec(
        "host idrac set",
        "",
        &[
            opt("ip", "ipv4", "iDRAC IPv4 address (required)"),
            opt("port", "port", "iDRAC HTTPS port (default 443)"),
            opt("user", "name", "iDRAC user (required)"),
            sw("persist", "Keep the configuration across host reboots"),
            opt("pin", "sha256", "Pin the iDRAC certificate"),
            PW,
        ],
        "Save the iDRAC configuration",
    ),
    spec(
        "host idrac clear",
        "",
        CONFIRM,
        "Clear the iDRAC configuration",
    ),
    spec(
        "host addr get",
        "",
        &[],
        "Show saved and active management address",
    ),
    spec(
        "host addr set",
        "ip prefix gw dns name",
        &[],
        "Save a static address (0.0.0.0 or '-' for none)",
    ),
    spec(
        "host addr clear",
        "",
        CONFIRM,
        "Return to DHCP on the next boot",
    ),
    spec("host cert get", "", &[], "Show which certificate is in use"),
    spec(
        "host cert set",
        "",
        &[
            opt("cert", "pem", "Certificate PEM file (required)"),
            opt(
                "key",
                "pem",
                "PKCS#8 RSA-2048 private key PEM file (required)",
            ),
        ],
        "Install an operator certificate",
    ),
    spec(
        "host cert clear",
        "",
        CONFIRM,
        "Remove the operator certificate",
    ),
    spec("host ports get", "", &[], "Show NIC port roles"),
    spec(
        "host ports dual",
        "mgmt guest",
        &[],
        "Use separate ports (0 or 1) for management and guests",
    ),
    spec("host ports single", "func", &[], "Share one port (0 or 1)"),
    spec(
        "host ports reset",
        "",
        &[],
        "Restore the default port roles",
    ),
    spec("host update status", "", &[], "Show firmware update slots"),
    spec(
        "host update upload",
        "efi-path",
        &[],
        "Stage a firmware image (PE, at most 8 MiB)",
    ),
    spec("host update confirm", "", &[], "Confirm the staged image"),
    spec(
        "host update rollback",
        "",
        &[],
        "Roll back the staged or applied image",
    ),
    spec("host poweroff", "", CONFIRM, "Power off the host"),
    spec("host panic", "", CONFIRM, "Trigger a host panic dump"),
    spec("vd list", "", &[], "List virtual disks"),
    spec(
        "vd attach",
        "id",
        &[
            sw("force", "Attach even if the disk holds foreign data"),
            YES,
        ],
        "Attach a virtual disk as the datastore",
    ),
    spec("disk list", "", &[], "List disks"),
    spec("disk create", "mib", &[], "Create a disk"),
    spec("disk grow", "off mib", &[], "Grow a disk to a new size"),
    spec("disk delete", "off", CONFIRM, "Delete a disk"),
    spec(
        "disk install",
        "off",
        CONFIRM,
        "Install from the library ISO onto a disk",
    ),
    spec("disk template", "off", &[], "Mark a disk as a template"),
    spec("disk untemplate", "off", &[], "Clear the template mark"),
    spec(
        "disk clone",
        "off",
        &[
            HOSTNAME,
            SEED_USER,
            SSH_KEY,
            MODE,
            sw("wait", "Wait for the clone to finish"),
        ],
        "Clone a disk",
    ),
    spec("disk clone-status", "", &[], "Show clone progress"),
    spec("disk clone-cancel", "", &[], "Cancel the running clone"),
    spec(
        "disk export",
        "off",
        &[
            opt("out", "file", "Destination image path"),
            opt("format", "raw|qcow2|vmdk", "Image format (default raw)"),
        ],
        "Export a stopped guest disk or template",
    ),
    spec(
        "disk import",
        "file",
        &[
            opt(
                "off",
                "disk",
                "Existing disk offset (default: carve a new disk)",
            ),
            opt(
                "format",
                "auto|raw|qcow2|vmdk",
                "Image format (default auto)",
            ),
            opt("name", "display_name", "Optional guest display name"),
            YES,
        ],
        "Import a raw, qcow2, or VMDK image onto a guest disk",
    ),
    spec("iso status", "", &[], "Show the ISO library"),
    spec(
        "iso upload",
        "file",
        &[
            opt(
                "name",
                "iso-name",
                "Name stored on the host (default: file name)",
            ),
            sw("resume", "Resume the partial upload of the same size"),
            sw("force", "Clear any ISO already in the library first"),
        ],
        "Upload an ISO and verify its SHA-256",
    ),
    spec("iso clear", "", CONFIRM, "Clear the ISO library"),
    spec("guest list", "", &[], "List guests"),
    spec(
        "guest create-linux",
        "mib",
        SEED,
        "Create and install a Linux guest",
    ),
    spec(
        "guest start",
        "off|1|2",
        &[],
        "Start a guest by disk offset (0 or 1: installed window, 2: first tail)",
    ),
    spec("guest stop", "[off]", &[], "Stop a guest"),
    spec("guest pause", "[off]", &[], "Pause a guest"),
    spec("guest resume", "[off]", &[], "Resume a guest"),
    spec("guest cpu", "off vcpus", &[], "Set the vCPU count"),
    spec(
        "guest nic set",
        "off manual|dhcp-pinned ip prefix gw dns",
        &[],
        "Save a guest address",
    ),
    spec(
        "guest nic dhcp",
        "off",
        &[],
        "Discover a DHCP offer (not saved)",
    ),
    spec("guest nic detach", "off", &[], "Remove the guest NIC"),
    spec("guest seed get", "off", &[], "Show the seed"),
    spec(
        "guest seed set",
        "off",
        SEED,
        "Save a seed (--hostname, --user, --ssh-key required)",
    ),
    spec("guest seed delete", "off", &[], "Delete the seed"),
    spec("guest agent status", "[off]", &[], "Show agent status"),
    spec(
        "guest agent shutdown",
        "[off]",
        &[],
        "Ask the agent to shut down",
    ),
    spec(
        "guest agent reboot",
        "[off]",
        &[],
        "Ask the agent to reboot",
    ),
    spec(
        "guest agent time-sync",
        "[off]",
        &[],
        "Sync the guest clock",
    ),
    spec(
        "guest power status",
        "",
        &[],
        "Show the pending power request",
    ),
    spec(
        "guest power shutdown",
        "[off]",
        &[],
        "Request a graceful shutdown",
    ),
    spec(
        "guest power reboot",
        "[off]",
        &[],
        "Request a graceful reboot",
    ),
    spec("guest boot status", "", &[], "Show the boot choice"),
    spec("guest boot installed", "", &[], "Boot the installed image"),
    spec("guest boot reinstall", "", CONFIRM, "Reinstall the image"),
    spec(
        "guest boot-next set",
        "off|1 [delay-secs]",
        &[],
        "Start this guest on the next host boot",
    ),
    spec(
        "guest boot-next clear",
        "[off|1]",
        &[],
        "Forget one guest, or all of them",
    ),
    spec("vm list", "", &[], "Count VMs in the legacy table"),
    spec("image list", "", &[], "Count images in the legacy table"),
    spec("logs host", "", FOLLOW, "Show the host serial log"),
    spec("logs guest", "[slot]", FOLLOW, "Show a guest console log"),
    spec(
        "audit export",
        "",
        &[
            opt("format", "json|csv", "Export format (default json)"),
            opt("out", "path", "Write to a file"),
        ],
        "Export the audit log",
    ),
    spec(
        "api",
        "GET|POST|DELETE path",
        &[
            opt("body", "str", "Request body"),
            opt(
                "body-file",
                "path",
                "Request body from a file ('-' for stdin)",
            ),
            opt("content-type", "type", "Content-Type header"),
            opt("header", "K:V", "Extra header (repeatable)"),
        ],
        "Send a raw API request",
    ),
];

#[derive(Clone, Default, PartialEq)]
pub struct Global {
    pub host: Option<String>,
    pub profile: Option<String>,
    pub config: Option<String>,
    pub cacert: Option<String>,
    pub pin_sha256: Option<String>,
    pub insecure: bool,
    pub token: Option<String>,
    pub timeout: Option<Duration>,
    pub json: bool,
    pub verbose: bool,
}

impl std::fmt::Debug for Global {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Global")
            .field("host", &self.host)
            .field("profile", &self.profile)
            .field("config", &self.config)
            .field("cacert", &self.cacert)
            .field("pin_sha256", &self.pin_sha256)
            .field("insecure", &self.insecure)
            .field(
                "token",
                &self.token.as_ref().map(|_| crate::config::REDACTED),
            )
            .field("timeout", &self.timeout)
            .field("json", &self.json)
            .field("verbose", &self.verbose)
            .finish()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Invocation {
    pub global: Global,
    pub cmd: &'static str,
    pub args: Vec<String>,
    pub flags: BTreeMap<&'static str, Vec<String>>,
}

impl Invocation {
    pub fn has(&self, f: &str) -> bool {
        self.flags.contains_key(f)
    }
    pub fn flag(&self, f: &str) -> Option<&str> {
        self.flags.get(f).and_then(|v| v.last()).map(String::as_str)
    }
    pub fn require(&self, f: &str) -> Result<&str> {
        self.flag(f)
            .ok_or_else(|| Error::usage(format!("`raynu {}` requires --{f}", self.cmd)))
    }
    pub fn arg(&self, i: usize) -> &str {
        &self.args[i]
    }
    pub fn opt_arg(&self, i: usize) -> Option<&str> {
        self.args.get(i).map(String::as_str)
    }
}

#[derive(Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Parsed {
    Help(String),
    Version,
    Run(Invocation),
}

pub fn parse_timeout(s: &str) -> Result<Duration> {
    s.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0 && *v <= 86_400.0)
        .map(|v| Duration::from_secs_f64(v.max(0.001)))
        .ok_or_else(|| Error::usage(format!("invalid timeout '{s}': expected seconds > 0")))
}

pub fn parse_method(s: &str) -> Result<Method> {
    match s.to_ascii_uppercase().as_str() {
        "GET" => Ok(Method::Get),
        "POST" => Ok(Method::Post),
        "DELETE" => Ok(Method::Delete),
        _ => Err(Error::usage(format!(
            "unsupported method '{s}': use GET, POST, or DELETE"
        ))),
    }
}

pub fn parse_header(s: &str) -> Result<(String, String)> {
    let (k, v) = s
        .split_once(':')
        .ok_or_else(|| Error::usage("--header expects K:V"))?;
    if s.chars().any(|c| c.is_control() && c != '\t') {
        return Err(Error::usage("--header must not contain control characters"));
    }
    let (k, v) = (k.trim(), v.trim());
    validate_header(k, v)?;
    let lower = k.to_ascii_lowercase();
    if [
        "host",
        "content-length",
        "connection",
        "transfer-encoding",
        "user-agent",
        "content-type",
    ]
    .contains(&lower.as_str())
    {
        let hint = if lower == "content-type" {
            " (use --content-type)"
        } else {
            ""
        };
        return Err(Error::usage(format!(
            "header {k} is set by the client{hint}"
        )));
    }
    Ok((k.into(), v.into()))
}

fn is_flag(a: &str) -> bool {
    a.starts_with('-') && a.len() > 1
}

fn find_spec(cmd: &str) -> Option<&'static Spec> {
    COMMANDS.iter().find(|s| s.cmd == cmd)
}

fn is_group(cmd: &str) -> bool {
    GROUPS.iter().any(|(g, _)| *g == cmd)
}

fn child(parent: &str, word: &str) -> String {
    if parent.is_empty() {
        word.to_string()
    } else {
        format!("{parent} {word}")
    }
}

fn set_global(g: &mut Global, name: &str, v: String) -> Result<()> {
    match name {
        "host" => {
            Target::parse(&v)?;
            g.host = Some(v);
        }
        "profile" => {
            if !crate::config::valid_profile_name(&v) {
                return Err(Error::usage(format!("invalid profile name '{v}'")));
            }
            g.profile = Some(v);
        }
        "config" => g.config = Some(v),
        "cacert" => g.cacert = Some(v),
        "pin-sha256" => {
            crate::tls::parse_pin(&v)?;
            g.pin_sha256 = Some(v);
        }
        "token" => g.token = Some(v),
        "timeout" => g.timeout = Some(parse_timeout(&v)?),
        "insecure" => g.insecure = true,
        "json" => g.json = true,
        "verbose" => g.verbose = true,
        _ => unreachable!("global flag {name}"),
    }
    Ok(())
}

pub fn parse(argv: &[String]) -> Result<Parsed> {
    let mut inv = Invocation::default();
    let mut path = String::new();
    let mut leaf: Option<&'static Spec> = None;
    let mut help = false;
    let mut only_args = false;
    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_str();
        i += 1;
        if !only_args && a == "--" {
            only_args = true;
            continue;
        }
        if !only_args && is_flag(a) {
            let (name, inline) = match a {
                "-h" => ("help", None),
                "-V" => ("version", None),
                "-y" => ("yes", None),
                "-f" => ("follow", None),
                _ => {
                    let long = a
                        .strip_prefix("--")
                        .ok_or_else(|| Error::usage(format!("unknown flag '{a}'")))?;
                    match long.split_once('=') {
                        Some((n, v)) => (n, Some(v)),
                        None => (long, None),
                    }
                }
            };
            if matches!(name, "password" | "pass" | "passwd" | "idrac-password")
                && leaf.map(|s| s.cmd) != Some("auth users add")
            {
                return Err(Error::usage(
                    "passwords are not accepted on the command line; use --password-stdin or the interactive prompt",
                ));
            }
            let global = GLOBALS.iter().find(|f| f.name == name);
            let local = leaf.and_then(|s| s.flags.iter().find(|f| f.name == name));
            let Some(flag) = global.or(local) else {
                // A local flag ahead of its command is ambiguous; say where it goes.
                if leaf.is_none()
                    && COMMANDS
                        .iter()
                        .any(|s| s.flags.iter().any(|f| f.name == name))
                {
                    return Err(Error::usage(format!("put --{name} after the subcommand")));
                }
                return Err(Error::usage(format!("unknown flag '--{name}'")));
            };
            let value = if flag.value.is_empty() {
                if inline.is_some() {
                    return Err(Error::usage(format!("--{name} takes no value")));
                }
                String::new()
            } else if let Some(v) = inline {
                v.to_string()
            } else {
                let v = argv
                    .get(i)
                    .filter(|v| !v.starts_with("--"))
                    .ok_or_else(|| Error::usage(format!("--{name} requires a value")))?;
                i += 1;
                v.clone()
            };
            match name {
                "help" => help = true,
                "version" => return Ok(Parsed::Version),
                _ if global.is_some() => set_global(&mut inv.global, name, value)?,
                _ => {
                    if inv.has(name) && name != "header" {
                        return Err(Error::usage(format!("--{name} given more than once")));
                    }
                    inv.flags.entry(flag.name).or_default().push(value);
                }
            }
            continue;
        }
        if leaf.is_some() {
            inv.args.push(a.to_string());
            continue;
        }
        if path.is_empty() && a == "help" {
            help = true;
            continue;
        }
        let next = child(&path, a);
        if let Some(s) = find_spec(&next) {
            leaf = Some(s);
        } else if !is_group(&next) {
            let hint = if path.is_empty() {
                "raynu --help".into()
            } else {
                format!("raynu {path} --help")
            };
            return Err(Error::usage(format!(
                "unknown command '{next}' (see `{hint}`)"
            )));
        }
        path = next;
    }
    if help || (path.is_empty() && argv.is_empty()) {
        return Ok(Parsed::Help(help_text(&path)));
    }
    let Some(s) = leaf else {
        let what = if path.is_empty() {
            "raynu".to_string()
        } else {
            format!("raynu {path}")
        };
        return Err(Error::usage(format!(
            "missing command for `{what}` (see `{what} --help`)"
        )));
    };
    inv.cmd = s.cmd;
    let names: Vec<&str> = s.args.split_whitespace().collect();
    let required = names.iter().filter(|n| !n.starts_with('[')).count();
    if inv.args.len() < required {
        return Err(Error::usage(format!(
            "missing <{}>\nusage: {}",
            names[inv.args.len()],
            usage(s)
        )));
    }
    if inv.args.len() > names.len() {
        return Err(Error::usage(format!(
            "unexpected argument '{}'\nusage: {}",
            inv.args[names.len()],
            usage(s)
        )));
    }
    let g = &inv.global;
    if g.insecure && (g.cacert.is_some() || g.pin_sha256.is_some()) {
        return Err(Error::usage(
            "--insecure cannot be combined with --cacert or --pin-sha256",
        ));
    }
    validate(&inv)?;
    Ok(Parsed::Run(inv))
}

/// Checks that need no I/O, so bad input fails before any connection.
fn validate(inv: &Invocation) -> Result<()> {
    let exclusive = |a: &str, b: &str| {
        if inv.has(a) && inv.has(b) {
            Err(Error::usage(format!(
                "--{a} and --{b} cannot be used together"
            )))
        } else {
            Ok(())
        }
    };
    match inv.cmd {
        "api" => {
            parse_method(inv.arg(0))?;
            validate_path(inv.arg(1))?;
            exclusive("body", "body-file")?;
            if let Some(ct) = inv.flag("content-type") {
                validate_header("Content-Type", ct)?;
            }
            for h in inv.flags.get("header").into_iter().flatten() {
                parse_header(h)?;
            }
        }
        "iso upload" => exclusive("resume", "force")?,
        "host idrac set" => {
            crate::routes::idrac_fields(inv)?;
        }
        "host cert set" => {
            inv.require("cert")?;
            inv.require("key")?;
        }
        "logs host" | "logs guest" => {
            crate::routes::log_target(inv)?;
        }
        "audit export" => {
            crate::routes::audit_path(inv)?;
        }
        "profile use" | "profile delete" | "profile show" => {
            if let Some(n) = inv.opt_arg(0) {
                if !crate::config::valid_profile_name(n) {
                    return Err(Error::usage(format!("invalid profile name '{n}'")));
                }
            }
        }
        _ => {
            crate::routes::route(inv)?;
            crate::routes::seed_args(inv)?;
        }
    }
    Ok(())
}

fn usage(s: &Spec) -> String {
    let mut u = format!("raynu {}", s.cmd);
    for a in s.args.split_whitespace() {
        if a.starts_with('[') {
            u.push_str(&format!(" {a}"));
        } else {
            u.push_str(&format!(" <{a}>"));
        }
    }
    if !s.flags.is_empty() {
        u.push_str(" [flags]");
    }
    u
}

fn flag_rows(flags: &[Flag]) -> String {
    let rows: Vec<(String, String)> = flags
        .iter()
        .map(|f| {
            let l = if f.value.is_empty() {
                format!("  --{}", f.name)
            } else {
                format!("  --{} <{}>", f.name, f.value)
            };
            (l, f.help.to_string())
        })
        .collect();
    crate::render::kv(&rows)
}

pub fn help_text(path: &str) -> String {
    let mut out = String::new();
    if let Some(s) = find_spec(path) {
        out.push_str(&format!("{}\n\nUsage: {}\n", s.help, usage(s)));
        if !s.flags.is_empty() {
            out.push_str(&format!("\nFlags:\n{}", flag_rows(s.flags)));
        }
        match s.cmd {
            "login" => out.push_str("\nThe password comes from --password-stdin, RAYNU_PASSWORD, or a hidden prompt.\n"),
            "host idrac set" => out.push_str("\nThe password comes from --password-stdin, RAYNU_IDRAC_PASSWORD, or a hidden prompt.\n"),
            _ => {}
        }
    } else {
        if path.is_empty() {
            out.push_str("raynu: operator CLI for the RayNu-V REST API\n\nUsage: raynu [global flags] <command> [args]\n");
        } else {
            let about = GROUPS
                .iter()
                .find(|(g, _)| *g == path)
                .map(|g| g.1)
                .unwrap_or("");
            out.push_str(&format!(
                "{about}\n\nUsage: raynu {path} <command> [args]\n"
            ));
        }
        let prefix = if path.is_empty() {
            String::new()
        } else {
            format!("{path} ")
        };
        let mut rows: Vec<(String, String)> = Vec::new();
        for s in COMMANDS {
            let Some(rest) = s.cmd.strip_prefix(prefix.as_str()) else {
                continue;
            };
            let word = rest.split(' ').next().unwrap_or(rest);
            let label = format!("  {word}");
            if rows.iter().any(|(l, _)| *l == label) {
                continue;
            }
            let full = child(path, word);
            let about = GROUPS
                .iter()
                .find(|(g, _)| *g == full)
                .map(|g| g.1)
                .unwrap_or(s.help);
            rows.push((label, about.to_string()));
        }
        out.push_str(&format!("\nCommands:\n{}", crate::render::kv(&rows)));
    }
    out.push_str(&format!("\nGlobal flags:\n{}", flag_rows(GLOBALS)));
    if path.is_empty() {
        out.push_str(
            "\nExit codes: 0 ok, 1 error, 2 usage, 3 auth, 4 network/TLS, 5 API rejection\n",
        );
    }
    out
}
