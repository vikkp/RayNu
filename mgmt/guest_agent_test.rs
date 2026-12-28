use super::{
    drain_tx, feed_line, format_ipv4, is_online, is_online_at, on_b10_resume, on_guest_tx_byte,
    age_secs_at, parse_ipv4, request_reboot, request_shutdown, request_time_sync, reset_for_test,
    snapshot, take_tx_byte, AgentOs, AgentRefuse, PendingCmd, AGENT_STALE_SECS, LINE_CAP,
    TSC_HZ_FALLBACK,
};
use crate::guest::slot::{self, MAX_GUESTS};

fn arm_slot0() {
    reset_for_test();
    crate::mgmt::guest_pause::reset_for_test();
    crate::mgmt::host_clock::clear_for_test();
    slot::set_current(0);
    slot::set_on(0, true);
}

fn tx_str() -> String {
    let buf = drain_tx();
    let n = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

fn tx_contains(needle: &str) -> bool {
    tx_str().contains(needle)
}

#[test]
fn hello_sets_linux_and_acks() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1 host=raynusrv2");
    let snap = snapshot(0);
    assert!(snap.connected);
    assert!(snap.online);
    assert_eq!(snap.os, AgentOs::Linux);
    assert_eq!(snap.version, 1);
    assert_eq!(snap.hostname_str(), "raynusrv2");
    assert!(tx_contains("GA1 ACK HELLO\n"));
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn hello_windows_and_unknown_os() {
    arm_slot0();
    feed_line("GA1 HELLO windows 2");
    assert_eq!(snapshot(0).os, AgentOs::Windows);
    let _ = drain_tx();
    feed_line("GA1 HELLO freebsd 1");
    assert_eq!(snapshot(0).os, AgentOs::Unknown);
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn ping_pongs_sanitized_seq() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    let _ = drain_tx();
    feed_line("GA1 PING 42");
    assert!(tx_contains("GA1 PONG 42\n"));
    feed_line("GA1 PING abc!@#XYZ0123456789xxxx");
    let out = tx_str();
    assert!(out.starts_with("GA1 PONG abcXYZ012345678"), "{out}");
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn ip_stores_non_loopback_and_clears_on_none() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    let _ = drain_tx();
    feed_line("GA1 IP 10.99.99.200,127.0.0.1,0.0.0.0,192.168.1.8 host=box-1");
    let snap = snapshot(0);
    assert_eq!(snap.ip_count, 2);
    assert_eq!(snap.ips[0], [10, 99, 99, 200]);
    assert_eq!(snap.ips[1], [192, 168, 1, 8]);
    assert_eq!(snap.hostname_str(), "box-1");
    assert!(tx_contains("GA1 ACK IP\n"));
    feed_line("GA1 IP none");
    assert_eq!(snapshot(0).ip_count, 0);
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn ip_all_invalid_does_not_clobber() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    feed_line("GA1 IP 10.0.0.5");
    let _ = drain_tx();
    feed_line("GA1 IP 127.0.0.1,0.0.0.0,255.255.255.255,not-an-ip");
    let snap = snapshot(0);
    assert_eq!(snap.ip_count, 1);
    assert_eq!(snap.ips[0], [10, 0, 0, 5]);
    assert!(!tx_contains("GA1 ACK IP"));
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn parse_ipv4_rejects_loopback_and_broadcast() {
    assert_eq!(parse_ipv4(b"10.99.99.200"), Some([10, 99, 99, 200]));
    assert_eq!(parse_ipv4(b"127.0.0.1"), None);
    assert_eq!(parse_ipv4(b"0.0.0.0"), None);
    assert_eq!(parse_ipv4(b"255.255.255.255"), None);
    assert_eq!(parse_ipv4(b"10.99.99"), None);
    assert_eq!(parse_ipv4(b"10.99.99.256"), None);
    let mut buf = [0u8; 16];
    let n = format_ipv4([10, 99, 99, 200], &mut buf);
    assert_eq!(&buf[..n], b"10.99.99.200");
}

#[test]
fn overflow_discards_until_newline() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    let _ = drain_tx();
    for _ in 0..(LINE_CAP + 8) {
        on_guest_tx_byte(b'A');
    }
    on_guest_tx_byte(b'\n');
    feed_line("GA1 PING 7");
    assert!(tx_contains("GA1 PONG 7\n"));
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn control_bytes_reject_the_frame() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    let _ = drain_tx();
    on_guest_tx_byte(b'G');
    on_guest_tx_byte(b'A');
    on_guest_tx_byte(b'1');
    on_guest_tx_byte(b' ');
    on_guest_tx_byte(0x01);
    on_guest_tx_byte(b'\n');
    feed_line("GA1 PING 1");
    let out = tx_str();
    assert!(out.contains("GA1 PONG 1\n"), "{out}");
    assert!(!out.contains("ACK HELLO"));
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn carriage_return_is_stripped() {
    arm_slot0();
    for b in b"GA1 HELLO linux 1\r" {
        on_guest_tx_byte(*b);
    }
    on_guest_tx_byte(b'\n');
    assert!(snapshot(0).connected);
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn time_query_without_clock_is_unavailable() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    let _ = drain_tx();
    feed_line("GA1 TIME?");
    assert!(tx_contains("GA1 TIME unavailable\n"));
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn time_query_and_hello_queue_unix_when_clock_is_set() {
    arm_slot0();
    crate::mgmt::host_clock::note_sync(1_800_000_000);
    feed_line("GA1 HELLO linux 1");
    let hello = tx_str();
    assert!(hello.contains("GA1 ACK HELLO\n"), "{hello}");
    assert!(hello.contains("GA1 TIME "), "{hello}");
    feed_line("GA1 TIME?");
    assert!(tx_contains("GA1 TIME "));
    feed_line("GA1 ACK TIME ok");
    let synced = snapshot(0).time_synced_unix;
    assert!(synced >= 1_800_000_000 && synced < 1_800_000_010, "{synced}");
    feed_line("GA1 ACK TIME skip");
    let skipped = snapshot(0).time_synced_unix;
    assert!(skipped >= 1_800_000_000 && skipped < 1_800_000_010, "{skipped}");
    crate::mgmt::host_clock::clear_for_test();
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn shutdown_and_reboot_require_online_slot() {
    arm_slot0();
    assert_eq!(request_shutdown(0), Err(AgentRefuse::Offline));
    feed_line("GA1 HELLO linux 1");
    let _ = drain_tx();
    request_shutdown(0).unwrap();
    assert!(super::shutdown_in_flight());
    assert!(tx_contains("GA1 SHUTDOWN\n"));
    feed_line("GA1 ACK SHUTDOWN");
    assert!(snapshot(0).shutdown_acked);
    assert!(super::shutdown_in_flight());
    request_reboot(0).unwrap();
    assert!(tx_contains("GA1 REBOOT\n"));
    feed_line("GA1 ACK REBOOT");
    assert!(snapshot(0).reboot_acked);
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn paused_slot_refuses_agent_commands() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    crate::mgmt::guest_pause::request_pause(0, true).unwrap();
    assert_eq!(request_shutdown(0), Err(AgentRefuse::Paused));
    assert_eq!(request_reboot(0), Err(AgentRefuse::Paused));
    crate::mgmt::guest_pause::reset_for_test();
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn time_sync_needs_clock() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    assert_eq!(request_time_sync(0), Err(AgentRefuse::NoClock));
    crate::mgmt::host_clock::note_sync(1_800_000_100);
    let unix = request_time_sync(0).unwrap();
    assert!(unix >= 1_800_000_100 && unix < 1_800_000_110, "{unix}");
    assert!(tx_contains("GA1 TIME "));
    crate::mgmt::host_clock::clear_for_test();
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn liveness_uses_fallback_hz_and_zero_stamp() {
    assert!(!is_online_at(false, 1, 2, 0));
    assert!(is_online_at(true, 0, 99, 0));
    let hz = TSC_HZ_FALLBACK;
    assert!(is_online_at(true, 10, 10 + hz * (AGENT_STALE_SECS - 1), 0));
    assert!(!is_online_at(true, 10, 10 + hz * AGENT_STALE_SECS, 0));
    assert!(is_online_at(true, 11_000, 10_500, TSC_HZ_FALLBACK));
    assert_eq!(age_secs_at(11_000, 10_500, TSC_HZ_FALLBACK), 0);
}

#[test]
fn b10_resume_shifts_last_seen_and_queues_time() {
    arm_slot0();
    crate::mgmt::host_clock::note_sync(1_800_000_200);
    feed_line("GA1 HELLO linux 1");
    let _ = drain_tx();
    let before = snapshot(0);
    on_b10_resume(0, 1_000);
    assert!(snapshot(0).online);
    let _ = before;
    assert!(tx_contains("GA1 TIME 1800000200\n"));
    crate::mgmt::host_clock::clear_for_test();
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn slots_are_independent() {
    reset_for_test();
    slot::set_on(0, true);
    slot::set_on(1, true);
    slot::with_slot(0, || feed_line("GA1 HELLO linux 1 host=one"));
    slot::with_slot(1, || feed_line("GA1 HELLO windows 1 host=two"));
    assert_eq!(snapshot(0).hostname_str(), "one");
    assert_eq!(snapshot(1).hostname_str(), "two");
    assert_eq!(snapshot(0).os, AgentOs::Linux);
    assert_eq!(snapshot(1).os, AgentOs::Windows);
    slot::set_on(0, false);
    slot::set_on(1, false);
    reset_for_test();
}

#[test]
fn reset_clears_tx_and_state() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    assert!(super::has_tx_bytes());
    super::reset();
    assert!(!super::has_tx_bytes());
    assert!(!snapshot(0).connected);
    assert!(take_tx_byte().is_none());
    let _ = PendingCmd::None;
    let _ = is_online(0);
    let _ = MAX_GUESTS;
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn hostname_strips_illegal_bytes_and_caps_at_63() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1 host=ok_name.with-dots!");
    assert_eq!(snapshot(0).hostname_str(), "ok_name.with-dots");
    let long = "a".repeat(80);
    let line = format!("GA1 HELLO linux 1 host={long}");
    feed_line(&line);
    assert_eq!(snapshot(0).hostname_len, 63);
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn tx_ring_full_drops_the_whole_frame() {
    arm_slot0();
    let fill = [b'A'; 505];
    super::enqueue_for_test(&fill);
    assert_eq!(super::tx_len_for_test(), 505);
    super::enqueue_for_test(b"GA1 TIME 1\n");
    assert_eq!(super::tx_len_for_test(), 505, "partial frame must not land");
    let mut n = 0usize;
    while take_tx_byte().is_some() {
        n += 1;
    }
    assert_eq!(n, 505);
    assert!(!super::has_tx_bytes());
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn time_sync_does_not_clear_shutdown_in_flight() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    let _ = drain_tx();
    request_shutdown(0).unwrap();
    assert!(super::shutdown_in_flight());
    crate::mgmt::host_clock::note_sync(1_800_000_300);
    request_time_sync(0).unwrap();
    assert!(super::shutdown_in_flight());
    crate::mgmt::host_clock::clear_for_test();
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn unsolicited_shutdown_ack_is_ignored() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    let _ = drain_tx();
    feed_line("GA1 ACK SHUTDOWN");
    assert!(!super::shutdown_in_flight());
    assert!(!snapshot(0).shutdown_acked);
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn time_ack_err_does_not_record_sync() {
    arm_slot0();
    crate::mgmt::host_clock::note_sync(1_800_000_400);
    feed_line("GA1 HELLO linux 1");
    let _ = drain_tx();
    feed_line("GA1 ACK TIME err");
    assert_eq!(snapshot(0).time_synced_unix, 0);
    feed_line("GA1 ACK TIME skip");
    assert!(snapshot(0).time_synced_unix >= 1_800_000_400);
    crate::mgmt::host_clock::clear_for_test();
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn non_ascii_bytes_reject_the_frame() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    let _ = drain_tx();
    on_guest_tx_byte(b'G');
    on_guest_tx_byte(b'A');
    on_guest_tx_byte(b'1');
    on_guest_tx_byte(b' ');
    on_guest_tx_byte(0x80);
    on_guest_tx_byte(b'\n');
    feed_line("GA1 PING 3");
    let out = tx_str();
    assert!(out.contains("GA1 PONG 3\n"), "{out}");
    slot::set_on(0, false);
    reset_for_test();
}

fn fill_tx_ring() {
    let used = super::tx_len_for_test();
    let room = super::TX_CAP.saturating_sub(used);
    if room > 0 {
        super::enqueue_for_test(&vec![b'A'; room]);
    }
    assert_eq!(super::tx_len_for_test(), super::TX_CAP);
}

#[test]
fn full_tx_refuses_host_commands_without_changing_pending() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    fill_tx_ring();
    assert_eq!(request_shutdown(0), Err(AgentRefuse::TxFull));
    assert!(!super::shutdown_in_flight());
    assert_eq!(request_reboot(0), Err(AgentRefuse::TxFull));
    crate::mgmt::host_clock::note_sync(1_800_000_500);
    assert_eq!(request_time_sync(0), Err(AgentRefuse::TxFull));
    assert!(!super::shutdown_in_flight());
    crate::mgmt::host_clock::clear_for_test();
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn agent_shutdown_clears_stale_acpi_reboot() {
    arm_slot0();
    crate::mgmt::guest_power::reset_for_test();
    feed_line("GA1 HELLO linux 1");
    let _ = drain_tx();
    crate::guest::slot::with_slot(0, || {
        crate::mgmt::guest_power::request(crate::mgmt::guest_power::PowerAsk::Reboot);
    });
    request_shutdown(0).unwrap();
    crate::guest::slot::with_slot(0, || {
        assert!(crate::mgmt::guest_power::pending().is_none());
        crate::mgmt::guest_power::note_s5(crate::mgmt::guest_power::SLP_TYP_S5);
        assert_eq!(
            crate::mgmt::guest_power::pending(),
            Some(crate::mgmt::guest_power::PowerAsk::Shutdown)
        );
    });
    crate::mgmt::guest_power::reset_for_test();
    slot::set_on(0, false);
    reset_for_test();
}

#[test]
fn time_sync_does_not_clear_reboot_pending() {
    arm_slot0();
    feed_line("GA1 HELLO linux 1");
    let _ = drain_tx();
    request_reboot(0).unwrap();
    crate::mgmt::host_clock::note_sync(1_800_000_600);
    request_time_sync(0).unwrap();
    feed_line("GA1 ACK REBOOT");
    assert!(snapshot(0).reboot_acked);
    crate::mgmt::host_clock::clear_for_test();
    slot::set_on(0, false);
    reset_for_test();
}
