//! Image sampling for the warps.
//!
//! The filter is bicubic (Catmull-Rom) and works with premultiplied colors, so the color of a
//! transparent pixel cannot leak into the result. Where a warp makes the image smaller, one
//! output pixel covers several source pixels. The sampler then takes the mean of several
//! samples inside this area. A source position in the center of a pixel copies the pixel
//! without a change, so an identity warp gives identical data.

use crate::rt_core::color::PixelFormat;
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::deep::DeepBuffer;

use super::geom::IRect;

/// The largest width and height of a layer.
pub const MAX_SIDE: u32 = crate::rt_core::geom::MAX_DIM;

/// The value of a sample outside the source image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    /// Transparent, or 0 for a mask. The filter makes the edge of the image smooth.
    Transparent,
    /// The nearest pixel of the edge. Use it when the geometry gives the edge of the image.
    Clamp,
}

/// Pixels with a position in the document.
#[derive(Clone, Debug)]
pub struct Image<P> {
    pub rect: IRect,
    pub px: Vec<P>,
}

impl<P: Copy + Default> Image<P> {
    pub fn new(rect: IRect) -> Self {
        Self { rect, px: vec![P::default(); rect.area() as usize] }
    }

    pub fn get(&self, x: i32, y: i32) -> P {
        if self.rect.contains(x, y) {
            let (i, j) = ((x - self.rect.x0) as usize, (y - self.rect.y0) as usize);
            self.px[j * self.rect.w() as usize + i]
        } else {
            P::default()
        }
    }

    /// The part of the image inside `rect`. Pixels outside the image get the default value.
    pub fn crop(&self, rect: IRect) -> Image<P> {
        let mut out = Image::new(rect);
        let both = rect.intersect(&self.rect);
        let n = both.w() as usize;
        for y in both.y0..both.y1 {
            let a = (y - self.rect.y0) as usize * self.rect.w() as usize + (both.x0 - self.rect.x0) as usize;
            let b = (y - rect.y0) as usize * rect.w() as usize + (both.x0 - rect.x0) as usize;
            out.px[b..b + n].copy_from_slice(&self.px[a..a + n]);
        }
        out
    }
}

impl Image<[u8; 4]> {
    /// Converts the image to a surface. The caller must keep each side between 1 and
    /// [`MAX_SIDE`] pixels.
    pub fn into_surface(self) -> Surface {
        let (w, h) = (self.rect.w(), self.rect.h());
        debug_assert!((1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h));
        Surface { w, h, fmt: PixelFormat::rgba8(), data: self.px.into_flattened() }
    }
}

impl Image<[f32; 4]> {
    pub fn into_deep(self) -> DeepBuffer {
        DeepBuffer { w: self.rect.w(), h: self.rect.h(), rgba: std::sync::Arc::new(self.px.into_flattened()) }
    }
}

/// An image that a warp reads.
pub trait Texture: Sync {
    type Px: Copy + Default + PartialEq + Send + Sync;

    /// The document position of the first pixel.
    fn origin(&self) -> (i32, i32);

    /// The width and the height in pixels.
    fn size(&self) -> (i32, i32);

    /// One pixel without a change. The position is relative to the first pixel.
    fn exact(&self, x: i32, y: i32) -> Self::Px;

    /// A bicubic sample with premultiplied color. The position (0, 0) is the center of the
    /// first pixel. The alpha value is in the last channel, and 255 is opaque.
    fn cubic(&self, x: f32, y: f32) -> [f32; 4];

    /// Converts a premultiplied color to a pixel.
    fn encode(&self, v: [f32; 4]) -> Self::Px;
}

/// The weights of the Catmull-Rom filter for the four pixels around a position.
#[inline]
pub fn cubic_weights(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    ]
}

/// Runs the 4 x 4 filter. `load` converts one source pixel to a premultiplied color.
#[inline(always)]
fn filter_4x4<P: Copy>(
    px: &[P],
    w: i32,
    h: i32,
    edge: Edge,
    mut x: f32,
    mut y: f32,
    load: impl Fn(P) -> [f32; 4],
) -> [f32; 4] {
    // This test also rejects positions that are not a number.
    if !(x > -2.0 && y > -2.0 && x < w as f32 + 1.0 && y < h as f32 + 1.0) {
        if edge == Edge::Transparent || x.is_nan() || y.is_nan() {
            return [0.0; 4];
        }
        x = x.clamp(-1.0, w as f32);
        y = y.clamp(-1.0, h as f32);
    }
    let (fx, fy) = (x.floor(), y.floor());
    let (wx, wy) = (cubic_weights(x - fx), cubic_weights(y - fy));
    let (ix, iy) = (fx as i32 - 1, fy as i32 - 1);
    let mut acc = [0.0f32; 4];
    if ix >= 0 && iy >= 0 && ix + 4 <= w && iy + 4 <= h {
        for (r, wy) in wy.iter().enumerate() {
            let start = (iy as usize + r) * w as usize + ix as usize;
            if let Some(row) = px.get(start..).and_then(|s| s.first_chunk::<4>()) {
                let (a, b, c, d) = (load(row[0]), load(row[1]), load(row[2]), load(row[3]));
                for k in 0..4 {
                    acc[k] += wy * (wx[0] * a[k] + wx[1] * b[k] + wx[2] * c[k] + wx[3] * d[k]);
                }
            }
        }
        return acc;
    }
    for (r, wy) in wy.iter().enumerate() {
        let mut sy = iy + r as i32;
        if sy < 0 || sy >= h {
            if edge == Edge::Transparent {
                continue;
            }
            sy = sy.clamp(0, h - 1);
        }
        for (c, wx) in wx.iter().enumerate() {
            let mut sx = ix + c as i32;
            if sx < 0 || sx >= w {
                if edge == Edge::Transparent {
                    continue;
                }
                sx = sx.clamp(0, w - 1);
            }
            if let Some(p) = px.get(sy as usize * w as usize + sx as usize) {
                let v = load(*p);
                for k in 0..4 {
                    acc[k] += wy * wx * v[k];
                }
            }
        }
    }
    acc
}

#[inline]
fn exact_at<P: Copy + Default>(px: &[P], w: i32, h: i32, edge: Edge, x: i32, y: i32) -> P {
    if x >= 0 && y >= 0 && x < w && y < h {
        return px.get(y as usize * w as usize + x as usize).copied().unwrap_or_default();
    }
    if edge == Edge::Transparent || w == 0 || h == 0 {
        return P::default();
    }
    px.get(y.clamp(0, h - 1) as usize * w as usize + x.clamp(0, w - 1) as usize).copied().unwrap_or_default()
}

/// An RGBA image with 8 bits per channel and straight alpha.
pub struct Rgba8Texture<'a> {
    px: &'a [[u8; 4]],
    w: i32,
    h: i32,
    x0: i32,
    y0: i32,
    edge: Edge,
    /// True when all pixels are opaque. The filter then needs no multiplication with alpha.
    opaque: bool,
}

impl<'a> Rgba8Texture<'a> {
    pub fn new(s: &'a Surface, x0: i32, y0: i32, edge: Edge) -> Self {
        let px = s.data.as_chunks::<4>().0;
        Self { px, w: s.w as i32, h: s.h as i32, x0, y0, edge, opaque: px.iter().all(|p| p[3] == 255) }
    }
}

impl Texture for Rgba8Texture<'_> {
    type Px = [u8; 4];

    fn origin(&self) -> (i32, i32) {
        (self.x0, self.y0)
    }

    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    fn exact(&self, x: i32, y: i32) -> [u8; 4] {
        exact_at(self.px, self.w, self.h, self.edge, x, y)
    }

    #[inline]
    fn cubic(&self, x: f32, y: f32) -> [f32; 4] {
        if self.opaque {
            filter_4x4(self.px, self.w, self.h, self.edge, x, y, |p| [p[0] as f32, p[1] as f32, p[2] as f32, 255.0])
        } else {
            filter_4x4(self.px, self.w, self.h, self.edge, x, y, |p| {
                let a = p[3] as f32;
                let k = a * (1.0 / 255.0);
                [p[0] as f32 * k, p[1] as f32 * k, p[2] as f32 * k, a]
            })
        }
    }

    #[inline]
    fn encode(&self, v: [f32; 4]) -> [u8; 4] {
        if v[3] < 0.5 {
            return [0; 4];
        }
        // The filter can give an alpha value above 255 next to an edge. The division by the
        // same value keeps the color correct. The conversion to u8 saturates.
        let k = 255.0 / v[3];
        [(v[0] * k + 0.5) as u8, (v[1] * k + 0.5) as u8, (v[2] * k + 0.5) as u8, (v[3] + 0.5) as u8]
    }
}

/// An RGBA image with 32-bit floating point channels and straight alpha.
pub struct DeepTexture<'a> {
    px: &'a [[f32; 4]],
    w: i32,
    h: i32,
    x0: i32,
    y0: i32,
    edge: Edge,
    /// The range of the colors. The filter must not give values outside the range of the
    /// source, because a negative light value has no meaning.
    range: (f32, f32),
}

impl<'a> DeepTexture<'a> {
    pub fn new(b: &'a DeepBuffer, x0: i32, y0: i32, edge: Edge) -> Self {
        let px = b.rgba.as_chunks::<4>().0;
        let mut range = (0.0f32, 1.0f32);
        for c in px.iter().flat_map(|p| &p[..3]).filter(|c| c.is_finite()) {
            range = (range.0.min(*c), range.1.max(*c));
        }
        Self { px, w: b.w as i32, h: b.h as i32, x0, y0, edge, range }
    }
}

impl Texture for DeepTexture<'_> {
    type Px = [f32; 4];

    fn origin(&self) -> (i32, i32) {
        (self.x0, self.y0)
    }

    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    fn exact(&self, x: i32, y: i32) -> [f32; 4] {
        exact_at(self.px, self.w, self.h, self.edge, x, y)
    }

    fn cubic(&self, x: f32, y: f32) -> [f32; 4] {
        filter_4x4(self.px, self.w, self.h, self.edge, x, y, |p| {
            let clean = |c: f32| if c.is_finite() { c } else { 0.0 };
            let a = clean(p[3]).clamp(0.0, 1.0);
            [clean(p[0]) * a, clean(p[1]) * a, clean(p[2]) * a, a * 255.0]
        })
    }

    fn encode(&self, v: [f32; 4]) -> [f32; 4] {
        let a = v[3] * (1.0 / 255.0);
        if a < 1e-6 {
            return [0.0; 4];
        }
        let c = |x: f32| (x / a).clamp(self.range.0, self.range.1);
        // The sum of the filter weights has a rounding error. Opaque pixels stay opaque.
        [c(v[0]), c(v[1]), c(v[2]), if a > 1.0 - 1e-5 { 1.0 } else { a }]
    }
}

/// A selection or a layer mask. One output pixel has the value multiplied by the coverage,
/// and the coverage.
pub struct MaskTexture<'a> {
    px: &'a [u8],
    w: i32,
    h: i32,
    edge: Edge,
}

impl<'a> MaskTexture<'a> {
    /// The first pixel of a mask is the document position (0, 0).
    pub fn new(m: &'a Mask8, edge: Edge) -> Self {
        Self { px: &m.data, w: m.w as i32, h: m.h as i32, edge }
    }
}

impl Texture for MaskTexture<'_> {
    type Px = [u8; 2];

    fn origin(&self) -> (i32, i32) {
        (0, 0)
    }

    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    fn exact(&self, x: i32, y: i32) -> [u8; 2] {
        [exact_at(self.px, self.w, self.h, self.edge, x, y), 255]
    }

    fn cubic(&self, x: f32, y: f32) -> [f32; 4] {
        let v = filter_4x4(self.px, self.w, self.h, self.edge, x, y, |p| [p as f32, 0.0, 0.0, 0.0]);
        [v[0].clamp(0.0, 255.0), 0.0, 0.0, 255.0]
    }

    fn encode(&self, v: [f32; 4]) -> [u8; 2] {
        [(v[0] + 0.5) as u8, (v[3] + 0.5) as u8]
    }
}

/// The most samples for one output pixel.
const MAX_SAMPLES: usize = 256;
/// The number of points and the generator of the lattice for larger areas.
const LATTICE: (usize, usize) = (233, 144);
/// A squared step length above this value starts the mean of several samples.
const COMPRESSION: f32 = 1.05 * 1.05;
/// A position nearer than this distance to the center of a pixel copies the pixel.
const SNAP: f32 = 1.0 / 2048.0;

/// The premultiplied color of one output pixel.
///
/// `p` is the source position for the center of the output pixel, relative to the center of
/// the first source pixel. `jx` and `jy` are the changes of the source position for one
/// output pixel to the right and for one output pixel down.
#[inline]
pub fn color<T: Texture>(t: &T, p: [f32; 2], jx: [f32; 2], jy: [f32; 2]) -> [f32; 4] {
    let (lx, ly) = (jx[0] * jx[0] + jx[1] * jx[1], jy[0] * jy[0] + jy[1] * jy[1]);
    if lx <= COMPRESSION && ly <= COMPRESSION {
        return t.cubic(p[0], p[1]);
    }
    mean_color(t, p, jx, jy, lx, ly)
}

fn mean_color<T: Texture>(t: &T, p: [f32; 2], jx: [f32; 2], jy: [f32; 2], lx: f32, ly: f32) -> [f32; 4] {
    if !(lx.is_finite() && ly.is_finite()) {
        return t.cubic(p[0], p[1]);
    }
    let n = [lx.sqrt().ceil().clamp(1.0, 4096.0) as usize, ly.sqrt().ceil().clamp(1.0, 4096.0) as usize];
    // One sample already covers one source pixel. The rest of the area grows from zero, so
    // the sharpness has no visible step where the number of samples changes.
    let spread = |l: f32| if l > 1.0 { (1.0 - 1.0 / l).sqrt() } else { 0.0 };
    let (kx, ky) = (spread(lx), spread(ly));
    let mut acc = [0.0f32; 4];
    let mut add = |u: f32, v: f32| {
        let (u, v) = ((u - 0.5) * kx, (v - 0.5) * ky);
        let c = t.cubic(p[0] + u * jx[0] + v * jy[0], p[1] + u * jx[1] + v * jy[1]);
        for k in 0..4 {
            acc[k] += c[k];
        }
    };
    let count = if n[0] * n[1] <= MAX_SAMPLES {
        for j in 0..n[1] {
            for i in 0..n[0] {
                add((i as f32 + 0.5) / n[0] as f32, (j as f32 + 0.5) / n[1] as f32);
            }
        }
        n[0] * n[1]
    } else {
        // A regular grid with fewer samples than pixels makes false patterns from fine
        // lines. The points of a Fibonacci lattice all have different rows and columns.
        for i in 0..LATTICE.0 {
            add((i as f32 + 0.5) / LATTICE.0 as f32, ((i * LATTICE.1 % LATTICE.0) as f32 + 0.5) / LATTICE.0 as f32);
        }
        LATTICE.0
    };
    let k = 1.0 / count as f32;
    acc.map(|v| v * k)
}

/// One output pixel with full coverage.
#[inline]
pub fn pixel<T: Texture>(t: &T, p: [f32; 2], jx: [f32; 2], jy: [f32; 2]) -> T::Px {
    let (lx, ly) = (jx[0] * jx[0] + jx[1] * jx[1], jy[0] * jy[0] + jy[1] * jy[1]);
    if lx <= COMPRESSION && ly <= COMPRESSION {
        let (rx, ry) = (p[0].round(), p[1].round());
        if (p[0] - rx).abs() < SNAP && (p[1] - ry).abs() < SNAP {
            // The conversion from f32 to i32 saturates.
            return t.exact(rx as i32, ry as i32);
        }
        return t.encode(t.cubic(p[0], p[1]));
    }
    t.encode(mean_color(t, p, jx, jy, lx, ly))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    const X: [f32; 2] = [1.0, 0.0];
    const Y: [f32; 2] = [0.0, 1.0];

    fn ramp(w: u32, h: u32) -> Surface {
        let mut s = Surface::blank(w, h);
        for y in 0..h {
            for x in 0..w {
                s.set_pixel(x, y, Rgba8::new((x * 7 + y) as u8, (y * 9) as u8, (x * y) as u8, 255 - (x % 5) as u8 * 40));
            }
        }
        s
    }

    #[test]
    fn a_position_in_the_center_of_a_pixel_copies_the_pixel() {
        let s = ramp(17, 11);
        let t = Rgba8Texture::new(&s, 0, 0, Edge::Transparent);
        for y in 0..11 {
            for x in 0..17 {
                let p = pixel(&t, [x as f32, y as f32], X, Y);
                assert_eq!(p, <[u8; 4]>::from(s.get_pixel(x, y).channels_for_test()));
            }
        }
        assert_eq!(pixel(&t, [-1.0, 3.0], X, Y), [0; 4]);
        assert_eq!(pixel(&t, [17.0, 3.0], X, Y), [0; 4]);
    }

    trait Channels {
        fn channels_for_test(self) -> [u8; 4];
    }
    impl Channels for Rgba8 {
        fn channels_for_test(self) -> [u8; 4] {
            [self.r, self.g, self.b, self.a]
        }
    }

    #[test]
    fn the_filter_reproduces_linear_ramps_and_keeps_opaque_edges() {
        let mut s = Surface::blank(32, 8);
        for y in 0..8 {
            for x in 0..32 {
                s.set_pixel(x, y, Rgba8::new((x * 8) as u8, 100, 200, 255));
            }
        }
        let t = Rgba8Texture::new(&s, 0, 0, Edge::Transparent);
        assert_eq!(pixel(&t, [10.5, 3.0], X, Y), [84, 100, 200, 255]);
        assert_eq!(pixel(&t, [10.25, 3.75], X, Y), [82, 100, 200, 255]);
        // Between the first two pixels one tap is outside, and the result stays opaque.
        assert_eq!(pixel(&t, [0.5, 0.5], X, Y)[3], 255);
        // Half a pixel outside gives half the coverage and the color of the edge.
        let half = pixel(&t, [-0.5, 3.0], X, Y);
        assert!((120..=136).contains(&half[3]), "{half:?}");
        assert_eq!((half[1], half[2]), (100, 200));
    }

    #[test]
    fn the_color_of_transparent_pixels_does_not_leak() {
        let mut s = Surface::new(8, 8, Rgba8::new(255, 0, 0, 0));
        for y in 0..8 {
            for x in 0..4 {
                s.set_pixel(x, y, Rgba8::new(0, 0, 255, 255));
            }
        }
        let t = Rgba8Texture::new(&s, 0, 0, Edge::Transparent);
        for i in 0..40 {
            let p = pixel(&t, [i as f32 * 0.2 + 0.03, 4.0], X, Y);
            assert!(p[3] == 0 || (p[0] == 0 && p[2] == 255), "{p:?}");
        }
    }

    #[test]
    fn a_smaller_image_uses_the_mean_of_the_covered_pixels() {
        // Lines with the width of one pixel. One sample gives black or white, the mean gives gray.
        let mut s = Surface::blank(256, 256);
        for y in 0..256 {
            for x in 0..256 {
                let c = if x % 2 == 0 { 0 } else { 255 };
                s.set_pixel(x, y, Rgba8::new(c, c, c, 255));
            }
        }
        let t = Rgba8Texture::new(&s, 0, 0, Edge::Transparent);
        for k in [4.0f32, 7.3, 11.0, 30.0] {
            let p = pixel(&t, [120.3, 90.0], [k, 0.0], [0.0, k]);
            assert!((108..=147).contains(&p[0]), "step {k}: {p:?}");
        }
        assert_eq!(pixel(&t, [120.0, 90.0], X, Y)[0], 0);
    }

    #[test]
    fn invalid_positions_and_steps_give_no_panic() {
        let s = ramp(3, 2);
        for edge in [Edge::Transparent, Edge::Clamp] {
            let t = Rgba8Texture::new(&s, 0, 0, edge);
            let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, -1e30, 0.0];
            for a in bad {
                for b in bad {
                    let _ = pixel(&t, [a, b], X, Y);
                    let _ = pixel(&t, [a, 1.0], [b, a], Y);
                    let _ = pixel(&t, [1.0, 1.0], [a, b], [b, a]);
                }
            }
        }
        let t = Rgba8Texture::new(&s, 0, 0, Edge::Clamp);
        assert_eq!(pixel(&t, [500.25, 0.0], X, Y), pixel(&t, [2.0, 0.0], X, Y));
    }

    #[test]
    fn deep_pixels_keep_large_values_and_do_not_become_negative() {
        let mut v = vec![0.0f32; 16 * 4 * 4];
        for (i, p) in v.chunks_exact_mut(4).enumerate() {
            let bright = if i % 16 >= 8 { 40.0 } else { 0.0 };
            p.copy_from_slice(&[bright, 0.25, f32::NAN, 1.0]);
        }
        let b = DeepBuffer { w: 16, h: 4, rgba: std::sync::Arc::new(v) };
        let t = DeepTexture::new(&b, 0, 0, Edge::Clamp);
        for i in 0..64 {
            let p = pixel(&t, [i as f32 * 0.25 + 0.1, 1.5], X, Y);
            assert!(p[0] >= 0.0 && p[0] <= 40.0 && (p[1] - 0.25).abs() < 1e-5 && p[2] == 0.0 && p[3] == 1.0, "{p:?}");
        }
    }

    #[test]
    fn a_crop_keeps_positions() {
        let mut a: Image<[u8; 4]> = Image::new(IRect::new(-2, -1, 3, 4));
        for (i, p) in a.px.iter_mut().enumerate() {
            *p = [i as u8, 0, 0, 255];
        }
        let b = a.crop(IRect::new(0, 0, 6, 2));
        assert_eq!(b.get(0, 0), a.get(0, 0));
        assert_eq!(b.get(2, 1), a.get(2, 1));
        assert_eq!(b.get(4, 0), [0; 4]);
        assert!(a.crop(IRect::new(50, 50, 52, 52)).px.iter().all(|p| *p == [0; 4]));
    }
}
