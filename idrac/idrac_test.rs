use super::*;

#[test]
fn default_is_tier1() {
    assert_eq!(default_tier(), IdracTier::Tier1);
    assert!(thermal_ok_stub());
}

#[test]
fn tier1_health_and_topology() {
    assert!(prop_tier1_health_and_topology());
    let h = read_tier1_health(MOCK_REDFISH).expect("mock redfish");
    assert!(h.all_ok());
    assert!(h.psu_count >= 2);
    let t = read_topology_mock().expect("mock topology");
    assert!(t.socket_count() >= 2);
    assert!(t.slit_count >= 2);
}

#[test]
fn parse_health_ok() {
    assert_eq!(parse_health("\"Health\": \"OK\""), HealthState::Ok);
    assert_eq!(parse_health("Warning"), HealthState::Warning);
}

fn srat_xapic(domain: u32, apic: u8, on: bool) -> [u8; 16] {
    let mut e = [0u8; 16];
    e[1] = 16;
    e[2] = domain as u8;
    e[3] = apic;
    e[4] = u8::from(on);
    e[9..12].copy_from_slice(&domain.to_le_bytes()[1..4]);
    e
}

fn srat_x2apic(domain: u32, apic: u32) -> [u8; 24] {
    let mut e = [0u8; 24];
    e[0] = 2;
    e[1] = 24;
    e[4..8].copy_from_slice(&domain.to_le_bytes());
    e[8..12].copy_from_slice(&apic.to_le_bytes());
    e[12] = 1;
    e
}

fn srat_mem(domain: u32, base: u64, len: u64) -> [u8; 40] {
    let mut e = [0u8; 40];
    e[0] = 1;
    e[1] = 40;
    e[2..6].copy_from_slice(&domain.to_le_bytes());
    e[8..16].copy_from_slice(&base.to_le_bytes());
    e[16..24].copy_from_slice(&len.to_le_bytes());
    e[28] = 1;
    e
}

fn srat_table(entries: &[&[u8]]) -> Vec<u8> {
    let mut t = vec![0u8; 48];
    t[..4].copy_from_slice(b"SRAT");
    for e in entries {
        t.extend_from_slice(e);
    }
    let n = t.len() as u32;
    t[4..8].copy_from_slice(&n.to_le_bytes());
    t
}

#[test]
fn b17_srat_maps_apic_ids_and_hpas_to_compact_nodes() {
    let _g = crate::idrac::hw_events::lock_hw_for_test();
    use crate::idrac::hw_topo::*;
    const GIB: u64 = 1 << 30;
    // Sparse proximity domains 1 and 3 become nodes 0 and 1.
    let table = srat_table(&[
        &srat_xapic(1, 0x10, true),
        &srat_xapic(1, 0x11, false),
        &srat_x2apic(3, 0x120),
        &srat_mem(1, 0, 2 * GIB),
        &srat_mem(1, 4 * GIB, 30 * GIB),
        &srat_mem(3, 34 * GIB, 32 * GIB),
        &srat_mem(3, 80 * GIB, 0),
    ]);
    let mut topo = HwTopology::empty();
    parse_srat(&table, &mut topo);
    assert_eq!(topo.apic_count, 2);
    assert_eq!(topo.mem_count, 3);
    assert_eq!(topo.mem[2], MemRange { base: 34 * GIB, len: 32 * GIB, domain: 3 });

    let mut slit = vec![0u8; 44 + 16];
    slit[..4].copy_from_slice(b"SLIT");
    slit[36] = 4;
    slit[44..].fill(40);
    slit[44 + 4 + 1] = 10;
    slit[44 + 4 + 3] = 21;
    slit[44 + 12 + 1] = 22;
    parse_slit(&slit, &mut topo);

    let prev = with_topo(|t| *t);
    install_for_test(topo);
    assert_eq!(numa_domain_for_apic(0x10), Some(0));
    assert_eq!(numa_domain_for_apic(0x11), None);
    assert_eq!(numa_domain_for_apic(0x120), Some(1));
    assert_eq!(numa_domain_for_hpa(GIB), Some(0));
    assert_eq!(numa_domain_for_hpa(3 * GIB), None);
    assert_eq!(numa_domain_for_hpa(34 * GIB - 1), Some(0));
    assert_eq!(numa_domain_for_hpa(34 * GIB), Some(1));
    assert_eq!(numa_domain_for_hpa(66 * GIB), None);
    assert_eq!(slit_distance(0, 0), Some(10));
    assert_eq!(slit_distance(0, 1), Some(21));
    assert_eq!(slit_distance(1, 0), Some(22));
    assert_eq!(slit_distance(0, 2), None);
    install_for_test(HwTopology::empty());
    assert_eq!(numa_domain_for_apic(0x10), None);
    assert_eq!(slit_distance(0, 0), None);
    install_for_test(prev);
}

#[test]
fn b17_srat_affinity_tables_stop_at_their_caps() {
    use crate::idrac::hw_topo::*;
    let mut t = srat_table(&[]);
    for i in 0..70u32 {
        t.extend_from_slice(&srat_x2apic(i % 2, i));
    }
    for i in 0..20u64 {
        t.extend_from_slice(&srat_mem(0, i << 30, 1 << 30));
    }
    let mut topo = HwTopology::empty();
    parse_srat(&t, &mut topo);
    assert_eq!(topo.apic_count, HW_APIC_CAP);
    assert_eq!(topo.mem_count, HW_MEM_RANGE_CAP);
    assert_eq!(topo.numa[0].cpu_count, 35);
    assert_eq!(topo.node_for_apic(63), Some(1));
    assert_eq!(topo.node_for_apic(64), None);
    parse_srat(&[], &mut topo);
    assert_eq!((topo.apic_count, topo.mem_count), (0, 0));
}

// ---- ADR-021 C16: Redfish storage health ----

mod c16 {
    use crate::idrac::redfish_live::*;
    use crate::idrac::HealthState;

    const BASE: &str = "/redfish/v1/Systems/System.Embedded.1/Storage";
    const CTRL: &str = "RAID.Integrated.1-1";

    fn collection(paths: &[String]) -> String {
        let m: Vec<String> = paths.iter().map(|p| format!(r#"{{"@odata.id":"{p}"}}"#)).collect();
        format!(
            r##"{{"@odata.context":"/redfish/v1/$metadata#StorageCollection.StorageCollection","@odata.id":"{BASE}","@odata.type":"#StorageCollection.StorageCollection","Description":"Collection Of Storage entities","Members":[{}],"Members@odata.count":{},"Name":"Storage Collection"}}"##,
            m.join(","),
            paths.len()
        )
    }

    fn ctrl_path(id: &str) -> String {
        format!("{BASE}/{id}")
    }
    fn vol_path(i: usize) -> String {
        format!("{BASE}/{CTRL}/Volumes/Disk.Virtual.{i}:{CTRL}")
    }
    fn drive_path(i: usize) -> String {
        format!("{BASE}/{CTRL}/Drives/Disk.Bay.{i}:Enclosure.Internal.0-1:{CTRL}")
    }

    fn controller(id: &str, drives: &[String]) -> String {
        let d: Vec<String> = drives.iter().map(|p| format!(r#"{{"@odata.id":"{p}"}}"#)).collect();
        format!(
            r##"{{
  "@odata.context": "/redfish/v1/$metadata#Storage.Storage",
  "@odata.id": "{BASE}/{id}",
  "@odata.type": "#Storage.v1_9_0.Storage",
  "Description": "Integrated RAID Controller 1",
  "Drives": [{d}],
  "Drives@odata.count": {n},
  "Id": "{id}",
  "Links": {{"Enclosures": [{{"@odata.id": "/redfish/v1/Chassis/Enclosure.Internal.0-1:{id}"}}],
            "Oem": {{"Dell": {{"CPUAffinity": []}}}}}},
  "Oem": {{"Dell": {{"@odata.type": "#DellOem.v1_3_0.DellOemResources",
    "DellController": {{"Id": "{id}", "Name": "DellController", "ControllerFirmwareVersion": "25.5.9.0001",
      "CurrentControllerMode": "RAID", "RollupStatus": "OK", "Status": {{"Health": "Critical"}}}},
    "DellControllerBattery": {{"Id": "Battery.Integrated.1:{id}", "Name": "Battery on Integrated RAID Controller 1"}}}}}},
  "Name": "PERC H730P Mini",
  "Status": {{"Health": "OK", "HealthRollup": "OK", "State": "Enabled"}},
  "StorageControllers": [{{
    "@odata.id": "{BASE}/{id}#/StorageControllers/0",
    "ControllerRates": {{"ConsistencyCheckRatePercent": 30, "RebuildRatePercent": 30}},
    "FirmwareVersion": "25.5.9.0001", "Manufacturer": "DELL", "MemberId": "0",
    "Model": "PERC H730P Mini", "Name": "PERC H730P Mini", "SpeedGbps": 12.0,
    "Status": {{"Health": "OK", "HealthRollup": "OK", "State": "Enabled"}},
    "SupportedRAIDTypes": ["RAID0", "RAID1", "RAID5", "RAID6", "RAID10"]}}],
  "StorageControllers@odata.count": 1,
  "Volumes": {{"@odata.id": "{BASE}/{id}/Volumes"}}
}}"##,
            d = d.join(","),
            n = drives.len()
        )
    }

    fn volume(i: usize, raid: &str, health: &str, oem: &str, ops: &str) -> String {
        format!(
            r##"{{"@odata.id":"{p}","@odata.type":"#Volume.v1_6_0.Volume",
"Actions":{{"#Volume.CheckConsistency":{{"target":"{p}/Actions/Volume.CheckConsistency"}}}},
"BlockSizeBytes":512,"CapacityBytes":1199638052864,"Description":"Virtual Disk {i} on Integrated RAID Controller 1",
"Encrypted":false,"Id":"Disk.Virtual.{i}:{CTRL}","Identifiers":[],
"Links":{{"Drives":[{{"@odata.id":"{d}"}}],"Drives@odata.count":1}},
"Oem":{{"Dell":{{"@odata.type":"#DellOem.v1_3_0.DellOemResources",{oem}}}}},
"Name":"VD{i}","Operations":[{ops}],"OptimumIOSizeBytes":131072,"RAIDType":"{raid}",
"Status":{{"Health":"{health}","HealthRollup":"{health}","State":"Enabled"}},"VolumeType":"Mirrored"}}"##,
            p = vol_path(i),
            d = drive_path(i)
        )
    }

    fn vol_online() -> String {
        volume(0, "RAID1", "OK", r#""DellVolume":{"Name":"DellVolume","Id":"oem","RAIDStatus":"Online","RemainingRedundancy":1,"OperationName":"None","OperationPercentComplete":0}"#, "")
    }
    fn vol_degraded() -> String {
        volume(1, "RAID5", "Warning", r#""DellVolume":{"RAIDStatus":"Degraded","RemainingRedundancy":0}"#, "")
    }
    fn vol_rebuild() -> String {
        volume(2, "RAID6", "Warning", r#""DellVolume":{"RAIDStatus":"Rebuilding","RemainingRedundancy":1}"#,
            r#"{"AssociatedTask":null,"OperationName":"Rebuild","PercentageComplete":42}"#)
    }

    fn drive(i: usize, media: &str, health: &str, extra: &str, oem: &str) -> String {
        format!(
            r##"{{"@odata.id":"{p}","@odata.type":"#Drive.v1_11_0.Drive",
"Actions":{{"#Drive.SecureErase":{{"target":"{p}/Actions/Drive.SecureErase"}}}},
"BlockSizeBytes":512,"CapableSpeedGbs":12,"CapacityBytes":1200243695616,
"Description":"Disk {i} in Backplane 1 of Integrated RAID Controller 1",
"Id":"Disk.Bay.{i}:Enclosure.Internal.0-1:{CTRL}",
"Links":{{"Chassis":{{"@odata.id":"/redfish/v1/Chassis/Enclosure.Internal.0-1:{CTRL}"}},"Oem":{{"Dell":{{"CPUAffinity":[]}}}},"Volumes":[]}},
"Oem":{{"Dell":{{"DellDriveSMARTAttributes":{{"@odata.id":"{p}/Oem/Dell/DellDriveSMARTAttributes"}},"DellNVMeSMARTAttributes":null,
  "DellPhysicalDisk":{{"Id":"oem","Name":"DellPhysicalDisk","RAIDType":"HardwareRAID","Slot":{i},"WWN":"5000C500A1B2C3D4"{oem}}}}}}},
"Location":[],"Manufacturer":"SEAGATE","MediaType":"{media}","Model":"ST1200MM0099","Name":"Physical Disk 0:1:{i}",
"Protocol":"SAS","Revision":"ST36","SerialNumber":"WFK1ABCD",
"Status":{{"Health":"{health}","HealthRollup":"{health}","State":"Enabled"}}{extra}}}"##,
            p = drive_path(i)
        )
    }

    fn drv_ok() -> String {
        drive(0, "HDD", "OK", r#","FailurePredicted":false,"HotspareType":"None","Operations":[],"PredictedMediaLifeLeftPercent":null"#,
            r#","RaidStatus":"Online","PredictiveFailureState":"SmartAlertAbsent","OperationName":"None","OperationPercentCompletePercent":0"#)
    }
    fn drv_ssd() -> String {
        drive(1, "SSD", "OK", r#","FailurePredicted":false,"HotspareType":"None","PredictedMediaLifeLeftPercent":87"#, r#","RaidStatus":"Online""#)
    }
    fn drv_pred() -> String {
        drive(2, "HDD", "Warning", r#","FailurePredicted":true"#, r#","RaidStatus":"Online""#)
    }
    fn drv_smart() -> String {
        drive(3, "HDD", "OK", r#","FailurePredicted":false"#, r#","RaidStatus":"Online","PredictiveFailureState":"SmartAlertPresent""#)
    }
    fn drv_rebuild() -> String {
        drive(4, "HDD", "Warning", r#","Operations":[{"OperationName":"Erasing","PercentageComplete":5},{"OperationName":"Rebuilding","PercentageComplete":63}]"#, r#","RaidStatus":"Rebuilding""#)
    }
    fn drv_spare() -> String {
        drive(5, "HDD", "OK", r#","HotspareType":"Global""#, r#","RaidStatus":"Ready""#)
    }

    #[test]
    fn storage_collection_puts_raid_first() {
        let ids = ["CPU.1", "AHCI.Embedded.2-1", "AHCI.Embedded.1-1", "Soft.1", "AHCI.Slot.3-1", "PCIeSSD.Slot.2-C", CTRL];
        let paths: Vec<String> = ids.iter().map(|i| ctrl_path(i)).collect();
        let list = parse_storage_collection_json(&collection(&paths)).unwrap();
        let got: Vec<&str> = list.as_slice().iter().map(|p| p.as_str()).collect();
        assert_eq!(got.len(), CTRL_CAP);
        assert_eq!(got[0], ctrl_path(CTRL));
        assert_eq!(got[1], ctrl_path("CPU.1"));
        assert_eq!(got[2], ctrl_path("AHCI.Slot.3-1"));
        assert_eq!(got[3], ctrl_path("PCIeSSD.Slot.2-C"));
        assert_eq!(list.rejected, 0);

        assert!(parse_storage_collection_json(&collection(&[])).unwrap().is_empty());
        assert!(parse_storage_collection_json(r#"{"error":{"code":"Base.1.2"}}"#).is_err());
        assert!(parse_storage_collection_json("<html>").is_err());
        assert!(parse_storage_collection_json(r#"{"Members":[{"@odata.id":"/redfish/v1/x"}"#).is_err());
    }

    #[test]
    fn controller_reads_top_level_and_inner_fields() {
        let doc = parse_storage_controller_json(&controller(CTRL, &[drive_path(0), drive_path(1)])).unwrap();
        let c = doc.controller;
        assert_eq!(c.id.as_str(), CTRL);
        assert_eq!(c.name.as_str(), "PERC H730P Mini");
        assert_eq!(c.model.as_str(), "PERC H730P Mini");
        assert_eq!(c.firmware.as_str(), "25.5.9.0001");
        assert_eq!(c.health, HealthState::Ok);
        assert_eq!(c.state.as_str(), "Enabled");
        assert_eq!(doc.volumes_path.unwrap().as_str(), format!("{BASE}/{CTRL}/Volumes"));
        assert_eq!(doc.drives.len(), 2);
        assert_eq!(doc.drives.get(1).unwrap().as_str(), drive_path(1));

        let many: Vec<String> = (0..24).map(drive_path).collect();
        let doc = parse_storage_controller_json(&controller(CTRL, &many)).unwrap();
        assert_eq!(doc.drives.len(), DRIVE_CAP);

        // iDRAC 3.x: null health, flat drive links, no OEM block.
        let old = r#"{"Id":"RAID.Integrated.1-1","Name":"PERC H740P Mini",
"Drives":[{"@odata.id":"/redfish/v1/Systems/System.Embedded.1/Storage/Drives/Disk.Bay.0:Enclosure.Internal.0-1:RAID.Integrated.1-1"}],
"Status":{"Health":null,"HealthRollup":null,"State":"Enabled"},
"StorageControllers":[{"FirmwareVersion":"51.16.0-4076","Model":"PERC H740P Mini","Status":{"Health":"Warning","State":"Enabled"}}],
"Volumes":{"@odata.id":"/redfish/v1/Systems/System.Embedded.1/Storage/RAID.Integrated.1-1/Volumes"}}"#;
        let doc = parse_storage_controller_json(old).unwrap();
        assert_eq!(doc.controller.health, HealthState::Warning);
        assert_eq!(doc.drives.len(), 1);
        assert!(parse_storage_controller_json(r#"{"Name":"x"}"#).is_err());
    }

    #[test]
    fn volumes_collection_links_and_expanded() {
        let paths: Vec<String> = (0..12).map(vol_path).collect();
        let c = parse_volumes_collection_json(&collection(&paths)).unwrap();
        assert_eq!(c.inline_n, 0);
        assert_eq!(c.paths.len(), VOL_CAP);
        assert_eq!(c.paths.get(7).unwrap().as_str(), vol_path(7));

        let body = format!(r#"{{"Members":[{},{},{}]}}"#, vol_online(), vol_degraded(), vol_rebuild());
        let c = parse_volumes_collection_json(&body).unwrap();
        assert!(c.paths.is_empty());
        assert_eq!(c.inline_rows().len(), 3);
        assert_eq!(c.inline_rows()[1].raid_status.as_str(), "Degraded");
        assert_eq!(c.inline_rows()[2].rebuild_pct, Some(42));
    }

    #[test]
    fn volume_states() {
        let v = parse_volume_json(&vol_online(), CTRL).unwrap();
        assert_eq!(v.id.as_str(), "Disk.Virtual.0:RAID.Integrated.1-1");
        assert_eq!(v.name.as_str(), "VD0");
        assert_eq!(v.controller_id.as_str(), CTRL);
        assert_eq!(v.raid_type.as_str(), "RAID1");
        assert_eq!(v.capacity_bytes, 1_199_638_052_864);
        assert_eq!(v.health, HealthState::Ok);
        assert_eq!(v.state.as_str(), "Enabled");
        assert_eq!(v.raid_status.as_str(), "Online");
        assert_eq!(v.rebuild_pct, None);
        assert!(v.op_name.is_empty());
        assert_eq!(v.remaining_redundancy, Some(1));

        let v = parse_volume_json(&vol_degraded(), CTRL).unwrap();
        assert_eq!((v.raid_status.as_str(), v.health), ("Degraded", HealthState::Warning));
        assert_eq!(v.remaining_redundancy, Some(0));
        assert!(!v.rebuilding());

        let v = parse_volume_json(&vol_rebuild(), CTRL).unwrap();
        assert_eq!(v.raid_status.as_str(), "Rebuilding");
        assert_eq!(v.rebuild_pct, Some(42));
        assert_eq!(v.op_name.as_str(), "Rebuild");
        assert!(v.rebuilding());

        let v = parse_volume_json(&volume(3, "RAID10", "Critical", r#""DellVolume":{"RAIDStatus":"Failed"}"#, ""), CTRL).unwrap();
        assert_eq!((v.raid_type.as_str(), v.raid_status.as_str()), ("RAID10", "Failed"));
    }

    #[test]
    fn volume_dell_schema_spelling_and_operations() {
        // The names iDRAC9 serves: DellVirtualDisk.RaidStatus.
        let oem = r#""DellVirtualDisk":{"RaidStatus":"Degraded","RemainingRedundancy":0,"OperationName":"Rebuild","OperationPercentComplete":17}"#;
        let v = parse_volume_json(&volume(0, "RAID1", "Warning", oem, ""), CTRL).unwrap();
        assert_eq!(v.raid_status.as_str(), "Rebuilding");
        assert_eq!(v.rebuild_pct, Some(17));
        assert_eq!(v.remaining_redundancy, Some(0));

        let oem = r#""DellVirtualDisk":{"RaidStatus":"Degraded","OperationalStates":["Rebuild"],"ProgressPercent":9}"#;
        let v = parse_volume_json(&volume(0, "RAID1", "Warning", oem, ""), CTRL).unwrap();
        assert_eq!(v.rebuild_pct, Some(9));

        for op in ["BackgroundInitialization", "CheckConsistency", "Check Consistency"] {
            let ops = format!(r#"{{"OperationName":"{op}","PercentageComplete":55}}"#);
            let v = parse_volume_json(&volume(0, "RAID5", "OK", r#""DellVolume":{"RAIDStatus":"Online"}"#, &ops), CTRL).unwrap();
            assert_eq!(v.rebuild_pct, Some(55));
            assert_eq!(v.op_name.as_str(), op);
            assert_eq!(v.raid_status.as_str(), "Online");
            assert!(!v.rebuilding());
        }
        let ops = r#"{"OperationName":"Sanitize","PercentageComplete":5},{"OperationName":"Rebuild","PercentageComplete":250}"#;
        let v = parse_volume_json(&volume(0, "RAID5", "OK", r#""DellVolume":null"#, ops), CTRL).unwrap();
        assert_eq!(v.op_name.as_str(), "Rebuild");
        assert_eq!(v.rebuild_pct, None);
        assert!(v.rebuilding());
    }

    #[test]
    fn volume_without_oem_derives_from_status() {
        let legacy = |vt: &str, h: &str, ops: &str| {
            let body = format!(r##"{{"@odata.type":"#Volume.v1_0_3.Volume","Id":"Disk.Virtual.0:RAID.Integrated.1-1","Name":"UBUNTU0","Operations":[{ops}],"Status":{{"HealthRollup":"{h}","State":"Enabled","Health":"{h}"}},"CapacityBytes":429496729600,"VolumeType":"{vt}"}}"##);
            parse_volume_json(&body, CTRL).unwrap()
        };
        let v = legacy("Mirrored", "OK", "");
        assert_eq!((v.raid_type.as_str(), v.raid_status.as_str()), ("RAID1", "Online"));
        assert_eq!(v.remaining_redundancy, None);
        assert_eq!(legacy("RawDevice", "OK", "").raid_type.as_str(), "NonRAID");
        assert_eq!(legacy("NonRedundant", "OK", "").raid_type.as_str(), "RAID0");
        assert_eq!(legacy("SpannedMirrors", "OK", "").raid_type.as_str(), "RAID10");
        assert_eq!(legacy("StripedWithParity", "OK", "").raid_type.as_str(), "StripedWithParity");
        assert_eq!(legacy("Mirrored", "Warning", "").raid_status.as_str(), "Degraded");
        assert_eq!(legacy("Mirrored", "Critical", "").raid_status.as_str(), "Failed");
        let v = legacy("Mirrored", "Warning", r#"{"OperationName":"Rebuilding","PercentageComplete":100}"#);
        assert_eq!((v.raid_status.as_str(), v.rebuild_pct), ("Rebuilding", Some(100)));
        let v = parse_volume_json(&volume(0, "None", "OK", r#""X":1"#, ""), CTRL).unwrap();
        assert_eq!(v.raid_type.as_str(), "NonRAID");
    }

    #[test]
    fn drive_states() {
        let d = parse_drive_json(&drv_ok(), CTRL).unwrap();
        assert_eq!(d.id.as_str(), "Disk.Bay.0:Enclosure.Internal.0-1:RAID.Integrated.1-1");
        assert_eq!(d.name.as_str(), "Physical Disk 0:1:0");
        assert_eq!(d.controller_id.as_str(), CTRL);
        assert_eq!(d.model.as_str(), "ST1200MM0099");
        assert_eq!((d.media_type.as_str(), d.protocol.as_str()), ("HDD", "SAS"));
        assert_eq!(d.capacity_bytes, 1_200_243_695_616);
        assert_eq!((d.health, d.state.as_str()), (HealthState::Ok, "Enabled"));
        assert_eq!(d.raid_status.as_str(), "Online");
        assert!(d.hotspare.is_empty() && !d.failure_predicted && !d.rebuilding());
        assert_eq!((d.life_left_pct, d.rebuild_pct, d.slot), (None, None, Some(0)));

        let d = parse_drive_json(&drv_ssd(), CTRL).unwrap();
        assert_eq!((d.media_type.as_str(), d.life_left_pct, d.slot), ("SSD", Some(87), Some(1)));

        assert!(parse_drive_json(&drv_pred(), CTRL).unwrap().failure_predicted);
        assert!(parse_drive_json(&drv_smart(), CTRL).unwrap().failure_predicted);

        let d = parse_drive_json(&drv_rebuild(), CTRL).unwrap();
        assert_eq!((d.raid_status.as_str(), d.rebuild_pct), ("Rebuilding", Some(63)));
        assert!(d.rebuilding());

        let d = parse_drive_json(&drv_spare(), CTRL).unwrap();
        assert_eq!((d.hotspare.as_str(), d.raid_status.as_str()), ("Global", "HotSpare"));
    }

    #[test]
    fn drive_oem_fallbacks() {
        let body = drive(7, "SSD", "OK", r#","HotspareType":"None","PredictedMediaLifeLeftPercent":null"#,
            r#","RaidStatus":"HotSpare","HotspareStatus":"Dedicated","RemainingRatedWriteEndurancePercent":8"#);
        let d = parse_drive_json(&body, CTRL).unwrap();
        assert_eq!((d.hotspare.as_str(), d.raid_status.as_str()), ("Dedicated", "HotSpare"));
        assert_eq!(d.life_left_pct, Some(8));

        let body = drive(7, "HDD", "OK", "", r#","RaidStatus":"Online","OperationName":"Rebuild","OperationPercentCompletePercent":30,"RemainingRatedWriteEndurancePercent":255"#);
        let d = parse_drive_json(&body, CTRL).unwrap();
        assert_eq!((d.raid_status.as_str(), d.rebuild_pct, d.life_left_pct), ("Rebuilding", Some(30), None));

        for st in ["Ready", "Failed", "Foreign"] {
            let body = drive(1, "HDD", "OK", "", &format!(r#","RaidStatus":"{st}""#));
            assert_eq!(parse_drive_json(&body, CTRL).unwrap().raid_status.as_str(), st);
        }

        let nvme = r#"{"Id":"Disk.Bay.8:Enclosure.Internal.0-1","MediaType":"SSD","Protocol":"PCIe","PredictedMediaLifeLeftPercent":99.0,
"Status":{"Health":"OK","State":"Enabled"},"Oem":{"Dell":{"DellPhysicalDisk":{"DeviceProtocol":"NVMe-MI1.0","RaidStatus":null,"Slot":null,"PredictiveFailureState":null}}}}"#;
        let d = parse_drive_json(nvme, "CPU.1").unwrap();
        assert_eq!((d.protocol.as_str(), d.raid_status.as_str()), ("NVMe", "Online"));
        assert_eq!((d.life_left_pct, d.slot), (Some(99), Some(8)));

        let d = parse_drive_json(r#"{"Id":"d1","Status":{"Health":"Critical","State":"UnavailableOffline"},"PhysicalLocation":{"PartLocation":{"LocationOrdinalValue":3}}}"#, "1").unwrap();
        assert_eq!((d.raid_status.as_str(), d.slot), ("Failed", Some(3)));
    }

    #[test]
    fn strings_decode_and_truncate_cleanly() {
        let d = parse_drive_json(r#"{"Id":"d1","Name":"A \"q\" \\ \u00e9\n\ud83d\ude00","Model":"ééééééééééééééééééééééééé"}"#, "c").unwrap();
        assert_eq!(d.name.as_str(), "A \"q\" \\ é😀");
        assert_eq!(d.model.as_str().chars().count(), 20);
        for bad in ["", "{", "[]", r#"{"Id":"\u12"}x"#, r#"{"Id":"abc"#] {
            assert!(parse_drive_json(bad, "c").is_err(), "{bad}");
        }
        let _ = parse_drive_json(r#"{"Id":"\u12","Name":"\","CapacityBytes":-5,"Operations":{},"Status":[]}"#, "c");
        let deep = format!(r#"{{"x":{}{},"Id":"d"}}"#, "[".repeat(20000), "]".repeat(20000));
        assert!(parse_drive_json(&deep, "c").is_ok());
    }

    #[test]
    fn injected_paths_are_rejected() {
        let bad = [
            "https://evil.example/redfish/v1/x",
            "//evil.example/redfish/v1/x",
            "/redfish/v2/Systems",
            "/cgi-bin/login",
            "redfish/v1/Systems",
            "/redfish/v1/",
            "/redfish/v1/x\r\nX-Evil: 1",
            "/redfish/v1/x\nGET /",
            "/redfish/v1/x HTTP/1.1",
            "/redfish/v1/x\ty",
            "/redfish/v1/x\u{0}",
            "/redfish/v1/x\u{7f}",
            "/redfish/v1/../../etc/passwd",
            "/redfish/v1/%0d%0aX",
            "/redfish/v1/%2e%2e/x",
            "/redfish/v1/x#/StorageControllers/0",
            "/redfish/v1/é",
        ];
        for p in bad {
            assert!(!valid_redfish_path(p), "{p:?}");
        }
        assert!(!valid_redfish_path(&format!("/redfish/v1/{}", "a".repeat(PATH_N))));
        assert!(valid_redfish_path(STORAGE_PATH));
        assert!(valid_redfish_path(&drive_path(3)));
        assert!(valid_redfish_path("/redfish/v1/Systems/1/Storage/1/Volumes?$expand=.($levels=1)"));

        let wire = [
            "http://evil.example/x",
            "/redfish/v1/x\\r\\nHost: evil",
            "/redfish/v1/x\\u000d\\u000a",
            "/redfish/v1/a b",
            "/other",
        ];
        let mut paths: Vec<String> = wire.iter().map(|s| s.to_string()).collect();
        assert_eq!(parse_storage_collection_json(&collection(&paths)).unwrap_err(), "path");
        assert_eq!(parse_volumes_collection_json(&collection(&paths)).unwrap_err(), "path");
        paths.push(ctrl_path(CTRL));
        let list = parse_storage_collection_json(&collection(&paths)).unwrap();
        assert_eq!((list.len(), list.rejected), (1, 5));
        let c = parse_volumes_collection_json(&collection(&paths)).unwrap();
        assert_eq!((c.paths.len(), c.paths.rejected), (1, 5));

        let body = controller(CTRL, &paths).replace(&format!("{BASE}/{CTRL}/Volumes"), "/redfish/v1/v\\r\\nX: y");
        let doc = parse_storage_controller_json(&body).unwrap();
        assert!(doc.volumes_path.is_none());
        assert_eq!((doc.drives.len(), doc.drives.rejected), (1, 5));
    }

    fn serve(path: &str) -> Option<String> {
        let drives = [drv_ok(), drv_ssd(), drv_pred(), drv_smart(), drv_rebuild(), drv_spare()];
        let vols = [vol_online(), vol_degraded(), vol_rebuild()];
        if path == STORAGE_PATH {
            return Some(collection(&[ctrl_path("AHCI.Embedded.1-1"), ctrl_path(CTRL)]));
        }
        if path == ctrl_path(CTRL) {
            return Some(controller(CTRL, &(0..drives.len()).map(drive_path).collect::<Vec<_>>()));
        }
        if path == ctrl_path("AHCI.Embedded.1-1") {
            return Some(controller("AHCI.Embedded.1-1", &[]));
        }
        if path == format!("{}/Volumes", ctrl_path("AHCI.Embedded.1-1")) {
            return Some(collection(&[]));
        }
        if path == format!("{}/Volumes", ctrl_path(CTRL)) {
            return Some(collection(&(0..vols.len()).map(vol_path).collect::<Vec<_>>()));
        }
        (0..vols.len()).find(|i| path == vol_path(*i)).map(|i| vols[i].clone())
            .or_else(|| (0..drives.len()).find(|i| path == drive_path(*i)).map(|i| drives[i].clone()))
    }

    fn tier1_up() {
        let t = parse_thermal_json(r#"{"Temperatures":[{"Name":"CPU1","ReadingCelsius":41,"Status":{"Health":"OK"}}]}"#).unwrap();
        let p = parse_power_json(r#"{"PowerSupplies":[{"Name":"PS1","PowerOutputWatts":150,"Status":{"Health":"OK"}}],"PowerControl":[{"PowerConsumedWatts":177}]}"#).unwrap();
        publish_snapshot(RedfishSnapshot::empty());
        publish_tier1(&t, &p, 1_800_000_000, Some([7; 32]));
    }

    fn assert_tier1_intact() {
        let s = snapshot();
        assert!(s.ok);
        assert_eq!(s.err_len, 0);
        assert_eq!((s.thermal.temp_n, s.thermal.temps[0].reading_celsius), (1, 41));
        assert_eq!((s.power.psu_n, s.power.total_watts), (1, 177));
        assert_eq!(s.last_poll_unix, 1_800_000_000);
        assert!(s.have_cert && s.cert == [7; 32]);
    }

    fn line(s: &StorageSnap) -> String {
        let mut b = [0u8; 96];
        let n = format_c16_line(s, &mut b);
        String::from_utf8(b[..n].to_vec()).unwrap()
    }

    #[test]
    fn walk_visits_every_phase_and_publishes() {
        let _g = crate::idrac::hw_events::lock_hw_for_test();
        tier1_up();
        let mut w = Box::new(StorageWalk::empty());
        w.start();
        let mut phases = Vec::new();
        loop {
            phases.push(w.phase().code());
            let body = serve(w.path()).unwrap_or_else(|| panic!("unexpected {}", w.path()));
            match w.on_response(200, body.as_bytes()) {
                WalkStep::Next => continue,
                step => {
                    assert_eq!(step, WalkStep::Done);
                    break;
                }
            }
        }
        assert_eq!(phases, [3, 4, 4, 5, 5, 5, 5, 5, 6, 6, 6, 6, 6, 6]);
        assert_eq!(w.phase(), WalkPhase::Idle);
        publish_storage(w.snap());
        assert_tier1_intact();
        let s = snapshot().storage;
        assert!(s.ok);
        // The empty chipset controller is hidden.
        assert_eq!((s.ctrl_n, s.vol_n, s.drive_n), (1, 3, 6));
        assert!(s.vol_rows().iter().all(|v| v.controller_id.as_str() == CTRL));
        assert!(s.drive_rows().iter().all(|d| d.controller_id.as_str() == CTRL));
        assert_eq!(line(&s), "boot: C16 storage ok ctrls=1 vds=3 drives=6 pred_fail=2 rebuild=2");

        // The next Tier 1 publish keeps the storage rows.
        let cur = snapshot();
        publish_tier1(&cur.thermal, &cur.power, cur.last_poll_unix, Some(cur.cert));
        assert_eq!(snapshot().storage, s);
        publish_snapshot(RedfishSnapshot::empty());
    }

    #[test]
    fn walk_takes_expanded_volumes_and_respects_caps() {
        let mut w = Box::new(StorageWalk::empty());
        w.start();
        let ctrls: Vec<String> = (1..=6).map(|i| ctrl_path(&format!("RAID.Slot.{i}-1"))).collect();
        let mut gets = 0;
        loop {
            gets += 1;
            let path = w.path().to_string();
            let id = path.rsplit('/').next().unwrap().to_string();
            let body = if path == STORAGE_PATH {
                collection(&ctrls)
            } else if path.ends_with("RAID.Slot.1-1/Volumes") {
                format!(r#"{{"Members":[{},{}]}}"#, vol_online(), vol_degraded())
            } else if path.ends_with("/Volumes") {
                collection(&(0..10).map(|i| format!("{path}/v{i}")).collect::<Vec<_>>())
            } else if path.contains("/Volumes/") || path.contains("/Drives/") {
                format!(r#"{{"Id":"{id}","Status":{{"Health":"OK"}}}}"#)
            } else {
                controller(&id, &(0..10).map(|i| format!("{path}/Drives/d{i}")).collect::<Vec<_>>())
            };
            if w.on_response(200, body.as_bytes()) != WalkStep::Next {
                break;
            }
        }
        let s = w.snap();
        assert!(s.ok);
        assert_eq!((s.ctrl_n as usize, s.vol_n as usize, s.drive_n as usize), (CTRL_CAP, VOL_CAP, DRIVE_CAP));
        assert_eq!(s.volumes[0].controller_id.as_str(), "RAID.Slot.1-1");
        assert_eq!(s.volumes[7].controller_id.as_str(), "RAID.Slot.2-1");
        assert_eq!(s.drives[15].controller_id.as_str(), "RAID.Slot.2-1");
        assert_eq!(gets, 1 + 4 + 2 + 6 + 16);
    }

    const AHCI: &str = "AHCI.Embedded.1-1";

    /// Run a walk where `over` may replace the reply for a path.
    fn run_walk(over: impl Fn(&str) -> Option<(u16, String)>) -> (WalkStep, Box<StorageWalk>, Vec<String>) {
        let mut w = Box::new(StorageWalk::empty());
        w.start();
        let mut seen = Vec::new();
        loop {
            let path = w.path().to_string();
            seen.push(path.clone());
            let (status, body) = over(&path)
                .unwrap_or_else(|| (200, serve(&path).unwrap_or_else(|| panic!("unexpected {path}"))));
            match w.on_response(status, body.as_bytes()) {
                WalkStep::Next => continue,
                step => return (step, w, seen),
            }
        }
    }

    fn assert_perc_intact(s: &StorageSnap) {
        assert!(s.ok);
        assert_eq!(s.err_len, 0);
        assert_eq!((s.ctrl_n, s.vol_n, s.drive_n), (1, 3, 6));
        assert_eq!(s.controllers[0].id.as_str(), CTRL);
        assert!(s.vol_rows().iter().all(|v| v.controller_id.as_str() == CTRL));
        assert!(s.drive_rows().iter().all(|d| d.controller_id.as_str() == CTRL));
    }

    #[test]
    fn missing_volumes_collection_counts_as_empty() {
        for code in [404, 501] {
            let target = format!("{}/Volumes", ctrl_path(AHCI));
            let (step, w, seen) = run_walk(|p| (p == target).then(|| (code, String::new())));
            assert_eq!(step, WalkStep::Done);
            assert!(seen.contains(&target));
            assert_perc_intact(w.snap());

            // A controller with drives stays, with no volumes.
            let (step, w, _) = run_walk(|p| {
                (p == format!("{}/Volumes", ctrl_path(CTRL))).then(|| (code, String::new()))
            });
            assert_eq!(step, WalkStep::Done);
            let s = w.snap();
            assert!(s.ok);
            assert_eq!((s.ctrl_n, s.vol_n, s.drive_n), (1, 0, 6));
        }
    }

    #[test]
    fn missing_secondary_controller_is_skipped() {
        for code in [404, 501] {
            let (step, w, seen) = run_walk(|p| (p == ctrl_path(AHCI)).then(|| (code, String::new())));
            assert_eq!(step, WalkStep::Done);
            assert!(!seen.contains(&format!("{}/Volumes", ctrl_path(AHCI))));
            assert_perc_intact(w.snap());
        }

        // Skip the middle candidate. The one after it must take slot 1
        // and keep its own volumes and drives.
        let (gone, kept) = ("AHCI.Slot.2-1", "AHCI.Slot.3-1");
        let (step, w, seen) = run_walk(|p| {
            let body = if p == STORAGE_PATH {
                collection(&[ctrl_path(CTRL), ctrl_path(gone), ctrl_path(kept)])
            } else if p == ctrl_path(gone) {
                return Some((404, String::new()));
            } else if p == ctrl_path(kept) {
                controller(kept, &[format!("{p}/Drives/d0")])
            } else if p == format!("{}/Volumes", ctrl_path(kept)) {
                collection(&[format!("{p}/v0")])
            } else if p.starts_with(&ctrl_path(kept)) {
                format!(r#"{{"Id":"{}","Status":{{"Health":"OK"}}}}"#, p.rsplit('/').next().unwrap())
            } else {
                return None;
            };
            Some((200, body))
        });
        assert_eq!(step, WalkStep::Done);
        assert!(!seen.contains(&format!("{}/Volumes", ctrl_path(gone))));
        let s = w.snap();
        assert_eq!((s.ctrl_n, s.vol_n, s.drive_n), (2, 4, 7));
        assert_eq!(s.controllers[0].id.as_str(), CTRL);
        assert_eq!(s.controllers[1].id.as_str(), kept);
        assert!(s.controllers[2].id.is_empty());
        assert_eq!(s.volumes[3].controller_id.as_str(), kept);
        assert_eq!(s.drives[6].controller_id.as_str(), kept);
    }

    #[test]
    fn other_http_errors_still_fail_the_walk() {
        let (step, _, all) = run_walk(|_| None);
        assert_eq!(step, WalkStep::Done);
        assert_eq!(all.len(), 14);
        for target in &all {
            let optional = target.ends_with("/Volumes") || *target == ctrl_path(AHCI);
            for code in [401, 403, 404, 500, 501] {
                if optional && (code == 404 || code == 501) {
                    continue;
                }
                let (step, w, _) = run_walk(|p| (p == target).then(|| (code, String::from("{}"))));
                assert_eq!(step, WalkStep::Failed, "{code} on {target}");
                assert!(!w.snap().ok);
                assert_eq!(w.snap().ctrl_n, 0);
                assert_eq!(w.phase(), WalkPhase::Idle);
            }
        }
        let (step, w, _) = run_walk(|p| (p == ctrl_path(CTRL)).then(|| (404, String::new())));
        assert_eq!(step, WalkStep::Failed);
        assert_eq!(w.snap().err_bytes(), b"ctrl http 404");
    }

    #[test]
    fn storage_failure_leaves_tier1_alone() {
        let _g = crate::idrac::hw_events::lock_hw_for_test();
        tier1_up();
        let mut w = Box::new(StorageWalk::empty());
        // Fail at each of the 14 requests in turn, three ways.
        for stop in 0..14 {
            for mode in 0..3 {
                let mut good = StorageSnap::empty();
                good.ok = true;
                good.ctrl_n = 1;
                publish_storage(&good);
                w.start();
                for _ in 0..stop {
                    let body = serve(w.path()).unwrap();
                    assert_eq!(w.on_response(200, body.as_bytes()), WalkStep::Next);
                }
                let step = match mode {
                    0 => w.on_response(503, b"{}"),
                    1 => w.fail("timeout", None),
                    _ => w.on_response(200, b"{\"Members\":"),
                };
                assert_eq!(step, WalkStep::Failed);
                assert_eq!(w.phase().code(), 0);
                set_storage_error(w.snap().err_bytes());
                assert_tier1_intact();
                let s = snapshot().storage;
                assert!(!s.ok && s.err_len > 0 && s.ctrl_n == 0);
                let want = ["http 503", "timeout", "parse"][mode];
                assert!(line(&s).ends_with(want), "{}", line(&s));
            }
        }
        w.start();
        w.on_response(503, b"");
        assert_eq!(line(w.snap()), "boot: C16 storage err=storage http 503");
        publish_snapshot(RedfishSnapshot::empty());
    }

    #[test]
    fn poller_routes_storage_failures_away_from_tier1() {
        // The socket glue is firmware-only. Pin its isolation points.
        let src = include_str!("../mgmt/host_nic_listen.rs");
        let fail = &src[src.find("fn f3_fail(").unwrap()..];
        let guard = fail.find("if unsafe { F3_PHASE } >= 3").unwrap();
        assert!(guard < fail.find("redfish_live::set_error").unwrap());
        let glue = &src[src.find("unsafe fn c16_walk").unwrap()..src.find("fn f3_abort(").unwrap()];
        assert!(!glue.contains("redfish_live::set_error"));
        assert!(src.find("f3_publish(&thermal, &power, cert);").unwrap() < src.find("c16_walk().start();").unwrap());
        assert!(src.contains("const F3_REPLY_CAP: usize = 64 * 1024;"));
    }

    #[test]
    fn large_chunked_storage_reply_parses() {
        let pad = "x".repeat(24 * 1024);
        let body = drv_pred().replacen('{', &format!(r#"{{"Pad":"{pad}","#), 1);
        let mut raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for c in body.as_bytes().chunks(4096) {
            raw.extend_from_slice(format!("{:x}\r\n", c.len()).as_bytes());
            raw.extend_from_slice(c);
            raw.extend_from_slice(b"\r\n");
        }
        raw.extend_from_slice(b"0\r\n\r\n");
        assert!(raw.len() < 64 * 1024);
        let mut out = vec![0u8; 64 * 1024];
        let (st, n) = http_complete_eof(&raw, false, &mut out).unwrap();
        assert_eq!(st, 200);
        let d = parse_drive_json(core::str::from_utf8(&out[..n]).unwrap(), CTRL).unwrap();
        assert!(d.failure_predicted);
    }
}
