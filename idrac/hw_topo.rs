//! SMBIOS Type 17 DIMMs and ACPI SRAT/SLIT (ADR-021 F4, ADR-005).
//!
//! Pillar: [D]
//! Proven Core: **outside**
//!
//! The parsers are pure. The boot path copies the firmware tables once,
//! before ExitBootServices, and prints one COM2 line.

use core::sync::atomic::{AtomicBool, Ordering};

/// Dell R640 has 24 DIMM slots. Sixteen would drop a full population.
pub const HW_DIMM_CAP: usize = 32;
pub const HW_NUMA_CAP: usize = 8;
/// APIC id to NUMA node rows kept from SRAT (ADR-021 B17).
pub const HW_APIC_CAP: usize = 64;
/// SRAT memory affinity ranges kept (ADR-021 B17).
pub const HW_MEM_RANGE_CAP: usize = 16;

const SMBIOS_CAP: usize = 64 * 1024;
const SRAT_CAP: usize = 16 * 1024;
const SLIT_CAP: usize = 1024;
const WALK_CAP: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DimmSlot {
    pub locator: [u8; 24],
    pub locator_len: u8,
    pub socket: u8,
    pub size_mib: u32,
    pub speed_mts: u16,
    pub populated: bool,
}

impl DimmSlot {
    pub const fn empty() -> Self {
        Self {
            locator: [0; 24],
            locator_len: 0,
            socket: 0,
            size_mib: 0,
            speed_mts: 0,
            populated: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumaDomain {
    pub domain_id: u32,
    pub cpu_count: u16,
    pub ram_mib: u64,
}

impl NumaDomain {
    pub const fn empty() -> Self {
        Self {
            domain_id: 0,
            cpu_count: 0,
            ram_mib: 0,
        }
    }
}

/// One enabled SRAT processor affinity row. `node` indexes `numa`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApicAffinity {
    pub apic_id: u32,
    pub node: u8,
}

/// One enabled SRAT memory affinity range. `domain` is the raw proximity id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemRange {
    pub base: u64,
    pub len: u64,
    pub domain: u32,
}

impl MemRange {
    pub const fn empty() -> Self {
        Self {
            base: 0,
            len: 0,
            domain: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct HwTopology {
    pub smbios_ok: bool,
    pub srat_ok: bool,
    pub slit_ok: bool,
    pub system_product: [u8; 48],
    pub system_product_len: u8,
    pub dimms: [DimmSlot; HW_DIMM_CAP],
    pub dimm_count: usize,
    pub total_slots: u16,
    pub populated_slots: u16,
    pub total_ram_mib: u64,
    pub numa: [NumaDomain; HW_NUMA_CAP],
    pub numa_count: usize,
    pub slit_n: u8,
    pub slit: [[u8; HW_NUMA_CAP]; HW_NUMA_CAP],
    pub apics: [ApicAffinity; HW_APIC_CAP],
    pub apic_count: usize,
    pub mem: [MemRange; HW_MEM_RANGE_CAP],
    pub mem_count: usize,
}

impl HwTopology {
    pub const fn empty() -> Self {
        Self {
            smbios_ok: false,
            srat_ok: false,
            slit_ok: false,
            system_product: [0; 48],
            system_product_len: 0,
            dimms: [DimmSlot::empty(); HW_DIMM_CAP],
            dimm_count: 0,
            total_slots: 0,
            populated_slots: 0,
            total_ram_mib: 0,
            numa: [NumaDomain::empty(); HW_NUMA_CAP],
            numa_count: 0,
            slit_n: 0,
            slit: [[0; HW_NUMA_CAP]; HW_NUMA_CAP],
            apics: [ApicAffinity { apic_id: 0, node: 0 }; HW_APIC_CAP],
            apic_count: 0,
            mem: [MemRange::empty(); HW_MEM_RANGE_CAP],
            mem_count: 0,
        }
    }

    /// Compact index of a raw SRAT proximity domain.
    pub fn node_of_domain(&self, domain: u32) -> Option<u8> {
        self.numa[..self.numa_count.min(HW_NUMA_CAP)]
            .iter()
            .position(|d| d.domain_id == domain)
            .map(|i| i as u8)
    }

    pub fn node_for_apic(&self, apic_id: u32) -> Option<u8> {
        self.apics[..self.apic_count.min(HW_APIC_CAP)]
            .iter()
            .find(|a| a.apic_id == apic_id)
            .map(|a| a.node)
    }

    pub fn node_for_hpa(&self, hpa: u64) -> Option<u8> {
        self.mem[..self.mem_count.min(HW_MEM_RANGE_CAP)]
            .iter()
            .find(|r| hpa >= r.base && hpa - r.base < r.len)
            .and_then(|r| self.node_of_domain(r.domain))
    }

    /// SLIT rows are indexed by the raw proximity domain (ACPI 6.5 §5.2.17).
    pub fn distance(&self, from: u8, to: u8) -> Option<u8> {
        if !self.slit_ok {
            return None;
        }
        let count = self.numa_count.min(HW_NUMA_CAP);
        let raw = |i: u8| -> Option<usize> {
            let i = usize::from(i);
            let d = if count == 0 {
                i
            } else if i < count {
                self.numa[i].domain_id as usize
            } else {
                return None;
            };
            (d < usize::from(self.slit_n).min(HW_NUMA_CAP)).then_some(d)
        };
        Some(self.slit[raw(from)?][raw(to)?])
    }
}

/// Compact NUMA node of an APIC id, from the SRAT captured at boot.
pub fn numa_domain_for_apic(apic_id: u32) -> Option<u8> {
    with_topo(|t| t.node_for_apic(apic_id))
}

/// Compact NUMA node that owns host physical address `hpa`.
pub fn numa_domain_for_hpa(hpa: u64) -> Option<u8> {
    with_topo(|t| t.node_for_hpa(hpa))
}

/// SLIT distance between two compact NUMA nodes.
pub fn slit_distance(from: u8, to: u8) -> Option<u8> {
    with_topo(|t| t.distance(from, to))
}

struct Cell(core::cell::UnsafeCell<HwTopology>);
// SAFETY: `LOCK` is held around every read and write. The boot capture
// runs on the BSP before other cores start.
// KANI-TARGET: F4 topology snapshot (outside Proven Core).
unsafe impl Sync for Cell {}

static HW: Cell = Cell(core::cell::UnsafeCell::new(HwTopology::empty()));
static LOCK: AtomicBool = AtomicBool::new(false);

fn with_hw_topo<R>(f: impl FnOnce(&mut HwTopology) -> R) -> R {
    while LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    // SAFETY: lock held.
    // KANI-TARGET: F4 topology lock (outside Proven Core).
    let out = unsafe { f(&mut *HW.0.get()) };
    LOCK.store(false, Ordering::Release);
    out
}

/// One COM2 line. `slit` is 1 when a distance matrix was copied.
pub fn format_f4_line(topo: &HwTopology, out: &mut [u8]) -> usize {
    let mut n = 0usize;
    let _ = put(out, &mut n, b"boot: F4 hw topo dimms=");
    let _ = put_u64(out, &mut n, u64::from(topo.populated_slots));
    let _ = put(out, &mut n, b"/");
    let _ = put_u64(out, &mut n, u64::from(topo.total_slots));
    let _ = put(out, &mut n, b" ram_mib=");
    let _ = put_u64(out, &mut n, topo.total_ram_mib);
    let _ = put(out, &mut n, b" numa=");
    let _ = put_u64(out, &mut n, topo.numa_count as u64);
    let _ = put(out, &mut n, b" slit=");
    let _ = put(out, &mut n, if topo.slit_ok { b"1" } else { b"0" });
    let _ = put(out, &mut n, b" (ADR-005)");
    n
}

fn put(out: &mut [u8], n: &mut usize, s: &[u8]) -> bool {
    if *n + s.len() > out.len() {
        return false;
    }
    out[*n..*n + s.len()].copy_from_slice(s);
    *n += s.len();
    true
}

fn put_u64(out: &mut [u8], n: &mut usize, mut v: u64) -> bool {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    if v == 0 {
        i -= 1;
        buf[i] = b'0';
    } else {
        while v > 0 && i > 0 {
            i -= 1;
            buf[i] = b'0' + (v % 10) as u8;
            v /= 10;
        }
    }
    put(out, n, &buf[i..])
}

/// Walk a SMBIOS structure table (not the entry point).
pub fn parse_smbios_table(table: &[u8], out: &mut HwTopology) {
    out.smbios_ok = false;
    out.system_product = [0; 48];
    out.system_product_len = 0;
    out.dimms = [DimmSlot::empty(); HW_DIMM_CAP];
    out.dimm_count = 0;
    out.total_slots = 0;
    out.populated_slots = 0;
    out.total_ram_mib = 0;
    let mut off = 0usize;
    let mut seen = 0usize;
    let mut any = false;
    while seen < WALK_CAP {
        if off + 4 > table.len() {
            break;
        }
        let typ = table[off];
        let len = table[off + 1] as usize;
        if len < 4 || off + len > table.len() {
            break;
        }
        let formatted = &table[off..off + len];
        let Some(next) = skip_strings(table, off + len) else {
            break;
        };
        any = true;
        if typ == 127 {
            out.smbios_ok = true;
            return;
        }
        if typ == 1 && out.system_product_len == 0 && len > 0x05 {
            let name = nth_string(&table[off + len..next], formatted[0x05]);
            copy_cap(&mut out.system_product, &mut out.system_product_len, name);
        }
        if typ == 17 && len >= 0x0E {
            out.total_slots = out.total_slots.saturating_add(1);
            if let Some(mib) = dimm_mib(formatted) {
                out.populated_slots = out.populated_slots.saturating_add(1);
                out.total_ram_mib = out.total_ram_mib.saturating_add(u64::from(mib));
                if out.dimm_count < HW_DIMM_CAP {
                    let loc = if len > 0x10 {
                        nth_string(&table[off + len..next], formatted[0x10])
                    } else {
                        b""
                    };
                    let mut slot = DimmSlot::empty();
                    copy_cap(&mut slot.locator, &mut slot.locator_len, loc);
                    slot.socket = socket_of(loc);
                    slot.size_mib = mib;
                    slot.speed_mts = dimm_speed(formatted);
                    slot.populated = true;
                    out.dimms[out.dimm_count] = slot;
                    out.dimm_count += 1;
                }
            }
        }
        seen += 1;
        off = next;
    }
    out.smbios_ok = any;
}

fn dimm_mib(s: &[u8]) -> Option<u32> {
    let size_raw = u16::from_le_bytes([s[0x0C], s[0x0D]]);
    if size_raw == 0 || size_raw == 0xFFFF {
        return None;
    }
    let mib = if size_raw == 0x7FFF {
        if s.len() < 0x20 {
            return None;
        }
        u32::from_le_bytes(s[0x1C..0x20].try_into().ok()?) & 0x7FFF_FFFF
    } else if size_raw & 0x8000 != 0 {
        u32::from(size_raw & 0x7FFF) / 1024
    } else {
        u32::from(size_raw)
    };
    if mib == 0 {
        None
    } else {
        Some(mib)
    }
}

fn dimm_speed(s: &[u8]) -> u16 {
    if s.len() < 0x17 {
        return 0;
    }
    let sp = u16::from_le_bytes([s[0x15], s[0x16]]);
    if sp == 0xFFFF {
        0
    } else {
        sp
    }
}

fn socket_of(loc: &[u8]) -> u8 {
    if loc.first().copied() == Some(b'B') || loc.first().copied() == Some(b'b') {
        return 1;
    }
    if contains(loc, b"CPU2") || contains(loc, b"PROC2") || contains(loc, b"NODE1") {
        1
    } else {
        0
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn copy_cap(dst: &mut [u8], len: &mut u8, src: &[u8]) {
    let n = src.len().min(dst.len());
    dst[..n].copy_from_slice(&src[..n]);
    if n < dst.len() {
        dst[n..].fill(0);
    }
    *len = n as u8;
}

fn nth_string(area: &[u8], index: u8) -> &[u8] {
    if index == 0 {
        return b"";
    }
    let mut off = 0usize;
    let mut n = 1u8;
    while off < area.len() {
        if area[off] == 0 {
            return b"";
        }
        let start = off;
        while off < area.len() && area[off] != 0 {
            off += 1;
        }
        if n == index {
            return &area[start..off];
        }
        if off >= area.len() {
            return b"";
        }
        off += 1;
        n = n.saturating_add(1);
    }
    b""
}

fn skip_strings(table: &[u8], mut i: usize) -> Option<usize> {
    if i >= table.len() {
        return None;
    }
    loop {
        if i + 1 < table.len() && table[i] == 0 && table[i + 1] == 0 {
            return Some(i + 2);
        }
        while i < table.len() && table[i] != 0 {
            i += 1;
        }
        if i >= table.len() {
            return None;
        }
        i += 1;
        if i < table.len() && table[i] == 0 {
            return Some(i + 1);
        }
        if i >= table.len() {
            return None;
        }
    }
}

/// ACPI SRAT. Type 2 (x2APIC) is required on the R640.
pub fn parse_srat(table: &[u8], out: &mut HwTopology) {
    out.srat_ok = false;
    out.numa = [NumaDomain::empty(); HW_NUMA_CAP];
    out.numa_count = 0;
    out.apic_count = 0;
    out.mem_count = 0;
    if table.len() < 48 || &table[0..4] != b"SRAT" {
        return;
    }
    let mut off = 48usize;
    while off + 2 <= table.len() {
        let typ = table[off];
        let len = table[off + 1] as usize;
        if len < 2 || off + len > table.len() {
            break;
        }
        let b = &table[off..off + len];
        if typ == 0 && len >= 16 {
            let flags = u32::from_le_bytes(b[4..8].try_into().unwrap());
            if flags & 1 != 0 {
                let domain = u32::from(b[2])
                    | (u32::from(b[9]) << 8)
                    | (u32::from(b[10]) << 16)
                    | (u32::from(b[11]) << 24);
                bump_cpu(out, domain, u32::from(b[3]));
            }
        } else if typ == 1 && len >= 40 {
            let flags = u32::from_le_bytes(b[28..32].try_into().unwrap());
            if flags & 1 != 0 {
                let domain = u32::from_le_bytes(b[2..6].try_into().unwrap());
                let length = u64::from_le_bytes(b[16..24].try_into().unwrap());
                let base = u64::from_le_bytes(b[8..16].try_into().unwrap());
                add_ram(out, domain, base, length);
            }
        } else if typ == 2 && len >= 24 {
            let flags = u32::from_le_bytes(b[12..16].try_into().unwrap());
            if flags & 1 != 0 {
                let domain = u32::from_le_bytes(b[4..8].try_into().unwrap());
                let apic = u32::from_le_bytes(b[8..12].try_into().unwrap());
                bump_cpu(out, domain, apic);
            }
        }
        off += len;
    }
    out.srat_ok = true;
}

fn domain_slot(out: &mut HwTopology, id: u32) -> Option<usize> {
    for i in 0..out.numa_count {
        if out.numa[i].domain_id == id {
            return Some(i);
        }
    }
    if out.numa_count >= HW_NUMA_CAP {
        return None;
    }
    let i = out.numa_count;
    out.numa[i].domain_id = id;
    out.numa_count += 1;
    Some(i)
}

fn bump_cpu(out: &mut HwTopology, id: u32, apic_id: u32) {
    if let Some(i) = domain_slot(out, id) {
        out.numa[i].cpu_count = out.numa[i].cpu_count.saturating_add(1);
        if out.apic_count < HW_APIC_CAP && out.node_for_apic(apic_id).is_none() {
            out.apics[out.apic_count] = ApicAffinity {
                apic_id,
                node: i as u8,
            };
            out.apic_count += 1;
        }
    }
}

fn add_ram(out: &mut HwTopology, id: u32, base: u64, len: u64) {
    if let Some(i) = domain_slot(out, id) {
        let mib = len / (1024 * 1024);
        out.numa[i].ram_mib = out.numa[i].ram_mib.saturating_add(mib);
        if len != 0 && out.mem_count < HW_MEM_RANGE_CAP {
            out.mem[out.mem_count] = MemRange {
                base,
                len,
                domain: id,
            };
            out.mem_count += 1;
        }
    }
}

/// ACPI SLIT. `n` must fit in [`HW_NUMA_CAP`].
pub fn parse_slit(table: &[u8], out: &mut HwTopology) {
    out.slit_ok = false;
    out.slit_n = 0;
    out.slit = [[0; HW_NUMA_CAP]; HW_NUMA_CAP];
    if table.len() < 44 || &table[0..4] != b"SLIT" {
        return;
    }
    let n = u64::from_le_bytes(table[36..44].try_into().unwrap()) as usize;
    if !(1..=HW_NUMA_CAP).contains(&n) || table.len() < 44 + n * n {
        return;
    }
    for r in 0..n {
        for c in 0..n {
            out.slit[r][c] = table[44 + r * n + c];
        }
    }
    out.slit_n = n as u8;
    out.slit_ok = true;
}

/// Replace the snapshot the page reads.
pub fn install_for_test(topo: HwTopology) {
    with_hw_topo(|t| *t = topo);
}

pub fn with_topo<R>(f: impl FnOnce(&HwTopology) -> R) -> R {
    with_hw_topo(|t| f(t))
}

#[cfg(target_os = "uefi")]
static mut SMBIOS_RAW: [u8; SMBIOS_CAP] = [0; SMBIOS_CAP];
#[cfg(target_os = "uefi")]
static mut SRAT_RAW: [u8; SRAT_CAP] = [0; SRAT_CAP];
#[cfg(target_os = "uefi")]
static mut SLIT_RAW: [u8; SLIT_CAP] = [0; SLIT_CAP];

/// Read SMBIOS and ACPI while boot services still map them. One COM2 line.
#[cfg(target_os = "uefi")]
pub fn capture_pre_ebs() {
    let mut topo = HwTopology::empty();
    // SAFETY: BSP-only, before other cores, and these buffers are not
    // aliased. Pre-EBS the firmware tables are readable.
    // KANI-TARGET: F4 table copy (outside Proven Core).
    unsafe {
        if let Some(n) = copy_smbios(&mut SMBIOS_RAW) {
            parse_smbios_table(&SMBIOS_RAW[..n], &mut topo);
        }
        if let Some(n) = crate::boot::raynu_f_flag::copy_acpi_table(b"SRAT", &mut SRAT_RAW) {
            parse_srat(&SRAT_RAW[..n], &mut topo);
        }
        if let Some(n) = crate::boot::raynu_f_flag::copy_acpi_table(b"SLIT", &mut SLIT_RAW) {
            parse_slit(&SLIT_RAW[..n], &mut topo);
        }
    }
    let mut line = [0u8; 96];
    let n = format_f4_line(&topo, &mut line);
    if let Ok(s) = core::str::from_utf8(&line[..n]) {
        crate::boot::serial::write_line(s);
    }
    with_hw_topo(|t| *t = topo);
    crate::idrac::hw_events::note_boot_topology();
}

#[cfg(not(target_os = "uefi"))]
pub fn capture_pre_ebs() {}

#[cfg(target_os = "uefi")]
fn copy_smbios(out: &mut [u8]) -> Option<usize> {
    use uefi::table::cfg::ConfigTableEntry;
    const SMBIOS3: uefi::Guid = uefi::guid!("f2fd1544-9794-4a2c-992e-e5bbcf20e394");
    const SMBIOS2: uefi::Guid = uefi::guid!("eb9d2d31-2d88-11d3-9a16-0090273fc14d");
    let ptr = uefi::system::with_config_table(|entries: &[ConfigTableEntry]| {
        let mut v2: Option<*const u8> = None;
        for e in entries {
            if e.guid == SMBIOS3 && !e.address.is_null() {
                return Some(e.address.cast::<u8>());
            }
            if e.guid == SMBIOS2 && !e.address.is_null() {
                v2 = Some(e.address.cast::<u8>());
            }
        }
        v2
    })?;
    let mut ep = [0u8; 32];
    if !copy_phys(ptr, &mut ep) {
        return None;
    }
    if &ep[..5] == b"_SM3_" && ep[6] >= 24 && sum_ok(&ep[..ep[6] as usize]) {
        let max = u32::from_le_bytes(ep[12..16].try_into().ok()?) as usize;
        let addr = u64::from_le_bytes(ep[16..24].try_into().ok()?);
        return copy_table(addr, max, out);
    }
    if &ep[..4] == b"_SM_" && ep[5] >= 31 && sum_ok(&ep[..31]) {
        let len = u16::from_le_bytes(ep[0x16..0x18].try_into().ok()?) as usize;
        let addr = u64::from(u32::from_le_bytes(ep[0x18..0x1C].try_into().ok()?));
        return copy_table(addr, len, out);
    }
    None
}

#[cfg(target_os = "uefi")]
fn sum_ok(b: &[u8]) -> bool {
    b.iter().fold(0u8, |a, x| a.wrapping_add(*x)) == 0
}

#[cfg(target_os = "uefi")]
fn copy_table(addr: u64, declared: usize, out: &mut [u8]) -> Option<usize> {
    if addr == 0 || declared < 4 || out.is_empty() {
        return None;
    }
    let take = declared.min(out.len());
    if copy_phys(addr as *const u8, &mut out[..take]) {
        Some(take)
    } else {
        None
    }
}

#[cfg(target_os = "uefi")]
fn copy_phys(ptr: *const u8, dst: &mut [u8]) -> bool {
    if ptr.is_null() || dst.is_empty() {
        return false;
    }
    // SAFETY: `ptr` is an SMBIOS entry point or structure table from the
    // UEFI configuration table. Pre-EBS those pages are readable.
    // KANI-TARGET: F4 SMBIOS copy (outside Proven Core).
    unsafe {
        for (i, b) in dst.iter_mut().enumerate() {
            *b = core::ptr::read_unaligned(ptr.add(i));
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_struct(buf: &mut Vec<u8>, typ: u8, body: &[u8], strings: &[&[u8]]) {
        let len = 4 + body.len();
        assert!(len <= 255);
        buf.push(typ);
        buf.push(len as u8);
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(body);
        if strings.is_empty() {
            buf.push(0);
            buf.push(0);
        } else {
            for s in strings {
                buf.extend_from_slice(s);
                buf.push(0);
            }
            buf.push(0);
        }
    }

    fn type1(product: &[u8]) -> (Vec<u8>, Vec<Vec<u8>>) {
        let mut body = vec![0u8; 0x1B - 4];
        body[1] = 1; // product string index at formatted offset 0x05
        (body, vec![product.to_vec()])
    }

    #[test]
    fn smbios_keeps_populated_dimms_and_counts_empty_slots() {
        let mut table = Vec::new();
        let (body, strings) = type1(b"PowerEdge R640");
        let refs: Vec<&[u8]> = strings.iter().map(|s| s.as_slice()).collect();
        push_struct(&mut table, 1, &body, &refs);

        let mut empty = vec![0u8; 0x17 - 4];
        empty[0x0C - 4] = 0;
        empty[0x0D - 4] = 0;
        push_struct(&mut table, 17, &empty, &[]);

        let mut a1 = vec![0u8; 0x17 - 4];
        let size = 16384u16.to_le_bytes();
        a1[0x0C - 4] = size[0];
        a1[0x0D - 4] = size[1];
        a1[0x10 - 4] = 1;
        let speed = 2666u16.to_le_bytes();
        a1[0x15 - 4] = speed[0];
        a1[0x16 - 4] = speed[1];
        push_struct(&mut table, 17, &a1, &[b"A1"]);

        let mut b1 = vec![0u8; 0x20 - 4];
        b1[0x0C - 4] = 0xFF;
        b1[0x0D - 4] = 0x7F;
        b1[0x10 - 4] = 1;
        let ext = 65536u32.to_le_bytes();
        b1[0x1C - 4..0x20 - 4].copy_from_slice(&ext);
        push_struct(&mut table, 17, &b1, &[b"B1"]);

        push_struct(&mut table, 127, &[], &[]);

        let mut topo = HwTopology::empty();
        parse_smbios_table(&table, &mut topo);
        assert!(topo.smbios_ok);
        assert_eq!(&topo.system_product[..topo.system_product_len as usize], b"PowerEdge R640");
        assert_eq!(topo.total_slots, 3);
        assert_eq!(topo.populated_slots, 2);
        assert_eq!(topo.dimm_count, 2);
        assert_eq!(topo.total_ram_mib, 16384 + 65536);
        assert_eq!(&topo.dimms[0].locator[..2], b"A1");
        assert_eq!(topo.dimms[0].socket, 0);
        assert_eq!(topo.dimms[0].size_mib, 16384);
        assert_eq!(topo.dimms[0].speed_mts, 2666);
        assert_eq!(&topo.dimms[1].locator[..2], b"B1");
        assert_eq!(topo.dimms[1].socket, 1);
        assert_eq!(topo.dimms[1].size_mib, 65536);
    }

    fn srat_hdr(len: u32) -> [u8; 48] {
        let mut h = [0u8; 48];
        h[..4].copy_from_slice(b"SRAT");
        h[4..8].copy_from_slice(&len.to_le_bytes());
        h
    }

    #[test]
    fn srat_x2apic_and_slit_two_nodes() {
        let mut srat = Vec::new();
        srat.extend_from_slice(&srat_hdr(48));
        // Type 0, domain 0, enabled.
        let mut t0 = [0u8; 16];
        t0[0] = 0;
        t0[1] = 16;
        t0[2] = 0;
        t0[4] = 1;
        srat.extend_from_slice(&t0);
        // Type 1 memory, node 0, 32 GiB.
        let mut m0 = [0u8; 40];
        m0[0] = 1;
        m0[1] = 40;
        let len0 = (32u64 * 1024 * 1024 * 1024).to_le_bytes();
        m0[16..24].copy_from_slice(&len0);
        m0[28] = 1;
        srat.extend_from_slice(&m0);
        // Type 1 memory, node 1, 16 GiB.
        let mut m1 = [0u8; 40];
        m1[0] = 1;
        m1[1] = 40;
        m1[2] = 1;
        let len1 = (16u64 * 1024 * 1024 * 1024).to_le_bytes();
        m1[16..24].copy_from_slice(&len1);
        m1[28] = 1;
        srat.extend_from_slice(&m1);
        // Type 2 x2APIC, one CPU on node 0 and one on node 1.
        for dom in [0u32, 1] {
            let mut x = [0u8; 24];
            x[0] = 2;
            x[1] = 24;
            x[4..8].copy_from_slice(&dom.to_le_bytes());
            x[12] = 1;
            srat.extend_from_slice(&x);
        }
        let total = srat.len() as u32;
        srat[4..8].copy_from_slice(&total.to_le_bytes());

        let mut topo = HwTopology::empty();
        parse_srat(&srat, &mut topo);
        assert!(topo.srat_ok);
        assert_eq!(topo.numa_count, 2);
        assert_eq!(topo.numa[0].domain_id, 0);
        assert_eq!(topo.numa[0].cpu_count, 2);
        assert_eq!(topo.numa[0].ram_mib, 32 * 1024);
        assert_eq!(topo.numa[1].domain_id, 1);
        assert_eq!(topo.numa[1].cpu_count, 1);
        assert_eq!(topo.numa[1].ram_mib, 16 * 1024);

        let mut slit = vec![0u8; 44 + 4];
        let slit_len = slit.len() as u32;
        slit[..4].copy_from_slice(b"SLIT");
        slit[4..8].copy_from_slice(&slit_len.to_le_bytes());
        slit[36..44].copy_from_slice(&2u64.to_le_bytes());
        slit[44..48].copy_from_slice(&[10, 21, 21, 10]);
        parse_slit(&slit, &mut topo);
        assert!(topo.slit_ok);
        assert_eq!(topo.slit_n, 2);
        assert_eq!(topo.slit[0][0], 10);
        assert_eq!(topo.slit[0][1], 21);
        assert_eq!(topo.slit[1][0], 21);
        assert_eq!(topo.slit[1][1], 10);

        let mut line = [0u8; 96];
        topo.populated_slots = 2;
        topo.total_slots = 24;
        topo.total_ram_mib = 49152;
        let n = format_f4_line(&topo, &mut line);
        let s = core::str::from_utf8(&line[..n]).unwrap();
        assert_eq!(
            s,
            "boot: F4 hw topo dimms=2/24 ram_mib=49152 numa=2 slit=1 (ADR-005)"
        );
    }
}
