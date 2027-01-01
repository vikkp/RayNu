//! C4 datastore: attach one PERC VD, then carve, grow, and delete disks.
//!
//! Pillar: [Z] [D]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests. Host/CI never print an iron marker.
//!
//! Discovery is read-only. The disk table is not written until the operator
//! carves, grows, or deletes. LBA 0 of the VD is never written.

use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};

use crate::mgmt::api::RestMethod;
use crate::mgmt::megaraid::{
    datastore_ceiling, disk_table_lba, vd_size_usable, DiscoveredVd, DISCOVERED_MAX,
    PERC_IMAGE_BYTES,
};

pub const DATASTORE_DISK_MAX: usize = 16;
pub const DISK_MIN_MIB: u64 = 64;
/// Ordinary carved guest disk. `DISK_MIN_MIB` applies only to this flag.
pub const DISK_FLAG_GUEST_DISK: u32 = 0;
pub const DISK_FLAG_TEMPLATE: u32 = 1 << 0;
pub const DISK_FLAG_NVRAM_POOL: u32 = 1 << 1;
pub const DISK_FLAG_LARGE_ISO: u32 = 1 << 2;
pub const DISK_FLAG_SNAPSHOT: u32 = 1 << 3;
pub const DISK_FLAG_CLONING: u32 = 1 << 4;
pub const DISK_FLAG_THIN_POOL: u32 = 1 << 5;
pub const DISK_FLAG_THIN: u32 = 1 << 6;
/// Physical token a thin disk occupies in the LD1 table. Virtual size lives
/// in `disk_bytes` and in the thin pool map.
pub const THIN_TOKEN_BYTES: u64 = 1024 * 1024;
/// One 1 MiB pool: 16 slots of 64 KiB.
pub const NVRAM_POOL_BYTES: u64 = 1024 * 1024;
pub const NVRAM_SLOT_BYTES: u64 = 64 * 1024;

fn protected_flags(flags: u32) -> bool {
    flags & (DISK_FLAG_NVRAM_POOL | DISK_FLAG_LARGE_ISO | DISK_FLAG_SNAPSHOT | DISK_FLAG_THIN_POOL)
        != 0
}

fn guest_visible(flags: u32) -> bool {
    flags == DISK_FLAG_GUEST_DISK
        || flags == DISK_FLAG_TEMPLATE
        || flags == DISK_FLAG_CLONING
        || flags == DISK_FLAG_THIN
}

fn occ_bytes(e: DiskEnt) -> u64 {
    if e.flags == DISK_FLAG_THIN {
        THIN_TOKEN_BYTES
    } else {
        e.disk_bytes
    }
}

pub fn disk_ent_flags(off: u64) -> Option<u32> {
    disk_ent_of(off).map(|e| e.flags)
}

pub fn is_thin_disk(off: u64) -> bool {
    off != 0 && disk_ent_of(off).is_some_and(|e| e.flags == DISK_FLAG_THIN)
}

pub fn thin_pool_extent() -> Option<(u64, u64)> {
    with_table(|t| {
        t.ents[..t.count as usize]
            .iter()
            .find(|e| e.flags == DISK_FLAG_THIN_POOL)
            .map(|e| (e.spare_off, e.disk_bytes))
    })
}

pub fn any_thin_disk() -> bool {
    with_table(|t| {
        t.ents[..t.count as usize]
            .iter()
            .any(|e| e.flags == DISK_FLAG_THIN)
    })
}
const MIB: u64 = 1024 * 1024;
const ALIGN: u64 = MIB;
pub const RAYNUDSK: &[u8; 8] = b"RAYNUDSK";
const VERSION: u8 = 1;
const ENTRY: usize = 24;
const COUNT_OFF: usize = 10;
const GEN_OFF: usize = 12;
const START_OFF: usize = 16;
const TABLE_OFF: usize = 24;
const SUM_OFF: usize = 508;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskEnt {
    pub spare_off: u64,
    pub disk_bytes: u64,
    pub flags: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskTable {
    pub gen: u32,
    pub data_start_off: u64,
    pub count: u8,
    pub ents: [DiskEnt; DATASTORE_DISK_MAX],
}

impl DiskTable {
    pub const fn empty(start: u64) -> Self {
        Self {
            gen: 1,
            data_start_off: start,
            count: 0,
            ents: [DiskEnt {
                spare_off: 0,
                disk_bytes: 0,
                flags: 0,
            }; DATASTORE_DISK_MAX],
        }
    }
}

static ATTACHED: AtomicBool = AtomicBool::new(false);
static TARGET: AtomicU8 = AtomicU8::new(0);
static VD_BYTES: AtomicU64 = AtomicU64::new(0);
static LOCK: AtomicBool = AtomicBool::new(false);
static HAS_THIN_ENT: AtomicBool = AtomicBool::new(false);
static mut TABLE: DiskTable = DiskTable::empty(MIB);

fn note_thin_ents(t: &DiskTable) {
    let any = t.ents[..t.count as usize]
        .iter()
        .any(|e| e.flags == DISK_FLAG_THIN);
    HAS_THIN_ENT.store(any, Ordering::Release);
}

/// True when the LD1 table holds at least one `DISK_FLAG_THIN` token.
/// Lock-free so guest I/O can fail closed before thin-store restore.
pub fn has_thin_entries() -> bool {
    HAS_THIN_ENT.load(Ordering::Acquire)
}

fn with_table<R>(f: impl FnOnce(&mut DiskTable) -> R) -> R {
    while LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: the lock is held. One writer.
    let out = unsafe {
        let out = f(&mut TABLE);
        note_thin_ents(&TABLE);
        out
    };
    LOCK.store(false, Ordering::Release);
    out
}

pub fn attached() -> bool {
    ATTACHED.load(Ordering::Acquire)
}

pub fn attached_target() -> Option<(u8, u64)> {
    if !attached() {
        None
    } else {
        Some((
            TARGET.load(Ordering::Acquire),
            VD_BYTES.load(Ordering::Acquire),
        ))
    }
}

pub fn reset_for_test() {
    ATTACHED.store(false, Ordering::Release);
    TARGET.store(0, Ordering::Release);
    VD_BYTES.store(0, Ordering::Release);
    with_table(|t| *t = DiskTable::empty(MIB));
    crate::mgmt::megaraid::clear_discovered_for_test();
    crate::mgmt::thin_store::reset_for_test();
}

fn checksum(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0u32, |a, b| a.wrapping_add(u32::from(*b)))
}

pub fn encode_table(table: &DiskTable, buf: &mut [u8; 512]) -> bool {
    if table.count as usize > DATASTORE_DISK_MAX {
        return false;
    }
    buf.fill(0);
    buf[..8].copy_from_slice(RAYNUDSK);
    buf[8] = VERSION;
    buf[COUNT_OFF] = table.count;
    buf[GEN_OFF..GEN_OFF + 4].copy_from_slice(&table.gen.to_le_bytes());
    buf[START_OFF..START_OFF + 8].copy_from_slice(&table.data_start_off.to_le_bytes());
    for i in 0..table.count as usize {
        let at = TABLE_OFF + i * ENTRY;
        let e = table.ents[i];
        buf[at..at + 8].copy_from_slice(&e.spare_off.to_le_bytes());
        buf[at + 8..at + 16].copy_from_slice(&e.disk_bytes.to_le_bytes());
        buf[at + 16..at + 20].copy_from_slice(&e.flags.to_le_bytes());
    }
    let sum = checksum(&buf[..SUM_OFF]);
    buf[SUM_OFF..SUM_OFF + 4].copy_from_slice(&sum.to_le_bytes());
    true
}

pub fn decode_table(buf: &[u8]) -> Option<DiskTable> {
    if buf.len() < 512 || &buf[..8] != RAYNUDSK || buf[8] != VERSION {
        return None;
    }
    let sum = u32::from_le_bytes(buf[SUM_OFF..SUM_OFF + 4].try_into().ok()?);
    if sum != checksum(&buf[..SUM_OFF]) {
        return None;
    }
    let count = buf[COUNT_OFF];
    if count as usize > DATASTORE_DISK_MAX {
        return None;
    }
    let mut table = DiskTable::empty(0);
    table.count = count;
    table.gen = u32::from_le_bytes(buf[GEN_OFF..GEN_OFF + 4].try_into().ok()?);
    table.data_start_off = u64::from_le_bytes(buf[START_OFF..START_OFF + 8].try_into().ok()?);
    for i in 0..count as usize {
        let at = TABLE_OFF + i * ENTRY;
        table.ents[i] = DiskEnt {
            spare_off: u64::from_le_bytes(buf[at..at + 8].try_into().ok()?),
            disk_bytes: u64::from_le_bytes(buf[at + 8..at + 16].try_into().ok()?),
            flags: u32::from_le_bytes(buf[at + 16..at + 20].try_into().ok()?),
        };
    }
    Some(table)
}

/// One signed VD attaches. Zero or several stay unattached.
pub fn decide_attach(vds: &[DiscoveredVd]) -> Option<u8> {
    let mut found: [u8; DISCOVERED_MAX] = [0; DISCOVERED_MAX];
    let mut n = 0usize;
    for v in vds {
        if v.has_disk_table || v.has_write_sig {
            if n >= DISCOVERED_MAX {
                return None;
            }
            found[n] = v.target_id;
            n += 1;
        }
    }
    if n == 1 {
        Some(found[0])
    } else {
        None
    }
}

pub fn signed_count(vds: &[DiscoveredVd]) -> usize {
    vds.iter()
        .filter(|v| v.has_disk_table || v.has_write_sig)
        .count()
}

#[cfg(test)]
static FAIL_NEXT_COMMIT: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
pub fn fail_next_commit() {
    FAIL_NEXT_COMMIT.store(true, Ordering::Release);
}

fn commit(table: &DiskTable) -> bool {
    #[cfg(test)]
    if FAIL_NEXT_COMMIT.swap(false, Ordering::AcqRel) {
        return false;
    }
    let mut sector = [0u8; 512];
    if !encode_table(table, &mut sector) {
        return false;
    }
    if !decode_table(&sector).is_some_and(|back| back.count == table.count && back.gen == table.gen)
    {
        return false;
    }
    // Host tests stop at the encode check. UEFI writes the sector when a
    // VD is already armed, and treats an unarmed Mini as "not yet".
    crate::mgmt::megaraid::perc_write_disk_table(&sector)
}

/// The table sector SPA attach persists. `None` when the encode fails.
pub fn encoded_table() -> Option<[u8; 512]> {
    let table = with_table(|t| *t);
    let mut sector = [0u8; 512];
    if encode_table(&table, &mut sector) {
        Some(sector)
    } else {
        None
    }
}

/// Boot bind after the image copy. Does not write the table.
pub fn mark_attached(id: u8, bytes: u64) {
    TARGET.store(id, Ordering::Release);
    VD_BYTES.store(bytes, Ordering::Release);
    ATTACHED.store(true, Ordering::Release);
}

pub fn restore_table(table: DiskTable) {
    with_table(|t| *t = table);
}

pub fn clear_attach() {
    ATTACHED.store(false, Ordering::Release);
    TARGET.store(0, Ordering::Release);
    VD_BYTES.store(0, Ordering::Release);
    with_table(|t| *t = DiskTable::empty(MIB));
}

/// Disks the Guests list should show. Tagged system extents stay hidden.
pub fn copy_disks(out: &mut [(u64, u64)]) -> usize {
    with_table(|t| {
        let mut n = 0usize;
        for e in t.ents[..t.count as usize].iter() {
            if n >= out.len() {
                break;
            }
            if !guest_visible(e.flags) {
                continue;
            }
            out[n] = (e.spare_off, e.disk_bytes);
            n += 1;
        }
        n
    })
}

/// A carved disk the tail choice may boot. At least 64 MiB, inside the ceiling.
pub fn fits_attached(off: u64, bytes: u64) -> bool {
    if !attached() || bytes < DISK_MIN_MIB * MIB || off % ALIGN != 0 || bytes % ALIGN != 0 {
        return false;
    }
    let Some(cap) = ceiling() else {
        return false;
    };
    if off < data_start() {
        return false;
    }
    let Some(ent) = disk_ent_of(off) else {
        return false;
    };
    if ent.flags == DISK_FLAG_THIN {
        return ent.disk_bytes == bytes && off.saturating_add(THIN_TOKEN_BYTES) <= cap;
    }
    if off.saturating_add(bytes) > cap {
        return false;
    }
    ent.disk_bytes == bytes && ent.flags == DISK_FLAG_GUEST_DISK
}

fn disk_ent_of(off: u64) -> Option<DiskEnt> {
    with_table(|t| {
        t.ents[..t.count as usize]
            .iter()
            .copied()
            .find(|e| e.spare_off == off)
    })
}

/// Attach in memory. Refuses a second attach, a small VD, and a foreign GPT
/// unless `force` is set. Does not write VD LBA 0.
pub fn attach_vd(
    id: u8,
    bytes: u64,
    foreign: bool,
    raynu_sig: bool,
    force: bool,
) -> Result<(), &'static str> {
    if attached() {
        return Err("already_attached");
    }
    if !vd_size_usable(bytes) {
        return Err("too_small");
    }
    if foreign && !raynu_sig && !force {
        return Err("foreign_os");
    }
    let start = if crate::mgmt::megaraid::perc_image_boot_latched() {
        PERC_IMAGE_BYTES
    } else {
        MIB
    };
    let table = DiskTable::empty(start);
    if !commit(&table) {
        return Err("commit");
    }
    TARGET.store(id, Ordering::Release);
    VD_BYTES.store(bytes, Ordering::Release);
    with_table(|t| *t = table);
    ATTACHED.store(true, Ordering::Release);
    Ok(())
}

pub fn disk_known(off: u64) -> bool {
    with_table(|t| {
        t.ents[..t.count as usize]
            .iter()
            .any(|e| e.spare_off == off)
    })
}

pub fn disk_bytes_of(off: u64) -> Option<u64> {
    with_table(|t| {
        t.ents[..t.count as usize]
            .iter()
            .find(|e| e.spare_off == off)
            .map(|e| e.disk_bytes)
    })
}

pub fn data_start() -> u64 {
    with_table(|t| t.data_start_off)
}

fn ceiling() -> Option<u64> {
    datastore_ceiling(VD_BYTES.load(Ordering::Acquire))
}

pub fn busy(off: u64) -> bool {
    for slot in 0..crate::guest::slot::MAX_GUESTS {
        if !crate::guest::slot::is_on(slot) {
            continue;
        }
        let hit = crate::guest::slot::with_slot(slot, || {
            crate::mgmt::perc_boot_choice::armed_tail().is_some_and(|(o, _)| o == off)
        });
        if hit {
            return true;
        }
    }
    false
}

fn autostarted(off: u64) -> bool {
    crate::mgmt::guest_autostart::holds_offset(off)
}

fn shown_autostart(off: u64) -> bool {
    crate::mgmt::guest_autostart::shown()
        .entries
        .iter()
        .flatten()
        .any(|e| e.spare_off == off)
}

/// True when `off` is a carved guest disk marked as a template.
pub fn is_template(off: u64) -> bool {
    off != 0 && disk_ent_of(off).is_some_and(|e| e.flags == DISK_FLAG_TEMPLATE)
}

/// True when `off` is an unfinished clone destination.
pub fn is_cloning_extent(off: u64) -> bool {
    off != 0 && disk_ent_of(off).is_some_and(|e| e.flags == DISK_FLAG_CLONING)
}

fn clone_blocked(off: u64) -> bool {
    crate::mgmt::disk_clone::is_busy(off) || is_cloning_extent(off)
}

/// A disk with snapshots, or inside a snapshot job, keeps its shape.
fn snap_guard(off: u64) -> Result<(), &'static str> {
    if crate::mgmt::guest_snap::is_busy(off) {
        return Err("snapshotting");
    }
    if crate::mgmt::guest_snap::has_snapshots(off) {
        return Err("has_snapshots");
    }
    Ok(())
}

/// Carve the hidden extent that holds one B16 snapshot.
pub fn carve_snapshot(size_mib: u64) -> Result<DiskEnt, &'static str> {
    carve_with_flags(size_mib, DISK_FLAG_SNAPSHOT)
}

/// Size of the snapshot extent at `off`. `None` for any other extent.
pub fn snapshot_size(off: u64) -> Option<u64> {
    disk_ent_of(off)
        .filter(|e| e.flags == DISK_FLAG_SNAPSHOT)
        .map(|e| e.disk_bytes)
}

/// Offsets of every snapshot extent.
pub fn snapshot_extents() -> ([u64; DATASTORE_DISK_MAX], usize) {
    with_table(|t| {
        let mut out = [0u64; DATASTORE_DISK_MAX];
        let mut n = 0;
        for e in &t.ents[..t.count as usize] {
            if e.flags == DISK_FLAG_SNAPSHOT {
                out[n] = e.spare_off;
                n += 1;
            }
        }
        (out, n)
    })
}

/// Drop one snapshot extent. Refuses every other kind of extent.
pub fn delete_snapshot(off: u64) -> Result<(), &'static str> {
    if !attached() {
        return Err("unattached");
    }
    let Some(ent) = disk_ent_of(off) else {
        return Err("missing");
    };
    if ent.flags != DISK_FLAG_SNAPSHOT {
        return Err("not_snapshot");
    }
    if extent_lba0(off).is_none() {
        return Err("lba0");
    }
    if !crate::mgmt::megaraid::perc_zero_extent_header(off) {
        return Err("zero");
    }
    with_table(|t| {
        let n = t.count as usize;
        let Some(i) = t.ents[..n].iter().position(|e| e.spare_off == off) else {
            return Err("missing");
        };
        if t.ents[i].flags != DISK_FLAG_SNAPSHOT {
            return Err("not_snapshot");
        }
        let prev = *t;
        t.ents.copy_within(i + 1..n, i);
        t.ents[n - 1] = DiskEnt {
            spare_off: 0,
            disk_bytes: 0,
            flags: 0,
        };
        t.count -= 1;
        t.gen = t.gen.wrapping_add(1);
        if !commit(t) {
            *t = prev;
            return Err("commit");
        }
        Ok(())
    })?;
    crate::audit_log!(crate::audit::AuditEvent::DiskDeleted { spare_off: off });
    Ok(())
}

/// Size of a guest-visible disk. `None` when `off` is 0, missing, or hidden.
pub fn disk_size(off: u64) -> Option<u64> {
    if off == 0 {
        return None;
    }
    let ent = disk_ent_of(off)?;
    if guest_visible(ent.flags) {
        Some(ent.disk_bytes)
    } else {
        None
    }
}

/// Mark or clear [`DISK_FLAG_TEMPLATE`]. The table is committed atomically.
pub fn set_template(off: u64, on: bool) -> Result<(), &'static str> {
    if !attached() {
        return Err("unattached");
    }
    if off == 0 {
        return Err("protected");
    }
    if busy(off) {
        return Err("running");
    }
    if clone_blocked(off) {
        return Err("cloning");
    }
    if crate::mgmt::nfs_store::is_busy_disk(off) {
        return Err("nfs_busy");
    }
    if crate::mgmt::iscsi_store::is_busy_disk(off) {
        return Err("iscsi_busy");
    }
    snap_guard(off)?;
    if on && (autostarted(off) || shown_autostart(off)) {
        return Err("autostart");
    }
    with_table(|t| {
        let n = t.count as usize;
        let Some(i) = t.ents[..n].iter().position(|e| e.spare_off == off) else {
            return Err("missing");
        };
        if protected_flags(t.ents[i].flags) {
            return Err("protected_extent");
        }
        if t.ents[i].flags == DISK_FLAG_THIN {
            return Err("thin");
        }
        let prev = *t;
        t.ents[i].flags = if on {
            DISK_FLAG_TEMPLATE
        } else {
            DISK_FLAG_GUEST_DISK
        };
        t.gen = t.gen.wrapping_add(1);
        if !commit(t) {
            *t = prev;
            return Err("commit");
        }
        Ok(())
    })?;
    if on {
        // A template refuses the Tools routes, so it cannot keep one armed.
        crate::mgmt::guest_tools::forget(off);
    }
    Ok(())
}

/// Guest LBA 0 of a carved extent. Must be at least 2048 so VD LBA 0 is untouched.
pub fn extent_lba0(spare_off: u64) -> Option<u64> {
    if spare_off < 2048 * 512 || spare_off % 512 != 0 {
        return None;
    }
    Some(spare_off / 512)
}

/// Highest aligned offset that fits `need` below `ceiling`.
fn last_fit(table: &DiskTable, need: u64, ceiling: u64) -> Option<u64> {
    if need == 0 || need > ceiling {
        return None;
    }
    let mut end = ceiling;
    let n = table.count as usize;
    for e in table.ents[..n].iter().rev() {
        let start = end.checked_sub(need)? & !(ALIGN - 1);
        let occupied_end = e.spare_off.saturating_add(occ_bytes(*e));
        if start >= occupied_end
            && start >= table.data_start_off
            && start.saturating_add(need) <= end
        {
            return Some(start);
        }
        if e.spare_off < end {
            end = e.spare_off;
        }
    }
    let start = end.checked_sub(need)? & !(ALIGN - 1);
    if start >= table.data_start_off && start.saturating_add(need) <= end {
        Some(start)
    } else {
        None
    }
}

fn first_fit(table: &DiskTable, need: u64, ceiling: u64) -> Option<u64> {
    let mut cursor = table.data_start_off;
    if cursor % ALIGN != 0 {
        cursor = cursor.checked_add(ALIGN - 1)? & !(ALIGN - 1);
    }
    for e in &table.ents[..table.count as usize] {
        if cursor.saturating_add(need) <= e.spare_off {
            return Some(cursor);
        }
        let end = e.spare_off.saturating_add(occ_bytes(*e));
        if end > cursor {
            cursor = end;
            if cursor % ALIGN != 0 {
                cursor = cursor.saturating_add(ALIGN - 1) & !(ALIGN - 1);
            }
        }
    }
    if cursor.saturating_add(need) <= ceiling {
        Some(cursor)
    } else {
        None
    }
}

pub fn largest_gap(table: &DiskTable, ceiling: u64) -> u64 {
    let mut best = 0u64;
    let mut cursor = table.data_start_off;
    for e in &table.ents[..table.count as usize] {
        if e.spare_off > cursor {
            best = best.max(e.spare_off - cursor);
        }
        let end = e.spare_off.saturating_add(occ_bytes(*e));
        if end > cursor {
            cursor = end;
        }
    }
    if ceiling > cursor {
        best = best.max(ceiling - cursor);
    }
    best
}

/// Existing `DISK_FLAG_LARGE_ISO` extent, if the table holds one.
pub fn large_iso_extent() -> Option<(u64, u64)> {
    if !attached() {
        return None;
    }
    with_table(|t| {
        t.ents[..t.count as usize]
            .iter()
            .find(|e| e.flags == DISK_FLAG_LARGE_ISO)
            .map(|e| (e.spare_off, e.disk_bytes))
    })
}

/// Carve or reuse a top-down extent for an ISO larger than the high-end library.
pub fn ensure_large_iso_extent(iso_bytes: u64) -> Result<u64, &'static str> {
    if !attached() {
        return Err("unattached");
    }
    if iso_bytes == 0 || iso_bytes % 512 != 0 {
        return Err("align");
    }
    let need = iso_bytes.checked_add(ALIGN - 1).ok_or("align")? & !(ALIGN - 1);
    let cap = ceiling().ok_or("ceiling")?;
    with_table(|t| {
        if let Some(e) = t.ents[..t.count as usize]
            .iter()
            .find(|e| e.flags == DISK_FLAG_LARGE_ISO)
        {
            if e.disk_bytes >= need {
                return Ok(e.spare_off);
            }
            return Err("held");
        }
        if t.count as usize >= DATASTORE_DISK_MAX {
            return Err("full");
        }
        let Some(off) = last_fit(t, need, cap) else {
            return Err("full");
        };
        let prev = *t;
        let n = t.count as usize;
        t.ents[n] = DiskEnt {
            spare_off: off,
            disk_bytes: need,
            flags: DISK_FLAG_LARGE_ISO,
        };
        t.count += 1;
        t.gen = t.gen.wrapping_add(1);
        sort_table(t);
        if !commit(t) {
            *t = prev;
            return Err("commit");
        }
        Ok(off)
    })
}

/// Drop the large-ISO extent. Only the library clear path calls this.
pub fn delete_large_iso_extent() -> Result<(), &'static str> {
    if !attached() {
        return Err("unattached");
    }
    with_table(|t| {
        let n = t.count as usize;
        let Some(i) = t.ents[..n]
            .iter()
            .position(|e| e.flags == DISK_FLAG_LARGE_ISO)
        else {
            return Err("empty");
        };
        let prev = *t;
        for j in i..n - 1 {
            t.ents[j] = t.ents[j + 1];
        }
        t.ents[n - 1] = DiskEnt {
            spare_off: 0,
            disk_bytes: 0,
            flags: 0,
        };
        t.count -= 1;
        t.gen = t.gen.wrapping_add(1);
        if !commit(t) {
            *t = prev;
            return Err("commit");
        }
        Ok(())
    })
}

pub fn carve(mib: u64) -> Result<DiskEnt, &'static str> {
    carve_with_flags(mib, DISK_FLAG_GUEST_DISK)
}

fn carve_with_flags(mib: u64, flags: u32) -> Result<DiskEnt, &'static str> {
    if !attached() {
        return Err("unattached");
    }
    if mib < DISK_MIN_MIB {
        return Err("small");
    }
    let need = mib.checked_mul(MIB).ok_or("small")?;
    if need % ALIGN != 0 {
        return Err("align");
    }
    let cap = ceiling().ok_or("ceiling")?;
    let made = with_table(|t| {
        if t.count as usize >= DATASTORE_DISK_MAX {
            return Err("full");
        }
        let Some(off) = first_fit(t, need, cap) else {
            return Err("full");
        };
        let Some(lba) = extent_lba0(off) else {
            return Err("lba0");
        };
        if lba < 2048 {
            return Err("lba0");
        }
        let ent = DiskEnt {
            spare_off: off,
            disk_bytes: need,
            flags,
        };
        let prev = *t;
        let n = t.count as usize;
        t.ents[n] = ent;
        t.count += 1;
        t.gen = t.gen.wrapping_add(1);
        sort_table(t);
        if !crate::mgmt::megaraid::perc_zero_extent_header(off) {
            *t = prev;
            return Err("zero");
        }
        if !commit(t) {
            *t = prev;
            return Err("commit");
        }
        Ok(ent)
    })?;
    crate::audit_log!(crate::audit::AuditEvent::DiskCarved {
        spare_off: made.spare_off,
        disk_bytes: made.disk_bytes,
    });
    Ok(made)
}

/// Carve the hidden thin-pool extent. `pool_mib` is at least 64.
pub fn carve_thin_pool(mib: u64) -> Result<DiskEnt, &'static str> {
    if thin_pool_extent().is_some() {
        return Err("exists");
    }
    carve_with_flags(mib, DISK_FLAG_THIN_POOL)
}

/// Place a 1 MiB token for a thin disk. `virtual_bytes` is the guest size.
pub fn insert_thin_disk(virtual_bytes: u64) -> Result<DiskEnt, &'static str> {
    if !attached() {
        return Err("unattached");
    }
    if virtual_bytes < DISK_MIN_MIB * MIB || virtual_bytes % ALIGN != 0 {
        return Err("small");
    }
    let cap = ceiling().ok_or("ceiling")?;
    let made = with_table(|t| {
        if t.count as usize >= DATASTORE_DISK_MAX {
            return Err("full");
        }
        let Some(off) = first_fit(t, THIN_TOKEN_BYTES, cap) else {
            return Err("full");
        };
        let Some(lba) = extent_lba0(off) else {
            return Err("lba0");
        };
        if lba < 2048 {
            return Err("lba0");
        }
        let ent = DiskEnt {
            spare_off: off,
            disk_bytes: virtual_bytes,
            flags: DISK_FLAG_THIN,
        };
        let prev = *t;
        let n = t.count as usize;
        t.ents[n] = ent;
        t.count += 1;
        t.gen = t.gen.wrapping_add(1);
        sort_table(t);
        if !crate::mgmt::megaraid::perc_zero_extent_header(off) {
            *t = prev;
            return Err("zero");
        }
        if !commit(t) {
            *t = prev;
            return Err("commit");
        }
        Ok(ent)
    })?;
    crate::audit_log!(crate::audit::AuditEvent::DiskCarved {
        spare_off: made.spare_off,
        disk_bytes: made.disk_bytes,
    });
    Ok(made)
}

/// Drop a thin-disk table token without touching the thin pool map.
pub fn drop_thin_disk_token(off: u64) -> Result<(), &'static str> {
    if !attached() {
        return Err("unattached");
    }
    with_table(|t| {
        let n = t.count as usize;
        let Some(i) = t.ents[..n].iter().position(|e| e.spare_off == off) else {
            return Err("missing");
        };
        if t.ents[i].flags != DISK_FLAG_THIN {
            return Err("not_thin");
        }
        let prev = *t;
        t.ents.copy_within(i + 1..n, i);
        t.ents[n - 1] = DiskEnt {
            spare_off: 0,
            disk_bytes: 0,
            flags: 0,
        };
        t.count -= 1;
        t.gen = t.gen.wrapping_add(1);
        if !commit(t) {
            *t = prev;
            return Err("commit");
        }
        Ok(())
    })
}

/// Live `DISK_FLAG_THIN` offsets.
pub fn thin_disk_offs() -> ([u64; DATASTORE_DISK_MAX], usize) {
    with_table(|t| {
        let mut out = [0u64; DATASTORE_DISK_MAX];
        let mut n = 0usize;
        for e in t.ents[..t.count as usize].iter() {
            if e.flags == DISK_FLAG_THIN {
                out[n] = e.spare_off;
                n += 1;
            }
        }
        (out, n)
    })
}

/// Drop the hidden thin-pool extent. Refuses while any thin disk remains.
pub fn delete_thin_pool_extent(off: u64) -> Result<(), &'static str> {
    if !attached() {
        return Err("unattached");
    }
    if any_thin_disk() {
        return Err("busy");
    }
    let Some(ent) = disk_ent_of(off) else {
        return Err("missing");
    };
    if ent.flags != DISK_FLAG_THIN_POOL {
        return Err("not_pool");
    }
    if !crate::mgmt::megaraid::perc_zero_extent_header(off) {
        return Err("zero");
    }
    with_table(|t| {
        let n = t.count as usize;
        let Some(i) = t.ents[..n].iter().position(|e| e.spare_off == off) else {
            return Err("missing");
        };
        if t.ents[i].flags != DISK_FLAG_THIN_POOL {
            return Err("not_pool");
        }
        let prev = *t;
        t.ents.copy_within(i + 1..n, i);
        t.ents[n - 1] = DiskEnt {
            spare_off: 0,
            disk_bytes: 0,
            flags: 0,
        };
        t.count -= 1;
        t.gen = t.gen.wrapping_add(1);
        if !commit(t) {
            *t = prev;
            return Err("commit");
        }
        Ok(())
    })?;
    crate::audit_log!(crate::audit::AuditEvent::DiskDeleted { spare_off: off });
    Ok(())
}

/// Carve a destination that stays unbootable until [`finish_cloning`].
pub fn carve_cloning(mib: u64) -> Result<DiskEnt, &'static str> {
    carve_with_flags(mib, DISK_FLAG_CLONING)
}

/// Flip a finished clone destination to a writable guest disk.
pub fn finish_cloning(off: u64) -> Result<(), &'static str> {
    if !attached() {
        return Err("unattached");
    }
    with_table(|t| {
        let n = t.count as usize;
        let Some(i) = t.ents[..n].iter().position(|e| e.spare_off == off) else {
            return Err("missing");
        };
        if t.ents[i].flags != DISK_FLAG_CLONING {
            return Err("cloning");
        }
        let prev = *t;
        t.ents[i].flags = DISK_FLAG_GUEST_DISK;
        t.gen = t.gen.wrapping_add(1);
        if !commit(t) {
            *t = prev;
            return Err("commit");
        }
        Ok(())
    })
}

fn sort_table(t: &mut DiskTable) {
    let n = t.count as usize;
    for i in 1..n {
        let mut j = i;
        while j > 0 && t.ents[j].spare_off < t.ents[j - 1].spare_off {
            t.ents.swap(j, j - 1);
            j -= 1;
        }
    }
}

pub fn grow(off: u64, mib: u64) -> Result<u64, &'static str> {
    if !attached() {
        return Err("unattached");
    }
    if off == 0 {
        return Err("protected");
    }
    if busy(off) {
        return Err("running");
    }
    if is_template(off) {
        return Err("template");
    }
    if is_thin_disk(off) {
        return Err("thin");
    }
    if clone_blocked(off) {
        return Err("cloning");
    }
    if crate::mgmt::backup::is_busy(off) {
        return Err("backing_up");
    }
    if crate::mgmt::nfs_store::is_busy_disk(off) {
        return Err("nfs_busy");
    }
    if crate::mgmt::iscsi_store::is_busy_disk(off) {
        return Err("iscsi_busy");
    }
    snap_guard(off)?;
    let need = mib.checked_mul(MIB).ok_or("small")?;
    let cap = ceiling().ok_or("ceiling")?;
    let grown = with_table(|t| {
        let n = t.count as usize;
        let Some(i) = t.ents[..n].iter().position(|e| e.spare_off == off) else {
            return Err("missing");
        };
        if protected_flags(t.ents[i].flags) {
            return Err("protected_extent");
        }
        if t.ents[i].flags == DISK_FLAG_THIN {
            return Err("thin");
        }
        if need <= t.ents[i].disk_bytes {
            return Err("shrink");
        }
        let next = if i + 1 < n {
            t.ents[i + 1].spare_off
        } else {
            cap
        };
        if off.saturating_add(need) > next {
            return Err("nospace");
        }
        let old = t.ents[i].disk_bytes;
        let old_gen = t.gen;
        t.ents[i].disk_bytes = need;
        t.gen = t.gen.wrapping_add(1);
        if !commit(t) {
            t.ents[i].disk_bytes = old;
            t.gen = old_gen;
            return Err("commit");
        }
        Ok(need)
    })?;
    crate::audit_log!(crate::audit::AuditEvent::DiskGrown {
        spare_off: off,
        disk_bytes: grown,
    });
    Ok(grown)
}

pub fn delete_disk(off: u64) -> Result<(), &'static str> {
    if !attached() {
        return Err("unattached");
    }
    if off == 0 {
        return Err("protected");
    }
    if crate::mgmt::guest_snap::is_busy(off) {
        return Err("snapshotting");
    }
    if busy(off) {
        return Err("running");
    }
    if is_template(off) {
        return Err("template");
    }
    if crate::mgmt::disk_clone::is_busy(off) {
        return Err("cloning");
    }
    if crate::mgmt::backup::is_busy(off) {
        return Err("backing_up");
    }
    if crate::mgmt::nfs_store::is_busy_disk(off) {
        return Err("nfs_busy");
    }
    if crate::mgmt::iscsi_store::is_busy_disk(off) {
        return Err("iscsi_busy");
    }
    if crate::mgmt::guest_snap::has_snapshots(off) {
        return Err("has_snapshots");
    }
    if autostarted(off) {
        return Err("autostart");
    }
    if disk_ent_of(off).is_some_and(|e| protected_flags(e.flags)) {
        return Err("protected_extent");
    }
    let was_thin = is_thin_disk(off);
    let Some(lba) = extent_lba0(off) else {
        return Err("lba0");
    };
    if lba < 2048 {
        return Err("lba0");
    }
    if !crate::mgmt::megaraid::perc_zero_extent_header(off) {
        return Err("zero");
    }
    with_table(|t| {
        let n = t.count as usize;
        let Some(i) = t.ents[..n].iter().position(|e| e.spare_off == off) else {
            return Err("missing");
        };
        if protected_flags(t.ents[i].flags) {
            return Err("protected_extent");
        }
        let prev = *t;
        for j in i + 1..n {
            t.ents[j - 1] = t.ents[j];
        }
        t.count -= 1;
        t.gen = t.gen.wrapping_add(1);
        if !commit(t) {
            *t = prev;
            return Err("commit");
        }
        Ok(())
    })?;
    crate::audit_log!(crate::audit::AuditEvent::DiskDeleted { spare_off: off });
    if was_thin {
        if crate::mgmt::thin_store::reclaim_disk(off).is_err() {
            #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
            crate::boot::serial::write_line_nowait("boot: C12 thin reclaim failed");
        }
    }
    crate::mgmt::guest_tools::forget(off);
    if crate::mgmt::cloud_init::remove(off).is_some() {
        crate::mgmt::megaraid::flush_seeds();
    }
    crate::mgmt::guest_cpu::remove(off);
    crate::mgmt::megaraid::flush_guest_cpu();
    crate::mgmt::guest_pin::forget(off);
    crate::mgmt::guest_quota::forget(off);
    crate::mgmt::guest_name::forget(off);
    crate::mgmt::backup::forget_disk(off);
    Ok(())
}

pub fn adopt_found(found: &[(u64, u64)]) {
    let start = with_table(|t| t.data_start_off);
    adopt_found_with_start(start, found);
}

/// First boot of an attached VD. Fills the table and does not write it.
pub fn adopt_found_with_start(start: u64, found: &[(u64, u64)]) {
    with_table(|t| {
        *t = DiskTable::empty(start);
        for (off, bytes) in found.iter().take(DATASTORE_DISK_MAX) {
            if *off == 0 || *bytes == 0 {
                continue;
            }
            let n = t.count as usize;
            t.ents[n] = DiskEnt {
                spare_off: *off,
                disk_bytes: *bytes,
                flags: 0,
            };
            t.count += 1;
        }
        sort_table(t);
    });
}

fn put(buf: &mut [u8], n: &mut usize, s: &[u8]) -> bool {
    if *n + s.len() > buf.len() {
        return false;
    }
    buf[*n..*n + s.len()].copy_from_slice(s);
    *n += s.len();
    true
}

fn put_u64(buf: &mut [u8], n: &mut usize, mut v: u64) -> bool {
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
}

pub fn disks_json(buf: &mut [u8]) -> usize {
    let mut n = 0usize;
    let (target, bytes, start, cap, table) = with_table(|t| {
        (
            TARGET.load(Ordering::Acquire),
            VD_BYTES.load(Ordering::Acquire),
            t.data_start_off,
            ceiling().unwrap_or(0),
            *t,
        )
    });
    let used = table.ents[..table.count as usize]
        .iter()
        .fold(0u64, |a, e| a.saturating_add(occ_bytes(*e)));
    let free = cap.saturating_sub(start).saturating_sub(used);
    let gap = largest_gap(&table, cap);
    if !put(buf, &mut n, b"{\"ok\":true,\"attached\":") {
        return 0;
    }
    if !put(buf, &mut n, if attached() { b"true" } else { b"false" }) {
        return 0;
    }
    if !put(buf, &mut n, b",\"target_id\":") || !put_u64(buf, &mut n, u64::from(target)) {
        return 0;
    }
    if !put(buf, &mut n, b",\"vd_bytes\":") || !put_u64(buf, &mut n, bytes) {
        return 0;
    }
    if !put(buf, &mut n, b",\"data_start_off\":") || !put_u64(buf, &mut n, start) {
        return 0;
    }
    if !put(buf, &mut n, b",\"datastore_ceiling\":") || !put_u64(buf, &mut n, cap) {
        return 0;
    }
    if !put(buf, &mut n, b",\"used_bytes\":") || !put_u64(buf, &mut n, used) {
        return 0;
    }
    if !put(buf, &mut n, b",\"free_bytes\":") || !put_u64(buf, &mut n, free) {
        return 0;
    }
    if !put(buf, &mut n, b",\"largest_gap_bytes\":") || !put_u64(buf, &mut n, gap) {
        return 0;
    }
    if !put(buf, &mut n, b",\"disks\":[") {
        return 0;
    }
    let mut shown = 0usize;
    for (i, e) in table.ents[..table.count as usize].iter().enumerate() {
        if !guest_visible(e.flags) {
            continue;
        }
        if shown > 0 && !put(buf, &mut n, b",") {
            return 0;
        }
        shown += 1;
        let max_grow = {
            let active = &table.ents[..table.count as usize];
            let next = active.get(i + 1).map(|x| x.spare_off).unwrap_or(cap);
            next.saturating_sub(e.spare_off) / MIB
        };
        if !put(buf, &mut n, b"{\"off\":") || !put_u64(buf, &mut n, e.spare_off) {
            return 0;
        }
        if !put(buf, &mut n, b",\"bytes\":") || !put_u64(buf, &mut n, e.disk_bytes) {
            return 0;
        }
        if !put(buf, &mut n, b",\"mib\":") || !put_u64(buf, &mut n, e.disk_bytes / MIB) {
            return 0;
        }
        if !put(buf, &mut n, b",\"max_grow_mib\":") || !put_u64(buf, &mut n, max_grow) {
            return 0;
        }
        let run = busy(e.spare_off);
        let auto = autostarted(e.spare_off);
        if !put(
            buf,
            &mut n,
            if run {
                b",\"running\":true"
            } else {
                b",\"running\":false"
            },
        ) {
            return 0;
        }
        if !put(
            buf,
            &mut n,
            if auto {
                b",\"autostart\":true"
            } else {
                b",\"autostart\":false"
            },
        ) {
            return 0;
        }
        if !put(
            buf,
            &mut n,
            if e.flags == DISK_FLAG_TEMPLATE {
                b",\"template\":true"
            } else {
                b",\"template\":false"
            },
        ) {
            return 0;
        }
        if !put(
            buf,
            &mut n,
            if clone_blocked(e.spare_off) {
                b",\"cloning\":true"
            } else {
                b",\"cloning\":false"
            },
        ) {
            return 0;
        }
        if !put(
            buf,
            &mut n,
            if crate::mgmt::disk_clone::is_busy(e.spare_off) {
                b",\"clone_active\":true}"
            } else {
                b",\"clone_active\":false}"
            },
        ) {
            return 0;
        }
    }
    if !put(buf, &mut n, b"]}") {
        return 0;
    }
    n
}

pub fn vds_json(buf: &mut [u8]) -> usize {
    let nfound = crate::mgmt::megaraid::discovered_len();
    let vds = crate::mgmt::megaraid::discovered_snapshot();
    let mut n = 0usize;
    let att = attached_target().map(|(id, _)| id);
    if !put(buf, &mut n, b"{\"ok\":true,\"attached_target\":") {
        return 0;
    }
    match att {
        Some(id) => {
            if !put_u64(buf, &mut n, u64::from(id)) {
                return 0;
            }
        }
        None => {
            if !put(buf, &mut n, b"null") {
                return 0;
            }
        }
    }
    if !put(buf, &mut n, b",\"vds\":[") {
        return 0;
    }
    for (i, v) in vds.iter().take(nfound).enumerate() {
        if i > 0 && !put(buf, &mut n, b",") {
            return 0;
        }
        let raynu = v.has_disk_table || v.has_write_sig;
        let eligible = vd_size_usable(v.size_bytes);
        if !put(buf, &mut n, b"{\"target_id\":") || !put_u64(buf, &mut n, u64::from(v.target_id)) {
            return 0;
        }
        if !put(buf, &mut n, b",\"bytes\":") || !put_u64(buf, &mut n, v.size_bytes) {
            return 0;
        }
        if !put(buf, &mut n, b",\"gib\":")
            || !put_u64(buf, &mut n, v.size_bytes / (1024 * 1024 * 1024))
        {
            return 0;
        }
        if !put(
            buf,
            &mut n,
            if raynu {
                b",\"has_raynu_sig\":true"
            } else {
                b",\"has_raynu_sig\":false"
            },
        ) || !put(
            buf,
            &mut n,
            if v.has_foreign_gpt {
                b",\"has_foreign_gpt\":true"
            } else {
                b",\"has_foreign_gpt\":false"
            },
        ) || !put(
            buf,
            &mut n,
            if v.attached {
                b",\"attached\":true"
            } else {
                b",\"attached\":false"
            },
        ) || !put(
            buf,
            &mut n,
            if eligible {
                b",\"eligible\":true}"
            } else {
                b",\"eligible\":false}"
            },
        ) {
            return 0;
        }
    }
    if !put(buf, &mut n, b"]}") {
        return 0;
    }
    n
}

pub enum StoreHttp {
    NotMine,
    Unauthorized,
    Json {
        status: u16,
        len: usize,
        body: [u8; 4096],
    },
}

/// `GET /perc/vds`, `POST /perc/vds/{id}/attach`, `POST /perc/vds/{id}/attach/force`,
/// `GET /perc/disks`, `POST /perc/disks/create/{mib}`, `POST /perc/disks/{off}/grow/{mib}`,
/// `POST /perc/disks/{off}/delete`, `POST /perc/disks/{off}/install`,
/// `POST /perc/disks/{off}/template`, `POST /perc/disks/{off}/untemplate`.
/// `POST /perc/disks/{off}/clone` and `POST /perc/disks/{off}/snapshots`
/// are owned by the guest catalog.
pub fn disk_store_rest(method: RestMethod, path: &str, auth: bool) -> StoreHttp {
    if path.starts_with("/perc/disks/")
        && (path.ends_with("/clone")
            || path.ends_with("/snapshots")
            || crate::mgmt::disk_xfer::is_xfer_path(path))
    {
        return StoreHttp::NotMine;
    }
    let mine = path == "/perc/vds"
        || path.starts_with("/perc/vds/")
        || path == "/perc/disks"
        || path.starts_with("/perc/disks/");
    if !mine {
        return StoreHttp::NotMine;
    }
    if !auth {
        return StoreHttp::Unauthorized;
    }
    let mut body = [0u8; 4096];
    if method == RestMethod::Get && path == "/perc/vds" {
        let len = vds_json(&mut body);
        return StoreHttp::Json {
            status: 200,
            len,
            body,
        };
    }
    if method == RestMethod::Get && path == "/perc/disks" {
        let len = disks_json(&mut body);
        return StoreHttp::Json {
            status: 200,
            len,
            body,
        };
    }
    if method != RestMethod::Post {
        return json_reason(400, "method", &mut body);
    }
    if let Some(rest) = path.strip_prefix("/perc/vds/") {
        return attach_http(rest, &mut body);
    }
    if let Some(mib) = path
        .strip_prefix("/perc/disks/create/")
        .and_then(|s| s.parse::<u64>().ok())
    {
        return match carve(mib) {
            Ok(e) => {
                let len = carved_json(&mut body, &e);
                StoreHttp::Json {
                    status: 200,
                    len,
                    body,
                }
            }
            Err("unattached") => json_reason(409, "unattached", &mut body),
            Err("full") => json_reason(409, "full", &mut body),
            Err(_) => json_reason(400, "bad", &mut body),
        };
    }
    if let Some(rest) = path.strip_prefix("/perc/disks/") {
        return disk_post(rest, &mut body);
    }
    json_reason(404, "unknown", &mut body)
}

fn attach_http(rest: &str, body: &mut [u8; 4096]) -> StoreHttp {
    let force = rest.ends_with("/attach/force");
    let id_s = rest
        .trim_end_matches("/attach/force")
        .trim_end_matches("/attach");
    if !(rest.ends_with("/attach") || force) {
        return json_reason(404, "unknown", body);
    }
    let Ok(id) = id_s.parse::<u8>() else {
        return json_reason(404, "unknown", body);
    };
    let Some(vd) = crate::mgmt::megaraid::discovered_snapshot()
        .into_iter()
        .find(|v| v.target_id == id)
    else {
        return json_reason(404, "unknown", body);
    };
    let raynu = vd.has_disk_table || vd.has_write_sig;
    match attach_vd(id, vd.size_bytes, vd.has_foreign_gpt, raynu, force) {
        Ok(()) => {
            let Some(sector) = encoded_table() else {
                clear_attach();
                return json_reason(409, "commit", body);
            };
            if !crate::mgmt::megaraid::perc_attach_vd_live(id, vd.size_bytes, &sector) {
                clear_attach();
                return json_reason(409, "commit", body);
            }
            crate::mgmt::megaraid::note_attached_target(id);
            json_reason(200, "attached", body)
        }
        Err("already_attached") => json_reason(409, "already_attached", body),
        Err("too_small") => json_reason(409, "too_small", body),
        Err("foreign_os") => json_reason(409, "foreign_os", body),
        Err(_) => json_reason(409, "refused", body),
    }
}

fn disk_post(rest: &str, body: &mut [u8; 4096]) -> StoreHttp {
    let Some((off_s, action)) = rest.split_once('/') else {
        return json_reason(404, "unknown", body);
    };
    let Ok(off) = off_s.parse::<u64>() else {
        return json_reason(404, "unknown", body);
    };
    if action == "delete" {
        return match delete_disk(off) {
            Ok(()) => json_reason(200, "deleted", body),
            Err("protected") => json_reason(409, "protected", body),
            Err("running") => json_reason(409, "running", body),
            Err("template") => json_reason(409, "template", body),
            Err("cloning") => json_reason(409, "cloning", body),
            Err("backing_up") => json_reason(409, "backing_up", body),
            Err("nfs_busy") => json_reason(409, "nfs_busy", body),
            Err("iscsi_busy") => json_reason(409, "iscsi_busy", body),
            Err("has_snapshots") => json_reason(409, "has_snapshots", body),
            Err("snapshotting") => json_reason(409, "snapshotting", body),
            Err("autostart") => json_reason(409, "autostart", body),
            Err("missing") => json_reason(404, "missing", body),
            Err(_) => json_reason(409, "refused", body),
        };
    }
    if action == "install" {
        if !disk_known(off) {
            return json_reason(404, "missing", body);
        }
        if crate::mgmt::backup::is_busy(off) {
            return json_reason(409, "backing_up", body);
        }
        if crate::mgmt::nfs_store::is_busy_disk(off) {
            return json_reason(409, "nfs_busy", body);
        }
        if crate::mgmt::iscsi_store::is_busy_disk(off) {
            return json_reason(409, "iscsi_busy", body);
        }
        if is_template(off) {
            return json_reason(409, "template", body);
        }
        if clone_blocked(off) {
            return json_reason(409, "cloning", body);
        }
        if crate::mgmt::guest_snap::is_busy(off) {
            return json_reason(409, "snapshotting", body);
        }
        if snapshot_size(off).is_some() {
            return json_reason(409, "protected_extent", body);
        }
        if !crate::mgmt::iso_library::library_complete() {
            return json_reason(409, "noiso", body);
        }
        if busy(off) {
            return json_reason(409, "running", body);
        }
        if let Some((_need, _online)) = crate::mgmt::guest_cpu::start_refusal(off) {
            return json_reason(409, "cpu", body);
        }
        if crate::mgmt::guest_cpu::ram_refusal(off) {
            return json_reason(409, "ram_cap", body);
        }
        let Some(slot) = crate::mgmt::guest_slots::free_slot() else {
            return json_reason(409, "busy", body);
        };
        let bytes = disk_bytes_of(off).unwrap_or(0);
        let spare = VD_BYTES.load(Ordering::Acquire);
        let installed = crate::mgmt::megaraid::perc_image_boot_latched() || attached();
        let accepted = crate::guest::slot::with_slot(slot, || {
            let _ = crate::mgmt::perc_boot_choice::rearm_guest_after_stop();
            let applied =
                crate::mgmt::perc_boot_choice::apply_tail_choice(installed, spare, off, bytes);
            if !matches!(
                applied,
                crate::mgmt::perc_boot_choice::PercChoiceApply::Accepted
            ) {
                return false;
            }
            crate::mgmt::guest_cpu::on_accepted_start(off);
            crate::mgmt::guest_nic_start::on_accepted_start(off);
            crate::mgmt::cloud_init::on_accepted_start(off);
            let _ = crate::mgmt::iso_library::choose_held_library();
            crate::boot::raynu_f_flag::request_from_spa();
            crate::mgmt::perc_boot_choice::note_perc_relaunch();
            true
        });
        return if accepted {
            json_install(slot, body)
        } else {
            json_reason(409, "install", body)
        };
    }
    if action == "template" || action == "untemplate" {
        let on = action == "template";
        return match set_template(off, on) {
            Ok(()) => json_template(off, on, body),
            Err("missing") => json_reason(404, "missing", body),
            Err("nfs_busy") => json_reason(409, "nfs_busy", body),
            Err("iscsi_busy") => json_reason(409, "iscsi_busy", body),
            Err(reason) => json_reason(409, reason, body),
        };
    }
    if let Some(mib_s) = action.strip_prefix("grow/") {
        let Ok(mib) = mib_s.parse::<u64>() else {
            return json_reason(400, "bad", body);
        };
        return match grow(off, mib) {
            Ok(_) => json_reason(200, "grown", body),
            Err("missing") => json_reason(404, "missing", body),
            Err("protected") => json_reason(409, "protected", body),
            Err("running") => json_reason(409, "running", body),
            Err("template") => json_reason(409, "template", body),
            Err("thin") => json_reason(409, "thin", body),
            Err("cloning") => json_reason(409, "cloning", body),
            Err("backing_up") => json_reason(409, "backing_up", body),
            Err("nfs_busy") => json_reason(409, "nfs_busy", body),
            Err("iscsi_busy") => json_reason(409, "iscsi_busy", body),
            Err("has_snapshots") => json_reason(409, "has_snapshots", body),
            Err("snapshotting") => json_reason(409, "snapshotting", body),
            Err("shrink") => json_reason(400, "shrink", body),
            Err("nospace") => json_reason(409, "nospace", body),
            Err(_) => json_reason(409, "refused", body),
        };
    }
    json_reason(404, "unknown", body)
}

fn json_install(slot: usize, body: &mut [u8; 4096]) -> StoreHttp {
    let mut n = 0usize;
    let _ = put(
        body,
        &mut n,
        b"{\"ok\":true,\"reason\":\"install\",\"slot\":",
    );
    let _ = put_u64(body, &mut n, slot as u64);
    let _ = put(body, &mut n, b"}");
    StoreHttp::Json {
        status: 200,
        len: n,
        body: *body,
    }
}

fn json_template(off: u64, on: bool, body: &mut [u8; 4096]) -> StoreHttp {
    let mut n = 0usize;
    let _ = put(body, &mut n, b"{\"ok\":true,\"off\":");
    let _ = put_u64(body, &mut n, off);
    let _ = put(
        body,
        &mut n,
        if on {
            b",\"template\":true}"
        } else {
            b",\"template\":false}"
        },
    );
    StoreHttp::Json {
        status: 200,
        len: n,
        body: *body,
    }
}

fn json_reason(status: u16, reason: &str, body: &mut [u8; 4096]) -> StoreHttp {
    let mut n = 0usize;
    let _ = put(body, &mut n, b"{\"ok\":");
    let _ = put(body, &mut n, if status == 200 { b"true" } else { b"false" });
    let _ = put(body, &mut n, b",\"reason\":\"");
    let _ = put(body, &mut n, reason.as_bytes());
    let _ = put(body, &mut n, b"\"}");
    StoreHttp::Json {
        status,
        len: n,
        body: *body,
    }
}

fn carved_json(body: &mut [u8; 4096], e: &DiskEnt) -> usize {
    let mut n = 0usize;
    let _ = put(body, &mut n, b"{\"ok\":true,\"off\":");
    let _ = put_u64(body, &mut n, e.spare_off);
    let _ = put(body, &mut n, b",\"bytes\":");
    let _ = put_u64(body, &mut n, e.disk_bytes);
    let _ = put(body, &mut n, b"}");
    n
}

/// Find or carve the single 1 MiB NVRAM pool below the datastore ceiling.
pub fn ensure_nvram_pool() -> Result<u64, &'static str> {
    if !attached() {
        return Err("unattached");
    }
    if let Some(off) = nvram_pool_off() {
        return Ok(off);
    }
    let cap = ceiling().ok_or("ceiling")?;
    let made = with_table(|t| {
        if let Some(off) = t.ents[..t.count as usize]
            .iter()
            .find(|e| e.flags == DISK_FLAG_NVRAM_POOL)
            .map(|e| e.spare_off)
        {
            return Ok(off);
        }
        if t.count as usize >= DATASTORE_DISK_MAX {
            return Err("full");
        }
        let Some(off) = last_fit(t, NVRAM_POOL_BYTES, cap) else {
            return Err("full");
        };
        // Lock order matches `commit()`: `disk_store::LOCK` then PercLock.
        // `nvram_zero_slot_headers_at` takes PercLock per 512-byte sector
        // and releases it before the next sector. GuestLock is not held.
        if !nvram_zero_slot_headers_at(off) {
            return Err("zero");
        }
        let ent = DiskEnt {
            spare_off: off,
            disk_bytes: NVRAM_POOL_BYTES,
            flags: DISK_FLAG_NVRAM_POOL,
        };
        let prev = *t;
        let n = t.count as usize;
        t.ents[n] = ent;
        t.count += 1;
        t.gen = t.gen.wrapping_add(1);
        sort_table(t);
        if !commit(t) {
            *t = prev;
            return Err("commit");
        }
        Ok(off)
    })?;
    Ok(made)
}

pub fn nvram_pool_off() -> Option<u64> {
    with_table(|t| {
        t.ents[..t.count as usize]
            .iter()
            .find(|e| e.flags == DISK_FLAG_NVRAM_POOL)
            .map(|e| e.spare_off)
    })
}

/// LBA of one 64 KiB NVRAM slot. `disk_store::LOCK` is released before return.
pub fn nvram_slot_lba(idx: usize) -> Option<u64> {
    if idx >= 16 {
        return None;
    }
    let base = nvram_pool_off()?;
    Some((base + idx as u64 * NVRAM_SLOT_BYTES) / 512)
}

#[cfg(test)]
static TEST_NVRAM: std::sync::Mutex<[u8; 1024 * 1024]> = std::sync::Mutex::new([0; 1024 * 1024]);

/// Read one 64 KiB NVRAM slot. PercLock is taken by the spare READ, outside
/// `disk_store::LOCK`.
pub fn nvram_read_slot(idx: usize, out: &mut [u8]) -> bool {
    if idx >= 16 || out.len() < NVRAM_SLOT_BYTES as usize {
        return false;
    }
    #[cfg(test)]
    {
        let g = TEST_NVRAM.lock().unwrap_or_else(|e| e.into_inner());
        let at = idx * NVRAM_SLOT_BYTES as usize;
        out[..NVRAM_SLOT_BYTES as usize].copy_from_slice(&g[at..at + NVRAM_SLOT_BYTES as usize]);
        true
    }
    #[cfg(not(test))]
    {
        let Some(base) = nvram_pool_off() else {
            return false;
        };
        let off = base + idx as u64 * NVRAM_SLOT_BYTES;
        crate::mgmt::megaraid::perc_spare_read(off / 512, &mut out[..NVRAM_SLOT_BYTES as usize])
    }
}

/// Read the 512-byte header sector of one NVRAM pool slot.
pub fn nvram_read_slot_header(idx: usize, out: &mut [u8; 512]) -> bool {
    if idx >= 16 {
        return false;
    }
    #[cfg(test)]
    {
        let g = TEST_NVRAM.lock().unwrap_or_else(|e| e.into_inner());
        let at = idx * NVRAM_SLOT_BYTES as usize;
        out.copy_from_slice(&g[at..at + 512]);
        true
    }
    #[cfg(not(test))]
    {
        let Some(base) = nvram_pool_off() else {
            return false;
        };
        let off = base + idx as u64 * NVRAM_SLOT_BYTES;
        crate::mgmt::megaraid::perc_spare_read(off / 512, out)
    }
}

/// Zero the first sector of each 64 KiB pool slot so stale bytes are not
/// mistaken for a `RAYNUVAR` header.
fn nvram_zero_slot_headers_at(base: u64) -> bool {
    #[cfg(test)]
    {
        let mut g = TEST_NVRAM.lock().unwrap_or_else(|e| e.into_inner());
        for idx in 0..16usize {
            let at = idx * NVRAM_SLOT_BYTES as usize;
            g[at..at + 512].fill(0);
        }
        let _ = base;
        true
    }
    #[cfg(not(test))]
    {
        let zero = [0u8; 512];
        for idx in 0..16u64 {
            let off = base + idx * NVRAM_SLOT_BYTES;
            if !crate::mgmt::megaraid::perc_spare_write(off / 512, &zero) {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
pub fn reset_nvram_for_test() {
    let mut g = TEST_NVRAM.lock().unwrap_or_else(|e| e.into_inner());
    g.fill(0);
}

/// Write one 64 KiB NVRAM slot. Does not hold `disk_store::LOCK`.
pub fn nvram_write_slot(idx: usize, img: &[u8]) -> bool {
    if idx >= 16 || img.len() < NVRAM_SLOT_BYTES as usize {
        return false;
    }
    #[cfg(test)]
    {
        let mut g = TEST_NVRAM.lock().unwrap_or_else(|e| e.into_inner());
        let at = idx * NVRAM_SLOT_BYTES as usize;
        g[at..at + NVRAM_SLOT_BYTES as usize].copy_from_slice(&img[..NVRAM_SLOT_BYTES as usize]);
        true
    }
    #[cfg(not(test))]
    {
        let Some(base) = nvram_pool_off() else {
            return false;
        };
        let off = base + idx as u64 * NVRAM_SLOT_BYTES;
        crate::mgmt::megaraid::perc_spare_write(off / 512, &img[..NVRAM_SLOT_BYTES as usize])
    }
}

/// True when `disk_table_lba` is the sector this table uses.
pub fn table_lba_matches(vd_bytes: u64) -> bool {
    disk_table_lba(vd_bytes).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }
    use crate::mgmt::megaraid::{
        datastore_last_lba, disk_table_lba, iso_meta_lba, vd_size_usable, DiscoveredVd,
        HIGH_META_RESERVE, IRON_LD1_BYTES,
    };

    fn gib(n: u64) -> u64 {
        n * 1024 * 1024 * 1024
    }
    fn tib(n: u64) -> u64 {
        n * 1024 * gib(1)
    }

    #[test]
    fn eligible_sizes_and_strict_lba_order() {
        let sizes = [
            gib(16),
            gib(400),
            gib(1843),
            IRON_LD1_BYTES,
            tib(6),
            tib(16),
        ];
        for bytes in sizes {
            assert!(vd_size_usable(bytes), "{bytes}");
            let last = datastore_last_lba(bytes).unwrap();
            let cat = crate::mgmt::guest_nic::catalog_lba(bytes).unwrap();
            let audit = crate::mgmt::megaraid::audit_image_lba(bytes).unwrap();
            let auto = crate::mgmt::guest_autostart::autostart_lba(bytes).unwrap();
            let addr = crate::mgmt::host_addr::addr_lba(bytes).unwrap();
            let op = crate::mgmt::operator::operator_lba(bytes).unwrap();
            let cert = crate::mgmt::host_cert::cert_lba(bytes).unwrap();
            let cpu = crate::mgmt::guest_cpu::cpu_lba(bytes).unwrap();
            let disk = disk_table_lba(bytes).unwrap();
            let iso = iso_meta_lba(bytes).unwrap();
            let idrac = crate::mgmt::megaraid::idrac_cfg_lba(bytes).unwrap();
            let ports = crate::mgmt::port_roles::port_roles_lba(bytes).unwrap();
            assert_eq!(ports + 1, idrac, "port roles under idrac");
            assert!(idrac + 1 == iso, "idrac under iso");
            assert!(iso + 1 == disk, "iso under disk");
            assert!(disk + 1 == cpu, "disk under cpu");
            assert!(cpu + 1 == cert, "cpu under cert");
            assert_eq!(cert + 16, op);
            assert_eq!(op + 1, addr);
            assert_eq!(addr + 1, auto);
            assert_eq!(auto + 1, audit);
            assert_eq!(audit + 16, cat);
            assert_eq!(cat + 1, last);
            let map = crate::mgmt::fw_update::fw_map(bytes).unwrap();
            assert!(map.slot_lba[0] < map.slot_lba[1]);
            assert!(map.slot_lba[1] < map.header_lba);
            assert!(map.header_lba < idrac);
            assert!(
                map.header_lba < ports,
                "port roles above the firmware header"
            );
            assert!(map.header_lba < iso);
            let floor0 = crate::mgmt::iso_library::library_floor(bytes, 0).unwrap();
            assert_eq!(floor0, bytes - HIGH_META_RESERVE);
            assert!(
                ports.saturating_mul(512) >= floor0,
                "port roles inside the high reserve"
            );
            assert!(ports.saturating_mul(512) < bytes);
            assert!(floor0 >= (map.header_lba + 1) * 512);
        }
        assert!(!vd_size_usable(gib(8)));
        assert!(crate::mgmt::guest_nic::catalog_lba(gib(8)).is_none());
        assert!(datastore_last_lba(gib(8)).is_none());
    }

    #[test]
    fn library_floor_respects_reserve_residues() {
        let base = gib(16);
        for residue in [0u64, 512, 1024, 64512, 65024] {
            let bytes = base + residue;
            let iso = 64 * 1024 * 1024;
            let off = crate::mgmt::iso_library::library_floor(bytes, iso).unwrap();
            assert_eq!(off % (64 * 1024), 0);
            assert!(off + iso <= bytes - HIGH_META_RESERVE);
            let map = crate::mgmt::fw_update::fw_map(bytes).unwrap();
            assert!(off >= (map.header_lba + 1) * 512);
        }
    }

    #[test]
    fn auto_attach_one_zero_or_two_signatures() {
        let one = [DiscoveredVd {
            target_id: 1,
            size_bytes: IRON_LD1_BYTES,
            has_disk_table: false,
            has_write_sig: true,
            has_foreign_gpt: false,
            attached: false,
        }];
        assert_eq!(decide_attach(&one), Some(1));
        let none = [DiscoveredVd {
            has_write_sig: false,
            has_disk_table: false,
            ..one[0]
        }];
        assert_eq!(decide_attach(&none), None);
        assert_eq!(signed_count(&none), 0);
        let mut two = [one[0], one[0]];
        two[1].target_id = 2;
        two[1].has_disk_table = true;
        assert_eq!(decide_attach(&two), None);
        assert_eq!(signed_count(&two), 2);
    }

    #[test]
    fn attach_refuses_second_small_and_foreign() {
        let _g = guard();
        reset_for_test();
        assert_eq!(
            attach_vd(1, gib(8), false, false, false).unwrap_err(),
            "too_small"
        );
        assert!(attach_vd(1, gib(16), true, false, false).is_err());
        assert_eq!(
            attach_vd(1, gib(16), true, false, false).unwrap_err(),
            "foreign_os"
        );
        assert!(attach_vd(1, gib(16), true, false, true).is_ok());
        assert_eq!(
            attach_vd(2, gib(16), false, true, false).unwrap_err(),
            "already_attached"
        );
        reset_for_test();
    }

    #[test]
    fn carve_grow_delete_and_gap_reuse() {
        let _g = guard();
        reset_for_test();
        assert_eq!(carve(64).unwrap_err(), "unattached");
        attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let a = carve(64).unwrap();
        assert!(extent_lba0(a.spare_off).unwrap() >= 2048);
        let b = carve(2 * 1024).unwrap();
        assert!(b.spare_off >= a.spare_off + a.disk_bytes);
        let big = carve(500 * 1024).unwrap();
        assert_eq!(big.disk_bytes, 500 * 1024 * MIB);
        assert!(carve(2 * 1024 * 1024).is_ok());
        assert!(delete_disk(0).is_err());
        assert!(grow(0, 128).is_err());
        delete_disk(b.spare_off).unwrap();
        let again = carve(2 * 1024).unwrap();
        assert_eq!(again.spare_off, b.spare_off);
        assert!(grow(a.spare_off, 32).is_err());
        assert_eq!(grow(a.spare_off, 64).unwrap_err(), "shrink");
        let tail = carve(64).unwrap();
        assert!(grow(tail.spare_off, 128).is_ok());
        let mut listed = [0u8; 4096];
        let ln = disks_json(&mut listed);
        let listing = core::str::from_utf8(&listed[..ln]).unwrap();
        let mark = "\"max_grow_mib\":";
        let at = listing.rfind(mark).unwrap();
        let rest = &listing[at + mark.len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        assert!(digits.parse::<u64>().unwrap() > 0, "{listing}");
        let huge = VD_BYTES.load(Ordering::Acquire) / MIB;
        assert_eq!(grow(a.spare_off, huge).unwrap_err(), "nospace");
        let mut sector = [0u8; 512];
        let table = with_table(|t| *t);
        assert!(encode_table(&table, &mut sector));
        assert_eq!(decode_table(&sector).unwrap().count, table.count);
        reset_for_test();
    }

    #[test]
    fn http_lists_vds_and_refuses_a_second_attach() {
        let _g = guard();
        reset_for_test();
        crate::mgmt::megaraid::store_discovered(&[
            DiscoveredVd {
                target_id: 0,
                size_bytes: gib(400),
                has_disk_table: false,
                has_write_sig: false,
                has_foreign_gpt: true,
                attached: false,
            },
            DiscoveredVd {
                target_id: 1,
                size_bytes: IRON_LD1_BYTES,
                has_disk_table: false,
                has_write_sig: true,
                has_foreign_gpt: false,
                attached: false,
            },
        ]);
        let http = disk_store_rest(RestMethod::Get, "/perc/vds", true);
        let StoreHttp::Json { status, len, body } = http else {
            panic!("vds");
        };
        let text = core::str::from_utf8(&body[..len]).unwrap();
        assert_eq!(status, 200);
        assert!(text.contains("\"target_id\":1"), "{text}");
        assert!(text.contains("has_foreign_gpt\":true"), "{text}");
        let denied = disk_store_rest(RestMethod::Get, "/perc/vds", false);
        assert!(matches!(denied, StoreHttp::Unauthorized));
        let ok = disk_store_rest(RestMethod::Post, "/perc/vds/1/attach", true);
        let StoreHttp::Json { status, .. } = ok else {
            panic!("attach");
        };
        assert_eq!(status, 200);
        let again = disk_store_rest(RestMethod::Post, "/perc/vds/0/attach/force", true);
        let StoreHttp::Json { status, len, body } = again else {
            panic!("second");
        };
        let text = core::str::from_utf8(&body[..len]).unwrap();
        assert_eq!(status, 409);
        assert!(text.contains("already_attached"), "{text}");
        let missing = disk_store_rest(RestMethod::Post, "/perc/vds/9/attach", true);
        let StoreHttp::Json { status, .. } = missing else {
            panic!("missing");
        };
        assert_eq!(status, 404);
        reset_for_test();
    }

    #[test]
    fn nvram_pool_is_carved_at_the_top() {
        let _g = guard();
        reset_for_test();
        attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let guest = carve(64).unwrap();
        let pool = ensure_nvram_pool().unwrap();
        let cap = ceiling().unwrap();
        assert_eq!(pool, cap - NVRAM_POOL_BYTES);
        assert!(grow(guest.spare_off, 128).is_ok());
        reset_for_test();
    }

    fn flags_roundtrip_nvram_pool_and_protected_extents() {
        let _g = guard();
        reset_for_test();
        attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        assert_eq!(carve(32).unwrap_err(), "small");
        let guest = carve(64).unwrap();
        assert_eq!(guest.flags, DISK_FLAG_GUEST_DISK);
        let pool = ensure_nvram_pool().unwrap();
        assert_eq!(ensure_nvram_pool().unwrap(), pool);
        assert_eq!(nvram_pool_off(), Some(pool));
        let table = with_table(|t| *t);
        let ent = table.ents[..table.count as usize]
            .iter()
            .find(|e| e.spare_off == pool)
            .copied()
            .unwrap();
        assert_eq!(ent.flags, DISK_FLAG_NVRAM_POOL);
        assert_eq!(ent.disk_bytes, NVRAM_POOL_BYTES);
        let mut sector = [0u8; 512];
        assert!(encode_table(&table, &mut sector));
        let back = decode_table(&sector).unwrap();
        assert!(back.ents[..back.count as usize]
            .iter()
            .any(|e| e.flags == DISK_FLAG_NVRAM_POOL && e.spare_off == pool));

        // Plant LARGE_ISO and SNAPSHOT the same way the table stores flags.
        with_table(|t| {
            let n = t.count as usize;
            let plant = guest.spare_off + guest.disk_bytes;
            t.ents[n] = DiskEnt {
                spare_off: plant,
                disk_bytes: 2 * MIB,
                flags: DISK_FLAG_LARGE_ISO,
            };
            t.ents[n + 1] = DiskEnt {
                spare_off: plant + 2 * MIB,
                disk_bytes: MIB,
                flags: DISK_FLAG_SNAPSHOT,
            };
            t.count += 2;
        });
        let mut listed = [(0u64, 0u64); 16];
        let n = copy_disks(&mut listed);
        assert_eq!(n, 1);
        assert_eq!(listed[0].0, guest.spare_off);
        assert!(fits_attached(guest.spare_off, guest.disk_bytes));
        assert!(!fits_attached(pool, NVRAM_POOL_BYTES));
        assert_eq!(delete_disk(pool).unwrap_err(), "protected_extent");
        assert_eq!(grow(pool, 2).unwrap_err(), "protected_extent");
        let iso = guest.spare_off + guest.disk_bytes;
        let snap = iso + 2 * MIB;
        assert_eq!(delete_disk(iso).unwrap_err(), "protected_extent");
        assert_eq!(grow(snap, 2).unwrap_err(), "protected_extent");
        let mut img = [0u8; 64 * 1024];
        img[0] = 0x5a;
        assert!(nvram_write_slot(0, &img));
        let mut back_img = [0u8; 64 * 1024];
        assert!(nvram_read_slot(0, &mut back_img));
        assert_eq!(back_img[0], 0x5a);
        reset_for_test();
    }

    #[test]
    fn large_iso_extent_is_top_down_hidden_and_protected() {
        let _g = guard();
        reset_for_test();
        attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let guest = carve(64).unwrap();
        let off = ensure_large_iso_extent(5 * 512).unwrap();
        assert_eq!(ensure_large_iso_extent(5 * 512).unwrap(), off);
        assert_eq!(ensure_large_iso_extent(3 * MIB).unwrap_err(), "held");
        let (got, bytes) = large_iso_extent().unwrap();
        assert_eq!(got, off);
        assert!(bytes >= 5 * 512);
        let mut listed = [(0u64, 0u64); 16];
        assert_eq!(copy_disks(&mut listed), 1);
        assert_eq!(listed[0].0, guest.spare_off);
        assert_eq!(delete_disk(off).unwrap_err(), "protected_extent");
        assert_eq!(grow(off, 2).unwrap_err(), "protected_extent");
        delete_large_iso_extent().unwrap();
        assert!(large_iso_extent().is_none());
        reset_for_test();
    }

    #[test]
    fn install_arms_the_saved_windows_profile_and_refuses_over_cpu_max() {
        use crate::mgmt::guest_nic::{NicDraft, NicMode};
        let _g = guard();
        let _iso = crate::mgmt::iso_library::iso_test_lock();
        let cores = crate::arch::host_smp::cores_online();
        crate::mgmt::iso_library::clear_library_for_test();
        crate::mgmt::perc_boot_choice::clear_perc_spa_choice_for_test();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        crate::mgmt::guest_nic::clear_panel_for_test();
        for slot in 0..crate::guest::slot::MAX_GUESTS {
            crate::guest::slot::set_on(slot, false);
        }
        let sector = [0x11u8; 512];
        assert!(crate::mgmt::iso_library::accept_upload(0, 1024, &sector, b"WIN.ISO").is_ok());
        assert!(crate::mgmt::iso_library::accept_upload(512, 1024, &sector, b"").is_ok());
        assert!(crate::mgmt::iso_library::library_complete());
        reset_for_test();
        attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let disk = carve(64).unwrap();
        let off = disk.spare_off;
        crate::arch::host_smp::set_cores_online_for_test(1);
        assert!(crate::mgmt::guest_cpu::save_profile(off, 2, true, 4096).is_ok());
        crate::mgmt::guest_nic::panel_save(
            IRON_LD1_BYTES,
            NicDraft {
                spare_off: off,
                mode: NicMode::Manual,
                prefix: 24,
                ipv4: [10, 99, 99, 50],
                gateway: [10, 99, 99, 1],
                dns: [10, 99, 99, 1],
            },
        )
        .unwrap();
        let slot = crate::mgmt::guest_slots::free_slot().unwrap();
        let http = disk_store_rest(
            RestMethod::Post,
            &format!("/perc/disks/{off}/install"),
            true,
        );
        let StoreHttp::Json { status, len, body } = http else {
            panic!("install");
        };
        let text = core::str::from_utf8(&body[..len]).unwrap();
        assert_eq!(status, 200, "{text}");
        assert!(text.contains("\"reason\":\"install\""), "{text}");
        assert!(text.contains(&format!("\"slot\":{slot}")), "{text}");
        crate::guest::slot::with_slot(slot, || {
            assert!(crate::mgmt::guest_cpu::armed_windows());
            assert_eq!(crate::mgmt::guest_cpu::armed(), 2);
            assert_eq!(crate::mgmt::guest_cpu::armed_ram_mib(), 4096);
            let nic = crate::mgmt::guest_nic_start::armed_start().unwrap();
            assert_eq!(nic.spare_off, off);
            assert_eq!(nic.ipv4, [10, 99, 99, 50]);
        });
        assert!(crate::mgmt::guest_cpu::save(off, 4).is_ok());
        crate::arch::host_smp::set_cores_online_for_test(2);
        assert_eq!(crate::mgmt::guest_cpu::start_refusal(off), Some((4, 2)));
        let refused = disk_store_rest(
            RestMethod::Post,
            &format!("/perc/disks/{off}/install"),
            true,
        );
        let StoreHttp::Json { status, len, body } = refused else {
            panic!("cpu");
        };
        let text = core::str::from_utf8(&body[..len]).unwrap();
        assert_eq!(status, 409, "{text}");
        assert!(text.contains("\"reason\":\"cpu\""), "{text}");
        crate::guest::slot::with_slot(slot, || {
            assert_eq!(crate::mgmt::guest_cpu::armed(), 2);
            assert!(crate::mgmt::guest_cpu::armed_windows());
        });
        crate::arch::host_smp::set_cores_online_for_test(cores);
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        crate::mgmt::guest_nic::clear_panel_for_test();
        crate::mgmt::perc_boot_choice::clear_perc_spa_choice_for_test();
        crate::mgmt::iso_library::clear_library_for_test();
        reset_for_test();
    }

    #[test]
    fn template_flag_persists_and_blocks_grow_install_and_autostart_mark() {
        let _g = guard();
        let _auto = crate::mgmt::guest_autostart::test_lock();
        let _ = crate::mgmt::guest_autostart::clear();
        crate::mgmt::disk_clone::reset_for_test();
        reset_for_test();
        attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let disk = carve(64).unwrap();
        let off = disk.spare_off;
        assert!(!is_template(off));
        assert_eq!(disk_size(off), Some(disk.disk_bytes));
        set_template(off, true).unwrap();
        assert!(is_template(off));
        let mut sector = [0u8; 512];
        let table = with_table(|t| *t);
        assert!(encode_table(&table, &mut sector));
        let back = decode_table(&sector).unwrap();
        assert_eq!(
            back.ents[..back.count as usize]
                .iter()
                .find(|e| e.spare_off == off)
                .unwrap()
                .flags,
            DISK_FLAG_TEMPLATE
        );
        assert_eq!(grow(off, 128).unwrap_err(), "template");
        let listed = {
            let mut buf = [0u8; 4096];
            let n = disks_json(&mut buf);
            core::str::from_utf8(&buf[..n]).unwrap().to_string()
        };
        assert!(listed.contains("\"template\":true"), "{listed}");
        let marked = disk_store_rest(
            RestMethod::Post,
            &format!("/perc/disks/{off}/template"),
            true,
        );
        let StoreHttp::Json { status, len, body } = marked else {
            panic!("template");
        };
        assert_eq!(status, 200);
        let text = core::str::from_utf8(&body[..len]).unwrap();
        assert!(text.contains("\"template\":true"), "{text}");
        let denied = disk_store_rest(
            RestMethod::Post,
            &format!("/perc/disks/{off}/untemplate"),
            false,
        );
        assert!(matches!(denied, StoreHttp::Unauthorized));
        set_template(off, false).unwrap();
        assert!(!is_template(off));
        assert!(grow(off, 128).is_ok());
        assert!(crate::mgmt::guest_autostart::remember(
            crate::mgmt::guest_autostart::AutoEntry {
                spare_off: off,
                disk_bytes: disk.disk_bytes,
                kind: crate::mgmt::perc_boot_choice::CHOICE_TAIL_BOOT,
            },
            0,
        ));
        assert_eq!(set_template(off, true).unwrap_err(), "autostart");
        let _ = crate::mgmt::guest_autostart::clear();
        reset_for_test();
        crate::mgmt::disk_clone::reset_for_test();
    }

    #[test]
    fn delete_disk_frees_the_saved_guest_cpu_row() {
        let _g = guard();
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        reset_for_test();
        attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        let disk = carve(64).unwrap();
        let off = disk.spare_off;
        crate::mgmt::guest_cpu::save_profile(off, 2, true, 4096).unwrap();
        assert_eq!(crate::mgmt::guest_cpu::count(off), 2);
        assert!(crate::mgmt::guest_cpu::is_windows(off));
        delete_disk(off).unwrap();
        assert!(!disk_known(off));
        assert_eq!(crate::mgmt::guest_cpu::count(off), 1);
        assert!(!crate::mgmt::guest_cpu::is_windows(off));
        assert_eq!(
            crate::mgmt::guest_cpu::ram_mib(off),
            crate::mgmt::guest_cpu::DEFAULT_RAM_MIB
        );
        crate::mgmt::guest_cpu::restore(&[0u8; 512]);
        reset_for_test();
    }
}
