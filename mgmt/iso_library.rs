//! M8.8 Ubuntu ISO library on RAYNU-SPARE (outside Proven Core).
//!
//! Pillar: [Z] [D]
//! Proven Core: **outside** (ADR-002 / ADR-019 decision 9).
//! VERIFICATION: L1 host tests. Host/CI never print an iron marker.
//!
//! M8.8.1 places the next guest disk after disks already on the spare, and
//! places the ISO at the high end, below the last-LBA mailbox probe.
//! M8.8.2 accepts aligned chunks into that range and does not patch them.
//! M8.8.3 presents the file as a CD after Guests chooses it. Adopt leaves
//! it waiting. Start of an Alpine disk does not attach it.
//! M8.8.4 deletes the library file only from the Guests Clear ISO button.
//!
//! The firmware chunk writer and the CD device are the iron half. This
//! module is the placement and the policy. A failed install keeps the file.

use crate::guest::slot::PerGuest;
use crate::per_guest;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::mgmt::megaraid::{pack_ld_write16_tail, TailPlacement, PERC_IMAGE_BYTES};

/// The file Guests will upload. Size is whatever the operator sends.
pub const UBUNTU_2604_LIVE_SERVER_NAME: &str = "ubuntu-26.04-live-server-amd64.iso";

/// Added on the kernel command line for the library CD. GRUB 2.14 reads the
/// menu file from the ISO through `BlockIo` (`4e9ebcdb`). The stored ISO is
/// not rewritten. Alpine disk boot does not get this.
pub const LIBRARY_SERIAL_ARG: &str = "console=ttyS0";
/// Added after [`LIBRARY_SERIAL_ARG`] on non-casper library menus (Debian,
/// RHEL-family, SUSE). Linux makes the last `console=` its `/dev/console`.
/// With `tty0` last, kernel logs reach both serial and VGA, and installers
/// such as YaST2, Debian GTK, and Anaconda open on the VGA display.
pub const LIBRARY_VGA_CONSOLE_ARG: &str = "console=tty0";
/// Skip Subiquity's cloud-config load. `5f24b74e` ran cloud-init through
/// `boot stage final` with `ci.ds=None`. The tty stayed on
/// `waiting for cloud-init` because a finished status then calls
/// `stages.Init()` with no NIC. `cloud-init=disabled` makes that status
/// contain `disabled` and the load is skipped. The masks keep the live-media
/// checksum and snap seed off the multi-user barrier. The stored ISO is
/// not rewritten.
pub const LIBRARY_CLOUD_INIT_ARG: &str = "fsck.mode=skip systemd.mask=casper-md5check.service systemd.mask=snapd.seeded.service cloud-init=disabled";
/// Live-server autoinstall against the NoCloud `CIDATA` seed. Used only
/// when the current slot has an autoinstall seed. The stored ISO is not
/// rewritten.
pub const LIBRARY_AUTOINSTALL_ARG: &str = "fsck.mode=skip systemd.mask=casper-md5check.service systemd.mask=snapd.seeded.service autoinstall ds=nocloud";

static LIB_OFF: AtomicU64 = AtomicU64::new(0);
static LIB_LEN: AtomicU64 = AtomicU64::new(0);
static CD_BOOT: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
static DISK_BOOTED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
/// One library POST should not print the per-exchange SOL lines.
static LOG_QUIET: AtomicBool = AtomicBool::new(false);
static LARGE_EXTENT: AtomicBool = AtomicBool::new(false);

/// Bytes the high-end library occupies. A large ISO lives in the disk table,
/// so guest placement must not also reserve the high end for it.
pub fn high_end_held_bytes() -> u64 {
    if LARGE_EXTENT.load(Ordering::Acquire) {
        0
    } else {
        held_bytes()
    }
}

pub fn library_clear_busy() -> bool {
    for s in 0..crate::guest::slot::MAX_GUESTS {
        if crate::guest::slot::is_on(s) && CD_BOOT.of(s).load(Ordering::Acquire) {
            return true;
        }
    }
    false
}

/// COM2 progress step during a multi-gigabyte copy. Not every 4 KiB chunk.
const LIBRARY_PROGRESS_STEP: u64 = 64 * 1024 * 1024;

/// Where one library file sits on the spare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LibraryPlacement {
    pub spare_off: u64,
    pub bytes: u64,
}

/// First byte a library file may not pass. `None` when `spare_bytes` is not
/// a spare-class VD or the probe sector does not fit.
pub fn library_floor(spare_bytes: u64, library_bytes: u64) -> Option<u64> {
    if !crate::mgmt::megaraid::vd_size_usable(spare_bytes) {
        return None;
    }
    if library_bytes % 512 != 0 {
        return None;
    }
    // The file ends at the high-metadata reserve, above the A7 header.
    let end = spare_bytes.checked_sub(crate::mgmt::megaraid::HIGH_META_RESERVE)?;
    if end % 512 != 0 {
        return None;
    }
    let raw = end.checked_sub(library_bytes)?;
    if library_bytes == 0 {
        return Some(raw);
    }
    // One 64 KiB PERC write needs a 64 KiB-aligned start. Aligning down
    // keeps the file below the probe sector.
    let align = LIBRARY_HTTP_CHUNK as u64;
    let aligned = if library_bytes == 0 {
        raw
    } else {
        raw & !(align - 1)
    };
    let map = crate::mgmt::fw_update::fw_map(spare_bytes)?;
    let min = map.header_lba.checked_add(1)?.checked_mul(512)?;
    if aligned < min {
        return None;
    }
    Some(aligned)
}

/// Place `iso_bytes` against the high end, growing downward.
///
/// `occupied_end` is the first free guest byte (window plus tails already
/// on the spare). The file must not meet that range, and it must not cover
/// the probe sector.
pub fn place_iso_library(
    spare_bytes: u64,
    occupied_end: u64,
    iso_bytes: u64,
) -> Option<LibraryPlacement> {
    if iso_bytes == 0 || iso_bytes % 512 != 0 || occupied_end % 512 != 0 {
        return None;
    }
    let spare_off = library_floor(spare_bytes, iso_bytes)?;
    if spare_off < occupied_end {
        return None;
    }
    Some(LibraryPlacement {
        spare_off,
        bytes: iso_bytes,
    })
}

/// Place a new guest disk at `occupied_end`, stopping before the library.
///
/// `disk_bytes` must be larger than the 8 GiB window. `occupied_end` is the
/// window when no tail exists yet, and the window plus that tail when one
/// does. `library_bytes == 0` still reserves the probe sector.
pub fn place_guest_after_occupied(
    spare_bytes: u64,
    window_bytes: u64,
    installed: bool,
    occupied_end: u64,
    library_bytes: u64,
    disk_bytes: u64,
) -> Option<TailPlacement> {
    if !installed || spare_bytes == 0 || window_bytes == 0 {
        return None;
    }
    if disk_bytes <= window_bytes || disk_bytes % 512 != 0 || window_bytes % 512 != 0 {
        return None;
    }
    if occupied_end < window_bytes || occupied_end % 512 != 0 {
        return None;
    }
    if !crate::mgmt::megaraid::vd_size_usable(spare_bytes) {
        return None;
    }
    let limit = library_floor(spare_bytes, library_bytes)?;
    if occupied_end > limit {
        return None;
    }
    let end = occupied_end.checked_add(disk_bytes)?;
    if end > limit {
        return None;
    }
    Some(TailPlacement {
        spare_off: occupied_end,
        disk_bytes,
    })
}

/// Record one library file. Replaces a previous file only when none is held.
pub fn begin_library(
    spare_bytes: u64,
    occupied_end: u64,
    iso_bytes: u64,
) -> Option<LibraryPlacement> {
    if held().is_some() {
        return None;
    }
    let place = place_iso_library(spare_bytes, occupied_end, iso_bytes)?;
    LIB_OFF.store(place.spare_off, Ordering::Release);
    LIB_LEN.store(place.bytes, Ordering::Release);
    forget_cd_everywhere();
    Some(place)
}

/// Bytes currently in the library. Zero when the slot is empty.
pub fn held_bytes() -> u64 {
    if LIB_LEN.load(Ordering::Acquire) == 0 {
        0
    } else {
        LIB_LEN.load(Ordering::Acquire)
    }
}

/// The stored file, if M8.8.2 has begun.
pub fn held() -> Option<LibraryPlacement> {
    let bytes = LIB_LEN.load(Ordering::Acquire);
    if bytes == 0 {
        return None;
    }
    Some(LibraryPlacement {
        spare_off: LIB_OFF.load(Ordering::Acquire),
        bytes,
    })
}

/// Spare LBA for one 512-byte chunk of the stored file.
///
/// `off` is the offset within the ISO. The chunk is not patched. A range
/// outside the file, or inside the guest disks, is `None`.
pub fn library_chunk_lba(off: u64) -> Option<u64> {
    let place = held()?;
    if off % 512 != 0 {
        return None;
    }
    let end = off.checked_add(512)?;
    if end > place.bytes {
        return None;
    }
    let spare = place.spare_off.checked_add(off)?;
    if !LARGE_EXTENT.load(Ordering::Acquire) {
        if spare < PERC_IMAGE_BYTES {
            return None;
        }
    } else if spare < 2048 * 512 {
        return None;
    }
    Some(spare / 512)
}

/// Pack one WRITE(16) of a library chunk. The window and the probe sector
/// are not this write. UBUNTU0 sizes return `None`.
pub fn pack_library_chunk(
    spare_bytes: u64,
    target_id: u8,
    off: u64,
    data_phys: u64,
) -> Option<[u8; 64]> {
    let place = held()?;
    let lba = library_chunk_lba(off)?;
    pack_ld_write16_tail(
        spare_bytes,
        target_id,
        lba,
        1,
        data_phys,
        place.spare_off,
        place.bytes,
    )
}

/// Byte size of the Ubuntu file stored on 2026-10-04 (`93088c32`).
pub const STORED_UBUNTU_BYTES: u64 = 2_918_598_656;

/// ISO 9660 primary volume descriptor, sector 16.
const ISO_PVD_OFF: u64 = 32768;
/// Checkpoint flush. Independent of the 64 MiB COM2 progress line.
const ISO_META_FLUSH: u64 = 16 * 1024 * 1024;
const ISO_META_MAGIC: &[u8; 8] = b"RAYNUISO";

/// If this boot has no library in RAM, adopt the file already written at the
/// high end of the spare when sector 16 starts with the ISO signature.
/// Host and QEMU have no spare read, so this stays false there.
pub fn adopt_stored_ubuntu(spare_bytes: u64, occupied_end: u64) -> bool {
    if held().is_some() {
        return library_complete();
    }
    if begin_library(spare_bytes, occupied_end, STORED_UBUNTU_BYTES).is_none() {
        return false;
    }
    let mut sector = [0u8; 512];
    let iso = read_at(ISO_PVD_OFF, &mut sector) && sector.len() >= 6 && &sector[1..6] == b"CD001";
    if !iso {
        clear_held();
        RECEIVED.store(0, Ordering::Release);
        return false;
    }
    RECEIVED.store(STORED_UBUNTU_BYTES, Ordering::Release);
    set_iso_name(UBUNTU_2604_LIVE_SERVER_NAME.as_bytes());
    log_library_iso("boot: M8.8 library ISO waiting (");
    true
}

/// The stored file is complete. A partial upload is not a boot CD.
pub fn library_complete() -> bool {
    let n = held_bytes();
    n > 0 && received_bytes() >= n
}

/// Guests chose this file. `vdb` and the RayNu-F CD are this file.
/// A partial upload stays waiting. Start of an Alpine disk does not call this.
pub fn choose_held_library() -> bool {
    if !library_complete() {
        return false;
    }
    arm_cd_boot()
}

/// M8.8.3. The next guest boot uses the library file as a CD.
/// The Alpine answerer does not type `root` or `setup-disk`.
pub fn arm_cd_boot() -> bool {
    if held().is_none() {
        return false;
    }
    let first = !CD_BOOT.swap(true, Ordering::AcqRel);
    if first {
        log_library_iso("boot: M8.8 library CD chosen (");
    }
    true
}

/// True while the Ubuntu CD boot is the installer.
pub fn answerer_quiet() -> bool {
    CD_BOOT.load(Ordering::Acquire) && held().is_some()
}

/// The library file is the CD for this boot.
pub fn present_as_cd() -> bool {
    answerer_quiet()
}

/// M8.8.4 records that the installed disk booted. The ISO stays.
/// The operator clears it with the Guests button. An 11-hour upload
/// is not deleted by the boot.
pub fn note_installed_disk_booted() -> bool {
    if held().is_none() {
        return false;
    }
    DISK_BOOTED.store(true, Ordering::Release);
    true
}

/// Guests Clear ISO. Detaches the CD and wipes the ISO signature sector
/// so a later boot does not adopt the file. Does not scrub the whole
/// file and does not touch UBUNTU0, the 8 GiB window, or an installed tail.
/// Returns false when no file is held or the signature wipe fails.
pub fn clear_library_operator() -> bool {
    if library_clear_busy() {
        return false;
    }
    if held().is_none() {
        return false;
    }
    let was_large = LARGE_EXTENT.load(Ordering::Acquire);
    let zeros = [0u8; 512];
    if !write_upload_bytes(ISO_PVD_OFF, &zeros) {
        return false;
    }
    if !crate::mgmt::megaraid::perc_wipe_iso_meta() {
        clear_held();
        return false;
    }
    clear_held();
    RECEIVED.store(0, Ordering::Release);
    DISK_BOOTED.store(false, Ordering::Release);
    if was_large {
        let _ = crate::mgmt::disk_store::delete_large_iso_extent();
    }
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        crate::boot::serial::write_line_nowait(
            "boot: M8.8 library ISO cleared (signature sector only; disks unchanged)",
        );
    }
    true
}

/// A failed install keeps the file so the operator does not upload it again.
pub fn note_install_failed() {
    DISK_BOOTED.store(false, Ordering::Release);
}

fn clear_held() {
    LIB_OFF.store(0, Ordering::Release);
    LIB_LEN.store(0, Ordering::Release);
    RECEIVED.store(0, Ordering::Release);
    sha_reset();
    ISO_NAME_LEN.store(0, Ordering::Release);
    LARGE_EXTENT.store(false, Ordering::Release);
    for slot in 0..crate::guest::slot::MAX_GUESTS {
        CD_BOOT.of(slot).store(false, Ordering::Release);
    }
}

/// A new library file is not the CD of any slot until Guests chooses it.
fn forget_cd_everywhere() {
    for slot in 0..crate::guest::slot::MAX_GUESTS {
        CD_BOOT.of(slot).store(false, Ordering::Release);
        DISK_BOOTED.of(slot).store(false, Ordering::Release);
    }
}

/// One POST body. Fits the 8 KiB coexist receive buffer with the headers.
/// One Guests POST. 64 KiB, 512-byte aligned, inside the TLS accumulator.
pub const LIBRARY_HTTP_CHUNK: usize = 64 * 1024;
const _: () = assert!(LIBRARY_HTTP_CHUNK + 8 * 1024 <= crate::mgmt::tls_coexist::COEXIST_RX_ACC_N);

static RECEIVED: AtomicU64 = AtomicU64::new(0);
static SHA: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static mut SHA_H: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];
static mut SHA_TOTAL: u64 = 0;
static mut SHA_FINAL: [u8; 32] = [0; 32];
static mut ISO_NAME: [u8; 64] = [0; 64];
static ISO_NAME_LEN: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// Streaming SHA-256. Chunks are multiples of 512, so no partial block is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sha256Stream {
    pub h: [u32; 8],
    pub total_bytes: u64,
}

impl Sha256Stream {
    pub const fn new() -> Self {
        Self {
            h: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            total_bytes: 0,
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        assert!(data.len() % 64 == 0);
        let mut off = 0;
        while off < data.len() {
            self.block(&data[off..off + 64]);
            off += 64;
            self.total_bytes += 64;
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let bits = self.total_bytes.wrapping_mul(8);
        let mut block = [0u8; 64];
        block[0] = 0x80;
        let n = self.total_bytes % 64;
        // Callers finish on a 64-byte boundary, so the pad starts a new block.
        let _ = n;
        block[56..64].copy_from_slice(&bits.to_be_bytes());
        self.block(&block);
        let mut out = [0u8; 32];
        for (i, w) in self.h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&w.to_be_bytes());
        }
        out
    }

    fn block(&mut self, chunk: &[u8]) {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut a = self.h[0];
        let mut b = self.h[1];
        let mut c = self.h[2];
        let mut d = self.h[3];
        let mut e = self.h[4];
        let mut f = self.h[5];
        let mut g = self.h[6];
        let mut h = self.h[7];
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.h[0] = self.h[0].wrapping_add(a);
        self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c);
        self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e);
        self.h[5] = self.h[5].wrapping_add(f);
        self.h[6] = self.h[6].wrapping_add(g);
        self.h[7] = self.h[7].wrapping_add(h);
    }
}

fn sha_reset() {
    // SAFETY: upload path is one writer.
    unsafe {
        SHA_H = Sha256Stream::new().h;
        SHA_TOTAL = 0;
        SHA_FINAL = [0; 32];
    }
    SHA.store(false, Ordering::Release);
}

fn sha_update(data: &[u8]) {
    if data.is_empty() {
        return;
    }
    // SAFETY: one upload writer.
    unsafe {
        let mut s = Sha256Stream {
            h: SHA_H,
            total_bytes: SHA_TOTAL,
        };
        s.update(data);
        SHA_H = s.h;
        SHA_TOTAL = s.total_bytes;
    }
}

fn sha_finish() -> [u8; 32] {
    // SAFETY: one upload writer.
    let dig = unsafe {
        let s = Sha256Stream {
            h: SHA_H,
            total_bytes: SHA_TOTAL,
        };
        let dig = s.finalize();
        SHA_FINAL = dig;
        dig
    };
    SHA.store(true, Ordering::Release);
    dig
}

fn set_iso_name(name: &[u8]) {
    let n = name.len().min(64);
    // SAFETY: one upload writer.
    unsafe {
        ISO_NAME = [0; 64];
        ISO_NAME[..n].copy_from_slice(&name[..n]);
    }
    ISO_NAME_LEN.store(n as u8, Ordering::Release);
}

/// Stored upload name. Empty when the client did not send one.
pub fn held_name() -> ([u8; 64], usize) {
    iso_name_bytes()
}

/// Upload name for COM2, or `library.iso` when the client sent none.
/// Control bytes and non-ASCII are replaced with `?` so the serial line stays printable.
pub fn iso_name_or_default() -> ([u8; 64], usize) {
    let (mut name, n) = iso_name_bytes();
    if n == 0 {
        let fallback = b"library.iso";
        name[..fallback.len()].copy_from_slice(fallback);
        (name, fallback.len())
    } else {
        for b in &mut name[..n] {
            if !(0x20..=0x7e).contains(b) {
                *b = b'?';
            }
        }
        (name, n)
    }
}

fn iso_name_bytes() -> ([u8; 64], usize) {
    let n = (ISO_NAME_LEN.load(Ordering::Acquire) as usize).min(64);
    let mut buf = [0u8; 64];
    // SAFETY: the name is only replaced by the upload writer.
    unsafe {
        buf[..n].copy_from_slice(&ISO_NAME[..n]);
    }
    (buf, n)
}

fn sanitize_filename(head: &str) -> ([u8; 64], u8) {
    let mut out = [0u8; 64];
    let mut n = 0u8;
    let Some(raw) = head.lines().find_map(|line| {
        line.strip_prefix("X-Raynu-Filename:")
            .or_else(|| line.strip_prefix("x-raynu-filename:"))
    }) else {
        return (out, 0);
    };
    for b in raw.trim().bytes() {
        if n as usize >= 64 {
            break;
        }
        if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') {
            out[n as usize] = b;
            n += 1;
        }
    }
    (out, n)
}

/// One sector at `iso_meta_lba`. Bit 0 is complete. Bit 1 is a final digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IsoMeta {
    pub flags: u8,
    pub spare_off: u64,
    pub total_bytes: u64,
    pub received_bytes: u64,
    pub sha_h: [u32; 8],
    pub sha_final: [u8; 32],
    pub name_len: u8,
    pub name: [u8; 64],
}

fn meta_sum(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0u32, |a, b| a.wrapping_add(u32::from(*b)))
}

pub fn encode_iso_meta(meta: &IsoMeta, buf: &mut [u8; 512]) -> bool {
    if meta.name_len as usize > 64 {
        return false;
    }
    buf.fill(0);
    buf[..8].copy_from_slice(ISO_META_MAGIC);
    buf[8] = 1;
    buf[9] = meta.flags;
    buf[16..24].copy_from_slice(&meta.spare_off.to_le_bytes());
    buf[24..32].copy_from_slice(&meta.total_bytes.to_le_bytes());
    buf[32..40].copy_from_slice(&meta.received_bytes.to_le_bytes());
    for (i, w) in meta.sha_h.iter().enumerate() {
        buf[40 + i * 4..44 + i * 4].copy_from_slice(&w.to_le_bytes());
    }
    buf[72..104].copy_from_slice(&meta.sha_final);
    buf[104] = meta.name_len;
    let n = meta.name_len as usize;
    buf[105..105 + n].copy_from_slice(&meta.name[..n]);
    let sum = meta_sum(&buf[..508]);
    buf[508..512].copy_from_slice(&sum.to_le_bytes());
    true
}

pub fn decode_iso_meta(buf: &[u8]) -> Option<IsoMeta> {
    if buf.len() < 512 || &buf[..8] != ISO_META_MAGIC || buf[8] != 1 {
        return None;
    }
    let sum = u32::from_le_bytes(buf[508..512].try_into().ok()?);
    if sum != meta_sum(&buf[..508]) {
        return None;
    }
    let name_len = buf[104];
    if name_len as usize > 64 {
        return None;
    }
    let mut sha_h = [0u32; 8];
    for (i, w) in sha_h.iter_mut().enumerate() {
        *w = u32::from_le_bytes(buf[40 + i * 4..44 + i * 4].try_into().ok()?);
    }
    let mut sha_final = [0u8; 32];
    sha_final.copy_from_slice(&buf[72..104]);
    let mut name = [0u8; 64];
    let n = name_len as usize;
    name[..n].copy_from_slice(&buf[105..105 + n]);
    Some(IsoMeta {
        flags: buf[9],
        spare_off: u64::from_le_bytes(buf[16..24].try_into().ok()?),
        total_bytes: u64::from_le_bytes(buf[24..32].try_into().ok()?),
        received_bytes: u64::from_le_bytes(buf[32..40].try_into().ok()?),
        sha_h,
        sha_final,
        name_len,
        name,
    })
}

/// The checkpoint the flush writes. Complete sets both flag bits.
pub fn capture_iso_meta() -> [u8; 512] {
    let (name, name_n) = iso_name_bytes();
    let complete = library_complete();
    let mut meta = IsoMeta {
        flags: if complete { 0b11 } else { 0 },
        spare_off: held().map(|p| p.spare_off).unwrap_or(0),
        total_bytes: held_bytes(),
        received_bytes: received_bytes(),
        sha_h: Sha256Stream::new().h,
        sha_final: [0; 32],
        name_len: name_n as u8,
        name,
    };
    // SAFETY: one upload writer.
    unsafe {
        meta.sha_h = SHA_H;
        if complete {
            meta.sha_final = SHA_FINAL;
        }
    }
    let mut sector = [0u8; 512];
    let _ = encode_iso_meta(&meta, &mut sector);
    sector
}

/// Restore a partial or ready upload. Does not arm the CD.
pub fn restore_iso_meta(meta: &IsoMeta) -> bool {
    if meta.total_bytes == 0 || meta.received_bytes > meta.total_bytes {
        return false;
    }
    let Some(meta_end) = meta.spare_off.checked_add(meta.total_bytes) else {
        return false;
    };
    let spare = spare_for_upload();
    let high = library_floor(spare, meta.total_bytes);
    let at_high_end = high.is_some_and(|floor| meta.spare_off == floor);
    if !at_high_end {
        let Some((off, bytes)) = crate::mgmt::disk_store::large_iso_extent() else {
            return false;
        };
        let Some(ext_end) = off.checked_add(bytes) else {
            return false;
        };
        if meta.spare_off < off || meta_end > ext_end {
            return false;
        }
        LARGE_EXTENT.store(true, Ordering::Release);
    } else {
        LARGE_EXTENT.store(false, Ordering::Release);
    }
    LIB_OFF.store(meta.spare_off, Ordering::Release);
    LIB_LEN.store(meta.total_bytes, Ordering::Release);
    RECEIVED.store(meta.received_bytes, Ordering::Release);
    // SAFETY: boot and the upload writer do not overlap.
    unsafe {
        SHA_H = meta.sha_h;
        SHA_TOTAL = meta.received_bytes;
        SHA_FINAL = meta.sha_final;
    }
    SHA.store(meta.flags & 0b10 != 0, Ordering::Release);
    set_iso_name(&meta.name[..meta.name_len as usize]);
    true
}

pub fn held_sha256() -> Option<[u8; 32]> {
    if SHA.load(Ordering::Acquire) {
        Some(unsafe { SHA_FINAL })
    } else {
        None
    }
}

/// `GET /perc/library/status`
pub fn library_status_json(buf: &mut [u8]) -> usize {
    let total = held_bytes();
    let got = received_bytes();
    let state: &[u8] = if total == 0 && got == 0 {
        b"none"
    } else if library_complete() {
        b"ready"
    } else {
        b"partial"
    };
    let pct = if total == 0 {
        0
    } else {
        (got.saturating_mul(100) / total) as u32
    };
    let mut n = 0usize;
    let prefix = b"{\"ok\":true,\"state\":\"";
    buf[..prefix.len()].copy_from_slice(prefix);
    n = prefix.len();
    buf[n..n + state.len()].copy_from_slice(state);
    n += state.len();
    let mid = b"\",\"name\":\"";
    buf[n..n + mid.len()].copy_from_slice(mid);
    n += mid.len();
    let (name, name_n) = iso_name_bytes();
    buf[n..n + name_n].copy_from_slice(&name[..name_n]);
    n += name_n;
    let tot = b"\",\"total\":";
    buf[n..n + tot.len()].copy_from_slice(tot);
    n += tot.len();
    n += write_u64_dec(&mut buf[n..], total);
    let rec = b",\"received\":";
    buf[n..n + rec.len()].copy_from_slice(rec);
    n += rec.len();
    n += write_u64_dec(&mut buf[n..], got);
    let p = b",\"pct\":";
    buf[n..n + p.len()].copy_from_slice(p);
    n += p.len();
    n += write_u64_dec(&mut buf[n..], u64::from(pct));
    let sh = b",\"sha256\":\"";
    buf[n..n + sh.len()].copy_from_slice(sh);
    n += sh.len();
    if let Some(dig) = held_sha256() {
        n += hex32(&dig, &mut buf[n..]);
    }
    let end: &[u8] = match (present_as_cd(), LARGE_EXTENT.load(Ordering::Acquire)) {
        (true, true) => b"\",\"cd\":true,\"large\":true}",
        (true, false) => b"\",\"cd\":true,\"large\":false}",
        (false, true) => b"\",\"cd\":false,\"large\":true}",
        (false, false) => b"\",\"cd\":false,\"large\":false}",
    };
    buf[n..n + end.len()].copy_from_slice(end);
    n + end.len()
}

fn hex32(dig: &[u8; 32], out: &mut [u8]) -> usize {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for (i, b) in dig.iter().enumerate() {
        out[i * 2] = HEX[(b >> 4) as usize];
        out[i * 2 + 1] = HEX[(b & 0xf) as usize];
    }
    64
}

/// Bytes of the file received so far.
pub fn received_bytes() -> u64 {
    RECEIVED.load(Ordering::Acquire)
}

/// Read `buf` from the stored file. Host and QEMU have no spare, so this
/// returns false there. Iron reads the library LBAs.
pub fn read_at(off: u64, buf: &mut [u8]) -> bool {
    let Some(place) = held() else {
        return false;
    };
    if buf.is_empty() || off % 512 != 0 || buf.len() % 512 != 0 {
        return false;
    }
    let end = match off.checked_add(buf.len() as u64) {
        Some(e) => e,
        None => return false,
    };
    if end > place.bytes {
        return false;
    }
    let mut done = 0usize;
    while done < buf.len() {
        let Some(lba) = library_chunk_lba(off + done as u64) else {
            return false;
        };
        let n = crate::mgmt::megaraid::perc_io_chunk_var(
            buf.len() - done,
            crate::mgmt::megaraid::PERC_GUEST_XFER_MAX,
        );
        if n == 0 {
            return false;
        }
        if !crate::mgmt::megaraid::perc_spare_read(lba, &mut buf[done..done + n]) {
            return false;
        }
        done += n;
    }
    true
}

/// Read `buf` from the stored file. The offset and length need not be
/// 512-byte aligned. Host and QEMU have no spare, so this returns false there.
pub fn read_bytes(off: u64, buf: &mut [u8]) -> bool {
    if buf.is_empty() || held().is_none() {
        return false;
    }
    let Some(end) = off.checked_add(buf.len() as u64) else {
        return false;
    };
    if end > held_bytes() {
        return false;
    }
    let mut done = 0usize;
    while done < buf.len() {
        let at = off + done as u64;
        let aligned = at & !511;
        let skip = (at - aligned) as usize;
        let mut sector = [0u8; 512];
        if !read_at(aligned, &mut sector) {
            return false;
        }
        let n = (512 - skip).min(buf.len() - done);
        buf[done..done + n].copy_from_slice(&sector[skip..skip + n]);
        done += n;
    }
    true
}

/// Accept one aligned chunk of the operator's ISO.
///
/// `off == 0` starts the library, unless the same file is already held.
/// A repeat of a prefix returns the bytes already stored so the page can
/// continue. Chunks after that must arrive in order. The last chunk leaves
/// the file waiting. Guests chooses it before it becomes a CD. The bytes
/// are not patched. Host tests accept the plan without a controller.
pub fn accept_upload(off: u64, total: u64, body: &[u8], name: &[u8]) -> Result<(), &'static str> {
    if total == 0 || total % 512 != 0 || body.is_empty() || body.len() % 512 != 0 {
        return fail_upload(total, "align");
    }
    if body.len() > LIBRARY_HTTP_CHUNK {
        return fail_upload(total, "chunk");
    }
    if off == 0 {
        if let Some(place) = held() {
            let got = RECEIVED.load(Ordering::Acquire);
            if place.bytes != total && got > 0 {
                return Err("held");
            }
            if place.bytes == total && got > 0 {
                return Ok(());
            }
        }
        clear_held();
        let spare = spare_for_upload();
        let occupied = crate::mgmt::guest_catalog::occupied_guest_end();
        if begin_library(spare, occupied, total).is_none() {
            if !crate::mgmt::disk_store::attached() {
                return fail_upload(total, "place");
            }
            let Ok(extent_off) = crate::mgmt::disk_store::ensure_large_iso_extent(total) else {
                return fail_upload(total, "place");
            };
            LIB_OFF.store(extent_off, Ordering::Release);
            LIB_LEN.store(total, Ordering::Release);
            LARGE_EXTENT.store(true, Ordering::Release);
            forget_cd_everywhere();
        }
        if !name.is_empty() {
            set_iso_name(name);
        }
    }
    let got = RECEIVED.load(Ordering::Acquire);
    if off.saturating_add(body.len() as u64) <= got {
        return Ok(());
    }
    if off != got {
        return fail_upload(total, "order");
    }
    let Some(place) = held() else {
        return Err("empty");
    };
    if place.bytes != total {
        return Err("size");
    }
    let mut done = 0usize;
    while done < body.len() {
        let at = off + done as u64;
        let Some(lba) = library_chunk_lba(at) else {
            return Err("lba");
        };
        let n = upload_write_len(lba, body.len() - done);
        if !write_upload_bytes(at, &body[done..done + n]) {
            return fail_upload(total, "write");
        }
        done += n;
    }
    sha_update(body);
    let next = off + body.len() as u64;
    RECEIVED.store(next, Ordering::Release);
    if next == total {
        let dig = sha_finish();
        note_library_stored();
        note_c6_ready(total, &dig);
    }
    if got / ISO_META_FLUSH != next / ISO_META_FLUSH || next == total {
        let _ = crate::mgmt::megaraid::perc_flush_iso_meta();
    }
    if library_progress_due(off, next, total) {
        note_library_progress(next, total);
    }
    Ok(())
}

/// True when `next` crosses a 64 MiB mark and is not the final byte.
/// The final byte prints `library CD stored` instead.
pub fn library_progress_due(prev: u64, next: u64, total: u64) -> bool {
    if next == 0 || next >= total || LIBRARY_PROGRESS_STEP == 0 {
        return false;
    }
    prev / LIBRARY_PROGRESS_STEP != next / LIBRARY_PROGRESS_STEP
}

/// The listen loop calls this once per exchange. True only for a library POST.
pub fn take_exchange_quiet() -> bool {
    LOG_QUIET.swap(false, Ordering::AcqRel)
}

fn spare_for_upload() -> u64 {
    let live = crate::mgmt::megaraid::perc_spare_bytes();
    if live != 0 {
        live
    } else {
        crate::mgmt::megaraid::IRON_LD1_BYTES
    }
}

/// 64 KiB when the spare LBA is aligned for one write, else 4 KiB, else 512.
fn upload_write_len(lba: u64, remain: usize) -> usize {
    let big = LIBRARY_HTTP_CHUNK;
    if remain >= big && lba % (big as u64 / 512) == 0 {
        return big;
    }
    let chunk = crate::mgmt::megaraid::PERC_IMAGE_CHUNK_BYTES as usize;
    if remain >= chunk && lba % u64::from(crate::mgmt::megaraid::PERC_IMAGE_CHUNK_SECTORS) == 0 {
        chunk
    } else {
        512
    }
}

fn fail_upload(total: u64, reason: &'static str) -> Result<(), &'static str> {
    note_library_stopped(RECEIVED.load(Ordering::Acquire), total);
    Err(reason)
}

fn write_upload_bytes(off: u64, bytes: &[u8]) -> bool {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        crate::mgmt::megaraid::perc_library_write(off, bytes)
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = (off, bytes);
        true
    }
}

fn note_library_stopped(got: u64, total: u64) {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        let mut line = [0u8; 80];
        let prefix = b"boot: M8.8 library stopped ";
        line[..prefix.len()].copy_from_slice(prefix);
        let mut n = prefix.len();
        n += write_u64_dec(&mut line[n..], got);
        line[n] = b'/';
        n += 1;
        n += write_u64_dec(&mut line[n..], total);
        if let Ok(text) = core::str::from_utf8(&line[..n]) {
            crate::boot::serial::write_line_nowait(text);
        }
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = (got, total);
    }
}

fn note_library_progress(got: u64, total: u64) {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        let mut line = [0u8; 72];
        let prefix = b"boot: M8.8 library ";
        line[..prefix.len()].copy_from_slice(prefix);
        let mut n = prefix.len();
        n += write_u64_dec(&mut line[n..], got);
        line[n] = b'/';
        n += 1;
        n += write_u64_dec(&mut line[n..], total);
        if let Ok(text) = core::str::from_utf8(&line[..n]) {
            crate::boot::serial::write_line_nowait(text);
        }
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = (got, total);
    }
}

fn note_c6_ready(total: u64, dig: &[u8; 32]) {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        let mut line = [0u8; 128];
        let prefix = b"boot: C6 library ISO ready bytes=";
        line[..prefix.len()].copy_from_slice(prefix);
        let mut n = prefix.len();
        n += write_u64_dec(&mut line[n..], total);
        let mid = b" sha256=";
        line[n..n + mid.len()].copy_from_slice(mid);
        n += mid.len();
        n += hex32(dig, &mut line[n..]);
        if let Ok(text) = core::str::from_utf8(&line[..n]) {
            crate::boot::serial::write_line_nowait(text);
        }
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = (total, dig);
    }
}

fn log_library_iso(prefix: &str) {
    #[cfg(all(target_os = "uefi", feature = "uefi-bin"))]
    {
        let (name, name_n) = iso_name_or_default();
        let mut line = [0u8; 160];
        let suffix = b"; bytes unchanged)";
        let prefix_b = prefix.as_bytes();
        if prefix_b.len() + name_n + suffix.len() > line.len() {
            return;
        }
        let mut n = 0usize;
        line[n..n + prefix_b.len()].copy_from_slice(prefix_b);
        n += prefix_b.len();
        line[n..n + name_n].copy_from_slice(&name[..name_n]);
        n += name_n;
        line[n..n + suffix.len()].copy_from_slice(suffix);
        n += suffix.len();
        if let Ok(text) = core::str::from_utf8(&line[..n]) {
            crate::boot::serial::write_line_nowait(text);
        }
    }
    #[cfg(not(all(target_os = "uefi", feature = "uefi-bin")))]
    {
        let _ = prefix;
    }
}

fn note_library_stored() {
    log_library_iso("boot: M8.8 library CD stored (");
}

/// `POST /perc/library/{off}/{total}` with a raw body. `None` when this is
/// not that request. Binary bodies never go through the UTF-8 HTTP parser.
pub fn library_http_response(raw: &[u8], out: &mut [u8]) -> Option<usize> {
    if !raw.starts_with(b"POST /perc/library/") {
        return None;
    }
    LOG_QUIET.store(true, Ordering::Release);
    let header_end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = core::str::from_utf8(&raw[..header_end]).ok()?;
    let body = &raw[header_end + 4..];
    let path = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/perc/library/");
    if let Some(n) =
        crate::mgmt::http::raw_authz(head, crate::mgmt::api::RestMethod::Post, path, out)
    {
        return Some(n);
    }
    if !library_authorized(head) {
        return Some(library_status(
            401,
            b"{\"ok\":false,\"reason\":\"auth\"}",
            out,
        ));
    }
    if head
        .lines()
        .next()
        .is_some_and(|line| line.starts_with("POST /perc/library/clear "))
    {
        return Some(if library_clear_busy() {
            library_status(409, b"{\"ok\":false,\"reason\":\"busy\"}", out)
        } else if clear_library_operator() {
            library_status(200, b"{\"ok\":true,\"cleared\":true}", out)
        } else {
            library_status(409, b"{\"ok\":false,\"reason\":\"empty\"}", out)
        });
    }
    let (off, total) = match library_path_off(head) {
        Some(v) => v,
        None => {
            return Some(library_status(
                400,
                b"{\"ok\":false,\"reason\":\"path\"}",
                out,
            ))
        }
    };
    let (fname, fname_n) = sanitize_filename(head);
    match accept_upload(off, total, body, &fname[..fname_n as usize]) {
        Ok(()) => {
            let armed: &[u8] = if answerer_quiet() { b"true" } else { b"false" };
            let mut msg = [0u8; 192];
            let prefix = b"{\"ok\":true,\"received\":";
            msg[..prefix.len()].copy_from_slice(prefix);
            let mut n = prefix.len();
            n += write_u64_dec(&mut msg[n..], received_bytes());
            if library_complete() {
                if let Some(dig) = held_sha256() {
                    let mid = b",\"total\":";
                    msg[n..n + mid.len()].copy_from_slice(mid);
                    n += mid.len();
                    n += write_u64_dec(&mut msg[n..], total);
                    let done = b",\"done\":true,\"sha256\":\"";
                    msg[n..n + done.len()].copy_from_slice(done);
                    n += done.len();
                    n += hex32(&dig, &mut msg[n..]);
                    msg[n] = b'"';
                    n += 1;
                }
            }
            let mid = b",\"cd\":";
            msg[n..n + mid.len()].copy_from_slice(mid);
            n += mid.len();
            msg[n..n + armed.len()].copy_from_slice(armed);
            n += armed.len();
            msg[n] = b'}';
            n += 1;
            Some(library_status(200, &msg[..n], out))
        }
        Err(reason) => {
            let mut msg = [0u8; 96];
            let prefix = b"{\"ok\":false,\"reason\":\"";
            msg[..prefix.len()].copy_from_slice(prefix);
            let mut n = prefix.len();
            let rb = reason.as_bytes();
            msg[n..n + rb.len()].copy_from_slice(rb);
            n += rb.len();
            msg[n] = b'"';
            n += 1;
            if reason == "held" || reason == "order" {
                let place = held();
                let total_b = place.map(|p| p.bytes).unwrap_or(0);
                let mid = if reason == "held" {
                    b",\"total\":".as_slice()
                } else {
                    b",\"received\":".as_slice()
                };
                msg[n..n + mid.len()].copy_from_slice(mid);
                n += mid.len();
                n += write_u64_dec(
                    &mut msg[n..],
                    if reason == "held" {
                        total_b
                    } else {
                        received_bytes()
                    },
                );
                if reason == "held" {
                    let rec = b",\"received\":";
                    msg[n..n + rec.len()].copy_from_slice(rec);
                    n += rec.len();
                    n += write_u64_dec(&mut msg[n..], received_bytes());
                }
            }
            msg[n] = b'}';
            n += 1;
            Some(library_status(409, &msg[..n], out))
        }
    }
}

fn library_authorized(head: &str) -> bool {
    let token = head.lines().find_map(|line| {
        let rest = line
            .strip_prefix("Authorization:")
            .or_else(|| line.strip_prefix("authorization:"))?;
        let rest = rest.trim();
        crate::mgmt::http::extract_bearer_token(rest)
    });
    crate::mgmt::api::auth_allows(token)
}

fn library_path_off(head: &str) -> Option<(u64, u64)> {
    let line = head.lines().next()?;
    let path = line.split_whitespace().nth(1)?;
    let rest = path.strip_prefix("/perc/library/")?;
    let (off_s, total_s) = rest.split_once('/')?;
    let off = parse_u64(off_s)?;
    let total = parse_u64(total_s)?;
    Some((off, total))
}

fn parse_u64(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 20 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn write_u64_dec(buf: &mut [u8], mut n: u64) -> usize {
    let mut tmp = [0u8; 20];
    let mut i = 20;
    if n == 0 {
        buf[0] = b'0';
        return 1;
    }
    while n > 0 {
        i -= 1;
        tmp[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    let digits = &tmp[i..];
    buf[..digits.len()].copy_from_slice(digits);
    digits.len()
}

fn library_status(status: u16, body: &[u8], out: &mut [u8]) -> usize {
    let reason = if status == 200 {
        "OK"
    } else if status == 401 {
        "Unauthorized"
    } else if status == 409 {
        "Conflict"
    } else {
        "Bad Request"
    };
    let mut head = [0u8; 160];
    let mut n = 0;
    let p = b"HTTP/1.1 ";
    head[n..n + p.len()].copy_from_slice(p);
    n += p.len();
    n += write_u64_dec(&mut head[n..], u64::from(status));
    head[n] = b' ';
    n += 1;
    head[n..n + reason.len()].copy_from_slice(reason.as_bytes());
    n += reason.len();
    let mid = b"\r\nContent-Type: application/json\r\nContent-Length: ";
    head[n..n + mid.len()].copy_from_slice(mid);
    n += mid.len();
    n += write_u64_dec(&mut head[n..], body.len() as u64);
    let end = b"\r\nConnection: keep-alive\r\n\r\n";
    head[n..n + end.len()].copy_from_slice(end);
    n += end.len();
    if n + body.len() > out.len() {
        return 0;
    }
    out[..n].copy_from_slice(&head[..n]);
    out[n..n + body.len()].copy_from_slice(body);
    n + body.len()
}

/// Host tests share the upload statics. Hold this for the whole test.
#[cfg(test)]
pub fn iso_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Host tests only.
#[cfg(test)]
pub fn clear_library_for_test() {
    clear_held();
    DISK_BOOTED.store(false, Ordering::Release);
    RECEIVED.store(0, Ordering::Release);
    LOG_QUIET.store(false, Ordering::Release);
}

#[cfg(test)]
mod iso_library_test {
    use super::*;
    use crate::mgmt::megaraid::{IRON_LD1_BYTES, LAB_UBUNTU0_BYTES, PERC_IMAGE_BYTES};

    #[test]
    fn m88_places_the_next_disk_after_the_tail_and_the_iso_at_the_high_end() {
        let _iso = super::iso_test_lock();
        clear_library_for_test();
        let spare = IRON_LD1_BYTES;
        let window = PERC_IMAGE_BYTES;
        let ten = 10_240u64 * 1024 * 1024;
        let first = place_guest_after_occupied(spare, window, true, window, 0, ten).unwrap();
        assert_eq!(first.spare_off, window);
        let occupied = window + ten;
        let second = place_guest_after_occupied(spare, window, true, occupied, 0, ten).unwrap();
        assert_eq!(second.spare_off, occupied);
        let catalog = crate::mgmt::guest_nic::catalog_off(spare).unwrap();
        assert!(second.spare_off + second.disk_bytes <= catalog);
        let iso = 2u64 * 1024 * 1024 * 1024;
        let lib = place_iso_library(spare, occupied, iso).unwrap();
        assert_eq!(lib.bytes, iso);
        assert!(lib.spare_off + lib.bytes <= catalog);
        assert_eq!(lib.spare_off % LIBRARY_HTTP_CHUNK as u64, 0);
        assert!(catalog - (lib.spare_off + lib.bytes) < LIBRARY_HTTP_CHUNK as u64);
        assert!(lib.spare_off >= occupied);
        assert!(place_guest_after_occupied(spare, window, true, occupied, iso, ten).is_some());
        let huge = lib.spare_off - occupied;
        assert!(
            place_guest_after_occupied(spare, window, true, occupied, iso, huge + 512).is_none()
        );
        assert!(place_iso_library(spare, lib.spare_off + 512, iso).is_none());
        assert!(place_iso_library(
            crate::mgmt::megaraid::DATASTORE_TOO_SMALL_BYTES,
            window,
            iso
        )
        .is_none());
        assert!(place_guest_after_occupied(spare, window, false, window, 0, ten).is_none());
        assert!(place_guest_after_occupied(spare, window, true, window, 0, window).is_none());
        assert!(!adopt_stored_ubuntu(spare, occupied));
        assert_eq!(held_bytes(), 0);
    }

    #[test]
    fn m88_upload_boot_and_reclaim_keep_a_failed_install() {
        let _iso = super::iso_test_lock();
        clear_library_for_test();
        let spare = IRON_LD1_BYTES;
        let window = PERC_IMAGE_BYTES;
        let ten = 10_240u64 * 1024 * 1024;
        let iso = 2u64 * 1024 * 1024 * 1024;
        let occupied = window + ten;
        let place = begin_library(spare, occupied, iso).unwrap();
        assert!(begin_library(spare, occupied, iso).is_none());
        assert_eq!(held_bytes(), iso);
        assert_eq!(library_chunk_lba(0), Some(place.spare_off / 512));
        assert!(library_chunk_lba(1).is_none());
        assert!(library_chunk_lba(iso).is_none());
        assert!(pack_library_chunk(spare, 1, 0, 0x1006000).is_some());
        assert!(pack_library_chunk(
            crate::mgmt::megaraid::DATASTORE_TOO_SMALL_BYTES,
            1,
            0,
            0x1006000
        )
        .is_none());
        assert!(!answerer_quiet());
        assert!(arm_cd_boot());
        assert!(present_as_cd());
        assert!(answerer_quiet());
        assert_eq!(LIBRARY_SERIAL_ARG, "console=ttyS0");
        assert_eq!(
            UBUNTU_2604_LIVE_SERVER_NAME,
            "ubuntu-26.04-live-server-amd64.iso"
        );
        let (fallback, fallback_n) = iso_name_or_default();
        if iso_name_bytes().1 == 0 {
            assert_eq!(&fallback[..fallback_n], b"library.iso");
        } else {
            let (held, held_n) = iso_name_bytes();
            assert_eq!(&fallback[..fallback_n], &held[..held_n]);
        }
        note_install_failed();
        assert_eq!(held_bytes(), iso);
        assert!(note_installed_disk_booted());
        assert_eq!(held_bytes(), iso);
        assert!(present_as_cd());
        assert!(clear_library_operator());
        assert_eq!(held_bytes(), 0);
        assert!(!present_as_cd());
        assert!(!clear_library_operator());
        clear_library_for_test();
    }

    #[test]
    fn m88_http_chunk_arms_the_cd_without_utf8() {
        let _iso = super::iso_test_lock();
        clear_library_for_test();
        let total = 1024u64;
        let mut sector = [0xA5u8; 512];
        sector[0] = 0xFF;
        let mut raw = Vec::new();
        raw.extend_from_slice(
            b"POST /perc/library/0/1024 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\nContent-Length: 512\r\n\r\n",
        );
        raw.extend_from_slice(&sector);
        let mut out = [0u8; 512];
        let n = library_http_response(&raw, &mut out).unwrap();
        let text = core::str::from_utf8(&out[..n]).unwrap_or("");
        assert!(text.contains("200"), "{text}");
        assert!(take_exchange_quiet());
        assert!(!take_exchange_quiet());
        assert_eq!(received_bytes(), 512);
        assert!(!library_complete());
        assert!(!choose_held_library());
        assert!(!present_as_cd());
        let again = library_http_response(&raw, &mut out).unwrap();
        let again_text = core::str::from_utf8(&out[..again]).unwrap_or("");
        assert!(again_text.contains("\"received\":512"), "{again_text}");
        assert_eq!(received_bytes(), 512);
        let _ = take_exchange_quiet();
        assert!(!library_progress_due(0, 4096, 2_918_598_656));
        assert!(library_progress_due(
            64 * 1024 * 1024 - 4096,
            64 * 1024 * 1024,
            2_918_598_656
        ));
        let html = include_str!("../assets/webui.html");
        assert!(html.contains("if(listBusy||up)return"));
        assert!(html.contains("if(up)return"));
        assert!(html.contains("ISO dropped"));
        assert!(html.contains("n=65536"));
        assert!(html.contains("iso-fill"));
        assert!(html.contains("ISO \"+pct+\"%"));
        assert!(html.contains("btn-clr"));
        assert!(html.contains("/perc/library/clear"));
        assert_eq!(LIBRARY_HTTP_CHUNK, 65536);
        assert!(!answerer_quiet());
        raw.clear();
        raw.extend_from_slice(
            b"POST /perc/library/512/1024 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        raw.extend_from_slice(&sector);
        let n = library_http_response(&raw, &mut out).unwrap();
        let text = core::str::from_utf8(&out[..n]).unwrap_or("");
        assert!(text.contains("\"cd\":false"), "{text}");
        assert!(!answerer_quiet());
        assert!(!present_as_cd());
        assert!(library_complete());
        assert!(choose_held_library());
        assert!(present_as_cd());
        assert!(html.contains("id==3"));
        let mut got = [0u8; 512];
        assert!(!read_at(0, &mut got));
        raw.clear();
        raw.extend_from_slice(
            b"POST /perc/library/clear HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        let n = library_http_response(&raw, &mut out).unwrap();
        let text = core::str::from_utf8(&out[..n]).unwrap_or("");
        assert!(text.contains("\"cleared\":true"), "{text}");
        assert_eq!(held_bytes(), 0);
        clear_library_for_test();
    }

    #[test]
    fn c6_sha256_matches_sha2_and_resume_stays_idempotent() {
        let _iso = super::iso_test_lock();
        use sha2::{Digest, Sha256};
        let mut body = [0u8; 1024];
        for (i, b) in body.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        let mut stream = Sha256Stream::new();
        stream.update(&body[..512]);
        let mid = stream;
        stream.update(&body[512..]);
        let dig = stream.finalize();
        let expect = Sha256::digest(&body);
        assert_eq!(dig.as_slice(), expect.as_slice());
        let mut restored = mid;
        restored.update(&body[512..]);
        assert_eq!(restored.finalize(), dig);
        clear_library_for_test();
        let mut raw = Vec::new();
        raw.extend_from_slice(
            b"POST /perc/library/0/1024 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        raw.extend_from_slice(&body[..512]);
        let mut out = [0u8; 512];
        let n = library_http_response(&raw, &mut out).unwrap();
        let partial = core::str::from_utf8(&out[..n]).unwrap();
        assert!(partial.contains("200"), "{partial}");
        let n = library_http_response(&raw, &mut out).unwrap();
        let again = core::str::from_utf8(&out[..n]).unwrap();
        assert!(again.contains("\"received\":512"), "{again}");
        raw.clear();
        raw.extend_from_slice(
            b"POST /perc/library/0/2048 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        raw.extend_from_slice(&body[..512]);
        let n = library_http_response(&raw, &mut out).unwrap();
        let held = core::str::from_utf8(&out[..n]).unwrap();
        assert!(held.contains("409"), "{held}");
        assert!(held.contains("held"), "{held}");
        raw.clear();
        raw.extend_from_slice(
            b"POST /perc/library/512/1024 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        raw.extend_from_slice(&body[512..]);
        let n = library_http_response(&raw, &mut out).unwrap();
        let done = core::str::from_utf8(&out[..n]).unwrap();
        assert!(done.contains("\"cd\":false"), "{done}");
        assert!(done.contains("\"done\":true"), "{done}");
        let hex = held_sha256().unwrap();
        let mut text = [0u8; 64];
        hex32(&hex, &mut text);
        let hex_s = core::str::from_utf8(&text).unwrap();
        assert!(done.contains(hex_s), "{done}");
        let mut status = [0u8; 512];
        let sn = library_status_json(&mut status);
        let st = core::str::from_utf8(&status[..sn]).unwrap();
        assert!(st.contains("\"state\":\"ready\""), "{st}");
        assert!(st.contains("\"cd\":false"), "{st}");
        assert!(st.contains("\"large\":false"), "{st}");
        assert_eq!(high_end_held_bytes(), held_bytes());
        clear_library_for_test();
    }

    #[test]
    fn large_iso_fallback_hides_high_end_hold_and_clear_busy() {
        let _iso = super::iso_test_lock();
        clear_library_for_test();
        crate::mgmt::disk_store::reset_for_test();
        crate::mgmt::disk_store::attach_vd(
            1,
            crate::mgmt::megaraid::IRON_LD1_BYTES,
            false,
            true,
            false,
        )
        .unwrap();
        let total = 5 * 1024 * 1024u64;
        // High-end placement still wins for a file that fits. Force the
        // fallback by asking for a size the high end cannot hold.
        let huge = crate::mgmt::megaraid::IRON_LD1_BYTES;
        assert!(begin_library(crate::mgmt::megaraid::IRON_LD1_BYTES, 0, huge).is_none());
        let off = crate::mgmt::disk_store::ensure_large_iso_extent(total).unwrap();
        LIB_OFF.store(off, Ordering::Release);
        LIB_LEN.store(total, Ordering::Release);
        LARGE_EXTENT.store(true, Ordering::Release);
        assert_eq!(high_end_held_bytes(), 0);
        assert!(library_chunk_lba(0).is_some());
        let mut st = [0u8; 512];
        let n = library_status_json(&mut st);
        let text = core::str::from_utf8(&st[..n]).unwrap();
        assert!(text.contains("\"large\":true"), "{text}");
        crate::guest::slot::set_on(0, true);
        CD_BOOT.of(0).store(true, Ordering::Release);
        assert!(library_clear_busy());
        assert!(!clear_library_operator());
        crate::guest::slot::set_on(0, false);
        CD_BOOT.of(0).store(false, Ordering::Release);
        assert!(clear_library_operator());
        assert!(crate::mgmt::disk_store::large_iso_extent().is_none());
        crate::mgmt::disk_store::reset_for_test();
        clear_library_for_test();
    }

    #[test]
    fn c6_iso_meta_restores_a_partial_upload_and_finishes_the_hash() {
        let _iso = super::iso_test_lock();
        use sha2::{Digest, Sha256};
        clear_library_for_test();
        let mut body = [0u8; 1024];
        for (i, b) in body.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        let mut raw = Vec::new();
        raw.extend_from_slice(
            b"POST /perc/library/0/1024 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\nX-Raynu-Filename: lab_guest.iso\r\n\r\n",
        );
        raw.extend_from_slice(&body[..512]);
        let mut out = [0u8; 768];
        let n = library_http_response(&raw, &mut out).unwrap();
        assert!(core::str::from_utf8(&out[..n]).unwrap().contains("200"));
        let sector = capture_iso_meta();
        let meta = decode_iso_meta(&sector).unwrap();
        let mut mid = Sha256Stream::new();
        mid.update(&body[..512]);
        assert_eq!(meta.sha_h, mid.h, "checkpoint h");
        assert_eq!(meta.received_bytes, 512);
        assert_eq!(meta.total_bytes, 1024);
        assert_eq!(&meta.name[..meta.name_len as usize], b"lab_guest.iso");
        assert_eq!(meta.flags & 1, 0);
        clear_library_for_test();
        assert_eq!(received_bytes(), 0);
        assert!(restore_iso_meta(&meta));
        assert_eq!(received_bytes(), 512);
        raw.clear();
        raw.extend_from_slice(
            b"POST /perc/library/512/1024 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        );
        raw.extend_from_slice(&body[512..]);
        let n = library_http_response(&raw, &mut out).unwrap();
        let done = core::str::from_utf8(&out[..n]).unwrap();
        assert!(done.contains("\"done\":true"), "{done}");
        assert!(done.contains("\"cd\":false"), "{done}");
        let expect = Sha256::digest(&body);
        assert_eq!(held_sha256().unwrap().as_slice(), expect.as_slice());
        let mut status = [0u8; 512];
        let sn = library_status_json(&mut status);
        let st = core::str::from_utf8(&status[..sn]).unwrap();
        assert!(st.contains("lab_guest.iso"), "{st}");
        clear_library_for_test();
    }

    #[test]
    fn restore_iso_meta_rejects_offset_overflow() {
        let _iso = super::iso_test_lock();
        clear_library_for_test();
        let meta = IsoMeta {
            flags: 0,
            spare_off: u64::MAX - 8,
            total_bytes: 16,
            received_bytes: 0,
            sha_h: [0; 8],
            sha_final: [0; 32],
            name_len: 0,
            name: [0; 64],
        };
        assert!(!restore_iso_meta(&meta));
        clear_library_for_test();
    }

    #[test]
    fn b14_iso_name_or_default_sanitizes_com2_bytes() {
        let _iso = super::iso_test_lock();
        clear_library_for_test();
        let (empty, empty_n) = iso_name_or_default();
        assert_eq!(&empty[..empty_n], b"library.iso");

        set_iso_name(b"debian-12.5.0-amd64-netinst.iso");
        let (ok, ok_n) = iso_name_or_default();
        assert_eq!(&ok[..ok_n], b"debian-12.5.0-amd64-netinst.iso");

        set_iso_name(b"bad\r\n\0\xffname.iso");
        let (dirty, dirty_n) = iso_name_or_default();
        assert_eq!(&dirty[..dirty_n], b"bad????name.iso");
        clear_library_for_test();
    }
}
