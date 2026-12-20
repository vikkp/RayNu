//! Persistent 64 KiB RayNu-F NVRAM (`RAYNUVAR` v1). Outside Proven Core.
//!
//! The active image lives in a `PerGuestCell` on UEFI, not in `FirmwareState`.
//! Host tests keep one store per thread so parallel `cargo test` stays isolated.
//! Volatile variables stay in this RAM store. `EFI_VARIABLE_NON_VOLATILE`
//! marks the slot dirty; the service path serializes and writes the pool
//! after dropping `GuestLock`.

use super::memory::{
    EFI_BUFFER_TOO_SMALL, EFI_INVALID_PARAMETER, EFI_NOT_FOUND, EFI_OUT_OF_RESOURCES, EFI_SUCCESS,
};

pub const RAYNUVAR: &[u8; 8] = b"RAYNUVAR";
pub const RAYNUVAR_VERSION: u32 = 1;
pub const NVRAM_IMAGE_BYTES: usize = 64 * 1024;
pub const NVRAM_HEADER_BYTES: usize = 36;
pub const NAME_MAX: usize = 64;
pub const DATA_MAX: usize = 2048;
pub const SLOT_CAP: usize = 24;
pub const POOL_SLOTS: usize = 16;

pub const ATTR_NV: u32 = 0x1;
pub const ATTR_BS: u32 = 0x2;
pub const ATTR_RT: u32 = 0x4;
pub const ATTR_APPEND: u32 = 0x40;
const ATTR_KNOWN: u32 = ATTR_NV | ATTR_BS | ATTR_RT | 0x8 | 0x10 | 0x20 | ATTR_APPEND;

/// Castagnoli CRC32C (reflected poly `0x82F63B78`).
pub fn crc32c(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0x82F6_3B78 & mask);
        }
    }
    !crc
}

#[derive(Clone, Copy)]
struct Var {
    used: bool,
    guid: [u8; 16],
    name: [u16; NAME_MAX],
    name_len: u8,
    attrs: u32,
    len: u16,
    data: [u8; DATA_MAX],
}

const EMPTY: Var = Var {
    used: false,
    guid: [0; 16],
    name: [0; NAME_MAX],
    name_len: 0,
    attrs: 0,
    len: 0,
    data: [0; DATA_MAX],
};

/// One guest's variable store. Serialized size is [`NVRAM_IMAGE_BYTES`].
#[derive(Clone, Copy)]
pub struct NvramStore {
    pub owner: u64,
    pub gen: u64,
    pub dirty_nv: bool,
    slots: [Var; SLOT_CAP],
}

impl NvramStore {
    pub const fn new() -> Self {
        Self {
            owner: 0,
            gen: 1,
            dirty_nv: false,
            slots: [EMPTY; SLOT_CAP],
        }
    }

    pub fn reset(&mut self, owner: u64) {
        *self = Self::new();
        self.owner = owner;
    }

    pub fn get(&self, guid: &[u8; 16], name: &[u16]) -> Option<(u32, &[u8])> {
        self.find(guid, name).map(|s| (s.attrs, &s.data[..s.len as usize]))
    }

    pub fn set(&mut self, guid: [u8; 16], name: &[u16], attrs: u32, data: &[u8]) -> u64 {
        if name.is_empty() || name.len() > NAME_MAX {
            return EFI_INVALID_PARAMETER;
        }
        if data.is_empty() {
            return match self.find_index(&guid, name) {
                Some(i) => {
                    let nv = self.slots[i].attrs & ATTR_NV != 0;
                    self.slots[i] = EMPTY;
                    if nv {
                        self.dirty_nv = true;
                        self.gen = self.gen.wrapping_add(1);
                    }
                    EFI_SUCCESS
                }
                None => EFI_NOT_FOUND,
            };
        }
        if attrs == 0 || attrs & !ATTR_KNOWN != 0 || attrs & ATTR_BS == 0 {
            return EFI_INVALID_PARAMETER;
        }
        if attrs & ATTR_RT != 0 && attrs & ATTR_BS == 0 {
            return EFI_INVALID_PARAMETER;
        }
        let append = attrs & ATTR_APPEND != 0;
        let stored = attrs & !ATTR_APPEND;
        if let Some(i) = self.find_index(&guid, name) {
            let slot = &mut self.slots[i];
            if slot.attrs != stored {
                return EFI_INVALID_PARAMETER;
            }
            if append {
                let end = slot.len as usize + data.len();
                if end > DATA_MAX {
                    return EFI_OUT_OF_RESOURCES;
                }
                slot.data[slot.len as usize..end].copy_from_slice(data);
                slot.len = end as u16;
            } else if data.len() > DATA_MAX {
                return EFI_OUT_OF_RESOURCES;
            } else {
                slot.data[..data.len()].copy_from_slice(data);
                slot.len = data.len() as u16;
            }
            if stored & ATTR_NV != 0 {
                self.dirty_nv = true;
                self.gen = self.gen.wrapping_add(1);
            }
            return EFI_SUCCESS;
        }
        if append {
            return EFI_NOT_FOUND;
        }
        if data.len() > DATA_MAX {
            return EFI_OUT_OF_RESOURCES;
        }
        let Some(i) = self.slots.iter().position(|s| !s.used) else {
            return EFI_OUT_OF_RESOURCES;
        };
        let mut slot = EMPTY;
        slot.used = true;
        slot.guid = guid;
        slot.name[..name.len()].copy_from_slice(name);
        slot.name_len = name.len() as u8;
        slot.attrs = stored;
        slot.len = data.len() as u16;
        slot.data[..data.len()].copy_from_slice(data);
        self.slots[i] = slot;
        if stored & ATTR_NV != 0 {
            self.dirty_nv = true;
            self.gen = self.gen.wrapping_add(1);
        }
        if self.encoded_len() > NVRAM_IMAGE_BYTES {
            self.slots[i] = EMPTY;
            return EFI_OUT_OF_RESOURCES;
        }
        EFI_SUCCESS
    }

    /// UEFI 2.10 `GetNextVariableName`.
    /// Empty name → first. Unknown `(name, guid)` → `Err`. End → `Ok(None)`.
    pub fn next(&self, guid: &[u8; 16], name: &[u16]) -> Result<Option<([u8; 16], [u16; NAME_MAX], usize)>, ()> {
        if name.len() > NAME_MAX {
            return Err(());
        }
        let start = if name.is_empty() {
            0
        } else {
            match self.find_index(guid, name) {
                Some(i) => i + 1,
                None => return Err(()),
            }
        };
        for s in self.slots[start..].iter().filter(|s| s.used) {
            let mut out = [0u16; NAME_MAX];
            let n = s.name_len as usize;
            out[..n].copy_from_slice(&s.name[..n]);
            return Ok(Some((s.guid, out, n)));
        }
        Ok(None)
    }

    pub fn query(&self, attrs: u32) -> Result<(u64, u64, u64), u64> {
        if attrs == 0 || attrs & !ATTR_KNOWN != 0 || attrs & ATTR_BS == 0 {
            return Err(EFI_INVALID_PARAMETER);
        }
        let used = self.encoded_len().saturating_sub(NVRAM_HEADER_BYTES) as u64;
        let cap = (NVRAM_IMAGE_BYTES - NVRAM_HEADER_BYTES) as u64;
        Ok((cap, cap.saturating_sub(used), DATA_MAX as u64))
    }

    fn encoded_len(&self) -> usize {
        let mut n = NVRAM_HEADER_BYTES;
        for s in self.slots.iter().filter(|s| s.used) {
            n += 16 + 2 + 4 + 4 + (s.name_len as usize) * 2 + s.len as usize;
        }
        n
    }

    /// Encode the 64 KiB image. CRC covers header fields with the CRC word
    /// zeroed, then the payload.
    pub fn encode(&self, out: &mut [u8; NVRAM_IMAGE_BYTES]) -> bool {
        out.fill(0);
        out[..8].copy_from_slice(RAYNUVAR);
        out[8..12].copy_from_slice(&RAYNUVAR_VERSION.to_le_bytes());
        out[12..20].copy_from_slice(&self.owner.to_le_bytes());
        out[20..28].copy_from_slice(&self.gen.to_le_bytes());
        let mut p = NVRAM_HEADER_BYTES;
        for s in self.slots.iter().filter(|s| s.used && s.attrs & ATTR_NV != 0) {
            let name_bytes = (s.name_len as usize) * 2;
            let need = 16 + 2 + 4 + 4 + name_bytes + s.len as usize;
            if p + need > NVRAM_IMAGE_BYTES {
                return false;
            }
            out[p..p + 16].copy_from_slice(&s.guid);
            p += 16;
            out[p..p + 2].copy_from_slice(&(s.name_len as u16).to_le_bytes());
            p += 2;
            out[p..p + 4].copy_from_slice(&s.attrs.to_le_bytes());
            p += 4;
            out[p..p + 4].copy_from_slice(&(s.len as u32).to_le_bytes());
            p += 4;
            for i in 0..s.name_len as usize {
                out[p..p + 2].copy_from_slice(&s.name[i].to_le_bytes());
                p += 2;
            }
            let n = s.len as usize;
            out[p..p + n].copy_from_slice(&s.data[..n]);
            p += n;
        }
        let used = (p - NVRAM_HEADER_BYTES) as u32;
        out[28..32].copy_from_slice(&used.to_le_bytes());
        out[32..36].copy_from_slice(&0u32.to_le_bytes());
        // CRC covers the 64 KiB image with the CRC word zeroed.
        let crc = crc32c(out);
        out[32..36].copy_from_slice(&crc.to_le_bytes());
        true
    }

    /// Decode a 64 KiB image. Magic, version, owner, and CRC must match.
    pub fn decode(img: &[u8], owner: u64) -> Option<Self> {
        if img.len() < NVRAM_IMAGE_BYTES || &img[..8] != RAYNUVAR {
            return None;
        }
        let ver = u32::from_le_bytes(img[8..12].try_into().ok()?);
        if ver != RAYNUVAR_VERSION {
            return None;
        }
        let got_owner = u64::from_le_bytes(img[12..20].try_into().ok()?);
        if got_owner != owner {
            return None;
        }
        let stored = u32::from_le_bytes(img[32..36].try_into().ok()?);
        let mut tmp = [0u8; NVRAM_IMAGE_BYTES];
        tmp.copy_from_slice(&img[..NVRAM_IMAGE_BYTES]);
        tmp[32..36].copy_from_slice(&0u32.to_le_bytes());
        if crc32c(&tmp) != stored {
            return None;
        }
        let used = u32::from_le_bytes(img[28..32].try_into().ok()?) as usize;
        if NVRAM_HEADER_BYTES + used > NVRAM_IMAGE_BYTES {
            return None;
        }
        let mut st = Self::new();
        st.owner = owner;
        st.gen = u64::from_le_bytes(img[20..28].try_into().ok()?);
        let mut p = NVRAM_HEADER_BYTES;
        let end = NVRAM_HEADER_BYTES + used;
        let mut n = 0usize;
        while p < end {
            if p + 26 > end || n >= SLOT_CAP {
                return None;
            }
            let mut guid = [0u8; 16];
            guid.copy_from_slice(&img[p..p + 16]);
            p += 16;
            let name_len = u16::from_le_bytes(img[p..p + 2].try_into().ok()?) as usize;
            p += 2;
            let attrs = u32::from_le_bytes(img[p..p + 4].try_into().ok()?);
            p += 4;
            let data_len = u32::from_le_bytes(img[p..p + 4].try_into().ok()?) as usize;
            p += 4;
            if name_len == 0 || name_len > NAME_MAX || data_len > DATA_MAX {
                return None;
            }
            if p + name_len * 2 + data_len > end {
                return None;
            }
            let mut slot = EMPTY;
            slot.used = true;
            slot.guid = guid;
            slot.attrs = attrs;
            slot.name_len = name_len as u8;
            slot.len = data_len as u16;
            for i in 0..name_len {
                slot.name[i] = u16::from_le_bytes(img[p..p + 2].try_into().ok()?);
                p += 2;
            }
            slot.data[..data_len].copy_from_slice(&img[p..p + data_len]);
            p += data_len;
            st.slots[n] = slot;
            n += 1;
        }
        Some(st)
    }

    fn find(&self, guid: &[u8; 16], name: &[u16]) -> Option<&Var> {
        self.find_index(guid, name).map(|i| &self.slots[i])
    }

    fn find_index(&self, guid: &[u8; 16], name: &[u16]) -> Option<usize> {
        self.slots.iter().position(|s| {
            s.used && s.guid == *guid && s.name_len as usize == name.len() && s.name[..name.len()] == *name
        })
    }
}

/// Pool index for a guest disk offset. Stable and inside `0..16`.
pub fn pool_index(owner_disk_off: u64) -> usize {
    ((owner_disk_off / (1024 * 1024)) as usize) % POOL_SLOTS
}

#[cfg(test)]
std::thread_local! {
    static HOST: core::cell::RefCell<NvramStore> = const { core::cell::RefCell::new(NvramStore::new()) };
}

#[cfg(not(test))]
static NVRAM: crate::guest::slot::PerGuestCell<NvramStore> =
    crate::guest::slot::PerGuestCell::new([NvramStore::new(); crate::guest::slot::MAX_GUESTS]);

/// Run `f` on the current guest's store.
pub fn with_store<R>(f: impl FnOnce(&mut NvramStore) -> R) -> R {
    #[cfg(test)]
    {
        HOST.with(|c| f(&mut c.borrow_mut()))
    }
    #[cfg(not(test))]
    {
        // SAFETY: current slot; the service exit holds the guest stopped.
        f(unsafe { &mut *NVRAM.p() })
    }
}

pub fn reset_host_store() {
    #[cfg(test)]
    HOST.with(|c| *c.borrow_mut() = NvramStore::new());
}

/// Load `owner`'s 64 KiB slot. A missing pool or a bad image starts empty.
pub fn load_owner(owner: u64) {
    let mut img = [0u8; NVRAM_IMAGE_BYTES];
    let idx = pool_index(owner);
    let ok = crate::mgmt::disk_store::nvram_read_slot(idx, &mut img);
    with_store(|st| {
        if ok {
            if let Some(decoded) = NvramStore::decode(&img, owner) {
                *st = decoded;
                st.dirty_nv = false;
                return;
            }
        }
        st.reset(owner);
    });
}

/// Serialize the current store into `out` when a non-volatile write is pending.
pub fn take_flush_image(out: &mut [u8; NVRAM_IMAGE_BYTES]) -> Option<(u64, usize)> {
    with_store(|st| {
        if !st.dirty_nv {
            return None;
        }
        if !st.encode(out) {
            return None;
        }
        st.dirty_nv = false;
        Some((st.gen, pool_index(st.owner)))
    })
}

pub fn write_slot_image(idx: usize, img: &[u8; NVRAM_IMAGE_BYTES]) -> bool {
    crate::mgmt::disk_store::nvram_write_slot(idx, img)
}

// Silence unused import when only status constants are referenced by callers.
const _: u64 = EFI_BUFFER_TOO_SMALL;

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(s: &str) -> ([u16; NAME_MAX], usize) {
        let mut n = [0u16; NAME_MAX];
        let mut i = 0;
        for c in s.encode_utf16() {
            n[i] = c;
            i += 1;
        }
        (n, i)
    }

    #[test]
    fn raynuvar_roundtrip_and_crc_tamper() {
        let mut st = NvramStore::new();
        st.owner = 0x2000_0000;
        let (name, n) = utf16("Boot0001");
        let guid = [0x61u8; 16];
        assert_eq!(st.set(guid, &name[..n], ATTR_NV | ATTR_BS | ATTR_RT, b"loader"), EFI_SUCCESS);
        let mut img = [0u8; NVRAM_IMAGE_BYTES];
        assert!(st.encode(&mut img));
        let back = NvramStore::decode(&img, 0x2000_0000).unwrap();
        let (attrs, data) = back.get(&guid, &name[..n]).unwrap();
        assert_eq!(attrs, ATTR_NV | ATTR_BS | ATTR_RT);
        assert_eq!(data, b"loader");
        img[40] ^= 1;
        assert!(NvramStore::decode(&img, 0x2000_0000).is_none());
        assert!(NvramStore::decode(&img, 1).is_none());
    }

    #[test]
    fn set_get_append_delete_and_next() {
        let mut st = NvramStore::new();
        let g = [7u8; 16];
        let (a, an) = utf16("Boot0001");
        let (b, bn) = utf16("BootOrder");
        assert_eq!(st.set(g, &a[..an], ATTR_NV | ATTR_BS | ATTR_RT, b"aa"), EFI_SUCCESS);
        assert_eq!(st.set(g, &a[..an], ATTR_NV | ATTR_BS | ATTR_RT | ATTR_APPEND, b"bb"), EFI_SUCCESS);
        assert_eq!(st.get(&g, &a[..an]).unwrap().1, b"aabb");
        assert_eq!(st.set(g, &b[..bn], ATTR_NV | ATTR_BS | ATTR_RT, b"\x01\x00"), EFI_SUCCESS);
        let first = st.next(&[0; 16], &[]).unwrap().unwrap();
        assert_eq!(first.2, an);
        let second = st.next(&first.0, &first.1[..first.2]).unwrap().unwrap();
        assert_eq!(&second.1[..second.2], &b[..bn]);
        assert!(st.next(&second.0, &second.1[..second.2]).unwrap().is_none());
        assert!(st.next(&g, &utf16("Missing").0[..7]).is_err());
        assert_eq!(st.set(g, &a[..an], ATTR_NV | ATTR_BS | ATTR_RT, b""), EFI_SUCCESS);
        assert!(st.get(&g, &a[..an]).is_none());
    }

    #[test]
    fn boot_variables_survive_simulated_reboot() {
        let owner = 8u64 << 30;
        let mut st = NvramStore::new();
        st.owner = owner;
        let g = [0x8bu8; 16];
        let (n1, l1) = utf16("Boot0001");
        let (ord, lo) = utf16("BootOrder");
        assert_eq!(st.set(g, &n1[..l1], ATTR_NV | ATTR_BS | ATTR_RT, b"WinBoot"), EFI_SUCCESS);
        assert_eq!(st.set(g, &ord[..lo], ATTR_NV | ATTR_BS | ATTR_RT, &[1, 0]), EFI_SUCCESS);
        let mut img = [0u8; NVRAM_IMAGE_BYTES];
        assert!(st.encode(&mut img));
        let reboot = NvramStore::decode(&img, owner).unwrap();
        assert_eq!(reboot.get(&g, &n1[..l1]).unwrap().1, b"WinBoot");
        assert_eq!(reboot.get(&g, &ord[..lo]).unwrap().1, &[1, 0]);
    }

    #[test]
    fn firmware_state_size_stays_put() {
        let n = core::mem::size_of::<crate::raynu_f::FirmwareState>();
        assert!(n > 4 * 4096);
        assert!(n < 128 * 1024);
        assert!(core::mem::size_of::<NvramStore>() > NVRAM_IMAGE_BYTES / 2);
    }
}
