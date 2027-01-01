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
fn serves_app3_js_asset() {
    use crate::mgmt::webui::{app3_js_len, app3_js_raw_bytes};
    let s = exchange("GET /app3.js HTTP/1.1\r\nHost: x\r\n\r\n");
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
    let len = format!("Content-Length: {}", app3_js_len());
    assert!(head.lines().any(|l| l == len), "{head}");
    assert_eq!(body.as_bytes(), app3_js_raw_bytes());
}

#[test]
fn rejects_non_get_app3_js() {
    let post = exchange("POST /app3.js HTTP/1.1\r\n\r\n");
    assert!(post.starts_with("HTTP/1.1 400 "), "{post}");
    assert_eq!(post, exchange("POST /app.js HTTP/1.1\r\n\r\n"));
    let delete = exchange("DELETE /app3.js HTTP/1.1\r\n\r\n");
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
        (403, "HTTP/1.1 403 Forbidden\r\n"),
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

fn idle_call(method: &str, path: &str, token: &str, body: &str) -> String {
    exchange(&format!(
        "{method} {path} HTTP/1.1\r\nAuthorization: Bearer {token}\r\nx-raynu-idle: 1\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    ))
}

fn e10_session() -> String {
    crate::mgmt::operator::reset_for_test();
    auth_token(&auth_call(
        "POST",
        "/auth/operator",
        BRINGUP_AUTH_TOKEN,
        "vikkp\ncorrect-horse",
    ))
}

#[test]
fn e10_idle_header_parsing() {
    let idle = |raw: &str| parse_http_request(raw).unwrap().idle;
    assert!(idle("GET /vms HTTP/1.1\r\nX-Raynu-Idle: 1\r\n\r\n"));
    assert!(idle("GET /vms HTTP/1.1\r\nx-RAYNU-idle:   1  \r\n\r\n"));
    assert!(idle("GET /vms HTTP/1.1\nx-raynu-idle:1\n\n"));
    assert!(!idle("GET /vms HTTP/1.1\r\n\r\n"));
    assert!(!idle("GET /vms HTTP/1.1\r\nX-Raynu-Idle: 0\r\n\r\n"));
    assert!(!idle("GET /vms HTTP/1.1\r\nX-Raynu-Idle: 11\r\n\r\n"));
    assert!(!idle("GET /vms HTTP/1.1\r\nX-Other: 1\r\n\r\n"));
    assert!(!idle("GET /vms HTTP/1.1\r\n\r\nX-Raynu-Idle: 1\r\n"));
}

#[test]
fn e10_idle_polls_expire_and_active_gets_do_not() {
    use crate::mgmt::operator::{advance_for_test, last_seen_for_test, logs_for_test};
    let tab = e10_session();
    let cli = auth_token(&auth_call(
        "POST",
        "/auth/login",
        "",
        "vikkp\ncorrect-horse",
    ));
    let start = last_seen_for_test(&tab).unwrap();
    for i in 1..6 {
        advance_for_test(300);
        let r = idle_call("GET", "/host/overview", &tab, "");
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert_eq!(last_seen_for_test(&tab), Some(start));
        let r = auth_call("GET", "/host/overview", &cli, "");
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert_eq!(last_seen_for_test(&cli), Some(start + i * 300));
    }
    advance_for_test(300);
    let r = idle_call("GET", "/host/overview", &tab, "");
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    assert_eq!(logs_for_test(), ["boot: E10 session expired"]);

    // The active session lasts until the 480 min limit.
    for _ in 0..23 {
        advance_for_test(1200);
        let r = auth_call("GET", "/host/overview", &cli, "");
        let age = last_seen_for_test(&cli).map(|t| t - start);
        if let Some(age) = age {
            assert!(r.starts_with("HTTP/1.1 200") && age < 480 * 60, "{r}");
        } else {
            assert!(r.starts_with("HTTP/1.1 401"), "{r}");
        }
    }
    assert_eq!(last_seen_for_test(&cli), None);
    assert_eq!(logs_for_test().len(), 2);
    crate::mgmt::operator::reset_for_test();
}

#[test]
fn e10_every_get_route_honors_the_idle_header() {
    use crate::mgmt::operator::{advance_for_test, last_seen_for_test};
    let tok = e10_session();
    let seen = last_seen_for_test(&tok).unwrap();
    advance_for_test(60);
    let mut now = seen + 60;
    let mut paths: Vec<String> = crate::mgmt::openapi::API_V1_PATHS
        .iter()
        .map(|p| {
            p.replace("{slot}", "0")
                .replace("{y}", "0")
                .replace("{hash}", "0")
                .replace("{id}", "1")
                .replace("{off}", "0")
                .replace("{mib}", "1024")
                .replace("{ram}", "2048")
                .replace("{cpu}", "1")
        })
        .collect();
    for p in ["/vms/1", "/images/1", "/iso/uefi", "/fw", "/unknown"] {
        paths.push(p.into());
    }
    for p in &paths {
        let passive = idle_call("GET", p, &tok, "");
        assert!(!passive.starts_with("HTTP/1.1 401"), "{p}: {passive}");
        assert_eq!(last_seen_for_test(&tok), Some(seen), "{p}");
    }
    for p in [
        "/host/overview",
        "/host/hardware",
        "/host/idrac",
        "/host/clock",
        "/host/cert",
        "/host/update",
        "/host/ports",
        "/logs/serial",
        "/logs/guest",
        "/logs/guest/0",
        "/console/fb",
        "/perc/guests",
        "/perc/disks",
        "/perc/library/status",
        "/perc/topology",
        "/perc/metering",
        "/perc/snapshots",
        "/perc/snapshot/status",
        "/audit/export.json",
        "/vms",
        "/images",
        "/iso/deploy",
        "/iso/install",
        "/iso/attach",
        "/iso/firmware",
        "/iso/uefi",
        "/fw",
    ] {
        advance_for_test(1);
        now += 1;
        auth_call("GET", p, &tok, "");
        assert_eq!(last_seen_for_test(&tok), Some(now), "{p}");
        assert!(
            idle_call("GET", p, "00", "").starts_with("HTTP/1.1 401"),
            "{p}"
        );
    }
    for (method, p, body) in [
        (
            "POST",
            "/auth/session-policy",
            "{\"idle_mins\":30,\"max_mins\":480}",
        ),
        ("POST", "/host/ports/reset", ""),
        ("POST", "/vms/1/stop", ""),
        ("DELETE", "/vms/1", ""),
        ("DELETE", "/perc/guests/disk/0/seed", ""),
    ] {
        advance_for_test(1);
        now += 1;
        idle_call(method, p, &tok, body);
        assert_eq!(last_seen_for_test(&tok), Some(now), "{method} {p}");
    }
    crate::mgmt::operator::reset_for_test();
    let r = idle_call("GET", "/vms", BRINGUP_AUTH_TOKEN, "");
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
}

#[test]
fn e10_lru_evicts_the_unattended_tab() {
    use crate::mgmt::operator::advance_for_test;
    let tab = e10_session();
    let login = || {
        auth_token(&auth_call(
            "POST",
            "/auth/login",
            "",
            "vikkp\ncorrect-horse",
        ))
    };
    let cli: Vec<String> = (1..8)
        .map(|_| {
            advance_for_test(1);
            login()
        })
        .collect();
    advance_for_test(10);
    for t in &cli {
        auth_call("GET", "/vms", t, "");
    }
    advance_for_test(10);
    assert!(idle_call("GET", "/host/overview", &tab, "").starts_with("HTTP/1.1 200"));
    login();
    assert!(idle_call("GET", "/host/overview", &tab, "").starts_with("HTTP/1.1 401"));
    for t in &cli {
        assert!(auth_call("GET", "/vms", t, "").starts_with("HTTP/1.1 200"));
    }
    crate::mgmt::operator::reset_for_test();
}

#[test]
fn in_place_json_matches_the_copied_reply() {
    let body = br#"{"ok":true,"rows":[1,2,3]}"#;
    let mut copied = [0u8; 1024];
    let want = format_http_response(200, "application/json", body, &mut copied).unwrap();
    let mut out = [0u8; 1024];
    let got = super::render_json_in_place(&mut out, 512, |b| {
        b[..body.len()].copy_from_slice(body);
        body.len()
    })
    .unwrap();
    assert_eq!(&out[..got], &copied[..want]);

    let n = super::render_json_in_place(&mut out, 512, |_| 0).unwrap();
    assert!(out[..n].starts_with(b"HTTP/1.1 409"));
    let mut tiny = [0u8; 300];
    let n = super::render_json_in_place(&mut tiny, 512, |_| unreachable!()).unwrap();
    assert!(tiny[..n].starts_with(b"HTTP/1.1 409"));

    let _ = crate::mgmt::operator::restore(&[]);
    let hw =
        exchange("GET /host/hardware HTTP/1.1\r\nAuthorization: Bearer raynu-v-bringup\r\n\r\n");
    assert!(hw.starts_with("HTTP/1.1 200"), "{hw}");
    let (head, json) = hw.split_once("\r\n\r\n").unwrap();
    assert!(head.contains(&format!("Content-Length: {}\r\n", json.len())));
    assert!(
        json.starts_with("{\"topo\":") && json.ends_with("]}"),
        "{json}"
    );
    assert!(json.contains("\"storage\":{"), "{json}");

    // E10: a background /host/hardware poll uses passive auth and does not
    // extend the idle session timer.
    let tab = e10_session();
    let seen = crate::mgmt::operator::last_seen_for_test(&tab).unwrap();
    crate::mgmt::operator::advance_for_test(60);
    let idle_hw = idle_call("GET", "/host/hardware", &tab, "");
    assert!(idle_hw.starts_with("HTTP/1.1 200"), "{idle_hw}");
    assert_eq!(
        crate::mgmt::operator::last_seen_for_test(&tab),
        Some(seen),
        "idle /host/hardware must not extend the session"
    );
    crate::mgmt::operator::reset_for_test();
}

#[test]
fn e7_rbac_roles_and_forbidden() {
    use crate::mgmt::operator;
    operator::reset_for_test();
    let creds = "vikkp\ncorrect-horse";
    let admin = auth_token(&auth_call(
        "POST",
        "/auth/operator",
        BRINGUP_AUTH_TOKEN,
        creds,
    ));
    let me = auth_call("GET", "/auth/me", &admin, "");
    assert!(me.starts_with("HTTP/1.1 200"), "{me}");
    assert!(me.contains("\"user\":\"vikkp\""), "{me}");
    assert!(me.contains("\"role\":\"admin\""), "{me}");
    assert!(me.contains("\"primary\":true"), "{me}");

    let created = auth_call(
        "POST",
        "/auth/users",
        &admin,
        "{\"name\":\"reader\",\"password\":\"correct-horse\",\"role\":\"auditor\"}",
    );
    assert!(created.starts_with("HTTP/1.1 200"), "{created}");
    let listed = auth_call("GET", "/auth/users", &admin, "");
    assert!(listed.contains("\"name\":\"vikkp\""), "{listed}");
    assert!(listed.contains("\"name\":\"reader\""), "{listed}");
    assert!(
        !listed.contains("salt") && !listed.contains("hash"),
        "{listed}"
    );

    let reader = auth_token(&auth_call(
        "POST",
        "/auth/login",
        "",
        "reader\ncorrect-horse",
    ));
    let clock = auth_call("GET", "/host/clock", &reader, "");
    assert!(clock.starts_with("HTTP/1.1 200"), "{clock}");
    let denied = auth_call("POST", "/host/poweroff", &reader, "");
    assert!(denied.starts_with("HTTP/1.1 403 Forbidden"), "{denied}");
    assert!(denied.contains("\"reason\":\"forbidden\""), "{denied}");
    assert!(denied.contains("\"role\":\"auditor\""), "{denied}");
    assert!(denied.contains("\"required\":\"admin\""), "{denied}");
    let users_denied = auth_call("GET", "/auth/users", &reader, "");
    assert!(users_denied.starts_with("HTTP/1.1 403"), "{users_denied}");

    let gone = auth_call("DELETE", "/auth/users/vikkp", &admin, "");
    assert!(gone.starts_with("HTTP/1.1 409"), "{gone}");
    assert!(gone.contains("primary_account"), "{gone}");
    let deleted = auth_call("DELETE", "/auth/users/reader", &admin, "");
    assert!(deleted.starts_with("HTTP/1.1 200"), "{deleted}");
    let revoked = auth_call("GET", "/host/clock", &reader, "");
    assert!(revoked.starts_with("HTTP/1.1 401"), "{revoked}");
    operator::reset_for_test();
}
