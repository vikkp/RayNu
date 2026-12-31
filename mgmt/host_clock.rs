//! ADR-021 D10. Host wall clock from one SNTP reply.
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002)
//!
//! The hypervisor has a TSC and no battery clock worth trusting. One UDP
//! query to a public NTP server sets a unix time. TLS puts that time in
//! the first four bytes of `server_random`. The next audit event prints
//! it once. An absent reply leaves the clock unset.
//!
//! The server is Cloudflare's anycast `162.159.200.123` (UDP/123). The
//! lab gateway is not assumed to be an NTP server.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Seconds between the NTP epoch (1900-01-01) and the Unix epoch.
pub const NTP_UNIX_OFFSET: u64 = 2_208_988_800;

/// Cloudflare time (time.cloudflare.com), so a blank DNS field still has
/// an address to query.
pub const NTP_SERVER: [u8; 4] = [162, 159, 200, 123];

const UNIX_MIN: u64 = 1_700_000_000;
const UNIX_MAX: u64 = 2_000_000_000;

static SYNCED: AtomicBool = AtomicBool::new(false);
static UNIX_AT: AtomicU64 = AtomicU64::new(0);
static TSC_AT: AtomicU64 = AtomicU64::new(0);
static STAMPED: AtomicBool = AtomicBool::new(false);
/// Pre-EBS UEFI RTC, as unix seconds, and the TSC that sampled it (ADR-025).
static RTC_SET: AtomicBool = AtomicBool::new(false);
static RTC_UNIX: AtomicU64 = AtomicU64::new(0);
static RTC_TSC: AtomicU64 = AtomicU64::new(0);

/// Client request. LI=0, VN=4, mode=3. Forty-eight bytes.
pub fn encode_request(buf: &mut [u8; 48]) {
    buf.fill(0);
    buf[0] = 0x23;
}

/// Unix seconds from a server reply. `None` when the packet is short, not
/// a server reply, stratum 0, or the time is outside 2023–2033.
pub fn decode_reply(buf: &[u8]) -> Option<u64> {
    if buf.len() < 48 {
        return None;
    }
    let mode = buf[0] & 0x07;
    let stratum = buf[1];
    if mode != 4 || stratum == 0 || stratum > 15 {
        return None;
    }
    let ntp = u32::from_be_bytes(buf[40..44].try_into().ok()?) as u64;
    let unix = ntp.checked_sub(NTP_UNIX_OFFSET)?;
    if (UNIX_MIN..=UNIX_MAX).contains(&unix) {
        Some(unix)
    } else {
        None
    }
}

/// One query plus two retries. A stale reply does not consume the clock.
pub const SNTP_MAX_SENDS: u32 = 3;

/// Remember `unix` as the time at `tsc` (ADR-025).
///
/// `tsc` is the sample that belongs with the unix time, not the TSC at
/// which a late packet happened to be parsed.
pub fn note_sync_at(unix: u64, tsc: u64) {
    if !(UNIX_MIN..=UNIX_MAX).contains(&unix) {
        return;
    }
    TSC_AT.store(tsc, Ordering::Release);
    UNIX_AT.store(unix, Ordering::Release);
    SYNCED.store(true, Ordering::Release);
}

/// Remember `unix` as the time at this TSC sample.
pub fn note_sync(unix: u64) {
    note_sync_at(unix, crate::arch::cpu::rdtsc());
}

/// True when a reply's TSC round trip is at most two seconds.
///
/// A packet that sat in the RX ring through autostart is longer than that
/// and must not replace the RTC anchor. `tsc_hz == 0` accepts nothing.
pub fn accept_sntp_rtt(rtt_tsc: u64, tsc_hz: u64) -> bool {
    if tsc_hz == 0 {
        return false;
    }
    rtt_tsc <= tsc_hz.saturating_mul(2)
}

/// TSC at the middle of the round trip. The unix time in the reply matches
/// that instant, not the send and not the recv.
pub fn sntp_midpoint_tsc(sent_tsc: u64, rtt_tsc: u64) -> u64 {
    sent_tsc.wrapping_add(rtt_tsc / 2)
}

/// Round-trip milliseconds, for the COM2 line.
pub fn sntp_rtt_ms(rtt_tsc: u64, tsc_hz: u64) -> u64 {
    if tsc_hz == 0 {
        return 0;
    }
    ((rtt_tsc as u128).saturating_mul(1000) / u128::from(tsc_hz)) as u64
}

/// True when this attempt has waited more than eight seconds with no reply.
pub fn sntp_attempt_timed_out(elapsed_tsc: u64, tsc_hz: u64) -> bool {
    if tsc_hz == 0 {
        return false;
    }
    elapsed_tsc > tsc_hz.saturating_mul(8)
}

pub fn synced() -> bool {
    SYNCED.load(Ordering::Acquire)
}

/// Unix seconds now, advanced by the TSC since [`note_sync`].
pub fn unix_now() -> Option<u64> {
    if !synced() {
        return None;
    }
    let unix = UNIX_AT.load(Ordering::Acquire);
    let then = TSC_AT.load(Ordering::Acquire);
    let hz = crate::boot::raynu_f_flag::tsc_hz();
    let hz = if hz < 1_000_000 { 2_100_000_000 } else { hz };
    let elapsed = crate::arch::cpu::rdtsc().wrapping_sub(then) / hz;
    Some(unix.saturating_add(elapsed))
}

/// Remember the pre-EBS UEFI RTC as the wall time at `tsc` (ADR-025).
pub fn note_rtc_boot(unix: u64, tsc: u64) {
    if unix == 0 {
        return;
    }
    RTC_TSC.store(tsc, Ordering::Release);
    RTC_UNIX.store(unix, Ordering::Release);
    RTC_SET.store(true, Ordering::Release);
}

pub fn rtc_boot_set() -> bool {
    RTC_SET.load(Ordering::Acquire)
}

/// Wall unix seconds. D10 SNTP when [`synced`], otherwise the RTC anchor
/// advanced by `(rdtsc - rtc_tsc) / tsc_hz`. `None` when neither is set.
pub fn wall_unix_now() -> Option<u64> {
    if let Some(unix) = unix_now() {
        return Some(unix);
    }
    if !rtc_boot_set() {
        return None;
    }
    let unix = RTC_UNIX.load(Ordering::Acquire);
    let then = RTC_TSC.load(Ordering::Acquire);
    let hz = crate::boot::raynu_f_flag::tsc_hz();
    if hz == 0 {
        return Some(unix);
    }
    let elapsed = crate::arch::cpu::rdtsc().wrapping_sub(then) / hz;
    Some(unix.saturating_add(elapsed))
}

/// Gregorian leap year.
pub fn is_leap_year(year: i32) -> bool {
    let y = year;
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn month_days(year: i32, month: u32) -> Option<u32> {
    Some(match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => return None,
    })
}

/// Days since 1970-01-01. Howard Hinnant's `days_from_civil`.
pub fn days_from_civil(y: i32, m: u32, d: u32) -> Option<i64> {
    let dim = month_days(y, m)?;
    if d == 0 || d > dim {
        return None;
    }
    let y_i = i64::from(y) - if m <= 2 { 1 } else { 0 };
    let era = if y_i >= 0 { y_i } else { y_i - 399 } / 400;
    let yoe = (y_i - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * u64::from(mp) + 2) / 5 + u64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe as i64 - 719468)
}

/// `(year, month, day)` from days since 1970-01-01.
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

/// `(year, month, day, hour, minute, second)` in UTC.
pub fn civil_from_unix(unix: u64) -> (i32, u32, u32, u32, u32, u32) {
    let days = (unix / 86_400) as i64;
    let rem = (unix % 86_400) as u32;
    let (y, m, d) = civil_from_days(days);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    (y, m, d, hour, minute, second)
}

/// Unix seconds from a civil time.
///
/// `tz_minutes_west` is UEFI `EFI_TIME.TimeZone` (UEFI Spec §8.3): minutes
/// the local time is west of UTC. Central (UTC−6) is `+360`. `None` means
/// the fields are already UTC. `Local = UTC − TimeZone`, so
/// `UTC = local + TimeZone`.
pub fn unix_from_civil(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    tz_minutes_west: Option<i16>,
) -> Option<u64> {
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    if days < 0 {
        return None;
    }
    let local = (days as u64)
        .saturating_mul(86_400)
        .saturating_add(u64::from(hour) * 3600)
        .saturating_add(u64::from(minute) * 60)
        .saturating_add(u64::from(second));
    let offset = i64::from(tz_minutes_west.unwrap_or(0)) * 60;
    let utc = (local as i64).checked_add(offset)?;
    if utc < 0 {
        None
    } else {
        Some(utc as u64)
    }
}

/// Pre-EBS: sample `GetTime` and print the unix anchor (ADR-025).
#[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
pub fn capture_rtc_pre_ebs() {
    crate::mgmt::guest_quota::note_host_boot();
    let Ok(t) = uefi::runtime::get_time() else {
        return;
    };
    let Some(unix) = unix_from_civil(
        i32::from(t.year()),
        u32::from(t.month()),
        u32::from(t.day()),
        u32::from(t.hour()),
        u32::from(t.minute()),
        u32::from(t.second()),
        t.time_zone(),
    ) else {
        return;
    };
    note_rtc_boot(unix, crate::arch::cpu::rdtsc());
    crate::boot::serial::write_str("boot: B9 host rtc unix=");
    let mut buf = [0u8; 20];
    let n = fmt_u64(unix, &mut buf);
    crate::boot::serial::write_str(core::str::from_utf8(&buf[..n]).unwrap_or("0"));
    crate::boot::serial::write_line(" (ADR-025; not ISO-INSTALL-OK)");
}

/// Write the synced unix time into the TLS `gmt_unix_time` slot.
/// Unsynced leaves `random` alone.
pub fn stamp_server_random(random: &mut [u8; 32]) {
    let Some(unix) = unix_now() else {
        return;
    };
    random[..4].copy_from_slice(&(unix as u32).to_be_bytes());
}

/// First audit event after a sync prints the unix time once.
pub fn audit_stamp_once() {
    if !synced() || STAMPED.swap(true, Ordering::AcqRel) {
        return;
    }
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        use crate::boot::serial;
        serial::write_str_nowait("boot: D10 audit unix=");
        let mut buf = [0u8; 20];
        let n = fmt_u64(unix_now().unwrap_or(0), &mut buf);
        serial::write_str_nowait(core::str::from_utf8(&buf[..n]).unwrap_or("0"));
        serial::write_line_nowait("");
    }
}

pub fn fmt_u64(mut v: u64, buf: &mut [u8; 20]) -> usize {
    if v == 0 {
        buf[0] = b'0';
        return 1;
    }
    let mut i = 20;
    while v > 0 {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    let n = 20 - i;
    buf.copy_within(i..20, 0);
    n
}

/// `{"ok":true,"synced":false}` or the unix time the page shows.
pub fn status_json(buf: &mut [u8]) -> usize {
    if unix_now().is_none() {
        let text = b"{\"ok\":true,\"synced\":false}";
        let n = text.len().min(buf.len());
        buf[..n].copy_from_slice(&text[..n]);
        return n;
    }
    let unix = unix_now().unwrap_or(0);
    let mut tmp = [0u8; 20];
    let digits = fmt_u64(unix, &mut tmp);
    let prefix = b"{\"ok\":true,\"synced\":true,\"unix\":";
    let mut n = 0;
    for b in prefix {
        if n >= buf.len() {
            return n;
        }
        buf[n] = *b;
        n += 1;
    }
    for b in &tmp[..digits] {
        if n >= buf.len() {
            return n;
        }
        buf[n] = *b;
        n += 1;
    }
    if n < buf.len() {
        buf[n] = b'}';
        n += 1;
    }
    n
}

/// Host package: the codec, the TLS slot, and the page are in tree.
/// Host tests do not send a UDP packet and do not mark the row lived.
pub fn prop_host_clock() -> bool {
    let listen = include_str!("host_nic_listen.rs");
    let tls = include_str!("tls12.rs");
    let html = include_str!("../assets/webui.html");
    let http = include_str!("http.rs");
    listen.contains("boot: D10 ntp ")
        && listen.contains("162.159.200.123")
        && listen.contains("d10_ntp_tick")
        && tls.contains("stamp_server_random")
        && html.contains("id=\"host-clock\"")
        && html.contains("function paintClock")
        && html.contains("/host/overview")
        && http.contains("/host/clock")
}

#[cfg(test)]
pub fn clear_for_test() {
    SYNCED.store(false, Ordering::Release);
    STAMPED.store(false, Ordering::Release);
    UNIX_AT.store(0, Ordering::Release);
    TSC_AT.store(0, Ordering::Release);
    RTC_SET.store(false, Ordering::Release);
    RTC_UNIX.store(0, Ordering::Release);
    RTC_TSC.store(0, Ordering::Release);
}

#[cfg(test)]
mod host_clock_test {
    use super::*;

    fn reply(ntp_secs: u32, mode: u8, stratum: u8) -> [u8; 48] {
        let mut buf = [0u8; 48];
        buf[0] = mode;
        buf[1] = stratum;
        buf[40..44].copy_from_slice(&ntp_secs.to_be_bytes());
        buf
    }

    #[test]
    fn a_server_reply_becomes_unix_time_and_stamps_tls() {
        let _ = clear_for_test();
        let mut req = [0u8; 48];
        encode_request(&mut req);
        assert_eq!(req[0], 0x23);
        assert!(decode_reply(&req).is_none());
        let unix = 1_793_404_800u64;
        let ntp = (unix + NTP_UNIX_OFFSET) as u32;
        assert_eq!(decode_reply(&reply(ntp, 4, 3)), Some(unix));
        assert!(
            decode_reply(&reply(ntp, 3, 3)).is_none(),
            "a request is not a reply"
        );
        assert!(decode_reply(&reply(ntp, 4, 0)).is_none());
        assert!(decode_reply(&reply(100, 4, 1)).is_none());
        note_sync(unix);
        assert!(synced());
        let now = unix_now().unwrap();
        assert!(now >= unix && now < unix + 5, "now={now}");
        let mut random = [0x11u8; 32];
        stamp_server_random(&mut random);
        assert_eq!(&random[..4], &(now as u32).to_be_bytes());
        assert_eq!(random[4], 0x11);
        let mut json = [0u8; 64];
        let n = status_json(&mut json);
        let text = core::str::from_utf8(&json[..n]).unwrap();
        assert!(text.contains("\"synced\":true"), "{text}");
        assert!(prop_host_clock());
        clear_for_test();
        let mut random = [0x22u8; 32];
        stamp_server_random(&mut random);
        assert_eq!(random[0], 0x22);
    }

    #[test]
    fn civil_unix_round_trips_leap_days() {
        assert!(is_leap_year(2024));
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(1900));
        assert!(!is_leap_year(2026));
        assert_eq!(
            days_from_civil(1900, 3, 1).unwrap() - days_from_civil(1900, 2, 28).unwrap(),
            1,
            "1900 is not a leap year"
        );
        for (y, m, d, h, min, s) in [
            (1970, 1, 1, 0, 0, 0),
            (2000, 2, 29, 0, 0, 0),
            (2000, 3, 1, 0, 0, 0),
            (2024, 2, 28, 23, 59, 59),
            (2024, 2, 29, 12, 0, 0),
            (2024, 3, 1, 0, 0, 0),
            (2026, 12, 5, 15, 51, 0),
        ] {
            let unix = unix_from_civil(y, m, d, h, min, s, Some(0)).unwrap();
            assert_eq!(civil_from_unix(unix), (y, m, d, h, min, s), "{y}-{m}-{d}");
            let back = unix_from_civil(y, m, d, h, min, s, None).unwrap();
            assert_eq!(back, unix);
        }
        // 2024-02-29 plus one day is 2024-03-01.
        let leap = unix_from_civil(2024, 2, 29, 0, 0, 0, Some(0)).unwrap();
        assert_eq!(civil_from_unix(leap + 86_400), (2024, 3, 1, 0, 0, 0));
        // UEFI TimeZone is minutes west of UTC. Central (UTC−6) is +360.
        let local = unix_from_civil(2026, 12, 5, 9, 51, 0, Some(360)).unwrap();
        let utc = unix_from_civil(2026, 12, 5, 15, 51, 0, Some(0)).unwrap();
        assert_eq!(local, utc);
        assert!(days_from_civil(2024, 2, 30).is_none());
        assert!(unix_from_civil(1969, 12, 31, 0, 0, 0, Some(0)).is_none());
    }

    #[test]
    fn wall_unix_prefers_sntp_then_the_rtc_anchor() {
        clear_for_test();
        assert!(wall_unix_now().is_none());
        let anchor = 1_700_000_100u64;
        let tsc = crate::arch::cpu::rdtsc();
        note_rtc_boot(anchor, tsc);
        crate::boot::raynu_f_flag::force_tsc_hz_for_test(2_100_000_000);
        let wall = wall_unix_now().unwrap();
        assert!(wall >= anchor && wall < anchor + 5, "wall={wall}");
        assert!(!synced());
        assert!(
            unix_now().is_none(),
            "D10 unix_now stays unset without SNTP"
        );
        let sntp = 1_793_404_800u64;
        note_sync(sntp);
        let now = wall_unix_now().unwrap();
        assert!(now >= sntp && now < sntp + 5, "sntp wins, now={now}");
        assert_eq!(now, unix_now().unwrap());
        clear_for_test();
        crate::boot::raynu_f_flag::force_tsc_hz_for_test(0);
        assert!(wall_unix_now().is_none());
    }

    #[test]
    fn sntp_rtt_rejects_a_stale_reply_and_stamps_the_midpoint() {
        let hz = 2_100_000_000u64;
        let ms15 = hz * 15 / 1000;
        assert!(accept_sntp_rtt(ms15, hz));
        assert!(accept_sntp_rtt(hz * 2, hz));
        assert!(!accept_sntp_rtt(hz * 2 + 1, hz));
        assert!(
            !accept_sntp_rtt(hz * 20, hz),
            "a reply held through autostart"
        );
        assert!(!accept_sntp_rtt(1, 0));
        assert_eq!(sntp_rtt_ms(hz * 20, hz), 20_000);
        assert_eq!(sntp_rtt_ms(ms15, hz), 15);
        assert_eq!(sntp_midpoint_tsc(1_000, 100), 1_050);
        assert_eq!(sntp_midpoint_tsc(u64::MAX - 10, 40), 9);
        assert!(!sntp_attempt_timed_out(hz * 8, hz));
        assert!(sntp_attempt_timed_out(hz * 8 + 1, hz));
        assert!(!sntp_attempt_timed_out(hz * 8 + 1, 0));
        assert_eq!(SNTP_MAX_SENDS, 3);
    }
}
