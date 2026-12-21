//! Float pixels, the sRGB transfer curve, and exact rounding to 8 and 16 bits.

use std::sync::{Arc, LazyLock};

use rayon::prelude::*;

use super::DeepBuffer;
use crate::rt_core::color::{BitDepth, Rgba8};
use crate::rt_core::raster::Surface;

/// The relation between the numbers of a document and light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    /// The values follow the sRGB curve. 8-bit and 16-bit documents use this form.
    Encoded,
    /// The values are proportional to light. 32-bit documents use this form.
    Linear,
}

impl Transfer {
    pub fn of(depth: BitDepth) -> Self {
        match depth {
            BitDepth::U8 | BitDepth::U16 => Transfer::Encoded,
            BitDepth::F16 | BitDepth::F32 => Transfer::Linear,
        }
    }
}

/// True if the float pixels of a document with this depth are linear light.
pub fn is_linear(depth: BitDepth) -> bool {
    Transfer::of(depth) == Transfer::Linear
}

/// sRGB value to linear light. The curve continues below 0 and above 1, so a color outside
/// the range survives a round trip.
#[inline]
pub fn decode(v: f32) -> f32 {
    let a = v.abs();
    let l = if a <= 0.04045 { a / 12.92 } else { ((a + 0.055) / 1.055).powf(2.4) };
    if v < 0.0 { -l } else { l }
}

/// Linear light to sRGB value. The inverse of [`decode`].
#[inline]
pub fn encode(v: f32) -> f32 {
    let a = v.abs();
    let e = if a <= 0.003_130_8 { a * 12.92 } else { 1.055 * a.powf(1.0 / 2.4) - 0.055 };
    if v < 0.0 { -e } else { e }
}

/// Linear light for each 8-bit value.
pub static DECODE_8: LazyLock<[f32; 256]> = LazyLock::new(|| std::array::from_fn(|i| decode(i as f32 / 255.0)));

struct Encode8 {
    /// First guess for a linear value in 1/4096 steps.
    guess: Vec<u8>,
    /// `limit[b]` is the smallest linear value that rounds to `b`.
    limit: [f32; 257],
}

static ENCODE_8: LazyLock<Encode8> = LazyLock::new(|| {
    let mut limit = [f32::INFINITY; 257];
    limit[0] = f32::NEG_INFINITY;
    for (b, l) in limit.iter_mut().enumerate().take(256).skip(1) {
        *l = decode((b as f32 - 0.5) / 255.0);
    }
    let guess = (0..4096)
        .map(|i| {
            let v = i as f32 / 4096.0;
            (0..256).rev().find(|&b| v >= limit[b]).unwrap_or(0) as u8
        })
        .collect();
    Encode8 { guess, limit }
});

/// Rounds a value in 0..1 to 8 bits. NaN gives 0.
#[inline]
pub fn round8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Rounds a value in 0..1 to 16 bits. NaN gives 0.
#[inline]
pub fn round16(v: f32) -> u16 {
    (v.clamp(0.0, 1.0) as f64 * 65535.0 + 0.5) as u16
}

/// Linear light to an 8-bit sRGB value: `round8(encode(v))` without the power function.
#[inline]
pub fn linear_to_8(v: f32) -> u8 {
    linear_to_8_with(&ENCODE_8, v)
}

#[inline]
fn linear_to_8_with(t: &Encode8, v: f32) -> u8 {
    if v >= 1.0 {
        return 255;
    }
    // This test also catches NaN.
    if !(v > 0.0) {
        return 0;
    }
    let mut b = t.guess[(v * 4096.0) as usize] as usize;
    while v >= t.limit[b + 1] {
        b += 1;
    }
    b as u8
}

/// The value of the document for one 8-bit channel.
#[inline]
pub fn from8(v: u8, transfer: Transfer) -> f32 {
    match transfer {
        Transfer::Encoded => v as f32 / 255.0,
        Transfer::Linear => DECODE_8[v as usize],
    }
}

/// Replaces a value that is not finite. Files can contain NaN and infinity, and one such
/// value would spread through each filter.
#[inline]
pub fn finite(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else if v == f32::INFINITY {
        65504.0
    } else if v == f32::NEG_INFINITY {
        -65504.0
    } else {
        0.0
    }
}

/// Puts a value on the grid of the bit depth. 32-bit values only become finite.
#[inline]
pub fn quantize(v: f32, depth: BitDepth) -> f32 {
    match depth {
        BitDepth::U8 => round8(v) as f32 / 255.0,
        BitDepth::U16 => round16(v) as f32 / 65535.0,
        BitDepth::F16 | BitDepth::F32 => finite(v),
    }
}

/// Number of pixel rows for one parallel task: small enough for even work, large enough to
/// keep the overhead low.
pub fn rows_per_task(w: usize) -> usize {
    (65_536 / w.max(1)).clamp(1, 256)
}

/// Float pixels with `n` interleaved channels. The last channel is straight alpha.
#[derive(Clone, Debug, PartialEq)]
pub struct Planes {
    pub w: usize,
    pub h: usize,
    pub n: usize,
    pub data: Vec<f32>,
}

impl Planes {
    pub fn new(w: usize, h: usize, n: usize) -> Self {
        Self { w, h, n, data: vec![0.0; w * h * n] }
    }

    #[inline]
    pub fn pixel(&self, x: usize, y: usize) -> &[f32] {
        let i = (y * self.w + x) * self.n;
        &self.data[i..i + self.n]
    }

    pub fn row_len(&self) -> usize {
        self.w * self.n
    }

    /// Calls `f` with the row number and the values of each row, in parallel.
    pub fn for_rows(&mut self, f: impl Fn(usize, &mut [f32]) + Sync) {
        let len = self.row_len().max(1);
        self.data.par_chunks_mut(len).with_min_len(rows_per_task(self.w)).enumerate().for_each(|(y, row)| f(y, row));
    }

    /// Multiplies the color channels by alpha. Filters mix colors in this form, so a
    /// transparent pixel does not change the color of its neighbors.
    pub fn premultiply(&mut self) {
        let n = self.n;
        self.for_rows(|_, row| {
            for p in row.chunks_exact_mut(n) {
                let a = p[n - 1];
                if a != 1.0 {
                    p[..n - 1].iter_mut().for_each(|c| *c *= a);
                }
            }
        });
    }

    /// The inverse of [`Planes::premultiply`]. A pixel without alpha becomes 0.
    pub fn unpremultiply(&mut self) {
        let n = self.n;
        self.for_rows(|_, row| {
            for p in row.chunks_exact_mut(n) {
                let a = p[n - 1];
                if a <= 1e-9 {
                    p.fill(0.0);
                } else if a != 1.0 {
                    p[..n - 1].iter_mut().for_each(|c| *c /= a);
                }
            }
        });
    }

    /// True when each pixel is opaque.
    pub fn is_opaque(&self) -> bool {
        self.data.par_chunks(self.row_len().max(1)).all(|r| r.iter().skip(self.n - 1).step_by(self.n).all(|&a| a == 1.0))
    }
}

impl From<DeepBuffer> for Planes {
    fn from(b: DeepBuffer) -> Self {
        let data = Arc::try_unwrap(b.rgba).unwrap_or_else(|shared| shared.as_ref().clone());
        Self { w: b.w as usize, h: b.h as usize, n: 4, data }
    }
}

impl DeepBuffer {
    /// Makes a buffer. The function fails when the length does not match the size.
    pub fn new(w: u32, h: u32, rgba: Vec<f32>) -> Result<Self, String> {
        let b = Self { w, h, rgba: Arc::new(rgba) };
        b.check()?;
        Ok(b)
    }

    pub(super) fn check(&self) -> Result<(), String> {
        let limit = crate::rt_core::geom::MAX_DIM;
        if self.w == 0 || self.h == 0 || self.w > limit || self.h > limit {
            return Err(format!("The size {}x{} is not valid. Each side can have 1 to {limit} pixels.", self.w, self.h));
        }
        if self.rgba.len() != self.w as usize * self.h as usize * 4 {
            return Err(format!(
                "The buffer has {} values, but {}x{} pixels need {}",
                self.rgba.len(),
                self.w,
                self.h,
                self.w as usize * self.h as usize * 4
            ));
        }
        Ok(())
    }

    /// The exact values of an 8-bit image in the transfer curve of a document.
    pub fn from_surface_as(s: &Surface, transfer: Transfer) -> Self {
        let table: [f32; 256] = std::array::from_fn(|i| from8(i as u8, transfer));
        let alpha: [f32; 256] = std::array::from_fn(|i| i as f32 / 255.0);
        let mut rgba = vec![0.0f32; s.data.len()];
        let len = (s.w as usize * 4).max(4);
        rgba.par_chunks_mut(len).with_min_len(rows_per_task(s.w as usize)).zip(s.data.par_chunks(len)).for_each(|(out, src)| {
            for (o, p) in out.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                o[0] = table[p[0] as usize];
                o[1] = table[p[1] as usize];
                o[2] = table[p[2] as usize];
                o[3] = alpha[p[3] as usize];
            }
        });
        Self { w: s.w, h: s.h, rgba: Arc::new(rgba) }
    }

    /// The 8-bit image for the canvas.
    pub fn to_surface(&self, transfer: Transfer) -> Surface {
        let mut data = vec![0u8; self.rgba.len()];
        let len = (self.w as usize * 4).max(4);
        let table = &*ENCODE_8;
        data.par_chunks_mut(len).with_min_len(rows_per_task(self.w as usize)).zip(self.rgba.par_chunks(len)).for_each(|(out, src)| {
            for (o, p) in out.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                match transfer {
                    Transfer::Encoded => {
                        o[0] = round8(p[0]);
                        o[1] = round8(p[1]);
                        o[2] = round8(p[2]);
                    }
                    Transfer::Linear => {
                        o[0] = linear_to_8_with(table, p[0]);
                        o[1] = linear_to_8_with(table, p[1]);
                        o[2] = linear_to_8_with(table, p[2]);
                    }
                }
                o[3] = round8(p[3]);
            }
        });
        surface(self.w, self.h, data)
    }

    /// The pixel at a position, or transparent black outside the buffer.
    pub fn get(&self, x: i64, y: i64) -> [f32; 4] {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 {
            return [0.0; 4];
        }
        let i = (y as usize * self.w as usize + x as usize) * 4;
        self.rgba.get(i..i + 4).map_or([0.0; 4], |p| [p[0], p[1], p[2], p[3]])
    }
}

/// Wraps 8-bit RGBA data. The caller makes sure that the length matches the size.
pub fn surface(w: u32, h: u32, data: Vec<u8>) -> Surface {
    let mut s = Surface::new(1, 1, Rgba8::transparent());
    s.w = w;
    s.h = h;
    s.data = data;
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_transfer_curve_is_exact_for_8_and_16_bits() {
        for i in 0..=255u8 {
            assert_eq!(linear_to_8(DECODE_8[i as usize]), i);
            assert_eq!(linear_to_8(from8(i, Transfer::Linear)), round8(from8(i, Transfer::Encoded)));
        }
        for i in 0..=65535u16 {
            let v = i as f32 / 65535.0;
            assert_eq!(round16(v), i);
            assert_eq!(round16(encode(decode(v))), i, "16-bit value {i} changes in a round trip through linear light");
        }
        // Known values of IEC 61966-2-1.
        assert!((decode(0.5) - 0.214_041).abs() < 1e-5);
        assert!((encode(0.18) - 0.461_356).abs() < 1e-5);
        assert!((encode(decode(-0.4)) + 0.4).abs() < 1e-6 && (encode(decode(3.0)) - 3.0).abs() < 1e-5);
    }

    #[test]
    fn the_fast_8_bit_encoder_rounds_like_the_formula() {
        for i in 0..200_000 {
            let v = i as f32 / 190_000.0;
            let (fast, exact) = (linear_to_8(v), encode(v) as f64 * 255.0);
            // Both functions round. They can differ only for a value in the middle of two levels.
            assert!((fast as f64 - exact.min(255.0)).abs() < 0.5001, "{v}: {fast} {exact}");
        }
        assert_eq!([f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, 9.0].map(linear_to_8), [0, 255, 0, 0, 255]);
        assert_eq!([f32::NAN, f32::INFINITY, -1.0].map(round8), [0, 255, 0]);
        assert_eq!([f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 2.5].map(finite), [0.0, 65504.0, -65504.0, 2.5]);
    }

    #[test]
    fn a_surface_survives_the_round_trip_in_both_curves() {
        let mut s = Surface::blank(37, 11);
        for (i, v) in s.data.iter_mut().enumerate() {
            *v = (i * 31 % 256) as u8;
        }
        for t in [Transfer::Encoded, Transfer::Linear] {
            assert_eq!(DeepBuffer::from_surface_as(&s, t).to_surface(t).data, s.data);
        }
        assert!(DeepBuffer::new(4, 4, vec![0.0; 63]).is_err());
        assert!(DeepBuffer::new(0, 4, Vec::new()).is_err());
        assert!(DeepBuffer::new(20_000, 1, vec![0.0; 80_000]).is_err());
    }

    #[test]
    fn premultiplied_pixels_return_to_straight_alpha() {
        let mut p = Planes { w: 2, h: 1, n: 4, data: vec![0.8, 0.4, 0.2, 0.5, 0.9, 0.9, 0.9, 0.0] };
        p.premultiply();
        assert_eq!(&p.data[..4], &[0.4, 0.2, 0.1, 0.5]);
        p.unpremultiply();
        assert_eq!(p.data, vec![0.8, 0.4, 0.2, 0.5, 0.0, 0.0, 0.0, 0.0]);
        assert!(!p.is_opaque());
    }
}
