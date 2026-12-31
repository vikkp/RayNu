use super::*;
use crate::mgmt::api::BRINGUP_AUTH_TOKEN;
use crate::mgmt::disk_store::{attach_vd, carve, reset_for_test, set_template};
use crate::mgmt::http::HTTP_RESPONSE_CAP;
use crate::mgmt::megaraid::IRON_LD1_BYTES;

fn guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn setup() -> u64 {
    reset_for_test();
    reset_host_for_test();
    crate::mgmt::disk_clone::reset_for_test();
    crate::mgmt::guest_snap::reset_for_test();
    attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
    carve(64).unwrap().spare_off
}

fn http(raw: &str) -> (u16, String, Vec<u8>) {
    http_bytes(raw.as_bytes())
}

fn http_bytes(raw: &[u8]) -> (u16, String, Vec<u8>) {
    let mut out = vec![0u8; HTTP_RESPONSE_CAP];
    let n = disk_xfer_http_response(raw, &mut out).expect("xfer path");
    let split = out[..n]
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap();
    let head = String::from_utf8_lossy(&out[..split]).into_owned();
    let status = head
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, head, out[split + 4..n].to_vec())
}

fn auth_get(path: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nAuthorization: Bearer {BRINGUP_AUTH_TOKEN}\r\n\r\n")
}

fn auth_post(path: &str, body: &[u8]) -> Vec<u8> {
    let mut raw = format!(
        "POST {path} HTTP/1.1\r\nAuthorization: Bearer {BRINGUP_AUTH_TOKEN}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    raw.extend_from_slice(body);
    raw
}

#[test]
fn unauthenticated_chunk_is_401() {
    let _g = guard();
    let off = setup();
    let (st, _, body) = http(&format!(
        "GET /perc/disks/{off}/chunk/0/512 HTTP/1.1\r\n\r\n"
    ));
    assert_eq!(st, 401);
    assert_eq!(body, b"unauthorized");
    reset_for_test();
}

#[test]
fn missing_and_hidden_disks_are_404() {
    let _g = guard();
    let _off = setup();
    let (st, _, body) = http(&auth_get("/perc/disks/1/chunk/0/512"));
    assert_eq!(st, 404);
    assert!(String::from_utf8_lossy(&body).contains("nodisk"));
    reset_for_test();
}

#[test]
fn bad_range_is_400() {
    let _g = guard();
    let off = setup();
    for path in [
        format!("/perc/disks/{off}/chunk/0/256"),
        format!("/perc/disks/{off}/chunk/1/512"),
        format!("/perc/disks/{off}/chunk/0/49664"),
        format!("/perc/disks/{off}/chunk/67108864/512"),
    ] {
        let (st, _, body) = http(&auth_get(&path));
        assert_eq!(st, 400, "{path}");
        assert!(String::from_utf8_lossy(&body).contains("badrange"), "{path}");
    }
    reset_for_test();
}

#[test]
fn write_read_zero_flush_round_trip() {
    let _g = guard();
    let off = setup();
    let mut chunk = vec![0u8; 512];
    chunk[0] = 0xff;
    chunk[511] = 0x5a;
    let (st, _, body) = http_bytes(&auth_post(
        &format!("/perc/disks/{off}/chunk/0"),
        &chunk,
    ));
    assert_eq!(st, 200, "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("\"len\":512"));

    let (st, head, got) = http(&auth_get(&format!("/perc/disks/{off}/chunk/0/512")));
    assert_eq!(st, 200);
    assert!(head.contains("X-Raynu-Zero: 0"), "{head}");
    assert!(head.contains("Content-Length: 512"), "{head}");
    assert_eq!(got, chunk);

    let (st, _, body) = http(&format!(
        "POST /perc/disks/{off}/zero/0/512 HTTP/1.1\r\nAuthorization: Bearer {BRINGUP_AUTH_TOKEN}\r\n\r\n"
    ));
    assert_eq!(st, 200, "{}", String::from_utf8_lossy(&body));
    let (st, head, got) = http(&auth_get(&format!("/perc/disks/{off}/chunk/0/512")));
    assert_eq!(st, 200);
    assert!(head.contains("X-Raynu-Zero: 1"), "{head}");
    assert!(got.iter().all(|&b| b == 0));

    let (st, _, body) = http(&format!(
        "POST /perc/disks/{off}/flush HTTP/1.1\r\nAuthorization: Bearer {BRINGUP_AUTH_TOKEN}\r\n\r\n"
    ));
    assert_eq!(st, 200, "{}", String::from_utf8_lossy(&body));
    reset_for_test();
    reset_host_for_test();
}

#[test]
fn flush_refuses_template_and_running_disk() {
    let _g = guard();
    let off = setup();
    set_template(off, true).unwrap();
    let (st, _, body) = http(&format!(
        "POST /perc/disks/{off}/flush HTTP/1.1\r\nAuthorization: Bearer {BRINGUP_AUTH_TOKEN}\r\n\r\n"
    ));
    assert_eq!(st, 409);
    assert!(String::from_utf8_lossy(&body).contains("template"));
    set_template(off, false).unwrap();
    reset_for_test();
    reset_host_for_test();

    // Tail boot only reports a running disk when the spare offset sits at
    // or past the 8 GiB image window and the disk is larger than that window.
    crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(true);
    attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
    let run = crate::mgmt::disk_store::carve(10240).unwrap();
    crate::mgmt::perc_boot_choice::clear_perc_spa_choice_for_test();
    let applied = crate::guest::slot::with_slot(1, || {
        crate::mgmt::perc_boot_choice::apply_tail_boot_at(
            true,
            IRON_LD1_BYTES,
            run.spare_off,
            run.disk_bytes,
        )
    });
    assert_eq!(
        applied,
        crate::mgmt::perc_boot_choice::PercChoiceApply::Accepted
    );
    crate::guest::slot::set_on(1, true);
    let (st, _, body) = http(&format!(
        "POST /perc/disks/{}/flush HTTP/1.1\r\nAuthorization: Bearer {BRINGUP_AUTH_TOKEN}\r\n\r\n",
        run.spare_off
    ));
    assert_eq!(st, 409, "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("running"));
    crate::guest::slot::set_on(1, false);
    crate::mgmt::perc_boot_choice::clear_perc_spa_choice_for_test();
    crate::mgmt::megaraid::set_perc_image_boot_latched_for_test(false);
    reset_for_test();
    reset_host_for_test();
}

#[test]
fn template_export_ok_import_refused() {
    let _g = guard();
    let off = setup();
    set_template(off, true).unwrap();
    let (st, _, _) = http(&auth_get(&format!("/perc/disks/{off}/chunk/0/512")));
    assert_eq!(st, 200);
    let (st, _, body) = http_bytes(&auth_post(
        &format!("/perc/disks/{off}/chunk/0"),
        &[0u8; 512],
    ));
    assert_eq!(st, 409);
    assert!(String::from_utf8_lossy(&body).contains("template"));
    reset_for_test();
}

#[test]
fn pipelined_bytes_past_content_length_are_ignored() {
    let _g = guard();
    let off = setup();
    let mut chunk = vec![0u8; 512];
    chunk[0] = 0x11;
    chunk[511] = 0x22;
    let mut raw = auth_post(&format!("/perc/disks/{off}/chunk/0"), &chunk);
    raw.extend_from_slice(&[0xff; 512]);
    let (st, _, body) = http_bytes(&raw);
    assert_eq!(st, 200, "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("\"len\":512"));
    let (_, _, got) = http(&auth_get(&format!("/perc/disks/{off}/chunk/0/512")));
    assert_eq!(got, chunk);
    reset_for_test();
    reset_host_for_test();
}

#[test]
fn missing_content_length_on_chunk_post_is_400() {
    let _g = guard();
    let off = setup();
    let mut raw = format!(
        "POST /perc/disks/{off}/chunk/0 HTTP/1.1\r\nAuthorization: Bearer {BRINGUP_AUTH_TOKEN}\r\n\r\n"
    )
    .into_bytes();
    raw.extend_from_slice(&[1u8; 512]);
    let (st, _, body) = http_bytes(&raw);
    assert_eq!(st, 400);
    assert!(String::from_utf8_lossy(&body).contains("badlen"));
    reset_for_test();
}

#[test]
fn thin_disk_chunk_zero_and_flush_are_409() {
    let _g = guard();
    reset_for_test();
    reset_host_for_test();
    crate::mgmt::disk_clone::reset_for_test();
    crate::mgmt::guest_snap::reset_for_test();
    attach_vd(1, IRON_LD1_BYTES, false, true, false).unwrap();
    crate::mgmt::thin_store::create_pool(64).unwrap();
    let (off, _) = crate::mgmt::thin_store::create_disk(64).unwrap();
    let get = auth_get(&format!("/perc/disks/{off}/chunk/0/512"));
    let post = auth_post(&format!("/perc/disks/{off}/chunk/0"), &[0x5au8; 512]);
    let zero = format!(
        "POST /perc/disks/{off}/zero/0/512 HTTP/1.1\r\nAuthorization: Bearer {BRINGUP_AUTH_TOKEN}\r\n\r\n"
    );
    let flush = format!(
        "POST /perc/disks/{off}/flush HTTP/1.1\r\nAuthorization: Bearer {BRINGUP_AUTH_TOKEN}\r\n\r\n"
    );
    for (st, _, body) in [
        http(&get),
        http_bytes(&post),
        http(&zero),
        http(&flush),
    ] {
        assert_eq!(st, 409);
        assert_eq!(body, br#"{"ok":false,"reason":"thin"}"#);
    }
    reset_for_test();
    reset_host_for_test();
}

#[test]
fn binary_body_survives_non_utf8() {
    let _g = guard();
    let off = setup();
    let mut chunk = vec![0u8; 512];
    chunk[10] = 0x80;
    chunk[11] = 0xff;
    let (st, _, _) = http_bytes(&auth_post(
        &format!("/perc/disks/{off}/chunk/512"),
        &chunk,
    ));
    assert_eq!(st, 200);
    let (_, _, got) = http(&auth_get(&format!("/perc/disks/{off}/chunk/512/512")));
    assert_eq!(got, chunk);
    reset_for_test();
    reset_host_for_test();
}

#[test]
fn chunk_zero_and_flush_refuse_a_disk_mid_backup() {
    let _g = guard();
    let off = setup();
    crate::mgmt::backup::reset_for_test();
    crate::mgmt::backup::save_config(
        true,
        off,
        60,
        [10, 99, 99, 10],
        9000,
        b"/backup/disk.raw",
        Some(b"secret"),
    )
    .unwrap();
    crate::mgmt::backup::start_run(None).unwrap();
    assert!(crate::mgmt::backup::is_busy(off));
    let get = auth_get(&format!("/perc/disks/{off}/chunk/0/512"));
    let post = auth_post(&format!("/perc/disks/{off}/chunk/0"), &[0x5au8; 512]);
    let zero = format!(
        "POST /perc/disks/{off}/zero/0/512 HTTP/1.1\r\nAuthorization: Bearer {BRINGUP_AUTH_TOKEN}\r\n\r\n"
    );
    let flush = format!(
        "POST /perc/disks/{off}/flush HTTP/1.1\r\nAuthorization: Bearer {BRINGUP_AUTH_TOKEN}\r\n\r\n"
    );
    for (st, _, body) in [http(&get), http_bytes(&post), http(&zero), http(&flush)] {
        assert_eq!(st, 409);
        assert_eq!(body, br#"{"ok":false,"reason":"backing_up"}"#);
    }
    crate::mgmt::backup::cancel();
    crate::mgmt::backup::reset_for_test();
    reset_for_test();
    reset_host_for_test();
}
