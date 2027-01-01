//! SPA choice for a latched spare image (outside Proven Core).
//!
//! When the 8 GiB Alpine image on RAYNU-SPARE is already present, the
//! firmware does not launch the guest until the operator picks one path
//! in the SPA: boot that Alpine as it is, clean-reinstall Alpine onto
//! that window, or place a larger disk in the free tail. An unattended
//! boot does not run `setup-disk`. UBUNTU0 is not a target. `vdc` stays
//! hidden. A tail disk does not write the installed window.
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002). The HTTPS listener is armed before
//! this wait; the PERC walk itself is earlier and cannot see the browser.

use crate::guest::slot::PerGuest;
use crate::per_guest;
use core::sync::atomic::{AtomicU8, Ordering};

use super::api::RestMethod;

/// `GET` — current choice. Waiting is true only while the image latch is set
/// and no button has been posted.
pub const PERC_BOOT_STATUS_PATH: &str = "/perc/boot";
/// `POST` — steady-state boot of the installed Alpine. Does not arm a wipe.
pub const PERC_BOOT_INSTALLED_PATH: &str = "/perc/boot/installed";
/// `POST` — clean reinstall of Alpine onto the 8 GiB spare window.
pub const PERC_BOOT_REINSTALL_PATH: &str = "/perc/boot/reinstall";

/// No SPA post yet.
pub const CHOICE_PENDING: u8 = 0;
/// Boot the installed image. `AuditEvent::PercSpaChoice.choice`.
pub const CHOICE_BOOT: u8 = 1;
/// Clean reinstall. `AuditEvent::PercSpaChoice.choice`.
pub const CHOICE_REINSTALL: u8 = 2;
/// New disk in the free tail. `AuditEvent::PercSpaChoice.choice`.
pub const CHOICE_TAIL: u8 = 3;
/// Boot the disk already placed in the free tail. `setup-disk` stays withheld.
pub const CHOICE_TAIL_BOOT: u8 = 4;

/// COM2 while the firmware waits. Not an iron marker.
pub const PERC_SPA_WAIT_NOTE: &str =
    "boot: perc image present — waiting for SPA Guests (start the installed guest, linux_iso in the free tail, or linux_iso inside the 8 GiB window; not ISO-INSTALL-OK)";
/// COM2 after Guests Start.
pub const PERC_SPA_BOOT_NOTE: &str =
    "boot: perc SPA choice boot installed (steady state; setup-disk withheld; not ISO-INSTALL-OK)";
/// COM2 after Guests Create with linux_iso inside the window.
pub const PERC_SPA_REINSTALL_NOTE: &str =
    "boot: perc SPA choice clean reinstall (ISO on the 8 GiB spare window; UBUNTU0 untouched; not ISO-INSTALL-OK)";
/// COM2 after Guests Create with a disk in the free tail.
pub const PERC_SPA_TAIL_NOTE: &str =
    "boot: perc SPA choice tail disk (free tail after the 8 GiB window; that window is not vda; UBUNTU0 untouched; not ISO-INSTALL-OK)";
/// COM2 after Start on the free-tail guest.
pub const PERC_SPA_TAIL_BOOT_NOTE: &str =
    "boot: perc SPA choice tail boot (free tail is vda; setup-disk withheld; 8 GiB window stays; not ISO-INSTALL-OK)";

/// JUSTIFICATION: one BSP latch. The coexist HTTP handler stores it; the
/// boot wait and the RayNu-F stager load it. Not the Proven Core allocator.
static CHOICE: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(CHOICE_PENDING));
/// Guest-visible size of a tail disk. Zero unless a tail choice won the race.
static TAIL_BYTES: PerGuest<core::sync::atomic::AtomicU64> = per_guest!(core::sync::atomic::AtomicU64::new(0));
/// Spare byte offset of that disk. Zero unless it is the free tail.
static TAIL_OFF: PerGuest<core::sync::atomic::AtomicU64> = per_guest!(core::sync::atomic::AtomicU64::new(0));
/// SPA Stop. The RayNu-F exit loop takes it and leaves the guest.
static GUEST_STOP: PerGuest<core::sync::atomic::AtomicBool> = per_guest!(core::sync::atomic::AtomicBool::new(false));
/// Stop already landed. Start stays refused until the next hypervisor boot.
static GUEST_STOPPED: PerGuest<core::sync::atomic::AtomicBool> = per_guest!(core::sync::atomic::AtomicBool::new(false));

/// What the operator has posted, if anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PercSpaChoice {
    Pending,
    BootInstalled,
    CleanReinstall,
    /// `disk_bytes` is the guest disk. It starts at the free tail.
    /// This choice stages the installer.
    Tail {
        disk_bytes: u64,
    },
    /// Same geometry as [`PercSpaChoice::Tail`]. The installed ESP boots.
    TailBoot {
        disk_bytes: u64,
    },
}

/// Result of one authenticated POST.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PercChoiceApply {
    Accepted,
    /// The spare image latch is clear. Do not invent a wipe target.
    NoImage,
    /// A choice was already posted this boot.
    AlreadyChosen,
}

/// REST outcome for the three `/perc/boot` paths. `NotMine` means another route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PercChoiceHttp {
    NotMine,
    Unauthorized,
    BadMethod,
    Status(&'static [u8]),
    Accepted(&'static [u8], u8),
    NoImage,
    AlreadyChosen,
}

/// Current latch. Host tests start at [`PercSpaChoice::Pending`].
pub fn perc_spa_choice() -> PercSpaChoice {
    match CHOICE.load(Ordering::Acquire) {
        CHOICE_BOOT => PercSpaChoice::BootInstalled,
        CHOICE_REINSTALL => PercSpaChoice::CleanReinstall,
        CHOICE_TAIL => tail_choice(false),
        CHOICE_TAIL_BOOT => tail_choice(true),
        _ => PercSpaChoice::Pending,
    }
}

fn tail_choice(boot: bool) -> PercSpaChoice {
    let disk_bytes = TAIL_BYTES.load(Ordering::Acquire);
    let spare_off = TAIL_OFF.load(Ordering::Acquire);
    if disk_bytes > crate::mgmt::megaraid::PERC_IMAGE_BYTES
        && spare_off >= crate::mgmt::megaraid::PERC_IMAGE_BYTES
    {
        if boot {
            PercSpaChoice::TailBoot { disk_bytes }
        } else {
            PercSpaChoice::Tail { disk_bytes }
        }
    } else {
        PercSpaChoice::Pending
    }
}

/// `(spare_off, disk_bytes)` when a tail disk is the guest disk.
///
/// `None` for boot-installed and for a window reinstall. The offset is
/// never inside the 8 GiB window. True for an install and for a later Start.
pub fn armed_tail() -> Option<(u64, u64)> {
    match perc_spa_choice() {
        PercSpaChoice::Tail { disk_bytes } | PercSpaChoice::TailBoot { disk_bytes } => {
            Some((TAIL_OFF.load(Ordering::Acquire), disk_bytes))
        }
        _ => None,
    }
}

/// After the first Windows reset, boot the installed tail and keep the CD.
pub fn promote_tail_install_to_boot() -> bool {
    if CHOICE.load(Ordering::Acquire) != CHOICE_TAIL {
        return false;
    }
    CHOICE.store(CHOICE_TAIL_BOOT, Ordering::Release);
    true
}

/// ISO staging for a window reinstall or a new tail disk. Boot-as-is and
/// Start of an existing tail disk are false.
pub fn installer_iso_forced() -> bool {
    matches!(
        perc_spa_choice(),
        PercSpaChoice::CleanReinstall | PercSpaChoice::Tail { .. }
    )
}

/// `setup-disk` may erase the tail view only while that disk is being installed.
pub fn tail_install_chosen() -> bool {
    matches!(perc_spa_choice(), PercSpaChoice::Tail { .. })
}

/// Guests chose a `linux_iso` install (window reinstall or a new tail disk).
/// Start of an already installed disk is not this. Slice 3 does not type
/// `setup-disk` for these choices.
pub fn guests_linux_iso_chosen() -> bool {
    matches!(
        perc_spa_choice(),
        PercSpaChoice::CleanReinstall | PercSpaChoice::Tail { .. }
    )
}

/// True only after the reinstall POST.
pub fn clean_reinstall_chosen() -> bool {
    matches!(perc_spa_choice(), PercSpaChoice::CleanReinstall)
}

/// The firmware waits only when the spare image is the install disk and
/// the operator has not picked a path. Host and QEMU never latch the image.
pub fn perc_spa_wait_required(image_latched: bool, choice: PercSpaChoice) -> bool {
    image_latched && matches!(choice, PercSpaChoice::Pending)
}

/// Steady-state disk boot. A clean reinstall never prefers the installed ESP.
pub fn prefer_installed_disk(would_boot_disk: bool, clean_reinstall: bool) -> bool {
    would_boot_disk && !clean_reinstall
}

/// Stage the product ISO. A clean reinstall stages it even when `EFI PART`
/// was seen. Otherwise the existing fail-safe stands.
pub fn stage_installer_iso(
    disk_entry_missing: bool,
    sticky: bool,
    pin: bool,
    iso_forbidden: bool,
    clean_reinstall: bool,
) -> bool {
    if clean_reinstall {
        return true;
    }
    disk_entry_missing && !sticky && !pin && !iso_forbidden
}

/// Which staged image becomes the guest entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StagedPick {
    Disk,
    Iso,
    Fallback,
}

/// Clean reinstall uses the ISO even if a disk entry was also staged.
/// Steady state prefers the disk.
pub fn pick_staged_entry(disk_some: bool, iso_some: bool, clean_reinstall: bool) -> StagedPick {
    if clean_reinstall {
        return if iso_some {
            StagedPick::Iso
        } else {
            StagedPick::Fallback
        };
    }
    if disk_some {
        StagedPick::Disk
    } else if iso_some {
        StagedPick::Iso
    } else {
        StagedPick::Fallback
    }
}

/// `setup-disk` may erase the latched 8 GiB window only for an explicit
/// reinstall. A reinstall flag without the image latch does not widen the
/// wipe onto USB or UBUNTU0. Boot-as-is keeps the existing `EFI PART` refusal.
pub fn spare_reinstall_wipe_allowed(image_latched: bool, clean_reinstall: bool) -> bool {
    image_latched && clean_reinstall
}

/// Store one choice. A second post does not replace the first.
/// Does not call `request_from_spa` — the HTTP layer does that on accept
/// so a host test of this function cannot arm an installer wipe.
pub fn apply_spa_choice(image_latched: bool, choice: u8) -> PercChoiceApply {
    if choice != CHOICE_BOOT && choice != CHOICE_REINSTALL {
        return PercChoiceApply::AlreadyChosen;
    }
    if !image_latched {
        return PercChoiceApply::NoImage;
    }
    match CHOICE.compare_exchange(CHOICE_PENDING, choice, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => PercChoiceApply::Accepted,
        Err(_) => PercChoiceApply::AlreadyChosen,
    }
}

/// Store a free-tail disk. A second post does not replace the first.
///
/// `spare_off ==` the 8 GiB window is the first tail. A larger `spare_off`
/// is the next disk, after tails already on the spare. The window itself
/// is never this disk.
fn arm_tail_choice(choice: u8, spare_off: u64, disk_bytes: u64) -> PercChoiceApply {
    match CHOICE.compare_exchange(CHOICE_PENDING, choice, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => {
            TAIL_OFF.store(spare_off, Ordering::Release);
            TAIL_BYTES.store(disk_bytes, Ordering::Release);
            PercChoiceApply::Accepted
        }
        Err(_) => PercChoiceApply::AlreadyChosen,
    }
}

pub fn apply_tail_choice(
    image_latched: bool,
    spare_bytes: u64,
    spare_off: u64,
    disk_bytes: u64,
) -> PercChoiceApply {
    if crate::mgmt::disk_store::fits_attached(spare_off, disk_bytes) {
        return arm_tail_choice(CHOICE_TAIL, spare_off, disk_bytes);
    }
    if !image_latched {
        return PercChoiceApply::NoImage;
    }
    let window = crate::mgmt::megaraid::PERC_IMAGE_BYTES;
    let placed = if spare_off == window {
        crate::mgmt::megaraid::place_in_free_tail(spare_bytes, window, true, disk_bytes)
    } else {
        crate::mgmt::iso_library::place_guest_after_occupied(
            spare_bytes,
            window,
            true,
            spare_off,
            crate::mgmt::iso_library::high_end_held_bytes(),
            disk_bytes,
        )
    };
    let Some(place) = placed else {
        return PercChoiceApply::NoImage;
    };
    if place.spare_off != spare_off || place.disk_bytes != disk_bytes {
        return PercChoiceApply::NoImage;
    };
    match CHOICE.compare_exchange(
        CHOICE_PENDING,
        CHOICE_TAIL,
        Ordering::AcqRel,
        Ordering::Acquire,
    ) {
        Ok(_) => {
            TAIL_OFF.store(place.spare_off, Ordering::Release);
            TAIL_BYTES.store(place.disk_bytes, Ordering::Release);
            PercChoiceApply::Accepted
        }
        Err(_) => PercChoiceApply::AlreadyChosen,
    }
}

/// Start one installed tail. `spare_off` is that disk's first byte.
///
/// The first tail sits on the 8 GiB boundary. A later disk, such as the
/// Ubuntu install after `ee851fd5`, passes its own offset. Does not stage
/// the ISO and does not allow `setup-disk`.
pub fn apply_tail_boot_at(
    image_latched: bool,
    spare_bytes: u64,
    spare_off: u64,
    disk_bytes: u64,
) -> PercChoiceApply {
    if guest_stopped() {
        return PercChoiceApply::AlreadyChosen;
    }
    if crate::mgmt::disk_store::fits_attached(spare_off, disk_bytes) {
        return arm_tail_choice(CHOICE_TAIL_BOOT, spare_off, disk_bytes);
    }
    if !image_latched {
        return PercChoiceApply::NoImage;
    }
    let window = crate::mgmt::megaraid::PERC_IMAGE_BYTES;
    if spare_off == window {
        return apply_tail_boot_choice(image_latched, spare_bytes, disk_bytes);
    }
    if spare_off < window || spare_off % 512 != 0 || disk_bytes % 512 != 0 {
        return PercChoiceApply::NoImage;
    }
    let Some(place) = crate::mgmt::iso_library::place_guest_after_occupied(
        spare_bytes,
        window,
        true,
        spare_off,
        crate::mgmt::iso_library::high_end_held_bytes(),
        disk_bytes,
    ) else {
        return PercChoiceApply::NoImage;
    };
    if place.spare_off != spare_off || place.disk_bytes != disk_bytes {
        return PercChoiceApply::NoImage;
    }
    match CHOICE.compare_exchange(
        CHOICE_PENDING,
        CHOICE_TAIL_BOOT,
        Ordering::AcqRel,
        Ordering::Acquire,
    ) {
        Ok(_) => {
            TAIL_OFF.store(place.spare_off, Ordering::Release);
            TAIL_BYTES.store(place.disk_bytes, Ordering::Release);
            PercChoiceApply::Accepted
        }
        Err(_) => PercChoiceApply::AlreadyChosen,
    }
}

/// Start the disk already in the free tail. Same placement rules as an install.
/// Does not stage the ISO and does not allow `setup-disk`.
pub fn apply_tail_boot_choice(
    image_latched: bool,
    spare_bytes: u64,
    disk_bytes: u64,
) -> PercChoiceApply {
    if guest_stopped() {
        return PercChoiceApply::AlreadyChosen;
    }
    let Some(place) = crate::mgmt::megaraid::place_in_free_tail(
        spare_bytes,
        crate::mgmt::megaraid::PERC_IMAGE_BYTES,
        image_latched,
        disk_bytes,
    ) else {
        return PercChoiceApply::NoImage;
    };
    match CHOICE.compare_exchange(
        CHOICE_PENDING,
        CHOICE_TAIL_BOOT,
        Ordering::AcqRel,
        Ordering::Acquire,
    ) {
        Ok(_) => {
            TAIL_OFF.store(place.spare_off, Ordering::Release);
            TAIL_BYTES.store(place.disk_bytes, Ordering::Release);
            PercChoiceApply::Accepted
        }
        Err(_) => PercChoiceApply::AlreadyChosen,
    }
}

/// Arm Stop for the running guest. Pending and a second Stop are idle.
pub fn request_guest_stop() -> bool {
    if guest_stopped() || matches!(perc_spa_choice(), PercSpaChoice::Pending) {
        return false;
    }
    GUEST_STOP.store(true, Ordering::Release);
    true
}

/// RayNu-F exit loop. One-shot. Also latches [`guest_stopped`].
pub fn take_guest_stop() -> bool {
    if !GUEST_STOP.swap(false, Ordering::AcqRel) {
        return false;
    }
    GUEST_STOPPED.store(true, Ordering::Release);
    true
}

/// Stop is posted for this slot and its exit path has not taken it yet.
/// The guest scheduler runs a halted guest so the Stop lands.
pub fn stop_pending() -> bool {
    GUEST_STOP.load(Ordering::Acquire)
}

/// The guest left the VMCS on its own (ACPI power-off, a failed launch).
/// Same latch as a landed Stop, so the row reads stopped and Start boots
/// it again.
pub fn note_guest_off() {
    GUEST_STOP.store(false, Ordering::Release);
    GUEST_STOPPED.store(true, Ordering::Release);
}

/// True after Stop has landed.
pub fn guest_stopped() -> bool {
    GUEST_STOPPED.load(Ordering::Acquire)
}

/// Stop left the guest off and the SPA up. The next Start may boot again.
///
/// Clears the one-boot latch and the choice. Returns false when Stop has
/// not landed, so a running guest is not replaced by a second Start.
pub fn rearm_guest_after_stop() -> bool {
    if !guest_stopped() {
        return false;
    }
    GUEST_STOP.store(false, Ordering::Release);
    GUEST_STOPPED.store(false, Ordering::Release);
    CHOICE.store(CHOICE_PENDING, Ordering::Release);
    true
}

static PERC_RELAUNCH: PerGuest<core::sync::atomic::AtomicBool> = per_guest!(core::sync::atomic::AtomicBool::new(false));

/// Which guest, if any, is in the RayNu-F VMCS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmcsGuest {
    None,
    Window,
    Tail(u64),
}

/// The guest currently on the CPU. Pending and a landed Stop are [`VmcsGuest::None`].
pub fn vmcs_guest() -> VmcsGuest {
    if guest_stopped() {
        return VmcsGuest::None;
    }
    match perc_spa_choice() {
        PercSpaChoice::Pending => VmcsGuest::None,
        PercSpaChoice::BootInstalled | PercSpaChoice::CleanReinstall => VmcsGuest::Window,
        PercSpaChoice::Tail { .. } | PercSpaChoice::TailBoot { .. } => match armed_tail() {
            Some((off, _)) => VmcsGuest::Tail(off),
            None => VmcsGuest::None,
        },
    }
}

/// The coexist idle should boot the guest that Start just chose.
pub fn note_perc_relaunch() {
    PERC_RELAUNCH.store(true, Ordering::Release);
}

/// One-shot. The idle loop or the guest scheduler consumes this and
/// launches RayNu-F in this slot.
pub fn take_perc_relaunch() -> bool {
    PERC_RELAUNCH.swap(false, Ordering::AcqRel)
}

/// A Start is waiting for this slot. Does not consume it.
pub fn relaunch_pending() -> bool {
    PERC_RELAUNCH.load(Ordering::Acquire)
}

fn status_body() -> &'static [u8] {
    match (
        crate::mgmt::megaraid::perc_image_boot_latched(),
        perc_spa_choice(),
    ) {
        (true, PercSpaChoice::Pending) => b"{\"choice\":\"pending\",\"waiting\":true}",
        (_, PercSpaChoice::BootInstalled) => b"{\"choice\":\"boot\",\"waiting\":false}",
        (_, PercSpaChoice::CleanReinstall) => b"{\"choice\":\"reinstall\",\"waiting\":false}",
        (_, PercSpaChoice::Tail { .. }) => b"{\"choice\":\"tail\",\"waiting\":false}",
        (_, PercSpaChoice::TailBoot { .. }) => b"{\"choice\":\"tailboot\",\"waiting\":false}",
        (false, PercSpaChoice::Pending) => b"{\"choice\":\"pending\",\"waiting\":false}",
    }
}

fn accept_body(choice: u8) -> &'static [u8] {
    if choice == CHOICE_REINSTALL {
        b"{\"ok\":true,\"choice\":\"reinstall\"}"
    } else {
        b"{\"ok\":true,\"choice\":\"boot\"}"
    }
}

/// Authenticated SPA routes for the spare-image choice.
pub fn perc_choice_rest(method: RestMethod, path: &str, authed: bool) -> PercChoiceHttp {
    let mine = path == PERC_BOOT_STATUS_PATH
        || path == PERC_BOOT_INSTALLED_PATH
        || path == PERC_BOOT_REINSTALL_PATH;
    if !mine {
        return PercChoiceHttp::NotMine;
    }
    if !authed {
        return PercChoiceHttp::Unauthorized;
    }
    if path == PERC_BOOT_STATUS_PATH {
        return if matches!(method, RestMethod::Get) {
            PercChoiceHttp::Status(status_body())
        } else {
            PercChoiceHttp::BadMethod
        };
    }
    if !matches!(method, RestMethod::Post) {
        return PercChoiceHttp::BadMethod;
    }
    let choice = if path == PERC_BOOT_REINSTALL_PATH {
        CHOICE_REINSTALL
    } else {
        CHOICE_BOOT
    };
    match apply_spa_choice(crate::mgmt::megaraid::perc_image_boot_latched(), choice) {
        PercChoiceApply::Accepted => {
            if choice == CHOICE_REINSTALL {
                crate::boot::raynu_f_flag::request_from_spa();
            } else {
                crate::boot::raynu_f_flag::request_installed_boot();
            }
            PercChoiceHttp::Accepted(accept_body(choice), choice)
        }
        PercChoiceApply::NoImage => PercChoiceHttp::NoImage,
        PercChoiceApply::AlreadyChosen => PercChoiceHttp::AlreadyChosen,
    }
}

/// After the standing SPA is armed and before RayNu-F, block while the
/// spare image is latched. Returns when Overview posts a choice. No timeout
/// into an install. Host and QEMU return immediately.
pub fn wait_perc_spa_choice_if_latched() {
    crate::mgmt::thin_store::restore_after_attach();
    if !perc_spa_wait_required(
        crate::mgmt::megaraid::perc_image_boot_latched(),
        perc_spa_choice(),
    ) {
        return;
    }
    #[cfg(feature = "uefi-bin")]
    firmware_wait();
}

#[cfg(feature = "uefi-bin")]
fn write_u8_dec(v: u8) {
    let mut buf = [0u8; 3];
    let mut n = 0usize;
    let mut x = v;
    if x >= 100 {
        buf[n] = b'0' + x / 100;
        n += 1;
        x %= 100;
    }
    if n > 0 || x >= 10 {
        buf[n] = b'0' + x / 10;
        n += 1;
        x %= 10;
    }
    buf[n] = b'0' + x;
    n += 1;
    crate::boot::serial::write_str(core::str::from_utf8(&buf[..n]).unwrap_or("0"));
}

/// Start the first saved guest once its delay has elapsed. An empty list
/// returns without touching the choice.
#[cfg(feature = "uefi-bin")]
fn try_autostart(elapsed_secs: u32) {
    use crate::boot::serial;
    let Some(e) = crate::mgmt::guest_autostart::take_due(elapsed_secs) else {
        return;
    };
    if crate::mgmt::disk_store::is_template(e.spare_off) {
        serial::write_line("boot: B5 autostart skip template");
        return;
    }
    if crate::mgmt::disk_store::is_cloning_extent(e.spare_off)
        || crate::mgmt::disk_clone::is_busy(e.spare_off)
    {
        serial::write_line("boot: B5 autostart skip cloning");
        return;
    }
    if crate::mgmt::guest_snap::is_busy(e.spare_off) {
        serial::write_line("boot: B5 autostart skip snapshotting");
        return;
    }
    let installed = crate::mgmt::megaraid::perc_image_boot_latched();
    let spare = crate::mgmt::megaraid::perc_spare_bytes();
    if let Some((need, online)) = crate::mgmt::guest_cpu::start_refusal(e.spare_off) {
        serial::write_str("boot: B21 autostart skipped: guest needs ");
        write_u8_dec(need);
        serial::write_str(" host cores, ");
        write_u8_dec(online);
        serial::write_line(" online (ADR-024)");
        return;
    }
    if crate::mgmt::guest_cpu::ram_refusal(e.spare_off) {
        serial::write_line("boot: B18 autostart skipped: guest RAM is above its ram_cap_mib");
        return;
    }
    let disk_bytes =
        crate::mgmt::disk_store::disk_bytes_of(e.spare_off).unwrap_or(e.disk_bytes);
    let applied = if e.kind == CHOICE_TAIL_BOOT {
        apply_tail_boot_at(installed, spare, e.spare_off, disk_bytes)
    } else {
        apply_spa_choice(installed, CHOICE_BOOT)
    };
    if !matches!(applied, PercChoiceApply::Accepted) {
        serial::write_line("boot: B5 autostart miss");
        return;
    }
    // A Guests click calls this before the guest starts. Without it the
    // disk comes up and the saved address does not (no virtio-net).
    crate::mgmt::guest_nic_start::on_accepted_start(e.spare_off);
    crate::mgmt::guest_cpu::on_accepted_start(e.spare_off);
    crate::mgmt::cloud_init::on_accepted_start(e.spare_off);
    if crate::mgmt::guest_nic_start::armed_start().is_some() {
        serial::write_line("boot: B5 autostart nic");
    } else {
        serial::write_line("boot: B5 autostart nic none");
    }
    crate::boot::raynu_f_flag::request_installed_boot();
    let mut buf = [0u8; 20];
    let s = crate::boot::raynu_f_flag::fmt_dec(e.spare_off, &mut buf);
    serial::write_str("boot: B5 autostart start off=");
    serial::write_str(s);
    serial::write_line("");
}

#[cfg(feature = "uefi-bin")]
fn firmware_wait() {
    use crate::boot::serial;
    let spare = crate::mgmt::megaraid::perc_spare_bytes();
    let occupied = crate::mgmt::guest_catalog::occupied_guest_end();
    let _ = crate::mgmt::iso_library::adopt_stored_ubuntu(spare, occupied);
    serial::write_line(PERC_SPA_WAIT_NOTE);
    if !crate::mgmt::host_nic_listen::coexist_session_armed() {
        serial::write_line(
            "boot: WARN — perc SPA wait has no HTTPS listener; still waiting (will not install or boot)",
        );
    }
    let hz = {
        let h = crate::boot::raynu_f_flag::tsc_hz();
        if h == 0 {
            crate::mgmt::xhci::USB_TSC_HZ_FALLBACK
        } else {
            h
        }
    };
    let beat = crate::mgmt::xhci::usb_tsc_ticks_for_ms(hz, 60_000);
    let wait_start = crate::arch::cpu::rdtsc();
    let mut last = wait_start;
    let mut t_s: u32 = 0;
    loop {
        if !perc_spa_wait_required(
            crate::mgmt::megaraid::perc_image_boot_latched(),
            perc_spa_choice(),
        ) {
            break;
        }
        crate::mgmt::maybe_tick_standing_spa();
        // Iron `0421c2fd`: this wait served HTTPS and never entered the
        // coexist idle, so the audit image stayed staged and COM2 never
        // printed `audit chain wr`. No guest owns the CPU here.
        crate::mgmt::megaraid::flush_audit_chain();
        crate::mgmt::megaraid::flush_autostart();
        crate::mgmt::megaraid::flush_host_addr();
        crate::mgmt::megaraid::flush_port_roles();
        crate::mgmt::megaraid::flush_operator();
        crate::mgmt::megaraid::flush_rbac();
        crate::mgmt::megaraid::flush_guest_cpu();
        crate::mgmt::megaraid::flush_guest_pin();
        crate::mgmt::megaraid::flush_guest_quota();
        crate::mgmt::megaraid::flush_guest_name();
        crate::mgmt::megaraid::flush_backup();
        crate::mgmt::megaraid::flush_nfs();
        crate::mgmt::megaraid::flush_iscsi();
        crate::mgmt::megaraid::flush_seeds();
        crate::mgmt::disk_clone::tick_clone();
        crate::mgmt::guest_snap::tick_snap();
        crate::mgmt::megaraid::flush_guest_snap();
        crate::mgmt::megaraid::flush_host_cert();
        let now = crate::arch::cpu::rdtsc();
        let elapsed = (now.wrapping_sub(wait_start) / hz) as u32;
        try_autostart(elapsed);
        core::hint::spin_loop();
        if now.wrapping_sub(last) >= beat {
            last = now;
            t_s = t_s.saturating_add(60);
            serial::write_str_nowait("boot: perc SPA wait alive t_s=");
            let mut buf = [0u8; 20];
            let s = crate::boot::raynu_f_flag::fmt_dec(u64::from(t_s), &mut buf);
            serial::write_str_nowait(s);
            serial::write_line_nowait(" (SPA ticking; not ISO-INSTALL-OK)");
        }
    }
    match perc_spa_choice() {
        PercSpaChoice::BootInstalled => serial::write_line(PERC_SPA_BOOT_NOTE),
        PercSpaChoice::CleanReinstall => serial::write_line(PERC_SPA_REINSTALL_NOTE),
        PercSpaChoice::Tail { .. } => serial::write_line(PERC_SPA_TAIL_NOTE),
        PercSpaChoice::TailBoot { .. } => serial::write_line(PERC_SPA_TAIL_BOOT_NOTE),
        PercSpaChoice::Pending => {}
    }
}

/// Host package: both Overview actions, the wait, and the wipe override
/// are in tree. Host tests do not print an iron marker.
pub fn prop_perc_spa_choice() -> bool {
    let http = include_str!("http.rs");
    let html = include_str!("../assets/webui.html");
    let main = include_str!("../src/main.rs");
    let answer = include_str!("../devices/guest_serial_answer.rs");
    let guest = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    http.contains("perc_choice_rest")
        && http.contains("PercSpaChoice")
        && html.contains("spare-list")
        && html.contains("/perc/guests/1/start")
        && !html.contains(PERC_BOOT_INSTALLED_PATH)
        && main.contains("wait_perc_spa_choice_if_latched()")
        && answer.contains("spare_reinstall_wipe_allowed")
        && guest.contains("prefer_installed_disk")
        && guest.contains("stage_installer_iso")
        && guest.contains("pick_staged_entry")
        && !include_str!("perc_boot_choice.rs").contains("println!(\"RAYNU-V-M8")
}

/// Host tests only.
#[cfg(test)]
pub fn clear_perc_spa_choice_for_test() {
    for slot in 0..crate::guest::slot::MAX_GUESTS {
        CHOICE.of(slot).store(CHOICE_PENDING, Ordering::Release);
        TAIL_BYTES.of(slot).store(0, Ordering::Release);
        TAIL_OFF.of(slot).store(0, Ordering::Release);
        GUEST_STOP.of(slot).store(false, Ordering::Release);
        GUEST_STOPPED.of(slot).store(false, Ordering::Release);
        PERC_RELAUNCH.of(slot).store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod perc_boot_choice_test {
    use super::*;
    use crate::mgmt::http::{handle_http_request, HTTP_RESPONSE_CAP};
    use crate::mgmt::iso::IsoDeployPlan;
    use crate::mgmt::iso_install::InstallToDiskPlan;
    use crate::mgmt::{ImageTable, VmTable};

    #[test]
    fn wait_and_boot_source_predicates() {
        assert!(!perc_spa_wait_required(false, PercSpaChoice::Pending));
        assert!(perc_spa_wait_required(true, PercSpaChoice::Pending));
        assert!(!perc_spa_wait_required(true, PercSpaChoice::BootInstalled));
        assert!(!perc_spa_wait_required(true, PercSpaChoice::CleanReinstall));
        assert!(!perc_spa_wait_required(
            true,
            PercSpaChoice::Tail {
                disk_bytes: 10_240 * 1024 * 1024
            }
        ));
        assert!(prefer_installed_disk(true, false));
        assert!(!prefer_installed_disk(true, true));
        assert!(!prefer_installed_disk(false, false));
        assert!(!stage_installer_iso(true, true, false, true, false));
        assert!(stage_installer_iso(true, false, false, false, false));
        assert!(!stage_installer_iso(false, false, false, false, false));
        assert!(stage_installer_iso(false, true, true, true, true));
        assert_eq!(pick_staged_entry(true, true, false), StagedPick::Disk);
        assert_eq!(pick_staged_entry(true, true, true), StagedPick::Iso);
        assert_eq!(pick_staged_entry(false, false, true), StagedPick::Fallback);
        assert!(spare_reinstall_wipe_allowed(true, true));
        assert!(!spare_reinstall_wipe_allowed(true, false));
        assert!(!spare_reinstall_wipe_allowed(false, true));
        assert!(prop_perc_spa_choice());
    }

    fn exchange(raw: &str) -> (u16, String) {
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
    fn http_status_and_posts_need_auth_and_a_latched_image() {
        clear_perc_spa_choice_for_test();
        assert_eq!(
            apply_spa_choice(false, CHOICE_BOOT),
            PercChoiceApply::NoImage
        );
        assert_eq!(
            apply_spa_choice(true, CHOICE_BOOT),
            PercChoiceApply::Accepted
        );
        assert_eq!(perc_spa_choice(), PercSpaChoice::BootInstalled);
        assert_eq!(
            apply_spa_choice(true, CHOICE_REINSTALL),
            PercChoiceApply::AlreadyChosen
        );
        clear_perc_spa_choice_for_test();
        assert_eq!(
            apply_spa_choice(true, CHOICE_REINSTALL),
            PercChoiceApply::Accepted
        );
        assert!(clean_reinstall_chosen());
        clear_perc_spa_choice_for_test();
        assert!(!clean_reinstall_chosen());
        clear_perc_spa_choice_for_test();
        let ten = 10_240u64 * 1024 * 1024;
        assert_eq!(
            apply_tail_choice(
                false,
                crate::mgmt::megaraid::IRON_LD1_BYTES,
                crate::mgmt::megaraid::PERC_IMAGE_BYTES,
                ten
            ),
            PercChoiceApply::NoImage
        );
        assert_eq!(
            apply_tail_choice(
                true,
                crate::mgmt::megaraid::IRON_LD1_BYTES,
                crate::mgmt::megaraid::PERC_IMAGE_BYTES,
                ten
            ),
            PercChoiceApply::Accepted
        );
        assert!(installer_iso_forced());
        assert!(!clean_reinstall_chosen());
        assert!(!spare_reinstall_wipe_allowed(
            true,
            clean_reinstall_chosen()
        ));
        assert_eq!(
            armed_tail(),
            Some((crate::mgmt::megaraid::PERC_IMAGE_BYTES, ten))
        );
        assert_eq!(
            apply_spa_choice(true, CHOICE_BOOT),
            PercChoiceApply::AlreadyChosen
        );
        clear_perc_spa_choice_for_test();
        assert!(armed_tail().is_none());
        assert!(!installer_iso_forced());
        assert_eq!(
            apply_tail_choice(
                true,
                crate::mgmt::megaraid::IRON_LD1_BYTES,
                crate::mgmt::megaraid::PERC_IMAGE_BYTES + ten,
                ten
            ),
            PercChoiceApply::Accepted
        );
        assert_eq!(
            armed_tail(),
            Some((crate::mgmt::megaraid::PERC_IMAGE_BYTES + ten, ten))
        );
        clear_perc_spa_choice_for_test();
        assert_eq!(
            apply_tail_boot_choice(true, crate::mgmt::megaraid::IRON_LD1_BYTES, ten),
            PercChoiceApply::Accepted
        );
        assert!(!installer_iso_forced());
        assert!(!tail_install_chosen());
        assert_eq!(
            armed_tail(),
            Some((crate::mgmt::megaraid::PERC_IMAGE_BYTES, ten))
        );
        assert!(request_guest_stop());
        assert!(take_guest_stop());
        assert!(guest_stopped());
        assert!(!request_guest_stop());
        assert!(rearm_guest_after_stop());
        assert!(!guest_stopped());
        assert!(matches!(perc_spa_choice(), PercSpaChoice::Pending));
        assert_eq!(
            apply_tail_boot_choice(true, crate::mgmt::megaraid::IRON_LD1_BYTES, ten),
            PercChoiceApply::Accepted
        );
        assert_eq!(
            vmcs_guest(),
            VmcsGuest::Tail(crate::mgmt::megaraid::PERC_IMAGE_BYTES)
        );
        note_perc_relaunch();
        assert!(take_perc_relaunch());
        assert!(!take_perc_relaunch());
        clear_perc_spa_choice_for_test();
        assert!(!guest_stopped());
        assert!(!installer_iso_forced());
        let (st, body) = exchange("GET /perc/boot HTTP/1.1\r\n\r\n");
        assert_eq!(st, 401, "{body}");
        let (st, body) =
            exchange("GET /perc/boot HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n");
        assert_eq!(st, 200, "{body}");
        assert!(body.contains("\"waiting\":false"), "{body}");
        assert!(body.contains("\"choice\":\"pending\""), "{body}");
        let (st, body) = exchange(
            "POST /perc/boot/reinstall HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 409, "{body}");
        assert!(body.contains("noimage"), "{body}");
        assert!(!clean_reinstall_chosen());
        let (st, body) = exchange(
            "POST /perc/boot/installed HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        assert_eq!(st, 409, "{body}");
        assert_eq!(perc_spa_choice(), PercSpaChoice::Pending);
        clear_perc_spa_choice_for_test();
    }

    #[test]
    fn spa_stop_idle_is_checked_before_the_stage46_hold() {
        let main = include_str!("../src/main.rs");
        let launch = include_str!("../vmx/launch.rs");
        let resume = main
            .split_once("extern \"C\" fn resume_e4_shell()")
            .expect("resume")
            .1
            .split_once("fn run_m2_ept_launch(")
            .expect("end of resume")
            .0;
        let stop = resume.find("guest_stopped()").expect("stop check");
        let hold = resume.find("stage46_hold_e4_shell()").expect("hold check");
        assert!(stop < hold, "SPA Stop must not fall into the Stage 46 hold");
        assert!(resume.contains("enter_spa_stop_idle"));
        assert!(launch.contains("fn enter_spa_stop_idle() -> !"));
        assert!(launch.contains("relaunch_perc_guest_from_spa()"));
        assert!(launch.contains("SPA stop idle — guest off"));
    }

    #[test]
    fn autostart_arms_the_saved_nic_before_the_guest_starts() {
        let src = include_str!("perc_boot_choice.rs");
        let body = src
            .split_once("fn try_autostart")
            .expect("try_autostart")
            .1
            .split_once("fn firmware_wait")
            .expect("firmware_wait")
            .0;
        let nic = body.find("on_accepted_start").expect("nic handoff");
        let boot = body.find("request_installed_boot").expect("boot request");
        assert!(
            nic < boot,
            "the saved address is armed before the guest starts"
        );
        assert!(body.contains("boot: B5 autostart nic"));
        assert!(body.contains("boot: B5 autostart nic none"));
    }
}
