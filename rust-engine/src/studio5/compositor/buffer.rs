//! Planar tile buffers, rectangles and the conversion between 8-bit and float pixels.

use std::sync::LazyLock;

use super::math::{Dst, mn, mx};

/// The side of one tile in pixels. The tiles and the content hashes use the same grid. The
/// grid starts at the origin of the document, so a region and the full document use the same
/// tiles.
pub const TILE: i32 = 128;

/// A rectangle in document coordinates. `x1` and `y1` are outside the rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Rect {
    pub const EMPTY: Rect = Rect { x0: 0, y0: 0, x1: 0, y1: 0 };

    pub fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub fn w(&self) -> usize {
        (self.x1 as i64 - self.x0 as i64).max(0) as usize
    }

    pub fn h(&self) -> usize {
        (self.y1 as i64 - self.y0 as i64).max(0) as usize
    }

    pub fn area(&self) -> usize {
        self.w() * self.h()
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        let r = Rect::new(self.x0.max(o.x0), self.y0.max(o.y0), self.x1.min(o.x1), self.y1.min(o.y1));
        if r.is_empty() { Rect::EMPTY } else { r }
    }

    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        Rect::new(self.x0.min(o.x0), self.y0.min(o.y0), self.x1.max(o.x1), self.y1.max(o.y1))
    }

    /// The coordinates stay far inside the range of `i32`: documents have at most 16384
    /// pixels on each side, and the scene builder limits all distances.
    pub fn expand(&self, m: i32) -> Rect {
        if self.is_empty() { Rect::EMPTY } else { Rect::new(self.x0 - m, self.y0 - m, self.x1 + m, self.y1 + m) }
    }

    pub fn shift(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x0 + dx, self.y0 + dy, self.x1 + dx, self.y1 + dy)
    }

    /// The tiles that touch the rectangle, in units of tiles.
    pub fn tiles(&self) -> Rect {
        if self.is_empty() {
            return Rect::EMPTY;
        }
        let up = |v: i32| (v - 1).div_euclid(TILE) + 1;
        Rect::new(self.x0.div_euclid(TILE), self.y0.div_euclid(TILE), up(self.x1), up(self.y1))
    }
}

/// The document rectangle of one tile.
pub fn tile_rect(tx: i32, ty: i32) -> Rect {
    Rect::new(tx * TILE, ty * TILE, (tx + 1) * TILE, (ty + 1) * TILE)
}

/// Premultiplied planar pixels of one rectangle.
#[derive(Clone, Debug, PartialEq)]
pub struct Buf {
    pub rect: Rect,
    pub r: Vec<f32>,
    pub g: Vec<f32>,
    pub b: Vec<f32>,
    pub a: Vec<f32>,
}

impl Buf {
    /// A transparent buffer.
    pub fn new(rect: Rect) -> Self {
        let n = rect.area();
        Self { rect, r: vec![0.0; n], g: vec![0.0; n], b: vec![0.0; n], a: vec![0.0; n] }
    }

    pub fn len(&self) -> usize {
        self.a.len()
    }

    pub fn dst(&mut self) -> Dst<'_> {
        Dst { r: &mut self.r, g: &mut self.g, b: &mut self.b, a: &mut self.a }
    }

    /// The part of row `y` between the columns `x0` and `x1`, all in document coordinates.
    pub fn row(&mut self, y: i32, x0: i32, x1: i32) -> Dst<'_> {
        let o = (y - self.rect.y0) as usize * self.rect.w();
        let s = o + (x0 - self.rect.x0) as usize..o + (x1 - self.rect.x0) as usize;
        Dst { r: &mut self.r[s.clone()], g: &mut self.g[s.clone()], b: &mut self.b[s.clone()], a: &mut self.a[s] }
    }

    /// Copies the pixels that both rectangles contain. The other pixels become transparent.
    pub fn crop(&self, rect: Rect) -> Buf {
        if rect == self.rect {
            return self.clone();
        }
        let mut out = Buf::new(rect);
        let common = rect.intersect(&self.rect);
        for y in common.y0..common.y1 {
            let s = (y - self.rect.y0) as usize * self.rect.w() + (common.x0 - self.rect.x0) as usize;
            let d = (y - rect.y0) as usize * rect.w() + (common.x0 - rect.x0) as usize;
            let n = common.w();
            out.r[d..d + n].copy_from_slice(&self.r[s..s + n]);
            out.g[d..d + n].copy_from_slice(&self.g[s..s + n]);
            out.b[d..d + n].copy_from_slice(&self.b[s..s + n]);
            out.a[d..d + n].copy_from_slice(&self.a[s..s + n]);
        }
        out
    }

    pub fn bytes(&self) -> usize {
        self.len() * 16
    }
}

/// Coverage values from 0 to 65535 for one rectangle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plane {
    pub rect: Rect,
    pub data: Vec<u16>,
}

impl Plane {
    pub fn new(rect: Rect) -> Self {
        Self { rect, data: vec![0; rect.area()] }
    }

    pub fn row(&self, y: i32) -> &[u16] {
        let w = self.rect.w();
        let o = (y - self.rect.y0) as usize * w;
        &self.data[o..o + w]
    }

    /// Copies a rectangle that is inside this plane.
    pub fn cut(&self, rect: Rect) -> Plane {
        let mut out = Vec::with_capacity(rect.area());
        let x = (rect.x0 - self.rect.x0) as usize;
        for y in rect.y0..rect.y1 {
            out.extend_from_slice(&self.row(y)[x..x + rect.w()]);
        }
        Plane { rect, data: out }
    }
}

pub const MAGIC: f32 = 8_388_608.0;

/// Rounds a value from 0 to 65535. The sum with 2^23 moves the whole number into the low
/// bits. Vector instructions do this faster than a conversion to an integer.
#[inline(always)]
pub fn round_bits(v: f32) -> u32 {
    (v + MAGIC).to_bits() & 0xFFFF
}

#[inline(always)]
pub fn unit_to_u16(v: f32) -> u16 {
    round_bits(mn(mx(v, 0.0), 1.0) * 65535.0) as u16
}

#[inline(always)]
pub fn u16_to_unit(v: u16) -> f32 {
    v as i32 as f32 * (1.0 / 65535.0)
}

/// Splits 8-bit pixels into planar rows from 0 to 1.
pub fn load_u8(px: &[[u8; 4]], r: &mut [f32], g: &mut [f32], b: &mut [f32], a: &mut [f32]) {
    const K: f32 = 1.0 / 255.0;
    let n = px.len();
    let (r, g, b, a) = (&mut r[..n], &mut g[..n], &mut b[..n], &mut a[..n]);
    for i in 0..n {
        let p = u32::from_le_bytes(px[i]);
        r[i] = (p & 255) as i32 as f32 * K;
        g[i] = ((p >> 8) & 255) as i32 as f32 * K;
        b[i] = ((p >> 16) & 255) as i32 as f32 * K;
        a[i] = (p >> 24) as i32 as f32 * K;
    }
}

/// Converts one premultiplied row to straight 8-bit pixels.
pub fn store_u8(r: &[f32], g: &[f32], b: &[f32], a: &[f32], out: &mut [[u8; 4]]) {
    let n = out.len();
    let (r, g, b, a) = (&r[..n], &g[..n], &b[..n], &a[..n]);
    for i in 0..n {
        let al = mn(mx(a[i], 0.0), 1.0);
        let k = 255.0 / mx(al, 1e-20);
        let c = |v: f32| (mn(mx(v * k, 0.0), 255.0) + MAGIC).to_bits() & 255;
        let ai = (al * 255.0 + MAGIC).to_bits() & 255;
        let p = c(r[i]) | c(g[i]) << 8 | c(b[i]) << 16 | ai << 24;
        // A pixel with alpha 0 has no color.
        out[i] = (if ai == 0 { 0 } else { p }).to_le_bytes();
    }
}

/// The sRGB transfer curve from encoded values to linear light.
pub fn srgb_to_linear(v: f32) -> f32 {
    let a = v.abs();
    let l = if a <= 0.04045 { a / 12.92 } else { ((a + 0.055) / 1.055).powf(2.4) };
    l.copysign(v)
}

/// The sRGB transfer curve from linear light to encoded values.
pub fn linear_to_srgb(v: f32) -> f32 {
    let a = v.abs();
    let e = if a <= 0.003_130_8 { a * 12.92 } else { 1.055 * a.powf(1.0 / 2.4) - 0.055 };
    e.copysign(v)
}

/// Linear light for each 8-bit value.
pub static LINEAR_OF_U8: LazyLock<[f32; 256]> =
    LazyLock::new(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)));

/// The smallest linear value that rounds to each 8-bit value, and a first guess for 4096
/// steps of linear light. The pair gives the exact rounded value without a power function.
static U8_OF_LINEAR: LazyLock<([f32; 257], Vec<u8>)> = LazyLock::new(|| {
    let mut low = [f32::INFINITY; 257];
    for (i, v) in low.iter_mut().enumerate().take(256) {
        *v = if i == 0 { f32::NEG_INFINITY } else { srgb_to_linear((i as f32 - 0.5) / 255.0) };
    }
    let guess = (0..=4096)
        .map(|i| {
            let v = i as f32 / 4096.0;
            (low.partition_point(|t| *t <= v) - 1).min(255) as u8
        })
        .collect();
    (low, guess)
});

/// Encodes one linear value to 8 bits with the sRGB curve.
#[inline]
pub fn linear_to_u8(v: f32, table: &([f32; 257], Vec<u8>)) -> u8 {
    let v = mn(mx(v, 0.0), 1.0);
    let mut c = table.1[(v * 4096.0) as usize] as usize;
    while v >= table.0[c + 1] {
        c += 1;
    }
    c as u8
}

/// Converts one premultiplied row in linear light to straight 8-bit pixels.
pub fn store_u8_linear(r: &[f32], g: &[f32], b: &[f32], a: &[f32], out: &mut [[u8; 4]]) {
    let table = &*U8_OF_LINEAR;
    for (i, p) in out.iter_mut().enumerate() {
        let al = mn(mx(a[i], 0.0), 1.0);
        let ai = (al * 255.0 + 0.5) as u8;
        if ai == 0 {
            *p = [0; 4];
            continue;
        }
        let k = 1.0 / al;
        *p = [linear_to_u8(r[i] * k, table), linear_to_u8(g[i] * k, table), linear_to_u8(b[i] * k, table), ai];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eight_bit_values_survive_the_conversion() {
        for v in 0..=255u8 {
            for a in [1u8, 77, 128, 255] {
                let px = [[v, 255 - v, v / 2, a]];
                let (mut r, mut g, mut b, mut al) = ([0.0], [0.0], [0.0], [0.0]);
                load_u8(&px, &mut r, &mut g, &mut b, &mut al);
                r[0] *= al[0];
                g[0] *= al[0];
                b[0] *= al[0];
                let mut out = [[0u8; 4]];
                store_u8(&r, &g, &b, &al, &mut out);
                assert_eq!(out, px);
            }
        }
    }

    #[test]
    fn the_srgb_curve_is_exact_for_8_bit_values() {
        let table = &*U8_OF_LINEAR;
        for v in 0..=255u8 {
            assert_eq!(linear_to_u8(LINEAR_OF_U8[v as usize], table), v);
        }
        // The table gives the same result as the power function.
        for i in 0..=100_000 {
            let v = i as f32 / 100_000.0;
            let exact = (linear_to_srgb(v) * 255.0).round() as i32;
            assert!((linear_to_u8(v, table) as i32 - exact).abs() <= 0 || near_half(v), "{v}");
        }
        assert_eq!(linear_to_u8(7.5, table), 255);
        assert_eq!(linear_to_u8(-1.0, table), 0);
    }

    fn near_half(v: f32) -> bool {
        ((linear_to_srgb(v) * 255.0).fract() - 0.5).abs() < 1e-3
    }

    #[test]
    fn rectangles_cover_the_tiles_that_they_touch() {
        assert_eq!(Rect::new(0, 0, 128, 128).tiles(), Rect::new(0, 0, 1, 1));
        assert_eq!(Rect::new(-1, 127, 129, 129).tiles(), Rect::new(-1, 0, 2, 2));
        assert_eq!(Rect::EMPTY.tiles(), Rect::EMPTY);
        assert_eq!(Rect::new(5, 5, 3, 9).area(), 0);
    }
}
