//! Random numbers that depend only on a position and a seed.

/// A 32-bit hash of two numbers and a seed.
pub fn hash(a: u32, b: u32, seed: u32) -> u32 {
    let mut h = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77).rotate_left(13) ^ seed.wrapping_mul(0xC2B2_AE3D);
    // The final steps of a common integer hash. Each input bit changes about half the output.
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^ (h >> 16)
}

/// A number from 0 (included) to 1 (not included).
pub fn hash01(a: u32, b: u32, seed: u32) -> f32 {
    (hash(a, b, seed) >> 8) as f32 / 16_777_216.0
}

/// A random sequence with a fixed seed.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u32 {
        // SplitMix64: a counter and a hash, so each seed is good, also zero.
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 32) as u32
    }

    pub fn unit(&mut self) -> f32 {
        (self.next() >> 8) as f32 / 16_777_216.0
    }

    /// A whole number from `lo` to `hi`, both included.
    pub fn range(&mut self, lo: i32, hi: i32) -> i32 {
        let n = (hi as i64 - lo as i64 + 1).max(1) as u64;
        (lo as i64 + ((self.next() as u64 * n) >> 32) as i64) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_numbers_fill_the_range_evenly() {
        let mut bins = [0u32; 16];
        for i in 0..64_000 {
            bins[(hash01(i % 253, i / 253, 3) * 16.0) as usize] += 1;
        }
        assert!(bins.iter().all(|b| (3700..4300).contains(b)), "{bins:?}");
        let mut r = Rng::new(0);
        let v: Vec<i32> = (0..10_000).map(|_| r.range(-3, 4)).collect();
        assert!(v.iter().all(|x| (-3..=4).contains(x)));
        assert!((-3..=4).all(|n| (1000..1500).contains(&v.iter().filter(|x| **x == n).count())));
    }
}
