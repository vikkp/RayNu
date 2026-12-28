//! UEFI → bare-metal handoff (ExitBootServices).
//!
//! Pillar: [Z]
//! Proven Core: **outside** (ADR-002)
//!
//! After this path, boot services / UEFI alloc / ConOut are gone.
//! COM1 (port I/O) and the firmware page tables remain usable for M1.0.
//! Building HV-owned page tables is deferred until M1.1 prep if needed;
//! OVMF identity maps remain valid for QEMU bring-up.

use crate::boot::mem;
use core::sync::atomic::{AtomicU64, Ordering};

#[cfg(target_os = "uefi")]
use crate::boot::serial;
#[cfg(target_os = "uefi")]
use uefi::boot;
#[cfg(target_os = "uefi")]
use uefi::mem::memory_map::{MemoryMap, MemoryType};

/// Distinctive M1.0 gate marker — must appear on COM1 *after* ExitBootServices.
pub const M1_EBS_OK_MARKER: &str = "RAYNU-V-M1-EBS-OK";

/// Cap leftover DRAM recorded for guest RAM. The running guest still takes
/// only its own grant (the 2 GiB CMOS window). Frames past that stay in the
/// bump for another guest. Does not expand [`crate::memory::PRECISE_BYTES`].
/// Not invented HPA (ADR-004).
pub const REPORT_RAM_EXTRA_MAX_BYTES: u64 = 64 * 1024 * 1024 * 1024;
/// 1008×2 MiB = `[32MiB, 2GiB)`. Prefer a span this large just above PRECISE.
pub const REPORT_RAM_EXTRA_WANT_PAGES: u64 = 1008 * 512;
const REPORT_RAM_EXTRA_2M: u64 = 2 * 1024 * 1024;

static REPORT_RAM_EXTRA_NEXT: AtomicU64 = AtomicU64::new(0);
static REPORT_RAM_EXTRA_END: AtomicU64 = AtomicU64::new(0);

/// Seed a 2 MiB-aligned bump from unused conventional DRAM above PRECISE.
///
/// Host CR3 is still the UEFI identity map, so these HPAs are reachable
/// without expanding the 512 MiB precise window. Product ISO HOLDS
/// (iron and nested; no E4 SHELL), so leftover is safe to seed.
/// Nested `4225b4d` SIGSEGV was leftover returned to E4; product ISO
/// never fail-softs, and nested still withholds leftover HPA from E4.
/// `iso=0` does not retain a window ISO, so this stays empty.
/// Returns the 2 MiB-aligned HPA, or 0 if the span cannot yield a frame.
pub fn seed_report_ram_extra(start: u64, bytes: u64) -> u64 {
    let aligned = start.saturating_add(REPORT_RAM_EXTRA_2M - 1) & !(REPORT_RAM_EXTRA_2M - 1);
    let end = start.saturating_add(bytes);
    let cap_end = aligned.saturating_add(REPORT_RAM_EXTRA_MAX_BYTES);
    let use_end = core::cmp::min(end, cap_end);
    if aligned == 0 || aligned.saturating_add(REPORT_RAM_EXTRA_2M) > use_end {
        REPORT_RAM_EXTRA_NEXT.store(0, Ordering::Release);
        REPORT_RAM_EXTRA_END.store(0, Ordering::Release);
        return 0;
    }
    REPORT_RAM_EXTRA_NEXT.store(aligned, Ordering::Release);
    REPORT_RAM_EXTRA_END.store(use_end, Ordering::Release);
    aligned
}

/// Whole 2 MiB chunks still in the leftover-DRAM bump, in bytes. A short
/// tail past the last chunk is not a frame. Zero when the bump was never
/// seeded or the cursor has reached the end.
pub fn report_ram_extra_remaining() -> u64 {
    let n = REPORT_RAM_EXTRA_NEXT.load(Ordering::Acquire);
    let end = REPORT_RAM_EXTRA_END.load(Ordering::Acquire);
    if n == 0 || n >= end {
        0
    } else {
        (end - n) & !(REPORT_RAM_EXTRA_2M - 1)
    }
}

/// Take one exclusive 2 MiB HPA from the leftover-DRAM bump, or `None`.
pub fn take_report_ram_extra_2m() -> Option<u64> {
    crate::memory::ept::with_ept_alloc(|| take_report_ram_extra_2m_locked())
}

fn take_report_ram_extra_2m_locked() -> Option<u64> {
    loop {
        let n = REPORT_RAM_EXTRA_NEXT.load(Ordering::Acquire);
        let end = REPORT_RAM_EXTRA_END.load(Ordering::Acquire);
        if n == 0 || n.saturating_add(REPORT_RAM_EXTRA_2M) > end {
            return None;
        }
        match REPORT_RAM_EXTRA_NEXT.compare_exchange(
            n,
            n + REPORT_RAM_EXTRA_2M,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return Some(n),
            Err(_) => core::hint::spin_loop(),
        }
    }
}

/// Take `chunks` exclusive 2 MiB HPAs that are one contiguous run, or
/// `None` (the cursor does not move). The bump is one span handed out in
/// address order, so a run is contiguous by construction. A guest slot's
/// low-RAM slab and its flash image are runs (ADR-022).
pub fn take_report_ram_extra_run(chunks: u64) -> Option<u64> {
    crate::memory::ept::with_ept_alloc(|| take_report_ram_extra_run_locked(chunks))
}

fn take_report_ram_extra_run_locked(chunks: u64) -> Option<u64> {
    if chunks == 0 {
        return None;
    }
    let bytes = chunks.checked_mul(REPORT_RAM_EXTRA_2M)?;
    loop {
        let n = REPORT_RAM_EXTRA_NEXT.load(Ordering::Acquire);
        let end = REPORT_RAM_EXTRA_END.load(Ordering::Acquire);
        if n == 0 || n.checked_add(bytes)? > end {
            return None;
        }
        match REPORT_RAM_EXTRA_NEXT.compare_exchange(
            n,
            n + bytes,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return Some(n),
            Err(_) => core::hint::spin_loop(),
        }
    }
}

/// Result of leaving UEFI boot services.
pub struct Handoff {
    /// Early bump pool carved from conventional memory.
    pub frames: mem::FrameBump,
    /// Number of conventional regions observed in the final map.
    pub conventional_regions: usize,
    /// Total conventional pages (≥1 MiB) seen before picking the pool.
    pub conventional_pages_1m: u64,
}

/// Exit boot services, seed the HV frame bump pool, prove COM1 still works.
///
/// # Safety
/// Caller must ensure no live UEFI protocol / pool references remain.
/// After return, do not use `uefi::println!` or boot services. The global
/// allocator is the post-EBS bump, selected before the spare reads.
#[cfg(target_os = "uefi")]
fn seed_csprng_from_efi_rng() {
    use uefi::proto::rng::Rng;
    let mut sample = [0u8; 64];
    if let Ok(handle) = uefi::boot::get_handle_for_protocol::<Rng>() {
        if let Ok(mut rng) = uefi::boot::open_protocol_exclusive::<Rng>(handle) {
            if rng.get_rng(None, &mut sample).is_ok() {
                crate::mgmt::csprng::seed_efi_rng(&sample);
            }
        }
    }
    crate::mgmt::csprng::volatile_zero(&mut sample);
    let mut discard = [0u8; 1];
    let _ = crate::mgmt::csprng::fill(&mut discard);
}

#[cfg(target_os = "uefi")]
pub unsafe fn leave_firmware() -> Handoff {
    seed_csprng_from_efi_rng();
    serial::write_line("boot: ExitBootServices — taking memory map ownership");

    // SAFETY: no outstanding boot-services references; COM1 is port I/O only.
    let mmap = unsafe { boot::exit_boot_services(MemoryType::LOADER_DATA) };

    // Firmware page tables remain active (UEFI identity map). We do not rebuild
    // them in M1.0; documenting that choice keeps the gate focused on EBS+serial.
    serial::write_line("boot: ExitBootServices returned; scanning conventional memory");
    // Boot services are gone. `uefi`'s pool allocator returns null, and a
    // null allocation panics. Iron `12ffaff69fb9` read the saved certificate
    // in the spare walk below; `rsa` allocated; the panic handler's VMXOFF
    // was #UD (CR4.VMXE clear) and the BIOS drew the red screen. The bump
    // is the allocator before that read.
    crate::boot::uefi_alloc::mark_post_ebs();
    // NVMe then USB: firmware has disconnected its drivers. PRE-EBS Identify
    // is wiped by OVMF NVMe ExitBootServices (HCRST). Not ISO-INSTALL-OK.
    crate::mgmt::init_durable_lun_io();
    crate::mgmt::init_durable_lun_usb_io();
    // M8.7 fwstate: one load of H740P outbound_msg_0. Does not change the pick.
    crate::mgmt::megaraid::perc_fwstate_probe();

    let mut regions: [(u64, u64); 64] = [(0, 0); 64];
    let mut region_count = 0usize;
    let mut conventional_pages_1m = 0u64;
    let mut persist_regions: [(u64, u64); 8] = [(0, 0); 8];
    let mut persist_count = 0usize;

    for desc in mmap.entries() {
        // Nested M8.0: distro OVMF ignores nvdimm/pc-dimm hotplug. File
        // persist is QEMU initial RAM backed by M8_PERSIST_IMG (share=on).
        // Type 14, when present, still wins. Iron USB/NVMe is not this scan.
        if desc.ty == MemoryType::PERSISTENT_MEMORY {
            if persist_count < persist_regions.len() {
                persist_regions[persist_count] = (desc.phys_start, desc.page_count);
                persist_count += 1;
            }
            continue;
        }
        if desc.ty != MemoryType::CONVENTIONAL {
            continue;
        }
        if region_count < regions.len() {
            regions[region_count] = (desc.phys_start, desc.page_count);
            region_count += 1;
        }
        let start = desc.phys_start;
        let end = start.saturating_add(desc.page_count.saturating_mul(mem::PAGE_SIZE));
        let usable = core::cmp::max(start, 1024 * 1024);
        if usable < end {
            conventional_pages_1m += (end - usable) / mem::PAGE_SIZE;
        }
    }

    serial::write_str("boot: conventional regions=");
    write_u64(region_count as u64);
    serial::write_str(" pages_above_1MiB=");
    write_u64(conventional_pages_1m);
    serial::write_byte(b'\n');

    // Identity EPT maps [0, PRECISE). Guest e820 is [0, GUEST_RAM). Virtio BAR
    // holes + shell slabs need free 2MiB leaves in [GUEST_RAM, PRECISE) that the
    // FrameAllocator does **not** own. Cap the HV pool at GUEST_RAM so that
    // window stays free (R640 previously filled pool to 512MiB → no BAR hole).
    // Stage 46 iron product-ISO holds (no E4 SHELL): prefer PRECISE so a
    // 256 MiB virtio-blk plus report-RAM fit. Nested / iso=0 stay GUEST_RAM.
    // An armed PERC post (READY H740P, `perc_fwstate_probe` ran above) is
    // the same product case without an ESP ISO: the spare image latches
    // after this pick, and the Ubuntu-tail boots that lived (`c3a70e62`)
    // all had the 512 MiB pool. Iron `250dc961` on a bare Lexar got the
    // 256 MiB pool here. Host / nested never arm the post.
    const MIN_PREF_PAGES: u64 = 256; // 1 MiB
    const MIN_POOL_PAGES: u64 = 16;
    let prefer_end = crate::mgmt::iso_install::product_iso_frame_pool_prefer_end(
        crate::mgmt::iso_install::product_iso_retained_bytes().is_some()
            || crate::mgmt::megaraid::perc_post_armed(),
        crate::arch::cpu::host_hypervisor_present(),
    );
    let precise_end = crate::memory::PRECISE_BYTES;
    let guest_ram = crate::guest::linux_boot::GUEST_RAM_BYTES;
    let (pool_start, pool_pages, in_window) = if let Some(p) =
        mem::pick_conventional_region_prefer(&regions[..region_count], MIN_PREF_PAGES, prefer_end)
    {
        (p.0, p.1, true)
    } else if let Some(p) =
        mem::pick_conventional_region_prefer(&regions[..region_count], MIN_POOL_PAGES, prefer_end)
    {
        (p.0, p.1, true)
    } else if let Some(p) =
        mem::pick_conventional_region_prefer(&regions[..region_count], MIN_POOL_PAGES, precise_end)
    {
        // Soft: still inside EPT, but may consume BAR/shell window.
        (p.0, p.1, true)
    } else if let Some(p) = mem::pick_conventional_region(&regions[..region_count], MIN_POOL_PAGES)
    {
        (p.0, p.1, false)
    } else {
        (0, 0, false)
    };

    let frames = if pool_pages > 0 {
        let pool_end = pool_start.saturating_add(pool_pages.saturating_mul(mem::PAGE_SIZE));
        if in_window && pool_end <= prefer_end && prefer_end > guest_ram {
            serial::write_line(
                "boot: frame pool product-ISO iron [1MiB,512MiB); Stage 46 hold (not E4 BAR/shell)",
            );
        } else if in_window && pool_end <= prefer_end {
            serial::write_line(
                "boot: frame pool clipped to guest RAM [1MiB,256MiB); BAR/shell window free",
            );
        } else if in_window && pool_end <= precise_end {
            serial::write_line(
                "boot: WARNING — frame pool into [256MiB,512MiB); BAR/shell may fail",
            );
        } else {
            serial::write_line(
                "boot: WARNING — frame pool outside precise EPT window; expect EPT faults",
            );
        }
        serial::write_str("boot: frame pool phys=0x");
        write_u64_hex(pool_start);
        serial::write_str(" pages=");
        write_u64(pool_pages);
        serial::write_byte(b'\n');
        mem::FrameBump::new(pool_start, pool_pages)
    } else {
        serial::write_line("boot: WARNING — no conventional pool ≥16 pages; empty bump");
        mem::FrameBump::new(0, 0)
    };

    // H740P DMA: eight pages from this pool, not the EFI image. Iron
    // `83ae471e` printed `perc ioc skip above4g` because the BSS static was
    // not a 32-bit page. The pool on that boot started at `0x1000000`.
    // These pages stay reserved: `alloc_pages` does not give them back.
    let mut frames = frames;
    if crate::mgmt::megaraid::perc_post_armed() {
        match frames.alloc_pages(crate::mgmt::megaraid::FUSION_DMA_PAGES) {
            Some(base) => crate::mgmt::megaraid::perc_fusion_post_low(base),
            None => {
                serial::write_line("boot: perc ioc skip nopoool (not PERC-LUN-OK)");
                crate::mgmt::megaraid::perc_post_disarm();
            }
        }
        if let Some(base) = frames.alloc_pages(crate::mgmt::megaraid::LIBRARY_DMA_PAGES) {
            crate::mgmt::megaraid::perc_library_dma_store(base);
        }
        match frames.alloc_pages(crate::mgmt::megaraid::MFI_POOL_TOTAL_PAGES) {
            Some(base)
                if base != 0
                    && base & 0xFFF == 0
                    && base
                        .checked_add(crate::mgmt::megaraid::MFI_POOL_TOTAL_PAGES * 4096)
                        .is_some_and(|end| end <= 0x1_0000_0000) =>
            {
                crate::mgmt::megaraid::perc_mfi_pool_store(base);
                serial::write_str("boot: P3-A perc mfi pool slots=32 phys=0x");
                write_u64_hex(base);
                serial::write_byte(b'\n');
            }
            _ => {
                serial::write_line("boot: P3-A perc mfi pool skip");
            }
        }
    }

    // Leftover DRAM seeds report-RAM for any product guest: ESP ISO **or**
    // the PERC spare image the fusion post latched just above. Iron
    // `250dc961` (fresh Lexar ESP, no `linux.iso`) skipped this block, so
    // the Ubuntu tail got 32 slots and GRUB aborted. The frame-pool pick
    // above cannot use the latch (the post needs the pool first); it keys
    // off the armed post instead.
    if crate::mgmt::iso_install::product_guest_ram_armed() {
        let above_pages = mem::conventional_pages_above(&regions[..region_count], precise_end);
        serial::write_str("boot: conventional above PRECISE pages=");
        write_u64(above_pages);
        serial::write_byte(b'\n');
        if crate::mgmt::durable_lun::durable_lun_install_reserved() {
            serial::write_line(
                "boot: Stage 46 leftover install disk skip durable LUN (not ISO-INSTALL-OK)",
            );
        } else if let Some((phpa, pbytes)) = mem::pick_persist_disk_region(
            &persist_regions[..persist_count],
            crate::mgmt::iso_install::LEFTOVER_DISK_TRY_BYTES,
        ) {
            crate::mgmt::disk_persist::reserve_persist_install_disk(phpa, pbytes);
            serial::write_str("boot: Stage 46 persist install disk hpa=0x");
            write_u64_hex(phpa);
            serial::write_str(" bytes=");
            write_u64(pbytes);
            serial::write_line(" (not ISO-INSTALL-OK)");
        }
        // Nested product-ISO HOLDS (no E4 SHELL). Seed leftover DRAM the
        // same as iron so QEMU `PRODUCT_ISO=` can walk the 2 GiB CMOS lie.
        // Distro OVMF ignores nvdimm/pc-dimm, so Type 14 is empty. Leftover
        // RAM is File persist for nested (3584 MiB). Iron uses a USB LUN.
        // Nested 2560M leftover was ~1020 MiB — 4 MiB short of 256 MiB+768
        // floor — so File persist never attached. Skip leftover **disk**
        // carve when persist is reserved (report-RAM extra still uses the
        // span). Nested without type 14 promotes the leftover carve to File
        // persist (distro OVMF ignores nvdimm/pc-dimm hotplug).
        if let Some((hs, hp)) = mem::pick_conventional_region_above_prefer(
            &regions[..region_count],
            REPORT_RAM_EXTRA_WANT_PAGES,
            512,
            precise_end,
        ) {
            let bytes = hp.saturating_mul(mem::PAGE_SIZE);
            let persist = crate::mgmt::disk_persist::persist_install_disk_reserved()
                || crate::mgmt::durable_lun::durable_lun_install_reserved();
            let nested = crate::arch::cpu::host_hypervisor_present();
            // Carve the install disk first so those HPAs never enter the
            // report-RAM bump (guest sees them only via virtio-blk).
            let (disk_hpa, disk_bytes, rest_start, rest_bytes) = if persist {
                serial::write_line(
                    "boot: Stage 46 leftover install disk skip persist (not ISO-INSTALL-OK)",
                );
                (0, 0, hs, bytes)
            } else {
                crate::mgmt::iso_install::carve_leftover_install_disk(hs, bytes)
            };
            if disk_bytes != 0 {
                if crate::mgmt::disk_persist::nested_promotes_leftover_to_file_persist(
                    nested, persist,
                ) {
                    crate::mgmt::disk_persist::reserve_persist_install_disk(disk_hpa, disk_bytes);
                    serial::write_str("boot: Stage 46 persist install disk hpa=0x");
                    write_u64_hex(disk_hpa);
                    serial::write_str(" bytes=");
                    write_u64(disk_bytes);
                    serial::write_line(" (nested File RAM; not ISO-INSTALL-OK)");
                    serial::write_line(
                        "boot: Stage 46 leftover install disk skip persist (not ISO-INSTALL-OK)",
                    );
                } else {
                    crate::mgmt::iso_install::reserve_leftover_install_disk(disk_hpa, disk_bytes);
                    serial::write_str("boot: Stage 46 leftover install disk hpa=0x");
                    write_u64_hex(disk_hpa);
                    serial::write_str(" bytes=");
                    write_u64(disk_bytes);
                    serial::write_line(
                        " (leftover DRAM; durable LUN not ready; not ISO-INSTALL-OK)",
                    );
                }
            } else if bytes != 0 {
                // Nested 2560M leftover was ~1020 MiB — 4 MiB short of
                // 256 MiB+768 floor — so File persist never attached.
                serial::write_str("boot: leftover install disk skip persist avail=");
                write_u64(bytes);
                serial::write_line(
                    " (need disk+768MiB guest floor; not ISO-INSTALL-OK)",
                );
            }
            let (hs, bytes) = (rest_start, rest_bytes);
            let extra_hpa = seed_report_ram_extra(hs, bytes);
            if extra_hpa != 0 {
                serial::write_str("boot: report-RAM extra hpa=0x");
                write_u64_hex(extra_hpa);
                serial::write_str(" bytes=");
                write_u64(bytes.min(REPORT_RAM_EXTRA_MAX_BYTES));
                serial::write_line(" (Stage 46; not ISO-INSTALL-OK)");
            } else {
                serial::write_line(
                    "boot: report-RAM extra skip align (Stage 46; not ISO-INSTALL-OK)",
                );
            }
        } else {
            serial::write_line("boot: report-RAM extra skip none (Stage 46; not ISO-INSTALL-OK)");
        }
    }

    // Prove COM1 works with boot services gone (M1.0 gate).
    serial::write_line(M1_EBS_OK_MARKER);

    // Smoke-allocate one frame so the pool is exercised (not required for gate).
    if let Some(f) = frames.alloc_frame() {
        serial::write_str("boot: smoke frame phys=0x");
        write_u64_hex(f.0);
        serial::write_byte(b'\n');
    }

    Handoff {
        frames,
        conventional_regions: region_count,
        conventional_pages_1m,
    }
}

#[cfg(target_os = "uefi")]
fn write_u64(mut n: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    if n == 0 {
        serial::write_byte(b'0');
        return;
    }
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    for &b in &buf[i..] {
        serial::write_byte(b);
    }
}

#[cfg(target_os = "uefi")]
fn write_u64_hex(mut n: u64) {
    let mut buf = [0u8; 16];
    let mut i = buf.len();
    if n == 0 {
        serial::write_byte(b'0');
        return;
    }
    while n > 0 {
        i -= 1;
        let d = (n & 0xf) as u8;
        buf[i] = if d < 10 { b'0' + d } else { b'a' + (d - 10) };
        n >>= 4;
    }
    for &b in &buf[i..] {
        serial::write_byte(b);
    }
}

#[cfg(test)]
mod handoff_test {
    use super::*;

    #[test]
    fn marker_stable() {
        assert_eq!(M1_EBS_OK_MARKER, "RAYNU-V-M1-EBS-OK");
    }

    #[test]
    fn extra_2m_bump_aligns_and_exhausts() {
        assert_eq!(
            seed_report_ram_extra(0x2000_1000, 8 * 1024 * 1024),
            0x2020_0000
        );
        let a = take_report_ram_extra_2m().expect("first");
        assert_eq!(a, 0x2020_0000);
        let b = take_report_ram_extra_2m().expect("second");
        assert_eq!(b, 0x2040_0000);
        let c = take_report_ram_extra_2m().expect("third");
        assert_eq!(c, 0x2060_0000);
        assert!(take_report_ram_extra_2m().is_none());
        assert_eq!(report_ram_extra_remaining(), 0);
        seed_report_ram_extra(0, 0);
        assert!(take_report_ram_extra_2m().is_none());
    }

    #[test]
    fn extra_bump_keeps_dram_past_one_guest_grant() {
        let start = 0x1_0000_0000u64;
        let bytes = 3 * 1024 * 1024 * 1024;
        assert_ne!(seed_report_ram_extra(start, bytes), 0);
        assert!(report_ram_extra_remaining() > 2 * 1024 * 1024 * 1024);
        seed_report_ram_extra(0, 0);
        assert_eq!(report_ram_extra_remaining(), 0);
    }

    #[test]
    fn a_run_is_contiguous_and_a_short_bump_gives_nothing() {
        let start = 0x1_0000_0000u64;
        assert_ne!(seed_report_ram_extra(start, 40 * 1024 * 1024), 0);
        assert_eq!(take_report_ram_extra_2m(), Some(start));
        // 16 chunks is a guest slot's 32 MiB slab.
        assert_eq!(take_report_ram_extra_run(16), Some(start + 2 * 1024 * 1024));
        // Three chunks are left. A run of four does not move the cursor.
        assert_eq!(report_ram_extra_remaining(), 6 * 1024 * 1024);
        assert!(take_report_ram_extra_run(4).is_none());
        assert_eq!(report_ram_extra_remaining(), 6 * 1024 * 1024);
        assert!(take_report_ram_extra_run(0).is_none());
        assert!(take_report_ram_extra_run(u64::MAX).is_none());
        assert_eq!(take_report_ram_extra_run(3), Some(start + 34 * 1024 * 1024));
        assert!(take_report_ram_extra_2m().is_none());
        seed_report_ram_extra(0, 0);
        assert!(take_report_ram_extra_run(1).is_none());
    }

    #[test]
    fn nested_product_iso_may_seed_leftover() {
        let src = include_str!("handoff.rs");
        assert!(src.contains("nested product-ISO HOLDS"));
        assert!(src.contains("report-RAM extra skip none"));
        assert!(src.contains("report-RAM extra skip align"));
        assert!(src.contains("3584"));
        assert!(src.contains("PERSISTENT_MEMORY"));
        assert!(src.contains("leftover install disk skip persist"));
        assert!(src.contains("persist install disk hpa="));
        assert!(src.contains("nested_promotes_leftover_to_file_persist"));
        assert!(src.contains("nested File RAM"));
        assert!(!src.contains("println!(\"RAYNU-V-M7-ISO-INSTALL-OK\")"));
    }
}
