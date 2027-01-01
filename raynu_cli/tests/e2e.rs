//! End-to-end tests: the CLI against the firmware's own TLS server and
//! REST dispatchers over loopback.

mod common;
#[path = "common/fw_mgmt.rs"]
mod mgmt;

use common::*;
use r640_hypervisor::boot::serial;
use r640_hypervisor::mgmt as fw;
use raynu_cli::config::Config;
use raynu_cli::tls::{sha256, Versions};
use std::os::unix::fs::PermissionsExt;

const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab";
const CHUNK: usize = 65536;

fn iso(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| ((i * 31 + i / 251) as u8) ^ seed)
        .collect()
}

fn pe(len: usize) -> Vec<u8> {
    let mut b = iso(len, 0x5a);
    b[..2].copy_from_slice(b"MZ");
    b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    b[0x80..0x84].copy_from_slice(b"PE\0\0");
    b
}

fn add_operator() {
    let r = fw::operator::operator_rest(
        fw::api::RestMethod::Post,
        "/auth/operator",
        Some(LAB),
        "admin\ncorrect-horse",
    );
    assert!(matches!(
        r,
        fw::operator::OperatorHttp::Json { status: 200, .. }
    ));
}

fn attach() {
    fw::disk_store::attach_vd(1, fw::megaraid::IRON_LD1_BYTES, false, true, false).unwrap();
    // Guests only boot from disks past the 8 GiB window.
    fw::disk_store::restore_table(fw::disk_store::DiskTable::empty(
        fw::megaraid::PERC_IMAGE_BYTES,
    ));
}

// ---------- TLS ----------

#[test]
fn tls13_and_tls12_with_cacert_and_pin() {
    let cert = self_signed();
    let s = Server::tls(&cert);
    let pem_path = s.file("ca.pem", pem("CERTIFICATE", &cert));
    let der_path = s.file("ca.der", &cert);
    let pin = fingerprint(&cert);
    let colons = pin
        .as_bytes()
        .chunks(2)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect::<Vec<_>>()
        .join(":");
    for (v, want) in [
        (Versions::Tls13Only, "TLSv1_3"),
        (Versions::Tls12Only, "TLSv1_2"),
    ] {
        let c = s.cli().versions(v);
        let o = c
            .run(&format!("--verbose --json --cacert {pem_path} host clock"))
            .ok();
        assert!(o.err.contains(want), "{}", o.err);
        assert!(o.err.contains("Authorization: Bearer <redacted>") && !o.err.contains(LAB));
        assert_eq!(o.json().bool_of("ok"), Some(true));
        let o = c
            .run(&format!("--verbose --pin-sha256 {colons} host clock"))
            .ok();
        assert!(o.err.contains(want), "{}", o.err);
    }
    // Default negotiation, DER input, DNS name, and env-provided trust.
    let o = s
        .cli()
        .env("RAYNU_CACERT", &der_path)
        .run("--verbose host clock")
        .ok();
    assert!(o.err.contains("TLSv1_3"));
    s.cli()
        .run(&format!(
            "--host https://localhost:{} --cacert {der_path} host clock",
            s.port
        ))
        .ok();
    s.cli()
        .run(&format!(
            "--cacert {der_path} --pin-sha256 {pin} host clock"
        ))
        .ok();
}

#[test]
fn tls_fails_closed() {
    let cert = self_signed();
    let s = Server::tls(&cert);
    let pin = fingerprint(&cert);
    let o = s.cli().run("host clock").code(4);
    assert!(
        o.err.contains("--cacert") && o.err.contains("--pin-sha256"),
        "{}",
        o.err
    );
    assert!(o.out.is_empty());
    for v in [Versions::Tls13Only, Versions::Tls12Only] {
        let o = s
            .cli()
            .versions(v)
            .run(&format!("--pin-sha256 {} host clock", "0".repeat(64)))
            .code(4);
        assert!(o.err.contains("does not match"), "{}", o.err);
    }
    let other = s.file(
        "other.der",
        include_bytes!("../../assets/tls/lab-ca.crt.der"),
    );
    s.cli().run(&format!("--cacert {other} host clock")).code(4);
    s.cli()
        .run(&format!("--cacert {other} --pin-sha256 {pin} host clock"))
        .code(4);
    assert!(
        s.seen().is_empty(),
        "no request may be sent over an untrusted connection"
    );

    let o = s.cli().run("--insecure host clock").ok();
    assert!(o.err.contains("WARNING"), "{}", o.err);
}

#[test]
fn tls_ca_chain_and_name_checks() {
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut ca = params("test ca", &[]);
    ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = ca.self_signed(&ca_key).unwrap();
    let leaf = params("leaf", &["localhost"])
        .signed_by(&rsa_key(), &ca, &ca_key)
        .unwrap();
    let s = Server::tls(leaf.der());
    let ca_path = s.file("root.der", ca.der());
    s.cli()
        .run(&format!(
            "--host https://localhost:{} --cacert {ca_path} host clock",
            s.port
        ))
        .ok();
    let o = s
        .cli()
        .run(&format!("--cacert {ca_path} host clock"))
        .code(4);
    assert!(o.err.contains("does not cover"), "{}", o.err);
}

#[test]
fn tls_accepts_supplied_ca_flagged_leaf() {
    let mut p = params("openssl style", &["127.0.0.1"]);
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let cert = p.self_signed(&rsa_key()).unwrap().der().to_vec();
    let s = Server::tls(&cert);
    let path = s.file("leaf.der", &cert);
    s.cli().run(&format!("--cacert {path} host clock")).ok();
    s.cli()
        .run(&format!(
            "--host https://localhost:{} --cacert {path} host clock",
            s.port
        ))
        .code(4);

    let mut p = params("expired", &["127.0.0.1"]);
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    p.not_before = rcgen::date_time_ymd(2000, 1, 1);
    p.not_after = rcgen::date_time_ymd(2001, 1, 1);
    let old = p.self_signed(&rsa_key()).unwrap().der().to_vec();
    install_cert(&old);
    let path = s.file("old.der", &old);
    s.cli().run(&format!("--cacert {path} host clock")).code(4);
}

#[test]
fn pinned_cert_without_private_key_is_rejected() {
    // The server replays a certificate whose key it does not hold.
    let stranger = rcgen::KeyPair::generate().unwrap();
    let cert = params("victim", &["127.0.0.1"])
        .self_signed(&stranger)
        .unwrap()
        .der()
        .to_vec();
    let s = Server::tls(&cert);
    let pin = fingerprint(&cert);
    for v in [Versions::Tls13Only, Versions::Tls12Only] {
        s.cli()
            .versions(v)
            .run(&format!("--pin-sha256 {pin} host clock"))
            .code(4);
        s.cli().versions(v).run("--insecure host clock").code(4);
    }
    assert!(s.seen().is_empty());
}

// ---------- auth ----------

#[test]
fn login_whoami_logout_over_tls() {
    let cert = self_signed();
    let s = Server::tls(&cert);
    let pin = fingerprint(&cert);
    let c = s.bare();
    let target = format!("--host {} --pin-sha256 {pin}", s.url);

    let o = c.run(&format!("{target} login")).code(3);
    assert!(o.err.contains("no operator account"));
    add_operator();
    s.take();

    c.clone()
        .stdin("wrong-password\n")
        .run(&format!("{target} login --user admin --password-stdin"))
        .code(3);
    assert!(!s.config().exists());
    s.take();

    let o = c
        .clone()
        .stdin("correct-horse\n")
        .run(&format!(
            "--verbose {target} login --user admin --password-stdin"
        ))
        .ok();
    let req = s.last();
    assert_eq!(
        (req.method.as_str(), req.path.as_str()),
        ("POST", "/auth/login")
    );
    assert_eq!(req.text(), "admin\ncorrect-horse");
    assert_eq!(req.header("Authorization"), None);
    let cfg = Config::load(&s.config()).unwrap();
    let p = &cfg.profiles["default"];
    let token = p.token.clone().unwrap();
    assert_eq!(token.len(), 32);
    assert_eq!(p.pin_sha256.as_deref(), Some(pin.as_str()));
    assert!(!o.out.contains(&token) && !o.err.contains("correct-horse"));
    assert_eq!(
        std::fs::metadata(s.config()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!std::fs::read_to_string(s.config())
        .unwrap()
        .contains("correct-horse"));

    let o = c.run("whoami").ok();
    assert!(
        o.out.contains("admin") && o.out.contains("default") && o.out.contains("present"),
        "{}",
        o.out
    );
    assert!(!o.out.contains(&token));
    c.run("host overview").ok();
    assert_eq!(
        s.last().header("Authorization"),
        Some(format!("Bearer {token}").as_str())
    );

    c.run("logout").ok();
    assert!(Config::load(&s.config()).unwrap().profiles["default"]
        .token
        .is_none());
    c.run("host overview").code(3);
}

#[test]
fn profiles_and_auth_errors() {
    let s = Server::plain();
    add_operator();
    let c = s.bare().env("RAYNU_PASSWORD", "correct-horse");
    // User name discovered from GET /auth/operator.
    let o = c
        .run(&format!("--json --host {} --profile lab login", s.url))
        .ok();
    let token = Config::load(&s.config()).unwrap().profiles["lab"]
        .token
        .clone()
        .unwrap();
    c.run(&format!("--host {} login", s.url)).ok();
    c.run("host clock").ok();
    // Signing out revokes only this profile's session on the host.
    let saved = Config::load(&s.config()).unwrap().profiles["default"]
        .token
        .clone()
        .unwrap();
    c.run("logout").ok();
    c.run(&format!("--token {saved} host clock")).code(3);
    c.run("--profile lab host clock").ok();
    c.run("--profile lab logout").ok();
    c.run(&format!("--token {token} host clock")).code(3);
    c.run(&format!("--host {} login", s.url)).ok();
    c.run(&format!("--host {} --profile lab login", s.url)).ok();
    c.run("--profile lab host clock").ok();

    let o = c.run("profile list").ok();
    assert!(o.out.contains("lab") && !o.out.contains(&token));
    let o = c.run("profile show lab").ok();
    assert!(o.out.contains("<redacted>") && !o.out.contains(&token));
    assert!(!c.run("--json profile list").ok().out.contains(&token));
    c.run("profile use lab").ok();
    c.run("host clock").ok();
    c.run("--profile default host clock").ok();
    c.run("profile delete lab").ok();
    c.run("host clock").ok();
    c.run("profile show lab").code(1);
    c.run("--profile nope host clock").code(1);
    c.run("--token deadbeef host clock").code(3);

    std::fs::set_permissions(s.config(), std::fs::Permissions::from_mode(0o644)).unwrap();
    let o = c.run("host clock").code(1);
    assert!(o.err.contains("chmod 600"));
}

#[test]
fn json_login_redacts_token() {
    let s = Server::plain();
    add_operator();
    let o = s
        .bare()
        .stdin("correct-horse\n")
        .run(&format!(
            "--json --verbose --host {} --profile lab login --password-stdin",
            s.url
        ))
        .ok();
    let token = Config::load(&s.config()).unwrap().profiles["lab"]
        .token
        .clone()
        .unwrap();
    assert!(fw::operator::session_matches(&token));
    assert_eq!(
        o.out,
        format!(
            "{{\"ok\":true,\"profile\":\"lab\",\"host\":\"{}\",\"user\":\"admin\",\"token\":\"<redacted>\"}}\n",
            s.url
        )
    );
    assert_eq!(o.json().str_of("token"), Some("<redacted>"));
    assert!(!o.out.contains(&token) && !o.err.contains(&token));
}

// ---------- uploads ----------

#[test]
fn iso_upload_over_tls() {
    let cert = self_signed();
    let s = Server::tls(&cert);
    let c = s.cli().env("RAYNU_PIN_SHA256", &fingerprint(&cert));
    let data = iso(2 * CHUNK + 4096, 1);
    let path = s.file("test image.iso", &data);
    let o = c.args(&["--json", "iso", "upload", &path]).ok();
    let j = o.json();
    assert_eq!(j.bool_of("done"), Some(true));
    assert_eq!(j.str_of("sha256"), Some(fingerprint(&data).as_str()));
    assert!(o.err.contains("100%"), "{}", o.err);
    // The status query and all three chunks share one TLS handshake.
    assert_eq!(s.connections(), 1);
    let seen = s.take();
    assert_eq!(seen[0].path, "/perc/library/status");
    assert!(seen
        .iter()
        .all(|r| r.header("Connection") == Some("keep-alive")));
    let posts: Vec<Seen> = seen
        .into_iter()
        .into_iter()
        .filter(|r| r.method == "POST")
        .collect();
    assert_eq!(posts.len(), 3);
    for (i, r) in posts.iter().enumerate() {
        assert_eq!(
            r.path,
            format!("/perc/library/{}/{}", i * CHUNK, data.len())
        );
        assert_eq!(r.header("X-Raynu-Filename"), Some("testimage.iso"));
        assert_eq!(r.header("Content-Type"), Some("application/octet-stream"));
        assert!(r.body.len() <= CHUNK);
    }
    assert_eq!(fw::iso_library::held_sha256(), Some(sha256(&data)));
    assert!(c.run("iso status").ok().out.contains("testimage.iso"));
    assert_eq!(s.last().header("Connection"), Some("close"));
}

fn trace(s: &Server) -> Vec<(usize, String)> {
    s.take().into_iter().map(|r| (r.conn, r.path)).collect()
}

#[test]
fn iso_upload_reconnects_after_mid_stream_drop() {
    let cert = self_signed();
    let s = Server::tls(&cert);
    let c = s.cli().env("RAYNU_PIN_SHA256", &fingerprint(&cert));
    let data = iso(4 * CHUNK, 5);
    let path = s.file("drop.iso", &data);
    let chunk = |i: usize| format!("/perc/library/{}/{}", i * CHUNK, data.len());
    let status = "/perc/library/status".to_string();

    // The second chunk lands, then the connection dies before the reply.
    let victim = chunk(1);
    let mut dropped = false;
    s.hook(move |r| {
        if r.path == victim && !dropped {
            dropped = true;
            Act::DropAfter
        } else {
            Act::Pass
        }
    });
    let o = c.run(&format!("--json iso upload {path}")).ok();
    assert!(o.err.contains("retry 1/3"), "{}", o.err);
    assert!(o
        .err
        .contains(&format!("verified sha256 {}", fingerprint(&data))));
    assert_eq!(o.json().str_of("sha256"), Some(fingerprint(&data).as_str()));
    assert_eq!(
        trace(&s),
        [
            (1, status.clone()),
            (1, chunk(0)),
            (1, chunk(1)),
            (2, status.clone()),
            (2, chunk(2)),
            (2, chunk(3)),
        ]
    );
    assert_eq!(fw::iso_library::held_sha256(), Some(sha256(&data)));

    // The server closes an idle connection right after the first chunk.
    let victim = chunk(0);
    s.hook(move |r| {
        if r.path == victim {
            Act::PassThenClose
        } else {
            Act::Pass
        }
    });
    c.run(&format!("iso upload {path} --force")).ok();
    let t = trace(&s);
    assert_eq!(t.last().unwrap(), &(4, chunk(3)));
    assert_eq!(fw::iso_library::held_sha256(), Some(sha256(&data)));
}

#[test]
fn firmware_upload_over_tls_reuses_and_recovers() {
    let cert = self_signed();
    let s = Server::tls(&cert);
    let c = s
        .cli()
        .env("RAYNU_PIN_SHA256", &fingerprint(&cert))
        .versions(Versions::Tls12Only);
    let img = pe(3 * CHUNK);
    let path = s.file("fw.bin", &img);
    let chunk = |i: usize| format!("/host/update/chunk/{}/{}", i * CHUNK, img.len());

    c.run(&format!("host update upload {path}")).ok();
    assert_eq!(s.connections(), 1);
    assert!(s
        .take()
        .iter()
        .all(|r| r.header("Connection") == Some("keep-alive")));
    assert_eq!(fw::fw_update::record().sha[1], sha256(&img));

    // A lost reply on the last chunk restarts from offset 0.
    let victim = chunk(2);
    let mut dropped = false;
    s.hook(move |r| {
        if r.path == victim && !dropped {
            dropped = true;
            Act::DropAfter
        } else {
            Act::Pass
        }
    });
    let o = c.run(&format!("host update upload {path}")).ok();
    assert!(o.err.contains("retry 1/3"), "{}", o.err);
    let want: Vec<(usize, String)> = (2..4)
        .flat_map(|n| (0..3).map(move |i| (n, i)))
        .map(|(n, i)| (n, chunk(i)))
        .collect();
    assert_eq!(trace(&s), want);
    assert_eq!(fw::fw_update::record().pending, Some(1));
    assert_eq!(fw::fw_update::record().sha[1], sha256(&img));

    let victim = chunk(1);
    s.hook(move |r| {
        if r.path == victim {
            Act::Drop
        } else {
            Act::Pass
        }
    });
    let o = c.run(&format!("host update upload {path}")).code(4);
    assert!(
        o.err.contains("after 3 retries") && o.err.contains("host update status"),
        "{}",
        o.err
    );
    assert_eq!(s.seen().iter().filter(|r| r.path == chunk(0)).count(), 4);
}

#[test]
fn firmware_upload_over_tls_accepts_four_and_a_half_mib() {
    let cert = self_signed();
    let s = Server::tls(&cert);
    let c = s
        .cli()
        .env("RAYNU_PIN_SHA256", &fingerprint(&cert))
        .versions(Versions::Tls12Only);
    // Wave 12 signed EFI is 4,285,472 B, above the old 4 MiB slot.
    let img = pe(4 * 1024 * 1024 + 512 * 1024);
    let path = s.file("fw-4m5.bin", &img);
    c.run(&format!("host update upload {path}")).ok();
    assert_eq!(s.connections(), 1);
    assert_eq!(fw::fw_update::record().pending, Some(1));
    assert_eq!(fw::fw_update::record().len[1], img.len() as u32);
    assert_eq!(fw::fw_update::record().sha[1], sha256(&img));
    let too_big = s.file("fw-too-big.bin", pe(8 * 1024 * 1024 + 1));
    c.run(&format!("host update upload {too_big}")).code(1);
}

#[test]
fn iso_resume_force_and_mismatch() {
    let s = Server::plain();
    let c = s.cli();
    let data = iso(4 * CHUNK, 2);
    let total = data.len() as u64;
    let path = s.file("a.iso", &data);

    c.run(&format!("iso upload {path} --resume")).code(1);
    fw::iso_library::accept_upload(0, total, &data[..CHUNK], b"a.iso").unwrap();
    s.take();
    c.run(&format!("iso upload {path}")).ok();
    let posts: Vec<String> = s
        .take()
        .into_iter()
        .filter(|r| r.method == "POST")
        .map(|r| r.path)
        .collect();
    assert_eq!(posts[0], format!("/perc/library/{CHUNK}/{total}"));
    assert_eq!(posts.len(), 3);

    // Same content again is a no-op.
    c.run(&format!("iso upload {path}")).ok();
    assert!(s.take().iter().all(|r| r.method == "GET"));

    let other = iso(3 * CHUNK, 3);
    let other_path = s.file("b.iso", &other);
    let o = c.run(&format!("iso upload {other_path}")).code(1);
    assert!(o.err.contains("--force"));
    s.take();
    c.run(&format!(
        "iso upload {other_path} --force --name renamed.iso"
    ))
    .ok();
    assert_eq!(s.take()[1].path, "/perc/library/clear");
    assert_eq!(fw::iso_library::held_sha256(), Some(sha256(&other)));

    // A partial upload under another name needs --resume.
    c.run("iso clear --yes").ok();
    fw::iso_library::accept_upload(0, total, &data[..CHUNK], b"zzz").unwrap();
    c.run(&format!("iso upload {path}")).code(1);
    c.run(&format!("iso upload {path} --resume")).ok();

    // Simulated corruption in the server's digest.
    s.hook(|r| {
        if r.path.starts_with(&format!("/perc/library/{}/", 2 * CHUNK)) {
            Act::Edit(Box::new(|resp| {
                let t = String::from_utf8(resp).unwrap();
                let i = t.find("\"sha256\":\"").unwrap() + 10;
                format!("{}{}{}", &t[..i], "0".repeat(64), &t[i + 64..]).into_bytes()
            }))
        } else {
            Act::Pass
        }
    });
    let o = c.run(&format!("iso upload {other_path} --force")).code(1);
    assert!(o.err.contains("SHA-256 mismatch"), "{}", o.err);
    s.unhook();

    let bad = s.file("odd.iso", [0u8; 1000]);
    c.run(&format!("iso upload {bad}")).code(1);
}

#[test]
fn iso_retries_transient_errors() {
    let s = Server::plain();
    let c = s.cli();
    let data = iso(3 * CHUNK, 4);
    let path = s.file("r.iso", &data);
    let mut n = 0;
    s.hook(move |r| {
        if r.method != "POST" {
            return Act::Pass;
        }
        n += 1;
        match n {
            1 => Act::Drop,
            3 => Act::DropAfter,
            4 => Act::DropAfter, // final chunk lands but the reply is lost
            _ => Act::Pass,
        }
    });
    let o = c.run(&format!("iso upload {path}")).ok();
    assert_eq!(o.err.matches("retry 1/3").count(), 3, "{}", o.err);
    assert_eq!(fw::iso_library::held_sha256(), Some(sha256(&data)));

    s.take();
    s.hook(|r| {
        if r.path.starts_with("/perc/library/0/") {
            Act::Drop
        } else {
            Act::Pass
        }
    });
    let o = c.run(&format!("iso upload {path} --force")).code(4);
    assert!(o.err.contains("after 3 retries"), "{}", o.err);
    assert_eq!(
        s.seen()
            .iter()
            .filter(|r| r.path.starts_with("/perc/library/0/"))
            .count(),
        4
    );
}

#[test]
fn firmware_upload() {
    let s = Server::plain();
    let c = s.cli();
    let mut not_mz = pe(4096);
    not_mz[0] = b'X';
    let mut not_pe = pe(4096);
    not_pe[0x80] = b'X';
    for (name, data) in [
        ("a.bin", not_mz),
        ("b.bin", not_pe),
        ("c.bin", pe(8 * 1024 * 1024 + 1)),
        ("d.bin", Vec::new()),
    ] {
        let p = s.file(name, data);
        c.run(&format!("host update upload {p}")).code(1);
    }
    assert!(s.seen().is_empty());

    let img = pe(2 * CHUNK + 100);
    let p = s.file("fw.bin", &img);
    c.run(&format!("host update upload {p}")).ok();
    let paths: Vec<String> = s.take().into_iter().map(|r| r.path).collect();
    assert_eq!(paths.len(), 3);
    assert_eq!(
        paths[2],
        format!("/host/update/chunk/{}/{}", 2 * CHUNK, img.len())
    );
    let rec = fw::fw_update::record();
    assert_eq!(rec.pending, Some(1));
    assert_eq!(rec.sha[1], sha256(&img));

    assert_eq!(
        c.run("--json host update status")
            .ok()
            .json()
            .u64_of("pending"),
        Some(1)
    );
    c.run("host update confirm").code(5);
    while fw::fw_update::next_image_sector(fw::megaraid::IRON_LD1_BYTES).is_some() {
        fw::fw_update::ack_image_sector();
    }
    c.run("host update confirm").ok();
    c.run("host update rollback").ok();
}

// ---------- host ----------

#[test]
fn host_configuration() {
    let s = Server::plain();
    let c = s.cli();
    let o = c.run("host overview").ok();
    assert!(
        o.out.contains("[guests]") && o.out.contains("[clock]"),
        "{}",
        o.out
    );
    c.run("host clock").ok();
    assert!(c.run("host hardware").ok().out.contains("[topo]"));
    c.run("host hardware-poll").code(5);

    let pin = "cd".repeat(32);
    let o = c
        .clone()
        .env("RAYNU_IDRAC_PASSWORD", "calvin-secret")
        .run(&format!(
            "--verbose host idrac set --ip 10.0.0.24 --user root --persist --pin {pin}"
        ))
        .ok();
    assert!(!o.err.contains("calvin-secret"));
    assert_eq!(
        s.last().text(),
        format!("10.0.0.24\n443\nroot\ncalvin-secret\n1\n{pin}")
    );
    let j = c.run("--json host idrac get").ok().json();
    assert_eq!(
        (j.bool_of("configured"), j.bool_of("pinned")),
        (Some(true), Some(true))
    );
    c.run("host hardware-poll").ok();
    c.run("host idrac clear --yes").ok();

    c.run("host addr set 10.99.99.50 24 10.99.99.1 1.1.1.1 raynu.lab")
        .ok();
    assert!(c.run("host addr get").ok().out.contains("10.99.99.50"));
    c.run("host addr clear --yes").ok();

    c.run("host ports dual 1 0").ok();
    c.run("host ports dual 1 1").code(5);
    c.run("host ports single 1").ok();
    c.run("host ports reset").ok();
    c.run("host ports get").ok();

    let cert = s.file("c.pem", pem("CERTIFICATE", &self_signed()));
    let key_pem = pem("PRIVATE KEY", LAB_KEY);
    let key = s.file("k.pem", &key_pem);
    let o = c
        .run(&format!(
            "--verbose host cert set --cert {cert} --key {key}"
        ))
        .ok();
    assert!(!o.err.contains(key_pem.lines().nth(1).unwrap()));
    assert_eq!(
        s.last().text(),
        pem("CERTIFICATE", &{
            let mut b = [0u8; 2048];
            let n = fw::host_cert::copy_cert(&mut b).unwrap();
            b[..n].to_vec()
        }) + &key_pem
    );
    assert!(c.run("host cert get").ok().out.contains("operator"));
    c.run(&format!("host cert set --cert {cert} --key {cert}"))
        .code(1);
    c.run("host cert clear --yes").ok();
}

#[test]
fn destructive_guard() {
    let s = Server::plain();
    let c = s.cli();
    for cmd in [
        "host poweroff",
        "host panic",
        "disk delete 1048576",
        "host cert clear",
        "host addr clear",
        "host idrac clear",
        "iso clear",
        "vd attach 1 --force",
        "guest boot reinstall",
        "disk install 1048576",
    ] {
        let o = c.run(cmd).code(2);
        assert!(o.err.contains("--yes"), "{}", o.err);
    }
    c.clone().tty().stdin("n\n").run("host poweroff").code(1);
    c.clone().tty().stdin("\n").run("host poweroff").code(1);
    assert!(s.seen().is_empty());
    assert!(!fw::host_power::spa_poweroff_latched());

    let o = c.clone().tty().stdin("y\n").run("host poweroff").ok();
    assert!(o.err.contains("[y/N]"));
    assert!(fw::host_power::spa_poweroff_latched());
    c.run("host panic --yes").ok();
    assert!(fw::host_panic::requested());
}

#[test]
fn wipe_guards() {
    let s = Server::plain();
    let c = s.cli();
    let guarded = |cmd: &str, path: &str| {
        s.take();
        let o = c.run(cmd).code(2);
        assert!(o.err.contains("--yes"), "{}", o.err);
        c.clone().tty().stdin("n\n").run(cmd).code(1);
        assert!(
            s.seen().is_empty(),
            "{cmd} sent a request without confirmation"
        );
        let o = c.run(&format!("--json {cmd} --yes")).ok();
        let r = s.last();
        assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", path));
        o.json()
    };

    fw::megaraid::store_discovered(&[vd(1, false)]);
    c.run("vd attach 1").ok();
    fw::disk_store::reset_for_test();
    fw::megaraid::store_discovered(&[vd(1, true)]);
    guarded("vd attach 1 --force", "/perc/vds/1/attach/force");
    assert!(fw::disk_store::attached());

    fw::disk_store::restore_table(fw::disk_store::DiskTable::empty(
        fw::megaraid::PERC_IMAGE_BYTES,
    ));
    let off = fw::disk_store::carve(10240).unwrap().spare_off;
    fw::iso_library::accept_upload(0, 1024, &[0x11; 1024], b"a.iso").unwrap();
    let j = guarded(
        &format!("disk install {off}"),
        &format!("/perc/disks/{off}/install"),
    );
    assert_eq!(j.str_of("reason"), Some("install"));

    // The image latch this route needs cannot be set outside firmware tests.
    let o = c.run("guest boot reinstall --yes").code(5);
    assert!(o.err.contains("noimage"), "{}", o.err);
    s.hook(|r| {
        if r.path == "/perc/boot/reinstall" {
            Act::Reply(http(200, r#"{"ok":true,"choice":"reinstall"}"#))
        } else {
            Act::Pass
        }
    });
    let j = guarded("guest boot reinstall", "/perc/boot/reinstall");
    assert_eq!(j.str_of("choice"), Some("reinstall"));
}

// ---------- storage and guests ----------

fn vd(id: u8, foreign: bool) -> fw::megaraid::DiscoveredVd {
    fw::megaraid::DiscoveredVd {
        target_id: id,
        size_bytes: fw::megaraid::IRON_LD1_BYTES,
        has_disk_table: false,
        has_write_sig: !foreign,
        has_foreign_gpt: foreign,
        attached: false,
    }
}

#[test]
fn vd_and_disks() {
    let s = Server::plain();
    let c = s.cli();
    fw::megaraid::store_discovered(&[vd(1, true)]);
    assert!(c.run("vd list").ok().out.contains("TARGET_ID"));
    let o = c.run("--json vd attach 1").code(5);
    assert_eq!(o.json().str_of("reason"), Some("foreign_os"));
    c.run("vd attach 1 --force --yes").ok();

    let off = c
        .run("--json disk create 64")
        .ok()
        .json()
        .u64_of("off")
        .unwrap();
    let o = c.run("disk list").ok();
    assert!(
        o.out.contains("OFF") && o.out.contains(&off.to_string()),
        "{}",
        o.out
    );
    c.run(&format!("disk grow {off} 128")).ok();
    c.run(&format!("disk template {off}")).ok();
    assert!(fw::disk_store::is_template(off));
    c.run(&format!("disk untemplate {off}")).ok();
    let o = c.run(&format!("disk install {off} --yes")).code(5);
    assert!(o.err.contains("noiso"));

    c.run(&format!("disk clone {off}")).ok();
    assert_eq!(s.last().body.len(), 0);
    assert!(c.run("disk clone-status").ok().out.contains("cloning"));
    c.run("disk clone-cancel").ok();

    s.hook(|r| {
        if r.path == "/perc/clone/status" {
            fw::disk_clone::step_clone_with(512, |_, _, _, _, _| {
                fw::megaraid::CloneChunkOutcome::Copied
            });
        }
        Act::Pass
    });
    let keyfile = s.file("id.pub", format!("{KEY}\n"));
    let o = c
        .run(&format!("--json disk clone {off} --hostname web1 --user ops --ssh-key @{keyfile} --mode cloud-init --wait"))
        .ok();
    assert_eq!(o.json().str_of("state"), Some("done"));
    let dst = o.json().u64_of("dst_off").unwrap();
    assert_eq!(
        fw::cloud_init::get(dst).unwrap().spec.hostname_str(),
        "web1"
    );
    s.unhook();

    c.run(&format!("disk delete {dst} --yes")).ok();
    assert!(!fw::disk_store::disk_known(dst));
}

#[test]
fn guests() {
    let s = Server::plain();
    let c = s.cli();
    attach();
    fw::guest_pause::note_tsc_offsetting(
        r640_hypervisor::vmx::fields::CPU_BASED_USE_TSC_OFFSETTING,
    );
    let off = c
        .run("--json disk create 10240")
        .ok()
        .json()
        .u64_of("off")
        .unwrap()
        .to_string();

    let o = c.run("guest list").ok();
    assert!(o.out.contains(&off), "{}", o.out);

    c.args(&[
        "guest",
        "seed",
        "set",
        &off,
        "--hostname",
        "web2",
        "--user",
        "ops",
        "--ssh-key",
        KEY,
        "--mode",
        "auto",
    ])
    .ok();
    assert_eq!(
        c.run(&format!("--json guest seed get {off}"))
            .ok()
            .json()
            .str_of("mode"),
        Some("autoinstall")
    );
    c.run(&format!("guest seed delete {off}")).ok();
    assert_eq!(s.last().header("Content-Length"), Some("0"));
    c.args(&[
        "guest",
        "seed",
        "set",
        &off,
        "--hostname",
        "web2",
        "--user",
        "root",
        "--ssh-key",
        KEY,
    ])
    .code(5);

    c.run(&format!("guest cpu {off} 2")).ok();
    c.run(&format!(
        "guest nic set {off} manual 10.99.99.40 24 10.99.99.1 1.1.1.1"
    ))
    .ok();
    c.run(&format!(
        "guest nic set {off} dhcp-pinned 10.99.99.41 24 10.99.99.1 1.1.1.1"
    ))
    .ok();
    let o = c.run(&format!("guest nic dhcp {off}")).code(5);
    assert!(o.err.contains("noffer"), "{}", o.err);
    c.run(&format!("guest nic detach {off}")).ok();

    c.run(&format!("guest boot-next set {off} 5")).ok();
    c.run(&format!("guest boot-next clear {off}")).ok();
    c.run("guest boot-next clear").ok();

    c.run("guest start 1").code(5);
    c.run("guest start 2").code(5);
    c.run(&format!("guest start {off}")).ok();
    c.run("guest pause").ok();
    c.run(&format!("guest resume {off}")).ok();
    c.run("guest agent status").ok();
    c.run(&format!("guest agent status {off}")).ok();
    c.run("guest agent time-sync").code(5);
    c.run(&format!("guest power reboot {off}")).ok();
    c.run("guest power status").ok();
    c.run("guest stop").ok();

    c.run("guest boot status").ok();
    c.run("guest boot installed").code(5);

    let o = c
        .args(&[
            "--json",
            "guest",
            "create-linux",
            "10240",
            "--hostname",
            "web3",
            "--user",
            "ops",
            "--ssh-key",
            KEY,
        ])
        .ok();
    assert_eq!(o.json().bool_of("seed"), Some(true));
    c.run("vm list").ok();
    c.run("image list").ok();
}

#[test]
fn busy_reply_is_a_failure() {
    let s = Server::plain();
    s.hook(|_| Act::Reply(http(200, r#"{"ok":true,"busy":true}"#)));
    s.cli().run("guest start 1").code(5);
    s.cli().run("api POST /perc/guests/1/start").ok();
}

// ---------- logs, audit, api ----------

#[test]
fn logs_and_follow() {
    let s = Server::plain();
    let c = s.cli();
    serial::write_line("boot: one");
    assert_eq!(c.run("logs host").ok().out, "boot: one\r\n");
    assert_eq!(
        c.run("--json logs host").ok().json().str_of("log"),
        Some("boot: one\r\n")
    );

    let mut n = 0;
    s.hook(move |_| {
        n += 1;
        match n {
            2 => serial::write_line("boot: two"),
            3 => {
                serial::serial_log_clear();
                serial::write_line("zzz");
            }
            _ => {}
        }
        Act::Pass
    });
    let o = c.run("logs host --follow --interval 200").ok();
    assert_eq!(o.out, "boot: one\r\nboot: two\r\nzzz\r\n");
    s.unhook();

    r640_hypervisor::guest::slot::with_slot(1, || {
        for b in b"login: " {
            serial::write_guest_byte_nowait(*b);
        }
    });
    assert_eq!(c.run("logs guest 1").ok().out, "login: ");
    c.run("logs guest").ok();
    c.run("logs guest 9").code(5);
}

#[test]
fn audit_export() {
    let s = Server::plain();
    let c = s.cli();
    c.run("--json audit export").ok().json();
    let csv = c.run("audit export --format csv").ok().out;
    assert!(csv.contains(','), "{csv}");
    let path = s.dir.join("audit.csv");
    let path = path.to_str().unwrap();
    c.run(&format!("audit export --format csv --out {path}"))
        .ok();
    assert!(std::fs::read_to_string(path).unwrap().contains(','));
}

#[test]
fn raw_api() {
    let s = Server::plain();
    let c = s.cli();
    s.hook(|r| match r.path.as_str() {
        "/echo" => Act::Reply(http(200, r#"{"echo":true}"#)),
        "/chunked" => Act::Reply(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n".to_vec(),
        ),
        "/eof" => Act::Reply(b"HTTP/1.1 200 OK\r\n\r\nplain".to_vec()),
        "/boom" => Act::Reply(http(503, r#"{"error":"later"}"#)),
        "/hang" => Act::Hang,
        _ => Act::Pass,
    });
    let o = c
        .run(r#"--json api POST /echo --body {"a":1} --header X-Test:yes"#)
        .ok();
    assert_eq!(o.out, "{\"echo\":true}\n");
    let r = s.last();
    assert_eq!(r.text(), r#"{"a":1}"#);
    assert_eq!(r.header("Content-Type"), Some("application/json"));
    assert_eq!(r.header("X-Test"), Some("yes"));
    assert_eq!(r.header("User-Agent"), Some("raynu-cli/0.1.0"));
    assert_eq!(
        r.header("Host"),
        Some(format!("127.0.0.1:{}", s.port).as_str())
    );

    c.clone()
        .stdin("abc")
        .run("api DELETE /echo --body-file - --content-type text/plain")
        .ok();
    let r = s.last();
    assert_eq!(
        (
            r.method.as_str(),
            r.text().as_str(),
            r.header("Content-Type")
        ),
        ("DELETE", "abc", Some("text/plain"))
    );
    c.run("api GET /chunked").ok().json();
    assert_eq!(c.run("api GET /eof").ok().out, "plain\n");
    assert!(c.run("api GET /boom").code(5).err.contains("later"));
    assert!(c
        .run("--timeout 0.3 api GET /hang")
        .code(4)
        .err
        .contains("timed out"));

    let anon = s.bare().env("RAYNU_HOST", &s.url);
    anon.run("api GET /auth/operator").ok();
    anon.run("api GET /host/clock").code(3);
    anon.run("host clock").code(3);
}

// ---------- the real binary ----------

#[test]
fn binary_exit_codes() {
    let s = Server::plain();
    let bin = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_raynu"))
            .args(args)
            .env_clear()
            .env("RAYNU_CONFIG", s.config())
            .env("RAYNU_HOST", &s.url)
            .env("RAYNU_TOKEN", LAB)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };
    let o = bin(&["--json", "host", "clock"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "{\"ok\":true,\"synced\":false}\n"
    );
    assert_eq!(bin(&["profile", "show"]).status.code(), Some(1));
    assert_eq!(bin(&["bogus"]).status.code(), Some(2));
    assert_eq!(bin(&["host", "poweroff"]).status.code(), Some(2));
    assert_eq!(
        bin(&["--token", "nope", "host", "clock"]).status.code(),
        Some(3)
    );
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    assert_eq!(
        bin(&[
            "--host",
            &format!("http://127.0.0.1:{closed}"),
            "host",
            "clock"
        ])
        .status
        .code(),
        Some(4)
    );
    assert_eq!(bin(&["disk", "create", "64"]).status.code(), Some(5));
}

#[test]
fn disk_export_import_round_trip_raw_qcow2_vmdk() {
    let cert = self_signed();
    let s = Server::tls(&cert);
    let pin = fingerprint(&cert);
    let c = s.cli();
    let tls = format!("--pin-sha256 {pin}");
    fw::disk_xfer::reset_host_for_test();
    fw::megaraid::store_discovered(&[vd(1, false)]);
    c.run(&format!("{tls} vd attach 1 --yes")).ok();
    fw::disk_store::restore_table(fw::disk_store::DiskTable::empty(
        fw::megaraid::PERC_IMAGE_BYTES,
    ));

    let mut img = vec![0u8; 256 * 1024];
    for i in (0..img.len()).step_by(4096) {
        img[i] = 0xa5;
        img[i + 1] = (i / 4096) as u8;
    }
    let last = img.len() - 1;
    img[last] = 0x5a;
    let want = raynu_cli::tls::hex(&raynu_cli::tls::sha256(&img));

    let raw_path = s.file("src.raw", &img);
    let imported = c
        .run(&format!(
            "{tls} --json disk import {raw_path} --format raw --name c14raw"
        ))
        .ok()
        .json();
    assert_eq!(imported.str_of("sha256"), Some(want.as_str()));
    let off = imported.u64_of("off").unwrap();
    let zero_calls = s
        .seen()
        .iter()
        .filter(|r| r.path.contains("/zero/"))
        .count();
    // 64 MiB minus a sparse 256 KiB image is far more than 4 MiB of zeros.
    // Coalescing keeps the call count well below one POST per 48 KiB chunk.
    assert!(zero_calls > 0 && zero_calls < 64, "zero calls {zero_calls}");

    for (fmt, name) in [
        ("raw", "out.raw"),
        ("qcow2", "out.qcow2"),
        ("vmdk", "out.vmdk"),
    ] {
        let out = s.file(name, []);
        let exported = c
            .run(&format!(
                "{tls} --json disk export {off} --out {out} --format {fmt}"
            ))
            .ok()
            .json();
        // Export hashes the carved 64 MiB disk, which is zero-padded past the image.
        assert_eq!(exported.u64_of("bytes"), Some(64 * 1024 * 1024));
        let back = c
            .run(&format!(
                "{tls} --json disk import {out} --off {off} --format {fmt} --yes"
            ))
            .ok()
            .json();
        assert_eq!(back.u64_of("off"), Some(off));
        let raw_back = s.file(&format!("back-{fmt}.raw"), []);
        c.run(&format!(
            "{tls} disk export {off} --out {raw_back} --format raw"
        ))
        .ok();
        let got = std::fs::read(&raw_back).unwrap();
        assert_eq!(&got[..img.len()], img.as_slice(), "{fmt}");
        assert!(got[img.len()..].iter().all(|&b| b == 0), "{fmt} pad");
    }
}

#[test]
fn disk_import_off_requires_yes() {
    let cert = self_signed();
    let s = Server::tls(&cert);
    let pin = fingerprint(&cert);
    let c = s.cli();
    let tls = format!("--pin-sha256 {pin}");
    fw::disk_xfer::reset_host_for_test();
    fw::megaraid::store_discovered(&[vd(1, false)]);
    c.run(&format!("{tls} vd attach 1 --yes")).ok();
    fw::disk_store::restore_table(fw::disk_store::DiskTable::empty(
        fw::megaraid::PERC_IMAGE_BYTES,
    ));

    let img = vec![0x11u8; 64 * 1024];
    let raw_path = s.file("yes.raw", &img);
    let imported = c
        .run(&format!(
            "{tls} --json disk import {raw_path} --format raw --name c14yes"
        ))
        .ok()
        .json();
    let off = imported.u64_of("off").unwrap();
    let refused = c
        .run(&format!(
            "{tls} disk import {raw_path} --off {off} --format raw"
        ))
        .code(2);
    assert!(refused.err.contains("--yes"), "{}", refused.err);
    c.run(&format!(
        "{tls} disk import {raw_path} --off {off} --format raw --yes"
    ))
    .ok();
}

#[test]
fn e7_rbac_cli_roles_and_forbidden() {
    let s = Server::plain();
    add_operator();
    let admin = s.bare().env("RAYNU_PASSWORD", "correct-horse");
    admin
        .run(&format!("--host {} login --user admin", s.url))
        .ok();
    let me = admin.run("auth me").ok();
    assert!(
        me.out.contains("admin") && me.out.contains("admin"),
        "{}",
        me.out
    );

    admin
        .run("auth users add reader --role auditor")
        .ok();
    let argv_pass = admin
        .run("auth users add reader --role auditor --password correct-horse")
        .code(2);
    assert!(
        argv_pass.err.contains("--password-stdin") && !argv_pass.err.contains("correct-horse"),
        "{}",
        argv_pass.err
    );
    let listed = admin.run("auth users list").ok();
    assert!(
        listed.out.contains("admin") && listed.out.contains("reader"),
        "{}",
        listed.out
    );

    let reader = s.bare().env("RAYNU_PASSWORD", "correct-horse");
    reader
        .run(&format!(
            "--host {} --profile reader login --user reader",
            s.url
        ))
        .ok();
    reader.run("--profile reader host clock").ok();
    let denied = reader.run("--profile reader host poweroff --yes").code(5);
    assert!(
        denied.err.contains("Forbidden") || denied.err.contains("403"),
        "{}",
        denied.err
    );
    let users = reader.run("--profile reader auth users list").code(5);
    assert!(
        users.err.contains("Forbidden") || users.err.contains("403"),
        "{}",
        users.err
    );

    admin.run("auth users delete reader").ok();
    reader.run("--profile reader host clock").code(3);
}
