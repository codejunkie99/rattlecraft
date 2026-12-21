//! A fast 64-bit hash for content keys. It finds changes. It gives no protection against a
//! person who builds a collision on purpose.

use rayon::prelude::*;

use crate::rt_core::raster::Surface;

const K1: u64 = 0x9E37_79B9_7F4A_7C15;
const K2: u64 = 0xC2B2_AE3D_27D4_EB4F;
/// Blocks of this size run in parallel. The size is fixed, so the hash does not depend on the
/// number of threads.
const BLOCK: usize = 1 << 20;

/// Collects values into one key.
#[derive(Clone, Copy, Debug)]
pub struct Key(u64);

impl Key {
    pub fn new(seed: u64) -> Self {
        Self(mix(seed ^ K2))
    }

    pub fn word(self, v: u64) -> Self {
        Self(mix(self.0.rotate_left(23) ^ v))
    }

    pub fn number(self, v: f64) -> Self {
        // Both zeros are the same number.
        self.word(if v == 0.0 { 0 } else { v.to_bits() })
    }

    pub fn bytes(self, data: &[u8]) -> Self {
        let blocks: Vec<u64> = if data.len() > BLOCK {
            data.par_chunks(BLOCK).map(block).collect()
        } else {
            vec![block(data)]
        };
        blocks.into_iter().fold(self.word(data.len() as u64), Key::word)
    }

    pub fn text(self, s: &str) -> Self {
        self.bytes(s.as_bytes())
    }

    pub fn finish(self) -> u64 {
        self.0
    }
}

fn mix(h: u64) -> u64 {
    let h = (h ^ (h >> 32)).wrapping_mul(K1);
    let h = (h ^ (h >> 29)).wrapping_mul(K2);
    h ^ (h >> 32)
}

fn load(b: &[u8]) -> u64 {
    let mut w = [0u8; 8];
    let n = b.len().min(8);
    w[..n].copy_from_slice(&b[..n]);
    u64::from_le_bytes(w)
}

fn block(data: &[u8]) -> u64 {
    let mut lanes = [K1, K2, K1 ^ K2, !K1];
    let mut wide = data.chunks_exact(32);
    for b in &mut wide {
        for (lane, w) in lanes.iter_mut().zip(b.chunks_exact(8)) {
            *lane = (*lane ^ load(w)).wrapping_mul(K2).rotate_left(31);
        }
    }
    let mut h = lanes.into_iter().fold(data.len() as u64, |h, l| mix(h ^ l));
    for w in wide.remainder().chunks(8) {
        h = mix(h ^ load(w)).rotate_left(7);
    }
    mix(h)
}

/// The key of a surface: its size and its pixels.
pub fn surface_key(s: &Surface) -> u64 {
    Key::new(1).word(s.w as u64).word(s.h as u64).bytes(&s.data).finish()
}

/// A name in the form of a UUID (version 8) for the content of `data` and a counter.
pub fn content_uuid(data: u64, counter: u64) -> String {
    let a = Key::new(11).word(data).word(counter).finish();
    let b = Key::new(13).word(counter).word(data).finish();
    format!(
        "{:08x}-{:04x}-8{:03x}-{:04x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xFFFF,
        a & 0xFFF,
        ((b >> 48) & 0x3FFF) | 0x8000,
        b & 0xFFFF_FFFF_FFFF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_changed_byte_changes_the_key() {
        let mut data: Vec<u8> = (0..100u8).collect();
        let key = |d: &[u8]| Key::new(0).bytes(d).finish();
        let first = key(&data);
        for i in 0..data.len() {
            data[i] ^= 1;
            assert_ne!(key(&data), first, "byte {i}");
            data[i] ^= 1;
        }
        assert_eq!(key(&data), first);
        assert_ne!(key(&data[..99]), first);
        assert_ne!(key(&[0; 8]), key(&[0; 9]));
    }

    #[test]
    fn large_data_gives_the_same_key_on_one_thread() {
        let data: Vec<u8> = (0..3 * BLOCK + 17).map(|i| (i * 31 % 251) as u8).collect();
        let one = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        let a = one.install(|| Key::new(3).bytes(&data).finish());
        assert_eq!(a, Key::new(3).bytes(&data).finish());
    }

    #[test]
    fn a_uuid_has_the_correct_form() {
        let id = content_uuid(77, 1);
        assert_eq!(id.len(), 36);
        let parts: Vec<&str> = id.split('-').collect();
        assert_eq!(parts.iter().map(|p| p.len()).collect::<Vec<_>>(), [8, 4, 4, 4, 12]);
        assert!(parts[2].starts_with('8') && "89ab".contains(&parts[3][..1]), "{id}");
        assert_ne!(id, content_uuid(77, 2));
        assert_ne!(id, content_uuid(78, 1));
    }
}
