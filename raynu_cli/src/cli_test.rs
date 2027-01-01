use crate::cli::{parse, Invocation, Parsed, COMMANDS, GROUPS};
use crate::routes;
use std::collections::BTreeSet;

fn argv(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

fn inv(s: &str) -> Invocation {
    match parse(&argv(s)) {
        Ok(Parsed::Run(i)) => i,
        other => panic!("{s}: {other:?}"),
    }
}

fn usage_err(args: &[String]) -> String {
    let e = parse(args).expect_err(&format!("{args:?} should fail"));
    assert_eq!(e.exit_code(), 2, "{args:?}");
    e.msg
}

const SEED: &str = "--hostname web --user ops --ssh-key @k.pub";

/// (command line, method, path)
const ROUTES: &[(&str, &str, &str)] = &[
    ("host overview", "GET", "/host/overview"),
    ("host clock", "GET", "/host/clock"),
    ("host hardware", "GET", "/host/hardware"),
    ("host hardware-poll", "POST", "/host/hardware/poll"),
    ("host idrac get", "GET", "/host/idrac"),
    ("host idrac clear --yes", "POST", "/host/idrac/clear"),
    ("host addr get", "GET", "/host/addr"),
    (
        "host addr set 10.0.0.5 24 10.0.0.1 1.1.1.1 raynu.lab",
        "POST",
        "/host/addr/10.0.0.5/24/10.0.0.1/1.1.1.1/raynu.lab",
    ),
    (
        "host addr set 10.0.0.5 24 0.0.0.0 0.0.0.0 -",
        "POST",
        "/host/addr/10.0.0.5/24/0.0.0.0/0.0.0.0/-",
    ),
    ("host addr clear", "POST", "/host/addr/clear"),
    ("host cert get", "GET", "/host/cert"),
    ("host cert clear", "POST", "/host/cert/clear"),
    ("host ports get", "GET", "/host/ports"),
    ("host ports dual 1 0", "POST", "/host/ports/dual/1/0"),
    ("host ports single 1", "POST", "/host/ports/single/1"),
    ("host ports reset", "POST", "/host/ports/reset"),
    ("host update status", "GET", "/host/update"),
    ("host update confirm", "POST", "/host/update/confirm"),
    ("host update rollback", "POST", "/host/update/rollback"),
    ("host poweroff", "POST", "/host/poweroff"),
    ("host panic -y", "POST", "/host/panic"),
    ("vd list", "GET", "/perc/vds"),
    ("vd attach 1", "POST", "/perc/vds/1/attach"),
    ("vd attach 1 --force", "POST", "/perc/vds/1/attach/force"),
    ("disk list", "GET", "/perc/disks"),
    ("disk create 1024", "POST", "/perc/disks/create/1024"),
    (
        "disk grow 1048576 2048",
        "POST",
        "/perc/disks/1048576/grow/2048",
    ),
    ("disk delete 1048576", "POST", "/perc/disks/1048576/delete"),
    (
        "disk install 1048576",
        "POST",
        "/perc/disks/1048576/install",
    ),
    (
        "disk template 1048576",
        "POST",
        "/perc/disks/1048576/template",
    ),
    (
        "disk untemplate 1048576",
        "POST",
        "/perc/disks/1048576/untemplate",
    ),
    (
        "disk clone 1048576 --wait",
        "POST",
        "/perc/disks/1048576/clone",
    ),
    ("disk clone-status", "GET", "/perc/clone/status"),
    ("disk clone-cancel", "POST", "/perc/clone/cancel"),
    ("iso status", "GET", "/perc/library/status"),
    ("iso clear", "POST", "/perc/library/clear"),
    ("guest list", "GET", "/perc/guests"),
    (
        "guest create-linux 10240",
        "POST",
        "/perc/guests/1/linux/10240",
    ),
    ("guest start 0", "POST", "/perc/guests/1/start"),
    ("guest start 1", "POST", "/perc/guests/1/start"),
    ("guest start 2", "POST", "/perc/guests/2/start"),
    (
        "guest start 8589934592",
        "POST",
        "/perc/guests/disk/8589934592/start",
    ),
    ("guest stop", "POST", "/perc/guests/stop"),
    ("guest stop 0", "POST", "/perc/guests/disk/0/stop"),
    ("guest pause", "POST", "/perc/guests/pause"),
    ("guest pause 7", "POST", "/perc/guests/disk/7/pause"),
    ("guest resume", "POST", "/perc/guests/resume"),
    ("guest resume 7", "POST", "/perc/guests/disk/7/resume"),
    ("guest cpu 7 2", "POST", "/perc/cpu/7/2"),
    (
        "guest nic set 7 manual 10.0.0.9 24 10.0.0.1 1.1.1.1",
        "POST",
        "/perc/nic/7/m/10.0.0.9/24/10.0.0.1/1.1.1.1",
    ),
    (
        "guest nic set 7 dhcp-pinned 10.0.0.9 24 0.0.0.0 0.0.0.0",
        "POST",
        "/perc/nic/7/d/10.0.0.9/24/0.0.0.0/0.0.0.0",
    ),
    ("guest nic dhcp 7", "POST", "/perc/nic/7/dhcp"),
    ("guest nic detach 7", "POST", "/perc/nic/7/detach"),
    ("guest seed get 7", "GET", "/perc/guests/disk/7/seed"),
    (
        "guest seed set 7 --hostname web --user ops --ssh-key @k.pub --mode auto",
        "POST",
        "/perc/guests/disk/7/seed",
    ),
    ("guest seed delete 7", "DELETE", "/perc/guests/disk/7/seed"),
    ("guest agent status", "GET", "/perc/guests/agent"),
    ("guest agent status 7", "GET", "/perc/guests/disk/7/agent"),
    (
        "guest agent shutdown",
        "POST",
        "/perc/guests/agent/shutdown",
    ),
    (
        "guest agent shutdown 7",
        "POST",
        "/perc/guests/disk/7/agent/shutdown",
    ),
    ("guest agent reboot", "POST", "/perc/guests/agent/reboot"),
    (
        "guest agent reboot 7",
        "POST",
        "/perc/guests/disk/7/agent/reboot",
    ),
    (
        "guest agent time-sync",
        "POST",
        "/perc/guests/agent/time-sync",
    ),
    (
        "guest agent time-sync 7",
        "POST",
        "/perc/guests/disk/7/agent/time-sync",
    ),
    ("guest power status", "GET", "/perc/guests/power"),
    (
        "guest power shutdown",
        "POST",
        "/perc/guests/power/shutdown",
    ),
    (
        "guest power reboot 7",
        "POST",
        "/perc/guests/disk/7/power/reboot",
    ),
    ("guest boot status", "GET", "/perc/boot"),
    ("guest boot installed", "POST", "/perc/boot/installed"),
    ("guest boot reinstall", "POST", "/perc/boot/reinstall"),
    (
        "guest boot-next set 1 10",
        "POST",
        "/perc/guests/1/boot-next/10",
    ),
    (
        "guest boot-next set 7",
        "POST",
        "/perc/guests/disk/7/boot-next/0",
    ),
    (
        "guest boot-next clear",
        "POST",
        "/perc/guests/boot-next/clear",
    ),
    (
        "guest boot-next clear 7",
        "POST",
        "/perc/guests/disk/7/boot-next/clear",
    ),
    ("vm list", "GET", "/vms"),
    ("image list", "GET", "/images"),
];

const HANDLED: &[&str] = &[
    "login --user admin --password-stdin",
    "logout",
    "whoami",
    "auth me",
    "auth users list",
    "auth users add alice --role auditor --password-stdin",
    "auth users delete alice",
    "profile list",
    "profile show",
    "profile show lab",
    "profile use lab",
    "profile delete lab",
    "host idrac set --ip 10.0.0.2 --port 8443 --user root --persist --password-stdin",
    "host cert set --cert c.pem --key k.pem",
    "host update upload fw.efi",
    "iso upload a.iso --name b.iso --resume",
    "iso upload a.iso --force",
    "disk export 1048576 --out disk.raw --format raw",
    "disk import disk.qcow2 --format auto --name lab",
    "disk import disk.raw --off 1048576 --yes",
    "logs host --follow --interval 200",
    "logs guest 2",
    "audit export --format csv --out a.csv",
    "api post /x --body {} --content-type application/json --header A:1 --header B:2",
    "api DELETE /x --body-file f",
];

#[test]
fn every_command_parses_and_maps() {
    let mut seen = BTreeSet::new();
    for (line, method, path) in ROUTES {
        let i = inv(line);
        let r = routes::route(&i)
            .unwrap()
            .unwrap_or_else(|| panic!("{line}: no route"));
        assert_eq!(
            (r.req.method.as_str(), r.req.path.as_str()),
            (*method, *path),
            "{line}"
        );
        let spec = COMMANDS.iter().find(|s| s.cmd == i.cmd).unwrap();
        assert_eq!(
            r.confirm.is_some(),
            spec.flags.iter().any(|f| f.name == "yes") && *line != "vd attach 1",
            "{line}"
        );
        seen.insert(i.cmd);
    }
    for line in HANDLED {
        let i = inv(line);
        assert!(routes::route(&i).unwrap().is_none(), "{line}");
        seen.insert(i.cmd);
    }
    for s in COMMANDS {
        assert!(seen.contains(s.cmd), "untested command {}", s.cmd);
    }
}

#[test]
fn destructive_set() {
    let d: BTreeSet<_> = ROUTES
        .iter()
        .map(|(l, _, _)| inv(l))
        .filter(|i| routes::route(i).unwrap().unwrap().confirm.is_some())
        .map(|i| i.cmd)
        .collect();
    let want: BTreeSet<_> = [
        "host poweroff",
        "host panic",
        "disk delete",
        "host cert clear",
        "host addr clear",
        "host idrac clear",
        "iso clear",
        "vd attach",
        "disk install",
        "guest boot reinstall",
    ]
    .into();
    assert_eq!(d, want);
}

#[test]
fn globals_anywhere() {
    let pin = "ab".repeat(32);
    let flags = format!("--host https://h --profile p --config /c --pin-sha256 {pin} --token t --timeout 5 --json --verbose");
    let a = inv(&format!("{flags} disk create 64"));
    let b = inv(&format!("disk create 64 {flags}"));
    let c = inv(&format!("disk {flags} create 64"));
    assert_eq!(a, b);
    assert_eq!(a, c);
    assert!(a.global.json && a.global.verbose);
    assert!(!format!("{:?}", a.global).contains("\"t\""));
    assert_eq!(
        inv("disk --host=https://h create 64")
            .global
            .host
            .as_deref(),
        Some("https://h")
    );
    assert!(inv("whoami --insecure").global.insecure);
    assert_eq!(
        inv("--cacert /ca whoami").global.cacert.as_deref(),
        Some("/ca")
    );
}

#[test]
fn help_and_version() {
    assert_eq!(parse(&argv("-V")).unwrap(), Parsed::Version);
    assert_eq!(parse(&argv("--version")).unwrap(), Parsed::Version);
    assert!(matches!(parse(&[]).unwrap(), Parsed::Help(h) if h.contains("guest")));
    for g in GROUPS
        .iter()
        .map(|g| g.0)
        .chain(COMMANDS.iter().map(|s| s.cmd))
    {
        match parse(&argv(&format!("{g} --help"))).unwrap() {
            Parsed::Help(h) => assert!(h.contains(&format!("Usage: raynu {g}")), "{h}"),
            o => panic!("{o:?}"),
        }
    }
    assert_eq!(
        parse(&argv("help disk")).unwrap(),
        parse(&argv("disk -h")).unwrap()
    );
}

#[test]
fn bad_usage() {
    for line in [
        "nope",
        "disk",
        "disk nope",
        "--json",
        "disk create",
        "disk create 1 2",
        "disk create x",
        "disk create +1",
        "disk create 99999999999999999999",
        "disk list --bogus",
        "--yes disk list",
        "disk list --host",
        "disk list --host ftp://x",
        "disk list --timeout 0",
        "disk list --timeout inf",
        "disk list --pin-sha256 abc",
        "disk list --json=1",
        "disk list --insecure --cacert /c",
        "disk list --profile a/b",
        "vd attach 300",
        "host ports single 2",
        "host addr set 1.2.3 24 1.1.1.1 1.1.1.1 n",
        "host addr set 1.2.3.4 24 1.1.1.1 1.1.1.1 a/b",
        "host idrac set --ip 1.2.3.4",
        "host idrac set --ip 1.2.3.4 --user u --port 0",
        "host cert set --cert c",
        "iso upload f --resume --force",
        "guest nic set 1 auto 1.1.1.1 24 1.1.1.1 1.1.1.1",
        "guest seed set 1 --hostname a --user b",
        "disk clone 1 --hostname a",
        "disk clone 1 --hostname a --user b --ssh-key k --mode x",
        "logs host --follow --interval 100",
        "logs host --interval 500",
        "logs guest x",
        "audit export --format xml",
        "api PUT /x",
        "api GET x",
        "api POST /x --body a --body-file b",
        "api GET /x --header nocolon",
        "api GET /x --header Content-Length:5",
        "guest cpu 1 0",
        "guest boot-next set 1 70000",
    ] {
        usage_err(&argv(line));
    }
}

#[test]
fn no_password_flag() {
    for line in [
        "login --password hunter22",
        "login --password=hunter22",
        "host idrac set --password hunter22",
        "auth users add alice --role auditor --password hunter22",
        "auth users add alice --role auditor --password=hunter22",
    ] {
        let m = usage_err(&argv(line));
        assert!(
            m.contains("--password-stdin") && !m.contains("hunter22"),
            "{m}"
        );
    }
}

#[test]
fn api_injection_refused() {
    for p in [
        "/x\r\nHost: evil",
        "/x\n",
        "/x\r",
        "/x\u{0}",
        "/x y",
        "x",
        "http://evil/",
    ] {
        usage_err(&["api".into(), "GET".into(), p.into()]);
    }
    usage_err(&[
        "api".into(),
        "GET".into(),
        "/x".into(),
        "--header".into(),
        "A: b\r\nC: d".into(),
    ]);
    usage_err(&[
        "api".into(),
        "POST".into(),
        "/x".into(),
        "--content-type".into(),
        "a\r\nb".into(),
    ]);
}

#[test]
fn bodies() {
    let i = inv(&format!("disk clone 1 {SEED} --mode cloud-init"));
    let mut s = routes::seed_args(&i).unwrap().unwrap();
    s.ssh_key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA\n".into();
    assert_eq!(
        s.body().unwrap(),
        r#"{"hostname":"web","username":"ops","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA","mode":"cloud"}"#
    );
    s.ssh_key = "-----BEGIN OPENSSH PRIVATE KEY-----".into();
    assert!(s.body().is_err());

    let pin = vec!["AB"; 32].join(":");
    let f = routes::idrac_fields(&inv(&format!(
        "host idrac set --ip 10.0.0.2 --user root --persist --pin {pin}"
    )))
    .unwrap();
    assert_eq!(
        f.body("pw").unwrap(),
        format!("10.0.0.2\n443\nroot\npw\n1\n{}", "ab".repeat(32))
    );
    let f = routes::idrac_fields(&inv("host idrac set --ip 10.0.0.2 --user root")).unwrap();
    assert_eq!(f.body("pw").unwrap(), "10.0.0.2\n443\nroot\npw\n0\n");
    assert!(f.body("a\nb").is_err());
}
