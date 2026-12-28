#[allow(unused_imports)]
use super::*;

/// GPA of the PML4E that maps `gva`. Iron `957e0ad`: CR3 `0x7fa01000`.
pub fn guest_uefi_pt_pml4e_gpa(cr3: u64, gva: u64) -> u64 {
    (cr3 & GUEST_UEFI_PT_ADDR_MASK).wrapping_add(((gva >> 39) & 0x1ff) * 8)
}

/// Read a PML4E via `peek` (32 MiB identity or mapped report-RAM).
pub fn guest_uefi_pt_walk_pml4e<F: Fn(u64) -> u64>(peek: F, cr3: u64, gva: u64) -> u64 {
    peek(guest_uefi_pt_pml4e_gpa(cr3, gva))
}

/// Read a PDPTE (or the 1 GiB leaf) via `peek`.
pub fn guest_uefi_pt_walk_pdpte<F: Fn(u64) -> u64>(peek: F, cr3: u64, gva: u64) -> u64 {
    let e4 = guest_uefi_pt_walk_pml4e(&peek, cr3, gva);
    if (e4 & GUEST_UEFI_PT_PRESENT) == 0 {
        return 0;
    }
    peek((e4 & GUEST_UEFI_PT_ADDR_MASK).wrapping_add(((gva >> 30) & 0x1ff) * 8))
}

/// Read a PDE (or the 2 MiB / 1 GiB leaf) via `peek`.
pub fn guest_uefi_pt_walk_pde<F: Fn(u64) -> u64>(peek: F, cr3: u64, gva: u64) -> u64 {
    let e3 = guest_uefi_pt_walk_pdpte(&peek, cr3, gva);
    if (e3 & GUEST_UEFI_PT_PRESENT) == 0 || (e3 & GUEST_UEFI_PT_LARGE) != 0 {
        return e3;
    }
    peek((e3 & GUEST_UEFI_PT_ADDR_MASK).wrapping_add(((gva >> 21) & 0x1ff) * 8))
}

/// Read a 4 KiB PTE via `peek`, or 0 if the walk is still a large leaf.
pub fn guest_uefi_pt_walk_pte<F: Fn(u64) -> u64>(peek: F, cr3: u64, gva: u64) -> u64 {
    let e2 = guest_uefi_pt_walk_pde(&peek, cr3, gva);
    if (e2 & GUEST_UEFI_PT_PRESENT) == 0 || (e2 & GUEST_UEFI_PT_LARGE) != 0 {
        return 0;
    }
    peek((e2 & GUEST_UEFI_PT_ADDR_MASK).wrapping_add(((gva >> 12) & 0x1ff) * 8))
}

/// 2 MiB leaf in `[2GiB, 4GiB)` that is not PAT-UC (iron `c70768b` `0x80000083`).
pub fn guest_uefi_pt_pde_is_wb_hole(e: u64) -> bool {
    (e & GUEST_UEFI_PT_PRESENT) != 0
        && (e & GUEST_UEFI_PT_LARGE) != 0
        && (e & (GUEST_UEFI_PT_PCD | GUEST_UEFI_PT_PWT))
            != (GUEST_UEFI_PT_PCD | GUEST_UEFI_PT_PWT)
}

/// PAT-UC 2 MiB leaf for a hole GPA (PCD+PWT, not 73576cc UC-).
pub fn guest_uefi_pt_pde_pat_uc(gpa: u64) -> u64 {
    (gpa & !0x1F_FFFF) | GUEST_UEFI_PT_LARGE_2M_UC
}

/// Clear PWT/PCD on a table entry and set USER (PageTableLib ANDs U/S).
pub fn guest_uefi_pt_table_user(e: u64) -> u64 {
    if (e & GUEST_UEFI_PT_PRESENT) == 0 || (e & GUEST_UEFI_PT_LARGE) != 0 {
        e
    } else {
        (e & !(GUEST_UEFI_PT_PWT | GUEST_UEFI_PT_PCD)) | GUEST_UEFI_PT_USER
    }
}

/// Paint live CR3 `[2GiB, 4GiB)` 2 MiB leaves to PAT-UC via peek/poke.
///
/// Iron `c70768b`: P2 admit UC (`mtrrv=1` `mtrr0=0x80000000`) then ASSERT
/// `insn=ebecc9c3` `pde8000=0x80000083` `cr3=0x7fa01000`. 32 MiB
/// `identity_sync_live_mtrr_uc_hole` returns 0 (`pml4 >= ram_len`).
/// f07a597 PAT-UC matched MTRR on **low** CR3 and still ASSERTed because
/// GCD mixed `[32MiB, 4GiB)`. CMOS 2 GiB split GCD; this paints the high
/// CR3. Do **not** skip `ebecc9c3`. Do **not** tick-sync 1GiB (`1de9389`).
pub fn guest_uefi_pt_paint_live_uc_hole<Peek, Poke>(peek: Peek, poke: Poke, cr3: u64) -> u32
where
    Peek: Fn(u64) -> u64,
    Poke: Fn(u64, u64) -> bool,
{
    if cr3 == 0 {
        return 0;
    }
    let mut n = 0u32;
    let pml4 = cr3 & GUEST_UEFI_PT_ADDR_MASK;
    let e4 = peek(pml4);
    if (e4 & GUEST_UEFI_PT_PRESENT) == 0 || (e4 & GUEST_UEFI_PT_LARGE) != 0 {
        return 0;
    }
    let e4c = guest_uefi_pt_table_user(e4);
    if e4c != e4 && poke(pml4, e4c) {
        n = n.saturating_add(1);
    }
    let pdpt = e4c & GUEST_UEFI_PT_ADDR_MASK;
    if pdpt == 0 {
        return n;
    }
    for i in 0..4u64 {
        let slot = pdpt.wrapping_add(i * 8);
        let e = peek(slot);
        let c = guest_uefi_pt_table_user(e);
        if c != e && poke(slot, c) {
            n = n.saturating_add(1);
        }
    }
    for pdpt_i in 2..=3u64 {
        let e3 = peek(pdpt.wrapping_add(pdpt_i * 8));
        let e3c = guest_uefi_pt_table_user(e3);
        if (e3c & GUEST_UEFI_PT_PRESENT) == 0 || (e3c & GUEST_UEFI_PT_LARGE) != 0 {
            continue;
        }
        let pd = e3c & GUEST_UEFI_PT_ADDR_MASK;
        if pd == 0 {
            continue;
        }
        for i in 0..512u64 {
            let gpa = (pdpt_i * 512 + i) * GUEST_UEFI_REPORT_RAM_PAGE;
            let slot = pd.wrapping_add(i * 8);
            let e = peek(slot);
            if e != 0 && !guest_uefi_pt_pde_is_wb_hole(e) {
                continue;
            }
            let want = guest_uefi_pt_pde_pat_uc(gpa);
            if e != want && poke(slot, want) {
                n = n.saturating_add(1);
            }
        }
    }
    n
}

/// HV SPLIT4K PT for GPA 0 (`GUEST_UEFI_HV_PML4+IDENTITY_4G_BYTES`, `0x40B000`).
/// Live high CR3 points PD[0] here. Was `0x20B000` when identity lived at 2 MiB.
pub fn guest_uefi_gpa0_split_pt_gpa() -> u64 {
    crate::vmx::guest_pt::identity_split_pt_gpa(GUEST_UEFI_HV_PML4, 0)
}

/// True when PD[0] is a 2 MiB identity leaf (iron `4ae87de` `pde0=0xe3`).
/// Phys must be 0 — a 2 MiB leaf at another frame is not GPA 0 identity.
pub fn guest_uefi_pt_pde0_is_2m(e: u64) -> bool {
    (e & GUEST_UEFI_PT_PRESENT) != 0
        && (e & GUEST_UEFI_PT_LARGE) != 0
        && (e & GUEST_UEFI_PT_ADDR_MASK) == 0
}

/// Split live CR3 GPA 0 from 2 MiB to 4 K so no leaf spans 1 MiB fixed-MTRR.
///
/// Iron `4ae87de`: `MTRR UC live PT painted n=1029` `pde8000=0x800000ff`
/// `mtrr0=0x80000000` then ASSERT `insn=ebecc9c3` `pde0=0xe3` `pte0=0`.
/// PAT-UC+MTRR match on high CR3 (and CMOS 2 GiB GCD) still ASSERTs.
/// `identity_split_gpa0_fixed_mtrr` returns TableOutOfRam for
/// `cr3=0x7fa01000`. Fill the HV PT at [`guest_uefi_gpa0_split_pt_gpa`]
/// and poke live PD[0]. Do **not** skip `ebecc9c3`. Nested skips via
/// [`guest_uefi_gpa0_split_now`].
pub fn guest_uefi_pt_split_gpa0<Peek, Poke>(
    peek: Peek,
    poke: Poke,
    cr3: u64,
    pt_gpa: u64,
) -> u32
where
    Peek: Fn(u64) -> u64,
    Poke: Fn(u64, u64) -> bool,
{
    if cr3 == 0 || pt_gpa == 0 || (pt_gpa & 0xFFF) != 0 {
        return 0;
    }
    let e4 = guest_uefi_pt_walk_pml4e(&peek, cr3, 0);
    if (e4 & GUEST_UEFI_PT_PRESENT) == 0 || (e4 & GUEST_UEFI_PT_LARGE) != 0 {
        return 0;
    }
    let e3 = guest_uefi_pt_walk_pdpte(&peek, cr3, 0);
    if (e3 & GUEST_UEFI_PT_PRESENT) == 0 || (e3 & GUEST_UEFI_PT_LARGE) != 0 {
        return 0;
    }
    let pd = e3 & GUEST_UEFI_PT_ADDR_MASK;
    if pd == 0 {
        return 0;
    }
    let e2 = peek(pd);
    if !guest_uefi_pt_pde0_is_2m(e2) {
        return 0;
    }
    let mut n = 0u32;
    for i in 0..512u64 {
        let gpa = i * 4096;
        let leaf = guest_uefi_pt_leaf_4k_for(gpa);
        if poke(pt_gpa.wrapping_add(i * 8), leaf) {
            n = n.saturating_add(1);
        }
    }
    if poke(pd, pt_gpa | GUEST_UEFI_PT_TABLE) {
        n = n.saturating_add(1);
    }
    n
}

/// Iron `e368e86` PAT-UC `[0xA0000, 1MiB)` (`pte_a0000=0xa007f`) and
/// still ASSERTed. Iron `fd041bb` left `C0000` WB; CpuDxe then UC'd
/// `mtrr268`. GCD SystemMemory is WB-only — forcing UC is the failure.
/// Always false: GPA0 4K leaves stay WB (`0x67`).
pub fn guest_uefi_gpa_in_vga_fix_uc(_gpa: u64) -> bool {
    false
}

/// 4 K identity leaf: PAT-UC in the VGA FIX hole, WB elsewhere.
pub fn guest_uefi_pt_leaf_4k_for(gpa: u64) -> u64 {
    let f = if guest_uefi_gpa_in_vga_fix_uc(gpa) {
        GUEST_UEFI_PT_LEAF_4K_UC
    } else {
        GUEST_UEFI_PT_LEAF_4K
    };
    (gpa & !0xFFFu64) | f
}

/// Paint live CR3 GPA0 4 K VGA framebuffer leaves to PAT-UC.
/// Iron `ddbd866`: `pte_a0000=0xa0067` WB vs coerced FIX UC.
/// Iron `e368e86`: `pte_a0000=0xa007f` `pte_c0000=0xc007f` still ASSERT
/// `calltgt=0x7f8e21a5` (DebugAssert prologue). Paint `[0xA0000, 0xC0000)`
/// only. Do **not** skip `ebecc9c3`.
pub fn guest_uefi_pt_paint_vga_uc<Peek, Poke>(peek: Peek, poke: Poke, cr3: u64) -> u32
where
    Peek: Fn(u64) -> u64,
    Poke: Fn(u64, u64) -> bool,
{
    if cr3 == 0 {
        return 0;
    }
    let e4 = guest_uefi_pt_walk_pml4e(&peek, cr3, 0);
    if (e4 & GUEST_UEFI_PT_PRESENT) == 0 || (e4 & GUEST_UEFI_PT_LARGE) != 0 {
        return 0;
    }
    let e3 = guest_uefi_pt_walk_pdpte(&peek, cr3, 0);
    if (e3 & GUEST_UEFI_PT_PRESENT) == 0 || (e3 & GUEST_UEFI_PT_LARGE) != 0 {
        return 0;
    }
    let pd = e3 & GUEST_UEFI_PT_ADDR_MASK;
    if pd == 0 {
        return 0;
    }
    let e2 = peek(pd);
    if (e2 & GUEST_UEFI_PT_PRESENT) == 0 || (e2 & GUEST_UEFI_PT_LARGE) != 0 {
        return 0;
    }
    let pt = e2 & GUEST_UEFI_PT_ADDR_MASK;
    if pt == 0 {
        return 0;
    }
    let mut n = 0u32;
    let mut gpa = crate::vmx::guest_pt::IDENTITY_VGA_A0000;
    while gpa < crate::vmx::guest_pt::IDENTITY_VGA_C0000 {
        let i = gpa >> 12;
        let slot = pt.wrapping_add(i * 8);
        let want = guest_uefi_pt_leaf_4k_for(gpa);
        let e = peek(slot);
        if e != want && poke(slot, want) {
            n = n.saturating_add(1);
        }
        gpa = gpa.wrapping_add(4096);
    }
    n
}

/// SDM 28.2.1 EPT-violation qualification bit 1 is a data write.
pub fn guest_uefi_ept_qual_is_write(qual: u64) -> bool {
    (qual & (1 << 1)) != 0
}

/// SDM 28.2.1 EPT-violation qualification bit 2 is an instruction fetch.
pub fn guest_uefi_ept_qual_is_fetch(qual: u64) -> bool {
    (qual & (1 << 2)) != 0
}

/// SDM 28.2.1 bit 8: GPA is a guest paging-structure entry. Bits 2:0 are
/// the **original** access (read/write/fetch), not a store to that GPA.
pub fn guest_uefi_ept_qual_is_walk(qual: u64) -> bool {
    (qual & (1 << 8)) != 0
}

/// Scratch HPA is for **data writes** to the hole (firmware PT stores).
/// Iron `da2c9c4`: `guest_uefi_ept_scratch_on_qual` also treated fetch as
/// scratch; sequential `0xC0000000..0xC3C00000` then cap `gpa=0xc3e00000`
/// `qual=0x184` (fetch + GLA valid + bit 8 walk) RIP `0x3dfffff`. Bit 8
/// walks **read** the PTE; bits 2:0 are the original access. Do not
/// scratch fetch or paging-structure reads (do not bulk 2–4 GiB).
pub fn guest_uefi_ept_scratch_on_qual(qual: u64) -> bool {
    guest_uefi_ept_qual_is_write(qual)
}

/// Hole RO is a data-read of zeros (PTE walks). Instruction fetch of that
/// GPA must not execute the dedicated zero page.
///
/// Iron `19b0c11`: `qual=0x184` walks stay; fetch-without-walk at
/// `rip=0x27e22d5` executed zeros then MMIO n=4..256.
pub fn guest_uefi_ept_hole_ro_on_qual(qual: u64) -> bool {
    !(guest_uefi_ept_qual_is_fetch(qual) && !guest_uefi_ept_qual_is_walk(qual))
}

/// Dedicated-zero hole RO is read-only, never executable.
///
/// INVARIANTS:
/// - Iron `19b0c11` R+X fetch of `0x27e22d5` is false
///
/// VERIFICATION: L1 (host tests)
pub fn guest_uefi_ept_hole_ro_allows_execute() -> bool {
    false
}

/// RIP has left the 32 MiB guest-UEFI slab into the identity gap.
///
/// Iron `19b0c11`: `rip=0x27e22d5` then `0x3ed00001` then 2 MiB MMIO walk.
pub fn guest_uefi_rip_is_hole_execute(rip: u64) -> bool {
    rip >= GUEST_UEFI_LOW_RAM_BYTES
        && rip < crate::vmx::guest_pt::IDENTITY_MTRR_UC_FLOOR
}

/// Hole RO identity must be a dedicated zero frame, never the live HPET sink.
///
/// INVARIANTS:
/// - Iron `f93caee` `EPT hole ro` onto `SINK_HPA` (HPET as PTEs) is false
/// - Distinct non-zero HPAs is true
///
/// VERIFICATION: L1 (host tests)
pub fn guest_uefi_hole_ro_uses_dedicated_zero(hole_zero_hpa: u64, sink_hpa: u64) -> bool {
    hole_zero_hpa != 0 && sink_hpa != 0 && hole_zero_hpa != sink_hpa
}

/// SDM 27.2.1 #PF bits 0+1 set, reserved (bit 3) clear: present+write.
pub fn guest_uefi_pf_error_is_present_write(err: u64) -> bool {
    (err & 1) != 0 && (err & 2) != 0 && (err & GUEST_UEFI_PF_ERR_RSVD) == 0
}

/// Iron `06b011a`: `err=0x3` stack write in the 32 MiB slab. Not MMIO.
/// Do not identity-map every present+write `#PF` (protection faults stay).
pub fn guest_uefi_pf_should_fix_ram_wp(err: u64, cr2: u64) -> bool {
    guest_uefi_pf_error_is_present_write(err) && cr2 < GUEST_UEFI_LOW_RAM_BYTES
}

/// SDM 28.2.1 I/O qualification bit 4.
pub fn guest_uefi_io_qual_is_string(qual: u64) -> bool {
    (qual & GUEST_UEFI_IO_QUAL_STRING) != 0
}

/// SDM 28.2.1 I/O qualification bit 5.
pub fn guest_uefi_io_qual_is_rep(qual: u64) -> bool {
    (qual & GUEST_UEFI_IO_QUAL_REP) != 0
}

/// How many I/O iterations this VMEXIT should emulate.
///
/// Nested Intel `06b011a`: `ataio=236` then `packet=0` because `skip_insn`
/// advanced past the whole `rep insw` after one 16-bit `ata_io`.
pub fn guest_uefi_io_string_count(qual: u64, rcx: u64) -> u64 {
    if !guest_uefi_io_qual_is_string(qual) {
        return 1;
    }
    if !guest_uefi_io_qual_is_rep(qual) {
        return 1;
    }
    if rcx == 0 {
        return 0;
    }
    rcx.min(GUEST_UEFI_IO_STRING_CAP)
}

/// Nested Intel `1e0f4a7`: `rep insw` on fw_cfg `0x511` wrote guest RAM
/// and then `#PF` `cr2=0x205f18` (inside HV identity tables) `4G n=2`,
/// `cr2=-1`, stop `rip=0x28f402` `BOTH` missing. Iron COM2 same commit:
/// `io string 0x511` then CpuDxe ASSERT `callerrip=0x1f21193`
/// `lastmsr=0x23f` `mtrr0=0x80000000` `imgentry=0x1dd97d3` `rip=0x3d2be4`
/// `pci_ide=0` (never `identity SPLIT n=2`). ATA data-register FIFOs
/// (`IoReadFifo16` IDENTIFY / PACKET), including BAR-relocated command
/// blocks. Status/control ports are not FIFOs.
///
/// Iron COM2 after product-ISO ACPI files: Linux `efi:` had no `ACPI=`
/// and `ACPI: OSL: System description tables not found` because OVMF
/// `QemuFwCfgInitialize` is `IoReadFifo8` (`rep insb` from `0x511`).
/// One-shot + `skip_insn` left the signature buffer as zeros, so
/// `mQemuFwCfgSupported=FALSE` and `InstallQemuFwCfgTables` never
/// selected `etc/table-loader`. fw_cfg IoReadFifo8 fills RAM. Dest
/// overlapping HV identity PML4 is still skipped. Nested `1e0f4a7`
/// dest `0x205f18` is ordinary RAM after HV identity PML4 0x400000.
/// PEI dest holds ACPI tables (overlay n<=16 cannot). Not `ISO-INSTALL-OK`.
///
/// COM1/COM2 THR/RBR (`0x3F8` / `0x2F8`) also fill RAM: Windows `serial.sys`
/// `WRITE_PORT_BUFFER_UCHAR` / `READ_PORT_BUFFER_UCHAR` is `rep outsb` /
/// `rep insb`. Other UART registers stay one-shot.
pub fn guest_uefi_io_string_fills_ram(port: u16) -> bool {
    crate::devices::ide_cdrom::is_ata_data_port(port)
        || guest_uefi_fwcfg_string_fills_ram(port)
        || is_com_data_port(port)
}

/// COM1/COM2 data ports only (THR/RBR). IER/IIR/LCR/MCR/LSR/MSR stay false.
pub fn is_com_data_port(port: u16) -> bool {
    port == 0x02F8 || port == 0x03F8
}

/// OVMF `IoReadFifo8` / `QemuFwCfgReadBytes` from fw_cfg data `0x511`.
/// fw_cfg IoReadFifo8. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_fwcfg_string_fills_ram(port: u16) -> bool {
    crate::devices::guest_platform::is_fwcfg_data_port(port)
}

/// Do not DMA fw_cfg FIFO bytes onto the HV identity PML4 (iron `1e0f4a7`
/// `cr2=0x205f18` was inside the old 2 MiB window). skip HV identity PML4 dest.
/// COM2 prints dest= and n= so a 2d6b109 boot shows whether
/// QemuFwCfgInitialize's signature was skipped. n<=16 can overlay then
/// restore on the next VM-exit (dest still in the reserved window; PD[3]
/// is not on the compare walk). HV identity PML4 0x400000 puts PEI stack
/// dest `0x205f18` in ordinary RAM so file-dir / ACPI blobs fill without
/// overlay. fw_cfg string skip HV identity dest. fw_cfg identity overlay.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_io_string_dest_ok(linear: u64) -> bool {
    let start = crate::devices::guest_platform::HV_IDENTITY_PML4;
    let end = start.saturating_add(crate::devices::guest_platform::HV_IDENTITY_PML4_BYTES);
    linear < start || linear >= end
}

/// COM2 prefix when [`guest_uefi_io_string_dest_ok`] is false and overlay
/// cannot run. fw_cfg string skip HV identity dest. Not `ISO-INSTALL-OK`.
pub const GUEST_UEFI_FWCFG_SKIP_HV_IDENTITY_PREFIX: &str =
    "boot: guest-UEFI fw_cfg string skip HV identity dest=0x";

/// QemuFwCfgInitialize signature is 4 bytes. Cap keeps PD[3] smash tiny.
/// fw_cfg identity overlay. Not `ISO-INSTALL-OK`.
pub const GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_CAP: u64 = 16;

/// COM2 prefix when overlay fills dest then restores PTEs on the next exit.
/// fw_cfg identity overlay. Not `ISO-INSTALL-OK`.
pub const GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_PREFIX: &str =
    "boot: guest-UEFI fw_cfg identity overlay dest=0x";

/// True when a fw_cfg `rep insb` dest is inside the HV identity PML4 and
/// small enough to overlay then restore. DF must be clear (OVMF IoReadFifo8).
/// fw_cfg identity overlay. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_fwcfg_identity_overlay(port: u16, dest: u64, nbytes: u64, df: bool) -> bool {
    if df || nbytes == 0 || nbytes > GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_CAP {
        return false;
    }
    if !guest_uefi_fwcfg_string_fills_ram(port) {
        return false;
    }
    if guest_uefi_io_string_dest_ok(dest) {
        return false;
    }
    let start = crate::devices::guest_platform::HV_IDENTITY_PML4;
    let end = start.saturating_add(crate::devices::guest_platform::HV_IDENTITY_PML4_BYTES);
    let dest_end = dest.saturating_add(nbytes);
    dest >= start && dest_end <= end && dest_end >= dest
}

/// COM2 when dest_ok fw_cfg `IoReadFifo8` n>overlay cap fills ordinary RAM
/// (file dir / table-loader / ACPI tables). Overlay cannot hold those.
/// fw_cfg dest_ok fill dest. Not `ISO-INSTALL-OK`.
pub const GUEST_UEFI_FWCFG_DEST_OK_FILL_PREFIX: &str =
    "boot: guest-UEFI fw_cfg dest_ok fill dest=0x";

/// First file dir, table-loader, ACPI tables ZONE_FSEG, and copies.
/// FSEG dest holds ACPI tables (conventional 640KiB, not PEI stack).
/// FADT FACS. dest_ok fill log cap 8. Not `ISO-INSTALL-OK`.
pub const GUEST_UEFI_FWCFG_DEST_OK_FILL_LOG_CAP: u32 = 8;

/// True when a fw_cfg string INS dest is ordinary RAM and larger than overlay.
/// PEI dest holds ACPI tables. fw_cfg dest_ok fill dest. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_fwcfg_dest_ok_fill(port: u16, dest: u64, nbytes: u64, df: bool) -> bool {
    if df || nbytes <= GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_CAP {
        return false;
    }
    if !guest_uefi_fwcfg_string_fills_ram(port) {
        return false;
    }
    guest_uefi_io_string_dest_ok(dest)
}

/// COM2 dest_ok fill after at least one byte stored. dest_ok fill log cap 8.
pub fn guest_uefi_fwcfg_dest_ok_fill_should_log(logged: u32) -> bool {
    logged < GUEST_UEFI_FWCFG_DEST_OK_FILL_LOG_CAP
}

/// Compatibility/protected mode uses EDI/ESI/ECX, not the 64-bit regs.
pub fn guest_uefi_io_addr_reg(reg: u64, long_mode: bool) -> u64 {
    if long_mode {
        reg
    } else {
        reg as u32 as u64
    }
}

/// RDI/RSI step after one INS/OUTS. DF is RFLAGS bit 10.
pub fn guest_uefi_io_string_advance(addr: u64, size: u8, df: bool) -> u64 {
    let step = u64::from(size);
    if df {
        addr.wrapping_sub(step)
    } else {
        addr.wrapping_add(step)
    }
}

/// Iron `b25d75b` / `577c9eb`: unused 32 MiB slab is `0xAF` fill. RIP in
/// that fill is wild control flow. Do not resume.
pub fn guest_uefi_insn_is_poison_fill(b0: u8, b1: u8, b2: u8, b3: u8) -> bool {
    b0 == 0xAF && b1 == 0xAF && b2 == 0xAF && b3 == 0xAF
}
/// SDM 27.2.1 #PF error bit 3 is RSVD.
pub const GUEST_UEFI_PF_ERR_RSVD: u64 = 1 << 3;
/// Cap identity-map #PF fixups in the 32 MiB slab (not a skip of `eb ec`).
pub const GUEST_UEFI_PF_IDENTITY_CAP: u32 = 256;

/// SDM 27.2.1 #PF error bit 0 is P (0 = not-present).
pub fn guest_uefi_pf_error_is_not_present(err: u64) -> bool {
    (err & 1) == 0
}

/// SDM 27.2.1 #PF error bit 3 is RSVD (reserved PTE bit, including NX when NXE=0).
pub fn guest_uefi_pf_error_is_reserved(err: u64) -> bool {
    (err & GUEST_UEFI_PF_ERR_RSVD) != 0
}

/// Iron `e40bee0`: extra DRAM `pool=1008 extra=846 no-zero` then
/// `Loaded initrd` then long-mode `#PF` `rip=0xffffffffbee19755`
/// `cr2=0xffff88807e2a3000` `err=0` `cr3=0xdeee000`. OVMF identity
/// fixup does not apply. Not `ISO-INSTALL-OK`.
pub const GUEST_UEFI_IRON_LINUX_PF_CR2: u64 = 0xffff_8880_7e2a_3000;
pub const GUEST_UEFI_IRON_LINUX_PF_RIP: u64 = 0xffff_ffff_bee1_9755;
/// Iron COM2 after `#PF linux deliver` `err=0x0`: `native_cpuid` helper.
pub const GUEST_UEFI_IRON_LINUX_CPUID_RIP: u64 = 0xffff_ffff_8408_1783;
/// Linux 4-level `PAGE_OFFSET` direct map. Not a sign-extended 32-bit hole.
pub const GUEST_UEFI_LINUX_DIRECT_MAP: u64 = 0xffff_8880_0000_0000;
pub const GUEST_UEFI_LINUX_DIRECT_MAP_MASK: u64 = 0xffff_fff0_0000_0000;

/// Linux 4-level direct-map CR2 (`0xffff8880_…`).
pub fn guest_uefi_pf_is_linux_direct_map(cr2: u64) -> bool {
    (cr2 & GUEST_UEFI_LINUX_DIRECT_MAP_MASK) == GUEST_UEFI_LINUX_DIRECT_MAP
}

/// High-half RIP: Linux kernel, not OVMF identity (`0x7ee…` / `0x3xxxxx`).
///
/// Deliver `#PF` to the guest IDT (`early_make_pgtable`) instead of
/// stopping or rebuilding SEC page tables.
pub fn guest_uefi_pf_should_deliver_to_guest(rip: u64) -> bool {
    // An AP never runs firmware. A low RIP is its trampoline (ADR-023).
    // vCPU 0 keeps the high-half test, which is what `main` does.
    slot::current_vcpu() != 0 || (rip & (1u64 << 63)) != 0
}

/// Real-mode entry an AP takes after SIPI `page`: selector, base, RIP.
pub const fn sipi_entry(page: u8) -> (u16, u64, u64) {
    ((page as u16) << 8, (page as u64) << 12, 0)
}

/// Primary proc-based controls for an AP: no interrupt-window, no NMI-window.
pub const fn ap_mirror_primary(ctrl: u64) -> u64 {
    ctrl & !((1u64 << 2) | (1u64 << 22))
}

/// VM-entry controls for an AP: not an IA-32e guest. It starts in real mode.
pub const fn ap_mirror_entry(ctrl: u64) -> u64 {
    ctrl & !(1u64 << 9)
}

/// AP bring-up: Off, then WaitSipi after INIT, then Running after one SIPI.
pub const AP_OFF: u8 = 0;
pub const AP_WAIT_SIPI: u8 = 1;
pub const AP_RUNNING: u8 = 2;

pub const fn ap_state_step(state: u8, init: bool, sipi: bool) -> u8 {
    if init {
        AP_WAIT_SIPI
    } else if sipi && state == AP_WAIT_SIPI {
        AP_RUNNING
    } else {
        state
    }
}

/// SDM 24.8.3: VM-entry interruption type = NMI.
pub const GUEST_UEFI_INTR_TYPE_NMI: u32 = 2;
/// SDM 24.8.3: VM-entry interruption type = hardware exception.
pub const GUEST_UEFI_INTR_TYPE_HW_EXCEPTION: u32 = 3;
/// SDM 24.8.3: deliver error code with the injected exception.
pub const GUEST_UEFI_INTR_DELIVER_CODE: u32 = 1 << 11;
/// SDM 24.8.3: valid bit in VM-entry interruption-information.
pub const GUEST_UEFI_INTR_INFO_VALID: u32 = 1 << 31;
/// Packed VM-entry interruption-info for guest `#PF` (vector 14).
///
/// Drop exception-bitmap bit 14 **before** this inject: an injected `#PF`
/// that is still intercepted immediately VM-exits (SDM 26.5).
pub const GUEST_UEFI_LINUX_PF_ENTRY_INFO: u32 = 14
    | (GUEST_UEFI_INTR_TYPE_HW_EXCEPTION << 8)
    | GUEST_UEFI_INTR_DELIVER_CODE
    | GUEST_UEFI_INTR_INFO_VALID;

/// Packed VM-entry interruption-info for a guest NMI (vector 2, type 2).
///
/// Pin-based NMI exiting delivers `reason=0` `vec=2`. Inject as NMI, not a
/// hardware exception (type 3 would #UD-entry). linux NMI inject.
pub fn guest_uefi_nmi_entry_info() -> u32 {
    2 | (GUEST_UEFI_INTR_TYPE_NMI << 8) | GUEST_UEFI_INTR_INFO_VALID
}

/// Product-ISO Linux: re-inject a pin-exited NMI. iso=0 firmware resumes.
pub fn guest_uefi_linux_nmi_should_inject(linux: bool, vec: u8) -> bool {
    linux && vec == 2
}

/// virtio MMIO eax fallback (iron `1a2544d` Freeing initrd then xcr0).
/// `virtio_pci` is a `device_initcall` after `populate_rootfs`; decode fail
/// stopped the private VMCS (IOAPIC skips; xAPIC EAX-fallbacks). Same skip
/// window as [`xapic_fetch_miss_eax_fallback`]. iso=0 decode fail still stops
/// so E4 SHELL is not starved of leftover DRAM (nested `1a4b687` `/init`
/// SIGSEGV `exitcode=0xb` CR2 `ffff888000000413`). Empty peek + VMCS len 0
/// still EAX-fallbacks with skip 3 on Linux only (linux EAX fallback skip 3).
pub fn virtio_mmio_eax_fallback(linux: bool, fetched_n: usize, insn_len: u64) -> bool {
    virtio_mmio_eax_fallback_len(linux, fetched_n, insn_len) != 0
}

/// When VMCS/effective length is 0 or longer than the peek, decode with
/// `min(fetched, 15)` so Linux `movl mem, %reg` (`"=r"` not `"=a"`) is not
/// an EAX guess. A 16-byte peek still decodes with cap 15. linux MMIO decode retry.
pub fn virtio_mmio_retry_decode_len(fetched_n: usize, insn_len: u64) -> u64 {
    if insn_len >= 1 && insn_len <= 15 && insn_len <= fetched_n as u64 {
        0
    } else {
        let cap = fetched_n.min(15) as u64;
        if cap >= 1 {
            cap
        } else {
            0
        }
    }
}

/// Linux EAX fallback skip length after decode still fails.
///
/// Prefer a valid VMCS 1–15, else fetched 1–15 (not a 16-byte peek), else
/// skip 3 when the peek is empty (`movl r/m32, r32`). iso=0 stays 0.
pub fn virtio_mmio_eax_fallback_len(linux: bool, fetched_n: usize, insn_len: u64) -> u64 {
    if !linux {
        return 0;
    }
    if insn_len >= 1 && insn_len <= 15 {
        insn_len
    } else if fetched_n >= 1 && fetched_n <= 15 {
        fetched_n as u64
    } else if fetched_n == 0 && (insn_len == 0 || insn_len > 15) {
        3
    } else {
        0
    }
}

/// Access width for Linux EAX fallback (virtio-pci packed common cfg).
///
/// Status `0x14` is a byte. A 32-bit store of stale EAX after a failed
/// `movb $0` leaves `virtio_reset` spinning on nonzero status.
/// virtio MMIO eax fallback size. Not `ISO-INSTALL-OK`.
pub fn virtio_mmio_eax_fallback_size(off: u16) -> u8 {
    match off {
        0x10 | 0x12 | 0x16 | 0x18 | 0x1A | 0x1C | 0x1E => 2,
        0x14 | 0x15 => 1,
        0x100 => 1,
        _ => 4,
    }
}

/// Pack VM-entry interruption-info for a hardware exception.
pub fn guest_uefi_hw_exception_entry_info(vector: u8, deliver_code: bool) -> u32 {
    let mut info = u32::from(vector)
        | (GUEST_UEFI_INTR_TYPE_HW_EXCEPTION << 8)
        | GUEST_UEFI_INTR_INFO_VALID;
    if deliver_code {
        info |= GUEST_UEFI_INTR_DELIVER_CODE;
    }
    info
}

/// Pack VM-entry interruption-info for a Linux `#PF` inject.
pub fn guest_uefi_linux_pf_entry_info() -> u32 {
    guest_uefi_hw_exception_entry_info(14, true)
}

/// After high-half Linux takes over, use G0's bitmap: do not intercept
/// `#PF` / `#UD` / `#GP` (M3.10 `#UD` at serial8250). Keep `#DF`.
pub fn guest_uefi_linux_exception_bitmap() -> u32 {
    crate::vmx::fields::LINUX_EXCEPTION_BITMAP
}

/// PIC/LAPIC must not steal `VM_ENTRY_INTERRUPTION_INFO` while a Linux
/// exception inject is pending (that would clobber CR2 in the IRQ handler).
pub fn guest_uefi_linux_pf_blocks_irq(pending_cr2: u64) -> bool {
    pending_cr2 != 0
}

/// Same as [`guest_uefi_linux_pf_blocks_irq`] plus a non-#PF inject (e.g. `#UD`).
pub fn guest_uefi_linux_exc_blocks_irq(pending_cr2: u64, inject: bool) -> bool {
    pending_cr2 != 0 || inject
}
