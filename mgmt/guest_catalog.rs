//! Spare guest catalog (ADR-019, outside Proven Core).
//!
//! The Guests page is the boot policy for a latched RAYNU-SPARE image.
//! The row is that image. Start boots it. `linux_iso` inside the 8 GiB
//! window is the existing reinstall. A larger disk that fits in the free
//! tail is a new `vda` at that size, starting after the window. UBUNTU0
//! is not in these numbers. Windows is refused. An empty latch is not a
//! wipe of the whole VD.
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002 / ADR-019).

use super::api::RestMethod;
use super::megaraid::{
    classify_ld_bytes, place_in_free_tail, LdClass, PERC_IMAGE_BYTES, SPARE_HIGH_RESERVE,
};
use super::perc_boot_choice::{
    apply_spa_choice, apply_tail_choice, perc_spa_wait_required, PercChoiceApply, PercSpaChoice,
    CHOICE_BOOT, CHOICE_REINSTALL, CHOICE_TAIL,
};

/// `GET` — spare bytes, the window, and the installed guest if the latch is set.
pub const GUEST_CATALOG_PATH: &str = "/perc/guests";
/// `POST` — boot the installed 8 GiB guest. `setup-disk` stays withheld.
pub const GUEST_START_PATH: &str = "/perc/guests/1/start";
/// `POST` — boot the free-tail guest. `setup-disk` stays withheld.
pub const GUEST_TAIL_START_PATH: &str = "/perc/guests/2/start";
/// `POST` — stop the running guest. The page stays up. Another Start needs a new boot.
pub const GUEST_STOP_PATH: &str = "/perc/guests/stop";
/// OpenAPI contract paths (E12). Firmware matches `/perc/guests/disk/{off}/pause`
/// and `/perc/guests/disk/{off}/resume` by prefix and suffix.
pub const GUEST_PAUSE_PATH: &str = "/perc/guests/pause";
pub const GUEST_RESUME_PATH: &str = "/perc/guests/resume";
const GUEST_DISK_PAUSE_PATH: &str = "/perc/guests/disk/{off}/pause";
const GUEST_DISK_RESUME_PATH: &str = "/perc/guests/disk/{off}/resume";
/// OpenAPI contract paths (B11). Firmware matches the disk forms by prefix.
pub const GUEST_AGENT_PATH: &str = "/perc/guests/agent";
pub const GUEST_AGENT_SHUTDOWN_PATH: &str = "/perc/guests/agent/shutdown";
pub const GUEST_AGENT_REBOOT_PATH: &str = "/perc/guests/agent/reboot";
pub const GUEST_AGENT_TIME_PATH: &str = "/perc/guests/agent/time-sync";
const GUEST_DISK_AGENT_PATH: &str = "/perc/guests/disk/{off}/agent";
const GUEST_DISK_AGENT_SHUTDOWN_PATH: &str = "/perc/guests/disk/{off}/agent/shutdown";
const GUEST_DISK_AGENT_REBOOT_PATH: &str = "/perc/guests/disk/{off}/agent/reboot";
const GUEST_DISK_AGENT_TIME_PATH: &str = "/perc/guests/disk/{off}/agent/time-sync";
/// OpenAPI contract path (B12). Firmware matches `/perc/guests/disk/{off}/seed`.
const GUEST_DISK_SEED_PATH: &str = "/perc/guests/disk/{off}/seed";
/// OpenAPI contract path. Firmware matches `/perc/guests/name`.
const GUEST_NAME_PATH: &str = "/perc/guests/name";
/// OpenAPI contract paths (ADR-029 §3.1). Firmware matches by prefix.
const GUEST_DISK_TOOLS_MOUNT_PATH: &str = "/perc/guests/disk/{off}/tools/mount";
const GUEST_DISK_TOOLS_UNMOUNT_PATH: &str = "/perc/guests/disk/{off}/tools/unmount";
/// OpenAPI contract paths (B15). Firmware matches the clone forms by prefix.
const DISK_CLONE_PATH: &str = "/perc/disks/{off}/clone";
const CLONE_STATUS_PATH: &str = "/perc/clone/status";
const CLONE_CANCEL_PATH: &str = "/perc/clone/cancel";
/// OpenAPI contract paths (B16). Firmware matches the id forms by prefix.
const SNAP_LIST_PATH: &str = "/perc/snapshots";
const SNAP_STATUS_PATH: &str = "/perc/snapshot/status";
const SNAP_CANCEL_PATH: &str = "/perc/snapshot/cancel";
const SNAP_CREATE_PATH: &str = "/perc/disks/{off}/snapshots";
const SNAP_REVERT_PATH: &str = "/perc/snapshots/{id}/revert";
const SNAP_DELETE_PATH: &str = "/perc/snapshots/{id}";
const SNAPSHOTTING: &[u8] = b"{\"ok\":false,\"reason\":\"snapshotting\"}";
const BACKING_UP: &[u8] = b"{\"ok\":false,\"reason\":\"backing_up\"}";
const NFS_BUSY: &[u8] = b"{\"ok\":false,\"reason\":\"nfs_busy\"}";
const ISCSI_BUSY: &[u8] = b"{\"ok\":false,\"reason\":\"iscsi_busy\"}";
const LINUX_PREFIX: &str = "/perc/guests/1/linux/";
/// OpenAPI contract path (B12). Firmware matches [`LINUX_PREFIX`].
const LINUX_CREATE_PATH: &str = "/perc/guests/1/linux/{mib}";
/// OpenAPI contract path (B14). Optional RAM on Linux create.
const LINUX_CREATE_RAM_PATH: &str = "/perc/guests/1/linux/{mib}/{ram}";
/// OpenAPI contract path (B14). Optional RAM and vCPU on Linux create.
const LINUX_CREATE_RAM_CPU_PATH: &str = "/perc/guests/1/linux/{mib}/{ram}/{cpu}";
const WINDOWS_PREFIX: &str = "/perc/guests/1/windows/";

/// Bytes the Guests page is allowed to place in slice 1.
pub const SLICE1_WINDOW_BYTES: u64 = PERC_IMAGE_BYTES;

/// What the operator asked the catalog to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogAction {
    Start,
    Linux {
        disk_mib: u32,
        ram_mib: u32,
        cpu: u8,
    },
    Windows {
        disk_mib: u32,
        ram_mib: u32,
        cpu: u8,
    },
}

/// Why a Guests action does not become a boot choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogRefuse {
    /// Start, and the latch has no installed guest.
    NoGuest,
    /// `windows_iso` is on the form and is not installed by this firmware.
    WindowsLater,
    /// Disk size was zero or did not survive the MiB conversion.
    BadDisk,
    /// Requested disk is past the slice-1 window, and the tail is not placeable.
    LargerThanWindow {
        disk_bytes: u64,
        placeable_bytes: u64,
    },
    /// Requested disk does not fit in the free tail.
    LargerThanTail {
        disk_bytes: u64,
        placeable_bytes: u64,
    },
}

/// Pure result of [`decide`]. HTTP maps this onto the SPA choice latch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogDecision {
    BootInstalled,
    InstallLinux {
        disk_bytes: u64,
    },
    /// New disk at `spare_off` on RAYNU-SPARE. The window is not this disk.
    PlaceTail {
        spare_off: u64,
        disk_bytes: u64,
    },
    Refuse(CatalogRefuse),
}

/// Numbers the Guests page prints.
///
/// `placeable_bytes` is the free tail when the spare size is known and a
/// guest is installed. Host and QEMU have no spare size, so they still
/// report the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CatalogNumbers {
    pub spare_bytes: u64,
    pub window_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub placeable_bytes: u64,
}

/// Spare size, the 8 GiB window, and whether the image latch is set.
///
/// `spare_bytes == 0` means the VD size was not read (host and QEMU).
/// The window is then the placeable cap. A known installed spare places
/// new disks in the free tail, so `placeable_bytes` is that tail minus
/// the NIC catalog and the mailbox probe. An empty latch does not offer
/// the whole VD.
pub fn catalog_numbers(spare_bytes: u64, window_bytes: u64, installed: bool) -> CatalogNumbers {
    let window_cap = if spare_bytes == 0 {
        window_bytes
    } else {
        window_bytes.min(spare_bytes)
    };
    let used = if installed { window_cap } else { 0 };
    let free = spare_bytes.saturating_sub(used);
    let reserve = if classify_ld_bytes(spare_bytes) == LdClass::Spare {
        SPARE_HIGH_RESERVE
    } else {
        0
    };
    let placeable = if spare_bytes > 0 && installed {
        free.saturating_sub(reserve)
    } else {
        window_cap
    };
    CatalogNumbers {
        spare_bytes,
        window_bytes,
        used_bytes: used,
        free_bytes: free,
        placeable_bytes: placeable,
    }
}

/// Guests policy with tails already on the spare and a library file.
///
/// `occupied_end == window_bytes` and `library_bytes == 0` matches [`decide`].
/// A later disk starts at `occupied_end`. The library, when held, shortens
/// the free tail from the high end.
pub fn decide_with_layout(
    spare_bytes: u64,
    window_bytes: u64,
    installed: bool,
    occupied_end: u64,
    library_bytes: u64,
    action: CatalogAction,
) -> CatalogDecision {
    if occupied_end == window_bytes && library_bytes == 0 {
        return decide(spare_bytes, window_bytes, installed, action);
    }
    match action {
        CatalogAction::Start => {
            if installed {
                CatalogDecision::BootInstalled
            } else {
                CatalogDecision::Refuse(CatalogRefuse::NoGuest)
            }
        }
        CatalogAction::Windows { .. } => CatalogDecision::Refuse(CatalogRefuse::WindowsLater),
        CatalogAction::Linux { disk_mib, .. } => {
            let Some(disk_bytes) = mib_to_bytes(disk_mib) else {
                return CatalogDecision::Refuse(CatalogRefuse::BadDisk);
            };
            let window_cap = if spare_bytes == 0 {
                window_bytes
            } else {
                window_bytes.min(spare_bytes)
            };
            if disk_bytes <= window_cap {
                return CatalogDecision::InstallLinux { disk_bytes };
            }
            if let Some(place) = crate::mgmt::iso_library::place_guest_after_occupied(
                spare_bytes,
                window_bytes,
                installed,
                occupied_end,
                library_bytes,
                disk_bytes,
            ) {
                return CatalogDecision::PlaceTail {
                    spare_off: place.spare_off,
                    disk_bytes: place.disk_bytes,
                };
            }
            let limit =
                crate::mgmt::iso_library::library_floor(spare_bytes, library_bytes).unwrap_or(0);
            let placeable = limit.saturating_sub(occupied_end);
            if spare_bytes > 0 && installed {
                CatalogDecision::Refuse(CatalogRefuse::LargerThanTail {
                    disk_bytes,
                    placeable_bytes: placeable,
                })
            } else {
                CatalogDecision::Refuse(CatalogRefuse::LargerThanWindow {
                    disk_bytes,
                    placeable_bytes: window_cap,
                })
            }
        }
    }
}

/// Guests policy. Does not touch the choice latch and does not format.
pub fn decide(
    spare_bytes: u64,
    window_bytes: u64,
    installed: bool,
    action: CatalogAction,
) -> CatalogDecision {
    match action {
        CatalogAction::Start => {
            if installed {
                CatalogDecision::BootInstalled
            } else {
                CatalogDecision::Refuse(CatalogRefuse::NoGuest)
            }
        }
        CatalogAction::Windows { .. } => CatalogDecision::Refuse(CatalogRefuse::WindowsLater),
        CatalogAction::Linux { disk_mib, .. } => {
            let Some(disk_bytes) = mib_to_bytes(disk_mib) else {
                return CatalogDecision::Refuse(CatalogRefuse::BadDisk);
            };
            let numbers = catalog_numbers(spare_bytes, window_bytes, installed);
            let window_cap = if spare_bytes == 0 {
                window_bytes
            } else {
                window_bytes.min(spare_bytes)
            };
            if disk_bytes <= window_cap {
                return CatalogDecision::InstallLinux { disk_bytes };
            }
            if let Some(place) =
                place_in_free_tail(spare_bytes, window_bytes, installed, disk_bytes)
            {
                return CatalogDecision::PlaceTail {
                    spare_off: place.spare_off,
                    disk_bytes: place.disk_bytes,
                };
            }
            if spare_bytes > 0 && installed {
                CatalogDecision::Refuse(CatalogRefuse::LargerThanTail {
                    disk_bytes,
                    placeable_bytes: numbers.placeable_bytes,
                })
            } else {
                CatalogDecision::Refuse(CatalogRefuse::LargerThanWindow {
                    disk_bytes,
                    placeable_bytes: window_cap,
                })
            }
        }
    }
}

fn mib_to_bytes(disk_mib: u32) -> Option<u64> {
    if disk_mib == 0 {
        return None;
    }
    let bytes = u64::from(disk_mib).checked_mul(1024 * 1024)?;
    if bytes / (1024 * 1024) != u64::from(disk_mib) {
        return None;
    }
    Some(bytes)
}

/// List JSON, including `cap` and `note`. Captions live here so the SPA
/// shell stays inside `HTTP_RESPONSE_CAP`. Sixteen tail disks plus the
/// window, ISO, and four running B11 agents (4 IPs + 63-char hostname)
/// must still fit.
const CATALOG_BODY_CAP: usize = 12288;

/// REST outcome. `Ready` carries a JSON body the HTTP layer writes as-is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuestCatalogHttp {
    NotMine,
    Unauthorized,
    BadMethod,
    Ready {
        status: u16,
        len: usize,
        body: [u8; CATALOG_BODY_CAP],
        /// `Some` when this response stored a SPA choice. The HTTP layer audits it.
        audit_choice: Option<u8>,
    },
}

/// Authenticated Guests routes. Host tests have no image latch, so Start
/// is `noguest` and a fitting `linux_iso` is `noimage`. A disk past the
/// window is `window` even without a latch.
pub fn guest_catalog_rest(method: RestMethod, path: &str, authed: bool) -> GuestCatalogHttp {
    guest_catalog_rest_with_body(method, path, authed, "")
}

/// Same as [`guest_catalog_rest`], with the HTTP body for B12 seed JSON.
pub fn guest_catalog_rest_with_body(
    method: RestMethod,
    path: &str,
    authed: bool,
    body: &str,
) -> GuestCatalogHttp {
    if let Some(snap) = parse_snap_route(path) {
        return snap_rest(method, snap, authed, body);
    }
    if path == crate::mgmt::guest_pin::TOPOLOGY_PATH {
        return topology_rest(method, authed);
    }
    if let Some(rest) = path.strip_prefix(crate::mgmt::guest_pin::PIN_PREFIX) {
        return pin_rest(method, parse_u64_token(rest), authed, body);
    }
    if let Some(rest) = path.strip_prefix(crate::mgmt::guest_quota::QUOTA_PREFIX) {
        return quota_rest(method, parse_u64_token(rest), authed, body);
    }
    if path == GUEST_NAME_PATH {
        return name_rest(method, authed, body);
    }
    if let Some(clone) = parse_clone_route(path) {
        return clone_rest(method, clone, authed, body);
    }
    if let Some(tools) = parse_tools_route(path) {
        return tools_rest(method, tools, authed);
    }
    if let Some(off) = parse_seed_route(path) {
        return seed_rest(method, off, authed, body);
    }
    if let Some(cpu) = parse_cpu_route(path) {
        return cpu_rest(method, cpu, authed);
    }
    if let Some(nic) = parse_nic_route(path) {
        return nic_rest(method, nic, authed);
    }
    if let Some(next) = parse_boot_next(path) {
        return boot_next_rest(method, next, authed);
    }
    if let Some((ask, row)) = parse_power(path) {
        return power_rest(method, ask, row, authed);
    }
    if let Some((ask, row)) = parse_agent(path) {
        return agent_rest(method, ask, row, authed);
    }
    let action = match parse_guest_route(path) {
        None => return GuestCatalogHttp::NotMine,
        Some(GuestRoute::List) => {
            if !authed {
                return GuestCatalogHttp::Unauthorized;
            }
            if !matches!(method, RestMethod::Get) {
                return GuestCatalogHttp::BadMethod;
            }
            let mut body = [0u8; CATALOG_BODY_CAP];
            let n = fill_list_json(&mut body);
            return ready(200, &body[..n], None);
        }
        Some(GuestRoute::Start) => CatalogAction::Start,
        Some(GuestRoute::StartTail) => {
            if !authed {
                return GuestCatalogHttp::Unauthorized;
            }
            if !matches!(method, RestMethod::Post) {
                return GuestCatalogHttp::BadMethod;
            }
            return start_tail();
        }
        Some(GuestRoute::StartDisk(off)) => {
            if !authed {
                return GuestCatalogHttp::Unauthorized;
            }
            if !matches!(method, RestMethod::Post) {
                return GuestCatalogHttp::BadMethod;
            }
            return start_disk_at(off);
        }
        Some(GuestRoute::Stop) => {
            if !authed {
                return GuestCatalogHttp::Unauthorized;
            }
            if !matches!(method, RestMethod::Post) {
                return GuestCatalogHttp::BadMethod;
            }
            return stop_guest(None);
        }
        Some(GuestRoute::StopDisk(off)) => {
            if !authed {
                return GuestCatalogHttp::Unauthorized;
            }
            if !matches!(method, RestMethod::Post) {
                return GuestCatalogHttp::BadMethod;
            }
            return stop_guest(Some(off));
        }
        Some(GuestRoute::Pause) => {
            return pause_or_resume(method, authed, None, true);
        }
        Some(GuestRoute::PauseDisk(off)) => {
            return pause_or_resume(method, authed, Some(off), true);
        }
        Some(GuestRoute::Resume) => {
            return pause_or_resume(method, authed, None, false);
        }
        Some(GuestRoute::ResumeDisk(off)) => {
            return pause_or_resume(method, authed, Some(off), false);
        }
        Some(GuestRoute::Linux {
            disk_mib,
            ram_mib,
            cpu,
        }) => CatalogAction::Linux {
            disk_mib,
            ram_mib,
            cpu,
        },
        Some(GuestRoute::Windows {
            disk_mib,
            ram_mib,
            cpu,
        }) => CatalogAction::Windows {
            disk_mib,
            ram_mib,
            cpu,
        },
        Some(GuestRoute::Bad) => {
            if !authed {
                return GuestCatalogHttp::Unauthorized;
            }
            return GuestCatalogHttp::BadMethod;
        }
    };
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    if !matches!(method, RestMethod::Post) {
        return GuestCatalogHttp::BadMethod;
    }
    apply_action_with_body(action, body)
}

enum GuestRoute {
    List,
    Start,
    StartTail,
    StartDisk(u64),
    Stop,
    /// Stop the guest on the disk at this spare offset (0 is the window).
    StopDisk(u64),
    Pause,
    PauseDisk(u64),
    Resume,
    ResumeDisk(u64),
    Linux {
        disk_mib: u32,
        ram_mib: u32,
        cpu: u8,
    },
    Windows {
        disk_mib: u32,
        ram_mib: u32,
        cpu: u8,
    },
    Bad,
}

fn parse_guest_route(path: &str) -> Option<GuestRoute> {
    if path == GUEST_CATALOG_PATH {
        return Some(GuestRoute::List);
    }
    if path == GUEST_START_PATH {
        return Some(GuestRoute::Start);
    }
    if path == GUEST_TAIL_START_PATH {
        return Some(GuestRoute::StartTail);
    }
    if let Some(off) = parse_disk_off(path) {
        return Some(GuestRoute::StartDisk(off));
    }
    if path == GUEST_STOP_PATH {
        return Some(GuestRoute::Stop);
    }
    if let Some(off) = parse_disk_stop(path) {
        return Some(GuestRoute::StopDisk(off));
    }
    if path == GUEST_PAUSE_PATH {
        return Some(GuestRoute::Pause);
    }
    if path == GUEST_RESUME_PATH {
        return Some(GuestRoute::Resume);
    }
    if let Some(off) = parse_disk_pause(path) {
        return Some(GuestRoute::PauseDisk(off));
    }
    if let Some(off) = parse_disk_resume(path) {
        return Some(GuestRoute::ResumeDisk(off));
    }
    let _ = LINUX_CREATE_PATH;
    let _ = LINUX_CREATE_RAM_PATH;
    let _ = LINUX_CREATE_RAM_CPU_PATH;
    if let Some(rest) = path.strip_prefix(LINUX_PREFIX) {
        return Some(parse_linux(rest));
    }
    if let Some(rest) = path.strip_prefix(WINDOWS_PREFIX) {
        return Some(parse_windows(rest));
    }
    if path.starts_with("/perc/guests/") {
        return Some(GuestRoute::Bad);
    }
    None
}

enum NicRoute {
    Save {
        spare_off: u64,
        mode: crate::mgmt::guest_nic::NicMode,
        prefix: u8,
        ipv4: [u8; 4],
        gateway: [u8; 4],
        dns: [u8; 4],
    },
    Detach(u64),
    Discover(u64),
    Bad,
}

fn parse_cpu_route(path: &str) -> Option<Result<(u64, u8), ()>> {
    let rest = path.strip_prefix("/perc/cpu/")?;
    let mut parts = rest.split('/');
    let off = parse_u64_token(parts.next()?)?;
    let n = parse_u64_token(parts.next()?)?;
    if parts.next().is_some() || n > u64::from(u8::MAX) {
        return Some(Err(()));
    }
    Some(Ok((off, n as u8)))
}

fn cpu_rest(method: RestMethod, route: Result<(u64, u8), ()>, authed: bool) -> GuestCatalogHttp {
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    if !matches!(method, RestMethod::Post) {
        return GuestCatalogHttp::BadMethod;
    }
    let Ok((spare_off, n)) = route else {
        return ready(400, b"{\"ok\":false,\"reason\":\"n\"}", None);
    };
    if crate::mgmt::disk_store::is_template(spare_off) {
        return ready(409, b"{\"ok\":false,\"reason\":\"template\"}", None);
    }
    if crate::mgmt::disk_clone::is_busy(spare_off)
        || crate::mgmt::disk_store::is_cloning_extent(spare_off)
    {
        return ready(409, b"{\"ok\":false,\"reason\":\"cloning\"}", None);
    }
    if crate::mgmt::guest_snap::is_busy(spare_off) {
        return ready(409, SNAPSHOTTING, None);
    }
    if !(1..=crate::guest::slot::MAX_VCPUS as u8).contains(&n) {
        return ready(400, b"{\"ok\":false,\"reason\":\"n\"}", None);
    }
    let prev = crate::mgmt::guest_cpu::count(spare_off);
    if crate::mgmt::guest_cpu::save(spare_off, n).is_err() {
        return ready(400, b"{\"ok\":false,\"reason\":\"n\"}", None);
    }
    crate::mgmt::megaraid::flush_guest_cpu();
    crate::audit_log!(crate::audit::AuditEvent::GuestCpuSaved { spare_off, prev, n });
    let mut body = [0u8; 32];
    let mut w = JsonBuf::new(&mut body);
    w.s("{\"ok\":true,\"n\":");
    w.u(u64::from(n));
    w.s("}");
    let len = if w.fit { w.n } else { 0 };
    ready(200, &body[..len], None)
}

fn topology_rest(method: RestMethod, authed: bool) -> GuestCatalogHttp {
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    if !matches!(method, RestMethod::Get) {
        return GuestCatalogHttp::BadMethod;
    }
    let mut body = [0u8; 6144];
    match crate::mgmt::guest_pin::topology_json(&mut body) {
        0 => pin_refused(409, "size"),
        n => ready(200, &body[..n], None),
    }
}

fn pin_refused(status: u16, reason: &str) -> GuestCatalogHttp {
    let mut buf = [0u8; 64];
    let mut w = JsonBuf::new(&mut buf);
    w.s("{\"ok\":false,\"reason\":\"");
    w.s(reason);
    w.s("\"}");
    let n = if w.fit { w.n } else { 0 };
    ready(status, &buf[..n], None)
}

/// `POST` and `DELETE /perc/pin/{off}` (B17). The policy applies at the
/// next Start, so a running or paused disk is refused.
fn pin_rest(method: RestMethod, off: Option<u64>, authed: bool, body: &str) -> GuestCatalogHttp {
    use crate::mgmt::{disk_clone, disk_store, guest_pin};
    let _ = guest_pin::PIN_PATH;
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    if !matches!(method, RestMethod::Post | RestMethod::Delete) {
        return GuestCatalogHttp::BadMethod;
    }
    let Some(off) = off else {
        return pin_refused(400, "badoff");
    };
    let known = if off != 0 && disk_store::attached() {
        disk_store::disk_size(off).is_some()
    } else {
        disk_known(off)
    };
    if !known {
        return pin_refused(409, "nodisk");
    }
    if disk_running(off) || disk_store::busy(off) {
        return pin_refused(409, "running");
    }
    if disk_store::is_template(off) {
        return pin_refused(409, "template");
    }
    if disk_clone::is_busy(off) || disk_store::is_cloning_extent(off) {
        return pin_refused(409, "cloning");
    }
    if crate::mgmt::guest_snap::is_busy(off) {
        return pin_refused(409, "snapshotting");
    }
    let mode = if matches!(method, RestMethod::Delete) {
        guest_pin::PinMode::Auto
    } else {
        match guest_pin::parse_body(body).and_then(|m| guest_pin::validate(m).map(|()| m)) {
            Ok(m) => m,
            Err(why) => return pin_refused(400, why),
        }
    };
    let mut buf = [0u8; 128];
    match guest_pin::apply(off, mode, &mut buf) {
        Ok(n) => ready(200, &buf[..n], None),
        Err(why) => pin_refused(409, why),
    }
}

fn quota_refused(status: u16, reason: &str) -> GuestCatalogHttp {
    let mut buf = [0u8; 64];
    let mut w = JsonBuf::new(&mut buf);
    w.s("{\"ok\":false,\"reason\":\"");
    w.s(reason);
    w.s("\"}");
    let n = if w.fit { w.n } else { 0 };
    ready(status, &buf[..n], None)
}

/// `POST` and `DELETE /perc/quota/{off}` (B18). A running disk takes the
/// new limits at once.
fn quota_rest(method: RestMethod, off: Option<u64>, authed: bool, body: &str) -> GuestCatalogHttp {
    use crate::mgmt::{disk_clone, disk_store, guest_quota};
    let _ = guest_quota::QUOTA_PATH;
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    if !matches!(method, RestMethod::Post | RestMethod::Delete) {
        return GuestCatalogHttp::BadMethod;
    }
    let Some(off) = off else {
        return quota_refused(400, "badoff");
    };
    let known = if off != 0 && disk_store::attached() {
        disk_store::disk_size(off).is_some()
    } else {
        disk_known(off)
    };
    if !known {
        return quota_refused(409, "nodisk");
    }
    if disk_store::is_template(off) {
        return quota_refused(409, "template");
    }
    if disk_clone::is_busy(off) || disk_store::is_cloning_extent(off) {
        return quota_refused(409, "cloning");
    }
    if crate::mgmt::guest_snap::is_busy(off) {
        return quota_refused(409, "snapshotting");
    }
    let quota = if matches!(method, RestMethod::Delete) {
        guest_quota::GuestQuota::unlimited(off)
    } else {
        match guest_quota::parse_body(off, body) {
            Ok(q) => q,
            Err(why) => return quota_refused(400, why),
        }
    };
    let mut buf = [0u8; 192];
    match guest_quota::apply(quota, &mut buf) {
        Ok(n) => ready(200, &buf[..n], None),
        Err(why) => quota_refused(409, why),
    }
}

fn name_refused(status: u16, reason: &str) -> GuestCatalogHttp {
    let mut buf = [0u8; 64];
    let mut w = JsonBuf::new(&mut buf);
    w.s("{\"ok\":false,\"reason\":\"");
    w.s(reason);
    w.s("\"}");
    let n = if w.fit { w.n } else { 0 };
    ready(status, &buf[..n], None)
}

/// `POST /perc/guests/name`. Empty `name` clears the saved display name.
fn name_rest(method: RestMethod, authed: bool, body: &str) -> GuestCatalogHttp {
    use crate::mgmt::{disk_store, guest_name};
    let _ = guest_name::NAME_PATH;
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    if !matches!(method, RestMethod::Post) {
        return GuestCatalogHttp::BadMethod;
    }
    let (off, name) = match guest_name::parse_body(body) {
        Ok(v) => v,
        Err(why) => return name_refused(400, why),
    };
    let known = if off != 0 && disk_store::attached() {
        disk_store::disk_size(off).is_some()
    } else {
        disk_known(off)
    };
    if !known {
        return name_refused(404, "nodisk");
    }
    let mut buf = [0u8; 96];
    match guest_name::apply(off, name, &mut buf) {
        Ok(n) => ready(200, &buf[..n], None),
        Err(why) => name_refused(if why == "namefull" { 409 } else { 400 }, why),
    }
}

/// Disks `GET /perc/metering` and `GET /metrics` list: the window, then tails.
pub fn meter_disk_offs(offs: &mut [u64]) -> usize {
    let mut n = usize::from(crate::mgmt::megaraid::perc_image_boot_latched());
    if n > 0 && !offs.is_empty() {
        offs[0] = 0;
    }
    let (tails, count) = discovered_tails();
    for d in tails[..count].iter().filter(|d| d.disk_bytes != 0) {
        if n < offs.len() {
            offs[n] = d.spare_off;
            n += 1;
        }
    }
    n
}

/// `GET /perc/metering` (B18) over the disks `GET /perc/guests` lists.
pub fn metering_json(buf: &mut [u8]) -> usize {
    let mut offs = [0u64; crate::mgmt::guest_quota::METER_DISKS];
    let n = meter_disk_offs(&mut offs);
    crate::mgmt::guest_quota::metering_json(&offs[..n], buf)
}

fn parse_nic_route(path: &str) -> Option<NicRoute> {
    let rest = path.strip_prefix("/perc/nic/")?;
    let mut parts = rest.split('/');
    let off = parse_u64_token(parts.next()?)?;
    let kind = parts.next()?;
    if kind == "detach" && parts.next().is_none() {
        return Some(NicRoute::Detach(off));
    }
    if kind == "dhcp" && parts.next().is_none() {
        return Some(NicRoute::Discover(off));
    }
    let mode = match kind {
        "m" => crate::mgmt::guest_nic::NicMode::Manual,
        "d" => crate::mgmt::guest_nic::NicMode::DhcpPinned,
        _ => return Some(NicRoute::Bad),
    };
    let ipv4 = parse_ipv4(parts.next()?)?;
    let prefix = parse_u64_token(parts.next()?)?;
    if prefix > 32 {
        return Some(NicRoute::Bad);
    }
    let gateway = parse_ipv4(parts.next()?)?;
    let dns = parse_ipv4(parts.next()?)?;
    if parts.next().is_some() {
        return Some(NicRoute::Bad);
    }
    Some(NicRoute::Save {
        spare_off: off,
        mode,
        prefix: prefix as u8,
        ipv4,
        gateway,
        dns,
    })
}

fn parse_u64_token(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 20 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn parse_ipv4(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut n = 0usize;
    for part in s.split('.') {
        if n == 4 {
            return None;
        }
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let v: u16 = part.parse().ok()?;
        if v > 255 {
            return None;
        }
        out[n] = v as u8;
        n += 1;
    }
    if n == 4 {
        Some(out)
    } else {
        None
    }
}

fn discover_nic(spare_off: u64) -> GuestCatalogHttp {
    let saved = crate::mgmt::guest_nic::panel_snapshot()
        .get(spare_off)
        .map(|r| r.mac);
    let mac = crate::mgmt::guest_dhcp::discover_mac(saved, spare_off);
    let offer = crate::mgmt::guest_dhcp::preview_offer(mac);
    let mut body = [0u8; 192];
    let mut w = JsonBuf::new(&mut body);
    match offer {
        Some(fields) => {
            w.s("{\"ok\":true,\"saved\":false,\"mac\":\"");
            write_mac(&mut w, mac);
            w.s("\",\"ip\":\"");
            write_ip(&mut w, fields.ipv4);
            w.s("\",\"px\":");
            w.u(u64::from(fields.prefix));
            w.s(",\"gw\":\"");
            write_ip(&mut w, fields.gateway);
            w.s("\",\"dns\":\"");
            write_ip(&mut w, fields.dns);
            w.s("\"}");
        }
        None => {
            w.s("{\"ok\":false,\"reason\":\"noffer\",\"mac\":\"");
            write_mac(&mut w, mac);
            w.s("\"}");
        }
    }
    let n = if w.fit { w.n } else { 0 };
    ready(200, &body[..n], None)
}

fn nic_rest(method: RestMethod, route: NicRoute, authed: bool) -> GuestCatalogHttp {
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    if !matches!(method, RestMethod::Post) {
        return GuestCatalogHttp::BadMethod;
    }
    let spare = crate::mgmt::megaraid::perc_spare_bytes();
    match route {
        NicRoute::Bad => GuestCatalogHttp::BadMethod,
        NicRoute::Discover(spare_off) => discover_nic(spare_off),
        NicRoute::Detach(spare_off) => {
            if crate::mgmt::guest_snap::is_busy(spare_off) {
                return ready(409, SNAPSHOTTING, None);
            }
            if crate::mgmt::guest_nic::panel_detach(spare_off) {
                crate::mgmt::megaraid::flush_nic_catalog();
                crate::audit_log!(crate::audit::AuditEvent::GuestNicDetached { spare_off });
                ready(200, b"{\"ok\":true,\"detached\":true}", None)
            } else {
                ready(404, b"{\"ok\":false,\"reason\":\"nonic\"}", None)
            }
        }
        NicRoute::Save {
            spare_off,
            mode,
            prefix,
            ipv4,
            gateway,
            dns,
        } => {
            if crate::mgmt::guest_snap::is_busy(spare_off) {
                return ready(409, SNAPSHOTTING, None);
            }
            match crate::mgmt::guest_nic::panel_save(
                spare,
                crate::mgmt::guest_nic::NicDraft {
                    spare_off,
                    mode,
                    prefix,
                    ipv4,
                    gateway,
                    dns,
                },
            ) {
                Ok(rec) => {
                    crate::mgmt::megaraid::flush_nic_catalog();
                    crate::audit_log!(crate::audit::AuditEvent::GuestNicSaved {
                        spare_off,
                        mode: mode as u8,
                    });
                    let mut body = [0u8; 96];
                    let mut w = JsonBuf::new(&mut body);
                    w.s("{\"ok\":true,\"mac\":\"");
                    write_mac(&mut w, rec.mac);
                    w.s("\"}");
                    let n = if w.fit { w.n } else { 0 };
                    ready(200, &body[..n], None)
                }
                Err(_) => ready(400, b"{\"ok\":false,\"reason\":\"addr\"}", None),
            }
        }
    }
}

enum PowerRoute {
    Shutdown,
    Reboot,
    Status,
}

/// `(ask, row)`. `row` is the spare offset a targeted request names
/// (0 is the 8 GiB window). None is the one running guest.
fn parse_power(path: &str) -> Option<(PowerRoute, Option<u64>)> {
    match path {
        "/perc/guests/power/shutdown" => return Some((PowerRoute::Shutdown, None)),
        "/perc/guests/power/reboot" => return Some((PowerRoute::Reboot, None)),
        "/perc/guests/power" => return Some((PowerRoute::Status, None)),
        _ => {}
    }
    let rest = path.strip_prefix("/perc/guests/disk/")?;
    let (off, kind) = rest.split_once("/power/")?;
    let off = parse_u64_token(off)?;
    match kind {
        "shutdown" => Some((PowerRoute::Shutdown, Some(off))),
        "reboot" => Some((PowerRoute::Reboot, Some(off))),
        _ => None,
    }
}

/// Slot a Stop or power request acts on. `Err` is the 409 body.
fn slot_for_request(row: Option<u64>) -> Result<usize, &'static [u8]> {
    use crate::mgmt::guest_slots::{only_running, slot_of_row, Only};
    match row {
        Some(off) => slot_of_row(off).ok_or(b"{\"ok\":false,\"reason\":\"idle\"}".as_slice()),
        None => match only_running() {
            Only::Slot(s) => Ok(s),
            Only::None => Err(b"{\"ok\":false,\"reason\":\"idle\"}"),
            Only::Many => Err(b"{\"ok\":false,\"reason\":\"which\"}"),
        },
    }
}

fn power_rest(
    method: RestMethod,
    ask: PowerRoute,
    row: Option<u64>,
    authed: bool,
) -> GuestCatalogHttp {
    use crate::mgmt::guest_power::{acked, pending, request, PowerAsk};
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    let want = match ask {
        PowerRoute::Status => {
            if !matches!(method, RestMethod::Get) {
                return GuestCatalogHttp::BadMethod;
            }
            None
        }
        PowerRoute::Shutdown => Some(PowerAsk::Shutdown),
        PowerRoute::Reboot => Some(PowerAsk::Reboot),
    };
    if want.is_some() && !matches!(method, RestMethod::Post) {
        return GuestCatalogHttp::BadMethod;
    }
    // With no guest on, a request keeps its old meaning: it is remembered
    // in the slot the next Start takes.
    if want.is_some() {
        if let Ok(s) = slot_for_request(row) {
            if crate::mgmt::guest_pause::power_refused(crate::mgmt::guest_pause::state_of(s)) {
                return ready(409, b"{\"ok\":false,\"reason\":\"paused\"}", None);
            }
        }
    }
    let slot = match slot_for_request(row) {
        Ok(s) => s,
        Err(body) if row.is_some() || body.ends_with(b"\"which\"}") => {
            return ready(409, body, None);
        }
        Err(_) => crate::mgmt::guest_slots::free_slot().unwrap_or(0),
    };
    if let Some(a) = want {
        if crate::mgmt::guest_slots::view(slot).on() && crate::mgmt::guest_agent::is_online(slot) {
            let dispatched = match a {
                PowerAsk::Shutdown => crate::mgmt::guest_agent::request_shutdown(slot),
                PowerAsk::Reboot => crate::mgmt::guest_agent::request_reboot(slot),
            };
            return match dispatched {
                Ok(()) => {
                    let name = match a {
                        PowerAsk::Shutdown => "shutdown",
                        PowerAsk::Reboot => "reboot",
                    };
                    let mut body = [0u8; 96];
                    let mut w = JsonBuf::new(&mut body);
                    w.s("{\"ok\":true,\"ask\":\"");
                    w.s(name);
                    w.s("\",\"via\":\"agent\",\"acked\":false}");
                    let n = if w.fit { w.n } else { 0 };
                    ready(200, &body[..n], None)
                }
                Err(e) => ready(409, crate::mgmt::guest_agent::refuse_body(e), None),
            };
        }
    }
    crate::guest::slot::with_slot(slot, || {
        if let Some(a) = want {
            request(a);
            crate::guest::slot::wake(slot);
        }
        let name = match pending() {
            Some(PowerAsk::Shutdown) => "shutdown",
            Some(PowerAsk::Reboot) => "reboot",
            None => "none",
        };
        let ack = if acked() { "true" } else { "false" };
        let mut body = [0u8; 96];
        let mut w = JsonBuf::new(&mut body);
        w.s("{\"ok\":true,\"ask\":\"");
        w.s(name);
        w.s("\",\"acked\":");
        w.s(ack);
        if want.is_some() {
            w.s(",\"via\":\"acpi\"");
        }
        w.s("}");
        let n = if w.fit { w.n } else { 0 };
        ready(200, &body[..n], None)
    })
}

enum AgentRoute {
    Status,
    Shutdown,
    Reboot,
    TimeSync,
}

fn parse_agent(path: &str) -> Option<(AgentRoute, Option<u64>)> {
    match path {
        GUEST_AGENT_PATH => return Some((AgentRoute::Status, None)),
        GUEST_AGENT_SHUTDOWN_PATH => return Some((AgentRoute::Shutdown, None)),
        GUEST_AGENT_REBOOT_PATH => return Some((AgentRoute::Reboot, None)),
        GUEST_AGENT_TIME_PATH => return Some((AgentRoute::TimeSync, None)),
        _ => {}
    }
    let rest = path.strip_prefix("/perc/guests/disk/")?;
    let (off, tail) = rest.split_once("/agent")?;
    let off = parse_u64_token(off)?;
    match tail {
        "" => Some((AgentRoute::Status, Some(off))),
        "/shutdown" => Some((AgentRoute::Shutdown, Some(off))),
        "/reboot" => Some((AgentRoute::Reboot, Some(off))),
        "/time-sync" => Some((AgentRoute::TimeSync, Some(off))),
        _ => None,
    }
}

fn agent_slot(row: Option<u64>) -> Result<usize, &'static [u8]> {
    slot_for_request(row)
}

fn write_agent_status(buf: &mut [u8], slot: usize) -> usize {
    let snap = crate::mgmt::guest_agent::snapshot(slot);
    let mut w = JsonBuf::new(buf);
    w.s("{\"ok\":true,\"online\":");
    w.s(if snap.online { "true" } else { "false" });
    w.s(",\"os\":\"");
    w.s(snap.os.as_str());
    w.s("\",\"version\":");
    w.u(u64::from(snap.version));
    w.s(",\"hostname\":\"");
    w.s(snap.hostname_str());
    w.s("\",\"ips\":[");
    for i in 0..snap.ip_count as usize {
        if i > 0 {
            w.s(",");
        }
        w.s("\"");
        let mut ip = [0u8; 16];
        let n = crate::mgmt::guest_agent::format_ipv4(snap.ips[i], &mut ip);
        if let Ok(s) = core::str::from_utf8(&ip[..n]) {
            w.s(s);
        }
        w.s("\"");
    }
    w.s("],\"age_s\":");
    w.u(snap.age_s);
    w.s(",\"time_synced\":");
    w.u(snap.time_synced_unix);
    w.s(",\"rx_frames\":");
    w.u(u64::from(snap.rx_frames));
    w.s(",\"tx_frames\":");
    w.u(u64::from(snap.tx_frames));
    w.s(",\"shutdown_acked\":");
    w.s(if snap.shutdown_acked { "true" } else { "false" });
    w.s(",\"reboot_acked\":");
    w.s(if snap.reboot_acked { "true" } else { "false" });
    w.s("}");
    if w.fit {
        w.n
    } else {
        0
    }
}

fn agent_rest(
    method: RestMethod,
    ask: AgentRoute,
    row: Option<u64>,
    authed: bool,
) -> GuestCatalogHttp {
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    match ask {
        AgentRoute::Status => {
            if !matches!(method, RestMethod::Get) {
                return GuestCatalogHttp::BadMethod;
            }
        }
        _ => {
            if !matches!(method, RestMethod::Post) {
                return GuestCatalogHttp::BadMethod;
            }
        }
    }
    let slot = match agent_slot(row) {
        Ok(s) => s,
        Err(body) => return ready(409, body, None),
    };
    if crate::mgmt::guest_pause::power_refused(crate::mgmt::guest_pause::state_of(slot))
        && !matches!(ask, AgentRoute::Status)
    {
        return ready(409, b"{\"ok\":false,\"reason\":\"paused\"}", None);
    }
    match ask {
        AgentRoute::Status => {
            let mut body = [0u8; 512];
            let n = write_agent_status(&mut body, slot);
            ready(200, &body[..n], None)
        }
        AgentRoute::Shutdown => match crate::mgmt::guest_agent::request_shutdown(slot) {
            Ok(()) => ready(
                200,
                b"{\"ok\":true,\"ask\":\"shutdown\",\"via\":\"agent\"}",
                None,
            ),
            Err(e) => ready(409, crate::mgmt::guest_agent::refuse_body(e), None),
        },
        AgentRoute::Reboot => match crate::mgmt::guest_agent::request_reboot(slot) {
            Ok(()) => ready(
                200,
                b"{\"ok\":true,\"ask\":\"reboot\",\"via\":\"agent\"}",
                None,
            ),
            Err(e) => ready(409, crate::mgmt::guest_agent::refuse_body(e), None),
        },
        AgentRoute::TimeSync => match crate::mgmt::guest_agent::request_time_sync(slot) {
            Ok(unix) => {
                let mut body = [0u8; 64];
                let mut w = JsonBuf::new(&mut body);
                w.s("{\"ok\":true,\"unix\":");
                w.u(unix);
                w.s("}");
                let n = if w.fit { w.n } else { 0 };
                ready(200, &body[..n], None)
            }
            Err(e) => ready(409, crate::mgmt::guest_agent::refuse_body(e), None),
        },
    }
}

enum BootNext {
    ClearAll,
    Window { delay: u16 },
    Disk { spare_off: u64, delay: u16 },
    Forget { spare_off: u64, kind: u8 },
    Bad,
}

fn parse_boot_next(path: &str) -> Option<BootNext> {
    if path == "/perc/guests/boot-next/clear" {
        return Some(BootNext::ClearAll);
    }
    if let Some(rest) = path.strip_prefix("/perc/guests/1/boot-next/") {
        if rest == "clear" {
            return Some(BootNext::Forget {
                spare_off: 0,
                kind: crate::mgmt::perc_boot_choice::CHOICE_BOOT,
            });
        }
        let delay = parse_u64_token(rest)?;
        if delay > u64::from(u16::MAX) {
            return Some(BootNext::Bad);
        }
        return Some(BootNext::Window {
            delay: delay as u16,
        });
    }
    let rest = path.strip_prefix("/perc/guests/disk/")?;
    let (off, tail) = rest.split_once("/boot-next/")?;
    let spare_off = parse_u64_token(off)?;
    if tail == "clear" {
        return Some(BootNext::Forget {
            spare_off,
            kind: crate::mgmt::perc_boot_choice::CHOICE_TAIL_BOOT,
        });
    }
    let delay = parse_u64_token(tail)?;
    if delay > u64::from(u16::MAX) {
        return Some(BootNext::Bad);
    }
    Some(BootNext::Disk {
        spare_off,
        delay: delay as u16,
    })
}

fn boot_next_rest(method: RestMethod, next: BootNext, authed: bool) -> GuestCatalogHttp {
    use crate::mgmt::guest_autostart::{clear, forget, remember, AutoEntry};
    use crate::mgmt::perc_boot_choice::{CHOICE_BOOT, CHOICE_TAIL_BOOT};
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    if !matches!(method, RestMethod::Post) {
        return GuestCatalogHttp::BadMethod;
    }
    let ok = match next {
        BootNext::Bad => return GuestCatalogHttp::BadMethod,
        BootNext::ClearAll => clear(),
        BootNext::Forget { spare_off, kind } => forget(spare_off, kind),
        BootNext::Window { delay } => remember(
            AutoEntry {
                spare_off: 0,
                disk_bytes: crate::mgmt::megaraid::PERC_IMAGE_BYTES,
                kind: CHOICE_BOOT,
            },
            delay,
        ),
        BootNext::Disk { spare_off, delay } => {
            if crate::mgmt::disk_store::is_template(spare_off) {
                return ready(409, b"{\"ok\":false,\"reason\":\"template\"}", None);
            }
            if crate::mgmt::disk_clone::is_busy(spare_off)
                || crate::mgmt::disk_store::is_cloning_extent(spare_off)
            {
                return ready(409, b"{\"ok\":false,\"reason\":\"cloning\"}", None);
            }
            if crate::mgmt::guest_snap::is_busy(spare_off) {
                return ready(409, SNAPSHOTTING, None);
            }
            let (tails, n) = discovered_tails();
            let Some(disk) = tails[..n].iter().find(|d| d.spare_off == spare_off) else {
                return ready(409, b"{\"ok\":false,\"reason\":\"nodisk\"}", None);
            };
            remember(
                AutoEntry {
                    spare_off: disk.spare_off,
                    disk_bytes: disk.disk_bytes,
                    kind: CHOICE_TAIL_BOOT,
                },
                delay,
            )
        }
    };
    if !ok {
        return ready(400, b"{\"ok\":false,\"reason\":\"list\"}", None);
    }
    crate::mgmt::megaraid::flush_autostart();
    ready(200, b"{\"ok\":true,\"boot_next\":true}", None)
}

fn parse_disk_off(path: &str) -> Option<u64> {
    let rest = path.strip_prefix("/perc/guests/disk/")?;
    let off = rest.strip_suffix("/start")?;
    if off.is_empty() || off.len() > 20 || !off.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    off.parse().ok()
}

fn parse_disk_stop(path: &str) -> Option<u64> {
    let rest = path.strip_prefix("/perc/guests/disk/")?;
    parse_u64_token(rest.strip_suffix("/stop")?)
}

fn parse_disk_pause(path: &str) -> Option<u64> {
    let rest = path.strip_prefix("/perc/guests/disk/")?;
    parse_u64_token(rest.strip_suffix("/pause")?)
}

fn parse_disk_resume(path: &str) -> Option<u64> {
    let rest = path.strip_prefix("/perc/guests/disk/")?;
    parse_u64_token(rest.strip_suffix("/resume")?)
}

fn pause_or_resume(
    method: RestMethod,
    authed: bool,
    row: Option<u64>,
    pause: bool,
) -> GuestCatalogHttp {
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    if !matches!(method, RestMethod::Post) {
        return GuestCatalogHttp::BadMethod;
    }
    let slot = match slot_for_request(row) {
        Ok(s) => s,
        Err(body) => return ready(409, body, None),
    };
    if crate::mgmt::guest_snap::holds_slot(slot) {
        return ready(409, SNAPSHOTTING, None);
    }
    let running = crate::mgmt::guest_slots::view(slot).on();
    let result = if pause {
        crate::mgmt::guest_pause::request_pause(slot, running)
    } else {
        crate::mgmt::guest_pause::request_resume(slot, running)
    };
    match result {
        Ok(()) => {
            if pause {
                ready(200, b"{\"ok\":true,\"paused\":true}", None)
            } else {
                ready(200, b"{\"ok\":true,\"paused\":false}", None)
            }
        }
        Err(e) => ready(409, crate::mgmt::guest_pause::refuse_body(e), None),
    }
}

/// Slot a Start of `want` takes. `Err` is the 200 body that answers
/// without starting anything: the disk is already in a slot, or every
/// slot has a guest.
fn slot_for_start(want: crate::mgmt::perc_boot_choice::VmcsGuest) -> Result<usize, &'static [u8]> {
    if crate::mgmt::guest_slots::slot_running(want).is_some() {
        return Err(b"{\"ok\":true,\"running\":true}");
    }
    crate::mgmt::guest_slots::free_slot().ok_or(b"{\"ok\":true,\"busy\":true}".as_slice())
}

/// Slot a new install takes: the lowest slot with no guest.
fn slot_for_install() -> Result<usize, &'static [u8]> {
    crate::mgmt::guest_slots::free_slot().ok_or(b"{\"ok\":true,\"busy\":true}".as_slice())
}

/// Slot 0's first Start is taken by the boot wait. Every other Start is
/// launched by the idle loop or, while a guest is running, by the guest
/// scheduler.
fn note_launch(slot: usize, restarted: bool) {
    if restarted || slot != 0 {
        crate::mgmt::perc_boot_choice::note_perc_relaunch();
    }
}

fn parse_linux(rest: &str) -> GuestRoute {
    let mut parts = rest.split('/');
    let Some(disk) = parts.next().and_then(parse_mib) else {
        return GuestRoute::Bad;
    };
    let ram = match parts.next() {
        None => crate::mgmt::guest_cpu::DEFAULT_RAM_MIB,
        Some(s) => match parse_mib(s) {
            Some(v) => v,
            None => return GuestRoute::Bad,
        },
    };
    let cpu = match parts.next() {
        None => 1,
        Some(s) => match parse_mib(s) {
            Some(v) if v <= u32::from(u8::MAX) => v as u8,
            _ => return GuestRoute::Bad,
        },
    };
    if parts.next().is_some() {
        return GuestRoute::Bad;
    }
    GuestRoute::Linux {
        disk_mib: disk,
        ram_mib: ram,
        cpu,
    }
}

fn parse_windows(rest: &str) -> GuestRoute {
    let mut parts = rest.split('/');
    let Some(disk) = parts.next().and_then(parse_mib) else {
        return GuestRoute::Bad;
    };
    let ram = match parts.next() {
        None => 4096,
        Some(s) => match parse_mib(s) {
            Some(v) => v,
            None => return GuestRoute::Bad,
        },
    };
    let cpu = match parts.next() {
        None => 2.min(crate::mgmt::guest_cpu::cpu_max()),
        Some(s) => match parse_mib(s) {
            Some(v) if v <= u32::from(u8::MAX) => v as u8,
            _ => return GuestRoute::Bad,
        },
    };
    if parts.next().is_some() {
        return GuestRoute::Bad;
    }
    GuestRoute::Windows {
        disk_mib: disk,
        ram_mib: ram,
        cpu,
    }
}

fn parse_mib(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 7 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn apply_action(action: CatalogAction) -> GuestCatalogHttp {
    apply_action_with_body(action, "")
}

fn linux_seed_from_body(
    body: &str,
) -> Result<Option<crate::mgmt::cloud_init::SeedSpec>, GuestCatalogHttp> {
    if body.trim().is_empty() {
        return Ok(None);
    }
    match crate::mgmt::cloud_init::parse_seed_json(
        body,
        crate::mgmt::cloud_init::SeedMode::Autoinstall,
    ) {
        Ok(input) => Ok(Some(input.spec)),
        Err(_) => Err(ready(400, b"{\"ok\":false,\"reason\":\"badseed\"}", None)),
    }
}

fn clone_seed_from_body(
    body: &str,
) -> Result<Option<crate::mgmt::cloud_init::SeedSpec>, GuestCatalogHttp> {
    if body.trim().is_empty() {
        return Ok(None);
    }
    match crate::mgmt::cloud_init::parse_seed_json(body, crate::mgmt::cloud_init::SeedMode::Cloud) {
        Ok(input) => Ok(Some(input.spec)),
        Err(_) => Err(ready(400, b"{\"ok\":false,\"reason\":\"badseed\"}", None)),
    }
}

fn persist_linux_seed(spare_off: u64, spec: crate::mgmt::cloud_init::SeedSpec) -> bool {
    match crate::mgmt::cloud_init::save(spare_off, spec) {
        Ok(_) => {
            crate::mgmt::megaraid::flush_seeds();
            true
        }
        Err(_) => false,
    }
}

fn restore_window_seed(prior: Option<crate::mgmt::cloud_init::SeedRecord>) {
    if let Some(rec) = prior {
        let _ = persist_linux_seed(0, rec.spec);
    } else if crate::mgmt::cloud_init::remove(0).is_some() {
        crate::mgmt::megaraid::flush_seeds();
    }
}

fn apply_action_with_body(action: CatalogAction, body: &str) -> GuestCatalogHttp {
    let installed = crate::mgmt::megaraid::perc_image_boot_latched();
    let spare = crate::mgmt::megaraid::perc_spare_bytes();
    if let CatalogAction::Windows {
        disk_mib,
        ram_mib,
        cpu,
    } = action
    {
        if crate::mgmt::disk_store::attached() {
            return create_windows(disk_mib, ram_mib, cpu, spare);
        }
    }
    let mut window_seed = None;
    let mut window_prior = None;
    let mut window_profile_prior = None;
    let mut window_profile_saved = false;
    if let CatalogAction::Linux {
        disk_mib,
        ram_mib,
        cpu,
    } = action
    {
        if !(2048..=16384).contains(&ram_mib) || ram_mib % 2 != 0 {
            return ready(400, b"{\"ok\":false,\"reason\":\"ram\"}", None);
        }
        let cap = crate::mgmt::guest_cpu::cpu_max();
        if cpu == 0 {
            return ready(400, b"{\"ok\":false,\"reason\":\"cpu\"}", None);
        }
        if cpu > cap {
            return cpu_refused(cpu, cap);
        }
        let seed = match linux_seed_from_body(body) {
            Ok(s) => s,
            Err(resp) => return resp,
        };
        if crate::mgmt::disk_store::attached() {
            let bytes = mib_to_bytes(disk_mib);
            let window_install = installed && bytes.is_some_and(|b| b <= SLICE1_WINDOW_BYTES);
            if !window_install {
                if seed.is_some() && !crate::mgmt::cloud_init::has_capacity_for(u64::MAX) {
                    return ready(409, b"{\"ok\":false,\"reason\":\"seedfull\"}", None);
                }
                return carve_linux_tail_seed(disk_mib, ram_mib, cpu, true, spare, seed);
            }
            if let Some(spec) = seed {
                if spec.mode == crate::mgmt::cloud_init::SeedMode::Autoinstall {
                    return ready(
                        409,
                        b"{\"ok\":false,\"reason\":\"window_autoinstall\"}",
                        None,
                    );
                }
                if !crate::mgmt::cloud_init::has_capacity_for(0) {
                    return ready(409, b"{\"ok\":false,\"reason\":\"seedfull\"}", None);
                }
                window_prior = crate::mgmt::cloud_init::get(0);
                if !persist_linux_seed(0, spec) {
                    return ready(409, b"{\"ok\":false,\"reason\":\"seedfull\"}", None);
                }
                window_seed = Some(spec);
            }
            let prior = crate::mgmt::guest_cpu::saved_profile(0);
            if linux_profile_needed(ram_mib, cpu) {
                if !crate::mgmt::guest_cpu::has_capacity_for(0) {
                    if window_seed.is_some() {
                        restore_window_seed(window_prior);
                    }
                    return ready(409, b"{\"ok\":false,\"reason\":\"cpu\"}", None);
                }
                window_profile_prior = Some(prior);
                if crate::mgmt::guest_cpu::save_profile(0, cpu, false, ram_mib).is_err() {
                    if window_seed.is_some() {
                        restore_window_seed(window_prior);
                    }
                    return ready(409, b"{\"ok\":false,\"reason\":\"cpu\"}", None);
                }
                crate::mgmt::megaraid::flush_guest_cpu();
                window_profile_saved = true;
            } else if prior.is_some() {
                crate::mgmt::guest_cpu::remove(0);
                crate::mgmt::megaraid::flush_guest_cpu();
                window_profile_prior = Some(prior);
                window_profile_saved = true;
            }
        } else if seed.is_some() || linux_profile_needed(ram_mib, cpu) {
            return ready(409, b"{\"ok\":false,\"reason\":\"nodisk\"}", None);
        }
    }
    let library = crate::mgmt::iso_library::high_end_held_bytes();
    let occupied = occupied_guest_end();
    let decided = match decide_with_layout(
        spare,
        SLICE1_WINDOW_BYTES,
        installed,
        occupied,
        library,
        action,
    ) {
        CatalogDecision::BootInstalled => store_choice(CHOICE_BOOT, installed),
        CatalogDecision::InstallLinux { .. } => store_choice(CHOICE_REINSTALL, installed),
        CatalogDecision::PlaceTail {
            spare_off,
            disk_bytes,
        } => match slot_for_install() {
            Ok(slot) => crate::guest::slot::with_slot(slot, || {
                store_tail(slot, installed, spare, spare_off, disk_bytes)
            }),
            Err(body) => ready(200, body, None),
        },
        CatalogDecision::Refuse(CatalogRefuse::NoGuest) => {
            ready(409, b"{\"ok\":false,\"reason\":\"noguest\"}", None)
        }
        CatalogDecision::Refuse(CatalogRefuse::WindowsLater) => {
            ready(409, b"{\"ok\":false,\"reason\":\"windows\"}", None)
        }
        CatalogDecision::Refuse(CatalogRefuse::BadDisk) => {
            ready(409, b"{\"ok\":false,\"reason\":\"baddisk\"}", None)
        }
        CatalogDecision::Refuse(CatalogRefuse::LargerThanWindow {
            disk_bytes,
            placeable_bytes,
        }) => {
            let mut body = [0u8; 576];
            let n = fill_window_json(&mut body, disk_bytes, placeable_bytes);
            ready(409, &body[..n], None)
        }
        CatalogDecision::Refuse(CatalogRefuse::LargerThanTail {
            disk_bytes,
            placeable_bytes,
        }) => {
            let mut body = [0u8; 576];
            let n = fill_tail_json(&mut body, disk_bytes, placeable_bytes);
            ready(409, &body[..n], None)
        }
    };
    let accepted = matches!(
        decided,
        GuestCatalogHttp::Ready {
            status: 200,
            audit_choice: Some(_),
            ..
        }
    );
    if window_profile_saved && !accepted {
        restore_window_profile(window_profile_prior.flatten());
    }
    if window_seed.is_some() {
        if accepted {
            return seed_true(decided);
        }
        restore_window_seed(window_prior);
    }
    decided
}

fn restore_window_profile(prior: Option<(u8, bool, u32)>) {
    if let Some((cpu, windows, ram_mib)) = prior {
        let _ = crate::mgmt::guest_cpu::restore_profile(0, cpu, windows, ram_mib);
    } else {
        crate::mgmt::guest_cpu::remove(0);
    }
    crate::mgmt::megaraid::flush_guest_cpu();
}

fn create_windows(disk_mib: u32, ram_mib: u32, cpu: u8, spare: u64) -> GuestCatalogHttp {
    if !crate::mgmt::iso_library::library_complete() {
        return ready(409, b"{\"ok\":false,\"reason\":\"noiso\"}", None);
    }
    if !(2048..=16384).contains(&ram_mib) || ram_mib % 2 != 0 {
        return ready(409, b"{\"ok\":false,\"reason\":\"ram\"}", None);
    }
    let cap = crate::mgmt::guest_cpu::cpu_max();
    if cpu == 0 || cpu > cap {
        return cpu_refused(cpu, cap);
    }
    if u64::from(disk_mib) < crate::mgmt::disk_store::DISK_MIN_MIB {
        return ready(409, b"{\"ok\":false,\"reason\":\"baddisk\"}", None);
    }
    let slot = match slot_for_install() {
        Ok(s) => s,
        Err(body) => return ready(200, body, None),
    };
    // A new Windows disk has no profile row yet. `u64::MAX` is not a spare
    // offset, so this is a free-row check before the spare is carved.
    if !crate::mgmt::guest_cpu::has_capacity_for(u64::MAX) {
        return ready(409, b"{\"ok\":false,\"reason\":\"cpu\"}", None);
    }
    match crate::mgmt::disk_store::carve(u64::from(disk_mib)) {
        Ok(e) => {
            if !crate::mgmt::guest_cpu::has_capacity_for(e.spare_off) {
                let _ = crate::mgmt::disk_store::delete_disk(e.spare_off);
                return ready(409, b"{\"ok\":false,\"reason\":\"cpu\"}", None);
            }
            if let Err(why) = crate::mgmt::guest_quota::admit_ram(e.spare_off, ram_mib) {
                let _ = crate::mgmt::disk_store::delete_disk(e.spare_off);
                return quota_refused(409, why);
            }
            if crate::mgmt::guest_cpu::save_profile(e.spare_off, cpu, true, ram_mib).is_err() {
                let _ = crate::mgmt::disk_store::delete_disk(e.spare_off);
                return ready(409, b"{\"ok\":false,\"reason\":\"cpu\"}", None);
            }
            crate::mgmt::megaraid::flush_guest_cpu();
            crate::guest::slot::with_slot(slot, || {
                let installed = crate::mgmt::megaraid::perc_image_boot_latched()
                    || crate::mgmt::disk_store::attached();
                let res = store_tail(slot, installed, spare, e.spare_off, e.disk_bytes);
                if matches!(res, GuestCatalogHttp::Ready { status, .. } if status != 200) {
                    let _ = crate::mgmt::disk_store::delete_disk(e.spare_off);
                    crate::mgmt::guest_cpu::remove(e.spare_off);
                    crate::mgmt::megaraid::flush_guest_cpu();
                }
                res
            })
        }
        Err("full") => ready(409, b"{\"ok\":false,\"reason\":\"full\"}", None),
        Err(_) => ready(409, b"{\"ok\":false,\"reason\":\"baddisk\"}", None),
    }
}

#[allow(dead_code)]
fn carve_linux_tail(disk_mib: u32, installed: bool, spare: u64) -> GuestCatalogHttp {
    carve_linux_tail_seed(
        disk_mib,
        crate::mgmt::guest_cpu::DEFAULT_RAM_MIB,
        1,
        installed,
        spare,
        None,
    )
}

fn linux_profile_needed(ram_mib: u32, cpu: u8) -> bool {
    ram_mib != crate::mgmt::guest_cpu::DEFAULT_RAM_MIB || cpu != 1
}

fn rollback_linux_tail(spare_off: u64, seed: bool, profile: bool) {
    if seed && crate::mgmt::cloud_init::remove(spare_off).is_some() {
        crate::mgmt::megaraid::flush_seeds();
    }
    if profile {
        crate::mgmt::guest_cpu::remove(spare_off);
        crate::mgmt::megaraid::flush_guest_cpu();
    }
    let _ = crate::mgmt::disk_store::delete_disk(spare_off);
}

fn carve_linux_tail_seed(
    disk_mib: u32,
    ram_mib: u32,
    cpu: u8,
    installed: bool,
    spare: u64,
    seed: Option<crate::mgmt::cloud_init::SeedSpec>,
) -> GuestCatalogHttp {
    let slot = match slot_for_install() {
        Ok(s) => s,
        Err(body) => return ready(200, body, None),
    };
    let profile = linux_profile_needed(ram_mib, cpu);
    if profile && !crate::mgmt::guest_cpu::has_capacity_for(u64::MAX) {
        return ready(409, b"{\"ok\":false,\"reason\":\"cpu\"}", None);
    }
    match crate::mgmt::disk_store::carve(u64::from(disk_mib)) {
        Ok(e) => {
            if let Some(spec) = seed {
                if !persist_linux_seed(e.spare_off, spec) {
                    let _ = crate::mgmt::disk_store::delete_disk(e.spare_off);
                    return ready(409, b"{\"ok\":false,\"reason\":\"seedfull\"}", None);
                }
            }
            if profile {
                if !crate::mgmt::guest_cpu::has_capacity_for(e.spare_off) {
                    rollback_linux_tail(e.spare_off, seed.is_some(), false);
                    return ready(409, b"{\"ok\":false,\"reason\":\"cpu\"}", None);
                }
                if crate::mgmt::guest_cpu::save_profile(e.spare_off, cpu, false, ram_mib).is_err() {
                    rollback_linux_tail(e.spare_off, seed.is_some(), false);
                    return ready(409, b"{\"ok\":false,\"reason\":\"cpu\"}", None);
                }
                crate::mgmt::megaraid::flush_guest_cpu();
            }
            let res = crate::guest::slot::with_slot(slot, || {
                store_tail(slot, installed, spare, e.spare_off, e.disk_bytes)
            });
            if matches!(
                res,
                GuestCatalogHttp::Ready {
                    status: 200,
                    audit_choice: Some(_),
                    ..
                }
            ) {
                return if seed.is_some() { seed_true(res) } else { res };
            }
            rollback_linux_tail(e.spare_off, seed.is_some(), profile);
            res
        }
        Err("full") => ready(409, b"{\"ok\":false,\"reason\":\"full\"}", None),
        Err(_) => ready(409, b"{\"ok\":false,\"reason\":\"baddisk\"}", None),
    }
}

fn seed_true(res: GuestCatalogHttp) -> GuestCatalogHttp {
    match res {
        GuestCatalogHttp::Ready {
            status,
            mut body,
            len,
            audit_choice,
        } if status == 200 && len > 0 && body[len - 1] == b'}' => {
            let extra = b"\"seed\":true}";
            if len + extra.len() > body.len() {
                return GuestCatalogHttp::Ready {
                    status,
                    body,
                    len,
                    audit_choice,
                };
            }
            body[len - 1] = b',';
            body[len..len + extra.len()].copy_from_slice(extra);
            GuestCatalogHttp::Ready {
                status,
                body,
                len: len + extra.len(),
                audit_choice,
            }
        }
        other => other,
    }
}

enum CloneRoute {
    Start(u64),
    Status,
    Cancel,
}

fn parse_clone_route(path: &str) -> Option<CloneRoute> {
    let _ = (DISK_CLONE_PATH, CLONE_STATUS_PATH, CLONE_CANCEL_PATH);
    if path == "/perc/clone/status" {
        return Some(CloneRoute::Status);
    }
    if path == "/perc/clone/cancel" {
        return Some(CloneRoute::Cancel);
    }
    let rest = path.strip_prefix("/perc/disks/")?;
    let off = parse_u64_token(rest.strip_suffix("/clone")?)?;
    Some(CloneRoute::Start(off))
}

fn clone_rest(method: RestMethod, route: CloneRoute, authed: bool, body: &str) -> GuestCatalogHttp {
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    match route {
        CloneRoute::Status => {
            if !matches!(method, RestMethod::Get) {
                return GuestCatalogHttp::BadMethod;
            }
            let mut buf = [0u8; 256];
            let n = crate::mgmt::disk_clone::status_json(&mut buf);
            ready(200, &buf[..n], None)
        }
        CloneRoute::Cancel => {
            if !matches!(method, RestMethod::Post) {
                return GuestCatalogHttp::BadMethod;
            }
            if crate::mgmt::disk_clone::cancel_clone() {
                ready(200, b"{\"ok\":true,\"canceled\":true}", None)
            } else {
                ready(409, b"{\"ok\":false,\"reason\":\"idle\"}", None)
            }
        }
        CloneRoute::Start(off) => {
            if !matches!(method, RestMethod::Post) {
                return GuestCatalogHttp::BadMethod;
            }
            let seed = match clone_seed_from_body(body) {
                Ok(s) => s,
                Err(e) => return e,
            };
            match crate::mgmt::disk_clone::start_clone(off, seed) {
                Ok((dst_off, total_bytes)) => {
                    let mut buf = [0u8; 192];
                    let mut w = JsonBuf::new(&mut buf);
                    w.s("{\"ok\":true,\"src_off\":");
                    w.u(off);
                    w.s(",\"dst_off\":");
                    w.u(dst_off);
                    w.s(",\"total_bytes\":");
                    w.u(total_bytes);
                    w.s("}");
                    let n = if w.fit { w.n } else { 0 };
                    ready(200, &buf[..n], None)
                }
                Err(reason) => {
                    let mut buf = [0u8; 64];
                    let mut w = JsonBuf::new(&mut buf);
                    w.s("{\"ok\":false,\"reason\":\"");
                    w.s(reason);
                    w.s("\"}");
                    let n = if w.fit { w.n } else { 0 };
                    let status = if reason == "missing" { 404 } else { 409 };
                    ready(status, &buf[..n], None)
                }
            }
        }
    }
}

enum SnapRoute {
    List,
    Status,
    Cancel,
    Create(u64),
    Revert(u32),
    Delete(u32),
}

fn parse_snap_route(path: &str) -> Option<SnapRoute> {
    let _ = (SNAP_CREATE_PATH, SNAP_REVERT_PATH, SNAP_DELETE_PATH);
    match path {
        SNAP_LIST_PATH => return Some(SnapRoute::List),
        SNAP_STATUS_PATH => return Some(SnapRoute::Status),
        SNAP_CANCEL_PATH => return Some(SnapRoute::Cancel),
        _ => {}
    }
    if let Some(rest) = path.strip_prefix("/perc/disks/") {
        return parse_u64_token(rest.strip_suffix("/snapshots")?).map(SnapRoute::Create);
    }
    let rest = path.strip_prefix("/perc/snapshots/")?;
    // An id past u32 names no snapshot.
    let id = |t: &str| parse_u64_token(t).map(|v| u32::try_from(v).unwrap_or(0));
    match rest.strip_suffix("/revert") {
        Some(t) => id(t).map(SnapRoute::Revert),
        None => id(rest).map(SnapRoute::Delete),
    }
}

fn snap_refuse(reason: &'static str) -> GuestCatalogHttp {
    let mut buf = [0u8; 64];
    let mut w = JsonBuf::new(&mut buf);
    w.s("{\"ok\":false,\"reason\":\"");
    w.s(reason);
    w.s("\"}");
    let n = if w.fit { w.n } else { 0 };
    let status = match reason {
        "name" | "json" => 400,
        "nosnap" => 404,
        _ => 409,
    };
    ready(status, &buf[..n], None)
}

fn snap_rest(method: RestMethod, route: SnapRoute, authed: bool, body: &str) -> GuestCatalogHttp {
    use crate::mgmt::guest_snap as snap;
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    let mut buf = [0u8; 96];
    let mut w = JsonBuf::new(&mut buf);
    match (route, method) {
        (SnapRoute::List, RestMethod::Get) => {
            let mut list = [0u8; snap::LIST_CAP];
            let n = snap::list_json(&mut list);
            return ready(200, &list[..n], None);
        }
        (SnapRoute::Status, RestMethod::Get) => {
            let mut st = [0u8; snap::STATUS_CAP];
            let n = snap::status_json(&mut st);
            return ready(200, &st[..n], None);
        }
        (SnapRoute::Cancel, RestMethod::Post) => {
            return match snap::cancel() {
                Ok(()) => ready(200, b"{\"ok\":true,\"canceled\":true}", None),
                Err(e) => snap_refuse(e),
            };
        }
        (SnapRoute::Create(off), RestMethod::Post) => {
            match snap::parse_create(body).and_then(|(name, mem)| snap::start_create(off, name, mem)) {
                Ok(id) => {
                    w.s("{\"ok\":true,\"snap_id\":");
                    w.u(u64::from(id));
                    w.s("}");
                }
                Err(e) => return snap_refuse(e),
            }
        }
        (SnapRoute::Revert(id), RestMethod::Post) => {
            match snap::parse_revert(body).and_then(|d| snap::start_revert(id, d)) {
                Ok(mode) => {
                    w.s("{\"ok\":true,\"snap_id\":");
                    w.u(u64::from(id));
                    w.s(",\"mode\":\"");
                    w.s(mode);
                    w.s("\"}");
                }
                Err(e) => return snap_refuse(e),
            }
        }
        (SnapRoute::Delete(id), RestMethod::Delete) => {
            if let Err(e) = snap::delete(id) {
                return snap_refuse(e);
            }
            w.s("{\"ok\":true,\"deleted\":");
            w.u(u64::from(id));
            w.s("}");
        }
        _ => return GuestCatalogHttp::BadMethod,
    }
    let n = if w.fit { w.n } else { 0 };
    ready(200, &buf[..n], None)
}

fn parse_seed_route(path: &str) -> Option<u64> {
    let _ = GUEST_DISK_SEED_PATH;
    let rest = path.strip_prefix("/perc/guests/disk/")?;
    parse_u64_token(rest.strip_suffix("/seed")?)
}

fn disk_known(off: u64) -> bool {
    if off == 0 {
        return crate::mgmt::megaraid::perc_image_boot_latched()
            || crate::mgmt::disk_store::attached();
    }
    if crate::mgmt::disk_store::disk_known(off) {
        return true;
    }
    let (tails, n) = discovered_tails();
    tails[..n].iter().any(|d| d.spare_off == off)
}

fn disk_running(off: u64) -> bool {
    crate::mgmt::guest_slots::slot_running(if off == 0 {
        crate::mgmt::perc_boot_choice::VmcsGuest::Window
    } else {
        crate::mgmt::perc_boot_choice::VmcsGuest::Tail(off)
    })
    .is_some()
}

fn seed_rest(method: RestMethod, off: u64, authed: bool, body: &str) -> GuestCatalogHttp {
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    if !disk_known(off) {
        return ready(409, b"{\"ok\":false,\"reason\":\"nodisk\"}", None);
    }
    match method {
        RestMethod::Get => {
            let mut buf = [0u8; 384];
            let mut w = JsonBuf::new(&mut buf);
            if let Some(rec) = crate::mgmt::cloud_init::get(off) {
                w.s("{\"ok\":true,\"present\":true,\"hostname\":\"");
                w.s(rec.spec.hostname_str());
                w.s("\",\"username\":\"");
                w.s(rec.spec.username_str());
                w.s("\",\"mode\":\"");
                w.s(rec.spec.mode.as_str());
                w.s("\",\"key_len\":");
                w.u(u64::from(rec.spec.ssh_key_len));
                w.s("}");
            } else {
                w.s("{\"ok\":true,\"present\":false}");
            }
            let n = if w.fit { w.n } else { 0 };
            ready(200, &buf[..n], None)
        }
        RestMethod::Post => {
            if disk_running(off) {
                return ready(409, b"{\"ok\":false,\"reason\":\"running\"}", None);
            }
            if crate::mgmt::disk_store::is_template(off) {
                return ready(409, b"{\"ok\":false,\"reason\":\"template\"}", None);
            }
            if crate::mgmt::disk_clone::is_busy(off)
                || crate::mgmt::disk_store::is_cloning_extent(off)
            {
                return ready(409, b"{\"ok\":false,\"reason\":\"cloning\"}", None);
            }
            if crate::mgmt::guest_snap::is_busy(off) {
                return ready(409, SNAPSHOTTING, None);
            }
            if crate::mgmt::guest_cpu::is_windows(off) {
                return ready(409, b"{\"ok\":false,\"reason\":\"windows\"}", None);
            }
            let spec = match crate::mgmt::cloud_init::parse_seed_json(
                body,
                crate::mgmt::cloud_init::SeedMode::Cloud,
            ) {
                Ok(input) => input.spec,
                Err(_) => return ready(400, b"{\"ok\":false,\"reason\":\"badseed\"}", None),
            };
            match crate::mgmt::cloud_init::save(off, spec) {
                Ok(_) => {
                    crate::mgmt::megaraid::flush_seeds();
                    ready(200, b"{\"ok\":true,\"present\":true}", None)
                }
                Err(_) => ready(409, b"{\"ok\":false,\"reason\":\"seedfull\"}", None),
            }
        }
        RestMethod::Delete => {
            if disk_running(off) {
                return ready(409, b"{\"ok\":false,\"reason\":\"running\"}", None);
            }
            if crate::mgmt::disk_store::is_template(off) {
                return ready(409, b"{\"ok\":false,\"reason\":\"template\"}", None);
            }
            if crate::mgmt::disk_clone::is_busy(off)
                || crate::mgmt::disk_store::is_cloning_extent(off)
            {
                return ready(409, b"{\"ok\":false,\"reason\":\"cloning\"}", None);
            }
            if crate::mgmt::guest_snap::is_busy(off) {
                return ready(409, SNAPSHOTTING, None);
            }
            if crate::mgmt::cloud_init::remove(off).is_some() {
                crate::mgmt::megaraid::flush_seeds();
            }
            ready(200, b"{\"ok\":true,\"cleared\":true}", None)
        }
        _ => GuestCatalogHttp::BadMethod,
    }
}

/// `(spare_off, mount)`. `Err` is a Tools route with a bad offset.
fn parse_tools_route(path: &str) -> Option<Result<(u64, bool), ()>> {
    let _ = (GUEST_DISK_TOOLS_MOUNT_PATH, GUEST_DISK_TOOLS_UNMOUNT_PATH);
    let (off, verb) = path.strip_prefix("/perc/guests/disk/")?.split_once("/tools/")?;
    let mount = match verb {
        "mount" => true,
        "unmount" => false,
        _ => return None,
    };
    Some(parse_u64_token(off).map(|o| (o, mount)).ok_or(()))
}

/// Mount or eject the Tools ISO. A Windows guest whose ATAPI tray is
/// visible changes live. Every other running guest takes it on reboot.
fn tools_rest(method: RestMethod, route: Result<(u64, bool), ()>, authed: bool) -> GuestCatalogHttp {
    use crate::devices::ide_cdrom;
    use crate::mgmt::guest_tools;
    if !authed {
        return GuestCatalogHttp::Unauthorized;
    }
    if !matches!(method, RestMethod::Post) {
        return GuestCatalogHttp::BadMethod;
    }
    let Ok((off, mount)) = route else {
        return GuestCatalogHttp::BadMethod;
    };
    let known = if off == 0 {
        crate::mgmt::megaraid::perc_image_boot_latched()
    } else {
        let (tails, n) = discovered_tails();
        tails[..n].iter().any(|d| d.spare_off == off)
    };
    if !known {
        return ready(404, b"{\"ok\":false,\"reason\":\"nodisk\"}", None);
    }
    if crate::mgmt::disk_store::is_template(off) {
        return ready(409, b"{\"ok\":false,\"reason\":\"template\"}", None);
    }
    if crate::mgmt::disk_clone::is_busy(off) || crate::mgmt::disk_store::is_cloning_extent(off) {
        return ready(409, b"{\"ok\":false,\"reason\":\"cloning\"}", None);
    }
    if crate::mgmt::guest_snap::is_busy(off) {
        return ready(409, SNAPSHOTTING, None);
    }
    if !mount {
        guest_tools::disarm(off);
    } else if !guest_tools::arm(off) {
        return ready(409, b"{\"ok\":false,\"reason\":\"full\"}", None);
    }
    let (mut live, mut pending) = (false, false);
    if let Some(slot) = crate::mgmt::guest_slots::slot_of_row(off) {
        if crate::mgmt::guest_cpu::is_windows(off) && ide_cdrom::tools_tray_visible(slot) {
            live = if mount {
                ide_cdrom::insert_tools_live(slot)
            } else {
                ide_cdrom::eject_tools_live(slot)
            };
        }
        pending = !live && guest_tools::slot_mounted_at(slot) != mount;
    }
    let flag = |v: bool| if v { "true" } else { "false" };
    let mut buf = [0u8; 96];
    let mut w = JsonBuf::new(&mut buf);
    w.s("{\"ok\":true,\"mounted\":");
    w.s(flag(mount));
    w.s(",\"live\":");
    w.s(flag(live));
    w.s(",\"pending_reboot\":");
    w.s(flag(pending));
    w.s("}");
    let n = if w.fit { w.n } else { 0 };
    ready(200, &buf[..n], None)
}

fn start_tail() -> GuestCatalogHttp {
    use super::perc_boot_choice::{
        apply_tail_boot_choice, PercChoiceApply, VmcsGuest, CHOICE_TAIL_BOOT,
    };
    let off = crate::mgmt::megaraid::PERC_IMAGE_BYTES;
    if crate::mgmt::disk_store::is_template(off) {
        return ready(409, b"{\"ok\":false,\"reason\":\"template\"}", None);
    }
    if crate::mgmt::disk_clone::is_busy(off) || crate::mgmt::disk_store::is_cloning_extent(off) {
        return ready(409, b"{\"ok\":false,\"reason\":\"cloning\"}", None);
    }
    if crate::mgmt::guest_snap::is_busy(off) {
        return ready(409, SNAPSHOTTING, None);
    }
    if crate::mgmt::backup::is_busy(off) {
        return ready(409, BACKING_UP, None);
    }
    if crate::mgmt::nfs_store::is_busy_disk(off) {
        return ready(409, NFS_BUSY, None);
    }
    if crate::mgmt::iscsi_store::is_busy_disk(off) {
        return ready(409, ISCSI_BUSY, None);
    }
    let slot = match slot_for_start(VmcsGuest::Tail(off)) {
        Ok(s) => s,
        Err(body) => return ready(200, body, None),
    };
    let installed = crate::mgmt::megaraid::perc_image_boot_latched();
    let spare = crate::mgmt::megaraid::perc_spare_bytes();
    let disk_bytes = known_tail_bytes(spare, installed);
    if let Some((need, online)) = crate::mgmt::guest_cpu::start_refusal(off) {
        return cpu_refused(need, online);
    }
    if crate::mgmt::guest_cpu::ram_refusal(off) {
        return quota_refused(409, "ram_cap");
    }
    crate::guest::slot::with_slot(slot, || {
        let restarted = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
        match apply_tail_boot_choice(installed, spare, disk_bytes) {
            PercChoiceApply::Accepted => {
                note_launch(slot, restarted);
                crate::boot::raynu_f_flag::request_installed_boot();
                crate::mgmt::guest_nic_start::on_accepted_start(off);
                crate::mgmt::guest_cpu::on_accepted_start(off);
                crate::mgmt::cloud_init::on_accepted_start(off);
                let mut body = [0u8; 128];
                let mut w = JsonBuf::new(&mut body);
                w.s("{\"ok\":true,\"choice\":\"tailboot\",\"spare_off\":");
                w.u(off);
                w.s(",\"disk_bytes\":");
                w.u(disk_bytes);
                w.s("}");
                let n = if w.fit { w.n } else { 0 };
                ready(200, &body[..n], Some(CHOICE_TAIL_BOOT))
            }
            PercChoiceApply::NoImage => ready(409, b"{\"ok\":false,\"reason\":\"notail\"}", None),
            PercChoiceApply::AlreadyChosen => {
                ready(409, b"{\"ok\":false,\"reason\":\"chosen\"}", None)
            }
        }
    })
}

fn start_disk_at(spare_off: u64) -> GuestCatalogHttp {
    use super::perc_boot_choice::{apply_tail_boot_at, PercChoiceApply, CHOICE_TAIL_BOOT};
    let installed =
        crate::mgmt::megaraid::perc_image_boot_latched() || crate::mgmt::disk_store::attached();
    let spare = crate::mgmt::megaraid::perc_spare_bytes();
    let (tails, n) = discovered_tails();
    let Some(disk) = tails[..n].iter().find(|d| d.spare_off == spare_off) else {
        return ready(409, b"{\"ok\":false,\"reason\":\"nodisk\"}", None);
    };
    if crate::mgmt::disk_store::is_template(spare_off) {
        return ready(409, b"{\"ok\":false,\"reason\":\"template\"}", None);
    }
    if crate::mgmt::disk_clone::is_busy(spare_off)
        || crate::mgmt::disk_store::is_cloning_extent(spare_off)
    {
        return ready(409, b"{\"ok\":false,\"reason\":\"cloning\"}", None);
    }
    if crate::mgmt::guest_snap::is_busy(spare_off) {
        return ready(409, SNAPSHOTTING, None);
    }
    if crate::mgmt::backup::is_busy(spare_off) {
        return ready(409, BACKING_UP, None);
    }
    if crate::mgmt::nfs_store::is_busy_disk(spare_off) {
        return ready(409, NFS_BUSY, None);
    }
    if crate::mgmt::iscsi_store::is_busy_disk(spare_off) {
        return ready(409, ISCSI_BUSY, None);
    }
    let slot = match slot_for_start(crate::mgmt::perc_boot_choice::VmcsGuest::Tail(spare_off)) {
        Ok(s) => s,
        Err(body) => return ready(200, body, None),
    };
    if let Some((need, online)) = crate::mgmt::guest_cpu::start_refusal(spare_off) {
        return cpu_refused(need, online);
    }
    if crate::mgmt::guest_cpu::ram_refusal(spare_off) {
        return quota_refused(409, "ram_cap");
    }
    crate::guest::slot::with_slot(slot, || {
        let restarted = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
        match apply_tail_boot_at(installed, spare, disk.spare_off, disk.disk_bytes) {
            PercChoiceApply::Accepted => {
                note_launch(slot, restarted);
                crate::boot::raynu_f_flag::request_installed_boot();
                crate::mgmt::guest_nic_start::on_accepted_start(disk.spare_off);
                crate::mgmt::guest_cpu::on_accepted_start(disk.spare_off);
                crate::mgmt::cloud_init::on_accepted_start(disk.spare_off);
                let mut body = [0u8; 192];
                let mut w = JsonBuf::new(&mut body);
                w.s("{\"ok\":true,\"choice\":\"tailboot\",\"spare_off\":");
                w.u(disk.spare_off);
                w.s(",\"disk_bytes\":");
                w.u(disk.disk_bytes);
                w.s("}");
                let len = if w.fit { w.n } else { 0 };
                ready(200, &body[..len], Some(CHOICE_TAIL_BOOT))
            }
            PercChoiceApply::NoImage => ready(409, b"{\"ok\":false,\"reason\":\"notail\"}", None),
            PercChoiceApply::AlreadyChosen => {
                ready(409, b"{\"ok\":false,\"reason\":\"chosen\"}", None)
            }
        }
    })
}

/// Stop one guest. `row` names its disk; None is the one running guest.
fn stop_guest(row: Option<u64>) -> GuestCatalogHttp {
    let slot = match slot_for_request(row) {
        Ok(s) => s,
        Err(body) => return ready(409, body, None),
    };
    if crate::mgmt::guest_snap::holds_slot(slot) {
        return ready(409, SNAPSHOTTING, None);
    }
    let asked =
        crate::guest::slot::with_slot(slot, || crate::mgmt::perc_boot_choice::request_guest_stop());
    if asked {
        crate::guest::slot::wake(slot);
        ready(200, b"{\"ok\":true,\"choice\":\"stop\"}", None)
    } else {
        ready(409, b"{\"ok\":false,\"reason\":\"idle\"}", None)
    }
}

fn store_tail(
    slot: usize,
    installed: bool,
    spare_bytes: u64,
    spare_off: u64,
    disk_bytes: u64,
) -> GuestCatalogHttp {
    if crate::mgmt::guest_cpu::ram_refusal(spare_off) {
        return quota_refused(409, "ram_cap");
    }
    let restarted = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
    match apply_tail_choice(installed, spare_bytes, spare_off, disk_bytes) {
        PercChoiceApply::Accepted => {
            note_launch(slot, restarted);
            let _ = crate::mgmt::iso_library::choose_held_library();
            crate::boot::raynu_f_flag::request_from_spa();
            crate::mgmt::guest_cpu::on_accepted_start(spare_off);
            crate::mgmt::guest_nic_start::on_accepted_start(spare_off);
            crate::mgmt::cloud_init::on_accepted_start(spare_off);
            let mut body = [0u8; 576];
            let n = fill_tail_ok(&mut body, spare_off, disk_bytes);
            ready(200, &body[..n], Some(CHOICE_TAIL))
        }
        PercChoiceApply::NoImage => ready(409, b"{\"ok\":false,\"reason\":\"noimage\"}", None),
        PercChoiceApply::AlreadyChosen => ready(409, b"{\"ok\":false,\"reason\":\"chosen\"}", None),
    }
}

fn store_choice(choice: u8, installed: bool) -> GuestCatalogHttp {
    if crate::mgmt::backup::is_busy(0) {
        return ready(409, BACKING_UP, None);
    }
    if crate::mgmt::nfs_store::is_busy_disk(0) {
        return ready(409, NFS_BUSY, None);
    }
    if crate::mgmt::iscsi_store::is_busy_disk(0) {
        return ready(409, ISCSI_BUSY, None);
    }
    let slot = if choice == CHOICE_BOOT {
        slot_for_start(crate::mgmt::perc_boot_choice::VmcsGuest::Window)
    } else if crate::mgmt::guest_slots::slot_running(
        crate::mgmt::perc_boot_choice::VmcsGuest::Window,
    )
    .is_some()
    {
        // A reinstall writes the window. The guest on it is still running.
        Err(b"{\"ok\":true,\"running\":true}".as_slice())
    } else {
        slot_for_install()
    };
    let slot = match slot {
        Ok(s) => s,
        Err(body) => return ready(200, body, None),
    };
    if let Some((need, online)) = crate::mgmt::guest_cpu::start_refusal(0) {
        return cpu_refused(need, online);
    }
    if crate::mgmt::guest_cpu::ram_refusal(0) {
        return quota_refused(409, "ram_cap");
    }
    crate::guest::slot::with_slot(slot, || {
        let restarted = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
        match apply_spa_choice(installed, choice) {
            PercChoiceApply::Accepted => {
                note_launch(slot, restarted);
                if choice == CHOICE_REINSTALL {
                    let _ = crate::mgmt::iso_library::choose_held_library();
                    crate::boot::raynu_f_flag::request_from_spa();
                } else {
                    crate::boot::raynu_f_flag::request_installed_boot();
                    crate::mgmt::guest_nic_start::on_accepted_start(0);
                }
                crate::mgmt::guest_cpu::on_accepted_start(0);
                crate::mgmt::cloud_init::on_accepted_start(0);
                let body: &[u8] = if choice == CHOICE_REINSTALL {
                    b"{\"ok\":true,\"choice\":\"reinstall\"}"
                } else {
                    b"{\"ok\":true,\"choice\":\"boot\"}"
                };
                ready(200, body, Some(choice))
            }
            PercChoiceApply::NoImage => ready(409, b"{\"ok\":false,\"reason\":\"noimage\"}", None),
            PercChoiceApply::AlreadyChosen => {
                ready(409, b"{\"ok\":false,\"reason\":\"chosen\"}", None)
            }
        }
    })
}

fn ready(status: u16, body: &[u8], audit_choice: Option<u8>) -> GuestCatalogHttp {
    let mut buf = [0u8; CATALOG_BODY_CAP];
    let n = body.len().min(buf.len());
    buf[..n].copy_from_slice(&body[..n]);
    GuestCatalogHttp::Ready {
        status,
        len: n,
        body: buf,
        audit_choice,
    }
}

/// Window plus any free-tail disk already known. The library starts after this.
pub fn occupied_guest_end() -> u64 {
    let (tails, n) = discovered_tails();
    let mut end = occupied_from_tails(&tails[..n]);
    // A tail that is being installed has no GPT yet. Every slot's armed
    // tail counts, so a second install is never placed on top of the first.
    for slot in 0..crate::guest::slot::MAX_GUESTS {
        let armed = crate::guest::slot::with_slot(slot, crate::mgmt::perc_boot_choice::armed_tail);
        if let Some((off, bytes)) = armed {
            end = end.max(off.saturating_add(bytes));
        }
    }
    end
}

/// The `GET /perc/guests` object. Zero when `buf` is too small. The
/// Overview poll embeds it (`/host/overview`).
pub fn list_json(buf: &mut [u8]) -> usize {
    fill_list_json(buf)
}

fn fill_list_json(buf: &mut [u8]) -> usize {
    let installed = crate::mgmt::megaraid::perc_image_boot_latched();
    let spare = crate::mgmt::megaraid::perc_spare_bytes();
    let numbers = catalog_numbers(spare, SLICE1_WINDOW_BYTES, installed);
    let views = crate::mgmt::guest_slots::views();
    // The boot wait is on slot 0. It ends with the first Start.
    let waiting = perc_spa_wait_required(installed, views[0].choice);
    let (tails, n) = discovered_tails();
    write_list_json(buf, numbers, waiting, &views, installed, &tails[..n])
}

/// One GPT header sector at guest LBA 1 of a disk that starts at the 8 GiB mark.
/// `backup` LBA is at offset 32. Returns the guest disk size, or `None`.
pub fn tail_bytes_from_gpt(sector: &[u8], spare_bytes: u64) -> Option<u64> {
    if sector.len() < 40 || &sector[..8] != b"EFI PART" {
        return None;
    }
    let backup = u64::from_le_bytes(sector[32..40].try_into().ok()?);
    let bytes = backup.checked_add(1)?.checked_mul(512)?;
    if bytes <= SLICE1_WINDOW_BYTES || bytes % 512 != 0 {
        return None;
    }
    if SLICE1_WINDOW_BYTES.saturating_add(bytes) > spare_bytes {
        return None;
    }
    Some(bytes)
}

/// One installed guest disk. `spare_off` is its first byte on RAYNU-SPARE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoundDisk {
    pub spare_off: u64,
    pub disk_bytes: u64,
}

pub const GUEST_DISK_MAX: usize = crate::mgmt::disk_store::DATASTORE_DISK_MAX;

/// Disk size from a GPT header at `cursor`, if the disk ends at or before `limit`.
///
/// `lba1` is the header sector (guest LBA 1). The backup LBA is the last
/// sector of that disk, not a spare LBA. A disk that is not larger than the
/// 8 GiB window is not a tail.
pub fn disk_bytes_at(cursor: u64, lba1: &[u8], limit: u64) -> Option<u64> {
    if lba1.len() < 40 || &lba1[..8] != b"EFI PART" || cursor % 512 != 0 || limit < cursor {
        return None;
    }
    let backup = u64::from_le_bytes(lba1[32..40].try_into().ok()?);
    let bytes = backup.checked_add(1)?.checked_mul(512)?;
    if bytes <= SLICE1_WINDOW_BYTES || bytes % 512 != 0 {
        return None;
    }
    let end = cursor.checked_add(bytes)?;
    if end > limit {
        return None;
    }
    Some(bytes)
}

/// Walk GPT disks from `start` until a header is missing or the library floor.
///
/// `read_lba1(cursor, sector)` fills guest LBA 1 of the disk that begins at
/// `cursor`. The first hit on this spare is the Alpine tail at 8 GiB. The
/// next hit is the disk after it.
pub fn walk_gpt_disks(
    start: u64,
    limit: u64,
    mut read_lba1: impl FnMut(u64, &mut [u8; 512]) -> bool,
) -> ([FoundDisk; GUEST_DISK_MAX], usize) {
    let mut out = [FoundDisk {
        spare_off: 0,
        disk_bytes: 0,
    }; GUEST_DISK_MAX];
    let mut n = 0usize;
    let mut cursor = start;
    while n < GUEST_DISK_MAX && cursor.saturating_add(1024) <= limit {
        let mut sector = [0u8; 512];
        if !read_lba1(cursor, &mut sector) {
            break;
        }
        let Some(bytes) = disk_bytes_at(cursor, &sector, limit) else {
            break;
        };
        out[n] = FoundDisk {
            spare_off: cursor,
            disk_bytes: bytes,
        };
        n += 1;
        cursor = cursor.saturating_add(bytes);
    }
    (out, n)
}

fn known_tail_bytes(spare: u64, installed: bool) -> u64 {
    // The first tail starts on the 8 GiB boundary. A slot that already
    // holds it knows its size.
    let first = crate::mgmt::megaraid::PERC_IMAGE_BYTES;
    for slot in 0..crate::guest::slot::MAX_GUESTS {
        let armed = crate::guest::slot::with_slot(slot, crate::mgmt::perc_boot_choice::armed_tail);
        if let Some((off, bytes)) = armed {
            if off == first {
                return bytes;
            }
        }
    }
    discover_tail_bytes(spare, installed)
}

/// Every GPT tail after the 8 GiB window, in order. Host tests see none.
fn discovered_tails() -> ([FoundDisk; GUEST_DISK_MAX], usize) {
    if crate::mgmt::disk_store::attached() {
        let mut pairs = [(0u64, 0u64); GUEST_DISK_MAX];
        let n = crate::mgmt::disk_store::copy_disks(&mut pairs);
        let mut out = [FoundDisk {
            spare_off: 0,
            disk_bytes: 0,
        }; GUEST_DISK_MAX];
        for i in 0..n {
            out[i] = FoundDisk {
                spare_off: pairs[i].0,
                disk_bytes: pairs[i].1,
            };
        }
        return (out, n);
    }
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        cached_tails()
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        (
            [FoundDisk {
                spare_off: 0,
                disk_bytes: 0,
            }; GUEST_DISK_MAX],
            0,
        )
    }
}

/// First free byte after the window and every discovered tail.
fn occupied_from_tails(tails: &[FoundDisk]) -> u64 {
    let mut end = SLICE1_WINDOW_BYTES;
    for d in tails {
        if d.disk_bytes == 0 {
            continue;
        }
        let disk_end = d.spare_off.saturating_add(d.disk_bytes);
        if disk_end > end {
            end = disk_end;
        }
    }
    end
}

fn discover_tail_bytes(spare: u64, installed: bool) -> u64 {
    if !installed || spare == 0 {
        return 0;
    }
    let (tails, n) = discovered_tails();
    if n == 0 {
        0
    } else {
        tails[0].disk_bytes
    }
}

#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
fn cached_tails() -> ([FoundDisk; GUEST_DISK_MAX], usize) {
    use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
    static PROBED: AtomicBool = AtomicBool::new(false);
    static N: AtomicU8 = AtomicU8::new(0);
    static OFFS: [AtomicU64; GUEST_DISK_MAX] = [const { AtomicU64::new(0) }; GUEST_DISK_MAX];
    static BYTES: [AtomicU64; GUEST_DISK_MAX] = [const { AtomicU64::new(0) }; GUEST_DISK_MAX];
    if !PROBED.load(Ordering::Acquire) {
        let spare = crate::mgmt::megaraid::perc_spare_bytes();
        let installed = crate::mgmt::megaraid::perc_image_boot_latched();
        let limit = if installed {
            crate::mgmt::iso_library::library_floor(
                spare,
                crate::mgmt::iso_library::high_end_held_bytes(),
            )
            .unwrap_or(spare)
        } else {
            0
        };
        let (found, n) = walk_gpt_disks(SLICE1_WINDOW_BYTES, limit, |cursor, sector| {
            let lba = cursor / 512 + 1;
            crate::mgmt::megaraid::perc_spare_read(lba, sector)
        });
        let n = n.min(GUEST_DISK_MAX);
        for i in 0..n {
            OFFS[i].store(found[i].spare_off, Ordering::Release);
            BYTES[i].store(found[i].disk_bytes, Ordering::Release);
        }
        N.store(n as u8, Ordering::Release);
        PROBED.store(true, Ordering::Release);
    }
    let n = (N.load(Ordering::Acquire) as usize).min(GUEST_DISK_MAX);
    let mut out = [FoundDisk {
        spare_off: 0,
        disk_bytes: 0,
    }; GUEST_DISK_MAX];
    for i in 0..n {
        out[i] = FoundDisk {
            spare_off: OFFS[i].load(Ordering::Acquire),
            disk_bytes: BYTES[i].load(Ordering::Acquire),
        };
    }
    (out, n)
}

/// `cap` and `note` are the Guests sentences. The HTML shell prints them.
/// Returns 0 when the caption does not fit, so a short buffer cannot publish
/// a cut-off object.
fn write_list_json(
    buf: &mut [u8],
    numbers: CatalogNumbers,
    waiting: bool,
    views: &[crate::mgmt::guest_slots::SlotView],
    installed: bool,
    tails: &[FoundDisk],
) -> usize {
    use crate::mgmt::guest_slots::SlotView;
    // A disk is in at most one slot. A slot with a guest wins over a slot
    // that still remembers a stopped one.
    let pick = |holds: &dyn Fn(&SlotView) -> bool| -> Option<SlotView> {
        views
            .iter()
            .find(|v| holds(v) && v.on())
            .or_else(|| views.iter().find(|v| holds(v)))
            .copied()
    };
    let on = views.iter().filter(|v| v.on()).count();
    // The top-level `choice` is the guest that is on, else the last one
    // stopped, else pending. One guest reads exactly as it did before.
    let primary = views
        .iter()
        .find(|v| v.on())
        .or_else(|| views.iter().find(|v| v.stopped))
        .copied()
        .unwrap_or(SlotView::EMPTY);
    let choice = primary.choice;
    let library = crate::mgmt::iso_library::held_bytes();
    let iso_ready = crate::mgmt::iso_library::library_complete();
    let tail_bytes: u64 = tails.iter().map(|d| d.disk_bytes).sum();
    let used = numbers
        .used_bytes
        .saturating_add(tail_bytes)
        .saturating_add(library);
    let reserve = if classify_ld_bytes(numbers.spare_bytes) == LdClass::Spare {
        SPARE_HIGH_RESERVE
    } else if library > 0 {
        512
    } else {
        0
    };
    let free = numbers
        .spare_bytes
        .saturating_sub(used)
        .saturating_sub(reserve);
    let placeable = if numbers.spare_bytes > 0 && installed {
        free
    } else {
        numbers.placeable_bytes
    };
    let mut w = JsonBuf::new(buf);
    w.s("{\"spare_bytes\":");
    w.u(numbers.spare_bytes);
    w.s(",\"window_bytes\":");
    w.u(numbers.window_bytes);
    w.s(",\"used_bytes\":");
    w.u(used);
    w.s(",\"free_bytes\":");
    w.u(free);
    w.s(",\"placeable_bytes\":");
    w.u(placeable);
    w.s(",\"waiting\":");
    w.s(if waiting { "true" } else { "false" });
    w.s(",\"choice\":\"");
    w.s(choice_name(choice));
    w.s("\",\"on\":");
    w.u(on as u64);
    w.s(",\"cap\":\"Spare ");
    w.u(numbers.spare_bytes / (1024 * 1024));
    w.s(" MiB. Used ");
    w.u(used / (1024 * 1024));
    w.s(". Free ");
    w.u(free / (1024 * 1024));
    w.s(". Placeable ");
    w.u(placeable / (1024 * 1024));
    w.s(".\",\"note\":\"");
    w.s(catalog_note(waiting, choice, primary.stopped, on));
    w.s("\",\"guests\":[");
    if installed {
        let mine = pick(&|v| v.holds_window());
        let active = mine.is_some_and(|v| v.on());
        let (start, stop) = row_power(active);
        w.s("{\"id\":1,\"name\":\"alpine\",\"state\":\"");
        w.s(match mine {
            Some(v) if v.stopped => "stopped",
            Some(v) => window_state(v.choice),
            None => "installed",
        });
        w.s("\",\"disk_mib\":");
        w.u(numbers.used_bytes / (1024 * 1024));
        w.s(",\"image_type\":\"linux_iso\",\"ram_mib\":");
        w.u(u64::from(crate::mgmt::guest_cpu::ram_mib(0)));
        w.s(",\"start\":");
        w.s(if start { "true" } else { "false" });
        w.s(",\"stop\":");
        w.s(if stop { "true" } else { "false" });
        if active {
            w.s(",\"paused\":");
            let paused = crate::mgmt::guest_slots::slot_of_row(0)
                .is_some_and(crate::mgmt::guest_pause::frozen);
            w.s(if paused { "true" } else { "false" });
            let slot = running_slot_for_window(views);
            write_slot_compact(&mut w, slot);
            write_agent_compact(&mut w, slot);
        }
        write_tools_compact(&mut w, 0);
        write_seed_compact(&mut w, 0);
        crate::mgmt::guest_pin::write_row(&mut w, 0, running_slot_for_window(views));
        crate::mgmt::guest_quota::write_row(&mut w, 0);
        crate::mgmt::guest_name::write_row(&mut w, 0);
        w.s(",\"boot\":\"/perc/guests/1/start\"}");
    }
    let mut next_id = if installed { 2u64 } else { 1 };
    let mut any_guest = installed;
    for disk in tails {
        if disk.disk_bytes == 0 {
            continue;
        }
        if any_guest {
            w.s(",");
        }
        any_guest = true;
        let mine = pick(&|v| v.holds_tail(disk.spare_off));
        let active = mine.is_some_and(|v| v.on());
        let (start, stop) = row_power(active);
        w.s("{\"id\":");
        w.u(next_id);
        next_id += 1;
        w.s(",\"name\":\"disk\",\"state\":\"");
        w.s(match mine {
            Some(v) if v.stopped => "stopped",
            Some(v) => tail_row_state(v.choice),
            None => "installed",
        });
        w.s("\",\"disk_mib\":");
        w.u(disk.disk_bytes / (1024 * 1024));
        w.s(",\"off_mib\":");
        w.u(disk.spare_off / (1024 * 1024));
        if crate::mgmt::guest_cpu::is_windows(disk.spare_off) {
            w.s(",\"image_type\":\"windows_iso\",\"ram_mib\":");
            w.u(u64::from(crate::mgmt::guest_cpu::ram_mib(disk.spare_off)));
            w.s(",\"start\":");
        } else {
            w.s(",\"image_type\":\"linux_iso\",\"ram_mib\":");
            w.u(u64::from(crate::mgmt::guest_cpu::ram_mib(disk.spare_off)));
            w.s(",\"start\":");
        }
        let template = crate::mgmt::disk_store::is_template(disk.spare_off);
        let cloning = crate::mgmt::disk_clone::is_busy(disk.spare_off)
            || crate::mgmt::disk_store::is_cloning_extent(disk.spare_off);
        let snapping = crate::mgmt::guest_snap::is_busy(disk.spare_off);
        w.s(if start && !template && !cloning && !snapping {
            "true"
        } else {
            "false"
        });
        w.s(",\"stop\":");
        w.s(if stop { "true" } else { "false" });
        w.s(",\"template\":");
        w.s(if template { "true" } else { "false" });
        if crate::mgmt::thin_store::is_thin(disk.spare_off) {
            w.s(",\"thin\":true,\"allocated_bytes\":");
            w.u(crate::mgmt::thin_store::allocated_bytes_of(disk.spare_off).unwrap_or(0));
        }
        if cloning {
            w.s(",\"cloning\":true");
        }
        let snaps = crate::mgmt::guest_snap::count_for(disk.spare_off);
        if snaps > 0 {
            w.s(",\"snaps\":");
            w.u(snaps as u64);
        }
        if active {
            w.s(",\"paused\":");
            let paused = crate::mgmt::guest_slots::slot_of_row(disk.spare_off)
                .is_some_and(crate::mgmt::guest_pause::frozen);
            w.s(if paused { "true" } else { "false" });
            let slot = running_slot_for_tail(views, disk.spare_off);
            write_slot_compact(&mut w, slot);
            write_agent_compact(&mut w, slot);
        }
        write_tools_compact(&mut w, disk.spare_off);
        write_seed_compact(&mut w, disk.spare_off);
        crate::mgmt::guest_pin::write_row(
            &mut w,
            disk.spare_off,
            running_slot_for_tail(views, disk.spare_off),
        );
        crate::mgmt::guest_quota::write_row(&mut w, disk.spare_off);
        crate::mgmt::guest_name::write_row(&mut w, disk.spare_off);
        w.s(",\"boot\":\"/perc/guests/disk/");
        w.u(disk.spare_off);
        w.s("/start\"}");
    }
    if iso_ready {
        if any_guest {
            w.s(",");
        }
        // The slot that booted the library ISO is the install in progress.
        let cd = views.iter().find(|v| v.cd && !v.stopped).copied();
        let chosen = views.iter().any(|v| v.cd);
        let (start, stop) = row_power(cd.is_some());
        w.s("{\"id\":");
        w.u(next_id);
        w.s(",\"name\":\"");
        let (iso_name, iso_n) = crate::mgmt::iso_library::held_name();
        let shown = if iso_n == 0 {
            "ubuntu"
        } else {
            core::str::from_utf8(&iso_name[..iso_n]).unwrap_or("ubuntu")
        };
        let safe = shown
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        w.s(if safe && !shown.is_empty() {
            shown
        } else {
            "ubuntu"
        });
        w.s("\",\"state\":\"");
        w.s(if chosen { "loading" } else { "waiting" });
        w.s("\",\"disk_mib\":");
        w.u(library / (1024 * 1024));
        if let Some(off) = cd.and_then(|v| v.tail_off) {
            w.s(",\"off_mib\":");
            w.u(off / (1024 * 1024));
        }
        w.s(",\"image_type\":\"ubuntu\",\"start\":");
        w.s(if start { "true" } else { "false" });
        w.s(",\"stop\":");
        w.s(if stop { "true" } else { "false" });
        if stop {
            w.s(",\"paused\":");
            let paused = views
                .iter()
                .enumerate()
                .any(|(s, v)| v.cd && v.on() && crate::mgmt::guest_pause::frozen(s));
            w.s(if paused { "true" } else { "false" });
            write_slot_compact(&mut w, views.iter().position(|v| v.cd && !v.stopped));
        }
        w.s(",\"act\":\"ISO\"}");
    }
    w.s("]");
    write_nic_json(&mut w);
    write_cpu_json(&mut w);
    crate::mgmt::host_link::write_json(&mut w);
    write_build_identity(&mut w);
    write_last_stop(&mut w);
    write_autostart(&mut w);
    w.s("}");
    if w.fit {
        w.n
    } else {
        0
    }
}

fn running_slot_for_window(views: &[crate::mgmt::guest_slots::SlotView]) -> Option<usize> {
    views
        .iter()
        .enumerate()
        .find(|(_, v)| v.holds_window() && v.on())
        .map(|(i, _)| i)
}

fn running_slot_for_tail(views: &[crate::mgmt::guest_slots::SlotView], off: u64) -> Option<usize> {
    views
        .iter()
        .enumerate()
        .find(|(_, v)| v.holds_tail(off) && v.on())
        .map(|(i, _)| i)
}

/// Guest slot of a running row, for the Console shortcut.
fn write_slot_compact(w: &mut JsonBuf<'_>, slot: Option<usize>) {
    if let Some(slot) = slot {
        w.s(",\"slot\":");
        w.u(slot as u64);
    }
}

fn write_tools_compact(w: &mut JsonBuf<'_>, spare_off: u64) {
    if crate::mgmt::guest_tools::is_armed(spare_off) {
        w.s(",\"tools\":true");
    }
}

fn write_seed_compact(w: &mut JsonBuf<'_>, spare_off: u64) {
    let Some(rec) = crate::mgmt::cloud_init::get(spare_off) else {
        return;
    };
    w.s(",\"seed\":{\"hostname\":\"");
    w.s(rec.spec.hostname_str());
    w.s("\",\"mode\":\"");
    w.s(rec.spec.mode.as_str());
    w.s("\"}");
}

fn write_agent_compact(w: &mut JsonBuf<'_>, slot: Option<usize>) {
    let Some(slot) = slot else {
        return;
    };
    let snap = crate::mgmt::guest_agent::snapshot(slot);
    if !snap.online {
        return;
    }
    w.s(",\"agent\":{\"online\":true,\"os\":\"");
    w.s(snap.os.as_str());
    w.s("\",\"ip\":\"");
    if snap.ip_count > 0 {
        let mut ip = [0u8; 16];
        let n = crate::mgmt::guest_agent::format_ipv4(snap.ips[0], &mut ip);
        if let Ok(s) = core::str::from_utf8(&ip[..n]) {
            w.s(s);
        }
    }
    w.s("\",\"ips\":[");
    for i in 0..snap.ip_count as usize {
        if i > 0 {
            w.s(",");
        }
        w.s("\"");
        let mut ip = [0u8; 16];
        let n = crate::mgmt::guest_agent::format_ipv4(snap.ips[i], &mut ip);
        if let Ok(s) = core::str::from_utf8(&ip[..n]) {
            w.s(s);
        }
        w.s("\"");
    }
    w.s("],\"hostname\":\"");
    w.s(snap.hostname_str());
    w.s("\",\"age_s\":");
    w.u(snap.age_s);
    w.s("}");
}

fn write_autostart(w: &mut JsonBuf<'_>) {
    let p = crate::mgmt::guest_autostart::shown();
    w.s(",\"autostart\":{\"n\":");
    w.u(u64::from(p.count));
    w.s(",\"delay\":");
    w.u(u64::from(p.delay_secs));
    w.s(",\"offs\":[");
    for i in 0..p.count as usize {
        if i > 0 {
            w.s(",");
        }
        w.u(p.entries[i].map(|e| e.spare_off).unwrap_or(0));
    }
    w.s("]}");
}

/// ADR-021 A3: this binary's SHA and CI run on the body Overview already
/// polls. A run id that is not digits is omitted, so the page has nothing
/// to turn into a link.
fn write_build_identity(w: &mut JsonBuf<'_>) {
    w.s(",\"build_sha\":\"");
    if !crate::BUILD_SHA.is_empty() && crate::BUILD_SHA.bytes().all(|b| b.is_ascii_alphanumeric()) {
        w.s(crate::BUILD_SHA);
    }
    w.s("\",\"build_run\":\"");
    if crate::build_run_is_linkable(crate::BUILD_RUN) {
        w.s(crate::BUILD_RUN);
    }
    w.s("\"");
}

/// ADR-021 B20: the latest stop, omitted until one has been recorded so a
/// body with no stop stays what it was.
fn write_last_stop(w: &mut JsonBuf<'_>) {
    let Some(rec) = crate::mgmt::guest_stop::last() else {
        return;
    };
    w.s(",\"last_stop\":{\"kind\":\"");
    w.s(rec.kind.name());
    w.s("\",\"text\":\"");
    w.s(rec.kind.sentence());
    w.s("\",\"reason\":\"");
    write_hex_field(w, u64::from(rec.reason));
    w.s("\",\"rip\":\"");
    write_hex_field(w, rec.rip);
    w.s("\"}");
}

fn write_hex_field(w: &mut JsonBuf<'_>, mut n: u64) {
    w.s("0x");
    if n == 0 {
        w.s("0");
        return;
    }
    let mut buf = [0u8; 16];
    let mut i = 16;
    while n > 0 && i > 0 {
        i -= 1;
        let d = (n & 0xf) as usize;
        buf[i] = b"0123456789abcdef"[d];
        n >>= 4;
    }
    w.s(core::str::from_utf8(&buf[i..]).unwrap_or("0"));
}

/// Start and Stop follow this guest alone. Another guest being on does not
/// change this row.
pub fn row_power(this_on: bool) -> (bool, bool) {
    (!this_on, this_on)
}

fn cpu_refused(need: u8, online: u8) -> GuestCatalogHttp {
    let mut body = [0u8; 80];
    let mut w = JsonBuf::new(&mut body);
    w.s("{\"ok\":false,\"error\":\"needs ");
    w.u(u64::from(need));
    w.s(" host cores, ");
    w.u(u64::from(online));
    w.s(" online\"}");
    let n = if w.fit { w.n } else { 0 };
    ready(409, &body[..n], None)
}

fn write_cpu_json(w: &mut JsonBuf<'_>) {
    w.s(",\"cpu_max\":");
    w.u(u64::from(crate::mgmt::guest_cpu::cpu_max()));
    w.s(",\"host_cores\":");
    w.u(crate::arch::host_smp::cores_online() as u64);
    let rows = crate::mgmt::guest_cpu::shown();
    let mut any = false;
    for (off, n) in rows {
        if n <= 1 {
            continue;
        }
        if !any {
            w.s(",\"cpu\":[");
            any = true;
        } else {
            w.s(",");
        }
        w.s("{\"off\":");
        w.u(off);
        w.s(",\"n\":");
        w.u(u64::from(n));
        w.s("}");
    }
    if any {
        w.s("]");
    }
}

fn write_nic_json(w: &mut JsonBuf<'_>) {
    let cat = crate::mgmt::guest_nic::panel_snapshot();
    let mut any = false;
    for i in 0..8 {
        let Some(rec) = cat.slot(i) else {
            continue;
        };
        if !any {
            w.s(",\"nic\":[");
            any = true;
        } else {
            w.s(",");
        }
        w.s("{\"off\":");
        w.u(rec.spare_off);
        w.s(",\"mac\":\"");
        write_mac(w, rec.mac);
        w.s("\",\"m\":\"");
        w.s(if rec.mode == crate::mgmt::guest_nic::NicMode::DhcpPinned {
            "d"
        } else {
            "m"
        });
        w.s("\",\"ip\":\"");
        write_ip(w, rec.ipv4);
        w.s("\",\"px\":");
        w.u(u64::from(rec.prefix));
        w.s(",\"gw\":\"");
        write_ip(w, rec.gateway);
        w.s("\",\"dns\":\"");
        write_ip(w, rec.dns);
        w.s("\"}");
    }
    if any {
        w.s("]");
    }
}

fn write_mac(w: &mut JsonBuf<'_>, mac: [u8; 6]) {
    for (i, b) in mac.iter().enumerate() {
        if i > 0 {
            w.s(":");
        }
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut s = [0u8; 2];
        s[0] = HEX[(b >> 4) as usize];
        s[1] = HEX[(b & 0xf) as usize];
        w.s(core::str::from_utf8(&s).unwrap_or("00"));
    }
}

fn write_ip(w: &mut JsonBuf<'_>, ip: [u8; 4]) {
    w.u(u64::from(ip[0]));
    w.s(".");
    w.u(u64::from(ip[1]));
    w.s(".");
    w.u(u64::from(ip[2]));
    w.s(".");
    w.u(u64::from(ip[3]));
}

fn catalog_note(waiting: bool, choice: PercSpaChoice, stopped: bool, on: usize) -> &'static str {
    if on > 1 {
        return "More than one guest is on. Each row has its own Start and Stop.";
    }
    if stopped {
        return "Guest stopped. Start boots it again. The hypervisor stays up.";
    }
    if waiting {
        "Start boots one installed guest. A larger Linux disk uses the free tail. 8192 MiB reinstalls the window."
    } else {
        match choice {
            PercSpaChoice::BootInstalled => "Booting the 8 GiB guest. setup-disk stays withheld.",
            PercSpaChoice::CleanReinstall => "Installing linux_iso on the 8 GiB window.",
            PercSpaChoice::Tail { .. } => {
                "Installing linux_iso on a new free-tail disk. The 8 GiB window stays."
            }
            PercSpaChoice::TailBoot { .. } => {
                "Booting the free-tail guest. setup-disk stays withheld."
            }
            PercSpaChoice::Pending => {
                "No latched spare image. A new disk waits until one is present."
            }
        }
    }
}

fn choice_name(choice: PercSpaChoice) -> &'static str {
    match choice {
        PercSpaChoice::Pending => "pending",
        PercSpaChoice::BootInstalled => "boot",
        PercSpaChoice::CleanReinstall => "reinstall",
        PercSpaChoice::Tail { .. } => "tail",
        PercSpaChoice::TailBoot { .. } => "tailboot",
    }
}

fn window_state(choice: PercSpaChoice) -> &'static str {
    match choice {
        PercSpaChoice::BootInstalled => "booting",
        PercSpaChoice::CleanReinstall => "installing",
        PercSpaChoice::Tail { .. } | PercSpaChoice::TailBoot { .. } => "stopped",
        PercSpaChoice::Pending => "installed",
    }
}

fn tail_row_state(choice: PercSpaChoice) -> &'static str {
    match choice {
        PercSpaChoice::Tail { .. } => "installing",
        // The tail guest at login is on the CPU. "booting" never matched
        // the Guest tile, which only counts state "running".
        PercSpaChoice::TailBoot { .. } => "running",
        _ => "installed",
    }
}

fn fill_window_json(buf: &mut [u8], disk_bytes: u64, placeable_bytes: u64) -> usize {
    let mut w = JsonBuf::new(buf);
    w.s("{\"ok\":false,\"reason\":\"window\",\"disk_bytes\":");
    w.u(disk_bytes);
    w.s(",\"placeable_bytes\":");
    w.u(placeable_bytes);
    w.s("}");
    w.n
}

fn fill_tail_json(buf: &mut [u8], disk_bytes: u64, placeable_bytes: u64) -> usize {
    let mut w = JsonBuf::new(buf);
    w.s("{\"ok\":false,\"reason\":\"tail\",\"disk_bytes\":");
    w.u(disk_bytes);
    w.s(",\"placeable_bytes\":");
    w.u(placeable_bytes);
    w.s("}");
    w.n
}

fn fill_tail_ok(buf: &mut [u8], spare_off: u64, disk_bytes: u64) -> usize {
    let mut w = JsonBuf::new(buf);
    w.s("{\"ok\":true,\"choice\":\"tail\",\"spare_off\":");
    w.u(spare_off);
    w.s(",\"disk_bytes\":");
    w.u(disk_bytes);
    w.s("}");
    w.n
}

struct JsonBuf<'a> {
    b: &'a mut [u8],
    n: usize,
    fit: bool,
}

impl core::fmt::Write for JsonBuf<'_> {
    fn write_str(&mut self, t: &str) -> core::fmt::Result {
        self.s(t);
        Ok(())
    }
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

impl crate::mgmt::host_link::JsonSink for JsonBuf<'_> {
    fn s(&mut self, t: &str) {
        JsonBuf::s(self, t)
    }
    fn u(&mut self, v: u64) {
        JsonBuf::u(self, v)
    }
}

/// Host package: Guests owns the choice. Overview no longer posts it.
/// Host tests do not print an iron marker.
pub fn prop_guest_catalog() -> bool {
    let html = include_str!("../assets/webui.html");
    let http = include_str!("http.rs");
    html.contains("spare-list")
        && html.contains("boot-next")
        && html.contains(GUEST_START_PATH)
        && html.contains("/perc/guests/2/start")
        && html.contains("/perc/guests/stop")
        && html.contains("guestPause")
        && GUEST_DISK_PAUSE_PATH.contains("{off}")
        && GUEST_DISK_RESUME_PATH.contains("{off}")
        && html.contains("\"/perc/guests/power/\"+kind")
        && html.contains("guestPower(\"shutdown\",vm)")
        && html.contains("guestPower(\"reboot\",vm)")
        && html.contains("guestStop(vm)")
        && html.contains("\"/perc/guests/disk/\"+off+tail")
        && html.contains("Shut down")
        && html.contains("textContent=\"Reboot\"")
        && html.contains("/perc/guests/1/linux/")
        && html.contains("/perc/guests/1/windows/")
        && !html.contains("btn-perc-boot")
        && http.contains("guest_catalog_rest")
        && html.contains("b.note")
        && html.contains("id=\"build-id\"")
        && html.contains("function paintBuild")
        && html.contains("https://github.com/vikkp/RayNu/actions/runs/")
        && html.contains("/^[0-9]+$/.test(run)")
        && html.contains("id=\"guest-stop\"")
        && html.contains("b.last_stop")
        && html.contains("st===\"running\"")
        && html.contains("id=\"n-ip\"")
        && html.contains("btn-nic")
        && html.contains("btn-dhcp")
        && html.contains("/dhcp")
        && html.contains("Offer filled")
        && html.contains("btn-det")
        && html.contains("btn-vnic-x")
        && html.contains("function closeVnic")
        && html.contains("a.disabled=!vm.start")
        && html.contains("c.disabled=!vm.stop")
        && include_str!("../vmx/launch.rs").contains("relaunch_perc_guest_from_spa")
        && html.contains("b.cap")
        && include_str!("guest_catalog.rs").contains("free tail")
        && include_str!("../docs/adr/ADR-019.md").contains("free tail")
        && !include_str!("guest_catalog.rs").contains("println!(\"RAYNU-V-M8")
}

#[cfg(test)]
mod guest_catalog_test {
    use super::*;
    use crate::mgmt::http::{handle_http_request, HTTP_RESPONSE_CAP};
    use crate::mgmt::iso::IsoDeployPlan;
    use crate::mgmt::iso_install::InstallToDiskPlan;
    use crate::mgmt::megaraid::IRON_LD1_BYTES;
    use crate::mgmt::perc_boot_choice::clear_perc_spa_choice_for_test;
    use crate::mgmt::{ImageTable, VmTable};

    #[test]
    fn b20_last_stop_rides_the_guest_list_only_after_a_stop() {
        use crate::mgmt::guest_stop::{last, note_raynu_f, reset_for_test, StopKind};
        reset_for_test();
        crate::mgmt::guest_nic::clear_panel_for_test();
        let get = "GET /perc/guests HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n";
        let (st, body) = exchange(get);
        assert_eq!(st, 200, "{body}");
        assert!(!body.contains("\"last_stop\""), "{body}");
        note_raynu_f("spa-stop", 0x1c, 0xffff_fe94, 3, 8, 0);
        let (st, body) = exchange(get);
        assert_eq!(st, 200, "{body}");
        assert!(
            body.contains(
                "\"last_stop\":{\"kind\":\"operator\",\"text\":\"Stopped from the Guests page.\",\"reason\":\"0x1c\",\"rip\":\"0xfffffe94\"}"
            ),
            "{body}"
        );
        assert_eq!(last().unwrap().kind, StopKind::OperatorStop);
        assert_eq!(
            tail_row_state(PercSpaChoice::TailBoot { disk_bytes: 1 }),
            "running"
        );
        let html = include_str!("../assets/webui.html");
        assert!(html.contains("Guest \"+rid+\" is running"));
        reset_for_test();
    }

    #[test]
    fn a3_build_identity_rides_the_guest_list() {
        crate::mgmt::guest_nic::clear_panel_for_test();
        let (st, body) =
            exchange("GET /perc/guests HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n");
        assert_eq!(st, 200, "{body}");
        let sha = format!("\"build_sha\":\"{}\"", crate::BUILD_SHA);
        assert!(body.contains(&sha), "{body}");
        let run = if crate::build_run_is_linkable(crate::BUILD_RUN) {
            crate::BUILD_RUN
        } else {
            ""
        };
        let run = format!("\"build_run\":\"{run}\"");
        assert!(body.contains(&run), "{body}");
        let html = include_str!("../assets/webui.html");
        assert!(html.contains("id=\"build-id\""));
        assert!(html.contains("/^[0-9]+$/.test(run)"), "{html}");
    }

    #[test]
    fn row_power_stays_on_the_row() {
        assert_eq!(row_power(false), (true, false));
        assert_eq!(row_power(true), (false, true));
    }

    #[test]
    fn m893_offer_fills_fields_and_does_not_save() {
        crate::mgmt::guest_nic::clear_panel_for_test();
        // On iron the SPA NIC init records the partner port before HTTP
        // listens; the host test records the lab fixture.
        crate::mgmt::guest_egress::note_discovered(&crate::mgmt::guest_egress::iron_port());
        crate::mgmt::guest_dhcp::inject_offer_for_test(Some(crate::mgmt::guest_dhcp::DhcpFields {
            ipv4: [10, 99, 99, 50],
            prefix: 24,
            gateway: [10, 99, 99, 1],
            dns: [1, 1, 1, 1],
        }));
        let (st, body) = nic_exchange(
            "POST /perc/nic/0/dhcp HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 200, "{body}");
        assert!(body.contains("\"saved\":false"), "{body}");
        assert!(body.contains("\"ip\":\"10.99.99.50\""), "{body}");
        assert!(body.contains("\"px\":24"), "{body}");
        let (st, list) = nic_exchange(
            "GET /perc/guests HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 200, "{list}");
        assert!(!list.contains("\"nic\""), "{list}");
        crate::mgmt::guest_dhcp::inject_offer_for_test(None);
        let (st, body) = nic_exchange(
            "POST /perc/nic/0/dhcp HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 200, "{body}");
        assert!(body.contains("\"reason\":\"noffer\""), "{body}");
        assert!(!body.contains("\"ip\""), "{body}");
        crate::mgmt::guest_nic::clear_panel_for_test();
    }

    #[test]
    fn d5_link_rows_ride_the_guest_list() {
        // ADR-021 D5: both LOM ports in `/perc/guests`, rendered on the
        // Overview page. Nothing is emitted until the sampler has a row,
        // so host and QEMU bodies are byte-for-byte what they were.
        use crate::mgmt::host_link::{observe, reset_for_test, LinkSample};
        let _roles = crate::mgmt::port_roles::test_lock();
        crate::mgmt::port_roles::reset_for_test();
        crate::mgmt::guest_nic::clear_panel_for_test();
        reset_for_test();
        let list = "GET /perc/guests HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n";
        let (st, body) = nic_exchange(list);
        assert_eq!(st, 200, "{body}");
        assert!(!body.contains("\"link\""), "{body}");
        let spa = LinkSample {
            up: true,
            mbps: 1000,
            full_duplex: true,
            bmsr: 0x796d,
            driven: true,
        };
        let lan = LinkSample {
            up: false,
            mbps: 0,
            full_duplex: false,
            bmsr: 0x7949,
            driven: false,
        };
        assert!(observe(0, [0xb0, 0x26, 0x28, 0x5c, 0x5a, 0x38], spa).is_none());
        assert!(observe(1, [0xb0, 0x26, 0x28, 0x5c, 0x5a, 0x39], lan).is_none());
        let (st, body) = nic_exchange(list);
        assert_eq!(st, 200, "{body}");
        assert!(
            body.contains(
                "\"link\":[{\"lom\":3,\"func\":0,\"role\":\"spa\",\"mac\":\"b0:26:28:5c:5a:38\",\"seen\":true,\"driven\":true,\"up\":true,\"mbps\":1000,\"duplex\":\"full\",\"changes\":0}"
            ),
            "{body}"
        );
        assert!(
            body.contains(
                "{\"lom\":4,\"func\":1,\"role\":\"guest-lan\",\"mac\":\"b0:26:28:5c:5a:39\",\"seen\":true,\"driven\":false,\"up\":false,\"mbps\":0,\"duplex\":\"-\",\"changes\":0}]"
            ),
            "{body}"
        );
        // A flip counts and the body still fits with a vNIC row and two
        // guests on the spare (the fullest list the SPA can ask for).
        let lit = LinkSample {
            up: true,
            driven: true,
            ..spa
        };
        assert!(observe(1, [0; 6], lit).is_some());
        let save = "POST /perc/nic/0/m/10.99.99.145/24/10.99.99.1/1.1.1.1 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n";
        let (st, _) = nic_exchange(save);
        assert_eq!(st, 200);
        let ten = 10_240u64 * 1024 * 1024;
        let disks = [
            FoundDisk {
                spare_off: SLICE1_WINDOW_BYTES,
                disk_bytes: ten,
            },
            FoundDisk {
                spare_off: SLICE1_WINDOW_BYTES + ten,
                disk_bytes: ten,
            },
        ];
        let mut buf = [0u8; CATALOG_BODY_CAP];
        let n = write_list_json(
            &mut buf,
            catalog_numbers(IRON_LD1_BYTES, SLICE1_WINDOW_BYTES, true),
            true,
            &[crate::mgmt::guest_slots::SlotView::EMPTY],
            true,
            &disks,
        );
        let full = core::str::from_utf8(&buf[..n]).unwrap_or("");
        assert!(n > 0 && n + 128 < CATALOG_BODY_CAP, "{n} {full}");
        assert!(full.contains("\"nic\":["), "{full}");
        assert!(full.contains("\"changes\":1}]"), "{full}");
        assert!(
            full.contains("\"mbps\":1000,\"duplex\":\"full\",\"changes\":1"),
            "{full}"
        );
        let html = include_str!("../assets/webui.html");
        assert!(html.contains("id=\"ports\""), "Overview lists both ports");
        assert!(html.contains("function paintPorts"));
        assert!(html.contains("b.link"));
        assert!(html.contains("not driven yet"));
        reset_for_test();
        crate::mgmt::guest_nic::clear_panel_for_test();
    }

    #[test]
    fn m892_save_is_still_there_on_the_next_list() {
        crate::mgmt::guest_nic::clear_panel_for_test();
        let save = "POST /perc/nic/0/m/10.99.99.40/24/10.99.99.1/1.1.1.1 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n";
        let (st, body) = nic_exchange(save);
        assert_eq!(st, 200, "{body}");
        assert!(body.contains("\"ok\":true"), "{body}");
        let mac = body
            .split("\"mac\":\"")
            .nth(1)
            .unwrap_or("")
            .split('"')
            .next()
            .unwrap_or("");
        assert_eq!(mac.len(), 17, "{body}");
        let list = "GET /perc/guests HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n";
        let (st, body) = nic_exchange(list);
        assert_eq!(st, 200, "{body}");
        assert!(body.contains("\"ip\":\"10.99.99.40\""), "{body}");
        assert!(body.contains(mac), "{body}");
        let (st, again) = nic_exchange(list);
        assert_eq!(st, 200, "{again}");
        assert!(again.contains(mac), "{again}");
        let again_save = "POST /perc/nic/0/d/10.99.99.41/22/0.0.0.0/0.0.0.0 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n";
        let (st, body) = nic_exchange(again_save);
        assert_eq!(st, 200, "{body}");
        assert!(body.contains(mac), "{body}");
        let (st, body) = nic_exchange(list);
        assert!(body.contains("\"ip\":\"10.99.99.41\""), "{body}");
        assert!(body.contains("\"m\":\"d\""), "{body}");
        let detach =
            "POST /perc/nic/0/detach HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n";
        let (st, body) = nic_exchange(detach);
        assert_eq!(st, 200, "{body}");
        let (st, body) = nic_exchange(list);
        assert_eq!(st, 200, "{body}");
        assert!(!body.contains("\"nic\""), "{body}");
        let (st, _) =
            nic_exchange("POST /perc/nic/0/m/10.99.99.40/24/10.99.99.1/1.1.1.1 HTTP/1.1\r\n\r\n");
        assert_eq!(st, 401);
        crate::mgmt::guest_nic::clear_panel_for_test();
    }

    fn nic_exchange(raw: &str) -> (u16, String) {
        let mut table = VmTable::new();
        let mut images = ImageTable::new();
        let mut iso_plan = IsoDeployPlan::empty();
        let mut iso_install = InstallToDiskPlan::empty();
        let mut out = [0u8; HTTP_RESPONSE_CAP];
        let n = handle_http_request(
            &mut table,
            &mut images,
            &mut iso_plan,
            &mut iso_install,
            raw,
            &mut out,
        )
        .unwrap_or(0);
        let s = core::str::from_utf8(&out[..n]).unwrap_or("").to_string();
        let status = s
            .split_whitespace()
            .nth(1)
            .unwrap_or("0")
            .parse()
            .unwrap_or(0);
        (status, s)
    }

    #[test]
    fn numbers_show_the_tail_and_cap_the_window() {
        let n = catalog_numbers(IRON_LD1_BYTES, SLICE1_WINDOW_BYTES, true);
        assert_eq!(n.spare_bytes, IRON_LD1_BYTES);
        assert_eq!(n.used_bytes, SLICE1_WINDOW_BYTES);
        assert_eq!(n.free_bytes, IRON_LD1_BYTES - SLICE1_WINDOW_BYTES);
        assert_eq!(
            n.placeable_bytes,
            IRON_LD1_BYTES - SLICE1_WINDOW_BYTES - SPARE_HIGH_RESERVE
        );
        let empty = catalog_numbers(IRON_LD1_BYTES, SLICE1_WINDOW_BYTES, false);
        assert_eq!(empty.used_bytes, 0);
        assert_eq!(empty.free_bytes, IRON_LD1_BYTES);
        assert_eq!(empty.placeable_bytes, SLICE1_WINDOW_BYTES);
        let host = catalog_numbers(0, SLICE1_WINDOW_BYTES, false);
        assert_eq!(host.placeable_bytes, SLICE1_WINDOW_BYTES);
        assert_eq!(host.free_bytes, 0);
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        crate::mgmt::iso_library::clear_library_for_test();
        let mut buf = [0u8; CATALOG_BODY_CAP];
        let ten = 10_240u64 * 1024 * 1024;
        let disks = [FoundDisk {
            spare_off: SLICE1_WINDOW_BYTES,
            disk_bytes: ten,
        }];
        let n = write_list_json(
            &mut buf,
            n,
            true,
            &[crate::mgmt::guest_slots::SlotView::EMPTY],
            true,
            &disks,
        );
        let body = core::str::from_utf8(&buf[..n]).unwrap_or("");
        assert!(body.ends_with('}'), "{body}");
        assert!(body.contains("\"build_sha\":\""), "{body}");
        assert!(n < buf.len(), "{n}");
        assert!(
            body.contains(
                "\"cap\":\"Spare 3022592 MiB. Used 18432. Free 3004160. Placeable 3004160.\""
            ),
            "{body}"
        );
        assert!(body.contains("\"id\":1"), "{body}");
        assert!(body.contains("\"state\":\"installed\""), "{body}");
        assert!(body.contains("\"disk_mib\":10240"), "{body}");
        assert!(body.contains("\"off_mib\":8192"), "{body}");
        assert!(
            body.contains("\"boot\":\"/perc/guests/disk/8589934592/start\""),
            "{body}"
        );
        assert!(body.contains("\"start\":true"), "{body}");
        let mut gpt = [0u8; 512];
        gpt[..8].copy_from_slice(b"EFI PART");
        let backup_lba = (ten / 512) - 1;
        gpt[32..40].copy_from_slice(&backup_lba.to_le_bytes());
        let limit = IRON_LD1_BYTES;
        let (walked, wn) = walk_gpt_disks(SLICE1_WINDOW_BYTES, limit, |cursor, sector| {
            if cursor == SLICE1_WINDOW_BYTES || cursor == SLICE1_WINDOW_BYTES + ten {
                sector.copy_from_slice(&gpt);
                true
            } else {
                false
            }
        });
        assert_eq!(wn, 2, "{wn}");
        assert_eq!(walked[1].spare_off, SLICE1_WINDOW_BYTES + ten);
        assert_eq!(walked[1].disk_bytes, ten);
        let mut buf2 = [0u8; CATALOG_BODY_CAP];
        let n2 = write_list_json(
            &mut buf2,
            catalog_numbers(IRON_LD1_BYTES, SLICE1_WINDOW_BYTES, true),
            true,
            &[crate::mgmt::guest_slots::SlotView::EMPTY],
            true,
            &walked[..wn],
        );
        let two = core::str::from_utf8(&buf2[..n2]).unwrap_or("");
        assert!(n2 > 0 && n2 < buf2.len(), "{n2} {two}");
        assert!(
            two.contains("\"boot\":\"/perc/guests/disk/19327352832/start\""),
            "{two}"
        );
        assert!(two.contains("\"off_mib\":18432"), "{two}");
        assert!(body.contains("free tail"), "{body}");
        let mut sector = [0u8; 512];
        sector[..8].copy_from_slice(b"EFI PART");
        let backup = (ten / 512) - 1;
        sector[32..40].copy_from_slice(&backup.to_le_bytes());
        assert_eq!(tail_bytes_from_gpt(&sector, IRON_LD1_BYTES), Some(ten));
        assert!(tail_bytes_from_gpt(&sector, SLICE1_WINDOW_BYTES).is_none());
        assert!(crate::mgmt::webui::webui_len() + 256 <= crate::mgmt::http::HTTP_RESPONSE_CAP);
    }

    #[test]
    fn waiting_iso_is_a_row_until_guests_chooses_it() {
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        crate::mgmt::iso_library::clear_library_for_test();
        clear_perc_spa_choice_for_test();
        let sector = [0x11u8; 512];
        assert!(crate::mgmt::iso_library::accept_upload(0, 1024, &sector, b"").is_ok());
        assert!(!crate::mgmt::iso_library::library_complete());
        let numbers = catalog_numbers(IRON_LD1_BYTES, SLICE1_WINDOW_BYTES, true);
        let ten = 10_240u64 * 1024 * 1024;
        let disks = [FoundDisk {
            spare_off: SLICE1_WINDOW_BYTES,
            disk_bytes: ten,
        }];
        let mut buf = [0u8; CATALOG_BODY_CAP];
        let n = write_list_json(
            &mut buf,
            numbers,
            true,
            &[crate::mgmt::guest_slots::SlotView::EMPTY],
            true,
            &disks,
        );
        let early = core::str::from_utf8(&buf[..n]).unwrap_or("");
        assert!(!early.contains("\"id\":3"), "{early}");
        assert!(crate::mgmt::iso_library::accept_upload(512, 1024, &sector, b"").is_ok());
        assert!(crate::mgmt::iso_library::library_complete());
        assert!(!crate::mgmt::iso_library::present_as_cd());
        let n = write_list_json(
            &mut buf,
            numbers,
            true,
            &[crate::mgmt::guest_slots::SlotView::EMPTY],
            true,
            &disks,
        );
        assert!(n > 0, "catalog caption did not fit");
        let body = core::str::from_utf8(&buf[..n]).unwrap_or("");
        assert!(body.contains("\"id\":1"), "{body}");
        assert!(body.contains("\"id\":2"), "{body}");
        assert!(body.contains("\"id\":3"), "{body}");
        assert!(body.contains("\"state\":\"waiting\""), "{body}");
        assert!(body.contains("\"image_type\":\"ubuntu\""), "{body}");
        assert!(body.contains("\"start\":true"), "{body}");
        assert!(crate::mgmt::iso_library::choose_held_library());
        let n = write_list_json(
            &mut buf,
            numbers,
            true,
            &crate::mgmt::guest_slots::views(),
            true,
            &disks,
        );
        let chosen = core::str::from_utf8(&buf[..n]).unwrap_or("");
        assert!(
            chosen.contains(
                "\"state\":\"loading\",\"disk_mib\":0,\"image_type\":\"ubuntu\",\"start\":false"
            ),
            "{chosen}"
        );
        crate::mgmt::iso_library::clear_library_for_test();
        clear_perc_spa_choice_for_test();
    }

    #[test]
    fn decide_boots_the_row_and_places_the_tail() {
        let spare = IRON_LD1_BYTES;
        let window = SLICE1_WINDOW_BYTES;
        assert_eq!(
            decide(spare, window, true, CatalogAction::Start),
            CatalogDecision::BootInstalled
        );
        assert_eq!(
            decide(0, window, false, CatalogAction::Start),
            CatalogDecision::Refuse(CatalogRefuse::NoGuest)
        );
        assert_eq!(
            decide(
                spare,
                window,
                true,
                CatalogAction::Windows {
                    disk_mib: 8192,
                    ram_mib: 4096,
                    cpu: 2,
                }
            ),
            CatalogDecision::Refuse(CatalogRefuse::WindowsLater)
        );
        assert_eq!(
            decide(
                spare,
                window,
                true,
                CatalogAction::Linux {
                    disk_mib: 0,
                    ram_mib: 2048,
                    cpu: 1
                }
            ),
            CatalogDecision::Refuse(CatalogRefuse::BadDisk)
        );
        assert_eq!(
            decide(
                spare,
                window,
                true,
                CatalogAction::Linux {
                    disk_mib: 8192,
                    ram_mib: 2048,
                    cpu: 1
                }
            ),
            CatalogDecision::InstallLinux {
                disk_bytes: SLICE1_WINDOW_BYTES
            }
        );
        assert_eq!(
            decide(
                spare,
                window,
                true,
                CatalogAction::Linux {
                    disk_mib: 10240,
                    ram_mib: 2048,
                    cpu: 1
                }
            ),
            CatalogDecision::PlaceTail {
                spare_off: SLICE1_WINDOW_BYTES,
                disk_bytes: 10_240u64 * 1024 * 1024
            }
        );
        assert!(matches!(
            decide(
                0,
                window,
                false,
                CatalogAction::Linux {
                    disk_mib: 10240,
                    ram_mib: 2048,
                    cpu: 1
                }
            ),
            CatalogDecision::Refuse(CatalogRefuse::LargerThanWindow { .. })
        ));
        assert!(matches!(
            decide(
                spare,
                window,
                true,
                CatalogAction::Linux {
                    disk_mib: 4_000_000,
                    ram_mib: 2048,
                    cpu: 1,
                }
            ),
            CatalogDecision::Refuse(CatalogRefuse::LargerThanTail { .. })
        ));
        assert!(prop_guest_catalog());
    }

    #[test]
    fn m88_next_disk_starts_after_the_existing_tail() {
        let spare = IRON_LD1_BYTES;
        let window = SLICE1_WINDOW_BYTES;
        let ten = 10_240u64 * 1024 * 1024;
        let occupied = window + ten;
        assert_eq!(
            decide_with_layout(
                spare,
                window,
                true,
                occupied,
                0,
                CatalogAction::Linux {
                    disk_mib: 20480,
                    ram_mib: 2048,
                    cpu: 1
                }
            ),
            CatalogDecision::PlaceTail {
                spare_off: occupied,
                disk_bytes: 20_480u64 * 1024 * 1024
            }
        );
        let iso = 2u64 * 1024 * 1024 * 1024;
        assert!(matches!(
            decide_with_layout(
                spare,
                window,
                true,
                crate::mgmt::iso_library::library_floor(spare, iso).unwrap(),
                iso,
                CatalogAction::Linux {
                    disk_mib: 10240,
                    ram_mib: 2048,
                    cpu: 1
                }
            ),
            CatalogDecision::Refuse(CatalogRefuse::LargerThanTail { .. })
        ));
    }

    fn exchange(raw: &str) -> (u16, String) {
        crate::mgmt::guest_nic::clear_panel_for_test();
        clear_perc_spa_choice_for_test();
        let mut table = VmTable::new();
        let mut images = ImageTable::new();
        let mut iso_plan = IsoDeployPlan::empty();
        let mut iso_install = InstallToDiskPlan::empty();
        let mut out = [0u8; HTTP_RESPONSE_CAP];
        let n = handle_http_request(
            &mut table,
            &mut images,
            &mut iso_plan,
            &mut iso_install,
            raw,
            &mut out,
        )
        .unwrap_or(0);
        let s = core::str::from_utf8(&out[..n]).unwrap_or("").to_string();
        let status = s
            .split_whitespace()
            .nth(1)
            .unwrap_or("0")
            .parse()
            .unwrap_or(0);
        (status, s)
    }

    #[test]
    fn http_lists_an_empty_catalog_and_refuses_the_form_default() {
        let _guard = crate::mgmt::guest_autostart::test_lock();
        let _ = crate::mgmt::guest_autostart::clear();
        let (st, body) = exchange("GET /perc/guests HTTP/1.1\r\n\r\n");
        assert_eq!(st, 401, "{body}");
        let (st, body) =
            exchange("GET /perc/guests HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n");
        assert_eq!(st, 200, "{body}");
        assert!(body.contains("\"waiting\":false"), "{body}");
        assert!(body.contains("\"guests\":[]"), "{body}");
        assert!(body.contains("\"placeable_bytes\":8589934592"), "{body}");
        assert!(
            body.contains("\"cap\":\"Spare 0 MiB. Used 0. Free 0. Placeable 8192.\""),
            "{body}"
        );
        assert!(
            body.contains("\"note\":\"No latched spare image."),
            "{body}"
        );
        assert!(body.contains("\"autostart\":{\"n\":0"), "{body}");
        let (st, body) = exchange(
            "POST /perc/guests/1/boot-next/15 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 200, "{body}");
        assert_eq!(crate::mgmt::guest_autostart::shown().count, 1);
        assert_eq!(crate::mgmt::guest_autostart::shown().delay_secs, 15);
        let (st, body) = exchange(
            "POST /perc/guests/boot-next/clear HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 200, "{body}");
        assert_eq!(crate::mgmt::guest_autostart::shown().count, 0);
        let (st, body) = exchange(
            "POST /perc/guests/1/start HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 409, "{body}");
        assert!(body.contains("noguest"), "{body}");
        let (st, body) = exchange(
            "POST /perc/guests/2/start HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 409, "{body}");
        assert!(body.contains("notail"), "{body}");
        let (st, body) = exchange(
            "POST /perc/guests/disk/19327352832/start HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 409, "{body}");
        assert!(body.contains("nodisk"), "{body}");
        let (st, body) = exchange(
            "POST /perc/guests/stop HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 409, "{body}");
        assert!(body.contains("idle"), "{body}");
        crate::mgmt::guest_power::reset_for_test();
        let _power = crate::mgmt::guest_power::test_lock();
        let (st, body) = exchange(
            "POST /perc/guests/power/shutdown HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 200, "{body}");
        assert!(body.contains("\"ask\":\"shutdown\""), "{body}");
        assert!(body.contains("\"acked\":false"), "{body}");
        assert_eq!(
            crate::devices::guest_platform::io(0xB000, true, 2, 0) as u16,
            crate::mgmt::guest_power::PM1_STS_PWRBTN
        );
        let _ = crate::devices::guest_platform::io(
            0xB000,
            false,
            2,
            u64::from(crate::mgmt::guest_power::PM1_STS_PWRBTN),
        );
        let (st, body) = exchange(
            "GET /perc/guests/power HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 200, "{body}");
        assert!(body.contains("\"ask\":\"shutdown\""), "{body}");
        assert!(body.contains("\"acked\":true"), "{body}");
        drop(_power);
        crate::mgmt::guest_power::reset_for_test();
        let (st, body) = exchange(
            "POST /perc/guests/1/linux/10240 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 409, "{body}");
        assert!(body.contains("\"reason\":\"window\""), "{body}");
        assert!(body.contains("\"placeable_bytes\":8589934592"), "{body}");
        let (st, body) = exchange(
            "POST /perc/guests/1/linux/8192 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 409, "{body}");
        assert!(body.contains("noimage"), "{body}");
        let (st, body) = exchange(
            "POST /perc/guests/1/windows/8192 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 409, "{body}");
        assert!(body.contains("windows"), "{body}");
    }

    #[test]
    fn vcpu_count_route_saves_and_the_page_posts_it() {
        let html = include_str!("../assets/webui.html");
        assert!(html.contains("\"/perc/cpu/\""));
        let (st, _) = exchange("POST /perc/cpu/42/2 HTTP/1.1\r\n\r\n");
        assert_eq!(st, 401);
        let (st, body) = exchange(
            "POST /perc/cpu/42/9 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 400, "{body}");
        let (st, body) = exchange(
            "POST /perc/cpu/42/2 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 200, "{body}");
        assert!(body.contains("\"n\":2"), "{body}");
        let (st, body) =
            exchange("GET /perc/guests HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n");
        assert_eq!(st, 200, "{body}");
        assert!(body.contains("\"cpu_max\":4"), "{body}");
        assert!(body.contains("\"cpu\":[{\"off\":42,\"n\":2}]"), "{body}");
        let src = include_str!("guest_catalog.rs");
        let route = src
            .split_once("fn cpu_rest")
            .unwrap()
            .1
            .split_once("fn parse_nic_route")
            .unwrap()
            .0;
        let flush = route.find("flush_guest_cpu()").unwrap();
        let audit = route.find("AuditEvent::GuestCpuSaved").unwrap();
        assert!(flush < audit, "the save is audited after the spare flush");
    }

    #[test]
    fn windows_create_rolls_back_disk_and_profile_when_store_tail_refuses() {
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        crate::mgmt::iso_library::clear_library_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        clear_perc_spa_choice_for_test();
        let sector = [0xA5u8; 512];
        let mut raw = Vec::new();
        raw.extend_from_slice(
            b"POST /perc/library/0/1024 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\nContent-Length: 512\r\n\r\n",
        );
        raw.extend_from_slice(&sector);
        let mut out = [0u8; 512];
        let n = crate::mgmt::iso_library::library_http_response(&raw, &mut out).unwrap();
        assert!(core::str::from_utf8(&out[..n]).unwrap().contains("200"));
        raw.clear();
        raw.extend_from_slice(
            b"POST /perc/library/512/1024 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\nContent-Length: 512\r\n\r\n",
        );
        raw.extend_from_slice(&sector);
        let n = crate::mgmt::iso_library::library_http_response(&raw, &mut out).unwrap();
        assert!(core::str::from_utf8(&out[..n]).unwrap().contains("200"));
        assert!(crate::mgmt::iso_library::library_complete());
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let spare = crate::mgmt::megaraid::perc_spare_bytes();
        let first = create_windows(64, 4096, 2, spare);
        match first {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let text = core::str::from_utf8(&body[..len]).unwrap_or("");
                assert_eq!(status, 200, "{text}");
            }
            other => panic!("first Windows create: {other:?}"),
        }
        let mut disks = [(0u64, 0u64); 4];
        assert_eq!(crate::mgmt::disk_store::copy_disks(&mut disks), 1);
        let first_off = disks[0].0;
        assert!(crate::mgmt::guest_cpu::is_windows(first_off));
        let second = create_windows(64, 4096, 2, spare);
        match second {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let text = core::str::from_utf8(&body[..len]).unwrap_or("");
                assert_eq!(status, 409, "{text}");
                assert!(text.contains("chosen"), "{text}");
            }
            other => panic!("second Windows create: {other:?}"),
        }
        assert_eq!(crate::mgmt::disk_store::copy_disks(&mut disks), 1);
        assert_eq!(disks[0].0, first_off);
        assert!(crate::mgmt::guest_cpu::is_windows(first_off));
        let shown = crate::mgmt::guest_cpu::shown();
        assert_eq!(shown.iter().filter(|(off, _)| *off != 0).count(), 1);
        assert_eq!(shown[0].0, first_off);
        crate::mgmt::iso_library::clear_library_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        clear_perc_spa_choice_for_test();
    }

    #[test]
    fn b11_agent_json_fits_four_online_guests() {
        crate::mgmt::guest_agent::reset_for_test();
        let host = "abcdefghijklmnopqrstuvwxyz0123456789._-abcdefghijklmnopqrstuvwx";
        assert_eq!(host.len(), 63);
        let ten = 10_240u64 * 1024 * 1024;
        let disks = [
            FoundDisk {
                spare_off: SLICE1_WINDOW_BYTES,
                disk_bytes: ten,
            },
            FoundDisk {
                spare_off: SLICE1_WINDOW_BYTES + ten,
                disk_bytes: ten,
            },
            FoundDisk {
                spare_off: SLICE1_WINDOW_BYTES + 2 * ten,
                disk_bytes: ten,
            },
        ];
        let views = [
            crate::mgmt::guest_slots::SlotView {
                choice: PercSpaChoice::BootInstalled,
                stopped: false,
                tail_off: None,
                cd: false,
            },
            crate::mgmt::guest_slots::SlotView {
                choice: PercSpaChoice::TailBoot { disk_bytes: ten },
                stopped: false,
                tail_off: Some(disks[0].spare_off),
                cd: false,
            },
            crate::mgmt::guest_slots::SlotView {
                choice: PercSpaChoice::TailBoot { disk_bytes: ten },
                stopped: false,
                tail_off: Some(disks[1].spare_off),
                cd: false,
            },
            crate::mgmt::guest_slots::SlotView {
                choice: PercSpaChoice::TailBoot { disk_bytes: ten },
                stopped: false,
                tail_off: Some(disks[2].spare_off),
                cd: false,
            },
        ];
        for s in 0..4 {
            crate::guest::slot::set_on(s, true);
            crate::guest::slot::with_slot(s, || {
                crate::mgmt::guest_agent::feed_line(&format!("GA1 HELLO linux 1 host={host}"));
                crate::mgmt::guest_agent::feed_line(
                    "GA1 IP 255.255.255.254,255.255.255.253,255.255.255.252,255.255.255.251",
                );
            });
        }
        let mut buf = [0u8; CATALOG_BODY_CAP];
        let n = write_list_json(
            &mut buf,
            catalog_numbers(IRON_LD1_BYTES, SLICE1_WINDOW_BYTES, true),
            false,
            &views,
            true,
            &disks,
        );
        let full = core::str::from_utf8(&buf[..n]).unwrap_or("");
        assert!(n > 0, "list_json truncated at worst-case B11 payload");
        assert!(full.contains("\"agent\":{\"online\":true"), "{full}");
        assert!(full.contains(host), "{full}");
        assert!(n < CATALOG_BODY_CAP, "{n}");
        let mut overview = [0u8; crate::mgmt::host_overview::OVERVIEW_BODY_CAP];
        // Overview rebuilds the live list; prove the cap itself is large
        // enough for a catalog body of this size plus the other objects.
        assert!(
            n + 2048 < crate::mgmt::host_overview::OVERVIEW_BODY_CAP,
            "overview cap {} catalog {n}",
            crate::mgmt::host_overview::OVERVIEW_BODY_CAP
        );
        let on = crate::mgmt::host_overview::overview_json(&mut overview);
        assert!(on > 0, "overview_json truncated");
        let html = include_str!("../assets/webui.html");
        assert!(html.contains("Sync time"));
        assert!(html.contains("/agent/time-sync"));
        assert!(html.contains("running · agent"));
        assert!(html.contains("PAUSED · agent"));
        assert!(html.contains("vm.agent.hostname+\" · \"+meta"));
        assert!(!html.contains("a+=\" \"+vm.agent.hostname"));
        assert!(html.contains("ts.disabled=!!vm.paused"));
        for s in 0..4 {
            crate::guest::slot::set_on(s, false);
        }
        crate::mgmt::guest_agent::reset_for_test();
    }

    #[test]
    fn b11_agent_rest_auth_idle_and_offline() {
        crate::mgmt::guest_agent::reset_for_test();
        clear_perc_spa_choice_for_test();
        let unauth = guest_catalog_rest(RestMethod::Get, "/perc/guests/agent", false);
        assert_eq!(unauth, GuestCatalogHttp::Unauthorized);
        let idle = guest_catalog_rest(RestMethod::Get, "/perc/guests/agent", true);
        match idle {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 409);
                assert!(std::str::from_utf8(&body[..len]).unwrap().contains("idle"));
            }
            other => panic!("{other:?}"),
        }
        let bad = guest_catalog_rest(RestMethod::Post, "/perc/guests/agent", true);
        assert_eq!(bad, GuestCatalogHttp::BadMethod);
        crate::guest::slot::with_slot(0, || apply_spa_choice(true, CHOICE_BOOT));
        let offline = guest_catalog_rest(RestMethod::Post, "/perc/guests/agent/shutdown", true);
        match offline {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 409, "{t}");
                assert!(t.contains("offline"), "{t}");
            }
            other => panic!("{other:?}"),
        }
        crate::guest::slot::with_slot(0, || {
            crate::mgmt::guest_agent::feed_line("GA1 HELLO linux 1 host=raynusrv2");
        });
        let shut = guest_catalog_rest(RestMethod::Post, "/perc/guests/power/shutdown", true);
        match shut {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{t}");
                assert!(t.contains("\"via\":\"agent\""), "{t}");
            }
            other => panic!("{other:?}"),
        }
        crate::mgmt::guest_agent::reset_for_test();
        clear_perc_spa_choice_for_test();
        crate::mgmt::guest_power::reset_for_test();
    }

    #[test]
    fn b11_agent_shutdown_tx_full_is_409() {
        crate::mgmt::guest_agent::reset_for_test();
        clear_perc_spa_choice_for_test();
        crate::guest::slot::with_slot(0, || apply_spa_choice(true, CHOICE_BOOT));
        crate::guest::slot::with_slot(0, || {
            crate::mgmt::guest_agent::feed_line("GA1 HELLO linux 1");
            let used = crate::mgmt::guest_agent::tx_len_for_test();
            let room = crate::mgmt::guest_agent::TX_CAP.saturating_sub(used);
            if room > 0 {
                crate::mgmt::guest_agent::enqueue_for_test(&vec![b'A'; room]);
            }
        });
        let full = guest_catalog_rest(RestMethod::Post, "/perc/guests/agent/shutdown", true);
        match full {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 409, "{t}");
                assert!(t.contains("tx_full"), "{t}");
            }
            other => panic!("{other:?}"),
        }
        crate::mgmt::guest_agent::reset_for_test();
        clear_perc_spa_choice_for_test();
    }

    #[test]
    fn b12_seed_rest_create_attach_and_delete() {
        crate::mgmt::cloud_init::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        let unauth = guest_catalog_rest(RestMethod::Get, "/perc/guests/disk/0/seed", false);
        assert_eq!(unauth, GuestCatalogHttp::Unauthorized);
        let html = include_str!("../assets/webui.html");
        assert!(html.contains("f-host"));
        assert!(html.contains("/seed"));
        assert!(crate::mgmt::webui::webui_len() + 512 <= crate::mgmt::http::HTTP_RESPONSE_CAP);
        let bad = guest_catalog_rest_with_body(
            RestMethod::Post,
            "/perc/guests/1/linux/10240",
            true,
            r#"{"hostname":"bad host","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab"}"#,
        );
        match bad {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 400);
                assert!(std::str::from_utf8(&body[..len])
                    .unwrap()
                    .contains("badseed"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(crate::mgmt::disk_store::copy_disks(&mut [(0, 0); 4]), 0);

        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let carved = crate::mgmt::disk_store::carve(64).unwrap();
        let nodisk = guest_catalog_rest(RestMethod::Get, "/perc/guests/disk/99/seed", true);
        match nodisk {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 409);
                assert!(std::str::from_utf8(&body[..len])
                    .unwrap()
                    .contains("nodisk"));
            }
            other => panic!("{other:?}"),
        }
        let path = format!("/perc/guests/disk/{}/seed", carved.spare_off);
        let post = guest_catalog_rest_with_body(
            RestMethod::Post,
            &path,
            true,
            r#"{"hostname":"web01","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab"}"#,
        );
        match post {
            GuestCatalogHttp::Ready { status, .. } => assert_eq!(status, 200),
            other => panic!("{other:?}"),
        }
        let got = guest_catalog_rest(RestMethod::Get, &path, true);
        match got {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{t}");
                assert!(t.contains("web01"), "{t}");
                assert!(t.contains("\"mode\":\"cloud\""), "{t}");
                assert!(!t.contains("ssh-ed25519"), "{t}");
            }
            other => panic!("{other:?}"),
        }
        crate::mgmt::guest_cpu::save_profile(carved.spare_off, 1, true, 2048).unwrap();
        let win = guest_catalog_rest_with_body(
            RestMethod::Post,
            &path,
            true,
            r#"{"hostname":"web01","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab"}"#,
        );
        match win {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 409);
                assert!(std::str::from_utf8(&body[..len])
                    .unwrap()
                    .contains("windows"));
            }
            other => panic!("{other:?}"),
        }
        crate::mgmt::guest_cpu::remove(carved.spare_off);
        let del = guest_catalog_rest(RestMethod::Delete, &path, true);
        match del {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 200);
                assert!(std::str::from_utf8(&body[..len])
                    .unwrap()
                    .contains("cleared"));
            }
            other => panic!("{other:?}"),
        }
        let spec = crate::mgmt::cloud_init::validate_seed(
            "web01",
            "ubuntu",
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab",
            crate::mgmt::cloud_init::SeedMode::Cloud,
        )
        .unwrap();
        crate::mgmt::cloud_init::save(carved.spare_off, spec).unwrap();
        crate::mgmt::disk_store::delete_disk(carved.spare_off).unwrap();
        assert!(crate::mgmt::cloud_init::get(carved.spare_off).is_none());
        crate::mgmt::cloud_init::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::guest_cpu::remove(carved.spare_off);
    }

    fn fill_library_for_seed_create() {
        crate::mgmt::iso_library::clear_library_for_test();
        let sector = [0xA5u8; 512];
        let mut raw = Vec::new();
        raw.extend_from_slice(
            b"POST /perc/library/0/1024 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\nContent-Length: 512\r\n\r\n",
        );
        raw.extend_from_slice(&sector);
        let mut out = [0u8; 512];
        let _ = crate::mgmt::iso_library::library_http_response(&raw, &mut out);
        raw.clear();
        raw.extend_from_slice(
            b"POST /perc/library/512/1024 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\nContent-Length: 512\r\n\r\n",
        );
        raw.extend_from_slice(&sector);
        let _ = crate::mgmt::iso_library::library_http_response(&raw, &mut out);
    }

    #[test]
    fn b12_seeded_linux_create_binds_slot_and_json() {
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        crate::mgmt::cloud_init::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        clear_perc_spa_choice_for_test();
        for s in 0..4 {
            crate::guest::slot::set_on(s, false);
            crate::guest::slot::with_slot(s, || {
                crate::mgmt::cloud_init::clear_slot();
                let _ = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
            });
        }
        let nodisk = guest_catalog_rest_with_body(
            RestMethod::Post,
            "/perc/guests/1/linux/10240",
            true,
            r#"{"hostname":"web01","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab","mode":"autoinstall"}"#,
        );
        match nodisk {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 409);
                assert!(std::str::from_utf8(&body[..len])
                    .unwrap()
                    .contains("nodisk"));
            }
            other => panic!("{other:?}"),
        }

        fill_library_for_seed_create();
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        crate::guest::slot::with_slot(0, || {
            let _ = crate::mgmt::perc_boot_choice::apply_spa_choice(true, CHOICE_BOOT);
            crate::mgmt::cloud_init::clear_slot();
        });
        crate::guest::slot::set_on(0, true);

        let created = guest_catalog_rest_with_body(
            RestMethod::Post,
            "/perc/guests/1/linux/64",
            true,
            r#"{"hostname":"web01","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab","mode":"autoinstall"}"#,
        );
        match created {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{t}");
                assert!(t.ends_with(",\"seed\":true}"), "{t}");
                assert_eq!(t.matches('{').count(), t.matches('}').count(), "{t}");
            }
            other => panic!("{other:?}"),
        }
        crate::guest::slot::with_slot(0, || {
            assert!(
                !crate::mgmt::cloud_init::slot_seed_present(),
                "slot 0 must stay unseeded"
            );
        });
        crate::guest::slot::with_slot(1, || {
            assert!(crate::mgmt::cloud_init::slot_seed_present());
            assert!(crate::mgmt::cloud_init::slot_autoinstall_enabled());
        });

        for s in 0..4 {
            crate::guest::slot::set_on(s, false);
        }
        clear_perc_spa_choice_for_test();
        crate::mgmt::cloud_init::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::iso_library::clear_library_for_test();
    }

    #[test]
    fn b12_list_json_fits_sixteen_seeded_disks_and_four_agents() {
        crate::mgmt::cloud_init::reset_for_test();
        crate::mgmt::guest_agent::reset_for_test();
        let spec = crate::mgmt::cloud_init::validate_seed(
            "abcdefghijklmnopqrstuvwxyz0123456789-abcdefghijklmnopqrstuv",
            "ubuntu",
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab",
            crate::mgmt::cloud_init::SeedMode::Autoinstall,
        )
        .unwrap();
        let ten = 10_240u64 * 1024 * 1024;
        let mut disks = [FoundDisk {
            spare_off: 0,
            disk_bytes: 0,
        }; 16];
        for i in 0..16 {
            disks[i] = FoundDisk {
                spare_off: SLICE1_WINDOW_BYTES + (i as u64) * ten,
                disk_bytes: ten,
            };
            crate::mgmt::cloud_init::save(disks[i].spare_off, spec).unwrap();
            assert!(crate::mgmt::guest_tools::arm(disks[i].spare_off));
        }
        let host = "abcdefghijklmnopqrstuvwxyz0123456789._-abcdefghijklmnopqrstuvwx";
        let views = [
            crate::mgmt::guest_slots::SlotView {
                choice: PercSpaChoice::TailBoot { disk_bytes: ten },
                stopped: false,
                tail_off: Some(disks[0].spare_off),
                cd: false,
            },
            crate::mgmt::guest_slots::SlotView {
                choice: PercSpaChoice::TailBoot { disk_bytes: ten },
                stopped: false,
                tail_off: Some(disks[1].spare_off),
                cd: false,
            },
            crate::mgmt::guest_slots::SlotView {
                choice: PercSpaChoice::TailBoot { disk_bytes: ten },
                stopped: false,
                tail_off: Some(disks[2].spare_off),
                cd: false,
            },
            crate::mgmt::guest_slots::SlotView {
                choice: PercSpaChoice::TailBoot { disk_bytes: ten },
                stopped: false,
                tail_off: Some(disks[3].spare_off),
                cd: false,
            },
        ];
        for s in 0..4 {
            crate::guest::slot::set_on(s, true);
            crate::guest::slot::with_slot(s, || {
                crate::mgmt::guest_agent::feed_line(&format!("GA1 HELLO linux 1 host={host}"));
                crate::mgmt::guest_agent::feed_line(
                    "GA1 IP 255.255.255.254,255.255.255.253,255.255.255.252,255.255.255.251",
                );
            });
        }
        let mut buf = [0u8; CATALOG_BODY_CAP];
        let n = write_list_json(
            &mut buf,
            catalog_numbers(IRON_LD1_BYTES, SLICE1_WINDOW_BYTES, false),
            false,
            &views,
            false,
            &disks,
        );
        let full = core::str::from_utf8(&buf[..n]).unwrap_or("");
        assert!(n > 0 && n < CATALOG_BODY_CAP, "{n} {full}");
        assert!(full.contains("\"seed\":{\"hostname\":"), "{full}");
        assert_eq!(full.matches("\"seed\":").count(), 16, "{full}");
        assert_eq!(full.matches("\"tools\":true").count(), 16, "{full}");
        assert!(n + 1024 < CATALOG_BODY_CAP, "catalog headroom {n}");
        crate::mgmt::guest_tools::reset_for_test();
        for s in 0..4 {
            crate::guest::slot::set_on(s, false);
        }
        crate::mgmt::guest_agent::reset_for_test();
        crate::mgmt::cloud_init::reset_for_test();
    }

    #[test]
    fn b12_window_autoinstall_is_refused_and_running_keeps_prior_seed() {
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        crate::mgmt::cloud_init::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        clear_perc_spa_choice_for_test();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(true);
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();

        let auto = guest_catalog_rest_with_body(
            RestMethod::Post,
            "/perc/guests/1/linux/8192",
            true,
            r#"{"hostname":"web01","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab","mode":"autoinstall"}"#,
        );
        match auto {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 409, "{t}");
                assert!(t.contains("window_autoinstall"), "{t}");
            }
            other => panic!("{other:?}"),
        }
        assert!(crate::mgmt::cloud_init::get(0).is_none());

        let prior = crate::mgmt::cloud_init::validate_seed(
            "keepme",
            "ubuntu",
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab",
            crate::mgmt::cloud_init::SeedMode::Cloud,
        )
        .unwrap();
        crate::mgmt::cloud_init::save(0, prior).unwrap();
        crate::guest::slot::with_slot(0, || {
            let _ = crate::mgmt::perc_boot_choice::apply_spa_choice(true, CHOICE_BOOT);
        });
        crate::guest::slot::set_on(0, true);

        let running = guest_catalog_rest_with_body(
            RestMethod::Post,
            "/perc/guests/1/linux/8192",
            true,
            r#"{"hostname":"web01","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab","mode":"cloud"}"#,
        );
        match running {
            GuestCatalogHttp::Ready {
                status,
                body,
                len,
                audit_choice,
                ..
            } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{t}");
                assert!(t.contains("running"), "{t}");
                assert!(!t.contains("seed"), "{t}");
                assert!(audit_choice.is_none());
            }
            other => panic!("{other:?}"),
        }
        let kept = crate::mgmt::cloud_init::get(0).unwrap();
        assert_eq!(kept.spec.hostname_str(), "keepme");
        assert_eq!(kept.spec.mode, crate::mgmt::cloud_init::SeedMode::Cloud);

        crate::guest::slot::set_on(0, false);
        clear_perc_spa_choice_for_test();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(false);
        crate::mgmt::cloud_init::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
    }

    #[test]
    fn b15_template_and_clone_refuse_start_autostart_and_seed() {
        crate::mgmt::disk_clone::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::cloud_init::reset_for_test();
        let _auto = crate::mgmt::guest_autostart::test_lock();
        let _ = crate::mgmt::guest_autostart::clear();
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let disk = crate::mgmt::disk_store::carve(64).unwrap();
        let off = disk.spare_off;
        crate::mgmt::disk_store::set_template(off, true).unwrap();
        let start = guest_catalog_rest(
            RestMethod::Post,
            &format!("/perc/guests/disk/{off}/start"),
            true,
        );
        match start {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 409);
                assert!(std::str::from_utf8(&body[..len])
                    .unwrap()
                    .contains("template"));
            }
            other => panic!("{other:?}"),
        }
        let next = guest_catalog_rest(
            RestMethod::Post,
            &format!("/perc/guests/disk/{off}/boot-next/0"),
            true,
        );
        match next {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 409);
                assert!(std::str::from_utf8(&body[..len])
                    .unwrap()
                    .contains("template"));
            }
            other => panic!("{other:?}"),
        }
        let install = crate::mgmt::disk_store::disk_store_rest(
            RestMethod::Post,
            &format!("/perc/disks/{off}/install"),
            true,
        );
        match install {
            crate::mgmt::disk_store::StoreHttp::Json { status, len, body } => {
                let text = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 409, "{text}");
                assert!(text.contains("template"), "{text}");
            }
            crate::mgmt::disk_store::StoreHttp::Unauthorized
            | crate::mgmt::disk_store::StoreHttp::NotMine => panic!("install refused unexpectedly"),
        }
        crate::mgmt::disk_store::set_template(off, false).unwrap();
        let (dst, _) = crate::mgmt::disk_clone::start_clone(off, None).unwrap();
        let seed = guest_catalog_rest_with_body(
            RestMethod::Post,
            &format!("/perc/guests/disk/{off}/seed"),
            true,
            r#"{"hostname":"web01","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab"}"#,
        );
        match seed {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 409);
                assert!(std::str::from_utf8(&body[..len])
                    .unwrap()
                    .contains("cloning"));
            }
            other => panic!("{other:?}"),
        }
        let html = include_str!("../assets/webui.html");
        assert!(html.contains("/clone"));
        assert!(html.contains("clone-st"));
        assert!(html.contains("/template"));
        assert!(crate::mgmt::webui::webui_len() + 512 <= crate::mgmt::http::HTTP_RESPONSE_CAP);
        let _ = crate::mgmt::disk_clone::cancel_clone();
        assert!(!crate::mgmt::disk_store::disk_known(dst));
        crate::mgmt::disk_clone::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::cloud_init::reset_for_test();
    }

    #[test]
    fn b15_clone_seed_defaults_to_cloud_and_refuses_autoinstall() {
        crate::mgmt::disk_clone::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::cloud_init::reset_for_test();
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let disk = crate::mgmt::disk_store::carve(64).unwrap();
        let omitted = guest_catalog_rest_with_body(
            RestMethod::Post,
            &format!("/perc/disks/{}/clone", disk.spare_off),
            true,
            r#"{"hostname":"web01","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab"}"#,
        );
        match omitted {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let text = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{text}");
            }
            other => panic!("{other:?}"),
        }
        let status = guest_catalog_rest(RestMethod::Get, "/perc/clone/status", true);
        let dst = match status {
            GuestCatalogHttp::Ready { body, len, .. } => {
                let text = std::str::from_utf8(&body[..len]).unwrap();
                text.split("\"dst_off\":")
                    .nth(1)
                    .unwrap()
                    .split(',')
                    .next()
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(
            crate::mgmt::cloud_init::get(dst).unwrap().spec.mode,
            crate::mgmt::cloud_init::SeedMode::Cloud
        );
        let _ = crate::mgmt::disk_clone::cancel_clone();
        let auto = guest_catalog_rest_with_body(
            RestMethod::Post,
            &format!("/perc/disks/{}/clone", disk.spare_off),
            true,
            r#"{"hostname":"web01","username":"ubuntu","ssh_key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJustATestKeyBlob0123456789ab","mode":"autoinstall"}"#,
        );
        match auto {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 409);
                assert!(std::str::from_utf8(&body[..len])
                    .unwrap()
                    .contains("clone_autoinstall"));
            }
            other => panic!("{other:?}"),
        }
        crate::mgmt::disk_clone::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::cloud_init::reset_for_test();
    }

    #[test]
    fn b15_start_tail_refuses_template_and_cloning() {
        crate::mgmt::disk_clone::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(true);
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let disk = crate::mgmt::disk_store::carve(64).unwrap();
        assert_eq!(disk.spare_off, crate::mgmt::megaraid::PERC_IMAGE_BYTES);
        crate::mgmt::disk_store::set_template(disk.spare_off, true).unwrap();
        let templ = guest_catalog_rest(RestMethod::Post, "/perc/guests/2/start", true);
        match templ {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 409);
                assert!(std::str::from_utf8(&body[..len])
                    .unwrap()
                    .contains("template"));
            }
            other => panic!("{other:?}"),
        }
        crate::mgmt::disk_store::set_template(disk.spare_off, false).unwrap();
        let (_dst, _) = crate::mgmt::disk_clone::start_clone(disk.spare_off, None).unwrap();
        let cloning = guest_catalog_rest(RestMethod::Post, "/perc/guests/2/start", true);
        match cloning {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 409);
                assert!(std::str::from_utf8(&body[..len])
                    .unwrap()
                    .contains("cloning"));
            }
            other => panic!("{other:?}"),
        }
        let _ = crate::mgmt::disk_clone::cancel_clone();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(false);
        crate::mgmt::disk_clone::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
    }

    fn finish_clone_for_test(src_off: u64, dst_off: u64) {
        let mut guard = 0usize;
        while crate::mgmt::disk_clone::is_busy(src_off) || crate::mgmt::disk_clone::is_busy(dst_off)
        {
            assert!(crate::mgmt::disk_clone::step_clone_with(
                16,
                |_s, _d, _total, _rel, _buf| { crate::mgmt::megaraid::CloneChunkOutcome::Copied }
            ));
            guard += 1;
            assert!(guard < 10_000, "clone did not finish");
        }
    }

    #[test]
    fn b15_fifth_cloned_tail_is_listed_and_start_is_not_nodisk() {
        crate::mgmt::disk_clone::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(true);
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let mut offs = [0u64; 4];
        for slot in offs.iter_mut() {
            *slot = crate::mgmt::disk_store::carve(64).unwrap().spare_off;
        }
        let (dst, _) = crate::mgmt::disk_clone::start_clone(offs[3], None).unwrap();
        finish_clone_for_test(offs[3], dst);
        assert!(crate::mgmt::disk_store::disk_known(dst));
        assert!(!crate::mgmt::disk_clone::is_busy(dst));

        let list = guest_catalog_rest(RestMethod::Get, "/perc/guests", true);
        match list {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let text = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{text}");
                assert!(
                    text.contains(&format!("\"boot\":\"/perc/guests/disk/{dst}/start\"")),
                    "{text}"
                );
                assert_eq!(text.matches("\"name\":\"disk\"").count(), 5, "{text}");
            }
            other => panic!("{other:?}"),
        }

        let start = guest_catalog_rest(
            RestMethod::Post,
            &format!("/perc/guests/disk/{dst}/start"),
            true,
        );
        match start {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let text = std::str::from_utf8(&body[..len]).unwrap();
                assert!(
                    !text.contains("nodisk"),
                    "fifth cloned disk must be discoverable: {status} {text}"
                );
            }
            other => panic!("{other:?}"),
        }

        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(false);
        crate::mgmt::disk_clone::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        clear_perc_spa_choice_for_test();
    }

    #[test]
    fn b15_list_and_overview_fit_sixteen_tails_window_iso_and_four_agents() {
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        crate::mgmt::iso_library::clear_library_for_test();
        crate::mgmt::guest_agent::reset_for_test();
        crate::mgmt::cloud_init::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        clear_perc_spa_choice_for_test();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(true);
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();

        let mut disks = [FoundDisk {
            spare_off: 0,
            disk_bytes: 0,
        }; GUEST_DISK_MAX];
        for i in 0..GUEST_DISK_MAX {
            let carved = crate::mgmt::disk_store::carve(64).unwrap();
            disks[i] = FoundDisk {
                spare_off: carved.spare_off,
                disk_bytes: carved.disk_bytes,
            };
            assert!(crate::mgmt::guest_tools::arm(carved.spare_off));
        }
        let mut pairs = [(0u64, 0u64); GUEST_DISK_MAX];
        assert_eq!(
            crate::mgmt::disk_store::copy_disks(&mut pairs),
            GUEST_DISK_MAX
        );

        let sector = [0x11u8; 512];
        assert!(crate::mgmt::iso_library::accept_upload(0, 1024, &sector, b"").is_ok());
        assert!(crate::mgmt::iso_library::accept_upload(512, 1024, &sector, b"").is_ok());
        assert!(crate::mgmt::iso_library::library_complete());

        let host = "abcdefghijklmnopqrstuvwxyz0123456789._-abcdefghijklmnopqrstuvwx";
        assert_eq!(host.len(), 63);
        let views = [
            crate::mgmt::guest_slots::SlotView {
                choice: PercSpaChoice::BootInstalled,
                stopped: false,
                tail_off: None,
                cd: false,
            },
            crate::mgmt::guest_slots::SlotView {
                choice: PercSpaChoice::TailBoot {
                    disk_bytes: disks[0].disk_bytes,
                },
                stopped: false,
                tail_off: Some(disks[0].spare_off),
                cd: false,
            },
            crate::mgmt::guest_slots::SlotView {
                choice: PercSpaChoice::TailBoot {
                    disk_bytes: disks[1].disk_bytes,
                },
                stopped: false,
                tail_off: Some(disks[1].spare_off),
                cd: false,
            },
            crate::mgmt::guest_slots::SlotView {
                choice: PercSpaChoice::TailBoot {
                    disk_bytes: disks[2].disk_bytes,
                },
                stopped: false,
                tail_off: Some(disks[2].spare_off),
                cd: false,
            },
        ];
        for s in 0..4 {
            crate::guest::slot::set_on(s, true);
            crate::guest::slot::with_slot(s, || {
                crate::mgmt::guest_agent::feed_line(&format!("GA1 HELLO linux 1 host={host}"));
                crate::mgmt::guest_agent::feed_line(
                    "GA1 IP 255.255.255.254,255.255.255.253,255.255.255.252,255.255.255.251",
                );
            });
        }

        // B17 worst case: every saved row pins all 15 placeable cores, and
        // each running guest has four vCPUs on two-digit cores.
        use crate::arch::host_smp;
        use crate::guest::slot;
        use crate::mgmt::guest_pin::{self, guest_pin_test as fx, PinMode};
        let prev_topo = crate::idrac::hw_topo::with_topo(|t| *t);
        crate::idrac::hw_topo::install_for_test(fx::two_node_srat());
        host_smp::set_two_node_topo_for_test(16, true);
        guest_pin::reset_for_test();
        guest_pin::put(0, PinMode::Cores(0x7fff)).unwrap();
        for d in &disks[..guest_pin::MAX_ROWS - 1] {
            guest_pin::put(d.spare_off, PinMode::Cores(0x7fff)).unwrap();
        }
        for s in 0..4 {
            let off = if s == 0 { 0 } else { disks[s - 1].spare_off };
            guest_pin::on_accepted_start(s, off, fx::NODE1_HPA);
            for v in 0..4 {
                slot::set_vcpu_up(s, v, true);
                host_smp::assign_unit(slot::unit(s, v), 10 + v);
            }
        }
        // B16: the most rows that can carry `"snaps"`.
        crate::mgmt::guest_snap::reset_for_test();
        for i in 0..crate::mgmt::guest_snap::MAX_SNAPS {
            let mut row = crate::mgmt::guest_snap::SnapRow::EMPTY;
            row.guest_off = disks[i].spare_off;
            row.snap_off = (1 << 40) + (i as u64) * (1 << 20);
            row.disk_mib = 64;
            row.vcpus = 1;
            row.name_len = 1;
            row.name[0] = b's';
            crate::mgmt::guest_snap::insert_for_test(row);
        }

        let mut buf = [0u8; CATALOG_BODY_CAP];
        let n = write_list_json(
            &mut buf,
            catalog_numbers(IRON_LD1_BYTES, SLICE1_WINDOW_BYTES, true),
            false,
            &views,
            true,
            &disks,
        );
        let full = core::str::from_utf8(&buf[..n]).unwrap_or("");
        assert!(n > 0 && n < CATALOG_BODY_CAP, "{n} {full}");
        assert!(full.ends_with('}'), "{full}");
        assert_eq!(full.matches("\"name\":\"disk\"").count(), 16, "{full}");
        assert_eq!(full.matches(",\"snaps\":1").count(), 8, "{full}");
        assert!(n + 1024 < CATALOG_BODY_CAP, "catalog headroom {n}");
        assert!(full.contains("\"name\":\"alpine\""), "{full}");
        assert_eq!(full.matches("\"tools\":true").count(), 16, "{full}");
        assert_eq!(full.matches("\"slot\":").count(), 4, "{full}");
        assert!(full.contains("\"act\":\"ISO\""), "{full}");
        assert!(full.contains("\"agent\":{\"online\":true"), "{full}");
        assert!(full.contains(host), "{full}");
        let all = "\"pin\":\"cores:0,1,2,3,4,5,6,7,8,9,10,11,12,13,14\"";
        assert_eq!(full.matches(all).count(), 16, "{full}");
        assert_eq!(full.matches("\"pin\":\"auto\"").count(), 1, "{full}");
        let live_cores = "\"placement\":{\"ram_numa\":1,\"cores\":[10,11,12,13]}";
        assert_eq!(full.matches(live_cores).count(), 4, "{full}");
        println!("b17 worst-case catalog bytes: {n} of {CATALOG_BODY_CAP}");
        assert!(n + 2048 < CATALOG_BODY_CAP, "catalog headroom {n}");
        assert!(
            full.contains(&format!(
                "\"boot\":\"/perc/guests/disk/{}/start\"",
                disks[15].spare_off
            )),
            "{full}"
        );

        let live = guest_catalog_rest(RestMethod::Get, "/perc/guests", true);
        match live {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let text = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{text}");
                assert!(len > 0 && len < CATALOG_BODY_CAP, "{len} {text}");
                assert_eq!(text.matches("\"name\":\"disk\"").count(), 16, "{text}");
                assert!(text.contains("\"act\":\"ISO\""), "{text}");
            }
            other => panic!("{other:?}"),
        }

        let mut overview = [0u8; crate::mgmt::host_overview::OVERVIEW_BODY_CAP];
        let on = crate::mgmt::host_overview::overview_json(&mut overview);
        assert!(on > 0, "overview_json truncated");
        let overview_body = core::str::from_utf8(&overview[..on]).unwrap_or("");
        assert!(
            overview_body.starts_with("{\"ok\":true,\"guests\":{"),
            "{overview_body}"
        );
        assert!(overview_body.ends_with("}}"), "{overview_body}");
        assert_eq!(
            overview_body.matches("\"name\":\"disk\"").count(),
            16,
            "{overview_body}"
        );
        assert!(
            n + 2048 < crate::mgmt::host_overview::OVERVIEW_BODY_CAP,
            "overview cap {} catalog {n}",
            crate::mgmt::host_overview::OVERVIEW_BODY_CAP
        );
        crate::mgmt::guest_tools::reset_for_test();

        crate::mgmt::guest_snap::reset_for_test();
        for s in 0..4 {
            host_smp::clear_slot_units(s);
            crate::guest::slot::set_on(s, false);
        }
        guest_pin::reset_for_test();
        host_smp::reset_topo_for_test();
        crate::idrac::hw_topo::install_for_test(prev_topo);
        crate::mgmt::guest_agent::reset_for_test();
        crate::mgmt::cloud_init::reset_for_test();
        crate::mgmt::iso_library::clear_library_for_test();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(false);
        crate::mgmt::disk_store::reset_for_test();
        clear_perc_spa_choice_for_test();
    }

    #[test]
    fn b14_linux_create_optional_ram_cpu_and_rollback() {
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        crate::mgmt::iso_library::clear_library_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        crate::mgmt::cloud_init::reset_for_test();
        clear_perc_spa_choice_for_test();
        for s in 0..4 {
            crate::guest::slot::set_on(s, false);
            crate::guest::slot::with_slot(s, || {
                let _ = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
            });
        }
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();

        let bad_ram =
            guest_catalog_rest(RestMethod::Post, "/perc/guests/1/linux/12288/2047/1", true);
        match bad_ram {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 400);
                assert!(std::str::from_utf8(&body[..len]).unwrap().contains("ram"));
            }
            other => panic!("{other:?}"),
        }
        let bad_cpu =
            guest_catalog_rest(RestMethod::Post, "/perc/guests/1/linux/12288/4096/9", true);
        match bad_cpu {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                assert_eq!(status, 409);
                assert!(std::str::from_utf8(&body[..len])
                    .unwrap()
                    .contains("host cores"));
            }
            other => panic!("{other:?}"),
        }

        let created =
            guest_catalog_rest(RestMethod::Post, "/perc/guests/1/linux/12288/4096/2", true);
        match created {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{t}");
            }
            other => panic!("{other:?}"),
        }
        let mut disks = [(0u64, 0u64); 4];
        assert_eq!(crate::mgmt::disk_store::copy_disks(&mut disks), 1);
        let off = disks[0].0;
        assert!(!crate::mgmt::guest_cpu::is_windows(off));
        assert_eq!(crate::mgmt::guest_cpu::ram_mib(off), 4096);
        assert_eq!(crate::mgmt::guest_cpu::count(off), 2);

        let listed = guest_catalog_rest(RestMethod::Get, "/perc/guests", true);
        match listed {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{t}");
                assert!(t.contains("\"image_type\":\"linux_iso\""), "{t}");
                assert!(t.contains("\"ram_mib\":4096"), "{t}");
            }
            other => panic!("{other:?}"),
        }

        let refused =
            guest_catalog_rest(RestMethod::Post, "/perc/guests/1/linux/12288/4096/2", true);
        match refused {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 409, "{t}");
                assert!(t.contains("chosen"), "{t}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(crate::mgmt::disk_store::copy_disks(&mut disks), 1);
        assert_eq!(disks[0].0, off);
        assert_eq!(crate::mgmt::guest_cpu::ram_mib(off), 4096);
        assert_eq!(crate::mgmt::guest_cpu::count(off), 2);

        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        clear_perc_spa_choice_for_test();
        for s in 0..4 {
            crate::guest::slot::set_on(s, false);
            crate::guest::slot::with_slot(s, || {
                let _ = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
            });
        }
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let plain = guest_catalog_rest(RestMethod::Post, "/perc/guests/1/linux/12288", true);
        match plain {
            GuestCatalogHttp::Ready {
                status, body, len, ..
            } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{t}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(crate::mgmt::disk_store::copy_disks(&mut disks), 1);
        let plain_off = disks[0].0;
        assert!(!crate::mgmt::guest_cpu::is_windows(plain_off));
        assert_eq!(crate::mgmt::guest_cpu::ram_mib(plain_off), 2048);
        assert_eq!(crate::mgmt::guest_cpu::count(plain_off), 1);

        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        clear_perc_spa_choice_for_test();
        crate::mgmt::iso_library::clear_library_for_test();
    }

    #[test]
    fn b14_plain_linux_tail_rolls_back_when_store_tail_refuses() {
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        crate::mgmt::iso_library::clear_library_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        crate::mgmt::cloud_init::reset_for_test();
        clear_perc_spa_choice_for_test();
        for s in 0..4 {
            crate::guest::slot::set_on(s, false);
            crate::guest::slot::with_slot(s, || {
                let _ = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
            });
        }
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();

        let first = guest_catalog_rest(RestMethod::Post, "/perc/guests/1/linux/12288", true);
        match first {
            GuestCatalogHttp::Ready { status, body, len, .. } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{t}");
            }
            other => panic!("{other:?}"),
        }
        let mut disks = [(0u64, 0u64); 4];
        assert_eq!(crate::mgmt::disk_store::copy_disks(&mut disks), 1);
        let off = disks[0].0;

        let refused = guest_catalog_rest(RestMethod::Post, "/perc/guests/1/linux/12288", true);
        match refused {
            GuestCatalogHttp::Ready { status, body, len, .. } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 409, "{t}");
                assert!(t.contains("chosen"), "{t}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(crate::mgmt::disk_store::copy_disks(&mut disks), 1);
        assert_eq!(disks[0].0, off);

        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        clear_perc_spa_choice_for_test();
        crate::mgmt::iso_library::clear_library_for_test();
    }

    #[test]
    fn b14_window_linux_profile_applies_and_restores_on_refuse() {
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        crate::mgmt::iso_library::clear_library_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        crate::mgmt::cloud_init::reset_for_test();
        clear_perc_spa_choice_for_test();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(true);
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        for s in 0..4 {
            crate::guest::slot::set_on(s, false);
            crate::guest::slot::with_slot(s, || {
                let _ = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
            });
        }

        crate::mgmt::guest_cpu::save_profile(0, 1, false, 3072).unwrap();
        crate::guest::slot::with_slot(0, || {
            let _ = crate::mgmt::perc_boot_choice::apply_spa_choice(true, CHOICE_BOOT);
        });
        crate::guest::slot::set_on(0, true);
        let refused = guest_catalog_rest(
            RestMethod::Post,
            "/perc/guests/1/linux/8192/4096/2",
            true,
        );
        match refused {
            GuestCatalogHttp::Ready { status, body, len, audit_choice, .. } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{t}");
                assert!(t.contains("running"), "{t}");
                assert!(audit_choice.is_none());
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            crate::mgmt::guest_cpu::saved_profile(0),
            Some((1, false, 3072))
        );

        crate::guest::slot::set_on(0, false);
        clear_perc_spa_choice_for_test();
        crate::guest::slot::with_slot(0, || {
            let _ = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
        });
        let accepted = guest_catalog_rest(
            RestMethod::Post,
            "/perc/guests/1/linux/8192/4096/2",
            true,
        );
        match accepted {
            GuestCatalogHttp::Ready { status, body, len, audit_choice, .. } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{t}");
                assert!(audit_choice.is_some(), "{t}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(crate::mgmt::guest_cpu::ram_mib(0), 4096);
        assert_eq!(crate::mgmt::guest_cpu::count(0), 2);
        assert!(!crate::mgmt::guest_cpu::is_windows(0));

        crate::guest::slot::set_on(0, false);
        clear_perc_spa_choice_for_test();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(false);
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        crate::mgmt::iso_library::clear_library_for_test();
    }

    fn b14_reset_linux_lab() {
        crate::mgmt::iso_library::clear_library_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        crate::mgmt::cloud_init::reset_for_test();
        clear_perc_spa_choice_for_test();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(false);
        for s in 0..4 {
            crate::guest::slot::set_on(s, false);
            crate::guest::slot::with_slot(s, || {
                let _ = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
            });
        }
    }

    #[test]
    fn b14_linux_window_reinstall_rearms_profile_after_windows() {
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        b14_reset_linux_lab();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(true);
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        crate::mgmt::guest_cpu::save_profile(0, 2, true, 4096).unwrap();
        crate::guest::slot::with_slot(0, || {
            crate::mgmt::guest_cpu::on_accepted_start(0);
            assert!(crate::mgmt::guest_cpu::armed_windows());
            assert_eq!(crate::mgmt::guest_cpu::armed_ram_mib(), 4096);
        });

        let created = guest_catalog_rest(
            RestMethod::Post,
            "/perc/guests/1/linux/8192/3072/2",
            true,
        );
        match created {
            GuestCatalogHttp::Ready { status, body, len, audit_choice, .. } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{t}");
                assert!(audit_choice.is_some(), "{t}");
            }
            other => panic!("{other:?}"),
        }
        crate::guest::slot::with_slot(0, || {
            assert_eq!(crate::mgmt::guest_cpu::armed(), 2);
            assert_eq!(crate::mgmt::guest_cpu::armed_ram_mib(), 3072);
            assert!(!crate::mgmt::guest_cpu::armed_windows());
        });
        b14_reset_linux_lab();
    }

    #[test]
    fn b14_default_window_create_clears_stale_profile() {
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        b14_reset_linux_lab();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(true);
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        crate::mgmt::guest_cpu::save_profile(0, 2, false, 4096).unwrap();

        crate::guest::slot::with_slot(0, || {
            let _ = crate::mgmt::perc_boot_choice::apply_spa_choice(true, CHOICE_BOOT);
        });
        crate::guest::slot::set_on(0, true);
        let refused = guest_catalog_rest(RestMethod::Post, "/perc/guests/1/linux/8192", true);
        match refused {
            GuestCatalogHttp::Ready { status, body, len, audit_choice, .. } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{t}");
                assert!(t.contains("running"), "{t}");
                assert!(audit_choice.is_none());
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            crate::mgmt::guest_cpu::saved_profile(0),
            Some((2, false, 4096))
        );

        crate::guest::slot::set_on(0, false);
        clear_perc_spa_choice_for_test();
        crate::guest::slot::with_slot(0, || {
            let _ = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
        });
        let accepted = guest_catalog_rest(RestMethod::Post, "/perc/guests/1/linux/8192", true);
        match accepted {
            GuestCatalogHttp::Ready { status, body, len, audit_choice, .. } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 200, "{t}");
                assert!(audit_choice.is_some(), "{t}");
            }
            other => panic!("{other:?}"),
        }
        assert!(crate::mgmt::guest_cpu::saved_profile(0).is_none());
        assert_eq!(crate::mgmt::guest_cpu::ram_mib(0), 2048);
        assert_eq!(crate::mgmt::guest_cpu::count(0), 1);
        b14_reset_linux_lab();
    }

    #[test]
    fn b14_nondefault_linux_create_needs_attached_disk() {
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        b14_reset_linux_lab();
        let refused = guest_catalog_rest(
            RestMethod::Post,
            "/perc/guests/1/linux/12288/4096/2",
            true,
        );
        match refused {
            GuestCatalogHttp::Ready { status, body, len, .. } => {
                let t = std::str::from_utf8(&body[..len]).unwrap();
                assert_eq!(status, 409, "{t}");
                assert!(t.contains("nodisk"), "{t}");
            }
            other => panic!("{other:?}"),
        }
        b14_reset_linux_lab();
    }

    #[test]
    fn b18_list_fits_sixteen_quotas_and_four_running_guests() {
        use crate::mgmt::guest_quota::{self, GuestQuota};
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        crate::mgmt::guest_agent::reset_for_test();
        crate::mgmt::cloud_init::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        guest_quota::reset_for_test();
        clear_perc_spa_choice_for_test();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(true);
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        fill_library_for_seed_create();
        let host = "abcdefghijklmnopqrstuvwxyz0123456789._-abcdefghijklmnopqrstuvwx";
        let mut disks = [FoundDisk { spare_off: 0, disk_bytes: 0 }; GUEST_DISK_MAX];
        for (i, d) in disks.iter_mut().enumerate() {
            let carved = crate::mgmt::disk_store::carve(64).unwrap();
            *d = FoundDisk { spare_off: carved.spare_off, disk_bytes: carved.disk_bytes };
            if i < crate::mgmt::guest_cpu::MAX_ROWS {
                crate::mgmt::guest_cpu::save_profile(d.spare_off, 2, true, 16384).unwrap();
            }
        }
        for d in &disks[..guest_quota::MAX_ROWS] {
            guest_quota::put(GuestQuota {
                spare_off: d.spare_off,
                cpu_pct: 100,
                disk_iops: 100_000,
                disk_mbps: 2000,
                net_mbps: 10000,
                ram_cap_mib: 16384,
            })
            .unwrap();
        }
        let mut views = [crate::mgmt::guest_slots::SlotView::EMPTY; 4];
        for s in 0..4 {
            views[s] = crate::mgmt::guest_slots::SlotView {
                choice: PercSpaChoice::TailBoot { disk_bytes: disks[s].disk_bytes },
                stopped: false,
                tail_off: Some(disks[s].spare_off),
                cd: false,
            };
            crate::guest::slot::set_on(s, true);
            crate::guest::slot::with_slot(s, || {
                crate::mgmt::guest_agent::feed_line(&format!("GA1 HELLO linux 1 host={host}"));
                crate::mgmt::guest_agent::feed_line(
                    "GA1 IP 255.255.255.254,255.255.255.253,255.255.255.252,255.255.255.251",
                );
            });
        }
        // Combined B16 + B17 + B18 + Tools worst case: every saved row pins
        // all 15 placeable cores, each running guest reports placement, every
        // tail carries a full quota object, eight rows carry snaps, every
        // tail has Tools armed, and 16 tails carry a max-length display name.
        use crate::arch::host_smp;
        use crate::guest::slot;
        use crate::mgmt::guest_pin::{self, guest_pin_test as fx, PinMode};
        let prev_topo = crate::idrac::hw_topo::with_topo(|t| *t);
        crate::idrac::hw_topo::install_for_test(fx::two_node_srat());
        host_smp::set_two_node_topo_for_test(16, true);
        guest_pin::reset_for_test();
        guest_pin::put(0, PinMode::Cores(0x7fff)).unwrap();
        for d in &disks[..guest_pin::MAX_ROWS - 1] {
            guest_pin::put(d.spare_off, PinMode::Cores(0x7fff)).unwrap();
        }
        for s in 0..4 {
            let off = disks[s].spare_off;
            guest_pin::on_accepted_start(s, off, fx::NODE1_HPA);
            for v in 0..4 {
                slot::set_vcpu_up(s, v, true);
                host_smp::assign_unit(slot::unit(s, v), 10 + v);
            }
        }
        crate::mgmt::guest_snap::reset_for_test();
        for i in 0..crate::mgmt::guest_snap::MAX_SNAPS {
            let mut snap = crate::mgmt::guest_snap::SnapRow::EMPTY;
            snap.guest_off = disks[i].spare_off;
            snap.snap_off = (1 << 40) + (i as u64) * (1 << 20);
            snap.disk_mib = 64;
            snap.vcpus = 1;
            snap.name_len = 1;
            snap.name[0] = b's';
            crate::mgmt::guest_snap::insert_for_test(snap);
        }
        crate::mgmt::guest_name::reset_for_test();
        crate::mgmt::guest_tools::reset_for_test();
        for d in &disks[..crate::mgmt::guest_name::MAX_ROWS] {
            crate::mgmt::guest_name::put(d.spare_off, b"xxxxxxxxxxxxxxxxxxxxxx").unwrap();
            assert!(crate::mgmt::guest_tools::arm(d.spare_off));
            crate::mgmt::thin_store::mark_thin_for_catalog_test(d.spare_off, d.disk_bytes, 0);
        }
        let mut buf = [0u8; CATALOG_BODY_CAP];
        let n = write_list_json(
            &mut buf,
            catalog_numbers(IRON_LD1_BYTES, SLICE1_WINDOW_BYTES, true),
            false,
            &views,
            true,
            &disks,
        );
        let full = core::str::from_utf8(&buf[..n]).unwrap_or("");
        let row = "\"quota\":{\"cpu_pct\":100,\"disk_iops\":100000,\"disk_mbps\":2000,\"net_mbps\":10000,\"ram_cap_mib\":16384}";
        assert_eq!(full.matches(row).count(), 16, "{full}");
        assert_eq!(full.matches("\"quota\"").count(), 16, "the unlimited window row has none");
        assert_eq!(full.matches("\"agent\":{").count(), 4, "{full}");
        let all = "\"pin\":\"cores:0,1,2,3,4,5,6,7,8,9,10,11,12,13,14\"";
        assert_eq!(full.matches(all).count(), 16, "{full}");
        let live_cores = "\"placement\":{\"ram_numa\":1,\"cores\":[10,11,12,13]}";
        assert_eq!(full.matches(live_cores).count(), 4, "{full}");
        assert_eq!(full.matches(",\"snaps\":1").count(), 8, "{full}");
        assert_eq!(full.matches("\"display_name\":\"xxxxxxxxxxxxxxxxxxxxxx\"").count(), 16, "{full}");
        assert_eq!(full.matches(",\"tools\":true").count(), 16, "{full}");
        assert_eq!(full.matches(",\"slot\":").count(), 4, "{full}");
        assert_eq!(full.matches("\"thin\":true").count(), 16, "{full}");
        assert_eq!(full.matches("\"allocated_bytes\":").count(), 16, "{full}");
        println!("b16+b17+b18+tools worst-case catalog bytes: {n} of {CATALOG_BODY_CAP}");
        assert!(n + 2048 < CATALOG_BODY_CAP, "catalog headroom {n}");
        let mut overview = [0u8; crate::mgmt::host_overview::OVERVIEW_BODY_CAP];
        let on = crate::mgmt::host_overview::overview_json(&mut overview);
        assert!(on > 0, "overview_json truncated");
        println!(
            "b16+b17+b18+tools worst-case overview bytes: {on} of {}",
            crate::mgmt::host_overview::OVERVIEW_BODY_CAP
        );
        assert!(
            n + 2048 < crate::mgmt::host_overview::OVERVIEW_BODY_CAP,
            "overview cap {} catalog {n}",
            crate::mgmt::host_overview::OVERVIEW_BODY_CAP
        );
        for s in 0..4 {
            host_smp::clear_slot_units(s);
            crate::guest::slot::set_on(s, false);
        }
        crate::mgmt::guest_snap::reset_for_test();
        guest_pin::reset_for_test();
        crate::mgmt::guest_name::reset_for_test();
        crate::mgmt::guest_tools::reset_for_test();
        crate::mgmt::thin_store::reset_for_test();
        host_smp::reset_topo_for_test();
        crate::idrac::hw_topo::install_for_test(prev_topo);
        guest_quota::reset_for_test();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        crate::mgmt::guest_agent::reset_for_test();
        crate::mgmt::iso_library::clear_library_for_test();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(false);
        crate::mgmt::disk_store::reset_for_test();
        clear_perc_spa_choice_for_test();
    }

    #[test]
    fn tools_mount_and_unmount_refuse_while_snapshotting() {
        crate::mgmt::guest_tools::reset_for_test();
        crate::mgmt::guest_snap::reset_for_test();
        crate::mgmt::disk_clone::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(true);
        crate::mgmt::disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let off = crate::mgmt::disk_store::carve(10240).unwrap().spare_off;
        assert!(crate::mgmt::guest_tools::arm(off));
        crate::mgmt::guest_snap::start_create(off, "x", false).unwrap();
        assert!(crate::mgmt::guest_snap::is_busy(off));
        for verb in ["mount", "unmount"] {
            match guest_catalog_rest(
                RestMethod::Post,
                &format!("/perc/guests/disk/{off}/tools/{verb}"),
                true,
            ) {
                GuestCatalogHttp::Ready { status, body, len, .. } => {
                    let text = core::str::from_utf8(&body[..len]).unwrap();
                    assert_eq!(status, 409, "{text}");
                    assert!(text.contains("snapshotting"), "{text}");
                }
                other => panic!("{verb}: {other:?}"),
            }
        }
        crate::mgmt::guest_snap::reset_for_test();
        crate::mgmt::guest_tools::reset_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(false);
    }
}
