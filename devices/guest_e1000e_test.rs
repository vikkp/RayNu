use super::*;
use crate::guest::slot;

fn setup() {
    reset();
    crate::devices::guest_irq::reset();
    crate::devices::guest_irq::note_linux_dev_irq();
    crate::devices::lapic_virt::reset();
    crate::devices::guest_virtio_net::reset_keep_config();
    slot::set_current(0);
    slot::set_on(0, true);
    crate::mgmt::guest_pause::reset_for_test();
}

fn cfg_addr(reg: u8) -> u32 {
    0x8000_0000 | (u32::from(GUEST_E1000E_PCI_DEV) << 11) | u32::from(reg)
}

fn cfg_read(reg: u8, size: u8) -> u32 {
    pci_write_addr(cfg_addr(reg));
    pci_read_data(0xCFC + u16::from(reg & 3), size)
}

fn cfg_write(reg: u8, size: u8, val: u32) {
    pci_write_addr(cfg_addr(reg));
    pci_write_data(0xCFC + u16::from(reg & 3), size, val);
}

fn bar0() -> u64 {
    bar0_gpa().expect("bar0")
}

fn bar3() -> u64 {
    bar3_gpa().expect("bar3")
}

fn mmio_w(off: u32, val: u32) -> bool {
    mmio_write(bar0() + u64::from(off), 4, u64::from(val))
}

fn mmio_r(off: u32) -> u32 {
    mmio_read(bar0() + u64::from(off), 4) as u32
}

struct Guest {
    mem: Vec<u8>,
    base: u64,
}

impl Guest {
    fn new(base: u64, len: usize) -> Self {
        Self {
            mem: vec![0u8; len],
            base,
        }
    }
    fn translate(&self) -> impl Fn(u64) -> Option<u64> + '_ {
        let ptr = self.mem.as_ptr() as u64;
        let base = self.base;
        let len = self.mem.len() as u64;
        move |gpa| {
            if gpa >= base && gpa < base + len {
                Some(ptr + (gpa - base))
            } else {
                None
            }
        }
    }
    fn put(&mut self, gpa: u64, bytes: &[u8]) {
        let o = (gpa - self.base) as usize;
        self.mem[o..o + bytes.len()].copy_from_slice(bytes);
    }
    fn get(&self, gpa: u64, n: usize) -> Vec<u8> {
        let o = (gpa - self.base) as usize;
        self.mem[o..o + n].to_vec()
    }
}

fn bring_up() {
    enable();
    cfg_write(0x04, 2, 0x0006);
    cfg_write(0x10, 4, GUEST_E1000E_BAR0_DEFAULT as u32);
    cfg_write(0x1C, 4, GUEST_E1000E_BAR3_DEFAULT as u32);
}

fn mac0() -> [u8; 6] {
    unpack_mac(packed_mac_of(0).unwrap())
}

#[test]
fn linux_default_hides_e1000e() {
    setup();
    assert!(!enabled());
    pci_write_addr(cfg_addr(0));
    assert!(!pci_selects(cfg_addr(0)));
    assert_eq!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF);
    crate::devices::guest_platform::reset();
    let ecam =
        crate::devices::guest_platform::ECAM_BASE_GPA + (u64::from(GUEST_E1000E_PCI_DEV) << 15);
    assert_eq!(crate::devices::guest_platform::ecam_read(ecam, 2), 0xFFFF);
    assert!(!covers(GUEST_E1000E_BAR0_DEFAULT));
    assert!(!is_e1000e_bar_2m_gpa(GUEST_E1000E_BAR0_DEFAULT));
    assert!(bar0_gpa().is_none());
    assert!(bar3_gpa().is_none());
    reset();
}

#[test]
fn pcie_bars_eeprom_phy_and_status() {
    setup();
    bring_up();
    assert_eq!(cfg_read(0x00, 4), 0x10D3_8086);
    assert_eq!(cfg_read(0x08, 4), 0x0200_0000);
    assert_eq!(cfg_read(0x34, 1), 0x40);
    assert_eq!(cfg_read(0x3D, 1), 0x01);
    assert_eq!(cfg_read(0x40, 4), 0x0003_5001);
    assert_eq!(cfg_read(0x50, 2), 0x6011);
    assert_eq!(cfg_read(0x54, 4), 0x0000_0003);
    assert_eq!(cfg_read(0x58, 4), 0x0000_2003);
    cfg_write(0x04, 2, 0x0006);
    cfg_write(0x05, 1, 0x04);
    assert_eq!(cfg_read(0x04, 1), 0x06);
    assert_eq!(cfg_read(0x04, 2) & 0x0400, 0x0400);
    cfg_write(0x53, 1, 0x80);
    assert_eq!(cfg_read(0x52, 2) & 0x8000, 0x8000);
    cfg_write(0x10, 4, 0xFFFF_FFFF);
    assert!(bar0_gpa().is_none());
    assert_eq!(cfg_read(0x10, 4), 0xFFFE_0000);
    cfg_write(0x10, 4, 0xFFFF_FFF0);
    assert!(bar0_gpa().is_none());
    assert_eq!(cfg_read(0x10, 4), 0xFFFE_0000);
    cfg_write(0x1C, 4, 0xFFFF_FFFF);
    assert!(bar3_gpa().is_none());
    assert_eq!(cfg_read(0x1C, 4), 0xFFFF_C000);
    cfg_write(0x10, 4, 0xFE02_0000);
    cfg_write(0x1C, 4, 0xFE04_0000);
    assert_eq!(bar0_gpa(), Some(0xFE02_0000));
    assert_eq!(bar3_gpa(), Some(0xFE04_0000));
    assert!(covers(0xFE02_0000));
    assert!(covers(0xFE04_0000));

    let mut sum = 0u16;
    for i in 0..64u32 {
        mmio_w(0x14, (i << 2) | 1);
        let v = mmio_r(0x14);
        assert_eq!(v & 2, 2);
        sum = sum.wrapping_add((v >> 16) as u16);
        if i < 0x3F {
            assert_eq!(eeprom_word(i as usize), (v >> 16) as u16);
        }
    }
    assert_eq!(sum, 0xBABA);
    let mac = mac0();
    assert_eq!(eeprom_word(0), u16::from_le_bytes([mac[0], mac[1]]));
    assert_eq!(mmio_r(0x08) & (1 << 19), 0);
    let st = mmio_r(0x08);
    assert!(st == 0x0000_0083 || st == 0x0000_0081);
    mmio_w(0x20, (2 << 26) | (1 << 21) | (2 << 16));
    assert_eq!(mmio_r(0x20) & 0xFFFF, 0x0141);
    mmio_w(0x20, (2 << 26) | (1 << 21) | (3 << 16));
    assert_eq!(mmio_r(0x20) & 0xFFFF, 0x0CB1);
    mmio_w(0x20, (2 << 26) | (1 << 21) | (0 << 16));
    assert_eq!(mmio_r(0x20) & 0xFFFF, 0x1140);
    mmio_w(0x20, (2 << 26) | (1 << 21) | (1 << 16));
    assert_eq!(mmio_r(0x20) & 0xFFFF, 0x796D);
    mmio_w(0x20, (2 << 26) | (1 << 21) | (17 << 16));
    assert_eq!(mmio_r(0x20) & 0xFFFF, 0xAC00);
    mmio_w(0x20, (1 << 26) | (1 << 21) | 0x8000);
    mmio_w(0x20, (2 << 26) | (1 << 21));
    assert_eq!(mmio_r(0x20) & 0xFFFF, 0x1140);
    mmio_w(0x20, (2 << 26) | (2 << 21));
    assert_eq!(mmio_r(0x20) & 0x5000_0000, 0x5000_0000);
    assert_eq!(mmio_r(0x5B50) & 1, 0);
    mmio_w(0x5B50, 0x2);
    assert_eq!(mmio_r(0x5B50) & 2, 2);
    mmio_w(0x5B50, 0);
    assert_eq!(mmio_r(0x5B50) & 1, 0);
    mmio_w(0x0F00, 1 << 5);
    assert_eq!(mmio_r(0x0F00) & (1 << 5), 1 << 5);
    reset();
}

fn program_rx(g: &mut Guest, ring: u64, buf: u64, n: u32) {
    for i in 0..n {
        g.put(
            ring + u64::from(i) * 16,
            &(buf + u64::from(i) * 2048).to_le_bytes(),
        );
    }
    mmio_w(0x2800, ring as u32);
    mmio_w(0x2804, (ring >> 32) as u32);
    mmio_w(0x2808, n * 16);
    mmio_w(0x2810, 0);
    mmio_w(0x2818, n - 1);
    mmio_w(0x0100, 2 | (1 << 15) | (1 << 4) | (1 << 26));
}

#[test]
fn rx_legacy_extended_filters_and_above_4g() {
    setup();
    bring_up();
    let mut g = Guest::new(0x1_0000_0000, 0x20000);
    let ring = g.base + 0x1000;
    let buf = g.base + 0x4000;
    program_rx(&mut g, ring, buf, 8);
    let mac = mac0();
    let mut uni = [0u8; 64];
    uni[..6].copy_from_slice(&mac);
    uni[6..12].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
    let t = g.translate();
    assert!(deliver_rx(&uni, &t));
    assert_eq!(g.get(buf, 64), uni);
    assert_eq!(g.get(ring + 8, 2), (uni.len() as u16).to_le_bytes());
    assert_eq!(g.get(ring + 12, 1), vec![0x03]);
    assert_eq!(rdh(), 1);
    assert_ne!(icr() & (ICR_RXT0 | ICR_RXQ0), 0);

    let mut bcast = uni;
    bcast[..6].copy_from_slice(&[0xFF; 6]);
    assert!(deliver_rx(&bcast, &t));
    mmio_w(0x0100, 2 | (1 << 4) | (1 << 26));
    mmio_w(0x2810, 0);
    mmio_w(0x2818, 7);
    assert!(deliver_rx(&bcast, &t), "MPE accepts broadcast without BAM");

    let mcast = [0x01, 0x00, 0x5E, 0x00, 0x00, 0x01];
    let mut mframe = uni;
    mframe[..6].copy_from_slice(&mcast);
    mmio_w(0x0100, 2 | (1 << 15) | (1 << 26));
    assert!(!deliver_rx(&mframe, &t));
    for mo in 0..4u32 {
        let hash = {
            let b4 = u16::from(mcast[4]);
            let b5 = u16::from(mcast[5]);
            match mo {
                0 => ((b5 << 4) | (b4 >> 4)) & 0xFFF,
                1 => ((b5 << 5) | (b4 >> 3)) & 0xFFF,
                2 => ((b5 << 6) | (b4 >> 2)) & 0xFFF,
                _ => ((b5 << 8) | b4) & 0xFFF,
            }
        };
        mmio_w(0x5200 + u32::from(hash >> 5) * 4, 1 << (hash & 31));
        mmio_w(0x0100, 2 | (1 << 15) | (mo << 12) | (1 << 26));
        mmio_w(0x2810, 0);
        mmio_w(0x2818, 7);
        assert!(deliver_rx(&mframe, &t), "MO={mo}");
    }
    let mut miss = uni;
    miss[..6].copy_from_slice(&[9, 9, 9, 9, 9, 9]);
    mmio_w(0x0100, 2 | (1 << 26));
    assert!(!deliver_rx(&miss, &t));

    mmio_w(0x0100, 2 | (1 << 15) | (1 << 10) | (1 << 26));
    mmio_w(0x2810, 7);
    mmio_w(0x2818, 6);
    let t = g.translate();
    assert!(deliver_rx(&uni, &t));
    let wb = g.get(ring + 7 * 16, 16);
    assert_eq!(u32::from_le_bytes(wb[8..12].try_into().unwrap()), 0x03);
    assert_eq!(
        u16::from_le_bytes(wb[12..14].try_into().unwrap()),
        uni.len() as u16
    );
    assert_eq!(rdh(), 0);

    mmio_w(0x5008, 1 << 15);
    mmio_w(0x0100, 2 | (1 << 15) | (1 << 26));
    mmio_w(0x2810, 0);
    mmio_w(0x2818, 7);
    let t = g.translate();
    assert!(deliver_rx(&uni, &t));
    let wb = g.get(ring, 16);
    assert_eq!(u32::from_le_bytes(wb[8..12].try_into().unwrap()), 0x03);
    assert_eq!(
        u16::from_le_bytes(wb[12..14].try_into().unwrap()),
        uni.len() as u16
    );
    reset();
}

fn program_tx(ring: u64, n: u32) {
    mmio_w(0x3800, ring as u32);
    mmio_w(0x3804, (ring >> 32) as u32);
    mmio_w(0x3808, n * 16);
    mmio_w(0x3810, 0);
    mmio_w(0x0400, 2 | (1 << 3));
}

fn put_legacy(g: &mut Guest, ring: u64, i: u32, addr: u64, len: u16, cmd: u8, cso: u8, css: u8) {
    let mut d = [0u8; 16];
    d[0..8].copy_from_slice(&addr.to_le_bytes());
    d[8..10].copy_from_slice(&len.to_le_bytes());
    d[10] = cso;
    d[11] = cmd;
    d[14] = css;
    g.put(ring + u64::from(i) * 16, &d);
}

#[test]
fn tx_sg_psp_checksums_and_discard() {
    setup();
    bring_up();
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let ring = g.base + 0x1000;
    program_tx(ring, 8);
    let a = g.base + 0x2000;
    let b = g.base + 0x3000;
    g.put(a, &[0x11; 20]);
    g.put(b, &[0x22; 22]);
    put_legacy(&mut g, ring, 0, a, 20, 0x08, 0, 0);
    put_legacy(&mut g, ring, 1, b, 22, 0x09, 0, 0);
    assert!(mmio_w(0x3818, 2));
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    let frame = tx_capture();
    assert_eq!(frame.len(), 60);
    assert_eq!(&frame[..20], &[0x11; 20]);
    assert_eq!(&frame[20..42], &[0x22; 22]);
    assert_eq!(&frame[42..], &[0; 18]);
    assert_eq!(g.get(ring + 16 + 12, 1), vec![0x01]);
    assert_eq!(tdh(), 2);
    mmio_w(0x0400, 2);

    // IPv4 + TCP with context IXSM/TXSM, stale IP checksum bytes, odd payload.
    let mut pkt = vec![0u8; 14 + 20 + 20 + 5];
    pkt[12] = 0x08;
    pkt[13] = 0x00;
    pkt[14] = 0x45;
    pkt[16..18].copy_from_slice(&45u16.to_be_bytes());
    pkt[22] = 64;
    pkt[23] = 6;
    pkt[26..30].copy_from_slice(&[10, 0, 0, 1]);
    pkt[30..34].copy_from_slice(&[10, 0, 0, 2]);
    pkt[24] = 0xAA;
    pkt[25] = 0xBB;
    pkt[14 + 20 + 16] = 0;
    pkt[14 + 20 + 17] = 0;
    let tcp_seed = pseudo_sum(&pkt, 26, 30, 6, 25);
    pkt[50] = (tcp_seed >> 8) as u8;
    pkt[51] = tcp_seed as u8;
    let p = g.base + 0x5000;
    g.put(p, &pkt);
    let mut ctx = [0u8; 16];
    ctx[0] = 14;
    ctx[1] = 24;
    ctx[2..4].copy_from_slice(&33u16.to_le_bytes());
    ctx[4] = 34;
    ctx[5] = 50;
    ctx[8..12].copy_from_slice(&(0x2000_0000u32 | (1 << 1)).to_le_bytes());
    // DTYP context: use dext + dtyp 0 via cmd byte
    ctx[11] = 0x20 | 0x01 | 0x02; // DEXT | TUCMD.TCP | TUCMD.IP
    g.put(ring + 2 * 16, &ctx);
    let mut data = [0u8; 16];
    data[0..8].copy_from_slice(&p.to_le_bytes());
    let cmd_type = (pkt.len() as u32) | (1 << 29) | (1 << 24) | (1 << 27) | (1 << 20);
    data[8..12].copy_from_slice(&cmd_type.to_le_bytes());
    data[12..16].copy_from_slice(&(0x100u32 | 0x200).to_le_bytes());
    g.put(ring + 3 * 16, &data);
    mmio_w(0x3818, 4);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    let out = tx_capture();
    assert_ne!(&out[24..26], &[0xAA, 0xBB]);
    let ip_csum = u16::from_be_bytes([out[24], out[25]]);
    let mut ip = out[14..34].to_vec();
    ip[10] = 0;
    ip[11] = 0;
    assert_eq!(ip_csum, csum16(&ip, 0, 19));
    let mut tcp = out[34..].to_vec();
    tcp[16] = 0;
    tcp[17] = 0;
    let mut pseudo = Vec::new();
    pseudo.extend_from_slice(&out[26..34]);
    pseudo.extend_from_slice(&[0, 6]);
    pseudo.extend_from_slice(&(tcp.len() as u16).to_be_bytes());
    pseudo.extend_from_slice(&tcp);
    assert_eq!(
        u16::from_be_bytes([out[50], out[51]]),
        csum16(&pseudo, 0, pseudo.len() - 1)
    );

    // UDP ones-complement sum 0xFFFF stores 0xFFFF.
    let mut udp = vec![0u8; 14 + 20 + 8];
    udp[12] = 0x08;
    udp[14] = 0x45;
    udp[23] = 17;
    udp[16..18].copy_from_slice(&28u16.to_be_bytes());
    udp[26..30].copy_from_slice(&[10, 0, 0, 1]);
    udp[30..34].copy_from_slice(&[10, 0, 0, 2]);
    udp[34..36].copy_from_slice(&1u16.to_be_bytes());
    udp[36..38].copy_from_slice(&2u16.to_be_bytes());
    udp[38..40].copy_from_slice(&8u16.to_be_bytes());
    let mut port = 0u16;
    loop {
        udp[34..36].copy_from_slice(&port.to_be_bytes());
        udp[40] = 0;
        udp[41] = 0;
        let mut sum = Vec::new();
        sum.extend_from_slice(&udp[26..34]);
        sum.extend_from_slice(&[0, 17, 0, 8]);
        sum.extend_from_slice(&udp[34..42]);
        if fold_sum(&sum) == 0xFFFF {
            let seed = pseudo_sum(&udp, 26, 30, 17, 8);
            udp[40] = (seed >> 8) as u8;
            udp[41] = seed as u8;
            break;
        }
        port = port.wrapping_add(1);
        assert_ne!(port, 0, "no UDP port makes the checksum sum 0xFFFF");
    }
    let u = g.base + 0x6000;
    g.put(u, &udp);
    let mut ctx = [0u8; 16];
    ctx[4] = 34;
    ctx[5] = 40;
    ctx[11] = 0x20 | 0x02; // DEXT | IP, TCP clear
    g.put(ring + 4 * 16, &ctx);
    let mut data = [0u8; 16];
    data[0..8].copy_from_slice(&u.to_le_bytes());
    let cmd_type = (udp.len() as u32) | (1 << 29) | (1 << 24) | (1 << 27) | (1 << 20);
    data[8..12].copy_from_slice(&cmd_type.to_le_bytes());
    data[12..16].copy_from_slice(&0x200u32.to_le_bytes());
    g.put(ring + 5 * 16, &data);
    mmio_w(0x3818, 6);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    let out = tx_capture();
    let got = u16::from_be_bytes([out[40], out[41]]);
    assert_eq!(got, 0xFFFF);

    mmio_w(0x0400, 2);
    // Legacy IC with CSS at byte 14.
    let mut leg = vec![0u8; 40];
    for (i, b) in leg.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(3).wrapping_add(1);
    }
    leg[24] = 0;
    leg[25] = 0;
    let expect = csum16(&leg, 14, 39);
    let l = g.base + 0x7000;
    g.put(l, &leg);
    put_legacy(&mut g, ring, 6, l, 40, 0x0D, 24, 14);
    mmio_w(0x3818, 7);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    let sent = tx_capture();
    assert_eq!(sent.len(), 40);
    assert_eq!(u16::from_be_bytes([sent[24], sent[25]]), expect);

    // TCTL.EN clear: TDT does not advance TDH or transmit.
    mmio_w(0x0400, 0);
    let before = tdh();
    put_legacy(&mut g, ring, before, l, 40, 0x09, 0, 0);
    mmio_w(0x3818, before + 1);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    assert_eq!(tdh(), before);
    mmio_w(0x0400, 2);

    // slot_gen bump discards
    put_legacy(&mut g, ring, 7, l, 20, 0x09, 0, 0);
    g.put(ring + 7 * 16 + 12, &[0]);
    mmio_w(0x3818, 0);
    TEST_BUMP_GEN_DURING_TX.store(true, Ordering::Release);
    slot::set_on(0, true);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Discarded);
    assert_eq!(g.get(ring + 7 * 16 + 12, 1), vec![0]);

    // CTRL.RST during TX drops the stale completion and drains the recheck.
    slot::set_on(0, true);
    bring_up();
    program_tx(ring, 8);
    let stale = g.base + 0x7800;
    let fresh = g.base + 0x7900;
    g.put(stale, &[0xA1; 24]);
    g.put(fresh, &[0xB2; 28]);
    put_legacy(&mut g, ring, 0, stale, 24, 0x09, 0, 0);
    put_legacy(&mut g, ring, 1, fresh, 28, 0x09, 0, 0);
    g.put(ring + 12, &[0]);
    mmio_w(0x3818, 1);
    TEST_RESET_REARM_TDT.store(2, Ordering::Release);
    TEST_BUMP_RESET_DURING_TX.store(true, Ordering::Release);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    assert_eq!(g.get(ring + 12, 1), vec![0]);
    assert_eq!(tx_capture(), vec![0xB2; 28]);
    assert_eq!(tdh(), 2);
    reset();
}

fn fold_sum(buf: &[u8]) -> u16 {
    let mut sum = 0u32;
    let mut i = 0usize;
    while i + 1 < buf.len() {
        sum += u32::from(u16::from_be_bytes([buf[i], buf[i + 1]]));
        i += 2;
    }
    if i < buf.len() {
        sum += u32::from(buf[i]) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    sum as u16
}

fn pseudo_sum(pkt: &[u8], src: usize, dst: usize, proto: u8, len: u16) -> u16 {
    let mut p = Vec::new();
    p.extend_from_slice(&pkt[src..src + 4]);
    p.extend_from_slice(&pkt[dst..dst + 4]);
    p.push(0);
    p.push(proto);
    p.extend_from_slice(&len.to_be_bytes());
    fold_sum(&p)
}

#[test]
fn interrupts_msix_intx_and_bridge() {
    setup();
    bring_up();
    crate::devices::guest_irq::pic_io(0x20, false, 1, 0x11);
    crate::devices::guest_irq::pic_io(0x21, false, 1, 0x30);
    crate::devices::guest_irq::pic_io(0x21, false, 1, 0x04);
    crate::devices::guest_irq::pic_io(0x21, false, 1, 0x01);
    crate::devices::guest_irq::pic_io(0x21, false, 1, 0xDF);
    mmio_w(0x00D0, ICR_LSC);
    mmio_w(0x00C8, ICR_LSC);
    assert_ne!(
        crate::devices::guest_irq::pic_snap().master.irr & (1 << 5),
        0
    );
    let irq = crate::devices::guest_irq::pic_take_for_test();
    assert_eq!(irq, Some(0x35));
    assert_ne!(
        crate::devices::guest_irq::pic_snap().master.irr & (1 << 5),
        0,
        "level INTx stays asserted"
    );
    let _ = mmio_r(0x00C0);
    assert_eq!(
        crate::devices::guest_irq::pic_snap().master.irr & (1 << 5),
        0
    );
    mmio_w(0x00C8, ICR_LSC);
    mmio_w(0x00D8, ICR_LSC);
    assert_eq!(
        crate::devices::guest_irq::pic_snap().master.irr & (1 << 5),
        0
    );
    mmio_w(0x00D0, ICR_LSC);
    mmio_w(0x00C8, ICR_LSC);
    cfg_write(0x04, 2, 0x0406);
    assert_eq!(
        crate::devices::guest_irq::pic_snap().master.irr & (1 << 5),
        0
    );
    cfg_write(0x04, 2, 0x0006);

    mmio_w(0x00D0, ICR_RXQ0 | ICR_TXQ0 | ICR_OTHER);
    mmio_w(0x00C8, ICR_RXQ0 | ICR_TXQ0 | ICR_OTHER);
    let icr_bits = mmio_r(0x00C0);
    assert_ne!(icr_bits & (1 << 20), 0);
    assert_ne!(icr_bits & (1 << 22), 0);
    assert_ne!(icr_bits & (1 << 24), 0);
    assert_ne!(icr_bits & (1 << 31), 0);
    assert_eq!(mmio_r(0x00C0), 0);

    mmio_w(0x00D0, ICR_LSC);
    mmio_w(0x00C8, ICR_LSC);
    assert_ne!(
        crate::devices::guest_irq::pic_snap().master.irr & (1 << 5),
        0
    );
    mmio_w(0x0000, 1 << 26);
    assert_eq!(
        crate::devices::guest_irq::pic_snap().master.irr & (1 << 5),
        0
    );
    cfg_write(0x04, 2, 0x0006);
    mmio_w(0x0400, 2);

    let orig = mac0();
    let tmp = [0x02u8, 0x11, 0x22, 0x33, 0x44, 0x55];
    mmio_w(0x5400, u32::from_le_bytes([tmp[0], tmp[1], tmp[2], tmp[3]]));
    mmio_w(
        0x5404,
        u32::from(tmp[4]) | (u32::from(tmp[5]) << 8) | (1 << 31),
    );
    assert_eq!(mac0(), tmp);
    mmio_w(0x0000, 1 << 26);
    assert_eq!(mac0(), orig);
    assert_eq!(
        mmio_r(0x5400),
        u32::from_le_bytes([orig[0], orig[1], orig[2], orig[3]])
    );
    assert_eq!(
        mmio_r(0x5404) & 0xFFFF,
        u32::from(orig[4]) | (u32::from(orig[5]) << 8)
    );
    cfg_write(0x04, 2, 0x0006);

    let slot = slot::current();
    slot::set_vcpus(2);
    slot::set_vcpu_up(slot, 1, true);
    cfg_write(0x52, 2, 0x8000);
    mmio_write(bar3() + 16, 8, 0xFEE0_1000);
    mmio_write(bar3() + 24, 4, 0x41);
    mmio_write(bar3() + 28, 4, 0);
    mmio_write(bar3() + 32, 8, 0xFEE0_0000);
    mmio_write(bar3() + 40, 4, 0x42);
    mmio_write(bar3() + 44, 4, 0);
    mmio_w(0x00E4, (1 << 3) | 1 | ((1 << 11) | (2 << 8)));
    mmio_w(0x00DC, ICR_RXQ0 | ICR_TXQ0);
    mmio_w(0x00D0, ICR_RXQ0 | ICR_TXQ0 | ICR_RXT0 | ICR_TXDW);
    mmio_w(0x00C8, ICR_RXQ0 | ICR_RXT0);
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x41), "vCPU 0");
    assert!(slot::with_vcpu(slot, 1, || {
        crate::devices::lapic_virt::has_irr_vec(0x41)
    }));
    assert_eq!(icr() & ICR_RXQ0, 0);
    assert_eq!(icr() & ICR_RXT0, 0);
    mmio_w(0x00C8, ICR_TXQ0 | ICR_TXDW);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x42));
    assert_eq!(icr() & ICR_TXQ0, 0);
    assert_eq!(icr() & ICR_TXDW, 0);

    mmio_w(0x00DC, 0);
    mmio_w(0x00D0, ICR_RXQ0 | ICR_TXQ0 | ICR_LSC);
    mmio_w(0x00C8, ICR_RXQ0 | ICR_TXQ0);
    crate::devices::lapic_virt::reset();
    slot::with_vcpu(slot, 1, crate::devices::lapic_virt::reset);
    mmio_w(0x00D8, ICR_LSC);
    mmio_w(0x00C0, ICR_TXQ0);
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x42));
    assert!(!slot::with_vcpu(slot, 1, || {
        crate::devices::lapic_virt::has_irr_vec(0x41)
    }));

    crate::devices::lapic_virt::reset();
    mmio_write(bar3() + 28, 4, 1);
    mmio_w(0x00C8, ICR_RXQ0);
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x41));
    assert_eq!(pba() & 0x2, 0x2);
    mmio_write(bar3() + 24, 8, 0x41);
    assert!(slot::with_vcpu(slot, 1, || {
        crate::devices::lapic_virt::has_irr_vec(0x41)
    }));

    crate::devices::lapic_virt::reset();
    slot::with_vcpu(slot, 1, crate::devices::lapic_virt::reset);
    assert!(!slot::with_vcpu(slot, 1, || {
        crate::devices::lapic_virt::has_irr_vec(0x41)
    }));
    let _ = mmio_r(0x00C0);
    mmio_write(bar3() + 16, 8, 0x0001_0000_FEE0_0000);
    mmio_w(0x00C8, ICR_RXQ0);
    assert!(!slot::with_vcpu(slot, 1, || {
        crate::devices::lapic_virt::has_irr_vec(0x41)
    }));

    slot::set_on(0, true);
    let macs = crate::devices::guest_virtio_net::active_guest_macs();
    assert!(macs[0].is_some());
    crate::mgmt::guest_pause::request_pause(0, true).unwrap();
    let macs = crate::devices::guest_virtio_net::active_guest_macs();
    assert!(macs[0].is_none());
    crate::mgmt::guest_pause::request_resume(0, true).unwrap();

    let mut g = Guest::new(0x2_0000_0000, 0x10000);
    let ring = g.base + 0x1000;
    let buf = g.base + 0x4000;
    program_rx(&mut g, ring, buf, 8);
    let mac = mac0();
    let mut uni = [0u8; 32];
    uni[..6].copy_from_slice(&mac);
    crate::devices::guest_virtio_net::stage_push_for_test(0, &uni);
    {
        let t = g.translate();
        crate::devices::guest_virtio_net::drain_staged_for_test(&t);
    }
    assert_eq!(g.get(buf, 6), mac);
    reset_runtime();
    enable();
    crate::devices::guest_virtio_net::stage_push_for_test(0, &uni);
    reset_runtime();
    enable();
    cfg_write(0x04, 2, 0x0006);
    g.put(buf, &[0u8; 32]);
    program_rx(&mut g, ring, buf, 8);
    {
        let t = g.translate();
        crate::devices::guest_virtio_net::drain_staged_for_test(&t);
    }
    assert_eq!(g.get(buf, 1), vec![0]);

    slot::set_vcpu_up(slot, 1, false);
    slot::set_vcpus(1);
    reset();
}

#[test]
fn b13d16_msix_sse_enable_flush_other_and_phy() {
    setup();
    bring_up();
    cfg_write(0x52, 2, 0x8000);

    let mut entry = 0u128;
    entry |= 0xFEE0_0000;
    entry |= u128::from(0x41u32) << 64;
    entry |= 1u128 << 96;
    assert!(!mmio_write_sse(bar3(), 16, entry));
    let masked = mmio_read_sse(bar3(), 16);
    assert_eq!(masked as u64, 0xFEE0_0000);
    assert_eq!((masked >> 64) as u32, 0x41);
    assert_eq!((masked >> 96) as u32 & 1, 1);
    mmio_w(0x00D0, ICR_LSC);
    mmio_w(0x00C8, ICR_LSC);
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x41));
    assert_eq!(pba() & 1, 1);
    entry &= !(1u128 << 96);
    assert!(!mmio_write_sse(bar3(), 16, entry));
    assert!(crate::devices::lapic_virt::has_irr_vec(0x41));
    assert_eq!(pba() & 1, 0);
    let got = mmio_read_sse(bar3(), 16);
    assert_eq!(got as u64, 0xFEE0_0000);
    assert_eq!((got >> 64) as u32, 0x41);
    assert_eq!((got >> 96) as u32 & 1, 0);

    crate::devices::lapic_virt::reset();
    cfg_write(0x52, 2, 0);
    mmio_write(bar3(), 8, 0xFEE0_0000);
    mmio_write(bar3() + 8, 4, 0x42);
    mmio_write(bar3() + 12, 1, 0);
    with_e1000e(|e| e.pba = 1);
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x42));
    cfg_write(0x52, 2, 0x8000);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x42));
    assert_eq!(pba() & 1, 0);

    crate::devices::lapic_virt::reset();
    mmio_write(bar3(), 8, 0xFEE0_0000);
    mmio_write(bar3() + 8, 4, 0x43);
    mmio_write(bar3() + 12, 1, 0);
    mmio_w(0x00E4, 0);
    mmio_w(0x00D0, 1 << 9);
    mmio_w(0x00C8, 1 << 9);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x43));

    mmio_w(0x20, (2 << 26) | (1 << 21) | (3 << 16));
    assert_eq!(mmio_r(0x20) & 0xFFFF, 0x0CB1);
    mmio_w(0x20, (1 << 26) | (1 << 21) | (22 << 16) | 0x00A5);
    mmio_w(0x20, (2 << 26) | (1 << 21) | (22 << 16));
    assert_eq!(mmio_r(0x20) & 0xFFFF, 0x00A5);
    mmio_w(0x20, (1 << 26) | (1 << 21) | (3 << 16) | 0x1111);
    mmio_w(0x20, (2 << 26) | (1 << 21) | (3 << 16));
    assert_eq!(mmio_r(0x20) & 0xFFFF, 0x0CB1);
    mmio_w(0x00, 1 << 31);
    mmio_w(0x20, (2 << 26) | (1 << 21) | (22 << 16));
    assert_eq!(mmio_r(0x20) & 0xFFFF, 0);
    mmio_w(0x20, (2 << 26) | (1 << 21) | (3 << 16));
    assert_eq!(mmio_r(0x20) & 0xFFFF, 0x0CB1);
    reset();
}

fn msix_vec(entry: u32, vec: u32) {
    let base = u64::from(entry) * 16;
    mmio_write(bar3() + base, 8, 0xFEE0_0000);
    mmio_write(bar3() + base + 8, 4, u64::from(vec));
    mmio_write(bar3() + base + 12, 1, 0);
}

#[test]
fn b13d16_pass2_ivar_eiame_ics_and_bar0() {
    setup();
    bring_up();
    cfg_write(0x52, 2, 0x8000);
    msix_vec(1, 0x51);
    msix_vec(2, 0x52);
    // RXQ1 IVAR bits 6:4 = 1, enable bit 7. TXQ1 bits 14:12 = 2, enable bit 15.
    mmio_w(0x00E4, (1 << 7) | (1 << 4) | (1 << 15) | (2 << 12));
    mmio_w(0x00D0, ICR_RXQ1 | ICR_TXQ1);
    mmio_w(0x00C8, ICR_RXQ1);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x51));
    crate::devices::lapic_virt::reset();
    mmio_w(0x00C8, ICR_TXQ1);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x52));

    crate::devices::lapic_virt::reset();
    let _ = mmio_r(0x00C0);
    msix_vec(0, 0x60);
    mmio_w(0x0018, CTRL_EXT_EIAME);
    mmio_w(0x00E0, ICR_OTHER | ICR_LSC);
    mmio_w(0x00DC, ICR_OTHER);
    mmio_w(0x00D0, ICR_OTHER | ICR_LSC);
    mmio_w(0x00C8, ICR_OTHER | ICR_LSC);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x60));
    assert_eq!(icr() & ICR_OTHER, 0);
    assert_ne!(icr() & ICR_LSC, 0);
    let seen = mmio_r(0x00C0);
    assert_ne!(seen & ICR_LSC, 0);
    assert_ne!(seen & ICR_OTHER, 0);
    crate::devices::lapic_virt::reset();
    mmio_w(0x00C8, ICR_OTHER | ICR_LSC);
    assert!(
        !crate::devices::lapic_virt::has_irr_vec(0x60),
        "EIAME masks IMS until ICR is read and IMS is restored"
    );
    mmio_w(0x00D0, ICR_OTHER | ICR_LSC);
    mmio_w(0x00C8, ICR_OTHER | ICR_LSC);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x60));

    let _ = mmio_r(0x00C0);
    mmio_w(0x00C8, ICR_INT_ASSERTED | ICR_LSC);
    assert_eq!(mmio_r(0x00C8) & ICR_INT_ASSERTED, 0);
    assert_ne!(mmio_r(0x00C8) & ICR_LSC, 0);

    mmio_w(0x00E8, 0x1111);
    mmio_w(0x00F8, 0x5555);
    assert_eq!(mmio_r(0x00E8), 0x1111);
    assert_eq!(mmio_r(0x00F8), 0x5555);
    mmio_w(0x0E00, 0x0E00_0001);
    mmio_w(0x5B00, 0x5B00_0002);
    mmio_w(0x5B64, 0x5B64_0003);
    mmio_w(0x3840, 0x3840_0004);
    mmio_w(0x3928, 0x3928_0005);
    mmio_w(0x3940, 0x3940_0006);
    assert_eq!(mmio_r(0x0E00), 0x0E00_0001);
    assert_eq!(mmio_r(0x5B00), 0x5B00_0002);
    assert_eq!(mmio_r(0x5B64), 0x5B64_0003);
    assert_eq!(mmio_r(0x3840), 0x3840_0004);
    assert_eq!(mmio_r(0x3928), 0x3928_0005);
    assert_eq!(mmio_r(0x3940), 0x3940_0006);
    mmio_w(0x5600, 0xFFFF_FFFF);
    mmio_w(0x57FC, 0x1234_5678);
    assert_eq!(mmio_r(0x5600), 0);
    assert_eq!(mmio_r(0x57FC), 0);
    reset();
}

fn put_ctx(
    g: &mut Guest,
    ring: u64,
    i: u32,
    ipcss: u8,
    ipcso: u8,
    ipcse: u16,
    tucss: u8,
    tucso: u8,
    tucmd: u8,
    hdrlen: u8,
    mss: u16,
) {
    let mut ctx = [0u8; 16];
    ctx[0] = ipcss;
    ctx[1] = ipcso;
    ctx[2..4].copy_from_slice(&ipcse.to_le_bytes());
    ctx[4] = tucss;
    ctx[5] = tucso;
    ctx[11] = tucmd;
    ctx[13] = hdrlen;
    ctx[14..16].copy_from_slice(&mss.to_le_bytes());
    g.put(ring + u64::from(i) * 16, &ctx);
}

fn put_adv(
    g: &mut Guest,
    ring: u64,
    i: u32,
    addr: u64,
    len: u32,
    eop: bool,
    tse: bool,
    popts: u32,
) {
    let mut data = [0u8; 16];
    data[0..8].copy_from_slice(&addr.to_le_bytes());
    let mut cmd_type = len | (1 << 29) | (1 << 20);
    if eop {
        cmd_type |= 1 << 24;
    }
    if tse {
        cmd_type |= 1 << 26;
    }
    data[8..12].copy_from_slice(&cmd_type.to_le_bytes());
    data[12..16].copy_from_slice(&popts.to_le_bytes());
    g.put(ring + u64::from(i) * 16, &data);
}

fn ipv4_csum_ok(frame: &[u8]) -> bool {
    if frame.len() < 34 {
        return false;
    }
    let mut ip = frame[14..34].to_vec();
    let got = u16::from_be_bytes([ip[10], ip[11]]);
    ip[10] = 0;
    ip[11] = 0;
    got == csum16(&ip, 0, 19)
}

fn tcp4_csum_ok(frame: &[u8]) -> bool {
    if frame.len() < 54 {
        return false;
    }
    let tcp_len = (frame.len() - 34) as u16;
    let mut tcp = frame[34..].to_vec();
    let got = u16::from_be_bytes([tcp[16], tcp[17]]);
    tcp[16] = 0;
    tcp[17] = 0;
    let mut pseudo = Vec::new();
    pseudo.extend_from_slice(&frame[26..34]);
    pseudo.extend_from_slice(&[0, 6]);
    pseudo.extend_from_slice(&tcp_len.to_be_bytes());
    pseudo.extend_from_slice(&tcp);
    got == csum16(&pseudo, 0, pseudo.len() - 1)
}

fn tcp6_csum_ok(frame: &[u8]) -> bool {
    if frame.len() < 74 {
        return false;
    }
    let tcp_len = (frame.len() - 54) as u16;
    let mut tcp = frame[54..].to_vec();
    let got = u16::from_be_bytes([tcp[16], tcp[17]]);
    tcp[16] = 0;
    tcp[17] = 0;
    let mut pseudo = Vec::new();
    pseudo.extend_from_slice(&frame[22..54]);
    pseudo.extend_from_slice(&(u32::from(tcp_len)).to_be_bytes());
    pseudo.extend_from_slice(&[0, 0, 0, 6]);
    pseudo.extend_from_slice(&tcp);
    got == csum16(&pseudo, 0, pseudo.len() - 1)
}

#[test]
fn b13d18_multi_desc_popts_latches_from_first_descriptor() {
    setup();
    bring_up();
    tx_capture_reset();
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let ring = g.base + 0x1000;
    program_tx(ring, 8);
    let mut pkt = vec![0u8; 14 + 20 + 20 + 8];
    pkt[12] = 0x08;
    pkt[14] = 0x45;
    pkt[16..18].copy_from_slice(&((20 + 20 + 8) as u16).to_be_bytes());
    pkt[22] = 64;
    pkt[23] = 6;
    pkt[26..30].copy_from_slice(&[10, 0, 0, 1]);
    pkt[30..34].copy_from_slice(&[10, 0, 0, 2]);
    pkt[24] = 0xAA;
    pkt[25] = 0xBB;
    let tcp_seed = pseudo_sum(&pkt, 26, 30, 6, 28);
    pkt[50] = (tcp_seed >> 8) as u8;
    pkt[51] = tcp_seed as u8;
    let a = g.base + 0x2000;
    let b = g.base + 0x3000;
    g.put(a, &pkt[..30]);
    g.put(b, &pkt[30..]);
    put_ctx(
        &mut g,
        ring,
        0,
        14,
        24,
        33,
        34,
        50,
        0x20 | 0x01 | 0x02,
        54,
        0,
    );
    put_adv(&mut g, ring, 1, a, 30, false, false, 0x100 | 0x200);
    put_adv(&mut g, ring, 2, b, (pkt.len() - 30) as u32, true, false, 0);
    mmio_w(0x3818, 3);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    let out = tx_capture();
    assert_eq!(out.len(), pkt.len());
    assert!(ipv4_csum_ok(&out));
    assert!(tcp4_csum_ok(&out));
    reset();
}

#[test]
fn b13d18_nontso_ixsm_ipcse_zero_uses_ihl() {
    setup();
    bring_up();
    tx_capture_reset();
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let ring = g.base + 0x1000;
    program_tx(ring, 8);
    let mut pkt = vec![0u8; 14 + 20 + 20 + 8];
    pkt[12] = 0x08;
    pkt[14] = 0x45;
    pkt[16..18].copy_from_slice(&((20 + 20 + 8) as u16).to_be_bytes());
    pkt[22] = 64;
    pkt[23] = 6;
    pkt[26..30].copy_from_slice(&[10, 0, 0, 1]);
    pkt[30..34].copy_from_slice(&[10, 0, 0, 2]);
    pkt[24] = 0xAA;
    pkt[25] = 0xBB;
    let tcp_seed = pseudo_sum(&pkt, 26, 30, 6, 28);
    pkt[50] = (tcp_seed >> 8) as u8;
    pkt[51] = tcp_seed as u8;
    let p = g.base + 0x5000;
    g.put(p, &pkt);
    put_ctx(
        &mut g,
        ring,
        0,
        14,
        24,
        0,
        34,
        50,
        0x20 | 0x01 | 0x02,
        54,
        0,
    );
    put_adv(&mut g, ring, 1, p, pkt.len() as u32, true, false, 0x100);
    mmio_w(0x3818, 2);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    let out = tx_capture();
    assert_eq!(out.len(), pkt.len());
    assert_ne!(&out[24..26], &[0xAA, 0xBB]);
    assert!(ipv4_csum_ok(&out), "non-TSO ixsm IPCSE=0");
    reset();
}

#[test]
fn b13d18_ipv4_tso_splits_3000_byte_payload() {
    setup();
    bring_up();
    tx_capture_reset();
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let ring = g.base + 0x1000;
    program_tx(ring, 8);
    let payload = 3000usize;
    let mut pkt = vec![0u8; 54 + payload];
    pkt[12] = 0x08;
    pkt[14] = 0x45;
    pkt[16..18].copy_from_slice(&((20 + 20 + payload) as u16).to_be_bytes());
    pkt[18..20].copy_from_slice(&0x1111u16.to_be_bytes());
    pkt[22] = 64;
    pkt[23] = 6;
    pkt[26..30].copy_from_slice(&[10, 0, 0, 1]);
    pkt[30..34].copy_from_slice(&[10, 0, 0, 2]);
    pkt[34..36].copy_from_slice(&1234u16.to_be_bytes());
    pkt[36..38].copy_from_slice(&80u16.to_be_bytes());
    pkt[38..42].copy_from_slice(&0x1000_0000u32.to_be_bytes());
    pkt[46] = 0x50;
    pkt[47] = 0x01 | 0x08 | 0x80; // FIN | PSH | CWR
    for i in 0..payload {
        pkt[54 + i] = (i as u8).wrapping_mul(3);
    }
    let a = g.base + 0x4000;
    let b = g.base + 0x8000;
    g.put(a, &pkt[..1000]);
    g.put(b, &pkt[1000..]);
    put_ctx(
        &mut g,
        ring,
        0,
        14,
        24,
        33,
        34,
        50,
        0x20 | 0x01 | 0x02 | 0x04,
        54,
        1460,
    );
    put_adv(&mut g, ring, 1, a, 1000, false, true, 0);
    put_adv(&mut g, ring, 2, b, (pkt.len() - 1000) as u32, true, true, 0);
    mmio_w(0x3818, 3);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    let frames = tx_captures();
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0].len(), 1514);
    assert_eq!(frames[1].len(), 1514);
    assert_eq!(frames[2].len(), 134);
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(
            u16::from_be_bytes([frame[18], frame[19]]),
            0x1111u16.wrapping_add(i as u16)
        );
        assert_eq!(
            u16::from_be_bytes([frame[16], frame[17]]),
            (frame.len() - 14) as u16
        );
        assert!(ipv4_csum_ok(frame), "ipv4 csum seg {i}");
        assert_eq!(
            u32::from_be_bytes(frame[38..42].try_into().unwrap()),
            0x1000_0000u32.wrapping_add((i as u32) * 1460)
        );
        let flags = frame[47];
        if i + 1 == frames.len() {
            assert_eq!(flags & 0x01, 0x01);
            assert_eq!(flags & 0x08, 0x08);
        } else {
            assert_eq!(flags & 0x01, 0);
            assert_eq!(flags & 0x08, 0);
        }
        if i == 0 {
            assert_eq!(flags & 0x80, 0x80);
        } else {
            assert_eq!(flags & 0x80, 0);
        }
        assert!(tcp4_csum_ok(frame), "tcp csum seg {i}");
    }

    // IPCSE == 0 must still checksum only the IPv4 header, not the payload.
    tx_capture_reset();
    program_tx(ring, 8);
    g.put(a, &pkt[..1000]);
    g.put(b, &pkt[1000..]);
    put_ctx(
        &mut g,
        ring,
        0,
        14,
        24,
        0,
        34,
        50,
        0x20 | 0x01 | 0x02 | 0x04,
        54,
        1460,
    );
    put_adv(&mut g, ring, 1, a, 1000, false, true, 0);
    put_adv(&mut g, ring, 2, b, (pkt.len() - 1000) as u32, true, true, 0);
    mmio_w(0x3818, 3);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    let frames = tx_captures();
    assert_eq!(frames.len(), 3);
    for (i, frame) in frames.iter().enumerate() {
        assert!(ipv4_csum_ok(frame), "ipv4 csum IPCSE=0 seg {i}");
    }
    reset();
}

#[test]
fn b13d18_ipv6_tso_splits_3000_byte_payload() {
    setup();
    bring_up();
    tx_capture_reset();
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let ring = g.base + 0x1000;
    program_tx(ring, 8);
    let payload = 3000usize;
    let mut pkt = vec![0u8; 74 + payload];
    pkt[12] = 0x86;
    pkt[13] = 0xDD;
    pkt[14] = 0x60;
    pkt[18..20].copy_from_slice(&((20 + payload) as u16).to_be_bytes());
    pkt[20] = 6;
    pkt[21] = 64;
    pkt[22] = 0x20;
    pkt[37] = 1;
    pkt[38] = 0x20;
    pkt[53] = 2;
    pkt[54..56].copy_from_slice(&1234u16.to_be_bytes());
    pkt[56..58].copy_from_slice(&80u16.to_be_bytes());
    pkt[58..62].copy_from_slice(&0x2000_0000u32.to_be_bytes());
    pkt[66] = 0x50;
    pkt[67] = 0x01 | 0x08 | 0x80;
    for i in 0..payload {
        pkt[74 + i] = (i as u8).wrapping_add(7);
    }
    let a = g.base + 0x4000;
    g.put(a, &pkt);
    put_ctx(
        &mut g,
        ring,
        0,
        14,
        0,
        0,
        54,
        70,
        0x20 | 0x01 | 0x04,
        74,
        1440,
    );
    put_adv(&mut g, ring, 1, a, pkt.len() as u32, true, true, 0);
    mmio_w(0x3818, 2);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    let frames = tx_captures();
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0].len(), 1514);
    assert_eq!(frames[1].len(), 1514);
    assert_eq!(frames[2].len(), 194);
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(
            u16::from_be_bytes([frame[18], frame[19]]),
            (frame.len() - 54) as u16
        );
        assert_eq!(
            u32::from_be_bytes(frame[58..62].try_into().unwrap()),
            0x2000_0000u32.wrapping_add((i as u32) * 1440)
        );
        let flags = frame[67];
        if i + 1 == frames.len() {
            assert_eq!(flags & 0x01, 0x01);
            assert_eq!(flags & 0x08, 0x08);
        } else {
            assert_eq!(flags & 0x01, 0);
            assert_eq!(flags & 0x08, 0);
        }
        if i == 0 {
            assert_eq!(flags & 0x80, 0x80);
        } else {
            assert_eq!(flags & 0x80, 0);
        }
        assert!(tcp6_csum_ok(frame), "tcp6 csum seg {i}");
    }
    reset();
}

#[test]
fn b13d18_icr_other_w1c_and_eiame_queue_clear() {
    setup();
    bring_up();
    note_carrier_change();
    apply_carrier_dirty();
    let seen = mmio_r(0x00C0);
    assert_ne!(seen & ICR_LSC, 0);
    assert_ne!(seen & ICR_OTHER, 0);
    note_carrier_change();
    apply_carrier_dirty();
    mmio_w(0x00C0, ICR_LSC);
    assert_eq!(mmio_r(0x00C8) & ICR_OTHER, 0);
    assert_eq!(mmio_r(0x00C8) & ICR_LSC, 0);

    cfg_write(0x52, 2, 0x8000);
    msix_vec(0, 0x60);
    mmio_w(0x0018, CTRL_EXT_EIAME);
    mmio_w(0x00E0, ICR_RXQ0 | ICR_TXQ0);
    mmio_w(0x00DC, ICR_RXQ0 | ICR_TXQ0);
    mmio_w(0x00D0, ICR_RXQ0 | ICR_RXT0 | ICR_TXQ0 | ICR_TXDW | ICR_LSC);
    mmio_w(0x00C8, ICR_LSC);
    mmio_w(0x00C8, ICR_RXQ0 | ICR_RXT0);
    assert_eq!(icr() & ICR_RXT0, 0);
    assert_eq!(mmio_r(0x00D0) & ICR_RXQ0, 0);
    assert_ne!(mmio_r(0x00D0) & ICR_TXQ0, 0);
    mmio_w(0x00D0, ICR_RXQ0 | ICR_RXT0 | ICR_TXQ0 | ICR_TXDW | ICR_LSC);
    mmio_w(0x00C8, ICR_TXQ0 | ICR_TXDW);
    assert_eq!(icr() & ICR_TXDW, 0);
    assert_ne!(icr() & ICR_LSC, 0);
    assert_eq!(mmio_r(0x00D0) & ICR_TXQ0, 0);
    assert_ne!(mmio_r(0x00D0) & ICR_RXQ0, 0);
    reset();
}

fn mdic_read(reg: u32) -> u16 {
    mmio_w(0x20, (2 << 26) | (1 << 21) | (reg << 16));
    (mmio_r(0x20) & 0xFFFF) as u16
}

#[test]
fn b13d20_eiame_rx_preserves_tx_and_other_ims() {
    setup();
    bring_up();
    cfg_write(0x52, 2, 0x8000);
    msix_vec(0, 0x60);
    msix_vec(1, 0x61);
    mmio_w(0x00E4, (1 << 3) | (1 << 11) | (1 << 8));
    mmio_w(0x0018, CTRL_EXT_EIAME);
    mmio_w(0x00E0, 0xFFFF_FFFF);
    mmio_w(0x00DC, ICR_RXQ0 | ICR_TXQ0 | ICR_OTHER);
    mmio_w(0x00D0, ICR_RXQ0 | ICR_TXQ0 | ICR_OTHER);
    let _ = mmio_r(0x00C0);

    mmio_w(0x00C8, ICR_RXQ0);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x60));
    assert_eq!(mmio_r(0x00D0) & ICR_RXQ0, 0);
    assert_ne!(mmio_r(0x00D0) & ICR_TXQ0, 0);
    assert_ne!(mmio_r(0x00D0) & ICR_OTHER, 0);
    crate::devices::lapic_virt::reset();
    mmio_w(0x00C8, ICR_TXQ0);
    assert!(
        crate::devices::lapic_virt::has_irr_vec(0x61),
        "TXQ0 stays deliverable after RXQ0 EIAME mask"
    );
    assert_eq!(mmio_r(0x00D0) & ICR_TXQ0, 0);
    assert_ne!(mmio_r(0x00D0) & ICR_OTHER, 0);

    mmio_w(0x00D0, ICR_RXQ0 | ICR_TXQ0 | ICR_OTHER);
    crate::devices::lapic_virt::reset();
    mmio_w(0x00C8, ICR_TXQ0);
    assert_eq!(mmio_r(0x00D0) & ICR_TXQ0, 0);
    assert_ne!(mmio_r(0x00D0) & ICR_RXQ0, 0);
    assert_ne!(mmio_r(0x00D0) & ICR_OTHER, 0);
    crate::devices::lapic_virt::reset();
    mmio_w(0x00C8, ICR_RXQ0);
    assert!(
        crate::devices::lapic_virt::has_irr_vec(0x60),
        "RXQ0 stays deliverable after TXQ0 EIAME mask"
    );

    mmio_w(0x00D0, ICR_RXQ0 | ICR_TXQ0 | ICR_OTHER | ICR_LSC);
    let _ = mmio_r(0x00C0);
    mmio_w(0x00C8, ICR_OTHER | ICR_LSC);
    assert_eq!(mmio_r(0x00D0) & ICR_OTHER, 0);
    assert_eq!(mmio_r(0x00D0) & ICR_LSC, 0);
    assert_ne!(mmio_r(0x00D0) & ICR_RXQ0, 0);
    assert_ne!(mmio_r(0x00D0) & ICR_TXQ0, 0);
    reset();
}

#[test]
fn b13d20_rx_pads_short_peer_frame_to_60() {
    setup();
    bring_up();
    let mut g = Guest::new(0x1_0000_0000, 0x20000);
    let ring = g.base + 0x1000;
    let buf = g.base + 0x4000;
    program_rx(&mut g, ring, buf, 8);
    let mac = mac0();
    let mut arp = [0u8; 42];
    arp[..6].copy_from_slice(&mac);
    arp[6..12].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
    arp[12] = 0x08;
    arp[13] = 0x06;
    {
        let t = g.translate();
        assert!(deliver_rx(&arp, &t));
    }
    assert_eq!(g.get(buf, 42), arp);
    assert_eq!(g.get(buf + 42, 18), vec![0u8; 18]);
    assert_eq!(g.get(ring + 8, 2), 60u16.to_le_bytes());

    mmio_w(0x0100, 2 | (1 << 15) | (1 << 4));
    mmio_w(0x2810, 0);
    mmio_w(0x2818, 7);
    g.put(buf, &[0u8; 64]);
    {
        let t = g.translate();
        assert!(deliver_rx(&arp, &t));
    }
    assert_eq!(g.get(buf, 42), arp);
    assert_eq!(g.get(buf + 42, 22), vec![0u8; 22]);
    assert_eq!(g.get(ring + 8, 2), 64u16.to_le_bytes());
    reset();
}

#[test]
fn b13d20_phy_reg6_lp_an_able() {
    setup();
    crate::mgmt::host_link::reset_for_test();
    bring_up();
    assert!(crate::mgmt::host_link::guest_carrier());
    mmio_w(0x00, 1 << 31);
    assert_eq!(mdic_read(6), 0x0005);

    let _ = crate::mgmt::host_link::observe(
        1,
        [0; 6],
        crate::mgmt::host_link::LinkSample {
            up: false,
            mbps: 0,
            full_duplex: false,
            bmsr: 0x7949,
            driven: true,
        },
    );
    assert!(!crate::mgmt::host_link::guest_carrier());
    note_carrier_change();
    apply_carrier_dirty();
    assert_eq!(mdic_read(6), 0x0004);
    mmio_w(0x00, 1 << 31);
    assert_eq!(mdic_read(6), 0x0004);

    crate::mgmt::host_link::reset_for_test();
    reset();
}

#[test]
fn b13d20_tx_drain_over_64_and_tdwbal_writeback() {
    setup();
    bring_up();
    tx_capture_reset();
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let ring = g.base + 0x1000;
    let payload = g.base + 0x4000;
    let wb = g.base + 0x8000;
    program_tx(ring, 128);
    g.put(payload, &[0x5A; 60]);
    for i in 0..80u32 {
        put_legacy(&mut g, ring, i, payload, 60, 0x09, 0, 0);
    }
    mmio_w(0x3838, (wb as u32) | 1);
    mmio_w(0x383C, (wb >> 32) as u32);
    assert!(mmio_w(0x3818, 80));
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    assert_eq!(tdh(), 80);
    assert_eq!(g.get(wb, 4), 80u32.to_le_bytes());
    reset();

    setup();
    bring_up();
    tx_capture_reset();
    let mut g0 = Guest::new(0, 0x40000);
    let ring0 = 0x1000u64;
    let payload0 = 0x4000u64;
    program_tx(ring0, 8);
    g0.put(payload0, &[0x5A; 60]);
    put_legacy(&mut g0, ring0, 0, payload0, 60, 0x09, 0, 0);
    g0.put(0, &0xA5A5_A5A5u32.to_le_bytes());
    mmio_w(0x3838, 1);
    mmio_w(0x383C, 0);
    assert!(mmio_w(0x3818, 1));
    let t0 = g0.translate();
    assert_eq!(drain_tx(t0), DrainOutcome::Done);
    assert_eq!(tdh(), 1);
    assert_eq!(g0.get(0, 4), 0xA5A5_A5A5u32.to_le_bytes());

    let src = include_str!("guest_e1000e.rs");
    let eop = src
        .rfind("(eval_irq(e), e.txq[q].tdh, e.txq[q].tdwbal, e.txq[q].tdwbah)")
        .expect("eop snap");
    let eop_body = &src[eop..eop + 180];
    let wb_at = eop_body.find("tdwba_writeback").expect("eop writeback");
    let irq_at = eop_body.find("apply_irq(irq)").expect("eop irq");
    assert!(wb_at < irq_at, "TDH write-back lands before TX MSI-X");
    reset();
}

fn tso_ipv4_3000(g: &mut Guest, ring: u64) {
    let payload = 3000usize;
    let mut pkt = vec![0u8; 54 + payload];
    pkt[12] = 0x08;
    pkt[14] = 0x45;
    pkt[16..18].copy_from_slice(&((20 + 20 + payload) as u16).to_be_bytes());
    pkt[18..20].copy_from_slice(&0x1111u16.to_be_bytes());
    pkt[22] = 64;
    pkt[23] = 6;
    pkt[26..30].copy_from_slice(&[10, 0, 0, 1]);
    pkt[30..34].copy_from_slice(&[10, 0, 0, 2]);
    pkt[34..36].copy_from_slice(&1234u16.to_be_bytes());
    pkt[36..38].copy_from_slice(&80u16.to_be_bytes());
    pkt[38..42].copy_from_slice(&0x1000_0000u32.to_be_bytes());
    pkt[46] = 0x50;
    pkt[47] = 0x01 | 0x08 | 0x80;
    for i in 0..payload {
        pkt[54 + i] = (i as u8).wrapping_mul(3);
    }
    let a = g.base + 0x4000;
    let b = g.base + 0x8000;
    g.put(a, &pkt[..1000]);
    g.put(b, &pkt[1000..]);
    put_ctx(
        g,
        ring,
        0,
        14,
        24,
        33,
        34,
        50,
        0x20 | 0x01 | 0x02 | 0x04,
        54,
        1460,
    );
    put_adv(g, ring, 1, a, 1000, false, true, 0);
    put_adv(g, ring, 2, b, (pkt.len() - 1000) as u32, true, true, 0);
}

#[test]
fn b13d18_tso_tx_hold_retries_then_sends() {
    setup();
    bring_up();
    tx_capture_reset();
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let ring = g.base + 0x1000;
    program_tx(ring, 8);
    tso_ipv4_3000(&mut g, ring);
    TEST_TX_HOLD_REM.store(2, Ordering::Release);
    mmio_w(0x3818, 3);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    let frames = tx_captures();
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0].len(), 1514);
    assert_eq!(frames[1].len(), 1514);
    assert_eq!(frames[2].len(), 134);
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(
            u32::from_be_bytes(frame[38..42].try_into().unwrap()),
            0x1000_0000u32.wrapping_add((i as u32) * 1460)
        );
        assert!(ipv4_csum_ok(frame), "retry ipv4 csum seg {i}");
        assert!(tcp4_csum_ok(frame), "retry tcp csum seg {i}");
    }
    let (tx, segs, held, _, _, _) = stats_snapshot();
    assert_eq!(tx, 3);
    assert_eq!(segs, 3);
    assert_eq!(held, 0);
    reset();
}

#[test]
fn b13d18_tso_tx_hold_once_recovers() {
    setup();
    bring_up();
    tx_capture_reset();
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let ring = g.base + 0x1000;
    program_tx(ring, 8);
    tso_ipv4_3000(&mut g, ring);
    TEST_TX_HOLD_ONCE.store(true, Ordering::Release);
    mmio_w(0x3818, 3);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    let frames = tx_captures();
    assert_eq!(frames.len(), 3);
    let (_, _, held, _, _, _) = stats_snapshot();
    assert_eq!(held, 0);
    reset();
}

#[test]
fn b13d18_tso_tx_hold_permanent_bails_out() {
    setup();
    bring_up();
    tx_capture_reset();
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let ring = g.base + 0x1000;
    program_tx(ring, 8);
    tso_ipv4_3000(&mut g, ring);
    TEST_TX_HOLD_REM.store(10_000, Ordering::Release);
    mmio_w(0x3818, 3);
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    assert!(tx_captures().is_empty());
    let (tx, segs, held, _, _, _) = stats_snapshot();
    assert_eq!(tx, 0);
    assert_eq!(segs, 3);
    assert_eq!(held, 3);
    reset();
}

fn program_txq1(ring: u64, n: u32) {
    mmio_w(0x3900, ring as u32);
    mmio_w(0x3904, (ring >> 32) as u32);
    mmio_w(0x3908, n * 16);
    mmio_w(0x3910, 0);
    mmio_w(0x0400, 2 | (1 << 3));
}

fn program_rxq1(g: &mut Guest, ring: u64, buf: u64, n: u32) {
    for i in 0..n {
        g.put(
            ring + u64::from(i) * 16,
            &(buf + u64::from(i) * 2048).to_le_bytes(),
        );
    }
    mmio_w(0x2900, ring as u32);
    mmio_w(0x2904, (ring >> 32) as u32);
    mmio_w(0x2908, n * 16);
    mmio_w(0x2910, 0);
    mmio_w(0x2918, n - 1);
    mmio_w(0x0100, 2 | (1 << 15) | (1 << 4) | (1 << 26));
}

#[test]
fn b13d21_txq1_drains_fires_txq1_msix_and_writes_back_tdwbal1() {
    setup();
    bring_up();
    tx_capture_reset();
    cfg_write(0x52, 2, 0x8000);
    msix_vec(1, 0x51);
    msix_vec(2, 0x52);
    // TXQ0 IVAR bits 10:8 = 1, enable bit 11. TXQ1 bits 14:12 = 2, enable bit 15.
    mmio_w(0x00E4, (1 << 11) | (1 << 8) | (1 << 15) | (2 << 12));
    mmio_w(0x00D0, ICR_TXQ0 | ICR_TXQ1 | ICR_TXDW);

    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let ring0 = g.base + 0x1000;
    let ring1 = g.base + 0x2000;
    let a0 = g.base + 0x4000;
    let a1 = g.base + 0x5000;
    let b1 = g.base + 0x6000;
    let wb1 = g.base + 0x8000;
    program_tx(ring0, 8);
    program_txq1(ring1, 8);
    g.put(a0, &[0xA0; 30]);
    g.put(a1, &[0xB1; 20]);
    g.put(b1, &[0xC2; 22]);
    // Partial TXQ0 assembly must not leak into TXQ1.
    put_legacy(&mut g, ring0, 0, a0, 30, 0x08, 0, 0);
    put_legacy(&mut g, ring1, 0, a1, 20, 0x08, 0, 0);
    put_legacy(&mut g, ring1, 1, b1, 22, 0x09, 0, 0);
    mmio_w(0x3938, (wb1 as u32) | 1);
    mmio_w(0x393C, (wb1 >> 32) as u32);
    assert!(mmio_w(0x3818, 1));
    assert!(mmio_w(0x3918, 2));
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    assert_eq!(tdh(), 1);
    assert_eq!(mmio_r(0x3910), 2);
    let frame = tx_capture();
    assert_eq!(frame.len(), 60);
    assert_eq!(&frame[..20], &[0xB1; 20]);
    assert_eq!(&frame[20..42], &[0xC2; 22]);
    assert_eq!(&frame[42..], &[0; 18]);
    assert_eq!(g.get(ring1 + 16 + 12, 1), vec![0x01]);
    assert_eq!(g.get(wb1, 4), 2u32.to_le_bytes());
    assert!(crate::devices::lapic_virt::has_irr_vec(0x52));
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x51));
    assert_ne!(icr() & (ICR_TXDW | ICR_TXQ1), 0);
    assert_eq!(icr() & ICR_TXQ0, 0);

    crate::devices::lapic_virt::reset();
    tx_capture_reset();
    put_legacy(&mut g, ring0, 1, a0, 30, 0x09, 0, 0);
    assert!(mmio_w(0x3818, 2));
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    assert_eq!(tdh(), 2);
    let frame0 = tx_capture();
    assert_eq!(frame0.len(), 60);
    assert_eq!(&frame0[..], &[0xA0; 60]);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x51));
    assert_ne!(icr() & ICR_TXQ0, 0);

    // TDWBAL1 enable with GPA 0 must not write guest address 0.
    let mut g0 = Guest::new(0, 0x40000);
    let ring1z = 0x2000u64;
    let payload = 0x5000u64;
    program_txq1(ring1z, 8);
    g0.put(payload, &[0x5A; 60]);
    put_legacy(&mut g0, ring1z, 0, payload, 60, 0x09, 0, 0);
    g0.put(0, &0xA5A5_A5A5u32.to_le_bytes());
    mmio_w(0x3938, 1);
    mmio_w(0x393C, 0);
    mmio_w(0x3910, 0);
    assert!(mmio_w(0x3918, 1));
    let t0 = g0.translate();
    assert_eq!(drain_tx(t0), DrainOutcome::Done);
    assert_eq!(mmio_r(0x3910), 1);
    assert_eq!(g0.get(0, 4), 0xA5A5_A5A5u32.to_le_bytes());

    let src = include_str!("guest_e1000e.rs");
    let eop = src
        .rfind("(eval_irq(e), e.txq[q].tdh, e.txq[q].tdwbal, e.txq[q].tdwbah)")
        .expect("eop snap");
    let eop_body = &src[eop..eop + 180];
    let wb_at = eop_body.find("tdwba_writeback").expect("eop writeback");
    let irq_at = eop_body.find("apply_irq(irq)").expect("eop irq");
    assert!(wb_at < irq_at, "TDH write-back lands before TX MSI-X");
    reset();
}

#[test]
fn b13d21_rxq1_and_rss_regs_rw_and_fallback_delivery() {
    setup();
    bring_up();
    mmio_w(0x2900, 0x1111_0000);
    mmio_w(0x2904, 0x1);
    mmio_w(0x2908, 0x8F);
    mmio_w(0x2910, 3);
    mmio_w(0x2918, 7);
    mmio_w(0x2920, 0x20);
    mmio_w(0x2928, 0x0200_0000);
    mmio_w(0x292C, 0x10);
    assert_eq!(mmio_r(0x2900), 0x1111_0000);
    assert_eq!(mmio_r(0x2904), 0x1);
    assert_eq!(mmio_r(0x2908), 0x80);
    assert_eq!(mmio_r(0x2910), 3);
    assert_eq!(mmio_r(0x2918), 7);
    assert_eq!(mmio_r(0x2920), 0x20);
    assert_eq!(mmio_r(0x2928), 0x0200_0000);
    assert_eq!(mmio_r(0x292C), 0x10);
    mmio_w(0x3908, 0x9F);
    assert_eq!(mmio_r(0x3908), 0x80);
    mmio_w(0x5818, 0x3);
    mmio_w(0x5C00, 0x0101_0101);
    mmio_w(0x5C7C, 0x0202_0202);
    mmio_w(0x5C80, 0x1111_1111);
    mmio_w(0x5CA4, 0x2222_2222);
    assert_eq!(mmio_r(0x5818), 0x3);
    assert_eq!(mmio_r(0x5C00), 0x0101_0101);
    assert_eq!(mmio_r(0x5C7C), 0x0202_0202);
    assert_eq!(mmio_r(0x5C80), 0x1111_1111);
    assert_eq!(mmio_r(0x5CA4), 0x2222_2222);

    mmio_w(0x0000, 1 << 26);
    assert_eq!(mmio_r(0x2900), 0);
    assert_eq!(mmio_r(0x2908), 0);
    assert_eq!(mmio_r(0x2910), 0);
    assert_eq!(mmio_r(0x3900), 0);
    assert_eq!(mmio_r(0x3908), 0);
    assert_eq!(mmio_r(0x5818), 0);
    assert_eq!(mmio_r(0x5C00), 0);
    assert_eq!(mmio_r(0x5C7C), 0);
    assert_eq!(mmio_r(0x5C80), 0);
    assert_eq!(mmio_r(0x5CA4), 0);

    let mut g = Guest::new(0x1_0000_0000, 0x20000);
    let ring = g.base + 0x1000;
    let buf = g.base + 0x4000;
    program_rxq1(&mut g, ring, buf, 8);
    let mac = mac0();
    let mut uni = [0u8; 64];
    uni[..6].copy_from_slice(&mac);
    uni[6..12].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
    {
        let t = g.translate();
        assert!(deliver_rx(&uni, &t));
    }
    assert_eq!(g.get(buf, 64), uni);
    assert_eq!(mmio_r(0x2910), 1);
    assert_eq!(rdh(), 0);
    assert_ne!(icr() & (ICR_RXT0 | ICR_RXQ1), 0);
    assert_eq!(icr() & ICR_RXQ0, 0);

    mmio_w(0x0100, 2 | (1 << 15) | (1 << 10) | (1 << 26));
    mmio_w(0x2910, 0);
    mmio_w(0x2918, 7);
    {
        let t = g.translate();
        assert!(deliver_rx(&uni, &t));
    }
    let wb = g.get(ring, 16);
    assert_eq!(&wb[0..4], &[0, 0, 0, 0]);
    assert_eq!(u32::from_le_bytes(wb[8..12].try_into().unwrap()), 0x03);
    reset();
}

#[test]
fn b13d21_flow_ctrl_and_stats_clean() {
    setup();
    bring_up();
    crate::devices::guest_hyperv::enable();
    crate::devices::guest_hyperv::note_post_ebs();
    mmio_w(0x0028, 0x00C2_8001);
    mmio_w(0x002C, 0x0100);
    mmio_w(0x0030, 0x8808);
    mmio_w(0x0170, 0x100);
    mmio_w(0x2160, 0x8000);
    mmio_w(0x2168, 0xC000);
    assert_eq!(mmio_r(0x0028), 0x00C2_8001);
    assert_eq!(mmio_r(0x002C), 0x0100);
    assert_eq!(mmio_r(0x0030), 0x8808);
    assert_eq!(mmio_r(0x0170), 0x100);
    assert_eq!(mmio_r(0x2160), 0x8000);
    assert_eq!(mmio_r(0x2168), 0xC000);
    for off in (0x4000..=0x40FC).step_by(4) {
        mmio_w(off, 0xFFFF_FFFF);
        let _ = mmio_r(off);
    }
    assert_eq!(mmio_r(0x4074), 0);
    assert_eq!(bar0_unk_n(), 0);

    mmio_w(0x0000, 1 << 26);
    assert_eq!(mmio_r(0x0028), 0);
    assert_eq!(mmio_r(0x002C), 0);
    assert_eq!(mmio_r(0x0030), 0);
    assert_eq!(mmio_r(0x0170), 0);
    assert_eq!(mmio_r(0x2160), 0);
    assert_eq!(mmio_r(0x2168), 0);
    crate::devices::guest_hyperv::reset();
    reset();
}

#[test]
fn b13d21_q1_msix_eiame_preserves_q0_and_rx_falls_back() {
    setup();
    bring_up();
    tx_capture_reset();
    cfg_write(0x52, 2, 0x8000);
    msix_vec(0, 0x50);
    msix_vec(1, 0x51);
    msix_vec(2, 0x52);
    msix_vec(3, 0x53);
    // RXQ0 vec 0, TXQ0 vec 1, TXQ1 vec 2, RXQ1 vec 3.
    mmio_w(
        0x00E4,
        (1 << 3) | (1 << 11) | (1 << 8) | (1 << 15) | (2 << 12) | (1 << 7) | (3 << 4),
    );
    mmio_w(0x0018, CTRL_EXT_EIAME);
    mmio_w(0x00DC, ICR_RXQ0 | ICR_RXQ1 | ICR_TXQ0 | ICR_TXQ1);
    let ims = ICR_RXQ0 | ICR_RXQ1 | ICR_TXQ0 | ICR_TXQ1 | ICR_RXT0 | ICR_TXDW;
    mmio_w(0x00D0, ims);

    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let ring1 = g.base + 0x2000;
    let payload = g.base + 0x5000;
    program_txq1(ring1, 8);
    g.put(payload, &[0x5A; 60]);
    put_legacy(&mut g, ring1, 0, payload, 60, 0x09, 0, 0);
    assert!(mmio_w(0x3918, 1));
    let t = g.translate();
    assert_eq!(drain_tx(t), DrainOutcome::Done);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x52));
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x51));
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x50));
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x53));
    let ims_after_tx = mmio_r(0x00D0);
    assert_eq!(ims_after_tx & ICR_TXQ1, 0);
    assert_ne!(ims_after_tx & ICR_TXQ0, 0);
    assert_ne!(ims_after_tx & ICR_RXQ0, 0);
    assert_ne!(ims_after_tx & ICR_RXQ1, 0);
    assert_ne!(ims_after_tx & ICR_TXDW, 0);
    assert_ne!(ims_after_tx & ICR_RXT0, 0);

    crate::devices::lapic_virt::reset();
    mmio_w(0x00D0, ims);
    let ring0 = g.base + 0x1000;
    let buf0 = g.base + 0x8000;
    let rx1 = g.base + 0x3000;
    let buf1 = g.base + 0xC000;
    program_rx(&mut g, ring0, buf0, 8);
    program_rxq1(&mut g, rx1, buf1, 8);
    mmio_w(0x2810, 7);
    mmio_w(0x2818, 7);
    let mac = mac0();
    let mut uni = [0u8; 64];
    uni[..6].copy_from_slice(&mac);
    uni[6..12].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
    let dropped_before = stats_snapshot().4;
    {
        let t = g.translate();
        assert!(deliver_rx(&uni, &t));
    }
    assert_eq!(stats_snapshot().4, dropped_before);
    assert_eq!(g.get(buf1, 64), uni);
    assert_eq!(g.get(buf0, 1), vec![0]);
    assert_eq!(mmio_r(0x2910), 1);
    assert_eq!(rdh(), 7);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x53));
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x50));
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x51));
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x52));
    let ims_after_rx = mmio_r(0x00D0);
    assert_eq!(ims_after_rx & ICR_RXQ1, 0);
    assert_ne!(ims_after_rx & ICR_RXQ0, 0);
    assert_ne!(ims_after_rx & ICR_TXQ0, 0);
    assert_ne!(ims_after_rx & ICR_TXQ1, 0);
    assert_ne!(ims_after_rx & ICR_RXT0, 0);
    assert_ne!(ims_after_rx & ICR_TXDW, 0);
    reset();
}

const NDIS_RSS_KEY: [u8; 40] = [
    0x6d, 0x5a, 0x56, 0xda, 0x25, 0x5b, 0x0e, 0xc2, 0x41, 0x67, 0x25, 0x3d, 0x43, 0xa3, 0x8f, 0xb0,
    0xd0, 0xca, 0x2b, 0xcb, 0xae, 0x7b, 0x30, 0xb4, 0x77, 0xcb, 0x2d, 0xa3, 0x80, 0x30, 0xf2, 0x0c,
    0x6a, 0x42, 0xb7, 0x3b, 0xbe, 0xac, 0x01, 0xfa,
];

fn load_rss_key() {
    for i in 0..10 {
        let w = u32::from_le_bytes(NDIS_RSS_KEY[i * 4..i * 4 + 4].try_into().unwrap());
        mmio_w(0x5C80 + (i as u32) * 4, w);
    }
}

fn tcp4_frame(dst: [u8; 6], vlan: bool, frag: u16) -> Vec<u8> {
    let mut f = Vec::new();
    f.extend_from_slice(&dst);
    f.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
    if vlan {
        f.extend_from_slice(&[0x81, 0x00, 0x00, 0x01]);
    }
    f.extend_from_slice(&[0x08, 0x00]);
    let ip = f.len();
    f.extend_from_slice(&[0x45, 0, 0, 40, 0, 0]);
    f.extend_from_slice(&frag.to_be_bytes());
    f.extend_from_slice(&[64, 6, 0, 0]);
    f.extend_from_slice(&[66, 9, 149, 187]);
    f.extend_from_slice(&[161, 142, 100, 80]);
    f.extend_from_slice(&2794u16.to_be_bytes());
    f.extend_from_slice(&1766u16.to_be_bytes());
    f.extend_from_slice(&[0; 16]);
    let _ = ip;
    f
}

fn tcp6_frame(dst: [u8; 6]) -> Vec<u8> {
    let mut f = Vec::new();
    f.extend_from_slice(&dst);
    f.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
    f.extend_from_slice(&[0x86, 0xDD]);
    f.extend_from_slice(&[0x60, 0, 0, 0, 0, 20, 6, 64]);
    f.extend_from_slice(&[
        0x3f, 0xfe, 0x25, 0x01, 0x02, 0x00, 0x1f, 0xff, 0, 0, 0, 0, 0, 0, 0, 0x07,
    ]);
    f.extend_from_slice(&[
        0x3f, 0xfe, 0x25, 0x01, 0x02, 0x00, 0x00, 0x03, 0, 0, 0, 0, 0, 0, 0, 0x01,
    ]);
    f.extend_from_slice(&2794u16.to_be_bytes());
    f.extend_from_slice(&1766u16.to_be_bytes());
    f.extend_from_slice(&[0; 16]);
    f
}

fn set_reta(idx: usize, byte: u8) {
    let off = 0x5C00 + ((idx / 4) as u32) * 4;
    let shift = ((idx % 4) * 8) as u32;
    let mut v = mmio_r(off);
    v = (v & !(0xFF << shift)) | (u32::from(byte) << shift);
    mmio_w(off, v);
}

#[test]
fn p5a_toeplitz_vectors_vlan_and_fragment() {
    setup();
    bring_up();
    load_rss_key();
    mmio_w(0x5818, 0x0003_0001);
    let mac = mac0();
    let tcp = tcp4_frame(mac, false, 0);
    assert_eq!(rss_classify_for_test(&tcp), (1, 0x51cc_c178));
    mmio_w(0x5818, 0x0002_0001);
    assert_eq!(rss_classify_for_test(&tcp), (2, 0x323e_8fc2));
    mmio_w(0x5818, 0x0030_0001);
    let tcp6 = tcp6_frame(mac);
    assert_eq!(rss_classify_for_test(&tcp6), (3, 0x4020_7d3d));
    mmio_w(0x5818, 0x0010_0001);
    assert_eq!(rss_classify_for_test(&tcp6), (5, 0x2cc1_8cd5));
    mmio_w(0x5818, 0x0003_0001);
    let vlan = tcp4_frame(mac, true, 0);
    assert_eq!(rss_classify_for_test(&vlan), (1, 0x51cc_c178));
    let frag = tcp4_frame(mac, false, 0x2000);
    assert_eq!(rss_classify_for_test(&frag), (2, 0x323e_8fc2));
    mmio_w(0x5818, 0x0030_0001);
    let mut frag6 = tcp6_frame(mac);
    // IPv6 next-header becomes Fragment (44); the fragment header then names TCP.
    frag6[20] = 44;
    let tcp = frag6.split_off(54);
    frag6.extend_from_slice(&[6, 0, 0, 0, 0, 0, 0, 1]);
    frag6.extend_from_slice(&tcp);
    assert_eq!(rss_classify_for_test(&frag6), (5, 0x2cc1_8cd5));
    reset();
}

#[test]
fn p5a_reta_queue_msix_and_no_spill() {
    setup();
    bring_up();
    cfg_write(0x52, 2, 0x8000);
    msix_vec(1, 0x51);
    msix_vec(2, 0x52);
    // RXQ0 IVAR bits 2:0 = 1, enable bit 3. RXQ1 bits 6:4 = 2, enable bit 7.
    mmio_w(0x00E4, (1 << 3) | 1 | (1 << 7) | (2 << 4));
    mmio_w(0x00D0, ICR_RXQ0 | ICR_RXQ1);
    load_rss_key();
    mmio_w(0x5818, 0x0003_0001);

    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let ring0 = g.base + 0x1000;
    let ring1 = g.base + 0x2000;
    let buf0 = g.base + 0x8000;
    let buf1 = g.base + 0xC000;
    program_rx(&mut g, ring0, buf0, 8);
    program_rxq1(&mut g, ring1, buf1, 8);
    mmio_w(0x0100, 2 | (1 << 15) | (1 << 10) | (1 << 4) | (1 << 26));

    let mac = mac0();
    let a = tcp4_frame(mac, false, 0);
    let mut b = tcp4_frame(mac, false, 0);
    // Second flow: swap nothing in the official tuple except dest port so the hash changes.
    let ip = if b[12] == 0x08 { 14 } else { 18 };
    let ihl = usize::from(b[ip] & 0x0F) * 4;
    b[ip + ihl + 2] ^= 1;
    let (ta, ha) = rss_classify_for_test(&a);
    let (tb, hb) = rss_classify_for_test(&b);
    assert_eq!(ta, 1);
    assert_eq!(tb, 1);
    assert_ne!(ha, hb);
    set_reta((ha & 0x7F) as usize, 0x03); // queue 0, cpu 3
    set_reta((hb & 0x7F) as usize, 0x85); // queue 1, cpu 5

    let t = g.translate();
    assert!(deliver_rx(&a, &t));
    let wb0 = g.get(ring0, 16);
    assert_eq!(u32::from_le_bytes(wb0[0..4].try_into().unwrap()), 1 | (3 << 8));
    assert_eq!(u32::from_le_bytes(wb0[4..8].try_into().unwrap()), ha);
    assert_ne!(mmio_r(0x00C0) & ICR_RXQ0, 0);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x51));

    assert!(deliver_rx(&b, &t));
    let wb1 = g.get(ring1, 16);
    assert_eq!(u32::from_le_bytes(wb1[0..4].try_into().unwrap()), 1 | (5 << 8));
    assert_eq!(u32::from_le_bytes(wb1[4..8].try_into().unwrap()), hb);
    assert_ne!(mmio_r(0x00C0) & ICR_RXQ1, 0);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x52));
    assert_eq!(rxq_frames(), (1, 1));

    // Fill queue 1 by making RDH == RDT, then a queue-1 flow must not spill to queue 0.
    mmio_w(0x2918, mmio_r(0x2910));
    let rdh0 = mmio_r(0x2810);
    assert!(!deliver_rx(&b, &t));
    assert_eq!(mmio_r(0x2810), rdh0);
    reset();
}

#[test]
fn p5a_bar0_cleanup_leaves_unk_zero() {
    setup();
    bring_up();
    crate::devices::guest_hyperv::enable();
    crate::devices::guest_hyperv::note_post_ebs();
    assert_eq!(mmio_r(0x0038), 0x0000_8100);
    mmio_w(0x0038, 0x0000_8100);
    mmio_w(0x0458, 0x11);
    assert_eq!(mmio_r(0x0458), 0x11);
    assert_eq!(mmio_r(0x0F18), 0);
    mmio_w(0x0F18, 1);
    assert_eq!(mmio_r(0x1580), 0);
    mmio_w(0x1580, 1);
    mmio_w(0x2008, 0x22);
    assert_eq!(mmio_r(0x2008), 0x22);
    for off in (0x4100..=0x4124).step_by(4) {
        mmio_w(off, 0xFFFF_FFFF);
        assert_eq!(mmio_r(off), 0);
    }
    mmio_w(0x5800, 0x33);
    assert_eq!(mmio_r(0x5800), 0x33);
    mmio_w(0x5808, 0x44);
    assert_eq!(mmio_r(0x5808), 0x44);
    assert_eq!(mmio_r(0x5810), 0);
    mmio_w(0x5810, 1);
    assert_eq!(bar0_unk_n(), 0);
    mmio_w(0x0000, 1 << 26);
    assert_eq!(mmio_r(0x0038), 0x0000_8100);
    assert_eq!(mmio_r(0x0458), 0);
    assert_eq!(mmio_r(0x2008), 0);
    assert_eq!(mmio_r(0x5800), 0);
    assert_eq!(mmio_r(0x5808), 0);
    crate::devices::guest_hyperv::reset();
    reset();
}

#[test]
fn b18_quota_meters_and_polices_e1000e_frames() {
    use crate::mgmt::guest_quota::{self as q, GuestQuota};
    setup();
    bring_up();
    tx_capture_reset();
    q::arm_for_test(0, GuestQuota { net_mbps: 1, ..GuestQuota::unlimited(7) });
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let (rx, tx, buf) = (g.base + 0x1000, g.base + 0x2000, g.base + 0x10000);
    program_rx(&mut g, rx, buf, 8);
    program_tx(tx, 8);
    let mut eth = [0u8; 100];
    eth[..6].copy_from_slice(&mac0());
    g.put(g.base + 0x3000, &eth);
    put_legacy(&mut g, tx, 0, tx + 0x1000, 100, 0x09, 0, 0);
    put_legacy(&mut g, tx, 1, tx + 0x1000, 100, 0x09, 0, 0);
    assert!(deliver_rx(&eth, &g.translate()));
    mmio_w(0x3818, 1);
    assert_eq!(drain_tx(g.translate()), DrainOutcome::Done);
    let m = q::live(0);
    assert_eq!((m.get("net_rx_pkts"), m.get("net_rx_bytes")), (1, 100));
    assert_eq!((m.get("net_tx_pkts"), m.get("net_tx_bytes")), (1, 100));

    q::exhaust_net_for_test(0);
    assert!(deliver_rx(&eth, &g.translate()), "a policed frame is consumed");
    assert_eq!(rdh(), 1);
    mmio_w(0x3818, 2);
    assert_eq!(drain_tx(g.translate()), DrainOutcome::Done);
    assert_eq!(tdh(), 2, "the TX ring advances");
    assert_eq!(tx_captures().len(), 1);
    assert_eq!(q::live(0).get("net_throttled"), 2);

    // TSO segments are metered once each, retries included.
    q::advance_ms_for_test(2000);
    tx_capture_reset();
    program_tx(tx, 8);
    tso_ipv4_3000(&mut g, tx);
    TEST_TX_HOLD_REM.store(2, Ordering::Release);
    mmio_w(0x3818, 3);
    assert_eq!(drain_tx(g.translate()), DrainOutcome::Done);
    let m = q::live(0);
    assert_eq!((m.get("net_tx_pkts"), m.get("net_tx_bytes")), (4, 100 + 1514 * 2 + 134));
    q::reset_for_test();
    reset();
    slot::set_on(0, false);
}
