//! Hardware audit hooks (ADR-021 F5).
//!
//! Pillar: [A] [D]
//! Proven Core: **outside**
//!
//! The poller calls this when a Redfish snapshot changes. The audit
//! discriminants land with the page.

/// Thermal and PSU health from the latest poll. Commit 3 records the chain.
pub fn note_redfish_snapshot(max_c: u16, thermal_health: u8, psu_ok: u8, psu_total: u8) {
    let _ = (max_c, thermal_health, psu_ok, psu_total);
}
