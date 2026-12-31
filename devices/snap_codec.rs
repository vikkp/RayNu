//! Byte codec for B16 guest-state snapshots.
//!
//! Pillar: [Z]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests. No heap allocation.
//!
//! Each device describes its state once, as a walk over its fields with a
//! [`SnapIo`]. The same walk saves, validates, and restores. A restore
//! validates the whole record before it stores the first field, so a
//! refused record changes nothing.
//!
//! Record: `[tag; 4][version u16][0u16; 2][payload_len u32][payload]`.

use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, Ordering};

pub const SNAP_REC_HEADER: usize = 12;
pub const SNAP_REC_VERSION: u16 = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Save,
    Check,
    Load,
}

/// One pass over a device's fields.
pub struct SnapIo<'a> {
    src: &'a [u8],
    dst: &'a mut [u8],
    mode: Mode,
    at: usize,
    ok: bool,
}

/// A value with a fixed little-endian encoding.
pub trait SnapField: Copy {
    /// Replace `self` with the value this pass carries.
    fn snap(&mut self, io: &mut SnapIo<'_>);
    /// Visit a live field. Only a restore stores into it.
    fn visit(&mut self, io: &mut SnapIo<'_>) {
        let v = io.val(*self);
        if io.loading() {
            *self = v;
        }
    }
}

/// An atomic cell holding a [`SnapField`].
pub trait SnapAtomic {
    fn snap(&self, io: &mut SnapIo<'_>);
}

impl<'a> SnapIo<'a> {
    /// True while restoring: fields take the decoded value.
    pub fn loading(&self) -> bool {
        self.mode == Mode::Load
    }

    /// Refuse the record being decoded. A save never refuses.
    pub fn require(&mut self, cond: bool) {
        if !cond && self.mode != Mode::Save {
            self.ok = false;
        }
    }

    fn take(&mut self, n: usize) -> Option<usize> {
        let len = if self.mode == Mode::Save { self.dst.len() } else { self.src.len() };
        let at = self.at;
        if n > len - at {
            self.ok = false;
            return None;
        }
        self.at = at + n;
        Some(at)
    }

    /// Raw bytes. Check mode validates the length only.
    #[inline(never)]
    pub fn bytes(&mut self, data: &mut [u8]) {
        let n = data.len();
        let Some(at) = self.take(n) else {
            return;
        };
        match self.mode {
            Mode::Save => self.dst[at..at + n].copy_from_slice(data),
            Mode::Load => data.copy_from_slice(&self.src[at..at + n]),
            Mode::Check => {}
        }
    }

    /// Raw bytes being decoded (check or load), without storing them.
    pub fn peek_bytes(&self, n: usize) -> Option<&'a [u8]> {
        if self.mode == Mode::Save {
            return None;
        }
        self.src.get(self.at..self.at.checked_add(n)?)
    }

    /// One little-endian word of `n` bytes.
    #[inline(never)]
    fn word(&mut self, v: u64, n: usize) -> u64 {
        let Some(at) = self.take(n) else {
            return v;
        };
        if self.mode == Mode::Save {
            self.dst[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
            v
        } else {
            let mut w = [0u8; 8];
            w[..n].copy_from_slice(&self.src[at..at + n]);
            u64::from_le_bytes(w)
        }
    }

    #[inline(never)]
    fn boolean(&mut self, v: bool) -> bool {
        let b = self.word(u64::from(v), 1);
        self.require(b <= 1);
        b != 0
    }

    /// Visit one field.
    pub fn f<T: SnapField>(&mut self, field: &mut T) {
        field.visit(self);
    }

    /// Visit one field that must satisfy `valid` when decoded.
    pub fn fv<T: SnapField>(&mut self, field: &mut T, valid: impl FnOnce(T) -> bool) -> T {
        let mut v = *field;
        v.snap(self);
        let good = valid(v);
        self.require(good);
        if self.loading() && good {
            *field = v;
        }
        v
    }

    /// Visit a value held elsewhere. The caller stores the result when
    /// [`SnapIo::loading`].
    pub fn val<T: SnapField>(&mut self, mut v: T) -> T {
        v.snap(self);
        v
    }

    /// A value fixed by the live machine. A decoded mismatch is refused.
    pub fn same<T: SnapField + PartialEq>(&mut self, live: T) {
        let v = self.val(live);
        self.require(v == live);
    }

    pub fn a<A: SnapAtomic + ?Sized>(&mut self, cell: &A) {
        cell.snap(self);
    }

    /// Visit an atomic `u64` that must satisfy `valid` when decoded.
    pub fn av64(&mut self, cell: &AtomicU64, valid: impl FnOnce(u64) -> bool) {
        let v = self.val(cell.load(Ordering::Acquire));
        let good = valid(v);
        self.require(good);
        if self.loading() && good {
            cell.store(v, Ordering::Release);
        }
    }

    /// Visit an atomic `u32` that must satisfy `valid` when decoded.
    pub fn av32(&mut self, cell: &AtomicU32, valid: impl FnOnce(u32) -> bool) {
        let v = self.val(cell.load(Ordering::Acquire));
        let good = valid(v);
        self.require(good);
        if self.loading() && good {
            cell.store(v, Ordering::Release);
        }
    }

    /// Visit an atomic `u8` that must satisfy `valid` when decoded.
    pub fn av8(&mut self, cell: &AtomicU8, valid: impl FnOnce(u8) -> bool) -> u8 {
        let v = self.val(cell.load(Ordering::Acquire));
        let good = valid(v);
        self.require(good);
        if self.loading() && good {
            cell.store(v, Ordering::Release);
        }
        v
    }

    /// A fieldless enum stored as its index in `all`.
    pub fn tag<T: Copy + PartialEq>(&mut self, field: &mut T, all: &[T]) -> T {
        let cur = all.iter().position(|x| x == field).unwrap_or(0) as u8;
        let i = self.val(cur) as usize;
        match all.get(i) {
            Some(&v) => {
                if self.loading() {
                    *field = v;
                }
                v
            }
            None => {
                self.require(false);
                *field
            }
        }
    }

    /// An optional value. `None` stores a zero-filled slot of `blank`'s size.
    pub fn opt<T: SnapField>(&mut self, field: &mut Option<T>, blank: T) -> Option<T> {
        let some = self.val(field.is_some());
        let v = self.val(field.unwrap_or(blank));
        let out = if some { Some(v) } else { None };
        if self.loading() {
            *field = out;
        }
        out
    }
}

macro_rules! int_field {
    ($($t:ty),*) => {$(
        impl SnapField for $t {
            fn snap(&mut self, io: &mut SnapIo<'_>) {
                *self = io.word(*self as u64, core::mem::size_of::<$t>()) as $t;
            }
            #[inline(never)]
            fn visit(&mut self, io: &mut SnapIo<'_>) {
                let v = io.val(*self);
                if io.loading() {
                    *self = v;
                }
            }
        }
    )*};
}
int_field!(u8, u16, u32, u64, usize);

impl SnapField for bool {
    fn snap(&mut self, io: &mut SnapIo<'_>) {
        *self = io.boolean(*self);
    }
    #[inline(never)]
    fn visit(&mut self, io: &mut SnapIo<'_>) {
        let v = io.boolean(*self);
        if io.loading() {
            *self = v;
        }
    }
}

impl<T: SnapField, const N: usize> SnapField for [T; N] {
    fn snap(&mut self, io: &mut SnapIo<'_>) {
        for x in self.iter_mut() {
            x.snap(io);
        }
    }
    fn visit(&mut self, io: &mut SnapIo<'_>) {
        for x in self.iter_mut() {
            x.visit(io);
        }
    }
}

macro_rules! atomic_field {
    ($($a:ty),*) => {$(
        impl SnapAtomic for $a {
            #[inline(never)]
            fn snap(&self, io: &mut SnapIo<'_>) {
                let v = io.val(self.load(Ordering::Acquire));
                if io.loading() {
                    self.store(v, Ordering::Release);
                }
            }
        }
    )*};
}
atomic_field!(AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64);

impl<A: SnapAtomic, const N: usize> SnapAtomic for [A; N] {
    fn snap(&self, io: &mut SnapIo<'_>) {
        for x in self {
            x.snap(io);
        }
    }
}

type Walk<'w> = &'w mut dyn FnMut(&mut SnapIo<'_>);

#[inline(never)]
fn pass(src: &[u8], dst: &mut [u8], mode: Mode, walk: Walk<'_>) -> Option<usize> {
    let len = src.len();
    let mut io = SnapIo { src, dst, mode, at: 0, ok: true };
    walk(&mut io);
    (io.ok && (mode == Mode::Save || io.at == len)).then_some(io.at)
}

/// Write one record. Returns its length, or `None` when `out` is short.
pub fn save(tag: &[u8; 4], out: &mut [u8], mut walk: impl FnMut(&mut SnapIo<'_>)) -> Option<usize> {
    save_dyn(tag, out, &mut walk)
}

#[inline(never)]
fn save_dyn(tag: &[u8; 4], out: &mut [u8], walk: Walk<'_>) -> Option<usize> {
    if out.len() < SNAP_REC_HEADER {
        return None;
    }
    let (head, body) = out.split_at_mut(SNAP_REC_HEADER);
    let n = pass(&[], body, Mode::Save, walk)?;
    head[..4].copy_from_slice(tag);
    head[4..6].copy_from_slice(&SNAP_REC_VERSION.to_le_bytes());
    head[6..8].fill(0);
    head[8..12].copy_from_slice(&(n as u32).to_le_bytes());
    Some(SNAP_REC_HEADER + n)
}

#[inline(never)]
fn load_dyn(tag: &[u8; 4], rec: &[u8], apply: bool, walk: Walk<'_>) -> bool {
    if rec.len() < SNAP_REC_HEADER
        || &rec[..4] != tag
        || u16::from_le_bytes([rec[4], rec[5]]) != SNAP_REC_VERSION
        || rec[6] != 0
        || rec[7] != 0
    {
        return false;
    }
    let n = u32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]) as usize;
    let body = &rec[SNAP_REC_HEADER..];
    body.len() == n
        && pass(body, &mut [], Mode::Check, walk).is_some()
        && (!apply || pass(body, &mut [], Mode::Load, walk).is_some())
}

/// Validate a record without changing live state.
pub fn check(tag: &[u8; 4], rec: &[u8], mut walk: impl FnMut(&mut SnapIo<'_>)) -> bool {
    load_dyn(tag, rec, false, &mut walk)
}

/// Validate, then restore. A refused record leaves live state unchanged.
pub fn restore(tag: &[u8; 4], rec: &[u8], mut walk: impl FnMut(&mut SnapIo<'_>)) -> bool {
    load_dyn(tag, rec, true, &mut walk)
}

/// `snapshot_save`, `snapshot_check`, and `snapshot_restore` for the
/// current slot, over `fn snap_walk(&mut SnapIo)`.
macro_rules! snap_hooks {
    ($tag:expr) => {
        /// Serialize the current slot's state. `None` when `out` is short.
        pub fn snapshot_save(out: &mut [u8]) -> Option<usize> {
            $crate::devices::snap_codec::save($tag, out, snap_walk)
        }
        /// True when `rec` would restore. Changes nothing.
        pub fn snapshot_check(rec: &[u8]) -> bool {
            $crate::devices::snap_codec::check($tag, rec, snap_walk)
        }
        /// Restore the current slot's state from `rec`.
        pub fn snapshot_restore(rec: &[u8]) -> bool {
            $crate::devices::snap_codec::restore($tag, rec, snap_walk)
        }
    };
}
pub(crate) use snap_hooks;

/// Visit several plain fields.
macro_rules! snap_f {
    ($io:expr, $($f:expr),+ $(,)?) => { $( $io.f(&mut $f); )+ };
}
pub(crate) use snap_f;

/// Encode a plain struct field by field.
macro_rules! snap_struct {
    ($t:ty { $($f:ident),+ $(,)? }) => {
        impl $crate::devices::snap_codec::SnapField for $t {
            fn snap(&mut self, io: &mut $crate::devices::snap_codec::SnapIo<'_>) {
                $( $crate::devices::snap_codec::SnapField::snap(&mut self.$f, io); )+
            }
            fn visit(&mut self, io: &mut $crate::devices::snap_codec::SnapIo<'_>) {
                $( $crate::devices::snap_codec::SnapField::visit(&mut self.$f, io); )+
            }
        }
    };
}
pub(crate) use snap_struct;

/// Visit several atomic cells.
macro_rules! snap_a {
    ($io:expr, $($f:expr),+ $(,)?) => { $( $io.a(&*$f); )+ };
}
pub(crate) use snap_a;

#[cfg(test)]
pub mod testkit {
    /// Round-trip one device: save, disturb, restore, save again, and
    /// refuse every damaged framing.
    pub fn round_trip(
        save: fn(&mut [u8]) -> Option<usize>,
        check: fn(&[u8]) -> bool,
        restore: fn(&[u8]) -> bool,
        disturb: impl FnOnce(),
    ) -> usize {
        let mut a = vec![0u8; 512 * 1024];
        let n = save(&mut a).expect("save");
        a.truncate(n);
        assert!(check(&a));
        disturb();
        let mut b = vec![0u8; 512 * 1024];
        let m = save(&mut b).expect("save");
        b.truncate(m);
        assert_ne!(a, b, "disturbing the device must change its record");
        for bad in damaged(&a) {
            assert!(!check(&bad));
            assert!(!restore(&bad));
        }
        let mut c = vec![0u8; n.max(m)];
        assert_eq!(save(&mut c), Some(m));
        assert_eq!(b, &c[..m], "a refused record must not change state");
        assert!(restore(&a));
        assert_eq!(save(&mut c), Some(n));
        assert!(a == &c[..n], "record did not round-trip");
        assert_eq!(save(&mut c[..n - 1]), None);
        n
    }

    fn damaged(a: &[u8]) -> Vec<Vec<u8>> {
        let mut out = vec![a[..a.len() - 1].to_vec(), a[..4].to_vec()];
        for at in [0usize, 4, 6, 8] {
            let mut d = a.to_vec();
            d[at] ^= 0x5A;
            out.push(d);
        }
        let mut longer = a.to_vec();
        longer.push(0);
        let n = (longer.len() - super::SNAP_REC_HEADER) as u32;
        longer[8..12].copy_from_slice(&n.to_le_bytes());
        out.push(longer);
        out
    }
}
