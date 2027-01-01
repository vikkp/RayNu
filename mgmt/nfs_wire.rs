//! NFSv3 / ONC RPC / XDR codecs (RFC 4506, RFC 5531, RFC 1813).
//!
//! Pillar: [Z]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests. Malformed or truncated input returns `None`.
//!
//! All helpers are bounds-checked. Callers own the buffers.

/// Last-fragment bit in an ONC RPC TCP record mark (RFC 5531 §11).
pub const LAST_FRAGMENT: u32 = 0x8000_0000;
/// Largest fragment or reassembled reply the client will accept.
pub const RECORD_CAP: usize = 16 * 1024;
pub const AUTH_NONE: u32 = 0;
pub const AUTH_SYS: u32 = 1;
pub const MSG_CALL: u32 = 0;
pub const MSG_REPLY: u32 = 1;
pub const MSG_ACCEPTED: u32 = 0;
pub const SUCCESS: u32 = 0;
pub const RPC_VERSION: u32 = 2;
pub const IPPROTO_TCP: u32 = 6;

pub const PMAP_PROG: u32 = 100_000;
pub const PMAP_VERS: u32 = 2;
pub const PMAPPROC_GETPORT: u32 = 3;
pub const PMAP_PORT: u16 = 111;

pub const MOUNT_PROG: u32 = 100_005;
pub const MOUNT_VERS: u32 = 3;
pub const MOUNTPROC3_MNT: u32 = 1;
pub const MOUNTPROC3_UMNT: u32 = 3;
pub const MNT3_OK: u32 = 0;
pub const FHSIZE3: usize = 64;

pub const NFS_PROG: u32 = 100_003;
pub const NFS_VERS: u32 = 3;
pub const NFS_PORT_DEFAULT: u16 = 2049;
pub const NFSPROC3_NULL: u32 = 0;
pub const NFSPROC3_GETATTR: u32 = 1;
pub const NFSPROC3_LOOKUP: u32 = 3;
pub const NFSPROC3_READ: u32 = 6;
pub const NFSPROC3_WRITE: u32 = 7;
pub const NFSPROC3_CREATE: u32 = 8;
pub const NFSPROC3_REMOVE: u32 = 12;
pub const NFSPROC3_READDIR: u32 = 16;
pub const NFSPROC3_READDIRPLUS: u32 = 17;
pub const NFSPROC3_FSSTAT: u32 = 18;
pub const NFSPROC3_COMMIT: u32 = 21;
pub const NFS3_OK: u32 = 0;
pub const NFS3ERR_NOENT: u32 = 2;
pub const NFS3ERR_ACCES: u32 = 13;
pub const NFS3ERR_NOSPC: u32 = 28;
pub const FILE_SYNC: u32 = 2;
pub const UNCHECKED: u32 = 0;
pub const NFS3_COOKIEVERFSIZE: usize = 8;
pub const MAX_READ: u32 = 8 * 1024;
pub const MACHINE: &[u8] = b"raynu-v";

/// XDR encoder. Every write is bounds-checked.
pub struct XdrEnc<'a> {
    buf: &'a mut [u8],
    n: usize,
}

impl<'a> XdrEnc<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, n: 0 }
    }

    pub fn len(&self) -> usize {
        self.n
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.buf[..self.n]
    }

    pub fn u32(&mut self, v: u32) -> Option<()> {
        let end = self.n.checked_add(4)?;
        if end > self.buf.len() {
            return None;
        }
        self.buf[self.n..end].copy_from_slice(&v.to_be_bytes());
        self.n = end;
        Some(())
    }

    pub fn u64(&mut self, v: u64) -> Option<()> {
        self.u32((v >> 32) as u32)?;
        self.u32(v as u32)
    }

    pub fn boolean(&mut self, v: bool) -> Option<()> {
        self.u32(u32::from(v))
    }

    pub fn opaque_fixed(&mut self, data: &[u8]) -> Option<()> {
        let pad = (4 - (data.len() % 4)) % 4;
        let end = self.n.checked_add(data.len())?.checked_add(pad)?;
        if end > self.buf.len() {
            return None;
        }
        self.buf[self.n..self.n + data.len()].copy_from_slice(data);
        for i in 0..pad {
            self.buf[self.n + data.len() + i] = 0;
        }
        self.n = end;
        Some(())
    }

    pub fn opaque(&mut self, data: &[u8]) -> Option<()> {
        if data.len() > u32::MAX as usize {
            return None;
        }
        self.u32(data.len() as u32)?;
        self.opaque_fixed(data)
    }

    pub fn string(&mut self, s: &[u8]) -> Option<()> {
        self.opaque(s)
    }
}

/// XDR decoder. Truncation or a bad bool returns `None`.
pub struct XdrDec<'a> {
    buf: &'a [u8],
    n: usize,
}

impl<'a> XdrDec<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, n: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.n)
    }

    pub fn u32(&mut self) -> Option<u32> {
        let end = self.n.checked_add(4)?;
        if end > self.buf.len() {
            return None;
        }
        let v = u32::from_be_bytes(self.buf[self.n..end].try_into().ok()?);
        self.n = end;
        Some(v)
    }

    pub fn u64(&mut self) -> Option<u64> {
        let hi = u64::from(self.u32()?);
        let lo = u64::from(self.u32()?);
        Some((hi << 32) | lo)
    }

    pub fn boolean(&mut self) -> Option<bool> {
        match self.u32()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    pub fn skip(&mut self, n: usize) -> Option<()> {
        let end = self.n.checked_add(n)?;
        if end > self.buf.len() {
            return None;
        }
        self.n = end;
        Some(())
    }

    pub fn opaque_fixed(&mut self, len: usize) -> Option<&'a [u8]> {
        let pad = (4 - (len % 4)) % 4;
        let data_end = self.n.checked_add(len)?;
        let end = data_end.checked_add(pad)?;
        if end > self.buf.len() {
            return None;
        }
        let out = &self.buf[self.n..data_end];
        self.n = end;
        Some(out)
    }

    pub fn opaque(&mut self, max: usize) -> Option<&'a [u8]> {
        let len = self.u32()? as usize;
        if len > max {
            return None;
        }
        self.opaque_fixed(len)
    }

    pub fn string(&mut self, max: usize) -> Option<&'a [u8]> {
        self.opaque(max)
    }
}

/// Write one LAST_FRAGMENT record. `None` when `out` is too small.
pub fn encode_record(payload: &[u8], out: &mut [u8]) -> Option<usize> {
    if payload.len() > RECORD_CAP || payload.len() > 0x7fff_ffff {
        return None;
    }
    let need = 4usize.checked_add(payload.len())?;
    if out.len() < need {
        return None;
    }
    let mark = LAST_FRAGMENT | (payload.len() as u32);
    out[..4].copy_from_slice(&mark.to_be_bytes());
    out[4..need].copy_from_slice(payload);
    Some(need)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordTake {
    NeedMore,
    Ready { payload: usize, consumed: usize },
    Oversized,
    Bad,
}

/// Inspect a TCP byte stream for one or more fragments of a single reply.
/// Multi-fragment replies are reassembled into `assembled`.
pub fn take_record(stream: &[u8], assembled: &mut [u8]) -> RecordTake {
    let mut at = 0usize;
    let mut filled = 0usize;
    loop {
        if stream.len().saturating_sub(at) < 4 {
            return RecordTake::NeedMore;
        }
        let mark = u32::from_be_bytes(stream[at..at + 4].try_into().unwrap_or([0; 4]));
        let last = mark & LAST_FRAGMENT != 0;
        let frag = (mark & !LAST_FRAGMENT) as usize;
        if frag == 0 && !last {
            return RecordTake::Bad;
        }
        if frag > RECORD_CAP || filled.saturating_add(frag) > assembled.len() {
            return RecordTake::Oversized;
        }
        let body = at + 4;
        if stream.len() < body.saturating_add(frag) {
            return RecordTake::NeedMore;
        }
        assembled[filled..filled + frag].copy_from_slice(&stream[body..body + frag]);
        filled += frag;
        at = body + frag;
        if last {
            return RecordTake::Ready {
                payload: filled,
                consumed: at,
            };
        }
    }
}

fn encode_auth_sys(enc: &mut XdrEnc<'_>, uid: u32, gid: u32, stamp: u32) -> Option<()> {
    enc.u32(AUTH_SYS)?;
    let mut body = [0u8; 64];
    let mut inner = XdrEnc::new(&mut body);
    inner.u32(stamp)?;
    inner.string(MACHINE)?;
    inner.u32(uid)?;
    inner.u32(gid)?;
    inner.u32(0)?; // empty gid list
    enc.opaque(inner.as_slice())
}

fn encode_auth_none(enc: &mut XdrEnc<'_>) -> Option<()> {
    enc.u32(AUTH_NONE)?;
    enc.u32(0)
}

/// RPC CALL header plus AUTH_SYS. Returns the encoder length so far.
pub fn encode_call_header(
    enc: &mut XdrEnc<'_>,
    xid: u32,
    prog: u32,
    vers: u32,
    proc: u32,
    uid: u32,
    gid: u32,
) -> Option<()> {
    enc.u32(xid)?;
    enc.u32(MSG_CALL)?;
    enc.u32(RPC_VERSION)?;
    enc.u32(prog)?;
    enc.u32(vers)?;
    enc.u32(proc)?;
    encode_auth_sys(enc, uid, gid, xid)?;
    encode_auth_none(enc)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RpcReply<'a> {
    pub xid: u32,
    pub body: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RpcCall<'a> {
    pub xid: u32,
    pub prog: u32,
    pub vers: u32,
    pub proc: u32,
    pub args: &'a [u8],
}

/// Parse a CALL header. AUTH_SYS / AUTH_NONE bodies are skipped.
pub fn decode_call(buf: &[u8]) -> Option<RpcCall<'_>> {
    let mut d = XdrDec::new(buf);
    let xid = d.u32()?;
    if d.u32()? != MSG_CALL || d.u32()? != RPC_VERSION {
        return None;
    }
    let prog = d.u32()?;
    let vers = d.u32()?;
    let proc = d.u32()?;
    let _cred_flavor = d.u32()?;
    let _cred = d.opaque(400)?;
    let _verf_flavor = d.u32()?;
    let _verf = d.opaque(400)?;
    Some(RpcCall {
        xid,
        prog,
        vers,
        proc,
        args: &buf[d.n..],
    })
}

/// Validate MSG_REPLY / MSG_ACCEPTED / SUCCESS and return the result body.
pub fn decode_reply(buf: &[u8], expect_xid: u32) -> Option<RpcReply<'_>> {
    let mut d = XdrDec::new(buf);
    let xid = d.u32()?;
    if xid != expect_xid {
        return None;
    }
    if d.u32()? != MSG_REPLY {
        return None;
    }
    if d.u32()? != MSG_ACCEPTED {
        return None;
    }
    let verf_flavor = d.u32()?;
    let verf = d.opaque(400)?;
    let _ = (verf_flavor, verf);
    if d.u32()? != SUCCESS {
        return None;
    }
    Some(RpcReply {
        xid,
        body: &buf[d.n..],
    })
}

pub fn encode_pmap_getport(out: &mut [u8], xid: u32, prog: u32, vers: u32, uid: u32, gid: u32) -> Option<usize> {
    let mut enc = XdrEnc::new(out);
    encode_call_header(&mut enc, xid, PMAP_PROG, PMAP_VERS, PMAPPROC_GETPORT, uid, gid)?;
    enc.u32(prog)?;
    enc.u32(vers)?;
    enc.u32(IPPROTO_TCP)?;
    enc.u32(0)?;
    Some(enc.len())
}

pub fn decode_pmap_getport(body: &[u8]) -> Option<u16> {
    let mut d = XdrDec::new(body);
    let port = d.u32()?;
    if port == 0 || port > 65535 {
        return None;
    }
    Some(port as u16)
}

fn encode_fh(enc: &mut XdrEnc<'_>, fh: &[u8]) -> Option<()> {
    if fh.is_empty() || fh.len() > FHSIZE3 {
        return None;
    }
    enc.opaque(fh)
}

fn decode_fh<'a>(d: &mut XdrDec<'a>) -> Option<&'a [u8]> {
    let fh = d.opaque(FHSIZE3)?;
    if fh.is_empty() {
        return None;
    }
    Some(fh)
}

pub fn encode_mount_mnt(out: &mut [u8], xid: u32, export: &[u8], uid: u32, gid: u32) -> Option<usize> {
    let mut enc = XdrEnc::new(out);
    encode_call_header(&mut enc, xid, MOUNT_PROG, MOUNT_VERS, MOUNTPROC3_MNT, uid, gid)?;
    enc.string(export)?;
    Some(enc.len())
}

pub fn encode_mount_umnt(out: &mut [u8], xid: u32, export: &[u8], uid: u32, gid: u32) -> Option<usize> {
    let mut enc = XdrEnc::new(out);
    encode_call_header(&mut enc, xid, MOUNT_PROG, MOUNT_VERS, MOUNTPROC3_UMNT, uid, gid)?;
    enc.string(export)?;
    Some(enc.len())
}

pub fn decode_mount_mnt<'a>(body: &'a [u8], fh_out: &mut [u8; FHSIZE3]) -> Option<(u32, u8)> {
    let mut d = XdrDec::new(body);
    let stat = d.u32()?;
    if stat != MNT3_OK {
        return Some((stat, 0));
    }
    let fh = decode_fh(&mut d)?;
    fh_out.fill(0);
    fh_out[..fh.len()].copy_from_slice(fh);
    let nflav = d.u32()?;
    if nflav > 16 {
        return None;
    }
    for _ in 0..nflav {
        let _ = d.u32()?;
    }
    Some((stat, fh.len() as u8))
}

fn encode_nfs(out: &mut [u8], xid: u32, proc: u32, uid: u32, gid: u32) -> Option<XdrEnc<'_>> {
    let mut enc = XdrEnc::new(out);
    encode_call_header(&mut enc, xid, NFS_PROG, NFS_VERS, proc, uid, gid)?;
    Some(enc)
}

pub fn encode_nfs_null(out: &mut [u8], xid: u32, uid: u32, gid: u32) -> Option<usize> {
    let enc = encode_nfs(out, xid, NFSPROC3_NULL, uid, gid)?;
    Some(enc.len())
}

pub fn encode_nfs_getattr(out: &mut [u8], xid: u32, fh: &[u8], uid: u32, gid: u32) -> Option<usize> {
    let mut enc = encode_nfs(out, xid, NFSPROC3_GETATTR, uid, gid)?;
    encode_fh(&mut enc, fh)?;
    Some(enc.len())
}

pub fn encode_nfs_lookup(
    out: &mut [u8],
    xid: u32,
    dir: &[u8],
    name: &[u8],
    uid: u32,
    gid: u32,
) -> Option<usize> {
    let mut enc = encode_nfs(out, xid, NFSPROC3_LOOKUP, uid, gid)?;
    encode_fh(&mut enc, dir)?;
    enc.string(name)?;
    Some(enc.len())
}

pub fn encode_nfs_read(
    out: &mut [u8],
    xid: u32,
    fh: &[u8],
    offset: u64,
    count: u32,
    uid: u32,
    gid: u32,
) -> Option<usize> {
    if count == 0 || count > MAX_READ {
        return None;
    }
    let mut enc = encode_nfs(out, xid, NFSPROC3_READ, uid, gid)?;
    encode_fh(&mut enc, fh)?;
    enc.u64(offset)?;
    enc.u32(count)?;
    Some(enc.len())
}

pub fn encode_nfs_write(
    out: &mut [u8],
    xid: u32,
    fh: &[u8],
    offset: u64,
    data: &[u8],
    uid: u32,
    gid: u32,
) -> Option<usize> {
    if data.is_empty() || data.len() > MAX_READ as usize {
        return None;
    }
    let mut enc = encode_nfs(out, xid, NFSPROC3_WRITE, uid, gid)?;
    encode_fh(&mut enc, fh)?;
    enc.u64(offset)?;
    enc.u32(data.len() as u32)?;
    enc.u32(FILE_SYNC)?;
    enc.opaque(data)?;
    Some(enc.len())
}

fn encode_sattr(enc: &mut XdrEnc<'_>, truncate: bool) -> Option<()> {
    enc.boolean(true)?;
    enc.u32(0o644)?;
    enc.boolean(false)?;
    enc.boolean(false)?;
    enc.boolean(truncate)?;
    if truncate {
        enc.u64(0)?;
    }
    enc.u32(0)?; // DONT_CHANGE atime
    enc.u32(0)?; // DONT_CHANGE mtime
    Some(())
}

pub fn encode_nfs_create(
    out: &mut [u8],
    xid: u32,
    dir: &[u8],
    name: &[u8],
    uid: u32,
    gid: u32,
) -> Option<usize> {
    encode_nfs_create_ex(out, xid, dir, name, uid, gid, false)
}

/// CREATE UNCHECKED with mode 0o644 and size 0 so an existing file is truncated.
pub fn encode_nfs_create_trunc(
    out: &mut [u8],
    xid: u32,
    dir: &[u8],
    name: &[u8],
    uid: u32,
    gid: u32,
) -> Option<usize> {
    encode_nfs_create_ex(out, xid, dir, name, uid, gid, true)
}

fn encode_nfs_create_ex(
    out: &mut [u8],
    xid: u32,
    dir: &[u8],
    name: &[u8],
    uid: u32,
    gid: u32,
    truncate: bool,
) -> Option<usize> {
    let mut enc = encode_nfs(out, xid, NFSPROC3_CREATE, uid, gid)?;
    encode_fh(&mut enc, dir)?;
    enc.string(name)?;
    enc.u32(UNCHECKED)?;
    encode_sattr(&mut enc, truncate)?;
    Some(enc.len())
}

pub fn encode_nfs_remove(
    out: &mut [u8],
    xid: u32,
    dir: &[u8],
    name: &[u8],
    uid: u32,
    gid: u32,
) -> Option<usize> {
    let mut enc = encode_nfs(out, xid, NFSPROC3_REMOVE, uid, gid)?;
    encode_fh(&mut enc, dir)?;
    enc.string(name)?;
    Some(enc.len())
}

pub fn encode_nfs_readdirplus(
    out: &mut [u8],
    xid: u32,
    dir: &[u8],
    cookie: u64,
    cookieverf: &[u8; NFS3_COOKIEVERFSIZE],
    uid: u32,
    gid: u32,
) -> Option<usize> {
    let mut enc = encode_nfs(out, xid, NFSPROC3_READDIRPLUS, uid, gid)?;
    encode_fh(&mut enc, dir)?;
    enc.u64(cookie)?;
    enc.opaque_fixed(cookieverf)?;
    enc.u32(4096)?;
    enc.u32(8192)?;
    Some(enc.len())
}

pub fn encode_nfs_readdir(
    out: &mut [u8],
    xid: u32,
    dir: &[u8],
    cookie: u64,
    cookieverf: &[u8; NFS3_COOKIEVERFSIZE],
    uid: u32,
    gid: u32,
) -> Option<usize> {
    let mut enc = encode_nfs(out, xid, NFSPROC3_READDIR, uid, gid)?;
    encode_fh(&mut enc, dir)?;
    enc.u64(cookie)?;
    enc.opaque_fixed(cookieverf)?;
    enc.u32(4096)?;
    Some(enc.len())
}

pub fn encode_nfs_fsstat(out: &mut [u8], xid: u32, root: &[u8], uid: u32, gid: u32) -> Option<usize> {
    let mut enc = encode_nfs(out, xid, NFSPROC3_FSSTAT, uid, gid)?;
    encode_fh(&mut enc, root)?;
    Some(enc.len())
}

pub fn encode_nfs_commit(
    out: &mut [u8],
    xid: u32,
    fh: &[u8],
    offset: u64,
    count: u32,
    uid: u32,
    gid: u32,
) -> Option<usize> {
    let mut enc = encode_nfs(out, xid, NFSPROC3_COMMIT, uid, gid)?;
    encode_fh(&mut enc, fh)?;
    enc.u64(offset)?;
    enc.u32(count)?;
    Some(enc.len())
}

fn skip_post_op_attr(d: &mut XdrDec<'_>) -> Option<Option<(u64, u64)>> {
    if !d.boolean()? {
        return Some(None);
    }
    let _ftype = d.u32()?;
    let _mode = d.u32()?;
    let _nlink = d.u32()?;
    let _uid = d.u32()?;
    let _gid = d.u32()?;
    let size = d.u64()?;
    let _used = d.u64()?;
    let _rdev1 = d.u32()?;
    let _rdev2 = d.u32()?;
    let _fsid = d.u64()?;
    let fileid = d.u64()?;
    d.skip(24)?; // three nfstime3
    Some(Some((size, fileid)))
}

fn skip_wcc(d: &mut XdrDec<'_>) -> Option<()> {
    if d.boolean()? {
        d.skip(24)?; // pre_op_attr: size, mtime, ctime
    }
    let _ = skip_post_op_attr(d)?;
    Some(())
}

pub fn decode_nfs_status(body: &[u8]) -> Option<u32> {
    XdrDec::new(body).u32()
}

pub fn decode_nfs_getattr(body: &[u8]) -> Option<(u32, u64, u64)> {
    let mut d = XdrDec::new(body);
    let stat = d.u32()?;
    if stat != NFS3_OK {
        return Some((stat, 0, 0));
    }
    let (size, fileid) = skip_post_op_attr_forced(&mut d)?;
    Some((stat, size, fileid))
}

fn skip_post_op_attr_forced(d: &mut XdrDec<'_>) -> Option<(u64, u64)> {
    let _ftype = d.u32()?;
    let _mode = d.u32()?;
    let _nlink = d.u32()?;
    let _uid = d.u32()?;
    let _gid = d.u32()?;
    let size = d.u64()?;
    let _used = d.u64()?;
    let _rdev1 = d.u32()?;
    let _rdev2 = d.u32()?;
    let _fsid = d.u64()?;
    let fileid = d.u64()?;
    d.skip(24)?;
    Some((size, fileid))
}

pub fn decode_nfs_lookup<'a>(body: &'a [u8], fh_out: &mut [u8; FHSIZE3]) -> Option<(u32, u8, u64)> {
    let mut d = XdrDec::new(body);
    let stat = d.u32()?;
    if stat != NFS3_OK {
        let _ = skip_post_op_attr(&mut d);
        return Some((stat, 0, 0));
    }
    let fh = decode_fh(&mut d)?;
    fh_out.fill(0);
    fh_out[..fh.len()].copy_from_slice(fh);
    let size = match skip_post_op_attr(&mut d)? {
        Some((sz, _)) => sz,
        None => 0,
    };
    let _ = skip_post_op_attr(&mut d);
    Some((stat, fh.len() as u8, size))
}

pub fn decode_nfs_read<'a>(body: &'a [u8]) -> Option<(u32, bool, &'a [u8])> {
    let mut d = XdrDec::new(body);
    let stat = d.u32()?;
    if stat != NFS3_OK {
        let _ = skip_post_op_attr(&mut d);
        return Some((stat, false, &[]));
    }
    let _ = skip_post_op_attr(&mut d)?;
    let count = d.u32()? as usize;
    let eof = d.boolean()?;
    let data = d.opaque(MAX_READ as usize)?;
    if data.len() != count {
        return None;
    }
    Some((stat, eof, data))
}

pub fn decode_nfs_write(body: &[u8]) -> Option<(u32, u32)> {
    let mut d = XdrDec::new(body);
    let stat = d.u32()?;
    skip_wcc(&mut d)?;
    if stat != NFS3_OK {
        return Some((stat, 0));
    }
    let count = d.u32()?;
    let _committed = d.u32()?;
    d.skip(8)?;
    Some((stat, count))
}

pub fn decode_nfs_create<'a>(body: &'a [u8], fh_out: &mut [u8; FHSIZE3]) -> Option<(u32, u8)> {
    let mut d = XdrDec::new(body);
    let stat = d.u32()?;
    if stat != NFS3_OK {
        let _ = skip_wcc(&mut d);
        return Some((stat, 0));
    }
    let mut fh_len = 0u8;
    if d.boolean()? {
        let fh = decode_fh(&mut d)?;
        fh_out.fill(0);
        fh_out[..fh.len()].copy_from_slice(fh);
        fh_len = fh.len() as u8;
    }
    let _ = skip_post_op_attr(&mut d)?;
    skip_wcc(&mut d)?;
    Some((stat, fh_len))
}

pub fn decode_nfs_remove(body: &[u8]) -> Option<u32> {
    let mut d = XdrDec::new(body);
    let stat = d.u32()?;
    skip_wcc(&mut d)?;
    Some(stat)
}

pub fn decode_nfs_fsstat(body: &[u8]) -> Option<(u32, u64, u64, u64)> {
    let mut d = XdrDec::new(body);
    let stat = d.u32()?;
    let _ = skip_post_op_attr(&mut d)?;
    if stat != NFS3_OK {
        return Some((stat, 0, 0, 0));
    }
    let tbytes = d.u64()?;
    let fbytes = d.u64()?;
    let abytes = d.u64()?;
    let _tfiles = d.u64()?;
    let _ffiles = d.u64()?;
    let _afiles = d.u64()?;
    let _invar = d.u32()?;
    Some((stat, tbytes, fbytes, abytes))
}

pub fn decode_nfs_commit(body: &[u8]) -> Option<u32> {
    let mut d = XdrDec::new(body);
    let stat = d.u32()?;
    skip_wcc(&mut d)?;
    if stat == NFS3_OK {
        d.skip(8)?;
    }
    Some(stat)
}

pub const NAME_MAX: usize = 64;
pub const LIST_MAX: usize = 32;

#[derive(Clone, Copy)]
pub struct DirEnt {
    pub name: [u8; NAME_MAX],
    pub name_len: u8,
    pub fileid: u64,
    pub size: u64,
    pub cookie: u64,
}

impl DirEnt {
    pub const fn empty() -> Self {
        Self {
            name: [0; NAME_MAX],
            name_len: 0,
            fileid: 0,
            size: 0,
            cookie: 0,
        }
    }

    pub fn name_bytes(&self) -> &[u8] {
        &self.name[..usize::from(self.name_len)]
    }
}

/// Parse READDIRPLUS. `need_lookup` names had no attributes or handle.
pub fn decode_readdirplus(
    body: &[u8],
    out: &mut [DirEnt; LIST_MAX],
    cookieverf: &mut [u8; NFS3_COOKIEVERFSIZE],
) -> Option<(u32, usize, bool)> {
    let mut d = XdrDec::new(body);
    let stat = d.u32()?;
    let _ = skip_post_op_attr(&mut d)?;
    if stat != NFS3_OK {
        return Some((stat, 0, true));
    }
    let verf = d.opaque_fixed(NFS3_COOKIEVERFSIZE)?;
    cookieverf.copy_from_slice(verf);
    let mut n = 0usize;
    while d.boolean()? {
        let fileid = d.u64()?;
        let name = d.string(255)?;
        let cookie = d.u64()?;
        // RFC 1813 §3.3.17 entryplus3: name_attributes then name_handle.
        let size = match skip_post_op_attr(&mut d)? {
            Some((sz, _)) => sz,
            None => 0,
        };
        if d.boolean()? {
            let _ = decode_fh(&mut d)?;
        }
        if name != b"."
            && name != b".."
            && n < LIST_MAX
            && !name.is_empty()
            && name.len() <= NAME_MAX
        {
            let mut e = DirEnt::empty();
            e.name[..name.len()].copy_from_slice(name);
            e.name_len = name.len() as u8;
            e.fileid = fileid;
            e.size = size;
            e.cookie = cookie;
            out[n] = e;
            n += 1;
        }
    }
    let eof = d.boolean()?;
    Some((stat, n, eof))
}

/// Parse READDIR (no sizes). Caller fills size with LOOKUP+GETATTR.
pub fn decode_readdir(
    body: &[u8],
    out: &mut [DirEnt; LIST_MAX],
    cookieverf: &mut [u8; NFS3_COOKIEVERFSIZE],
) -> Option<(u32, usize, bool)> {
    let mut d = XdrDec::new(body);
    let stat = d.u32()?;
    let _ = skip_post_op_attr(&mut d)?;
    if stat != NFS3_OK {
        return Some((stat, 0, true));
    }
    let verf = d.opaque_fixed(NFS3_COOKIEVERFSIZE)?;
    cookieverf.copy_from_slice(verf);
    let mut n = 0usize;
    while d.boolean()? {
        let fileid = d.u64()?;
        let name = d.string(255)?;
        let cookie = d.u64()?;
        if name != b"."
            && name != b".."
            && n < LIST_MAX
            && !name.is_empty()
            && name.len() <= NAME_MAX
        {
            let mut e = DirEnt::empty();
            e.name[..name.len()].copy_from_slice(name);
            e.name_len = name.len() as u8;
            e.fileid = fileid;
            e.cookie = cookie;
            out[n] = e;
            n += 1;
        }
    }
    let eof = d.boolean()?;
    Some((stat, n, eof))
}

pub fn nfs_err_str(stat: u32) -> &'static str {
    match stat {
        NFS3ERR_NOENT => "noent",
        NFS3ERR_ACCES => "acces",
        NFS3ERR_NOSPC => "nospc",
        _ => "nfs",
    }
}

/// Build a SUCCESS reply around `results` (test helper and mock server).
pub fn encode_accepted_reply(out: &mut [u8], xid: u32, results: &[u8]) -> Option<usize> {
    let mut enc = XdrEnc::new(out);
    enc.u32(xid)?;
    enc.u32(MSG_REPLY)?;
    enc.u32(MSG_ACCEPTED)?;
    encode_auth_none(&mut enc)?;
    enc.u32(SUCCESS)?;
    let n = enc.len();
    if n.checked_add(results.len())? > out.len() {
        return None;
    }
    out[n..n + results.len()].copy_from_slice(results);
    Some(n + results.len())
}

pub fn encode_fattr(enc: &mut XdrEnc<'_>, size: u64, fileid: u64, dir: bool) -> Option<()> {
    enc.u32(if dir { 2 } else { 1 })?;
    enc.u32(0o644)?;
    enc.u32(1)?;
    enc.u32(0)?;
    enc.u32(0)?;
    enc.u64(size)?;
    enc.u64(size)?;
    enc.u32(0)?;
    enc.u32(0)?;
    enc.u64(1)?;
    enc.u64(fileid)?;
    for _ in 0..6 {
        enc.u32(0)?;
    }
    Some(())
}

pub fn encode_post_op_attr(enc: &mut XdrEnc<'_>, size: u64, fileid: u64, dir: bool) -> Option<()> {
    enc.boolean(true)?;
    encode_fattr(enc, size, fileid, dir)
}

pub fn encode_wcc_ok(enc: &mut XdrEnc<'_>, size: u64, fileid: u64) -> Option<()> {
    enc.boolean(false)?;
    encode_post_op_attr(enc, size, fileid, false)
}
