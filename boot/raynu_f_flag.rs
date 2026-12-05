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
pub const TSC_CALIB_STALL_US: u64 = 10_000;
/// Reject calibrations outside [200 MHz, 10 GHz] — a bad firmware Stall.
pub const TSC_HZ_MIN: u64 = 200_000_000;
pub const TSC_HZ_MAX: u64 = 10_000_000_000;

/// RayNu-F's clock rate (TSC Hz), or 0 if never calibrated.
#[inline]
pub fn tsc_hz() -> u64 {
    TSC_HZ.load(Ordering::Acquire)
}

/// Derive Hz from a TSC delta over `TSC_CALIB_STALL_US`; `None` if implausible.
pub fn tsc_hz_from_delta(delta: u64) -> Option<u64> {
    let hz = delta.saturating_mul(1_000_000 / TSC_CALIB_STALL_US);
    if (TSC_HZ_MIN..=TSC_HZ_MAX).contains(&hz) {
        Some(hz)
    } else {
        None
    }
}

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

/// Pick the TSC rate (ADR-025).
///
/// `leaf15` is `(EAX, EBX, ECX)` of CPUID 15H, or `None` when the leaf is
/// absent. `leaf16_base_mhz` is CPUID 16H EAX, or 0. `stall_hz` is
/// [`tsc_hz_from_delta`] or 0. The leaf 15H rate is kept when leaf 16H is
/// absent or the two agree within 5%.
pub fn select_tsc_hz(
    leaf15: Option<(u32, u32, u32)>,
    leaf16_base_mhz: u32,
    family: u8,
    model: u8,
    stall_hz: u64,
) -> (u64, &'static str) {
    let from16 = tsc_hz_from_cpuid16(leaf16_base_mhz);
    if let Some((eax, ebx, ecx)) = leaf15 {
        if let Some(hz) = tsc_hz_from_cpuid15(eax, ebx, ecx, family, model) {
            let ok = match from16 {
                Some(base) => tsc_hz_near(hz, base),
                None => true,
            };
            if ok {
                return (hz, TSC_SRC_CPUID15);
            }
        }
    }
    if let Some(hz) = from16 {
        return (hz, TSC_SRC_CPUID16);
    }
    if (TSC_HZ_MIN..=TSC_HZ_MAX).contains(&stall_hz) {
        return (stall_hz, TSC_SRC_STALL);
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

/// CPUID 15H, else 16H, else the Stall measurement (ADR-025).
#[cfg(target_os = "uefi")]
fn read_tsc_choice(stall_hz: u64) -> (u64, &'static str) {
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
        select_tsc_hz(leaf15, leaf16, family, model, stall_hz)
    }
}

/// Probe the loaded-image volume. Must run **before** ExitBootServices.
#[cfg(target_os = "uefi")]
pub fn probe() {
    use uefi::boot;
    use uefi::fs::FileSystem;
    use uefi::CString16;

    // Owned clock: calibrate TSC while boot services are still alive.
    // Always — RayNu-F's `now_100ns` and the guest UART line-rate pace
    // (Stage 46) both need it. ADR-025 prefers CPUID 15H / 16H and keeps
    // the Stall window as the cross-check and the last resort.
    let t0 = crate::arch::cpu::rdtsc();
    boot::stall(TSC_CALIB_STALL_US as usize);
    let t1 = crate::arch::cpu::rdtsc();
    let stall_hz = tsc_hz_from_delta(t1.wrapping_sub(t0)).unwrap_or(0);
    let (hz, src) = read_tsc_choice(stall_hz);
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
    fn stall_delta_stays_the_10ms_window() {
        assert_eq!(TSC_CALIB_STALL_US, 10_000);
        // 2.1 GHz over 10 ms is 21_000_000 ticks. Scale is 100.
        assert_eq!(tsc_hz_from_delta(21_000_000), Some(2_100_000_000));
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
        assert_eq!(
            tsc_hz_from_cpuid15(2, 168, 0, 6, 0x55),
            Some(2_100_000_000)
        );
        let (hz, src) = select_tsc_hz(Some(leaf), 2100, 6, 0x55, 2_000_000_000);
        assert_eq!(hz, 2_100_000_000);
        assert_eq!(src, TSC_SRC_CPUID15);
        // Leaf 16H absent: the crystal table still wins.
        let (hz, src) = select_tsc_hz(Some(leaf), 0, 6, 0x55, 1_800_000_000);
        assert_eq!((hz, src), (2_100_000_000, TSC_SRC_CPUID15));
        // Enumerated crystal, same ratio, model is not consulted.
        assert_eq!(
            tsc_hz_from_cpuid15(2, 168, 25_000_000, 6, 0x4e),
            Some(2_100_000_000)
        );
    }

    #[test]
    fn cpuid16_then_stall_when_leaf15_is_absent_or_disagrees() {
        // No 15H. Base 2100 MHz.
        let (hz, src) = select_tsc_hz(None, 2100, 6, 0x55, 1_900_000_000);
        assert_eq!((hz, src), (2_100_000_000, TSC_SRC_CPUID16));
        // 15H ratio is 2x the enumerated base: drop it, keep 16H.
        let (hz, src) = select_tsc_hz(Some((1, 168, 25_000_000)), 2100, 6, 0x55, 0);
        assert_eq!(hz, 2_100_000_000);
        assert_eq!(src, TSC_SRC_CPUID16);
        // Neither leaf. Stall in range.
        let (hz, src) = select_tsc_hz(None, 0, 6, 0x4e, 2_400_000_000);
        assert_eq!((hz, src), (2_400_000_000, TSC_SRC_STALL));
        // Nothing plausible.
        let (hz, src) = select_tsc_hz(Some((0, 0, 0)), 0, 6, 0x4e, 0);
        assert_eq!((hz, src), (0, TSC_SRC_STALL));
        // A non-Skylake part with ECX 0 does not invent a crystal.
        assert_eq!(tsc_hz_from_cpuid15(2, 168, 0, 6, 0x4e), None);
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
