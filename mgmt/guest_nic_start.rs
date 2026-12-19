//! M8.9.4: the saved NIC is applied on the next Start (outside Proven Core).
//!
//! Pillar: [Z] [D]
//! Proven Core: **outside** (ADR-002 / ADR-013 Appendix C).
//! VERIFICATION: L1 host tests. Host/CI never print an iron marker.
//!
//! Create leaves the guest with no NIC. A Start that is accepted copies
//! the saved MAC and address into the start plan. A guest that is already
//! on is not hot-plugged. This module does not program a virtio device
//! and does not send a frame on the egress port.
//!
//! `egress_phy` is the station MAC of the port the guest frames leave on.
//! Dual mode uses the port `guest_egress::discovered()` named (ADR-021 D4).
//! Single mode uses the bound SPA MAC, because that one port carries both
//! the page and the guests. All-zero before the SPA NIC init has run.

use crate::guest::slot::PerGuest;
use crate::per_guest;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

use crate::mgmt::guest_egress::discovered_phy_mac;
use crate::mgmt::guest_nic::{panel_snapshot, NicRecord, SPA_MAC};

/// NIC the next accepted Start will carry. Not a hot-plug.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartNic {
    pub spare_off: u64,
    pub mac: [u8; 6],
    pub ipv4: [u8; 4],
    pub prefix: u8,
    pub gateway: [u8; 4],
    pub dns: [u8; 4],
    /// Station MAC of the port the guest frames leave on (zero when none).
    /// Dual mode: the discovered egress port. Single mode: the SPA port.
    /// The guest MAC is `mac`.
    pub egress_phy: [u8; 6],
}

/// Saved record for `spare_off`, when this Start is a fresh boot.
///
/// `guest_already_on` is the hot-plug case and returns none.
pub fn plan(spare_off: u64, guest_already_on: bool) -> Option<StartNic> {
    if guest_already_on {
        return None;
    }
    let rec = panel_snapshot().get(spare_off)?;
    from_record(rec)
}

/// Port whose station MAC the guest address credential names.
/// Single mode shares the SPA port, so LOM 4 stays undiscovered.
fn effective_egress_phy_mac() -> [u8; 6] {
    if crate::mgmt::port_roles::is_single_port() {
        crate::mgmt::bcm5720_mmio::active_spa_mac()
    } else {
        discovered_phy_mac()
    }
}

fn from_record(rec: NicRecord) -> Option<StartNic> {
    let egress_phy = effective_egress_phy_mac();
    let spa_mac = crate::mgmt::bcm5720_mmio::active_spa_mac();
    if rec.mac == [0; 6]
        || rec.mac == SPA_MAC
        || rec.mac == egress_phy
        || (spa_mac != [0; 6] && rec.mac == spa_mac)
        || rec.mac[0] & 1 != 0
    {
        return None;
    }
    Some(StartNic {
        spare_off: rec.spare_off,
        mac: rec.mac,
        ipv4: rec.ipv4,
        prefix: rec.prefix,
        gateway: rec.gateway,
        dns: rec.dns,
        egress_phy,
    })
}

static SEEN: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static OFF: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static MAC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static IP: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static PX: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(0));
static GW: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static DNS: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));

fn pack_mac(mac: [u8; 6]) -> u64 {
    let mut v = 0u64;
    for (i, b) in mac.iter().enumerate() {
        v |= u64::from(*b) << (8 * i);
    }
    v
}

fn unpack_mac(v: u64) -> [u8; 6] {
    let mut mac = [0u8; 6];
    for (i, b) in mac.iter_mut().enumerate() {
        *b = (v >> (8 * i)) as u8;
    }
    mac
}

/// Call only after a Start is accepted. A missing record clears the plan
/// so this boot does not keep a previous guest's NIC.
pub fn on_accepted_start(spare_off: u64) {
    match plan(spare_off, false) {
        Some(nic) => {
            OFF.store(nic.spare_off, Ordering::Relaxed);
            MAC.store(pack_mac(nic.mac), Ordering::Relaxed);
            IP.store(u32::from_be_bytes(nic.ipv4), Ordering::Relaxed);
            PX.store(nic.prefix, Ordering::Relaxed);
            GW.store(u32::from_be_bytes(nic.gateway), Ordering::Relaxed);
            DNS.store(u32::from_be_bytes(nic.dns), Ordering::Relaxed);
            SEEN.store(true, Ordering::Release);
            crate::mgmt::guest_addr::hold_token(&nic);
        }
        None => clear(),
    }
}

fn clear() {
    SEEN.store(false, Ordering::Release);
    crate::mgmt::guest_addr::clear_token();
}

/// NIC carried by the last accepted Start. None until that Start, and none
/// after a Start with no saved record.
/// Packed station MAC of slot `slot`, if a Start published one.
/// Reads the slot's atomics. Does not take a lock.
pub fn packed_mac_of(slot: usize) -> Option<u64> {
    if slot >= crate::guest::slot::MAX_GUESTS || !SEEN.of(slot).load(Ordering::Acquire) {
        return None;
    }
    let packed = MAC.of(slot).load(Ordering::Relaxed);
    if packed == 0 {
        None
    } else {
        Some(packed)
    }
}

pub fn armed_start() -> Option<StartNic> {
    if !SEEN.load(Ordering::Acquire) {
        return None;
    }
    Some(StartNic {
        spare_off: OFF.load(Ordering::Relaxed),
        mac: unpack_mac(MAC.load(Ordering::Relaxed)),
        ipv4: IP.load(Ordering::Relaxed).to_be_bytes(),
        prefix: PX.load(Ordering::Relaxed),
        gateway: GW.load(Ordering::Relaxed).to_be_bytes(),
        dns: DNS.load(Ordering::Relaxed).to_be_bytes(),
        egress_phy: effective_egress_phy_mac(),
    })
}

#[cfg(test)]
pub fn clear_start_for_test() {
    clear();
}

#[cfg(test)]
mod guest_nic_start_test {
    use super::*;
    use crate::mgmt::guest_egress::{iron_port, note_discovered};
    use crate::mgmt::guest_nic::{
        clear_panel_for_test, panel_save, NicDraft, NicMode, EGRESS_PHY_MAC,
    };

    fn draft(off: u64) -> NicDraft {
        NicDraft {
            spare_off: off,
            mode: NicMode::Manual,
            prefix: 24,
            ipv4: [10, 99, 99, 40],
            gateway: [10, 99, 99, 1],
            dns: [1, 1, 1, 1],
        }
    }

    #[test]
    fn next_start_carries_the_saved_nic() {
        let _roles = crate::mgmt::port_roles::test_lock();
        crate::mgmt::port_roles::reset_for_test();
        clear_panel_for_test();
        clear_start_for_test();
        note_discovered(&iron_port());
        let off = 8u64 * 1024 * 1024 * 1024 + 10u64 * 1024 * 1024 * 1024;
        assert!(plan(off, false).is_none());
        let saved = panel_save(0, draft(off)).unwrap();
        let nic = plan(off, false).unwrap();
        assert_eq!(nic.mac, saved.mac);
        assert_ne!(nic.mac, SPA_MAC);
        assert_ne!(nic.mac, EGRESS_PHY_MAC);
        assert_eq!(nic.ipv4, [10, 99, 99, 40]);
        assert_eq!(nic.prefix, 24);
        assert_eq!(nic.egress_phy, EGRESS_PHY_MAC);
        assert!(plan(off, true).is_none());
        on_accepted_start(off);
        assert_eq!(armed_start().unwrap().mac, saved.mac);
        assert!(crate::mgmt::guest_addr::held_len() > 0);
        on_accepted_start(0);
        assert!(armed_start().is_none());
        assert_eq!(crate::mgmt::guest_addr::held_len(), 0);
        clear_panel_for_test();
        clear_start_for_test();
        let src = include_str!("guest_nic_start.rs");
        let dev = ["virtio", "_net"].concat();
        let tx = ["transmit", "_frame"].concat();
        assert!(!src.contains(&dev));
        assert!(!src.contains(&tx));
        crate::mgmt::port_roles::reset_for_test();
    }

    struct SinglePortGuard;

    impl Drop for SinglePortGuard {
        fn drop(&mut self) {
            crate::mgmt::port_roles::reset_for_test();
            crate::mgmt::bcm5720_mmio::set_active_spa_mac_for_test([0; 6]);
            clear_panel_for_test();
            clear_start_for_test();
        }
    }

    #[test]
    fn single_port_start_names_the_spa_mac_so_the_address_credential_builds() {
        let _roles = crate::mgmt::port_roles::test_lock();
        crate::mgmt::port_roles::reset_for_test();
        crate::mgmt::bcm5720_mmio::set_active_spa_mac_for_test([0; 6]);
        let _guard = SinglePortGuard;
        assert!(matches!(
            crate::mgmt::port_roles::host_ports_rest(
                crate::mgmt::api::RestMethod::Post,
                "/host/ports/single/0",
                true,
            ),
            crate::mgmt::port_roles::HostPortsHttp::Json { status: 200, .. }
        ));
        crate::mgmt::port_roles::set_active_from_mgmt_func(0, false);
        assert!(crate::mgmt::port_roles::is_single_port());
        crate::mgmt::bcm5720_mmio::set_active_spa_mac_for_test(SPA_MAC);
        assert_eq!(crate::mgmt::bcm5720_mmio::active_spa_mac(), SPA_MAC);
        let discovered_before = crate::mgmt::guest_egress::discovered();

        clear_panel_for_test();
        clear_start_for_test();
        let off = 8u64 * 1024 * 1024 * 1024 + 10u64 * 1024 * 1024 * 1024;
        let saved = panel_save(0, draft(off)).unwrap();
        let nic = plan(off, false).unwrap();
        assert_eq!(nic.mac, saved.mac);
        assert_eq!(nic.egress_phy, SPA_MAC);
        assert_ne!(nic.egress_phy, EGRESS_PHY_MAC);
        assert_ne!(nic.egress_phy, [0; 6]);
        on_accepted_start(off);
        let armed = armed_start().unwrap();
        assert_eq!(armed.egress_phy, SPA_MAC);
        assert_ne!(armed.egress_phy, EGRESS_PHY_MAC);
        assert_ne!(armed.egress_phy, [0; 6]);
        assert!(crate::mgmt::guest_addr::network_credential(&nic).is_some());
        assert!(crate::mgmt::guest_addr::ip_token(&nic).is_some());
        assert_eq!(crate::mgmt::guest_egress::discovered(), discovered_before);
    }
}
