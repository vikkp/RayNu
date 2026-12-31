use super::*;

const RFC_SECRET: &[u8; 20] = b"12345678901234567890";

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn code(t: u64) -> String {
    String::from_utf8(code_for_step(RFC_SECRET, t / PERIOD).to_vec()).unwrap()
}

#[test]
fn rfc3174_sha1_vectors() {
    assert_eq!(
        hex(&sha1(b"abc")),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
    assert_eq!(
        hex(&sha1(
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
        )),
        "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
    );
    assert_eq!(
        hex(&sha1(&vec![b'a'; 1_000_000])),
        "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
    );
    let long = "0123456701234567012345670123456701234567012345670123456701234567".repeat(10);
    assert_eq!(
        hex(&sha1(long.as_bytes())),
        "dea356a2cddd90c7a7ecedc5ebb563934f460452"
    );
    assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
}

#[test]
fn rfc2202_hmac_sha1_vectors() {
    assert_eq!(
        hex(&hmac_sha1(&[0x0b; 20], b"Hi There")),
        "b617318655057264e28bc0b6fb378c8ef146be00"
    );
    assert_eq!(
        hex(&hmac_sha1(b"Jefe", b"what do ya want for nothing?")),
        "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"
    );
    assert_eq!(
        hex(&hmac_sha1(
            &[0xaa; 80],
            b"Test Using Larger Than Block-Size Key - Hash Key First"
        )),
        "aa4ae5e15272d00e95705637ce8a3b55ed402112"
    );
}

#[test]
fn rfc6238_appendix_b_vectors() {
    for (t, eight, six) in [
        (59u64, 94_287_082u32, "287082"),
        (1_111_111_109, 7_081_804, "081804"),
        (1_111_111_111, 14_050_471, "050471"),
        (1_234_567_890, 89_005_924, "005924"),
        (2_000_000_000, 69_279_037, "279037"),
        (20_000_000_000, 65_353_130, "353130"),
    ] {
        assert_eq!(hotp_truncated(RFC_SECRET, t / PERIOD) % 100_000_000, eight);
        assert_eq!(code(t), six);
        assert_eq!(verify_totp(RFC_SECRET, t, six, 0), Some(t / PERIOD));
    }
}

#[test]
fn rfc4648_base32_vectors() {
    for (plain, padded) in [
        ("", ""),
        ("f", "MY======"),
        ("fo", "MZXQ===="),
        ("foo", "MZXW6==="),
        ("foob", "MZXW6YQ="),
        ("fooba", "MZXW6YTB"),
        ("foobar", "MZXW6YTBOI======"),
    ] {
        let bare = padded.trim_end_matches('=');
        let mut out = [0u8; 32];
        let n = base32_encode(plain.as_bytes(), &mut out).unwrap();
        assert_eq!(&out[..n], bare.as_bytes());
        for form in [padded.to_string(), bare.to_string(), bare.to_lowercase()] {
            let mut back = [0u8; 16];
            let m = base32_decode(&form, &mut back).unwrap();
            assert_eq!(&back[..m], plain.as_bytes());
        }
    }
    let mut out = [0u8; B32_LEN];
    assert_eq!(base32_encode(RFC_SECRET, &mut out), Some(32));
    assert_eq!(&out, b"GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    let mut back = [0u8; 20];
    assert_eq!(
        base32_decode(core::str::from_utf8(&out).unwrap(), &mut back),
        Some(20)
    );
    assert_eq!(&back, RFC_SECRET);
}

#[test]
fn base32_refuses_bad_input() {
    let mut out = [0u8; 8];
    assert!(base32_encode(b"foobar", &mut out).is_none());
    for bad in ["MZXW1", "M", "MZX", "MY=", "MY=====A", "========", "MZ XW"] {
        assert!(base32_decode(bad, &mut out).is_none(), "{bad}");
    }
    assert!(base32_decode("MZXW6YTBOI", &mut [0u8; 5]).is_none());
}

#[test]
fn verify_accepts_one_step_of_drift() {
    let now = 1_800_000_015u64;
    let step = now / PERIOD;
    assert_eq!(
        verify_totp(RFC_SECRET, now, &code(now - 30), 0),
        Some(step - 1)
    );
    assert_eq!(verify_totp(RFC_SECRET, now, &code(now), 0), Some(step));
    assert_eq!(
        verify_totp(RFC_SECRET, now, &code(now + 30), 0),
        Some(step + 1)
    );
    assert_eq!(verify_totp(RFC_SECRET, now, &code(now - 60), 0), None);
    assert_eq!(verify_totp(RFC_SECRET, now, &code(now + 60), 0), None);
}

#[test]
fn verify_refuses_replayed_and_older_steps() {
    let now = 1_800_000_015u64;
    let step = verify_totp(RFC_SECRET, now, &code(now), 0).unwrap();
    assert_eq!(verify_totp(RFC_SECRET, now, &code(now), step), None);
    assert_eq!(verify_totp(RFC_SECRET, now + 30, &code(now), step), None);
    assert_eq!(verify_totp(RFC_SECRET, now, &code(now - 30), step), None);
    assert_eq!(
        verify_totp(RFC_SECRET, now, &code(now + 30), step),
        Some(step + 1)
    );
}

#[test]
fn verify_requires_six_ascii_digits() {
    for bad in ["", "28708", "2870820", "28708a", " 87082", "+87082", "２８"] {
        assert_eq!(verify_totp(RFC_SECRET, 59, bad, 0), None, "{bad}");
    }
    assert_eq!(verify_totp(RFC_SECRET, 0, &code(0), 0), None);
}
