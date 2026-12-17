//! ADR-021 D13. One wire, two owners: host management and guest LAN.
//!
//! Pillar: [Z]
//! Proven Core: **outside** (ADR-002)
//!
//! When a single BCM5720 function carries both roles, every received frame
//! is classified here before it is queued for the host stack or a guest.
//! Nothing in this module touches MMIO.

use core::sync::atomic::{AtomicU32, Ordering};

use crate::devices::guest_virtio_net::{rx_slot_mask, GuestMacs};
use crate::guest::slot::MAX_GUESTS;

pub const DEMUX_Q_CAP: usize = 32;
pub const FRAME_MAX: usize = 1514;

/// Frames the shared port kept for the host because the host queue was full.
pub static DEMUX_HOST_DROP: AtomicU32 = AtomicU32::new(0);
/// Frames the shared port kept for a guest because the guest queue was full.
pub static DEMUX_GUEST_DROP: AtomicU32 = AtomicU32::new(0);
/// Frames handed from host to guest, or guest to host, without the wire.
pub static DEMUX_HAIRPIN_TX: AtomicU32 = AtomicU32::new(0);

/// Where one frame from the wire should go, plus which guest slots to wake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireRxRoute {
    HostOnly,
    GuestOnly,
    Both,
    Drop,
}

/// Where one frame the host or a guest is sending should go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxRoute {
    WireOnly,
    LocalOnly,
    LocalAndWire,
}

/// Classify one frame the shared wire just received.
///
/// The returned mask is the guest slots to wake. A frame for the host
/// alone has mask 0. A frame whose source is the host or a guest is
/// dropped so a reflected broadcast cannot loop.
pub fn classify_wire_rx(
    eth: &[u8],
    host_mac: [u8; 6],
    guests: &[Option<GuestMacs>; MAX_GUESTS],
) -> (WireRxRoute, u8) {
    if eth.len() < 14 {
        return (WireRxRoute::Drop, 0);
    }
    let dst = &eth[0..6];
    let src = &eth[6..12];
    if src == host_mac || src_is_guest(src, guests) {
        return (WireRxRoute::Drop, 0);
    }
    if dst == host_mac {
        return (WireRxRoute::HostOnly, 0);
    }
    let guest_mask = rx_slot_mask(dst, guests);
    if dst[0] & 1 != 0 {
        if guest_mask != 0 {
            (WireRxRoute::Both, guest_mask)
        } else {
            (WireRxRoute::HostOnly, 0)
        }
    } else if guest_mask != 0 {
        (WireRxRoute::GuestOnly, guest_mask)
    } else {
        (WireRxRoute::Drop, 0)
    }
}

/// Classify one frame the host stack is sending on the shared port.
pub fn classify_host_tx(
    eth: &[u8],
    guests: &[Option<GuestMacs>; MAX_GUESTS],
) -> (TxRoute, u8) {
    if eth.len() < 14 {
        return (TxRoute::WireOnly, 0);
    }
    let guest_mask = rx_slot_mask(&eth[0..6], guests);
    if eth[0] & 1 != 0 {
        if guest_mask != 0 {
            (TxRoute::LocalAndWire, guest_mask)
        } else {
            (TxRoute::WireOnly, 0)
        }
    } else if guest_mask != 0 {
        (TxRoute::LocalOnly, guest_mask)
    } else {
        (TxRoute::WireOnly, 0)
    }
}

/// Classify one frame a guest is sending on the shared port.
/// Peer guests are already handled by `deliver_to_peers`.
pub fn classify_guest_tx(eth: &[u8], host_mac: [u8; 6]) -> TxRoute {
    if eth.len() < 14 {
        return TxRoute::WireOnly;
    }
    if eth[0..6] == host_mac {
        TxRoute::LocalOnly
    } else if eth[0] & 1 != 0 {
        TxRoute::LocalAndWire
    } else {
        TxRoute::WireOnly
    }
}

fn src_is_guest(src: &[u8], guests: &[Option<GuestMacs>; MAX_GUESTS]) -> bool {
    let want = pack_mac(src);
    guests.iter().flatten().any(|g| {
        g.config == want || (g.learned != 0 && g.learned == want)
    })
}

fn pack_mac(mac: &[u8]) -> u64 {
    let mut v = 0u64;
    for (i, b) in mac.iter().take(6).enumerate() {
        v |= u64::from(*b) << (8 * i);
    }
    v
}

/// Bounded Ethernet queue. A full queue refuses the new frame and keeps
/// the frame at the head, so the hardware ring can keep draining.
pub struct FrameQueue<const N: usize> {
    buf: [[u8; FRAME_MAX]; N],
    len_of: [u16; N],
    head: usize,
    count: usize,
}

impl<const N: usize> FrameQueue<N> {
    pub const fn empty() -> Self {
        Self {
            buf: [[0u8; FRAME_MAX]; N],
            len_of: [0; N],
            head: 0,
            count: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Drop every queued frame without allocating a replacement queue.
    pub fn clear(&mut self) {
        self.head = 0;
        self.count = 0;
    }

    /// `false` when the queue is full. The new frame is discarded.
    pub fn push(&mut self, frame: &[u8]) -> bool {
        if N == 0 || self.count == N || frame.is_empty() {
            return false;
        }
        let n = frame.len().min(FRAME_MAX);
        let at = (self.head + self.count) % N;
        self.buf[at][..n].copy_from_slice(&frame[..n]);
        self.len_of[at] = n as u16;
        self.count += 1;
        true
    }

    /// Copy the oldest frame into `out`. `None` when empty.
    pub fn pop(&mut self, out: &mut [u8]) -> Option<usize> {
        if self.count == 0 {
            return None;
        }
        let n = self.len_of[self.head] as usize;
        let ncopy = n.min(out.len());
        out[..ncopy].copy_from_slice(&self.buf[self.head][..ncopy]);
        self.head = (self.head + 1) % N;
        self.count -= 1;
        Some(ncopy)
    }
}

pub fn push_host(q: &mut FrameQueue<DEMUX_Q_CAP>, frame: &[u8]) -> bool {
    if q.push(frame) {
        true
    } else {
        DEMUX_HOST_DROP.fetch_add(1, Ordering::Relaxed);
        false
    }
}

pub fn push_guest(q: &mut FrameQueue<DEMUX_Q_CAP>, frame: &[u8]) -> bool {
    if q.push(frame) {
        true
    } else {
        DEMUX_GUEST_DROP.fetch_add(1, Ordering::Relaxed);
        false
    }
}

pub fn note_hairpin() {
    DEMUX_HAIRPIN_TX.fetch_add(1, Ordering::Relaxed);
}

#[cfg(test)]
mod port_demux_test {
    use super::*;

    fn macs(slot0: [u8; 6], slot1: [u8; 6]) -> [Option<GuestMacs>; MAX_GUESTS] {
        let mut g = [None; MAX_GUESTS];
        g[0] = Some(GuestMacs {
            config: pack_mac(&slot0),
            learned: 0,
        });
        g[1] = Some(GuestMacs {
            config: pack_mac(&slot1),
            learned: pack_mac(&[0x02, 0x52, 0, 0, 0, 0x22]),
        });
        g
    }

    fn frame(dst: [u8; 6], src: [u8; 6], et: u16) -> [u8; 64] {
        let mut f = [0u8; 64];
        f[..6].copy_from_slice(&dst);
        f[6..12].copy_from_slice(&src);
        f[12] = (et >> 8) as u8;
        f[13] = et as u8;
        f
    }

    const HOST: [u8; 6] = [0xb0, 0x26, 0x28, 0x5c, 0x5a, 0x38];
    const G0: [u8; 6] = [0x02, 0x52, 0, 0, 0, 0x10];
    const G1: [u8; 6] = [0x02, 0x52, 0, 0, 0, 0x11];
    const LEARNED: [u8; 6] = [0x02, 0x52, 0, 0, 0, 0x22];
    const OTHER: [u8; 6] = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
    const BCAST: [u8; 6] = [0xff; 6];

    #[test]
    fn unicast_stays_on_its_owner_and_names_the_slot() {
        let g = macs(G0, G1);
        let to_g0 = frame(G0, OTHER, 0x0800);
        assert_eq!(classify_wire_rx(&to_g0, HOST, &g), (WireRxRoute::GuestOnly, 1));
        let to_g1 = frame(G1, OTHER, 0x0800);
        assert_eq!(classify_wire_rx(&to_g1, HOST, &g), (WireRxRoute::GuestOnly, 2));
        let to_learned = frame(LEARNED, OTHER, 0x0800);
        assert_eq!(
            classify_wire_rx(&to_learned, HOST, &g),
            (WireRxRoute::GuestOnly, 2)
        );
        let to_host = frame(HOST, OTHER, 0x0800);
        assert_eq!(classify_wire_rx(&to_host, HOST, &g), (WireRxRoute::HostOnly, 0));
        let stranger = frame([0x02, 9, 9, 9, 9, 9], OTHER, 0x0800);
        assert_eq!(classify_wire_rx(&stranger, HOST, &g), (WireRxRoute::Drop, 0));
        assert_eq!(classify_wire_rx(&to_host[..10], HOST, &g), (WireRxRoute::Drop, 0));
    }

    #[test]
    fn broadcast_fans_out_and_reflections_are_dropped() {
        let g = macs(G0, G1);
        let bcast = frame(BCAST, OTHER, 0x0800);
        assert_eq!(classify_wire_rx(&bcast, HOST, &g), (WireRxRoute::Both, 0b11));
        let none = [None; MAX_GUESTS];
        assert_eq!(
            classify_wire_rx(&bcast, HOST, &none),
            (WireRxRoute::HostOnly, 0)
        );
        assert_eq!(
            classify_wire_rx(&frame(BCAST, HOST, 0x0800), HOST, &g),
            (WireRxRoute::Drop, 0)
        );
        assert_eq!(
            classify_wire_rx(&frame(BCAST, G0, 0x0800), HOST, &g),
            (WireRxRoute::Drop, 0)
        );
        assert_eq!(
            classify_wire_rx(&frame(HOST, LEARNED, 0x0800), HOST, &g),
            (WireRxRoute::Drop, 0)
        );
    }

    #[test]
    fn hairpin_covers_host_guest_unicast_and_arp() {
        let g = macs(G0, G1);
        let arp_to_host = frame(HOST, G0, 0x0806);
        assert_eq!(classify_guest_tx(&arp_to_host, HOST), TxRoute::LocalOnly);
        let arp_bcast = frame(BCAST, G0, 0x0806);
        assert_eq!(classify_guest_tx(&arp_bcast, HOST), TxRoute::LocalAndWire);
        assert_eq!(classify_guest_tx(&frame(OTHER, G0, 0x0800), HOST), TxRoute::WireOnly);
        assert_eq!(classify_guest_tx(&arp_to_host[..8], HOST), TxRoute::WireOnly);
        assert_eq!(
            classify_host_tx(&frame(G0, HOST, 0x0806), &g),
            (TxRoute::LocalOnly, 1)
        );
        assert_eq!(
            classify_host_tx(&frame(BCAST, HOST, 0x0806), &g),
            (TxRoute::LocalAndWire, 0b11)
        );
        assert_eq!(
            classify_host_tx(&frame(OTHER, HOST, 0x0800), &g),
            (TxRoute::WireOnly, 0)
        );
        let quiet = [None; MAX_GUESTS];
        assert_eq!(
            classify_host_tx(&frame(BCAST, HOST, 0x0806), &quiet),
            (TxRoute::WireOnly, 0)
        );
    }

    #[test]
    fn a_full_guest_queue_does_not_drop_a_host_frame() {
        let _g = test_lock();
        DEMUX_HOST_DROP.store(0, Ordering::Relaxed);
        DEMUX_GUEST_DROP.store(0, Ordering::Relaxed);
        let mut host_q = FrameQueue::<DEMUX_Q_CAP>::empty();
        let mut guest_q = FrameQueue::<DEMUX_Q_CAP>::empty();
        let host_frame = frame(HOST, OTHER, 0x0800);
        assert!(push_host(&mut host_q, &host_frame));
        let flood = frame(G0, OTHER, 0x0800);
        for i in 0..DEMUX_Q_CAP {
            let mut one = flood;
            one[20] = i as u8;
            assert!(push_guest(&mut guest_q, &one), "{i}");
        }
        let mut overflow = flood;
        overflow[20] = 0xff;
        assert!(!push_guest(&mut guest_q, &overflow));
        assert_eq!(DEMUX_GUEST_DROP.load(Ordering::Relaxed), 1);
        assert_eq!(guest_q.len(), DEMUX_Q_CAP);
        assert_eq!(host_q.len(), 1);
        let mut out = [0u8; 64];
        let n = host_q.pop(&mut out).unwrap();
        assert_eq!(&out[..6], &HOST);
        assert!(n >= 14);
        let n = guest_q.pop(&mut out).unwrap();
        assert_eq!(out[20], 0, "the oldest guest frame stays at the head");
        assert!(n >= 14);
        assert!(!guest_q.is_empty());
        assert!(host_q.is_empty());
        assert_eq!(DEMUX_HOST_DROP.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn clear_empties_a_populated_queue() {
        let mut q = FrameQueue::<4>::empty();
        let f = frame(HOST, OTHER, 0x0800);
        assert!(q.push(&f));
        assert!(q.push(&f));
        assert_eq!(q.len(), 2);
        q.clear();
        assert!(q.is_empty());
        assert_eq!(q.len(), 0);
        assert!(q.pop(&mut [0u8; 64]).is_none());
        assert!(q.push(&f));
        let mut out = [0u8; 64];
        let n = q.pop(&mut out).unwrap();
        assert!(n >= 14);
        assert_eq!(&out[..6], &HOST);
        assert!(q.is_empty());
    }

    fn test_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }
}
