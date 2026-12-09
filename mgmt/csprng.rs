//! SP 800-90A HMAC_DRBG (HMAC-SHA256) for host crypto.
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside**. One spinlock. No `static mut`. The lock is not
//! the B21 monitor lock.
//!
//! Consumers: TLS 1.2 and 1.3 server random and ECDHE, TLS 1.3
//! `CertificateVerify`, the TLS 1.2 Redfish client, and operator salt and
//! session tokens. Timeout loops that read the TSC are not consumers.
//! `guest_nic::mint_mac` is a stable function of the spare offset, not a
//! secret, and does not read the TSC.
//!
//! Bare metal with no `EFI_RNG_PROTOCOL` sample and no `RDSEED`/`RDRAND`
//! refuses to generate. The deterministic fallback runs only when the
//! hypervisor vendor leaf is `TCGTCGTCGTCG`. Nested KVM is not that vendor,
//! so its `RDRAND` is used. Seed bytes are never printed.

extern crate alloc;

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};
use hmac::{Hmac, Mac};
use p256::elliptic_curve::rand_core::{CryptoRng, RngCore};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

const OUT: usize = 32;
const RESEED_GENERATES: u32 = 1024;
const RESEED_BYTES: u32 = 64 * 1024;
const TCG_VENDOR: &[u8; 12] = b"TCGTCGTCGTCG";
const TCG_LABEL: &[u8] = b"RAYNU-TCG-FALLBACK-NOT-HARDWARE";

struct Drbg {
    k: [u8; OUT],
    v: [u8; OUT],
    ready: bool,
    generates: u32,
    bytes_since: u32,
    efi_rng: bool,
    rdseed: bool,
    rdrand: bool,
    tcg_fallback: bool,
    logged: bool,
    efi_pending: [u8; 64],
    efi_len: u8,
    /// Counts TCG fallback reseeds so the stream does not repeat.
    tcg_reseeds: u64,
}

impl Drbg {
    const fn empty() -> Self {
        Self {
            k: [0; OUT],
            v: [0; OUT],
            ready: false,
            generates: 0,
            bytes_since: 0,
            efi_rng: false,
            rdseed: false,
            rdrand: false,
            tcg_fallback: false,
            logged: false,
            efi_pending: [0; 64],
            efi_len: 0,
            tcg_reseeds: 0,
        }
    }
}

struct Cell(UnsafeCell<Drbg>);
// SAFETY: every access takes `LOCK` first. The cell is not aliased unlocked.
unsafe impl Sync for Cell {}

static LOCK: AtomicBool = AtomicBool::new(false);
static DRBG: Cell = Cell(UnsafeCell::new(Drbg::empty()));

fn with_drbg<R>(f: impl FnOnce(&mut Drbg) -> R) -> R {
    while LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: lock held. KANI-TARGET: HMAC_DRBG lock (outside Proven Core).
    let out = unsafe { f(&mut *DRBG.0.get()) };
    LOCK.store(false, Ordering::Release);
    out
}

fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; OUT] {
    let mut mac = HmacSha256::new_from_slice(key).expect("hmac-sha256 key");
    for p in parts {
        mac.update(p);
    }
    let tag = mac.finalize().into_bytes();
    let mut out = [0u8; OUT];
    out.copy_from_slice(&tag);
    out
}

/// `provided == None` is the SP 800-90A Null additional input (0x00 step only).
fn update(k: &mut [u8; OUT], v: &mut [u8; OUT], provided: Option<&[u8]>) {
    let mut parts_a: [&[u8]; 3] = [v, b"\x00", b""];
    let n = if let Some(p) = provided {
        parts_a[2] = p;
        3
    } else {
        2
    };
    *k = hmac(k, &parts_a[..n]);
    *v = hmac(k, &[v]);
    if let Some(p) = provided {
        *k = hmac(k, &[v, b"\x01", p]);
        *v = hmac(k, &[v]);
    }
}

fn instantiate(drbg: &mut Drbg, entropy: &[u8], nonce: &[u8], personalization: &[u8]) {
    drbg.k = [0; OUT];
    drbg.v = [0x01; OUT];
    let mut seed = [0u8; 128];
    let mut n = 0usize;
    for src in [entropy, nonce, personalization] {
        let take = src.len().min(seed.len() - n);
        seed[n..n + take].copy_from_slice(&src[..take]);
        n += take;
        if n == seed.len() {
            break;
        }
    }
    update(&mut drbg.k, &mut drbg.v, Some(&seed[..n]));
    volatile_zero(&mut seed);
    drbg.generates = 0;
    drbg.bytes_since = 0;
    drbg.ready = true;
}

/// Overwrite `buf` so the compiler cannot delete the clear.
pub fn volatile_zero(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` points at `buf`. The write is the scrub.
        unsafe { core::ptr::write_volatile(b, 0) };
    }
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

fn reseed(drbg: &mut Drbg, entropy: &[u8]) {
    update(&mut drbg.k, &mut drbg.v, Some(entropy));
    drbg.generates = 0;
    drbg.bytes_since = 0;
}

fn generate_into(drbg: &mut Drbg, dest: &mut [u8]) {
    let mut off = 0;
    while off < dest.len() {
        drbg.v = hmac(&drbg.k, &[&drbg.v]);
        let n = (dest.len() - off).min(OUT);
        dest[off..off + n].copy_from_slice(&drbg.v[..n]);
        off += n;
    }
    update(&mut drbg.k, &mut drbg.v, None);
    drbg.generates = drbg.generates.saturating_add(1);
    drbg.bytes_since = drbg.bytes_since.saturating_add(dest.len() as u32);
}

/// True when the 12-byte hypervisor vendor is QEMU TCG.
pub fn vendor_is_tcg(ebx: u32, ecx: u32, edx: u32) -> bool {
    let mut s = [0u8; 12];
    s[..4].copy_from_slice(&ebx.to_le_bytes());
    s[4..8].copy_from_slice(&ecx.to_le_bytes());
    s[8..].copy_from_slice(&edx.to_le_bytes());
    &s == TCG_VENDOR
}

/// Hardware RNG instructions run unless the hypervisor vendor is TCG.
pub fn hw_rng_allowed(tcg: bool) -> bool {
    !tcg
}

fn cpuid_tcg() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        if !crate::arch::cpu::host_hypervisor_present() {
            return false;
        }
        // SAFETY: leaf 0x4000_0000 is the hypervisor vendor. KANI-TARGET: TCG gate.
        let r = unsafe { crate::arch::cpu::cpuid(0x4000_0000, 0) };
        return vendor_is_tcg(r.ebx, r.ecx, r.edx);
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

fn cpuid_rdseed() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: leaf 0 EAX is the maximum standard leaf. Leaf 7 is RDSEED.
        // KANI-TARGET: feature bit.
        let max = unsafe { crate::arch::cpu::cpuid(0, 0) };
        if max.eax < 7 {
            return false;
        }
        let r = unsafe { crate::arch::cpu::cpuid(7, 0) };
        return r.ebx & (1 << 18) != 0;
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

#[inline(never)]
fn rdseed64_step() -> Option<u64> {
    #[cfg(target_arch = "x86_64")]
    {
        let mut val: u64;
        let mut ok: u8;
        // SAFETY: caller checked CPUID RDSEED and this is not TCG.
        // KANI-TARGET: rdseed is not hoisted above the CPUID check.
        unsafe {
            core::arch::asm!(
                "rdseed {val}",
                "setc {ok}",
                val = out(reg) val,
                ok = lateout(reg_byte) ok,
                options(nostack),
            );
        }
        if ok == 1 {
            Some(val)
        } else {
            None
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        None
    }
}

#[inline(never)]
fn rdrand64_step() -> Option<u64> {
    #[cfg(target_arch = "x86_64")]
    {
        let mut val: u64;
        let mut ok: u8;
        // SAFETY: caller checked CPUID RDRAND and this is not TCG.
        // KANI-TARGET: rdrand is not hoisted above the CPUID check.
        unsafe {
            core::arch::asm!(
                "rdrand {val}",
                "setc {ok}",
                val = out(reg) val,
                ok = lateout(reg_byte) ok,
                options(nostack),
            );
        }
        if ok == 1 {
            Some(val)
        } else {
            None
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        None
    }
}

fn pull_hw(buf: &mut [u8], rdseed_ok: bool, rdrand_ok: bool) -> (usize, bool, bool) {
    let mut n = 0usize;
    let mut used_seed = false;
    let mut used_rand = false;
    while n + 8 <= buf.len() {
        let mut word = None;
        if rdseed_ok {
            for _ in 0..64 {
                if let Some(w) = rdseed64_step() {
                    word = Some(w);
                    used_seed = true;
                    break;
                }
                core::hint::spin_loop();
            }
        }
        if word.is_none() && rdrand_ok {
            for _ in 0..32 {
                if let Some(w) = rdrand64_step() {
                    word = Some(w);
                    used_rand = true;
                    break;
                }
                core::hint::spin_loop();
            }
        }
        let Some(w) = word else {
            break;
        };
        buf[n..n + 8].copy_from_slice(&w.to_le_bytes());
        n += 8;
    }
    (n, used_seed, used_rand)
}

fn log_line(drbg: &Drbg) {
    #[cfg(target_os = "uefi")]
    {
        use crate::boot::serial;
        let bit = |on: bool| if on { "1" } else { "0" };
        serial::write_str("boot: csprng efi_rng=");
        serial::write_str(bit(drbg.efi_rng));
        serial::write_str(" rdseed=");
        serial::write_str(bit(drbg.rdseed));
        serial::write_str(" rdrand=");
        serial::write_str(bit(drbg.rdrand));
        serial::write_str(" tcg_fallback=");
        serial::write_str(bit(drbg.tcg_fallback));
        serial::write_str(" ok=");
        serial::write_line(bit(drbg.ready));
        if !drbg.ready {
            serial::write_line("boot: csprng error no hardware entropy");
        }
    }
    #[cfg(not(target_os = "uefi"))]
    {
        let _ = drbg.ready;
    }
}

fn ensure(drbg: &mut Drbg) -> bool {
    if drbg.ready
        && drbg.generates < RESEED_GENERATES
        && drbg.bytes_since < RESEED_BYTES
    {
        return true;
    }
    let reseeding = drbg.ready;
    let tcg = cpuid_tcg();
    let allow = hw_rng_allowed(tcg);
    let want_seed = allow && cpuid_rdseed();
    let want_rand = allow && crate::arch::cpu::rdrand_supported();
    let mut ent = [0u8; 96];
    let mut n = 0usize;
    if drbg.efi_len > 0 {
        let take = (drbg.efi_len as usize).min(64);
        ent[..take].copy_from_slice(&drbg.efi_pending[..take]);
        n = take;
        drbg.efi_rng = true;
        volatile_zero(&mut drbg.efi_pending);
        drbg.efi_len = 0;
    }
    let mut hw_got = 0usize;
    if allow && (want_seed || want_rand) {
        let room = 32.min(ent.len() - n);
        let (got, seed, rand) = pull_hw(&mut ent[n..n + room], want_seed, want_rand);
        hw_got = got;
        n += got;
        drbg.rdseed |= seed;
        drbg.rdrand |= rand;
    }
    let hw_wanted = allow && (want_seed || want_rand);
    if reseeding && !hw_wanted {
        if n >= 32 {
            reseed(drbg, &ent[..n]);
            drbg.tcg_fallback = false;
        }
        drbg.ready = true;
    } else if reseeding && hw_wanted && hw_got == 0 {
        drbg.ready = false;
    } else if n >= 32 {
        if reseeding {
            reseed(drbg, &ent[..n]);
        } else {
            let split = n - 16;
            let mut nonce = [0u8; 16];
            nonce.copy_from_slice(&ent[split..n]);
            instantiate(drbg, &ent[..split], &nonce, b"raynu-host");
            volatile_zero(&mut nonce);
        }
        drbg.tcg_fallback = false;
    } else if tcg {
        let ctr = drbg.tcg_reseeds.to_le_bytes();
        drbg.tcg_reseeds = drbg.tcg_reseeds.wrapping_add(1);
        if reseeding {
            let mut mix = [0u8; 40];
            let lab = TCG_LABEL.len().min(32);
            mix[..lab].copy_from_slice(&TCG_LABEL[..lab]);
            mix[lab..lab + 8].copy_from_slice(&ctr);
            reseed(drbg, &mix[..lab + 8]);
            volatile_zero(&mut mix);
        } else {
            instantiate(drbg, TCG_LABEL, &ctr, b"raynu-tcg");
        }
        drbg.tcg_fallback = true;
    } else {
        drbg.ready = false;
    }
    volatile_zero(&mut ent);
    if !drbg.logged {
        log_line(drbg);
        drbg.logged = true;
    }
    drbg.ready
}

/// Feed 32–64 bytes from `EFI_RNG_PROTOCOL`. Extra bytes are ignored.
pub fn seed_efi_rng(sample: &[u8]) {
    if sample.len() < 32 {
        return;
    }
    with_drbg(|drbg| {
        let n = sample.len().min(64);
        drbg.efi_pending[..n].copy_from_slice(&sample[..n]);
        drbg.efi_len = n as u8;
        drbg.efi_rng = true;
        if drbg.ready {
            let mut ent = [0u8; 64];
            ent[..n].copy_from_slice(&drbg.efi_pending[..n]);
            reseed(drbg, &ent[..n]);
            volatile_zero(&mut ent);
            volatile_zero(&mut drbg.efi_pending);
            drbg.efi_len = 0;
        }
    });
}

/// Fill `dest` from the DRBG. False when bare metal has no hardware entropy.
pub fn fill(dest: &mut [u8]) -> bool {
    if dest.is_empty() {
        return true;
    }
    with_drbg(|drbg| {
        if !ensure(drbg) {
            dest.fill(0);
            return false;
        }
        if drbg.generates >= RESEED_GENERATES || drbg.bytes_since >= RESEED_BYTES {
            if !ensure(drbg) {
                dest.fill(0);
                return false;
            }
        }
        generate_into(drbg, dest);
        true
    })
}

/// RNG handle for `p256` and `rsa`. `try_fill_bytes` fails closed.
pub struct DrbgRng;

impl RngCore for DrbgRng {
    fn next_u32(&mut self) -> u32 {
        let mut b = [0u8; 4];
        self.fill_bytes(&mut b);
        u32::from_le_bytes(b)
    }
    fn next_u64(&mut self) -> u64 {
        let mut b = [0u8; 8];
        self.fill_bytes(&mut b);
        u64::from_le_bytes(b)
    }
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        if !fill(dest) {
            dest.fill(0);
        }
    }
    fn try_fill_bytes(
        &mut self,
        dest: &mut [u8],
    ) -> Result<(), p256::elliptic_curve::rand_core::Error> {
        if fill(dest) {
            Ok(())
        } else {
            Err(p256::elliptic_curve::rand_core::Error::from(
                core::num::NonZeroU32::new(1).unwrap(),
            ))
        }
    }
}

impl CryptoRng for DrbgRng {}

/// `Some` when the DRBG is ready. Does not generate, so it does not consume
/// the reseed budget.
pub fn rng() -> Option<DrbgRng> {
    if with_drbg(ensure) {
        Some(DrbgRng)
    } else {
        None
    }
}

/// Reseed now when the next `bytes` would cross the reseed interval.
/// Call this before an operation that draws randomness internally.
pub fn reserve(bytes: usize) -> bool {
    with_drbg(|drbg| {
        if !ensure(drbg) {
            return false;
        }
        let need = u32::try_from(bytes).unwrap_or(u32::MAX);
        let tight = drbg.generates.saturating_add(4) >= RESEED_GENERATES
            || drbg.bytes_since.saturating_add(need) >= RESEED_BYTES;
        if tight {
            drbg.generates = RESEED_GENERATES;
            ensure(drbg)
        } else {
            true
        }
    })
}

/// P-256 scalar from the DRBG. `None` when entropy is refused.
pub fn random_p256_secret() -> Option<p256::SecretKey> {
    if !with_drbg(ensure) {
        return None;
    }
    for _ in 0..32 {
        let mut bytes = [0u8; 32];
        if !fill(&mut bytes) {
            return None;
        }
        let parsed = p256::SecretKey::from_slice(&bytes).ok();
        volatile_zero(&mut bytes);
        if let Some(secret) = parsed {
            return Some(secret);
        }
    }
    None
}

/// Instantiate from caller-supplied entropy. Host tests use this for known answers.
pub fn drbg_from_seed(entropy: &[u8], nonce: &[u8], personalization: &[u8]) -> TestDrbg {
    let mut d = Drbg::empty();
    instantiate(&mut d, entropy, nonce, personalization);
    TestDrbg(d)
}

pub struct TestDrbg(Drbg);

impl TestDrbg {
    pub fn generate(&mut self, dest: &mut [u8]) {
        generate_into(&mut self.0, dest);
    }
    pub fn reseed(&mut self, entropy: &[u8]) {
        reseed(&mut self.0, entropy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_drbg_known_answer_and_second_block_differs() {
        let ent: [u8; 32] = core::array::from_fn(|i| i as u8);
        let nonce: [u8; 16] = core::array::from_fn(|i| i as u8);
        let mut d = drbg_from_seed(&ent, &nonce, b"raynu-drbg");
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        d.generate(&mut a);
        d.generate(&mut b);
        assert_eq!(
            a,
            [
                0xf0, 0xd6, 0xd5, 0x9c, 0x7b, 0x4a, 0xec, 0xca, 0xbd, 0x2c, 0xc9, 0xdc, 0x9e, 0x4a,
                0x94, 0x2e, 0x89, 0x3f, 0xdd, 0x8f, 0x1e, 0x47, 0xf0, 0x7c, 0xc5, 0x6b, 0x53, 0x54,
                0x99, 0xb8, 0x82, 0xe9,
            ]
        );
        assert_eq!(
            b,
            [
                0xca, 0x71, 0x19, 0xe3, 0x8f, 0x5f, 0x61, 0x2f, 0x1f, 0xce, 0x8d, 0x0d, 0x2a, 0xcc,
                0x19, 0xa8, 0x49, 0x31, 0x12, 0xc4, 0x6d, 0x70, 0x13, 0x03, 0xd5, 0xce, 0xa9, 0x71,
                0x6b, 0x9c, 0x9d, 0x3a,
            ]
        );
        assert_ne!(a, b);
    }

    #[test]
    fn reseed_changes_the_next_block() {
        let ent: [u8; 32] = core::array::from_fn(|i| i as u8);
        let nonce: [u8; 16] = core::array::from_fn(|i| i as u8);
        let mut kept = drbg_from_seed(&ent, &nonce, b"raynu-drbg");
        let mut reseeded = drbg_from_seed(&ent, &nonce, b"raynu-drbg");
        let rent = [0xA5u8; 32];
        reseeded.reseed(&rent);
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        kept.generate(&mut a);
        reseeded.generate(&mut b);
        assert_eq!(
            b,
            [
                0xf1, 0x11, 0x19, 0x53, 0x93, 0x0f, 0x2b, 0x27, 0xdd, 0xf3, 0xcd, 0xf1, 0xf9, 0x02,
                0xca, 0x79, 0x1a, 0xf6, 0x22, 0xeb, 0x9c, 0xee, 0x43, 0x1d, 0x38, 0xbf, 0xe1, 0xdd,
                0x32, 0xa6, 0x95, 0x6b,
            ]
        );
        assert_ne!(a, b);
    }

    #[test]
    fn same_seed_repeats_and_live_fills_differ() {
        let ent = [7u8; 32];
        let mut a = drbg_from_seed(&ent, b"nonce-1", b"");
        let mut b = drbg_from_seed(&ent, b"nonce-1", b"");
        let mut x = [0u8; 16];
        let mut y = [0u8; 16];
        a.generate(&mut x);
        b.generate(&mut y);
        assert_eq!(x, y);
        assert!(fill(&mut x));
        assert!(fill(&mut y));
        assert_ne!(x, y);
    }

    #[test]
    fn tcg_vendor_blocks_hardware_rng() {
        assert!(vendor_is_tcg(
            u32::from_le_bytes(*b"TCGT"),
            u32::from_le_bytes(*b"CGTC"),
            u32::from_le_bytes(*b"GTCG"),
        ));
        assert!(!vendor_is_tcg(
            u32::from_le_bytes(*b"KVMK"),
            u32::from_le_bytes(*b"VMKV"),
            u32::from_le_bytes(*b"MKVM"),
        ));
        assert!(!hw_rng_allowed(true));
        assert!(hw_rng_allowed(false));
    }
}
