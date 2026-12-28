//! Generic UEFI boot manager (UEFI 2.10 §3.1). Outside Proven Core.
//!
//! `BootNext` wins and is consumed. Then `BootOrder`. An empty NVRAM falls
//! back to the existing Ubuntu / Alpine candidate list.

use super::nvram::{self, ATTR_BS, ATTR_RT, NvramStore};

pub const EFI_GLOBAL_VARIABLE: [u8; 16] = [
    0x61, 0xDF, 0xE4, 0x8B, 0xCA, 0x93, 0xD2, 0x11, 0xAA, 0x0D, 0x00, 0xE0, 0x98, 0x03, 0x2B, 0x8C,
];
pub const LOAD_OPTION_ACTIVE: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadOption<'a> {
    pub attributes: u32,
    pub description_chars: usize,
    pub path: &'a [u8],
    pub path_len: usize,
}

fn utf16_path(file_path: &[u8], out: &mut [u8]) -> Option<usize> {
    // Walk every device-path node and join Media/File Path (4, 4) pieces.
    let mut p = 0usize;
    let mut n = 0usize;
    let mut saw = false;
    while p + 4 <= file_path.len() {
        let typ = file_path[p];
        let sub = file_path[p + 1];
        let len = u16::from_le_bytes([file_path[p + 2], file_path[p + 3]]) as usize;
        if len < 4 || p + len > file_path.len() {
            return None;
        }
        if typ == 0x7f {
            break;
        }
        if typ == 4 && sub == 4 {
            saw = true;
            let raw = &file_path[p + 4..p + len];
            let mut i = 0usize;
            let mut first = true;
            while i + 1 < raw.len() {
                let c = u16::from_le_bytes([raw[i], raw[i + 1]]);
                i += 2;
                if c == 0 {
                    break;
                }
                let ch = if c < 128 { c as u8 } else { b'?' };
                if first {
                    first = false;
                    if n > 0 && out[n - 1] != b'\\' && ch != b'\\' {
                        if n >= out.len() {
                            return None;
                        }
                        out[n] = b'\\';
                        n += 1;
                    } else if n > 0 && out[n - 1] == b'\\' && ch == b'\\' {
                        continue;
                    }
                }
                if n >= out.len() {
                    return None;
                }
                out[n] = ch;
                n += 1;
            }
        }
        p += len;
    }
    if saw && n > 0 {
        Some(n)
    } else {
        None
    }
}

/// Decode one `EFI_LOAD_OPTION`. `path_out` receives the ASCII file path.
pub fn decode_load_option<'a>(img: &'a [u8], path_out: &'a mut [u8]) -> Option<(u32, usize)> {
    if img.len() < 6 {
        return None;
    }
    let attributes = u32::from_le_bytes(img[0..4].try_into().ok()?);
    let path_len = u16::from_le_bytes(img[4..6].try_into().ok()?) as usize;
    let mut p = 6usize;
    let mut found_nul = false;
    while p + 1 < img.len() {
        let c = u16::from_le_bytes([img[p], img[p + 1]]);
        p += 2;
        if c == 0 {
            found_nul = true;
            break;
        }
    }
    if !found_nul {
        return None;
    }
    let end = p.checked_add(path_len)?;
    if end > img.len() {
        return None;
    }
    let n = utf16_path(&img[p..end], path_out)?;
    Some((attributes, n))
}

/// Encode a minimal load option with one File Path node. Returns bytes written.
pub fn encode_load_option(path: &[u8], out: &mut [u8]) -> Option<usize> {
    let node_len = 4 + (path.len() + 1) * 2;
    let end_len = 4;
    let path_len = node_len + end_len;
    let need = 6 + 2 + path_len;
    if out.len() < need || path_len > u16::MAX as usize {
        return None;
    }
    out[..4].copy_from_slice(&LOAD_OPTION_ACTIVE.to_le_bytes());
    out[4..6].copy_from_slice(&(path_len as u16).to_le_bytes());
    out[6] = 0;
    out[7] = 0;
    let mut p = 8usize;
    out[p] = 4;
    out[p + 1] = 4;
    out[p + 2..p + 4].copy_from_slice(&(node_len as u16).to_le_bytes());
    p += 4;
    for &b in path {
        out[p] = b;
        out[p + 1] = 0;
        p += 2;
    }
    out[p] = 0;
    out[p + 1] = 0;
    p += 2;
    out[p] = 0x7f;
    out[p + 1] = 0xff;
    out[p + 2..p + 4].copy_from_slice(&4u16.to_le_bytes());
    Some(p + 4)
}

fn boot_name(n: u16) -> [u16; 8] {
    let hex = b"0123456789ABCDEF";
    [
        b'B' as u16,
        b'o' as u16,
        b'o' as u16,
        b't' as u16,
        hex[(n >> 12) as usize] as u16,
        hex[((n >> 8) & 0xf) as usize] as u16,
        hex[((n >> 4) & 0xf) as usize] as u16,
        hex[(n & 0xf) as usize] as u16,
    ]
}

/// Result of one boot-manager pass. `path_len == 0` means fall back to
/// `DISK_BOOT_CANDIDATES`. `consumed_boot_next_nv` stays set even when the
/// `BootNext` target is missing, so the NV delete is still flushed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootResolve {
    pub path_len: usize,
    pub boot_num: Option<u16>,
    pub consumed_boot_next_nv: bool,
}

/// Why one `Boot####` attempt did not become the selected loader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootEntryStatus {
    Absent,
    DecodeErr { raw_len: u16 },
    Inactive { attrs: u32 },
    FatMiss,
    Selected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootEntryDiag {
    pub id: u16,
    pub status: BootEntryStatus,
}

/// Fixed-size boot-manager provenance. Selection order is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootDiag {
    pub boot_next: Option<u16>,
    pub order: [u16; 8],
    pub order_len: usize,
    pub tries: [BootEntryDiag; 8],
    pub try_len: usize,
    pub miss_path: [u8; 96],
    pub miss_len: usize,
    miss_from_fat: bool,
}

impl BootDiag {
    pub const fn empty() -> Self {
        Self {
            boot_next: None,
            order: [0; 8],
            order_len: 0,
            tries: [BootEntryDiag {
                id: 0,
                status: BootEntryStatus::Absent,
            }; 8],
            try_len: 0,
            miss_path: [0; 96],
            miss_len: 0,
            miss_from_fat: false,
        }
    }

    fn note_try(&mut self, id: u16, status: BootEntryStatus) {
        if self.try_len < self.tries.len() {
            self.tries[self.try_len] = BootEntryDiag { id, status };
            self.try_len += 1;
        }
    }

    fn note_miss_path(&mut self, path: &[u8], fat_miss: bool) {
        if path.is_empty() {
            return;
        }
        if self.miss_len != 0 && !(fat_miss && !self.miss_from_fat) {
            return;
        }
        let n = path.len().min(self.miss_path.len());
        self.miss_path[..n].copy_from_slice(&path[..n]);
        self.miss_len = n;
        self.miss_from_fat = fat_miss;
    }
}

/// Pick a boot path.
pub fn resolve_boot_target(
    store: &mut NvramStore,
    present: impl FnMut(&[u8]) -> bool,
    path_out: &mut [u8],
) -> BootResolve {
    resolve_boot_target_diag(store, present, path_out).0
}

/// Same selection as [`resolve_boot_target`], plus COM2 provenance.
pub fn resolve_boot_target_diag(
    store: &mut NvramStore,
    mut present: impl FnMut(&[u8]) -> bool,
    path_out: &mut [u8],
) -> (BootResolve, BootDiag) {
    let mut diag = BootDiag::empty();
    let boot_next = [b'B' as u16, b'o' as u16, b'o' as u16, b't' as u16, b'N' as u16, b'e' as u16, b'x' as u16, b't' as u16];
    let mut consumed_nv = false;
    let boot_next_val = store.get(&EFI_GLOBAL_VARIABLE, &boot_next, false).and_then(|(attrs, data)| {
        if data.len() >= 2 {
            Some((attrs, u16::from_le_bytes([data[0], data[1]])))
        } else {
            None
        }
    });
    if let Some((attrs, n)) = boot_next_val {
        diag.boot_next = Some(n);
        consumed_nv = attrs & nvram::ATTR_NV != 0;
        let _ = store.set(EFI_GLOBAL_VARIABLE, &boot_next, attrs, b"", false);
        if let Some(len) = try_boot(store, n, &mut present, path_out, &mut diag) {
            set_boot_current(store, n);
            record_boot_order(store, &mut diag);
            return (
                BootResolve {
                    path_len: len,
                    boot_num: Some(n),
                    consumed_boot_next_nv: consumed_nv,
                },
                diag,
            );
        }
    }
    record_boot_order(store, &mut diag);
    let order_name = [
        b'B' as u16, b'o' as u16, b'o' as u16, b't' as u16, b'O' as u16, b'r' as u16, b'd' as u16, b'e' as u16, b'r' as u16,
    ];
    if let Some((_, data)) = store.get(&EFI_GLOBAL_VARIABLE, &order_name, false) {
        let mut i = 0usize;
        while i + 1 < data.len() {
            let n = u16::from_le_bytes([data[i], data[i + 1]]);
            if let Some(len) = try_boot(store, n, &mut present, path_out, &mut diag) {
                set_boot_current(store, n);
                return (
                    BootResolve {
                        path_len: len,
                        boot_num: Some(n),
                        consumed_boot_next_nv: consumed_nv,
                    },
                    diag,
                );
            }
            i += 2;
        }
    }
    (
        BootResolve {
            path_len: 0,
            boot_num: None,
            consumed_boot_next_nv: consumed_nv,
        },
        diag,
    )
}

fn record_boot_order(store: &NvramStore, diag: &mut BootDiag) {
    let order_name = [
        b'B' as u16, b'o' as u16, b'o' as u16, b't' as u16, b'O' as u16, b'r' as u16, b'd' as u16, b'e' as u16, b'r' as u16,
    ];
    if let Some((_, data)) = store.get(&EFI_GLOBAL_VARIABLE, &order_name, false) {
        let mut i = 0usize;
        while i + 1 < data.len() {
            let n = u16::from_le_bytes([data[i], data[i + 1]]);
            if diag.order_len < diag.order.len() {
                diag.order[diag.order_len] = n;
            }
            diag.order_len += 1;
            i += 2;
        }
    }
}

fn try_boot(
    store: &NvramStore,
    n: u16,
    present: &mut impl FnMut(&[u8]) -> bool,
    path_out: &mut [u8],
    diag: &mut BootDiag,
) -> Option<usize> {
    let name = boot_name(n);
    let Some((_, data)) = store.get(&EFI_GLOBAL_VARIABLE, &name, false) else {
        diag.note_try(n, BootEntryStatus::Absent);
        return None;
    };
    let raw_len = data.len().min(u16::MAX as usize) as u16;
    let Some((attrs, len)) = decode_load_option(data, path_out) else {
        diag.note_try(n, BootEntryStatus::DecodeErr { raw_len });
        return None;
    };
    if attrs & LOAD_OPTION_ACTIVE == 0 {
        diag.note_try(n, BootEntryStatus::Inactive { attrs });
        diag.note_miss_path(&path_out[..len], false);
        return None;
    }
    if !present(&path_out[..len]) {
        diag.note_try(n, BootEntryStatus::FatMiss);
        diag.note_miss_path(&path_out[..len], true);
        return None;
    }
    diag.note_try(n, BootEntryStatus::Selected);
    Some(len)
}

fn set_boot_current(store: &mut NvramStore, n: u16) {
    let name = [
        b'B' as u16, b'o' as u16, b'o' as u16, b't' as u16, b'C' as u16, b'u' as u16, b'r' as u16, b'r' as u16, b'e' as u16, b'n' as u16, b't' as u16,
    ];
    let _ = store.set(EFI_GLOBAL_VARIABLE, &name, ATTR_BS | ATTR_RT, &n.to_le_bytes(), false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raynu_f::nvram::{NvramStore, ATTR_NV};

    fn set_var(st: &mut NvramStore, name: &str, data: &[u8]) {
        let mut n = [0u16; 16];
        let mut i = 0;
        for c in name.encode_utf16() {
            n[i] = c;
            i += 1;
        }
        assert_eq!(st.set(EFI_GLOBAL_VARIABLE, &n[..i], ATTR_NV | ATTR_BS | ATTR_RT, data, false), 0);
    }

    #[test]
    fn load_option_round_trip() {
        let mut img = [0u8; 128];
        let n = encode_load_option(b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi", &mut img).unwrap();
        let mut path = [0u8; 64];
        let (attrs, plen) = decode_load_option(&img[..n], &mut path).unwrap();
        assert_eq!(attrs, LOAD_OPTION_ACTIVE);
        assert_eq!(&path[..plen], b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi");
    }

    #[test]
    fn boot_next_overrides_and_is_consumed() {
        let mut st = NvramStore::new();
        let mut opt = [0u8; 128];
        let n = encode_load_option(b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi", &mut opt).unwrap();
        set_var(&mut st, "Boot0001", &opt[..n]);
        let n2 = encode_load_option(b"\\EFI\\ubuntu\\grubx64.efi", &mut opt).unwrap();
        set_var(&mut st, "Boot0002", &opt[..n2]);
        set_var(&mut st, "BootOrder", &[2, 0, 1, 0]);
        set_var(&mut st, "BootNext", &1u16.to_le_bytes());
        let mut path = [0u8; 64];
        let res = resolve_boot_target(&mut st, |_| true, &mut path);
        assert_eq!(res.boot_num, Some(1));
        assert!(res.consumed_boot_next_nv);
        assert_eq!(&path[..res.path_len], b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi");
        let boot_next: Vec<u16> = "BootNext".encode_utf16().collect();
        assert!(st.get(&EFI_GLOBAL_VARIABLE, &boot_next, false).is_none());
        let cur: Vec<u16> = "BootCurrent".encode_utf16().collect();
        assert_eq!(st.get(&EFI_GLOBAL_VARIABLE, &cur, false).unwrap().1, &1u16.to_le_bytes());
    }

    #[test]
    fn boot_order_skips_inactive_and_missing() {
        let mut st = NvramStore::new();
        let mut opt = [0u8; 160];
        let n = encode_load_option(b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi", &mut opt).unwrap();
        // Inactive Boot0000.
        opt[0..4].copy_from_slice(&0u32.to_le_bytes());
        set_var(&mut st, "Boot0000", &opt[..n]);
        let n = encode_load_option(b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi", &mut opt).unwrap();
        set_var(&mut st, "Boot0001", &opt[..n]);
        set_var(&mut st, "BootOrder", &[0, 0, 3, 0, 1, 0]);
        let mut path = [0u8; 64];
        let res = resolve_boot_target(
            &mut st,
            |p| p == b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi",
            &mut path,
        );
        assert_eq!(res.boot_num, Some(1));
        assert_eq!(&path[..res.path_len], b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi");
    }

    #[test]
    fn empty_nvram_falls_back() {
        let mut st = NvramStore::new();
        let mut path = [0u8; 64];
        assert_eq!(resolve_boot_target(&mut st, |_| true, &mut path).path_len, 0);
        let picked = crate::raynu_f::fat::pick_disk_bootloader(|p| p == b"\\EFI\\BOOT\\BOOTX64.EFI");
        assert_eq!(picked.unwrap().path, b"\\EFI\\BOOT\\BOOTX64.EFI");
        let ubuntu = crate::raynu_f::fat::pick_disk_bootloader(|p| p == b"\\EFI\\ubuntu\\grubx64.efi");
        assert_eq!(ubuntu.unwrap().path, b"\\EFI\\ubuntu\\grubx64.efi");
    }

    #[test]
    fn missing_boot_next_still_reports_nv_consume() {
        let mut st = NvramStore::new();
        set_var(&mut st, "BootNext", &9u16.to_le_bytes());
        let mut path = [0u8; 64];
        let res = resolve_boot_target(&mut st, |_| false, &mut path);
        assert_eq!(res.path_len, 0);
        assert!(res.consumed_boot_next_nv);
        let boot_next: Vec<u16> = "BootNext".encode_utf16().collect();
        assert!(st.get(&EFI_GLOBAL_VARIABLE, &boot_next, false).is_none());
    }

    #[test]
    fn take_flush_image_stays_outside_without_guest_lock() {
        let src = include_str!("../vmx/guest_uefi/raynu_f_boot.rs");
        let mut rest = src;
        while let Some(at) = rest.find("without_guest_lock") {
            let body = &rest[at..];
            let end = body.find("});").unwrap_or(body.len().min(400));
            assert!(
                !body[..end].contains("take_flush_image"),
                "take_flush_image must run under GuestLock"
            );
            rest = &rest[at + 1..];
        }
        assert!(src.contains("let flush = crate::raynu_f::nvram::take_flush_image"));
        assert!(src.contains("let slot = slot::current();"));
    }

    fn push_node(out: &mut Vec<u8>, typ: u8, sub: u8, payload: &[u8]) {
        let len = (4 + payload.len()) as u16;
        out.push(typ);
        out.push(sub);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(payload);
    }

    fn utf16_bytes(s: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        for &b in s {
            v.push(b);
            v.push(0);
        }
        v.extend_from_slice(&[0, 0]);
        v
    }

    #[test]
    fn load_option_joins_filepath_nodes() {
        let mut nodes = Vec::new();
        push_node(&mut nodes, 4, 1, &[0u8; 20]);
        push_node(&mut nodes, 4, 4, &utf16_bytes(b"\\EFI\\Microsoft\\Boot"));
        push_node(&mut nodes, 4, 4, &utf16_bytes(b"bootmgfw.efi"));
        push_node(&mut nodes, 0x7f, 0xff, &[]);
        let mut img = vec![0u8; 6];
        img[0..4].copy_from_slice(&LOAD_OPTION_ACTIVE.to_le_bytes());
        img[4..6].copy_from_slice(&(nodes.len() as u16).to_le_bytes());
        img.extend_from_slice(&[0, 0]);
        img.extend_from_slice(&nodes);
        let mut path = [0u8; 64];
        let (_, n) = decode_load_option(&img, &mut path).unwrap();
        assert_eq!(&path[..n], b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi");
        let mut short = [0u8; 8];
        assert!(decode_load_option(&img, &mut short).is_none());
    }

    #[test]
    fn boot_diag_records_absent_decode_inactive_fatmiss_and_selected() {
        let mut st = NvramStore::new();
        let mut opt = [0u8; 256];
        let n = encode_load_option(b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi", &mut opt).unwrap();
        opt[0..4].copy_from_slice(&0u32.to_le_bytes());
        set_var(&mut st, "Boot0000", &opt[..n]);
        set_var(&mut st, "Boot0003", b"short");
        let n = encode_load_option(b"\\EFI\\ubuntu\\grubx64.efi", &mut opt).unwrap();
        set_var(&mut st, "Boot0002", &opt[..n]);
        let n = encode_load_option(b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi", &mut opt).unwrap();
        set_var(&mut st, "Boot0001", &opt[..n]);
        set_var(&mut st, "BootOrder", &[0, 0, 3, 0, 2, 0, 4, 0, 1, 0]);
        set_var(&mut st, "BootNext", &9u16.to_le_bytes());
        let mut path = [0u8; 80];
        let (res, diag) = resolve_boot_target_diag(
            &mut st,
            |p| p == b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi",
            &mut path,
        );
        assert_eq!(diag.boot_next, Some(9));
        assert_eq!(diag.tries[0].status, BootEntryStatus::Absent);
        assert_eq!(diag.order_len, 5);
        assert_eq!(&diag.order[..5], &[0, 3, 2, 4, 1]);
        assert_eq!(diag.tries[1].status, BootEntryStatus::Inactive { attrs: 0 });
        assert!(matches!(
            diag.tries[2].status,
            BootEntryStatus::DecodeErr { .. }
        ));
        assert_eq!(diag.tries[3].status, BootEntryStatus::FatMiss);
        assert_eq!(&diag.miss_path[..diag.miss_len], b"\\EFI\\ubuntu\\grubx64.efi");
        assert_eq!(diag.tries[4].status, BootEntryStatus::Absent);
        assert_eq!(diag.tries[5].status, BootEntryStatus::Selected);
        assert_eq!(res.boot_num, Some(1));

        let mut st = NvramStore::new();
        let mut long = [b'A'; 90];
        long[0] = b'\\';
        let n = encode_load_option(&long, &mut opt).unwrap();
        set_var(&mut st, "Boot0001", &opt[..n]);
        set_var(&mut st, "BootNext", &1u16.to_le_bytes());
        let mut short = [0u8; 80];
        let (res, diag) = resolve_boot_target_diag(&mut st, |_| true, &mut short);
        assert_eq!(res.path_len, 0);
        assert!(matches!(
            diag.tries[0].status,
            BootEntryStatus::DecodeErr { .. }
        ));

        let mut st = NvramStore::new();
        let n = encode_load_option(b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi", &mut opt).unwrap();
        set_var(&mut st, "Boot0001", &opt[..n]);
        set_var(&mut st, "BootNext", &1u16.to_le_bytes());
        let (res, diag) = resolve_boot_target_diag(&mut st, |_| true, &mut path);
        assert_eq!(res.boot_num, Some(1));
        assert_eq!(diag.tries[0].status, BootEntryStatus::Selected);
    }

    #[test]
    fn fatmiss_overwrites_inactive_miss_path() {
        let mut st = NvramStore::new();
        let mut opt = [0u8; 256];
        let n = encode_load_option(b"\\EFI\\Microsoft\\Boot\\bootmgfw.efi", &mut opt).unwrap();
        opt[0..4].copy_from_slice(&0u32.to_le_bytes());
        set_var(&mut st, "Boot0000", &opt[..n]);
        let n = encode_load_option(b"\\EFI\\ubuntu\\grubx64.efi", &mut opt).unwrap();
        set_var(&mut st, "Boot0001", &opt[..n]);
        set_var(&mut st, "BootOrder", &[0, 0, 1, 0]);
        let mut path = [0u8; 80];
        let (res, diag) = resolve_boot_target_diag(&mut st, |_| false, &mut path);
        assert_eq!(res.boot_num, None);
        assert_eq!(diag.tries[0].status, BootEntryStatus::Inactive { attrs: 0 });
        assert_eq!(diag.tries[1].status, BootEntryStatus::FatMiss);
        assert_eq!(&diag.miss_path[..diag.miss_len], b"\\EFI\\ubuntu\\grubx64.efi");
    }

    #[test]
    fn unterminated_description_is_rejected() {
        let mut img = [0u8; 16];
        img[0..4].copy_from_slice(&LOAD_OPTION_ACTIVE.to_le_bytes());
        img[4..6].copy_from_slice(&4u16.to_le_bytes());
        img[6] = b'A';
        img[7] = 0;
        let mut path = [0u8; 8];
        assert!(decode_load_option(&img, &mut path).is_none());
    }
}
