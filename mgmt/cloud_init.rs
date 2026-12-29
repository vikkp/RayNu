//! Cloud-init NoCloud (`CIDATA`) seed for a Linux guest (ADR-021 B12).
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002)
//! VERIFICATION: L1 host tests. The 64 KiB ISO is synthesized per sector.
//! No 64 KiB static image. SSH keys are never printed.

use crate::guest::slot::{PerGuest, PerGuestCell};
use crate::{per_guest, per_guest_cell};
use core::sync::atomic::{AtomicBool, Ordering};

pub const SEED_SLOTS: usize = 16;
pub const SEED_SLOT_SECTORS: usize = 2;
pub const SEED_TOTAL_SECTORS: usize = 32;
pub const SEED_IMAGE_BYTES: usize = 64 * 1024;
pub const SEED_IMAGE_SECTORS: u64 = 128;
pub const HOSTNAME_MAX: usize = 63;
pub const USERNAME_MAX: usize = 32;
pub const SSH_KEY_MAX: usize = 864;
const MAGIC: &[u8; 8] = b"RAYNUCID";
const VERSION: u8 = 1;
const CHECK_OFF: usize = 1020;
const ISO_BLOCK: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeedMode {
    Cloud = 1,
    Autoinstall = 2,
}

impl SeedMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cloud => "cloud",
            Self::Autoinstall => "autoinstall",
        }
    }

    fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Cloud),
            2 => Some(Self::Autoinstall),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeedErr {
    BadHost,
    BadUser,
    BadKey,
    BadMode,
    BadJson,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeedSpec {
    pub mode: SeedMode,
    pub hostname: [u8; 64],
    pub hostname_len: u8,
    pub username: [u8; 32],
    pub username_len: u8,
    pub ssh_key: [u8; 864],
    pub ssh_key_len: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeedRecord {
    pub spare_off: u64,
    pub spec: SeedSpec,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeedInput {
    pub spec: SeedSpec,
}

impl SeedSpec {
    pub const fn empty() -> Self {
        Self {
            mode: SeedMode::Cloud,
            hostname: [0; 64],
            hostname_len: 0,
            username: [0; 32],
            username_len: 0,
            ssh_key: [0; 864],
            ssh_key_len: 0,
        }
    }

    pub fn hostname_str(&self) -> &str {
        core::str::from_utf8(&self.hostname[..self.hostname_len as usize]).unwrap_or("")
    }

    pub fn username_str(&self) -> &str {
        core::str::from_utf8(&self.username[..self.username_len as usize]).unwrap_or("")
    }

    pub fn ssh_key_bytes(&self) -> &[u8] {
        &self.ssh_key[..self.ssh_key_len as usize]
    }
}

impl SeedRecord {
    pub const fn empty() -> Self {
        Self {
            spare_off: 0,
            spec: SeedSpec::empty(),
        }
    }
}

/// LBA of the first seed sector. Immediately below port roles, inside the
/// high metadata reserve, never LBA 0.
pub fn seed_lba(spare_bytes: u64) -> Option<u64> {
    if !crate::mgmt::megaraid::vd_size_usable(spare_bytes) {
        return None;
    }
    let ports = crate::mgmt::port_roles::port_roles_lba(spare_bytes)?;
    let lba = ports.checked_sub(SEED_TOTAL_SECTORS as u64)?;
    if lba == 0 {
        return None;
    }
    let last = crate::mgmt::megaraid::spare_last_lba(spare_bytes)?;
    let floor = last
        .checked_add(1)?
        .checked_sub(crate::mgmt::megaraid::HIGH_META_RESERVE / 512)?;
    if lba < floor {
        return None;
    }
    Some(lba)
}

fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0u32, |a, b| a.wrapping_add(u32::from(*b)))
}

fn is_alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

/// Strict seed validator. Rejects YAML punctuation and `root`.
pub fn validate_seed(
    hostname: &str,
    username: &str,
    ssh_key: &str,
    mode: SeedMode,
) -> Result<SeedSpec, SeedErr> {
    let _ = mode;
    let hb = hostname.as_bytes();
    if hb.is_empty() || hb.len() > HOSTNAME_MAX {
        return Err(SeedErr::BadHost);
    }
    if !is_alnum(hb[0]) || !is_alnum(hb[hb.len() - 1]) {
        return Err(SeedErr::BadHost);
    }
    if !hb.iter().all(|b| is_alnum(*b) || *b == b'-') {
        return Err(SeedErr::BadHost);
    }
    let ub = username.as_bytes();
    if ub.is_empty() || ub.len() > USERNAME_MAX {
        return Err(SeedErr::BadUser);
    }
    if username == "root" {
        return Err(SeedErr::BadUser);
    }
    if !(ub[0].is_ascii_lowercase() || ub[0] == b'_') {
        return Err(SeedErr::BadUser);
    }
    if !ub[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
    {
        return Err(SeedErr::BadUser);
    }
    let key = ssh_key.trim();
    let kb = key.as_bytes();
    if kb.is_empty() || kb.len() > SSH_KEY_MAX {
        return Err(SeedErr::BadKey);
    }
    if kb.iter().any(|b| {
        *b < 0x20
            || *b >= 0x7F
            || matches!(*b, b'\r' | b'\n' | b'\'' | b'"' | b'\\' | b'`' | b':' | b'#')
    }) {
        return Err(SeedErr::BadKey);
    }
    const PREFIXES: [&[u8]; 7] = [
        b"ssh-ed25519 ",
        b"ssh-rsa ",
        b"ecdsa-sha2-nistp256 ",
        b"ecdsa-sha2-nistp384 ",
        b"ecdsa-sha2-nistp521 ",
        b"sk-ssh-ed25519@openssh.com ",
        b"sk-ecdsa-sha2-nistp256@openssh.com ",
    ];
    if !PREFIXES.iter().any(|p| kb.starts_with(p)) {
        return Err(SeedErr::BadKey);
    }
    let mut parts = key.split(' ');
    let _ty = parts.next().ok_or(SeedErr::BadKey)?;
    let blob = parts.next().ok_or(SeedErr::BadKey)?;
    if blob.len() < 16 || !blob.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=')
    {
        return Err(SeedErr::BadKey);
    }
    if let Some(comment) = parts.next() {
        if comment.is_empty()
            || !comment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'@' | b'+' | b'-'))
        {
            return Err(SeedErr::BadKey);
        }
        if parts.next().is_some() {
            return Err(SeedErr::BadKey);
        }
    }
    let mut spec = SeedSpec::empty();
    spec.mode = mode;
    spec.hostname[..hb.len()].copy_from_slice(hb);
    spec.hostname_len = hb.len() as u8;
    spec.username[..ub.len()].copy_from_slice(ub);
    spec.username_len = ub.len() as u8;
    spec.ssh_key[..kb.len()].copy_from_slice(kb);
    spec.ssh_key_len = kb.len() as u16;
    Ok(spec)
}

fn skip_ws(s: &str, mut i: usize) -> usize {
    let b = s.as_bytes();
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    i
}

fn parse_json_string<'a>(s: &'a str, i: &mut usize, out: &mut [u8]) -> Result<usize, SeedErr> {
    let b = s.as_bytes();
    if *i >= b.len() || b[*i] != b'"' {
        return Err(SeedErr::BadJson);
    }
    *i += 1;
    let mut n = 0usize;
    while *i < b.len() {
        let c = b[*i];
        *i += 1;
        if c == b'"' {
            return Ok(n);
        }
        if c == b'\\' {
            if *i >= b.len() {
                return Err(SeedErr::BadJson);
            }
            let e = b[*i];
            *i += 1;
            let decoded = match e {
                b'"' | b'\\' | b'/' => e,
                b'n' | b'r' | b't' | b'u' => return Err(SeedErr::BadJson),
                _ => return Err(SeedErr::BadJson),
            };
            if n >= out.len() {
                return Err(SeedErr::BadJson);
            }
            out[n] = decoded;
            n += 1;
            continue;
        }
        if c < 0x20 {
            return Err(SeedErr::BadJson);
        }
        if n >= out.len() {
            return Err(SeedErr::BadJson);
        }
        out[n] = c;
        n += 1;
    }
    Err(SeedErr::BadJson)
}

/// Compact object parser. Unknown keys and oversized payloads are refused.
pub fn parse_seed_json(body: &str, default_mode: SeedMode) -> Result<SeedInput, SeedErr> {
    if body.len() > 2048 {
        return Err(SeedErr::BadJson);
    }
    let mut i = skip_ws(body, 0);
    let b = body.as_bytes();
    if i >= b.len() || b[i] != b'{' {
        return Err(SeedErr::BadJson);
    }
    i += 1;
    let mut host = [0u8; 64];
    let mut user = [0u8; 32];
    let mut key = [0u8; 864];
    let mut host_n = None;
    let mut user_n = None;
    let mut key_n = None;
    let mut mode = default_mode;
    let mut mode_set = false;
    loop {
        i = skip_ws(body, i);
        if i < b.len() && b[i] == b'}' {
            i += 1;
            break;
        }
        let mut name = [0u8; 16];
        let nn = parse_json_string(body, &mut i, &mut name)?;
        i = skip_ws(body, i);
        if i >= b.len() || b[i] != b':' {
            return Err(SeedErr::BadJson);
        }
        i = skip_ws(body, i + 1);
        match &name[..nn] {
            b"hostname" => {
                if host_n.is_some() {
                    return Err(SeedErr::BadJson);
                }
                host_n = Some(parse_json_string(body, &mut i, &mut host)?);
            }
            b"username" => {
                if user_n.is_some() {
                    return Err(SeedErr::BadJson);
                }
                user_n = Some(parse_json_string(body, &mut i, &mut user)?);
            }
            b"ssh_key" => {
                if key_n.is_some() {
                    return Err(SeedErr::BadJson);
                }
                key_n = Some(parse_json_string(body, &mut i, &mut key)?);
            }
            b"mode" => {
                if mode_set {
                    return Err(SeedErr::BadJson);
                }
                mode_set = true;
                let mut m = [0u8; 16];
                let mn = parse_json_string(body, &mut i, &mut m)?;
                mode = match &m[..mn] {
                    b"cloud" => SeedMode::Cloud,
                    b"autoinstall" => SeedMode::Autoinstall,
                    _ => return Err(SeedErr::BadMode),
                };
            }
            _ => return Err(SeedErr::BadJson),
        }
        i = skip_ws(body, i);
        if i < b.len() && b[i] == b',' {
            i = skip_ws(body, i + 1);
            if i < b.len() && b[i] == b'}' {
                return Err(SeedErr::BadJson);
            }
            continue;
        }
        if i < b.len() && b[i] == b'}' {
            i += 1;
            break;
        }
        return Err(SeedErr::BadJson);
    }
    i = skip_ws(body, i);
    if i != b.len() {
        return Err(SeedErr::BadJson);
    }
    let hn = host_n.ok_or(SeedErr::BadJson)?;
    let un = user_n.ok_or(SeedErr::BadJson)?;
    let kn = key_n.ok_or(SeedErr::BadJson)?;
    let hostname = core::str::from_utf8(&host[..hn]).map_err(|_| SeedErr::BadHost)?;
    let username = core::str::from_utf8(&user[..un]).map_err(|_| SeedErr::BadUser)?;
    let ssh_key = core::str::from_utf8(&key[..kn]).map_err(|_| SeedErr::BadKey)?;
    Ok(SeedInput {
        spec: validate_seed(hostname, username, ssh_key, mode)?,
    })
}

pub fn encode_slot(rec: &SeedRecord, buf: &mut [u8; 1024]) -> bool {
    if validate_seed(
        rec.spec.hostname_str(),
        rec.spec.username_str(),
        core::str::from_utf8(rec.spec.ssh_key_bytes()).unwrap_or(""),
        rec.spec.mode,
    )
    .is_err()
    {
        return false;
    }
    buf.fill(0);
    buf[..8].copy_from_slice(MAGIC);
    buf[8] = VERSION;
    buf[9] = rec.spec.mode as u8;
    buf[10] = 0;
    buf[12..20].copy_from_slice(&rec.spare_off.to_le_bytes());
    buf[20] = rec.spec.hostname_len;
    buf[21] = rec.spec.username_len;
    buf[22..24].copy_from_slice(&rec.spec.ssh_key_len.to_le_bytes());
    buf[24..88].copy_from_slice(&rec.spec.hostname);
    buf[88..120].copy_from_slice(&rec.spec.username);
    buf[120..984].copy_from_slice(&rec.spec.ssh_key);
    let sum = checksum(&buf[..CHECK_OFF]);
    buf[CHECK_OFF..CHECK_OFF + 4].copy_from_slice(&sum.to_le_bytes());
    true
}

pub fn decode_slot(buf: &[u8]) -> Option<SeedRecord> {
    if buf.len() < 1024 || &buf[..8] != MAGIC || buf[8] != VERSION {
        return None;
    }
    let got = u32::from_le_bytes(buf[CHECK_OFF..CHECK_OFF + 4].try_into().ok()?);
    if got != checksum(&buf[..CHECK_OFF]) {
        return None;
    }
    let mode = SeedMode::from_u8(buf[9])?;
    let spare_off = u64::from_le_bytes(buf[12..20].try_into().ok()?);
    let hn = buf[20] as usize;
    let un = buf[21] as usize;
    let kn = u16::from_le_bytes(buf[22..24].try_into().ok()?) as usize;
    if hn == 0 || hn > HOSTNAME_MAX || un == 0 || un > USERNAME_MAX || kn == 0 || kn > SSH_KEY_MAX {
        return None;
    }
    let hostname = core::str::from_utf8(&buf[24..24 + hn]).ok()?;
    let username = core::str::from_utf8(&buf[88..88 + un]).ok()?;
    let ssh_key = core::str::from_utf8(&buf[120..120 + kn]).ok()?;
    let spec = validate_seed(hostname, username, ssh_key, mode).ok()?;
    Some(SeedRecord { spare_off, spec })
}

struct Bank {
    rows: [Option<SeedRecord>; SEED_SLOTS],
    dirty_mask: u16,
    dirty_gen: [u32; SEED_SLOTS],
}

impl Bank {
    const fn empty() -> Self {
        Self {
            rows: [None; SEED_SLOTS],
            dirty_mask: 0,
            dirty_gen: [0; SEED_SLOTS],
        }
    }

    fn mark_dirty(&mut self, idx: usize) {
        if idx < SEED_SLOTS {
            self.dirty_mask |= 1u16 << idx;
            self.dirty_gen[idx] = self.dirty_gen[idx].wrapping_add(1);
        }
    }
}

struct Cell(core::cell::UnsafeCell<Bank>);
// SAFETY: SEED_LOCK serializes every access. PercLock is never taken while
// SEED_LOCK is held.
unsafe impl Sync for Cell {}

static BANK: Cell = Cell(core::cell::UnsafeCell::new(Bank::empty()));
static SEED_LOCK: AtomicBool = AtomicBool::new(false);

fn with<R>(f: impl FnOnce(&mut Bank) -> R) -> R {
    while SEED_LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    let out = unsafe { f(&mut *BANK.0.get()) };
    SEED_LOCK.store(false, Ordering::Release);
    out
}

pub fn save(spare_off: u64, spec: SeedSpec) -> Result<usize, SeedErr> {
    validate_seed(
        spec.hostname_str(),
        spec.username_str(),
        core::str::from_utf8(spec.ssh_key_bytes()).unwrap_or(""),
        spec.mode,
    )?;
    with(|b| {
        if let Some(i) = b.rows.iter().position(|r| r.is_some_and(|s| s.spare_off == spare_off)) {
            b.rows[i] = Some(SeedRecord { spare_off, spec });
            b.mark_dirty(i);
            return Ok(i);
        }
        let Some(i) = b.rows.iter().position(|r| r.is_none()) else {
            return Err(SeedErr::Full);
        };
        b.rows[i] = Some(SeedRecord { spare_off, spec });
        b.mark_dirty(i);
        Ok(i)
    })
}

pub fn remove(spare_off: u64) -> Option<usize> {
    with(|b| {
        let i = b.rows.iter().position(|r| r.is_some_and(|s| s.spare_off == spare_off))?;
        b.rows[i] = None;
        b.mark_dirty(i);
        Some(i)
    })
}

pub fn get(spare_off: u64) -> Option<SeedRecord> {
    with(|b| b.rows.iter().copied().flatten().find(|s| s.spare_off == spare_off))
}

pub fn count() -> usize {
    with(|b| b.rows.iter().filter(|r| r.is_some()).count())
}

pub fn has_capacity_for(spare_off: u64) -> bool {
    with(|b| {
        b.rows.iter().any(|r| r.is_some_and(|s| s.spare_off == spare_off))
            || b.rows.iter().any(|r| r.is_none())
    })
}

pub fn copy_dirty() -> Option<(usize, [u8; 1024], u32)> {
    with(|b| {
        if b.dirty_mask == 0 {
            return None;
        }
        let idx = b.dirty_mask.trailing_zeros() as usize;
        let mut rec = [0u8; 1024];
        if let Some(row) = b.rows[idx] {
            let _ = encode_slot(&row, &mut rec);
        }
        Some((idx, rec, b.dirty_gen[idx]))
    })
}

pub fn ack_dirty(idx: usize, gen: u32) {
    with(|b| {
        if idx < SEED_SLOTS && b.dirty_gen[idx] == gen {
            b.dirty_mask &= !(1u16 << idx);
        }
    });
}

pub fn has_dirty() -> bool {
    with(|b| b.dirty_mask != 0)
}

pub fn capture_slot(idx: usize) -> [u8; 1024] {
    let mut buf = [0u8; 1024];
    if idx >= SEED_SLOTS {
        return buf;
    }
    with(|b| {
        if let Some(rec) = b.rows[idx] {
            let _ = encode_slot(&rec, &mut buf);
        }
    });
    buf
}

pub fn restore_slot(idx: usize, buf: &[u8]) -> bool {
    if idx >= SEED_SLOTS {
        return false;
    }
    let Some(rec) = decode_slot(buf) else {
        return false;
    };
    with(|b| {
        if b.rows.iter().enumerate().any(|(j, row)| {
            j != idx && row.is_some_and(|s| s.spare_off == rec.spare_off)
        }) {
            return false;
        }
        b.rows[idx] = Some(rec);
        true
    })
}

pub fn list_summary(out: &mut [Option<(u64, SeedMode, u8)>]) -> usize {
    with(|b| {
        let mut n = 0usize;
        for row in b.rows.iter().flatten() {
            if n >= out.len() {
                break;
            }
            out[n] = Some((row.spare_off, row.spec.mode, row.spec.hostname_len));
            n += 1;
        }
        n
    })
}

static ACTIVE: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static AUTOINSTALL: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static SLOT_SEED: PerGuestCell<SeedRecord> = per_guest_cell!(SeedRecord::empty());
static SLOT_LOCK: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));

fn with_slot_seed<R>(f: impl FnOnce(&mut SeedRecord) -> R) -> R {
    while SLOT_LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    let out = unsafe { f(&mut *SLOT_SEED.p()) };
    SLOT_LOCK.store(false, Ordering::Release);
    out
}

pub fn on_accepted_start(spare_off: u64) {
    if crate::mgmt::guest_cpu::is_windows(spare_off) {
        clear_slot();
        return;
    }
    match get(spare_off) {
        Some(rec) => {
            with_slot_seed(|s| *s = rec);
            AUTOINSTALL.store(rec.spec.mode == SeedMode::Autoinstall, Ordering::Release);
            ACTIVE.store(true, Ordering::Release);
        }
        None => clear_slot(),
    }
}

pub fn clear_slot() {
    ACTIVE.store(false, Ordering::Release);
    AUTOINSTALL.store(false, Ordering::Release);
    with_slot_seed(|s| *s = SeedRecord::empty());
}

pub fn slot_seed_present() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

pub fn slot_autoinstall_enabled() -> bool {
    AUTOINSTALL.load(Ordering::Acquire)
}

fn active_record() -> Option<SeedRecord> {
    if !slot_seed_present() {
        return None;
    }
    Some(with_slot_seed(|s| *s))
}

fn put_both16(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
    buf[off + 2..off + 4].copy_from_slice(&v.to_be_bytes());
}

fn put_both32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
    buf[off + 4..off + 8].copy_from_slice(&v.to_be_bytes());
}

fn write_hex_u64(out: &mut [u8], mut v: u64) -> usize {
    if v == 0 {
        out[0] = b'0';
        return 1;
    }
    let mut tmp = [0u8; 16];
    let mut n = 0usize;
    while v > 0 {
        let d = (v & 0xf) as u8;
        tmp[n] = if d < 10 { b'0' + d } else { b'a' + (d - 10) };
        n += 1;
        v >>= 4;
    }
    for i in 0..n {
        out[i] = tmp[n - 1 - i];
    }
    n
}

fn append(dst: &mut [u8], n: &mut usize, src: &[u8]) -> bool {
    if n.saturating_add(src.len()) > dst.len() {
        return false;
    }
    dst[*n..*n + src.len()].copy_from_slice(src);
    *n += src.len();
    true
}

fn render_meta(rec: &SeedRecord, out: &mut [u8; 2048]) -> usize {
    let mut n = 0usize;
    let _ = append(out, &mut n, b"instance-id: raynu-");
    let mut hex = [0u8; 16];
    let hn = write_hex_u64(&mut hex, rec.spare_off);
    let _ = append(out, &mut n, &hex[..hn]);
    let _ = append(out, &mut n, b"\nlocal-hostname: ");
    let _ = append(out, &mut n, rec.spec.hostname_str().as_bytes());
    let _ = append(out, &mut n, b"\n");
    n
}

fn render_user(rec: &SeedRecord, out: &mut [u8; 4096]) -> usize {
    let mut n = 0usize;
    let host = rec.spec.hostname_str().as_bytes();
    let user = rec.spec.username_str().as_bytes();
    let key = rec.spec.ssh_key_bytes();
    match rec.spec.mode {
        SeedMode::Cloud => {
            let _ = append(out, &mut n, b"#cloud-config\nhostname: ");
            let _ = append(out, &mut n, host);
            let _ = append(out, &mut n, b"\nmanage_etc_hosts: true\nusers:\n  - name: ");
            let _ = append(out, &mut n, user);
            let _ = append(out, &mut n, b"\n    gecos: ");
            let _ = append(out, &mut n, user);
            let _ = append(
                out,
                &mut n,
                b"\n    groups: [adm, sudo]\n    shell: /bin/bash\n    sudo: ALL=(ALL) NOPASSWD:ALL\n    lock_passwd: true\n    ssh_authorized_keys:\n      - '",
            );
            let _ = append(out, &mut n, key);
            let _ = append(out, &mut n, b"'\n");
        }
        SeedMode::Autoinstall => {
            let _ = append(
                out,
                &mut n,
                b"#cloud-config\nautoinstall:\n  version: 1\n  ssh:\n    install-server: true\n    allow-pw: false\n  storage:\n    layout:\n      name: direct\n  user-data:\n    hostname: ",
            );
            let _ = append(out, &mut n, host);
            let _ = append(out, &mut n, b"\n    manage_etc_hosts: true\n    users:\n      - name: ");
            let _ = append(out, &mut n, user);
            let _ = append(out, &mut n, b"\n        gecos: ");
            let _ = append(out, &mut n, user);
            let _ = append(
                out,
                &mut n,
                b"\n        groups: [adm, sudo]\n        shell: /bin/bash\n        sudo: ALL=(ALL) NOPASSWD:ALL\n        lock_passwd: true\n        ssh_authorized_keys:\n          - '",
            );
            let _ = append(out, &mut n, key);
            let _ = append(out, &mut n, b"'\n  shutdown: reboot\n");
        }
    }
    n
}

fn dir_record(
    buf: &mut [u8],
    at: usize,
    lba: u32,
    size: u32,
    flags: u8,
    id: &[u8],
    rock: Option<&[u8]>,
) -> usize {
    let id_len = id.len();
    let mut len = 33 + id_len;
    if id_len % 2 == 0 {
        len += 1;
    }
    let rr = rock.map(|n| 5 + n.len()).unwrap_or(0);
    let rr_pad = if rr > 0 && (len + rr) % 2 == 1 { 1 } else { 0 };
    let total = len + rr + rr_pad;
    buf[at] = total as u8;
    buf[at + 1] = 0;
    put_both32(buf, at + 2, lba);
    put_both32(buf, at + 10, size);
    buf[at + 25] = flags;
    put_both16(buf, at + 28, 1);
    buf[at + 32] = id_len as u8;
    buf[at + 33..at + 33 + id_len].copy_from_slice(id);
    if let Some(name) = rock {
        let r = at + len;
        buf[r] = b'N';
        buf[r + 1] = b'M';
        buf[r + 2] = (5 + name.len()) as u8;
        buf[r + 3] = 1;
        buf[r + 4] = 0;
        buf[r + 5..r + 5 + name.len()].copy_from_slice(name);
    }
    total
}

fn joliet_record(buf: &mut [u8], at: usize, lba: u32, size: u32, flags: u8, name: &str) -> usize {
    let units = name.encode_utf16().count();
    let id_len = if name.is_empty() { 1 } else { units * 2 };
    let mut len = 33 + id_len;
    if id_len % 2 == 0 {
        len += 1;
    }
    buf[at] = len as u8;
    put_both32(buf, at + 2, lba);
    put_both32(buf, at + 10, size);
    buf[at + 25] = flags;
    put_both16(buf, at + 28, 1);
    buf[at + 32] = id_len as u8;
    if name.is_empty() {
        buf[at + 33] = 0;
    } else {
        let mut o = at + 33;
        for u in name.encode_utf16() {
            buf[o] = (u >> 8) as u8;
            buf[o + 1] = (u & 0xff) as u8;
            o += 2;
        }
    }
    len
}

fn fill_pvd(buf: &mut [u8; 2048]) {
    buf[0] = 1;
    buf[1..6].copy_from_slice(b"CD001");
    buf[6] = 1;
    buf[40..46].copy_from_slice(b"CIDATA");
    for b in &mut buf[46..72] {
        *b = b' ';
    }
    put_both32(buf, 80, 32);
    put_both16(buf, 120, 1);
    put_both16(buf, 124, 1);
    put_both16(buf, 128, 2048);
    put_both32(buf, 132, 10);
    buf[140..144].copy_from_slice(&19u32.to_le_bytes());
    buf[148..152].copy_from_slice(&20u32.to_be_bytes());
    buf[881] = 1;
    let _ = dir_record(buf, 156, 21, 2048, 0x02, &[0], None);
}

fn fill_joliet_svd(buf: &mut [u8; 2048]) {
    buf[0] = 2;
    buf[1..6].copy_from_slice(b"CD001");
    buf[6] = 1;
    let id = b"CIDATA";
    for (i, c) in id.iter().enumerate() {
        buf[40 + i * 2] = 0;
        buf[41 + i * 2] = *c;
    }
    for i in 6..16 {
        buf[40 + i * 2] = 0;
        buf[41 + i * 2] = 0x20;
    }
    buf[88] = 0x25;
    buf[89] = 0x2F;
    buf[90] = 0x45;
    put_both32(buf, 80, 32);
    put_both16(buf, 120, 1);
    put_both16(buf, 124, 1);
    put_both16(buf, 128, 2048);
    put_both32(buf, 132, 10);
    buf[140..144].copy_from_slice(&22u32.to_le_bytes());
    buf[148..152].copy_from_slice(&23u32.to_be_bytes());
    buf[881] = 1;
    let _ = joliet_record(buf, 156, 24, 2048, 0x02, "");
}

fn fill_term(buf: &mut [u8; 2048]) {
    buf[0] = 0xFF;
    buf[1..6].copy_from_slice(b"CD001");
    buf[6] = 1;
}

fn fill_path(buf: &mut [u8; 2048], lba: u32, be: bool) {
    buf[0] = 1;
    buf[1] = 0;
    if be {
        buf[2..6].copy_from_slice(&lba.to_be_bytes());
        buf[6..8].copy_from_slice(&1u16.to_be_bytes());
    } else {
        buf[2..6].copy_from_slice(&lba.to_le_bytes());
        buf[6..8].copy_from_slice(&1u16.to_le_bytes());
    }
    buf[8] = 0;
}

fn fill_primary_root(buf: &mut [u8; 2048], meta_len: u32, user_len: u32) {
    let mut at = 0usize;
    // SP + RR live in the '.' record system-use area.
    let susp_len = 34 + 7 + 5; // even id pad already in 34 for id len 1
    buf[at] = susp_len as u8;
    put_both32(buf, at + 2, 21);
    put_both32(buf, at + 10, 2048);
    buf[at + 25] = 0x02;
    put_both16(buf, at + 28, 1);
    buf[at + 32] = 1;
    buf[at + 33] = 0;
    buf[at + 34..at + 41].copy_from_slice(&[b'S', b'P', 7, 1, 0xBE, 0xEF, 0]);
    buf[at + 41..at + 46].copy_from_slice(&[b'R', b'R', 5, 1, 0x08]);
    at += susp_len;
    at += dir_record(buf, at, 21, 2048, 0x02, &[1], None);
    at += dir_record(buf, at, 25, meta_len, 0, b"META_DATA;1", Some(b"meta-data"));
    at += dir_record(buf, at, 26, user_len, 0, b"USER_DATA;1", Some(b"user-data"));
    let _ = dir_record(buf, at, 28, 0, 0, b"VENDOR_DATA;1", Some(b"vendor-data"));
}

fn fill_joliet_root(buf: &mut [u8; 2048], meta_len: u32, user_len: u32) {
    let mut at = 0usize;
    at += joliet_record(buf, at, 24, 2048, 0x02, "");
    // '..' uses id 1
    buf[at] = 34;
    put_both32(buf, at + 2, 24);
    put_both32(buf, at + 10, 2048);
    buf[at + 25] = 0x02;
    put_both16(buf, at + 28, 1);
    buf[at + 32] = 1;
    buf[at + 33] = 1;
    at += 34;
    at += joliet_record(buf, at, 25, meta_len, 0, "meta-data");
    at += joliet_record(buf, at, 26, user_len, 0, "user-data");
    let _ = joliet_record(buf, at, 28, 0, 0, "vendor-data");
}

fn file_lens(rec: &SeedRecord) -> (u32, u32) {
    let mut meta = [0u8; 2048];
    let mut user = [0u8; 4096];
    (
        render_meta(rec, &mut meta) as u32,
        render_user(rec, &mut user) as u32,
    )
}

fn render_iso_block(block: u32, rec: &SeedRecord, out: &mut [u8; 2048]) {
    out.fill(0);
    match block {
        16 => fill_pvd(out),
        17 => fill_joliet_svd(out),
        18 => fill_term(out),
        19 => fill_path(out, 21, false),
        20 => fill_path(out, 21, true),
        21 => {
            let (meta_len, user_len) = file_lens(rec);
            fill_primary_root(out, meta_len, user_len);
        }
        22 => fill_path(out, 24, false),
        23 => fill_path(out, 24, true),
        24 => {
            let (meta_len, user_len) = file_lens(rec);
            fill_joliet_root(out, meta_len, user_len);
        }
        25 => {
            let mut meta = [0u8; 2048];
            let meta_len = render_meta(rec, &mut meta);
            out[..meta_len].copy_from_slice(&meta[..meta_len]);
        }
        26 | 27 => {
            let mut user = [0u8; 4096];
            let user_len = render_user(rec, &mut user);
            if block == 26 {
                let n = core::cmp::min(user_len, 2048);
                out[..n].copy_from_slice(&user[..n]);
            } else if user_len > 2048 {
                let n = user_len - 2048;
                out[..n].copy_from_slice(&user[2048..2048 + n]);
            }
        }
        _ => {}
    }
}

/// Read one or more 512-byte sectors of the active CIDATA image.
pub fn read_slot_sectors(sector: u64, buf: &mut [u8]) -> bool {
    let Some(rec) = active_record() else {
        return false;
    };
    if buf.is_empty() || buf.len() % 512 != 0 {
        return false;
    }
    let nsec = (buf.len() / 512) as u64;
    if sector.saturating_add(nsec) > SEED_IMAGE_SECTORS {
        return false;
    }
    let mut done = 0usize;
    let mut sec = sector;
    let mut cached = u32::MAX;
    let mut iso = [0u8; ISO_BLOCK];
    while done < buf.len() {
        let block = (sec / 4) as u32;
        let off = ((sec % 4) * 512) as usize;
        if block != cached {
            render_iso_block(block, &rec, &mut iso);
            cached = block;
        }
        buf[done..done + 512].copy_from_slice(&iso[off..off + 512]);
        done += 512;
        sec += 1;
    }
    true
}

/// Test helper: synthesize the whole image into `out`.
pub fn synthesize_image(rec: &SeedRecord, out: &mut [u8; SEED_IMAGE_BYTES]) {
    for block in 0..32u32 {
        let mut iso = [0u8; 2048];
        render_iso_block(block, rec, &mut iso);
        let at = block as usize * 2048;
        out[at..at + 2048].copy_from_slice(&iso);
    }
}

pub fn reset_for_test() {
    with(|b| *b = Bank::empty());
    clear_slot();
}

#[cfg(test)]
#[path = "cloud_init_test.rs"]
mod cloud_init_test;
