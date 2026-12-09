//! Freestanding TLS 1.2 client for Redfish (ADR-021 F3, ADR-005).
//!
//! Pillar: [D] [Z]
//! Proven Core: **outside**. rustls stays in the host test only.
//!
//! Cipher suites: `TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256` (`0xC02F`) and
//! `TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256` (`0xC02B`). Extended Master
//! Secret is used when the ServerHello carries it, and the standard master
//! secret when it does not.
//!
//! The `ServerKeyExchange` signature is checked against the leaf SPKI.
//! `0xC02F` requires RSA. `0xC02B` requires P-256. A SHA-256 pin is compared
//! before any ASN.1 parse. Without a pin the handshake is opportunistic
//! encryption only: it stops a passive reader and does not stop an active
//! attacker who presents a different certificate.

extern crate alloc;

use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes128Gcm, Key, Nonce};
use hmac::{Hmac, Mac};
use crate::mgmt::csprng;
use crate::mgmt::x509_spki::{self, Spki};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::PublicKey;
use p256::SecretKey;
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

const RX_N: usize = 20 * 1024;
const HS_N: usize = 16 * 1024;
const TX_N: usize = 8 * 1024;
const APP_N: usize = 20 * 1024;
const SCRATCH_N: usize = 18 * 1024;
const PLAIN_N: usize = 16 * 1024;

const ST_HS: u8 = 1;
const ST_WAIT: u8 = 2;
const ST_APP: u8 = 3;
const ST_FAIL: u8 = 4;

/// One outbound TLS 1.2 session. Keep it off the UEFI stack (about 70 KiB).
pub struct Tls12Client {
    state: u8,
    closed: bool,
    ems: bool,
    peer_crypt: bool,
    have_sh: bool,
    have_cert: bool,
    have_ske: bool,
    sent_flight: bool,
    pin_on: bool,
    pin: [u8; 32],
    leaf: [u8; 32],
    have_leaf: bool,
    suite: u16,
    ske_sig: u16,
    /// Test-only. Non-zero offers exactly one signature algorithm.
    #[cfg(test)]
    sig_only: u16,
    spki: Option<Spki>,
    client_random: [u8; 32],
    server_random: [u8; 32],
    my_point: [u8; 65],
    my_point_len: u8,
    ecdhe: Option<SecretKey>,
    premaster: [u8; 32],
    master: [u8; 48],
    client_key: [u8; 16],
    server_key: [u8; 16],
    client_iv: [u8; 4],
    server_iv: [u8; 4],
    write_seq: u64,
    read_seq: u64,
    hs: Sha256,
    rx: [u8; RX_N],
    rx_len: usize,
    hsbuf: [u8; HS_N],
    hs_len: usize,
    tx: [u8; TX_N],
    tx_rd: usize,
    tx_wr: usize,
    app: [u8; APP_N],
    app_len: usize,
    app_rd: usize,
    scratch: [u8; SCRATCH_N],
    plain: [u8; PLAIN_N],
}

impl Tls12Client {
    pub fn new() -> Self {
        let mut s = Self {
            state: ST_HS,
            closed: false,
            ems: false,
            peer_crypt: false,
            have_sh: false,
            have_cert: false,
            have_ske: false,
            sent_flight: false,
            pin_on: false,
            pin: [0; 32],
            leaf: [0; 32],
            have_leaf: false,
            suite: 0,
            ske_sig: 0,
            #[cfg(test)]
            sig_only: 0,
            spki: None,
            client_random: [0; 32],
            server_random: [0; 32],
            my_point: [0; 65],
            my_point_len: 0,
            ecdhe: None,
            premaster: [0; 32],
            master: [0; 48],
            client_key: [0; 16],
            server_key: [0; 16],
            client_iv: [0; 4],
            server_iv: [0; 4],
            write_seq: 0,
            read_seq: 0,
            hs: Sha256::new(),
            rx: [0; RX_N],
            rx_len: 0,
            hsbuf: [0; HS_N],
            hs_len: 0,
            tx: [0; TX_N],
            tx_rd: 0,
            tx_wr: 0,
            app: [0; APP_N],
            app_len: 0,
            app_rd: 0,
            scratch: [0; SCRATCH_N],
            plain: [0; PLAIN_N],
        };
        s.start();
        s
    }

    /// Non-zero pin must match the leaf. All zeros accepts a self-signed leaf.
    pub fn set_cert_pin(&mut self, pin: [u8; 32]) {
        self.pin_on = pin != [0; 32];
        self.pin = pin;
    }

    /// Rebuild ClientHello so the peer sees one signature algorithm.
    #[cfg(test)]
    pub fn testing_signature_alg(&mut self, alg: u16) {
        self.sig_only = alg;
        self.tx_rd = 0;
        self.tx_wr = 0;
        self.hs = Sha256::new();
        self.queue_client_hello();
    }

    pub fn ske_signature_alg(&self) -> u16 {
        self.ske_sig
    }

    pub fn is_ready(&self) -> bool {
        self.state == ST_APP && !self.closed
    }

    pub fn is_closed(&self) -> bool {
        self.closed || self.state == ST_FAIL
    }

    pub fn leaf_cert_sha256(&self) -> Option<[u8; 32]> {
        if self.have_leaf {
            Some(self.leaf)
        } else {
            None
        }
    }

    pub fn feed_tcp(&mut self, data: &[u8]) {
        if self.is_closed() {
            return;
        }
        if self.rx_len + data.len() > self.rx.len() {
            self.fail();
            return;
        }
        self.rx[self.rx_len..self.rx_len + data.len()].copy_from_slice(data);
        self.rx_len += data.len();
        self.pump();
    }

    pub fn drain_tcp(&mut self, out: &mut [u8]) -> usize {
        let n = (self.tx_wr - self.tx_rd).min(out.len());
        if n == 0 {
            return 0;
        }
        out[..n].copy_from_slice(&self.tx[self.tx_rd..self.tx_rd + n]);
        self.consume_tcp(n);
        n
    }

    /// Bytes waiting to be written. Does not remove them.
    pub fn peek_tcp(&self) -> &[u8] {
        &self.tx[self.tx_rd..self.tx_wr]
    }

    /// Drop `n` bytes previously returned by [`peek_tcp`].
    pub fn consume_tcp(&mut self, n: usize) {
        let avail = self.tx_wr.saturating_sub(self.tx_rd);
        self.tx_rd += n.min(avail);
        if self.tx_rd == self.tx_wr {
            self.tx_rd = 0;
            self.tx_wr = 0;
        }
    }

    /// Build the client in `slot` without a temporary on the stack.
    ///
    /// # Safety
    /// `slot` is unaliased and not currently a live `Tls12Client`. The
    /// previous bytes are not dropped.
    pub unsafe fn init_in(slot: *mut Self) {
        core::ptr::write_bytes(slot, 0, 1);
        // SAFETY: the slot was just zeroed. `ptr::write` does not drop the
        // destination, so the zeroed `Sha256` and `Option` are overwritten
        // before any read.
        core::ptr::write(core::ptr::addr_of_mut!((*slot).state), ST_HS);
        core::ptr::write(core::ptr::addr_of_mut!((*slot).hs), Sha256::new());
        core::ptr::write(core::ptr::addr_of_mut!((*slot).ecdhe), None);
        core::ptr::write(core::ptr::addr_of_mut!((*slot).spki), None);
        (*slot).start();
    }

    pub fn send_app(&mut self, plain: &[u8]) -> bool {
        if !self.is_ready() || plain.is_empty() || plain.len() > 4096 {
            return false;
        }
        self.seal(23, plain)
    }

    pub fn recv_app(&mut self, out: &mut [u8]) -> usize {
        let n = (self.app_len - self.app_rd).min(out.len());
        if n == 0 {
            return 0;
        }
        out[..n].copy_from_slice(&self.app[self.app_rd..self.app_rd + n]);
        self.app_rd += n;
        if self.app_rd == self.app_len {
            self.app_rd = 0;
            self.app_len = 0;
        }
        n
    }

    fn start(&mut self) {
        if !csprng::fill(&mut self.client_random) {
            self.fail();
            return;
        }
        let Some(secret) = csprng::random_p256_secret() else {
            self.fail();
            return;
        };
        let public = secret.public_key();
        let enc = public.to_encoded_point(false);
        let bytes = enc.as_bytes();
        if bytes.len() != 65 {
            self.fail();
            return;
        }
        self.my_point.copy_from_slice(bytes);
        self.my_point_len = 65;
        self.ecdhe = Some(secret);
        self.queue_client_hello();
    }

    fn queue_client_hello(&mut self) {
        let mut body = [0u8; 256];
        let mut n = 0usize;
        body[n..n + 2].copy_from_slice(&0x0303u16.to_be_bytes());
        n += 2;
        body[n..n + 32].copy_from_slice(&self.client_random);
        n += 32;
        body[n] = 0;
        n += 1;
        body[n..n + 2].copy_from_slice(&4u16.to_be_bytes());
        n += 2;
        body[n..n + 2].copy_from_slice(&0xC02Fu16.to_be_bytes());
        n += 2;
        body[n..n + 2].copy_from_slice(&0xC02Bu16.to_be_bytes());
        n += 2;
        body[n] = 1;
        n += 1;
        body[n] = 0;
        n += 1;
        let ext_at = n;
        n += 2;
        // supported_groups
        put_ext(&mut body, &mut n, 0x000A, &[0x00, 0x02, 0x00, 0x17]);
        // ec_point_formats
        put_ext(&mut body, &mut n, 0x000B, &[0x01, 0x00]);
        // signature_algorithms. A test can offer one algorithm.
        #[cfg(test)]
        if self.sig_only != 0 {
            let one = [
                0x00,
                0x02,
                (self.sig_only >> 8) as u8,
                self.sig_only as u8,
            ];
            put_ext(&mut body, &mut n, 0x000D, &one);
        } else {
            put_ext(
                &mut body,
                &mut n,
                0x000D,
                &[
                    0x00, 0x10, 0x04, 0x01, 0x05, 0x01, 0x06, 0x01, 0x08, 0x04, 0x08, 0x05, 0x08,
                    0x06, 0x04, 0x03, 0x05, 0x03,
                ],
            );
        }
        #[cfg(not(test))]
        put_ext(
            &mut body,
            &mut n,
            0x000D,
            &[
                0x00, 0x10, 0x04, 0x01, 0x05, 0x01, 0x06, 0x01, 0x08, 0x04, 0x08, 0x05, 0x08, 0x06,
                0x04, 0x03, 0x05, 0x03,
            ],
        );
        // extended_master_secret
        put_ext(&mut body, &mut n, 0x0017, &[]);
        let elen = (n - ext_at - 2) as u16;
        body[ext_at..ext_at + 2].copy_from_slice(&elen.to_be_bytes());
        let mut msg = [0u8; 320];
        msg[0] = 1;
        write_u24(&mut msg[1..4], n);
        msg[4..4 + n].copy_from_slice(&body[..n]);
        self.note(&msg[..4 + n]);
        if !self.push_record(22, &msg[..4 + n]) {
            self.fail();
        }
    }

    fn pump(&mut self) {
        while !self.is_closed() && self.rx_len >= 5 {
            let len = u16::from_be_bytes([self.rx[3], self.rx[4]]) as usize;
            if len == 0 || len > SCRATCH_N || 5 + len > self.rx.len() {
                self.fail();
                return;
            }
            if self.rx_len < 5 + len {
                return;
            }
            let typ = self.rx[0];
            self.scratch[..len].copy_from_slice(&self.rx[5..5 + len]);
            let drop_n = 5 + len;
            self.rx.copy_within(drop_n..self.rx_len, 0);
            self.rx_len -= drop_n;
            self.on_record(typ, len);
        }
    }

    fn on_record(&mut self, typ: u8, len: usize) {
        let body = {
            let mut tmp = [0u8; 64];
            let _ = tmp;
            // The body lives in `scratch` for this call.
            len
        };
        let _ = body;
        if self.peer_crypt {
            let n = match self.open(typ, len) {
                Some(n) => n,
                None => {
                    self.fail();
                    return;
                }
            };
            let plain_typ = typ;
            if plain_typ == 22 {
                self.push_hs_from_plain(n);
            } else if plain_typ == 23 {
                self.push_app(n);
            } else if plain_typ == 21 {
                self.closed = true;
            }
            return;
        }
        if typ == 22 {
            self.push_hs_from_scratch(len);
        } else if typ == 20 {
            if len != 1 || self.scratch[0] != 1 {
                self.fail();
                return;
            }
            self.peer_crypt = true;
            self.read_seq = 0;
        } else if typ == 21 {
            self.closed = true;
        } else {
            self.fail();
        }
    }

    fn push_hs_from_scratch(&mut self, len: usize) {
        if self.hs_len + len > self.hsbuf.len() {
            self.fail();
            return;
        }
        self.hsbuf[self.hs_len..self.hs_len + len].copy_from_slice(&self.scratch[..len]);
        self.hs_len += len;
        self.take_hs();
    }

    fn push_hs_from_plain(&mut self, len: usize) {
        if self.hs_len + len > self.hsbuf.len() {
            self.fail();
            return;
        }
        self.hsbuf[self.hs_len..self.hs_len + len].copy_from_slice(&self.plain[..len]);
        self.hs_len += len;
        self.take_hs();
    }

    fn push_app(&mut self, len: usize) {
        if self.app_rd > 0 {
            let keep = self.app_len - self.app_rd;
            self.app.copy_within(self.app_rd..self.app_len, 0);
            self.app_len = keep;
            self.app_rd = 0;
        }
        if self.app_len + len > self.app.len() {
            self.fail();
            return;
        }
        self.app[self.app_len..self.app_len + len].copy_from_slice(&self.plain[..len]);
        self.app_len += len;
    }

    fn take_hs(&mut self) {
        while !self.is_closed() && self.hs_len >= 4 {
            let blen = read_u24(&self.hsbuf[1..]);
            let total = 4 + blen;
            if blen > HS_N || total > self.hsbuf.len() {
                self.fail();
                return;
            }
            if self.hs_len < total {
                return;
            }
            let typ = self.hsbuf[0];
            let msg = self.hsbuf[..total].to_vec();
            if typ != 20 {
                self.note(&msg);
            }
            let mut body = [0u8; 4096];
            if blen > body.len() {
                // Leaf certs can exceed 4 KiB. Parse from hsbuf directly.
                self.dispatch_wide(typ, total);
            } else {
                body[..blen].copy_from_slice(&self.hsbuf[4..total]);
                self.dispatch(typ, &body[..blen]);
            }
            self.hsbuf.copy_within(total..self.hs_len, 0);
            self.hs_len -= total;
            if self.have_sh && self.have_cert && self.have_ske && typ == 14 && !self.sent_flight {
                if !self.send_flight() {
                    self.fail();
                    return;
                }
            }
        }
    }

    fn dispatch_wide(&mut self, typ: u8, total: usize) {
        if typ == 11 {
            let owned = self.hsbuf[4..total].to_vec();
            self.parse_cert(&owned);
        } else {
            self.fail();
        }
    }

    fn dispatch(&mut self, typ: u8, body: &[u8]) {
        match typ {
            2 => self.parse_sh(body),
            11 => self.parse_cert(body),
            12 => self.parse_ske(body),
            14 => {
                if body.is_empty() {
                    // ServerHelloDone has an empty body. The flight is sent
                    // by take_hs once this message is consumed.
                } else {
                    self.fail();
                }
            }
            20 => self.parse_finished(body),
            4 | 0 => {}
            _ => {
                if self.state != ST_APP {
                    self.fail();
                }
            }
        }
    }

    fn parse_sh(&mut self, body: &[u8]) {
        if body.len() < 38 || self.have_sh {
            self.fail();
            return;
        }
        if body[0] != 0x03 || body[1] != 0x03 {
            self.fail();
            return;
        }
        self.server_random.copy_from_slice(&body[2..34]);
        let sid = body[34] as usize;
        if sid > 32 || 35 + sid + 3 > body.len() {
            self.fail();
            return;
        }
        let mut i = 35 + sid;
        let cs = u16::from_be_bytes([body[i], body[i + 1]]);
        if cs != x509_spki::SUITE_ECDHE_RSA && cs != x509_spki::SUITE_ECDHE_ECDSA {
            self.fail();
            return;
        }
        if body[i + 2] != 0 {
            self.fail();
            return;
        }
        self.suite = cs;
        i += 3; // cipher + compression
        self.ems = false;
        if i + 2 <= body.len() {
            let elen = u16::from_be_bytes([body[i], body[i + 1]]) as usize;
            i += 2;
            if i + elen > body.len() {
                self.fail();
                return;
            }
            let mut e = i;
            let end = i + elen;
            while e + 4 <= end {
                let et = u16::from_be_bytes([body[e], body[e + 1]]);
                let ln = u16::from_be_bytes([body[e + 2], body[e + 3]]) as usize;
                if e + 4 + ln > end {
                    self.fail();
                    return;
                }
                if et == 0x0017 {
                    self.ems = true;
                }
                e += 4 + ln;
            }
        }
        self.have_sh = true;
    }

    fn parse_cert(&mut self, body: &[u8]) {
        if body.len() < 3 || self.have_cert {
            self.fail();
            return;
        }
        let list = read_u24(body);
        if 3 + list > body.len() || list < 3 {
            self.fail();
            return;
        }
        let clen = read_u24(&body[3..]);
        if 6 + clen > body.len() {
            self.fail();
            return;
        }
        let der = &body[6..6 + clen];
        let digest = sha256(der);
        if self.pin_on && digest != self.pin {
            self.fail();
            return;
        }
        self.leaf = digest;
        self.have_leaf = true;
        let Some(spki) = x509_spki::spki_from_cert(der) else {
            self.fail();
            return;
        };
        if !x509_spki::suite_matches(&spki, self.suite) {
            self.fail();
            return;
        }
        self.spki = Some(spki);
        self.have_cert = true;
    }

    fn parse_ske(&mut self, body: &[u8]) {
        if body.len() < 69 + 4 || self.have_ske {
            self.fail();
            return;
        }
        if body[0] != 3 || u16::from_be_bytes([body[1], body[2]]) != 0x0017 || body[3] != 65 {
            self.fail();
            return;
        }
        if body[4] != 0x04 {
            self.fail();
            return;
        }
        let sig_alg = u16::from_be_bytes([body[69], body[70]]);
        self.ske_sig = sig_alg;
        let sig_len = u16::from_be_bytes([body[71], body[72]]) as usize;
        if 73 + sig_len != body.len() {
            self.fail();
            return;
        }
        let Some(spki) = self.spki else {
            self.fail();
            return;
        };
        let mut msg = [0u8; 32 + 32 + 69];
        msg[..32].copy_from_slice(&self.client_random);
        msg[32..64].copy_from_slice(&self.server_random);
        msg[64..].copy_from_slice(&body[..69]);
        if !x509_spki::verify_ske(&spki, sig_alg, &msg, &body[73..73 + sig_len]) {
            self.fail();
            return;
        }
        let Some(secret) = self.ecdhe.take() else {
            self.fail();
            return;
        };
        let Ok(peer) = PublicKey::from_sec1_bytes(&body[4..4 + 65]) else {
            self.fail();
            return;
        };
        let shared = p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), peer.as_affine());
        let raw = shared.raw_secret_bytes();
        self.premaster.copy_from_slice(raw);
        self.have_ske = true;
    }

    fn parse_finished(&mut self, body: &[u8]) {
        if self.state != ST_WAIT || body.len() != 12 {
            self.fail();
            return;
        }
        let expect = self.finished_verify(b"server finished");
        if body != expect {
            self.fail();
            return;
        }
        let mut msg = [0u8; 16];
        msg[0] = 20;
        write_u24(&mut msg[1..4], 12);
        msg[4..16].copy_from_slice(body);
        self.note(&msg);
        self.state = ST_APP;
    }

    fn send_flight(&mut self) -> bool {
        self.sent_flight = true;
        let mut cke = [0u8; 80];
        cke[0] = 16;
        write_u24(&mut cke[1..4], 66);
        cke[4] = 65;
        cke[5..70].copy_from_slice(&self.my_point);
        self.note(&cke[..70]);
        if !self.derive() {
            return false;
        }
        let vd = self.finished_verify(b"client finished");
        let mut fin = [0u8; 16];
        fin[0] = 20;
        write_u24(&mut fin[1..4], 12);
        fin[4..16].copy_from_slice(&vd);
        self.note(&fin);
        if !self.push_record(22, &cke[..70]) {
            return false;
        }
        if !self.push_record(20, &[1]) {
            return false;
        }
        self.write_seq = 0;
        self.seal(22, &fin)
    }

    fn derive(&mut self) -> bool {
        if self.ems {
            let dig = self.hs.clone().finalize();
            if !prf(&self.premaster, b"extended master secret", &dig, &mut self.master) {
                return false;
            }
        } else {
            let mut seed = [0u8; 64];
            seed[..32].copy_from_slice(&self.client_random);
            seed[32..].copy_from_slice(&self.server_random);
            if !prf(&self.premaster, b"master secret", &seed, &mut self.master) {
                return false;
            }
        }
        let mut rnd = [0u8; 64];
        rnd[..32].copy_from_slice(&self.server_random);
        rnd[32..].copy_from_slice(&self.client_random);
        let mut block = [0u8; 40];
        if !prf(&self.master, b"key expansion", &rnd, &mut block) {
            return false;
        }
        self.client_key.copy_from_slice(&block[0..16]);
        self.server_key.copy_from_slice(&block[16..32]);
        self.client_iv.copy_from_slice(&block[32..36]);
        self.server_iv.copy_from_slice(&block[36..40]);
        self.state = ST_WAIT;
        true
    }

    fn finished_verify(&self, label: &[u8]) -> [u8; 12] {
        let dig = self.hs.clone().finalize();
        let mut out = [0u8; 12];
        let _ = prf(&self.master, label, &dig, &mut out);
        out
    }

    fn note(&mut self, msg: &[u8]) {
        self.hs.update(msg);
    }

    fn push_record(&mut self, typ: u8, body: &[u8]) -> bool {
        self.compact_tx();
        let n = 5 + body.len();
        if self.tx_wr + n > self.tx.len() {
            return false;
        }
        let i = self.tx_wr;
        self.tx[i] = typ;
        self.tx[i + 1] = 0x03;
        self.tx[i + 2] = 0x03;
        self.tx[i + 3..i + 5].copy_from_slice(&(body.len() as u16).to_be_bytes());
        self.tx[i + 5..i + n].copy_from_slice(body);
        self.tx_wr += n;
        true
    }

    fn compact_tx(&mut self) {
        if self.tx_rd == 0 {
            return;
        }
        let n = self.tx_wr - self.tx_rd;
        self.tx.copy_within(self.tx_rd..self.tx_wr, 0);
        self.tx_rd = 0;
        self.tx_wr = n;
    }

    fn seal(&mut self, typ: u8, plain: &[u8]) -> bool {
        if plain.len() > 4096 {
            return false;
        }
        let mut nonce = [0u8; 12];
        nonce[..4].copy_from_slice(&self.client_iv);
        nonce[4..].copy_from_slice(&self.write_seq.to_be_bytes());
        let mut aad = [0u8; 13];
        aad[..8].copy_from_slice(&self.write_seq.to_be_bytes());
        aad[8] = typ;
        aad[9] = 0x03;
        aad[10] = 0x03;
        aad[11..13].copy_from_slice(&(plain.len() as u16).to_be_bytes());
        let mut buf = [0u8; 4096];
        buf[..plain.len()].copy_from_slice(plain);
        let cipher = Aes128Gcm::new(Key::<Aes128Gcm>::from_slice(&self.client_key));
        let Ok(tag) = cipher.encrypt_in_place_detached(
            Nonce::from_slice(&nonce),
            &aad,
            &mut buf[..plain.len()],
        ) else {
            return false;
        };
        let mut rec = [0u8; 8 + 4096 + 16];
        let rec_len = 8 + plain.len() + 16;
        rec[..8].copy_from_slice(&self.write_seq.to_be_bytes());
        rec[8..8 + plain.len()].copy_from_slice(&buf[..plain.len()]);
        rec[8 + plain.len()..rec_len].copy_from_slice(&tag);
        self.write_seq = self.write_seq.wrapping_add(1);
        self.push_record(typ, &rec[..rec_len])
    }

    fn open(&mut self, typ: u8, len: usize) -> Option<usize> {
        let rec = &self.scratch[..len];
        if rec.len() < 8 + 16 {
            return None;
        }
        let explicit = &rec[..8];
        let tag = &rec[rec.len() - 16..];
        let ct = &rec[8..rec.len() - 16];
        if ct.len() > self.plain.len() {
            return None;
        }
        let mut nonce = [0u8; 12];
        nonce[..4].copy_from_slice(&self.server_iv);
        nonce[4..].copy_from_slice(explicit);
        let mut aad = [0u8; 13];
        aad[..8].copy_from_slice(&self.read_seq.to_be_bytes());
        aad[8] = typ;
        aad[9] = 0x03;
        aad[10] = 0x03;
        aad[11..13].copy_from_slice(&(ct.len() as u16).to_be_bytes());
        self.plain[..ct.len()].copy_from_slice(ct);
        let cipher = Aes128Gcm::new(Key::<Aes128Gcm>::from_slice(&self.server_key));
        let mut tag_arr = [0u8; 16];
        tag_arr.copy_from_slice(tag);
        cipher
            .decrypt_in_place_detached(
                Nonce::from_slice(&nonce),
                &aad,
                &mut self.plain[..ct.len()],
                (&tag_arr).into(),
            )
            .ok()?;
        self.read_seq = self.read_seq.wrapping_add(1);
        Some(ct.len())
    }

    fn fail(&mut self) {
        self.state = ST_FAIL;
        self.closed = true;
    }
}

fn put_ext(body: &mut [u8], n: &mut usize, typ: u16, data: &[u8]) {
    body[*n..*n + 2].copy_from_slice(&typ.to_be_bytes());
    *n += 2;
    body[*n..*n + 2].copy_from_slice(&(data.len() as u16).to_be_bytes());
    *n += 2;
    body[*n..*n + data.len()].copy_from_slice(data);
    *n += data.len();
}

fn write_u24(out: &mut [u8], n: usize) {
    out[0] = (n >> 16) as u8;
    out[1] = (n >> 8) as u8;
    out[2] = n as u8;
}

fn read_u24(b: &[u8]) -> usize {
    if b.len() < 3 {
        return usize::MAX;
    }
    ((b[0] as usize) << 16) | ((b[1] as usize) << 8) | (b[2] as usize)
}

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    let d = h.finalize();
    let mut o = [0u8; 32];
    o.copy_from_slice(&d);
    o
}

fn hmac_sha256(key: &[u8], data: &[u8], out: &mut [u8; 32]) -> bool {
    let Ok(mut m) = <HmacSha256 as Mac>::new_from_slice(key) else {
        return false;
    };
    m.update(data);
    out.copy_from_slice(&m.finalize().into_bytes());
    true
}

fn p_hash(secret: &[u8], seed: &[u8], out: &mut [u8]) -> bool {
    let mut a = [0u8; 32];
    if !hmac_sha256(secret, seed, &mut a) {
        return false;
    }
    let mut off = 0;
    while off < out.len() {
        let mut buf = [0u8; 32 + 128];
        if seed.len() > 128 {
            return false;
        }
        buf[..32].copy_from_slice(&a);
        buf[32..32 + seed.len()].copy_from_slice(seed);
        let mut chunk = [0u8; 32];
        if !hmac_sha256(secret, &buf[..32 + seed.len()], &mut chunk) {
            return false;
        }
        let n = (out.len() - off).min(32);
        out[off..off + n].copy_from_slice(&chunk[..n]);
        off += n;
        if off < out.len() {
            let prev = a;
            if !hmac_sha256(secret, &prev, &mut a) {
                return false;
            }
        }
    }
    true
}

fn prf(secret: &[u8], label: &[u8], seed: &[u8], out: &mut [u8]) -> bool {
    let mut cat = [0u8; 160];
    let n = label.len() + seed.len();
    if n > cat.len() {
        return false;
    }
    cat[..label.len()].copy_from_slice(label);
    cat[label.len()..n].copy_from_slice(seed);
    p_hash(secret, &cat[..n], out)
}

#[cfg(test)]
#[path = "tls12_client_test.rs"]
mod tls12_client_test;
