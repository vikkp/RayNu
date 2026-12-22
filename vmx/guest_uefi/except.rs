#[allow(unused_imports)]
use super::*;

#[cfg(target_os = "uefi")]
pub(super) unsafe fn read_guest_pte(gpa: u64) -> Option<u64> {
    let hpa = guest_uefi_gpa_to_hpa(gpa)?;
    // SAFETY: 8-byte PTE in guest-UEFI RAM / report-RAM.
    Some(core::ptr::read_unaligned(hpa as *const u64))
}

/// 4-level walk of the live guest CR3 (Linux high-half RIP → GPA).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_linear_to_gpa(linear: u64) -> Option<u64> {
    let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0) & 0x000f_ffff_ffff_f000;
    if cr3 == 0 {
        return None;
    }
    let pml4e = read_guest_pte(cr3 + 8 * ((linear >> 39) & 0x1ff))?;
    if pml4e & 1 == 0 {
        return None;
    }
    let pdpt = pml4e & 0x000f_ffff_ffff_f000;
    let pdpte = read_guest_pte(pdpt + 8 * ((linear >> 30) & 0x1ff))?;
    if pdpte & 1 == 0 {
        return None;
    }
    if pdpte & (1 << 7) != 0 {
        return Some((pdpte & 0x000f_ffff_c000_0000) | (linear & 0x3fff_ffff));
    }
    let pd = pdpte & 0x000f_ffff_ffff_f000;
    let pde = read_guest_pte(pd + 8 * ((linear >> 21) & 0x1ff))?;
    if pde & 1 == 0 {
        return None;
    }
    if pde & (1 << 7) != 0 {
        return Some((pde & 0x000f_ffff_ffe0_0000) | (linear & 0x1f_ffff));
    }
    let pt = pde & 0x000f_ffff_ffff_f000;
    let pte = read_guest_pte(pt + 8 * ((linear >> 12) & 0x1ff))?;
    if pte & 1 == 0 {
        return None;
    }
    Some((pte & 0x000f_ffff_ffff_f000) | (linear & 0xfff))
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn read_low_ram_insn(linear: u64, buf: &mut [u8; 16]) -> usize {
    copy_guest_identity_bytes(linear, buf)
}

/// Iron `0ca02e6`: `#UD` RIP `0x109D` CR4=0x668 (no OSXSAVE). Guest DebugLib
/// dumped COM1; preempt skip of `eb ec` re-entered the dump until n=32768.
/// Iron `891eb5b`: OSXSAVE host-own intercepted SEC CR4; `#UD` intercept
/// stopped at n=1439 (no dump loop) after skip of `ebecc9c3` executed
/// `leave; ret` into PE-header DAA at `0x109D`. Retry XSAVE after setting
/// OSXSAVE. Skip `ud2` so ASSERT does not dump-loop. Unknown `#UD` stops.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_ud(rip: u64, linear: u64) -> bool {
    let mut buf = [0u8; 16];
    let n = read_low_ram_insn(linear, &mut buf);
    force_guest_cr4_osxsave();
    if ud_xsave_family(&buf[..n]) {
        let k = UD_XSAVE_RETRY.fetch_add(1, Ordering::AcqRel);
        if k < 4 {
            serial::write_str("boot: guest-UEFI #UD XSAVE retry OSXSAVE insn=");
            dump_low_ram_insn(linear);
            serial::write_byte(b'\n');
        }
        return true;
    }
    if ud_is_ud2(&buf[..n]) {
        let k = UD2_SKIPS.fetch_add(1, Ordering::AcqRel);
        if k < 4 {
            serial::write_str("boot: guest-UEFI #UD2 skip insn=");
            dump_low_ram_insn(linear);
            serial::write_byte(b'\n');
        }
        if k >= 32 {
            return false;
        }
        return ops::vmwrite(GUEST_RIP, rip.wrapping_add(2)).is_ok();
    }
    serial::write_str("boot: guest-UEFI #UD unknown linear=0x");
    write_hex(linear);
    serial::write_str(" insn=");
    dump_low_ram_insn(linear);
    serial::write_byte(b'\n');
    false
}

/// Re-inject a pin-exited NMI into product-ISO Linux (type 2, not HW #2).
///
/// Iron `1a2544d`: `Freeing initrd` then `restore host xcr0`. linux NMI
/// inject. Share hushes a `write_str` dump. iso=0 does not take this path.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_linux_nmi() -> bool {
    LINUX_EXC_INJECT.store(true, Ordering::Release);
    let _ = ops::vmwrite(
        VM_ENTRY_INTERRUPTION_INFO,
        u64::from(guest_uefi_nmi_entry_info()),
    );
    true
}

/// 4-level walk of a guest PGD for `linear`. Nested `2bebea7`: CEA is
/// present in both user and kernel PGDs; the IDT leaf is NX supervisor.
///
/// SAFETY: VMX-root; `pgd` is a guest-physical PGD the EPT already maps.
/// KANI-TARGET: guest-UEFI fatal-class PT walk dump (outside Proven Core).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn dump_linux_pt_walk_nowait(tag: &str, linear: u64, pgd: u64) {
    serial::write_str_nowait("boot: guest-UEFI linux pt walk ");
    serial::write_str_nowait(tag);
    serial::write_str_nowait(" va=0x");
    write_hex_nowait(linear);
    serial::write_str_nowait(" pgd=0x");
    write_hex_nowait(pgd);
    let mut table = pgd & !0xfff;
    let shifts = [39u64, 30, 21, 12];
    let names = ["pml4e", "pdpte", "pde", "pte"];
    for (i, &sh) in shifts.iter().enumerate() {
        serial::write_str_nowait(" ");
        serial::write_str_nowait(names[i]);
        serial::write_str_nowait("=0x");
        let slot = table.wrapping_add(8 * ((linear >> sh) & 0x1ff));
        let Some(e) = read_guest_pte(slot) else {
            serial::write_str_nowait("unmapped:");
            write_hex_nowait(slot);
            break;
        };
        write_hex_nowait(e);
        if e & 1 == 0 {
            break;
        }
        if i >= 1 && (e & (1 << 7)) != 0 {
            break;
        }
        table = e & 0x000f_ffff_ffff_f000;
    }
    serial::write_byte_nowait(b'\n');
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_linux_hw_exception(vec: u8, deliver_code: bool) -> bool {
    if guest_uefi_linux_fatal_class_exc_stops(vec) {
        // Nested 8f62fea: re-inject #DF → triple fault. Dump and stop.
        // Nested 659bb41: LSTAR live; #DF is IDT[#PF] under the user CR3.
        let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
        let rsp = ops::vmread(GUEST_RSP).unwrap_or(0);
        let cr2 = cpu::read_cr2();
        let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0);
        let idtr = ops::vmread(GUEST_IDTR_BASE).unwrap_or(0);
        serial::write_str_nowait("boot: guest-UEFI linux fatal-class exc vec=0x");
        write_hex_nowait(u64::from(vec));
        serial::write_str_nowait(" err=0x");
        write_hex_nowait(ops::vmread(VM_EXIT_INTR_ERROR_CODE).unwrap_or(0));
        serial::write_str_nowait(" rip=0x");
        write_hex_nowait(rip);
        serial::write_str_nowait(" rsp=0x");
        write_hex_nowait(rsp);
        serial::write_str_nowait(" cr2=0x");
        write_hex_nowait(cr2);
        serial::write_str_nowait(" cr3=0x");
        write_hex_nowait(cr3);
        serial::write_str_nowait(" idtr=0x");
        write_hex_nowait(idtr);
        serial::write_str_nowait(" cs=0x");
        write_hex_nowait(ops::vmread(GUEST_CS_SELECTOR).unwrap_or(0));
        serial::write_str_nowait(" ss=0x");
        write_hex_nowait(ops::vmread(GUEST_SS_SELECTOR).unwrap_or(0));
        serial::write_str_nowait(" rflags=0x");
        write_hex_nowait(ops::vmread(GUEST_RFLAGS).unwrap_or(0));
        serial::write_str_nowait(" cr4=0x");
        write_hex_nowait(ops::vmread(GUEST_CR4).unwrap_or(0));
        serial::write_str_nowait(" idtv=0x");
        write_hex_nowait(ops::vmread(IDT_VECTORING_INFO).unwrap_or(0));
        serial::write_str_nowait(" idtverr=0x");
        write_hex_nowait(ops::vmread(IDT_VECTORING_ERROR_CODE).unwrap_or(0));
        // SAFETY: STAR/LSTAR/SFMASK/KERNEL_GS_BASE are the syscall-path
        // allow-list; Linux programs them via WRMSR HostPassthrough so host
        // RDMSR is the guest's live value. Nested 8f62fea #DF dump.
        // KANI-TARGET: guest-UEFI fatal-class syscall MSR dump (outside Proven Core).
        serial::write_str_nowait(" lstar=0x");
        write_hex_nowait(cpu::rdmsr(msr_firewall::MSR_LSTAR));
        serial::write_str_nowait(" star=0x");
        write_hex_nowait(cpu::rdmsr(msr_firewall::MSR_STAR));
        serial::write_str_nowait(" sfmask=0x");
        write_hex_nowait(cpu::rdmsr(msr_firewall::MSR_SFMASK));
        serial::write_str_nowait(" gsbase=0x");
        write_hex_nowait(cpu::rdmsr(msr_firewall::MSR_KERNEL_GS_BASE));
        // After `sync_guest_efer_lma` (every VM-exit). Nested `2bebea7` stripped
        // NXE on userspace RIP; post-hold dump must still show NXE.
        serial::write_str_nowait(" efer=0x");
        write_hex_nowait(ops::vmread(GUEST_IA32_EFER).unwrap_or(0));
        serial::write_byte_nowait(b'\n');
        // Walk only. Do not clone CEA into the user PGD (ADR-016).
        let kpgd = guest_uefi_pti_kernel_pgd_gpa(cr3);
        dump_linux_pt_walk_nowait("user-cr2", cr2, cr3);
        dump_linux_pt_walk_nowait("user-idtr", idtr, cr3);
        dump_linux_pt_walk_nowait("user-rip", rip, cr3);
        dump_linux_pt_walk_nowait("user-rsp", rsp, cr3);
        dump_linux_pt_walk_nowait("kern-cr2", cr2, kpgd);
        dump_linux_pt_walk_nowait("kern-idtr", idtr, kpgd);
        serial::write_line_nowait(
            "boot: guest-UEFI linux fatal-class stop (not inject; not ISO-INSTALL-OK)",
        );
        return false;
    }
    LINUX_EXC_INJECT.store(true, Ordering::Release);
    let mut bmp = guest_uefi_linux_exception_bitmap();
    if vec < 32 {
        bmp &= !(1u32 << vec);
    }
    let _ = ops::vmwrite(EXCEPTION_BITMAP, u64::from(bmp));
    if deliver_code {
        let err = ops::vmread(VM_EXIT_INTR_ERROR_CODE).unwrap_or(0);
        let _ = ops::vmwrite(VM_ENTRY_EXCEPTION_ERROR_CODE, err);
    }
    let _ = ops::vmwrite(
        VM_ENTRY_INTERRUPTION_INFO,
        u64::from(guest_uefi_hw_exception_entry_info(vec, deliver_code)),
    );
    let n = PF_LINUX_DELIVER.fetch_add(1, Ordering::AcqRel);
    if n == 0
        && guest_uefi_linux_earlycon_share_on_linux_deliver(
            true,
            crate::devices::ide_cdrom::product_iso_window_armed(),
        )
    {
        // linux earlycon share TX ring: HV ticks / scan bump enqueue so they
        // do not wait THR_WAIT_SPINS while guest printk is live.
        serial::set_linux_earlycon_share(true);
    }
    let linux_iso = guest_uefi_linux_earlycon_share_on_linux_deliver(
        true,
        crate::devices::ide_cdrom::product_iso_window_armed(),
    );
    if n < 4 && !linux_iso {
        // linux earlycon skip exc deliver (same hush as skip #PF dump).
        serial::write_str("boot: guest-UEFI linux exc deliver n=");
        write_dec(u64::from(n) + 1);
        serial::write_str(" vec=0x");
        write_hex(u64::from(vec));
        serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
    }
    true
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_exception_nmi(intr: u64, rip: u64, linear: u64, qual: u64) -> bool {
    let valid = (intr & (1u64 << 31)) != 0;
    let vec = (intr & 0xff) as u8;
    if valid && vec == 6 {
        if guest_uefi_pf_should_deliver_to_guest(rip) {
            return handle_linux_hw_exception(6, false);
        }
        return handle_ud(rip, linear);
    }
    if valid && vec == 13 && guest_uefi_pf_should_deliver_to_guest(rip) {
        return handle_linux_hw_exception(13, true);
    }
    if valid && vec == 14 {
        return handle_pf(rip, linear, qual);
    }
    let linux = guest_uefi_linux_guest_active(
        serial::linux_earlycon_share(),
        guest_uefi_pf_should_deliver_to_guest(rip),
        PF_LINUX_DELIVER.load(Ordering::Acquire) != 0,
    );
    if valid && guest_uefi_linux_nmi_should_inject(linux, vec) {
        return handle_linux_nmi();
    }
    if valid && linux {
        // #DE/#AC/#XF inject (iron 1a2544d must not silent-stop after initrd).
        // #DF/#TS/#NP/#SS stop: nested 8f62fea re-inject #DF → triple fault.
        return handle_linux_hw_exception(vec, guest_uefi_linux_exc_error_code(vec));
    }
    let err = ops::vmread(VM_EXIT_INTR_ERROR_CODE).unwrap_or(0);
    let cs = ops::vmread(GUEST_CS_SELECTOR).unwrap_or(0);
    let cr0 = ops::vmread(GUEST_CR0).unwrap_or(0);
    serial::write_str("boot: guest-UEFI exception intr=0x");
    write_hex(intr);
    serial::write_str(" err=0x");
    write_hex(err);
    serial::write_str(" cs=0x");
    write_hex(cs);
    serial::write_str(" cr0=0x");
    write_hex(cr0);
    serial::write_str(" linear=0x");
    write_hex(linear);
    serial::write_str(" insn=");
    dump_low_ram_insn(linear);
    serial::write_byte(b'\n');
    false
}

/// Iron `101b8ec`: two 4G rebuilds at MEMFD then `fail=present` `pde=0x30646870`.
/// Build at [`GUEST_UEFI_HV_PML4`] (`0x400000`), always (`force`).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_uefi_rebuild_sec_identity(
    ram_hpa: u64,
    force: bool,
) -> Result<crate::vmx::guest_pt::IdentityMapKind, crate::vmx::guest_pt::IdentityMapError> {
    if !force && SEC_IDENTITY_REBUILT.swap(true, Ordering::AcqRel) {
        return Err(crate::vmx::guest_pt::IdentityMapError::AlreadyPresent);
    }
    SEC_IDENTITY_REBUILT.store(true, Ordering::Release);
    crate::vmx::guest_pt::build_identity_4g(
        ram_hpa,
        GUEST_UEFI_LOW_RAM_BYTES,
        guest_uefi_pf_sec_cr3(),
    )?;
    Ok(crate::vmx::guest_pt::IdentityMapKind::Rebuild4G)
}

/// Split PDPT[0] 1GiB back to RAM-only 2MiB (iron `19b0c11` RIP `0x27e22d5`).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_uefi_split_gpa0_1m_mtrr(walk: u64, ram_hpa: u64) -> bool {
    if ram_hpa == 0
        || !guest_uefi_gpa0_split_now(
            guest_uefi_phys_width(),
            guest_uefi_host_hypervisor_present(),
        )
    {
        return false;
    }
    let r = crate::vmx::guest_pt::identity_split_gpa0_fixed_mtrr(
        walk,
        ram_hpa,
        GUEST_UEFI_LOW_RAM_BYTES,
    );
    matches!(r, Ok(crate::vmx::guest_pt::IdentityMapKind::Split4K))
}

/// Split PDPT[0] 1GiB back to RAM-only 2MiB (iron `19b0c11` RIP `0x27e22d5`).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn guest_uefi_split_low_ram_1g(walk: u64, ram_hpa: u64) {
    if !ovmf_should_split_low_ram_1g(
        RAYNU_F_MODE.load(Ordering::Acquire),
        RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire),
        crate::devices::guest_hyperv::enabled(),
    ) {
        return;
    }
    if ram_hpa == 0 {
        return;
    }
    let r = crate::vmx::guest_pt::identity_map_mmio_2m(
        walk,
        GUEST_UEFI_IRON_PF_HEAP_WR_CR2,
        ram_hpa,
        GUEST_UEFI_LOW_RAM_BYTES,
    );
    let g0 = guest_uefi_split_gpa0_1m_mtrr(walk, ram_hpa);
    if matches!(r, Ok(crate::vmx::guest_pt::IdentityMapKind::Mmio2M)) {
        let _ = ops::vmwrite(GUEST_CR3, walk);
        if !PDPT0_SPLIT_PRINTED.swap(true, Ordering::AcqRel) {
            serial::write_line("boot: guest-UEFI #PF identity SPLIT PDPT0");
        }
    }
    if g0 && !GPA0_SPLIT_PRINTED.swap(true, Ordering::AcqRel) {
        let _ = ops::vmwrite(GUEST_CR3, walk);
        serial::write_line("boot: guest-UEFI identity SPLIT4K GPA0 1MiB MTRR");
    }
}

/// Inject the named post-WFE+state4 NULL-event `#PF` into firmware.
/// Drop bitmap bit 14 so the inject does not re-exit. Park PIC/LAPIC
/// via `PF_LINUX_CR2` only (do not set linux guest-active). Not
/// `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn deliver_firmware_wfe_event_pf(cr2: u64, err: u64, rip: u64) -> bool {
    // SAFETY: VMX-root; cr2 is the guest #PF linear (canonical -0x48).
    // KANI-TARGET: firmware WFE event #PF inject (outside Proven Core).
    cpu::write_cr2(cr2);
    PF_LINUX_CR2.store(cr2, Ordering::Release);
    let bmp = ops::vmread(EXCEPTION_BITMAP).unwrap_or(0);
    let _ = ops::vmwrite(EXCEPTION_BITMAP, bmp & !GUEST_UEFI_EXC_BITMAP_PF);
    let _ = ops::vmwrite(VM_ENTRY_EXCEPTION_ERROR_CODE, err);
    let _ = ops::vmwrite(
        VM_ENTRY_INTERRUPTION_INFO,
        u64::from(guest_uefi_linux_pf_entry_info()),
    );
    if FIRMWARE_WFE_EVENT_PF
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        serial::write_str(GUEST_UEFI_WFE_EVENT_PF_PREFIX);
        write_hex(cr2);
        serial::write_str(" rip=0x");
        write_hex(rip);
        serial::write_str(" r14=0x");
        write_hex(*fgpr(13));
        serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
    }
    true
}
