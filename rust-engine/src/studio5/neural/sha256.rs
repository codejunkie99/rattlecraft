//! The SHA-256 checksum. The weights in a model file have one, so a damaged file is found.

const PRIMES: [u128; 64] = {
    let mut out = [0; 64];
    let (mut n, mut count) = (2, 0);
    while count < 64 {
        let (mut d, mut prime) = (2, true);
        while d * d <= n {
            if n % d == 0 {
                prime = false;
            }
            d += 1;
        }
        if prime {
            out[count] = n;
            count += 1;
        }
        n += 1;
    }
    out
};

/// The first 32 bits after the point of the root of a prime. The standard defines its
/// constants in this way: `cube` for the round constants, and square roots for the start.
const fn root(p: u128, cube: bool) -> u32 {
    let (mut low, mut high) = (0u128, 1u128 << 38);
    while high - low > 1 {
        let m = (low + high) / 2;
        let small = if cube { m * m * m <= p << 96 } else { m * m <= p << 64 };
        if small { low = m } else { high = m }
    }
    low as u32
}

const ROUND: [u32; 64] = {
    let mut out = [0; 64];
    let mut i = 0;
    while i < 64 {
        out[i] = root(PRIMES[i], true);
        i += 1;
    }
    out
};

const START: [u32; 8] = {
    let mut out = [0; 8];
    let mut i = 0;
    while i < 8 {
        out[i] = root(PRIMES[i], false);
        i += 1;
    }
    out
};

fn block(state: &mut [u32; 8], data: &[u8]) {
    let mut w = [0u32; 64];
    for (w, b) in w.iter_mut().zip(data.chunks_exact(4)) {
        *w = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let t1 = h.wrapping_add(s1).wrapping_add((e & f) ^ (!e & g)).wrapping_add(ROUND[i]).wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
        (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
    }
    for (s, v) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *s = s.wrapping_add(v);
    }
}

/// The checksum as 64 hexadecimal digits.
pub fn hex_digest(data: &[u8]) -> String {
    let mut state = START;
    let whole = data.chunks_exact(64);
    let mut tail = whole.remainder().to_vec();
    whole.for_each(|b| block(&mut state, b));
    tail.push(0x80);
    while tail.len() % 64 != 56 {
        tail.push(0);
    }
    tail.extend((data.len() as u64 * 8).to_be_bytes());
    tail.chunks_exact(64).for_each(|b| block(&mut state, b));
    state.iter().map(|v| format!("{v:08x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::hex_digest;

    #[test]
    fn the_examples_of_the_standard_have_the_known_checksums() {
        assert_eq!(hex_digest(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex_digest(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            hex_digest(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(hex_digest(&[b'a'; 1_000_000]), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }
}
