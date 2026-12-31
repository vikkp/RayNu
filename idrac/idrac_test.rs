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
