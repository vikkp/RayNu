//! ADR-021 E10. RFC 6238 TOTP for the optional operator second factor.
//!
//! Pillar: [A]
//! Proven Core: **outside** (ADR-002)
//!
//! SHA-1 (RFC 3174), HMAC-SHA1 (RFC 2104), HOTP truncation (RFC 4226),
//! TOTP (RFC 6238) and Base32 (RFC 4648 §6). HMAC-SHA1 with six digits
//! and a 30 s step is the profile every authenticator app accepts.
//! SHA-1 here is only the HMAC inner function. Nothing allocates.

pub const SECRET_LEN: usize = 20;
pub const PERIOD: u64 = 30;
pub const DIGITS: usize = 6;
/// Base32 characters for [`SECRET_LEN`] bytes.
pub const B32_LEN: usize = 32;

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

struct Sha1 {
    h: [u32; 5],
    buf: [u8; 64],
    fill: usize,
    total: u64,
}

impl Sha1 {
    fn new() -> Self {
        Self {
            h: [
                0x6745_2301,
                0xEFCD_AB89,
                0x98BA_DCFE,
                0x1032_5476,
                0xC3D2_E1F0,
            ],
            buf: [0; 64],
            fill: 0,
            total: 0,
        }
    }

    fn update(&mut self, data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        for &b in data {
            self.buf[self.fill] = b;
            self.fill += 1;
            if self.fill == 64 {
                self.block();
                self.fill = 0;
            }
        }
    }

    /// RFC 3174 §6.1, method 1.
    fn block(&mut self) {
        let mut w = [0u32; 80];
        for (i, c) in self.buf.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        }
        for t in 16..80 {
            w[t] = (w[t - 3] ^ w[t - 8] ^ w[t - 14] ^ w[t - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = self.h;
        for (t, &wt) in w.iter().enumerate() {
            let (f, k) = match t {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let tmp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(wt)
                .wrapping_add(k);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = tmp;
        }
        for (h, v) in self.h.iter_mut().zip([a, b, c, d, e]) {
            *h = h.wrapping_add(v);
        }
    }

    fn finish(mut self) -> [u8; 20] {
        let bits = self.total.wrapping_mul(8);
        self.update(&[0x80]);
        while self.fill != 56 {
            self.update(&[0]);
        }
        self.update(&bits.to_be_bytes());
        let mut out = [0u8; 20];
        for (c, h) in out.chunks_exact_mut(4).zip(self.h) {
            c.copy_from_slice(&h.to_be_bytes());
        }
        // The block buffer and state derive from the HMAC key pads.
        crate::mgmt::csprng::volatile_zero(&mut self.buf);
        for h in self.h.iter_mut() {
            // SAFETY: `h` is a valid, exclusive reference into `self.h`.
            // KANI-TARGET: scrub of a local word; RFC vectors cover `finish`.
            unsafe { core::ptr::write_volatile(h, 0) };
        }
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        out
    }
}

pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut s = Sha1::new();
    s.update(data);
    s.finish()
}

/// RFC 2104. A key longer than one block is hashed first.
pub fn hmac_sha1(key: &[u8], msg: &[u8]) -> [u8; 20] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..20].copy_from_slice(&sha1(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut pad = k.map(|b| b ^ 0x36);
    let mut inner = Sha1::new();
    inner.update(&pad);
    inner.update(msg);
    pad = k.map(|b| b ^ 0x5c);
    let mut outer = Sha1::new();
    outer.update(&pad);
    outer.update(&inner.finish());
    crate::mgmt::csprng::volatile_zero(&mut k);
    crate::mgmt::csprng::volatile_zero(&mut pad);
    outer.finish()
}

/// RFC 4226 §5.3 dynamic truncation, 31 bits.
pub fn hotp_truncated(secret: &[u8], counter: u64) -> u32 {
    let mac = hmac_sha1(secret, &counter.to_be_bytes());
    let o = (mac[19] & 0x0f) as usize;
    u32::from_be_bytes([mac[o] & 0x7f, mac[o + 1], mac[o + 2], mac[o + 3]])
}

/// Six ASCII digits for one 30 s step.
pub fn code_for_step(secret: &[u8; SECRET_LEN], step: u64) -> [u8; DIGITS] {
    let mut v = hotp_truncated(secret, step) % 1_000_000;
    let mut out = [b'0'; DIGITS];
    for d in out.iter_mut().rev() {
        *d = b'0' + (v % 10) as u8;
        v /= 10;
    }
    out
}

/// The matched step when `code` is valid within one step either side of
/// `unix_secs` and that step is newer than `last_accepted_step`.
/// Every candidate is computed and compared, whatever the outcome.
pub fn verify_totp(
    secret: &[u8; SECRET_LEN],
    unix_secs: u64,
    code: &str,
    last_accepted_step: u64,
) -> Option<u64> {
    let got = code.as_bytes();
    if got.len() != DIGITS || !got.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let step = unix_secs / PERIOD;
    let mut matched = 0u64;
    let mut hit = 0u64;
    for cand in step.saturating_sub(1)..=step.saturating_add(1) {
        let want = code_for_step(secret, cand);
        let mut diff = 0u8;
        for i in 0..DIGITS {
            diff |= core::hint::black_box(want[i] ^ got[i]);
        }
        let ok = u64::from(diff == 0) & u64::from(cand > last_accepted_step);
        let mask = 0u64.wrapping_sub(ok);
        matched = (matched & !mask) | (cand & mask);
        hit |= ok;
    }
    (hit != 0).then_some(matched)
}

/// Uppercase Base32 without padding. `None` when `out` is too small.
pub fn base32_encode(data: &[u8], out: &mut [u8]) -> Option<usize> {
    let need = (data.len() * 8).div_ceil(5);
    if out.len() < need {
        return None;
    }
    let (mut acc, mut bits, mut n) = (0u32, 0u32, 0usize);
    for &b in data {
        acc = (acc << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out[n] = B32[((acc >> bits) & 31) as usize];
            n += 1;
        }
        acc &= (1 << bits) - 1;
    }
    if bits > 0 {
        out[n] = B32[((acc << (5 - bits)) & 31) as usize];
        n += 1;
    }
    Some(n)
}

/// Decode Base32. Padding is optional and lowercase is accepted.
pub fn base32_decode(text: &str, out: &mut [u8]) -> Option<usize> {
    let body = text.as_bytes();
    let end = body.iter().position(|&c| c == b'=').unwrap_or(body.len());
    if end < body.len()
        && (body.len() % 8 != 0 || body.len() - end > 6 || body[end..].iter().any(|&c| c != b'='))
    {
        return None;
    }
    if matches!(end % 8, 1 | 3 | 6) {
        return None;
    }
    let (mut acc, mut bits, mut n) = (0u32, 0u32, 0usize);
    for &c in &body[..end] {
        let v = match c.to_ascii_uppercase() {
            c @ b'A'..=b'Z' => c - b'A',
            c @ b'2'..=b'7' => c - b'2' + 26,
            _ => return None,
        };
        acc = (acc << 5) | u32::from(v);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            *out.get_mut(n)? = (acc >> bits) as u8;
            n += 1;
            acc &= (1 << bits) - 1;
        }
    }
    Some(n)
}

#[cfg(test)]
#[path = "totp_test.rs"]
mod totp_test;
