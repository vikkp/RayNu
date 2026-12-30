//! Emulated and passthrough device logic.
//!
//! Pillar: [Z]
//! Proven Core: **outside** (ADR-002)
//! VERIFICATION: N/A

pub mod guest_acpi;
pub mod guest_e1000e;
pub mod guest_hyperv;
pub mod guest_irq;
pub mod guest_nvme;
pub mod guest_msix;
pub mod guest_platform;
pub mod guest_serial_answer;
pub mod guest_uart;
pub mod guest_virtio_blk;
pub mod guest_virtio_net;
pub mod nic_lock;
pub mod snap_codec;
pub mod ide_cdrom;
pub mod lapic_virt;
pub mod m4_blk_gate;
pub mod m4_net_gate;
pub mod serial_pio;
pub mod virtio_blk;
pub mod virtio_net;

pub use guest_virtio_blk::M7_E5_OVMF_VIRTIO_OK_MARKER;
pub use ide_cdrom::M7_E5_OVMF_CDROM_OK_MARKER;
pub use lapic_virt::M3_GTIMER3_OK_MARKER;
pub use serial_pio::{
    guest_early_ok, guest_io_ok, guest_shell_ok, M3_EARLY_OK_MARKER, M3_IO_OK_MARKER,
    M3_SHELL_OK_MARKER,
};
pub use virtio_blk::M4_BLK_OK_MARKER;
pub use virtio_net::M4_NET_OK_MARKER;

/// Device class stub for future virtio / serial / RTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Serial,
    Rtc,
    VirtioBlk,
    VirtioNet,
    VirtioConsole,
    Passthrough,
}

/// Registry — serial (M3.0), virtio-blk (M4.3), virtio-net (M4.4).
pub fn supported_kinds() -> &'static [DeviceKind] {
    &[
        DeviceKind::Serial,
        DeviceKind::VirtioBlk,
        DeviceKind::VirtioNet,
    ]
}

#[cfg(test)]
#[path = "devices_test.rs"]
mod devices_test;
