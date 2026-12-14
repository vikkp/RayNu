#[allow(unused_imports)]
use super::*;

/// Iron `957e0ad`: CR3 `0x7fa01000` is report-RAM; 32 MiB `identity_walk_*`
/// printed `pml4e=0`. Peek through mapped HPA (same as insn dump).
#[cfg(target_os = "uefi")]
pub(super) unsafe fn dump_walk_pml4e(cr3: u64, gva: u64) -> u64 {
    guest_uefi_pt_walk_pml4e(|g| unsafe { peek_low_u64(g) }, cr3, gva)
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn dump_walk_pdpte(cr3: u64, gva: u64) -> u64 {
    guest_uefi_pt_walk_pdpte(|g| unsafe { peek_low_u64(g) }, cr3, gva)
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn dump_walk_pde(cr3: u64, gva: u64) -> u64 {
    guest_uefi_pt_walk_pde(|g| unsafe { peek_low_u64(g) }, cr3, gva)
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn dump_walk_pte(cr3: u64, gva: u64) -> u64 {
    guest_uefi_pt_walk_pte(|g| unsafe { peek_low_u64(g) }, cr3, gva)
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn dump_assert_deadloop_once(linear: u64) {
    if ASSERT_DEADLOOP_DUMP.fetch_add(1, Ordering::AcqRel) != 0 {
        return;
    }
    let ar = ops::vmread(GUEST_CS_ACCESS_RIGHTS).unwrap_or(0);
    let long = (ar & (1 << 13)) != 0;
    let rbp = SAVED_RBP;
    let rsp = ops::vmread(GUEST_RSP).unwrap_or(0);
    let ret_at = assert_deadloop_return_gpa(rbp, long);
    let mut slot = [0u8; 16];
    let n = read_low_ram_insn(ret_at, &mut slot);
    let ret = if long && n >= 8 {
        let mut le = [0u8; 8];
        le.copy_from_slice(&slot[..8]);
        u64::from_le_bytes(le)
    } else if !long && n >= 4 {
        u64::from(u32::from_le_bytes([slot[0], slot[1], slot[2], slot[3]]))
    } else {
        0
    };
    serial::write_str("boot: guest-UEFI ASSERT CpuDeadLoop noskip rbp=0x");
    write_hex(rbp);
    serial::write_str(" rsp=0x");
    write_hex(rsp);
    serial::write_str(" ret=0x");
    write_hex(ret);
    let prev_rbp = peek_low_u64(rbp);
    let site = assert_deadloop_return_gpa(prev_rbp, long);
    serial::write_str(" site=0x");
    write_hex(site);
    serial::write_str(" insn=");
    dump_low_ram_insn(linear);
    serial::write_str(" caller=");
    dump_low_ram_insn(ret);
    {
        let mut call = [0u8; 16];
        let nc = read_low_ram_insn(ret.wrapping_sub(5), &mut call);
        if nc >= 5 && call[0] == 0xE8 {
            let rel = i32::from_le_bytes([call[1], call[2], call[3], call[4]]);
            let tgt = ret.wrapping_add(rel as u64);
            serial::write_str(" calltgt=0x");
            write_hex(tgt);
            serial::write_str(" tgthex=");
            dump_low_ram_hex(tgt, 16);
        }
    }
    serial::write_str(" retcmp=");
    dump_low_ram_hex(
        guest_uefi_assert_retcmp_gpa(ret),
        GUEST_UEFI_ASSERT_PREHEX_BYTES,
    );
    serial::write_str(" retpre=");
    dump_low_ram_hex(
        ret.wrapping_sub(GUEST_UEFI_ASSERT_PREHEX_BYTES as u64),
        GUEST_UEFI_ASSERT_PREHEX_BYTES,
    );
    {
        let mut mov = [0u8; 16];
        let nm = read_low_ram_insn(ret.wrapping_sub(16), &mut mov);
        if nm >= 9 && mov[0] == 0x66 && mov[1] == 0xC7 && mov[2] == 0x05 {
            let disp = u32::from_le_bytes([mov[3], mov[4], mov[5], mov[6]]);
            serial::write_str(" g16=");
            dump_low_ram_hex(guest_uefi_assert_retpre_word_gpa(ret, disp), 2);
        }
    }
    serial::write_str(" rbx=0x");
    write_hex(SAVED_RBX);
    serial::write_str(" rsi=0x");
    write_hex(SAVED_RSI);
    serial::write_str(" rdi=0x");
    write_hex(SAVED_RDI);
    serial::write_str(" siteinsn=");
    dump_low_ram_insn(site);
    serial::write_str(" rcx=0x");
    write_hex(SAVED_RCX);
    serial::write_str(" rdx=0x");
    write_hex(SAVED_RDX);
    serial::write_str(" r8=0x");
    write_hex(SAVED_R8);
    serial::write_str(" r9=0x");
    write_hex(SAVED_R9);
    serial::write_str(" file=");
    dump_low_ram_cstr(SAVED_RCX);
    serial::write_str(" desc=");
    dump_low_ram_cstr(SAVED_R8);
    serial::write_str(" site0=");
    dump_low_ram_cstr(peek_low_u64(site));
    serial::write_str(" site1=");
    dump_low_ram_cstr(peek_low_u64(site.wrapping_add(8)));
    let caller_rip = peek_low_u64(site);
    serial::write_str(" callerrip=0x");
    write_hex(caller_rip);
    serial::write_str(" prehex=");
    dump_low_ram_hex(
        guest_uefi_assert_prehex_gpa(caller_rip),
        GUEST_UEFI_ASSERT_PREHEX_BYTES,
    );
    serial::write_str(" rax=0x");
    write_hex(SAVED_RAX);
    serial::write_str(" callercode=");
    dump_low_ram_insn(caller_rip.wrapping_sub(16));
    serial::write_byte(b' ');
    dump_low_ram_insn(caller_rip);
    let home0 = peek_low_u64(prev_rbp.wrapping_add(0x10));
    let home1 = peek_low_u64(prev_rbp.wrapping_add(0x18));
    let home2 = peek_low_u64(prev_rbp.wrapping_add(0x20));
    serial::write_str(" home0=0x");
    write_hex(home0);
    serial::write_str(" home1=0x");
    write_hex(home1);
    serial::write_str(" home2=0x");
    write_hex(home2);
    serial::write_str(" file1=");
    dump_low_ram_cstr(home1);
    serial::write_str(" file2=");
    dump_low_ram_cstr(home0);
    serial::write_str(" desc2=");
    dump_low_ram_cstr(home2);
    serial::write_str(" arg0=");
    dump_low_ram_cstr(home0);
    serial::write_str(" arg2=");
    dump_low_ram_cstr(home2);
    serial::write_str(" arg0hex=");
    dump_low_ram_hex(home0, 24);
    serial::write_str(" arg1hex=");
    dump_low_ram_hex(home1, 24);
    serial::write_str(" arg2hex=");
    dump_low_ram_hex(home2, 24);
    serial::write_str(" rcxhex=");
    dump_low_ram_hex(SAVED_RCX, 24);
    serial::write_str(" r8hex=");
    dump_low_ram_hex(SAVED_R8, 24);
    let loc0 = peek_low_u64(prev_rbp.wrapping_sub(0x08));
    let loc1 = peek_low_u64(prev_rbp.wrapping_sub(0x10));
    let loc2 = peek_low_u64(prev_rbp.wrapping_sub(0x18));
    serial::write_str(" loc0=0x");
    write_hex(loc0);
    serial::write_str(" loc1=0x");
    write_hex(loc1);
    serial::write_str(" loc2=0x");
    write_hex(loc2);
    serial::write_str(" loc1s=");
    dump_low_ram_cstr(loc1);
    serial::write_str(" loc2s=");
    dump_low_ram_cstr(loc2);
    serial::write_str(" imgbase=0x");
    write_hex(peek_low_u64(loc2.wrapping_add(GUEST_UEFI_LDRI_IMAGEBASE_OFF)));
    serial::write_str(" imgsize=0x");
    write_hex(peek_low_u64(loc2.wrapping_add(GUEST_UEFI_LDRI_IMAGESIZE_OFF)));
    serial::write_str(" imgtype=0x");
    write_hex(peek_low_u64(loc2.wrapping_add(GUEST_UEFI_LDRI_TYPE_OFF)));
    serial::write_str(" imgentry=0x");
    write_hex(peek_low_u64(loc2.wrapping_add(GUEST_UEFI_LDRI_ENTRY_OFF)));
    serial::write_str(" lastmsr=0x");
    write_hex(u64::from(LAST_GUEST_MSR.load(Ordering::Acquire)));
    serial::write_str(" efer=0x");
    write_hex(LAST_EFER.load(Ordering::Acquire));
    serial::write_str(" cr0=0x");
    write_hex(ops::vmread(GUEST_CR0).unwrap_or(0));
    serial::write_str(" pg=");
    write_dec(guest_uefi_cr0_is_paging(ops::vmread(GUEST_CR0).unwrap_or(0)) as u64);
    serial::write_str(" csl=");
    write_dec(guest_uefi_cs_ar_is_long(ops::vmread(GUEST_CS_ACCESS_RIGHTS).unwrap_or(0)) as u64);
    serial::write_str(" filep=");
    dump_low_ram_cstr(peek_low_u64(SAVED_RCX));
    serial::write_str(" home1p=");
    dump_low_ram_cstr(peek_low_u64(home1));
    serial::write_str(" rax=0x");
    write_hex(SAVED_RAX);
    serial::write_str(" cr4=0x");
    write_hex(ops::vmread(GUEST_CR4).unwrap_or(0));
    serial::write_str(" mtrrdef=0x");
    write_hex(guest_uefi_mtrr_read(0x2FF).unwrap_or(0));
    serial::write_str(" mtrr0=0x");
    write_hex(guest_uefi_mtrr_read(0x200).unwrap_or(0));
    serial::write_str(" mtrr1=0x");
    write_hex(guest_uefi_mtrr_read(0x201).unwrap_or(0));
    serial::write_str(" mtrrv=");
    write_dec(u64::from(guest_uefi_mtrr_valid_var_pairs()));
    serial::write_str(" mtrr259=0x");
    write_hex(guest_uefi_mtrr_read(0x259).unwrap_or(0));
    serial::write_str(" mtrr268=0x");
    write_hex(guest_uefi_mtrr_read(0x268).unwrap_or(0));
    {
        let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0);
        let walk = if cr3 == 0 {
            crate::vmx::guest_pt::IDENTITY_HV_PML4
        } else {
            cr3
        };
        serial::write_str(" cr3=0x");
        write_hex(cr3);
        serial::write_str(" pml4e=0x");
        write_hex(dump_walk_pml4e(walk, 0));
        serial::write_str(" pml4e1=0x");
        write_hex(dump_walk_pml4e(
            walk,
            crate::vmx::guest_pt::IDENTITY_PML4E1_GVA,
        ));
        serial::write_str(" pdpte0=0x");
        write_hex(dump_walk_pdpte(walk, 0));
        serial::write_str(" pde0=0x");
        write_hex(dump_walk_pde(walk, 0));
        serial::write_str(" pte0=0x");
        write_hex(dump_walk_pte(walk, 0));
        serial::write_str(" pte1m=0x");
        write_hex(dump_walk_pte(
            walk,
            crate::vmx::guest_pt::IDENTITY_FIXED_MTRR_1M,
        ));
        serial::write_str(" pte_a0000=0x");
        write_hex(dump_walk_pte(
            walk,
            crate::vmx::guest_pt::IDENTITY_VGA_A0000,
        ));
        serial::write_str(" pte_c0000=0x");
        write_hex(dump_walk_pte(
            walk,
            crate::vmx::guest_pt::IDENTITY_VGA_C0000,
        ));
        serial::write_str(" pde20=0x");
        write_hex(dump_walk_pde(walk, GUEST_UEFI_LOW_RAM_BYTES));
        serial::write_str(" pde40=0x");
        write_hex(dump_walk_pde(walk, crate::vmx::guest_pt::IDENTITY_WB_64M));
        serial::write_str(" pde6e=0x");
        write_hex(dump_walk_pde(
            walk,
            crate::vmx::guest_pt::IDENTITY_CPU_DXE_IMG,
        ));
        serial::write_str(" pde4000=0x");
        write_hex(dump_walk_pde(walk, crate::vmx::guest_pt::IDENTITY_WB_1G));
        serial::write_str(" pdpte1=0x");
        write_hex(dump_walk_pdpte(walk, crate::vmx::guest_pt::IDENTITY_WB_1G));
        serial::write_str(" pdpte2=0x");
        write_hex(dump_walk_pdpte(
            walk,
            crate::vmx::guest_pt::IDENTITY_MTRR_UC_FLOOR,
        ));
        serial::write_str(" pde8000=0x");
        write_hex(dump_walk_pde(
            walk,
            crate::vmx::guest_pt::IDENTITY_MTRR_UC_FLOOR,
        ));
        serial::write_str(" pdefee=0x");
        write_hex(dump_walk_pde(walk, crate::vmx::guest_pt::IDENTITY_XAPIC_GPA));
        serial::write_str(" pdeffc=0x");
        write_hex(dump_walk_pde(
            walk,
            crate::vmx::guest_pt::IDENTITY_FLASH_FLOOR,
        ));
        serial::write_str(" pdpte3=0x");
        write_hex(dump_walk_pdpte(
            walk,
            crate::vmx::guest_pt::IDENTITY_MTRR_UC_3G,
        ));
        serial::write_str(" pat=0x");
        write_hex(ops::vmread(GUEST_IA32_PAT).unwrap_or(0));
        serial::write_str(" entry=0x");
        write_hex(ops::vmread(VM_ENTRY_CONTROLS).unwrap_or(0));
    }
    serial::write_str(" maxpa=");
    write_dec(u64::from(guest_uefi_phys_width()));
    let mut sig = [0u8; 16];
    let nsig = read_low_ram_insn(SAVED_R8, &mut sig);
    serial::write_str(" pcdsig=");
    write_dec(guest_uefi_is_pcd_database_sig(&sig[..nsig]) as u64);
    serial::write_str(" s0=");
    dump_low_ram_ascii(peek_low_u64(SAVED_RCX), 32);
    serial::write_str(" s1=");
    dump_low_ram_ascii(peek_low_u64(SAVED_RCX.wrapping_add(8)), 32);
    serial::write_str(" s2=");
    dump_low_ram_ascii(peek_low_u64(home1), 32);
    serial::write_str(" filehex=");
    dump_low_ram_hex(peek_low_u64(SAVED_RCX), 32);
    serial::write_str(" flushjnz=");
    write_dec(u64::from(guest_uefi_count_cpu_flush_jnz_mapped()));
    serial::write_str(" e820=");
    write_dec(crate::devices::guest_platform::fwcfg_e820_served() as u64);
    serial::write_str(" fwdir=");
    write_dec(crate::devices::guest_platform::fwcfg_file_dir_served() as u64);
    serial::write_str(" pei_did=");
    write_dec(crate::devices::guest_virtio_blk::pei_host_bridge_did() as u64);
    serial::write_byte(b'\n');
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn skip_preempt_deadloop(linear: u64, rip: u64) -> bool {
    let mut buf = [0u8; 16];
    // High-half Linux RIP is not identity (nested f1afc27 delay_loop).
    // Walk guest CR3 the same as the tick insn dump.
    let n = copy_guest_linear_bytes(linear, &mut buf);
    if n == 0 {
        return false;
    }
    if preempt_deadloop_is_assert_epilogue(&buf[..n]) {
        dump_assert_deadloop_once(linear);
        return false;
    }
    // Iron d0e44d4: skip-12 of endbr64+cmp [rip],4 is a no-op
    // (falls into mov rax,3). The gState=4 poke is a foreign-firmware state
    // mutation — disabled per ADR-016 (it fed the 9474ab6 NULL-event #PF).
    if !RAYNU_F_NO_FW_STATE_MUTATION {
        let _ = try_firmware_wfe_state4_poke(rip, &buf[..n]);
    }
    let len = u64::from(preempt_deadloop_skip_len(&buf[..n]));
    if len == 0 {
        return false;
    }
    // Inner skip-5 lands on `3: dec %rax; jnz 1b`. RAX=1 → 3: becomes 0
    // and falls through to ret. Skip-10 already lands on ret.
    if preempt_deadloop_delay_loop_sets_rax_one(&buf[..n]) {
        SAVED_RAX = 1;
        if LINUX_DELAY_LOOP_SKIP
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            serial::write_line(
                "boot: guest-UEFI linux delay_loop skip (Stage 46; not ISO-INSTALL-OK)",
            );
        }
    }
    ops::vmwrite(GUEST_RIP, rip.wrapping_add(len)).is_ok()
}

/// Host-store 4 at the RIP-relative `cmp [rip],4` dest after WFE.
/// Do not skip RIP. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn try_firmware_wfe_state4_poke(rip: u64, bytes: &[u8]) -> bool {
    let Some(dest) = guest_uefi_firmware_wfe_state4_dest(rip, bytes) else {
        return false;
    };
    if !guest_uefi_firmware_wfe_state4_poke(
        crate::devices::ide_cdrom::product_iso_window_armed(),
        guest_uefi_product_iso_pci_ready(
            crate::devices::ide_cdrom::pci_enumerated(),
            crate::devices::guest_virtio_blk::pci_enumerated(),
        ),
        crate::devices::ide_cdrom::ata_io_accesses(),
        FIRMWARE_WFE_RETURN.load(Ordering::Acquire),
        FIRMWARE_WFE_STATE4.load(Ordering::Acquire),
        dest,
    ) {
        return false;
    }
    if FIRMWARE_WFE_STATE4
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    if !poke_guest_u64(dest, GUEST_UEFI_WFE_STATE4_VAL) {
        FIRMWARE_WFE_STATE4.store(false, Ordering::Release);
        return false;
    }
    serial::write_str(GUEST_UEFI_WFE_STATE4_POKE_PREFIX);
    write_hex(dest);
    serial::write_str(" rip=0x");
    write_hex(rip);
    serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
    true
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn dump_low_ram_insn(linear: u64) {
    let mut buf = [0u8; 16];
    let n = copy_guest_linear_bytes(linear, &mut buf);
    for i in 0..n {
        write_hex2(buf[i]);
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn dump_low_ram_cstr(linear: u64) {
    if linear == 0 {
        serial::write_byte(b'-');
        return;
    }
    let mut buf = [0u8; 48];
    let n = copy_guest_identity_bytes(linear, &mut buf);
    if n == 0 || buf[0] < 0x20 || buf[0] > 0x7e {
        serial::write_byte(b'-');
        return;
    }
    for &b in buf[..n].iter() {
        if b == 0 {
            break;
        }
        if b >= 0x20 && b <= 0x7e {
            serial::write_byte(b);
        } else {
            break;
        }
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn dump_low_ram_ascii(linear: u64, nmax: usize) {
    if linear == 0 {
        serial::write_byte(b'-');
        return;
    }
    let mut buf = [0u8; 32];
    let n = nmax.min(32);
    let got = copy_guest_identity_bytes(linear, &mut buf[..n]);
    if got == 0 {
        serial::write_byte(b'-');
        return;
    }
    for &b in buf[..got].iter() {
        if b >= 0x20 && b <= 0x7e {
            serial::write_byte(b);
        } else {
            serial::write_byte(b'.');
        }
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn dump_low_ram_hex(linear: u64, nmax: usize) {
    if linear == 0 {
        serial::write_byte(b'-');
        return;
    }
    let mut buf = [0u8; 32];
    let n = nmax.min(32);
    let got = copy_guest_identity_bytes(linear, &mut buf[..n]);
    if got == 0 {
        serial::write_byte(b'-');
        return;
    }
    for &b in buf[..got].iter() {
        write_hex2(b);
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn write_hex2(b: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    serial::write_byte(HEX[(b >> 4) as usize]);
    serial::write_byte(HEX[(b & 0xf) as usize]);
}
