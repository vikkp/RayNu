#[allow(unused_imports)]
use super::*;

/// 48-bit canonical GVA: bits 63:48 are the sign extension of bit 47.
pub fn gva_is_canonical(gva: u64) -> bool {
    let top = gva >> 47;
    top == 0 || top == 0x1_FFFF
}

/// Host pointer and byte count for one identity copy above 4 GiB.
/// `n` is bounded by the published span, the bytes requested, and the page.
pub fn above4g_identity_span(
    linear: u64,
    buf_len: usize,
    above: u64,
    hpa: u64,
) -> Option<(u64, usize)> {
    if above == 0 || hpa == 0 || buf_len == 0 {
        return None;
    }
    if linear < 0x1_0000_0000 || linear >= 0x1_0000_0000 + above {
        return None;
    }
    let off = linear - 0x1_0000_0000;
    let remain = (above - off) as usize;
    let page_left = (0x1000 - (linear & 0xfff)) as usize;
    let n = buf_len.min(remain).min(page_left);
    if n == 0 {
        None
    } else {
        Some((hpa + off, n))
    }
}

/// 4-level guest walk. `read_pte(gpa)` returns the PTE at that guest physical
/// address. Supports 4 KiB, 2 MiB, and 1 GiB leaves. `None` on non-canonical,
/// non-present, or unreadable tables.
pub fn translate_gva_4level(gva: u64, cr3: u64, mut read_pte: impl FnMut(u64) -> Option<u64>) -> Option<u64> {
    if !gva_is_canonical(gva) || cr3 == 0 {
        return None;
    }
    let cr3 = cr3 & 0x000f_ffff_ffff_f000;
    let pml4e = read_pte(cr3 + 8 * ((gva >> 39) & 0x1ff))?;
    if pml4e & 1 == 0 {
        return None;
    }
    let pdpt = pml4e & 0x000f_ffff_ffff_f000;
    let pdpte = read_pte(pdpt + 8 * ((gva >> 30) & 0x1ff))?;
    if pdpte & 1 == 0 {
        return None;
    }
    if pdpte & (1 << 7) != 0 {
        return Some((pdpte & 0x000f_ffff_c000_0000) | (gva & 0x3fff_ffff));
    }
    let pd = pdpte & 0x000f_ffff_ffff_f000;
    let pde = read_pte(pd + 8 * ((gva >> 21) & 0x1ff))?;
    if pde & 1 == 0 {
        return None;
    }
    if pde & (1 << 7) != 0 {
        return Some((pde & 0x000f_ffff_ffe0_0000) | (gva & 0x1f_ffff));
    }
    let pt = pde & 0x000f_ffff_ffff_f000;
    let pte = read_pte(pt + 8 * ((gva >> 12) & 0x1ff))?;
    if pte & 1 == 0 {
        return None;
    }
    Some((pte & 0x000f_ffff_ffff_f000) | (gva & 0xfff))
}

/// Read `buf` from a GVA, walking CR3 and translating each GPA through
/// `gpa_to_hpa`. A fault returns the bytes copied so far (callers treat a
/// short read as failure).
pub fn read_gva_pages(
    gva: u64,
    buf: &mut [u8],
    cr3: u64,
    mut read_pte: impl FnMut(u64) -> Option<u64>,
    mut gpa_bytes: impl FnMut(u64, &mut [u8]) -> usize,
) -> usize {
    let mut done = 0usize;
    while done < buf.len() {
        let Some(cur) = gva.checked_add(done as u64) else {
            break;
        };
        let Some(gpa) = translate_gva_4level(cur, cr3, &mut read_pte) else {
            break;
        };
        let page_left = 4096 - (gpa as usize & 0xfff);
        let n = (buf.len() - done).min(page_left);
        if gpa_bytes(gpa, &mut buf[done..done + n]) != n {
            break;
        }
        done += n;
    }
    done
}

/// Write `buf` to a GVA with the same walk. False on any fault.
pub fn write_gva_pages(
    gva: u64,
    buf: &[u8],
    cr3: u64,
    mut read_pte: impl FnMut(u64) -> Option<u64>,
    mut gpa_write: impl FnMut(u64, &[u8]) -> usize,
) -> bool {
    let mut done = 0usize;
    while done < buf.len() {
        let Some(cur) = gva.checked_add(done as u64) else {
            return false;
        };
        let Some(gpa) = translate_gva_4level(cur, cr3, &mut read_pte) else {
            return false;
        };
        let page_left = 4096 - (gpa as usize & 0xfff);
        let n = (buf.len() - done).min(page_left);
        if gpa_write(gpa, &buf[done..done + n]) != n {
            return false;
        }
        done += n;
    }
    true
}

/// Keep guest+host CR4.OSXSAVE set (XSAVE / XSETBV). Host-owned bit 18.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn force_guest_cr4_osxsave() {
    let cur = ops::vmread(GUEST_CR4).unwrap_or(0);
    let val = apply_guest_cr4_write(cur);
    let _ = ops::vmwrite(GUEST_CR4, val);
    let _ = ops::vmwrite(CR4_READ_SHADOW, guest_cr4_read_shadow(val));
    // SAFETY: VMX root. OSXSAVE is not CR4-fixed0-forbidden on this CPU.
    // KANI-TARGET: guest-UEFI host CR4.OSXSAVE (outside Proven Core).
    let host = cpu::read_cr4();
    if host & cpu::CR4_OSXSAVE == 0 {
        cpu::write_cr4(host | cpu::CR4_OSXSAVE);
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn copy_guest_identity_bytes(linear: u64, buf: &mut [u8]) -> usize {
    if linear < GUEST_UEFI_LOW_RAM_BYTES {
        let hpa = RAM_HPA.load(Ordering::Acquire);
        if hpa == 0 {
            return 0;
        }
        // SAFETY: exclusive guest-UEFI 32 MiB slab; firmware is VMX-halted.
        // KANI-TARGET: identity peek low RAM (outside Proven Core).
        let ram = core::slice::from_raw_parts(hpa as *const u8, GUEST_UEFI_LOW_RAM_BYTES as usize);
        return copy_low_ram_at(ram, linear, buf);
    }
    let above = ABOVE4G_BYTES.load(Ordering::Acquire);
    let above_hpa = ABOVE4G_HPA.load(Ordering::Acquire);
    if let Some((hpa, n)) = above4g_identity_span(linear, buf.len(), above, above_hpa) {
        // SAFETY: published above-4 GiB slab; firmware is VMX-halted.
        // KANI-TARGET: identity peek above-4 GiB RAM (outside Proven Core).
        core::ptr::copy_nonoverlapping(hpa as *const u8, buf.as_mut_ptr(), n);
        return n;
    }
    if guest_uefi_flash_off(linear).is_some() {
        let hpa = FLASH_HPA.load(Ordering::Acquire);
        let len = FLASH_LEN.load(Ordering::Acquire) as usize;
        if hpa == 0 || len == 0 {
            return 0;
        }
        // SAFETY: exclusive 4 MiB guest-private OVMF copy; VMX-root peek.
        // KANI-TARGET: identity peek flash (outside Proven Core).
        let flash = core::slice::from_raw_parts(hpa as *const u8, len);
        return copy_flash_at(flash, linear, buf);
    }
    if !guest_uefi_report_ram_should_map(linear) {
        return 0;
    }
    let hpa = report_ram_hpa_lookup_or_map(linear);
    if hpa == 0 {
        return 0;
    }
    // SAFETY: exclusive 2 MiB report-RAM HPA already mapped for this GPA.
    // KANI-TARGET: identity peek report-RAM (outside Proven Core).
    let page = core::slice::from_raw_parts(hpa as *const u8, GUEST_UEFI_REPORT_RAM_PAGE as usize);
    copy_report_ram_at(page, linear, buf)
}

/// One page of instruction bytes: identity GPA, then guest CR3 walk.
/// Linux virtio/IOAPIC runs with high-half RIP (not identity).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn copy_guest_linear_one_page(linear: u64, buf: &mut [u8]) -> usize {
    let n = copy_guest_identity_bytes(linear, buf);
    if n != 0 {
        return n;
    }
    let Some(gpa) = guest_linear_to_gpa(linear) else {
        return 0;
    };
    copy_guest_gpa_bytes(gpa, buf)
}

/// Instruction fetch for MMIO emulate. Loops across 4 KiB pages so a
/// `movl` that straddles a page is not truncated (`insn_len` then fails
/// decode and the EPT handler would spin).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn copy_guest_linear_bytes(linear: u64, buf: &mut [u8]) -> usize {
    let mut done = 0usize;
    while done < buf.len() {
        let n = copy_guest_linear_one_page(linear.wrapping_add(done as u64), &mut buf[done..]);
        if n == 0 {
            break;
        }
        done = done.saturating_add(n);
    }
    done
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn copy_guest_gpa_bytes(gpa: u64, buf: &mut [u8]) -> usize {
    let Some(hpa) = guest_uefi_gpa_to_hpa(gpa) else {
        return 0;
    };
    let off = (gpa & 0xfff) as usize;
    let n = buf.len().min(4096 - off);
    if n == 0 {
        return 0;
    }
    // SAFETY: translate returned a host pointer in guest-UEFI RAM / report-RAM.
    // KANI-TARGET: MMIO insn fetch from GPA (outside Proven Core).
    core::ptr::copy_nonoverlapping(hpa as *const u8, buf.as_mut_ptr(), n);
    n
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn write_guest_identity_bytes(linear: u64, buf: &[u8]) -> usize {
    let page_left = (0x1000 - (linear & 0xfff)) as usize;
    let want = buf.len().min(page_left);
    if want == 0 {
        return 0;
    }
    if linear < GUEST_UEFI_LOW_RAM_BYTES {
        let hpa = RAM_HPA.load(Ordering::Acquire);
        if hpa == 0 {
            return 0;
        }
        let start = linear as usize;
        if start >= GUEST_UEFI_LOW_RAM_BYTES as usize {
            return 0;
        }
        let n = want.min(GUEST_UEFI_LOW_RAM_BYTES as usize - start);
        // SAFETY: exclusive guest-UEFI 32 MiB slab; firmware is VMX-halted.
        // KANI-TARGET: identity poke low RAM for PUSH/POP (outside Proven Core).
        core::ptr::copy_nonoverlapping(buf.as_ptr(), (hpa as *mut u8).add(start), n);
        return n;
    }
    let above = ABOVE4G_BYTES.load(Ordering::Acquire);
    let above_hpa = ABOVE4G_HPA.load(Ordering::Acquire);
    if let Some((hpa, n)) = above4g_identity_span(linear, buf.len(), above, above_hpa) {
        // SAFETY: published above-4 GiB slab; firmware is VMX-halted.
        // KANI-TARGET: identity poke above-4 GiB RAM (outside Proven Core).
        core::ptr::copy_nonoverlapping(buf.as_ptr(), hpa as *mut u8, n);
        return n;
    }
    if !guest_uefi_report_ram_should_map(linear) {
        return 0;
    }
    let hpa = report_ram_hpa_lookup_or_map(linear);
    if hpa == 0 {
        return 0;
    }
    let off = guest_uefi_report_ram_page_off(linear) as usize;
    let n = want.min(GUEST_UEFI_REPORT_RAM_PAGE as usize - off);
    if n == 0 {
        return 0;
    }
    // SAFETY: exclusive 2 MiB report-RAM HPA already mapped for this GPA.
    // KANI-TARGET: identity poke report-RAM for PUSH/POP (outside Proven Core).
    core::ptr::copy_nonoverlapping(buf.as_ptr(), (hpa as *mut u8).add(off), n);
    n
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn write_guest_gpa_bytes(gpa: u64, buf: &[u8]) -> usize {
    let Some(hpa) = guest_uefi_gpa_to_hpa(gpa) else {
        return 0;
    };
    let off = (gpa & 0xfff) as usize;
    let n = buf.len().min(4096 - off);
    if n == 0 {
        return 0;
    }
    // SAFETY: translate returned a host pointer in guest-UEFI RAM / report-RAM.
    // KANI-TARGET: MMIO PUSH/POP store to GPA (outside Proven Core).
    core::ptr::copy_nonoverlapping(buf.as_ptr(), hpa as *mut u8, n);
    n
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn write_guest_linear_one_page(linear: u64, buf: &[u8]) -> usize {
    let n = write_guest_identity_bytes(linear, buf);
    if n != 0 {
        return n;
    }
    let Some(gpa) = guest_linear_to_gpa(linear) else {
        return 0;
    };
    write_guest_gpa_bytes(gpa, buf)
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn write_guest_linear_bytes(linear: u64, buf: &[u8]) -> bool {
    let mut done = 0usize;
    while done < buf.len() {
        let n = write_guest_linear_one_page(linear.wrapping_add(done as u64), &buf[done..]);
        if n == 0 {
            return false;
        }
        done = done.saturating_add(n);
    }
    true
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_stack_op_size(op: crate::devices::guest_virtio_blk::MmioInsn) -> u8 {
    crate::devices::guest_virtio_blk::mmio_stack_width(
        op.size,
        guest_uefi_cs_ar_is_long(ops::vmread(GUEST_CS_ACCESS_RIGHTS).unwrap_or(0)),
    )
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_stack_push(val: u64, size: u8) -> bool {
    let n = usize::from(size);
    if n == 0 || n > 8 {
        return false;
    }
    let rsp = ops::vmread(GUEST_RSP).unwrap_or(0);
    let new_rsp = rsp.wrapping_sub(n as u64);
    let bytes = val.to_le_bytes();
    if !write_guest_linear_bytes(new_rsp, &bytes[..n]) {
        return false;
    }
    ops::vmwrite(GUEST_RSP, new_rsp).is_ok()
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_stack_pop(size: u8) -> Option<u64> {
    let n = usize::from(size);
    if n == 0 || n > 8 {
        return None;
    }
    let rsp = ops::vmread(GUEST_RSP).unwrap_or(0);
    let mut buf = [0u8; 8];
    if copy_guest_linear_bytes(rsp, &mut buf[..n]) < n {
        return None;
    }
    let mut tmp = [0u8; 8];
    tmp[..n].copy_from_slice(&buf[..n]);
    let val = u64::from_le_bytes(tmp);
    if ops::vmwrite(GUEST_RSP, rsp.wrapping_add(n as u64)).is_err() {
        return None;
    }
    Some(val)
}

/// Near CALL (`FF /2`) or JMP (`FF /4`) through MMIO. Sets RIP to `target`.
/// CALL pushes RIP+len first. True = RIP already written (do not skip_insn).
/// False = stack GPA miss or VMWRITE fail (do not invent HPA).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_near_xfer(
    op: crate::devices::guest_virtio_blk::MmioInsn,
    target: u64,
    is_call: bool,
) -> bool {
    let size = mmio_stack_op_size(op);
    let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
    if is_call {
        let len = ops::vmread(VM_EXIT_INSTRUCTION_LEN).unwrap_or(0);
        if !mmio_stack_push(rip.wrapping_add(len), size) {
            return false;
        }
    }
    let new_rip = if size == 2 {
        (rip & !0xFFFFu64) | (target & 0xFFFF)
    } else if size == 4 {
        target & 0xFFFF_FFFF
    } else {
        target
    };
    ops::vmwrite(GUEST_RIP, new_rip).is_ok()
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_set_addr_gpr(idx: u8, val: u64, long: bool) {
    if long {
        set_cr_gpr(idx, val);
    } else {
        set_cr_gpr(idx, (cr_gpr(idx) & !0xFFFF_FFFF) | (val & 0xFFFF_FFFF));
    }
}

/// One MOVS/STOS/LODS/CMPS/SCAS element. `op.has_imm` is REP.
/// CMPS/SCAS: `op.imm != 0` is F2 REPNE; else F3 REPE. Stop on ZF.
/// None = RAM GPA miss (do not invent HPA).
/// Some(true) = insn done (skip). Some(false) = REP remaining (keep RIP).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_string_step(
    op: crate::devices::guest_virtio_blk::MmioInsn,
    ept_write: bool,
    read_bar: impl FnOnce() -> u64,
    write_bar: impl FnOnce(u64),
    gpa: u64,
) -> Option<bool> {
    let size = op.size;
    if size == 0 || size > 8 {
        return None;
    }
    let n = usize::from(size);
    let long = guest_uefi_cs_ar_is_long(ops::vmread(GUEST_CS_ACCESS_RIGHTS).unwrap_or(0));
    let rcx = guest_uefi_io_addr_reg(cr_gpr(1), long);
    if op.has_imm && rcx == 0 {
        return Some(true);
    }
    let df = (ops::vmread(GUEST_RFLAGS).unwrap_or(0x2) & (1 << 10)) != 0;
    let rsi = guest_uefi_io_addr_reg(cr_gpr(6), long);
    let rdi = guest_uefi_io_addr_reg(cr_gpr(7), long);
    let mut newf: Option<u64> = None;
    if crate::devices::guest_virtio_blk::mmio_alu_is_movs(op.alu) {
        if ept_write {
            let mut buf = [0u8; 8];
            if copy_guest_linear_bytes(rsi, &mut buf[..n]) < n {
                return None;
            }
            let mut tmp = [0u8; 8];
            tmp[..n].copy_from_slice(&buf[..n]);
            write_bar(u64::from_le_bytes(tmp));
        } else {
            let val = read_bar();
            let bytes = val.to_le_bytes();
            if !write_guest_linear_bytes(rdi, &bytes[..n]) {
                return None;
            }
        }
        mmio_set_addr_gpr(6, guest_uefi_io_string_advance(rsi, size, df), long);
        mmio_set_addr_gpr(7, guest_uefi_io_string_advance(rdi, size, df), long);
    } else if crate::devices::guest_virtio_blk::mmio_alu_is_stos(op.alu) {
        write_bar(mmio_gpr_in(op));
        mmio_set_addr_gpr(7, guest_uefi_io_string_advance(rdi, size, df), long);
    } else if crate::devices::guest_virtio_blk::mmio_alu_is_lods(op.alu) {
        mmio_gpr_out(op, read_bar());
        mmio_set_addr_gpr(6, guest_uefi_io_string_advance(rsi, size, df), long);
    } else if crate::devices::guest_virtio_blk::mmio_alu_is_cmps(op.alu) {
        let rsi_g = guest_linear_to_gpa(rsi);
        let rdi_g = guest_linear_to_gpa(rdi);
        let rsi_bar = rsi_g == Some(gpa);
        let rdi_bar = rdi_g == Some(gpa);
        let (left, right) = if rsi_bar || (!rdi_bar && !ept_write) {
            let mut buf = [0u8; 8];
            if copy_guest_linear_bytes(rdi, &mut buf[..n]) < n {
                return None;
            }
            let mut tmp = [0u8; 8];
            tmp[..n].copy_from_slice(&buf[..n]);
            (read_bar(), u64::from_le_bytes(tmp))
        } else {
            let mut buf = [0u8; 8];
            if copy_guest_linear_bytes(rsi, &mut buf[..n]) < n {
                return None;
            }
            let mut tmp = [0u8; 8];
            tmp[..n].copy_from_slice(&buf[..n]);
            (u64::from_le_bytes(tmp), read_bar())
        };
        let oldf = ops::vmread(GUEST_RFLAGS).unwrap_or(0x2);
        let f = crate::devices::guest_virtio_blk::mmio_cmp_rflags(oldf, left, right, size);
        let _ = ops::vmwrite(GUEST_RFLAGS, f);
        newf = Some(f);
        mmio_set_addr_gpr(6, guest_uefi_io_string_advance(rsi, size, df), long);
        mmio_set_addr_gpr(7, guest_uefi_io_string_advance(rdi, size, df), long);
    } else if crate::devices::guest_virtio_blk::mmio_alu_is_scas(op.alu) {
        let left = mmio_gpr_in(op);
        let right = read_bar();
        let oldf = ops::vmread(GUEST_RFLAGS).unwrap_or(0x2);
        let f = crate::devices::guest_virtio_blk::mmio_cmp_rflags(oldf, left, right, size);
        let _ = ops::vmwrite(GUEST_RFLAGS, f);
        newf = Some(f);
        mmio_set_addr_gpr(7, guest_uefi_io_string_advance(rdi, size, df), long);
    } else {
        return None;
    }
    if op.has_imm {
        let left = rcx.saturating_sub(1);
        mmio_set_addr_gpr(1, left, long);
        let keep = if left == 0 {
            false
        } else if crate::devices::guest_virtio_blk::mmio_alu_is_cmps(op.alu)
            || crate::devices::guest_virtio_blk::mmio_alu_is_scas(op.alu)
        {
            let zf = newf.map(|f| (f & (1 << 6)) != 0).unwrap_or(false);
            if op.imm != 0 {
                !zf
            } else {
                zf
            }
        } else {
            true
        };
        if keep {
            return Some(false);
        }
    }
    Some(true)
}
