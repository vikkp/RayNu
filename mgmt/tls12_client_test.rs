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
