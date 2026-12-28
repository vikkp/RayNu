//! B11 guest agent: IP report, time sync, clean shutdown without ACPI.
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002 / ADR-021 / ADR-026 §12)
//! VERIFICATION: L1 (host tests on the framed protocol and per-slot state)
//!
//! Virtual COM2 (`0x2F8`, IRQ 3) carries a `GA1` ASCII line protocol.
//! Linux and Windows already have a 16550 driver, so the guest needs no
//! extra virtio or `virtio-win` package. COM2 THR bytes never go to host
//! SOL, `emit_guest_uart_byte`, or `/logs/guest`.

use crate::guest::slot::{self, PerGuest, MAX_GUESTS};
use crate::per_guest;
use core::sync::atomic::{AtomicBool, Ordering};

/// Longest accepted `GA1` line, not counting the terminating `\n`.
pub const LINE_CAP: usize = 256;
/// Host-to-guest COM2 ring. Drained into the 16-byte 16550 RX FIFO.
pub const TX_CAP: usize = 512;
/// Agent is stale after this many seconds without a guest frame.
pub const AGENT_STALE_SECS: u64 = 45;
/// Host-test / uncalibrated TSC fallback (same 2.1 GHz as UART pacing).
pub const TSC_HZ_FALLBACK: u64 = 2_100_000_000;
const HOST_CAP: usize = 64;
const IP_CAP: usize = 4;
const SEQ_CAP: usize = 16;

/// Guest OS reported in `GA1 HELLO`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentOs {
    Unknown,
    Linux,
    Windows,
}

impl AgentOs {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentOs::Linux => "linux",
            AgentOs::Windows => "windows",
            AgentOs::Unknown => "unknown",
        }
    }
}

/// Host command waiting on the guest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingCmd {
    None,
    Shutdown,
    Reboot,
    TimeSync,
}

/// Why a host request does not proceed. HTTP maps these onto 409 bodies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentRefuse {
    Idle,
    Offline,
    Paused,
    NoClock,
    TxFull,
}

/// Snapshot for REST / catalog JSON. Hostname and IPs are copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentSnapshot {
    pub online: bool,
    pub connected: bool,
    pub os: AgentOs,
    pub version: u16,
    pub hostname: [u8; HOST_CAP],
    pub hostname_len: u8,
    pub ips: [[u8; 4]; IP_CAP],
    pub ip_count: u8,
    pub age_s: u64,
    pub time_synced_unix: u64,
    pub rx_frames: u32,
    pub tx_frames: u32,
    pub shutdown_acked: bool,
    pub reboot_acked: bool,
}

impl AgentSnapshot {
    pub const EMPTY: Self = Self {
        online: false,
        connected: false,
        os: AgentOs::Unknown,
        version: 0,
        hostname: [0; HOST_CAP],
        hostname_len: 0,
        ips: [[0; 4]; IP_CAP],
        ip_count: 0,
        age_s: 0,
        time_synced_unix: 0,
        rx_frames: 0,
        tx_frames: 0,
        shutdown_acked: false,
        reboot_acked: false,
    };

    pub fn hostname_str(&self) -> &str {
        let n = (self.hostname_len as usize).min(HOST_CAP);
        core::str::from_utf8(&self.hostname[..n]).unwrap_or("")
    }
}

struct GuestAgentCell {
    connected: bool,
    os: AgentOs,
    version: u16,
    hostname: [u8; HOST_CAP],
    hostname_len: u8,
    ips: [[u8; 4]; IP_CAP],
    ip_count: u8,
    last_seen_tsc: u64,
    time_synced_unix: u64,
    pending_cmd: PendingCmd,
    shutdown_acked: bool,
    reboot_acked: bool,
    rx_frames: u32,
    tx_frames: u32,
    rx_line: [u8; LINE_CAP],
    rx_len: usize,
    rx_overflow: bool,
    tx_buf: [u8; TX_CAP],
    tx_head: usize,
    tx_len: usize,
}

impl GuestAgentCell {
    const fn empty() -> Self {
        Self {
            connected: false,
            os: AgentOs::Unknown,
            version: 0,
            hostname: [0; HOST_CAP],
            hostname_len: 0,
            ips: [[0; 4]; IP_CAP],
            ip_count: 0,
            last_seen_tsc: 0,
            time_synced_unix: 0,
            pending_cmd: PendingCmd::None,
            shutdown_acked: false,
            reboot_acked: false,
            rx_frames: 0,
            tx_frames: 0,
            rx_line: [0; LINE_CAP],
            rx_len: 0,
            rx_overflow: false,
            tx_buf: [0; TX_CAP],
            tx_head: 0,
            tx_len: 0,
        }
    }
}

struct GuestAgentBank(core::cell::UnsafeCell<GuestAgentCell>);

// SAFETY: exclusive access is enforced by `AGENT_LOCK`.
// KANI-TARGET: B11 guest-agent mutex (outside Proven Core).
unsafe impl Sync for GuestAgentBank {}

static AGENTS: PerGuest<GuestAgentBank> = per_guest!(GuestAgentBank(core::cell::UnsafeCell::new(
    GuestAgentCell::empty()
)));
static AGENT_LOCK: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// Lock-free COM2 TX occupancy. Kept in sync under [`AGENT_LOCK`].
static TX_PENDING: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));

fn with_agent_slot<R>(slot: usize, f: impl FnOnce(&mut GuestAgentCell) -> R) -> R {
    let slot = slot % MAX_GUESTS;
    while AGENT_LOCK.of(slot).swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: lock held; exclusive mutable access to this slot's cell.
    // KANI-TARGET: B11 guest-agent mutex (outside Proven Core).
    let out = unsafe { f(&mut *AGENTS.of(slot).0.get()) };
    AGENT_LOCK.of(slot).store(false, Ordering::Release);
    out
}

fn with_agent<R>(f: impl FnOnce(&mut GuestAgentCell) -> R) -> R {
    with_agent_slot(slot::current(), f)
}

fn now_tsc() -> u64 {
    crate::arch::cpu::rdtsc()
}

fn tsc_hz() -> u64 {
    crate::boot::raynu_f_flag::tsc_hz()
}

/// True when `connected` and the last frame is younger than [`AGENT_STALE_SECS`].
///
/// Host tests (and an uncalibrated `tsc_hz == 0`) use [`TSC_HZ_FALLBACK`].
/// `last_seen_tsc == 0` with `connected` stays online so a synthetic TSC of
/// zero in unit tests does not look stale.
pub fn is_online_at(connected: bool, last_seen_tsc: u64, now_tsc: u64, tsc_hz: u64) -> bool {
    if !connected {
        return false;
    }
    if last_seen_tsc == 0 {
        return true;
    }
    let hz = if tsc_hz == 0 {
        TSC_HZ_FALLBACK
    } else {
        tsc_hz
    };
    let age = now_tsc.saturating_sub(last_seen_tsc);
    age / hz < AGENT_STALE_SECS
}

/// Whole seconds since `last_seen_tsc`. A stamp ahead of `now` is age 0.
pub fn age_secs_at(last_seen_tsc: u64, now_tsc: u64, tsc_hz: u64) -> u64 {
    if last_seen_tsc == 0 {
        return 0;
    }
    let hz = if tsc_hz == 0 {
        TSC_HZ_FALLBACK
    } else {
        tsc_hz
    };
    now_tsc.saturating_sub(last_seen_tsc) / hz
}

fn cell_online(c: &GuestAgentCell, now: u64, hz: u64) -> bool {
    is_online_at(c.connected, c.last_seen_tsc, now, hz)
}

/// True when this slot's agent is connected and not stale.
pub fn is_online(slot: usize) -> bool {
    if slot >= MAX_GUESTS {
        return false;
    }
    with_agent_slot(slot, |c| {
        let now = now_tsc();
        let hz = tsc_hz();
        cell_online(c, now, hz)
    })
}

/// Current slot has a queued or acked B11 shutdown.
pub fn shutdown_in_flight() -> bool {
    with_agent(|c| c.pending_cmd == PendingCmd::Shutdown)
}

fn touch(c: &mut GuestAgentCell) {
    c.last_seen_tsc = now_tsc();
}

fn tx_push_byte(c: &mut GuestAgentCell, b: u8) -> bool {
    if c.tx_len >= TX_CAP {
        return false;
    }
    let i = (c.tx_head + c.tx_len) % TX_CAP;
    c.tx_buf[i] = b;
    c.tx_len += 1;
    true
}

fn mark_tx(slot: usize, c: &GuestAgentCell) {
    TX_PENDING
        .of(slot % MAX_GUESTS)
        .store(c.tx_len > 0, Ordering::Release);
}

fn tx_enqueue(slot: usize, c: &mut GuestAgentCell, bytes: &[u8]) -> bool {
    if bytes.len() > TX_CAP.saturating_sub(c.tx_len) {
        return false;
    }
    for &b in bytes {
        let _ = tx_push_byte(c, b);
    }
    c.tx_frames = c.tx_frames.saturating_add(1);
    mark_tx(slot, c);
    true
}

fn put_u64(buf: &mut [u8], mut v: u64) -> usize {
    if v == 0 {
        if buf.is_empty() {
            return 0;
        }
        buf[0] = b'0';
        return 1;
    }
    let mut tmp = [0u8; 20];
    let mut i = 20;
    while v > 0 {
        i -= 1;
        tmp[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    let n = 20 - i;
    if n > buf.len() {
        return 0;
    }
    buf[..n].copy_from_slice(&tmp[i..]);
    n
}

fn enqueue_time(slot: usize, c: &mut GuestAgentCell, unix: u64) -> bool {
    let mut line = [0u8; 40];
    line[..9].copy_from_slice(b"GA1 TIME ");
    let n = put_u64(&mut line[9..], unix);
    if n == 0 {
        return false;
    }
    line[9 + n] = b'\n';
    tx_enqueue(slot, c, &line[..10 + n])
}

fn enqueue_pong(slot: usize, c: &mut GuestAgentCell, seq: &[u8], unix: Option<u64>) {
    let mut line = [0u8; 64];
    line[..9].copy_from_slice(b"GA1 PONG ");
    let mut n = 9;
    let take = seq.len().min(SEQ_CAP);
    line[n..n + take].copy_from_slice(&seq[..take]);
    n += take;
    if let Some(u) = unix {
        line[n..n + 6].copy_from_slice(b" time=");
        n += 6;
        let d = put_u64(&mut line[n..], u);
        n += d;
    }
    line[n] = b'\n';
    let _ = tx_enqueue(slot, c, &line[..n + 1]);
}

fn maybe_queue_time(slot: usize, c: &mut GuestAgentCell) {
    if let Some(unix) = crate::mgmt::host_clock::wall_unix_now() {
        let _ = enqueue_time(slot, c, unix);
    }
}

fn hostname_byte_ok(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
}

fn sanitize_hostname(src: &[u8], dst: &mut [u8; HOST_CAP]) -> u8 {
    let mut n = 0usize;
    for &b in src {
        if n >= 63 {
            break;
        }
        if hostname_byte_ok(b) {
            dst[n] = b;
            n += 1;
        }
    }
    n as u8
}

fn parse_u16(s: &[u8]) -> Option<u16> {
    if s.is_empty() || s.len() > 5 {
        return None;
    }
    let mut v: u32 = 0;
    for &b in s {
        if !b.is_ascii_digit() {
            return None;
        }
        v = v.saturating_mul(10).saturating_add(u32::from(b - b'0'));
        if v > u32::from(u16::MAX) {
            return None;
        }
    }
    Some(v as u16)
}

fn parse_octet(s: &[u8]) -> Option<u8> {
    if s.is_empty() || s.len() > 3 {
        return None;
    }
    if s.len() > 1 && s[0] == b'0' {
        return None;
    }
    let mut v: u16 = 0;
    for &b in s {
        if !b.is_ascii_digit() {
            return None;
        }
        v = v.saturating_mul(10).saturating_add(u16::from(b - b'0'));
        if v > 255 {
            return None;
        }
    }
    Some(v as u8)
}

/// Non-loopback IPv4. Rejects `0.0.0.0`, `127.x.x.x`, `255.255.255.255`.
pub fn parse_ipv4(s: &[u8]) -> Option<[u8; 4]> {
    let mut oct = [0u8; 4];
    let mut n = 0usize;
    let mut start = 0usize;
    for i in 0..=s.len() {
        if i == s.len() || s[i] == b'.' {
            if n >= 4 {
                return None;
            }
            oct[n] = parse_octet(&s[start..i])?;
            n += 1;
            start = i + 1;
        }
    }
    if n != 4 {
        return None;
    }
    if oct == [0, 0, 0, 0] || oct[0] == 127 || oct == [255, 255, 255, 255] {
        return None;
    }
    Some(oct)
}

fn parse_os(s: &[u8]) -> AgentOs {
    if s.eq_ignore_ascii_case(b"linux") {
        AgentOs::Linux
    } else if s.eq_ignore_ascii_case(b"windows") {
        AgentOs::Windows
    } else {
        AgentOs::Unknown
    }
}

fn sanitize_seq(s: &[u8], dst: &mut [u8; SEQ_CAP]) -> usize {
    let mut n = 0usize;
    for &b in s {
        if n >= SEQ_CAP {
            break;
        }
        if b.is_ascii_alphanumeric() {
            dst[n] = b;
            n += 1;
        }
    }
    n
}

fn frame_has_control(line: &[u8]) -> bool {
    line.iter()
        .any(|&b| b >= 0x7F || (b < 0x20 && b != b'\t'))
}

fn split_tokens<'a>(line: &'a [u8], out: &mut [&'a [u8]; 8]) -> usize {
    let mut n = 0usize;
    let mut i = 0usize;
    while i < line.len() && n < out.len() {
        while i < line.len() && (line[i] == b' ' || line[i] == b'\t') {
            i += 1;
        }
        if i >= line.len() {
            break;
        }
        let start = i;
        while i < line.len() && line[i] != b' ' && line[i] != b'\t' {
            i += 1;
        }
        out[n] = &line[start..i];
        n += 1;
    }
    n
}

fn host_token(tok: &[u8]) -> Option<&[u8]> {
    tok.strip_prefix(b"host=")
}

fn apply_host(c: &mut GuestAgentCell, tok: &[u8]) {
    if let Some(h) = host_token(tok) {
        let mut dst = [0u8; HOST_CAP];
        let n = sanitize_hostname(h, &mut dst);
        c.hostname = dst;
        c.hostname_len = n;
    }
}

fn note_hello_diag(slot: usize, os: AgentOs) {
    #[cfg(feature = "uefi-bin")]
    {
        crate::boot::serial::write_str_nowait("boot: B11 agent slot=");
        let mut d = [0u8; 4];
        let n = put_u64(&mut d, slot as u64);
        for i in 0..n {
            crate::boot::serial::write_byte_nowait(d[i]);
        }
        crate::boot::serial::write_str_nowait(" hello os=");
        crate::boot::serial::write_str_nowait(os.as_str());
        crate::boot::serial::write_byte_nowait(b'\n');
    }
    #[cfg(not(feature = "uefi-bin"))]
    {
        let _ = (slot, os);
    }
}

fn handle_hello(c: &mut GuestAgentCell, tok: &[&[u8]], slot: usize) -> Option<(usize, AgentOs)> {
    if tok.len() < 4 {
        return None;
    }
    let Some(ver) = parse_u16(tok[3]) else {
        return None;
    };
    let os = parse_os(tok[2]);
    let now = now_tsc();
    let hz = tsc_hz();
    let was_online = cell_online(c, now, hz);
    c.os = os;
    c.version = ver;
    if tok.len() >= 5 {
        apply_host(c, tok[4]);
    }
    c.connected = true;
    touch(c);
    c.rx_frames = c.rx_frames.saturating_add(1);
    let _ = tx_enqueue(slot, c, b"GA1 ACK HELLO\n");
    maybe_queue_time(slot, c);
    if !was_online {
        Some((slot, os))
    } else {
        None
    }
}

fn handle_ping(slot: usize, c: &mut GuestAgentCell, tok: &[&[u8]]) {
    if tok.len() < 3 {
        return;
    }
    let mut seq = [0u8; SEQ_CAP];
    let n = sanitize_seq(tok[2], &mut seq);
    touch(c);
    c.rx_frames = c.rx_frames.saturating_add(1);
    enqueue_pong(slot, c, &seq[..n], crate::mgmt::host_clock::wall_unix_now());
}

fn handle_ip(slot: usize, c: &mut GuestAgentCell, tok: &[&[u8]]) {
    if tok.len() < 3 {
        return;
    }
    let list = tok[2];
    if list == b"none" {
        c.ip_count = 0;
        c.ips = [[0; 4]; IP_CAP];
    } else {
        let mut found = [[0u8; 4]; IP_CAP];
        let mut count = 0u8;
        let mut start = 0usize;
        let mut any = false;
        for i in 0..=list.len() {
            if i == list.len() || list[i] == b',' {
                any = true;
                if let Some(ip) = parse_ipv4(&list[start..i]) {
                    if (count as usize) < IP_CAP {
                        found[count as usize] = ip;
                        count = count.saturating_add(1);
                    }
                }
                start = i + 1;
            }
        }
        if !any || count == 0 {
            return;
        }
        c.ips = found;
        c.ip_count = count;
    }
    if tok.len() >= 4 {
        apply_host(c, tok[3]);
    }
    touch(c);
    c.rx_frames = c.rx_frames.saturating_add(1);
    let _ = tx_enqueue(slot, c, b"GA1 ACK IP\n");
}

fn handle_time_q(slot: usize, c: &mut GuestAgentCell) {
    touch(c);
    c.rx_frames = c.rx_frames.saturating_add(1);
    match crate::mgmt::host_clock::wall_unix_now() {
        Some(unix) => {
            let _ = enqueue_time(slot, c, unix);
        }
        None => {
            let _ = tx_enqueue(slot, c, b"GA1 TIME unavailable\n");
        }
    }
}

fn handle_ack(c: &mut GuestAgentCell, tok: &[&[u8]]) {
    if tok.len() < 3 {
        return;
    }
    touch(c);
    c.rx_frames = c.rx_frames.saturating_add(1);
    if tok[2] == b"SHUTDOWN" {
        if c.pending_cmd == PendingCmd::Shutdown {
            c.shutdown_acked = true;
        }
    } else if tok[2] == b"REBOOT" {
        if c.pending_cmd == PendingCmd::Reboot {
            c.reboot_acked = true;
        }
    } else if tok[2] == b"TIME" {
        let synced = tok.len() < 4 || tok[3] == b"ok" || tok[3] == b"skip";
        if synced {
            c.time_synced_unix = crate::mgmt::host_clock::wall_unix_now().unwrap_or(0);
        }
    }
}

fn process_line(c: &mut GuestAgentCell, line: &[u8], slot: usize) -> Option<(usize, AgentOs)> {
    if line.is_empty() || frame_has_control(line) {
        return None;
    }
    let mut tok: [&[u8]; 8] = [&[]; 8];
    let n = split_tokens(line, &mut tok);
    if n < 2 || tok[0] != b"GA1" {
        return None;
    }
    match tok[1] {
        b"HELLO" => handle_hello(c, &tok[..n], slot),
        b"PING" => {
            handle_ping(slot, c, &tok[..n]);
            None
        }
        b"IP" => {
            handle_ip(slot, c, &tok[..n]);
            None
        }
        b"TIME?" => {
            handle_time_q(slot, c);
            None
        }
        b"ACK" => {
            handle_ack(c, &tok[..n]);
            None
        }
        _ => None,
    }
}

/// Ingest one COM2 THR byte from the current guest.
pub fn on_guest_tx_byte(b: u8) {
    let slot = slot::current();
    let hello = with_agent(|c| {
        if b == b'\r' {
            return None;
        }
        if c.rx_overflow {
            if b == b'\n' {
                c.rx_overflow = false;
                c.rx_len = 0;
            }
            return None;
        }
        if b == b'\n' {
            let n = c.rx_len.min(LINE_CAP);
            c.rx_len = 0;
            // Copy the completed frame so `process_line` can mutate the cell
            // without aliasing `rx_line`.
            let mut line = [0u8; LINE_CAP];
            line[..n].copy_from_slice(&c.rx_line[..n]);
            return process_line(c, &line[..n], slot);
        }
        if c.rx_len >= LINE_CAP {
            c.rx_overflow = true;
            c.rx_len = 0;
            return None;
        }
        c.rx_line[c.rx_len] = b;
        c.rx_len += 1;
        None
    });
    if let Some((s, os)) = hello {
        note_hello_diag(s, os);
    }
}

/// Next host-to-guest byte for the current slot's COM2 RX FIFO.
pub fn take_tx_byte() -> Option<u8> {
    let slot = slot::current();
    with_agent(|c| {
        if c.tx_len == 0 {
            mark_tx(slot, c);
            return None;
        }
        let b = c.tx_buf[c.tx_head];
        c.tx_head = (c.tx_head + 1) % TX_CAP;
        c.tx_len -= 1;
        mark_tx(slot, c);
        Some(b)
    })
}

/// Lock-free: true when the current slot has host-to-guest COM2 bytes.
pub fn has_tx_bytes() -> bool {
    TX_PENDING.load(Ordering::Acquire)
}

/// Put a byte back at the head of the TX ring after a failed COM2 push.
pub fn unget_tx_byte(b: u8) {
    let slot = slot::current();
    with_agent(|c| {
        if c.tx_len >= TX_CAP {
            return;
        }
        c.tx_head = (c.tx_head + TX_CAP - 1) % TX_CAP;
        c.tx_buf[c.tx_head] = b;
        c.tx_len += 1;
        mark_tx(slot, c);
    });
}

fn refuse_if_paused(slot: usize) -> Result<(), AgentRefuse> {
    if crate::mgmt::guest_pause::power_refused(crate::mgmt::guest_pause::state_of(slot)) {
        Err(AgentRefuse::Paused)
    } else {
        Ok(())
    }
}

fn require_online(slot: usize) -> Result<(), AgentRefuse> {
    if slot >= MAX_GUESTS {
        return Err(AgentRefuse::Idle);
    }
    refuse_if_paused(slot)?;
    if !is_online(slot) {
        return Err(AgentRefuse::Offline);
    }
    Ok(())
}

/// Queue `GA1 SHUTDOWN` for an online, unpaused slot. Zero ACPI SCI.
pub fn request_shutdown(slot: usize) -> Result<(), AgentRefuse> {
    require_online(slot)?;
    let queued = with_agent_slot(slot, |c| {
        if !tx_enqueue(slot, c, b"GA1 SHUTDOWN\n") {
            return false;
        }
        c.pending_cmd = PendingCmd::Shutdown;
        c.shutdown_acked = false;
        true
    });
    if !queued {
        return Err(AgentRefuse::TxFull);
    }
    clear_stale_acpi(slot);
    slot::wake(slot);
    Ok(())
}

/// Queue `GA1 REBOOT` for an online, unpaused slot. Zero ACPI SCI.
pub fn request_reboot(slot: usize) -> Result<(), AgentRefuse> {
    require_online(slot)?;
    let queued = with_agent_slot(slot, |c| {
        if !tx_enqueue(slot, c, b"GA1 REBOOT\n") {
            return false;
        }
        c.pending_cmd = PendingCmd::Reboot;
        c.reboot_acked = false;
        true
    });
    if !queued {
        return Err(AgentRefuse::TxFull);
    }
    clear_stale_acpi(slot);
    slot::wake(slot);
    Ok(())
}

/// Queue `GA1 TIME <unix>` when the host clock is set.
pub fn request_time_sync(slot: usize) -> Result<u64, AgentRefuse> {
    require_online(slot)?;
    let Some(unix) = crate::mgmt::host_clock::wall_unix_now() else {
        return Err(AgentRefuse::NoClock);
    };
    let queued = with_agent_slot(slot, |c| {
        if !enqueue_time(slot, c, unix) {
            return false;
        }
        if !matches!(c.pending_cmd, PendingCmd::Shutdown | PendingCmd::Reboot) {
            c.pending_cmd = PendingCmd::TimeSync;
        }
        true
    });
    if !queued {
        return Err(AgentRefuse::TxFull);
    }
    slot::wake(slot);
    Ok(unix)
}

fn clear_stale_acpi(slot: usize) {
    slot::with_slot(slot, || {
        crate::mgmt::guest_power::clear();
        crate::devices::guest_irq::lower_gsi(crate::mgmt::guest_power::SCI_GSI);
    });
}

/// B10 resume: pause duration must not mark the agent stale. Fresh TIME.
pub fn on_b10_resume(slot: usize, pause_delta_tsc: u64) {
    if slot >= MAX_GUESTS {
        return;
    }
    with_agent_slot(slot, |c| {
        if !c.connected {
            return;
        }
        c.last_seen_tsc = crate::mgmt::guest_pause::shift_tsc_stamp(c.last_seen_tsc, pause_delta_tsc);
        maybe_queue_time(slot, c);
    });
}

/// Snapshot one slot for JSON. `online` is liveness, not merely `connected`.
pub fn snapshot(slot: usize) -> AgentSnapshot {
    if slot >= MAX_GUESTS {
        return AgentSnapshot::EMPTY;
    }
    with_agent_slot(slot, |c| {
        let now = now_tsc();
        let hz = tsc_hz();
        let online = cell_online(c, now, hz);
        let age_s = age_secs_at(c.last_seen_tsc, now, hz);
        AgentSnapshot {
            online,
            connected: c.connected,
            os: c.os,
            version: c.version,
            hostname: c.hostname,
            hostname_len: c.hostname_len,
            ips: c.ips,
            ip_count: c.ip_count,
            age_s,
            time_synced_unix: c.time_synced_unix,
            rx_frames: c.rx_frames,
            tx_frames: c.tx_frames,
            shutdown_acked: c.shutdown_acked,
            reboot_acked: c.reboot_acked,
        }
    })
}

fn clear_cell(slot: usize, c: &mut GuestAgentCell) {
    *c = GuestAgentCell::empty();
    mark_tx(slot, c);
}

/// Clear the current slot.
pub fn reset() {
    let slot = slot::current();
    with_agent(|c| clear_cell(slot, c));
}

/// Clear one slot. Stopped guests must not keep agent state.
pub fn reset_slot(slot: usize) {
    if slot < MAX_GUESTS {
        with_agent_slot(slot, |c| clear_cell(slot, c));
    }
}

/// Format `a.b.c.d` into `dst`. Returns the byte count (max 15).
pub fn format_ipv4(ip: [u8; 4], dst: &mut [u8]) -> usize {
    let mut n = 0usize;
    for (i, oct) in ip.iter().enumerate() {
        if i > 0 {
            if n >= dst.len() {
                return n;
            }
            dst[n] = b'.';
            n += 1;
        }
        let mut tmp = [0u8; 3];
        let d = put_u64(&mut tmp, u64::from(*oct));
        if n + d > dst.len() {
            return n;
        }
        dst[n..n + d].copy_from_slice(&tmp[..d]);
        n += d;
    }
    n
}

pub fn refuse_body(err: AgentRefuse) -> &'static [u8] {
    match err {
        AgentRefuse::Idle => b"{\"ok\":false,\"reason\":\"idle\"}",
        AgentRefuse::Offline => b"{\"ok\":false,\"reason\":\"offline\"}",
        AgentRefuse::Paused => b"{\"ok\":false,\"reason\":\"paused\"}",
        AgentRefuse::NoClock => b"{\"ok\":false,\"reason\":\"no_clock\"}",
        AgentRefuse::TxFull => b"{\"ok\":false,\"reason\":\"tx_full\"}",
    }
}

#[cfg(test)]
pub fn reset_for_test() {
    for s in 0..MAX_GUESTS {
        reset_slot(s);
    }
}

#[cfg(test)]
pub fn enqueue_for_test(bytes: &[u8]) {
    let slot = slot::current();
    with_agent(|c| {
        let _ = tx_enqueue(slot, c, bytes);
    });
}

#[cfg(test)]
pub fn tx_len_for_test() -> usize {
    with_agent(|c| c.tx_len)
}

#[cfg(test)]
pub fn feed_line(line: &str) {
    for b in line.bytes() {
        on_guest_tx_byte(b);
    }
    on_guest_tx_byte(b'\n');
}

#[cfg(test)]
pub fn drain_tx() -> [u8; TX_CAP] {
    let mut out = [0u8; TX_CAP];
    let mut n = 0usize;
    while let Some(b) = take_tx_byte() {
        if n < TX_CAP {
            out[n] = b;
            n += 1;
        }
    }
    out
}

#[cfg(test)]
#[path = "guest_agent_test.rs"]
mod guest_agent_test;
