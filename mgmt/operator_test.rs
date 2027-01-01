use super::*;
use crate::mgmt::api::{auth_allows, BRINGUP_AUTH_TOKEN};
use crate::mgmt::host_overview::{overview_json, OVERVIEW_BODY_CAP};

const PASS: &str = "correct-horse";
const GOOD: &str = "vikkp\ncorrect-horse";
const BAD: &str = "vikkp\nwrong-password";
const WALL: u64 = 1_800_000_000;

fn call(path: &str, token: Option<&str>, body: &str) -> (u16, String) {
    match operator_rest(RestMethod::Post, path, token, body) {
        OperatorHttp::Json { status, len, body } => {
            (status, String::from_utf8(body[..len].to_vec()).unwrap())
        }
        OperatorHttp::Unauthorized => (401, "unauthorized".into()),
        OperatorHttp::Forbidden { role, required } => (
            403,
            format!(
                "{{\"ok\":false,\"reason\":\"forbidden\",\"role\":\"{}\",\"required\":\"{}\"}}",
                role.as_str(),
                required.as_str()
            ),
        ),
        OperatorHttp::Bad => (400, "bad request".into()),
        OperatorHttp::NotMine => (404, String::new()),
    }
}

fn status() -> String {
    match operator_rest(RestMethod::Get, "/auth/operator", None, "") {
        OperatorHttp::Json { status, len, body } => {
            assert_eq!(status, 200);
            assert!(len > 0 && len <= 256);
            String::from_utf8(body[..len].to_vec()).unwrap()
        }
        _ => panic!("status"),
    }
}

fn overview() -> String {
    let mut buf = [0u8; OVERVIEW_BODY_CAP];
    let n = overview_json(&mut buf);
    assert!(n > 0 && n <= OVERVIEW_BODY_CAP);
    String::from_utf8(buf[..n].to_vec()).unwrap()
}

fn field(json: &str, key: &str) -> String {
    let rest = json.split(&format!("\"{key}\":\"")).nth(1).expect(json);
    rest.split('"').next().unwrap().to_string()
}

fn reason(r: &str) -> String {
    format!("{{\"ok\":false,\"reason\":\"{r}\"}}")
}

fn locked_body(secs: u64) -> (u16, String) {
    (
        429,
        format!("{{\"ok\":false,\"reason\":\"locked\",\"retry_after\":{secs}}}"),
    )
}

fn token(reply: (u16, String)) -> String {
    assert_eq!(reply.0, 200, "{}", reply.1);
    field(&reply.1, "token")
}

fn login_ok(body: &str) -> String {
    token(call("/auth/login", None, body))
}

fn advance(secs: u64) {
    with_state(|s| {
        s.clock.mono += secs;
        if let Some(Some(w)) = s.clock.wall.as_mut() {
            *w += secs;
        }
    });
}

fn set_wall(w: Option<u64>) {
    with_state(|s| s.clock.wall = Some(w));
}

fn wall() -> u64 {
    wall_secs().unwrap()
}

fn fails() -> u8 {
    with_state(|s| s.fail_count)
}

fn logs() -> Vec<String> {
    with_state(|s| s.clock.log.clone())
}

fn account() -> Account {
    with_state(|s| s.account.unwrap())
}

fn setup() -> String {
    reset_for_test();
    set_wall(Some(WALL));
    token(call("/auth/operator", Some(BRINGUP_AUTH_TOKEN), GOOD))
}

fn code_at(secret: &[u8; 20], t: u64) -> String {
    String::from_utf8(totp::code_for_step(secret, t / 30).to_vec()).unwrap()
}

/// A six-digit code outside the acceptance window.
fn wrong_code(secret: &[u8; 20]) -> String {
    let t = wall();
    let valid = [
        code_at(secret, t - 30),
        code_at(secret, t),
        code_at(secret, t + 30),
    ];
    (0..)
        .map(|i| format!("{i:06}"))
        .find(|c| !valid.contains(c))
        .unwrap()
}

fn enroll(tok: &str) -> [u8; 20] {
    let (st, body) = call("/auth/totp/enroll", Some(tok), "");
    assert_eq!(st, 200, "{body}");
    let mut secret = [0u8; 20];
    assert_eq!(
        totp::base32_decode(&field(&body, "secret"), &mut secret),
        Some(20)
    );
    secret
}

/// Enable TOTP and move to the next step so a fresh code exists.
fn enable_totp(tok: &str) -> [u8; 20] {
    let secret = enroll(tok);
    let body = format!("{{\"code\":\"{}\"}}", code_at(&secret, wall()));
    assert_eq!(
        call("/auth/totp/confirm", Some(tok), &body),
        (200, "{\"ok\":true,\"totp\":true}".into())
    );
    advance(30);
    secret
}

fn with_code(code: &str) -> String {
    format!("{GOOD}\n{code}")
}

fn reseal(buf: &mut [u8; 512]) {
    let sum = checksum(&buf[..CHECK_OFF]);
    buf[CHECK_OFF..].copy_from_slice(&sum.to_le_bytes());
}

/// Bytes the version 1 encoder wrote for `vikkp` / `correct-horse`.
fn v1_sector() -> [u8; 512] {
    let mut b = [0u8; 512];
    b[..8].copy_from_slice(b"RAYNUOPR");
    b[8] = 1;
    b[9] = 5;
    b[10..15].copy_from_slice(b"vikkp");
    for i in 0..16 {
        b[42 + i] = i as u8;
    }
    let hash = "fa13bd8b8ab8c59862b8efe505a7cd1d3d7ba2ae1b2c5e7523b4f53414dcf3ae";
    b[58..74].copy_from_slice(&hex_decode_16(&hash[..32]).unwrap());
    b[74..90].copy_from_slice(&hex_decode_16(&hash[32..]).unwrap());
    b[508..].copy_from_slice(&5710u32.to_le_bytes());
    b
}

#[test]
fn v1_sector_decodes_with_defaults_and_signs_in() {
    reset_for_test();
    let v1 = v1_sector();
    let a = decode(&v1).unwrap();
    assert_eq!(a.name_str(), "vikkp");
    assert!(!a.totp_enabled);
    assert_eq!(a.totp_secret, [0; 20]);
    assert_eq!((a.idle_timeout_mins, a.max_session_mins), (30, 480));

    // Version 1 never interpreted the tail.
    let mut noisy = v1;
    noisy[90..508].fill(0x5a);
    reseal(&mut noisy);
    assert_eq!(decode(&noisy), Some(a));

    assert!(restore(&v1));
    assert!(copy_dirty().is_none(), "reading v1 does not rewrite it");
    let tok = login_ok(GOOD);
    let (st, _) = call(
        "/auth/session-policy",
        Some(&tok),
        "{\"idle_mins\":45,\"max_mins\":600}",
    );
    assert_eq!(st, 200);
    let v2 = copy_dirty().unwrap().1;
    assert_eq!(&v2[..8], b"RAYNUOPR");
    assert_eq!(v2[8], 2);
    assert_eq!(v2[9..90], v1[9..90]);
    reset_for_test();
    assert!(restore(&v2));
    login_ok(GOOD);
}

#[test]
fn v2_sector_round_trips_and_rejects_corruption() {
    let mut a = decode(&v1_sector()).unwrap();
    a.totp_enabled = true;
    a.totp_secret = *b"12345678901234567890";
    a.idle_timeout_mins = 1440;
    a.max_session_mins = 10080;
    let mut buf = [0u8; 512];
    assert!(encode(&a, &mut buf));
    assert_eq!(buf[8], 2);
    assert_eq!(decode(&buf), Some(a));
    for off in [OFF_TOTP_ON, OFF_TOTP, OFF_IDLE, OFF_MAX, 300, CHECK_OFF] {
        let mut bad = buf;
        bad[off] ^= 0x40;
        assert!(decode(&bad).is_none(), "offset {off}");
    }
    let mut future = buf;
    future[8] = 3;
    reseal(&mut future);
    assert!(decode(&future).is_none());

    let mut zero = buf;
    zero[OFF_IDLE..OFF_MAX + 2].fill(0);
    reseal(&mut zero);
    let z = decode(&zero).unwrap();
    assert_eq!((z.idle_timeout_mins, z.max_session_mins), (30, 480));
    assert!(z.totp_enabled);

    let mut odd = buf;
    odd[OFF_IDLE..OFF_IDLE + 2].copy_from_slice(&1u16.to_le_bytes());
    reseal(&mut odd);
    let o = decode(&odd).unwrap();
    assert_eq!((o.idle_timeout_mins, o.max_session_mins), (30, 480));

    let bad_policy = Account {
        idle_timeout_mins: 60,
        max_session_mins: 30,
        ..a
    };
    assert!(!encode(&bad_policy, &mut buf));
    assert!(!format!("{a:?}").contains("totp_secret"));
}

#[test]
fn status_never_leaks_secrets() {
    let tok = setup();
    let pending = enroll(&tok);
    let leak = |secret: &[u8; 20]| {
        let mut b32 = [0u8; 32];
        totp::base32_encode(secret, &mut b32).unwrap();
        let b32 = String::from_utf8(b32.to_vec()).unwrap();
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let a = account();
        for body in [status(), overview()] {
            for needle in [
                b32.clone(),
                hex(secret),
                hex(&a.salt),
                hex(&a.hash),
                tok.clone(),
                "secret".into(),
                "salt".into(),
                "hash".into(),
                "otpauth".into(),
            ] {
                assert!(!body.contains(&needle), "{needle} in {body}");
            }
        }
        for line in logs() {
            assert!(!line.contains(&b32) && !line.contains("otpauth"), "{line}");
        }
    };
    leak(&pending);
    let code = code_at(&pending, wall());
    assert_eq!(call("/auth/totp/confirm", Some(&tok), &code).0, 200);
    leak(&pending);
}

#[test]
fn worst_case_bodies_fit() {
    reset_for_test();
    set_wall(Some(WALL));
    let name = "n".repeat(NAME_MAX);
    let creds = format!("{name}\n{PASS}");
    let tok = token(call("/auth/operator", Some(BRINGUP_AUTH_TOKEN), &creds));
    let (st, body) = call(
        "/auth/session-policy",
        Some(&tok),
        "{\"idle_mins\":1440,\"max_mins\":10080}",
    );
    assert_eq!(st, 200, "{body}");
    for _ in 1..SESSION_CAP {
        login_ok(&creds);
    }
    let (st, body) = call("/auth/totp/enroll", Some(&tok), "");
    assert_eq!(st, 200);
    assert!(body.ends_with("\"period\":30,\"digits\":6}"));
    for _ in 0..LOCKOUT_THRESHOLD {
        call("/auth/login", None, BAD);
    }
    let s = status();
    assert!(s.contains("\"sessions\":8,\"idle_mins\":1440,\"max_mins\":10080"));
    assert!(s.contains("\"locked\":true,\"retry_after\":300"));
    let ov = overview();
    assert!(ov.contains(&format!(",\"operator\":{s},\"cert\":")), "{ov}");
    assert!(ov.ends_with("}}"));
    let mut buf = [0u8; 256];
    assert!(status_body(&mut buf, Some([0xab; 16])) > 0);
}

#[test]
fn sessions_coexist_and_the_ninth_evicts_lru() {
    let browser = setup();
    advance(1);
    let cli = login_ok(GOOD);
    assert_ne!(browser, cli);
    assert!(auth_allows(Some(&browser)) && auth_allows(Some(&cli)));
    assert_eq!(
        status(),
        "{\"ok\":true,\"set\":true,\"name\":\"vikkp\",\"totp\":false,\"sessions\":2,\
         \"idle_mins\":30,\"max_mins\":480,\"locked\":false,\"retry_after\":0}"
    );
    let mut rest = Vec::new();
    for _ in 2..SESSION_CAP {
        advance(1);
        rest.push(login_ok(GOOD));
    }
    advance(1);
    assert!(auth_allows(Some(&browser)));
    let ninth = login_ok(GOOD);
    assert!(!auth_allows(Some(&cli)), "least recently used goes");
    assert!(auth_allows(Some(&browser)) && auth_allows(Some(&ninth)));
    assert!(rest.iter().all(|t| auth_allows(Some(t))));
    assert!(status().contains("\"sessions\":8,"));
}

#[test]
fn logout_routes_and_password_change() {
    let a = setup();
    let b = login_ok(GOOD);
    let c = login_ok(GOOD);
    assert_eq!(
        call("/auth/logout", Some(&a), ""),
        (200, "{\"ok\":true,\"revoked\":1}".into())
    );
    assert!(!auth_allows(Some(&a)));
    assert_eq!(call("/auth/logout", Some(&a), "").0, 401);
    assert!(auth_allows(Some(&b)) && auth_allows(Some(&c)));
    assert_eq!(
        call("/auth/logout/all", Some(&b), ""),
        (200, "{\"ok\":true,\"revoked\":2}".into())
    );
    assert!(!auth_allows(Some(&b)) && !auth_allows(Some(&c)));
    assert!(status().contains("\"sessions\":0,"));

    let d = login_ok(GOOD);
    let e = login_ok(GOOD);
    let f = token(call("/auth/operator", Some(&d), "vikkp\nanother-pass"));
    assert!(!auth_allows(Some(&d)) && !auth_allows(Some(&e)));
    assert!(auth_allows(Some(&f)));
}

#[test]
fn e10_routes_need_a_bearer_and_an_account() {
    reset_for_test();
    set_wall(Some(WALL));
    for p in E10_PATHS {
        assert_eq!(call(p, None, "").0, 401, "{p}");
        assert_eq!(
            call(p, Some(BRINGUP_AUTH_TOKEN), ""),
            (409, reason("no_account")),
            "{p}"
        );
    }
    setup();
    for p in E10_PATHS {
        assert_eq!(call(p, None, "").0, 401, "{p}");
        assert_eq!(call(p, Some(BRINGUP_AUTH_TOKEN), "").0, 401, "{p}");
        assert!(matches!(
            operator_rest(RestMethod::Get, p, None, ""),
            OperatorHttp::Bad
        ));
    }
}

#[test]
fn idle_expiry_slides_with_activity() {
    let a = setup();
    let idle = login_ok(GOOD);
    for _ in 0..3 {
        advance(30 * 60 - 1);
        assert!(auth_allows(Some(&a)));
    }
    assert!(!auth_allows(Some(&idle)));
    assert_eq!(logs(), ["boot: E10 session expired"]);
    advance(30 * 60);
    assert!(status().contains("\"sessions\":0,"));
    assert!(!auth_allows(Some(&a)));
}

#[test]
fn absolute_expiry_ignores_activity() {
    let a = setup();
    let mut age = 0;
    while age + 600 < 480 * 60 {
        advance(600);
        age += 600;
        assert!(auth_allows(Some(&a)));
    }
    advance(480 * 60 - age - 1);
    assert!(auth_allows(Some(&a)));
    advance(1);
    assert!(!auth_allows(Some(&a)));
}

#[test]
fn session_policy_validates_persists_and_applies() {
    let a = setup();
    for bad in [
        "",
        "{}",
        "{\"idle_mins\":4,\"max_mins\":480}",
        "{\"idle_mins\":1441,\"max_mins\":2000}",
        "{\"idle_mins\":5,\"max_mins\":14}",
        "{\"idle_mins\":5,\"max_mins\":10081}",
        "{\"idle_mins\":60,\"max_mins\":59}",
        "{\"idle_mins\":99999,\"max_mins\":480}",
        "{\"idle_mins\":\"30\",\"max_mins\":480}",
        "{\"idle_mins\":-30,\"max_mins\":480}",
        "{\"idle_mins\":030,\"max_mins\":480}",
        "{\"idle_mins\":30.5,\"max_mins\":480}",
        "{\"idle_mins\":30}",
        "{\"idle_mins\":30,\"idle_mins\":30,\"max_mins\":480}",
        "{\"idle_mins\":30,\"max_mins\":480,\"x\":1}",
        "{\"idle_mins\":30,\"max_mins\":480,}",
        "{\"idle_mins\":30,\"max_mins\":480}x",
    ] {
        assert_eq!(call("/auth/session-policy", Some(&a), bad).0, 400, "{bad}");
    }
    assert_eq!(account().idle_timeout_mins, 30);
    let (gen, _) = copy_dirty().unwrap();
    ack_dirty(gen);
    assert_eq!(
        call(
            "/auth/session-policy",
            Some(&a),
            " { \"max_mins\" : 15, \"idle_mins\": 5 }\n"
        ),
        (200, "{\"ok\":true,\"idle_mins\":5,\"max_mins\":15}".into())
    );
    let saved = decode(&copy_dirty().unwrap().1).unwrap();
    assert_eq!((saved.idle_timeout_mins, saved.max_session_mins), (5, 15));
    assert_eq!(
        call(
            "/auth/session-policy",
            Some(&a),
            "{\"idle_mins\":20,\"max_mins\":20}"
        )
        .0,
        200
    );
    advance(20 * 60);
    assert!(!auth_allows(Some(&a)));
}

#[test]
fn lockout_after_five_failures() {
    let live = setup();
    for i in 0..4 {
        let body = if i % 2 == 0 {
            BAD
        } else {
            "nobody\ncorrect-horse"
        };
        assert_eq!(call("/auth/login", None, body).0, 401);
    }
    assert_eq!(fails(), 4);
    assert_eq!(call("/auth/login", None, BAD), locked_body(300));
    assert_eq!(fails(), 0);
    assert_eq!(logs(), ["boot: E10 auth lockout secs=300"]);
    assert_eq!(call("/auth/login", None, GOOD), locked_body(300));
    advance(100);
    assert_eq!(call("/auth/login", None, BAD), locked_body(200));
    assert_eq!(call("/auth/login", None, "garbage"), locked_body(200));
    assert!(status().contains("\"locked\":true,\"retry_after\":200"));
    assert!(auth_allows(Some(&live)));
    advance(199);
    assert_eq!(call("/auth/login", None, GOOD), locked_body(1));
    advance(1);
    assert!(status().contains("\"locked\":false,\"retry_after\":0"));
    login_ok(GOOD);
    assert_eq!(with_state(|s| (s.fail_count, s.locked_until_s)), (0, 0));
}

#[test]
fn failure_window_and_success_reset() {
    setup();
    for _ in 0..4 {
        call("/auth/login", None, BAD);
    }
    login_ok(GOOD);
    assert_eq!(fails(), 0);
    for _ in 0..4 {
        call("/auth/login", None, BAD);
    }
    advance(LOCKOUT_SECS + 1);
    assert_eq!(call("/auth/login", None, BAD).0, 401);
    assert_eq!(fails(), 1);
    for _ in 0..3 {
        advance(LOCKOUT_SECS);
        assert_eq!(call("/auth/login", None, BAD).0, 401);
    }
    assert_eq!(call("/auth/login", None, BAD), locked_body(300));
}

#[test]
fn totp_enroll_confirm_login_disable() {
    let tok = setup();
    let t = Some(tok.as_str());
    assert_eq!(
        call("/auth/totp/confirm", t, "123456"),
        (409, reason("no_pending"))
    );
    set_wall(None);
    assert_eq!(
        call("/auth/totp/enroll", t, ""),
        (409, reason("clock_unsynced"))
    );
    set_wall(Some(WALL));

    let (gen, _) = copy_dirty().unwrap();
    ack_dirty(gen);
    let (st, body) = call("/auth/totp/enroll", t, "");
    assert_eq!(st, 200);
    let b32 = field(&body, "secret");
    assert_eq!(b32.len(), 32);
    assert_eq!(
        body,
        format!(
            "{{\"ok\":true,\"secret\":\"{b32}\",\"uri\":\"otpauth://totp/RayNu-V:vikkp?secret={b32}&issuer=RayNu-V\",\"period\":30,\"digits\":6}}"
        )
    );
    assert!(!account().totp_enabled);
    assert!(copy_dirty().is_none(), "pending secret stays in RAM");
    login_ok(GOOD);

    let mut secret = [0u8; 20];
    totp::base32_decode(&b32, &mut secret).unwrap();
    let first = code_at(&secret, wall());
    assert_eq!(
        call("/auth/totp/confirm", t, &wrong_code(&secret)),
        (401, reason("bad_code"))
    );
    assert_eq!(call("/auth/totp/confirm", t, "{\"code\":123456}").0, 400);
    assert_eq!(call("/auth/totp/confirm", t, "{\"pin\":\"123456\"}").0, 400);
    set_wall(None);
    assert_eq!(
        call("/auth/totp/confirm", t, &first),
        (409, reason("clock_unsynced"))
    );
    set_wall(Some(WALL));
    assert_eq!(
        call(
            "/auth/totp/confirm",
            t,
            &format!("{{\"code\":\"{first}\"}}")
        ),
        (200, "{\"ok\":true,\"totp\":true}".into())
    );
    assert_eq!(
        with_state(|s| (s.pending_on, s.pending_totp, s.last_totp_step)),
        (false, [0; 20], WALL / 30)
    );
    let saved = decode(&copy_dirty().unwrap().1).unwrap();
    assert!(saved.totp_enabled);
    assert_eq!(saved.totp_secret, secret);
    assert_eq!(logs(), ["boot: E10 totp enabled"]);
    assert!(status().contains("\"totp\":true"));
    assert_eq!(
        call("/auth/totp/enroll", t, ""),
        (409, reason("totp_enabled"))
    );
    assert_eq!(
        call("/auth/totp/confirm", t, &first),
        (409, reason("no_pending"))
    );

    // Login.
    for _ in 0..6 {
        assert_eq!(
            call("/auth/login", None, GOOD),
            (401, reason("totp_required"))
        );
        assert_eq!(
            call("/auth/login", None, &with_code("")),
            (401, reason("totp_required"))
        );
    }
    assert_eq!(fails(), 0);
    assert_eq!(
        call("/auth/login", None, &with_code(&first)),
        (401, reason("bad_totp")),
        "the confirm code is spent"
    );
    assert_eq!(fails(), 1);
    assert_eq!(
        call("/auth/login", None, &with_code(&wrong_code(&secret))),
        (401, reason("bad_totp"))
    );
    assert_eq!(fails(), 2);
    advance(30);
    let code = code_at(&secret, wall());
    login_ok(&with_code(&code));
    assert_eq!(fails(), 0);
    assert_eq!(
        call("/auth/login", None, &with_code(&code)),
        (401, reason("bad_totp"))
    );
    assert_eq!(fails(), 1);

    let now = wall();
    set_wall(None);
    assert_eq!(
        call("/auth/login", None, &with_code(&code)),
        (503, reason("clock_unsynced"))
    );
    set_wall(Some(now));

    // Disable.
    advance(30);
    let code = code_at(&secret, wall());
    let off = |p: &str, c: &str| {
        call(
            "/auth/totp/disable",
            t,
            &format!("{{\"password\":\"{p}\",\"code\":\"{c}\"}}"),
        )
    };
    assert_eq!(off("wrong-password", &code), (401, reason("bad_password")));
    assert_eq!(fails(), 2);
    assert_eq!(off(PASS, &wrong_code(&secret)), (401, reason("bad_totp")));
    assert_eq!(fails(), 3);
    assert_eq!(off(PASS, ""), (401, reason("totp_required")));
    assert!(account().totp_enabled);
    assert_eq!(
        off(PASS, &code),
        (200, "{\"ok\":true,\"totp\":false}".into())
    );
    let saved = decode(&copy_dirty().unwrap().1).unwrap();
    assert!(!saved.totp_enabled);
    assert_eq!(account().totp_secret, [0; 20]);
    assert_eq!(logs().last().unwrap(), "boot: E10 totp disabled");
    login_ok(GOOD);
}

#[test]
fn bad_totp_reaches_lockout_and_blocks_disable() {
    let tok = setup();
    let secret = enable_totp(&tok);
    let bad = with_code(&wrong_code(&secret));
    for _ in 0..4 {
        assert_eq!(call("/auth/login", None, &bad).0, 401);
    }
    assert_eq!(call("/auth/login", None, &bad), locked_body(300));
    let good = code_at(&secret, wall());
    assert_eq!(
        call("/auth/login", None, &with_code(&good)),
        locked_body(300)
    );
    let body = format!("{{\"password\":\"{PASS}\",\"code\":\"{good}\"}}");
    assert_eq!(
        call("/auth/totp/disable", Some(&tok), &body),
        locked_body(300)
    );
    assert!(auth_allows(Some(&tok)));
}

#[test]
fn totp_survives_password_change_and_reboot() {
    let tok = setup();
    let secret = enable_totp(&tok);
    call(
        "/auth/session-policy",
        Some(&tok),
        "{\"idle_mins\":10,\"max_mins\":60}",
    );
    let fresh = token(call("/auth/operator", Some(&tok), "vikkp\nnew\"pass<1>"));
    let sector = copy_dirty().unwrap().1;
    reset_for_test();
    set_wall(Some(WALL + 600));
    assert!(restore(&sector));
    let a = account();
    assert!(a.totp_enabled && a.totp_secret == secret);
    assert_eq!((a.idle_timeout_mins, a.max_session_mins), (10, 60));
    assert!(!auth_allows(Some(&fresh)));
    let creds = "vikkp\r\nnew\"pass<1>";
    assert_eq!(
        call("/auth/login", None, creds),
        (401, reason("totp_required"))
    );
    let tok = login_ok(&format!("{creds}\r\n{}\r\n", code_at(&secret, wall())));
    advance(30);
    let body = format!(
        "{{\"code\":\"{}\",\"password\":\"new\\\"pass\\u003c1>\"}}",
        code_at(&secret, wall())
    );
    assert_eq!(call("/auth/totp/disable", Some(&tok), &body).0, 200);
}

#[test]
fn disable_without_totp_clears_pending() {
    let tok = setup();
    enroll(&tok);
    let body = format!("{{\"password\":\"{PASS}\"}}");
    assert_eq!(call("/auth/totp/disable", Some(&tok), &body).0, 200);
    assert!(!with_state(|s| s.pending_on));
    // A third line is ignored while TOTP is off.
    login_ok(&with_code("123456"));
    assert_eq!(call("/auth/login", None, &with_code("1\n2")).0, 400);
}

#[test]
fn enroll_reads_the_host_wall_clock() {
    let tok = setup();
    with_state(|s| s.clock.wall = None);
    crate::mgmt::host_clock::clear_for_test();
    assert_eq!(
        call("/auth/totp/enroll", Some(&tok), ""),
        (409, reason("clock_unsynced"))
    );
    crate::mgmt::host_clock::note_sync(WALL);
    let secret = enroll(&tok);
    let unix = crate::mgmt::host_clock::wall_unix_now().unwrap();
    let reply = call("/auth/totp/confirm", Some(&tok), &code_at(&secret, unix));
    crate::mgmt::host_clock::clear_for_test();
    assert_eq!(reply.0, 200, "{}", reply.1);
}

#[test]
fn passive_checks_leave_the_idle_timer_alone() {
    use crate::mgmt::api::auth_allows_passive;
    reset_for_test();
    assert!(auth_allows_passive(Some(BRINGUP_AUTH_TOKEN)));
    assert!(!auth_allows_passive(None));
    assert!(!auth_allows_passive(Some("wrong")));

    let tab = setup();
    let seen = last_seen_for_test(&tab).unwrap();
    assert!(!auth_allows_passive(Some(BRINGUP_AUTH_TOKEN)));
    assert!(!session_matches_passive("nope"));
    for _ in 0..5 {
        advance(300);
        assert!(session_matches_passive(&tab));
        assert!(auth_allows_passive(Some(&tab)));
        assert_eq!(last_seen_for_test(&tab), Some(seen));
    }
    assert!(logs().is_empty());
    advance(300);
    assert!(!session_matches_passive(&tab));
    assert_eq!(logs(), ["boot: E10 session expired"]);
    assert_eq!(last_seen_for_test(&tab), None);
}

#[test]
fn active_checks_outlive_idle_until_max() {
    let cli = setup();
    let start = last_seen_for_test(&cli).unwrap();
    for i in 1..48 {
        advance(600);
        assert!(auth_allows(Some(&cli)));
        assert_eq!(last_seen_for_test(&cli), Some(start + i * 600));
    }
    advance(600);
    assert!(!auth_allows(Some(&cli)));
}

#[test]
fn passive_polls_do_not_beat_active_sessions_in_lru() {
    let tab = setup();
    let mut cli = Vec::new();
    for _ in 1..SESSION_CAP {
        advance(1);
        cli.push(login_ok(GOOD));
    }
    advance(10);
    for t in &cli {
        assert!(auth_allows(Some(t)));
    }
    advance(10);
    assert!(session_matches_passive(&tab));
    let ninth = login_ok(GOOD);
    assert!(!auth_allows(Some(&tab)), "the unattended tab goes first");
    assert!(cli.iter().all(|t| auth_allows(Some(t))));
    assert!(auth_allows(Some(&ninth)));
}

#[test]
fn ack_dirty_scrubs_the_staged_sector() {
    let tok = setup();
    let secret = enable_totp(&tok);
    let (gen, sector) = copy_dirty().unwrap();
    assert_eq!(sector[91..111], secret);
    ack_dirty(gen.wrapping_sub(1));
    assert_eq!(copy_dirty(), Some((gen, sector)), "a stale ack keeps it");
    ack_dirty(gen);
    assert!(copy_dirty().is_none());
    assert_eq!(with_state(|s| s.dirty), [0u8; 512]);
}

#[test]
fn disabling_totp_clears_failures() {
    let tok = setup();
    let secret = enable_totp(&tok);
    for _ in 0..4 {
        call("/auth/login", None, BAD);
    }
    assert_eq!(fails(), 4);
    let body = format!(
        "{{\"password\":\"{PASS}\",\"code\":\"{}\"}}",
        code_at(&secret, wall())
    );
    assert_eq!(call("/auth/totp/disable", Some(&tok), &body).0, 200);
    assert_eq!(with_state(|s| (s.fail_count, s.locked_until_s)), (0, 0));
    assert_eq!(call("/auth/login", None, BAD).0, 401);
}
