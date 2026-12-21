//! A fast 128-bit content hash for the cache keys.
//!
//! The hash is not cryptographic. It separates different pixels with a probability of an
//! error of about 2^-64 for each comparison, and it reads several gigabytes per second.

const K: [u64; 8] = [
    0xa076_1d64_78bd_642f,
    0xe703_7ed1_a0b4_28db,
    0x8ebc_6af0_9c88_c6e3,
    0x5899_65cc_7537_4cc3,
    0x1d8e_4e27_c47d_124f,
    0xeb44_acca_b455_d165,
    0x9e37_79b9_7f4a_7c15,
    0xc2b2_ae3d_27d4_eb4f,
];

/// Multiplies two words and folds the 128-bit product.
#[inline(always)]
fn fold(a: u64, b: u64) -> u64 {
    let p = a as u128 * b as u128;
    p as u64 ^ (p >> 64) as u64
}

#[derive(Clone)]
pub struct Hasher {
    lanes: [u64; 4],
    count: u64,
}

impl Hasher {
    pub fn new(tag: u64) -> Self {
        Self { lanes: [tag ^ K[0], tag.rotate_left(17) ^ K[1], tag.rotate_left(34) ^ K[2], tag.rotate_left(51) ^ K[3]], count: 0 }
    }

    /// Adds bytes. Two calls with parts of a slice give a different hash from one call with
    /// the complete slice, so the callers always use the same split.
    #[inline]
    pub fn bytes(&mut self, data: &[u8]) {
        let (blocks, tail) = data.as_chunks::<64>();
        let mut l = self.lanes;
        for b in blocks {
            absorb(&mut l, b);
        }
        if !tail.is_empty() {
            let mut last = [0u8; 64];
            last[..tail.len()].copy_from_slice(tail);
            absorb(&mut l, &last);
        }
        self.lanes = l;
        self.word(data.len() as u64);
    }

    /// Adds floating point values by their bits.
    #[inline]
    pub fn floats(&mut self, data: &[f32]) {
        let (blocks, tail) = data.as_chunks::<16>();
        let mut l = self.lanes;
        for b in blocks {
            absorb_words(&mut l, &pairs(b));
        }
        if !tail.is_empty() {
            let mut last = [0f32; 16];
            last[..tail.len()].copy_from_slice(tail);
            absorb_words(&mut l, &pairs(&last));
        }
        self.lanes = l;
        self.word(data.len() as u64);
    }

    #[inline]
    pub fn word(&mut self, v: u64) {
        self.count = self.count.wrapping_add(1);
        let i = (self.count & 3) as usize;
        self.lanes[i] = fold(self.lanes[i] ^ v ^ K[i + 4], self.count ^ K[i]);
    }

    pub fn key(&mut self, v: u128) {
        self.word(v as u64);
        self.word((v >> 64) as u64);
    }

    pub fn float(&mut self, v: f32) {
        self.word(v.to_bits() as u64);
    }

    pub fn finish(&self) -> u128 {
        let [a, b, c, d] = self.lanes;
        let x = fold(a ^ K[4], b ^ self.count ^ K[5]);
        let y = fold(c ^ K[6], d ^ K[7]);
        let hi = fold(x ^ K[1], y ^ K[2]);
        let lo = fold(x.rotate_left(32) ^ c ^ K[3], y ^ a.rotate_left(23) ^ K[0]);
        (hi as u128) << 64 | lo as u128
    }
}

#[inline(always)]
fn absorb(l: &mut [u64; 4], b: &[u8; 64]) {
    let (w, _) = b.as_chunks::<8>();
    absorb_words(l, &std::array::from_fn(|i| u64::from_le_bytes(w[i])));
}

#[inline(always)]
fn absorb_words(l: &mut [u64; 4], w: &[u64; 8]) {
    l[0] = fold(w[0] ^ K[0], w[1] ^ l[0]);
    l[1] = fold(w[2] ^ K[1], w[3] ^ l[1]);
    l[2] = fold(w[4] ^ K[2], w[5] ^ l[2]);
    l[3] = fold(w[6] ^ K[3], w[7] ^ l[3]);
}

#[inline(always)]
fn pairs(b: &[f32; 16]) -> [u64; 8] {
    std::array::from_fn(|i| b[2 * i].to_bits() as u64 | (b[2 * i + 1].to_bits() as u64) << 32)
}

/// The hash of the JSON form of a value. The scene builder uses it for parameters, so a new
/// field of a style can never be missing from the key.
pub fn of_json<T: serde::Serialize>(tag: u64, v: &T) -> u128 {
    let mut h = Hasher::new(tag);
    match serde_json::to_vec(v) {
        Ok(bytes) => h.bytes(&bytes),
        Err(_) => h.word(u64::MAX),
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn small_changes_give_different_hashes() {
        let mut seen = HashSet::new();
        let base = vec![0u8; 300];
        let h = |d: &[u8]| {
            let mut h = Hasher::new(1);
            h.bytes(d);
            h.finish()
        };
        assert!(seen.insert(h(&base)));
        for i in 0..300 {
            for bit in 0..8 {
                let mut d = base.clone();
                d[i] ^= 1 << bit;
                assert!(seen.insert(h(&d)), "byte {i} bit {bit}");
            }
        }
        for n in 0..300 {
            assert!(seen.insert(h(&base[..n])), "length {n}");
        }
    }

    #[test]
    fn the_order_of_words_matters() {
        let h = |v: &[u64]| {
            let mut h = Hasher::new(9);
            v.iter().for_each(|w| h.word(*w));
            h.finish()
        };
        assert_ne!(h(&[1, 2, 3, 4, 5]), h(&[5, 2, 3, 4, 1]));
        assert_ne!(h(&[0]), h(&[0, 0]));
        assert_ne!(Hasher::new(1).finish(), Hasher::new(2).finish());
    }
}
