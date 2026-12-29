use super::{
    guest_uefi_report_ram_premap_gpa, guest_uefi_report_ram_premapped_contiguous_bytes,
    guest_uefi_report_ram_should_premap, GUEST_UEFI_REPORT_RAM_PRODUCT_EXTRA,
};
use super::{
    guest_uefi_host_stack_guard_ok, guest_uefi_host_stack_headroom, vmcs_io_bitmap_addr_ok,
    vmexit_intr_is_hw_exception, GUEST_UEFI_HOST_STACK_GUARD_BYTE,
    GUEST_UEFI_HOST_STACK_GUARD_PAGES, GUEST_UEFI_HOST_STACK_PAGES,
};
use super::{
    raynu_f_wall_cap_hit, raynu_f_wall_check_due, raynu_f_wall_elapsed_ms, RAYNU_F_EXIT_CAP, RAYNU_F_WALL_CAP_S,
    RAYNU_F_WALL_CHECK_MASK,
};
use super::{
    apply_guest_cr4_write, atapi_read_evidence, both_pci_evidence, copy_flash_at, copy_low_ram_at, dxe_or_cd_boot_evidence,
    xapic_fetch_miss_eax_fallback,
    xapic_eax_fallback_skip_len,
    guest_uefi_insn_linear,
    guest_uefi_mmio_peek_linear,
    guest_uefi_mmio_skip_len,
    guest_uefi_linux_fixed_skip_len,
    guest_uefi_linux_invlpg_len,
    guest_uefi_linux_cpuid_msr_skip,
    guest_uefi_linux_cpuid_force_skip,
    guest_uefi_linux_cpuid_exit_skip,
    guest_uefi_linux_cpuid_should_log,
    guest_uefi_linux_hlt_skip,
    eltorito_boot_evidence, eltorito_com_match_step, eltorito_payload_ran, guest_uefi_tick_should_print, guest_uefi_linux_earlycon_drain, guest_uefi_linux_earlycon_share_on_linux_deliver, guest_uefi_linux_earlycon_share_on_vmexit, guest_uefi_linux_earlycon_share_on_bootimg, guest_uefi_poll_iso_install_ok, guest_uefi_post_cd_non_io, exec_from_low_ram, flash_window_gpa_and_pad, guest_cr4_read_shadow, guest_uefi_alive, guest_uefi_atapi,
    guest_uefi_both, guest_uefi_com_bytes, guest_uefi_dxe, guest_uefi_eltorito, guest_uefi_non_tf_exits,
    guest_uefi_past_sec, guest_uefi_vmlaunch_entered, hlt_should_resume, io_port_from_qual,
    is_com_uart_port, is_pci_config_port, last_exit_reason, linear_left_sec_tail,
    live_firmware_alias_gpa, past_sec_evidence, pci_bdf_bit, post_atapi_should_stop,
    post_dxe_should_stop,
    run_retained_ovmf_vmlaunch, spin_short_jmp_should_skip, stamp_empty_ovmf_vars,
    cr_access_is_cr8,
    preempt_deadloop_should_skip, preempt_deadloop_skip_len, preempt_deadloop_is_assert_epilogue,
    preempt_deadloop_delay_loop_skip_len, preempt_deadloop_delay_loop_sets_rax_one,
    preempt_deadloop_guarded_assert_skip_len, guest_uefi_assert_caller_is_dxe_ram,
    insn_fallthrough_is_leave_ret, assert_deadloop_return_gpa, guest_uefi_cpuid_leaf1_is_uniprocessor,
    guest_uefi_cpuid_has_hypervisor, guest_uefi_cpuid_is_kvm, guest_uefi_cpuid_leaf_is_hypervisor_scan,
    guest_uefi_filter_cpuid, guest_uefi_filter_cpuid_for_linux,
    guest_uefi_cpuid_is_genuine_intel,
    guest_uefi_linux_hypervisor_scan_bump_gpr, guest_uefi_linux_hypervisor_scan_bump_gprs,
    GUEST_UEFI_LINUX_HYPERVISOR_SCAN_LAST,
    guest_uefi_hpet_step_for_exit, guest_uefi_hpet_uart_tsc_step,
    guest_uefi_xapic_is_not_sink, guest_uefi_is_mtrr_msr, guest_uefi_is_misc_enable,
    guest_uefi_misc_enable_read, guest_uefi_misc_enable_write,
    guest_uefi_mtrr_read, guest_uefi_mtrr_reset, guest_uefi_mtrr_write, guest_uefi_mtrr_pci_uc_hole,
    guest_uefi_mtrr_poweron_disabled, guest_uefi_mtrr_valid_var_pairs, guest_uefi_mtrr_uc_hole_live,
    guest_uefi_mtrr_set_admit_uc, guest_uefi_mtrr_uc_held,
    guest_uefi_mtrr_fixed_is_vga_hole, GUEST_UEFI_MTRR_UC_PACKED,
    guest_uefi_phys_bits, guest_uefi_gpa0_fixed_mtrr_split, guest_uefi_gpa0_split_now, guest_uefi_cpuid_80000008_eax, guest_uefi_mtrr_var_mask_sanitize,
    guest_uefi_flash_off, guest_uefi_gpa_to_hpa,
    try_alloc_product_iso_install_disk,
    guest_uefi_pf_should_identity_map, guest_uefi_pf_should_deliver_to_guest, guest_uefi_pf_is_linux_direct_map, guest_uefi_linux_pf_entry_info, guest_uefi_linux_pf_blocks_irq, guest_uefi_linux_exc_blocks_irq, guest_uefi_linux_exception_bitmap, guest_uefi_hw_exception_entry_info, GUEST_UEFI_LINUX_PF_ENTRY_INFO, GUEST_UEFI_INTR_TYPE_HW_EXCEPTION, GUEST_UEFI_INTR_DELIVER_CODE, GUEST_UEFI_INTR_INFO_VALID, guest_uefi_pf_sec_cr3, guest_uefi_pf_should_load_sec_cr3, guest_uefi_pf_should_rebuild_sec_cr3, guest_uefi_pf_error_is_reserved, guest_uefi_pf_should_map_mmio, guest_uefi_pf_gpa32, guest_uefi_mmio_needs_scratch, guest_uefi_report_ram_should_map, guest_uefi_string_ins_needs_report_ram_map, guest_uefi_report_ram_gpa_2m, guest_uefi_report_ram_page_off, copy_report_ram_at, store_report_ram_at, load_report_ram_at, guest_uefi_ept_scratch_on_qual, guest_uefi_ept_qual_is_walk, guest_uefi_ept_qual_is_fetch, guest_uefi_ept_hole_ro_on_qual, guest_uefi_ept_hole_ro_allows_execute, guest_uefi_rip_is_hole_execute, guest_uefi_hole_ro_uses_dedicated_zero, guest_uefi_insn_is_poison_fill, guest_uefi_pf_should_split_ram_1g, guest_uefi_pde_is_large, guest_uefi_pde_is_poison, guest_uefi_pf_should_fix_ram_wp, guest_uefi_pf_split4k_resume_already_rw, guest_uefi_pf_error_is_present_write, guest_uefi_io_qual_is_string, guest_uefi_io_qual_is_rep, guest_uefi_io_string_count, guest_uefi_io_string_advance, guest_uefi_io_string_fills_ram, guest_uefi_fwcfg_string_fills_ram, guest_uefi_io_string_dest_ok, GUEST_UEFI_FWCFG_SKIP_HV_IDENTITY_PREFIX, guest_uefi_fwcfg_identity_overlay, GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_PREFIX, GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_CAP, guest_uefi_fwcfg_dest_ok_fill, guest_uefi_fwcfg_dest_ok_fill_should_log, GUEST_UEFI_FWCFG_DEST_OK_FILL_PREFIX, GUEST_UEFI_FWCFG_DEST_OK_FILL_LOG_CAP, copy_low_ram_bytes, write_low_ram_bytes, guest_uefi_fwcfg_identity_overlay_apply, guest_uefi_fwcfg_identity_overlay_restore, guest_uefi_io_addr_reg, store_low_ram_at, load_low_ram_at, guest_uefi_cs_ar_is_long, guest_uefi_cr0_is_paging, guest_uefi_efer_with_lma, guest_uefi_efer_with_lma_allow_nx, guest_uefi_efer_allow_nx,
    guest_uefi_ia32e_entry_ctls, guest_uefi_is_pcd_database_sig, guest_uefi_is_ldri_sig, is_debugcon_port,
    ia32_pat_memory_type, IA32_PAT_RESET,
    ud_is_ud2, ud_xsave_family, xsetbv_accepts_xcr, xsetbv_masked_xcr0, e4_restore_xcr0_value, e4_restore_cr4_osxsave, E5_OVMF_SEC_CR4_VALUE, E5_OVMF_VMLAUNCH_RESIDUAL_NOTE, guest_uefi_cpusleep_retaddr, last_hlt_retaddr, guest_uefi_cpusleep_callsite, last_hlt_callsite, guest_uefi_firmware_conin_cr_on_hlt, guest_uefi_waitforevent_force_return, guest_uefi_waitforevent_leave, guest_uefi_firmware_zeromem_ept, guest_uefi_firmware_zeromem_insn, guest_uefi_firmware_zeromem_dest_ok, guest_uefi_firmware_wfe_preempt_skip_len, guest_uefi_firmware_wfe_state4_dest, guest_uefi_firmware_wfe_state4_poke, guest_uefi_pf_is_null_relative, guest_uefi_firmware_wfe_event_pf, guest_uefi_firmware_wfe_event_pf_insn, guest_uefi_exit_is_page_fault, guest_uefi_firmware_wfe_event_pf_restore_bitmap, GUEST_UEFI_EXC_BITMAP_PF, GUEST_UEFI_WFE_HLT_RET, GUEST_UEFI_WFE_PREEMPT_SKIP_PREFIX, GUEST_UEFI_WFE_STATE4_RIP, GUEST_UEFI_WFE_STATE4_DEST, GUEST_UEFI_WFE_STATE4_VAL, GUEST_UEFI_WFE_STATE4_POKE_PREFIX, GUEST_UEFI_WFE_EVENT_PF_CR2, GUEST_UEFI_WFE_EVENT_PF_RIP, GUEST_UEFI_WFE_EVENT_PF_PREFIX, GUEST_UEFI_EVENT_SIG, GUEST_UEFI_WFE_CALLSITE, GUEST_UEFI_WFE_CALLER, GUEST_UEFI_ZEROMEM_EPT_RIP, GUEST_UEFI_ZEROMEM_FILL_CAP, GUEST_UEFI_ZEROMEM_EPT_PREFIX, GUEST_UEFI_CR4_HOST_OWNED, GUEST_UEFI_CR4_OSXSAVE, GUEST_UEFI_CR4_VMXE, GUEST_UEFI_FEATURE_CONTROL_VALUE, GUEST_UEFI_FLASH_BASE,
    GUEST_UEFI_DEBUGCON_PORT, GUEST_UEFI_DXE_RAM_FLOOR, GUEST_UEFI_EFER_LMA, GUEST_UEFI_EFER_LME, GUEST_UEFI_EFER_NXE, GUEST_UEFI_CR0_PG,
    GUEST_UEFI_IRON_EPT_PCI_HOLE_GPA, GUEST_UEFI_IRON_PF_CR2, GUEST_UEFI_IRON_LINUX_PF_CR2, GUEST_UEFI_IRON_LINUX_PF_RIP, GUEST_UEFI_IRON_LINUX_CPUID_RIP, GUEST_UEFI_LINUX_DIRECT_MAP, GUEST_UEFI_IRON_PF_RSVD_CR2, GUEST_UEFI_IRON_PF_HEAP_CR2, GUEST_UEFI_IRON_PF_HEAP_WR_CR2, GUEST_UEFI_IRON_PF_POISON_CR2, GUEST_UEFI_IRON_PF_POISON_PDE, GUEST_UEFI_IRON_PF_MTRR_UC_CR2, GUEST_UEFI_IRON_PF_SIGNEXT_CR2, GUEST_UEFI_IRON_PF_TRUNC32_CR2, GUEST_UEFI_IRON_MMIO_SCRATCH_GPA, GUEST_UEFI_IRON_SINK_PT_GPA, GUEST_UEFI_IRON_SCRATCH_CAP_GPA, GUEST_UEFI_IRON_SCRATCH_WALK_GPA, GUEST_UEFI_IRON_SCRATCH_FETCH_WALK_GPA, GUEST_UEFI_IRON_EPT_QUAL_FETCH_WALK, GUEST_UEFI_IRON_EPT_QUAL_AD_WALK, GUEST_UEFI_IRON_HOLE_RO_HPET_RIP, GUEST_UEFI_IRON_HOLE_X_RIP, GUEST_UEFI_IRON_ZERO_FILL_RIP, GUEST_UEFI_IRON_PF_WP_CR2, GUEST_UEFI_IRON_PF_WP_RIP, GUEST_UEFI_IRON_PF_WP_ERR, GUEST_UEFI_IRON_PF_WP_PDE, GUEST_UEFI_IRON_PF_WP_SPLIT_PDE, GUEST_UEFI_IRON_PF_WP_PML4E_RO, GUEST_UEFI_IRON_PF_XAPIC_CR2, GUEST_UEFI_IRON_PF_XAPIC_ERR, GUEST_UEFI_IRON_PF_XAPIC_PDPTE, GUEST_UEFI_IRON_PF_XAPIC_RIP, GUEST_UEFI_IO_QUAL_REP_INSW_1F0, GUEST_UEFI_IO_STRING_CAP, GUEST_UEFI_HV_PML4, GUEST_UEFI_MEMFD_BASE, GUEST_UEFI_MMIO_SCRATCH_SLOTS, GUEST_UEFI_REPORT_RAM_SLOTS, GUEST_UEFI_IRON_REPORT_RAM_GPA, GUEST_UEFI_EPT_MT_WB, GUEST_UEFI_IRON_HIGH_DEADLOOP_RIP, GUEST_UEFI_PF_IDENTITY_CAP, GUEST_UEFI_PF_ERR_RSVD,
    GUEST_UEFI_PCD_DATABASE_SIG, GUEST_UEFI_LDRI_SIG, GUEST_UEFI_LDRI_IMAGEBASE_OFF, GUEST_UEFI_VM_ENTRY_IA32E,
    CPUID_80000001_EDX_NX, CPUID_80000001_EDX_PAGE1GB, CPUID_LEAF7_ECX_TME_EN, CPUID_LEAF7_ECX_LA57,
    CPUID_LEAF7_EBX_CLFLUSHOPT, CPUID_LEAF7_EBX_CLWB,
    GUEST_UEFI_CPUID_LEAF4_LAST_SUB, GUEST_UEFI_CPUID_LEAF0_MAX,
    GUEST_UEFI_PHYS_BITS_MAX, GUEST_UEFI_PHYS_BITS_MIN, GUEST_UEFI_PHYS_BITS_IRON_CAP,
    GUEST_UEFI_FLASH_WINDOW, GUEST_UEFI_KVM_CPUID_LEAF, GUEST_UEFI_MISC_ENABLE_DEFAULT,
    GUEST_UEFI_MISC_ENABLE_MSR, GUEST_UEFI_MTRRCAP, GUEST_UEFI_MTRR_DEF_DEFAULT, GUEST_UEFI_MTRR_WB_PACKED, GUEST_UEFI_POST_ATAPI_TAIL, GUEST_UEFI_POST_DXE_TAIL, GUEST_UEFI_RESUME_CAP, GUEST_UEFI_NESTED_RESUME_CAP, GUEST_UEFI_PRODUCT_ISO_RESUME_CAP, GUEST_UEFI_RAYNU_F_DIRECT_CAP, M7_E5_RAYNU_F_DIRECT_NOTE, M7_E5_PHASE_B_SKIP_OVMF_NOTE, M7_E5_PHASE_B_SKIP_OVMF_OK_MARKER, guest_uefi_resume_cap, guest_uefi_raynu_f_resume_cap, guest_uefi_raynu_f_collapse_ovmf_leg, guest_uefi_phase_b_skip_ovmf_to_e4, guest_uefi_exit_cap_unbounded, guest_uefi_exit_count_after, guest_uefi_should_bump_hypervisor_scan, guest_uefi_allow_skip_spin_short_jmp, report_ram_return_to_e4, eltorito_stops_guest_uefi,
    GUEST_UEFI_SEC_TAIL_GPA, M7_E5_OVMF_ALIVE_OK_MARKER, M7_E5_OVMF_ATAPI_OK_MARKER,
    M7_E5_OVMF_BOTH_OK_MARKER, M7_E5_OVMF_CDROM_OK_MARKER, M7_E5_OVMF_DXE_OK_MARKER,
    M7_E5_OVMF_ELTORITO_OK_MARKER, M7_E5_OVMF_PAST_SEC_OK_MARKER, M7_E5_OVMF_VIRTIO_OK_MARKER,
    M7_E5_OVMF_VMLAUNCH_OK_MARKER,
    OVMF_VARS_EMPTY_PREFIX, OVMF_VARS_FV_BYTES,
};
use super::{
    guest_uefi_pt_pml4e_gpa, guest_uefi_pt_walk_pde, guest_uefi_pt_walk_pdpte, guest_uefi_pt_walk_pml4e,
    guest_uefi_pt_walk_pte, guest_uefi_pt_paint_live_uc_hole, guest_uefi_pt_pde_is_wb_hole,
    guest_uefi_pt_pde_pat_uc, guest_uefi_pt_split_gpa0, guest_uefi_pt_pde0_is_2m,
    guest_uefi_gpa0_split_pt_gpa, store_report_ram_u64,
    GUEST_UEFI_IRON_ASSERT_CALLER_RIP, GUEST_UEFI_ASSERT_PREHEX_BYTES, guest_uefi_assert_prehex_gpa,
    guest_uefi_assert_retcmp_gpa, guest_uefi_assert_retpre_word_gpa,
    GUEST_UEFI_IRON_HIGH_CR3, GUEST_UEFI_PT_ADDR_MASK,
    GUEST_UEFI_PT_PRESENT, GUEST_UEFI_IRON_PDE8000_WB, GUEST_UEFI_PT_LARGE_2M_UC,
    GUEST_UEFI_IRON_PDE0_2M, GUEST_UEFI_PT_LEAF_4K, GUEST_UEFI_PT_LEAF_4K_UC, GUEST_UEFI_PT_TABLE,
    guest_uefi_patch_cpu_flush_unsupported, guest_uefi_count_cpu_flush_jnz,
    guest_uefi_cpu_flush_skip_mapped,
    guest_uefi_cpu_flush_tick_scans_mapped,
    guest_uefi_linux_guest_active, guest_uefi_linux_unhandled_should_skip,
    guest_uefi_linux_unhandled_try_skip, guest_uefi_linux_exc_error_code, guest_uefi_nmi_entry_info,
    guest_uefi_linux_nmi_should_inject, virtio_mmio_eax_fallback, virtio_mmio_eax_fallback_len,
    virtio_mmio_eax_fallback_size,
    virtio_mmio_retry_decode_len, guest_uefi_linux_mov_dr_len,
    guest_uefi_virtio_bar_overlaps_scratch, guest_uefi_virtio_bar_should_trap,
    guest_uefi_virtio_mmio_raises_pit, guest_uefi_virtio_mmio_polls_lapic,
    guest_uefi_linux_idle_polls_lapic,
    guest_uefi_linux_virtio_mmio_raises_pit, guest_uefi_linux_reassert_virtio_intx,
    guest_uefi_linux_virtio_pic_vec, guest_uefi_linux_timer_before_virtio_pic,
    guest_uefi_linux_prefer_pit_during_apk, guest_uefi_linux_hlt_uart_after_driver_ok,
    guest_uefi_linux_hlt_prefer_pit_during_apk, guest_uefi_linux_uart_prefer_pit_during_apk,
    guest_uefi_linux_prefer_pit_hold, guest_uefi_linux_raise_pit_on_resume,
    guest_uefi_linux_raise_pit_on_resume_due, guest_uefi_linux_pit_resume_elapsed,
    guest_uefi_linux_pit_jiffies_now, LINUX_PIT_RESUME_MIN_TSC,
    guest_uefi_virtio_mmio_heartbeat,
    guest_uefi_installer_console_quiet,
    guest_uefi_virtio_mmio_notify_quiet,
    guest_uefi_linux_io_raises_pit, guest_uefi_linux_preempt_deadloop_noskip,
    guest_uefi_linux_pic_before_lapic, guest_uefi_linux_pic_before_leftover_gsi2,
    guest_uefi_pic_before_lapic,
    guest_uefi_firmware_hlt_ignores_tpr,
    guest_uefi_firmware_hlt_wait_for_irq,
    guest_uefi_firmware_hlt_wait_for_irq_oneshot,
    guest_uefi_firmware_hlt_skip_after_inject,
    guest_uefi_firmware_hlt_heuristic,
    guest_uefi_hlt_clear_interruptibility,
    guest_uefi_should_log_syscall_wrmsr,
    guest_uefi_firmware_hlt_skip_without_inject,
    guest_uefi_firmware_skip_pit_inject,
    guest_uefi_firmware_skip_pit_inject_oneshot,
    guest_uefi_firmware_hlt_skip_len,
    guest_uefi_firmware_hlt_insn_len0_skip,
    guest_uefi_firmware_hlt_activity_active,
    guest_uefi_firmware_lapic_timer_expiry,
    guest_uefi_ioapic_io_over_pit,
    guest_uefi_firmware_virtual_wire_pic,
    guest_uefi_product_iso_pci_ready,
    guest_uefi_firmware_hlt_force_if,
    guest_uefi_firmware_force_if_for_inject,
    guest_uefi_firmware_arm_ata_gsi14,
    guest_uefi_firmware_prefer_ata_irr,
    guest_uefi_firmware_ata_over_pic,
    guest_uefi_firmware_ata_irr_only,
    guest_uefi_firmware_take_ioapic_ata,
    guest_uefi_firmware_pic_ata,
    guest_uefi_hlt_stall_quiet_tick, guest_uefi_linux_pic_irq0_vec,
    guest_uefi_linux_gsi2_before_pic,
    guest_uefi_pit_skips_ioapic_pin0,
    guest_uefi_virtio_drain_every_resume,
    guest_uefi_virtio_drain_on_isr,
    guest_uefi_virtio_stall_dump,
    guest_uefi_virtio_stall_dump_hold_for_usb_lun,
    guest_uefi_virtio_stall_dump_ready,
    guest_uefi_virtio_stall_dump_reset_on_mmio,
    guest_uefi_virtio_stall_dump_reset_on_notify,
    guest_uefi_virtio_stall_dump_pit,
    guest_uefi_virtio_stall_dump_pit_hold,
    guest_uefi_virtio_stall_dump_pit_paced, guest_uefi_virtio_stall_dump_frozen,
    guest_uefi_virtio_stall_probe, StallProbe,
    STALL_PROBE_TSC_PER_SEC,
    guest_uefi_virtio_stall_empty,
    guest_uefi_virtio_stall_dump_intx,
    guest_uefi_virtio_mmio_heartbeat_kick,
    guest_uefi_virtio_mmio_kick_line_due, VIRTIO_MMIO_KICK_LINE_MIN_TSC,
    guest_uefi_uart_pace_wanted, guest_uefi_uart_pace_ticks, guest_uefi_preempt_arm,
    guest_uefi_preempt_nominal_due, guest_uefi_preempt_unpaced_value,
    guest_uefi_net_trace_due, guest_uefi_net_trace_begins, guest_uefi_idt_vectoring_reinject,
    UART_PACE_US,
    GUEST_UEFI_INTR_TYPE_NMI,
    guest_uefi_pt_paint_vga_uc, guest_uefi_pt_leaf_4k_for, guest_uefi_gpa_in_vga_fix_uc,
    GUEST_UEFI_CPU_FLUSH_UNSUPPORTED, GUEST_UEFI_CPU_FLUSH_JNZ_OFF, GUEST_UEFI_IRON_CPU_FLUSH_GPA,
    GUEST_UEFI_CPU_FLUSH_HEAP_GPA, GUEST_UEFI_CPU_FLUSH_LEFTOVER_PER_WALK,
    GUEST_UEFI_IRON_PTE_A0000_WB,
};
use crate::boot::ovmf_esp::{
    accept_real_ovmf_bytes, clear_retained, retain_ovmf_bytes, MIN_REAL_OVMF_BYTES,
};
use crate::memory::ept_hw::{firmware_alias_pt_count, frames_required_firmware_alias};
use crate::memory::frame_allocator::FrameAllocator;
use crate::vmx::launch::{
    alias_ept_covers_reset, firmware_alias_gpa, GuestUefiLaunchError, GUEST_UEFI_RESET_VECTOR_GPA,
    MIN_FIRMWARE_ALIAS_BYTES,
};

fn write_fvh(buf: &mut [u8]) {
    let len = buf.len() as u64;
    buf[0x20..0x28].copy_from_slice(&len.to_le_bytes());
    buf[0x28..0x2C].copy_from_slice(b"_FVH");
    buf[0x30..0x32].copy_from_slice(&0x38u16.to_le_bytes());
}

fn dense_edk2_image() -> Vec<u8> {
    let mut bytes = vec![0u8; MIN_REAL_OVMF_BYTES];
    write_fvh(&mut bytes);
    for (i, b) in bytes.iter_mut().enumerate().skip(0x38) {
        *b = (i % 251) as u8 + 1;
    }
    bytes
}

#[test]
fn marker_and_residual_honest() {
    assert_eq!(
        M7_E5_OVMF_VMLAUNCH_OK_MARKER,
        "RAYNU-V-M7-E5-OVMF-VMLAUNCH-OK"
    );
    assert!(
        E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("VMLAUNCH insn issued only when presence is true")
    );
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("not ISO-INSTALL-OK"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("SectionAlignment 0x1000"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("UnsupportedOnFirmware"));
    assert!(!guest_uefi_vmlaunch_entered());
    assert_eq!(last_exit_reason(), 0);
    assert_eq!(M7_E5_OVMF_ALIVE_OK_MARKER, "RAYNU-V-M7-E5-OVMF-ALIVE-OK");
    assert_eq!(
        M7_E5_OVMF_PAST_SEC_OK_MARKER,
        "RAYNU-V-M7-E5-OVMF-PAST-SEC-OK"
    );
    assert_eq!(E5_OVMF_SEC_CR4_VALUE, 0x640);
    assert_eq!(GUEST_UEFI_SEC_TAIL_GPA, 0xFFFF_0000);
    assert_eq!(GUEST_UEFI_RESUME_CAP, 262144);
    assert_eq!(GUEST_UEFI_NESTED_RESUME_CAP, 65536);
    assert_eq!(GUEST_UEFI_PRODUCT_ISO_RESUME_CAP, 268_435_456);
    assert_eq!(GUEST_UEFI_REPORT_RAM_SLOTS, 32);
    assert_eq!(super::GUEST_UEFI_REPORT_RAM_PRODUCT_EXTRA, 976);
    assert_eq!(guest_uefi_resume_cap(false), 262144);
    assert_eq!(guest_uefi_resume_cap(true), 65536);
    assert!(GUEST_UEFI_NESTED_RESUME_CAP > 30769);
    assert!(
        !report_ram_return_to_e4(true),
        "nested KVM must withhold report-RAM from E4 bzImage"
    );
    assert!(
        report_ram_return_to_e4(false),
        "iron still returns zeroed report-RAM to E4"
    );
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("CR4.VMXE host-owned"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("CR4.OSXSAVE host-owned"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0ca02e6"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("#UD intercept XSAVE retry"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("COM1/COM2 forwarded"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("past-SEC"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("GuestVisible"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("CMOS/fw_cfg/i440fx"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("IDE at 00:00.1"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio Header Type is multifunction"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("i440FX host at 00:08.0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("CF8|CFC byte offset"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("post-DXE spends the 32768-exit cap"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("8192-exit cap ended on CF8"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("HPET 1s on preemption/HLT not PCI I/O"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("HPET 1ms on CPUID/MSR/EPT"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("HPET TSC-delta on UART COM I/O"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("Linux printk ticks every 4096"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("guest UART nowait (do not clear COM2_LIVE)"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("Linux CPUID GenuineIntel + NX"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("guest UART TX ring drain"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("guest UART TX ring drain 4/exit"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux earlycon share TX ring"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux earlycon quiet ticks"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux earlycon hush HV"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux earlycon share product ISO"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("cpu_flush on tick cadence even when share"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux earlycon share first CPUID"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux earlycon share first high-half"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux earlycon share first bootimg"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("guest UART TX drain COM2 independent"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux earlycon pace LSR THRE"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux earlycon skip #PF dump"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux earlycon skip exc deliver"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("poll ISO-INSTALL-OK every resume"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("256MiB disk leftover report-RAM"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("report-RAM EPT pre-map"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("cpu_flush skip leftover pre-map"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("cpu_flush leftover per walk"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux unhandled nowait stop"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("8042 KBC"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("KeyboardWaitForValue"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("c19b91f"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ACPI PM 1s step"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("INVPCID/RDTSCP/XSAVES"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("XSETBV executes XCR0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("etc/boot-menu-wait"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x109D"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x6e81ca"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("pause CpuDeadLoop"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("preempt pause/jcc skip"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("preempt eb/jcc32 skip"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("preempt noskip dump"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("891eb5b"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("leave; ret"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ebecc9c3"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("17449e2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ebf3c9c3"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("uniprocessor"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("FEATURE_CONTROL"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("2674629"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("acpi=16612"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PIIX3 ISA PIRQ"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x80000838"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("past-PEI/DXE or CD boot attempt"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("empty virtio-blk at 00:02.0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("product ISO virtio-pci queues gated on window"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("fw_cfg bootorder CD then disk"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("drive@0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ide@1,1"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("scsi@2 not scsi@0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("insn=ebec"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware-simultaneous PCI enum"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("not virtio-alone"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("not both-enum-alone"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ATAPI signature"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PACKET interrupt-reason"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("HLT skip so DXE can walk PCI"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("CR-access resume"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ACPI PM timer"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PIIX4 PM at 00:01.3"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("remap i440FX DID"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("cmp bx"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("8259 PIC RAZ/WI"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("Stage 46 product ISO PIC/IOAPIC inject"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("Stage 46 product ISO 16550 + ttyS0 cmdline"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("Stage 46 product ISO SOL RX to guest COM1"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("Stage 46 product ISO Alpine serial auto-answer"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("fw_cfg etc/e820"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("exception insn dump"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("4MiB flash window"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("VARS gap at 0xFFC00000"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("empty VARS _FVH"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("live HPET"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("HPET 1s step"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("stop RIP insn dump"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("spin jmp skip"));
    assert!(hlt_should_resume());
    assert!(spin_short_jmp_should_skip(0xEB, 0xF3));
    assert!(spin_short_jmp_should_skip(0xEB, 0xFE));
    assert!(!spin_short_jmp_should_skip(0xEB, 0xE0));
    assert!(!spin_short_jmp_should_skip(0xEB, 0x02));
    assert!(!spin_short_jmp_should_skip(0x74, 0xF3));
    assert!(preempt_deadloop_should_skip(0xF3, 0x90));
    assert!(preempt_deadloop_should_skip(0x74, 0xEC));
    assert!(preempt_deadloop_should_skip(0xEB, 0xF3));
    assert!(preempt_deadloop_should_skip(0xEB, 0xFC));
    assert!(preempt_deadloop_should_skip(0xEB, 0xEC));
    assert!(!spin_short_jmp_should_skip(0xEB, 0xFC));
    assert!(!spin_short_jmp_should_skip(0xEB, 0xEC));
    assert!(!preempt_deadloop_should_skip(0x74, 0x02));
    assert!(!preempt_deadloop_should_skip(0x90, 0x90));
    assert!(!spin_short_jmp_should_skip(0xF3, 0x90));
    assert_eq!(preempt_deadloop_skip_len(&[0xF3, 0x90]), 2);
    assert_eq!(preempt_deadloop_skip_len(&[0xEB, 0xFC]), 2);
    assert_eq!(preempt_deadloop_skip_len(&[0xEB, 0xEC, 0xC9, 0xC3]), 0);
    assert_eq!(preempt_deadloop_skip_len(&[0xEB, 0xF3, 0xC9, 0xC3]), 2);
    assert_eq!(
        preempt_deadloop_skip_len(&[0x48, 0xFF, 0xC8, 0x75, 0xFB, 0x48, 0xFF, 0xC8]),
        5
    );
    assert_eq!(
        preempt_deadloop_skip_len(&[0x48, 0xFF, 0xC8, 0x75, 0xFB, 0x48, 0xFF, 0xC8, 0x75, 0xE0]),
        10
    );
    assert_eq!(preempt_deadloop_skip_len(&[0x48, 0xFF, 0xC8, 0x75, 0xE0]), 5);
    assert_eq!(
        preempt_deadloop_delay_loop_skip_len(&[0x48, 0xFF, 0xC8, 0x75, 0xFB]),
        Some(5)
    );
    assert!(preempt_deadloop_delay_loop_sets_rax_one(&[
        0x48, 0xFF, 0xC8, 0x75, 0xFB
    ]));
    assert!(!preempt_deadloop_delay_loop_sets_rax_one(&[0x48, 0xFF, 0xC8]));
    assert_eq!(preempt_deadloop_skip_len(&[0x48, 0xFF, 0xC8]), 0);
    assert_eq!(preempt_deadloop_skip_len(&[0x75, 0xFB]), 2);
    assert_eq!(GUEST_UEFI_DXE_RAM_FLOOR, 0x10_0000);
    assert!(guest_uefi_assert_caller_is_dxe_ram(0x6e81ca));
    assert!(guest_uefi_assert_caller_is_dxe_ram(0x1d25193));
    assert!(!guest_uefi_assert_caller_is_dxe_ram(0x109D));
    assert!(!guest_uefi_assert_caller_is_dxe_ram(0xffff_fff0));
    assert_eq!(
        preempt_deadloop_guarded_assert_skip_len(&[0xEB, 0xEC, 0xC9, 0xC3], 0x6e81ca, 0x1d25193),
        0
    );
    assert_eq!(
        preempt_deadloop_guarded_assert_skip_len(&[0xEB, 0xEC, 0xC9, 0xC3], 0x109D, 0x1d25193),
        0
    );
    assert_eq!(
        preempt_deadloop_guarded_assert_skip_len(&[0xEB, 0xEC, 0xC9, 0xC3], 0x6e81ca, 0x109D),
        0
    );
    assert_eq!(
        preempt_deadloop_guarded_assert_skip_len(&[0xEB, 0xF3, 0xC9, 0xC3], 0x6e81ca, 0x1d25193),
        0
    );
    assert!(preempt_deadloop_is_assert_epilogue(&[0xEB, 0xEC, 0xC9, 0xC3]));
    assert!(!preempt_deadloop_is_assert_epilogue(&[0xEB, 0xF3, 0xC9, 0xC3]));
    assert!(insn_fallthrough_is_leave_ret(&[0xEB, 0xEC, 0xC9, 0xC3], 2));
    assert!(!preempt_deadloop_is_assert_epilogue(&[0xEB, 0xFC, 0x90, 0x90]));
    assert_eq!(assert_deadloop_return_gpa(0x2000, true), 0x2008);
    assert_eq!(assert_deadloop_return_gpa(0x2000, false), 0x2004);
    assert_eq!(
        preempt_deadloop_skip_len(&[0x0F, 0x84, 0xE8, 0xFF, 0xFF, 0xFF]),
        6
    );
    assert_eq!(
        preempt_deadloop_skip_len(&[0x0F, 0x84, 0xE8, 0xFF, 0xFF, 0xFF, 0xC9, 0xC3]),
        6
    );
    assert_eq!(preempt_deadloop_skip_len(&[0x0F, 0x84, 0x10, 0, 0, 0]), 0);
    assert_eq!(preempt_deadloop_skip_len(&[0x90, 0x90]), 0);
    assert!(xsetbv_accepts_xcr(0));
    assert!(!xsetbv_accepts_xcr(1));
    assert_eq!(xsetbv_masked_xcr0(0, 0x7), 1);
    assert_eq!(xsetbv_masked_xcr0(0x4, 0x7), 0x7);
    assert_eq!(xsetbv_masked_xcr0(0x7, 0x3), 0x3);
    // `6a7e72b1`: glibc refused libc until XCR0 had XMM|YMM and CPUID
    // reported OSXSAVE. Host mask is what CPUID.0D:0 allows.
    assert_eq!(super::linux_guest_xcr0(0x2ff), 0x2ff);
    assert_eq!(super::linux_guest_xcr0(0x7), 0x7);
    assert_eq!(super::linux_guest_xcr0(1), 1);
    assert_eq!(
        super::cpuid_ecx_with_guest_osxsave(0),
        super::CPUID_ECX_OSXSAVE
    );
    assert_eq!(super::CPUID_ECX_OSXSAVE, 1 << 27);
    assert_eq!(super::XCR0_X87_SSE_AVX, 0x7);
    assert_eq!(e4_restore_xcr0_value(0, false, 0x7), 1);
    assert_eq!(e4_restore_xcr0_value(0x7, true, 0x7), 0x7);
    assert_eq!(e4_restore_xcr0_value(0x4, true, 0x7), 0x7);
    assert_eq!(e4_restore_cr4_osxsave(0x640, false), 0x640);
    assert_eq!(
        e4_restore_cr4_osxsave(0x640, true),
        0x640 | GUEST_UEFI_CR4_OSXSAVE
    );
    assert_eq!(
        e4_restore_cr4_osxsave(0x640 | GUEST_UEFI_CR4_OSXSAVE, false),
        0x640
    );
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("73ed589"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("restore host XCR0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x40003d00"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x4000bd00"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("push rbx RSP slot"));
    assert_eq!(GUEST_UEFI_FEATURE_CONTROL_VALUE, 1);
    let leaf1 = guest_uefi_filter_cpuid(1, 0);
    assert_eq!(leaf1.ecx & crate::arch::cpu::CPUID_ECX_VMX, 0);
    assert_eq!(leaf1.ecx & crate::arch::cpu::CPUID_ECX_X2APIC, 0);
    assert_eq!(leaf1.ecx & super::CPUID_ECX_OSXSAVE, super::CPUID_ECX_OSXSAVE);
    assert!(guest_uefi_cpuid_has_hypervisor(leaf1.ecx));
    assert!(guest_uefi_cpuid_leaf1_is_uniprocessor(leaf1.ebx, leaf1.edx));
    let kvm = guest_uefi_filter_cpuid(GUEST_UEFI_KVM_CPUID_LEAF, 0);
    assert!(guest_uefi_cpuid_is_kvm(kvm.ebx, kvm.ecx, kvm.edx));
    assert_eq!(kvm.eax, GUEST_UEFI_KVM_CPUID_LEAF + 1);
    let linux1 = guest_uefi_filter_cpuid_for_linux(1, 0);
    assert!(!guest_uefi_cpuid_has_hypervisor(linux1.ecx));
    assert_eq!(linux1.ecx & super::CPUID_ECX_OSXSAVE, super::CPUID_ECX_OSXSAVE);
    assert!(guest_uefi_cpuid_leaf1_is_uniprocessor(linux1.ebx, linux1.edx));
    let linux_kvm = guest_uefi_filter_cpuid_for_linux(GUEST_UEFI_KVM_CPUID_LEAF, 0);
    assert_eq!(linux_kvm.eax, 0);
    assert_eq!(linux_kvm.ebx, 0);
    assert_eq!(linux_kvm.ecx, 0);
    assert_eq!(linux_kvm.edx, 0);
    crate::devices::guest_hyperv::reset();
    let linux_hv = crate::devices::guest_hyperv::apply_cpuid(0x4000_0000, linux_kvm);
    assert_eq!(linux_hv.eax | linux_hv.ebx | linux_hv.ecx | linux_hv.edx, 0);
    let linux1_hv = crate::devices::guest_hyperv::apply_cpuid(1, linux1);
    assert!(!guest_uefi_cpuid_has_hypervisor(linux1_hv.ecx));
    crate::devices::guest_hyperv::enable();
    let win = crate::devices::guest_hyperv::apply_cpuid(0x4000_0000, linux_kvm);
    assert_eq!(win.ebx, 0x7263_694D);
    crate::devices::guest_hyperv::reset();
    assert!(!guest_uefi_cpuid_is_kvm(linux_kvm.ebx, linux_kvm.ecx, linux_kvm.edx));
    assert!(guest_uefi_cpuid_leaf_is_hypervisor_scan(0x4000_3d00));
    assert!(guest_uefi_cpuid_leaf_is_hypervisor_scan(0x4000_bd00));
    assert!(guest_uefi_cpuid_leaf_is_hypervisor_scan(GUEST_UEFI_KVM_CPUID_LEAF));
    assert!(!guest_uefi_cpuid_leaf_is_hypervisor_scan(1));
    assert!(!guest_uefi_cpuid_leaf_is_hypervisor_scan(0x4001_0000));
    let linux_scan = guest_uefi_filter_cpuid_for_linux(0x4000_3d00, 0);
    assert_eq!(linux_scan.eax | linux_scan.ebx | linux_scan.ecx | linux_scan.edx, 0);
    let linux0 = guest_uefi_filter_cpuid_for_linux(0, 0);
    assert!(guest_uefi_cpuid_is_genuine_intel(
        linux0.ebx, linux0.edx, linux0.ecx
    ));
    // `8c6bfa85`: the X2APIC mask ran on every leaf, so ld.so read
    // "GenuineIntEl", skipped leaf 1, and rejected the ISA level.
    // SAFETY: CPUID leaf 0 is architectural on every x86_64 host.
    let host0 = unsafe { crate::arch::cpu::cpuid(0, 0) };
    let fw0 = guest_uefi_filter_cpuid(0, 0);
    assert_eq!((fw0.ebx, fw0.edx, fw0.ecx), (host0.ebx, host0.edx, host0.ecx));
    if guest_uefi_cpuid_is_genuine_intel(host0.ebx, host0.edx, host0.ecx) {
        assert_eq!(fw0.ecx, super::CPUID_GENUINEINTEL_ECX);
    }
    let src = super::GUEST_UEFI_SRC;
    assert!(src.contains("let linux_user = !guest_uefi_pf_should_deliver_to_guest(rip)"));
    assert!(src.contains("boot: RayNu-F user cpuid vendor ebx=0x"));
    assert!(src.contains("take_self_ipi()"));
    assert!(src.contains("boot: RayNu-F lapic self-ipi vec=0x"));
    let linux_nx = guest_uefi_filter_cpuid_for_linux(0x8000_0001, 0);
    assert_ne!(linux_nx.edx & CPUID_80000001_EDX_NX, 0);
    assert_eq!(linux_nx.edx & CPUID_80000001_EDX_PAGE1GB, 0);
    let fw_nx = guest_uefi_filter_cpuid(0x8000_0001, 0);
    assert_eq!(fw_nx.edx & CPUID_80000001_EDX_NX, 0);
    assert_eq!(fw_nx.edx & CPUID_80000001_EDX_PAGE1GB, 0);
    assert_eq!(GUEST_UEFI_LINUX_HYPERVISOR_SCAN_LAST, 0x4000_ff00);
    assert_eq!(
        guest_uefi_linux_hypervisor_scan_bump_gpr(0x4000_3d00, 0x4000_3d00),
        u64::from(GUEST_UEFI_LINUX_HYPERVISOR_SCAN_LAST)
    );
    assert_eq!(
        guest_uefi_linux_hypervisor_scan_bump_gpr(0x4000_bd00, 0x4000_bd00),
        u64::from(GUEST_UEFI_LINUX_HYPERVISOR_SCAN_LAST)
    );
    // alpine-virt native_cpuid: push %rbx with base in EBX (not R12).
    assert_eq!(
        guest_uefi_linux_hypervisor_scan_bump_gpr(0x4000_3d00, 0x7fff_ffff_8abc_def0),
        0x7fff_ffff_8abc_def0
    );
    // Iron 73c2cab: do not snap a direct-map pointer at GPA 0x40000000.
    assert_eq!(
        guest_uefi_linux_hypervisor_scan_bump_gpr(0x4000_0000, 0xffff_8880_4000_0000),
        0xffff_8880_4000_0000
    );
    assert_eq!(guest_uefi_linux_hypervisor_scan_bump_gpr(1, 1), 1);
    let mut gprs = [0x4000_0000u64, 0x7, 0x4000_0000];
    assert!(guest_uefi_linux_hypervisor_scan_bump_gprs(0x4000_0000, &mut gprs));
    assert_eq!(gprs[0], u64::from(GUEST_UEFI_LINUX_HYPERVISOR_SCAN_LAST));
    assert_eq!(gprs[1], 0x7);
    assert_eq!(gprs[2], u64::from(GUEST_UEFI_LINUX_HYPERVISOR_SCAN_LAST));
    let mut none = [0x10u64, 0x20];
    assert!(!guest_uefi_linux_hypervisor_scan_bump_gprs(0x4000_0000, &mut none));
    assert_eq!(none, [0x10, 0x20]);
    assert_eq!(
        guest_uefi_hpet_step_for_exit(10, false, false),
        crate::devices::guest_platform::HPET_INSN_STEP
    );
    assert_eq!(
        guest_uefi_hpet_step_for_exit(31, false, false),
        crate::devices::guest_platform::HPET_INSN_STEP
    );
    assert_eq!(
        guest_uefi_hpet_step_for_exit(32, false, false),
        crate::devices::guest_platform::HPET_INSN_STEP
    );
    assert_eq!(
        guest_uefi_hpet_step_for_exit(12, false, false),
        crate::devices::guest_platform::HPET_MAIN_STEP
    );
    assert_eq!(guest_uefi_hpet_step_for_exit(30, false, false), 0);
    assert_eq!(
        guest_uefi_hpet_step_for_exit(30, false, true),
        crate::devices::guest_platform::HPET_MAIN_STEP
    );
    assert_eq!(guest_uefi_hpet_uart_tsc_step(0), 0);
    assert_eq!(
        guest_uefi_hpet_uart_tsc_step(crate::devices::guest_platform::TSC_PER_HPET_TICK),
        1
    );
    assert_eq!(
        guest_uefi_hpet_uart_tsc_step(
            crate::devices::guest_platform::TSC_PER_HPET_TICK
                * crate::devices::guest_platform::HPET_UART_IO_STEP_CAP
        ),
        crate::devices::guest_platform::HPET_UART_IO_STEP_CAP
    );
    assert_eq!(
        guest_uefi_hpet_uart_tsc_step(u64::MAX),
        crate::devices::guest_platform::HPET_UART_IO_STEP_CAP
    );
    assert!(
        guest_uefi_hpet_uart_tsc_step(u64::MAX)
            < crate::devices::guest_platform::HPET_INSN_STEP
    );
    assert_eq!(
        guest_uefi_hpet_step_for_exit(48, false, false),
        crate::devices::guest_platform::HPET_INSN_STEP
    );
    assert_eq!(
        guest_uefi_hpet_step_for_exit(48, true, false),
        crate::devices::guest_platform::HPET_MAIN_STEP
    );
    let phys = guest_uefi_filter_cpuid(0x8000_0008, 0);
    let pa = phys.eax & 0xFF;
    assert!(pa >= GUEST_UEFI_PHYS_BITS_IRON_CAP && pa <= GUEST_UEFI_PHYS_BITS_MAX);
    assert_eq!(phys.eax >> 16, 0);
    assert_eq!(guest_uefi_phys_bits(32), 36);
    assert_eq!(guest_uefi_phys_bits(40), 40);
    assert_eq!(guest_uefi_phys_bits(46), GUEST_UEFI_PHYS_BITS_IRON_CAP);
    assert_eq!(guest_uefi_phys_bits(52), GUEST_UEFI_PHYS_BITS_IRON_CAP);
    assert_eq!(GUEST_UEFI_PHYS_BITS_MIN, 36);
    assert_eq!(GUEST_UEFI_IRON_PF_CR2, 0x80B000);
    assert_eq!(GUEST_UEFI_MEMFD_BASE, 0x800000);
    assert_eq!(GUEST_UEFI_HV_PML4, 0x400000);
    assert_eq!(
        GUEST_UEFI_HV_PML4,
        crate::devices::guest_platform::HV_IDENTITY_PML4
    );
    assert_eq!(GUEST_UEFI_PF_IDENTITY_CAP, 256);
    assert_eq!(GUEST_UEFI_IRON_LINUX_PF_CR2, 0xffff_8880_7e2a_3000);
    assert_eq!(GUEST_UEFI_IRON_LINUX_PF_RIP, 0xffff_ffff_bee1_9755);
    assert_eq!(GUEST_UEFI_IRON_LINUX_CPUID_RIP, 0xffff_ffff_8408_1783);
    assert!(guest_uefi_pf_should_deliver_to_guest(GUEST_UEFI_IRON_LINUX_CPUID_RIP));
    assert!(guest_uefi_pf_is_linux_direct_map(GUEST_UEFI_IRON_LINUX_PF_CR2));
    assert!(guest_uefi_pf_is_linux_direct_map(GUEST_UEFI_LINUX_DIRECT_MAP));
    assert!(!guest_uefi_pf_is_linux_direct_map(GUEST_UEFI_IRON_PF_SIGNEXT_CR2));
    assert!(guest_uefi_pf_should_deliver_to_guest(GUEST_UEFI_IRON_LINUX_PF_RIP));
    assert!(!guest_uefi_pf_should_deliver_to_guest(0x7ee5_dbe4));
    assert!(!guest_uefi_pf_should_deliver_to_guest(GUEST_UEFI_IRON_HOLE_X_RIP));
    assert_eq!(GUEST_UEFI_LINUX_PF_ENTRY_INFO, 0x8000_0B0E);
    assert_eq!(guest_uefi_linux_pf_entry_info(), 0x8000_0B0E);
    assert_eq!(guest_uefi_linux_pf_entry_info() & 0xff, 14);
    assert_eq!(
        (guest_uefi_linux_pf_entry_info() >> 8) & 7,
        GUEST_UEFI_INTR_TYPE_HW_EXCEPTION
    );
    assert_ne!(
        guest_uefi_linux_pf_entry_info() & GUEST_UEFI_INTR_DELIVER_CODE,
        0
    );
    assert_ne!(
        guest_uefi_linux_pf_entry_info() & GUEST_UEFI_INTR_INFO_VALID,
        0
    );
    assert!(guest_uefi_linux_pf_blocks_irq(GUEST_UEFI_IRON_LINUX_PF_CR2));
    assert!(!guest_uefi_linux_pf_blocks_irq(0));
    assert!(guest_uefi_linux_exc_blocks_irq(0, true));
    assert!(!guest_uefi_linux_exc_blocks_irq(0, false));
    assert_eq!(
        guest_uefi_linux_exception_bitmap(),
        crate::vmx::fields::LINUX_EXCEPTION_BITMAP
    );
    assert_eq!(guest_uefi_linux_exception_bitmap() & (1 << 14), 0);
    assert_eq!(guest_uefi_linux_exception_bitmap() & (1 << 6), 0);
    assert_eq!(guest_uefi_linux_exception_bitmap() & (1 << 13), 0);
    assert_ne!(guest_uefi_linux_exception_bitmap() & (1 << 8), 0);
    assert_eq!(guest_uefi_hw_exception_entry_info(6, false), 0x8000_0306);
    assert_eq!(guest_uefi_hw_exception_entry_info(13, true), 0x8000_0B0D);
    assert_eq!(GUEST_UEFI_INTR_TYPE_NMI, 2);
    assert_eq!(guest_uefi_nmi_entry_info(), 0x8000_0202);
    assert_ne!(guest_uefi_nmi_entry_info(), guest_uefi_hw_exception_entry_info(2, false));
    assert!(guest_uefi_linux_nmi_should_inject(true, 2));
    assert!(!guest_uefi_linux_nmi_should_inject(false, 2));
    assert!(!guest_uefi_linux_nmi_should_inject(true, 8));
    assert!(!guest_uefi_pf_should_identity_map(0, GUEST_UEFI_IRON_LINUX_PF_CR2));
    assert!(guest_uefi_pf_should_identity_map(0, GUEST_UEFI_IRON_PF_CR2));
    assert_eq!(guest_uefi_pf_sec_cr3(), GUEST_UEFI_HV_PML4);
    assert_ne!(guest_uefi_pf_sec_cr3(), GUEST_UEFI_MEMFD_BASE);
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("3311ff3"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("fail=alloc"));
    assert!(guest_uefi_pf_should_load_sec_cr3(0));
    assert!(!guest_uefi_pf_should_load_sec_cr3(GUEST_UEFI_MEMFD_BASE));
    assert!(guest_uefi_pf_should_rebuild_sec_cr3(GUEST_UEFI_HV_PML4));
    assert!(guest_uefi_pf_should_rebuild_sec_cr3(GUEST_UEFI_MEMFD_BASE));
    assert!(!guest_uefi_pf_should_rebuild_sec_cr3(0));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("7ea62ea"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("fail=present"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("13e8bd2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("rebuild SEC 4G"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("hide LA57"));
    assert!(guest_uefi_pf_error_is_reserved(0x9));
    assert!(!guest_uefi_pf_error_is_reserved(0));
    assert_eq!(GUEST_UEFI_IRON_PF_RSVD_CR2, 0xA027C8);
    assert_eq!(GUEST_UEFI_PF_ERR_RSVD, 8);
    assert!(guest_uefi_pf_should_identity_map(0x9, GUEST_UEFI_IRON_PF_RSVD_CR2));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xa027c8"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("err=0x9"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("101b8ec"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x1ae7078"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x30646870"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x200000"));
    assert_eq!(GUEST_UEFI_IRON_PF_HEAP_CR2, 0x1AE7078);
    assert!(guest_uefi_pf_should_identity_map(0, GUEST_UEFI_IRON_PF_HEAP_CR2));
    assert!(!guest_uefi_pf_should_identity_map(1, GUEST_UEFI_IRON_PF_CR2));
    assert!(guest_uefi_pf_should_identity_map(0, 0xFFFF_0000));
    assert_eq!(GUEST_UEFI_IRON_PF_MTRR_UC_CR2, 0x8000_0008);
    assert!(guest_uefi_pf_error_is_reserved(0xb));
    assert!(!guest_uefi_pf_should_identity_map(0xb, GUEST_UEFI_IRON_PF_MTRR_UC_CR2));
    assert!(guest_uefi_pf_should_map_mmio(0xb, GUEST_UEFI_IRON_PF_MTRR_UC_CR2));
    assert!(!guest_uefi_pf_should_identity_map(0, GUEST_UEFI_IRON_PF_MTRR_UC_CR2));
    assert_eq!(GUEST_UEFI_IRON_PF_SIGNEXT_CR2, 0xFFFF_FFFF_9680_8086);
    assert!(guest_uefi_pf_should_map_mmio(0x2, GUEST_UEFI_IRON_PF_SIGNEXT_CR2));
    assert!(!guest_uefi_pf_should_identity_map(0x2, GUEST_UEFI_IRON_PF_SIGNEXT_CR2));
    assert_eq!(guest_uefi_pf_gpa32(GUEST_UEFI_IRON_PF_SIGNEXT_CR2), 0x9680_8086);
    assert_eq!(
        crate::devices::guest_platform::HV_IDENTITY_PML4_BYTES,
        crate::vmx::guest_pt::IDENTITY_RESERVED_BYTES
    );
    assert_eq!(crate::vmx::guest_pt::IDENTITY_4G_BYTES, 0xB000);
    assert_eq!(crate::vmx::guest_pt::IDENTITY_RESERVED_BYTES, 0x1B000);
    assert_eq!(crate::vmx::guest_pt::IDENTITY_SPLIT_PT_PAGES, 16);
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("eb4b27d"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x80000008"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xc0400083"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("73576cc"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("a428202"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("identity MMIO fail"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("124c1a8"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xffffffff96808086"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("b25d75b"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x301093"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("577c9eb"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x9896808086"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xc0200000"));
    assert_eq!(GUEST_UEFI_IRON_MMIO_SCRATCH_GPA, 0x8000_0000);
    assert_eq!(GUEST_UEFI_IRON_SINK_PT_GPA, 0xC020_0000);
    assert_eq!(GUEST_UEFI_IRON_PF_TRUNC32_CR2, 0x0000_0098_9680_8086);
    assert!(guest_uefi_mmio_needs_scratch(0x8000_0008));
    assert!(guest_uefi_mmio_needs_scratch(0xC020_0000));
    assert!(guest_uefi_mmio_needs_scratch(GUEST_UEFI_IRON_PF_SIGNEXT_CR2));
    assert!(guest_uefi_mmio_needs_scratch(GUEST_UEFI_IRON_PF_TRUNC32_CR2));
    assert!(!guest_uefi_mmio_needs_scratch(0xFED0_0000));
    assert!(!guest_uefi_mmio_needs_scratch(0xFEC0_0000));
    assert!(!guest_uefi_mmio_needs_scratch(0xB000_0000));
    assert_eq!(guest_uefi_pf_gpa32(GUEST_UEFI_IRON_PF_TRUNC32_CR2), 0x9680_8086);
    assert!(guest_uefi_pf_should_map_mmio(0x2, GUEST_UEFI_IRON_PF_TRUNC32_CR2));
    assert!(guest_uefi_insn_is_poison_fill(0xAF, 0xAF, 0xAF, 0xAF));
    assert!(!guest_uefi_insn_is_poison_fill(0x4D, 0x85, 0xC9, 0x74));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("471391f"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("d757a0a"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xafafafafafafafaf"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("identity_refill_low4g_pd"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0bad45d"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xc0c00000"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xCFFF9E"));
    assert_eq!(GUEST_UEFI_MMIO_SCRATCH_SLOTS, 32);
    assert_eq!(GUEST_UEFI_IRON_SCRATCH_CAP_GPA, 0xC0C0_0000);
    assert!(guest_uefi_mmio_needs_scratch(GUEST_UEFI_IRON_SCRATCH_CAP_GPA));
    assert_eq!(GUEST_UEFI_IRON_SCRATCH_WALK_GPA, 0xC3C0_0000);
    assert!(guest_uefi_mmio_needs_scratch(GUEST_UEFI_IRON_SCRATCH_WALK_GPA));
    assert!(guest_uefi_ept_scratch_on_qual(2));
    assert!(!guest_uefi_ept_scratch_on_qual(1));
    assert!(!guest_uefi_ept_scratch_on_qual(4));
    assert!(!guest_uefi_ept_scratch_on_qual(GUEST_UEFI_IRON_EPT_QUAL_FETCH_WALK));
    assert!(guest_uefi_ept_qual_is_walk(GUEST_UEFI_IRON_EPT_QUAL_FETCH_WALK));
    assert_eq!(GUEST_UEFI_IRON_SCRATCH_FETCH_WALK_GPA, 0xC3E0_0000);
    assert!(guest_uefi_mmio_needs_scratch(GUEST_UEFI_IRON_SCRATCH_FETCH_WALK_GPA));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("5837243"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xc3c00000"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x3d00001"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("guest_uefi_ept_scratch_on_qual"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("EPT hole ro"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("da2c9c4"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xc3e00000"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x184"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x3dfffff"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("data-write only"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("f93caee"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x1ab"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("dedicated zero"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("poison fill"));
    assert!(guest_uefi_hole_ro_uses_dedicated_zero(0x3C0_0000, 0x380_0000));
    assert!(!guest_uefi_hole_ro_uses_dedicated_zero(0x380_0000, 0x380_0000));
    assert!(!guest_uefi_hole_ro_uses_dedicated_zero(0, 0x380_0000));
    assert!(guest_uefi_ept_scratch_on_qual(GUEST_UEFI_IRON_EPT_QUAL_AD_WALK));
    assert_eq!(GUEST_UEFI_IRON_HOLE_RO_HPET_RIP, 0x300001);
    assert_eq!(GUEST_UEFI_IRON_PF_WP_CR2, 0x1D1_ABB8);
    assert_eq!(GUEST_UEFI_IRON_PF_WP_RIP, 0x1DE_592);
    assert_eq!(GUEST_UEFI_IRON_PF_WP_ERR, 0x3);
    assert_eq!(GUEST_UEFI_IRON_PF_WP_PDE, 0x1C0_00E7);
    assert_eq!(GUEST_UEFI_IRON_PF_WP_SPLIT_PDE, 0x219067);
    assert!(!guest_uefi_pf_split4k_resume_already_rw());
    assert!(guest_uefi_pf_error_is_present_write(GUEST_UEFI_IRON_PF_WP_ERR));
    assert!(guest_uefi_pf_should_fix_ram_wp(
        GUEST_UEFI_IRON_PF_WP_ERR,
        GUEST_UEFI_IRON_PF_WP_CR2
    ));
    assert!(!guest_uefi_pf_should_identity_map(
        GUEST_UEFI_IRON_PF_WP_ERR,
        GUEST_UEFI_IRON_PF_WP_CR2
    ));
    assert!(!guest_uefi_pf_should_fix_ram_wp(0x3, 0x8000_0008));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("06b011a"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x1d1abb8"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x1de592"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x1c000e7"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("SPLIT4K"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("rep insw"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ataio=236"));
    assert!(guest_uefi_io_qual_is_string(GUEST_UEFI_IO_QUAL_REP_INSW_1F0));
    assert!(guest_uefi_io_qual_is_rep(GUEST_UEFI_IO_QUAL_REP_INSW_1F0));
    assert_eq!(io_port_from_qual(GUEST_UEFI_IO_QUAL_REP_INSW_1F0), 0x1F0);
    assert_eq!(guest_uefi_io_string_count(GUEST_UEFI_IO_QUAL_REP_INSW_1F0, 256), 256);
    assert_eq!(guest_uefi_io_string_count(GUEST_UEFI_IO_QUAL_REP_INSW_1F0, 0), 0);
    assert_eq!(
        guest_uefi_io_string_count(GUEST_UEFI_IO_QUAL_REP_INSW_1F0, GUEST_UEFI_IO_STRING_CAP + 1),
        GUEST_UEFI_IO_STRING_CAP
    );
    assert_eq!(guest_uefi_io_string_count(0x1F00008, 256), 1);
    assert_eq!(guest_uefi_io_string_advance(0x1000, 2, false), 0x1002);
    assert_eq!(guest_uefi_io_string_advance(0x1000, 2, true), 0x0FFE);
    assert!(guest_uefi_io_string_fills_ram(0x1F0));
    assert!(guest_uefi_io_string_fills_ram(0x170));
    assert!(!guest_uefi_io_string_fills_ram(0x1F7));
    assert!(guest_uefi_io_string_fills_ram(0x511));
    assert!(guest_uefi_io_string_fills_ram(0x02F8));
    assert!(guest_uefi_io_string_fills_ram(0x03F8));
    assert!(!guest_uefi_io_string_fills_ram(0x02F9));
    assert!(!guest_uefi_io_string_fills_ram(0x02FA));
    assert!(guest_uefi_fwcfg_string_fills_ram(0x511));
    assert!(!guest_uefi_fwcfg_string_fills_ram(0x510));
    assert!(guest_uefi_io_string_dest_ok(0x205f18));
    assert!(GUEST_UEFI_FWCFG_SKIP_HV_IDENTITY_PREFIX.contains("fw_cfg string skip HV identity dest="));
    assert!(GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_PREFIX.contains("fw_cfg identity overlay dest="));
    assert_eq!(GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_CAP, 16);
    let overlay_dest = GUEST_UEFI_HV_PML4 + 0x5f18;
    assert!(!guest_uefi_io_string_dest_ok(overlay_dest));
    assert!(guest_uefi_fwcfg_identity_overlay(0x511, overlay_dest, 4, false));
    assert!(!guest_uefi_fwcfg_identity_overlay(0x511, overlay_dest, 4, true));
    assert!(!guest_uefi_fwcfg_identity_overlay(0x511, overlay_dest, 17, false));
    assert!(!guest_uefi_fwcfg_identity_overlay(0x1F0, overlay_dest, 4, false));
    assert!(!guest_uefi_fwcfg_identity_overlay(0x511, 0x205f18, 4, false));
    assert!(
        u64::from(crate::devices::guest_acpi::ACPI_TABLES_LEN)
            > GUEST_UEFI_FWCFG_IDENTITY_OVERLAY_CAP
    );
    assert!(!guest_uefi_fwcfg_identity_overlay(
        0x511,
        0x205f18,
        u64::from(crate::devices::guest_acpi::ACPI_TABLES_LEN),
        false
    ));
    assert!(GUEST_UEFI_FWCFG_DEST_OK_FILL_PREFIX.contains("fw_cfg dest_ok fill dest="));
    assert_eq!(GUEST_UEFI_FWCFG_DEST_OK_FILL_LOG_CAP, 8);
    assert!(guest_uefi_fwcfg_dest_ok_fill_should_log(0));
    assert!(guest_uefi_fwcfg_dest_ok_fill_should_log(7));
    assert!(!guest_uefi_fwcfg_dest_ok_fill_should_log(8));
    assert!(guest_uefi_fwcfg_dest_ok_fill(
        0x511,
        0x205f18,
        u64::from(crate::devices::guest_acpi::ACPI_TABLES_LEN),
        false
    ));
    assert!(guest_uefi_fwcfg_dest_ok_fill(
        0x511,
        0x205f18,
        u64::from(crate::devices::guest_acpi::ACPI_LOADER_LEN),
        false
    ));
    assert!(!guest_uefi_fwcfg_dest_ok_fill(0x511, 0x205f18, 4, false));
    assert!(!guest_uefi_fwcfg_dest_ok_fill(
        0x511,
        overlay_dest,
        u64::from(crate::devices::guest_acpi::ACPI_TABLES_LEN),
        false
    ));
    assert!(!guest_uefi_fwcfg_dest_ok_fill(
        0x1F0,
        0x205f18,
        u64::from(crate::devices::guest_acpi::ACPI_TABLES_LEN),
        false
    ));
    assert!(!guest_uefi_fwcfg_dest_ok_fill(
        0x511,
        0x205f18,
        u64::from(crate::devices::guest_acpi::ACPI_TABLES_LEN),
        true
    ));
    {
        // Nested 1e0f4a7 dest is now ordinary RAM. Overlay cannot hold
        // etc/acpi/tables; dest_ok fill must. PEI dest holds ACPI tables.
        crate::devices::ide_cdrom::reset();
        crate::devices::guest_platform::reset();
        let extra = crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES
            + crate::devices::ide_cdrom::ISO_SECTOR;
        let mut iso = vec![0u8; extra];
        crate::devices::ide_cdrom::write_placeholder_iso(
            &mut iso[..crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES],
        );
        assert!(crate::devices::ide_cdrom::present(&iso, 9));
        let n = crate::devices::guest_acpi::ACPI_TABLES_LEN as usize;
        let dest = 0x205f18usize;
        let mut blob = vec![0u8; n];
        let _ = crate::devices::guest_platform::io(
            0x510,
            false,
            2,
            u64::from(crate::devices::guest_acpi::FW_CFG_ACPI_TABLES_SEL),
        );
        for i in 0..n {
            blob[i] = crate::devices::guest_platform::io(0x511, true, 1, 0) as u8;
        }
        assert_eq!(&blob[..4], b"RSDT");
        let mut ram = vec![0u8; dest + n];
        assert!(write_low_ram_bytes(&mut ram, dest as u64, &blob));
        assert_eq!(&ram[dest..dest + 4], b"RSDT");
        assert_eq!(
            ram[dest],
            crate::devices::guest_acpi::acpi_tables_byte(0)
        );
        crate::devices::ide_cdrom::reset();
        crate::devices::guest_platform::reset();
    }
    {
        // ZONE_FSEG AllocateMaxAddress dest is conventional 640KiB, not
        // PEI stack 0x205f18 and not ZONE_HIGH leftover. FSEG dest holds
        // ACPI tables.
        crate::devices::ide_cdrom::reset();
        crate::devices::guest_platform::reset();
        let extra = crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES
            + crate::devices::ide_cdrom::ISO_SECTOR;
        let mut iso = vec![0u8; extra];
        crate::devices::ide_cdrom::write_placeholder_iso(
            &mut iso[..crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES],
        );
        assert!(crate::devices::ide_cdrom::present(&iso, 9));
        let n = crate::devices::guest_acpi::ACPI_TABLES_LEN as usize;
        let dest = 0x9E000usize;
        assert!(dest < crate::devices::guest_platform::E820_VGA_BASE as usize);
        assert!(dest + n <= crate::devices::guest_platform::E820_VGA_BASE as usize);
        assert!(guest_uefi_io_string_dest_ok(dest as u64));
        assert!(guest_uefi_fwcfg_dest_ok_fill(
            0x511,
            dest as u64,
            n as u64,
            false
        ));
        assert!(!guest_uefi_fwcfg_identity_overlay(
            0x511,
            dest as u64,
            n as u64,
            false
        ));
        let mut blob = vec![0u8; n];
        let _ = crate::devices::guest_platform::io(
            0x510,
            false,
            2,
            u64::from(crate::devices::guest_acpi::FW_CFG_ACPI_TABLES_SEL),
        );
        for i in 0..n {
            blob[i] = crate::devices::guest_platform::io(0x511, true, 1, 0) as u8;
        }
        assert_eq!(&blob[..4], b"RSDT");
        let mut ram = vec![0u8; dest + n];
        assert!(write_low_ram_bytes(&mut ram, dest as u64, &blob));
        assert_eq!(&ram[dest..dest + 4], b"RSDT");
        crate::devices::ide_cdrom::reset();
        crate::devices::guest_platform::reset();
    }
    assert!(!guest_uefi_fwcfg_identity_overlay(0x511, 0x100000, 4, false));
    {
        let mut ram = vec![0u8; (GUEST_UEFI_HV_PML4
            + crate::devices::guest_platform::HV_IDENTITY_PML4_BYTES)
            as usize];
        let d = overlay_dest as usize;
        ram[d] = 0xAA;
        ram[d + 1] = 0xBB;
        ram[d + 2] = 0xCC;
        ram[d + 3] = 0xDD;
        let mut saved = [0u8; 4];
        assert!(guest_uefi_fwcfg_identity_overlay_apply(
            &mut ram,
            overlay_dest,
            b"QEMU",
            &mut saved
        ));
        assert_eq!(&saved, &[0xAA, 0xBB, 0xCC, 0xDD]);
        assert_eq!(&ram[d..d + 4], b"QEMU");
        assert!(guest_uefi_fwcfg_identity_overlay_restore(
            &mut ram, overlay_dest, &saved
        ));
        assert_eq!(&ram[d..d + 4], &[0xAA, 0xBB, 0xCC, 0xDD]);
        let mut tmp = [0u8; 4];
        assert!(copy_low_ram_bytes(&ram, overlay_dest, &mut tmp));
        assert!(write_low_ram_bytes(&mut ram, overlay_dest, b"QEMU"));
    }
    assert!(guest_uefi_io_string_dest_ok(0x100000));
    assert!(guest_uefi_io_string_dest_ok(0x7bddd000));
    assert!(!guest_uefi_io_string_fills_ram(0xCF8));
    crate::devices::ide_cdrom::reset();
    assert!(crate::devices::ide_cdrom::present_placeholder());
    crate::devices::ide_cdrom::pci_write_addr(crate::devices::ide_cdrom::pci_config_addr() | 0x10);
    crate::devices::ide_cdrom::pci_write_data(0xCFC, 4, 0xC000);
    assert!(guest_uefi_io_string_fills_ram(0xC000));
    assert!(!guest_uefi_io_string_fills_ram(0xC007));
    crate::devices::ide_cdrom::reset();
    assert_eq!(guest_uefi_io_addr_reg(0x1_0000_1234, false), 0x1234);
    assert_eq!(guest_uefi_io_addr_reg(0x1_0000_1234, true), 0x1_0000_1234);
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("1e0f4a7"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x511"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x205f18"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ATA-only"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("fw_cfg IoReadFifo8"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("skip HV identity PML4 dest"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("fw_cfg string skip HV identity dest="));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("fw_cfg identity overlay"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("HV identity PML4 0x400000"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PEI dest holds ACPI tables"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("fw_cfg dest_ok fill dest="));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("dest_ok fill log cap 8"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ACPI tables ZONE_FSEG"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("FSEG dest holds ACPI tables"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux-line ata_piix blacklist"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux-line piix_init blacklist"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("FADT FACS"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flashcruzer reject 2d6b109 dest skip"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("auto-answer / # without login"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("product ISO POST_DXE_TAIL skip"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("emergency mount+exit"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux-line usbdelay"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("io string (rep insb)"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xAF00 PM timer"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("tick port="));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash 084430f"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash 5c0f7a2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash 2ae4544"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 2ae4544"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xB000 dword timer"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware PIC before GSI 2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("HLT stall quiet tick"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("HLT stall quiet tick print-only"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware HLT ignores TPR"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware HLT stall waits for IRQ"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware virtual-wire PIC"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware virtual-wire AEOI"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware virtual-wire GSI 2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware HLT force IF"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware HLT skip after inject"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware HLT activity active"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware LAPIC timer expiry"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("IOAPIC I/O over PIT"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware virtual-wire GSI 14"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("product ISO fw_cfg bootorder virtio-iso scsi@3 first"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("product ISO fw_cfg bootorder El Torito ide@ first"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 56f31d3"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash d61dc7e"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 5c0f7a2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash ea30da1"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash 56f31d3"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash 90da03d"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash e70a295"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash 77f5866"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash 5227ad9"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware arm ATA GSI 14"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash 489d938"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash bce5bbb"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash eaa580d"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash 12926eb"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 eaa580d"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash 0bb06a2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash 30b78a0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash 8e581c7"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash d7d63ca"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash e4faceb"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash a14223f"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash 3b7bbac"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 3b7bbac"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 e4faceb"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 d7d63ca"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware OVMF ATA vector"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not clobber IOAPIC ATA vector"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not inject leftover 0x2E"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not clobber PIC ICW2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PIC ATA vector follows ICW2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware HLT insn_len 0 skip"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 8e581c7"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 30b78a0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 0bb06a2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 12926eb"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware PIT one-shot after first wake"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 24c5fa6"));
    assert!(
        E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 24c5fa6 HLT wait-for-irq then PIT livelock")
    );
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware HLT skip after PIT one-shot"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 e3cbfa5"));
    assert!(
        E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 e3cbfa5 PIT one-shot then HLT hang")
    );
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 21dc562"));
    assert!(
        E5_OVMF_VMLAUNCH_RESIDUAL_NOTE
            .contains("iron COM2 21dc562 HLT skip after PIT one-shot then same CpuSleep")
    );
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("Stage 46 IDE pci cmdwr"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 184ee61"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 184ee61 cmdwr=6 wr=0x0 pcicmd=0x1"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("honor IDE pci cmd (no OR 0x0001)"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 abba969"));
    assert!(
        E5_OVMF_VMLAUNCH_RESIDUAL_NOTE
            .contains("iron COM2 abba969 honor pcicmd=0 wr=0 cmdwr=6 ataio=0")
    );
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("print IDE pci cmdwr seq"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 060c504"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 060c504 seq=0,0,0,0,0,0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("EnableAttributes 0x0005 after write-0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 c144001"));
    assert!(
        E5_OVMF_VMLAUNCH_RESIDUAL_NOTE
            .contains("iron COM2 c144001 EnableAttributes pcicmd=0x5 still ataio=0")
    );
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("print last PCI CF8 on HLT"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 61991be"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 61991be HLT cf8=0x0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("print last enabled CF8"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 5de9e1c"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 5de9e1c HLT cf8en=0x80004008"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("print last IDE CF8"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 7ba1ccf"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 7ba1ccf HLT cf8ide=0x80000930"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("print last IDE ROM BAR write"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 118edcf"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 118edcf HLT romwr=0xfffffffe"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("product ISO hides duplicate slot0 IDE"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 27eda8c"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 27eda8c hide-slot0 still ataio=0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("print HLT retaddr"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 2d4ab51 HLT ret=0x7ff0e055 still ataio=0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 2d4ab51"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware ConIn CR"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 6c4bfde ConIn CR still ataio=0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 6c4bfde"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("print HLT callsite"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 0b770cd HLT rethx=0xe056ff41b84d8b48 still ataio=0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 0b770cd"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware WaitForEvent return"));
    assert_eq!(guest_uefi_cpusleep_retaddr(0x7F03_FBE5, true), 0x7F03_FBE5);
    assert_eq!(guest_uefi_cpusleep_retaddr(0x1_0000_1234, false), 0x1234);
    assert_eq!(last_hlt_retaddr(), 0);
    assert_eq!(guest_uefi_cpusleep_callsite([0xe8, 0x12, 0x34, 0x56, 0x78, 0x90, 0x90, 0x90]), 0x9090_9078_5634_12e8);
    assert_eq!(last_hlt_callsite(), 0);
    assert_eq!(GUEST_UEFI_WFE_HLT_RET, 0x7ff0_e055);
    assert_eq!(GUEST_UEFI_WFE_CALLSITE, 0xe056_ff41_b84d_8b48);
    assert_eq!(
        guest_uefi_cpusleep_callsite([0x48, 0x8b, 0x4d, 0xb8, 0x41, 0xff, 0x56, 0xe0]),
        GUEST_UEFI_WFE_CALLSITE
    );
    assert!(guest_uefi_waitforevent_force_return(true, true, 0, false, 0x7ff0_e055));
    assert!(!guest_uefi_waitforevent_force_return(true, true, 0, false, 0x7f01_fc0f));
    assert!(!guest_uefi_waitforevent_force_return(true, true, 0, true, 0x7ff0_e055));
    assert_eq!(GUEST_UEFI_WFE_CALLER, 0x7fef_fe28);
    assert_eq!(GUEST_UEFI_ZEROMEM_EPT_RIP, 0x7ec8_f6ff);
    assert_eq!(GUEST_UEFI_ZEROMEM_FILL_CAP, 16 * 1024 * 1024);
    assert!(GUEST_UEFI_ZEROMEM_EPT_PREFIX.contains("firmware ZeroMem ept gpa=0x"));
    assert!(guest_uefi_firmware_zeromem_insn([0x31, 0xc0, 0x31, 0xff, 0x89, 0x03]));
    assert!(!guest_uefi_firmware_zeromem_insn([0x0f, 0xa2, 0x00, 0x00, 0x00, 0x00]));
    assert!(guest_uefi_firmware_zeromem_ept(true, true, 0, true, 0x7ec8_f6ff));
    assert!(!guest_uefi_firmware_zeromem_ept(true, true, 0, false, 0x7ec8_f6ff));
    assert!(!guest_uefi_firmware_zeromem_ept(true, true, 1, true, 0x7ec8_f6ff));
    assert!(!guest_uefi_firmware_zeromem_ept(true, true, 0, true, 0x7f01_fc0f));
    assert!(guest_uefi_firmware_zeromem_dest_ok(0x7ec8_0000, 4096));
    assert!(!guest_uefi_firmware_zeromem_dest_ok(0, 4096));
    assert!(!guest_uefi_firmware_zeromem_dest_ok(0x7ec8_0000, GUEST_UEFI_ZEROMEM_FILL_CAP + 1));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware ZeroMem ept fill"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 e0d5c55"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 e0d5c55 WaitForEvent return caller=0x7feffe28"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 c8d504d"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware WFE preempt skip"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 c8d504d ZeroMem ept fill never printed"));
    assert!(GUEST_UEFI_WFE_PREEMPT_SKIP_PREFIX.contains("firmware WFE preempt skip len="));
    let noskip = [
        0xf3, 0x0f, 0x1e, 0xfa, 0x48, 0x83, 0x3d, 0x4c, 0x9b, 0x00, 0x00, 0x04, 0x48, 0xb8,
    ];
    assert_eq!(preempt_deadloop_skip_len(&noskip), 0);
    assert_eq!(
        guest_uefi_firmware_wfe_preempt_skip_len(true, true, 0, true, &noskip),
        12
    );
    assert_eq!(
        guest_uefi_firmware_wfe_preempt_skip_len(true, true, 0, false, &noskip),
        0
    );
    assert_eq!(
        guest_uefi_firmware_wfe_preempt_skip_len(true, true, 1, true, &noskip),
        0
    );
    assert_eq!(
        guest_uefi_firmware_wfe_preempt_skip_len(true, true, 0, true, &[0xf3, 0x0f, 0x1e, 0xfa]),
        4
    );
    assert_eq!(
        guest_uefi_firmware_wfe_preempt_skip_len(
            true,
            true,
            0,
            true,
            &[0x48, 0x83, 0x3d, 0x4c, 0x9b, 0x00, 0x00, 0x04]
        ),
        8
    );
    assert_eq!(
        guest_uefi_firmware_wfe_preempt_skip_len(true, true, 0, true, &[0x74, 0x6c, 0x55, 0x48]),
        0
    );
    assert_eq!(GUEST_UEFI_WFE_STATE4_RIP, 0x7ff0_e7e8);
    assert_eq!(GUEST_UEFI_WFE_STATE4_DEST, 0x7ff1_8340);
    assert_eq!(GUEST_UEFI_WFE_STATE4_VAL, 4);
    assert!(GUEST_UEFI_WFE_STATE4_POKE_PREFIX.contains("firmware WFE state4 poke dest=0x"));
    assert_eq!(
        guest_uefi_firmware_wfe_state4_dest(0x7ff0_e7e8, &noskip),
        Some(0x7ff1_8340)
    );
    assert_eq!(
        guest_uefi_firmware_wfe_state4_dest(0x7ff0_e7e8, &[0x74, 0x6c, 0x55, 0x48]),
        None
    );
    assert!(guest_uefi_firmware_wfe_state4_poke(
        true, true, 0, true, false, 0x7ff1_8340
    ));
    assert!(!guest_uefi_firmware_wfe_state4_poke(
        true, true, 0, true, true, 0x7ff1_8340
    ));
    assert!(!guest_uefi_firmware_wfe_state4_poke(
        true, true, 0, false, false, 0x7ff1_8340
    ));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 d0e44d4"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware WFE state4 poke"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 d0e44d4 WFE preempt skip len=12 rip=0x7ff0e7e8"));
    assert_eq!(GUEST_UEFI_WFE_EVENT_PF_CR2, 0xffff_ffff_ffff_ffb8);
    assert_eq!(GUEST_UEFI_WFE_EVENT_PF_RIP, 0x7ff0_e018);
    assert_eq!(GUEST_UEFI_EVENT_SIG, 0x746e_7665);
    assert!(GUEST_UEFI_WFE_EVENT_PF_PREFIX.contains("firmware WFE event #PF cr2=0x"));
    assert!(guest_uefi_pf_is_null_relative(GUEST_UEFI_WFE_EVENT_PF_CR2));
    assert!(!guest_uefi_pf_is_null_relative(GUEST_UEFI_IRON_PF_SIGNEXT_CR2));
    assert!(!guest_uefi_pf_should_map_mmio(0, GUEST_UEFI_WFE_EVENT_PF_CR2));
    assert!(guest_uefi_firmware_wfe_event_pf_insn([0x49, 0x81, 0x7e, 0xb8]));
    assert!(!guest_uefi_firmware_wfe_event_pf_insn([0xf3, 0x0f, 0x1e, 0xfa]));
    assert!(guest_uefi_firmware_wfe_event_pf(
        true, true, 0, true, true, GUEST_UEFI_WFE_EVENT_PF_CR2, GUEST_UEFI_WFE_EVENT_PF_RIP
    ));
    assert!(!guest_uefi_firmware_wfe_event_pf(
        true, true, 0, true, false, GUEST_UEFI_WFE_EVENT_PF_CR2, GUEST_UEFI_WFE_EVENT_PF_RIP
    ));
    assert!(!guest_uefi_firmware_wfe_event_pf(
        true, true, 1, true, true, GUEST_UEFI_WFE_EVENT_PF_CR2, GUEST_UEFI_WFE_EVENT_PF_RIP
    ));
    assert!(!guest_uefi_firmware_wfe_event_pf(
        true, true, 0, true, true, GUEST_UEFI_WFE_EVENT_PF_CR2, 0x1000
    ));
    assert!(guest_uefi_report_ram_should_map(GUEST_UEFI_WFE_EVENT_PF_RIP));
    assert!(guest_uefi_exit_is_page_fault(0, 0x8000_000e));
    assert!(!guest_uefi_exit_is_page_fault(0x1e, 0x8000_000e));
    assert_eq!(
        guest_uefi_firmware_wfe_event_pf_restore_bitmap(true, false, 0),
        Some(GUEST_UEFI_EXC_BITMAP_PF)
    );
    assert_eq!(
        guest_uefi_firmware_wfe_event_pf_restore_bitmap(true, true, 0),
        None
    );
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 9474ab6"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware WFE event #PF"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 9474ab6 WFE state4 poke dest=0x7ff18340"));
    assert_eq!(
        guest_uefi_waitforevent_leave(0x2000, 0x1000, 0x7f01_0000),
        Some((0x7f01_0000, 0x2010))
    );
    assert_eq!(guest_uefi_waitforevent_leave(8, 1, 0x1000), None);
    assert!(guest_uefi_firmware_conin_cr_on_hlt(true, true, 0, false));
    assert!(!guest_uefi_firmware_conin_cr_on_hlt(false, true, 0, false));
    assert!(!guest_uefi_firmware_conin_cr_on_hlt(true, false, 0, false));
    assert!(!guest_uefi_firmware_conin_cr_on_hlt(true, true, 1, false));
    assert!(!guest_uefi_firmware_conin_cr_on_hlt(true, true, 0, true));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 bce5bbb"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 489d938"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware prefer ATA IRR"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware ATA over PIC"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware force IF for inject"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 77f5866"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware arm ATA GSI 14"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 b824789"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flash b824789"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 d61dc7e"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("skip-after-inject uses pci_ready"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("product ISO HLT stall before n=16384"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware HLT skip without inject"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("firmware HLT skip after ataio"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 90da03d"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 ea30da1"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("product ISO hides PIIX IDE"));
    assert!(!guest_uefi_product_iso_pci_ready(false, true));
    assert!(guest_uefi_product_iso_pci_ready(true, false));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 daf3195"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 b26c86a"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 eac424b IRET-to-HLT"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 8e81c2e"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("iron COM2 eac424b"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 eac424b"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 c08a13d"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("do not F11 9ce65ae"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PIIX4 PM1 SCI_EN"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PM1 SCI_EN at reset"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("DSDT PCI0 _PRT"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("DSDT PCI0 _CRS"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux hides duplicate slot0 IDE"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux hides PIIX IDE"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux high-half hides PIIX"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux ATA floating bus"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x1f21193"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x1dd97d3"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x3d2be4"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("54a8708"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x219067"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("already-RW"));
    assert_eq!(GUEST_UEFI_IRON_HOLE_X_RIP, 0x27E_22D5);
    assert_eq!(GUEST_UEFI_IRON_ZERO_FILL_RIP, 0x3ED0_0001);
    assert!(guest_uefi_rip_is_hole_execute(GUEST_UEFI_IRON_HOLE_X_RIP));
    assert!(guest_uefi_rip_is_hole_execute(GUEST_UEFI_IRON_ZERO_FILL_RIP));
    assert!(!guest_uefi_rip_is_hole_execute(0x1DF1B7));
    assert!(!guest_uefi_ept_hole_ro_allows_execute());
    assert!(guest_uefi_ept_qual_is_fetch(GUEST_UEFI_IRON_EPT_QUAL_FETCH_WALK));
    assert!(guest_uefi_ept_hole_ro_on_qual(GUEST_UEFI_IRON_EPT_QUAL_FETCH_WALK));
    assert!(!guest_uefi_ept_hole_ro_on_qual(4));
    assert!(guest_uefi_ept_hole_ro_on_qual(1));
    assert!(!guest_uefi_pf_should_map_mmio(0, GUEST_UEFI_IRON_HOLE_X_RIP));
    assert!(!guest_uefi_pf_should_map_mmio(0, GUEST_UEFI_IRON_ZERO_FILL_RIP));
    assert!(!guest_uefi_pf_should_map_mmio(0, 0x3EE0_0000));
    assert!(guest_uefi_pf_should_map_mmio(0, GUEST_UEFI_IRON_EPT_PCI_HOLE_GPA));
    assert!(guest_uefi_pf_should_map_mmio(0xb, GUEST_UEFI_IRON_PF_MTRR_UC_CR2));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("19b0c11"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x27e22d5"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x3ed00001"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("R only"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("preemption while RIP"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("89c3731"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x219027"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("walk R/W"));
    assert_eq!(GUEST_UEFI_IRON_PF_WP_PML4E_RO, 0x5A6D);
    assert_eq!(GUEST_UEFI_IRON_PF_XAPIC_CR2, 0xFEE0_0020);
    assert_eq!(GUEST_UEFI_IRON_PF_XAPIC_ERR, 0x9);
    assert_eq!(GUEST_UEFI_IRON_PF_XAPIC_PDPTE, 0xC060_0083);
    assert_eq!(GUEST_UEFI_IRON_PF_XAPIC_RIP, 0x1D8_4C7);
    assert!(guest_uefi_pf_error_is_reserved(GUEST_UEFI_IRON_PF_XAPIC_ERR));
    assert!(guest_uefi_pf_should_map_mmio(
        GUEST_UEFI_IRON_PF_XAPIC_ERR,
        GUEST_UEFI_IRON_PF_XAPIC_CR2
    ));
    assert!(!guest_uefi_pf_should_identity_map(
        GUEST_UEFI_IRON_PF_XAPIC_ERR,
        GUEST_UEFI_IRON_PF_XAPIC_CR2
    ));
    assert!(!guest_uefi_pf_should_fix_ram_wp(
        GUEST_UEFI_IRON_PF_XAPIC_ERR,
        GUEST_UEFI_IRON_PF_XAPIC_CR2
    ));
    assert!(guest_uefi_pde_is_large(GUEST_UEFI_IRON_PF_XAPIC_PDPTE));
    assert!(!guest_uefi_rip_is_hole_execute(GUEST_UEFI_IRON_PF_XAPIC_RIP));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("7413554"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xfee00020"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xc0600083"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x5a6d"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("map_mmio xAPIC"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("32ee302"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("mtrr1=0x3fff80000800"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x1bdd7d3"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PAT-UC PCD+PWT"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("48c598a"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ataio=1308"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("SET FEATURES"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("edc9c3"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("pdpte2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("sibling 1GiB"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("73ed589"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("restore host XCR0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("identity_split_mtrr_uc_hole"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("software-walks"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("8df2793"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("pde8000"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PAT-UC 2-4GiB hole"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("d7bfb23"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("identity_sync_live_mtrr_uc_hole"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("pdpte3"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("1de9389"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x205067"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("44c56db"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("pat=0x0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x0007040600070406"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("HOST_IA32_PAT"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("1a93cb8"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("OSFXSR+OSXMMEXCPT"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ab25682"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x8400276"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("emulate MOV CR4"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PAT WB proved"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("guest PT WB"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("pde20"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x7010600070406"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("28f42d2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("identity_ensure_pdpt_2m"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("pde4000"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("be1b028"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("identity_clear_table_pwt_pcd"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("cap iron MAXPHYADDR 32"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("162809f"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("identity_refill_low4g_pd_keep_4k"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("1b587dd"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("identity_split_gpa0_fixed_mtrr"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("1MiB fixed-MTRR"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("TABLE_FLAGS USER"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("659e7de"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("mmio 2m keeps 4K tables"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("61f84c6"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("guest_uefi_gpa0_fixed_mtrr_split"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("84171aa"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x83 to 0xE7"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("guest_uefi_gpa0_split_now"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("5811368"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("489d118"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PCI UC [2GiB,4GiB)"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("22e0cb2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("mid-gap"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("mixed MTRR disproved"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("f9a08c9"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("LowMemory 2GiB"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("fad19b2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x7bddd000"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("lazy 2MiB WB"));
    assert_eq!(GUEST_UEFI_REPORT_RAM_SLOTS, 32);
    assert_eq!(GUEST_UEFI_IRON_REPORT_RAM_GPA, 0x7BDD_D000);
    assert_eq!(GUEST_UEFI_EPT_MT_WB, 6);
    assert!(guest_uefi_report_ram_should_map(GUEST_UEFI_IRON_REPORT_RAM_GPA));
    assert!(guest_uefi_string_ins_needs_report_ram_map(GUEST_UEFI_IRON_REPORT_RAM_GPA));
    assert!(!guest_uefi_string_ins_needs_report_ram_map(0x1000));
    assert!(!guest_uefi_string_ins_needs_report_ram_map(0x1F0_0000));
    assert!(guest_uefi_tick_should_print(256, false, false, false));
    assert!(guest_uefi_tick_should_print(16384, false, false, false));
    assert!(!guest_uefi_tick_should_print(16640, false, false, false));
    assert!(!guest_uefi_tick_should_print(17408, false, false, false));
    assert!(guest_uefi_tick_should_print(17408, true, false, false));
    assert!(guest_uefi_tick_should_print(20480, false, false, false));
    // Iron 115e5ee: linux=true used to print every 256 and split printk.
    assert!(!guest_uefi_tick_should_print(437248, true, true, false));
    assert!(!guest_uefi_tick_should_print(16640, false, true, false));
    assert!(!guest_uefi_tick_should_print(256, false, true, false));
    assert!(guest_uefi_tick_should_print(4096, false, true, false));
    assert!(guest_uefi_tick_should_print(438272, true, true, false));
    // linux earlycon quiet ticks: share suppresses every-4096 Linux ticks.
    assert!(!guest_uefi_tick_should_print(4096, false, true, true));
    assert!(!guest_uefi_tick_should_print(438272, true, true, true));
    // linux earlycon share product ISO: iso=0 must not latch share.
    assert!(!guest_uefi_linux_earlycon_share_on_linux_deliver(true, false));
    assert!(!guest_uefi_linux_earlycon_share_on_linux_deliver(false, true));
    assert!(guest_uefi_linux_earlycon_share_on_linux_deliver(true, true));
    // linux earlycon share first CPUID: iso=0 still must not latch.
    // linux earlycon share first high-half: UART printk / e820 I/O, not only CPUID.
    assert!(!guest_uefi_linux_earlycon_share_on_vmexit(0xfffc_f000, true));
    assert!(!guest_uefi_linux_earlycon_share_on_vmexit(0xffff_8880_7e2a_3000, false));
    assert!(guest_uefi_linux_earlycon_share_on_vmexit(0xffff_8880_7e2a_3000, true));
    // linux earlycon share first bootimg: identity-map `[` (iron b983ef8
    // OVMF RIP 0x7ee5dbe4) is not bit 63; iso=0 still must not latch.
    assert!(!guest_uefi_linux_earlycon_share_on_bootimg(true, false));
    assert!(!guest_uefi_linux_earlycon_share_on_bootimg(false, true));
    assert!(guest_uefi_linux_earlycon_share_on_bootimg(true, true));
    assert!(!guest_uefi_linux_earlycon_share_on_vmexit(0x7ee5_dbe4, true));
    // linux earlycon skip #PF dump: same predicate.
    // linux earlycon skip exc deliver: same predicate.
    // poll ISO-INSTALL-OK every resume: iron only.
    assert!(guest_uefi_poll_iso_install_ok(false));
    assert!(!guest_uefi_poll_iso_install_ok(true));
    assert!(guest_uefi_virtio_drain_every_resume(true), "virtio drain every resume");
    assert!(!guest_uefi_virtio_drain_every_resume(false), "iso=0 no virtio drain");
    assert_eq!(guest_uefi_linux_earlycon_drain(false), 4);
    assert_eq!(guest_uefi_linux_earlycon_drain(true), 4);
    assert_eq!(guest_uefi_linux_fixed_skip_len(&[0xF4]), 1);
    assert_eq!(guest_uefi_linux_fixed_skip_len(&[0x0F, 0xA2]), 2);
    assert_eq!(guest_uefi_linux_fixed_skip_len(&[0x0F, 0x32]), 2);
    assert_eq!(guest_uefi_linux_fixed_skip_len(&[0x0F, 0x30]), 2);
    assert_eq!(guest_uefi_linux_fixed_skip_len(&[0x0F, 0x31]), 2);
    assert_eq!(guest_uefi_linux_fixed_skip_len(&[0x0F, 0x08]), 2);
    assert_eq!(guest_uefi_linux_fixed_skip_len(&[0x0F, 0x09]), 2);
    assert_eq!(guest_uefi_linux_fixed_skip_len(&[0xF3, 0x90]), 2);
    assert_eq!(guest_uefi_linux_fixed_skip_len(&[0x0F, 0x01]), 0);
    assert_eq!(guest_uefi_linux_fixed_skip_len(&[0x0F, 0x01, 0x38]), 3);
    assert_eq!(guest_uefi_linux_fixed_skip_len(&[0x90]), 0);
    assert_eq!(guest_uefi_linux_invlpg_len(&[]), 0);
    assert_eq!(guest_uefi_linux_invlpg_len(&[0x0F, 0x01]), 0);
    assert_eq!(guest_uefi_linux_invlpg_len(&[0x0F, 0x01, 0x38]), 3);
    assert_eq!(guest_uefi_linux_invlpg_len(&[0x0F, 0x01, 0x3F]), 3);
    assert_eq!(guest_uefi_linux_invlpg_len(&[0x0F, 0x01, 0x3C, 0x24]), 4);
    assert_eq!(
        guest_uefi_linux_invlpg_len(&[0x0F, 0x01, 0x3D, 0, 0, 0, 0]),
        7
    );
    assert_eq!(guest_uefi_linux_invlpg_len(&[0x41, 0x0F, 0x01, 0x38]), 4);
    assert_eq!(guest_uefi_linux_invlpg_len(&[0x0F, 0x01, 0x78, 0x10]), 4);
    assert_eq!(guest_uefi_linux_invlpg_len(&[0x0F, 0x01, 0xF8]), 0);
    assert_eq!(guest_uefi_linux_invlpg_len(&[0x0F, 0x01, 0x10]), 0);
    assert_eq!(
        guest_uefi_linux_cpuid_msr_skip(0xffff_ffff_b808_1783, 0, &[]),
        2
    );
    assert_eq!(
        guest_uefi_linux_cpuid_msr_skip(0xffff_ffff_b808_1783, 2, &[]),
        0
    );
    assert_eq!(guest_uefi_linux_cpuid_msr_skip(0x7ee8_7e18, 0, &[]), 0);
    assert_eq!(
        guest_uefi_linux_cpuid_msr_skip(0xffff_ffff_b808_1783, 0, &[0x0F, 0xA2]),
        2
    );
    assert_eq!(
        guest_uefi_linux_cpuid_force_skip(GUEST_UEFI_IRON_LINUX_CPUID_RIP, GUEST_UEFI_IRON_LINUX_CPUID_RIP),
        2
    );
    assert_eq!(
        guest_uefi_linux_cpuid_force_skip(
            GUEST_UEFI_IRON_LINUX_CPUID_RIP,
            GUEST_UEFI_IRON_LINUX_CPUID_RIP.wrapping_add(2)
        ),
        0
    );
    assert_eq!(guest_uefi_linux_cpuid_force_skip(0x7ee8_7e18, 0x7ee8_7e18), 0);
    assert_eq!(
        guest_uefi_linux_cpuid_exit_skip(GUEST_UEFI_IRON_LINUX_CPUID_RIP),
        2
    );
    assert_eq!(guest_uefi_linux_cpuid_exit_skip(0x7ee8_7e18), 0);
    assert_eq!(GUEST_UEFI_CPUID_LEAF4_LAST_SUB, 4);
    assert_eq!(guest_uefi_filter_cpuid(4, GUEST_UEFI_CPUID_LEAF4_LAST_SUB).eax, 0);
    assert_eq!(guest_uefi_filter_cpuid(4, 0xc000_0101).eax, 0);
    assert!(guest_uefi_filter_cpuid(0, 0).eax <= GUEST_UEFI_CPUID_LEAF0_MAX);
    assert!(guest_uefi_linux_cpuid_should_log(1));
    assert!(guest_uefi_linux_cpuid_should_log(8));
    assert!(!guest_uefi_linux_cpuid_should_log(9));
    assert!(guest_uefi_linux_cpuid_should_log(16));
    assert!(guest_uefi_linux_cpuid_should_log(256));
    assert!(!guest_uefi_linux_cpuid_should_log(257));
    assert!(!guest_uefi_linux_cpuid_should_log(0));
    assert_eq!(guest_uefi_linux_hlt_skip(0xffff_ffff_b808_1783, 0, &[]), 1);
    assert_eq!(guest_uefi_linux_hlt_skip(0xffff_ffff_b808_1783, 1, &[]), 0);
    assert_eq!(guest_uefi_linux_hlt_skip(0x7ee8_7e18, 0, &[]), 0);
    assert_eq!(guest_uefi_linux_hlt_skip(0xffff_ffff_b808_1783, 0, &[0xF4]), 1);
    assert!(guest_uefi_post_cd_non_io(true, false, false));
    assert!(!guest_uefi_post_cd_non_io(true, false, true));
    assert!(!guest_uefi_post_cd_non_io(false, false, false));
    assert!(!guest_uefi_post_cd_non_io(true, true, false));
    assert_eq!(
        guest_uefi_report_ram_gpa_2m(GUEST_UEFI_IRON_REPORT_RAM_GPA),
        0x7BC0_0000
    );
    // report-RAM EPT pre-map: [32MiB, 2GiB) is 1008×2MiB (iron 113a08a PAT then quiet).
    let pre_n = GUEST_UEFI_REPORT_RAM_SLOTS + GUEST_UEFI_REPORT_RAM_PRODUCT_EXTRA;
    assert_eq!(pre_n, 1008);
    assert_eq!(guest_uefi_report_ram_premap_gpa(0, pre_n), Some(0x0200_0000));
    assert_eq!(
        guest_uefi_report_ram_premap_gpa(pre_n - 1, pre_n),
        Some(0x7FE0_0000)
    );
    assert!(guest_uefi_report_ram_premap_gpa(pre_n, pre_n).is_none());
    assert!(guest_uefi_report_ram_should_premap(true));
    assert!(!guest_uefi_report_ram_should_premap(false));
    assert_eq!(
        guest_uefi_report_ram_premap_gpa(0, GUEST_UEFI_REPORT_RAM_SLOTS),
        Some(0x0200_0000)
    );
    // RayNu-F → Linux hand-off (F6b): the kernel owns #PF/#UD/#GP; #DF still exits.
    let hb = super::guest_uefi_raynu_f_handoff_exception_bitmap();
    assert_eq!(hb & (1 << 14), 0, "#PF must not run the OVMF identity repair");
    assert_eq!(hb & (1 << 6), 0, "#UD is Linux alternatives");
    assert_eq!(hb & (1 << 13), 0, "#GP stays in the guest");
    assert_ne!(hb & (1 << 8), 0, "#DF is dumped, not silent");
    assert!(super::guest_uefi_linux_fatal_class_exc_stops(8));
    assert_eq!(hb, crate::vmx::fields::LINUX_EXCEPTION_BITMAP);
    // RayNu-F high RAM (F6-prep): only the contiguous pre-mapped prefix counts.
    let all = |i: usize| guest_uefi_report_ram_premap_gpa(i, pre_n).unwrap_or(u64::MAX);
    assert_eq!(
        guest_uefi_report_ram_premapped_contiguous_bytes(all, pre_n),
        0x8000_0000 - 0x0200_0000
    );
    assert_eq!(
        guest_uefi_report_ram_premapped_contiguous_bytes(|_| u64::MAX, pre_n),
        0
    );
    // Slot 5 unmapped (lazy) → 5 × 2 MiB, no matter what lies beyond.
    let hole = |i: usize| if i == 5 { u64::MAX } else { all(i) };
    assert_eq!(
        guest_uefi_report_ram_premapped_contiguous_bytes(hole, pre_n),
        5 * 0x20_0000
    );
    // A slot mapped at a non-pre-map GPA (iron lazy map) also ends the run.
    let moved = |i: usize| if i == 2 { 0x7BC0_0000 } else { all(i) };
    assert_eq!(
        guest_uefi_report_ram_premapped_contiguous_bytes(moved, pre_n),
        2 * 0x20_0000
    );
    assert_eq!(
        guest_uefi_report_ram_premapped_contiguous_bytes(all, GUEST_UEFI_REPORT_RAM_SLOTS),
        32 * 0x20_0000
    );
    // cpu_flush leftover per walk (iron abfb008 skip n=944 then 64 heap slots hung).
    assert_eq!(GUEST_UEFI_CPU_FLUSH_HEAP_GPA, 0x7800_0000);
    assert_eq!(GUEST_UEFI_CPU_FLUSH_LEFTOVER_PER_WALK, 2);
    assert!(!guest_uefi_cpu_flush_skip_mapped(0x0200_0000, false));
    assert!(guest_uefi_cpu_flush_skip_mapped(0x0200_0000, true));
    assert!(!guest_uefi_cpu_flush_skip_mapped(0x1000, false));
    let flush_gpa = guest_uefi_report_ram_gpa_2m(GUEST_UEFI_IRON_CPU_FLUSH_GPA);
    assert!(!guest_uefi_cpu_flush_skip_mapped(flush_gpa, false));
    assert!(guest_uefi_cpu_flush_skip_mapped(flush_gpa, true));
    assert!(!guest_uefi_cpu_flush_skip_mapped(
        guest_uefi_report_ram_gpa_2m(GUEST_UEFI_IRON_REPORT_RAM_GPA),
        false,
    ));
    assert!(guest_uefi_cpu_flush_skip_mapped(
        guest_uefi_report_ram_gpa_2m(GUEST_UEFI_IRON_REPORT_RAM_GPA),
        true,
    ));
    assert!(guest_uefi_cpu_flush_tick_scans_mapped(32));
    assert!(!guest_uefi_cpu_flush_tick_scans_mapped(1008));
    // linux unhandled nowait stop (iron 1a2544d Freeing initrd then xcr0 restore).
    assert!(!guest_uefi_linux_guest_active(false, false, false));
    assert!(guest_uefi_linux_guest_active(true, false, false));
    assert!(guest_uefi_linux_guest_active(false, true, false));
    assert!(guest_uefi_linux_guest_active(false, false, true));
    assert!(!guest_uefi_linux_unhandled_should_skip(false, 3));
    assert!(!guest_uefi_linux_unhandled_should_skip(true, 0));
    assert!(!guest_uefi_linux_unhandled_should_skip(true, 16));
    assert!(guest_uefi_linux_unhandled_should_skip(true, 3));
    assert!(guest_uefi_linux_unhandled_try_skip(true, 0, 29));
    assert!(!guest_uefi_linux_unhandled_try_skip(true, 0, 2), "triple fault still stops");
    assert!(!guest_uefi_linux_unhandled_try_skip(false, 0, 29));
    assert_eq!(guest_uefi_linux_mov_dr_len(&[0x0F, 0x23, 0xC0]), 3);
    assert_eq!(guest_uefi_linux_mov_dr_len(&[0x0F, 0x21, 0xC0]), 3);
    assert_eq!(guest_uefi_linux_mov_dr_len(&[0x4C, 0x0F, 0x23, 0xC0]), 4);
    assert_eq!(guest_uefi_linux_mov_dr_len(&[]), 0);
    assert_eq!(guest_uefi_linux_fixed_skip_len(&[0x0F, 0x23, 0xC0]), 3);
    assert_eq!(virtio_mmio_retry_decode_len(16, 0), 15, "linux MMIO decode retry");
    assert_eq!(virtio_mmio_retry_decode_len(4, 7), 4, "insn_len longer than peek");
    assert_eq!(virtio_mmio_retry_decode_len(8, 3), 0, "first decode already had len");
    assert_eq!(virtio_mmio_retry_decode_len(0, 0), 0);
    assert_eq!(virtio_mmio_eax_fallback_len(true, 0, 0), 3, "linux EAX fallback skip 3");
    assert_eq!(virtio_mmio_eax_fallback_len(false, 0, 0), 0, "iso=0 decode fail still stops");
    assert_eq!(virtio_mmio_eax_fallback_len(true, 0, 6), 6);
    assert_eq!(virtio_mmio_eax_fallback_len(true, 4, 0), 4);
    assert_eq!(virtio_mmio_eax_fallback_len(true, 16, 0), 0, "do not skip 16-byte peek");
    assert_eq!(virtio_mmio_eax_fallback_size(0x14), 1, "virtio MMIO eax fallback size");
    assert_eq!(virtio_mmio_eax_fallback_size(0x18), 2);
    assert_eq!(virtio_mmio_eax_fallback_size(0x00), 4);
    assert!(virtio_mmio_eax_fallback(true, 0, 3));
    assert!(virtio_mmio_eax_fallback(true, 4, 6));
    assert!(virtio_mmio_eax_fallback(true, 0, 0), "linux EAX fallback skip 3");
    assert!(!virtio_mmio_eax_fallback(false, 0, 3), "iso=0 decode fail still stops");
    assert!(!virtio_mmio_eax_fallback(false, 0, 0), "iso=0 decode fail still stops");
    assert!(guest_uefi_virtio_bar_overlaps_scratch(0x8000_1000), "virtio BAR trap over scratch");
    assert!(guest_uefi_virtio_bar_overlaps_scratch(0x8000_0000));
    assert!(!guest_uefi_virtio_bar_overlaps_scratch(0xFE00_0000));
    assert!(guest_uefi_virtio_bar_should_trap(0x8000_1000));
    assert!(!guest_uefi_virtio_bar_should_trap(0));
    assert!(guest_uefi_virtio_mmio_raises_pit(true, true), "virtio MMIO raises PIT");
    assert!(!guest_uefi_virtio_mmio_raises_pit(false, true), "iso=0 firmware no extra PIT");
    assert!(!guest_uefi_virtio_mmio_raises_pit(true, false));
    assert!(
        guest_uefi_linux_virtio_mmio_raises_pit(true, true, true),
        "linux virtio MMIO PIT until DRIVER_OK"
    );
    assert!(
        !guest_uefi_linux_virtio_mmio_raises_pit(true, true, false),
        "after DRIVER_OK virtio MMIO does not raise unpaced PIT"
    );
    assert!(!guest_uefi_linux_virtio_mmio_raises_pit(false, true, true));
    assert!(guest_uefi_virtio_mmio_polls_lapic(true, true), "virtio MMIO polls lapic");
    assert!(!guest_uefi_virtio_mmio_polls_lapic(false, true), "iso=0 firmware no extra lapic poll");
    assert!(!guest_uefi_virtio_mmio_polls_lapic(true, false));
    assert!(
        guest_uefi_linux_idle_polls_lapic(true, true),
        "installed-disk poll_idle still polls the LAPIC timer"
    );
    assert!(!guest_uefi_linux_idle_polls_lapic(false, true));
    assert!(!guest_uefi_linux_idle_polls_lapic(true, false));
    assert!(!guest_uefi_linux_io_raises_pit(true, true), "linux I/O does not raise PIT (iron MADT stop)");
    assert!(!guest_uefi_linux_io_raises_pit(false, true), "iso=0 firmware no extra I/O PIT");
    assert!(!guest_uefi_linux_io_raises_pit(true, false));
    // Iron `c815ccc` / `34078335291`: `restore host xcr0 reason=0x1e` is
    // EXIT_REASON_IO_INSTRUCTION (30), not XSETBV (55). leave_to_e4 always
    // prints LAST_EXIT_REASON next to the XCR0 restore.
    assert_eq!(crate::vmx::fields::EXIT_REASON_IO_INSTRUCTION, 0x1e);
    assert_eq!(crate::vmx::fields::EXIT_REASON_XSETBV, 0x37);
    assert!(
        guest_uefi_linux_preempt_deadloop_noskip(true, true),
        "linux preempt deadloop noskip"
    );
    assert!(
        !guest_uefi_linux_preempt_deadloop_noskip(false, true),
        "iso=0 firmware still skips CpuDeadLoop"
    );
    assert!(!guest_uefi_linux_preempt_deadloop_noskip(true, false));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio BAR trap over scratch"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PIIX3 ISA BAR RAZ"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("packed virtio common cfg"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio MMIO raises PIT"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio MMIO off="));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio MMIO eax fallback size"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("packed virtio common cfg write"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio MMIO polls lapic"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux I/O does not raise PIT (iron MADT stop)"));
    assert!(super::GUEST_UEFI_SRC.contains("linux I/O does not raise PIT (iron MADT stop)"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux xAPIC EPT insn_len 0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux preempt deadloop noskip"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIT prefer once"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIT prefer until DRIVER_OK"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIT once after DRIVER_OK"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux HLT PIT during apk"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIT after DRIVER_OK until login"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux UART PIT during apk"));
    assert!(guest_uefi_linux_prefer_pit_during_apk(true) == false);
    crate::devices::guest_irq::reset();
    assert!(guest_uefi_linux_prefer_pit_during_apk(false));
    crate::devices::guest_irq::reset();
    assert!(guest_uefi_linux_hlt_prefer_pit_during_apk(true, true, false, true));
    assert!(!guest_uefi_linux_hlt_prefer_pit_during_apk(true, true, false, false));
    assert!(!guest_uefi_linux_hlt_prefer_pit_during_apk(true, true, true, true));
    assert!(guest_uefi_linux_uart_prefer_pit_during_apk(true, false, true));
    assert!(!guest_uefi_linux_uart_prefer_pit_during_apk(true, false, false));
    assert!(!guest_uefi_linux_uart_prefer_pit_during_apk(false, false, true));
    assert!(guest_uefi_linux_prefer_pit_hold(false, true, true, true), "linux PIT hold until login");
    crate::devices::guest_irq::reset();
    assert!(!guest_uefi_linux_prefer_pit_hold(false, true, false, false), "linux PIT after virtio probe");
    assert!(!guest_uefi_linux_prefer_pit_hold(true, true, false, false));
    assert!(guest_uefi_linux_prefer_pit_hold(true, true, true, false));
    assert!(!guest_uefi_linux_prefer_pit_hold(false, false, true, true));
    assert!(guest_uefi_linux_pit_jiffies_now(false, true, true, true), "linux PIT hold after DRIVER_OK");
    assert!(!guest_uefi_linux_pit_jiffies_now(true, true, false, false));
    assert!(guest_uefi_linux_raise_pit_on_resume(true, false, true, true), "linux PIT raise on overlay resume");
    assert!(
        !guest_uefi_linux_raise_pit_on_resume(false, true, true, false),
        "linux PIT raise after DRIVER_OK not probe"
    );
    assert!(!guest_uefi_linux_raise_pit_on_resume(true, true, false, false));
    assert!(!guest_uefi_linux_raise_pit_on_resume(false, false, false, false));
    assert!(guest_uefi_linux_pit_resume_elapsed(0, 0, LINUX_PIT_RESUME_MIN_TSC));
    assert!(!guest_uefi_linux_pit_resume_elapsed(1, 1, LINUX_PIT_RESUME_MIN_TSC));
    assert!(guest_uefi_linux_pit_resume_elapsed(
        LINUX_PIT_RESUME_MIN_TSC,
        0,
        LINUX_PIT_RESUME_MIN_TSC
    ));
    assert!(guest_uefi_linux_pit_resume_elapsed(2_000_001, 1, LINUX_PIT_RESUME_MIN_TSC));
    assert!(guest_uefi_linux_raise_pit_on_resume_due(
        true,
        true,
        LINUX_PIT_RESUME_MIN_TSC,
        0,
        LINUX_PIT_RESUME_MIN_TSC
    ));
    assert!(
        !guest_uefi_linux_raise_pit_on_resume_due(true, true, 100, 1, LINUX_PIT_RESUME_MIN_TSC),
        "linux PIT resume paced"
    );
    assert!(!guest_uefi_linux_raise_pit_on_resume_due(
        true,
        false,
        LINUX_PIT_RESUME_MIN_TSC,
        0,
        LINUX_PIT_RESUME_MIN_TSC
    ));
    assert_eq!(LINUX_PIT_RESUME_MIN_TSC, 2_000_000, "linux PIT resume min tsc");
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIT hold until login"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIT raise on overlay resume"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIT raise after DRIVER_OK not probe"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIT resume paced"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIT resume min tsc"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIT after virtio probe"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIT hold after DRIVER_OK"));
    assert!(!guest_uefi_linux_hlt_uart_after_driver_ok(true, true, false, true));
    assert!(guest_uefi_linux_hlt_uart_after_driver_ok(true, true, false, false));
    assert!(!guest_uefi_linux_hlt_uart_after_driver_ok(true, true, true, false));
    assert!(!guest_uefi_linux_hlt_uart_after_driver_ok(false, true, false, false));
    assert!(!guest_uefi_installer_console_quiet(false, 9000));
    assert!(!guest_uefi_installer_console_quiet(true, 8191));
    assert!(guest_uefi_installer_console_quiet(true, 8192));
    assert!(!guest_uefi_virtio_mmio_notify_quiet(true, 1023, 0x300));
    assert!(guest_uefi_virtio_mmio_notify_quiet(true, 1024, 0x300));
    assert!(guest_uefi_virtio_mmio_notify_quiet(true, 5828, 0x100));
    assert!(!guest_uefi_virtio_mmio_notify_quiet(true, 5828, 0x14));
    assert!(!guest_uefi_virtio_mmio_notify_quiet(false, 5828, 0x300));
    assert!(guest_uefi_virtio_mmio_heartbeat(0));
    assert!(guest_uefi_virtio_mmio_heartbeat(31));
    assert!(guest_uefi_virtio_mmio_heartbeat(64));
    assert!(!guest_uefi_virtio_mmio_heartbeat(65));
    assert!(guest_uefi_virtio_mmio_heartbeat(1280), "virtio MMIO heartbeat 64");
    assert!(!guest_uefi_virtio_mmio_heartbeat(1281));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio MMIO heartbeat 64"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux HLT UART after DRIVER_OK"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("UART reassert RX not THRE"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio drain every resume"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux virtio DRIVER_OK"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("product ISO fw_cfg ACPI MADT (iso=0 named files stay 3)"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIC before LAPIC"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIC IRQ0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("MADT IRQ0 ISO GSI 2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PIT skips IOAPIC pin 0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux GSI 2 before PIC"));
    assert!(guest_uefi_pit_skips_ioapic_pin0());
    assert!(guest_uefi_linux_gsi2_before_pic(true));
    assert!(!guest_uefi_linux_gsi2_before_pic(false));
    assert!(guest_uefi_linux_pic_before_lapic(true, false));
    assert!(!guest_uefi_linux_pic_before_lapic(true, true));
    assert!(!guest_uefi_linux_pic_before_lapic(false, false));
    assert!(
        guest_uefi_linux_pic_before_leftover_gsi2(true, true, false),
        "linux PIC before leftover GSI 2"
    );
    assert!(!guest_uefi_linux_pic_before_leftover_gsi2(true, true, true));
    assert!(!guest_uefi_linux_pic_before_leftover_gsi2(false, true, false));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIC before leftover GSI 2"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIT hold UART not virtio"));
    assert!(
        guest_uefi_linux_reassert_virtio_intx(true, true, true),
        "linux virtio INTx reassert"
    );
    assert!(!guest_uefi_linux_reassert_virtio_intx(true, true, false));
    assert!(!guest_uefi_linux_reassert_virtio_intx(false, true, true));
    assert!(!guest_uefi_linux_reassert_virtio_intx(true, false, true));
    assert!(guest_uefi_linux_virtio_pic_vec(0x2b), "linux virtio PIC 11");
    assert!(guest_uefi_linux_virtio_pic_vec(0x3b), "linux x86_64 IRQ11 0x3b");
    assert!(!guest_uefi_linux_virtio_pic_vec(0x20));
    assert!(guest_uefi_linux_timer_before_virtio_pic(true, true));
    assert!(!guest_uefi_linux_timer_before_virtio_pic(true, false));
    assert!(!guest_uefi_linux_timer_before_virtio_pic(false, true));
    assert!(super::GUEST_UEFI_SRC.contains("take_timer_vector"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux virtio INTx reassert"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux virtio PIC 11"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux virtio PIC level INTx"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIC IRQ11 unmask"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIC IRQ0 vec 0x30"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIC IRQ11 yield PIT"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIC IRQ11 yield until mount"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux PIC IRQ11 yield 3 after mount"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux virtio MMIO PIT until DRIVER_OK"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio drain without notify"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio drain FLUSH"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio chain all segs"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio used idx"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio drain on ISR"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio stall dump"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio GET_ID"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio shared INTx"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio shared INTx hold"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio stall dump again"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio MMIO heartbeat kick"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio stall dump PIT"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio stall dump INTx"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio stall dump notify reset"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio stall dump PIT hold"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio stall dump PIT paced"));
    assert!(
        guest_uefi_virtio_drain_on_isr(false),
        "virtio drain on ISR"
    );
    assert!(!guest_uefi_virtio_drain_on_isr(true));
    assert!(
        guest_uefi_virtio_stall_dump(4_000_000_001, 1, false),
        "virtio stall dump"
    );
    assert!(!guest_uefi_virtio_stall_dump(4_000_000_001, 1, true));
    assert!(!guest_uefi_virtio_stall_dump(4_000_000_000, 1, false));
    assert!(guest_uefi_virtio_stall_dump_hold_for_usb_lun(true, false));
    assert!(guest_uefi_virtio_stall_dump_hold_for_usb_lun(true, true));
    assert!(!guest_uefi_virtio_stall_dump_hold_for_usb_lun(false, false));
    assert!(!guest_uefi_virtio_stall_dump_ready(4_000_000_001, 1, false, true));
    assert!(guest_uefi_virtio_stall_dump_ready(4_000_000_001, 1, false, false));
    assert!(
        guest_uefi_virtio_stall_dump_reset_on_mmio(true),
        "virtio stall dump again"
    );
    assert!(!guest_uefi_virtio_stall_dump_reset_on_mmio(false));
    assert!(
        guest_uefi_virtio_stall_dump_reset_on_notify(0x300, true),
        "virtio stall dump notify reset"
    );
    assert!(
        guest_uefi_virtio_stall_dump_reset_on_notify(0x50, true),
        "virtio stall dump notify reset"
    );
    assert!(
        guest_uefi_virtio_stall_dump_reset_on_notify(0x64, true),
        "virtio stall dump notify reset"
    );
    assert!(
        !guest_uefi_virtio_stall_dump_reset_on_notify(0x100, true),
        "virtio stall dump notify reset"
    );
    assert!(!guest_uefi_virtio_stall_dump_reset_on_notify(0x100, false));
    assert!(!guest_uefi_virtio_stall_dump_reset_on_notify(0x300, false));
    assert!(
        guest_uefi_virtio_stall_dump_pit(true),
        "virtio stall dump PIT"
    );
    assert!(!guest_uefi_virtio_stall_dump_pit(false));
    assert!(
        guest_uefi_virtio_stall_dump_pit_hold(true, true),
        "virtio stall dump PIT hold"
    );
    assert!(!guest_uefi_virtio_stall_dump_pit_hold(true, false));
    assert!(!guest_uefi_virtio_stall_dump_pit_hold(false, true));
    assert!(
        guest_uefi_virtio_stall_dump_pit_paced(true, true),
        "virtio stall dump PIT paced"
    );
    assert!(!guest_uefi_virtio_stall_dump_pit_paced(true, false));
    assert!(!guest_uefi_virtio_stall_dump_pit_paced(false, true));
    assert!(
        !guest_uefi_virtio_stall_dump_frozen(1),
        "virtio stall dump frozen"
    );
    assert!(
        guest_uefi_virtio_stall_dump_frozen(2),
        "virtio stall dump frozen"
    );
    // virtio stall probe: samples, then SysRq w/m/t/l, then a final sample.
    let s = STALL_PROBE_TSC_PER_SEC;
    assert_eq!(guest_uefi_virtio_stall_probe(0, 0), None);
    assert_eq!(guest_uefi_virtio_stall_probe(s / 4, 0), Some(StallProbe::Sample));
    assert_eq!(guest_uefi_virtio_stall_probe(s / 2 - 1, 1), None);
    assert_eq!(guest_uefi_virtio_stall_probe(s / 2, 1), Some(StallProbe::Sample));
    assert_eq!(guest_uefi_virtio_stall_probe(s, 2), Some(StallProbe::Sample));
    assert_eq!(guest_uefi_virtio_stall_probe(s - 1, 3), None);
    assert_eq!(
        guest_uefi_virtio_stall_probe(s, 3),
        Some(StallProbe::Sysrq(b'w')),
        "virtio stall probe"
    );
    assert_eq!(guest_uefi_virtio_stall_probe(4 * s, 4), Some(StallProbe::Sysrq(b'm')));
    assert_eq!(guest_uefi_virtio_stall_probe(8 * s, 5), Some(StallProbe::Sysrq(b't')));
    assert_eq!(guest_uefi_virtio_stall_probe(39 * s, 6), None);
    assert_eq!(guest_uefi_virtio_stall_probe(40 * s, 6), Some(StallProbe::Sysrq(b'l')));
    assert_eq!(guest_uefi_virtio_stall_probe(60 * s, 7), Some(StallProbe::Sample));
    assert_eq!(guest_uefi_virtio_stall_probe(u64::MAX, 8), None, "probe ends");
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio stall dump ring"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio stall probe"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("UART sysrq break"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("linux-line sysrq_always_enabled"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("heuristic PIT/INTx pins frozen"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("UART THRE level until stop_tx"));
    assert!(
        guest_uefi_virtio_stall_empty(1093, 1093, 1052, 1052),
        "virtio stall dump INTx"
    );
    assert!(!guest_uefi_virtio_stall_empty(1094, 1093, 1052, 1052));
    assert!(
        guest_uefi_virtio_stall_dump_intx(true, true),
        "virtio stall dump INTx"
    );
    assert!(!guest_uefi_virtio_stall_dump_intx(true, false));
    assert!(!guest_uefi_virtio_stall_dump_intx(false, true));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio stall dump INTx"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio stall dump notify reset"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio stall dump PIT hold"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("virtio stall dump PIT paced"));
    assert!(
        guest_uefi_virtio_mmio_heartbeat_kick(100, 0x100, true, true),
        "virtio MMIO heartbeat kick"
    );
    assert!(!guest_uefi_virtio_mmio_heartbeat_kick(100, 0x14, false, true));
    assert!(
        !guest_uefi_virtio_mmio_heartbeat_kick(100, 0x100, true, false),
        "virtio MMIO kick throttle: iron 916af96 one line per apk hit filled the ring"
    );
    assert!(
        guest_uefi_virtio_mmio_heartbeat_kick(128, 0x100, true, false),
        "the every-64 heartbeat is never throttled"
    );
    assert!(guest_uefi_virtio_mmio_kick_line_due(5, 0, VIRTIO_MMIO_KICK_LINE_MIN_TSC));
    assert!(guest_uefi_virtio_mmio_kick_line_due(
        1 + VIRTIO_MMIO_KICK_LINE_MIN_TSC,
        1,
        VIRTIO_MMIO_KICK_LINE_MIN_TSC
    ));
    assert!(!guest_uefi_virtio_mmio_kick_line_due(
        VIRTIO_MMIO_KICK_LINE_MIN_TSC,
        1,
        VIRTIO_MMIO_KICK_LINE_MIN_TSC
    ));
    assert!(guest_uefi_pic_before_lapic(true, true, false));
    assert!(!guest_uefi_pic_before_lapic(true, true, true));
    assert!(!guest_uefi_pic_before_lapic(false, false, false));
    assert!(guest_uefi_firmware_hlt_ignores_tpr(false, true, 0));
    assert!(!guest_uefi_firmware_hlt_ignores_tpr(true, true, 0));
    assert!(!guest_uefi_firmware_hlt_ignores_tpr(false, false, 0));
    assert!(!guest_uefi_firmware_hlt_ignores_tpr(false, true, 1));
    crate::devices::ide_cdrom::reset();
    assert!(
        guest_uefi_firmware_hlt_wait_for_irq(true, 16385, 12, true, 0),
        "iron b5c3a9c: product ISO HLT before ATA waits for PIT"
    );
    assert!(!guest_uefi_firmware_hlt_wait_for_irq(false, 16385, 12, true, 0));
    assert!(
        guest_uefi_firmware_hlt_wait_for_irq(true, 16384, 12, true, 0),
        "wait-for-irq is not gated on n>16384"
    );
    assert!(!guest_uefi_firmware_hlt_wait_for_irq(true, 16385, 12, false, 0));
    assert!(!guest_uefi_firmware_hlt_wait_for_irq(true, 16385, 12, true, 1));
    assert!(
        guest_uefi_firmware_hlt_wait_for_irq_oneshot(true, 16385, 12, true, 0, false),
        "first HLT still waits for PIT"
    );
    assert!(
        !guest_uefi_firmware_hlt_wait_for_irq_oneshot(true, 16385, 12, true, 0, true),
        "iron e3cbfa5: do not wait after PIT one-shot"
    );
    assert!(
        !guest_uefi_firmware_hlt_skip_after_inject(true, 16385, 12, true, 0),
        "do not skip CpuSleep before first ATA"
    );
    assert!(
        guest_uefi_firmware_hlt_skip_after_inject(true, 16385, 12, true, 1),
        "firmware HLT skip after ataio"
    );
    assert!(!guest_uefi_firmware_hlt_skip_after_inject(false, 16385, 12, true, 0));
    assert_eq!(
        guest_uefi_firmware_hlt_insn_len0_skip(false),
        1,
        "firmware HLT insn_len 0 skip"
    );
    assert_eq!(guest_uefi_firmware_hlt_insn_len0_skip(true), 0);
    assert!(!guest_uefi_firmware_hlt_skip_after_inject(true, 16384, 12, true, 0));
    assert!(!guest_uefi_firmware_hlt_skip_after_inject(true, 16385, 12, false, 1));
    assert!(
        guest_uefi_firmware_hlt_skip_without_inject(false),
        "firmware HLT skip without inject"
    );
    assert!(!guest_uefi_firmware_hlt_skip_without_inject(true));
    assert!(
        !guest_uefi_firmware_skip_pit_inject(false, 0x20, 0),
        "allow first PIT before ATA so BDS leaves CpuSleep"
    );
    assert!(
        !guest_uefi_firmware_skip_pit_inject_oneshot(false, 0x20, 0, false),
        "first PIT still injects before ATA"
    );
    assert!(
        guest_uefi_firmware_skip_pit_inject_oneshot(false, 0x20, 0, true),
        "iron 24c5fa6: drop stacked PIT after the first wake"
    );
    assert!(
        !guest_uefi_firmware_skip_pit_inject_oneshot(false, 0x2E, 0, true),
        "oneshot PIT does not drop ATA 14"
    );
    assert!(
        !guest_uefi_firmware_skip_pit_inject_oneshot(true, 0x20, 0, true),
        "linux still injects PIT 0x20"
    );
    assert!(
        guest_uefi_firmware_skip_pit_inject(false, 0x20, 1),
        "firmware skip PIT inject after PACKET"
    );
    assert!(
        !guest_uefi_firmware_skip_pit_inject(false, 0x2E, 1),
        "firmware skip PIT inject: ATA 14 still injects"
    );
    assert!(
        !guest_uefi_firmware_skip_pit_inject(true, 0x20, 1),
        "linux still injects PIT 0x20"
    );
    assert_eq!(
        guest_uefi_firmware_force_if_for_inject(false, 0x2),
        0x2 | (1 << 9),
        "firmware force IF for inject"
    );
    assert_eq!(
        guest_uefi_firmware_force_if_for_inject(true, 0x2),
        0x2,
        "linux keeps guest IF"
    );
    assert!(
        guest_uefi_firmware_arm_ata_gsi14(false),
        "firmware arm ATA GSI 14"
    );
    assert!(
        !guest_uefi_firmware_arm_ata_gsi14(true),
        "linux programs its own RTEs"
    );
    assert!(
        guest_uefi_firmware_prefer_ata_irr(false, 1),
        "firmware prefer ATA IRR after PACKET"
    );
    assert!(
        guest_uefi_firmware_prefer_ata_irr(false, 0),
        "firmware prefer ATA IRR before PACKET when 0x2E is latched"
    );
    assert!(
        !guest_uefi_firmware_prefer_ata_irr(true, 1),
        "linux keeps TPR"
    );
    assert!(
        guest_uefi_firmware_ata_over_pic(false, true),
        "firmware ATA over PIC"
    );
    assert!(
        !guest_uefi_firmware_ata_over_pic(true, true),
        "linux keeps PIC-first"
    );
    assert!(
        !guest_uefi_firmware_ata_over_pic(false, false),
        "firmware ATA over PIC only when pin 14 or latched 0x2E is ready"
    );
    assert!(
        guest_uefi_firmware_ata_irr_only(false),
        "firmware ATA IRR only"
    );
    assert!(
        !guest_uefi_firmware_ata_irr_only(true),
        "linux still takes LVT"
    );
    assert!(
        guest_uefi_firmware_take_ioapic_ata(false),
        "firmware take IOAPIC ATA"
    );
    assert!(
        guest_uefi_firmware_pic_ata(false, true),
        "firmware PIC ATA"
    );
    assert!(
        !guest_uefi_firmware_pic_ata(true, true),
        "linux keeps PIC-first / GSI 2"
    );
    assert!(
        !guest_uefi_firmware_pic_ata(false, false),
        "firmware PIC ATA only when PIC peek is 0x2E"
    );
    assert!(
        !guest_uefi_firmware_take_ioapic_ata(true),
        "linux still takes any IOAPIC pin"
    );
    assert_eq!(
        guest_uefi_firmware_hlt_force_if(false, true, 1, 0x2),
        0x2,
        "virtual-wire force IF stays ataio==0"
    );
    assert_eq!(guest_uefi_firmware_hlt_skip_len(true), 1, "firmware HLT skip after inject");
    assert_eq!(guest_uefi_firmware_hlt_skip_len(false), 0, "nested iso=0 keeps skip_hlt");
    assert_eq!(
        guest_uefi_firmware_hlt_activity_active(),
        0,
        "firmware HLT activity active"
    );
    assert!(guest_uefi_firmware_lapic_timer_expiry(false, true, 0));
    assert!(!guest_uefi_firmware_lapic_timer_expiry(true, true, 0));
    assert!(!guest_uefi_firmware_lapic_timer_expiry(false, false, 0));
    assert!(!guest_uefi_firmware_lapic_timer_expiry(false, true, 1));
    assert!(
        guest_uefi_ioapic_io_over_pit(),
        "IOAPIC I/O over PIT"
    );
    assert!(guest_uefi_firmware_virtual_wire_pic(false, true, 0));
    assert!(!guest_uefi_firmware_virtual_wire_pic(true, true, 0));
    assert!(!guest_uefi_firmware_virtual_wire_pic(false, false, 0));
    assert!(!guest_uefi_firmware_virtual_wire_pic(false, true, 1));
    assert_eq!(
        guest_uefi_firmware_hlt_force_if(false, true, 0, 0x2),
        0x2 | (1 << 9),
        "firmware HLT force IF"
    );
    assert_eq!(
        guest_uefi_firmware_hlt_force_if(true, true, 0, 0x2),
        0x2,
        "linux keeps guest IF"
    );
    assert!(guest_uefi_pic_before_lapic(true, true, false));
    crate::devices::guest_irq::reset();
    assert!(guest_uefi_hlt_stall_quiet_tick(16385, 12, true, 0));
    assert!(!guest_uefi_hlt_stall_quiet_tick(16384, 12, true, 0));
    assert!(!guest_uefi_hlt_stall_quiet_tick(16385, 12, false, 0));
    assert!(!guest_uefi_hlt_stall_quiet_tick(16385, 12, true, 1));
    assert!(!guest_uefi_hlt_stall_quiet_tick(16385, 0x1e, true, 0));
    assert!(guest_uefi_linux_pic_irq0_vec(0x20));
    assert!(guest_uefi_linux_pic_irq0_vec(0x30), "linux PIC IRQ0 vec 0x30");
    assert!(!guest_uefi_linux_pic_irq0_vec(0x24));
    assert!(guest_uefi_linux_exc_error_code(8));
    assert!(guest_uefi_linux_exc_error_code(14));
    assert!(!guest_uefi_linux_exc_error_code(6));
    assert!(!guest_uefi_linux_exc_error_code(0));
    assert!(!guest_uefi_report_ram_should_map(0x1F0_0000));
    assert!(!guest_uefi_report_ram_should_map(0x8000_0000));
    assert_eq!(GUEST_UEFI_IRON_HIGH_DEADLOOP_RIP, 0x7F8E_21CA);
    assert!(guest_uefi_report_ram_should_map(GUEST_UEFI_IRON_HIGH_DEADLOOP_RIP));
    assert_eq!(
        guest_uefi_report_ram_page_off(GUEST_UEFI_IRON_HIGH_DEADLOOP_RIP),
        0xE21CA
    );
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x7f8e21ca"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("peek report-RAM"));
    assert_eq!(GUEST_UEFI_IRON_ASSERT_CALLER_RIP, 0x7FD2_5193);
    assert_eq!(GUEST_UEFI_IRON_HIGH_CR3, 0x7FA0_1000);
    assert_eq!(
        guest_uefi_pt_pml4e_gpa(GUEST_UEFI_IRON_HIGH_CR3, 0),
        GUEST_UEFI_IRON_HIGH_CR3
    );
    assert_eq!(
        GUEST_UEFI_IRON_ASSERT_CALLER_RIP.wrapping_sub(0x1D2_5193),
        0x7E00_0000
    );
    {
        let pml4e = 0x7FA0_2003u64;
        let peek = |gpa: u64| {
            if gpa == GUEST_UEFI_IRON_HIGH_CR3 {
                pml4e
            } else if gpa == (pml4e & GUEST_UEFI_PT_ADDR_MASK) {
                0x7FA0_3003
            } else if gpa == 0x7FA0_3000 {
                0x7FA0_00E7
            } else {
                0
            }
        };
        assert_eq!(
            guest_uefi_pt_walk_pml4e(peek, GUEST_UEFI_IRON_HIGH_CR3, 0),
            pml4e
        );
        assert_eq!(
            guest_uefi_pt_walk_pdpte(peek, GUEST_UEFI_IRON_HIGH_CR3, 0) & GUEST_UEFI_PT_PRESENT,
            GUEST_UEFI_PT_PRESENT
        );
        assert_eq!(
            guest_uefi_pt_walk_pde(peek, GUEST_UEFI_IRON_HIGH_CR3, 0),
            0x7FA0_00E7
        );
    }
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x7fd25193"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("MTRR UC admitted"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("c70768b"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x80000083"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("guest_uefi_pt_paint_live_uc_hole"));
    assert_eq!(GUEST_UEFI_IRON_PDE8000_WB, 0x8000_0083);
    assert!(guest_uefi_pt_pde_is_wb_hole(GUEST_UEFI_IRON_PDE8000_WB));
    assert_eq!(guest_uefi_pt_pde_pat_uc(0x8000_0000), 0x8000_0000 | GUEST_UEFI_PT_LARGE_2M_UC);
    assert!(!guest_uefi_pt_pde_is_wb_hole(guest_uefi_pt_pde_pat_uc(0x8000_0000)));
    {
        use core::cell::RefCell;
        let page = RefCell::new([0u8; 0x7000]);
        assert!(store_report_ram_u64(
            &mut *page.borrow_mut(),
            GUEST_UEFI_IRON_HIGH_CR3,
            0x7FA0_2023
        ));
        assert!(store_report_ram_u64(
            &mut *page.borrow_mut(),
            0x7FA0_2010,
            0x7FA0_5003
        ));
        assert!(store_report_ram_u64(
            &mut *page.borrow_mut(),
            0x7FA0_2018,
            0x7FA0_6023
        ));
        assert!(store_report_ram_u64(
            &mut *page.borrow_mut(),
            0x7FA0_5000,
            GUEST_UEFI_IRON_PDE8000_WB
        ));
        let peek = |gpa: u64| {
            let p = page.borrow();
            let off = guest_uefi_report_ram_page_off(gpa) as usize;
            if off.saturating_add(8) > p.len() {
                0
            } else {
                let mut le = [0u8; 8];
                le.copy_from_slice(&p[off..off + 8]);
                u64::from_le_bytes(le)
            }
        };
        let poke = |gpa: u64, val: u64| store_report_ram_u64(&mut *page.borrow_mut(), gpa, val);
        assert_eq!(
            guest_uefi_pt_walk_pde(peek, GUEST_UEFI_IRON_HIGH_CR3, 0x8000_0000),
            GUEST_UEFI_IRON_PDE8000_WB
        );
        let n = guest_uefi_pt_paint_live_uc_hole(peek, poke, GUEST_UEFI_IRON_HIGH_CR3);
        assert!(n >= 1, "paint WB pde8000, n={n}");
        assert_eq!(
            guest_uefi_pt_walk_pde(peek, GUEST_UEFI_IRON_HIGH_CR3, 0x8000_0000),
            guest_uefi_pt_pde_pat_uc(0x8000_0000)
        );
    }
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("4ae87de"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("pde0=0xe3"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("guest_uefi_pt_split_gpa0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("7e5d70f"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("c1476d3"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PlatformMemMapInitialization"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PEI never opened"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("f7620f6"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("pte_a0000"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("00:01.03"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("d6b012a"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0xa0067"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("CpuFlush"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("f0781bb"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("MTRR UC held after FIX WB (GCD)"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("flushjnz="));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("6334704"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("MTRR VGA FIX UC (GCD)"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("mtrr259="));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ddbd866"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("guest_uefi_pt_paint_vga_uc"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("calltgt="));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("e368e86"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x7f8e21a5"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("mtrr268="));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("coerce only FIX 0x259"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("fd041bb"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("MTRR VGA FIX WB held"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("prehex="));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("96ef961"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("retpre="));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("no DID flip"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("6f077a3"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("retcmp="));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ASSERT(FALSE)"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("2cbf9e8"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("AcpiTimerLibConstructor"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("PIIX4_PMBA_VALUE"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("00:02.0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("bf696ca"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("scsi=0x28"));
    assert_eq!(GUEST_UEFI_ASSERT_PREHEX_BYTES, 32);
    assert_eq!(
        guest_uefi_assert_prehex_gpa(GUEST_UEFI_IRON_ASSERT_CALLER_RIP),
        0x7FD2_5173
    );
    assert_eq!(guest_uefi_assert_retcmp_gpa(0x7F8E_2946), 0x7F8E_2906);
    assert_eq!(
        guest_uefi_assert_retpre_word_gpa(0x7F8E_2946, 0x8B3),
        0x7F8E_31F2
    );
    assert_eq!(guest_uefi_pt_leaf_4k_for(0xC_0000), 0xC_0000 | GUEST_UEFI_PT_LEAF_4K);
    assert!(!guest_uefi_gpa_in_vga_fix_uc(0xA_0000));
    assert!(!guest_uefi_gpa_in_vga_fix_uc(0xB_F000));
    assert!(!guest_uefi_gpa_in_vga_fix_uc(0xC_0000));
    assert!(!guest_uefi_gpa_in_vga_fix_uc(0xF_0000));
    assert!(!guest_uefi_gpa_in_vga_fix_uc(0x9_F000));
    assert!(!guest_uefi_gpa_in_vga_fix_uc(0x10_0000));
    assert_eq!(GUEST_UEFI_IRON_PTE_A0000_WB, 0xA_0067);
    assert_eq!(guest_uefi_pt_leaf_4k_for(0xA_0000), 0xA_0000 | GUEST_UEFI_PT_LEAF_4K);
    {
        let mut b = GUEST_UEFI_CPU_FLUSH_UNSUPPORTED.to_vec();
        assert_eq!(guest_uefi_count_cpu_flush_jnz(&b), 1);
        assert_eq!(guest_uefi_patch_cpu_flush_unsupported(&mut b), 1);
        assert_eq!(b[GUEST_UEFI_CPU_FLUSH_JNZ_OFF], 0x90);
        assert_eq!(guest_uefi_count_cpu_flush_jnz(&b), 0);
        assert_eq!(guest_uefi_patch_cpu_flush_unsupported(&mut b), 0);
        assert_eq!(GUEST_UEFI_IRON_CPU_FLUSH_GPA, 0x7EE6_8FA0);
        let pat = GUEST_UEFI_CPU_FLUSH_UNSUPPORTED;
        let mut two = vec![0u8; 64];
        two[..pat.len()].copy_from_slice(pat);
        two[32..32 + pat.len()].copy_from_slice(pat);
        assert_eq!(guest_uefi_count_cpu_flush_jnz(&two), 2);
        assert_eq!(guest_uefi_patch_cpu_flush_unsupported(&mut two), 2);
        assert_eq!(guest_uefi_count_cpu_flush_jnz(&two), 0);
    }
    assert_eq!(GUEST_UEFI_IRON_PDE0_2M, 0xE3);
    assert!(guest_uefi_pt_pde0_is_2m(GUEST_UEFI_IRON_PDE0_2M));
    assert!(!guest_uefi_pt_pde0_is_2m(0x7FA0_00E7));
    assert_eq!(
        guest_uefi_gpa0_split_pt_gpa(),
        GUEST_UEFI_HV_PML4 + crate::vmx::guest_pt::IDENTITY_4G_BYTES
    );
    {
        // Iron 4ae87de: live CR3 GPA0 is still 2MiB (pde0=0xE3) spanning
        // the 1MiB fixed-MTRR boundary. Peek/poke fills HV SPLIT4K PT at
        // GUEST_UEFI_HV_PML4+0xB000 and points PD[0] at it.
        use core::cell::RefCell;
        let high = RefCell::new([0u8; 0x4000]);
        let pt = RefCell::new([0u8; 4096]);
        let pt_gpa = guest_uefi_gpa0_split_pt_gpa();
        assert!(store_report_ram_u64(
            &mut *high.borrow_mut(),
            GUEST_UEFI_IRON_HIGH_CR3,
            0x7FA0_2023
        ));
        assert!(store_report_ram_u64(
            &mut *high.borrow_mut(),
            0x7FA0_2000,
            0x7FA0_3023
        ));
        assert!(store_report_ram_u64(
            &mut *high.borrow_mut(),
            0x7FA0_3000,
            GUEST_UEFI_IRON_PDE0_2M
        ));
        let peek = |gpa: u64| -> u64 {
            if gpa >= pt_gpa && gpa < pt_gpa + 4096 {
                let off = (gpa - pt_gpa) as usize;
                let p = pt.borrow();
                if off.saturating_add(8) > p.len() {
                    0
                } else {
                    let mut le = [0u8; 8];
                    le.copy_from_slice(&p[off..off + 8]);
                    u64::from_le_bytes(le)
                }
            } else {
                let off = guest_uefi_report_ram_page_off(gpa) as usize;
                let p = high.borrow();
                if off.saturating_add(8) > p.len() {
                    0
                } else {
                    let mut le = [0u8; 8];
                    le.copy_from_slice(&p[off..off + 8]);
                    u64::from_le_bytes(le)
                }
            }
        };
        let poke = |gpa: u64, val: u64| -> bool {
            if gpa >= pt_gpa && gpa < pt_gpa + 4096 {
                let off = (gpa - pt_gpa) as usize;
                let mut p = pt.borrow_mut();
                if off.saturating_add(8) > p.len() {
                    false
                } else {
                    p[off..off + 8].copy_from_slice(&val.to_le_bytes());
                    true
                }
            } else {
                store_report_ram_u64(&mut *high.borrow_mut(), gpa, val)
            }
        };
        assert_eq!(
            guest_uefi_pt_walk_pde(peek, GUEST_UEFI_IRON_HIGH_CR3, 0),
            GUEST_UEFI_IRON_PDE0_2M
        );
        let n = guest_uefi_pt_split_gpa0(peek, poke, GUEST_UEFI_IRON_HIGH_CR3, pt_gpa);
        assert_eq!(n, 513, "512 4K leaves + PD[0] table pointer, n={n}");
        assert_eq!(
            guest_uefi_pt_walk_pde(peek, GUEST_UEFI_IRON_HIGH_CR3, 0),
            pt_gpa | GUEST_UEFI_PT_TABLE
        );
        assert_eq!(
            guest_uefi_pt_walk_pte(peek, GUEST_UEFI_IRON_HIGH_CR3, 0),
            GUEST_UEFI_PT_LEAF_4K
        );
        assert_eq!(
            guest_uefi_pt_walk_pte(peek, GUEST_UEFI_IRON_HIGH_CR3, 0x10_0000),
            0x10_0000 | GUEST_UEFI_PT_LEAF_4K
        );
        assert_eq!(
            guest_uefi_pt_walk_pte(peek, GUEST_UEFI_IRON_HIGH_CR3, 0xA_0000),
            guest_uefi_pt_leaf_4k_for(0xA_0000)
        );
        assert_eq!(
            guest_uefi_pt_walk_pte(peek, GUEST_UEFI_IRON_HIGH_CR3, 0xC_0000),
            0xC_0000 | GUEST_UEFI_PT_LEAF_4K
        );
        assert_eq!(
            guest_uefi_pt_paint_vga_uc(peek, poke, GUEST_UEFI_IRON_HIGH_CR3),
            0
        );
        assert_eq!(
            guest_uefi_pt_split_gpa0(peek, poke, GUEST_UEFI_IRON_HIGH_CR3, pt_gpa),
            0
        );
    }
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("hide LA57"));
    {
        let mut page = [0u8; 0x20];
        page[0x10] = 0xEB;
        page[0x11] = 0xEC;
        page[0x12] = 0xC9;
        page[0x13] = 0xC3;
        let mut out = [0u8; 4];
        assert_eq!(copy_report_ram_at(&page, 0x7BC0_0010, &mut out), 4);
        assert!(preempt_deadloop_is_assert_epilogue(&out));
        assert_eq!(preempt_deadloop_skip_len(&out), 0);
        assert_eq!(store_report_ram_at(&mut page, 0x7BC0_0010, 0x90F3, 2), 2);
        assert_eq!(load_report_ram_at(&page, 0x7BC0_0010, 2), Some(0x90F3));
    }
    assert_eq!(
        (crate::memory::ept_hw::ept_leaf_large(0x200000, GUEST_UEFI_EPT_MT_WB) >> 3) & 7,
        6
    );
    assert!(guest_uefi_gpa0_fixed_mtrr_split(32));
    assert!(!guest_uefi_gpa0_fixed_mtrr_split(36));
    assert!(!guest_uefi_gpa0_fixed_mtrr_split(40));
    assert!(guest_uefi_gpa0_split_now(32, false));
    assert!(!guest_uefi_gpa0_split_now(32, true));
    assert!(!guest_uefi_gpa0_split_now(36, false));
    assert_eq!(IA32_PAT_RESET, 0x0007_0406_0007_0406);
    assert_eq!(ia32_pat_memory_type(IA32_PAT_RESET, 0), 6);
    assert_eq!(ia32_pat_memory_type(IA32_PAT_RESET, 3), 0);
    assert_eq!(ia32_pat_memory_type(0, 0), 0);
    {
        let mut buf = [0u8; 8];
        assert_eq!(store_low_ram_at(&mut buf, 2, 0x85C0, 2), 2);
        assert_eq!(load_low_ram_at(&buf, 2, 2), Some(0x85C0));
    }
    assert!(guest_uefi_pde_is_large(0xC000_0083));
    assert!(guest_uefi_pde_is_poison(GUEST_UEFI_IRON_PF_POISON_PDE));
    assert!(!guest_uefi_pde_is_poison(0xC000_0083));
    assert_eq!(GUEST_UEFI_IRON_PF_POISON_CR2, 0x1D1_E6CB);
    assert!(guest_uefi_pf_should_split_ram_1g(0x2, GUEST_UEFI_IRON_PF_HEAP_WR_CR2, 0xC000_0083));
    assert!(!guest_uefi_pf_should_split_ram_1g(0x2, GUEST_UEFI_IRON_PF_MTRR_UC_CR2, 0xC040_0083));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("d5fceb1"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0x80B000"));
    assert_eq!(guest_uefi_cpuid_80000008_eax(0x0030_2E2E), 0x2E20);
    assert_eq!(
        guest_uefi_mtrr_var_mask_sanitize(0xFFFF_FFFF_F800_0800, 46),
        0x0000_3FFF_F800_0800
    );
    let phys_ecx = guest_uefi_filter_cpuid(0x8000_0008, 0x8000_0008);
    assert_eq!(phys_ecx.eax & 0xFF, phys.eax & 0xFF);
    let ext = guest_uefi_filter_cpuid(0x8000_0001, 0);
    assert_eq!(ext.edx & CPUID_80000001_EDX_NX, 0);
    assert_eq!(ext.edx & CPUID_80000001_EDX_PAGE1GB, 0);
    let leaf7 = guest_uefi_filter_cpuid(7, 0);
    assert_eq!(leaf7.ecx & CPUID_LEAF7_ECX_TME_EN, 0);
    assert_eq!(leaf7.ecx & CPUID_LEAF7_ECX_LA57, 0);
    assert_eq!(leaf7.ebx & CPUID_LEAF7_EBX_CLFLUSHOPT, 0);
    assert_eq!(leaf7.ebx & CPUID_LEAF7_EBX_CLWB, 0);
    assert_eq!(leaf7.ecx & super::CPUID_LEAF7_ECX_WAITPKG, 0);
    assert_eq!(super::CPUID_LEAF7_ECX_WAITPKG, 1 << 5);
    let top = guest_uefi_filter_cpuid(0xB, 0);
    assert_eq!(top.eax, 0);
    assert_eq!(top.ebx, 0);
    assert_eq!(GUEST_UEFI_CR4_VMXE, 1 << 13);
    assert_eq!(GUEST_UEFI_CR4_OSXSAVE, 1 << 18);
    assert_eq!(
        GUEST_UEFI_CR4_HOST_OWNED,
        GUEST_UEFI_CR4_VMXE | GUEST_UEFI_CR4_OSXSAVE
    );
    // Iron 0ca02e6 dump CR4=0x668 (DE+PAE+MCE+OSFXSR+OSXMMEXCPT), no OSXSAVE.
    assert_eq!(apply_guest_cr4_write(0x640) & GUEST_UEFI_CR4_HOST_OWNED, GUEST_UEFI_CR4_HOST_OWNED);
    assert_eq!(apply_guest_cr4_write(0x668) & GUEST_UEFI_CR4_OSXSAVE, GUEST_UEFI_CR4_OSXSAVE);
    assert_eq!(apply_guest_cr4_write(0x668) & GUEST_UEFI_CR4_VMXE, GUEST_UEFI_CR4_VMXE);
    assert_eq!(guest_cr4_read_shadow(apply_guest_cr4_write(0x668)) & GUEST_UEFI_CR4_VMXE, 0);
    assert_ne!(guest_cr4_read_shadow(apply_guest_cr4_write(0x668)) & GUEST_UEFI_CR4_OSXSAVE, 0);
    assert!(ud_xsave_family(&[0x0F, 0xAE, 0x20])); // xsave [rax]  /4
    assert!(ud_xsave_family(&[0x48, 0x0F, 0xAE, 0x21])); // rex.w xsave [rcx]
    assert!(ud_xsave_family(&[0x0F, 0xAE, 0x28])); // xrstor [rax] /5
    assert!(ud_xsave_family(&[0x0F, 0xAE, 0x30])); // xsaveopt [rax] /6
    assert!(ud_xsave_family(&[0x0F, 0xC7, 0x28])); // xsaves [rax] /5
    assert!(ud_xsave_family(&[0x0F, 0xC7, 0x20])); // xsavec [rax] /4
    assert!(ud_xsave_family(&[0x0F, 0xC7, 0x18])); // xrstors [rax] /3
    assert!(!ud_xsave_family(&[0x0F, 0xAE, 0x00])); // fxsave /0
    assert!(!ud_xsave_family(&[0x0F, 0xAE, 0x08])); // fxrstor /1
    assert!(ud_is_ud2(&[0x0F, 0x0B]));
    assert!(!ud_is_ud2(&[0x0F, 0xAE, 0x20]));
    assert!(!ud_xsave_family(&[0x0F, 0x0B]));
    assert_eq!(GUEST_UEFI_POST_DXE_TAIL, 32768);
    assert_eq!(GUEST_UEFI_POST_ATAPI_TAIL, 32768);
    assert!(GUEST_UEFI_RESUME_CAP >= GUEST_UEFI_POST_DXE_TAIL + GUEST_UEFI_POST_ATAPI_TAIL);
    assert!(guest_uefi_xapic_is_not_sink());
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ad78f12"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("xAPIC 4K"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("3f417ca"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("MTRR shadow"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("408788c"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("KVMKVMKVM"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("callerrip"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("8700cbb"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("VCNT=32"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("bootorder NUL"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("0b7d647"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("EFER.LMA"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("CR0.PG"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("IA-32e entry"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("debugcon 0x402"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("b4b4847"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("gPcdDataBaseSignatureGuid"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("c40f4a8"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("aee545f"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("10cb881"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("power-on E=0"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("DXE assert skip"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("pcdsig=1"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("a9ffaa5"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("ldri ImageBase"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("EFER.NXE"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("5f59c86"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("lastmsr=0x23f"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("MAXPHYADDR"));
    assert!(E5_OVMF_VMLAUNCH_RESIDUAL_NOTE.contains("clip-36"));
    assert!(guest_uefi_is_pcd_database_sig(&GUEST_UEFI_PCD_DATABASE_SIG));
    assert!(!guest_uefi_is_pcd_database_sig(&[0u8; 16]));
    assert_eq!(GUEST_UEFI_DEBUGCON_PORT, 0x402);
    assert!(is_debugcon_port(0x402));
    assert!(!is_debugcon_port(0x3f8));
    assert!(!guest_uefi_cs_ar_is_long(0x009B));
    assert!(guest_uefi_cs_ar_is_long(1 << 13));
    assert!(!guest_uefi_cr0_is_paging(1));
    assert!(guest_uefi_cr0_is_paging(GUEST_UEFI_CR0_PG));
    assert_eq!(
        guest_uefi_efer_with_lma(GUEST_UEFI_EFER_LME, false),
        GUEST_UEFI_EFER_LME
    );
    assert_eq!(
        guest_uefi_efer_with_lma(GUEST_UEFI_EFER_LME, true),
        GUEST_UEFI_EFER_LME | GUEST_UEFI_EFER_LMA
    );
    assert_eq!(
        guest_uefi_efer_with_lma(GUEST_UEFI_EFER_LME | GUEST_UEFI_EFER_LMA, false),
        GUEST_UEFI_EFER_LME
    );
    assert_eq!(
        guest_uefi_efer_with_lma(GUEST_UEFI_EFER_LME | GUEST_UEFI_EFER_NXE, true),
        GUEST_UEFI_EFER_LME | GUEST_UEFI_EFER_LMA
    );
    assert!(guest_uefi_efer_allow_nx(true));
    assert!(!guest_uefi_efer_allow_nx(false));
    assert_eq!(
        guest_uefi_efer_with_lma_allow_nx(
            GUEST_UEFI_EFER_LME | GUEST_UEFI_EFER_NXE,
            true,
            true
        ),
        GUEST_UEFI_EFER_LME | GUEST_UEFI_EFER_LMA | GUEST_UEFI_EFER_NXE
    );
    assert_eq!(
        guest_uefi_efer_with_lma_allow_nx(
            GUEST_UEFI_EFER_LME | GUEST_UEFI_EFER_NXE,
            true,
            false
        ),
        GUEST_UEFI_EFER_LME | GUEST_UEFI_EFER_LMA
    );
    assert_eq!(GUEST_UEFI_EFER_NXE, 1 << 11);
    assert!(guest_uefi_is_ldri_sig(&GUEST_UEFI_LDRI_SIG));
    assert!(!guest_uefi_is_ldri_sig(b"ptal"));
    assert_eq!(GUEST_UEFI_LDRI_IMAGEBASE_OFF, 0x68);
    assert_eq!(
        guest_uefi_ia32e_entry_ctls(0, true),
        GUEST_UEFI_VM_ENTRY_IA32E
    );
    assert_eq!(
        guest_uefi_ia32e_entry_ctls(GUEST_UEFI_VM_ENTRY_IA32E, false),
        0
    );
    assert_eq!(pci_bdf_bit(0, 0), Some((0, 1)));
    assert_eq!(pci_bdf_bit(1, 1), Some((0, 1u64 << 9)));
    assert_eq!(pci_bdf_bit(8, 0), Some((1, 1)));
    assert_eq!(pci_bdf_bit(16, 0), Some((2, 1)));
    assert_eq!(pci_bdf_bit(32, 0), None);
    assert_eq!(M7_E5_OVMF_CDROM_OK_MARKER, "RAYNU-V-M7-E5-OVMF-CDROM-OK");
    assert_eq!(M7_E5_OVMF_DXE_OK_MARKER, "RAYNU-V-M7-E5-OVMF-DXE-OK");
    assert_eq!(M7_E5_OVMF_VIRTIO_OK_MARKER, "RAYNU-V-M7-E5-OVMF-VIRTIO-OK");
    assert_eq!(M7_E5_OVMF_BOTH_OK_MARKER, "RAYNU-V-M7-E5-OVMF-BOTH-OK");
    assert_eq!(M7_E5_OVMF_ATAPI_OK_MARKER, "RAYNU-V-M7-E5-OVMF-ATAPI-OK");
    assert_eq!(
        M7_E5_OVMF_ELTORITO_OK_MARKER,
        "RAYNU-V-M7-E5-OVMF-ELTORITO-OK"
    );
    assert!(!guest_uefi_alive());
    assert!(!guest_uefi_past_sec());
    assert!(!guest_uefi_dxe());
    assert!(!guest_uefi_both());
    assert!(!guest_uefi_atapi());
    assert!(!guest_uefi_eltorito());
    assert_eq!(guest_uefi_non_tf_exits(), 0);
    assert_eq!(guest_uefi_com_bytes(), 0);
}

#[test]
fn mtrr_shadow_is_guest_not_host() {
    guest_uefi_mtrr_reset();
    assert!(guest_uefi_is_mtrr_msr(0xFE));
    assert!(guest_uefi_is_mtrr_msr(0x250));
    assert!(guest_uefi_is_mtrr_msr(0x26B));
    assert!(guest_uefi_is_mtrr_msr(0x23F));
    assert!(!guest_uefi_is_mtrr_msr(0x240));
    assert!(!guest_uefi_is_mtrr_msr(0x277));
    assert!(!guest_uefi_is_mtrr_msr(0x1B));
    assert_eq!(guest_uefi_mtrr_read(0xFE), Some(GUEST_UEFI_MTRRCAP));
    assert_eq!(GUEST_UEFI_MTRRCAP & 0xFF, 32u64);
    assert_eq!(guest_uefi_mtrr_read(0x2FF), Some(GUEST_UEFI_MTRR_DEF_DEFAULT));
    assert_eq!(guest_uefi_mtrr_read(0x250), Some(0));
    assert_eq!(guest_uefi_mtrr_read(0x259), Some(0));
    assert!(!guest_uefi_mtrr_pci_uc_hole());
    assert!(guest_uefi_mtrr_poweron_disabled());
    assert_eq!(guest_uefi_mtrr_valid_var_pairs(), 0);
    assert!(guest_uefi_mtrr_write(0x250, GUEST_UEFI_MTRR_WB_PACKED));
    assert_eq!(guest_uefi_mtrr_read(0x250), Some(GUEST_UEFI_MTRR_WB_PACKED));
    assert!(guest_uefi_mtrr_fixed_is_vga_hole(0x259));
    assert!(guest_uefi_mtrr_fixed_is_vga_hole(0x26F));
    assert!(guest_uefi_mtrr_fixed_is_vga_hole(0x268));
    assert!(!guest_uefi_mtrr_fixed_is_vga_hole(0x250));
    assert!(!guest_uefi_mtrr_fixed_is_vga_hole(0x258));
    assert!(guest_uefi_mtrr_write(0x259, GUEST_UEFI_MTRR_WB_PACKED));
    assert_eq!(guest_uefi_mtrr_read(0x259), Some(GUEST_UEFI_MTRR_WB_PACKED));
    assert!(guest_uefi_mtrr_write(0x259, GUEST_UEFI_MTRR_UC_PACKED));
    assert_eq!(guest_uefi_mtrr_read(0x259), Some(GUEST_UEFI_MTRR_WB_PACKED));
    assert!(guest_uefi_mtrr_write(0x268, GUEST_UEFI_MTRR_WB_PACKED));
    assert_eq!(guest_uefi_mtrr_read(0x268), Some(GUEST_UEFI_MTRR_WB_PACKED));
    assert!(guest_uefi_mtrr_write(0x268, GUEST_UEFI_MTRR_UC_PACKED));
    assert_eq!(guest_uefi_mtrr_read(0x268), Some(GUEST_UEFI_MTRR_WB_PACKED));
    assert!(guest_uefi_mtrr_write(0x258, GUEST_UEFI_MTRR_WB_PACKED));
    assert_eq!(guest_uefi_mtrr_read(0x258), Some(GUEST_UEFI_MTRR_WB_PACKED));
    assert!(guest_uefi_mtrr_write(0x2FF, 0xC00));
    assert_eq!(guest_uefi_mtrr_read(0x2FF), Some(0xC00));
    assert!(guest_uefi_mtrr_write(0x200, 6));
    assert_eq!(guest_uefi_mtrr_read(0x200), Some(6));
    assert!(guest_uefi_mtrr_write(0x201, 1 << 11));
    assert_eq!(guest_uefi_mtrr_valid_var_pairs(), 1);
    assert!(!guest_uefi_mtrr_uc_hole_live());
    assert!(!crate::vmx::guest_pt::identity_pat_uc_hole());
    assert!(guest_uefi_mtrr_write(0xFE, 0xFFFF));
    assert_eq!(guest_uefi_mtrr_read(0xFE), Some(GUEST_UEFI_MTRRCAP));
    assert!(guest_uefi_mtrr_write(0x200, 0x8000_0000));
    assert!(guest_uefi_mtrr_write(0x201, 0x8000_0800));
    assert!(!guest_uefi_mtrr_uc_hole_live(), "P1: hold UC until admit");
    assert!(!crate::vmx::guest_pt::identity_pat_uc_hole());
    assert!(guest_uefi_mtrr_uc_held() >= 1);
    guest_uefi_mtrr_set_admit_uc(true);
    assert!(guest_uefi_mtrr_write(0x200, 0x8000_0000));
    assert!(guest_uefi_mtrr_write(0x201, 0x8000_0800));
    assert!(guest_uefi_mtrr_uc_hole_live());
    assert!(crate::vmx::guest_pt::identity_pat_uc_hole());
    guest_uefi_mtrr_reset();
    assert_eq!(guest_uefi_mtrr_read(0x2FF), Some(GUEST_UEFI_MTRR_DEF_DEFAULT));
    assert!(!guest_uefi_mtrr_pci_uc_hole());
    assert!(!guest_uefi_mtrr_uc_hole_live());
    assert!(!crate::vmx::guest_pt::identity_pat_uc_hole());
    assert!(guest_uefi_mtrr_poweron_disabled());
    assert!(guest_uefi_is_misc_enable(GUEST_UEFI_MISC_ENABLE_MSR));
    assert!(!guest_uefi_is_misc_enable(0xFE));
    assert_eq!(
        guest_uefi_misc_enable_read(GUEST_UEFI_MISC_ENABLE_MSR),
        Some(GUEST_UEFI_MISC_ENABLE_DEFAULT)
    );
    assert!(guest_uefi_misc_enable_write(GUEST_UEFI_MISC_ENABLE_MSR, 1));
    assert_eq!(guest_uefi_misc_enable_read(GUEST_UEFI_MISC_ENABLE_MSR), Some(1));
    guest_uefi_mtrr_reset();
    assert_eq!(
        guest_uefi_misc_enable_read(GUEST_UEFI_MISC_ENABLE_MSR),
        Some(GUEST_UEFI_MISC_ENABLE_DEFAULT)
    );
}

#[test]
fn past_sec_predicates_are_honest() {
    assert_eq!(io_port_from_qual(0x00cf_8000_b), 0xCF8);
    assert_eq!(io_port_from_qual(0x00cf_c000_3), 0xCFC);
    assert!(is_pci_config_port(0xCF8));
    assert!(is_pci_config_port(0xCFC));
    assert!(!is_pci_config_port(0x3F8));
    assert!(is_com_uart_port(0x3F8));
    assert!(is_com_uart_port(0x3FD));
    assert!(is_com_uart_port(0x2F8));
    assert!(!is_com_uart_port(0x80));
    assert!(!linear_left_sec_tail(0xFFFF_FBC6));
    assert!(!linear_left_sec_tail(0xFFFF_0000));
    assert!(linear_left_sec_tail(0xFFFC_DF76));
    assert!(linear_left_sec_tail(0xFFFD_37A9));
    assert!(!past_sec_evidence(false, true, 1, true));
    assert!(!past_sec_evidence(true, false, 0, false));
    assert!(past_sec_evidence(true, true, 0, false));
    assert!(past_sec_evidence(true, false, 1, false));
    assert!(past_sec_evidence(true, false, 0, true));
    assert!(exec_from_low_ram(0x0010_0000));
    assert!(!exec_from_low_ram(0xFFFD_3759));
    assert!(!dxe_or_cd_boot_evidence(false, 1, true, true));
    assert!(!dxe_or_cd_boot_evidence(true, 0, false, false));
    assert!(!dxe_or_cd_boot_evidence(true, 0, true, false));
    assert!(dxe_or_cd_boot_evidence(true, 1, false, false));
    assert!(dxe_or_cd_boot_evidence(true, 0, true, true));
    assert!(!both_pci_evidence(true, false));
    assert!(!both_pci_evidence(false, true));
    assert!(both_pci_evidence(true, true));
    assert!(!atapi_read_evidence(0));
    assert!(atapi_read_evidence(1));
    assert!(!post_dxe_should_stop(false, 2000, 0, 1));
    assert!(!post_dxe_should_stop(true, 115, 115, 0));
    assert!(post_dxe_should_stop(true, 115, 115, 1));
    assert!(post_dxe_should_stop(
        true,
        115 + GUEST_UEFI_POST_DXE_TAIL,
        115,
        0
    ));
    assert!(!post_dxe_should_stop(
        true,
        115 + GUEST_UEFI_POST_DXE_TAIL - 1,
        115,
        0
    ));
    assert!(!eltorito_boot_evidence(true, true, false));
    assert!(!eltorito_boot_evidence(true, false, true));
    assert!(!eltorito_boot_evidence(false, true, true));
    assert!(eltorito_boot_evidence(true, true, true));
    let mut m = 0u8;
    for &b in b"RN-ELT" {
        m = eltorito_com_match_step(m, b);
    }
    assert!(eltorito_payload_ran(m));
    assert!(!eltorito_payload_ran(0));
    assert!(!post_atapi_should_stop(
        false, 2000, 0, 0, 1, false, false, false
    ));
    assert!(!post_atapi_should_stop(
        true, 115, 115, 0, 0, false, false, false
    ));
    assert!(
        post_atapi_should_stop(
            true,
            115 + GUEST_UEFI_POST_DXE_TAIL,
            115,
            0,
            0,
            false,
            false,
            false
        ),
        "lab stub still applies POST_DXE_TAIL when sectors==0"
    );
    assert!(
        !post_atapi_should_stop(true, 30769, 115, 30769, 1, false, false, false),
        "first ATAPI sector must not stop Stage 45"
    );
    assert!(
        !post_atapi_should_stop(
            true,
            30769 + GUEST_UEFI_POST_ATAPI_TAIL,
            115,
            30769,
            1,
            false,
            false,
            false
        ),
        "first ATAPI is often LBA 0 dummy; do not apply the 32768 post-ATAPI tail"
    );
    assert!(!post_atapi_should_stop(
        true,
        30769 + GUEST_UEFI_POST_ATAPI_TAIL - 1,
        115,
        30769,
        1,
        false,
        false,
        false
    ));
    assert!(
        !post_atapi_should_stop(
            true,
            30769 + GUEST_UEFI_POST_ATAPI_TAIL,
            115,
            30769,
            4,
            true,
            true,
            false
        ),
        "catalog+load READ must keep the VMCS until RN-ELT or the 131072-exit cap (262144 hard resume)"
    );
    assert!(post_atapi_should_stop(
        true, 200, 115, 180, 4, true, true, true
    ));
    assert!(eltorito_stops_guest_uefi(true));
    assert!(!eltorito_stops_guest_uefi(false));
    {
        let extra = crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES
            + crate::devices::ide_cdrom::ISO_SECTOR;
        let mut iso = vec![0u8; extra];
        crate::devices::ide_cdrom::write_placeholder_iso(
            &mut iso[..crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES],
        );
        assert!(crate::devices::ide_cdrom::present(&iso, 9));
        assert!(
            !eltorito_stops_guest_uefi(true),
            "product ISO must not stop on RN-ELT"
        );
        assert!(
            !post_atapi_should_stop(true, 200, 115, 180, 4, true, true, true),
            "Stage 46 product CD continues past El Torito"
        );
        assert!(
            !post_atapi_should_stop(
                true,
                115 + GUEST_UEFI_POST_DXE_TAIL,
                115,
                0,
                0,
                false,
                false,
                false
            ),
            "product ISO POST_DXE_TAIL skip (iron 2d6b109 stop n=33297 sectors=0)"
        );
        assert_eq!(guest_uefi_resume_cap(false), GUEST_UEFI_PRODUCT_ISO_RESUME_CAP);
        assert_eq!(
            guest_uefi_resume_cap(true),
            GUEST_UEFI_PRODUCT_ISO_RESUME_CAP,
            "armed product ISO uses the product cap on nested too (QEMU PRODUCT_ISO=)"
        );
        crate::devices::ide_cdrom::reset();
    }
    assert!(eltorito_stops_guest_uefi(true));
    assert!(hlt_should_resume());
}

/// ADR-016: `raynuf.txt` must stop the retained-OVMF leg at its first exit
/// on iron and nested. Iron OVMF never faults at SEC the way nested KVM did
/// (`788930c` n=1043), so without this the leg parks in BDS CpuSleep until
/// the 16_777_216 product cap (`ea30da1`; 2026-09-06 UDisk F7 attempt).
#[test]
fn raynu_f_flag_collapses_ovmf_leg_to_first_exit() {
    assert_eq!(GUEST_UEFI_RAYNU_F_DIRECT_CAP, 1);
    for cap in [
        GUEST_UEFI_RESUME_CAP,
        GUEST_UEFI_NESTED_RESUME_CAP,
        GUEST_UEFI_PRODUCT_ISO_RESUME_CAP,
    ] {
        assert_eq!(
            guest_uefi_raynu_f_resume_cap(true, cap),
            GUEST_UEFI_RAYNU_F_DIRECT_CAP,
            "raynuf.txt: OVMF leg stops at n=1 regardless of the lab/product cap"
        );
        assert_eq!(
            guest_uefi_raynu_f_resume_cap(false, cap),
            cap,
            "no raynuf.txt: lab/product cap unchanged (parked OVMF leg)"
        );
    }
    // The exit loop resumes while `n < cap`: the first exit (n=1) already
    // stops, so OVMF never executes past its first trapped instruction.
    let first_exit = 1u32;
    assert!(!(first_exit < guest_uefi_raynu_f_resume_cap(true, GUEST_UEFI_PRODUCT_ISO_RESUME_CAP)));
    assert!(first_exit < guest_uefi_raynu_f_resume_cap(false, GUEST_UEFI_PRODUCT_ISO_RESUME_CAP));
    assert!(M7_E5_RAYNU_F_DIRECT_NOTE.contains("OVMF leg bypassed"));
    assert!(M7_E5_RAYNU_F_DIRECT_NOTE.contains("not ISO-INSTALL-OK"));
}

/// A running OS is not bounded by the firmware exit cap. The exit counter
/// saturates at `u32::MAX` after handoff and does not wrap back to 1.
#[test]
fn linux_handoff_removes_the_firmware_exit_cap() {
    assert!(guest_uefi_exit_cap_unbounded(true));
    assert!(!guest_uefi_exit_cap_unbounded(false));
    assert!(!guest_uefi_should_bump_hypervisor_scan(true));
    assert!(guest_uefi_should_bump_hypervisor_scan(false));
    assert!(!guest_uefi_allow_skip_spin_short_jmp(true, false));
    assert!(!guest_uefi_allow_skip_spin_short_jmp(false, true));
    assert!(!guest_uefi_allow_skip_spin_short_jmp(true, true));
    assert!(guest_uefi_allow_skip_spin_short_jmp(false, false));
    let cap = GUEST_UEFI_PRODUCT_ISO_RESUME_CAP;
    let saturated = u32::MAX;
    let resume = |handoff: bool, n: u32| guest_uefi_exit_cap_unbounded(handoff) || n < cap;
    assert!(resume(true, saturated));
    assert!(resume(true, cap));
    assert!(!resume(false, cap));
    assert!(resume(false, cap - 1));
    assert_eq!(guest_uefi_exit_count_after(u32::MAX, true), u32::MAX);
    assert_eq!(guest_uefi_exit_count_after(u32::MAX - 1, true), u32::MAX);
    assert_eq!(guest_uefi_exit_count_after(0, false), 1);
    assert_ne!(guest_uefi_exit_count_after(u32::MAX, true), 1);
}

/// Iron 2026-09-07 (`55a3602`): collapsing the OVMF cap while `raynuf.txt`
/// is present **and RayNu-F has already launched** stopped Linux's first
/// WRMSR (`reason=0x20` `rip=0xb00013f`, `n=2 < cap=1`) after EBS-OK.
/// Collapse only until launch; after that the product cap is restored.
#[test]
fn raynu_f_linux_handoff_restores_product_cap() {
    let product = GUEST_UEFI_PRODUCT_ISO_RESUME_CAP;
    // Phase 1 — OVMF scaffold, RayNu-F requested, not yet launched.
    assert!(guest_uefi_raynu_f_collapse_ovmf_leg(true, false));
    assert_eq!(
        guest_uefi_raynu_f_resume_cap(
            guest_uefi_raynu_f_collapse_ovmf_leg(true, false),
            product
        ),
        GUEST_UEFI_RAYNU_F_DIRECT_CAP
    );
    let ovmf_n = 1u32;
    assert!(
        !(ovmf_n
            < guest_uefi_raynu_f_resume_cap(
                guest_uefi_raynu_f_collapse_ovmf_leg(true, false),
                product
            )),
        "first OVMF exit still stops so RayNu-F can take the VMCS"
    );
    // Phase 2 — RayNu-F owns the VMCS (its own loop; this cap is unused)
    // then EBS hand-off: RAYNU_F_RAN stays true, Linux uses the product cap.
    assert!(!guest_uefi_raynu_f_collapse_ovmf_leg(true, true));
    assert_eq!(
        guest_uefi_raynu_f_resume_cap(
            guest_uefi_raynu_f_collapse_ovmf_leg(true, true),
            product
        ),
        product,
        "after RayNu-F launch, Linux WRMSR n=2 must resume under the 16M cap"
    );
    let linux_first = 2u32;
    assert!(
        linux_first
            < guest_uefi_raynu_f_resume_cap(
                guest_uefi_raynu_f_collapse_ovmf_leg(true, true),
                product
            ),
        "iron 55a3602: n=2 < cap=1 was the stop; product cap lets it resume"
    );
    // Phase 3 — no raynuf.txt: parked OVMF / lab stub unchanged.
    assert!(!guest_uefi_raynu_f_collapse_ovmf_leg(false, false));
    assert_eq!(
        guest_uefi_raynu_f_resume_cap(
            guest_uefi_raynu_f_collapse_ovmf_leg(false, false),
            product
        ),
        product
    );
}

/// Iron `9061ffca` without `--raynu-f`: product ISO + no flag must skip
/// OVMF to E4 (not park in CpuSleep ticks). Nested and `--raynu-f` stay
/// on their existing paths. Not `ISO-INSTALL-OK`.
#[test]
fn phase_b_skip_ovmf_to_e4_on_iron_product_iso_without_raynuf() {
    assert!(
        guest_uefi_phase_b_skip_ovmf_to_e4(false, true, false, false),
        "iron product ISO without raynuf.txt leaves OVMF for SPA Start"
    );
    assert!(
        !guest_uefi_phase_b_skip_ovmf_to_e4(true, true, false, false),
        "--raynu-f / Phase A still launches RayNu-F from the OVMF stop"
    );
    assert!(
        !guest_uefi_phase_b_skip_ovmf_to_e4(false, true, false, true),
        "nested PRODUCT_ISO= without RAYNU_F keeps the parked OVMF cap"
    );
    assert!(
        !guest_uefi_phase_b_skip_ovmf_to_e4(false, false, false, false),
        "iso=0 lab stub does not skip"
    );
    assert!(
        !guest_uefi_phase_b_skip_ovmf_to_e4(false, true, true, false),
        "after RayNu-F has run, do not skip"
    );
    assert_eq!(
        guest_uefi_raynu_f_resume_cap(
            guest_uefi_phase_b_skip_ovmf_to_e4(false, true, false, false),
            GUEST_UEFI_PRODUCT_ISO_RESUME_CAP
        ),
        GUEST_UEFI_RAYNU_F_DIRECT_CAP,
        "belt-and-suspenders: if OVMF still VMLAUNCHes, stop at n=1"
    );
    assert!(M7_E5_PHASE_B_SKIP_OVMF_NOTE.contains("wait for SPA Start"));
    assert!(M7_E5_PHASE_B_SKIP_OVMF_NOTE.contains("not ISO-INSTALL-OK"));
    assert_eq!(
        M7_E5_PHASE_B_SKIP_OVMF_OK_MARKER,
        "RAYNU-V-M7-PHASE-B-SKIP-OVMF-OK"
    );
    assert!(!M7_E5_PHASE_B_SKIP_OVMF_OK_MARKER.contains("ISO-INSTALL-OK"));
    assert!(
        include_str!("../mgmt/iso_install.rs").contains("fn phase_b_continue_e4_for_spa"),
        "iron 2a1c1ef1: skip must latch E4 continue, not Stage 46 hold"
    );
}

#[test]
fn alias_window_covers_reset_for_real_sizes() {
    assert_eq!(
        firmware_alias_gpa(MIN_FIRMWARE_ALIAS_BYTES as u64),
        Some(0xFFC0_0000),
        "Stage 15 contract stays 4 MiB-only"
    );
    assert_eq!(firmware_alias_gpa(1024 * 1024), None);
    assert_eq!(firmware_alias_gpa(2 * 1024 * 1024), None);
    for &len in &[1024 * 1024u64, 2 * 1024 * 1024, 4 * 1024 * 1024] {
        let gpa = live_firmware_alias_gpa(len).expect("live alias");
        assert!(alias_ept_covers_reset(gpa, len));
        assert!(gpa <= GUEST_UEFI_RESET_VECTOR_GPA);
        assert!(GUEST_UEFI_RESET_VECTOR_GPA < gpa + len);
        assert!(frames_required_firmware_alias(gpa, len) <= 8);
        assert!(firmware_alias_pt_count(gpa, len) >= 1);
    }
}

#[test]
fn host_retain_does_not_issue_vmlaunch() {
    clear_retained();
    let bytes = dense_edk2_image();
    assert!(accept_real_ovmf_bytes(&bytes));
    assert_eq!(retain_ovmf_bytes(&bytes), Ok(MIN_REAL_OVMF_BYTES));
    let mut words = [0u64; 1];
    let mut alloc = unsafe { FrameAllocator::new(0x1000, 8, words.as_mut_ptr() as u64).unwrap() };
    assert_eq!(
        unsafe { run_retained_ovmf_vmlaunch(&mut alloc) },
        Err(GuestUefiLaunchError::PrivateVmcsNotLaunched)
    );
    assert!(!guest_uefi_vmlaunch_entered());
    clear_retained();
}

#[test]
fn host_without_presence_refuses() {
    clear_retained();
    let mut words = [0u64; 1];
    let mut alloc = unsafe { FrameAllocator::new(0x1000, 8, words.as_mut_ptr() as u64).unwrap() };
    assert_eq!(
        unsafe { run_retained_ovmf_vmlaunch(&mut alloc) },
        Err(GuestUefiLaunchError::MissingEspFirmware)
    );
}

#[test]
fn copy_low_ram_at_identity_window() {
    let ram = [0u8, 1, 2, 0xEC, 0x90, 0xFA];
    let mut out = [0u8; 2];
    assert_eq!(copy_low_ram_at(&ram, 3, &mut out), 2);
    assert_eq!(out, [0xEC, 0x90]);
    assert_eq!(copy_low_ram_at(&ram, 100, &mut out), 0);
    assert_eq!(copy_low_ram_at(&ram, 5, &mut out), 1);
    assert_eq!(out[0], 0xFA);
    let mut sixteen = [0u8; 16];
    let ram16: [u8; 20] = [
        0x8b, 0x04, 0x25, 0xf0, 0x00, 0xd0, 0xfe, 0x48, 0x3b, 0xc1, 0x72, 0xf3, 0x90, 0x90, 0x90,
        0x90, 0xcc, 0xcc, 0xcc, 0xcc,
    ];
    assert_eq!(copy_low_ram_at(&ram16, 0, &mut sixteen), 16);
    assert_eq!(&sixteen[..4], &[0x8b, 0x04, 0x25, 0xf0]);
    let mut thirty_two = [0u8; 32];
    let mut ram32 = [0u8; 40];
    for (i, b) in ram32.iter_mut().enumerate() {
        *b = i as u8;
    }
    assert_eq!(copy_low_ram_at(&ram32, 0, &mut thirty_two), 32);
    assert_eq!(thirty_two[0], 0);
    assert_eq!(thirty_two[31], 31);
}

#[test]
fn copy_flash_at_firmware_rip() {
    assert_eq!(guest_uefi_flash_off(0xfffc_fc86), Some(0x3c_fc86));
    assert_eq!(guest_uefi_flash_off(0xfee0_00f0), None);
    assert_eq!(guest_uefi_flash_off(GUEST_UEFI_FLASH_BASE), Some(0));
    assert_eq!(
        guest_uefi_flash_off(GUEST_UEFI_FLASH_BASE + GUEST_UEFI_FLASH_WINDOW),
        None
    );
    let mut flash = [0u8; 32];
    flash[0] = 0x8b;
    flash[1] = 0x04;
    flash[2] = 0x25;
    flash[3] = 0xf0;
    let mut out = [0u8; 4];
    assert_eq!(copy_flash_at(&flash, GUEST_UEFI_FLASH_BASE, &mut out), 4);
    assert_eq!(out, [0x8b, 0x04, 0x25, 0xf0]);
    assert_eq!(copy_flash_at(&flash, 0xfee0_00f0, &mut out), 0);
    assert_eq!(copy_flash_at(&flash, GUEST_UEFI_FLASH_BASE + 100, &mut out), 0);
    assert!(guest_uefi_gpa_to_hpa(0xfffc_fc86).is_none());
}

#[test]
fn xapic_fetch_miss_eax_fallback_when_skip_len_valid() {
    assert!(xapic_fetch_miss_eax_fallback(0, 6));
    assert!(xapic_fetch_miss_eax_fallback(0, 1));
    assert!(xapic_fetch_miss_eax_fallback(0, 15));
    assert!(
        xapic_fetch_miss_eax_fallback(4, 6),
        "decode-fail with peek still EAX when skip-len is 1-15"
    );
    assert!(
        xapic_fetch_miss_eax_fallback(0, 0),
        "linux xAPIC EPT insn_len 0"
    );
    assert_eq!(xapic_eax_fallback_skip_len(0), 3);
    assert_eq!(xapic_eax_fallback_skip_len(6), 6);
    assert_eq!(xapic_eax_fallback_skip_len(16), 0);
    assert!(!xapic_fetch_miss_eax_fallback(0, 16));
    assert!(!xapic_fetch_miss_eax_fallback(4, 0));
    assert!(!xapic_fetch_miss_eax_fallback(16, 16), "do not skip 16-byte peek");
}

#[test]
fn insn_linear_adds_cs_base_unless_long_mode() {
    assert_eq!(guest_uefi_insn_linear(0x3c_fc86, 0xFFC0_0000, false), 0xfffc_fc86);
    assert_eq!(guest_uefi_insn_linear(0xfffc_fc86, 0, false), 0xfffc_fc86);
    assert_eq!(guest_uefi_insn_linear(0xfffc_fc86, 0xFFFF_0000, true), 0xfffc_fc86);
}

#[test]
fn mmio_peek_uses_flash_rip_when_cs_base_plus_rip_misses_window() {
    // Leftover real-mode CS.base: GUEST_RIP is already the flash linear
    // (iron e3f56aa rip=0xfffcfc86). CS.base+RIP wraps out of the 4MiB window.
    assert_eq!(
        guest_uefi_mmio_peek_linear(0xfffc_fc86, 0xFFFF_0000, false),
        0xfffc_fc86
    );
    assert_eq!(
        guest_uefi_mmio_peek_linear(0xfffc_fc86, 0, false),
        0xfffc_fc86
    );
    assert_eq!(
        guest_uefi_mmio_peek_linear(0x3c_fc86, 0xFFC0_0000, false),
        0xfffc_fc86
    );
    assert_eq!(
        guest_uefi_mmio_peek_linear(0xfffc_fc86, 0xFFFF_0000, true),
        0xfffc_fc86
    );
    assert_eq!(guest_uefi_mmio_peek_linear(0x1000, 0, false), 0x1000);
}

#[test]
fn mmio_skip_len_uses_decoded_when_vmcs_len_is_zero() {
    assert_eq!(guest_uefi_mmio_skip_len(6, 0), 6);
    assert_eq!(guest_uefi_mmio_skip_len(0, 6), 6);
    assert_eq!(guest_uefi_mmio_skip_len(4, 6), 4, "prefer valid VMCS");
    assert_eq!(guest_uefi_mmio_skip_len(0, 0), 0);
    assert_eq!(guest_uefi_mmio_skip_len(0, 16), 0, "do not skip 16-byte peek");
    assert_eq!(guest_uefi_mmio_skip_len(99, 6), 6);
}

#[test]
fn greedy_report_ram_leaves_only_1mib_for_disk() {
    // Iron leftover after fw+ram+sink+zero+scratch in [1MiB,256MiB).
    const PAGES: u64 = (151 * 1024 * 1024) / 4096;
    let mut words = [0u64; 1024];
    let mut alloc = unsafe {
        FrameAllocator::new(0x10_0000, PAGES, words.as_mut_ptr() as u64).unwrap()
    };
    let mut slots = 0u64;
    while alloc.allocate_contiguous_aligned(512, 512).is_some() {
        slots += 1;
    }
    assert!(slots >= 32);
    assert!(alloc
        .allocate_contiguous((64 * 1024 * 1024) / 4096)
        .is_none());
    assert!(alloc.allocate_contiguous((1024 * 1024) / 4096).is_some());
}

fn drain_m8_install_reservations() {
    let _ = crate::mgmt::iso_install::take_leftover_install_disk();
    let _ = crate::mgmt::disk_persist::take_persist_install_disk();
    crate::mgmt::disk_persist::set_install_disk_keep(false);
}

fn aligned_zeroed(len: usize) -> (Vec<u8>, u64) {
    let v = vec![0u8; len + 4096];
    let p = v.as_ptr() as u64;
    let a = (p + 4095) & !4095;
    assert!(a.saturating_add(len as u64) <= p.saturating_add(v.len() as u64));
    (v, a)
}

#[test]
fn try_alloc_product_iso_install_disk_reserves_64mib() {
    drain_m8_install_reservations();
    const PAGES: u64 = (151 * 1024 * 1024) / 4096;
    let mut words = [0u64; 1024];
    let mut alloc = unsafe {
        FrameAllocator::new(0x10_0000, PAGES, words.as_mut_ptr() as u64).unwrap()
    };
    let (_frame, bytes) = try_alloc_product_iso_install_disk(&mut alloc, false).unwrap();
    assert_eq!(bytes, 64 * 1024 * 1024);
    assert!(alloc.allocate_contiguous_aligned(512, 512).is_some());
}

#[test]
fn try_alloc_product_iso_install_disk_256mib_when_pool_allows() {
    drain_m8_install_reservations();
    // 256 MiB disk + 64 MiB scratch leave (leftover DRAM fills report-RAM).
    const PAGES: u64 = (512 * 1024 * 1024) / 4096;
    let mut words = vec![0u64; 4096];
    let mut alloc = unsafe {
        FrameAllocator::new(0x10_0000, PAGES, words.as_mut_ptr() as u64).unwrap()
    };
    let (_frame, bytes) = try_alloc_product_iso_install_disk(&mut alloc, false).unwrap();
    assert_eq!(bytes, 256 * 1024 * 1024);
}

#[test]
fn try_alloc_256mib_when_leftover_backs_report_ram() {
    drain_m8_install_reservations();
    // Iron after fw/sink/hole is ~480 MiB. Scratch-only leave (64 MiB)
    // lets 256 MiB land; leftover DRAM extra=846 fills report-RAM.
    const PAGES: u64 = (480 * 1024 * 1024) / 4096;
    let mut words = vec![0u64; 4096];
    let mut alloc = unsafe {
        FrameAllocator::new(0x10_0000, PAGES, words.as_mut_ptr() as u64).unwrap()
    };
    let (_frame, bytes) = try_alloc_product_iso_install_disk(&mut alloc, false).unwrap();
    assert_eq!(bytes, 256 * 1024 * 1024);
    assert_eq!(super::PRODUCT_ISO_DISK_LEAVE_2M_SLOTS, 32);
    assert_eq!(super::product_iso_disk_leave_pages(), 32 * 512);
}

#[test]
fn try_alloc_skips_256mib_when_scratch_would_starve() {
    drain_m8_install_reservations();
    // ~280 MiB precise pool: 256 MiB disk would leave ~24 MiB (< 64 MiB
    // scratch). 64 MiB still fits Alpine GPT. Do not steal leftover.
    const PAGES: u64 = (280 * 1024 * 1024) / 4096;
    let mut words = vec![0u64; 4096];
    let mut alloc = unsafe {
        FrameAllocator::new(0x10_0000, PAGES, words.as_mut_ptr() as u64).unwrap()
    };
    let (_frame, bytes) = try_alloc_product_iso_install_disk(&mut alloc, false).unwrap();
    assert_eq!(bytes, 64 * 1024 * 1024);
}

#[test]
fn try_alloc_nested_prefers_64mib_on_typical_pool() {
    drain_m8_install_reservations();
    // Nested pool ~256 MiB: leave blocks 256 MiB disk, so 64 MiB lands.
    const PAGES: u64 = (256 * 1024 * 1024) / 4096;
    let mut words = vec![0u64; 4096];
    let mut alloc = unsafe {
        FrameAllocator::new(0x10_0000, PAGES, words.as_mut_ptr() as u64).unwrap()
    };
    let (_frame, bytes) = try_alloc_product_iso_install_disk(&mut alloc, true).unwrap();
    assert_eq!(bytes, 64 * 1024 * 1024);
}

#[test]
fn try_alloc_nested_256mib_when_pool_and_leave_allow() {
    drain_m8_install_reservations();
    // Nested with room for 256 MiB disk + 64 MiB leave.
    const PAGES: u64 = (512 * 1024 * 1024) / 4096;
    let mut words = vec![0u64; 4096];
    let mut alloc = unsafe {
        FrameAllocator::new(0x10_0000, PAGES, words.as_mut_ptr() as u64).unwrap()
    };
    let (_frame, bytes) = try_alloc_product_iso_install_disk(&mut alloc, true).unwrap();
    assert_eq!(bytes, 256 * 1024 * 1024);
}

#[test]
fn try_alloc_prefers_persist_over_leftover_and_pool() {
    drain_m8_install_reservations();
    let (_persist, hpa) = aligned_zeroed(2 * 1024 * 1024);
    crate::mgmt::iso_install::reserve_leftover_install_disk(
        0x2000_0000,
        512 * 1024 * 1024,
    );
    crate::mgmt::disk_persist::reserve_persist_install_disk(hpa, 2 * 1024 * 1024);
    const PAGES: u64 = (151 * 1024 * 1024) / 4096;
    let mut words = [0u64; 1024];
    let mut alloc = unsafe {
        FrameAllocator::new(0x10_0000, PAGES, words.as_mut_ptr() as u64).unwrap()
    };
    let (frame, bytes) = try_alloc_product_iso_install_disk(&mut alloc, false).unwrap();
    assert_eq!(frame.to_phys(), hpa);
    assert_eq!(bytes, 2 * 1024 * 1024);
    assert!(
        !crate::mgmt::disk_persist::take_install_disk_keep(),
        "empty persist zeros on first attach"
    );
    assert_eq!(
        crate::mgmt::iso_install::take_leftover_install_disk(),
        Some((0x2000_0000, 512 * 1024 * 1024))
    );
    drain_m8_install_reservations();
}

#[test]
fn flash_window_pads_code_only_image_to_4mib() {
    assert_eq!(GUEST_UEFI_FLASH_BASE, 0xFFC0_0000);
    assert_eq!(GUEST_UEFI_FLASH_WINDOW, 4 * 1024 * 1024);
    assert_eq!(
        flash_window_gpa_and_pad(3653632),
        Some((GUEST_UEFI_FLASH_BASE, 0x84000))
    );
    assert_eq!(
        flash_window_gpa_and_pad(GUEST_UEFI_FLASH_WINDOW),
        Some((GUEST_UEFI_FLASH_BASE, 0))
    );
    assert_eq!(
        flash_window_gpa_and_pad(1024 * 1024),
        Some((GUEST_UEFI_FLASH_BASE, 3 * 1024 * 1024))
    );
    assert!(flash_window_gpa_and_pad(4096).is_none());
    let (gpa, pad) = flash_window_gpa_and_pad(3653632).unwrap();
    assert!(alias_ept_covers_reset(gpa, GUEST_UEFI_FLASH_WINDOW));
    assert_eq!(gpa + pad, 0xFFC8_4000);
    assert!(frames_required_firmware_alias(gpa, GUEST_UEFI_FLASH_WINDOW) <= 8);
}

#[test]
fn stamp_empty_ovmf_vars_matches_debian_4m_template() {
    let mut wrong = vec![0xFFu8; 4096];
    assert!(!stamp_empty_ovmf_vars(&mut wrong));
    let mut pad = vec![0xFFu8; OVMF_VARS_FV_BYTES];
    assert!(stamp_empty_ovmf_vars(&mut pad));
    assert_eq!(&pad[0x28..0x2C], b"_FVH");
    assert_eq!(
        u64::from_le_bytes(pad[0x20..0x28].try_into().unwrap()),
        0x84000
    );
    assert_eq!(
        &pad[..OVMF_VARS_EMPTY_PREFIX.len()],
        &OVMF_VARS_EMPTY_PREFIX
    );
    assert!(pad[OVMF_VARS_EMPTY_PREFIX.len()..]
        .iter()
        .all(|&b| b == 0xFF));
    let hdrlen = u16::from_le_bytes(pad[0x30..0x32].try_into().unwrap()) as usize;
    assert_eq!(hdrlen, 0x48);
    let mut sum: u32 = 0;
    for i in (0..hdrlen).step_by(2) {
        sum = sum.wrapping_add(u16::from_le_bytes([pad[i], pad[i + 1]]) as u32);
    }
    assert_eq!(sum & 0xffff, 0);
    assert_eq!(pad[0x5C], 0x5A);
    assert_eq!(pad[0x5D], 0xFE);
    assert_eq!(
        u32::from_le_bytes(pad[0x58..0x5C].try_into().unwrap()),
        0x3ffb8
    );
}

#[test]
fn product_iso_pci_ready_arms_on_virtio_enum_not_ide() {
    crate::devices::ide_cdrom::reset();
    assert!(!guest_uefi_product_iso_pci_ready(false, true));
    let extra = crate::devices::ide_cdrom::MOCK_EFI_ISO_BYTES + crate::devices::ide_cdrom::ISO_SECTOR;
    let iso = vec![0u8; extra];
    assert!(crate::devices::ide_cdrom::present(&iso, 9));
    assert!(guest_uefi_product_iso_pci_ready(false, true));
    assert!(
        !guest_uefi_firmware_hlt_skip_after_inject(true, 16385, 12, true, 0),
        "do not skip CpuSleep before first ATA"
    );
    assert!(!guest_uefi_firmware_hlt_skip_after_inject(true, 16385, 12, false, 0));
    assert!(
        guest_uefi_firmware_hlt_skip_after_inject(true, 1, 12, true, 1),
        "product ISO skip CpuSleep only after PACKET"
    );
    assert!(
        guest_uefi_firmware_hlt_wait_for_irq(true, 1, 12, true, 0),
        "iron b5c3a9c: wait for PIT before ATA"
    );
    assert!(
        !guest_uefi_firmware_skip_pit_inject(false, 0x20, 0),
        "allow PIT before first ATA"
    );
    assert!(!guest_uefi_firmware_skip_pit_inject(false, 0x2E, 0));
    assert_eq!(
        guest_uefi_firmware_force_if_for_inject(false, 0),
        1 << 9,
        "firmware force IF for inject after ataio"
    );
    assert!(guest_uefi_firmware_arm_ata_gsi14(false));
    assert!(guest_uefi_firmware_prefer_ata_irr(false, 1));
    assert!(guest_uefi_firmware_ata_irr_only(false));
    assert!(!guest_uefi_firmware_ata_irr_only(true));
    assert!(guest_uefi_firmware_take_ioapic_ata(false));
    assert!(!guest_uefi_firmware_take_ioapic_ata(true));
    assert!(guest_uefi_firmware_pic_ata(false, true));
    assert!(!guest_uefi_firmware_pic_ata(true, true));
    assert!(!guest_uefi_firmware_pic_ata(false, false));
    assert!(
        guest_uefi_hlt_stall_quiet_tick(1, 12, true, 0),
        "product ISO quiet tick arms with the window, not n>16384"
    );
    assert!(!guest_uefi_product_iso_pci_ready(false, false));
    crate::devices::ide_cdrom::reset();
}

#[test]
fn rep_insw_fills_identify_word0() {
    crate::devices::ide_cdrom::reset();
    assert!(crate::devices::ide_cdrom::present_placeholder());
    assert_eq!(
        crate::devices::ide_cdrom::host_identify_word0(),
        Some(0x85C0)
    );
    crate::devices::ide_cdrom::reset();
    assert!(crate::devices::ide_cdrom::present_placeholder());
    let _ = crate::devices::ide_cdrom::ata_io(0x01F7, false, 1, 0xA1);
    let mut buf = vec![0u8; 512];
    let mut addr = 0u64;
    let count = guest_uefi_io_string_count(GUEST_UEFI_IO_QUAL_REP_INSW_1F0, 256);
    assert_eq!(count, 256);
    for _ in 0..count {
        let word = crate::devices::ide_cdrom::ata_io(0x01F0, true, 2, 0);
        assert_eq!(store_low_ram_at(&mut buf, addr, word, 2), 2);
        addr = guest_uefi_io_string_advance(addr, 2, false);
    }
    assert_eq!(addr, 512);
    assert_eq!(load_low_ram_at(&buf, 0, 2), Some(0x85C0));
    crate::devices::ide_cdrom::reset();
}

#[test]
fn cr_access_qual_cr8() {
    assert!(cr_access_is_cr8(8));
    assert!(cr_access_is_cr8(8 | (1 << 4)));
    assert!(!cr_access_is_cr8(4));
    assert!(!cr_access_is_cr8(0));
}

#[test]
fn raynu_f_linux_syscall_wrmsr_passthrough() {
    use crate::sched::msr_firewall::{
        classify_msr, MsrAccess, MsrAction, MSR_CSTAR, MSR_EFER, MSR_KERNEL_GS_BASE, MSR_LSTAR,
        MSR_SFMASK, MSR_STAR, MSR_TSC_AUX,
    };
    use super::{guest_uefi_linux_fatal_class_exc_stops, guest_uefi_wrmsr_syscall_passthrough};
    for msr in [
        MSR_STAR,
        MSR_LSTAR,
        MSR_CSTAR,
        MSR_SFMASK,
        MSR_KERNEL_GS_BASE,
        MSR_TSC_AUX,
    ] {
        assert!(guest_uefi_wrmsr_syscall_passthrough(msr));
        assert_eq!(
            classify_msr(msr, MsrAccess::Write),
            MsrAction::HostPassthrough
        );
    }
    assert!(!guest_uefi_wrmsr_syscall_passthrough(MSR_EFER));
    assert!(guest_uefi_linux_fatal_class_exc_stops(8));
    assert!(guest_uefi_linux_fatal_class_exc_stops(10));
    assert!(guest_uefi_linux_fatal_class_exc_stops(11));
    assert!(guest_uefi_linux_fatal_class_exc_stops(12));
    assert!(!guest_uefi_linux_fatal_class_exc_stops(0));
    assert!(!guest_uefi_linux_fatal_class_exc_stops(14));
    assert!(!guest_uefi_linux_fatal_class_exc_stops(19));
    assert_eq!(crate::vmx::fields::IDT_VECTORING_INFO, 0x0000_4408);
    assert_eq!(crate::vmx::fields::IDT_VECTORING_ERROR_CODE, 0x0000_440A);
}

/// Nested `659bb41`: `#DF` `cs=0x33` `cr2=0xfffffe00000000e0` is CEA IDT[#PF]
/// under the PTI user CR3. Nested `2bebea7` walk: CEA present both PGDs;
/// leaf NX GPA `0x708f000`. Userspace VM-exit stripped NXE (high-half-only
/// allow). Host-testable walk indices + NXE hold; dump is UEFI-only.
#[test]
fn raynu_f_linux_cea_idt_pt_walk() {
    use super::{
        guest_uefi_efer_nx_should_hold, guest_uefi_efer_with_lma_allow_nx,
        guest_uefi_linux_cea_idt_entry_linear, guest_uefi_pt_pml4_index,
        guest_uefi_pte_gpa, guest_uefi_pte_nx, guest_uefi_pte_present, guest_uefi_pte_user,
        guest_uefi_pte_writable, guest_uefi_pti_kernel_pgd_gpa,
        GUEST_UEFI_EFER_LMA, GUEST_UEFI_EFER_LME, GUEST_UEFI_EFER_NXE,
        GUEST_UEFI_LINUX_CEA_IDT_BASE, GUEST_UEFI_LINUX_CEA_IDT_LEAF_NESTED_2BEBEA7,
    };
    assert_eq!(GUEST_UEFI_LINUX_CEA_IDT_BASE, 0xfffffe0000000000);
    assert_eq!(guest_uefi_linux_cea_idt_entry_linear(14), 0xfffffe00000000e0);
    assert_eq!(guest_uefi_pt_pml4_index(0xfffffe00000000e0), 508);
    assert_eq!(guest_uefi_pt_pml4_index(GUEST_UEFI_LINUX_CEA_IDT_BASE), 508);
    assert_eq!(guest_uefi_pti_kernel_pgd_gpa(0x2e1f804), 0x2e1e000);
    let leaf = GUEST_UEFI_LINUX_CEA_IDT_LEAF_NESTED_2BEBEA7;
    assert_eq!(leaf, 0x8000_0000_0708_f121);
    assert!(guest_uefi_pte_present(leaf));
    assert!(!guest_uefi_pte_writable(leaf));
    assert!(!guest_uefi_pte_user(leaf));
    assert!(guest_uefi_pte_nx(leaf));
    assert_eq!(guest_uefi_pte_gpa(leaf), 0x708f000);
    assert!(guest_uefi_efer_nx_should_hold(true, false, false, false));
    assert!(guest_uefi_efer_nx_should_hold(false, true, false, false));
    assert!(guest_uefi_efer_nx_should_hold(false, false, true, false));
    assert!(!guest_uefi_efer_nx_should_hold(false, false, false, false));
    assert_eq!(
        guest_uefi_efer_with_lma_allow_nx(
            GUEST_UEFI_EFER_LME | GUEST_UEFI_EFER_NXE,
            true,
            false
        ),
        GUEST_UEFI_EFER_LME | GUEST_UEFI_EFER_LMA
    );
    let src = super::GUEST_UEFI_SRC;
    assert!(src.contains("linux pt walk"));
    assert!(src.contains("fn guest_uefi_linux_cea_idt_entry_linear"));
    assert!(src.contains("fn guest_uefi_pti_kernel_pgd_gpa"));
    assert!(src.contains("fn guest_uefi_efer_nx_should_hold"));
    assert!(src.contains("RAYNU_F_LINUX_HANDOFF.load"));
    assert!(src.contains("dump_linux_pt_walk_nowait"));
    assert!(src.contains("user-idtr"));
    assert!(src.contains("kern-idtr"));
    assert!(src.contains("write_str_nowait(\"boot: guest-UEFI linux syscall WRMSR"));
    assert!(src.contains("write_str_nowait(\" efer=0x\")"));
    assert_eq!(super::RAYNU_F_RESET_MAX, 1);
    assert_eq!(super::reset_limit(false), 1);
    assert_eq!(super::reset_limit(true), 8);
    assert_eq!(super::RAYNU_F_GDT_LIMIT, 0x27);
    assert_eq!(super::RAYNU_F_TR_SELECTOR, 0x18);
    let tss = super::raynu_f_tss64_desc(0x00A1_0040, super::RAYNU_F_TSS_LIMIT);
    assert_eq!(tss[0], 0x67);
    assert_eq!(tss[5], 0x8B, "busy 64-bit TSS");
    assert_eq!(&tss[2..5], &[0x40, 0x00, 0xA1]);
    assert!(src.contains("fn raynu_f_reset_relaunch"));
    assert!(src.contains("fn raynu_f_on_guest_reset"));
    assert!(src.contains("fn raynu_f_reset_vmcs_guest_state"));
    assert!(src.contains("begin_second_boot"));
    assert!(src.contains("boot: RayNu-F guest reset requested src="));
    assert!(src.contains("boot: RayNu-F relaunch after reset (F7; not ISO-INSTALL-OK)"));
}

#[test]
fn f7_relaunch_resets_firmware_state_without_a_stack_temporary() {
    // Iron `59ac070` / `34425781629`: Alpine installed to vda and the
    // install marker printed on the R640, then `reboot` → F7 relaunch failed
    // `VMCLEAR/VMPTRLD`. Release asm: `raynu_f_reset_relaunch` reserved
    // 81,024 bytes (`RAYNU_F_STATE = FirmwareState::new()` built PagePool on
    // the stack) on a 16 KiB host stack; the private VMCS was the next frame
    // down, so VMPTRLD read a foreign revision dword.
    let src = super::GUEST_UEFI_SRC;
    assert!(src.contains("static RAYNU_F_STATE_TEMPLATE"));
    assert!(src.contains("RayNu-F F7 template reset"));
    assert!(
        !src.contains("RAYNU_F_STATE = crate::raynu_f::FirmwareState::new()")
            && !src.contains("*st = crate::raynu_f::FirmwareState::new()"),
        "F7 must memcpy the .rdata template, never construct on the stack"
    );
    assert!(src.contains("core::ptr::addr_of!(RAYNU_F_STATE_TEMPLATE)"));
    // The FirmwareState is ~84 KiB; the old 4-page stack could not hold it.
    assert!(core::mem::size_of::<crate::raynu_f::FirmwareState>() > 4 * 4096);
    assert!(core::mem::size_of::<crate::raynu_f::FirmwareState>() < 128 * 1024);
    // Host stack: at least 32 pages + 1 guard page; the guard is checked before VMCLEAR.
    assert!(GUEST_UEFI_HOST_STACK_PAGES >= 256);
    assert!(GUEST_UEFI_HOST_STACK_GUARD_PAGES >= 256);
    assert!(guest_uefi_host_stack_headroom(GUEST_UEFI_HOST_STACK_PAGES, 143_328) > 0);
    // ADR-022: every guest slot exits onto this one host stack. There is no
    // second copy of the firmware, the exit handler, or the stack.
    assert!(!src.contains("COMPANION_HOST_STACK"));
    assert!(!src.contains("SEAT_HOST_RSP"));
    assert!(!src.contains("seat_firmware_service"));
    assert!(vmcs_io_bitmap_addr_ok(0x51e000));
    assert!(!vmcs_io_bitmap_addr_ok(0x51e010));
    assert!(!vmcs_io_bitmap_addr_ok(0));
    assert!(src.contains("publish_f7_disk"));
    assert!(src.contains("guid="));
    assert!(src.contains("d.start_image"));
    assert!(src.contains("d.exit_image"));
    assert!(src.contains("ServiceId::InitrdLoadFile"));
    assert!(src.contains("publish_loaded_image"));
    assert!(src.contains("set_high_region("));
    assert!(vmexit_intr_is_hw_exception(0x8000_0b08, 8));
    assert!(!vmexit_intr_is_hw_exception(0x8000_0b08, 14));
    assert!(guest_uefi_host_stack_headroom(4, 81_024) < 0, "16 KiB overflowed");
    assert!(guest_uefi_host_stack_headroom(GUEST_UEFI_HOST_STACK_PAGES, 81_024) > 0);
    let guard = [GUEST_UEFI_HOST_STACK_GUARD_BYTE; 4096];
    assert!(guest_uefi_host_stack_guard_ok(&guard));
    let mut breached = guard;
    breached[4095] = 0;
    assert!(!guest_uefi_host_stack_guard_ok(&breached));
    assert!(!guest_uefi_host_stack_guard_ok(&[]));
    assert!(src.contains("fn guest_uefi_host_stack_guard_intact"));
    assert!(src.contains("fn raynu_f_launch_vmcs_fail"));
    assert!(src.contains("boot: guest-UEFI host stack top=0x"));
    assert!(src.contains("boot: RayNu-F launch failed: "));
    assert!(src.contains("(F2b/F7; guest-UEFI host stack guard; not ISO-INSTALL-OK)"));
    assert!(!src.contains("launch failed: VMCLEAR/VMPTRLD (F2b)\""));
    // The queued `guest reset requested src=` line is flushed before share
    // mode ends (iron `59ac070` lost it).
    assert!(src.contains("serial::flush_guest_tx()"));
    assert!(src.contains("iron reboot-to-disk CLOSED on 56a3ffd run 34480107961"));
    assert!(src.contains("Phase B SPA start CLOSED on iron f72b4276 / 34552377351"));
}

#[test]
fn raynu_f_wall_cap_bounds_the_loader_phase_by_time_not_exits() {
    // Iron `975f8fc` / `34474850361`: the F7 relaunch worked (GPT ESP, GRUB
    // 2.12 menu on the installed disk, "executed automatically in 2s"), then
    // `stop exit-cap exits=1048577 svc=492778`. GRUB's `run_menu` polls
    // `grub_getkey_noblock` with no idle — ReadKeyStroke (svc) + serial LSR
    // (I/O) per iteration — so an R640 made 1 M exits inside the 2 s timeout.
    // A count is not a time bound; the wall clock is.
    let src = super::GUEST_UEFI_SRC;
    assert!(RAYNU_F_EXIT_CAP >= 1 << 28, "count cap must not fire before GRUB's timeout on iron");
    assert!((60..=600).contains(&RAYNU_F_WALL_CAP_S), "wall cap bounded but generous");
    assert_eq!(RAYNU_F_WALL_CHECK_MASK, 0xFFF);
    // 2.1 GHz TSC: 1 M exits at ~1 µs each is ~1 s — far under the cap.
    let hz = 2_095_615_600u64;
    assert_eq!(raynu_f_wall_elapsed_ms(1_000, 1_000 + hz, hz), 1_000);
    assert_eq!(raynu_f_wall_elapsed_ms(1_000, 1_000 + hz / 2, hz), 500);
    assert_eq!(raynu_f_wall_elapsed_ms(5_000, 1_000, hz), 0, "saturating");
    assert!(!raynu_f_wall_cap_hit(1_000, 1_000 + 2 * hz, hz, RAYNU_F_WALL_CAP_S), "2 s GRUB timeout survives");
    assert!(!raynu_f_wall_cap_hit(1_000, 1_000 + 30 * hz, hz, RAYNU_F_WALL_CAP_S), "Ubuntu 30 s menu survives");
    assert!(!raynu_f_wall_cap_hit(1_000, 1_000 + 180 * hz, hz, RAYNU_F_WALL_CAP_S), "90f64bcf 180 s stop must not repeat");
    assert!(!raynu_f_wall_cap_hit(1_000, 1_000 + RAYNU_F_WALL_CAP_S * hz, hz, RAYNU_F_WALL_CAP_S), "exactly cap: not hit");
    assert!(raynu_f_wall_cap_hit(1_000, 1_000 + (RAYNU_F_WALL_CAP_S + 1) * hz, hz, RAYNU_F_WALL_CAP_S));
    assert!(!raynu_f_wall_cap_hit(0, u64::MAX, hz, RAYNU_F_WALL_CAP_S), "unarmed base never trips");
    // Uncalibrated clock falls back to 1 GHz like the service clock.
    assert_eq!(raynu_f_wall_elapsed_ms(0, 3_000_000_000, 0), 3_000);
    // rdtsc only every 4096 exits on the hot path.
    assert!(raynu_f_wall_check_due(0));
    assert!(raynu_f_wall_check_due(4096));
    assert!(!raynu_f_wall_check_due(1));
    assert!(!raynu_f_wall_check_due(1_048_577));
    // Surface: launch stamps the base, the exit path checks it, the stop
    // summary prints the elapsed wall time.
    assert!(src.contains("RAYNU_F_LAUNCH_TSC.store(cpu::rdtsc().max(1)"));
    assert!(src.contains("raynu_f_stop(\"wall-cap\")"));
    assert!(src.contains("raynu_f_stop(\"exit-cap\")"));
    assert!(src.contains(" wall_ms="));
    assert!(src.contains("RayNu-F wall cap"));
}

#[test]
fn uart_line_rate_pace_clamps_preempt_without_stealing_the_nominal_tick() {
    // guest UART line-rate pace: iron `916af96` / `34420783162` — every
    // THRE-chain link agreed, but with `idle=poll` the only exits were ~15
    // preemption ticks a second and each drained one byte toward SOL, so
    // apk's console never emptied. While the shared TX ring holds bytes the
    // preemption timer is clamped to UART_PACE_US; the nominal HPET/PIT
    // tick keeps its deadline and paced exits are not time ticks.
    assert!(guest_uefi_uart_pace_wanted(true, true, 1));
    assert!(!guest_uefi_uart_pace_wanted(true, true, 0), "empty ring: nominal");
    assert!(!guest_uefi_uart_pace_wanted(false, true, 100), "firmware / iso=0 never pace");
    assert!(!guest_uefi_uart_pace_wanted(true, false, 100));
    assert_eq!(UART_PACE_US, 250);
    // 2.1 GHz Xeon, IA32_VMX_MISC shift 5: 250 µs = 525_000 TSC = 16_406 ticks.
    assert_eq!(guest_uefi_uart_pace_ticks(2_100_000_000, 5), 16_406);
    // Uncalibrated TSC falls back to 2 GHz; never zero ticks.
    assert_eq!(guest_uefi_uart_pace_ticks(0, 5), 15_625);
    assert_eq!(guest_uefi_uart_pace_ticks(1, 31), 1);
    // Nominal reload 0x100000 at shift 5 = 33.5M TSC. Far from the deadline:
    // clamp and mark paced.
    let reload = 0x0010_0000u32;
    let pace = 16_406u32;
    let now = 1_000_000_000u64;
    let due = now + (u64::from(reload) << 5);
    assert_eq!(guest_uefi_preempt_arm(reload, true, pace, now, due, 5), (pace, true));
    // Within one pacing period of the deadline: arm the remainder, real tick.
    let close = due - (u64::from(pace) << 5) + 32;
    let (v, paced) = guest_uefi_preempt_arm(reload, true, pace, close, due, 5);
    assert!(!paced && v <= pace && v >= 1, "v={v}");
    // Deadline already passed: fire at once as a real tick.
    assert_eq!(guest_uefi_preempt_arm(reload, true, pace, due + 1, due, 5), (1, false));
    // Not pacing: plain reload.
    assert_eq!(guest_uefi_preempt_arm(reload, false, pace, now, due, 5), (reload, false));
    assert_eq!(guest_uefi_preempt_arm(0, true, pace, now, due, 5), (0, false));
    let src = super::GUEST_UEFI_SRC;
    assert!(src.contains("guest UART line-rate pace"));
    assert!(src.contains("fn arm_preempt_on_resume"));
    assert!(src.contains("UART_PACE_EXIT.load(Ordering::Acquire)"));
    assert!(src.contains("cpu::rdmsr(IA32_VMX_MISC)"));
    assert!(src.contains("virtio MMIO kick throttle"));
    assert!(src.contains("\" pace=\""));
    assert!(src.contains("\" fifo=\""));
    assert!(include_str!("../boot/serial.rs").contains("guest UART TX ring room"));
    assert!(include_str!("../boot/serial.rs").contains("guest UART COM2 FIFO burst"));
    assert!(include_str!("../boot/raynu_f_flag.rs").contains("Always — RayNu-F"));
}

#[test]
fn pit_wall_deadline_survives_unpaced_resumes() {
    // M8.9 PIT wall deadline: the preemption countdown only runs in guest
    // mode and was re-armed to the full reload at every un-paced resume,
    // so a guest exiting more often than ~64 ms never reached a preemption
    // exit and `raise_pit` starved. The installed Ubuntu disk has no LAPIC
    // timer (`APIC: ... virtual wire mode setup with no configuration`),
    // so a starved PIT is a stopped clock. Keep the deadline across resumes.
    let reload = 0x0010_0000u32;
    let shift = 7u32;
    let period = u64::from(reload) << shift;
    let t0 = 5_000_000_000u64;
    // No deadline yet: start one.
    let due = guest_uefi_preempt_nominal_due(0, t0, reload, shift);
    assert_eq!(due, t0 + period);
    // Exits 1 ms apart keep the same deadline instead of pushing it out.
    let t1 = t0 + 2_100_000;
    assert_eq!(guest_uefi_preempt_nominal_due(due, t1, reload, shift), due);
    let t2 = due - 1;
    assert_eq!(guest_uefi_preempt_nominal_due(due, t2, reload, shift), due);
    // The remainder is what gets armed, never more than reload, never zero.
    assert_eq!(guest_uefi_preempt_unpaced_value(reload, t0, due, shift), reload);
    let v1 = guest_uefi_preempt_unpaced_value(reload, t1, due, shift);
    assert!(v1 < reload && v1 > 0, "v1={v1}");
    assert_eq!(v1, ((due - t1) >> shift) as u32);
    assert_eq!(guest_uefi_preempt_unpaced_value(reload, t2, due, shift), 1);
    assert_eq!(guest_uefi_preempt_unpaced_value(reload, due, due, shift), 1);
    assert_eq!(guest_uefi_preempt_unpaced_value(reload, due + 10, due, shift), 1);
    assert_eq!(guest_uefi_preempt_unpaced_value(0, t0, due, shift), 0);
    // Once the tick fired (or is overdue) the next deadline starts from now.
    let late = due + 3 * period;
    assert_eq!(guest_uefi_preempt_nominal_due(due, due, reload, shift), due + period);
    assert_eq!(guest_uefi_preempt_nominal_due(due, late, reload, shift), late + period);
    let src = super::GUEST_UEFI_SRC;
    assert!(src.contains("M8.9 PIT wall deadline"));
    let arm = src
        .split_once("fn arm_preempt_on_resume()")
        .map(|(_, rest)| rest.split_once("\n}\n").map(|(body, _)| body).unwrap_or(rest))
        .unwrap();
    assert!(arm.contains("guest_uefi_preempt_nominal_due("));
    assert!(arm.contains("guest_uefi_preempt_unpaced_value("));
    assert!(
        !arm.contains("!PREEMPT_UART_PACED.load(Ordering::Acquire)\n        ||"),
        "deadline must not restart on every un-paced resume"
    );
}

#[test]
fn net_post_tx_trace_prints_at_tx_then_2s_then_10s_and_on_stop() {
    // M8.9 post-TX trace: iron `ccf68f7c` — `ip link set enp0s5 up`
    // returned, `tx=1 sent=1`, then neither `timeout` nor the console
    // came back while the SPA kept ticking and Stop found `poll_idle`
    // (`0x34` at `0x11c5e8`). COM2 printed nothing between the frame and
    // Stop. The trace prints one line at the first frame, at +2 s, at
    // +10 s and on Stop, each with deltas since the frame.
    let hz = 2_100_000_000u64;
    assert!(!guest_uefi_net_trace_begins(0, 0, 0), "no frame yet");
    assert!(guest_uefi_net_trace_begins(0, 1, 0), "first frame starts the trace");
    assert!(!guest_uefi_net_trace_begins(1, 5, 0), "already started");
    // Net counters are not reset per Start: a second launch waits for a
    // frame of its own.
    assert!(!guest_uefi_net_trace_begins(0, 1, 1), "frame from the previous launch");
    assert!(guest_uefi_net_trace_begins(0, 2, 1));
    let t0 = 10_000_000_000u64;
    assert_eq!(guest_uefi_net_trace_due(0, 0, t0, hz), None, "not started");
    assert_eq!(guest_uefi_net_trace_due(1, t0, t0 + hz, hz), None, "1 s: wait");
    assert_eq!(guest_uefi_net_trace_due(1, t0, t0 + 2 * hz, hz), Some(2), "2 s line");
    assert_eq!(guest_uefi_net_trace_due(2, t0, t0 + 3 * hz, hz), None, "3 s: wait");
    assert_eq!(guest_uefi_net_trace_due(2, t0, t0 + 10 * hz, hz), Some(3), "10 s line");
    assert_eq!(guest_uefi_net_trace_due(3, t0, t0 + 60 * hz, hz), None, "done");
    // Stage 1 that missed 2 s still prints the 2 s line first.
    assert_eq!(guest_uefi_net_trace_due(1, t0, t0 + 30 * hz, hz), Some(2));
    // Uncalibrated TSC falls back to 2 GHz.
    assert_eq!(guest_uefi_net_trace_due(1, t0, t0 + 4_000_000_000, 0), Some(2));
    let src = super::GUEST_UEFI_SRC;
    assert!(src.contains("boot: M8.9 net post-tx "));
    for field in [
        " exits=", " pre=", " pace=", " io=", " ept=", " ext=", " win=", " hlt=", " pit=",
        " inj=", " skip_exc=", " skip_unarmed=", " skip_idle=", " skip_if0=", " skip_none=",
        " skip_pit=", " skip_prep=", " take0=", " take4=", " take11=", " pic_m=", " pic_s=",
        " netisr=", " netarm=", " lirr=", " ltmr=", " if=", " ist=", " winx=", " armed=",
        " paced=", " txring=",
    ] {
        assert!(src.contains(field), "trace field {field}");
    }
    // Every early return in the inject path is counted.
    let inject = src
        .split_once("unsafe fn try_inject_guest_irq()")
        .map(|(_, rest)| rest)
        .unwrap();
    let inject = inject
        .split_once("fn set_guest_uefi_interrupt_window")
        .unwrap()
        .0;
    for skip in [
        "INJECT_SKIP[INJECT_SKIP_EXC]",
        "INJECT_SKIP[INJECT_SKIP_UNARMED]",
        "INJECT_SKIP[INJECT_SKIP_IDLE]",
        "INJECT_SKIP[INJECT_SKIP_WINDOW]",
        "INJECT_SKIP[INJECT_SKIP_NONE]",
        "INJECT_SKIP[INJECT_SKIP_PIT]",
        "INJECT_SKIP[INJECT_SKIP_PREP]",
    ] {
        assert!(inject.contains(skip), "{skip}");
    }
    // The exit path buckets Linux exits and ticks the trace; Stop prints it.
    let exit = src.split_once("pub unsafe extern \"C\" fn guest_uefi_vmexit(").unwrap().1;
    assert!(exit.contains("note_linux_exit_kind(reason & 0xFFFF, pace_exit);"));
    assert!(exit.contains("net_trace_tick(reason & 0xFFFF, rip);"));
    let stop = src.split_once("unsafe fn raynu_f_stop(why: &str)").unwrap().1;
    let stop_head = stop.split_once("leave_to_e4();").unwrap().0;
    assert!(stop_head.contains("net_trace_on_stop();"));
    let collapse = stop_head.find("smp_collapse()").expect("collapse");
    let reset = stop_head.find("guest_nvme::reset()").expect("reset");
    assert!(collapse < reset, "collapse sibling APs before device reset");
    assert!(!stop_head.contains("serial::write_"));
    assert!(!stop_head.contains("serial::flush_guest_tx()"));
    let begin = stop_head.find("stop_log_begin()").expect("begin");
    let trace = stop_head.find("net_trace_on_stop()").expect("trace");
    let end = stop_head.find("stop_log_end()").expect("end");
    let disarm = stop_head.find("b13d19_disarm_slot(s)").expect("disarm");
    assert!(begin < trace && trace < end && end < disarm);
    let smp = include_str!("guest_uefi/smp.rs");
    let staging = smp
        .split("pub fn stop_log_staging()")
        .nth(1)
        .expect("staging")
        .split("pub fn stop_log_byte")
        .next()
        .expect("staging end");
    assert!(staging.contains("this_core() == 0"));
    let serial = include_str!("../boot/serial.rs");
    let flush = serial
        .split("pub fn flush_guest_tx()")
        .nth(1)
        .expect("flush")
        .split("fn flush_guest_tx_locked")
        .next()
        .expect("flush end");
    let lock = flush.find("SerialGuard::lock()").expect("lock in loop");
    let spin = flush.find("spin_loop()").expect("spin");
    assert!(lock < spin);
    assert!(flush.contains("loop {"));
    let locked = serial
        .split("fn write_str_locked")
        .nth(1)
        .expect("locked")
        .split("pub fn write_line")
        .next()
        .expect("locked end");
    assert!(!locked.contains("stop_log_staging"));
    let nowait = serial
        .split("fn write_str_nowait_locked")
        .nth(1)
        .expect("nowait locked")
        .split("pub fn write_line_nowait")
        .next()
        .expect("nowait end");
    assert!(!nowait.contains("stop_log_staging"));
    assert!(stop
        .split_once("leave_to_e4();")
        .unwrap()
        .0
        .contains("crate::devices::guest_nvme::reset();"));
    assert!(stop
        .split_once("leave_to_e4();")
        .unwrap()
        .0
        .contains("crate::devices::guest_hyperv::reset();"));
    assert!(stop
        .split_once("leave_to_e4();")
        .unwrap()
        .0
        .contains("crate::devices::guest_e1000e::reset();"));
    assert!(include_str!("../devices/guest_irq.rs").contains("pub fn pic_snap()"));
    assert!(include_str!("../devices/guest_virtio_net.rs").contains("pub fn irq_state()"));
}

#[test]
fn idt_vectoring_reinjects_a_lost_external_interrupt_and_the_trace_shows_eois() {
    // Iron `0dcc1cea` (first run with the post-TX trace): at +2 s
    // `take11=1 take0=1 inj=2`, but `netisr=1` never cleared and the slave
    // 8259 still had ISR=0x08 at +10 s — the IRQ 11 vector was INTA'd and
    // injected, yet its handler never ran. Master ISR went 0x05 → 0x01 on
    // the IRQ 0 EOI (the OCW2 bug, see guest_irq_test), so with IRQ 0
    // "in service" no PIT was offered again (`pit=108 take0=1`) and
    // `timeout 1 sleep 5` never returned while Enter still echoed (IRQ 4
    // is not blocked by our model). The one architectural way to lose an
    // injected event is a VM exit during its delivery: the exit path now
    // reads IDT_VECTORING_INFO and queues the vector for the next entry.
    let valid = 1u32 << 31;
    assert_eq!(guest_uefi_idt_vectoring_reinject(0), None, "nothing in flight");
    assert_eq!(guest_uefi_idt_vectoring_reinject(0x3B), None, "valid bit clear");
    assert_eq!(
        guest_uefi_idt_vectoring_reinject(valid | 0x3B),
        Some(valid | 0x3B),
        "external interrupt 0x3B (Linux IRQ 11) is queued again"
    );
    assert_eq!(
        guest_uefi_idt_vectoring_reinject(valid | 0x30),
        Some(valid | 0x30),
        "PIT vector too"
    );
    // Type, error-code and reserved bits are not carried: external
    // interrupts have none, and the vector is all the next entry needs.
    assert_eq!(
        guest_uefi_idt_vectoring_reinject(valid | (1 << 11) | 0x3B),
        Some(valid | 0x3B)
    );
    for ty in 2u32..=7 {
        assert_eq!(
            guest_uefi_idt_vectoring_reinject(valid | (ty << 8) | 0x0E),
            None,
            "type {ty} (NMI / exception / software) is left to the reflect paths"
        );
    }
    let src = super::GUEST_UEFI_SRC;
    let exit = src.split_once("pub unsafe extern \"C\" fn guest_uefi_vmexit(").unwrap().1;
    let exit = exit.split_once("net_trace_tick(reason & 0xFFFF, rip);").unwrap().0;
    assert!(
        exit.contains("ops::vmread(IDT_VECTORING_INFO)"),
        "Linux exit path reads IDT-vectoring info before the trace tick"
    );
    assert!(exit.contains("IDTV_SEEN.fetch_add(1"));
    assert!(exit.contains("REINJECT_INFO.store(info, Ordering::Release)"));
    // Re-inject happens before any new take, after the exception guard,
    // and is the only thing injected on that entry.
    let inject = src.split_once("unsafe fn try_inject_guest_irq()").unwrap().1;
    let (before_reinject, after_reinject) =
        inject.split_once("let reinject = REINJECT_INFO.swap(0, Ordering::AcqRel);").unwrap();
    assert!(before_reinject.contains("INJECT_SKIP[INJECT_SKIP_EXC]"));
    assert!(!before_reinject.contains("INJECT_SKIP[INJECT_SKIP_UNARMED]"));
    let block = after_reinject.split_once("INJECT_SKIP[INJECT_SKIP_UNARMED]").unwrap().0;
    assert!(block.contains("ops::vmwrite(VM_ENTRY_INTERRUPTION_INFO, u64::from(reinject))"));
    assert!(block.contains("REINJECT_N.fetch_add(1"));
    assert!(block.contains("return;"));
    // Both launch resets drop a stale re-inject.
    assert_eq!(src.matches("REINJECT_INFO.store(0, Ordering::Release);").count(), 2);
    // The trace prints EOI counts, last OCW2 bytes and the re-inject counters.
    for field in [" eoi_m=", " eoi_s=", " idtv=", " reinj=", " ocw2="] {
        assert!(src.contains(field), "trace field {field}");
    }
    assert!(src.contains("const NET_TRACE_N: usize = 25;"));
    // Iron d7e2e24f: the wire view rides on the same lines.
    let dump = src.split_once("unsafe fn net_trace_dump(").unwrap().1;
    let dump = dump.split_once("unsafe fn net_trace_tick(").unwrap().0;
    assert!(dump.contains("net_wire_dump();"));
    for field in [
        " vtx=", " vrx=", " sent=", " held=", " wire=", " bmsr=", " bmcr=", " lpa=", " macst=",
        " macmode=", " wtx=", " wrx=", " fcs=", " txp=", " rcb=",
    ] {
        assert!(dump.contains(field), "wire field {field}");
    }
    assert!(dump.contains("crate::mgmt::bcm5720_mmio::egress_wire()"));
}

#[test]
fn cpuid_names_n_cpus_and_leaves_topology_leaves_alone() {
    use crate::sched::msr_firewall::CpuidRegs;
    let base = CpuidRegs {
        eax: 0x0000_0600 | (1 << 5) | 1,
        ebx: 0x0000_1234,
        ecx: 0,
        edx: 0,
    };
    let r = super::guest_uefi_cpuid_smp(base, 1, 1, 2);
    assert_eq!((r.ebx >> 16) & 0xFF, 2);
    assert_eq!((r.ebx >> 24) & 0xFF, 1);
    assert_ne!(r.edx & super::CPUID_EDX_HTT, 0);
    // Level 1 (eax[7:5] == 1): core field stays 0. Package field is n-1.
    let l1 = CpuidRegs {
        eax: (1 << 5) | 1,
        ebx: 0,
        ecx: 0,
        edx: 0,
    };
    let c = super::guest_uefi_cpuid_smp(l1, 4, 0, 2);
    assert_eq!((c.eax >> 26) & 0x3F, 1);
    assert_eq!((c.eax >> 14) & 0xFFF, 0);
    let l3 = CpuidRegs {
        eax: (3 << 5) | 1,
        ebx: 9,
        ecx: 0,
        edx: 0,
    };
    let c3 = super::guest_uefi_cpuid_smp(l3, 4, 0, 4);
    assert_eq!((c3.eax >> 26) & 0x3F, 3);
    assert_eq!((c3.eax >> 14) & 0xFFF, 3, "4 is already a power of two");
    let topo = CpuidRegs {
        eax: 0x11,
        ebx: 0x22,
        ecx: 0x33,
        edx: 0x44,
    };
    let b = super::guest_uefi_cpuid_smp(topo, 0xB, 1, 4);
    assert_eq!((b.eax, b.ebx, b.ecx, b.edx), (0x11, 0x22, 0x33, 0x44));
}

#[test]
fn sipi_entry_and_mirror_masks_and_ap_state() {
    assert_eq!(super::sipi_entry(0x08), (0x0800, 0x8000, 0));
    assert_eq!(super::sipi_entry(0), (0, 0, 0));
    let primary = (1u64 << 2) | (1u64 << 22) | (1u64 << 31);
    assert_eq!(super::ap_mirror_primary(primary), 1u64 << 31);
    let entry = (1u64 << 9) | (1u64 << 15);
    assert_eq!(super::ap_mirror_entry(entry), 1u64 << 15);
    assert_eq!(super::ap_state_step(super::AP_OFF, true, false), super::AP_WAIT_SIPI);
    assert_eq!(
        super::ap_state_step(super::AP_WAIT_SIPI, false, true),
        super::AP_RUNNING
    );
    assert_eq!(
        super::ap_state_step(super::AP_RUNNING, false, true),
        super::AP_RUNNING,
        "a second SIPI does not move a running AP"
    );
}


#[test]
fn console_exits_take_the_gate1_path() {
    let g = super::GUEST_UEFI_SRC;
    let exit = g.find("fn guest_uefi_vmexit(").expect("vmexit");
    let body = &g[exit..exit + 2500];
    assert!(
        !body.contains("linux_com_fast"),
        "gate 1 answered COM on the normal exit path"
    );
    assert!(body.contains("tick_spa_outside_guest_lock()"));
}

#[test]
fn a_vcpu_is_placed_when_it_starts_and_collapse_recalls_it() {
    let g = super::GUEST_UEFI_SRC;
    let start = g.find("unsafe fn ap_start(").expect("ap_start");
    let body = &g[start..start + 4800];
    assert!(
        body.contains("place_running_vcpu(s, v, ap)"),
        "SIPI homes the new vCPU"
    );
    let collapse = g.find("unsafe fn smp_collapse()").expect("collapse");
    assert!(g[collapse..collapse + 900].contains("recall_cores("));
    assert!(g.contains("fn bind_host_rsp()"));
    assert!(g.contains("pub unsafe fn on_ap_wake("));
}

#[test]
fn smp_service_precedes_inject_and_collapse_is_on_the_leave_paths() {
    let g = super::GUEST_UEFI_SRC;
    let call = g.find("smp_service();").expect("smp_service");
    let inj = g[call..].find("try_inject_guest_irq();").expect("inject");
    assert!(inj < 120, "INIT/SIPI drain before inject");
    let leave = g.find("unsafe fn leave_to_e4()").expect("leave");
    let left = g[leave..].find("guest_sched::on_guest_left()").expect("left");
    assert!(g[leave..leave + left].contains("smp_collapse()"));
    let reset = g.find("unsafe fn raynu_f_reset_relaunch(").expect("reset");
    let flush = g[reset..].find("serial::flush_guest_tx()").expect("flush");
    assert!(g[reset..reset + flush].contains("smp_collapse()"));
}

#[test]
fn lapic_deadline_clamps_preemption_and_wakes_a_halt_with_one_tick() {
    let now = 1_000_000u64;
    let shift = 5u32;
    let quantum = 1_000u32;
    assert_eq!(
        super::guest_uefi_lapic_preempt_clamp(quantum, false, now, Some(now + 100), shift, false, true),
        (3, true)
    );
    assert_eq!(
        super::guest_uefi_lapic_preempt_clamp(
            quantum,
            false,
            now,
            Some(now + 1_000_000),
            shift,
            false,
            true
        ),
        (quantum, false)
    );
    assert_eq!(
        super::guest_uefi_lapic_preempt_clamp(quantum, false, now, Some(now), shift, true, true),
        (1, true),
        "1-tick paced exit"
    );
    assert_eq!(
        super::guest_uefi_lapic_preempt_clamp(quantum, false, now, Some(now), shift, false, false),
        (quantum, false),
        "pre-Linux leaves the quantum"
    );
    let g = super::GUEST_UEFI_SRC;
    let halt = g.find("pub unsafe fn ap_halt_pause(").expect("halt");
    let body = g[halt..]
        .split("pub unsafe fn core0_halt_pause")
        .next()
        .expect("core0 follows ap halt");
    assert!(body.contains("next_deadline_tsc()"));
    assert!(body.contains("remote_recall_and_park(true)"));
    assert!(body.contains("LAPIC_WAKE_PACE.store(true"));
    assert!(g.contains("fn lapic_clamp_arm("));
    let arm = g.find("fn arm_preempt_on_resume()").expect("arm");
    assert!(g[arm..arm + 4000].contains("lapic_clamp_arm("));
}

#[test]
fn mmio_insn_len_is_isolated_per_vcpu() {
    use crate::guest::slot;
    use core::sync::atomic::Ordering;
    slot::set_current(0);
    slot::set_current_vcpu(0);
    super::state::MMIO_INSN_LEN.store(4, Ordering::Release);
    slot::set_current_vcpu(1);
    super::state::MMIO_INSN_LEN.store(8, Ordering::Release);
    assert_eq!(
        super::state::MMIO_INSN_LEN.at(0, 0).load(Ordering::Acquire),
        4
    );
    assert_eq!(
        super::state::MMIO_INSN_LEN.at(0, 1).load(Ordering::Acquire),
        8
    );
    super::state::MMIO_INSN_LEN.at(0, 0).store(0, Ordering::Release);
    super::state::MMIO_INSN_LEN.at(0, 1).store(0, Ordering::Release);
    slot::set_current_vcpu(0);
}

#[test]
fn b13a_above4g_translate_pdpt_and_phys_bits() {
    use core::sync::atomic::Ordering;
    crate::guest::slot::set_current(0);
    assert_eq!(super::above4g_pdpt_index(0x1_0000_0000), 4);
    assert_eq!(super::above4g_pdpt_index(0x10_0000_0000), 64);
    assert_eq!(crate::raynu_f::memory::above4g_bytes_for(0x8000_0000), 0);
    assert_eq!(
        crate::raynu_f::memory::above4g_bytes_for(4 * 1024 * 1024 * 1024),
        2 * 1024 * 1024 * 1024
    );
    super::ABOVE4G_HPA.store(0x2_0000_0000, Ordering::Release);
    super::ABOVE4G_BYTES.store(0x4000_0000, Ordering::Release);
    assert_eq!(
        super::guest_uefi_gpa_to_hpa(0x1_0000_1000),
        Some(0x2_0000_1000)
    );
    assert!(super::guest_uefi_gpa_to_hpa(0x1_4000_0000).is_none());
    super::ABOVE4G_HPA.store(0, Ordering::Release);
    super::ABOVE4G_BYTES.store(0, Ordering::Release);
    assert_eq!(super::guest_uefi_phys_bits(46), super::GUEST_UEFI_PHYS_BITS_IRON_CAP);
    assert_eq!(super::guest_uefi_phys_bits_raynu_f(46), 39);
    assert_eq!(super::guest_uefi_phys_bits_raynu_f(32), 32);
    let src = super::GUEST_UEFI_SRC;
    assert!(src.contains("ABOVE4G_HPA"));
    assert!(src.contains("b23_claim_exclusive(above_hpa, above_alloc)"));
    assert!(src.contains("without_guest_lock"));
    let mut pool = crate::raynu_f::memory::PagePool::new();
    pool.set_above4g_bytes(0x4000_0000);
    let mut runs = [crate::raynu_f::memory::MemRun {
        typ: 0,
        start: 0,
        pages: 0,
    }; crate::raynu_f::memory::MAX_DESCRIPTORS];
    let n = pool.memory_map(0x0200_0000, &mut runs);
    let ecam = runs[..n]
        .iter()
        .position(|r| r.start == crate::devices::guest_platform::ECAM_BASE_GPA)
        .expect("B13-C1 ECAM");
    let fb = runs[..n]
        .iter()
        .position(|r| r.start == crate::raynu_f::memory::FB_MMIO_BASE)
        .expect("E11 framebuffer");
    let above = runs[..n]
        .iter()
        .position(|r| r.start == 0x1_0000_0000 && r.pages * 4096 == 0x4000_0000)
        .expect("above-4 GiB RAM");
    assert_eq!(runs[ecam].typ, crate::raynu_f::memory::EFI_MEMORY_MAPPED_IO);
    assert_eq!(
        runs[ecam].pages * 4096,
        crate::devices::guest_platform::ECAM_BYTES
    );
    assert_eq!(runs[fb].typ, crate::raynu_f::memory::EFI_MEMORY_MAPPED_IO);
    assert_eq!(runs[above].typ, crate::raynu_f::memory::EFI_CONVENTIONAL_MEMORY);
    assert!(ecam < fb);
    assert!(fb < above);
    for i in 1..n {
        assert!(runs[i - 1].start < runs[i].start);
    }
    pool.set_above4g_bytes(0);
    let n2 = pool.memory_map(0x0200_0000, &mut runs);
    assert!(!runs[..n2].iter().any(|r| r.start == 0x1_0000_0000));
    assert!(runs[..n2]
        .iter()
        .any(|r| r.start == crate::raynu_f::memory::FB_MMIO_BASE));
}

#[test]
fn b13a_gva_walker_leaves_and_faults() {
    // Build a tiny 4-level map in a host buffer keyed by GPA.
    let mut mem = vec![0u8; 6 * 4096];
    let cr3 = 0x1000u64;
    let put = |mem: &mut [u8], gpa: u64, val: u64| {
        let off = gpa as usize;
        mem[off..off + 8].copy_from_slice(&val.to_le_bytes());
    };
    // PML4[0] -> PDPT at 0x2000
    put(&mut mem, cr3, 0x2000 | 1);
    // PDPT[0] 1 GiB leaf at GPA 0
    put(&mut mem, 0x2000, 0 | 1 | (1 << 7));
    // PDPT[1] -> PD at 0x3000 for 2 MiB leaf
    put(&mut mem, 0x2000 + 8, 0x3000 | 1);
    put(&mut mem, 0x3000, 0x20_0000 | 1 | (1 << 7));
    // PDPT[2] -> PD 0x4000 -> PT 0x5000 4 KiB
    put(&mut mem, 0x2000 + 16, 0x4000 | 1);
    put(&mut mem, 0x4000, 0x5000 | 1);
    put(&mut mem, 0x5000, 0x8000 | 1);
    let read = |gpa: u64| {
        let off = gpa as usize;
        if off + 8 > mem.len() {
            return None;
        }
        let mut b = [0u8; 8];
        b.copy_from_slice(&mem[off..off + 8]);
        Some(u64::from_le_bytes(b))
    };
    assert_eq!(super::translate_gva_4level(0x1234, cr3, read), Some(0x1234));
    assert_eq!(
        super::translate_gva_4level(0x4000_0100, cr3, read),
        Some(0x20_0100)
    );
    assert_eq!(
        super::translate_gva_4level(0x8000_0010, cr3, read),
        Some(0x8010)
    );
    assert!(super::translate_gva_4level(0x0000_8000_0000_0000, cr3, read).is_none());
    assert!(super::translate_gva_4level(0xC000_0000, cr3, read).is_none());
    // PCID and bit 63 must not leak into the PML4 address.
    let dirty_cr3 = cr3 | 0x8000_0000_0000_0ABC;
    assert_eq!(
        super::translate_gva_4level(0x1234, dirty_cr3, read),
        Some(0x1234)
    );

    // Page-crossing read at a high canonical address that is unmapped.
    let mut out = [0u8; 8];
    let n = super::read_gva_pages(
        0xFFFF_F800_0000_0FFC,
        &mut out,
        cr3,
        read,
        |_, _| 0,
    );
    assert_eq!(n, 0);

    // A GVA that would wrap past u64::MAX must stop instead of wrapping.
    let always = |_gpa: u64| Some(1u64 | 0x8000);
    let mut wrap = [0u8; 8];
    let copied = super::read_gva_pages(
        u64::MAX - 3,
        &mut wrap,
        cr3,
        always,
        |_, buf| {
            buf.fill(0x5a);
            buf.len()
        },
    );
    assert_eq!(copied, 4);
    assert!(!super::write_gva_pages(
        u64::MAX - 3,
        &[1, 2, 3, 4, 5, 6, 7, 8],
        cr3,
        always,
        |_, buf| buf.len(),
    ));
}

#[test]
fn b13a_above4g_identity_span_bounds() {
    let hpa = 0x2_0000_0000u64;
    let above = 0x4000_0000u64;
    assert_eq!(
        super::above4g_identity_span(0x1_0000_0100, 64, above, hpa),
        Some((hpa + 0x100, 64))
    );
    assert_eq!(
        super::above4g_identity_span(0x1_0000_0F00, 0x200, above, hpa),
        Some((hpa + 0xF00, 0x100))
    );
    assert_eq!(
        super::above4g_identity_span(0x1_3FFF_FF00, 0x200, above, hpa),
        Some((hpa + 0x3FFF_FF00, 0x100))
    );
    assert!(super::above4g_identity_span(0x1_4000_0000, 8, above, hpa).is_none());
    assert!(super::above4g_identity_span(0x8000_0000, 8, above, hpa).is_none());
    let src = super::GUEST_UEFI_SRC;
    assert!(src.contains("fn without_guest_lock"));
    assert!(src.contains("slot::set_current_vcpu(v)"));
    assert!(src.contains("take_pending_invept()"));
    for sig in [
        "fn raynu_f_flush_nvram()",
        "fn ensure_above4g_slab()",
        "fn raynu_f_launch_on_stopped_vmcs()",
    ] {
        let at = src.find(sig).unwrap_or_else(|| panic!("missing {sig}"));
        let body = &src[at..at + 12000.min(src.len() - at)];
        assert!(body.contains("without_guest_lock"), "{sig} must drop GuestLock through the helper");
    }
}

#[test]
fn b13c1_hpet_and_ecam_rmw_alu_before_write_mismatch() {
    let src = super::GUEST_UEFI_SRC;
    for sig in ["fn handle_hpet_ept(", "fn handle_ecam_ept("] {
        let at = src.find(sig).unwrap_or_else(|| panic!("missing {sig}"));
        let rest = &src[at + sig.len()..];
        let end = rest.find("\n/// ").unwrap_or(rest.len());
        let body = &src[at..at + sig.len() + end];
        let alu = body
            .find("if op.alu != 0 {")
            .unwrap_or_else(|| panic!("{sig} missing RMW ALU write block"));
        let mismatch = body
            .find("if op.is_write != is_write")
            .unwrap_or_else(|| panic!("{sig} missing is_write mismatch check"));
        assert!(
            alu < mismatch,
            "{sig} must handle op.alu != 0 before op.is_write != is_write"
        );
        assert!(
            !body.contains("if op.alu != 0 && (op.alu_reg_left || !op.is_write)"),
            "{sig} must not skip memory-destination RMW ALU writes"
        );
    }
}

#[test]
fn b13c2_nvme_bar_ept_and_pci_traps() {
    let src = super::GUEST_UEFI_SRC;
    let at = src.find("fn handle_nvme_bar_ept(").expect("handle_nvme_bar_ept");
    let rest = &src[at + 22..];
    let end = rest.find("\n/// ").unwrap_or(rest.len());
    let body = &src[at..at + 22 + end];
    let alu = body.find("if op.alu != 0 {").expect("alu");
    let mismatch = body.find("if op.is_write != is_write").expect("mismatch");
    assert!(alu < mismatch, "NVMe BAR must handle RMW ALU before write mismatch");

    let trap = src
        .find("fn ept_trap_programmed_virtio_bars(")
        .expect("trap");
    let trap_body = &src[trap..trap + 800.min(src.len() - trap)];
    let nvme = trap_body.find("guest_nvme::bar_gpa()").expect("nvme trap");
    let armed = trap_body.find("queues_armed()").expect("queues_armed");
    assert!(nvme < armed, "NVMe 4-page trap must precede queues_armed");

    let pci = src.find("fn handle_pci(").expect("handle_pci");
    let pci_body = &src[pci..pci + 5000.min(src.len() - pci)];
    assert!(pci_body.contains("(bar_off & 0xFC) == 0x10 || (bar_off & 0xFC) == 0x14"));
}

#[test]
fn b13c3a_e1000e_bar_ept_and_pci_traps() {
    let src = super::GUEST_UEFI_SRC;
    let at = src.find("fn handle_e1000e_bar_ept(").expect("handle_e1000e_bar_ept");
    let rest = &src[at + 24..];
    let end = rest.find("\n/// ").unwrap_or(rest.len());
    let body = &src[at..at + 24 + end];
    let alu = body.find("if op.alu != 0 {").expect("alu");
    let mismatch = body.find("if op.is_write != is_write").expect("mismatch");
    assert!(alu < mismatch, "e1000e BAR must handle RMW ALU before write mismatch");

    let trap = src
        .find("fn ept_trap_programmed_virtio_bars(")
        .expect("trap");
    let trap_body = &src[trap..trap + 1400.min(src.len() - trap)];
    let e1000e = trap_body.find("guest_e1000e::bar0_gpa()").expect("e1000e trap");
    let armed = trap_body.find("queues_armed()").expect("queues_armed");
    assert!(e1000e < armed, "e1000e BAR trap must precede queues_armed");
    assert!(trap_body.contains("guest_e1000e::bar3_gpa()"));

    let pci = src.find("fn handle_pci(").expect("handle_pci");
    let pci_body = &src[pci..pci + 4500.min(src.len() - pci)];
    assert!(pci_body.contains("(bar_off & 0xFC) == 0x1C"));

    let stop = src.split_once("unsafe fn raynu_f_stop(why: &str)").unwrap().1;
    assert!(stop
        .split_once("leave_to_e4();")
        .unwrap()
        .0
        .contains("crate::devices::guest_e1000e::reset();"));
    let leave = src
        .split_once("pub(super) unsafe fn leave_to_e4()")
        .expect("leave_to_e4")
        .1;
    assert!(leave.contains("crate::devices::guest_e1000e::reset();"));
}

#[test]
fn b13c3b_slot_reset_and_windows_bar_trap() {
    let src = super::GUEST_UEFI_SRC;
    assert!(src.contains("pub(super) unsafe fn emulate_io_port(port: u16, is_in: bool, size: u64) -> bool"));
    let handle = src
        .split_once("pub(super) unsafe fn handle_io(qual: u64) -> bool")
        .expect("handle_io")
        .1;
    let handle_body = handle.split_once("fn finish_cd_library_read").unwrap().0;
    assert!(handle_body.contains("if emulate_io_port(port, is_in, size)"));
    assert!(!handle_body.contains("finish_cd_library_read()"));
    let string = src
        .split_once("pub(super) unsafe fn handle_io_string(")
        .expect("handle_io_string")
        .1;
    let string_body = string.split_once("fn maybe_virtio_stall_dump").unwrap().0;
    assert!(string_body.contains("if emulate_io_port(port, is_in, u64::from(size))"));
    assert!(string_body.contains("ide_cdrom::take_data_bulk"));
    assert!(string_body.contains("finish_cd_library_read()"));
    let finish = src
        .split_once("fn finish_cd_library_read() -> bool")
        .expect("finish")
        .1;
    let finish_body = finish.split_once("fn maybe_print_fwcfg_pei").unwrap().0;
    let begin = finish_body.find("try_begin_cd_flight()").expect("flight");
    let take = finish_body.find("take_library_read()").expect("take");
    assert!(begin < take, "flight must be acquired before CD_PEND is taken");
    assert!(finish_body.contains("CdCompletion::SlotReset => true"));
    assert!(finish_body.contains("CdCompletion::CdReset => false"));
    let profile = src
        .split_once("pub(super) unsafe fn apply_profile_for_start()")
        .expect("apply_profile")
        .1;
    let profile_body = profile.split_once("pub fn reset_limit").unwrap().0;
    let enable = profile_body.find("guest_e1000e::enable()").expect("e1000e");
    let trap = profile_body
        .find("ept_trap_programmed_virtio_bars()")
        .expect("bar trap");
    assert!(enable < trap, "Windows start must trap BARs after enable");
    assert!(
        !profile_body.contains("GUEST_RAM_BYTES.store(0x8000_0000"),
        "Linux start must keep armed_ram_mib so RAM above 2 GiB can map ABOVE4G"
    );
    assert!(profile_body.contains("guest_hyperv::reset()"));
    assert!(profile_body.contains("guest_nvme::reset()"));
    assert!(profile_body.contains("guest_e1000e::reset()"));
}

#[test]
fn b13d1_pre_ebs_has_input_ticks_spa_outside_the_guest_lock() {
    let src = super::GUEST_UEFI_SRC;
    let has = src
        .split_once("fn has_input(&self) -> bool")
        .expect("has_input")
        .1;
    let body = has.split_once("fn read_input").expect("read_input").0;
    let pre = body
        .split_once("if self.pre_ebs")
        .expect("pre_ebs")
        .1;
    let tick = pre
        .find("tick_spa_outside_guest_lock()")
        .expect("spa tick");
    let kbc = pre.find("has_kbc_uefi_key()").expect("kbc");
    assert!(tick < kbc, "SPA tick must run before the keyboard poll");
}

#[test]
fn b13d1_reset_system_goes_through_stop_and_relaunch() {
    let src = super::GUEST_UEFI_SRC;
    let block = src
        .split_once("if let Some(rt) = d.reset_system")
        .expect("reset_system")
        .1
        .split_once("if id ==")
        .expect("after reset")
        .0;
    assert!(block.contains("raynu_f_stop(\"rt-shutdown\")"));
    assert!(block.contains("raynu_f_on_guest_reset("));
    assert!(!block.contains("hand_back_to_core0"));
}

#[test]
fn b13d1_tsc_idle_tick_services_the_spa_before_ebs() {
    let src = super::GUEST_UEFI_SRC;
    let idle = src
        .split_once("impl crate::raynu_f::TimeSource for Tsc")
        .expect("Tsc")
        .1
        .split_once("fn idle_tick(&self)")
        .expect("idle_tick")
        .1
        .split_once("let mut hz")
        .expect("hz")
        .0;
    let pre = idle.split_once("if self.pre_ebs").expect("pre_ebs").1;
    assert!(pre.contains("tick_spa_outside_guest_lock()"));
}

/// B13-D4: Windows keeps EFER.NXE pre-EBS, RayNu-F walks a non-identity CR3,
/// and OVMF's 1 GiB splitter stays off RayNu-F / Hyper-V guests.
#[test]
fn b13d4_windows_efer_nx_cr3_walk_and_ovmf_split_guard() {
    use super::{
        guest_uefi_efer_nx_should_hold, guest_uefi_efer_with_lma_allow_nx,
        ovmf_should_split_low_ram_1g, raynu_f_should_walk_cr3, GUEST_UEFI_EFER_LMA,
        GUEST_UEFI_EFER_LME, GUEST_UEFI_EFER_NXE,
    };
    let win = GUEST_UEFI_EFER_LMA | GUEST_UEFI_EFER_LME | GUEST_UEFI_EFER_NXE;
    assert_eq!(win, 0xD00);
    let allow_win = guest_uefi_efer_nx_should_hold(false, false, false, true);
    assert!(allow_win);
    assert_eq!(
        guest_uefi_efer_with_lma_allow_nx(win, true, allow_win),
        0xD00
    );
    let allow_ovmf = guest_uefi_efer_nx_should_hold(false, false, false, false);
    assert!(!allow_ovmf);
    assert_eq!(
        guest_uefi_efer_with_lma_allow_nx(win, true, allow_ovmf),
        0x500
    );

    let identity = crate::raynu_f::launch_plan::F2_IDENTITY_PML4;
    assert!(!raynu_f_should_walk_cr3(false, false, true, identity));
    assert!(!raynu_f_should_walk_cr3(false, false, true, identity | 0x5));
    assert!(raynu_f_should_walk_cr3(false, false, true, 0x20_0000));
    assert!(raynu_f_should_walk_cr3(false, false, true, 0x1_0000_0000));
    assert!(!raynu_f_should_walk_cr3(false, false, false, 0x20_0000));
    assert!(raynu_f_should_walk_cr3(true, false, true, identity));
    assert!(raynu_f_should_walk_cr3(false, true, true, identity));
    assert!(!raynu_f_should_walk_cr3(false, false, true, 0));

    assert!(ovmf_should_split_low_ram_1g(false, false, false));
    assert!(!ovmf_should_split_low_ram_1g(true, false, false));
    assert!(!ovmf_should_split_low_ram_1g(false, true, false));
    assert!(!ovmf_should_split_low_ram_1g(false, false, true));
    assert!(!ovmf_should_split_low_ram_1g(true, true, true));
}

/// Pass-2: every OVMF page-table mutator returns before touching guest RAM
/// when RayNu-F or Hyper-V owns the tables, and CR3 walks strip PCID bits.
#[test]
fn b13d4_ovmf_mutators_guard_and_cr3_mask() {
    fn entry_guards(src: &str, sig: &str) -> bool {
        let Some(rest) = src.split_once(sig).map(|(_, r)| r) else {
            return false;
        };
        let body = rest.split_once("\n}").map(|(b, _)| b).unwrap_or(rest);
        let head: String = body.chars().take(280).collect();
        head.contains("ovmf_should_split_low_ram_1g")
    }
    let split = include_str!("guest_uefi/except.rs");
    let paint = include_str!("guest_uefi/cr_mmio.rs");
    let arm = include_str!("guest_uefi/state.rs");
    let flush = include_str!("guest_uefi/ept_map.rs");
    assert!(entry_guards(split, "fn guest_uefi_split_low_ram_1g("));
    assert!(entry_guards(paint, "fn guest_uefi_paint_live_uc_hole_now("));
    assert!(entry_guards(arm, "fn guest_uefi_maybe_arm_pat_uc_hole("));
    assert!(entry_guards(flush, "fn guest_uefi_patch_cpu_flush_all_mapped("));
    assert!(split.contains("ops::vmread(GUEST_CR3).unwrap_or(0) & 0x000f_ffff_ffff_f000"));
    assert!(!split.contains("ops::vmread(GUEST_CR3).unwrap_or(0) & !0xfff"));
}

#[test]
fn b13d7_hypercall_page_is_checked_before_b23_vmcall() {
    let home = include_str!("guest_uefi/home.rs");
    let launch = include_str!("guest_uefi/raynu_f_launch.rs");
    assert!(home.contains("decode_hypercall("));
    assert!(home.contains("let rcx = *fgpr(2);"));
    assert!(home.contains("let rdx = *fgpr(3);"));
    assert!(home.contains("let r8 = *fgpr(7);"));
    assert!(include_str!("guest_uefi/raynu_f_boot.rs").contains("boot: B13-D7 win hvcall"));
    let hv = home.find("decode_hypercall").unwrap();
    let b23 = home.find("vmcall_guest_rax").unwrap();
    assert!(hv < b23);
    assert!(launch.contains("crate::devices::lapic_virt::reset();"));
}

#[test]
fn b13d8_hpet_poll_and_breadcrumbs_stay_windows_only() {
    let plat = include_str!("../devices/guest_platform.rs");
    let poll = plat
        .split("pub fn poll_hpet_timers()")
        .nth(1)
        .expect("poll_hpet_timers");
    let body = poll.split("/// Live HPET MMIO read").next().unwrap();
    let lock = body.find("with_plat").expect("poll holds PLAT_LOCK");
    let raise = body
        .find("raise_ioapic_gsi")
        .expect("poll raises after the lock");
    assert!(lock < raise, "raise_ioapic_gsi must run after with_plat");
    assert!(
        !body[lock..raise].contains("raise_ioapic_gsi"),
        "never raise an IOAPIC GSI while holding PLAT_LOCK"
    );
    assert!(include_str!("guest_uefi/smp.rs").contains("poll_hpet_timers()"));
    assert!(include_str!("guest_uefi/inject.rs").contains("poll_hpet_timers()"));
    let boot = include_str!("guest_uefi/raynu_f_boot.rs");
    let reset = boot
        .split("fn b13d6_reset_breadcrumbs()")
        .nth(1)
        .unwrap()
        .split("fn b13d6_win_post_ebs()")
        .next()
        .unwrap();
    assert!(reset.contains("B13D8_CMOS_I"));
    assert!(reset.contains("B13D8_HPET_I"));
    assert!(reset.contains("B13D8_IOAPIC_I"));
    assert!(boot.contains("boot: B13-D8 post-ebs-stk1"));
    assert!(boot.contains("boot: B13-D8 post-ebs-stk2"));
    assert!(boot.contains("boot: B13-D8 post-ebs-dev cmos="));
    assert!(boot.contains("if !b13d6_win_post_ebs()"));
    let cmos = boot
        .split("fn b13d8_note_win_cmos")
        .nth(1)
        .unwrap()
        .split("fn b13d8_note_win_hpet")
        .next()
        .unwrap();
    assert!(cmos.contains("b13d6_win_post_ebs()"));
    assert!(include_str!("guest_uefi/service.rs").contains("b13d7_note_win_rt(id, d.status, args.a1)"));
    assert!(boot.contains(" var="));
}

#[test]
fn b13d9_rtc_poll_and_breadcrumb_stay_windows_only() {
    let plat = include_str!("../devices/guest_platform.rs");
    let poll = plat
        .split("pub fn poll_rtc_timer()")
        .nth(1)
        .expect("poll_rtc_timer");
    let body = poll.split("fn cmos_io(").next().unwrap_or(poll);
    let lock = body.find("with_plat").expect("poll holds PLAT_LOCK");
    let raise = body
        .find("raise_ioapic_gsi")
        .expect("poll raises after the lock");
    assert!(lock < raise, "raise_ioapic_gsi must run after with_plat");
    assert!(
        !body[lock..raise].contains("raise_ioapic_gsi"),
        "never raise RTC GSI 8 while holding PLAT_LOCK"
    );
    assert!(include_str!("guest_uefi/smp.rs").contains("poll_rtc_timer()"));
    assert!(include_str!("guest_uefi/inject.rs").contains("poll_rtc_timer()"));
    let boot = include_str!("guest_uefi/raynu_f_boot.rs");
    let reset = boot
        .split("fn b13d6_reset_breadcrumbs()")
        .nth(1)
        .unwrap()
        .split("fn b13d6_win_post_ebs()")
        .next()
        .unwrap();
    assert!(reset.contains("B13D9_HIT_RTC_IRQ"));
    assert!(boot.contains("boot: B13-D9 win hit rtc_irq"));
}

#[test]
fn b13d10_leaf4_windows_keeps_real_subleaves_linux_unchanged() {
    crate::devices::guest_hyperv::reset();
    crate::guest::slot::set_current(0);
    crate::guest::slot::set_current_vcpu(0);
    assert!(!super::guest_uefi_leaf4_linux_count_caps(true, true, 8));
    assert!(super::guest_uefi_leaf4_linux_count_caps(false, true, 4));
    assert!(!super::guest_uefi_leaf4_linux_count_caps(false, false, 8));
    let linux_term = guest_uefi_filter_cpuid(4, GUEST_UEFI_CPUID_LEAF4_LAST_SUB);
    assert_eq!(linux_term.eax | linux_term.ebx | linux_term.ecx | linux_term.edx, 0);
    // Host CI may hide CPUID.4. The Windows invariant is that repeated
    // probes keep the same filtered subleaves Linux already sees, not that
    // every runner reports a live cache type.
    let mut baseline = [(0u32, 0u32, 0u32, 0u32); 4];
    for sub in 0..GUEST_UEFI_CPUID_LEAF4_LAST_SUB {
        let r = guest_uefi_filter_cpuid_for_linux(4, sub);
        baseline[sub as usize] = (r.eax, r.ebx, r.ecx, r.edx);
    }
    crate::devices::guest_hyperv::enable();
    for _ in 0..8 {
        for v in 0..2 {
            crate::guest::slot::set_current_vcpu(v);
            for sub in 0..GUEST_UEFI_CPUID_LEAF4_LAST_SUB {
                let r = guest_uefi_filter_cpuid(4, sub);
                assert_eq!(
                    (r.eax, r.ebx, r.ecx, r.edx),
                    baseline[sub as usize],
                    "Windows leaf 4 subleaf {sub} on vCPU {v} must match the uncapped filter"
                );
                if baseline[sub as usize].0 & 0x1F != 0 {
                    assert_ne!(
                        r.eax & 0x1F,
                        0,
                        "Windows leaf 4 subleaf {sub} on vCPU {v} must stay live"
                    );
                }
            }
            for sub in GUEST_UEFI_CPUID_LEAF4_LAST_SUB..GUEST_UEFI_CPUID_LEAF4_LAST_SUB + 2 {
                let z = guest_uefi_filter_cpuid(4, sub);
                assert_eq!(z.eax | z.ebx | z.ecx | z.edx, 0);
            }
        }
    }
    crate::guest::slot::set_current_vcpu(0);
    let win0 = guest_uefi_filter_cpuid(4, 0);
    crate::devices::guest_hyperv::reset();
    let linux0_again = guest_uefi_filter_cpuid_for_linux(4, 0);
    assert_eq!(baseline[0].0, linux0_again.eax);
    assert_eq!(baseline[0].0, win0.eax);
    let src = include_str!("guest_uefi/policy_cpuid.rs");
    assert!(src.contains("!crate::devices::guest_hyperv::enabled()"));
}

#[test]
fn b13d10_wake_clear_and_halt_take_wake() {
    use crate::guest::slot;
    let s = 0;
    slot::set_current(s);
    for v in 0..slot::MAX_VCPUS {
        let _ = slot::take_wake_vcpu(s, v);
    }
    slot::wake_vcpu(s, 1);
    assert!(slot::wake_vcpu_pending(s, 1));
    assert!(slot::take_wake_vcpu(s, 1));
    assert!(!slot::wake_vcpu_pending(s, 1));
    slot::wake_vcpu(s, 1);
    assert!(
        slot::take_wake_vcpu(s, 1),
        "clearing a sticky WAKE bit must let the next IPI post again"
    );
    let launch = include_str!("guest_uefi/launch.rs");
    let halt = launch
        .split("pub unsafe fn ap_halt_pause")
        .nth(1)
        .unwrap()
        .split("pub unsafe fn yield_guest_until")
        .next()
        .unwrap();
    assert!(halt.contains("ap_halt_wake_ready(s, v)"));
    assert!(launch.contains("slot::wake_vcpu_pending(s, v) && slot::take_wake_vcpu(s, v)"));
    let inj = include_str!("guest_uefi/inject.rs");
    let body = inj
        .split("pub(super) unsafe fn try_inject_guest_irq()")
        .nth(1)
        .unwrap();
    assert!(
        !body.contains("slot::current_vcpu() != 0"),
        "vCPU 0 must clear a sticky WAKE bit too (ADR-028 P1-A)"
    );
    assert!(body.contains("slot::take_wake_vcpu(slot::current(), slot::current_vcpu())"));
    let g = super::GUEST_UEFI_SRC;
    let halt_at = g.find("fn ap_halt_pause(").expect("halt");
    let halt_body = g[halt_at..]
        .split("pub unsafe fn core0_halt_pause")
        .next()
        .expect("core0 follows ap halt");
    assert!(halt_body.contains("remote_recall_and_park(true)"));
}

#[test]
fn b13d10_inject_ring_wraps_and_reset_hygiene() {
    use core::sync::atomic::Ordering;
    crate::guest::slot::set_current(0);
    crate::guest::slot::set_current_vcpu(0);
    super::state::b13d10_reset();
    for i in 0..10u8 {
        super::state::b13d10_note_inject((i % 2) as usize, 0xD0 + i);
    }
    let (ring, n) = super::state::b13d10_inject_snap();
    assert_eq!(n, 10);
    assert_eq!(ring[0], (0, 0xD2));
    assert_eq!(ring[7], (1, 0xD9));
    super::state::b13d10_note_exit(0x1111, 0x2222, 0x202, 0x3333, 12, true);
    assert_eq!(
        super::state::VCPU_LAST_RIP.load(Ordering::Acquire),
        0x1111
    );
    assert_eq!(super::state::VCPU_HLTS.load(Ordering::Acquire), 1);
    super::state::b13d10_reset();
    let (_cleared, cleared_n) = super::state::b13d10_inject_snap();
    assert_eq!(cleared_n, 0);
    assert_eq!(super::state::VCPU_LAST_RIP.load(Ordering::Acquire), 0);
    assert_eq!(super::state::VCPU_EXITS.load(Ordering::Acquire), 0);
    let boot = include_str!("guest_uefi/raynu_f_boot.rs");
    assert!(boot.contains("ops::vmread(GUEST_RIP).unwrap_or(0)"));
    assert!(boot.contains("boot: B13-D10 post-ebs-vcpu v="));
    assert!(boot.contains("boot: B13-D10 post-ebs-ipi ipi="));
    let reset = boot
        .split("fn b13d6_reset_breadcrumbs()")
        .nth(1)
        .unwrap()
        .split("fn b13d6_win_post_ebs()")
        .next()
        .unwrap();
    assert!(reset.contains("b13d10_reset()"));
    assert!(include_str!("guest_uefi/home.rs").contains("b13d10_note_exit("));
    assert!(include_str!("guest_uefi/inject.rs").contains("b13d10_note_inject("));
    assert!(include_str!("guest_uefi/smp.rs").contains("b13d10_reset_vcpu(v)"));
}

#[test]
fn b13d11_hlt_clears_sti_shadow_and_gates_firmware_heuristics() {
    assert_eq!(guest_uefi_hlt_clear_interruptibility(0x1), 0x0);
    assert_eq!(guest_uefi_hlt_clear_interruptibility(0x2), 0x0);
    assert_eq!(guest_uefi_hlt_clear_interruptibility(0x3), 0x0);
    assert_eq!(
        guest_uefi_hlt_clear_interruptibility(0x4),
        0x4,
        "bit 2 SMI blocking stays set"
    );
    assert_eq!(guest_uefi_hlt_clear_interruptibility(0x9), 0x8);
    assert_eq!(guest_uefi_hlt_clear_interruptibility(0xB), 0x8);

    assert!(!guest_uefi_firmware_hlt_heuristic(true, true));
    assert!(guest_uefi_firmware_hlt_heuristic(false, true));
    assert!(!guest_uefi_firmware_hlt_heuristic(false, false));
    assert!(!guest_uefi_firmware_hlt_heuristic(
        true,
        guest_uefi_firmware_conin_cr_on_hlt(true, true, 0, false)
    ));
    assert!(guest_uefi_firmware_hlt_heuristic(
        false,
        guest_uefi_firmware_conin_cr_on_hlt(true, true, 0, false)
    ));
    crate::devices::ide_cdrom::reset();
    assert!(
        guest_uefi_firmware_hlt_heuristic(
            false,
            guest_uefi_firmware_hlt_wait_for_irq(true, 16385, 12, true, 0)
        ),
        "OVMF product ISO HLT before ATA still waits"
    );
    assert!(!guest_uefi_firmware_hlt_heuristic(
        true,
        guest_uefi_firmware_hlt_wait_for_irq(true, 16385, 12, true, 0)
    ));
    assert!(guest_uefi_firmware_hlt_heuristic(
        false,
        guest_uefi_firmware_hlt_skip_after_inject(true, 16385, 12, true, 1)
    ));
    assert!(!guest_uefi_firmware_hlt_heuristic(
        true,
        guest_uefi_firmware_hlt_skip_after_inject(true, 16385, 12, true, 1)
    ));

    let home = include_str!("guest_uefi/home.rs");
    let hlt = home
        .split("EXIT_REASON_HLT =>")
        .nth(1)
        .expect("hlt arm")
        .split("EXIT_REASON_EPT_VIOLATION")
        .next()
        .expect("hlt arm ends");
    assert!(hlt.contains("guest_uefi_firmware_hlt_heuristic"));
    assert!(hlt.contains("guest_uefi_firmware_conin_cr_on_hlt"));
    assert!(hlt.contains("guest_uefi_firmware_hlt_wait_for_irq"));
    assert!(hlt.contains("guest_uefi_firmware_hlt_skip_after_inject"));
    assert!(hlt.contains("guest_uefi_hlt_clear_interruptibility(int_state)"));
    assert!(hlt.contains("if !linux"));
    assert!(hlt.contains("FIRMWARE_PIT_ONESHOT"));
    let launch = include_str!("guest_uefi/launch.rs");
    assert!(launch.contains("slot::wake_vcpu_pending(s, v) && slot::take_wake_vcpu(s, v)"));
    let halt = launch
        .split("pub unsafe fn ap_halt_pause")
        .nth(1)
        .expect("halt")
        .split("pub unsafe fn yield_guest_until")
        .next()
        .expect("yield follows halt");
    assert!(halt.contains("ap_halt_wake_ready(s, v)"));
}

#[test]
fn b13d12_syscall_wrmsr_log_caps_at_sixteen() {
    for seen in 0..16 {
        assert!(guest_uefi_should_log_syscall_wrmsr(seen));
    }
    assert!(!guest_uefi_should_log_syscall_wrmsr(16));
    let launch = include_str!("guest_uefi/raynu_f_launch.rs");
    assert!(launch.contains("SYSCALL_WRMSR_LOG_N.store(0, Ordering::Release)"));
    let boot = include_str!("guest_uefi/raynu_f_boot.rs");
    let stop_start = boot
        .split("fn b13d6_reset_breadcrumbs()")
        .nth(1)
        .expect("breadcrumbs")
        .split("fn b13d6_win_post_ebs()")
        .next()
        .expect("breadcrumbs end");
    assert!(stop_start.contains("SYSCALL_WRMSR_LOG_N.store(0, Ordering::Release)"));
    assert!(stop_start.contains("B13D12_HIT_KBC.store(false, Ordering::Release)"));
    assert!(stop_start.contains("B13D12_KBC_N.store(0, Ordering::Release)"));
    let uart = include_str!("guest_uefi/uart_msr.rs");
    assert!(uart.contains("guest_uefi_should_log_syscall_wrmsr(seen)"));
    assert!(uart.contains("write_str_nowait(\"boot: guest-UEFI linux syscall WRMSR index=0x\")"));
    let pio = include_str!("guest_uefi/pio.rs");
    assert!(pio.contains("write_line_nowait(\"boot: B13-D12 win hit mouse\")"));
    assert!(pio.contains("write_line_nowait(\"boot: B13-D12 win hit kbc\")"));
    assert!(pio.contains("boot: guest-UEFI kbc wr port=0x"));
    assert!(pio.contains("boot: B13-D12 win kbc port=0x"));
    assert!(pio.contains("B13D12_KBC_N.fetch_add(1, Ordering::AcqRel)"));
    assert!(pio.contains("n < 16"));
    let kbc = pio
        .split("is_kbc_port(port)")
        .nth(2)
        .expect("windows kbc trace");
    assert!(!kbc[..80].contains("&& !is_in"));
}

#[test]
fn b13d13_storage_breadcrumbs_are_nowait_and_reset() {
    let ide = include_str!("../devices/ide_cdrom.rs");
    assert!(ide.contains("boot: B13-D13 win ata cmd=0x"));
    assert!(ide.contains("boot: B13-D13 win scsi op=0x"));
    assert!(ide.contains("write_str_nowait(\"boot: B13-D13 win ata cmd=0x\")"));
    assert!(ide.contains("windows_post_ebs()"));
    let nvme = include_str!("../devices/guest_nvme.rs");
    assert!(nvme.contains("boot: B13-D13 win nvme cc=0x"));
    assert!(nvme.contains("boot: B13-D13 win nvme adm opc=0x"));
    assert!(nvme.contains("boot: B13-D13 win nvme io q="));
    assert!(nvme.contains("boot: B13-D13 win nvme xlate fail qid="));
    assert!(nvme.contains("windows_post_ebs()"));
    let ept = include_str!("guest_uefi/pci_ept.rs");
    assert!(ept.contains("boot: B13-D13 win nvme mmio miss gpa=0x"));
    assert!(ept.contains("op.xchg"));
    assert!(ept.contains("op.atomic"));
    assert!(ept.contains("op.bt"));
    let boot = include_str!("guest_uefi/raynu_f_boot.rs");
    let stop_start = boot
        .split("fn b13d6_reset_breadcrumbs()")
        .nth(1)
        .expect("breadcrumbs")
        .split("fn b13d6_win_post_ebs()")
        .next()
        .expect("breadcrumbs end");
    assert!(stop_start.contains("reset_b13d13_trace()"));
    assert!(stop_start.contains("B13D13_NVME_MMIO_MISS_N.store(0, Ordering::Release)"));
}

#[test]
fn b13d14_nvme_msix_mmio_and_traces() {
    let ept = include_str!("guest_uefi/pci_ept.rs");
    let nvme_ept = ept
        .split("fn handle_nvme_bar_ept")
        .nth(1)
        .expect("nvme bar");
    assert!(nvme_ept.contains("mmio_alu_is_hint(op.alu)"));
    assert!(nvme_ept.contains("mmio_alu_is_sse(op.alu)"));
    assert!(nvme_ept.contains("mmio_alu_is_string(op.alu)"));
    assert!(nvme_ept.contains("mmio_write_sse"));
    assert!(nvme_ept.contains("mmio_read_sse"));
    let size_guard = nvme_ept
        .split("if op.size != 1 && op.size != 2 && op.size != 4 && op.size != 8")
        .nth(1)
        .expect("size guard");
    assert!(size_guard[..180].contains("b13d13_note_nvme_mmio_miss"));
    let nvme = include_str!("../devices/guest_nvme.rs");
    assert!(nvme.contains("boot: B13-D14 win nvme msix wr off=0x"));
    assert!(nvme.contains("boot: B13-D14 win nvme msix fire iv="));
    assert!(nvme.contains("write_str_nowait(\"boot: B13-D14 win nvme msix wr off=0x\")"));
    assert!(nvme.contains("write_str_nowait(\"boot: B13-D14 win nvme msix fire iv=\")"));
    assert!(nvme.contains("B13D14_MSIX_WR_N"));
    assert!(nvme.contains("B13D14_MSIX_FIRE_N"));
}

#[test]
fn b13d15_win_disk_boot_gpt() {
    let boot = include_str!("guest_uefi/raynu_f_boot.rs");
    let stage = boot
        .split("fn raynu_f_stage_disk_bootloader")
        .nth(1)
        .expect("disk stage");
    assert!(stage.contains("DISK_BOOT_WIN_BOOTMGFW"));
    assert!(stage.contains("publish_f7_disk_for_os"));
    assert!(stage.contains("B13-D15 win disk boot"));
    assert!(stage.contains("list_gpt_partitions_skip_array_crc"));
    let exit = include_str!("guest_uefi/raynu_f_exit.rs");
    assert!(exit.contains("rax=0x"));
}

#[test]
fn b13d16_e1000e_msix_mmio_and_traces() {
    let ept = include_str!("guest_uefi/pci_ept.rs");
    let e1000e = ept
        .split("fn handle_e1000e_bar_ept")
        .nth(1)
        .expect("e1000e bar");
    assert!(e1000e.contains("mmio_alu_is_hint(op.alu)"));
    assert!(e1000e.contains("mmio_alu_is_sse(op.alu)"));
    assert!(e1000e.contains("mmio_alu_is_string(op.alu)"));
    assert!(e1000e.contains("mmio_write_sse"));
    assert!(e1000e.contains("mmio_read_sse"));
    assert!(e1000e.contains("op.xchg"));
    assert!(e1000e.contains("op.atomic"));
    assert!(e1000e.contains("op.cc"));
    assert!(e1000e.contains("op.bt"));
    assert!(e1000e.contains("boot: B13-D16 win e1000e mmio miss gpa=0x"));
    let boot = include_str!("guest_uefi/raynu_f_boot.rs");
    let reset = boot
        .split("fn b13d6_reset_breadcrumbs")
        .nth(1)
        .expect("breadcrumbs");
    assert!(reset.contains("B13D16_E1000E_MMIO_MISS_N.store(0, Ordering::Release)"));
    let nic = include_str!("../devices/guest_e1000e.rs");
    assert!(nic.contains("boot: B13-D16 win e1000e msix wr off=0x"));
    assert!(nic.contains("boot: B13-D16 win e1000e msix fire iv="));
    assert!(nic.contains("boot: B13-D16 win e1000e bar0 unk wr="));
}

#[test]
fn b13d17_win_atapi_bulk_insw() {
    let src = super::GUEST_UEFI_SRC;
    let string = src
        .split_once("pub(super) unsafe fn handle_io_string(")
        .expect("handle_io_string")
        .1;
    let string_body = string.split_once("fn maybe_virtio_stall_dump").unwrap().0;
    assert!(
        string_body.contains("paged && is_in && !df && size == 2")
            || (string_body.contains("paged")
                && string_body.contains("is_in")
                && string_body.contains("!df")
                && string_body.contains("size == 2"))
    );
    assert!(string_body.contains("crate::devices::ide_cdrom::is_ata_data_port(port)"));
    assert!(
        string_body.contains("crate::devices::ide_cdrom::take_data_bulk(port, &mut chunk[..want])")
    );
    assert!(string_body.contains("if finish_cd_library_read()"));
    assert!(string_body.contains("write_guest_linear_bytes(addr, &chunk[..taken])"));
    let ide = include_str!("../devices/ide_cdrom.rs");
    assert!(ide.contains("pub fn take_data_bulk(port: u16, dst: &mut [u8]) -> usize"));
    assert!(ide.contains("pub fn is_ata_data_port(port: u16) -> bool"));
}

#[test]
fn b11_com_string_io_preserves_rax_and_pages_linux_handoff() {
    let src = super::GUEST_UEFI_SRC;
    let string = src
        .split_once("pub(super) unsafe fn handle_io_string(")
        .expect("handle_io_string")
        .1;
    let string_body = string.split_once("fn maybe_virtio_stall_dump").unwrap().0;
    assert!(string_body.contains("let saved_rax = *fgpr(0);"));
    assert!(string_body.contains("*fgpr(0) = saved_rax;"));
    assert_eq!(
        string_body.matches("*fgpr(0) = saved_rax;").count(),
        2,
        "restore RAX only on left!=0 and skip_insn; SlotReset must not write pre-reset RAX"
    );
    assert!(string_body.contains("RAYNU_F_LINUX_HANDOFF.load(Ordering::Acquire)"));
    assert!(string_body.contains("crate::devices::guest_hyperv::enabled()"));
    let fills = src
        .split_once("pub fn guest_uefi_io_string_fills_ram(port: u16) -> bool {")
        .expect("fills_ram")
        .1;
    let fills_body = fills.split_once("pub fn is_com_data_port").unwrap().0;
    assert!(fills_body.contains("is_com_data_port(port)"));
    assert!(src.contains("port == 0x02F8 || port == 0x03F8"));
}

#[test]
fn b13d18_win_xray_is_windows_nowait_and_reset() {
    let boot = include_str!("guest_uefi/raynu_f_boot.rs");
    assert!(boot.contains("fn b13d18_note_win_exit"));
    assert!(boot.contains("windows_post_ebs()"));
    assert!(boot.contains("boot: B13-D18 win xray tot="));
    assert!(boot.contains("write_str_nowait(\"boot: B13-D18 win xray tot=\")"));
    assert!(boot.contains("write_dec_nowait"));
    assert!(boot.contains("B13D18_XRAY_LAST_MSR.store(*fgpr(2) as u32, Ordering::Relaxed)"));
    assert!(boot.contains("write_str_nowait(\" cro=\")"));
    assert!(boot.contains("write_str_nowait(\" lgpa=0x\")"));
    let ept = boot
        .split("EXIT_REASON_EPT_VIOLATION =>")
        .nth(1)
        .expect("ept xray");
    let ept = ept.split("EXIT_REASON_PREEMPTION_TIMER").next().expect("ept arm");
    let apic = ept.find("B13D18_XRAY_EPT_APIC").expect("ept apic");
    let nvme = ept.find("guest_nvme::covers").expect("ept nvme");
    let gpa = ept
        .find("B13D18_XRAY_LAST_EPT_GPA.store(gpa, Ordering::Relaxed)")
        .expect("lgpa store");
    assert!(gpa > apic);
    assert!(gpa > nvme);
    assert!(!boot.contains("write_str(\"boot: B13-D18"));
    let reset = boot
        .split("fn b13d6_reset_breadcrumbs")
        .nth(1)
        .expect("breadcrumbs");
    assert!(reset.contains("B13D18_XRAY_TOT.store(0, Ordering::Relaxed)"));
    assert!(reset.contains("B13D18_XRAY_LAST_TSC.store(0, Ordering::Relaxed)"));
    let home = include_str!("guest_uefi/home.rs");
    assert!(home.contains("windows_post_ebs()"));
    assert!(home.contains("b13d18_note_win_exit(reason, qual, gpa)"));
}

#[test]
fn b13d19_win_vpid_tpr_msr_helpers_and_linux_isolation() {
    use crate::guest::slot;
    let mut seen = [false; 65];
    for s in 0..slot::MAX_GUESTS {
        for v in 0..slot::MAX_VCPUS {
            let id = super::win_vpid_for(s, v);
            assert_ne!(id, 0);
            assert!(!seen[id as usize], "duplicate vpid {id}");
            seen[id as usize] = true;
        }
    }
    let proc_ok = (0xFFFF_FFFFu64 << 32) | 0; // allowed1 all, allowed0 none forced
    let primary = super::win_enable_tpr_shadow_primary(
        crate::vmx::fields::CPU_BASED_CR8_LOAD_EXITING
            | crate::vmx::fields::CPU_BASED_CR8_STORE_EXITING,
        proc_ok,
    )
    .expect("tpr shadow");
    assert_ne!(primary & crate::vmx::fields::CPU_BASED_USE_TPR_SHADOW, 0);
    assert_eq!(primary & crate::vmx::fields::CPU_BASED_CR8_LOAD_EXITING, 0);
    assert_eq!(primary & crate::vmx::fields::CPU_BASED_CR8_STORE_EXITING, 0);
    assert!(super::win_enable_tpr_shadow_primary(0, 0).is_none());

    let vpid_cap = (1 << 32) | (1 << 41);
    let secondary = super::win_enable_vpid_secondary(0, proc_ok, vpid_cap).expect("vpid");
    assert_ne!(secondary & crate::vmx::fields::SECONDARY_ENABLE_VPID, 0);
    assert!(super::win_enable_vpid_secondary(0, proc_ok, 0).is_none());

    assert_eq!(
        super::win_fsgs_msr_bitmap_loc(0xC000_0100, false),
        Some((1024 + 0x100 / 8, 0))
    );
    assert_eq!(
        super::win_fsgs_msr_bitmap_loc(0xC000_0101, true),
        Some((3072 + 0x101 / 8, 1))
    );
    assert_eq!(
        super::win_fsgs_msr_bitmap_loc(0xC000_0102, false),
        Some((1024 + 0x102 / 8, 2))
    );
    assert!(super::win_fsgs_msr_bitmap_loc(0xC000_0080, false).is_none());

    let smp = include_str!("guest_uefi/smp.rs");
    let start = smp.find("unsafe fn ap_start(").expect("ap_start");
    let body = &smp[start..start + 5500];
    assert!(body.contains("b13d19_arm_ap_vmcs(s, v, primary, secondary)"));
    assert!(body.contains("b13d19_ap_shadow_after_reset(s, v, primary)"));
    let launch = include_str!("guest_uefi/launch.rs");
    assert!(launch.contains("set_tpr_shadow(s, v, true)"));
    assert!(launch.contains("vapic_page_phys(s, v)"));
    assert!(launch.contains("win_vpid_for(s, v)"));
    let home = include_str!("guest_uefi/home.rs");
    let tpr = home
        .find("EXIT_REASON_TPR_BELOW_THRESHOLD => true")
        .expect("tpr exit");
    let window = &home[tpr..tpr + 80];
    assert!(!window.contains("skip_insn()"));
    let raynu = include_str!("guest_uefi/raynu_f_launch.rs");
    assert!(raynu.contains("b13d19_apply_vmcs(crate::devices::guest_hyperv::enabled())"));
    assert!(launch.contains("b13d19_restore_linux_controls"));
    let setup = launch
        .find("Same wanted bits as E4, plus CR8 load/store exiting")
        .expect("linux primary");
    let setup_body = &launch[setup..setup + 700];
    assert!(setup_body.contains("CPU_BASED_CR8_LOAD_EXITING"));
    assert!(!setup_body.contains("CPU_BASED_USE_TPR_SHADOW |"));
    let boot = include_str!("guest_uefi/raynu_f_boot.rs");
    assert!(boot.contains("lport=0x"));
    assert!(boot.contains("B13D18_XRAY_LAST_IO_PORT"));
    let enter = launch.find("unsafe fn enter_guest()").expect("enter_guest");
    let enter_body = &launch[enter..enter + 700];
    let ap = enter_body
        .find("AP_NEEDS_LAUNCH.swap(false")
        .expect("ap_launch");
    let inv = enter_body.find("invvpid_context").expect("ap invvpid");
    let leave = enter_body.find("monitor_leave()").expect("monitor_leave");
    assert!(ap < inv && inv < leave);
    let uart = include_str!("guest_uefi/uart_msr.rs");
    let e4 = uart.find("unsafe fn leave_to_e4()").expect("leave_to_e4");
    let e4_end = (e4 + 1400).min(uart.len());
    let e4_body = &uart[e4..e4_end];
    let collapse = e4_body.find("smp_collapse()").expect("collapse");
    let disarm = e4_body.find("b13d19_disarm_slot").expect("disarm");
    let reset = e4_body.find("guest_nvme::reset()").expect("reset");
    assert!(collapse < disarm && disarm < reset);
    let exit = include_str!("guest_uefi/raynu_f_exit.rs");
    assert!(exit.contains("EXIT_REASON_TPR_BELOW_THRESHOLD"));
    let setup_fn = launch
        .find("unsafe fn setup_guest_uefi_vmcs(")
        .expect("setup_guest_uefi_vmcs");
    let setup_fn_body = &launch[setup_fn..setup_fn + 9000];
    assert!(setup_fn_body.contains("init_bitmaps: bool"));
    let io_wipe = setup_fn_body
        .find("write_bytes(a as *mut u8, 0xFF, 4096)")
        .expect("io wipe");
    let io_guard = setup_fn_body[..io_wipe]
        .rfind("if init_bitmaps")
        .expect("io init_bitmaps");
    assert!(io_wipe - io_guard < 80);
    let msr_wipe = setup_fn_body
        .find("write_bytes(bmp as *mut u8, 0xFF, 4096)")
        .expect("msr wipe");
    let msr_guard = setup_fn_body[..msr_wipe]
        .rfind("if init_bitmaps")
        .expect("msr init_bitmaps");
    assert!(msr_wipe - msr_guard < 80);
    let ap_setup = body.find("setup_guest_uefi_vmcs(").expect("ap setup");
    let ap_args = &body[ap_setup..ap_setup + 220];
    assert!(ap_args.contains("false"));
    let relaunch = raynu
        .find("unsafe fn raynu_f_reset_relaunch(")
        .expect("relaunch");
    let relaunch_body = &raynu[relaunch..relaunch + 520];
    let collapse_r = relaunch_body.find("smp_collapse()").expect("relaunch collapse");
    let disarm_r = relaunch_body
        .find("b13d19_disarm_slot(relaunch_slot)")
        .expect("relaunch disarm");
    assert!(collapse_r < disarm_r);
}

#[test]
fn p1c_apicv_capability_and_windows_only() {
    let proc2_all = 0xFFFF_FFFFu64 << 32;
    let need = crate::vmx::fields::SECONDARY_VIRTUALIZE_APIC_ACCESSES
        | crate::vmx::fields::SECONDARY_APIC_REGISTER_VIRTUALIZATION
        | crate::vmx::fields::SECONDARY_VIRTUAL_INTR_DELIVERY;
    let on = super::win_enable_apicv_secondary(0, proc2_all, true, true, true).expect("apicv");
    assert_eq!(on & need, need);
    assert!(super::win_enable_apicv_secondary(0, proc2_all, false, true, true).is_none());
    assert!(super::win_enable_apicv_secondary(0, proc2_all, true, false, true).is_none());
    assert!(super::win_enable_apicv_secondary(0, proc2_all, true, true, false).is_none());
    let missing_vid = proc2_all & !(u64::from(crate::vmx::fields::SECONDARY_VIRTUAL_INTR_DELIVERY) << 32);
    assert!(super::win_enable_apicv_secondary(0, missing_vid, true, true, true).is_none());
    let missing_reg = proc2_all
        & !(u64::from(crate::vmx::fields::SECONDARY_APIC_REGISTER_VIRTUALIZATION) << 32);
    assert!(super::win_enable_apicv_secondary(0, missing_reg, true, true, true).is_none());
    let missing_access =
        proc2_all & !(u64::from(crate::vmx::fields::SECONDARY_VIRTUALIZE_APIC_ACCESSES) << 32);
    assert!(super::win_enable_apicv_secondary(0, missing_access, true, true, true).is_none());

    let home = include_str!("guest_uefi/home.rs");
    let write = home
        .split("EXIT_REASON_APIC_WRITE =>")
        .nth(1)
        .expect("apic write");
    let write_arm = write.split("EXIT_REASON_").next().expect("write arm");
    assert!(!write_arm.contains("GUEST_RIP"));
    assert!(!write_arm.contains("skip_insn"));
    let eoi = home
        .split("EXIT_REASON_EOI_INDUCED =>")
        .nth(1)
        .expect("eoi induced");
    let eoi_arm = eoi.split("EXIT_REASON_").next().expect("eoi arm");
    assert!(!eoi_arm.contains("GUEST_RIP"));
    assert!(!eoi_arm.contains("skip_insn"));
    assert!(home.contains("EXIT_REASON_APIC_ACCESS"));
    let access = home
        .split("EXIT_REASON_APIC_ACCESS =>")
        .nth(1)
        .expect("apic access");
    let access_arm = access.split("EXIT_REASON_").next().expect("access arm");
    assert!(access_arm.contains("let access_type = (qual >> 12) & 0xF;"));
    assert!(access_arm.contains("0 | 1"));
    assert!(access_arm.contains("_ => false"));
    let rf = include_str!("guest_uefi/raynu_f_exit.rs");
    let rf_access = rf
        .split("EXIT_REASON_APIC_ACCESS =>")
        .nth(1)
        .expect("raynu-f apic access");
    let rf_arm = rf_access.split("13 | 16 | 40 | 54").next().expect("rf access arm");
    assert!(rf_arm.contains("let access_type = (qual >> 12) & 0xF;"));
    assert!(rf_arm.contains("0 | 1"));
    assert!(rf_arm.contains("raynu_f_stop(\"apic-access\")"));

    let ept = include_str!("guest_uefi/ept_map.rs");
    let map = ept
        .split("unsafe fn ept_set_xapic_apic_access_map_for")
        .nth(1)
        .expect("apic access map")
        .split("unsafe fn ept_install_ioapic_trap")
        .next()
        .expect("map body");
    assert!(map.contains("admit_hpa_for_slot(s, lapic, 4096)"));
    assert!(map.contains("XAPIC_PT_HPA.of(s)"));
    assert!(map.contains("APIC_ACCESS_HPA.of(s)"));
    assert!(map.contains("APIC_ACCESS_ADMITTED.of(s)"));
    assert!(!map.contains("slot::current()"));
    assert!(ept.contains("XAPIC_PT_HPA"));
    assert!(ept.contains("APIC_ACCESS_HPA"));

    let launch = include_str!("guest_uefi/launch.rs");
    assert!(launch.contains("apicv="));
    assert!(launch.contains("win_enable_apicv_secondary"));
    assert!(launch.contains("PIN_BASED_EXTERNAL_INTERRUPT_EXITING"));
    assert!(launch.contains("set_apicv(s, v, true)"));
    assert!(launch.contains("ept_set_xapic_apic_access_map_for(s, true)"));
    assert!(launch.contains("ept_set_xapic_apic_access_map_for(s, false)"));
    assert!(launch.contains("guest_intr_status_seed(s, v)"));
    assert!(launch.contains("vid_irq_deliverable_now()"));
    let apply = launch
        .split("unsafe fn b13d19_apply_vmcs")
        .nth(1)
        .expect("apply vmcs");
    let apply_body = apply.split("unsafe fn b13d19_restore_linux_controls").next().expect("apply body");
    assert!(apply_body.contains("if !apicv_on && (secondary & apicv_bits) != 0"));
    assert!(apply_body.contains("secondary &= !apicv_bits"));
    assert!(apply_body.contains("ept_set_xapic_apic_access_map_for(s, false)"));
    let linux = launch
        .split("Same wanted bits as E4, plus CR8 load/store exiting")
        .nth(1)
        .expect("linux primary");
    let linux_body = &linux[..700.min(linux.len())];
    assert!(!linux_body.contains("SECONDARY_VIRTUALIZE_APIC_ACCESSES"));
    assert!(!linux_body.contains("SECONDARY_VIRTUAL_INTR_DELIVERY"));

    let inject = include_str!("guest_uefi/inject.rs");
    assert!(inject.contains("fn sync_apicv_on_switch_in()"));
    assert!(inject.contains("fn vid_irq_deliverable_now()"));
    assert!(inject.contains("GUEST_RFLAGS"));
    assert!(inject.contains("GUEST_INTERRUPTIBILITY_STATE"));
    let drop = inject
        .split("impl Drop for SyncTpr")
        .nth(1)
        .expect("sync tpr drop");
    let drop_body = drop.split("let mut sync").next().expect("drop body");
    assert!(drop_body.contains("apicv_active()"));
    assert!(drop_body.contains("tpr_shadow_active()"));
    let vid = inject
        .split("crate::devices::guest_uart::reassert_irq();")
        .nth(1)
        .expect("vid");
    let vid_body = vid.split("Firmware PIC before leftover").next().expect("vid body");
    assert!(vid_body.contains("GUEST_INTR_STATUS"));
    assert!(vid_body.contains("sync_apicv_eoi_bitmap"));
    assert!(vid_body.contains("vid_irq_deliverable_now()"));
    assert!(!vid_body.contains("VM_ENTRY_INTERRUPTION_INFO"));
    assert!(inject.contains("nmi_pending()"));
    let home = include_str!("guest_uefi/home.rs");
    assert!(home.contains("vid_irq_deliverable_now()"));
}

#[test]
fn stop_log_buf_formats_and_saturates() {
    use super::smp::StopLogBuf;
    let mut log = StopLogBuf::new();
    log.push_str("boot: ");
    log.push_dec(42);
    log.push_byte(b' ');
    log.push_hex(0x2a);
    log.push_line(" ok");
    assert_eq!(log.as_bytes(), b"boot: 42 2a ok\n");
    log.clear();
    for _ in 0..5000 {
        log.push_byte(b'x');
    }
    assert_eq!(log.len(), 4096);
    log.push_str("tail");
    assert_eq!(log.len(), 4096);
    log.push_dec(u64::MAX);
    assert_eq!(log.len(), 4096);
}

#[test]
fn p1b_stimer_poll_and_deadline_are_wired() {
    let inject = include_str!("guest_uefi/inject.rs");
    let smp = include_str!("guest_uefi/smp.rs");
    let launch = include_str!("guest_uefi/launch.rs");
    let slotm = include_str!("guest_uefi/slot_machine.rs");
    let boot = include_str!("guest_uefi/raynu_f_boot.rs");
    let uart = include_str!("guest_uefi/uart_msr.rs");
    assert!(inject.contains("poll_stimer_expiry()"));
    assert!(smp.contains("poll_stimer_expiry()"));
    assert!(smp.contains("next_stimer_deadline_tsc_for"));
    assert!(launch.contains("poll_stimer_expiry()"));
    assert!(launch.contains("next_stimer_deadline_tsc_for"));
    assert!(launch.contains("next_deadline_tsc_at(s, v)"));
    assert!(slotm.contains("poll_stimer_expiry()"));
    assert!(slotm.contains("next_stimer_deadline_tsc_for"));
    assert!(boot.contains("boot: B13-D6 win hit stimer idx="));
    assert!(boot.contains("n >= 8"));
    assert!(uart.contains("synic_page_write_plan"));
    assert!(uart.contains("synic_page_commit"));
    let clamp = smp
        .split("fn lapic_clamp_arm(")
        .nth(1)
        .unwrap()
        .split("fn arm_preempt_on_resume")
        .next()
        .unwrap();
    assert!(
        clamp.contains("live || stimer.is_some()"),
        "STIMER deadline must clamp even when linux_clock_live is false"
    );
    let ap = launch
        .split("pub unsafe fn ap_halt_pause")
        .nth(1)
        .unwrap()
        .split("pub unsafe fn core0_halt_pause")
        .next()
        .unwrap();
    assert!(ap.contains("let lapic_deadline"));
    assert!(ap.contains("min_deadline(lapic_deadline, stimer_deadline)"));
    assert!(ap.contains("lapic_deadline.is_some_and"));
    let ap_pace = ap.find("LAPIC_WAKE_PACE.store(true").expect("ap pace");
    assert!(ap[..ap_pace].contains("lapic_deadline.is_some_and"));
    let core0 = launch
        .split("pub unsafe fn core0_halt_pause")
        .nth(1)
        .unwrap()
        .split("/// Host control while")
        .next()
        .unwrap();
    assert!(core0.contains("let lapic_deadline"));
    assert!(core0.contains("min_deadline(lapic_deadline, stimer_deadline)"));
    assert!(core0.contains("lapic_deadline.is_some_and"));
    let note = boot
        .split("fn b13d6_note_win_stimer")
        .nth(1)
        .unwrap()
        .split("fn b13d9_note_win_rtc_irq")
        .next()
        .unwrap();
    assert!(note.contains("cfg & 1 == 0 || cnt == 0"));
    let reset = boot
        .split("fn b13d6_reset_breadcrumbs()")
        .nth(1)
        .unwrap()
        .split("fn b13d6_win_post_ebs()")
        .next()
        .unwrap();
    assert!(reset.contains("B13D6_HIT_STIMER"));
}
