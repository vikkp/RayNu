use super::*;

#[test]
fn webui_embedded_and_branded() {
    assert!(webui_present());
    assert!(webui_len() > 500);
    assert!(app_js_len() > 100);
    assert!(app_css_len() > 100);
    assert!(app_js_len() + 512 <= crate::mgmt::http::HTTP_RESPONSE_CAP);
    assert!(app_css_len() + 512 <= crate::mgmt::http::HTTP_RESPONSE_CAP);
    assert!(webui_len() + 512 <= crate::mgmt::http::HTTP_RESPONSE_CAP);
    assert!(webui_html_wires_api());
    assert!(spa_operator_surface_present());
    let html = include_str!("../assets/webui.html");
    assert!(html.contains("window.__raynu"));
    assert!(html.contains("<script src=\"/app.js\"></script>"));
    assert!(html.contains("<link rel=\"stylesheet\" href=\"/app.css\"/>"));
    assert_eq!(SECTION_WEBUI, ".aswebui");
    assert!(SECTION_WEBUI.len() <= 8);
}

#[test]
fn lazy_load_latches_on_first_use() {
    reset_webui_loaded_for_test();
    assert!(!webui_was_loaded());
    let a = load_webui().expect("webui");
    assert!(webui_was_loaded());
    let b = load_webui().expect("webui again");
    assert_eq!(a.as_ptr(), b.as_ptr());
}

#[test]
fn webui_list_start_stop() {
    assert!(prop_webui_list_start_stop());
}

#[test]
fn zstd_gap_documented() {
    assert!(WEBUI_ZSTD_GAP_NOTE.contains("zstd"));
}

/// The page is one script. A bracket that does not close leaves Sign in
/// with no handler and the tiles on their HTML defaults.
#[test]
fn spa_script_brackets_balance() {
    let html = include_str!("../assets/webui.html");
    let start = html.find("<script>").expect("script open");
    let body = &html[start + "<script>".len()..];
    let end = body.find("</script>").expect("script close");
    let js = &body[..end];
    assert!(
        js.contains("async function saveCpu"),
        "vCPU save is a function the Guests row calls"
    );
    assert!(js.contains("b.host_cores"));
    assert!(js.contains("They share one host core in this build."));
    assert!(js.contains(
        "Each vCPU runs on its own host core while there are enough ("
    ));
    assert!(
        bracket_fault(js).is_none(),
        "SPA script brackets: {:?}",
        bracket_fault(js)
    );
}

fn bracket_fault(js: &str) -> Option<String> {
    let b = js.as_bytes();
    let mut i = 0;
    let mut stack: Vec<u8> = Vec::new();
    let mut prev = b' ';
    while i < b.len() {
        let c = b[i];
        if c == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            i += 2;
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            prev = b'\n';
            continue;
        }
        if c == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(b.len());
            prev = b' ';
            continue;
        }
        if c == b'\'' || c == b'"' {
            let q = c;
            i += 1;
            while i < b.len() && b[i] != q {
                if b[i] == b'\\' {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            i = (i + 1).min(b.len());
            prev = q;
            continue;
        }
        if c == b'/' && regex_here(prev) {
            i += 1;
            while i < b.len() && b[i] != b'/' {
                if b[i] == b'\\' {
                    i += 2;
                } else if b[i] == b'[' {
                    i += 1;
                    while i < b.len() && b[i] != b']' {
                        if b[i] == b'\\' {
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                    i = (i + 1).min(b.len());
                } else {
                    i += 1;
                }
            }
            i = (i + 1).min(b.len());
            while i < b.len() && b[i].is_ascii_alphabetic() {
                i += 1;
            }
            prev = b'/';
            continue;
        }
        match c {
            b'(' | b'[' | b'{' => stack.push(c),
            b')' => {
                if stack.pop() != Some(b'(') {
                    return Some(format!("')' at {i}"));
                }
            }
            b']' => {
                if stack.pop() != Some(b'[') {
                    return Some(format!("']' at {i}"));
                }
            }
            b'}' => {
                if stack.pop() != Some(b'{') {
                    return Some(format!("'}}' at {i}"));
                }
            }
            _ => {}
        }
        if !c.is_ascii_whitespace() {
            prev = c;
        }
        i += 1;
    }
    if stack.is_empty() {
        None
    } else {
        Some(format!("unclosed {stack:?}"))
    }
}

#[test]
fn app_js_brackets_and_http_headers() {
    let js = include_str!("../assets/app.js");
    assert!(bracket_fault(js).is_none(), "app.js brackets: {:?}", bracket_fault(js));
    let css = include_str!("../assets/app.css");
    assert!(css_braces_balanced(css), "app.css braces");
    assert!(js.contains("function canvasCaptured()"));
    assert!(js.contains("if (!canvasCaptured()) return;"));
    assert!(js.contains("if (had) flush(true);"));
    let mut table = crate::mgmt::VmTable::new();
    let mut images = crate::mgmt::datastore::ImageTable::new();
    let mut iso_plan = crate::mgmt::iso::IsoDeployPlan::empty();
    let mut iso_install = crate::mgmt::iso_install::InstallToDiskPlan::empty();
    let mut out = [0u8; crate::mgmt::http::HTTP_RESPONSE_CAP];
    let n = crate::mgmt::http::handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "GET /app.js HTTP/1.1\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 200"), "{s}");
    assert!(s.contains("application/javascript"), "{s}");
    assert!(s.contains("X-Content-Type-Options: nosniff"), "{s}");
    assert!(s.contains("Cache-Control: no-store"), "{s}");
    let n = crate::mgmt::http::handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /app.js HTTP/1.1\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 400"), "{s}");
    let n = crate::mgmt::http::handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "GET /app.css HTTP/1.1\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 200"), "{s}");
    assert!(s.contains("Content-Type: text/css; charset=utf-8"), "{s}");
    assert!(s.contains("Cache-Control: no-store"), "{s}");
    let n = crate::mgmt::http::handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "POST /app.css HTTP/1.1\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("HTTP/1.1 400"), "{s}");
    let n = crate::mgmt::http::handle_http_request(
        &mut table,
        &mut images,
        &mut iso_plan,
        &mut iso_install,
        "GET / HTTP/1.1\r\n\r\n",
        &mut out,
    )
    .unwrap();
    let s = core::str::from_utf8(&out[..n]).unwrap();
    assert!(s.contains("Content-Security-Policy:"), "{s}");
    assert!(s.contains("X-Content-Type-Options: nosniff"), "{s}");
    assert!(s.contains("Cache-Control: no-store"), "{s}");
    assert!(s.contains("\r\n\r\n"), "headers truncated");
}

#[test]
fn app2_js_fits_cap_and_is_loaded_by_app_js() {
    assert!(app2_js_len() > 0);
    assert_eq!(app2_js_len(), app2_js_raw_bytes().len());
    assert!(app2_js_len() + 512 <= crate::mgmt::http::HTTP_RESPONSE_CAP);
    let js = include_str!("../assets/app2.js");
    assert_eq!(app2_js_raw_bytes(), js.as_bytes());
    assert!(
        bracket_fault(js).is_none(),
        "app2.js brackets: {:?}",
        bracket_fault(js)
    );
    assert!(js.contains("window.__raynu"));
    let loader = include_str!("../assets/app.js");
    assert!(loader.contains("if (!document.querySelector('script[src=\"/app2.js\"]'))"));
    assert!(loader.contains(".src = \"/app2.js\";"));
    let tail = loader.trim_end();
    assert!(
        tail.ends_with("document.head.appendChild(app2);\n}"),
        "app2.js loads after every app.js module"
    );
}

#[test]
fn app3_js_fits_cap_and_is_loaded_by_app2_js() {
    assert!(app3_js_len() > 0);
    assert_eq!(app3_js_len(), app3_js_raw_bytes().len());
    assert!(app3_js_len() + 512 <= crate::mgmt::http::HTTP_RESPONSE_CAP);
    let js = include_str!("../assets/app3.js");
    assert_eq!(app3_js_raw_bytes(), js.as_bytes());
    assert!(
        bracket_fault(js).is_none(),
        "app3.js brackets: {:?}",
        bracket_fault(js)
    );
    assert!(js.contains("window.__raynu"));
    assert!(js.contains("window.__raynu_app3"));
    let html = include_str!("../assets/webui.html");
    assert!(
        !html.contains("/app3.js"),
        "webui.html must not reference /app3.js"
    );
    let app = include_str!("../assets/app.js");
    assert!(
        !app.contains("/app3.js"),
        "app.js must not reference /app3.js"
    );
    let loader = include_str!("../assets/app2.js");
    assert!(loader.contains("if (!document.querySelector('script[src=\"/app3.js\"]'))"));
    assert!(loader.contains(".src = \"/app3.js\";"));
    let tail = loader.trim_end();
    assert!(
        tail.ends_with("document.head.appendChild(app3);\n}"),
        "app3.js loads after every app2.js module"
    );
}

fn css_braces_balanced(css: &str) -> bool {
    let b = css.as_bytes();
    let mut i = 0;
    let mut depth = 0i32;
    while i < b.len() {
        if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(b.len());
            continue;
        }
        if b[i] == b'\'' || b[i] == b'"' {
            let q = b[i];
            i += 1;
            while i < b.len() && b[i] != q {
                if b[i] == b'\\' {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            i = (i + 1).min(b.len());
            continue;
        }
        if b[i] == b'{' {
            depth += 1;
        } else if b[i] == b'}' {
            depth -= 1;
            if depth < 0 {
                return false;
            }
        }
        i += 1;
    }
    depth == 0
}

fn regex_here(prev: u8) -> bool {
    !matches!(
        prev,
        b')' | b']'
            | b'}'
            | b'0'..=b'9'
            | b'a'..=b'z'
            | b'A'..=b'Z'
            | b'_'
            | b'$'
    )
}
