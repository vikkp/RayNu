//! Error type and the process exit codes it maps to.

use std::fmt;

pub const EXIT_OK: i32 = 0;
pub const EXIT_GENERAL: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_AUTH: i32 = 3;
pub const EXIT_NETWORK: i32 = 4;
pub const EXIT_API: i32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    General,
    Usage,
    Auth,
    /// Connect, socket I/O, timeout, or malformed HTTP. May be transient.
    Network,
    /// Certificate or handshake rejection. Retrying will not help.
    Tls,
    Api,
}

#[derive(Debug, Clone)]
pub struct Error {
    pub kind: Kind,
    pub msg: String,
    /// Raw response body of an API rejection, for `--json`.
    pub body: Option<Vec<u8>>,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(kind: Kind, msg: impl Into<String>) -> Self {
        Self {
            kind,
            msg: msg.into(),
            body: None,
        }
    }
    pub fn general(msg: impl Into<String>) -> Self {
        Self::new(Kind::General, msg)
    }
    pub fn usage(msg: impl Into<String>) -> Self {
        Self::new(Kind::Usage, msg)
    }
    pub fn auth(msg: impl Into<String>) -> Self {
        Self::new(Kind::Auth, msg)
    }
    pub fn network(msg: impl Into<String>) -> Self {
        Self::new(Kind::Network, msg)
    }
    pub fn tls(msg: impl Into<String>) -> Self {
        Self::new(Kind::Tls, msg)
    }
    pub fn api(msg: impl Into<String>) -> Self {
        Self::new(Kind::Api, msg)
    }
    pub fn io(what: impl fmt::Display, e: std::io::Error) -> Self {
        Self::general(format!("{what}: {e}"))
    }

    pub fn exit_code(&self) -> i32 {
        match self.kind {
            Kind::General => EXIT_GENERAL,
            Kind::Usage => EXIT_USAGE,
            Kind::Auth => EXIT_AUTH,
            Kind::Network | Kind::Tls => EXIT_NETWORK,
            Kind::Api => EXIT_API,
        }
    }

    pub fn is_transient(&self) -> bool {
        self.kind == Kind::Network
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes() {
        assert_eq!(Error::general("").exit_code(), 1);
        assert_eq!(Error::usage("").exit_code(), 2);
        assert_eq!(Error::auth("").exit_code(), 3);
        assert_eq!(Error::network("").exit_code(), 4);
        assert_eq!(Error::tls("").exit_code(), 4);
        assert_eq!(Error::api("").exit_code(), 5);
    }
}
