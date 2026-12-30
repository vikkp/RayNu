//! Human-readable tables and key-value summaries.

use crate::json::Json;

/// Neutralize control characters so server data cannot drive the terminal.
pub fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn width(s: &str) -> usize {
    s.chars().count()
}

fn pad(out: &mut String, s: &str, w: usize) {
    out.push_str(s);
    out.extend(std::iter::repeat_n(' ', w.saturating_sub(width(s))));
}

pub fn table(headers: &[String], rows: &[Vec<String>]) -> String {
    let mut w: Vec<usize> = headers.iter().map(|h| width(h)).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(width(c));
        }
    }
    let mut out = String::new();
    let mut line = |cells: &[String]| {
        let start = out.len();
        for (i, c) in cells.iter().enumerate() {
            if i > 0 {
                out.push_str("  ");
            }
            pad(&mut out, c, w[i]);
        }
        let end = start + out[start..].trim_end().len();
        out.truncate(end);
        out.push('\n');
    };
    line(headers);
    for r in rows {
        line(r);
    }
    out
}

pub fn kv(pairs: &[(String, String)]) -> String {
    let w = pairs.iter().map(|(k, _)| width(k)).max().unwrap_or(0);
    let mut out = String::new();
    for (k, v) in pairs {
        pad(&mut out, &clean(k), w);
        out.push_str("  ");
        out.push_str(&clean(v));
        out.push('\n');
    }
    out
}

fn scalar(v: &Json) -> String {
    match v {
        Json::Null => "-".into(),
        Json::Bool(b) => b.to_string(),
        Json::Num(n) => n.clone(),
        Json::Str(s) if s.is_empty() => "-".into(),
        Json::Str(s) => clean(s),
        Json::Arr(a) if a.is_empty() => "-".into(),
        Json::Arr(a) => a.iter().map(scalar).collect::<Vec<_>>().join(","),
        Json::Obj(m) => m
            .iter()
            .map(|(k, v)| format!("{}={}", clean(k), scalar(v)))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn is_rows(v: &Json) -> bool {
    matches!(v, Json::Arr(a) if !a.is_empty() && a.iter().all(|e| matches!(e, Json::Obj(_))))
}

fn join(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_string()
    } else {
        format!("{prefix}.{key}")
    }
}

/// Guest rows carry their byte offset only inside the `boot` path. Show
/// that offset, which every `guest` subcommand accepts, in place of the
/// firmware's display index.
fn guest_row(row: &Json) -> Json {
    let Json::Obj(m) = row else {
        return row.clone();
    };
    let off = match row.str_of("boot") {
        Some("/perc/guests/1/start") => Json::Num("0".into()),
        Some(boot) => match boot
            .strip_prefix("/perc/guests/disk/")
            .and_then(|r| r.strip_suffix("/start"))
        {
            Some(o) => Json::Num(o.into()),
            None => return row.clone(),
        },
        None if row.str_of("act") == Some("ISO") => Json::Null,
        None => return row.clone(),
    };
    let mut out = vec![("off".to_string(), off)];
    out.extend(
        m.iter()
            .filter(|(k, _)| !matches!(k.as_str(), "id" | "off_mib" | "boot" | "start" | "stop"))
            .cloned(),
    );
    Json::Obj(out)
}

fn rows_table(rows: &[Json]) -> String {
    let rows: Vec<Json> = rows.iter().map(guest_row).collect();
    let mut cols: Vec<String> = Vec::new();
    for r in &rows {
        if let Json::Obj(m) = r {
            for (k, _) in m {
                if !cols.contains(k) {
                    cols.push(k.clone());
                }
            }
        }
    }
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            cols.iter()
                .map(|c| r.get(c).map(scalar).unwrap_or_else(|| "-".into()))
                .collect()
        })
        .collect();
    let headers: Vec<String> = cols.iter().map(|c| clean(c).to_uppercase()).collect();
    table(&headers, &cells)
}

type Pairs = Vec<(String, String)>;
type Tables<'a> = Vec<(String, &'a [Json])>;

fn flatten<'a>(prefix: &str, v: &'a Json, pairs: &mut Pairs, tables: &mut Tables<'a>) {
    match v {
        Json::Obj(m) if !m.is_empty() => {
            for (k, child) in m {
                // A bare success flag adds nothing beside other fields.
                if k == "ok" && *child == Json::Bool(true) && m.len() > 1 {
                    continue;
                }
                flatten(&join(prefix, k), child, pairs, tables);
            }
        }
        Json::Arr(a) if is_rows(v) => tables.push((prefix.to_string(), a)),
        Json::Arr(a) if a.is_empty() => pairs.push((prefix.to_string(), "(none)".into())),
        _ => pairs.push((prefix.to_string(), scalar(v))),
    }
}

fn section(prefix: &str, v: &Json) -> String {
    let mut pairs = Vec::new();
    let mut tables = Vec::new();
    flatten(prefix, v, &mut pairs, &mut tables);
    let mut out = kv(&pairs);
    for (name, rows) in tables {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("{}:\n", clean(&name)));
        out.push_str(&rows_table(rows));
    }
    out
}

/// Scalars as aligned pairs, arrays of objects as tables. When the root
/// holds only nested objects (overview, hardware), each is its own section.
pub fn render(v: &Json) -> String {
    match v {
        Json::Obj(m) => {
            let nested: Vec<&(String, Json)> = m
                .iter()
                .filter(|(k, c)| !(k == "ok" && *c == Json::Bool(true)))
                .collect();
            let grouped = nested
                .iter()
                .filter(|(_, c)| matches!(c, Json::Obj(_)))
                .count()
                >= 2
                && nested
                    .iter()
                    .all(|(_, c)| matches!(c, Json::Obj(_) | Json::Arr(_)));
            if !grouped {
                return section("", v);
            }
            nested
                .iter()
                .map(|(k, c)| match c {
                    Json::Arr(a) if is_rows(c) => format!("[{}]\n{}", clean(k), rows_table(a)),
                    Json::Obj(_) => format!("[{}]\n{}", clean(k), section("", c)),
                    _ => format!("[{}]\n{}\n", clean(k), scalar(c)),
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        Json::Arr(a) if is_rows(v) => rows_table(a),
        _ => format!("{}\n", scalar(v)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(s: &str) -> String {
        render(&Json::parse(s).unwrap())
    }

    #[test]
    fn key_values() {
        assert_eq!(
            r(r#"{"ok":true,"state":"none","sha256":""}"#),
            "state   none\nsha256  -\n"
        );
        assert_eq!(r(r#"{"ok":true}"#), "ok  true\n");
    }

    #[test]
    fn tables() {
        let out = r(
            r#"{"ok":true,"attached":true,"disks":[{"off":1048576,"mib":64},{"off":5,"mib":128,"x":1}]}"#,
        );
        assert_eq!(
            out,
            "attached  true\n\ndisks:\nOFF      MIB  X\n1048576  64   -\n5        128  1\n"
        );
        let out = r(
            r#"{"guests":[{"id":1,"name":"disk","off_mib":8192,"start":true,"stop":false,"boot":"/perc/guests/disk/8589934592/start"}]}"#,
        );
        assert!(
            out.contains("8589934592") && !out.contains("/perc/"),
            "{out}"
        );
    }

    #[test]
    fn sections_and_sanitizing() {
        let out = r(
            r#"{"ok":true,"addr":{"ok":true,"mode":"dhcp"},"clock":{"synced":false},"events":[]}"#,
        );
        assert_eq!(
            out,
            "[addr]\nmode  dhcp\n\n[clock]\nsynced  false\n\n[events]\n-\n"
        );
        assert!(!r(r#"{"a":"\u001b[2J"}"#).contains('\u{1b}'));
    }
}
