//! ADR-013 Phase F — native mgmt poll beside VMX / the credit scheduler.
//!
//! Pillar: [Z]
//! Proven Core: **outside** (ADR-002)
//!
//! Phase D first-accept listened **after `VMXOFF`**. Stage 1 completion is
//! `bounded_poll` on a scheduler quantum **while guests remain in VMX root**.
//! Do not put the NIC in the Proven Core. Do not reopen Phase D.

/// Arm BCM5720 coexist (iron). Host/`cfg(test)`: no-op false.
pub fn try_arm_native_coexist() -> bool {
    #[cfg(feature = "uefi-bin")]
    {
        crate::mgmt::host_nic_listen::arm_bcm5720_coexist()
    }
    #[cfg(not(feature = "uefi-bin"))]
    {
        false
    }
}

/// One bounded poll + HTTP step. Safe no-op if not armed.
pub fn tick_native_coexist() {
    #[cfg(feature = "uefi-bin")]
    {
        crate::mgmt::host_nic_listen::tick_bcm5720_coexist();
        crate::mgmt::megaraid::flush_nic_catalog();
        crate::mgmt::megaraid::flush_audit_chain();
        crate::mgmt::megaraid::flush_autostart();
        crate::mgmt::megaraid::flush_host_addr();
        crate::mgmt::megaraid::flush_port_roles();
        crate::mgmt::megaraid::flush_operator();
        crate::mgmt::megaraid::flush_rbac();
        crate::mgmt::megaraid::flush_guest_cpu();
        crate::mgmt::megaraid::flush_guest_pin();
        crate::mgmt::megaraid::flush_guest_quota();
        crate::mgmt::megaraid::flush_guest_name();
        crate::mgmt::megaraid::flush_backup();
        crate::mgmt::megaraid::flush_nfs();
        crate::mgmt::megaraid::flush_iscsi();
        crate::mgmt::megaraid::flush_seeds();
        crate::mgmt::disk_clone::tick_clone();
        crate::mgmt::guest_snap::tick_snap();
        crate::mgmt::megaraid::flush_guest_snap();
        crate::mgmt::thin_store::restore_after_attach();
        crate::mgmt::megaraid::flush_idrac();
        crate::mgmt::megaraid::flush_host_cert();
    }
}

/// Rate-limited standing-SPA poll (RayNu-F vmexit / USB BOT waits).
pub fn maybe_tick_standing_spa() {
    if !crate::arch::host_smp::on_core0() {
        return;
    }
    #[cfg(feature = "uefi-bin")]
    {
        crate::mgmt::host_nic_listen::maybe_tick_bcm5720_standing_spa();
    }
}

/// Host/CI: launch + listen wiring for Phase F coexist.
pub fn prop_coexist_wired() -> bool {
    let launch = include_str!("../vmx/launch.rs");
    let listen = include_str!("host_nic_listen.rs");
    let coexist = include_str!("host_nic_coexist.rs");
    let guest = crate::vmx::guest_uefi::GUEST_UEFI_SRC;
    let xhci = include_str!("xhci.rs");
    let spa_wait = include_str!("perc_boot_choice.rs");
    launch.contains("tick_native_coexist")
        && launch.contains("try_arm_native_coexist")
        && launch.contains("try_spa_vmlaunch")
        && launch.contains("fn enter_sched_coexist(")
        && launch.contains("M4_LADDER_DONE")
        && launch.contains("HOST-NIC coexist — resume G0")
        && launch.contains("G1–G3 parked")
        && listen.contains("fn arm_bcm5720_coexist(")
        && listen.contains("fn tick_bcm5720_coexist(")
        && listen.contains("fn maybe_tick_bcm5720_standing_spa(")
        && listen.contains("crate::mgmt::megaraid::flush_autostart()")
        && listen.contains("crate::mgmt::disk_clone::tick_clone()")
        && listen.contains("HOST-NIC coexist listening")
        && listen.contains("VMX on; ADR-013 Phase F")
        && listen.contains("standing SPA armed")
        && listen.contains("standing SPA during RayNu-F")
        && coexist.contains("while guests remain in VMX root")
        && coexist.contains("fn maybe_tick_standing_spa(")
        && guest.contains("maybe_tick_standing_spa")
        && xhci.contains("maybe_tick_standing_spa")
        && spa_wait.contains("crate::mgmt::megaraid::flush_audit_chain()")
        && !listen.contains("CURL NOW (post-EBS)")
}

#[cfg(test)]
#[path = "host_nic_coexist_test.rs"]
mod host_nic_coexist_test;
