//! Named connection profiles in a small TOML file readable only by its owner.

use crate::error::{Error, Result};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const DEFAULT_PROFILE: &str = "default";
pub const REDACTED: &str = "<redacted>";

/// Environment lookup, injectable for tests. Empty values count as unset.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

pub fn env_get(env: Env<'_>, key: &str) -> Option<String> {
    env(key).filter(|v| !v.is_empty())
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Profile {
    pub host: String,
    pub cacert: Option<String>,
    pub pin_sha256: Option<String>,
    pub insecure: bool,
    pub user: Option<String>,
    pub token: Option<String>,
}

impl fmt::Debug for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Profile")
            .field("host", &self.host)
            .field("cacert", &self.cacert)
            .field("pin_sha256", &self.pin_sha256)
            .field("insecure", &self.insecure)
            .field("user", &self.user)
            .field("token", &self.token.as_ref().map(|_| REDACTED))
            .finish()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    /// Profile chosen with `raynu profile use`.
    pub active: Option<String>,
    pub profiles: BTreeMap<String, Profile>,
}

pub fn valid_profile_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `--config`, else `$RAYNU_CONFIG`, else `$XDG_CONFIG_HOME/raynu/config.toml`,
/// else `$HOME/.config/raynu/config.toml`.
pub fn config_path(flag: Option<&str>, env: Env<'_>) -> Result<PathBuf> {
    if let Some(p) = flag {
        return Ok(PathBuf::from(p));
    }
    if let Some(p) = env_get(env, "RAYNU_CONFIG") {
        return Ok(PathBuf::from(p));
    }
    if let Some(x) = env_get(env, "XDG_CONFIG_HOME") {
        return Ok(Path::new(&x).join("raynu/config.toml"));
    }
    if let Some(h) = env_get(env, "HOME") {
        return Ok(Path::new(&h).join(".config/raynu/config.toml"));
    }
    Err(Error::general(
        "cannot locate the config file: set --config, RAYNU_CONFIG, or HOME",
    ))
}

impl Config {
    pub fn active_name(&self) -> &str {
        self.active.as_deref().unwrap_or(DEFAULT_PROFILE)
    }

    /// A missing file is an empty config.
    pub fn load(path: &Path) -> Result<Config> {
        let shown = path.display();
        let mut file = match File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(Error::io(format!("cannot open {shown}"), e)),
        };
        let meta = file
            .metadata()
            .map_err(|e| Error::io(format!("cannot stat {shown}"), e))?;
        if !meta.is_file() {
            return Err(Error::general(format!("{shown} is not a regular file")));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = meta.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                return Err(Error::general(format!(
                    "refusing to read {shown}: permissions {mode:04o} are too open; run `chmod 600 {shown}`"
                )));
            }
        }
        let mut text = String::new();
        file.read_to_string(&mut text)
            .map_err(|e| Error::io(format!("cannot read {shown}"), e))?;
        Config::parse(&text).map_err(|e| Error::general(format!("{shown}: {}", e.msg)))
    }

    /// Write to a 0600 temp file beside `path`, fsync, and rename over it.
    pub fn save(&self, path: &Path) -> Result<()> {
        let dir = match path.parent() {
            Some(d) if !d.as_os_str().is_empty() => d,
            _ => Path::new("."),
        };
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(dir)
            .map_err(|e| Error::io(format!("cannot create {}", dir.display()), e))?;

        let name = path
            .file_name()
            .ok_or_else(|| Error::general(format!("bad config path {}", path.display())))?
            .to_string_lossy();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let tmp = dir.join(temp_name(&name, nanos));

        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp)
            .map_err(|e| Error::io(format!("cannot create {}", tmp.display()), e))?;
        let result = (|| -> std::io::Result<()> {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
            file.write_all(self.to_toml().as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, path)
        })();
        if let Err(e) = result {
            let _ = fs::remove_file(&tmp);
            return Err(Error::io(format!("cannot write {}", path.display()), e));
        }
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    }

    pub fn to_toml(&self) -> String {
        let mut out = String::new();
        if let Some(a) = &self.active {
            out.push_str(&format!("active = {}\n", quote(a)));
        }
        for (name, p) in &self.profiles {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("[profiles.{name}]\nhost = {}\n", quote(&p.host)));
            let mut opt = |k: &str, v: &Option<String>| {
                if let Some(v) = v {
                    out.push_str(&format!("{k} = {}\n", quote(v)));
                }
            };
            opt("cacert", &p.cacert);
            opt("pin_sha256", &p.pin_sha256);
            opt("user", &p.user);
            opt("token", &p.token);
            if p.insecure {
                out.push_str("insecure = true\n");
            }
        }
        out
    }

    /// Errors name the line only, so a token is never echoed.
    pub fn parse(text: &str) -> Result<Config> {
        let mut cfg = Config::default();
        let mut current: Option<String> = None;
        for (idx, raw) in text.lines().enumerate() {
            let err = |what: &str| Error::general(format!("line {}: {what}", idx + 1));
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix('[') {
                let (inner, tail) = rest.split_once(']').ok_or_else(|| err("bad section"))?;
                if !only_comment(tail) {
                    return Err(err("bad section"));
                }
                let name = inner
                    .trim()
                    .strip_prefix("profiles.")
                    .map(|n| n.trim().trim_matches('"'))
                    .filter(|n| valid_profile_name(n))
                    .ok_or_else(|| err("expected [profiles.<name>]"))?;
                if cfg.profiles.contains_key(name) {
                    return Err(err("duplicate profile"));
                }
                cfg.profiles.insert(name.to_string(), Profile::default());
                current = Some(name.to_string());
                continue;
            }
            let (key, val) = line
                .split_once('=')
                .ok_or_else(|| err("expected key = value"))?;
            let key = key.trim();
            let val = parse_value(val.trim()).ok_or_else(|| err("bad value"))?;
            let Some(name) = &current else {
                match (key, val) {
                    ("active", Val::S(s)) if valid_profile_name(&s) => cfg.active = Some(s),
                    _ => return Err(err("unknown top-level key")),
                }
                continue;
            };
            let p = cfg.profiles.get_mut(name).expect("section inserted");
            match (key, val) {
                ("host", Val::S(s)) => p.host = s,
                ("cacert", Val::S(s)) => p.cacert = Some(s),
                ("pin_sha256", Val::S(s)) => p.pin_sha256 = Some(s),
                ("user", Val::S(s)) => p.user = Some(s),
                ("token", Val::S(s)) => p.token = Some(s),
                ("insecure", Val::B(b)) => p.insecure = b,
                _ => return Err(err("unknown key or wrong value type")),
            }
        }
        Ok(cfg)
    }
}

/// The counter keeps names unique when two saves in this process read
/// the same timestamp.
fn temp_name(name: &str, nanos: u32) -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!(".{name}.{}.{nanos}.{seq}.tmp", std::process::id())
}

enum Val {
    S(String),
    B(bool),
}

fn only_comment(tail: &str) -> bool {
    let t = tail.trim();
    t.is_empty() || t.starts_with('#')
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn parse_value(v: &str) -> Option<Val> {
    for (word, b) in [("true", true), ("false", false)] {
        if let Some(tail) = v.strip_prefix(word) {
            return only_comment(tail).then_some(Val::B(b));
        }
    }
    if let Some(rest) = v.strip_prefix('\'') {
        let (s, tail) = rest.split_once('\'')?;
        return only_comment(tail).then(|| Val::S(s.to_string()));
    }
    let mut chars = v.strip_prefix('"')?.chars();
    let mut out = String::new();
    loop {
        match chars.next()? {
            '"' => return only_comment(chars.as_str()).then_some(Val::S(out)),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let h: String = chars.by_ref().take(4).collect();
                    if h.len() != 4 {
                        return None;
                    }
                    out.push(char::from_u32(u32::from_str_radix(&h, 16).ok()?)?);
                }
                _ => return None,
            },
            c => out.push(c),
        }
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    pub struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let p = std::env::temp_dir().join(format!(
                "raynu-cli-unit-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::TempDir;
    use super::*;

    fn sample() -> Config {
        let mut c = Config {
            active: Some("lab".into()),
            ..Default::default()
        };
        c.profiles.insert(
            "default".into(),
            Profile {
                host: "https://10.99.99.223".into(),
                cacert: Some("/tmp/a \"b\"\\c#d.pem".into()),
                user: Some("admin".into()),
                token: Some("00112233445566778899aabbccddeeff".into()),
                ..Default::default()
            },
        );
        c.profiles.insert(
            "lab".into(),
            Profile {
                host: "https://lab:8443".into(),
                pin_sha256: Some("ab".repeat(32)),
                insecure: true,
                ..Default::default()
            },
        );
        c
    }

    #[test]
    fn path_precedence() {
        let all = |k: &str| Some(format!("/{k}"));
        assert_eq!(config_path(Some("/f"), &all).unwrap(), PathBuf::from("/f"));
        assert_eq!(
            config_path(None, &all).unwrap(),
            PathBuf::from("/RAYNU_CONFIG")
        );
        let xdg = |k: &str| (k != "RAYNU_CONFIG").then(|| format!("/{k}"));
        assert_eq!(
            config_path(None, &xdg).unwrap(),
            PathBuf::from("/XDG_CONFIG_HOME/raynu/config.toml")
        );
        let home = |k: &str| (k == "HOME").then(|| "/h".to_string());
        assert_eq!(
            config_path(None, &home).unwrap(),
            PathBuf::from("/h/.config/raynu/config.toml")
        );
        assert!(config_path(None, &|_| None).is_err());
    }

    #[test]
    fn round_trip_and_atomic_replace() {
        let d = TempDir::new();
        let path = d.0.join("sub/raynu/config.toml");
        assert_eq!(Config::load(&path).unwrap(), Config::default());
        let mut c = sample();
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), c);
        #[cfg(unix)]
        let before = {
            use std::os::unix::fs::MetadataExt;
            fs::metadata(&path).unwrap().ino()
        };
        let _hold = File::open(&path).unwrap();
        c.profiles.get_mut("default").unwrap().token = None;
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), c);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_ne!(
                before,
                fs::metadata(&path).unwrap().ino(),
                "replaced by rename"
            );
        }
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn temp_names_are_unique() {
        assert_ne!(temp_name("config.toml", 7), temp_name("config.toml", 7));
        let d = TempDir::new();
        let path = d.0.join("config.toml");
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..10 {
                        sample().save(&path).unwrap();
                    }
                });
            }
        });
        assert_eq!(Config::load(&path).unwrap(), sample());
        assert_eq!(fs::read_dir(&d.0).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn permissions_enforced() {
        use std::os::unix::fs::PermissionsExt;
        let d = TempDir::new();
        let path = d.0.join("raynu/config.toml");
        sample().save(&path).unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        for bad in [0o644, 0o640, 0o604] {
            fs::set_permissions(&path, fs::Permissions::from_mode(bad)).unwrap();
            let e = Config::load(&path).unwrap_err();
            assert_eq!(e.exit_code(), 1);
            assert!(
                e.msg.contains(&format!("chmod 600 {}", path.display())),
                "{e}"
            );
        }
    }

    #[test]
    fn secrets_are_redacted() {
        let dbg = format!("{:?}", sample());
        assert!(!dbg.contains("00112233445566778899aabbccddeeff"));
        assert!(dbg.contains(REDACTED));
        let e = Config::parse("[profiles.x]\ntoken = s3cret\n").unwrap_err();
        assert!(!e.msg.contains("s3cret"));
    }

    #[test]
    fn hand_written_toml() {
        let c = Config::parse(
            "# c\n[profiles.\"a-1\"] # x\nhost = 'https://h' # y\ninsecure = false\n",
        )
        .unwrap();
        assert_eq!(c.profiles["a-1"].host, "https://h");
        assert_eq!(c.active_name(), "default");
        assert!(Config::parse("[other]\n").is_err());
        assert!(Config::parse("[profiles.a]\nbogus = \"1\"\n").is_err());
        assert!(!valid_profile_name("a.b"));
    }
}
