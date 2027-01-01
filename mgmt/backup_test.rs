use super::*;
use crate::mgmt::api::RestMethod;
use crate::mgmt::disk_store;
use crate::mgmt::megaraid::{self, HIGH_META_RESERVE, IRON_LD1_BYTES, LAB_SPARE_BYTES};
use sha2::{Digest, Sha256};

const GIB: u64 = 1 << 30;

struct Rig;

impl Rig {
    fn new() -> Self {
        quiesce();
        megaraid::set_perc_image_boot_latched_for_test(true);
        disk_store::attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
        Rig
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        quiesce();
        megaraid::set_perc_image_boot_latched_for_test(false);
    }
}

fn quiesce() {
    crate::mgmt::guest_pause::reset_for_test();
    crate::mgmt::perc_boot_choice::clear_perc_spa_choice_for_test();
    crate::mgmt::disk_clone::reset_for_test();
    crate::mgmt::guest_snap::reset_for_test();
    crate::mgmt::thin_store::reset_for_test();
    disk_store::reset_for_test();
    for s in 0..crate::guest::slot::MAX_GUESTS {
        crate::guest::slot::set_on(s, false);
    }
    reset_for_test();
    let _ = take_audits();
}

fn sample() -> Config {
    let mut cfg = Config::empty();
    cfg.enabled = true;
    cfg.disk_off = 8192;
    cfg.interval_mins = 60;
    cfg.host_ip = [10, 99, 99, 10];
    cfg.port = 9000;
    cfg.path[..16].copy_from_slice(b"/backup/disk.raw");
    cfg.path_len = 16;
    cfg.token[..6].copy_from_slice(b"secret");
    cfg.token_len = 6;
    cfg.last_unix = 1_800_000_000;
    cfg.last_bytes = 4096;
    cfg.last_ok = true;
    cfg.last_sha256 = [0xab; 32];
    cfg
}

fn rest(method: RestMethod, path: &str, authed: bool, body: &str) -> (u16, String) {
    match backup_rest(method, path, authed, body) {
        BackupHttp::Ready { status, body, len, .. } => {
            (status, String::from_utf8(body[..len].to_vec()).unwrap())
        }
        BackupHttp::Unauthorized => (401, String::from("unauthorized")),
        BackupHttp::BadMethod => (400, String::from("bad request")),
        BackupHttp::NotMine => panic!("not mine {path}"),
    }
}

fn http(raw: &str) -> String {
    let mut out = vec![0u8; crate::mgmt::http::HTTP_RESPONSE_CAP];
    let n = crate::mgmt::http::handle_http_request(
        &mut crate::mgmt::VmTable::new(),
        &mut crate::mgmt::ImageTable::new(),
        &mut crate::mgmt::iso::IsoDeployPlan::empty(),
        &mut crate::mgmt::iso_install::InstallToDiskPlan::empty(),
        raw,
        &mut out,
    )
    .unwrap_or(0);
    String::from_utf8_lossy(&out[..n]).into_owned()
}

struct Mock {
    disk: Vec<u8>,
    up: bool,
    closed: bool,
    graceful: bool,
    aborted: bool,
    tx: Vec<u8>,
    rx: Vec<u8>,
    now: u64,
    send_cap: usize,
    reads: usize,
}

impl Mock {
    fn new(disk: Vec<u8>) -> Self {
        Self {
            disk,
            up: false,
            closed: false,
            graceful: false,
            aborted: false,
            tx: Vec::new(),
            rx: Vec::new(),
            now: 1_000,
            send_cap: SLICE,
            reads: 0,
        }
    }
}

impl ExportIo for Mock {
    fn connect(&mut self, _ip: [u8; 4], _port: u16) -> Result<(), &'static str> {
        self.up = true;
        Ok(())
    }
    fn is_up(&self) -> bool {
        self.up && !self.closed
    }
    fn send(&mut self, data: &[u8]) -> Result<usize, &'static str> {
        if !self.is_up() {
            return Err("reset");
        }
        let n = data.len().min(self.send_cap);
        self.tx.extend_from_slice(&data[..n]);
        Ok(n)
    }
    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, &'static str> {
        let n = buf.len().min(self.rx.len());
        buf[..n].copy_from_slice(&self.rx[..n]);
        self.rx.drain(..n);
        Ok(n)
    }
    fn peer_closed(&self) -> bool {
        self.closed
    }
    fn abort(&mut self) {
        self.up = false;
        self.closed = true;
        self.aborted = true;
        self.graceful = false;
    }
    fn close(&mut self) {
        self.up = false;
        self.closed = true;
        self.graceful = true;
        self.aborted = false;
    }
    fn read_disk(&mut self, _spare_off: u64, at: u64, buf: &mut [u8]) -> bool {
        let at = at as usize;
        if at + buf.len() > self.disk.len() {
            return false;
        }
        buf.copy_from_slice(&self.disk[at..at + buf.len()]);
        self.reads += 1;
        true
    }
    fn now_ms(&self) -> u64 {
        self.now
    }
}

fn arm_target(off: u64) {
    save_config(
        true,
        off,
        60,
        [10, 99, 99, 10],
        9000,
        b"/backup/disk.raw",
        Some(b"secret"),
    )
    .unwrap();
}

fn drive(io: &mut Mock, steps: usize) {
    for _ in 0..steps {
        if !is_running() {
            break;
        }
        tick_export(io);
        io.now = io.now.saturating_add(1);
    }
}

/// Drive until the PUT body is fully offered, then wait for the HTTP status.
fn drive_until_body(io: &mut Mock) {
    let mut idle = 0usize;
    for _ in 0..30_000 {
        if !is_running() {
            break;
        }
        let tx = io.tx.len();
        tick_export(io);
        io.now = io.now.saturating_add(1);
        if io.tx.len() == tx && io.reads > 0 && io.tx.len() > io.disk.len() {
            idle += 1;
            if idle > 3 {
                break;
            }
        } else {
            idle = 0;
        }
    }
}

#[test]
fn backup_lba_sits_five_below_the_seeds_and_overlaps_nothing() {
    use crate::mgmt::*;
    for bytes in [
        16 * GIB,
        16 * GIB + 512,
        LAB_SPARE_BYTES,
        IRON_LD1_BYTES,
        16 * 1024 * GIB,
    ] {
        let lba = backup_lba(bytes).unwrap();
        let seed = cloud_init::seed_lba(bytes).unwrap();
        assert_eq!(lba, seed - 5);
        assert_eq!(guest_name::name_lba(bytes), Some(seed - 4));
        assert!(lba < guest_name::name_lba(bytes).unwrap());
        assert!(lba > 0);
        let last = megaraid::spare_last_lba(bytes).unwrap();
        assert!(lba >= last + 1 - HIGH_META_RESERVE / 512);
        let fw = fw_update::fw_map(bytes).unwrap();
        assert!(fw.header_lba < lba);
        let fw_len = fw_update::SLOT_BYTES as u64 / 512;
        let spans = [
            ("name", guest_name::name_lba(bytes).unwrap(), 1),
            ("iscsi", iscsi_store::iscsi_lba(bytes).unwrap(), 1),
            ("seed", seed, cloud_init::SEED_TOTAL_SECTORS as u64),
            ("pin", guest_pin::pin_lba(bytes).unwrap(), 1),
            ("quota", guest_quota::quota_lba(bytes).unwrap(), 1),
            ("snap", guest_snap::snap_lba(bytes).unwrap(), 1),
            ("ports", port_roles::port_roles_lba(bytes).unwrap(), 1),
            ("idrac", megaraid::idrac_cfg_lba(bytes).unwrap(), 1),
            ("iso", megaraid::iso_meta_lba(bytes).unwrap(), 1),
            ("disks", megaraid::disk_table_lba(bytes).unwrap(), 1),
            ("cpu", guest_cpu::cpu_lba(bytes).unwrap(), 1),
            ("cert", host_cert::cert_lba(bytes).unwrap(), host_cert::WINDOW),
            ("operator", operator::operator_lba(bytes).unwrap(), 1),
            ("addr", host_addr::addr_lba(bytes).unwrap(), 1),
            ("autostart", guest_autostart::autostart_lba(bytes).unwrap(), 1),
            ("audit", megaraid::audit_image_lba(bytes).unwrap(), 16),
            ("nic", guest_nic::catalog_lba(bytes).unwrap(), 1),
            ("nfs", crate::mgmt::nfs_store::nfs_lba(bytes).unwrap(), 1),
            ("signature", last, 1),
            ("fw header", fw.header_lba, 1),
            ("fw slot 0", fw.slot_lba[0], fw_len),
            ("fw slot 1", fw.slot_lba[1], fw_len),
            ("datastore", 0, megaraid::datastore_ceiling(bytes).unwrap() / 512),
        ];
        for (name, start, len) in spans {
            assert!(
                lba < start || lba >= start + len,
                "overlaps {name} at {bytes}"
            );
        }
    }
    assert_eq!(backup_lba(0), None);
    assert_eq!(backup_lba(8 * GIB), None);
    assert_eq!(backup_lba(IRON_LD1_BYTES + 1), None);
}

#[test]
fn raynubkp_crc32_round_trips_and_rejects_damage() {
    let cfg = sample();
    let mut buf = [0u8; 512];
    assert!(encode(&cfg, &mut buf));
    assert_eq!(&buf[..8], MAGIC);
    assert_eq!(buf[8], 1);
    let got = decode(&buf).unwrap();
    assert_eq!(got.enabled, cfg.enabled);
    assert_eq!(got.disk_off, cfg.disk_off);
    assert_eq!(got.interval_mins, cfg.interval_mins);
    assert_eq!(got.host_ip, cfg.host_ip);
    assert_eq!(got.port, cfg.port);
    assert_eq!(got.path_bytes(), cfg.path_bytes());
    assert_eq!(got.token_bytes(), cfg.token_bytes());
    assert_eq!(got.last_unix, cfg.last_unix);
    assert_eq!(got.last_sha256, cfg.last_sha256);
    assert_eq!(checksum(b"123456789"), 0xCBF4_3926);

    for at in [0, 8, 9, 32, CHECK_OFF] {
        let mut bad = buf;
        bad[at] ^= 0x40;
        assert!(decode(&bad).is_none(), "byte {at}");
    }
    assert!(decode(&[0u8; 512]).is_none());
    assert!(decode(&buf[..100]).is_none());

    let mut zero = Config::empty();
    zero.interval_mins = 0;
    assert!(encode(&zero, &mut buf));
    assert_eq!(decode(&buf).unwrap().interval_mins, 0);
}

#[test]
fn path_and_token_reject_header_injection() {
    assert!(path_ok(b"/backup/disk.raw"));
    assert!(path_ok(b"/"));
    assert!(!path_ok(b""));
    assert!(!path_ok(b"backup"));
    assert!(!path_ok(b"/has space"));
    assert!(!path_ok(b"/crlf\r\nX: y"));
    assert!(!path_ok(b"/lf\n"));
    assert!(!path_ok(b"/tab\there"));
    assert!(!path_ok(&[b'/'; PATH_MAX + 1]));
    assert!(!path_ok(b"/\x7f"));
    assert!(!path_ok(b"/has\"quote"));
    assert!(!path_ok(b"/has\\slash"));
    assert!(token_ok(b""));
    assert!(token_ok(b"abcXYZ09-_"));
    assert!(!token_ok(b"has space"));
    assert!(!token_ok(b"tok\r\nX: y"));
    assert!(!token_ok(&[b'a'; TOKEN_MAX + 1]));
    assert!(parse_ipv4("10.99.99.10").is_some());
    assert!(parse_ipv4("0.0.0.0").is_none());
    assert!(parse_ipv4("10.99.99").is_none());
    assert!(parse_ipv4("10.99.99.256").is_none());
}

#[test]
fn put_framing_and_status_lines() {
    let cfg = sample();
    let mut hdr = [0u8; 512];
    let n = write_put_headers(&cfg, 4096, 8192, &mut hdr).unwrap();
    let text = core::str::from_utf8(&hdr[..n]).unwrap();
    assert!(text.starts_with("PUT /backup/disk.raw HTTP/1.1\r\n"));
    assert!(text.contains("Host: 10.99.99.10:9000\r\n"));
    assert!(text.contains("Content-Type: application/octet-stream\r\n"));
    assert!(text.contains("Content-Length: 4096\r\n"));
    assert!(text.contains("X-Raynu-Disk-Off: 8192\r\n"));
    assert!(text.contains("Connection: close\r\n"));
    assert!(text.contains("Authorization: Bearer secret\r\n"));
    assert!(text.ends_with("\r\n\r\n"));

    let mut no_tok = cfg.clone();
    no_tok.token_len = 0;
    no_tok.token = [0; TOKEN_MAX];
    let n = write_put_headers(&no_tok, 1, 0, &mut hdr).unwrap();
    let text = core::str::from_utf8(&hdr[..n]).unwrap();
    assert!(!text.contains("Authorization"));

    assert_eq!(parse_http_status(b"HTTP/1.1 200 OK\r\n"), Some(200));
    assert_eq!(parse_http_status(b"HTTP/1.0 201 Created\r\n"), Some(201));
    assert_eq!(parse_http_status(b"HTTP/1.1 204 No Content\r\n\r\n"), Some(204));
    assert_eq!(parse_http_status(b"HTTP/1.1 500 Err\r\n"), Some(500));
    assert_eq!(parse_http_status(b"HTTP/1.1 200 OK"), None);
    assert!(status_ok(200) && status_ok(201) && status_ok(204));
    assert!(!status_ok(500) && !status_ok(404));
}

#[test]
fn scheduler_due_time() {
    let mut cfg = sample();
    cfg.last_unix = 1_000;
    cfg.interval_mins = 15;
    assert!(!schedule_due(&cfg, 1_000 + 15 * 60 - 1));
    assert!(schedule_due(&cfg, 1_000 + 15 * 60));
    cfg.interval_mins = 0;
    assert!(!schedule_due(&cfg, 1_000_000));
    cfg.interval_mins = 15;
    cfg.enabled = false;
    assert!(!schedule_due(&cfg, 1_000_000));
    cfg.enabled = true;
    cfg.last_unix = 0;
    assert!(schedule_due(&cfg, 1));
}

#[test]
fn get_redacts_the_token() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    arm_target(d.spare_off);
    let (st, body) = rest(RestMethod::Get, GET_PATH, true, "");
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("\"has_token\":true"), "{body}");
    assert!(!body.contains("secret"), "{body}");
    assert!(!body.contains("\"token\""), "{body}");
}

#[test]
fn config_validates_and_preserves_or_clears_token() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    let off = d.spare_off;
    assert_eq!(
        rest(RestMethod::Post, CONFIG_PATH, false, "{}").0,
        401
    );
    let bad_path = format!(
        r#"{{"enabled":true,"disk_off":{off},"interval_mins":60,"host":"10.99.99.10","port":9000,"path":"/bad path"}}"#
    );
    assert_eq!(rest(RestMethod::Post, CONFIG_PATH, true, &bad_path).0, 400);
    let inject = format!(
        r#"{{"enabled":true,"disk_off":{off},"interval_mins":60,"host":"10.99.99.10","port":9000,"path":"/x\r\nHost: evil"}}"#
    );
    assert_eq!(rest(RestMethod::Post, CONFIG_PATH, true, &inject).0, 400);
    let bad_ip = format!(
        r#"{{"enabled":true,"disk_off":{off},"interval_mins":60,"host":"999.1.1.1","port":9000,"path":"/x"}}"#
    );
    assert_eq!(rest(RestMethod::Post, CONFIG_PATH, true, &bad_ip).1.contains("badip"), true);
    let nodisk = r#"{"enabled":true,"disk_off":99,"interval_mins":60,"host":"10.99.99.10","port":9000,"path":"/x"}"#;
    assert_eq!(rest(RestMethod::Post, CONFIG_PATH, true, nodisk).0, 404);

    let save = format!(
        r#"{{"enabled":true,"disk_off":{off},"interval_mins":60,"host":"10.99.99.10","port":9000,"path":"/backup/disk.raw","token":"secret"}}"#
    );
    assert_eq!(rest(RestMethod::Post, CONFIG_PATH, true, &save).0, 200);
    assert!(config().has_token());
    let keep = format!(
        r#"{{"enabled":true,"disk_off":{off},"interval_mins":30,"host":"10.99.99.10","port":9000,"path":"/backup/disk.raw"}}"#
    );
    assert_eq!(rest(RestMethod::Post, CONFIG_PATH, true, &keep).0, 200);
    assert_eq!(config().token_bytes(), b"secret");
    assert_eq!(config().interval_mins, 30);
    let clear = format!(
        r#"{{"enabled":false,"disk_off":{off},"interval_mins":0,"host":"10.99.99.10","port":9000,"path":"/backup/disk.raw","token":""}}"#
    );
    assert_eq!(rest(RestMethod::Post, CONFIG_PATH, true, &clear).0, 200);
    assert!(!config().has_token());
    assert_eq!(config().interval_mins, 0);
}

#[test]
fn run_refuses_busy_live_clone_and_snapshot() {
    let _rig = Rig::new();
    let d = disk_store::carve(10240).unwrap();
    let off = d.spare_off;
    assert_eq!(rest(RestMethod::Post, RUN_PATH, true, "").0, 400);
    arm_target(off);

    crate::guest::slot::with_slot(0, || {
        crate::mgmt::perc_boot_choice::apply_tail_boot_at(true, IRON_LD1_BYTES, off, d.disk_bytes)
    });
    crate::guest::slot::set_on(0, true);
    let (st, body) = rest(RestMethod::Post, RUN_PATH, true, "");
    assert_eq!(st, 409, "{body}");
    assert!(body.contains("running"), "{body}");
    crate::guest::slot::set_on(0, false);
    crate::mgmt::perc_boot_choice::clear_perc_spa_choice_for_test();

    crate::guest::slot::with_slot(0, || {
        crate::mgmt::perc_boot_choice::apply_tail_boot_at(true, IRON_LD1_BYTES, off, d.disk_bytes)
    });
    crate::guest::slot::set_on(0, true);
    crate::mgmt::guest_pause::reset_for_test();
    // Paused guests stay in the slot, so the same live guard applies.
    assert_eq!(disk_guard(off), Some("running"));
    crate::guest::slot::set_on(0, false);
    crate::mgmt::perc_boot_choice::clear_perc_spa_choice_for_test();

    crate::mgmt::disk_clone::start_clone(off, None).unwrap();
    let (st, body) = rest(RestMethod::Post, RUN_PATH, true, "");
    assert_eq!(st, 409, "{body}");
    assert!(body.contains("cloning"), "{body}");
    crate::mgmt::disk_clone::reset_for_test();

    crate::mgmt::guest_snap::start_create(off, "pre", false).unwrap();
    let (st, body) = rest(RestMethod::Post, RUN_PATH, true, "");
    assert_eq!(st, 409, "{body}");
    assert!(body.contains("snapshotting"), "{body}");
    crate::mgmt::guest_snap::reset_for_test();

    assert_eq!(rest(RestMethod::Post, RUN_PATH, true, "").0, 200);
    assert!(is_running());
    let (st, body) = rest(RestMethod::Post, RUN_PATH, true, "");
    assert_eq!(st, 409, "{body}");
    assert!(body.contains("busy"), "{body}");
    let (st, body) = rest(RestMethod::Post, CANCEL_PATH, true, "");
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("\"canceled\":true"), "{body}");
    assert!(!is_running());
}

#[test]
fn stream_sha256_matches_and_http_status_is_honored() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    arm_target(d.spare_off);
    let mut disk = vec![0u8; d.disk_bytes as usize];
    for (i, b) in disk.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    let expect = Sha256::digest(&disk);

    for (code, ok) in [(200, true), (201, true), (204, true), (500, false)] {
        reset_for_test();
        arm_target(d.spare_off);
        start_run(None).unwrap();
        let mut io = Mock::new(disk.clone());
        io.send_cap = SLICE;
        drive(&mut io, 8);
        assert!(
            io.tx.windows(4).any(|w| w == b"PUT "),
            "headers missing for {code}"
        );
        drive_until_body(&mut io);
        assert!(is_running(), "body finished before status for {code}");
        io.rx = format!("HTTP/1.1 {code} X\r\nContent-Length: 0\r\n\r\n").into_bytes();
        drive(&mut io, 8);
        assert!(!is_running(), "still running after {code}");
        let cfg = config();
        assert_eq!(cfg.last_ok, ok, "code {code} err={}", cfg.err_str());
        if ok {
            let mut want = [0u8; 32];
            want.copy_from_slice(&expect);
            assert_eq!(cfg.last_sha256, want);
            assert_eq!(cfg.last_bytes, d.disk_bytes);
            assert!(io.graceful, "200 must close, not abort");
            assert!(!io.aborted, "200 must not abort");
        } else {
            assert!(cfg.err_str().contains("500"), "{}", cfg.err_str());
            assert!(io.aborted, "error must abort");
        }
    }
}

#[test]
fn cancel_mid_transfer_stops_the_job() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    arm_target(d.spare_off);
    start_run(None).unwrap();
    let disk = vec![7u8; d.disk_bytes as usize];
    let mut io = Mock::new(disk);
    io.send_cap = 512;
    drive(&mut io, 4);
    assert!(is_running());
    assert!(io.reads > 0 || !io.tx.is_empty());
    assert!(cancel());
    assert!(!is_running());
    assert_eq!(config().err_str(), "canceled");
    assert!(!config().last_ok);
    tick_export(&mut io);
    assert!(!is_running());
}

#[test]
fn delete_disk_clears_the_saved_target() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    arm_target(d.spare_off);
    assert!(config().enabled);
    disk_store::delete_disk(d.spare_off).unwrap();
    assert!(!config().enabled);
    assert_eq!(config().disk_off, 0);
}

#[test]
fn scheduled_tick_skips_a_live_disk() {
    let _rig = Rig::new();
    crate::mgmt::host_clock::note_sync(1_800_000_000);
    let d = disk_store::carve(10240).unwrap();
    arm_target(d.spare_off);
    crate::guest::slot::with_slot(0, || {
        crate::mgmt::perc_boot_choice::apply_tail_boot_at(true, IRON_LD1_BYTES, d.spare_off, d.disk_bytes)
    });
    crate::guest::slot::set_on(0, true);
    tick_schedule();
    assert!(!is_running());
    assert_eq!(config().err_str(), "running");
    assert!(!config().last_ok);
}

#[test]
fn lock_order_drops_backup_lock_before_perc_and_nic() {
    let src = include_str!("backup.rs");
    let flush = include_str!("megaraid.rs");
    assert!(src.contains("BACKUP_LOCK"));
    assert!(src.contains("PercLock lives inside read_disk"));
    let tick = src.split("pub fn tick_export").nth(1).unwrap();
    let read_at = tick.find("io.read_disk").expect("read_disk");
    let lock_before = tick[..read_at].rfind("with_backup");
    assert!(lock_before.is_some());
    assert!(
        !tick[lock_before.unwrap()..read_at].contains("BACKUP_LOCK.store(false"),
        "read_disk must sit outside with_backup"
    );
    // The read is not inside a with_backup closure: the previous with_backup
    // call ends before read_disk.
    let between = &tick[lock_before.unwrap()..read_at];
    assert!(between.contains("});"), "{between}");

    let body = flush
        .split("fn flush_backup_uefi()")
        .nth(1)
        .expect("flush_backup_uefi");
    let staged = body.find("copy_dirty()").unwrap();
    let lock = body.find("Guard::lock()").unwrap();
    let ack = body.find("ack_dirty(").unwrap();
    assert!(staged < lock && lock < ack);
    let close = body[lock..].find("};").unwrap();
    assert!(lock + close < ack);

    for site in [
        include_str!("host_nic_coexist.rs"),
        include_str!("perc_boot_choice.rs"),
        include_str!("host_nic_listen.rs"),
    ] {
        assert!(site.contains("flush_backup()"), "missing flush_backup");
    }
    assert!(include_str!("host_nic_listen.rs").contains("tick_backup"));
    assert!(include_str!("megaraid.rs").contains("perc_load_backup"));
    assert!(!src.contains("FINISH_AUDIT"));
    assert!(src.contains("fn emit_finish_audit"));
}

#[test]
fn routes_pass_through_http_and_openapi() {
    let _rig = Rig::new();
    assert!(http("GET /perc/backup HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 401"));
    let auth = "Authorization: Bearer raynu-v-bringup\r\n";
    let got = http(&format!("GET /perc/backup HTTP/1.1\r\n{auth}X-Raynu-Idle: 1\r\n\r\n"));
    assert!(got.starts_with("HTTP/1.1 200"), "{got}");
    assert!(got.contains("\"has_token\":false"), "{got}");
    let yaml = include_str!("../docs/openapi/v1.yaml");
    for path in [GET_PATH, CONFIG_PATH, RUN_PATH, CANCEL_PATH] {
        assert!(yaml.contains(path), "{path}");
    }
    assert!(crate::mgmt::openapi::openapi_v1_matches_routes());
    let js = include_str!("../assets/app2.js");
    assert!(js.contains("/perc/backup"));
    assert!(js.contains("Save backup"));
    assert!(js.contains("Run backup now"));
    assert!(js.contains("Cancel backup"));
    assert!(js.contains("Scheduled Backup"));
    let css = include_str!("../assets/app.css");
    assert!(css.contains("bk-card"));
}

#[test]
fn short_http_success_before_full_body_is_refused() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    arm_target(d.spare_off);
    start_run(None).unwrap();
    let disk = vec![3u8; d.disk_bytes as usize];
    let mut io = Mock::new(disk);
    io.send_cap = 512;
    drive(&mut io, 4);
    assert!(is_running());
    io.rx = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec();
    io.closed = true;
    io.up = false;
    drive(&mut io, 8);
    assert!(!is_running());
    assert!(!config().last_ok);
    assert_eq!(config().err_str(), "short");
}

#[test]
fn mutating_ops_refuse_while_backup_runs() {
    let _rig = Rig::new();
    let d = disk_store::carve(10240).unwrap();
    let off = d.spare_off;
    arm_target(off);
    start_run(None).unwrap();
    assert!(is_busy(off));

    assert_eq!(disk_store::grow(off, 10304).unwrap_err(), "backing_up");
    let grow = http(&format!(
        "POST /perc/disks/{off}/grow/10304 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n"
    ));
    assert!(grow.starts_with("HTTP/1.1 409") && grow.contains("backing_up"), "{grow}");

    assert_eq!(
        crate::mgmt::disk_clone::start_clone(off, None).unwrap_err(),
        "backing_up"
    );
    assert_eq!(
        crate::mgmt::guest_snap::start_create(off, "pre", false).unwrap_err(),
        "backing_up"
    );

    let start = crate::mgmt::guest_catalog::guest_catalog_rest(
        RestMethod::Post,
        &format!("/perc/guests/disk/{off}/start"),
        true,
    );
    match start {
        crate::mgmt::guest_catalog::GuestCatalogHttp::Ready {
            status, body, len, ..
        } => {
            assert_eq!(status, 409);
            assert_eq!(
                core::str::from_utf8(&body[..len]).unwrap(),
                "{\"ok\":false,\"reason\":\"backing_up\"}"
            );
        }
        other => panic!("{other:?}"),
    }
    let install = disk_store::disk_store_rest(
        RestMethod::Post,
        &format!("/perc/disks/{off}/install"),
        true,
    );
    match install {
        disk_store::StoreHttp::Json { status, body, len } => {
            assert_eq!(status, 409);
            let text = core::str::from_utf8(&body[..len]).unwrap();
            assert!(text.contains("backing_up"), "{text}");
        }
        _ => panic!("install"),
    }
    cancel();
}

#[test]
fn hidden_system_extents_are_refused() {
    let _rig = Rig::new();
    let guest = disk_store::carve(64).unwrap();
    let pool = disk_store::ensure_nvram_pool().unwrap();
    let iso = disk_store::ensure_large_iso_extent(2 * 1024 * 1024).unwrap();
    let snap = disk_store::carve_snapshot(64).unwrap();
    for off in [pool, iso, snap.spare_off] {
        assert!(disk_store::disk_known(off), "extent {off} missing");
        assert!(disk_store::disk_size(off).is_none(), "extent {off} visible");
        assert_eq!(
            save_config(
                true,
                off,
                60,
                [10, 99, 99, 10],
                9000,
                b"/backup/disk.raw",
                Some(b"secret"),
            )
            .unwrap_err(),
            "nodisk",
            "hidden {off}"
        );
        arm_target(guest.spare_off);
        assert_eq!(start_run(Some(off)).unwrap_err(), "nodisk", "run {off}");
    }
}

#[test]
fn cloning_extent_is_refused() {
    let _rig = Rig::new();
    let dst = disk_store::carve_cloning(64).unwrap();
    assert!(disk_store::is_cloning_extent(dst.spare_off));
    assert_eq!(disk_guard(dst.spare_off), Some("cloning"));
    arm_target_ready_only();
    assert_eq!(start_run(Some(dst.spare_off)).unwrap_err(), "cloning");
}

fn arm_target_ready_only() {
    save_config(
        false,
        0,
        60,
        [10, 99, 99, 10],
        9000,
        b"/backup/disk.raw",
        Some(b"secret"),
    )
    .unwrap();
}

#[test]
fn early_http_401_during_stream_is_reported() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    arm_target(d.spare_off);
    start_run(None).unwrap();
    let disk = vec![9u8; d.disk_bytes as usize];
    let mut io = Mock::new(disk);
    io.send_cap = 512;
    drive(&mut io, 8);
    assert!(is_running());
    io.rx = b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n".to_vec();
    drive(&mut io, 8);
    assert!(!is_running());
    assert!(!config().last_ok);
    assert!(
        config().err_str().contains("401"),
        "{}",
        config().err_str()
    );
    assert!(io.aborted);
}

#[test]
fn perc_read_slice_rejects_unaligned_overflow_and_lba0() {
    let mut buf = [0u8; 512];
    assert!(!perc_read_slice(1, 0, &mut buf));
    assert!(!perc_read_slice(512, 1, &mut buf));
    assert!(!perc_read_slice(u64::MAX - 511, 512, &mut buf));
    assert!(!perc_read_slice(0, 0, &mut buf));
    assert!(!perc_read_slice(512, 0, &mut buf[..100]));
}

#[test]
fn disk_off_zero_is_rejected_as_nodisk() {
    let _rig = Rig::new();
    let cfg = rest(
        RestMethod::Post,
        CONFIG_PATH,
        true,
        "{\"enabled\":true,\"disk_off\":0,\"interval_mins\":60,\"host\":\"10.99.99.10\",\"port\":9000,\"path\":\"/backup/disk.raw\"}",
    );
    assert_eq!(cfg.0, 404, "{}", cfg.1);
    assert!(cfg.1.contains("\"reason\":\"nodisk\""), "{}", cfg.1);

    let d = disk_store::carve(64).unwrap();
    arm_target(d.spare_off);
    let run = rest(RestMethod::Post, RUN_PATH, true, "{\"disk_off\":0}");
    assert_eq!(run.0, 404, "{}", run.1);
    assert!(run.1.contains("\"reason\":\"nodisk\""), "{}", run.1);
    assert_eq!(start_run(Some(0)).unwrap_err(), "nodisk");
}

#[test]
fn thin_disk_backup_is_409() {
    let _rig = Rig::new();
    crate::mgmt::thin_store::create_pool(64).unwrap();
    let (off, _) = crate::mgmt::thin_store::create_disk(64).unwrap();
    assert!(crate::mgmt::thin_store::is_thin(off));
    assert_eq!(disk_guard(off), Some("thin"));
    let d = disk_store::carve(64).unwrap();
    arm_target(d.spare_off);
    assert_eq!(start_run(Some(off)).unwrap_err(), "thin");
    let run = rest(
        RestMethod::Post,
        RUN_PATH,
        true,
        &format!("{{\"disk_off\":{off}}}"),
    );
    assert_eq!(run.0, 409, "{}", run.1);
    assert!(run.1.contains("\"reason\":\"thin\""), "{}", run.1);
}

#[test]
fn templates_and_stopped_disks_are_allowed() {
    let _rig = Rig::new();
    let d = disk_store::carve(64).unwrap();
    disk_store::set_template(d.spare_off, true).unwrap();
    arm_target(d.spare_off);
    assert_eq!(disk_guard(d.spare_off), None);
    assert_eq!(rest(RestMethod::Post, RUN_PATH, true, "").0, 200);
    cancel();
}
