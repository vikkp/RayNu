//! RayNu-F memory services (UEFI 2.10 §7.2): `AllocatePages`, `FreePages`,
//! `AllocatePool`, `FreePool`, `GetMemoryMap`, `ExitBootServices`.
//!
//! Pillar: [Z] · Proven Core: **outside** (ADR-016)
//!
//! Three page regions, all managed host-side with a page bitmap + per-page
//! type byte:
//!
//! * **below-1M** — classic PC conventional window ([`BELOW1M_BASE`],
//!   [`BELOW1M_END`]) so Linux `reserve_real_mode` can place its trampoline.
//!   Nested `033bc0d`: `[0, 8 MiB)` was one Reserved run → "No sub-1M memory
//!   is available for the trampoline" → `init_real_mode` panic. Identity PTs
//!   live at 4 MiB, so this window does not collide with them. `AllocateAnyPages`
//!   / `AllocateMaxAddress` (max ≥ 1 MiB) **do not** consume it, so it survives
//!   as conventional through `ExitBootServices`; GRUB's EFI heap already skips
//!   `< 1 MiB`. Only `AllocateAddress` (and `AllocateMaxAddress` with max
//!   `< 1 MiB`) hand it out — the honesty rule still holds.
//! * **low** — a fixed window of the 32 MiB identity slab ([`POOL_BASE`],
//!   [`POOL_END`]);
//! * **high** — the report-RAM the hypervisor already EPT-maps for the
//!   product-ISO guest above the slab (`[32 MiB, …)`), configured by the
//!   launcher from what is actually mapped ([`PagePool::set_high_region`]).
//!
//! Honesty rule for the memory map (learned from GRUB on nested `7ee3a3b`):
//! **every byte we advertise as `EfiConventionalMemory` must be allocatable
//! by `AllocatePages(AllocateAddress)`**, and there must be enough of it for
//! a real loader (GRUB's `mm_init` wants a 32 MiB heap and walks every
//! conventional descriptor with `AllocateAddress`). Slab bytes that the
//! allocator does not manage are therefore reported as firmware-owned, not
//! conventional.
//!
//! Everything the guest can hand back to us (addresses, map keys) is
//! validated against the three regions. Pool allocations are page-granular
//! with a 16-byte header — simple and correct; a sub-page pool is a later
//! refinement if a loader needs it.

use super::launch_plan::{F2_APP_LOAD_BASE, F2_IDENTITY_PML4, F2_STACK_TOP, F2_TABLES_BASE};
use super::tables::IMAGE_BYTES;
use super::testapp::TESTAPP_SIZE_OF_IMAGE;

/// Classic PC conventional window below 1 MiB (IVT/BDA at page 0, EBDA at
/// 0x9F000, VGA/ROM hole `[0xA0000, 1 MiB)` stay reserved). Linux
/// `reserve_real_mode` searches `[0, 1 MiB)` for the SMP/real-mode trampoline
/// even when `smpboot: SMP disabled`.
pub const BELOW1M_BASE: u64 = 0x0000_1000;
pub const BELOW1M_END: u64 = 0x0009_F000;
pub const BELOW1M_PAGES: usize = ((BELOW1M_END - BELOW1M_BASE) / 4096) as usize; // 158
const BELOW1M_BITMAP_WORDS: usize = (BELOW1M_PAGES + 63) / 64;

/// Guest-firmware pool window inside the slab.
pub const POOL_BASE: u64 = 0x00B0_0000;
pub const POOL_END: u64 = 0x01F0_0000;
pub const POOL_PAGES: usize = ((POOL_END - POOL_BASE) / 4096) as usize; // 5120
const BITMAP_WORDS: usize = POOL_PAGES / 64;

/// Per-page bitmap for the first 256 MiB of report-RAM. `a71fbb3d` had
/// ~2 GiB EPT-mapped and only this bitmap in the memory map, so the Ubuntu
/// initrd unpack failed with `write error`. Bytes past this stay allocatable
/// as span tables ([`TAIL_SPANS`], [`ABOVE4G_SPANS`]) so `AllocateAddress`
/// still matches every conventional descriptor. The bitmap stays here: a
/// per-page map of 2 GiB would push `FirmwareState` over 128 KiB.
pub const HIGH_MAX_PAGES: usize = 65536;
/// Allocations in the report-RAM tail (past [`HIGH_MAX_PAGES`]).
const TAIL_SPANS: usize = 256;
/// Allocations in RAM published at [`ABOVE4G_BASE_GPA`].
const ABOVE4G_SPANS: usize = 256;
const HIGH_BITMAP_WORDS: usize = HIGH_MAX_PAGES / 64;

/// `EFI_MEMORY_TYPE`.
pub const EFI_RESERVED_MEMORY_TYPE: u32 = 0;
pub const EFI_LOADER_CODE: u32 = 1;
pub const EFI_LOADER_DATA: u32 = 2;
pub const EFI_BOOT_SERVICES_CODE: u32 = 3;
pub const EFI_BOOT_SERVICES_DATA: u32 = 4;
pub const EFI_RUNTIME_SERVICES_CODE: u32 = 5;
pub const EFI_RUNTIME_SERVICES_DATA: u32 = 6;
pub const EFI_CONVENTIONAL_MEMORY: u32 = 7;
pub const EFI_ACPI_RECLAIM_MEMORY: u32 = 9;
pub const EFI_ACPI_MEMORY_NVS: u32 = 10;
pub const EFI_MEMORY_MAPPED_IO: u32 = 11;
pub const EFI_MAX_MEMORY_TYPE: u32 = 15;

/// `EFI_ALLOCATE_TYPE`.
pub const ALLOCATE_ANY_PAGES: u32 = 0;
pub const ALLOCATE_MAX_ADDRESS: u32 = 1;
pub const ALLOCATE_ADDRESS: u32 = 2;

/// `EFI_MEMORY_DESCRIPTOR` is 40 bytes; version 1.
pub const MEMORY_DESCRIPTOR_SIZE: u64 = 40;
pub const MEMORY_DESCRIPTOR_VERSION: u32 = 1;
/// `EFI_MEMORY_WB` attribute for RAM.
pub const EFI_MEMORY_WB: u64 = 0x8;
/// `EFI_MEMORY_UC` for the framebuffer window.
pub const EFI_MEMORY_UC: u64 = 0x1;
/// Guest GOP window. Outside conventional memory.
pub const FB_MMIO_BASE: u64 = 0xE000_0000;
pub const FB_MMIO_PAGES: u64 = 1024;
/// `EFI_MEMORY_RUNTIME`: the OS must keep this region mapped (and, for code,
/// executable) after `ExitBootServices`. Our trampolines live in the
/// firmware image; nested `0ab0f9d`: Linux `efi_set_virtual_address_map`
/// jumped to trampoline `0x8003b0` in a region we had typed
/// `EfiBootServicesData` → mapped NX as free RAM → "kernel tried to execute
/// NX-protected page" → panic.
pub const EFI_MEMORY_RUNTIME: u64 = 1 << 63;

/// Attribute word for a descriptor of `typ`.
pub fn attributes_for(typ: u32) -> u64 {
    if typ == EFI_MEMORY_MAPPED_IO {
        EFI_MEMORY_UC
    } else if typ == EFI_RUNTIME_SERVICES_CODE || typ == EFI_RUNTIME_SERVICES_DATA {
        EFI_MEMORY_WB | EFI_MEMORY_RUNTIME
    } else {
        EFI_MEMORY_WB
    }
}
/// Upper bound on descriptors we will emit (coalesced runs). A fragmented
/// Windows map must still carry ECAM, the framebuffer, and above-4 GiB RAM.
pub const MAX_DESCRIPTORS: usize = 512;

/// Guest RAM above the 32-bit PCI hole. ADR-026 §12.2.
pub const ABOVE4G_BASE_GPA: u64 = 0x1_0000_0000;
/// Low window the lived Ubuntu/Alpine map already publishes.
pub const LOW_GUEST_RAM_BYTES: u64 = 0x8000_0000;

/// Excess over the 2 GiB low window. Zero when the guest still fits below 4 GiB.
pub fn above4g_bytes_for(configured: u64) -> u64 {
    configured.saturating_sub(LOW_GUEST_RAM_BYTES) & !((2 * 1024 * 1024) - 1)
}

/// Pool header: `[magic u64][pages u64]` immediately before the returned pointer.
pub const POOL_HEADER_BYTES: u64 = 16;
pub const POOL_MAGIC: u64 = 0x5246_4C4F_4F50_0001; // "POOL" tagged 'RF'

/// `EFI_STATUS` values used here.
pub const EFI_SUCCESS: u64 = 0;
pub const EFI_INVALID_PARAMETER: u64 = 0x8000_0000_0000_0002;
pub const EFI_BUFFER_TOO_SMALL: u64 = 0x8000_0000_0000_0005;
pub const EFI_NOT_FOUND: u64 = 0x8000_0000_0000_000E;
pub const EFI_OUT_OF_RESOURCES: u64 = 0x8000_0000_0000_0009;

/// One coalesced run for the memory map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemRun {
    pub typ: u32,
    pub start: u64,
    pub pages: u64,
}

/// Which managed region a page index refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Region {
    Below1m,
    Low,
    High,
}

/// One `AllocatePages` in the report-RAM tail. Page index is within the tail.
#[derive(Clone, Copy)]
struct TailSpan {
    start: u32,
    pages: u32,
    typ: u8,
    used: bool,
}

const NO_SPAN: TailSpan = TailSpan {
    start: 0,
    pages: 0,
    typ: 0,
    used: false,
};

/// Used spans inside one page-indexed region. Page indices stay within the
/// region, so `u32` is enough for a multi-gigabyte window.
#[derive(Clone)]
struct SpanTable<const N: usize> {
    spans: [TailSpan; N],
}

impl<const N: usize> SpanTable<N> {
    const fn new() -> Self {
        SpanTable {
            spans: [NO_SPAN; N],
        }
    }

    fn clear(&mut self) {
        self.spans = [NO_SPAN; N];
    }

    fn busy(&self, start: u64, pages: u64) -> bool {
        let end = start.saturating_add(pages);
        self.spans.iter().any(|s| {
            s.used && start < u64::from(s.start) + u64::from(s.pages) && end > u64::from(s.start)
        })
    }

    fn free_slot(&self) -> Option<usize> {
        self.spans.iter().position(|s| !s.used)
    }

    /// Insert `[start, start+pages)` and merge with adjacent spans of `typ`.
    fn allocate_at(&mut self, start: u64, pages: u64, typ: u32) -> bool {
        if pages == 0 || start > u64::from(u32::MAX) || pages > u64::from(u32::MAX) {
            return false;
        }
        let Some(end) = start.checked_add(pages) else {
            return false;
        };
        if self.busy(start, pages) {
            return false;
        }
        let mut left = None;
        let mut right = None;
        for (i, span) in self.spans.iter().enumerate() {
            if !span.used || u32::from(span.typ) != typ {
                continue;
            }
            let ss = u64::from(span.start);
            let se = ss + u64::from(span.pages);
            if se == start {
                left = Some(i);
            }
            if ss == end {
                right = Some(i);
            }
        }
        match (left, right) {
            (Some(l), Some(r)) => {
                let merged = u64::from(self.spans[l].pages)
                    + pages
                    + u64::from(self.spans[r].pages);
                if merged > u64::from(u32::MAX) {
                    return false;
                }
                self.spans[l].pages = merged as u32;
                self.spans[r] = NO_SPAN;
                true
            }
            (Some(l), None) => {
                let merged = u64::from(self.spans[l].pages) + pages;
                if merged > u64::from(u32::MAX) {
                    return false;
                }
                self.spans[l].pages = merged as u32;
                true
            }
            (None, Some(r)) => {
                let merged = u64::from(self.spans[r].pages) + pages;
                if merged > u64::from(u32::MAX) {
                    return false;
                }
                self.spans[r].start = start as u32;
                self.spans[r].pages = merged as u32;
                true
            }
            (None, None) => {
                let Some(slot) = self.free_slot() else {
                    return false;
                };
                self.spans[slot] = TailSpan {
                    start: start as u32,
                    pages: pages as u32,
                    typ: typ as u8,
                    used: true,
                };
                true
            }
        }
    }

    fn sorted_used(&self) -> ([usize; N], usize) {
        let mut order = [0usize; N];
        let mut n = 0usize;
        for (i, span) in self.spans.iter().enumerate() {
            if span.used {
                order[n] = i;
                n += 1;
            }
        }
        for i in 1..n {
            let mut j = i;
            while j > 0 && self.spans[order[j]].start < self.spans[order[j - 1]].start {
                order.swap(j, j - 1);
                j -= 1;
            }
        }
        (order, n)
    }

    fn fit_below(
        &mut self,
        base: u64,
        total_pages: u64,
        pages: u64,
        max_addr: u64,
        typ: u32,
    ) -> Option<u64> {
        if total_pages == 0 || pages == 0 || pages > total_pages {
            return None;
        }
        let (order, n) = self.sorted_used();
        let mut cursor = 0u64;
        for k in 0..n {
            let start = u64::from(self.spans[order[k]].start);
            if start > cursor && start - cursor >= pages {
                let addr = base + cursor * 4096;
                let last = addr + pages * 4096 - 1;
                if last <= max_addr && self.allocate_at(cursor, pages, typ) {
                    return Some(addr);
                }
            }
            let span = self.spans[order[k]];
            cursor = u64::from(span.start) + u64::from(span.pages);
        }
        if total_pages - cursor >= pages {
            let addr = base + cursor * 4096;
            let last = addr + pages * 4096 - 1;
            if last <= max_addr && self.allocate_at(cursor, pages, typ) {
                return Some(addr);
            }
        }
        None
    }

    /// Free `[start, start+pages)`. An interior hole needs one free span slot.
    fn free_at(&mut self, start: u64, pages: u64) -> u64 {
        if pages == 0 {
            return EFI_NOT_FOUND;
        }
        let Some(end) = start.checked_add(pages) else {
            return EFI_NOT_FOUND;
        };
        for i in 0..N {
            if !self.spans[i].used {
                continue;
            }
            let ss = u64::from(self.spans[i].start);
            let se = ss + u64::from(self.spans[i].pages);
            if start < ss || end > se {
                continue;
            }
            if start == ss && end == se {
                self.spans[i] = NO_SPAN;
                return EFI_SUCCESS;
            }
            if start == ss {
                self.spans[i].start = end as u32;
                self.spans[i].pages = (se - end) as u32;
                return EFI_SUCCESS;
            }
            if end == se {
                self.spans[i].pages = (start - ss) as u32;
                return EFI_SUCCESS;
            }
            let Some(slot) = self.free_slot() else {
                return EFI_OUT_OF_RESOURCES;
            };
            let typ = self.spans[i].typ;
            self.spans[i].pages = (start - ss) as u32;
            self.spans[slot] = TailSpan {
                start: end as u32,
                pages: (se - end) as u32,
                typ,
                used: true,
            };
            return EFI_SUCCESS;
        }
        EFI_NOT_FOUND
    }

    fn used_pages(&self) -> u64 {
        self.spans
            .iter()
            .filter(|s| s.used)
            .map(|s| u64::from(s.pages))
            .sum()
    }

    fn emit_runs(&self, base: u64, total_pages: u64, push: &mut dyn FnMut(u32, u64, u64)) {
        let (order, n) = self.sorted_used();
        let mut cursor = 0u64;
        for k in 0..n {
            let span = self.spans[order[k]];
            let start = u64::from(span.start);
            if start > cursor {
                push(
                    EFI_CONVENTIONAL_MEMORY,
                    base + cursor * 4096,
                    base + start * 4096,
                );
            }
            let end = start + u64::from(span.pages);
            push(u32::from(span.typ), base + start * 4096, base + end * 4096);
            cursor = end;
        }
        if cursor < total_pages {
            push(
                EFI_CONVENTIONAL_MEMORY,
                base + cursor * 4096,
                base + total_pages * 4096,
            );
        }
    }
}

/// Host-side page allocator over the below-1M trampoline window, the low
/// slab pool, and the optional high report-RAM region.
#[derive(Clone)]
pub struct PagePool {
    below1m_used: [u64; BELOW1M_BITMAP_WORDS],
    below1m_typ: [u8; BELOW1M_PAGES],
    used: [u64; BITMAP_WORDS],
    typ: [u8; POOL_PAGES],
    /// High region: base GPA and live page count (0 = not configured).
    high_base: u64,
    high_pages: usize,
    high_used: [u64; HIGH_BITMAP_WORDS],
    high_typ: [u8; HIGH_MAX_PAGES],
    /// Pages of premapped report-RAM past the per-page bitmap.
    tail_pages: u64,
    tail_spans: SpanTable<TAIL_SPANS>,
    /// Incremented on every `GetMemoryMap`; `ExitBootServices` must match.
    map_key: u64,
    /// Set once `ExitBootServices` succeeded.
    exited: bool,
    /// Successful `AllocatePages` calls (host marker bookkeeping).
    pub allocs: u32,
    /// Bytes of conventional RAM published at [`ABOVE4G_BASE_GPA`] for this pool.
    above4g_bytes: u64,
    above4g_pages: u64,
    above4g_spans: SpanTable<ABOVE4G_SPANS>,
}

impl PagePool {
    pub const fn new() -> Self {
        PagePool {
            below1m_used: [0; BELOW1M_BITMAP_WORDS],
            below1m_typ: [0; BELOW1M_PAGES],
            used: [0; BITMAP_WORDS],
            typ: [0; POOL_PAGES],
            high_base: 0,
            high_pages: 0,
            high_used: [0; HIGH_BITMAP_WORDS],
            high_typ: [0; HIGH_MAX_PAGES],
            tail_pages: 0,
            tail_spans: SpanTable::new(),
            map_key: 0,
            exited: false,
            allocs: 0,
            above4g_bytes: 0,
            above4g_pages: 0,
            above4g_spans: SpanTable::new(),
        }
    }

    /// Publish this slot's above-4 GiB conventional span. Zero hides it.
    pub fn set_above4g_bytes(&mut self, bytes: u64) {
        self.above4g_bytes = bytes;
        self.above4g_pages = bytes / 4096;
        self.above4g_spans.clear();
    }

    pub fn above4g_bytes(&self) -> u64 {
        self.above4g_bytes
    }

    /// Configure the high region from what the hypervisor has EPT-mapped.
    /// `base` must be page-aligned and at or above [`POOL_END`]. The first
    /// [`HIGH_MAX_PAGES`] use the per-page bitmap. The rest is the tail:
    /// still in the memory map, still `AllocateAddress`-honest. Returns the
    /// page count in effect. Only legal before any high allocation.
    pub fn set_high_region(&mut self, base: u64, pages: usize) -> usize {
        if base & 0xfff != 0 || base < POOL_END || pages == 0 {
            self.clear_high();
            return 0;
        }
        // Never let the region wrap or run past a 52-bit physical space.
        let Some(end) = base.checked_add((pages as u64).saturating_mul(4096)) else {
            self.clear_high();
            return 0;
        };
        if end > (1u64 << 52) {
            self.clear_high();
            return 0;
        }
        let bitmap = pages.min(HIGH_MAX_PAGES);
        self.high_base = base;
        self.high_pages = bitmap;
        self.tail_pages = (pages - bitmap) as u64;
        self.tail_spans.clear();
        pages
    }

    fn clear_high(&mut self) {
        self.high_base = 0;
        self.high_pages = 0;
        self.tail_pages = 0;
        self.tail_spans.clear();
    }

    /// Pages of report-RAM past the per-page bitmap. Zero when the mapped
    /// region fits in [`HIGH_MAX_PAGES`].
    pub fn tail_pages(&self) -> u64 {
        self.tail_pages
    }

    fn tail_base(&self) -> u64 {
        self.high_base + (self.high_pages as u64) * 4096
    }

    pub fn high_region(&self) -> Option<(u64, usize)> {
        if self.high_pages == 0 {
            None
        } else {
            Some((self.high_base, self.high_pages))
        }
    }

    fn pages_in(&self, r: Region) -> usize {
        match r {
            Region::Below1m => BELOW1M_PAGES,
            Region::Low => POOL_PAGES,
            Region::High => self.high_pages,
        }
    }

    fn base_of(&self, r: Region) -> u64 {
        match r {
            Region::Below1m => BELOW1M_BASE,
            Region::Low => POOL_BASE,
            Region::High => self.high_base,
        }
    }

    #[inline]
    fn is_used(&self, r: Region, i: usize) -> bool {
        let w = match r {
            Region::Below1m => self.below1m_used[i / 64],
            Region::Low => self.used[i / 64],
            Region::High => self.high_used[i / 64],
        };
        (w >> (i % 64)) & 1 == 1
    }
    #[inline]
    fn set_used(&mut self, r: Region, i: usize, on: bool) {
        let w = match r {
            Region::Below1m => &mut self.below1m_used[i / 64],
            Region::Low => &mut self.used[i / 64],
            Region::High => &mut self.high_used[i / 64],
        };
        if on {
            *w |= 1u64 << (i % 64);
        } else {
            *w &= !(1u64 << (i % 64));
        }
    }
    #[inline]
    fn typ_of(&self, r: Region, i: usize) -> u32 {
        u32::from(match r {
            Region::Below1m => self.below1m_typ[i],
            Region::Low => self.typ[i],
            Region::High => self.high_typ[i],
        })
    }
    #[inline]
    fn set_typ(&mut self, r: Region, i: usize, t: u32) {
        match r {
            Region::Below1m => self.below1m_typ[i] = t as u8,
            Region::Low => self.typ[i] = t as u8,
            Region::High => self.high_typ[i] = t as u8,
        }
    }

    fn used_in(&self, r: Region) -> usize {
        match r {
            // Last bitmap word has spare bits past BELOW1M_PAGES; count live pages only.
            Region::Below1m => (0..BELOW1M_PAGES)
                .filter(|&i| self.is_used(Region::Below1m, i))
                .count(),
            Region::Low => self.used.iter().map(|w| w.count_ones() as usize).sum(),
            Region::High => self.high_used.iter().map(|w| w.count_ones() as usize).sum(),
        }
    }

    /// Free pages across every managed region (below-1M + slab pool + high).
    pub fn free_pages(&self) -> usize {
        let tail_used = self.tail_spans.used_pages() as usize;
        let above_used = self.above4g_spans.used_pages() as usize;
        BELOW1M_PAGES - self.used_in(Region::Below1m)
            + POOL_PAGES
            - self.used_in(Region::Low)
            + self.high_pages
            - self.used_in(Region::High)
            + self.tail_pages as usize
            - tail_used
            + self.above4g_pages as usize
            - above_used
    }

    /// Free pages in the low slab pool only.
    pub fn free_low_pages(&self) -> usize {
        POOL_PAGES - self.used_in(Region::Low)
    }

    pub fn exited(&self) -> bool {
        self.exited
    }

    pub fn map_key(&self) -> u64 {
        self.map_key
    }

    /// Region and page index of a page-aligned managed address.
    fn page_of(&self, addr: u64) -> Option<(Region, usize)> {
        if addr & 0xfff != 0 {
            return None;
        }
        if (BELOW1M_BASE..BELOW1M_END).contains(&addr) {
            return Some((Region::Below1m, ((addr - BELOW1M_BASE) / 4096) as usize));
        }
        if (POOL_BASE..POOL_END).contains(&addr) {
            return Some((Region::Low, ((addr - POOL_BASE) / 4096) as usize));
        }
        if self.high_pages != 0 {
            let end = self.high_base + (self.high_pages as u64) * 4096;
            if (self.high_base..end).contains(&addr) {
                return Some((Region::High, ((addr - self.high_base) / 4096) as usize));
            }
        }
        None
    }

    /// First free run of `pages` in `r` ending at or before page `max_end_page`.
    fn find_run(&self, r: Region, pages: usize, max_end_page: usize) -> Option<usize> {
        let mut run = 0usize;
        let limit = max_end_page.min(self.pages_in(r));
        for i in 0..limit {
            if self.is_used(r, i) {
                run = 0;
            } else {
                run += 1;
                if run == pages {
                    return Some(i + 1 - pages);
                }
            }
        }
        None
    }

    /// Highest page-end index in `r` allowed by an inclusive max *end*
    /// address, or `None` if the whole region lies above it.
    fn end_page_for_max(&self, r: Region, max_addr: u64) -> Option<usize> {
        let base = self.base_of(r);
        if max_addr < base {
            return None;
        }
        // `max_addr` is the last byte the allocation may occupy.
        Some(((max_addr.saturating_add(1) - base) / 4096) as usize)
    }

    fn mark(&mut self, r: Region, first: usize, pages: usize, typ: u32) {
        for i in first..first + pages {
            self.set_used(r, i, true);
            self.set_typ(r, i, typ);
        }
    }

    /// `AllocatePages`. `memory` is the in/out `*Memory` value. Returns
    /// `(status, new_memory)`.
    ///
    /// `AllocateAnyPages` and `AllocateMaxAddress` (max ≥ 1 MiB) try the low
    /// pool first so firmware-internal allocations stay in the slab; a loader
    /// that wants the big region gets it as soon as the slab pool cannot
    /// satisfy it. They never consume the below-1M trampoline window — that
    /// must still be `EfiConventionalMemory` after `ExitBootServices` so
    /// Linux `reserve_real_mode` can find it.
    pub fn allocate_pages(
        &mut self,
        alloc_type: u32,
        mem_type: u32,
        pages: u64,
        memory: u64,
    ) -> (u64, u64) {
        let tail_us = self.tail_pages.min(usize::MAX as u64) as usize;
        let above_us = self.above4g_pages.min(usize::MAX as u64) as usize;
        let max_run = POOL_PAGES
            .max(self.high_pages)
            .max(BELOW1M_PAGES)
            .max(tail_us)
            .max(self.high_pages.saturating_add(tail_us))
            .max(above_us);
        if pages == 0 || pages as usize > max_run {
            return (EFI_INVALID_PARAMETER, memory);
        }
        if mem_type >= EFI_MAX_MEMORY_TYPE
            || mem_type == EFI_CONVENTIONAL_MEMORY
            || mem_type == EFI_RESERVED_MEMORY_TYPE
        {
            // Spec: callers may not allocate Conventional/Reserved.
            return (EFI_INVALID_PARAMETER, memory);
        }
        let n = pages as usize;
        // AnyPages / MaxAddress(≥1MiB) skip Below1m so the trampoline window
        // is still conventional at EBS. MaxAddress with an explicit sub-1M
        // cap is the only non-Address path that may use it.
        let heap_regions = [Region::Low, Region::High];
        let found: Option<(Region, usize)> = match alloc_type {
            ALLOCATE_ANY_PAGES => heap_regions
                .iter()
                .find_map(|&r| self.find_run(r, n, self.pages_in(r)).map(|p| (r, p))),
            ALLOCATE_MAX_ADDRESS => {
                if memory < 0x10_0000 {
                    self.end_page_for_max(Region::Below1m, memory)
                        .and_then(|end| self.find_run(Region::Below1m, n, end))
                        .map(|p| (Region::Below1m, p))
                } else {
                    heap_regions.iter().find_map(|&r| {
                        let end = self.end_page_for_max(r, memory)?;
                        self.find_run(r, n, end).map(|p| (r, p))
                    })
                }
            }
            ALLOCATE_ADDRESS => {
                if let Some((r, p)) = self.page_of(memory) {
                    if p + n <= self.pages_in(r) {
                        if (p..p + n).any(|i| self.is_used(r, i)) {
                            return (EFI_NOT_FOUND, memory);
                        }
                        Some((r, p))
                    } else if r == Region::High {
                        return self.allocate_across_tail(p, n, mem_type, memory);
                    } else {
                        return (EFI_NOT_FOUND, memory);
                    }
                } else if self.tail_index(memory, pages).is_some() {
                    return self.allocate_tail_at(memory, pages, mem_type);
                } else if self.above4g_index(memory, pages).is_some() {
                    return self.allocate_above4g_at(memory, pages, mem_type);
                } else {
                    return (EFI_NOT_FOUND, memory);
                }
            }
            _ => return (EFI_INVALID_PARAMETER, memory),
        };
        let Some((r, first)) = found else {
            if alloc_type == ALLOCATE_ANY_PAGES {
                if let Some(addr) = self.tail_first_fit(pages, mem_type) {
                    self.allocs = self.allocs.saturating_add(1);
                    return (EFI_SUCCESS, addr);
                }
                if let Some(addr) = self.above4g_first_fit(pages, mem_type) {
                    self.allocs = self.allocs.saturating_add(1);
                    return (EFI_SUCCESS, addr);
                }
            }
            if alloc_type == ALLOCATE_MAX_ADDRESS {
                if let Some(addr) = self.tail_fit_below(pages, memory, mem_type) {
                    self.allocs = self.allocs.saturating_add(1);
                    return (EFI_SUCCESS, addr);
                }
                if memory >= ABOVE4G_BASE_GPA {
                    if let Some(addr) = self.above4g_fit_below(pages, memory, mem_type) {
                        self.allocs = self.allocs.saturating_add(1);
                        return (EFI_SUCCESS, addr);
                    }
                }
            }
            return if alloc_type == ALLOCATE_MAX_ADDRESS {
                (EFI_NOT_FOUND, memory)
            } else {
                (EFI_OUT_OF_RESOURCES, memory)
            };
        };
        self.mark(r, first, n, mem_type);
        self.allocs = self.allocs.saturating_add(1);
        (EFI_SUCCESS, self.base_of(r) + (first as u64) * 4096)
    }

    /// `FreePages`.
    pub fn free_pages_at(&mut self, memory: u64, pages: u64) -> u64 {
        let Some((r, p)) = self.page_of(memory) else {
            let tail = self.free_tail_at(memory, pages);
            if tail != EFI_NOT_FOUND {
                return tail;
            }
            return self.free_above4g_at(memory, pages);
        };
        let n_early = pages as usize;
        if r == Region::High && n_early > 0 && p + n_early > self.high_pages {
            return self.free_across_tail(p, n_early);
        }
        let n = pages as usize;
        if n == 0 || p + n > self.pages_in(r) || (p..p + n).any(|i| !self.is_used(r, i)) {
            return EFI_NOT_FOUND;
        }
        for i in p..p + n {
            self.set_used(r, i, false);
            self.set_typ(r, i, 0);
        }
        EFI_SUCCESS
    }

    fn tail_index(&self, addr: u64, pages: u64) -> Option<u64> {
        if self.tail_pages == 0 || pages == 0 || addr & 0xfff != 0 {
            return None;
        }
        let base = self.tail_base();
        if addr < base {
            return None;
        }
        let start = (addr - base) / 4096;
        if start.saturating_add(pages) > self.tail_pages {
            return None;
        }
        Some(start)
    }

    fn tail_busy(&self, start: u64, pages: u64) -> bool {
        self.tail_spans.busy(start, pages)
    }

    fn tail_insert(&mut self, start: u64, pages: u64, typ: u32) -> bool {
        self.tail_spans.allocate_at(start, pages, typ)
    }

    fn allocate_tail_at(&mut self, addr: u64, pages: u64, typ: u32) -> (u64, u64) {
        let Some(start) = self.tail_index(addr, pages) else {
            return (EFI_NOT_FOUND, addr);
        };
        if self.tail_busy(start, pages) || !self.tail_insert(start, pages, typ) {
            return (EFI_NOT_FOUND, addr);
        }
        self.allocs = self.allocs.saturating_add(1);
        (EFI_SUCCESS, addr)
    }

    fn above4g_index(&self, addr: u64, pages: u64) -> Option<u64> {
        if self.above4g_pages == 0 || pages == 0 || addr & 0xfff != 0 {
            return None;
        }
        if addr < ABOVE4G_BASE_GPA {
            return None;
        }
        let start = (addr - ABOVE4G_BASE_GPA) / 4096;
        if start.saturating_add(pages) > self.above4g_pages {
            return None;
        }
        Some(start)
    }

    fn allocate_above4g_at(&mut self, addr: u64, pages: u64, typ: u32) -> (u64, u64) {
        let Some(start) = self.above4g_index(addr, pages) else {
            return (EFI_NOT_FOUND, addr);
        };
        if self.above4g_spans.busy(start, pages) || !self.above4g_spans.allocate_at(start, pages, typ)
        {
            return (EFI_NOT_FOUND, addr);
        }
        self.allocs = self.allocs.saturating_add(1);
        (EFI_SUCCESS, addr)
    }

    fn above4g_first_fit(&mut self, pages: u64, typ: u32) -> Option<u64> {
        self.above4g_fit_below(pages, u64::MAX, typ)
    }

    fn above4g_fit_below(&mut self, pages: u64, max_addr: u64, typ: u32) -> Option<u64> {
        self.above4g_spans
            .fit_below(ABOVE4G_BASE_GPA, self.above4g_pages, pages, max_addr, typ)
    }

    fn free_above4g_at(&mut self, memory: u64, pages: u64) -> u64 {
        let Some(start) = self.above4g_index(memory, pages) else {
            return EFI_NOT_FOUND;
        };
        self.above4g_spans.free_at(start, pages)
    }

    fn allocate_across_tail(&mut self, page: usize, pages: usize, typ: u32, addr: u64) -> (u64, u64) {
        if page >= self.high_pages {
            return (EFI_NOT_FOUND, addr);
        }
        let in_bitmap = self.high_pages - page;
        if pages <= in_bitmap {
            return (EFI_NOT_FOUND, addr);
        }
        let in_tail = pages - in_bitmap;
        if in_tail as u64 > self.tail_pages {
            return (EFI_NOT_FOUND, addr);
        }
        if (page..self.high_pages).any(|i| self.is_used(Region::High, i)) || self.tail_busy(0, in_tail as u64)
        {
            return (EFI_NOT_FOUND, addr);
        }
        if !self.tail_insert(0, in_tail as u64, typ) {
            return (EFI_OUT_OF_RESOURCES, addr);
        }
        self.mark(Region::High, page, in_bitmap, typ);
        self.allocs = self.allocs.saturating_add(1);
        (EFI_SUCCESS, addr)
    }

    fn tail_first_fit(&mut self, pages: u64, typ: u32) -> Option<u64> {
        self.tail_fit_below(pages, u64::MAX, typ)
    }

    /// First free tail run of `pages` whose last byte is `<= max_addr`.
    fn tail_fit_below(&mut self, pages: u64, max_addr: u64, typ: u32) -> Option<u64> {
        let base = self.tail_base();
        self.tail_spans
            .fit_below(base, self.tail_pages, pages, max_addr, typ)
    }

    fn free_tail_at(&mut self, memory: u64, pages: u64) -> u64 {
        let Some(start) = self.tail_index(memory, pages) else {
            return EFI_NOT_FOUND;
        };
        self.tail_spans.free_at(start, pages)
    }

    fn free_across_tail(&mut self, page: usize, pages: usize) -> u64 {
        if page >= self.high_pages || pages <= self.high_pages - page {
            return EFI_NOT_FOUND;
        }
        let in_bitmap = self.high_pages - page;
        let in_tail = pages - in_bitmap;
        if (page..self.high_pages).any(|i| !self.is_used(Region::High, i)) {
            return EFI_NOT_FOUND;
        }
        if self.free_tail_at(self.tail_base(), in_tail as u64) != EFI_SUCCESS {
            return EFI_NOT_FOUND;
        }
        for i in page..self.high_pages {
            self.set_used(Region::High, i, false);
            self.set_typ(Region::High, i, 0);
        }
        EFI_SUCCESS
    }

    fn emit_tail(&self, push: &mut dyn FnMut(u32, u64, u64)) {
        self.tail_spans
            .emit_runs(self.tail_base(), self.tail_pages, push);
    }

    /// Pages needed for an `AllocatePool(size)` including the header.
    pub const fn pool_pages_for(size: u64) -> u64 {
        (size.saturating_add(POOL_HEADER_BYTES) + 4095) / 4096
    }

    /// Emit the (used, type) runs of one region through `push`.
    fn region_runs(&self, r: Region, push: &mut dyn FnMut(u32, u64, u64)) {
        let base = self.base_of(r);
        let total = self.pages_in(r);
        let mut i = 0usize;
        while i < total {
            let used = self.is_used(r, i);
            let t = if used { self.typ_of(r, i) } else { EFI_CONVENTIONAL_MEMORY };
            let mut j = i + 1;
            while j < total {
                let u2 = self.is_used(r, j);
                let t2 = if u2 { self.typ_of(r, j) } else { EFI_CONVENTIONAL_MEMORY };
                if u2 != used || t2 != t {
                    break;
                }
                j += 1;
            }
            push(t, base + (i as u64) * 4096, base + (j as u64) * 4096);
            i = j;
        }
    }

    /// Coalesced memory map in address order: PC-shaped low 1 MiB, then the
    /// slab, then the high region if configured. `slab_bytes` bounds the
    /// final slab run. Returns the number of runs written.
    ///
    /// Slab bytes outside a managed pool window are firmware-owned
    /// (`EfiBootServicesData`) or `EfiReservedMemoryType` (live page tables,
    /// GDT) — never `EfiConventionalMemory`, because `AllocatePages` cannot
    /// hand them out (see module docs).
    pub fn memory_map(&self, slab_bytes: u64, out: &mut [MemRun; MAX_DESCRIPTORS]) -> usize {
        let mut n = 0usize;
        let mut push = |typ: u32, start: u64, end: u64| {
            if end <= start || n >= MAX_DESCRIPTORS {
                return;
            }
            let pages = (end - start) / 4096;
            if n > 0 && out[n - 1].typ == typ && out[n - 1].start + out[n - 1].pages * 4096 == start
            {
                out[n - 1].pages += pages;
            } else {
                out[n] = MemRun { typ, start, pages };
                n += 1;
            }
        };
        // PC-shaped low 1 MiB: IVT/BDA, conventional trampoline window,
        // EBDA + VGA/ROM hole. Identity PTs are at 4 MiB, not here.
        push(EFI_RESERVED_MEMORY_TYPE, 0, BELOW1M_BASE);
        self.region_runs(Region::Below1m, &mut push);
        push(EFI_RESERVED_MEMORY_TYPE, BELOW1M_END, 0x10_0000);
        // Unused slack below the identity PTs is firmware-owned, not a
        // conventional lie (AllocatePages cannot hand it out).
        push(EFI_BOOT_SERVICES_DATA, 0x10_0000, F2_IDENTITY_PML4);
        // Live identity PTs plus unused slack up to the firmware image.
        push(EFI_RESERVED_MEMORY_TYPE, F2_IDENTITY_PML4, F2_TABLES_BASE);
        // The firmware image holds the service trampolines a kernel calls
        // after EBS (SetVirtualAddressMap, GetVariable): runtime code, kept
        // mapped and executable by the OS.
        push(
            EFI_RUNTIME_SERVICES_CODE,
            F2_TABLES_BASE,
            F2_TABLES_BASE + super::tables::IMAGE_ACPI_OFF as u64,
        );
        // The ACPI page is reclaimable after the kernel copies it. It is not
        // runtime code: Linux must not execute the DSDT.
        push(
            EFI_ACPI_RECLAIM_MEMORY,
            F2_TABLES_BASE + super::tables::IMAGE_ACPI_OFF as u64,
            F2_TABLES_BASE + IMAGE_BYTES as u64,
        );
        push(
            EFI_BOOT_SERVICES_DATA,
            F2_TABLES_BASE + IMAGE_BYTES as u64,
            F2_APP_LOAD_BASE,
        );
        push(
            EFI_LOADER_CODE,
            F2_APP_LOAD_BASE,
            F2_APP_LOAD_BASE + TESTAPP_SIZE_OF_IMAGE as u64,
        );
        push(
            EFI_BOOT_SERVICES_DATA,
            F2_APP_LOAD_BASE + TESTAPP_SIZE_OF_IMAGE as u64,
            F2_STACK_TOP - 0x1_0000,
        );
        push(EFI_BOOT_SERVICES_DATA, F2_STACK_TOP - 0x1_0000, F2_STACK_TOP + 0x1000);
        push(EFI_BOOT_SERVICES_DATA, F2_STACK_TOP + 0x1000, POOL_BASE);
        self.region_runs(Region::Low, &mut push);
        push(EFI_RESERVED_MEMORY_TYPE, POOL_END, slab_bytes);
        if self.high_pages != 0 {
            self.region_runs(Region::High, &mut push);
        }
        if self.tail_pages != 0 {
            self.emit_tail(&mut push);
        }
        // PCIe ECAM sits below the framebuffer. Emit it first so the map
        // stays strictly ascending (B13-C1, then E11).
        push(
            EFI_MEMORY_MAPPED_IO,
            crate::devices::guest_platform::ECAM_BASE_GPA,
            crate::devices::guest_platform::ECAM_BASE_GPA
                + crate::devices::guest_platform::ECAM_BYTES,
        );
        // Framebuffer MMIO sits below 4 GiB. Emit it before the above-4 GiB
        // conventional span so the map stays strictly ascending (E11).
        push(
            EFI_MEMORY_MAPPED_IO,
            FB_MMIO_BASE,
            FB_MMIO_BASE + FB_MMIO_PAGES * 4096,
        );
        // Above-4 GiB RAM, when this slot is larger than the low window.
        // A 2 GiB Ubuntu/Alpine guest leaves this at zero.
        if self.above4g_pages != 0 {
            self.above4g_spans
                .emit_runs(ABOVE4G_BASE_GPA, self.above4g_pages, &mut push);
        }
        n
    }

    /// Advance and return the map key for a `GetMemoryMap` call.
    pub fn next_map_key(&mut self) -> u64 {
        self.map_key = self.map_key.wrapping_add(1);
        self.map_key
    }

    /// `ExitBootServices(ImageHandle, MapKey)`.
    pub fn exit_boot_services(&mut self, map_key: u64) -> u64 {
        if map_key == 0 || map_key != self.map_key {
            return EFI_INVALID_PARAMETER;
        }
        self.exited = true;
        EFI_SUCCESS
    }
}

/// Serialize one `EFI_MEMORY_DESCRIPTOR` (v1, 40 bytes).
pub fn encode_descriptor(run: &MemRun, out: &mut [u8; 40]) {
    out[0..4].copy_from_slice(&run.typ.to_le_bytes());
    out[4..8].copy_from_slice(&0u32.to_le_bytes());
    out[8..16].copy_from_slice(&run.start.to_le_bytes());
    out[16..24].copy_from_slice(&0u64.to_le_bytes()); // VirtualStart
    out[24..32].copy_from_slice(&run.pages.to_le_bytes());
    out[32..40].copy_from_slice(&attributes_for(run.typ).to_le_bytes());
}
