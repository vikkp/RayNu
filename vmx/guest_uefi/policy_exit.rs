#[allow(unused_imports)]
use super::*;

/// Identity-map a not-present or reserved-bit #PF in guest-UEFI low RAM.
///
/// INVARIANTS:
/// - Iron `d5fceb1` `err=0` `CR2=0x80B000` is true
/// - Iron COM2 `err=0x9` `CR2=0xA027C8` is true (NX/reserved in SEC tables)
/// - Present-bit protection faults (`err==1`) are false
/// - Flash alias / SEC tail (`0xFFFF_0000`) is true (nested `5db28e3`)
/// - Iron `eb4b27d` `err=0xb` `CR2=0x80000008` is false (mmio 2MiB, not 4G)
pub fn guest_uefi_pf_should_identity_map(err: u64, cr2: u64) -> bool {
    let in_ram = cr2 < GUEST_UEFI_LOW_RAM_BYTES;
    let in_flash = cr2 >= GUEST_UEFI_FLASH_BASE && cr2 < 0x1_0000_0000;
    (in_ram || in_flash)
        && (guest_uefi_pf_error_is_not_present(err) || guest_uefi_pf_error_is_reserved(err))
}

/// Present 1 GiB PDPTE / 2 MiB PDE (bit 0 + PS).
pub fn guest_uefi_pde_is_large(pde: u64) -> bool {
    (pde & 1) != 0 && (pde & (1 << 7)) != 0
}

/// Iron `471391f`: after 4G n=1, `#PF` `cr2=0x1e9000` `err=0x2`
/// `pde=0xc0000083` (1GiB at `0xC0000000` covering low RAM). Rebuilding 4G
/// n=2 reopened `fdf07ba` ASSERT `callerrip=0x1d25193`. Split the 1GiB
/// back to the SEC PD instead.
/// Iron `d757a0a`: SPLIT n=2 then `#PF` `err=0x9` `pde=0xafafafafafafafaf`
/// `cr2=0x1d1e6cb` (RIP). Firmware 0xAF-filled the PD; refill all RAM 2MiB.
pub fn guest_uefi_pf_should_split_ram_1g(err: u64, cr2: u64, pde: u64) -> bool {
    guest_uefi_pf_should_identity_map(err, cr2) && guest_uefi_pde_is_large(pde)
}

/// Unused slab / OVMF debug-fill. Present + reserved → `err=0x9`.
pub fn guest_uefi_pde_is_poison(pde: u64) -> bool {
    crate::vmx::guest_pt::identity_pde_is_poison(pde)
}

/// Iron `fdf07ba`: after EPT sink, 4G WB identity then ASSERT `lastmsr=0x23f`.
/// Iron `73576cc`: bulk **PCD-only** (PAT UC-) still ASSERTed.
/// Iron `8df2793`: hole PD `pdpte2=0x204067` then ASSERT — NP vs MTRR UC.
/// `[2GiB, 4GiB)` PAT-UC PCD+PWT at 4G; `[ram_len, 2GiB)` guest-PT WB
/// (iron `1a93cb8` NP vs MTRR WB). Iron `28f42d2`: PDPT[0] `pde20` WB
/// still ASSERT — fill live PDPT[1]. Do not EPT-map that window.
/// NP or RSVD `#PF` in a sink GPA gets one PAT-UC 2 MiB leaf; EPT still
/// sink-resumes.
/// Iron `eb4b27d`: `err=0xb` is present+RSVD — NP-only missed the 1GiB PDPTE.
/// Iron `124c1a8`: sign-extended 32-bit CR2 is not a 64-bit GPA; canonicalize
/// before the sink check, then map the high-half walk.
/// Iron `577c9eb`: leftover-high `0x9896808086` is the same 32-bit hole GPA.
pub fn guest_uefi_pf_gpa32(cr2: u64) -> u64 {
    crate::vmx::guest_pt::identity_hole32_gpa(cr2).unwrap_or(cr2)
}

pub fn guest_uefi_pf_should_map_mmio(err: u64, cr2: u64) -> bool {
    if !(guest_uefi_pf_error_is_not_present(err) || guest_uefi_pf_error_is_reserved(err)) {
        return false;
    }
    // Iron 9474ab6: `cr2=0xffffffffffffffb8` is NULL-relative, not hole MMIO.
    if guest_uefi_pf_is_null_relative(cr2) {
        return false;
    }
    let gpa = guest_uefi_pf_gpa32(cr2);
    // Iron 19b0c11: [32MiB, 0x80000000) identity MMIO n=4..256 executed
    // zeros (RIP 0x3ed00001, 0x3ee00000, …). Only MTRR UC / PCI hole.
    if gpa < crate::vmx::guest_pt::IDENTITY_MTRR_UC_FLOOR {
        return false;
    }
    if crate::devices::guest_platform::is_platform_sink_gpa(gpa) {
        return true;
    }
    // Iron 7413554: live xAPIC is not a sink. Firmware PDPT[3]=0xc0600083
    // (1GiB + RSVD bits 21:22) covers GetApicVersion at 0xFEE00020.
    if crate::devices::guest_platform::is_xapic_2m_gpa(gpa) {
        return true;
    }
    crate::vmx::guest_pt::identity_hole32_gpa(cr2).is_some() && gpa < 0x1_0000_0000
}

/// Hypervisor 4 GiB identity PML4. Not OVMF MEMFD (`0x800000`).
pub fn guest_uefi_pf_sec_cr3() -> u64 {
    GUEST_UEFI_HV_PML4
}

/// Iron `7ea62ea`: VMCS CR3 is 0 while CpuDxe #PF'd NP. Do not walk GPA 0.
pub fn guest_uefi_pf_should_load_sec_cr3(cr3: u64) -> bool {
    cr3 == 0
}

/// Load/rebuild HV identity CR3. MEMFD (`0x800000`) is firmware heap after
/// CpuDxe (iron `101b8ec`); still match it so an old CR3 is switched off.
pub fn guest_uefi_pf_should_rebuild_sec_cr3(cr3: u64) -> bool {
    cr3 == GUEST_UEFI_HV_PML4 || cr3 == GUEST_UEFI_MEMFD_BASE
}

/// `LOADED_IMAGE_PRIVATE_DATA` signature `'ldri'`. Iron ASSERT `loc2s`.
pub const GUEST_UEFI_LDRI_SIG: [u8; 4] = *b"ldri";
/// `Info.ImageBase` in `LOADED_IMAGE_PRIVATE_DATA` (x64).
pub const GUEST_UEFI_LDRI_IMAGEBASE_OFF: u64 = 0x68;
/// `Info.ImageSize`.
pub const GUEST_UEFI_LDRI_IMAGESIZE_OFF: u64 = 0x70;
/// `Type` (PE subsystem).
pub const GUEST_UEFI_LDRI_TYPE_OFF: u64 = 0x10;
/// `EntryPoint`.
pub const GUEST_UEFI_LDRI_ENTRY_OFF: u64 = 0x20;
/// CR0.PG (SDM 2.5 bit 31).
pub const GUEST_UEFI_CR0_PG: u64 = 1 << 31;
/// VM-entry “IA-32e mode guest” (SDM Table 24-13 bit 9). Must match LMA.
pub const GUEST_UEFI_VM_ENTRY_IA32E: u64 = 1 << 9;
/// QEMU/OVMF `PcdDebugIoPort` (PlatformDebugLibIoPort). Not COM1.
pub const GUEST_UEFI_DEBUGCON_PORT: u16 = 0x402;
/// `gPcdDataBaseSignatureGuid` (MdeModulePkg). Iron `b4b4847` ASSERT `r8`.
pub const GUEST_UEFI_PCD_DATABASE_SIG: [u8; 16] = [
    0x3c, 0x19, 0x7d, 0x3c, 0x2c, 0x68, 0x14, 0x4c, 0xa6, 0x8f, 0x55, 0x2d, 0xea, 0x4f, 0x43, 0x7e,
];

pub fn guest_uefi_is_pcd_database_sig(bytes: &[u8]) -> bool {
    bytes.len() >= 16 && bytes[..16] == GUEST_UEFI_PCD_DATABASE_SIG
}

pub fn guest_uefi_is_ldri_sig(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && bytes[..4] == GUEST_UEFI_LDRI_SIG
}

/// CS access-rights long-mode bit (SDM Table 24-2 bit 13).
pub fn guest_uefi_cs_ar_is_long(ar: u64) -> bool {
    (ar & (1 << 13)) != 0
}

pub fn guest_uefi_cr0_is_paging(cr0: u64) -> bool {
    (cr0 & GUEST_UEFI_CR0_PG) != 0
}

pub fn guest_uefi_cpuid_is_genuine_intel(ebx: u32, edx: u32, ecx: u32) -> bool {
    ebx == CPUID_GENUINEINTEL_EBX
        && edx == CPUID_GENUINEINTEL_EDX
        && ecx == CPUID_GENUINEINTEL_ECX
}

/// Linux after high-half `#PF` / high-half RIP / RayNu-F EBS hold may keep
/// EFER.NXE. Firmware always strips it (CpuDxe `EFI_MEMORY_XP` ASSERT).
pub fn guest_uefi_efer_allow_nx(linux: bool) -> bool {
    linux
}

/// Keep EFER.LMA consistent with LME && CR0.PG (SDM 9.8.5).
/// Firmware strips NXE so CpuDxe paging refresh does not advertise
/// `EFI_MEMORY_XP`. Linux (`allow_nx`) keeps NXE so PAT / kernel maps
/// are not `NX missing` (iron `45aec97`).
pub fn guest_uefi_efer_with_lma_allow_nx(efer: u64, paging: bool, allow_nx: bool) -> u64 {
    let efer = if allow_nx {
        efer
    } else {
        efer & !GUEST_UEFI_EFER_NXE
    };
    if (efer & GUEST_UEFI_EFER_LME) != 0 && paging {
        efer | GUEST_UEFI_EFER_LMA
    } else {
        efer & !GUEST_UEFI_EFER_LMA
    }
}

/// Walk guest CR3 for a RayNu-F service call once paging is on and the
/// guest has left the F2 identity PML4, or after EBS / virtual mode.
pub fn raynu_f_should_walk_cr3(ebs_done: bool, virtual_mode: bool, pg: bool, cr3: u64) -> bool {
    let root = cr3 & 0x000f_ffff_ffff_f000;
    pg && (ebs_done
        || virtual_mode
        || (root != 0 && root != crate::raynu_f::launch_plan::F2_IDENTITY_PML4))
}

/// OVMF's 1 GiB PDPT[0] splitter and live UC-hole paint. RayNu-F and
/// Windows own their page tables; do not rewrite them.
pub fn ovmf_should_split_low_ram_1g(
    raynu_f_mode: bool,
    raynu_f_handoff: bool,
    hyperv_enabled: bool,
) -> bool {
    !raynu_f_mode && !raynu_f_handoff && !hyperv_enabled
}

/// Keep EFER.LMA consistent with LME && CR0.PG (SDM 9.8.5).
/// Strip NXE so CpuDxe paging refresh does not advertise `EFI_MEMORY_XP`.
pub fn guest_uefi_efer_with_lma(efer: u64, paging: bool) -> u64 {
    guest_uefi_efer_with_lma_allow_nx(efer, paging, false)
}

/// VM-entry IA-32e control must equal EFER.LMA or the next VMRESUME fails.
pub fn guest_uefi_ia32e_entry_ctls(entry_ctls: u64, lma: bool) -> u64 {
    if lma {
        entry_ctls | GUEST_UEFI_VM_ENTRY_IA32E
    } else {
        entry_ctls & !GUEST_UEFI_VM_ENTRY_IA32E
    }
}

pub fn is_debugcon_port(port: u16) -> bool {
    port == GUEST_UEFI_DEBUGCON_PORT
}

/// Leaf 1 reports one logical processor and APIC ID 0.
pub fn guest_uefi_cpuid_leaf1_is_uniprocessor(ebx: u32, edx: u32) -> bool {
    ((ebx >> 16) & 0xFF) == 1 && (ebx >> 24) == 0 && (edx & CPUID_EDX_HTT) == 0
}

/// Leaf 1 ECX hypervisor-present bit (KVM nested vs iron).
pub fn guest_uefi_cpuid_has_hypervisor(ecx: u32) -> bool {
    (ecx & CPUID_ECX_HYPERVISOR) != 0
}

/// `CPUID.40000000` vendor string is `KVMKVMKVM`.
pub fn guest_uefi_cpuid_is_kvm(ebx: u32, ecx: u32, edx: u32) -> bool {
    ebx == GUEST_UEFI_KVM_EBX && ecx == GUEST_UEFI_KVM_ECX && edx == GUEST_UEFI_KVM_EDX
}

/// Stop the private VMCS after DXE once firmware read an ATAPI sector, or the tail is spent.
///
/// Stage 44 live stop. Stage 45 live stop is [`post_atapi_should_stop`] (do not
/// stop on the first sector).
///
/// INVARIANTS:
/// - `false` until DXE printed (PEI still needs the full resume cap)
/// - `true` as soon as DXE printed **and** `sectors > 0` (honest PACKET READ)
/// - `true` after `GUEST_UEFI_POST_DXE_TAIL` exits past the DXE print
/// - both PCI enums alone do **not** stop (Stage 43 `1b07692` n=1111 BOTH then
///   stopped with `sectors=0`; firmware never issued PACKET)
///
/// Nested VT-x: PEI only `inw` DID of `00:00.0` (i440FX). IDE is fn1 `00:00.1`.
pub fn post_dxe_should_stop(dxe_printed: bool, exit_n: u32, dxe_at: u32, sectors: u32) -> bool {
    if !dxe_printed {
        return false;
    }
    atapi_read_evidence(sectors) || exit_n.saturating_sub(dxe_at) >= GUEST_UEFI_POST_DXE_TAIL
}

/// Honest ATAPI evidence: firmware (or a host PACKET path) read a CD sector.
/// Do not fake. PCI enum is not a sector read.
pub fn atapi_read_evidence(sectors: u32) -> bool {
    sectors > 0
}

/// Honest El Torito boot: catalog READ + boot-image READ + CD EFI ran (COM magic).
/// Do not fake. `sectors>0` alone is Stage 44 ATAPI-OK, not El Torito.
pub fn eltorito_boot_evidence(catalog: bool, boot_image: bool, payload_ran: bool) -> bool {
    catalog && boot_image && payload_ran
}

/// Step the CD-EFI COM matcher. Host tests + firmware UART share this.
pub fn eltorito_com_match_step(matched: u8, byte: u8) -> u8 {
    let mag = crate::devices::ide_cdrom::ELTORITO_PAYLOAD_MAGIC;
    let i = matched as usize;
    if i < mag.len() && byte == mag[i] {
        matched.saturating_add(1)
    } else if byte == mag[0] {
        1
    } else {
        0
    }
}

/// True when the matcher has seen the full [`ELTORITO_PAYLOAD_MAGIC`] sequence.
pub fn eltorito_payload_ran(matched: u8) -> bool {
    (matched as usize) >= crate::devices::ide_cdrom::ELTORITO_PAYLOAD_MAGIC.len()
}

/// When to print a guest-UEFI tick on COM2.
///
/// Dense through BOTH/ATAPI (`n<=16384`), then every 4096 so RN-ELT stays
/// readable. After El Torito bootimg, every 1024 so EFI stub / kernel
/// ExitBootServices is not a 4096-exit blind spot (iron COM2 `Loaded initrd`
/// with no further tick). After Linux high-half `#PF` deliver, every 4096
/// (iron `115e5ee` every-256 UART ticks split `Linux version` / PAT) unless
/// `share` — linux earlycon quiet ticks so HV tick lines do not fill the
/// guest UART TX ring (iron `202312f` `n=438272` interleaved e820; `9a3cbfa`
/// still printed ticks into the same FIFO as printk). Not `ISO-INSTALL-OK`.
pub fn guest_uefi_tick_should_print(n: u32, bootimg: bool, linux: bool, share: bool) -> bool {
    if share {
        return false;
    }
    if n == 0 || n % 256 != 0 {
        return false;
    }
    if linux {
        return n % 4096 == 0;
    }
    n <= 16384 || n % 4096 == 0 || (bootimg && n % 1024 == 0)
}

/// Bytes to drain from the guest UART TX ring on a VM-exit.
///
/// iso=0 / firmware keep [`GUEST_TX_DRAIN_EXIT`] (nested `be0f1cd` `/init`
/// SIGSEGV at 64/exit). Do not linux earlycon drain CHUNK on every exit
/// during share (SOL flood). Hush HV `write_byte` instead. `share` is
/// accepted so call sites stay uniform. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_earlycon_drain(_share: bool) -> usize {
    crate::boot::serial::GUEST_TX_DRAIN_EXIT
}

/// Latch HV hush / quiet ticks only on product-ISO Linux.
///
/// iso=0 / lab stub must not hush `write_byte` after a high-half RIP `#PF`
/// (OVMF also runs high-half). Nested QEMU `e0019a3` / `4f875d6` `/init`
/// SIGSEGV 3/3 after quiet ticks skipped `cpu_flush`. linux earlycon share product ISO.
/// Iron `9a3cbfa`: `linux cpuid n=1` ran **before** `#PF linux deliver`; latch
/// on that CPUID too (linux earlycon share first CPUID). Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_earlycon_share_on_linux_deliver(linux: bool, product_iso: bool) -> bool {
    linux && product_iso
}

/// Latch HV hush on the first product-ISO Linux high-half VM-exit.
///
/// Iron `202312f`: readable `Linux version` then e820 cut by a blocking
/// hypervisor-scan bump; ticks interleaved before share (share waited for
/// CPUID / `#PF`). Iron `9a3cbfa`: printk shredded by HV `write_byte`.
/// Firmware RIP `0xFFFCFxxx` does not set bit 63. iso=0 does not latch.
/// linux earlycon share first high-half. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_earlycon_share_on_vmexit(rip: u64, product_iso: bool) -> bool {
    guest_uefi_linux_earlycon_share_on_linux_deliver(
        guest_uefi_pf_should_deliver_to_guest(rip),
        product_iso,
    )
}

/// Latch HV hush after El Torito bootimg on product ISO.
///
/// Iron `b983ef8`: 256MiB disk, `Loaded initrd`, then readable
/// `Linux version 6.12.13-0-virt` / e820 while ticks still used blocking
/// `write_byte` at OVMF RIP `0x7ee5dbe4`. Identity-map earlycon does not
/// set bit 63, so share-on-high-half waits until after printk has already
/// started. linux earlycon share first bootimg.
/// iso=0 does not latch. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_earlycon_share_on_bootimg(product_iso: bool, bootimg: bool) -> bool {
    product_iso && bootimg
}

/// Nested KVM never prints the iron marker. Iron polls every resume so a
/// GPT write is not missed if later exits are virtio IN-only.
/// poll ISO-INSTALL-OK every resume. Not `ISO-INSTALL-OK` by itself.
pub fn guest_uefi_poll_iso_install_ok(nested: bool) -> bool {
    !nested
}

/// Drain virtio notifies on every product-ISO resume so a missed BAR kick
/// still completes IN/OUT (GPT write can be IN-only later). iso=0 does not.
/// virtio drain every resume. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_drain_every_resume(product_iso: bool) -> bool {
    product_iso
}

/// Drain after (and before) ISR ACK so a sibling ISO used-idx is not missed.
/// Iron `e717fb4` / `34220740109`: DATA_SEGS=128 still froze at apk `n=1345`
/// after disk ISR `off=0x100 wr=0`. virtio drain on ISR.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_drain_on_isr(is_write: bool) -> bool {
    !is_write
}

/// One-shot COM2 dump after ~2s without virtio MMIO (2.1GHz TSC ≈ 4e9).
/// Iron `34968f7` / `34224368343`: dump fired at usbdelay `n=1118` then apk
/// froze at `n=1345` with no second dump. virtio stall dump.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_stall_dump(now: u64, last_mmio: u64, already: bool) -> bool {
    guest_uefi_virtio_stall_dump_ready(now, last_mmio, already, false)
}

/// Iron guestio COM2 (`f2c55be4`): leftover apk overlay dumped during
/// `Mounting boot media` (`disk_last=3` `iso_last=556`, queues drained).
/// That harvest is for apk jiffies, not USB BOT. Hold it while the
/// Toshiba LUN is live. Iron stopwalk COM2 (`90af2c5b`): hold until
/// packages reached login, then dumps during mdev/`setup-disk` filled
/// COM2 (`ring=4096 room=0`) while `vda last_st=0x1`. Keep holding
/// after apk. `packages` is unused (needle-stable signature).
pub fn guest_uefi_virtio_stall_dump_hold_for_usb_lun(usb_ready: bool, _packages: bool) -> bool {
    usb_ready
}

/// `hold_usb` skips the leftover-DRAM overlay so COM2 can reach login
/// and `usb rw fail`/`sfdisk` on the 298 GiB LUN.
pub fn guest_uefi_virtio_stall_dump_ready(
    now: u64,
    last_mmio: u64,
    already: bool,
    hold_usb: bool,
) -> bool {
    !hold_usb && !already && last_mmio != 0 && now.wrapping_sub(last_mmio) >= 4_000_000_000
}

/// Further virtio MMIO arms another stall dump. Iron `34968f7` usbdelay
/// dump consumed the one-shot before apk. virtio stall dump again.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_stall_dump_reset_on_mmio(had_mmio: bool) -> bool {
    had_mmio
}

/// Re-arm the stall dump only on a queue notify, never on ISR ACK.
/// Iron `6d0c58a` / `34292570282`: dump + INTx pulse then Linux ISR
/// `off=0x100` reset `dumped` so the dump fired again every ~2s (`n=+2`
/// ISR pair, no `0x300`). virtio stall dump notify reset.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_stall_dump_reset_on_notify(off: u64, wr: bool) -> bool {
    wr && (off == 0x300 || off == 0x50 || off == 0x64)
}

/// When apk virtio MMIO has been quiet ~2s, raise PIT so overlay jiffies
/// move. Iron `a580299` / `34227607779`: INTx hold lived past `n=1345`;
/// second dump `last==used==avail` `isr=0` `kick=0` `n=1373` during
/// `Installing packages`. virtio stall dump PIT.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_stall_dump_pit(dumped: bool) -> bool {
    dumped
}

/// After an empty-ring apk dump, keep raising PIT on every resume so
/// overlay `sleep` jiffies move. Iron `b8ac361` / `34297632324`:
/// notify-reset lived (no ISR flood); usbdelay dump PIT-only; apk dump
/// `disk_last=1162 iso_last=1111 live==last n=1370` then INTx + ISR ACK
/// `n=1371/1372` and no further `0x300`. Harvest was a no-op. Do not
/// pulse INTx again. virtio stall dump PIT hold.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_stall_dump_pit_hold(dumped: bool, packages: bool) -> bool {
    dumped && packages
}

/// Pace dump-path PIT to [`LINUX_PIT_RESUME_MIN_TSC`]. Iron `2b3cc1e` /
/// `34300317331`: `virtio stall dump PIT hold` lived (apk dump+INTx then
/// `PIT hold n=1375`) then unpaced `raise_pit` every resume stormed IRQ0:
/// `soft lockup` in `handle_softirqs` 26s/52s/78s and `reason=0x1e`.
/// Watchdog proved jiffies already move; overlay is not a timer wait.
/// virtio stall dump PIT paced.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_stall_dump_pit_paced(dumped: bool, packages: bool) -> bool {
    dumped && packages
}

/// Iron `6c278e85`: after `sfdisk: cannot open /dev/vda: I/O error` COM2
/// kept printing `PIT paced n=6402` (virtio MMIO frozen; USB BOT READ
/// timed out). Cap the heartbeat after two prints of the same `n`.
/// Keep PIT. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_stall_dump_frozen(same_n_heartbeats: u32) -> bool {
    same_n_heartbeats >= 2
}

/// One step of the stall probe after an apk empty-ring dump.
/// virtio stall probe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StallProbe {
    /// Print guest RIP / CS / CR3 / RFLAGS (idle loop vs user vs kernel wait).
    Sample,
    /// COM1 BREAK + this magic-SysRq key (UART sysrq break).
    Sysrq(u8),
}

/// R640 Xeon here runs TSC at ~2.1 GHz; the hold heartbeat already uses raw
/// `4_000_000_000` as ~2 s. virtio stall probe.
pub const STALL_PROBE_TSC_PER_SEC: u64 = 2_100_000_000;

/// Probe schedule after the dump, indexed by `step`, gated on `elapsed`
/// TSC since the dump. Iron `09b5842` / `34302053558`: paced IRQ0 lived for
/// minutes, rings stayed `last==used==avail==live`, no `0x300`, and the
/// `2b3cc1e` watchdog trace showed `swapper/0` in `cpu_idle_poll` — apk is
/// asleep on something that is neither our completion nor a tick. Ten
/// stimulus pins (PIT once/hold/paced, INTx pulse/reassert, IRQ11 yield)
/// never asked Linux what it waits on. This does: three RIP samples, then
/// SysRq `w` (blocked tasks), `m` (memory; guest has 288 MiB and a tmpfs
/// sysroot), `t` (every task with stack), `l` (running CPU), then a final
/// sample. Serial BREAK + key is an architected console input (ADR-016).
/// `sysrq_always_enabled` is on the patched cmdline; Alpine lts has
/// `CONFIG_MAGIC_SYSRQ=y` and no `DETECT_HUNG_TASK`, so waiting longer
/// prints nothing by itself. virtio stall probe. UART sysrq break.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_stall_probe(elapsed_tsc: u64, step: u8) -> Option<StallProbe> {
    const S: u64 = STALL_PROBE_TSC_PER_SEC;
    let (at, probe) = match step {
        0 => (S / 4, StallProbe::Sample),
        1 => (S / 2, StallProbe::Sample),
        2 => (3 * S / 4, StallProbe::Sample),
        3 => (S, StallProbe::Sysrq(b'w')),
        4 => (4 * S, StallProbe::Sysrq(b'm')),
        5 => (8 * S, StallProbe::Sysrq(b't')),
        6 => (40 * S, StallProbe::Sysrq(b'l')),
        7 => (60 * S, StallProbe::Sample),
        _ => return None,
    };
    if elapsed_tsc >= at {
        Some(probe)
    } else {
        None
    }
}

/// Live avail.idx matches last drain on both queues: Linux is not
/// kicking. Iron `ba5bf8f` / `34290078274`: `disk_live=` matched
/// `disk_last=` (and iso) at apk `n=1373` after `virtio stall dump PIT`.
/// virtio stall dump INTx.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_stall_empty(
    disk_live: u16,
    disk_last: u16,
    iso_live: u16,
    iso_last: u16,
) -> bool {
    disk_live == disk_last && iso_live == iso_last
}

/// Pulse shared virtio INTx after an empty-ring stall dump so Linux
/// re-runs `vring_interrupt` (missed used.idx harvest). Iron `ba5bf8f`
/// / `34290078274`: PIT lived, live==last, still froze at `n=1373`.
/// virtio stall dump INTx.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_virtio_stall_dump_intx(dumped: bool, empty: bool) -> bool {
    dumped && empty
}

/// First non-I/O VM-exit after the El Torito boot image was read.
///
/// Iron COM2 after gzip: last line was EFI stub `Loaded initrd` (often the
/// last ConOut before ExitBootServices). A CR/CPUID/EPT/HLT after that is
/// kernel/stub past PIO. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_post_cd_non_io(bootimg: bool, already: bool, io_exit: bool) -> bool {
    bootimg && !already && !io_exit
}

/// True when El Torito evidence should stop the private guest-UEFI VMCS.
///
/// Stage 45 lab stub (72 KiB RN-ELT) stops so E4 `LINUX-EARLY` still runs.
/// Stage 46 product ISO (`len > GUEST_CD_ISO_CAP`) continues. Not installer.
pub fn eltorito_stops_guest_uefi(eltorito: bool) -> bool {
    eltorito && crate::devices::ide_cdrom::is_lab_eltorito_media()
}

/// Stage 45 live stop: El Torito boot, or post-ATAPI tail, or post-DXE tail if no PACKET.
///
/// INVARIANTS:
/// - `false` until DXE printed
/// - first ATAPI sector does **not** stop (Stage 44 did)
/// - `true` when [`eltorito_boot_evidence`] holds **and** the CD is the lab stub
/// - product ISO does not stop on El Torito evidence (Stage 46)
/// - after PACKET, does **not** apply the 32768 post-ATAPI tail (first
///   sector is often LBA 0 dummy; BDS catalog/FatDxe/StartImage still
///   needs the 131072-exit cap, then 262144 after iron `df7d158` hit
///   n=131072 still in ATA PIO). `atapi_at` / catalog / boot_image are
///   live-serial evidence, not a short-tail trigger. first ATAPI is often LBA 0 dummy.
/// - `true` after [`GUEST_UEFI_POST_DXE_TAIL`] past DXE if `sectors==0`
///   **and** the CD is the lab stub. product ISO POST_DXE_TAIL skip:
///   iron COM2 `2d6b109` `stop n=33297` `sectors=0` never issued PACKET
///   (DXE 529 + 32768). Armed product ISO uses
///   [`GUEST_UEFI_PRODUCT_ISO_RESUME_CAP`] (16M). Lab `iso=0` still
///   applies the tail.
pub fn post_atapi_should_stop(
    dxe_printed: bool,
    exit_n: u32,
    dxe_at: u32,
    atapi_at: u32,
    sectors: u32,
    catalog: bool,
    boot_image: bool,
    eltorito: bool,
) -> bool {
    let _ = (atapi_at, catalog, boot_image);
    if !dxe_printed {
        return false;
    }
    if eltorito_stops_guest_uefi(eltorito) {
        return true;
    }
    if atapi_read_evidence(sectors) {
        return false;
    }
    // product ISO POST_DXE_TAIL skip
    if crate::devices::ide_cdrom::product_iso_window_armed() {
        return false;
    }
    exit_n.saturating_sub(dxe_at) >= GUEST_UEFI_POST_DXE_TAIL
}

/// Firmware-simultaneous CD + disk: both PCI functions enumerated on one boot.
/// Do not fake. GuestVisible is not `ide_enum`.
pub fn both_pci_evidence(virtio_enum: bool, ide_enum: bool) -> bool {
    virtio_enum && ide_enum
}

/// Bitmask slot for bus 0 `dev.fun` (devs 0–31). Used to log a CF8 select once.
pub fn pci_bdf_bit(dev: u8, fun: u8) -> Option<(usize, u64)> {
    if fun > 7 || dev > 31 {
        return None;
    }
    let idx = u32::from(dev) * 8 + u32::from(fun);
    Some(((idx / 64) as usize, 1u64 << (idx % 64)))
}

/// OVMF SEC on 4M CODE does `mov eax,0x640; mov cr4,eax` (clears VMXE).
/// Same #GP as Linux `startup_64` without the E4 CR4.VMXE mask.
pub const E5_OVMF_SEC_CR4_VALUE: u64 = 0x640;

/// CR4.VMXE — host-owned so SEC `mov cr4,0x640` does not #GP.
pub const GUEST_UEFI_CR4_VMXE: u64 = 1 << 13;
/// CR4.OSXSAVE — host-owned so CpuDxe `mov cr4,0x668` cannot clear it.
/// Iron `0ca02e6`: dump CR4=0x668 (no bit 18), then XSAVE `#UD` RIP `0x109D`.
pub const GUEST_UEFI_CR4_OSXSAVE: u64 = 1 << 18;
/// Guest-UEFI CR4 bits the host keeps set across MOV CR4.
pub const GUEST_UEFI_CR4_HOST_OWNED: u64 = GUEST_UEFI_CR4_VMXE | GUEST_UEFI_CR4_OSXSAVE;

/// Apply a guest MOV-to-CR4: keep VMXE+OSXSAVE set (SDM 28.2.1 mask).
pub fn apply_guest_cr4_write(requested: u64) -> u64 {
    (requested & !GUEST_UEFI_CR4_HOST_OWNED) | GUEST_UEFI_CR4_HOST_OWNED
}

/// CR4 read shadow: guest must not see VMXE; guest must see OSXSAVE.
pub fn guest_cr4_read_shadow(guest_cr4: u64) -> u64 {
    guest_cr4 & !GUEST_UEFI_CR4_VMXE
}

/// Strip 66/67/F0/F2/F3 and REX so host tests can match XSAVE/UD2 encodings.
pub fn skip_x86_legacy_prefixes(bytes: &[u8]) -> &[u8] {
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            0x66 | 0x67 | 0xF0 | 0xF2 | 0xF3 | 0x40..=0x4F => i += 1,
            _ => break,
        }
    }
    &bytes[i..]
}

/// `#UD` that is XSAVE/XRSTOR/XSAVEOPT/XSAVEC/XSAVES/XRSTORS (needs OSXSAVE).
/// Not FXSAVE (`0F AE /0`) — that uses OSFXSR.
pub fn ud_xsave_family(bytes: &[u8]) -> bool {
    let b = skip_x86_legacy_prefixes(bytes);
    if b.len() < 3 || b[0] != 0x0F {
        return false;
    }
    let reg = (b[2] >> 3) & 7;
    match b[1] {
        0xAE => reg == 4 || reg == 5 || reg == 6,
        0xC7 => reg == 3 || reg == 4 || reg == 5,
        _ => false,
    }
}

/// ASSERT / DebugLib `ud2` (`0F 0B`).
pub fn ud_is_ud2(bytes: &[u8]) -> bool {
    let b = skip_x86_legacy_prefixes(bytes);
    b.len() >= 2 && b[0] == 0x0F && b[1] == 0x0B
}

/// I/O exit qualification → port (SDM 28.2.1 bits 31:16).
pub fn io_port_from_qual(qual: u64) -> u16 {
    ((qual >> 16) & 0xffff) as u16
}

/// Linear RIP has left the last 64 KiB (typical OVMF 4M SEC/VTF window).
pub fn linear_left_sec_tail(linear: u64) -> bool {
    linear < GUEST_UEFI_SEC_TAIL_GPA
}

pub fn is_pci_config_port(port: u16) -> bool {
    port == 0xCF8 || port == 0xCFC
}

pub fn is_com_uart_port(port: u16) -> bool {
    (0x03F8..=0x03FF).contains(&port) || (0x02F8..=0x02FF).contains(&port)
}

/// Honest past-SEC: left the SEC tail and saw PEI PCI, firmware COM, or HLT.
pub fn past_sec_evidence(
    left_sec: bool,
    pci_config: bool,
    com_bytes: u32,
    guest_hlt: bool,
) -> bool {
    left_sec && (pci_config || com_bytes > 0 || guest_hlt)
}

/// Linear RIP is executing from guest-UEFI low RAM (PEI relocated / DXE).
pub fn exec_from_low_ram(linear: u64) -> bool {
    linear < GUEST_UEFI_LOW_RAM_BYTES
}

/// Honest past-PEI/DXE or a guest CD boot attempt (ATAPI sector read).
///
/// Platform CMOS/fw_cfg alone is not enough. Need a CD READ or firmware
/// executing from the low-RAM window after past-SEC.
pub fn dxe_or_cd_boot_evidence(
    past_sec: bool,
    sectors: u32,
    platform_mem: bool,
    exec_ram: bool,
) -> bool {
    past_sec && (sectors > 0 || (platform_mem && exec_ram))
}

/// Copy up to `out.len()` bytes of guest-UEFI low RAM at identity `linear`.
///
/// Used to dump the `#GP` instruction (nested VT-x `5b2739a` `rip=0x80201a`)
/// and the stop RIP (nested VT-x `105ffbe` `rip=0x6e812d` HPET poll).
/// PEI runs with paging off / identity, so GPA = linear.
pub fn copy_low_ram_at(ram: &[u8], linear: u64, out: &mut [u8]) -> usize {
    let start = linear as usize;
    if out.is_empty() || start >= ram.len() {
        return 0;
    }
    let n = out.len().min(ram.len() - start);
    out[..n].copy_from_slice(&ram[start..start + n]);
    n
}

/// Copy bytes from one 2 MiB report-RAM window. Iron `32e7d46` RIP `0x7f8e21ca`
/// lives here, not in the 32 MiB identity slab (`insn=` was empty).
pub fn copy_report_ram_at(page: &[u8], gpa: u64, out: &mut [u8]) -> usize {
    let start = guest_uefi_report_ram_page_off(gpa) as usize;
    if out.is_empty() || start >= page.len() {
        return 0;
    }
    let n = out.len().min(page.len() - start);
    out[..n].copy_from_slice(&page[start..start + n]);
    n
}

/// Offset into the 4 MiB pflash window, or `None` if `gpa` is not flash.
///
/// Iron COM2: xAPIC SVR `gpa=0xfee000f0` `rip=0xfffcfc86` `insn=` empty —
/// identity peek only covered 32 MiB RAM, so firmware RIP fetched 0 bytes.
pub fn guest_uefi_flash_off(gpa: u64) -> Option<u64> {
    if gpa >= GUEST_UEFI_FLASH_BASE
        && gpa < GUEST_UEFI_FLASH_BASE + GUEST_UEFI_FLASH_WINDOW
    {
        Some(gpa - GUEST_UEFI_FLASH_BASE)
    } else {
        None
    }
}

/// Copy instruction bytes from the guest-private OVMF flash HPA.
pub fn copy_flash_at(flash: &[u8], gpa: u64, out: &mut [u8]) -> usize {
    let Some(start) = guest_uefi_flash_off(gpa) else {
        return 0;
    };
    let start = start as usize;
    if out.is_empty() || start >= flash.len() {
        return 0;
    }
    let n = out.len().min(flash.len() - start);
    out[..n].copy_from_slice(&flash[start..start + n]);
    n
}

/// When decode fails, still finish a 32-bit EAX MOV if skip-len is 1–15 even if peek got bytes.
/// LocalApicLib is `mov [svr], eax` / `mov eax, [svr]`. Peek `n=0` is a
/// fetch-miss; `n>0` is bytes we could not decode (VMCS or `mmio_decoded_len`
/// still yielded a skip). Do not skip a 16-byte peek. `fetched_n` is kept
/// for the COM2 `n=` log at the call site.
///
/// Iron COM2 `e3f56aa`: `gpa=0xfee000f0 insn=` empty at `rip=0xfffcfc86`.
/// Linux high-half APIC MMIO often has VMCS `insn_len` 0 (EPT); skip 3.
pub fn xapic_eax_fallback_skip_len(insn_len: u64) -> u64 {
    if insn_len >= 1 && insn_len <= 15 {
        insn_len
    } else if insn_len == 0 {
        3
    } else {
        0
    }
}

/// Iron COM2 `e3f56aa`: `gpa=0xfee000f0 insn=` empty at `rip=0xfffcfc86`.
/// Empty peek + `insn_len` 0 still EAX-fallbacks (linux xAPIC EPT insn_len 0).
pub fn xapic_fetch_miss_eax_fallback(fetched_n: usize, insn_len: u64) -> bool {
    if insn_len >= 1 && insn_len <= 15 {
        return true;
    }
    fetched_n == 0 && insn_len == 0
}

/// RIP skip length after MMIO emulate. Prefer a valid VMCS 1–15; else the
/// length decoded from fetched bytes. Never skip a 16-byte peek (`fetched_n`).
///
/// Iron COM2 may fetch flash bytes (`n>0`) while VMCS `insn_len` is 0, so
/// decode and skip both need the decoded length.
pub fn guest_uefi_mmio_skip_len(vmcs_len: u64, fetched_len: u64) -> u64 {
    if vmcs_len >= 1 && vmcs_len <= 15 {
        vmcs_len
    } else if fetched_len >= 1 && fetched_len <= 15 {
        fetched_len
    } else {
        0
    }
}

/// High-half Linux: VMCS `insn_len` can be 0 while identity peek is empty.
/// Two-byte exits: CPUID `0F A2`, WRMSR `0F 30`, RDTSC `0F 31`, RDMSR
/// `0F 32`, INVD `0F 08`, WBINVD `0F 09`. PAUSE `F3 90`. HLT `F4` is one
/// byte. INVLPG `0F 01 /7` is variable (ModRM/SIB/disp); empty fetch stays 0.
///
/// Iron `d0735bd` after `#PF linux deliver`: tick `reason=0xa`
/// `rip=0xffffffffb8081783` `insn=` empty. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_fixed_skip_len(bytes: &[u8]) -> u64 {
    if !bytes.is_empty() && bytes[0] == 0xF4 {
        return 1;
    }
    if bytes.len() >= 2 && bytes[0] == 0xF3 && bytes[1] == 0x90 {
        return 2;
    }
    let invlpg = guest_uefi_linux_invlpg_len(bytes);
    if invlpg != 0 {
        return invlpg;
    }
    let mov_dr = guest_uefi_linux_mov_dr_len(bytes);
    if mov_dr != 0 {
        return mov_dr;
    }
    if bytes.len() >= 2
        && bytes[0] == 0x0F
        && matches!(bytes[1], 0xA2 | 0x30 | 0x31 | 0x32 | 0x08 | 0x09)
    {
        2
    } else {
        0
    }
}

/// MOV DR `0F 21 /r` / `0F 23 /r` (optional REX). Register form is 3 bytes
/// plus REX. Empty fetch stays 0 (do not guess). linux MOV DR skip.
pub fn guest_uefi_linux_mov_dr_len(bytes: &[u8]) -> u64 {
    let mut i = 0usize;
    if let Some(&b) = bytes.first() {
        if (0x40..=0x4F).contains(&b) {
            i = 1;
        }
    }
    if bytes.len() >= i + 3 && bytes[i] == 0x0F && (bytes[i + 1] == 0x21 || bytes[i + 1] == 0x23) {
        (i + 3) as u64
    } else {
        0
    }
}

/// INVLPG `0F 01 /7` memory operand (SDM). Not `SWAPGS` (`0F 01 F8`).
///
/// Variable length: prefixes + 0F 01 + ModRM [+ SIB] [+ disp]. Empty
/// fetch stays 0 (do not guess). Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_invlpg_len(bytes: &[u8]) -> u64 {
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if (0x40..=0x4F).contains(&b)
            || matches!(
                b,
                0x26 | 0x2E | 0x36 | 0x3E | 0x64 | 0x65 | 0x66 | 0x67 | 0xF0 | 0xF2 | 0xF3
            )
        {
            i += 1;
            continue;
        }
        break;
    }
    if bytes.len().saturating_sub(i) < 3 {
        return 0;
    }
    if bytes[i] != 0x0F || bytes[i + 1] != 0x01 {
        return 0;
    }
    let modrm = bytes[i + 2];
    if (modrm >> 3) & 7 != 7 {
        return 0;
    }
    let mod_ = modrm >> 6;
    let rm = modrm & 7;
    if mod_ == 3 {
        return 0;
    }
    let mut n = i + 3;
    let sib = rm == 4;
    if sib {
        if n >= bytes.len() {
            return 0;
        }
        n += 1;
    }
    let disp = match mod_ {
        0 => {
            if rm == 5
                || (sib && {
                    let sib_b = bytes[n - 1];
                    (sib_b & 7) == 5
                })
            {
                4
            } else {
                0
            }
        }
        1 => 1,
        2 => 4,
        _ => 0,
    };
    n += disp;
    if n > bytes.len() {
        0
    } else {
        n as u64
    }
}

/// Fallback skip after a 2-byte intercept (CPUID / RDMSR / WRMSR / RDTSC /
/// INVD / WBINVD / PAUSE).
///
/// Prefer VMCS 1–15 (caller already skipped). Else decode those opcodes.
/// Else high-half RIP + `insn_len` 0 still skip 2 (iron `d0735bd` fetch
/// miss / extra-DRAM CR3). Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_cpuid_msr_skip(rip: u64, vmcs_len: u64, bytes: &[u8]) -> u64 {
    if vmcs_len >= 1 && vmcs_len <= 15 {
        return 0;
    }
    let decoded = guest_uefi_linux_fixed_skip_len(bytes);
    if decoded != 0 {
        return decoded;
    }
    if guest_uefi_pf_should_deliver_to_guest(rip) {
        2
    } else {
        0
    }
}

/// Iron COM2 after leftover DRAM + `#PF linux deliver` `err=0x0`: ticks
/// `n=437248`/`437504` `reason=0xa` `rip=0xffffffff84081783`
/// `insn=0fa24189…` (Linux `native_cpuid`). Same helper RIP is expected
/// while skip advances; if GUEST_RIP is still the exit RIP after
/// [`guest_uefi_linux_cpuid_msr_skip`], force +2. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_cpuid_force_skip(rip_before: u64, rip_after: u64) -> u64 {
    if guest_uefi_pf_should_deliver_to_guest(rip_before) && rip_after == rip_before {
        2
    } else {
        0
    }
}

/// Linux `native_cpuid` is `0F A2` (2 bytes, no prefix on iron COM2).
/// Always skip 2 on high-half; do not fail-closed if VMCS `insn_len` is 0.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_cpuid_exit_skip(rip: u64) -> u64 {
    if guest_uefi_pf_should_deliver_to_guest(rip) {
        2
    } else {
        0
    }
}

/// Log the first 8 Linux CPUIDs, then powers of two and every 256 so a
/// short COM2 paste shows whether leaves are changing. `n` is 1-based.
/// Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_cpuid_should_log(n: u32) -> bool {
    n > 0 && (n <= 8 || n.is_power_of_two() || n % 256 == 0)
}

/// Fallback skip after HLT. One byte (`F4`). High-half + `insn_len` 0
/// still skip 1 (iron `d0735bd` fetch miss). Not `ISO-INSTALL-OK`.
pub fn guest_uefi_linux_hlt_skip(rip: u64, vmcs_len: u64, bytes: &[u8]) -> u64 {
    if vmcs_len >= 1 && vmcs_len <= 15 {
        return 0;
    }
    if !bytes.is_empty() && bytes[0] == 0xF4 {
        return 1;
    }
    if guest_uefi_pf_should_deliver_to_guest(rip) {
        1
    } else {
        0
    }
}

/// Linear address of the instruction to emulate. 64-bit CS ignores CS.base
/// (SDM); 16/32-bit CS uses `CS.base + RIP`. MMIO handlers must not peek
/// raw `GUEST_RIP` while the exit log uses `cs_base + rip`.
pub fn guest_uefi_insn_linear(rip: u64, cs_base: u64, cs_long: bool) -> u64 {
    if cs_long {
        rip
    } else {
        cs_base.wrapping_add(rip)
    }
}

/// Peek GPA for MMIO insn fetch. Prefer CS.base+RIP (or RIP in 64-bit).
/// If that is outside the 4 MiB flash window but `GUEST_RIP` is inside
/// (iron `e3f56aa` `rip=0xfffcfc86` with leftover real-mode CS.base),
/// peek RIP so xAPIC SVR is not `insn=` empty.
pub fn guest_uefi_mmio_peek_linear(rip: u64, cs_base: u64, cs_long: bool) -> u64 {
    let linear = guest_uefi_insn_linear(rip, cs_base, cs_long);
    if guest_uefi_flash_off(linear).is_some() || guest_uefi_flash_off(rip).is_none() {
        linear
    } else {
        rip
    }
}

/// 2 MiB slots to leave after a disk larger than 64 MiB. Scratch-only
/// (32×2 MiB). Iron `9a3cbfa` leftover DRAM `extra=846` already fills
/// report-RAM above PRECISE, so the old 96 precise-pool GCD floor
/// (`pool=194`) starved a 256 MiB disk on a ~480 MiB post-fw window.
/// 256MiB disk leftover report-RAM. Do not steal leftover for the disk
/// (Linux report-RAM; ADR-004). Do not invent HPA.
pub const PRODUCT_ISO_DISK_LEAVE_2M_SLOTS: usize = GUEST_UEFI_MMIO_SCRATCH_SLOTS;

pub fn product_iso_disk_leave_pages() -> u64 {
    (PRODUCT_ISO_DISK_LEAVE_2M_SLOTS as u64) * (GUEST_UEFI_REPORT_RAM_PAGE / 4096)
}

/// Allocate a contiguous install-disk run. Largest size that still leaves
/// scratch wins (leftover DRAM backs report-RAM). Sizes ≤64 MiB skip the
/// floor so a tight pool still gets a GPT-capable disk.
///
/// INVARIANTS:
/// - Does not invent an HPA; only [`FrameAllocator::allocate_contiguous`]
/// - Nested + iron both leave scratch for report-RAM when trying >64 MiB
/// - Nested tries 256/64/32/16/1 MiB; iron tries 1 GiB then that ladder
///
/// Call **before** greedy 2 MiB report-RAM so Alpine sys-mode gets ≥64 MiB.
///
/// Persist (file-backed RAM / durable LUN) wins, then leftover DRAM above
/// PRECISE (256 MiB–1 GiB, carved by `handoff` **before** the report-RAM
/// seed; not an invented HPA, and never handed to the guest as RAM). Nested
/// `c751fbe` alpine-extended: apk resolved grub-efi + dosfstools,
/// `setup-disk` partitioned, then `No space left on device` on the 64 MiB
/// pool disk (48 MiB of it ESP). Pool ladder stays as the last fallback.
/// leftover install disk.
pub fn try_alloc_product_iso_install_disk(
    alloc: &mut FrameAllocator,
    nested: bool,
) -> Option<(PhysFrame, usize)> {
    crate::mgmt::disk_persist::set_install_disk_keep(false);
    if let Some((hpa, bytes)) = crate::mgmt::disk_persist::take_persist_install_disk() {
        // SAFETY: handoff reserved firmware PersistentMemory (or a live
        // host-test allocation). Peek does not write.
        // KANI-TARGET: persist peek at product ISO alloc (outside Proven Core).
        let keep = unsafe {
            crate::mgmt::disk_persist::persist_hpa_looks_installed(hpa, bytes as u64)
        };
        crate::mgmt::disk_persist::set_install_disk_keep(keep);
        return Some((PhysFrame::from_phys(hpa), bytes));
    }
    if let Some((hpa, bytes)) = crate::mgmt::iso_install::take_leftover_install_disk() {
        return Some((PhysFrame::from_phys(hpa), bytes));
    }
    // Nested used to leave=0 + only 1 MiB. After Alpine shell on RayNu-F,
    // nested must land a GPT-capable disk; leave scratch so a 256 MiB
    // try cannot starve report-RAM on a ~256 MiB pool (falls to 64 MiB).
    let leave = product_iso_disk_leave_pages();
    let keep = crate::mgmt::iso::DEFAULT_INSTALL_DISK_BYTES as usize;
    for &want in crate::mgmt::iso_install::product_iso_install_disk_try_sizes(nested) {
        let pages = (want / 4096) as u64;
        if pages == 0 {
            continue;
        }
        let remaining = alloc.capacity().saturating_sub(alloc.allocated_count());
        if remaining < pages {
            continue;
        }
        if want > keep && remaining - pages < leave {
            continue;
        }
        if let Some(frame) = alloc.allocate_contiguous(pages) {
            return Some((frame, want));
        }
    }
    None
}

/// Store a little-endian PTE into a 2 MiB report-RAM window (8 bytes).
pub fn store_report_ram_u64(page: &mut [u8], gpa: u64, val: u64) -> bool {
    let start = guest_uefi_report_ram_page_off(gpa) as usize;
    if start.saturating_add(8) > page.len() {
        return false;
    }
    let bytes = val.to_le_bytes();
    page[start..start + 8].copy_from_slice(&bytes);
    true
}

/// Store a little-endian PTE into guest-UEFI low RAM (8 bytes).
pub fn store_low_ram_u64(ram: &mut [u8], linear: u64, val: u64) -> bool {
    let start = linear as usize;
    if start.saturating_add(8) > ram.len() {
        return false;
    }
    let bytes = val.to_le_bytes();
    ram[start..start + 8].copy_from_slice(&bytes);
    true
}

/// Store a little-endian I/O value into a 2 MiB report-RAM window.
pub fn store_report_ram_at(page: &mut [u8], gpa: u64, val: u64, size: u8) -> usize {
    let n = size as usize;
    if n == 0 || n > 4 {
        return 0;
    }
    let start = guest_uefi_report_ram_page_off(gpa) as usize;
    if start.saturating_add(n) > page.len() {
        return 0;
    }
    for i in 0..n {
        page[start + i] = (val >> (8 * i)) as u8;
    }
    n
}

/// Load a little-endian I/O value from a 2 MiB report-RAM window.
pub fn load_report_ram_at(page: &[u8], gpa: u64, size: u8) -> Option<u64> {
    let n = size as usize;
    if n == 0 || n > 4 {
        return None;
    }
    let start = guest_uefi_report_ram_page_off(gpa) as usize;
    if start.saturating_add(n) > page.len() {
        return None;
    }
    let mut v = 0u64;
    for i in 0..n {
        v |= u64::from(page[start + i]) << (8 * i);
    }
    Some(v)
}

/// Store a little-endian I/O value into guest-UEFI low RAM (`rep insw`).
pub fn store_low_ram_at(ram: &mut [u8], linear: u64, val: u64, size: u8) -> usize {
    let n = size as usize;
    if n == 0 || n > 4 {
        return 0;
    }
    let start = linear as usize;
    if start.saturating_add(n) > ram.len() {
        return 0;
    }
    for i in 0..n {
        ram[start + i] = (val >> (8 * i)) as u8;
    }
    n
}

/// Load a little-endian I/O value from guest-UEFI low RAM (`rep outsw`).
pub fn load_low_ram_at(ram: &[u8], linear: u64, size: u8) -> Option<u64> {
    let n = size as usize;
    if n == 0 || n > 4 {
        return None;
    }
    let start = linear as usize;
    if start.saturating_add(n) > ram.len() {
        return None;
    }
    let mut v = 0u64;
    for i in 0..n {
        v |= u64::from(ram[start + i]) << (8 * i);
    }
    Some(v)
}

/// Copy `buf.len()` bytes out of low RAM. fw_cfg identity overlay.
pub fn copy_low_ram_bytes(ram: &[u8], linear: u64, buf: &mut [u8]) -> bool {
    if buf.is_empty() {
        return false;
    }
    let start = linear as usize;
    if start.saturating_add(buf.len()) > ram.len() {
        return false;
    }
    buf.copy_from_slice(&ram[start..start + buf.len()]);
    true
}

/// Copy `buf` into low RAM. fw_cfg identity overlay.
pub fn write_low_ram_bytes(ram: &mut [u8], linear: u64, buf: &[u8]) -> bool {
    if buf.is_empty() {
        return false;
    }
    let start = linear as usize;
    if start.saturating_add(buf.len()) > ram.len() {
        return false;
    }
    ram[start..start + buf.len()].copy_from_slice(buf);
    true
}

/// Save dest then write overlay data. Host-testable; UEFI uses the RAM slab.
/// fw_cfg identity overlay. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_fwcfg_identity_overlay_apply(
    ram: &mut [u8],
    dest: u64,
    data: &[u8],
    saved: &mut [u8],
) -> bool {
    if data.is_empty() || saved.len() < data.len() {
        return false;
    }
    if !copy_low_ram_bytes(ram, dest, &mut saved[..data.len()]) {
        return false;
    }
    write_low_ram_bytes(ram, dest, data)
}

/// Restore saved PTEs after the guest compared the fw_cfg signature.
/// fw_cfg identity overlay. Not `ISO-INSTALL-OK`.
pub fn guest_uefi_fwcfg_identity_overlay_restore(ram: &mut [u8], dest: u64, saved: &[u8]) -> bool {
    write_low_ram_bytes(ram, dest, saved)
}
