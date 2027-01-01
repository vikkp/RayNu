//! RFC 7143 iSCSI, RFC 1994 CHAP, RFC 1321 MD5, and SCSI SBC-3 codecs.
//!
//! Pillar: [Z] [A]
//! Proven Core: **outside** (ADR-002).
//! VERIFICATION: L1 host tests. Host/CI never print an iron marker.
//!
//! Pure Rust, `no_std`. Parsers are bounds-checked and do not panic.
//! DataSegmentLength is capped at 16 KiB. Large scratch lives with the caller.

/// RFC 7143 Basic Header Segment length.
pub const BHS_LEN: usize = 48;
/// Hard cap on one PDU data segment.
pub const DATA_CAP: usize = 16 * 1024;
/// Negotiated MaxRecvDataSegmentLength / burst.
pub const SEG_LEN: usize = 8 * 1024;
/// CHAP challenge ceiling (RFC 1994 has no fixed max; we bound it).
pub const CHAP_MAX: usize = 1024;
/// SendTargets keeps at most this many portals.
pub const TARGET_CAP: usize = 16;

pub const OP_NOP_OUT: u8 = 0x00;
pub const OP_SCSI_CMD: u8 = 0x01;
pub const OP_LOGIN_REQ: u8 = 0x03;
pub const OP_TEXT_REQ: u8 = 0x04;
pub const OP_DATA_OUT: u8 = 0x05;
pub const OP_LOGOUT_REQ: u8 = 0x06;
pub const OP_NOP_IN: u8 = 0x20;
pub const OP_SCSI_RSP: u8 = 0x21;
pub const OP_LOGIN_RSP: u8 = 0x23;
pub const OP_TEXT_RSP: u8 = 0x24;
pub const OP_DATA_IN: u8 = 0x25;
pub const OP_LOGOUT_RSP: u8 = 0x26;
pub const OP_R2T: u8 = 0x31;

pub const IMMEDIATE: u8 = 0x40;
pub const FLAG_FINAL: u8 = 0x80;
pub const SCSI_READ: u8 = 0x40;
pub const SCSI_WRITE: u8 = 0x20;

pub const STAGE_SECURITY: u8 = 0;
pub const STAGE_OPERATIONAL: u8 = 1;
pub const STAGE_FULL: u8 = 3;

pub const LOGIN_OK: u16 = 0x0000;
pub const LOGIN_AUTH_FAIL: u16 = 0x0201;

pub const SCSI_INQUIRY: u8 = 0x12;
pub const SCSI_TUR: u8 = 0x00;
pub const SCSI_READ_CAP10: u8 = 0x25;
pub const SCSI_READ_CAP16: u8 = 0x9e;
pub const SCSI_READ10: u8 = 0x28;
pub const SCSI_READ16: u8 = 0x88;
pub const SCSI_WRITE10: u8 = 0x2a;
pub const SCSI_WRITE16: u8 = 0x8a;
pub const SCSI_SYNC10: u8 = 0x35;

pub const TTT_NONE: u32 = 0xffff_ffff;

// ---- RFC 1321 MD5 ---------------------------------------------------------

const MD5_S: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
    14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15,
    21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

const MD5_K: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

/// Streaming MD5. The 64-byte block stays on the stack; callers never copy
/// a challenge onto a 1 KiB stack buffer.
#[derive(Clone, Copy)]
pub struct Md5 {
    state: [u32; 4],
    buf: [u8; 64],
    filled: usize,
    bytes: u64,
}

impl Md5 {
    pub const fn new() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476],
            buf: [0; 64],
            filled: 0,
            bytes: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.bytes = self.bytes.wrapping_add(data.len() as u64);
        if self.filled > 0 {
            let need = 64 - self.filled;
            let take = data.len().min(need);
            self.buf[self.filled..self.filled + take].copy_from_slice(&data[..take]);
            self.filled += take;
            data = &data[take..];
            if self.filled < 64 {
                return;
            }
            let block = self.buf;
            md5_block(&mut self.state, &block);
            self.filled = 0;
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            md5_block(&mut self.state, &block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.filled = data.len();
        }
    }

    pub fn finish(mut self) -> [u8; 16] {
        let bits = self.bytes.wrapping_mul(8);
        let mut pad = [0u8; 128];
        pad[0] = 0x80;
        let pad_len = if self.filled < 56 {
            56 - self.filled
        } else {
            120 - self.filled
        };
        pad[pad_len..pad_len + 8].copy_from_slice(&bits.to_le_bytes());
        // Padding is not part of the message length.
        let saved = self.bytes;
        self.update(&pad[..pad_len + 8]);
        self.bytes = saved;
        let mut out = [0u8; 16];
        for (i, w) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        out
    }
}

fn md5_block(state: &mut [u32; 4], block: &[u8; 64]) {
    let mut x = [0u32; 16];
    for i in 0..16 {
        x[i] = u32::from_le_bytes([
            block[i * 4],
            block[i * 4 + 1],
            block[i * 4 + 2],
            block[i * 4 + 3],
        ]);
    }
    let (mut a, mut b, mut c, mut d) = (state[0], state[1], state[2], state[3]);
    for i in 0..64 {
        let (f, g) = if i < 16 {
            ((b & c) | (!b & d), i)
        } else if i < 32 {
            ((d & b) | (!d & c), (5 * i + 1) % 16)
        } else if i < 48 {
            (b ^ c ^ d, (3 * i + 5) % 16)
        } else {
            (c ^ (b | !d), (7 * i) % 16)
        };
        let tmp = d;
        d = c;
        c = b;
        b = b.wrapping_add(
            a.wrapping_add(f)
                .wrapping_add(MD5_K[i])
                .wrapping_add(x[g])
                .rotate_left(MD5_S[i]),
        );
        a = tmp;
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
}

/// One-shot MD5.
pub fn md5(data: &[u8]) -> [u8; 16] {
    let mut h = Md5::new();
    h.update(data);
    h.finish()
}

/// RFC 1994: `MD5(CHAP_I || secret || challenge)`.
pub fn chap_md5(id: u8, secret: &[u8], challenge: &[u8]) -> [u8; 16] {
    let mut h = Md5::new();
    h.update(&[id]);
    h.update(secret);
    h.update(challenge);
    h.finish()
}

const HEX: &[u8; 16] = b"0123456789abcdef";

pub fn hex_encode(bytes: &[u8], out: &mut [u8]) -> Option<usize> {
    let need = bytes.len().checked_mul(2)?;
    if out.len() < need {
        return None;
    }
    for (i, b) in bytes.iter().enumerate() {
        out[i * 2] = HEX[usize::from(b >> 4)];
        out[i * 2 + 1] = HEX[usize::from(b & 0x0f)];
    }
    Some(need)
}

fn hex_nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Decode hex. Empty, odd length, and non-hex digits are refused.
pub fn hex_decode(text: &[u8], out: &mut [u8]) -> Option<usize> {
    if text.is_empty() || text.len() % 2 != 0 {
        return None;
    }
    let n = text.len() / 2;
    if n > out.len() {
        return None;
    }
    for i in 0..n {
        let hi = hex_nibble(text[i * 2])?;
        let lo = hex_nibble(text[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(n)
}

/// Parse `0x...` or bare hex CHAP challenge. Caps at [`CHAP_MAX`].
pub fn parse_chap_challenge(text: &[u8], out: &mut [u8]) -> Option<usize> {
    let hex = if text.len() >= 2 && text[0] == b'0' && (text[1] == b'x' || text[1] == b'X') {
        &text[2..]
    } else {
        text
    };
    if hex.is_empty() || hex.len() % 2 != 0 || hex.len() / 2 > CHAP_MAX {
        return None;
    }
    if out.len() < hex.len() / 2 {
        return None;
    }
    hex_decode(hex, out)
}

// ---- BHS / PDU ------------------------------------------------------------

pub fn pad4(n: usize) -> usize {
    (n + 3) & !3
}

pub fn be24(b: &[u8]) -> u32 {
    if b.len() < 3 {
        return 0;
    }
    (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2])
}

pub fn put_be24(out: &mut [u8], v: u32) {
    if out.len() < 3 {
        return;
    }
    out[0] = ((v >> 16) & 0xff) as u8;
    out[1] = ((v >> 8) & 0xff) as u8;
    out[2] = (v & 0xff) as u8;
}

pub fn be16(b: &[u8]) -> u16 {
    if b.len() < 2 {
        return 0;
    }
    u16::from_be_bytes([b[0], b[1]])
}

pub fn be32(b: &[u8]) -> u32 {
    if b.len() < 4 {
        return 0;
    }
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

pub fn be64(b: &[u8]) -> u64 {
    if b.len() < 8 {
        return 0;
    }
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// DataSegmentLength from a BHS. `None` when the 24-bit length exceeds the cap.
pub fn data_len(bhs: &[u8]) -> Option<usize> {
    if bhs.len() < BHS_LEN {
        return None;
    }
    let n = be24(&bhs[5..8]) as usize;
    (n <= DATA_CAP).then_some(n)
}

/// Bytes on the wire for one PDU, including 4-byte pad. `None` if truncated
/// header or oversized data.
pub fn pdu_wire_len(bhs: &[u8]) -> Option<usize> {
    let n = data_len(bhs)?;
    BHS_LEN.checked_add(pad4(n))
}

pub fn opcode(bhs: &[u8]) -> u8 {
    bhs.first().copied().unwrap_or(0) & 0x3f
}

fn zero_bhs(bhs: &mut [u8; BHS_LEN]) {
    bhs.fill(0);
}

fn set_data_len(bhs: &mut [u8; BHS_LEN], n: usize) -> bool {
    if n > DATA_CAP {
        return false;
    }
    put_be24(&mut bhs[5..8], n as u32);
    true
}

/// Copy `data` into `out` after a 48-byte BHS, padded to 4 bytes. Returns
/// the wire length.
pub fn finish_pdu(bhs: &mut [u8; BHS_LEN], data: &[u8], out: &mut [u8]) -> Option<usize> {
    if !set_data_len(bhs, data.len()) {
        return None;
    }
    let wire = BHS_LEN + pad4(data.len());
    if out.len() < wire {
        return None;
    }
    out[..BHS_LEN].copy_from_slice(bhs);
    if !data.is_empty() {
        out[BHS_LEN..BHS_LEN + data.len()].copy_from_slice(data);
    }
    for b in &mut out[BHS_LEN + data.len()..wire] {
        *b = 0;
    }
    Some(wire)
}

/// Append `Key=Value\0` to a login/text payload.
pub fn put_kv(out: &mut [u8], n: &mut usize, key: &[u8], val: &[u8]) -> bool {
    let need = key.len() + 1 + val.len() + 1;
    if n.saturating_add(need) > out.len() {
        return false;
    }
    out[*n..*n + key.len()].copy_from_slice(key);
    *n += key.len();
    out[*n] = b'=';
    *n += 1;
    out[*n..*n + val.len()].copy_from_slice(val);
    *n += val.len();
    out[*n] = 0;
    *n += 1;
    true
}

/// Find `Key=` in a NUL-separated text payload. Returns the value bytes.
pub fn find_kv<'a>(data: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let mut i = 0;
    while i < data.len() {
        let start = i;
        while i < data.len() && data[i] != 0 {
            i += 1;
        }
        let pair = &data[start..i];
        if i < data.len() {
            i += 1;
        }
        if pair.len() > key.len() && pair.starts_with(key) && pair[key.len()] == b'=' {
            return Some(&pair[key.len() + 1..]);
        }
        if i == start {
            break;
        }
    }
    None
}

fn login_flags(transit: bool, cont: bool, csg: u8, nsg: u8) -> u8 {
    let mut f = (csg & 3) << 2 | (nsg & 3);
    if transit {
        f |= 0x80;
    }
    if cont {
        f |= 0x40;
    }
    f
}

pub fn login_csg(bhs: &[u8]) -> u8 {
    bhs.get(1).copied().unwrap_or(0) >> 2 & 3
}

pub fn login_nsg(bhs: &[u8]) -> u8 {
    bhs.get(1).copied().unwrap_or(0) & 3
}

pub fn login_transit(bhs: &[u8]) -> bool {
    bhs.get(1).copied().unwrap_or(0) & 0x80 != 0
}

/// Build a Login Request. `data` is the text payload.
pub fn build_login_req(
    transit: bool,
    csg: u8,
    nsg: u8,
    isid: &[u8; 6],
    tsih: u16,
    itt: u32,
    cid: u16,
    cmd_sn: u32,
    exp_stat: u32,
    data: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let mut bhs = [0u8; BHS_LEN];
    zero_bhs(&mut bhs);
    bhs[0] = OP_LOGIN_REQ | IMMEDIATE;
    bhs[1] = login_flags(transit, false, csg, nsg);
    bhs[2] = 0x00;
    bhs[3] = 0x00;
    bhs[8..14].copy_from_slice(isid);
    bhs[14..16].copy_from_slice(&tsih.to_be_bytes());
    bhs[16..20].copy_from_slice(&itt.to_be_bytes());
    bhs[20..22].copy_from_slice(&cid.to_be_bytes());
    bhs[24..28].copy_from_slice(&cmd_sn.to_be_bytes());
    bhs[28..32].copy_from_slice(&exp_stat.to_be_bytes());
    finish_pdu(&mut bhs, data, out)
}

pub struct LoginRsp {
    pub transit: bool,
    pub csg: u8,
    pub nsg: u8,
    pub tsih: u16,
    pub itt: u32,
    pub stat_sn: u32,
    pub exp_cmd: u32,
    pub max_cmd: u32,
    pub status: u16,
}

pub fn parse_login_rsp(bhs: &[u8]) -> Option<LoginRsp> {
    if bhs.len() < BHS_LEN || opcode(bhs) != OP_LOGIN_RSP {
        return None;
    }
    Some(LoginRsp {
        transit: login_transit(bhs),
        csg: login_csg(bhs),
        nsg: login_nsg(bhs),
        tsih: be16(&bhs[14..16]),
        itt: be32(&bhs[16..20]),
        stat_sn: be32(&bhs[24..28]),
        exp_cmd: be32(&bhs[28..32]),
        max_cmd: be32(&bhs[32..36]),
        status: u16::from(bhs[36]) << 8 | u16::from(bhs[37]),
    })
}

pub fn build_text_req(
    itt: u32,
    cmd_sn: u32,
    exp_stat: u32,
    lun: u16,
    data: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let mut bhs = [0u8; BHS_LEN];
    bhs[0] = OP_TEXT_REQ | IMMEDIATE;
    bhs[1] = FLAG_FINAL;
    put_lun(&mut bhs, lun);
    bhs[16..20].copy_from_slice(&itt.to_be_bytes());
    bhs[20..24].copy_from_slice(&TTT_NONE.to_be_bytes());
    bhs[24..28].copy_from_slice(&cmd_sn.to_be_bytes());
    bhs[28..32].copy_from_slice(&exp_stat.to_be_bytes());
    finish_pdu(&mut bhs, data, out)
}

pub fn build_nop_out(
    itt: u32,
    ttt: u32,
    cmd_sn: u32,
    exp_stat: u32,
    lun: u16,
    out: &mut [u8],
) -> Option<usize> {
    let mut bhs = [0u8; BHS_LEN];
    bhs[0] = OP_NOP_OUT | IMMEDIATE;
    bhs[1] = FLAG_FINAL;
    put_lun(&mut bhs, lun);
    bhs[16..20].copy_from_slice(&itt.to_be_bytes());
    bhs[20..24].copy_from_slice(&ttt.to_be_bytes());
    bhs[24..28].copy_from_slice(&cmd_sn.to_be_bytes());
    bhs[28..32].copy_from_slice(&exp_stat.to_be_bytes());
    finish_pdu(&mut bhs, &[], out)
}

pub fn parse_nop_in(bhs: &[u8]) -> Option<(u32, u32, u32)> {
    if bhs.len() < BHS_LEN || opcode(bhs) != OP_NOP_IN {
        return None;
    }
    Some((be32(&bhs[16..20]), be32(&bhs[20..24]), be32(&bhs[24..28])))
}

pub fn build_logout_req(
    itt: u32,
    cmd_sn: u32,
    exp_stat: u32,
    cid: u16,
    out: &mut [u8],
) -> Option<usize> {
    let mut bhs = [0u8; BHS_LEN];
    bhs[0] = OP_LOGOUT_REQ | IMMEDIATE;
    bhs[1] = FLAG_FINAL; // reason 0 = close session
    bhs[16..20].copy_from_slice(&itt.to_be_bytes());
    bhs[20..22].copy_from_slice(&cid.to_be_bytes());
    bhs[24..28].copy_from_slice(&cmd_sn.to_be_bytes());
    bhs[28..32].copy_from_slice(&exp_stat.to_be_bytes());
    finish_pdu(&mut bhs, &[], out)
}

pub fn parse_logout_rsp(bhs: &[u8]) -> Option<u8> {
    if bhs.len() < BHS_LEN || opcode(bhs) != OP_LOGOUT_RSP {
        return None;
    }
    Some(bhs[2])
}

fn put_lun(bhs: &mut [u8; BHS_LEN], lun: u16) {
    let enc = if lun <= 255 {
        lun
    } else if lun <= 16383 {
        0x4000 | lun
    } else {
        0
    };
    bhs[8..10].copy_from_slice(&enc.to_be_bytes());
}

pub fn build_scsi_cmd(
    read: bool,
    write: bool,
    lun: u16,
    itt: u32,
    exp_len: u32,
    cmd_sn: u32,
    exp_stat: u32,
    cdb: &[u8; 16],
    out: &mut [u8],
) -> Option<usize> {
    let mut bhs = [0u8; BHS_LEN];
    bhs[0] = OP_SCSI_CMD;
    let mut flags = FLAG_FINAL;
    if read {
        flags |= SCSI_READ;
    }
    if write {
        flags |= SCSI_WRITE;
    }
    bhs[1] = flags;
    put_lun(&mut bhs, lun);
    bhs[16..20].copy_from_slice(&itt.to_be_bytes());
    bhs[20..24].copy_from_slice(&exp_len.to_be_bytes());
    bhs[24..28].copy_from_slice(&cmd_sn.to_be_bytes());
    bhs[28..32].copy_from_slice(&exp_stat.to_be_bytes());
    bhs[32..48].copy_from_slice(cdb);
    finish_pdu(&mut bhs, &[], out)
}

pub fn build_data_out(
    last: bool,
    lun: u16,
    itt: u32,
    ttt: u32,
    data_sn: u32,
    offset: u32,
    exp_stat: u32,
    data: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let mut bhs = [0u8; BHS_LEN];
    bhs[0] = OP_DATA_OUT;
    bhs[1] = if last { FLAG_FINAL } else { 0 };
    put_lun(&mut bhs, lun);
    bhs[16..20].copy_from_slice(&itt.to_be_bytes());
    bhs[20..24].copy_from_slice(&ttt.to_be_bytes());
    bhs[28..32].copy_from_slice(&exp_stat.to_be_bytes());
    bhs[36..40].copy_from_slice(&data_sn.to_be_bytes());
    bhs[40..44].copy_from_slice(&offset.to_be_bytes());
    finish_pdu(&mut bhs, data, out)
}

pub struct ScsiRsp {
    pub status: u8,
    pub response: u8,
    pub itt: u32,
    pub stat_sn: u32,
    pub exp_cmd: u32,
    pub max_cmd: u32,
    pub residual: u32,
    pub flags: u8,
}

pub fn parse_scsi_rsp(bhs: &[u8]) -> Option<ScsiRsp> {
    if bhs.len() < BHS_LEN || opcode(bhs) != OP_SCSI_RSP {
        return None;
    }
    Some(ScsiRsp {
        status: bhs[3],
        response: bhs[2],
        flags: bhs[1],
        itt: be32(&bhs[16..20]),
        stat_sn: be32(&bhs[24..28]),
        exp_cmd: be32(&bhs[28..32]),
        max_cmd: be32(&bhs[32..36]),
        residual: be32(&bhs[44..48]),
    })
}

pub struct DataIn {
    pub final_pdu: bool,
    pub status_bit: bool,
    pub status: u8,
    pub itt: u32,
    pub data_sn: u32,
    pub offset: u32,
    pub residual: u32,
    pub stat_sn: u32,
}

pub fn parse_data_in(bhs: &[u8]) -> Option<DataIn> {
    if bhs.len() < BHS_LEN || opcode(bhs) != OP_DATA_IN {
        return None;
    }
    Some(DataIn {
        final_pdu: bhs[1] & FLAG_FINAL != 0,
        status_bit: bhs[1] & 0x01 != 0,
        status: bhs[3],
        itt: be32(&bhs[16..20]),
        stat_sn: be32(&bhs[24..28]),
        data_sn: be32(&bhs[36..40]),
        offset: be32(&bhs[40..44]),
        residual: be32(&bhs[44..48]),
    })
}

pub struct R2t {
    pub itt: u32,
    pub ttt: u32,
    pub r2t_sn: u32,
    pub offset: u32,
    pub want: u32,
    pub stat_sn: u32,
}

pub fn parse_r2t(bhs: &[u8]) -> Option<R2t> {
    if bhs.len() < BHS_LEN || opcode(bhs) != OP_R2T {
        return None;
    }
    Some(R2t {
        itt: be32(&bhs[16..20]),
        ttt: be32(&bhs[20..24]),
        stat_sn: be32(&bhs[24..28]),
        r2t_sn: be32(&bhs[36..40]),
        offset: be32(&bhs[40..44]),
        want: be32(&bhs[44..48]),
    })
}

pub fn cdb_inquiry() -> [u8; 16] {
    let mut c = [0u8; 16];
    c[0] = SCSI_INQUIRY;
    c[4] = 36;
    c
}

pub fn cdb_tur() -> [u8; 16] {
    [0u8; 16]
}

pub fn cdb_read_cap10() -> [u8; 16] {
    let mut c = [0u8; 16];
    c[0] = SCSI_READ_CAP10;
    c
}

pub fn cdb_read_cap16() -> [u8; 16] {
    let mut c = [0u8; 16];
    c[0] = SCSI_READ_CAP16;
    c[1] = 0x10;
    c[13] = 32;
    c
}

pub fn cdb_read(lba: u64, blocks: u16) -> [u8; 16] {
    let mut c = [0u8; 16];
    if lba > u64::from(u32::MAX) {
        c[0] = SCSI_READ16;
        c[2..10].copy_from_slice(&lba.to_be_bytes());
        c[10..14].copy_from_slice(&u32::from(blocks).to_be_bytes());
    } else {
        c[0] = SCSI_READ10;
        c[2..6].copy_from_slice(&(lba as u32).to_be_bytes());
        c[7..9].copy_from_slice(&blocks.to_be_bytes());
    }
    c
}

pub fn cdb_write(lba: u64, blocks: u16) -> [u8; 16] {
    let mut c = [0u8; 16];
    if lba > u64::from(u32::MAX) {
        c[0] = SCSI_WRITE16;
        c[2..10].copy_from_slice(&lba.to_be_bytes());
        c[10..14].copy_from_slice(&u32::from(blocks).to_be_bytes());
    } else {
        c[0] = SCSI_WRITE10;
        c[2..6].copy_from_slice(&(lba as u32).to_be_bytes());
        c[7..9].copy_from_slice(&blocks.to_be_bytes());
    }
    c
}

pub fn cdb_sync10() -> [u8; 16] {
    let mut c = [0u8; 16];
    c[0] = SCSI_SYNC10;
    c
}

pub fn parse_inquiry(data: &[u8]) -> Option<([u8; 8], [u8; 16])> {
    if data.len() < 32 {
        return None;
    }
    let mut vendor = [0u8; 8];
    let mut product = [0u8; 16];
    vendor.copy_from_slice(&data[8..16]);
    product.copy_from_slice(&data[16..32]);
    Some((vendor, product))
}

pub fn parse_cap10(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 8 {
        return None;
    }
    Some((be32(&data[0..4]), be32(&data[4..8])))
}

pub fn parse_cap16(data: &[u8]) -> Option<(u64, u32)> {
    if data.len() < 12 {
        return None;
    }
    Some((be64(&data[0..8]), be32(&data[8..12])))
}

/// One discovered portal.
#[derive(Clone, Copy)]
pub struct Target {
    pub name: [u8; 96],
    pub name_len: u8,
    pub ip: [u8; 4],
    pub port: u16,
    pub tpgt: u16,
}

impl Target {
    pub const fn empty() -> Self {
        Self {
            name: [0; 96],
            name_len: 0,
            ip: [0; 4],
            port: 3260,
            tpgt: 1,
        }
    }
}

fn parse_ipv4_bytes(s: &[u8]) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut idx = 0usize;
    let mut cur = 0u16;
    let mut digits = 0u8;
    for &c in s {
        if c == b'.' {
            if digits == 0 || idx >= 3 || cur > 255 {
                return None;
            }
            out[idx] = cur as u8;
            idx += 1;
            cur = 0;
            digits = 0;
        } else if c.is_ascii_digit() {
            digits = digits.saturating_add(1);
            if digits > 3 {
                return None;
            }
            cur = cur * 10 + u16::from(c - b'0');
        } else {
            return None;
        }
    }
    if idx != 3 || digits == 0 || cur > 255 {
        return None;
    }
    out[3] = cur as u8;
    if out == [0; 4] {
        return None;
    }
    Some(out)
}

/// Parse SendTargets text. `TargetName=` starts a record; `TargetAddress=`
/// fills `ip:port,tpgt`. Extra records past [`TARGET_CAP`] are dropped.
pub fn parse_send_targets(data: &[u8], out: &mut [Target; TARGET_CAP]) -> usize {
    for t in out.iter_mut() {
        *t = Target::empty();
    }
    let mut n = 0usize;
    let mut i = 0usize;
    while i < data.len() {
        let start = i;
        while i < data.len() && data[i] != 0 {
            i += 1;
        }
        let pair = &data[start..i];
        if i < data.len() {
            i += 1;
        }
        if let Some(name) = pair.strip_prefix(b"TargetName=") {
            if n < TARGET_CAP && !name.is_empty() && name.len() <= 96 {
                out[n].name[..name.len()].copy_from_slice(name);
                out[n].name_len = name.len() as u8;
                n += 1;
            }
        } else if let Some(addr) = pair.strip_prefix(b"TargetAddress=") {
            if n == 0 {
                continue;
            }
            // A second TargetAddress under the same TargetName is another portal.
            if out[n - 1].ip != [0; 4] {
                if n >= TARGET_CAP {
                    continue;
                }
                out[n] = out[n - 1];
                out[n].ip = [0; 4];
                out[n].port = 3260;
                out[n].tpgt = 1;
                n += 1;
            }
            let slot = &mut out[n - 1];
            let (hostport, tpgt) = match addr.iter().position(|&c| c == b',') {
                Some(at) => (&addr[..at], parse_u16(&addr[at + 1..]).unwrap_or(1)),
                None => (addr, 1),
            };
            let (host, port) = match hostport.iter().rposition(|&c| c == b':') {
                Some(at) => (
                    &hostport[..at],
                    parse_u16(&hostport[at + 1..]).unwrap_or(3260),
                ),
                None => (hostport, 3260),
            };
            if let Some(ip) = parse_ipv4_bytes(host) {
                slot.ip = ip;
                slot.port = if port == 0 { 3260 } else { port };
                slot.tpgt = tpgt;
            }
        }
        if i == start {
            break;
        }
    }
    n
}

fn parse_u16(s: &[u8]) -> Option<u16> {
    if s.is_empty() || s.len() > 5 {
        return None;
    }
    let mut v = 0u32;
    for &c in s {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v * 10 + u32::from(c - b'0');
        if v > 65535 {
            return None;
        }
    }
    Some(v as u16)
}

/// Security-stage login keys. `chap` true sends `AuthMethod=CHAP` only.
pub fn login_security_keys(
    initiator: &[u8],
    target: Option<&[u8]>,
    discovery: bool,
    chap: bool,
    out: &mut [u8],
) -> Option<usize> {
    let mut n = 0usize;
    if !put_kv(out, &mut n, b"InitiatorName", initiator) {
        return None;
    }
    if let Some(t) = target {
        if !put_kv(out, &mut n, b"TargetName", t) {
            return None;
        }
    }
    if !put_kv(
        out,
        &mut n,
        b"SessionType",
        if discovery { b"Discovery" } else { b"Normal" },
    ) {
        return None;
    }
    if !put_kv(
        out,
        &mut n,
        b"AuthMethod",
        if chap { b"CHAP" } else { b"None" },
    ) {
        return None;
    }
    Some(n)
}

/// Discovery operational keys. RFC 7143 forbids the Normal-only burst keys.
pub fn login_discovery_oper_keys(out: &mut [u8]) -> Option<usize> {
    let mut n = 0usize;
    let pairs: &[(&[u8], &[u8])] = &[
        (b"HeaderDigest", b"None"),
        (b"DataDigest", b"None"),
        (b"MaxRecvDataSegmentLength", b"8192"),
    ];
    for (k, v) in pairs {
        if !put_kv(out, &mut n, k, v) {
            return None;
        }
    }
    Some(n)
}

/// Operational-stage keys from the C18 bar.
pub fn login_oper_keys(out: &mut [u8]) -> Option<usize> {
    let mut n = 0usize;
    let pairs: &[(&[u8], &[u8])] = &[
        (b"HeaderDigest", b"None"),
        (b"DataDigest", b"None"),
        (b"MaxRecvDataSegmentLength", b"8192"),
        (b"InitialR2T", b"Yes"),
        (b"ImmediateData", b"No"),
        (b"FirstBurstLength", b"8192"),
        (b"MaxBurstLength", b"8192"),
        (b"DefaultTime2Wait", b"2"),
        (b"DefaultTime2Retain", b"0"),
        (b"MaxConnections", b"1"),
        (b"ErrorRecoveryLevel", b"0"),
    ];
    for (k, v) in pairs {
        if !put_kv(out, &mut n, k, v) {
            return None;
        }
    }
    Some(n)
}

/// True when the target tried to drop CHAP after we required it.
pub fn chap_downgrade(chap_required: bool, data: &[u8]) -> bool {
    if !chap_required {
        return false;
    }
    match find_kv(data, b"AuthMethod") {
        Some(v) if v.eq_ignore_ascii_case(b"None") => true,
        Some(v) if v.eq_ignore_ascii_case(b"CHAP") => false,
        Some(_) => true,
        None => false,
    }
}
