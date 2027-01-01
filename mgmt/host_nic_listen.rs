//! Post-EBS / post-BOOT-OK HTTP listen on the host-owned NIC (ADR-013).
//!
//! Pillar: [Z]
//! Proven Core: **outside**
//!
//! Firmware SNP is never polled. QEMU e1000 uses static user-net addressing.
//! Iron BCM5720 (`14e4:165f`) reuses the PRE-EBS SNP lease when parked;
//! if SNP DHCP failed, native smoltcp DHCP binds the live LOM (`lease.mac`
//! is empty → pick by link). Function with live `BMSR_LSTATUS` first
//! (Dedicated iDRAC + host LOM); otherwise MAC match to that lease;
//! otherwise try func 0 (LOM1) then func 1.
//! Hardware bring-up runs **immediately after EBS**
//! so UNDI analog is not left idle through the guest path. Iron BCM5720 then
//! **arms Phase F coexist** as the standing SPA (HTTPS while RayNu-F / Alpine
//! run). The bounded `PRE_RAYNUF_HTTPS_MS` window is fallback if arm fails
//! (COM2 `1647a8d8`: `raynuf.txt` launched Alpine with no coexist listen).
//! Phase F coexist listens **while VMX is on** (`bounded_poll` on RayNu-F
//! vmexit, USB BOT waits, and the credit scheduler).
//! Phase D fallback (post-`VMXOFF` idle) remains if coexist cannot arm.
//! TCP/HTTP scratch comes from [`crate::mgmt::mgmt_arena::MgmtArena`] (Phase E)
//! or coexist `.bss` buffers (still not the Proven Core allocator).
//!
//! Iron HTTP-OK is printed from `pci_census`, never here.

#![cfg(feature = "uefi-bin")]

use crate::boot::serial;
use crate::mgmt::bcm5720::Bcm5720Device;
use crate::mgmt::console::{maybe_print_iron_console_ok, take_spa_keys_injected};
use crate::mgmt::e1000::E1000Device;
use crate::mgmt::host_nic::{
    coexist_keepalive_idle, coexist_millis_from_tsc, host_nic_lab_armed, http_accept_idle_limit_ms,
    http_accept_should_idle_abort, http_reply_should_give_up, idle_listen_slot, SockView,
    COEXIST_CLOSE_FORCE_MS, COEXIST_KEEPALIVE_IDLE_MS, COEXIST_LISTEN_RESERVE, COEXIST_TCP_SOCKETS,
    HOST_NIC_DHCP_MS, HOST_NIC_HTTP_IDLE_MS, HOST_NIC_LISTEN_MS, HOST_NIC_MAX_EXCHANGES,
    M7_HOST_NIC_QEMU_MARKER, PRE_RAYNUF_HTTPS_MS, QEMU_USERNET_GW, QEMU_USERNET_IPV4,
    QEMU_USERNET_PREFIX,
};
use crate::mgmt::host_nic_poll::{bounded_poll, HOST_NIC_POLL_BUDGET};
use crate::mgmt::http::handle_http_request;
use crate::mgmt::http::MGMT_HTTP_DEFAULT_PORT;
use crate::mgmt::mgmt_arena::{MgmtArena, MgmtFatal};
use crate::mgmt::mgmt_lease;
use crate::mgmt::pci_census;
use crate::mgmt::tls::maybe_print_iron_tls_ok;
use crate::mgmt::tls12::Tls12Listen;
use crate::mgmt::tls_coexist::{http_request_wants_close, COEXIST_HTTP_OUT_N, COEXIST_RX_ACC_N};
use core::mem::MaybeUninit;
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet, SocketStorage};
use smoltcp::phy::Device;
use smoltcp::socket::{dhcpv4, tcp, udp};
use smoltcp::time::Instant;
use smoltcp::wire::{EthernetAddress, IpAddress, IpCidr, Ipv4Address};

/// JUSTIFICATION: dedicated mgmt heap, distinct from the Proven Core allocator
/// (ADR-013 Phase E). `.bss` so it survives ExitBootServices.
static mut MGMT_ARENA: MgmtArena = MgmtArena::new();

/// Phase F coexist session (BSP-only; not the Proven Core allocator).
static mut COEXIST_ARMED: bool = false;
static mut COEXIST_DEVICE: MaybeUninit<Bcm5720Device> = MaybeUninit::uninit();
static mut COEXIST_IFACE: MaybeUninit<Interface> = MaybeUninit::uninit();
/// Ten TCP sockets, the D10 NTP socket, the F3 Redfish client, the C15 backup
/// client, the C19 NFS client, and two C18 iSCSI MPIO clients.
static mut COEXIST_SOCK_STORAGE: [SocketStorage<'static>; COEXIST_TCP_SOCKETS + 1 + 1 + 1 + 1 + 2] =
    [SocketStorage::EMPTY; COEXIST_TCP_SOCKETS + 1 + 1 + 1 + 1 + 2];
static mut COEXIST_UDP_RX_META: [udp::PacketMetadata; 2] = [udp::PacketMetadata::EMPTY; 2];
static mut COEXIST_UDP_RX_BUF: [u8; 128] = [0; 128];
static mut COEXIST_UDP_TX_META: [udp::PacketMetadata; 2] = [udp::PacketMetadata::EMPTY; 2];
static mut COEXIST_UDP_TX_BUF: [u8; 128] = [0; 128];
static mut COEXIST_UDP_HANDLE: Option<SocketHandle> = None;
static mut F3_RX: [u8; 16 * 1024] = [0; 16 * 1024];
static mut F3_TX: [u8; 4 * 1024] = [0; 4 * 1024];
/// One Redfish reply. iDRAC9 storage, volume, and drive documents run
/// 4 to 24 KiB each.
const F3_REPLY_CAP: usize = 64 * 1024;
const _: () = assert!(F3_REPLY_CAP >= 2 * 24 * 1024);
static mut F3_HTTP: [u8; F3_REPLY_CAP] = [0; F3_REPLY_CAP];
static mut F3_BODY: [u8; F3_REPLY_CAP] = [0; F3_REPLY_CAP];
static mut F3_HANDLE: Option<SocketHandle> = None;
static mut BK_RX: [u8; 4 * 1024] = [0; 4 * 1024];
static mut BK_TX: [u8; 16 * 1024] = [0; 16 * 1024];
static mut BK_HANDLE: Option<SocketHandle> = None;
static mut BK_SEQ: u16 = 0;
static mut NFS_RX: [u8; 16 * 1024] = [0; 16 * 1024];
static mut NFS_TX: [u8; 16 * 1024] = [0; 16 * 1024];
static mut NFS_HANDLE: Option<SocketHandle> = None;
static mut NFS_SEQ: u16 = 0;
static mut ISCSI_RX0: [u8; 16 * 1024] = [0; 16 * 1024];
static mut ISCSI_TX0: [u8; 16 * 1024] = [0; 16 * 1024];
static mut ISCSI_RX1: [u8; 16 * 1024] = [0; 16 * 1024];
static mut ISCSI_TX1: [u8; 16 * 1024] = [0; 16 * 1024];
static mut ISCSI_HANDLES: [Option<SocketHandle>; 2] = [None; 2];
static mut ISCSI_SEQ: u16 = 0;
static mut F3_TLS: MaybeUninit<crate::mgmt::tls12_client::Tls12Client> = MaybeUninit::uninit();
static mut F3_TLS_LIVE: bool = false;
/// 0 idle, 1 Thermal, 2 Power, 3..=6 the C16 storage walk.
static mut F3_PHASE: u8 = 0;
static mut F3_SENT: bool = false;
static mut F3_HTTP_LEN: usize = 0;
static mut F3_START: u64 = 0;
static mut F3_LAST_MS: u64 = 0;
static mut F3_SEQ: u16 = 0;
static mut F3_THERMAL: crate::idrac::redfish_live::ThermalSnap =
    crate::idrac::redfish_live::ThermalSnap::empty();
static mut F3_PRINTED: u64 = 0;
/// C16 walk state. BSP-only, like the F3 statics it extends.
static mut C16_WALK: crate::idrac::redfish_live::StorageWalk =
    crate::idrac::redfish_live::StorageWalk::empty();
static mut C16_START_MS: u64 = 0;
static mut C16_TARGET: ([u8; 4], u16) = ([0; 4], 0);
static mut C16_PRINTED: [u8; 96] = [0; 96];
/// Whole-walk ceiling, so a slow BMC cannot hold off the next Tier 1 poll.
const C16_WALK_MAX_MS: u64 = 120_000;

/// Flags for the one standing TCP session.
#[derive(Clone, Copy)]
struct SlotRt {
    announced: bool,
    accept_at_ms: i64,
    kept: bool,
    last_http_ms: i64,
    pending_close: bool,
    drain_empty_at_ms: i64,
    close_armed_at_ms: i64,
    /// `close()` has been called. The slot listens again once the FIN finishes.
    fin_sent: bool,
    session_ready: bool,
}

impl SlotRt {
    const EMPTY: Self = Self {
        announced: false,
        accept_at_ms: 0,
        kept: false,
        last_http_ms: 0,
        pending_close: false,
        drain_empty_at_ms: 0,
        close_armed_at_ms: 0,
        fin_sent: false,
        session_ready: false,
    };
}
static mut COEXIST_SOCKETS: MaybeUninit<SocketSet<'static>> = MaybeUninit::uninit();
static mut TCP_HANDLE: [MaybeUninit<SocketHandle>; COEXIST_TCP_SOCKETS] =
    [MaybeUninit::uninit(); COEXIST_TCP_SOCKETS];
static mut TCP_RX: [[u8; COEXIST_TCP_RX_N]; COEXIST_TCP_SOCKETS] =
    [[0; COEXIST_TCP_RX_N]; COEXIST_TCP_SOCKETS];
static mut TCP_TX: [[u8; TCP_TX_N]; COEXIST_TCP_SOCKETS] = [[0; TCP_TX_N]; COEXIST_TCP_SOCKETS];
static mut TCP_RT: [SlotRt; COEXIST_TCP_SOCKETS] = [SlotRt::EMPTY; COEXIST_TCP_SOCKETS];
static mut TCP_TLS: [MaybeUninit<Tls12Listen>; COEXIST_TCP_SOCKETS] = unsafe {
    MaybeUninit::<[MaybeUninit<Tls12Listen>; COEXIST_TCP_SOCKETS]>::uninit().assume_init()
};
/// QEMU / blocking listen window. The standing SPA uses [`TCP_TLS`].
static mut COEXIST_LISTEN: Tls12Listen = Tls12Listen::empty();
static mut COEXIST_LISTEN_READY: bool = false;
static mut COEXIST_HTTP_OUT: [u8; HTTP_OUT_N] = [0; HTTP_OUT_N];
static mut COEXIST_WRAP_OUT: [u8; WRAP_OUT_N] = [0; WRAP_OUT_N];
static mut COEXIST_MILLIS: i64 = 0;
static mut COEXIST_TSC0: u64 = 0;
static mut COEXIST_LAST_DIAG: i64 = 0;
static mut COEXIST_LAST_RX_DROP: u32 = 0;
/// Standing SPA polls every two seconds. COM2 notes that once per boot.
static COEXIST_HTTP_EXCHANGE_NOTED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
static COEXIST_HTTP_KEEPALIVE_NOTED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
/// Function-0 health while function 1 is armed. See `listener_health`.
static mut LISTENER_HEALTH: crate::mgmt::listener_health::ListenerTracker =
    crate::mgmt::listener_health::ListenerTracker::new();
static mut LISTENER_HEALTH_AT: i64 = 0;
static mut LISTENER_HOLDOFF_UNTIL: i64 = 0;
static mut LISTENER_RECOVERS: u8 = 0;
static mut COEXIST_PORT: u16 = MGMT_HTTP_DEFAULT_PORT;
/// SPA `POST /host/poweroff` accepted. Drain the 200, then VMXOFF + shutdown.
static mut COEXIST_PENDING_POWEROFF: bool = false;
/// `millis` when that power-off latch was armed. 0 = not pending.
static mut COEXIST_POWEROFF_ARMED_AT_MS: i64 = 0;
/// `millis` when the power-off TX queue first read empty. 0 = not yet.
static mut COEXIST_POWEROFF_EMPTY_AT_MS: i64 = 0;
/// SPA `POST /host/panic` accepted. Drain the 200, then VMXOFF + cold reset.
static mut COEXIST_PENDING_PANIC: bool = false;
static mut COEXIST_PANIC_ARMED_AT_MS: i64 = 0;
static mut COEXIST_PANIC_EMPTY_AT_MS: i64 = 0;
/// Last TSC we polled the standing SPA (RayNu-F / USB waits).
static mut LAST_SPA_TICK_TSC: u64 = 0;

const TCP_RX_N: usize = 8192;
/// Standing SPA window. One 64 KiB library post fits here. The QEMU listen
/// path keeps [`TCP_RX_N`] so the management arena stays 80 KiB.
const COEXIST_TCP_RX_N: usize = 96 * 1024;
const TCP_TX_N: usize = crate::mgmt::tls_coexist::COEXIST_TLS_TX_N;
const RX_ACC_N: usize = COEXIST_RX_ACC_N;
const HTTP_OUT_N: usize = COEXIST_HTTP_OUT_N;
const WRAP_OUT_N: usize = crate::mgmt::tls_coexist::COEXIST_TLS_TX_N;
const SCRATCH_N: usize = TCP_RX_N + TCP_TX_N + HTTP_OUT_N + WRAP_OUT_N;
const _: [(); COEXIST_RX_ACC_N] = [(); RX_ACC_N];
const _: () = assert!(SCRATCH_N + 16 <= crate::mgmt::mgmt_arena::MGMT_ARENA_BYTES);

/// Complete HTTP request → codec → TLS wrap. Not iron TLS-OK by itself.
///
/// `Some(true)` means the client sent `Connection: close` and this slot
/// should FIN. `Some(false)` keeps the TLS session for the next request.
/// `None` means the reply was not fully queued; the buffer stays so the
/// next tick can retry. The ISO library upload returns `Some(false)`
/// before that header is consulted, so a chunked upload stays open.
///
/// A normal SPA `fetch()` does not send `Connection: close`. The wave 4
/// close (`11688cbf`) kept one TLS session: the page, the sign-in, and the
/// later polls are more HTTP on that socket. `clear_http` drops one
/// request and leaves the keys. The socket returns to LISTEN when the
/// handshake never finishes, the peer closes, or the session has been
/// idle for [`COEXIST_KEEPALIVE_IDLE_MS`]. A finished reply still ends
/// with FIN, not RST, when the client asked to close.
/// Queue `plain` once. A short enqueue stays sealed and is drained later.
///
/// `true` when the TCP buffer holds the whole ciphertext. The caller then
/// drops the HTTP request. Sealing again would change the nonce under the
/// record the browser already accepted, and the slot would sit established
/// with `headers_done` until the next boot (`curl: (7)` Connection refused).
fn seal_and_queue(
    session: &mut Tls12Listen,
    sock: &mut tcp::Socket,
    plain: &[u8],
    wrap: &mut [u8],
) -> bool {
    if session.tx_pending() {
        drain_tls(session, sock, wrap);
        return !session.tx_pending();
    }
    if plain.is_empty() || !sock.can_send() {
        return false;
    }
    let n = session.wrap_http(plain, wrap);
    if n == 0 {
        if session.tx_pending() {
            session.abandon_reply();
        }
        return false;
    }
    let mut off = 0;
    while off < n && sock.can_send() {
        match sock.send_slice(&wrap[off..n]) {
            Ok(0) => break,
            Ok(k) => off += k,
            Err(_) => break,
        }
    }
    if off != n && !session.prefix_tx(&wrap[off..n]) {
        session.abandon_reply();
        return false;
    }
    !session.tx_pending()
}

fn wrap_session_try_exchange(
    session: &mut Tls12Listen,
    sock: &mut tcp::Socket,
    out: &mut [u8],
    wrap: &mut [u8],
) -> Option<bool> {
    let raw_bytes = session.take_http()?;
    let wants_close = http_request_wants_close(raw_bytes);
    // A previous tick sealed this reply and the TCP buffer took only a prefix.
    if session.tx_pending() {
        drain_tls(session, sock, wrap);
        if session.tx_pending() {
            return None;
        }
        session.clear_http();
        return Some(wants_close);
    }
    if !sock.can_send() {
        return None;
    }
    if let Some(n) = crate::mgmt::fw_update::update_http_response(raw_bytes, out) {
        if n == 0 || !seal_and_queue(session, sock, &out[..n], wrap) {
            return None;
        }
        session.clear_http();
        return Some(false);
    }
    if let Some(n) = crate::mgmt::iso_library::library_http_response(raw_bytes, out) {
        if n == 0 || !seal_and_queue(session, sock, &out[..n], wrap) {
            return None;
        }
        session.clear_http();
        return Some(false);
    }
    if let Some(n) = crate::mgmt::disk_xfer::disk_xfer_http_response(raw_bytes, out) {
        if n == 0 || !seal_and_queue(session, sock, &out[..n], wrap) {
            return None;
        }
        session.clear_http();
        return Some(wants_close);
    }
    let raw = core::str::from_utf8(raw_bytes).unwrap_or("");
    // SAFETY: BSP-only coexist; PRE-EBS tables leaked for the HTTP codec.
    // KANI-TARGET: host HTTP tests cover the codec; this wrap is firmware-only.
    let wn = unsafe {
        crate::mgmt::pre_ebs_mgmt::with_pre_ebs_mgmt(|m| {
            handle_http_request(
                &mut m.vms,
                &mut m.images,
                &mut m.iso_plan,
                &mut m.iso_install,
                raw,
                out,
            )
        })
    }
    .unwrap_or(0);
    if wn == 0 || !seal_and_queue(session, sock, &out[..wn], wrap) {
        return None;
    }
    // clear_http drops this request only. reset() would mint a ClientHello.
    // `wants_close` is the client's header. A SPA fetch keeps the session.
    session.clear_http();
    Some(wants_close)
}

fn tls_session() -> &'static mut Tls12Listen {
    // SAFETY: BSP-only listen slot; initialized once before ticks.
    // Session lives in .bss (`Tls12Listen::empty`) — `new()` is ~40 KiB and
    // blows the UEFI BSP stack (QEMU serial died after e1000 MAC=).
    unsafe {
        if !COEXIST_LISTEN_READY {
            COEXIST_LISTEN.load_lab_material();
            COEXIST_LISTEN_READY = true;
        }
        &mut COEXIST_LISTEN
    }
}

/// HTTP 200 is already on the TX queue. Leave VMX, then firmware shutdown.
///
/// Returns false when `VMXOFF` fails. That path does not call `ResetSystem`.
/// Ok never returns: `uefi::runtime::reset` is `!`.
fn spa_host_poweroff_after_drain() -> bool {
    serial::write_line_nowait(crate::mgmt::host_power::SPA_POWEROFF_COM2);
    // SAFETY: coexist ticks run after VMXON (Phase B idle or a RayNu-F
    // vmexit). VMXOFF in VMX root leaves VMX operation on this CPU.
    // A current VMCS is cleared by VMXOFF (SDM VMXOFF). Do not reset if
    // VMXOFF fails — Dell ResetSystem with VMX still on can hang.
    // KANI-TARGET: host tests cover the HTTP latch; this reset is firmware-only.
    match unsafe { crate::vmx::hardware::vmxoff() } {
        Ok(()) => {
            serial::write_line_nowait("boot: SPA host power-off VMXOFF ok");
            uefi::runtime::reset(
                uefi::runtime::ResetType::SHUTDOWN,
                uefi::Status::SUCCESS,
                None,
            );
        }
        Err(_) => {
            serial::write_line_nowait(crate::mgmt::host_power::SPA_POWEROFF_VMXOFF_FAIL);
            false
        }
    }
}

fn drain_tls(session: &mut Tls12Listen, sock: &mut tcp::Socket, wrap: &mut [u8]) {
    if !sock.can_send() {
        return;
    }
    let n = session.drain_tcp(wrap);
    if n == 0 {
        return;
    }
    match sock.send_slice(&wrap[..n]) {
        Ok(sent) if sent < n => {
            let _ = session.prefix_tx(&wrap[sent..n]);
        }
        Err(_) => {
            let _ = session.prefix_tx(&wrap[..n]);
        }
        Ok(_) => {}
    }
}

/// Read every byte the socket already has. One 2048-byte pull left a
/// Firefox ClientHello split across ticks; the 2 s idle abort then
/// reset the connection before the second pull.
fn recv_tls(session: &mut Tls12Listen, sock: &mut tcp::Socket) {
    let mut chunk = [0u8; 8192];
    for _ in 0..8 {
        if !sock.can_recv() {
            break;
        }
        match sock.recv_slice(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let _ = session.feed_tcp(&chunk[..n]);
            }
        }
    }
}

fn print_tls_wrap_plaintext_note() {
    serial::write_line(
        "boot: HOST-NIC TLS wrap=tls13 (TLS_AES_128_GCM_SHA256; TLS 1.2 remains; not iron TLS-OK)",
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListenWhen {
    /// After ExitBootServices, before VMX. Lab may `qemu_exit` after GET /.
    AfterEbs,
    /// After `RAYNU-V-R640-BOOT-OK`. QEMU never reaches this (`qemu_exit` first).
    AfterBootOk,
}

/// After ExitBootServices: if QEMU e1000 is present, serve GET / then continue.
/// Iron BCM5720: arm analog/DMA **now**, then the standing SPA coexist
/// (ticks during RayNu-F). Bounded `PRE_RAYNUF_HTTPS_MS` is fallback if arm
/// fails. Phase F / BOOT-OK idle remain.
/// Do not take the APE PHY (`ape-nophylock=yes`).
pub fn run_post_ebs_host_nic_listen() {
    run_listen(ListenWhen::AfterEbs);
}

/// After VMXOFF / BOOT-OK: native idle listen. Never prints the SNP-era
/// post-EBS curl prompt (firmware SNP is dead).
///
/// QEMU `8086:100e` may print [`M7_HOST_NIC_QEMU_MARKER`] again.
/// Iron HTTP-OK (see `pci_census::print_host_nic_exchange_ok_marker`) is only
/// emitted when the census NIC is BCM5720 **and** an exchange happened.
///
/// Phase F prefers [`arm_bcm5720_coexist`] + scheduler ticks instead of this
/// blocking loop. This remains the fallback if coexist cannot arm.
pub fn run_post_boot_ok_native_idle() {
    run_listen(ListenWhen::AfterBootOk);
}

/// Arm native HTTP beside VMX (ADR-013 Phase F). Returns false on skip/fail.
///
/// INVARIANTS:
/// - Does not call `VMXOFF`
/// - DHCP may spin up to [`HOST_NIC_DHCP_MS`] when SNP parked no lease
/// - Scratch is `.bss`, not `FrameAllocator`
pub fn arm_bcm5720_coexist() -> bool {
    if unsafe { COEXIST_ARMED } {
        return true;
    }
    if crate::mgmt::e1000_mmio::qemu_e1000_present() {
        return false;
    }
    if !crate::mgmt::bcm5720_mmio::bcm5720_present() {
        return false;
    }
    let mut device = match Bcm5720Device::init(mgmt_lease::prefer_mac()) {
        Ok(d) => d,
        Err(_) => {
            serial::write_line("boot: WARN — HOST-NIC coexist skip (device init)");
            return false;
        }
    };
    let Some(lease) = bcm_mgmt_lease(&mut device) else {
        serial::write_line(
            "boot: WARN — HOST-NIC coexist skip (no parked SNP lease; native DHCP failed)",
        );
        return false;
    };
    if crate::mgmt::bcm5720_mmio::skip_http_listen_without_lstatus()
        && !crate::mgmt::bcm5720_mmio::bcm5720_phy_link_up()
    {
        serial::write_line("boot: WARN — HOST-NIC BCM5720 skip listen (no LSTATUS; do not curl)");
        return false;
    }
    let mac = device.mac();
    let ip = Ipv4Address::new(lease.ip[0], lease.ip[1], lease.ip[2], lease.ip[3]);
    let gw = if lease.has_router {
        Some(Ipv4Address::new(
            lease.router[0],
            lease.router[1],
            lease.router[2],
            lease.router[3],
        ))
    } else {
        None
    };
    let port = MGMT_HTTP_DEFAULT_PORT;
    let mut config = Config::new(EthernetAddress(mac).into());
    config.random_seed = mac_seed(mac);
    let mut iface = Interface::new(config, &mut device, Instant::from_millis(0));
    iface.update_ip_addrs(|addrs| {
        addrs.clear();
        let _ = addrs.push(IpCidr::new(IpAddress::Ipv4(ip), lease.prefix));
    });
    if let Some(gw) = gw {
        let _ = iface.routes_mut().add_default_ipv4_route(gw);
    }

    // SAFETY: BSP-only coexist session; buffers are .bss.
    // KANI-TARGET: host gate checks wiring; this arm is firmware-only.
    unsafe {
        let sockets =
            SocketSet::new((&mut *core::ptr::addr_of_mut!(COEXIST_SOCK_STORAGE)).as_mut_slice());
        let mut sockets = sockets;
        for i in 0..COEXIST_TCP_SOCKETS {
            let tcp_rx = tcp::SocketBuffer::new(TCP_RX[i].as_mut_slice());
            let tcp_tx = tcp::SocketBuffer::new(TCP_TX[i].as_mut_slice());
            let tcp_handle = sockets.add(tcp::Socket::new(tcp_rx, tcp_tx));
            if sockets
                .get_mut::<tcp::Socket>(tcp_handle)
                .listen(port)
                .is_err()
            {
                serial::write_line("boot: WARN — HOST-NIC coexist skip (tcp bind)");
                return false;
            }
            TCP_HANDLE[i].write(tcp_handle);
            TCP_RT[i] = SlotRt::EMPTY;
            TCP_RT[i].session_ready = true;
            TCP_TLS[i].write(Tls12Listen::empty());
            TCP_TLS[i].assume_init_mut().load_lab_material();
        }
        let udp_sock = udp::Socket::new(
            udp::PacketBuffer::new(
                (&mut *core::ptr::addr_of_mut!(COEXIST_UDP_RX_META)).as_mut_slice(),
                (&mut *core::ptr::addr_of_mut!(COEXIST_UDP_RX_BUF)).as_mut_slice(),
            ),
            udp::PacketBuffer::new(
                (&mut *core::ptr::addr_of_mut!(COEXIST_UDP_TX_META)).as_mut_slice(),
                (&mut *core::ptr::addr_of_mut!(COEXIST_UDP_TX_BUF)).as_mut_slice(),
            ),
        );
        let udp_handle = sockets.add(udp_sock);
        if sockets
            .get_mut::<udp::Socket>(udp_handle)
            .bind(12345u16)
            .is_ok()
        {
            COEXIST_UDP_HANDLE = Some(udp_handle);
        }
        let f3_rx = tcp::SocketBuffer::new(
            (&mut *core::ptr::addr_of_mut!(F3_RX)).as_mut_slice(),
        );
        let f3_tx = tcp::SocketBuffer::new(
            (&mut *core::ptr::addr_of_mut!(F3_TX)).as_mut_slice(),
        );
        F3_HANDLE = Some(sockets.add(tcp::Socket::new(f3_rx, f3_tx)));
        let bk_rx = tcp::SocketBuffer::new((&mut *core::ptr::addr_of_mut!(BK_RX)).as_mut_slice());
        let bk_tx = tcp::SocketBuffer::new((&mut *core::ptr::addr_of_mut!(BK_TX)).as_mut_slice());
        BK_HANDLE = Some(sockets.add(tcp::Socket::new(bk_rx, bk_tx)));
        let nfs_rx = tcp::SocketBuffer::new((&mut *core::ptr::addr_of_mut!(NFS_RX)).as_mut_slice());
        let nfs_tx = tcp::SocketBuffer::new((&mut *core::ptr::addr_of_mut!(NFS_TX)).as_mut_slice());
        NFS_HANDLE = Some(sockets.add(tcp::Socket::new(nfs_rx, nfs_tx)));
        let iscsi_rx0 =
            tcp::SocketBuffer::new((&mut *core::ptr::addr_of_mut!(ISCSI_RX0)).as_mut_slice());
        let iscsi_tx0 =
            tcp::SocketBuffer::new((&mut *core::ptr::addr_of_mut!(ISCSI_TX0)).as_mut_slice());
        let iscsi_rx1 =
            tcp::SocketBuffer::new((&mut *core::ptr::addr_of_mut!(ISCSI_RX1)).as_mut_slice());
        let iscsi_tx1 =
            tcp::SocketBuffer::new((&mut *core::ptr::addr_of_mut!(ISCSI_TX1)).as_mut_slice());
        ISCSI_HANDLES[0] = Some(sockets.add(tcp::Socket::new(iscsi_rx0, iscsi_tx0)));
        ISCSI_HANDLES[1] = Some(sockets.add(tcp::Socket::new(iscsi_rx1, iscsi_tx1)));
        COEXIST_DEVICE.write(device);
        COEXIST_IFACE.write(iface);
        COEXIST_SOCKETS.write(sockets);
        COEXIST_MILLIS = 0;
        COEXIST_TSC0 = crate::arch::cpu::rdtsc();
        COEXIST_PENDING_POWEROFF = false;
        COEXIST_POWEROFF_ARMED_AT_MS = 0;
        COEXIST_POWEROFF_EMPTY_AT_MS = 0;
        COEXIST_PENDING_PANIC = false;
        COEXIST_PANIC_ARMED_AT_MS = 0;
        COEXIST_PANIC_EMPTY_AT_MS = 0;
        tls_session().reset();
        COEXIST_LAST_DIAG = 0;
        COEXIST_LAST_RX_DROP = 0;
        LISTENER_HEALTH.reset();
        LISTENER_HEALTH_AT = 0;
        LISTENER_HOLDOFF_UNTIL = 0;
        LISTENER_RECOVERS = 0;
        COEXIST_PORT = port;
        COEXIST_ARMED = true;
    }

    crate::mgmt::pre_ebs_mgmt::reset_pre_ebs_mgmt();
    serial::write_str("boot: HOST-NIC coexist listening on ");
    write_ipv4(ip);
    serial::write_byte(b':');
    write_u16_dec(port);
    serial::write_line(" (VMX on; ADR-013 Phase F; listen=10)");
    serial::write_str("boot: CURL NOW → https://");
    write_ipv4(ip);
    serial::write_byte(b':');
    write_u16_dec(port);
    serial::write_line("/  (native BCM5720; standing SPA during RayNu-F; SNP is dead)");
    print_tls_wrap_plaintext_note();
    serial::write_line("boot: HINT — COM2 idle after this snapshot (TCP accept / HTTP only)");
    crate::mgmt::bcm5720_mmio::reset_host_nic_frame_dumps();
    print_bcm5720_poll_diag();
    true
}

/// Rate-limited coexist poll for RayNu-F vmexit / USB BOT waits.
///
/// INVARIANTS:
/// - No-op unless [`arm_bcm5720_coexist`] succeeded
/// - At most one [`tick_bcm5720_coexist`] per ~2 ms (TSC)
/// True after [`arm_bcm5720_coexist`] stored the coexist session.
pub fn coexist_session_armed() -> bool {
    // SAFETY: BSP-only flag. The perc SPA wait reads it; it does not arm.
    // KANI-TARGET: host gate checks the wait note, not this flag.
    unsafe { COEXIST_ARMED }
}

pub fn maybe_tick_bcm5720_standing_spa() {
    // SAFETY: BSP-only coexist latch; same session as [`tick_bcm5720_coexist`].
    // KANI-TARGET: host gate checks the call sites, not this flag.
    if !unsafe { COEXIST_ARMED } {
        return;
    }
    let now = crate::arch::cpu::rdtsc();
    let hz = crate::boot::raynu_f_flag::tsc_hz();
    let hz = if hz < 1_000 {
        crate::mgmt::host_nic::COEXIST_TSC_HZ_FALLBACK
    } else {
        hz
    };
    // SAFETY: BSP-only coexist; same session as [`tick_bcm5720_coexist`].
    // KANI-TARGET: host gate checks the call sites, not this TSC latch.
    unsafe {
        let last = LAST_SPA_TICK_TSC;
        if last != 0 && now.wrapping_sub(last) < hz / 500 {
            return;
        }
        LAST_SPA_TICK_TSC = now;
    }
    tick_bcm5720_coexist();
    // One A7 spare sector per standing tick. The guest-off idle loop is
    // not the only caller: iron b75acccc stayed on `saving` while Guest 3
    // ran because this tick never reached the spare write.
    crate::mgmt::megaraid::flush_autostart();
    crate::mgmt::disk_clone::tick_clone();
    crate::mgmt::guest_snap::tick_snap();
    crate::mgmt::megaraid::flush_guest_snap();
    crate::mgmt::megaraid::flush_backup();
    crate::mgmt::megaraid::flush_nfs();
    crate::mgmt::megaraid::flush_iscsi();
    crate::mgmt::megaraid::flush_rbac();
}

fn d10_write_u64(prefix: &str, v: u64) {
    serial::write_str_nowait(prefix);
    let mut buf = [0u8; 20];
    let n = crate::mgmt::host_clock::fmt_u64(v, &mut buf);
    serial::write_str_nowait(core::str::from_utf8(&buf[..n]).unwrap_or("0"));
}

fn d10_ntp_none() {
    serial::write_line_nowait("boot: D10 ntp none");
}

/// One SNTP query after the SPA is up. A fresh reply sets the host clock.
///
/// A reply whose round trip is longer than two seconds was sitting in the
/// RX ring (autostart holds core 0). It is discarded, `SENT` is cleared,
/// and the next tick may send again, up to two retries. Each attempt times
/// out from its own send TSC, not from boot-relative milliseconds.
fn d10_ntp_tick(sockets: &mut SocketSet) {
    use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
    static SENT: AtomicBool = AtomicBool::new(false);
    static DONE: AtomicBool = AtomicBool::new(false);
    static SENT_TSC: AtomicU64 = AtomicU64::new(0);
    static SENDS: AtomicU32 = AtomicU32::new(0);
    if DONE.load(Ordering::Acquire) {
        return;
    }
    let Some(handle) = (unsafe { COEXIST_UDP_HANDLE }) else {
        if !DONE.swap(true, Ordering::AcqRel) {
            d10_ntp_none();
        }
        return;
    };
    let hz = crate::boot::raynu_f_flag::tsc_hz();
    let sock = sockets.get_mut::<udp::Socket>(handle);
    if !SENT.load(Ordering::Acquire) {
        if SENDS.load(Ordering::Acquire) >= crate::mgmt::host_clock::SNTP_MAX_SENDS {
            if !DONE.swap(true, Ordering::AcqRel) {
                d10_ntp_none();
            }
            return;
        }
        let mut req = [0u8; 48];
        crate::mgmt::host_clock::encode_request(&mut req);
        let server = crate::mgmt::host_clock::NTP_SERVER;
        let ip = Ipv4Address::new(server[0], server[1], server[2], server[3]);
        let ep = smoltcp::wire::IpEndpoint::new(IpAddress::Ipv4(ip), 123);
        if sock.send_slice(&req, ep).is_ok() {
            SENT_TSC.store(crate::arch::cpu::rdtsc(), Ordering::Release);
            SENT.store(true, Ordering::Release);
            SENDS.fetch_add(1, Ordering::AcqRel);
            serial::write_line_nowait("boot: D10 ntp query 162.159.200.123");
        }
        return;
    }
    let now = crate::arch::cpu::rdtsc();
    let sent = SENT_TSC.load(Ordering::Acquire);
    if let Ok((data, _)) = sock.recv() {
        if let Some(unix) = crate::mgmt::host_clock::decode_reply(data) {
            let rtt = now.wrapping_sub(sent);
            if !crate::mgmt::host_clock::accept_sntp_rtt(rtt, hz) {
                serial::write_str_nowait("boot: D10 ntp stale rtt_ms=");
                let mut buf = [0u8; 20];
                let ms = crate::mgmt::host_clock::sntp_rtt_ms(rtt, hz);
                let n = crate::mgmt::host_clock::fmt_u64(ms, &mut buf);
                serial::write_str_nowait(core::str::from_utf8(&buf[..n]).unwrap_or("0"));
                serial::write_line_nowait(" (retry; not ISO-INSTALL-OK)");
                SENT.store(false, Ordering::Release);
                if SENDS.load(Ordering::Acquire) >= crate::mgmt::host_clock::SNTP_MAX_SENDS
                    && !DONE.swap(true, Ordering::AcqRel)
                {
                    d10_ntp_none();
                }
                return;
            }
            let mid = crate::mgmt::host_clock::sntp_midpoint_tsc(sent, rtt);
            crate::mgmt::host_clock::note_sync_at(unix, mid);
            d10_write_u64("boot: D10 ntp 162.159.200.123 unix=", unix);
            d10_write_u64(" rtt_ms=", crate::mgmt::host_clock::sntp_rtt_ms(rtt, hz));
            serial::write_line_nowait("");
            DONE.store(true, Ordering::Release);
            return;
        }
    }
    if crate::mgmt::host_clock::sntp_attempt_timed_out(now.wrapping_sub(sent), hz) {
        SENT.store(false, Ordering::Release);
        if SENDS.load(Ordering::Acquire) >= crate::mgmt::host_clock::SNTP_MAX_SENDS
            && !DONE.swap(true, Ordering::AcqRel)
        {
            d10_ntp_none();
        }
    }
}

/// One Redfish poll: Thermal, then Power, then the C16 storage walk on the
/// same socket. Tier 1 is published before storage starts. Idle when iDRAC
/// is not set.
fn f3_redfish_tick(iface: &mut Interface, sockets: &mut SocketSet) {
    use crate::idrac::redfish_live::{
        self, http_complete_eof, parse_power_json, parse_thermal_json, valid_redfish_path,
        WalkStep,
    };
    let cfg = redfish_live::config();
    if !cfg.configured {
        c16_cancel(sockets);
        return;
    }
    // SAFETY: BSP-only coexist session. The F3 socket was added at arm.
    // KANI-TARGET: host tests cover the JSON, not this socket.
    unsafe {
        let Some(handle) = F3_HANDLE else {
            return;
        };
        let now = crate::arch::cpu::rdtsc();
        let hz = crate::boot::raynu_f_flag::tsc_hz().max(1_000_000);
        let now_ms = now / (hz / 1000).max(1);
        if F3_PHASE == 0 {
            let due = redfish_live::poll_due(now_ms, F3_LAST_MS, 60_000);
            if !redfish_live::take_poll_request() && !due {
                return;
            }
            if !f3_begin(iface, sockets, handle, now, true) {
                f3_fail(sockets, handle, now_ms, b"connect");
            }
            return;
        }
        if F3_PHASE >= 3 {
            if C16_TARGET != (cfg.host, cfg.port) {
                c16_cancel(sockets);
                return;
            }
            if now_ms.saturating_sub(C16_START_MS) > C16_WALK_MAX_MS {
                f3_fail(sockets, handle, now_ms, b"budget");
                return;
            }
        }
        if now.wrapping_sub(F3_START) > hz.saturating_mul(10) {
            f3_fail(sockets, handle, now_ms, b"timeout");
            return;
        }
        {
            let sock = sockets.get_mut::<tcp::Socket>(handle);
            if sock.can_recv() {
                let mut buf = [0u8; 1460];
                if let Ok(n) = sock.recv_slice(&mut buf) {
                    if F3_TLS_LIVE && n > 0 {
                        F3_TLS.assume_init_mut().feed_tcp(&buf[..n]);
                    }
                }
            }
        }
        if F3_TLS_LIVE {
            let tls = F3_TLS.assume_init_mut();
            if tls.is_ready() && !F3_SENT {
                let mut req = [0u8; 512];
                let path: &[u8] = if F3_PHASE == 1 {
                    b"/redfish/v1/Chassis/System.Embedded.1/Thermal"
                } else if F3_PHASE == 2 {
                    b"/redfish/v1/Chassis/System.Embedded.1/Power"
                } else {
                    let path = c16_walk().path();
                    if !valid_redfish_path(path) {
                        f3_fail(sockets, handle, now_ms, b"path");
                        return;
                    }
                    path.as_bytes()
                };
                let n = f3_request(&cfg, path, &mut req);
                if n > 0 && tls.send_app(&req[..n]) {
                    F3_SENT = true;
                }
            }
            let mut chunk = [0u8; 2048];
            loop {
                let n = tls.recv_app(&mut chunk);
                if n == 0 {
                    break;
                }
                if F3_HTTP_LEN + n <= F3_HTTP.len() {
                    F3_HTTP[F3_HTTP_LEN..F3_HTTP_LEN + n].copy_from_slice(&chunk[..n]);
                    F3_HTTP_LEN += n;
                } else if F3_PHASE >= 3 {
                    f3_fail(sockets, handle, now_ms, b"size");
                    return;
                }
            }
        }
        if F3_TLS_LIVE && sockets.get::<tcp::Socket>(handle).can_send() {
            let mut out = [0u8; 1460];
            let n = {
                let pending = F3_TLS.assume_init_ref().peek_tcp();
                let n = pending.len().min(out.len());
                out[..n].copy_from_slice(&pending[..n]);
                n
            };
            if n > 0 {
                let sock = sockets.get_mut::<tcp::Socket>(handle);
                if sock.can_send() {
                    if let Ok(sent) = sock.send_slice(&out[..n]) {
                        F3_TLS.assume_init_mut().consume_tcp(sent);
                    }
                }
            }
        }
        let peer_closed = {
            let tls_closed = F3_TLS_LIVE && F3_TLS.assume_init_ref().is_closed();
            let down = !sockets.get::<tcp::Socket>(handle).is_active();
            tls_closed || down
        };
        if F3_HTTP_LEN > 0 {
            if let Some((status, n)) =
                http_complete_eof(&F3_HTTP[..F3_HTTP_LEN], peer_closed, &mut F3_BODY)
            {
                if F3_PHASE >= 3 {
                    f3_abort(sockets, handle);
                    let body = &(&*core::ptr::addr_of!(F3_BODY))[..n];
                    match c16_walk().on_response(status, body) {
                        WalkStep::Next => c16_next(iface, sockets, handle, now_ms),
                        WalkStep::Done => {
                            crate::idrac::hw_events::publish_storage(c16_walk().snap());
                            c16_end(now_ms);
                        }
                        WalkStep::Failed => c16_failed(now_ms),
                    }
                    return;
                }
                if status != 200 {
                    f3_fail(sockets, handle, now_ms, b"http");
                    return;
                }
                let text = core::str::from_utf8(&F3_BODY[..n]).unwrap_or("");
                if F3_PHASE == 1 {
                    match parse_thermal_json(text) {
                        Ok(thermal) => {
                            F3_THERMAL = thermal;
                            f3_abort(sockets, handle);
                            if !f3_begin(iface, sockets, handle, crate::arch::cpu::rdtsc(), false)
                            {
                                f3_fail(sockets, handle, now_ms, b"connect");
                            }
                            return;
                        }
                        Err(_) => {
                            f3_fail(sockets, handle, now_ms, b"parse");
                            return;
                        }
                    }
                } else {
                    match parse_power_json(text) {
                        Ok(power) => {
                            let thermal = F3_THERMAL;
                            let cert = if F3_TLS_LIVE {
                                F3_TLS.assume_init_ref().leaf_cert_sha256()
                            } else {
                                None
                            };
                            f3_abort(sockets, handle);
                            f3_publish(&thermal, &power, cert);
                            F3_LAST_MS = now_ms;
                            F3_PHASE = 0;
                            C16_START_MS = now_ms;
                            C16_TARGET = (cfg.host, cfg.port);
                            c16_walk().start();
                            c16_next(iface, sockets, handle, now_ms);
                            return;
                        }
                        Err(_) => {
                            f3_fail(sockets, handle, now_ms, b"parse");
                            return;
                        }
                    }
                }
            }
        }
        if peer_closed {
            let reason: &[u8] = if F3_SENT { b"eof" } else { b"tls" };
            f3_fail(sockets, handle, now_ms, reason);
        }
    }
}

fn f3_begin(
    iface: &mut Interface,
    sockets: &mut SocketSet,
    handle: SocketHandle,
    now: u64,
    thermal: bool,
) -> bool {
    // SAFETY: caller holds the coexist session. One client socket.
    // KANI-TARGET: F3 connect (outside Proven Core).
    unsafe {
        let sock = sockets.get_mut::<tcp::Socket>(handle);
        sock.abort();
        let cfg = crate::idrac::redfish_live::config();
        F3_SEQ = F3_SEQ.wrapping_add(1);
        let port = 49152 + (F3_SEQ % 16383);
        let ip = Ipv4Address::new(cfg.host[0], cfg.host[1], cfg.host[2], cfg.host[3]);
        let remote = (IpAddress::Ipv4(ip), cfg.port);
        if sock.connect(iface.context(), remote, port).is_err() {
            return false;
        }
        crate::mgmt::tls12_client::Tls12Client::init_in(F3_TLS.as_mut_ptr());
        let tls = F3_TLS.assume_init_mut();
        if cfg.pin_active() {
            tls.set_cert_pin(cfg.cert_pin);
        }
        F3_TLS_LIVE = true;
        F3_PHASE = if thermal { 1 } else { 2 };
        F3_SENT = false;
        F3_HTTP_LEN = 0;
        F3_START = now;
        true
    }
}

fn f3_fail(sockets: &mut SocketSet, handle: SocketHandle, now_ms: u64, reason: &[u8]) {
    f3_abort(sockets, handle);
    // ADR-005: a Tier 2 failure never reaches the Tier 1 error path.
    // SAFETY: BSP-only phase word.
    if unsafe { F3_PHASE } >= 3 {
        // SAFETY: BSP-only walk state.
        unsafe { c16_walk() }.fail(core::str::from_utf8(reason).unwrap_or("err"), None);
        c16_failed(now_ms);
        return;
    }
    crate::idrac::redfish_live::set_error(reason);
    // SAFETY: BSP-only phase word. The next automatic poll waits 60 s.
    unsafe {
        F3_LAST_MS = now_ms;
        F3_PHASE = 0;
    }
    crate::boot::serial::write_str_nowait("boot: F3 redfish err=");
    crate::boot::serial::write_str_nowait(core::str::from_utf8(reason).unwrap_or("err"));
    crate::boot::serial::write_line_nowait("");
}

/// # Safety
/// BSP-only, and the caller holds no other reference to `C16_WALK`.
/// KANI-TARGET: host tests drive `StorageWalk` without the socket.
unsafe fn c16_walk() -> &'static mut crate::idrac::redfish_live::StorageWalk {
    &mut *core::ptr::addr_of_mut!(C16_WALK)
}

/// Open the next storage request. `f3_begin` restarts the 10 s timeout.
fn c16_next(iface: &mut Interface, sockets: &mut SocketSet, handle: SocketHandle, now_ms: u64) {
    let began = f3_begin(iface, sockets, handle, crate::arch::cpu::rdtsc(), false);
    // SAFETY: BSP-only phase word and walk state.
    // KANI-TARGET: C16 phase handoff (outside Proven Core).
    unsafe {
        // Set even when the connect failed, so `f3_fail` stays on Tier 2.
        F3_PHASE = c16_walk().phase().code();
    }
    if !began {
        f3_fail(sockets, handle, now_ms, b"connect");
    }
}

fn c16_failed(now_ms: u64) {
    // SAFETY: BSP-only walk state.
    let snap = unsafe { c16_walk() }.snap();
    crate::idrac::redfish_live::set_storage_error(snap.err_bytes());
    c16_end(now_ms);
}

/// Back to idle. COM2 gets the summary when it differs from the last one.
fn c16_end(now_ms: u64) {
    let mut line = [0u8; 96];
    // SAFETY: BSP-only phase word and walk state.
    // KANI-TARGET: C16 completion (outside Proven Core).
    unsafe {
        F3_LAST_MS = now_ms;
        F3_PHASE = 0;
        let n = crate::idrac::redfish_live::format_c16_line(c16_walk().snap(), &mut line);
        let last = &mut *core::ptr::addr_of_mut!(C16_PRINTED);
        if *last != line {
            *last = line;
            crate::boot::serial::write_line_nowait(
                core::str::from_utf8(&line[..n]).unwrap_or("boot: C16 storage"),
            );
        }
    }
}

/// Drop a walk whose iDRAC target was cleared or replaced.
fn c16_cancel(sockets: &mut SocketSet) {
    // SAFETY: BSP-only phase word and walk state.
    // KANI-TARGET: C16 cancel (outside Proven Core).
    unsafe {
        if F3_PHASE < 3 {
            return;
        }
        if let Some(handle) = F3_HANDLE {
            f3_abort(sockets, handle);
        }
        c16_walk().stop();
        F3_PHASE = 0;
    }
}

fn f3_abort(sockets: &mut SocketSet, handle: SocketHandle) {
    sockets.get_mut::<tcp::Socket>(handle).abort();
    // SAFETY: the client is only read while F3_TLS_LIVE is set.
    unsafe {
        F3_TLS_LIVE = false;
    }
}

struct BkIo<'a, 's> {
    iface: &'a mut Interface,
    sockets: &'a mut SocketSet<'s>,
    handle: SocketHandle,
}

impl crate::mgmt::backup::ExportIo for BkIo<'_, '_> {
    fn connect(&mut self, ip: [u8; 4], port: u16) -> Result<(), &'static str> {
        let sock = self.sockets.get_mut::<tcp::Socket>(self.handle);
        sock.abort();
        // SAFETY: BSP-only backup client sequence.
        let seq = unsafe {
            BK_SEQ = BK_SEQ.wrapping_add(1);
            BK_SEQ
        };
        let local = 57344 + (seq % 4096);
        let remote = (
            IpAddress::Ipv4(Ipv4Address::new(ip[0], ip[1], ip[2], ip[3])),
            port,
        );
        sock.connect(self.iface.context(), remote, local)
            .map_err(|_| "connect")
    }
    fn is_up(&self) -> bool {
        self.sockets.get::<tcp::Socket>(self.handle).may_send()
    }
    fn send(&mut self, data: &[u8]) -> Result<usize, &'static str> {
        let sock = self.sockets.get_mut::<tcp::Socket>(self.handle);
        if !sock.can_send() {
            return Ok(0);
        }
        sock.send_slice(data).map_err(|_| "reset")
    }
    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, &'static str> {
        let sock = self.sockets.get_mut::<tcp::Socket>(self.handle);
        if !sock.can_recv() {
            return Ok(0);
        }
        sock.recv_slice(buf).map_err(|_| "reset")
    }
    fn peer_closed(&self) -> bool {
        !self.sockets.get::<tcp::Socket>(self.handle).is_active()
    }
    fn abort(&mut self) {
        self.sockets.get_mut::<tcp::Socket>(self.handle).abort();
    }
    fn close(&mut self) {
        self.sockets.get_mut::<tcp::Socket>(self.handle).close();
    }
    fn read_disk(&mut self, spare_off: u64, at: u64, buf: &mut [u8]) -> bool {
        crate::mgmt::backup::perc_read_slice(spare_off, at, buf)
    }
    fn now_ms(&self) -> u64 {
        // SAFETY: BSP-only coexist clock, updated at the start of the tick.
        unsafe { COEXIST_MILLIS.max(0) as u64 }
    }
}

/// One non-blocking backup step on the host LOM. Idle when no run is active.
fn tick_backup(iface: &mut Interface, sockets: &mut SocketSet) {
    crate::mgmt::backup::tick_schedule();
    // SAFETY: BSP-only coexist session. The backup socket was added at arm.
    let Some(handle) = (unsafe { BK_HANDLE }) else {
        return;
    };
    if !crate::mgmt::backup::is_running() {
        // A 200 OK path calls close() and must keep the FIN. Abort only when
        // cancel() asked for it, or fail_run already aborted the socket.
        if crate::mgmt::backup::take_sock_abort() {
            let sock = sockets.get_mut::<tcp::Socket>(handle);
            if sock.is_active() {
                sock.abort();
            }
        }
        return;
    }
    let _ = crate::mgmt::backup::take_sock_abort();
    let mut io = BkIo {
        iface,
        sockets,
        handle,
    };
    crate::mgmt::backup::tick_export(&mut io);
}

struct NfsIo<'a, 's> {
    iface: &'a mut Interface,
    sockets: &'a mut SocketSet<'s>,
    handle: SocketHandle,
}

impl crate::mgmt::nfs_store::NfsIo for NfsIo<'_, '_> {
    fn connect(&mut self, ip: [u8; 4], port: u16) -> Result<(), &'static str> {
        let sock = self.sockets.get_mut::<tcp::Socket>(self.handle);
        sock.abort();
        // SAFETY: BSP-only NFS client sequence.
        let seq = unsafe {
            NFS_SEQ = NFS_SEQ.wrapping_add(1);
            NFS_SEQ
        };
        let local = 700 + (seq % 256);
        let remote = (
            IpAddress::Ipv4(Ipv4Address::new(ip[0], ip[1], ip[2], ip[3])),
            port,
        );
        sock.connect(self.iface.context(), remote, local)
            .map_err(|_| "connect")
    }
    fn is_up(&self) -> bool {
        self.sockets.get::<tcp::Socket>(self.handle).may_send()
    }
    fn send(&mut self, data: &[u8]) -> Result<usize, &'static str> {
        let sock = self.sockets.get_mut::<tcp::Socket>(self.handle);
        if !sock.can_send() {
            return Ok(0);
        }
        sock.send_slice(data).map_err(|_| "reset")
    }
    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, &'static str> {
        let sock = self.sockets.get_mut::<tcp::Socket>(self.handle);
        if !sock.can_recv() {
            return Ok(0);
        }
        sock.recv_slice(buf).map_err(|_| "reset")
    }
    fn peer_closed(&self) -> bool {
        !self.sockets.get::<tcp::Socket>(self.handle).is_active()
    }
    fn abort(&mut self) {
        self.sockets.get_mut::<tcp::Socket>(self.handle).abort();
    }
    fn close(&mut self) {
        self.sockets.get_mut::<tcp::Socket>(self.handle).close();
    }
    fn read_disk(&mut self, spare_off: u64, at: u64, buf: &mut [u8]) -> bool {
        crate::mgmt::nfs_store::perc_read_slice(spare_off, at, buf)
    }
    fn write_disk(&mut self, spare_off: u64, at: u64, buf: &[u8]) -> bool {
        crate::mgmt::nfs_store::perc_write_slice(spare_off, at, buf)
    }
    fn now_ms(&self) -> u64 {
        // SAFETY: BSP-only coexist clock, updated at the start of the tick.
        unsafe { COEXIST_MILLIS.max(0) as u64 }
    }
}

/// One non-blocking NFS step on the host LOM. Idle when no op is active.
fn tick_nfs(iface: &mut Interface, sockets: &mut SocketSet) {
    // SAFETY: BSP-only coexist session. The NFS socket was added at arm.
    let Some(handle) = (unsafe { NFS_HANDLE }) else {
        return;
    };
    if !crate::mgmt::nfs_store::is_running() {
        // succeed() calls close() and must keep the FIN. Abort only when
        // fail() asked for it.
        if crate::mgmt::nfs_store::take_sock_abort() {
            let sock = sockets.get_mut::<tcp::Socket>(handle);
            if sock.is_active() {
                sock.abort();
            }
        }
        return;
    }
    let _ = crate::mgmt::nfs_store::take_sock_abort();
    let mut io = NfsIo {
        iface,
        sockets,
        handle,
    };
    crate::mgmt::nfs_store::tick_nfs(&mut io);
}

struct IscsiIo<'a, 's> {
    iface: &'a mut Interface,
    sockets: &'a mut SocketSet<'s>,
}

impl IscsiIo<'_, '_> {
    fn handle(&self, path: u8) -> Option<SocketHandle> {
        // SAFETY: BSP-only coexist session. Handles were added at arm.
        unsafe { ISCSI_HANDLES.get(path as usize).copied().flatten() }
    }
}

impl crate::mgmt::iscsi_store::IscsiIo for IscsiIo<'_, '_> {
    fn connect(&mut self, path: u8, ip: [u8; 4], port: u16) -> Result<(), &'static str> {
        let Some(handle) = self.handle(path) else {
            return Err("connect");
        };
        let sock = self.sockets.get_mut::<tcp::Socket>(handle);
        sock.abort();
        // SAFETY: BSP-only iSCSI client sequence.
        let seq = unsafe {
            ISCSI_SEQ = ISCSI_SEQ.wrapping_add(1);
            ISCSI_SEQ
        };
        let local = 61440 + (seq % 4094);
        let remote = (
            IpAddress::Ipv4(Ipv4Address::new(ip[0], ip[1], ip[2], ip[3])),
            port,
        );
        sock.connect(self.iface.context(), remote, local)
            .map_err(|_| "connect")
    }
    fn is_up(&self, path: u8) -> bool {
        let Some(handle) = self.handle(path) else {
            return false;
        };
        self.sockets.get::<tcp::Socket>(handle).may_send()
    }
    fn send(&mut self, path: u8, data: &[u8]) -> Result<usize, &'static str> {
        let Some(handle) = self.handle(path) else {
            return Err("reset");
        };
        let sock = self.sockets.get_mut::<tcp::Socket>(handle);
        if !sock.can_send() {
            return Ok(0);
        }
        sock.send_slice(data).map_err(|_| "reset")
    }
    fn recv(&mut self, path: u8, buf: &mut [u8]) -> Result<usize, &'static str> {
        let Some(handle) = self.handle(path) else {
            return Err("reset");
        };
        let sock = self.sockets.get_mut::<tcp::Socket>(handle);
        if !sock.can_recv() {
            return Ok(0);
        }
        sock.recv_slice(buf).map_err(|_| "reset")
    }
    fn peer_closed(&self, path: u8) -> bool {
        let Some(handle) = self.handle(path) else {
            return true;
        };
        !self.sockets.get::<tcp::Socket>(handle).is_active()
    }
    fn abort(&mut self, path: u8) {
        if let Some(handle) = self.handle(path) {
            self.sockets.get_mut::<tcp::Socket>(handle).abort();
        }
    }
    fn close(&mut self, path: u8) {
        if let Some(handle) = self.handle(path) {
            self.sockets.get_mut::<tcp::Socket>(handle).close();
        }
    }
    fn read_disk(&mut self, spare_off: u64, at: u64, buf: &mut [u8]) -> bool {
        crate::mgmt::iscsi_store::perc_read_slice(spare_off, at, buf)
    }
    fn write_disk(&mut self, spare_off: u64, at: u64, buf: &[u8]) -> bool {
        crate::mgmt::iscsi_store::perc_write_slice(spare_off, at, buf)
    }
    fn now_ms(&self) -> u64 {
        // SAFETY: BSP-only coexist clock, updated at the start of the tick.
        unsafe { COEXIST_MILLIS.max(0) as u64 }
    }
}

/// One non-blocking iSCSI step on the host LOM. Idle when no op is active.
fn tick_iscsi(iface: &mut Interface, sockets: &mut SocketSet) {
    // SAFETY: BSP-only coexist session. The iSCSI sockets were added at arm.
    if unsafe { ISCSI_HANDLES[0] }.is_none() {
        return;
    }
    let mut io = IscsiIo { iface, sockets };
    crate::mgmt::iscsi_store::tick_iscsi(&mut io);
}

fn f3_request(cfg: &crate::idrac::redfish_live::IdracConfig, path: &[u8], out: &mut [u8]) -> usize {
    let mut n = 0usize;
    let mut put = |s: &[u8]| {
        if n + s.len() <= out.len() {
            out[n..n + s.len()].copy_from_slice(s);
            n += s.len();
        }
    };
    put(b"GET ");
    put(path);
    put(b" HTTP/1.1\r\nHost: ");
    let mut ipb = [0u8; 32];
    let ipn = f3_fmt_ip(&cfg.host, cfg.port, &mut ipb);
    put(&ipb[..ipn]);
    put(b"\r\nAuthorization: Basic ");
    let mut tok = [0u8; 160];
    let ul = cfg.user_len as usize;
    let pl = cfg.pass_len as usize;
    if let Some(tn) = crate::idrac::redfish_live::basic_token(&cfg.user[..ul], &cfg.pass[..pl], &mut tok)
    {
        put(&tok[..tn]);
    }
    put(b"\r\nConnection: close\r\nAccept: application/json\r\n\r\n");
    n
}

fn f3_fmt_ip(host: &[u8; 4], port: u16, out: &mut [u8]) -> usize {
    let mut n = 0usize;
    for (i, oct) in host.iter().enumerate() {
        if i > 0 && n < out.len() {
            out[n] = b'.';
            n += 1;
        }
        let mut buf = [0u8; 3];
        let mut v = *oct;
        let mut k = 3;
        if v == 0 {
            k = 2;
            buf[2] = b'0';
        }
        while v > 0 {
            k -= 1;
            buf[k] = b'0' + (v % 10);
            v /= 10;
        }
        let dig = &buf[k..];
        if n + dig.len() <= out.len() {
            out[n..n + dig.len()].copy_from_slice(dig);
            n += dig.len();
        }
    }
    if n < out.len() {
        out[n] = b':';
        n += 1;
    }
    let mut buf = [0u8; 5];
    let mut v = port;
    let mut k = 5;
    if v == 0 {
        k = 4;
        buf[4] = b'0';
    }
    while v > 0 {
        k -= 1;
        buf[k] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    if n + (5 - k) <= out.len() {
        out[n..n + 5 - k].copy_from_slice(&buf[k..]);
        n += 5 - k;
    }
    n
}

fn f3_publish(
    thermal: &crate::idrac::redfish_live::ThermalSnap,
    power: &crate::idrac::redfish_live::PowerSnap,
    cert: Option<[u8; 32]>,
) {
    use crate::idrac::HealthState;
    let rank = |h: HealthState| match h {
        HealthState::Critical => 2,
        HealthState::Warning => 1,
        _ => 0,
    };
    let mut max_c = 0i16;
    let mut thermal_worst = 0u8;
    for i in 0..thermal.temp_n as usize {
        if thermal.temps[i].reading_celsius > max_c {
            max_c = thermal.temps[i].reading_celsius;
        }
        let v = rank(thermal.temps[i].health);
        if v > thermal_worst {
            thermal_worst = v;
        }
    }
    let mut max_rpm = 0u32;
    for i in 0..thermal.fan_n as usize {
        if thermal.fans[i].reading_rpm > max_rpm {
            max_rpm = thermal.fans[i].reading_rpm;
        }
        let v = rank(thermal.fans[i].health);
        if v > thermal_worst {
            thermal_worst = v;
        }
    }
    let mut ok = 0u8;
    let mut psu_worst = 0u8;
    for i in 0..power.psu_n as usize {
        if power.psus[i].present && power.psus[i].health == HealthState::Ok {
            ok = ok.saturating_add(1);
        }
        let v = rank(power.psus[i].health);
        if v > psu_worst {
            psu_worst = v;
        }
    }
    let unix = crate::mgmt::host_clock::wall_unix_now().unwrap_or(0);
    crate::idrac::redfish_live::publish_tier1(thermal, power, unix, cert);
    crate::idrac::hw_events::note_redfish_snapshot(
        max_c.max(0) as u16,
        thermal_worst,
        psu_worst,
        ok,
        power.psu_n,
    );
    // SAFETY: last printed health word. BSP only.
    let word = (u64::from(thermal_worst) << 40)
        | (u64::from(psu_worst) << 32)
        | u64::from(ok) << 16
        | u64::from(power.psu_n);
    let first = unsafe { F3_PRINTED == 0 || F3_PRINTED != word };
    if first {
        unsafe {
            F3_PRINTED = word;
        }
        f3_print(thermal.temp_n, max_c, thermal.fan_n, max_rpm, ok, power.psu_n, power.total_watts);
    }
}

fn f3_print(temps: u8, max_c: i16, fans: u8, max_rpm: u32, ok: u8, npsu: u8, watts: u32) {
    use crate::boot::serial;
    serial::write_str_nowait("boot: F3 redfish ok temps=");
    f3_dec(u64::from(temps));
    serial::write_str_nowait(" max_c=");
    f3_dec(max_c.max(0) as u64);
    serial::write_str_nowait(" fans=");
    f3_dec(u64::from(fans));
    serial::write_str_nowait(" max_rpm=");
    f3_dec(u64::from(max_rpm));
    serial::write_str_nowait(" psus=");
    f3_dec(u64::from(ok));
    serial::write_str_nowait("/");
    f3_dec(u64::from(npsu));
    serial::write_str_nowait(" watts=");
    f3_dec(u64::from(watts));
    serial::write_line_nowait("");
}

fn f3_dec(mut v: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    if v == 0 {
        i -= 1;
        buf[i] = b'0';
    }
    while v > 0 && i > 0 {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    crate::boot::serial::write_str_nowait(core::str::from_utf8(&buf[i..]).unwrap_or("0"));
}

/// Bytes still queued on every coexist TCP socket.
///
/// # Safety
/// [`COEXIST_TCP_HANDLE`] filled by [`arm_bcm5720_coexist`]. BSP-only.
unsafe fn tcp_send_queued(sockets: &SocketSet) -> usize {
    let mut n = 0usize;
    for i in 0..COEXIST_TCP_SOCKETS {
        let handle = TCP_HANDLE[i].assume_init();
        n = n.saturating_add(sockets.get::<tcp::Socket>(handle).send_queue());
    }
    n
}

/// If nothing is in LISTEN, listen on an idle socket. Does not abort a session.
///
/// A SYN with no listener is a reset in the same millisecond. This runs
/// before `poll`.
///
/// # Safety
/// [`TCP_HANDLE`] filled. BSP-only.
unsafe fn ensure_listener(sockets: &mut SocketSet) {
    let mut view = [SockView {
        listening: false,
        active: false,
        kept: false,
        announced: false,
    }; COEXIST_TCP_SOCKETS];
    for i in 0..COEXIST_TCP_SOCKETS {
        let handle = TCP_HANDLE[i].assume_init();
        let sock = sockets.get::<tcp::Socket>(handle);
        let rt = TCP_RT[i];
        view[i] = SockView {
            listening: sock.is_listening(),
            active: sock.is_active(),
            kept: rt.kept,
            announced: rt.announced,
        };
    }
    loop {
        let Some(i) = idle_listen_slot(&view, COEXIST_LISTEN_RESERVE) else {
            return;
        };
        let handle = TCP_HANDLE[i].assume_init();
        let sock = sockets.get_mut::<tcp::Socket>(handle);
        if sock.listen(COEXIST_PORT).is_err() {
            return;
        }
        view[i].listening = true;
        note_slot("boot: HOST-NIC listen up", i);
    }
}

/// Abort, drop the TLS session back to the saved key, and listen again.
///
/// # Safety
/// [`COEXIST_TCP_HANDLE`] was armed. BSP-only.
unsafe fn session_relisten(sockets: &mut SocketSet, i: usize, msg: &str) {
    let handle = TCP_HANDLE[i].assume_init();
    let sock = sockets.get_mut::<tcp::Socket>(handle);
    sock.abort();
    let _ = sock.listen(COEXIST_PORT);
    TCP_TLS[i].assume_init_mut().reset();
    TCP_RT[i] = SlotRt::EMPTY;
    TCP_RT[i].session_ready = true;
    note_slot(msg, i);
}

fn note_slot(msg: &str, slot: usize) {
    serial::write_str_nowait(msg);
    serial::write_str_nowait(" slot=");
    serial::write_byte_nowait(b'0' + slot.min(9) as u8);
    serial::write_byte_nowait(b'\n');
}

/// One scheduler-quantum NIC/HTTP step. No-op if not armed. Does not spin.
pub fn tick_bcm5720_coexist() {
    if !unsafe { COEXIST_ARMED } {
        return;
    }
    // SAFETY: BSP-only; armed once before ticks; guests are VMEXITed here.
    // HTTP codec uses the leaked PRE-EBS tables (reset at arm). Not NIC MMIO.
    // KANI-TARGET: host tests cover bounded_poll, not this firmware session.
    unsafe {
        let device = COEXIST_DEVICE.assume_init_mut();
        let iface = COEXIST_IFACE.assume_init_mut();
        let sockets = COEXIST_SOCKETS.assume_init_mut();
        let out = &mut *core::ptr::addr_of_mut!(COEXIST_HTTP_OUT);
        let wrap = &mut *core::ptr::addr_of_mut!(COEXIST_WRAP_OUT);
        COEXIST_MILLIS = coexist_millis_from_tsc(
            COEXIST_TSC0,
            crate::arch::cpu::rdtsc(),
            crate::boot::raynu_f_flag::tsc_hz(),
        );
        let millis = COEXIST_MILLIS;
        let ts = Instant::from_millis(millis);
        ensure_listener(sockets);
        // ADR-021 D5: both LOM links, twice a second, idle or under a guest.
        crate::mgmt::bcm5720_mmio::host_link_tick();
        let _ = bounded_poll(HOST_NIC_POLL_BUDGET, || {
            matches!(
                iface.poll(ts, device, sockets),
                smoltcp::iface::PollResult::SocketStateChanged
            )
        });
        d10_ntp_tick(sockets);
        f3_redfish_tick(iface, sockets);
        tick_backup(iface, sockets);
        tick_nfs(iface, sockets);
        tick_iscsi(iface, sockets);

        let mut skip_accept = false;
        if COEXIST_PENDING_PANIC {
            let _ = iface.poll(Instant::from_millis(millis + 1), device, sockets);
            let queued = tcp_send_queued(sockets);
            let armed_for = millis.saturating_sub(COEXIST_PANIC_ARMED_AT_MS);
            if queued == 0 {
                if COEXIST_PANIC_EMPTY_AT_MS == 0 {
                    COEXIST_PANIC_EMPTY_AT_MS = millis;
                }
            } else {
                COEXIST_PANIC_EMPTY_AT_MS = 0;
            }
            let drained = COEXIST_PANIC_EMPTY_AT_MS != 0
                && millis.saturating_sub(COEXIST_PANIC_EMPTY_AT_MS) >= 8;
            let forced = armed_for >= 2000;
            if drained || forced {
                // H2: reboot_after_dump does ResetType::COLD after VMXOFF.
                if !crate::mgmt::host_panic::reboot_after_dump("spa") {
                    COEXIST_PENDING_PANIC = false;
                    COEXIST_PANIC_ARMED_AT_MS = 0;
                    COEXIST_PANIC_EMPTY_AT_MS = 0;
                    crate::mgmt::host_panic::clear_request();
                }
            }
            skip_accept = true;
        }
        if COEXIST_PENDING_POWEROFF {
            let _ = iface.poll(Instant::from_millis(millis + 1), device, sockets);
            let queued = tcp_send_queued(sockets);
            let armed_for = millis.saturating_sub(COEXIST_POWEROFF_ARMED_AT_MS);
            if queued == 0 {
                if COEXIST_POWEROFF_EMPTY_AT_MS == 0 {
                    COEXIST_POWEROFF_EMPTY_AT_MS = millis;
                }
            } else {
                COEXIST_POWEROFF_EMPTY_AT_MS = 0;
            }
            let drained = COEXIST_POWEROFF_EMPTY_AT_MS != 0
                && millis.saturating_sub(COEXIST_POWEROFF_EMPTY_AT_MS) >= 8;
            // A stuck TX queue must not leave the page up with the latch set.
            let forced = armed_for >= 2000;
            if drained || forced {
                if forced && !drained {
                    serial::write_line_nowait(
                        "boot: SPA host power-off TX still queued; shutting down",
                    );
                }
                if !spa_host_poweroff_after_drain() {
                    COEXIST_PENDING_POWEROFF = false;
                    COEXIST_POWEROFF_ARMED_AT_MS = 0;
                    COEXIST_POWEROFF_EMPTY_AT_MS = 0;
                    crate::mgmt::host_power::clear_spa_poweroff();
                }
            }
            skip_accept = true;
        }
        let mut did_exchange = false;
        let mut did_keepalive = false;
        if !skip_accept {
            for i in 0..COEXIST_TCP_SOCKETS {
                let handle = TCP_HANDLE[i].assume_init();
                let mut rt = TCP_RT[i];
                let mut relisten: Option<&'static str> = None;
                {
                    let session = TCP_TLS[i].assume_init_mut();
                    let sock = sockets.get_mut::<tcp::Socket>(handle);
                    if rt.pending_close {
                        let queued = sock.send_queue();
                        let armed_for = millis.saturating_sub(rt.close_armed_at_ms);
                        if rt.fin_sent {
                            // FIN is in flight. Listen again when the socket
                            // finishes, or abort if the peer never does.
                            if !sock.is_open() || armed_for >= COEXIST_CLOSE_FORCE_MS {
                                relisten = Some("boot: HOST-NIC TCP re-listen after HTTP");
                            }
                        } else if queued == 0 {
                            if rt.drain_empty_at_ms == 0 {
                                rt.drain_empty_at_ms = millis;
                            }
                            // drain TX before reclaim, then abort() — not close().
                            // That comment is the failure path below. A finished
                            // reply uses FIN, not RST. abort() after the drain
                            // made Firefox drop the page (iron d3faa4d7:
                            // re-listen after HTTP, browser "Unable to connect").
                            // 8 ms of later ticks, not a spin inside this vmexit.
                            // A queue that never hits 0 used to hold the only
                            // slot forever (iron 6dc1f554). Force gives it back.
                            if millis.saturating_sub(rt.drain_empty_at_ms) >= 8 {
                                sock.close();
                                rt.fin_sent = true;
                                rt.close_armed_at_ms = millis;
                                session.reset();
                            }
                        } else if armed_for >= COEXIST_CLOSE_FORCE_MS {
                            relisten = Some("boot: HOST-NIC TCP re-listen after HTTP (tx forced)");
                        } else {
                            rt.drain_empty_at_ms = 0;
                        }
                    } else {
                        if !sock.is_open() {
                            let was_up = rt.announced || rt.kept;
                            session.reset();
                            rt.announced = false;
                            rt.kept = false;
                            rt.accept_at_ms = 0;
                            let _ = sock.listen(COEXIST_PORT);
                            if was_up {
                                relisten = Some("boot: HOST-NIC TCP re-listen after HTTP");
                            }
                        } else if !sock.is_active() && !sock.is_listening() {
                            let _ = sock.listen(COEXIST_PORT);
                        }
                        if relisten.is_none() && sock.is_active() && !rt.announced {
                            note_slot("boot: HOST-NIC TCP accept — client connected", i);
                            rt.announced = true;
                            rt.accept_at_ms = millis;
                            // A kept session must not reset here. First accept only.
                            if !rt.kept {
                                session.reset();
                            }
                        }
                        if relisten.is_none() && sock.can_recv() {
                            // Ok(0) is an empty read. Peer FIN is CloseWait
                            // (!may_recv && may_send), not Ok(0). smoltcp 0.13.
                            recv_tls(session, sock);
                        }
                        if relisten.is_none() {
                            drain_tls(session, sock, wrap);
                            let headers_done = session.take_http().is_some();
                            let peer_fin = (rt.announced || rt.kept)
                                && sock.is_active()
                                && !sock.may_recv()
                                && sock.may_send();
                            let mut close_this = false;
                            let mut keepalive_this = false;
                            if headers_done && sock.can_send() {
                                match wrap_session_try_exchange(session, sock, out, wrap) {
                                    Some(true) => {
                                        did_exchange = true;
                                        close_this = true;
                                    }
                                    Some(false) => {
                                        did_exchange = true;
                                        if peer_fin {
                                            close_this = true;
                                        } else {
                                            keepalive_this = true;
                                            did_keepalive = true;
                                            rt.kept = true;
                                            rt.last_http_ms = millis;
                                        }
                                    }
                                    None => {}
                                }
                            } else if peer_fin {
                                relisten = Some("boot: HOST-NIC TCP re-listen after HTTP");
                            } else if session.handshake_failed() {
                                relisten =
                                    Some("boot: WARN — HOST-NIC TLS handshake fail; re-listen");
                            } else if !rt.kept
                                && http_accept_should_idle_abort(
                                    rt.announced,
                                    headers_done,
                                    millis.saturating_sub(rt.accept_at_ms),
                                    http_accept_idle_limit_ms(
                                        session.handshake_waiting_client_hello()
                                            && !session.rx_pending(),
                                    ),
                                )
                            {
                                relisten = Some("boot: WARN — HOST-NIC TCP idle abort; re-listen");
                            }
                            if relisten.is_none()
                                && http_reply_should_give_up(
                                    rt.kept || keepalive_this,
                                    rt.announced,
                                    headers_done,
                                    millis.saturating_sub(rt.accept_at_ms),
                                    HOST_NIC_HTTP_IDLE_MS,
                                )
                            {
                                // Headers arrived and the reply never became a
                                // kept session. idle abort does not cover that.
                                // Iron `1da151be`: every slot stayed established
                                // and the next SYN was reset.
                                relisten =
                                    Some("boot: WARN — HOST-NIC TCP reply stalled; re-listen");
                            }
                            if rt.kept
                                && !rt.pending_close
                                && !COEXIST_PENDING_POWEROFF
                                && !COEXIST_PENDING_PANIC
                                && !keepalive_this
                                && coexist_keepalive_idle(
                                    millis,
                                    rt.last_http_ms,
                                    COEXIST_KEEPALIVE_IDLE_MS,
                                )
                            {
                                close_this = true;
                            }
                            if close_this
                                && relisten.is_none()
                                && !crate::mgmt::host_power::spa_poweroff_latched()
                                && !crate::mgmt::host_panic::requested()
                            {
                                // Drain, then FIN. abort() without drain
                                // RSTs Firefox on the last TLS record.
                                rt.pending_close = true;
                                rt.close_armed_at_ms = millis;
                                rt.drain_empty_at_ms = 0;
                                rt.kept = false;
                            }
                        }
                    }
                }
                if let Some(msg) = relisten {
                    session_relisten(sockets, i, msg);
                } else {
                    TCP_RT[i] = rt;
                }
            }
            // A kept session stays up. [`ensure_listener`] runs before poll
            // so a SYN still has a socket in LISTEN. Iron `87bee04b` FINed
            // a live session to free a listener and the reload landed in that FIN.
        }
        let library_exchange = crate::mgmt::iso_library::take_exchange_quiet();
        // Linux owns COM2 for the installer. A kept SPA poll is not a COM2
        // line. The first exchange and the first keep-alive still print.
        let guest_console = serial::linux_high_half();
        let note_http = !library_exchange && !guest_console;
        if did_exchange {
            if note_http
                && !COEXIST_HTTP_EXCHANGE_NOTED.swap(true, core::sync::atomic::Ordering::AcqRel)
            {
                serial::write_line_nowait("boot: HOST-NIC HTTP exchange ok");
                pci_census::print_host_nic_exchange_ok_marker();
            }
            let _ = maybe_print_iron_tls_ok(true, true);
            if take_spa_keys_injected() {
                let _ = maybe_print_iron_console_ok(true, true);
            }
            if crate::mgmt::host_power::spa_poweroff_latched() {
                // 200 is already queued. Drain on later ticks, then shutdown.
                // Do not re-listen: a second handshake is the chassis-off.
                COEXIST_PENDING_POWEROFF = true;
                COEXIST_POWEROFF_ARMED_AT_MS = millis;
                COEXIST_POWEROFF_EMPTY_AT_MS = 0;
            }
            if crate::mgmt::host_panic::requested() {
                COEXIST_PENDING_PANIC = true;
                COEXIST_PANIC_ARMED_AT_MS = millis;
                COEXIST_PANIC_EMPTY_AT_MS = 0;
            }
            let _ = iface.poll(Instant::from_millis(millis + 1), device, sockets);
        }
        if did_keepalive
            && note_http
            && !COEXIST_HTTP_KEEPALIVE_NOTED.swap(true, core::sync::atomic::Ordering::AcqRel)
        {
            serial::write_line_nowait("boot: HOST-NIC HTTP keep-alive");
        }
        if millis - COEXIST_LAST_DIAG >= 5000 {
            COEXIST_LAST_DIAG = millis;
            if let Some(d) = crate::mgmt::bcm5720_mmio::bcm5720_poll_diag() {
                if d.rx_drop > COEXIST_LAST_RX_DROP {
                    serial::write_line("boot: WARN — HOST-NIC BCM5720 rx_drop rose");
                    print_bcm5720_poll_diag();
                }
                COEXIST_LAST_RX_DROP = d.rx_drop;
            }
        }
        listener_health_tick(sockets, millis);
    }
}

/// Sample function 0 once a second. On [`ListenerHealth::Stalled`], rebuild
/// its rings and put the one session back in LISTEN. Function 1 is not written.
///
/// # Safety
/// [`COEXIST_ARMED`] and [`COEXIST_TCP_HANDLE`] filled. BSP-only.
unsafe fn listener_health_tick(sockets: &mut SocketSet, millis: i64) {
    if crate::mgmt::port_roles::is_single_port() {
        return;
    }
    use crate::mgmt::listener_health::{
        ListenerHealth, LISTENER_RECOVER_CAP, LISTENER_RECOVER_HOLDOFF_MS, LISTENER_SAMPLE_MS,
    };
    if millis < LISTENER_HOLDOFF_UNTIL {
        return;
    }
    if LISTENER_HEALTH_AT != 0 && millis.saturating_sub(LISTENER_HEALTH_AT) < LISTENER_SAMPLE_MS {
        return;
    }
    LISTENER_HEALTH_AT = millis;
    let Some(sample) = crate::mgmt::bcm5720_mmio::spa_listener_sample() else {
        return;
    };
    let health = LISTENER_HEALTH.observe(sample, crate::mgmt::bcm5720_mmio::egress_armed());
    if health != ListenerHealth::Stalled || LISTENER_RECOVERS >= LISTENER_RECOVER_CAP {
        return;
    }
    if COEXIST_PENDING_POWEROFF || COEXIST_PENDING_PANIC {
        return;
    }
    LISTENER_RECOVERS = LISTENER_RECOVERS.saturating_add(1);
    let rebuilt = crate::mgmt::bcm5720_mmio::rebuild_spa_rings();
    if rebuilt {
        for i in 0..COEXIST_TCP_SOCKETS {
            session_relisten(sockets, i, "boot: HOST-NIC TCP re-listen after :38 recover");
        }
    }
    LISTENER_HEALTH.reset();
    LISTENER_HOLDOFF_UNTIL = millis.saturating_add(LISTENER_RECOVER_HOLDOFF_MS);
    crate::audit_log!(crate::audit::AuditEvent::MgmtRestarted {
        generation: u32::from(LISTENER_RECOVERS),
        kind: 4,
    });
    serial::write_str_nowait("boot: HOST-NIC :38 recover n=");
    write_u32_nowait(u32::from(LISTENER_RECOVERS));
    serial::write_str_nowait(if rebuilt { " ok rx=" } else { " fail rx=" });
    write_u32_nowait(sample.mac_rx);
    serial::write_str_nowait(" rxp=");
    write_u32_nowait(u32::from(sample.rx_prod));
    serial::write_str_nowait(" rxc=");
    write_u32_nowait(u32::from(sample.rx_cons));
    serial::write_str_nowait(" tx=");
    write_u32_nowait(sample.mac_tx);
    serial::write_str_nowait(" txp=");
    write_u32_nowait(u32::from(sample.tx_prod));
    serial::write_str_nowait(" txc=");
    write_u32_nowait(u32::from(sample.tx_cons));
    serial::write_str_nowait(" frames=");
    write_u32_nowait(sample.rx_ok);
    serial::write_byte_nowait(b'\n');
}

fn write_u32_nowait(mut n: u32) {
    let mut buf = [0u8; 10];
    let mut i = 10;
    if n == 0 {
        serial::write_byte_nowait(b'0');
        return;
    }
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    for &b in &buf[i..] {
        serial::write_byte_nowait(b);
    }
}

fn run_listen(when: ListenWhen) {
    if crate::mgmt::e1000_mmio::qemu_e1000_present() {
        listen_with_retries(when, NicKind::E1000);
        return;
    }
    if crate::mgmt::bcm5720_mmio::bcm5720_present() {
        match when {
            ListenWhen::AfterEbs => {
                bringup_bcm5720_post_ebs();
                if arm_bcm5720_coexist() {
                    serial::write_line(
                        "boot: HOST-NIC standing SPA armed (ticks during RayNu-F; SNP is dead)",
                    );
                } else {
                    serial::write_line(
                        "boot: WARN — HOST-NIC standing SPA arm failed; bounded window fallback",
                    );
                    listen_with_retries(when, NicKind::Bcm5720);
                }
            }
            ListenWhen::AfterBootOk => listen_with_retries(when, NicKind::Bcm5720),
        }
        return;
    }
    if matches!(when, ListenWhen::AfterBootOk) {
        if let Some((v, d)) = pci_census::census_pick() {
            serial::write_str("boot: HOST-NIC idle: no native Device for census vid:did=");
            write_hex_u16(v);
            serial::write_byte(b':');
            write_hex_u16(d);
            serial::write_line(" (Phase D waits on this id; do not guess LOM)");
        }
    }
}

/// Steal BCM5720 analog immediately after EBS, then HTTPS-listen before
/// RayNu-F (guest USB I/O must not run first). Iron 2026-08-19 complete COM2
/// (`1404f055`): both funcs `cand bmsr=7949` then `CORECLK_RESET` without
/// BMCR still `link=timeout`. AfterBootOk listen is skipped without `LSTATUS`.
fn bringup_bcm5720_post_ebs() {
    let prefer = mgmt_lease::prefer_mac();
    serial::write_line("boot: HOST-NIC BCM5720 post-EBS bring-up (keep analog before guest path)");
    match Bcm5720Device::init(prefer) {
        Ok(dev) => {
            serial::write_str("boot: HOST-NIC BCM5720 post-EBS Device MAC=");
            write_mac(dev.mac());
            serial::write_line(" (HTTPS window before RayNu-F)");
        }
        Err(_) => {
            serial::write_line(
                "boot: WARN — HOST-NIC BCM5720 post-EBS bring-up failed (BOOT-OK will retry)",
            );
        }
    }
}

#[derive(Clone, Copy)]
enum NicKind {
    E1000,
    Bcm5720,
}

fn listen_with_retries(when: ListenWhen, kind: NicKind) {
    // SAFETY: BSP-only; arena is not the NIC DMA region.
    // KANI-TARGET: host tests cover MgmtArena reset, not this listen loop.
    let arena = unsafe { &mut *core::ptr::addr_of_mut!(MGMT_ARENA) };
    for attempt in 0u32..3 {
        arena.reset();
        let result = match kind {
            NicKind::E1000 => listen_e1000(MGMT_HTTP_DEFAULT_PORT, when, arena),
            NicKind::Bcm5720 => listen_bcm5720(MGMT_HTTP_DEFAULT_PORT, when, arena),
        };
        match result {
            Ok(()) => return,
            Err(e) => {
                let kind_u8 = fatal_kind(e);
                crate::audit_log!(crate::audit::AuditEvent::MgmtRestarted {
                    generation: arena.generation(),
                    kind: kind_u8,
                });
                serial::write_str("boot: WARN — HOST-NIC MgmtFatal (");
                serial::write_str(fatal_name(e));
                serial::write_str(") attempt=");
                write_u16_dec(attempt as u16);
                serial::write_line("; arena reset, retry");
                arena.reset();
            }
        }
    }
    serial::write_line("boot: WARN — HOST-NIC listen gave up after MgmtFatal retries");
}

fn fatal_name(e: MgmtFatal) -> &'static str {
    match e {
        MgmtFatal::Device => "device",
        MgmtFatal::Bind => "tcp bind",
        MgmtFatal::ArenaExhausted => "arena exhausted",
        MgmtFatal::Induced => "induced",
    }
}

fn fatal_kind(e: MgmtFatal) -> u8 {
    match e {
        MgmtFatal::Device => 0,
        MgmtFatal::Bind => 1,
        MgmtFatal::ArenaExhausted => 2,
        MgmtFatal::Induced => 3,
    }
}

/// Standing SPA address. A restored static record replaces the lease IP
/// and keeps the device MAC. No record keeps DHCP. Prints the D9 line.
fn bcm_mgmt_lease(device: &mut Bcm5720Device) -> Option<mgmt_lease::ParkedMgmtLease> {
    let mac = device.mac();
    let parked = mgmt_lease::load_usable().filter(|p| p.mac == mac);
    match crate::mgmt::host_addr::choose(mac, MGMT_HTTP_DEFAULT_PORT, parked) {
        crate::mgmt::host_addr::LeaseChoice::Static { lease, addr } => {
            say_d9_static(&addr);
            crate::mgmt::host_addr::note_using_static(addr);
            Some(lease)
        }
        crate::mgmt::host_addr::LeaseChoice::Parked(lease) => {
            say_d9_dhcp();
            crate::mgmt::host_addr::note_using_dhcp(lease);
            Some(lease)
        }
        crate::mgmt::host_addr::LeaseChoice::NeedDhcp => {
            let lease = dhcp_bcm5720(device)?;
            say_d9_dhcp();
            crate::mgmt::host_addr::note_using_dhcp(lease);
            Some(lease)
        }
    }
}

fn say_d9_static(addr: &crate::mgmt::host_addr::StaticAddr) {
    serial::write_str("boot: D9 host addr static ");
    write_ipv4(Ipv4Address::new(
        addr.ip[0], addr.ip[1], addr.ip[2], addr.ip[3],
    ));
    serial::write_byte(b'/');
    write_u16_dec(u16::from(addr.prefix));
    serial::write_str(" gw=");
    write_ipv4(Ipv4Address::new(
        addr.gateway[0],
        addr.gateway[1],
        addr.gateway[2],
        addr.gateway[3],
    ));
    serial::write_str(" dns=");
    write_ipv4(Ipv4Address::new(
        addr.dns[0],
        addr.dns[1],
        addr.dns[2],
        addr.dns[3],
    ));
    serial::write_str(" name=");
    serial::write_str(addr.name_str());
    serial::write_line("");
}

fn say_d9_dhcp() {
    serial::write_line("boot: D9 host addr dhcp");
}

fn listen_bcm5720(port: u16, when: ListenWhen, arena: &mut MgmtArena) -> Result<(), MgmtFatal> {
    let mut device =
        Bcm5720Device::init(mgmt_lease::prefer_mac()).map_err(|_| MgmtFatal::Device)?;
    let Some(lease) = bcm_mgmt_lease(&mut device) else {
        serial::write_line(
            "boot: WARN — HOST-NIC BCM5720: no parked SNP lease (native DHCP failed; skip MMIO)",
        );
        return Err(MgmtFatal::Bind);
    };
    let mac = device.mac();
    if crate::mgmt::bcm5720_mmio::skip_http_listen_without_lstatus()
        && !crate::mgmt::bcm5720_mmio::bcm5720_phy_link_up()
    {
        serial::write_line("boot: WARN — HOST-NIC BCM5720 skip listen (no LSTATUS; do not curl)");
        return Ok(());
    }
    let ip = Ipv4Address::new(lease.ip[0], lease.ip[1], lease.ip[2], lease.ip[3]);
    let gw = if lease.has_router {
        Some(Ipv4Address::new(
            lease.router[0],
            lease.router[1],
            lease.router[2],
            lease.router[3],
        ))
    } else {
        None
    };
    serial::write_str("boot: HOST-NIC BCM5720 Device MAC=");
    write_mac(mac);
    serial::write_byte(b'\n');
    listen_loop(
        &mut device,
        mac,
        ip,
        gw,
        lease.prefix,
        port,
        when,
        arena,
        "BCM5720",
    )
}

/// Native DHCP when firmware SNP did not park a lease (ADR-013).
/// Iron `6ba076cc`: SNP DHCP failed → analog/coexist skipped → Phase B idle.
fn dhcp_bcm5720(device: &mut Bcm5720Device) -> Option<mgmt_lease::ParkedMgmtLease> {
    let mac = device.mac();
    serial::write_line("boot: HOST-NIC BCM5720 DHCP discover…");
    let mut config = Config::new(EthernetAddress(mac).into());
    config.random_seed = mac_seed(mac);
    let tsc0 = crate::arch::cpu::rdtsc();
    let hz = crate::boot::raynu_f_flag::tsc_hz();
    let mut iface = Interface::new(config, device, Instant::from_millis(0));
    let mut storage = [SocketStorage::EMPTY; 1];
    let mut sockets = SocketSet::new(&mut storage[..]);
    let dhcp_handle = sockets.add(dhcpv4::Socket::new());
    let mut leased: Option<smoltcp::wire::Ipv4Cidr> = None;
    let mut leased_router: Option<Ipv4Address> = None;
    let mut millis: i64 = 0;
    while millis <= HOST_NIC_DHCP_MS {
        let ts = Instant::from_millis(millis);
        let _ = bounded_poll(HOST_NIC_POLL_BUDGET, || {
            matches!(
                iface.poll(ts, device, &mut sockets),
                smoltcp::iface::PollResult::SocketStateChanged
            )
        });
        match sockets.get_mut::<dhcpv4::Socket>(dhcp_handle).poll() {
            Some(dhcpv4::Event::Configured(cfg)) => {
                leased = Some(cfg.address);
                leased_router = cfg.router;
                break;
            }
            Some(dhcpv4::Event::Deconfigured) => {
                iface.update_ip_addrs(|addrs| addrs.clear());
                iface.routes_mut().remove_default_ipv4_route();
            }
            None => {}
        }
        millis = coexist_millis_from_tsc(tsc0, crate::arch::cpu::rdtsc(), hz);
        core::hint::spin_loop();
    }
    let Some(cidr) = leased else {
        serial::write_line("boot: WARN — HOST-NIC BCM5720 DHCP failed (no lease)");
        return None;
    };
    let ip = cidr.address();
    serial::write_str("boot: HOST-NIC BCM5720 DHCP lease ");
    write_ipv4(ip);
    serial::write_byte(b'/');
    write_u16_dec(cidr.prefix_len() as u16);
    if let Some(r) = leased_router {
        serial::write_str(" router=");
        write_ipv4(r);
    } else {
        serial::write_str(" router=none");
    }
    serial::write_byte(b'\n');
    let lease = mgmt_lease::ParkedMgmtLease {
        ip: ip.octets(),
        prefix: cidr.prefix_len(),
        router: leased_router.map(|r| r.octets()).unwrap_or([0; 4]),
        has_router: leased_router.is_some(),
        mac,
        port: MGMT_HTTP_DEFAULT_PORT,
    };
    mgmt_lease::store(lease);
    Some(lease)
}

fn listen_e1000(port: u16, when: ListenWhen, arena: &mut MgmtArena) -> Result<(), MgmtFatal> {
    let mut device = E1000Device::init().map_err(|_| MgmtFatal::Device)?;
    let mac = device.mac();
    serial::write_str("boot: HOST-NIC e1000 MAC=");
    write_mac(mac);
    serial::write_byte(b'\n');
    let ip = Ipv4Address::new(
        QEMU_USERNET_IPV4[0],
        QEMU_USERNET_IPV4[1],
        QEMU_USERNET_IPV4[2],
        QEMU_USERNET_IPV4[3],
    );
    let gw = Ipv4Address::new(
        QEMU_USERNET_GW[0],
        QEMU_USERNET_GW[1],
        QEMU_USERNET_GW[2],
        QEMU_USERNET_GW[3],
    );
    listen_loop(
        &mut device,
        mac,
        ip,
        Some(gw),
        QEMU_USERNET_PREFIX,
        port,
        when,
        arena,
        "e1000",
    )
}

fn listen_loop<D: Device>(
    device: &mut D,
    mac: [u8; 6],
    ip: Ipv4Address,
    gw: Option<Ipv4Address>,
    prefix: u8,
    port: u16,
    when: ListenWhen,
    arena: &mut MgmtArena,
    nic_tag: &str,
) -> Result<(), MgmtFatal> {
    let scratch = arena
        .alloc_bytes(SCRATCH_N, 16)
        .map_err(|_| MgmtFatal::ArenaExhausted)?;
    let (tcp_rx_mem, rest) = scratch.split_at_mut(TCP_RX_N);
    let (tcp_tx_mem, rest) = rest.split_at_mut(TCP_TX_N);
    let (out, wrap) = rest.split_at_mut(HTTP_OUT_N);
    let session = tls_session();
    session.reset();

    let mut config = Config::new(EthernetAddress(mac).into());
    config.random_seed = mac_seed(mac);

    let mut millis: i64 = 0;
    let mut iface = Interface::new(config, device, Instant::from_millis(millis));
    iface.update_ip_addrs(|addrs| {
        addrs.clear();
        let _ = addrs.push(IpCidr::new(IpAddress::Ipv4(ip), prefix));
    });
    if let Some(gw) = gw {
        let _ = iface.routes_mut().add_default_ipv4_route(gw);
    }

    match when {
        ListenWhen::AfterEbs => {
            serial::write_str("boot: HOST-NIC listening on ");
            write_ipv4(ip);
            serial::write_byte(b':');
            write_u16_dec(port);
            serial::write_str(" (post-EBS ");
            serial::write_str(nic_tag);
            serial::write_line(")");
            if nic_tag == "BCM5720" {
                serial::write_str("boot: CURL NOW → https://");
                write_ipv4(ip);
                serial::write_byte(b':');
                write_u16_dec(port);
                serial::write_line("/  (native BCM5720; before RayNu-F; SNP is dead)");
                print_tls_wrap_plaintext_note();
                serial::write_str("boot: native HTTPS window_ms=");
                write_u32_dec(PRE_RAYNUF_HTTPS_MS as u32);
                serial::write_byte(b'\n');
                serial::write_line(
                    "boot: HINT — Mac must be on lease subnet; curl --cacert now; RayNu-F starts after this window",
                );
                print_bcm5720_poll_diag();
            }
        }
        ListenWhen::AfterBootOk => {
            serial::write_str("boot: HOST-NIC idle listening on ");
            write_ipv4(ip);
            serial::write_byte(b':');
            write_u16_dec(port);
            serial::write_str(" (after BOOT-OK ");
            serial::write_str(nic_tag);
            serial::write_line(")");
            if nic_tag == "BCM5720" {
                serial::write_str("boot: CURL NOW → https://");
                write_ipv4(ip);
                serial::write_byte(b':');
                write_u16_dec(port);
                serial::write_line("/  (native BCM5720; SNP is dead)");
                print_tls_wrap_plaintext_note();
                serial::write_line(
                    "boot: HINT — COM2 idle after this snapshot (TCP accept / HTTP only)",
                );
                print_bcm5720_poll_diag();
            }
        }
    }

    crate::mgmt::pre_ebs_mgmt::reset_pre_ebs_mgmt();

    let mut sockets_storage = [SocketStorage::EMPTY; 1];
    let mut sockets = SocketSet::new(&mut sockets_storage[..]);
    let tcp_rx = tcp::SocketBuffer::new(tcp_rx_mem);
    let tcp_tx = tcp::SocketBuffer::new(tcp_tx_mem);
    let tcp_handle = sockets.add(tcp::Socket::new(tcp_rx, tcp_tx));
    sockets
        .get_mut::<tcp::Socket>(tcp_handle)
        .listen(port)
        .map_err(|_| MgmtFatal::Bind)?;

    let mut served: u32 = 0;
    let mut announced = false;
    let mut accept_at: i64 = 0;
    let mut last_diag: i64 = 0;
    let mut last_rx_drop: u32 = 0;
    let mut last_remind: i64 = 0;
    let deadline = match (when, nic_tag) {
        (ListenWhen::AfterEbs, "BCM5720") => PRE_RAYNUF_HTTPS_MS as i64,
        (ListenWhen::AfterEbs, _) => HOST_NIC_LISTEN_MS as i64,
        (ListenWhen::AfterBootOk, _) => i64::MAX / 4,
    };
    let max_ex = match (when, nic_tag) {
        (ListenWhen::AfterEbs, "BCM5720") => 1,
        (ListenWhen::AfterEbs, _) => HOST_NIC_MAX_EXCHANGES,
        (ListenWhen::AfterBootOk, _) => u32::MAX,
    };

    while served < max_ex && millis < deadline {
        let ts = Instant::from_millis(millis);
        let _ = bounded_poll(HOST_NIC_POLL_BUDGET, || {
            matches!(
                iface.poll(ts, device, &mut sockets),
                smoltcp::iface::PollResult::SocketStateChanged
            )
        });

        let mut do_close = false;
        let mut did_exchange = false;
        let mut did_idle_abort = false;
        let mut did_tls_fail = false;
        {
            let sock = sockets.get_mut::<tcp::Socket>(tcp_handle);
            if !sock.is_open() {
                session.reset();
                announced = false;
                accept_at = 0;
                let _ = sock.listen(port);
            } else if !sock.is_active() && !sock.is_listening() {
                let _ = sock.listen(port);
            }
            if sock.is_active() && !announced {
                serial::write_line("boot: HOST-NIC TCP accept — client connected");
                announced = true;
                accept_at = millis;
                session.reset();
            }
            if sock.can_recv() {
                recv_tls(session, sock);
            }
            drain_tls(session, sock, wrap);
            let headers_done = session.take_http().is_some();
            if headers_done && sock.can_send() {
                // Blocking PRE-EBS / QEMU window still closes after one
                // exchange. The standing SPA is the coexist tick above.
                if wrap_session_try_exchange(session, sock, out, wrap).is_some() {
                    did_exchange = true;
                    do_close = true;
                }
            } else if session.handshake_failed() {
                sock.abort();
                session.reset();
                announced = false;
                accept_at = 0;
                did_tls_fail = true;
            } else if http_accept_should_idle_abort(
                announced,
                headers_done,
                millis.saturating_sub(accept_at),
                // HOST_NIC_HTTP_IDLE_MS unless TLS ST_CH → HOST_NIC_HTTP_HS_IDLE_MS
                http_accept_idle_limit_ms(
                    session.handshake_waiting_client_hello() && !session.rx_pending(),
                ),
            ) {
                sock.abort();
                session.reset();
                announced = false;
                accept_at = 0;
                did_idle_abort = true;
            }
        }

        if did_exchange {
            served = served.saturating_add(1);
            serial::write_line("boot: HOST-NIC HTTP exchange ok");
            let _ = maybe_print_iron_tls_ok(true, nic_tag == "BCM5720");
            if take_spa_keys_injected() {
                let _ = maybe_print_iron_console_ok(true, nic_tag == "BCM5720");
            }
        }
        if do_close {
            sockets.get_mut::<tcp::Socket>(tcp_handle).close();
            // FIN + drain before qemu_exit. Exiting with an open socket RSTs
            // curl (SPA ~15 KiB; TCG user-net).
            flush_tcp_tx(&mut iface, device, &mut sockets, tcp_handle, &mut millis);
            session.reset();
            announced = false;
            accept_at = 0;
        }
        if did_exchange {
            match when {
                ListenWhen::AfterEbs => {
                    if nic_tag != "BCM5720" {
                        serial::write_line(M7_HOST_NIC_QEMU_MARKER);
                        if host_nic_lab_armed() {
                            serial::qemu_exit_success();
                        }
                    }
                }
                ListenWhen::AfterBootOk => {
                    pci_census::print_host_nic_exchange_ok_marker();
                }
            }
        }
        if did_idle_abort {
            serial::write_line("boot: WARN — HOST-NIC TCP idle abort; re-listen");
            millis += 1;
            iface.poll(Instant::from_millis(millis), device, &mut sockets);
            // idle abort then abort()+listen — not gated on !is_open()
            sockets.get_mut::<tcp::Socket>(tcp_handle).abort();
            let sock = sockets.get_mut::<tcp::Socket>(tcp_handle);
            let _ = sock.listen(port);
        }
        if did_tls_fail {
            serial::write_line("boot: WARN — HOST-NIC TLS handshake fail; re-listen");
            millis += 1;
            iface.poll(Instant::from_millis(millis), device, &mut sockets);
            sockets.get_mut::<tcp::Socket>(tcp_handle).abort();
            let sock = sockets.get_mut::<tcp::Socket>(tcp_handle);
            let _ = sock.listen(port);
        }

        millis += 1;
        tsc_spin_ms(1);
        if when == ListenWhen::AfterEbs && nic_tag == "BCM5720" && millis - last_remind >= 5000 {
            last_remind = millis;
            let rem = deadline.saturating_sub(millis).max(0) as u32;
            serial::write_str("boot: waiting curl https://");
            write_ipv4(ip);
            serial::write_byte(b':');
            write_u16_dec(port);
            serial::write_str("/  remaining_ms=");
            write_u32_dec(rem);
            serial::write_line(" (before RayNu-F; SNP is dead)");
        }
        // E3b closed: do not spam `poll rx_prod=` every 5s. Sample drops only.
        if nic_tag == "BCM5720" && millis - last_diag >= 5000 {
            last_diag = millis;
            if let Some(d) = crate::mgmt::bcm5720_mmio::bcm5720_poll_diag() {
                if d.rx_drop > last_rx_drop {
                    serial::write_line("boot: WARN — HOST-NIC BCM5720 rx_drop rose");
                    print_bcm5720_poll_diag();
                }
                last_rx_drop = d.rx_drop;
            }
        }
    }

    if served == 0 {
        if nic_tag == "BCM5720" && when == ListenWhen::AfterEbs {
            serial::write_line(
                "boot: WARN — HOST-NIC accept timeout (continuing to RayNu-F; native listen did not serve)",
            );
        } else {
            serial::write_line(
                "boot: WARN — HOST-NIC accept timeout (continuing; native listen did not serve)",
            );
        }
    }
    Ok(())
}

/// Poll until TX is empty (and the socket is no longer active after `close`).
/// QEMU lab `qemu_exit`s after GET /; a RST or queued tail makes curl fail.
fn flush_tcp_tx<D: Device>(
    iface: &mut Interface,
    device: &mut D,
    sockets: &mut SocketSet,
    tcp_handle: SocketHandle,
    millis: &mut i64,
) {
    for _ in 0..400 {
        *millis += 1;
        iface.poll(Instant::from_millis(*millis), device, sockets);
        tsc_spin_ms(1);
        let sock = sockets.get::<tcp::Socket>(tcp_handle);
        if sock.send_queue() == 0 && !sock.is_active() {
            break;
        }
    }
    for _ in 0..64 {
        *millis += 1;
        iface.poll(Instant::from_millis(*millis), device, sockets);
        tsc_spin_ms(1);
    }
}

fn print_bcm5720_poll_diag() {
    let Some(d) = crate::mgmt::bcm5720_mmio::bcm5720_poll_diag() else {
        return;
    };
    serial::write_str("boot: HOST-NIC BCM5720 poll rx_prod=");
    write_u16_dec(d.rx_prod);
    serial::write_str(" rx_cons=");
    write_u16_dec(d.rx_cons);
    serial::write_str(" tx_prod=");
    write_u16_dec(d.tx_prod);
    serial::write_str(" tx_cons=");
    write_u16_dec(d.tx_cons);
    serial::write_str(" rx_ok=");
    write_u32_dec(d.rx_ok);
    serial::write_str(" rx_drop=");
    write_u32_dec(d.rx_drop);
    serial::write_byte(b'\n');
}

fn write_u32_dec(mut n: u32) {
    let mut buf = [0u8; 10];
    let mut i = 10;
    if n == 0 {
        serial::write_byte(b'0');
        return;
    }
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    for &b in &buf[i..] {
        serial::write_byte(b);
    }
}

fn mac_seed(mac: [u8; 6]) -> u64 {
    let mut s = 0u64;
    for (i, b) in mac.iter().enumerate() {
        s ^= (*b as u64) << ((i % 8) * 8);
    }
    s | 1
}

fn tsc_spin_ms(ms: u32) {
    let ticks = (ms as u64).saturating_mul(2_100_000);
    let start = crate::arch::cpu::rdtsc();
    while crate::arch::cpu::rdtsc().wrapping_sub(start) < ticks {
        core::hint::spin_loop();
    }
}

fn write_mac(mac: [u8; 6]) {
    for (i, b) in mac.iter().enumerate() {
        if i > 0 {
            serial::write_byte(b':');
        }
        write_hex_byte(*b);
    }
}

fn write_hex_byte(b: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    serial::write_byte(HEX[(b >> 4) as usize]);
    serial::write_byte(HEX[(b & 0xf) as usize]);
}

fn write_hex_u16(n: u16) {
    write_hex_byte((n >> 8) as u8);
    write_hex_byte(n as u8);
}

fn write_ipv4(ip: Ipv4Address) {
    let o = ip.octets();
    for (i, b) in o.iter().enumerate() {
        if i > 0 {
            serial::write_byte(b'.');
        }
        write_u16_dec(*b as u16);
    }
}

fn write_u16_dec(mut n: u16) {
    let mut buf = [0u8; 5];
    let mut i = 5;
    if n == 0 {
        serial::write_byte(b'0');
        return;
    }
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    for &b in &buf[i..] {
        serial::write_byte(b);
    }
}
