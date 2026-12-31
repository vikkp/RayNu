#[allow(unused_imports)]
use super::*;

/// Stage a resolved FAT file into pool pages and `load_pe32plus`. Shared by
/// the ISO El Torito path and the F7 disk ESP path.
///
/// `file_path` publishes LoadedImage `FilePath` as that Media/FilePath node.
/// Shim opens `grubx64.efi` in the same directory. `None` leaves FilePath as
/// the device path (Alpine GRUB finds the volume by `DeviceHandle`).
/// `append_kernel_serial` is the library CD only. A disk boot does not amend
/// the installed kernel line.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_stage_bootloader_from_volume<R: crate::raynu_f::fat::VolumeRead>(
    vol: &crate::raynu_f::fat::FatVolume,
    reader: &R,
    entry: crate::raynu_f::fat::FatEntry,
    layout: &crate::raynu_f::FirmwareImageLayout,
    ram_hpa: u64,
    kind: &str,
    note: &str,
    file_path: Option<&[u8]>,
    append_kernel_serial: bool,
) -> Option<u64> {
    let size = u64::from(entry.size);
    // SAFETY: BSP-only firmware state; guest not yet launched.
    // KANI-TARGET: RayNu-F bootloader stage (outside Proven Core).
    let st = unsafe { &mut *RAYNU_F_STATE.p() };
    let mem = SlabMem {
        hpa: ram_hpa,
        len: GUEST_UEFI_LOW_RAM_BYTES,
    };
    let file_pages = (size + 4095) / 4096;
    let (s1, file_gpa) = st.pool.allocate_pages(
        crate::raynu_f::memory::ALLOCATE_ANY_PAGES,
        crate::raynu_f::memory::EFI_LOADER_DATA,
        file_pages,
        0,
    );
    if s1 != 0 {
        serial::write_line("boot: RayNu-F WARN no pool pages for BOOTX64.EFI (test app stays)");
        return None;
    }
    let mut tmp = [0u8; 4096];
    let mut off = 0u64;
    while off < size {
        let chunk = ((size - off).min(4096)) as usize;
        match crate::raynu_f::fat::read_chain(
            vol,
            reader,
            entry.first_cluster,
            off,
            &mut tmp[..chunk],
        ) {
            Ok(n) if n == chunk => {}
            _ => {
                serial::write_line("boot: RayNu-F WARN BOOTX64.EFI read failed (test app stays)");
                return None;
            }
        }
        if crate::raynu_f::GuestMem::write(&mem, file_gpa + off, &tmp[..chunk]) != chunk {
            serial::write_line("boot: RayNu-F WARN staging write failed (test app stays)");
            return None;
        }
        off += chunk as u64;
    }
    let mut hdr = [0u8; 4096];
    let take = (size as usize).min(hdr.len());
    if crate::raynu_f::GuestMem::read(&mem, file_gpa, &mut hdr[..take]) != take {
        return None;
    }
    let pe = match crate::raynu_f::parse_pe32plus(&hdr[..take]) {
        Ok(p) => p,
        Err(_) => {
            serial::write_line("boot: RayNu-F BOOTX64.EFI is not PE32+ x64 (test app stays)");
            return None;
        }
    };
    let img_pages = (u64::from(pe.size_of_image) + 4095) / 4096;
    let (s2, img_gpa) = st.pool.allocate_pages(
        crate::raynu_f::memory::ALLOCATE_ANY_PAGES,
        crate::raynu_f::memory::EFI_LOADER_CODE,
        img_pages,
        0,
    );
    if s2 != 0 {
        serial::write_line("boot: RayNu-F WARN no pool pages for the image (test app stays)");
        return None;
    }
    let loaded = match crate::raynu_f::pe::load_pe32plus_guest(
        &mem,
        file_gpa,
        size,
        img_gpa,
        img_pages * 4096,
    ) {
        Ok(l) => l,
        Err(_) => {
            serial::write_line("boot: RayNu-F WARN BOOTX64.EFI load failed (test app stays)");
            return None;
        }
    };
    st.image_base = loaded.load_base;
    st.image_size = u64::from(loaded.size_of_image);
    st.image_entry = loaded.entry;
    st.image_handle = crate::raynu_f::protocol::HANDLE_IMAGE;
    st.image_file_path = 0;
    // Survives LoadImage. The shim is entered by VMLAUNCH; StartImage is
    // GRUB, then the kernel. Only the library CD amends the kernel line.
    st.append_kernel_serial = append_kernel_serial;
    if let Some(path) = file_path {
        st.note_staged_loader(path);
        match raynu_f_alloc_file_path(st, &mem, path) {
            Some(gpa) => {
                st.image_file_path = gpa;
                serial::write_str("boot: RayNu-F LoadedImage FilePath ");
                for &b in path {
                    serial::write_byte(b);
                }
                if path == b"\\EFI\\BOOT\\BOOTX64.EFI" {
                    serial::write_line(" (Ubuntu shim; not ISO-INSTALL-OK)");
                } else {
                    serial::write_line(" (disk; not ISO-INSTALL-OK)");
                }
            }
            None => {
                serial::write_line(
                    "boot: RayNu-F WARN LoadedImage FilePath not published (shim may not find grubx64.efi)",
                );
            }
        }
    }
    if !crate::raynu_f::publish_loaded_image(st, &mem, 0) {
        serial::write_line(
            "boot: RayNu-F WARN LoadedImage publish failed (loader may not find its volume)",
        );
    }
    serial::write_str("boot: RayNu-F ");
    serial::write_str(kind);
    serial::write_str(" bootloader staged base=0x");
    write_hex(loaded.load_base);
    serial::write_str(" entry=0x");
    write_hex(loaded.entry);
    serial::write_str(" size=");
    write_dec(u64::from(loaded.size_of_image));
    serial::write_str(" relocs=");
    write_dec(u64::from(loaded.relocs_applied));
    serial::write_str(" ");
    serial::write_line(note);
    let _ = layout;
    Some(loaded.entry)
}

/// Blocking COM2 line. `gpt_err` 1–9 are [`crate::raynu_f::gpt::GptError`];
/// 10 is an ESP sector short read; 11 is a FAT BPB that did not parse.
/// Nowait USB diags are flushed first so they are not stuck behind this line.
#[cfg(target_os = "uefi")]
pub(super) fn raynu_f_disk_gpt_miss(code: u64) {
    let _ = serial::flush_guest_tx();
    serial::write_str(
        "boot: RayNu-F no GPT / no ESP / no FAT on install disk (F7; not ISO-INSTALL-OK) gpt_err=",
    );
    write_dec(code);
    serial::write_byte(b'\n');
}

/// Directory lookup of the ESP menu file. Does not read the file body.
/// An Ubuntu loader reports `\EFI\ubuntu\grub.cfg` when that file is present.
#[cfg(target_os = "uefi")]
pub(super) fn raynu_f_note_esp_grub_cfg<R: crate::raynu_f::fat::VolumeRead>(
    vol: &crate::raynu_f::fat::FatVolume,
    r: &R,
    loader: &[u8],
) {
    let file = |path: &[u8]| match crate::raynu_f::fat::resolve_path(vol, r, path) {
        Ok(e) if !e.is_dir() => Some(e),
        _ => None,
    };
    let ubuntu = file(crate::raynu_f::fat::GRUB_CFG_PATH_UBUNTU);
    let boot = file(crate::raynu_f::fat::GRUB_CFG_PATH_BOOT);
    let alpine = file(crate::raynu_f::fat::GRUB_CFG_PATH_ALPINE);
    let mut sibling = [0u8; 80];
    let sibling_hit = crate::raynu_f::fat::sibling_grub_cfg_path(loader, &mut sibling).and_then(|n| {
        file(&sibling[..n]).map(|e| (n, e.size))
    });
    let picked = if let Some((n, bytes)) = sibling_hit {
        Some((&sibling[..n], bytes))
    } else {
        crate::raynu_f::fat::pick_grub_cfg_for_loader(
            loader,
            ubuntu.as_ref(),
            boot.as_ref(),
            alpine.as_ref(),
        )
        .map(|(path, bytes)| (path, bytes))
    };
    match picked {
        Some((path, bytes)) => {
            serial::write_str("boot: RayNu-F grubcfg=yes path=");
            for &b in path {
                serial::write_byte(b);
            }
            serial::write_str(" bytes=");
            write_dec(u64::from(bytes));
            serial::write_line(" (F7 disk; not ISO-INSTALL-OK)");
            if bytes > 0 && bytes <= 160 {
                if let Some(ent) = file(path) {
                    let mut body = [0u8; 160];
                    let n = bytes as usize;
                    if let Ok(got) = crate::raynu_f::fat::read_chain(
                        vol,
                        r,
                        ent.first_cluster,
                        0,
                        &mut body[..n],
                    ) {
                        if got == n {
                            serial::write_str("boot: RayNu-F grubcfg body=");
                            for &b in &body[..n] {
                                let c = match b {
                                    b'\n' | b'\r' | b'\t' => b' ',
                                    0x20..=0x7e => b,
                                    _ => b'.',
                                };
                                serial::write_byte(c);
                            }
                            serial::write_line(" (F7 disk; not ISO-INSTALL-OK)");
                        }
                    }
                }
            }
        }
        None => {
            serial::write_line("boot: RayNu-F grubcfg=no (F7 disk; not ISO-INSTALL-OK)");
        }
    }
}


/// One COM2 line of NVRAM boot provenance. Does not change the selected path.
#[cfg(target_os = "uefi")]
fn p4a_note_boot(
    diag: &crate::raynu_f::bootmgr::BootDiag,
    boot_num: Option<u16>,
    win_fb: bool,
    cand_fb: bool,
) {
    let d = crate::raynu_f::nvram::load_diag();
    serial::write_str("boot: P4-A nvram owner=0x");
    write_hex(d.owner);
    serial::write_str(" pslot=");
    match d.pool_slot {
        Some(n) => write_dec(n as u64),
        None => serial::write_str("none"),
    }
    serial::write_str(" nv_ok=");
    serial::write_byte(if d.nv_ok { b'1' } else { b'0' });
    serial::write_str(" dec=");
    serial::write_byte(if d.decoded { b'1' } else { b'0' });
    serial::write_str(" hmagic=");
    serial::write_byte(if d.hdr_magic_ok { b'1' } else { b'0' });
    serial::write_str(" hown=0x");
    write_hex(d.hdr_owner);
    serial::write_str(" vars=");
    write_dec(d.vars as u64);
    serial::write_str(" gen=");
    write_dec(d.gen);
    serial::write_str(" next=");
    match diag.boot_next {
        Some(n) => {
            serial::write_str("0x");
            write_hex_u32(u32::from(n));
        }
        None => serial::write_str("none"),
    }
    serial::write_str(" order=[");
    let shown = diag.order_len.min(diag.order.len());
    for i in 0..shown {
        if i != 0 {
            serial::write_byte(b',');
        }
        write_hex_u32(u32::from(diag.order[i]));
    }
    serial::write_str("] tries=[");
    for i in 0..diag.try_len {
        if i != 0 {
            serial::write_byte(b',');
        }
        write_hex_u32(u32::from(diag.tries[i].id));
        serial::write_byte(b':');
        match diag.tries[i].status {
            crate::raynu_f::bootmgr::BootEntryStatus::Absent => serial::write_str("absent"),
            crate::raynu_f::bootmgr::BootEntryStatus::DecodeErr { raw_len } => {
                serial::write_str("decode(");
                write_dec(u64::from(raw_len));
                serial::write_byte(b')');
            }
            crate::raynu_f::bootmgr::BootEntryStatus::Inactive { attrs } => {
                serial::write_str("inactive(0x");
                write_hex_u32(attrs);
                serial::write_byte(b')');
            }
            crate::raynu_f::bootmgr::BootEntryStatus::FatMiss => serial::write_str("fatmiss"),
            crate::raynu_f::bootmgr::BootEntryStatus::Selected => serial::write_str("sel"),
        }
    }
    serial::write_str("] sel=");
    if let Some(n) = boot_num {
        serial::write_str("nvram:0x");
        write_hex_u32(u32::from(n));
    } else if win_fb {
        serial::write_str("win_fb");
    } else if cand_fb {
        serial::write_str("cand_fb");
    } else {
        serial::write_str("none");
    }
    if diag.miss_len != 0 {
        serial::write_str(" miss_path=");
        for &b in &diag.miss_path[..diag.miss_len] {
            let c = if (0x20..0x7f).contains(&b) { b } else { b'?' };
            serial::write_byte(c);
        }
    }
    serial::write_byte(b'\n');
}

/// F7: mount the GPT ESP on the install disk and stage its loader.
/// Ubuntu: `\EFI\ubuntu\grubx64.efi` with that path as LoadedImage `FilePath`.
/// `9abd4870` staged the shim instead; its buffer `LoadImage` left GRUB at
/// `grub>`. The shim is the fallback when `grubx64.efi` is absent. Alpine:
/// `\EFI\BOOT\BOOTX64.EFI`, else `\EFI\alpine\grubx64.efi`, with no FilePath
/// node. Publishes a
/// Hardware/Vendor whole-disk path on `HANDLE_DISK` (not Media/HardDrive —
/// GRUB `efidisk` would skip that as a partition child). `None` leaves
/// El Torito / test app.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_stage_disk_bootloader(
    layout: &crate::raynu_f::FirmwareImageLayout,
    ram_hpa: u64,
) -> Option<u64> {
    let disk = DiskFatVol { base: 0 };
    let written = crate::devices::guest_virtio_blk::disk_bytes_written() != 0
        || crate::mgmt::disk_persist::persist_lun_sticky_keep();
    let esp = match crate::raynu_f::find_esp_skip_array_crc(&disk) {
        Ok(e) => e,
        Err(e) => {
            if written {
                raynu_f_disk_gpt_miss(u64::from(e.code()));
            }
            return None;
        }
    };
    serial::write_str("boot: RayNu-F GPT ESP lba=");
    write_dec(esp.start_lba);
    serial::write_str(" sectors=");
    write_dec(esp.size_lba());
    serial::write_str(" part=");
    write_dec(u64::from(esp.partition_number));
    serial::write_line(" (F7; not ISO-INSTALL-OK)");
    let fat_off = esp.start_lba.saturating_mul(512);
    let vol_reader = DiskFatVol { base: fat_off };
    let mut boot = [0u8; 512];
    if !crate::raynu_f::fat::VolumeRead::read_at(&vol_reader, 0, &mut boot) {
        raynu_f_disk_gpt_miss(10);
        return None;
    }
    let vol = match crate::raynu_f::fat::parse_bpb(&boot) {
        Ok(v) => v,
        Err(_) => {
            raynu_f_disk_gpt_miss(11);
            return None;
        }
    };
    // SAFETY: BSP-only firmware state; guest not yet launched.
    // KANI-TARGET: RayNu-F disk FS mount (outside Proven Core).
    {
        let st = unsafe { &mut *RAYNU_F_STATE.p() };
        st.fs.volume = Some(vol);
        st.fat_volume_off = fat_off;
        st.fat_media_id = crate::raynu_f::MEDIA_ID_DISK;
        st.file_proto_base = layout.file_proto_base;
        st.sfs = layout.sfs;
        st.loaded_image_proto = layout.loaded_image;
        st.system_table = layout.system_table;
    }
    let mut boot_path = [0u8; 80];
    let mut boot_len = 0usize;
    let (resolved, boot_diag) = crate::raynu_f::nvram::with_store(|store| {
        crate::raynu_f::bootmgr::resolve_boot_target_diag(
            store,
            |p| {
                matches!(
                    crate::raynu_f::fat::resolve_path(&vol, &vol_reader, p),
                    Ok(e) if !e.is_dir()
                )
            },
            &mut boot_path,
        )
    });
    boot_len = resolved.path_len;
    if resolved.consumed_boot_next_nv {
        let slot = slot::current();
        let mut img = [0u8; crate::raynu_f::nvram::NVRAM_IMAGE_BYTES];
        let flush = crate::raynu_f::nvram::take_flush_image(&mut img);
        if let Some((_, idx)) = flush {
            let wrote = without_guest_lock(|| {
                crate::raynu_f::nvram::write_slot_image(slot, idx, &img)
            });
            if !wrote {
                crate::raynu_f::nvram::mark_dirty_nv();
            }
        }
    }
    let win_nvme = crate::devices::guest_hyperv::enabled();
    let choice = crate::raynu_f::fat::pick_disk_bootloader(|p| {
        matches!(
            crate::raynu_f::fat::resolve_path(&vol, &vol_reader, p),
            Ok(e) if !e.is_dir()
        )
    });
    let win_boot = win_nvme
        && boot_len == 0
        && matches!(
            crate::raynu_f::fat::resolve_path(
                &vol,
                &vol_reader,
                crate::raynu_f::fat::DISK_BOOT_WIN_BOOTMGFW
            ),
            Ok(e) if !e.is_dir()
        );
    let path: &[u8] = if boot_len != 0 {
        &boot_path[..boot_len]
    } else if win_boot {
        crate::raynu_f::fat::DISK_BOOT_WIN_BOOTMGFW
    } else if let Some(choice) = choice {
        choice.path
    } else {
        p4a_note_boot(&boot_diag, resolved.boot_num, false, false);
        serial::write_line(
            "boot: RayNu-F no \\EFI\\BOOT\\BOOTX64.EFI on the disk ESP (F7; not ISO-INSTALL-OK)",
        );
        return None;
    };
    p4a_note_boot(&boot_diag, resolved.boot_num, win_boot && boot_len == 0, boot_len == 0 && !win_boot);
    let entry = match crate::raynu_f::fat::resolve_path(&vol, &vol_reader, path) {
        Ok(e) if !e.is_dir() => e,
        _ => {
            serial::write_line(
                "boot: RayNu-F no \\EFI\\BOOT\\BOOTX64.EFI on the disk ESP (F7; not ISO-INSTALL-OK)",
            );
            return None;
        }
    };
    serial::write_str("boot: RayNu-F found ");
    for &b in path {
        serial::write_byte(b);
    }
    serial::write_str(" bytes=");
    write_dec(u64::from(entry.size));
    serial::write_line(" (F7 disk; not ISO-INSTALL-OK)");
    raynu_f_note_esp_grub_cfg(&vol, &vol_reader, path);
    let publish_file_path = if win_nvme {
        true
    } else {
        crate::raynu_f::fat::DISK_BOOT_CANDIDATES
            .iter()
            .find(|c| c.path.eq_ignore_ascii_case(path))
            .map(|c| c.publish_file_path)
            .unwrap_or(true)
    };
    {
        let st = unsafe { &mut *RAYNU_F_STATE.p() };
        let mem = SlabMem {
            hpa: ram_hpa,
            len: GUEST_UEFI_LOW_RAM_BYTES,
        };
        let spec = crate::raynu_f::diskboot::F7DiskPublish {
            whole_path_gpa: layout.device_path,
            media_gpa: layout.media_disk,
            blockio_disk: layout.blockio_disk,
            sfs: layout.sfs,
            disk_bytes: crate::devices::guest_virtio_blk::disk_bytes(),
        };
        let published = if win_nvme {
            let mut parts = [crate::raynu_f::EspPartition {
                partition_number: 0,
                start_lba: 0,
                end_lba: 0,
                unique_guid: [0; 16],
            }; 8];
            let nparts = crate::raynu_f::gpt::list_gpt_partitions_skip_array_crc(&disk, &mut parts);
            let ok = crate::raynu_f::diskboot::publish_f7_disk_for_os(
                st,
                &mem,
                &esp,
                publish_file_path,
                &spec,
                Some((
                    crate::devices::guest_nvme::GUEST_NVME_PCI_DEV,
                    crate::devices::guest_nvme::GUEST_NVME_PCI_FN,
                )),
                &parts[..nparts],
            );
            if ok {
                serial::write_str_nowait("boot: B13-D15 win disk boot path=");
                for &b in path {
                    serial::write_byte_nowait(b);
                }
                serial::write_str_nowait(" esp_part=");
                write_dec_nowait(u64::from(esp.partition_number));
                serial::write_str_nowait(" extra_parts=");
                write_dec_nowait(st.extra_part_count as u64);
                serial::write_line_nowait("");
            }
            ok
        } else {
            crate::raynu_f::diskboot::publish_f7_disk(
                st,
                &mem,
                &esp,
                publish_file_path,
                &spec,
            )
        };
        if published {
            serial::write_line(
                "boot: RayNu-F disk whole-disk path (F7; not ISO-INSTALL-OK)",
            );
            if publish_file_path {
                serial::write_str("boot: RayNu-F ESP handle part=");
                write_dec(u64::from(esp.partition_number));
                serial::write_str(" lba=");
                write_dec(esp.start_lba);
                serial::write_str(" sectors=");
                write_dec(esp.size_lba());
                serial::write_line(" (GRUB hd0,gpt1; not ISO-INSTALL-OK)");
            }
        } else if publish_file_path {
            serial::write_line(
                "boot: RayNu-F WARN ESP handle not published (GRUB may stay at grub>)",
            );
        }
    }
    let file_path = if publish_file_path { Some(path) } else { None };
    let loaded = raynu_f_stage_bootloader_from_volume(
        &vol,
        &vol_reader,
        entry,
        layout,
        ram_hpa,
        "disk",
        "(F7; not ISO-INSTALL-OK)",
        file_path,
        false,
    )?;
    RAYNU_F_STAGED_FROM_DISK.store(true, Ordering::Release);
    crate::devices::guest_serial_answer::begin_second_boot();
    Some(loaded)
}

/// `VolumeRead` over the library ISO on the spare. `base` is the El Torito
/// FAT image, in bytes from the start of the file.
#[cfg(target_os = "uefi")]
pub(super) struct LibraryIsoVol {
    base: u64,
}

#[cfg(target_os = "uefi")]
impl crate::raynu_f::fat::VolumeRead for LibraryIsoVol {
    fn read_at(&self, off: u64, buf: &mut [u8]) -> bool {
        crate::mgmt::iso_library::read_bytes(self.base.saturating_add(off), buf)
    }
}

/// One 2048-byte sector of the chosen library ISO.
#[cfg(target_os = "uefi")]
pub(super) fn library_iso_sector(lba: u32, buf: &mut [u8]) -> bool {
    if buf.len() < crate::mgmt::el_torito::ISO_SECTOR {
        return false;
    }
    let off = u64::from(lba).saturating_mul(crate::mgmt::el_torito::ISO_SECTOR as u64);
    crate::mgmt::iso_library::read_bytes(off, &mut buf[..crate::mgmt::el_torito::ISO_SECTOR])
}

/// Windows Install ISO: stage `bootmgfw.efi` from the ISO9660/UDF root so
/// the El Torito `cdboot.efi` "press any key" prompt is not the guest.
/// Linux ISOs have no BCD and stay on the El Torito FAT loader.
#[cfg(target_os = "uefi")]
unsafe fn raynu_f_stage_windows_iso_loader(
    layout: &crate::raynu_f::FirmwareImageLayout,
    ram_hpa: u64,
) -> Option<u64> {
    if !crate::devices::guest_hyperv::enabled() {
        return None;
    }
    let st = unsafe { &mut *RAYNU_F_STATE.p() };
    let iso = st.fs.iso?;
    let reader = LibraryIsoVol { base: 0 };
    let bcd = crate::raynu_f::iso_fs::resolve(&iso, &reader, b"\\efi\\microsoft\\boot\\bcd")
        .or_else(|| crate::raynu_f::iso_fs::resolve(&iso, &reader, b"\\boot\\bcd"));
    if !bcd.is_some_and(|f| !f.dir && f.len > 0) {
        return None;
    }
    let paths: [&[u8]; 2] = [
        b"\\efi\\microsoft\\boot\\bootmgfw.efi",
        b"\\efi\\boot\\bootx64.efi",
    ];
    let mut picked = None;
    for path in paths {
        if let Some(file) = crate::raynu_f::iso_fs::resolve(&iso, &reader, path) {
            if !file.dir && file.len > 0 && file.len <= 16 * 1024 * 1024 {
                picked = Some((file, path));
                break;
            }
        }
    }
    let (file, path) = picked?;
    let mem = SlabMem {
        hpa: ram_hpa,
        len: GUEST_UEFI_LOW_RAM_BYTES,
    };
    let size = file.len;
    let file_pages = (size + 4095) / 4096;
    let (s1, file_gpa) = st.pool.allocate_pages(
        crate::raynu_f::memory::ALLOCATE_ANY_PAGES,
        crate::raynu_f::memory::EFI_LOADER_DATA,
        file_pages,
        0,
    );
    if s1 != 0 {
        return None;
    }
    let mut tmp = [0u8; 4096];
    let mut off = 0u64;
    while off < size {
        let chunk = ((size - off).min(4096)) as usize;
        let Some(n) = crate::raynu_f::iso_fs::read_file(&reader, &file, off, &mut tmp[..chunk]) else {
            let _ = st.pool.free_pages_at(file_gpa, file_pages);
            return None;
        };
        if n != chunk || crate::raynu_f::GuestMem::write(&mem, file_gpa + off, &tmp[..chunk]) != chunk {
            let _ = st.pool.free_pages_at(file_gpa, file_pages);
            return None;
        }
        off += chunk as u64;
    }
    let mut hdr = [0u8; 4096];
    let take = (size as usize).min(hdr.len());
    if crate::raynu_f::GuestMem::read(&mem, file_gpa, &mut hdr[..take]) != take {
        let _ = st.pool.free_pages_at(file_gpa, file_pages);
        return None;
    }
    let pe = match crate::raynu_f::parse_pe32plus(&hdr[..take]) {
        Ok(p) => p,
        Err(_) => {
            let _ = st.pool.free_pages_at(file_gpa, file_pages);
            return None;
        }
    };
    let img_pages = (u64::from(pe.size_of_image) + 4095) / 4096;
    let (s2, img_gpa) = st.pool.allocate_pages(
        crate::raynu_f::memory::ALLOCATE_ANY_PAGES,
        crate::raynu_f::memory::EFI_LOADER_CODE,
        img_pages,
        0,
    );
    if s2 != 0 {
        let _ = st.pool.free_pages_at(file_gpa, file_pages);
        return None;
    }
    let loaded = match crate::raynu_f::pe::load_pe32plus_guest(
        &mem,
        file_gpa,
        size,
        img_gpa,
        img_pages * 4096,
    ) {
        Ok(l) => l,
        Err(_) => {
            let _ = st.pool.free_pages_at(file_gpa, file_pages);
            let _ = st.pool.free_pages_at(img_gpa, img_pages);
            return None;
        }
    };
    let _ = st.pool.free_pages_at(file_gpa, file_pages);
    let prev_base = st.image_base;
    let prev_size = st.image_size;
    let prev_entry = st.image_entry;
    let prev_handle = st.image_handle;
    let prev_path = st.image_file_path;
    st.image_base = loaded.load_base;
    st.image_size = u64::from(loaded.size_of_image);
    st.image_entry = loaded.entry;
    st.image_handle = crate::raynu_f::protocol::HANDLE_IMAGE;
    st.image_file_path = 0;
    st.append_kernel_serial = false;
    st.device_handle = crate::raynu_f::HANDLE_CD;
    st.note_staged_loader(path);
    let file_path_gpa = raynu_f_alloc_file_path(st, &mem, path);
    if let Some(gpa) = file_path_gpa {
        st.image_file_path = gpa;
    }
    if !crate::raynu_f::publish_loaded_image(st, &mem, 0) {
        if let Some(gpa) = file_path_gpa {
            let _ = st.pool.free_pages_at(gpa, 1);
        }
        let _ = st.pool.free_pages_at(img_gpa, img_pages);
        st.image_base = prev_base;
        st.image_size = prev_size;
        st.image_entry = prev_entry;
        st.image_handle = prev_handle;
        st.image_file_path = prev_path;
        return None;
    }
    // PIIX3 IDE CD-ROM is PCI 00:01.1, primary master, LUN 0.
    let mut win_cd = [0u8; crate::raynu_f::tables::IMAGE_DEVICE_PATH_CAP];
    let wrote_cd = crate::raynu_f::protocol::encode_win_cd_device_path(1, 1, 0, 0, 0, &mut win_cd)
        .is_some()
        && crate::raynu_f::GuestMem::write(&mem, layout.device_path, &win_cd) == win_cd.len();
    if !wrote_cd {
        if let Some(gpa) = file_path_gpa {
            let _ = st.pool.free_pages_at(gpa, 1);
        }
        let _ = st.pool.free_pages_at(img_gpa, img_pages);
        st.image_base = prev_base;
        st.image_size = prev_size;
        st.image_entry = prev_entry;
        st.image_handle = prev_handle;
        st.image_file_path = prev_path;
        return None;
    }
    st.device_path = layout.device_path;
    let _ = st.protocols.install(
        crate::raynu_f::HANDLE_CD,
        crate::raynu_f::protocol::GUID_DEVICE_PATH,
        layout.device_path,
    );
    st.fs.volume = None;
    serial::write_str("boot: B13-D2 staged Windows ISO loader ");
    for &b in path {
        serial::write_byte(b);
    }
    serial::write_str(" bytes=");
    write_dec(size);
    serial::write_line(" (no-prompt; not ISO-INSTALL-OK)");
    Some(loaded.entry)
}

/// F5 for the Guests-chosen library file. El Torito and `\EFI\BOOT\BOOTX64.EFI`
/// come from that file. The Cruzer Alpine image stays unread on this path.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_stage_library_bootloader(
    layout: &crate::raynu_f::FirmwareImageLayout,
    ram_hpa: u64,
) -> Option<u64> {
    serial::write_str("boot: RayNu-F library CD (");
    let (iso_name, iso_n) = crate::mgmt::iso_library::iso_name_or_default();
    for &b in &iso_name[..iso_n] {
        serial::write_byte(b);
    }
    serial::write_line("; bytes unchanged)");
    let et = match crate::mgmt::el_torito::parse_el_torito_read(library_iso_sector) {
        Ok(v) => v,
        Err(_) => {
            serial::write_line(
                "boot: RayNu-F no El Torito catalog in the library ISO (test app stays)",
            );
            return None;
        }
    };
    let fat_off = u64::from(et.load_lba) * crate::mgmt::el_torito::ISO_SECTOR as u64;
    let mut boot = [0u8; 512];
    let vol_reader = LibraryIsoVol { base: fat_off };
    if !crate::raynu_f::fat::VolumeRead::read_at(&vol_reader, 0, &mut boot) {
        serial::write_line("boot: RayNu-F El Torito extent outside the library ISO (test app stays)");
        return None;
    }
    let vol = match crate::raynu_f::fat::parse_bpb(&boot) {
        Ok(v) => v,
        Err(_) => {
            let raw = LibraryIsoVol { base: 0 };
            if let Some(iso) = crate::raynu_f::iso_fs::mount(&raw) {
                let st = unsafe { &mut *RAYNU_F_STATE.p() };
                st.fs.iso = Some(iso);
                st.fat_volume_off = 0;
                st.fat_media_id = crate::raynu_f::MEDIA_ID_CD;
                st.file_proto_base = layout.file_proto_base;
                st.sfs = layout.sfs;
                let _ = st.protocols.install(
                    crate::raynu_f::HANDLE_CD,
                    crate::raynu_f::protocol::GUID_SIMPLE_FILE_SYSTEM,
                    layout.sfs,
                );
                serial::write_line("boot: B13-B CD SimpleFileSystem is ISO9660/UDF");
            }
            serial::write_str("boot: RayNu-F library El Torito image is not FAT lba=");
            write_dec(u64::from(et.load_lba));
            serial::write_line(" (test app stays)");
            return None;
        }
    };
    // SAFETY: BSP-only firmware state; guest not yet launched.
    // KANI-TARGET: RayNu-F library FS mount (outside Proven Core).
    {
        let st = unsafe { &mut *RAYNU_F_STATE.p() };
        st.fs.volume = Some(vol);
        st.fs.iso = crate::raynu_f::iso_fs::mount(&LibraryIsoVol { base: 0 });
        st.fat_volume_off = fat_off;
        st.fat_media_id = crate::raynu_f::MEDIA_ID_CD;
        st.file_proto_base = layout.file_proto_base;
        st.sfs = layout.sfs;
        st.loaded_image_proto = layout.loaded_image;
        st.system_table = layout.system_table;
        let _ = st.protocols.install(
            crate::raynu_f::HANDLE_CD,
            crate::raynu_f::protocol::GUID_SIMPLE_FILE_SYSTEM,
            layout.sfs,
        );
        let mut dp = [0u8; crate::raynu_f::protocol::DEVICE_PATH_BYTES];
        // HANDLE_CD BlockIo is the whole CD. A Media/CDROM node is a GRUB
        // efidisk partition child, so prefix/cmdpath stay empty and GRUB
        // drops to grub> instead of (cd0)/EFI/BOOT/grub.cfg.
        crate::raynu_f::protocol::encode_whole_cd_device_path(&mut dp);
        let mem_dp = SlabMem {
            hpa: ram_hpa,
            len: GUEST_UEFI_LOW_RAM_BYTES,
        };
        if crate::raynu_f::GuestMem::write(&mem_dp, layout.device_path, &dp) == dp.len() {
            st.device_path = layout.device_path;
            st.device_handle = crate::raynu_f::HANDLE_CD;
            let _ = st.protocols.install(
                crate::raynu_f::HANDLE_CD,
                crate::raynu_f::protocol::GUID_DEVICE_PATH,
                layout.device_path,
            );
        }
    }
    serial::write_str("boot: RayNu-F FAT ESP mounted lba=");
    write_dec(u64::from(et.load_lba));
    serial::write_str(" efi=");
    write_dec(et.efi as u64);
    serial::write_line(" (library ISO; not ISO-INSTALL-OK)");
    if let Some(entry) = raynu_f_stage_windows_iso_loader(layout, ram_hpa) {
        return Some(entry);
    }
    let entry = match crate::raynu_f::fat::resolve_path(
        &vol,
        &vol_reader,
        b"\\EFI\\BOOT\\BOOTX64.EFI",
    ) {
        Ok(e) => e,
        Err(_) => {
            serial::write_line(
                "boot: RayNu-F no \\EFI\\BOOT\\BOOTX64.EFI on the library ISO (test app stays)",
            );
            return None;
        }
    };
    serial::write_str("boot: RayNu-F found \\EFI\\BOOT\\BOOTX64.EFI bytes=");
    write_dec(u64::from(entry.size));
    serial::write_line(" (library ISO; not ISO-INSTALL-OK)");
    raynu_f_stage_bootloader_from_volume(
        &vol,
        &vol_reader,
        entry,
        layout,
        ram_hpa,
        "ISO",
        "(library ISO; not ISO-INSTALL-OK)",
        Some(b"\\EFI\\BOOT\\BOOTX64.EFI"),
        true,
    )
}

/// F5: mount the FAT ESP inside the retained ISO's El Torito boot image and
/// stage its `\EFI\BOOT\BOOTX64.EFI` as the guest image. Returns the loaded
/// entry point on success; `None` leaves the built-in test app as the guest.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_stage_iso_bootloader(
    layout: &crate::raynu_f::FirmwareImageLayout,
    ram_hpa: u64,
) -> Option<u64> {
    if crate::mgmt::iso_library::present_as_cd() {
        return raynu_f_stage_library_bootloader(layout, ram_hpa);
    }
    let iso = raynu_f_cd_bytes()?;
    let et = match crate::mgmt::el_torito::parse_el_torito(iso) {
        Ok(v) => v,
        Err(_) => {
            serial::write_line("boot: RayNu-F no El Torito catalog in ISO (test app stays)");
            return None;
        }
    };
    let fat_off = u64::from(et.load_lba) * crate::mgmt::el_torito::ISO_SECTOR as u64;
    let mut boot = [0u8; 512];
    let vol_reader = IsoFatVol { iso, base: fat_off };
    if !crate::raynu_f::fat::VolumeRead::read_at(&vol_reader, 0, &mut boot) {
        serial::write_line("boot: RayNu-F El Torito extent outside ISO (test app stays)");
        return None;
    }
    let vol = match crate::raynu_f::fat::parse_bpb(&boot) {
        Ok(v) => v,
        Err(_) => {
            struct IsoAbs<'a> {
                iso: &'a [u8],
            }
            impl crate::raynu_f::fat::VolumeRead for IsoAbs<'_> {
                fn read_at(&self, off: u64, buf: &mut [u8]) -> bool {
                    let at = off as usize;
                    if at + buf.len() > self.iso.len() {
                        return false;
                    }
                    buf.copy_from_slice(&self.iso[at..at + buf.len()]);
                    true
                }
            }
            if let Some(iso_vol) = crate::raynu_f::iso_fs::mount(&IsoAbs { iso }) {
                let st = unsafe { &mut *RAYNU_F_STATE.p() };
                st.fs.iso = Some(iso_vol);
                st.fat_volume_off = 0;
                st.fat_media_id = crate::raynu_f::MEDIA_ID_CD;
                st.file_proto_base = layout.file_proto_base;
                st.sfs = layout.sfs;
                let _ = st.protocols.install(
                    crate::raynu_f::HANDLE_CD,
                    crate::raynu_f::protocol::GUID_SIMPLE_FILE_SYSTEM,
                    layout.sfs,
                );
                serial::write_line("boot: B13-B CD SimpleFileSystem is ISO9660/UDF");
            }
            serial::write_str("boot: RayNu-F El Torito image is not FAT lba=");
            write_dec(u64::from(et.load_lba));
            serial::write_line(" (test app stays)");
            return None;
        }
    };
    // SAFETY: BSP-only firmware state; guest not yet launched.
    // KANI-TARGET: RayNu-F FS mount (outside Proven Core).
    {
        let st = unsafe { &mut *RAYNU_F_STATE.p() };
        st.fs.volume = Some(vol);
        struct IsoAbs<'a> {
            iso: &'a [u8],
        }
        impl crate::raynu_f::fat::VolumeRead for IsoAbs<'_> {
            fn read_at(&self, off: u64, buf: &mut [u8]) -> bool {
                let at = off as usize;
                if at + buf.len() > self.iso.len() {
                    return false;
                }
                buf.copy_from_slice(&self.iso[at..at + buf.len()]);
                true
            }
        }
        st.fs.iso = crate::raynu_f::iso_fs::mount(&IsoAbs { iso });
        st.fat_volume_off = fat_off;
        st.fat_media_id = crate::raynu_f::MEDIA_ID_CD;
        st.file_proto_base = layout.file_proto_base;
        st.sfs = layout.sfs;
        st.loaded_image_proto = layout.loaded_image;
        st.system_table = layout.system_table;
        let _ = st.protocols.install(
            crate::raynu_f::HANDLE_CD,
            crate::raynu_f::protocol::GUID_SIMPLE_FILE_SYSTEM,
            layout.sfs,
        );
        // A loader reads LoadedImage->DeviceHandle and its device path to find the
        // volume it booted from; publish a well-formed Media/CD-ROM path.
        let mut dp = [0u8; crate::raynu_f::protocol::DEVICE_PATH_BYTES];
        crate::raynu_f::protocol::encode_cd_device_path(
            1,
            u64::from(et.load_lba),
            u64::from(et.sector_count),
            &mut dp,
        );
        let mem_dp = SlabMem { hpa: ram_hpa, len: GUEST_UEFI_LOW_RAM_BYTES };
        if crate::raynu_f::GuestMem::write(&mem_dp, layout.device_path, &dp) == dp.len() {
            st.device_path = layout.device_path;
            st.device_handle = crate::raynu_f::HANDLE_CD;
            let _ = st.protocols.install(
                crate::raynu_f::HANDLE_CD,
                crate::raynu_f::protocol::GUID_DEVICE_PATH,
                layout.device_path,
            );
        }
    }
    serial::write_str("boot: RayNu-F FAT ESP mounted lba=");
    write_dec(u64::from(et.load_lba));
    serial::write_str(" efi=");
    write_dec(et.efi as u64);
    serial::write_line(" (F5; not ISO-INSTALL-OK)");

    let entry = match crate::raynu_f::fat::resolve_path(
        &vol,
        &vol_reader,
        b"\\EFI\\BOOT\\BOOTX64.EFI",
    ) {
        Ok(e) => e,
        Err(_) => {
            serial::write_line(
                "boot: RayNu-F no \\EFI\\BOOT\\BOOTX64.EFI on the ESP (test app stays)",
            );
            return None;
        }
    };
    serial::write_str("boot: RayNu-F found \\EFI\\BOOT\\BOOTX64.EFI bytes=");
    write_dec(u64::from(entry.size));
    serial::write_line(" (F5; not ISO-INSTALL-OK)");
    raynu_f_stage_bootloader_from_volume(
        &vol,
        &vol_reader,
        entry,
        layout,
        ram_hpa,
        "ISO",
        "(F5; not ISO-INSTALL-OK)",
        None,
        false,
    )
}

/// M8.9.5 / ADR-021 D7: when this Start carries a saved NIC, publish its
/// address as a systemd credential (`network.network.10-raynu`) in SMBIOS
/// Type 11 and point the configuration table at it. PID 1 imports the
/// credential and `systemd-network-generator` writes
/// `/run/systemd/network/10-raynu.network` before networkd starts. A Start
/// with no saved NIC publishes nothing and the table count stays zero.
#[cfg(target_os = "uefi")]
pub(super) fn raynu_f_publish_guest_address(layout: &crate::raynu_f::FirmwareImageLayout, img: &mut [u8]) {
    let Some(nic) = crate::mgmt::guest_nic_start::armed_start() else {
        match crate::raynu_f::publish_smbios(img, layout, &[]) {
            Ok(_) => serial::write_line("boot: B13-A smbios 3.0 published (no saved NIC)"),
            Err(_) => serial::write_line("boot: B13-A WARN smbios publish failed"),
        }
        return;
    };
    let Some(cred) = crate::mgmt::guest_addr::network_credential(&nic) else {
        serial::write_line("boot: M8.9 WARN smbios credential not built (no address on this Start)");
        let _ = crate::raynu_f::publish_smbios(img, layout, &[]);
        return;
    };
    // Iron `d588148f`: the credential was imported (`systemd-creds list`,
    // 103 B) but Ubuntu ships the generator disabled, so no `.network` was
    // written. The second string is a `sysinit.target` drop-in that wants it.
    let mut dropin = [0u8; crate::mgmt::guest_addr::GENERATOR_DROPIN_CREDENTIAL_CAP];
    let Some(dn) = crate::mgmt::guest_addr::generator_dropin_credential(&mut dropin) else {
        serial::write_line("boot: M8.9 WARN smbios drop-in credential not built");
        let _ = crate::raynu_f::publish_smbios(img, layout, &[]);
        return;
    };
    match crate::raynu_f::publish_smbios(img, layout, &[cred.string_bytes(), &dropin[..dn]]) {
        Ok(table_len) => {
            serial::write_str("boot: M8.9 smbios type11 network.network.10-raynu table=");
            write_dec(table_len as u64);
            serial::write_str(" file=");
            write_dec(cred.file_len as u64);
            serial::write_line(" + unit-dropin sysinit.target~10-raynu (this boot only; disk unchanged)");
        }
        Err(_) => serial::write_line("boot: M8.9 WARN smbios publish failed (credential too long)"),
    }
}

/// B4 power button plus the B8 MADT on the EFI configuration table.
#[cfg(target_os = "uefi")]
pub(super) fn raynu_f_publish_acpi(layout: &crate::raynu_f::FirmwareImageLayout, img: &mut [u8]) {
    match crate::raynu_f::publish_acpi(img, layout) {
        Ok(gpa) => {
            serial::write_str("boot: B4 acpi rsdp gpa=0x");
            write_hex(gpa);
            serial::write_line(" (power button, PCI0 IRQ 11, MADT local APIC and I/O APIC)");
            if slot::vcpus() > 1 {
                serial::write_str_nowait("boot: B7 acpi madt local_apics=");
                write_dec_nowait(slot::vcpus() as u64);
                serial::write_byte_nowait(b'\n');
            }
        }
        Err(_) => serial::write_line("boot: B4 WARN acpi publish failed"),
    }
}

/// Raise SCI once the guest has enabled the power button. When the guest
/// finishes `_S5`, stop it or boot it again. Stop remains the hard path.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn b4_service() {
    let pm1_en = crate::devices::guest_platform::pm1_enable();
    if crate::mgmt::guest_power::arm_sci(pm1_en) {
        crate::devices::guest_irq::raise_gsi(crate::mgmt::guest_power::SCI_GSI);
        serial::write_line_nowait("boot: B4 sci");
    } else if crate::mgmt::guest_power::drop_sci(pm1_en) {
        crate::devices::guest_irq::lower_gsi(crate::mgmt::guest_power::SCI_GSI);
    }
    let Some(ask) = crate::mgmt::guest_power::take_s5() else {
        return;
    };
    match ask {
        crate::mgmt::guest_power::PowerAsk::Shutdown => {
            if crate::mgmt::guest_agent::shutdown_in_flight() {
                serial::write_line_nowait("boot: B11 agent power off");
            } else {
                serial::write_line_nowait("boot: B4 power off");
            }
            // The operator asked for this. The row reads stopped and the
            // guest is not booted again until Start.
            crate::mgmt::perc_boot_choice::note_guest_off();
            raynu_f_stop("acpi-s5");
        }
        crate::mgmt::guest_power::PowerAsk::Reboot => {
            serial::write_line_nowait("boot: B4 power cycle");
            raynu_f_on_guest_reset(crate::devices::guest_platform::ResetSrc::Acpi);
        }
    }
}

/// F4: fill in real media geometry and publish `BlockIo` on the CD and disk
/// handles so a loader can find them the architected way.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_publish_block_devices(
    layout: &crate::raynu_f::FirmwareImageLayout,
    img: &mut [u8],
) {
    let iso_bytes = if crate::mgmt::iso_library::present_as_cd() {
        crate::mgmt::iso_library::held_bytes()
    } else {
        raynu_f_cd_bytes().map_or(0, |b| b.len() as u64)
    };
    let disk_bytes = crate::devices::guest_virtio_blk::disk_bytes();
    let media_cd = crate::raynu_f::BlockMedia::cd(iso_bytes);
    let media_disk = crate::raynu_f::BlockMedia::disk(disk_bytes);
    crate::raynu_f::write_block_media(
        img,
        crate::raynu_f::tables::IMAGE_MEDIA_CD_OFF,
        &media_cd,
    );
    crate::raynu_f::write_block_media(
        img,
        crate::raynu_f::tables::IMAGE_MEDIA_DISK_OFF,
        &media_disk,
    );
    // SAFETY: BSP-only firmware state; guest not yet launched (see decl).
    // KANI-TARGET: RayNu-F block device publish (outside Proven Core).
    let st = unsafe { &mut *RAYNU_F_STATE.p() };
    st.media_cd = media_cd;
    st.media_disk = media_disk;
    st.blockio_cd = layout.blockio_cd;
    st.blockio_disk = layout.blockio_disk;
    st.read_blocks = Some(raynu_f_read_backing);
    st.write_blocks = Some(raynu_f_write_backing);
    let _ = st
        .protocols
        .install(crate::raynu_f::HANDLE_CD, crate::raynu_f::GUID_BLOCK_IO, layout.blockio_cd);
    let _ = st.protocols.install(
        crate::raynu_f::HANDLE_DISK,
        crate::raynu_f::GUID_BLOCK_IO,
        layout.blockio_disk,
    );
    st.diskio_cd = layout.diskio_cd;
    st.diskio_disk = layout.diskio_disk;
    st.diskio_esp = layout.diskio_esp;
    let _ = st.protocols.install(
        crate::raynu_f::HANDLE_CD,
        crate::raynu_f::protocol::GUID_DISK_IO,
        layout.diskio_cd,
    );
    let _ = st.protocols.install(
        crate::raynu_f::HANDLE_DISK,
        crate::raynu_f::protocol::GUID_DISK_IO,
        layout.diskio_disk,
    );
    let _ = st.protocols.install(
        crate::raynu_f::HANDLE_DISK,
        crate::raynu_f::protocol::GUID_DEVICE_PATH,
        layout.disk_device_path,
    );
    // Windows sees the NVMe namespace path. Linux keeps the vendor whole-disk
    // path written by `build_firmware_image` so GRUB `efidisk` still names hd0.
    if crate::devices::guest_hyperv::enabled() {
        let mut dp = [0u8; crate::raynu_f::tables::IMAGE_DEVICE_PATH_CAP];
        if crate::raynu_f::protocol::encode_win_nvme_device_path(
            crate::devices::guest_nvme::GUEST_NVME_PCI_DEV,
            0,
            1,
            0,
            &mut dp,
        )
        .is_some()
        {
            let off = crate::raynu_f::tables::IMAGE_DISK_DEVICE_PATH_OFF;
            if off + dp.len() <= img.len() {
                img[off..off + dp.len()].copy_from_slice(&dp);
            }
        }
    }
    serial::write_str("boot: RayNu-F BlockIo cd_bytes=");
    write_dec(iso_bytes);
    serial::write_str(" cd_last_lba=");
    write_dec(media_cd.last_block);
    serial::write_str(" disk_bytes=");
    write_dec(disk_bytes);
    serial::write_str(" disk_last_lba=");
    write_dec(media_disk.last_block);
    serial::write_line(" (F4; not ISO-INSTALL-OK)");
}

/// Load the guest GPRs from the saved slots and VMLAUNCH (first entry does
/// not pass through `guest_uefi_vmresume`, so RCX/RDX must be set here).
#[cfg(target_os = "uefi")]
#[unsafe(naked)]
pub(super) unsafe extern "C" fn raynu_f_vmlaunch(
    _frame: *const ExitFrame,
    _lock: *const crate::arch::host_smp::GuestTicketLock,
) -> ! {
    core::arch::naked_asm!(
        "sub rsp, 384",
        "xor eax, eax",
        "8:",
        "movdqu xmm0, [rcx + rax]",
        "movdqu [rsp + rax], xmm0",
        "add rax, 16",
        "cmp rax, 384",
        "jb 8b",
        "mov al, byte ptr [rdx + 8]",
        "mov byte ptr [rdx + 9], al",
        "mov byte ptr [rdx + 8], 0xff",
        "lock inc dword ptr [rdx + 4]",
        "mov rax, [rsp]",
        "mov rbx, [rsp + 8]",
        "mov rcx, [rsp + 16]",
        "mov rdx, [rsp + 24]",
        "mov rsi, [rsp + 32]",
        "mov rdi, [rsp + 40]",
        "mov rbp, [rsp + 48]",
        "mov r8, [rsp + 56]",
        "mov r9, [rsp + 64]",
        "mov r10, [rsp + 72]",
        "mov r11, [rsp + 80]",
        "mov r12, [rsp + 88]",
        "mov r13, [rsp + 96]",
        "mov r14, [rsp + 104]",
        "mov r15, [rsp + 112]",
        "movdqu xmm0, [rsp + 128]",
        "movdqu xmm1, [rsp + 144]",
        "movdqu xmm2, [rsp + 160]",
        "movdqu xmm3, [rsp + 176]",
        "movdqu xmm4, [rsp + 192]",
        "movdqu xmm5, [rsp + 208]",
        "movdqu xmm6, [rsp + 224]",
        "movdqu xmm7, [rsp + 240]",
        "movdqu xmm8, [rsp + 256]",
        "movdqu xmm9, [rsp + 272]",
        "movdqu xmm10, [rsp + 288]",
        "movdqu xmm11, [rsp + 304]",
        "movdqu xmm12, [rsp + 320]",
        "movdqu xmm13, [rsp + 336]",
        "movdqu xmm14, [rsp + 352]",
        "movdqu xmm15, [rsp + 368]",
        "vmlaunch",
        "sub rsp, 40",
        "call {reacquire}",
        "add rsp, 40",
        "jmp {fail}",
        reacquire = sym crate::arch::host_smp::reacquire_after_entry_fail,
        fail = sym raynu_f_launch_failed,
    )
}

#[cfg(target_os = "uefi")]
pub(super) unsafe extern "C" fn raynu_f_launch_failed() -> ! {
    let ierr = ops::vmread(VM_INSTRUCTION_ERROR).unwrap_or(0xFFFF) as u32;
    RAYNU_F_MODE.store(false, Ordering::Release);
    serial::write_str("boot: RayNu-F VMLAUNCH failed insn_error=0x");
    write_hex_u32(ierr);
    serial::write_line(" (F2b; guest-state or control check)");
    leave_to_e4();
}

/// F2b stop: summarize and leave to E4. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn raynu_f_stop(why: &str) -> ! {
    // A non-zero core posts the stop and returns the VMCS. Core 0 runs
    // this function again and prints the summary once.
    if crate::arch::host_smp::this_core() != 0 {
        hand_back_to_core0(false);
    }
    let s = slot::current();
    crate::arch::host_smp::enter_lifecycle(s);
    crate::mgmt::guest_agent::reset();
    crate::mgmt::cloud_init::clear_slot();
    // Recall sibling APs while devices are still intact. No UART I/O.
    smp_collapse();
    crate::mgmt::fb_console::clear_fb(s);
    RAYNU_F_MODE.store(false, Ordering::Release);
    note_firmware_phase(s, false);
    crate::mgmt::guest_stop::note_raynu_f(
        why,
        ops::vmread(EXIT_REASON).unwrap_or(0) as u32,
        ops::vmread(GUEST_RIP).unwrap_or(0),
        u64::from(RAYNU_F_EXITS.load(Ordering::Acquire)),
        u64::from(RAYNU_F_EXIT_CAP),
        ops::vmread(VM_EXIT_INTR_INFO).unwrap_or(0),
    );
    // Format the stop summary into the Core-0 buffer. Host serial is staged
    // and does not touch COM2 while GuestLock[s] is held.
    stop_log_begin();
    stop_log_push_str("boot: RayNu-F stop ");
    stop_log_push_str(why);
    stop_log_push_str(" exits=");
    stop_log_push_dec(u64::from(RAYNU_F_EXITS.load(Ordering::Acquire)));
    stop_log_push_str(" wall_ms=");
    stop_log_push_dec(raynu_f_wall_elapsed_ms(
        RAYNU_F_LAUNCH_TSC.load(Ordering::Acquire),
        cpu::rdtsc(),
        crate::boot::raynu_f_flag::tsc_hz(),
    ));
    stop_log_push_str(" svc=");
    stop_log_push_dec(u64::from(RAYNU_F_CALLS.load(Ordering::Acquire)));
    stop_log_push_str(" svc_err=");
    stop_log_push_dec(u64::from(RAYNU_F_SVC_ERRS.load(Ordering::Acquire)));
    stop_log_push_str(" conout_ok=");
    stop_log_push_dec(u64::from(RAYNU_F_CONOUT_LOGGED.load(Ordering::Acquire)));
    // SAFETY: BSP-only firmware state; the guest is stopped (see decl).
    // KANI-TARGET: RayNu-F stop summary read (outside Proven Core).
    let st = unsafe { &*RAYNU_F_STATE.p().cast_const() };
    stop_log_push_str(" blk_rd=");
    stop_log_push_dec(u64::from(st.block_reads));
    stop_log_push_str(" blk_wr=");
    stop_log_push_dec(u64::from(st.block_writes));
    stop_log_push_str(" allocs=");
    stop_log_push_dec(u64::from(st.pool.allocs));
    stop_log_push_str(" free_pages=");
    stop_log_push_dec(st.pool.free_pages() as u64);
    stop_log_push_line(" (F2b; not ISO-INSTALL-OK)");
    let (tx, rx, sent, held) = crate::devices::guest_virtio_net::net_counts();
    stop_log_push_str("boot: M8.9 net tx=");
    stop_log_push_dec(u64::from(tx));
    stop_log_push_str(" rx=");
    stop_log_push_dec(u64::from(rx));
    stop_log_push_str(" sent=");
    stop_log_push_dec(u64::from(sent));
    stop_log_push_str(" held=");
    stop_log_push_dec(u64::from(held));
    stop_log_push_line(" (not ISO-INSTALL-OK)");
    net_trace_on_stop();
    if RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire) {
        raynu_f_post_ebs_stop_summary();
    }
    stop_log_end();
    b13d19_disarm_slot(s);
    crate::devices::guest_virtio_net::reset_keep_config();
    crate::devices::guest_virtio_net::reset_msix_slot();
    crate::devices::guest_nvme::reset();
    crate::devices::guest_hyperv::reset();
    crate::devices::guest_e1000e::reset();
    leave_to_e4();
}

/// Clear B13-D6 one-shot breadcrumbs so Stop then Start logs again.
pub(super) fn b13d6_reset_breadcrumbs() {
    B13D6_HV_WRMSR_N.store(0, Ordering::Release);
    for slot in B13D6_HV_WRMSR.iter() {
        slot.store(0xFFFF_FFFF, Ordering::Release);
    }
    B13D6_HIT_ECAM.store(false, Ordering::Release);
    B13D6_HIT_HPET.store(false, Ordering::Release);
    B13D6_HIT_XAPIC.store(false, Ordering::Release);
    B13D6_HIT_IOAPIC.store(false, Ordering::Release);
    B13D6_HIT_NVME.store(false, Ordering::Release);
    B13D6_HIT_E1000E.store(false, Ordering::Release);
    B13D6_HIT_AP.store(false, Ordering::Release);
    B13D6_HIT_STIMER.store(false, Ordering::Release);
    LAST_POST_EBS_RT_ID.store(0, Ordering::Release);
    LAST_POST_EBS_RT_STATUS.store(0, Ordering::Release);
    B13D7_RT_N.store(0, Ordering::Release);
    B13D7_PIO_N.store(0, Ordering::Release);
    B13D7_RDMSR_N.store(0, Ordering::Release);
    B13D7_WRMSR_N.store(0, Ordering::Release);
    B13D7_HVCALL_N.store(0, Ordering::Release);
    for slot in B13D7_PIO.iter() {
        slot.store(0xFFFF_FFFF, Ordering::Release);
    }
    for slot in B13D7_RDMSR.iter() {
        slot.store(0xFFFF_FFFF, Ordering::Release);
    }
    for slot in B13D7_WRMSR.iter() {
        slot.store(0xFFFF_FFFF, Ordering::Release);
    }
    for slot in B13D7_HVCALL.iter() {
        slot.store(0xFFFF_FFFF, Ordering::Release);
    }
    B13D8_CMOS_I.store(0, Ordering::Release);
    B13D8_HPET_I.store(0, Ordering::Release);
    B13D8_IOAPIC_I.store(0, Ordering::Release);
    for slot in B13D8_CMOS.iter() {
        slot.store(0, Ordering::Release);
    }
    for slot in B13D8_HPET_OFF.iter() {
        slot.store(0, Ordering::Release);
    }
    for slot in B13D8_HPET_VAL.iter() {
        slot.store(0, Ordering::Release);
    }
    for slot in B13D8_IOAPIC.iter() {
        slot.store(0, Ordering::Release);
    }
    for slot in B13D8_IOAPIC_VAL.iter() {
        slot.store(0, Ordering::Release);
    }
    B13D9_HIT_RTC_IRQ.store(false, Ordering::Release);
    b13d10_reset();
    B13D12_HIT_KBC.store(false, Ordering::Release);
    #[cfg(target_os = "uefi")]
    {
        SYSCALL_WRMSR_LOG_N.store(0, Ordering::Release);
        B13D12_KBC_N.store(0, Ordering::Release);
        B13D13_NVME_MMIO_MISS_N.store(0, Ordering::Release);
        B13D16_E1000E_MMIO_MISS_N.store(0, Ordering::Release);
        B13D18_XRAY_TOT.store(0, Ordering::Relaxed);
        B13D18_XRAY_CR8.store(0, Ordering::Relaxed);
        B13D18_XRAY_CR_OTH.store(0, Ordering::Relaxed);
        B13D18_XRAY_MSR.store(0, Ordering::Relaxed);
        B13D18_XRAY_IO.store(0, Ordering::Relaxed);
        B13D18_XRAY_EPT_APIC.store(0, Ordering::Relaxed);
        B13D18_XRAY_EPT_E1000E.store(0, Ordering::Relaxed);
        B13D18_XRAY_EPT_NVME.store(0, Ordering::Relaxed);
        B13D18_XRAY_EPT_OTH.store(0, Ordering::Relaxed);
        B13D18_XRAY_PRE.store(0, Ordering::Relaxed);
        B13D18_XRAY_HLT.store(0, Ordering::Relaxed);
        B13D18_XRAY_EXT.store(0, Ordering::Relaxed);
        B13D18_XRAY_WIN.store(0, Ordering::Relaxed);
        B13D18_XRAY_OTH.store(0, Ordering::Relaxed);
        B13D18_XRAY_LAST_MSR.store(0, Ordering::Relaxed);
        B13D18_XRAY_LAST_EPT_GPA.store(0, Ordering::Relaxed);
        B13D18_XRAY_LAST_IO_PORT.store(0, Ordering::Relaxed);
        B13D18_XRAY_LAST_TSC.store(0, Ordering::Relaxed);
        B13D18_XRAY_NET_TX.store(0, Ordering::Relaxed);
        B13D18_XRAY_NET_TSO.store(0, Ordering::Relaxed);
        B13D18_XRAY_NET_HELD.store(0, Ordering::Relaxed);
        B13D18_XRAY_NET_RX.store(0, Ordering::Relaxed);
        B13D18_XRAY_NET_RDROP.store(0, Ordering::Relaxed);
        B13D18_XRAY_NET_IRQ.store(0, Ordering::Relaxed);
    }
    crate::devices::ide_cdrom::reset_b13d13_trace();
    crate::devices::guest_nvme::reset_b13d13_trace();
}

pub(super) fn b13d6_win_post_ebs() -> bool {
    crate::devices::guest_hyperv::enabled() && RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire)
}

/// First eight unique Hyper-V WRMSRs after Windows EBS. Silent for Linux.
#[cfg(target_os = "uefi")]
pub(super) fn b13d6_note_win_hv_wrmsr(msr: u32, val: u64) {
    if !b13d6_win_post_ebs() || !(0x4000_0000..=0x4000_00FF).contains(&msr) {
        return;
    }
    let n = B13D6_HV_WRMSR_N.load(Ordering::Acquire);
    if n >= 8 {
        return;
    }
    for i in 0..n as usize {
        if B13D6_HV_WRMSR[i].load(Ordering::Acquire) == msr {
            return;
        }
    }
    B13D6_HV_WRMSR[n as usize].store(msr, Ordering::Release);
    B13D6_HV_WRMSR_N.store(n + 1, Ordering::Release);
    serial::write_str_nowait("boot: B13-D6 win hv wrmsr msr=0x");
    write_hex_nowait(u64::from(msr));
    serial::write_str_nowait(" val=0x");
    write_hex_nowait(val);
    serial::write_byte_nowait(b'\n');
}

/// First Windows STIMER arm after EBS. Silent for Linux.
#[cfg(target_os = "uefi")]
pub(super) fn b13d6_note_win_stimer(msr: u32) {
    if !b13d6_win_post_ebs() {
        return;
    }
    if !(0x4000_00B0..=0x4000_00B7).contains(&msr) {
        return;
    }
    let idx = ((msr - 0x4000_00B0) / 2) as usize;
    let cfg = crate::devices::guest_hyperv::rdmsr(0x4000_00B0 + (idx as u32) * 2).unwrap_or(0);
    let cnt = crate::devices::guest_hyperv::rdmsr(0x4000_00B1 + (idx as u32) * 2).unwrap_or(0);
    if cfg & 1 == 0 || cnt == 0 {
        return;
    }
    if B13D6_HIT_STIMER.swap(true, Ordering::AcqRel) {
        return;
    }
    serial::write_str_nowait("boot: B13-D6 win hit stimer idx=");
    write_dec_nowait(idx as u64);
    serial::write_str_nowait(" cfg=0x");
    write_hex_nowait(cfg);
    serial::write_str_nowait(" cnt=0x");
    write_hex_nowait(cnt);
    serial::write_byte_nowait(b'\n');
}

/// First Windows post-EBS RTC IRQ 8. Silent for Linux.
#[cfg(target_os = "uefi")]
pub(super) fn b13d9_note_win_rtc_irq() {
    if !b13d6_win_post_ebs() {
        return;
    }
    if B13D9_HIT_RTC_IRQ.swap(true, Ordering::AcqRel) {
        return;
    }
    serial::write_str_nowait("boot: B13-D9 win hit rtc_irq\n");
}

/// First Windows post-EBS hit of one MMIO window or AP start.
#[cfg(target_os = "uefi")]
pub(super) fn b13d6_note_win_hit(flag: &PerGuest<AtomicBool>, what: &str) {
    if !b13d6_win_post_ebs() {
        return;
    }
    if flag.swap(true, Ordering::AcqRel) {
        return;
    }
    serial::write_str_nowait("boot: B13-D6 win hit ");
    serial::write_str_nowait(what);
    serial::write_byte_nowait(b'\n');
}

/// Compact post-EBS stop line. Printed before device reset so Hyper-V MSRs
/// are still live. Not `ISO-INSTALL-OK`.
#[cfg(target_os = "uefi")]
unsafe fn raynu_f_post_ebs_stop_summary() {
    serial::write_str_nowait("boot: B13-D6 post-ebs post_exits=");
    write_dec_nowait(u64::from(EXIT_COUNT.load(Ordering::Acquire)));
    serial::write_str_nowait(" reason=0x");
    write_hex_nowait(u64::from(LAST_EXIT_REASON.load(Ordering::Acquire)));
    serial::write_str_nowait(" rip=0x");
    write_hex_nowait(ops::vmread(GUEST_RIP).unwrap_or(0));
    serial::write_str_nowait(" gpa=0x");
    write_hex_nowait(LAST_GUEST_PHYS.load(Ordering::Acquire));
    serial::write_str_nowait(" msr=0x");
    write_hex_nowait(u64::from(LAST_GUEST_MSR.load(Ordering::Acquire)));
    serial::write_str_nowait(" port=0x");
    write_hex_nowait(u64::from(LAST_IO_PORT.load(Ordering::Acquire)));
    let kind = |i: usize| LINUX_EXIT_KIND[i].load(Ordering::Acquire);
    serial::write_str_nowait(" pre=");
    write_dec_nowait(u64::from(kind(0).saturating_add(kind(1))));
    serial::write_str_nowait(" io=");
    write_dec_nowait(u64::from(kind(2)));
    serial::write_str_nowait(" ept=");
    write_dec_nowait(u64::from(kind(3)));
    serial::write_str_nowait(" ext=");
    write_dec_nowait(u64::from(kind(4)));
    serial::write_str_nowait(" win=");
    write_dec_nowait(u64::from(kind(5)));
    serial::write_str_nowait(" hlt=");
    write_dec_nowait(u64::from(kind(6)));
    serial::write_str_nowait(" oth=");
    write_dec_nowait(u64::from(kind(7)));
    serial::write_str_nowait(" inj=");
    write_dec_nowait(u64::from(INJECT_N.load(Ordering::Acquire)));
    serial::write_str_nowait(" cr0=0x");
    write_hex_nowait(ops::vmread(GUEST_CR0).unwrap_or(0));
    serial::write_str_nowait(" cr3=0x");
    write_hex_nowait(ops::vmread(GUEST_CR3).unwrap_or(0));
    serial::write_str_nowait(" cr4=0x");
    write_hex_nowait(ops::vmread(GUEST_CR4).unwrap_or(0));
    serial::write_str_nowait(" efer=0x");
    write_hex_nowait(ops::vmread(GUEST_IA32_EFER).unwrap_or(0));
    serial::write_str_nowait(" rflags=0x");
    write_hex_nowait(ops::vmread(GUEST_RFLAGS).unwrap_or(0));
    serial::write_str_nowait(" idtr=0x");
    write_hex_nowait(ops::vmread(GUEST_IDTR_BASE).unwrap_or(0));
    let (svr, lvt, tpr, init, cur, irr) = crate::devices::lapic_virt::diag_snap();
    serial::write_str_nowait(" lapic=");
    write_hex_nowait(u64::from(svr));
    serial::write_byte_nowait(b'/');
    write_hex_nowait(u64::from(lvt));
    serial::write_byte_nowait(b'/');
    write_hex_nowait(u64::from(tpr));
    serial::write_byte_nowait(b'/');
    write_hex_nowait(u64::from(init));
    serial::write_byte_nowait(b'/');
    write_hex_nowait(u64::from(cur));
    serial::write_byte_nowait(b'/');
    write_hex_nowait(u64::from(irr));
    if crate::devices::guest_hyperv::enabled() {
        serial::write_str_nowait(" hv=");
        write_hex_nowait(crate::devices::guest_hyperv::guest_os_id());
        serial::write_byte_nowait(b'/');
        write_hex_nowait(crate::devices::guest_hyperv::hypercall_msr());
    }
    serial::write_str_nowait(" insn=");
    let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
    let cr0 = ops::vmread(GUEST_CR0).unwrap_or(0);
    let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0);
    let mut buf = [0u8; 16];
    let mut n = 0usize;
    if cr0 & GUEST_UEFI_CR0_PG != 0 {
        n = read_gva_pages(
            rip,
            &mut buf,
            cr3,
            |gpa| read_guest_pte(gpa),
            |gpa, out| copy_guest_gpa_bytes(gpa, out),
        );
    }
    if n == 0 {
        n = copy_guest_identity_bytes(rip, &mut buf);
    }
    for b in buf.iter().take(n) {
        write_hex_nowait(u64::from(*b));
        serial::write_byte_nowait(b' ');
    }
    serial::write_byte_nowait(b'\n');
    raynu_f_post_ebs_ctx_summary();
    if b13d6_win_post_ebs() {
        raynu_f_post_ebs_d8_summary();
        raynu_f_post_ebs_d10_summary();
    }
}

fn b13d7_unique(slots: &PerGuest<[AtomicU32; 12]>, n: &PerGuest<AtomicU32>, key: u32) -> bool {
    let have = n.load(Ordering::Acquire);
    if have >= 12 {
        return false;
    }
    for i in 0..have as usize {
        if slots[i].load(Ordering::Acquire) == key {
            return false;
        }
    }
    slots[have as usize].store(key, Ordering::Release);
    n.store(have + 1, Ordering::Release);
    true
}

#[cfg(target_os = "uefi")]
pub(super) fn b13d7_note_win_rt(id: crate::raynu_f::ServiceId, status: u64, name_ptr: u64) {
    if !b13d6_win_post_ebs() {
        return;
    }
    LAST_POST_EBS_RT_ID.store(id.0, Ordering::Release);
    LAST_POST_EBS_RT_STATUS.store(status, Ordering::Release);
    let n = B13D7_RT_N.load(Ordering::Acquire);
    if n >= 16 {
        return;
    }
    B13D7_RT_N.store(n + 1, Ordering::Release);
    serial::write_str_nowait("boot: B13-D7 win rt svc=");
    serial::write_str_nowait(id.name());
    serial::write_str_nowait(" id=0x");
    write_hex_nowait(u64::from(id.0));
    serial::write_str_nowait(" status=0x");
    write_hex_nowait(status);
    if (id == crate::raynu_f::ServiceId::GetVariable || id == crate::raynu_f::ServiceId::SetVariable)
        && name_ptr != 0
    {
        let mut raw = [0u8; 96];
        // SAFETY: guest halted on the RayNu-F service exit; CHAR16 name is guest RAM.
        let nread = unsafe { raynu_f_service_read(name_ptr, &mut raw) };
        serial::write_str_nowait(" var=");
        let chars = (nread / 2).min(48);
        for i in 0..chars {
            let lo = raw[i * 2];
            let hi = raw[i * 2 + 1];
            if lo == 0 && hi == 0 {
                break;
            }
            let ch = if hi == 0 && (0x20..0x7F).contains(&lo) {
                lo
            } else {
                b'?'
            };
            serial::write_byte_nowait(ch);
        }
    }
    serial::write_byte_nowait(b'\n');
}

fn b13d8_ring_slot(i: &PerGuest<AtomicU32>) -> usize {
    let n = i.fetch_add(1, Ordering::AcqRel);
    (n as usize) % 6
}

#[cfg(target_os = "uefi")]
pub(super) fn b13d8_note_win_cmos(idx: u8, val: u8, is_in: bool) {
    if !b13d6_win_post_ebs() {
        return;
    }
    let packed = u32::from(idx) | (u32::from(val) << 8) | (u32::from(is_in) << 16);
    B13D8_CMOS[b13d8_ring_slot(&B13D8_CMOS_I)].store(packed, Ordering::Release);
}

#[cfg(target_os = "uefi")]
pub(super) fn b13d8_note_win_hpet(off: u16, val: u64, is_write: bool) {
    if !b13d6_win_post_ebs() {
        return;
    }
    let slot = b13d8_ring_slot(&B13D8_HPET_I);
    let packed = u32::from(off) | (u32::from(is_write) << 16);
    B13D8_HPET_OFF[slot].store(packed, Ordering::Release);
    B13D8_HPET_VAL[slot].store(val, Ordering::Release);
}

#[cfg(target_os = "uefi")]
pub(super) fn b13d8_note_win_ioapic(sel: u8, val: u32, is_write: bool) {
    if !b13d6_win_post_ebs() {
        return;
    }
    let slot = b13d8_ring_slot(&B13D8_IOAPIC_I);
    let packed = u32::from(sel) | (u32::from(is_write) << 8);
    B13D8_IOAPIC[slot].store(packed, Ordering::Release);
    B13D8_IOAPIC_VAL[slot].store(val, Ordering::Release);
}

#[cfg(target_os = "uefi")]
pub(super) fn b13d7_note_win_pio(port: u16, is_in: bool, size: u64) {
    if !b13d6_win_post_ebs() {
        return;
    }
    let key = u32::from(port) | (u32::from(is_in) << 16) | ((size as u32 & 0xF) << 17);
    if !b13d7_unique(&B13D7_PIO, &B13D7_PIO_N, key) {
        return;
    }
    serial::write_str_nowait("boot: B13-D7 win pio port=0x");
    write_hex_nowait(u64::from(port));
    serial::write_str_nowait(" in=");
    write_dec_nowait(u64::from(is_in));
    serial::write_str_nowait(" sz=");
    write_dec_nowait(size);
    serial::write_byte_nowait(b'\n');
}

#[cfg(target_os = "uefi")]
pub(super) fn b13d7_note_win_rdmsr(msr: u32, val: u64) {
    if !b13d6_win_post_ebs() || msr == 0x10 {
        return;
    }
    if !b13d7_unique(&B13D7_RDMSR, &B13D7_RDMSR_N, msr) {
        return;
    }
    serial::write_str_nowait("boot: B13-D7 win rdmsr msr=0x");
    write_hex_nowait(u64::from(msr));
    serial::write_str_nowait(" val=0x");
    write_hex_nowait(val);
    serial::write_byte_nowait(b'\n');
}

#[cfg(target_os = "uefi")]
pub(super) fn b13d7_note_win_wrmsr(msr: u32, val: u64) {
    if !b13d6_win_post_ebs() || (0x4000_0000..=0x4000_00FF).contains(&msr) {
        return;
    }
    if !b13d7_unique(&B13D7_WRMSR, &B13D7_WRMSR_N, msr) {
        return;
    }
    serial::write_str_nowait("boot: B13-D7 win wrmsr msr=0x");
    write_hex_nowait(u64::from(msr));
    serial::write_str_nowait(" val=0x");
    write_hex_nowait(val);
    serial::write_byte_nowait(b'\n');
}

#[cfg(target_os = "uefi")]
pub(super) fn b13d7_note_win_hvcall(code: u16, rcx: u64, status: u64) {
    if !b13d6_win_post_ebs() {
        return;
    }
    let n = B13D7_HVCALL_N.load(Ordering::Acquire);
    if n >= 8 {
        return;
    }
    for i in 0..n as usize {
        if B13D7_HVCALL[i].load(Ordering::Acquire) == u32::from(code) {
            return;
        }
    }
    B13D7_HVCALL[n as usize].store(u32::from(code), Ordering::Release);
    B13D7_HVCALL_N.store(n + 1, Ordering::Release);
    serial::write_str_nowait("boot: B13-D7 win hvcall code=0x");
    write_hex_nowait(u64::from(code));
    serial::write_str_nowait(" rcx=0x");
    write_hex_nowait(rcx);
    serial::write_str_nowait(" status=0x");
    write_hex_nowait(status);
    serial::write_byte_nowait(b'\n');
}

/// Windows-only VM-exit buckets. Linux guests never increment or print.
#[cfg(target_os = "uefi")]
pub(super) unsafe fn b13d18_note_win_exit(reason: u32, qual: u64, gpa: u64) {
    if !crate::devices::guest_hyperv::windows_post_ebs() {
        return;
    }
    B13D18_XRAY_TOT.fetch_add(1, Ordering::Relaxed);
    let basic = reason & 0xFFFF;
    match basic {
        EXIT_REASON_CR_ACCESS => {
            if (qual & 0xF) == 8 {
                B13D18_XRAY_CR8.fetch_add(1, Ordering::Relaxed);
            } else {
                B13D18_XRAY_CR_OTH.fetch_add(1, Ordering::Relaxed);
            }
        }
        EXIT_REASON_TPR_BELOW_THRESHOLD => {
            B13D18_XRAY_CR8.fetch_add(1, Ordering::Relaxed);
        }
        EXIT_REASON_MSR_READ | EXIT_REASON_MSR_WRITE => {
            B13D18_XRAY_MSR.fetch_add(1, Ordering::Relaxed);
            B13D18_XRAY_LAST_MSR.store(*fgpr(2) as u32, Ordering::Relaxed);
        }
        EXIT_REASON_IO_INSTRUCTION => {
            B13D18_XRAY_IO.fetch_add(1, Ordering::Relaxed);
            B13D18_XRAY_LAST_IO_PORT.store(io_port_from_qual(qual), Ordering::Relaxed);
        }
        EXIT_REASON_APIC_WRITE | EXIT_REASON_EOI_INDUCED | EXIT_REASON_APIC_ACCESS => {
            B13D18_XRAY_EPT_APIC.fetch_add(1, Ordering::Relaxed);
        }
        EXIT_REASON_EPT_VIOLATION => {
            if (0xFEE0_0000..0xFEE0_1000).contains(&gpa) {
                B13D18_XRAY_EPT_APIC.fetch_add(1, Ordering::Relaxed);
            } else if crate::devices::guest_e1000e::covers(gpa) {
                B13D18_XRAY_EPT_E1000E.fetch_add(1, Ordering::Relaxed);
            } else if crate::devices::guest_nvme::covers(gpa) {
                B13D18_XRAY_EPT_NVME.fetch_add(1, Ordering::Relaxed);
            } else {
                B13D18_XRAY_LAST_EPT_GPA.store(gpa, Ordering::Relaxed);
                B13D18_XRAY_EPT_OTH.fetch_add(1, Ordering::Relaxed);
            }
        }
        EXIT_REASON_PREEMPTION_TIMER => {
            B13D18_XRAY_PRE.fetch_add(1, Ordering::Relaxed);
        }
        EXIT_REASON_HLT => {
            B13D18_XRAY_HLT.fetch_add(1, Ordering::Relaxed);
        }
        EXIT_REASON_EXTERNAL_INTERRUPT => {
            B13D18_XRAY_EXT.fetch_add(1, Ordering::Relaxed);
        }
        EXIT_REASON_INTERRUPT_WINDOW => {
            B13D18_XRAY_WIN.fetch_add(1, Ordering::Relaxed);
        }
        _ => {
            B13D18_XRAY_OTH.fetch_add(1, Ordering::Relaxed);
        }
    }
    b13d18_maybe_print_xray();
}

#[cfg(target_os = "uefi")]
fn b13d18_maybe_print_xray() {
    if !crate::devices::guest_hyperv::windows_post_ebs() {
        return;
    }
    let hz = crate::boot::raynu_f_flag::tsc_hz();
    let hz = if hz < 1_000_000 { 2_000_000_000 } else { hz };
    let now = cpu::rdtsc();
    let last = B13D18_XRAY_LAST_TSC.load(Ordering::Relaxed);
    if last != 0 && now.wrapping_sub(last) < hz.saturating_mul(10) {
        return;
    }
    if B13D18_XRAY_LAST_TSC
        .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let tot = B13D18_XRAY_TOT.swap(0, Ordering::Relaxed);
    let cr8 = B13D18_XRAY_CR8.swap(0, Ordering::Relaxed);
    let msr = B13D18_XRAY_MSR.swap(0, Ordering::Relaxed);
    let io = B13D18_XRAY_IO.swap(0, Ordering::Relaxed);
    let apic = B13D18_XRAY_EPT_APIC.swap(0, Ordering::Relaxed);
    let e1000e = B13D18_XRAY_EPT_E1000E.swap(0, Ordering::Relaxed);
    let nvme = B13D18_XRAY_EPT_NVME.swap(0, Ordering::Relaxed);
    let ept = B13D18_XRAY_EPT_OTH.swap(0, Ordering::Relaxed);
    let pre = B13D18_XRAY_PRE.swap(0, Ordering::Relaxed);
    let hlt = B13D18_XRAY_HLT.swap(0, Ordering::Relaxed);
    let ext = B13D18_XRAY_EXT.swap(0, Ordering::Relaxed);
    let win = B13D18_XRAY_WIN.swap(0, Ordering::Relaxed);
    let oth = B13D18_XRAY_OTH.swap(0, Ordering::Relaxed);
    let cro = B13D18_XRAY_CR_OTH.swap(0, Ordering::Relaxed);
    let lmsr = B13D18_XRAY_LAST_MSR.load(Ordering::Relaxed);
    let lgpa = B13D18_XRAY_LAST_EPT_GPA.load(Ordering::Relaxed);
    let lport = B13D18_XRAY_LAST_IO_PORT.load(Ordering::Relaxed);
    let (tx, tso, held, rx, rdrop, irq) = crate::devices::guest_e1000e::stats_snapshot();
    let dtx = tx.wrapping_sub(B13D18_XRAY_NET_TX.swap(tx, Ordering::Relaxed));
    let dtso = tso.wrapping_sub(B13D18_XRAY_NET_TSO.swap(tso, Ordering::Relaxed));
    let dheld = held.wrapping_sub(B13D18_XRAY_NET_HELD.swap(held, Ordering::Relaxed));
    let drx = rx.wrapping_sub(B13D18_XRAY_NET_RX.swap(rx, Ordering::Relaxed));
    let drdrop = rdrop.wrapping_sub(B13D18_XRAY_NET_RDROP.swap(rdrop, Ordering::Relaxed));
    let dirq = irq.wrapping_sub(B13D18_XRAY_NET_IRQ.swap(irq, Ordering::Relaxed));
    serial::write_str_nowait("boot: B13-D18 win xray tot=");
    write_dec_nowait(tot);
    serial::write_str_nowait(" cr8=");
    write_dec_nowait(cr8);
    serial::write_str_nowait(" msr=");
    write_dec_nowait(msr);
    serial::write_str_nowait(" io=");
    write_dec_nowait(io);
    serial::write_str_nowait(" apic=");
    write_dec_nowait(apic);
    serial::write_str_nowait(" e1000e=");
    write_dec_nowait(e1000e);
    serial::write_str_nowait(" nvme=");
    write_dec_nowait(nvme);
    serial::write_str_nowait(" ept=");
    write_dec_nowait(ept);
    serial::write_str_nowait(" pre=");
    write_dec_nowait(pre);
    serial::write_str_nowait(" hlt=");
    write_dec_nowait(hlt);
    serial::write_str_nowait(" ext=");
    write_dec_nowait(ext);
    serial::write_str_nowait(" win=");
    write_dec_nowait(win);
    serial::write_str_nowait(" oth=");
    write_dec_nowait(oth);
    serial::write_str_nowait(" cro=");
    write_dec_nowait(cro);
    serial::write_str_nowait(" lmsr=0x");
    write_hex_nowait(u64::from(lmsr));
    serial::write_str_nowait(" lgpa=0x");
    write_hex_nowait(lgpa);
    serial::write_str_nowait(" lport=0x");
    write_hex_nowait(u64::from(lport));
    serial::write_str_nowait(" | net tx=");
    write_dec_nowait(dtx);
    serial::write_str_nowait(" tso=");
    write_dec_nowait(dtso);
    serial::write_str_nowait(" held=");
    write_dec_nowait(dheld);
    serial::write_str_nowait(" rx=");
    write_dec_nowait(drx);
    serial::write_str_nowait(" rdrop=");
    write_dec_nowait(drdrop);
    serial::write_str_nowait(" irq=");
    write_dec_nowait(dirq);
    serial::write_byte_nowait(b'\n');
}

#[cfg(target_os = "uefi")]
unsafe fn raynu_f_read_gva16(addr: u64, buf: &mut [u8; 16]) -> usize {
    let cr0 = ops::vmread(GUEST_CR0).unwrap_or(0);
    let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0);
    let mut n = 0usize;
    if cr0 & GUEST_UEFI_CR0_PG != 0 {
        n = read_gva_pages(
            addr,
            buf,
            cr3,
            |gpa| read_guest_pte(gpa),
            |gpa, out| copy_guest_gpa_bytes(gpa, out),
        );
    }
    if n == 0 {
        n = copy_guest_identity_bytes(addr, buf);
    }
    n
}

#[cfg(target_os = "uefi")]
unsafe fn raynu_f_post_ebs_ctx_summary() {
    serial::write_str_nowait("boot: B13-D7 post-ebs-ctx last_rt=0x");
    write_hex_nowait(u64::from(LAST_POST_EBS_RT_ID.load(Ordering::Acquire)));
    serial::write_str_nowait("/0x");
    write_hex_nowait(LAST_POST_EBS_RT_STATUS.load(Ordering::Acquire));
    serial::write_str_nowait(" rax=0x");
    write_hex_nowait(*fgpr(0));
    serial::write_str_nowait(" rcx=0x");
    write_hex_nowait(*fgpr(2));
    serial::write_str_nowait(" rdx=0x");
    write_hex_nowait(*fgpr(3));
    serial::write_str_nowait(" rbx=0x");
    write_hex_nowait(*fgpr(1));
    serial::write_str_nowait(" rsp=0x");
    let rsp = ops::vmread(GUEST_RSP).unwrap_or(0);
    write_hex_nowait(rsp);
    serial::write_str_nowait(" rdi=0x");
    write_hex_nowait(*fgpr(5));
    serial::write_str_nowait(" r8=0x");
    write_hex_nowait(*fgpr(7));
    serial::write_str_nowait(" r9=0x");
    write_hex_nowait(*fgpr(8));
    let rip = ops::vmread(GUEST_RIP).unwrap_or(0);
    serial::write_str_nowait(" code_pre=");
    let mut pre = [0u8; 16];
    let np = raynu_f_read_gva16(rip.wrapping_sub(16), &mut pre);
    for b in pre.iter().take(np) {
        write_hex_nowait(u64::from(*b));
        serial::write_byte_nowait(b' ');
    }
    serial::write_str_nowait("code_post=");
    let mut post = [0u8; 16];
    let nq = raynu_f_read_gva16(rip.wrapping_add(16), &mut post);
    for b in post.iter().take(nq) {
        write_hex_nowait(u64::from(*b));
        serial::write_byte_nowait(b' ');
    }
    serial::write_str_nowait("stk=");
    let mut stk = [0u8; 48];
    let cr0 = ops::vmread(GUEST_CR0).unwrap_or(0);
    let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0);
    let mut ns = 0usize;
    if cr0 & GUEST_UEFI_CR0_PG != 0 {
        ns = read_gva_pages(
            rsp,
            &mut stk,
            cr3,
            |gpa| read_guest_pte(gpa),
            |gpa, out| copy_guest_gpa_bytes(gpa, out),
        );
    }
    if ns == 0 {
        ns = copy_guest_identity_bytes(rsp, &mut stk);
    }
    let words = (ns / 8).min(6);
    for i in 0..words {
        let mut w = [0u8; 8];
        w.copy_from_slice(&stk[i * 8..i * 8 + 8]);
        write_hex_nowait(u64::from_le_bytes(w));
        serial::write_byte_nowait(b' ');
    }
    serial::write_byte_nowait(b'\n');
}

#[cfg(target_os = "uefi")]
unsafe fn raynu_f_read_gva(addr: u64, buf: &mut [u8]) -> usize {
    let cr0 = ops::vmread(GUEST_CR0).unwrap_or(0);
    let cr3 = ops::vmread(GUEST_CR3).unwrap_or(0);
    let mut n = 0usize;
    if cr0 & GUEST_UEFI_CR0_PG != 0 {
        n = read_gva_pages(
            addr,
            buf,
            cr3,
            |gpa| read_guest_pte(gpa),
            |gpa, out| copy_guest_gpa_bytes(gpa, out),
        );
    }
    if n == 0 {
        n = copy_guest_identity_bytes(addr, buf);
    }
    n
}

#[cfg(target_os = "uefi")]
unsafe fn raynu_f_print_stk_words(rsp: u64, start: usize, end: usize) {
    let mut stk = [0u8; 256];
    let ns = raynu_f_read_gva(rsp, &mut stk);
    let words = (ns / 8).min(32);
    for i in start..end.min(words) {
        let mut w = [0u8; 8];
        w.copy_from_slice(&stk[i * 8..i * 8 + 8]);
        write_hex_nowait(u64::from_le_bytes(w));
        serial::write_byte_nowait(b' ');
    }
}

#[cfg(target_os = "uefi")]
fn b13d8_ring_range(i: u32) -> (usize, usize) {
    if i <= 6 {
        (0, i as usize)
    } else {
        ((i as usize) % 6, 6)
    }
}

#[cfg(target_os = "uefi")]
unsafe fn raynu_f_post_ebs_d8_summary() {
    let rsp = ops::vmread(GUEST_RSP).unwrap_or(0);
    serial::write_str_nowait("boot: B13-D8 post-ebs-stk1 ");
    raynu_f_print_stk_words(rsp, 6, 18);
    serial::write_byte_nowait(b'\n');
    serial::write_str_nowait("boot: B13-D8 post-ebs-stk2 ");
    raynu_f_print_stk_words(rsp, 18, 32);
    serial::write_byte_nowait(b'\n');
    serial::write_str_nowait("boot: B13-D8 post-ebs-dev cmos=");
    let (c0, cn) = b13d8_ring_range(B13D8_CMOS_I.load(Ordering::Acquire));
    for k in 0..cn {
        let packed = B13D8_CMOS[(c0 + k) % 6].load(Ordering::Acquire);
        write_hex_nowait(u64::from(packed & 0xFF));
        serial::write_byte_nowait(b':');
        write_hex_nowait(u64::from((packed >> 8) & 0xFF));
        serial::write_byte_nowait(b'/');
        write_dec_nowait(u64::from((packed >> 16) & 1));
        serial::write_byte_nowait(b',');
    }
    serial::write_str_nowait(" hpet=");
    let (h0, hn) = b13d8_ring_range(B13D8_HPET_I.load(Ordering::Acquire));
    for k in 0..hn {
        let slot = (h0 + k) % 6;
        let packed = B13D8_HPET_OFF[slot].load(Ordering::Acquire);
        write_hex_nowait(u64::from(packed & 0xFFFF));
        serial::write_byte_nowait(b':');
        write_hex_nowait(B13D8_HPET_VAL[slot].load(Ordering::Acquire));
        serial::write_byte_nowait(b'/');
        serial::write_byte_nowait(if (packed >> 16) & 1 != 0 { b'w' } else { b'r' });
        serial::write_byte_nowait(b',');
    }
    serial::write_str_nowait(" ioapic=");
    let (i0, inn) = b13d8_ring_range(B13D8_IOAPIC_I.load(Ordering::Acquire));
    for k in 0..inn {
        let slot = (i0 + k) % 6;
        let packed = B13D8_IOAPIC[slot].load(Ordering::Acquire);
        write_hex_nowait(u64::from(packed & 0xFF));
        serial::write_byte_nowait(b':');
        write_hex_nowait(u64::from(B13D8_IOAPIC_VAL[slot].load(Ordering::Acquire)));
        serial::write_byte_nowait(b'/');
        serial::write_byte_nowait(if (packed >> 8) & 1 != 0 { b'w' } else { b'r' });
        serial::write_byte_nowait(b',');
    }
    serial::write_byte_nowait(b'\n');
}

/// Per-vCPU Windows post-EBS stop lines. Silent for Linux.
#[cfg(target_os = "uefi")]
unsafe fn raynu_f_post_ebs_d10_summary() {
    let s = slot::current();
    for v in 0..slot::vcpus() {
        let snap = crate::devices::lapic_virt::diag_snap_vcpu(s, v);
        serial::write_str_nowait("boot: B13-D10 post-ebs-vcpu v=");
        write_dec_nowait(v as u64);
        serial::write_str_nowait(" rip=0x");
        write_hex_nowait(VCPU_LAST_RIP.at(s, v).load(Ordering::Acquire));
        serial::write_str_nowait(" rsp=0x");
        write_hex_nowait(VCPU_LAST_RSP.at(s, v).load(Ordering::Acquire));
        serial::write_str_nowait(" rflags=0x");
        write_hex_nowait(VCPU_LAST_RFLAGS.at(s, v).load(Ordering::Acquire));
        serial::write_str_nowait(" cr3=0x");
        write_hex_nowait(VCPU_LAST_CR3.at(s, v).load(Ordering::Acquire));
        serial::write_str_nowait(" reason=0x");
        write_hex_nowait(u64::from(VCPU_LAST_REASON.at(s, v).load(Ordering::Acquire)));
        serial::write_str_nowait(" exits=");
        write_dec_nowait(u64::from(VCPU_EXITS.at(s, v).load(Ordering::Acquire)));
        serial::write_str_nowait(" hlt=");
        write_dec_nowait(u64::from(VCPU_HLTS.at(s, v).load(Ordering::Acquire)));
        serial::write_str_nowait(" inj=");
        write_dec_nowait(u64::from(VCPU_INJECTS.at(s, v).load(Ordering::Acquire)));
        serial::write_str_nowait(" lapic=");
        write_hex_nowait(u64::from(snap.svr));
        serial::write_byte_nowait(b'/');
        write_hex_nowait(u64::from(snap.lvt_timer));
        serial::write_byte_nowait(b'/');
        write_hex_nowait(u64::from(snap.tpr));
        serial::write_byte_nowait(b'/');
        write_hex_nowait(u64::from(snap.isr_hi));
        serial::write_byte_nowait(b'/');
        write_hex_nowait(u64::from(snap.irr_hi));
        serial::write_byte_nowait(b'/');
        write_hex_nowait(u64::from(snap.ldr));
        serial::write_byte_nowait(b'/');
        write_hex_nowait(u64::from(snap.dfr));
        serial::write_byte_nowait(b'\n');
    }
    serial::write_str_nowait("boot: B13-D10 post-ebs-ipi ipi=");
    let (ipi, ipi_n) = crate::devices::lapic_virt::ipi_ring_snap();
    let ipi_count = if ipi_n <= 8 { ipi_n as usize } else { 8 };
    for k in 0..ipi_count {
        let (src, hi, lo, mask) = ipi[k];
        write_dec_nowait(u64::from(src));
        serial::write_byte_nowait(b':');
        write_hex_nowait(u64::from(hi));
        serial::write_byte_nowait(b':');
        write_hex_nowait(u64::from(lo));
        serial::write_str_nowait("->");
        write_hex_nowait(u64::from(mask));
        serial::write_byte_nowait(b',');
    }
    serial::write_str_nowait(" inj=");
    let (inj, inj_n) = b13d10_inject_snap();
    let inj_count = if inj_n <= 8 { inj_n as usize } else { 8 };
    for k in 0..inj_count {
        let (vcpu, vec) = inj[k];
        write_hex_nowait(u64::from(vec));
        serial::write_byte_nowait(b'@');
        write_dec_nowait(u64::from(vcpu));
        serial::write_byte_nowait(b',');
    }
    serial::write_byte_nowait(b'\n');
}
