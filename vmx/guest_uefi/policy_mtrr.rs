#[allow(unused_imports)]
use super::*;

/// Variable MTRR mask: Valid (bit 11) plus address bits below MAXPHYADDR.
pub fn guest_uefi_mtrr_var_mask_sanitize(value: u64, phys_bits: u32) -> u64 {
    let addr = if (12..64).contains(&phys_bits) {
        ((1u64 << phys_bits) - 1) & !0xFFFu64
    } else {
        0x000F_FFFF_FFFF_F000
    };
    (value & (1 << 11)) | (value & addr)
}

/// OVMF 4M `[FD.MEMFD]` base (`0x800000`). Iron `d5fceb1` #PF operand sits here.
pub const GUEST_UEFI_MEMFD_BASE: u64 = 0x800000;
/// Hypervisor 4 GiB identity PML4. Below MEMFD so CpuDxe heap cannot clobber
/// CR3 (iron `101b8ec` `pde=0x30646870` at `0x800000`).
/// HV identity PML4 0x400000 (not 0x200000 PEI stack).
pub const GUEST_UEFI_HV_PML4: u64 = 0x400000;
const _: () = {
    assert!(GUEST_UEFI_HV_PML4 == crate::devices::guest_platform::HV_IDENTITY_PML4);
    assert!(GUEST_UEFI_HV_PML4 == crate::vmx::guest_pt::IDENTITY_HV_PML4);
};
/// Iron `d5fceb1`: `mov al,[0x80B000]` after CpuDxe. Dump `linear=` was RIP.
pub const GUEST_UEFI_IRON_PF_CR2: u64 = 0x80B000;
/// Iron COM2 after `13e8bd2` CR3 load: `#PF` `err=0x9` (P+RSVD) at MEMFD+0x2027c8.
/// NX-in-PTE with `EFER.NXE=0` (or other reserved PTE bits). Not `0x80B000`.
pub const GUEST_UEFI_IRON_PF_RSVD_CR2: u64 = 0xA027C8;
/// Iron `101b8ec`: after two 4G rebuilds at MEMFD, `#PF` `err=0` `cr2=0x1ae7078`
/// `pde=0x30646870` (heap overwrote SEC tables). `fail=present`.
pub const GUEST_UEFI_IRON_PF_HEAP_CR2: u64 = 0x1AE7078;
/// Iron `cc7d78a`: HV PML4 4G n=1 `cr3=0x200000`, then EPT violation
/// `gpa=0xC01DF1B7` `reason=0x30` (PCI hole; RIP was `0x1DF1B7`).
pub const GUEST_UEFI_IRON_EPT_PCI_HOLE_GPA: u64 = 0xC01D_F1B7;
/// Iron `fdf07ba`: after identity 4G n=1, heap write `#PF` `err=0x2` (NP+W)
/// `cr2=0x1e9000` `pde=0xc0000083` then ASSERT `callerrip=0x1d25193`.
pub const GUEST_UEFI_IRON_PF_HEAP_WR_CR2: u64 = 0x1E9000;
/// Iron `d757a0a`: after SPLIT n=2, `#PF` `err=0x9` at the heap-write RIP.
pub const GUEST_UEFI_IRON_PF_POISON_CR2: u64 = 0x1D1_E6CB;
/// `pde=` dump when the SEC PD was 0xAF-filled.
pub const GUEST_UEFI_IRON_PF_POISON_PDE: u64 = 0xAFAF_AFAF_AFAF_AFAF;
/// Iron `eb4b27d`: flash+xAPIC identity then `#PF` `err=0xb` (P+W+RSVD)
/// `cr2=0x80000008` `pde=0xc0400083` (1GiB PDPTE, reserved bits 29:13).
pub const GUEST_UEFI_IRON_PF_MTRR_UC_CR2: u64 = 0x8000_0008;
/// Iron `124c1a8`: identity MMIO n=2 then `#PF` `err=0x2` `pde=0`
/// `cr2=0xffffffff96808086` (sign-extended 32-bit `0x96808086`; PML4[511]).
pub const GUEST_UEFI_IRON_PF_SIGNEXT_CR2: u64 = 0xFFFF_FFFF_9680_8086;
/// Iron `b25d75b`: identity MMIO n=3 then `#PF` `cr2=0x80000008` `rip=0x30108e`
/// and `#UD` `linear=0x301093` (`insn=82bf…`). Firmware stored page tables
/// at `0x80000008`; the shared EPT sink discarded those writes. Not RAM
/// (ADR-004 / `fdf07ba`). Dedicated 2 MiB scratch HPA, PAT-UC + EPT UC.
pub const GUEST_UEFI_IRON_MMIO_SCRATCH_GPA: u64 = 0x8000_0000;
/// Iron `577c9eb`: after scratch `0x80000000`, EPT sink `gpa=0xc0200000`
/// then `#PF` `cr2=0x9896808086` `rip=0x300001` `insn=afafafaf`.
pub const GUEST_UEFI_IRON_SINK_PT_GPA: u64 = 0xC020_0000;
/// Leftover high dword `0x98` plus 32-bit hole GPA `0x96808086`.
pub const GUEST_UEFI_IRON_PF_TRUNC32_CR2: u64 = 0x0000_0098_9680_8086;
/// Dedicated UC 2 MiB frames for hole PT **stores** (not the HPET zero page).
/// Iron `0bad45d`: pool=8 then `EPT sink gpa=0xc0c00000` after
/// `0x80000000`+`0xC0000000..0xC0A00000`; leftover CR2 then `#DE` RIP
/// `0xCFFF9E` `DIV RCX` with RCX=0 (sunk zeros).
/// Iron `5837243`: pool=32 then a sequential hole **read** walk
/// `0xC1000000..0xC3A00000` filled the pool; `EPT scratch cap`
/// `gpa=0xc3c00000` then sink; leftover CR2; RIP `0x3d00001`; stop n=1343
/// `reason=0x0` `pci_ide=0`. Scratch only on EPT write/fetch; hole reads
/// get an R+X sink so a later store can upgrade (do not bulk 2–4 GiB).
pub const GUEST_UEFI_MMIO_SCRATCH_SLOTS: usize = 32;
/// Lazy 2 MiB WB frames for CMOS/fw_cfg 2 GiB LowMemory that EPT does not
/// identity-map. Iron `fad19b2`: PEI used the 2 GiB lie, then EPT-stopped
/// at `gpa=0x7bddd000` (`reason=0x30` `n=600`; ASSERT `0x1d25193` gone).
/// 32 slots = 64 MiB. Do **not** identity-map `[32MiB, 2GiB)` (`89c3731`).
/// Product ISO retains extra 2 MiB WB slots (installer RAM); `iso=0` stays 32.
pub const GUEST_UEFI_REPORT_RAM_SLOTS: usize = 32;
/// Extra report-RAM slots when PRE-EBS retained a window-sized ISO.
/// `[32MiB, 2GiB)` is 1008×2 MiB; `iso=0` still allocates only 32.
/// Iron and nested product-ISO fill extras from leftover DRAM above PRECISE
/// (not invented HPA). Nested `iso=0` does not seed leftover (E4 SHELL).
pub const GUEST_UEFI_REPORT_RAM_PRODUCT_EXTRA: usize = 976;
pub(super) const REPORT_RAM_ARRAY: usize =
    GUEST_UEFI_REPORT_RAM_SLOTS + GUEST_UEFI_REPORT_RAM_PRODUCT_EXTRA;

/// 1008 slots for any product guest (ESP ISO or latched PERC spare image);
/// `iso=0` without a spare (host, nested E4 SHELL) stays 32.
pub(super) fn report_ram_slots_alloc() -> usize {
    if crate::mgmt::iso_install::product_guest_ram_armed() {
        REPORT_RAM_ARRAY
    } else {
        GUEST_UEFI_REPORT_RAM_SLOTS
    }
}
pub const GUEST_UEFI_REPORT_RAM_PAGE: u64 = 0x20_0000;
const _: () = assert!(
    (GUEST_UEFI_REPORT_RAM_SLOTS + GUEST_UEFI_REPORT_RAM_PRODUCT_EXTRA) as u64
        * GUEST_UEFI_REPORT_RAM_PAGE
        == crate::devices::guest_platform::PLATFORM_REPORT_RAM_BYTES
            - crate::devices::guest_platform::PLATFORM_RAM_BYTES
);
/// Iron `fad19b2` first unbacked report-RAM GPA (top of 2 GiB LowMemory).
pub const GUEST_UEFI_IRON_REPORT_RAM_GPA: u64 = 0x7BDD_D000;
/// Iron `32e7d46`: after lazy WB map, CpuDeadLoop at top of LowMemory
/// (`reason=0x34` `same=376` `lastmsr=0x23f` `insn=` empty — 32 MiB peek).
pub const GUEST_UEFI_IRON_HIGH_DEADLOOP_RIP: u64 = 0x7F8E_21CA;
/// Iron `957e0ad`: peek showed `insn=ebecc9c3` (noskip) and the same
/// CpuDxe ASSERT offset as `0x1d25193`, relocated into report-RAM.
pub const GUEST_UEFI_IRON_ASSERT_CALLER_RIP: u64 = 0x7FD2_5193;
/// 32-byte window immediately before a `call` RIP. Iron `96ef961`
/// `prehex=` 16 bytes at CpuDxe `ret-16` started at `mov word`
/// / `jmp` / `call DebugAssert`. Iron `6f077a3`: 32-byte `prehex=` at
/// `callerrip=0x7fd25193` is DxeCore `call [rax+0x20]`; `rax=0` is
/// leftover (EntryPoint never returned). Keep PEI i440FX `0x1237` at
/// `00:00.0`. DXE virtio `0x1042` at `00:02.0`. Keep FIX WB hold. No
/// slot-0 DID flip. No new PAT-UC.
pub const GUEST_UEFI_ASSERT_PREHEX_BYTES: usize = 32;

/// GPA of the 32-byte instruction window immediately before `rip`.
pub fn guest_uefi_assert_prehex_gpa(rip: u64) -> u64 {
    rip.wrapping_sub(GUEST_UEFI_ASSERT_PREHEX_BYTES as u64)
}

/// Iron `6f077a3`: 32-byte `prehex=` at `0x7fd25193` is DxeCore
/// `CoreStartImage` `call [rax+0x20]` (EntryPoint). `rax=0` is leftover
/// (CpuDxe never returned). `retpre=` is a CpuDxe switch: `mov word`
/// `0x0600` / `0xB000` then `jmp` over `call DebugAssert` — default is
/// `ASSERT(FALSE)`, not `ASSERT_EFI_ERROR`. Dump 32 bytes at `ret-64`
/// (`retcmp=`) plus `rbx`/`rsi`/`rdi` for the cmp. Iron `2cbf9e8`:
/// `cmp ax, 0x1237` / `0x29C0` / `0x0D57` is `AcpiTimerLibConstructor`
/// (`PIIX4_PMBA_VALUE` `0xB000` / `ICH9_PMBASE_VALUE` `0x0600`).
/// `00:00.0` stays i440FX. Keep FIX WB hold. No new PAT-UC.
pub fn guest_uefi_assert_retcmp_gpa(ret: u64) -> u64 {
    ret.wrapping_sub((GUEST_UEFI_ASSERT_PREHEX_BYTES * 2) as u64)
}

/// GPA of the UINT16 the `66 C7 05 disp32 imm16` at `ret-16` stores.
/// Iron `6f077a3`: `ret=0x7f8e2946` `disp=0x8B3` → `0x7f8e31F2`.
pub fn guest_uefi_assert_retpre_word_gpa(ret: u64, disp: u32) -> u64 {
    ret.wrapping_sub(7).wrapping_add(u64::from(disp))
}
/// Firmware CR3 in report-RAM (`gpa=0x7fa00000` + 4 KiB). 32 MiB
/// `identity_walk_*` printed `pml4e=0`.
pub const GUEST_UEFI_IRON_HIGH_CR3: u64 = 0x7FA0_1000;
/// Bits 51:12 of a paging-structure pointer (SDM; NX is bit 63).
pub const GUEST_UEFI_PT_ADDR_MASK: u64 = 0x000f_ffff_ffff_f000;
pub const GUEST_UEFI_PT_PRESENT: u64 = 1;
pub const GUEST_UEFI_PT_RW: u64 = 1 << 1;
pub const GUEST_UEFI_PT_USER: u64 = 1 << 2;
pub const GUEST_UEFI_PT_PWT: u64 = 1 << 3;
pub const GUEST_UEFI_PT_PCD: u64 = 1 << 4;
pub const GUEST_UEFI_PT_ACCESSED: u64 = 1 << 5;
pub const GUEST_UEFI_PT_DIRTY: u64 = 1 << 6;
pub const GUEST_UEFI_PT_LARGE: u64 = 1 << 7;
/// P|RW|US|PWT|PCD|A|D|PS — PAT index 3 UC (`0xFF`).
pub const GUEST_UEFI_PT_LARGE_2M_UC: u64 = GUEST_UEFI_PT_PRESENT
    | GUEST_UEFI_PT_RW
    | GUEST_UEFI_PT_USER
    | GUEST_UEFI_PT_PWT
    | GUEST_UEFI_PT_PCD
    | GUEST_UEFI_PT_ACCESSED
    | GUEST_UEFI_PT_DIRTY
    | GUEST_UEFI_PT_LARGE;
/// Iron `c70768b`: live report-RAM CR3 2 MiB WB at 2 GiB (`pde8000=`).
pub const GUEST_UEFI_IRON_PDE8000_WB: u64 = 0x8000_0083;
/// Iron `4ae87de`: after PAT-UC paint `pde8000=0x800000ff` still ASSERT;
/// live CR3 `pde0=0xe3` (2 MiB spanning 1 MiB fixed-MTRR).
pub const GUEST_UEFI_IRON_PDE0_2M: u64 = 0xE3;
/// Non-leaf PDE pointing at a 4 K PT (P|RW|US|A).
pub const GUEST_UEFI_PT_TABLE: u64 =
    GUEST_UEFI_PT_PRESENT | GUEST_UEFI_PT_RW | GUEST_UEFI_PT_USER | GUEST_UEFI_PT_ACCESSED;
/// 4 K identity leaf (P|RW|US|A|D).
pub const GUEST_UEFI_PT_LEAF_4K: u64 = GUEST_UEFI_PT_TABLE | GUEST_UEFI_PT_DIRTY;
/// 4 K PAT-UC leaf (PWT+PCD, PAT index 3). Iron `ddbd866` `pte_a0000=0xa0067`
/// was WB vs coerced VGA FIX UC (`mtrr259=0x0`). Iron `e368e86` painted
/// `pte_c0000=0xc007f` too; option-ROM stays WB (`guest_uefi_pt_leaf_4k_for`).
pub const GUEST_UEFI_PT_LEAF_4K_UC: u64 = GUEST_UEFI_PT_LEAF_4K | GUEST_UEFI_PT_PWT | GUEST_UEFI_PT_PCD;
/// Iron `ddbd866` GPA0 identity WB at VGA (MTRR FIX already UC).
pub const GUEST_UEFI_IRON_PTE_A0000_WB: u64 = 0xA_0067;
/// Iron `d6b012a` `filehex` at `rcx=0x7ee68fa0`: CpuFlush only WBINVD when
/// `FlushType==0`, else `mov rax, EFI_UNSUPPORTED` (`0x8000000000000003`).
/// `test r9d; jnz +4; wbinvd; jmp; mov rax, UNSUPPORTED`. Iron `f0781bb`
/// noped that `jnz` (`n=2` `9090`) and still ASSERTed `ebecc9c3`. Do not
/// skip `ebecc9c3`.
pub const GUEST_UEFI_CPU_FLUSH_UNSUPPORTED: &[u8] = &[
    0x45, 0x85, 0xC9, 0x75, 0x04, 0x0F, 0x09, 0xEB, 0x12, 0x48, 0xB8, 0x03, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x80,
];
/// Offset of `jnz +4` (`75 04`) inside [`GUEST_UEFI_CPU_FLUSH_UNSUPPORTED`].
pub const GUEST_UEFI_CPU_FLUSH_JNZ_OFF: usize = 3;
/// Iron `d6b012a` decompressed CpuFlush in report-RAM.
pub const GUEST_UEFI_IRON_CPU_FLUSH_GPA: u64 = 0x7EE6_8FA0;
/// OVMF GCD heap floor for CpuFlush scans (128 MiB below 2 GiB).
/// Iron `f0eb84e`: pre-map `n=1008` then tick `n=256` scanned ~2 GiB of
/// leftover DRAM for `jnz` (byte walk) and COM2 died. CpuFlush lives
/// here (`0x7EE68FA0`). Keep EPT pre-map leaves. iso=0 stays lazy.
/// cpu_flush skip leftover pre-map.
pub const GUEST_UEFI_CPU_FLUSH_HEAP_GPA: u64 = 0x7800_0000;
const _: () = assert!(GUEST_UEFI_IRON_CPU_FLUSH_GPA >= GUEST_UEFI_CPU_FLUSH_HEAP_GPA);
/// Leftover 2 MiB slots byte-scanned per CpuFlush walk (high GPA first).
/// Iron `abfb008`: skip `n=944` still scanned 64 heap leftover slots
/// (~128 MiB) on tick `n=256` and hung. cpu_flush leftover per walk.
pub const GUEST_UEFI_CPU_FLUSH_LEFTOVER_PER_WALK: u32 = 2;

/// Nop `jnz` so CpuFlush WBINVD for every FlushType (EFI_UNSUPPORTED → SUCCESS).
///
/// Iron `d6b012a`: `pte_a0000=0xa0067` is GPA0 identity WB, firmware FIX
/// MTRRs are `0x06` WB — not a GCD VGA punch. `filehex` is this stub.
/// Pattern is LZMA-compressed in `OVMF.fd`; patch live report-RAM.
/// Iron `f0781bb`: first mapped slot had `n=2`; CpuDxe at `0x7f8e1000` is
/// a later slot — scan every mapped copy.
pub fn guest_uefi_patch_cpu_flush_unsupported(buf: &mut [u8]) -> u32 {
    let pat = GUEST_UEFI_CPU_FLUSH_UNSUPPORTED;
    let jnz = GUEST_UEFI_CPU_FLUSH_JNZ_OFF;
    if pat.len() < jnz.saturating_add(2) {
        return 0;
    }
    let mut n = 0u32;
    let mut i = 0usize;
    while i.saturating_add(pat.len()) <= buf.len() {
        if &buf[i..i + pat.len()] == pat {
            buf[i + jnz] = 0x90;
            buf[i + jnz + 1] = 0x90;
            n = n.saturating_add(1);
            i = i.saturating_add(pat.len());
        } else {
            i = i.saturating_add(1);
        }
    }
    n
}

/// Count unpatched CpuFlush `test r9d; jnz` stubs (iron `f0781bb`).
pub fn guest_uefi_count_cpu_flush_jnz(buf: &[u8]) -> u32 {
    let pat = GUEST_UEFI_CPU_FLUSH_UNSUPPORTED;
    let mut n = 0u32;
    let mut i = 0usize;
    while i.saturating_add(pat.len()) <= buf.len() {
        if &buf[i..i + pat.len()] == pat {
            n = n.saturating_add(1);
            i = i.saturating_add(pat.len());
        } else {
            i = i.saturating_add(1);
        }
    }
    n
}

/// Skip leftover/pre-mapped report-RAM CpuFlush walks that hung iron `f0eb84e`.
///
/// INVARIANTS:
/// - GPA below [`GUEST_UEFI_LOW_RAM_BYTES`] is never skipped (identity slab)
/// - After `patched`, every report-RAM GPA is skipped
/// - Unpatched leftover is not skipped here; the walk caps
///   [`GUEST_UEFI_CPU_FLUSH_LEFTOVER_PER_WALK`] (iron `abfb008` 64×2 MiB hang)
///
/// VERIFICATION: L1 (host tests)
/// Keep EPT pre-map leaves. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_cpu_flush_skip_mapped(gpa: u64, patched: bool) -> bool {
    if gpa < GUEST_UEFI_LOW_RAM_BYTES {
        return false;
    }
    patched
}

/// Product-ISO pre-map tick must not byte-scan leftover (iron `abfb008`).
///
/// iso=0 stays on the tick cadence (`maps<=32`). cpu_flush skip leftover
/// pre-map on tick.
pub fn guest_uefi_cpu_flush_tick_scans_mapped(maps: u32) -> bool {
    maps <= GUEST_UEFI_REPORT_RAM_SLOTS as u32
}

/// Product-ISO Linux is in the private VMCS (share, high-half RIP, or a
/// delivered `#PF`). iso=0 never latches share. linux unhandled nowait stop.
pub fn guest_uefi_linux_guest_active(share: bool, high_half: bool, pf_delivered: bool) -> bool {
    share || high_half || pf_delivered
}
