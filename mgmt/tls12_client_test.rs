//! rustls TLS 1.2 server ↔ freestanding client. Not an iron marker.

use super::Tls12Client;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::sync::Arc;

fn rsa_server() -> (ServerConnection, [u8; 32]) {
    let pkcs8 = PrivatePkcs8KeyDer::from(include_bytes!("../assets/tls/lab.key.der").to_vec());
    let pair = rcgen::KeyPair::from_pkcs8_der_and_sign_algo(&pkcs8, &rcgen::PKCS_RSA_SHA256)
        .expect("rsa key");
    let mut params = rcgen::CertificateParams::new(vec!["idrac.local".into()]).expect("params");
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "idrac");
    let cert = params.self_signed(&pair).expect("cert");
    let der = cert.der().to_vec();
    let mut leaf = [0u8; 32];
    leaf.copy_from_slice(&Sha256::digest(&der));
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pair.serialize_der()));
    let cfg = ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS12])
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(der)], key)
        .expect("server");
    let conn = ServerConnection::new(Arc::new(cfg)).expect("conn");
    (conn, leaf)
}

fn exchange(cli: &mut Tls12Client, srv: &mut ServerConnection) {
    let mut buf = [0u8; 8192];
    loop {
        let n = cli.drain_tcp(&mut buf);
        if n == 0 {
            break;
        }
        let mut rest = &buf[..n];
        srv.read_tls(&mut rest).expect("server read");
    }
    srv.process_new_packets().expect("server process");
    let mut out = Vec::new();
    while srv.wants_write() {
        srv.write_tls(&mut out).expect("server write");
    }
    let mut off = 0;
    while off < out.len() {
        let end = (off + 1024).min(out.len());
        cli.feed_tcp(&out[off..end]);
        off = end;
    }
}

#[test]
fn client_decrypts_chunked_redfish_from_rustls() {
    let (mut srv, leaf) = rsa_server();
    let mut cli = Tls12Client::new();
    for _ in 0..12 {
        exchange(&mut cli, &mut srv);
        if cli.is_ready() || cli.is_closed() {
            break;
        }
    }
    assert!(cli.is_ready(), "handshake closed={}", cli.is_closed());
    assert_eq!(cli.leaf_cert_sha256(), Some(leaf));

    let req = b"GET /redfish/v1/Chassis/System.Embedded.1/Thermal HTTP/1.1\r\nHost: idrac\r\nConnection: close\r\n\r\n";
    assert!(cli.send_app(req));
    exchange(&mut cli, &mut srv);
    let mut got = Vec::new();
    let mut tmp = [0u8; 2048];
    let n = srv.reader().read(&mut tmp).unwrap_or(0);
    got.extend_from_slice(&tmp[..n]);
    let text = String::from_utf8_lossy(&got);
    assert!(
        text.contains("/redfish/v1/Chassis/System.Embedded.1/Thermal"),
        "{text}"
    );

    let body = b"{\"ReadingCelsius\":41}";
    let mut resp = Vec::new();
    resp.extend_from_slice(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
    resp.extend_from_slice(format!("{:x}\r\n", body.len()).as_bytes());
    resp.extend_from_slice(body);
    resp.extend_from_slice(b"\r\n0\r\n\r\n");
    srv.writer().write_all(&resp).expect("write");
    exchange(&mut cli, &mut srv);
    let mut plain = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        let n = cli.recv_app(&mut chunk);
        if n == 0 {
            break;
        }
        plain.extend_from_slice(&chunk[..n]);
    }
    let plain = String::from_utf8_lossy(&plain);
    assert!(plain.contains("chunked"), "{plain}");
    assert!(plain.contains("{\"ReadingCelsius\":41}"), "{plain}");
    assert!(plain.contains("\r\n0\r\n\r\n"), "{plain}");
}

#[test]
fn client_receives_a_20kib_appdata_response() {
    let (mut srv, _) = rsa_server();
    let mut cli = Box::new(Tls12Client::new());
    for _ in 0..12 {
        exchange(&mut cli, &mut srv);
        if cli.is_ready() || cli.is_closed() {
            break;
        }
    }
    assert!(cli.is_ready(), "handshake");
    let mut payload = vec![0u8; 20 * 1024];
    for (i, b) in payload.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    srv.writer().write_all(&payload).expect("write");
    for _ in 0..8 {
        exchange(&mut cli, &mut srv);
    }
    let mut got = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = cli.recv_app(&mut chunk);
        if n == 0 {
            break;
        }
        got.extend_from_slice(&chunk[..n]);
    }
    assert_eq!(got.len(), payload.len());
    assert_eq!(got, payload);
}

fn ecdsa_server() -> (ServerConnection, [u8; 32]) {
    let pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("ecdsa");
    let mut params = rcgen::CertificateParams::new(vec!["idrac.local".into()]).expect("params");
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "idrac");
    let cert = params.self_signed(&pair).expect("cert");
    let der = cert.der().to_vec();
    let mut leaf = [0u8; 32];
    leaf.copy_from_slice(&Sha256::digest(&der));
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pair.serialize_der()));
    let cfg = ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS12])
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(der)], key)
        .expect("server");
    let conn = ServerConnection::new(Arc::new(cfg)).expect("conn");
    (conn, leaf)
}

fn flip_ske_signature(flight: &mut [u8]) -> bool {
    let mut i = 0;
    while i + 5 <= flight.len() {
        if flight[i] != 22 {
            return false;
        }
        let len = u16::from_be_bytes([flight[i + 3], flight[i + 4]]) as usize;
        let end = i + 5 + len;
        if end > flight.len() {
            return false;
        }
        let mut j = i + 5;
        while j + 4 <= end {
            let typ = flight[j];
            let mlen = ((flight[j + 1] as usize) << 16)
                | ((flight[j + 2] as usize) << 8)
                | flight[j + 3] as usize;
            if j + 4 + mlen > end {
                return false;
            }
            if typ == 12 && mlen > 80 {
                flight[j + 4 + 76] ^= 0xff;
                return true;
            }
            j += 4 + mlen;
        }
        i = end;
    }
    false
}

fn server_flight(cli: &mut Tls12Client, srv: &mut ServerConnection) -> Vec<u8> {
    let mut buf = [0u8; 8192];
    let n = cli.drain_tcp(&mut buf);
    let mut rest = &buf[..n];
    srv.read_tls(&mut rest).expect("read");
    srv.process_new_packets().expect("process");
    let mut out = Vec::new();
    while srv.wants_write() {
        srv.write_tls(&mut out).expect("write");
    }
    out
}

fn completes_with_sig(alg: u16, ecdsa: bool) {
    let (mut srv, leaf) = if ecdsa { ecdsa_server() } else { rsa_server() };
    let mut cli = Tls12Client::new();
    cli.set_cert_pin(leaf);
    cli.testing_signature_alg(alg);
    let flight = cli.peek_tcp().to_vec();
    cli.consume_tcp(flight.len());
    let mut rest = flight.as_slice();
    srv.read_tls(&mut rest).expect("read");
    srv.process_new_packets()
        .unwrap_or_else(|e| panic!("alg {alg:#x} len {} err {e:?}", flight.len()));
    for _ in 0..12 {
        exchange(&mut cli, &mut srv);
        if cli.is_ready() || cli.is_closed() {
            break;
        }
    }
    assert!(cli.is_ready(), "alg {alg:#06x} closed={}", cli.is_closed());
    assert_eq!(cli.ske_signature_alg(), alg);
}

#[test]
fn rsa_pkcs1_and_pss_and_ecdsa_ske_signatures_verify() {
    for alg in [0x0401u16, 0x0501, 0x0601, 0x0804, 0x0805, 0x0806] {
        completes_with_sig(alg, false);
    }
    completes_with_sig(0x0403, true);
}

#[test]
fn ecdsa_p256_server_completes() {
    let (mut srv, leaf) = ecdsa_server();
    let mut cli = Tls12Client::new();
    cli.set_cert_pin(leaf);
    for _ in 0..12 {
        exchange(&mut cli, &mut srv);
        if cli.is_ready() || cli.is_closed() {
            break;
        }
    }
    assert!(cli.is_ready(), "ecdsa closed={}", cli.is_closed());
    assert_eq!(cli.leaf_cert_sha256(), Some(leaf));
}

#[test]
fn forged_ske_signature_fails_against_the_pinned_leaf() {
    let (mut srv, leaf) = rsa_server();
    let mut cli = Tls12Client::new();
    cli.set_cert_pin(leaf);
    let mut flight = server_flight(&mut cli, &mut srv);
    assert!(flip_ske_signature(&mut flight), "ske signature");
    cli.feed_tcp(&flight);
    assert!(!cli.is_ready());
    assert!(cli.is_closed());
}

#[test]
fn rsa_certificate_on_ecdsa_suite_fails() {
    let (mut srv, leaf) = rsa_server();
    let mut cli = Tls12Client::new();
    cli.set_cert_pin(leaf);
    let mut flight = server_flight(&mut cli, &mut srv);
    let mut flipped = false;
    for i in 0..flight.len().saturating_sub(1) {
        if flight[i] == 0xC0 && flight[i + 1] == 0x2F {
            flight[i + 1] = 0x2B;
            flipped = true;
            break;
        }
    }
    assert!(flipped, "server hello cipher suite");
    cli.feed_tcp(&flight);
    assert!(!cli.is_ready());
    assert!(cli.is_closed());
}

#[test]
fn ecdsa_certificate_on_rsa_suite_fails() {
    let (mut srv, leaf) = ecdsa_server();
    let mut cli = Tls12Client::new();
    cli.set_cert_pin(leaf);
    cli.testing_signature_alg(0x0403);
    let mut flight = server_flight(&mut cli, &mut srv);
    let mut flipped = false;
    for i in 0..flight.len().saturating_sub(1) {
        if flight[i] == 0xC0 && flight[i + 1] == 0x2B {
            flight[i + 1] = 0x2F;
            flipped = true;
            break;
        }
    }
    assert!(flipped, "server hello cipher suite");
    cli.feed_tcp(&flight);
    assert!(!cli.is_ready());
    assert!(cli.is_closed());
}

fn server_hello(version: [u8; 2], sid: usize, compression: u8) -> Vec<u8> {
    let mut body = vec![version[0], version[1]];
    body.extend(std::iter::repeat(0u8).take(32));
    body.push(sid as u8);
    body.extend(std::iter::repeat(0u8).take(sid));
    body.extend([0xC0, 0x2F, compression]);
    body
}

#[test]
fn server_hello_rejects_downgrade_long_session_and_bad_compression() {
    let mut cli = Tls12Client::new();
    cli.parse_sh(&server_hello([0x03, 0x01], 0, 0));
    assert!(cli.is_closed());
    let mut cli = Tls12Client::new();
    cli.parse_sh(&server_hello([0x03, 0x03], 33, 0));
    assert!(cli.is_closed());
    let mut cli = Tls12Client::new();
    cli.parse_sh(&server_hello([0x03, 0x03], 0, 1));
    assert!(cli.is_closed());
    let mut cli = Tls12Client::new();
    cli.parse_sh(&server_hello([0x03, 0x03], 0, 0));
    assert!(!cli.is_closed());
    assert_eq!(cli.suite, 0xC02F);
}

fn client_from_init_in() -> Box<Tls12Client> {
    let mut slot = Box::<Tls12Client>::new_uninit();
    // SAFETY: the allocation is unaliased and not yet a live client.
    unsafe {
        Tls12Client::init_in(slot.as_mut_ptr());
        slot.assume_init()
    }
}

fn flip_ske_point(flight: &mut [u8]) -> bool {
    let mut i = 0;
    while i + 5 <= flight.len() {
        if flight[i] != 22 {
            return false;
        }
        let len = u16::from_be_bytes([flight[i + 3], flight[i + 4]]) as usize;
        let end = i + 5 + len;
        if end > flight.len() {
            return false;
        }
        let mut j = i + 5;
        while j + 4 <= end {
            let typ = flight[j];
            let mlen = ((flight[j + 1] as usize) << 16)
                | ((flight[j + 2] as usize) << 8)
                | flight[j + 3] as usize;
            if j + 4 + mlen > end {
                return false;
            }
            if typ == 12 && mlen > 69 {
                flight[j + 4 + 8] ^= 0xff;
                return true;
            }
            j += 4 + mlen;
        }
        i = end;
    }
    false
}

#[test]
fn init_in_pinned_handshake_passes_and_tampered_ske_fails() {
    let (mut srv, leaf) = rsa_server();
    let mut cli = client_from_init_in();
    cli.set_cert_pin(leaf);
    for _ in 0..12 {
        exchange(&mut cli, &mut srv);
        if cli.is_ready() || cli.is_closed() {
            break;
        }
    }
    assert!(cli.is_ready(), "init_in closed={}", cli.is_closed());
    assert_eq!(cli.leaf_cert_sha256(), Some(leaf));

    let (mut srv, leaf) = rsa_server();
    let mut cli = client_from_init_in();
    cli.set_cert_pin(leaf);
    let mut flight = server_flight(&mut cli, &mut srv);
    assert!(flip_ske_signature(&mut flight), "tampered signature");
    cli.feed_tcp(&flight);
    assert!(!cli.is_ready());
    assert!(cli.is_closed());
}

#[test]
fn pinned_leaf_rejects_a_substituted_ephemeral_point() {
    let (mut srv, leaf) = rsa_server();
    let mut cli = Tls12Client::new();
    cli.set_cert_pin(leaf);
    let mut flight = server_flight(&mut cli, &mut srv);
    assert!(flip_ske_point(&mut flight), "ephemeral point");
    cli.feed_tcp(&flight);
    assert!(!cli.is_ready());
    assert!(cli.is_closed());
}
