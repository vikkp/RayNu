//! ADR-021 E7. Local RBAC accounts saved on the spare.
//!
//! Pillar: [A]
//! Proven Core: **outside** (ADR-002)
//!
//! One 512-byte sector eight below the cloud-init seeds. Never LBA 0.
//! The primary operator account stays on `operator_lba` and is always
//! [`crate::mgmt::operator::Role::Admin`]. This table holds up to seven
//! additional accounts. Passwords are not stored: each record keeps a
//! salt and SHA-256 of salt followed by the password.
//!
//! Host tests do not print an iron marker and do not mark the row lived.

use crate::mgmt::api::RestMethod;
use crate::mgmt::csprng::volatile_zero;
use crate::mgmt::operator::{self, Role};

pub const MAGIC: &[u8; 8] = b"RAYNURBC";
const VERSION: u8 = 1;
pub const USER_CAP: usize = 7;
pub const NAME_MAX: usize = 16;
const REC_LEN: usize = 68;
const OFF_COUNT: usize = 9;
const OFF_REC: usize = 12;
const CHECK_OFF: usize = 508;
const JSON_MAX: usize = 512;
const BODY_CAP: usize = 1024;

const _: () = assert!(OFF_REC + USER_CAP * REC_LEN <= CHECK_OFF);
const _: () = assert!(1 + NAME_MAX + 1 + 1 + 1 + 16 + 32 == REC_LEN);

/// One extra local account. No password bytes.
#[derive(Clone, Copy)]
pub struct User {
    pub name: [u8; NAME_MAX],
    pub name_len: u8,
    pub role: Role,
    pub flags: u8,
    pub salt: [u8; 16],
    pub hash: [u8; 32],
}

impl User {
    const EMPTY: Self = Self {
        name: [0; NAME_MAX],
        name_len: 0,
        role: Role::Auditor,
        flags: 0,
        salt: [0; 16],
        hash: [0; 32],
    };

    pub fn name_str(&self) -> &str {
        let n = (self.name_len as usize).min(NAME_MAX);
        core::str::from_utf8(&self.name[..n]).unwrap_or("")
    }

    fn occupied(&self) -> bool {
        self.name_len > 0
    }

    fn scrub(&mut self) {
        volatile_zero(&mut self.name);
        volatile_zero(&mut self.salt);
        volatile_zero(&mut self.hash);
        *self = Self::EMPTY;
    }
}

/// LBA of the RBAC sector. Eight below the seeds, strictly inside
/// `HIGH_META_RESERVE`, never LBA 0. `None` outside valid VD sizes.
pub fn rbac_lba(spare_bytes: u64) -> Option<u64> {
    let lba = crate::mgmt::cloud_init::seed_lba(spare_bytes)?.checked_sub(8)?;
    if lba == 0 {
        return None;
    }
    let last = crate::mgmt::megaraid::spare_last_lba(spare_bytes)?;
    let floor = last
        .checked_add(1)?
        .checked_sub(crate::mgmt::megaraid::HIGH_META_RESERVE / 512)?;
    (lba >= floor).then_some(lba)
}

fn checksum(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0u32, |a, b| a.wrapping_add(u32::from(*b)))
}

pub fn name_ok(name: &[u8]) -> bool {
    if name.is_empty() || name.len() > NAME_MAX {
        return false;
    }
    name.iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
        && name[0] != b'.'
        && name[0] != b'-'
}

fn user_ok(user: &User) -> bool {
    let n = user.name_len as usize;
    n > 0
        && n <= NAME_MAX
        && name_ok(&user.name[..n])
        && user.hash.iter().any(|&b| b != 0)
        && matches!(user.role, Role::Auditor | Role::Operator | Role::Admin)
}

/// Write the table into `buf`. `false` when a record is not usable.
pub fn encode(users: &[User], buf: &mut [u8; 512]) -> bool {
    if users.len() > USER_CAP {
        return false;
    }
    for user in users {
        if !user_ok(user) {
            return false;
        }
    }
    buf.fill(0);
    buf[..8].copy_from_slice(MAGIC);
    buf[8] = VERSION;
    buf[OFF_COUNT] = users.len() as u8;
    for (i, user) in users.iter().enumerate() {
        let off = OFF_REC + i * REC_LEN;
        let n = user.name_len as usize;
        buf[off] = user.name_len;
        buf[off + 1..off + 1 + n].copy_from_slice(&user.name[..n]);
        buf[off + 17] = user.role as u8;
        buf[off + 18] = user.flags;
        buf[off + 20..off + 36].copy_from_slice(&user.salt);
        buf[off + 36..off + 68].copy_from_slice(&user.hash);
    }
    let sum = checksum(&buf[..CHECK_OFF]);
    buf[CHECK_OFF..CHECK_OFF + 4].copy_from_slice(&sum.to_le_bytes());
    true
}

/// Decode a sector. `None` when magic, version, checksum, or a record is wrong.
pub fn decode(buf: &[u8]) -> Option<[User; USER_CAP]> {
    if buf.len() < 512 || &buf[..8] != MAGIC || buf[8] != VERSION {
        return None;
    }
    let sum = u32::from_le_bytes(buf[CHECK_OFF..CHECK_OFF + 4].try_into().ok()?);
    if sum != checksum(&buf[..CHECK_OFF]) {
        return None;
    }
    let count = buf[OFF_COUNT] as usize;
    if count > USER_CAP {
        return None;
    }
    let mut users = [User::EMPTY; USER_CAP];
    for i in 0..count {
        let off = OFF_REC + i * REC_LEN;
        let name_len = buf[off];
        if name_len as usize > NAME_MAX || name_len == 0 {
            return None;
        }
        let n = name_len as usize;
        let mut user = User::EMPTY;
        user.name_len = name_len;
        user.name[..n].copy_from_slice(&buf[off + 1..off + 1 + n]);
        if buf[off + 1 + n..off + 17].iter().any(|&b| b != 0) {
            return None;
        }
        user.role = Role::parse_u8(buf[off + 17])?;
        user.flags = buf[off + 18];
        user.salt.copy_from_slice(&buf[off + 20..off + 36]);
        user.hash.copy_from_slice(&buf[off + 36..off + 68]);
        if !user_ok(&user) {
            return None;
        }
        if users[..i]
            .iter()
            .any(|prev| prev.name_str() == user.name_str())
        {
            return None;
        }
        users[i] = user;
    }
    Some(users)
}

struct State {
    users: [User; USER_CAP],
    dirty: [u8; 512],
    dirty_on: bool,
    dirty_gen: u32,
}

impl State {
    const fn empty() -> Self {
        Self {
            users: [User::EMPTY; USER_CAP],
            dirty: [0; 512],
            dirty_on: false,
            dirty_gen: 0,
        }
    }

    fn count(&self) -> usize {
        self.users.iter().filter(|u| u.occupied()).count()
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.users
            .iter()
            .position(|u| u.occupied() && u.name_str() == name)
    }

    fn packed(&self) -> ([User; USER_CAP], usize) {
        let mut out = [User::EMPTY; USER_CAP];
        let mut n = 0;
        for user in self.users.iter() {
            if user.occupied() {
                out[n] = *user;
                n += 1;
            }
        }
        (out, n)
    }
}

struct Cell(core::cell::UnsafeCell<State>);
// SAFETY: exclusive access is `STATE_LOCK` on firmware. Tests use a
// thread-local instead of this cell.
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
        let out = unsafe { f(&mut *STATE.0.get()) };
        STATE_LOCK.store(false, core::sync::atomic::Ordering::Release);
        out
    }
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

fn stage_locked(s: &mut State) -> bool {
    let (packed, n) = s.packed();
    let mut buf = [0u8; 512];
    if !encode(&packed[..n], &mut buf) {
        volatile_zero(&mut buf);
        return false;
    }
    s.dirty = buf;
    s.dirty_gen = s.dirty_gen.wrapping_add(1);
    s.dirty_on = true;
    volatile_zero(&mut buf);
    true
}

fn persist() -> bool {
    if !with_state(stage_locked) {
        return false;
    }
    crate::mgmt::megaraid::flush_rbac();
    true
}

fn put_bytes(buf: &mut [u8], n: &mut usize, s: &[u8]) {
    let room = buf.len().saturating_sub(*n);
    let take = s.len().min(room);
    buf[*n..*n + take].copy_from_slice(&s[..take]);
    *n += take;
}

fn put_u8(buf: &mut [u8], n: &mut usize, mut v: u8) {
    if v >= 100 {
        put_bytes(buf, n, &[b'0' + v / 100]);
        v %= 100;
        put_bytes(buf, n, &[b'0' + v / 10]);
        v %= 10;
    } else if v >= 10 {
        put_bytes(buf, n, &[b'0' + v / 10]);
        v %= 10;
    }
    put_bytes(buf, n, &[b'0' + v]);
}

fn emit_audit(line: &str) {
    crate::boot::serial::write_line_nowait(line);
}

/// COM2 audit for a saved extra account. Never logs a password, salt, hash, or token.
fn audit_saved(name: &str, role: Role, updated: u8) {
    let mut buf = [0u8; 96];
    let mut n = 0usize;
    put_bytes(&mut buf, &mut n, b"RAYNU-V-AUDIT: RbacUserSaved name=");
    put_bytes(&mut buf, &mut n, name.as_bytes());
    put_bytes(&mut buf, &mut n, b" role=");
    put_bytes(&mut buf, &mut n, role.as_str().as_bytes());
    put_bytes(&mut buf, &mut n, b" updated=");
    put_u8(&mut buf, &mut n, updated);
    if let Ok(line) = core::str::from_utf8(&buf[..n]) {
        emit_audit(line);
    }
}

/// COM2 audit for a deleted extra account. Never logs a password, salt, hash, or token.
fn audit_deleted(name: &str, revoked: u8) {
    let mut buf = [0u8; 96];
    let mut n = 0usize;
    put_bytes(&mut buf, &mut n, b"RAYNU-V-AUDIT: RbacUserDeleted name=");
    put_bytes(&mut buf, &mut n, name.as_bytes());
    put_bytes(&mut buf, &mut n, b" revoked=");
    put_u8(&mut buf, &mut n, revoked);
    if let Ok(line) = core::str::from_utf8(&buf[..n]) {
        emit_audit(line);
    }
}

/// Install a decoded sector. A bad image leaves the table empty.
pub fn restore(buf: &[u8]) -> bool {
    let decoded = decode(buf);
    with_state(|s| {
        for user in s.users.iter_mut() {
            user.scrub();
        }
        s.dirty_on = false;
        volatile_zero(&mut s.dirty);
        if let Some(users) = decoded {
            s.users = users;
        }
    });
    decoded.is_some()
}

/// Staged sector for one WRITE(16). `None` when nothing is dirty.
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

/// Constant-time password check. A miss still hashes a dummy salt.
pub fn verify(name: &str, password: &str) -> Option<Role> {
    if !operator::password_ok(password) {
        return None;
    }
    let dummy_salt = [0u8; 16];
    let dummy_hash = [0u8; 32];
    with_state(|s| {
        let found = s.find(name).map(|i| s.users[i]);
        let (salt, hash, role, hit) = match found {
            Some(user) => (user.salt, user.hash, user.role, true),
            None => (dummy_salt, dummy_hash, Role::Auditor, false),
        };
        let mut got = operator::password_hash(&salt, password);
        let ok = ct_eq(&got, &hash) && hit;
        volatile_zero(&mut got);
        ok.then_some(role)
    })
}

pub fn lookup_role(name: &str) -> Option<Role> {
    with_state(|s| s.find(name).map(|i| s.users[i].role))
}

/// REST answer for the E7 routes.
pub enum RbacHttp {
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
        body: [u8; BODY_CAP],
    },
}

fn json(status: u16, fill: impl FnOnce(&mut JsonBuf)) -> RbacHttp {
    let mut body = [0u8; BODY_CAP];
    let mut w = JsonBuf::new(&mut body);
    fill(&mut w);
    if !w.fit {
        return RbacHttp::Bad;
    }
    let len = w.n;
    RbacHttp::Json { status, len, body }
}

fn refuse(status: u16, reason: &str) -> RbacHttp {
    json(status, |w| {
        w.s("{\"ok\":false,\"reason\":\"");
        w.s(reason);
        w.s("\"}");
    })
}

fn require(token: Option<&str>, min: Role, passive: bool) -> Result<operator::Principal, RbacHttp> {
    let principal = if passive {
        crate::mgmt::api::auth_principal_passive(token)
    } else {
        crate::mgmt::api::auth_principal(token)
    };
    match principal {
        None => Err(RbacHttp::Unauthorized),
        Some(p) if p.role < min => Err(RbacHttp::Forbidden {
            role: p.role,
            required: min,
        }),
        Some(p) => Ok(p),
    }
}

fn primary_name() -> Option<([u8; operator::NAME_MAX], u8)> {
    operator::primary_name()
}

fn is_primary_name(name: &str) -> bool {
    let Some((buf, n)) = primary_name() else {
        return false;
    };
    core::str::from_utf8(&buf[..n as usize]).ok() == Some(name)
}

/// `GET /auth/me`, `GET/POST /auth/users`, `DELETE /auth/users/{name}`.
pub fn rbac_rest(method: RestMethod, path: &str, token: Option<&str>, body: &str) -> RbacHttp {
    if path == "/auth/me" {
        if !matches!(method, RestMethod::Get) {
            return RbacHttp::Bad;
        }
        let principal = match require(token, Role::Auditor, true) {
            Ok(p) => p,
            Err(e) => return e,
        };
        return json(200, |w| {
            w.s("{\"ok\":true,\"user\":\"");
            w.s(principal.name_str());
            w.s("\",\"role\":\"");
            w.s(principal.role.as_str());
            w.s("\",\"primary\":");
            w.flag(principal.is_primary);
            w.s("}");
        });
    }
    if path == "/auth/users" {
        return match method {
            RestMethod::Get => list_users(token),
            RestMethod::Post => upsert_user(token, body),
            _ => RbacHttp::Bad,
        };
    }
    if let Some(name) = path.strip_prefix("/auth/users/") {
        if name.is_empty() || name.contains('/') {
            return RbacHttp::NotMine;
        }
        if !matches!(method, RestMethod::Delete) {
            return RbacHttp::Bad;
        }
        return delete_user(token, name);
    }
    RbacHttp::NotMine
}

fn list_users(token: Option<&str>) -> RbacHttp {
    if let Err(e) = require(token, Role::Admin, true) {
        return e;
    }
    json(200, |w| {
        w.s("{\"ok\":true,\"users\":[");
        let mut first = true;
        if let Some((name, n)) = primary_name() {
            if let Ok(text) = core::str::from_utf8(&name[..n as usize]) {
                w.s("{\"name\":\"");
                w.s(text);
                w.s("\",\"role\":\"admin\",\"primary\":true}");
                first = false;
            }
        }
        with_state(|s| {
            for user in s.users.iter() {
                if !user.occupied() {
                    continue;
                }
                if !first {
                    w.s(",");
                }
                first = false;
                w.s("{\"name\":\"");
                w.s(user.name_str());
                w.s("\",\"role\":\"");
                w.s(user.role.as_str());
                w.s("\",\"primary\":false}");
            }
        });
        w.s("]}");
    })
}

fn upsert_user(token: Option<&str>, body: &str) -> RbacHttp {
    if let Err(e) = require(token, Role::Admin, false) {
        return e;
    }
    let Some(mut fields) = parse_user_fields(body) else {
        return RbacHttp::Bad;
    };
    let reply = (|| {
        let Some(name) = fields.name() else {
            return refuse(400, "bad_name");
        };
        let Some(password) = fields.password() else {
            return refuse(400, "bad_password");
        };
        let Some(role) = fields.role().and_then(Role::parse) else {
            return refuse(400, "bad_role");
        };
        if !name_ok(name.as_bytes()) {
            return refuse(400, "bad_name");
        }
        if !operator::password_ok(password) {
            return refuse(400, "bad_password");
        }
        if is_primary_name(name) {
            return refuse(409, "primary_account");
        }
        let Some(salt) = fresh_salt() else {
            return RbacHttp::Bad;
        };
        let mut hash = operator::password_hash(&salt, password);
        let mut rec = User::EMPTY;
        rec.name[..name.len()].copy_from_slice(name.as_bytes());
        rec.name_len = name.len() as u8;
        rec.role = role;
        rec.salt = salt;
        rec.hash = hash;
        volatile_zero(&mut hash);
        let outcome = with_state(|s| {
            if let Some(i) = s.find(name) {
                s.users[i].scrub();
                s.users[i] = rec;
                1u8
            } else if s.count() >= USER_CAP {
                2
            } else if let Some(i) = s.users.iter().position(|u| !u.occupied()) {
                s.users[i] = rec;
                0
            } else {
                2
            }
        });
        rec.scrub();
        match outcome {
            2 => refuse(409, "full"),
            updated => {
                if !persist() {
                    return RbacHttp::Bad;
                }
                if updated == 1 {
                    operator::revoke_username(name);
                }
                audit_saved(name, role, updated);
                json(200, |w| {
                    w.s("{\"ok\":true,\"name\":\"");
                    w.s(name);
                    w.s("\",\"role\":\"");
                    w.s(role.as_str());
                    w.s("\",\"primary\":false}");
                })
            }
        }
    })();
    volatile_zero(&mut fields.password);
    reply
}

fn delete_user(token: Option<&str>, name: &str) -> RbacHttp {
    if let Err(e) = require(token, Role::Admin, false) {
        return e;
    }
    if is_primary_name(name) {
        return refuse(409, "primary_account");
    }
    if !name_ok(name.as_bytes()) {
        return refuse(400, "bad_name");
    }
    let found = with_state(|s| {
        if let Some(i) = s.find(name) {
            s.users[i].scrub();
            true
        } else {
            false
        }
    });
    if !found {
        return refuse(404, "not_found");
    }
    let revoked = operator::revoke_username(name);
    if !persist() {
        return RbacHttp::Bad;
    }
    audit_deleted(name, revoked);
    json(200, |w| {
        w.s("{\"ok\":true,\"deleted\":\"");
        w.s(name);
        w.s("\"}");
    })
}

struct UserFields {
    name: [u8; NAME_MAX],
    name_len: Option<usize>,
    password: [u8; operator::PASS_MAX],
    pass_len: Option<usize>,
    role: [u8; 16],
    role_len: Option<usize>,
}

impl UserFields {
    fn name(&self) -> Option<&str> {
        core::str::from_utf8(&self.name[..self.name_len?]).ok()
    }
    fn password(&self) -> Option<&str> {
        core::str::from_utf8(&self.password[..self.pass_len?]).ok()
    }
    fn role(&self) -> Option<&str> {
        core::str::from_utf8(&self.role[..self.role_len?]).ok()
    }
}

fn parse_user_fields(body: &str) -> Option<UserFields> {
    if body.len() > JSON_MAX {
        return None;
    }
    let mut f = UserFields {
        name: [0; NAME_MAX],
        name_len: None,
        password: [0; operator::PASS_MAX],
        pass_len: None,
        role: [0; 16],
        role_len: None,
    };
    let mut tmp = [0u8; operator::PASS_MAX];
    let parsed = parse_user_fields_into(body, &mut f, &mut tmp);
    volatile_zero(&mut tmp);
    if parsed.is_none() {
        volatile_zero(&mut f.password);
        return None;
    }
    Some(f)
}

fn parse_user_fields_into(
    body: &str,
    f: &mut UserFields,
    tmp: &mut [u8; operator::PASS_MAX],
) -> Option<()> {
    let b = body.as_bytes();
    let mut i = 0;
    let skip = |i: &mut usize| {
        while matches!(b.get(*i), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            *i += 1;
        }
    };
    skip(&mut i);
    if b.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    skip(&mut i);
    if b.get(i) == Some(&b'}') {
        return None;
    }
    loop {
        skip(&mut i);
        if b.get(i) != Some(&b'"') {
            return None;
        }
        i += 1;
        let key_start = i;
        while b.get(i).is_some_and(|c| *c != b'"') {
            i += 1;
        }
        let key = core::str::from_utf8(&b[key_start..i]).ok()?;
        if b.get(i) != Some(&b'"') {
            return None;
        }
        i += 1;
        skip(&mut i);
        if b.get(i) != Some(&b':') {
            return None;
        }
        i += 1;
        skip(&mut i);
        if b.get(i) != Some(&b'"') {
            return None;
        }
        i += 1;
        volatile_zero(tmp);
        let mut n = 0;
        loop {
            let c = *b.get(i)?;
            i += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    let e = *b.get(i)?;
                    i += 1;
                    let out = match e {
                        b'"' | b'\\' | b'/' => e,
                        _ => return None,
                    };
                    *tmp.get_mut(n)? = out;
                    n += 1;
                }
                0..=0x1f => return None,
                _ => {
                    *tmp.get_mut(n)? = c;
                    n += 1;
                }
            }
        }
        match key {
            "name" if f.name_len.is_none() && n <= NAME_MAX => {
                f.name[..n].copy_from_slice(&tmp[..n]);
                f.name_len = Some(n);
            }
            "password" if f.pass_len.is_none() => {
                f.password[..n].copy_from_slice(&tmp[..n]);
                f.pass_len = Some(n);
            }
            "role" if f.role_len.is_none() && n <= 16 => {
                f.role[..n].copy_from_slice(&tmp[..n]);
                f.role_len = Some(n);
            }
            _ => return None,
        }
        volatile_zero(tmp);
        skip(&mut i);
        match b.get(i) {
            Some(&b',') => {
                i += 1;
            }
            Some(&b'}') => {
                i += 1;
                skip(&mut i);
                return (i == b.len()
                    && f.name_len.is_some()
                    && f.pass_len.is_some()
                    && f.role_len.is_some())
                .then_some(());
            }
            _ => return None,
        }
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

    fn flag(&mut self, on: bool) {
        self.s(if on { "true" } else { "false" });
    }
}

#[cfg(test)]
pub fn reset_for_test() {
    with_state(|s| *s = State::empty());
}

#[cfg(test)]
#[path = "rbac_test.rs"]
mod rbac_test;
