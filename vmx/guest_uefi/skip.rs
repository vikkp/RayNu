#[allow(unused_imports)]
use super::*;

#[cfg(target_os = "uefi")]
pub(super) unsafe fn skip_insn() -> bool {
    let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
    let vmcs = ops::vmread(VM_EXIT_INSTRUCTION_LEN).unwrap_or(0);
    // Prefer VMCS 1-15, then this-exit MMIO scratch (zeroed at vmexit so
    // CPUID/HLT/INVLPG cannot consume a prior BAR length). High-half
    // virtio MMIO still skips via that scratch when copy_mmio_insn ran.
    let mut len = guest_uefi_mmio_skip_len(vmcs, MMIO_INSN_LEN.load(Ordering::Relaxed));
    if len == 0 && guest_uefi_pf_should_deliver_to_guest(rip) {
        let mut buf = [0u8; 16];
        let n = copy_guest_linear_bytes(rip, &mut buf);
        len = guest_uefi_linux_fixed_skip_len(&buf[..n]);
    }
    if len == 0 {
        return false;
    }
    ops::vmwrite(GUEST_RIP, rip.wrapping_add(len)).is_ok()
}

/// 2-byte intercept skip: VMCS len, else decode, else high-half +2.
/// CPUID / RDMSR / WRMSR / RDTSC / INVD / WBINVD / PAUSE.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn skip_cpuid_msr() -> bool {
    let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
    let mut skipped = skip_insn();
    if !skipped {
        let extra = guest_uefi_linux_cpuid_msr_skip(rip, 0, &[]);
        if extra != 0 {
            let k = LINUX_SKIP2.fetch_add(1, Ordering::AcqRel);
            if k < 8 {
                serial::write_str("boot: guest-UEFI linux skip-2 n=");
                write_dec(u64::from(k) + 1);
                serial::write_str(" rip=0x");
                write_hex(rip);
                serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
            }
            skipped = ops::vmwrite(GUEST_RIP, rip.wrapping_add(extra)).is_ok();
        }
    }
    let after = ops::vmread(GUEST_RIP).unwrap_or(0);
    let force = guest_uefi_linux_cpuid_force_skip(rip, after);
    if force != 0 {
        let k = LINUX_SKIP2.fetch_add(1, Ordering::AcqRel);
        if k < 8 {
            serial::write_str("boot: guest-UEFI linux skip-2 force n=");
            write_dec(u64::from(k) + 1);
            serial::write_str(" rip=0x");
            write_hex(rip);
            serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
        }
        return ops::vmwrite(GUEST_RIP, rip.wrapping_add(force)).is_ok();
    }
    skipped
}

/// HLT: skip VMCS len, else `F4`, else high-half +1.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn skip_hlt() -> bool {
    if skip_insn() {
        return true;
    }
    let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
    let extra = guest_uefi_linux_hlt_skip(rip, 0, &[]);
    if extra == 0 {
        return false;
    }
    let k = LINUX_SKIP2.fetch_add(1, Ordering::AcqRel);
    if k < 8 {
        serial::write_str("boot: guest-UEFI linux skip-1 n=");
        write_dec(u64::from(k) + 1);
        serial::write_str(" rip=0x");
        write_hex(rip);
        serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
    }
    ops::vmwrite(GUEST_RIP, rip.wrapping_add(extra)).is_ok()
}

/// INVLPG: VMCS len, else decode `0F 01 /7`. Empty fetch does not guess.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn skip_invlpg() -> bool {
    if skip_insn() {
        return true;
    }
    let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
    let k = LINUX_INVLPG_MISS.fetch_add(1, Ordering::AcqRel);
    if k < 8 {
        serial::write_str("boot: guest-UEFI linux invlpg miss n=");
        write_dec(u64::from(k) + 1);
        serial::write_str(" rip=0x");
        write_hex(rip);
        serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
    }
    false
}

/// Fetch MMIO instruction bytes at CS.base+RIP (or RIP in 64-bit CS).
/// If that miss is outside flash but GUEST_RIP is inside, peek RIP.
/// Returns `(fetched_n, effective_len)` where `effective_len` is VMCS 1–15
/// or the length decoded from those bytes when VMCS `insn_len` is 0.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn copy_mmio_insn(buf: &mut [u8]) -> (usize, u64) {
    let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
    let cs_base = ops::vmread(GUEST_CS_BASE).unwrap_or(0);
    let ar = ops::vmread(GUEST_CS_ACCESS_RIGHTS).unwrap_or(0);
    let long64 = guest_uefi_cs_ar_is_long(ar);
    let peek = guest_uefi_mmio_peek_linear(rip, cs_base, long64);
    let mut n = copy_guest_linear_bytes(peek, buf);
    if n == 0 && rip != peek {
        n = copy_guest_linear_bytes(rip, buf);
    }
    let vmcs_len = ops::vmread(VM_EXIT_INSTRUCTION_LEN).unwrap_or(0);
    let effective = crate::devices::guest_virtio_blk::mmio_effective_len(
        &buf[..n],
        vmcs_len,
        long64,
    );
    MMIO_INSN_LEN.store(effective, Ordering::Relaxed);
    (n, effective)
}

/// Save identity dest bytes then latch restore for the next VM-exit.
/// fw_cfg identity overlay. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn save_fwcfg_identity_overlay(dest: u64, nbytes: usize) -> bool {
    if nbytes == 0 || nbytes > GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_CAP as usize {
        return false;
    }
    let hpa = RAM_HPA.load(Ordering::Acquire);
    if hpa == 0 {
        return false;
    }
    // SAFETY: exclusive guest-UEFI 32 MiB RAM slab; firmware is halted in VMX.
    // KANI-TARGET: fw_cfg identity overlay save (outside Proven Core).
    let ram = core::slice::from_raw_parts_mut(hpa as *mut u8, GUEST_UEFI_LOW_RAM_BYTES as usize);
    // SAFETY: exclusive overlay slot; single vCPU; firmware halted in VMX.
    let saved = unsafe { &mut (&mut *FWCFG_OVERLAY_SAVED.p())[..nbytes] };
    if !copy_low_ram_bytes(ram, dest, saved) {
        return false;
    }
    FWCFG_OVERLAY_GPA.store(dest, Ordering::Release);
    FWCFG_OVERLAY_N.store(nbytes as u64, Ordering::Release);
    FWCFG_OVERLAY_PENDING.store(true, Ordering::Release);
    true
}

/// Restore PTEs smashed by a 4-byte QEMU signature overlay.
/// fw_cfg identity overlay. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn restore_fwcfg_identity_overlay() {
    if !FWCFG_OVERLAY_PENDING.swap(false, Ordering::AcqRel) {
        return;
    }
    let dest = FWCFG_OVERLAY_GPA.load(Ordering::Acquire);
    let n = FWCFG_OVERLAY_N.load(Ordering::Acquire) as usize;
    if n == 0 || n > GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_CAP as usize {
        return;
    }
    let hpa = RAM_HPA.load(Ordering::Acquire);
    if hpa == 0 {
        return;
    }
    // SAFETY: exclusive guest-UEFI 32 MiB RAM slab; firmware is halted in VMX.
    // KANI-TARGET: fw_cfg identity overlay restore (outside Proven Core).
    let ram = core::slice::from_raw_parts_mut(hpa as *mut u8, GUEST_UEFI_LOW_RAM_BYTES as usize);
    // SAFETY: exclusive overlay slot; single vCPU; firmware halted in VMX.
    let saved = unsafe { &(&*FWCFG_OVERLAY_SAVED.p())[..n] };
    let _ = guest_uefi_fwcfg_identity_overlay_restore(ram, dest, saved);
    static RESTORED: PerGuest<AtomicBool> = per_guest!(AtomicBool::new(false));
    if !RESTORED.swap(true, Ordering::AcqRel) {
        serial::write_str("boot: guest-UEFI fw_cfg identity overlay restore dest=0x");
        write_hex(dest);
        serial::write_str(" n=");
        write_dec(n as u64);
        serial::write_str(" (not ISO-INSTALL-OK)");
        serial::write_byte(b'\n');
    }
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn store_guest_io(linear: u64, size: u8, val: u64, allow_identity: bool) -> bool {
    if !allow_identity && !guest_uefi_io_string_dest_ok(linear) {
        return false;
    }
    if linear < GUEST_UEFI_LOW_RAM_BYTES {
        let hpa = RAM_HPA.load(Ordering::Acquire);
        if hpa == 0 {
            return false;
        }
        // SAFETY: exclusive guest-UEFI 32 MiB RAM slab; firmware is halted in VMX.
        // KANI-TARGET: string INS store to guest RAM (outside Proven Core).
        let ram = core::slice::from_raw_parts_mut(hpa as *mut u8, GUEST_UEFI_LOW_RAM_BYTES as usize);
        return store_low_ram_at(ram, linear, val, size) == usize::from(size);
    }
    if !guest_uefi_report_ram_should_map(linear) {
        return false;
    }
    // Iron COM2: GRUB `rep insw` into GCD heap never EPT-walks, so an
    // unmapped report-RAM GPA silently dropped ATAPI bytes (EFI stub
    // gzip Z_DATA_ERROR with a full-looking PIO). PUSH/POP / virtqueue
    // share [`report_ram_hpa_lookup_or_map`]. Do not invent HPA (ADR-004).
    let hpa = report_ram_hpa_lookup_or_map(linear);
    if hpa == 0 {
        return false;
    }
    // SAFETY: exclusive 2 MiB report-RAM HPA already mapped for this GPA.
    // KANI-TARGET: string INS store to report-RAM (outside Proven Core).
    let page =
        core::slice::from_raw_parts_mut(hpa as *mut u8, GUEST_UEFI_REPORT_RAM_PAGE as usize);
    store_report_ram_at(page, linear, val, size) == usize::from(size)
}

#[cfg(target_os = "uefi")]
pub(super) unsafe fn load_guest_io(linear: u64, size: u8) -> Option<u64> {
    if linear < GUEST_UEFI_LOW_RAM_BYTES {
        let hpa = RAM_HPA.load(Ordering::Acquire);
        if hpa == 0 {
            return None;
        }
        // SAFETY: exclusive guest-UEFI 32 MiB RAM slab; firmware is halted in VMX.
        // KANI-TARGET: string OUTS load from guest RAM (outside Proven Core).
        let ram = core::slice::from_raw_parts(hpa as *const u8, GUEST_UEFI_LOW_RAM_BYTES as usize);
        return load_low_ram_at(ram, linear, size);
    }
    if !guest_uefi_report_ram_should_map(linear) {
        return None;
    }
    let hpa = report_ram_hpa_lookup_or_map(linear);
    if hpa == 0 {
        return None;
    }
    // SAFETY: exclusive 2 MiB report-RAM HPA already mapped for this GPA.
    // KANI-TARGET: string OUTS load from report-RAM (outside Proven Core).
    let page = core::slice::from_raw_parts(hpa as *const u8, GUEST_UEFI_REPORT_RAM_PAGE as usize);
    load_report_ram_at(page, linear, size)
}

/// The Linux stub called our initrd `LoadFile2` shim. Enter GRUB's function
/// with `this` set to the struct GRUB registered and with boot policy 0.
/// GRUB returns `EFI_NOT_FOUND` or `EFI_INVALID_PARAMETER` otherwise, and the
/// stub prints that as `EFI_LOAD_ERROR`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn redirect_initrd_loadfile(
    st: &mut crate::raynu_f::FirmwareState,
    mem: &impl crate::raynu_f::GuestMem,
    args: &crate::raynu_f::ServiceArgs,
) -> bool {
    let n = RAYNU_F_INITRD_LF_LOGS.fetch_add(1, Ordering::AcqRel);
    let mut path0 = [0u8; 1];
    let _ = mem.read(args.a2, &mut path0);
    let buf = crate::raynu_f::services::stack_arg(mem, args.rsp, 5).unwrap_or(0);
    let mut sz = 0u64;
    if args.a4 != 0 {
        let mut raw = [0u8; 8];
        if mem.read(args.a4, &mut raw) == 8 {
            sz = u64::from_le_bytes(raw);
        }
    }
    if n < 4 {
        serial::write_str("boot: RayNu-F initrd LoadFile policy=");
        write_dec(args.a3);
        serial::write_str(" path0=");
        write_hex2(path0[0]);
        serial::write_str(" buf=0x");
        write_hex(buf);
        serial::write_str(" sz=");
        write_dec(sz);
        serial::write_str(" fn=0x");
        write_hex(st.initrd_lf2_fn);
        serial::write_line(" (not ISO-INSTALL-OK)");
    }
    if st.initrd_lf2_fn == 0 {
        SAVED_RAX = crate::raynu_f::services::EFI_NOT_FOUND;
        return false;
    }
    // `826ca6e9`: the stub already passed the real length (34338680) and
    // raising `*BufferSize` still came back `EFI_LOAD_ERROR` with no disk
    // error. Copy that ext4 file into the stub's buffer and return success.
    if buf != 0 && sz != 0 {
        serial::write_str("boot: RayNu-F initrd ext4 want=");
        write_dec(sz);
        serial::write_line(" (not ISO-INSTALL-OK)");
        match try_copy_ext4_initrd(st, mem, buf, sz) {
            Ok(file) => {
                if args.a4 != 0 {
                    let _ = mem.write(args.a4, &file.bytes.to_le_bytes());
                }
                SAVED_RAX = crate::raynu_f::services::EFI_SUCCESS;
                serial::write_str("boot: RayNu-F initrd ext4 bytes=");
                write_dec(file.bytes);
                serial::write_str(" name=");
                for &b in &file.name[..file.name_len] {
                    serial::write_byte(b);
                }
                serial::write_line(" (not ISO-INSTALL-OK)");
                return false;
            }
            Err(miss) => {
                serial::write_str("boot: RayNu-F initrd ext4 miss ");
                serial::write_str(miss.why);
                serial::write_str(" saw=");
                write_dec(miss.saw_bytes);
                if miss.saw_name_len > 0 {
                    serial::write_str(" name=");
                    let n = miss.saw_name_len.min(miss.saw_name.len());
                    for &b in &miss.saw_name[..n] {
                        serial::write_byte(b);
                    }
                }
                serial::write_line(" (not ISO-INSTALL-OK)");
            }
        }
    }
    let path = if path0[0] == crate::raynu_f::protocol::DP_TYPE_END {
        args.a2
    } else {
        let end = crate::raynu_f::tables::initrd_loadfile_end_gpa(st.system_table);
        if end == 0 { args.a2 } else { end }
    };
    SAVED_RCX = st.initrd_lf2_this;
    SAVED_RDX = path;
    SAVED_R8 = 0;
    ops::vmwrite(GUEST_RIP, st.initrd_lf2_fn).is_ok()
}

/// Copy the initrd GRUB sized into `buf`. The length is the stub's
/// `*BufferSize` from the query that already returned `EFI_BUFFER_TOO_SMALL`.
#[cfg(target_os = "uefi")]
pub(super) fn try_copy_ext4_initrd(
    st: &crate::raynu_f::FirmwareState,
    mem: &impl crate::raynu_f::GuestMem,
    buf: u64,
    want: u64,
) -> Result<crate::raynu_f::ext4::InitrdFile, crate::raynu_f::ext4::InitrdMiss> {
    let Some(read) = st.read_blocks else {
        return Err(crate::raynu_f::ext4::InitrdMiss {
            saw_bytes: 0,
            saw_name: [0; 48],
            saw_name_len: 0,
            why: "disk",
        });
    };
    struct Disk(crate::raynu_f::services::BlockReadFn);
    impl crate::raynu_f::fat::VolumeRead for Disk {
        fn read_at(&self, off: u64, buf: &mut [u8]) -> bool {
            (self.0)(crate::raynu_f::MEDIA_ID_DISK, off, buf)
        }
    }
    let mut scratch = [0u8; 4096];
    let mut at = 0u64;
    crate::raynu_f::ext4::copy_sized_initrd(&Disk(read), want, &mut scratch, |chunk| {
        if mem.write(buf.wrapping_add(at), chunk) != chunk.len() {
            return false;
        }
        let prev = at;
        at = at.saturating_add(chunk.len() as u64);
        const STEP: u64 = 8 * 1024 * 1024;
        if at / STEP != prev / STEP {
            serial::write_str("boot: RayNu-F initrd ext4 at=");
            write_dec(at);
            serial::write_line(" (not ISO-INSTALL-OK)");
        }
        true
    })
}
