//! SMBIOS 3.0 table RayNu-F publishes to the guest (outside Proven Core).
//!
//! Pillar: [Z] [D] · Proven Core: **outside** (ADR-016, ADR-020)
//!
//! One 64-bit entry point (`_SM3_`, SMBIOS 3.0 §5.2.2) in front of a
//! structure table that holds a Type 11 *OEM Strings* record and the
//! Type 127 end marker. The strings carry systemd credentials
//! (`io.systemd.credential.binary:<name>=<base64>`), which Linux exposes at
//! `/sys/firmware/dmi/entries/11-0/raw` and PID 1 imports at boot. That is
//! the architected way a hypervisor hands a guest its first network file:
//! the disk is not written and no guest state is poked (ADR-016).
//!
//! Byte-exact serialization, host-testable. The guest finds the table
//! through the `EFI_SMBIOS3_TABLE_GUID` configuration-table entry.

/// `EFI_SMBIOS3_TABLE_GUID` = `f2fd1544-9794-4a2c-992e-e5bbcf20e394`
/// (UEFI 2.10 §4.6), mixed-endian GUID byte order.
pub const SMBIOS3_TABLE_GUID: [u8; 16] = [
    0x44, 0x15, 0xfd, 0xf2, 0x94, 0x97, 0x2c, 0x4a, 0x99, 0x2e, 0xe5, 0xbb, 0xcf, 0x20, 0xe3,
    0x94,
];

/// `_SM3_` anchor.
pub const SMBIOS3_ANCHOR: &[u8; 5] = b"_SM3_";
/// 64-bit entry point length (SMBIOS 3.0 §5.2.2).
pub const SMBIOS3_ENTRY_BYTES: usize = 0x18;
/// Entry-point field offsets.
pub const ENTRY_CHECKSUM_OFF: usize = 5;
pub const ENTRY_LENGTH_OFF: usize = 6;
pub const ENTRY_MAJOR_OFF: usize = 7;
pub const ENTRY_MINOR_OFF: usize = 8;
pub const ENTRY_DOCREV_OFF: usize = 9;
pub const ENTRY_REVISION_OFF: usize = 10;
pub const ENTRY_TABLE_MAX_OFF: usize = 12;
pub const ENTRY_TABLE_ADDR_OFF: usize = 16;
/// We publish SMBIOS 3.0.0; entry point revision 1 is the 64-bit format.
pub const SMBIOS_MAJOR: u8 = 3;
pub const SMBIOS_MINOR: u8 = 0;
pub const SMBIOS_DOCREV: u8 = 0;
pub const SMBIOS3_ENTRY_REVISION: u8 = 1;

/// The structure table starts here, past the entry point, so both live in
/// one page and the guest's `dmi_len` stays inside it.
pub const STRUCTURE_TABLE_OFF: usize = 0x20;

/// Structure types we write.
pub const TYPE_BIOS: u8 = 0;
pub const TYPE_SYSTEM: u8 = 1;
pub const TYPE_PROCESSOR: u8 = 4;
pub const TYPE_OEM_STRINGS: u8 = 11;
pub const TYPE_MEMORY: u8 = 17;
pub const TYPE_END_OF_TABLE: u8 = 127;
/// Formatted lengths.
pub const TYPE0_FORMATTED_LEN: u8 = 0x14;
pub const TYPE1_FORMATTED_LEN: u8 = 0x1B;
pub const TYPE4_FORMATTED_LEN: u8 = 0x28;
pub const TYPE11_FORMATTED_LEN: u8 = 5;
pub const TYPE17_FORMATTED_LEN: u8 = 0x28;
pub const TYPE127_FORMATTED_LEN: u8 = 4;
/// Handles are arbitrary and unique.
pub const TYPE0_HANDLE: u16 = 0x0000;
pub const TYPE1_HANDLE: u16 = 0x0100;
pub const TYPE4_HANDLE: u16 = 0x0400;
pub const TYPE11_HANDLE: u16 = 0x0B00;
pub const TYPE17_HANDLE: u16 = 0x1100;
pub const TYPE127_HANDLE: u16 = 0x7F00;

/// Identity published beside the Type 11 credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmbiosIdentity {
    pub uuid: [u8; 16],
    pub vcpus: u8,
    pub ram_bytes: u64,
}

impl SmbiosIdentity {
    pub const fn lived_linux() -> Self {
        Self {
            uuid: [0; 16],
            vcpus: 1,
            ram_bytes: 2 * 1024 * 1024 * 1024,
        }
    }
}

/// Stable RFC 4122 UUID derived from the guest disk offset.
pub fn uuid_from_disk(spare_off: u64) -> [u8; 16] {
    let mut u = [0u8; 16];
    let a = spare_off ^ 0x5241_594E_552D_5631;
    let b = spare_off.rotate_left(17) ^ 0x4655_5549_4452_4E55;
    u[..8].copy_from_slice(&a.to_le_bytes());
    u[8..].copy_from_slice(&b.to_le_bytes());
    u[6] = (u[6] & 0x0F) | 0x40;
    u[8] = (u[8] & 0x3F) | 0x80;
    u
}

/// systemd credential prefixes it looks for in Type 11 strings
/// (`systemd.directives(7)`, "System and Service Credentials").
pub const CREDENTIAL_TEXT_PREFIX: &[u8] = b"io.systemd.credential:";
pub const CREDENTIAL_BINARY_PREFIX: &[u8] = b"io.systemd.credential.binary:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmbiosError {
    /// Region cannot hold the entry point plus the structures.
    BufferTooSmall,
    /// An SMBIOS string may not be empty and may not contain NUL.
    BadString,
    /// Type 11 counts strings in one byte.
    TooManyStrings,
}

/// Where the table landed, as offsets inside the region handed to
/// [`write_smbios`] and as the byte count a guest will walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmbiosImage {
    /// Offset of the `_SM3_` entry point (always 0).
    pub entry_off: usize,
    /// Offset of the first structure.
    pub table_off: usize,
    /// Bytes from the first structure through the Type 127 terminator.
    pub table_len: usize,
}

/// Serialize the entry point at `buf[0..24]` and the structure table at
/// `buf[STRUCTURE_TABLE_OFF..]`. `base_gpa` is the guest-physical address of
/// `buf[0]`, so the entry point can name the structure table's address.
///
/// `strings` become the Type 11 strings in order. Each must be non-empty
/// and NUL-free. An empty list writes a Type 11 with `Count = 0`.
fn put_strings(buf: &mut [u8], p: &mut usize, strings: &[&[u8]]) {
    if strings.is_empty() {
        *p += 2;
        return;
    }
    for s in strings {
        buf[*p..*p + s.len()].copy_from_slice(s);
        *p += s.len() + 1;
    }
    *p += 1;
}

fn string_bytes(strings: &[&[u8]]) -> usize {
    if strings.is_empty() {
        2
    } else {
        strings.iter().map(|s| s.len() + 1).sum::<usize>() + 1
    }
}

pub fn write_smbios(buf: &mut [u8], base_gpa: u64, strings: &[&[u8]]) -> Result<SmbiosImage, SmbiosError> {
    write_smbios_with(buf, base_gpa, strings, SmbiosIdentity::lived_linux())
}

pub fn write_smbios_with(
    buf: &mut [u8],
    base_gpa: u64,
    strings: &[&[u8]],
    id: SmbiosIdentity,
) -> Result<SmbiosImage, SmbiosError> {
    if strings.len() > usize::from(u8::MAX) {
        return Err(SmbiosError::TooManyStrings);
    }
    for s in strings {
        if s.is_empty() || s.contains(&0) {
            return Err(SmbiosError::BadString);
        }
    }
    let t0 = ["RayNu-V".as_bytes(), "RayNu-F 2.0".as_bytes(), "12/19/2026".as_bytes()];
    let t1 = ["RayNu-V".as_bytes(), "RayNu-V Virtual Machine".as_bytes()];
    let t4 = ["RayNu-V".as_bytes(), "RayNu-V vCPU".as_bytes()];
    let t17 = ["DIMM0".as_bytes()];
    let table_len = usize::from(TYPE0_FORMATTED_LEN)
        + string_bytes(&t0)
        + usize::from(TYPE1_FORMATTED_LEN)
        + string_bytes(&t1)
        + usize::from(TYPE4_FORMATTED_LEN)
        + string_bytes(&t4)
        + usize::from(TYPE17_FORMATTED_LEN)
        + string_bytes(&t17)
        + usize::from(TYPE11_FORMATTED_LEN)
        + string_bytes(strings)
        + usize::from(TYPE127_FORMATTED_LEN)
        + 2;
    let end = STRUCTURE_TABLE_OFF + table_len;
    if buf.len() < end {
        return Err(SmbiosError::BufferTooSmall);
    }
    for b in buf[..end].iter_mut() {
        *b = 0;
    }

    let mut p = STRUCTURE_TABLE_OFF;
    buf[p] = TYPE_BIOS;
    buf[p + 1] = TYPE0_FORMATTED_LEN;
    buf[p + 2..p + 4].copy_from_slice(&TYPE0_HANDLE.to_le_bytes());
    buf[p + 4] = 1;
    buf[p + 5] = 2;
    buf[p + 8] = 3;
    buf[p + 9] = 0xFF;
    // Extension Byte 1 bit 0: ACPI supported.
    buf[p + 0x12] = 1 << 0;
    // Extension Byte 2 bit 3: UEFI Specification; bit 4: Virtual Machine.
    buf[p + 0x13] = (1 << 3) | (1 << 4);
    p += usize::from(TYPE0_FORMATTED_LEN);
    put_strings(buf, &mut p, &t0);

    buf[p] = TYPE_SYSTEM;
    buf[p + 1] = TYPE1_FORMATTED_LEN;
    buf[p + 2..p + 4].copy_from_slice(&TYPE1_HANDLE.to_le_bytes());
    buf[p + 4] = 1;
    buf[p + 5] = 2;
    buf[p + 8..p + 24].copy_from_slice(&id.uuid);
    p += usize::from(TYPE1_FORMATTED_LEN);
    put_strings(buf, &mut p, &t1);

    let cores = id.vcpus.max(1);
    buf[p] = TYPE_PROCESSOR;
    buf[p + 1] = TYPE4_FORMATTED_LEN;
    buf[p + 2..p + 4].copy_from_slice(&TYPE4_HANDLE.to_le_bytes());
    buf[p + 0x04] = 1; // Socket Designation "RayNu-V"
    buf[p + 0x05] = 3; // Central Processor
    buf[p + 0x06] = 0x02; // Family: Unknown
    buf[p + 0x07] = 1; // Manufacturer "RayNu-V"
    buf[p + 0x10] = 2; // Processor Version "RayNu-V vCPU"
    buf[p + 0x18] = 0x41; // Socket Populated + CPU Enabled
    buf[p + 0x19] = 0x01; // Upgrade: Other
    buf[p + 0x23] = cores;
    buf[p + 0x24] = cores;
    buf[p + 0x25] = cores;
    p += usize::from(TYPE4_FORMATTED_LEN);
    put_strings(buf, &mut p, &t4);

    buf[p] = TYPE_MEMORY;
    buf[p + 1] = TYPE17_FORMATTED_LEN;
    buf[p + 2..p + 4].copy_from_slice(&TYPE17_HANDLE.to_le_bytes());
    buf[p + 0x04..p + 0x06].copy_from_slice(&0xFFFEu16.to_le_bytes());
    buf[p + 0x0E] = 0x09; // Form Factor: DIMM
    buf[p + 0x10] = 1;
    buf[p + 0x12] = 0x1A; // Memory Type: DDR4
    let mib = id.ram_bytes / (1024 * 1024);
    if mib >= 0x7FFF {
        buf[p + 0x0C..p + 0x0E].copy_from_slice(&0x7FFFu16.to_le_bytes());
        buf[p + 0x1C..p + 0x20].copy_from_slice(&(mib as u32).to_le_bytes());
    } else {
        buf[p + 0x0C..p + 0x0E].copy_from_slice(&(mib as u16).to_le_bytes());
    }
    p += usize::from(TYPE17_FORMATTED_LEN);
    put_strings(buf, &mut p, &t17);

    buf[p] = TYPE_OEM_STRINGS;
    buf[p + 1] = TYPE11_FORMATTED_LEN;
    buf[p + 2..p + 4].copy_from_slice(&TYPE11_HANDLE.to_le_bytes());
    buf[p + 4] = strings.len() as u8;
    p += usize::from(TYPE11_FORMATTED_LEN);
    put_strings(buf, &mut p, strings);
    buf[p] = TYPE_END_OF_TABLE;
    buf[p + 1] = TYPE127_FORMATTED_LEN;
    buf[p + 2..p + 4].copy_from_slice(&TYPE127_HANDLE.to_le_bytes());
    p += usize::from(TYPE127_FORMATTED_LEN) + 2;
    debug_assert_eq!(p, end);

    buf[..5].copy_from_slice(SMBIOS3_ANCHOR);
    buf[ENTRY_LENGTH_OFF] = SMBIOS3_ENTRY_BYTES as u8;
    buf[ENTRY_MAJOR_OFF] = SMBIOS_MAJOR;
    buf[ENTRY_MINOR_OFF] = SMBIOS_MINOR;
    buf[ENTRY_DOCREV_OFF] = SMBIOS_DOCREV;
    buf[ENTRY_REVISION_OFF] = SMBIOS3_ENTRY_REVISION;
    buf[11] = 0;
    buf[ENTRY_TABLE_MAX_OFF..ENTRY_TABLE_MAX_OFF + 4].copy_from_slice(&(table_len as u32).to_le_bytes());
    buf[ENTRY_TABLE_ADDR_OFF..ENTRY_TABLE_ADDR_OFF + 8]
        .copy_from_slice(&(base_gpa + STRUCTURE_TABLE_OFF as u64).to_le_bytes());
    buf[ENTRY_CHECKSUM_OFF] = 0;
    buf[ENTRY_CHECKSUM_OFF] = checksum_fix(&buf[..SMBIOS3_ENTRY_BYTES]);

    Ok(SmbiosImage {
        entry_off: 0,
        table_off: STRUCTURE_TABLE_OFF,
        table_len,
    })
}

/// Byte that makes `bytes` sum to zero modulo 256 (the SMBIOS checksum rule).
fn checksum_fix(bytes: &[u8]) -> u8 {
    let sum = bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b));
    0u8.wrapping_sub(sum)
}

/// True when `buf` starts with a well-formed 64-bit entry point: anchor,
/// length 0x18, bytes sum to zero. This is the check Linux `dmi_smbios3_present` makes.
pub fn entry_point_valid(buf: &[u8]) -> bool {
    if buf.len() < SMBIOS3_ENTRY_BYTES || &buf[..5] != SMBIOS3_ANCHOR {
        return false;
    }
    if usize::from(buf[ENTRY_LENGTH_OFF]) != SMBIOS3_ENTRY_BYTES {
        return false;
    }
    buf[..SMBIOS3_ENTRY_BYTES]
        .iter()
        .fold(0u8, |a, b| a.wrapping_add(*b))
        == 0
}

/// Structure table length and address named by an entry point.
pub fn entry_point_table(buf: &[u8]) -> Option<(u32, u64)> {
    if !entry_point_valid(buf) {
        return None;
    }
    let len = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);
    let mut a = [0u8; 8];
    a.copy_from_slice(&buf[16..24]);
    Some((len, u64::from_le_bytes(a)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_0_1_4_17_and_extended_size() {
        for (ram, want_ext) in [
            (2u64 << 30, false),
            (4u64 << 30, false),
            (16u64 << 30, false),
            (64u64 << 30, true),
        ] {
            let mut buf = [0u8; 0x1000];
            let id = SmbiosIdentity {
                uuid: uuid_from_disk(8 << 30),
                vcpus: 2,
                ram_bytes: ram,
            };
            let img = write_smbios_with(&mut buf, 0x800000, &[b"cred"], id).unwrap();
            assert!(entry_point_valid(&buf[..SMBIOS3_ENTRY_BYTES]));
            let t = &buf[STRUCTURE_TABLE_OFF..STRUCTURE_TABLE_OFF + img.table_len];
            assert_eq!(t[0], TYPE_BIOS);
            assert_eq!(t[0x12], 0x01);
            assert_eq!(t[0x13], 0x18);
            assert_eq!(uuid_from_disk(8 << 30), uuid_from_disk(8 << 30));
            assert_ne!(uuid_from_disk(8 << 30), uuid_from_disk(9 << 30));
            assert_eq!(uuid_from_disk(1)[6] & 0xF0, 0x40);
            assert_eq!(uuid_from_disk(1)[8] & 0xC0, 0x80);
            // Walk to Type 17 and check size encoding.
            let mut p = 0usize;
            let mut saw17 = false;
            while p + 4 <= t.len() {
                let typ = t[p];
                let len = t[p + 1] as usize;
                if typ == TYPE_MEMORY {
                    assert_eq!(t[p + 0x0E], 0x09);
                    assert_eq!(t[p + 0x12], 0x1A);
                    let size = u16::from_le_bytes([t[p + 0x0C], t[p + 0x0D]]);
                    if want_ext {
                        assert_eq!(size, 0x7FFF);
                        let ext = u32::from_le_bytes(t[p + 0x1C..p + 0x20].try_into().unwrap());
                        assert_eq!(ext, (ram / (1024 * 1024)) as u32);
                    } else {
                        assert_eq!(size as u64, ram / (1024 * 1024));
                    }
                    saw17 = true;
                }
                if typ == TYPE_PROCESSOR {
                    assert_eq!(t[p + 0x10], 2);
                    assert_eq!(t[p + 0x18], 0x41);
                    assert_eq!(t[p + 0x23], 2);
                }
                if typ == TYPE_END_OF_TABLE {
                    break;
                }
                let mut q = p + len;
                while q + 1 < t.len() && !(t[q] == 0 && t[q + 1] == 0) {
                    q += 1;
                }
                p = q + 2;
            }
            assert!(saw17);
            assert!(type11_strings(t).is_some_and(|(_, n)| n == 1));
        }
    }
}

/// Strings of the first Type 11 structure in `table`, in order. `None` when
/// the table is malformed or has no Type 11 before Type 127.
pub fn type11_strings(table: &[u8]) -> Option<([Option<(usize, usize)>; 8], usize)> {
    let mut p = 0usize;
    loop {
        if p + 4 > table.len() {
            return None;
        }
        let typ = table[p];
        let len = usize::from(table[p + 1]);
        if len < 4 || p + len > table.len() {
            return None;
        }
        let strings_at = p + len;
        // Walk the string-set: ends at a double NUL.
        let mut q = strings_at;
        let mut ranges: [Option<(usize, usize)>; 8] = [None; 8];
        let mut n = 0usize;
        loop {
            if q >= table.len() {
                return None;
            }
            if table[q] == 0 {
                // Empty string-set: two NULs.
                q += 2;
                break;
            }
            let start = q;
            while q < table.len() && table[q] != 0 {
                q += 1;
            }
            if q >= table.len() {
                return None;
            }
            if n < ranges.len() {
                ranges[n] = Some((start, q));
            }
            n += 1;
            q += 1;
            if q < table.len() && table[q] == 0 {
                q += 1;
                break;
            }
        }
        if typ == TYPE_OEM_STRINGS {
            if usize::from(table[p + 4]) != n {
                return None;
            }
            return Some((ranges, n));
        }
        if typ == TYPE_END_OF_TABLE {
            return None;
        }
        p = q;
    }
}
