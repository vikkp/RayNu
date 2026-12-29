#[allow(unused_imports)]
use super::*;

/// RayNu-F service call (ADR-016): `out dx, eax` to port `0x5246` from a
/// trampoline in **our own** firmware tables. EAX = service id; args are
/// `RCX / R10 / R8 / R9` (the stub moved RDX to R10 before loading DX).
/// We perform the service against guest memory we own and return
/// `EFI_STATUS` in RAX. This is our contract, not a foreign firmware's —
/// nothing here forces another firmware's internal state.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn handle_raynu_f_service() -> bool {
    struct Mem;
    impl crate::raynu_f::GuestMem for Mem {
        fn read(&self, addr: u64, buf: &mut [u8]) -> usize {
            // SAFETY: the guest is VMX-halted on this I/O exit.
            // KANI-TARGET: RayNu-F guest CHAR16 read (outside Proven Core).
            unsafe { raynu_f_service_read(addr, buf) }
        }
        fn write(&self, addr: u64, buf: &[u8]) -> usize {
            // SAFETY: same walk as `read`; only RayNu-F-owned guest RAM.
            // KANI-TARGET: RayNu-F guest OUT-param write (outside Proven Core).
            if unsafe { raynu_f_service_write(addr, buf) } {
                buf.len()
            } else {
                0
            }
        }
    }
    struct Sink {
        pre_ebs: bool,
    }
    impl crate::raynu_f::ConsoleSink for Sink {
        fn write_byte(&mut self, b: u8) {
            serial::write_guest_byte_nowait(b);
            crate::mgmt::fb_console::write_conout_byte(crate::guest::slot::current(), b);
        }
        fn clear(&mut self) {
            if self.pre_ebs {
                crate::mgmt::fb_console::clear_fb(crate::guest::slot::current());
            }
        }
        fn has_input(&self) -> bool {
            if self.pre_ebs {
                tick_spa_outside_guest_lock();
                if crate::devices::guest_platform::has_kbc_uefi_key() {
                    return true;
                }
            }
            if RAYNU_F_PENDING_RX.load(Ordering::Acquire) != 0x100 {
                return true;
            }
            // RayNu-F SOL RX to guest COM1 (GRUB serial) — paced (~10ms).
            // WaitForEvent spins has_input; never unpaced try_read_byte.
            crate::devices::guest_uart::poll_host_rx_paced();
            crate::devices::guest_uart::host_rx_ready()
        }
        fn read_input(&mut self) -> Option<u8> {
            if RAYNU_F_PENDING_RX.load(Ordering::Acquire) != 0x100 {
                let b = RAYNU_F_PENDING_RX.swap(0x100, Ordering::AcqRel);
                return Some(b as u8);
            }
            crate::devices::guest_uart::take_host_rx()
        }
        fn read_key(&mut self) -> Option<(u16, u16)> {
            if self.pre_ebs {
                if let Some(key) = crate::devices::guest_platform::pop_kbc_uefi_key() {
                    return Some(key);
                }
            }
            self.read_input().map(|b| (0, u16::from(b)))
        }
    }
    /// Owned firmware clock: TSC over the pre-EBS calibrated rate.
    struct Tsc {
        hz: u64,
        pre_ebs: bool,
    }
    impl crate::raynu_f::TimeSource for Tsc {
        fn now_100ns(&self) -> u64 {
            // ticks * 10_000_000 / hz, without overflow for ~5 years of TSC.
            let t = cpu::rdtsc();
            (t / self.hz).saturating_mul(10_000_000)
                + ((t % self.hz).saturating_mul(10_000_000)) / self.hz
        }
        fn idle_tick(&self) {
            if self.pre_ebs {
                tick_spa_outside_guest_lock();
            }
        }
    }
    let mut hz = crate::boot::raynu_f_flag::tsc_hz();
    if hz == 0 {
        hz = 1_000_000_000;
        if !RAYNU_F_CLOCK_WARNED.swap(true, Ordering::AcqRel) {
            serial::write_line("boot: RayNu-F WARN clock uncalibrated; assuming 1 GHz TSC");
        }
    }
    let id = crate::raynu_f::ServiceId(*fgpr(0) as u32);
    let args = crate::raynu_f::ServiceArgs {
        a1: *fgpr(2),
        a2: *fgpr(9),
        a3: *fgpr(7),
        a4: *fgpr(8),
        rsp: ops::vmread(GUEST_RSP).unwrap_or(0),
    };
    // SAFETY: BSP-only firmware state; guest halted on this exit (see decl).
    // KANI-TARGET: RayNu-F firmware state mutation (outside Proven Core).
    let st = unsafe { &mut *RAYNU_F_STATE.p() };
    if id == crate::raynu_f::ServiceId::InitrdLoadFile {
        return redirect_initrd_loadfile(st, &Mem, &args);
    }
    let pre_ebs = !st.pool.exited();
    let clock = Tsc { hz, pre_ebs };
    let d = crate::raynu_f::dispatch(
        id,
        args,
        &Mem,
        &mut Sink { pre_ebs },
        st,
        &clock,
        GUEST_UEFI_LOW_RAM_BYTES,
    );
    *fgpr(0) = d.status;
    b13d7_note_win_rt(id, d.status, args.a1);
    if let Some(rt) = d.reset_system {
        if rt == 2 {
            crate::mgmt::perc_boot_choice::note_guest_off();
            raynu_f_stop("rt-shutdown");
        } else {
            raynu_f_on_guest_reset(crate::devices::guest_platform::ResetSrc::Acpi);
        }
    }
    if id == crate::raynu_f::ServiceId::SetVariable && d.status == 0 {
        raynu_f_flush_nvram();
    }
    if d.alloc_ok && !RAYNU_F_MEM_LOGGED.swap(true, Ordering::AcqRel) {
        serial::write_line(crate::raynu_f::RAYNU_F_MEM_OK_MARKER);
    }
    if id == crate::raynu_f::ServiceId::AllocatePool
        && *fgpr(2) == 0
        && d.alloc_ok
        && !RAYNU_F_POOL0_LOGGED.swap(true, Ordering::AcqRel)
    {
        serial::write_line(
            "boot: RayNu-F AllocatePool type 0 served as loader data (Ubuntu BOOTX64; not ISO-INSTALL-OK)",
        );
    }
    if id == crate::raynu_f::ServiceId::SetVirtualAddressMap && d.status == 0 {
        serial::write_line("boot: RayNu-F virtual mode (EFI runtime; not ISO-INSTALL-OK)");
    }
    if id == crate::raynu_f::ServiceId::SetVariable
        && d.status == 0
        && !RAYNU_F_SETVAR_LOGGED.swap(true, Ordering::AcqRel)
    {
        serial::write_line(
            "boot: RayNu-F SetVariable ok (Mok store; not ISO-INSTALL-OK)",
        );
    }
    if d.opened_grub && !RAYNU_F_GRUB_OPEN_LOGGED.swap(true, Ordering::AcqRel) {
        serial::write_line(
            "boot: RayNu-F opened grubx64.efi (Ubuntu shim; not ISO-INSTALL-OK)",
        );
    }
    if d.grub_prefixed && !RAYNU_F_GRUB_PREFIX_LOGGED.swap(true, Ordering::AcqRel) {
        serial::write_str("boot: RayNu-F GRUB FilePath ");
        let n = st.grub_open_len as usize;
        let n = n.min(st.grub_open_path.len());
        for &b in &st.grub_open_path[..n] {
            serial::write_byte(b);
        }
        serial::write_line(" (prefix; not ISO-INSTALL-OK)");
    }
    if d.serial_appended && !RAYNU_F_SERIAL_LOGGED.swap(true, Ordering::AcqRel) {
        serial::write_line(
            "boot: RayNu-F kernel line console=ttyS0 (this boot only; library file unchanged; not ISO-INSTALL-OK)",
        );
    }
    if d.grub_cfg_serial && !RAYNU_F_GRUBCFG_LOGGED.swap(true, Ordering::AcqRel) {
        serial::write_line(
            "boot: RayNu-F grub.cfg console=ttyS0 (this boot only; library file unchanged; not ISO-INSTALL-OK)",
        );
    }
    if d.grub_cfg_serial_skip && !RAYNU_F_GRUBCFG_SKIP_LOGGED.swap(true, Ordering::AcqRel) {
        serial::write_line(
            "boot: RayNu-F WARN grub.cfg serial view skipped (file larger than the view; kernel line unchanged)",
        );
    }
    if d.cd_linux_serial && !RAYNU_F_CD_LINUX_LOGGED.swap(true, Ordering::AcqRel) {
        serial::write_str(if crate::raynu_f::cd_serial::cd_linux_casper() {
            if crate::mgmt::cloud_init::slot_autoinstall_enabled() {
                "boot: RayNu-F CD grub.cfg console=ttyS0 autoinstall ds=nocloud len="
            } else {
                "boot: RayNu-F CD grub.cfg console=ttyS0 cloud-init=disabled len="
            }
        } else {
            "boot: RayNu-F CD grub.cfg console=ttyS0 len="
        });
        if let Some((orig, new_len)) = crate::raynu_f::cd_serial::cd_linux_lens() {
            write_dec(u64::from(orig));
            serial::write_str("->");
            write_dec(u64::from(new_len));
        }
        serial::write_line(" (this boot only; library file unchanged; not ISO-INSTALL-OK)");
    }
    if d.cd_linux_skip && !RAYNU_F_CD_LINUX_SKIP_LOGGED.swap(true, Ordering::AcqRel) {
        serial::write_line(
            "boot: RayNu-F WARN CD grub.cfg has no room for console=ttyS0 (kernel line unchanged)",
        );
    }
    if id == crate::raynu_f::ServiceId::BlockIoReadBlocks
        && d.status == 0
        && !RAYNU_F_BLKRD_LOGGED.swap(true, Ordering::AcqRel)
    {
        serial::write_line(
            "boot: RayNu-F blk_rd left zero (GRUB reading the CD; not ISO-INSTALL-OK)",
        );
    }
    if st.initrd_locate_seen && !RAYNU_F_INITRD_DP_LOGGED.swap(true, Ordering::AcqRel) {
        serial::write_str("boot: RayNu-F initrd LocateDevicePath matched=");
        write_dec(u64::from(st.initrd_locate_matched));
        if st.initrd_locate_forced {
            serial::write_line(" remainder=End forced (GRUB LoadFile; not ISO-INSTALL-OK)");
        } else {
            serial::write_line(" remainder=End (not ISO-INSTALL-OK)");
        }
    }
    if id == crate::raynu_f::ServiceId::BlockIoReadBlocks
        && d.status != 0
        && !RAYNU_F_BLKFAIL_LOGGED.swap(true, Ordering::AcqRel)
    {
        serial::write_str("boot: RayNu-F blk fail st=0x");
        write_hex(d.status);
        serial::write_str(" bytes=");
        write_dec(args.a4);
        serial::write_str(" lba=");
        write_dec(args.a3);
        serial::write_line(" (not ISO-INSTALL-OK)");
    }
    if matches!(d.wait, Some(crate::raynu_f::WaitOutcome::TimerFired(_)))
        && !RAYNU_F_TIMER_LOGGED.swap(true, Ordering::AcqRel)
    {
        serial::write_line(crate::raynu_f::RAYNU_F_TIMER_OK_MARKER);
    }
    if d.block_io_ok && !RAYNU_F_BLOCKIO_LOGGED.swap(true, Ordering::AcqRel) {
        serial::write_line(crate::raynu_f::RAYNU_F_BLOCKIO_OK_MARKER);
    }
    if matches!(d.wait, Some(crate::raynu_f::WaitOutcome::Stuck)) {
        serial::write_line("boot: RayNu-F WARN WaitForEvent had nothing that could signal (EFI_TIMEOUT)");
    }
    if d.exited_boot_services && !RAYNU_F_EBS_LOGGED.swap(true, Ordering::AcqRel) {
        serial::write_line(crate::raynu_f::RAYNU_F_EBS_OK_MARKER);
        raynu_f_linux_handoff();
        // Lab: the first guest handed off to its kernel. Ask for the
        // second one now, so one guest is in its firmware while the other
        // runs Linux, and then both run Linux.
        if crate::guest::slot::current() == 0 && crate::boot::raynu_f_flag::take_two_guests() {
            request_second_lab_guest();
        }
    }
    let n = RAYNU_F_CALLS.fetch_add(1, Ordering::AcqRel);
    // Log the opening sequence, then every non-success (capped) — that is the
    // diagnostic that names which service a real bootloader needs next.
    // A key poll returning EFI_NOT_READY is the loader waiting, not a
    // failure; do not let it burn the error-log budget (nested 2d34fff:
    // GRUB's "Press any key" loop was 524k of them).
    let key_poll = id == crate::raynu_f::ServiceId::ConInReadKeyStroke
        && d.status == crate::raynu_f::EFI_NOT_READY;
    let failed = d.status != crate::raynu_f::EFI_SUCCESS && !key_poll;
    // Size probes (`LocateHandle`, `GetMemoryMap`, `GetVariable`) return
    // EFI_BUFFER_TOO_SMALL on purpose. Keep those off the 32-entry error
    // budget so a real NOT_FOUND / UNSUPPORTED / INVALID_PARAMETER still logs.
    let small = d.status == crate::raynu_f::protocol::EFI_BUFFER_TOO_SMALL;
    let show = n < 24
        || (small && RAYNU_F_SMALL_ERRS.fetch_add(1, Ordering::AcqRel) < 4)
        || (failed && !small && RAYNU_F_SVC_ERRS.fetch_add(1, Ordering::AcqRel) < 32);
    if show {
        serial::write_str("boot: RayNu-F svc=");
        serial::write_str(id.name());
        serial::write_str(" id=0x");
        write_hex_u32(id.0);
        serial::write_str(" status=0x");
        write_hex(d.status);
        if failed {
            // The arguments name *what* the loader asked for (type, pages,
            // address, GUID pointer) — that is the next thing to implement.
            serial::write_str(" a1=0x");
            write_hex(args.a1);
            serial::write_str(" a2=0x");
            write_hex(args.a2);
            serial::write_str(" a3=0x");
            write_hex(args.a3);
            serial::write_str(" a4=0x");
            write_hex(args.a4);
            // Protocol lookups: name the GUID the loader wanted.
            let guid_ptr = match id {
                crate::raynu_f::ServiceId::LocateProtocol => Some(args.a1),
                crate::raynu_f::ServiceId::HandleProtocol
                | crate::raynu_f::ServiceId::OpenProtocol
                | crate::raynu_f::ServiceId::LocateHandle
                | crate::raynu_f::ServiceId::LocateHandleBuffer => Some(args.a2),
                _ => None,
            };
            if id == crate::raynu_f::ServiceId::GetVariable {
                serial::write_str(" var=");
                let mut units = 0u32;
                while units < 48 {
                    let mut b = [0u8; 2];
                    if args.a1 == 0
                        || crate::raynu_f::GuestMem::read(&Mem, args.a1 + u64::from(units) * 2, &mut b)
                            < 2
                    {
                        break;
                    }
                    let unit = u16::from_le_bytes(b);
                    if unit == 0 {
                        break;
                    }
                    let ch = if (0x20..0x7F).contains(&unit) {
                        unit as u8
                    } else {
                        b'?'
                    };
                    serial::write_byte(ch);
                    units += 1;
                }
            }
            if let Some(p) = guid_ptr {
                let mut g = [0u8; 16];
                if p != 0 && crate::raynu_f::GuestMem::read(&Mem, p, &mut g) == 16 {
                    // Canonical text form: LE u32, LE u16, LE u16, then bytes.
                    serial::write_str(" guid=");
                    for i in (0..4).rev() {
                        write_hex2(g[i]);
                    }
                    serial::write_byte(b'-');
                    write_hex2(g[5]);
                    write_hex2(g[4]);
                    serial::write_byte(b'-');
                    write_hex2(g[7]);
                    write_hex2(g[6]);
                    serial::write_byte(b'-');
                    for b in &g[8..16] {
                        write_hex2(*b);
                    }
                }
            }
        }
        serial::write_line(" (ADR-016; not ISO-INSTALL-OK)");
    }
    if (id == crate::raynu_f::ServiceId::BlockIoReadBlocks
        || id == crate::raynu_f::ServiceId::DiskIoRead)
        && RAYNU_F_BLK_TRACE.fetch_add(1, Ordering::AcqRel) < 8
    {
        serial::write_str("boot: RayNu-F blk svc=");
        serial::write_str(id.name());
        serial::write_str(" media=");
        write_dec(args.a2);
        serial::write_str(" lba=");
        write_dec(args.a3);
        serial::write_str(" bytes=");
        write_dec(args.a4);
        serial::write_str(" status=0x");
        write_hex(d.status);
        serial::write_line(" (not ISO-INSTALL-OK)");
    }
    if id == crate::raynu_f::ServiceId::FileOpen
        && RAYNU_F_FILE_TRACE.fetch_add(1, Ordering::AcqRel) < 8
    {
        serial::write_str("boot: RayNu-F File.Open path=");
        let mut units = 0u32;
        while units < 64 {
            let mut b = [0u8; 2];
            if args.a3 == 0
                || crate::raynu_f::GuestMem::read(&Mem, args.a3 + u64::from(units) * 2, &mut b) < 2
            {
                break;
            }
            let unit = u16::from_le_bytes(b);
            if unit == 0 {
                break;
            }
            let ch = if (0x20..0x7F).contains(&unit) {
                unit as u8
            } else {
                b'?'
            };
            serial::write_byte(ch);
            units += 1;
        }
        serial::write_str(" status=0x");
        write_hex(d.status);
        serial::write_line(" (not ISO-INSTALL-OK)");
    }
    if id == crate::raynu_f::ServiceId::LoadImage {
        if RAYNU_F_LOAD_IMAGE_LOGS.fetch_add(1, Ordering::AcqRel) < 8 {
            serial::write_str("boot: RayNu-F LoadImage src=0x");
            write_hex(args.a4);
            serial::write_str(" sz=");
            if let Some(sz) = crate::raynu_f::services::stack_arg(&Mem, args.rsp, 5) {
                write_dec(sz);
            }
            serial::write_str(" status=0x");
            write_hex(d.status);
            serial::write_line(" (not ISO-INSTALL-OK)");
        }
    }
    if id == crate::raynu_f::ServiceId::ConOutOutputString
        && d.status == crate::raynu_f::EFI_SUCCESS
        && d.chars_out > 0
        && !RAYNU_F_CONOUT_LOGGED.swap(true, Ordering::AcqRel)
    {
        serial::write_line(crate::raynu_f::RAYNU_F_CONOUT_OK_MARKER);
    }
    if d.file_read_ok && !RAYNU_F_FS_LOGGED.swap(true, Ordering::AcqRel) {
        serial::write_line(crate::raynu_f::RAYNU_F_FS_OK_MARKER);
    }
    // StartImage: hand control to the loaded image instead of returning. The
    // caller's return address is still at [RSP] (the stub only did mov/mov/
    // out), so the image's own `ret` lands back after the StartImage call.
    // Exit: the started image is done (the Linux EFI stub calls this when
    // efi_stub_entry() fails). Unwind to the StartImage caller: its RSP still
    // points at the return address it pushed, its callee-saved GPRs were
    // snapshotted at StartImage, and ExitStatus goes back in RAX.
    if let Some(status) = d.exit_image {
        let ctx = &RAYNU_F_START_CTX;
        let rsp = ctx.rsp.load(Ordering::Acquire);
        let mut ret = [0u8; 8];
        if rsp != 0 && crate::raynu_f::GuestMem::read(&Mem, rsp, &mut ret) == 8 {
            let ret = u64::from_le_bytes(ret);
            *fgpr(0) = status;
            *fgpr(1) = ctx.rbx.load(Ordering::Acquire);
            *fgpr(6) = ctx.rbp.load(Ordering::Acquire);
            *fgpr(4) = ctx.rsi.load(Ordering::Acquire);
            *fgpr(5) = ctx.rdi.load(Ordering::Acquire);
            *fgpr(11) = ctx.r12.load(Ordering::Acquire);
            *fgpr(12) = ctx.r13.load(Ordering::Acquire);
            *fgpr(13) = ctx.r14.load(Ordering::Acquire);
            *fgpr(14) = ctx.r15.load(Ordering::Acquire);
            if ops::vmwrite(GUEST_RSP, rsp.wrapping_add(8)).is_ok()
                && ops::vmwrite(GUEST_RIP, ret).is_ok()
            {
                serial::write_str("boot: RayNu-F Exit status=0x");
                write_hex(status);
                serial::write_str(" -> StartImage caller rip=0x");
                write_hex(ret);
                serial::write_line(" (F6-prep; not ISO-INSTALL-OK)");
                return true;
            }
        }
        serial::write_line("boot: RayNu-F WARN Exit could not unwind to the StartImage caller");
    }
    if let Some((entry, handle)) = d.start_image {
        let ctx = &RAYNU_F_START_CTX;
        ctx.rsp.store(args.rsp, Ordering::Release);
        ctx.rbx.store(*fgpr(1), Ordering::Release);
        ctx.rbp.store(*fgpr(6), Ordering::Release);
        ctx.rsi.store(*fgpr(4), Ordering::Release);
        ctx.rdi.store(*fgpr(5), Ordering::Release);
        ctx.r12.store(*fgpr(11), Ordering::Release);
        ctx.r13.store(*fgpr(12), Ordering::Release);
        ctx.r14.store(*fgpr(13), Ordering::Release);
        ctx.r15.store(*fgpr(14), Ordering::Release);
        *fgpr(2) = handle;
        *fgpr(3) = st.system_table;
        if ops::vmwrite(GUEST_RIP, entry).is_ok() {
            if !RAYNU_F_START_IMAGE_LOGGED.swap(true, Ordering::AcqRel) {
                serial::write_str("boot: RayNu-F StartImage entry=0x");
                write_hex(entry);
                serial::write_str(" handle=0x");
                write_hex(handle);
                serial::write_line(" (F5; not ISO-INSTALL-OK)");
                serial::write_line(crate::raynu_f::RAYNU_F_START_IMAGE_OK_MARKER);
                if RAYNU_F_STAGED_FROM_DISK.load(Ordering::Acquire) {
                    serial::write_line(crate::raynu_f::RAYNU_F_DISK_BOOT_OK_MARKER);
                    crate::mgmt::megaraid::perc_note_disk_boot();
                    let _ = crate::mgmt::disk_persist::maybe_print_iron_persist_ok(
                        crate::devices::guest_virtio_blk::disk_attached_keep(),
                        crate::mgmt::durable_lun::durable_lun_serving(),
                    );
                }
            }
            return true;
        }
        serial::write_line("boot: RayNu-F WARN StartImage VMWRITE(RIP) failed");
    }
    false
}

/// Post-EBS and paging: walk guest CR3 first. Otherwise the identity path.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_service_read(addr: u64, buf: &mut [u8]) -> usize {
    if raynu_f_walk_runtime() {
        let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0);
        return read_gva_pages(
            addr,
            buf,
            cr3,
            |gpa| read_guest_pte(gpa),
            |gpa, out| copy_guest_gpa_bytes(gpa, out),
        );
    }
    copy_guest_linear_bytes(addr, buf)
}

#[cfg(target_os = "uefi")]
unsafe fn raynu_f_service_write(addr: u64, buf: &[u8]) -> bool {
    if raynu_f_walk_runtime() {
        let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0);
        return write_gva_pages(
            addr,
            buf,
            cr3,
            |gpa| read_guest_pte(gpa),
            |gpa, bytes| write_guest_gpa_bytes(gpa, bytes),
        );
    }
    write_guest_linear_bytes(addr, buf)
}

#[cfg(target_os = "uefi")]
fn raynu_f_walk_runtime() -> bool {
    let st = unsafe { &*RAYNU_F_STATE.p().cast_const() };
    let ebs_done = st.pool.exited();
    // SAFETY: VMX root, guest halted on the RayNu-F service exit.
    let pg = unsafe { ops::vmread(GUEST_CR0) }.unwrap_or(0) & GUEST_UEFI_CR0_PG != 0;
    let cr3 = unsafe { ops::vmread(GUEST_CR3) }.unwrap_or(0);
    raynu_f_should_walk_cr3(ebs_done, st.virtual_mode, pg, cr3)
}

/// Serialize NV variables under GuestLock, drop it, write the pool under
/// PercLock, then take GuestLock again.
#[cfg(target_os = "uefi")]
fn raynu_f_flush_nvram() {
    let mut img = [0u8; crate::raynu_f::nvram::NVRAM_IMAGE_BYTES];
    let Some((_gen, idx)) = crate::raynu_f::nvram::take_flush_image(&mut img) else {
        return;
    };
    let slot = crate::guest::slot::current();
    let wrote = without_guest_lock(|| crate::raynu_f::nvram::write_slot_image(slot, idx, &img));
    if !wrote {
        crate::raynu_f::nvram::mark_dirty_nv();
        *fgpr(0) = crate::raynu_f::services::EFI_DEVICE_ERROR;
    }
}
