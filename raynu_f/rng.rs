//! `EFI_RNG_PROTOCOL` for RayNu-F. Outside Proven Core.
//!
//! GUID `3152bca5-eade-433d-862e-c01cdc291f44`. `GetInfo` reports
//! `EFI_RNG_ALGORITHM_RAW`. `GetRNG` draws from an injected [`RngSource`].

use super::protocol::Guid;
use super::services::{GuestMem, ServiceArgs, EFI_INVALID_PARAMETER, EFI_SUCCESS, EFI_UNSUPPORTED};

/// `EFI_RNG_PROTOCOL_GUID` mixed-endian.
pub const GUID_RNG: Guid = [
    0xA5, 0xBC, 0x52, 0x31, 0xDE, 0xEA, 0x3D, 0x43, 0x86, 0x2E, 0xC0, 0x1C, 0xDC, 0x29, 0x1F, 0x44,
];

/// `EFI_RNG_ALGORITHM_RAW` = `e43176d7-b6e8-4827-b784-7ffdc4b68561`.
pub const ALG_RAW: Guid = [
    0xD7, 0x76, 0x31, 0xE4, 0xE8, 0xB6, 0x27, 0x48, 0xB7, 0x84, 0x7F, 0xFD, 0xC4, 0xB6, 0x85, 0x61,
];

pub const HANDLE_RNG: u64 = 0x5246_0000_0000_0024;
pub const EFI_OUT_OF_RESOURCES: u64 = 0x8000_0000_0000_0009;
pub const EFI_BUFFER_TOO_SMALL: u64 = 0x8000_0000_0000_0005;

/// Entropy source. UEFI wires the host CSPRNG; host tests use a stub.
pub trait RngSource {
    fn fill(&mut self, dest: &mut [u8]) -> bool;
}

/// Deterministic stub for host tests.
pub struct StubRng {
    pub next: u8,
}

impl RngSource for StubRng {
    fn fill(&mut self, dest: &mut [u8]) -> bool {
        for b in dest.iter_mut() {
            *b = self.next;
            self.next = self.next.wrapping_add(1);
        }
        true
    }
}

/// Host CSPRNG. False when the DRBG cannot draw.
pub struct HostRng;

impl RngSource for HostRng {
    fn fill(&mut self, dest: &mut [u8]) -> bool {
        crate::mgmt::csprng::fill(dest)
    }
}

fn read_u64(mem: &dyn GuestMem, addr: u64) -> Option<u64> {
    if addr == 0 {
        return None;
    }
    let mut b = [0u8; 8];
    if mem.read(addr, &mut b) < 8 {
        return None;
    }
    Some(u64::from_le_bytes(b))
}

fn write_u64(mem: &dyn GuestMem, addr: u64, v: u64) -> bool {
    addr != 0 && mem.write(addr, &v.to_le_bytes()) == 8
}

fn read_guid(mem: &dyn GuestMem, addr: u64) -> Option<Guid> {
    if addr == 0 {
        return None;
    }
    let mut g = [0u8; 16];
    if mem.read(addr, &mut g) < 16 {
        return None;
    }
    Some(g)
}

/// `GetInfo(This, AlgorithmListSize, AlgorithmList)`.
pub fn get_info(mem: &dyn GuestMem, a: ServiceArgs) -> u64 {
    // RCX = This, RDX/R10 = AlgorithmListSize*, R8 = AlgorithmList*
    let size_ptr = a.a2;
    let list = a.a3;
    let Some(have) = read_u64(mem, size_ptr) else {
        return EFI_INVALID_PARAMETER;
    };
    if !write_u64(mem, size_ptr, 16) {
        return EFI_INVALID_PARAMETER;
    }
    if list == 0 || have < 16 {
        return EFI_BUFFER_TOO_SMALL;
    }
    if mem.write(list, &ALG_RAW) != 16 {
        return EFI_INVALID_PARAMETER;
    }
    EFI_SUCCESS
}

/// `GetRNG(This, Algorithm*, RNGValueLength, RNGValue)`.
/// A null algorithm pointer selects the default, which is RAW.
pub fn get_rng(mem: &dyn GuestMem, a: ServiceArgs, rng: &mut dyn RngSource) -> u64 {
    let alg_ptr = a.a2;
    let len = a.a3;
    let out = a.a4;
    if len == 0 || out == 0 || len > 4096 {
        return EFI_INVALID_PARAMETER;
    }
    if alg_ptr != 0 {
        let Some(alg) = read_guid(mem, alg_ptr) else {
            return EFI_INVALID_PARAMETER;
        };
        if alg != ALG_RAW {
            return EFI_UNSUPPORTED;
        }
    }
    let mut buf = [0u8; 4096];
    let n = len as usize;
    if !rng.fill(&mut buf[..n]) {
        return super::services::EFI_DEVICE_ERROR;
    }
    if mem.write(out, &buf[..n]) != n {
        return EFI_INVALID_PARAMETER;
    }
    EFI_SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raynu_f::services::ServiceArgs;

    struct Mem {
        base: u64,
        buf: core::cell::RefCell<Vec<u8>>,
    }
    impl GuestMem for Mem {
        fn read(&self, addr: u64, buf: &mut [u8]) -> usize {
            let off = (addr - self.base) as usize;
            let b = self.buf.borrow();
            if off + buf.len() > b.len() {
                return 0;
            }
            buf.copy_from_slice(&b[off..off + buf.len()]);
            buf.len()
        }
        fn write(&self, addr: u64, buf: &[u8]) -> usize {
            let off = (addr - self.base) as usize;
            let mut b = self.buf.borrow_mut();
            if off + buf.len() > b.len() {
                return 0;
            }
            b[off..off + buf.len()].copy_from_slice(buf);
            buf.len()
        }
    }

    #[test]
    fn get_info_and_get_rng_raw_or_default() {
        let mem = Mem {
            base: 0x1000,
            buf: core::cell::RefCell::new(vec![0u8; 0x200]),
        };
        mem.write(0x1000, &16u64.to_le_bytes());
        let a = ServiceArgs::regs(HANDLE_RNG, 0x1000, 0x1010, 0);
        assert_eq!(get_info(&mem, a), EFI_SUCCESS);
        let mut alg = [0u8; 16];
        mem.read(0x1010, &mut alg);
        assert_eq!(alg, ALG_RAW);

        let mut rng = StubRng { next: 1 };
        let g = ServiceArgs::regs(HANDLE_RNG, 0, 8, 0x1100);
        assert_eq!(get_rng(&mem, g, &mut rng), EFI_SUCCESS);
        let mut out = [0u8; 8];
        mem.read(0x1100, &mut out);
        assert_eq!(out, [1, 2, 3, 4, 5, 6, 7, 8]);

        mem.write(0x1120, &ALG_RAW);
        let mut rng = StubRng { next: 9 };
        let g = ServiceArgs::regs(HANDLE_RNG, 0x1120, 4, 0x1140);
        assert_eq!(get_rng(&mem, g, &mut rng), EFI_SUCCESS);

        mem.write(0x1120, &[0x11; 16]);
        let mut rng = StubRng { next: 1 };
        let g = ServiceArgs::regs(HANDLE_RNG, 0x1120, 4, 0x1140);
        assert_eq!(get_rng(&mem, g, &mut rng), EFI_UNSUPPORTED);
    }
}
