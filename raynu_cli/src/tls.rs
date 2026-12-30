//! TLS client configuration. Verification fails closed.

use crate::error::{Error, Result};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, WebPkiSupportedAlgorithms};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use sha2::{Digest, Sha256};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

pub fn hex(bytes: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(H[(b >> 4) as usize] as char);
        s.push(H[(b & 15) as usize] as char);
    }
    s
}

/// 64 hex digits, optionally grouped as colon-separated byte pairs.
pub fn parse_pin(s: &str) -> Result<[u8; 32]> {
    let bad = || {
        Error::usage("invalid SHA-256 pin: expected 64 hex digits (colons between bytes allowed)")
    };
    let digits: Vec<u8> = if s.contains(':') {
        let parts: Vec<&str> = s.split(':').collect();
        if parts.len() != 32 || parts.iter().any(|p| p.len() != 2) {
            return Err(bad());
        }
        parts.concat().into_bytes()
    } else {
        s.as_bytes().to_vec()
    };
    if digits.len() != 64 || !digits.iter().all(u8::is_ascii_hexdigit) {
        return Err(bad());
    }
    let nib = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
    let mut out = [0u8; 32];
    for (i, pair) in digits.chunks(2).enumerate() {
        out[i] = (nib(pair[0]) << 4) | nib(pair[1]);
    }
    Ok(out)
}

pub fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut d = 0u8;
    for i in 0..32 {
        d |= std::hint::black_box(a[i] ^ b[i]);
    }
    std::hint::black_box(d) == 0
}

/// Load one or more certificates from PEM, or a single DER certificate.
pub fn load_certs(path: &str) -> Result<Vec<CertificateDer<'static>>> {
    let bytes = std::fs::read(path).map_err(|e| Error::io(format!("cannot read {path}"), e))?;
    parse_certs(&bytes).map_err(|e| Error::general(format!("{path}: {}", e.msg)))
}

pub fn parse_certs(bytes: &[u8]) -> Result<Vec<CertificateDer<'static>>> {
    let certs = if bytes.first() == Some(&0x30) {
        vec![CertificateDer::from(bytes.to_vec())]
    } else {
        CertificateDer::pem_slice_iter(bytes)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| Error::general(format!("invalid PEM: {e}")))?
    };
    if certs.is_empty() {
        return Err(Error::general("no PEM or DER certificate found"));
    }
    let mut probe = RootCertStore::empty();
    for c in &certs {
        probe
            .add(c.clone())
            .map_err(|e| Error::general(format!("invalid certificate: {e}")))?;
    }
    Ok(certs)
}

const SYSTEM_BUNDLES: &[&str] = &[
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
    "/etc/ssl/ca-bundle.pem",
    "/etc/ssl/cert.pem",
];

fn system_roots() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    for path in SYSTEM_BUNDLES {
        if let Ok(bytes) = std::fs::read(path) {
            roots.add_parsable_certificates(CertificateDer::pem_slice_iter(&bytes).flatten());
            if !roots.is_empty() {
                break;
            }
        }
    }
    roots
}

#[derive(Debug, Clone)]
pub enum Trust {
    /// Publicly trusted roots from the operating system bundle.
    System,
    /// `--cacert` and/or `--pin-sha256`. When both are set, both must hold.
    Custom {
        ca: Option<Vec<CertificateDer<'static>>>,
        pin: Option<[u8; 32]>,
    },
    Insecure,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Versions {
    #[default]
    Any,
    Tls12Only,
    Tls13Only,
}

/// Fingerprint of the leaf the server presented, for error messages.
pub type SeenLeaf = Arc<Mutex<Option<[u8; 32]>>>;

#[derive(Debug)]
enum Mode {
    Verify {
        chain: Option<Arc<WebPkiServerVerifier>>,
        explicit: Vec<CertificateDer<'static>>,
        pin: Option<[u8; 32]>,
    },
    Insecure,
}

#[derive(Debug)]
struct Verifier {
    mode: Mode,
    algs: WebPkiSupportedAlgorithms,
    seen: SeenLeaf,
}

const PIN_MISMATCH: &str = "certificate pin mismatch";

impl Verifier {
    #[allow(clippy::too_many_arguments)]
    fn check_chain(
        chain: &WebPkiServerVerifier,
        explicit: &[CertificateDer<'static>],
        leaf: &CertificateDer<'_>,
        inter: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> std::result::Result<(), rustls::Error> {
        match chain.verify_server_cert(leaf, inter, name, ocsp, now) {
            Ok(_) => Ok(()),
            // `openssl req -x509` marks self-signed host certificates CA:TRUE,
            // which webpki refuses after it has checked the validity dates.
            // Accept that exact certificate when the operator supplied it.
            Err(rustls::Error::InvalidCertificate(CertificateError::Other(o)))
                if o.to_string() == "CaUsedAsEndEntity"
                    && explicit.iter().any(|c| c.as_ref() == leaf.as_ref()) =>
            {
                let parsed = rustls::server::ParsedCertificate::try_from(leaf)?;
                rustls::client::verify_server_name(&parsed, name)
            }
            Err(e) => Err(e),
        }
    }
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        inter: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let fp = sha256(leaf.as_ref());
        if let Ok(mut seen) = self.seen.lock() {
            *seen = Some(fp);
        }
        if let Mode::Verify {
            chain,
            explicit,
            pin,
        } = &self.mode
        {
            if let Some(pin) = pin {
                if !ct_eq(pin, &fp) {
                    return Err(rustls::Error::General(PIN_MISMATCH.into()));
                }
            }
            match chain {
                Some(chain) => Self::check_chain(chain, explicit, leaf, inter, name, ocsp, now)?,
                None if pin.is_none() => {
                    return Err(rustls::Error::InvalidCertificate(
                        CertificateError::UnknownIssuer,
                    ))
                }
                None => {}
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    // Every mode proves possession of the private key.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

pub struct TlsSetup {
    pub config: Arc<ClientConfig>,
    pub seen: SeenLeaf,
    system: bool,
}

pub fn setup(trust: &Trust, versions: Versions) -> Result<TlsSetup> {
    let mut provider = rustls::crypto::ring::default_provider();
    // The firmware only speaks secp256r1; offering it first saves a retry.
    provider
        .kx_groups
        .sort_by_key(|g| g.name() != rustls::NamedGroup::secp256r1);
    let provider = Arc::new(provider);

    let chain_for = |roots: RootCertStore| -> Result<Option<Arc<WebPkiServerVerifier>>> {
        if roots.is_empty() {
            return Ok(None);
        }
        WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()
            .map(Some)
            .map_err(|e| Error::general(format!("cannot build certificate verifier: {e}")))
    };
    let mode = match trust {
        Trust::System => Mode::Verify {
            chain: chain_for(system_roots())?,
            explicit: Vec::new(),
            pin: None,
        },
        Trust::Custom { ca, pin } => {
            let explicit = ca.clone().unwrap_or_default();
            let mut roots = RootCertStore::empty();
            for c in &explicit {
                roots
                    .add(c.clone())
                    .map_err(|e| Error::general(format!("invalid certificate: {e}")))?;
            }
            Mode::Verify {
                chain: chain_for(roots)?,
                explicit,
                pin: *pin,
            }
        }
        Trust::Insecure => Mode::Insecure,
    };
    let seen: SeenLeaf = Arc::default();
    let verifier = Verifier {
        mode,
        algs: provider.signature_verification_algorithms,
        seen: seen.clone(),
    };
    let list: &[&'static rustls::SupportedProtocolVersion] = match versions {
        Versions::Any => &[&rustls::version::TLS13, &rustls::version::TLS12],
        Versions::Tls12Only => &[&rustls::version::TLS12],
        Versions::Tls13Only => &[&rustls::version::TLS13],
    };
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(list)
        .map_err(|e| Error::tls(format!("TLS setup failed: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    // The firmware issues no tickets; keep every handshake identical.
    config.resumption = rustls::client::Resumption::disabled();
    Ok(TlsSetup {
        config: Arc::new(config),
        seen,
        system: matches!(trust, Trust::System),
    })
}

pub fn server_name(host: &str) -> Result<ServerName<'static>> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(ServerName::IpAddress(ip.into()));
    }
    let dns = rustls_pki_types::DnsName::try_from(host.to_string())
        .map_err(|_| Error::usage(format!("invalid host name '{host}'")))?;
    Ok(ServerName::DnsName(dns))
}

impl TlsSetup {
    pub fn explain(&self, host: &str, e: &rustls::Error) -> Error {
        let fp = self
            .seen
            .lock()
            .ok()
            .and_then(|s| *s)
            .map(|f| hex(&f))
            .unwrap_or_else(|| "<sha256>".into());
        match e {
            rustls::Error::General(m) if m == PIN_MISMATCH => Error::tls(format!(
                "TLS certificate from {host} does not match --pin-sha256\n  server presented SHA-256 {fp}"
            )),
            rustls::Error::InvalidCertificate(c) if self.system => Error::tls(format!(
                "TLS certificate from {host} is not trusted ({c:?})\n  \
                 trust it with --cacert <path to CA or host certificate>\n  \
                 or pin it with --pin-sha256 {fp}\n  \
                 (compare that fingerprint with the one you expect before pinning)"
            )),
            rustls::Error::InvalidCertificate(c) => {
                let hint = match c {
                    CertificateError::NotValidForName
                    | CertificateError::NotValidForNameContext { .. } => {
                        format!("the certificate does not cover '{host}'; connect by a name it covers, or use --pin-sha256 {fp}")
                    }
                    CertificateError::BadSignature => "the server failed to prove it holds the certificate's private key".into(),
                    _ => format!("check --cacert, or use --pin-sha256 {fp}"),
                };
                Error::tls(format!("TLS certificate from {host} rejected ({c:?})\n  {hint}"))
            }
            other => Error::tls(format!("TLS handshake with {host} failed: {other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_parsing() {
        let plain = "0123456789abcdef".repeat(4);
        let pin = parse_pin(&plain).unwrap();
        assert_eq!(hex(&pin), plain);
        let colons = plain
            .as_bytes()
            .chunks(2)
            .map(|c| std::str::from_utf8(c).unwrap().to_uppercase())
            .collect::<Vec<_>>()
            .join(":");
        assert_eq!(parse_pin(&colons).unwrap(), pin);
        for bad in [
            String::new(),
            "ab".repeat(31),
            "ab".repeat(33),
            "zz".repeat(32),
            format!("+{}", "a".repeat(63)),
            format!("{}:", colons),
            format!("0123:{}", &colons[6..]),
            "é".repeat(32),
        ] {
            assert_eq!(parse_pin(&bad).unwrap_err().exit_code(), 2, "{bad}");
        }
    }

    #[test]
    fn constant_time_compare() {
        let a = sha256(b"a");
        assert!(ct_eq(&a, &a));
        assert!(!ct_eq(&a, &sha256(b"b")));
    }

    #[test]
    fn server_names() {
        assert!(matches!(
            server_name("10.0.0.1").unwrap(),
            ServerName::IpAddress(_)
        ));
        assert!(matches!(
            server_name("::1").unwrap(),
            ServerName::IpAddress(_)
        ));
        assert!(matches!(
            server_name("raynu.lab").unwrap(),
            ServerName::DnsName(_)
        ));
        assert!(server_name("bad host").is_err());
    }

    #[test]
    fn cert_loading() {
        let der = include_bytes!("../../assets/tls/lab-ca.crt.der");
        let pem = include_bytes!("../../assets/tls/lab-ca.crt.pem");
        assert_eq!(parse_certs(der).unwrap(), parse_certs(pem).unwrap());
        assert!(parse_certs(b"hello").is_err());
        assert!(parse_certs(&[0x30, 0x01, 0x00]).is_err());
    }
}
