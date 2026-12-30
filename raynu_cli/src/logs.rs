//! Diffing successive snapshots of a fixed-size log ring.

/// Bytes in `next` that were not in `prev`.
///
/// Finds the longest suffix of `prev` that is a prefix of `next`. With no
/// overlap the ring rolled over completely and all of `next` is new.
pub fn appended<'a>(prev: &[u8], next: &'a [u8]) -> &'a [u8] {
    &next[overlap(prev, next)..]
}

/// Length of the longest suffix of `prev` that prefixes `next`, in linear
/// time (KMP prefix function over `next`, run across `prev`).
pub fn overlap(prev: &[u8], next: &[u8]) -> usize {
    if prev.is_empty() || next.is_empty() {
        return 0;
    }
    let pat = &next[..next.len().min(prev.len())];
    let mut fail = vec![0usize; pat.len()];
    let mut k = 0;
    for i in 1..pat.len() {
        while k > 0 && pat[i] != pat[k] {
            k = fail[k - 1];
        }
        if pat[i] == pat[k] {
            k += 1;
        }
        fail[i] = k;
    }
    let text = &prev[prev.len() - pat.len()..];
    let mut k = 0;
    for &b in text {
        while k > 0 && b != pat[k] {
            k = fail[k - 1];
        }
        if b == pat[k] {
            k += 1;
        }
    }
    k
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_change() {
        assert_eq!(appended(b"boot: ok\n", b"boot: ok\n"), b"");
        assert_eq!(appended(b"", b""), b"");
    }

    #[test]
    fn partial_append() {
        assert_eq!(appended(b"one\n", b"one\ntwo\n"), b"two\n");
        assert_eq!(appended(b"", b"first"), b"first");
        // Full ring: the head dropped off.
        assert_eq!(appended(b"abcdef", b"cdefgh"), b"gh");
        assert_eq!(appended(b"aabaab", b"aabaabc"), b"c");
    }

    #[test]
    fn full_rollover() {
        assert_eq!(appended(b"abcdef", b"uvwxyz"), b"uvwxyz");
        assert_eq!(appended(b"abc", b""), b"");
    }

    #[test]
    fn matches_naive() {
        let naive = |p: &[u8], n: &[u8]| {
            (0..=p.len().min(n.len()))
                .rev()
                .find(|&k| p[p.len() - k..] == n[..k])
                .unwrap()
        };
        let mut x = 12345u32;
        let mut gen = |len: usize| -> Vec<u8> {
            (0..len)
                .map(|_| {
                    x = x.wrapping_mul(1103515245).wrapping_add(12345);
                    b'a' + ((x >> 16) % 3) as u8
                })
                .collect()
        };
        for i in 0..300 {
            let p = gen(i % 17);
            let n = gen((i * 7) % 23);
            assert_eq!(overlap(&p, &n), naive(&p, &n));
        }
    }
}
