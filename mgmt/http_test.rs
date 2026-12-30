use super::{
    auth_token_from_headers, extract_bearer_token, format_http_response, handle_http_request,
    parse_http_request, prop_http_mgmt_package, HttpParseError, HTTP_GAP_NOTE, HTTP_LAB_NOTE,
    HTTP_RESPONSE_CAP, M7_HTTP_OK_MARKER, MGMT_HTTP_DEFAULT_PORT,
};
use crate::mgmt::api::{RestMethod, BRINGUP_AUTH_TOKEN};
use crate::mgmt::datastore::ImageTable;
use crate::mgmt::iso::IsoDeployPlan;
use crate::mgmt::iso_install::InstallToDiskPlan;
use crate::mgmt::VmTable;

#[test]
fn parses_spa_get() {
    let p = parse_http_request("GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    assert!(p.is_spa);
    assert_eq!(p.method, RestMethod::Get);
}

#[test]
fn parses_bearer_auth() {
    assert_eq!(
        extract_bearer_token("Bearer raynu-v-bringup"),
        Some(BRINGUP_AUTH_TOKEN)
    );
    let h = "Host: x\r\nAuthorization: Bearer raynu-v-bringup\r\n";
    assert_eq!(auth_token_from_headers(h), Some(BRINGUP_AUTH_TOKEN));
}

#[test]
fn rejects_bad_method() {
    assert_eq!(
        parse_http_request("PUT /vms HTTP/1.1\r\n\r\n"),
        Err(HttpParseError::BadMethod)
    );
}

#[test]
fn serves_spa_and_rest() {
    let mut table = VmTable::new();
    let mut images = ImageTable::new();
    let mut iso_plan = IsoDeployPlan::empty();
    let mut iso_install = InstallToDiskPlan::empty();
    let mut out = [0u8; HTTP_RESPONSE_CAP];
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "GET / HTTP/1.1\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 200"));
    assert!(s.contains("text/html"));
    assert!(s.contains("data-raynu-webui") || s.contains("RayNu"));

    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "GET /vms HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 200"));

    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "GET /vms HTTP/1.1\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 401"));

    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /images/4/iso HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    assert!(images.get(4).is_some());

    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /iso/4/deploy HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    assert!(iso_plan.is_ready());

    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /iso/4/install HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    assert!(iso_install.is_contract_ready());

    crate::mgmt::iso::reset_host_cdrom();
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /iso/4/attach/linux_iso HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");

    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /iso/4/firmware HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");

    crate::mgmt::guest_fw::reset_guest_fw();
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/box HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/load HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/ovmf HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/ovmf/esp HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/slot HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/bind HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/prepare HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/floor HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/edk2 HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/esp-launch HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/esp-map HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/reset-vec HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/alias HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/alias-ept HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/ept-install HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/real-esp HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/real-launch HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-exec HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/priv-vmcs HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-issue HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-bytes HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-fd HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-present HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-admit HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-read HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-copy HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-place HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-apply HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-commit HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-latch HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-seal HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-lock HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/live-hold HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 201"), "{s}");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /fw/vmlaunch HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 409"), "{s}");
    crate::mgmt::guest_fw::reset_guest_fw();
}

#[test]
fn formats_response() {
    let mut out = [0u8; 256];
    let n = format_http_response(200, "text/plain", b"ok", &mut out).unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.starts_with("HTTP/1.1 200 OK"));
    assert!(s.contains("Content-Length: 2"));
    assert!(s.contains("Connection: keep-alive"));
    assert!(!s.contains("Connection: close"));
}

#[test]
fn spa_poweroff_post_latches_and_stays_off_reset() {
    use crate::mgmt::host_power::{self, HOST_POWEROFF_PATH};
    host_power::clear_spa_poweroff();
    let mut table = VmTable::new();
    let mut images = ImageTable::new();
    let mut iso_plan = IsoDeployPlan::empty();
    let mut iso_install = InstallToDiskPlan::empty();
    let mut out = [0u8; HTTP_RESPONSE_CAP];
    let denied = format!("POST {HOST_POWEROFF_PATH} HTTP/1.1\r\n\r\n");
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        &denied,
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 401"), "{s}");
    assert!(!host_power::spa_poweroff_latched());
    let get = format!(
        "GET {HOST_POWEROFF_PATH} HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n"
    );
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        &get,
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 400"), "{s}");
    assert!(!host_power::spa_poweroff_latched());
    let post = format!(
        "POST {HOST_POWEROFF_PATH} HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n"
    );
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        &post,
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 200"), "{s}");
    assert!(s.contains("\"power\":\"off\""), "{s}");
    assert!(s.contains("Connection: keep-alive"), "{s}");
    assert!(host_power::spa_poweroff_latched());
    assert!(!s.contains("ResetSystem"));
    host_power::clear_spa_poweroff();
}

#[test]
fn overview_is_one_bearer_get_for_the_whole_page() {
    let mut table = VmTable::new();
    let mut images = ImageTable::new();
    let mut iso_plan = IsoDeployPlan::empty();
    let mut iso_install = InstallToDiskPlan::empty();
    let mut out = [0u8; HTTP_RESPONSE_CAP];
    let open = "GET /host/overview HTTP/1.1\r\nHost: x\r\n\r\n";
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        open,
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.starts_with("HTTP/1.1 401"), "{s}");
    let post = "POST /host/overview HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n";
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        post,
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.starts_with("HTTP/1.1 400"), "{s}");
    let get = "GET /host/overview HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n";
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        get,
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.starts_with("HTTP/1.1 200"), "{s}");
    assert!(s.contains("Content-Type: application/json"), "{s}");
    assert!(s.contains("Connection: keep-alive"), "{s}");
    let body = s.split("\r\n\r\n").nth(1).unwrap();
    assert!(body.starts_with("{\"ok\":true,\"guests\":{"), "{body}");
    for key in [
        "\"addr\":{\"ok\":true",
        "\"clock\":{\"ok\":true",
        "\"operator\":{\"ok\":true",
        "\"cert\":{\"ok\":true",
    ] {
        assert!(body.contains(key), "{key} missing in {body}");
    }
    assert!(!body.contains("\"token\""), "{body}");
    let len: usize = s
        .lines()
        .find_map(|l| l.strip_prefix("Content-Length: "))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(len, body.len());
}

fn exchange(raw: &str) -> String {
    let mut table = VmTable::new();
    let mut images = ImageTable::new();
    let mut iso_plan = IsoDeployPlan::empty();
    let mut iso_install = InstallToDiskPlan::empty();
    let mut out = [0u8; HTTP_RESPONSE_CAP];
    let n = handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        raw,
        &mut out,
    )
    .unwrap_or(0);
    String::from_utf8_lossy(&out[..n]).into_owned()
}

#[test]
fn audit_export_json_and_csv() {
    let _ = crate::mgmt::operator::restore(&[]);
    crate::audit::integrity::boot_ring_reset_for_test();
    crate::audit_log!(crate::audit::AuditEvent::BootStarted {
        milestone: crate::audit::Milestone::M0,
    });
    let json = exchange(
        "GET /audit/export.json HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n",
    );
    assert!(json.contains("HTTP/1.1 200"), "{json}");
    assert!(json.contains("application/json"), "{json}");
    assert!(json.contains("iso_event_inventory"), "{json}");
    let csv =
        exchange("GET /audit/export.csv HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n");
    assert!(csv.contains("HTTP/1.1 200"), "{csv}");
    assert!(csv.contains("text/csv"), "{csv}");
    assert!(csv.contains("iso_event_inventory"), "{csv}");
    let denied = exchange("GET /audit/export.json HTTP/1.1\r\n\r\n");
    assert!(denied.contains("HTTP/1.1 401"), "{denied}");
    let spa = include_str!("../assets/webui.html");
    assert!(spa.contains("/audit/export.json"));
    assert!(spa.contains("/audit/export.csv"));
    println!("RAYNU-V-G3-AUDIT-EXPORT-OK");
}

#[test]
fn serves_app2_js_asset() {
    use crate::mgmt::webui::{app2_js_len, app2_js_raw_bytes};
    let s = exchange("GET /app2.js HTTP/1.1\r\nHost: x\r\n\r\n");
    let (head, body) = s.split_once("\r\n\r\n").expect("header block");
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(
        head.lines()
            .any(|l| l == "Content-Type: application/javascript; charset=utf-8"),
        "{head}"
    );
    assert!(
        head.lines().any(|l| l == "Cache-Control: no-store"),
        "{head}"
    );
    let len = format!("Content-Length: {}", app2_js_len());
    assert!(head.lines().any(|l| l == len), "{head}");
    assert_eq!(body.as_bytes(), app2_js_raw_bytes());
}

#[test]
fn rejects_non_get_app2_js() {
    let post = exchange("POST /app2.js HTTP/1.1\r\n\r\n");
    assert!(post.starts_with("HTTP/1.1 400 "), "{post}");
    assert_eq!(post, exchange("POST /app.js HTTP/1.1\r\n\r\n"));
    let delete = exchange("DELETE /app2.js HTTP/1.1\r\n\r\n");
    assert!(delete.starts_with("HTTP/1.1 400 "), "{delete}");
}

#[test]
fn http_mgmt_package() {
    assert_eq!(M7_HTTP_OK_MARKER, "RAYNU-V-M7-HTTP-OK");
    assert!(HTTP_GAP_NOTE.contains("CLOSED M7.1"));
    assert!(HTTP_LAB_NOTE.contains("plaintext HTTP"));
    assert_eq!(MGMT_HTTP_DEFAULT_PORT, 8443);
    assert!(prop_http_mgmt_package());
    println!("RAYNU-V-M7-HTTP-OK");
}

fn auth_call(method: &str, path: &str, token: &str, body: &str) -> String {
    exchange(&format!(
        "{method} {path} HTTP/1.1\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    ))
}

fn auth_token(reply: &str) -> String {
    assert!(reply.starts_with("HTTP/1.1 200 OK"), "{reply}");
    let rest = reply.split("\"token\":\"").nth(1).unwrap();
    rest.split('"').next().unwrap().to_string()
}

#[test]
fn e10_status_lines() {
    let mut out = [0u8; 512];
    for (code, line) in [
        (409, "HTTP/1.1 409 Conflict\r\n"),
        (429, "HTTP/1.1 429 Too Many Requests\r\n"),
        (503, "HTTP/1.1 503 Service Unavailable\r\n"),
    ] {
        let n = format_http_response(code, "application/json", b"{}", &mut out).unwrap();
        assert!(out[..n].starts_with(line.as_bytes()));
    }
}

#[test]
fn e10_sessions_lockout_and_totp_over_http() {
    use crate::mgmt::{host_clock, operator, totp};
    operator::reset_for_test();
    host_clock::clear_for_test();
    let creds = "vikkp\ncorrect-horse";
    let r = auth_call("POST", "/auth/totp/enroll", BRINGUP_AUTH_TOKEN, "");
    assert!(r.starts_with("HTTP/1.1 409 Conflict"), "{r}");
    assert!(r.ends_with("{\"ok\":false,\"reason\":\"no_account\"}"));

    let browser = auth_token(&auth_call(
        "POST",
        "/auth/operator",
        BRINGUP_AUTH_TOKEN,
        creds,
    ));
    let cli = auth_token(&auth_call("POST", "/auth/login", "", creds));
    for t in [&browser, &cli] {
        assert!(auth_call("GET", "/host/overview", t, "").starts_with("HTTP/1.1 200"));
    }
    let r = auth_call(
        "POST",
        "/auth/session-policy",
        &cli,
        "{\"idle_mins\":20,\"max_mins\":240}",
    );
    assert!(
        r.ends_with("{\"ok\":true,\"idle_mins\":20,\"max_mins\":240}"),
        "{r}"
    );

    let r = auth_call("POST", "/auth/totp/enroll", &browser, "");
    assert!(r.contains("clock_unsynced"), "{r}");
    host_clock::note_sync(1_800_000_000);
    let r = auth_call("POST", "/auth/totp/enroll", &browser, "");
    let b32 = r
        .split("\"secret\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let mut secret = [0u8; 20];
    totp::base32_decode(b32, &mut secret).unwrap();
    let code = |t: u64| String::from_utf8(totp::code_for_step(&secret, t / 30).to_vec()).unwrap();
    let r = auth_call("POST", "/auth/totp/confirm", &browser, &code(1_800_000_000));
    assert!(r.ends_with("{\"ok\":true,\"totp\":true}"), "{r}");

    let r = auth_call("GET", "/host/overview", &cli, "");
    assert!(
        r.contains("\"totp\":true,\"sessions\":2,\"idle_mins\":20,\"max_mins\":240"),
        "{r}"
    );
    assert!(!r.contains(b32));
    let r = auth_call("POST", "/auth/login", "", creds);
    assert!(r.starts_with("HTTP/1.1 401 Unauthorized"), "{r}");
    assert!(r.ends_with("{\"ok\":false,\"reason\":\"totp_required\"}"));
    let third = auth_token(&auth_call(
        "POST",
        "/auth/login",
        "",
        &format!("{creds}\n{}", code(1_800_000_030)),
    ));
    host_clock::clear_for_test();
    let r = auth_call("POST", "/auth/login", "", creds);
    assert!(r.starts_with("HTTP/1.1 503 Service Unavailable"), "{r}");

    let r = auth_call("POST", "/auth/logout", &third, "");
    assert!(r.ends_with("{\"ok\":true,\"revoked\":1}"), "{r}");
    assert!(auth_call("GET", "/host/overview", &third, "").starts_with("HTTP/1.1 401"));

    for _ in 0..4 {
        let r = auth_call("POST", "/auth/login", "", "vikkp\nwrong-password");
        assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    }
    let r = auth_call("POST", "/auth/login", "", "vikkp\nwrong-password");
    assert!(r.starts_with("HTTP/1.1 429 Too Many Requests"), "{r}");
    assert!(r.ends_with("{\"ok\":false,\"reason\":\"locked\",\"retry_after\":300}"));
    assert!(auth_call("POST", "/auth/login", "", creds).starts_with("HTTP/1.1 429"));
    let r = auth_call("GET", "/host/overview", &browser, "");
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    assert!(r.contains("\"locked\":true"));

    let r = auth_call("POST", "/auth/logout/all", &browser, "");
    assert!(r.ends_with("{\"ok\":true,\"revoked\":2}"), "{r}");
    assert!(auth_call("GET", "/host/overview", &cli, "").starts_with("HTTP/1.1 401"));
    operator::reset_for_test();
}
