//! Embedded "Mount RayNu Tools" ISO (ADR-029 §3.1).
//!
//! Pillar: [Z]
//! Proven Core: **outside** (ADR-002)
//! VERIFICATION: L1 host tests.
//!
//! The `RAYNUTOOLS` ISO9660 image (Rock Ridge + Joliet, no El Torito boot
//! record) is synthesized one 2048-byte block at a time from the scripts in
//! `tools/guest-agent/`. Mount state lives in host RAM only: no PERC LBA is
//! used and a host reboot clears it.

use crate::guest::slot::{PerGuest, MAX_GUESTS};
use crate::per_guest;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

const ISO_BLOCK: usize = 2048;
/// 48 blocks. Descriptors, path tables, two roots and six files need more
/// than the 32 blocks of a 64 KiB image.
pub const TOOLS_ISO_BLOCKS: u32 = 48;
pub const TOOLS_ISO_BYTES: usize = TOOLS_ISO_BLOCKS as usize * ISO_BLOCK;
pub const TOOLS_ISO_SECTORS: u64 = (TOOLS_ISO_BYTES / 512) as u64;
pub const VOLUME_ID: &[u8] = b"RAYNUTOOLS";

const PVD_LBA: u32 = 16;
const SVD_LBA: u32 = 17;
const TERM_LBA: u32 = 18;
const PATH_L: u32 = 19;
const PATH_M: u32 = 20;
const ROOT_LBA: u32 = 21;
const JPATH_L: u32 = 22;
const JPATH_M: u32 = 23;
const JROOT_LBA: u32 = 24;
const DATA_LBA: u32 = 25;

const README: &[u8] = b"RayNu Tools - guest agent installer. No network is needed.\r\n\
\r\n\
Linux (systemd, python3):\r\n  \
sudo mount -o ro /dev/disk/by-label/RAYNUTOOLS /mnt && sudo bash /mnt/install-linux.sh\r\n\
\r\n\
Windows (elevated PowerShell; use this drive's letter):\r\n  \
powershell -ExecutionPolicy Bypass -File D:\\install-windows.ps1\r\n\
\r\n\
The agent reports the hostname and IP addresses to the host over COM2.\r\n\
Choose Eject Tools in the RayNu console when you are done.\r\n";

struct ToolFile {
    name: &'static [u8],
    /// ISO9660 identifier. Sorts in the same order as `name`.
    iso: &'static [u8],
    mode: u32,
    data: &'static [u8],
}

macro_rules! tool {
    ($name:literal, $iso:literal, $mode:literal) => {
        ToolFile {
            name: $name.as_bytes(),
            iso: $iso,
            mode: $mode,
            data: include_bytes!(concat!("../tools/guest-agent/", $name)),
        }
    };
}

/// ECMA-119 §9.3 order of the ISO9660 identifiers.
static FILES: [ToolFile; 6] = [
    tool!("install-linux.sh", b"INSTLNX.SH;1", 0o555),
    tool!("install-windows.ps1", b"INSTWIN.PS1;1", 0o644),
    tool!("raynu-guest-agent.ps1", b"RAYNUAGT.PS1;1", 0o644),
    tool!("raynu-guest-agent.py", b"RAYNUAGT.PY;1", 0o755),
    tool!("raynu-guest-agent.service", b"RAYNUAGT.SVC;1", 0o644),
    ToolFile {
        name: b"README.txt",
        iso: b"README.TXT;1",
        mode: 0o644,
        data: README,
    },
];

/// `FILES` indices in ascending UTF-16BE order of `name`.
const JOLIET_ORDER: [usize; 6] = [5, 0, 1, 2, 3, 4];

const fn blocks_of(len: usize) -> u32 {
    len.div_ceil(ISO_BLOCK) as u32
}

const fn used_blocks() -> u32 {
    let mut lba = DATA_LBA;
    let mut i = 0;
    while i < FILES.len() {
        lba += blocks_of(FILES[i].data.len());
        i += 1;
    }
    lba
}

const _: () = assert!(used_blocks() <= TOOLS_ISO_BLOCKS);

fn file_lba(idx: usize) -> u32 {
    FILES[..idx]
        .iter()
        .fold(DATA_LBA, |lba, f| lba + blocks_of(f.data.len()))
}

fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
    b[at + 2..at + 4].copy_from_slice(&v.to_be_bytes());
}

fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    b[at + 4..at + 8].copy_from_slice(&v.to_be_bytes());
}

fn put(b: &mut [u8], at: usize, src: &[u8]) {
    b[at..at + src.len()].copy_from_slice(src);
}

fn put_ucs2(b: &mut [u8], at: usize, src: &[u8]) {
    for (i, &c) in src.iter().enumerate() {
        b[at + i * 2] = 0;
        b[at + i * 2 + 1] = c;
    }
}

/// ECMA-119 §9.1 directory record. Returns the offset after the identifier
/// and its pad byte. The caller sets the final length.
fn record(b: &mut [u8], at: usize, lba: u32, size: u32, dir: bool, id_len: usize) -> usize {
    put32(b, at + 2, lba);
    put32(b, at + 10, size);
    put(b, at + 18, &[126, 12, 30, 0, 0, 0, 0]);
    b[at + 25] = if dir { 0x02 } else { 0 };
    put16(b, at + 28, 1);
    b[at + 32] = id_len as u8;
    at + 33 + id_len + (id_len + 1) % 2
}

fn close(b: &mut [u8], at: usize, end: usize) -> usize {
    let end = end + end % 2;
    b[at] = (end - at) as u8;
    end
}

fn plain_record(b: &mut [u8], at: usize, lba: u32, size: u32, dir: bool, id: u8) -> usize {
    let end = record(b, at, lba, size, dir, 1);
    b[at + 33] = id;
    close(b, at, end)
}

/// RRIP `RR` and `PX` (44 bytes, with the file serial number).
fn rr_px(b: &mut [u8], at: usize, flags: u8, mode: u32, links: u32, ino: u32) -> usize {
    put(b, at, &[b'R', b'R', 5, 1, flags]);
    let px = at + 5;
    put(b, px, &[b'P', b'X', 44, 1]);
    put32(b, px + 4, mode);
    put32(b, px + 12, links);
    put32(b, px + 36, ino);
    px + 44
}

const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;

fn fill_root(b: &mut [u8; ISO_BLOCK]) {
    let size = ISO_BLOCK as u32;
    let dir_mode = S_IFDIR | 0o555;
    let mut end = record(b, 0, ROOT_LBA, size, true, 1);
    put(b, end, &[b'S', b'P', 7, 1, 0xBE, 0xEF, 0]);
    end = rr_px(b, end + 7, 0x01, dir_mode, 2, 1);
    // SUSP `ER`: readers stricter than Linux look for the extension name.
    put(b, end, &[b'E', b'R', 18, 1, 10, 0, 0, 1]);
    put(b, end + 8, b"RRIP_1991A");
    end += 18;
    let mut at = close(b, 0, end);

    end = record(b, at, ROOT_LBA, size, true, 1);
    b[at + 33] = 1;
    end = rr_px(b, end, 0x01, dir_mode, 2, 1);
    at = close(b, at, end);

    for (i, f) in FILES.iter().enumerate() {
        end = record(b, at, file_lba(i), f.data.len() as u32, false, f.iso.len());
        put(b, at + 33, f.iso);
        end = rr_px(b, end, 0x09, S_IFREG | f.mode, 1, 2 + i as u32);
        put(b, end, &[b'N', b'M', (5 + f.name.len()) as u8, 1, 0]);
        put(b, end + 5, f.name);
        at = close(b, at, end + 5 + f.name.len());
    }
}

fn fill_joliet_root(b: &mut [u8; ISO_BLOCK]) {
    let size = ISO_BLOCK as u32;
    let mut at = plain_record(b, 0, JROOT_LBA, size, true, 0);
    at = plain_record(b, at, JROOT_LBA, size, true, 1);
    for i in JOLIET_ORDER {
        let f = &FILES[i];
        let end = record(b, at, file_lba(i), f.data.len() as u32, false, f.name.len() * 2);
        put_ucs2(b, at + 33, f.name);
        at = close(b, at, end);
    }
}

/// Primary (type 1) or Joliet supplementary (type 2) volume descriptor.
fn fill_descriptor(b: &mut [u8; ISO_BLOCK], joliet: bool) {
    b[0] = if joliet { 2 } else { 1 };
    put(b, 1, b"CD001");
    b[6] = 1;
    if joliet {
        // The three 37-byte file identifiers at 702..813 stay zero.
        for range in [8..72, 190..702] {
            for i in range.step_by(2) {
                b[i + 1] = b' ';
            }
        }
    } else {
        b[8..72].fill(b' ');
        b[190..813].fill(b' ');
    }
    let (l, m, root) = if joliet {
        put_ucs2(b, 40, VOLUME_ID);
        put(b, 88, b"%/E");
        (JPATH_L, JPATH_M, JROOT_LBA)
    } else {
        put(b, 40, VOLUME_ID);
        (PATH_L, PATH_M, ROOT_LBA)
    };
    put32(b, 80, TOOLS_ISO_BLOCKS);
    put16(b, 120, 1);
    put16(b, 124, 1);
    put16(b, 128, ISO_BLOCK as u16);
    put32(b, 132, 10);
    put(b, 140, &l.to_le_bytes());
    put(b, 148, &m.to_be_bytes());
    plain_record(b, 156, root, ISO_BLOCK as u32, true, 0);
    put(b, 813, b"2026123000000000");
    put(b, 830, b"2026123000000000");
    put(b, 847, b"0000000000000000");
    put(b, 864, b"2026123000000000");
    b[881] = 1;
}

/// ECMA-119 §9.4 path table with the root as its only entry.
fn fill_path(b: &mut [u8; ISO_BLOCK], root: u32, big: bool) {
    b[0] = 1;
    if big {
        put(b, 2, &root.to_be_bytes());
        put(b, 6, &1u16.to_be_bytes());
    } else {
        put(b, 2, &root.to_le_bytes());
        put(b, 6, &1u16.to_le_bytes());
    }
}

fn render_block(block: u32, b: &mut [u8; ISO_BLOCK]) {
    b.fill(0);
    match block {
        PVD_LBA => fill_descriptor(b, false),
        SVD_LBA => fill_descriptor(b, true),
        TERM_LBA => {
            b[0] = 0xFF;
            put(b, 1, b"CD001");
            b[6] = 1;
        }
        PATH_L => fill_path(b, ROOT_LBA, false),
        PATH_M => fill_path(b, ROOT_LBA, true),
        ROOT_LBA => fill_root(b),
        JPATH_L => fill_path(b, JROOT_LBA, false),
        JPATH_M => fill_path(b, JROOT_LBA, true),
        JROOT_LBA => fill_joliet_root(b),
        _ if block >= DATA_LBA => {
            let mut lba = DATA_LBA;
            for f in FILES.iter() {
                let n = blocks_of(f.data.len());
                if block < lba + n {
                    let from = (block - lba) as usize * ISO_BLOCK;
                    let len = (f.data.len() - from).min(ISO_BLOCK);
                    put(b, 0, &f.data[from..from + len]);
                    return;
                }
                lba += n;
            }
        }
        _ => {}
    }
}

/// Read `buf.len()` bytes of the image at `byte_off`. False when the range
/// is empty or leaves the image.
pub fn read_cd_bytes(byte_off: u64, buf: &mut [u8]) -> bool {
    if buf.is_empty() {
        return false;
    }
    match byte_off.checked_add(buf.len() as u64) {
        Some(end) if end <= TOOLS_ISO_BYTES as u64 => {}
        _ => return false,
    }
    let mut iso = [0u8; ISO_BLOCK];
    let mut off = byte_off as usize;
    let mut done = 0usize;
    while done < buf.len() {
        render_block((off / ISO_BLOCK) as u32, &mut iso);
        let skip = off % ISO_BLOCK;
        let n = (ISO_BLOCK - skip).min(buf.len() - done);
        buf[done..done + n].copy_from_slice(&iso[skip..skip + n]);
        done += n;
        off += n;
    }
    true
}

/// Read whole 512-byte sectors of the image (virtio-blk).
pub fn read_sectors(lba_512: u64, buf: &mut [u8]) -> bool {
    if buf.len() % 512 != 0 {
        return false;
    }
    match lba_512.checked_mul(512) {
        Some(off) => read_cd_bytes(off, buf),
        None => false,
    }
}

pub const ARMED_MAX: usize = crate::mgmt::disk_store::DATASTORE_DISK_MAX;

/// Leaf spinlock. No other lock is taken while it is held.
struct SpinLock<T> {
    held: AtomicBool,
    val: UnsafeCell<T>,
}

// SAFETY: `with` is the only access to `val` and holds `held` across it.
// KANI-TARGET: guest tools armed table (outside Proven Core).
unsafe impl<T> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        while self.held.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        // SAFETY: `held` gives this caller exclusive access.
        // KANI-TARGET: guest tools armed table (outside Proven Core).
        let out = unsafe { f(&mut *self.val.get()) };
        self.held.store(false, Ordering::Release);
        out
    }
}

// JUSTIFICATION: HTTP handlers and the launch path share which disks have
// Tools armed. Transient host state, guarded by a leaf spinlock.
static ARMED: SpinLock<[Option<u64>; ARMED_MAX]> = SpinLock {
    held: AtomicBool::new(false),
    val: UnsafeCell::new([None; ARMED_MAX]),
};

/// The guest in this slot has the Tools medium attached.
static SLOT_MOUNTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));

/// Arm Tools for a disk. False when the table is full.
pub fn arm(spare_off: u64) -> bool {
    ARMED.with(|t| {
        if t.contains(&Some(spare_off)) {
            return true;
        }
        match t.iter_mut().find(|e| e.is_none()) {
            Some(e) => {
                *e = Some(spare_off);
                true
            }
            None => false,
        }
    })
}

pub fn disarm(spare_off: u64) {
    ARMED.with(|t| {
        for e in t.iter_mut() {
            if *e == Some(spare_off) {
                *e = None;
            }
        }
    });
}

pub fn is_armed(spare_off: u64) -> bool {
    ARMED.with(|t| t.contains(&Some(spare_off)))
}

/// The disk at `spare_off` is gone or is being replaced.
pub fn forget(spare_off: u64) {
    disarm(spare_off);
}

/// Latch the disk's armed state into the current slot.
pub fn arm_for_slot(spare_off: u64) {
    SLOT_MOUNTED.store(is_armed(spare_off), Ordering::Release);
}

/// Every launch and guest reboot passes here, so a change made while the
/// guest ran takes effect on its next boot.
pub fn arm_for_launch() {
    use crate::mgmt::perc_boot_choice::{vmcs_guest, VmcsGuest};
    match vmcs_guest() {
        VmcsGuest::Window => arm_for_slot(0),
        VmcsGuest::Tail(off) => arm_for_slot(off),
        VmcsGuest::None => clear_slot(crate::guest::slot::current()),
    }
}

/// The guest in `slot` left. Drops its medium and its ATAPI tray.
pub fn clear_slot(slot: usize) {
    if slot < MAX_GUESTS {
        SLOT_MOUNTED.of(slot).store(false, Ordering::Release);
        crate::devices::ide_cdrom::clear_tools(slot);
    }
}

/// Live media change. Atomics only.
pub(crate) fn set_slot_mounted(slot: usize, on: bool) {
    if slot < MAX_GUESTS {
        SLOT_MOUNTED.of(slot).store(on, Ordering::Release);
    }
}

pub fn slot_mounted() -> bool {
    SLOT_MOUNTED.load(Ordering::Acquire)
}

pub fn slot_mounted_at(slot: usize) -> bool {
    slot < MAX_GUESTS && SLOT_MOUNTED.of(slot).load(Ordering::Acquire)
}

#[cfg(test)]
pub fn reset_for_test() {
    ARMED.with(|t| *t = [None; ARMED_MAX]);
    for s in 0..MAX_GUESTS {
        clear_slot(s);
    }
}

#[cfg(test)]
#[path = "guest_tools_test.rs"]
mod guest_tools_test;
