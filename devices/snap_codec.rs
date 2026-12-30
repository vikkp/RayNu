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

use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};

pub const SNAP_REC_HEADER: usize = 12;
pub const SNAP_REC_VERSION: u16 = 1;

enum Buf<'a> {
    Save(&'a mut [u8]),
    Check(&'a [u8]),
    Load(&'a [u8]),
}

/// One pass over a device's fields.
pub struct SnapIo<'a> {
    buf: Buf<'a>,
    at: usize,
    ok: bool,
}

/// A value with a fixed little-endian encoding.
pub trait SnapField: Copy {
    fn snap(&mut self, io: &mut SnapIo<'_>);
}

/// An atomic cell holding a [`SnapField`].
pub trait SnapAtomic {
    fn snap(&self, io: &mut SnapIo<'_>);
}

impl<'a> SnapIo<'a> {
    /// True while restoring: fields take the decoded value.
    pub fn loading(&self) -> bool {
        matches!(self.buf, Buf::Load(_))
    }

    /// True while saving.
    pub fn saving(&self) -> bool {
        matches!(self.buf, Buf::Save(_))
    }

    /// Refuse the record being decoded. A save never refuses.
    pub fn require(&mut self, cond: bool) {
        if !cond && !self.saving() {
            self.ok = false;
        }
    }

    fn take(&mut self, n: usize) -> Option<usize> {
        let at = self.at;
        let len = match &self.buf {
            Buf::Save(b) => b.len(),
            Buf::Check(b) | Buf::Load(b) => b.len(),
        };
        match at.checked_add(n) {
            Some(end) if end <= len => {
                self.at = end;
                Some(at)
            }
            _ => {
                self.ok = false;
                None
            }
        }
    }

    /// Raw bytes. Check mode validates the length only.
    pub fn bytes(&mut self, data: &mut [u8]) {
        let n = data.len();
        let Some(at) = self.take(n) else {
            return;
        };
        match &mut self.buf {
            Buf::Save(b) => b[at..at + n].copy_from_slice(data),
            Buf::Load(b) => data.copy_from_slice(&b[at..at + n]),
            Buf::Check(_) => {}
        }
    }

    /// Raw bytes being decoded (check or load), without storing them.
    pub fn peek_bytes(&self, n: usize) -> Option<&'a [u8]> {
        match self.buf {
            Buf::Check(b) | Buf::Load(b) => b.get(self.at..self.at.checked_add(n)?),
            Buf::Save(_) => None,
        }
    }

    fn word(&mut self, cur: &mut [u8]) {
        let n = cur.len();
        let Some(at) = self.take(n) else {
            return;
        };
        match &mut self.buf {
            Buf::Save(b) => b[at..at + n].copy_from_slice(cur),
            Buf::Check(b) | Buf::Load(b) => cur.copy_from_slice(&b[at..at + n]),
        }
    }

    /// Visit one field.
    pub fn f<T: SnapField>(&mut self, field: &mut T) {
        let v = self.val(*field);
        if self.loading() {
            *field = v;
        }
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
                let mut b = self.to_le_bytes();
                io.word(&mut b);
                *self = <$t>::from_le_bytes(b);
            }
        }
    )*};
}
int_field!(u8, u16, u32, u64, i8, i16, i32, i64);

impl SnapField for usize {
    fn snap(&mut self, io: &mut SnapIo<'_>) {
        *self = io.val(*self as u64) as usize;
    }
}

impl SnapField for bool {
    fn snap(&mut self, io: &mut SnapIo<'_>) {
        let b = io.val(u8::from(*self));
        io.require(b <= 1);
        *self = b != 0;
    }
}

impl<T: SnapField, const N: usize> SnapField for [T; N] {
    fn snap(&mut self, io: &mut SnapIo<'_>) {
        for x in self.iter_mut() {
            x.snap(io);
        }
    }
}

impl<A: SnapField, B: SnapField> SnapField for (A, B) {
    fn snap(&mut self, io: &mut SnapIo<'_>) {
        self.0.snap(io);
        self.1.snap(io);
    }
}

macro_rules! atomic_field {
    ($($a:ty),*) => {$(
        impl SnapAtomic for $a {
            fn snap(&self, io: &mut SnapIo<'_>) {
                let v = io.val(self.load(Ordering::Acquire));
                if io.loading() {
                    self.store(v, Ordering::Release);
                }
            }
        }
    )*};
}
atomic_field!(AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, AtomicUsize);

impl<A: SnapAtomic> SnapAtomic for [A] {
    fn snap(&self, io: &mut SnapIo<'_>) {
        for x in self {
            x.snap(io);
        }
    }
}

impl<A: SnapAtomic, const N: usize> SnapAtomic for [A; N] {
    fn snap(&self, io: &mut SnapIo<'_>) {
        self.as_slice().snap(io);
    }
}

/// Write one record. Returns its length, or `None` when `out` is short.
pub fn save(tag: &[u8; 4], out: &mut [u8], walk: impl FnOnce(&mut SnapIo<'_>)) -> Option<usize> {
    if out.len() < SNAP_REC_HEADER {
        return None;
    }
    let (head, body) = out.split_at_mut(SNAP_REC_HEADER);
    let mut io = SnapIo {
        buf: Buf::Save(body),
        at: 0,
        ok: true,
    };
    walk(&mut io);
    if !io.ok {
        return None;
    }
    let n = io.at;
    head[..4].copy_from_slice(tag);
    head[4..6].copy_from_slice(&SNAP_REC_VERSION.to_le_bytes());
    head[6..8].fill(0);
    head[8..12].copy_from_slice(&(n as u32).to_le_bytes());
    Some(SNAP_REC_HEADER + n)
}

fn payload<'b>(tag: &[u8; 4], rec: &'b [u8]) -> Option<&'b [u8]> {
    if rec.len() < SNAP_REC_HEADER || &rec[..4] != tag {
        return None;
    }
    if u16::from_le_bytes([rec[4], rec[5]]) != SNAP_REC_VERSION || rec[6] != 0 || rec[7] != 0 {
        return None;
    }
    let n = u32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]) as usize;
    let body = &rec[SNAP_REC_HEADER..];
    (body.len() == n).then_some(body)
}

fn pass(buf: Buf<'_>, walk: &mut impl FnMut(&mut SnapIo<'_>)) -> bool {
    let len = match &buf {
        Buf::Save(b) => b.len(),
        Buf::Check(b) | Buf::Load(b) => b.len(),
    };
    let mut io = SnapIo { buf, at: 0, ok: true };
    walk(&mut io);
    io.ok && io.at == len
}

/// Validate a record without changing live state.
pub fn check(tag: &[u8; 4], rec: &[u8], mut walk: impl FnMut(&mut SnapIo<'_>)) -> bool {
    payload(tag, rec).is_some_and(|b| pass(Buf::Check(b), &mut walk))
}

/// Validate, then restore. A refused record leaves live state unchanged.
pub fn restore(tag: &[u8; 4], rec: &[u8], mut walk: impl FnMut(&mut SnapIo<'_>)) -> bool {
    let Some(b) = payload(tag, rec) else {
        return false;
    };
    pass(Buf::Check(b), &mut walk) && pass(Buf::Load(b), &mut walk)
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
