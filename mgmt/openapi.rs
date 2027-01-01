//! Versioned management API contract (ADR-021 E12).
//!
//! Pillar: [A] [Z]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1. `./tools/check-openapi.sh` is the CI route check.
//!
//! [`API_V1_PATHS`] is the stable SKU surface. Each entry is a path the
//! firmware matches. `docs/openapi/v1.yaml` is the same list at version 1.
//! The `/fw/*` stage probes are not this contract.
//! `GET /perc/guests` includes `host_cores`, the cores online.

/// Published contract version. Bump the yaml `info.version` with this.
pub const API_VERSION: &str = "1";

/// Stable routes. A path here must appear in `mgmt/` and in the OpenAPI file.
pub const API_V1_PATHS: &[&str] = &[
    "/auth/login",
    "/auth/operator",
    "/auth/logout",
    "/auth/logout/all",
    "/auth/session-policy",
    "/auth/totp/enroll",
    "/auth/totp/confirm",
    "/auth/totp/disable",
    "/auth/me",
    "/auth/users",
    "/auth/users/{name}",
    "/host/overview",
    "/host/clock",
    "/host/addr",
    "/host/addr/clear",
    "/host/cert",
    "/host/cert/clear",
    "/host/update",
    "/host/update/rollback",
    "/host/update/confirm",
    "/host/update/chunk/",
    "/host/poweroff",
    "/host/panic",
    "/host/ports",
    "/host/ports/dual/",
    "/host/ports/single/",
    "/host/ports/reset",
    "/host/hardware",
    "/host/idrac",
    "/host/idrac/clear",
    "/host/hardware/poll",
    "/logs/serial",
    "/logs/guest",
    "/logs/guest/{slot}",
    "/console/keys",
    "/console/fb",
    "/console/fb/{slot}/{y}/{hash}",
    "/console/kbd",
    "/console/kbd/{slot}",
    "/console/mouse",
    "/console/mouse/{slot}",
    "/vms",
    "/images",
    "/perc/guests",
    "/perc/vds",
    "/perc/vds/{id}/attach",
    "/perc/vds/{id}/attach/force",
    "/perc/disks",
    "/perc/disks/create/{mib}",
    "/perc/disks/{off}/grow/{mib}",
    "/perc/disks/{off}/delete",
    "/perc/disks/{off}/install",
    "/perc/disks/{off}/template",
    "/perc/disks/{off}/untemplate",
    "/perc/thin",
    "/perc/thin/pool",
    "/perc/thin/pool/delete",
    "/perc/thin/disks",
    "/perc/disks/{off}/clone",
    "/perc/disks/{off}/chunk/{byte_off}/{len}",
    "/perc/disks/{off}/chunk/{byte_off}",
    "/perc/disks/{off}/zero/{byte_off}/{len}",
    "/perc/disks/{off}/flush",
    "/perc/clone/status",
    "/perc/clone/cancel",
    "/perc/backup",
    "/perc/backup/config",
    "/perc/backup/run",
    "/perc/backup/cancel",
    "/perc/nfs",
    "/perc/nfs/config",
    "/perc/nfs/mount",
    "/perc/nfs/unmount",
    "/perc/nfs/refresh",
    "/perc/nfs/files/create",
    "/perc/nfs/files/delete",
    "/perc/nfs/files/rw",
    "/perc/nfs/export-disk",
    "/perc/nfs/import-disk",
    "/perc/iscsi",
    "/perc/iscsi/config",
    "/perc/iscsi/discover",
    "/perc/iscsi/login",
    "/perc/iscsi/logout",
    "/perc/iscsi/probe",
    "/perc/iscsi/rw",
    "/perc/iscsi/export-disk",
    "/perc/iscsi/import-disk",
    "/perc/snapshots",
    "/perc/snapshot/status",
    "/perc/snapshot/cancel",
    "/perc/disks/{off}/snapshots",
    "/perc/snapshots/{id}/revert",
    "/perc/snapshots/{id}",
    "/perc/guests/1/linux/{mib}",
    "/perc/guests/1/linux/{mib}/{ram}",
    "/perc/guests/1/linux/{mib}/{ram}/{cpu}",
    "/perc/guests/1/start",
    "/perc/guests/2/start",
    "/perc/guests/stop",
    "/perc/guests/pause",
    "/perc/guests/resume",
    "/perc/guests/disk/{off}/pause",
    "/perc/guests/disk/{off}/resume",
    "/perc/guests/agent",
    "/perc/guests/agent/shutdown",
    "/perc/guests/agent/reboot",
    "/perc/guests/agent/time-sync",
    "/perc/guests/disk/{off}/agent",
    "/perc/guests/disk/{off}/agent/shutdown",
    "/perc/guests/disk/{off}/agent/reboot",
    "/perc/guests/disk/{off}/agent/time-sync",
    "/perc/guests/disk/{off}/seed",
    "/perc/guests/name",
    "/perc/guests/disk/{off}/tools/mount",
    "/perc/guests/disk/{off}/tools/unmount",
    "/perc/boot",
    "/perc/boot/installed",
    "/perc/boot/reinstall",
    "/perc/library/",
    "/perc/library/status",
    "/perc/library/clear",
    "/perc/nic/",
    "/perc/cpu/",
    "/perc/topology",
    "/perc/pin/{off}",
    "/perc/metering",
    "/perc/quota/{off}",
    "/iso/install",
    "/iso/deploy",
    "/iso/attach",
    "/iso/firmware",
    "/audit/export.json",
    "/audit/export.csv",
];

/// Host / CI marker when the v1 contract matches the routes.
pub const E12_OPENAPI_OK_MARKER: &str = "RAYNU-V-E12-OPENAPI-OK";

/// True when the yaml lists exactly [`API_V1_PATHS`] and each path is in `mgmt/`.
pub fn openapi_v1_matches_routes() -> bool {
    let yaml = include_str!("../docs/openapi/v1.yaml");
    if !yaml.contains("openapi: 3.0.3") || !yaml.contains("version: \"1\"") {
        return false;
    }
    let mut yaml_paths = [""; 256];
    let mut n = 0usize;
    for line in yaml.lines() {
        let Some(rest) = line.strip_prefix("  ") else {
            continue;
        };
        if !rest.starts_with('/') {
            continue;
        }
        let Some(path) = rest.strip_suffix(':') else {
            continue;
        };
        if n >= yaml_paths.len() {
            return false;
        }
        yaml_paths[n] = path;
        n += 1;
    }
    if n != API_V1_PATHS.len() {
        return false;
    }
    let sources = [
        include_str!("http.rs"),
        include_str!("api.rs"),
        include_str!("host_addr.rs"),
        include_str!("host_cert.rs"),
        include_str!("fw_update.rs"),
        include_str!("host_power.rs"),
        include_str!("host_overview.rs"),
        include_str!("iso.rs"),
        include_str!("iso_install.rs"),
        include_str!("datastore.rs"),
        include_str!("disk_store.rs"),
        include_str!("thin_store.rs"),
        include_str!("disk_xfer.rs"),
        include_str!("guest_catalog.rs"),
        include_str!("guest_name.rs"),
        include_str!("backup.rs"),
        include_str!("nfs_store.rs"),
        include_str!("iscsi_store.rs"),
        include_str!("guest_pin.rs"),
        include_str!("guest_quota.rs"),
        include_str!("operator.rs"),
        include_str!("rbac.rs"),
        include_str!("perc_boot_choice.rs"),
        include_str!("port_roles.rs"),
        include_str!("iso_library.rs"),
    ];
    for path in API_V1_PATHS {
        if !yaml_paths[..n].contains(path) {
            return false;
        }
        if !sources.iter().any(|src| src.contains(path)) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v1_contract_matches_the_firmware_routes() {
        assert!(openapi_v1_matches_routes());
        println!("{E12_OPENAPI_OK_MARKER}");
    }
}
