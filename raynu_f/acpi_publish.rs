//! B4 ACPI tables for the power button.
//!
//! Pillar: [Z]
//! Proven Core: **outside** (ADR-016 / ADR-021)
//! VERIFICATION: L1 (host tests)
//!
//! The installed Ubuntu guest looks for an RSDP in the EFI configuration
//! table. This page is that RSDP plus an RSDT, an XSDT, a FADT, a FACS, and
//! a DSDT with the power button (`PNP0C0C`), `_S5`, and `\_SB.PCI0`.
//! `PCI0` `_PRT` sends slot 2 and slot 3 INTA to IRQ 11. The XSDT also
//! carries a MADT (ADR-021 B8) so Linux programs the local APIC at
//! `0xFEE00000` and the I/O APIC at `0xFEC00000` instead of staying in
//! virtual wire. IRQ 0 overrides to GSI 2. IRQ 11 has no override, so it
//! is I/O APIC pin 11, the pin virtio already raises.
//!
//! B13-C1 adds `HPET` and `MCFG` plus DSDT `PS2M` (`PNP0F13`, IRQ 12).
//! The XSDT moves past the MADT so four 8-byte entries fit on the page.
//! B11 adds DSDT `COM2` (`PNP0501`, `0x2F8`, IRQ 3). `COM1` stays unpublished.

/// Page inside the firmware image (`tables::IMAGE_ACPI_OFF`).
pub const ACPI_PAGE: usize = 0x1000;

pub const RSDP_OFF: usize = 0x000;
pub const RSDT_OFF: usize = 0x040;
pub const FACP_OFF: usize = 0x0C0;
pub const DSDT_OFF: usize = 0x1C0;
pub const FACS_OFF: usize = 0x3C0;
/// After the FACS. Header, one local APIC, one I/O APIC, IRQ 0 → GSI 2.
pub const MADT_OFF: usize = 0x400;
/// After the MADT. Four 8-byte entries: FACP, APIC, HPET, MCFG.
pub const XSDT_OFF: usize = 0x500;
pub const HPET_OFF: usize = 0x580;
pub const MCFG_OFF: usize = 0x5C0;

/// ACPI 3.0 Table 5-9 FADT, including the `X_*` GAS fields.
pub const FACP_LEN: usize = 244;
pub const FACS_LEN: usize = 64;
pub const MADT_LEN: usize = 74;
pub const DSDT_LEN: usize = 487;
pub const HPET_LEN: usize = 56;
pub const MCFG_LEN: usize = 60;

/// MADT length for `n` local APICs, one I/O APIC and the IRQ 0 override.
pub const fn madt_len(n: usize) -> usize {
    44 + 8 * n + 12 + 10
}

const _: () = assert!(madt_len(1) == MADT_LEN);
const RSDT_LEN: usize = 52;
const XSDT_LEN: usize = 68;
const RSDP_LEN: usize = 36;

const _: () = assert!(RSDP_OFF + RSDP_LEN <= RSDT_OFF);
const _: () = assert!(RSDT_OFF + RSDT_LEN <= FACP_OFF);
const _: () = assert!(FACP_OFF + FACP_LEN <= DSDT_OFF);
const _: () = assert!(DSDT_OFF + DSDT_LEN <= FACS_OFF);
const _: () = assert!(FACS_OFF + FACS_LEN <= MADT_OFF);
const _: () = assert!(MADT_OFF + madt_len(crate::guest::slot::MAX_VCPUS) <= XSDT_OFF);
const _: () = assert!(XSDT_OFF + XSDT_LEN <= HPET_OFF);
const _: () = assert!(HPET_OFF + HPET_LEN <= MCFG_OFF);
const _: () = assert!(MCFG_OFF + MCFG_LEN <= ACPI_PAGE);
const _: () = assert!(FACS_OFF % 64 == 0);
const _: () = assert!(DSDT_OFF + DSDT_LEN == 0x3A7);

/// `EFI_ACPI_TABLE_GUID` (`eb9d2d30-2d88-11d3-9a16-0090273fc14d`).
pub const ACPI10_GUID: [u8; 16] = [
    0x30, 0x2d, 0x9d, 0xeb, 0x88, 0x2d, 0xd3, 0x11, 0x9a, 0x16, 0x00, 0x90, 0x27, 0x3f, 0xc1, 0x4d,
];
/// `EFI_ACPI_20_TABLE_GUID` (`8868e871-e4f1-11d3-bc22-0080c73c8881`).
pub const ACPI20_GUID: [u8; 16] = [
    0x71, 0xe8, 0x68, 0x88, 0xf1, 0xe4, 0xd3, 0x11, 0xbc, 0x22, 0x00, 0x80, 0xc7, 0x3c, 0x88, 0x81,
];

/// FADT `SLP_TYP` value named by `_S5`. Matches [`crate::mgmt::guest_power::SLP_TYP_S5`].
pub const S5_SLP_TYP: u8 = 5;

/// Fill `page` (one ACPI page) with tables whose pointers use `gpa` as the
/// page base. Returns false when the buffer is short.
pub fn write_acpi_page(page: &mut [u8], gpa: u64) -> bool {
    if page.len() < ACPI_PAGE || gpa & 0xfff != 0 {
        return false;
    }
    for b in page.iter_mut() {
        *b = 0;
    }
    let facs = gpa + FACS_OFF as u64;
    let dsdt = gpa + DSDT_OFF as u64;
    let facp = gpa + FACP_OFF as u64;
    let madt = gpa + MADT_OFF as u64;
    let rsdt = gpa + RSDT_OFF as u64;
    let xsdt = gpa + XSDT_OFF as u64;
    let hpet = gpa + HPET_OFF as u64;
    let mcfg = gpa + MCFG_OFF as u64;

    write_facs(&mut page[FACS_OFF..FACS_OFF + FACS_LEN]);
    let dsdt_len = write_dsdt(&mut page[DSDT_OFF..]);
    if dsdt_len == 0 || DSDT_OFF + dsdt_len > FACS_OFF {
        return false;
    }
    let n = crate::guest::slot::vcpus().clamp(1, crate::guest::slot::MAX_VCPUS);
    let mlen = madt_len(n);
    if MADT_OFF + mlen > XSDT_OFF {
        return false;
    }
    write_facp(&mut page[FACP_OFF..FACP_OFF + FACP_LEN], facs, dsdt);
    write_madt(&mut page[MADT_OFF..MADT_OFF + mlen], n);
    write_hpet(&mut page[HPET_OFF..HPET_OFF + HPET_LEN]);
    write_mcfg(&mut page[MCFG_OFF..MCFG_OFF + MCFG_LEN]);
    write_rsdt(&mut page[RSDT_OFF..RSDT_OFF + RSDT_LEN], facp, madt, hpet, mcfg);
    write_xsdt(&mut page[XSDT_OFF..XSDT_OFF + XSDT_LEN], facp, madt, hpet, mcfg);
    write_rsdp(&mut page[RSDP_OFF..RSDP_OFF + 36], rsdt, xsdt);
    true
}

fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b))
}

fn fix_checksum(buf: &mut [u8], at: usize) {
    buf[at] = 0;
    buf[at] = 0u8.wrapping_sub(sum(buf));
}

fn put_u16(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn put_u64(buf: &mut [u8], off: usize, v: u64) {
    buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

fn sdt_header(buf: &mut [u8], sig: &[u8; 4], len: u32, rev: u8) {
    buf[..4].copy_from_slice(sig);
    put_u32(buf, 4, len);
    buf[8] = rev;
    buf[9] = 0;
    buf[10..16].copy_from_slice(b"RAYNUV");
    buf[16..24].copy_from_slice(b"RAYNUV  ");
    put_u32(buf, 24, 1);
    buf[28..32].copy_from_slice(b"RNUV");
    put_u32(buf, 32, 1);
}

fn write_facs(buf: &mut [u8]) {
    buf[..4].copy_from_slice(b"FACS");
    put_u32(buf, 4, FACS_LEN as u32);
}

fn write_dsdt(buf: &mut [u8]) -> usize {
    // Name(_S5) and Device(PWRB), then the fw_cfg PCI0 scope with INTA on
    // PIC IRQ 11. Iron `84ad5422` published the button alone: Linux enabled
    // the interpreter, skipped PCI, and the initrd never saw vda.
    const BUTTON: &[u8] = &[
        0x08, 0x5F, 0x53, 0x35, 0x5F, 0x12, 0x08, 0x04, 0x0A, S5_SLP_TYP, 0x0A, S5_SLP_TYP, 0x00,
        0x00, 0x5B, 0x82, 0x15, b'P', b'W', b'R', b'B', 0x08, 0x5F, 0x48, 0x49, 0x44, 0x0C, 0x41,
        0xD0, 0x0C, 0x0C, 0x08, 0x5F, 0x55, 0x49, 0x44, 0x00,
    ];
    const PS2K: &[u8] = &[
        0x5B, 0x82, 0x34, b'P', b'S', b'2', b'K',
        0x08, b'_', b'H', b'I', b'D', 0x0C, 0x41, 0xD0, 0x03, 0x03,
        0x08, b'_', b'S', b'T', b'A', 0x0A, 0x0F,
        0x08, b'_', b'C', b'R', b'S',
        0x11, 0x18, 0x0A, 0x15,
        0x47, 0x01, 0x60, 0x00, 0x60, 0x00, 0x01, 0x01,
        0x47, 0x01, 0x64, 0x00, 0x64, 0x00, 0x01, 0x01,
        0x22, 0x02, 0x00,
        0x79, 0x00,
    ];
    // Device(PS2M) PNP0F13, IRQ 12, _STA 0x0F. Lives under ISA so PCI0
    // owns the I/O window and Windows does not raise Code 12.
    const PS2M: &[u8] = &[
        0x5B, 0x82, 0x24, b'P', b'S', b'2', b'M',
        0x08, b'_', b'H', b'I', b'D', 0x0C, 0x41, 0xD0, 0x0F, 0x13,
        0x08, b'_', b'S', b'T', b'A', 0x0A, 0x0F,
        0x08, b'_', b'C', b'R', b'S', 0x11, 0x08, 0x0A, 0x05, 0x22, 0x00, 0x10, 0x79, 0x00,
    ];
    // Device(COM2) PNP0501, I/O 0x2F8 len 8, IRQ 3. COM1 is not published.
    const COM2: &[u8] = &[
        0x5B, 0x82, 0x33, b'C', b'O', b'M', b'2',
        0x08, b'_', b'H', b'I', b'D', 0x0C, 0x41, 0xD0, 0x05, 0x01,
        0x08, b'_', b'U', b'I', b'D', 0x0A, 0x02,
        0x08, b'_', b'S', b'T', b'A', 0x0A, 0x0F,
        0x08, b'_', b'C', b'R', b'S',
        0x11, 0x10, 0x0A, 0x0D,
        0x47, 0x01, 0xF8, 0x02, 0xF8, 0x02, 0x01, 0x08,
        0x22, 0x08, 0x00,
        0x79, 0x00,
    ];
    // Device(ISA_) Name(_ADR, 0x00010000) { PS2K, PS2M, COM2 }.
    // PkgLength 161 = 2 + 4 + 10 + 54 + 38 + 53. Device is 163 bytes.
    const ISA_HDR: &[u8] = &[
        0x5B, 0x82, 0x41, 0x0A, b'I', b'S', b'A', b'_',
        0x08, b'_', b'A', b'D', b'R', 0x0C, 0x00, 0x00, 0x01, 0x00,
    ];
    // Scope(\_SB.PCI0) after PCI0 is defined. PkgLength 175 = 2 + 10 + 163.
    const SB_PCI0_HDR: &[u8] = &[
        0x10, 0x4F, 0x0A, 0x5C, 0x2E, b'_', b'S', b'B', b'_', b'P', b'C', b'I', b'0',
    ];
    let Some(scope) = pci_scope_irq11() else {
        return 0;
    };
    let len = 36
        + BUTTON.len()
        + scope.len()
        + SB_PCI0_HDR.len()
        + ISA_HDR.len()
        + PS2K.len()
        + PS2M.len()
        + COM2.len();
    if buf.len() < len || DSDT_OFF + len > FACS_OFF {
        return 0;
    }
    sdt_header(buf, b"DSDT", len as u32, 2);
    let mut at = 36;
    buf[at..at + BUTTON.len()].copy_from_slice(BUTTON);
    at += BUTTON.len();
    buf[at..at + scope.len()].copy_from_slice(&scope);
    at += scope.len();
    buf[at..at + SB_PCI0_HDR.len()].copy_from_slice(SB_PCI0_HDR);
    at += SB_PCI0_HDR.len();
    buf[at..at + ISA_HDR.len()].copy_from_slice(ISA_HDR);
    at += ISA_HDR.len();
    buf[at..at + PS2K.len()].copy_from_slice(PS2K);
    at += PS2K.len();
    buf[at..at + PS2M.len()].copy_from_slice(PS2M);
    at += PS2M.len();
    buf[at..at + COM2.len()].copy_from_slice(COM2);
    fix_checksum(&mut buf[..len], 9);
    len
}

/// `Scope(\_SB){ Device(PCI0) }` from the fw_cfg DSDT, with slot 2 and
/// slot 3 INTA on PIC IRQ 11 instead of GSI 17 and 18. Slots 4 and 5
/// are already GSI 11 (spare disk and virtio-net `00:05.0`).
fn pci_scope_irq11() -> Option<[u8; 238]> {
    let body = crate::devices::guest_acpi::dsdt_aml_body();
    if body.len() != 213 {
        return None;
    }
    let mut patched = [0u8; 213];
    patched.copy_from_slice(body);
    let slot2 = [0x0C, 0xFF, 0xFF, 0x02, 0x00, 0x00, 0x00, 0x0A, 0x11];
    let slot3 = [0x0C, 0xFF, 0xFF, 0x03, 0x00, 0x00, 0x00, 0x0A, 0x12];
    let irq11_2 = [0x0C, 0xFF, 0xFF, 0x02, 0x00, 0x00, 0x00, 0x0A, 0x0B];
    let irq11_3 = [0x0C, 0xFF, 0xFF, 0x03, 0x00, 0x00, 0x00, 0x0A, 0x0B];
    if !replace_once(&mut patched, &slot2, &irq11_2) || !replace_once(&mut patched, &slot3, &irq11_3)
    {
        return None;
    }
    if &patched[0..3] != &[0x10, 0x44, 0x0D]
        || &patched[7..11] != &[0x5B, 0x82, 0x4C, 0x0C]
        || &patched[42..45] != &[0x12, 0x32, 0x04]
        || &patched[93..98] != &[0x08, b'_', b'C', b'R', b'S']
    {
        return None;
    }
    let mut scope = [0u8; 238];
    scope[..43].copy_from_slice(&patched[..43]);
    scope[43..46].copy_from_slice(&[0x4B, 0x04, 0x06]);
    scope[46..94].copy_from_slice(&patched[45..93]);
    scope[94..106].copy_from_slice(&[
        0x12, 0x0B, 0x04, 0x0C, 0xFF, 0xFF, 0x06, 0x00, 0x00, 0x00, 0x0A, 0x0A,
    ]);
    scope[106..118].copy_from_slice(&[
        0x12, 0x0B, 0x04, 0x0C, 0xFF, 0xFF, 0x07, 0x00, 0x00, 0x00, 0x0A, 0x05,
    ]);
    scope[118..].copy_from_slice(&patched[93..]);
    scope[1] = 0x4D;
    scope[2] = 0x0E;
    scope[9] = 0x45;
    scope[10] = 0x0E;
    Some(scope)
}

fn replace_once(buf: &mut [u8], from: &[u8], to: &[u8]) -> bool {
    if from.len() != to.len() {
        return false;
    }
    let Some(at) = buf.windows(from.len()).position(|w| w == from) else {
        return false;
    };
    buf[at..at + to.len()].copy_from_slice(to);
    true
}

fn write_facp(buf: &mut [u8], facs: u64, dsdt: u64) {
    sdt_header(buf, b"FACP", FACP_LEN as u32, 3);
    put_u32(buf, 36, facs as u32);
    put_u32(buf, 40, dsdt as u32);
    buf[44] = 1;
    put_u16(buf, 46, 9);
    put_u32(buf, 56, 0xB000);
    put_u32(buf, 64, 0xB004);
    put_u32(buf, 76, 0xB008);
    buf[88] = 4;
    buf[89] = 2;
    buf[91] = 4;
    // LEGACY_DEVICES | 8042. Windows looks here before it binds a PS/2 keyboard.
    put_u16(buf, 109, 0x0003);
    // WBINVD and RESET_REG_SUP.
    put_u32(buf, 112, (1 << 0) | (1 << 10));
    buf[116] = 1;
    buf[117] = 8;
    buf[119] = 1;
    put_u64(buf, 120, 0xCF9);
    buf[128] = 0x06;
    // ACPI 3.0 X_ fields. Bytes 129..132 stay zero (RESET_VALUE pad).
    put_u64(buf, 132, facs);
    put_u64(buf, 140, dsdt);
    write_gas(buf, 148, 1, 32, 0, 2, 0xB000);
    write_gas(buf, 172, 1, 16, 0, 2, 0xB004);
    write_gas(buf, 208, 1, 32, 0, 3, 0xB008);
    fix_checksum(buf, 9);
}

/// ACPI Generic Address Structure: space, width, offset, access, address.
fn write_gas(buf: &mut [u8], off: usize, space: u8, width: u8, bit_off: u8, access: u8, addr: u64) {
    buf[off] = space;
    buf[off + 1] = width;
    buf[off + 2] = bit_off;
    buf[off + 3] = access;
    put_u64(buf, off + 4, addr);
}

fn write_rsdt(buf: &mut [u8], facp: u64, madt: u64, hpet: u64, mcfg: u64) {
    sdt_header(buf, b"RSDT", RSDT_LEN as u32, 1);
    put_u32(buf, 36, facp as u32);
    put_u32(buf, 40, madt as u32);
    put_u32(buf, 44, hpet as u32);
    put_u32(buf, 48, mcfg as u32);
    fix_checksum(buf, 9);
}

fn write_xsdt(buf: &mut [u8], facp: u64, madt: u64, hpet: u64, mcfg: u64) {
    sdt_header(buf, b"XSDT", XSDT_LEN as u32, 1);
    put_u64(buf, 36, facp);
    put_u64(buf, 44, madt);
    put_u64(buf, 52, hpet);
    put_u64(buf, 60, mcfg);
    fix_checksum(buf, 9);
}

fn write_hpet(buf: &mut [u8]) {
    sdt_header(buf, b"HPET", HPET_LEN as u32, 1);
    put_u32(buf, 36, crate::devices::guest_platform::HPET_LIVE_CAP_REV);
    buf[40] = 0; // SystemMemory
    buf[41] = 64;
    buf[42] = 0;
    buf[43] = 0;
    put_u64(buf, 44, crate::devices::guest_platform::HPET_GPA);
    buf[52] = 0;
    put_u16(buf, 53, 128);
    buf[55] = 0;
    fix_checksum(buf, 9);
}

fn write_mcfg(buf: &mut [u8]) {
    sdt_header(buf, b"MCFG", MCFG_LEN as u32, 1);
    put_u64(buf, 36, 0);
    put_u64(buf, 44, crate::devices::guest_platform::ECAM_BASE_GPA);
    put_u16(buf, 52, 0);
    buf[54] = 0;
    buf[55] = 15;
    put_u32(buf, 56, 0);
    fix_checksum(buf, 9);
}

/// ACPI MADT. `n` enabled local APICs (id = processor id = v), then one
/// I/O APIC at GSI 0 and ISA IRQ 0 on GSI 2. `n == 1` is the single-CPU
/// table (`MADT_LEN`).
fn write_madt(buf: &mut [u8], n: usize) {
    let len = madt_len(n);
    if buf.len() < len || n == 0 {
        return;
    }
    sdt_header(buf, b"APIC", len as u32, 1);
    put_u32(buf, 36, 0xFEE0_0000);
    put_u32(buf, 40, 1);
    for v in 0..n {
        let off = 44 + 8 * v;
        buf[off] = 0;
        buf[off + 1] = 8;
        buf[off + 2] = v as u8;
        buf[off + 3] = v as u8;
        buf[off + 4] = 1;
    }
    let io = 44 + 8 * n;
    buf[io] = 1;
    buf[io + 1] = 12;
    put_u32(buf, io + 4, 0xFEC0_0000);
    let ovr = io + 12;
    buf[ovr] = 2;
    buf[ovr + 1] = 10;
    put_u32(buf, ovr + 4, 2);
    fix_checksum(&mut buf[..len], 9);
}

fn write_rsdp(buf: &mut [u8], rsdt: u64, xsdt: u64) {
    buf[..8].copy_from_slice(b"RSD PTR ");
    buf[9..15].copy_from_slice(b"RAYNUV");
    buf[15] = 2;
    put_u32(buf, 16, rsdt as u32);
    put_u32(buf, 20, 36);
    put_u64(buf, 24, xsdt);
    buf[8] = 0;
    buf[8] = 0u8.wrapping_sub(sum(&buf[..20]));
    buf[32] = 0;
    buf[32] = 0u8.wrapping_sub(sum(&buf[..36]));
}

#[cfg(test)]
mod acpi_publish_test {
    use super::*;

    fn checksum_ok(bytes: &[u8]) -> bool {
        sum(bytes) == 0
    }

    #[test]
    fn the_page_has_a_power_button_and_a_madt() {
        let gpa = 0x804000u64;
        let mut page = [0u8; ACPI_PAGE];
        assert!(write_acpi_page(&mut page, gpa));
        assert_eq!(&page[0..8], b"RSD PTR ");
        assert_eq!(page[15], 2);
        assert_eq!(sum(&page[..20]), 0);
        assert_eq!(sum(&page[..36]), 0);
        assert_eq!(&page[RSDT_OFF..RSDT_OFF + 4], b"RSDT");
        assert_eq!(&page[XSDT_OFF..XSDT_OFF + 4], b"XSDT");
        assert_eq!(&page[FACP_OFF..FACP_OFF + 4], b"FACP");
        assert_eq!(u16::from_le_bytes(page[FACP_OFF + 46..FACP_OFF + 48].try_into().unwrap()), 9);
        assert_eq!(&page[DSDT_OFF..DSDT_OFF + 4], b"DSDT");
        assert_eq!(&page[FACS_OFF..FACS_OFF + 4], b"FACS");
        let dsdt_len = u32::from_le_bytes(page[DSDT_OFF + 4..DSDT_OFF + 8].try_into().unwrap()) as usize;
        assert_eq!(dsdt_len, 487);
        assert_eq!(DSDT_LEN, 487);
        assert_eq!(DSDT_OFF + DSDT_LEN, 0x3A7);
        assert!(DSDT_OFF + dsdt_len <= FACS_OFF);
        assert_eq!(
            u16::from_le_bytes(page[FACP_OFF + 109..FACP_OFF + 111].try_into().unwrap()),
            0x0003
        );
        let dsdt = &page[DSDT_OFF..DSDT_OFF + dsdt_len];
        assert!(dsdt.windows(4).any(|w| w == [0x41, 0xD0, 0x0C, 0x0C]));
        const SB_PCI0_HDR: [u8; 13] = [
            0x10, 0x4F, 0x0A, 0x5C, 0x2E, b'_', b'S', b'B', b'_', b'P', b'C', b'I', b'0',
        ];
        const ISA_HDR: [u8; 18] = [
            0x5B, 0x82, 0x41, 0x0A, b'I', b'S', b'A', b'_',
            0x08, b'_', b'A', b'D', b'R', 0x0C, 0x00, 0x00, 0x01, 0x00,
        ];
        let pci_at = dsdt
            .windows(3)
            .position(|w| w == [0x10, 0x4D, 0x0E])
            .expect("pci_scope_irq11");
        let sb_at = dsdt
            .windows(SB_PCI0_HDR.len())
            .position(|w| w == SB_PCI0_HDR)
            .expect("Scope(_SB.PCI0)");
        assert!(pci_at < sb_at, "PCI0 is defined before Scope(_SB.PCI0)");
        assert_eq!(&dsdt[sb_at + SB_PCI0_HDR.len()..sb_at + SB_PCI0_HDR.len() + ISA_HDR.len()], &ISA_HDR);
        let k_at = sb_at + SB_PCI0_HDR.len() + ISA_HDR.len();
        assert_eq!(&dsdt[k_at..k_at + 7], &[0x5B, 0x82, 0x34, b'P', b'S', b'2', b'K']);
        let m_at = k_at + 54;
        assert_eq!(&dsdt[m_at..m_at + 7], &[0x5B, 0x82, 0x24, b'P', b'S', b'2', b'M']);
        let c_at = m_at + 38;
        assert_eq!(&dsdt[c_at..c_at + 7], &[0x5B, 0x82, 0x33, b'C', b'O', b'M', b'2']);
        assert_eq!(c_at + 53, dsdt_len);
        let sb_pkg = ((SB_PCI0_HDR[2] as usize) << 4) | ((SB_PCI0_HDR[1] as usize) & 0x0F);
        let isa_pkg = ((ISA_HDR[3] as usize) << 4) | ((ISA_HDR[2] as usize) & 0x0F);
        assert_eq!(sb_pkg, 175);
        assert_eq!(sb_pkg, 2 + 10 + 163);
        assert_eq!(isa_pkg, 161);
        assert_eq!(isa_pkg, 2 + 4 + 10 + 54 + 38 + 53);
        assert_eq!(dsdt[k_at + 2], 0x34);
        assert_eq!(0x34, 52);
        assert_eq!(dsdt[m_at + 2], 0x24);
        assert_eq!(0x24, 36);
        assert!(dsdt.windows(7).any(|w| w == [0x08, b'_', b'S', b'T', b'A', 0x0A, 0x0F]));
        assert_eq!(
            dsdt.windows(7).filter(|w| *w == [0x08, b'_', b'S', b'T', b'A', 0x0A, 0x0F]).count(),
            3
        );
        assert!(dsdt.windows(10).any(|w| w == [0x08, b'_', b'A', b'D', b'R', 0x0C, 0x00, 0x00, 0x01, 0x00]));
        assert!(dsdt.windows(4).any(|w| w == *b"PS2K"));
        assert!(dsdt.windows(4).any(|w| w == [0x41, 0xD0, 0x03, 0x03]));
        assert!(dsdt.windows(8).any(|w| w == [0x47, 0x01, 0x60, 0x00, 0x60, 0x00, 0x01, 0x01]));
        assert!(dsdt.windows(8).any(|w| w == [0x47, 0x01, 0x64, 0x00, 0x64, 0x00, 0x01, 0x01]));
        assert!(dsdt.windows(3).any(|w| w == [0x22, 0x02, 0x00]));
        assert!(dsdt.windows(4).any(|w| w == *b"PS2M"));
        assert!(dsdt.windows(4).any(|w| w == [0x41, 0xD0, 0x0F, 0x13]));
        assert!(dsdt.windows(3).any(|w| w == [0x22, 0x00, 0x10]));
        assert!(dsdt.windows(4).any(|w| w == *b"COM2"));
        assert!(dsdt.windows(4).any(|w| w == [0x41, 0xD0, 0x05, 0x01]));
        assert!(dsdt.windows(8).any(|w| w == [0x47, 0x01, 0xF8, 0x02, 0xF8, 0x02, 0x01, 0x08]));
        assert!(dsdt.windows(3).any(|w| w == [0x22, 0x08, 0x00]));
        assert!(!dsdt.windows(4).any(|w| w == *b"COM1"));
        assert!(dsdt.windows(4).any(|w| w == [0x41, 0xD0, 0x0A, 0x03]));
        assert!(dsdt.windows(9).any(|w| w == [0xFF, 0xFF, 0x02, 0x00, 0x00, 0x00, 0x0A, 0x0B, 0x12]));
        assert!(dsdt.windows(8).any(|w| w == [0xFF, 0xFF, 0x05, 0x00, 0x00, 0x00, 0x0A, 0x0B]));
        assert!(dsdt.windows(8).any(|w| w == [0xFF, 0xFF, 0x04, 0x00, 0x00, 0x00, 0x0A, 0x0B]));
        assert!(dsdt
            .windows(12)
            .any(|w| w == [0x12, 0x0B, 0x04, 0x0C, 0xFF, 0xFF, 0x06, 0x00, 0x00, 0x00, 0x0A, 0x0A]));
        assert!(dsdt.windows(3).any(|w| w == [0x10, 0x4D, 0x0E]));
        assert!(dsdt.windows(4).any(|w| w == [0x5B, 0x82, 0x45, 0x0E]));
        assert!(dsdt.windows(4).any(|w| w == [0x12, 0x4B, 0x04, 0x06]));
        assert!(dsdt.windows(12).any(|w| w
            == [0x12, 0x0B, 0x04, 0x0C, 0xFF, 0xFF, 0x07, 0x00, 0x00, 0x00, 0x0A, 0x05]));
        assert!(dsdt.windows(29).any(|w| w
            == [
                0x12, 0x0B, 0x04, 0x0C, 0xFF, 0xFF, 0x06, 0x00, 0x00, 0x00, 0x0A, 0x0A, 0x12, 0x0B,
                0x04, 0x0C, 0xFF, 0xFF, 0x07, 0x00, 0x00, 0x00, 0x0A, 0x05, 0x08, b'_', b'C', b'R',
                b'S'
            ]));
        assert!(!dsdt.windows(2).any(|w| w == [0x0A, 0x11]));
        assert_eq!(sum(dsdt), 0);
        assert_eq!(FACP_LEN, 244);
        assert_eq!(
            u32::from_le_bytes(page[FACP_OFF + 4..FACP_OFF + 8].try_into().unwrap()),
            244
        );
        assert_eq!(FACS_OFF % 64, 0);
        assert_eq!(sum(&page[FACP_OFF..FACP_OFF + FACP_LEN]), 0);
        assert_eq!(
            u64::from_le_bytes(page[FACP_OFF + 132..FACP_OFF + 140].try_into().unwrap()),
            gpa + FACS_OFF as u64
        );
        assert_eq!(
            u64::from_le_bytes(page[FACP_OFF + 140..FACP_OFF + 148].try_into().unwrap()),
            gpa + DSDT_OFF as u64
        );
        assert_eq!(&page[FACP_OFF + 148..FACP_OFF + 152], &[1, 32, 0, 2]);
        assert_eq!(
            u64::from_le_bytes(page[FACP_OFF + 152..FACP_OFF + 160].try_into().unwrap()),
            0xB000
        );
        assert_eq!(&page[FACP_OFF + 172..FACP_OFF + 176], &[1, 16, 0, 2]);
        assert_eq!(
            u64::from_le_bytes(page[FACP_OFF + 176..FACP_OFF + 184].try_into().unwrap()),
            0xB004
        );
        assert_eq!(&page[FACP_OFF + 208..FACP_OFF + 212], &[1, 32, 0, 3]);
        assert_eq!(
            u64::from_le_bytes(page[FACP_OFF + 212..FACP_OFF + 220].try_into().unwrap()),
            0xB008
        );
        assert!(page[FACP_OFF + 160..FACP_OFF + 172].iter().all(|&b| b == 0));
        assert!(page[FACP_OFF + 184..FACP_OFF + 208].iter().all(|&b| b == 0));
        assert!(page[FACP_OFF + 220..FACP_OFF + 244].iter().all(|&b| b == 0));
        assert_eq!(
            u32::from_le_bytes(page[RSDT_OFF + 4..RSDT_OFF + 8].try_into().unwrap()),
            RSDT_LEN as u32
        );
        assert_eq!(
            u32::from_le_bytes(page[RSDT_OFF + 36..RSDT_OFF + 40].try_into().unwrap()) as u64,
            gpa + FACP_OFF as u64
        );
        assert_eq!(
            u32::from_le_bytes(page[RSDT_OFF + 40..RSDT_OFF + 44].try_into().unwrap()) as u64,
            gpa + MADT_OFF as u64
        );
        assert_eq!(
            u32::from_le_bytes(page[RSDT_OFF + 44..RSDT_OFF + 48].try_into().unwrap()) as u64,
            gpa + HPET_OFF as u64
        );
        assert_eq!(
            u32::from_le_bytes(page[RSDT_OFF + 48..RSDT_OFF + 52].try_into().unwrap()) as u64,
            gpa + MCFG_OFF as u64
        );
        assert!(checksum_ok(&page[RSDT_OFF..RSDT_OFF + RSDT_LEN]));
        assert_eq!(
            u32::from_le_bytes(page[XSDT_OFF + 4..XSDT_OFF + 8].try_into().unwrap()),
            XSDT_LEN as u32
        );
        assert_eq!(
            u64::from_le_bytes(page[XSDT_OFF + 36..XSDT_OFF + 44].try_into().unwrap()),
            gpa + FACP_OFF as u64
        );
        assert_eq!(
            u64::from_le_bytes(page[XSDT_OFF + 44..XSDT_OFF + 52].try_into().unwrap()),
            gpa + MADT_OFF as u64
        );
        assert_eq!(
            u64::from_le_bytes(page[XSDT_OFF + 52..XSDT_OFF + 60].try_into().unwrap()),
            gpa + HPET_OFF as u64
        );
        assert_eq!(
            u64::from_le_bytes(page[XSDT_OFF + 60..XSDT_OFF + 68].try_into().unwrap()),
            gpa + MCFG_OFF as u64
        );
        assert!(checksum_ok(&page[XSDT_OFF..XSDT_OFF + XSDT_LEN]));
        assert_eq!(&page[HPET_OFF..HPET_OFF + 4], b"HPET");
        assert_eq!(
            u32::from_le_bytes(page[HPET_OFF + 36..HPET_OFF + 40].try_into().unwrap()),
            0x8086_2201
        );
        assert_eq!(page[HPET_OFF + 40], 0);
        assert_eq!(page[HPET_OFF + 41], 64);
        assert_eq!(
            u64::from_le_bytes(page[HPET_OFF + 44..HPET_OFF + 52].try_into().unwrap()),
            0xFED0_0000
        );
        assert_eq!(page[HPET_OFF + 52], 0);
        assert_eq!(
            u16::from_le_bytes(page[HPET_OFF + 53..HPET_OFF + 55].try_into().unwrap()),
            128
        );
        assert_eq!(page[HPET_OFF + 55], 0);
        assert!(checksum_ok(&page[HPET_OFF..HPET_OFF + HPET_LEN]));
        assert_eq!(&page[MCFG_OFF..MCFG_OFF + 4], b"MCFG");
        assert_eq!(
            u64::from_le_bytes(page[MCFG_OFF + 36..MCFG_OFF + 44].try_into().unwrap()),
            0
        );
        assert_eq!(
            u64::from_le_bytes(page[MCFG_OFF + 44..MCFG_OFF + 52].try_into().unwrap()),
            0xB000_0000
        );
        assert_eq!(
            u16::from_le_bytes(page[MCFG_OFF + 52..MCFG_OFF + 54].try_into().unwrap()),
            0
        );
        assert_eq!(page[MCFG_OFF + 54], 0);
        assert_eq!(page[MCFG_OFF + 55], 15);
        assert!(checksum_ok(&page[MCFG_OFF..MCFG_OFF + MCFG_LEN]));
        assert_eq!(&page[MADT_OFF..MADT_OFF + 4], b"APIC");
        assert_eq!(sum(&page[MADT_OFF..MADT_OFF + MADT_LEN]), 0);
        assert_eq!(
            u32::from_le_bytes(page[MADT_OFF + 36..MADT_OFF + 40].try_into().unwrap()),
            0xFEE0_0000
        );
        assert_eq!(
            u32::from_le_bytes(page[MADT_OFF + 56..MADT_OFF + 60].try_into().unwrap()),
            0xFEC0_0000
        );
        // One CPU is the table this function published before B7.
        assert_eq!(&page[MADT_OFF + 44..MADT_OFF + 52], &[0, 8, 0, 0, 1, 0, 0, 0]);
        assert_eq!(page[MADT_OFF + 52], 1);
        assert_eq!(page[MADT_OFF + 64], 2);
        assert_eq!(
            u32::from_le_bytes(page[MADT_OFF + 4..MADT_OFF + 8].try_into().unwrap()),
            MADT_LEN as u32
        );
        assert!(RSDP_OFF + 36 <= RSDT_OFF);
        assert!(RSDT_OFF + RSDT_LEN <= FACP_OFF);
        assert!(XSDT_OFF + XSDT_LEN <= HPET_OFF);
        assert!(HPET_OFF + HPET_LEN <= MCFG_OFF);
        assert!(MCFG_OFF + MCFG_LEN <= ACPI_PAGE);
        assert_eq!(XSDT_OFF, 0x500);
        assert_eq!(DSDT_OFF, 0x1C0);
        assert_eq!(FACS_OFF, 0x3C0);
        assert_eq!(MADT_OFF, 0x400);
        assert_eq!(HPET_OFF, 0x580);
        assert_eq!(MCFG_OFF, 0x5C0);
    }

    #[test]
    fn two_and_four_cpus_shift_the_ioapic_and_the_override() {
        for n in [2usize, 4] {
            crate::guest::slot::set_vcpus(n);
            let mut page = [0u8; ACPI_PAGE];
            assert!(write_acpi_page(&mut page, 0x804000));
            let len = madt_len(n);
            let m = &page[MADT_OFF..MADT_OFF + len];
            assert_eq!(u32::from_le_bytes(m[4..8].try_into().unwrap()) as usize, len);
            assert_eq!(sum(m), 0);
            for v in 0..n {
                let off = 44 + 8 * v;
                assert_eq!(m[off], 0, "type");
                assert_eq!(m[off + 1], 8, "len");
                assert_eq!(m[off + 2], v as u8, "processor");
                assert_eq!(m[off + 3], v as u8, "apic id");
                assert_eq!(m[off + 4], 1, "flags");
            }
            let io = 44 + 8 * n;
            assert_eq!(m[io], 1);
            assert_eq!(m[io + 1], 12);
            assert_eq!(
                u32::from_le_bytes(m[io + 4..io + 8].try_into().unwrap()),
                0xFEC0_0000
            );
            let ovr = io + 12;
            assert_eq!(m[ovr], 2);
            assert_eq!(m[ovr + 1], 10);
            assert_eq!(u32::from_le_bytes(m[ovr + 4..ovr + 8].try_into().unwrap()), 2);
            assert!(MADT_OFF + len <= XSDT_OFF);
        }
        crate::guest::slot::set_vcpus(1);
    }

    #[test]
    fn publish_appends_behind_smbios() {
        use crate::raynu_f::tables::{
            build_firmware_image, get_u64, header_crc_valid, publish_acpi, publish_smbios,
            IMAGE_ACPI_OFF, IMAGE_BYTES, IMAGE_CONFIG_TABLE_OFF, IMAGE_SYSTEM_TABLE_OFF,
            SYSTEM_TABLE_NUM_TABLE_ENTRIES_OFF, SYSTEM_TABLE_SIZE,
        };
        let base = 0x80_0000u64;
        let mut img = vec![0u8; IMAGE_BYTES];
        let layout = build_firmware_image(base, &mut img).unwrap();
        assert_eq!(publish_acpi(&mut img, &layout).unwrap(), layout.acpi);
        assert_eq!(
            get_u64(&img, IMAGE_SYSTEM_TABLE_OFF + SYSTEM_TABLE_NUM_TABLE_ENTRIES_OFF),
            2
        );
        assert_eq!(&img[IMAGE_CONFIG_TABLE_OFF..IMAGE_CONFIG_TABLE_OFF + 16], &ACPI10_GUID);
        assert_eq!(&img[IMAGE_ACPI_OFF..IMAGE_ACPI_OFF + 8], b"RSD PTR ");
        assert!(header_crc_valid(&img, IMAGE_SYSTEM_TABLE_OFF));
        let _ = SYSTEM_TABLE_SIZE;

        let mut img = vec![0u8; IMAGE_BYTES];
        let layout = build_firmware_image(base, &mut img).unwrap();
        publish_smbios(&mut img, &layout, &[]).unwrap();
        publish_acpi(&mut img, &layout).unwrap();
        assert_eq!(
            get_u64(&img, IMAGE_SYSTEM_TABLE_OFF + SYSTEM_TABLE_NUM_TABLE_ENTRIES_OFF),
            3
        );
        assert!(header_crc_valid(&img, IMAGE_SYSTEM_TABLE_OFF));
    }
}
