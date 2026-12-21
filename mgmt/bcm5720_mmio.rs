//! BCM5720 (`14e4:165f`) MMIO/DMA — iron NIC `unsafe` module (ADR-013 Phase D).
//!
//! Pillar: [Z] [D]
//! Proven Core: **outside** (ADR-002 / ADR-013)
//!
//! All BAR0 MMIO, APE BAR2 (Linux `pci_ioremap_bar(..., BAR_2)`), mailbox,
//! SRAM window, and RX/TX ring DMA for the R640
//! census NIC live here. Bind **one** function: live `BMSR_LSTATUS` first
//! (Dedicated iDRAC + host LOM jack), else exact MAC match to the parked SNP
//! lease, else func 0 (LOM1), then func 1. Do not start X710/i40e. Bring-up runs immediately after
//! ExitBootServices (UNDI analog still warm); HTTP listen is after BOOT-OK.
//!
//! Register map and bring-up: Broadcom Tigon3 / **Linux `tg3`**
//! (`drivers/net/ethernet/broadcom/tg3.c`) and BCM571X/BCM5720 Programmer’s
//! Guide ch. 7. BCM5720 (`14e4:165f`) is **not** `bnxt` — that driver is
//! BCM57416 10G. PRE-EBS SNP already has copper; peek `BMSR` **before**
//! `CORECLK_RESET`. Inherit SNP analog when `LSTATUS` is set (do not
//! `BMCR_RESET` a live PHY) but still `tg3_chip_reset` so DMA leaves UNDI.
//! Iron 2026-08-19: `phy_reset=pre` then
//! `CORECLK_RESET` still `bmsr=7949` / `lpa=0000` with working MDIO
//! (`ape-lock=yes id=0362:5f60`). Skip-`CORECLK_RESET` then skip-`BMCR_RESET`
//! still `cand bmsr=7949` immediately after EBS with `ape-ncsi=yes`.
//! Iron 2026-08-19 complete COM2 (`1404f055`): `CORECLK_RESET` without
//! `BMCR_RESET` still `cand bmsr=7949` then `link=timeout`; PRE-EBS SNP HTTP
//! on `:3a` is not E3b. **Follow Linux `tg3_chip_reset`:** save/restore 64
//! PCI config dwords + APE GRC lock around `CORECLK_RESET`, then
//! `tg3_setup_phy(false)` (APD + Auto-MDIX + AN, still no `BMCR_RESET` when
//! NCSI). Iron 2026-08-19 EFI `ec08c00f` (`pci-restore=64` / `phy_setup=post`
//! / `ape-grc=yes`) still `cand bmsr=7949` then `skip listen (no LSTATUS)`.
//! PCI restore is closed. Iron 2026-08-19 EFI `42b42c99`: PRE-EBS SNP
//! leased `:3a` while both host GPHYs were already `pre-EBS cand bmsr=7949`.
//! Host MDIO never saw the cable (APE/NCSI MAC `:3a`, BAR0 peeks `:38`/`:39`).
//! Do **not** take the PHY from APE (`APE_HOST_BEHAV_NO_PHYLOCK` stays set;
//! skip `BMCR_RESET` when `ape-ncsi=yes`). iDRAC Shared LOM / NCSI uses that
//! analog — stealing it can drop iDRAC. Linux `tg3` keeps NO_PHYLOCK for
//! `APE_HAS_NCSI`. **E3b path (locked):** iDRAC NIC Selection = Dedicated;
//! host mgmt Ethernet on a LOM jack (not the iDRAC dedicated RJ45). Prefer
//! live `BMSR_LSTATUS` over the APE MAC `:3a`. Station is the live LOM BAR0
//! MAC when that GPHY has copper (Ubuntu `eno3` `:38`); do not overlay SNP
//! `:3a`. Iron 2026-08-19 EFI `26573eb1`: SNP residual MAC `:38`, lease
//! `10.99.99.144`, `pre-EBS cand …:38 bmsr=796d`, `inherit SNP PHY (skip
//! CORECLK_RESET)`, `link=up speed=1000 duplex=full`, rings armed, AfterBootOk
//! listen never printed `HOST-NIC TCP accept`. Wrong-port is closed. Skip-CORECLK
//! DMA steal is closed. Do not HTTP-listen when `LSTATUS` is clear. Wait
//! `BMSR_LSTATUS` and set `MAC_MODE` MII vs GMII (`tg3_adjust_link`).
//! `RX_MODE_PROMISC` is on. Linux `tg3_rx` length includes FCS (strip 4).
//! RX/TX ring indices wrap at RING (Linux `rx_ret_ring_mask`). Iron COM2
//! ring-mask EFI: `rx_ok` 0→70 with `rx_prod` wrapping 24→0, `rx_drop=0`,
//! `tx_prod=0` the whole listen — BD parse is closed; smoltcp never TX.
//! Linux LE `tg3` sets `GRC_MODE_BSWAP_DATA | GRC_MODE_WSWAP_DATA |
//! GRC_MODE_WSWAP_NONFRM_DATA`. WSWAP-only dword-swaps frame bytes so
//! ethertype at offset 12 is not 0x0806/0x0800 and ARP/IPv4 never parse.
//! First RX frames dump dest/etype/len on COM2. Poll-mode; MSI-X is not
//! enabled (ADR-013). Host tests parse mocked RX BDs only.

use crate::mgmt::pci_census::{pci_id_is_iron_census, IRON_CENSUS_DEVICE, IRON_CENSUS_VENDOR};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

#[cfg(feature = "uefi-bin")]
use core::sync::atomic::AtomicU64;

#[cfg(feature = "uefi-bin")]
use crate::mgmt::e1000_mmio::{pci_read32, pci_write32};

pub const BCM5720_VENDOR: u16 = IRON_CENSUS_VENDOR;
pub const BCM5720_DEVICE: u16 = IRON_CENSUS_DEVICE;

pub const RING: usize = 32;
/// Max TCP burst in MTU units advertised to `smoltcp` on BCM5720.
/// `Some(1)` clamps the advertised receive window to ~2 segments (~2.9 KiB),
/// capping remote/VPN ISO uploads to ~0.18 MiB/s despite `RING = 32` and a
/// 96 KiB `TCP_RX` buffer. `12` allows up to ~24 frames in flight while
/// keeping >= 8 slots of headroom in `RING` and `HOST_RX_Q` for ARP/guest traffic.
pub const BCM5720_MAX_BURST_SIZE: usize = 12;
const _: () = assert!(BCM5720_MAX_BURST_SIZE > 1 && BCM5720_MAX_BURST_SIZE * 2 + 8 <= RING);
/// Linux `tg3` `rx_ret_ring_mask`. Hardware producer/consumer wrap at RING.
pub const RING_MASK: u16 = (RING as u16) - 1;
pub const PKT: usize = 2048;
pub const FRAME_MAX: usize = 1514;
/// Linux `ETH_FCS_LEN`. Tigon3 RX BD length includes the FCS.
pub const ETH_FCS_LEN: usize = 4;
/// Max Ethernet frame on the wire including FCS (`FRAME_MAX + ETH_FCS_LEN`).
pub const RX_LEN_MAX_HW: usize = FRAME_MAX + ETH_FCS_LEN;

const RXD_FLAG_END: u32 = 0x0004;
const RXD_FLAG_ERROR: u32 = 0x0400;
const RXD_ERR_MASK: u32 = 0xFFFF_0000;
const RXD_OPAQUE_RING_STD: u32 = 0x0001_0000;
const TXD_FLAG_END: u32 = 0x0004;
const TXD_LEN_SHIFT: u32 = 16;

const PCI_CMD_MEM: u16 = 1 << 1;
const PCI_CMD_BUSMASTER: u16 = 1 << 2;

const TG3PCI_MISC_HOST_CTRL: u32 = 0x68;
const MISC_HOST_CTRL_CLEAR_INT: u32 = 1 << 0;
const MISC_HOST_CTRL_MASK_PCI_INT: u32 = 1 << 1;
const MISC_HOST_CTRL_WORD_SWAP: u32 = 1 << 3;
const MISC_HOST_CTRL_INDIR_ACCESS: u32 = 1 << 7;
const MISC_HOST_CTRL_IRQ_MASK_MODE: u32 = 1 << 8;
const MISC_HOST_CTRL_CHIPREV: u32 = 0xFFFF_0000;

const TG3PCI_MEM_WIN_BASE_ADDR: u8 = 0x7C;
const TG3PCI_MEM_WIN_DATA: u8 = 0x84;

const TG3_64BIT_REG_LOW: u32 = 0x04;

const MAILBOX_RCV_STD_PROD_IDX: u32 = 0x268;
const MAILBOX_RCVRET_CON_IDX_0: u32 = 0x280;
const MAILBOX_SNDHOST_PROD_IDX_0: u32 = 0x300;

const MAC_MODE: u32 = 0x400;
const MAC_STATUS: u32 = 0x404;
const MAC_EVENT: u32 = 0x408;
const MAC_LED_CTRL: u32 = 0x40C;
const MAC_ADDR_0_HIGH: u32 = 0x410;
const MAC_ADDR_0_LOW: u32 = 0x414;
const MAC_RX_MTU_SIZE: u32 = 0x43C;
const MAC_MI_COM: u32 = 0x44C;
const MAC_MI_STAT: u32 = 0x450;
const MAC_MI_MODE: u32 = 0x454;
const MAC_TX_MODE: u32 = 0x45C;
const MAC_TX_LENGTHS: u32 = 0x464;
const MAC_RX_MODE: u32 = 0x468;
const MAC_HASH_REG_0: u32 = 0x470;
const MAC_RCV_RULE_CFG: u32 = 0x500;
const MAC_LOW_WMARK_MAX_RX_FRAME: u32 = 0x504;
const MAC_MODE_PORT_MODE_MASK: u32 = 0x0c;
const MAC_MODE_PORT_MODE_MII: u32 = 0x04;
const MAC_MODE_PORT_MODE_GMII: u32 = 0x08;
const MAC_MODE_HALF_DUPLEX: u32 = 0x02;
const MAC_MODE_RXSTAT_ENABLE: u32 = 0x800;
const MAC_MODE_TXSTAT_ENABLE: u32 = 0x4000;
const MAC_MODE_TDE_ENABLE: u32 = 0x20_0000;
const MAC_MODE_RDE_ENABLE: u32 = 0x40_0000;
const MAC_MODE_FHDE_ENABLE: u32 = 0x80_0000;
const MAC_EVENT_LNKSTATE_CHANGED: u32 = 0x1000;
const LED_CTRL_MODE_PHY_1: u32 = 0x800;
const TX_MODE_ENABLE: u32 = 0x02;
const TX_MODE_JMB_FRM_LEN: u32 = 0x40_0000;
const TX_MODE_CNT_DN_MODE: u32 = 0x80_0000;
const RX_MODE_ENABLE: u32 = 0x02;
const RX_MODE_PROMISC: u32 = 0x100;
const MI_COM_CMD_WRITE: u32 = 0x0400_0000;
const MI_COM_CMD_READ: u32 = 0x0800_0000;
const MI_COM_START: u32 = 0x2000_0000;
const MI_COM_BUSY: u32 = 0x2000_0000;
const MI_COM_PHY_ADDR_SHIFT: u32 = 21;
const MI_COM_REG_ADDR_SHIFT: u32 = 16;
const MAC_MI_MODE_BASE: u32 = 0x000C_0000;
const MAC_MI_MODE_500KHZ_CONST: u32 = 0x8000;
const MAC_MI_STAT_LNKSTAT_ATTN_ENAB: u32 = 0x01;
const TX_LENGTHS_DEFAULT: u32 = 0x2620;
const TX_LENGTHS_JMB_FRM_LEN_MSK: u32 = 0x00FF_0000;
const TX_LENGTHS_CNT_DWN_VAL_MSK: u32 = 0xFF00_0000;
const RCV_RULE_CFG_DEFAULT_CLASS: u32 = 0x08;
const RCVLPC_CONFIG_DEFAULT: u32 = 0x181;

const MII_BMCR: u32 = 0;
const MII_BMSR: u32 = 1;
const MII_PHYSID1: u32 = 2;
const MII_PHYSID2: u32 = 3;
const MII_ADVERTISE: u32 = 4;
const MII_LPA: u32 = 5;
const MII_CTRL1000: u32 = 9;
const MII_STAT1000: u32 = 10;
const BMCR_RESET: u16 = 0x8000;
const BMCR_ANRESTART: u16 = 0x0200;
const BMCR_ANENABLE: u16 = 0x1000;
const BMSR_LSTATUS: u16 = 0x0004;
const BMSR_ANEGCOMPLETE: u16 = 0x0020;
const ADVERTISE_COPPER: u16 = 0x0DE1;
const ADVERTISE_1000: u16 = 0x0300;
const MII_TG3_AUX_CTRL: u32 = 0x18;
const MII_TG3_AUXCTL_SHDWSEL_PWRCTL: u16 = 0x0002;
const MII_TG3_AUXCTL_SHDWSEL_MISC: u16 = 0x0007;
const MII_TG3_AUXCTL_MISC_WIRESPD_EN: u16 = 0x0010;
const MII_TG3_AUXCTL_MISC_FORCE_AMDIX: u16 = 0x0200;
const MII_TG3_AUXCTL_MISC_WREN: u16 = 0x8000;
const MII_TG3_AUXCTL_MISC_RDSEL_SHIFT: u16 = 12;
const TG3_CPMU_CTRL: u32 = 0x3600;
const CPMU_CTRL_LINK_IDLE_MODE: u32 = 0x200;
const CPMU_CTRL_LINK_AWARE_MODE: u32 = 0x400;
/// Iron `cpmu=00004000` — not idle. Leave this bit; do not treat as APD.
const CPMU_CTRL_LINK_SPEED_MODE: u32 = 0x4000;
const CPMU_CTRL_GPHY_10MB_RXONLY: u32 = 0x1_0000;
const TG3_CPMU_EEE_MODE: u32 = 0x36B0;
const TG3_CPMU_EEEMD_LPI_ENABLE: u32 = 0x80;
const SG_DIG_STATUS: u32 = 0x5B4;
const SG_DIG_IS_SERDES: u32 = 0x100;
const LPA_1000FULL: u16 = 0x0800;
const LPA_1000HALF: u16 = 0x0400;
const LPA_100FULL: u16 = 0x0100;
const LPA_100HALF: u16 = 0x0080;
const LPA_10FULL: u16 = 0x0040;

const SNDDATAC_MODE: u32 = 0x1000;
const SNDDATAI_MODE: u32 = 0x0C00;
const SNDBDS_MODE: u32 = 0x1400;
const SNDBDI_MODE: u32 = 0x1800;
const SNDBDC_MODE: u32 = 0x1C00;
const RCVLPC_MODE: u32 = 0x2000;
const RCVLPC_CONFIG: u32 = 0x2010;
const RCVDBDI_MODE: u32 = 0x2400;
const RCVDBDI_STD_BD: u32 = 0x2450;
const RCVDCC_MODE: u32 = 0x2800;
const RCVBDI_MODE: u32 = 0x2C00;
const RCVBDI_STD_THRESH: u32 = 0x2C18;
const RCVCC_MODE: u32 = 0x3000;
const RCVLSC_MODE: u32 = 0x3400;
const HOSTCC_MODE: u32 = 0x3C00;
const HOSTCC_MODE_ATTN: u32 = 0x04;
const HOSTCC_MODE_NOW: u32 = 0x08;
const HOSTCC_RXCOL_TICKS: u32 = 0x3C08;
const HOSTCC_TXCOL_TICKS: u32 = 0x3C0C;
const HOSTCC_RXMAX_FRAMES: u32 = 0x3C10;
const HOSTCC_TXMAX_FRAMES: u32 = 0x3C14;
const HOSTCC_STAT_COAL_TICKS: u32 = 0x3C28;
const HOSTCC_STATUS_BLK_HOST_ADDR: u32 = 0x3C38;
const BUFMGR_MODE: u32 = 0x4400;
const BUFMGR_MB_RDMA_LOW_WATER: u32 = 0x4410;
const BUFMGR_MB_MACRX_LOW_WATER: u32 = 0x4414;
const BUFMGR_MB_HIGH_WATER: u32 = 0x4418;
const BUFMGR_DMA_LOW_WATER: u32 = 0x4434;
const BUFMGR_DMA_HIGH_WATER: u32 = 0x4438;
const RDMAC_MODE: u32 = 0x4800;
const WDMAC_MODE: u32 = 0x4C00;
const MEMARB_MODE: u32 = 0x4000;
const FTQ_RESET: u32 = 0x5C00;
const GRC_MODE: u32 = 0x6800;
const GRC_MISC_CFG: u32 = 0x6804;
const GRC_FASTBOOT_PC: u32 = 0x6894;

const MODE_ENABLE: u32 = 0x02;
/// Linux `GRC_MODE_BSWAP_NONFRM_DATA` — BE hosts only (not set on x86).
const GRC_MODE_BSWAP_NONFRM_DATA: u32 = 0x02;
const GRC_MODE_WSWAP_NONFRM_DATA: u32 = 0x04;
/// Linux `GRC_MODE_BSWAP_DATA`. LE `tg3` ORs this with `WSWAP_DATA`.
const GRC_MODE_BSWAP_DATA: u32 = 0x10;
const GRC_MODE_WSWAP_DATA: u32 = 0x20;
const GRC_MODE_NOIRQ_ON_SENDS: u32 = 0x2000;
const GRC_MODE_NOIRQ_ON_RCV: u32 = 0x4000;
const GRC_MODE_HOST_STACKUP: u32 = 0x1_0000;
const GRC_MODE_HOST_SENDBDS: u32 = 0x2_0000;
const GRC_MODE_NO_TX_PHDR_CSUM: u32 = 0x10_0000;
const GRC_MODE_NO_RX_PHDR_CSUM: u32 = 0x80_0000;
const GRC_MISC_CFG_CORECLK_RESET: u32 = 0x01;
const GRC_MISC_CFG_PRESCALAR_SHIFT: u32 = 1;
/// Linux `tg3_chip_reset`: PCIe chips write bit 29 so CORECLK_RESET does not
/// drop the shared PCIe core (GRC bit 0 resets the device core only).
const GRC_MISC_CFG_PRESERVE_PCIE: u32 = 1 << 29;
const DEFAULT_MB_RDMA_LOW_WATER_5705: u32 = 0;
const DEFAULT_MB_MACRX_LOW_WATER_57765: u32 = 0x2A;
const DEFAULT_MB_HIGH_WATER_57765: u32 = 0xA0;
const DEFAULT_DMA_LOW_WATER: u32 = 0x05;
const DEFAULT_DMA_HIGH_WATER: u32 = 0x0A;
const TG3_RX_STD_DMA_SZ: u32 = 1536;
const RCVDBDI_MODE_INV_RING_SZ: u32 = 0x10;
const RDMAC_MODE_ENABLE: u32 = 0x02;
const RDMAC_MODE_TGTABORT_ENAB: u32 = 0x04;
const RDMAC_MODE_MSTABORT_ENAB: u32 = 0x08;
const RDMAC_MODE_PARITYERR_ENAB: u32 = 0x10;
const RDMAC_MODE_ADDROFLOW_ENAB: u32 = 0x20;
const RDMAC_MODE_FIFOOFLOW_ENAB: u32 = 0x40;
const RDMAC_MODE_FIFOURUN_ENAB: u32 = 0x80;
const RDMAC_MODE_FIFOOREAD_ENAB: u32 = 0x100;
const RDMAC_MODE_LNGREAD_ENAB: u32 = 0x200;
const RDMAC_MODE_FIFO_LONG_BURST: u32 = 0x0003_0000;
const WDMAC_MODE_ENABLE: u32 = 0x02;
const WDMAC_MODE_TGTABORT_ENAB: u32 = 0x04;
const WDMAC_MODE_MSTABORT_ENAB: u32 = 0x08;
const WDMAC_MODE_PARITYERR_ENAB: u32 = 0x10;
const WDMAC_MODE_ADDROFLOW_ENAB: u32 = 0x20;
const WDMAC_MODE_FIFOOFLOW_ENAB: u32 = 0x40;
const WDMAC_MODE_FIFOURUN_ENAB: u32 = 0x80;
const WDMAC_MODE_FIFOOREAD_ENAB: u32 = 0x100;
const WDMAC_MODE_LNGREAD_ENAB: u32 = 0x200;
const WDMAC_MODE_STATUS_TAG_FIX: u32 = 0x2000_0000;
const SNDDATAC_MODE_ENABLE: u32 = 0x02;
const SNDBDC_MODE_ENABLE: u32 = 0x02;
const SNDBDC_MODE_ATTN_ENABLE: u32 = 0x04;
const RCVDCC_MODE_ENABLE: u32 = 0x02;
const RCVDCC_MODE_ATTN_ENABLE: u32 = 0x04;
const RCVBDI_MODE_ENABLE: u32 = 0x02;
const RCVBDI_MODE_RCB_ATTN_ENAB: u32 = 0x04;

const NIC_SRAM_SEND_RCB: u32 = 0x100;
const NIC_SRAM_RCV_RET_RCB: u32 = 0x200;
const NIC_SRAM_STATS_BLK: u32 = 0x300;
const NIC_SRAM_FIRMWARE_MBOX: u32 = 0xB50;
const NIC_SRAM_DATA_CFG: u32 = 0xB58;
const NIC_SRAM_DATA_CFG_APE_ENABLE: u32 = 0x20_0000;
/// Linux `pci_ioremap_bar(pdev, BAR_2)` — APE, not BAR0. Config offset 0x18.
const PCI_BAR2_OFF: u8 = 0x18;
const TG3_APE_EVENT: u32 = 0x000C;
const APE_EVENT_1: u32 = 0x0000_0001;
/// Linux `tg3.h`: APE shared memory (same BAR as PER_LOCK on 5717+).
const TG3_APE_SEG_SIG: u32 = 0x4000;
const APE_SEG_SIG_MAGIC: u32 = 0x4150_4521;
const TG3_APE_FW_STATUS: u32 = 0x400C;
const APE_FW_STATUS_READY: u32 = 0x0000_0100;
const TG3_APE_FW_FEATURES: u32 = 0x4010;
const APE_FW_FEATURE_NCSI: u32 = 0x0000_0002;
const TG3_APE_PER_LOCK_REQ: u32 = 0x8400;
const TG3_APE_PER_LOCK_GRANT: u32 = 0x8420;
const APE_LOCK_REQ_DRIVER: u32 = 0x0000_1000;
const APE_LOCK_GRANT_DRIVER: u32 = 0x0000_1000;
const TG3_APE_LOCK_PHY0: u32 = 0;
const TG3_APE_LOCK_GRC: u32 = 1;
const TG3_APE_LOCK_PHY1: u32 = 2;
const TG3_APE_LOCK_PHY2: u32 = 3;
const TG3_APE_LOCK_MEM: u32 = 4;
const TG3_APE_LOCK_PHY3: u32 = 5;
const TG3_APE_LOCK_GPIO: u32 = 7;
const TG3_APE_HOST_SEG_SIG: u32 = 0x4200;
const APE_HOST_SEG_SIG_MAGIC: u32 = 0x484F_5354;
const TG3_APE_HOST_SEG_LEN: u32 = 0x4204;
const APE_HOST_SEG_LEN_MAGIC: u32 = 0x20;
const TG3_APE_HOST_INIT_COUNT: u32 = 0x4208;
const TG3_APE_HOST_DRIVER_ID: u32 = 0x420C;
const APE_HOST_DRIVER_ID_LINUX: u32 = 0xF000_0000;
const TG3_APE_HOST_BEHAVIOR: u32 = 0x4210;
const APE_HOST_BEHAV_NO_PHYLOCK: u32 = 0x0000_0001;
const TG3_APE_HOST_HEARTBEAT_INT_MS: u32 = 0x4214;
const APE_HOST_HEARTBEAT_INT_DISABLE: u32 = 0;
const TG3_APE_HOST_HEARTBEAT_COUNT: u32 = 0x4218;
const TG3_APE_HOST_DRVR_STATE: u32 = 0x421C;
const TG3_APE_HOST_DRVR_STATE_START: u32 = 0x0000_0001;
const TG3_APE_EVENT_STATUS: u32 = 0x4300;
const APE_EVENT_STATUS_DRIVER_EVNT: u32 = 0x0000_0010;
const APE_EVENT_STATUS_STATE_CHNGE: u32 = 0x0000_0500;
const APE_EVENT_STATUS_STATE_START: u32 = 0x0001_0000;
const APE_EVENT_STATUS_EVENT_PENDING: u32 = 0x8000_0000;
const MII_TG3_MISC_SHDW: u32 = 0x1C;
const MII_TG3_MISC_SHDW_WREN: u16 = 0x8000;
const MII_TG3_MISC_SHDW_APD_WKTM_84MS: u16 = 0x0001;
/// Linux `tg3_phy_toggle_apd(true)` only. Disable path must not set this.
#[allow(dead_code)]
const MII_TG3_MISC_SHDW_APD_ENABLE: u16 = 0x0100;
const MII_TG3_MISC_SHDW_APD_SEL: u16 = 0x2800;
const MII_TG3_MISC_SHDW_SCR5_C125OE: u16 = 0x0001;
const MII_TG3_MISC_SHDW_SCR5_DLLAPD: u16 = 0x0002;
const MII_TG3_MISC_SHDW_SCR5_SDTL: u16 = 0x0004;
const MII_TG3_MISC_SHDW_SCR5_DLPTLM: u16 = 0x0008;
const MII_TG3_MISC_SHDW_SCR5_LPED: u16 = 0x0010;
const MII_TG3_MISC_SHDW_SCR5_SEL: u16 = 0x1400;
const NIC_SRAM_FIRMWARE_MBOX_MAGIC1: u32 = 0x4B65_7654;
const NIC_SRAM_TX_BUFFER_DESC: u32 = 0x4000;
/// Firmware-owned on 5717_PLUS / BCM5720. Linux `tg3` writes this to
/// `RCVDBDI_STD_BD+NIC_ADDR` only when `!5717_PLUS`. Do not program 0x245C.
#[allow(dead_code)]
const NIC_SRAM_RX_BUFFER_DESC: u32 = 0x6000;

const TG3_BDINFO_HOST_ADDR: u32 = 0x00;
const TG3_BDINFO_MAXLEN_FLAGS: u32 = 0x08;
const TG3_BDINFO_NIC_ADDR: u32 = 0x0C;
const TG3_BDINFO_SIZE: u32 = 0x10;
const BDINFO_FLAGS_DISABLED: u32 = 0x02;
const BDINFO_FLAGS_MAXLEN_SHIFT: u32 = 16;
const TG3_HW_STATUS_SIZE: usize = 0x50;

/// True when PCI id is the Phase 0 iron pick (BCM5720).
pub fn pci_id_is_bcm5720(vendor: u16, device: u16) -> bool {
    pci_id_is_iron_census(vendor, device)
}

/// Why [`pick_bcm5720_pci`] / [`pick_bcm5720_try_order`] chose a BDF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bcm5720PickReason {
    /// D12: the operator's configured management function.
    OperatorRole,
    /// BAR0 MAC equals the parked SNP lease MAC.
    MacMatch,
    /// Candidate `BMSR_LSTATUS` set at scan (cable on this function).
    PreferLink,
    /// No MAC match / no live link; try function 0 first (Dell NCSI/LOM1).
    PreferFunc0,
    /// Retry (or sole remaining) function 1.
    PreferFunc1,
    /// No MAC match and neither function 0 nor 1; first candidate.
    FirstCand,
}

impl Bcm5720PickReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OperatorRole => "operator role",
            Self::MacMatch => "matched SNP lease",
            Self::PreferLink => "link-up BMSR",
            Self::PreferFunc0 => "fallback=func0 (NCSI/LOM1)",
            Self::PreferFunc1 => "fallback=func1 (retry)",
            Self::FirstCand => "fallback=first (no MAC match)",
        }
    }
}

/// Chosen BCM5720 PCI function (host-testable picker).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bcm5720PciPick {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub reason: Bcm5720PickReason,
}

pub const BCM5720_MAX_CAND: usize = 4;

fn pick_push(
    out: &mut [Bcm5720PciPick; BCM5720_MAX_CAND],
    n: &mut usize,
    bus: u8,
    dev: u8,
    func: u8,
    reason: Bcm5720PickReason,
) {
    if *n >= BCM5720_MAX_CAND {
        return;
    }
    for p in out.iter().take(*n) {
        if p.bus == bus && p.dev == dev && p.func == func {
            return;
        }
    }
    out[*n] = Bcm5720PciPick {
        bus,
        dev,
        func,
        reason,
    };
    *n += 1;
}

/// Bind order for dual-port BCM5720 (host-testable; no MMIO).
///
/// INVARIANTS:
/// - `prefer_func` candidates first (`OperatorRole`), when `Some`
/// - Then any candidate with `link_up` (Dedicated iDRAC + host LOM GPHY)
/// - Then exact MAC match (parked SNP lease)
/// - Then func 0 (LOM1), then func 1, then leftovers
/// - Empty list → n=0
/// - Never panics
pub fn pick_bcm5720_try_order(
    cands: &[(u8, u8, u8, [u8; 6])],
    link_up: &[bool],
    want: [u8; 6],
    prefer_func: Option<u8>,
) -> ([Bcm5720PciPick; BCM5720_MAX_CAND], usize) {
    let mut out = [Bcm5720PciPick {
        bus: 0,
        dev: 0,
        func: 0,
        reason: Bcm5720PickReason::FirstCand,
    }; BCM5720_MAX_CAND];
    let mut n = 0usize;
    if let Some(want_func) = prefer_func {
        for &(bus, dev, func, _) in cands {
            if func == want_func {
                pick_push(
                    &mut out,
                    &mut n,
                    bus,
                    dev,
                    func,
                    Bcm5720PickReason::OperatorRole,
                );
            }
        }
    }
    for (i, &(bus, dev, func, _)) in cands.iter().enumerate() {
        if i < link_up.len() && link_up[i] {
            pick_push(
                &mut out,
                &mut n,
                bus,
                dev,
                func,
                Bcm5720PickReason::PreferLink,
            );
        }
    }
    for &(bus, dev, func, mac) in cands {
        if mac == want {
            pick_push(
                &mut out,
                &mut n,
                bus,
                dev,
                func,
                Bcm5720PickReason::MacMatch,
            );
        }
    }
    for &(bus, dev, func, _) in cands {
        if func == 0 {
            pick_push(
                &mut out,
                &mut n,
                bus,
                dev,
                func,
                Bcm5720PickReason::PreferFunc0,
            );
        }
    }
    for &(bus, dev, func, _) in cands {
        if func == 1 {
            pick_push(
                &mut out,
                &mut n,
                bus,
                dev,
                func,
                Bcm5720PickReason::PreferFunc1,
            );
        }
    }
    for &(bus, dev, func, _) in cands {
        pick_push(
            &mut out,
            &mut n,
            bus,
            dev,
            func,
            Bcm5720PickReason::FirstCand,
        );
    }
    (out, n)
}

/// First bind attempt from [`pick_bcm5720_try_order`] (no live-link hints).
///
/// INVARIANTS:
/// - Exact MAC match wins when no `link_up` hints
/// - Else func 0, then func 1, then the first candidate
/// - Empty list → `None`
/// - Never panics
pub fn pick_bcm5720_pci(cands: &[(u8, u8, u8, [u8; 6])], want: [u8; 6]) -> Option<Bcm5720PciPick> {
    let (ord, n) = pick_bcm5720_try_order(cands, &[], want, None);
    if n == 0 {
        None
    } else {
        Some(ord[0])
    }
}

/// Lease programmed into `MAC_ADDR_*` for this bind attempt.
///
/// Returns `[0; 6]` when `prefer_mac` is another candidate's BAR0 address,
/// and when the operator named this function but its scanned BAR0 MAC is
/// not the lease. A zero lease keeps the peeked station address. A lease
/// that no candidate owns (the legacy SNP-on-APE `:3a`) is kept.
pub fn effective_lease_mac(
    cands: &[(u8, u8, u8, [u8; 6])],
    pick: &Bcm5720PciPick,
    prefer_mac: [u8; 6],
    prefer_func: Option<u8>,
) -> [u8; 6] {
    for c in cands {
        if (c.0, c.1, c.2) != (pick.bus, pick.dev, pick.func) && c.3 == prefer_mac {
            return [0; 6];
        }
    }
    if prefer_func == Some(pick.func) {
        let mut mac_before = [0u8; 6];
        for c in cands {
            if (c.0, c.1, c.2) == (pick.bus, pick.dev, pick.func) {
                mac_before = c.3;
                break;
            }
        }
        if mac_before != prefer_mac {
            return [0; 6];
        }
    }
    prefer_mac
}

/// Station address for smoltcp and `MAC_ADDR_*` after reset.
///
/// INVARIANTS:
/// - `live_gphy` → BAR0 `peeked` (Dedicated iDRAC + host LOM; Ubuntu `eno3` `:38`)
/// - Else non-zero `lease` wins (legacy SNP-on-APE `:3a`)
/// - All-zero `lease` and no live GPHY → `peeked`
/// - Never panics
///
/// Iron 2026-08-19: cable moved to Ubuntu `eno3` = `b0:26:28:5c:5a:38`
/// (`01:00.0`). Do not overlay parked SNP/APE `:3a` on that jack.
/// Iron 2026-08-18: SNP leased `:3a` while BAR0 peeked `:39` — lease won
/// only when the host GPHY had no `LSTATUS`.
pub fn station_mac(peeked: [u8; 6], lease: [u8; 6], live_gphy: bool) -> [u8; 6] {
    if live_gphy {
        peeked
    } else if lease.iter().any(|&b| b != 0) {
        lease
    } else {
        peeked
    }
}

/// IEEE 802.3 `BMSR_LSTATUS` (MII reg 1 bit 2). Latched low — callers read twice.
///
/// INVARIANTS:
/// - Bit 2 set → copper link up
/// - Never panics
pub fn bmsr_link_up(bmsr: u16) -> bool {
    bmsr & BMSR_LSTATUS != 0
}

/// IEEE 802.3 `BMSR_ANEGCOMPLETE` (MII reg 1 bit 5).
///
/// Iron 2026-08-19: `bmsr=7949` was link-down **and** AN incomplete.
pub fn bmsr_an_complete(bmsr: u16) -> bool {
    bmsr & BMSR_ANEGCOMPLETE != 0
}

/// Inherit firmware SNP analog (skip `BMCR_RESET` / AN restart) when `BMSR_LSTATUS`
/// is set. Does **not** skip `CORECLK_RESET` — see [`inherit_skips_chip_reset`].
///
/// Iron 2026-08-19 EFI `26573eb1`: skip-CORECLK left UNDI DMA; `link=up` but
/// no native TCP accept.
///
/// INVARIANTS:
/// - True iff `bmsr_link_up`
/// - Never panics
pub fn inherit_snp_phy(pre_bmsr: u16) -> bool {
    bmsr_link_up(pre_bmsr)
}

/// Skip `tg3_chip_reset` because SNP already has copper. Always **false**:
/// Linux `tg3_open` chip-resets even on a live link so RX/TX RISC leave UNDI.
///
/// INVARIANTS:
/// - Always false on this iron path
/// - Never panics
pub fn inherit_skips_chip_reset() -> bool {
    false
}

/// Iron 2026-08-19 complete COM2 (`1404f055`): `CORECLK_RESET` without
/// `BMCR_RESET` still `cand bmsr=7949` / `link=timeout`. Keep Linux
/// `tg3_chip_reset` (this stays false) and restore PCI config around it.
///
/// INVARIANTS:
/// - Always false on this iron path
/// - Never panics
pub fn skip_coreclk_reset() -> bool {
    false
}

/// Linux `pci_save_state` width used around `tg3_chip_reset` (256 bytes).
///
/// INVARIANTS:
/// - Always 64
/// - Never panics
pub fn pci_cfg_save_dword_count() -> usize {
    64
}

/// AfterBootOk HTTP listen requires copper `LSTATUS`. Iron `1404f055` armed
/// rings and blocked in the listen loop with `link=timeout` — curl hung.
///
/// INVARIANTS:
/// - Always true on this iron path
/// - Never panics
pub fn skip_http_listen_without_lstatus() -> bool {
    true
}

/// Never steal analog from APE/NCSI. iDRAC Shared LOM rides that PHY.
///
/// INVARIANTS:
/// - Always true on this iron path
/// - Never panics
pub fn keep_ape_phy_for_idrac() -> bool {
    true
}

/// E3b operator path: iDRAC Dedicated NIC; host mgmt on a LOM GPHY.
///
/// INVARIANTS:
/// - Always true on this iron path
/// - Never panics
pub fn e3b_path_idrac_dedicated() -> bool {
    true
}

/// Skip `tg3_bmcr_reset` when APE NCSI owns analog. Linux `tg3` does not
/// `BMCR_RESET` an NCSI PHY; iron `42b42c99` showed host GPHY `7949` while
/// SNP `:3a` had copper. Taking it (NO_PHYLOCK=0 + BMCR) is rejected —
/// iDRAC may lose the shared LOM.
///
/// INVARIANTS:
/// - True iff keep-APE-PHY and `ape_ncsi`
/// - Never panics
pub fn skip_bmcr_reset(ape_ncsi: bool) -> bool {
    keep_ape_phy_for_idrac() && ape_ncsi
}

/// Linux `tg3_ape_driver_state_change`: `APE_HOST_BEHAV_NO_PHYLOCK` when
/// `APE_HAS_NCSI`. Keep it so APE/iDRAC retain the PHY lock.
///
/// INVARIANTS:
/// - True iff `keep_ape_phy_for_idrac`
/// - Never panics
pub fn ape_host_nophylock() -> bool {
    keep_ape_phy_for_idrac()
}

/// Linux `APE_FW_FEATURE_NCSI` (`tg3.h` bit 1).
///
/// INVARIANTS:
/// - True iff bit 1 set
/// - Never panics
pub fn ape_ncsi_enabled(fw_features: u32) -> bool {
    fw_features & APE_FW_FEATURE_NCSI != 0
}

/// Iron `cpmu=00004000` is Linux `CPMU_CTRL_LINK_SPEED_MODE`, not idle/APD.
///
/// INVARIANTS:
/// - True iff speed-mode set and idle/aware clear
/// - Never panics
pub fn cpmu_is_link_speed_mode(cpmu: u32) -> bool {
    cpmu & CPMU_CTRL_LINK_SPEED_MODE != 0
        && cpmu & (CPMU_CTRL_LINK_IDLE_MODE | CPMU_CTRL_LINK_AWARE_MODE) == 0
}

/// Linux `tp->phy_ape_lock` for `ENABLE_APE`: func0→PHY0, func1→PHY1, …
///
/// Iron 2026-08-19: `ape=yes` on `01:00.1` → lock PHY1 (`2`).
///
/// INVARIANTS:
/// - Func 0/1/2/3 → 0/2/3/5
/// - Other func → PHY3
/// - Never panics
pub fn ape_phy_lock_num(func: u8) -> u32 {
    match func {
        0 => TG3_APE_LOCK_PHY0,
        1 => TG3_APE_LOCK_PHY1,
        2 => TG3_APE_LOCK_PHY2,
        _ => TG3_APE_LOCK_PHY3,
    }
}

/// Linux `TG3_APE_PER_LOCK_REQ + 4 * locknum` (5717+).
pub fn ape_per_lock_req(locknum: u32) -> u32 {
    TG3_APE_PER_LOCK_REQ + 4 * locknum
}

/// Linux `TG3_APE_PER_LOCK_GRANT + 4 * locknum` (5717+).
pub fn ape_per_lock_grant(locknum: u32) -> u32 {
    TG3_APE_PER_LOCK_GRANT + 4 * locknum
}

/// Request/grant bit for an APE mutex.
///
/// INVARIANTS:
/// - PHY locks (0,2,3,5) → `APE_LOCK_REQ_DRIVER` (`0x1000`)
/// - Else func 0 → `0x1000`, else `1 << pci_fn`
/// - Never panics
pub fn ape_lock_req_bit(locknum: u32, pci_fn: u8) -> u32 {
    match locknum {
        TG3_APE_LOCK_PHY0 | TG3_APE_LOCK_PHY1 | TG3_APE_LOCK_PHY2 | TG3_APE_LOCK_PHY3 => {
            APE_LOCK_REQ_DRIVER
        }
        _ => {
            if pci_fn == 0 {
                APE_LOCK_REQ_DRIVER
            } else {
                1u32 << pci_fn
            }
        }
    }
}

/// Linux `tg3_ape_lock_init` grant bit (PHY locks = DRIVER; GRC/MEM/GPIO = fn bit).
pub fn ape_lock_init_grant_bit(locknum: u32, pci_fn: u8) -> u32 {
    match locknum {
        TG3_APE_LOCK_PHY0 | TG3_APE_LOCK_PHY1 | TG3_APE_LOCK_PHY2 | TG3_APE_LOCK_PHY3 => {
            APE_LOCK_GRANT_DRIVER
        }
        TG3_APE_LOCK_GRC | TG3_APE_LOCK_MEM | TG3_APE_LOCK_GPIO => {
            if pci_fn == 0 {
                APE_LOCK_GRANT_DRIVER
            } else {
                1u32 << pci_fn
            }
        }
        _ => {
            if pci_fn == 0 {
                APE_LOCK_GRANT_DRIVER
            } else {
                1u32 << pci_fn
            }
        }
    }
}

/// Linux `tg3_ape_send_event` guards: `APE_SEG_SIG_MAGIC` + `APE_FW_STATUS_READY`.
///
/// INVARIANTS:
/// - True iff magic `0x41504521` and ready bit `0x100`
/// - Never panics
pub fn ape_fw_ready(seg_sig: u32, fw_status: u32) -> bool {
    seg_sig == APE_SEG_SIG_MAGIC && fw_status & APE_FW_STATUS_READY != 0
}

/// Decode a PCI memory BAR from config dwords (host-testable).
///
/// INVARIANTS:
/// - I/O BAR (bit 0) → 0
/// - 32-bit mem → `lo & !0xF`
/// - 64-bit mem (bits 2:1 = 10b) → `(hi << 32) | (lo & !0xF)`
/// - Never panics
pub fn pci_mem_bar_addr(lo: u32, hi: u32) -> u64 {
    if lo & 1 != 0 {
        return 0;
    }
    let low = u64::from(lo) & !0xF;
    if lo & 0x6 == 0x4 {
        (u64::from(hi) << 32) | low
    } else {
        low
    }
}

/// 5717_PLUS MDIO address: `pci_fn + 1`, plus 7 if `SG_DIG_IS_SERDES`.
/// Linux `tg3_mdio_init`.
///
/// INVARIANTS:
/// - Copper (no serdes bit) → func+1 (R640 func 1 → PHY 2)
/// - Serdes bit → func+8
/// - Never panics
pub fn phy_addr_5717_plus(func: u8, sg_dig_status: u32) -> u32 {
    let mut phy_addr = u32::from(func) + 1; // pci_fn + 1 (func 1 → PHY 2)
    if sg_dig_status & SG_DIG_IS_SERDES != 0 {
        phy_addr += 7;
    }
    phy_addr
}

/// Decode copper partner ability (`MII_LPA` + `MII_STAT1000`).
/// Linux `tg3_adjust_link` uses phydev speed/duplex the same way.
///
/// INVARIANTS:
/// - Preference: 1000/full > 1000/half > 100/full > 100/half > 10/full > 10/half
/// - Never panics
pub fn decode_phy_link(lpa: u16, stat1000: u16) -> (u16, bool) {
    if stat1000 & LPA_1000FULL != 0 {
        return (1000, true);
    }
    if stat1000 & LPA_1000HALF != 0 {
        return (1000, false);
    }
    if lpa & LPA_100FULL != 0 {
        return (100, true);
    }
    if lpa & LPA_100HALF != 0 {
        return (100, false);
    }
    if lpa & LPA_10FULL != 0 {
        return (10, true);
    }
    (10, false)
}

/// Linux little-endian `tp->grc_mode` plus our poll-mode IRQ/csum bits.
///
/// INVARIANTS:
/// - Sets `BSWAP_DATA | WSWAP_DATA | WSWAP_NONFRM_DATA` (Linux LE `tg3`)
/// - Does **not** set `BSWAP_NONFRM_DATA` (BE-only)
/// - Never panics
pub fn grc_mode_le_host() -> u32 {
    GRC_MODE_WSWAP_NONFRM_DATA
        | GRC_MODE_BSWAP_DATA
        | GRC_MODE_WSWAP_DATA
        | GRC_MODE_NOIRQ_ON_SENDS
        | GRC_MODE_NOIRQ_ON_RCV
        | GRC_MODE_HOST_STACKUP
        | GRC_MODE_HOST_SENDBDS
        | GRC_MODE_NO_TX_PHDR_CSUM
        | GRC_MODE_NO_RX_PHDR_CSUM
}

/// True when `mode` has Linux LE frame DMA swap and not BE non-frame BSWAP.
///
/// INVARIANTS:
/// - True iff BSWAP_DATA, WSWAP_DATA, WSWAP_NONFRM_DATA are set and
///   BSWAP_NONFRM_DATA is clear
/// - Never panics
pub fn grc_mode_is_linux_le(mode: u32) -> bool {
    mode & GRC_MODE_BSWAP_DATA != 0
        && mode & GRC_MODE_WSWAP_DATA != 0
        && mode & GRC_MODE_WSWAP_NONFRM_DATA != 0
        && mode & GRC_MODE_BSWAP_NONFRM_DATA == 0
}

/// Ethernet dest/src/ethertype from a frame prefix (no VLAN).
///
/// INVARIANTS:
/// - `None` if `frame.len() < 14`
/// - Ethertype is big-endian at bytes 12..14
/// - Never panics
pub fn eth_header_view(frame: &[u8]) -> Option<([u8; 6], [u8; 6], u16)> {
    if frame.len() < 14 {
        return None;
    }
    let mut dst = [0u8; 6];
    let mut src = [0u8; 6];
    dst.copy_from_slice(&frame[0..6]);
    src.copy_from_slice(&frame[6..12]);
    let etype = u16::from_be_bytes([frame[12], frame[13]]);
    Some((dst, src, etype))
}

/// ARP ethertype (big-endian 0x0806).
pub const ETHERTYPE_ARP: u16 = 0x0806;

/// After the first LAN dump window, keep logging ARP and dest=`station`.
///
/// INVARIANTS:
/// - `true` for ARP (`ETHERTYPE_ARP`) or dest equal to `station`
/// - `false` for short frames
/// - Never panics
pub fn rx_dump_is_interesting(frame: &[u8], station: [u8; 6]) -> bool {
    match eth_header_view(frame) {
        Some((dst, _, etype)) => etype == ETHERTYPE_ARP || dst == station,
        None => false,
    }
}

/// Classify Ethernet dest vs our station MAC.
///
/// INVARIANTS:
/// - Broadcast → `"bcast"`
/// - Equal to `station` → `"us"`
/// - Else `"other"`
/// - Never panics
pub fn eth_dst_kind(dst: [u8; 6], station: [u8; 6]) -> &'static str {
    if dst == [0xff; 6] {
        "bcast"
    } else if dst == station {
        "us"
    } else {
        "other"
    }
}

/// `MAC_MODE` after link: GMII at 1000, MII at 10/100; half-duplex bit.
/// Includes TDE/RDE/FHDE + RX/TX stats (same as `enable_mac`).
///
/// INVARIANTS:
/// - `speed_mbps >= 1000` → GMII (`0x08`), else MII (`0x04`)
/// - Half duplex → `MAC_MODE_HALF_DUPLEX`
/// - Never panics
pub fn mac_mode_from_link(speed_mbps: u16, full_duplex: bool) -> u32 {
    let port = (if speed_mbps >= 1000 {
        MAC_MODE_PORT_MODE_GMII
    } else {
        MAC_MODE_PORT_MODE_MII
    }) & MAC_MODE_PORT_MODE_MASK;
    let hd = if full_duplex { 0 } else { MAC_MODE_HALF_DUPLEX };
    MAC_MODE_RXSTAT_ENABLE
        | MAC_MODE_TXSTAT_ENABLE
        | MAC_MODE_TDE_ENABLE
        | MAC_MODE_RDE_ENABLE
        | MAC_MODE_FHDE_ENABLE
        | port
        | hd
}

/// Parse a mocked 32-byte Tigon3 RX return BD. Host/Miri/fuzz — no MMIO.
/// Hardware length includes FCS (Linux `tg3_rx` subtracts `ETH_FCS_LEN`).
///
/// INVARIANTS:
/// - `None` unless END, no ERROR/ERR bits, and `ETH_FCS_LEN < hw_len <= RX_LEN_MAX_HW`
/// - Returned length is `hw_len - ETH_FCS_LEN` and `0 < n <= FRAME_MAX`
/// - Never panics
pub fn rx_bd_packet_len(idx_len: u32, type_flags: u32, err_vlan: u32) -> Option<usize> {
    let flags = type_flags & 0xFFFF;
    if flags & RXD_FLAG_END == 0 {
        return None;
    }
    if flags & RXD_FLAG_ERROR != 0 {
        return None;
    }
    if err_vlan & RXD_ERR_MASK != 0 {
        return None;
    }
    let hw = (idx_len & 0xFFFF) as usize;
    if hw <= ETH_FCS_LEN || hw > RX_LEN_MAX_HW {
        return None;
    }
    let n = hw - ETH_FCS_LEN;
    if n == 0 || n > FRAME_MAX {
        return None;
    }
    Some(n)
}

/// Wrap a Tigon3 ring index. RING is a power of two.
///
/// INVARIANTS:
/// - Result is in `0..RING`
/// - Never panics
pub fn ring_idx(i: u16) -> u16 {
    i & RING_MASK
}

/// True when the RX return producer is ahead of the software consumer.
/// Both wrap at RING (iron COM2 `rx_prod` stayed 0..31; unmasked consumer
/// ran to 65536 and replayed stale BDs).
///
/// INVARIANTS:
/// - True iff `ring_idx(hw_prod) != ring_idx(sw_cons)`
/// - Never panics
pub fn rx_return_pending(hw_prod: u16, sw_cons: u16) -> bool {
    ring_idx(hw_prod) != ring_idx(sw_cons)
}

/// Parse a mocked 32-byte RX BD (little-endian packed layout).
pub fn parse_mocked_rx_bd_bytes(raw: &[u8; 32]) -> Option<usize> {
    let idx_len = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
    let type_flags = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
    let err_vlan = u32::from_le_bytes([raw[20], raw[21], raw[22], raw[23]]);
    rx_bd_packet_len(idx_len, type_flags, err_vlan)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RxBd {
    addr_hi: u32,
    addr_lo: u32,
    idx_len: u32,
    type_flags: u32,
    ip_tcp_csum: u32,
    err_vlan: u32,
    reserved: u32,
    opaque: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TxBd {
    addr_hi: u32,
    addr_lo: u32,
    len_flags: u32,
    vlan_tag: u32,
}

#[repr(C)]
struct HwStatus {
    status: u32,
    status_tag: u32,
    rx_jumbo_consumer: u16,
    rx_consumer: u16,
    rx_mini_consumer: u16,
    reserved: u16,
    idx: [StatusIdx; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct StatusIdx {
    rx_producer: u16,
    tx_consumer: u16,
}

#[repr(C, align(4096))]
struct DmaArena {
    status: HwStatus,
    rx_std: [RxBd; RING],
    rx_rcb: [RxBd; RING],
    tx: [TxBd; RING],
    rx_buf: [[u8; PKT]; RING],
    tx_buf: [[u8; PKT]; RING],
}

impl DmaArena {
    const fn zeroed() -> Self {
        const RX: RxBd = RxBd {
            addr_hi: 0,
            addr_lo: 0,
            idx_len: 0,
            type_flags: 0,
            ip_tcp_csum: 0,
            err_vlan: 0,
            reserved: 0,
            opaque: 0,
        };
        const TX: TxBd = TxBd {
            addr_hi: 0,
            addr_lo: 0,
            len_flags: 0,
            vlan_tag: 0,
        };
        const IDX: StatusIdx = StatusIdx {
            rx_producer: 0,
            tx_consumer: 0,
        };
        Self {
            status: HwStatus {
                status: 0,
                status_tag: 0,
                rx_jumbo_consumer: 0,
                rx_consumer: 0,
                rx_mini_consumer: 0,
                reserved: 0,
                idx: [IDX; 16],
            },
            rx_std: [RX; RING],
            rx_rcb: [RX; RING],
            tx: [TX; RING],
            rx_buf: [[0; PKT]; RING],
            tx_buf: [[0; PKT]; RING],
        }
    }
}

struct NicState {
    mmio: u64,
    mac: [u8; 6],
    func: u8,
    #[cfg(feature = "uefi-bin")]
    ape: ApeCtx,
    rx_rcb_ptr: u16,
    rx_std_prod: u16,
    tx_prod: u16,
    tx_cons: u16,
}

/// Where the SPA port sits on PCI (`pack_pci`), 0 until a NIC is chosen.
/// ADR-021 D4 discovery looks for the other function of this device.
static SPA_PCI: AtomicU32 = AtomicU32::new(0);
/// Station MAC of the bound SPA port, packed by [`pack_mac`]. 0 until init.
/// Read without `NicLock` so a guest Start can name the shared port.
static SPA_MAC_CACHED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static mut DMA: DmaArena = DmaArena::zeroed();

/// `1 << 24 | bus << 16 | dev << 8 | func`; bit 24 makes `00:00.0` non-zero.
pub fn pack_pci(bus: u8, dev: u8, func: u8) -> u32 {
    1 << 24 | u32::from(bus) << 16 | u32::from(dev) << 8 | u32::from(func)
}

/// Inverse of [`pack_pci`]; `None` for 0 (no SPA NIC yet).
pub fn unpack_pci(v: u32) -> Option<(u8, u8, u8)> {
    if v == 0 {
        return None;
    }
    Some(((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// The SPA port's PCI position, once `init_bcm5720` chose it.
pub fn spa_pci() -> Option<(u8, u8, u8)> {
    unpack_pci(SPA_PCI.load(Ordering::Acquire))
}

/// Station MAC of the bound SPA port. All-zero before `init_bcm5720`.
/// Lock-free: does not take `NicLock`.
pub fn active_spa_mac() -> [u8; 6] {
    unpack_mac(SPA_MAC_CACHED.load(Ordering::Acquire))
}

#[cfg(test)]
pub fn set_active_spa_mac_for_test(mac: [u8; 6]) {
    SPA_MAC_CACHED.store(pack_mac(mac), Ordering::Release);
}
static mut NIC: Option<NicState> = None;
static mut HOST_RX_Q: crate::mgmt::port_demux::FrameQueue<32> =
    crate::mgmt::port_demux::FrameQueue::empty();
static mut GUEST_RX_Q: crate::mgmt::port_demux::FrameQueue<32> =
    crate::mgmt::port_demux::FrameQueue::empty();
/// APE BAR2 + lock id for the one bound mgmt function. Written once in
/// `hw_init`; MDIO leaves read them. Justification: phy_read/write cannot
/// take `&mut NicState` without threading it through every helper.
#[cfg(feature = "uefi-bin")]
static APE_MMIO: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "uefi-bin")]
static APE_LOCKNUM: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "uefi-bin")]
static APE_PCI_FN: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "uefi-bin")]
static APE_EVT_SENT: AtomicBool = AtomicBool::new(false);
/// Last `hw_init` `BMSR_LSTATUS`. AfterBootOk listen reads this so we do
/// not block in smoltcp with a dead PHY (iron `1404f055` COM2).
#[cfg(feature = "uefi-bin")]
static PHY_LINK_UP: AtomicBool = AtomicBool::new(false);
static RX_OK: AtomicU32 = AtomicU32::new(0);
static RX_DROP: AtomicU32 = AtomicU32::new(0);
/// First N RX frames dump dest/etype/len on COM2 (endian / ARP diagnose).
#[cfg(feature = "uefi-bin")]
static RX_DUMP_LEFT: AtomicU32 = AtomicU32::new(8);
/// After the first N, dump ARP / dest=us (Mac SYN / ARP after LAN noise).
#[cfg(feature = "uefi-bin")]
static RX_INTERESTING_LEFT: AtomicU32 = AtomicU32::new(8);
/// First N TX frames (ARP reply / SYN-ACK diagnose). Iron `7f8dc0a9` RX-only.
#[cfg(feature = "uefi-bin")]
static TX_DUMP_LEFT: AtomicU32 = AtomicU32::new(4);

/// Poll-mode RX/TX snapshot for COM2 (AfterBootOk listen).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bcm5720PollDiag {
    pub rx_prod: u16,
    pub rx_cons: u16,
    pub tx_prod: u16,
    pub tx_cons: u16,
    pub rx_ok: u32,
    pub rx_drop: u32,
}

fn misc_host_ctrl() -> u32 {
    MISC_HOST_CTRL_CLEAR_INT
        | MISC_HOST_CTRL_MASK_PCI_INT
        | MISC_HOST_CTRL_WORD_SWAP
        | MISC_HOST_CTRL_INDIR_ACCESS
        | MISC_HOST_CTRL_IRQ_MASK_MODE
}

fn with_nic<R>(f: impl FnOnce(&mut NicState, &mut DmaArena) -> R) -> Option<R> {
    let _nic = crate::devices::nic_lock::Guard::lock();
    // SAFETY: NicLock held; BSP-only mgmt path; DMA/NIC exclusive owner.
    // The guard is dropped before MDIO, smoltcp::poll, slot::wake, GuestLock,
    // or PercLock. KANI-TARGET: lock excludes concurrent with_nic.
    unsafe {
        match (*core::ptr::addr_of_mut!(NIC)).as_mut() {
            Some(n) => Some(f(n, &mut *core::ptr::addr_of_mut!(DMA))),
            None => None,
        }
    }
}

/// True when PCI scan finds `14e4:165f` (any function).
#[cfg(feature = "uefi-bin")]
pub fn bcm5720_present() -> bool {
    any_bcm5720_bar().is_some()
}

#[cfg(not(feature = "uefi-bin"))]
pub fn bcm5720_present() -> bool {
    false
}

/// Last post-EBS bring-up saw copper `BMSR_LSTATUS`.
#[cfg(feature = "uefi-bin")]
pub fn bcm5720_phy_link_up() -> bool {
    PHY_LINK_UP.load(Ordering::Relaxed)
}

#[cfg(not(feature = "uefi-bin"))]
pub fn bcm5720_phy_link_up() -> bool {
    false
}

/// Restart RX/TX first-frame COM2 dumps at coexist listen (Phase B idle).
///
/// Iron `7f8dc0a9`: eight LAN bcast/mDNS frames consumed the dump before
/// Mac `curl` (`curl: (7)`). Re-arm so ARP / dest=us still print.
#[cfg(feature = "uefi-bin")]
pub fn reset_host_nic_frame_dumps() {
    RX_DUMP_LEFT.store(8, Ordering::Relaxed);
    RX_INTERESTING_LEFT.store(8, Ordering::Relaxed);
    TX_DUMP_LEFT.store(4, Ordering::Relaxed);
}

/// Kick HOSTCC and snapshot ring indices + parse counters (COM2 listen).
#[cfg(feature = "uefi-bin")]
pub fn bcm5720_poll_diag() -> Option<Bcm5720PollDiag> {
    with_nic(|n, dma| {
        // SAFETY: lock held; status block is DMA-coherent on x86.
        // KANI-TARGET: not this MMIO path.
        unsafe {
            kick_hostcc(n.mmio);
        }
        let rx_prod =
            unsafe { core::ptr::read_volatile(core::ptr::addr_of!(dma.status.idx[0].rx_producer)) };
        let tx_cons =
            unsafe { core::ptr::read_volatile(core::ptr::addr_of!(dma.status.idx[0].tx_consumer)) };
        Bcm5720PollDiag {
            rx_prod: ring_idx(rx_prod),
            rx_cons: ring_idx(n.rx_rcb_ptr),
            tx_prod: ring_idx(n.tx_prod),
            tx_cons: ring_idx(tx_cons),
            rx_ok: RX_OK.load(Ordering::Relaxed),
            rx_drop: RX_DROP.load(Ordering::Relaxed),
        }
    })
}

#[cfg(not(feature = "uefi-bin"))]
pub fn bcm5720_poll_diag() -> Option<Bcm5720PollDiag> {
    None
}

/// Function 0 MAC frame counters plus ring indices, for [`crate::mgmt::listener_health`].
///
/// Kicks function 0's own HOSTCC so the status block is fresh (the same kick
/// the drop sampler uses). Does not write the PHY, phylock, GRC, or function 1.
pub fn spa_listener_sample() -> Option<crate::mgmt::listener_health::ListenerSample> {
    #[cfg(feature = "uefi-bin")]
    {
        return spa_listener_sample_uefi();
    }
    #[cfg(not(feature = "uefi-bin"))]
    {
        None
    }
}

#[cfg(feature = "uefi-bin")]
fn spa_listener_sample_uefi() -> Option<crate::mgmt::listener_health::ListenerSample> {
    with_nic(|n, dma| {
        // SAFETY: lock held; status block and MAC stat registers are function 0.
        unsafe {
            kick_hostcc(n.mmio);
            let rx_prod =
                core::ptr::read_volatile(core::ptr::addr_of!(dma.status.idx[0].rx_producer));
            let tx_cons =
                core::ptr::read_volatile(core::ptr::addr_of!(dma.status.idx[0].tx_consumer));
            let mac_rx = mmio_read(n.mmio, MAC_RX_STATS_UCAST)
                .wrapping_add(mmio_read(n.mmio, MAC_RX_STATS_MCAST))
                .wrapping_add(mmio_read(n.mmio, MAC_RX_STATS_BCAST));
            let mac_tx = mmio_read(n.mmio, MAC_TX_STATS_UCAST)
                .wrapping_add(mmio_read(n.mmio, MAC_TX_STATS_MCAST))
                .wrapping_add(mmio_read(n.mmio, MAC_TX_STATS_BCAST));
            crate::mgmt::listener_health::ListenerSample {
                mac_rx,
                mac_tx,
                rx_prod: ring_idx(rx_prod),
                rx_cons: ring_idx(n.rx_rcb_ptr),
                tx_prod: ring_idx(n.tx_prod),
                tx_cons: ring_idx(tx_cons),
                rx_ok: RX_OK.load(Ordering::Relaxed),
            }
        }
    })
}

/// Reset + ring init. Identity-mapped BAR (UEFI page tables).
/// Tries each BCM5720 function until copper `LSTATUS` (func 0 / NCSI first).
/// Second call reuses a Device already armed immediately after EBS.
#[cfg(feature = "uefi-bin")]
pub fn init_bcm5720(prefer_mac: [u8; 6]) -> Result<[u8; 6], Bcm5720Error> {
    if let Some(mac) = with_nic(|n, _| n.mac) {
        serial_step("boot: HOST-NIC BCM5720 reuse (armed post-EBS)\n");
        let _ = prefer_mac;
        return Ok(mac);
    }
    const MAX: usize = BCM5720_MAX_CAND;
    let mut cands = [(0u8, 0u8, 0u8, [0u8; 6]); MAX];
    let mut bars = [0u64; MAX];
    let mut bmsr = [0u16; MAX];
    let n = scan_bcm5720(&mut cands, &mut bars, &mut bmsr, "cand");
    if n == 0 {
        return Err(Bcm5720Error::NotFound);
    }
    let mut link = [false; MAX];
    for i in 0..n {
        link[i] = bmsr_link_up(bmsr[i]);
    }
    let prefer_func = Some(crate::mgmt::port_roles::configured().mgmt_func());
    let (order, ntry) = pick_bcm5720_try_order(&cands[..n], &link[..n], prefer_mac, prefer_func);
    if ntry == 0 {
        return Err(Bcm5720Error::NotFound);
    }
    // SAFETY: BAR programmed by firmware; identity-mapped MMIO.
    // DMA arena is .bss in the EFI image (identity-mapped RAM).
    // MDIO in `hw_init` runs before `NicLock` is taken. The early
    // `with_nic` reuse check above has already dropped its guard.
    // KANI-TARGET: mocked RX BD parse only — not this MMIO path.
    let result = unsafe {
        let dma = &mut *core::ptr::addr_of_mut!(DMA);
        let mut last_ok: Option<([u8; 6], u64)> = None;
        let mut last_pick: Option<(u8, u8, u8)> = None;
        let mut last_ape = ApeCtx { base: 0, pci_fn: 0 };
        let mut last_up = false;
        let mut last_err = Bcm5720Error::NotFound;
        let mut prev_bar: Option<u64> = None;
        for k in 0..ntry {
            let pick = order[k];
            let mut bar = 0u64;
            for i in 0..n {
                if cands[i].0 == pick.bus && cands[i].1 == pick.dev && cands[i].2 == pick.func {
                    bar = bars[i];
                    break;
                }
            }
            if bar == 0 {
                last_err = Bcm5720Error::NoBar;
                continue;
            }
            if let Some(prev) = prev_bar {
                halt_mac_dma(prev);
            }
            serial_step("boot: HOST-NIC BCM5720 try pci=");
            write_hex_u8(pick.bus);
            crate::boot::serial::write_byte(b':');
            write_hex_u8(pick.dev);
            crate::boot::serial::write_byte(b'.');
            write_hex_u8(pick.func);
            crate::boot::serial::write_str(" MAC=");
            write_mac({
                let mut m = [0u8; 6];
                for i in 0..n {
                    if cands[i].0 == pick.bus && cands[i].1 == pick.dev && cands[i].2 == pick.func {
                        m = cands[i].3;
                        break;
                    }
                }
                m
            });
            crate::boot::serial::write_byte(b' ');
            serial_step(pick.reason.as_str());
            crate::boot::serial::write_byte(b'\n');
            enable_bus_master(pick.bus, pick.dev, pick.func);
            *dma = DmaArena::zeroed();
            let lease = effective_lease_mac(&cands[..n], &pick, prefer_mac, prefer_func);
            match hw_init(bar, pick.bus, pick.dev, pick.func, dma, lease) {
                Ok((mac, up)) => {
                    last_ok = Some((mac, bar));
                    last_pick = Some((pick.bus, pick.dev, pick.func));
                    last_ape = ape_ctx_spa();
                    last_up = up;
                    if up {
                        break;
                    }
                    prev_bar = Some(bar);
                }
                Err(e) => {
                    last_err = e;
                    prev_bar = Some(bar);
                    if k + 1 < ntry {
                        serial_step("boot: HOST-NIC BCM5720 try next func\n");
                    }
                    continue;
                }
            }
            if k + 1 < ntry {
                serial_step("boot: HOST-NIC BCM5720 try next func\n");
            }
        }
        if let Some((mac, bar)) = last_ok {
            if let Some((b, d, f)) = last_pick {
                SPA_PCI.store(pack_pci(b, d, f), Ordering::Release);
                SPA_MAC_CACHED.store(pack_mac(mac), Ordering::Release);
                let want = crate::mgmt::port_roles::configured().mgmt_func();
                let fell_back = f != want;
                if fell_back {
                    serial_step("boot: WARN — D12 configured mgmt func=");
                    write_hex_u8(want);
                    serial_step(" no link; fallback func=");
                    write_hex_u8(f);
                    serial_step("\n");
                }
                crate::mgmt::port_roles::set_active_from_mgmt_func(f, fell_back);
                if !crate::mgmt::port_roles::is_single_port() {
                    match crate::mgmt::guest_egress::discover_for_role(
                        (b, d, f, mac),
                        Some(crate::mgmt::port_roles::active_guest_func()),
                        &cands[..n],
                    ) {
                        Some(port) => {
                            crate::mgmt::guest_egress::note_discovered(&port);
                            serial_step("boot: M8.9 egress discovered pci=");
                            write_hex_u8(port.bus);
                            crate::boot::serial::write_byte(b':');
                            write_hex_u8(port.dev);
                            crate::boot::serial::write_byte(b'.');
                            write_hex_u8(port.func);
                            crate::boot::serial::write_str(" mac=");
                            write_mac(port.phy_mac);
                            serial_step(" (SPA partner; no constant)\n");
                        }
                        None => {
                            serial_step("boot: M8.9 egress discovered none (SPA pci=");
                            write_hex_u8(b);
                            crate::boot::serial::write_byte(b':');
                            write_hex_u8(d);
                            crate::boot::serial::write_byte(b'.');
                            write_hex_u8(f);
                            serial_step(" has no other function; guest LAN held)\n");
                        }
                    }
                }
                serial_step("boot: D12 port roles active=");
                if crate::mgmt::port_roles::is_single_port() {
                    serial_step("single shared=");
                    write_hex_u8(b);
                    crate::boot::serial::write_byte(b':');
                    write_hex_u8(d);
                    crate::boot::serial::write_byte(b'.');
                    write_hex_u8(f);
                    serial_step("\n");
                } else {
                    let guest = crate::mgmt::port_roles::active_guest_func();
                    serial_step("dual mgmt=");
                    write_hex_u8(b);
                    crate::boot::serial::write_byte(b':');
                    write_hex_u8(d);
                    crate::boot::serial::write_byte(b'.');
                    write_hex_u8(f);
                    serial_step(" guest=");
                    write_hex_u8(b);
                    crate::boot::serial::write_byte(b':');
                    write_hex_u8(d);
                    crate::boot::serial::write_byte(b'.');
                    write_hex_u8(guest);
                    serial_step("\n");
                }
            }
            PHY_LINK_UP.store(last_up, Ordering::Relaxed);
            RX_OK.store(0, Ordering::Relaxed);
            RX_DROP.store(0, Ordering::Relaxed);
            RX_DUMP_LEFT.store(8, Ordering::Relaxed);
            RX_INTERESTING_LEFT.store(8, Ordering::Relaxed);
            TX_DUMP_LEFT.store(4, Ordering::Relaxed);
            {
                let _nic = crate::devices::nic_lock::Guard::lock();
                HOST_RX_Q.clear();
                GUEST_RX_Q.clear();
                if crate::mgmt::port_roles::is_single_port() {
                    EGRESS_NIC = None;
                    EGRESS_READY.store(false, Ordering::Release);
                }
                if last_ape.pci_fn as u32 != APE_PCI_FN.load(Ordering::Relaxed) {
                    APE_MMIO.store(last_ape.base, Ordering::Relaxed);
                    APE_LOCKNUM.store(ape_phy_lock_num(last_ape.pci_fn), Ordering::Relaxed);
                    APE_PCI_FN.store(u32::from(last_ape.pci_fn), Ordering::Relaxed);
                }
                NIC = Some(NicState {
                    mmio: bar,
                    mac,
                    func: last_pick.map(|(_, _, f)| f).unwrap_or(0),
                    ape: last_ape,
                    rx_rcb_ptr: 0,
                    rx_std_prod: (RING as u16).saturating_sub(1),
                    tx_prod: 0,
                    tx_cons: 0,
                });
            }
            Ok(mac)
        } else {
            PHY_LINK_UP.store(false, Ordering::Relaxed);
            Err(last_err)
        }
    };
    result
}

#[cfg(not(feature = "uefi-bin"))]
pub fn init_bcm5720(_prefer_mac: [u8; 6]) -> Result<[u8; 6], Bcm5720Error> {
    Err(Bcm5720Error::NotFound)
}

pub fn receive_frame(out: &mut [u8]) -> Option<usize> {
    if crate::mgmt::port_roles::is_single_port() {
        return receive_frame_shared(out);
    }
    with_nic(|n, dma| {
        // SAFETY: NicLock held; DMA arena is the exclusive BCM5720 ring owner.
        // KANI-TARGET: parse_mocked_rx_bd_bytes / rx_bd_packet_len, not this MMIO path.
        unsafe { rx_one(n, dma, out) }
    })
    .flatten()
}

pub fn transmit_frame(frame: &[u8]) -> bool {
    if crate::mgmt::port_roles::is_single_port() {
        return transmit_frame_shared(frame);
    }
    with_nic(|n, dma| {
        // SAFETY: NicLock held; DMA arena is the exclusive BCM5720 ring owner.
        // KANI-TARGET: parse_mocked_rx_bd_bytes, not this MMIO path.
        unsafe { tx_one(n, dma, frame) }
    })
    .unwrap_or(false)
}

fn receive_frame_shared(out: &mut [u8]) -> Option<usize> {
    let (copied, mask) = {
        let _nic = crate::devices::nic_lock::Guard::lock();
        // SAFETY: NicLock held. Wake runs after this guard drops.
        unsafe {
            let Some(n) = (*core::ptr::addr_of_mut!(NIC)).as_mut() else {
                return None;
            };
            let dma = &mut *core::ptr::addr_of_mut!(DMA);
            let guests = crate::devices::guest_virtio_net::active_guest_macs();
            let mask = pump_shared_rx_locked(n, dma, &guests);
            let copied = pop_rx_q(&mut *core::ptr::addr_of_mut!(HOST_RX_Q), out);
            (copied, mask)
        }
    };
    wake_slots(mask, None);
    copied
}

fn transmit_frame_shared(frame: &[u8]) -> bool {
    let (sent, mask) = {
        let _nic = crate::devices::nic_lock::Guard::lock();
        // SAFETY: NicLock held. Wake runs after this guard drops.
        unsafe {
            let Some(n) = (*core::ptr::addr_of_mut!(NIC)).as_mut() else {
                return false;
            };
            let dma = &mut *core::ptr::addr_of_mut!(DMA);
            let guests = crate::devices::guest_virtio_net::active_guest_macs();
            let (route, mask) = crate::mgmt::port_demux::classify_host_tx(frame, &guests);
            let local = matches!(
                route,
                crate::mgmt::port_demux::TxRoute::LocalOnly
                    | crate::mgmt::port_demux::TxRoute::LocalAndWire
            );
            let wire = matches!(
                route,
                crate::mgmt::port_demux::TxRoute::WireOnly
                    | crate::mgmt::port_demux::TxRoute::LocalAndWire
            );
            if local {
                crate::mgmt::port_demux::note_hairpin();
                let _ = crate::mgmt::port_demux::push_guest(
                    &mut *core::ptr::addr_of_mut!(GUEST_RX_Q),
                    frame,
                );
            }
            let sent = !wire || tx_one(n, dma, frame);
            (sent, mask)
        }
    };
    wake_slots(mask, None);
    sent
}

fn egress_send_shared(frame: &[u8]) -> EgressSend {
    let _nic = crate::devices::nic_lock::Guard::lock();
    // SAFETY: NicLock held. This path does not wake slots.
    let result = unsafe {
        let Some(n) = (*core::ptr::addr_of_mut!(NIC)).as_mut() else {
            return EgressSend::Held;
        };
        let dma = &mut *core::ptr::addr_of_mut!(DMA);
        let route = crate::mgmt::port_demux::classify_guest_tx(frame, n.mac);
        let local = matches!(
            route,
            crate::mgmt::port_demux::TxRoute::LocalOnly
                | crate::mgmt::port_demux::TxRoute::LocalAndWire
        );
        let wire = matches!(
            route,
            crate::mgmt::port_demux::TxRoute::WireOnly
                | crate::mgmt::port_demux::TxRoute::LocalAndWire
        );
        if local {
            crate::mgmt::port_demux::note_hairpin();
            let _ = crate::mgmt::port_demux::push_host(
                &mut *core::ptr::addr_of_mut!(HOST_RX_Q),
                frame,
            );
        }
        if !wire {
            return EgressSend::Sent(frame.len().min(FRAME_MAX));
        }
        if tx_one(n, dma, frame) {
            EgressSend::Sent(frame.len().min(FRAME_MAX))
        } else {
            EgressSend::Held
        }
    };
    result
}

fn egress_recv_shared(out: &mut [u8]) -> Option<usize> {
    let (copied, mask) = {
        let _nic = crate::devices::nic_lock::Guard::lock();
        // SAFETY: NicLock held. Other slots are woken after this guard drops.
        unsafe {
            let Some(n) = (*core::ptr::addr_of_mut!(NIC)).as_mut() else {
                return None;
            };
            let dma = &mut *core::ptr::addr_of_mut!(DMA);
            let guests = crate::devices::guest_virtio_net::active_guest_macs();
            let mask = pump_shared_rx_locked(n, dma, &guests);
            let copied = pop_rx_q(&mut *core::ptr::addr_of_mut!(GUEST_RX_Q), out);
            (copied, mask)
        }
    };
    wake_slots(mask, Some(crate::guest::slot::current()));
    copied
}

/// Drain up to 16 shared-port frames into the host and guest queues.
/// Caller holds `NicLock`. Returns the slots that should be woken.
unsafe fn pump_shared_rx_locked(
    n: &mut NicState,
    dma: &mut DmaArena,
    guests: &[Option<crate::devices::guest_virtio_net::GuestMacs>; crate::guest::slot::MAX_GUESTS],
) -> u8 {
    let host = n.mac;
    let mut wake = 0u8;
    let mut buf = [0u8; crate::mgmt::port_demux::FRAME_MAX];
    for _ in 0..16 {
        let Some(len) = rx_one(n, dma, &mut buf) else {
            break;
        };
        if len < 14 {
            continue;
        }
        let (route, mask) =
            crate::mgmt::port_demux::classify_wire_rx(&buf[..len], host, guests);
        wake |= mask;
        let to_host = matches!(
            route,
            crate::mgmt::port_demux::WireRxRoute::HostOnly
                | crate::mgmt::port_demux::WireRxRoute::Both
        );
        let to_guest = matches!(
            route,
            crate::mgmt::port_demux::WireRxRoute::GuestOnly
                | crate::mgmt::port_demux::WireRxRoute::Both
        );
        if to_host {
            let _ = crate::mgmt::port_demux::push_host(
                &mut *core::ptr::addr_of_mut!(HOST_RX_Q),
                &buf[..len],
            );
        }
        if to_guest {
            let _ = crate::mgmt::port_demux::push_guest(
                &mut *core::ptr::addr_of_mut!(GUEST_RX_Q),
                &buf[..len],
            );
        }
    }
    wake
}

unsafe fn pop_rx_q(q: &mut crate::mgmt::port_demux::FrameQueue<32>, out: &mut [u8]) -> Option<usize> {
    q.pop(out)
}

fn wake_slots(mask: u8, skip: Option<usize>) {
    for s in 0..crate::guest::slot::MAX_GUESTS {
        if mask & (1 << s) == 0 {
            continue;
        }
        if skip == Some(s) {
            continue;
        }
        crate::guest::slot::wake(s);
    }
}

/// Result of handing one guest Ethernet frame to function 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EgressSend {
    Sent(usize),
    /// Rings were not programmed, or the SPA BAR was the only one in hand.
    Held,
}

/// Send `frame` on `01:00.1` without taking the APE phylock and without
/// using the SPA DMA arena. Host builds report [`EgressSend::Held`].
pub fn egress_send(frame: &[u8]) -> EgressSend {
    if frame.len() < 14 {
        return EgressSend::Held;
    }
    if crate::mgmt::port_roles::is_single_port() {
        return egress_send_shared(frame);
    }
    #[cfg(feature = "uefi-bin")]
    if !EGRESS_ARM_DONE.load(Ordering::Acquire) {
        arm_egress_outside_guest_lock();
    }
    let _nic = crate::devices::nic_lock::Guard::lock();
    #[cfg(feature = "uefi-bin")]
    {
        // SAFETY: NicLock is held. The one-time chip reset already ran
        // outside GuestLock. KANI-TARGET: rings_ready bar check (host).
        return unsafe { egress_send_uefi(frame) };
    }
    #[cfg(not(feature = "uefi-bin"))]
    {
        let _ = frame;
        EgressSend::Held
    }
}

/// One Ethernet frame from function 1, without the SPA DMA arena.
/// Host builds return `None`.
pub fn egress_recv(out: &mut [u8]) -> Option<usize> {
    if crate::mgmt::port_roles::is_single_port() {
        return egress_recv_shared(out);
    }
    #[cfg(feature = "uefi-bin")]
    if !EGRESS_READY.load(Ordering::Acquire) {
        return None;
    }
    let _nic = crate::devices::nic_lock::Guard::lock();
    #[cfg(feature = "uefi-bin")]
    {
        // SAFETY: BSP guest-exit path. The egress arena is not the SPA arena.
        // KANI-TARGET: rx_return_pending (host), not this MMIO path.
        return unsafe { egress_recv_uefi(out) };
    }
    #[cfg(not(feature = "uefi-bin"))]
    {
        let _ = out;
        None
    }
}

#[cfg(feature = "uefi-bin")]
static EGRESS_TRIED: AtomicBool = AtomicBool::new(false);
/// The one-time `:39` chip reset has been attempted.
#[cfg(feature = "uefi-bin")]
static EGRESS_ARM_DONE: AtomicBool = AtomicBool::new(false);
/// `EGRESS_NIC` is programmed. `egress_recv` stays out of `NicLock` until then.
#[cfg(feature = "uefi-bin")]
static EGRESS_READY: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "uefi-bin")]
static mut EGRESS_DMA: DmaArena = DmaArena::zeroed();
#[cfg(feature = "uefi-bin")]
static mut EGRESS_NIC: Option<NicState> = None;

/// Drop `GuestLock`, run the one-time `:39` reset with no lock held,
/// then take `GuestLock` again. `poll_rx` takes `NicLock` before
/// `egress_recv`, so the ~198 ms reset must not hold `NicLock` either.
/// `EGRESS_READY` stays false until the reset returns, and a second
/// sender waits on `EGRESS_ARM_DONE` outside `GuestLock`.
#[cfg(feature = "uefi-bin")]
fn arm_egress_outside_guest_lock() {
    let core = crate::arch::host_smp::this_core();
    let held = crate::arch::host_smp::held_slot(core);
    let v = crate::guest::slot::current_vcpu();
    if let Some(s) = held {
        crate::arch::host_smp::release_guest(s);
    }
    if !EGRESS_TRIED.swap(true, Ordering::AcqRel) {
        // SAFETY: sole armer. `EGRESS_READY` stays false until `EGRESS_NIC`
        // is published, and other senders wait on `EGRESS_ARM_DONE`.
        unsafe {
            arm_egress();
            if EGRESS_NIC.is_some() {
                EGRESS_READY.store(true, Ordering::Release);
            }
        }
        EGRESS_ARM_DONE.store(true, Ordering::Release);
    } else {
        while !EGRESS_ARM_DONE.load(Ordering::Acquire) {
            core::hint::spin_loop();
        }
    }
    if let Some(s) = held {
        crate::arch::host_smp::acquire_guest(s);
        crate::guest::slot::set_current(s);
        crate::guest::slot::set_current_vcpu(v);
        // SAFETY: this core's pending INVEPT bit. No guest VMCS is loaded.
        unsafe { crate::arch::host_smp::take_pending_invept(); }
    }
}

#[cfg(feature = "uefi-bin")]
unsafe fn egress_send_uefi(frame: &[u8]) -> EgressSend {
    let Some(n) = EGRESS_NIC.as_mut() else {
        if !EGRESS_HELD_LOGGED.swap(true, Ordering::AcqRel) {
            egress_say("boot: M8.9 egress tx held (phylock stays with iDRAC; SPA port stays)\n");
        }
        return EgressSend::Held;
    };
    let dma = &mut *core::ptr::addr_of_mut!(EGRESS_DMA);
    if tx_one(n, dma, frame) {
        if !EGRESS_SENT_LOGGED.swap(true, Ordering::AcqRel) {
            egress_say("boot: M8.9 guest frame leaves :39 len=");
            egress_dec_u16(frame.len().min(FRAME_MAX) as u16);
            egress_say("\n");
        }
        EgressSend::Sent(frame.len().min(FRAME_MAX))
    } else {
        EgressSend::Held
    }
}

#[cfg(feature = "uefi-bin")]
unsafe fn egress_recv_uefi(out: &mut [u8]) -> Option<usize> {
    let n = EGRESS_NIC.as_mut()?;
    let dma = &mut *core::ptr::addr_of_mut!(EGRESS_DMA);
    rx_one(n, dma, out)
}

#[cfg(feature = "uefi-bin")]
static EGRESS_HELD_LOGGED: AtomicBool = AtomicBool::new(false);

/// MAC statistics registers (Linux `tg3_periodic_fetch_stats` reads these
/// with `tr32` on 5705+; the block is not DMA'd there).
const MAC_TX_STATS_OCTETS: u32 = 0x800;
const MAC_TX_STATS_UCAST: u32 = 0x86C;
const MAC_TX_STATS_MCAST: u32 = 0x870;
const MAC_TX_STATS_BCAST: u32 = 0x874;
const MAC_RX_STATS_OCTETS: u32 = 0x880;
const MAC_RX_STATS_UCAST: u32 = 0x88C;
const MAC_RX_STATS_MCAST: u32 = 0x890;
const MAC_RX_STATS_BCAST: u32 = 0x894;
const MAC_RX_STATS_FCS_ERRORS: u32 = 0x898;
const BMCR_PDOWN: u16 = 0x0800;
const BMCR_ISOLATE: u16 = 0x0400;

/// What the `:39` PHY needs before the guest's frames can reach a wire.
///
/// INVARIANTS:
/// - `Up` when `BMSR_LSTATUS` is set: leave the PHY alone
/// - `ClearThenRestart` when the PHY is powered down or isolated
///   (firmware never used function 1): clear those bits, then restart AN
/// - `Restart` otherwise: a plain AN restart (`BMCR_ANENABLE|BMCR_ANRESTART`)
/// - Never panics
///
/// Iron `d7e2e24f`: guest `TX 15 packets`, `RX 0`, ARP `FAILED`, carrier 1
/// (virtio always says up). Pre-EBS peek had function 1 at `bmsr=7949`
/// (no link, AN not complete) while function 0 read `796d`. `arm_egress`
/// never touched the PHY, so a down `:39` stayed down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EgressPhyPlan {
    Up,
    ClearThenRestart,
    Restart,
}

pub fn egress_phy_plan(bmsr: u16, bmcr: u16) -> EgressPhyPlan {
    if bmsr_link_up(bmsr) {
        EgressPhyPlan::Up
    } else if bmcr & (BMCR_PDOWN | BMCR_ISOLATE) != 0 {
        EgressPhyPlan::ClearThenRestart
    } else {
        EgressPhyPlan::Restart
    }
}

/// Function-1 wire view for the M8.9 post-TX trace and the Stop line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EgressWire {
    pub armed: bool,
    pub link_up: bool,
    pub bmsr: u16,
    pub bmcr: u16,
    pub lpa: u16,
    pub mac_status: u32,
    pub mac_mode: u32,
    pub tx_octets: u32,
    pub tx_frames: u32,
    pub rx_octets: u32,
    pub rx_frames: u32,
    pub rx_fcs: u32,
    pub tx_prod: u16,
    pub tx_cons: u16,
    pub rx_rcb: u16,
}

/// Read the `:39` PHY, MAC status and MAC statistics. Host builds return
/// the default. One snapshot costs four MDIO reads; callers are the trace
/// lines and Stop, not the per-exit path.
pub fn egress_wire() -> EgressWire {
    #[cfg(feature = "uefi-bin")]
    {
        // SAFETY: BSP trace path; function-1 BAR0 is identity-mapped MMIO
        // and reads here are status/statistics only.
        // KANI-TARGET: egress_phy_plan / host_link::poll_due (host).
        return unsafe { egress_wire_uefi() };
    }
    #[cfg(not(feature = "uefi-bin"))]
    {
        EgressWire::default()
    }
}

#[cfg(feature = "uefi-bin")]
static EGRESS_LINK_UP: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "uefi-bin")]
static EGRESS_LINK_LAST_POLL: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "uefi-bin")]
unsafe fn egress_phy_addr(mmio: u64, func: u8) -> u32 {
    phy_addr_5717_plus(func, mmio_read(mmio, SG_DIG_STATUS))
}

#[cfg(feature = "uefi-bin")]
unsafe fn egress_wire_uefi() -> EgressWire {
    if !EGRESS_READY.load(Ordering::Acquire) {
        return EgressWire::default();
    }
    let egress_snap = {
        let _nic = crate::devices::nic_lock::Guard::lock();
        EGRESS_NIC.as_ref().map(|n| {
            (
                n.mmio,
                n.func,
                n.ape,
                n.tx_prod,
                n.tx_cons,
                n.rx_rcb_ptr,
            )
        })
    };
    let Some((mmio, func, ape, tx_prod, tx_cons, rx_rcb)) = egress_snap else {
        return EgressWire::default();
    };
    let phy = egress_phy_addr(mmio, func);
    let _ = phy_read_at(mmio, ape, func, phy, MII_BMSR);
    let bmsr = phy_read_at(mmio, ape, func, phy, MII_BMSR).unwrap_or(0);
    EgressWire {
        armed: true,
        link_up: EGRESS_LINK_UP.load(Ordering::Acquire),
        bmsr,
        bmcr: phy_read_at(mmio, ape, func, phy, MII_BMCR).unwrap_or(0),
        lpa: phy_read_at(mmio, ape, func, phy, MII_LPA).unwrap_or(0),
        mac_status: mmio_read(mmio, MAC_STATUS),
        mac_mode: mmio_read(mmio, MAC_MODE),
        tx_octets: mmio_read(mmio, MAC_TX_STATS_OCTETS),
        tx_frames: mmio_read(mmio, MAC_TX_STATS_UCAST)
            .wrapping_add(mmio_read(mmio, MAC_TX_STATS_MCAST))
            .wrapping_add(mmio_read(mmio, MAC_TX_STATS_BCAST)),
        rx_octets: mmio_read(mmio, MAC_RX_STATS_OCTETS),
        rx_frames: mmio_read(mmio, MAC_RX_STATS_UCAST)
            .wrapping_add(mmio_read(mmio, MAC_RX_STATS_MCAST))
            .wrapping_add(mmio_read(mmio, MAC_RX_STATS_BCAST)),
        rx_fcs: mmio_read(mmio, MAC_RX_STATS_FCS_ERRORS),
        tx_prod,
        tx_cons,
        rx_rcb,
    }
}

/// `arm_egress`: look at the `:39` PHY once and, if the link is down,
/// clear power-down / isolate and restart auto-negotiation. No wait here
/// (this runs inside a VM exit); [`egress_link_tick`] finishes the job.
#[cfg(feature = "uefi-bin")]
unsafe fn egress_phy_kick(mmio: u64, func: u8, ape: ApeCtx) {
    mmio_write(
        mmio,
        MAC_MI_MODE,
        MAC_MI_MODE_BASE | MAC_MI_MODE_500KHZ_CONST,
    );
    tsc_spin_ms(1);
    let phy = egress_phy_addr(mmio, func);
    let _ = phy_read_at(mmio, ape, func, phy, MII_BMSR);
    let bmsr = phy_read_at(mmio, ape, func, phy, MII_BMSR).unwrap_or(0);
    egress_say("boot: M8.9 egress phy bmsr=");
    egress_hex_u16(bmsr);
    if ape_ncsi_at(ape) {
        egress_say(" keep-ape-phy=yes");
        if bmsr_link_up(bmsr) {
            EGRESS_LINK_UP.store(true, Ordering::Release);
            egress_say(" link=up\n");
            egress_adjust_mac(mmio, phy, ape, func);
        } else {
            egress_say(" link=down\n");
        }
        EGRESS_LINK_LAST_POLL.store(crate::arch::cpu::rdtsc(), Ordering::Release);
        return;
    }
    let bmcr = phy_read_at(mmio, ape, func, phy, MII_BMCR).unwrap_or(0);
    let plan = egress_phy_plan(bmsr, bmcr);
    egress_say(" bmcr=");
    egress_hex_u16(bmcr);
    match plan {
        EgressPhyPlan::Up => {
            EGRESS_LINK_UP.store(true, Ordering::Release);
            egress_say(" link=up\n");
            egress_adjust_mac(mmio, phy, ape, func);
        }
        EgressPhyPlan::ClearThenRestart => {
            let _ = phy_write_at(mmio, ape, func, phy, MII_BMCR, BMCR_ANENABLE);
            tsc_spin_ms(1);
            let _ = phy_write_at(
                mmio,
                ape,
                func,
                phy,
                MII_BMCR,
                BMCR_ANENABLE | BMCR_ANRESTART,
            );
            egress_say(" link=down pdown/isolate cleared, AN restarted\n");
        }
        EgressPhyPlan::Restart => {
            let _ = phy_write_at(
                mmio,
                ape,
                func,
                phy,
                MII_BMCR,
                BMCR_ANENABLE | BMCR_ANRESTART,
            );
            egress_say(" link=down AN restarted\n");
        }
    }
    EGRESS_LINK_LAST_POLL.store(crate::arch::cpu::rdtsc(), Ordering::Release);
}

/// `MAC_MODE` port mode from the negotiated link (GMII at 1000, MII below).
#[cfg(feature = "uefi-bin")]
unsafe fn egress_adjust_mac(mmio: u64, phy: u32, ape: ApeCtx, func: u8) {
    let (speed, full) = match (
        phy_read_at(mmio, ape, func, phy, MII_LPA),
        phy_read_at(mmio, ape, func, phy, MII_STAT1000),
    ) {
        (Some(lpa), Some(stat1000)) => decode_phy_link(lpa, stat1000),
        _ => (1000, true),
    };
    mmio_write(mmio, MAC_MODE, mac_mode_from_link(speed, full));
    tsc_spin_us(40);
    mmio_write(mmio, MAC_RX_MODE, RX_MODE_ENABLE | RX_MODE_PROMISC);
    egress_say("boot: M8.9 egress :39 link=up speed=");
    egress_dec_u16(speed);
    egress_say(if full {
        " duplex=full\n"
    } else {
        " duplex=half\n"
    });
}

/// COM2 for the guest egress path. The arm runs inside a Linux VM exit,
/// where [`crate::boot::serial::write_str`] is hushed (iron `99f003c1`:
/// no `egress arm` / `rings armed` line ever reached COM2); the nowait
/// path goes through the guest UART ring like the post-TX trace.
#[cfg(feature = "uefi-bin")]
fn egress_say(s: &str) {
    crate::boot::serial::write_str_nowait(s);
}

#[cfg(feature = "uefi-bin")]
fn egress_hex_u8(b: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    crate::boot::serial::write_byte_nowait(HEX[(b >> 4) as usize]);
    crate::boot::serial::write_byte_nowait(HEX[(b & 0xf) as usize]);
}

#[cfg(feature = "uefi-bin")]
fn egress_mac(mac: [u8; 6]) {
    for (i, b) in mac.iter().enumerate() {
        if i > 0 {
            egress_say(":");
        }
        egress_hex_u8(*b);
    }
}

#[cfg(feature = "uefi-bin")]
fn egress_hex_u16(n: u16) {
    egress_hex_u8((n >> 8) as u8);
    egress_hex_u8(n as u8);
}

#[cfg(feature = "uefi-bin")]
fn egress_dec_u16(n: u16) {
    let mut buf = [0u8; 5];
    let mut i = buf.len();
    let mut v = n;
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    for &b in &buf[i..] {
        crate::boot::serial::write_byte_nowait(b);
    }
}

/// Per-exit hook (rate limited): follow the `:39` link both ways. When it
/// comes up (after the AN restart, or a cable back in) set the MAC port
/// mode for the negotiated speed; when it goes dark, say so. The sample
/// lands in [`crate::mgmt::host_link`] (D5 page row, D6 guest carrier).
///
/// Iron `d7e2e24f`–`02e0acba` polled only while down; a cable pulled
/// after the link was up was never seen (ADR-021 D5: iDRAC showed port 4
/// Down, the page showed nothing).
#[cfg(feature = "uefi-bin")]
unsafe fn egress_link_tick(mmio: u64, func: u8, mac: [u8; 6], ape: ApeCtx) {
    let now = crate::arch::cpu::rdtsc();
    if !crate::mgmt::host_link::poll_due(EGRESS_LINK_LAST_POLL.load(Ordering::Acquire), now) {
        return;
    }
    EGRESS_LINK_LAST_POLL.store(now, Ordering::Release);
    let phy = egress_phy_addr(mmio, func);
    let Some(s) = sample_phy(mmio, phy, true, ape, func) else {
        return;
    };
    let was_up = EGRESS_LINK_UP.swap(s.up, Ordering::AcqRel);
    if s.up && !was_up {
        egress_adjust_mac(mmio, phy, ape, func);
    }
    report_link(crate::mgmt::host_link::observe(func, mac, s));
}

/// One PHY read for the link table: `BMSR` twice (the first read clears
/// the latched link-down bit), then `LPA` + `1000BASE-T status` for the
/// speed when up. `None` when MDIO timed out (the port is not ours yet).
#[cfg(feature = "uefi-bin")]
unsafe fn sample_phy(
    mmio: u64,
    phy: u32,
    driven: bool,
    ape: ApeCtx,
    func: u8,
) -> Option<crate::mgmt::host_link::LinkSample> {
    let _ = phy_read_at(mmio, ape, func, phy, MII_BMSR)?;
    let bmsr = phy_read_at(mmio, ape, func, phy, MII_BMSR)?;
    let up = bmsr_link_up(bmsr);
    let (mbps, full_duplex) = if up {
        match (
            phy_read_at(mmio, ape, func, phy, MII_LPA),
            phy_read_at(mmio, ape, func, phy, MII_STAT1000),
        ) {
            (Some(lpa), Some(stat1000)) => decode_phy_link(lpa, stat1000),
            _ => (0, false),
        }
    } else {
        (0, false)
    };
    Some(crate::mgmt::host_link::LinkSample {
        up,
        mbps,
        full_duplex,
        bmsr,
        driven,
    })
}

/// A link flip: one audit record and one COM2 line. Runs in the exit path
/// too, so the line takes the nowait route.
#[cfg(feature = "uefi-bin")]
fn report_link(change: Option<crate::mgmt::host_link::LinkChange>) {
    let Some(c) = change else {
        return;
    };
    crate::audit_log!(crate::audit::AuditEvent::HostLinkChanged {
        func: c.func,
        up: u8::from(c.up),
        mbps: c.mbps,
    });
    if c.func == crate::mgmt::port_roles::active_guest_func() {
        // ADR-021 D6: the guest's virtio-net carrier follows this port.
        crate::devices::guest_virtio_net::note_carrier_change();
    }
    egress_say("boot: D5 link lom=");
    egress_dec_u16(u16::from(
        crate::mgmt::host_link::LOM_OF_FUNC0.saturating_add(c.func),
    ));
    egress_say(" func=");
    egress_dec_u16(u16::from(c.func));
    if c.up {
        egress_say(" up mbps=");
        egress_dec_u16(c.mbps);
        egress_say("\n");
    } else {
        egress_say(" down\n");
    }
}

#[cfg(feature = "uefi-bin")]
static LINK_LAST_POLL: AtomicU64 = AtomicU64::new(0);
/// Function-1 BAR for the pre-arm peek: 0 = not scanned, `u64::MAX` = none.
#[cfg(feature = "uefi-bin")]
static LINK_PEEK_BAR1: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "uefi-bin")]
static LINK_PEEK_MAC1: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "uefi-bin")]
static LINK_PEEK_FUNC: AtomicU8 = AtomicU8::new(0);
#[cfg(feature = "uefi-bin")]
static LINK_PEEK_APE: AtomicU64 = AtomicU64::new(0);
/// Polls to skip after a pre-arm MDIO timeout on the firmware-held port.
#[cfg(feature = "uefi-bin")]
static LINK_PEEK_BACKOFF: AtomicU32 = AtomicU32::new(0);

/// D5 sampler for the standing SPA tick: function 0 (the SPA port) from
/// the armed NIC, and function 1 before the egress arm from a read-only
/// peek of its PHY (`driven=false`). After the arm, [`egress_link_tick`]
/// owns function 1. Rate limited to [`crate::mgmt::host_link::LINK_POLL_TSC`].
/// Host builds are a no-op.
pub fn host_link_tick() {
    #[cfg(feature = "uefi-bin")]
    {
        // SAFETY: BSP-only (standing-SPA tick or Linux exit path); BAR0s are
        // identity-mapped MMIO and every access here is an MDIO read.
        // KANI-TARGET: host_link::observe / carrier_rule (host).
        unsafe { host_link_tick_uefi() }
    }
}

#[cfg(feature = "uefi-bin")]
unsafe fn host_link_tick_uefi() {
    let now = crate::arch::cpu::rdtsc();
    if !crate::mgmt::host_link::poll_due(LINK_LAST_POLL.load(Ordering::Acquire), now) {
        return;
    }
    LINK_LAST_POLL.store(now, Ordering::Release);
    let spa = with_nic(|n, _| (n.mmio, n.func, n.mac, n.ape));
    if let Some((mmio, func, mac, ape)) = spa {
        let phy = phy_addr_5717_plus(func, mmio_read(mmio, SG_DIG_STATUS));
        if let Some(s) = sample_phy(mmio, phy, true, ape, func) {
            PHY_LINK_UP.store(s.up, Ordering::Relaxed);
            report_link(crate::mgmt::host_link::observe(func, mac, s));
        }
    }
    let egress_snap = if EGRESS_READY.load(Ordering::Acquire) {
        let _nic = crate::devices::nic_lock::Guard::lock();
        EGRESS_NIC
            .as_ref()
            .map(|n| (n.mmio, n.func, n.mac, n.ape))
    } else {
        None
    };
    if let Some((mmio, func, mac, ape)) = egress_snap {
        egress_link_tick(mmio, func, mac, ape);
        return;
    }
    if crate::mgmt::port_roles::is_single_port() {
        return;
    }
    if EGRESS_TRIED.load(Ordering::Acquire) {
        return;
    }
    if LINK_PEEK_BACKOFF.load(Ordering::Relaxed) > 0 {
        LINK_PEEK_BACKOFF.fetch_sub(1, Ordering::Relaxed);
        return;
    }
    let spa_func = spa.map(|(_, func, _, _)| func).unwrap_or(0);
    let mut bar = LINK_PEEK_BAR1.load(Ordering::Acquire);
    if bar == 0 {
        let found = find_peer_function(spa_func);
        bar = found.as_ref().map(|p| p.0).unwrap_or(u64::MAX);
        LINK_PEEK_BAR1.store(bar, Ordering::Release);
        LINK_PEEK_MAC1.store(
            found.as_ref().map(|p| pack_mac(p.1)).unwrap_or(0),
            Ordering::Release,
        );
        LINK_PEEK_FUNC.store(found.as_ref().map(|p| p.2).unwrap_or(0), Ordering::Release);
        LINK_PEEK_APE.store(found.as_ref().map(|p| p.3.base).unwrap_or(0), Ordering::Release);
    }
    if bar == u64::MAX {
        return;
    }
    let func = LINK_PEEK_FUNC.load(Ordering::Acquire);
    let ape = ApeCtx {
        base: LINK_PEEK_APE.load(Ordering::Acquire),
        pci_fn: func,
    };
    let phy = phy_addr_5717_plus(func, mmio_read(bar, SG_DIG_STATUS));
    match sample_phy(bar, phy, false, ape, func) {
        Some(s) => report_link(crate::mgmt::host_link::observe(
            func,
            unpack_mac(LINK_PEEK_MAC1.load(Ordering::Acquire)),
            s,
        )),
        // Firmware holds the MI interface: five MDIO timeouts cost 25 ms.
        // Come back in ten seconds, not on the next tick.
        None => LINK_PEEK_BACKOFF.store(20, Ordering::Relaxed),
    }
}

/// The other BCM5720 function on this chassis: BAR0, station MAC, function,
/// and that function's own APE window. Memory decode is enabled; nothing
/// else is written. [`arm_egress`] still owns the reset and the rings.
#[cfg(feature = "uefi-bin")]
unsafe fn find_peer_function(spa_func: u8) -> Option<(u64, [u8; 6], u8, ApeCtx)> {
    let want = spa_func ^ 1;
    for bus in 0u8..=15 {
        for dev in 0u8..32 {
            for func in 0u8..2 {
                let id = pci_read32(bus, dev, func, 0);
                if id == 0xFFFF_FFFF {
                    if func == 0 {
                        break;
                    }
                    continue;
                }
                if func != want || !pci_id_is_bcm5720(id as u16, (id >> 16) as u16) {
                    continue;
                }
                let bar = (pci_read32(bus, dev, func, 0x10) as u64) & !0xF;
                if bar == 0 {
                    continue;
                }
                enable_mem(bus, dev, func);
                let ape = ape_ctx_for(bus, dev, func).unwrap_or(ApeCtx {
                    base: 0,
                    pci_fn: func,
                });
                return Some((bar, peek_mac(bar, bus, dev, func), func, ape));
            }
        }
    }
    None
}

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
#[cfg(feature = "uefi-bin")]
static EGRESS_SENT_LOGGED: AtomicBool = AtomicBool::new(false);

/// Bring function 1 up as a driver-owned port and arm its rings.
///
/// Iron `99f003c1` (first boot with `:39` cabled, `lpa=45e1`): the rings
/// were programmed on whatever the UEFI UNDI driver left at
/// ExitBootServices — no chip reset, no `GRC_MODE`, no memory arbiter, no
/// buffer manager, no driver START to bootcode or APE. The send ring sat at
/// `txp=8/0` with `wtx=0/0`, nothing reached the return ring (`rcb=0`), and
/// two seconds after the first guest frame the firmware re-took the port
/// (`MAC_MODE` `e04804` → `19e04804`, stats cleared, PHY bounced). This is
/// now the function-0 sequence (Linux `tg3_reset_hw`) on function 1: APE
/// driver START through function 1's BAR2, halt, `CORECLK_RESET` under the
/// GRC lock with the bootcode magic, core blocks, then rings, MAC, DMA and
/// host coalescing. The PHY lock still stays with iDRAC.
#[cfg(feature = "uefi-bin")]
unsafe fn arm_egress() {
    egress_say("boot: M8.9 egress arm (no phylock, SPA DMA stays)\n");
    let spa_bar = with_nic(|n, _| n.mmio).unwrap_or(0);
    // ADR-021 D4: the port is what the SPA NIC init discovered — the other
    // function of the SPA's own BCM5720. Its BAR is read now; the station
    // MAC is peeked again and must still be the one recorded.
    let Some(port) = crate::mgmt::guest_egress::discovered() else {
        egress_say("boot: M8.9 egress arm held (no discovered partner port)\n");
        return;
    };
    let (bus, dev, func) = (port.bus, port.dev, port.func);
    let id = pci_read32(bus, dev, func, 0);
    if id == 0xFFFF_FFFF || !pci_id_is_bcm5720(id as u16, (id >> 16) as u16) {
        egress_say("boot: M8.9 egress arm held (discovered port is not a BCM5720 now)\n");
        return;
    }
    let bar = (pci_read32(bus, dev, func, 0x10) as u64) & !0xF;
    if bar == 0 {
        egress_say("boot: M8.9 egress arm held (discovered port has no BAR)\n");
        return;
    }
    enable_mem(bus, dev, func);
    let mac = peek_mac(bar, bus, dev, func);
    egress_say("boot: M8.9 egress discovered pci=");
    egress_hex_u8(bus);
    egress_say(":");
    egress_hex_u8(dev);
    egress_say(".");
    egress_hex_u8(func);
    egress_say(" mac=");
    egress_mac(mac);
    egress_say(" (SPA partner; arm)\n");
    if mac != port.phy_mac {
        egress_say("boot: M8.9 egress arm held (station MAC moved since discovery)\n");
        return;
    }
    let spa_func = spa_pci().map_or(0, |(_, _, f)| f);
    if !matches!(
        crate::mgmt::guest_egress::rings_ready(&port, bar, spa_func, spa_bar),
        crate::mgmt::guest_egress::RingArm::Ready { .. }
    ) {
        egress_say("boot: M8.9 egress arm held (shared BAR or missing SPA BAR)\n");
        return;
    }
    // Driver START on function 1's own APE window first (Linux probe
    // order), so the firmware stops managing this port before the reset.
    let ape = ape_ctx_for(bus, dev, func).unwrap_or(ApeCtx {
        base: 0,
        pci_fn: func,
    });
    let ape_evt = if ape.base != 0 {
        ape_lock_init_at(ape);
        ape_host_driver_start_at(ape)
    } else {
        false
    };
    egress_say("boot: M8.9 egress :39 ape=");
    egress_say(if ape.base != 0 { "yes" } else { "no" });
    egress_say(" ape-evt=");
    egress_say(if ape_evt { "sent" } else { "skip" });
    egress_say(" (driver START on function 1; phylock stays with iDRAC)\n");
    pci_write32(
        bus,
        dev,
        func,
        TG3PCI_MISC_HOST_CTRL as u8,
        misc_host_ctrl(),
    );
    mmio_write(bar, TG3PCI_MISC_HOST_CTRL, misc_host_ctrl());
    halt_mac_dma(bar);
    if chip_reset_at(bar, bus, dev, func, ape, egress_say).is_err() {
        egress_say("boot: M8.9 egress arm held (function 1 did not return from reset)\n");
        return;
    }
    egress_say(if wait_fw_magic(bus, dev, func) {
        "boot: M8.9 egress :39 fw-magic=yes\n"
    } else {
        "boot: M8.9 egress :39 fw-magic=timeout (continuing)\n"
    });
    egress_say(if enable_core_blocks(bar) {
        "boot: M8.9 egress :39 grc=bswap+wswap memarb=1 bufmgr=1\n"
    } else {
        "boot: WARN — M8.9 egress :39 bufmgr timeout (continuing)\n"
    });
    enable_bus_master(bus, dev, func);
    let dma = &mut *core::ptr::addr_of_mut!(EGRESS_DMA);
    init_rings(dma);
    program_rings(bar, bus, dev, func, dma);
    if enable_mac(bar, port.phy_mac).is_err() {
        egress_say("boot: M8.9 egress arm held (MAC)\n");
        return;
    }
    enable_dma_engines(bar);
    enable_hostcc(bar);
    enable_completion_blocks(bar);
    // SPA posts RING-1 buffers before the first receive. Leaving the
    // producer at 0 means a SYN-ACK on :39 is never DMA'd.
    mailbox_write(
        bar,
        MAILBOX_RCV_STD_PROD_IDX,
        (RING as u32).saturating_sub(1),
    );
    mailbox_write(bar, MAILBOX_RCVRET_CON_IDX_0, 0);
    mailbox_write(bar, MAILBOX_SNDHOST_PROD_IDX_0, 0);
    kick_hostcc(bar);
    // Iron d7e2e24f: 15 guest frames out, nothing back, ARP FAILED. The
    // function-1 PHY was never looked at; firmware left it without link.
    egress_phy_kick(bar, func, ape);
    EGRESS_NIC = Some(NicState {
        mmio: bar,
        mac: port.phy_mac,
        func,
        ape,
        rx_rcb_ptr: 0,
        rx_std_prod: (RING as u16).saturating_sub(1),
        tx_prod: 0,
        tx_cons: 0,
    });
    if let Some(nic) = crate::mgmt::guest_nic_start::armed_start() {
        let disc = crate::mgmt::guest_dhcp::discover_frame(&nic.mac, 1);
        if let Some(n) = EGRESS_NIC.as_mut() {
            if tx_one(n, dma, &disc.bytes[..disc.len]) {
                egress_say("boot: M8.9 dhcp discover leaves :39\n");
            }
        }
    }
    egress_say("boot: M8.9 egress rings armed pci=");
    egress_hex_u8(bus);
    crate::boot::serial::write_byte_nowait(b':');
    egress_hex_u8(dev);
    crate::boot::serial::write_byte_nowait(b'.');
    egress_hex_u8(func);
    egress_say(" phylock=no\n");
}

pub fn mac_address() -> Option<[u8; 6]> {
    with_nic(|n, _| n.mac)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bcm5720Error {
    NotFound,
    NoBar,
    ResetTimeout,
    MacInvalid,
    Busy,
}

#[cfg(feature = "uefi-bin")]
fn any_bcm5720_bar() -> Option<(u8, u8, u8, u64)> {
    for bus in 0u8..=15 {
        for dev in 0u8..32 {
            for func in 0u8..8 {
                let id = pci_read32(bus, dev, func, 0);
                if id == 0xFFFF_FFFF {
                    if func == 0 {
                        break;
                    }
                    continue;
                }
                let vendor = id as u16;
                let device = (id >> 16) as u16;
                if pci_id_is_bcm5720(vendor, device) {
                    let bar = (pci_read32(bus, dev, func, 0x10) as u64) & !0xF;
                    if bar != 0 {
                        return Some((bus, dev, func, bar));
                    }
                }
                if func == 0 {
                    let ht = (pci_read32(bus, dev, func, 0x0C) >> 16) as u8;
                    if ht & 0x80 == 0 {
                        break;
                    }
                }
            }
        }
    }
    None
}

/// Peek both BCM5720 funcs' `BMSR` while firmware SNP still has copper.
/// MDIO read only — no APE START, no halt, no `CORECLK_RESET`.
#[cfg(feature = "uefi-bin")]
pub fn peek_bcm5720_bmsr_pre_ebs() {
    serial_step("boot: HOST-NIC BCM5720 pre-EBS BMSR peek (SNP live; MDIO read only)\n");
    if e3b_path_idrac_dedicated() {
        serial_step(
            "boot: HINT — E3b: Dedicated iDRAC NIC; host mgmt on LOM jack (not iDRAC dedicated)\n",
        );
    }
    let mut cands = [(0u8, 0u8, 0u8, [0u8; 6]); BCM5720_MAX_CAND];
    let mut bars = [0u64; BCM5720_MAX_CAND];
    let mut bmsr = [0u16; BCM5720_MAX_CAND];
    let _ = scan_bcm5720(&mut cands, &mut bars, &mut bmsr, "pre-EBS cand");
}

#[cfg(not(feature = "uefi-bin"))]
pub fn peek_bcm5720_bmsr_pre_ebs() {}

/// Scan func 0 **and** 1. Peek MAC + `BMSR` (no `CORECLK_RESET`).
#[cfg(feature = "uefi-bin")]
fn scan_bcm5720(
    cands: &mut [(u8, u8, u8, [u8; 6]); BCM5720_MAX_CAND],
    bars: &mut [u64; BCM5720_MAX_CAND],
    bmsr: &mut [u16; BCM5720_MAX_CAND],
    label: &'static str,
) -> usize {
    let mut n = 0usize;
    for bus in 0u8..=15 {
        for dev in 0u8..32 {
            for func in 0u8..8 {
                let id = pci_read32(bus, dev, func, 0);
                if id == 0xFFFF_FFFF {
                    if func == 0 {
                        break;
                    }
                    continue;
                }
                let vendor = id as u16;
                let device = (id >> 16) as u16;
                if pci_id_is_bcm5720(vendor, device) && n < BCM5720_MAX_CAND {
                    let bar = (pci_read32(bus, dev, func, 0x10) as u64) & !0xF;
                    if bar != 0 {
                        enable_mem(bus, dev, func);
                        // SAFETY: firmware BAR0; peek MAC_ADDR + BMSR only — no CORECLK_RESET.
                        // KANI-TARGET: pick_bcm5720_try_order (host), not this MMIO peek.
                        let mac = unsafe { peek_mac(bar, bus, dev, func) };
                        let phy = unsafe { peek_phy_bmsr(bar, func) };
                        serial_step("boot: HOST-NIC BCM5720 ");
                        serial_step(label);
                        serial_step(" pci=");
                        write_hex_u8(bus);
                        crate::boot::serial::write_byte(b':');
                        write_hex_u8(dev);
                        crate::boot::serial::write_byte(b'.');
                        write_hex_u8(func);
                        crate::boot::serial::write_str(" MAC=");
                        write_mac(mac);
                        serial_step(" bmsr=");
                        write_hex_u16(phy);
                        crate::boot::serial::write_byte(b'\n');
                        cands[n] = (bus, dev, func, mac);
                        bars[n] = bar;
                        bmsr[n] = phy;
                        n += 1;
                    }
                }
                if func == 0 {
                    let ht = (pci_read32(bus, dev, func, 0x0C) >> 16) as u8;
                    if ht & 0x80 == 0 {
                        break;
                    }
                }
            }
        }
    }
    n
}

#[cfg(feature = "uefi-bin")]
unsafe fn peek_mac(mmio: u64, bus: u8, dev: u8, func: u8) -> [u8; 6] {
    pci_write32(
        bus,
        dev,
        func,
        TG3PCI_MISC_HOST_CTRL as u8,
        misc_host_ctrl(),
    );
    mmio_write(mmio, TG3PCI_MISC_HOST_CTRL, misc_host_ctrl());
    read_mac(mmio)
}

#[cfg(feature = "uefi-bin")]
fn enable_mem(bus: u8, dev: u8, func: u8) {
    let cmd = pci_read32(bus, dev, func, 0x04) as u16;
    let next = cmd | PCI_CMD_MEM;
    let rest = pci_read32(bus, dev, func, 0x04) & 0xFFFF_0000;
    pci_write32(bus, dev, func, 0x04, rest | u32::from(next));
}

#[cfg(feature = "uefi-bin")]
fn enable_bus_master(bus: u8, dev: u8, func: u8) {
    let cmd = pci_read32(bus, dev, func, 0x04) as u16;
    let next = cmd | PCI_CMD_MEM | PCI_CMD_BUSMASTER;
    let rest = pci_read32(bus, dev, func, 0x04) & 0xFFFF_0000;
    pci_write32(bus, dev, func, 0x04, rest | u32::from(next));
}

#[cfg(feature = "uefi-bin")]
unsafe fn hw_init(
    mmio: u64,
    bus: u8,
    dev: u8,
    func: u8,
    dma: &mut DmaArena,
    prefer_mac: [u8; 6],
) -> Result<([u8; 6], bool), Bcm5720Error> {
    pci_write32(
        bus,
        dev,
        func,
        TG3PCI_MISC_HOST_CTRL as u8,
        misc_host_ctrl(),
    );
    mmio_write(mmio, TG3PCI_MISC_HOST_CTRL, misc_host_ctrl());

    let rev = (mmio_read(mmio, TG3PCI_MISC_HOST_CTRL) & MISC_HOST_CTRL_CHIPREV) >> 16;
    serial_step("boot: HOST-NIC BCM5720 pci=");
    write_hex_u8(bus);
    crate::boot::serial::write_byte(b':');
    write_hex_u8(dev);
    crate::boot::serial::write_byte(b'.');
    write_hex_u8(func);
    crate::boot::serial::write_str(" bar0=0x");
    write_hex_u32(mmio as u32);
    crate::boot::serial::write_str(" rev=0x");
    write_hex_u32(rev);
    crate::boot::serial::write_byte(b'\n');

    let mac_before = read_mac(mmio);
    bind_ape(bus, dev, func);
    let pre_bmsr = peek_phy_bmsr(mmio, func);
    let live = bmsr_link_up(pre_bmsr);
    let station = station_mac(mac_before, prefer_mac, live);
    if live {
        serial_step("boot: HOST-NIC BCM5720 station live LOM MAC=");
        write_mac(station);
        if prefer_mac != station && prefer_mac.iter().any(|&b| b != 0) {
            serial_step(" (not APE SNP ");
            write_mac(prefer_mac);
            serial_step(")");
        }
        serial_step("\n");
    } else if station != mac_before {
        serial_step("boot: HOST-NIC BCM5720 station SNP-lease MAC=");
        write_mac(station);
        serial_step(" (BAR0 peeked ");
        write_mac(mac_before);
        serial_step(")\n");
    }

    let nic_cfg = sram_read(bus, dev, func, NIC_SRAM_DATA_CFG);
    serial_step("boot: HOST-NIC BCM5720 pre-reset bmsr=");
    write_hex_u16(pre_bmsr);
    serial_step(if nic_cfg & NIC_SRAM_DATA_CFG_APE_ENABLE != 0 {
        " ape=yes"
    } else {
        " ape=no"
    });
    serial_step(" ape-bar=0x");
    write_hex_u32(APE_MMIO.load(Ordering::Relaxed) as u32);
    serial_step(" ape-fw=");
    serial_step(if ape_fw_ready_now() { "ready" } else { "no" });
    serial_step(" ape-evt=");
    serial_step(if APE_EVT_SENT.load(Ordering::Relaxed) {
        "sent"
    } else {
        "skip"
    });
    serial_step(" ape-ncsi=");
    serial_step(if ape_ncsi_now() { "yes" } else { "no" });
    serial_step(" ape-nophylock=");
    serial_step(if ape_host_nophylock() { "yes" } else { "no" });
    if keep_ape_phy_for_idrac() && ape_ncsi_now() {
        serial_step(" keep-ape-phy=yes");
    }
    serial_step(" ape-lock=");
    serial_step(if APE_MMIO.load(Ordering::Relaxed) == 0 {
        "skip\n"
    } else if ape_lock_now() {
        ape_unlock_now();
        "yes\n"
    } else {
        "timeout\n"
    });
    if keep_ape_phy_for_idrac() && ape_ncsi_now() {
        serial_step("boot: HINT — keep APE PHY (iDRAC NCSI); will not take phylock\n");
    }

    let inherit = inherit_snp_phy(pre_bmsr);
    halt_mac_dma(mmio);
    if inherit {
        // Live GPHY: keep analog (no BMCR / no AN restart). Still chip-reset
        // so RX/TX RISC and HOSTCC leave UNDI (Linux `tg3_open`).
        serial_step(
            "boot: HOST-NIC BCM5720 inherit SNP analog; CORECLK_RESET for DMA (skip BMCR)\n",
        );
        chip_reset(mmio, bus, dev, func)?;
        let fw = wait_fw_magic(bus, dev, func);
        serial_step(if fw {
            "boot: HOST-NIC BCM5720 fw-magic=yes\n"
        } else {
            "boot: HOST-NIC BCM5720 fw-magic=timeout (continuing)\n"
        });
    } else if skip_coreclk_reset() {
        // Retained: skip CORECLK_RESET (keep GPHY analog)
        serial_step("boot: HOST-NIC BCM5720 skip CORECLK_RESET (keep GPHY analog)\n");
        setup_copper_phy(mmio, func);
    } else {
        // Linux `tg3_reset_hw`: optional phy reset, then CORECLK_RESET.
        // Iron: skip BMCR_RESET when ape-ncsi, but still run APD/MDIX/AN
        // (`setup_copper_phy`). EFI `1404f055` skipped this entire call.
        setup_copper_phy(mmio, func);
        chip_reset(mmio, bus, dev, func)?;
        let fw = wait_fw_magic(bus, dev, func);
        serial_step(if fw {
            "boot: HOST-NIC BCM5720 fw-magic=yes\n"
        } else {
            "boot: HOST-NIC BCM5720 fw-magic=timeout (continuing)\n"
        });
    }
    serial_step("boot: HOST-NIC BCM5720 grc=bswap+wswap (Linux LE tg3)\n");
    if !enable_core_blocks(mmio) {
        serial_step("boot: WARN — HOST-NIC BCM5720 bufmgr timeout (continuing)\n");
    }

    init_rings(dma);
    program_rings(mmio, bus, dev, func, dma);
    enable_mac(mmio, station)?;
    enable_dma_engines(mmio);
    enable_hostcc(mmio);
    enable_completion_blocks(mmio);
    if !inherit && !skip_coreclk_reset() {
        restart_copper_an(mmio, func);
    }
    let up = wait_phy_link_and_adjust_mac(mmio, func);

    mailbox_write(
        mmio,
        MAILBOX_RCV_STD_PROD_IDX,
        (RING as u32).saturating_sub(1),
    );
    mailbox_write(mmio, MAILBOX_RCVRET_CON_IDX_0, 0);
    mailbox_write(mmio, MAILBOX_SNDHOST_PROD_IDX_0, 0);
    kick_hostcc(mmio);

    serial_step("boot: HOST-NIC BCM5720 rings armed (poll-mode, MSI-X off)\n");
    Ok((station, up))
}

/// After the chip reset, the blocks every port needs before a ring can move
/// (Linux `tg3_reset_hw` between `tg3_chip_reset` and the ring setup):
/// memory arbiter, `MISC_HOST_CTRL`, the LE `GRC_MODE` (byte/word swap and
/// `HOST_SENDBDS`, so send BDs are read from host memory at all), the GRC
/// prescaler, the buffer-manager watermarks, and an FTQ reset. Returns
/// false when `BUFMGR_MODE` did not come up (the SPA path continues).
///
/// Iron `99f003c1`: the guest egress port skipped all of this and only
/// programmed rings on what the UEFI UNDI driver had left at
/// ExitBootServices. The send ring never advanced (`txp=8/0`, `wtx=0/0`)
/// and no received frame reached the return ring (`rcb=0`).
#[cfg(feature = "uefi-bin")]
unsafe fn enable_core_blocks(mmio: u64) -> bool {
    mmio_write(mmio, MEMARB_MODE, MODE_ENABLE);
    mmio_write(mmio, TG3PCI_MISC_HOST_CTRL, misc_host_ctrl());

    let grc = grc_mode_le_host();
    mmio_write(mmio, GRC_MODE, grc);
    // Prescalar only (bits 7:0). Preserve GRC_MISC_CFG_PRESERVE_PCIE.
    let mut misc = mmio_read(mmio, GRC_MISC_CFG);
    misc &= !0xFF;
    misc |= 65 << GRC_MISC_CFG_PRESCALAR_SHIFT;
    mmio_write(mmio, GRC_MISC_CFG, misc);

    // 5750_PLUS / BCM5720: firmware owns the mbuf pool. Linux tg3 does
    // nothing at 0x4408/0x440C/0x442C/0x4430. Watermarks are 57765_PLUS
    // (PG Table 38): MACRX 0x2A, high 0xA0 — not the 5700 0x20/0x60 defaults.
    mmio_write(
        mmio,
        BUFMGR_MB_RDMA_LOW_WATER,
        DEFAULT_MB_RDMA_LOW_WATER_5705,
    );
    mmio_write(
        mmio,
        BUFMGR_MB_MACRX_LOW_WATER,
        DEFAULT_MB_MACRX_LOW_WATER_57765,
    );
    mmio_write(mmio, BUFMGR_MB_HIGH_WATER, DEFAULT_MB_HIGH_WATER_57765);
    mmio_write(mmio, BUFMGR_DMA_LOW_WATER, DEFAULT_DMA_LOW_WATER);
    mmio_write(mmio, BUFMGR_DMA_HIGH_WATER, DEFAULT_DMA_HIGH_WATER);
    mmio_write(mmio, BUFMGR_MODE, MODE_ENABLE);
    let bufmgr = wait_bits(mmio, BUFMGR_MODE, MODE_ENABLE, 200);
    mmio_write(mmio, FTQ_RESET, 0xFFFF_FFFF);
    mmio_write(mmio, FTQ_RESET, 0);
    let _ = wait_eq(mmio, FTQ_RESET, 0, 200);
    bufmgr
}

/// Linux `tg3_write_sig_pre_reset` then `tg3_chip_reset` (PG 7.1/7.2).
/// MAGIC1 goes to SRAM 0xB50 **before** CORECLK_RESET. Bit 29 keeps PCIe.
/// Iron `1404f055`: CORECLK without BMCR still `cand bmsr=7949`. This path
/// adds Linux `pci_save_state` / `pci_restore_state` (64 dwords) and APE
/// GRC lock around the reset pulse.
#[cfg(feature = "uefi-bin")]
unsafe fn chip_reset(mmio: u64, bus: u8, dev: u8, func: u8) -> Result<(), Bcm5720Error> {
    chip_reset_at(mmio, bus, dev, func, ape_ctx_spa(), serial_step)
}

/// [`chip_reset`] for any function: the GRC lock is requested with that
/// function's APE bit and COM2 goes through `say` (the egress arm runs
/// inside a Linux VM exit, where `write_str` is hushed).
#[cfg(feature = "uefi-bin")]
unsafe fn chip_reset_at(
    mmio: u64,
    bus: u8,
    dev: u8,
    func: u8,
    ape: ApeCtx,
    say: fn(&str),
) -> Result<(), Bcm5720Error> {
    say("boot: HOST-NIC BCM5720 reset…\n");
    let n = pci_cfg_save_dword_count();
    let mut cfg = [0u32; 64];
    for i in 0..n {
        cfg[i] = pci_read32(bus, dev, func, (i * 4) as u8);
    }
    let grc = ape_lock_num_at(ape, TG3_APE_LOCK_GRC);
    say("boot: HOST-NIC BCM5720 ape-grc=");
    say(if grc { "yes" } else { "timeout" });
    say(" pci-restore=");
    say(if n == 64 { "64" } else { "?" });
    say("\n");
    mmio_write(mmio, GRC_FASTBOOT_PC, 0);
    sram_write(
        bus,
        dev,
        func,
        NIC_SRAM_FIRMWARE_MBOX,
        NIC_SRAM_FIRMWARE_MBOX_MAGIC1,
    );
    mmio_write(
        mmio,
        GRC_MISC_CFG,
        GRC_MISC_CFG_CORECLK_RESET | GRC_MISC_CFG_PRESERVE_PCIE,
    );
    let _ = pci_read32(bus, dev, func, 0x04);
    tsc_spin_ms(20);
    // Restore BARs/caps first, command last (Linux `pci_restore_state`).
    for i in 0..n {
        let off = (i * 4) as u8;
        if off == 0 || off == 0x04 {
            continue;
        }
        pci_write32(bus, dev, func, off, cfg[i]);
    }
    pci_write32(bus, dev, func, 0x04, cfg[1]);
    ape_unlock_num_at(ape, TG3_APE_LOCK_GRC);
    pci_write32(
        bus,
        dev,
        func,
        TG3PCI_MISC_HOST_CTRL as u8,
        misc_host_ctrl(),
    );
    mmio_write(mmio, TG3PCI_MISC_HOST_CTRL, misc_host_ctrl());
    enable_bus_master(bus, dev, func);
    tsc_spin_ms(20);
    let id = pci_read32(bus, dev, func, 0);
    if id as u16 != BCM5720_VENDOR {
        return Err(Bcm5720Error::ResetTimeout);
    }
    Ok(())
}

/// Linux `tg3_poll_fw`: wait for `~MAGIC1`. Timeout is **not** fatal
/// (some boards have no running firmware); we WARN and continue.
#[cfg(feature = "uefi-bin")]
fn wait_fw_magic(bus: u8, dev: u8, func: u8) -> bool {
    for _ in 0..200 {
        let v = sram_read(bus, dev, func, NIC_SRAM_FIRMWARE_MBOX);
        if v == !NIC_SRAM_FIRMWARE_MBOX_MAGIC1 {
            return true;
        }
        tsc_spin_ms(10);
    }
    false
}

#[cfg(feature = "uefi-bin")]
unsafe fn init_rings(dma: &mut DmaArena) {
    for i in 0..RING {
        let addr = dma.rx_buf[i].as_ptr() as u64;
        dma.rx_std[i] = RxBd {
            addr_hi: (addr >> 32) as u32,
            addr_lo: addr as u32,
            idx_len: ((PKT as u32) - 64) & 0xFFFF,
            type_flags: RXD_FLAG_END,
            ip_tcp_csum: 0,
            err_vlan: 0,
            reserved: 0,
            opaque: RXD_OPAQUE_RING_STD | (i as u32),
        };
        dma.rx_rcb[i] = RxBd {
            addr_hi: 0,
            addr_lo: 0,
            idx_len: 0,
            type_flags: 0,
            ip_tcp_csum: 0,
            err_vlan: 0,
            reserved: 0,
            opaque: 0,
        };
        let taddr = dma.tx_buf[i].as_ptr() as u64;
        dma.tx[i] = TxBd {
            addr_hi: (taddr >> 32) as u32,
            addr_lo: taddr as u32,
            len_flags: 0,
            vlan_tag: 0,
        };
    }
    dma.status = DmaArena::zeroed().status;
}

#[cfg(feature = "uefi-bin")]
unsafe fn program_rings(mmio: u64, bus: u8, dev: u8, func: u8, dma: &mut DmaArena) {
    let std = dma.rx_std.as_ptr() as u64;
    let rcb = dma.rx_rcb.as_ptr() as u64;
    let tx = dma.tx.as_ptr() as u64;
    let st = core::ptr::addr_of!(dma.status) as u64;

    mmio_write64(mmio, HOSTCC_STATUS_BLK_HOST_ADDR, st);

    // 57765_PLUS STD BD: (ring_size << 16) | (1536 << 2). Linux tg3.
    mmio_write64(mmio, RCVDBDI_STD_BD + TG3_BDINFO_HOST_ADDR, std);
    mmio_write(
        mmio,
        RCVDBDI_STD_BD + TG3_BDINFO_MAXLEN_FLAGS,
        (RING as u32) << BDINFO_FLAGS_MAXLEN_SHIFT | (TG3_RX_STD_DMA_SZ << 2),
    );
    // 5717_PLUS: do not program RCVDBDI_STD_BD+NIC_ADDR (0x245C).

    // RING=32 → thresh = max(RING/8, 1) = 4. Must stay < RING-1.
    mmio_write(mmio, RCVBDI_STD_THRESH, 4);

    for off in (NIC_SRAM_SEND_RCB..NIC_SRAM_RCV_RET_RCB).step_by(TG3_BDINFO_SIZE as usize) {
        sram_write(
            bus,
            dev,
            func,
            off + TG3_BDINFO_MAXLEN_FLAGS,
            BDINFO_FLAGS_DISABLED,
        );
    }
    for off in (NIC_SRAM_RCV_RET_RCB..NIC_SRAM_STATS_BLK).step_by(TG3_BDINFO_SIZE as usize) {
        sram_write(
            bus,
            dev,
            func,
            off + TG3_BDINFO_MAXLEN_FLAGS,
            BDINFO_FLAGS_DISABLED,
        );
    }
    set_bdinfo(
        bus,
        dev,
        func,
        NIC_SRAM_SEND_RCB,
        tx,
        RING as u32,
        NIC_SRAM_TX_BUFFER_DESC,
    );
    set_bdinfo(bus, dev, func, NIC_SRAM_RCV_RET_RCB, rcb, RING as u32, 0);
}

#[cfg(feature = "uefi-bin")]
fn set_bdinfo(bus: u8, dev: u8, func: u8, base: u32, mapping: u64, maxlen: u32, nic_addr: u32) {
    sram_write(
        bus,
        dev,
        func,
        base + TG3_BDINFO_HOST_ADDR,
        (mapping >> 32) as u32,
    );
    sram_write(
        bus,
        dev,
        func,
        base + TG3_BDINFO_HOST_ADDR + 4,
        mapping as u32,
    );
    sram_write(
        bus,
        dev,
        func,
        base + TG3_BDINFO_MAXLEN_FLAGS,
        maxlen << BDINFO_FLAGS_MAXLEN_SHIFT,
    );
    sram_write(bus, dev, func, base + TG3_BDINFO_NIC_ADDR, nic_addr);
}

/// Linux `tg3_reset_hw`: disable HOSTCC, wait, program ticks, then ENABLE.
/// Do **not** RESET after programming ticks (that wipes them).
#[cfg(feature = "uefi-bin")]
unsafe fn enable_hostcc(mmio: u64) {
    mmio_write(mmio, HOSTCC_MODE, 0);
    tsc_spin_ms(1);
    for _ in 0..200 {
        if mmio_read(mmio, HOSTCC_MODE) & MODE_ENABLE == 0 {
            break;
        }
        tsc_spin_ms(1);
    }
    mmio_write(mmio, HOSTCC_RXCOL_TICKS, 0x48);
    mmio_write(mmio, HOSTCC_TXCOL_TICKS, 0x14);
    mmio_write(mmio, HOSTCC_RXMAX_FRAMES, 1);
    mmio_write(mmio, HOSTCC_TXMAX_FRAMES, 1);
    mmio_write(mmio, HOSTCC_STAT_COAL_TICKS, 0);
    mmio_write(
        mmio,
        HOSTCC_MODE,
        MODE_ENABLE | HOSTCC_MODE_ATTN | HOSTCC_MODE_NOW,
    );
}

/// Force a status-block DMA (Linux `HOSTCC_MODE_NOW`) so poll-mode sees
/// `rx_producer` without waiting on coal ticks.
unsafe fn kick_hostcc(mmio: u64) {
    mmio_write(
        mmio,
        HOSTCC_MODE,
        MODE_ENABLE | HOSTCC_MODE_ATTN | HOSTCC_MODE_NOW,
    );
}

/// Linux `tg3`: WDMAC + RDMAC with abort bits. 5720 also STATUS_TAG_FIX
/// and PCIe FIFO_LONG_BURST. Without these, frames never DMA.
#[cfg(feature = "uefi-bin")]
unsafe fn enable_dma_engines(mmio: u64) {
    let wdmac = WDMAC_MODE_ENABLE
        | WDMAC_MODE_TGTABORT_ENAB
        | WDMAC_MODE_MSTABORT_ENAB
        | WDMAC_MODE_PARITYERR_ENAB
        | WDMAC_MODE_ADDROFLOW_ENAB
        | WDMAC_MODE_FIFOOFLOW_ENAB
        | WDMAC_MODE_FIFOURUN_ENAB
        | WDMAC_MODE_FIFOOREAD_ENAB
        | WDMAC_MODE_LNGREAD_ENAB
        | WDMAC_MODE_STATUS_TAG_FIX;
    mmio_write(mmio, WDMAC_MODE, wdmac);
    tsc_spin_ms(1);
    let rdmac = RDMAC_MODE_ENABLE
        | RDMAC_MODE_TGTABORT_ENAB
        | RDMAC_MODE_MSTABORT_ENAB
        | RDMAC_MODE_PARITYERR_ENAB
        | RDMAC_MODE_ADDROFLOW_ENAB
        | RDMAC_MODE_FIFOOFLOW_ENAB
        | RDMAC_MODE_FIFOURUN_ENAB
        | RDMAC_MODE_FIFOOREAD_ENAB
        | RDMAC_MODE_LNGREAD_ENAB
        | RDMAC_MODE_FIFO_LONG_BURST;
    mmio_write(mmio, RDMAC_MODE, rdmac);
    tsc_spin_ms(1);
}

/// Completions + producer engines. `RCVDBDI` is not `RCVBDI` (0x2400 vs 0x2C00).
#[cfg(feature = "uefi-bin")]
unsafe fn enable_completion_blocks(mmio: u64) {
    mmio_write(
        mmio,
        RCVDCC_MODE,
        RCVDCC_MODE_ENABLE | RCVDCC_MODE_ATTN_ENABLE,
    );
    mmio_write(mmio, SNDDATAC_MODE, SNDDATAC_MODE_ENABLE);
    mmio_write(
        mmio,
        SNDBDC_MODE,
        SNDBDC_MODE_ENABLE | SNDBDC_MODE_ATTN_ENABLE,
    );
    mmio_write(
        mmio,
        RCVBDI_MODE,
        RCVBDI_MODE_ENABLE | RCVBDI_MODE_RCB_ATTN_ENAB,
    );
    mmio_write(mmio, RCVDBDI_MODE, MODE_ENABLE | RCVDBDI_MODE_INV_RING_SZ);
    mmio_write(mmio, SNDDATAI_MODE, MODE_ENABLE);
    mmio_write(mmio, SNDBDI_MODE, MODE_ENABLE);
    mmio_write(mmio, SNDBDS_MODE, MODE_ENABLE);
    mmio_write(mmio, RCVCC_MODE, MODE_ENABLE);
    mmio_write(mmio, RCVLPC_MODE, MODE_ENABLE);
    mmio_write(mmio, RCVLSC_MODE, MODE_ENABLE);
}

#[cfg(feature = "uefi-bin")]
unsafe fn enable_mac(mmio: u64, mac: [u8; 6]) -> Result<[u8; 6], Bcm5720Error> {
    if mac.iter().all(|&b| b == 0) {
        return Err(Bcm5720Error::MacInvalid);
    }
    let addr_high = u32::from(mac[0]) << 8 | u32::from(mac[1]);
    let addr_low = u32::from(mac[2]) << 24
        | u32::from(mac[3]) << 16
        | u32::from(mac[4]) << 8
        | u32::from(mac[5]);
    for i in 0..4u32 {
        mmio_write(mmio, MAC_ADDR_0_HIGH + i * 8, addr_high);
        mmio_write(mmio, MAC_ADDR_0_LOW + i * 8, addr_low);
    }
    mmio_write(mmio, MAC_RX_MTU_SIZE, 1536);
    let mut tx_len = TX_LENGTHS_DEFAULT;
    tx_len |=
        mmio_read(mmio, MAC_TX_LENGTHS) & (TX_LENGTHS_JMB_FRM_LEN_MSK | TX_LENGTHS_CNT_DWN_VAL_MSK);
    mmio_write(mmio, MAC_TX_LENGTHS, tx_len);
    mmio_write(mmio, MAC_RCV_RULE_CFG, RCV_RULE_CFG_DEFAULT_CLASS);
    mmio_write(mmio, RCVLPC_CONFIG, RCVLPC_CONFIG_DEFAULT);
    for i in 0..4u32 {
        mmio_write(mmio, MAC_HASH_REG_0 + i * 4, 0xFFFF_FFFF);
    }
    mmio_write(mmio, MAC_LOW_WMARK_MAX_RX_FRAME, 1);
    mmio_write(mmio, MAC_LED_CTRL, LED_CTRL_MODE_PHY_1);
    let mac_mode = MAC_MODE_PORT_MODE_GMII
        | MAC_MODE_RXSTAT_ENABLE
        | MAC_MODE_TXSTAT_ENABLE
        | MAC_MODE_TDE_ENABLE
        | MAC_MODE_RDE_ENABLE
        | MAC_MODE_FHDE_ENABLE;
    mmio_write(mmio, MAC_MODE, mac_mode);
    mmio_write(mmio, MAC_RX_MODE, RX_MODE_ENABLE | RX_MODE_PROMISC);
    let mut tx_mode = TX_MODE_ENABLE;
    tx_mode |= mmio_read(mmio, MAC_TX_MODE) & (TX_MODE_JMB_FRM_LEN | TX_MODE_CNT_DN_MODE);
    mmio_write(mmio, MAC_TX_MODE, tx_mode);
    mmio_write(mmio, MAC_MI_STAT, MAC_MI_STAT_LNKSTAT_ATTN_ENAB);
    mmio_write(mmio, MAC_EVENT, MAC_EVENT_LNKSTATE_CHANGED);
    let _ = mmio_read(mmio, MAC_STATUS);
    serial_step("boot: HOST-NIC BCM5720 MAC=");
    write_mac(mac);
    crate::boot::serial::write_byte(b'\n');
    Ok(mac)
}

/// Linux `tg3_phy_reset` (called from `tg3_reset_hw` **before** chip reset).
/// Iron 2026-08-19: AN-only left `bmsr=7949` (LSTATUS=0, ANEGCOMPLETE=0).
/// MDIO timeout is not fatal.
#[cfg(feature = "uefi-bin")]
unsafe fn setup_copper_phy(mmio: u64, func: u8) {
    mmio_write(
        mmio,
        MAC_MI_MODE,
        MAC_MI_MODE_BASE | MAC_MI_MODE_500KHZ_CONST,
    );
    tsc_spin_ms(1);

    let sg_dig = mmio_read(mmio, SG_DIG_STATUS);
    let phy_addr = phy_addr_5717_plus(func, sg_dig);
    serial_step("boot: HOST-NIC BCM5720 phy_addr=");
    write_hex_u8(phy_addr as u8);
    serial_step(if sg_dig & SG_DIG_IS_SERDES != 0 {
        " serdes=yes"
    } else {
        " serdes=no"
    });
    serial_step(" sgdig=");
    write_hex_u32(sg_dig);
    serial_step("\n");

    // Linux `tg3_reset_hw` / eeprom path: GPHY must not sit in CPMU idle.
    let mut cpmu = mmio_read(mmio, TG3_CPMU_CTRL);
    cpmu &= !(CPMU_CTRL_LINK_IDLE_MODE | CPMU_CTRL_LINK_AWARE_MODE | CPMU_CTRL_GPHY_10MB_RXONLY);
    mmio_write(mmio, TG3_CPMU_CTRL, cpmu);
    let eee = mmio_read(mmio, TG3_CPMU_EEE_MODE) & !TG3_CPMU_EEEMD_LPI_ENABLE;
    mmio_write(mmio, TG3_CPMU_EEE_MODE, eee);

    let skip_rst = skip_bmcr_reset(ape_ncsi_now());
    let rst = if skip_rst {
        true
    } else {
        phy_bmcr_reset(mmio, phy_addr)
    };
    let pwr = phy_auxctl_write(mmio, phy_addr, MII_TG3_AUXCTL_SHDWSEL_PWRCTL, 0);
    let apd = phy_disable_apd(mmio, phy_addr);
    let mdix = phy_enable_automdix_wirespeed(mmio, phy_addr);
    let an = phy_write(mmio, phy_addr, MII_ADVERTISE, ADVERTISE_COPPER)
        && phy_write(mmio, phy_addr, MII_CTRL1000, ADVERTISE_1000)
        && phy_write(mmio, phy_addr, MII_BMCR, BMCR_ANENABLE | BMCR_ANRESTART);

    // COM2: phy_reset=pre skip (ape-ncsi) — do not BMCR_RESET APE NCSI analog.
    serial_step("boot: HOST-NIC BCM5720 phy_reset=pre");
    if skip_rst {
        serial_step(" skip (ape-ncsi)");
    } else if rst {
        serial_step(" yes");
    } else {
        serial_step(" timeout");
    }
    serial_step(" pwrctl=");
    serial_step(if pwr { "clr" } else { "timeout" });
    serial_step(" apd=");
    serial_step(if apd { "off" } else { "timeout" });
    serial_step(" mdix=");
    serial_step(if mdix { "yes" } else { "timeout" });
    serial_step(" eee=off");
    serial_step(if an { " phy=yes" } else { " phy=timeout" });
    serial_step(" id=");
    match (
        phy_read(mmio, phy_addr, MII_PHYSID1),
        phy_read(mmio, phy_addr, MII_PHYSID2),
    ) {
        (Some(hi), Some(lo)) => {
            write_hex_u16(hi);
            serial_step(":");
            write_hex_u16(lo);
        }
        _ => serial_step("----:----"),
    }
    serial_step("\n");
}

/// Linux `tg3_setup_phy(false)` after `tg3_chip_reset`: PWRCTL + APD off +
/// Auto-MDIX + AN restart, no `BMCR_RESET` (that already ran before
/// CORECLK_RESET, or was skipped for NCSI). Iron `1404f055` only restarted AN.
#[cfg(feature = "uefi-bin")]
unsafe fn restart_copper_an(mmio: u64, func: u8) {
    mmio_write(
        mmio,
        MAC_MI_MODE,
        MAC_MI_MODE_BASE | MAC_MI_MODE_500KHZ_CONST,
    );
    tsc_spin_ms(1);
    let mut cpmu = mmio_read(mmio, TG3_CPMU_CTRL);
    cpmu &= !(CPMU_CTRL_LINK_IDLE_MODE | CPMU_CTRL_LINK_AWARE_MODE | CPMU_CTRL_GPHY_10MB_RXONLY);
    mmio_write(mmio, TG3_CPMU_CTRL, cpmu);
    let eee = mmio_read(mmio, TG3_CPMU_EEE_MODE) & !TG3_CPMU_EEEMD_LPI_ENABLE;
    mmio_write(mmio, TG3_CPMU_EEE_MODE, eee);
    let sg_dig = mmio_read(mmio, SG_DIG_STATUS);
    let phy_addr = phy_addr_5717_plus(func, sg_dig);
    let pwr = phy_auxctl_write(mmio, phy_addr, MII_TG3_AUXCTL_SHDWSEL_PWRCTL, 0);
    let apd = phy_disable_apd(mmio, phy_addr);
    let mdix = phy_enable_automdix_wirespeed(mmio, phy_addr);
    let an = phy_write(mmio, phy_addr, MII_ADVERTISE, ADVERTISE_COPPER)
        && phy_write(mmio, phy_addr, MII_CTRL1000, ADVERTISE_1000)
        && phy_write(mmio, phy_addr, MII_BMCR, BMCR_ANENABLE | BMCR_ANRESTART);
    serial_step("boot: HOST-NIC BCM5720 phy_setup=post");
    serial_step(" apd=");
    serial_step(if apd { "off" } else { "timeout" });
    serial_step(" mdix=");
    serial_step(if mdix { "yes" } else { "timeout" });
    serial_step(" eee=off");
    serial_step(" an-restart=");
    serial_step(if an { "yes" } else { "timeout" });
    serial_step(" pwrctl=");
    serial_step(if pwr { "clr" } else { "timeout" });
    serial_step("\n");
}

/// Linux `tg3_phy_toggle_apd(false)` — Auto Power Down keeps analog off
/// so AN never completes (`bmsr=7949` / `lpa=0000`).
///
/// 5720 (not 5784): SCR5 still sets `DLLAPD`. APD shadow gets `APD_SEL|WKTM`
/// **without** `MII_TG3_MISC_SHDW_APD_ENABLE`.
#[cfg(feature = "uefi-bin")]
unsafe fn phy_disable_apd(mmio: u64, phy: u32) -> bool {
    let scr5 = MII_TG3_MISC_SHDW_SCR5_LPED
        | MII_TG3_MISC_SHDW_SCR5_DLPTLM
        | MII_TG3_MISC_SHDW_SCR5_SDTL
        | MII_TG3_MISC_SHDW_SCR5_C125OE
        | MII_TG3_MISC_SHDW_SCR5_DLLAPD;
    phy_write(
        mmio,
        phy,
        MII_TG3_MISC_SHDW,
        MII_TG3_MISC_SHDW_SCR5_SEL | scr5 | MII_TG3_MISC_SHDW_WREN,
    ) && phy_write(
        mmio,
        phy,
        MII_TG3_MISC_SHDW,
        MII_TG3_MISC_SHDW_APD_SEL | MII_TG3_MISC_SHDW_APD_WKTM_84MS | MII_TG3_MISC_SHDW_WREN,
    )
}

#[cfg(feature = "uefi-bin")]
unsafe fn peek_phy_bmsr(mmio: u64, func: u8) -> u16 {
    mmio_write(
        mmio,
        MAC_MI_MODE,
        MAC_MI_MODE_BASE | MAC_MI_MODE_500KHZ_CONST,
    );
    tsc_spin_ms(1);
    let sg_dig = mmio_read(mmio, SG_DIG_STATUS);
    let phy_addr = phy_addr_5717_plus(func, sg_dig);
    let _ = phy_read(mmio, phy_addr, MII_BMSR);
    phy_read(mmio, phy_addr, MII_BMSR).unwrap_or(0)
}

/// True once function 1's rings are installed. No MMIO.
pub fn egress_armed() -> bool {
    #[cfg(feature = "uefi-bin")]
    {
        EGRESS_READY.load(Ordering::Acquire)
    }
    #[cfg(not(feature = "uefi-bin"))]
    {
        false
    }
}

/// Rebuild function 0's rings and DMA engines. Leaves the PHY, the phylock,
/// the core clock, and function 1 alone.
///
/// INVARIANTS:
/// - Writes only the SPA port's BAR and its PCI config window
/// - Does not call `chip_reset` or touch MDIO
/// - Software ring indices match the mailboxes posted here
pub fn rebuild_spa_rings() -> bool {
    #[cfg(feature = "uefi-bin")]
    {
        return unsafe { rebuild_spa_rings_uefi() };
    }
    #[cfg(not(feature = "uefi-bin"))]
    {
        false
    }
}

#[cfg(feature = "uefi-bin")]
unsafe fn rebuild_spa_rings_uefi() -> bool {
    if crate::mgmt::port_roles::is_single_port() {
        return false;
    }
    let Some((bus, dev, func)) = spa_pci() else {
        return false;
    };
    with_nic(|n, dma| {
        let rx_mode = mmio_read(n.mmio, MAC_RX_MODE);
        let tx_mode = mmio_read(n.mmio, MAC_TX_MODE);
        halt_mac_dma(n.mmio);
        mmio_write(n.mmio, WDMAC_MODE, 0);
        mmio_write(n.mmio, RDMAC_MODE, 0);
        tsc_spin_ms(1);
        init_rings(dma);
        program_rings(n.mmio, bus, dev, func, dma);
        mmio_write(
            n.mmio,
            MAC_RX_MODE,
            rx_mode | RX_MODE_ENABLE | RX_MODE_PROMISC,
        );
        mmio_write(n.mmio, MAC_TX_MODE, tx_mode | TX_MODE_ENABLE);
        enable_dma_engines(n.mmio);
        enable_hostcc(n.mmio);
        enable_completion_blocks(n.mmio);
        mailbox_write(
            n.mmio,
            MAILBOX_RCV_STD_PROD_IDX,
            (RING as u32).saturating_sub(1),
        );
        mailbox_write(n.mmio, MAILBOX_RCVRET_CON_IDX_0, 0);
        mailbox_write(n.mmio, MAILBOX_SNDHOST_PROD_IDX_0, 0);
        n.rx_rcb_ptr = 0;
        n.rx_std_prod = (RING as u16).saturating_sub(1);
        n.tx_prod = 0;
        n.tx_cons = 0;
        kick_hostcc(n.mmio);
        true
    })
    .unwrap_or(false)
}

/// Stop UNDI TX/RX/coalescing before we steal the rings (inherit path).
#[cfg(feature = "uefi-bin")]
unsafe fn halt_mac_dma(mmio: u64) {
    mmio_write(mmio, MAC_RX_MODE, 0);
    mmio_write(mmio, MAC_TX_MODE, 0);
    mmio_write(mmio, HOSTCC_MODE, 0);
    tsc_spin_ms(1);
}

/// Linux `tg3_bmcr_reset`: write BMCR_RESET, poll until the bit clears.
#[cfg(feature = "uefi-bin")]
unsafe fn phy_bmcr_reset(mmio: u64, phy: u32) -> bool {
    if !phy_write(mmio, phy, MII_BMCR, BMCR_RESET) {
        return false;
    }
    for _ in 0..5000 {
        if let Some(bmcr) = phy_read(mmio, phy, MII_BMCR) {
            if bmcr & BMCR_RESET == 0 {
                tsc_spin_us(40);
                return true;
            }
        }
        tsc_spin_us(10);
    }
    false
}

#[cfg(feature = "uefi-bin")]
unsafe fn phy_auxctl_write(mmio: u64, phy: u32, reg: u16, set: u16) -> bool {
    let mut v = set | reg;
    if reg == MII_TG3_AUXCTL_SHDWSEL_MISC {
        v |= MII_TG3_AUXCTL_MISC_WREN;
    }
    phy_write(mmio, phy, MII_TG3_AUX_CTRL, v)
}

#[cfg(feature = "uefi-bin")]
unsafe fn phy_auxctl_read(mmio: u64, phy: u32, reg: u16) -> Option<u16> {
    if !phy_write(
        mmio,
        phy,
        MII_TG3_AUX_CTRL,
        (reg << MII_TG3_AUXCTL_MISC_RDSEL_SHIFT) | MII_TG3_AUXCTL_SHDWSEL_MISC,
    ) {
        return None;
    }
    phy_read(mmio, phy, MII_TG3_AUX_CTRL)
}

/// Linux `tg3_phy_toggle_automdix(true)` + `tg3_phy_set_wirespeed`.
#[cfg(feature = "uefi-bin")]
unsafe fn phy_enable_automdix_wirespeed(mmio: u64, phy: u32) -> bool {
    let misc = phy_auxctl_read(mmio, phy, MII_TG3_AUXCTL_SHDWSEL_MISC).unwrap_or(0);
    phy_auxctl_write(
        mmio,
        phy,
        MII_TG3_AUXCTL_SHDWSEL_MISC,
        misc | MII_TG3_AUXCTL_MISC_FORCE_AMDIX | MII_TG3_AUXCTL_MISC_WIRESPD_EN,
    )
}

/// Linux `tg3_setup_phy` / `tg3_adjust_link`: `BMSR_LSTATUS` is latched low
/// (read twice). Then `MAC_MODE` MII vs GMII from speed. Soft-fail.
#[cfg(feature = "uefi-bin")]
unsafe fn wait_phy_link_and_adjust_mac(mmio: u64, func: u8) -> bool {
    let sg_dig = mmio_read(mmio, SG_DIG_STATUS);
    let phy_addr = phy_addr_5717_plus(func, sg_dig);
    let mut last_bmsr: u16 = 0;
    let mut up = false;
    // ~8s: BMCR_RESET restarts 1000BASE-T AN (often 1–4s; 4s was not enough
    // when the analog front-end was still isolated).
    for _ in 0..400 {
        let _ = phy_read(mmio, phy_addr, MII_BMSR); // discard latch
        if let Some(bmsr) = phy_read(mmio, phy_addr, MII_BMSR) {
            last_bmsr = bmsr;
            if bmsr_link_up(bmsr) {
                up = true;
                break;
            }
        }
        tsc_spin_ms(20);
    }
    let mac_status = mmio_read(mmio, MAC_STATUS);
    if up {
        let (speed, full) = match (
            phy_read(mmio, phy_addr, MII_LPA),
            phy_read(mmio, phy_addr, MII_STAT1000),
        ) {
            (Some(lpa), Some(stat1000)) => decode_phy_link(lpa, stat1000),
            _ => (1000, true),
        };
        mmio_write(mmio, MAC_MODE, mac_mode_from_link(speed, full));
        tsc_spin_us(40);
        mmio_write(mmio, MAC_RX_MODE, RX_MODE_ENABLE | RX_MODE_PROMISC);
        serial_step("boot: HOST-NIC BCM5720 link=up speed=");
        write_u16_dec(speed);
        serial_step(if full {
            " duplex=full\n"
        } else {
            " duplex=half\n"
        });
    } else {
        mmio_write(mmio, MAC_RX_MODE, RX_MODE_ENABLE | RX_MODE_PROMISC);
        serial_step("boot: HOST-NIC BCM5720 link=timeout bmsr=");
        write_hex_u16(last_bmsr);
        serial_step(" bmcr=");
        match phy_read(mmio, phy_addr, MII_BMCR) {
            Some(v) => write_hex_u16(v),
            None => serial_step("----"),
        }
        serial_step(" lpa=");
        match phy_read(mmio, phy_addr, MII_LPA) {
            Some(v) => write_hex_u16(v),
            None => serial_step("----"),
        }
        serial_step(" s1000=");
        match phy_read(mmio, phy_addr, MII_STAT1000) {
            Some(v) => write_hex_u16(v),
            None => serial_step("----"),
        }
        serial_step(" mac_status=");
        write_hex_u32(mac_status);
        serial_step(" cpmu=");
        write_hex_u32(mmio_read(mmio, TG3_CPMU_CTRL));
        serial_step("\n");
    }
    up
}

#[cfg(feature = "uefi-bin")]
unsafe fn phy_wait(mmio: u64) -> bool {
    for _ in 0..500 {
        if mmio_read(mmio, MAC_MI_COM) & MI_COM_BUSY == 0 {
            return true;
        }
        tsc_spin_us(10);
    }
    false
}

#[cfg(feature = "uefi-bin")]
unsafe fn phy_write(mmio: u64, phy: u32, reg: u32, val: u16) -> bool {
    phy_write_at(
        mmio,
        ape_ctx_spa(),
        APE_PCI_FN.load(Ordering::Relaxed) as u8,
        phy,
        reg,
        val,
    )
}

#[cfg(feature = "uefi-bin")]
unsafe fn phy_write_at(mmio: u64, ape: ApeCtx, func: u8, phy: u32, reg: u32, val: u16) -> bool {
    let locknum = ape_phy_lock_num(func);
    let _ = ape_lock_num_at(ape, locknum);
    mmio_write(
        mmio,
        MAC_MI_COM,
        MI_COM_START
            | MI_COM_CMD_WRITE
            | (phy << MI_COM_PHY_ADDR_SHIFT)
            | (reg << MI_COM_REG_ADDR_SHIFT)
            | u32::from(val),
    );
    let ok = phy_wait(mmio);
    ape_unlock_num_at(ape, locknum);
    ok
}

#[cfg(feature = "uefi-bin")]
unsafe fn phy_read(mmio: u64, phy: u32, reg: u32) -> Option<u16> {
    phy_read_at(
        mmio,
        ape_ctx_spa(),
        APE_PCI_FN.load(Ordering::Relaxed) as u8,
        phy,
        reg,
    )
}

#[cfg(feature = "uefi-bin")]
unsafe fn phy_read_at(mmio: u64, ape: ApeCtx, func: u8, phy: u32, reg: u32) -> Option<u16> {
    let locknum = ape_phy_lock_num(func);
    let _ = ape_lock_num_at(ape, locknum);
    mmio_write(
        mmio,
        MAC_MI_COM,
        MI_COM_START
            | MI_COM_CMD_READ
            | (phy << MI_COM_PHY_ADDR_SHIFT)
            | (reg << MI_COM_REG_ADDR_SHIFT),
    );
    let out = if !phy_wait(mmio) {
        None
    } else {
        Some((mmio_read(mmio, MAC_MI_COM) & 0xFFFF) as u16)
    };
    ape_unlock_num_at(ape, locknum);
    out
}

/// One PCI function's view of the APE: its BAR2 window and the lock bits
/// that function requests with. Linux `tg3` keeps one `aperegs` per
/// function; the SPA (function 0) binding lives in the statics below, the
/// guest egress port (function 1) carries its own so the driver START and
/// the GRC lock around its reset name function 1, not the SPA.
#[cfg(feature = "uefi-bin")]
#[derive(Clone, Copy)]
struct ApeCtx {
    base: u64,
    pci_fn: u8,
}

#[cfg(feature = "uefi-bin")]
fn ape_ctx_spa() -> ApeCtx {
    ApeCtx {
        base: APE_MMIO.load(Ordering::Relaxed),
        pci_fn: APE_PCI_FN.load(Ordering::Relaxed) as u8,
    }
}

/// `NIC_SRAM_DATA_CFG` APE bit and a mapped BAR2 for this function, or
/// `None`. Does not touch the SPA statics.
#[cfg(feature = "uefi-bin")]
fn ape_ctx_for(bus: u8, dev: u8, func: u8) -> Option<ApeCtx> {
    let nic_cfg = sram_read(bus, dev, func, NIC_SRAM_DATA_CFG);
    if nic_cfg & NIC_SRAM_DATA_CFG_APE_ENABLE == 0 {
        return None;
    }
    let lo = pci_read32(bus, dev, func, PCI_BAR2_OFF);
    let hi = pci_read32(bus, dev, func, PCI_BAR2_OFF + 4);
    let bar = pci_mem_bar_addr(lo, hi);
    if bar == 0 || lo == 0xFFFF_FFFF {
        return None;
    }
    enable_mem(bus, dev, func);
    Some(ApeCtx {
        base: bar,
        pci_fn: func,
    })
}

/// Linux `pci_ioremap_bar(pdev, BAR_2)` then `tg3_ape_lock_init` + driver START.
#[cfg(feature = "uefi-bin")]
fn bind_ape(bus: u8, dev: u8, func: u8) {
    APE_EVT_SENT.store(false, Ordering::Relaxed);
    let Some(ape) = ape_ctx_for(bus, dev, func) else {
        APE_MMIO.store(0, Ordering::Relaxed);
        return;
    };
    APE_MMIO.store(ape.base, Ordering::Relaxed);
    APE_LOCKNUM.store(ape_phy_lock_num(func), Ordering::Relaxed);
    APE_PCI_FN.store(u32::from(func), Ordering::Relaxed);
    // SAFETY: firmware BAR2 APE window; identity-mapped like BAR0.
    // KANI-TARGET: ape_phy_lock_num / ape_lock_req_bit / pci_mem_bar_addr (host).
    unsafe {
        ape_lock_init_at(ape);
        APE_EVT_SENT.store(ape_host_driver_start_at(ape), Ordering::Relaxed);
    }
}

#[cfg(feature = "uefi-bin")]
unsafe fn ape_write(off: u32, val: u32) {
    ape_write_at(ape_ctx_spa(), off, val);
}

#[cfg(feature = "uefi-bin")]
unsafe fn ape_read(off: u32) -> u32 {
    ape_read_at(ape_ctx_spa(), off)
}

#[cfg(feature = "uefi-bin")]
unsafe fn ape_write_at(ape: ApeCtx, off: u32, val: u32) {
    if ape.base == 0 {
        return;
    }
    mmio_write(ape.base, off, val);
}

#[cfg(feature = "uefi-bin")]
unsafe fn ape_read_at(ape: ApeCtx, off: u32) -> u32 {
    if ape.base == 0 {
        return 0;
    }
    mmio_read(ape.base, off)
}

/// Linux `tg3_ape_lock_init`: drop stale grants on PHY0..=GPIO.
#[cfg(feature = "uefi-bin")]
unsafe fn ape_lock_init_at(ape: ApeCtx) {
    for locknum in TG3_APE_LOCK_PHY0..=TG3_APE_LOCK_GPIO {
        let bit = ape_lock_init_grant_bit(locknum, ape.pci_fn);
        ape_write_at(ape, ape_per_lock_grant(locknum), bit);
    }
}

#[cfg(feature = "uefi-bin")]
fn ape_fw_ready_now() -> bool {
    let base = APE_MMIO.load(Ordering::Relaxed);
    if base == 0 {
        return false;
    }
    // SAFETY: APE_MMIO is BAR2 from bind_ape.
    // KANI-TARGET: ape_fw_ready (host).
    unsafe { ape_fw_ready(ape_read(TG3_APE_SEG_SIG), ape_read(TG3_APE_FW_STATUS)) }
}

#[cfg(feature = "uefi-bin")]
fn ape_ncsi_now() -> bool {
    // SAFETY: the SPA APE window is the one `bind_ape` published.
    // KANI-TARGET: ape_ncsi_enabled (host).
    unsafe { ape_ncsi_at(ape_ctx_spa()) }
}

/// True when this function's own APE firmware advertises NCSI.
/// Does not read the SPA `APE_MMIO` / `APE_LOCKNUM` statics.
#[cfg(feature = "uefi-bin")]
unsafe fn ape_ncsi_at(ape: ApeCtx) -> bool {
    if ape.base == 0 {
        return false;
    }
    ape_ncsi_enabled(ape_read_at(ape, TG3_APE_FW_FEATURES))
}

#[cfg(feature = "uefi-bin")]
fn ape_lock_now() -> bool {
    ape_lock_num(APE_LOCKNUM.load(Ordering::Relaxed))
}

/// Linux `tg3_ape_lock(locknum)` — PHY MDIO uses `APE_LOCKNUM`; chip reset
/// uses `TG3_APE_LOCK_GRC`.
#[cfg(feature = "uefi-bin")]
fn ape_lock_num(locknum: u32) -> bool {
    ape_lock_num_at(ape_ctx_spa(), locknum)
}

#[cfg(feature = "uefi-bin")]
fn ape_lock_num_at(ape: ApeCtx, locknum: u32) -> bool {
    if ape.base == 0 {
        return true;
    }
    let bit = ape_lock_req_bit(locknum, ape.pci_fn);
    let req = ape_per_lock_req(locknum);
    let gnt = ape_per_lock_grant(locknum);
    // SAFETY: `ape.base` is that function's BAR2 from `ape_ctx_for`.
    // KANI-TARGET: ape_lock_req_bit (host).
    unsafe {
        ape_write_at(ape, req, bit);
        for _ in 0..100 {
            if ape_read_at(ape, gnt) == bit {
                return true;
            }
            tsc_spin_us(10);
        }
        ape_write_at(ape, gnt, bit);
    }
    false
}

#[cfg(feature = "uefi-bin")]
fn ape_unlock_now() {
    ape_unlock_num(APE_LOCKNUM.load(Ordering::Relaxed));
}

#[cfg(feature = "uefi-bin")]
fn ape_unlock_num(locknum: u32) {
    ape_unlock_num_at(ape_ctx_spa(), locknum);
}

#[cfg(feature = "uefi-bin")]
fn ape_unlock_num_at(ape: ApeCtx, locknum: u32) {
    if ape.base == 0 {
        return;
    }
    let bit = ape_lock_req_bit(locknum, ape.pci_fn);
    // SAFETY: `ape.base` is that function's BAR2 from `ape_ctx_for`.
    // KANI-TARGET: ape_lock_req_bit (host).
    unsafe {
        ape_write_at(ape, ape_per_lock_grant(locknum), bit);
    }
}

/// Linux `tg3_ape_driver_state_change(RESET_KIND_INIT)` (no heartbeat
/// timer) through one function's APE window. Returns whether the START
/// event was accepted. Iron `99f003c1`: function 1 never sent this, and
/// two seconds after the first guest frame the firmware re-took the port
/// (`MAC_MODE` gained `APE_TX_EN | APE_RX_EN | KEEP_FRAME_IN_WOL`, stats
/// cleared, PHY bounced) while our send ring sat at `txp=8/0`.
#[cfg(feature = "uefi-bin")]
unsafe fn ape_host_driver_start_at(ape: ApeCtx) -> bool {
    ape_write_at(ape, TG3_APE_HOST_HEARTBEAT_COUNT, 1);
    ape_write_at(ape, TG3_APE_HOST_SEG_SIG, APE_HOST_SEG_SIG_MAGIC);
    ape_write_at(ape, TG3_APE_HOST_SEG_LEN, APE_HOST_SEG_LEN_MAGIC);
    let n = ape_read_at(ape, TG3_APE_HOST_INIT_COUNT).wrapping_add(1);
    ape_write_at(ape, TG3_APE_HOST_INIT_COUNT, n);
    ape_write_at(ape, TG3_APE_HOST_DRIVER_ID, APE_HOST_DRIVER_ID_LINUX);
    ape_write_at(
        ape,
        TG3_APE_HOST_BEHAVIOR,
        if ape_host_nophylock() {
            APE_HOST_BEHAV_NO_PHYLOCK
        } else {
            0
        },
    );
    ape_write_at(
        ape,
        TG3_APE_HOST_HEARTBEAT_INT_MS,
        APE_HOST_HEARTBEAT_INT_DISABLE,
    );
    ape_write_at(ape, TG3_APE_HOST_DRVR_STATE, TG3_APE_HOST_DRVR_STATE_START);
    let ev =
        APE_EVENT_STATUS_STATE_START | APE_EVENT_STATUS_DRIVER_EVNT | APE_EVENT_STATUS_STATE_CHNGE;
    ape_send_event_at(ape, ev)
}

/// Linux `tg3_ape_send_event`: skip if APE FW not ready; wait EVENT_PENDING clear.
#[cfg(feature = "uefi-bin")]
unsafe fn ape_send_event_at(ape: ApeCtx, event: u32) -> bool {
    if !ape_fw_ready(
        ape_read_at(ape, TG3_APE_SEG_SIG),
        ape_read_at(ape, TG3_APE_FW_STATUS),
    ) {
        return false;
    }
    let bit = ape_lock_req_bit(TG3_APE_LOCK_MEM, ape.pci_fn);
    let req = ape_per_lock_req(TG3_APE_LOCK_MEM);
    let gnt = ape_per_lock_grant(TG3_APE_LOCK_MEM);
    let mut locked = false;
    for _ in 0..2000 {
        ape_write_at(ape, req, bit);
        if ape_read_at(ape, gnt) == bit {
            if ape_read_at(ape, TG3_APE_EVENT_STATUS) & APE_EVENT_STATUS_EVENT_PENDING == 0 {
                locked = true;
                break;
            }
            ape_write_at(ape, gnt, bit);
        }
        tsc_spin_us(10);
    }
    if !locked {
        return false;
    }
    ape_write_at(
        ape,
        TG3_APE_EVENT_STATUS,
        event | APE_EVENT_STATUS_EVENT_PENDING,
    );
    ape_write_at(ape, gnt, bit);
    ape_write_at(ape, TG3_APE_EVENT, APE_EVENT_1);
    true
}

#[cfg(feature = "uefi-bin")]
unsafe fn read_mac(mmio: u64) -> [u8; 6] {
    let hi = mmio_read(mmio, MAC_ADDR_0_HIGH);
    let lo = mmio_read(mmio, MAC_ADDR_0_LOW);
    [
        (hi >> 8) as u8,
        hi as u8,
        (lo >> 24) as u8,
        (lo >> 16) as u8,
        (lo >> 8) as u8,
        lo as u8,
    ]
}

unsafe fn rx_one(n: &mut NicState, dma: &mut DmaArena, out: &mut [u8]) -> Option<usize> {
    kick_hostcc(n.mmio);
    let hw_prod = core::ptr::read_volatile(core::ptr::addr_of!(dma.status.idx[0].rx_producer));
    if !rx_return_pending(hw_prod, n.rx_rcb_ptr) {
        return None;
    }
    let i = ring_idx(n.rx_rcb_ptr) as usize;
    let idx_len = core::ptr::read_volatile(core::ptr::addr_of!(dma.rx_rcb[i].idx_len));
    let flags = core::ptr::read_volatile(core::ptr::addr_of!(dma.rx_rcb[i].type_flags));
    let err = core::ptr::read_volatile(core::ptr::addr_of!(dma.rx_rcb[i].err_vlan));
    let opaque = core::ptr::read_volatile(core::ptr::addr_of!(dma.rx_rcb[i].opaque));
    n.rx_rcb_ptr = ring_idx(n.rx_rcb_ptr.wrapping_add(1));
    mailbox_write(n.mmio, MAILBOX_RCVRET_CON_IDX_0, u32::from(n.rx_rcb_ptr));
    let Some(ncopy) = rx_bd_packet_len(idx_len, flags, err) else {
        RX_DROP.fetch_add(1, Ordering::Relaxed);
        n.rx_std_prod = ring_idx(n.rx_std_prod.wrapping_add(1));
        mailbox_write(n.mmio, MAILBOX_RCV_STD_PROD_IDX, u32::from(n.rx_std_prod));
        return None;
    };
    let std = ring_idx((opaque & 0xFFFF) as u16) as usize;
    let ncopy = ncopy.min(out.len()).min(PKT);
    core::ptr::copy_nonoverlapping(dma.rx_buf[std].as_ptr(), out.as_mut_ptr(), ncopy);
    n.rx_std_prod = ring_idx(n.rx_std_prod.wrapping_add(1));
    mailbox_write(n.mmio, MAILBOX_RCV_STD_PROD_IDX, u32::from(n.rx_std_prod));
    RX_OK.fetch_add(1, Ordering::Relaxed);
    #[cfg(feature = "uefi-bin")]
    dump_first_rx(&out[..ncopy], (idx_len & 0xffff) as u16, n.mac);
    Some(ncopy)
}

unsafe fn tx_one(n: &mut NicState, dma: &mut DmaArena, frame: &[u8]) -> bool {
    let hw_cons = core::ptr::read_volatile(core::ptr::addr_of!(dma.status.idx[0].tx_consumer));
    n.tx_cons = ring_idx(hw_cons);
    let prod = ring_idx(n.tx_prod);
    let cons = n.tx_cons;
    if ring_idx(prod.wrapping_add(1)) == cons {
        kick_hostcc(n.mmio);
        let hw_cons =
            core::ptr::read_volatile(core::ptr::addr_of!(dma.status.idx[0].tx_consumer));
        n.tx_cons = ring_idx(hw_cons);
        if ring_idx(prod.wrapping_add(1)) == n.tx_cons {
            return false;
        }
    }
    let len = frame.len().min(PKT).min(FRAME_MAX);
    if len == 0 {
        return false;
    }
    let i = prod as usize;
    core::ptr::copy_nonoverlapping(frame.as_ptr(), dma.tx_buf[i].as_mut_ptr(), len);
    #[cfg(feature = "uefi-bin")]
    {
        dump_first_tx(&frame[..len], n.mac);
        note_spa_tcp_reset(&frame[..len]);
    }
    let addr = dma.tx_buf[i].as_ptr() as u64;
    core::ptr::write_volatile(
        core::ptr::addr_of_mut!(dma.tx[i].addr_hi),
        (addr >> 32) as u32,
    );
    core::ptr::write_volatile(core::ptr::addr_of_mut!(dma.tx[i].addr_lo), addr as u32);
    core::ptr::write_volatile(core::ptr::addr_of_mut!(dma.tx[i].vlan_tag), 0);
    core::sync::atomic::fence(Ordering::SeqCst);
    core::ptr::write_volatile(
        core::ptr::addr_of_mut!(dma.tx[i].len_flags),
        (len as u32) << TXD_LEN_SHIFT | TXD_FLAG_END,
    );
    n.tx_prod = ring_idx(prod.wrapping_add(1));
    mailbox_write(n.mmio, MAILBOX_SNDHOST_PROD_IDX_0, u32::from(n.tx_prod));
    true
}

unsafe fn mailbox_write(mmio: u64, base: u32, val: u32) {
    mmio_write(mmio, base + TG3_64BIT_REG_LOW, val);
}

#[cfg(feature = "uefi-bin")]
fn sram_write(bus: u8, dev: u8, func: u8, off: u32, val: u32) {
    pci_write32(bus, dev, func, TG3PCI_MEM_WIN_BASE_ADDR, off);
    pci_write32(bus, dev, func, TG3PCI_MEM_WIN_DATA, val);
    pci_write32(bus, dev, func, TG3PCI_MEM_WIN_BASE_ADDR, 0);
}

#[cfg(feature = "uefi-bin")]
fn sram_read(bus: u8, dev: u8, func: u8, off: u32) -> u32 {
    pci_write32(bus, dev, func, TG3PCI_MEM_WIN_BASE_ADDR, off);
    let v = pci_read32(bus, dev, func, TG3PCI_MEM_WIN_DATA);
    pci_write32(bus, dev, func, TG3PCI_MEM_WIN_BASE_ADDR, 0);
    v
}

#[inline]
unsafe fn mmio_read(base: u64, off: u32) -> u32 {
    // SAFETY: `base` is the firmware-assigned BCM5720 BAR0; `off` is a tg3 register.
    // KANI-TARGET: mocked RX BD parse only.
    core::ptr::read_volatile((base + u64::from(off)) as *const u32)
}

#[inline]
unsafe fn mmio_write(base: u64, off: u32, val: u32) {
    // SAFETY: `base` is the firmware-assigned BCM5720 BAR0; `off` is a tg3 register.
    // KANI-TARGET: mocked RX BD parse only.
    core::ptr::write_volatile((base + u64::from(off)) as *mut u32, val);
}

#[inline]
unsafe fn mmio_write64(base: u64, off: u32, val: u64) {
    mmio_write(base, off, (val >> 32) as u32);
    mmio_write(base, off + 4, val as u32);
}

#[cfg(feature = "uefi-bin")]
unsafe fn wait_bits(mmio: u64, reg: u32, bits: u32, tries: u32) -> bool {
    for _ in 0..tries {
        if mmio_read(mmio, reg) & bits == bits {
            return true;
        }
        tsc_spin_ms(1);
    }
    false
}

#[cfg(feature = "uefi-bin")]
unsafe fn wait_eq(mmio: u64, reg: u32, want: u32, tries: u32) -> bool {
    for _ in 0..tries {
        if mmio_read(mmio, reg) == want {
            return true;
        }
        tsc_spin_ms(1);
    }
    false
}

#[cfg(feature = "uefi-bin")]
fn tsc_spin_us(us: u32) {
    let ticks = (us as u64).saturating_mul(2_100);
    let start = crate::arch::cpu::rdtsc();
    while crate::arch::cpu::rdtsc().wrapping_sub(start) < ticks {
        core::hint::spin_loop();
    }
}

#[cfg(feature = "uefi-bin")]
fn tsc_spin_ms(ms: u32) {
    tsc_spin_us(ms.saturating_mul(1000));
}

#[cfg(feature = "uefi-bin")]
fn serial_step(s: &str) {
    crate::boot::serial::write_str(s);
}

#[cfg(feature = "uefi-bin")]
fn write_mac(mac: [u8; 6]) {
    for (i, b) in mac.iter().enumerate() {
        if i > 0 {
            crate::boot::serial::write_byte(b':');
        }
        write_hex_u8(*b);
    }
}

#[cfg(feature = "uefi-bin")]
fn write_hex_u8(b: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    crate::boot::serial::write_byte(HEX[(b >> 4) as usize]);
    crate::boot::serial::write_byte(HEX[(b & 0xf) as usize]);
}

#[cfg(feature = "uefi-bin")]
fn write_hex_u16(n: u16) {
    write_hex_u8((n >> 8) as u8);
    write_hex_u8(n as u8);
}

#[cfg(feature = "uefi-bin")]
fn write_u16_dec(n: u16) {
    if n == 0 {
        crate::boot::serial::write_byte(b'0');
        return;
    }
    let mut buf = [0u8; 5];
    let mut i = 5;
    let mut v = n;
    while v > 0 {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    for b in &buf[i..] {
        crate::boot::serial::write_byte(*b);
    }
}

/// First few RX frames: dest kind + ethertype + lengths (COM2 endian check).
/// After that window, still dump ARP and dest=us (Mac curl after LAN noise).
#[cfg(feature = "uefi-bin")]
fn dump_first_rx(frame: &[u8], hw_len: u16, station: [u8; 6]) {
    let left = RX_DUMP_LEFT.load(Ordering::Relaxed);
    let interesting = rx_dump_is_interesting(frame, station);
    if left > 0 {
        RX_DUMP_LEFT.store(left.saturating_sub(1), Ordering::Relaxed);
    } else if interesting {
        let ileft = RX_INTERESTING_LEFT.load(Ordering::Relaxed);
        if ileft == 0 {
            return;
        }
        RX_INTERESTING_LEFT.store(ileft.saturating_sub(1), Ordering::Relaxed);
    } else {
        return;
    }
    serial_step("boot: HOST-NIC BCM5720 rx to=");
    match eth_header_view(frame) {
        Some((dst, src, etype)) => {
            serial_step(eth_dst_kind(dst, station));
            serial_step(" etype=");
            write_hex_u16(etype);
            serial_step(" hw=");
            write_u16_dec(hw_len);
            serial_step(" n=");
            write_u16_dec(frame.len() as u16);
            serial_step(" dst=");
            write_mac(dst);
            serial_step(" src=");
            write_mac(src);
        }
        None => {
            serial_step("short n=");
            write_u16_dec(frame.len() as u16);
        }
    }
    crate::boot::serial::write_byte(b'\n');
}

/// A TCP reset for the standing port. Four lines, then stop.
#[cfg(feature = "uefi-bin")]
fn note_spa_tcp_reset(frame: &[u8]) {
    use core::sync::atomic::{AtomicU8, Ordering};
    let Some((sport, dport)) = crate::mgmt::host_nic::tcp_reset_ports(frame) else {
        return;
    };
    if sport != crate::mgmt::http::MGMT_HTTP_DEFAULT_PORT
        && dport != crate::mgmt::http::MGMT_HTTP_DEFAULT_PORT
    {
        return;
    }
    static LEFT: AtomicU8 = AtomicU8::new(4);
    if LEFT.load(Ordering::Relaxed) == 0 {
        return;
    }
    LEFT.fetch_sub(1, Ordering::Relaxed);
    crate::boot::serial::write_str_nowait("boot: HOST-NIC TCP rst sport=");
    write_u16_dec_nowait(sport);
    crate::boot::serial::write_str_nowait(" dport=");
    write_u16_dec_nowait(dport);
    crate::boot::serial::write_byte_nowait(b'\n');
}

#[cfg(feature = "uefi-bin")]
fn write_u16_dec_nowait(mut n: u16) {
    let mut buf = [0u8; 5];
    let mut i = 5;
    if n == 0 {
        crate::boot::serial::write_byte_nowait(b'0');
        return;
    }
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    for b in &buf[i..] {
        crate::boot::serial::write_byte_nowait(*b);
    }
}

/// First few TX frames so COM2 shows ARP replies / SYN-ACK after listen.
#[cfg(feature = "uefi-bin")]
fn dump_first_tx(frame: &[u8], station: [u8; 6]) {
    let left = TX_DUMP_LEFT.load(Ordering::Relaxed);
    if left == 0 {
        return;
    }
    TX_DUMP_LEFT.store(left.saturating_sub(1), Ordering::Relaxed);
    serial_step("boot: HOST-NIC BCM5720 tx to=");
    match eth_header_view(frame) {
        Some((dst, src, etype)) => {
            serial_step(eth_dst_kind(dst, station));
            serial_step(" etype=");
            write_hex_u16(etype);
            serial_step(" n=");
            write_u16_dec(frame.len() as u16);
            serial_step(" dst=");
            write_mac(dst);
            serial_step(" src=");
            write_mac(src);
        }
        None => {
            serial_step("short n=");
            write_u16_dec(frame.len() as u16);
        }
    }
    crate::boot::serial::write_byte(b'\n');
}

#[cfg(feature = "uefi-bin")]
fn write_hex_u32(n: u32) {
    write_hex_u8((n >> 24) as u8);
    write_hex_u8((n >> 16) as u8);
    write_hex_u8((n >> 8) as u8);
    write_hex_u8(n as u8);
}

const _: () = assert!(core::mem::size_of::<HwStatus>() == TG3_HW_STATUS_SIZE);
const _: () = assert!(core::mem::size_of::<RxBd>() == 32);
const _: () = assert!(core::mem::size_of::<TxBd>() == 16);
const _: () = assert!(RING != 0 && RING & (RING - 1) == 0);

#[cfg(test)]
#[path = "bcm5720_mmio_test.rs"]
mod bcm5720_mmio_test;
