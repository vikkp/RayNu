//! RayNu-F launch opt-in (ADR-016, F2b).
//!
//! Presence of `\EFI\RayNu\raynuf.txt` on the loaded-image volume asks the
//! hypervisor to launch the RayNu-F test application on the private
//! guest-firmware VMCS **after** the retained-OVMF leg stops (where it would
//! otherwise fall through to E4). Absent the flag the boot path is unchanged.
//! The QEMU harness stages the flag with `RAYNU_F=1`; iron only when asked.
//!
//! Pillar: [Z] · Proven Core: **outside** (ADR-002)

use crate::guest::slot::PerGuest;
use crate::per_guest;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};

static REQUESTED: AtomicBool = AtomicBool::new(false);
/// TSC ticks per second, calibrated pre-EBS against a UEFI `Stall`. 0 = none.
static TSC_HZ: AtomicU64 = AtomicU64::new(0);

/// Calibration window (microseconds) for the pre-EBS `Stall`.
/// 100 ms, so the Stall cross-check resolves a spread-spectrum TSC.
pub const TSC_CALIB_STALL_US: u64 = 100_000;
/// Reject calibrations outside [200 MHz, 10 GHz] — a bad firmware Stall.
pub const TSC_HZ_MIN: u64 = 200_000_000;
pub const TSC_HZ_MAX: u64 = 10_000_000_000;
/// ACPI PM timer frequency (Hz). The PCH crystal, not the TSC.
pub const ACPI_PM_HZ: u64 = 3_579_545;
/// PM-timer ticks in the 100 ms calibration window.
pub const PM_TIMER_CALIB_TICKS: u32 = 357_954;
/// Spin cap so a stuck PM-timer port falls back instead of hanging pre-EBS.
pub const PM_TIMER_SPIN_CAP: u32 = 2_000_000;
/// 24-bit PM timer (FADT `TMR_VAL_EXT` clear).
pub const PM_TIMER_MASK_24: u32 = 0x00FF_FFFF;
/// 32-bit PM timer (FADT `TMR_VAL_EXT` set).
pub const PM_TIMER_MASK_32: u32 = 0xFFFF_FFFF;

/// RayNu-F's clock rate (TSC Hz), or 0 if never calibrated.
#[inline]
pub fn tsc_hz() -> u64 {
    TSC_HZ.load(Ordering::Acquire)
}

/// Derive Hz from a TSC delta over `TSC_CALIB_STALL_US`; `None` if implausible.
pub fn tsc_hz_from_delta(delta: u64) -> Option<u64> {
    if TSC_CALIB_STALL_US == 0 {
        return None;
    }
    let hz = (delta as u128).saturating_mul(1_000_000) / u128::from(TSC_CALIB_STALL_US);
    let hz = hz as u64;
    if (TSC_HZ_MIN..=TSC_HZ_MAX).contains(&hz) {
        Some(hz)
    } else {
        None
    }
}

/// COM2 `src=` when the host ACPI PM timer names the TSC (ADR-025).
pub const TSC_SRC_PMTMR: &str = "pmtmr";
/// COM2 `src=` when CPUID leaf 15H names the TSC (ADR-025).
pub const TSC_SRC_CPUID15: &str = "cpuid15";
/// COM2 `src=` when CPUID leaf 16H base MHz is the TSC rate.
pub const TSC_SRC_CPUID16: &str = "cpuid16";
/// COM2 `src=` when the pre-EBS `Stall` window is the TSC rate.
pub const TSC_SRC_STALL: &str = "stall";
/// Skylake-SP (Xeon Scalable, R640). Intel SDM Table 18-75.
pub const SKYLAKE_SP_FAMILY: u8 = 6;
pub const SKYLAKE_SP_MODEL: u8 = 0x55;
/// Core crystal when CPUID.15H:ECX is 0 on Skylake-SP. 25 MHz.
pub const SKYLAKE_SP_CRYSTAL_HZ: u64 = 25_000_000;

/// Display family and model from CPUID.1:EAX (Intel SDM).
pub fn cpuid_family_model(eax: u32) -> (u8, u8) {
    let family_id = ((eax >> 8) & 0xf) as u8;
    let model_id = ((eax >> 4) & 0xf) as u8;
    let ext_family = ((eax >> 20) & 0xff) as u8;
    let ext_model = ((eax >> 16) & 0xf) as u8;
    let family = if family_id == 0xf {
        family_id.wrapping_add(ext_family)
    } else {
        family_id
    };
    let model = if family_id == 0x6 || family_id == 0xf {
        (ext_model << 4) | model_id
    } else {
        model_id
    };
    (family, model)
}

/// Crystal Hz for CPUID.15H when ECX is 0. SDM Table 18-75 names Skylake-SP.
pub fn crystal_hz_when_ecx_zero(family: u8, model: u8) -> Option<u64> {
    if family == SKYLAKE_SP_FAMILY && model == SKYLAKE_SP_MODEL {
        Some(SKYLAKE_SP_CRYSTAL_HZ)
    } else {
        None
    }
}

/// TSC Hz from CPUID leaf 15H: `crystal * EBX / EAX`.
///
/// `ecx` is the crystal in Hz. Zero uses [`crystal_hz_when_ecx_zero`].
pub fn tsc_hz_from_cpuid15(eax: u32, ebx: u32, ecx: u32, family: u8, model: u8) -> Option<u64> {
    if eax == 0 || ebx == 0 {
        return None;
    }
    let crystal = if ecx != 0 {
        u64::from(ecx)
    } else {
        crystal_hz_when_ecx_zero(family, model)?
    };
    let hz = (crystal as u128).saturating_mul(u128::from(ebx)) / u128::from(eax);
    let hz = hz as u64;
    if (TSC_HZ_MIN..=TSC_HZ_MAX).contains(&hz) {
        Some(hz)
    } else {
        None
    }
}

/// CPUID leaf 16H EAX is the base frequency in MHz.
pub fn tsc_hz_from_cpuid16(base_mhz: u32) -> Option<u64> {
    if base_mhz == 0 {
        return None;
    }
    let hz = u64::from(base_mhz).saturating_mul(1_000_000);
    if (TSC_HZ_MIN..=TSC_HZ_MAX).contains(&hz) {
        Some(hz)
    } else {
        None
    }
}

/// True when `got` is within 5% of `expect`. A zero `expect` accepts `got`.
fn tsc_hz_near(got: u64, expect: u64) -> bool {
    if expect == 0 {
        return true;
    }
    got.abs_diff(expect).saturating_mul(20) <= expect
}

/// Host ACPI PM timer, from a FADT image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PmTimerPort {
    pub port: u16,
    pub mask: u32,
}

/// Wrap-safe PM-timer delta. `mask` is [`PM_TIMER_MASK_24`] or [`PM_TIMER_MASK_32`].
pub fn pm_timer_delta(start: u32, end: u32, mask: u32) -> u32 {
    end.wrapping_sub(start) & mask
}

/// TSC Hz from a PM-timer window. `pm_delta` is ticks at [`ACPI_PM_HZ`].
pub fn tsc_hz_from_pm(tsc_delta: u64, pm_delta: u32) -> Option<u64> {
    if pm_delta == 0 {
        return None;
    }
    let hz = (tsc_delta as u128).saturating_mul(u128::from(ACPI_PM_HZ)) / u128::from(pm_delta);
    let hz = hz as u64;
    if (TSC_HZ_MIN..=TSC_HZ_MAX).contains(&hz) {
        Some(hz)
    } else {
        None
    }
}

/// I/O port and width from a FADT (`FACP`) image.
///
/// `X_PM_TMR_BLK` (offset 208, System I/O) wins when the GAS is present.
/// Otherwise `PM_TMR_BLK` at offset 76. `PM_TMR_LEN` must be 4. Bit 8 of
/// `Flags` at offset 112 selects the 32-bit mask; a short FADT stays 24-bit.
pub fn pm_timer_from_fadt(fadt: &[u8]) -> Option<PmTimerPort> {
    if fadt.len() < 92 || &fadt[0..4] != b"FACP" {
        return None;
    }
    let declared = u32::from_le_bytes(fadt.get(4..8)?.try_into().ok()?) as usize;
    if declared < 92 {
        return None;
    }
    let usable = declared.min(fadt.len());
    if usable < 92 || fadt[91] != 4 {
        return None;
    }
    let mask = if usable >= 116 {
        let flags = u32::from_le_bytes(fadt.get(112..116)?.try_into().ok()?);
        if flags & (1 << 8) != 0 {
            PM_TIMER_MASK_32
        } else {
            PM_TIMER_MASK_24
        }
    } else {
        PM_TIMER_MASK_24
    };
    if usable >= 220 {
        if let Some(port) = gas_system_io_port(fadt.get(208..220)?) {
            return Some(PmTimerPort { port, mask });
        }
    }
    let legacy = u32::from_le_bytes(fadt.get(76..80)?.try_into().ok()?);
    if legacy == 0 || legacy > u32::from(u16::MAX) {
        return None;
    }
    Some(PmTimerPort {
        port: legacy as u16,
        mask,
    })
}

/// System I/O port from a 12-byte Generic Address Structure. Zero and
/// non-I/O spaces are absent.
fn gas_system_io_port(gas: &[u8]) -> Option<u16> {
    if gas.len() < 12 || gas[0] != 1 {
        return None;
    }
    let addr = u64::from_le_bytes(gas.get(4..12)?.try_into().ok()?);
    if addr == 0 || addr > u64::from(u16::MAX) {
        return None;
    }
    Some(addr as u16)
}

/// RSDP addresses. `xsdt` is 0 when the table is ACPI 1.0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RsdpAddrs {
    pub xsdt: u64,
    pub rsdt: u32,
}

/// `RSD PTR ` addresses. The 20-byte checksum must be 0. An ACPI 2.0
/// extended checksum failure keeps the RSDT and drops the XSDT.
pub fn parse_rsdp(buf: &[u8]) -> Option<RsdpAddrs> {
    if buf.len() < 20 || &buf[0..8] != b"RSD PTR " {
        return None;
    }
    let sum20 = buf[..20].iter().fold(0u8, |a, b| a.wrapping_add(*b));
    if sum20 != 0 {
        return None;
    }
    let rsdt = u32::from_le_bytes(buf.get(16..20)?.try_into().ok()?);
    let mut xsdt = 0u64;
    if buf[15] >= 2 && buf.len() >= 36 {
        let len = u32::from_le_bytes(buf.get(20..24)?.try_into().ok()?) as usize;
        if (36..=buf.len()).contains(&len) {
            let sum = buf[..len].iter().fold(0u8, |a, b| a.wrapping_add(*b));
            if sum == 0 {
                xsdt = u64::from_le_bytes(buf.get(24..32)?.try_into().ok()?);
            }
        }
    }
    if xsdt == 0 && rsdt == 0 {
        return None;
    }
    Some(RsdpAddrs { xsdt, rsdt })
}

/// A measured rate is usable when it is in range, and within 5% of CPUID
/// 15H or 16H when either leaf produced a rate.
fn measured_tsc_ok(hz: u64, from15: Option<u64>, from16: Option<u64>) -> bool {
    if !(TSC_HZ_MIN..=TSC_HZ_MAX).contains(&hz) {
        return false;
    }
    match (from15, from16) {
        (None, None) => true,
        (Some(n), None) | (None, Some(n)) => tsc_hz_near(hz, n),
        (Some(a), Some(b)) => tsc_hz_near(hz, a) || tsc_hz_near(hz, b),
    }
}

/// Pick the TSC rate (ADR-025).
///
/// Order is the host ACPI PM timer, then the 100 ms Stall, then CPUID 15H,
/// then CPUID 16H. A measured rate more than 5% from a present CPUID leaf
/// is implausible and falls through. `pmtmr_hz` and `stall_hz` are 0 when
/// that measurement failed. `leaf15` is `(EAX, EBX, ECX)` or `None`.
pub fn select_tsc_hz(
    pmtmr_hz: u64,
    leaf15: Option<(u32, u32, u32)>,
    leaf16_base_mhz: u32,
    family: u8,
    model: u8,
    stall_hz: u64,
) -> (u64, &'static str) {
    let from15 =
        leaf15.and_then(|(eax, ebx, ecx)| tsc_hz_from_cpuid15(eax, ebx, ecx, family, model));
    let from16 = tsc_hz_from_cpuid16(leaf16_base_mhz);
    if measured_tsc_ok(pmtmr_hz, from15, from16) {
        return (pmtmr_hz, TSC_SRC_PMTMR);
    }
    if measured_tsc_ok(stall_hz, from15, from16) {
        return (stall_hz, TSC_SRC_STALL);
    }
    if let Some(hz) = from15 {
        let ok = match from16 {
            Some(base) => tsc_hz_near(hz, base),
            None => true,
        };
        if ok {
            return (hz, TSC_SRC_CPUID15);
        }
    }
    if let Some(hz) = from16 {
        return (hz, TSC_SRC_CPUID16);
    }
    (0, TSC_SRC_STALL)
}

/// COM2 line for the chosen TSC rate. `stall_hz` is the Stall measurement
/// even when another source won. Returns the byte length written.
pub fn format_b9_tsc_line(hz: u64, src: &str, stall_hz: u64, buf: &mut [u8]) -> usize {
    fn push(buf: &mut [u8], n: usize, s: &str) -> usize {
        let b = s.as_bytes();
        let k = b.len().min(buf.len().saturating_sub(n));
        buf[n..n + k].copy_from_slice(&b[..k]);
        n + k
    }
    fn push_u64(buf: &mut [u8], n: usize, v: u64) -> usize {
        let mut tmp = [0u8; 20];
        let s = fmt_dec(v, &mut tmp);
        push(buf, n, s)
    }
    let mut n = 0;
    n = push(buf, n, "boot: B9 tsc_hz=");
    n = push_u64(buf, n, hz);
    n = push(buf, n, " src=");
    n = push(buf, n, src);
    n = push(buf, n, " stall_hz=");
    n = push_u64(buf, n, stall_hz);
    push(buf, n, " (ADR-025; not ISO-INSTALL-OK)")
}

/// Host tests only.
#[cfg(test)]
pub fn force_tsc_hz_for_test(hz: u64) {
    TSC_HZ.store(hz, Ordering::Release);
}

/// Decimal formatter for pre-EBS serial (no `alloc`).
pub fn fmt_dec(mut v: u64, buf: &mut [u8; 20]) -> &str {
    let mut i = buf.len();
    if v == 0 {
        i -= 1;
        buf[i] = b'0';
    }
    while v > 0 {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    // SAFETY-free: digits are ASCII.
    core::str::from_utf8(&buf[i..]).unwrap_or("?")
}

/// Flag path (namespaced like `paperverbose.txt`, ADR-011).
pub const RAYNU_F_FLAG_PATH: &str = "\\EFI\\RayNu\\raynuf.txt";
/// Serial line when the flag is found pre-EBS.
pub const RAYNU_F_REQUESTED_MARKER: &str =
    "boot: RayNu-F launch requested (EFI/RayNu/raynuf.txt; ADR-016 F2b; not ISO-INSTALL-OK)";

/// Lab flag: boot a second guest beside the first (ADR-022). Nested QEMU
/// has no PERC catalog to start one from; `TWO_GUESTS=1` stages the file.
/// Iron starts guests from the Guests screen and never reads this.
pub const TWO_GUESTS_FLAG_PATH: &str = "\\EFI\\RayNu\\twoguest.txt";
/// Lab only. Iron never has these files (ADR-023).
pub const VCPU2_FLAG_PATH: &str = "\\EFI\\RayNu\\vcpu2.txt";
pub const VCPU4_FLAG_PATH: &str = "\\EFI\\RayNu\\vcpu4.txt";
const LAB_VCPU2_NOTE: &str =
    "boot: lab vCPU count 2 requested (EFI/RayNu/vcpu2.txt; ADR-023; not ISO-INSTALL-OK)";
const LAB_VCPU4_NOTE: &str =
    "boot: lab vCPU count 4 requested (EFI/RayNu/vcpu4.txt; ADR-023; not ISO-INSTALL-OK)";
/// Lab and iron. An empty file keeps this EFI on the lived B7 machine.
pub const ONECORE_FLAG_PATH: &str = "\\EFI\\RayNu\\onecore.txt";
pub const PULSE_FLAG_PATH: &str = "\\EFI\\RayNu\\pulse.txt";
/// Lab and iron. Turns the host IPI kick off. Correctness does not need it.
pub const NOKICK_FLAG_PATH: &str = "\\EFI\\RayNu\\nokick.txt";
const ONECORE_NOTE: &str =
    "boot: lab onecore requested (EFI/RayNu/onecore.txt; ADR-024; not ISO-INSTALL-OK)";
const NOKICK_NOTE: &str =
    "boot: lab nokick requested (EFI/RayNu/nokick.txt; ADR-024; not ISO-INSTALL-OK)";
static LAB_VCPUS: AtomicU8 = AtomicU8::new(1);
static HOST_ONECORE: AtomicBool = AtomicBool::new(false);
static HOST_NOKICK: AtomicBool = AtomicBool::new(false);
static HOST_PULSE: AtomicBool = AtomicBool::new(false);

/// `EFI\\RayNu\\onecore.txt` was present. Starts no other host core. Cap stays 4.
pub fn host_onecore() -> bool {
    HOST_ONECORE.load(Ordering::Acquire)
}

/// `EFI\\RayNu\\nokick.txt` was present. The kick IPI is not sent.
pub fn host_nokick() -> bool {
    HOST_NOKICK.load(Ordering::Acquire)
}

/// `EFI\\RayNu\\pulse.txt` was present. The watchdog prints every two seconds.
/// Without the file it prints only when core 0's exits have stalled.
pub fn host_pulse() -> bool {
    HOST_PULSE.load(Ordering::Acquire)
}
/// Serial line when the lab flag is found pre-EBS.
pub const TWO_GUESTS_REQUESTED_NOTE: &str =
    "boot: lab second guest requested (EFI/RayNu/twoguest.txt; ADR-022; not ISO-INSTALL-OK)";
static TWO_GUESTS: AtomicBool = AtomicBool::new(false);

/// One-shot: the lab flag asked for a second guest and it was not asked
/// for yet.
pub fn take_two_guests() -> bool {
    TWO_GUESTS.swap(false, Ordering::AcqRel)
}

/// vCPUs the lab flag asked for. 1 when the files are absent.
pub fn lab_vcpus() -> u8 {
    match LAB_VCPUS.load(Ordering::Acquire) {
        n @ (2 | 4) => n,
        _ => 1,
    }
}

/// Whether the operator asked for the RayNu-F F2 launch.
#[inline]
pub fn requested() -> bool {
    REQUESTED.load(Ordering::Acquire)
}

/// Distinguishes an operator SPA Start from the `raynuf.txt` flag file.
/// Phase 0: only an explicit Start may let the installer auto-answer wipe
/// a virtio disk that is backed by a durable LUN.
static SPA_STARTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));

/// SPA/REST product-ISO start (Phase B / P0-63). Same latch as `raynuf.txt`.
/// Does not print `ISO-INSTALL-OK`. Firmware serial is the SPA start note.
pub fn request_from_spa() {
    REQUESTED.store(true, Ordering::Release);
    SPA_STARTED.store(true, Ordering::Release);
}

/// True only after [`request_from_spa`] (not after the ESP flag file).
pub fn spa_started() -> bool {
    SPA_STARTED.load(Ordering::Acquire)
}

/// Steady-state boot of an installed disk. Sets the RayNu-F request
/// without [`spa_started`], so the installer auto-answer stays withheld.
pub fn request_installed_boot() {
    REQUESTED.store(true, Ordering::Release);
}

/// Clear the RayNu-F request latch (host tests).
pub fn clear_request() {
    REQUESTED.store(false, Ordering::Release);
    SPA_STARTED.store(false, Ordering::Release);
}

/// Host tests only.
#[cfg(test)]
pub fn force_for_test(on: bool) {
    REQUESTED.store(on, Ordering::Release);
}

/// Host PM timer, else Stall, else CPUID 15H, else 16H (ADR-025).
#[cfg(target_os = "uefi")]
fn read_tsc_choice(pmtmr_hz: u64, stall_hz: u64) -> (u64, &'static str) {
    // SAFETY: CPUID is a pure register instruction. Leaves 0, 1, 15H and
    // 16H are defined by the Intel SDM.
    // KANI-TARGET: B9 TSC frequency CPUID (outside Proven Core).
    unsafe {
        let max_leaf = crate::arch::cpu::cpuid(0, 0).eax;
        let id = crate::arch::cpu::cpuid(1, 0);
        let (family, model) = cpuid_family_model(id.eax);
        let leaf15 = if max_leaf >= 0x15 {
            let r = crate::arch::cpu::cpuid(0x15, 0);
            Some((r.eax, r.ebx, r.ecx))
        } else {
            None
        };
        let leaf16 = if max_leaf >= 0x16 {
            crate::arch::cpu::cpuid(0x16, 0).eax
        } else {
            0
        };
        select_tsc_hz(pmtmr_hz, leaf15, leaf16, family, model, stall_hz)
    }
}

/// Read `len` bytes at a firmware physical address. Pre-EBS the UEFI map
/// still covers the ACPI tables.
#[cfg(target_os = "uefi")]
fn copy_phys(ptr: *const u8, dst: &mut [u8]) -> bool {
    if ptr.is_null() || dst.is_empty() {
        return false;
    }
    // SAFETY: caller passes an RSDP, XSDT, RSDT, or FACP pointer from the
    // firmware configuration table or from an entry in those tables. Pre-EBS
    // those pages are readable. The length is the caller's stack buffer.
    // KANI-TARGET: host PM-timer table copy (outside Proven Core).
    unsafe {
        for (i, b) in dst.iter_mut().enumerate() {
            *b = core::ptr::read_unaligned(ptr.add(i));
        }
    }
    true
}

#[cfg(target_os = "uefi")]
fn read_pm_port(port: u16) -> u32 {
    let val: u32;
    // SAFETY: `port` is the FADT PM timer, a System I/O address. `in` is
    // the architected read. Pre-EBS the host owns that port.
    // KANI-TARGET: host PM-timer port read (outside Proven Core).
    unsafe {
        core::arch::asm!(
            "in eax, dx",
            out("eax") val,
            in("dx") port,
            options(nomem, nostack, preserves_flags)
        );
    }
    val
}

/// Spin until the PM timer advances [`PM_TIMER_CALIB_TICKS`], or give up.
#[cfg(target_os = "uefi")]
fn sample_pm_timer(port: u16, mask: u32) -> Option<u64> {
    if mask == 0 {
        return None;
    }
    let start = read_pm_port(port) & mask;
    let t0 = crate::arch::cpu::rdtsc();
    let mut spins = 0u32;
    while spins < PM_TIMER_SPIN_CAP {
        spins = spins.saturating_add(1);
        let end = read_pm_port(port) & mask;
        let t = crate::arch::cpu::rdtsc();
        let delta = pm_timer_delta(start, end, mask);
        if delta >= PM_TIMER_CALIB_TICKS {
            return tsc_hz_from_pm(t.wrapping_sub(t0), delta);
        }
    }
    None
}

#[cfg(target_os = "uefi")]
fn uefi_rsdp_ptr() -> Option<*const u8> {
    uefi::system::with_config_table(|entries| {
        let mut acpi1: Option<*const u8> = None;
        for e in entries {
            if e.guid == uefi::table::cfg::ACPI2_GUID && !e.address.is_null() {
                return Some(e.address.cast::<u8>());
            }
            if e.guid == uefi::table::cfg::ACPI_GUID && !e.address.is_null() {
                acpi1 = Some(e.address.cast::<u8>());
            }
        }
        acpi1
    })
}

/// Copy one SDT named `sig` from an XSDT (`wide`) or RSDT into `out`.
///
/// `min_len` is the smallest declared table this caller will accept.
/// FACP needs 92. SRAT and SLIT need the ACPI header (36).
#[cfg(target_os = "uefi")]
fn copy_named_sdt(
    root: *const u8,
    wide: bool,
    sig: &[u8; 4],
    out: &mut [u8],
    min_len: usize,
) -> Option<usize> {
    let mut hdr = [0u8; 36];
    if !copy_phys(root, &mut hdr) {
        return None;
    }
    let expect = if wide { *b"XSDT" } else { *b"RSDT" };
    if hdr[0..4] != expect {
        return None;
    }
    let Ok(len_bytes) = hdr[4..8].try_into() else {
        return None;
    };
    let length = u32::from_le_bytes(len_bytes) as usize;
    if !(36..=4096).contains(&length) {
        return None;
    }
    let stride = if wide { 8 } else { 4 };
    let n = ((length - 36) / stride).min(64);
    for i in 0..n {
        let mut ent = [0u8; 8];
        // SAFETY: `root` is the XSDT or RSDT, and `i` stays inside the
        // length field just checked (at most 64 entries).
        // KANI-TARGET: host ACPI SDT entry (outside Proven Core).
        let ent_ptr = unsafe { root.add(36 + i * stride) };
        let nbytes = if wide { 8 } else { 4 };
        if !copy_phys(ent_ptr, &mut ent[..nbytes]) {
            continue;
        }
        let addr = if wide {
            u64::from_le_bytes(ent)
        } else {
            let Ok(b) = ent[0..4].try_into() else {
                continue;
            };
            u64::from(u32::from_le_bytes(b))
        };
        if addr == 0 {
            continue;
        }
        let ptr = addr as *const u8;
        let mut tab = [0u8; 8];
        if !copy_phys(ptr, &mut tab) || &tab[0..4] != sig[..] {
            continue;
        }
        let Ok(decl_bytes) = tab[4..8].try_into() else {
            continue;
        };
        let declared = u32::from_le_bytes(decl_bytes) as usize;
        if declared < min_len || out.is_empty() {
            continue;
        }
        let take = declared.min(out.len());
        out[..take].fill(0);
        if copy_phys(ptr, &mut out[..take]) {
            return Some(take);
        }
    }
    None
}

/// Copy the first FACP in an XSDT (`wide`) or RSDT into `out`.
#[cfg(target_os = "uefi")]
fn copy_facp(root: *const u8, wide: bool, out: &mut [u8]) -> bool {
    copy_named_sdt(root, wide, b"FACP", out, 92).is_some()
}

/// Copy `SRAT`, `SLIT`, or another SDT. Pre-EBS only.
///
/// Returns the number of bytes placed in `out` (the declared length, or
/// `out.len()` when the table is longer than the buffer).
#[cfg(target_os = "uefi")]
pub fn copy_acpi_table(sig: &[u8; 4], out: &mut [u8]) -> Option<usize> {
    let rsdp = uefi_rsdp_ptr()?;
    let mut rsdp_buf = [0u8; 36];
    if !copy_phys(rsdp, &mut rsdp_buf) {
        return None;
    }
    let addrs = parse_rsdp(&rsdp_buf)?;
    if addrs.xsdt != 0 {
        if let Some(n) = copy_named_sdt(addrs.xsdt as *const u8, true, sig, out, 36) {
            return Some(n);
        }
    }
    if addrs.rsdt != 0 {
        return copy_named_sdt(addrs.rsdt as *const u8, false, sig, out, 36);
    }
    None
}

#[cfg(not(target_os = "uefi"))]
pub fn copy_acpi_table(_sig: &[u8; 4], _out: &mut [u8]) -> Option<usize> {
    None
}

/// TSC Hz from the host ACPI PM timer, or `None` when the port is absent.
#[cfg(target_os = "uefi")]
fn calibrate_host_pm_timer() -> Option<u64> {
    let rsdp = uefi_rsdp_ptr()?;
    let mut rsdp_buf = [0u8; 36];
    if !copy_phys(rsdp, &mut rsdp_buf) {
        return None;
    }
    let addrs = parse_rsdp(&rsdp_buf)?;
    let mut fadt = [0u8; 276];
    let found = if addrs.xsdt != 0 {
        copy_facp(addrs.xsdt as *const u8, true, &mut fadt)
    } else {
        false
    } || (addrs.rsdt != 0 && copy_facp(addrs.rsdt as *const u8, false, &mut fadt));
    if !found {
        return None;
    }
    let port = pm_timer_from_fadt(&fadt)?;
    sample_pm_timer(port.port, port.mask)
}

/// Probe the loaded-image volume. Must run **before** ExitBootServices.
#[cfg(target_os = "uefi")]
pub fn probe() {
    use uefi::boot;
    use uefi::fs::FileSystem;
    use uefi::CString16;

    // Owned clock: calibrate TSC while boot services are still alive.
    // Always — RayNu-F's `now_100ns` and the guest UART line-rate pace
    // (Stage 46) both need it. ADR-025 prefers the host ACPI PM timer,
    // then this Stall window, then CPUID 15H / 16H. `stall_hz` stays on
    // the COM2 line as the cross-check.
    let t0 = crate::arch::cpu::rdtsc();
    boot::stall(TSC_CALIB_STALL_US as usize);
    let t1 = crate::arch::cpu::rdtsc();
    let stall_hz = tsc_hz_from_delta(t1.wrapping_sub(t0)).unwrap_or(0);
    let pmtmr_hz = calibrate_host_pm_timer().unwrap_or(0);
    let (hz, src) = read_tsc_choice(pmtmr_hz, stall_hz);
    if hz != 0 {
        TSC_HZ.store(hz, Ordering::Release);
    } else {
        crate::boot::serial::write_line(
            "boot: RayNu-F WARN tsc calibration implausible; clock falls back to 1 GHz",
        );
    }
    let mut line = [0u8; 96];
    let n = format_b9_tsc_line(hz, src, stall_hz, &mut line);
    if let Ok(s) = core::str::from_utf8(&line[..n]) {
        crate::boot::serial::write_line(s);
    }

    let image = boot::image_handle();
    let Ok(sfs) = boot::get_image_file_system(image) else {
        return;
    };
    let mut fs = FileSystem::new(sfs);
    let Ok(p) = CString16::try_from(RAYNU_F_FLAG_PATH) else {
        return;
    };
    // Presence alone is the signal; content may be empty.
    if fs.read(p.as_ref()).is_ok() {
        REQUESTED.store(true, Ordering::Release);
        crate::boot::serial::write_line(RAYNU_F_REQUESTED_MARKER);
    }
    if let Ok(p) = CString16::try_from(TWO_GUESTS_FLAG_PATH) {
        if fs.read(p.as_ref()).is_ok() {
            TWO_GUESTS.store(true, Ordering::Release);
            crate::boot::serial::write_line(TWO_GUESTS_REQUESTED_NOTE);
        }
    }
    let mut vcpus = 1u8;
    if let Ok(p) = CString16::try_from(VCPU4_FLAG_PATH) {
        if fs.read(p.as_ref()).is_ok() {
            vcpus = 4;
        }
    }
    if vcpus == 1 {
        if let Ok(p) = CString16::try_from(VCPU2_FLAG_PATH) {
            if fs.read(p.as_ref()).is_ok() {
                vcpus = 2;
            }
        }
    }
    if vcpus > 1 {
        LAB_VCPUS.store(vcpus, Ordering::Release);
        crate::boot::serial::write_line(if vcpus == 4 {
            LAB_VCPU4_NOTE
        } else {
            LAB_VCPU2_NOTE
        });
    }
    if let Ok(p) = CString16::try_from(ONECORE_FLAG_PATH) {
        if fs.read(p.as_ref()).is_ok() {
            HOST_ONECORE.store(true, Ordering::Release);
            crate::boot::serial::write_line(ONECORE_NOTE);
        }
    }
    if let Ok(p) = CString16::try_from(NOKICK_FLAG_PATH) {
        if fs.read(p.as_ref()).is_ok() {
            HOST_NOKICK.store(true, Ordering::Release);
            crate::boot::serial::write_line(NOKICK_NOTE);
        }
    }
    if let Ok(p) = CString16::try_from(PULSE_FLAG_PATH) {
        if fs.read(p.as_ref()).is_ok() {
            HOST_PULSE.store(true, Ordering::Release);
            crate::boot::serial::write_line(
                "boot: lab pulse requested (EFI/RayNu/pulse.txt; ADR-024; not ISO-INSTALL-OK)",
            );
        }
    }
}

#[cfg(not(target_os = "uefi"))]
pub fn probe() {}

#[cfg(test)]
mod tsc_hz_test {
    use super::*;

    #[test]
    fn stall_delta_stays_the_100ms_window() {
        assert_eq!(TSC_CALIB_STALL_US, 100_000);
        // 2.1 GHz over 100 ms is 210_000_000 ticks.
        assert_eq!(tsc_hz_from_delta(210_000_000), Some(2_100_000_000));
        assert_eq!(tsc_hz_from_delta(0), None);
        assert_eq!(tsc_hz_from_delta(1_000), None);
    }

    #[test]
    fn cpuid15_skylake_sp_crystal_is_2_1_ghz() {
        // Xeon Scalable signature 06_55H. EAX 0x00050654.
        assert_eq!(cpuid_family_model(0x0005_0654), (6, 0x55));
        assert_eq!(
            crystal_hz_when_ecx_zero(SKYLAKE_SP_FAMILY, SKYLAKE_SP_MODEL),
            Some(25_000_000)
        );
        // 25 MHz * 168 / 2 = 2.1 GHz. Silver 4110 ratio.
        let leaf = (2u32, 168, 0);
        assert_eq!(tsc_hz_from_cpuid15(2, 168, 0, 6, 0x55), Some(2_100_000_000));
        // Stall 1.5 GHz is more than 5% from 2.1 GHz, so the crystal remains.
        let (hz, src) = select_tsc_hz(0, Some(leaf), 2100, 6, 0x55, 1_500_000_000);
        assert_eq!(hz, 2_100_000_000);
        assert_eq!(src, TSC_SRC_CPUID15);
        // Leaf 16H absent: the crystal table still wins over an implausible Stall.
        let (hz, src) = select_tsc_hz(0, Some(leaf), 0, 6, 0x55, 1_800_000_000);
        assert_eq!((hz, src), (2_100_000_000, TSC_SRC_CPUID15));
        // Enumerated crystal, same ratio, model is not consulted.
        assert_eq!(
            tsc_hz_from_cpuid15(2, 168, 25_000_000, 6, 0x4e),
            Some(2_100_000_000)
        );
    }

    #[test]
    fn cpuid16_then_stall_when_leaf15_is_absent_or_disagrees() {
        // No 15H. Base 2100 MHz. Stall 1.9 GHz is outside 5%.
        let (hz, src) = select_tsc_hz(0, None, 2100, 6, 0x55, 1_900_000_000);
        assert_eq!((hz, src), (2_100_000_000, TSC_SRC_CPUID16));
        // 15H ratio is 2x the enumerated base: drop it, keep 16H.
        let (hz, src) = select_tsc_hz(0, Some((1, 168, 25_000_000)), 2100, 6, 0x55, 0);
        assert_eq!(hz, 2_100_000_000);
        assert_eq!(src, TSC_SRC_CPUID16);
        // Neither leaf. Stall in range.
        let (hz, src) = select_tsc_hz(0, None, 0, 6, 0x4e, 2_400_000_000);
        assert_eq!((hz, src), (2_400_000_000, TSC_SRC_STALL));
        // Nothing plausible.
        let (hz, src) = select_tsc_hz(0, Some((0, 0, 0)), 0, 6, 0x4e, 0);
        assert_eq!((hz, src), (0, TSC_SRC_STALL));
        // A non-Skylake part with ECX 0 does not invent a crystal.
        assert_eq!(tsc_hz_from_cpuid15(2, 168, 0, 6, 0x4e), None);
    }

    #[test]
    fn pmtmr_and_stall_beat_nominal_cpuid_within_five_percent() {
        // Silver 4110 nominal 2.100 GHz. Spread-spectrum TSC is 2.09567 GHz.
        let real = 2_095_670_000u64;
        let leaf = Some((2u32, 168, 0));
        let (hz, src) = select_tsc_hz(real, leaf, 2100, 6, 0x55, 1_500_000_000);
        assert_eq!((hz, src), (real, TSC_SRC_PMTMR));
        // No PM timer: the same Stall measurement still beats CPUID 15H.
        let (hz, src) = select_tsc_hz(0, leaf, 2100, 6, 0x55, real);
        assert_eq!((hz, src), (real, TSC_SRC_STALL));
        // PM timer implausible, Stall inside 5%: Stall wins.
        let (hz, src) = select_tsc_hz(1_000_000_000, leaf, 2100, 6, 0x55, real);
        assert_eq!((hz, src), (real, TSC_SRC_STALL));
        // Both measurements outside 5%: nominal CPUID 15H remains.
        let (hz, src) = select_tsc_hz(1_000_000_000, leaf, 2100, 6, 0x55, 1_500_000_000);
        assert_eq!((hz, src), (2_100_000_000, TSC_SRC_CPUID15));
    }

    #[test]
    fn fadt_pm_timer_port_width_and_gas() {
        fn fadt(len: usize, pm_blk: u32, pm_len: u8, flags: u32, x_port: Option<u16>) -> [u8; 276] {
            let mut b = [0u8; 276];
            b[0..4].copy_from_slice(b"FACP");
            b[4..8].copy_from_slice(&(len as u32).to_le_bytes());
            if len >= 80 {
                b[76..80].copy_from_slice(&pm_blk.to_le_bytes());
            }
            if len >= 92 {
                b[91] = pm_len;
            }
            if len >= 116 {
                b[112..116].copy_from_slice(&flags.to_le_bytes());
            }
            if let Some(port) = x_port {
                if len >= 220 {
                    b[208] = 1;
                    b[209] = 32;
                    b[212..220].copy_from_slice(&(u64::from(port)).to_le_bytes());
                }
            }
            b
        }
        let legacy = fadt(116, 0x808, 4, 0, None);
        assert_eq!(
            pm_timer_from_fadt(&legacy[..116]),
            Some(PmTimerPort {
                port: 0x808,
                mask: PM_TIMER_MASK_24,
            })
        );
        let wide = fadt(116, 0x808, 4, 1 << 8, None);
        assert_eq!(
            pm_timer_from_fadt(&wide[..116]),
            Some(PmTimerPort {
                port: 0x808,
                mask: PM_TIMER_MASK_32,
            })
        );
        let gas = fadt(244, 0x808, 4, 0, Some(0x408));
        assert_eq!(
            pm_timer_from_fadt(&gas[..244]),
            Some(PmTimerPort {
                port: 0x408,
                mask: PM_TIMER_MASK_24,
            })
        );
        // A non-I/O GAS is ignored. The legacy port remains.
        let mut mem = gas;
        mem[208] = 0;
        assert_eq!(pm_timer_from_fadt(&mem[..244]).unwrap().port, 0x808);
        let mut bad_len = legacy;
        bad_len[91] = 3;
        assert!(pm_timer_from_fadt(&bad_len[..116]).is_none());
        assert!(pm_timer_from_fadt(&legacy[..80]).is_none());
        let zero = fadt(116, 0, 4, 0, None);
        assert!(pm_timer_from_fadt(&zero[..116]).is_none());
    }

    #[test]
    fn pm_timer_delta_wraps_on_24_bits_and_scales_tsc() {
        let start = 0x00FF_FF00u32;
        let end = 0x0000_0100u32;
        assert_eq!(pm_timer_delta(start, end, PM_TIMER_MASK_24), 0x200);
        assert_eq!(
            pm_timer_delta(0, 0x0100_0000, PM_TIMER_MASK_32),
            0x0100_0000
        );
        assert_eq!(pm_timer_delta(0, 0x0100_0000, PM_TIMER_MASK_24), 0);
        // One exact second of a 2.09567 GHz TSC is one full PM-timer second.
        assert_eq!(
            tsc_hz_from_pm(2_095_670_000, ACPI_PM_HZ as u32),
            Some(2_095_670_000)
        );
        // 100 ms. Integer division of the tick product leaves a few hertz.
        let pm = PM_TIMER_CALIB_TICKS;
        let tsc = (u128::from(2_095_670_000u64) * u128::from(pm) / u128::from(ACPI_PM_HZ)) as u64;
        let got = tsc_hz_from_pm(tsc, pm).unwrap();
        assert!(got.abs_diff(2_095_670_000) <= 10, "{got}");
        // The same tick count read across a 24-bit wrap.
        let wrapped_end = start.wrapping_add(pm) & PM_TIMER_MASK_24;
        assert_eq!(pm_timer_delta(start, wrapped_end, PM_TIMER_MASK_24), pm);
        assert_eq!(
            tsc_hz_from_pm(tsc, pm_timer_delta(start, wrapped_end, PM_TIMER_MASK_24)).unwrap(),
            got
        );
        assert_eq!(tsc_hz_from_pm(tsc, 0), None);
    }

    #[test]
    fn b9_tsc_line_names_the_source_and_the_stall() {
        let mut buf = [0u8; 96];
        let n = format_b9_tsc_line(2_100_000_000, TSC_SRC_CPUID15, 2_099_000_000, &mut buf);
        let s = core::str::from_utf8(&buf[..n]).unwrap();
        assert_eq!(
            s,
            "boot: B9 tsc_hz=2100000000 src=cpuid15 stall_hz=2099000000 (ADR-025; not ISO-INSTALL-OK)"
        );
    }
}
