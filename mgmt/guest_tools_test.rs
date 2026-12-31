use super::*;
use crate::guest::slot::with_slot;
use crate::mgmt::api::RestMethod;
use crate::mgmt::guest_catalog::{guest_catalog_rest, GuestCatalogHttp};
use crate::mgmt::megaraid::IRON_LD1_BYTES;
use crate::mgmt::perc_boot_choice::clear_perc_spa_choice_for_test;
use crate::mgmt::{disk_clone, disk_store, guest_cpu};

const EXPECTED: [(&str, u32, &[u8]); 6] = [
    ("install-linux.sh", 0o555, include_bytes!("../tools/guest-agent/install-linux.sh")),
    ("raynu-guest-agent.py", 0o755, include_bytes!("../tools/guest-agent/raynu-guest-agent.py")),
    ("raynu-guest-agent.service", 0o644, include_bytes!("../tools/guest-agent/raynu-guest-agent.service")),
    ("install-windows.ps1", 0o644, include_bytes!("../tools/guest-agent/install-windows.ps1")),
    ("raynu-guest-agent.ps1", 0o644, include_bytes!("../tools/guest-agent/raynu-guest-agent.ps1")),
    ("README.txt", 0o644, README),
];

fn image() -> Vec<u8> {
    let mut img = vec![0u8; TOOLS_ISO_BYTES];
    assert!(read_sectors(0, &mut img));
    img
}

fn block(img: &[u8], lba: usize) -> &[u8] {
    &img[lba * 2048..(lba + 1) * 2048]
}

fn le32(b: &[u8], at: usize) -> usize {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

fn be32(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

fn both32(b: &[u8], at: usize) -> usize {
    assert_eq!(le32(b, at), be32(b, at + 4));
    le32(b, at)
}

fn ucs2(b: &[u8]) -> String {
    let units: Vec<u16> = b.chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
    String::from_utf16(&units).unwrap()
}

fn records(dir: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < dir.len() && dir[at] != 0 {
        let len = dir[at] as usize;
        assert!(len >= 34 && len % 2 == 0);
        out.push(&dir[at..at + len]);
        at += len;
    }
    out
}

fn ident(rec: &[u8]) -> &[u8] {
    &rec[33..33 + rec[32] as usize]
}

fn system_use(rec: &[u8]) -> Vec<&[u8]> {
    let n = rec[32] as usize;
    let mut at = 33 + n + (n + 1) % 2;
    let mut out = Vec::new();
    while at + 4 <= rec.len() {
        let len = rec[at + 2] as usize;
        assert!(len >= 4 && rec[at + 3] == 1);
        out.push(&rec[at..at + len]);
        at += len;
    }
    out
}

fn susp<'a>(rec: &'a [u8], sig: &[u8; 2]) -> Option<&'a [u8]> {
    system_use(rec).into_iter().find(|e| &e[..2] == sig)
}

fn content<'a>(img: &'a [u8], rec: &[u8]) -> &'a [u8] {
    let at = both32(rec, 2) * 2048;
    &img[at..at + both32(rec, 10)]
}

fn check_path_tables(img: &[u8], desc: &[u8]) -> usize {
    let root = both32(desc, 158);
    assert_eq!(both32(desc, 80), TOOLS_ISO_BLOCKS as usize);
    assert_eq!(both32(desc, 132), 10);
    assert_eq!(desc[881], 1);
    let l = block(img, le32(desc, 140));
    let m = block(img, be32(desc, 148));
    assert_eq!((l[0], le32(l, 2), l[6]), (1, root, 1));
    assert_eq!((m[0], be32(m, 2), m[7]), (1, root, 1));
    root
}

#[test]
fn layout_fits_the_fixed_image() {
    assert!(used_blocks() <= TOOLS_ISO_BLOCKS);
    assert_eq!(TOOLS_ISO_BYTES, 96 * 1024);
    assert_eq!(TOOLS_ISO_SECTORS, 192);
    assert!((300..600).contains(&README.len()), "{}", README.len());
    let readme = core::str::from_utf8(README).unwrap();
    assert!(readme.contains("sudo mount -o ro /dev/disk/by-label/RAYNUTOOLS /mnt && sudo bash /mnt/install-linux.sh"));
    assert!(readme.contains("powershell -ExecutionPolicy Bypass -File D:\\install-windows.ps1"));
}

#[test]
fn descriptors_name_raynutools_and_carry_no_boot_record() {
    let img = image();
    assert!(img[..16 * 2048].iter().all(|&b| b == 0));
    let pvd = block(&img, 16);
    assert_eq!((pvd[0], &pvd[1..6], pvd[6]), (1, &b"CD001"[..], 1));
    assert_eq!(core::str::from_utf8(&pvd[40..72]).unwrap().trim_end(), "RAYNUTOOLS");
    let svd = block(&img, 17);
    assert_eq!((svd[0], &svd[1..6], svd[6]), (2, &b"CD001"[..], 1));
    assert_eq!(&svd[88..91], b"%/E");
    assert_eq!(ucs2(&svd[40..72]).trim_end(), "RAYNUTOOLS");
    let term = block(&img, 18);
    assert_eq!((term[0], &term[1..6], term[6]), (0xFF, &b"CD001"[..], 1));
    assert!(!img.windows(23).any(|w| w == b"EL TORITO SPECIFICATION"));
    assert!(crate::mgmt::el_torito::parse_el_torito(&img).is_err());
}

#[test]
fn rock_ridge_resolves_every_file() {
    let img = image();
    let root = check_path_tables(&img, block(&img, 16));
    let recs = records(block(&img, root));
    assert_eq!(recs.len(), 8);
    assert_eq!(&susp(recs[0], b"SP").unwrap()[4..7], &[0xBE, 0xEF, 0]);
    for rec in &recs[..2] {
        assert_eq!(rec[25], 2);
        assert!(susp(rec, b"RR").is_some());
        assert_eq!(both32(susp(rec, b"PX").unwrap(), 4), 0o040555);
    }
    for pair in recs[2..].windows(2) {
        assert!(ident(pair[0]) < ident(pair[1]));
    }
    for (name, mode, data) in EXPECTED {
        let rec = recs[2..]
            .iter()
            .find(|r| &susp(r, b"NM").unwrap()[5..] == name.as_bytes())
            .unwrap_or_else(|| panic!("{name} missing"));
        assert_eq!(susp(rec, b"RR").unwrap()[4], 0x09);
        assert_eq!(both32(susp(rec, b"PX").unwrap(), 4), (0o100000 | mode) as usize);
        assert_eq!(content(&img, rec), data, "{name}");
    }
}

#[test]
fn joliet_resolves_every_file() {
    let img = image();
    let root = check_path_tables(&img, block(&img, 17));
    let recs = records(block(&img, root));
    assert_eq!(recs.len(), 8);
    assert_eq!((ident(recs[0]), ident(recs[1])), (&[0u8][..], &[1u8][..]));
    for (name, _, data) in EXPECTED {
        let rec = recs[2..]
            .iter()
            .find(|r| ucs2(ident(r)) == name)
            .unwrap_or_else(|| panic!("{name} missing"));
        assert_eq!(content(&img, rec), data, "{name}");
    }
}

#[test]
fn both_roots_are_in_ascending_identifier_order() {
    let img = image();
    for desc in [16, 17] {
        let root = both32(block(&img, desc), 158);
        let recs = records(block(&img, root));
        assert_eq!(recs.len(), 8);
        for pair in recs[2..].windows(2) {
            assert!(ident(pair[0]) < ident(pair[1]), "descriptor {desc}");
        }
    }
    let pvd = records(block(&img, both32(block(&img, 16), 158)));
    assert_eq!(ident(pvd[2]), b"INSTLNX.SH;1");
    assert_eq!(ident(pvd[7]), b"README.TXT;1");
    let joliet = records(block(&img, both32(block(&img, 17), 158)));
    let names: Vec<String> = joliet[2..].iter().map(|r| ucs2(ident(r))).collect();
    assert_eq!(
        names,
        [
            "README.txt",
            "install-linux.sh",
            "install-windows.ps1",
            "raynu-guest-agent.ps1",
            "raynu-guest-agent.py",
            "raynu-guest-agent.service",
        ]
    );
}

#[test]
fn joliet_padding_keeps_ucs2_pairs_aligned() {
    let img = image();
    let svd = block(&img, 17);
    for range in [8..72, 190..702] {
        for pair in svd[range].chunks(2) {
            assert!(pair[0] == 0 && (0x20..0x7F).contains(&pair[1]), "{pair:?}");
        }
    }
    assert!(svd[702..813].iter().all(|&b| b == 0));
    let pvd = block(&img, 16);
    assert!(pvd[8..40].iter().chain(&pvd[190..813]).all(|&b| b == b' '));
}

#[test]
fn reads_handle_edges_and_refuse_out_of_range() {
    let img = image();
    let mut sec = [0u8; 512];
    assert!(read_sectors(TOOLS_ISO_SECTORS - 1, &mut sec));
    assert!(!read_sectors(TOOLS_ISO_SECTORS, &mut sec));
    assert!(!read_sectors(u64::MAX, &mut sec));
    assert!(!read_sectors(u64::MAX / 512, &mut sec));
    assert!(!read_sectors(0, &mut [0u8; 100]));
    assert!(!read_sectors(0, &mut []));
    assert!(!read_sectors(TOOLS_ISO_SECTORS - 1, &mut [0u8; 1024]));

    let mut two = [0u8; 4096];
    assert!(read_cd_bytes(16 * 2048, &mut two));
    assert_eq!(&two[..], &img[16 * 2048..18 * 2048]);
    assert!(read_cd_bytes(16 * 2048 + 700, &mut two));
    assert_eq!(&two[..], &img[16 * 2048 + 700..18 * 2048 + 700]);
    let end = TOOLS_ISO_BYTES as u64;
    assert!(read_cd_bytes(end - 4096, &mut two));
    assert!(!read_cd_bytes(end - 4095, &mut two));
    assert!(!read_cd_bytes(end, &mut two));
    assert!(!read_cd_bytes(u64::MAX - 1, &mut two));
    assert!(!read_cd_bytes(0, &mut []));
}

#[test]
fn armed_table_and_slot_state() {
    reset_for_test();
    assert!(arm(0));
    assert!(arm(0));
    for off in 1..ARMED_MAX as u64 {
        assert!(arm(off));
    }
    assert!(!arm(1000));
    disarm(0);
    assert!(!is_armed(0));
    forget(1);
    assert!(!is_armed(1));
    with_slot(2, || {
        arm_for_slot(2);
        assert!(slot_mounted());
    });
    assert!(slot_mounted_at(2) && !slot_mounted_at(0) && !slot_mounted_at(MAX_GUESTS));
    clear_slot(2);
    clear_slot(MAX_GUESTS);
    assert!(!slot_mounted_at(2));
    assert!(is_armed(2), "leaving a slot keeps the disk armed");
    reset_for_test();
}

fn rest(method: RestMethod, path: &str) -> (u16, String) {
    match guest_catalog_rest(method, path, true) {
        GuestCatalogHttp::Ready { status, body, len, .. } => {
            (status, String::from_utf8(body[..len].to_vec()).unwrap())
        }
        GuestCatalogHttp::Unauthorized => (401, String::new()),
        GuestCatalogHttp::BadMethod => (400, String::new()),
        GuestCatalogHttp::NotMine => (0, String::new()),
    }
}

fn tools(off: u64, verb: &str) -> (u16, String) {
    rest(RestMethod::Post, &format!("/perc/guests/disk/{off}/tools/{verb}"))
}

fn reply(mounted: bool, live: bool, pending: bool) -> (u16, String) {
    (
        200,
        format!("{{\"ok\":true,\"mounted\":{mounted},\"live\":{live},\"pending_reboot\":{pending}}}"),
    )
}

fn setup() -> u64 {
    teardown();
    crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(true);
    disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
    disk_store::carve(10240).unwrap().spare_off
}

fn teardown() {
    reset_for_test();
    crate::mgmt::guest_snap::reset_for_test();
    disk_clone::reset_for_test();
    disk_store::reset_for_test();
    clear_perc_spa_choice_for_test();
    crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(false);
}

fn launch(off: u64) -> usize {
    let (status, body) = rest(RestMethod::Post, &format!("/perc/guests/disk/{off}/start"));
    assert_eq!(status, 200, "{body}");
    let slot = crate::mgmt::guest_slots::slot_of_row(off).unwrap();
    with_slot(slot, arm_for_launch);
    slot
}

#[test]
fn rest_validates_and_toggles_a_stopped_disk() {
    let off = setup();
    for verb in ["mount", "unmount"] {
        let path = format!("/perc/guests/disk/{off}/tools/{verb}");
        assert_eq!(guest_catalog_rest(RestMethod::Post, &path, false), GuestCatalogHttp::Unauthorized);
        assert_eq!(rest(RestMethod::Get, &path).0, 400);
        assert_eq!(rest(RestMethod::Post, &format!("/perc/guests/disk/x1/tools/{verb}")).0, 400);
        assert_eq!(tools(off + 512, verb).0, 404);
    }
    assert!(!rest(RestMethod::Get, "/perc/guests").1.contains("\"tools\""));
    assert_eq!(tools(off, "mount"), reply(true, false, false));
    assert!(rest(RestMethod::Get, "/perc/guests").1.contains("\"tools\":true"));
    assert_eq!(tools(off, "unmount"), reply(false, false, false));
    assert!(!rest(RestMethod::Get, "/perc/guests").1.contains("\"tools\""));

    crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(false);
    assert_eq!(tools(0, "mount").0, 404);
    crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(true);
    assert_eq!(tools(0, "mount"), reply(true, false, false));
    assert!(rest(RestMethod::Get, "/perc/guests").1.contains("\"tools\":true"));
    teardown();
}

#[test]
fn rest_refuses_tools_while_snapshotting() {
    let off = setup();
    assert!(arm(off));
    crate::mgmt::guest_snap::start_create(off, "x", false).unwrap();
    assert!(crate::mgmt::guest_snap::is_busy(off));
    for verb in ["mount", "unmount"] {
        let (status, body) = tools(off, verb);
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("snapshotting"), "{body}");
    }
    assert!(is_armed(off), "a refused mount leaves the disk armed");
    teardown();
}

#[test]
fn rest_refuses_templates_and_clones_and_forgets_them() {
    let off = setup();
    assert!(arm(off));
    disk_store::set_template(off, true).unwrap();
    assert!(!is_armed(off));
    let (status, body) = tools(off, "mount");
    assert!(status == 409 && body.contains("template"), "{body}");
    disk_store::set_template(off, false).unwrap();

    assert!(arm(off));
    let (dst, _) = disk_clone::start_clone(off, None).unwrap();
    assert!(!is_armed(off), "clone start forgets the source");
    for o in [off, dst] {
        let (status, body) = tools(o, "mount");
        assert!(status == 409 && body.contains("cloning"), "{body}");
    }
    assert!(arm(dst));
    assert!(disk_clone::cancel_clone());
    assert!(!is_armed(dst), "clone cleanup forgets the destination");

    assert!(arm(off));
    disk_store::delete_disk(off).unwrap();
    assert!(!is_armed(off), "delete forgets the disk");
    teardown();
}

#[test]
fn running_linux_guest_takes_the_change_on_reboot() {
    let off = setup();
    let slot = launch(off);
    assert!(!slot_mounted_at(slot));
    assert!(rest(RestMethod::Get, "/perc/guests").1.contains(&format!("\"slot\":{slot}")));
    assert_eq!(tools(off, "mount"), reply(true, false, true));
    assert!(!slot_mounted_at(slot));
    with_slot(slot, arm_for_launch);
    assert!(slot_mounted_at(slot));
    assert_eq!(tools(off, "mount"), reply(true, false, false));
    assert_eq!(tools(off, "unmount"), reply(false, false, true));
    assert!(slot_mounted_at(slot));
    with_slot(slot, arm_for_launch);
    assert!(!slot_mounted_at(slot));
    teardown();
}

#[test]
fn running_windows_guest_changes_live_once_the_tray_exists() {
    use crate::devices::{guest_hyperv, ide_cdrom};
    let off = setup();
    guest_cpu::save_profile(off, 1, true, 4096).unwrap();
    let slot = launch(off);
    with_slot(slot, guest_hyperv::enable);
    assert_eq!(tools(off, "mount"), reply(true, false, true));
    with_slot(slot, || {
        arm_for_launch();
        assert!(ide_cdrom::present_tools());
    });
    assert_eq!(tools(off, "unmount"), reply(false, true, false));
    assert!(!slot_mounted_at(slot));
    assert_eq!(tools(off, "mount"), reply(true, true, false));
    assert!(slot_mounted_at(slot));
    clear_slot(slot);
    assert!(!ide_cdrom::tools_tray_visible(slot));
    with_slot(slot, || {
        guest_hyperv::reset();
        ide_cdrom::reset();
        guest_cpu::remove(off);
        guest_cpu::on_accepted_start(off);
    });
    teardown();
}

#[test]
fn launch_and_leave_paths_are_wired() {
    let launch = include_str!("../vmx/guest_uefi/launch.rs");
    let body = launch
        .split_once("fn apply_profile_for_start()")
        .unwrap()
        .1
        .split_once("pub fn reset_limit")
        .unwrap()
        .0;
    let arm_at = body.find("guest_tools::arm_for_launch()").unwrap();
    let lib = body.find("ide_cdrom::present_library()").unwrap();
    let cd = body.find("ide_cdrom::present_tools()").unwrap();
    assert!(arm_at < lib && lib < cd);
    assert!(body.contains("guest_virtio_blk::sync_tools_iso()"));
    let sched = include_str!("../vmx/guest_sched.rs");
    let left = sched.split_once("fn on_guest_left()").unwrap().1;
    assert!(left.contains("guest_tools::clear_slot(cur)"));
}
