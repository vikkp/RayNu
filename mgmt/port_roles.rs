//! ADR-021 D12. Which BCM5720 function is management, and which is guests.
//!
//! Pillar: [Z] [D]
//! Proven Core: **outside** (ADR-002)
//!
//! One sector, one LBA before the iDRAC settings sector. Never LBA 0.
//! Never UBUNTU0. A saved mode is what the next boot binds. This boot's
//! rings stay on the functions they already claimed. An absent or bad
//! sector keeps dual: function 0 management, function 1 guests.
//!
//! The page stages the sector. The listener does not rebind live rings.

use crate::mgmt::api::RestMethod;

pub const MAGIC: &[u8; 8] = b"RAYNUPRT";
const VERSION: u8 = 1;
const MODE_DUAL: u8 = 0;
const MODE_SINGLE: u8 = 1;
const OFF_MODE: usize = 9;
const OFF_MGMT: usize = 10;
const OFF_GUEST: usize = 11;
const CHECK_OFF: usize = 508;

/// `GET /host/ports`
pub const PATH_PORTS: &str = "/host/ports";
/// `POST /host/ports/dual/{mgmt}/{guest}`
pub const PATH_DUAL_PREFIX: &str = "/host/ports/dual/";
/// `POST /host/ports/single/{func}`
pub const PATH_SINGLE_PREFIX: &str = "/host/ports/single/";
/// `POST /host/ports/reset`
pub const PATH_RESET: &str = "/host/ports/reset";

/// How the two LOM functions are assigned. Functions are `0` or `1`.
/// Dual names two different functions. Single names the one shared port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortMode {
    Dual { mgmt_func: u8, guest_func: u8 },
    Single { shared_func: u8 },
}

impl PortMode {
    pub const fn default_dual() -> Self {
        Self::Dual {
            mgmt_func: 0,
            guest_func: 1,
        }
    }

    /// `true` when both functions are `0` or `1`, and a dual pair differs.
    pub fn validate(self) -> bool {
        match self {
            Self::Dual {
                mgmt_func,
                guest_func,
            } => {
                (0..=1).contains(&mgmt_func)
                    && (0..=1).contains(&guest_func)
                    && mgmt_func != guest_func
            }
            Self::Single { shared_func } => (0..=1).contains(&shared_func),
        }
    }

    /// Audit `mode`: `0` dual, `1` single.
    pub fn mode_byte(self) -> u8 {
        match self {
            Self::Dual { .. } => MODE_DUAL,
            Self::Single { .. } => MODE_SINGLE,
        }
    }

    pub fn mgmt_func(self) -> u8 {
        match self {
            Self::Dual { mgmt_func, .. }
            | Self::Single {
                shared_func: mgmt_func,
            } => mgmt_func,
        }
    }

    pub fn guest_func(self) -> u8 {
        match self {
            Self::Dual { guest_func, .. }
            | Self::Single {
                shared_func: guest_func,
            } => guest_func,
        }
    }

    fn mode_name(self) -> &'static str {
        match self {
            Self::Dual { .. } => "dual",
            Self::Single { .. } => "single",
        }
    }
}

/// LBA of the port-role sector. One before the iDRAC settings sector.
/// `None` when the disk is not a usable spare, and never LBA 0.
pub fn port_roles_lba(spare_bytes: u64) -> Option<u64> {
    if !crate::mgmt::megaraid::vd_size_usable(spare_bytes) {
        return None;
    }
    let idrac = crate::mgmt::megaraid::idrac_cfg_lba(spare_bytes)?;
    let lba = idrac.checked_sub(1)?;
    if lba == 0 {
        None
    } else {
        Some(lba)
    }
}

/// Write `mode` into `buf`. `false` when `mode` is not a legal assignment.
pub fn encode(mode: PortMode, buf: &mut [u8; 512]) -> bool {
    if !mode.validate() {
        return false;
    }
    buf.fill(0);
    buf[..8].copy_from_slice(MAGIC);
    buf[8] = VERSION;
    buf[OFF_MODE] = mode.mode_byte();
    buf[OFF_MGMT] = mode.mgmt_func();
    buf[OFF_GUEST] = mode.guest_func();
    let sum = checksum(&buf[..CHECK_OFF]);
    buf[CHECK_OFF..CHECK_OFF + 4].copy_from_slice(&sum.to_le_bytes());
    true
}

/// `None` when the magic, version, checksum, or assignment is wrong.
/// A wrong sector is absent, so the next boot stays on [`PortMode::default_dual`].
pub fn decode(buf: &[u8]) -> Option<PortMode> {
    if buf.len() < 512 || &buf[..8] != MAGIC || buf[8] != VERSION {
        return None;
    }
    let sum = u32::from_le_bytes(buf[CHECK_OFF..CHECK_OFF + 4].try_into().ok()?);
    if sum != checksum(&buf[..CHECK_OFF]) {
        return None;
    }
    let mode = match buf[OFF_MODE] {
        MODE_DUAL => PortMode::Dual {
            mgmt_func: buf[OFF_MGMT],
            guest_func: buf[OFF_GUEST],
        },
        MODE_SINGLE => {
            if buf[OFF_GUEST] != buf[OFF_MGMT] {
                return None;
            }
            PortMode::Single {
                shared_func: buf[OFF_MGMT],
            }
        }
        _ => return None,
    };
    if mode.validate() {
        Some(mode)
    } else {
        None
    }
}

fn checksum(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0u32, |a, b| a.wrapping_add(u32::from(*b)))
}

struct Cell<T>(core::cell::UnsafeCell<T>);
// SAFETY: exclusive access is `SLOT_LOCK`.
// KANI-TARGET: host encode/decode, not this cell.
unsafe impl<T> Sync for Cell<T> {}

struct State {
    configured: PortMode,
    active: PortMode,
    fallback: bool,
    known: bool,
}

struct Slot {
    state: State,
    sector: [u8; 512],
    dirty_on: bool,
    gen: u32,
}

impl Slot {
    const fn fresh() -> Self {
        Self {
            state: State {
                configured: PortMode::default_dual(),
                active: PortMode::default_dual(),
                fallback: false,
                known: false,
            },
            sector: [0u8; 512],
            dirty_on: false,
            gen: 0,
        }
    }
}

static SLOT: Cell<Slot> = Cell(core::cell::UnsafeCell::new(Slot::fresh()));
static SLOT_LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Hot-path view of [`active`]. Published under `SLOT_LOCK` so RX/TX and
/// `NicLock` holders do not spin on that lock.
static ACTIVE_SINGLE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static ACTIVE_MGMT_FUNC: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
static ACTIVE_GUEST_FUNC: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(1);

fn with_slot<R>(f: impl FnOnce(&mut Slot) -> R) -> R {
    while SLOT_LOCK.swap(true, core::sync::atomic::Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: lock held. The slot is not shared outside this lock.
    // KANI-TARGET: host sector round-trip, not this cell.
    let out = unsafe { f(&mut *SLOT.0.get()) };
    SLOT_LOCK.store(false, core::sync::atomic::Ordering::Release);
    out
}

/// Install a decoded sector as the next-boot mode. A bad image leaves
/// the default dual pair. Does not move [`active`].
pub fn restore(buf: &[u8]) -> bool {
    match decode(buf) {
        Some(mode) => {
            with_slot(|s| s.state.configured = mode);
            true
        }
        None => {
            with_slot(|s| s.state.configured = PortMode::default_dual());
            false
        }
    }
}

/// The mode saved for the next boot.
pub fn configured() -> PortMode {
    with_slot(|s| s.state.configured)
}

/// The mode this boot bound. The default dual pair until
/// [`set_active_from_mgmt_func`] runs.
pub fn active() -> PortMode {
    with_slot(|s| s.state.active)
}

pub fn active_known() -> bool {
    with_slot(|s| s.state.known)
}

pub fn fell_back() -> bool {
    with_slot(|s| s.state.fallback)
}

/// This boot is on one shared port.
pub fn is_single_port() -> bool {
    ACTIVE_SINGLE.load(core::sync::atomic::Ordering::Acquire)
}

pub fn active_mgmt_func() -> u8 {
    ACTIVE_MGMT_FUNC.load(core::sync::atomic::Ordering::Acquire)
}

pub fn active_guest_func() -> u8 {
    ACTIVE_GUEST_FUNC.load(core::sync::atomic::Ordering::Acquire)
}

/// `"spa"`, `"guest-lan"`, `"shared"`, or `"unused"` for `func` on the
/// active binding.
pub fn port_role_label(func: u8) -> &'static str {
    match active() {
        PortMode::Single { shared_func } => {
            if func == shared_func {
                "shared"
            } else {
                "unused"
            }
        }
        PortMode::Dual {
            mgmt_func,
            guest_func,
        } => {
            if func == mgmt_func {
                "spa"
            } else if func == guest_func {
                "guest-lan"
            } else {
                "unused"
            }
        }
    }
}

/// Record what this boot actually bound.
///
/// A configured dual pair becomes `Dual { mgmt_func: actual, guest_func: actual ^ 1 }`.
/// A configured single port becomes `Single { shared_func: actual }`.
/// `actual` outside `0..=1` is ignored. The two functions of a dual pair
/// are never the same.
pub fn set_active_from_mgmt_func(actual_mgmt_func: u8, fallback: bool) {
    if actual_mgmt_func > 1 {
        return;
    }
    with_slot(|s| {
        s.state.active = match s.state.configured {
            PortMode::Dual { .. } => PortMode::Dual {
                mgmt_func: actual_mgmt_func,
                guest_func: actual_mgmt_func ^ 1,
            },
            PortMode::Single { .. } => PortMode::Single {
                shared_func: actual_mgmt_func,
            },
        };
        s.state.fallback = fallback;
        s.state.known = true;
        ACTIVE_SINGLE.store(
            matches!(s.state.active, PortMode::Single { .. }),
            core::sync::atomic::Ordering::Release,
        );
        ACTIVE_MGMT_FUNC.store(
            s.state.active.mgmt_func(),
            core::sync::atomic::Ordering::Release,
        );
        ACTIVE_GUEST_FUNC.store(
            s.state.active.guest_func(),
            core::sync::atomic::Ordering::Release,
        );
    });
}

fn stage_mode(mode: PortMode) -> bool {
    if !mode.validate() {
        return false;
    }
    let mut buf = [0u8; 512];
    if !encode(mode, &mut buf) {
        return false;
    }
    with_slot(|s| {
        s.sector = buf;
        s.state.configured = mode;
        s.gen = s.gen.wrapping_add(1);
        s.dirty_on = true;
    });
    true
}

/// Staged sector for one WRITE(16). `None` when the page has not edited it.
pub fn copy_dirty() -> Option<(u32, [u8; 512])> {
    with_slot(|s| {
        if s.dirty_on {
            Some((s.gen, s.sector))
        } else {
            None
        }
    })
}

pub fn ack_dirty(gen: u32) {
    with_slot(|s| {
        if s.gen == gen {
            s.dirty_on = false;
        }
    });
}

/// REST answer. The body is owned so the HTTP codec can copy it out.
pub enum HostPortsHttp {
    NotMine,
    Unauthorized,
    Bad,
    Json {
        status: u16,
        len: usize,
        body: [u8; 512],
    },
}

/// `GET /host/ports`, `POST /host/ports/dual/{mgmt}/{guest}`,
/// `POST /host/ports/single/{func}`, `POST /host/ports/reset`.
/// A save does not rebind the live rings.
pub fn host_ports_rest(method: RestMethod, path: &str, authed: bool) -> HostPortsHttp {
    if !path_is_ports(path) {
        return HostPortsHttp::NotMine;
    }
    if !authed {
        return HostPortsHttp::Unauthorized;
    }
    if path == PATH_PORTS {
        return if matches!(method, RestMethod::Get) {
            status_json(200)
        } else {
            HostPortsHttp::Bad
        };
    }
    if !matches!(method, RestMethod::Post) {
        return HostPortsHttp::Bad;
    }
    let Some(true) = stage_from_post(path) else {
        return HostPortsHttp::Bad;
    };
    let mode = configured();
    crate::mgmt::megaraid::flush_port_roles();
    crate::audit_log!(crate::audit::AuditEvent::HostPortRolesSaved {
        mode: mode.mode_byte(),
        mgmt_func: mode.mgmt_func(),
        guest_func: mode.guest_func(),
    });
    status_json(200)
}

fn path_is_ports(path: &str) -> bool {
    path == PATH_PORTS
        || path == PATH_RESET
        || path.starts_with(PATH_DUAL_PREFIX)
        || path.starts_with(PATH_SINGLE_PREFIX)
}

/// `Some(true)` staged, `Some(false)` rejected, `None` not a save path.
fn stage_from_post(path: &str) -> Option<bool> {
    if path == PATH_RESET {
        return Some(stage_mode(PortMode::default_dual()));
    }
    if let Some(rest) = path.strip_prefix(PATH_DUAL_PREFIX) {
        let mut parts = rest.split('/');
        let mgmt = parse_func(parts.next()?)?;
        let guest = parse_func(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        return Some(stage_mode(PortMode::Dual {
            mgmt_func: mgmt,
            guest_func: guest,
        }));
    }
    if let Some(rest) = path.strip_prefix(PATH_SINGLE_PREFIX) {
        let mut parts = rest.split('/');
        let func = parse_func(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        return Some(stage_mode(PortMode::Single { shared_func: func }));
    }
    None
}

fn parse_func(s: &str) -> Option<u8> {
    match s {
        "0" => Some(0),
        "1" => Some(1),
        _ => None,
    }
}

fn status_json(status: u16) -> HostPortsHttp {
    let mut body = [0u8; 512];
    let len = status_body(&mut body);
    HostPortsHttp::Json { status, len, body }
}

/// The `GET /host/ports` object. Zero when `buf` is too small. The
/// Overview poll embeds it (`/host/overview`).
pub fn status_body(buf: &mut [u8]) -> usize {
    let (configured, active, fallback, saved) = with_slot(|s| {
        (
            s.state.configured,
            s.state.active,
            s.state.fallback,
            !s.dirty_on,
        )
    });
    let mut w = JsonBuf::new(buf);
    w.s("{\"ok\":true,\"configured\":");
    write_mode(&mut w, configured);
    w.s(",\"active\":");
    write_mode(&mut w, active);
    w.s(",\"fallback\":");
    w.s(if fallback { "true" } else { "false" });
    w.s(",\"mode\":\"");
    w.s(active.mode_name());
    w.s("\",\"mgmt_func\":");
    w.u(u64::from(active.mgmt_func()));
    w.s(",\"guest_func\":");
    w.u(u64::from(active.guest_func()));
    w.s(",\"next_mode\":\"");
    w.s(configured.mode_name());
    w.s("\",\"next_mgmt_func\":");
    w.u(u64::from(configured.mgmt_func()));
    w.s(",\"next_guest_func\":");
    w.u(u64::from(configured.guest_func()));
    w.s(",\"reboot_required\":");
    w.s(if configured != active {
        "true"
    } else {
        "false"
    });
    w.s(",\"saved\":");
    w.s(if saved { "true" } else { "false" });
    w.s("}");
    if w.fit {
        w.n
    } else {
        0
    }
}

fn write_mode(w: &mut JsonBuf<'_>, mode: PortMode) {
    w.s("{\"mode\":\"");
    w.s(mode.mode_name());
    w.s("\",\"mgmt_func\":");
    w.u(u64::from(mode.mgmt_func()));
    w.s(",\"guest_func\":");
    w.u(u64::from(mode.guest_func()));
    w.s("}");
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

    fn u(&mut self, mut v: u64) {
        if v == 0 {
            self.s("0");
            return;
        }
        let mut tmp = [0u8; 20];
        let mut i = 20;
        while v > 0 {
            i -= 1;
            tmp[i] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        let s = core::str::from_utf8(&tmp[i..]).unwrap_or("0");
        self.s(s);
    }
}

/// Host package: the sector, the page, and the next-boot save are in tree.
/// Host tests do not print an iron marker and do not mark the row lived.
pub fn prop_port_roles() -> bool {
    let http = include_str!("http.rs");
    let mega = include_str!("megaraid.rs");
    let coexist = include_str!("host_nic_coexist.rs");
    let wait = include_str!("perc_boot_choice.rs");
    let html = include_str!("../assets/webui.html");
    let overview = include_str!("host_overview.rs");
    http.contains("host_ports_rest")
        && http.contains("port_roles::")
        && mega.contains("fn perc_load_port_roles(")
        && mega.contains("fn flush_port_roles_uefi(")
        && mega.contains("perc_load_port_roles(")
        && coexist.contains("flush_port_roles()")
        && wait.contains("flush_port_roles()")
        && overview.contains("port_roles::status_body")
        && html.contains("id=\"btn-ports-dual\"")
        && html.contains("id=\"btn-ports-swap\"")
        && html.contains("id=\"btn-ports-s0\"")
        && html.contains("id=\"btn-ports-s1\"")
        && html.contains("id=\"btn-ports-reset\"")
        && html.contains("/host/ports/dual/0/1")
        && html.contains("/host/ports/dual/1/0")
        && html.contains("/host/ports/single/0")
        && html.contains("/host/ports/single/1")
        && html.contains("/host/ports/reset")
        && html.contains("function paintPortRoles")
        && html.contains("j&&j.saved")
        && html.contains("Port roles staged (PERC write pending).")
}

#[cfg(test)]
pub fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
pub fn reset_for_test() {
    with_slot(|s| {
        *s = Slot::fresh();
        ACTIVE_SINGLE.store(false, core::sync::atomic::Ordering::Release);
        ACTIVE_MGMT_FUNC.store(0, core::sync::atomic::Ordering::Release);
        ACTIVE_GUEST_FUNC.store(1, core::sync::atomic::Ordering::Release);
    });
}

#[cfg(test)]
mod port_roles_test {
    use super::*;
    use crate::mgmt::megaraid::IRON_LD1_BYTES;

    #[test]
    fn flush_drops_perc_lock_before_ack() {
        let mega = include_str!("megaraid.rs");
        let flush = mega
            .split_once("fn flush_port_roles_uefi()")
            .expect("flush")
            .1
            .split_once("fn perc_load_operator(")
            .expect("next")
            .0;
        let lock_at = flush
            .find("let _perc = crate::mgmt::perc_lock::Guard::lock();")
            .expect("PercLock");
        let ack_at = flush
            .find("crate::mgmt::port_roles::ack_dirty(gen);")
            .expect("ack");
        let close = flush[lock_at..].find("};").expect("scope");
        assert!(lock_at + close < ack_at, "PercLock drops before SLOT_LOCK");
        assert!(!flush[lock_at..lock_at + close].contains("ack_dirty"));
    }

    #[test]
    fn the_sector_sits_one_before_idrac_and_never_on_ubuntu() {
        let lba = port_roles_lba(IRON_LD1_BYTES).unwrap();
        let idrac = crate::mgmt::megaraid::idrac_cfg_lba(IRON_LD1_BYTES).unwrap();
        assert_eq!(lba + 1, idrac);
        assert_ne!(lba, 0);
        assert!(port_roles_lba(crate::mgmt::megaraid::DATASTORE_TOO_SMALL_BYTES).is_none());
        let mut buf = [0u8; 512];
        assert!(decode(&buf).is_none());
        assert!(encode(PortMode::default_dual(), &mut buf));
        assert_eq!(decode(&buf), Some(PortMode::default_dual()));
        assert!(encode(PortMode::Single { shared_func: 1 }, &mut buf));
        assert_eq!(decode(&buf), Some(PortMode::Single { shared_func: 1 }));
        buf[OFF_MGMT] ^= 0xff;
        assert!(decode(&buf).is_none());
        assert!(!encode(
            PortMode::Dual {
                mgmt_func: 0,
                guest_func: 0
            },
            &mut buf
        ));
        assert!(!encode(
            PortMode::Dual {
                mgmt_func: 1,
                guest_func: 1
            },
            &mut buf
        ));
        assert!(!encode(PortMode::Single { shared_func: 2 }, &mut buf));
        assert!(!PortMode::Dual {
            mgmt_func: 2,
            guest_func: 0
        }
        .validate());
    }

    #[test]
    fn a_bad_sector_is_the_default_and_a_save_does_not_move_this_boot() {
        let _g = super::test_lock();
        super::reset_for_test();
        assert!(!restore(&[0u8; 512]));
        assert_eq!(configured(), PortMode::default_dual());
        assert_eq!(active(), PortMode::default_dual());
        assert!(!active_known());
        assert!(!is_single_port());
        assert_eq!(active_mgmt_func(), 0);
        assert_eq!(active_guest_func(), 1);
        assert_eq!(port_role_label(0), "spa");
        assert_eq!(port_role_label(1), "guest-lan");
        assert_eq!(port_role_label(2), "unused");

        let HostPortsHttp::Json { status, len, body } =
            host_ports_rest(RestMethod::Post, "/host/ports/dual/1/0", true)
        else {
            panic!("expected json");
        };
        assert_eq!(status, 200);
        let text = core::str::from_utf8(&body[..len]).unwrap();
        assert!(text.contains("\"next_mode\":\"dual\""), "{text}");
        assert!(text.contains("\"next_mgmt_func\":1"), "{text}");
        assert!(text.contains("\"next_guest_func\":0"), "{text}");
        assert!(text.contains("\"mode\":\"dual\""), "{text}");
        assert!(text.contains("\"mgmt_func\":0"), "{text}");
        assert!(text.contains("\"reboot_required\":true"), "{text}");
        assert!(text.contains("\"saved\":false"), "{text}");
        assert_eq!(
            active(),
            PortMode::default_dual(),
            "this boot stays dual 0/1"
        );
        assert_eq!(
            configured(),
            PortMode::Dual {
                mgmt_func: 1,
                guest_func: 0
            }
        );
        let (gen, sector) = copy_dirty().unwrap();
        assert_eq!(
            decode(&sector),
            Some(PortMode::Dual {
                mgmt_func: 1,
                guest_func: 0
            })
        );
        ack_dirty(gen);
        assert!(copy_dirty().is_none());
        let mut saved_body = [0u8; 512];
        let saved_n = status_body(&mut saved_body);
        let saved_text = core::str::from_utf8(&saved_body[..saved_n]).unwrap();
        assert!(saved_text.contains("\"saved\":true"), "{saved_text}");
        ack_dirty(gen);
        assert!(copy_dirty().is_none());
    }

    #[test]
    fn set_active_derives_a_distinct_pair_or_the_single_port() {
        let _g = super::test_lock();
        super::reset_for_test();
        let mut buf = [0u8; 512];
        assert!(encode(
            PortMode::Dual {
                mgmt_func: 1,
                guest_func: 0
            },
            &mut buf
        ));
        assert!(restore(&buf));
        set_active_from_mgmt_func(0, true);
        assert_eq!(
            active(),
            PortMode::Dual {
                mgmt_func: 0,
                guest_func: 1
            }
        );
        assert!(fell_back());
        assert!(active_known());
        assert_ne!(active().mgmt_func(), active().guest_func());
        set_active_from_mgmt_func(1, false);
        assert_eq!(
            active(),
            PortMode::Dual {
                mgmt_func: 1,
                guest_func: 0
            }
        );
        assert!(!fell_back());
        assert!(!is_single_port());
        assert_eq!(port_role_label(1), "spa");
        assert_eq!(port_role_label(0), "guest-lan");

        assert!(matches!(
            host_ports_rest(RestMethod::Post, "/host/ports/single/0", true),
            HostPortsHttp::Json { status: 200, .. }
        ));
        set_active_from_mgmt_func(0, false);
        assert_eq!(active(), PortMode::Single { shared_func: 0 });
        assert!(is_single_port());
        assert_eq!(active_mgmt_func(), 0);
        assert_eq!(active_guest_func(), 0);
        assert_eq!(port_role_label(0), "shared");
        assert_eq!(port_role_label(1), "unused");

        assert!(matches!(
            host_ports_rest(RestMethod::Post, "/host/ports/single/1", true),
            HostPortsHttp::Json { status: 200, .. }
        ));
        set_active_from_mgmt_func(1, true);
        assert_eq!(active(), PortMode::Single { shared_func: 1 });
        assert!(fell_back());
        assert_eq!(port_role_label(1), "shared");
        assert_eq!(port_role_label(0), "unused");
        set_active_from_mgmt_func(2, false);
        assert_eq!(active(), PortMode::Single { shared_func: 1 });

        assert!(matches!(
            host_ports_rest(RestMethod::Post, "/host/ports/reset", true),
            HostPortsHttp::Json { status: 200, .. }
        ));
        assert_eq!(configured(), PortMode::default_dual());
        let (_, sector) = copy_dirty().unwrap();
        assert_eq!(decode(&sector), Some(PortMode::default_dual()));
        set_active_from_mgmt_func(0, false);
        assert!(!is_single_port());
        let mut body = [0u8; 512];
        let n = status_body(&mut body);
        let text = core::str::from_utf8(&body[..n]).unwrap();
        assert!(text.contains("\"reboot_required\":false"), "{text}");
        assert!(text.contains("\"fallback\":false"), "{text}");
        assert!(
            text.contains("\"configured\":{\"mode\":\"dual\",\"mgmt_func\":0,\"guest_func\":1}"),
            "{text}"
        );
        assert!(n < 512, "{n}");
    }

    #[test]
    fn bad_posts_are_refused_and_the_page_is_wired() {
        let _g = super::test_lock();
        super::reset_for_test();
        assert!(matches!(
            host_ports_rest(RestMethod::Get, "/host/ports", false),
            HostPortsHttp::Unauthorized
        ));
        assert!(matches!(
            host_ports_rest(RestMethod::Post, "/host/ports/dual/0/1", false),
            HostPortsHttp::Unauthorized
        ));
        assert!(matches!(
            host_ports_rest(RestMethod::Get, "/host/addr", true),
            HostPortsHttp::NotMine
        ));
        assert!(matches!(
            host_ports_rest(RestMethod::Post, "/host/ports", true),
            HostPortsHttp::Bad
        ));
        assert!(matches!(
            host_ports_rest(RestMethod::Post, "/host/ports/dual/0/0", true),
            HostPortsHttp::Bad
        ));
        assert!(matches!(
            host_ports_rest(RestMethod::Post, "/host/ports/dual/1/1", true),
            HostPortsHttp::Bad
        ));
        assert!(matches!(
            host_ports_rest(RestMethod::Post, "/host/ports/dual/2/0", true),
            HostPortsHttp::Bad
        ));
        assert!(matches!(
            host_ports_rest(RestMethod::Post, "/host/ports/single/2", true),
            HostPortsHttp::Bad
        ));
        assert!(matches!(
            host_ports_rest(RestMethod::Post, "/host/ports/single/0/1", true),
            HostPortsHttp::Bad
        ));
        assert!(matches!(
            host_ports_rest(RestMethod::Get, "/host/ports/reset", true),
            HostPortsHttp::Bad
        ));
        assert_eq!(configured(), PortMode::default_dual());
        assert!(copy_dirty().is_none());
        let HostPortsHttp::Json { status, len, body } =
            host_ports_rest(RestMethod::Get, "/host/ports", true)
        else {
            panic!("get");
        };
        assert_eq!(status, 200);
        let text = core::str::from_utf8(&body[..len]).unwrap();
        assert!(text.contains("\"ok\":true"), "{text}");
        assert!(text.contains("\"active\":"), "{text}");
        assert!(text.contains("\"configured\":"), "{text}");
        assert!(prop_port_roles());
    }
}
