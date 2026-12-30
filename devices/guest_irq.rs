//! Guest-UEFI PIC + IOAPIC for Stage 46 product ISO (outside Proven Core).
//!
//! Pillar: [Z]
//! Proven Core: **outside** (ADR-002 / ADR-014)
//! VERIFICATION: L1 (runtime + host tests)
//!
//! Lab El Torito keeps 8259 RAZ/WI. A real distro installer (Linux virtio_blk
//! / libata) waits on interrupts: virtio INTx (i440FX slot 2 INTA → GSI 17,
//! slot 3 INTA → GSI 18, plus PCI interrupt line 11 as IOAPIC pin 11 when
//! the guest has no ACPI `_PRT`), ATA IRQ 14, and PIT IRQ 0 (jiffies under
//! `noapic`). IOAPIC delivery latches `lapic_virt` IRR (product ISO
//! `try_inject_guest_irq`) so Linux EOI matches. This module is live only
//! while the product ISO window is armed. Host/CI never prints `ISO-INSTALL-OK`.

use crate::guest::slot::PerGuest;
use crate::per_guest;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

/// IOAPIC MMIO window (QEMU/ICH).
pub const IOAPIC_GPA: u64 = 0xFEC0_0000;
pub const IOAPIC_SIZE: u64 = 0x1000;
pub const IOAPIC_PINS: usize = 24;
/// QEMU version 0x11, 24 pins (`(24-1)<<16 | 0x11`).
pub const IOAPIC_VERSION: u32 = 0x0017_0011;
/// ISA ATA / ATAPI.
pub const ATA_GSI: u8 = 14;
/// i440FX slot 2 INTA: `pirq = (pin + slot - 1) & 3` → PIRQB → GSI 16+1.
pub const VIRTIO_GSI: u8 = 17;
/// i440FX slot 3 INTA: `(0 + 3 - 1) & 3` → PIRQC → GSI 16+2.
pub const VIRTIO_ISO_GSI: u8 = 18;
/// PIC fallback for PCI INTx when the guest has not remapped via IOAPIC.
pub const VIRTIO_PIC_IRQ: u8 = 11;
/// ISA COM1. PIC already prefers IRQ 4 over PIT; IOAPIC must match.
pub const UART_GSI: u8 = 4;
/// ISA COM2. B11 guest agent. IRQ 3. PIC and IOAPIC both see it.
pub const UART2_GSI: u8 = 3;
/// ISA i8042 keyboard. Edge IRQ 1. PIC and IOAPIC both see it.
pub const KBC_GSI: u8 = 1;
/// ISA i8042 AUX / PS/2 mouse. Edge IRQ 12. PIC and IOAPIC both see it.
pub const MOUSE_GSI: u8 = 12;
/// i440FX slot 6 INTA. PCI IRQ 10 / GSI 10.
pub const NVME_GSI: u8 = 10;
/// i440FX slot 7 INTA. PCI IRQ 5 / GSI 5 (`e1000e`).
pub const E1000E_GSI: u8 = 5;
/// ISA PIT. Linux `noapic` uses PIC IRQ 0 for jiffies / HLT wakeup.
pub const PIT_IRQ: u8 = 0;
/// MADT IRQ0 ISO GSI 2 (8259 cascade pin). Do not raise PIC IRQ 2.
pub const PIT_IOAPIC_GSI: u8 = 2;
/// IOAPIC pins that must beat PIT pin 2. Sequential peek 0..23 would
/// always take virtual-wire GSI 2 and starve ATA/virtio/UART.
/// IOAPIC I/O over PIT. firmware virtual-wire GSI 14. Not `ISO-INSTALL-OK`.
const IOAPIC_IO_PINS: [u8; 10] = [
    ATA_GSI,
    VIRTIO_GSI,
    VIRTIO_ISO_GSI,
    VIRTIO_PIC_IRQ,
    UART_GSI,
    UART2_GSI,
    KBC_GSI,
    MOUSE_GSI,
    NVME_GSI,
    E1000E_GSI,
];

const RTE_MASK: u64 = 1 << 16;
/// IOAPIC RTE bit 15: 1 = level, 0 = edge.
const RTE_TRIG_LEVEL: u64 = 1 << 15;
/// IOAPIC RTE bit 14: remote IRR (in-service, wait for LAPIC EOI).
const RTE_REMOTE_IRR: u64 = 1 << 14;
/// IOAPIC RTE bit 11: 1 = logical destination, 0 = physical.
const RTE_DEST_LOGICAL: u64 = 1 << 11;
const PIC_SLAVE_IRQ: u8 = 2;

struct Pic {
    imr: u8,
    irr: u8,
    isr: u8,
    vector: u8,
    init: u8,
    expect_icw4: bool,
    ready: bool,
    read_isr: bool,
    /// ICW4 AEOI / firmware virtual-wire: INTA does not leave ISR set.
    aeoi: bool,
}

struct Ioapic {
    sel: u32,
    id: u32,
    redir: [u64; IOAPIC_PINS],
    irr: u32,
}

struct IrqChip {
    master: Pic,
    slave: Pic,
    ioapic: Ioapic,
}

impl Pic {
    const fn empty() -> Self {
        Self {
            imr: 0xFF,
            irr: 0,
            isr: 0,
            vector: 0x08,
            init: 0,
            expect_icw4: false,
            ready: false,
            read_isr: false,
            aeoi: false,
        }
    }
}

impl Ioapic {
    const fn empty() -> Self {
        Self {
            sel: 0,
            id: 0,
            redir: [RTE_MASK; IOAPIC_PINS],
            irr: 0,
        }
    }
}

impl IrqChip {
    const fn empty() -> Self {
        Self {
            master: Pic::empty(),
            slave: Pic::empty(),
            ioapic: Ioapic::empty(),
        }
    }
}

struct GuestIrq(core::cell::UnsafeCell<IrqChip>);

// SAFETY: exclusive access is enforced by `IRQ_LOCK`.
// KANI-TARGET: guest-UEFI IRQ chip mutex (outside Proven Core).
unsafe impl Sync for GuestIrq {}

static IRQ: PerGuest<GuestIrq> = per_guest!(GuestIrq(core::cell::UnsafeCell::new(IrqChip::empty())));
static IRQ_LOCK: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// Bumped when an IOAPIC RTE write changes the level-triggered vector bitmap.
static IOAPIC_EOI_BITMAP_GEN: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));

fn with_irq<R>(f: impl FnOnce(&mut IrqChip) -> R) -> R {
    while IRQ_LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: lock held; exclusive mutable access.
    // KANI-TARGET: guest-UEFI IRQ chip mutex (outside Proven Core).
    let out = unsafe { f(&mut *IRQ.0.get()) };
    IRQ_LOCK.store(false, Ordering::Release);
    out
}

/// Installed-disk Linux has no product ISO, so the IRQ chip stayed dark and
/// `raise_virtio` was a no-op. Set at RayNu-F Linux handoff.
static LINUX_DEV_IRQ: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));

/// True when device IRQs should be latched. Product ISO, or Linux handoff.
pub fn guest_irq_live(product_iso: bool, linux_handoff: bool) -> bool {
    product_iso || linux_handoff
}

fn product_live() -> bool {
    guest_irq_live(
        crate::devices::ide_cdrom::product_iso_window_armed(),
        LINUX_DEV_IRQ.load(Ordering::Acquire),
    )
}

/// Linux owns the VMCS. Virtio and the LAPIC timer can raise.
pub fn note_linux_dev_irq() {
    LINUX_DEV_IRQ.store(true, Ordering::Release);
}

static PREFER_PIT_ONCE: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static PREFER_PIT_HOLD: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// After PIC 11 is taken, the next peek/take prefers PIT if both are
/// pending **1:1 until** Alpine usbdelay finishes, then every third
/// PIC 11 (3:1) so apk overlay INTx and jiffies both move.
/// Iron `fc3053a` / `34148045050`: level INTx starved IRQ0 during
/// `usbdelay=30` (`n=1089`). Iron `c2cd099` / `34172103709`: stopping
/// yield after `media: ok` still froze apk at `n=1345`.
/// linux PIC IRQ11 yield PIT. linux PIC IRQ11 yield until mount.
/// linux PIC IRQ11 yield 3 after mount.
static IRQ11_YIELD_PIT: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static PIC11_SINCE_PIT: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(0));
static FIRMWARE_WIRE: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// Linux itself wrote IOAPIC pin 2. Firmware virtual-wire leftover does not
/// count — that leftover made iron `c61942b` skip PIC virtio (no
/// `linux PIC IRQ0`, apk `n=1345`). linux PIC before leftover GSI 2.
static LINUX_IOAPIC_GSI2: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// 8259 INTA counts for IRQ 0 (PIT) and IRQ 4 (COM1) since reset.
/// UART THRE chain telemetry.
static TAKE_IRQ0: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static TAKE_IRQ4: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// 8259 INTA count for slave IRQ 11 (virtio INTx) and [`raise_pit`] calls
/// since reset. M8.9 post-TX trace.
static TAKE_IRQ11: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static PIT_RAISES: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
/// OCW2 EOI writes per 8259 and the last OCW2 byte each one saw since
/// reset. Iron `0dcc1cea` left master ISR=1 / slave ISR=8 ten seconds after
/// the first frame; these say whether the guest ever wrote the EOI.
static EOI_MASTER: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static EOI_SLAVE: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static LAST_OCW2_MASTER: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(0));
static LAST_OCW2_SLAVE: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(0));

/// Both 8259s plus the INTA / PIT-raise / EOI counters. M8.9 post-TX trace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PicSnap {
    pub master: PicMasterSnap,
    pub slave_irr: u8,
    pub slave_imr: u8,
    pub slave_isr: u8,
    pub slave_ready: bool,
    pub take_irq11: u32,
    pub pit_raises: u32,
    pub eoi_master: u32,
    pub eoi_slave: u32,
    pub last_ocw2_master: u8,
    pub last_ocw2_slave: u8,
}

/// Snapshot both 8259s as the inject path sees them. Not `ISO-INSTALL-OK`.
pub fn pic_snap() -> PicSnap {
    with_irq(|c| PicSnap {
        master: PicMasterSnap {
            irr: c.master.irr,
            imr: c.master.imr,
            isr: c.master.isr,
            ready: c.master.ready,
            take_irq0: TAKE_IRQ0.load(Ordering::Acquire),
            take_irq4: TAKE_IRQ4.load(Ordering::Acquire),
        },
        slave_irr: c.slave.irr,
        slave_imr: c.slave.imr,
        slave_isr: c.slave.isr,
        slave_ready: c.slave.ready,
        take_irq11: TAKE_IRQ11.load(Ordering::Acquire),
        pit_raises: PIT_RAISES.load(Ordering::Acquire),
        eoi_master: EOI_MASTER.load(Ordering::Acquire),
        eoi_slave: EOI_SLAVE.load(Ordering::Acquire),
        last_ocw2_master: LAST_OCW2_MASTER.load(Ordering::Acquire),
        last_ocw2_slave: LAST_OCW2_SLAVE.load(Ordering::Acquire),
    })
}

/// Master 8259 registers plus INTA counts. UART THRE chain telemetry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PicMasterSnap {
    pub irr: u8,
    pub imr: u8,
    pub isr: u8,
    pub ready: bool,
    pub take_irq0: u32,
    pub take_irq4: u32,
}

/// Snapshot the master 8259 as the inject path sees it. Not `ISO-INSTALL-OK`.
pub fn pic_master_snap() -> PicMasterSnap {
    with_irq(|c| PicMasterSnap {
        irr: c.master.irr,
        imr: c.master.imr,
        isr: c.master.isr,
        ready: c.master.ready,
        take_irq0: TAKE_IRQ0.load(Ordering::Acquire),
        take_irq4: TAKE_IRQ4.load(Ordering::Acquire),
    })
}

pub fn reset() {
    LINUX_DEV_IRQ.store(false, Ordering::Release);
    PREFER_PIT_ONCE.store(false, Ordering::Release);
    PREFER_PIT_HOLD.store(false, Ordering::Release);
    IRQ11_YIELD_PIT.store(false, Ordering::Release);
    PIC11_SINCE_PIT.store(0, Ordering::Release);
    FIRMWARE_WIRE.store(false, Ordering::Release);
    LINUX_IOAPIC_GSI2.store(false, Ordering::Release);
    TAKE_IRQ0.store(0, Ordering::Release);
    TAKE_IRQ4.store(0, Ordering::Release);
    TAKE_IRQ11.store(0, Ordering::Release);
    IOAPIC_EOI_BITMAP_GEN.store(0, Ordering::Release);
    PIT_RAISES.store(0, Ordering::Release);
    EOI_MASTER.store(0, Ordering::Release);
    EOI_SLAVE.store(0, Ordering::Release);
    LAST_OCW2_MASTER.store(0, Ordering::Release);
    LAST_OCW2_SLAVE.store(0, Ordering::Release);
    with_irq(|c| *c = IrqChip::empty());
}

fn prefer_pit_priority() -> bool {
    PREFER_PIT_HOLD.load(Ordering::Acquire) || PREFER_PIT_ONCE.load(Ordering::Acquire)
}

/// Linux product-ISO I/O: deliver PIT once even if UART IRR is also set.
/// Consumed on the next PIT take. Overlay uses [`prefer_pit_hold`] instead
/// (`idle=poll` never HLT; once is gone before the next kick).
/// linux PIT prefer once. linux PIT once after DRIVER_OK.
/// linux HLT PIT during apk. linux PIT after DRIVER_OK until login.
/// Not `ISO-INSTALL-OK`.
pub fn prefer_pit_once() {
    PREFER_PIT_ONCE.store(true, Ordering::Release);
}

/// Hold PIT over UART until cleared. Not consumed on PIT take.
/// Virtio probe and apk overlay (`idle=poll`) need this; getty `login:`
/// clears it so auto-answer is not starved.
/// linux PIT hold until login. linux PIT prefer until DRIVER_OK.
/// Not `ISO-INSTALL-OK`.
pub fn prefer_pit_hold(need: bool) {
    PREFER_PIT_HOLD.store(need, Ordering::Release);
    if need {
        crate::devices::guest_serial_answer::note_overlay_hold();
    }
}

/// Prefer PIT over UART while virtio probe still needs kworker, or while
/// apk overlay has not reached getty `login:`. Iron `20e8b70` /
/// `34076175624` consumed PIT-once then froze at `n=1345`.
/// linux PIT prefer until DRIVER_OK. linux PIT hold until login.
/// Not `ISO-INSTALL-OK`.
pub fn prefer_pit_until_driver_ok(need: bool) {
    prefer_pit_hold(need);
}

/// True when GPA is the product-ISO IOAPIC 4 KiB window (not the HPET sink).
pub fn is_ioapic_gpa(gpa: u64) -> bool {
    product_live() && gpa >= IOAPIC_GPA && gpa < IOAPIC_GPA.wrapping_add(IOAPIC_SIZE)
}

/// Whole 2 MiB at `0xFEC00000` is a split PT when the product window is armed.
pub fn is_hpet_split_2m_gpa(gpa: u64) -> bool {
    product_live() && (gpa & !0x1F_FFFF) == crate::devices::guest_platform::HPET_SINK_PAGE
}

pub fn raise_ata() {
    raise_gsi(ATA_GSI);
}

pub fn lower_ata() {
    lower_gsi(ATA_GSI);
}

pub fn raise_virtio() {
    raise_gsi(VIRTIO_GSI);
    // PCI interrupt line is IRQ 11. Without ACPI `_PRT`, Linux unmasks
    // IOAPIC pin 11 (ISA identity), not pin 17.
    raise_gsi(VIRTIO_PIC_IRQ);
}

pub fn lower_virtio() {
    lower_gsi(VIRTIO_GSI);
    lower_gsi(VIRTIO_PIC_IRQ);
}

pub fn raise_virtio_iso() {
    raise_gsi(VIRTIO_ISO_GSI);
    raise_gsi(VIRTIO_PIC_IRQ);
}

pub fn lower_virtio_iso() {
    lower_gsi(VIRTIO_ISO_GSI);
    lower_gsi(VIRTIO_PIC_IRQ);
}

/// PIT IRQ 0. Latches IRR; PIC injects only after ICW2 ≥ 16 and unmask.
/// Also steps the i8253 channel-0 count so Linux `inb 0x40` sees time pass.
/// IOAPIC pin 2 is the MADT IRQ0 ISO (not PIC cascade IRQ 2).
/// Do not latch IOAPIC pin 0: OVMF leftover RTE + `raise_gsi(0)` stole GSI 2
/// after Linux masked the PIC (ACPI `rest_init`). PIT skips IOAPIC pin 0.
/// MADT IRQ0 ISO GSI 2. Not `ISO-INSTALL-OK`.
pub fn raise_pit() {
    crate::devices::guest_platform::pit_tick();
    raise_pit_line();
}

/// PIT IRQ 0 without stepping the counter. The live clock computes the
/// count from the TSC, so a raise must not also subtract `0x40`.
pub fn raise_pit_line() {
    PIT_RAISES.fetch_add(1, Ordering::AcqRel);
    raise_pic_irq(PIT_IRQ);
    raise_ioapic_gsi(PIT_IOAPIC_GSI);
}

/// PIC IRQ 0 or IOAPIC GSI 2 can deliver. A masked line stays quiet.
pub fn pit_line_unmasked() -> bool {
    if !product_live() {
        return false;
    }
    let pic = with_irq(|c| c.master.imr & 1 == 0);
    pic || ioapic_pin_unmasked(PIT_IOAPIC_GSI)
}

/// Latch 8259 IRR only. PIT uses this so IOAPIC pin 0 stays clear.
fn raise_pic_irq(irq: u8) {
    if !product_live() {
        return;
    }
    with_irq(|c| raise_pic_locked(c, irq));
}

/// A kick is due only when this raise is the 0→1 edge. Repeating the raise
/// while the pin is already latched was one IPI per VM exit.
pub fn kick_if_new(was_pending: bool) -> bool {
    !was_pending
}

/// Latch an IOAPIC pin without touching the 8259 (GSI 2 is the cascade).
pub fn raise_ioapic_gsi(gsi: u8) {
    if !product_live() {
        return;
    }
    let target = with_irq(|c| {
        if (gsi as usize) < IOAPIC_PINS {
            let bit = 1u32 << gsi;
            let fresh = kick_if_new(c.ioapic.irr & bit != 0);
            c.ioapic.irr |= bit;
            if fresh {
                ioapic_poke_target(c, gsi)
            } else {
                None
            }
        } else {
            None
        }
    });
    poke_ioapic_target(target);
}

pub fn raise_gsi(gsi: u8) {
    if !product_live() {
        return;
    }
    let target = with_irq(|c| {
        let fresh = if (gsi as usize) < IOAPIC_PINS {
            let bit = 1u32 << gsi;
            let fresh = kick_if_new(c.ioapic.irr & bit != 0);
            c.ioapic.irr |= bit;
            fresh
        } else {
            false
        };
        if gsi < 16 {
            raise_pic_locked(c, gsi);
        }
        if fresh {
            ioapic_poke_target(c, gsi)
        } else {
            None
        }
    });
    poke_ioapic_target(target);
}

pub fn raise_kbd() {
    raise_gsi(KBC_GSI);
}

pub fn lower_kbd() {
    lower_gsi(KBC_GSI);
}

pub fn raise_mouse() {
    raise_gsi(MOUSE_GSI);
}

pub fn lower_mouse() {
    lower_gsi(MOUSE_GSI);
}

pub fn raise_nvme() {
    raise_gsi(NVME_GSI);
}

pub fn lower_nvme() {
    lower_gsi(NVME_GSI);
}

pub fn raise_e1000e() {
    raise_gsi(E1000E_GSI);
}

pub fn lower_e1000e() {
    lower_gsi(E1000E_GSI);
}

pub fn lower_gsi(gsi: u8) {
    with_irq(|c| {
        if (gsi as usize) < IOAPIC_PINS {
            c.ioapic.irr &= !(1 << gsi);
        }
        if gsi < 16 {
            lower_pic_locked(c, gsi);
        }
    });
}

/// PCI INTx (virtio IRQ 11) is level. Edge INTA drops IRR before Linux
/// `handle_edge_irq` EOIs and `vp_interrupt` reads ISR.
/// linux virtio PIC level INTx. Not `ISO-INSTALL-OK`.
fn pic_level_intx(irq: u8) -> bool {
    irq == VIRTIO_PIC_IRQ || irq == NVME_GSI || irq == E1000E_GSI
}

fn unmask_pic_locked(c: &mut IrqChip, irq: u8) {
    if irq < 8 {
        c.master.imr &= !(1 << irq);
    } else {
        c.slave.imr &= !(1 << (irq - 8));
        c.master.imr &= !(1 << PIC_SLAVE_IRQ);
    }
}

fn raise_pic_locked(c: &mut IrqChip, irq: u8) {
    if irq < 8 {
        c.master.irr |= 1 << irq;
    } else {
        c.slave.irr |= 1 << (irq - 8);
        c.master.irr |= 1 << PIC_SLAVE_IRQ;
    }
    if pic_level_intx(irq) {
        // linux PIC IRQ11 unmask. Linux x86_64 skipped IO-APIC
        // (`MADT or MP tables are not detected`); IRQ 11 stays masked
        // unless a device `request_irq`s. apk overlay still needs INTx.
        unmask_pic_locked(c, irq);
    }
}

fn lower_pic_locked(c: &mut IrqChip, irq: u8) {
    if irq < 8 {
        c.master.irr &= !(1 << irq);
    } else {
        c.slave.irr &= !(1 << (irq - 8));
        if c.slave.irr & !c.slave.imr == 0 {
            c.master.irr &= !(1 << PIC_SLAVE_IRQ);
        }
    }
}

pub fn has_deliverable() -> bool {
    if !product_live() {
        return false;
    }
    with_irq(|c| peek_vector(c).is_some())
}

/// 8259 virtual-wire: IRQ 0 delivers vec 0x20 without waiting for OVMF ICW2.
/// IOAPIC GSI 2 is unmasked to the same vector so APIC-mode CpuSleep (CR8)
/// can take PIT via LAPIC, not only PIC INTA. GSI 14 is unmasked to vec
/// 0x2E so PACKET IRQ 14 is deliverable after CpuSleep returns; peek
/// prefers that pin over PIT. Unmask PIC IRQ 0 only (not UART). AEOI:
/// OVMF IDT[0x20] EOIs LAPIC, not OCW2. GSI 2 edge does not leave remote IRR.
///
/// Iron COM2 `beb1576`: `pic=0 gsi2=0` while IF=1 TPR=0; `raise_pit` latched
/// IRR that neither chip could deliver. Iron COM2 `eac424b`: `pic=1` then
/// six sparse `vec=0x20` (IDT handler writes CR8) and CpuSleep `ataio=0`
/// through the cap. If firmware later ICW1-programs the PIC, those writes
/// overwrite this.
/// firmware virtual-wire PIC. firmware virtual-wire AEOI.
/// firmware virtual-wire GSI 2. firmware virtual-wire GSI 14.
/// IOAPIC I/O over PIT. Not `ISO-INSTALL-OK`.
pub fn arm_firmware_virtual_wire() {
    if !product_live() {
        return;
    }
    FIRMWARE_WIRE.store(true, Ordering::Release);
    with_irq(|c| {
        pic_idle_default(&mut c.master, 0x20);
        c.master.imr &= !1;
        c.master.aeoi = true;
        // Edge, dest 0, vec 0x20, unmasked. firmware virtual-wire GSI 2.
        c.ioapic.redir[PIT_IOAPIC_GSI as usize] = u64::from(0x20u8);
        // IRQ 14 → vec 0x2E (ICW2 0x20 + ATA). Masked default RTE would
        // keep raise_ata's pin 14 IRR undeliverable while pin 2 is live.
        // firmware virtual-wire GSI 14. IOAPIC I/O over PIT.
        c.ioapic.redir[ATA_GSI as usize] = u64::from(0x20u8.wrapping_add(ATA_GSI));
    });
}

/// Unmask IOAPIC pin 14 without PIT virtual-wire.
///
/// Firmware HLT wait_for_irq now arms virtual-wire before first ATA.
/// Pin 14 still needs this unmask: `raise_ata` latches
/// IRR that `take_ioapic_vector` cannot deliver. Force-IF then has nothing
/// to inject. Do not unmask GSI 2 / PIC IRQ 0 (iron `ea30da1` `vec=0x20`
/// timer ISR). Also unmask PIC slave IRQ 14 (not all PIC IRQs) so IdeBus
/// that EOIs the 8259 can take IRQ 14 if IOAPIC remote IRR was stuck.
/// firmware PIC ATA ICW2: iron `pic=0` never remaps; unmask is a no-op
/// until master/slave ready. firmware PIC ATA AEOI: OVMF IDT may
/// EOI LAPIC not OCW2 (same as virtual-wire IDT[0x20]). Linux programs RTEs.
/// do not clobber IOAPIC ATA vector: EDK2 `Legacy8259` ICW2 is 0x68/0x70
/// (IRQ 14 → 0x76). Forcing 0x2E injects into an empty IDT slot.
/// firmware OVMF ATA vector. firmware arm ATA GSI 14. firmware PIC ATA.
/// do not clobber PIC ICW2. PIC ATA vector follows ICW2 (not ICW4 ready).
/// IOAPIC edge no remote IRR. Not `ISO-INSTALL-OK`.
pub fn arm_firmware_ata_gsi14() {
    if !product_live() {
        return;
    }
    with_irq(|c| {
        // do not clobber PIC ICW2: OVMF writes slave 0x70 while ready is
        // still false (ICW4 pending). Forcing vector=0x20 here leaves IRQ 14
        // at 0x26 after ICW4; leftover 0x2E rewrite never sees 0x76.
        pic_idle_default(&mut c.master, 0x20);
        pic_idle_default(&mut c.slave, 0x28);
        c.master.aeoi = true;
        c.slave.aeoi = true;
        // do not inject leftover 0x2E: early arm writes default 0x2E. After
        // OVMF ICW2 0x70 (IRQ 14 → 0x76) that RTE is still 0x2E. take_ioapic
        // then injects into an empty IDT slot when pic_ata is false.
        let rte = c.ioapic.redir[ATA_GSI as usize];
        let want = firmware_ata_vec_locked(c);
        c.ioapic.redir[ATA_GSI as usize] = (rte & !0xff & !RTE_MASK) | u64::from(want);
        c.slave.imr &= !(1 << (ATA_GSI - 8));
        c.master.imr &= !(1 << PIC_SLAVE_IRQ);
    });
}

/// True when IOAPIC pin 14 is unmasked with IRR (vec `0x2E` ready).
/// Product HLT/`PREEMPT` `raise_pit` latches PIC IRQ 0; if OVMF unmasked
/// IRQ 0 while IRQ 14 stays masked, `pic_has_deliverable` steals the
/// inject cycle and `try_inject` never `take_ioapic_vector`. After accept,
/// pin 14 IRR is clear and LAPIC `has_irr_vec(0x2E)` must still beat PIC.
/// firmware ATA over PIC. Not `ISO-INSTALL-OK`.
pub fn ioapic_ata_ready() -> bool {
    if !product_live() {
        return false;
    }
    with_irq(|c| ioapic_pin_ready(c, ATA_GSI).is_some())
}

/// True when the 8259 would deliver ATA IRQ 14 at [`firmware_ata_vec`].
/// PIC default `0x2E` must not beat an OVMF IOAPIC `0x76`.
/// firmware PIC ATA. firmware OVMF ATA vector. do not inject leftover 0x2E.
/// Not `ISO-INSTALL-OK`.
pub fn pic_ata_ready() -> bool {
    if !product_live() {
        return false;
    }
    with_irq(|c| {
        let want = firmware_ata_vec_locked(c);
        pic_peek(c) == Some(want) && want == pic_irq14_vec(c)
    })
}

/// OVMF-programmed IOAPIC pin 14, else remapped PIC IRQ 14, else `0x2E`.
/// Leftover default `0x2E` does not hide PIC `0x76`. PIC `0x2E` does not
/// hide a non-default IOAPIC vector. firmware OVMF ATA vector.
/// do not clobber IOAPIC ATA vector. do not inject leftover 0x2E.
/// Not `ISO-INSTALL-OK`.
pub fn firmware_ata_vec() -> u8 {
    if !product_live() {
        return 0x20u8.wrapping_add(ATA_GSI);
    }
    with_irq(|c| firmware_ata_vec_locked(c))
}

fn ata_vec_default() -> u8 {
    0x20u8.wrapping_add(ATA_GSI)
}

/// Force default ICW2 only when the 8259 is idle. do not clobber PIC ICW2.
fn pic_idle_default(p: &mut Pic, vec: u8) {
    if p.init != 0 {
        return;
    }
    if !p.ready || p.vector < 16 {
        p.ready = true;
        p.vector = vec;
    }
}

fn firmware_ata_vec_locked(c: &IrqChip) -> u8 {
    let io = (c.ioapic.redir[ATA_GSI as usize] & 0xff) as u8;
    let pic = pic_irq14_vec(c);
    let default = ata_vec_default();
    if io >= 16 && io != default {
        io
    } else if pic != default {
        pic
    } else if io >= 16 {
        io
    } else {
        pic
    }
}

/// Firmware PIT (IRQ 0) whatever ICW2 OVMF programmed, plus virtual-wire 0x20.
/// firmware skip PIT inject. firmware OVMF ATA vector. Not `ISO-INSTALL-OK`.
pub fn firmware_is_pit_vec(vec: u8) -> bool {
    if vec == 0x20 {
        return true;
    }
    if !product_live() {
        return false;
    }
    with_irq(|c| c.master.ready && c.master.vector >= 16 && vec == c.master.vector)
}

/// PIC ATA vector follows ICW2: OVMF writes slave 0x70 before ICW4 sets
/// `ready`. Each ICW is a VM-exit; leftover IOAPIC 0x2E rewrite must see
/// 0x76 on the ICW2 cycle, not wait for ICW4. take_pic still requires
/// `ready`. do not clobber PIC ICW2. Not `ISO-INSTALL-OK`.
fn pic_irq14_vec(c: &IrqChip) -> u8 {
    if c.slave.vector >= 16 {
        c.slave.vector.wrapping_add(ATA_GSI - 8)
    } else {
        0x20u8.wrapping_add(ATA_GSI)
    }
}

/// True after [`arm_firmware_virtual_wire`] on the product-ISO HLT stall.
/// firmware virtual-wire GSI 2. Not `ISO-INSTALL-OK`.
pub fn firmware_virtual_wire_armed() -> bool {
    FIRMWARE_WIRE.load(Ordering::Acquire)
}

/// True when the 8259 has a remapped (ICW2 ≥ 16) unmasked IRR bit.
///
/// Does not look at IOAPIC. Linux virtual-wire / no MADT delivers PIT
/// IRQ 0 here; OVMF leftover IOAPIC RTEs must not hide it.
/// linux PIC before LAPIC. Not `ISO-INSTALL-OK`.
pub fn pic_has_deliverable() -> bool {
    if !product_live() {
        return false;
    }
    with_irq(|c| pic_peek(c).is_some())
}

/// True when IOAPIC `pin` is unmasked with a remapped vector (not IRR).
/// linux GSI 2 before PIC uses this so ACPI timer RTEs beat leftover PIC.
pub fn ioapic_pin_unmasked(pin: u8) -> bool {
    if !product_live() || (pin as usize) >= IOAPIC_PINS {
        return false;
    }
    with_irq(|c| {
        let rte = c.ioapic.redir[pin as usize];
        if rte & RTE_MASK != 0 {
            return false;
        }
        (rte & 0xff) as u8 >= 16
    })
}

/// MADT IRQ0 ISO pin is live (unmasked RTE). Firmware virtual-wire leftover
/// also unmasks pin 2; Linux that skipped IO-APIC still needs PIC.
/// Use [`linux_ioapic_gsi2_programmed`] for the Linux inject path.
/// linux GSI 2 before PIC. Not `ISO-INSTALL-OK`.
pub fn ioapic_gsi2_armed() -> bool {
    ioapic_pin_unmasked(PIT_IOAPIC_GSI)
}

/// Linux guest wrote IOAPIC pin 2 (MADT IRQ0 ISO). Firmware leftover is not
/// this. linux PIC before leftover GSI 2. Not `ISO-INSTALL-OK`.
pub fn linux_ioapic_gsi2_programmed() -> bool {
    LINUX_IOAPIC_GSI2.load(Ordering::Acquire)
}

/// Latch a Linux IOAPIC window write that programs pin 2.
/// linux PIC before leftover GSI 2. Not `ISO-INSTALL-OK`.
pub fn note_linux_ioapic_write(off: u16) {
    if (off & 0xff) != 0x10 {
        return;
    }
    with_irq(|c| {
        let n = c.ioapic.sel & 0xff;
        let pin_lo = 0x10 + 2 * u32::from(PIT_IOAPIC_GSI);
        if n == pin_lo || n == pin_lo.wrapping_add(1) {
            LINUX_IOAPIC_GSI2.store(true, Ordering::Release);
        }
    });
}

/// Consume one PIC vector. Does not touch IOAPIC.
///
/// VM-entry injects this before LAPIC so `noapic` jiffies move after
/// `Freeing initrd` (iron `a525340`). linux PIC before LAPIC.
/// Not `ISO-INSTALL-OK`.
pub fn take_pic_vector() -> Option<u8> {
    if !product_live() {
        return None;
    }
    with_irq(pic_take)
}

/// Consume one pending vector for VM-entry external-interrupt injection.
///
/// IOAPIC first (Linux). PIC only after ICW2 remaps vectors out of 0..15.
pub fn take_inject_vector() -> Option<u8> {
    if !product_live() {
        return None;
    }
    with_irq(take_vector)
}

fn peek_vector(c: &IrqChip) -> Option<u8> {
    ioapic_peek(c).or_else(|| pic_peek(c))
}

fn take_vector(c: &mut IrqChip) -> Option<u8> {
    if let Some((pin, vec)) = ioapic_peek_pin(c) {
        ioapic_accept(c, pin);
        return Some(vec);
    }
    pic_take(c)
}

/// Accept an IOAPIC pin. Level sets remote IRR until LAPIC EOI. Edge
/// does not: Intel Remote IRR is level-only, and OVMF IdeBus EOIs the
/// 8259, not the IOAPIC. Setting remote IRR on edge pin 14 made the
/// first IDENTIFY `take_ioapic_ata` stick; PACKET never saw pin 14 again.
/// IOAPIC edge no remote IRR. firmware take IOAPIC ATA. Not `ISO-INSTALL-OK`.
fn ioapic_accept(c: &mut IrqChip, pin: u8) {
    let i = pin as usize;
    let mut rte = c.ioapic.redir[i];
    if rte & RTE_TRIG_LEVEL != 0 {
        rte |= RTE_REMOTE_IRR;
        c.ioapic.redir[i] = rte;
    }
    if rte & RTE_TRIG_LEVEL == 0 {
        c.ioapic.irr &= !(1 << pin);
    }
}

/// Consume one unmasked IOAPIC pin. Does not touch PIC. Stage 46 product
/// ISO latches this vector into `lapic_virt` IRR so Linux EOI matches.
pub fn take_ioapic_vector() -> Option<u8> {
    if !product_live() {
        return None;
    }
    with_irq(|c| {
        let (pin, vec) = ioapic_peek_pin(c)?;
        ioapic_accept(c, pin);
        Some(vec)
    })
}

/// Consume IOAPIC pin 14 only (ATA `0x2E`). Does not touch PIC or virtio.
///
/// Firmware `ata_irr_only` will not `take_highest_irr`. If
/// [`take_ioapic_vector`] latches virtio/UART first, that vector sits in
/// IRR undelivered and the inject cycle falls through to PIC `0x20` /
/// skip_pit while pin 14 is still pending. Pin 14 only. Linux still uses
/// [`take_ioapic_vector`]. firmware take IOAPIC ATA. Not `ISO-INSTALL-OK`.
pub fn take_ioapic_ata_vector() -> Option<u8> {
    if !product_live() {
        return None;
    }
    with_irq(|c| {
        let vec = ioapic_pin_ready(c, ATA_GSI)?;
        ioapic_accept(c, ATA_GSI);
        Some(vec)
    })
}

/// LAPIC EOI: drop remote IRR on RTEs that match `vec`. Level pins with
/// the line still high become deliverable again.
pub fn ioapic_eoi(vec: u8) {
    if !product_live() {
        return;
    }
    with_irq(|c| {
        for pin in 0..IOAPIC_PINS {
            let rte = c.ioapic.redir[pin];
            if (rte & 0xff) as u8 == vec && rte & RTE_REMOTE_IRR != 0 {
                c.ioapic.redir[pin] = rte & !RTE_REMOTE_IRR;
            }
        }
    });
}

/// vCPU the pin's redirection entry names, when the pin is unmasked.
/// A match with `current_vcpu` is not a skip: Core 0 can raise a GSI
/// inside `with_slot` for another guest whose halted vCPU is also 0.
fn ioapic_poke_target(c: &IrqChip, gsi: u8) -> Option<usize> {
    if (gsi as usize) >= IOAPIC_PINS {
        return None;
    }
    let rte = c.ioapic.redir[gsi as usize];
    if rte & RTE_MASK != 0 {
        return None;
    }
    Some(crate::devices::lapic_virt::pick_target(
        (rte >> 56) as u8,
        rte & RTE_DEST_LOGICAL != 0,
    ))
}

fn poke_ioapic_target(v: Option<usize>) {
    let Some(v) = v else {
        return;
    };
    let s = crate::guest::slot::current();
    let u = crate::guest::slot::unit(s, v);
    let cores = crate::arch::host_smp::cores_online();
    if cores <= 1 {
        if v == crate::guest::slot::current_vcpu() {
            return;
        }
    } else if crate::arch::host_smp::assigned(u) == crate::arch::host_smp::this_core() {
        return;
    }
    crate::guest::slot::wake_vcpu(s, v);
    crate::arch::host_smp::poke_unit(u);
}

fn ioapic_peek(c: &IrqChip) -> Option<u8> {
    ioapic_peek_pin(c).map(|(_, v)| v)
}

fn ioapic_pin_ready(c: &IrqChip, pin: u8) -> Option<u8> {
    if (pin as usize) >= IOAPIC_PINS {
        return None;
    }
    if (c.ioapic.irr & (1 << pin)) == 0 {
        return None;
    }
    let rte = c.ioapic.redir[pin as usize];
    if rte & RTE_MASK != 0 {
        return None;
    }
    // Level waits for EOI. Edge must not: IOAPIC edge no remote IRR.
    if rte & RTE_TRIG_LEVEL != 0 && rte & RTE_REMOTE_IRR != 0 {
        return None;
    }
    let vec = (rte & 0xff) as u8;
    if vec < 16 {
        return None;
    }
    if crate::guest::slot::vcpus() > 1
        && crate::devices::lapic_virt::pick_target(
            (rte >> 56) as u8,
            rte & RTE_DEST_LOGICAL != 0,
        ) != crate::guest::slot::current_vcpu()
    {
        return None;
    }
    Some(vec)
}

fn ioapic_pin_is_io(pin: u8) -> bool {
    pin == ATA_GSI
        || pin == VIRTIO_GSI
        || pin == VIRTIO_ISO_GSI
        || pin == VIRTIO_PIC_IRQ
        || pin == UART_GSI
        || pin == UART2_GSI
        || pin == KBC_GSI
        || pin == MOUSE_GSI
        || pin == NVME_GSI
        || pin == E1000E_GSI
}

/// Prefer ATA/virtio over PIT pin 2. Hold/once beats UART only (apk jiffies
/// vs ttyS0), not virtio INTx — iron `c61942b` / `34135448354` froze apk at
/// `n=1345` when leftover GSI 2 + hold stole PIC virtio.
/// IOAPIC I/O over PIT. linux PIT hold UART not virtio.
/// firmware virtual-wire GSI 14. Not `ISO-INSTALL-OK`.
fn ioapic_peek_pin(c: &IrqChip) -> Option<(u8, u8)> {
    for pin in IOAPIC_IO_PINS {
        if prefer_pit_priority() && pin == UART_GSI {
            continue;
        }
        if let Some(vec) = ioapic_pin_ready(c, pin) {
            return Some((pin, vec));
        }
    }
    if let Some(vec) = ioapic_pin_ready(c, PIT_IOAPIC_GSI) {
        return Some((PIT_IOAPIC_GSI, vec));
    }
    if prefer_pit_priority() {
        if let Some(vec) = ioapic_pin_ready(c, UART_GSI) {
            return Some((UART_GSI, vec));
        }
    }
    for pin in 0..IOAPIC_PINS {
        let pin = pin as u8;
        if ioapic_pin_is_io(pin) || pin == PIT_IOAPIC_GSI {
            continue;
        }
        if let Some(vec) = ioapic_pin_ready(c, pin) {
            return Some((pin, vec));
        }
    }
    None
}

fn pic_pending_irq(c: &IrqChip) -> Option<u8> {
    if !c.master.ready || c.master.vector < 16 {
        return None;
    }
    let master_req = c.master.irr & !c.master.imr & !c.master.isr;
    if master_req == 0 {
        return None;
    }
    let slave_irq = if master_req & (1 << PIC_SLAVE_IRQ) != 0
        && c.slave.ready
        && c.slave.vector >= 16
    {
        let slave_req = c.slave.irr & !c.slave.imr & !c.slave.isr;
        if slave_req != 0 {
            Some(8 + slave_req.trailing_zeros() as u8)
        } else {
            None
        }
    } else {
        None
    };
    let pit = prefer_pit_priority() && (master_req & 1) != 0;
    // linux PIC IRQ11 yield PIT. linux PIC IRQ11 yield until mount.
    // linux PIC IRQ11 yield 3 after mount.
    // Honor IRQ11_YIELD_PIT whenever it is armed. Mount status only
    // changes how often pic_take arms it (1:1 before usbdelay, 3:1
    // after). Iron `c2cd099` / `34172103709` gated this on
    // `!apk_media_mounted()`, so the 3:1 counter never yielded PIT and
    // apk froze at `n=1345` again.
    if slave_irq == Some(VIRTIO_PIC_IRQ)
        && pit
        && IRQ11_YIELD_PIT.load(Ordering::Acquire)
    {
        return Some(0);
    }
    if let Some(irq) = slave_irq {
        return Some(irq);
    }
    // UART (IRQ 4) and other master devices beat PIT so timer ticks cannot
    // starve COM1 auto-answer. Linux I/O may latch prefer-once so jiffies
    // still move while THRE IRR is stuck.
    if pit {
        return Some(0);
    }
    let master_dev = master_req & !1 & !(1 << PIC_SLAVE_IRQ);
    if master_dev != 0 {
        return Some(master_dev.trailing_zeros() as u8);
    }
    let irq = master_req.trailing_zeros() as u8;
    if irq == PIC_SLAVE_IRQ {
        None
    } else {
        Some(irq)
    }
}

fn pic_peek(c: &IrqChip) -> Option<u8> {
    let irq = pic_pending_irq(c)?;
    if irq < 8 {
        Some(c.master.vector.wrapping_add(irq))
    } else {
        Some(c.slave.vector.wrapping_add(irq - 8))
    }
}

fn pic_take(c: &mut IrqChip) -> Option<u8> {
    let irq = pic_pending_irq(c)?;
    if irq == 0 {
        TAKE_IRQ0.fetch_add(1, Ordering::AcqRel);
    } else if irq == 4 {
        TAKE_IRQ4.fetch_add(1, Ordering::AcqRel);
    } else if irq == VIRTIO_PIC_IRQ {
        TAKE_IRQ11.fetch_add(1, Ordering::AcqRel);
    }
    if irq == 0 {
        PREFER_PIT_ONCE.store(false, Ordering::Release);
        IRQ11_YIELD_PIT.store(false, Ordering::Release);
        PIC11_SINCE_PIT.store(0, Ordering::Release);
    } else if irq == VIRTIO_PIC_IRQ {
        if crate::devices::guest_serial_answer::apk_media_mounted() {
            let n = PIC11_SINCE_PIT
                .fetch_add(1, Ordering::AcqRel)
                .saturating_add(1);
            IRQ11_YIELD_PIT.store(n >= 3, Ordering::Release);
            if n >= 3 {
                PIC11_SINCE_PIT.store(0, Ordering::Release);
            }
        } else {
            IRQ11_YIELD_PIT.store(true, Ordering::Release);
        }
    }
    if irq < 8 {
        if !pic_level_intx(irq) {
            c.master.irr &= !(1 << irq);
        }
        if !c.master.aeoi {
            c.master.isr |= 1 << irq;
        }
        Some(c.master.vector.wrapping_add(irq))
    } else {
        let s = irq - 8;
        if !pic_level_intx(irq) {
            c.slave.irr &= !(1 << s);
        }
        if !c.slave.aeoi {
            c.slave.isr |= 1 << s;
            c.master.isr |= 1 << PIC_SLAVE_IRQ;
        }
        if c.slave.irr & !c.slave.imr == 0 {
            c.master.irr &= !(1 << PIC_SLAVE_IRQ);
        }
        Some(c.slave.vector.wrapping_add(s))
    }
}

/// 8259 PIC + ELCR. Lab path does not call this.
#[cfg(test)]
pub fn pic_take_for_test() -> Option<u8> {
    with_irq(pic_take)
}

pub fn pic_io(port: u16, is_in: bool, size: u8, rax: u64) -> u64 {
    let mask = match size {
        1 => 0xffu64,
        2 => 0xffff,
        _ => 0xffff_ffff,
    };
    with_irq(|c| {
        if is_in {
            let v = pic_read(c, port);
            (rax & !mask) | (u64::from(v) & mask)
        } else {
            pic_write(c, port, rax as u8);
            rax
        }
    })
}

fn pic_of(c: &mut IrqChip, port: u16) -> &mut Pic {
    if port == 0xA0 || port == 0xA1 || port == 0x4D1 {
        &mut c.slave
    } else {
        &mut c.master
    }
}

fn pic_read(c: &mut IrqChip, port: u16) -> u8 {
    match port {
        0x21 => c.master.imr,
        0xA1 => c.slave.imr,
        0x20 => {
            if c.master.read_isr {
                c.master.isr
            } else {
                c.master.irr
            }
        }
        0xA0 => {
            if c.slave.read_isr {
                c.slave.isr
            } else {
                c.slave.irr
            }
        }
        _ => 0,
    }
}

fn pic_write(c: &mut IrqChip, port: u16, val: u8) {
    match port {
        0x20 | 0xA0 => {
            if pic_ocw2_is_eoi(val) {
                if port == 0xA0 {
                    EOI_SLAVE.fetch_add(1, Ordering::AcqRel);
                    LAST_OCW2_SLAVE.store(val, Ordering::Release);
                } else {
                    EOI_MASTER.fetch_add(1, Ordering::AcqRel);
                    LAST_OCW2_MASTER.store(val, Ordering::Release);
                }
            }
            pic_cmd(pic_of(c, port), val);
        }
        0x21 | 0xA1 => pic_data(pic_of(c, port), val),
        _ => {}
    }
}

/// OCW2 (D4=0, D3=0) with the EOI bit (D5) set: 0x20 non-specific,
/// 0x60|n specific, 0xA0 / 0xE0 their rotating forms.
pub fn pic_ocw2_is_eoi(val: u8) -> bool {
    val & 0x18 == 0 && val & 0x20 != 0
}

/// Which in-service bit an OCW2 EOI clears (8259A datasheet, OCW2).
///
/// - Specific EOI (`0x60|n`, `0xE0|n`): bit `n` of ISR — the level the
///   command names, whether or not it is the highest in service.
/// - Non-specific EOI (`0x20`, `0xA0`): the highest-priority bit in
///   service, which in fully nested mode is the lowest set bit number.
///
/// Iron `0dcc1cea`: IRQ 0 was taken while cascade IRQ 2 was still in
/// service (ISR=0x05). Linux's `mask_and_ack_8259A(0)` wrote `0x60`; the
/// old model cleared the highest *numbered* bit, so bit 2 went and bit 0
/// stayed in service forever — no PIT after that (`pit=108 take0=1`).
/// Returns 0 when nothing is in service or `val` is not an EOI.
pub fn pic_ocw2_eoi_bit(isr: u8, val: u8) -> u8 {
    if !pic_ocw2_is_eoi(val) || isr == 0 {
        return 0;
    }
    if val & 0x40 != 0 {
        let bit = 1u8 << (val & 7);
        if isr & bit != 0 {
            bit
        } else {
            0
        }
    } else {
        1u8 << isr.trailing_zeros()
    }
}

fn pic_cmd(p: &mut Pic, val: u8) {
    if val & 0x10 != 0 {
        p.init = 1;
        p.expect_icw4 = val & 1 != 0;
        p.imr = 0;
        p.isr = 0;
        p.irr = 0;
        p.ready = false;
        p.read_isr = false;
        p.aeoi = false;
        return;
    }
    if val & 0x08 != 0 {
        p.read_isr = val & 0x03 == 0x03;
        return;
    }
    // OCW2 EOI: specific clears the named level, non-specific the highest
    // priority in service. See `pic_ocw2_eoi_bit` (iron 0dcc1cea ISR=0x05).
    p.isr &= !pic_ocw2_eoi_bit(p.isr, val);
}

fn pic_data(p: &mut Pic, val: u8) {
    match p.init {
        1 => {
            p.vector = val;
            p.init = 2;
        }
        2 => {
            p.init = if p.expect_icw4 { 3 } else { 0 };
            if p.init == 0 {
                p.ready = p.vector >= 16;
            }
        }
        3 => {
            p.init = 0;
            p.ready = p.vector >= 16;
            // ICW4 bit 1 is AEOI. Firmware virtual-wire already set it;
            // honor a real ICW4 so Linux nested EOI still works.
            p.aeoi = val & 2 != 0;
        }
        _ => p.imr = val,
    }
}

pub fn ioapic_read(off: u16) -> u32 {
    with_irq(|c| ioapic_read_locked(&c.ioapic, off))
}

pub fn ioapic_write(off: u16, val: u32) {
    with_irq(|c| {
        let before = ioapic_level_eoi_bitmap_locked(&c.ioapic);
        ioapic_write_locked(&mut c.ioapic, off, val);
        let after = ioapic_level_eoi_bitmap_locked(&c.ioapic);
        if before != after {
            IOAPIC_EOI_BITMAP_GEN.fetch_add(1, Ordering::AcqRel);
        }
    });
}

/// Level-triggered IOAPIC vectors (`vec >= 16`) for the current slot.
/// Masked level RTEs stay set so an in-flight IRQ still exits on EOI.
pub fn ioapic_level_eoi_bitmap() -> [u64; 4] {
    with_irq(|c| ioapic_level_eoi_bitmap_locked(&c.ioapic))
}

/// Generation of [`ioapic_level_eoi_bitmap`]. Reset with [`reset`].
pub fn ioapic_eoi_bitmap_gen() -> u64 {
    IOAPIC_EOI_BITMAP_GEN.load(Ordering::Acquire)
}

fn ioapic_level_eoi_bitmap_locked(io: &Ioapic) -> [u64; 4] {
    let mut bits = [0u64; 4];
    for pin in 0..IOAPIC_PINS {
        let rte = io.redir[pin];
        if rte & RTE_TRIG_LEVEL == 0 {
            continue;
        }
        let vec = (rte & 0xFF) as usize;
        if vec >= 16 {
            bits[vec / 64] |= 1u64 << (vec % 64);
        }
    }
    bits
}

fn ioapic_read_locked(io: &Ioapic, off: u16) -> u32 {
    match off & 0xff {
        0 => io.sel,
        0x10 => ioapic_win_read(io),
        _ => 0,
    }
}

fn ioapic_write_locked(io: &mut Ioapic, off: u16, val: u32) {
    match off & 0xff {
        0 => io.sel = val,
        0x10 => ioapic_win_write(io, val),
        _ => {}
    }
}

fn ioapic_win_read(io: &Ioapic) -> u32 {
    match io.sel & 0xff {
        0 => io.id,
        1 => IOAPIC_VERSION,
        2 => 0,
        n if (0x10..=0x3F).contains(&n) => {
            let pin = ((n - 0x10) / 2) as usize;
            if pin >= IOAPIC_PINS {
                return 0;
            }
            let rte = io.redir[pin];
            if n & 1 == 0 {
                rte as u32
            } else {
                (rte >> 32) as u32
            }
        }
        _ => 0,
    }
}

fn ioapic_win_write(io: &mut Ioapic, val: u32) {
    match io.sel & 0xff {
        0 => io.id = val & 0x0F00_0000,
        n if (0x10..=0x3F).contains(&n) => {
            let pin = ((n - 0x10) / 2) as usize;
            if pin >= IOAPIC_PINS {
                return;
            }
            let mut rte = io.redir[pin];
            if n & 1 == 0 {
                rte = (rte & !0xFFFF_FFFF) | u64::from(val);
            } else {
                rte = (rte & 0xFFFF_FFFF) | (u64::from(val) << 32);
            }
            io.redir[pin] = rte;
        }
        _ => {}
    }
}

crate::devices::snap_codec::snap_hooks!(b"IRQC");

fn snap_pic(io: &mut crate::devices::snap_codec::SnapIo<'_>, p: &mut Pic) {
    crate::devices::snap_codec::snap_f!(
        io,
        p.imr,
        p.irr,
        p.isr,
        p.vector,
        p.init,
        p.expect_icw4,
        p.ready,
        p.read_isr,
        p.aeoi,
    );
}

/// B16: both 8259s and the IOAPIC of the current slot.
fn snap_walk(io: &mut crate::devices::snap_codec::SnapIo<'_>) {
    use crate::devices::snap_codec::{snap_a, snap_f};
    with_irq(|c| {
        snap_pic(io, &mut c.master);
        snap_pic(io, &mut c.slave);
        snap_f!(io, c.ioapic.sel, c.ioapic.id, c.ioapic.redir, c.ioapic.irr);
    });
    snap_a!(
        io,
        LINUX_DEV_IRQ,
        PREFER_PIT_ONCE,
        PREFER_PIT_HOLD,
        IRQ11_YIELD_PIT,
        PIC11_SINCE_PIT,
        FIRMWARE_WIRE,
        LINUX_IOAPIC_GSI2,
    );
    if io.loading() {
        IOAPIC_EOI_BITMAP_GEN.fetch_add(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod snap_test {
    use super::*;

    #[test]
    fn irq_snapshot_round_trips() {
        crate::guest::slot::with_slot(2, || {
            reset();
            note_linux_dev_irq();
            ioapic_write(0, 0x26);
            ioapic_write(0x10, 0x8031);
            with_irq(|c| c.master.imr = 0xF8);
            crate::devices::snap_codec::testkit::round_trip(
                snapshot_save,
                snapshot_check,
                snapshot_restore,
                reset,
            );
            assert!(ioapic_pin_unmasked(11));
            reset();
        });
    }
}

#[cfg(test)]
#[path = "guest_irq_test.rs"]
mod guest_irq_test;
