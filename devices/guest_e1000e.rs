//! Virtual PCIe Intel 82574L (`e1000e`) for Windows inbox `e1i*` / `e1r`.
//!
//! Pillar: [Z] [D]
//! Proven Core: **outside** (ADR-002 / ADR-026)
//! VERIFICATION: L1 (host tests)
//!
//! Linux guests keep `enabled() == false`. PCI `00:07.0` and both BARs stay
//! absent until a Windows guest opts in. virtio-net `00:05.0` is unchanged.

use crate::guest::slot::{self, PerGuest, PerGuestCell, MAX_GUESTS};
use crate::per_guest;
use crate::per_guest_cell;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

pub const GUEST_E1000E_PCI_DEV: u8 = 7;
pub const GUEST_E1000E_PCI_FN: u8 = 0;
pub const GUEST_E1000E_VENDOR: u16 = 0x8086;
pub const GUEST_E1000E_DEVICE: u16 = 0x10D3;
pub const GUEST_E1000E_BAR0_DEFAULT: u64 = 0xFE02_0000;
pub const GUEST_E1000E_BAR0_SIZE: u64 = 0x2_0000;
pub const GUEST_E1000E_BAR0_MASK: u32 = 0xFFFE_0000;
pub const GUEST_E1000E_BAR3_DEFAULT: u64 = 0xFE04_0000;
pub const GUEST_E1000E_BAR3_SIZE: u64 = 0x4000;
pub const GUEST_E1000E_BAR3_MASK: u32 = 0xFFFF_C000;

const PCI_CMD_MASK: u16 = 0x0002 | 0x0004 | 0x0400;
const MSIX_EN: u16 = 1 << 15;
const MSIX_FM: u16 = 1 << 14;
const ICR_TXDW: u32 = 1 << 0;
const ICR_LSC: u32 = 1 << 2;
const ICR_RXT0: u32 = 1 << 7;
const ICR_RXQ0: u32 = 1 << 20;
const ICR_RXQ1: u32 = 1 << 21;
const ICR_TXQ0: u32 = 1 << 22;
const ICR_TXQ1: u32 = 1 << 23;
const ICR_OTHER: u32 = 1 << 24;
const ICR_INT_ASSERTED: u32 = 1 << 31;
const CTRL_EXT_EIAME: u32 = 1 << 24;
const EIAC_MASK: u32 = ICR_RXQ0 | ICR_RXQ1 | ICR_TXQ0 | ICR_TXQ1 | ICR_OTHER;
const ICR_QUEUE: u32 = ICR_RXT0 | ICR_RXQ0 | ICR_RXQ1 | ICR_TXDW | ICR_TXQ0 | ICR_TXQ1;
const TX_MAX: usize = 1514;
const TX_TSO_MAX: usize = 65536 + 256;
const MSIX_N: usize = 5;

static ENABLED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static E1000E_RESET_GEN: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static E1000E_TX_IN_FLIGHT: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static E1000E_TX_RECHECK: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static MAC_CACHED: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static E1000E_LOCK: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static B13D16_MSIX_WR_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static B13D16_MSIX_FIRE_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static B13D16_BAR0_UNK_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static B13D16_TX_FIRST: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static B13D16_RX_FIRST: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static B13D16_RSS_FIRST: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
#[cfg(test)]
static RXQ0_FRAMES: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
#[cfg(test)]
static RXQ1_FRAMES: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static B13D20_SW_RST_N: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
const ZERO_PAD: [u8; 60] = [0; 60];
static CARRIER_DIRTY: [AtomicBool; MAX_GUESTS] = [const { AtomicBool::new(false) }; MAX_GUESTS];
static STATE: PerGuestCell<E1000e> = per_guest_cell!(E1000e::empty());
static TX_BUF: PerGuestCell<[TxBuf; 2]> =
    per_guest_cell!([TxBuf([0; TX_TSO_MAX]), TxBuf([0; TX_TSO_MAX])]);
static TX_FRAMES: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static TX_TSO_SEGS: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static TX_HELD: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static RX_FRAMES: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static RX_DROPPED_FULL: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static MSIX_FIRES: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));

struct TxBuf([u8; TX_TSO_MAX]);

#[cfg(test)]
pub(super) static TEST_TX_LEN: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
pub(super) static TEST_TX_FRAME: PerGuestCell<TxCap> = per_guest_cell!(TxCap([0; 2048]));
#[cfg(test)]
struct TxCap([u8; 2048]);
#[cfg(test)]
const TEST_TX_FRAME_CAP: usize = 8;
#[cfg(test)]
pub(super) static TEST_TX_COUNT: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
pub(super) static TEST_TX_LENS: [core::sync::atomic::AtomicUsize; TEST_TX_FRAME_CAP] = [
    core::sync::atomic::AtomicUsize::new(0),
    core::sync::atomic::AtomicUsize::new(0),
    core::sync::atomic::AtomicUsize::new(0),
    core::sync::atomic::AtomicUsize::new(0),
    core::sync::atomic::AtomicUsize::new(0),
    core::sync::atomic::AtomicUsize::new(0),
    core::sync::atomic::AtomicUsize::new(0),
    core::sync::atomic::AtomicUsize::new(0),
];
#[cfg(test)]
pub(super) static TEST_TX_FRAMES: PerGuestCell<TxCapRing> =
    per_guest_cell!(TxCapRing([[0; 2048]; TEST_TX_FRAME_CAP]));
#[cfg(test)]
struct TxCapRing([[u8; 2048]; TEST_TX_FRAME_CAP]);
#[cfg(test)]
pub(super) static TEST_BUMP_GEN_DURING_TX: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
pub(super) static TEST_BUMP_RESET_DURING_TX: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
pub(super) static TEST_RESET_REARM_TDT: core::sync::atomic::AtomicU32 =
    core::sync::atomic::AtomicU32::new(0);
#[cfg(test)]
pub(super) static TEST_TX_HOLD_ONCE: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
pub(super) static TEST_TX_HOLD_REM: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);

#[derive(Clone, Copy)]
struct MsixEnt {
    addr: u64,
    data: u32,
    masked: bool,
}

#[derive(Clone, Copy, Default)]
struct TxCtx {
    ipcss: u8,
    ipcso: u8,
    ipcse: u16,
    tucss: u8,
    tucso: u8,
    tucse: u16,
    is_tcp: bool,
    is_ip: bool,
    hdrlen: u8,
    mss: u16,
}

#[derive(Clone, Copy)]
struct TxQueue {
    tdba: u64,
    tdlen: u32,
    tdh: u32,
    tdt: u32,
    tdwbal: u32,
    tdwbah: u32,
    tidv: u32,
    txdctl: u32,
    tadv: u32,
    tarc: u32,
    tx_ctx: TxCtx,
    tx_len: usize,
    tx_ixsm: bool,
    tx_txsm: bool,
    tx_tse: bool,
}

impl TxQueue {
    const fn empty() -> Self {
        Self {
            tdba: 0,
            tdlen: 0,
            tdh: 0,
            tdt: 0,
            tdwbal: 0,
            tdwbah: 0,
            tidv: 0,
            txdctl: 0,
            tadv: 0,
            tarc: 0,
            tx_ctx: TxCtx {
                ipcss: 0,
                ipcso: 0,
                ipcse: 0,
                tucss: 0,
                tucso: 0,
                tucse: 0,
                is_tcp: false,
                is_ip: false,
                hdrlen: 0,
                mss: 0,
            },
            tx_len: 0,
            tx_ixsm: false,
            tx_txsm: false,
            tx_tse: false,
        }
    }
}

#[derive(Clone, Copy)]
struct RxQueue {
    rdba: u64,
    rdlen: u32,
    rdh: u32,
    rdt: u32,
    rdtr: u32,
    rxdctl: u32,
    radv: u32,
}

impl RxQueue {
    const fn empty() -> Self {
        Self {
            rdba: 0,
            rdlen: 0,
            rdh: 0,
            rdt: 0,
            rdtr: 0,
            rxdctl: 0,
            radv: 0,
        }
    }

    fn configured(self) -> bool {
        self.rdba != 0 && self.rdlen >= 16
    }
}

#[derive(Clone, Copy)]
struct E1000e {
    pci_addr: u32,
    pci_cmd: u16,
    bar0: u32,
    bar3: u32,
    bar0_probing: bool,
    bar3_probing: bool,
    irq_line: u8,
    pmcsr: u16,
    msix_ctrl: u16,
    msix: [MsixEnt; MSIX_N],
    pba: u8,
    devctl: u16,
    lnkctl: u16,
    intx: bool,
    ctrl: u32,
    ctrl_ext: u32,
    eerd: u32,
    mdic: u32,
    icr: u32,
    itr: u32,
    ims: u32,
    iam: u32,
    eiac: u32,
    ivar: u32,
    eitr: [u32; 5],
    ledctl: u32,
    manc: u32,
    gcr_ext: u32,
    rctl: u32,
    tctl: u32,
    tipg: u32,
    rxcsum: u32,
    rfctl: u32,
    rxq: [RxQueue; 2],
    txq: [TxQueue; 2],
    mrqc: u32,
    reta: [u32; 32],
    rssrk: [u32; 10],
    vet: u32,
    ait: u32,
    ert: u32,
    wuc: u32,
    wufc: u32,
    fcal: u32,
    fcah: u32,
    fct: u32,
    fcttv: u32,
    fcrtl: u32,
    fcrth: u32,
    ral: [u32; 16],
    rah: [u32; 16],
    mta: [u32; 128],
    eeprom: [u16; 64],
    phy: [u16; 32],
    extcnf: u32,
    swsm: u32,
    pba_reg: u32,
    gprc: u32,
    gptc: u32,
    gorcl: u32,
    gotcl: u32,
}

impl E1000e {
    const fn empty() -> Self {
        Self {
            pci_addr: 0,
            pci_cmd: 0,
            bar0: GUEST_E1000E_BAR0_DEFAULT as u32,
            bar3: GUEST_E1000E_BAR3_DEFAULT as u32,
            bar0_probing: false,
            bar3_probing: false,
            irq_line: crate::devices::guest_irq::E1000E_GSI,
            pmcsr: 0x0008,
            msix_ctrl: 0,
            msix: [MsixEnt {
                addr: 0,
                data: 0,
                masked: true,
            }; MSIX_N],
            pba: 0,
            devctl: 0,
            lnkctl: 0,
            intx: false,
            ctrl: 0,
            ctrl_ext: 0,
            eerd: 0,
            mdic: 0,
            icr: 0,
            itr: 0,
            ims: 0,
            iam: 0,
            eiac: 0,
            ivar: 0,
            eitr: [0; 5],
            ledctl: 0,
            manc: 0,
            gcr_ext: 0,
            rctl: 0,
            tctl: 0,
            tipg: 0,
            rxcsum: 0,
            rfctl: 0,
            rxq: [RxQueue::empty(); 2],
            txq: [TxQueue::empty(); 2],
            mrqc: 0,
            reta: [0; 32],
            rssrk: [0; 10],
            vet: 0x0000_8100,
            ait: 0,
            ert: 0,
            wuc: 0,
            wufc: 0,
            fcal: 0,
            fcah: 0,
            fct: 0,
            fcttv: 0,
            fcrtl: 0,
            fcrth: 0,
            ral: [0; 16],
            rah: [0; 16],
            mta: [0; 128],
            eeprom: [0; 64],
            phy: [0; 32],
            extcnf: 0,
            swsm: 0,
            pba_reg: 0x0010_0010,
            gprc: 0,
            gptc: 0,
            gorcl: 0,
            gotcl: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IrqBatch {
    pub intx: Option<bool>,
    pub msix: [(u64, u8); MSIX_N],
    pub msix_n: usize,
}

impl IrqBatch {
    fn push_msix(&mut self, addr: u64, vec: u8) {
        if self.msix_n < MSIX_N {
            self.msix[self.msix_n] = (addr, vec);
            self.msix_n += 1;
        }
    }
    fn merge(&mut self, other: IrqBatch) {
        if other.intx.is_some() {
            self.intx = other.intx;
        }
        for i in 0..other.msix_n {
            self.push_msix(other.msix[i].0, other.msix[i].1);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrainOutcome {
    Done,
    Discarded,
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

pub fn enabled_of(slot: usize) -> bool {
    ENABLED.of(slot).load(Ordering::Acquire)
}

fn fallback_mac(slot: usize) -> [u8; 6] {
    [
        0x52,
        0x54,
        0x00,
        0x12,
        0x34,
        0x56u8.wrapping_add(slot as u8),
    ]
}

fn pack_mac(mac: &[u8; 6]) -> u64 {
    let mut v = 0u64;
    for (i, b) in mac.iter().enumerate() {
        v |= u64::from(*b) << (8 * i);
    }
    v
}

fn unpack_mac(v: u64) -> [u8; 6] {
    let mut m = [0u8; 6];
    for i in 0..6 {
        m[i] = (v >> (8 * i)) as u8;
    }
    m
}

fn load_mac(slot: usize) -> [u8; 6] {
    if let Some(p) = crate::mgmt::guest_nic_start::packed_mac_of(slot) {
        unpack_mac(p)
    } else {
        fallback_mac(slot)
    }
}

fn sync_mac_locked(e: &mut E1000e, mac: [u8; 6]) {
    MAC_CACHED.store(pack_mac(&mac), Ordering::Release);
    e.ral[0] = u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]);
    e.rah[0] = u32::from(mac[4]) | (u32::from(mac[5]) << 8) | (1 << 31);
    fill_eeprom(e, mac);
}

fn fill_eeprom(e: &mut E1000e, mac: [u8; 6]) {
    e.eeprom = [0; 64];
    e.eeprom[0] = u16::from_le_bytes([mac[0], mac[1]]);
    e.eeprom[1] = u16::from_le_bytes([mac[2], mac[3]]);
    e.eeprom[2] = u16::from_le_bytes([mac[4], mac[5]]);
    e.eeprom[0x0A] = 0x0402;
    e.eeprom[0x0B] = 0x10D3;
    e.eeprom[0x0C] = 0x8086;
    e.eeprom[0x0D] = 0x10D3;
    e.eeprom[0x0E] = 0x8086;
    e.eeprom[0x12] = 0x4000;
    e.eeprom[0x19] = 0x2400;
    let mut sum = 0u16;
    for w in &e.eeprom[..0x3F] {
        sum = sum.wrapping_add(*w);
    }
    e.eeprom[0x3F] = 0xBABAu16.wrapping_sub(sum);
}

fn phy_reset(e: &mut E1000e) {
    e.phy = [0; 32];
    e.phy[0] = 0x1140;
    e.phy[1] = if carrier_up() { 0x796D } else { 0x7949 };
    e.phy[2] = 0x0141;
    e.phy[3] = 0x0CB1;
    e.phy[4] = 0x01E1;
    e.phy[5] = 0x45E1;
    e.phy[6] = if carrier_up() { 0x0005 } else { 0x0004 };
    e.phy[9] = 0x0200;
    e.phy[10] = 0x3800;
    e.phy[15] = 0x3000;
    e.phy[17] = if carrier_up() { 0xAC00 } else { 0x0000 };
}

fn carrier_up() -> bool {
    crate::mgmt::host_link::guest_carrier()
}

pub fn packed_mac_of(slot: usize) -> Option<u64> {
    if !enabled_of(slot) {
        return None;
    }
    let v = MAC_CACHED.of(slot).load(Ordering::Acquire);
    if v == 0 {
        None
    } else {
        Some(v)
    }
}

pub fn enable() {
    ENABLED.store(true, Ordering::Release);
    let mac = load_mac(slot::current());
    with_e1000e(|e| sync_mac_locked(e, mac));
}

fn bump_reset_gen() {
    E1000E_RESET_GEN.fetch_add(1, Ordering::AcqRel);
}

fn with_e1000e<R>(f: impl FnOnce(&mut E1000e) -> R) -> R {
    while E1000E_LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: E1000E_LOCK held; this slot's cell is exclusive.
    // KANI-TARGET: guest e1000e mutex (outside Proven Core).
    let out = unsafe { f(&mut *STATE.p()) };
    E1000E_LOCK.store(false, Ordering::Release);
    out
}

fn apply_irq(batch: IrqBatch) {
    match batch.intx {
        Some(true) => crate::devices::guest_irq::raise_e1000e(),
        Some(false) => crate::devices::guest_irq::lower_e1000e(),
        None => {}
    }
    for i in 0..batch.msix_n {
        let (addr, vec) = batch.msix[i];
        crate::devices::lapic_virt::latch_irr_msi(addr, vec);
    }
}

fn write_u16_cfg(reg: &mut u16, reg_off: u8, off: u8, size: u8, val: u32) -> bool {
    let mut hit = false;
    let mut i = 0u8;
    while i < size {
        let byte_off = off.saturating_add(i);
        let byte = ((val >> (8 * u32::from(i))) & 0xFF) as u8;
        if byte_off == reg_off {
            *reg = (*reg & 0xFF00) | u16::from(byte);
            hit = true;
        } else if byte_off == reg_off.saturating_add(1) {
            *reg = (*reg & 0x00FF) | (u16::from(byte) << 8);
            hit = true;
        }
        i += 1;
    }
    hit
}

fn tx_buf_mut(q: usize) -> &'static mut [u8] {
    // SAFETY: this slot's per-queue TX assembly buffer; drain_tx is serialized.
    unsafe { &mut (*TX_BUF.p())[q].0 }
}

pub fn note_carrier_change() {
    for s in 0..MAX_GUESTS {
        CARRIER_DIRTY[s].store(true, Ordering::Release);
    }
}

/// True when a carrier change is waiting for `slot`. Atomic only.
pub fn carrier_dirty_pending(slot: usize) -> bool {
    slot < MAX_GUESTS && CARRIER_DIRTY[slot].load(Ordering::Acquire)
}

pub fn apply_carrier_dirty() {
    let cur = slot::current();
    if cur >= MAX_GUESTS || !enabled() {
        return;
    }
    if !CARRIER_DIRTY[cur].swap(false, Ordering::AcqRel) {
        return;
    }
    let batch = with_e1000e(|e| {
        e.phy[1] = if carrier_up() { 0x796D } else { 0x7949 };
        e.phy[6] = if carrier_up() { 0x0005 } else { 0x0004 };
        e.phy[17] = if carrier_up() { 0xAC00 } else { 0x0000 };
        e.icr |= ICR_LSC;
        eval_irq(e)
    });
    apply_irq(batch);
}

/// Stop / fresh slot: drop the opt-in and the controller.
pub fn reset() {
    ENABLED.store(false, Ordering::Release);
    reset_runtime();
}

/// Keep [`ENABLED`]. Restore BAR, rings, MSI-X, and INTx.
pub fn reset_runtime() {
    bump_reset_gen();
    let slot = slot::current();
    let mac = load_mac(slot);
    with_e1000e(|e| {
        let addr = e.pci_addr;
        *e = E1000e::empty();
        e.pci_addr = addr;
        phy_reset(e);
        sync_mac_locked(e, mac);
    });
    if slot < MAX_GUESTS {
        CARRIER_DIRTY[slot].store(false, Ordering::Release);
    }
    E1000E_TX_RECHECK.store(false, Ordering::Release);
    reset_b13d16_trace();
    reset_stats();
    #[cfg(test)]
    {
        TEST_TX_COUNT.store(0, Ordering::Release);
        TEST_TX_LEN.store(0, Ordering::Release);
        TEST_TX_HOLD_ONCE.store(false, Ordering::Release);
        TEST_TX_HOLD_REM.store(0, Ordering::Release);
    }
    crate::devices::guest_virtio_net::stage_clear_slot(slot);
    crate::devices::guest_irq::lower_e1000e();
}

fn reset_stats() {
    TX_FRAMES.store(0, Ordering::Relaxed);
    TX_TSO_SEGS.store(0, Ordering::Relaxed);
    TX_HELD.store(0, Ordering::Relaxed);
    RX_FRAMES.store(0, Ordering::Relaxed);
    RX_DROPPED_FULL.store(0, Ordering::Relaxed);
    MSIX_FIRES.store(0, Ordering::Relaxed);
}

/// Lock-free TX/RX/MSI-X counters for the Windows X-Ray.
pub fn stats_snapshot() -> (u64, u64, u64, u64, u64, u64) {
    (
        TX_FRAMES.load(Ordering::Relaxed),
        TX_TSO_SEGS.load(Ordering::Relaxed),
        TX_HELD.load(Ordering::Relaxed),
        RX_FRAMES.load(Ordering::Relaxed),
        RX_DROPPED_FULL.load(Ordering::Relaxed),
        MSIX_FIRES.load(Ordering::Relaxed),
    )
}

fn reset_b13d16_trace() {
    B13D16_MSIX_WR_N.store(0, Ordering::Release);
    B13D16_MSIX_FIRE_N.store(0, Ordering::Release);
    B13D16_BAR0_UNK_N.store(0, Ordering::Release);
    B13D16_TX_FIRST.store(false, Ordering::Release);
    B13D16_RX_FIRST.store(false, Ordering::Release);
    B13D16_RSS_FIRST.store(false, Ordering::Release);
    #[cfg(test)]
    {
        RXQ0_FRAMES.store(0, Ordering::Release);
        RXQ1_FRAMES.store(0, Ordering::Release);
    }
    B13D20_SW_RST_N.store(0, Ordering::Release);
}

#[derive(Clone, Copy)]
struct B13d20SwRst {
    tdh: u32,
    tdt: u32,
    rdh: u32,
    rdt: u32,
    tdh1: u32,
    tdt1: u32,
    rdh1: u32,
    rdt1: u32,
    icr: u32,
    ims: u32,
    iam: u32,
    eiac: u32,
    ctrl_ext: u32,
}

fn b13d20_dec(mut v: u32) {
    if v == 0 {
        crate::boot::serial::write_byte_nowait(b'0');
        return;
    }
    let mut buf = [0u8; 10];
    let mut n = 0usize;
    while v > 0 {
        buf[n] = b'0' + (v % 10) as u8;
        v /= 10;
        n += 1;
    }
    while n > 0 {
        n -= 1;
        crate::boot::serial::write_byte_nowait(buf[n]);
    }
}

fn b13d20_note_sw_rst(s: B13d20SwRst) {
    if !b13d16_win_trace() {
        return;
    }
    let n = B13D20_SW_RST_N.fetch_add(1, Ordering::AcqRel);
    if n >= 8 {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B13-D20 win e1000e sw_rst n=");
    b13d20_dec(n);
    crate::boot::serial::write_str_nowait(" tdh=");
    b13d20_dec(s.tdh);
    crate::boot::serial::write_str_nowait(" tdt=");
    b13d20_dec(s.tdt);
    crate::boot::serial::write_str_nowait(" rdh=");
    b13d20_dec(s.rdh);
    crate::boot::serial::write_str_nowait(" rdt=");
    b13d20_dec(s.rdt);
    crate::boot::serial::write_str_nowait(" tdh1=");
    b13d20_dec(s.tdh1);
    crate::boot::serial::write_str_nowait(" tdt1=");
    b13d20_dec(s.tdt1);
    crate::boot::serial::write_str_nowait(" rdh1=");
    b13d20_dec(s.rdh1);
    crate::boot::serial::write_str_nowait(" rdt1=");
    b13d20_dec(s.rdt1);
    crate::boot::serial::write_str_nowait(" icr=0x");
    b13d16_hex(u64::from(s.icr), 8);
    crate::boot::serial::write_str_nowait(" ims=0x");
    b13d16_hex(u64::from(s.ims), 8);
    crate::boot::serial::write_str_nowait(" iam=0x");
    b13d16_hex(u64::from(s.iam), 8);
    crate::boot::serial::write_str_nowait(" eiac=0x");
    b13d16_hex(u64::from(s.eiac), 8);
    crate::boot::serial::write_str_nowait(" cext=0x");
    b13d16_hex(u64::from(s.ctrl_ext), 8);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn b13d16_win_trace() -> bool {
    crate::devices::guest_hyperv::windows_post_ebs()
}

fn b13d16_hex(v: u64, digits: u32) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut shift = digits.saturating_mul(4);
    while shift > 0 {
        shift -= 4;
        let nibble = ((v >> shift) & 0xf) as usize;
        crate::boot::serial::write_byte_nowait(HEX[nibble]);
    }
}

fn b13d16_note_msix_wr(off: u32, size: u8, val: u128, entry: MsixEnt) {
    if !b13d16_win_trace() {
        return;
    }
    let seen = B13D16_MSIX_WR_N.fetch_add(1, Ordering::AcqRel);
    if seen >= 16 {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B13-D16 win e1000e msix wr off=0x");
    b13d16_hex(u64::from(off), 4);
    crate::boot::serial::write_str_nowait(" sz=");
    if size >= 10 {
        crate::boot::serial::write_byte_nowait(b'0' + size / 10);
    }
    crate::boot::serial::write_byte_nowait(b'0' + size % 10);
    crate::boot::serial::write_str_nowait(" val=0x");
    b13d16_hex(val as u64, 16);
    crate::boot::serial::write_str_nowait(" mask=");
    crate::boot::serial::write_byte_nowait(if entry.masked { b'1' } else { b'0' });
    crate::boot::serial::write_str_nowait(" addr=0x");
    b13d16_hex(entry.addr, 16);
    crate::boot::serial::write_str_nowait(" data=0x");
    b13d16_hex(u64::from(entry.data), 8);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn b13d16_note_msix_fire(e: &E1000e, iv: u8, sent: bool) {
    if !b13d16_win_trace() {
        return;
    }
    let seen = B13D16_MSIX_FIRE_N.fetch_add(1, Ordering::AcqRel);
    if seen >= 16 {
        return;
    }
    let i = iv as usize;
    let (mask, addr, data) = if i < MSIX_N {
        (e.msix[i].masked, e.msix[i].addr, e.msix[i].data)
    } else {
        (true, 0, 0)
    };
    crate::boot::serial::write_str_nowait("boot: B13-D16 win e1000e msix fire iv=");
    b13d16_hex(u64::from(iv), 1);
    crate::boot::serial::write_str_nowait(" ctrl=0x");
    b13d16_hex(u64::from(e.msix_ctrl), 4);
    crate::boot::serial::write_str_nowait(" mask=");
    crate::boot::serial::write_byte_nowait(if mask { b'1' } else { b'0' });
    crate::boot::serial::write_str_nowait(" addr=0x");
    b13d16_hex(addr, 16);
    crate::boot::serial::write_str_nowait(" data=0x");
    b13d16_hex(u64::from(data), 8);
    crate::boot::serial::write_str_nowait(" sent=");
    crate::boot::serial::write_byte_nowait(if sent { b'1' } else { b'0' });
    crate::boot::serial::write_str_nowait(" icr=0x");
    b13d16_hex(u64::from(e.icr), 8);
    crate::boot::serial::write_str_nowait(" ims=0x");
    b13d16_hex(u64::from(e.ims), 8);
    crate::boot::serial::write_str_nowait(" eiac=0x");
    b13d16_hex(u64::from(e.eiac), 8);
    crate::boot::serial::write_str_nowait(" ivar=0x");
    b13d16_hex(u64::from(e.ivar), 8);
    crate::boot::serial::write_str_nowait(" cext=0x");
    b13d16_hex(u64::from(e.ctrl_ext), 8);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn b13d16_note_tx_first(len: usize, tctl: u32) {
    if !b13d16_win_trace() {
        return;
    }
    if B13D16_TX_FIRST.swap(true, Ordering::AcqRel) {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B13-D16 win e1000e tx first len=");
    b13d16_hex(len as u64, 4);
    crate::boot::serial::write_str_nowait(" tctl=0x");
    b13d16_hex(u64::from(tctl), 8);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn b13d16_note_rx_first(len: usize, rctl: u32) {
    if !b13d16_win_trace() {
        return;
    }
    if B13D16_RX_FIRST.swap(true, Ordering::AcqRel) {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B13-D16 win e1000e rx first len=");
    b13d16_hex(len as u64, 4);
    crate::boot::serial::write_str_nowait(" rctl=0x");
    b13d16_hex(u64::from(rctl), 8);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn b13d16_note_rss(mrqc: u32, reta0_word: u32, ivar: u32, rss_type: u8, q: usize, cpu_idx: u8) {
    if !b13d16_win_trace() {
        return;
    }
    if B13D16_RSS_FIRST.swap(true, Ordering::AcqRel) {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B13-D16 win e1000e rss mrqc=0x");
    b13d16_hex(u64::from(mrqc), 8);
    crate::boot::serial::write_str_nowait(" reta0=0x");
    b13d16_hex(u64::from(reta0_word), 8);
    crate::boot::serial::write_str_nowait(" ivar=0x");
    b13d16_hex(u64::from(ivar), 8);
    crate::boot::serial::write_str_nowait(" type=");
    b13d16_hex(u64::from(rss_type), 1);
    crate::boot::serial::write_str_nowait(" q=");
    crate::boot::serial::write_byte_nowait(if q == 0 { b'0' } else { b'1' });
    crate::boot::serial::write_str_nowait(" cpu=");
    b13d16_hex(u64::from(cpu_idx), 2);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn rss_key(e: &E1000e) -> [u8; 40] {
    let mut key = [0u8; 40];
    for i in 0..10 {
        key[i * 4..i * 4 + 4].copy_from_slice(&e.rssrk[i].to_le_bytes());
    }
    key
}

fn toeplitz(key: &[u8; 40], input: &[u8]) -> u32 {
    let mut hash = 0u32;
    let mut k = u32::from_be_bytes([key[0], key[1], key[2], key[3]]);
    let mut key_bit = 32usize;
    for &byte in input {
        for bit in (0..8).rev() {
            if byte & (1 << bit) != 0 {
                hash ^= k;
            }
            let next = if key_bit < 320 {
                (key[key_bit / 8] >> (7 - (key_bit % 8))) & 1
            } else {
                0
            };
            k = (k << 1) | u32::from(next);
            key_bit += 1;
        }
    }
    hash
}

fn rss_classify(e: &E1000e, eth: &[u8]) -> (u8, u32) {
    if eth.len() < 14 || e.mrqc & 0x3 != 1 {
        return (0, 0);
    }
    let mut ip_off = 14usize;
    let mut etype = u16::from_be_bytes([eth[12], eth[13]]);
    let vet = (e.vet & 0xFFFF) as u16;
    if (etype == 0x8100 || (vet != 0 && etype == vet)) && eth.len() >= 18 {
        ip_off = 18;
        etype = u16::from_be_bytes([eth[16], eth[17]]);
    }
    let key = rss_key(e);
    if etype == 0x0800 {
        return rss_ipv4(e, eth, ip_off, &key);
    }
    if etype == 0x86DD {
        return rss_ipv6(e, eth, ip_off, &key);
    }
    (0, 0)
}

fn rss_ipv4(e: &E1000e, eth: &[u8], ip_off: usize, key: &[u8; 40]) -> (u8, u32) {
    if ip_off + 20 > eth.len() || eth[ip_off] >> 4 != 4 {
        return (0, 0);
    }
    let ihl = usize::from(eth[ip_off] & 0x0F) * 4;
    if ihl < 20 || ip_off + ihl > eth.len() {
        return (0, 0);
    }
    let frag = u16::from_be_bytes([eth[ip_off + 6], eth[ip_off + 7]]) & 0x3FFF;
    let proto = eth[ip_off + 9];
    let mut tuple = [0u8; 12];
    tuple[0..4].copy_from_slice(&eth[ip_off + 12..ip_off + 16]);
    tuple[4..8].copy_from_slice(&eth[ip_off + 16..ip_off + 20]);
    if frag != 0 {
        if e.mrqc & (1 << 17) != 0 {
            return (2, toeplitz(key, &tuple[..8]));
        }
        return (0, 0);
    }
    let l4 = ip_off + ihl;
    if proto == 6 && e.mrqc & (1 << 16) != 0 && l4 + 4 <= eth.len() {
        tuple[8..12].copy_from_slice(&eth[l4..l4 + 4]);
        return (1, toeplitz(key, &tuple));
    }
    if proto == 17 && e.mrqc & (1 << 22) != 0 && l4 + 4 <= eth.len() {
        tuple[8..12].copy_from_slice(&eth[l4..l4 + 4]);
        return (7, toeplitz(key, &tuple));
    }
    if e.mrqc & (1 << 17) != 0 {
        return (2, toeplitz(key, &tuple[..8]));
    }
    (0, 0)
}

fn rss_ipv6(e: &E1000e, eth: &[u8], ip_off: usize, key: &[u8; 40]) -> (u8, u32) {
    if ip_off + 40 > eth.len() || eth[ip_off] >> 4 != 6 {
        return (0, 0);
    }
    let mut next = eth[ip_off + 6];
    let mut off = ip_off + 40;
    let mut fragmented = false;
    for _ in 0..8 {
        match next {
            0 | 43 | 60 => {
                if off + 2 > eth.len() {
                    return (0, 0);
                }
                let hdr_len = (usize::from(eth[off + 1]) + 1) * 8;
                if off + hdr_len > eth.len() {
                    return (0, 0);
                }
                next = eth[off];
                off += hdr_len;
            }
            44 => {
                if off + 8 > eth.len() {
                    return (0, 0);
                }
                fragmented = true;
                next = eth[off];
                off += 8;
                break;
            }
            _ => break,
        }
    }
    let mut tuple = [0u8; 36];
    tuple[0..16].copy_from_slice(&eth[ip_off + 8..ip_off + 24]);
    tuple[16..32].copy_from_slice(&eth[ip_off + 24..ip_off + 40]);
    if !fragmented && off + 4 <= eth.len() {
        if next == 6 && e.mrqc & (1 << 21) != 0 {
            tuple[32..36].copy_from_slice(&eth[off..off + 4]);
            return (3, toeplitz(key, &tuple));
        }
        if next == 17 && e.mrqc & (1 << 23) != 0 {
            tuple[32..36].copy_from_slice(&eth[off..off + 4]);
            return (8, toeplitz(key, &tuple));
        }
    }
    if e.mrqc & (1 << 20) != 0 {
        return (5, toeplitz(key, &tuple[..32]));
    }
    (0, 0)
}

fn rss_queue(e: &E1000e, eth: &[u8]) -> (usize, u8, u32, u8) {
    let (rss_type, hash) = rss_classify(e, eth);
    if rss_type == 0 {
        let q = if e.rxq[0].configured() {
            0
        } else if e.rxq[1].configured() {
            1
        } else {
            0
        };
        return (q, 0, 0, 0);
    }
    let idx = (hash & 0x7F) as usize;
    let byte = ((e.reta[idx / 4] >> ((idx % 4) * 8)) & 0xFF) as u8;
    let mut q = ((byte >> 7) & 1) as usize;
    let cpu = byte & 0x1F;
    if q == 1 && !e.rxq[1].configured() {
        q = 0;
    } else if q == 0 && !e.rxq[0].configured() && e.rxq[1].configured() {
        q = 1;
    }
    (q, rss_type, hash, cpu)
}

fn legacy_rx_queue(e: &E1000e) -> usize {
    if e.rxq[0].configured() && e.rxq[0].rdh != e.rxq[0].rdt {
        0
    } else if e.rxq[1].configured() && e.rxq[1].rdh != e.rxq[1].rdt {
        1
    } else if e.rxq[0].configured() {
        0
    } else if e.rxq[1].configured() {
        1
    } else {
        0
    }
}

fn b13d16_note_bar0_unk(write: bool, off: u32, val: u32) {
    if !b13d16_win_trace() {
        return;
    }
    let seen = B13D16_BAR0_UNK_N.fetch_add(1, Ordering::AcqRel);
    if seen >= 16 {
        return;
    }
    crate::boot::serial::write_str_nowait("boot: B13-D16 win e1000e bar0 unk wr=");
    crate::boot::serial::write_byte_nowait(if write { b'1' } else { b'0' });
    crate::boot::serial::write_str_nowait(" off=0x");
    b13d16_hex(u64::from(off), 4);
    crate::boot::serial::write_str_nowait(" val=0x");
    b13d16_hex(u64::from(val), 8);
    crate::boot::serial::write_byte_nowait(b'\n');
}

fn msix_table_bytes(e: &E1000e) -> [u8; 80] {
    let mut raw = [0u8; 80];
    for i in 0..MSIX_N {
        let at = i * 16;
        raw[at..at + 8].copy_from_slice(&e.msix[i].addr.to_le_bytes());
        raw[at + 8..at + 12].copy_from_slice(&e.msix[i].data.to_le_bytes());
        raw[at + 12] = u8::from(e.msix[i].masked);
    }
    raw
}

fn msix_apply_table_write(e: &mut E1000e, off: u32, bytes: &[u8]) -> IrqBatch {
    let mut irq = IrqBatch::default();
    let start = off as usize;
    if start >= 80 || bytes.is_empty() || start + bytes.len() > 80 {
        return irq;
    }
    let mut raw = msix_table_bytes(e);
    raw[start..start + bytes.len()].copy_from_slice(bytes);
    let mut unmasked = [false; MSIX_N];
    for i in 0..MSIX_N {
        let at = i * 16;
        let was = e.msix[i].masked;
        e.msix[i].addr = u64::from_le_bytes(raw[at..at + 8].try_into().unwrap());
        e.msix[i].data = u32::from_le_bytes(raw[at + 8..at + 12].try_into().unwrap());
        e.msix[i].masked = raw[at + 12] & 1 != 0;
        unmasked[i] = was && !e.msix[i].masked;
    }
    let log_i = (start / 16).min(MSIX_N - 1);
    let mut shown = 0u128;
    for (k, b) in bytes.iter().enumerate().take(16) {
        shown |= u128::from(*b) << (8 * k);
    }
    b13d16_note_msix_wr(off, bytes.len() as u8, shown, e.msix[log_i]);
    for i in 0..MSIX_N {
        if unmasked[i]
            && e.pba & (1 << i) != 0
            && (e.msix_ctrl & MSIX_EN) != 0
            && (e.msix_ctrl & MSIX_FM) == 0
        {
            irq.merge(fire_msix(e, i as u8));
        }
    }
    irq
}

fn pci_bdf_match(addr: u32) -> bool {
    (addr & 0x8000_0000) != 0
        && ((addr >> 16) & 0xFF) == 0
        && ((addr >> 11) & 0x1F) as u8 == GUEST_E1000E_PCI_DEV
        && ((addr >> 8) & 7) as u8 == GUEST_E1000E_PCI_FN
}

pub fn pci_write_addr(addr: u32) {
    with_e1000e(|e| e.pci_addr = addr);
}

pub fn pci_read_addr() -> u32 {
    with_e1000e(|e| e.pci_addr)
}

pub fn pci_selects(addr: u32) -> bool {
    enabled() && pci_bdf_match(addr)
}

fn shift_cfg(dword: u32, off: u8, size: u8) -> u32 {
    let shifted = dword >> ((off & 3) * 8);
    match size {
        1 => shifted & 0xFF,
        2 => shifted & 0xFFFF,
        _ => shifted,
    }
}

fn cfg_dword(e: &E1000e, off: u8) -> u32 {
    match off {
        0x00 => u32::from(GUEST_E1000E_VENDOR) | (u32::from(GUEST_E1000E_DEVICE) << 16),
        0x04 => {
            let mut st = 0x0010u16;
            if e.intx {
                st |= 0x0008;
            }
            u32::from(e.pci_cmd) | (u32::from(st) << 16)
        }
        0x08 => 0x0200_0000,
        0x0C => 0,
        0x10 => {
            if e.bar0_probing {
                GUEST_E1000E_BAR0_MASK
            } else {
                e.bar0 & GUEST_E1000E_BAR0_MASK
            }
        }
        0x14 | 0x18 | 0x20 | 0x24 | 0x30 => 0,
        0x1C => {
            if e.bar3_probing {
                GUEST_E1000E_BAR3_MASK
            } else {
                e.bar3 & GUEST_E1000E_BAR3_MASK
            }
        }
        0x2C => u32::from(GUEST_E1000E_VENDOR) | (u32::from(GUEST_E1000E_DEVICE) << 16),
        0x34 => 0x40,
        0x3C => u32::from(e.irq_line) | 0x0000_0100,
        0x40 => 0x0003_5001,
        0x44 => u32::from(e.pmcsr),
        0x50 => (u32::from(e.msix_ctrl | 0x0004) << 16) | 0x6011,
        0x54 => 0x0000_0003,
        0x58 => 0x0000_2003,
        0x60 => 0x0002_0010,
        0x64 => 0,
        0x68 => u32::from(e.devctl),
        0x6C => 0x0000_0011,
        0x70 => 0x0011_0000 | u32::from(e.lnkctl),
        _ => 0,
    }
}

pub fn pci_read_data(port: u16, size: u8) -> u32 {
    with_e1000e(|e| {
        if !enabled() || !pci_bdf_match(e.pci_addr) {
            return 0xFFFF_FFFF;
        }
        let off = crate::devices::guest_platform::pci_cfg_offset(e.pci_addr, port);
        shift_cfg(cfg_dword(e, off & 0xFC), off, size)
    })
}

fn cfg_write_bytes(e: &mut E1000e, off: u8, size: u8, val: u32) -> IrqBatch {
    let mut batch = IrqBatch::default();
    if write_u16_cfg(&mut e.pci_cmd, 0x04, off, size, val) {
        e.pci_cmd &= PCI_CMD_MASK;
        batch.merge(reeval_intx(e));
    }
    if size == 4 && off == 0x10 {
        if (val & GUEST_E1000E_BAR0_MASK) == GUEST_E1000E_BAR0_MASK {
            e.bar0_probing = true;
        } else {
            e.bar0_probing = false;
            e.bar0 = val & GUEST_E1000E_BAR0_MASK;
        }
    }
    if size == 4 && off == 0x1C {
        if (val & GUEST_E1000E_BAR3_MASK) == GUEST_E1000E_BAR3_MASK {
            e.bar3_probing = true;
        } else {
            e.bar3_probing = false;
            e.bar3 = val & GUEST_E1000E_BAR3_MASK;
        }
    }
    if off <= 0x3C && off.saturating_add(size) > 0x3C {
        e.irq_line = (val >> ((0x3C - off) * 8)) as u8;
    }
    if off <= 0x44 && off.saturating_add(size) > 0x44 {
        let ps = ((val >> ((0x44 - off) * 8)) as u16) & 3;
        e.pmcsr = (e.pmcsr & !3) | ps | 0x0008;
    }
    let _ = write_u16_cfg(&mut e.devctl, 0x68, off, size, val);
    let _ = write_u16_cfg(&mut e.lnkctl, 0x70, off, size, val);
    let mut ctrl = e.msix_ctrl;
    if write_u16_cfg(&mut ctrl, 0x52, off, size, val) {
        let old = e.msix_ctrl;
        e.msix_ctrl = ctrl & (MSIX_EN | MSIX_FM | 0x0004);
        if (old & MSIX_EN) != 0 && (e.msix_ctrl & MSIX_EN) == 0 {
            e.pba = 0;
        }
        batch.merge(reeval_intx(e));
        let enabled_now = (old & MSIX_EN) == 0 && (e.msix_ctrl & MSIX_EN) != 0;
        let unmasked_fn = (e.msix_ctrl & MSIX_FM) == 0 && (old & MSIX_FM) != 0;
        if (e.msix_ctrl & MSIX_EN) != 0
            && (e.msix_ctrl & MSIX_FM) == 0
            && (enabled_now || unmasked_fn)
        {
            flush_msix(e, &mut batch);
        }
    }
    batch
}

pub fn pci_write_data(port: u16, size: u8, val: u32) {
    let irq = with_e1000e(|e| {
        if !enabled() || !pci_bdf_match(e.pci_addr) {
            return IrqBatch::default();
        }
        let off = crate::devices::guest_platform::pci_cfg_offset(e.pci_addr, port);
        cfg_write_bytes(e, off, size, val)
    });
    apply_irq(irq);
}

fn bar_ok(probing: bool, bar: u32) -> Option<u64> {
    if !enabled() || probing || bar == 0 {
        None
    } else {
        Some(u64::from(bar))
    }
}

pub fn bar0_gpa() -> Option<u64> {
    with_e1000e(|e| bar_ok(e.bar0_probing, e.bar0 & GUEST_E1000E_BAR0_MASK))
}

pub fn bar3_gpa() -> Option<u64> {
    with_e1000e(|e| bar_ok(e.bar3_probing, e.bar3 & GUEST_E1000E_BAR3_MASK))
}

pub fn covers(gpa: u64) -> bool {
    if let Some(b) = bar0_gpa() {
        if gpa >= b && gpa < b + GUEST_E1000E_BAR0_SIZE {
            return true;
        }
    }
    if let Some(b) = bar3_gpa() {
        if gpa >= b && gpa < b + GUEST_E1000E_BAR3_SIZE {
            return true;
        }
    }
    false
}

pub fn is_e1000e_bar_2m_gpa(gpa: u64) -> bool {
    let page = gpa & !0x1F_FFFF;
    if let Some(b) = bar0_gpa() {
        if b < 0x1_0000_0000 && page == (b & !0x1F_FFFF) {
            return true;
        }
    }
    if let Some(b) = bar3_gpa() {
        if b < 0x1_0000_0000 && page == (b & !0x1F_FFFF) {
            return true;
        }
    }
    false
}

fn status_reg() -> u32 {
    if carrier_up() {
        0x0000_0083
    } else {
        0x0000_0081
    }
}

fn fire_msix(e: &mut E1000e, iv: u8) -> IrqBatch {
    let mut batch = IrqBatch::default();
    let i = iv as usize;
    if i >= MSIX_N {
        b13d16_note_msix_fire(e, iv, false);
        return batch;
    }
    if (e.msix_ctrl & MSIX_FM) != 0 || e.msix[i].masked {
        e.pba |= 1 << i;
        b13d16_note_msix_fire(e, iv, false);
        return batch;
    }
    e.pba &= !(1 << i);
    let vec = (e.msix[i].data & 0xFF) as u8;
    if (e.msix[i].addr & !0xF_FFFF) != 0xFEE0_0000 || vec < 32 {
        b13d16_note_msix_fire(e, iv, false);
        return batch;
    }
    batch.push_msix(e.msix[i].addr, vec);
    MSIX_FIRES.fetch_add(1, Ordering::Relaxed);
    b13d16_note_msix_fire(e, iv, true);
    batch
}

fn flush_msix(e: &mut E1000e, batch: &mut IrqBatch) {
    let bits = e.pba;
    for i in 0..MSIX_N as u8 {
        if bits & (1 << i) != 0 && !e.msix[i as usize].masked {
            batch.merge(fire_msix(e, i));
        }
    }
}

fn eval_irq(e: &mut E1000e) -> IrqBatch {
    let mut batch = IrqBatch::default();
    if (e.msix_ctrl & MSIX_EN) != 0 {
        if e.intx {
            e.intx = false;
            batch.intx = Some(false);
        }
        let pending = e.icr & e.ims;
        let mut fired_eiac = 0u32;
        let msix_rx_q = (e.ims & (ICR_RXQ0 | ICR_RXQ1)) != 0;
        let msix_tx_q = (e.ims & (ICR_TXQ0 | ICR_TXQ1)) != 0;
        let rx0 = (pending & ICR_RXQ0) != 0
            || (!msix_rx_q && (pending & ICR_RXT0) != 0 && (e.icr & ICR_RXQ1) == 0);
        let tx0 = (pending & ICR_TXQ0) != 0
            || (!msix_tx_q && (pending & ICR_TXDW) != 0 && (e.icr & ICR_TXQ1) == 0);
        if rx0 {
            let v = if e.ivar & (1 << 3) != 0 {
                (e.ivar & 7) as u8
            } else {
                0
            };
            batch.merge(fire_msix(e, v));
            fired_eiac |= ICR_RXQ0;
        }
        if pending & ICR_RXQ1 != 0 {
            let v = if e.ivar & (1 << 7) != 0 {
                ((e.ivar >> 4) & 7) as u8
            } else {
                0
            };
            batch.merge(fire_msix(e, v));
            fired_eiac |= ICR_RXQ1;
        }
        if tx0 {
            let v = if e.ivar & (1 << 11) != 0 {
                ((e.ivar >> 8) & 7) as u8
            } else {
                0
            };
            batch.merge(fire_msix(e, v));
            fired_eiac |= ICR_TXQ0;
        }
        if pending & ICR_TXQ1 != 0 {
            let v = if e.ivar & (1 << 15) != 0 {
                ((e.ivar >> 12) & 7) as u8
            } else {
                0
            };
            batch.merge(fire_msix(e, v));
            fired_eiac |= ICR_TXQ1;
        }
        if pending & !ICR_QUEUE != 0 {
            let v = if e.ivar & (1 << 19) != 0 {
                ((e.ivar >> 16) & 7) as u8
            } else {
                0
            };
            batch.merge(fire_msix(e, v));
            fired_eiac |= ICR_OTHER;
        }
        let auto = e.eiac & fired_eiac & EIAC_MASK;
        e.icr &= !auto;
        if auto & (ICR_RXQ0 | ICR_RXQ1) != 0 && (e.icr & (ICR_RXQ0 | ICR_RXQ1)) == 0 {
            e.icr &= !ICR_RXT0;
        }
        if auto & (ICR_TXQ0 | ICR_TXQ1) != 0 && (e.icr & (ICR_TXQ0 | ICR_TXQ1)) == 0 {
            e.icr &= !ICR_TXDW;
        }
        if e.ctrl_ext & CTRL_EXT_EIAME != 0 {
            if auto != 0 {
                let mask = auto
                    | if auto & ICR_OTHER != 0 {
                        e.iam & !ICR_QUEUE
                    } else {
                        0
                    };
                e.ims &= !mask;
                if auto & (ICR_RXQ0 | ICR_RXQ1) != 0 && (e.ims & (ICR_RXQ0 | ICR_RXQ1)) == 0 {
                    e.ims &= !ICR_RXT0;
                }
                if auto & (ICR_TXQ0 | ICR_TXQ1) != 0 && (e.ims & (ICR_TXQ0 | ICR_TXQ1)) == 0 {
                    e.ims &= !ICR_TXDW;
                }
            }
        } else if auto & ICR_OTHER != 0 {
            e.icr &= !(pending & !ICR_QUEUE);
        }
        return batch;
    }
    reeval_intx(e)
}

fn reeval_intx(e: &mut E1000e) -> IrqBatch {
    let mut batch = IrqBatch::default();
    if (e.msix_ctrl & MSIX_EN) != 0 {
        if e.intx {
            e.intx = false;
            batch.intx = Some(false);
        }
        return batch;
    }
    let want = (e.pci_cmd & 0x0400) == 0 && (e.icr & e.ims) != 0;
    if want && !e.intx {
        e.intx = true;
        batch.intx = Some(true);
    } else if !want && e.intx {
        e.intx = false;
        batch.intx = Some(false);
    }
    batch
}

fn soft_reset(e: &mut E1000e) {
    bump_reset_gen();
    let mac = load_mac(slot::current());
    e.ctrl &= !((1 << 26) | (1 << 31));
    e.icr = 0;
    e.ims = 0;
    e.rctl = 0;
    e.tctl = 0;
    e.rxq = [RxQueue::empty(); 2];
    e.txq = [TxQueue::empty(); 2];
    e.mrqc = 0;
    e.reta = [0; 32];
    e.rssrk = [0; 10];
    e.vet = 0x0000_8100;
    e.ait = 0;
    e.ert = 0;
    e.wuc = 0;
    e.wufc = 0;
    B13D16_RSS_FIRST.store(false, Ordering::Release);
    e.fcal = 0;
    e.fcah = 0;
    e.fct = 0;
    e.fcttv = 0;
    e.fcrtl = 0;
    e.fcrth = 0;
    e.mta = [0; 128];
    e.eiac = 0;
    e.iam = 0;
    e.ivar = 0;
    e.eitr = [0; 5];
    e.ledctl = 0;
    e.manc = 0;
    e.gcr_ext = 0;
    e.rxcsum = 0;
    e.rfctl = 0;
    e.ral = [0; 16];
    e.rah = [0; 16];
    e.swsm = 0;
    phy_reset(e);
    sync_mac_locked(e, mac);
}

fn mmio_read_bar0(e: &mut E1000e, off: u32) -> u32 {
    match off {
        0x0000 => e.ctrl,
        0x0008 => status_reg(),
        0x0010 => 0x0380,
        0x0014 => e.eerd,
        0x0018 => e.ctrl_ext,
        0x0020 => e.mdic,
        0x0038 => e.vet,
        0x0458 => e.ait,
        0x0028 => e.fcal,
        0x002C => e.fcah,
        0x0030 => e.fct,
        0x0170 => e.fcttv,
        0x00C0 => {
            let mut v = e.icr;
            if e.icr & !(ICR_QUEUE | ICR_OTHER) != 0 {
                v |= ICR_OTHER;
            }
            if v & e.ims != 0 {
                v |= ICR_INT_ASSERTED;
            }
            e.icr = 0;
            if e.ctrl_ext & (1 << 27) != 0 {
                e.ims &= !e.iam;
            }
            v
        }
        0x00C4 => e.itr,
        0x00C8 => e.icr,
        0x00D0 => e.ims,
        0x00D8 => e.ims,
        0x00DC => e.eiac,
        0x00E0 => e.iam,
        0x00E4 => e.ivar,
        0x00E8 | 0x00EC | 0x00F0 | 0x00F4 | 0x00F8 => e.eitr[((off - 0x00E8) / 4) as usize],
        0x0E00 => e.ledctl,
        0x0100 => e.rctl,
        0x0400 => e.tctl,
        0x0410 => e.tipg,
        0x0F00 => e.extcnf,
        0x0F18 => 0,
        0x1580 => 0,
        0x2008 => e.ert,
        0x1000 => e.pba_reg,
        0x2160 => e.fcrtl,
        0x2168 => e.fcrth,
        0x2800 => e.rxq[0].rdba as u32,
        0x2804 => (e.rxq[0].rdba >> 32) as u32,
        0x2808 => e.rxq[0].rdlen,
        0x2810 => e.rxq[0].rdh,
        0x2818 => e.rxq[0].rdt,
        0x2820 => e.rxq[0].rdtr,
        0x2828 => e.rxq[0].rxdctl,
        0x282C => e.rxq[0].radv,
        0x2900 => e.rxq[1].rdba as u32,
        0x2904 => (e.rxq[1].rdba >> 32) as u32,
        0x2908 => e.rxq[1].rdlen,
        0x2910 => e.rxq[1].rdh,
        0x2918 => e.rxq[1].rdt,
        0x2920 => e.rxq[1].rdtr,
        0x2928 => e.rxq[1].rxdctl,
        0x292C => e.rxq[1].radv,
        0x3800 => e.txq[0].tdba as u32,
        0x3804 => (e.txq[0].tdba >> 32) as u32,
        0x3808 => e.txq[0].tdlen,
        0x3810 => e.txq[0].tdh,
        0x3818 => e.txq[0].tdt,
        0x3820 => e.txq[0].tidv,
        0x3828 => e.txq[0].txdctl,
        0x382C => e.txq[0].tadv,
        0x3838 => e.txq[0].tdwbal,
        0x383C => e.txq[0].tdwbah,
        0x3840 => e.txq[0].tarc,
        0x3900 => e.txq[1].tdba as u32,
        0x3904 => (e.txq[1].tdba >> 32) as u32,
        0x3908 => e.txq[1].tdlen,
        0x3910 => e.txq[1].tdh,
        0x3918 => e.txq[1].tdt,
        0x3920 => e.txq[1].tidv,
        0x3928 => e.txq[1].txdctl,
        0x392C => e.txq[1].tadv,
        0x3938 => e.txq[1].tdwbal,
        0x393C => e.txq[1].tdwbah,
        0x3940 => e.txq[1].tarc,
        0x4074 => {
            let v = e.gprc;
            e.gprc = 0;
            v
        }
        0x4080 => {
            let v = e.gptc;
            e.gptc = 0;
            v
        }
        0x4088 => {
            let v = e.gorcl;
            e.gorcl = 0;
            v
        }
        0x4090 => {
            let v = e.gotcl;
            e.gotcl = 0;
            v
        }
        0x4000..=0x4124 => 0,
        0x5000 => e.rxcsum,
        0x5008 => e.rfctl,
        0x5200..=0x53FF => e.mta[((off - 0x5200) / 4) as usize],
        0x5400..=0x547F => {
            let i = ((off - 0x5400) / 8) as usize;
            if (off - 0x5400) % 8 == 0 {
                e.ral[i]
            } else {
                e.rah[i]
            }
        }
        0x5600..=0x57FC => 0,
        0x5800 => e.wuc,
        0x5808 => e.wufc,
        0x5810 => 0,
        0x5818 => e.mrqc,
        0x5C00..=0x5C7F => e.reta[((off - 0x5C00) / 4) as usize],
        0x5C80..=0x5CA7 => e.rssrk[((off - 0x5C80) / 4) as usize],
        0x5820 => 0,
        0x5B00 => e.manc,
        0x5B50 => {
            let v = e.swsm;
            e.swsm |= 1;
            v
        }
        0x5B54 => 0,
        0x5B64 => e.gcr_ext,
        _ => {
            b13d16_note_bar0_unk(false, off, 0);
            0
        }
    }
}

fn mmio_read_bar3(e: &E1000e, off: u32) -> u32 {
    if off < 0x50 {
        let i = (off / 16) as usize;
        let b = off % 16;
        let ent = e.msix[i];
        match b {
            0 => ent.addr as u32,
            4 => (ent.addr >> 32) as u32,
            8 => ent.data,
            _ => u32::from(ent.masked),
        }
    } else if off == 0x2000 {
        u32::from(e.pba)
    } else {
        0
    }
}

pub fn mmio_read(gpa: u64, size: u8) -> u64 {
    let v = with_e1000e(|e| {
        if !enabled() {
            return (0, IrqBatch::default());
        }
        let mut val = 0u64;
        let mut i = 0u8;
        let mut icr_read = false;
        let mut cache: Option<(u8, u32, u32)> = None;
        while i < size {
            let g = gpa + u64::from(i);
            let mut kind = 2u8;
            let mut aligned = 0u32;
            if let Some(b) = bar_ok(e.bar0_probing, e.bar0 & GUEST_E1000E_BAR0_MASK) {
                if g >= b && g < b + GUEST_E1000E_BAR0_SIZE {
                    kind = 0;
                    aligned = ((g - b) as u32) & !3;
                }
            }
            if kind == 2 {
                if let Some(b3) = bar_ok(e.bar3_probing, e.bar3 & GUEST_E1000E_BAR3_MASK) {
                    if g >= b3 && g < b3 + GUEST_E1000E_BAR3_SIZE {
                        kind = 1;
                        aligned = ((g - b3) as u32) & !3;
                    }
                }
            }
            let d = if let Some((ck, co, cd)) = cache {
                if ck == kind && co == aligned {
                    cd
                } else {
                    let cd = match kind {
                        0 => mmio_read_bar0(e, aligned),
                        1 => mmio_read_bar3(e, aligned),
                        _ => 0,
                    };
                    cache = Some((kind, aligned, cd));
                    cd
                }
            } else {
                let cd = match kind {
                    0 => mmio_read_bar0(e, aligned),
                    1 => mmio_read_bar3(e, aligned),
                    _ => 0,
                };
                cache = Some((kind, aligned, cd));
                cd
            };
            if kind == 0 && aligned == 0x00C0 {
                icr_read = true;
            }
            val |= u64::from((d >> (((g as u32) & 3) * 8)) as u8) << (8 * i);
            i += 1;
        }
        let irq = if icr_read {
            reeval_intx(e)
        } else {
            IrqBatch::default()
        };
        (val, irq)
    });
    apply_irq(v.1);
    v.0
}

fn mdic_write(e: &mut E1000e, val: u32) {
    let op = (val >> 26) & 3;
    let phy = (val >> 21) & 0x1F;
    let reg = ((val >> 16) & 0x1F) as usize;
    if phy != 1 {
        e.mdic = 0x5000_0000 | (val & 0x0FFF_FFFF);
        return;
    }
    if op == 1 {
        match reg {
            0 => {
                if (val as u16) & 0x8000 != 0 {
                    phy_reset(e);
                } else {
                    e.phy[0] = val as u16;
                }
            }
            4 | 9 | 16 | 18 | 20 | 22 | 24..=31 => e.phy[reg] = val as u16,
            _ => {}
        }
        e.mdic = (1 << 28) | (val & 0x0FFF_FFFF);
    } else {
        let data = e.phy.get(reg).copied().unwrap_or(0);
        e.mdic = (1 << 28) | (val & 0xFFFF_0000) | u32::from(data);
    }
}

fn eerd_write(e: &mut E1000e, val: u32) {
    if val & 1 != 0 {
        let addr = ((val >> 2) & 0x3FFF) as usize;
        let word = e.eeprom.get(addr).copied().unwrap_or(0);
        e.eerd = (u32::from(word) << 16) | ((addr as u32) << 2) | 0x0002;
    } else {
        e.eerd = val;
    }
}

fn mmio_write_bar0(e: &mut E1000e, off: u32, val: u32) -> (IrqBatch, bool, Option<B13d20SwRst>) {
    let mut tdt = false;
    let mut sw_rst = None;
    match off {
        0x0000 => {
            e.ctrl = val & !((1 << 26) | (1 << 31));
            if val & (1 << 31) != 0 {
                phy_reset(e);
            }
            if val & (1 << 26) != 0 {
                sw_rst = Some(B13d20SwRst {
                    tdh: e.txq[0].tdh,
                    tdt: e.txq[0].tdt,
                    rdh: e.rxq[0].rdh,
                    rdt: e.rxq[0].rdt,
                    tdh1: e.txq[1].tdh,
                    tdt1: e.txq[1].tdt,
                    rdh1: e.rxq[1].rdh,
                    rdt1: e.rxq[1].rdt,
                    icr: e.icr,
                    ims: e.ims,
                    iam: e.iam,
                    eiac: e.eiac,
                    ctrl_ext: e.ctrl_ext,
                });
                soft_reset(e);
            }
        }
        0x0014 => eerd_write(e, val),
        0x0018 => e.ctrl_ext = val,
        0x0020 => mdic_write(e, val),
        0x0038 => e.vet = val,
        0x0458 => e.ait = val,
        0x0028 => e.fcal = val,
        0x002C => e.fcah = val,
        0x0030 => e.fct = val,
        0x0170 => e.fcttv = val,
        0x00C0 => {
            e.icr &= !val;
            if e.icr & !(ICR_QUEUE | ICR_OTHER) == 0 {
                e.icr &= !ICR_OTHER;
            }
        }
        0x00C4 => e.itr = val,
        0x00C8 => e.icr |= val & !ICR_INT_ASSERTED,
        0x00D0 => e.ims |= val,
        0x00D8 => e.ims &= !val,
        0x00DC => e.eiac = val,
        0x00E0 => e.iam = val,
        0x00E4 => e.ivar = val,
        0x00E8 | 0x00EC | 0x00F0 | 0x00F4 | 0x00F8 => {
            e.eitr[((off - 0x00E8) / 4) as usize] = val;
        }
        0x0E00 => e.ledctl = val,
        0x0100 => e.rctl = val,
        0x0400 => e.tctl = val,
        0x0410 => e.tipg = val,
        0x0F00 => e.extcnf = val,
        0x0F18 | 0x1580 | 0x5810 => {}
        0x2008 => e.ert = val,
        0x1000 => e.pba_reg = val,
        0x2160 => e.fcrtl = val,
        0x2168 => e.fcrth = val,
        0x2800 => e.rxq[0].rdba = (e.rxq[0].rdba & !0xFFFF_FFFF) | u64::from(val),
        0x2804 => e.rxq[0].rdba = (e.rxq[0].rdba & 0xFFFF_FFFF) | (u64::from(val) << 32),
        0x2808 => e.rxq[0].rdlen = val & !0x7F,
        0x2810 => e.rxq[0].rdh = val,
        0x2818 => e.rxq[0].rdt = val,
        0x2820 => e.rxq[0].rdtr = val,
        0x2828 => e.rxq[0].rxdctl = val,
        0x282C => e.rxq[0].radv = val,
        0x2900 => e.rxq[1].rdba = (e.rxq[1].rdba & !0xFFFF_FFFF) | u64::from(val),
        0x2904 => e.rxq[1].rdba = (e.rxq[1].rdba & 0xFFFF_FFFF) | (u64::from(val) << 32),
        0x2908 => e.rxq[1].rdlen = val & !0x7F,
        0x2910 => e.rxq[1].rdh = val,
        0x2918 => e.rxq[1].rdt = val,
        0x2920 => e.rxq[1].rdtr = val,
        0x2928 => e.rxq[1].rxdctl = val,
        0x292C => e.rxq[1].radv = val,
        0x3800 => e.txq[0].tdba = (e.txq[0].tdba & !0xFFFF_FFFF) | u64::from(val),
        0x3804 => e.txq[0].tdba = (e.txq[0].tdba & 0xFFFF_FFFF) | (u64::from(val) << 32),
        0x3808 => e.txq[0].tdlen = val & !0x7F,
        0x3810 => e.txq[0].tdh = val,
        0x3818 => {
            e.txq[0].tdt = val;
            tdt = true;
        }
        0x3820 => e.txq[0].tidv = val,
        0x3838 => e.txq[0].tdwbal = val,
        0x383C => e.txq[0].tdwbah = val,
        0x3828 => e.txq[0].txdctl = val,
        0x382C => e.txq[0].tadv = val,
        0x3840 => e.txq[0].tarc = val,
        0x3900 => e.txq[1].tdba = (e.txq[1].tdba & !0xFFFF_FFFF) | u64::from(val),
        0x3904 => e.txq[1].tdba = (e.txq[1].tdba & 0xFFFF_FFFF) | (u64::from(val) << 32),
        0x3908 => e.txq[1].tdlen = val & !0x7F,
        0x3910 => e.txq[1].tdh = val,
        0x3918 => {
            e.txq[1].tdt = val;
            tdt = true;
        }
        0x3920 => e.txq[1].tidv = val,
        0x3928 => e.txq[1].txdctl = val,
        0x392C => e.txq[1].tadv = val,
        0x3938 => e.txq[1].tdwbal = val,
        0x393C => e.txq[1].tdwbah = val,
        0x3940 => e.txq[1].tarc = val,
        0x4000..=0x4124 => {}
        0x5000 => e.rxcsum = val,
        0x5008 => e.rfctl = val,
        0x5200..=0x53FF => e.mta[((off - 0x5200) / 4) as usize] = val,
        0x5400..=0x547F => {
            let i = ((off - 0x5400) / 8) as usize;
            if (off - 0x5400) % 8 == 0 {
                e.ral[i] = val;
            } else {
                e.rah[i] = val;
            }
            if i == 0 && e.rah[0] & (1 << 31) != 0 {
                let mac = [
                    e.ral[0] as u8,
                    (e.ral[0] >> 8) as u8,
                    (e.ral[0] >> 16) as u8,
                    (e.ral[0] >> 24) as u8,
                    e.rah[0] as u8,
                    (e.rah[0] >> 8) as u8,
                ];
                MAC_CACHED.store(pack_mac(&mac), Ordering::Release);
            }
        }
        0x5600..=0x57FC => {}
        0x5800 => e.wuc = val,
        0x5808 => e.wufc = val,
        0x5818 => e.mrqc = val,
        0x5C00..=0x5C7F => e.reta[((off - 0x5C00) / 4) as usize] = val,
        0x5C80..=0x5CA7 => e.rssrk[((off - 0x5C80) / 4) as usize] = val,
        0x5B00 => e.manc = val,
        0x5B50 => e.swsm = val & 0x3,
        0x5B64 => e.gcr_ext = val,
        _ => b13d16_note_bar0_unk(true, off, val),
    }
    let irq = if matches!(off, 0x00C8 | 0x00D0) {
        eval_irq(e)
    } else if matches!(off, 0x0000 | 0x00C0 | 0x00D8 | 0x00E4) {
        reeval_intx(e)
    } else {
        IrqBatch::default()
    };
    (irq, tdt, sw_rst)
}

pub fn mmio_read_sse(gpa: u64, size: u8) -> u128 {
    if size != 4 && size != 8 && size != 16 {
        return 0;
    }
    if !enabled() {
        return 0;
    }
    let mut v = 0u128;
    let mut i = 0u8;
    while i < size {
        v |= u128::from(mmio_read(gpa + u64::from(i), 1) as u8) << (8 * u32::from(i));
        i += 1;
    }
    v
}

pub fn mmio_write_sse(gpa: u64, size: u8, val: u128) -> bool {
    if size != 4 && size != 8 && size != 16 || !enabled() {
        return false;
    }
    let bytes = val.to_le_bytes();
    let table = with_e1000e(|e| {
        let Some(b) = bar_ok(e.bar3_probing, e.bar3 & GUEST_E1000E_BAR3_MASK) else {
            return None;
        };
        if gpa < b || gpa + u64::from(size) > b + GUEST_E1000E_BAR3_SIZE {
            return None;
        }
        let off = (gpa - b) as u32;
        if off < 0x50 && off + u32::from(size) <= 0x50 {
            Some(msix_apply_table_write(e, off, &bytes[..size as usize]))
        } else {
            None
        }
    });
    if let Some(irq) = table {
        apply_irq(irq);
        return false;
    }
    let mut kick = false;
    let mut at = 0u8;
    while at < size {
        let chunk = (size - at).min(8);
        let mut word = 0u64;
        let mut i = 0u8;
        while i < chunk {
            word |= u64::from(bytes[(at + i) as usize]) << (8 * u32::from(i));
            i += 1;
        }
        kick |= mmio_write(gpa + u64::from(at), chunk, word);
        at += chunk;
    }
    kick
}

/// MMIO write. `true` means the caller must `drain_tx` outside `E1000E_LOCK`.
pub fn mmio_write(gpa: u64, size: u8, val: u64) -> bool {
    let mut tdt = false;
    let mut sw_rst = None;
    let irq = with_e1000e(|e| {
        if !enabled() {
            return IrqBatch::default();
        }
        if let Some(b) = bar_ok(e.bar0_probing, e.bar0 & GUEST_E1000E_BAR0_MASK) {
            if gpa >= b && gpa + u64::from(size) <= b + GUEST_E1000E_BAR0_SIZE {
                let off = ((gpa - b) as u32) & !3;
                let (mut irq, kick, rst) = mmio_write_bar0(e, off, val as u32);
                tdt = kick;
                sw_rst = rst;
                if size == 8 {
                    let (irq_hi, kick_hi, rst_hi) = mmio_write_bar0(e, off + 4, (val >> 32) as u32);
                    irq.merge(irq_hi);
                    tdt |= kick_hi;
                    if rst_hi.is_some() {
                        sw_rst = rst_hi;
                    }
                }
                return irq;
            }
        }
        if let Some(b) = bar_ok(e.bar3_probing, e.bar3 & GUEST_E1000E_BAR3_MASK) {
            if gpa >= b && gpa + u64::from(size) <= b + GUEST_E1000E_BAR3_SIZE {
                let off = (gpa - b) as u32;
                if off < 0x50 {
                    let n = u32::from(size).min(8).min(0x50 - off) as usize;
                    let bytes = val.to_le_bytes();
                    return msix_apply_table_write(e, off, &bytes[..n]);
                }
                return IrqBatch::default();
            }
        }
        IrqBatch::default()
    });
    apply_irq(irq);
    if let Some(snap) = sw_rst {
        b13d20_note_sw_rst(snap);
    }
    tdt
}

fn read_bytes(translate: &impl Fn(u64) -> Option<u64>, gpa: u64, dst: &mut [u8]) -> bool {
    let mut done = 0usize;
    while done < dst.len() {
        let g = gpa.wrapping_add(done as u64);
        let Some(hpa) = translate(g) else {
            return false;
        };
        let take = (dst.len() - done).min((0x1000 - (g & 0xFFF)) as usize);
        if take == 0 {
            return false;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(hpa as *const u8, dst[done..].as_mut_ptr(), take);
        }
        done += take;
    }
    true
}

fn write_bytes(translate: &impl Fn(u64) -> Option<u64>, gpa: u64, src: &[u8]) -> bool {
    let mut done = 0usize;
    while done < src.len() {
        let g = gpa.wrapping_add(done as u64);
        let Some(hpa) = translate(g) else {
            return false;
        };
        let take = (src.len() - done).min((0x1000 - (g & 0xFFF)) as usize);
        if take == 0 {
            return false;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(src[done..].as_ptr(), hpa as *mut u8, take);
        }
        done += take;
    }
    true
}

fn mta_hash(dst: &[u8], mo: u32) -> u16 {
    let b4 = u16::from(dst[4]);
    let b5 = u16::from(dst[5]);
    match mo & 3 {
        0 => ((b5 << 4) | (b4 >> 4)) & 0xFFF,
        1 => ((b5 << 5) | (b4 >> 3)) & 0xFFF,
        2 => ((b5 << 6) | (b4 >> 2)) & 0xFFF,
        _ => ((b5 << 8) | b4) & 0xFFF,
    }
}

fn rx_accept(e: &E1000e, eth: &[u8]) -> bool {
    if eth.len() < 14 {
        return false;
    }
    let dst = &eth[..6];
    if dst == [0xFF; 6] {
        return e.rctl & ((1 << 15) | (1 << 4)) != 0;
    }
    if dst[0] & 1 != 0 {
        if e.rctl & (1 << 4) != 0 {
            return true;
        }
        let hash = mta_hash(dst, (e.rctl >> 12) & 3);
        return e.mta[(hash >> 5) as usize] & (1u32 << (hash & 31)) != 0;
    }
    if e.rctl & (1 << 3) != 0 {
        return true;
    }
    for i in 0..16 {
        if e.rah[i] & (1 << 31) == 0 {
            continue;
        }
        let mac = [
            e.ral[i] as u8,
            (e.ral[i] >> 8) as u8,
            (e.ral[i] >> 16) as u8,
            (e.ral[i] >> 24) as u8,
            e.rah[i] as u8,
            (e.rah[i] >> 8) as u8,
        ];
        if dst == mac {
            return true;
        }
    }
    false
}

fn rx_buf_size(rctl: u32) -> usize {
    let bsize = (rctl >> 16) & 3;
    let bsex = rctl & (1 << 25) != 0;
    match (bsize, bsex) {
        (0, false) => 2048,
        (1, false) => 1024,
        (2, false) => 512,
        (3, false) => 256,
        (1, true) => 16384,
        (2, true) => 8192,
        (3, true) => 4096,
        _ => 2048,
    }
}

/// Deliver one Ethernet frame into the RX ring.
pub fn deliver_rx(eth: &[u8], translate: &impl Fn(u64) -> Option<u64>) -> bool {
    if !enabled() || eth.len() < 14 {
        return false;
    }
    let snap = with_e1000e(|e| {
        let rss_on = e.mrqc & 0x3 == 1;
        let (q, rss_type, rss_hash, cpu_idx) = if rss_on {
            rss_queue(e, eth)
        } else {
            (legacy_rx_queue(e), 0, 0, 0)
        };
        (
            e.rctl,
            e.rfctl,
            q,
            e.rxq[q].rdba,
            e.rxq[q].rdlen,
            e.rxq[q].rdh,
            e.rxq[q].rdt,
            rx_accept(e, eth),
            rss_type,
            rss_hash,
            cpu_idx,
            e.mrqc,
            e.reta[0],
            e.ivar,
        )
    });
    let (rctl, rfctl, q, rdba, rdlen, rdh, rdt, accept, rss_type, rss_hash, cpu_idx, mrqc, reta0, ivar) =
        snap;
    if rctl & 2 != 0 && rdlen >= 16 && rdba != 0 && rdh == rdt && accept {
        RX_DROPPED_FULL.fetch_add(1, Ordering::Relaxed);
    }
    if rctl & 2 == 0 || rdlen < 16 || rdba == 0 || rdh == rdt || !accept {
        return false;
    }
    let n_desc = rdlen / 16;
    if n_desc == 0 {
        return false;
    }
    let mut desc = [0u8; 16];
    let desc_gpa = rdba + u64::from(rdh % n_desc) * 16;
    if !read_bytes(translate, desc_gpa, &mut desc) {
        return false;
    }
    // B18: a policed frame is consumed, so the caller keeps draining.
    if !crate::mgmt::guest_quota::net_admit(false, eth.len()) {
        return true;
    }
    let buf = u64::from_le_bytes(desc[0..8].try_into().unwrap());
    let max = rx_buf_size(rctl);
    let secrc = rctl & (1 << 26) != 0;
    let body = eth.len().min(max);
    if buf == 0 || !write_bytes(translate, buf, &eth[..body]) {
        return false;
    }
    let padded = if body < 60 && max >= 60 {
        if !write_bytes(translate, buf + body as u64, &ZERO_PAD[..60 - body]) {
            return false;
        }
        60
    } else {
        body
    };
    let mut copy = padded;
    if !secrc && padded + 4 <= max && write_bytes(translate, buf + padded as u64, &[0u8; 4]) {
        copy = padded + 4;
    }
    let ext = ((rctl >> 10) & 3) == 1 || (rfctl & (1 << 15)) != 0;
    if ext {
        desc = [0u8; 16];
        if rss_type != 0 {
            let info = (u32::from(rss_type) & 0xF) | (u32::from(cpu_idx & 0x1F) << 8);
            desc[0..4].copy_from_slice(&info.to_le_bytes());
            desc[4..8].copy_from_slice(&rss_hash.to_le_bytes());
        }
        desc[8..12].copy_from_slice(&0x0000_0003u32.to_le_bytes());
        desc[12..14].copy_from_slice(&(copy as u16).to_le_bytes());
        desc[14..16].copy_from_slice(&[0, 0]);
    } else {
        desc[8..10].copy_from_slice(&(copy as u16).to_le_bytes());
        desc[10..12].copy_from_slice(&[0, 0]);
        desc[12] = 0x03;
        desc[13] = 0;
        desc[14..16].copy_from_slice(&[0, 0]);
    }
    if !write_bytes(translate, desc_gpa, &desc) {
        return false;
    }
    let irq = with_e1000e(|e| {
        e.rxq[q].rdh = (e.rxq[q].rdh + 1) % n_desc;
        if q == 0 {
            e.icr |= ICR_RXT0 | ICR_RXQ0;
        } else {
            e.icr |= ICR_RXT0 | ICR_RXQ1;
        }
        e.gprc = e.gprc.wrapping_add(1);
        e.gorcl = e.gorcl.wrapping_add(copy as u32);
        #[cfg(test)]
        {
            if q == 0 {
                RXQ0_FRAMES.fetch_add(1, Ordering::Relaxed);
            } else {
                RXQ1_FRAMES.fetch_add(1, Ordering::Relaxed);
            }
        }
        eval_irq(e)
    });
    apply_irq(irq);
    RX_FRAMES.fetch_add(1, Ordering::Relaxed);
    b13d16_note_rx_first(copy, rctl);
    if rss_type != 0 {
        b13d16_note_rss(mrqc, reta0, ivar, rss_type, q, cpu_idx);
    }
    true
}

fn csum16(buf: &[u8], start: usize, end_incl: usize) -> u16 {
    if start >= buf.len() {
        return 0xFFFF;
    }
    let end = end_incl.min(buf.len().saturating_sub(1));
    let mut sum = 0u32;
    let mut i = start;
    while i + 1 <= end {
        sum += u32::from(u16::from_be_bytes([buf[i], buf[i + 1]]));
        i += 2;
    }
    if i <= end {
        sum += u32::from(buf[i]) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

fn write_csum(buf: &mut [u8], off: usize, csum: u16) {
    if off + 1 < buf.len() {
        buf[off] = (csum >> 8) as u8;
        buf[off + 1] = csum as u8;
    }
}

fn tcp_csum_ipv4(seg: &[u8], ip_off: usize, tcp_off: usize) -> u16 {
    if ip_off + 20 > seg.len() || tcp_off >= seg.len() {
        return 0;
    }
    let tcp_len = (seg.len() - tcp_off) as u16;
    let mut sum = 0u32;
    let mut add = |b0: u8, b1: u8| {
        sum += u32::from(u16::from_be_bytes([b0, b1]));
    };
    add(seg[ip_off + 12], seg[ip_off + 13]);
    add(seg[ip_off + 14], seg[ip_off + 15]);
    add(seg[ip_off + 16], seg[ip_off + 17]);
    add(seg[ip_off + 18], seg[ip_off + 19]);
    add(0, 6);
    add((tcp_len >> 8) as u8, tcp_len as u8);
    let mut i = tcp_off;
    while i + 1 < seg.len() {
        add(seg[i], seg[i + 1]);
        i += 2;
    }
    if i < seg.len() {
        add(seg[i], 0);
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

fn tcp_csum_ipv6(seg: &[u8], ip_off: usize, tcp_off: usize) -> u16 {
    if ip_off + 40 > seg.len() || tcp_off >= seg.len() {
        return 0;
    }
    let tcp_len = (seg.len() - tcp_off) as u32;
    let mut sum = 0u32;
    let mut i = ip_off + 8;
    while i + 1 < ip_off + 40 {
        sum += u32::from(u16::from_be_bytes([seg[i], seg[i + 1]]));
        i += 2;
    }
    sum += 6;
    sum += tcp_len;
    let mut j = tcp_off;
    while j + 1 < seg.len() {
        sum += u32::from(u16::from_be_bytes([seg[j], seg[j + 1]]));
        j += 2;
    }
    if j < seg.len() {
        sum += u32::from(seg[j]) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

fn ipv4_csum_end(buf: &[u8], ip_off: usize, ipcse: u16) -> usize {
    if ipcse != 0 {
        return (ipcse as usize).min(buf.len().saturating_sub(1));
    }
    if ip_off < buf.len() && (buf[ip_off] >> 4) == 4 {
        let ihl = ((buf[ip_off] & 0x0F) as usize) * 4;
        if ihl >= 20 && ip_off + ihl <= buf.len() {
            return ip_off + ihl - 1;
        }
    }
    buf.len().saturating_sub(1)
}

enum TsoSend {
    Sent,
    Held,
    Discarded,
    Reset,
}

fn send_tso_segment(
    seg: &[u8],
    translate: &impl Fn(u64) -> Option<u64>,
    s: usize,
    snap_gen: u64,
    reset_gen: u64,
    packet_retries: &mut u32,
    retry_used: &mut u64,
) -> TsoSend {
    // B18: police once per segment, outside the retry loop.
    if !crate::mgmt::guest_quota::net_admit(true, seg.len()) {
        return TsoSend::Sent;
    }
    let mut seg_retries = 0u32;
    #[cfg(not(test))]
    let hz = {
        let hz = crate::boot::raynu_f_flag::tsc_hz();
        if hz < 1_000_000 {
            2_000_000_000
        } else {
            hz
        }
    };
    #[cfg(not(test))]
    let mut retry_start = 0u64;
    loop {
        let ok = send_frame(seg, translate);
        let (slot_ok, rst_ok) = completion_live(s, snap_gen, reset_gen);
        if !slot_ok {
            return TsoSend::Discarded;
        }
        if !rst_ok {
            return TsoSend::Reset;
        }
        if ok {
            #[cfg(not(test))]
            if retry_start != 0 {
                *retry_used =
                    retry_used.saturating_add(crate::arch::cpu::rdtsc().wrapping_sub(retry_start));
            }
            return TsoSend::Sent;
        }
        #[cfg(test)]
        {
            let _ = retry_used;
            if seg_retries >= 8 || *packet_retries >= 32 {
                return TsoSend::Held;
            }
        }
        #[cfg(not(test))]
        {
            let now = crate::arch::cpu::rdtsc();
            if retry_start == 0 {
                retry_start = now;
            }
            let seg_elapsed = now.wrapping_sub(retry_start);
            let packet_elapsed = retry_used.saturating_add(seg_elapsed);
            if seg_elapsed >= hz / 5_000 || packet_elapsed >= hz / 1_000 {
                *retry_used = packet_elapsed;
                return TsoSend::Held;
            }
            core::hint::spin_loop();
        }
        seg_retries = seg_retries.saturating_add(1);
        *packet_retries = packet_retries.saturating_add(1);
    }
}

fn send_frame(eth: &[u8], translate: &impl Fn(u64) -> Option<u64>) -> bool {
    #[cfg(test)]
    {
        if TEST_TX_HOLD_ONCE.swap(false, Ordering::AcqRel) {
            return false;
        }
        let rem = TEST_TX_HOLD_REM.load(Ordering::Acquire);
        if rem > 0 {
            TEST_TX_HOLD_REM.store(rem - 1, Ordering::Release);
            return false;
        }
        let _ = translate;
        let n = eth.len().min(2048);
        // SAFETY: test capture buffer for this slot.
        unsafe {
            (&mut (*TEST_TX_FRAME.p()).0)[..n].copy_from_slice(&eth[..n]);
            let slot = TEST_TX_COUNT.load(Ordering::Acquire);
            if slot < TEST_TX_FRAME_CAP {
                (&mut (*TEST_TX_FRAMES.p()).0)[slot][..n].copy_from_slice(&eth[..n]);
                TEST_TX_LENS[slot].store(n, Ordering::Release);
                TEST_TX_COUNT.store(slot + 1, Ordering::Release);
            }
        }
        TEST_TX_LEN.store(n, Ordering::Release);
        if TEST_BUMP_GEN_DURING_TX.swap(false, Ordering::AcqRel) {
            slot::bump_slot_gen(slot::current());
        }
        if TEST_BUMP_RESET_DURING_TX.swap(false, Ordering::AcqRel) {
            bump_reset_gen();
            let _ = mmio_write(
                bar0_gpa().unwrap_or(GUEST_E1000E_BAR0_DEFAULT) + 0x0400,
                4,
                2,
            );
            let _ = mmio_write(
                bar0_gpa().unwrap_or(GUEST_E1000E_BAR0_DEFAULT) + 0x3810,
                4,
                1,
            );
            let _ = mmio_write(
                bar0_gpa().unwrap_or(GUEST_E1000E_BAR0_DEFAULT) + 0x3818,
                4,
                u64::from(TEST_RESET_REARM_TDT.load(Ordering::Acquire)),
            );
            E1000E_TX_RECHECK.store(true, Ordering::Release);
        }
        return true;
    }
    #[cfg(not(test))]
    {
        matches!(
            crate::devices::guest_virtio_net::tx_eth_frame(eth, translate),
            crate::mgmt::bcm5720_mmio::EgressSend::Sent(_)
        )
    }
}

fn completion_live(s: usize, snap_gen: u64, reset_gen: u64) -> (bool, bool) {
    let slot_ok = crate::devices::guest_virtio_blk::completion_still_live(s, snap_gen);
    let rst_ok = E1000E_RESET_GEN.of(s).load(Ordering::Acquire) == reset_gen;
    (slot_ok, rst_ok)
}

fn tdwba_writeback(translate: &impl Fn(u64) -> Option<u64>, tdh: u32, tdwbal: u32, tdwbah: u32) {
    if tdwbal & 1 == 0 {
        return;
    }
    let gpa = (u64::from(tdwbah) << 32) | u64::from(tdwbal & !3);
    if gpa == 0 {
        return;
    }
    let _ = write_bytes(translate, gpa, &tdh.to_le_bytes());
}

fn advance_tdh(q: usize, n_desc: u32) -> (u32, u32, u32) {
    with_e1000e(|e| {
        e.txq[q].tdh = (e.txq[q].tdh + 1) % n_desc;
        (e.txq[q].tdh, e.txq[q].tdwbal, e.txq[q].tdwbah)
    })
}

/// Drain both TX rings. Completions discarded after a slot change return [`DrainOutcome::Discarded`].
pub fn drain_tx(translate: impl Fn(u64) -> Option<u64>) -> DrainOutcome {
    if E1000E_TX_IN_FLIGHT.swap(true, Ordering::AcqRel) {
        E1000E_TX_RECHECK.store(true, Ordering::Release);
        return DrainOutcome::Done;
    }
    struct ClearTxFlight;
    impl Drop for ClearTxFlight {
        fn drop(&mut self) {
            E1000E_TX_IN_FLIGHT.store(false, Ordering::Release);
        }
    }
    let _flight = ClearTxFlight;
    for _ in 0..8 {
        for q in 0..2 {
            if drain_tx_queue(q, &translate) == DrainOutcome::Discarded {
                return DrainOutcome::Discarded;
            }
        }
        if !E1000E_TX_RECHECK.swap(false, Ordering::AcqRel) {
            break;
        }
    }
    DrainOutcome::Done
}

fn drain_tx_queue(q: usize, translate: &impl Fn(u64) -> Option<u64>) -> DrainOutcome {
    let mut n = 0u32;
    loop {
        if n >= 512 {
            break;
        }
        let snap = with_e1000e(|e| {
            (
                e.txq[q].tdba,
                e.txq[q].tdlen,
                e.txq[q].tdh,
                e.txq[q].tdt,
                e.tctl,
                e.txq[q].tx_ctx,
                e.txq[q].tx_len,
                e.txq[q].tx_ixsm,
                e.txq[q].tx_txsm,
                e.txq[q].tx_tse,
            )
        });
        let (tdba, tdlen, tdh, tdt, tctl, ctx, mut flen, mut ixsm, mut txsm, mut tse) = snap;
        if (tctl & 2) == 0 || tdlen < 16 || tdba == 0 || tdh == tdt {
            break;
        }
        let n_desc = tdlen / 16;
        if n_desc == 0 {
            break;
        }
        if n >= n_desc.min(512) {
            break;
        }
        let mut raw = [0u8; 16];
        if !read_bytes(&translate, tdba + u64::from(tdh % n_desc) * 16, &mut raw) {
            break;
        }
        let cmd_type = u32::from_le_bytes(raw[8..12].try_into().unwrap());
        let cmd = raw[11];
        let dext = cmd & 0x20 != 0 || cmd_type & (1 << 29) != 0;
        let dtyp = ((cmd_type >> 20) & 0xF) as u8;
        let context = dext && dtyp == 0;
        if dext && dtyp != 0 && dtyp != 1 {
            let (head, bal, bah) = advance_tdh(q, n_desc);
            tdwba_writeback(&translate, head, bal, bah);
            n += 1;
            continue;
        }
        if context {
            let ctx = TxCtx {
                ipcss: raw[0],
                ipcso: raw[1],
                ipcse: u16::from_le_bytes([raw[2], raw[3]]),
                tucss: raw[4],
                tucso: raw[5],
                tucse: u16::from_le_bytes([raw[6], raw[7]]),
                is_tcp: raw[11] & 1 != 0,
                is_ip: raw[11] & 2 != 0,
                hdrlen: raw[13],
                mss: u16::from_le_bytes([raw[14], raw[15]]),
            };
            let rs = cmd & 0x08 != 0 || cmd_type & (1 << 27) != 0;
            if rs {
                raw[12] |= 1;
                let _ = write_bytes(&translate, tdba + u64::from(tdh % n_desc) * 16, &raw);
            }
            let (head, bal, bah) = with_e1000e(|e| {
                e.txq[q].tx_ctx = ctx;
                e.txq[q].tdh = (e.txq[q].tdh + 1) % n_desc;
                (e.txq[q].tdh, e.txq[q].tdwbal, e.txq[q].tdwbah)
            });
            tdwba_writeback(&translate, head, bal, bah);
            n += 1;
            continue;
        }
        let addr = u64::from_le_bytes(raw[0..8].try_into().unwrap());
        let dlen = if dext {
            (cmd_type & 0xF_FFFF) as usize
        } else {
            u16::from_le_bytes([raw[8], raw[9]]) as usize
        };
        let eop = cmd & 1 != 0 || cmd_type & (1 << 24) != 0;
        let rs = cmd & 0x08 != 0 || cmd_type & (1 << 27) != 0;
        if dext && dtyp == 1 {
            let olinfo = u32::from_le_bytes(raw[12..16].try_into().unwrap());
            ixsm |= (olinfo & 0x100 != 0) || (raw[13] & 1 != 0);
            txsm |= (olinfo & 0x200 != 0) || (raw[13] & 2 != 0);
            tse |= (cmd & 0x04 != 0) || (cmd_type & (1 << 26) != 0);
        }
        let cap = if tse { TX_TSO_MAX } else { TX_MAX };
        let take = dlen.min(cap.saturating_sub(flen));
        if take != 0 && addr != 0 {
            let buf = tx_buf_mut(q);
            if !read_bytes(&translate, addr, &mut buf[flen..flen + take]) {
                break;
            }
            flen += take;
        }
        if eop {
            let hdrlen = ctx.hdrlen as usize;
            let do_tso = tse && ctx.mss > 0 && hdrlen >= 54 && hdrlen < flen && hdrlen < TX_MAX;
            if do_tso {
                let seg_mss = (ctx.mss as usize).min(TX_MAX - hdrlen);
                if seg_mss != 0 {
                    let ip_off = ctx.ipcss as usize;
                    let tcp_off = ctx.tucss as usize;
                    let (base_id, base_seq, base_flags) = {
                        let buf = tx_buf_mut(q);
                        let id = if ctx.is_ip && ip_off + 6 <= flen {
                            u16::from_be_bytes([buf[ip_off + 4], buf[ip_off + 5]])
                        } else {
                            0
                        };
                        let seq = if tcp_off + 8 <= flen {
                            u32::from_be_bytes([
                                buf[tcp_off + 4],
                                buf[tcp_off + 5],
                                buf[tcp_off + 6],
                                buf[tcp_off + 7],
                            ])
                        } else {
                            0
                        };
                        let flags = if tcp_off + 14 <= flen {
                            buf[tcp_off + 13]
                        } else {
                            0
                        };
                        (id, seq, flags)
                    };
                    let mut off = 0usize;
                    let mut seg_idx = 0u16;
                    let mut tso_abort = false;
                    let mut packet_retries = 0u32;
                    let mut retry_used = 0u64;
                    while hdrlen + off < flen {
                        let chunk = (flen - hdrlen - off).min(seg_mss);
                        let mut seg = [0u8; TX_MAX];
                        let mut seg_len = hdrlen + chunk;
                        {
                            let buf = tx_buf_mut(q);
                            seg[..hdrlen].copy_from_slice(&buf[..hdrlen]);
                            seg[hdrlen..seg_len]
                                .copy_from_slice(&buf[hdrlen + off..hdrlen + off + chunk]);
                        }
                        let is_first = off == 0;
                        let is_last = hdrlen + off + chunk >= flen;
                        if ctx.is_ip {
                            if ip_off + 20 <= seg_len {
                                let tot = (seg_len - ip_off) as u16;
                                seg[ip_off + 2..ip_off + 4].copy_from_slice(&tot.to_be_bytes());
                                let id = base_id.wrapping_add(seg_idx);
                                seg[ip_off + 4..ip_off + 6].copy_from_slice(&id.to_be_bytes());
                            }
                            let ipcso = ctx.ipcso as usize;
                            if ipcso + 1 < seg_len {
                                seg[ipcso] = 0;
                                seg[ipcso + 1] = 0;
                            }
                            let end = ipv4_csum_end(&seg[..seg_len], ip_off, ctx.ipcse);
                            let c = csum16(&seg[..seg_len], ctx.ipcss as usize, end);
                            write_csum(&mut seg[..seg_len], ipcso, c);
                        } else if ip_off + 40 <= seg_len {
                            let plen = (seg_len - ip_off - 40) as u16;
                            seg[ip_off + 4..ip_off + 6].copy_from_slice(&plen.to_be_bytes());
                        }
                        if ctx.is_tcp && tcp_off + 20 <= seg_len {
                            let seq = base_seq.wrapping_add(off as u32);
                            seg[tcp_off + 4..tcp_off + 8].copy_from_slice(&seq.to_be_bytes());
                            let mut flags = base_flags;
                            if !is_last {
                                flags &= !(0x01 | 0x08);
                            }
                            if !is_first {
                                flags &= !0x80;
                            }
                            seg[tcp_off + 13] = flags;
                            let tucso = ctx.tucso as usize;
                            if tucso + 1 < seg_len {
                                seg[tucso] = 0;
                                seg[tucso + 1] = 0;
                            }
                            let c = if ctx.is_ip {
                                tcp_csum_ipv4(&seg[..seg_len], ip_off, tcp_off)
                            } else {
                                tcp_csum_ipv6(&seg[..seg_len], ip_off, tcp_off)
                            };
                            write_csum(&mut seg[..seg_len], tucso, c);
                        }
                        if tctl & (1 << 3) != 0 && seg_len < 60 {
                            seg[seg_len..60].fill(0);
                            seg_len = 60;
                        }
                        let s = slot::current();
                        let snap_gen = slot::slot_gen(s);
                        let reset_gen = E1000E_RESET_GEN.of(s).load(Ordering::Acquire);
                        match send_tso_segment(
                            &seg[..seg_len],
                            &translate,
                            s,
                            snap_gen,
                            reset_gen,
                            &mut packet_retries,
                            &mut retry_used,
                        ) {
                            TsoSend::Discarded => return DrainOutcome::Discarded,
                            TsoSend::Reset => {
                                tso_abort = true;
                                break;
                            }
                            TsoSend::Sent => {
                                TX_FRAMES.fetch_add(1, Ordering::Relaxed);
                            }
                            TsoSend::Held => {
                                TX_HELD.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        TX_TSO_SEGS.fetch_add(1, Ordering::Relaxed);
                        b13d16_note_tx_first(seg_len, tctl);
                        off += chunk;
                        seg_idx = seg_idx.wrapping_add(1);
                    }
                    if tso_abort {
                        break;
                    }
                }
            } else {
                if tctl & (1 << 3) != 0 && flen < 60 {
                    tx_buf_mut(q)[flen..60].fill(0);
                    flen = 60;
                }
                {
                    let buf = tx_buf_mut(q);
                    if ixsm {
                        let off = ctx.ipcso as usize;
                        if off + 1 < flen {
                            buf[off] = 0;
                            buf[off + 1] = 0;
                        }
                        let end = ipv4_csum_end(&buf[..flen], ctx.ipcss as usize, ctx.ipcse);
                        let c = csum16(buf, ctx.ipcss as usize, end);
                        write_csum(buf, off, c);
                    }
                    if txsm {
                        let end = if ctx.tucse == 0 {
                            flen.saturating_sub(1)
                        } else {
                            (ctx.tucse as usize).min(flen.saturating_sub(1))
                        };
                        let mut c = csum16(buf, ctx.tucss as usize, end);
                        if !ctx.is_tcp && c == 0 {
                            c = 0xFFFF;
                        }
                        write_csum(buf, ctx.tucso as usize, c);
                    }
                    if !dext && cmd & 0x04 != 0 {
                        let css = raw[14] as usize;
                        let cso = raw[10] as usize;
                        let c = csum16(buf, css, flen.saturating_sub(1));
                        write_csum(buf, cso, c);
                    }
                }
                let s = slot::current();
                let snap_gen = slot::slot_gen(s);
                let reset_gen = E1000E_RESET_GEN.of(s).load(Ordering::Acquire);
                let frame_len = flen.min(TX_MAX);
                // B18: a policed frame completes like a sent one.
                let ok = !crate::mgmt::guest_quota::net_admit(true, frame_len)
                    || send_frame(&tx_buf_mut(q)[..frame_len], &translate);
                let (slot_ok, rst_ok) = completion_live(s, snap_gen, reset_gen);
                if !slot_ok {
                    return DrainOutcome::Discarded;
                }
                if !rst_ok {
                    break;
                }
                if ok {
                    TX_FRAMES.fetch_add(1, Ordering::Relaxed);
                } else {
                    TX_HELD.fetch_add(1, Ordering::Relaxed);
                }
                b13d16_note_tx_first(frame_len, tctl);
            }
            if rs {
                raw[12] |= 1;
                let _ = write_bytes(&translate, tdba + u64::from(tdh % n_desc) * 16, &raw);
            }
            let frame_len = flen;
            let (irq, head, bal, bah) = with_e1000e(|e| {
                e.txq[q].tdh = (e.txq[q].tdh + 1) % n_desc;
                e.txq[q].tx_len = 0;
                e.txq[q].tx_ixsm = false;
                e.txq[q].tx_txsm = false;
                e.txq[q].tx_tse = false;
                if q == 0 {
                    e.icr |= ICR_TXDW | ICR_TXQ0;
                } else {
                    e.icr |= ICR_TXDW | ICR_TXQ1;
                }
                e.gptc = e.gptc.wrapping_add(1);
                e.gotcl = e.gotcl.wrapping_add(frame_len as u32);
                (eval_irq(e), e.txq[q].tdh, e.txq[q].tdwbal, e.txq[q].tdwbah)
            });
            tdwba_writeback(&translate, head, bal, bah);
            apply_irq(irq);
        } else {
            if rs {
                raw[12] |= 1;
                let _ = write_bytes(&translate, tdba + u64::from(tdh % n_desc) * 16, &raw);
            }
            let (head, bal, bah) = with_e1000e(|e| {
                e.txq[q].tx_len = flen;
                e.txq[q].tx_ixsm = ixsm;
                e.txq[q].tx_txsm = txsm;
                e.txq[q].tx_tse = tse;
                e.txq[q].tdh = (e.txq[q].tdh + 1) % n_desc;
                (e.txq[q].tdh, e.txq[q].tdwbal, e.txq[q].tdwbah)
            });
            tdwba_writeback(&translate, head, bal, bah);
        }
        n += 1;
    }
    DrainOutcome::Done
}

#[cfg(test)]
pub fn icr() -> u32 {
    with_e1000e(|e| e.icr)
}

#[cfg(test)]
pub fn rdh() -> u32 {
    with_e1000e(|e| e.rxq[0].rdh)
}

#[cfg(test)]
pub fn tdh() -> u32 {
    with_e1000e(|e| e.txq[0].tdh)
}

#[cfg(test)]
pub fn bar0_unk_n() -> u32 {
    B13D16_BAR0_UNK_N.load(Ordering::Acquire)
}

#[cfg(test)]
pub fn rss_classify_for_test(eth: &[u8]) -> (u8, u32) {
    with_e1000e(|e| rss_classify(e, eth))
}

#[cfg(test)]
pub fn rxq_frames() -> (u64, u64) {
    (
        RXQ0_FRAMES.load(Ordering::Relaxed),
        RXQ1_FRAMES.load(Ordering::Relaxed),
    )
}

#[cfg(test)]
pub fn pba() -> u8 {
    with_e1000e(|e| e.pba)
}

#[cfg(test)]
pub fn eeprom_word(i: usize) -> u16 {
    with_e1000e(|e| e.eeprom[i])
}

#[cfg(test)]
pub fn tx_capture() -> Vec<u8> {
    let n = TEST_TX_LEN.load(Ordering::Acquire);
    // SAFETY: test capture.
    unsafe { (&(*TEST_TX_FRAME.p()).0)[..n].to_vec() }
}

#[cfg(test)]
pub fn tx_captures() -> Vec<Vec<u8>> {
    let n = TEST_TX_COUNT.load(Ordering::Acquire).min(TEST_TX_FRAME_CAP);
    let mut out = Vec::new();
    for i in 0..n {
        let len = TEST_TX_LENS[i].load(Ordering::Acquire);
        // SAFETY: test capture ring.
        unsafe {
            out.push((&(*TEST_TX_FRAMES.p()).0)[i][..len].to_vec());
        }
    }
    out
}

#[cfg(test)]
pub fn tx_capture_reset() {
    TEST_TX_COUNT.store(0, Ordering::Release);
    TEST_TX_LEN.store(0, Ordering::Release);
    TEST_TX_HOLD_ONCE.store(false, Ordering::Release);
    TEST_TX_HOLD_REM.store(0, Ordering::Release);
}

crate::devices::snap_codec::snap_hooks!(b"E1KE");
crate::devices::snap_codec::snap_struct!(MsixEnt { addr, data, masked });
crate::devices::snap_codec::snap_struct!(TxCtx {
    ipcss, ipcso, ipcse, tucss, tucso, tucse, is_tcp, is_ip, hdrlen, mss
});
crate::devices::snap_codec::snap_struct!(TxQueue {
    tdba, tdlen, tdh, tdt, tdwbal, tdwbah, tidv, txdctl, tadv, tarc, tx_ctx, tx_len, tx_ixsm,
    tx_txsm, tx_tse
});
crate::devices::snap_codec::snap_struct!(RxQueue { rdba, rdlen, rdh, rdt, rdtr, rxdctl, radv });

/// B16: registers, rings, filters, and any half-assembled TX frame. The
/// guest driver keeps the MAC it booted with, so another MAC is refused.
fn snap_walk(io: &mut crate::devices::snap_codec::SnapIo<'_>) {
    use crate::devices::snap_codec::snap_f;
    let on = enabled();
    io.same(on);
    if on {
        io.same(MAC_CACHED.load(Ordering::Acquire));
    } else {
        io.a(&*MAC_CACHED);
    }
    let stale_carrier = with_e1000e(|e| {
        for (i, q) in e.txq.iter_mut().enumerate() {
            let got = io.fv(q, |q| q.tx_len <= TX_TSO_MAX);
            if got.tx_len <= TX_TSO_MAX {
                io.bytes(&mut tx_buf_mut(i)[..got.tx_len]);
            }
        }
        snap_f!(io, e.pci_addr, e.pci_cmd, e.bar0, e.bar3, e.bar0_probing, e.bar3_probing,
            e.irq_line, e.pmcsr, e.msix_ctrl, e.msix, e.pba, e.devctl, e.lnkctl, e.intx, e.ctrl,
            e.ctrl_ext, e.eerd, e.mdic, e.icr, e.itr, e.ims, e.iam, e.eiac, e.ivar, e.eitr,
            e.ledctl, e.manc, e.gcr_ext, e.rctl, e.tctl, e.tipg, e.rxcsum, e.rfctl, e.rxq, e.mrqc,
            e.reta, e.rssrk, e.vet, e.ait, e.ert, e.wuc, e.wufc, e.fcal, e.fcah, e.fct, e.fcttv,
            e.fcrtl, e.fcrth, e.ral, e.rah, e.mta, e.eeprom, e.phy, e.extcnf, e.swsm, e.pba_reg,
            e.gprc, e.gptc, e.gorcl, e.gotcl);
        (e.phy[1] == 0x796D) != carrier_up()
    });
    if io.loading() {
        bump_reset_gen();
        E1000E_TX_RECHECK.store(false, Ordering::Release);
        if on {
            let s = slot::current();
            CARRIER_DIRTY[s].store(stale_carrier, Ordering::Release);
            crate::devices::guest_virtio_net::stage_clear_slot(s);
        }
    }
}

#[cfg(test)]
mod snap_test {
    use super::*;

    #[test]
    fn e1000e_snapshot_round_trips() {
        slot::with_slot(2, || {
            reset();
            enable();
            with_e1000e(|e| {
                e.rctl = 0x402;
                e.rxq[1].rdba = 0x4000;
                e.rxq[1].rdlen = 256;
                e.txq[0].tx_len = 5;
                e.txq[0].tx_ctx.mss = 1400;
                e.mta[100] = 7;
            });
            tx_buf_mut(0)[..5].copy_from_slice(b"frame");
            let n = crate::devices::snap_codec::testkit::round_trip(
                snapshot_save,
                snapshot_check,
                snapshot_restore,
                || {
                    reset_runtime();
                    tx_buf_mut(0)[..5].fill(0);
                },
            );
            assert_eq!(&tx_buf_mut(0)[..5], b"frame");
            let mut rec = vec![0u8; n];
            snapshot_save(&mut rec).unwrap();
            MAC_CACHED.fetch_xor(2, Ordering::AcqRel);
            assert!(!snapshot_check(&rec), "another MAC is refused");
            reset();
        });
    }
}

#[cfg(test)]
#[path = "guest_e1000e_test.rs"]
mod guest_e1000e_test;
