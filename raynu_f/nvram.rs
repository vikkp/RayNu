//! Persistent 64 KiB RayNu-F NVRAM (`RAYNUVAR` v1). Outside Proven Core.
//!
//! The active image lives in a `PerGuestCell` on UEFI, not in `FirmwareState`.
//! Host tests keep one store per thread so parallel `cargo test` stays isolated.
//! Volatile variables stay in this RAM store. `EFI_VARIABLE_NON_VOLATILE`
//! marks the slot dirty; the service path serializes and writes the pool
//! after dropping `GuestLock`. Diskless boots (`owner == 0`) stay volatile.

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
    crc32c_finish(crc32c_update(0xFFFF_FFFF, data))
}

/// Continue a reflected CRC32C. `crc` is the uninverted running state.
pub fn crc32c_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0x82F6_3B78 & mask);
        }
    }
    crc
}

pub fn crc32c_finish(crc: u32) -> u32 {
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
    /// Pool index when this store is backed by `NVRAM_POOL`. `None` is volatile.
    pub pool_slot: Option<usize>,
    slots: [Var; SLOT_CAP],
}

impl NvramStore {
    pub const fn new() -> Self {
        Self {
            owner: 0,
            gen: 1,
            dirty_nv: false,
            pool_slot: None,
            slots: [EMPTY; SLOT_CAP],
        }
    }

    pub fn reset(&mut self, owner: u64) {
        *self = Self::new();
        self.owner = owner;
    }

    /// Occupied variable slots. Read-only; no disk I/O.
    pub fn var_count(&self) -> usize {
        self.slots.iter().filter(|s| s.used).count()
    }

    pub fn get(&self, guid: &[u8; 16], name: &[u16], post_ebs: bool) -> Option<(u32, &[u8])> {
        let s = self.find(guid, name)?;
        if post_ebs && s.attrs & ATTR_RT == 0 {
            return None;
        }
        Some((s.attrs, &s.data[..s.len as usize]))
    }

    pub fn set(&mut self, guid: [u8; 16], name: &[u16], attrs: u32, data: &[u8], post_ebs: bool) -> u64 {
        if name.is_empty() || name.len() >= NAME_MAX {
            return EFI_INVALID_PARAMETER;
        }
        if post_ebs && attrs & ATTR_RT == 0 && !data.is_empty() {
            return EFI_INVALID_PARAMETER;
        }
        // UEFI 2.10 §8.2: APPEND with DataSize 0 does not delete the variable.
        if data.is_empty() && attrs & ATTR_APPEND != 0 {
            if attrs & !ATTR_KNOWN != 0 {
                return EFI_INVALID_PARAMETER;
            }
            if let Some(i) = self.find_index(&guid, name) {
                if post_ebs && self.slots[i].attrs & ATTR_RT == 0 {
                    return EFI_NOT_FOUND;
                }
            }
            return EFI_SUCCESS;
        }
        if data.is_empty() {
            return match self.find_index(&guid, name) {
                Some(i) => {
                    if post_ebs && self.slots[i].attrs & ATTR_RT == 0 {
                        return EFI_NOT_FOUND;
                    }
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
        if post_ebs && attrs & ATTR_RT == 0 {
            return EFI_INVALID_PARAMETER;
        }
        let append = attrs & ATTR_APPEND != 0;
        let stored = attrs & !ATTR_APPEND;
        if let Some(i) = self.find_index(&guid, name) {
            if post_ebs && self.slots[i].attrs & ATTR_RT == 0 {
                return EFI_NOT_FOUND;
            }
            if self.slots[i].attrs != stored {
                return EFI_INVALID_PARAMETER;
            }
            let new_len = if append {
                self.slots[i].len as usize + data.len()
            } else {
                data.len()
            };
            if new_len > DATA_MAX {
                return EFI_OUT_OF_RESOURCES;
            }
            if stored & ATTR_NV != 0 && !self.nv_fits_replace(i, new_len) {
                return EFI_OUT_OF_RESOURCES;
            }
            let slot = &mut self.slots[i];
            if append {
                let end = slot.len as usize + data.len();
                slot.data[slot.len as usize..end].copy_from_slice(data);
                slot.len = end as u16;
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
        if stored & ATTR_NV != 0 && !self.nv_fits_new(name.len(), data.len()) {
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
        EFI_SUCCESS
    }

    /// UEFI 2.10 `GetNextVariableName`.
    /// Empty name → first. Unknown `(name, guid)` → `Err`. End → `Ok(None)`.
    pub fn next(
        &self,
        guid: &[u8; 16],
        name: &[u16],
        post_ebs: bool,
    ) -> Result<Option<([u8; 16], [u16; NAME_MAX], usize)>, ()> {
        if name.len() >= NAME_MAX {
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
            if post_ebs && s.attrs & ATTR_RT == 0 {
                continue;
            }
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
        let used = self.encoded_nv_len().saturating_sub(NVRAM_HEADER_BYTES) as u64;
        let cap = (NVRAM_IMAGE_BYTES - NVRAM_HEADER_BYTES) as u64;
        Ok((cap, cap.saturating_sub(used), DATA_MAX as u64))
    }

    fn encoded_nv_len(&self) -> usize {
        let mut n = NVRAM_HEADER_BYTES;
        for s in self.slots.iter().filter(|s| s.used && s.attrs & ATTR_NV != 0) {
            n += 16 + 2 + 4 + 4 + (s.name_len as usize) * 2 + s.len as usize;
        }
        n
    }

    fn nv_fits_new(&self, name_len: usize, data_len: usize) -> bool {
        self.encoded_nv_len() + 16 + 2 + 4 + 4 + name_len * 2 + data_len <= NVRAM_IMAGE_BYTES
    }

    fn nv_fits_replace(&self, idx: usize, new_len: usize) -> bool {
        let old = self.slots[idx].len as usize;
        let base = self.encoded_nv_len().saturating_sub(old);
        base + new_len <= NVRAM_IMAGE_BYTES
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
        let crc = crc32c(out);
        out[32..36].copy_from_slice(&crc.to_le_bytes());
        true
    }

    /// Decode a 64 KiB image into `dst`. Magic, version, owner, and CRC must match.
    pub fn decode_into(dst: &mut Self, img: &[u8], owner: u64) -> bool {
        if img.len() < NVRAM_IMAGE_BYTES || &img[..8] != RAYNUVAR {
            return false;
        }
        let Ok(ver_bytes) = img[8..12].try_into() else {
            return false;
        };
        if u32::from_le_bytes(ver_bytes) != RAYNUVAR_VERSION {
            return false;
        }
        let Ok(owner_bytes) = img[12..20].try_into() else {
            return false;
        };
        if u64::from_le_bytes(owner_bytes) != owner {
            return false;
        }
        let Ok(crc_bytes) = img[32..36].try_into() else {
            return false;
        };
        let stored = u32::from_le_bytes(crc_bytes);
        let mut crc = crc32c_update(0xFFFF_FFFF, &img[..32]);
        crc = crc32c_update(crc, &[0u8; 4]);
        crc = crc32c_update(crc, &img[36..NVRAM_IMAGE_BYTES]);
        if crc32c_finish(crc) != stored {
            return false;
        }
        let Ok(used_bytes) = img[28..32].try_into() else {
            return false;
        };
        let used = u32::from_le_bytes(used_bytes) as usize;
        if NVRAM_HEADER_BYTES + used > NVRAM_IMAGE_BYTES {
            return false;
        }
        let Ok(gen_bytes) = img[20..28].try_into() else {
            return false;
        };
        dst.reset(owner);
        dst.gen = u64::from_le_bytes(gen_bytes);
        let mut p = NVRAM_HEADER_BYTES;
        let end = NVRAM_HEADER_BYTES + used;
        let mut n = 0usize;
        while p < end {
            if p + 26 > end || n >= SLOT_CAP {
                return false;
            }
            let mut guid = [0u8; 16];
            guid.copy_from_slice(&img[p..p + 16]);
            p += 16;
            let Ok(nl) = img[p..p + 2].try_into() else {
                return false;
            };
            let name_len = u16::from_le_bytes(nl) as usize;
            p += 2;
            let Ok(ab) = img[p..p + 4].try_into() else {
                return false;
            };
            let attrs = u32::from_le_bytes(ab);
            p += 4;
            let Ok(dl) = img[p..p + 4].try_into() else {
                return false;
            };
            let data_len = u32::from_le_bytes(dl) as usize;
            p += 4;
            if name_len == 0 || name_len >= NAME_MAX || data_len > DATA_MAX {
                return false;
            }
            if p + name_len * 2 + data_len > end {
                return false;
            }
            let mut slot = EMPTY;
            slot.used = true;
            slot.guid = guid;
            slot.attrs = attrs;
            slot.name_len = name_len as u8;
            slot.len = data_len as u16;
            for i in 0..name_len {
                let Ok(ch) = img[p..p + 2].try_into() else {
                    return false;
                };
                slot.name[i] = u16::from_le_bytes(ch);
                p += 2;
            }
            slot.data[..data_len].copy_from_slice(&img[p..p + data_len]);
            p += data_len;
            dst.slots[n] = slot;
            n += 1;
        }
        true
    }

    /// Decode a 64 KiB image. Magic, version, owner, and CRC must match.
    pub fn decode(img: &[u8], owner: u64) -> Option<Self> {
        let mut st = Self::new();
        if Self::decode_into(&mut st, img, owner) {
            Some(st)
        } else {
            None
        }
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

/// Choose a pool slot for `owner` by scanning the 16 headers.
/// Matching `RAYNUVAR` owner wins; otherwise the first unowned header.
pub fn scan_pool_slot(owner: u64) -> Option<usize> {
    if owner == 0 {
        return None;
    }
    let mut empty = None;
    for idx in 0..POOL_SLOTS {
        let mut hdr = [0u8; 512];
        if !crate::mgmt::disk_store::nvram_read_slot_header(idx, &mut hdr) {
            continue;
        }
        if &hdr[..8] == RAYNUVAR {
            let ver = u32::from_le_bytes(hdr[8..12].try_into().unwrap_or([0; 4]));
            let got = u64::from_le_bytes(hdr[12..20].try_into().unwrap_or([0; 8]));
            if ver == RAYNUVAR_VERSION && got == owner {
                return Some(idx);
            }
        } else if empty.is_none() {
            empty = Some(idx);
        }
    }
    empty
}

#[cfg(test)]
std::thread_local! {
    static HOST: core::cell::RefCell<NvramStore> = const { core::cell::RefCell::new(NvramStore::new()) };
}

#[cfg(not(test))]
static NVRAM: crate::guest::slot::PerGuestCell<NvramStore> =
    crate::guest::slot::PerGuestCell::new([NvramStore::new(); crate::guest::slot::MAX_GUESTS]);

static LAST_FLUSHED_GEN: [core::sync::atomic::AtomicU64; crate::guest::slot::MAX_GUESTS] = [
    core::sync::atomic::AtomicU64::new(0),
    core::sync::atomic::AtomicU64::new(0),
    core::sync::atomic::AtomicU64::new(0),
    core::sync::atomic::AtomicU64::new(0),
];

/// Serializes one guest's NVRAM image write. Taken outside GuestLock and
/// outside PercLock. PercLock is acquired later, one sector at a time.
static NVRAM_WRITE_LOCK: [core::sync::atomic::AtomicBool; crate::guest::slot::MAX_GUESTS] = [
    core::sync::atomic::AtomicBool::new(false),
    core::sync::atomic::AtomicBool::new(false),
    core::sync::atomic::AtomicBool::new(false),
    core::sync::atomic::AtomicBool::new(false),
];

struct NvramWriteGuard {
    slot: usize,
}

impl NvramWriteGuard {
    fn acquire(slot: usize) -> Self {
        while NVRAM_WRITE_LOCK[slot]
            .compare_exchange(
                false,
                true,
                core::sync::atomic::Ordering::Acquire,
                core::sync::atomic::Ordering::Relaxed,
            )
            .is_err()
        {
            core::hint::spin_loop();
        }
        Self { slot }
    }
}

impl Drop for NvramWriteGuard {
    fn drop(&mut self) {
        NVRAM_WRITE_LOCK[self.slot].store(false, core::sync::atomic::Ordering::Release);
    }
}

fn owner_key(off: u64) -> u64 {
    if off == 0 {
        1
    } else {
        off
    }
}

/// Disk identity for NVRAM and the SMBIOS Type 1 UUID.
/// The 8 GiB PERC window uses key `1`. A diskless boot returns `0`.
pub fn active_disk_owner_key() -> u64 {
    if let Some(off) = crate::devices::guest_virtio_blk::perc_span_off() {
        return owner_key(off);
    }
    if let Some((off, _)) = crate::mgmt::perc_boot_choice::armed_tail() {
        return owner_key(off);
    }
    if crate::mgmt::megaraid::perc_image_boot_latched() {
        match crate::mgmt::perc_boot_choice::perc_spa_choice() {
            crate::mgmt::perc_boot_choice::PercSpaChoice::BootInstalled
            | crate::mgmt::perc_boot_choice::PercSpaChoice::CleanReinstall => return 1,
            _ => {}
        }
    }
    0
}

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
    {
        HOST.with(|c| *c.borrow_mut() = NvramStore::new());
        for g in LAST_FLUSHED_GEN.iter() {
            g.store(0, core::sync::atomic::Ordering::Release);
        }
    }
}

/// Scan and read `owner`'s pool image. Does not touch the per-guest store.
/// Call with `GuestLock` released. Diskless boots return `(None, false)`.
pub fn fetch_owner_image(owner: u64, img: &mut [u8; NVRAM_IMAGE_BYTES]) -> (Option<usize>, bool) {
    if owner == 0 {
        return (None, false);
    }
    let pool_slot = scan_pool_slot(owner);
    let ok = pool_slot
        .map(|idx| crate::mgmt::disk_store::nvram_read_slot(idx, img))
        .unwrap_or(false);
    (pool_slot, ok)
}

/// Last `install_owner_image` outcome. Read-only COM2 provenance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NvramLoadDiag {
    pub owner: u64,
    pub pool_slot: Option<usize>,
    pub nv_ok: bool,
    pub decoded: bool,
    pub hdr_magic_ok: bool,
    pub hdr_owner: u64,
    pub vars: usize,
    pub gen: u64,
}

impl NvramLoadDiag {
    pub const fn empty() -> Self {
        Self {
            owner: 0,
            pool_slot: None,
            nv_ok: false,
            decoded: false,
            hdr_magic_ok: false,
            hdr_owner: 0,
            vars: 0,
            gen: 0,
        }
    }
}

static mut LOAD_DIAG: NvramLoadDiag = NvramLoadDiag::empty();

/// Last recorded NVRAM load. No disk I/O.
pub fn load_diag() -> NvramLoadDiag {
    // SAFETY: boot and host tests read this after install_owner_image returns.
    unsafe { LOAD_DIAG }
}

/// Install a fetched image into the current guest store. Call under `GuestLock`.
pub fn install_owner_image(
    guest_slot: usize,
    owner: u64,
    pool_slot: Option<usize>,
    ok: bool,
    img: &[u8; NVRAM_IMAGE_BYTES],
) {
    let guest_slot = guest_slot.min(crate::guest::slot::MAX_GUESTS - 1);
    let hdr_magic_ok = &img[..8] == RAYNUVAR;
    let hdr_owner = if ok {
        u64::from_le_bytes(img[12..20].try_into().unwrap_or([0; 8]))
    } else {
        0
    };
    with_store(|st| {
        let decoded = owner != 0 && ok && NvramStore::decode_into(st, img, owner);
        if decoded {
            st.dirty_nv = false;
            st.pool_slot = pool_slot;
            LAST_FLUSHED_GEN[guest_slot].store(st.gen, core::sync::atomic::Ordering::Release);
        } else {
            st.reset(owner);
            st.pool_slot = if owner == 0 { None } else { pool_slot };
            LAST_FLUSHED_GEN[guest_slot].store(0, core::sync::atomic::Ordering::Release);
        }
        // SAFETY: install runs on the boot CPU under GuestLock.
        unsafe {
            LOAD_DIAG = NvramLoadDiag {
                owner,
                pool_slot,
                nv_ok: ok,
                decoded,
                hdr_magic_ok,
                hdr_owner,
                vars: st.var_count(),
                gen: st.gen,
            };
        }
    });
}

/// Load `owner`'s 64 KiB slot. Host tests use this; launch splits the two halves.
pub fn load_owner(owner: u64) {
    let mut img = [0u8; NVRAM_IMAGE_BYTES];
    let (pool_slot, ok) = fetch_owner_image(owner, &mut img);
    install_owner_image(
        crate::guest::slot::current(),
        owner,
        pool_slot,
        ok,
        &img,
    );
}

/// Serialize the current store into `out` when a non-volatile write is pending.
pub fn take_flush_image(out: &mut [u8; NVRAM_IMAGE_BYTES]) -> Option<(u64, usize)> {
    with_store(|st| {
        if !st.dirty_nv || st.owner == 0 {
            return None;
        }
        let Some(idx) = st.pool_slot else {
            return None;
        };
        if !st.encode(out) {
            return None;
        }
        st.dirty_nv = false;
        Some((st.gen, idx))
    })
}

pub fn write_slot_image(guest_slot: usize, idx: usize, img: &[u8; NVRAM_IMAGE_BYTES]) -> bool {
    let gen = u64::from_le_bytes(img[20..28].try_into().unwrap_or([0; 8]));
    let guest_slot = guest_slot.min(crate::guest::slot::MAX_GUESTS - 1);
    // disk_store::LOCK is released before NVRAM_WRITE_LOCK or PercLock.
    #[cfg(not(test))]
    let Some(lba) = crate::mgmt::disk_store::nvram_slot_lba(idx) else {
        return false;
    };
    let _write = NvramWriteGuard::acquire(guest_slot);
    let last = LAST_FLUSHED_GEN[guest_slot].load(core::sync::atomic::Ordering::Acquire);
    if gen <= last {
        return true;
    }
    #[cfg(test)]
    let wrote = crate::mgmt::disk_store::nvram_write_slot(idx, img);
    #[cfg(not(test))]
    let wrote = {
        let mut ok = true;
        // Payload sectors first. Sector 0 (header, gen, CRC) is written last
        // so an interrupted write cannot publish a new header early.
        let mut sector_i = 1usize;
        while sector_i < 128 {
            let mut sector = [0u8; 512];
            let at = sector_i * 512;
            sector.copy_from_slice(&img[at..at + 512]);
            if !crate::mgmt::megaraid::perc_spare_write_sector(lba + sector_i as u64, &sector) {
                ok = false;
                break;
            }
            sector_i += 1;
        }
        if ok {
            let mut header = [0u8; 512];
            header.copy_from_slice(&img[..512]);
            ok = crate::mgmt::megaraid::perc_spare_write_sector(lba, &header);
        }
        ok
    };
    if !wrote {
        return false;
    }
    LAST_FLUSHED_GEN[guest_slot].store(gen, core::sync::atomic::Ordering::Release);
    true
}

/// Keep the NV image dirty after a failed pool write.
pub fn mark_dirty_nv() {
    with_store(|st| {
        st.dirty_nv = true;
    });
}

#[cfg(test)]
pub fn last_flushed_gen(guest_slot: usize) -> u64 {
    LAST_FLUSHED_GEN[guest_slot.min(crate::guest::slot::MAX_GUESTS - 1)]
        .load(core::sync::atomic::Ordering::Acquire)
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
    #[test]
    fn var_count_and_install_load_diag() {
        let mut st = NvramStore::new();
        assert_eq!(st.var_count(), 0);
        let (name, n) = utf16("Boot0001");
        assert_eq!(
            st.set([0x61; 16], &name[..n], ATTR_NV | ATTR_BS | ATTR_RT, b"x", false),
            EFI_SUCCESS
        );
        assert_eq!(st.var_count(), 1);
        let mut img = [0u8; NVRAM_IMAGE_BYTES];
        st.owner = 0x55;
        assert!(st.encode(&mut img));
        install_owner_image(0, 0x55, Some(2), true, &img);
        let d = load_diag();
        assert_eq!(d.owner, 0x55);
        assert_eq!(d.pool_slot, Some(2));
        assert!(d.nv_ok && d.decoded && d.hdr_magic_ok);
        assert_eq!(d.hdr_owner, 0x55);
        assert_eq!(d.vars, 1);
        img[0] ^= 1;
        install_owner_image(0, 0x55, Some(2), true, &img);
        let d = load_diag();
        assert!(d.nv_ok && !d.decoded && !d.hdr_magic_ok);
        assert_eq!(d.vars, 0);
        reset_host_store();
    }

    fn raynuvar_roundtrip_and_crc_tamper() {
        let mut st = NvramStore::new();
        st.owner = 0x2000_0000;
        let (name, n) = utf16("Boot0001");
        let guid = [0x61u8; 16];
        assert_eq!(st.set(guid, &name[..n], ATTR_NV | ATTR_BS | ATTR_RT, b"loader", false), EFI_SUCCESS);
        let mut img = [0u8; NVRAM_IMAGE_BYTES];
        assert!(st.encode(&mut img));
        let back = NvramStore::decode(&img, 0x2000_0000).unwrap();
        let (attrs, data) = back.get(&guid, &name[..n], false).unwrap();
        assert_eq!(attrs, ATTR_NV | ATTR_BS | ATTR_RT);
        assert_eq!(data, b"loader");
        img[40] ^= 1;
        assert!(NvramStore::decode(&img, 0x2000_0000).is_none());
        assert!(NvramStore::decode(&img, 1).is_none());
        let mut streamed = NvramStore::new();
        img[40] ^= 1;
        assert!(NvramStore::decode_into(&mut streamed, &img, 0x2000_0000));
        assert_eq!(streamed.get(&guid, &name[..n], false).unwrap().1, b"loader");
    }

    #[test]
    fn set_get_append_delete_and_next() {
        let mut st = NvramStore::new();
        let g = [7u8; 16];
        let (a, an) = utf16("Boot0001");
        let (b, bn) = utf16("BootOrder");
        assert_eq!(st.set(g, &a[..an], ATTR_NV | ATTR_BS | ATTR_RT, b"aa", false), EFI_SUCCESS);
        assert_eq!(st.set(g, &a[..an], ATTR_NV | ATTR_BS | ATTR_RT | ATTR_APPEND, b"bb", false), EFI_SUCCESS);
        assert_eq!(st.get(&g, &a[..an], false).unwrap().1, b"aabb");
        assert_eq!(st.set(g, &b[..bn], ATTR_NV | ATTR_BS | ATTR_RT, b"\x01\x00", false), EFI_SUCCESS);
        let first = st.next(&[0; 16], &[], false).unwrap().unwrap();
        assert_eq!(first.2, an);
        let second = st.next(&first.0, &first.1[..first.2], false).unwrap().unwrap();
        assert_eq!(&second.1[..second.2], &b[..bn]);
        assert!(st.next(&second.0, &second.1[..second.2], false).unwrap().is_none());
        assert!(st.next(&g, &utf16("Missing").0[..7], false).is_err());
        assert_eq!(st.set(g, &a[..an], ATTR_NV | ATTR_BS | ATTR_RT, b"", false), EFI_SUCCESS);
        assert!(st.get(&g, &a[..an], false).is_none());
    }

    #[test]
    fn append_with_empty_data_does_not_delete() {
        let mut st = NvramStore::new();
        let g = [9u8; 16];
        let (name, n) = utf16("Boot0001");
        assert_eq!(
            st.set(g, &name[..n], ATTR_NV | ATTR_BS | ATTR_RT, b"keep", false),
            EFI_SUCCESS
        );
        assert_eq!(
            st.set(g, &name[..n], ATTR_NV | ATTR_BS | ATTR_RT | ATTR_APPEND, b"", false),
            EFI_SUCCESS
        );
        assert_eq!(st.get(&g, &name[..n], false).unwrap().1, b"keep");
    }

    #[test]
    fn boot_variables_survive_simulated_reboot() {
        let owner = 8u64 << 30;
        let mut st = NvramStore::new();
        st.owner = owner;
        let g = [0x8bu8; 16];
        let (n1, l1) = utf16("Boot0001");
        let (ord, lo) = utf16("BootOrder");
        assert_eq!(st.set(g, &n1[..l1], ATTR_NV | ATTR_BS | ATTR_RT, b"WinBoot", false), EFI_SUCCESS);
        assert_eq!(st.set(g, &ord[..lo], ATTR_NV | ATTR_BS | ATTR_RT, &[1, 0], false), EFI_SUCCESS);
        let mut img = [0u8; NVRAM_IMAGE_BYTES];
        assert!(st.encode(&mut img));
        let reboot = NvramStore::decode(&img, owner).unwrap();
        assert_eq!(reboot.get(&g, &n1[..l1], false).unwrap().1, b"WinBoot");
        assert_eq!(reboot.get(&g, &ord[..lo], false).unwrap().1, &[1, 0]);
    }

    #[test]
    fn post_ebs_hides_boot_services_only_variables() {
        let mut st = NvramStore::new();
        let g = [3u8; 16];
        let (bs, bsn) = utf16("BootOnly");
        let (rt, rtn) = utf16("Runtime");
        assert_eq!(st.set(g, &bs[..bsn], ATTR_BS, b"bs", false), EFI_SUCCESS);
        assert_eq!(st.set(g, &rt[..rtn], ATTR_BS | ATTR_RT, b"rt", false), EFI_SUCCESS);
        assert!(st.get(&g, &bs[..bsn], true).is_none());
        assert_eq!(st.get(&g, &rt[..rtn], true).unwrap().1, b"rt");
        let first = st.next(&[0; 16], &[], true).unwrap().unwrap();
        assert_eq!(&first.1[..first.2], &rt[..rtn]);
        assert!(st.next(&first.0, &first.1[..first.2], true).unwrap().is_none());
        assert_eq!(st.set(g, &bs[..bsn], ATTR_BS, b"no", true), EFI_INVALID_PARAMETER);
        assert_eq!(st.set(g, &utf16("NewRt").0[..5], ATTR_BS | ATTR_RT, b"ok", true), EFI_SUCCESS);
    }

    #[test]
    fn two_r640_disks_keep_distinct_pool_slots() {
        crate::mgmt::disk_store::reset_nvram_for_test();
        reset_host_store();
        let owner_a = 8192u64 << 20;
        let owner_b = 18432u64 << 20;
        let g = [0x8bu8; 16];
        let (name, n) = utf16("Boot0001");

        load_owner(owner_a);
        with_store(|st| {
            assert!(st.pool_slot.is_some());
            assert_eq!(st.set(g, &name[..n], ATTR_NV | ATTR_BS | ATTR_RT, b"guest-a", false), EFI_SUCCESS);
        });
        let mut img = [0u8; NVRAM_IMAGE_BYTES];
        let (gen_a, idx_a) = take_flush_image(&mut img).unwrap();
        assert!(write_slot_image(0, idx_a, &img));
        let _ = gen_a;

        reset_host_store();
        load_owner(owner_b);
        with_store(|st| {
            assert!(st.pool_slot.is_some());
            assert_ne!(st.pool_slot, Some(idx_a));
            assert_eq!(st.set(g, &name[..n], ATTR_NV | ATTR_BS | ATTR_RT, b"guest-b", false), EFI_SUCCESS);
        });
        let ( _, idx_b) = take_flush_image(&mut img).unwrap();
        assert_ne!(idx_a, idx_b);
        assert!(write_slot_image(0, idx_b, &img));

        reset_host_store();
        load_owner(owner_a);
        with_store(|st| {
            assert_eq!(st.pool_slot, Some(idx_a));
            assert_eq!(st.get(&g, &name[..n], false).unwrap().1, b"guest-a");
        });
        reset_host_store();
        load_owner(owner_b);
        with_store(|st| {
            assert_eq!(st.pool_slot, Some(idx_b));
            assert_eq!(st.get(&g, &name[..n], false).unwrap().1, b"guest-b");
        });

        reset_host_store();
        load_owner(0);
        with_store(|st| {
            assert!(st.pool_slot.is_none());
            assert_eq!(st.owner, 0);
            assert_eq!(st.set(g, &name[..n], ATTR_NV | ATTR_BS | ATTR_RT, b"ephemeral", false), EFI_SUCCESS);
        });
        assert!(take_flush_image(&mut img).is_none());
        let mut hdr = [0u8; 512];
        assert!(crate::mgmt::disk_store::nvram_read_slot_header(idx_a, &mut hdr));
        assert_eq!(&hdr[..8], RAYNUVAR);
        assert_eq!(u64::from_le_bytes(hdr[12..20].try_into().unwrap()), owner_a);
    }

    #[test]
    fn write_slot_image_resolves_lba_before_one_perc_lock() {
        let src = include_str!("nvram.rs");
        let start = src.find("pub fn write_slot_image").expect("write_slot_image");
        let body = &src[start..];
        let end = body.find("\n/// Keep the NV image dirty").expect("end");
        let body = &body[..end];
        assert!(body.contains("nvram_slot_lba"));
        assert!(body.contains("NVRAM_WRITE_LOCK") || body.contains("NvramWriteGuard::acquire"));
        assert!(body.contains("perc_spare_write_sector"));
        assert!(!body.contains("perc_spare_write_locked"));
        assert!(!body.contains("perc_lock::Guard::lock()"));
        assert!(body.contains("gen <= last"));
        let lba_at = body.find("nvram_slot_lba").unwrap();
        let lock_at = body.find("NvramWriteGuard::acquire").unwrap();
        assert!(lba_at < lock_at, "LBA must be resolved before NVRAM_WRITE_LOCK");
        let payload_at = body.find("sector_i = 1").unwrap();
        let header_at = body.find("img[..512]").unwrap();
        assert!(payload_at < header_at, "payload sectors must precede sector 0");
    }

    #[test]
    fn owner_key_follows_the_guest_disk() {
        crate::guest::slot::set_current(0);
        crate::mgmt::perc_boot_choice::clear_perc_spa_choice_for_test();
        crate::devices::guest_virtio_blk::reset();
        assert_eq!(active_disk_owner_key(), 0);
        assert!(crate::devices::guest_virtio_blk::bind_perc_span(
            28 * 1024 * 1024 * 1024,
            10 * 1024 * 1024 * 1024,
            false
        ));
        assert_eq!(active_disk_owner_key(), 28 * 1024 * 1024 * 1024);
        crate::devices::guest_virtio_blk::reset();
        assert!(crate::devices::guest_virtio_blk::bind_perc_span(
            0,
            8 * 1024 * 1024 * 1024,
            true
        ));
        assert_eq!(active_disk_owner_key(), 1);
        crate::devices::guest_virtio_blk::reset();
        crate::mgmt::perc_boot_choice::clear_perc_spa_choice_for_test();
    }

    #[test]
    fn last_flushed_gen_resets_on_fresh_load_owner() {
        crate::guest::slot::set_current(0);
        crate::mgmt::disk_store::reset_nvram_for_test();
        reset_host_store();
        let owner = 8192u64 << 20;
        let g = [0x8bu8; 16];
        let (name, n) = utf16("Boot0001");
        load_owner(owner);
        with_store(|st| {
            assert_eq!(st.set(g, &name[..n], ATTR_NV | ATTR_BS | ATTR_RT, b"once", false), EFI_SUCCESS);
        });
        let mut img = [0u8; NVRAM_IMAGE_BYTES];
        let (_gen, idx) = take_flush_image(&mut img).unwrap();
        assert!(write_slot_image(0, idx, &img));
        assert!(last_flushed_gen(0) > 0);
        crate::mgmt::disk_store::reset_nvram_for_test();
        load_owner(owner);
        assert_eq!(last_flushed_gen(0), 0);
        with_store(|st| {
            assert!(st.get(&g, &name[..n], false).is_none());
        });
    }

    #[test]
    fn firmware_state_size_stays_put() {
        let n = core::mem::size_of::<crate::raynu_f::FirmwareState>();
        assert!(n > 4 * 4096);
        assert!(n < 128 * 1024);
        assert!(core::mem::size_of::<NvramStore>() > NVRAM_IMAGE_BYTES / 2);
    }
}
