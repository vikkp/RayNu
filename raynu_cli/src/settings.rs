//! Resolving connection settings: flags > environment > profile.

use crate::cli::{parse_timeout, Global};
use crate::config::{env_get, valid_profile_name, Config, Env, Profile};
use crate::error::{Error, Result};
use crate::http::Target;
use crate::tls::{self, Trust};
use std::time::Duration;

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Settings {
    pub profile_name: String,
    pub target: Target,
    pub token: Option<String>,
    pub timeout: Duration,
    pub cacert: Option<String>,
    pub pin: Option<String>,
    pub insecure: bool,
    /// Saved profile, only when it belongs to the same endpoint.
    pub saved: Option<Profile>,
    /// A saved token exists but was withheld because the host differs.
    pub withheld: bool,
}

pub fn profile_name(g: &Global, env: Env<'_>, cfg: &Config) -> Result<String> {
    if let Some(p) = &g.profile {
        return Ok(p.clone());
    }
    if let Some(p) = env_get(env, "RAYNU_PROFILE") {
        if !valid_profile_name(&p) {
            return Err(Error::usage(format!("invalid RAYNU_PROFILE '{p}'")));
        }
        return Ok(p);
    }
    Ok(cfg.active_name().to_string())
}

fn from(source: &str) -> impl Fn(Error) -> Error + '_ {
    move |mut e| {
        e.msg = format!("{source}: {}", e.msg);
        e
    }
}

pub fn resolve(g: &Global, env: Env<'_>, cfg: &Config) -> Result<Settings> {
    let profile_name = profile_name(g, env, cfg)?;
    let profile = cfg.profiles.get(&profile_name);
    let src = format!("profile '{profile_name}'");
    let saved_target = match profile {
        Some(p) if !p.host.is_empty() => Some(Target::parse(&p.host).map_err(from(&src))?),
        _ => None,
    };
    let target = if let Some(h) = &g.host {
        Target::parse(h)?
    } else if let Some(h) = env_get(env, "RAYNU_HOST") {
        Target::parse(&h).map_err(from("RAYNU_HOST"))?
    } else if let Some(t) = saved_target.clone() {
        t
    } else if profile.is_none() && (g.profile.is_some() || env_get(env, "RAYNU_PROFILE").is_some())
    {
        return Err(Error::general(format!("no such profile '{profile_name}'")));
    } else {
        return Err(Error::usage(
            "no host given: pass --host <url>, set RAYNU_HOST, or run `raynu login --host <url>`",
        ));
    };

    // Credentials and trust saved for one host never follow an override
    // to a different host.
    let same = saved_target
        .as_ref()
        .is_some_and(|t| t.same_endpoint(&target));
    let saved = profile.filter(|_| same).cloned();
    let withheld = !same && profile.is_some_and(|p| p.token.is_some());
    let p = saved.clone().unwrap_or_default();

    let token = g
        .token
        .clone()
        .or_else(|| env_get(env, "RAYNU_TOKEN"))
        .or(p.token.clone());
    let timeout = match g.timeout {
        Some(t) => t,
        None => match env_get(env, "RAYNU_TIMEOUT") {
            Some(t) => parse_timeout(&t).map_err(from("RAYNU_TIMEOUT"))?,
            None => DEFAULT_TIMEOUT,
        },
    };

    // Trust settings move as a group, so a higher-precedence choice
    // replaces a lower one instead of mixing with it.
    let env_ca = env_get(env, "RAYNU_CACERT");
    let env_pin = env_get(env, "RAYNU_PIN_SHA256");
    let (cacert, pin, insecure) = if g.insecure || g.cacert.is_some() || g.pin_sha256.is_some() {
        (g.cacert.clone(), g.pin_sha256.clone(), g.insecure)
    } else if env_ca.is_some() || env_pin.is_some() {
        if let Some(pin) = &env_pin {
            tls::parse_pin(pin).map_err(from("RAYNU_PIN_SHA256"))?;
        }
        (env_ca, env_pin, false)
    } else {
        if let Some(pin) = &p.pin_sha256 {
            tls::parse_pin(pin).map_err(from(&src))?;
        }
        if p.insecure && (p.cacert.is_some() || p.pin_sha256.is_some()) {
            return Err(Error::general(format!(
                "{src}: insecure cannot be combined with cacert or pin_sha256"
            )));
        }
        (p.cacert.clone(), p.pin_sha256.clone(), p.insecure)
    };
    if !target.tls && (cacert.is_some() || pin.is_some()) {
        return Err(Error::usage(
            "--cacert and --pin-sha256 require an https:// host",
        ));
    }
    Ok(Settings {
        profile_name,
        target,
        token,
        timeout,
        cacert,
        pin,
        insecure,
        saved,
        withheld,
    })
}

impl Settings {
    pub fn trust(&self) -> Result<Trust> {
        if self.insecure {
            return Ok(Trust::Insecure);
        }
        if self.cacert.is_none() && self.pin.is_none() {
            return Ok(Trust::System);
        }
        Ok(Trust::Custom {
            ca: self.cacert.as_deref().map(tls::load_certs).transpose()?,
            pin: self.pin.as_deref().map(tls::parse_pin).transpose()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn cfg() -> Config {
        let mut c = Config::default();
        c.profiles.insert(
            "default".into(),
            Profile {
                host: "https://a".into(),
                token: Some("saved".into()),
                insecure: true,
                ..Default::default()
            },
        );
        c
    }

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| m.get(k).cloned()
    }

    #[test]
    fn precedence() {
        let c = cfg();
        let none = env(&[]);
        let s = resolve(&Global::default(), &none, &c).unwrap();
        assert_eq!(
            (s.target.host.as_str(), s.token.as_deref(), s.timeout),
            ("a", Some("saved"), DEFAULT_TIMEOUT)
        );
        assert!(s.insecure);

        let pin = "ab".repeat(32);
        let e = env(&[
            ("RAYNU_HOST", "https://b"),
            ("RAYNU_TOKEN", "env"),
            ("RAYNU_TIMEOUT", "5"),
            ("RAYNU_PIN_SHA256", &pin),
        ]);
        let s = resolve(&Global::default(), &e, &c).unwrap();
        assert_eq!(
            (
                s.target.host.as_str(),
                s.token.as_deref(),
                s.timeout.as_secs()
            ),
            ("b", Some("env"), 5)
        );
        assert!(s.pin.is_some() && !s.insecure);

        let g = Global {
            host: Some("https://c".into()),
            token: Some("flag".into()),
            timeout: Some(Duration::from_secs(2)),
            cacert: Some("/ca".into()),
            ..Default::default()
        };
        let s = resolve(&g, &e, &c).unwrap();
        assert_eq!(
            (
                s.target.host.as_str(),
                s.token.as_deref(),
                s.timeout.as_secs()
            ),
            ("c", Some("flag"), 2)
        );
        assert!(s.cacert.is_some() && s.pin.is_none());

        let g = Global {
            profile: Some("x".into()),
            ..Default::default()
        };
        assert_eq!(
            profile_name(&g, &env(&[("RAYNU_PROFILE", "y")]), &c).unwrap(),
            "x"
        );
        assert_eq!(
            profile_name(&Global::default(), &env(&[("RAYNU_PROFILE", "y")]), &c).unwrap(),
            "y"
        );
    }

    #[test]
    fn saved_secrets_stay_with_their_host() {
        let g = Global {
            host: Some("https://evil".into()),
            ..Default::default()
        };
        let s = resolve(&g, &env(&[]), &cfg()).unwrap();
        assert!(s.token.is_none() && !s.insecure && s.withheld);
        let g = Global {
            host: Some("https://a:443".into()),
            ..Default::default()
        };
        assert_eq!(
            resolve(&g, &env(&[]), &cfg()).unwrap().token.as_deref(),
            Some("saved")
        );
    }

    #[test]
    fn errors() {
        let empty = Config::default();
        assert_eq!(
            resolve(&Global::default(), &env(&[]), &empty)
                .err()
                .unwrap()
                .exit_code(),
            2
        );
        assert!(
            !resolve(&Global::default(), &env(&[("RAYNU_HOST", "h")]), &empty)
                .unwrap()
                .insecure
        );
        let e = env(&[("RAYNU_HOST", "http://h"), ("RAYNU_CACERT", "/ca")]);
        assert_eq!(
            resolve(&Global::default(), &e, &empty)
                .err()
                .unwrap()
                .exit_code(),
            2
        );
    }
}
