//! C12 thin provisioning: one hidden pool extent, lazy 1 MiB slabs.
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests. Host/CI never print an iron marker.
//!
//! Thick disks (flags without thin bits) never enter this module. Their
//! direct-LBA path is unchanged.
//!
//! `THIN_LOCK` is a leaf: it is dropped before PercLock or any PERC I/O
//! helper. Large tables live in all-zero `.bss`.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::mgmt::api::RestMethod;
use crate::mgmt::disk_store::{
    self, DISK_FLAG_THIN, DISK_MIN_MIB,
};
use crate::raynu_f::tables::crc32;

pub const SLAB_BYTES: u64 = 1_048_576;
pub const HEADER_BYTES: u64 = SLAB_BYTES;
pub const HEADER_SECTORS: u64 = HEADER_BYTES / 512;
pub const MAX_THIN_DISKS: usize = 16;
pub const MAX_MAP: usize = 65_536;
pub const POOL_MIN_MIB: u64 = 64;
pub const POOL_MAX_MIB: u64 = 65_536;
pub const VIRTUAL_MAX_MIB: u64 = 65_536;
pub const MAGIC: &[u8; 9] = b"RAYNUTHIN";
const VERSION: u8 = 1;
const MIB: u64 = 1024 * 1024;
const SUM_OFF: usize = 508;
const DISK_ROW: usize = 24;
const MAP_ROW: usize = 12;
const MAP_PER_SEC: usize = (SUM_OFF - 8) / MAP_ROW;

/// OpenAPI contract paths (C12).
pub const THIN_STATUS_PATH: &str = "/perc/thin";
pub const THIN_POOL_PATH: &str = "/perc/thin/pool";
pub const THIN_POOL_DELETE_PATH: &str = "/perc/thin/pool/delete";
pub const THIN_DISKS_PATH: &str = "/perc/thin/disks";

#[derive(Clone, Copy)]
struct ThinDisk {
    used: bool,
    disk_id: u8,
    spare_off: u64,
    virtual_bytes: u64,
    allocated_slabs: u32,
}

impl ThinDisk {
    const EMPTY: Self = Self {
        used: false,
        disk_id: 0,
        spare_off: 0,
        virtual_bytes: 0,
        allocated_slabs: 0,
    };
}

#[derive(Clone, Copy)]
struct MapEnt {
    used: bool,
    disk_id: u8,
    vslab: u32,
    pslab: u32,
}

impl MapEnt {
    const EMPTY: Self = Self {
        used: false,
        disk_id: 0,
        vslab: 0,
        pslab: 0,
    };
}

#[derive(Clone, Copy)]
struct Pool {
    exists: bool,
    restored: bool,
    pool_off: u64,
    pool_bytes: u64,
    pool_slabs: u32,
    allocated_slabs: u32,
    disk_count: u8,
    generation: u32,
    next_id: u8,
}

impl Pool {
    const EMPTY: Self = Self {
        exists: false,
        restored: false,
        pool_off: 0,
        pool_bytes: 0,
        pool_slabs: 0,
        allocated_slabs: 0,
        disk_count: 0,
        generation: 1,
        next_id: 1,
    };
}

static THIN_LOCK: AtomicBool = AtomicBool::new(false);
static mut POOL: Pool = Pool::EMPTY;
static mut DISKS: [ThinDisk; MAX_THIN_DISKS] = [ThinDisk::EMPTY; MAX_THIN_DISKS];
static mut MAP: [MapEnt; MAX_MAP] = [MapEnt::EMPTY; MAX_MAP];
static mut FREE: [u8; MAX_MAP / 8] = [0; MAX_MAP / 8];

#[cfg(test)]
static TEST_LD: std::sync::Mutex<std::collections::BTreeMap<u64, [u8; 512]>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
#[cfg(test)]
static TEST_HOLD_CHECK: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static TEST_SAW_LOCK: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static TEST_FAIL_ZERO: AtomicBool = AtomicBool::new(false);

fn lock() {
    while THIN_LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
}

fn unlock() {
    THIN_LOCK.store(false, Ordering::Release);
}

fn held() -> bool {
    THIN_LOCK.load(Ordering::Acquire)
}

fn with_thin<R>(f: impl FnOnce() -> R) -> R {
    lock();
    let out = f();
    unlock();
    out
}

fn pool() -> Pool {
    // SAFETY: caller holds THIN_LOCK or is a single-threaded test.
    unsafe { POOL }
}

fn set_pool(p: Pool) {
    unsafe { POOL = p }
}

fn disks() -> &'static mut [ThinDisk; MAX_THIN_DISKS] {
    unsafe { &mut DISKS }
}

fn map() -> &'static mut [MapEnt; MAX_MAP] {
    unsafe { &mut MAP }
}

fn free_bits() -> &'static mut [u8; MAX_MAP / 8] {
    unsafe { &mut FREE }
}

fn note_io() {
    #[cfg(test)]
    {
        if TEST_HOLD_CHECK.load(Ordering::Acquire) && held() {
            TEST_SAW_LOCK.store(true, Ordering::Release);
        }
    }
}

fn ld_read(byte_off: u64, buf: &mut [u8]) -> bool {
    note_io();
    if buf.is_empty() || byte_off % 512 != 0 || buf.len() % 512 != 0 {
        return false;
    }
    #[cfg(test)]
    {
        let g = TEST_LD.lock().unwrap_or_else(|e| e.into_inner());
        let mut at = 0usize;
        let mut lba = byte_off / 512;
        while at < buf.len() {
            if let Some(sec) = g.get(&lba) {
                buf[at..at + 512].copy_from_slice(sec);
            } else {
                buf[at..at + 512].fill(0);
            }
            at += 512;
            lba += 1;
        }
        true
    }
    #[cfg(not(test))]
    {
        crate::mgmt::megaraid::perc_spare_read(byte_off / 512, buf)
    }
}

fn ld_write(byte_off: u64, buf: &[u8]) -> bool {
    note_io();
    if buf.is_empty() || byte_off % 512 != 0 || buf.len() % 512 != 0 {
        return false;
    }
    #[cfg(test)]
    {
        let mut g = TEST_LD.lock().unwrap_or_else(|e| e.into_inner());
        let mut at = 0usize;
        let mut lba = byte_off / 512;
        while at < buf.len() {
            let mut sec = [0u8; 512];
            sec.copy_from_slice(&buf[at..at + 512]);
            g.insert(lba, sec);
            at += 512;
            lba += 1;
        }
        true
    }
    #[cfg(not(test))]
    {
        crate::mgmt::megaraid::perc_spare_write(byte_off / 512, buf)
    }
}

fn crc_sector(sec: &mut [u8; 512]) {
    sec[SUM_OFF..SUM_OFF + 4].fill(0);
    let sum = crc32(&sec[..SUM_OFF]);
    sec[SUM_OFF..SUM_OFF + 4].copy_from_slice(&sum.to_le_bytes());
}

fn crc_ok(sec: &[u8; 512]) -> bool {
    let stored = u32::from_le_bytes(sec[SUM_OFF..SUM_OFF + 4].try_into().unwrap_or([0; 4]));
    let mut tmp = *sec;
    tmp[SUM_OFF..SUM_OFF + 4].fill(0);
    stored == crc32(&tmp[..SUM_OFF])
}

fn bit_get(bits: &[u8], i: u32) -> bool {
    let i = i as usize;
    bits.get(i / 8).is_some_and(|b| b & (1 << (i % 8)) != 0)
}

fn bit_set(bits: &mut [u8], i: u32, on: bool) {
    let i = i as usize;
    if let Some(b) = bits.get_mut(i / 8) {
        if on {
            *b |= 1 << (i % 8);
        } else {
            *b &= !(1 << (i % 8));
        }
    }
}

fn hash_slot(disk_id: u8, vslab: u32) -> usize {
    let mut h = u32::from(disk_id).wrapping_mul(0x9E37_79B1);
    h ^= vslab.wrapping_mul(0x85EB_CA6B);
    (h as usize) % MAX_MAP
}

fn map_find(disk_id: u8, vslab: u32) -> Option<u32> {
    let m = map();
    let mut i = hash_slot(disk_id, vslab);
    for _ in 0..MAX_MAP {
        let e = m[i];
        if !e.used {
            return None;
        }
        if e.disk_id == disk_id && e.vslab == vslab {
            return Some(e.pslab);
        }
        i = (i + 1) % MAX_MAP;
    }
    None
}

fn map_insert(disk_id: u8, vslab: u32, pslab: u32) -> bool {
    let m = map();
    let mut i = hash_slot(disk_id, vslab);
    for _ in 0..MAX_MAP {
        if !m[i].used || (m[i].disk_id == disk_id && m[i].vslab == vslab) {
            m[i] = MapEnt {
                used: true,
                disk_id,
                vslab,
                pslab,
            };
            return true;
        }
        i = (i + 1) % MAX_MAP;
    }
    false
}

fn map_remove(disk_id: u8, vslab: u32) {
    let mut i = hash_slot(disk_id, vslab);
    for _ in 0..MAX_MAP {
        let e = map()[i];
        if !e.used {
            return;
        }
        if e.disk_id == disk_id && e.vslab == vslab {
            map()[i] = MapEnt::EMPTY;
            rehash_all();
            return;
        }
        i = (i + 1) % MAX_MAP;
    }
}

fn map_drop_disk(disk_id: u8) {
    let bits = free_bits();
    for e in map().iter_mut() {
        if e.used && e.disk_id == disk_id {
            bit_set(bits, e.pslab, false);
            *e = MapEnt::EMPTY;
        }
    }
    rehash_all();
}

fn rehash_all() {
    // Rebuild open addressing after deletes. One entry moves at a time so
    // the table stays in `.bss` without a second MAX_MAP scratch.
    let n = map().iter().filter(|e| e.used).count();
    let mut moved = 0usize;
    let mut cursor = 0usize;
    while moved < n {
        while cursor < MAX_MAP && !map()[cursor].used {
            cursor += 1;
        }
        if cursor >= MAX_MAP {
            break;
        }
        let ent = map()[cursor];
        map()[cursor] = MapEnt::EMPTY;
        let _ = map_insert(ent.disk_id, ent.vslab, ent.pslab);
        moved += 1;
        // The reinserted entry may land at or after `cursor`. Continue
        // from the next slot; a later pass is unnecessary because insert
        // walks forward from the hash and empty holes stay empty until
        // every original entry has been lifted once.
        cursor += 1;
    }
    // A lifted entry can land in a hole before `cursor`. Compact again
    // by clearing and inserting from a linear snapshot of used flags
    // stored in the free bitmap's unused high bits is overkill. Do a
    // second stable rebuild: copy used entries by walking until none remain
    // that sit on a wrong slot.
    let mut guard = 0usize;
    loop {
        let mut dirty = None;
        for i in 0..MAX_MAP {
            let e = map()[i];
            if e.used && hash_slot(e.disk_id, e.vslab) != i {
                // Allow probe chains: dirty only when the slot is not on
                // the probe path from its hash.
                let mut j = hash_slot(e.disk_id, e.vslab);
                let mut on_path = false;
                for _ in 0..MAX_MAP {
                    if j == i {
                        on_path = true;
                        break;
                    }
                    if !map()[j].used {
                        break;
                    }
                    j = (j + 1) % MAX_MAP;
                }
                if !on_path {
                    dirty = Some(i);
                    break;
                }
            }
        }
        let Some(i) = dirty else {
            break;
        };
        let ent = map()[i];
        map()[i] = MapEnt::EMPTY;
        let _ = map_insert(ent.disk_id, ent.vslab, ent.pslab);
        guard += 1;
        if guard > MAX_MAP {
            break;
        }
    }
}

fn disk_by_off(off: u64) -> Option<ThinDisk> {
    disks().iter().copied().find(|d| d.used && d.spare_off == off)
}

fn disk_index(off: u64) -> Option<usize> {
    disks().iter().position(|d| d.used && d.spare_off == off)
}

fn data_off(p: Pool) -> u64 {
    p.pool_off.saturating_add(HEADER_BYTES)
}

fn slab_phys(p: Pool, pslab: u32) -> u64 {
    data_off(p).saturating_add(u64::from(pslab).saturating_mul(SLAB_BYTES))
}

fn all_zero(buf: &[u8]) -> bool {
    buf.iter().all(|b| *b == 0)
}

fn encode_super(p: Pool, sec: &mut [u8; 512]) {
    sec.fill(0);
    sec[..9].copy_from_slice(MAGIC);
    sec[9] = VERSION;
    sec[10..12].copy_from_slice(&(p.disk_count as u16).to_le_bytes());
    sec[12..16].copy_from_slice(&p.generation.to_le_bytes());
    sec[16..20].copy_from_slice(&p.pool_slabs.to_le_bytes());
    sec[20..24].copy_from_slice(&(SLAB_BYTES as u32).to_le_bytes());
    sec[24..28].copy_from_slice(&p.allocated_slabs.to_le_bytes());
    sec[28..36].copy_from_slice(&p.pool_bytes.to_le_bytes());
    sec[36..44].copy_from_slice(&p.pool_off.to_le_bytes());
    crc_sector(sec);
}

fn decode_super(sec: &[u8; 512]) -> Option<Pool> {
    if &sec[..9] != MAGIC || sec[9] != VERSION || !crc_ok(sec) {
        return None;
    }
    let disk_count = u16::from_le_bytes(sec[10..12].try_into().ok()?) as u8;
    if disk_count as usize > MAX_THIN_DISKS {
        return None;
    }
    let pool_slabs = u32::from_le_bytes(sec[16..20].try_into().ok()?);
    let slab_bytes = u32::from_le_bytes(sec[20..24].try_into().ok()?);
    if slab_bytes != SLAB_BYTES as u32 || pool_slabs == 0 || pool_slabs as usize > MAX_MAP {
        return None;
    }
    Some(Pool {
        exists: true,
        restored: true,
        pool_off: u64::from_le_bytes(sec[36..44].try_into().ok()?),
        pool_bytes: u64::from_le_bytes(sec[28..36].try_into().ok()?),
        pool_slabs,
        allocated_slabs: u32::from_le_bytes(sec[24..28].try_into().ok()?),
        disk_count,
        generation: u32::from_le_bytes(sec[12..16].try_into().ok()?),
        next_id: 1,
    })
}

fn persist_header() -> bool {
    let mut sec = [0u8; 512];
    let p = with_thin(|| {
        let p = pool();
        encode_super(p, &mut sec);
        p
    });
    if !p.exists {
        return false;
    }
    if !ld_write(p.pool_off, &sec) {
        return false;
    }
    with_thin(|| {
        sec.fill(0);
        sec[..8].copy_from_slice(b"RAYNUDSC");
        let mut n = 0usize;
        for d in disks().iter() {
            if !d.used {
                continue;
            }
            let at = 8 + n * DISK_ROW;
            if at + DISK_ROW > SUM_OFF {
                return false;
            }
            sec[at] = d.disk_id;
            sec[at + 1..at + 5].copy_from_slice(&d.allocated_slabs.to_le_bytes());
            sec[at + 8..at + 16].copy_from_slice(&d.spare_off.to_le_bytes());
            sec[at + 16..at + 24].copy_from_slice(&d.virtual_bytes.to_le_bytes());
            n += 1;
        }
        crc_sector(&mut sec);
        true
    }) && ld_write(p.pool_off + 512, &sec)
        && persist_map(p)
}

fn persist_map(p: Pool) -> bool {
    let mut sec = [0u8; 512];
    let total = with_thin(|| map().iter().filter(|e| e.used).count());
    let sectors = total.div_ceil(MAP_PER_SEC).max(1);
    let mut cursor = 0usize;
    for s in 0..sectors {
        with_thin(|| {
            sec.fill(0);
            sec[..8].copy_from_slice(b"RAYNUMAP");
            let mut slot = 0usize;
            while slot < MAP_PER_SEC {
                while cursor < MAX_MAP && !map()[cursor].used {
                    cursor += 1;
                }
                if cursor >= MAX_MAP {
                    break;
                }
                let ent = map()[cursor];
                cursor += 1;
                let at = 8 + slot * MAP_ROW;
                sec[at] = ent.disk_id;
                sec[at + 4..at + 8].copy_from_slice(&ent.vslab.to_le_bytes());
                sec[at + 8..at + 12].copy_from_slice(&ent.pslab.to_le_bytes());
                slot += 1;
            }
            crc_sector(&mut sec);
        });
        let off = p.pool_off + 1024 + (s as u64) * 512;
        if off + 512 > p.pool_off + HEADER_BYTES {
            return false;
        }
        if !ld_write(off, &sec) {
            return false;
        }
    }
    true
}

/// Load pool metadata from LD1. Caller must not hold `THIN_LOCK`.
/// Returns with `THIN_LOCK` released. All `ld_read` calls stay outside `with_thin`.
fn load_header(pool_off: u64, pool_bytes: u64) -> Result<(), &'static str> {
    let mut sec = [0u8; 512];
    if !ld_read(pool_off, &mut sec) {
        return Err("io");
    }
    let mut p = decode_super(&sec).ok_or("crc")?;
    if p.pool_off != pool_off {
        p.pool_off = pool_off;
    }
    if pool_bytes != 0 && p.pool_bytes != pool_bytes {
        return Err("size");
    }
    if !ld_read(pool_off + 512, &mut sec) {
        return Err("io");
    }
    if &sec[..8] != b"RAYNUDSC" || !crc_ok(&sec) {
        return Err("crc");
    }
    let desc = sec;
    with_thin(|| {
        for d in disks().iter_mut() {
            *d = ThinDisk::EMPTY;
        }
        for e in map().iter_mut() {
            *e = MapEnt::EMPTY;
        }
        free_bits().fill(0);
        let mut next_id = 1u8;
        let mut loaded = 0u8;
        for i in 0..p.disk_count as usize {
            let at = 8 + i * DISK_ROW;
            let id = desc[at];
            let allocated = u32::from_le_bytes(desc[at + 1..at + 5].try_into().unwrap_or([0; 4]));
            let spare_off = u64::from_le_bytes(desc[at + 8..at + 16].try_into().unwrap_or([0; 8]));
            let virtual_bytes =
                u64::from_le_bytes(desc[at + 16..at + 24].try_into().unwrap_or([0; 8]));
            if id == 0 || spare_off == 0 {
                continue;
            }
            disks()[i] = ThinDisk {
                used: true,
                disk_id: id,
                spare_off,
                virtual_bytes,
                allocated_slabs: allocated,
            };
            loaded += 1;
            if id >= next_id {
                next_id = id.saturating_add(1);
            }
        }
        p.disk_count = loaded;
        p.next_id = next_id.max(1);
    });
    let want = p.allocated_slabs;
    let map_secs = ((want as usize).div_ceil(MAP_PER_SEC)).max(1);
    let mut seen = 0u32;
    for s in 0..map_secs {
        if !ld_read(pool_off + 1024 + (s as u64) * 512, &mut sec) {
            return Err("io");
        }
        if &sec[..8] != b"RAYNUMAP" || !crc_ok(&sec) {
            return Err("crc");
        }
        let mapsec = sec;
        let inserted = with_thin(|| {
            for slot in 0..MAP_PER_SEC {
                let at = 8 + slot * MAP_ROW;
                let id = mapsec[at];
                if id == 0 {
                    continue;
                }
                let vslab = u32::from_le_bytes(mapsec[at + 4..at + 8].try_into().unwrap_or([0; 4]));
                let pslab = u32::from_le_bytes(mapsec[at + 8..at + 12].try_into().unwrap_or([0; 4]));
                if pslab >= p.pool_slabs {
                    return Err("map");
                }
                if !map_insert(id, vslab, pslab) {
                    return Err("map");
                }
                bit_set(free_bits(), pslab, true);
                seen += 1;
            }
            Ok(())
        });
        inserted?;
    }
    with_thin(|| {
        p.allocated_slabs = seen;
        p.restored = true;
        p.exists = true;
        set_pool(p);
    });
    Ok(())
}

fn pool_extent() -> Option<(u64, u64)> {
    disk_store::thin_pool_extent()
}

/// Restore pool metadata after LD1 is attached. Read-only when no pool exists.
pub fn restore_after_attach() {
    if !disk_store::attached() {
        return;
    }
    if with_thin(|| pool().restored) {
        return;
    }
    let extent = pool_extent();
    let Some((off, bytes)) = extent else {
        with_thin(|| {
            let mut p = pool();
            p.restored = true;
            set_pool(p);
        });
        return;
    };
    if load_header(off, bytes).is_err() {
        with_thin(|| {
            let mut p = Pool::EMPTY;
            p.restored = true;
            set_pool(p);
        });
    }
}

pub fn reset_for_test() {
    with_thin(|| {
        set_pool(Pool::EMPTY);
        for d in disks().iter_mut() {
            *d = ThinDisk::EMPTY;
        }
        for e in map().iter_mut() {
            *e = MapEnt::EMPTY;
        }
        free_bits().fill(0);
    });
    #[cfg(test)]
    {
        TEST_LD.lock().unwrap_or_else(|e| e.into_inner()).clear();
        TEST_HOLD_CHECK.store(false, Ordering::Release);
        TEST_SAW_LOCK.store(false, Ordering::Release);
        TEST_FAIL_ZERO.store(false, Ordering::Release);
    }
}

#[cfg(test)]
pub fn mark_thin_for_catalog_test(spare_off: u64, virtual_bytes: u64, allocated_bytes: u64) {
    with_thin(|| {
        let mut p = pool();
        p.exists = true;
        p.restored = true;
        set_pool(p);
        if let Some(slot) = disks().iter_mut().find(|d| !d.used || d.spare_off == spare_off) {
            *slot = ThinDisk {
                used: true,
                disk_id: spare_off as u8 | 1,
                spare_off,
                virtual_bytes,
                allocated_slabs: (allocated_bytes / SLAB_BYTES) as u32,
            };
        }
    });
}

#[cfg(test)]
pub fn arm_lock_check() {
    TEST_HOLD_CHECK.store(true, Ordering::Release);
    TEST_SAW_LOCK.store(false, Ordering::Release);
}

#[cfg(test)]
pub fn saw_lock_during_io() -> bool {
    TEST_SAW_LOCK.load(Ordering::Acquire)
}

#[cfg(test)]
pub fn fail_next_zero_slab() {
    TEST_FAIL_ZERO.store(true, Ordering::Release);
}

#[cfg(test)]
pub fn pool_generation() -> u32 {
    with_thin(|| pool().generation)
}

#[cfg(test)]
pub fn header_sector(idx: u64) -> [u8; 512] {
    let off = with_thin(|| pool().pool_off) + idx * 512;
    let mut sec = [0u8; 512];
    let _ = ld_read(off, &mut sec);
    sec
}

#[cfg(test)]
pub fn forget_ram_keep_ld() {
    with_thin(|| {
        set_pool(Pool::EMPTY);
        for d in disks().iter_mut() {
            *d = ThinDisk::EMPTY;
        }
        for e in map().iter_mut() {
            *e = MapEnt::EMPTY;
        }
        free_bits().fill(0);
    });
}

/// True when `spare_off` is a guest-visible thin disk.
pub fn is_thin(spare_off: u64) -> bool {
    if spare_off == 0 {
        return false;
    }
    restore_after_attach();
    with_thin(|| disk_by_off(spare_off).is_some())
        || disk_store::disk_ent_flags(spare_off) == Some(DISK_FLAG_THIN)
}

pub fn allocated_bytes_of(spare_off: u64) -> Option<u64> {
    restore_after_attach();
    with_thin(|| disk_by_off(spare_off).map(|d| u64::from(d.allocated_slabs) * SLAB_BYTES))
}

pub fn virtual_bytes_of(spare_off: u64) -> Option<u64> {
    restore_after_attach();
    with_thin(|| disk_by_off(spare_off).map(|d| d.virtual_bytes))
}

fn ensure_ready() -> Result<Pool, &'static str> {
    restore_after_attach();
    let p = with_thin(pool);
    if !p.exists {
        Err("nopool")
    } else {
        Ok(p)
    }
}

/// Read `buf` at `byte_off` of thin disk `spare_off`. Unallocated slabs are zeros.
pub fn read(spare_off: u64, byte_off: u64, buf: &mut [u8]) -> Result<(), &'static str> {
    if buf.is_empty() {
        return Err("range");
    }
    let disk = {
        restore_after_attach();
        with_thin(|| disk_by_off(spare_off)).ok_or("nodisk")?
    };
    let end = byte_off.checked_add(buf.len() as u64).ok_or("range")?;
    if end > disk.virtual_bytes {
        return Err("range");
    }
    let mut done = 0usize;
    while done < buf.len() {
        let abs = byte_off + done as u64;
        let vslab = (abs / SLAB_BYTES) as u32;
        let inner = (abs % SLAB_BYTES) as usize;
        let take = core::cmp::min(buf.len() - done, SLAB_BYTES as usize - inner);
        let pslab = with_thin(|| map_find(disk.disk_id, vslab));
        match pslab {
            None => buf[done..done + take].fill(0),
            Some(ps) => {
                let p = with_thin(pool);
                let phys = slab_phys(p, ps) + inner as u64;
                if inner % 512 == 0 && take % 512 == 0 {
                    if !ld_read(phys, &mut buf[done..done + take]) {
                        return Err("io");
                    }
                } else {
                    // Sector-align through the 4 KiB scratch.
                    let aligned = phys & !511;
                    let skip = (phys - aligned) as usize;
                    let need = skip + take;
                    let sectors = need.div_ceil(512) * 512;
                    if sectors > 4096 {
                        return Err("range");
                    }
                    let mut scratch = [0u8; 4096];
                    if !ld_read(aligned, &mut scratch[..sectors]) {
                        return Err("io");
                    }
                    buf[done..done + take].copy_from_slice(&scratch[skip..skip + take]);
                }
            }
        }
        done += take;
    }
    Ok(())
}

fn next_free_slab(p: Pool) -> Option<u32> {
    let bits = free_bits();
    for i in 0..p.pool_slabs {
        if !bit_get(bits, i) {
            return Some(i);
        }
    }
    None
}

fn zero_slab(p: Pool, pslab: u32) -> bool {
    #[cfg(test)]
    if TEST_FAIL_ZERO.swap(false, Ordering::AcqRel) {
        return false;
    }
    let mut off = slab_phys(p, pslab);
    let zeros = [0u8; 4096];
    let mut left = SLAB_BYTES;
    while left > 0 {
        let n = core::cmp::min(left, 4096) as usize;
        if !ld_write(off, &zeros[..n]) {
            return false;
        }
        off += n as u64;
        left -= n as u64;
    }
    true
}

fn write_phys(phys: u64, buf: &[u8]) -> bool {
    if phys % 512 == 0 && buf.len() % 512 == 0 {
        return ld_write(phys, buf);
    }
    let aligned = phys & !511;
    let skip = (phys - aligned) as usize;
    let need = skip + buf.len();
    let sectors = need.div_ceil(512) * 512;
    if sectors > 4096 {
        return false;
    }
    let mut scratch = [0u8; 4096];
    if !ld_read(aligned, &mut scratch[..sectors]) {
        return false;
    }
    scratch[skip..skip + buf.len()].copy_from_slice(buf);
    ld_write(aligned, &scratch[..sectors])
}

/// Write `buf` at `byte_off`. All-zero writes to an unallocated slab stay sparse.
pub fn write(spare_off: u64, byte_off: u64, buf: &[u8]) -> Result<(), &'static str> {
    if buf.is_empty() {
        return Err("range");
    }
    let disk = {
        restore_after_attach();
        with_thin(|| disk_by_off(spare_off)).ok_or("nodisk")?
    };
    let end = byte_off.checked_add(buf.len() as u64).ok_or("range")?;
    if end > disk.virtual_bytes {
        return Err("range");
    }
    let mut done = 0usize;
    let mut allocated_any = false;
    while done < buf.len() {
        let abs = byte_off + done as u64;
        let vslab = (abs / SLAB_BYTES) as u32;
        let inner = (abs % SLAB_BYTES) as usize;
        let take = core::cmp::min(buf.len() - done, SLAB_BYTES as usize - inner);
        let chunk = &buf[done..done + take];
        let existing = with_thin(|| map_find(disk.disk_id, vslab));
        if existing.is_none() && all_zero(chunk) {
            done += take;
            continue;
        }
        let pslab = if let Some(ps) = existing {
            ps
        } else {
            let allocated = with_thin(|| {
                let mut p = pool();
                let Some(ps) = next_free_slab(p) else {
                    return Err("pool_full");
                };
                bit_set(free_bits(), ps, true);
                if !map_insert(disk.disk_id, vslab, ps) {
                    bit_set(free_bits(), ps, false);
                    return Err("map");
                }
                p.allocated_slabs = p.allocated_slabs.saturating_add(1);
                p.generation = p.generation.wrapping_add(1);
                set_pool(p);
                if let Some(i) = disk_index(spare_off) {
                    disks()[i].allocated_slabs = disks()[i].allocated_slabs.saturating_add(1);
                }
                Ok(ps)
            });
            match allocated {
                Ok(ps) => {
                    allocated_any = true;
                    let p = with_thin(pool);
                    if !zero_slab(p, ps) {
                        with_thin(|| {
                            bit_set(free_bits(), ps, false);
                            map_remove(disk.disk_id, vslab);
                            let mut p = pool();
                            p.allocated_slabs = p.allocated_slabs.saturating_sub(1);
                            set_pool(p);
                            if let Some(i) = disk_index(spare_off) {
                                disks()[i].allocated_slabs =
                                    disks()[i].allocated_slabs.saturating_sub(1);
                            }
                        });
                        return Err("io");
                    }
                    ps
                }
                Err("pool_full") => {
                    warn_pool_full();
                    return Err("pool_full");
                }
                Err(e) => return Err(e),
            }
        };
        let p = with_thin(pool);
        let phys = slab_phys(p, pslab) + inner as u64;
        if !write_phys(phys, chunk) {
            return Err("io");
        }
        done += take;
    }
    if allocated_any {
        persist_unlocked()
    } else {
        Ok(())
    }
}

/// Persist pool metadata. Caller must not hold `THIN_LOCK`.
fn persist_unlocked() -> Result<(), &'static str> {
    let p = with_thin(pool);
    if !p.exists {
        return Err("nopool");
    }
    if persist_header() {
        Ok(())
    } else {
        Err("io")
    }
}

fn warn_pool_full() {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        crate::boot::serial::write_line_nowait("boot: C12 thin pool full");
    }
}

pub fn create_pool(pool_mib: u64) -> Result<u64, &'static str> {
    if !disk_store::attached() {
        return Err("unattached");
    }
    if pool_mib < POOL_MIN_MIB || pool_mib > POOL_MAX_MIB {
        return Err("small");
    }
    restore_after_attach();
    if with_thin(|| pool().exists) || disk_store::thin_pool_extent().is_some() {
        return Err("exists");
    }
    let ent = disk_store::carve_thin_pool(pool_mib)?;
    let data_slabs = ((ent.disk_bytes.saturating_sub(HEADER_BYTES)) / SLAB_BYTES) as u32;
    if data_slabs == 0 || data_slabs as usize > MAX_MAP {
        let _ = disk_store::delete_thin_pool_extent(ent.spare_off);
        return Err("small");
    }
    with_thin(|| {
        set_pool(Pool {
            exists: true,
            restored: true,
            pool_off: ent.spare_off,
            pool_bytes: ent.disk_bytes,
            pool_slabs: data_slabs,
            allocated_slabs: 0,
            disk_count: 0,
            generation: 1,
            next_id: 1,
        });
        for d in disks().iter_mut() {
            *d = ThinDisk::EMPTY;
        }
        for e in map().iter_mut() {
            *e = MapEnt::EMPTY;
        }
        free_bits().fill(0);
    });
    persist_unlocked()?;
    Ok(ent.spare_off)
}

pub fn delete_pool() -> Result<(), &'static str> {
    restore_after_attach();
    if with_thin(|| pool().disk_count > 0) || disk_store::any_thin_disk() {
        return Err("busy");
    }
    let Some((off, _)) = disk_store::thin_pool_extent() else {
        return Err("nopool");
    };
    disk_store::delete_thin_pool_extent(off)?;
    with_thin(|| {
        set_pool(Pool {
            restored: true,
            ..Pool::EMPTY
        });
    });
    Ok(())
}

pub fn create_disk(virtual_mib: u64) -> Result<(u64, u64), &'static str> {
    if virtual_mib < DISK_MIN_MIB || virtual_mib > VIRTUAL_MAX_MIB {
        return Err("small");
    }
    ensure_ready()?;
    if with_thin(|| pool().disk_count as usize >= MAX_THIN_DISKS) {
        return Err("full");
    }
    let virtual_bytes = virtual_mib.checked_mul(MIB).ok_or("small")?;
    let ent = disk_store::insert_thin_disk(virtual_bytes)?;
    with_thin(|| {
        let mut p = pool();
        let id = p.next_id;
        p.next_id = p.next_id.saturating_add(1).max(1);
        p.disk_count = p.disk_count.saturating_add(1);
        p.generation = p.generation.wrapping_add(1);
        set_pool(p);
        if let Some(slot) = disks().iter_mut().find(|d| !d.used) {
            *slot = ThinDisk {
                used: true,
                disk_id: id,
                spare_off: ent.spare_off,
                virtual_bytes,
                allocated_slabs: 0,
            };
        }
    });
    persist_unlocked()?;
    Ok((ent.spare_off, virtual_bytes))
}

/// Drop every slab owned by a thin disk. Called from `disk_store::delete_disk`.
pub fn reclaim_disk(spare_off: u64) -> Result<(), &'static str> {
    restore_after_attach();
    let Some(disk) = with_thin(|| disk_by_off(spare_off)) else {
        return Ok(());
    };
    with_thin(|| {
        map_drop_disk(disk.disk_id);
        if let Some(i) = disk_index(spare_off) {
            disks()[i] = ThinDisk::EMPTY;
        }
        let mut p = pool();
        p.disk_count = p.disk_count.saturating_sub(1);
        p.allocated_slabs = map().iter().filter(|e| e.used).count() as u32;
        p.generation = p.generation.wrapping_add(1);
        set_pool(p);
    });
    persist_unlocked()
}

pub fn status_json(buf: &mut [u8]) -> usize {
    restore_after_attach();
    let p = with_thin(pool);
    let mut n = 0usize;
    let put = |buf: &mut [u8], n: &mut usize, s: &[u8]| -> bool {
        if *n + s.len() > buf.len() {
            return false;
        }
        buf[*n..*n + s.len()].copy_from_slice(s);
        *n += s.len();
        true
    };
    let put_u64 = |buf: &mut [u8], n: &mut usize, mut v: u64| -> bool {
        let mut tmp = [0u8; 20];
        let mut i = 20;
        if v == 0 {
            return put(buf, n, b"0");
        }
        while v > 0 {
            i -= 1;
            tmp[i] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        put(buf, n, &tmp[i..])
    };
    if !p.exists {
        let _ = put(
            buf,
            &mut n,
            b"{\"ok\":true,\"exists\":false,\"pool_off\":0,\"pool_bytes\":0,\"data_bytes\":0,\"allocated_bytes\":0,\"free_bytes\":0,\"virtual_total_bytes\":0,\"overcommit_pct\":0,\"used_pct\":0,\"warn_80\":false,\"warn_95\":false,\"disks\":[]}",
        );
        return n;
    }
    let data_bytes = u64::from(p.pool_slabs) * SLAB_BYTES;
    let allocated_bytes = u64::from(p.allocated_slabs) * SLAB_BYTES;
    let free_bytes = data_bytes.saturating_sub(allocated_bytes);
    let mut virtual_total = 0u64;
    with_thin(|| {
        for d in disks().iter() {
            if d.used {
                virtual_total = virtual_total.saturating_add(d.virtual_bytes);
            }
        }
    });
    let used_pct = if p.pool_slabs == 0 {
        0
    } else {
        u64::from(p.allocated_slabs) * 100 / u64::from(p.pool_slabs)
    };
    let overcommit_pct = if data_bytes == 0 {
        0
    } else {
        virtual_total.saturating_mul(100) / data_bytes
    };
    let warn_80 = used_pct >= 80;
    let warn_95 = used_pct >= 95;
    let _ = put(buf, &mut n, b"{\"ok\":true,\"exists\":true,\"pool_off\":");
    let _ = put_u64(buf, &mut n, p.pool_off);
    let _ = put(buf, &mut n, b",\"pool_bytes\":");
    let _ = put_u64(buf, &mut n, p.pool_bytes);
    let _ = put(buf, &mut n, b",\"data_bytes\":");
    let _ = put_u64(buf, &mut n, data_bytes);
    let _ = put(buf, &mut n, b",\"allocated_bytes\":");
    let _ = put_u64(buf, &mut n, allocated_bytes);
    let _ = put(buf, &mut n, b",\"free_bytes\":");
    let _ = put_u64(buf, &mut n, free_bytes);
    let _ = put(buf, &mut n, b",\"virtual_total_bytes\":");
    let _ = put_u64(buf, &mut n, virtual_total);
    let _ = put(buf, &mut n, b",\"overcommit_pct\":");
    let _ = put_u64(buf, &mut n, overcommit_pct);
    let _ = put(buf, &mut n, b",\"used_pct\":");
    let _ = put_u64(buf, &mut n, used_pct);
    let _ = put(
        buf,
        &mut n,
        if warn_80 {
            b",\"warn_80\":true"
        } else {
            b",\"warn_80\":false"
        },
    );
    let _ = put(
        buf,
        &mut n,
        if warn_95 {
            b",\"warn_95\":true"
        } else {
            b",\"warn_95\":false"
        },
    );
    let _ = put(buf, &mut n, b",\"disks\":[");
    let mut shown = 0usize;
    with_thin(|| {
        for d in disks().iter() {
            if !d.used {
                continue;
            }
            if shown > 0 {
                let _ = put(buf, &mut n, b",");
            }
            shown += 1;
            let _ = put(buf, &mut n, b"{\"off\":");
            let _ = put_u64(buf, &mut n, d.spare_off);
            let _ = put(buf, &mut n, b",\"virtual_bytes\":");
            let _ = put_u64(buf, &mut n, d.virtual_bytes);
            let _ = put(buf, &mut n, b",\"allocated_bytes\":");
            let _ = put_u64(buf, &mut n, u64::from(d.allocated_slabs) * SLAB_BYTES);
            let _ = put(buf, &mut n, b"}");
        }
    });
    let _ = put(buf, &mut n, b"]}");
    n
}

fn parse_mib_key(body: &str, key: &str) -> Result<u64, &'static str> {
    let b = body.as_bytes();
    let mut i = 0usize;
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= b.len() || b[i] != b'{' {
        return Err("json");
    }
    i += 1;
    let needle = key.as_bytes();
    let mut found = None;
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < b.len() && b[i] == b'}' {
            break;
        }
        if i >= b.len() || b[i] != b'"' {
            return Err("json");
        }
        i += 1;
        let start = i;
        while i < b.len() && b[i] != b'"' {
            i += 1;
        }
        if i >= b.len() {
            return Err("json");
        }
        let name = &b[start..i];
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b':' {
            return Err("json");
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let ns = i;
        if i < b.len() && b[i] == b'-' {
            return Err("json");
        }
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if ns == i {
            return Err("json");
        }
        let val = core::str::from_utf8(&b[ns..i])
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or("json")?;
        if name == needle {
            found = Some(val);
        }
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < b.len() && b[i] == b',' {
            i += 1;
            continue;
        }
        if i < b.len() && b[i] == b'}' {
            break;
        }
        return Err("json");
    }
    found.ok_or("json")
}

#[derive(Debug)]
pub enum ThinHttp {
    NotMine,
    Unauthorized,
    Json { status: u16, len: usize, body: [u8; 4096] },
}

fn json_reason(status: u16, reason: &str, body: &mut [u8; 4096]) -> ThinHttp {
    let mut n = 0usize;
    let _ = {
        let s = if status == 200 {
            b"{\"ok\":true,\"reason\":\"" as &[u8]
        } else {
            b"{\"ok\":false,\"reason\":\"" as &[u8]
        };
        if s.len() < body.len() {
            body[..s.len()].copy_from_slice(s);
            n = s.len();
            true
        } else {
            false
        }
    };
    let rb = reason.as_bytes();
    if n + rb.len() + 2 <= body.len() {
        body[n..n + rb.len()].copy_from_slice(rb);
        n += rb.len();
        body[n] = b'"';
        body[n + 1] = b'}';
        n += 2;
    }
    ThinHttp::Json {
        status,
        len: n,
        body: *body,
    }
}

/// `GET /perc/thin`, `POST /perc/thin/pool`, `POST /perc/thin/pool/delete`,
/// `POST /perc/thin/disks`.
pub fn thin_rest(method: RestMethod, path: &str, auth: bool, body: &str) -> ThinHttp {
    let mine = path == THIN_STATUS_PATH
        || path == THIN_POOL_PATH
        || path == THIN_POOL_DELETE_PATH
        || path == THIN_DISKS_PATH;
    if !mine {
        return ThinHttp::NotMine;
    }
    if !auth {
        return ThinHttp::Unauthorized;
    }
    let mut out = [0u8; 4096];
    if method == RestMethod::Get && path == THIN_STATUS_PATH {
        let len = status_json(&mut out);
        return ThinHttp::Json {
            status: 200,
            len,
            body: out,
        };
    }
    if method != RestMethod::Post {
        return json_reason(400, "method", &mut out);
    }
    if path == THIN_POOL_PATH {
        let mib = match parse_mib_key(body, "pool_mib") {
            Ok(v) => v,
            Err(_) => return json_reason(400, "json", &mut out),
        };
        return match create_pool(mib) {
            Ok(off) => {
                let mut n = 0usize;
                let _ = write_created(&mut out, &mut n, off, mib * MIB, true);
                ThinHttp::Json {
                    status: 200,
                    len: n,
                    body: out,
                }
            }
            Err("exists") => json_reason(409, "exists", &mut out),
            Err("full") | Err("nospace") => json_reason(409, "nospace", &mut out),
            Err("unattached") => json_reason(409, "unattached", &mut out),
            Err("small") => json_reason(400, "small", &mut out),
            Err(_) => json_reason(409, "refused", &mut out),
        };
    }
    if path == THIN_POOL_DELETE_PATH {
        return match delete_pool() {
            Ok(()) => json_reason(200, "deleted", &mut out),
            Err("busy") => json_reason(409, "busy", &mut out),
            Err("nopool") => json_reason(409, "nopool", &mut out),
            Err(_) => json_reason(409, "refused", &mut out),
        };
    }
    if path == THIN_DISKS_PATH {
        let mib = match parse_mib_key(body, "virtual_mib") {
            Ok(v) => v,
            Err(_) => return json_reason(400, "json", &mut out),
        };
        return match create_disk(mib) {
            Ok((off, bytes)) => {
                let mut n = 0usize;
                let _ = write_created(&mut out, &mut n, off, bytes, false);
                ThinHttp::Json {
                    status: 200,
                    len: n,
                    body: out,
                }
            }
            Err("nopool") => json_reason(409, "nopool", &mut out),
            Err("full") => json_reason(409, "full", &mut out),
            Err("small") => json_reason(400, "small", &mut out),
            Err(_) => json_reason(409, "refused", &mut out),
        };
    }
    json_reason(404, "unknown", &mut out)
}

fn write_created(buf: &mut [u8], n: &mut usize, off: u64, bytes: u64, pool: bool) -> bool {
    let put = |buf: &mut [u8], n: &mut usize, s: &[u8]| {
        if *n + s.len() > buf.len() {
            return false;
        }
        buf[*n..*n + s.len()].copy_from_slice(s);
        *n += s.len();
        true
    };
    let put_u64 = |buf: &mut [u8], n: &mut usize, mut v: u64| {
        let mut tmp = [0u8; 20];
        let mut i = 20;
        if v == 0 {
            return put(buf, n, b"0");
        }
        while v > 0 {
            i -= 1;
            tmp[i] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        put(buf, n, &tmp[i..])
    };
    if pool {
        put(buf, n, b"{\"ok\":true,\"pool_off\":")
            && put_u64(buf, n, off)
            && put(buf, n, b",\"pool_bytes\":")
            && put_u64(buf, n, bytes)
            && put(buf, n, b"}")
    } else {
        put(buf, n, b"{\"ok\":true,\"off\":")
            && put_u64(buf, n, off)
            && put(buf, n, b",\"virtual_bytes\":")
            && put_u64(buf, n, bytes)
            && put(buf, n, b",\"allocated_bytes\":0}")
    }
}

/// Guest I/O helper: current slot disk is thin.
pub fn guest_thin_off() -> Option<u64> {
    let (off, _) = crate::mgmt::megaraid::perc_guest_extent()?;
    if is_thin(off) {
        Some(off)
    } else {
        None
    }
}

pub fn guest_read(byte_off: u64, buf: &mut [u8]) -> bool {
    let Some(off) = guest_thin_off() else {
        return false;
    };
    read(off, byte_off, buf).is_ok()
}

pub fn guest_write(byte_off: u64, buf: &[u8]) -> bool {
    let Some(off) = guest_thin_off() else {
        return false;
    };
    write(off, byte_off, buf).is_ok()
}

#[cfg(test)]
#[path = "thin_store_test.rs"]
mod thin_store_test;
