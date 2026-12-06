//! E11 guest framebuffer (outside Proven Core).
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002 / ADR-021 E11).
//! VERIFICATION: L1 host tests. Host/CI never print an iron marker.
//!
//! Each slot owns two 2 MiB frames. Rows 0..512 live in the first frame
//! (exactly 2 MiB). Rows 512..768 live in the second (exactly 1 MiB of the
//! 2 MiB frame). No scanline crosses that boundary, so the frames need not
//! be adjacent. The guest sees them as one BGRA surface at `0xE0000000`.

use crate::guest::slot::{PerGuest, MAX_GUESTS};
use crate::per_guest;
use core::sync::atomic::{AtomicU64, Ordering};

pub const FB_GPA: u64 = 0xE000_0000;
pub const FB_MAP_BYTES: u64 = 4 * 1024 * 1024;
pub const FB_WIDTH: usize = 1024;
pub const FB_HEIGHT: usize = 768;
pub const FB_STRIDE: usize = 1024;
pub const FB_ROW_BYTES: usize = FB_STRIDE * 4;
pub const FB_BYTES: usize = 3_145_728;
/// Rows in the first 2 MiB frame. `512 * 4096 = 2 MiB`.
pub const FB_SPLIT_ROW: usize = 512;

const EFI_SUCCESS: u64 = 0;
const EFI_INVALID_PARAMETER: u64 = 0x8000_0000_0000_0002;
const EFI_DEVICE_ERROR: u64 = 0x8000_0000_0000_0007;

static FB_HPA0: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));
static FB_HPA1: PerGuest<AtomicU64> = per_guest!(AtomicU64::new(0));

/// Host-test stand-in for the two frames. Zero means "use the real HPAs".
#[cfg(test)]
static TEST_PLANE0: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static TEST_PLANE1: AtomicU64 = AtomicU64::new(0);

/// Remember the frames for `slot`. `(0, 0)` clears them (guest stop).
pub fn set_slot_hpas(slot: usize, hpa0: u64, hpa1: u64) {
    if slot >= MAX_GUESTS {
        return;
    }
    FB_HPA0.of(slot).store(hpa0, Ordering::Release);
    FB_HPA1.of(slot).store(hpa1, Ordering::Release);
}

pub fn slot_hpas(slot: usize) -> (u64, u64) {
    if slot >= MAX_GUESTS {
        return (0, 0);
    }
    (
        FB_HPA0.of(slot).load(Ordering::Acquire),
        FB_HPA1.of(slot).load(Ordering::Acquire),
    )
}

#[cfg(test)]
pub fn set_test_planes(plane0: *mut u8, plane1: *mut u8) {
    TEST_PLANE0.store(plane0 as u64, Ordering::Release);
    TEST_PLANE1.store(plane1 as u64, Ordering::Release);
}

/// Start of scanline `y` (4096 bytes). Rows `0..512` come from `hpa0`.
/// Rows `512..768` come from `hpa1`.
pub fn row_bytes(slot: usize, y: usize) -> Option<*mut u8> {
    if y >= FB_HEIGHT || slot >= MAX_GUESTS {
        return None;
    }
    let (base, row) = plane_and_row(slot, y)?;
    Some(base.wrapping_add(row * FB_ROW_BYTES))
}

fn plane_and_row(slot: usize, y: usize) -> Option<(*mut u8, usize)> {
    #[cfg(test)]
    {
        let p0 = TEST_PLANE0.load(Ordering::Acquire);
        let p1 = TEST_PLANE1.load(Ordering::Acquire);
        if p0 != 0 && p1 != 0 {
            return if y < FB_SPLIT_ROW {
                Some((p0 as *mut u8, y))
            } else {
                Some((p1 as *mut u8, y - FB_SPLIT_ROW))
            };
        }
    }
    let (h0, h1) = slot_hpas(slot);
    if h0 == 0 || h1 == 0 {
        return None;
    }
    if y < FB_SPLIT_ROW {
        Some((h0 as *mut u8, y))
    } else {
        Some((h1 as *mut u8, y - FB_SPLIT_ROW))
    }
}

fn fb_ready(slot: usize) -> bool {
    row_bytes(slot, 0).is_some()
}

/// Paint the 3 MiB surface black. A missing surface is a no-op.
pub fn clear_fb(slot: usize) {
    if !fb_ready(slot) {
        return;
    }
    for y in 0..FB_HEIGHT {
        let Some(row) = row_bytes(slot, y) else {
            return;
        };
        // SAFETY: `row` is 4096 bytes inside an exclusive frame or the
        // test plane. The guest is not running this scanline's stores.
        // KANI-TARGET: E11 framebuffer clear (outside Proven Core).
        unsafe { core::ptr::write_bytes(row, 0, FB_ROW_BYTES) };
    }
}

fn read_px(slot: usize, x: usize, y: usize) -> Option<[u8; 4]> {
    if x >= FB_WIDTH {
        return None;
    }
    let row = row_bytes(slot, y)?;
    let mut px = [0u8; 4];
    // SAFETY: x is inside the 1024-pixel scanline. KANI-TARGET: E11 pixel read.
    unsafe { core::ptr::copy_nonoverlapping(row.add(x * 4), px.as_mut_ptr(), 4) };
    Some(px)
}

fn write_px(slot: usize, x: usize, y: usize, px: [u8; 4]) -> bool {
    if x >= FB_WIDTH {
        return false;
    }
    let Some(row) = row_bytes(slot, y) else {
        return false;
    };
    // SAFETY: as `read_px`. KANI-TARGET: E11 pixel write (outside Proven Core).
    unsafe { core::ptr::copy_nonoverlapping(px.as_ptr(), row.add(x * 4), 4) };
    true
}

fn rect_inside(x: u64, y: u64, w: u64, h: u64) -> bool {
    if w == 0 || h == 0 {
        return true;
    }
    let Some(x2) = x.checked_add(w) else {
        return false;
    };
    let Some(y2) = y.checked_add(h) else {
        return false;
    };
    x2 <= FB_WIDTH as u64 && y2 <= FB_HEIGHT as u64
}

fn blt_stride(width: u64, delta: u64) -> Option<u64> {
    let min = width.checked_mul(4)?;
    if delta == 0 {
        Some(min)
    } else if delta < min {
        None
    } else {
        Some(delta)
    }
}

fn guest_px(
    read: &mut dyn FnMut(u64, &mut [u8]) -> bool,
    addr: u64,
) -> Option<[u8; 4]> {
    let mut px = [0u8; 4];
    if read(addr, &mut px) {
        Some(px)
    } else {
        None
    }
}

/// `EFI_GRAPHICS_OUTPUT_PROTOCOL.Blt`. `op` is the UEFI `EFI_GRAPHICS_OUTPUT_BLT_OPERATION`.
pub fn gop_blt(
    slot: usize,
    op: u32,
    blt_buffer: u64,
    src_x: u64,
    src_y: u64,
    dst_x: u64,
    dst_y: u64,
    width: u64,
    height: u64,
    delta: u64,
    read_guest: &mut dyn FnMut(u64, &mut [u8]) -> bool,
    write_guest: &mut dyn FnMut(u64, &[u8]) -> bool,
) -> u64 {
    if width == 0 || height == 0 {
        return EFI_SUCCESS;
    }
    if !fb_ready(slot) {
        return EFI_DEVICE_ERROR;
    }
    match op {
        0 => blt_fill(slot, blt_buffer, dst_x, dst_y, width, height, read_guest),
        1 => blt_video_to_buf(
            slot, blt_buffer, src_x, src_y, dst_x, dst_y, width, height, delta, write_guest,
        ),
        2 => blt_buf_to_video(
            slot, blt_buffer, src_x, src_y, dst_x, dst_y, width, height, delta, read_guest,
        ),
        3 => blt_video_to_video(slot, src_x, src_y, dst_x, dst_y, width, height),
        _ => EFI_INVALID_PARAMETER,
    }
}

fn blt_fill(
    slot: usize,
    blt_buffer: u64,
    dst_x: u64,
    dst_y: u64,
    width: u64,
    height: u64,
    read_guest: &mut dyn FnMut(u64, &mut [u8]) -> bool,
) -> u64 {
    if blt_buffer == 0 || !rect_inside(dst_x, dst_y, width, height) {
        return EFI_INVALID_PARAMETER;
    }
    let Some(px) = guest_px(read_guest, blt_buffer) else {
        return EFI_INVALID_PARAMETER;
    };
    for row in 0..height {
        for col in 0..width {
            if !write_px(slot, (dst_x + col) as usize, (dst_y + row) as usize, px) {
                return EFI_INVALID_PARAMETER;
            }
        }
    }
    EFI_SUCCESS
}

fn blt_video_to_buf(
    slot: usize,
    blt_buffer: u64,
    src_x: u64,
    src_y: u64,
    dst_x: u64,
    dst_y: u64,
    width: u64,
    height: u64,
    delta: u64,
    write_guest: &mut dyn FnMut(u64, &[u8]) -> bool,
) -> u64 {
    if blt_buffer == 0 || !rect_inside(src_x, src_y, width, height) {
        return EFI_INVALID_PARAMETER;
    }
    let Some(stride) = blt_stride(width, delta) else {
        return EFI_INVALID_PARAMETER;
    };
    if dst_x.checked_add(width).is_none() {
        return EFI_INVALID_PARAMETER;
    }
    for row in 0..height {
        let Some(base) = (dst_y + row).checked_mul(stride) else {
            return EFI_INVALID_PARAMETER;
        };
        for col in 0..width {
            let Some(px) = read_px(slot, (src_x + col) as usize, (src_y + row) as usize) else {
                return EFI_INVALID_PARAMETER;
            };
            let Some(off) = base.checked_add((dst_x + col) * 4) else {
                return EFI_INVALID_PARAMETER;
            };
            let Some(addr) = blt_buffer.checked_add(off) else {
                return EFI_INVALID_PARAMETER;
            };
            if !write_guest(addr, &px) {
                return EFI_INVALID_PARAMETER;
            }
        }
    }
    EFI_SUCCESS
}

fn blt_buf_to_video(
    slot: usize,
    blt_buffer: u64,
    src_x: u64,
    src_y: u64,
    dst_x: u64,
    dst_y: u64,
    width: u64,
    height: u64,
    delta: u64,
    read_guest: &mut dyn FnMut(u64, &mut [u8]) -> bool,
) -> u64 {
    if blt_buffer == 0 || !rect_inside(dst_x, dst_y, width, height) {
        return EFI_INVALID_PARAMETER;
    }
    let Some(stride) = blt_stride(width, delta) else {
        return EFI_INVALID_PARAMETER;
    };
    for row in 0..height {
        let Some(base) = (src_y + row).checked_mul(stride) else {
            return EFI_INVALID_PARAMETER;
        };
        for col in 0..width {
            let Some(off) = base.checked_add((src_x + col) * 4) else {
                return EFI_INVALID_PARAMETER;
            };
            let Some(addr) = blt_buffer.checked_add(off) else {
                return EFI_INVALID_PARAMETER;
            };
            let Some(px) = guest_px(read_guest, addr) else {
                return EFI_INVALID_PARAMETER;
            };
            if !write_px(slot, (dst_x + col) as usize, (dst_y + row) as usize, px) {
                return EFI_INVALID_PARAMETER;
            }
        }
    }
    EFI_SUCCESS
}

fn blt_video_to_video(
    slot: usize,
    src_x: u64,
    src_y: u64,
    dst_x: u64,
    dst_y: u64,
    width: u64,
    height: u64,
) -> u64 {
    if !rect_inside(src_x, src_y, width, height) || !rect_inside(dst_x, dst_y, width, height) {
        return EFI_INVALID_PARAMETER;
    }
    let rev_y = dst_y > src_y || (dst_y == src_y && dst_x > src_x);
    let mut row_i = 0u64;
    while row_i < height {
        let row = if rev_y { height - 1 - row_i } else { row_i };
        let sy = src_y + row;
        let dy = dst_y + row;
        let rev_x = dst_y == src_y && dst_x > src_x;
        let mut col_i = 0u64;
        while col_i < width {
            let col = if rev_x { width - 1 - col_i } else { col_i };
            let Some(px) = read_px(slot, (src_x + col) as usize, sy as usize) else {
                return EFI_INVALID_PARAMETER;
            };
            if !write_px(slot, (dst_x + col) as usize, dy as usize, px) {
                return EFI_INVALID_PARAMETER;
            }
            col_i += 1;
        }
        row_i += 1;
    }
    EFI_SUCCESS
}

#[cfg(test)]
pub fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard() -> std::sync::MutexGuard<'static, ()> {
        test_lock()
    }

    struct Planes {
        a: Vec<u8>,
        b: Vec<u8>,
    }

    impl Planes {
        fn new() -> Self {
            Self {
                a: vec![0u8; 2 * 1024 * 1024],
                b: vec![0u8; 2 * 1024 * 1024],
            }
        }
        fn arm(&mut self) {
            set_test_planes(self.a.as_mut_ptr(), self.b.as_mut_ptr());
        }
    }

    impl Drop for Planes {
        fn drop(&mut self) {
            set_test_planes(core::ptr::null_mut(), core::ptr::null_mut());
        }
    }

    #[test]
    fn rows_split_across_the_two_frames() {
        let _g = guard();
        let mut p = Planes::new();
        p.arm();
        let r0 = row_bytes(0, 0).unwrap();
        let r511 = row_bytes(0, 511).unwrap();
        let r512 = row_bytes(0, 512).unwrap();
        let r767 = row_bytes(0, 767).unwrap();
        assert!(row_bytes(0, 768).is_none());
        unsafe {
            assert_eq!(r511, p.a.as_mut_ptr().add(511 * FB_ROW_BYTES));
            assert_eq!(r0, p.a.as_mut_ptr());
            assert_eq!(r512, p.b.as_mut_ptr());
            assert_eq!(r767, p.b.as_mut_ptr().add(255 * FB_ROW_BYTES));
        }
        assert_eq!(FB_BYTES, 512 * FB_ROW_BYTES + 256 * FB_ROW_BYTES);
        assert_eq!(FB_MAP_BYTES, 4 * 1024 * 1024);
    }

    #[test]
    fn blt_four_ops_cross_the_split_and_reject_overflow() {
        let _g = guard();
        let mut p = Planes::new();
        p.arm();
        let mut guest = vec![0u8; 4096];
        let base = guest.as_mut_ptr() as u64;
        let glen = guest.len();
        let gptr = guest.as_mut_ptr();
        guest[0] = 0x10;
        guest[1] = 0x20;
        guest[2] = 0x30;
        guest[3] = 0x40;
        let mut read = |addr: u64, buf: &mut [u8]| -> bool {
            let off = addr.wrapping_sub(base) as usize;
            if off + buf.len() > glen {
                return false;
            }
            unsafe { core::ptr::copy_nonoverlapping(gptr.add(off), buf.as_mut_ptr(), buf.len()) };
            true
        };
        let mut write = |addr: u64, buf: &[u8]| -> bool {
            let off = addr.wrapping_sub(base) as usize;
            if off + buf.len() > glen {
                return false;
            }
            unsafe { core::ptr::copy_nonoverlapping(buf.as_ptr(), gptr.add(off), buf.len()) };
            true
        };
        let st = gop_blt(
            0, 0, base, 0, 0, 0, 510, 4, 4, 0, &mut read, &mut write,
        );
        assert_eq!(st, EFI_SUCCESS);
        assert_eq!(read_px(0, 0, 510).unwrap(), [0x10, 0x20, 0x30, 0x40]);
        assert_eq!(read_px(0, 3, 513).unwrap(), [0x10, 0x20, 0x30, 0x40]);
        assert_eq!(read_px(0, 4, 510).unwrap(), [0, 0, 0, 0]);
        let bad = gop_blt(
            0, 0, base, 0, 0, 1022, 766, 4, 4, 0, &mut read, &mut write,
        );
        assert_eq!(bad, EFI_INVALID_PARAMETER);

        let st = gop_blt(
            0, 1, base + 16, 1, 511, 0, 0, 2, 2, 0, &mut read, &mut write,
        );
        assert_eq!(st, EFI_SUCCESS);
        assert_eq!(&guest[16..20], &[0x10, 0x20, 0x30, 0x40]);
        assert_eq!(&guest[16 + 8..20 + 8], &[0x10, 0x20, 0x30, 0x40]);

        guest[64] = 1;
        guest[65] = 2;
        guest[66] = 3;
        guest[67] = 4;
        let st = gop_blt(
            0, 2, base + 64, 0, 0, 100, 512, 1, 1, 0, &mut read, &mut write,
        );
        assert_eq!(st, EFI_SUCCESS);
        assert_eq!(read_px(0, 100, 512).unwrap(), [1, 2, 3, 4]);

        let st = gop_blt(0, 3, 0, 0, 510, 8, 512, 4, 3, 0, &mut read, &mut write);
        assert_eq!(st, EFI_SUCCESS);
        assert_eq!(read_px(0, 8, 512).unwrap(), [0x10, 0x20, 0x30, 0x40]);
        assert_eq!(read_px(0, 11, 514).unwrap(), [0x10, 0x20, 0x30, 0x40]);
        assert_eq!(read_px(0, 12, 514).unwrap(), [0, 0, 0, 0]);

        clear_fb(0);
        assert_eq!(read_px(0, 0, 510).unwrap(), [0, 0, 0, 0]);
        assert_eq!(read_px(0, 100, 512).unwrap(), [0, 0, 0, 0]);
    }
}
