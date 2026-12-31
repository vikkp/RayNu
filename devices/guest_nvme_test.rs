use super::*;
use crate::guest::slot;

fn setup() {
    reset();
    crate::devices::guest_irq::note_linux_dev_irq();
    crate::devices::lapic_virt::reset();
    slot::set_current(0);
}

fn cfg_addr(reg: u8) -> u32 {
    0x8000_0000 | (u32::from(GUEST_NVME_PCI_DEV) << 11) | u32::from(reg)
}

fn cfg_read(reg: u8, size: u8) -> u32 {
    pci_write_addr(cfg_addr(reg));
    pci_read_data(0xCFC + u16::from(reg & 3), size)
}

fn cfg_write(reg: u8, size: u8, val: u32) {
    pci_write_addr(cfg_addr(reg));
    pci_write_data(0xCFC + u16::from(reg & 3), size, val);
}

fn bar() -> u64 {
    bar_gpa().expect("bar")
}

fn mmio_w(off: u32, size: u8, val: u64) -> Option<u16> {
    mmio_write(bar() + u64::from(off), size, val)
}

fn mmio_r(off: u32, size: u8) -> u64 {
    mmio_read(bar() + u64::from(off), size)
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

fn put_sqe(
    g: &mut Guest,
    base: u64,
    idx: u16,
    opc: u8,
    cid: u16,
    nsid: u32,
    prp1: u64,
    prp2: u64,
    cdw10: u32,
    cdw11: u32,
    cdw12: u32,
) {
    let mut raw = [0u8; 64];
    raw[0] = opc;
    raw[2..4].copy_from_slice(&cid.to_le_bytes());
    raw[4..8].copy_from_slice(&nsid.to_le_bytes());
    raw[24..32].copy_from_slice(&prp1.to_le_bytes());
    raw[32..40].copy_from_slice(&prp2.to_le_bytes());
    raw[40..44].copy_from_slice(&cdw10.to_le_bytes());
    raw[44..48].copy_from_slice(&cdw11.to_le_bytes());
    raw[48..52].copy_from_slice(&cdw12.to_le_bytes());
    g.put(base + u64::from(idx) * 64, &raw);
}

fn cqe_status(g: &Guest, acq: u64, idx: u16) -> (u8, u8, bool, u16, u32) {
    let raw = g.get(acq + u64::from(idx) * 16, 16);
    let dw0 = u32::from_le_bytes(raw[0..4].try_into().unwrap());
    let dw3 = u32::from_le_bytes(raw[12..16].try_into().unwrap());
    let phase = dw3 & (1 << 16) != 0;
    let cid = (dw3 & 0xFFFF) as u16;
    let st = dw3 >> 17;
    ((st >> 8) as u8, (st & 0xFF) as u8, phase, cid, dw0)
}

fn bring_up(g: &mut Guest, disk: &mut [u8]) {
    enable();
    set_test_disk(disk);
    cfg_write(0x04, 2, 0x0006);
    let asq = g.base + 0x1000;
    let acq = g.base + 0x2000;
    mmio_w(0x24, 4, 0x0007_0007);
    mmio_w(0x28, 8, asq);
    mmio_w(0x30, 8, acq);
    mmio_w(0x14, 4, 1);
    assert_eq!(csts() & 1, 1);
}

fn submit_admin(
    g: &mut Guest,
    idx: u16,
    opc: u8,
    cid: u16,
    nsid: u32,
    prp1: u64,
    prp2: u64,
    cdw10: u32,
    cdw11: u32,
    cdw12: u32,
) {
    let asq = g.base + 0x1000;
    put_sqe(g, asq, idx, opc, cid, nsid, prp1, prp2, cdw10, cdw11, cdw12);
    let t = g.translate();
    let tail = (idx + 1) % 8;
    assert_eq!(mmio_w(0x1000, 4, u64::from(tail)), Some(0));
    assert_eq!(drain_sq(0, t), DrainOutcome::Done);
}

#[test]
fn linux_default_hides_nvme() {
    setup();
    assert!(!enabled());
    pci_write_addr(cfg_addr(0));
    assert!(!pci_selects(cfg_addr(0)));
    assert_eq!(pci_read_data(0xCFC, 4), 0xFFFF_FFFF);
    crate::devices::guest_platform::reset();
    let ecam =
        crate::devices::guest_platform::ECAM_BASE_GPA + (u64::from(GUEST_NVME_PCI_DEV) << 15);
    assert_eq!(crate::devices::guest_platform::ecam_read(ecam, 2), 0xFFFF);
    assert!(!covers(GUEST_NVME_BAR0_DEFAULT));
    assert!(!is_nvme_bar_2m_gpa(GUEST_NVME_BAR0_DEFAULT));
    assert!(bar_gpa().is_none());
    reset();
}

#[test]
fn pcie_and_64bit_bar_probe_and_reprogram() {
    setup();
    enable();
    assert_eq!(cfg_read(0x00, 4), 0x0010_1B36);
    assert_eq!(cfg_read(0x08, 4), 0x0108_0202);
    assert_eq!(cfg_read(0x2C, 4), 0x0010_1B36);
    assert_eq!(cfg_read(0x34, 1), 0x40);
    assert_eq!(cfg_read(0x3D, 1), 0x01);
    assert_eq!(cfg_read(0x40, 4), 0x0003_5001);
    assert_eq!(cfg_read(0x50, 2), 0x6011);
    assert_eq!(cfg_read(0x60, 4), 0x0002_0010);
    cfg_write(0x10, 4, 0xFFFF_FFFF);
    cfg_write(0x14, 4, 0xFFFF_FFFF);
    assert!(bar_gpa().is_none());
    assert_eq!(cfg_read(0x10, 4), 0xFFFF_C004);
    assert_eq!(cfg_read(0x14, 4), 0xFFFF_FFFF);
    cfg_write(0x10, 4, 0xFE00_4000);
    cfg_write(0x14, 4, 0);
    assert_eq!(bar_gpa(), Some(0xFE00_4000));
    cfg_write(0x10, 4, 0xFFFF_FFF0);
    assert!(bar_gpa().is_none());
    assert_eq!(cfg_read(0x10, 4), 0xFFFF_C004);
    cfg_write(0x10, 4, 0xFE00_4000);
    assert_eq!(bar_gpa(), Some(0xFE00_4000));
    assert!(covers(0xFE00_4000));
    assert!(is_nvme_bar_2m_gpa(0xFE00_4000));
    cfg_write(0x10, 4, 0x8000_0000);
    cfg_write(0x14, 4, 1);
    assert_eq!(bar_gpa(), Some(0x1_8000_0000));
    assert!(covers(0x1_8000_0000));
    assert!(!is_nvme_bar_2m_gpa(0x1_8000_0000));
    reset();
}

#[test]
fn controller_lifecycle_preserves_admin_queues() {
    setup();
    enable();
    assert_eq!(mmio_r(0x00, 8), 0x0000_0020_1401_00FF);
    assert_eq!(mmio_r(0x08, 4), 0x0001_0400);
    mmio_w(0x24, 4, 0x0007_0007);
    mmio_w(0x28, 8, 0x1000);
    mmio_w(0x30, 8, 0x2000);
    mmio_w(0x14, 4, 1);
    assert_eq!(csts() & 1, 1);
    mmio_w(0x14, 4, 0);
    assert_eq!(csts() & 1, 0);
    assert_eq!(mmio_r(0x24, 4), 0x0007_0007);
    assert_eq!(mmio_r(0x28, 8), 0x1000);
    assert_eq!(mmio_r(0x30, 8), 0x2000);
    mmio_w(0x14, 4, 0);
    mmio_w(0x24, 4, 0x007F_007F);
    mmio_w(0x14, 4, 1);
    assert_eq!(csts() & 1, 1);
    mmio_w(0x14, 4, 0);
    mmio_w(0x24, 4, 0);
    mmio_w(0x14, 4, 1);
    assert_eq!(csts() & 1, 0);
    mmio_w(0x14, 4, 0);
    mmio_w(0x24, 4, 0x0007_0007);
    mmio_w(0x14, 4, 1);
    assert_eq!(csts() & 1, 1);
    mmio_w(0x14, 4, 1 | (1 << 14));
    assert_eq!((csts() >> 2) & 3, 2);
    mmio_w(0x14, 4, 1 << 14);
    assert_eq!((csts() >> 2) & 3, 0);
    mmio_w(0x14, 4, 0);
    assert_eq!(mmio_w(0x1000, 4, 1), None);
    reset_runtime();
    assert!(enabled());
    assert_eq!(bar_gpa(), Some(GUEST_NVME_BAR0_DEFAULT));
    reset();
    assert!(!enabled());
}

#[test]
fn admin_identify_queues_features_logs_aer_abort_keepalive() {
    setup();
    let mut disk = vec![0u8; 8192];
    let mut g = Guest::new(0x1_0000_0000, 0x20000);
    let base = g.base;
    bring_up(&mut g, &mut disk);
    let data = base + 0x4000;
    submit_admin(&mut g, 0, 0x06, 1, 0, data, 0, 0x01, 0, 0);
    let (_, sc, phase, cid, _) = cqe_status(&g, base + 0x2000, 0);
    assert_eq!((sc, phase, cid), (0, true, 1));
    let id = g.get(data, 4096);
    assert_eq!(&id[24..40], b"RayNu-V Virtual ");
    assert_eq!(u16::from_le_bytes(id[256..258].try_into().unwrap()), 0);
    assert_eq!(id[258], 3);
    assert_eq!(id[259], 3);
    assert_eq!(id[77], 4);
    assert_eq!(id[512], 0x66);
    assert_eq!(id[513], 0x44);
    assert_eq!(id[525], 1);
    assert!(id[768..].starts_with(b"nqn.2026-01.io.raynu:nvme:slot0"));
    submit_admin(&mut g, 1, 0x06, 2, 1, data, 0, 0x00, 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 1).1, 0);
    submit_admin(&mut g, 2, 0x06, 3, 2, data, 0, 0x00, 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 2).1, 0x0B);
    submit_admin(&mut g, 3, 0x06, 4, 0, data, 0, 0x02, 0, 0);
    assert_eq!(g.get(data, 4), 1u32.to_le_bytes());
    submit_admin(&mut g, 4, 0x06, 5, 1, data, 0, 0x03, 0, 0);
    assert_eq!(g.get(data, 2), vec![2, 16]);
    submit_admin(&mut g, 5, 0x06, 6, 0, data, 0, 0x09, 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 5).1, 0x02);

    let cq_base = g.base + 0x5000;
    let sq_base = g.base + 0x6000;
    submit_admin(
        &mut g,
        6,
        0x05,
        7,
        0,
        cq_base,
        0,
        (7 << 16) | 1,
        1 | (0 << 16),
        0,
    );
    assert_eq!(cqe_status(&g, base + 0x2000, 6).1, 0);
    submit_admin(
        &mut g,
        7,
        0x01,
        8,
        0,
        sq_base,
        0,
        (7 << 16) | 1,
        1 | (1 << 16),
        0,
    );
    assert_eq!(cqe_status(&g, base + 0x2000, 7).1, 0);
    mmio_w(0x1004, 4, 0);
    submit_admin(&mut g, 0, 0x04, 9, 0, 0, 0, 1, 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 0).1, 0x0C);
    submit_admin(&mut g, 1, 0x00, 10, 0, 0, 0, 1, 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 1).1, 0);
    submit_admin(&mut g, 2, 0x04, 11, 0, 0, 0, 1, 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 2).1, 0);

    submit_admin(&mut g, 3, 0x0A, 12, 0, 0, 0, 0x07, 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 3).4, 0x0003_0003);
    submit_admin(&mut g, 4, 0x02, 13, 0, data, 0, 0x02 | (127 << 16), 0, 0);
    assert_eq!(&g.get(data, 3)[1..3], &[0x2C, 0x01]);
    submit_admin(&mut g, 5, 0x02, 14, 0, data, 0, 0x03 | (127 << 16), 0, 0);
    assert_eq!(g.get(data, 1), vec![0x01]);
    submit_admin(&mut g, 6, 0x02, 15, 0, data, 0, 0x01 | (15 << 16), 0, 0);
    submit_admin(&mut g, 7, 0x02, 16, 0, data, 0, 0x05 | (1023 << 16), 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 7).1, 0);

    for i in 0..4u16 {
        let asq = base + 0x1000;
        put_sqe(&mut g, asq, i, 0x0C, 20 + i, 0, 0, 0, 0, 0, 0);
        mmio_w(0x1000, 4, u64::from((i + 1) % 8));
        let t = g.translate();
        drain_sq(0, t);
    }
    assert_eq!(aer_pending(), 4);
    submit_admin(&mut g, 4, 0x0C, 30, 0, 0, 0, 0, 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 0).1, 0x05);
    submit_admin(&mut g, 5, 0x08, 31, 0, 0, 0, 0, 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 1).4, 1);
    submit_admin(&mut g, 6, 0x18, 32, 0, 0, 0, 0, 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 2).1, 0);
    submit_admin(&mut g, 7, 0x7F, 33, 0, 0, 0, 0, 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 3).1, 0x01);
    clear_test_disk();
    reset();
}

fn create_io(g: &mut Guest) {
    let cq_base = g.base + 0x5000;
    let sq_base = g.base + 0x6000;
    submit_admin(g, 0, 0x05, 1, 0, cq_base, 0, (7 << 16) | 1, 1 | 2, 0);
    submit_admin(
        g,
        1,
        0x01,
        2,
        0,
        sq_base,
        0,
        (7 << 16) | 1,
        1 | (1 << 16),
        0,
    );
    mmio_w(0x1004, 4, 2);
}

fn submit_io(
    g: &mut Guest,
    idx: u16,
    opc: u8,
    cid: u16,
    nsid: u32,
    prp1: u64,
    prp2: u64,
    slba: u64,
    nlb: u16,
) {
    let sq = g.base + 0x6000;
    put_sqe(
        g,
        sq,
        idx,
        opc,
        cid,
        nsid,
        prp1,
        prp2,
        slba as u32,
        (slba >> 32) as u32,
        u32::from(nlb.saturating_sub(1)),
    );
    let t = g.translate();
    assert_eq!(mmio_w(0x1008, 4, u64::from((idx + 1) % 8)), Some(1));
    assert_eq!(drain_sq(1, t), DrainOutcome::Done);
}

#[test]
fn nvm_io_prp_above_4g_and_errors() {
    setup();
    let mut disk = vec![0u8; 128 * 1024];
    for (i, b) in disk.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let base = g.base;
    bring_up(&mut g, &mut disk);
    create_io(&mut g);

    let p1 = base + 0x8200;
    submit_io(&mut g, 0, 0x02, 1, 1, p1, 0, 0, 1);
    assert_eq!(cqe_status(&g, base + 0x5000, 0).1, 0);
    assert_eq!(g.get(p1, 512), disk[..512]);

    let a = base + 0x9000;
    let b = base + 0xA000;
    submit_io(&mut g, 1, 0x02, 2, 1, a, b, 0, 16);
    assert_eq!(cqe_status(&g, base + 0x5000, 1).1, 0);
    assert_eq!(g.get(a, 4096), disk[..4096]);
    assert_eq!(g.get(b, 4096), disk[4096..8192]);

    let list = base + 0xB000;
    for i in 0..15u64 {
        g.put(list + i * 8, &(base + 0x11000 + i * 0x1000).to_le_bytes());
    }
    submit_io(&mut g, 2, 0x02, 3, 1, base + 0x10000, list, 0, 128);
    assert_eq!(cqe_status(&g, base + 0x5000, 2).1, 0);
    assert_eq!(g.get(base + 0x10000, 65536), disk[..65536]);

    let list1 = base + 0x1FE0;
    let list2 = base + 0x21000;
    g.put(list1, &(base + 0x19000).to_le_bytes());
    g.put(list1 + 8, &(base + 0x1A000).to_le_bytes());
    g.put(list1 + 0x10, &(base + 0x1B000).to_le_bytes());
    g.put(list1 + 0x18, &list2.to_le_bytes());
    for i in 0..12u64 {
        g.put(list2 + i * 8, &(base + 0x1C000 + i * 0x1000).to_le_bytes());
    }
    submit_io(&mut g, 3, 0x02, 4, 1, base + 0x18000, list1, 0, 128);
    assert_eq!(cqe_status(&g, base + 0x5000, 3).1, 0);
    assert_eq!(g.get(base + 0x18000, 4096), disk[..4096]);
    assert_eq!(g.get(base + 0x19000, 4096), disk[4096..8192]);
    assert_eq!(g.get(base + 0x1A000, 4096), disk[8192..12288]);
    assert_eq!(g.get(base + 0x1B000, 4096), disk[12288..16384]);
    for i in 0..12usize {
        let off = 16384 + i * 4096;
        assert_eq!(
            g.get(base + 0x1C000 + (i as u64) * 0x1000, 4096),
            disk[off..off + 4096]
        );
    }

    mmio_w(0x100C, 4, 0);
    submit_io(&mut g, 0, 0x02, 5, 1, base + 0x9000, base + 0xA001, 0, 16);
    assert_eq!(cqe_status(&g, base + 0x5000, 0).1, 0x13);
    submit_io(&mut g, 1, 0x02, 6, 1, base + 0x9000, 0, 10_000, 1);
    assert_eq!(cqe_status(&g, base + 0x5000, 1).1, 0x80);
    submit_io(&mut g, 2, 0x02, 7, 1, base + 0x9000, 0, 0, 129);
    assert_eq!(cqe_status(&g, base + 0x5000, 2).1, 0x02);
    submit_io(&mut g, 3, 0x02, 8, 1, 0x2_0000_0000, 0, 0, 1);
    assert_eq!(cqe_status(&g, base + 0x5000, 3).1, 0x04);

    mmio_w(0x100C, 4, 0);
    g.put(base + 0x9000, &[0x5A; 512]);
    submit_io(&mut g, 0, 0x01, 9, 1, base + 0x9000, 0, 1, 1);
    assert_eq!(&disk[512..1024], &[0x5A; 512]);
    submit_io(&mut g, 1, 0x00, 10, 1, 0, 0, 0, 1);
    assert_eq!(cqe_status(&g, base + 0x5000, 1).1, 0);

    // wrap CQ phase across a full QSIZE of completions
    mmio_w(0x100C, 4, u64::from(cq_tail(1)));
    let p0 = cq_phase(1);
    let start = cq_tail(1);
    let mut sq_i = sq_tail(1);
    for i in 0..8u16 {
        submit_io(&mut g, sq_i, 0x00, 20 + i, 1, 0, 0, 0, 1);
        mmio_w(0x100C, 4, u64::from(cq_tail(1)));
        sq_i = (sq_i + 1) % 8;
    }
    assert_eq!(cq_phase(1), !p0);
    let last = if start == 0 { 7 } else { start - 1 };
    assert_eq!(
        cqe_status(&g, base + 0x5000, last).2,
        if start == 0 { p0 } else { !p0 }
    );
    submit_io(&mut g, sq_i, 0x00, 40, 1, 0, 0, 0, 1);
    assert_eq!(cqe_status(&g, base + 0x5000, start).2, !p0);
    clear_test_disk();
    reset();
}

#[test]
fn msix_and_intx_delivery() {
    setup();
    let mut disk = vec![0u8; 4096];
    let mut g = Guest::new(0x10000, 0x20000);
    bring_up(&mut g, &mut disk);
    create_io(&mut g);
    // INTx fallback
    submit_io(&mut g, 0, 0x00, 1, 1, 0, 0, 0, 1);
    assert_ne!(
        crate::devices::guest_irq::pic_snap().slave_irr & (1 << 2),
        0
    );
    mmio_w(0x100C, 4, 1);
    assert_eq!(
        crate::devices::guest_irq::pic_snap().slave_irr & (1 << 2),
        0
    );
    submit_io(&mut g, 1, 0x00, 2, 1, 0, 0, 0, 1);
    mmio_w(0x0C, 4, 1);
    assert_eq!(
        crate::devices::guest_irq::pic_snap().slave_irr & (1 << 2),
        0
    );
    mmio_w(0x10, 4, 1);
    assert_ne!(
        crate::devices::guest_irq::pic_snap().slave_irr & (1 << 2),
        0
    );
    cfg_write(0x04, 2, 0x0406);
    assert_eq!(
        crate::devices::guest_irq::pic_snap().slave_irr & (1 << 2),
        0
    );
    cfg_write(0x04, 2, 0x0006);
    mmio_w(0x100C, 4, 2);

    // MSI-X
    cfg_write(0x52, 2, 0x8000);
    mmio_w(0x2000, 8, 0xFEE0_0000);
    mmio_w(0x2008, 4, 0x41);
    mmio_w(0x200C, 4, 1); // masked
    submit_io(&mut g, 2, 0x00, 3, 1, 0, 0, 0, 1);
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x41));
    assert_eq!(mmio_r(0x3000, 4) & 1, 1);
    mmio_w(0x200C, 4, 0);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x41));
    assert_eq!(mmio_r(0x3000, 4) & 1, 0);
    mmio_w(0x100C, 4, 3);
    submit_io(&mut g, 3, 0x00, 4, 1, 0, 0, 0, 1);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x41));
    clear_test_disk();
    reset();
}

#[test]
fn outside_guest_lock_discards_and_rechecks() {
    use crate::arch::host_smp::{
        acquire_guest, release_guest, reset_monitor_for_test, set_test_core,
    };
    setup();
    slot::set_on(0, true);
    reset_monitor_for_test();
    set_test_core(0);
    acquire_guest(0);
    let mut disk = vec![0x11u8; 4096];
    let mut g = Guest::new(0x20000, 0x20000);
    let base = g.base;
    bring_up(&mut g, &mut disk);
    create_io(&mut g);
    TEST_SAW_GUEST_LOCK.store(true, Ordering::Release);
    submit_io(&mut g, 0, 0x02, 1, 1, base + 0x8000, 0, 0, 1);
    assert!(!TEST_SAW_GUEST_LOCK.load(Ordering::Acquire));
    assert_eq!(g.get(base + 0x8000, 1), vec![0x11]);

    g.put(base + 0x8000, &[0u8; 512]);
    g.put(base + 0x5000 + 16, &[0u8; 16]);
    TEST_BUMP_GEN_DURING_IO.store(true, Ordering::Release);
    let sq = g.base + 0x6000;
    put_sqe(&mut g, sq, 1, 0x02, 2, 1, base + 0x8000, 0, 0, 0, 0);
    mmio_w(0x1008, 4, 2);
    let t = g.translate();
    assert_eq!(drain_sq(1, t), DrainOutcome::Discarded);
    assert_eq!(g.get(base + 0x8000, 1), vec![0]);
    assert_eq!(g.get(base + 0x5000 + 16, 16), vec![0u8; 16]);

    release_guest(0);
    slot::set_on(0, true);
    acquire_guest(0);
    let data = base + 0x4000;
    put_sqe(&mut g, base + 0x1000, 0, 0x06, 77, 0, data, 0, 0x01, 0, 0);
    g.put(base + 0x2000, &[0u8; 16]);
    g.put(base + 0x8000, &[0u8; 512]);
    g.put(base + 0x5000 + 32, &[0u8; 16]);
    TEST_BUMP_RESET_DURING_IO.store(true, Ordering::Release);
    TEST_POST_RESET_ADMIN.store(true, Ordering::Release);
    put_sqe(&mut g, sq, 2, 0x02, 3, 1, base + 0x8000, 0, 0, 0, 0);
    mmio_w(0x1008, 4, 3);
    let t = g.translate();
    assert_eq!(drain_sq(1, t), DrainOutcome::Done);
    assert_eq!(g.get(base + 0x8000, 1), vec![0]);
    assert_eq!(g.get(base + 0x5000 + 32, 16), vec![0u8; 16]);
    assert_eq!(cqe_status(&g, base + 0x2000, 0).1, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 0).3, 77);
    assert_eq!(&g.get(data, 16)[0..2], &GUEST_NVME_VENDOR.to_le_bytes());

    release_guest(0);
    slot::set_on(0, true);
    acquire_guest(0);
    reset_runtime();
    enable();
    set_test_disk(&mut disk);
    bring_up(&mut g, &mut disk);
    create_io(&mut g);
    let cq2 = base + 0x7000;
    let sq2 = base + 0x8000;
    submit_admin(&mut g, 2, 0x05, 50, 0, cq2, 0, (7 << 16) | 2, 1 | 2, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 2).1, 0);
    submit_admin(
        &mut g,
        3,
        0x01,
        51,
        0,
        sq2,
        0,
        (7 << 16) | 2,
        1 | (2 << 16),
        0,
    );
    assert_eq!(cqe_status(&g, base + 0x2000, 3).1, 0);
    put_sqe(&mut g, sq, 0, 0x02, 4, 1, base + 0x8100, 0, 0, 0, 0);
    put_sqe(&mut g, sq, 1, 0x00, 5, 1, 0, 0, 0, 0, 0);
    put_sqe(&mut g, sq2, 0, 0x00, 6, 1, 0, 0, 0, 0, 0);
    TEST_REENTER_DOORBELL.store(true, Ordering::Release);
    mmio_w(0x1008, 4, 1);
    let t = g.translate();
    assert_eq!(drain_sq(1, t), DrainOutcome::Done);
    assert_eq!(cqe_status(&g, base + 0x5000, 0).1, 0);
    assert_eq!(cqe_status(&g, base + 0x5000, 0).3, 4);
    assert_eq!(cqe_status(&g, base + 0x5000, 1).1, 0);
    assert_eq!(cqe_status(&g, base + 0x5000, 1).3, 5);
    assert_eq!(cqe_status(&g, cq2, 0).1, 0);
    assert_eq!(cqe_status(&g, cq2, 0).3, 6);
    assert_eq!(recheck_mask(), 0);
    release_guest(0);
    clear_test_disk();
    reset();
}

#[test]
fn pci_byte_writes_keep_the_other_command_byte() {
    setup();
    enable();
    cfg_write(0x04, 2, 0x0006);
    assert_eq!(cfg_read(0x04, 2) & 0x0006, 0x0006);
    cfg_write(0x05, 1, 0x04);
    assert_eq!(cfg_read(0x04, 1), 0x06);
    assert_eq!(cfg_read(0x04, 2) & 0x0400, 0x0400);
    cfg_write(0x53, 1, 0x80);
    assert_eq!(cfg_read(0x52, 2) & 0x8000, 0x8000);
    cfg_write(0x53, 1, 0xC0);
    assert_eq!(cfg_read(0x53, 1) & 0xC0, 0xC0);
    cfg_write(0x52, 1, 0x03);
    assert_eq!(cfg_read(0x53, 1) & 0xC0, 0xC0);
    reset();
}

#[test]
fn admin_queue_size_and_iv_reject_overflow() {
    setup();
    let mut disk = vec![0u8; 4096];
    let mut g = Guest::new(0x30000, 0x20000);
    let base = g.base;
    bring_up(&mut g, &mut disk);
    let cq_base = base + 0x5000;
    submit_admin(&mut g, 0, 0x05, 1, 0, cq_base, 0, (0xFFFF << 16) | 1, 1, 0);
    let (sct, sc, _, _, _) = cqe_status(&g, base + 0x2000, 0);
    assert_eq!((sct, sc), (1, 0x02));
    submit_admin(
        &mut g,
        1,
        0x05,
        2,
        0,
        cq_base,
        0,
        (7 << 16) | 1,
        1 | (0x0100 << 16),
        0,
    );
    let (sct, sc, _, _, _) = cqe_status(&g, base + 0x2000, 1);
    assert_eq!((sct, sc), (1, 0x08));
    submit_admin(
        &mut g,
        2,
        0x01,
        3,
        0,
        base + 0x6000,
        0,
        (0xFFFF << 16) | 1,
        1 | (1 << 16),
        0,
    );
    let (sct, sc, _, _, _) = cqe_status(&g, base + 0x2000, 2);
    assert_eq!((sct, sc), (1, 0x02));
    clear_test_disk();
    reset();
}

#[test]
fn admin_log_numdu_and_lpo_bounds() {
    setup();
    let mut disk = vec![0u8; 4096];
    let mut g = Guest::new(0x40000, 0x20000);
    let base = g.base;
    bring_up(&mut g, &mut disk);
    let data = base + 0x4000;
    g.put(data, &[0xA5; 512]);
    submit_admin(&mut g, 0, 0x02, 1, 0, data, 0, 0x02, 1, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 0).1, 0);
    assert_eq!(&g.get(data, 3)[1..3], &[0x2C, 0x01]);
    assert_eq!(g.get(data, 8)[4], 0);
    let asq = base + 0x1000;
    put_sqe(
        &mut g,
        asq,
        1,
        0x02,
        2,
        0,
        data,
        0,
        0x02 | (127 << 16),
        0,
        4096,
    );
    mmio_w(0x1000, 4, 2);
    let t = g.translate();
    assert_eq!(drain_sq(0, t), DrainOutcome::Done);
    assert_eq!(cqe_status(&g, base + 0x2000, 1).1, 0x02);
    clear_test_disk();
    reset();
}

#[test]
fn msix_routes_to_the_destination_vcpu_and_flushes_function_mask() {
    setup();
    let slot = slot::current();
    slot::set_vcpus(2);
    slot::set_vcpu_up(slot, 1, true);
    let mut disk = vec![0u8; 4096];
    let mut g = Guest::new(0x50000, 0x20000);
    bring_up(&mut g, &mut disk);
    create_io(&mut g);
    cfg_write(0x52, 2, 0x8000);
    mmio_w(0x2000, 8, 0xFEE0_1000);
    mmio_w(0x2008, 4, 0x41);
    mmio_w(0x200C, 4, 0);
    submit_io(&mut g, 0, 0x00, 1, 1, 0, 0, 0, 1);
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x41), "vCPU 0");
    assert!(slot::with_vcpu(slot, 1, || {
        crate::devices::lapic_virt::has_irr_vec(0x41)
    }));
    mmio_w(0x100C, 4, 1);

    crate::devices::lapic_virt::reset();
    cfg_write(0x52, 2, 0xC000);
    mmio_w(0x2000, 8, 0xFEE0_0000);
    submit_io(&mut g, 1, 0x00, 2, 1, 0, 0, 0, 1);
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x41));
    assert_eq!(pba() & 1, 1);
    cfg_write(0x52, 2, 0x8000);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x41));
    assert_eq!(pba() & 1, 0);

    crate::devices::lapic_virt::reset();
    mmio_w(0x100C, 4, 2);
    mmio_w(0x2008, 8, 0x1_0000_0041);
    submit_io(&mut g, 2, 0x00, 3, 1, 0, 0, 0, 1);
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x41));
    assert_eq!(pba() & 1, 1);
    mmio_w(0x2008, 8, 0x41);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x41));
    assert_eq!(pba() & 1, 0);

    crate::devices::lapic_virt::reset();
    mmio_w(0x100C, 4, 3);
    mmio_w(0x2000, 8, 0x0001_0000_FEE0_0000);
    submit_io(&mut g, 3, 0x00, 4, 1, 0, 0, 0, 1);
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x41));

    slot::set_vcpu_up(slot, 1, false);
    slot::set_vcpus(1);
    clear_test_disk();
    reset();
}

#[test]
fn stornvme_identify_queues_doorbells_and_log_pages() {
    setup();
    enable();
    assert_eq!(mmio_r(0x00, 4) & 0xFFFF, 0x00FF);
    let mut disk = vec![0u8; 4096];
    let mut g = Guest::new(0x1_0000_0000, 0x20000);
    let base = g.base;
    bring_up(&mut g, &mut disk);
    let data = base + 0x4000;
    submit_admin(&mut g, 0, 0x06, 1, 0, data, 0, 0x01, 0, 0);
    let id = g.get(data, 4096);
    assert_eq!(id[111], 1);
    assert_eq!(id[261], 0x06);
    assert_eq!(id[262], 3);

    let cq_base = base + 0x5000;
    submit_admin(&mut g, 1, 0x05, 2, 0, cq_base, 0, (127 << 16) | 1, 1, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 1).1, 0);

    submit_admin(&mut g, 2, 0x02, 3, 0, data, 0, 0x04 | (1023 << 16), 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 2).1, 0);
    assert_eq!(g.get(data, 16), vec![0u8; 16]);

    submit_admin(&mut g, 3, 0x02, 4, 0, data, 0, 0x05 | (1023 << 16), 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 3).1, 0);
    let effects = g.get(data, 2048);
    for opc in [0x00usize, 0x01, 0x02, 0x04, 0x05, 0x06, 0x08, 0x09, 0x0A, 0x0C, 0x18] {
        assert_eq!(effects[opc * 4] & 1, 1, "admin {opc:#x}");
    }
    assert_eq!(effects[0x03 * 4] & 1, 0);
    for opc in [0x00usize, 0x01, 0x02] {
        assert_eq!(effects[1024 + opc * 4] & 1, 1, "io {opc:#x}");
    }

    g.put(data, &[0xA5; 64]);
    submit_admin(&mut g, 4, 0x02, 5, 0, data, 0, 0x06 | (1023 << 16), 0, 0);
    assert_eq!(cqe_status(&g, base + 0x2000, 4).1, 0);
    assert_eq!(g.get(data, 64), vec![0u8; 64]);

    assert_eq!(mmio_w(0x1000, 2, 5), Some(0));
    clear_test_disk();
    reset();
}

#[test]
fn unaligned_doorbell_write_leaves_cq_head() {
    setup();
    let mut disk = vec![0u8; 4096];
    let mut g = Guest::new(0x1_0000_0000, 0x20000);
    bring_up(&mut g, &mut disk);
    let before = with_nvme(|n| n.cq[0].head);
    assert_eq!(mmio_w(0x1002, 2, 3), None);
    assert_eq!(with_nvme(|n| n.cq[0].head), before);
    assert_eq!(mmio_w(0x1006, 2, 3), None);
    assert_eq!(with_nvme(|n| n.cq[0].head), before);
    clear_test_disk();
    reset();
}

fn msix_sse_w(off: u32, size: u8, val: u128) -> Option<u16> {
    mmio_write_sse(bar() + u64::from(off), size, val)
}

fn msix_sse_r(off: u32, size: u8) -> u128 {
    mmio_read_sse(bar() + u64::from(off), size)
}

#[test]
fn msix_table_sse_and_partial_writes_flush_pending() {
    setup();
    let mut disk = vec![0u8; 4096];
    let mut g = Guest::new(0x1_0000_0000, 0x20000);
    bring_up(&mut g, &mut disk);
    create_io(&mut g);
    cfg_write(0x52, 2, 0x8000);

    let mut entry = 0u128;
    entry |= 0xFEE0_0000;
    entry |= u128::from(0x41u32) << 64;
    entry |= 1u128 << 96;
    assert_eq!(msix_sse_w(0x2000, 16, entry), None);
    assert_eq!(msix_sse_r(0x2000, 16), entry);
    submit_io(&mut g, 0, 0x00, 1, 1, 0, 0, 0, 1);
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x41));
    assert_eq!(mmio_r(0x3000, 4) & 1, 1);
    entry &= !(1u128 << 96);
    assert_eq!(msix_sse_w(0x2000, 16, entry), None);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x41));
    assert_eq!(mmio_r(0x3000, 4) & 1, 0);

    crate::devices::lapic_virt::reset();
    mmio_w(0x100C, 4, 1);
    mmio_w(0x2004, 8, 0x41u64 << 32);
    mmio_w(0x200C, 1, 1);
    submit_io(&mut g, 1, 0x00, 2, 1, 0, 0, 0, 1);
    assert_eq!(mmio_r(0x3000, 4) & 1, 1);
    mmio_w(0x200C, 1, 0);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x41));

    mmio_w(0x2001, 2, 0x00E0);
    assert_eq!(mmio_r(0x2000, 4) & 0x00FF_FF00, 0x0000_E000);
    mmio_w(0x2008, 4, 0x41);
    assert_eq!(mmio_r(0x2008, 4), 0x41);

    clear_test_disk();
    reset();
}

#[test]
fn msix_enable_flushes_pending_unmasked_vector() {
    setup();
    let mut disk = vec![0u8; 4096];
    let mut g = Guest::new(0x1_0000_0000, 0x20000);
    bring_up(&mut g, &mut disk);
    cfg_write(0x52, 2, 0);
    mmio_w(0x2000, 8, 0xFEE0_0000);
    mmio_w(0x2008, 4, 0x41);
    mmio_w(0x200C, 1, 0);
    with_nvme(|n| n.pba = 1);
    assert!(!crate::devices::lapic_virt::has_irr_vec(0x41));
    cfg_write(0x52, 2, 0x8000);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x41));
    assert_eq!(mmio_r(0x3000, 4) & 1, 0);
    clear_test_disk();
    reset();
}

#[test]
fn p3a_async_qd_flush_and_reset() {
    setup();
    crate::mgmt::megaraid::perc_async_test_disarm();
    crate::mgmt::megaraid::perc_async_test_arm();
    let mut disk = vec![0u8; 128 * 1024];
    for (i, b) in disk.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    crate::mgmt::megaraid::perc_async_test_set_backing(&mut disk);
    crate::mgmt::megaraid::perc_async_test_set_extent(
        crate::mgmt::megaraid::PERC_IMAGE_BYTES,
        disk.len() as u64,
    );
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let base = g.base;
    bring_up(&mut g, &mut disk);
    create_io(&mut g);
    cfg_write(0x52, 2, 0x8000);
    mmio_w(0x2000, 8, 0xFEE0_0000);
    mmio_w(0x2008, 4, 0x41);
    mmio_w(0x200C, 1, 0);

    let buf0 = base + 0x8000;
    let buf1 = base + 0x9000;
    put_sqe(&mut g, base + 0x6000, 0, 0x02, 11, 1, buf0, 0, 0, 0, 0);
    put_sqe(&mut g, base + 0x6000, 1, 0x02, 12, 1, buf1, 0, 1, 0, 0);
    assert_eq!(mmio_w(0x1008, 4, 2), Some(1));
    assert_eq!(drain_sq(1, g.translate()), DrainOutcome::Done);
    assert_eq!(cq_tail(1), 0);

    crate::mgmt::megaraid::perc_async_test_complete(1, true);
    assert!(has_completed_inflight(0));
    assert!(poll_completions(&g.translate()));
    assert_eq!(cq_tail(1), 1);
    let (_sct, sc, _phase, cid, _) = cqe_status(&g, base + 0x5000, 0);
    assert_eq!(sc, 0);
    assert_eq!(cid, 12);
    assert_eq!(g.get(buf1, 512), disk[512..1024]);
    assert!(crate::devices::lapic_virt::has_irr_vec(0x41));

    crate::mgmt::megaraid::perc_async_test_complete(0, true);
    assert!(poll_completions(&g.translate()));
    assert_eq!(cq_tail(1), 2);
    assert_eq!(g.get(buf0, 512), disk[0..512]);

    g.put(buf0, &disk[0..512]);
    put_sqe(&mut g, base + 0x6000, 2, 0x01, 13, 1, buf0, 0, 2, 0, 0);
    assert_eq!(mmio_w(0x1008, 4, 3), Some(1));
    assert_eq!(drain_sq(1, g.translate()), DrainOutcome::Done);
    assert_eq!(cq_tail(1), 2);
    crate::mgmt::megaraid::perc_async_test_complete(0, true);
    put_sqe(&mut g, base + 0x6000, 3, 0x00, 14, 1, 0, 0, 0, 0, 0);
    assert_eq!(mmio_w(0x1008, 4, 4), Some(1));
    assert_eq!(drain_sq(1, g.translate()), DrainOutcome::Done);
    assert_eq!(cqe_status(&g, base + 0x5000, 2).3, 13);
    assert_eq!(cqe_status(&g, base + 0x5000, 3).3, 14);

    let before = g.get(buf1, 16);
    put_sqe(&mut g, base + 0x6000, 4, 0x02, 15, 1, buf1, 0, 3, 0, 0);
    assert_eq!(mmio_w(0x1008, 4, 5), Some(1));
    assert_eq!(drain_sq(1, g.translate()), DrainOutcome::Done);
    reset_runtime();
    crate::mgmt::megaraid::perc_async_test_complete(0, true);
    let _ = poll_completions(&g.translate());
    assert_eq!(g.get(buf1, 16), before);
    crate::mgmt::megaraid::perc_async_reap_orphans();
    assert_eq!(crate::mgmt::megaraid::perc_async_test_free_count(), 32);

    clear_test_disk();
    crate::mgmt::megaraid::perc_async_test_disarm();
    reset();
}

fn cqe_sqhd(g: &Guest, acq: u64, idx: u16) -> u16 {
    let raw = g.get(acq + u64::from(idx) * 16, 16);
    u16::from_le_bytes(raw[8..10].try_into().unwrap())
}

#[test]
fn p3a_nvme_inflight_cap_and_sqhd_order() {
    setup();
    crate::mgmt::megaraid::perc_async_test_disarm();
    crate::mgmt::megaraid::perc_async_test_arm();
    let mut disk = vec![0u8; 128 * 1024];
    crate::mgmt::megaraid::perc_async_test_set_backing(&mut disk);
    crate::mgmt::megaraid::perc_async_test_set_extent(
        crate::mgmt::megaraid::PERC_IMAGE_BYTES,
        disk.len() as u64,
    );
    let mut g = Guest::new(0x1_0000_0000, 0x20000);
    let base = g.base;
    bring_up(&mut g, &mut disk);
    let cq_base = base + 0x5000;
    let sq_base = base + 0x8000;
    submit_admin(&mut g, 0, 0x05, 1, 0, cq_base, 0, (63 << 16) | 1, 1 | 2, 0);
    submit_admin(
        &mut g,
        1,
        0x01,
        2,
        0,
        sq_base,
        0,
        (63 << 16) | 1,
        1 | (1 << 16),
        0,
    );
    mmio_w(0x1004, 4, 2);

    for i in 0..32u16 {
        let buf = base + 0x10000 + u64::from(i) * 512;
        put_sqe(&mut g, sq_base, i, 0x02, 100 + i, 1, buf, 0, u32::from(i), 0, 0);
    }
    assert_eq!(mmio_w(0x1008, 4, 32), Some(1));
    assert_eq!(drain_sq(1, g.translate()), DrainOutcome::Done);
    assert_eq!(cq_tail(1), 0);
    let c0 = crate::mgmt::megaraid::perc_async_test_port_c0_writes();
    let buf = base + 0x10000 + 32 * 512;
    put_sqe(&mut g, sq_base, 32, 0x02, 200, 1, buf, 0, 32, 0, 0);
    assert_eq!(mmio_w(0x1008, 4, 33), Some(1));
    assert_eq!(drain_sq(1, g.translate()), DrainOutcome::Done);
    assert_eq!(crate::mgmt::megaraid::perc_async_test_port_c0_writes(), c0);
    assert_eq!(crate::mgmt::megaraid::perc_async_test_orphan_count(), 0);

    for slot in 0..32u8 {
        crate::mgmt::megaraid::perc_async_test_complete(slot, true);
    }
    let _ = poll_completions(&g.translate());
    clear_test_disk();
    crate::mgmt::megaraid::perc_async_test_disarm();
    reset();

    setup();
    crate::mgmt::megaraid::perc_async_test_arm();
    let mut disk = vec![0x11u8; 8192];
    crate::mgmt::megaraid::perc_async_test_set_backing(&mut disk);
    crate::mgmt::megaraid::perc_async_test_set_extent(
        crate::mgmt::megaraid::PERC_IMAGE_BYTES,
        disk.len() as u64,
    );
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let base = g.base;
    bring_up(&mut g, &mut disk);
    create_io(&mut g);
    let buf0 = base + 0x8000;
    let buf1 = base + 0x9000;
    put_sqe(&mut g, base + 0x6000, 0, 0x02, 1, 1, buf0, 0, 0, 0, 0);
    put_sqe(&mut g, base + 0x6000, 1, 0x02, 2, 1, buf1, 0, 1, 0, 0);
    assert_eq!(mmio_w(0x1008, 4, 2), Some(1));
    assert_eq!(drain_sq(1, g.translate()), DrainOutcome::Done);
    crate::mgmt::megaraid::perc_async_test_complete(1, true);
    assert!(poll_completions(&g.translate()));
    assert_eq!(cqe_status(&g, base + 0x5000, 0).3, 2);
    assert_eq!(cqe_sqhd(&g, base + 0x5000, 0), 2);
    crate::mgmt::megaraid::perc_async_test_complete(0, true);
    assert!(poll_completions(&g.translate()));
    assert_eq!(cqe_status(&g, base + 0x5000, 1).3, 1);
    assert_eq!(cqe_sqhd(&g, base + 0x5000, 1), 2);

    clear_test_disk();
    crate::mgmt::megaraid::perc_async_test_disarm();
    reset();
}

#[test]
fn b18_quota_defers_nvme_io_and_redrains_without_a_doorbell() {
    use crate::mgmt::guest_quota::{self as q, GuestQuota};
    setup();
    q::arm_for_test(0, GuestQuota { disk_iops: 10, ..GuestQuota::unlimited(7) });
    let mut disk = vec![0u8; 64 * 1024];
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let base = g.base;
    bring_up(&mut g, &mut disk);
    create_io(&mut g);
    let (buf, cq) = (base + 0x9000, base + 0x5000);
    g.put(buf, &[0x5A; 1024]);
    submit_io(&mut g, 0, 0x01, 10, 1, buf, 0, 0, 2);
    assert_eq!(cq_tail(1), 1);
    submit_io(&mut g, 1, 0x02, 11, 1, buf, 0, 0, 1);
    assert_eq!(cq_tail(1), 1, "held back, no completion");
    assert_eq!(q::live(0).get("disk_throttled"), 1);
    redrain_deferred(&g.translate());
    assert_eq!(cq_tail(1), 1);

    q::advance_ms_for_test(100);
    assert!(q::disk_wake(0));
    redrain_deferred(&g.translate());
    assert_eq!(cq_tail(1), 2);
    let (sct, sc, _, cid, _) = cqe_status(&g, cq, 1);
    assert_eq!((sct, sc, cid), (0, 0, 11));
    let m = q::live(0);
    assert_eq!((m.get("disk_wr_ops"), m.get("disk_wr_bytes")), (1, 1024));
    assert_eq!((m.get("disk_rd_ops"), m.get("disk_rd_bytes")), (1, 512));

    // Clearing the quota live releases the held command.
    submit_io(&mut g, 2, 0x02, 12, 1, buf, 0, 0, 1);
    assert_eq!(cq_tail(1), 2);
    q::put(GuestQuota::unlimited(7)).unwrap();
    redrain_deferred(&g.translate());
    assert_eq!(cq_tail(1), 3);
    q::reset_for_test();
    clear_test_disk();
    reset();
}

#[test]
fn b16_restore_rearms_a_deferred_command_for_redrain() {
    use crate::mgmt::guest_quota::{self as q, GuestQuota};
    setup();
    q::arm_for_test(0, GuestQuota { disk_iops: 10, ..GuestQuota::unlimited(7) });
    let mut disk = vec![0u8; 64 * 1024];
    let mut g = Guest::new(0x1_0000_0000, 0x40000);
    let base = g.base;
    bring_up(&mut g, &mut disk);
    create_io(&mut g);
    let (buf, cq) = (base + 0x9000, base + 0x5000);
    submit_io(&mut g, 0, 0x02, 10, 1, buf, 0, 0, 1);
    assert_eq!(cq_tail(1), 1);
    submit_io(&mut g, 1, 0x02, 11, 1, buf, 0, 0, 1);
    assert_eq!(cq_tail(1), 1, "held back, no completion");
    assert!(q::needs_tick(0));
    let throttled = q::live(0).get("disk_throttled");

    let mut rec = vec![0u8; 16 * 1024];
    let n = snapshot_save(&mut rec).expect("capture");
    assert!(snapshot_restore(&rec[..n]));
    assert!(q::needs_tick(0), "the restored queue still holds the deferred command");
    assert_eq!(q::live(0).get("disk_throttled"), throttled, "re-arming is not a new throttle");

    redrain_deferred(&g.translate());
    assert_eq!(cq_tail(1), 1, "still held until the quota refills");
    q::advance_ms_for_test(100);
    assert!(q::disk_wake(0));
    redrain_deferred(&g.translate());
    assert_eq!(cq_tail(1), 2, "served without a new doorbell");
    let (sct, sc, _, cid, _) = cqe_status(&g, cq, 1);
    assert_eq!((sct, sc, cid), (0, 0, 11));
    q::reset_for_test();
    clear_test_disk();
    reset();
}
