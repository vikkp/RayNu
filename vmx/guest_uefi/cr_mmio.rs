#[allow(unused_imports)]
use super::*;

/// SDM 28.2.1 CR-access: MOV to/from CR0/CR3/CR4, keep VMXE+OSXSAVE host-owned.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_cr(qual: u64) -> bool {
    let n = CR_ACCESSES.fetch_add(1, Ordering::AcqRel);
    if n < 4 {
        serial::write_str("boot: guest-UEFI CR access cr=");
        write_dec(qual & 0xf);
        serial::write_str(" type=");
        write_dec((qual >> 4) & 3);
        serial::write_byte(b'\n');
    }
    let cr = (qual & 0xf) as u8;
    let typ = ((qual >> 4) & 3) as u8;
    let gpr = ((qual >> 8) & 0xf) as u8;
    match (cr, typ) {
        (0, 0) => {
            let _ = ops::vmwrite(GUEST_CR0, cr_gpr(gpr));
            sync_guest_efer_lma();
        }
        (3, 0) => {
            let val = cr_gpr(gpr);
            let _ = ops::vmwrite(GUEST_CR3, val);
            // Iron 19b0c11: firmware MOV CR3 to a 1GiB PDPT[0] covering
            // [32MiB, 1GiB). Split back to RAM-only 2MiB before RIP leaves.
            let ram_hpa = RAM_HPA.load(Ordering::Acquire);
            if ovmf_should_split_low_ram_1g(
                RAYNU_F_MODE.load(Ordering::Acquire),
                RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire),
                crate::devices::guest_hyperv::enabled(),
            ) {
                if ram_hpa != 0 && val != 0 && slot::current_vcpu() == 0 {
                    guest_uefi_split_low_ram_1g(val, ram_hpa);
                }
                guest_uefi_paint_live_uc_hole_now();
            }
        }
        (4, 0) => {
            let val = apply_guest_cr4_write(cr_gpr(gpr));
            let _ = ops::vmwrite(GUEST_CR4, val);
            let _ = ops::vmwrite(CR4_READ_SHADOW, guest_cr4_read_shadow(val));
        }
        (0, 1) => set_cr_gpr(gpr, ops::vmread(GUEST_CR0).unwrap_or(0)),
        (3, 1) => set_cr_gpr(gpr, ops::vmread(GUEST_CR3).unwrap_or(0)),
        (4, 1) => set_cr_gpr(gpr, ops::vmread(CR4_READ_SHADOW).unwrap_or(0)),
        // CR8 is emulated (no VMCS GUEST_CR8). Store: APIC_TPR = (val&0xF)<<4.
        (8, 0) => crate::devices::lapic_virt::set_cr8(cr_gpr(gpr)),
        (8, 1) => set_cr_gpr(gpr, crate::devices::lapic_virt::cr8()),
        _ => {}
    }
    skip_insn()
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn cr_gpr(idx: u8) -> u64 {
    match idx {
        0 => *fgpr(0),
        1 => *fgpr(2),
        2 => *fgpr(3),
        3 => *fgpr(1),
        4 => ops::vmread(GUEST_RSP).unwrap_or(0),
        5 => *fgpr(6),
        6 => *fgpr(4),
        7 => *fgpr(5),
        8 => *fgpr(7),
        9 => *fgpr(8),
        10 => *fgpr(9),
        11 => *fgpr(10),
        12 => *fgpr(11),
        13 => *fgpr(12),
        14 => *fgpr(13),
        15 => *fgpr(14),
        _ => 0,
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn set_cr_gpr(idx: u8, val: u64) {
    match idx {
        0 => *fgpr(0) = val,
        1 => *fgpr(2) = val,
        2 => *fgpr(3) = val,
        3 => *fgpr(1) = val,
        4 => {
            let _ = ops::vmwrite(GUEST_RSP, val);
        }
        5 => *fgpr(6) = val,
        6 => *fgpr(4) = val,
        7 => *fgpr(5) = val,
        8 => *fgpr(7) = val,
        9 => *fgpr(8) = val,
        10 => *fgpr(9) = val,
        11 => *fgpr(10) = val,
        12 => *fgpr(11) = val,
        13 => *fgpr(12) = val,
        14 => *fgpr(13) = val,
        15 => *fgpr(14) = val,
        _ => {}
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_gpr_in(op: crate::devices::guest_virtio_blk::MmioInsn) -> u64 {
    if op.size == 1 && !op.rex && (4..8).contains(&op.reg) {
        (cr_gpr(op.reg - 4) >> 8) & 0xff
    } else {
        cr_gpr(op.reg)
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_gpr_out(op: crate::devices::guest_virtio_blk::MmioInsn, val: u64) {
    if op.size == 1 && !op.rex && (4..8).contains(&op.reg) {
        let g = op.reg - 4;
        let old = cr_gpr(g);
        set_cr_gpr(g, (old & !0xFF00) | ((val & 0xff) << 8));
        return;
    }
    set_cr_gpr(
        op.reg,
        merge_mmio_gpr(cr_gpr(op.reg), val, op.size, op.zero_ext, op.sign_ext),
    );
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_xmm_in(reg: u8) -> u128 {
    let i = (reg as usize) & 15;
    // SAFETY: the per-vCPU image is 16-byte aligned; VMX-root exclusive.
    // KANI-TARGET: guest-UEFI XMM snapshot (outside Proven Core).
    core::ptr::read(xmm_image().as_ptr().cast::<u128>().add(i))
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_xmm_out(reg: u8, val: u128) {
    let i = (reg as usize) & 15;
    // SAFETY: the per-vCPU image is 16-byte aligned; VMX-root exclusive.
    // KANI-TARGET: guest-UEFI XMM snapshot (outside Proven Core).
    core::ptr::write(xmm_image().as_mut_ptr().cast::<u128>().add(i), val);
}

/// TEST/CMP: update GUEST_RFLAGS, do not store. Returns true when handled.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_apply_test_cmp(op: crate::devices::guest_virtio_blk::MmioInsn, cur: u64) -> bool {
    if !op.test && !op.cmp {
        return false;
    }
    let rhs = if op.has_imm {
        op.imm
    } else {
        mmio_gpr_in(op)
    };
    let oldf = ops::vmread(GUEST_RFLAGS).unwrap_or(0x2);
    let newf = if op.cmp {
        let (left, right) = if op.cmp_reg_left {
            (rhs, cur)
        } else {
            (cur, rhs)
        };
        crate::devices::guest_virtio_blk::mmio_cmp_rflags(oldf, left, right, op.size)
    } else {
        crate::devices::guest_virtio_blk::mmio_test_rflags(oldf, cur & rhs, op.size)
    };
    let _ = ops::vmwrite(GUEST_RFLAGS, newf);
    true
}

/// ALU RMW: dest is MMIO (`left = mem`) or GPR (`alu_reg_left`). Updates RFLAGS.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_alu_result(op: crate::devices::guest_virtio_blk::MmioInsn, mem: u64) -> u64 {
    let oldf = ops::vmread(GUEST_RFLAGS).unwrap_or(0x2);
    let cf = (oldf & 1) != 0;
    if crate::devices::guest_virtio_blk::mmio_alu_is_scan(op.alu) {
        let (idx, src_zero) = crate::devices::guest_virtio_blk::mmio_scan_apply(
            mem,
            op.size,
            op.alu == crate::devices::guest_virtio_blk::MMIO_ALU_BSR,
        );
        let _ = ops::vmwrite(
            GUEST_RFLAGS,
            crate::devices::guest_virtio_blk::mmio_scan_rflags(oldf, src_zero),
        );
        if src_zero {
            return mmio_gpr_in(op);
        }
        return idx;
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_count_zero(op.alu) {
        let (idx, src_zero) = if op.alu == crate::devices::guest_virtio_blk::MMIO_ALU_TZCNT {
            crate::devices::guest_virtio_blk::mmio_tzcnt_apply(mem, op.size)
        } else {
            crate::devices::guest_virtio_blk::mmio_lzcnt_apply(mem, op.size)
        };
        let _ = ops::vmwrite(
            GUEST_RFLAGS,
            crate::devices::guest_virtio_blk::mmio_tzcnt_rflags(oldf, idx, src_zero),
        );
        return idx;
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_popcnt(op.alu) {
        let result = crate::devices::guest_virtio_blk::mmio_popcnt_apply(mem, op.size);
        let src_zero = crate::devices::guest_virtio_blk::mmio_eq(mem, 0, op.size);
        let _ = ops::vmwrite(
            GUEST_RFLAGS,
            crate::devices::guest_virtio_blk::mmio_popcnt_rflags(oldf, src_zero),
        );
        return result;
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_shift(op.alu) {
        let count = if op.has_imm {
            op.imm
        } else {
            cr_gpr(1) & 0xff
        };
        let result = crate::devices::guest_virtio_blk::mmio_shift_apply(
            mem, count, op.alu, op.size, cf,
        );
        let newf = crate::devices::guest_virtio_blk::mmio_shift_rflags(
            oldf, mem, count, result, op.alu, op.size,
        );
        let _ = ops::vmwrite(GUEST_RFLAGS, newf);
        return result;
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_double_shift(op.alu) {
        let count = if op.has_imm {
            op.imm
        } else {
            cr_gpr(1) & 0xff
        };
        let src = mmio_gpr_in(op);
        let result = crate::devices::guest_virtio_blk::mmio_double_shift_apply(
            mem, src, count, op.alu, op.size,
        );
        let newf = crate::devices::guest_virtio_blk::mmio_double_shift_rflags(
            oldf, mem, src, count, result, op.alu, op.size,
        );
        let _ = ops::vmwrite(GUEST_RFLAGS, newf);
        return result;
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_mul_pair(op.alu) {
        let mut ax_src = op;
        ax_src.reg = 0;
        let ax = mmio_gpr_in(ax_src);
        let signed = op.alu == crate::devices::guest_virtio_blk::MMIO_ALU_IMUL1;
        let (lo, hi, overflow) =
            crate::devices::guest_virtio_blk::mmio_mul_pair_apply(ax, mem, op.size, signed);
        let _ = ops::vmwrite(
            GUEST_RFLAGS,
            crate::devices::guest_virtio_blk::mmio_imul_rflags(oldf, overflow),
        );
        let mut dest = op;
        dest.reg = 0;
        dest.size = if op.size == 1 { 2 } else { op.size };
        dest.zero_ext = dest.size == 4;
        dest.rex = true;
        mmio_gpr_out(dest, lo);
        if op.size > 1 {
            dest.reg = 2;
            mmio_gpr_out(dest, hi);
        }
        return lo;
    }
    if crate::devices::guest_virtio_blk::mmio_alu_is_imul(op.alu) {
        let gpr = mmio_gpr_in(op);
        let (left, right) = if op.has_imm {
            (mem, op.imm)
        } else {
            (gpr, mem)
        };
        let (result, overflow) =
            crate::devices::guest_virtio_blk::mmio_imul_apply(left, right, op.size);
        let _ = ops::vmwrite(
            GUEST_RFLAGS,
            crate::devices::guest_virtio_blk::mmio_imul_rflags(oldf, overflow),
        );
        return result;
    }
    let other = if op.has_imm {
        op.imm
    } else {
        mmio_gpr_in(op)
    };
    let (left, right) = if op.alu_reg_left {
        (other, mem)
    } else {
        (mem, other)
    };
    let result =
        crate::devices::guest_virtio_blk::mmio_alu_apply_cf(left, right, op.alu, cf);
    let newf = crate::devices::guest_virtio_blk::mmio_alu_rflags(
        oldf, left, right, result, op.alu, op.size,
    );
    let _ = ops::vmwrite(GUEST_RFLAGS, newf);
    result
}

/// DIV/IDIV into AX or DX:AX. Returns false when the guest must take #DE.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_div_pair_commit(
    op: crate::devices::guest_virtio_blk::MmioInsn,
    mem: u64,
) -> bool {
    let mut ax_src = op;
    ax_src.reg = 0;
    let ax = mmio_gpr_in(ax_src);
    let dx = if op.size > 1 {
        let mut dx_src = op;
        dx_src.reg = 2;
        mmio_gpr_in(dx_src)
    } else {
        0
    };
    let signed = op.alu == crate::devices::guest_virtio_blk::MMIO_ALU_IDIV;
    let Some((lo, hi)) =
        crate::devices::guest_virtio_blk::mmio_div_apply(ax, dx, mem, op.size, signed)
    else {
        return false;
    };
    let mut dest = op;
    dest.reg = 0;
    dest.size = if op.size == 1 { 2 } else { op.size };
    dest.zero_ext = dest.size == 4;
    dest.rex = true;
    mmio_gpr_out(dest, lo);
    if op.size > 1 {
        dest.reg = 2;
        mmio_gpr_out(dest, hi);
    }
    true
}

/// Inject #DE at the faulting RIP. Do not skip the insn (SDM: #DE has no error code).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn inject_mmio_div_de() -> bool {
    let _ = ops::vmwrite(
        VM_ENTRY_INTERRUPTION_INFO,
        crate::devices::guest_virtio_blk::MMIO_DIV_DE_INTR_INFO,
    );
    true
}

/// BT/BTS/BTR/BTC: CF = old bit; store for all but BT. Returns new mem value.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_apply_bt(op: crate::devices::guest_virtio_blk::MmioInsn, cur: u64) -> u64 {
    let bit = if op.has_imm {
        op.imm
    } else {
        mmio_gpr_in(op)
    };
    let (new, was) =
        crate::devices::guest_virtio_blk::mmio_bt_apply(cur, bit, op.size, op.bt);
    let oldf = ops::vmread(GUEST_RFLAGS).unwrap_or(0x2);
    let _ = ops::vmwrite(
        GUEST_RFLAGS,
        crate::devices::guest_virtio_blk::mmio_bt_rflags(oldf, was),
    );
    new
}

/// CMPXCHG / XADD / CMPXCHG8B. Returns `Some(new_mem)` when MMIO must be stored.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_apply_atomic(
    op: crate::devices::guest_virtio_blk::MmioInsn,
    cur: u64,
) -> Option<u64> {
    if op.atomic == crate::devices::guest_virtio_blk::MMIO_CMPXCHG {
        let mut acc = op;
        acc.reg = 0;
        acc.zero_ext = op.size == 4;
        let a = mmio_gpr_in(acc);
        let oldf = ops::vmread(GUEST_RFLAGS).unwrap_or(0x2);
        let newf =
            crate::devices::guest_virtio_blk::mmio_cmp_rflags(oldf, a, cur, op.size);
        let _ = ops::vmwrite(GUEST_RFLAGS, newf);
        if crate::devices::guest_virtio_blk::mmio_eq(a, cur, op.size) {
            Some(mmio_gpr_in(op))
        } else {
            mmio_gpr_out(acc, cur);
            None
        }
    } else if op.atomic == crate::devices::guest_virtio_blk::MMIO_XADD {
        let r = mmio_gpr_in(op);
        let sum = crate::devices::guest_virtio_blk::mmio_alu_apply(
            cur,
            r,
            crate::devices::guest_virtio_blk::MMIO_ALU_ADD,
        );
        let oldf = ops::vmread(GUEST_RFLAGS).unwrap_or(0x2);
        let newf = crate::devices::guest_virtio_blk::mmio_alu_rflags(
            oldf,
            cur,
            r,
            sum,
            crate::devices::guest_virtio_blk::MMIO_ALU_ADD,
            op.size,
        );
        let _ = ops::vmwrite(GUEST_RFLAGS, newf);
        mmio_gpr_out(op, cur);
        Some(sum)
    } else if op.atomic == crate::devices::guest_virtio_blk::MMIO_CMPXCHG8B {
        let mut half = op;
        half.size = 4;
        half.zero_ext = true;
        half.rex = true;
        half.reg = 0;
        let eax = mmio_gpr_in(half) & 0xffff_ffff;
        half.reg = 2;
        let edx = mmio_gpr_in(half) & 0xffff_ffff;
        half.reg = 3;
        let ebx = mmio_gpr_in(half) & 0xffff_ffff;
        half.reg = 1;
        let ecx = mmio_gpr_in(half) & 0xffff_ffff;
        let acc = (edx << 32) | eax;
        let desired = (ecx << 32) | ebx;
        let (out, matched) =
            crate::devices::guest_virtio_blk::mmio_cmpxchg8b_apply(cur, acc, desired);
        let oldf = ops::vmread(GUEST_RFLAGS).unwrap_or(0x2);
        let newf =
            crate::devices::guest_virtio_blk::mmio_cmp_rflags(oldf, acc, cur, 8);
        let _ = ops::vmwrite(GUEST_RFLAGS, newf);
        if matched {
            Some(out)
        } else {
            half.reg = 0;
            mmio_gpr_out(half, cur);
            half.reg = 2;
            mmio_gpr_out(half, cur >> 32);
            None
        }
    } else {
        None
    }
}

/// CMOVcc: GPR = mem if taken. SETcc: Some(0/1) to store.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn mmio_apply_cc(op: crate::devices::guest_virtio_blk::MmioInsn, cur: u64) -> Option<u64> {
    let flags = ops::vmread(GUEST_RFLAGS).unwrap_or(0x2);
    let taken = crate::devices::guest_virtio_blk::mmio_cc_taken(op.cc, flags);
    if op.is_write {
        Some(if taken { 1 } else { 0 })
    } else {
        if taken {
            mmio_gpr_out(op, cur);
        }
        None
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn skip_rel8_if(linear: u64, rip: u64, pred: fn(u8, u8) -> bool) -> bool {
    let mut buf = [0u8; 2];
    if copy_guest_identity_bytes(linear, &mut buf) < 2 {
        return false;
    }
    if !pred(buf[0], buf[1]) {
        return false;
    }
    ops::vmwrite(GUEST_RIP, rip.wrapping_add(2)).is_ok()
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn skip_spin_short_jmp(linear: u64, rip: u64) -> bool {
    skip_rel8_if(linear, rip, spin_short_jmp_should_skip)
}

/// Frame return-address GPA: `[RBP+8]` in long mode, `[EBP+4]` in 32-bit.
pub fn assert_deadloop_return_gpa(rbp: u64, long_mode: bool) -> u64 {
    if long_mode {
        rbp.wrapping_add(8)
    } else {
        u64::from((rbp as u32).wrapping_add(4))
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn peek_low_u64(linear: u64) -> u64 {
    let mut slot = [0u8; 16];
    let n = read_low_ram_insn(linear, &mut slot);
    if n < 8 {
        return 0;
    }
    let mut le = [0u8; 8];
    le.copy_from_slice(&slot[..8]);
    u64::from_le_bytes(le)
}

/// Peek CpuSleep caller at `[RSP]`. `hlt; ret` so the slot is the return
/// address. Iron COM2 `2d4ab51` `ret=0x7ff0e055`. firmware ConIn CR.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn peek_hlt_retaddr() -> u64 {
    let rsp = ops::vmread(GUEST_RSP).unwrap_or(0);
    let mut buf = [0u8; 8];
    let n = copy_guest_linear_bytes(rsp, &mut buf);
    if n < 4 {
        return 0;
    }
    let long = guest_uefi_cs_ar_is_long(ops::vmread(GUEST_CS_ACCESS_RIGHTS).unwrap_or(0));
    let slot = if n >= 8 {
        u64::from_le_bytes(buf)
    } else {
        u64::from(u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]))
    };
    guest_uefi_cpusleep_retaddr(slot, long)
}

pub(super) fn note_hlt_retaddr() -> u64 {
    #[cfg(target_os = "uefi")]
    {
        // SAFETY: guest-UEFI is VMX-halted on this HLT exit; RSP is the
        // firmware CpuSleep frame (`hlt; ret`).
        // KANI-TARGET: HLT retaddr peek (outside Proven Core).
        let v = unsafe { peek_hlt_retaddr() };
        LAST_HLT_RET.store(v, Ordering::Release);
        v
    }
    #[cfg(not(target_os = "uefi"))]
    {
        LAST_HLT_RET.load(Ordering::Acquire)
    }
}

/// Peek 8 bytes at `ret-8` (call site before CpuSleep return).
/// Iron COM2 `6c4bfde` ConIn CR still `ataio=0`. print HLT callsite.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn peek_hlt_callsite() -> u64 {
    let ret = LAST_HLT_RET.load(Ordering::Acquire);
    if ret < 8 {
        return 0;
    }
    let mut buf = [0u8; 8];
    let n = copy_guest_linear_bytes(ret - 8, &mut buf);
    if n < 8 {
        return 0;
    }
    guest_uefi_cpusleep_callsite(buf)
}

pub(super) fn note_hlt_callsite() -> u64 {
    #[cfg(target_os = "uefi")]
    {
        // SAFETY: guest-UEFI is VMX-halted; retaddr already peeked.
        // KANI-TARGET: HLT callsite peek (outside Proven Core).
        let v = unsafe { peek_hlt_callsite() };
        LAST_HLT_CALL.store(v, Ordering::Release);
        v
    }
    #[cfg(not(target_os = "uefi"))]
    {
        LAST_HLT_CALL.load(Ordering::Acquire)
    }
}

/// Unwind DxeCore WaitForEvent as EFI_SUCCESS. Iron COM2 `0b770cd`
/// `rethx=0xe056ff41b84d8b48` still `ataio=0`. firmware WaitForEvent
/// return. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn apply_waitforevent_return() -> Option<u64> {
    let rbp = *fgpr(6);
    let mut buf = [0u8; 8];
    if copy_guest_linear_bytes(rbp, &mut buf) < 8 {
        return None;
    }
    let prev_rbp = u64::from_le_bytes(buf);
    if copy_guest_linear_bytes(rbp.wrapping_add(8), &mut buf) < 8 {
        return None;
    }
    let caller = u64::from_le_bytes(buf);
    let (rip, rsp) = guest_uefi_waitforevent_leave(rbp, prev_rbp, caller)?;
    *fgpr(0) = 0;
    *fgpr(6) = prev_rbp;
    if ops::vmwrite(GUEST_RIP, rip).is_err() || ops::vmwrite(GUEST_RSP, rsp).is_err() {
        return None;
    }
    let _ = ops::vmwrite(
        GUEST_ACTIVITY_STATE,
        guest_uefi_firmware_hlt_activity_active(),
    );
    Some(rip)
}

/// Store an 8-byte PTE into 32 MiB identity or a mapped report-RAM window.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn poke_guest_u64(linear: u64, val: u64) -> bool {
    if linear < GUEST_UEFI_LOW_RAM_BYTES {
        let hpa = RAM_HPA.load(Ordering::Acquire);
        if hpa == 0 {
            return false;
        }
        // SAFETY: exclusive guest-UEFI 32 MiB slab; firmware is VMX-halted.
        // KANI-TARGET: live-CR3 PAT-UC poke low RAM (outside Proven Core).
        let ram =
            core::slice::from_raw_parts_mut(hpa as *mut u8, GUEST_UEFI_LOW_RAM_BYTES as usize);
        return store_low_ram_u64(ram, linear, val);
    }
    if !guest_uefi_report_ram_should_map(linear) {
        return false;
    }
    let hpa = report_ram_hpa_lookup_or_map(linear);
    if hpa == 0 {
        return false;
    }
    // SAFETY: exclusive 2 MiB report-RAM HPA already mapped for this GPA.
    // KANI-TARGET: live-CR3 PAT-UC poke report-RAM (outside Proven Core).
    let page =
        core::slice::from_raw_parts_mut(hpa as *mut u8, GUEST_UEFI_REPORT_RAM_PAGE as usize);
    store_report_ram_u64(page, linear, val)
}

/// Iron `c70768b`: high CR3 hole is WB while MTRR UC. Paint PAT-UC.
/// Iron `4ae87de`: paint landed `pde8000=0x800000ff` then ASSERT `pde0=0xe3`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_uefi_paint_live_uc_hole_now() {
    if !ovmf_should_split_low_ram_1g(
        RAYNU_F_MODE.load(Ordering::Acquire),
        RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire),
        crate::devices::guest_hyperv::enabled(),
    ) {
        return;
    }
    let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0);
    if cr3 == 0 {
        return;
    }
    if guest_uefi_mtrr_uc_hole_live() {
        let n = guest_uefi_pt_paint_live_uc_hole(
            |g| unsafe { peek_low_u64(g) },
            |g, v| unsafe { poke_guest_u64(g, v) },
            cr3,
        );
        if n > 0 {
            let _ = ops::vmwrite(GUEST_CR3, cr3);
            if LIVE_UC_PT_PAINTED.fetch_add(1, Ordering::AcqRel) == 0 {
                serial::write_str("boot: guest-UEFI MTRR UC live PT painted n=");
                write_dec(u64::from(n));
                serial::write_str(" cr3=0x");
                write_hex(cr3);
                serial::write_str(" pde8000=0x");
                write_hex(dump_walk_pde(
                    cr3,
                    crate::vmx::guest_pt::IDENTITY_MTRR_UC_FLOOR,
                ));
                serial::write_byte(b'\n');
            }
        }
    }
    guest_uefi_split_gpa0_live_now(cr3);
    guest_uefi_paint_vga_uc_live_now(cr3);
    guest_uefi_patch_cpu_flush_all_mapped();
}

/// Iron `4ae87de`: live CR3 2 MiB at GPA 0 spans 1 MiB fixed-MTRR.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_uefi_split_gpa0_live_now(cr3: u64) {
    if !guest_uefi_gpa0_split_now(
        guest_uefi_phys_width(),
        guest_uefi_host_hypervisor_present(),
    ) {
        return;
    }
    let pt = guest_uefi_gpa0_split_pt_gpa();
    let n = guest_uefi_pt_split_gpa0(
        |g| unsafe { peek_low_u64(g) },
        |g, v| unsafe { poke_guest_u64(g, v) },
        cr3,
        pt,
    );
    if n == 0 {
        return;
    }
    let _ = ops::vmwrite(GUEST_CR3, cr3);
    if LIVE_GPA0_SPLIT.fetch_add(1, Ordering::AcqRel) == 0 {
        serial::write_str("boot: guest-UEFI GPA0 4K live CR3 n=");
        write_dec(u64::from(n));
        serial::write_str(" cr3=0x");
        write_hex(cr3);
        serial::write_str(" pde0=0x");
        write_hex(dump_walk_pde(cr3, 0));
        serial::write_str(" pte0=0x");
        write_hex(dump_walk_pte(cr3, 0));
        serial::write_str(" pte1m=0x");
        write_hex(dump_walk_pte(
            cr3,
            crate::vmx::guest_pt::IDENTITY_FIXED_MTRR_1M,
        ));
        serial::write_byte(b'\n');
    }
}

/// Iron `ddbd866`: GPA0 VGA PTEs stayed WB (`pte_a0000=0xa0067`) after
/// coerced FIX UC. PAT-UC framebuffer 4 K leaves on the live CR3.
/// Iron `e368e86`: also painted option-ROM `C0000`; leave that WB.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_uefi_paint_vga_uc_live_now(cr3: u64) {
    if cr3 == 0 {
        return;
    }
    let n = guest_uefi_pt_paint_vga_uc(
        |g| unsafe { peek_low_u64(g) },
        |g, v| unsafe { poke_guest_u64(g, v) },
        cr3,
    );
    if n == 0 {
        return;
    }
    let _ = ops::vmwrite(GUEST_CR3, cr3);
    if LIVE_VGA_PT_PAINTED.fetch_add(1, Ordering::AcqRel) == 0 {
        serial::write_str("boot: guest-UEFI VGA 4K live PT PAT-UC n=");
        write_dec(u64::from(n));
        serial::write_str(" cr3=0x");
        write_hex(cr3);
        serial::write_str(" pte_a0000=0x");
        write_hex(dump_walk_pte(
            cr3,
            crate::vmx::guest_pt::IDENTITY_VGA_A0000,
        ));
        serial::write_str(" pte_c0000=0x");
        write_hex(dump_walk_pte(
            cr3,
            crate::vmx::guest_pt::IDENTITY_VGA_C0000,
        ));
        serial::write_byte(b'\n');
    }
}
