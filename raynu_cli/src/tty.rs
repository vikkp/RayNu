//! Hidden password entry through POSIX termios.

use crate::error::{Error, Result};
use std::io::{Read, Write};

#[cfg(any(
    all(
        target_os = "linux",
        any(
            target_arch = "x86_64",
            target_arch = "aarch64",
            target_arch = "x86",
            target_arch = "arm",
            target_arch = "riscv64"
        )
    ),
    target_os = "macos"
))]
mod imp {
    use super::*;

    pub(crate) mod sys {
        use std::os::raw::c_int;

        #[cfg(target_os = "linux")]
        mod abi {
            pub type Flag = u32;
            pub const NCCS: usize = 32;
            pub const ECHO: Flag = 0o10;
            pub const ECHONL: Flag = 0o100;
            pub const ICANON: Flag = 0o2;
            pub const ISIG: Flag = 0o1;
            pub const IEXTEN: Flag = 0o100000;
            pub const VMIN: usize = 6;
            pub const VTIME: usize = 5;

            #[repr(C)]
            #[derive(Clone, Copy)]
            pub struct Termios {
                pub c_iflag: Flag,
                pub c_oflag: Flag,
                pub c_cflag: Flag,
                pub c_lflag: Flag,
                pub c_line: u8,
                pub c_cc: [u8; NCCS],
                pub c_ispeed: Flag,
                pub c_ospeed: Flag,
            }
        }

        #[cfg(target_os = "macos")]
        mod abi {
            use std::os::raw::c_ulong;
            pub type Flag = c_ulong;
            pub const NCCS: usize = 20;
            pub const ECHO: Flag = 0x8;
            pub const ECHONL: Flag = 0x10;
            pub const ICANON: Flag = 0x100;
            pub const ISIG: Flag = 0x80;
            pub const IEXTEN: Flag = 0x400;
            pub const VMIN: usize = 16;
            pub const VTIME: usize = 17;

            #[repr(C)]
            #[derive(Clone, Copy)]
            pub struct Termios {
                pub c_iflag: Flag,
                pub c_oflag: Flag,
                pub c_cflag: Flag,
                pub c_lflag: Flag,
                pub c_cc: [u8; NCCS],
                pub c_ispeed: Flag,
                pub c_ospeed: Flag,
            }
        }

        pub use abi::*;
        pub const TCSANOW: c_int = 0;
        pub const TCSAFLUSH: c_int = 2;

        extern "C" {
            pub fn tcgetattr(fd: c_int, t: *mut Termios) -> c_int;
            pub fn tcsetattr(fd: c_int, action: c_int, t: *const Termios) -> c_int;
        }

        pub fn get(fd: c_int) -> std::io::Result<Termios> {
            // SAFETY: Termios is plain integers; all-zero is a valid value.
            // KANI-TARGET: host-only termios FFI.
            let mut t: Termios = unsafe { std::mem::zeroed() };
            // SAFETY: `t` matches the platform's struct termios and outlives the call.
            // KANI-TARGET: host-only termios FFI.
            if unsafe { tcgetattr(fd, &mut t) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(t)
        }

        pub fn set(fd: c_int, action: c_int, t: &Termios) -> std::io::Result<()> {
            // SAFETY: `t` is a valid struct termios obtained from tcgetattr.
            // KANI-TARGET: host-only termios FFI.
            if unsafe { tcsetattr(fd, action, t) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }
    }

    /// Disables echo on a terminal and restores the original settings on drop.
    pub struct EchoOff {
        fd: i32,
        saved: sys::Termios,
    }

    impl EchoOff {
        pub fn new(fd: i32) -> Result<Self> {
            let saved = sys::get(fd).map_err(|e| Error::io("cannot read terminal settings", e))?;
            let mut t = saved;
            // ISIG off so Ctrl-C arrives as a byte and this guard still runs.
            t.c_lflag &= !(sys::ECHO | sys::ECHONL | sys::ICANON | sys::ISIG | sys::IEXTEN);
            t.c_cc[sys::VMIN] = 1;
            t.c_cc[sys::VTIME] = 0;
            sys::set(fd, sys::TCSAFLUSH, &t)
                .map_err(|e| Error::io("cannot disable terminal echo", e))?;
            Ok(Self { fd, saved })
        }
    }

    impl Drop for EchoOff {
        fn drop(&mut self) {
            let _ = sys::set(self.fd, sys::TCSANOW, &self.saved);
        }
    }

    pub fn prompt_hidden(
        fd: i32,
        input: &mut dyn Read,
        out: &mut dyn Write,
        prompt: &str,
    ) -> Result<String> {
        // Echo goes off before the prompt so early keystrokes stay hidden.
        let guard = EchoOff::new(fd)?;
        let _ = write!(out, "{prompt}");
        let _ = out.flush();
        let res = read_hidden_line(input);
        drop(guard);
        let _ = writeln!(out);
        res
    }
}

#[cfg(not(any(
    all(
        target_os = "linux",
        any(
            target_arch = "x86_64",
            target_arch = "aarch64",
            target_arch = "x86",
            target_arch = "arm",
            target_arch = "riscv64"
        )
    ),
    target_os = "macos"
)))]
mod imp {
    use super::*;

    pub fn prompt_hidden(
        _fd: i32,
        _input: &mut dyn Read,
        _out: &mut dyn Write,
        _prompt: &str,
    ) -> Result<String> {
        Err(Error::usage(
            "hidden password prompt is unavailable on this platform; use --password-stdin",
        ))
    }
}

pub use imp::prompt_hidden;

/// Read one line in non-canonical mode.
pub fn read_hidden_line(input: &mut dyn Read) -> Result<String> {
    let mut buf: Vec<u8> = Vec::new();
    let mut b = [0u8; 1];
    loop {
        match input.read(&mut b) {
            Ok(0) => return Err(Error::general("no password entered")),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Error::io("cannot read password", e)),
        }
        match b[0] {
            b'\n' | b'\r' => break,
            0x03 => return Err(Error::general("interrupted")),
            0x04 => return Err(Error::general("no password entered")),
            0x7f | 0x08 => {
                while let Some(c) = buf.pop() {
                    if c & 0xc0 != 0x80 {
                        break;
                    }
                }
            }
            0x15 => buf.clear(),
            c if c < 0x20 => {}
            c => {
                if buf.len() >= 1024 {
                    return Err(Error::general("password too long"));
                }
                buf.push(c);
            }
        }
    }
    String::from_utf8(buf).map_err(|_| Error::general("password is not valid UTF-8"))
}

/// First line of piped input, without its line ending.
pub fn read_piped(input: &mut dyn std::io::BufRead) -> Result<String> {
    let mut line = String::new();
    std::io::BufRead::read_line(&mut input.take(4096), &mut line)
        .map_err(|e| Error::io("cannot read password from stdin", e))?;
    let trimmed = line.strip_suffix('\n').unwrap_or(&line);
    let trimmed = trimmed.strip_suffix('\r').unwrap_or(trimmed);
    if trimmed.is_empty() {
        return Err(Error::usage("no password received on stdin"));
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_line_editing() {
        let r = |s: &[u8]| read_hidden_line(&mut &s[..]);
        assert_eq!(r(b"abc\n").unwrap(), "abc");
        assert_eq!(r("abé\x7fc\r".as_bytes()).unwrap(), "abc");
        assert_eq!(r(b"xx\x15ok\n").unwrap(), "ok");
        assert!(r(b"ab\x03").is_err());
        assert!(r(b"").is_err());
    }

    #[test]
    fn piped() {
        assert_eq!(read_piped(&mut &b" pw \r\nnext"[..]).unwrap(), " pw ");
        assert!(read_piped(&mut &b"\n"[..]).is_err());
    }

    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[test]
    fn guard_restores_termios() {
        use super::imp::{sys, EchoOff};
        use std::os::fd::FromRawFd;
        use std::os::raw::{c_char, c_int};
        extern "C" {
            fn posix_openpt(flags: c_int) -> c_int;
            fn grantpt(fd: c_int) -> c_int;
            fn unlockpt(fd: c_int) -> c_int;
            fn ptsname(fd: c_int) -> *const c_char;
        }
        // SAFETY: test-only pty setup; each result is checked.
        let (mut master, path) = unsafe {
            let m = posix_openpt(2 | 0o400);
            assert!(m >= 0);
            assert_eq!(grantpt(m), 0);
            assert_eq!(unlockpt(m), 0);
            let p = std::ffi::CStr::from_ptr(ptsname(m))
                .to_str()
                .unwrap()
                .to_string();
            (std::fs::File::from_raw_fd(m), p)
        };
        use std::os::fd::AsRawFd;
        let mut slave = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        let fd = slave.as_raw_fd();
        let before = sys::get(fd).unwrap().c_lflag;
        assert_ne!(before & sys::ECHO, 0);
        {
            let _g = EchoOff::new(fd).unwrap();
            assert_eq!(sys::get(fd).unwrap().c_lflag & sys::ECHO, 0);
        }
        assert_eq!(sys::get(fd).unwrap().c_lflag, before);

        // Input typed after the prompt appears; Ctrl-C still restores.
        struct Feeder<'a>(&'a mut std::fs::File, &'static [u8]);
        impl Write for Feeder<'_> {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                let data = std::mem::take(&mut self.1);
                self.0.write_all(data)?;
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let got = prompt_hidden(
            fd,
            &mut slave,
            &mut Feeder(&mut master, b"s3cret\n"),
            "pw: ",
        );
        assert_eq!(got.unwrap(), "s3cret");
        assert_eq!(sys::get(fd).unwrap().c_lflag, before);
        let got = prompt_hidden(fd, &mut slave, &mut Feeder(&mut master, b"x\x03"), "pw: ");
        assert!(got.is_err());
        assert_eq!(sys::get(fd).unwrap().c_lflag, before);
    }
}
