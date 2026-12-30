//! Guest-UEFI platform (i440FX-class) for OVMF PEI/DXE.
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002 / ADR-014)
//! VERIFICATION: L1 (runtime + host tests; QEMU is the DXE / CD-boot gate)
//!
//! Stage 40 stopped on EPT at `0xFCF8_F000` after unhandled CMOS `IN`
//! returned `0xFF` (PEI treated that as nearly 4 GiB of RAM). This module
//! serves honest CMOS memory size, QEMU fw_cfg RAM_SIZE, an i440FX
//! host bridge at `00:08.0`, PIIX3 ISA at `00:01.0` (multifunction),
//! PIIX4 PM at `00:01.3`, fw_cfg `bootorder` (iso=0 CD then virtio disk;
//! product ISO fw_cfg bootorder virtio-iso scsi@3 first;
//! product ISO fw_cfg bootorder El Torito ide@ first;
//! product ISO hides PIIX IDE),
//! fw_cfg `etc/e820` (EPT 32 MiB; CMOS/fw_cfg **report** 2 GiB LowMemory so PEI HOB ends at `Uc32Base`; classic VGA hole `[640KiB, 1MiB)` not RAM; reserved PCI UC `[2GiB, 4GiB)`; iron `f9a08c9` type-2 mid-gap ignored; iron `7e5d70f` live GPA0 4K still ASSERT — stop PT peek/poke), fw_cfg `etc/boot-menu-wait` 0 ms
//! (skip BdsWait), 8259 PIC RAZ/WI (lab El Torito; Stage 46 product ISO
//! uses a real PIC + IOAPIC in `guest_irq`), and a
//! 24-bit ACPI PM timer (port 0 dword + PIIX `0x408` + programmed PMBA).
//! Nested VT-x `20763e4`: 4 MiB flash + empty VARS `_FVH` stopped the
//! `0xFFC00000` EPT, then QEMU hit the 300 s kill with no `stop n=`
//! (no `00:00.1`). Nested VT-x `105ffbe`: live HPET + preemption hit
//! the 2048 cap (`reason=0x34` `rip=0x6e812d` `pci_ide=0`) because
//! `HPET_MAIN_STEP` was ~10 ms per VMEXIT. 1 s of HPET time per
//! **preemption/HLT/HPET-EPT** exit so Delay can finish without burning
//! the cap. Nested VT-x `5d9e346`: BOTH-OK then n=8192 `ataio=0`
//! `unh=3` `port=0xcf8` after the empty-slot walk; 1 s per PCI I/O
//! made guest time jump ~2 h before AtaAtapiPassThru Start. PCI I/O
//! does not advance HPET. 8042 `0x60`/`0x64` (unhandled `IN` was
//! `0xFF` / IBF stuck). Status-only `0x10` (OBF never set) left
//! Ps2Keyboard `KeyboardWaitForValue` Stall-looping: nested Intel
//! `c19b91f` BOTH-OK then n=32768 `ataio=0` `acpi=14903` `port=0x64`.
//! Self-test `0xAA`→`0x55` plus command ACK so that wait returns.
//! Nested VT-x `2674629`: 32768 cap then
//! `acpi=16612` `port=0` `ataio=0` (BdsWait; BootMenu 0x0e was 0).
//! Nested VT-x `8e55abf` stop `cf8=0x80000838`
//! is PIIX ISA `00:01.0` offset `0x38` (PciBus programming, not
//! empty-slot scan). PIRQ `0x60-0x63` reset `0x80` (disabled) matches
//! QEMU so IRQ assign is not IRQ0.

use crate::guest::slot::PerGuest;
use crate::per_guest;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

/// Must match [`crate::memory::ept_hw::GUEST_UEFI_LOW_RAM_BYTES`] (32 MiB).
/// Kept local so this module does not import the Proven Core EPT builder.
/// This is **EPT backing**, not the CMOS/fw_cfg LowMemory PEI reads.
pub const PLATFORM_RAM_BYTES: u64 = 32 * 1024 * 1024;
/// PEI `GetSystemMemorySizeBelow4gb` / fw_cfg RAM_SIZE. Iron `f9a08c9`:
/// e820 type-2 mid-gap was ignored (`mtrrv=0` `pde8000=E7` same ASSERT).
/// Report 2 GiB so the system-memory HOB ends at [`E820_PCI_UC_BASE`].
/// Do **not** identity-map `[PLATFORM_RAM_BYTES, PLATFORM_REPORT_RAM_BYTES)`
/// (`89c3731`). Guest-UEFI lazy-maps 2 MiB WB on EPT (iron `fad19b2`
/// `gpa=0x7bddd000`).
pub const PLATFORM_REPORT_RAM_BYTES: u64 = 0x8000_0000;

/// i440FX host bridge at `00:08.0` (Intel 82441FX).
/// Nested VT-x: PEI only `inw` Device ID of `00:00.0` — never Header Type,
/// never another BDF. Slot 0 stays i440FX `0x1237` so `HostBridgeDevId`
/// takes the stock QEMU map (VGA IoMemory HOB) and CpuDxe
/// `AcpiTimerLibConstructor` matches PIIX4 (`PIIX4_PMBA_VALUE` `0xB000`)
/// instead of `ASSERT(FALSE)` on virtio `0x1042` (iron `2cbf9e8` `retcmp=`).
/// DXE latches virtio `0x1042` at `00:02.0` on the first other-BDF CF8.
/// Host stays here (Stage 41 parking).
pub const HOST_BRIDGE_VENDOR: u16 = 0x8086;
pub const HOST_BRIDGE_DEVICE: u16 = 0x1237;
pub const HOST_BRIDGE_DEV: u8 = 8;
pub const HOST_BRIDGE_FN: u8 = 0;

/// PIIX3 ISA / LPC at `00:01.0`.
pub const ISA_BRIDGE_VENDOR: u16 = 0x8086;
pub const ISA_BRIDGE_DEVICE: u16 = 0x7000;

/// PIIX4 PM/ACPI at `00:01.3` (Intel 82371AB). OVMF programs PMBA here
/// after the i440FX host-bridge switch (`PIIX4_PMBA_VALUE` `0xB000`).
/// PEI and DXE `00:00.0` DID stay i440FX `0x1237` so that switch matches
/// without remapping `cmp bx, 0x1237`. DXE latches virtio `0x1042` at
/// `00:02.0` after MemMapInitialization.
pub const PM_BRIDGE_VENDOR: u16 = 0x8086;
pub const PM_BRIDGE_DEVICE: u16 = 0x7113;
pub const PM_BRIDGE_DEV: u8 = 1;
pub const PM_BRIDGE_FN: u8 = 3;
/// Default PIIX4 PMBA (IO bit set). Timer is at `PMBA&~1 + 8` = `0x408`.
pub const PIIX4_PMBA_DEFAULT: u32 = 0x401;
/// Iron COM2 `8663f56`: unhandled `0xAF00` dword + `0xAF05` byte then
/// `IN EAX,DX` Delay (`rip=0x7f01f988`, HPET frozen, `unh=4`, `acpi=288`,
/// `stop n=33297` `sectors=0`). Cruzer OVMF uses this as PM I/O base, not
/// only `PIIX4_PMBA_VALUE` `0xB000`. Dword IN is the PM timer (PCD offset 0);
/// `+8` is the usual timer. 0xAF00 PM timer. After SCI_EN at `0xB004`,
/// Delay may be `IoRead32(0xB000)` (same PCD offset 0 on programmed PMBA).
/// 0xB000 dword timer. Not `ISO-INSTALL-OK`.
pub const PIIX4_PMBA_ALT: u32 = 0xAF00;

/// PCI Header Type (config dword `0x0C` bits 23:16). Bit 7 = multifunction.
pub const PCI_HEADER_MULTIFUNCTION: u32 = 0x0080_0000;

pub const FW_CFG_SELECTOR_PORT: u16 = 0x0510;
pub const FW_CFG_DATA_PORT: u16 = 0x0511;
pub const CMOS_INDEX_PORT: u16 = 0x70;
pub const CMOS_DATA_PORT: u16 = 0x71;

const FW_CFG_SIGNATURE: u16 = 0x00;
const FW_CFG_ID: u16 = 0x01;
const FW_CFG_RAM_SIZE: u16 = 0x03;
const FW_CFG_NB_CPUS: u16 = 0x05;
const FW_CFG_MACHINE_ID: u16 = 0x06;
/// QEMU `FW_CFG_BOOT_MENU`. OVMF `GetFrontPageTimeoutFromQemu` treats 0 as
/// menu=off and returns `PcdPlatformBootTimeOut` (often 5 s) — nested
/// VT-x `2674629` BdsWait. 1 = menu=on, then `etc/boot-menu-wait`.
pub const FW_CFG_BOOT_MENU: u16 = 0x0E;
const FW_CFG_MAX_CPUS: u16 = 0x0F;
const FW_CFG_FILE_DIR: u16 = 0x19;
/// First named fw_cfg file selector (QEMU `FW_CFG_FILE_FIRST`).
pub const FW_CFG_BOOTORDER_SEL: u16 = 0x20;
/// Second named file: OVMF `PlatformScanE820` (`etc/e820`).
pub const FW_CFG_E820_SEL: u16 = 0x21;
/// Third named file: OVMF splash-time (UINT16 LE milliseconds).
pub const FW_CFG_BOOT_WAIT_SEL: u16 = 0x22;
/// Named files in the fw_cfg directory (`bootorder`, `etc/e820`, `etc/boot-menu-wait`).
/// Product ISO adds `etc/table-loader`, `etc/acpi/tables`, `etc/acpi/rsdp`.
/// iso=0 named files stay 3.
pub const FW_CFG_NAMED_FILE_COUNT: u32 = 3;

/// Live fw_cfg directory count. Product ISO fw_cfg ACPI MADT adds 3 files.
pub fn fwcfg_named_file_count() -> u32 {
    if crate::devices::ide_cdrom::product_iso_window_armed() {
        FW_CFG_NAMED_FILE_COUNT + crate::devices::guest_acpi::FW_CFG_NAMED_FILE_COUNT_ACPI
    } else {
        FW_CFG_NAMED_FILE_COUNT
    }
}
/// QEMU `-boot menu=on,splash-time=0`. `(0+999)/1000` → 0 s FrontPage wait.
pub const BOOT_MENU_WAIT: [u8; 2] = [0, 0];
/// Packed QEMU e820 entry size (`address:u64`, `length:u64`, `type:u32`).
pub const E820_ENTRY_BYTES: u8 = 20;
/// QEMU `E820_RAM`.
pub const E820_RAM: u32 = 1;
/// QEMU `E820_RESERVED`. Host-owned 4 GiB identity PML4 (not OVMF MEMFD).
pub const E820_RESERVED: u32 = 2;
/// GPA of the hypervisor 4 GiB identity PML4 (4 MiB). Below OVMF MEMFD
/// `0x800000` so CpuDxe heap cannot clobber CR3 (iron `101b8ec` `pde=0x30646870`).
/// Was `0x200000` (iron `cc7d78a` / nested `1e0f4a7` PEI stack dest `0x205f18`).
/// HV identity PML4 0x400000 (not 0x200000 PEI stack) so fw_cfg IoReadFifo8
/// can fill the QEMU signature and ACPI blobs without overlay/skip.
pub const HV_IDENTITY_PML4: u64 = 0x400000;
/// Nine 4 KiB pages became eleven: PML4 + PDPT + 4 PDs + high-half PDPT +
/// 2 PDs + leftover-high overflow PDPT+PD, plus 16 SPLIT4K PT pages
/// (iron `06b011a` `err=0x3` `pde=0x1c000e7`). Must match
/// `guest_pt::IDENTITY_RESERVED_BYTES`.
pub const HV_IDENTITY_PML4_BYTES: u64 = 27 * 4096;
/// OVMF PEI `Uc32Base` when LowMemory is 32 MiB: `GetPowerOfTwo32(4GiB-32MiB)`
/// pins the 32-bit PCI / MTRR UC window at 2 GiB (`mtrr0=0x80000000`).
/// Iron `f9a08c9`: e820 type-2 mid-gap ignored (same ASSERT as hold).
/// CMOS/fw_cfg LowMemory is 2 GiB so PEI's system-memory HOB ends here.
pub const E820_PCI_UC_BASE: u64 = 0x8000_0000;
pub const E820_PCI_UC_BYTES: u64 = 0x8000_0000;
/// `[PLATFORM_RAM_BYTES, E820_PCI_UC_BASE)` — PEI gap below Uc32Base.
/// Iron `f9a08c9` reserved this as type-2; Cruzer OVMF.fd ignored it.
/// CMOS/fw_cfg now **report** it as RAM ([`PLATFORM_REPORT_RAM_BYTES`]).
pub const E820_MID_GAP_BASE: u64 = PLATFORM_RAM_BYTES;
pub const E820_MID_GAP_BYTES: u64 = E820_PCI_UC_BASE - E820_MID_GAP_BASE;
/// ISA VGA/ROM. Fixed MTRR UC. Must not be e820 type-1 (iron `7e5d70f`).
pub const E820_VGA_BASE: u64 = 0xA0000;
pub const E820_VGA_BYTES: u64 = 0x60000;
pub const E820_LOW_1M: u64 = 0x100000;
/// Six e820 entries: 640 KiB RAM / VGA reserved / RAM to PML4 / reserved
/// PML4 / RAM to 2 GiB / PCI UC. Do **not** type-1 `[0, 2MiB)` (covers VGA).
/// Entry 2 RAM is `[1MiB, 4MiB)` so PEI stack dest `0x205f18` is ordinary RAM.
pub const E820_ENTRY_COUNT: u8 = 6;
pub const E820_FILE_BYTES: u8 = E820_ENTRY_BYTES * E820_ENTRY_COUNT;

/// QEMU `bootorder` (OFW paths) for **iso=0** / lab El Torito. PIIX IDE
/// `00:01.1` first (`ide@1,1`), then virtio-fn1 `00:00.1` (`ide@0,1`), then
/// virtio disk at `00:02.0` (`scsi@2`). Nested VT-x BOTH-OK with `ataio=0`:
/// ConnectDevicesFromQemu of `scsi@0` enumerated IDE fn1 as a sibling and
/// did not Start AtaAtapiPassThru. QEMU/OVMF TranslatePciOfwNodes:
/// `ide@1,1/drive@0/disk@0` → `PciRoot(0x0)/Pci(0x1,0x1)/Ata(Primary,Master,0x0)`.
/// Master is `DEV=0`. Trailing NUL: OVMF `ConnectDevicesFromQemu` rejects
/// the file unless the last byte is `'\0'` (`RETURN_INVALID_PARAMETER`
/// otherwise). Product ISO uses [`BOOTORDER_PRODUCT`].
pub const BOOTORDER: &[u8] =
    b"/pci@i0cf8/ide@1,1/drive@0/disk@0\n/pci@i0cf8/ide@0,1/drive@0/disk@0\n/pci@i0cf8/scsi@2/disk@0,0\n\0";

/// Product ISO `bootorder`. PIIX ATAPI `ide@1,1` first so BDS StartImages
/// El Torito (Stage 45 / nested iso=0). scsi@3-only (`d61dc7e` / `56f31d3`)
/// never listed the CD as a boot option: ConnectAll Started IdeBus, but
/// ordered boot was virtio-iso then empty disk. Iron COM2 `eac424b`
/// ATAPI-first hung CpuSleep; firmware HLT skip without inject skips that
/// HLT without PIT `vec=0x20`. Virtio-iso `scsi@3` stays second. Empty
/// install target `scsi@2` is last — never first. iso=0 [`BOOTORDER`]
/// stays CD then disk. Trailing NUL required.
/// product ISO fw_cfg bootorder virtio-iso scsi@3 first.
/// product ISO fw_cfg bootorder El Torito ide@ first.
pub const BOOTORDER_PRODUCT: &[u8] =
    b"/pci@i0cf8/ide@1,1/drive@0/disk@0\n/pci@i0cf8/scsi@3/disk@0,0\n/pci@i0cf8/scsi@2/disk@0,0\n\0";

/// Live fw_cfg `bootorder` bytes. Product window → El Torito then virtio-iso.
pub fn bootorder_bytes() -> &'static [u8] {
    if crate::devices::ide_cdrom::product_iso_window_armed() {
        BOOTORDER_PRODUCT
    } else {
        BOOTORDER
    }
}

/// Product boot order keeps virtio-iso before the empty install disk.
/// iso=0 [`boot_order_cd_then_disk`] is unchanged.
/// product ISO fw_cfg bootorder virtio-iso scsi@3 first.
pub fn boot_order_product_virtio_iso_first() -> bool {
    let iso = find_bytes(BOOTORDER_PRODUCT, b"scsi@3");
    let disk = find_bytes(BOOTORDER_PRODUCT, b"scsi@2");
    match (iso, disk) {
        (Some(i), Some(d)) => i < d,
        _ => false,
    }
}

/// Product BDS boots PIIX ATAPI El Torito before virtio-iso / empty disk.
/// product ISO fw_cfg bootorder El Torito ide@ first.
pub fn boot_order_product_eltorito_first() -> bool {
    let ide = find_bytes(BOOTORDER_PRODUCT, b"ide@1,1");
    let iso = find_bytes(BOOTORDER_PRODUCT, b"scsi@3");
    let disk = find_bytes(BOOTORDER_PRODUCT, b"scsi@2");
    match (ide, iso, disk) {
        (Some(cd), Some(i), Some(d)) => cd < i && i < d,
        _ => false,
    }
}

/// iso=0 / lab El Torito: CD (PIIX then virtio-fn1) then virtio disk (ADR-014).
pub fn boot_order_cd_then_disk() -> bool {
    let piix = find_bytes(BOOTORDER, b"ide@1,1/drive@0");
    let fn1 = find_bytes(BOOTORDER, b"ide@0,1/drive@0");
    let slave = find_bytes(BOOTORDER, b"drive@1");
    let disk = find_bytes(BOOTORDER, b"scsi@2");
    match (piix, fn1, slave, disk) {
        (Some(p), Some(f), None, Some(d)) => p < f && f < d,
        _ => false,
    }
}

/// OVMF `ConnectDevicesFromQemu` / `StoreQemuBootOrder` require a C string.
pub fn bootorder_nul_terminated() -> bool {
    matches!(BOOTORDER.last(), Some(&0)) && matches!(BOOTORDER_PRODUCT.last(), Some(&0))
}

/// True when splash-time is 0 ms so OVMF skips BdsWait / FrontPage delay.
pub fn boot_menu_wait_skips_bds() -> bool {
    u16::from_le_bytes(BOOT_MENU_WAIT) == 0
}

fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    for i in 0..=hay.len() - needle.len() {
        if &hay[i..i + needle.len()] == needle {
            return Some(i);
        }
    }
    None
}

fn file_entry_byte(i: usize, size: u32, sel: u16, name: &[u8]) -> u8 {
    match i {
        0..=3 => size.to_be_bytes()[i],
        4..=5 => sel.to_be_bytes()[i - 4],
        6 | 7 => 0,
        8..=63 => {
            let ni = i - 8;
            if ni < name.len() {
                name[ni]
            } else {
                0
            }
        }
        _ => 0,
    }
}

fn file_dir_byte(off: u16) -> u8 {
    const ENTRY: usize = 64;
    let o = off as usize;
    if o < 4 {
        return fwcfg_named_file_count().to_be_bytes()[o];
    }
    let body = o - 4;
    let ent = body / ENTRY;
    let i = body % ENTRY;
    let acpi = crate::devices::ide_cdrom::product_iso_window_armed();
    match ent {
        0 => file_entry_byte(
            i,
            bootorder_bytes().len() as u32,
            FW_CFG_BOOTORDER_SEL,
            b"bootorder",
        ),
        1 => file_entry_byte(i, u32::from(E820_FILE_BYTES), FW_CFG_E820_SEL, b"etc/e820"),
        2 => file_entry_byte(
            i,
            BOOT_MENU_WAIT.len() as u32,
            FW_CFG_BOOT_WAIT_SEL,
            b"etc/boot-menu-wait",
        ),
        3 if acpi => file_entry_byte(
            i,
            u32::from(crate::devices::guest_acpi::ACPI_LOADER_LEN),
            crate::devices::guest_acpi::FW_CFG_ACPI_LOADER_SEL,
            b"etc/table-loader",
        ),
        4 if acpi => file_entry_byte(
            i,
            u32::from(crate::devices::guest_acpi::ACPI_TABLES_LEN),
            crate::devices::guest_acpi::FW_CFG_ACPI_TABLES_SEL,
            b"etc/acpi/tables",
        ),
        5 if acpi => file_entry_byte(
            i,
            u32::from(crate::devices::guest_acpi::ACPI_RSDP_LEN),
            crate::devices::guest_acpi::FW_CFG_ACPI_RSDP_SEL,
            b"etc/acpi/rsdp",
        ),
        _ => 0,
    }
}

/// Six packed QEMU e820 entries: 640 KiB RAM, VGA reserved, RAM to HV PML4,
/// reserved identity tables, RAM up to [`PLATFORM_REPORT_RAM_BYTES`]
/// (2 GiB LowMemory lie), reserved PCI UC `[2GiB, 4GiB)`.
/// Iron `7e5d70f`: type-1 `[0, 2MiB)` covered VGA UC; CpuDxe RefreshGcd
/// `SetMemorySpaceAttributes(WB)` on that GCD range returns UNSUPPORTED.
/// Do **not** lower CMOS (32 MiB LowMemory already ASSERTed). Do **not**
/// retry P3 mid-gap type-2. EPT stays 32 MiB.
pub fn e820_byte(off: u16) -> u8 {
    let o = off as usize;
    let ent = o / 20;
    let i = o % 20;
    let ram_after_hv = HV_IDENTITY_PML4 + HV_IDENTITY_PML4_BYTES;
    let (addr, len, typ) = match ent {
        0 => (0u64, E820_VGA_BASE, E820_RAM),
        1 => (E820_VGA_BASE, E820_VGA_BYTES, E820_RESERVED),
        2 => (
            E820_LOW_1M,
            HV_IDENTITY_PML4.saturating_sub(E820_LOW_1M),
            E820_RAM,
        ),
        3 => (HV_IDENTITY_PML4, HV_IDENTITY_PML4_BYTES, E820_RESERVED),
        4 => (
            ram_after_hv,
            PLATFORM_REPORT_RAM_BYTES.saturating_sub(ram_after_hv),
            E820_RAM,
        ),
        5 => (E820_PCI_UC_BASE, E820_PCI_UC_BYTES, E820_RESERVED),
        _ => return 0,
    };
    if i < 8 {
        addr.to_le_bytes()[i]
    } else if i < 16 {
        len.to_le_bytes()[i - 8]
    } else if i < 20 {
        typ.to_le_bytes()[i - 16]
    } else {
        0
    }
}

fn e820_entry_at(ent: usize) -> (u64, u64, u32) {
    let base = (ent * 20) as u16;
    let mut addr = [0u8; 8];
    let mut len = [0u8; 8];
    let mut typ = [0u8; 4];
    for i in 0..8 {
        addr[i] = e820_byte(base + i as u16);
        len[i] = e820_byte(base + 8 + i as u16);
    }
    for i in 0..4 {
        typ[i] = e820_byte(base + 16 + i as u16);
    }
    (
        u64::from_le_bytes(addr),
        u64::from_le_bytes(len),
        u32::from_le_bytes(typ),
    )
}

/// True when `etc/e820` has a type-2 PCI UC hole at [`E820_PCI_UC_BASE`].
pub fn e820_splits_mtrr_uc_hole() -> bool {
    let (addr, len, typ) = e820_entry_at(5);
    E820_FILE_BYTES == E820_ENTRY_BYTES * E820_ENTRY_COUNT
        && addr == E820_PCI_UC_BASE
        && len == E820_PCI_UC_BYTES
        && typ == E820_RESERVED
}

/// Iron `f9a08c9`: type-2 mid-gap did not split GCD. Kept false.
pub fn e820_splits_gcd_mid_gap() -> bool {
    false
}

/// True when e820 does not claim VGA `[0xA0000, 1MiB)` as type-1 RAM.
///
/// Iron `7e5d70f`: live GPA0 4K matched MTRR (`pde0=0x20b027`) then the
/// same CpuDxe ASSERT. Stop PT peek/poke. First RAM entry was `[0, 2MiB)`.
pub fn e820_splits_vga_below_1m() -> bool {
    let (a0, l0, t0) = e820_entry_at(0);
    let (a1, l1, t1) = e820_entry_at(1);
    a0 == 0
        && l0 == E820_VGA_BASE
        && t0 == E820_RAM
        && a1 == E820_VGA_BASE
        && l1 == E820_VGA_BYTES
        && t1 == E820_RESERVED
        && a0.saturating_add(l0) == E820_VGA_BASE
}

/// CMOS 0x34/0x35 + fw_cfg RAM_SIZE + e820 RAM end at 2 GiB (`Uc32Base`).
pub fn platform_reports_2g_lowmem() -> bool {
    let (addr, len, typ) = e820_entry_at(4);
    let ram_end = addr.saturating_add(len);
    PLATFORM_REPORT_RAM_BYTES == E820_PCI_UC_BASE
        && cmos_above_16m_chunks(PLATFORM_REPORT_RAM_BYTES) == 0x7F00
        && ram_end == PLATFORM_REPORT_RAM_BYTES
        && typ == E820_RAM
        && e820_splits_mtrr_uc_hole()
        && e820_splits_vga_below_1m()
}

/// Memory above 16 MiB in 64 KiB chunks (CMOS 0x34/0x35).
pub fn cmos_above_16m_chunks(ram_bytes: u64) -> u16 {
    const SIXTEEN: u64 = 16 * 1024 * 1024;
    const CHUNK: u64 = 64 * 1024;
    if ram_bytes <= SIXTEEN {
        0
    } else {
        ((ram_bytes - SIXTEEN) / CHUNK) as u16
    }
}

/// Extended memory 1–16 MiB, in KiB (CMOS 0x17/0x18 / 0x30/0x31).
pub fn cmos_extended_kb(ram_bytes: u64) -> u16 {
    const ONE_MIB: u64 = 1024 * 1024;
    const SIXTEEN: u64 = 16 * 1024 * 1024;
    if ram_bytes <= ONE_MIB {
        0
    } else {
        let top = core::cmp::min(ram_bytes, SIXTEEN);
        ((top - ONE_MIB) / 1024) as u16
    }
}

pub fn is_cmos_port(port: u16) -> bool {
    port == CMOS_INDEX_PORT || port == CMOS_DATA_PORT
}

pub fn is_fwcfg_port(port: u16) -> bool {
    port == FW_CFG_SELECTOR_PORT || port == FW_CFG_DATA_PORT || (0x0514..=0x051B).contains(&port)
}

/// QEMU fw_cfg data port. OVMF `IoReadFifo8` is `rep insb` here.
pub fn is_fwcfg_data_port(port: u16) -> bool {
    port == FW_CFG_DATA_PORT
}

pub fn is_timer_port(port: u16) -> bool {
    (0x40..=0x43).contains(&port) || port == 0x61 || port == 0x80 || port == 0x92
}

/// i8042 keyboard controller. Nested VT-x `5d9e346` `IN 0x64`/`0x60`
/// was unhandled `0xFF` (IBF stuck). Status `0x10` = unlocked, buffers
/// empty. Nested Intel `c19b91f` then `KeyboardWaitForValue` Stall on
/// missing OBF after `0xAA`/`0xFF` — ACK those so BDS can Start ATA.
pub fn is_kbc_port(port: u16) -> bool {
    port == 0x60 || port == 0x64
}

/// 8042 status: output-buffer full (data waiting at `0x60`).
const KBC_STAT_OBF: u8 = 0x01;
/// 8042 status: POST complete (set after controller self-test).
const KBC_STAT_SYS: u8 = 0x04;
/// 8042 status: keyboard unlocked (not IBF; unhandled `IN` was `0xFF`).
const KBC_STAT_UNLOCK: u8 = 0x10;
/// 8042 status: the front queue byte came from the AUX / mouse port.
const KBC_STAT_AUXB: u8 = 0x20;
const KBC_QCAP: usize = 64;
const KBC_EXPECT_NONE: u8 = 0;
const KBC_EXPECT_CCB: u8 = 1;
const KBC_EXPECT_OUT: u8 = 2;
const KBC_EXPECT_LED: u8 = 3;
const KBC_EXPECT_EXTRA: u8 = 4;
/// Next data byte is for the aux port (`0xD4`).
const KBC_EXPECT_AUX: u8 = 5;
/// Next data byte is the `0xF0` scancode-set argument.
const KBC_EXPECT_SCANCODE: u8 = 6;
/// Next data byte is the `0xD3` AUX loopback payload.
const KBC_EXPECT_AUX_LOOP: u8 = 7;
/// Next data byte is the `0xD2` keyboard loopback payload.
const KBC_EXPECT_KBD_LOOP: u8 = 8;
/// Command-byte default: translate + enable + system flag (QEMU 8042).
const KBC_CCB_DEFAULT: u8 = 0x47;
/// Command-byte bit 4: keyboard clock disabled (`0xAD` / `0xAE`).
const KBC_CCB_KBD_DISABLE: u8 = 0x10;
/// Command-byte bit 5: AUX / mouse clock disabled.
const KBC_CCB_AUX_DISABLE: u8 = 0x20;

fn kbc_status(p: &Platform) -> u8 {
    let mut s = KBC_STAT_UNLOCK | p.kbc_sys;
    if p.kbc_n > 0 {
        s |= KBC_STAT_OBF;
        if p.kbc_q_aux[0] {
            s |= KBC_STAT_AUXB;
        }
    }
    s
}

fn kbc_irq_sync(p: &Platform) {
    if p.kbc_n == 0 {
        crate::devices::guest_irq::lower_kbd();
        crate::devices::guest_irq::lower_mouse();
        return;
    }
    if p.kbc_q_aux[0] {
        crate::devices::guest_irq::lower_kbd();
        if p.kbc_ccb & 0x02 != 0 {
            crate::devices::guest_irq::raise_mouse();
        } else {
            crate::devices::guest_irq::lower_mouse();
        }
    } else {
        crate::devices::guest_irq::lower_mouse();
        if p.kbc_ccb & 0x01 != 0 {
            crate::devices::guest_irq::raise_kbd();
        } else {
            crate::devices::guest_irq::lower_kbd();
        }
    }
}

fn kbc_push_tagged(p: &mut Platform, b: u8, is_aux: bool) {
    let n = p.kbc_n as usize;
    if n < KBC_QCAP {
        p.kbc_q[n] = b;
        p.kbc_q_aux[n] = is_aux;
        p.kbc_n = p.kbc_n.saturating_add(1);
        kbc_irq_sync(p);
    }
}

fn kbc_push(p: &mut Platform, b: u8) {
    kbc_push_tagged(p, b, false);
}

fn kbc_pop(p: &mut Platform) -> u8 {
    if p.kbc_n == 0 {
        return 0;
    }
    let b = p.kbc_q[0];
    let n = p.kbc_n as usize;
    for i in 1..n {
        p.kbc_q[i - 1] = p.kbc_q[i];
        p.kbc_q_aux[i - 1] = p.kbc_q_aux[i];
    }
    p.kbc_n -= 1;
    kbc_irq_sync(p);
    b
}

fn kbc_mouse_cmd(p: &mut Platform, cmd: u8) {
    if p.mouse_expect_arg {
        p.mouse_expect_arg = false;
        kbc_push_tagged(p, 0xFA, true);
        return;
    }
    match cmd {
        0xFF => {
            p.mouse_reporting = false;
            p.mouse_expect_arg = false;
            kbc_push_tagged(p, 0xFA, true);
            kbc_push_tagged(p, 0xAA, true);
            kbc_push_tagged(p, 0x00, true);
        }
        0xF2 => {
            kbc_push_tagged(p, 0xFA, true);
            kbc_push_tagged(p, 0x00, true);
        }
        0xE9 => {
            kbc_push_tagged(p, 0xFA, true);
            kbc_push_tagged(p, if p.mouse_reporting { 0x20 } else { 0 }, true);
            kbc_push_tagged(p, 0x02, true);
            kbc_push_tagged(p, 0x64, true);
        }
        0xE8 | 0xF3 => {
            kbc_push_tagged(p, 0xFA, true);
            p.mouse_expect_arg = true;
        }
        0xF4 => {
            if !p.mouse_reporting {
                p.mouse_f4_log = true;
            }
            p.mouse_reporting = true;
            kbc_push_tagged(p, 0xFA, true);
        }
        0xF5 | 0xF6 => {
            p.mouse_reporting = false;
            kbc_push_tagged(p, 0xFA, true);
        }
        _ => kbc_push_tagged(p, 0xFA, true),
    }
}

fn kbc_write_cmd(p: &mut Platform, cmd: u8) {
    p.kbc_expect = KBC_EXPECT_NONE;
    match cmd {
        0xAA => {
            p.kbc_sys = KBC_STAT_SYS;
            kbc_push(p, 0x55);
        }
        0xAB => kbc_push(p, 0x00),
        0xA9 => kbc_push(p, 0x00),
        0x20 => kbc_push(p, p.kbc_ccb),
        0x60 => p.kbc_expect = KBC_EXPECT_CCB,
        0xD1 => p.kbc_expect = KBC_EXPECT_OUT,
        0xD2 => p.kbc_expect = KBC_EXPECT_KBD_LOOP,
        0xD3 => p.kbc_expect = KBC_EXPECT_AUX_LOOP,
        0xD4 => p.kbc_expect = KBC_EXPECT_AUX,
        0xA7 => p.kbc_ccb |= KBC_CCB_AUX_DISABLE,
        0xA8 => p.kbc_ccb &= !KBC_CCB_AUX_DISABLE,
        0xAD => p.kbc_ccb |= KBC_CCB_KBD_DISABLE,
        0xAE => p.kbc_ccb &= !KBC_CCB_KBD_DISABLE,
        _ => {}
    }
}

fn kbc_write_data(p: &mut Platform, data: u8) {
    let prev_ccb = p.kbc_ccb;
    match p.kbc_expect {
        KBC_EXPECT_CCB => {
            p.kbc_ccb = data;
            p.kbc_expect = KBC_EXPECT_NONE;
        }
        KBC_EXPECT_OUT => {
            p.kbc_expect = KBC_EXPECT_NONE;
        }
        KBC_EXPECT_AUX => {
            p.kbc_expect = KBC_EXPECT_NONE;
            kbc_mouse_cmd(p, data);
        }
        KBC_EXPECT_AUX_LOOP => {
            p.kbc_expect = KBC_EXPECT_NONE;
            kbc_push_tagged(p, data, true);
        }
        KBC_EXPECT_KBD_LOOP => {
            p.kbc_expect = KBC_EXPECT_NONE;
            kbc_push(p, data);
        }
        KBC_EXPECT_SCANCODE => {
            p.kbc_expect = KBC_EXPECT_NONE;
            kbc_push(p, 0xFA);
            if data == 0x00 {
                // Translated Set 1 reports `0x41`. Raw Set 2 reports `0x02`.
                kbc_push(p, if p.kbc_ccb & 0x40 != 0 { 0x41 } else { 0x02 });
            }
        }
        KBC_EXPECT_LED | KBC_EXPECT_EXTRA => {
            p.kbc_expect = KBC_EXPECT_NONE;
            kbc_push(p, 0xFA);
        }
        _ => match data {
            0xFF => {
                kbc_push(p, 0xFA);
                kbc_push(p, 0xAA);
            }
            0xF2 => {
                kbc_push(p, 0xFA);
                kbc_push(p, 0xAB);
                kbc_push(p, 0x83);
            }
            0xEA | 0xEE => kbc_push(p, 0xEE),
            0xED => {
                kbc_push(p, 0xFA);
                p.kbc_expect = KBC_EXPECT_LED;
            }
            0xF0 => {
                kbc_push(p, 0xFA);
                p.kbc_expect = KBC_EXPECT_SCANCODE;
            }
            0xF3 => {
                kbc_push(p, 0xFA);
                p.kbc_expect = KBC_EXPECT_EXTRA;
            }
            0xF4 | 0xF5 | 0xF6 => kbc_push(p, 0xFA),
            _ => kbc_push(p, 0xFA),
        },
    }
    if p.kbc_ccb != prev_ccb {
        kbc_irq_sync(p);
    }
}

/// 8259 PIC + ELCR. Unhandled `IN` was `0xFF` (all IRQs in service).
pub fn is_pic_port(port: u16) -> bool {
    matches!(port, 0x20 | 0x21 | 0xA0 | 0xA1 | 0x4D0 | 0x4D1)
}

/// OVMF `AcpiTimerLibConstructor` `ASSERT(FALSE)` when `00:00.0` DID is
/// not i440FX `0x1237` / Q35 `0x29C0` / CloudHV `0x0D57` (iron `2cbf9e8`
/// `retcmp=`). Slot 0 stays i440FX so the constructor stores
/// `PIIX4_PMBA_VALUE` `0xB000`. PEI `IoRead32(0)` in `InternalAcpiDelay`
/// is the leftover port-0 path. PIIX4 PMBA timer is `0x408`. QEMU
/// PIIX4 default is `0xB008`. Programmed PMBA+8 is also a timer.
/// Dword IN of `0xB000` is Delay when PCD offset is 0 (word stays PM1 STS).
/// 0xB000 dword timer.
pub fn is_acpi_pm_timer_io(port: u16, size: u8) -> bool {
    if acpi_pm_timer_fixed(port, size) {
        return true;
    }
    with_plat(|p| acpi_pm_timer_pmba(port, p.pmba))
}

fn acpi_pm_timer_fixed(port: u16, size: u8) -> bool {
    (port == 0 && size == 4)
        || (port == 0xB000 && size == 4)
        || (port == PIIX4_PMBA_ALT as u16 && size == 4)
        || (0x408..=0x40B).contains(&port)
        || (0xB008..=0xB00B).contains(&port)
        || (0xAF08..=0xAF0B).contains(&port)
}

fn acpi_pm_timer_pmba(port: u16, pmba: u32) -> bool {
    let base = (pmba & !1).wrapping_add(8);
    let p32 = u32::from(port);
    p32 >= base && p32 < base.wrapping_add(4)
}

fn acpi_pm_timer_matches(port: u16, size: u8, pmba: u32) -> bool {
    acpi_pm_timer_fixed(port, size) || acpi_pm_timer_pmba(port, pmba)
}

/// PIIX4 PM I/O block (64 bytes at PMBA). Timer is at +8; PM1 at +0..+7;
/// other regs RAZ/WI.
pub fn is_piix_pm_io(port: u16) -> bool {
    with_plat(|p| is_piix_pm_io_port(port, p.pmba))
}

/// FADT PM1a (`0xB000` EVT / `0xB004` CNT), Cruzer OVMF `0xAF00` PMBA, plus
/// programmed PMBA +0..+7. PIIX4 PM1 SCI_EN. 0xAF00 PM timer.
/// 0xB000 dword timer. Not `ISO-INSTALL-OK`.
pub fn is_acpi_pm1_io(port: u16) -> bool {
    if (0xB000..=0xB007).contains(&port) || (0xAF00..=0xAF07).contains(&port) {
        return true;
    }
    with_plat(|p| pm1_block_off(port, p.pmba).is_some())
}

/// ACPI 1.0 / PIIX4 `PM1_CNT` bit 0. Linux `acpi_enable` writes this when
/// FADT `SMI_CMD` is nonzero. Our FACP leaves `SMI_CMD` 0 (ACPI 2.0: no
/// mode transition), so `acpi_hw_get_mode` returns ACPI without a PM1
/// write. Reset with SCI_EN set so hardware matches. PIIX4 PM1 SCI_EN.
/// PM1 SCI_EN at reset. Not `ISO-INSTALL-OK`.
pub const PM1_CNT_SCI_EN: u16 = 1;
/// Sleep enable. Ignore so a guest SLP_EN write does not halt the HV.
const PM1_CNT_SLP_EN: u16 = 1 << 13;

fn pm1_block_off(port: u16, pmba: u32) -> Option<u16> {
    if (0xB000..=0xB007).contains(&port) {
        return Some(port - 0xB000);
    }
    if (0xAF00..=0xAF07).contains(&port) {
        return Some(port - 0xAF00);
    }
    let base = (pmba & !1) as u16;
    if port >= base && port < base.wrapping_add(8) {
        Some(port - base)
    } else {
        None
    }
}

fn pm1_read(p: &Platform, off: u16, size: u8) -> u64 {
    let sts = crate::mgmt::guest_power::apply_status(p.pm1_sts);
    let mut blk = [0u8; 8];
    blk[0..2].copy_from_slice(&sts.to_le_bytes());
    blk[2..4].copy_from_slice(&p.pm1_en.to_le_bytes());
    blk[4..6].copy_from_slice(&p.pm1_cnt.to_le_bytes());
    let o = off as usize;
    let n = usize::from(size).min(8);
    let mut v = 0u64;
    for i in 0..n {
        if o + i < 8 {
            v |= u64::from(blk[o + i]) << (8 * i);
        }
    }
    // FADT SMI_CMD is 0: Linux may never write SCI_EN. Log on CNT read.
    if o < 6 && o.saturating_add(n) > 4 {
        note_pm1_sci(p.pm1_cnt);
    }
    v
}

fn pm1_write(p: &mut Platform, off: u16, size: u8, val: u64) {
    let o = off as usize;
    let n = usize::from(size).min(8);
    let mut touched_cnt = false;
    let mut cleared = 0u16;
    for i in 0..n {
        let b = ((val >> (8 * i)) & 0xff) as u8;
        match o + i {
            0 => {
                cleared |= u16::from(b);
                p.pm1_sts &= !u16::from(b);
            }
            1 => {
                cleared |= u16::from(b) << 8;
                p.pm1_sts &= !(u16::from(b) << 8);
            }
            2 => p.pm1_en = (p.pm1_en & 0xFF00) | u16::from(b),
            3 => p.pm1_en = (p.pm1_en & 0x00FF) | (u16::from(b) << 8),
            4 => {
                p.pm1_cnt = (p.pm1_cnt & 0xFF00) | u16::from(b);
                touched_cnt = true;
            }
            5 => {
                p.pm1_cnt = (p.pm1_cnt & 0x00FF) | (u16::from(b) << 8);
                touched_cnt = true;
            }
            _ => {}
        }
    }
    if cleared != 0 {
        crate::mgmt::guest_power::note_cleared(cleared);
    }
    if touched_cnt {
        let written = p.pm1_cnt;
        p.pm1_cnt &= !PM1_CNT_SLP_EN;
        if written & PM1_CNT_SLP_EN != 0 {
            let typ = (written >> 10) & 7;
            crate::mgmt::guest_power::note_s5(typ);
        }
        note_pm1_sci(p.pm1_cnt);
    }
}

/// PM1 enable word. Bit 8 is the power button.
pub fn pm1_enable() -> u16 {
    with_plat(|p| p.pm1_en)
}

fn note_pm1_sci(cnt: u16) {
    if (cnt & PM1_CNT_SCI_EN) == 0 {
        return;
    }
    if !PM1_SCI.swap(true, Ordering::Release) {
        crate::boot::serial::write_line_nowait(
            "boot: guest-UEFI PIIX4 PM1 SCI_EN (not ISO-INSTALL-OK)",
        );
    }
}

fn is_piix_pm_io_port(port: u16, pmba: u32) -> bool {
    let base = pmba & !1;
    let p32 = u32::from(port);
    p32 >= base && p32 < base.wrapping_add(64)
}

fn acpi_pm_timer_shift(port: u16, pmba: u32) -> u32 {
    if port == 0 {
        return 0;
    }
    let base = (pmba & !1).wrapping_add(8);
    let p32 = u32::from(port);
    if p32 >= base && p32 < base.wrapping_add(4) {
        return (p32 - base) * 8;
    }
    if (0x408..=0x40B).contains(&port) {
        return u32::from(port - 0x408) * 8;
    }
    if (0xB008..=0xB00B).contains(&port) {
        return u32::from(port - 0xB008) * 8;
    }
    if (0xAF08..=0xAF0B).contains(&port) {
        return u32::from(port - 0xAF08) * 8;
    }
    if port == 0xB000 || port == PIIX4_PMBA_ALT as u16 {
        return 0;
    }
    0
}

pub fn is_platform_io_port(port: u16) -> bool {
    is_cmos_port(port)
        || is_fwcfg_port(port)
        || is_timer_port(port)
        || is_pic_port(port)
        || is_kbc_port(port)
        || (0xB000..=0xB007).contains(&port)
        || (0xAF00..=0xAF07).contains(&port)
}

/// Local APIC 2 MiB window (`0xFEE00000`). Not a zero sink — version 0
/// is a typical OVMF `GetApicVersion() != 0` DebugAssert (iron `ad78f12`).
pub fn is_xapic_2m_gpa(gpa: u64) -> bool {
    (gpa & !0x1F_FFFF) == 0xFEE0_0000
}

/// Unbacked GPA in the PCI / MMIO hole, below the 4 MiB flash floor.
///
/// Iron `cc7d78a`: 4G identity CR3 made the PCI hole present; EPT sink
/// stopped at 1 GiB so `gpa=0xC01DF1B7` (`reason=0x30`) halted. Include
/// `[2GiB, 0xFFC00000)` (PCI hole at `0xC0000000`, IOAPIC/HPET). Reported
/// LowMemory `[32MiB, 2GiB)` is **not** a sink (lazy 2 MiB WB on EPT;
/// iron `fad19b2` `gpa=0x7bddd000`). The xAPIC 2 MiB window stays excluded so guest-UEFI can map a
/// live 4 KiB page.
pub fn is_platform_sink_gpa(gpa: u64) -> bool {
    const FW_FLOOR: u64 = 0xFFC0_0000;
    if is_xapic_2m_gpa(gpa) {
        return false;
    }
    if crate::devices::guest_virtio_blk::is_virtio_bar_2m_gpa(gpa) {
        return false;
    }
    if crate::devices::guest_nvme::is_nvme_bar_2m_gpa(gpa) {
        return false;
    }
    if crate::devices::guest_e1000e::is_e1000e_bar_2m_gpa(gpa) {
        return false;
    }
    if crate::devices::guest_irq::is_hpet_split_2m_gpa(gpa) {
        return false;
    }
    // ECAM is a trapped MMIO window, never the shared sink or scratch.
    if is_ecam_gpa(gpa) {
        return false;
    }
    gpa >= PLATFORM_REPORT_RAM_BYTES && gpa < FW_FLOOR
}

/// GPA in the 2 GiB LowMemory lie that launch does not identity-map (32 MiB slab).
/// Guest-UEFI maps 2 MiB WB on EPT (iron `fad19b2` `gpa=0x7bddd000`).
pub fn is_unbacked_report_ram_gpa(gpa: u64) -> bool {
    gpa >= PLATFORM_RAM_BYTES && gpa < PLATFORM_REPORT_RAM_BYTES
}

/// QEMU/ICH HPET MMIO. Lives in the 2 MiB sink page at [`HPET_SINK_PAGE`].
pub const HPET_GPA: u64 = 0xFED0_0000;
pub const HPET_SINK_PAGE: u64 = 0xFEC0_0000;
pub const HPET_SINK_OFF: usize = (HPET_GPA - HPET_SINK_PAGE) as usize;
/// Rev 1, 3 timers, 64-bit, Intel vendor — same shape as QEMU `hpet.c`.
/// Bit 15 is `LEG_RT_CAP`. The live table and MMIO clear that bit so Linux
/// never routes the PIT through unimplemented HPET legacy-replacement IRQs.
pub const HPET_CAP_REV: u32 = 0x8086_A201;
/// Live HPET ID: [`HPET_CAP_REV`] with `LEG_RT_CAP` clear (`0x8086_2201`).
pub const HPET_LIVE_CAP_REV: u32 = HPET_CAP_REV & !(1 << 15);

/// PCIe ECAM window. 16 buses × 1 MiB = 16 MiB at `0xB000_0000`.
pub const ECAM_BASE_GPA: u64 = 0xB000_0000;
pub const ECAM_BUS_COUNT: u64 = 16;
pub const ECAM_BYTES: u64 = ECAM_BUS_COUNT * (1 << 20);
pub const ECAM_PAGES: u64 = ECAM_BYTES / 4096;

/// GPA in `[ECAM_BASE_GPA, ECAM_BASE_GPA + ECAM_BYTES)`.
pub fn is_ecam_gpa(gpa: u64) -> bool {
    gpa >= ECAM_BASE_GPA && gpa < ECAM_BASE_GPA.wrapping_add(ECAM_BYTES)
}
/// 10 ns period in femtoseconds.
pub const HPET_CLK_PERIOD_FS: u32 = 10_000_000;
/// ~1 s of HPET time (10 ns ticks) on preemption / HLT / HPET-EPT.
/// Nested VT-x `105ffbe` burned n=1024–2048 at `rip=0x6e812d` with
/// 1e6 ticks (~10 ms) per exit — Delay never finished. Do **not**
/// apply this on PCI config I/O (`5d9e346` n=8192 `ataio=0`).
pub const HPET_MAIN_STEP: u64 = 100_000_000;
/// ~1 ms of HPET time (10 ns ticks) on CPUID / RDMSR / WRMSR / non-HPET EPT.
/// Iron COM2 after leftover+#PF: CPUID exits restart the preemption timer
/// so [`HPET_MAIN_STEP`] never fires and the counter looks frozen
/// (`hpet=22896` through n=256 `leaf=0x4000bd00`). The same restart happens
/// on leftover-DRAM / MMIO EPT storms after `identify_cpu`. Do **not** use
/// [`HPET_MAIN_STEP`] here — 1 s per exit would jump hours. PCI config and
/// ATA I/O stay 0 (`5d9e346`). UART COM I/O uses [`hpet_ticks_from_tsc_delta`]
/// (not this 1 ms quantum). Not `ISO-INSTALL-OK`.
pub const HPET_INSN_STEP: u64 = 100_000;
/// Max HPET ticks injected on one UART COM I/O exit. 10 ns × 400 = 4 µs.
/// Iron `6e5c84a`: earlycon `in al,dx` storm froze `hpet=40191`. A fixed
/// 1 ms (`HPET_INSN_STEP`) per character I/O would jump jiffies. Cap so one
/// exit cannot inject more than a few microseconds. Not PCI/ATA.
pub const HPET_UART_IO_STEP_CAP: u64 = 400;
/// Host TSC ticks per 10 ns HPET tick. Xeon Silver 4110 TSC ≈ 2.1 GHz → 21.
/// Overestimate undercounts guest time (safer than 1 ms/byte).
pub const TSC_PER_HPET_TICK: u64 = 21;

/// Convert host TSC delta to HPET main-counter ticks, capped.
///
/// INVARIANTS:
/// - Returns 0 when `tsc_delta` is below one HPET tick
/// - Never returns more than [`HPET_UART_IO_STEP_CAP`]
pub fn hpet_ticks_from_tsc_delta(tsc_delta: u64) -> u64 {
    if TSC_PER_HPET_TICK == 0 {
        return 0;
    }
    core::cmp::min(tsc_delta / TSC_PER_HPET_TICK, HPET_UART_IO_STEP_CAP)
}

/// HPET GPA in the sink page (for EPT-exit classification).
pub fn is_hpet_gpa(gpa: u64) -> bool {
    (gpa & !0xFFFu64) == HPET_GPA
}

/// Stamp a live HPET into the 2 MiB platform sink (offset [`HPET_SINK_OFF`]).
///
/// INVARIANTS:
/// - Writes only when `sink.len()` covers HPET config + main counter
/// - Does not fake PCI enum
pub fn hpet_init_sink(sink: &mut [u8]) -> bool {
    if sink.len() < HPET_SINK_OFF + 0xF8 {
        return false;
    }
    let h = HPET_SINK_OFF;
    sink[h..h + 4].copy_from_slice(&HPET_CAP_REV.to_le_bytes());
    sink[h + 4..h + 8].copy_from_slice(&HPET_CLK_PERIOD_FS.to_le_bytes());
    sink[h + 0x10..h + 0x14].copy_from_slice(&1u32.to_le_bytes());
    true
}

/// Advance HPET main counter by [`HPET_MAIN_STEP`] (preemption/HLT path).
pub fn hpet_tick_sink(sink: &mut [u8]) -> u64 {
    hpet_tick_sink_by(sink, HPET_MAIN_STEP)
}

/// Advance HPET main counter by `step` (0 = PCI I/O exits keep guest time).
pub fn hpet_tick_sink_by(sink: &mut [u8], step: u64) -> u64 {
    if sink.len() < HPET_SINK_OFF + 0xF8 {
        return 0;
    }
    let off = HPET_SINK_OFF + 0xF0;
    let mut cur = [0u8; 8];
    cur.copy_from_slice(&sink[off..off + 8]);
    let v = u64::from_le_bytes(cur).wrapping_add(step);
    sink[off..off + 8].copy_from_slice(&v.to_le_bytes());
    v
}

pub fn pci_bdf(addr: u32) -> (u8, u8, u8, u8) {
    let bus = ((addr >> 16) & 0xff) as u8;
    let dev = ((addr >> 11) & 0x1f) as u8;
    let fun = ((addr >> 8) & 7) as u8;
    let off = (addr & 0xfc) as u8;
    (bus, dev, fun, off)
}

/// Byte offset in the 256-byte PCI config space.
///
/// QEMU `pci_host_data_read` uses `config_reg | (data_port & 3)`.
/// OVMF often writes CF8 with register `0x0E` (Header Type) and `inb(0xCFC)`.
/// Masking CF8 to `0xFC` first returns Cache Line Size (`0`) instead of `0x80`,
/// so firmware treats PIIX3 as single-function and never scans `00:01.1`.
pub fn pci_cfg_offset(addr: u32, port: u16) -> u8 {
    let data = u32::from(port.wrapping_sub(0xCFC) & 3);
    ((addr | data) & 0xff) as u8
}

pub fn host_pci_config_addr() -> u32 {
    0x8000_0000 | (u32::from(HOST_BRIDGE_DEV) << 11) | (u32::from(HOST_BRIDGE_FN) << 8)
}

pub fn pci_addr_selects_host(addr: u32) -> bool {
    if (addr & 0x8000_0000) == 0 {
        return false;
    }
    let (bus, dev, fun, _) = pci_bdf(addr);
    bus == 0 && dev == HOST_BRIDGE_DEV && fun == HOST_BRIDGE_FN
}

pub fn pci_addr_selects_isa(addr: u32) -> bool {
    if (addr & 0x8000_0000) == 0 {
        return false;
    }
    let (bus, dev, fun, _) = pci_bdf(addr);
    bus == 0 && dev == 1 && fun == 0
}

pub fn pci_addr_selects_pm(addr: u32) -> bool {
    if (addr & 0x8000_0000) == 0 {
        return false;
    }
    let (bus, dev, fun, _) = pci_bdf(addr);
    bus == 0 && dev == PM_BRIDGE_DEV && fun == PM_BRIDGE_FN
}

pub fn pm_pci_config_addr() -> u32 {
    0x8000_0000 | (u32::from(PM_BRIDGE_DEV) << 11) | (u32::from(PM_BRIDGE_FN) << 8)
}

struct Platform {
    pci_addr: u32,
    cmos_idx: u8,
    cmos: [u8; 128],
    fw_sel: u16,
    fw_off: u16,
    fw_buf: [u8; 16],
    /// u16: product ISO ACPI file dir is 4+64*6=388 and table-loader is 1408.
    fw_len: u16,
    pit: u16,
    pit_reload: u16,
    /// Next 0x40 data write is the high byte (16-bit lo/hi).
    pit_hi: bool,
    /// Next unlatched 0x40 read is the high byte (Linux lo/hi access).
    pit_rd_hi: bool,
    /// i8253 access: 1=lo, 2=hi, 3=lo/hi. 0 = not programmed (OVMF IN 0x40).
    pit_access: u8,
    pit_latch: u16,
    /// Remaining latched bytes to return (2 = lo next, 1 = hi next).
    pit_latch_n: u8,
    port61: u8,
    pit2_reload: u16,
    pit2_access: u8,
    pit2_hi: bool,
    pit2_rd_hi: bool,
    pit2_latch: u16,
    pit2_latch_n: u8,
    pit2_gate_tsc: u64,
    pit2_armed: bool,
    cmos_last_sec: u64,
    cmos_last_pie_tsc: u64,
    /// Latched MC146818 register C (`UF`/`PF`/`IRQF`). Cleared on `0x0C` read.
    cmos_reg_c: u8,
    port92: u8,
    pic_imr: [u8; 2],
    pm_timer: u32,
    pmba: u32,
    pm_cmd: u16,
    pm_iose: u8,
    /// PIIX4 PM1a_STS (write-1-to-clear).
    pm1_sts: u16,
    /// PIIX4 PM1a_EN.
    pm1_en: u16,
    /// PIIX4 PM1a_CNT. Bit 0 is SCI_EN (sticky; set at reset). PM1 SCI_EN at reset.
    pm1_cnt: u16,
    /// PIIX3 ISA config (QEMU `piix3_reset`). PIRQ at `0x60–0x63`.
    isa_cfg: [u8; 256],
    /// 8042 output queue (`0x60` reads). Not keystrokes.
    kbc_q: [u8; KBC_QCAP],
    /// True when the matching `kbc_q` byte is an AUX / mouse byte.
    kbc_q_aux: [bool; KBC_QCAP],
    kbc_n: u8,
    kbc_expect: u8,
    kbc_sys: u8,
    kbc_ccb: u8,
    /// Next AUX data byte is a mouse argument (`0xE8` / `0xF3`), not a command.
    mouse_expect_arg: bool,
    mouse_reporting: bool,
    /// First `0xF4` enable is waiting for the one-shot COM2 note.
    mouse_f4_log: bool,
    hpet_cfg: u64,
    hpet_offset: u64,
    hpet_stopped_val: u64,
    hpet_last_main: u64,
    hpet_timer_conf: [u64; 3],
    hpet_timer_comp: [u64; 3],
    /// Windows HPET `GEN_INT_STS`. Linux keeps this 0 (`LEG_RT_CAP` path).
    hpet_int_sts: u64,
    hpet_timer_period: [u64; 3],
    hpet_timer_armed: [bool; 3],
}

impl Platform {
    const fn empty() -> Self {
        Self {
            pci_addr: 0,
            cmos_idx: 0,
            cmos: [0u8; 128],
            fw_sel: 0,
            fw_off: 0,
            fw_buf: [0u8; 16],
            fw_len: 0,
            pit: 0xFFFF,
            pit_reload: 0xFFFF,
            pit_hi: false,
            pit_rd_hi: false,
            pit_access: 0,
            pit_latch: 0,
            pit_latch_n: 0,
            port61: 0x10,
            pit2_reload: 0,
            pit2_access: 0,
            pit2_hi: false,
            pit2_rd_hi: false,
            pit2_latch: 0,
            pit2_latch_n: 0,
            pit2_gate_tsc: 0,
            pit2_armed: false,
            cmos_last_sec: 0,
            cmos_last_pie_tsc: 0,
            cmos_reg_c: 0,
            port92: 0x02,
            pic_imr: [0xFF, 0xFF],
            pm_timer: 0,
            pmba: PIIX4_PMBA_DEFAULT,
            pm_cmd: 0x0001,
            pm_iose: 0,
            pm1_sts: 0,
            pm1_en: 0,
            pm1_cnt: PM1_CNT_SCI_EN,
            isa_cfg: [0u8; 256],
            kbc_q: [0u8; KBC_QCAP],
            kbc_q_aux: [false; KBC_QCAP],
            kbc_n: 0,
            kbc_expect: KBC_EXPECT_NONE,
            kbc_sys: 0,
            kbc_ccb: KBC_CCB_DEFAULT,
            mouse_expect_arg: false,
            mouse_reporting: false,
            mouse_f4_log: false,
            hpet_cfg: 0,
            hpet_offset: 0,
            hpet_stopped_val: 0,
            hpet_last_main: 0,
            hpet_timer_conf: [0; 3],
            hpet_timer_comp: [0; 3],
            hpet_int_sts: 0,
            hpet_timer_period: [0; 3],
            hpet_timer_armed: [false; 3],
        }
    }
}

// JUSTIFICATION: one guest-UEFI platform; firmware is single-threaded after EBS.
// Host tests take the spinlock.
struct GuestPlat(core::cell::UnsafeCell<Platform>);

// SAFETY: exclusive access is enforced by `PLAT_LOCK`.
// KANI-TARGET: guest-UEFI platform mutex (outside Proven Core).
unsafe impl Sync for GuestPlat {}

static PLAT: PerGuest<GuestPlat> = per_guest!(GuestPlat(core::cell::UnsafeCell::new(Platform::empty())));
static PLAT_LOCK: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static CMOS_MEM: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static FWCFG_RAM: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static FWCFG_BOOT: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static FWCFG_E820: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static FWCFG_DIR: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static FWCFG_WAIT: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static FWCFG_ACPI: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static FWCFG_BOOT_PRODUCT_LOG: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static PM1_SCI: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static HOST_ENUM: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static ACPI_PM: PerGuest<AtomicU32> = per_guest!(AtomicU32::new(0));
static LAST_CMOS: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(0));
/// TSC sample at Linux handoff. ACPI PM reads are `(now - base) * PM_HZ / tsc_hz`.
static PM_BASE_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// TSC sample at Linux handoff. HPET main is `(now - base) * 100 MHz / tsc_hz`.
static HPET_BASE_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// Set once at Linux handoff, cleared on slot reset (ADR-025).
static LINUX_CLOCK_LIVE: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// TSC when channel 0 was loaded (or at handoff, until Linux programs it).
static PIT_START_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
/// Next channel-0 IRQ, as a host TSC. 0 means "not scheduled yet".
static PIT_NEXT_IRQ_TSC: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));

fn with_plat<R>(f: impl FnOnce(&mut Platform) -> R) -> R {
    while PLAT_LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: lock held; exclusive mutable access.
    // KANI-TARGET: guest-UEFI platform mutex (outside Proven Core).
    let out = unsafe {
        let p = &mut *PLAT.0.get();
        if p.cmos[0x0D] == 0 && p.cmos[0x15] == 0 && p.cmos[0x35] == 0 {
            fill_cmos(&mut p.cmos);
        }
        if p.isa_cfg[0] == 0 {
            fill_isa_cfg(&mut p.isa_cfg);
        }
        f(p)
    };
    PLAT_LOCK.store(false, Ordering::Release);
    out
}

fn fill_cmos(c: &mut [u8; 128]) {
    c.fill(0);
    c[0x00] = 0x00;
    c[0x02] = 0x00;
    c[0x04] = 0x12;
    c[0x06] = 0x06;
    c[0x07] = 0x16;
    c[0x08] = 0x08;
    c[0x09] = 0x26;
    c[0x0A] = 0x26;
    c[0x0B] = 0x02;
    c[0x0D] = 0x80;
    // Base memory 640 KiB.
    c[0x15] = 0x80;
    c[0x16] = 0x02;
    let ext = cmos_extended_kb(PLATFORM_REPORT_RAM_BYTES).to_le_bytes();
    c[0x17] = ext[0];
    c[0x18] = ext[1];
    c[0x30] = ext[0];
    c[0x31] = ext[1];
    c[0x32] = 0x20;
    let above = cmos_above_16m_chunks(PLATFORM_REPORT_RAM_BYTES).to_le_bytes();
    c[0x34] = above[0];
    c[0x35] = above[1];
}

/// QEMU `piix3_reset` (82371SB). PIRQA–D `0x80` = route disabled.
fn fill_isa_cfg(c: &mut [u8; 256]) {
    c.fill(0);
    let vid = ISA_BRIDGE_VENDOR.to_le_bytes();
    let did = ISA_BRIDGE_DEVICE.to_le_bytes();
    c[0] = vid[0];
    c[1] = vid[1];
    c[2] = did[0];
    c[3] = did[1];
    c[4] = 0x07; // I/O + memory + bus master
    c[7] = 0x02; // medium DEVSEL
    c[10] = 0x01; // PCI-to-ISA bridge
    c[11] = 0x06;
    c[0x0E] = 0x80; // Header Type multifunction
    c[0x4C] = 0x4D;
    c[0x4E] = 0x03;
    c[0x60] = 0x80;
    c[0x61] = 0x80;
    c[0x62] = 0x80;
    c[0x63] = 0x80;
    c[0x69] = 0x02;
    c[0x70] = 0x80;
    c[0x76] = 0x0C;
    c[0x77] = 0x0C;
    c[0x78] = 0x02;
    c[0xA0] = 0x08;
    c[0xA8] = 0x0F;
}

fn select_fwcfg(p: &mut Platform, sel: u16) {
    p.fw_sel = sel;
    p.fw_off = 0;
    p.fw_buf.fill(0);
    match sel {
        FW_CFG_SIGNATURE => {
            p.fw_buf[..4].copy_from_slice(b"QEMU");
            p.fw_len = 4;
        }
        FW_CFG_ID => {
            p.fw_buf[..4].copy_from_slice(&1u32.to_le_bytes());
            p.fw_len = 4;
        }
        FW_CFG_RAM_SIZE => {
            p.fw_buf[..8].copy_from_slice(&PLATFORM_REPORT_RAM_BYTES.to_le_bytes());
            p.fw_len = 8;
            FWCFG_RAM.store(true, Ordering::Release);
        }
        FW_CFG_NB_CPUS | FW_CFG_MAX_CPUS => {
            p.fw_buf[..2].copy_from_slice(&1u16.to_le_bytes());
            p.fw_len = 2;
        }
        FW_CFG_MACHINE_ID => {
            p.fw_buf[..4].copy_from_slice(&1u32.to_le_bytes());
            p.fw_len = 4;
        }
        FW_CFG_FILE_DIR => {
            p.fw_len = (4 + 64 * fwcfg_named_file_count() as usize) as u16;
            FWCFG_DIR.store(true, Ordering::Release);
        }
        FW_CFG_BOOT_MENU => {
            p.fw_buf[..2].copy_from_slice(&1u16.to_le_bytes());
            p.fw_len = 2;
        }
        FW_CFG_BOOTORDER_SEL => {
            p.fw_len = bootorder_bytes().len() as u16;
            FWCFG_BOOT.store(true, Ordering::Release);
            if crate::devices::ide_cdrom::product_iso_window_armed() {
                note_fwcfg_bootorder_product();
            }
        }
        FW_CFG_E820_SEL => {
            p.fw_len = u16::from(E820_FILE_BYTES);
            FWCFG_E820.store(true, Ordering::Release);
        }
        FW_CFG_BOOT_WAIT_SEL => {
            p.fw_buf[..2].copy_from_slice(&BOOT_MENU_WAIT);
            p.fw_len = 2;
            FWCFG_WAIT.store(true, Ordering::Release);
        }
        crate::devices::guest_acpi::FW_CFG_ACPI_LOADER_SEL
            if crate::devices::ide_cdrom::product_iso_window_armed() =>
        {
            p.fw_len = crate::devices::guest_acpi::ACPI_LOADER_LEN;
            note_fwcfg_acpi();
        }
        crate::devices::guest_acpi::FW_CFG_ACPI_TABLES_SEL
            if crate::devices::ide_cdrom::product_iso_window_armed() =>
        {
            p.fw_len = crate::devices::guest_acpi::ACPI_TABLES_LEN;
            note_fwcfg_acpi();
        }
        crate::devices::guest_acpi::FW_CFG_ACPI_RSDP_SEL
            if crate::devices::ide_cdrom::product_iso_window_armed() =>
        {
            p.fw_len = crate::devices::guest_acpi::ACPI_RSDP_LEN;
            note_fwcfg_acpi();
        }
        _ => {
            p.fw_len = 0;
        }
    }
}

fn note_fwcfg_acpi() {
    if !FWCFG_ACPI.swap(true, Ordering::Release) {
        crate::boot::serial::write_line_nowait(
            "boot: product ISO fw_cfg ACPI MADT (not ISO-INSTALL-OK)",
        );
    }
}

fn note_fwcfg_bootorder_product() {
    if !FWCFG_BOOT_PRODUCT_LOG.swap(true, Ordering::Release) {
        crate::boot::serial::write_line_nowait(
            "boot: product ISO fw_cfg bootorder El Torito ide@ first (not ISO-INSTALL-OK)",
        );
    }
}

fn note_cmos_mem(idx: u8) {
    if matches!(
        idx,
        0x17 | 0x18 | 0x30 | 0x31 | 0x34 | 0x35 | 0x5B | 0x5C | 0x5D
    ) {
        CMOS_MEM.store(true, Ordering::Release);
    }
}

pub fn reset() {
    with_plat(|p| {
        *p = Platform::empty();
        fill_cmos(&mut p.cmos);
        fill_isa_cfg(&mut p.isa_cfg);
    });
    CMOS_MEM.store(false, Ordering::Release);
    FWCFG_RAM.store(false, Ordering::Release);
    FWCFG_BOOT.store(false, Ordering::Release);
    FWCFG_E820.store(false, Ordering::Release);
    FWCFG_DIR.store(false, Ordering::Release);
    FWCFG_WAIT.store(false, Ordering::Release);
    FWCFG_ACPI.store(false, Ordering::Release);
    FWCFG_BOOT_PRODUCT_LOG.store(false, Ordering::Release);
    PM1_SCI.store(false, Ordering::Release);
    HOST_ENUM.store(false, Ordering::Release);
    ACPI_PM.store(0, Ordering::Release);
    LAST_CMOS.store(0, Ordering::Release);
    PM_BASE_TSC.store(0, Ordering::Release);
    HPET_BASE_TSC.store(0, Ordering::Release);
    LINUX_CLOCK_LIVE.store(false, Ordering::Release);
    PIT_START_TSC.store(0, Ordering::Release);
    PIT_NEXT_IRQ_TSC.store(0, Ordering::Release);
    crate::mgmt::guest_power::clear();
    crate::devices::guest_irq::reset();
    crate::devices::guest_uart::reset();
}

/// Step the i8253 channel-0 counter. Linux `nolapic` `clockevent_i8253`
/// latches this 16-bit value; the old stub wrote `val | 0x00FF` and never
/// returned a high byte.
pub fn pit_tick() {
    with_plat(pit_tick_locked);
}

fn pit_tick_locked(p: &mut Platform) {
    let step = 0x40u16;
    if p.pit <= step {
        p.pit = if p.pit_reload == 0 {
            0xFFFF
        } else {
            p.pit_reload
        };
    } else {
        p.pit = p.pit.wrapping_sub(step);
    }
}

fn pit_write_cmd(p: &mut Platform, val: u8) {
    let ch = (val >> 6) & 3;
    if ch == 2 && linux_clock_live() {
        pit2_write_cmd(p, val);
        return;
    }
    if ch != 0 {
        return;
    }
    let access = (val >> 4) & 3;
    if access == 0 {
        p.pit_latch = pit_count_now(p);
        p.pit_latch_n = 2;
        return;
    }
    p.pit_hi = false;
    p.pit_rd_hi = false;
    p.pit_access = access;
    p.pit_latch_n = 0;
    p.pit = 0xFFFF;
}

fn pit_write_data(p: &mut Platform, val: u8) {
    if p.pit_access == 1 {
        p.pit_reload = (p.pit_reload & 0xFF00) | u16::from(val);
        pit_commit_count(p);
        return;
    }
    if p.pit_access == 2 {
        p.pit_reload = (p.pit_reload & 0x00FF) | (u16::from(val) << 8);
        pit_commit_count(p);
        return;
    }
    if !p.pit_hi {
        p.pit_reload = (p.pit_reload & 0xFF00) | u16::from(val);
        p.pit_hi = true;
    } else {
        p.pit_reload = (p.pit_reload & 0x00FF) | (u16::from(val) << 8);
        pit_commit_count(p);
        p.pit_hi = false;
    }
}

fn pit_commit_count(p: &mut Platform) {
    p.pit = if p.pit_reload == 0 {
        0xFFFF
    } else {
        p.pit_reload
    };
    if linux_clock_live() {
        PIT_START_TSC.store(crate::arch::cpu::rdtsc(), Ordering::Release);
        PIT_NEXT_IRQ_TSC.store(0, Ordering::Release);
    }
}

fn pit_count_now(p: &Platform) -> u16 {
    if linux_clock_live() {
        let hz = crate::boot::raynu_f_flag::tsc_hz();
        let start = PIT_START_TSC.load(Ordering::Acquire);
        let now = crate::arch::cpu::rdtsc();
        return pit_counter_from_tsc(now.wrapping_sub(start), p.pit_reload, hz);
    }
    p.pit
}

fn pit2_hz() -> u64 {
    let hz = crate::boot::raynu_f_flag::tsc_hz();
    if hz == 0 {
        crate::devices::lapic_virt::TSC_HZ_FALLBACK
    } else {
        hz
    }
}

fn pit2_count_now(p: &Platform) -> u16 {
    if !p.pit2_armed {
        return p.pit2_reload;
    }
    let now = crate::arch::cpu::rdtsc();
    pit_counter_from_tsc(now.wrapping_sub(p.pit2_gate_tsc), p.pit2_reload, pit2_hz())
}

fn pit2_out_high(p: &Platform) -> bool {
    if !p.pit2_armed {
        return false;
    }
    let now = crate::arch::cpu::rdtsc();
    let elapsed = now.wrapping_sub(p.pit2_gate_tsc);
    let ticks = (elapsed as u128) * u128::from(PIT_HZ) / u128::from(pit2_hz());
    ticks >= u128::from(pit_counts(p.pit2_reload))
}

fn pit2_write_cmd(p: &mut Platform, val: u8) {
    let access = (val >> 4) & 3;
    if access == 0 {
        p.pit2_latch = pit2_count_now(p);
        p.pit2_latch_n = 2;
        return;
    }
    p.pit2_hi = false;
    p.pit2_rd_hi = false;
    p.pit2_access = access;
    p.pit2_latch_n = 0;
    // Mode 0 clears OUT on the command write until the reload finishes.
    p.pit2_armed = false;
}

fn pit2_commit_reload(p: &mut Platform) {
    if (p.port61 & 0x01) != 0 {
        p.pit2_gate_tsc = crate::arch::cpu::rdtsc();
        p.pit2_armed = true;
    }
}

fn pit2_write_data(p: &mut Platform, val: u8) {
    if p.pit2_access == 1 {
        p.pit2_reload = (p.pit2_reload & 0xFF00) | u16::from(val);
        pit2_commit_reload(p);
        return;
    }
    if p.pit2_access == 2 {
        p.pit2_reload = (p.pit2_reload & 0x00FF) | (u16::from(val) << 8);
        pit2_commit_reload(p);
        return;
    }
    if !p.pit2_hi {
        p.pit2_reload = (p.pit2_reload & 0xFF00) | u16::from(val);
        p.pit2_hi = true;
    } else {
        p.pit2_reload = (p.pit2_reload & 0x00FF) | (u16::from(val) << 8);
        p.pit2_hi = false;
        pit2_commit_reload(p);
    }
}

fn pit2_read_data(p: &mut Platform) -> u8 {
    if p.pit2_latch_n == 2 {
        p.pit2_latch_n = 1;
        return p.pit2_latch as u8;
    }
    if p.pit2_latch_n == 1 {
        p.pit2_latch_n = 0;
        return (p.pit2_latch >> 8) as u8;
    }
    let count = pit2_count_now(p);
    if p.pit2_access == 2 {
        return (count >> 8) as u8;
    }
    if p.pit2_access == 3 {
        if !p.pit2_rd_hi {
            p.pit2_rd_hi = true;
            return count as u8;
        }
        p.pit2_rd_hi = false;
        return (count >> 8) as u8;
    }
    count as u8
}

/// MC146818 periodic rate. Rates 1 and 2 are 256 Hz and 128 Hz; 3..=15
/// follow `32768 >> (rate - 1)`. Rate 0 disables the periodic flag.
fn cmos_periodic_hz(rate: u8) -> u64 {
    match rate {
        1 => 256,
        2 => 128,
        3..=15 => 32768u64 >> (rate - 1),
        _ => 0,
    }
}

/// Latch MC146818 register C. Returns true on the `IRQF` 0→1 edge.
fn cmos_update_flags(p: &mut Platform, now: u64) -> bool {
    if let Some(unix) = crate::mgmt::host_clock::wall_unix_now() {
        // UF latches on a second advance even when UIE is clear.
        if p.cmos_last_sec != 0 && unix != p.cmos_last_sec {
            p.cmos_reg_c |= 0x10;
        }
        p.cmos_last_sec = unix;
    }
    let hz = cmos_periodic_hz(p.cmos[0x0A] & 0x0F);
    if hz != 0 {
        let period = (pit2_hz() / hz).max(1);
        // PF latches when the interval elapses even when PIE is clear.
        if p.cmos_last_pie_tsc == 0 || now.wrapping_sub(p.cmos_last_pie_tsc) >= period {
            p.cmos_reg_c |= 0x40;
            p.cmos_last_pie_tsc = now;
        }
    }
    let had_irqf = (p.cmos_reg_c & 0x80) != 0;
    // IRQF only when an enabled interrupt condition is active (PIE/AIE/UIE).
    if (p.cmos_reg_c & p.cmos[0x0B] & 0x70) != 0 {
        p.cmos_reg_c |= 0x80;
    }
    !had_irqf && (p.cmos_reg_c & 0x80) != 0
}

/// ISA RTC IRQ. IOAPIC pin 8. Linux never raises or lowers this GSI here.
pub const RTC_GSI: u8 = 8;

/// Raise RTC GSI 8 on a Windows `IRQF` edge. No-op for Linux.
pub fn poll_rtc_timer() -> bool {
    if !crate::devices::guest_hyperv::enabled() || !linux_clock_live() {
        return false;
    }
    let raise = with_plat(|p| cmos_update_flags(p, crate::arch::cpu::rdtsc()));
    if raise {
        crate::devices::guest_irq::raise_ioapic_gsi(RTC_GSI);
        true
    } else {
        false
    }
}

fn pit_read_data(p: &mut Platform) -> u8 {
    if p.pit_latch_n == 2 {
        p.pit_latch_n = 1;
        return p.pit_latch as u8;
    }
    if p.pit_latch_n == 1 {
        p.pit_latch_n = 0;
        return (p.pit_latch >> 8) as u8;
    }
    let count = pit_count_now(p);
    if p.pit_access == 3 {
        if !p.pit_rd_hi {
            p.pit_rd_hi = true;
            return count as u8;
        }
        p.pit_rd_hi = false;
        let v = (count >> 8) as u8;
        if !linux_clock_live() {
            pit_tick_locked(p);
        }
        return v;
    }
    let v = count as u8;
    if !linux_clock_live() {
        pit_tick_locked(p);
    }
    v
}

/// 24-bit ACPI PM timer reads (OVMF `InternalAcpiDelay`). Not PIT.
pub fn acpi_pm_timer_reads() -> u32 {
    ACPI_PM.load(Ordering::Acquire)
}

/// ACPI power-management timer, 3.579545 MHz (ACPI spec). 24-bit.
pub const ACPI_PM_HZ: u64 = 3_579_545;

/// ~1.17 s of ACPI PM time (3.579545 MHz, 24-bit). Nested VT-x `2674629`:
/// BOTH-OK then n=32768 `ataio=0` `acpi=16612` `port=0` `hpet=10`
/// (`in eax,dx` at `rip=0x6fb153`). 64 Ki step is ~18 ms so a 1 s
/// `MicroSecondDelay` / BdsWait takes ~55 INs; ~300 waits burned the
/// cap before AtaAtapiPassThru. One step ≥ 1 s of PM ticks.
pub const ACPI_PM_STEP: u32 = 0x0040_0000;

/// i8254 frequency. Channel 2 loaded with `0xFFFF` is the ~55 ms interval
/// GRUB's `grub_tsc_calibrate_from_pit` measures.
pub const PIT_HZ: u64 = 1_193_182;
/// Counts GRUB writes to counter 2 (`0xFFFF` means 65536 ticks).
pub const PIT2_GRUB_COUNTS: u64 = 0x1_0000;

struct Pit2Gate {
    /// Speaker port bit 0. Rising edge starts the 55 ms count.
    on: AtomicBool,
    start: AtomicU64,
}

static PIT2: PerGuest<Pit2Gate> = per_guest!(Pit2Gate {
    on: AtomicBool::new(false),
    start: AtomicU64::new(0),
});

/// TSC ticks for GRUB's channel-2 wait at `tsc_hz` (0 → 2.1 GHz).
pub fn pit2_grub_wait_ticks(tsc_hz: u64) -> u64 {
    let hz = if tsc_hz == 0 { 2_100_000_000 } else { tsc_hz };
    hz.saturating_mul(PIT2_GRUB_COUNTS) / PIT_HZ
}

/// Clear the RayNu-F PIT channel-2 gate. Call at each RayNu-F launch.
pub fn raynu_f_pit2_reset() {
    PIT2.on.store(false, Ordering::Release);
    PIT2.start.store(0, Ordering::Release);
}

/// RayNu-F PIT for GRUB's TSC calibration.
///
/// On this path every other IN is `0xFF`, so `grub_pit_wait` used to see
/// speaker bit 5 already set and skip the wait. The measured TSC delta was
/// a handful of exits, GRUB's rate came out about 20× high, and each menu
/// second lasted about 20 wall seconds (`9147cad0`: countdown `1s` at
/// `wall_ms=600005`). Channel 2 now runs for a real ~55 ms after the gate
/// rises. Bit 5 stays clear until that interval ends.
///
/// Returns the new RAX for an IN, or `Some(rax)` for an OUT we consume.
/// `None` means this port is not the calibrator.
pub fn raynu_f_pit2_io(
    port: u16,
    is_in: bool,
    size: u8,
    rax: u64,
    tsc: u64,
    tsc_hz: u64,
) -> Option<u64> {
    if !is_in && (port == 0x42 || port == 0x43) {
        return Some(rax);
    }
    if port != 0x61 {
        return None;
    }
    if !is_in {
        let gate = (rax as u8) & 0x01 != 0;
        if gate && !PIT2.on.swap(true, Ordering::AcqRel) {
            PIT2.start.store(tsc, Ordering::Release);
        } else if !gate {
            PIT2.on.store(false, Ordering::Release);
        }
        return Some(rax);
    }
    let on = PIT2.on.load(Ordering::Acquire);
    let start = PIT2.start.load(Ordering::Acquire);
    let done = on && tsc.wrapping_sub(start) >= pit2_grub_wait_ticks(tsc_hz);
    let mut v = 0u8;
    if on {
        v |= 0x01;
    }
    if done {
        v |= 0x20;
    }
    let mask = match size {
        1 => 0xffu64,
        2 => 0xffff,
        _ => 0xffff_ffff,
    };
    Some((rax & !mask) | (u64::from(v) & mask))
}

/// 24-bit PM ticks for `delta_tsc` at `tsc_hz`. The multiply is `u128`
/// so 72 h at 2.1 GHz does not wrap a 64-bit product (ADR-025).
pub fn pm_ticks_from_tsc(delta_tsc: u64, tsc_hz: u64) -> u128 {
    if tsc_hz == 0 {
        return 0;
    }
    (delta_tsc as u128) * u128::from(ACPI_PM_HZ) / u128::from(tsc_hz)
}

/// 24-bit ACPI PM counter at `now`, counting from `base`.
pub fn pm_timer_from_tsc(now: u64, base: u64, tsc_hz: u64) -> u32 {
    (pm_ticks_from_tsc(now.wrapping_sub(base), tsc_hz) as u32) & 0x00FF_FFFF
}

/// Shift Linux PM/HPET/PIT bases by the pause duration. Caller holds
/// `GuestLock[slot]`. A zero `PIT_NEXT_IRQ_TSC` stays unarmed. An armed
/// `HPET_BASE_TSC` never lands on its unarmed value 0.
pub fn shift_clocks_for_pause(slot: usize, delta: u64) {
    if delta == 0
        || slot >= crate::guest::slot::MAX_GUESTS
        || !LINUX_CLOCK_LIVE.of(slot).load(Ordering::Acquire)
    {
        return;
    }
    let pm = PM_BASE_TSC.of(slot).load(Ordering::Acquire);
    PM_BASE_TSC
        .of(slot)
        .store(pm.wrapping_add(delta), Ordering::Release);
    let hpet = HPET_BASE_TSC.of(slot).load(Ordering::Acquire);
    let next = hpet.wrapping_add(delta);
    let next = if hpet != 0 && next == 0 { 1 } else { next };
    HPET_BASE_TSC.of(slot).store(next, Ordering::Release);
    let pit = PIT_START_TSC.of(slot).load(Ordering::Acquire);
    PIT_START_TSC
        .of(slot)
        .store(pit.wrapping_add(delta), Ordering::Release);
    let next = PIT_NEXT_IRQ_TSC.of(slot).load(Ordering::Acquire);
    PIT_NEXT_IRQ_TSC.of(slot).store(
        crate::mgmt::guest_pause::shift_tsc_stamp(next, delta),
        Ordering::Release,
    );
    crate::guest::slot::with_slot(slot, || {
        with_plat(|p| {
            if p.pit2_armed {
                p.pit2_gate_tsc = p.pit2_gate_tsc.wrapping_add(delta);
            }
            if p.cmos_last_pie_tsc != 0 {
                p.cmos_last_pie_tsc = p.cmos_last_pie_tsc.wrapping_add(delta);
            }
        });
    });
}

#[cfg(test)]
pub fn pause_clock_snapshot(slot: usize) -> (bool, u64, u64, u64, u64) {
    (
        LINUX_CLOCK_LIVE.of(slot).load(Ordering::Acquire),
        PM_BASE_TSC.of(slot).load(Ordering::Acquire),
        HPET_BASE_TSC.of(slot).load(Ordering::Acquire),
        PIT_START_TSC.of(slot).load(Ordering::Acquire),
        PIT_NEXT_IRQ_TSC.of(slot).load(Ordering::Acquire),
    )
}

/// TSC sample used as the HPET / Hyper-V time-ref base. 0 before the clock is armed.
pub fn hpet_base_tsc() -> u64 {
    HPET_BASE_TSC.load(Ordering::Acquire)
}

/// Slot-named HPET / Hyper-V time-ref base. Read-only; does not use `slot::current()`.
pub fn hpet_base_tsc_of(slot: usize) -> u64 {
    HPET_BASE_TSC.of(slot).load(Ordering::Acquire)
}

/// Arm [`HPET_BASE_TSC`] once when a live counter is first read.
pub fn arm_hpet_base(now: u64) {
    if HPET_BASE_TSC.load(Ordering::Acquire) == 0 {
        HPET_BASE_TSC.store(now, Ordering::Release);
    }
}

/// Arm the real-time guest clock once. A second call keeps the first base.
/// Linux handoff is the caller (`RAYNU_F_LINUX_HANDOFF && !RAYNU_F_MODE`).
pub fn arm_linux_clock(now: u64) {
    if LINUX_CLOCK_LIVE.swap(true, Ordering::AcqRel) {
        return;
    }
    PM_BASE_TSC.store(now, Ordering::Release);
    arm_hpet_base(now);
    PIT_START_TSC.store(now, Ordering::Release);
    PIT_NEXT_IRQ_TSC.store(0, Ordering::Release);
}

/// Counts in one channel-0 period. A reload of 0 is 65536 counts.
pub fn pit_counts(reload: u16) -> u64 {
    if reload == 0 {
        65536
    } else {
        u64::from(reload)
    }
}

/// Host TSC ticks for one channel-0 period at `tsc_hz` (0 → 2.1 GHz).
pub fn pit_period_tsc(reload: u16, tsc_hz: u64) -> u64 {
    let hz = if tsc_hz == 0 { 2_100_000_000 } else { tsc_hz };
    let p = u128::from(pit_counts(reload)) * u128::from(hz) / u128::from(PIT_HZ);
    p.max(1) as u64
}

/// Channel-0 count after `elapsed_tsc`, counting down from `reload`.
pub fn pit_counter_from_tsc(elapsed_tsc: u64, reload: u16, tsc_hz: u64) -> u16 {
    if tsc_hz == 0 {
        return reload;
    }
    let counts = u128::from(pit_counts(reload));
    let ticks = (elapsed_tsc as u128) * u128::from(PIT_HZ) / u128::from(tsc_hz);
    let phase = ticks % counts;
    let left = counts - phase;
    if left == 65536 {
        0
    } else {
        left as u16
    }
}

/// Next deadline strictly after `now`, on the grid `deadline + k * period`.
pub fn advance_deadline(deadline: u64, now: u64, period: u64) -> u64 {
    let period = period.max(1);
    if now < deadline {
        return deadline;
    }
    let late = now.wrapping_sub(deadline) as u128;
    let k = late / u128::from(period) + 1;
    deadline.wrapping_add((k * u128::from(period)) as u64)
}

/// One channel-0 edge is due. The next deadline moves by exact multiples
/// of `period_tsc`, so a late exit does not accumulate phase error.
/// False when the Linux clock is not live.
pub fn pit_poll_irq_due(now: u64, tsc_hz: u64) -> bool {
    if !linux_clock_live() || tsc_hz == 0 {
        return false;
    }
    let reload = with_plat(|p| p.pit_reload);
    let period = pit_period_tsc(reload, tsc_hz);
    let mut next = PIT_NEXT_IRQ_TSC.load(Ordering::Acquire);
    if next == 0 {
        let start = PIT_START_TSC.load(Ordering::Acquire);
        next = start.wrapping_add(period);
    }
    if now < next {
        PIT_NEXT_IRQ_TSC.store(next, Ordering::Release);
        return false;
    }
    PIT_NEXT_IRQ_TSC.store(advance_deadline(next, now, period), Ordering::Release);
    true
}

/// Live clock owns the raise decision. `None` means the caller uses the
/// stepped `raise_pit`. `Some` is whether an unmasked edge was raised.
pub fn linux_pit_edge(now: u64) -> Option<bool> {
    if !linux_clock_live() {
        return None;
    }
    let hz = crate::boot::raynu_f_flag::tsc_hz();
    let due = pit_poll_irq_due(now, hz);
    let raised = due && crate::devices::guest_irq::pit_line_unmasked();
    if raised {
        crate::devices::guest_irq::raise_pit_line();
    }
    Some(raised)
}

/// IRQ 0 is delivered only when the edge is due and the PIC or the
/// IOAPIC pin is unmasked (ADR-025).
pub fn pit_irq_due_raises(due: bool, pic_unmasked: bool, gsi2_unmasked: bool) -> bool {
    due && (pic_unmasked || gsi2_unmasked)
}

/// True after [`arm_linux_clock`] when the TSC rate is known.
pub fn linux_clock_live() -> bool {
    LINUX_CLOCK_LIVE.load(Ordering::Acquire) && crate::boot::raynu_f_flag::tsc_hz() > 0
}

/// HPET main-counter ticks (100 MHz, 10 ns) from a TSC delta.
pub fn hpet_from_tsc(now: u64, base: u64, tsc_hz: u64) -> u64 {
    if tsc_hz == 0 {
        return 0;
    }
    let delta = now.wrapping_sub(base) as u128;
    ((delta * 100_000_000u128) / u128::from(tsc_hz)) as u64
}

/// Monotonic HPET main: never moves backward when another vCPU exits later
/// with an older sample already written.
pub fn hpet_live_main(cur: u64, now: u64, base: u64, tsc_hz: u64) -> u64 {
    cur.max(hpet_from_tsc(now, base, tsc_hz))
}

/// Zero the HPET main counter. `SINK_HPA` is kept across a guest reboot,
/// and [`hpet_live_sink`] will not step backward, so a second boot would
/// otherwise sit on the previous boot's count until uptime catches up.
pub fn hpet_reset_main_sink(sink: &mut [u8]) -> bool {
    if sink.len() < HPET_SINK_OFF + 0xF8 {
        return false;
    }
    let off = HPET_SINK_OFF + 0xF0;
    sink[off..off + 8].copy_from_slice(&0u64.to_le_bytes());
    true
}

/// Write the live HPET main counter. Returns the value stored.
pub fn hpet_live_sink(sink: &mut [u8], now: u64, tsc_hz: u64) -> u64 {
    if sink.len() < HPET_SINK_OFF + 0xF8 || !linux_clock_live() {
        return 0;
    }
    let off = HPET_SINK_OFF + 0xF0;
    let mut cur = [0u8; 8];
    cur.copy_from_slice(&sink[off..off + 8]);
    let base = HPET_BASE_TSC.load(Ordering::Acquire);
    let v = hpet_live_main(u64::from_le_bytes(cur), now, base, tsc_hz);
    sink[off..off + 8].copy_from_slice(&v.to_le_bytes());
    v
}

/// BCD byte. `26` → `0x26`.
pub fn to_bcd(v: u32) -> u8 {
    let v = v % 100;
    ((v / 10) << 4 | (v % 10)) as u8
}

/// CMOS clock bytes from a unix second. Weekday is 1 = Sunday.
pub struct CmosBcd {
    pub sec: u8,
    pub min: u8,
    pub hour: u8,
    pub dow: u8,
    pub day: u8,
    pub month: u8,
    pub year: u8,
    pub century: u8,
}

pub fn cmos_bcd_from_unix(unix: u64) -> CmosBcd {
    let (y, m, d, h, min, s) = crate::mgmt::host_clock::civil_from_unix(unix);
    let days = unix / 86_400;
    // 1970-01-01 was Thursday. Sunday = 0, CMOS Sunday = 1.
    let wday = ((days + 4) % 7) as u32;
    CmosBcd {
        sec: to_bcd(s),
        min: to_bcd(min),
        hour: to_bcd(h),
        dow: to_bcd(wday + 1),
        day: to_bcd(d),
        month: to_bcd(m),
        year: to_bcd((y.rem_euclid(100)) as u32),
        century: to_bcd((y.div_euclid(100)) as u32),
    }
}

/// Live CMOS data-port byte. `0x0A` keeps the stored rate bits and clears UIP.
pub fn cmos_live_byte(unix: u64, idx: u8, status_a: u8) -> u8 {
    let c = cmos_bcd_from_unix(unix);
    match idx {
        0x00 => c.sec,
        0x02 => c.min,
        0x04 => c.hour,
        0x06 => c.dow,
        0x07 => c.day,
        0x08 => c.month,
        0x09 => c.year,
        0x32 => c.century,
        0x0A => status_a & 0x7F,
        _ => status_a,
    }
}

fn cmos_data_byte(p: &Platform, idx: u8) -> u8 {
    if matches!(
        idx,
        0x00 | 0x02 | 0x04 | 0x06 | 0x07 | 0x08 | 0x09 | 0x32 | 0x0A
    ) {
        if let Some(unix) = crate::mgmt::host_clock::wall_unix_now() {
            return cmos_live_byte(unix, idx, p.cmos[0x0A]);
        }
    }
    p.cmos[idx as usize]
}

fn tick_pm_timer(p: &mut Platform) -> u32 {
    ACPI_PM.fetch_add(1, Ordering::AcqRel);
    if linux_clock_live() {
        let now = crate::arch::cpu::rdtsc();
        let base = PM_BASE_TSC.load(Ordering::Acquire);
        let hz = crate::boot::raynu_f_flag::tsc_hz();
        return pm_timer_from_tsc(now, base, hz);
    }
    let v = p.pm_timer & 0x00FF_FFFF;
    p.pm_timer = p.pm_timer.wrapping_add(ACPI_PM_STEP);
    v
}

pub fn cmos_mem_served() -> bool {
    CMOS_MEM.load(Ordering::Acquire)
}

pub fn fwcfg_ram_served() -> bool {
    FWCFG_RAM.load(Ordering::Acquire)
}

pub fn fwcfg_bootorder_served() -> bool {
    FWCFG_BOOT.load(Ordering::Acquire)
}

pub fn fwcfg_e820_served() -> bool {
    FWCFG_E820.load(Ordering::Acquire)
}

/// True when PEI selected fw_cfg file directory (`QemuFwCfgFindFile`).
pub fn fwcfg_file_dir_served() -> bool {
    FWCFG_DIR.load(Ordering::Acquire)
}

pub fn fwcfg_boot_wait_served() -> bool {
    FWCFG_WAIT.load(Ordering::Acquire)
}

/// Product ISO `etc/table-loader` / MADT served. iso=0 stays false.
pub fn fwcfg_acpi_served() -> bool {
    FWCFG_ACPI.load(Ordering::Acquire)
}

/// Last CMOS index (NMI bit stripped). Nested VT-x `5b2739a` died on `port=0x71`.
pub fn last_cmos_index() -> u8 {
    LAST_CMOS.load(Ordering::Acquire)
}

pub fn host_bridge_enumerated() -> bool {
    HOST_ENUM.load(Ordering::Acquire)
}

/// Honest platform-memory evidence: CMOS size, fw_cfg RAM_SIZE, or etc/e820.
pub fn platform_memory_served() -> bool {
    cmos_mem_served() || fwcfg_ram_served() || fwcfg_e820_served()
}

/// Header Type byte (bits 23:16 of config dword `0x0C`) has the multifunction bit.
pub fn pci_header_is_multifunction(dword_0c: u32) -> bool {
    ((dword_0c >> 16) & 0xff) == 0x80
}

pub fn pci_write_addr(addr: u32) {
    with_plat(|p| p.pci_addr = addr);
}

pub fn pci_read_addr() -> u32 {
    with_plat(|p| p.pci_addr)
}

fn host_dword(off: u8) -> u32 {
    match off {
        0x00 => u32::from(HOST_BRIDGE_VENDOR) | (u32::from(HOST_BRIDGE_DEVICE) << 16),
        0x04 => 0x0000_0006,
        0x08 => 0x0600_0000,
        0x0C => 0x0000_0000,
        _ => 0,
    }
}

fn isa_dword(p: &Platform, off: u8) -> u32 {
    let o = off as usize;
    u32::from_le_bytes([
        p.isa_cfg[o],
        p.isa_cfg[o + 1],
        p.isa_cfg[o + 2],
        p.isa_cfg[o + 3],
    ])
}

/// PIIX3 ISA has no BAR/ROM. Writes to 0x10–0x27 and expansion ROM 0x30 stay 0.
fn isa_cfg_offset_is_raz_bar(o: usize) -> bool {
    (0x10..0x28).contains(&o) || (0x30..0x34).contains(&o)
}

fn isa_write_cfg(cfg: &mut [u8; 256], off: u8, size: u8, val: u32) {
    let n = match size {
        1 => 1usize,
        2 => 2,
        _ => 4,
    };
    for i in 0..n {
        let o = off as usize + i;
        if o >= 256 {
            break;
        }
        // Keep VID/DID, class, Header Type (multifunction bit).
        if o < 4 || (8..12).contains(&o) || o == 0x0E {
            continue;
        }
        // PIIX3 ISA BAR RAZ: QEMU does not register BARs on 8086:7000.
        // Iron df0c118: Linux sized 0xFFFFFFFF into 00:01.0 and advertised
        // 4GiB 64-bit prefetchable windows (0xc0580000c050) it could not
        // assign. Not ISO-INSTALL-OK.
        if isa_cfg_offset_is_raz_bar(o) {
            continue;
        }
        cfg[o] = (val >> (8 * i)) as u8;
    }
}

fn pm_dword(p: &Platform, off: u8) -> u32 {
    match off {
        0x00 => u32::from(PM_BRIDGE_VENDOR) | (u32::from(PM_BRIDGE_DEVICE) << 16),
        0x04 => u32::from(p.pm_cmd) | 0x0280_0000, // cap list unused; medium DEVSEL
        0x08 => 0x0680_0000,                       // bridge / other
        0x0C => 0x0000_0000,
        0x40 => p.pmba,
        0x80 => u32::from(p.pm_iose),
        _ => 0,
    }
}

fn shift_dword(dword: u32, off: u8, size: u8) -> u32 {
    let shift = (off & 3) * 8;
    let shifted = dword >> shift;
    match size {
        1 => shifted & 0xff,
        2 => shifted & 0xffff,
        _ => shifted,
    }
}

/// `Some` when this BDF is the host, ISA, or PIIX4 PM bridge.
pub fn pci_read_data(port: u16, size: u8) -> Option<u32> {
    with_plat(|p| {
        let addr = p.pci_addr;
        let off = pci_cfg_offset(addr, port);
        let aligned = off & 0xFC;
        if pci_addr_selects_host(addr) {
            if aligned == 0 {
                HOST_ENUM.store(true, Ordering::Release);
            }
            Some(shift_dword(host_dword(aligned), off, size))
        } else if pci_addr_selects_isa(addr) {
            Some(shift_dword(isa_dword(p, aligned), off, size))
        } else if pci_addr_selects_pm(addr) {
            Some(shift_dword(pm_dword(p, aligned), off, size))
        } else {
            None
        }
    })
}

pub fn pci_write_data(port: u16, size: u8, val: u32) {
    with_plat(|p| {
        if pci_addr_selects_isa(p.pci_addr) {
            let off = pci_cfg_offset(p.pci_addr, port);
            isa_write_cfg(&mut p.isa_cfg, off, size, val);
            return;
        }
        if !pci_addr_selects_pm(p.pci_addr) {
            return;
        }
        let off = pci_cfg_offset(p.pci_addr, port);
        if off == 0x04 {
            p.pm_cmd = val as u16;
        } else if (0x40..0x44).contains(&off) {
            let shift = (off & 3) * 8;
            let mut v = p.pmba;
            let mask = match size {
                1 => 0xffu32,
                2 => 0xffff,
                _ => 0xffff_ffff,
            };
            v = (v & !(mask << shift)) | ((val & mask) << shift);
            p.pmba = v | 1;
        } else if off == 0x80 {
            p.pm_iose = val as u8;
        }
    });
}

fn io_mask(size: u8) -> u64 {
    match size {
        1 => 0xff,
        2 => 0xffff,
        _ => 0xffff_ffff,
    }
}

fn cmos_io(port: u16, is_in: bool, size: u8, rax: u64) -> u64 {
    let mask = io_mask(size);
    if port == CMOS_INDEX_PORT {
        return with_plat(|p| {
            if is_in {
                (rax & !mask) | (u64::from(p.cmos_idx) & mask)
            } else {
                p.cmos_idx = (rax as u8) & 0x7F;
                LAST_CMOS.store(p.cmos_idx, Ordering::Release);
                rax
            }
        });
    }
    if is_in {
        let (v, lower) = with_plat(|p| {
            let idx = p.cmos_idx;
            LAST_CMOS.store(idx, Ordering::Release);
            note_cmos_mem(idx);
            if idx == 0x0C && linux_clock_live() {
                let _ = cmos_update_flags(p, crate::arch::cpu::rdtsc());
                let v = p.cmos_reg_c;
                p.cmos_reg_c = 0;
                (v, crate::devices::guest_hyperv::enabled())
            } else {
                (cmos_data_byte(p, idx), false)
            }
        });
        if lower {
            crate::devices::guest_irq::lower_gsi(RTC_GSI);
        }
        return (rax & !mask) | (u64::from(v) & mask);
    }
    let lower = with_plat(|p| {
        let idx = p.cmos_idx;
        LAST_CMOS.store(idx, Ordering::Release);
        let val = rax as u8;
        if idx == 0x0B && linux_clock_live() {
            p.cmos[0x0B] = val;
            if crate::devices::guest_hyperv::enabled() {
                if (val & 0x40) != 0 && p.cmos_last_pie_tsc == 0 {
                    p.cmos_last_pie_tsc = crate::arch::cpu::rdtsc();
                }
                if (p.cmos_reg_c & val & 0x70) == 0 && (p.cmos_reg_c & 0x80) != 0 {
                    p.cmos_reg_c &= !0x80;
                    return true;
                }
            }
            false
        } else {
            p.cmos[idx as usize] = val;
            false
        }
    });
    if lower {
        crate::devices::guest_irq::lower_gsi(RTC_GSI);
    }
    rax
}

/// Platform PIO. Returns the value to merge into RAX.
pub fn io(port: u16, is_in: bool, size: u8, rax: u64) -> u64 {
    let mask = io_mask(size);
    if is_pic_port(port) && crate::devices::ide_cdrom::product_iso_window_armed() {
        return crate::devices::guest_irq::pic_io(port, is_in, size, rax);
    }
    if is_cmos_port(port) {
        return cmos_io(port, is_in, size, rax);
    }
    with_plat(|p| {
        if is_fwcfg_port(port) {
            if port == FW_CFG_SELECTOR_PORT {
                if is_in {
                    return (rax & !mask) | (u64::from(p.fw_sel) & mask);
                }
                select_fwcfg(p, rax as u16);
                return rax;
            }
            if port == FW_CFG_DATA_PORT {
                if is_in {
                    let mut v = 0u64;
                    for i in 0..size {
                        let b = if (p.fw_off as usize) < (p.fw_len as usize) {
                            let b = match p.fw_sel {
                                FW_CFG_FILE_DIR => file_dir_byte(p.fw_off),
                                FW_CFG_BOOTORDER_SEL => {
                                    bootorder_bytes().get(p.fw_off as usize).copied().unwrap_or(0)
                                }
                                FW_CFG_E820_SEL => e820_byte(p.fw_off),
                                crate::devices::guest_acpi::FW_CFG_ACPI_LOADER_SEL => {
                                    crate::devices::guest_acpi::acpi_loader_byte(p.fw_off)
                                }
                                crate::devices::guest_acpi::FW_CFG_ACPI_TABLES_SEL => {
                                    crate::devices::guest_acpi::acpi_tables_byte(p.fw_off)
                                }
                                crate::devices::guest_acpi::FW_CFG_ACPI_RSDP_SEL => {
                                    crate::devices::guest_acpi::acpi_rsdp_byte(p.fw_off)
                                }
                                _ => {
                                    let i = p.fw_off as usize;
                                    if i < p.fw_buf.len() {
                                        p.fw_buf[i]
                                    } else {
                                        0
                                    }
                                }
                            };
                            p.fw_off = p.fw_off.saturating_add(1);
                            b
                        } else {
                            0
                        };
                        v |= u64::from(b) << (8 * i);
                    }
                    return (rax & !mask) | (v & mask);
                }
                return rax;
            }
            // DMA ports: traditional-only (ID bit1 clear). RAZ/WI.
            if is_in {
                return rax & !mask;
            }
            return rax;
        }
        // IN first so dword IoRead32(0xAF00) and IoRead32(0xB000) are the PM
        // timer (Delay, PCD offset 0). Word/byte IN and all OUT still reach
        // PM1 below (constructor programs STS/CNT). 0xB000 dword timer.
        if is_in && acpi_pm_timer_matches(port, size, p.pmba) {
            let v = tick_pm_timer(p);
            let shift = acpi_pm_timer_shift(port, p.pmba);
            return (rax & !mask) | (u64::from(v >> shift) & mask);
        }
        if let Some(off) = pm1_block_off(port, p.pmba) {
            if is_in {
                let v = pm1_read(p, off, size);
                return (rax & !mask) | (v & mask);
            }
            pm1_write(p, off, size, rax);
            return rax;
        }
        if is_piix_pm_io_port(port, p.pmba) {
            if is_in {
                return rax & !mask;
            }
            return rax;
        }
        if is_pic_port(port) {
            if is_in {
                let v = match port {
                    0x21 => p.pic_imr[0],
                    0xA1 => p.pic_imr[1],
                    _ => 0,
                };
                return (rax & !mask) | (u64::from(v) & mask);
            }
            if port == 0x21 {
                p.pic_imr[0] = rax as u8;
            } else if port == 0xA1 {
                p.pic_imr[1] = rax as u8;
            }
            return rax;
        }
        if is_kbc_port(port) {
            if is_in {
                let v = if port == 0x64 {
                    u64::from(kbc_status(p))
                } else {
                    u64::from(kbc_pop(p))
                };
                return (rax & !mask) | (v & mask);
            }
            let b = rax as u8;
            if port == 0x64 {
                kbc_write_cmd(p, b);
            } else {
                kbc_write_data(p, b);
            }
            return rax;
        }
        if is_in {
            let val = match port {
                0x61 => {
                    // Bit 4 = DRAM refresh (Linux io_delay). Bit 5 = TMR2_OUT
                    // (OVMF MicroSecondDelay `in al,0x61; test al,0x20; jz`).
                    // Iron COM2 after BdsDxe Start CD: rip=0x7e149fb9 spin.
                    if linux_clock_live() {
                        p.port61 ^= 0x10;
                        let mut v = p.port61 & !0x20;
                        if pit2_out_high(p) {
                            v |= 0x20;
                        }
                        p.port61 = (p.port61 & !0x20) | (v & 0x20);
                        u64::from(v)
                    } else {
                        p.port61 ^= 0x30;
                        u64::from(p.port61)
                    }
                }
                0x80 => 0,
                0x92 => u64::from(p.port92),
                0x40 => u64::from(pit_read_data(p)),
                0x42 if linux_clock_live() => u64::from(pit2_read_data(p)),
                0x41..=0x43 => 0,
                _ => mask,
            };
            (rax & !mask) | (val & mask)
        } else {
            if port == 0x61 {
                let prev_gate = p.port61 & 0x01;
                p.port61 = (rax as u8 & !0x30) | (p.port61 & 0x30);
                if linux_clock_live() {
                    let gate = p.port61 & 0x01;
                    if gate != 0 && prev_gate == 0 {
                        p.pit2_gate_tsc = crate::arch::cpu::rdtsc();
                        p.pit2_armed = true;
                    } else if gate == 0 {
                        p.pit2_armed = false;
                    }
                }
            } else if port == 0x92 {
                p.port92 = (rax as u8) | 0x02;
            } else if port == 0x40 {
                pit_write_data(p, rax as u8);
            } else if port == 0x42 && linux_clock_live() {
                pit2_write_data(p, rax as u8);
            } else if port == 0x43 {
                pit_write_cmd(p, rax as u8);
            }
            rax
        }
    })
}

/// F7: architected guest-reset request (Linux `reboot=` path).
///
/// `0xCF9` OUT with bit 2 set (`0x04`/`0x06`/`0x0E`) or KBC `0x64` OUT `0xFE`.
/// Not `ISO-INSTALL-OK`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetSrc {
    Cf9,
    Kbc,
    Tf,
    /// Guest finished `_S5` after a reboot ask. The relaunch is ours.
    Acpi,
}

impl ResetSrc {
    pub const fn as_str(self) -> &'static str {
        match self {
            ResetSrc::Cf9 => "cf9",
            ResetSrc::Kbc => "kbc",
            ResetSrc::Tf => "tf",
            ResetSrc::Acpi => "acpi",
        }
    }
}

/// Map one PS/2 Set-1 make code to a UEFI `(ScanCode, UnicodeChar)`.
/// Break codes and unmapped modifiers return `None`.
pub fn ps2_set1_to_uefi_key(scancode: u8, extended: bool) -> Option<(u16, u16)> {
    if scancode >= 0x80 {
        return None;
    }
    if extended {
        if scancode == 0x1C {
            return Some((0, 0x000D));
        }
        let scan = match scancode {
            0x48 => 0x0001,
            0x50 => 0x0002,
            0x4D => 0x0003,
            0x4B => 0x0004,
            0x47 => 0x0005,
            0x4F => 0x0006,
            0x52 => 0x0007,
            0x53 => 0x0008,
            0x49 => 0x0009,
            0x51 => 0x000A,
            _ => return None,
        };
        return Some((scan, 0));
    }
    let uni = match scancode {
        0x01 => return Some((0x0017, 0)),
        0x0E => 0x0008,
        0x0F => 0x0009,
        0x1C => 0x000D,
        0x39 => 0x0020,
        0x02..=0x0A => u16::from(b'1' + (scancode - 0x02)),
        0x0B => u16::from(b'0'),
        0x0C => u16::from(b'-'),
        0x0D => u16::from(b'='),
        0x1A => u16::from(b'['),
        0x1B => u16::from(b']'),
        0x27 => u16::from(b';'),
        0x28 => u16::from(b'\''),
        0x29 => u16::from(b'`'),
        0x2B => u16::from(b'\\'),
        0x33 => u16::from(b','),
        0x34 => u16::from(b'.'),
        0x35 => u16::from(b'/'),
        0x10..=0x19 => u16::from(b"qwertyuiop"[(scancode - 0x10) as usize]),
        0x1E..=0x26 => u16::from(b"asdfghjkl"[(scancode - 0x1E) as usize]),
        0x2C..=0x32 => u16::from(b"zxcvbnm"[(scancode - 0x2C) as usize]),
        0x3B..=0x44 => return Some((u16::from(0x000B + (scancode - 0x3B)), 0)),
        0x57 => return Some((0x0015, 0)),
        0x58 => return Some((0x0016, 0)),
        _ => return None,
    };
    Some((0, uni))
}

/// Discard break codes and unmapped makes until a UEFI key, an AUX byte,
/// or a lone trailing `0xE0`. The matched key stays queued. Returns
/// `(scan, unicode, extended)`.
fn kbc_drain_to_uefi_key(p: &mut Platform) -> Option<(u16, u16, bool)> {
    while p.kbc_n > 0 && !p.kbc_q_aux[0] {
        if p.kbc_q[0] == 0xE0 {
            if p.kbc_n < 2 || p.kbc_q_aux[1] {
                return None;
            }
            let code = p.kbc_q[1];
            if code < 0x80 {
                if let Some((scan, ch)) = ps2_set1_to_uefi_key(code, true) {
                    return Some((scan, ch, true));
                }
            }
            let _ = kbc_pop(p);
            let _ = kbc_pop(p);
            continue;
        }
        let b = p.kbc_q[0];
        if b < 0x80 {
            if let Some((scan, ch)) = ps2_set1_to_uefi_key(b, false) {
                return Some((scan, ch, false));
            }
        }
        let _ = kbc_pop(p);
    }
    None
}

/// True when a non-AUX make code that maps to a UEFI key is queued.
/// Break codes and unmapped modifiers are discarded. Stops at an AUX byte
/// or a lone trailing `0xE0`.
pub fn has_kbc_uefi_key() -> bool {
    with_plat(|p| kbc_drain_to_uefi_key(p).is_some())
}

/// Pop the first mapped UEFI key. Break codes and unmapped makes are
/// discarded. A lone trailing `0xE0` stays queued. An AUX byte stops the scan.
pub fn pop_kbc_uefi_key() -> Option<(u16, u16)> {
    with_plat(|p| {
        let (scan, ch, ext) = kbc_drain_to_uefi_key(p)?;
        let _ = kbc_pop(p);
        if ext {
            let _ = kbc_pop(p);
        }
        Some((scan, ch))
    })
}

/// Queue PS/2 Set-1 scancodes for `slot` and raise IRQ 1 when the controller
/// has keyboard interrupts enabled. Returns how many bytes fit.
pub fn push_kbd_scancodes(slot: usize, bytes: &[u8]) -> usize {
    if slot >= crate::guest::slot::MAX_GUESTS || bytes.is_empty() {
        return 0;
    }
    crate::guest::slot::with_slot(slot, || {
        with_plat(|p| {
            let mut n = 0usize;
            for &b in bytes {
                if p.kbc_n as usize >= KBC_QCAP {
                    break;
                }
                kbc_push(p, b);
                n += 1;
            }
            n
        })
    })
}

fn hpet_tsc_hz() -> u64 {
    let hz = crate::boot::raynu_f_flag::tsc_hz();
    if hz == 0 {
        crate::devices::lapic_virt::TSC_HZ_FALLBACK
    } else {
        hz
    }
}

fn hpet_now() -> u64 {
    crate::arch::cpu::rdtsc()
}

fn hpet_arm_base_if_needed(now: u64) {
    if HPET_BASE_TSC.load(Ordering::Acquire) == 0 {
        HPET_BASE_TSC.store(now, Ordering::Release);
    }
}

fn hpet_live_raw(now: u64) -> u64 {
    hpet_arm_base_if_needed(now);
    let base = HPET_BASE_TSC.load(Ordering::Acquire);
    // Signed half-space distance. A live revert after a host reboot can
    // shift `base` below zero, and that still counts forward. `now == base`
    // (the arm sample) and a small negative skew read 0.
    if (now.wrapping_sub(base) as i64) <= 0 {
        return 0;
    }
    hpet_from_tsc(now, base, hpet_tsc_hz())
}

fn hpet_main_locked(p: &mut Platform, now: u64) -> u64 {
    if p.hpet_cfg & 1 == 0 {
        return p.hpet_stopped_val;
    }
    let live = hpet_live_raw(now).wrapping_add(p.hpet_offset);
    let v = live.max(p.hpet_last_main);
    p.hpet_last_main = v;
    v
}

fn hpet_gcap() -> u64 {
    u64::from(HPET_LIVE_CAP_REV) | (u64::from(HPET_CLK_PERIOD_FS) << 32)
}

/// Windows HPET routes timers onto unused IOAPIC GSIs 20..=23.
const HPET_WIN_ROUTE_CAP: u64 = 0x00F0_0000;
/// Writable Tn_CONF bits: INT_TYPE, INT_ENB, TYPE, VAL_SET, INT_ROUTE.
const HPET_TN_WRITABLE: u64 = (1 << 1) | (1 << 2) | (1 << 3) | (1 << 6) | (0x1F << 9);

fn hpet_win_irqs() -> bool {
    crate::devices::guest_hyperv::enabled()
}

fn hpet_timer_route(p: &Platform, n: usize) -> u8 {
    ((p.hpet_timer_conf[n] >> 9) & 0x1F) as u8
}

fn hpet_timer_conf_read(p: &Platform, n: usize) -> u64 {
    if !hpet_win_irqs() {
        // Tn_INT_ROUTE_CAP stays 0. TN_SIZE_CAP (bit 5) advertises a 64-bit comparator.
        return (p.hpet_timer_conf[n] & 0x0000_0000_FFFF_FFFF) | (1 << 5);
    }
    let mut v = (p.hpet_timer_conf[n] & HPET_TN_WRITABLE) | (1 << 5);
    if n == 0 {
        v |= 1 << 4; // TN_PER_INT_CAP
    }
    v | (HPET_WIN_ROUTE_CAP << 32)
}

fn hpet_read64(p: &mut Platform, off: u16, now: u64) -> u64 {
    match off {
        0x00 => hpet_gcap(),
        0x10 => p.hpet_cfg & 1,
        0x20 => {
            if hpet_win_irqs() {
                p.hpet_int_sts
            } else {
                0
            }
        }
        0xF0 => hpet_main_locked(p, now),
        0x100 | 0x120 | 0x140 => {
            let n = ((off - 0x100) / 0x20) as usize;
            hpet_timer_conf_read(p, n)
        }
        0x108 | 0x128 | 0x148 => {
            let n = ((off - 0x108) / 0x20) as usize;
            p.hpet_timer_comp[n]
        }
        _ => 0,
    }
}

/// Write one HPET qword. Returns GSIs whose level IRQ must drop after
/// [`PLAT_LOCK`] is released (`0xFF` = none).
fn hpet_write64(p: &mut Platform, off: u16, val: u64, now: u64) -> [u8; 3] {
    let mut lower = [0xFFu8; 3];
    match off {
        0x10 => {
            let next = val & 1;
            let prev = p.hpet_cfg & 1;
            if prev == 0 && next == 1 {
                let live = hpet_live_raw(now);
                p.hpet_offset = p.hpet_stopped_val.wrapping_sub(live);
                p.hpet_last_main = p.hpet_stopped_val;
            } else if prev == 1 && next == 0 {
                p.hpet_stopped_val = hpet_main_locked(p, now);
            }
            p.hpet_cfg = next;
        }
        0x20 => {
            if hpet_win_irqs() {
                let before = p.hpet_int_sts;
                p.hpet_int_sts &= !val;
                let mut i = 0usize;
                for n in 0..3 {
                    if (before & val & (1u64 << n)) == 0 {
                        continue;
                    }
                    let route = hpet_timer_route(p, n);
                    if !(20..=23).contains(&route) {
                        continue;
                    }
                    let mut still = false;
                    for m in 0..3 {
                        if (p.hpet_int_sts & (1u64 << m)) != 0 && hpet_timer_route(p, m) == route {
                            still = true;
                        }
                    }
                    if !still && i < 3 {
                        lower[i] = route;
                        i += 1;
                    }
                }
            }
        }
        0xF0 => {
            if p.hpet_cfg & 1 == 0 {
                p.hpet_stopped_val = val;
                p.hpet_last_main = val;
            } else {
                let live = hpet_live_raw(now);
                p.hpet_offset = val.wrapping_sub(live);
                p.hpet_last_main = val;
            }
        }
        0x100 | 0x120 | 0x140 => {
            let n = ((off - 0x100) / 0x20) as usize;
            if hpet_win_irqs() {
                // TYPE_CNF + VAL_SET_CNF on timer 0 lets the next comparator
                // write load the periodic interval (Intel HPET §2.3.9.2.2).
                let mut wr = val & HPET_TN_WRITABLE;
                if n != 0 {
                    wr &= !((1 << 3) | (1 << 6));
                }
                p.hpet_timer_conf[n] = wr;
            } else {
                p.hpet_timer_conf[n] = val & 0x0000_0000_FFFF_FFFF;
            }
        }
        0x108 | 0x128 | 0x148 => {
            let n = ((off - 0x108) / 0x20) as usize;
            if hpet_win_irqs() && n == 0 && (p.hpet_timer_conf[0] & (1 << 3)) != 0 {
                // Intel HPET §2.3.9.2.2: VAL_SET write sets comparator and
                // period; the next write updates period only.
                if (p.hpet_timer_conf[0] & (1 << 6)) != 0 {
                    p.hpet_timer_comp[0] = val;
                    p.hpet_timer_period[0] = val;
                    p.hpet_timer_conf[0] &= !(1 << 6);
                } else {
                    p.hpet_timer_period[0] = val;
                }
            } else {
                p.hpet_timer_comp[n] = val;
            }
            if hpet_win_irqs() {
                p.hpet_timer_armed[n] = true;
            }
        }
        _ => {}
    }
    lower
}

fn hpet_lower_gsis(gsis: [u8; 3]) {
    for gsi in gsis {
        if gsi != 0xFF {
            crate::devices::guest_irq::lower_gsi(gsi);
        }
    }
}

/// Fire elapsed Windows HPET comparators. No-op for Linux.
/// Collects GSI raises under [`PLAT_LOCK`], then raises after the lock drops.
pub fn poll_hpet_timers() {
    if !hpet_win_irqs() {
        return;
    }
    let mut raise = [0xFFu8; 3];
    let mut nraise = 0usize;
    with_plat(|p| {
        if p.hpet_cfg & 1 == 0 {
            return;
        }
        let now = hpet_now();
        let main = hpet_main_locked(p, now);
        for n in 0..3 {
            if !p.hpet_timer_armed[n] {
                continue;
            }
            let conf = p.hpet_timer_conf[n];
            if (conf & (1 << 2)) == 0 {
                continue;
            }
            let route = hpet_timer_route(p, n);
            if !(20..=23).contains(&route) {
                continue;
            }
            if main.wrapping_sub(p.hpet_timer_comp[n]) >= (1u64 << 63) {
                continue;
            }
            if nraise < 3 {
                raise[nraise] = route;
                nraise += 1;
            }
            if (conf & (1 << 1)) != 0 {
                p.hpet_int_sts |= 1u64 << n;
            }
            if n == 0 && (conf & (1 << 3)) != 0 && p.hpet_timer_period[0] != 0 {
                let period = p.hpet_timer_period[0];
                let comp = p.hpet_timer_comp[0];
                let late = main.wrapping_sub(comp);
                let k = late / period + 1;
                p.hpet_timer_comp[0] = comp.wrapping_add(k.wrapping_mul(period));
            } else {
                p.hpet_timer_armed[n] = false;
            }
        }
    });
    for i in 0..nraise {
        crate::devices::guest_irq::raise_ioapic_gsi(raise[i]);
    }
}

/// Live HPET MMIO read. `off` is relative to [`HPET_GPA`]. Size is 4 or 8.
pub fn hpet_mmio_read(off: u16, size: u8) -> u64 {
    hpet_mmio_read_at(off, size, hpet_now())
}

pub fn hpet_mmio_read_at(off: u16, size: u8, now: u64) -> u64 {
    with_plat(|p| {
        let aligned = off & !7;
        let v = hpet_read64(p, aligned, now);
        if size >= 8 {
            v
        } else if off & 4 != 0 {
            v >> 32
        } else {
            v & 0xFFFF_FFFF
        }
    })
}

/// Live HPET MMIO write. `off` is relative to [`HPET_GPA`]. Size is 4 or 8.
pub fn hpet_mmio_write(off: u16, size: u8, val: u64) {
    hpet_mmio_write_at(off, size, val, hpet_now());
}

pub fn hpet_mmio_write_at(off: u16, size: u8, val: u64, now: u64) {
    let lower = with_plat(|p| {
        let aligned = off & !7;
        if size >= 8 {
            return hpet_write64(p, aligned, val, now);
        }
        // GEN_INT_STS is W1C. A 32-bit write must not RMW-merge the other
        // half, or a write to 0x24 would clear live low status bits.
        if aligned == 0x20 {
            let w1c = if off & 4 != 0 {
                (val & 0xFFFF_FFFF) << 32
            } else {
                val & 0xFFFF_FFFF
            };
            return hpet_write64(p, aligned, w1c, now);
        }
        let cur = hpet_read64(p, aligned, now);
        let next = if off & 4 != 0 {
            (cur & 0xFFFF_FFFF) | ((val & 0xFFFF_FFFF) << 32)
        } else {
            (cur & !0xFFFF_FFFF) | (val & 0xFFFF_FFFF)
        };
        hpet_write64(p, aligned, next, now)
    });
    hpet_lower_gsis(lower);
}

struct PciLatch {
    plat: u32,
    ide: u32,
    blk: u32,
    net: u32,
    nvme: u32,
    e1000e: u32,
}

fn pci_latch_save() -> PciLatch {
    PciLatch {
        plat: pci_read_addr(),
        ide: crate::devices::ide_cdrom::pci_read_addr(),
        blk: crate::devices::guest_virtio_blk::pci_read_addr(),
        net: crate::devices::guest_virtio_net::pci_read_addr(),
        nvme: crate::devices::guest_nvme::pci_read_addr(),
        e1000e: crate::devices::guest_e1000e::pci_read_addr(),
    }
}

fn pci_latch_restore(s: PciLatch) {
    pci_write_addr(s.plat);
    crate::devices::ide_cdrom::pci_write_addr(s.ide);
    crate::devices::guest_virtio_blk::pci_write_addr(s.blk);
    crate::devices::guest_virtio_net::pci_write_addr(s.net);
    crate::devices::guest_nvme::pci_write_addr(s.nvme);
    crate::devices::guest_e1000e::pci_write_addr(s.e1000e);
}

fn pci_cfg_addr(bus: u8, dev: u8, func: u8, reg: u16) -> u32 {
    0x8000_0000
        | (u32::from(bus) << 16)
        | (u32::from(dev) << 11)
        | (u32::from(func) << 8)
        | u32::from(reg & 0xFC)
}

fn pci_cfg_read_latched(port: u16, size: u8) -> u32 {
    if let Some(p) = pci_read_data(port, size) {
        return p;
    }
    if crate::devices::guest_virtio_net::pci_selects(crate::devices::ide_cdrom::pci_read_addr()) {
        return crate::devices::guest_virtio_net::pci_read_data(port, size);
    }
    if crate::devices::guest_virtio_blk::pci_addr_selects_owned(
        crate::devices::guest_virtio_blk::pci_read_addr(),
    ) {
        return crate::devices::guest_virtio_blk::pci_read_data(port, size);
    }
    if crate::devices::guest_nvme::pci_selects(crate::devices::guest_nvme::pci_read_addr()) {
        return crate::devices::guest_nvme::pci_read_data(port, size);
    }
    if crate::devices::guest_e1000e::pci_selects(crate::devices::guest_e1000e::pci_read_addr()) {
        return crate::devices::guest_e1000e::pci_read_data(port, size);
    }
    crate::devices::ide_cdrom::pci_read_data(port, size)
}

fn pci_cfg_write_latched(port: u16, size: u8, val: u32) {
    pci_write_data(port, size, val);
    crate::devices::ide_cdrom::pci_write_data(port, size, val);
    crate::devices::guest_virtio_blk::pci_write_data(port, size, val);
    crate::devices::guest_virtio_net::pci_write_data(port, size, val);
    crate::devices::guest_nvme::pci_write_data(port, size, val);
    crate::devices::guest_e1000e::pci_write_data(port, size, val);
}

fn pci_select_bdf(bus: u8, dev: u8, func: u8, reg: u16) {
    let addr = pci_cfg_addr(bus, dev, func, reg);
    pci_write_addr(addr);
    crate::devices::ide_cdrom::pci_write_addr(addr);
    crate::devices::guest_virtio_blk::pci_write_addr(addr);
    crate::devices::guest_virtio_net::pci_write_addr(addr);
    crate::devices::guest_nvme::pci_write_addr(addr);
    crate::devices::guest_e1000e::pci_write_addr(addr);
}

fn ecam_all_ones(size: u8) -> u32 {
    match size {
        1 => 0xFF,
        2 => 0xFFFF,
        _ => 0xFFFF_FFFF,
    }
}

fn ecam_mask(size: u8, v: u32) -> u32 {
    match size {
        1 => v & 0xFF,
        2 => v & 0xFFFF,
        _ => v,
    }
}

fn ecam_device_present(dev: u8, func: u8) -> bool {
    pci_select_bdf(0, dev, func, 0);
    ecam_mask(2, pci_cfg_read_latched(0xCFC, 2)) != 0xFFFF
}

/// Decode an ECAM GPA into `(bus, dev, func, reg)`.
pub fn ecam_decode(gpa: u64) -> (u8, u8, u8, u16) {
    let off = gpa.wrapping_sub(ECAM_BASE_GPA);
    let bus = ((off >> 20) & 0xFF) as u8;
    let dev = ((off >> 15) & 0x1F) as u8;
    let func = ((off >> 12) & 0x7) as u8;
    let reg = (off & 0xFFF) as u16;
    (bus, dev, func, reg)
}

/// ECAM config read. Size is 1, 2, or 4. Does not clobber the `0xCF8` latch.
pub fn ecam_read(gpa: u64, size: u8) -> u32 {
    if !matches!(size, 1 | 2 | 4) {
        return ecam_all_ones(size);
    }
    let (bus, dev, func, reg) = ecam_decode(gpa);
    let saved = pci_latch_save();
    let v = if bus != 0 {
        ecam_all_ones(size)
    } else if reg >= 256 {
        if ecam_device_present(dev, func) {
            0
        } else {
            ecam_all_ones(size)
        }
    } else {
        pci_select_bdf(0, dev, func, reg);
        let port = 0xCFC + (reg & 3);
        ecam_mask(size, pci_cfg_read_latched(port, size))
    };
    pci_latch_restore(saved);
    v
}

/// ECAM config write. Size is 1, 2, or 4. BAR writes return true so the
/// caller can trap programmed virtio pages.
pub fn ecam_write(gpa: u64, size: u8, val: u32) -> bool {
    if !matches!(size, 1 | 2 | 4) {
        return false;
    }
    let (bus, dev, func, reg) = ecam_decode(gpa);
    if bus != 0 || reg >= 256 {
        return false;
    }
    let saved = pci_latch_save();
    pci_select_bdf(0, dev, func, reg);
    let port = 0xCFC + (reg & 3);
    pci_cfg_write_latched(port, size, val);
    pci_latch_restore(saved);
    (0x10..=0x24).contains(&(reg & 0xFC))
}

/// Queue one mouse packet for `slot`. Same lock order as keyboard injection.
pub fn push_mouse_packet(slot: usize, dx: i8, dy: i8, buttons: u8) -> bool {
    if slot >= crate::guest::slot::MAX_GUESTS {
        return false;
    }
    crate::guest::slot::with_slot(slot, || inject_ps2_mouse_packet(dx, dy, buttons))
}

/// True once after the first mouse `0xF4` enable. The caller prints the note.
pub fn take_mouse_reporting_enable() -> bool {
    with_plat(|p| {
        let hit = p.mouse_f4_log;
        p.mouse_f4_log = false;
        hit
    })
}

/// Queue a 3-byte PS/2 mouse packet when reporting is enabled.
pub fn inject_ps2_mouse_packet(dx: i8, dy: i8, buttons: u8) -> bool {
    with_plat(|p| {
        if !p.mouse_reporting || (p.kbc_ccb & KBC_CCB_AUX_DISABLE) != 0 {
            return false;
        }
        if (p.kbc_n as usize) + 3 > KBC_QCAP {
            return false;
        }
        let mut b0 = 0x08 | (buttons & 7);
        if dx < 0 {
            b0 |= 0x10;
        }
        if dy < 0 {
            b0 |= 0x20;
        }
        kbc_push_tagged(p, b0, true);
        kbc_push_tagged(p, dx as u8, true);
        kbc_push_tagged(p, dy as u8, true);
        true
    })
}

/// Classify a guest I/O as a reset request. Pure; host-tested.
pub fn reset_request_from_io(port: u16, is_in: bool, size: u64, value: u64) -> Option<ResetSrc> {
    if is_in || size == 0 {
        return None;
    }
    let lo = value as u8;
    if port == 0xCF9 && (lo & 0x04) != 0 {
        return Some(ResetSrc::Cf9);
    }
    if port == 0x64 && lo == 0xFE {
        return Some(ResetSrc::Kbc);
    }
    None
}

crate::devices::snap_codec::snap_hooks!(b"PLAT");

/// B16: CMOS, PIT, 8042, ACPI PM, PIIX, HPET, and the ADR-025 clock bases.
fn snap_walk(io: &mut crate::devices::snap_codec::SnapIo<'_>) {
    use crate::devices::snap_codec::{snap_a, snap_f};
    with_plat(|p| {
        io.fv(&mut p.cmos_idx, |i| i < 0x80);
        io.fv(&mut p.kbc_n, |n| n as usize <= KBC_QCAP);
        snap_f!(io, p.pci_addr, p.fw_sel, p.fw_off, p.fw_len, p.pit, p.pit_reload, p.pit_hi,
            p.pit_rd_hi, p.pit_access, p.pit_latch, p.pit_latch_n, p.port61, p.pit2_reload,
            p.pit2_access, p.pit2_hi, p.pit2_rd_hi, p.pit2_latch, p.pit2_latch_n, p.pit2_gate_tsc,
            p.pit2_armed, p.cmos_last_sec, p.cmos_last_pie_tsc, p.cmos_reg_c, p.port92, p.pm_timer,
            p.pmba, p.pm_cmd, p.pm_iose, p.pm1_sts, p.pm1_en, p.pm1_cnt, p.kbc_q_aux, p.kbc_expect,
            p.kbc_sys, p.kbc_ccb, p.mouse_expect_arg, p.mouse_reporting, p.mouse_f4_log, p.hpet_cfg,
            p.hpet_offset, p.hpet_stopped_val, p.hpet_last_main, p.hpet_timer_conf,
            p.hpet_timer_comp, p.hpet_int_sts, p.hpet_timer_period, p.hpet_timer_armed);
        io.bytes(&mut p.cmos);
        io.bytes(&mut p.fw_buf);
        io.bytes(&mut p.pic_imr);
        io.bytes(&mut p.isa_cfg);
        io.bytes(&mut p.kbc_q);
    });
    snap_a!(
        io,
        CMOS_MEM,
        FWCFG_RAM,
        FWCFG_BOOT,
        FWCFG_E820,
        FWCFG_DIR,
        FWCFG_WAIT,
        FWCFG_ACPI,
        PM1_SCI,
        HOST_ENUM,
        ACPI_PM,
        LAST_CMOS,
        PM_BASE_TSC,
        HPET_BASE_TSC,
        LINUX_CLOCK_LIVE,
        PIT_START_TSC,
        PIT_NEXT_IRQ_TSC,
        &PIT2.on,
        &PIT2.start,
    );
    crate::mgmt::guest_power::snap_walk(io);
}

#[cfg(test)]
mod snap_test {
    use super::*;

    #[test]
    fn platform_snapshot_round_trips() {
        crate::guest::slot::with_slot(2, || {
            reset();
            arm_linux_clock(5_000_000);
            with_plat(|p| {
                p.cmos[0x40] = 0xAB;
                p.isa_cfg[0x60] = 11;
                p.hpet_timer_comp[1] = 77;
                p.hpet_timer_armed[1] = true;
                p.kbc_n = 2;
                p.kbc_q[0] = 0x1C;
            });
            crate::devices::snap_codec::testkit::round_trip(
                snapshot_save,
                snapshot_check,
                snapshot_restore,
                reset,
            );
            assert_eq!(hpet_base_tsc(), 5_000_000);
            reset();
        });
    }

    #[test]
    fn hpet_live_raw_compares_across_tsc_wrap() {
        use crate::boot::raynu_f_flag::{force_tsc_hz_for_test, tsc_hz};
        let old_hz = tsc_hz();
        force_tsc_hz_for_test(2_000_000_000);
        crate::guest::slot::with_slot(2, || {
            reset();
            assert_eq!(hpet_live_raw(0), 0);
            HPET_BASE_TSC.store(0, Ordering::Release);
            assert_eq!(hpet_live_raw(2_000), 0, "the arm sample");
            let base = u64::MAX - 999;
            HPET_BASE_TSC.store(base, Ordering::Release);
            assert_eq!(hpet_live_raw(base), 0);
            assert_eq!(hpet_live_raw(base - 500), 0, "small negative skew");
            assert_eq!(hpet_live_raw(1_000), 100, "2,000 ticks across the wrap");
            HPET_BASE_TSC.store(10_000, Ordering::Release);
            assert_eq!(hpet_live_raw(9_000), 0);
            assert_eq!(hpet_live_raw(12_000), 100);
            reset();
        });
        force_tsc_hz_for_test(old_hz);
    }
}

#[cfg(test)]
#[path = "guest_platform_test.rs"]
mod guest_platform_test;
