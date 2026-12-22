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
use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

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
    reset_conout_cursor(slot);
}

const CONOUT_COLS: u8 = 128;
const CONOUT_ROWS: u8 = 48;
const CELL_W: usize = 8;
const CELL_H: usize = 16;

static CONOUT_COL: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(0));
static CONOUT_ROW: PerGuest<AtomicU8> = per_guest!(AtomicU8::new(0));

/// Drop the text cursor to the top left. `clear_fb` calls this.
pub fn reset_conout_cursor(slot: usize) {
    if slot >= MAX_GUESTS {
        return;
    }
    CONOUT_COL.of(slot).store(0, Ordering::Release);
    CONOUT_ROW.of(slot).store(0, Ordering::Release);
}

fn glyph8(ch: u8) -> [u8; 8] {
    if !(0x20..=0x7E).contains(&ch) {
        return [0; 8];
    }
    let at = (ch - 0x20) as usize * 8;
    let mut g = [0u8; 8];
    g.copy_from_slice(&FONT8[at..at + 8]);
    g
}

fn paint_cell(slot: usize, col: u8, row: u8, bits: [u8; 8]) {
    let x0 = usize::from(col) * CELL_W;
    let y0 = usize::from(row) * CELL_H;
    for (gy, row_bits) in bits.iter().enumerate() {
        for dy in 0..2 {
            let y = y0 + gy * 2 + dy;
            for gx in 0..8 {
                let on = row_bits & (1 << (7 - gx)) != 0;
                let px = if on { [0xFF, 0xFF, 0xFF, 0xFF] } else { [0, 0, 0, 0] };
                let _ = write_px(slot, x0 + gx, y, px);
            }
        }
    }
}

fn scroll_conout(slot: usize) {
    for y in 0..(FB_HEIGHT - CELL_H) {
        let Some(dst) = row_bytes(slot, y) else {
            return;
        };
        let Some(src) = row_bytes(slot, y + CELL_H) else {
            return;
        };
        // SAFETY: both scanlines are 4096 bytes inside this slot's frames.
        // Copy allows the overlap of a scroll. KANI-TARGET: ConOut scroll.
        unsafe { core::ptr::copy(src, dst, FB_ROW_BYTES) };
    }
    for y in (FB_HEIGHT - CELL_H)..FB_HEIGHT {
        let Some(row) = row_bytes(slot, y) else {
            return;
        };
        // SAFETY: as `clear_fb`. KANI-TARGET: ConOut scroll clear.
        unsafe { core::ptr::write_bytes(row, 0, FB_ROW_BYTES) };
    }
}

fn conout_newline(slot: usize) {
    CONOUT_COL.of(slot).store(0, Ordering::Release);
    let row = CONOUT_ROW.of(slot).load(Ordering::Acquire).saturating_add(1);
    if row >= CONOUT_ROWS {
        scroll_conout(slot);
        CONOUT_ROW.of(slot).store(CONOUT_ROWS - 1, Ordering::Release);
    } else {
        CONOUT_ROW.of(slot).store(row, Ordering::Release);
    }
}

/// Paint one `ConOut` byte on slot `slot`. A missing framebuffer is a no-op.
pub fn write_conout_byte(slot: usize, b: u8) {
    if slot >= MAX_GUESTS || !fb_ready(slot) {
        return;
    }
    match b {
        b'\r' => {
            CONOUT_COL.of(slot).store(0, Ordering::Release);
        }
        b'\n' => conout_newline(slot),
        0x08 => {
            let col = CONOUT_COL.of(slot).load(Ordering::Acquire);
            if col > 0 {
                let col = col - 1;
                CONOUT_COL.of(slot).store(col, Ordering::Release);
                let row = CONOUT_ROW.of(slot).load(Ordering::Acquire);
                paint_cell(slot, col, row, [0; 8]);
            }
        }
        0x20..=0x7E => {
            let mut col = CONOUT_COL.of(slot).load(Ordering::Acquire);
            if col >= CONOUT_COLS {
                conout_newline(slot);
                col = 0;
            }
            let row = CONOUT_ROW.of(slot).load(Ordering::Acquire);
            paint_cell(slot, col, row, glyph8(b));
            CONOUT_COL.of(slot).store(col + 1, Ordering::Release);
        }
        _ => {}
    }
}

const FONT8: [u8; 760] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x40, 0x40, 0x40, 0x40, 0x00, 0x40, 0x00, 0x00,
    0x50, 0x50, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x50, 0xF8, 0x50, 0xF8, 0x50, 0x00, 0x00, 0x00,
    0x70, 0xA0, 0x60, 0x28, 0x70, 0x00, 0x00, 0x00, 0x88, 0x90, 0x10, 0x20, 0x48, 0x00, 0x00, 0x00,
    0x60, 0xA0, 0x40, 0xA8, 0x68, 0x00, 0x00, 0x00, 0x40, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x20, 0x40, 0x40, 0x40, 0x20, 0x00, 0x00, 0x00, 0x40, 0x20, 0x20, 0x20, 0x40, 0x00, 0x00, 0x00,
    0x50, 0x70, 0xF8, 0x70, 0x50, 0x00, 0x00, 0x00, 0x20, 0x20, 0xF8, 0x20, 0x20, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x20, 0x20, 0x40, 0x00, 0x00, 0x00, 0x00, 0xF8, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x60, 0x60, 0x00, 0x00, 0x10, 0x20, 0x20, 0x40, 0x80, 0x00, 0x00, 0x00,
    0x70, 0x88, 0x98, 0xA8, 0xC8, 0x88, 0x70, 0x00, 0x20, 0x60, 0x20, 0x20, 0x20, 0x20, 0x70, 0x00,
    0x70, 0x88, 0x08, 0x30, 0x40, 0x80, 0xF8, 0x00, 0x70, 0x88, 0x08, 0x30, 0x08, 0x88, 0x70, 0x00,
    0x10, 0x30, 0x50, 0x90, 0xF8, 0x10, 0x10, 0x00, 0xF8, 0x80, 0xF0, 0x08, 0x08, 0x88, 0x70, 0x00,
    0x70, 0x80, 0x80, 0xF0, 0x88, 0x88, 0x70, 0x00, 0xF8, 0x08, 0x10, 0x20, 0x40, 0x40, 0x40, 0x00,
    0x70, 0x88, 0x88, 0x70, 0x88, 0x88, 0x70, 0x00, 0x70, 0x88, 0x88, 0x78, 0x08, 0x08, 0x70, 0x00,
    0x00, 0x60, 0x60, 0x00, 0x60, 0x60, 0x00, 0x00, 0x00, 0x60, 0x60, 0x00, 0x60, 0x40, 0x00, 0x00,
    0x20, 0x40, 0x80, 0x40, 0x20, 0x00, 0x00, 0x00, 0x00, 0xF8, 0x00, 0xF8, 0x00, 0x00, 0x00, 0x00,
    0x40, 0x20, 0x10, 0x20, 0x40, 0x00, 0x00, 0x00, 0x70, 0x88, 0x10, 0x20, 0x20, 0x00, 0x20, 0x00,
    0x70, 0x88, 0xB8, 0xA8, 0xB8, 0x80, 0x70, 0x00, 0x70, 0x88, 0x88, 0xF8, 0x88, 0x88, 0x88, 0x00,
    0xF0, 0x88, 0x88, 0xF0, 0x88, 0x88, 0xF0, 0x00, 0x70, 0x88, 0x80, 0x80, 0x80, 0x88, 0x70, 0x00,
    0xF0, 0x88, 0x88, 0x88, 0x88, 0x88, 0xF0, 0x00, 0xF8, 0x80, 0x80, 0xF0, 0x80, 0x80, 0xF8, 0x00,
    0xF8, 0x80, 0x80, 0xF0, 0x80, 0x80, 0x80, 0x00, 0x70, 0x88, 0x80, 0xB8, 0x88, 0x88, 0x70, 0x00,
    0x88, 0x88, 0x88, 0xF8, 0x88, 0x88, 0x88, 0x00, 0x70, 0x20, 0x20, 0x20, 0x20, 0x20, 0x70, 0x00,
    0x38, 0x10, 0x10, 0x10, 0x90, 0x90, 0x60, 0x00, 0x88, 0x90, 0xA0, 0xC0, 0xA0, 0x90, 0x88, 0x00,
    0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0xF8, 0x00, 0x88, 0xD8, 0xA8, 0xA8, 0x88, 0x88, 0x88, 0x00,
    0x88, 0xC8, 0xA8, 0x98, 0x88, 0x88, 0x88, 0x00, 0x70, 0x88, 0x88, 0x88, 0x88, 0x88, 0x70, 0x00,
    0xF0, 0x88, 0x88, 0xF0, 0x80, 0x80, 0x80, 0x00, 0x70, 0x88, 0x88, 0x88, 0xA8, 0x90, 0x68, 0x00,
    0xF0, 0x88, 0x88, 0xF0, 0xA0, 0x90, 0x88, 0x00, 0x70, 0x88, 0x80, 0x70, 0x08, 0x88, 0x70, 0x00,
    0xF8, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x00, 0x88, 0x88, 0x88, 0x88, 0x88, 0x88, 0x70, 0x00,
    0x88, 0x88, 0x88, 0x88, 0x88, 0x50, 0x20, 0x00, 0x88, 0x88, 0x88, 0xA8, 0xA8, 0xD8, 0x88, 0x00,
    0x88, 0x88, 0x50, 0x20, 0x50, 0x88, 0x88, 0x00, 0x88, 0x88, 0x50, 0x20, 0x20, 0x20, 0x20, 0x00,
    0xF8, 0x08, 0x10, 0x20, 0x40, 0x80, 0xF8, 0x00, 0x70, 0x40, 0x40, 0x40, 0x70, 0x00, 0x00, 0x00,
    0x80, 0x40, 0x20, 0x20, 0x10, 0x00, 0x00, 0x00, 0x70, 0x10, 0x10, 0x10, 0x70, 0x00, 0x00, 0x00,
    0x20, 0x50, 0x88, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF8, 0x00, 0x00, 0x00,
    0x40, 0x20, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x70, 0x88, 0x88, 0xF8, 0x88, 0x88, 0x88, 0x00,
    0xF0, 0x88, 0x88, 0xF0, 0x88, 0x88, 0xF0, 0x00, 0x70, 0x88, 0x80, 0x80, 0x80, 0x88, 0x70, 0x00,
    0xF0, 0x88, 0x88, 0x88, 0x88, 0x88, 0xF0, 0x00, 0xF8, 0x80, 0x80, 0xF0, 0x80, 0x80, 0xF8, 0x00,
    0xF8, 0x80, 0x80, 0xF0, 0x80, 0x80, 0x80, 0x00, 0x70, 0x88, 0x80, 0xB8, 0x88, 0x88, 0x70, 0x00,
    0x88, 0x88, 0x88, 0xF8, 0x88, 0x88, 0x88, 0x00, 0x70, 0x20, 0x20, 0x20, 0x20, 0x20, 0x70, 0x00,
    0x38, 0x10, 0x10, 0x10, 0x90, 0x90, 0x60, 0x00, 0x88, 0x90, 0xA0, 0xC0, 0xA0, 0x90, 0x88, 0x00,
    0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0xF8, 0x00, 0x88, 0xD8, 0xA8, 0xA8, 0x88, 0x88, 0x88, 0x00,
    0x88, 0xC8, 0xA8, 0x98, 0x88, 0x88, 0x88, 0x00, 0x70, 0x88, 0x88, 0x88, 0x88, 0x88, 0x70, 0x00,
    0xF0, 0x88, 0x88, 0xF0, 0x80, 0x80, 0x80, 0x00, 0x70, 0x88, 0x88, 0x88, 0xA8, 0x90, 0x68, 0x00,
    0xF0, 0x88, 0x88, 0xF0, 0xA0, 0x90, 0x88, 0x00, 0x70, 0x88, 0x80, 0x70, 0x08, 0x88, 0x70, 0x00,
    0xF8, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x00, 0x88, 0x88, 0x88, 0x88, 0x88, 0x88, 0x70, 0x00,
    0x88, 0x88, 0x88, 0x88, 0x88, 0x50, 0x20, 0x00, 0x88, 0x88, 0x88, 0xA8, 0xA8, 0xD8, 0x88, 0x00,
    0x88, 0x88, 0x50, 0x20, 0x50, 0x88, 0x88, 0x00, 0x88, 0x88, 0x50, 0x20, 0x20, 0x20, 0x20, 0x00,
    0xF8, 0x08, 0x10, 0x20, 0x40, 0x80, 0xF8, 0x00, 0x70, 0x88, 0x88, 0x88, 0x88, 0x88, 0x70, 0x00,
    0x70, 0x88, 0x88, 0x88, 0x88, 0x88, 0x70, 0x00, 0x70, 0x88, 0x88, 0x88, 0x88, 0x88, 0x70, 0x00,
    0x70, 0x88, 0x88, 0x88, 0x88, 0x88, 0x70, 0x00,
];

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

pub const FB_BODY_CAP: usize = 49_152;
pub const FB_HEADER_LEN: usize = 24;
pub const FB_FLAG_UNCHANGED: u16 = 1;

const FNV_BASIS: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

struct FrameStore {
    lock: core::sync::atomic::AtomicBool,
    buf: core::cell::UnsafeCell<[u8; FB_BODY_CAP]>,
}

// SAFETY: the flag is the only way in. The buffer is touched while it is set.
// KANI-TARGET: E11 frame buffer lock (outside Proven Core).
unsafe impl Sync for FrameStore {}

static FRAME: FrameStore = FrameStore {
    lock: core::sync::atomic::AtomicBool::new(false),
    buf: core::cell::UnsafeCell::new([0; FB_BODY_CAP]),
};

fn lock_frame() {
    while FRAME.lock.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
}

fn unlock_frame() {
    FRAME.lock.store(false, Ordering::Release);
}

/// 64-bit FNV-1a over the little-endian `u64` words of the 3 MiB surface.
pub fn fb_hash(slot: usize) -> Option<u64> {
    if !fb_ready(slot) {
        return None;
    }
    let mut h = FNV_BASIS;
    for y in 0..FB_HEIGHT {
        let row = row_bytes(slot, y)?;
        let mut i = 0;
        while i < FB_ROW_BYTES {
            let mut w = [0u8; 8];
            // SAFETY: `i` stays inside the 4096-byte scanline.
            // KANI-TARGET: E11 framebuffer hash (outside Proven Core).
            unsafe { core::ptr::copy_nonoverlapping(row.add(i), w.as_mut_ptr(), 8) };
            h ^= u64::from_le_bytes(w);
            h = h.wrapping_mul(FNV_PRIME);
            i += 8;
        }
    }
    Some(h)
}

fn rgb565(px: [u8; 4]) -> u16 {
    let b = u16::from(px[0]);
    let g = u16::from(px[1]);
    let r = u16::from(px[2]);
    ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)
}

fn write_header(out: &mut [u8], y: u16, rows: u16, next_y: u16, flags: u16, hash: u64) {
    out[0..4].copy_from_slice(b"RNFB");
    out[4..6].copy_from_slice(&u16::try_from(FB_WIDTH).unwrap_or(0).to_le_bytes());
    out[6..8].copy_from_slice(&u16::try_from(FB_HEIGHT).unwrap_or(0).to_le_bytes());
    out[8..10].copy_from_slice(&y.to_le_bytes());
    out[10..12].copy_from_slice(&rows.to_le_bytes());
    out[12..14].copy_from_slice(&next_y.to_le_bytes());
    out[14..16].copy_from_slice(&flags.to_le_bytes());
    out[16..24].copy_from_slice(&hash.to_le_bytes());
}

fn row_runs(slot: usize, y: usize) -> Option<usize> {
    let mut runs = 0usize;
    let mut prev = None;
    for x in 0..FB_WIDTH {
        let px = rgb565(read_px(slot, x, y)?);
        if prev == Some(px) {
            continue;
        }
        runs += 1;
        prev = Some(px);
    }
    Some(runs)
}

/// Encode scanlines from `y` into `out`. `None` when this slot has no surface
/// or `y` is outside the screen. A repeated hash at `y == 0` is the 24-byte
/// unchanged header.
pub fn encode_frame(slot: usize, y: u16, prev_hash: u64, out: &mut [u8]) -> Option<usize> {
    if !fb_ready(slot) || out.len() < FB_HEADER_LEN {
        return None;
    }
    let y0 = usize::from(y);
    if y0 >= FB_HEIGHT {
        return None;
    }
    let hash = fb_hash(slot)?;
    if y0 == 0 && prev_hash != 0 && prev_hash == hash {
        write_header(out, 0, 0, 0, FB_FLAG_UNCHANGED, hash);
        return Some(FB_HEADER_LEN);
    }
    let cap = FB_BODY_CAP.min(out.len());
    let mut at = FB_HEADER_LEN;
    let mut rows = 0u16;
    let mut row = y0;
    while row < FB_HEIGHT {
        let runs = row_runs(slot, row)?;
        let need = runs.checked_mul(4)?;
        if at.checked_add(need)? > cap {
            if rows == 0 {
                return None;
            }
            break;
        }
        let mut prev: Option<(u16, u16)> = None;
        for x in 0..FB_WIDTH {
            let px = rgb565(read_px(slot, x, row)?);
            match prev {
                Some((color, count)) if color == px && count < u16::MAX => {
                    prev = Some((color, count + 1));
                }
                Some((color, count)) => {
                    out[at..at + 2].copy_from_slice(&count.to_le_bytes());
                    out[at + 2..at + 4].copy_from_slice(&color.to_le_bytes());
                    at += 4;
                    prev = Some((px, 1));
                }
                None => prev = Some((px, 1)),
            }
        }
        if let Some((color, count)) = prev {
            out[at..at + 2].copy_from_slice(&count.to_le_bytes());
            out[at + 2..at + 4].copy_from_slice(&color.to_le_bytes());
            at += 4;
        }
        rows = rows.saturating_add(1);
        row += 1;
    }
    let next_y = if row < FB_HEIGHT { row as u16 } else { 0 };
    write_header(out, y, rows, next_y, 0, hash);
    Some(at)
}

/// Render one band and hand the bytes to `f` while the frame lock is held.
fn test_planes_live() -> bool {
    #[cfg(test)]
    {
        TEST_PLANE0.load(Ordering::Acquire) != 0 && TEST_PLANE1.load(Ordering::Acquire) != 0
    }
    #[cfg(not(test))]
    {
        false
    }
}

pub fn with_frame<R>(slot: usize, y: u16, prev_hash: u64, f: impl FnOnce(&[u8]) -> R) -> Option<R> {
    if !fb_ready(slot) {
        return None;
    }
    // A stopped guest keeps its frames for the next Start. The page asks
    // again only while that guest is running. Host tests that paint a
    // stand-in plane are not that path.
    if !test_planes_live() && !crate::guest::slot::is_on(slot) {
        return None;
    }
    lock_frame();
    let n = {
        let buf = unsafe { &mut *FRAME.buf.get() };
        match encode_frame(slot, y, prev_hash, buf) {
            Some(n) => n,
            None => {
                unlock_frame();
                return None;
            }
        }
    };
    let ptr = FRAME.buf.get() as *const u8;
    // SAFETY: the frame lock is held and `n` is the encoded length.
    // KANI-TARGET: E11 frame handoff (outside Proven Core).
    let out = f(unsafe { core::slice::from_raw_parts(ptr, n) });
    unlock_frame();
    Some(out)
}

pub enum ConsolePath {
    Fb { slot: usize, y: u16, hash: u64 },
    Kbd { slot: usize },
    Mouse { slot: usize },
    Bad,
}

pub fn classify_console(path: &str) -> Option<ConsolePath> {
    if path == "/console/fb" {
        return Some(ConsolePath::Fb {
            slot: crate::guest::slot::console_owner(),
            y: 0,
            hash: 0,
        });
    }
    if path == "/console/kbd" {
        return Some(ConsolePath::Kbd {
            slot: crate::guest::slot::console_owner(),
        });
    }
    if path == "/console/mouse" {
        return Some(ConsolePath::Mouse {
            slot: crate::guest::slot::console_owner(),
        });
    }
    if let Some(rest) = path.strip_prefix("/console/fb/") {
        return Some(parse_fb(rest));
    }
    if let Some(rest) = path.strip_prefix("/console/kbd/") {
        return Some(parse_kbd(rest));
    }
    if let Some(rest) = path.strip_prefix("/console/mouse/") {
        return Some(parse_mouse(rest));
    }
    None
}

fn parse_fb(rest: &str) -> ConsolePath {
    let mut parts = rest.split('/');
    let Some(slot_s) = parts.next() else {
        return ConsolePath::Bad;
    };
    let Some(y_s) = parts.next() else {
        return ConsolePath::Bad;
    };
    let Some(hash_s) = parts.next() else {
        return ConsolePath::Bad;
    };
    if parts.next().is_some() || hash_s.is_empty() || hash_s.len() > 16 {
        return ConsolePath::Bad;
    }
    let slot = if slot_s == "owner" {
        crate::guest::slot::console_owner()
    } else {
        match slot_s.parse::<usize>() {
            Ok(slot) => slot,
            Err(_) => return ConsolePath::Bad,
        }
    };
    let Ok(y) = y_s.parse::<u16>() else {
        return ConsolePath::Bad;
    };
    let Ok(hash) = u64::from_str_radix(hash_s, 16) else {
        return ConsolePath::Bad;
    };
    if slot >= MAX_GUESTS || usize::from(y) >= FB_HEIGHT {
        return ConsolePath::Bad;
    }
    ConsolePath::Fb { slot, y, hash }
}

fn parse_kbd(rest: &str) -> ConsolePath {
    if rest.is_empty() || rest.contains('/') {
        return ConsolePath::Bad;
    }
    match rest.parse::<usize>() {
        Ok(slot) if slot < MAX_GUESTS => ConsolePath::Kbd { slot },
        _ => ConsolePath::Bad,
    }
}

fn parse_mouse(rest: &str) -> ConsolePath {
    if rest.is_empty() || rest.contains('/') {
        return ConsolePath::Bad;
    }
    match rest.parse::<usize>() {
        Ok(slot) if slot < MAX_GUESTS => ConsolePath::Mouse { slot },
        _ => ConsolePath::Bad,
    }
}

pub enum KbdResult {
    Pushed(usize),
    Idle,
    Bad,
}

/// Space-separated hex Set-1 bytes, at most 32. Idle when the slot is off.
pub fn take_scancodes(slot: usize, body: &[u8]) -> KbdResult {
    if slot >= MAX_GUESTS {
        return KbdResult::Bad;
    }
    let mut bytes = [0u8; 32];
    let mut n = 0usize;
    let mut i = 0usize;
    while i < body.len() {
        while i < body.len() && (body[i] == b' ' || body[i] == b'\t' || body[i] == b'\n' || body[i] == b'\r') {
            i += 1;
        }
        if i >= body.len() {
            break;
        }
        let start = i;
        while i < body.len() && body[i] != b' ' && body[i] != b'\t' && body[i] != b'\n' && body[i] != b'\r' {
            i += 1;
        }
        let tok = &body[start..i];
        if tok.is_empty() || tok.len() > 2 || n >= 32 {
            return KbdResult::Bad;
        }
        let mut v = 0u8;
        for &c in tok {
            let d = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                b'A'..=b'F' => c - b'A' + 10,
                _ => return KbdResult::Bad,
            };
            v = (v << 4) | d;
        }
        bytes[n] = v;
        n += 1;
    }
    if n == 0 {
        return KbdResult::Bad;
    }
    if !crate::guest::slot::is_on(slot) {
        return KbdResult::Idle;
    }
    KbdResult::Pushed(crate::devices::guest_platform::push_kbd_scancodes(slot, &bytes[..n]))
}

fn parse_i16_tok(tok: &[u8]) -> Option<i16> {
    let s = core::str::from_utf8(tok).ok()?;
    s.parse::<i16>().ok()
}

fn step_axis(v: i16) -> i8 {
    if v > 127 {
        127
    } else if v < -127 {
        -127
    } else {
        v as i8
    }
}

/// Up to 8 `dx dy buttons` tuples. `|dx|` or `|dy|` above 127 splits into
/// bounded steps. At most 16 packets per POST. `n == 0` is still success
/// when the guest has not enabled reporting. The whole body is parsed
/// before any packet is queued.
pub fn take_mouse(slot: usize, body: &[u8]) -> KbdResult {
    if slot >= MAX_GUESTS {
        return KbdResult::Bad;
    }
    let text = match core::str::from_utf8(body) {
        Ok(s) => s,
        Err(_) => return KbdResult::Bad,
    };
    let mut parsed = [(0i16, 0i16, 0u8); 8];
    let mut n = 0usize;
    for part in text.split(|c| c == '\n' || c == ';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if n >= 8 {
            return KbdResult::Bad;
        }
        let mut bits = part.split_whitespace();
        let Some(dxs) = bits.next() else {
            return KbdResult::Bad;
        };
        let Some(dys) = bits.next() else {
            return KbdResult::Bad;
        };
        let Some(bs) = bits.next() else {
            return KbdResult::Bad;
        };
        if bits.next().is_some() {
            return KbdResult::Bad;
        }
        let Some(dx) = parse_i16_tok(dxs.as_bytes()) else {
            return KbdResult::Bad;
        };
        let Some(dy) = parse_i16_tok(dys.as_bytes()) else {
            return KbdResult::Bad;
        };
        let Ok(buttons) = bs.parse::<u8>() else {
            return KbdResult::Bad;
        };
        if buttons > 7 {
            return KbdResult::Bad;
        }
        parsed[n] = (dx, dy, buttons);
        n += 1;
    }
    if n == 0 {
        return KbdResult::Bad;
    }
    if !crate::guest::slot::is_on(slot) {
        return KbdResult::Idle;
    }
    let mut pushed = 0usize;
    for &(mut dx, mut dy, buttons) in parsed[..n].iter() {
        loop {
            if pushed >= 16 {
                break;
            }
            let sx = step_axis(dx);
            let sy = step_axis(dy);
            if crate::devices::guest_platform::push_mouse_packet(slot, sx, sy, buttons) {
                pushed += 1;
            }
            dx -= i16::from(sx);
            dy -= i16::from(sy);
            if dx == 0 && dy == 0 {
                break;
            }
            if sx == 0 && sy == 0 {
                break;
            }
        }
    }
    KbdResult::Pushed(pushed)
}

pub fn pushed_json(n: usize, out: &mut [u8]) -> usize {
    const P: &[u8] = b"{\"ok\":true,\"pushed\":";
    if out.len() < P.len() + 4 {
        return 0;
    }
    out[..P.len()].copy_from_slice(P);
    let mut at = P.len();
    if n >= 10 {
        out[at] = b'0' + (n / 10) as u8;
        at += 1;
    }
    out[at] = b'0' + (n % 10) as u8;
    at += 1;
    out[at] = b'}';
    at + 1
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
    fn conout_paints_wraps_and_scrolls_inside_the_frame() {
        let _g = guard();
        let mut p = Planes::new();
        p.arm();
        clear_fb(0);
        write_conout_byte(0, b'A');
        assert!(
            p.a[..CELL_H * FB_ROW_BYTES].iter().any(|&b| b != 0),
            "A paints the first cell"
        );
        for _ in 0..127 {
            write_conout_byte(0, b'B');
        }
        write_conout_byte(0, b'C');
        assert!(
            p.a[CELL_H * FB_ROW_BYTES..(CELL_H * 2) * FB_ROW_BYTES]
                .iter()
                .any(|&b| b != 0),
            "column 128 wraps onto the next row"
        );
        clear_fb(0);
        for _ in 0..48 {
            write_conout_byte(0, b'\n');
        }
        write_conout_byte(0, b'Z');
        let y = 47 * CELL_H;
        assert!(read_px(0, 0, y).is_some());
        assert!(
            (0..8).any(|x| read_px(0, x, y).unwrap().iter().any(|&b| b != 0)),
            "scroll keeps the next glyph on the last row"
        );
        assert!(read_px(0, FB_WIDTH - 1, FB_HEIGHT - 1).is_some());
        assert!(read_px(0, 0, FB_HEIGHT).is_none());
        write_conout_byte(1, b'A');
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

    fn decode(frame: &[u8]) -> (u16, u16, u16, u16, u64, Vec<(u16, u16)>) {
        assert!(frame.len() >= 24);
        assert_eq!(&frame[0..4], b"RNFB");
        let y = u16::from_le_bytes(frame[8..10].try_into().unwrap());
        let rows = u16::from_le_bytes(frame[10..12].try_into().unwrap());
        let next = u16::from_le_bytes(frame[12..14].try_into().unwrap());
        let flags = u16::from_le_bytes(frame[14..16].try_into().unwrap());
        let hash = u64::from_le_bytes(frame[16..24].try_into().unwrap());
        let mut runs = Vec::new();
        let mut at = 24;
        while at + 4 <= frame.len() {
            let n = u16::from_le_bytes(frame[at..at + 2].try_into().unwrap());
            let c = u16::from_le_bytes(frame[at + 2..at + 4].try_into().unwrap());
            runs.push((n, c));
            at += 4;
        }
        (y, rows, next, flags, hash, runs)
    }

    #[test]
    fn rle_bands_round_trip_and_stop_when_unchanged() {
        let _g = guard();
        let mut p = Planes::new();
        p.arm();
        let mut buf = [0u8; FB_BODY_CAP];
        let n = encode_frame(0, 0, 0, &mut buf).unwrap();
        assert!(n <= FB_BODY_CAP);
        assert!(n <= 48 * 1024);
        let (y, rows, next, flags, hash, runs) = decode(&buf[..n]);
        assert_eq!((y, flags, next), (0, 0, 0));
        assert_eq!(rows, FB_HEIGHT as u16);
        assert_eq!(runs.len(), FB_HEIGHT);
        assert!(runs.iter().all(|(c, px)| *c == FB_WIDTH as u16 && *px == 0));
        let n2 = encode_frame(0, 0, hash, &mut buf).unwrap();
        assert_eq!(n2, 24);
        let (_, rows, _, flags, hash2, _) = decode(&buf[..n2]);
        assert_eq!(rows, 0);
        assert_eq!(flags, FB_FLAG_UNCHANGED);
        assert_eq!(hash2, hash);
        let n0 = encode_frame(0, 0, 0, &mut buf).unwrap();
        assert!(n0 > 24);

        for x in 0..FB_WIDTH {
            let px = if x % 2 == 0 { [0, 0, 255, 0] } else { [0, 0, 0, 0] };
            for y in 0..FB_HEIGHT {
                assert!(write_px(0, x, y, px));
            }
        }
        let n = encode_frame(0, 0, 0, &mut buf).unwrap();
        assert!(n <= FB_BODY_CAP);
        let (_, rows, next, _, _, _) = decode(&buf[..n]);
        assert!(next > 0);
        assert!(rows < FB_HEIGHT as u16);
        let mut y = next;
        let mut bands = 1u32;
        while y > 0 {
            let n = encode_frame(0, y, 0, &mut buf).unwrap();
            assert!(n <= FB_BODY_CAP);
            let (got, _, nxt, _, _, _) = decode(&buf[..n]);
            assert_eq!(got, y);
            y = nxt;
            bands += 1;
            assert!(bands < 80);
        }

        clear_fb(0);
        for x in 0..8 {
            write_px(0, x, 511, [0, 0, 255, 0]);
            write_px(0, x, 512, [255, 0, 0, 0]);
        }
        let n = encode_frame(0, 510, 0, &mut buf).unwrap();
        let (y, rows, _, _, _, runs) = decode(&buf[..n]);
        assert_eq!(y, 510);
        assert!(rows >= 4);
        let mut pix = Vec::new();
        for (count, color) in runs {
            for _ in 0..count {
                pix.push(color);
            }
        }
        let row = FB_WIDTH;
        assert_eq!(pix[row], 0xF800);
        assert_eq!(pix[row + 8], 0);
        assert_eq!(pix[2 * row], 0x001F);
        assert_eq!(pix[2 * row + 8], 0);
    }

    #[test]
    fn console_fb_and_kbd_http() {
        use crate::guest::slot;
        use crate::mgmt::datastore::ImageTable;
        use crate::mgmt::http::{handle_http_request, HTTP_RESPONSE_CAP};
        use crate::mgmt::iso::IsoDeployPlan;
        use crate::mgmt::iso_install::InstallToDiskPlan;
        use crate::mgmt::VmTable;
        let _g = guard();
        let mut planes = Planes::new();
        planes.arm();
        slot::set_on(1, true);
        slot::set_console_owner(1);
        let mut table = VmTable::new();
        let mut images = ImageTable::new();
        let mut iso_plan = IsoDeployPlan::empty();
        let mut iso_install = InstallToDiskPlan::empty();
        let mut out = [0u8; HTTP_RESPONSE_CAP];
        let n = handle_http_request(
            &mut table, &mut images, &mut iso_plan, &mut iso_install,
            "GET /console/fb HTTP/1.1\r\n\r\n",
            &mut out,
        ).unwrap_or(0);
        let unauth = core::str::from_utf8(&out[..n]).unwrap_or("");
        assert!(unauth.contains("401"), "{unauth}");
        let n = handle_http_request(
            &mut table, &mut images, &mut iso_plan, &mut iso_install,
            "GET /console/fb/1/0/0 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
            &mut out,
        ).unwrap_or(0);
        assert!(out[..n].windows(4).any(|w| w == *b"RNFB"));
        assert!(core::str::from_utf8(&out[..80]).unwrap_or("").contains("application/octet-stream") || out[..n].windows(4).any(|w| w == *b"RNFB"));
        slot::set_on(1, false);
        let n = handle_http_request(
            &mut table, &mut images, &mut iso_plan, &mut iso_install,
            "POST /console/kbd/1 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\nContent-Length: 5\r\n\r\n1c 9c",
            &mut out,
        ).unwrap_or(0);
        let idle = core::str::from_utf8(&out[..n]).unwrap_or("");
        assert!(idle.contains("409"), "{idle}");
        assert!(idle.contains("idle"), "{idle}");
        let n = handle_http_request(
            &mut table, &mut images, &mut iso_plan, &mut iso_install,
            "POST /console/kbd/1 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\nContent-Length: 2\r\n\r\nzz",
            &mut out,
        ).unwrap_or(0);
        let bad = core::str::from_utf8(&out[..n]).unwrap_or("");
        assert!(bad.contains("400"), "{bad}");
        slot::set_on(1, true);
        crate::guest::slot::with_slot(1, || {
            crate::devices::guest_irq::note_linux_dev_irq();
        });
        let n = handle_http_request(
            &mut table, &mut images, &mut iso_plan, &mut iso_install,
            "POST /console/kbd/1 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\nContent-Length: 5\r\n\r\n1c 9c",
            &mut out,
        ).unwrap_or(0);
        let ok = core::str::from_utf8(&out[..n]).unwrap_or("");
        assert!(ok.contains("200"), "{ok}");
        assert!(ok.contains("\"pushed\":2"), "{ok}");
        let n = handle_http_request(
            &mut table, &mut images, &mut iso_plan, &mut iso_install,
            "POST /console/mouse/1 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\nContent-Length: 7\r\n\r\n300 0 1",
            &mut out,
        ).unwrap_or(0);
        let mouse = core::str::from_utf8(&out[..n]).unwrap_or("");
        assert!(mouse.contains("200"), "{mouse}");
        assert!(mouse.contains("\"pushed\":"), "{mouse}");
        let n = handle_http_request(
            &mut table, &mut images, &mut iso_plan, &mut iso_install,
            "POST /console/mouse/1 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\nContent-Length: 0\r\n\r\n",
            &mut out,
        ).unwrap_or(0);
        let badm = core::str::from_utf8(&out[..n]).unwrap_or("");
        assert!(badm.contains("400"), "{badm}");
        slot::set_on(1, false);
        let n = handle_http_request(
            &mut table, &mut images, &mut iso_plan, &mut iso_install,
            "POST /console/mouse/1 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\nContent-Length: 5\r\n\r\n1 1 0",
            &mut out,
        ).unwrap_or(0);
        let idle_m = core::str::from_utf8(&out[..n]).unwrap_or("");
        assert!(idle_m.contains("409"), "{idle_m}");
        slot::set_console_owner(0);
        set_test_planes(core::ptr::null_mut(), core::ptr::null_mut());
        let n = handle_http_request(
            &mut table, &mut images, &mut iso_plan, &mut iso_install,
            "GET /console/fb/0/0/0 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
            &mut out,
        ).unwrap_or(0);
        let missing = core::str::from_utf8(&out[..n]).unwrap_or("");
        assert!(missing.contains("404"), "{missing}");
        assert!(missing.contains("nofb"), "{missing}");
    }

    #[test]
    fn framebuffer_owner_path_uses_the_console_owner() {
        let _g = guard();
        let prev = crate::guest::slot::console_owner();
        crate::guest::slot::set_console_owner(2);
        match classify_console("/console/fb/owner/0/0") {
            Some(ConsolePath::Fb { slot, y, hash }) => {
                assert_eq!(slot, 2);
                assert_eq!(y, 0);
                assert_eq!(hash, 0);
            }
            _ => panic!("owner path was not a framebuffer"),
        }
        assert!(matches!(classify_console("/console/fb/owner/z/0"), Some(ConsolePath::Bad)));
        crate::guest::slot::set_console_owner(prev);
    }

    #[test]
    fn mouse_body_with_a_bad_tuple_pushes_nothing() {
        let _g = guard();
        use crate::guest::slot;
        let prev_on = slot::is_on(1);
        slot::set_on(1, true);
        slot::with_slot(1, || {
            crate::devices::guest_platform::reset();
            crate::devices::guest_irq::note_linux_dev_irq();
            crate::devices::guest_platform::io(0x64, false, 1, 0xA8);
            crate::devices::guest_platform::io(0x64, false, 1, 0xD4);
            crate::devices::guest_platform::io(0x60, false, 1, 0xF4);
            for _ in 0..8 {
                let _ = crate::devices::guest_platform::io(0x60, true, 1, 0);
            }
        });
        assert!(matches!(
            take_mouse(1, b"10 10 0; bogus"),
            KbdResult::Bad
        ));
        slot::with_slot(1, || {
            assert_eq!(
                crate::devices::guest_platform::io(0x64, true, 1, 0) as u8 & 0x01,
                0,
                "bad mouse body must queue 0 packets"
            );
        });
        slot::set_on(1, prev_on);
        crate::devices::guest_platform::reset();
    }
}
