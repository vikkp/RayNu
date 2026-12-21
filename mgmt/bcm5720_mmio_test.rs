use super::{
    ape_fw_ready, ape_host_nophylock, ape_lock_init_grant_bit, ape_lock_req_bit, ape_ncsi_enabled,
    ape_per_lock_grant, ape_per_lock_req, ape_phy_lock_num, bmsr_an_complete, bmsr_link_up,
    cpmu_is_link_speed_mode, decode_phy_link, e3b_path_idrac_dedicated, eth_dst_kind,
    eth_header_view, grc_mode_is_linux_le, grc_mode_le_host, inherit_skips_chip_reset,
    inherit_snp_phy, keep_ape_phy_for_idrac, mac_mode_from_link, parse_mocked_rx_bd_bytes,
    pci_cfg_save_dword_count, pci_id_is_bcm5720, pci_mem_bar_addr, phy_addr_5717_plus,
    pick_bcm5720_pci, pick_bcm5720_try_order, ring_idx, rx_bd_packet_len, rx_dump_is_interesting,
    rx_return_pending, skip_bmcr_reset, skip_coreclk_reset, skip_http_listen_without_lstatus,
    station_mac, Bcm5720PciPick, Bcm5720PickReason, BCM5720_DEVICE, BCM5720_VENDOR, ETHERTYPE_ARP,
    ETH_FCS_LEN,
    effective_lease_mac, egress_phy_plan, egress_wire, EgressPhyPlan, EgressWire,
    FRAME_MAX, RING, RING_MASK, RX_LEN_MAX_HW,
};

/// R640 dual-port BCM5720 from COM2: func 0 = unused jack, func 1 = SNP / LAN.
const MAC_FUNC0: [u8; 6] = [0xb0, 0x26, 0x28, 0x5c, 0x5a, 0x38];
const MAC_FUNC1: [u8; 6] = [0xb0, 0x26, 0x28, 0x5c, 0x5a, 0x3a];

fn r640_cands() -> [(u8, u8, u8, [u8; 6]); 2] {
    [(1, 0, 0, MAC_FUNC0), (1, 0, 1, MAC_FUNC1)]
}

#[test]
fn pick_snp_lease_mac_binds_func1() {
    let p = pick_bcm5720_pci(&r640_cands(), MAC_FUNC1).unwrap();
    assert_eq!((p.bus, p.dev, p.func), (1, 0, 1));
    assert_eq!(p.reason, Bcm5720PickReason::MacMatch);
}

#[test]
fn pick_func0_mac_binds_func0() {
    let p = pick_bcm5720_pci(&r640_cands(), MAC_FUNC0).unwrap();
    assert_eq!((p.bus, p.dev, p.func), (1, 0, 0));
    assert_eq!(p.reason, Bcm5720PickReason::MacMatch);
}

#[test]
fn pick_no_match_prefers_func0_ncsi_first() {
    let want = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff];
    let p = pick_bcm5720_pci(&r640_cands(), want).unwrap();
    assert_eq!((p.bus, p.dev, p.func), (1, 0, 0));
    assert_eq!(p.reason, Bcm5720PickReason::PreferFunc0);
    let (ord, n) = pick_bcm5720_try_order(&r640_cands(), &[], want, None);
    assert_eq!(n, 2);
    assert_eq!(ord[0].func, 0);
    assert_eq!(ord[0].reason, Bcm5720PickReason::PreferFunc0);
    assert_eq!(ord[1].func, 1);
    assert_eq!(ord[1].reason, Bcm5720PickReason::PreferFunc1);
}

#[test]
fn pick_only_func0_falls_back_func0() {
    let cands = [(1, 0, 0, MAC_FUNC0)];
    let p = pick_bcm5720_pci(&cands, MAC_FUNC1).unwrap();
    assert_eq!((p.bus, p.dev, p.func), (1, 0, 0));
    assert_eq!(p.reason, Bcm5720PickReason::PreferFunc0);
}

#[test]
fn pick_empty_is_none() {
    assert!(pick_bcm5720_pci(&[], MAC_FUNC1).is_none());
}

#[test]
fn pick_r640_peek_39_vs_snp_3a_tries_func0_then_func1() {
    let peek_func1 = [0xb0, 0x26, 0x28, 0x5c, 0x5a, 0x39];
    let snp = MAC_FUNC1;
    let cands = [(1, 0, 0, MAC_FUNC0), (1, 0, 1, peek_func1)];
    let p = pick_bcm5720_pci(&cands, snp).unwrap();
    assert_eq!((p.bus, p.dev, p.func), (1, 0, 0));
    assert_eq!(p.reason, Bcm5720PickReason::PreferFunc0);
    let (ord, n) = pick_bcm5720_try_order(&cands, &[], snp, None);
    assert_eq!(n, 2);
    assert_eq!(ord[0].func, 0);
    assert_eq!(ord[1].func, 1);
    assert_eq!(station_mac(peek_func1, snp, false), snp);
}

#[test]
fn pick_link_up_func1_beats_ncsi_func0() {
    let peek_func1 = [0xb0, 0x26, 0x28, 0x5c, 0x5a, 0x39];
    let snp = MAC_FUNC1;
    let cands = [(1, 0, 0, MAC_FUNC0), (1, 0, 1, peek_func1)];
    let link = [false, true];
    let (ord, n) = pick_bcm5720_try_order(&cands, &link, snp, None);
    assert_eq!(n, 2);
    assert_eq!(ord[0].func, 1);
    assert_eq!(ord[0].reason, Bcm5720PickReason::PreferLink);
    assert_eq!(ord[1].func, 0);
    assert_eq!(ord[1].reason, Bcm5720PickReason::PreferFunc0);
}

#[test]
fn pick_dedicated_lom_lstatus_beats_snp_ape_mac() {
    let link = [true, false];
    let (ord, n) = pick_bcm5720_try_order(&r640_cands(), &link, MAC_FUNC1, None);
    assert_eq!(n, 2);
    assert_eq!(ord[0].func, 0);
    assert_eq!(ord[0].reason, Bcm5720PickReason::PreferLink);
    assert_eq!(ord[1].func, 1);
    assert_eq!(ord[1].reason, Bcm5720PickReason::MacMatch);
}

#[test]
fn operator_role_is_tried_before_link() {
    let cands = [(1, 0, 0, MAC_FUNC0), (1, 0, 1, MAC_FUNC1)];
    let link = [false, true];
    let (ord, n) = pick_bcm5720_try_order(&cands, &link, MAC_FUNC0, Some(0));
    assert_eq!(n, 2);
    assert_eq!(ord[0].func, 0);
    assert_eq!(ord[0].reason, Bcm5720PickReason::OperatorRole);
    assert_eq!(ord[1].func, 1);
    assert_eq!(ord[1].reason, Bcm5720PickReason::PreferLink);
    let (ord, n) = pick_bcm5720_try_order(&cands, &link, MAC_FUNC0, Some(1));
    assert_eq!(ord[0].func, 1);
    assert_eq!(ord[0].reason, Bcm5720PickReason::OperatorRole);
}

#[test]
fn effective_lease_mac_keeps_a_foreign_snp_and_drops_the_other_port() {
    let mac0 = MAC_FUNC0;
    let mac1 = [0xb0, 0x26, 0x28, 0x5c, 0x5a, 0x39];
    let snp_3a = MAC_FUNC1;
    let cands = [(1u8, 0u8, 0u8, mac0), (1, 0, 1, mac1)];
    let pick = |func| Bcm5720PciPick {
        bus: 1,
        dev: 0,
        func,
        reason: Bcm5720PickReason::OperatorRole,
    };
    // Dual(1, 0): the operator named func 1 and the lease is func 0's BAR0.
    assert_eq!(effective_lease_mac(&cands, &pick(1), mac0, Some(1)), [0; 6]);
    // Dual(0, 1) fell back onto func 1. Func 0's MAC stays off that port.
    assert_eq!(effective_lease_mac(&cands, &pick(1), mac0, Some(0)), [0; 6]);
    // The named function's scanned BAR0 is not the SNP lease.
    assert_eq!(effective_lease_mac(&cands, &pick(0), snp_3a, Some(0)), [0; 6]);
    // Legacy SNP-on-APE :3a is owned by neither candidate.
    assert_eq!(effective_lease_mac(&cands, &pick(0), snp_3a, None), snp_3a);
    assert_eq!(effective_lease_mac(&cands, &pick(1), snp_3a, None), snp_3a);
}

#[test]
fn e3b_path_idrac_dedicated_is_locked() {
    assert!(e3b_path_idrac_dedicated());
}

#[test]
fn station_mac_prefers_non_zero_lease() {
    let peeked = [0xb0, 0x26, 0x28, 0x5c, 0x5a, 0x39];
    assert_eq!(station_mac(peeked, MAC_FUNC1, false), MAC_FUNC1);
}

#[test]
fn station_mac_falls_back_to_peek_when_lease_zero() {
    let peeked = [0xb0, 0x26, 0x28, 0x5c, 0x5a, 0x39];
    assert_eq!(station_mac(peeked, [0; 6], false), peeked);
}

#[test]
fn station_mac_live_gphy_keeps_eno3_not_ape_snp() {
    let peeked_eno3 = MAC_FUNC0;
    let ape_snp = MAC_FUNC1;
    assert_eq!(station_mac(peeked_eno3, ape_snp, true), peeked_eno3);
    assert_eq!(station_mac(peeked_eno3, ape_snp, false), ape_snp);
}

#[test]
fn pick_neither_func0_nor_1_uses_first() {
    let cands = [(2, 0, 2, MAC_FUNC0)];
    let p = pick_bcm5720_pci(&cands, MAC_FUNC1).unwrap();
    assert_eq!((p.bus, p.dev, p.func), (2, 0, 2));
    assert_eq!(p.reason, Bcm5720PickReason::FirstCand);
}

#[test]
fn iron_pci_id_is_14e4_165f_only() {
    assert!(pci_id_is_bcm5720(BCM5720_VENDOR, BCM5720_DEVICE));
    assert!(!pci_id_is_bcm5720(0x14e4, 0x1657)); // BCM5719 — not the census pick
    assert!(!pci_id_is_bcm5720(0x8086, 0x100E));
    assert!(!pci_id_is_bcm5720(0x8086, 0x1572));
}

#[test]
fn rx_bd_parse_requires_end_no_error() {
    assert_eq!(rx_bd_packet_len(64, 0, 0), None);
    assert_eq!(rx_bd_packet_len(64, 0x0004, 0x0001_0000), None);
    assert_eq!(rx_bd_packet_len(64, 0x0404, 0), None);
    assert_eq!(rx_bd_packet_len(0, 0x0004, 0), None);
    assert_eq!(rx_bd_packet_len(ETH_FCS_LEN as u32, 0x0004, 0), None);
    assert_eq!(rx_bd_packet_len(9000, 0x0004, 0), None);
    assert_eq!(rx_bd_packet_len(64, 0x0004, 0), Some(64 - ETH_FCS_LEN));
    assert_eq!(
        rx_bd_packet_len(RX_LEN_MAX_HW as u32, 0x0004, 0),
        Some(FRAME_MAX)
    );
    assert_eq!(
        rx_bd_packet_len(FRAME_MAX as u32, 0x0004, 0),
        Some(FRAME_MAX - ETH_FCS_LEN)
    );
}

#[test]
fn parse_mocked_rx_bd_bytes_good_frame() {
    let mut raw = [0u8; 32];
    raw[8] = 64;
    raw[12] = 0x04;
    assert_eq!(parse_mocked_rx_bd_bytes(&raw), Some(64 - ETH_FCS_LEN));
    raw[20] = 0;
    raw[21] = 0;
    raw[22] = 0;
    raw[23] = 1;
    assert_eq!(parse_mocked_rx_bd_bytes(&raw), None);
}

#[test]
fn fuzz_parse_mocked_rx_bd_bytes_never_panics() {
    for flags in 0u8..=255 {
        for err_hi in [0u8, 1, 0xff] {
            for length in [0u16, 64, 1514, 1518, 65535] {
                let mut raw = [0u8; 32];
                let lb = length.to_le_bytes();
                raw[8] = lb[0];
                raw[9] = lb[1];
                raw[12] = flags;
                raw[23] = err_hi;
                let n = parse_mocked_rx_bd_bytes(&raw);
                if let Some(got) = n {
                    assert!(got > 0 && got <= FRAME_MAX);
                }
            }
        }
    }
}

#[cfg(miri)]
#[test]
fn miri_parse_mocked_rx_bd_bytes() {
    let mut raw = [0u8; 32];
    raw[8] = 128;
    raw[12] = 0x04;
    assert_eq!(parse_mocked_rx_bd_bytes(&raw), Some(128 - ETH_FCS_LEN));
}

#[cfg(kani)]
#[kani::proof]
fn kani_rx_bd_packet_len_bounds() {
    let idx_len: u32 = kani::any();
    let type_flags: u32 = kani::any();
    let err_vlan: u32 = kani::any();
    if let Some(n) = rx_bd_packet_len(idx_len, type_flags, err_vlan) {
        assert!(n > 0 && n <= FRAME_MAX);
    }
}

#[test]
fn bringup_follows_linux_tg3_not_bnxt() {
    let src = include_str!("bcm5720_mmio.rs");
    assert!(src.contains("Linux `tg3`"));
    assert!(src.contains("**not** `bnxt`"));
    assert!(src.contains("GRC_MISC_CFG_PRESERVE_PCIE"));
    assert!(src.contains("RDMAC_MODE"));
    assert!(src.contains("WDMAC_MODE"));
    assert!(src.contains("5717_PLUS"));
    assert!(src.contains("do not program RCVDBDI_STD_BD+NIC_ADDR"));
    assert!(src.contains("RCVDBDI_MODE_INV_RING_SZ"));
    assert!(src.contains("RCVBDI_STD_THRESH"));
    assert!(src.contains("DEFAULT_MB_MACRX_LOW_WATER_57765"));
    assert!(src.contains("phy_addr = u32::from(func) + 1"));
    assert!(src.contains("tg3_write_sig_pre_reset"));
    assert!(src.contains("fn station_mac("));
    assert!(src.contains("station live LOM MAC"));
    assert!(src.contains("not APE SNP"));
    assert!(src.contains("BMSR_LSTATUS"));
    assert!(src.contains("RX_MODE_PROMISC"));
    assert!(src.contains("link=up"));
    assert!(src.contains("fn decode_phy_link("));
    assert!(src.contains("fn mac_mode_from_link("));
    assert!(src.contains("tg3_adjust_link"));
    assert!(src.contains("BMCR_RESET"));
    assert!(src.contains("MII_TG3_AUXCTL_SHDWSEL_PWRCTL"));
    assert!(src.contains("MII_TG3_AUXCTL_MISC_FORCE_AMDIX"));
    assert!(src.contains("CPMU_CTRL_LINK_IDLE_MODE"));
    assert!(src.contains("fn phy_addr_5717_plus("));
    assert!(src.contains("tg3_bmcr_reset"));
    assert!(src.contains("inherit SNP analog"));
    assert!(src.contains("CORECLK_RESET for DMA"));
    assert!(src.contains("fn inherit_skips_chip_reset("));
    assert!(src.contains("fn ring_idx("));
    assert!(src.contains("fn rx_return_pending("));
    assert!(src.contains("HOSTCC_MODE_NOW"));
    assert!(src.contains("ETH_FCS_LEN"));
    assert!(src.contains("fn grc_mode_le_host("));
    assert!(src.contains("GRC_MODE_BSWAP_DATA"));
    assert!(src.contains("grc=bswap+wswap"));
    assert!(src.contains("fn eth_header_view("));
    assert!(src.contains("fn dump_first_rx("));
    assert!(src.contains("fn dump_first_tx("));
    assert!(src.contains("fn rx_dump_is_interesting("));
    assert!(src.contains("fn reset_host_nic_frame_dumps("));
    assert!(src.contains("HOST-NIC BCM5720 tx to="));
    assert!(src.contains("pre-reset bmsr"));
    assert!(src.contains("MII_TG3_MISC_SHDW"));
    assert!(src.contains("skip CORECLK_RESET"));
    assert!(src.contains("MII_TG3_MISC_SHDW_APD_ENABLE"));
    assert!(src.contains("fn inherit_snp_phy("));
    assert!(src.contains("reuse (armed post-EBS)"));
    assert!(src.contains("fn pick_bcm5720_try_order("));
    assert!(src.contains("fallback=func0 (NCSI/LOM1)"));
    assert!(src.contains("try next func"));
    assert!(src.contains("bmsr="));
    assert!(src.contains("fn skip_coreclk_reset("));
    assert!(src.contains("Follow Linux `tg3_chip_reset`"));
    assert!(src.contains("fn skip_bmcr_reset("));
    assert!(src.contains("fn ape_host_nophylock("));
    assert!(src.contains("fn keep_ape_phy_for_idrac("));
    assert!(src.contains("fn e3b_path_idrac_dedicated("));
    assert!(src.contains("Dedicated iDRAC NIC"));
    assert!(src.contains("keep-ape-phy=yes"));
    assert!(src.contains("keep APE PHY (iDRAC NCSI)"));
    assert!(src.contains("ape-nophylock="));
    assert!(src.contains("phy_reset=pre skip (ape-ncsi)"));
    assert!(src.contains("fn ape_ncsi_enabled("));
    assert!(src.contains("phy_reset=pre"));
    assert!(src.contains("an-restart="));
    assert!(src.contains("phy_setup=post"));
    assert!(src.contains("pci-restore="));
    assert!(src.contains("ape-grc="));
    assert!(src.contains("fn pci_cfg_save_dword_count("));
    assert!(src.contains("fn skip_http_listen_without_lstatus("));
    assert!(src.contains("fn peek_bcm5720_bmsr_pre_ebs("));
    assert!(src.contains("pre-EBS cand"));
    assert!(src.contains("tg3_reset_hw"));
    assert!(src.contains("tg3_setup_phy(false)"));
    assert!(src.contains("skip CORECLK_RESET (keep GPHY analog)"));
    assert!(src.contains("ape-ncsi="));
    assert!(src.contains("eee=off"));
    assert!(src.contains("TG3_CPMU_EEE_MODE"));
    assert!(src.contains("APE_FW_FEATURE_NCSI"));
    assert!(src.contains("CPMU_CTRL_LINK_SPEED_MODE"));
    assert!(src.contains("fn ape_phy_lock_num("));
    assert!(src.contains("fn ape_fw_ready("));
    assert!(src.contains("fn pci_mem_bar_addr("));
    assert!(src.contains("TG3_APE_PER_LOCK_REQ"));
    assert!(src.contains("TG3_APE_SEG_SIG"));
    assert!(src.contains("APE_HOST_BEHAV_NO_PHYLOCK"));
    assert!(src.contains("ape-bar="));
    assert!(src.contains("ape-fw="));
    assert!(src.contains("pci_ioremap_bar"));
    assert!(!src.contains("drivers/net/ethernet/broadcom/bnxt"));
}

#[test]
fn inherit_snp_phy_follows_bmsr_lstatus() {
    assert!(!inherit_snp_phy(0x7949));
    assert!(inherit_snp_phy(0x0004));
    assert!(inherit_snp_phy(0x794d));
    assert!(inherit_snp_phy(0x796d)); // iron COM2 live LOM :38
}

#[test]
fn inherit_skips_chip_reset_is_false() {
    assert!(!inherit_skips_chip_reset());
}

#[test]
fn ring_idx_wraps_at_32() {
    assert_eq!(RING, 32);
    assert_eq!(RING_MASK, 31);
    assert_eq!(ring_idx(0), 0);
    assert_eq!(ring_idx(31), 31);
    assert_eq!(ring_idx(32), 0);
    assert_eq!(ring_idx(32 + 13), 13);
}

#[test]
fn grc_mode_le_host_sets_linux_le_bswap() {
    let m = grc_mode_le_host();
    assert!(grc_mode_is_linux_le(m));
    // WSWAP_DATA without BSWAP_DATA is the iron miss (frame ethertype scrambled).
    assert!(!grc_mode_is_linux_le(m & !0x10));
}

#[test]
fn eth_header_view_arp_broadcast() {
    let mut f = [0u8; 42];
    f[0..6].fill(0xff);
    f[6..12].copy_from_slice(&MAC_FUNC0);
    f[12] = 0x08;
    f[13] = 0x06;
    let (dst, src, etype) = eth_header_view(&f).unwrap();
    assert_eq!(dst, [0xff; 6]);
    assert_eq!(src, MAC_FUNC0);
    assert_eq!(etype, ETHERTYPE_ARP);
    assert_eq!(eth_dst_kind(dst, MAC_FUNC0), "bcast");
    assert_eq!(eth_dst_kind(MAC_FUNC0, MAC_FUNC0), "us");
    assert_eq!(eth_dst_kind(MAC_FUNC1, MAC_FUNC0), "other");
    assert!(eth_header_view(&f[..13]).is_none());
    assert!(rx_dump_is_interesting(&f, MAC_FUNC0));
    let mut to_us = f;
    to_us[0..6].copy_from_slice(&MAC_FUNC0);
    to_us[12] = 0x08;
    to_us[13] = 0x00;
    assert!(rx_dump_is_interesting(&to_us, MAC_FUNC0));
    let mut other = f;
    other[0..6].copy_from_slice(&MAC_FUNC1);
    other[12] = 0x08;
    other[13] = 0x00;
    assert!(!rx_dump_is_interesting(&other, MAC_FUNC0));
    assert!(!rx_dump_is_interesting(&f[..13], MAC_FUNC0));
}

#[test]
fn eth_header_view_wswap_only_scrambles_etype() {
    // Native ARP broadcast, then 32-bit word swap (WSWAP_DATA without BSWAP).
    let native = [
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xb0, 0x26, 0x28, 0x5c, 0x5a, 0x38, 0x08, 0x06, 0x00,
        0x01,
    ];
    let mut swapped = [0u8; 16];
    for i in 0..4 {
        swapped[i * 4] = native[i * 4 + 2];
        swapped[i * 4 + 1] = native[i * 4 + 3];
        swapped[i * 4 + 2] = native[i * 4];
        swapped[i * 4 + 3] = native[i * 4 + 1];
    }
    let (_, _, etype) = eth_header_view(&swapped).unwrap();
    assert_ne!(etype, 0x0806);
}

#[test]
fn rx_return_pending_matches_iron_wrap() {
    // Caught up.
    assert!(!rx_return_pending(28, 28));
    // Four more frames wrap hardware producer 28 → 0.
    assert!(rx_return_pending(0, 28));
    // Unmasked software 32 vs hardware 13 must not look "behind by 64K".
    assert!(rx_return_pending(13, 32));
    assert!(!rx_return_pending(13, 13));
    assert!(!rx_return_pending(13, 13 + 32));
}

#[test]
fn skip_coreclk_reset_is_false_after_ncsi_skip_bmcr() {
    assert!(!skip_coreclk_reset());
}

#[test]
fn skip_bmcr_reset_when_ape_ncsi_keeps_idrac_phy() {
    assert!(keep_ape_phy_for_idrac());
    assert!(skip_bmcr_reset(true));
    assert!(!skip_bmcr_reset(false));
}

#[test]
fn ape_host_nophylock_is_true_to_keep_idrac() {
    assert!(ape_host_nophylock());
}

#[test]
fn pci_cfg_save_is_64_dwords() {
    assert_eq!(pci_cfg_save_dword_count(), 64);
}

#[test]
fn skip_listen_without_lstatus_is_true() {
    assert!(skip_http_listen_without_lstatus());
}

#[test]
fn ape_ncsi_enabled_reads_tg3_ape_fw_features_bit1() {
    const NCSI: u32 = 0x0000_0002;
    assert!(!ape_ncsi_enabled(0));
    assert!(ape_ncsi_enabled(NCSI));
    assert!(ape_ncsi_enabled(NCSI | 0x1));
    assert!(!ape_ncsi_enabled(0x1));
}

#[test]
fn iron_cpmu_4000_is_link_speed_not_idle() {
    assert!(cpmu_is_link_speed_mode(0x0000_4000));
    assert!(!cpmu_is_link_speed_mode(0x0000_0200));
    assert!(!cpmu_is_link_speed_mode(0));
}

#[test]
fn ape_phy_lock_num_matches_linux_func() {
    assert_eq!(ape_phy_lock_num(0), 0);
    assert_eq!(ape_phy_lock_num(1), 2);
    assert_eq!(ape_phy_lock_num(2), 3);
    assert_eq!(ape_phy_lock_num(3), 5);
}

#[test]
fn ape_per_lock_regs_are_5717_plus() {
    assert_eq!(ape_per_lock_req(2), 0x8408);
    assert_eq!(ape_per_lock_grant(2), 0x8428);
    assert_eq!(ape_lock_req_bit(2, 1), 0x1000);
    assert_eq!(ape_lock_req_bit(4, 1), 1 << 1);
    assert_eq!(ape_lock_req_bit(4, 0), 0x1000);
    assert_eq!(ape_lock_init_grant_bit(0, 1), 0x1000);
    assert_eq!(ape_lock_init_grant_bit(1, 1), 1 << 1);
    assert_eq!(ape_lock_init_grant_bit(7, 1), 1 << 1);
}

#[test]
fn ape_fw_ready_needs_magic_and_ready_bit() {
    assert!(ape_fw_ready(0x4150_4521, 0x100));
    assert!(!ape_fw_ready(0, 0x100));
    assert!(!ape_fw_ready(0x4150_4521, 0));
}

#[test]
fn pci_mem_bar_addr_32_and_64() {
    assert_eq!(pci_mem_bar_addr(1, 0), 0);
    assert_eq!(pci_mem_bar_addr(0x9290_0000, 0), 0x9290_0000);
    assert_eq!(pci_mem_bar_addr(0x9290_0004, 0), 0x9290_0000);
    assert_eq!(pci_mem_bar_addr(0x0000_0004, 0x0000_0001), 0x1_0000_0000);
}

#[test]
fn iron_bmsr_7949_is_link_down_an_incomplete() {
    const IRON: u16 = 0x7949;
    assert!(!bmsr_link_up(IRON));
    assert!(!bmsr_an_complete(IRON));
    assert!(bmsr_an_complete(0x0020));
}

#[test]
fn phy_addr_5717_plus_copper_func1_is_2() {
    assert_eq!(phy_addr_5717_plus(1, 0), 2);
    assert_eq!(phy_addr_5717_plus(0, 0), 1);
    assert_eq!(phy_addr_5717_plus(1, 0x100), 9);
}

#[test]
fn bmsr_link_up_is_bit2() {
    assert!(!bmsr_link_up(0));
    assert!(bmsr_link_up(0x0004));
    assert!(!bmsr_link_up(0x0002));
}

#[test]
fn decode_phy_link_prefers_1000_full() {
    assert_eq!(decode_phy_link(0x01E1, 0x0C00), (1000, true));
    assert_eq!(decode_phy_link(0x01E1, 0x0400), (1000, false));
    assert_eq!(decode_phy_link(0x0100, 0), (100, true));
    assert_eq!(decode_phy_link(0x0080, 0), (100, false));
    assert_eq!(decode_phy_link(0x0040, 0), (10, true));
    assert_eq!(decode_phy_link(0, 0), (10, false));
}

#[test]
fn mac_mode_from_link_gmii_vs_mii() {
    const GMII: u32 = 0x08;
    const MII: u32 = 0x04;
    const HALF: u32 = 0x02;
    let g = mac_mode_from_link(1000, true);
    let m = mac_mode_from_link(100, true);
    let h = mac_mode_from_link(100, false);
    assert_eq!(g & 0x0c, GMII);
    assert_eq!(m & 0x0c, MII);
    assert_eq!(h & HALF, HALF);
    assert_eq!(g & HALF, 0);
}

#[test]
fn egress_phy_plan_brings_a_dark_function_1_link_up_without_touching_a_live_one() {
    // Iron d7e2e24f: guest `TX 15 packets RX 0`, `ip neigh` FAILED, carrier 1
    // (virtio always says up). Pre-EBS peek: function 1 `bmsr=7949` (no
    // LSTATUS, no ANEGCOMPLETE) against function 0 `796d`. arm_egress set
    // MAC_MODE GMII and never looked at the PHY.
    assert_eq!(egress_phy_plan(0x796d, 0x1140), EgressPhyPlan::Up, "SPA-style live link");
    assert_eq!(egress_phy_plan(0x7949, 0x1140), EgressPhyPlan::Restart, "AN on, no link");
    assert_eq!(egress_phy_plan(0x7949, 0x1940), EgressPhyPlan::ClearThenRestart, "PDOWN");
    assert_eq!(egress_phy_plan(0x7949, 0x1540), EgressPhyPlan::ClearThenRestart, "ISOLATE");
    assert_eq!(egress_phy_plan(0x7949, 0x0000), EgressPhyPlan::Restart, "AN off, no link");
    // Link polling moved to host_link::poll_due (both directions, both ports).
    // Host builds have no function 1.
    assert_eq!(egress_wire(), EgressWire::default());
    assert!(!egress_wire().armed);
    let src = include_str!("bcm5720_mmio.rs");
    let arm = src
        .split_once("unsafe fn arm_egress()")
        .expect("arm")
        .1
        .split_once("pub fn mac_address")
        .expect("mac")
        .0;
    assert!(
        arm.contains("egress_phy_kick(bar, func, ape);"),
        "PHY looked at once the rings are armed"
    );
    let kick = src
        .split_once("unsafe fn egress_phy_kick(mmio: u64, func: u8, ape: ApeCtx)")
        .expect("kick")
        .1;
    let kick = kick.split_once("unsafe fn egress_adjust_mac").expect("adjust").0;
    assert!(kick.contains("ape_ncsi_at(ape)"));
    assert!(kick.contains("keep-ape-phy=yes"));
    assert!(kick.contains("BMCR_ANENABLE | BMCR_ANRESTART"));
    assert!(!kick.contains("BMCR_RESET"), "no PHY reset on a port iDRAC may share");
    assert!(!kick.contains("tsc_spin_ms(20)"), "no link wait inside a VM exit");
    let mode_at = kick.find("MAC_MI_MODE").expect("MDIO clock before the PHY read");
    let phy_at = kick.find("egress_phy_addr").expect("phy");
    assert!(mode_at < phy_at, "MAC_MI_MODE is programmed before the first MDIO");
    assert!(kick.contains("MAC_MI_MODE_BASE | MAC_MI_MODE_500KHZ_CONST"));
    assert!(kick.contains("tsc_spin_ms(1)"));
    let recv = src.split_once("unsafe fn egress_recv_uefi").expect("recv").1;
    let recv = recv.split_once("unsafe fn egress_phy_addr").unwrap_or((recv, "")).0;
    assert!(
        !recv.contains("egress_link_tick"),
        "Core 0 polls both ports; AP recv does not"
    );
    let tick = src
        .split_once("unsafe fn host_link_tick_uefi()")
        .expect("tick")
        .1
        .split_once("unsafe fn find_peer_function")
        .expect("peer")
        .0;
    let poll = tick.split_once("let egress_snap").expect("snap").1;
    let (locked, after) = poll.split_once("};").expect("lock ends");
    assert!(locked.contains("Guard::lock()"));
    assert!(after.contains("egress_link_tick("));
    assert!(!after[..after.find("egress_link_tick(").unwrap()].contains("Guard::lock()"));
    assert!(src.contains("const MAC_TX_STATS_OCTETS: u32 = 0x800;"));
    assert!(src.contains("const MAC_RX_STATS_OCTETS: u32 = 0x880;"));
}

#[test]
fn egress_arm_runs_the_tg3_reset_hw_sequence_on_function_1() {
    // Iron 99f003c1 (first boot with :39 cabled, lpa=45e1): the rings were
    // programmed on what UNDI left at ExitBootServices. txp=8/0, wtx=0/0,
    // rcb=0, then MAC_MODE e04804 -> 19e04804 (APE_TX_EN|APE_RX_EN|KEEP_
    // FRAME_IN_WOL) two seconds after the first guest frame: the firmware
    // re-took the port because no driver START ever named function 1.
    let src = include_str!("bcm5720_mmio.rs");
    let arm = src
        .split_once("unsafe fn arm_egress()")
        .expect("arm")
        .1
        .split_once("pub fn mac_address")
        .expect("mac")
        .0;
    // Linux probe order: APE driver START through this function's BAR2,
    // MISC_HOST_CTRL, halt, CORECLK_RESET under the GRC lock, bootcode
    // magic, core blocks, bus master, rings, MAC, DMA, HOSTCC, completion.
    let order = [
        "ape_ctx_for(bus, dev, func)",
        "ape_lock_init_at(ape);",
        "ape_host_driver_start_at(ape)",
        "TG3PCI_MISC_HOST_CTRL as u8,",
        "halt_mac_dma(bar);",
        "chip_reset_at(bar, bus, dev, func, ape, egress_say)",
        "wait_fw_magic(bus, dev, func)",
        "enable_core_blocks(bar)",
        "enable_bus_master(bus, dev, func);",
        "init_rings(dma);",
        "program_rings(bar, bus, dev, func, dma);",
        "enable_mac(bar, port.phy_mac)",
        "enable_dma_engines(bar);",
        "enable_hostcc(bar);",
        "enable_completion_blocks(bar);",
        "MAILBOX_SNDHOST_PROD_IDX_0, 0);",
        "egress_phy_kick(bar, func, ape);",
    ];
    let mut at = 0usize;
    for step in order {
        let rel = arm[at..]
            .find(step)
            .unwrap_or_else(|| panic!("arm_egress is missing `{step}` after offset {at}"));
        at += rel + step.len();
    }
    // The old arm programmed rings on the UNDI state. It must not come back.
    let before_reset = arm.split_once("chip_reset_at(").expect("reset").0;
    assert!(!before_reset.contains("program_rings("), "rings only after the chip reset");
    assert!(!before_reset.contains("enable_mac("), "MAC only after the chip reset");
    // The PHY lock stays with iDRAC: no `ape_lock_now` / phylock take here.
    assert!(!arm.contains("ape_lock_now()"), "no PHY lock on a port iDRAC may share");
    // ADR-021 D4: the port is the one the SPA NIC init discovered; that
    // record is always built with the phylock not taken.
    assert!(arm.contains("guest_egress::discovered()"));
    let disc = include_str!("guest_egress.rs")
        .split_once("pub fn discovered()")
        .expect("discovered")
        .1
        .split_once("pub fn discovered_phy_mac")
        .expect("phy")
        .0;
    assert!(disc.contains("phylock: false,"));
    // The arm runs inside a Linux VM exit where `write_str` is hushed; every
    // COM2 line of the arm goes through the nowait path.
    assert!(!arm.contains("serial_step("), "serial_step is dropped under earlycon share");
    assert!(!arm.contains("crate::boot::serial::write_str("), "write_str is hushed");
    assert!(arm.contains("egress_say(\"boot: M8.9 egress :39 ape=\");"));
    assert!(arm.contains("fw-magic=yes"));
    assert!(arm.contains("grc=bswap+wswap memarb=1 bufmgr=1"));
    assert!(arm.contains("egress_say(\"boot: M8.9 egress rings armed pci=\");"));
    // chip_reset_at takes the GRC lock with the caller's APE context and
    // prints through the caller's `say`, so function 1 does not claim the
    // SPA's lock bits or lose its lines.
    let reset = src
        .split_once("unsafe fn chip_reset_at(")
        .expect("reset_at")
        .1
        .split_once("fn wait_fw_magic")
        .expect("fw")
        .0;
    assert!(reset.contains("ape_lock_num_at(ape, TG3_APE_LOCK_GRC)"));
    assert!(reset.contains("ape_unlock_num_at(ape, TG3_APE_LOCK_GRC);"));
    assert!(!reset.contains("serial_step("), "chip_reset_at prints via `say`");
    assert!(src.contains("chip_reset_at(mmio, bus, dev, func, ape_ctx_spa(), serial_step)"));
    // The SPA path still runs the same core-block writes through the helper.
    let hw = src.split_once("unsafe fn hw_init(").expect("hw").1;
    let hw = hw.split_once("unsafe fn enable_core_blocks").expect("core").0;
    assert!(hw.contains("enable_core_blocks(mmio)"));
    assert!(hw.contains("grc=bswap+wswap (Linux LE tg3)"));
    let core = src.split_once("unsafe fn enable_core_blocks(mmio: u64) -> bool {").expect("core").1;
    let core = core.split_once("unsafe fn chip_reset(").expect("end").0;
    for reg in [
        "MEMARB_MODE, MODE_ENABLE",
        "GRC_MODE, grc",
        "BUFMGR_MODE, MODE_ENABLE",
        "FTQ_RESET, 0xFFFF_FFFF",
    ] {
        assert!(core.contains(reg), "enable_core_blocks writes {reg}");
    }
    // The APE START names the function it runs on (Linux keeps one
    // `aperegs` per port): the lock bits come from `ape.pci_fn`.
    let start = src.split_once("unsafe fn ape_host_driver_start_at(ape: ApeCtx) -> bool {").expect("start").1;
    let start = start.split_once("unsafe fn read_mac").expect("end").0;
    assert!(start.contains("TG3_APE_HOST_DRVR_STATE_START"));
    assert!(start.contains("ape_lock_req_bit(TG3_APE_LOCK_MEM, ape.pci_fn)"));
}

#[test]
fn bcm5720_advertises_burst_window_above_one_segment() {
    assert_eq!(super::BCM5720_MAX_BURST_SIZE, 12);
    assert!(super::BCM5720_MAX_BURST_SIZE * 2 + 8 <= RING);
    let src = include_str!("bcm5720.rs");
    assert!(src.contains("Some(bcm5720_mmio::BCM5720_MAX_BURST_SIZE)"));
    assert!(!src.contains("caps.max_burst_size = Some(1)"));
}
