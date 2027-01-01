//! ADR-021 E6, E7 and E10. One operator account, saved on the spare.
//!
//! Pillar: [A]
//! Proven Core: **outside** (ADR-002)
//!
//! One sector, one LBA before the host-address sector. Never LBA 0.
//! Never UBUNTU0. The sector holds a name, a salt, and SHA-256 of
//! salt followed by the password. The password is not stored.
//! Version 2 adds the session policy and the optional TOTP secret in
//! bytes 90..508. Version 1 sectors still decode.
//!
//! Until that sector exists, `raynu-v-bringup` still opens the page.
//! That is the one-time bootstrap. After Save, the latch is refused
//! and a sign-in returns a session token. The next boot reads the
//! same sector and the latch stays refused.
//!
//! Sessions, the failed-login counter, the last accepted TOTP step and
//! an unconfirmed TOTP secret live in RAM and end at host reboot.
//! E10 transitions go to COM2. Secrets, tokens and codes never do.
//!
//! Host tests do not print an iron marker and do not mark the row lived.

use crate::mgmt::api::RestMethod;
use crate::mgmt::csprng::volatile_zero;
use crate::mgmt::totp;
use sha2::{Digest, Sha256};

pub const MAGIC: &[u8; 8] = b"RAYNUOPR";
const VERSION_V1: u8 = 1;
const VERSION: u8 = 2;
pub const NAME_MAX: usize = 32;
pub const PASS_MIN: usize = 8;
pub const PASS_MAX: usize = 64;
const OFF_NLEN: usize = 9;
const OFF_NAME: usize = 10;
const OFF_SALT: usize = 42;
const OFF_HASH: usize = 58;
// Version 2 fields. Version 1 wrote zeros here.
const OFF_TOTP_ON: usize = 90;
const OFF_TOTP: usize = 91;
const OFF_IDLE: usize = 111;
const OFF_MAX: usize = 113;
const CHECK_OFF: usize = 508;
const SESSION_LEN: usize = 16;

/// Concurrent sessions for the one operator account.
pub const SESSION_CAP: usize = 8;
pub const IDLE_DEFAULT_MINS: u16 = 30;
pub const MAX_DEFAULT_MINS: u16 = 480;
const IDLE_RANGE: core::ops::RangeInclusive<u16> = 5..=1440;
const MAX_RANGE: core::ops::RangeInclusive<u16> = 15..=10080;
pub const LOCKOUT_THRESHOLD: u8 = 5;
pub const LOCKOUT_SECS: u64 = 300;
/// Longest third line a login body may carry. A wrong length inside
/// this bound is a bad code, which counts as a failure.
const CODE_LINE_MAX: usize = 32;
const JSON_MAX: usize = 512;
const FIELD_MAX: usize = 128;

const _: () = assert!(OFF_HASH + 32 == OFF_TOTP_ON);
const _: () = assert!(OFF_TOTP + totp::SECRET_LEN == OFF_IDLE && OFF_MAX + 2 <= CHECK_OFF);

/// Name, salt, password verifier, session policy and TOTP secret.
/// No password bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Account {
    pub name: [u8; NAME_MAX],
    pub name_len: u8,
    pub salt: [u8; 16],
    pub hash: [u8; 32],
    pub idle_timeout_mins: u16,
    pub max_session_mins: u16,
    pub totp_enabled: bool,
    pub totp_secret: [u8; totp::SECRET_LEN],
}

impl core::fmt::Debug for Account {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Account")
            .field("name", &self.name_str())
            .field("idle_timeout_mins", &self.idle_timeout_mins)
            .field("max_session_mins", &self.max_session_mins)
            .field("totp_enabled", &self.totp_enabled)
            .finish_non_exhaustive()
    }
}

impl Account {
    pub fn name_str(&self) -> &str {
        let n = (self.name_len as usize).min(NAME_MAX);
        core::str::from_utf8(&self.name[..n]).unwrap_or("")
    }
}

pub fn policy_ok(idle: u16, max: u16) -> bool {
    IDLE_RANGE.contains(&idle) && MAX_RANGE.contains(&max) && max >= idle
}

/// LBA of the operator sector. One before the host-address sector.
/// `None` for anything that is not the spare, and never LBA 0.
pub fn operator_lba(spare_bytes: u64) -> Option<u64> {
    if !crate::mgmt::megaraid::vd_size_usable(spare_bytes) {
        return None;
    }
    let addr = crate::mgmt::host_addr::addr_lba(spare_bytes)?;
    let lba = addr.checked_sub(1)?;
    if lba == 0 {
        None
    } else {
        Some(lba)
    }
}

/// SHA-256 of salt followed by the password. The password is not kept.
pub fn password_hash(salt: &[u8; 16], password: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(salt);
    h.update(password.as_bytes());
    let dig = h.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&dig);
    out
}

/// Write `account` into `buf` as version 2. `false` when the name or
/// the session policy is not usable.
pub fn encode(account: &Account, buf: &mut [u8; 512]) -> bool {
    if !account_ok(account) || !policy_ok(account.idle_timeout_mins, account.max_session_mins) {
        return false;
    }
    buf.fill(0);
    buf[..8].copy_from_slice(MAGIC);
    buf[8] = VERSION;
    let n = account.name_len as usize;
    buf[OFF_NLEN] = account.name_len;
    buf[OFF_NAME..OFF_NAME + n].copy_from_slice(&account.name[..n]);
    buf[OFF_SALT..OFF_SALT + 16].copy_from_slice(&account.salt);
    buf[OFF_HASH..OFF_HASH + 32].copy_from_slice(&account.hash);
    if account.totp_enabled {
        buf[OFF_TOTP_ON] = 1;
        buf[OFF_TOTP..OFF_TOTP + totp::SECRET_LEN].copy_from_slice(&account.totp_secret);
    }
    buf[OFF_IDLE..OFF_IDLE + 2].copy_from_slice(&account.idle_timeout_mins.to_le_bytes());
    buf[OFF_MAX..OFF_MAX + 2].copy_from_slice(&account.max_session_mins.to_le_bytes());
    let sum = checksum(&buf[..CHECK_OFF]);
    buf[CHECK_OFF..CHECK_OFF + 4].copy_from_slice(&sum.to_le_bytes());
    true
}

/// `None` when the magic, version, checksum, or name is wrong.
///
/// A `None` at boot reopens the lab latch, so the version 2 fields add
/// no new refusal: a zero or unusable policy falls back to the defaults
/// and any nonzero TOTP flag keeps TOTP on.
pub fn decode(buf: &[u8]) -> Option<Account> {
    if buf.len() < 512 || &buf[..8] != MAGIC || (buf[8] != VERSION && buf[8] != VERSION_V1) {
        return None;
    }
    let sum = u32::from_le_bytes(buf[CHECK_OFF..CHECK_OFF + 4].try_into().ok()?);
    if sum != checksum(&buf[..CHECK_OFF]) {
        return None;
    }
    let name_len = buf[OFF_NLEN];
    if name_len as usize > NAME_MAX || name_len == 0 {
        return None;
    }
    let n = name_len as usize;
    let mut name = [0u8; NAME_MAX];
    name[..n].copy_from_slice(&buf[OFF_NAME..OFF_NAME + n]);
    if buf[OFF_NAME + n..OFF_SALT].iter().any(|&b| b != 0) {
        return None;
    }
    let mut account = Account {
        name,
        name_len,
        salt: buf[OFF_SALT..OFF_SALT + 16].try_into().ok()?,
        hash: buf[OFF_HASH..OFF_HASH + 32].try_into().ok()?,
        idle_timeout_mins: IDLE_DEFAULT_MINS,
        max_session_mins: MAX_DEFAULT_MINS,
        totp_enabled: false,
        totp_secret: [0; totp::SECRET_LEN],
    };
    if buf[8] == VERSION {
        let field = |off: usize, default: u16| match u16::from_le_bytes([buf[off], buf[off + 1]]) {
            0 => default,
            v => v,
        };
        let idle = field(OFF_IDLE, IDLE_DEFAULT_MINS);
        let max = field(OFF_MAX, MAX_DEFAULT_MINS);
        if policy_ok(idle, max) {
            account.idle_timeout_mins = idle;
            account.max_session_mins = max;
        }
        if buf[OFF_TOTP_ON] != 0 {
            account.totp_enabled = true;
            account
                .totp_secret
                .copy_from_slice(&buf[OFF_TOTP..OFF_TOTP + totp::SECRET_LEN]);
        }
    }
    if account_ok(&account) {
        Some(account)
    } else {
        None
    }
}

fn account_ok(account: &Account) -> bool {
    let n = account.name_len as usize;
    n > 0 && n <= NAME_MAX && name_ok(&account.name[..n]) && account.hash.iter().any(|&b| b != 0)
}

fn name_ok(name: &[u8]) -> bool {
    if name.is_empty() || name.len() > NAME_MAX {
        return false;
    }
    name.iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
        && name[0] != b'.'
        && name[0] != b'-'
}

pub fn password_ok(password: &str) -> bool {
    let n = password.len();
    (PASS_MIN..=PASS_MAX).contains(&n)
        && password
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'/' && b != b'\\')
}

fn checksum(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0u32, |a, b| a.wrapping_add(u32::from(*b)))
}

/// ADR-021 E7 roles. Higher values include the rights of lower ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Auditor = 1,
    Operator = 2,
    Admin = 3,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Auditor => "auditor",
            Role::Operator => "operator",
            Role::Admin => "admin",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auditor" => Some(Role::Auditor),
            "operator" => Some(Role::Operator),
            "admin" => Some(Role::Admin),
            _ => None,
        }
    }

    pub fn parse_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Role::Auditor),
            2 => Some(Role::Operator),
            3 => Some(Role::Admin),
            _ => None,
        }
    }
}

/// Signed-in caller. Bring-up and the ESP token are Admin and not primary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Principal {
    pub name: [u8; NAME_MAX],
    pub name_len: u8,
    pub role: Role,
    pub is_primary: bool,
}

impl Principal {
    pub fn name_str(&self) -> &str {
        let n = (self.name_len as usize).min(NAME_MAX);
        core::str::from_utf8(&self.name[..n]).unwrap_or("")
    }

    fn from_parts(name: &str, role: Role, is_primary: bool) -> Self {
        let mut buf = [0u8; NAME_MAX];
        let n = name.len().min(NAME_MAX);
        buf[..n].copy_from_slice(&name.as_bytes()[..n]);
        Self {
            name: buf,
            name_len: n as u8,
            role,
            is_primary,
        }
    }

    pub fn bringup() -> Self {
        Self::from_parts("bring-up", Role::Admin, false)
    }
}

#[derive(Clone, Copy)]
struct Session {
    active: bool,
    token: [u8; SESSION_LEN],
    created_s: u64,
    last_seen_s: u64,
    name: [u8; NAME_MAX],
    name_len: u8,
    role: Role,
    is_primary: bool,
}

impl Session {
    const FREE: Self = Self {
        active: false,
        token: [0; SESSION_LEN],
        created_s: 0,
        last_seen_s: 0,
        name: [0; NAME_MAX],
        name_len: 0,
        role: Role::Auditor,
        is_primary: false,
    };

    fn revoke(&mut self) {
        volatile_zero(&mut self.token);
        volatile_zero(&mut self.name);
        *self = Self::FREE;
    }

    fn principal(&self) -> Principal {
        Principal {
            name: self.name,
            name_len: self.name_len,
            role: self.role,
            is_primary: self.is_primary,
        }
    }
}

struct State {
    account: Option<Account>,
    sessions: [Session; SESSION_CAP],
    fail_count: u8,
    last_fail_s: u64,
    locked_until_s: u64,
    last_totp_step: u64,
    pending_totp: [u8; totp::SECRET_LEN],
    pending_on: bool,
    dirty: [u8; 512],
    dirty_on: bool,
    dirty_gen: u32,
    #[cfg(test)]
    clock: TestClock,
}

/// Per-thread clocks and COM2 capture for host tests.
#[cfg(test)]
struct TestClock {
    mono: u64,
    /// `None` reads the real host clock.
    wall: Option<Option<u64>>,
    log: Vec<String>,
}

impl State {
    const fn empty() -> Self {
        Self {
            account: None,
            sessions: [Session::FREE; SESSION_CAP],
            fail_count: 0,
            last_fail_s: 0,
            locked_until_s: 0,
            last_totp_step: 0,
            pending_totp: [0; totp::SECRET_LEN],
            pending_on: false,
            dirty: [0; 512],
            dirty_on: false,
            dirty_gen: 0,
            #[cfg(test)]
            clock: TestClock {
                mono: 1000,
                wall: None,
                log: Vec::new(),
            },
        }
    }

    fn policy(&self) -> (u16, u16) {
        match &self.account {
            Some(a) => (a.idle_timeout_mins, a.max_session_mins),
            None => (IDLE_DEFAULT_MINS, MAX_DEFAULT_MINS),
        }
    }

    /// Revoke every expired session. Returns how many ended.
    fn sweep(&mut self, now: u64) -> u8 {
        let (idle, max) = self.policy();
        let (idle_s, max_s) = (u64::from(idle) * 60, u64::from(max) * 60);
        let mut ended = 0;
        for s in self.sessions.iter_mut() {
            if s.active
                && (now.saturating_sub(s.last_seen_s) >= idle_s
                    || now.saturating_sub(s.created_s) >= max_s)
            {
                s.revoke();
                ended += 1;
            }
        }
        ended
    }

    /// Slot holding `token`. Every slot is compared.
    fn find(&self, token: &[u8; SESSION_LEN]) -> Option<usize> {
        let mut found = None;
        for (i, s) in self.sessions.iter().enumerate() {
            if ct_eq(token, &s.token) & s.active {
                found = Some(i);
            }
        }
        found
    }

    fn active(&self) -> u8 {
        self.sessions.iter().filter(|s| s.active).count() as u8
    }

    fn revoke_all(&mut self) -> u8 {
        let n = self.active();
        for s in self.sessions.iter_mut() {
            s.revoke();
        }
        n
    }

    fn clear_pending(&mut self) {
        volatile_zero(&mut self.pending_totp);
        self.pending_on = false;
    }

    fn retry_after(&self, now: u64) -> u64 {
        if now < self.locked_until_s {
            self.locked_until_s - now
        } else {
            0
        }
    }

    fn clear_failures(&mut self) {
        self.fail_count = 0;
        self.locked_until_s = 0;
    }

    /// Count one failure. True when this one starts a lockout.
    fn note_failure(&mut self, now: u64) -> bool {
        if self.fail_count > 0 && now.saturating_sub(self.last_fail_s) > LOCKOUT_SECS {
            self.fail_count = 0;
        }
        self.last_fail_s = now;
        self.fail_count = self.fail_count.saturating_add(1);
        if self.fail_count >= LOCKOUT_THRESHOLD {
            self.locked_until_s = now.saturating_add(LOCKOUT_SECS);
            self.fail_count = 0;
            true
        } else {
            false
        }
    }

    /// Spend a TOTP step. False when another request spent it first.
    fn spend_step(&mut self, step: u64) -> bool {
        if step <= self.last_totp_step {
            return false;
        }
        self.last_totp_step = step;
        true
    }
}

// Firmware is one thread. Host tests run in parallel, so each test thread
// keeps its own account. A Save on one thread must not refuse the lab
// latch on another.
struct Cell(core::cell::UnsafeCell<State>);
// SAFETY: exclusive access is `STATE_LOCK` on firmware. Tests use a
// thread-local instead of this cell.
// KANI-TARGET: host encode/decode, not this cell.
unsafe impl Sync for Cell {}

#[cfg(not(test))]
static STATE: Cell = Cell(core::cell::UnsafeCell::new(State::empty()));
#[cfg(not(test))]
static STATE_LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    static TEST_STATE: std::cell::RefCell<State> = std::cell::RefCell::new(State::empty());
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    #[cfg(test)]
    {
        TEST_STATE.with(|s| f(&mut s.borrow_mut()))
    }
    #[cfg(not(test))]
    {
        while STATE_LOCK.swap(true, core::sync::atomic::Ordering::Acquire) {
            core::hint::spin_loop();
        }
        // SAFETY: lock held. The cell is not shared outside this lock.
        // KANI-TARGET: host encode/decode, not this cell.
        let out = unsafe { f(&mut *STATE.0.get()) };
        STATE_LOCK.store(false, core::sync::atomic::Ordering::Release);
        out
    }
}

/// Monotonic seconds from the host TSC (ADR-025 rate, 2.1 GHz when
/// calibration failed).
fn mono_secs() -> u64 {
    #[cfg(test)]
    {
        with_state(|s| s.clock.mono)
    }
    #[cfg(not(test))]
    {
        let hz = crate::boot::raynu_f_flag::tsc_hz();
        let tsc_hz = if hz < 1_000_000 { 2_100_000_000 } else { hz };
        crate::arch::cpu::rdtsc() / tsc_hz
    }
}

fn wall_secs() -> Option<u64> {
    #[cfg(test)]
    if let Some(wall) = with_state(|s| s.clock.wall) {
        return wall;
    }
    crate::mgmt::host_clock::wall_unix_now()
}

/// One E10 line on COM2. Callers pass fixed text only, outside the lock.
fn log_e10(line: &str) {
    #[cfg(test)]
    with_state(|s| s.clock.log.push(line.into()));
    #[cfg(not(test))]
    crate::boot::serial::write_line_nowait(line);
}

/// Run `f` after sweeping expired sessions.
fn with_swept<R>(f: impl FnOnce(&mut State, u64) -> R) -> R {
    let now = mono_secs();
    let (ended, out) = with_state(|s| {
        let ended = s.sweep(now);
        (ended, f(s, now))
    });
    if ended > 0 {
        log_e10("boot: E10 session expired");
    }
    out
}

/// True once a sector or a Save has installed an account.
pub fn account_armed() -> bool {
    with_state(|s| s.account.is_some())
}

/// Install a decoded sector. A bad image leaves the latch in place.
pub fn restore(buf: &[u8]) -> bool {
    let account = decode(buf);
    with_state(|s| {
        s.account = account;
        s.revoke_all();
        s.clear_pending();
        s.last_totp_step = 0;
    });
    account.is_some()
}

/// Bearer matches a live session. A match restarts its idle timer.
/// The password itself is not a bearer. The lab latch is not a bearer
/// once an account is armed.
pub fn session_matches(token: &str) -> bool {
    session_principal(token, true).is_some()
}

/// [`session_matches`] for background polls. Expired sessions are still
/// swept, and a match leaves the idle timer alone.
pub fn session_matches_passive(token: &str) -> bool {
    session_principal(token, false).is_some()
}

/// Live session principal. `touch` restarts the idle timer.
pub fn session_principal(token: &str, touch: bool) -> Option<Principal> {
    let got = hex_decode_16(token)?;
    with_swept(|s, now| match s.find(&got) {
        Some(i) => {
            if touch {
                s.sessions[i].last_seen_s = now;
            }
            Some(s.sessions[i].principal())
        }
        None => None,
    })
}

/// Primary admin name when an account is saved.
pub fn primary_name() -> Option<([u8; NAME_MAX], u8)> {
    with_state(|s| s.account.map(|a| (a.name, a.name_len)))
}

pub fn session_is_primary(token: &str) -> bool {
    session_principal(token, false).is_some_and(|p| p.is_primary)
}

/// End every session whose principal name equals `name`.
pub fn revoke_username(name: &str) -> u8 {
    with_swept(|s, _| {
        let mut n = 0u8;
        for sess in s.sessions.iter_mut() {
            if sess.active && sess.principal().name_str() == name {
                sess.revoke();
                n = n.saturating_add(1);
            }
        }
        n
    })
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut d = 0u8;
    for i in 0..a.len() {
        d |= a[i] ^ b[i];
    }
    core::hint::black_box(d) == 0
}

fn fresh_salt() -> Option<[u8; 16]> {
    let mut salt = [0u8; 16];
    if crate::mgmt::csprng::fill(&mut salt) {
        Some(salt)
    } else {
        None
    }
}

/// Take the first free slot, or evict the least recently used one.
/// `exclusive` revokes every other session in the same step.
fn issue_session(exclusive: bool, principal: Principal) -> Option<[u8; 16]> {
    let mut token = [0u8; SESSION_LEN];
    if !crate::mgmt::csprng::fill(&mut token) {
        return None;
    }
    with_swept(|s, now| {
        if exclusive {
            s.revoke_all();
            s.clear_pending();
        }
        let slot = match s.sessions.iter().position(|x| !x.active) {
            Some(i) => i,
            None => {
                let mut lru = 0;
                for i in 1..SESSION_CAP {
                    let (a, b) = (&s.sessions[i], &s.sessions[lru]);
                    if (a.last_seen_s, a.created_s) < (b.last_seen_s, b.created_s) {
                        lru = i;
                    }
                }
                lru
            }
        };
        s.sessions[slot] = Session {
            active: true,
            token,
            created_s: now,
            last_seen_s: now,
            name: principal.name,
            name_len: principal.name_len,
            role: principal.role,
            is_primary: principal.is_primary,
        };
    });
    Some(token)
}

fn stage(account: &Account) -> bool {
    let mut buf = [0u8; 512];
    if !encode(account, &mut buf) {
        return false;
    }
    with_state(|s| {
        s.dirty = buf;
        s.dirty_gen = s.dirty_gen.wrapping_add(1);
        s.dirty_on = true;
        s.account = Some(*account);
    });
    volatile_zero(&mut buf);
    true
}

fn persist(account: &Account) -> bool {
    if !stage(account) {
        return false;
    }
    crate::mgmt::megaraid::flush_operator();
    true
}

/// Staged sector for one WRITE(16). `None` when the page has not saved.
pub fn copy_dirty() -> Option<(u32, [u8; 512])> {
    with_state(|s| {
        if s.dirty_on {
            Some((s.dirty_gen, s.dirty))
        } else {
            None
        }
    })
}

pub fn ack_dirty(gen: u32) {
    with_state(|s| {
        if s.dirty_gen == gen {
            s.dirty_on = false;
            volatile_zero(&mut s.dirty);
        }
    });
}

/// REST answer. The body is owned so the HTTP codec can copy it out.
pub enum OperatorHttp {
    NotMine,
    Unauthorized,
    Forbidden {
        role: Role,
        required: Role,
    },
    Bad,
    Json {
        status: u16,
        len: usize,
        body: [u8; 256],
    },
}

const E10_PATHS: [&str; 6] = [
    "/auth/logout",
    "/auth/logout/all",
    "/auth/session-policy",
    "/auth/totp/enroll",
    "/auth/totp/confirm",
    "/auth/totp/disable",
];

/// `GET /auth/operator` needs no bearer. `POST /auth/login` checks the
/// password. `POST /auth/operator` saves a new account: the lab latch
/// is enough when none is saved, and the session is required after that.
/// The E10 routes need a bearer and a saved account.
pub fn operator_rest(
    method: RestMethod,
    path: &str,
    token: Option<&str>,
    body: &str,
) -> OperatorHttp {
    let e10 = E10_PATHS.contains(&path);
    if !e10 && path != "/auth/operator" && path != "/auth/login" {
        return OperatorHttp::NotMine;
    }
    if path == "/auth/operator" && matches!(method, RestMethod::Get) {
        return status_json(200, None);
    }
    if !matches!(method, RestMethod::Post) {
        return OperatorHttp::Bad;
    }
    if path == "/auth/login" {
        return login(body);
    }
    let Some(principal) = crate::mgmt::api::auth_principal(token) else {
        return OperatorHttp::Unauthorized;
    };
    let current = with_state(|s| s.account);
    if e10 {
        let min = if path == "/auth/logout" {
            Role::Auditor
        } else {
            Role::Admin
        };
        if principal.role < min {
            return OperatorHttp::Forbidden {
                role: principal.role,
                required: min,
            };
        }
        let Some(account) = current else {
            return refuse(409, "no_account");
        };
        if matches!(
            path,
            "/auth/totp/enroll" | "/auth/totp/confirm" | "/auth/totp/disable"
        ) && !principal.is_primary
        {
            return refuse(403, "primary_only");
        }
        return match path {
            "/auth/logout" => logout(token.unwrap_or("")),
            "/auth/logout/all" => revoked(with_swept(|s, _| s.revoke_all())),
            "/auth/session-policy" => set_policy(account, body),
            "/auth/totp/enroll" => totp_enroll(&account),
            "/auth/totp/confirm" => totp_confirm(account, body),
            _ => totp_disable(account, body),
        };
    }
    if principal.role < Role::Admin {
        return OperatorHttp::Forbidden {
            role: principal.role,
            required: Role::Admin,
        };
    }
    if current.is_some() && !principal.is_primary {
        return refuse(403, "primary_only");
    }
    let Some((name, password)) = split_body(body) else {
        return OperatorHttp::Bad;
    };
    if !password_ok(password) || !name_ok(name.as_bytes()) {
        return OperatorHttp::Bad;
    }
    let same_primary = current.is_some_and(|a| a.name_str() == name);
    if !same_primary && crate::mgmt::rbac::lookup_role(name).is_some() {
        return refuse(409, "user_exists");
    }
    let Some(salt) = fresh_salt() else {
        return OperatorHttp::Bad;
    };
    let mut name_buf = [0u8; NAME_MAX];
    name_buf[..name.len()].copy_from_slice(name.as_bytes());
    // A password change keeps the session policy and the second factor.
    let mut account = current.unwrap_or(Account {
        name: name_buf,
        name_len: 0,
        salt,
        hash: [0; 32],
        idle_timeout_mins: IDLE_DEFAULT_MINS,
        max_session_mins: MAX_DEFAULT_MINS,
        totp_enabled: false,
        totp_secret: [0; totp::SECRET_LEN],
    });
    account.name = name_buf;
    account.name_len = name.len() as u8;
    account.salt = salt;
    account.hash = password_hash(&salt, password);
    if !stage(&account) {
        return OperatorHttp::Bad;
    }
    crate::mgmt::megaraid::flush_operator();
    crate::audit_log!(crate::audit::AuditEvent::OperatorAccountSet {
        name_len: account.name_len,
    });
    let principal = Principal::from_parts(account.name_str(), Role::Admin, true);
    let Some(session) = issue_session(true, principal) else {
        with_state(|s| s.revoke_all());
        return OperatorHttp::Bad;
    };
    status_json(200, Some(session))
}

fn locked_now() -> Option<OperatorHttp> {
    let now = mono_secs();
    match with_state(|s| s.retry_after(now)) {
        0 => None,
        secs => Some(locked(secs)),
    }
}

fn locked(secs: u64) -> OperatorHttp {
    json(429, |w| {
        w.s("{\"ok\":false,\"reason\":\"locked\",\"retry_after\":");
        w.num(secs);
        w.s("}");
    })
}

/// Count a failed credential check. `otherwise` is the answer below
/// the threshold.
fn failed(otherwise: OperatorHttp) -> OperatorHttp {
    let now = mono_secs();
    if with_state(|s| s.note_failure(now)) {
        log_e10("boot: E10 auth lockout secs=300");
        locked(LOCKOUT_SECS)
    } else {
        otherwise
    }
}

/// Check and spend one code for the enabled secret.
fn check_totp(account: &Account, unix: u64, code: &str) -> bool {
    let last = with_state(|s| s.last_totp_step);
    match totp::verify_totp(&account.totp_secret, unix, code, last) {
        Some(step) => with_state(|s| s.spend_step(step)),
        None => false,
    }
}

fn login(body: &str) -> OperatorHttp {
    if let Some(reply) = locked_now() {
        return reply;
    }
    let Some((name, password, code)) = split_login(body) else {
        return OperatorHttp::Bad;
    };
    let Some(account) = with_state(|s| s.account) else {
        return OperatorHttp::Unauthorized;
    };
    if account.name_str() == name {
        let pass_ok = password_matches(&account, password);
        if !pass_ok {
            return failed(OperatorHttp::Unauthorized);
        }
        if account.totp_enabled {
            let Some(unix) = wall_secs() else {
                return refuse(503, "clock_unsynced");
            };
            if code.is_empty() {
                return refuse(401, "totp_required");
            }
            if !check_totp(&account, unix, code) {
                return failed(refuse(401, "bad_totp"));
            }
        }
        with_state(|s| s.clear_failures());
        let principal = Principal::from_parts(account.name_str(), Role::Admin, true);
        let Some(session) = issue_session(false, principal) else {
            return OperatorHttp::Bad;
        };
        return status_json(200, Some(session));
    }
    match crate::mgmt::rbac::verify(name, password) {
        Some(role) => {
            with_state(|s| s.clear_failures());
            let principal = Principal::from_parts(name, role, false);
            let Some(session) = issue_session(false, principal) else {
                return OperatorHttp::Bad;
            };
            status_json(200, Some(session))
        }
        None => failed(OperatorHttp::Unauthorized),
    }
}

fn revoked(n: u8) -> OperatorHttp {
    json(200, |w| {
        w.s("{\"ok\":true,\"revoked\":");
        w.num(u64::from(n));
        w.s("}");
    })
}

fn logout(token: &str) -> OperatorHttp {
    let Some(got) = hex_decode_16(token) else {
        return OperatorHttp::Unauthorized;
    };
    let done = with_swept(|s, _| match s.find(&got) {
        Some(i) => {
            s.sessions[i].revoke();
            true
        }
        None => false,
    });
    if done {
        revoked(1)
    } else {
        OperatorHttp::Unauthorized
    }
}

fn set_policy(mut account: Account, body: &str) -> OperatorHttp {
    let Some(f) = parse_fields(body, &["idle_mins", "max_mins"], false) else {
        return OperatorHttp::Bad;
    };
    let (Some(idle), Some(max)) = (f.int(0), f.int(1)) else {
        return OperatorHttp::Bad;
    };
    if !policy_ok(idle, max) {
        return refuse(400, "bad_policy");
    }
    account.idle_timeout_mins = idle;
    account.max_session_mins = max;
    if !persist(&account) {
        return OperatorHttp::Bad;
    }
    json(200, |w| {
        w.s("{\"ok\":true,\"idle_mins\":");
        w.num(u64::from(idle));
        w.s(",\"max_mins\":");
        w.num(u64::from(max));
        w.s("}");
    })
}

fn totp_enroll(account: &Account) -> OperatorHttp {
    if wall_secs().is_none() {
        return refuse(409, "clock_unsynced");
    }
    // Replacing a live secret with only a bearer would skip the password
    // and code that `/auth/totp/disable` demands.
    if account.totp_enabled {
        return refuse(409, "totp_enabled");
    }
    let mut secret = [0u8; totp::SECRET_LEN];
    if !crate::mgmt::csprng::fill(&mut secret) {
        return OperatorHttp::Bad;
    }
    with_state(|s| {
        s.pending_totp = secret;
        s.pending_on = true;
    });
    let mut b32 = [0u8; totp::B32_LEN];
    let n = totp::base32_encode(&secret, &mut b32).unwrap_or(0);
    let text = core::str::from_utf8(&b32[..n]).unwrap_or("");
    let reply = json(200, |w| {
        w.s("{\"ok\":true,\"secret\":\"");
        w.s(text);
        w.s("\",\"uri\":\"otpauth://totp/RayNu-V:");
        w.s(account.name_str());
        w.s("?secret=");
        w.s(text);
        w.s("&issuer=RayNu-V\",\"period\":30,\"digits\":6}");
    });
    volatile_zero(&mut secret);
    volatile_zero(&mut b32);
    reply
}

fn totp_confirm(mut account: Account, body: &str) -> OperatorHttp {
    let raw = body.trim();
    let fields;
    let code = if raw.starts_with('{') {
        fields = match parse_fields(raw, &["code"], true) {
            Some(f) => f,
            None => return OperatorHttp::Bad,
        };
        match fields.text(0) {
            Some(c) => c,
            None => return OperatorHttp::Bad,
        }
    } else if !raw.is_empty() && raw.len() <= CODE_LINE_MAX {
        raw
    } else {
        return OperatorHttp::Bad;
    };
    let Some(unix) = wall_secs() else {
        return refuse(409, "clock_unsynced");
    };
    let Some(mut pending) = with_state(|s| s.pending_on.then_some(s.pending_totp)) else {
        return refuse(409, "no_pending");
    };
    let step = totp::verify_totp(&pending, unix, code, 0);
    let Some(step) = step else {
        volatile_zero(&mut pending);
        return refuse(401, "bad_code");
    };
    account.totp_secret = pending;
    account.totp_enabled = true;
    volatile_zero(&mut pending);
    if !persist(&account) {
        return OperatorHttp::Bad;
    }
    with_state(|s| {
        s.last_totp_step = step;
        s.clear_pending();
    });
    log_e10("boot: E10 totp enabled");
    json(200, |w| w.s("{\"ok\":true,\"totp\":true}"))
}

/// Failures here share the login lockout, so a stolen session cannot
/// guess the password or the code without limit.
fn totp_disable(mut account: Account, body: &str) -> OperatorHttp {
    if let Some(reply) = locked_now() {
        return reply;
    }
    let Some(mut f) = parse_fields(body, &["password", "code"], true) else {
        return OperatorHttp::Bad;
    };
    let reply = (|| {
        let Some(password) = f.text(0) else {
            return OperatorHttp::Bad;
        };
        if !password_matches(&account, password) {
            return failed(refuse(401, "bad_password"));
        }
        if account.totp_enabled {
            let Some(unix) = wall_secs() else {
                return refuse(503, "clock_unsynced");
            };
            let code = f.text(1).unwrap_or("");
            if code.is_empty() {
                return refuse(401, "totp_required");
            }
            if !check_totp(&account, unix, code) {
                return failed(refuse(401, "bad_totp"));
            }
        }
        volatile_zero(&mut account.totp_secret);
        account.totp_enabled = false;
        if !persist(&account) {
            return OperatorHttp::Bad;
        }
        with_state(|s| {
            s.clear_pending();
            s.clear_failures();
            s.last_totp_step = 0;
        });
        log_e10("boot: E10 totp disabled");
        json(200, |w| w.s("{\"ok\":true,\"totp\":false}"))
    })();
    for v in f.vals.iter_mut() {
        volatile_zero(v);
    }
    reply
}

fn password_matches(account: &Account, password: &str) -> bool {
    if !password_ok(password) {
        return false;
    }
    let got = password_hash(&account.salt, password);
    ct_eq(&got, &account.hash)
}

fn split_body(body: &str) -> Option<(&str, &str)> {
    let body = body.trim_end_matches(['\r', '\n', ' ']);
    if body.len() > NAME_MAX + 1 + PASS_MAX {
        return None;
    }
    let (name, password) = body.split_once('\n')?;
    let name = name.trim_end_matches('\r');
    let password = password.trim_end_matches('\r');
    if name.is_empty() || password.is_empty() || password.contains('\n') {
        return None;
    }
    Some((name, password))
}

/// `<name>\n<password>` or `<name>\n<password>\n<code>`. The code is
/// empty when absent.
fn split_login(body: &str) -> Option<(&str, &str, &str)> {
    let trimmed = body.trim_end_matches(['\r', '\n', ' ']);
    let mut parts = trimmed.splitn(3, '\n');
    let (Some(name), Some(password), Some(code)) = (parts.next(), parts.next(), parts.next())
    else {
        let (name, password) = split_body(body)?;
        return Some((name, password, ""));
    };
    if code.len() > CODE_LINE_MAX || code.contains('\n') {
        return None;
    }
    let (name, password) = split_body(&trimmed[..name.len() + 1 + password.len()])?;
    Some((name, password, code))
}

/// Up to two decoded members of one flat JSON object.
struct Fields {
    vals: [[u8; FIELD_MAX]; 2],
    lens: [Option<usize>; 2],
}

impl Fields {
    fn text(&self, i: usize) -> Option<&str> {
        core::str::from_utf8(&self.vals[i][..self.lens[i]?]).ok()
    }

    fn int(&self, i: usize) -> Option<u16> {
        self.text(i)?.parse().ok()
    }
}

struct Cursor<'a> {
    b: &'a [u8],
    i: usize,
}

impl Cursor<'_> {
    fn peek(&mut self) -> Option<u8> {
        while matches!(self.b.get(self.i), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.i += 1;
        }
        self.b.get(self.i).copied()
    }

    fn eat(&mut self, c: u8) -> Option<()> {
        (self.peek()? == c).then(|| self.i += 1)
    }

    fn next(&mut self) -> Option<u8> {
        let c = *self.b.get(self.i)?;
        self.i += 1;
        Some(c)
    }

    /// A JSON string. Escapes decode to ASCII only, which covers every
    /// valid password and code.
    fn string(&mut self, out: &mut [u8]) -> Option<usize> {
        self.eat(b'"')?;
        let mut n = 0;
        loop {
            let c = match self.next()? {
                b'"' => return Some(n),
                b'\\' => match self.next()? {
                    e @ (b'"' | b'\\' | b'/') => e,
                    b'u' => {
                        let mut v = 0u16;
                        for _ in 0..4 {
                            v = (v << 4) | u16::from(hex_val(self.next()?)?);
                        }
                        if v > 0x7f {
                            return None;
                        }
                        v as u8
                    }
                    _ => return None,
                },
                0..=0x1f => return None,
                c => c,
            };
            *out.get_mut(n)? = c;
            n += 1;
        }
    }

    /// A non-negative JSON integer.
    fn integer(&mut self, out: &mut [u8]) -> Option<usize> {
        self.peek()?;
        let start = self.i;
        while self.b.get(self.i).is_some_and(u8::is_ascii_digit) {
            self.i += 1;
        }
        let digits = &self.b[start..self.i];
        if digits.is_empty() || (digits.len() > 1 && digits[0] == b'0') {
            return None;
        }
        out.get_mut(..digits.len())?.copy_from_slice(digits);
        Some(digits.len())
    }
}

/// Strict flat object. Unknown or repeated keys, wrong types and
/// trailing bytes are refused. Every value is a string when `strings`,
/// otherwise an integer.
fn parse_fields(body: &str, keys: &[&str], strings: bool) -> Option<Fields> {
    if body.len() > JSON_MAX {
        return None;
    }
    let mut f = Fields {
        vals: [[0; FIELD_MAX]; 2],
        lens: [None; 2],
    };
    let mut c = Cursor {
        b: body.as_bytes(),
        i: 0,
    };
    c.eat(b'{')?;
    if c.eat(b'}').is_none() {
        loop {
            let mut key = [0u8; 16];
            let n = c.string(&mut key)?;
            let slot = keys.iter().position(|k| k.as_bytes() == &key[..n])?;
            if f.lens[slot].is_some() {
                return None;
            }
            c.eat(b':')?;
            let len = if strings {
                c.string(&mut f.vals[slot])?
            } else {
                c.integer(&mut f.vals[slot])?
            };
            f.lens[slot] = Some(len);
            if c.eat(b',').is_none() {
                c.eat(b'}')?;
                break;
            }
        }
    }
    c.peek().is_none().then_some(f)
}

fn json(status: u16, fill: impl FnOnce(&mut JsonBuf)) -> OperatorHttp {
    let mut body = [0u8; 256];
    let mut w = JsonBuf::new(&mut body);
    fill(&mut w);
    if !w.fit {
        return OperatorHttp::Bad;
    }
    let len = w.n;
    OperatorHttp::Json { status, len, body }
}

fn refuse(status: u16, reason: &str) -> OperatorHttp {
    json(status, |w| {
        w.s("{\"ok\":false,\"reason\":\"");
        w.s(reason);
        w.s("\"}");
    })
}

fn status_json(status: u16, session: Option<[u8; SESSION_LEN]>) -> OperatorHttp {
    let mut body = [0u8; 256];
    let len = status_body(&mut body, session);
    OperatorHttp::Json { status, len, body }
}

/// The `GET /auth/operator` object, plus `token` when `session` is given.
/// Zero when `buf` is too small. The Overview poll embeds the tokenless
/// form (`/host/overview`). This route is public: no salt, hash or
/// TOTP secret is written.
pub fn status_body(buf: &mut [u8], session: Option<[u8; SESSION_LEN]>) -> usize {
    let mut w = JsonBuf::new(buf);
    with_swept(|s, now| {
        w.s("{\"ok\":true,\"set\":");
        match &s.account {
            None => w.s("false"),
            Some(account) => {
                w.s("true,\"name\":\"");
                w.s(account.name_str());
                w.s("\"");
            }
        }
        let (idle, max) = s.policy();
        let retry = s.retry_after(now);
        w.s(",\"totp\":");
        w.flag(s.account.as_ref().is_some_and(|a| a.totp_enabled));
        w.s(",\"sessions\":");
        w.num(u64::from(s.active()));
        w.s(",\"idle_mins\":");
        w.num(u64::from(idle));
        w.s(",\"max_mins\":");
        w.num(u64::from(max));
        w.s(",\"locked\":");
        w.flag(retry > 0);
        w.s(",\"retry_after\":");
        w.num(retry);
    });
    if let Some(token) = session {
        w.s(",\"token\":\"");
        w.hex(&token);
        w.s("\"");
    }
    w.s("}");
    if w.fit {
        w.n
    } else {
        0
    }
}

fn hex_decode_16(s: &str) -> Option<[u8; 16]> {
    if s.len() != SESSION_LEN * 2 {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = [0u8; 16];
    for i in 0..SESSION_LEN {
        let hi = hex_val(bytes[i * 2])?;
        let lo = hex_val(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

struct JsonBuf<'a> {
    b: &'a mut [u8],
    n: usize,
    fit: bool,
}

impl<'a> JsonBuf<'a> {
    fn new(b: &'a mut [u8]) -> Self {
        Self { b, n: 0, fit: true }
    }

    fn s(&mut self, t: &str) {
        let bytes = t.as_bytes();
        let room = self.b.len().saturating_sub(self.n);
        let take = bytes.len().min(room);
        if take < bytes.len() {
            self.fit = false;
        }
        self.b[self.n..self.n + take].copy_from_slice(&bytes[..take]);
        self.n += take;
    }

    fn num(&mut self, v: u64) {
        let mut tmp = [0u8; 20];
        self.s(crate::boot::raynu_f_flag::fmt_dec(v, &mut tmp));
    }

    fn flag(&mut self, on: bool) {
        self.s(if on { "true" } else { "false" });
    }

    fn hex(&mut self, bytes: &[u8]) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for b in bytes {
            let pair = [HEX[(b >> 4) as usize], HEX[(b & 0xf) as usize]];
            let s = core::str::from_utf8(&pair).unwrap_or("00");
            self.s(s);
        }
    }
}

/// Host package: the sector, the page, and the latch rule are in tree.
/// Host tests do not print an iron marker and do not mark the row lived.
pub fn prop_operator() -> bool {
    let http = include_str!("http.rs");
    let mega = include_str!("megaraid.rs");
    let coexist = include_str!("host_nic_coexist.rs");
    let wait = include_str!("perc_boot_choice.rs");
    let html = include_str!("../assets/webui.html");
    let api = include_str!("api.rs");
    http.contains("operator_rest")
        && api.contains("operator::account_armed()")
        && api.contains("operator::session_principal")
        && mega.contains("fn perc_load_operator(")
        && mega.contains("fn flush_operator_uefi(")
        && mega.contains("perc_load_operator(")
        && mega.contains("boot: E6 operator")
        && coexist.contains("flush_operator()")
        && wait.contains("flush_operator()")
        && html.contains("id=\"btn-op-save\"")
        && html.contains("/auth/operator")
        && html.contains("/auth/login")
        && html.contains("function loadOp")
}

#[cfg(test)]
pub fn reset_for_test() {
    with_state(|s| *s = State::empty());
    crate::mgmt::rbac::reset_for_test();
}

#[cfg(test)]
pub fn advance_for_test(secs: u64) {
    with_state(|s| s.clock.mono += secs);
}

#[cfg(test)]
pub fn last_seen_for_test(token: &str) -> Option<u64> {
    let got = hex_decode_16(token)?;
    with_state(|s| s.find(&got).map(|i| s.sessions[i].last_seen_s))
}

#[cfg(test)]
pub fn logs_for_test() -> Vec<String> {
    with_state(|s| s.clock.log.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mgmt::api::{auth_allows, BRINGUP_AUTH_TOKEN};

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn sample(password: &str) -> Account {
        let salt = [7u8; 16];
        let mut name = [0u8; NAME_MAX];
        name[..6].copy_from_slice(b"vikkp1");
        Account {
            name,
            name_len: 6,
            salt,
            hash: password_hash(&salt, password),
            idle_timeout_mins: IDLE_DEFAULT_MINS,
            max_session_mins: MAX_DEFAULT_MINS,
            totp_enabled: false,
            totp_secret: [0; totp::SECRET_LEN],
        }
    }

    #[test]
    fn sector_round_trip_and_spare_lba() {
        let _g = lock();
        let account = sample("correct-horse");
        let mut buf = [0u8; 512];
        assert!(encode(&account, &mut buf));
        assert_eq!(decode(&buf), Some(account));
        buf[OFF_HASH] ^= 1;
        assert!(decode(&buf).is_none());
        assert!(!encode(
            &Account {
                name_len: 0,
                ..account
            },
            &mut [0u8; 512]
        ));
        let spare = crate::mgmt::megaraid::IRON_LD1_BYTES;
        let lba = operator_lba(spare).unwrap();
        let addr = crate::mgmt::host_addr::addr_lba(spare).unwrap();
        assert_eq!(lba, addr - 1);
        assert_ne!(lba, 0);
        assert!(operator_lba(crate::mgmt::megaraid::DATASTORE_TOO_SMALL_BYTES).is_none());
        assert!(prop_operator());
    }

    #[test]
    fn latch_works_until_save_then_only_the_session() {
        let _g = lock();
        reset_for_test();
        assert!(auth_allows(Some(BRINGUP_AUTH_TOKEN)));
        assert!(!account_armed());
        let open = operator_rest(RestMethod::Get, "/auth/operator", None, "");
        match open {
            OperatorHttp::Json { status, body, len } => {
                assert_eq!(status, 200);
                let s = core::str::from_utf8(&body[..len]).unwrap();
                assert!(s.contains("\"set\":false"));
                assert!(!s.contains("token"));
            }
            _ => panic!("status"),
        }
        assert!(matches!(
            operator_rest(
                RestMethod::Post,
                "/auth/operator",
                None,
                "vikkp1\ncorrect-horse"
            ),
            OperatorHttp::Unauthorized
        ));
        let saved = operator_rest(
            RestMethod::Post,
            "/auth/operator",
            Some(BRINGUP_AUTH_TOKEN),
            "vikkp1\ncorrect-horse",
        );
        let token_owned = match saved {
            OperatorHttp::Json { status, body, len } => {
                assert_eq!(status, 200);
                let s = core::str::from_utf8(&body[..len]).unwrap();
                assert!(s.contains("\"set\":true"));
                assert!(s.contains("\"name\":\"vikkp1\""));
                token_of(s)
            }
            _ => panic!("save"),
        };
        let token = token_owned.as_str();
        assert!(account_armed());
        assert!(!auth_allows(Some(BRINGUP_AUTH_TOKEN)));
        assert!(auth_allows(Some(token)));
        assert!(matches!(
            operator_rest(
                RestMethod::Post,
                "/auth/login",
                Some(BRINGUP_AUTH_TOKEN),
                "vikkp1\nwrong-password",
            ),
            OperatorHttp::Unauthorized
        ));
        let again = operator_rest(
            RestMethod::Post,
            "/auth/login",
            None,
            "vikkp1\ncorrect-horse",
        );
        let signed = match again {
            OperatorHttp::Json { status, body, len } => {
                assert_eq!(status, 200);
                token_of(core::str::from_utf8(&body[..len]).unwrap())
            }
            _ => panic!("login"),
        };
        assert!(auth_allows(Some(token)));
        assert!(auth_allows(Some(signed.as_str())));
        assert!(matches!(
            operator_rest(
                RestMethod::Post,
                "/auth/operator",
                Some(BRINGUP_AUTH_TOKEN),
                "vikkp1\nanother-pass",
            ),
            OperatorHttp::Unauthorized
        ));
        assert!(matches!(
            operator_rest(
                RestMethod::Post,
                "/auth/operator",
                Some(signed.as_str()),
                "nope\nshort",
            ),
            OperatorHttp::Bad
        ));
        let changed = operator_rest(
            RestMethod::Post,
            "/auth/operator",
            Some(signed.as_str()),
            "vikkp1\nanother-pass",
        );
        assert!(matches!(changed, OperatorHttp::Json { status: 200, .. }));
        assert!(!auth_allows(Some(token)));
        assert!(!auth_allows(Some(signed.as_str())));
        assert!(matches!(
            operator_rest(
                RestMethod::Post,
                "/auth/login",
                None,
                "vikkp1\ncorrect-horse"
            ),
            OperatorHttp::Unauthorized
        ));
        let sector = copy_dirty().unwrap().1;
        reset_for_test();
        assert!(auth_allows(Some(BRINGUP_AUTH_TOKEN)));
        assert!(restore(&sector));
        assert!(account_armed());
        assert!(!auth_allows(Some(BRINGUP_AUTH_TOKEN)));
        assert!(matches!(
            operator_rest(
                RestMethod::Post,
                "/auth/login",
                None,
                "vikkp1\nanother-pass"
            ),
            OperatorHttp::Json { status: 200, .. }
        ));
        reset_for_test();
        assert!(auth_allows(Some(BRINGUP_AUTH_TOKEN)));
    }

    fn token_of(json: &str) -> String {
        let rest = json.split("\"token\":\"").nth(1).unwrap();
        rest.split('"').next().unwrap().to_string()
    }
}

#[cfg(test)]
#[path = "operator_test.rs"]
mod operator_test;
