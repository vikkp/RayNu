//! Strict X.509 SPKI parser and TLS 1.2 `ServerKeyExchange` verify.
//!
//! Pillar: [D] [A]
//! Proven Core: **outside**. Every byte of a certificate or signature is hostile.
//! Indefinite lengths, non-minimal lengths, and trailing junk are rejected.
//! Nothing here panics on input.

extern crate alloc;

use p256::ecdsa::signature::hazmat::PrehashVerifier;
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature as EcdsaSig, VerifyingKey as EcdsaKey};
use rsa::pkcs1v15::{Signature as Pkcs1Sig, VerifyingKey as Pkcs1Key};
use rsa::pss::{Signature as PssSig, VerifyingKey as PssKey};
use rsa::sha2::digest::const_oid::AssociatedOid;
use rsa::sha2::digest::FixedOutputReset;
use rsa::signature::Verifier as RsaVerifier;
use rsa::{BigUint, RsaPublicKey};
use sha2::{Digest, Sha256, Sha384, Sha512};

pub const SUITE_ECDHE_ECDSA: u16 = 0xC02B;
pub const SUITE_ECDHE_RSA: u16 = 0xC02F;

const ALG_RSA_SHA256: u16 = 0x0401;
const ALG_RSA_SHA384: u16 = 0x0501;
const ALG_RSA_SHA512: u16 = 0x0601;
const ALG_ECDSA_SHA256: u16 = 0x0403;
const ALG_ECDSA_SHA384: u16 = 0x0503;
const ALG_PSS_SHA256: u16 = 0x0804;
const ALG_PSS_SHA384: u16 = 0x0805;
const ALG_PSS_SHA512: u16 = 0x0806;

const OID_RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01];
const OID_EC: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01];
const OID_P256: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spki {
    Rsa {
        n: [u8; 512],
        n_len: u16,
        e: [u8; 8],
        e_len: u8,
    },
    P256([u8; 65]),
}

impl Spki {
    pub const fn none_rsa() -> Self {
        Self::Rsa {
            n: [0; 512],
            n_len: 0,
            e: [0; 8],
            e_len: 0,
        }
    }
}

struct Cur<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Cur<'a> {
    fn rest(&self) -> &'a [u8] {
        &self.s[self.i..]
    }

    fn read_len(&mut self) -> Option<usize> {
        let b = *self.s.get(self.i)?;
        self.i += 1;
        if b == 0x80 {
            return None;
        }
        if b < 0x80 {
            return Some(b as usize);
        }
        let n = (b & 0x7f) as usize;
        if n == 0 || n > 3 || self.i + n > self.s.len() {
            return None;
        }
        if self.s[self.i] == 0 {
            return None;
        }
        let mut v = 0usize;
        for _ in 0..n {
            v = (v << 8) | self.s[self.i] as usize;
            self.i += 1;
        }
        if v < 0x80 {
            return None;
        }
        Some(v)
    }

    fn tlv(&mut self, tag: u8) -> Option<&'a [u8]> {
        if *self.s.get(self.i)? != tag {
            return None;
        }
        self.i += 1;
        let n = self.read_len()?;
        if self.i + n > self.s.len() {
            return None;
        }
        let out = &self.s[self.i..self.i + n];
        self.i += n;
        Some(out)
    }

    fn skip(&mut self, tag: u8) -> Option<()> {
        self.tlv(tag).map(|_| ())
    }
}

fn integer_mag(body: &[u8], out: &mut [u8]) -> Option<usize> {
    if body.is_empty() || body.len() > out.len() + 1 {
        return None;
    }
    let body = if body[0] & 0x80 != 0 {
        return None;
    } else if body.len() > 1 && body[0] == 0x00 {
        if body[1] & 0x80 == 0 {
            return None;
        }
        &body[1..]
    } else {
        body
    };
    if body.is_empty() || body.len() > out.len() {
        return None;
    }
    out[..body.len()].copy_from_slice(body);
    Some(body.len())
}

fn spki_from_seq(spki: &[u8]) -> Option<Spki> {
    let mut c = Cur { s: spki, i: 0 };
    let alg = c.tlv(0x30)?;
    let bits = c.tlv(0x03)?;
    if c.i != spki.len() || bits.is_empty() || bits[0] != 0 {
        return None;
    }
    let key = &bits[1..];
    let mut a = Cur { s: alg, i: 0 };
    let oid = a.tlv(0x06)?;
    if oid == OID_RSA {
        let null_body = a.tlv(0x05)?;
        if null_body != b"" || a.i != alg.len() {
            return None;
        }
        let mut k = Cur { s: key, i: 0 };
        let seq = k.tlv(0x30)?;
        if k.i != key.len() {
            return None;
        }
        let mut inner = Cur { s: seq, i: 0 };
        let n_body = inner.tlv(0x02)?;
        let e_body = inner.tlv(0x02)?;
        if inner.i != seq.len() {
            return None;
        }
        let mut n = [0u8; 512];
        let mut e = [0u8; 8];
        let n_len = integer_mag(n_body, &mut n)?;
        let e_len = integer_mag(e_body, &mut e)?;
        if n_len < 256 || e_len == 0 {
            return None;
        }
        Some(Spki::Rsa {
            n,
            n_len: n_len as u16,
            e,
            e_len: e_len as u8,
        })
    } else if oid == OID_EC {
        let curve = a.tlv(0x06)?;
        if curve != OID_P256 || a.i != alg.len() {
            return None;
        }
        if key.len() != 65 || key[0] != 0x04 {
            return None;
        }
        let mut point = [0u8; 65];
        point.copy_from_slice(key);
        Some(Spki::P256(point))
    } else {
        None
    }
}

/// Leaf `subjectPublicKeyInfo`. The certificate encoding must be one DER value.
pub fn spki_from_cert(der: &[u8]) -> Option<Spki> {
    let mut c = Cur { s: der, i: 0 };
    let cert = c.tlv(0x30)?;
    if c.i != der.len() {
        return None;
    }
    let mut top = Cur { s: cert, i: 0 };
    let tbs = top.tlv(0x30)?;
    if top.tlv(0x30).is_none() || top.tlv(0x03).is_none() || top.i != cert.len() {
        return None;
    }
    let mut t = Cur { s: tbs, i: 0 };
    if t.rest().first() == Some(&0xA0) {
        t.tlv(0xA0)?;
    }
    t.skip(0x02)?;
    t.skip(0x30)?;
    t.skip(0x30)?;
    t.skip(0x30)?;
    t.skip(0x30)?;
    let spki = t.tlv(0x30)?;
    spki_from_seq(spki)
}

pub fn suite_matches(spki: &Spki, suite: u16) -> bool {
    matches!(
        (spki, suite),
        (Spki::Rsa { .. }, SUITE_ECDHE_RSA) | (Spki::P256(_), SUITE_ECDHE_ECDSA)
    )
}

fn rsa_key(spki: &Spki) -> Option<RsaPublicKey> {
    let Spki::Rsa { n, n_len, e, e_len } = spki else {
        return None;
    };
    let n = BigUint::from_bytes_be(&n[..*n_len as usize]);
    let e = BigUint::from_bytes_be(&e[..*e_len as usize]);
    RsaPublicKey::new(n, e).ok()
}

/// Verify `ServerKeyExchange` over `client_random || server_random || params`.
pub fn verify_ske(spki: &Spki, alg: u16, msg: &[u8], sig: &[u8]) -> bool {
    match (spki, alg) {
        (Spki::Rsa { .. }, ALG_RSA_SHA256) => pkcs1::<Sha256>(spki, msg, sig),
        (Spki::Rsa { .. }, ALG_RSA_SHA384) => pkcs1::<Sha384>(spki, msg, sig),
        (Spki::Rsa { .. }, ALG_RSA_SHA512) => pkcs1::<Sha512>(spki, msg, sig),
        (Spki::Rsa { .. }, ALG_PSS_SHA256) => pss::<Sha256>(spki, msg, sig),
        (Spki::Rsa { .. }, ALG_PSS_SHA384) => pss::<Sha384>(spki, msg, sig),
        (Spki::Rsa { .. }, ALG_PSS_SHA512) => pss::<Sha512>(spki, msg, sig),
        (Spki::P256(point), ALG_ECDSA_SHA256) => ecdsa_sha256(point, msg, sig),
        (Spki::P256(point), ALG_ECDSA_SHA384) => ecdsa_sha384(point, msg, sig),
        _ => false,
    }
}

fn pkcs1<D: Digest + AssociatedOid>(spki: &Spki, msg: &[u8], sig: &[u8]) -> bool {
    let Some(key) = rsa_key(spki) else {
        return false;
    };
    let Ok(sig) = Pkcs1Sig::try_from(sig) else {
        return false;
    };
    RsaVerifier::verify(&Pkcs1Key::<D>::new(key), msg, &sig).is_ok()
}

fn pss<D: Digest + FixedOutputReset>(spki: &Spki, msg: &[u8], sig: &[u8]) -> bool {
    let Some(key) = rsa_key(spki) else {
        return false;
    };
    let Ok(sig) = PssSig::try_from(sig) else {
        return false;
    };
    RsaVerifier::verify(&PssKey::<D>::new(key), msg, &sig).is_ok()
}

fn ecdsa_sha256(point: &[u8; 65], msg: &[u8], sig: &[u8]) -> bool {
    let Ok(key) = EcdsaKey::from_sec1_bytes(point) else {
        return false;
    };
    let Ok(sig) = EcdsaSig::from_der(sig) else {
        return false;
    };
    key.verify(msg, &sig).is_ok()
}

fn ecdsa_sha384(point: &[u8; 65], msg: &[u8], sig: &[u8]) -> bool {
    let Ok(key) = EcdsaKey::from_sec1_bytes(point) else {
        return false;
    };
    let Ok(sig) = EcdsaSig::from_der(sig) else {
        return false;
    };
    let dig = Sha384::digest(msg);
    key.verify_prehash(&dig, &sig).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adversarial_der_is_rejected() {
        assert!(spki_from_cert(&[]).is_none());
        assert!(spki_from_cert(&[0x30, 0x80]).is_none());
        assert!(spki_from_cert(&[0x30, 0x03, 0x02, 0x01, 0x01, 0x00]).is_none());
        assert!(spki_from_cert(&[0x30, 0x82, 0x00, 0x01, 0x00]).is_none());
        let mut junk = [0x30u8, 0x03, 0x06, 0x01, 0x00];
        junk[2] = 0x06;
        assert!(spki_from_cert(&junk).is_none());
        assert!(spki_from_cert(&[0x30, 0x01, 0x00, 0xFF]).is_none());
    }

    #[test]
    fn suite_rejects_key_type_confusion() {
        let rsa = Spki::Rsa {
            n: [1; 512],
            n_len: 256,
            e: [1, 0, 1, 0, 0, 0, 0, 0],
            e_len: 3,
        };
        let p256 = Spki::P256([0x04; 65]);
        assert!(suite_matches(&rsa, SUITE_ECDHE_RSA));
        assert!(!suite_matches(&rsa, SUITE_ECDHE_ECDSA));
        assert!(suite_matches(&p256, SUITE_ECDHE_ECDSA));
        assert!(!suite_matches(&p256, SUITE_ECDHE_RSA));
        assert!(!verify_ske(&rsa, ALG_ECDSA_SHA256, b"m", &[0; 8]));
        assert!(!verify_ske(&p256, ALG_RSA_SHA256, b"m", &[0; 8]));
    }

    fn tlv(tag: u8, body: &[u8]) -> alloc::vec::Vec<u8> {
        let mut v = alloc::vec![tag];
        if body.len() < 0x80 {
            v.push(body.len() as u8);
        } else if body.len() < 0x100 {
            v.push(0x81);
            v.push(body.len() as u8);
        } else {
            v.push(0x82);
            v.push((body.len() >> 8) as u8);
            v.push(body.len() as u8);
        }
        v.extend_from_slice(body);
        v
    }

    fn rsa_spki(null_tlv: &[u8], n_len: usize) -> alloc::vec::Vec<u8> {
        let mut oid = alloc::vec![0x06, 0x09];
        oid.extend_from_slice(OID_RSA);
        oid.extend_from_slice(null_tlv);
        let alg = tlv(0x30, &oid);
        let mut mag = alloc::vec![0x41u8];
        mag.extend(core::iter::repeat(0x11).take(n_len - 1));
        let n = tlv(0x02, &mag);
        let e = tlv(0x02, &[0x01, 0x00, 0x01]);
        let mut inner = n;
        inner.extend_from_slice(&e);
        let key = tlv(0x30, &inner);
        let mut bits = alloc::vec![0x00];
        bits.extend_from_slice(&key);
        let bit_string = tlv(0x03, &bits);
        let mut body = alg;
        body.extend_from_slice(&bit_string);
        body
    }

    #[test]
    fn rsa_null_rejects_a_non_empty_body() {
        assert!(spki_from_seq(&rsa_spki(&[0x05, 0x00], 256)).is_some());
        assert!(spki_from_seq(&rsa_spki(&[0x05, 0x01, 0x00], 256)).is_none());
        assert!(spki_from_seq(&rsa_spki(&[0x05, 0x00], 128)).is_none());
    }

    #[test]
    fn ecdsa_sha384_signature_verifies_and_a_flipped_byte_does_not() {
        use p256::ecdsa::signature::hazmat::PrehashSigner;
        use p256::ecdsa::signature::SignatureEncoding;
        use p256::ecdsa::SigningKey;
        let sk = SigningKey::from_slice(&[9u8; 32]).expect("key");
        let point = sk.verifying_key().to_encoded_point(false);
        let mut raw = [0u8; 65];
        raw.copy_from_slice(point.as_bytes());
        let msg = b"client-random||server-random||params";
        let dig = Sha384::digest(msg);
        let sig: p256::ecdsa::Signature = sk.sign_prehash(&dig).expect("sign");
        let der = sig.to_der();
        assert!(verify_ske(
            &Spki::P256(raw),
            ALG_ECDSA_SHA384,
            msg,
            der.as_ref()
        ));
        let mut bad = der.as_ref().to_vec();
        bad[4] ^= 0x01;
        assert!(!verify_ske(&Spki::P256(raw), ALG_ECDSA_SHA384, msg, &bad));
    }

    #[test]
    fn real_cert_rejects_trailing_byte_and_bad_oid() {
        let pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("key");
        let params = rcgen::CertificateParams::new(vec!["idrac.local".into()]).expect("params");
        let cert = params.self_signed(&pair).expect("cert");
        let der = cert.der().as_ref();
        assert!(spki_from_cert(der).is_some());
        let mut trail = der.to_vec();
        trail.push(0x00);
        assert!(spki_from_cert(&trail).is_none());
        let mut bad_oid = der.to_vec();
        let oid = [0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01];
        let at = bad_oid
            .windows(oid.len())
            .position(|w| w == oid)
            .expect("ec oid");
        bad_oid[at + oid.len() - 1] ^= 0x01;
        assert!(spki_from_cert(&bad_oid).is_none());
    }
}
