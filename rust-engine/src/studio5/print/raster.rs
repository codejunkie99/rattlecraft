//! Images for output files: document pixels in the color space of the output.
//!
//! A [`Raster`] makes its bytes on demand, so a poster with many pages needs no copy of the
//! image for each page, and a halftone screen needs no memory for the complete plate.

use std::ops::Range;
use std::sync::{Arc, LazyLock};

use rayon::prelude::*;

use super::super::deep::DeepBuffer;
use super::icc;
use super::shape::PxRect;
use crate::rt_core::raster::Surface;

/// An ink and its color in cyan, magenta, yellow and black, from 0 to 1.
#[derive(Clone, Debug, PartialEq)]
pub struct Ink {
    pub name: String,
    pub cmyk: [f64; 4],
}

impl Ink {
    pub fn new(name: &str, cmyk: [f64; 4]) -> Self {
        Self { name: name.into(), cmyk }
    }

    /// The four process inks in the order of the channels.
    pub fn process() -> [Ink; 4] {
        [
            Ink::new("Cyan", [1.0, 0.0, 0.0, 0.0]),
            Ink::new("Magenta", [0.0, 1.0, 0.0, 0.0]),
            Ink::new("Yellow", [0.0, 0.0, 1.0, 0.0]),
            Ink::new("Black", [0.0, 0.0, 0.0, 1.0]),
        ]
    }
}

/// The color space of an image or of the vector shapes.
#[derive(Clone, Debug, PartialEq)]
pub enum Space {
    /// 0 is black. A printer uses only its black ink.
    Gray,
    /// RGB without a profile.
    Rgb,
    /// RGB with an ICC profile.
    Icc(Arc<Vec<u8>>),
    /// 0 is no ink.
    Cmyk,
    /// Cyan, magenta, yellow, black and these spot inks. 0 is no ink.
    Inks(Vec<Ink>),
}

impl Space {
    pub fn channels(&self) -> usize {
        match self {
            Space::Gray => 1,
            Space::Rgb | Space::Icc(_) => 3,
            Space::Cmyk => 4,
            Space::Inks(spots) => 4 + spots.len(),
        }
    }

    /// True when a larger value means more ink.
    pub fn is_ink(&self) -> bool {
        matches!(self, Space::Cmyk | Space::Inks(_))
    }
}

/// Gives the samples of a rectangle. Each row starts at a byte. Samples with 16 bits have the
/// high byte first.
pub type ReadPixels<'a> = Box<dyn Fn(PxRect) -> Vec<u8> + Send + Sync + 'a>;

pub struct Raster<'a> {
    pub w: u32,
    pub h: u32,
    /// Bits for each sample: 1, 8 or 16.
    pub bits: u8,
    pub space: Space,
    pub read: ReadPixels<'a>,
    /// Opacity with the same number of bits. `None` means that all pixels are opaque.
    pub alpha: Option<ReadPixels<'a>>,
}

impl<'a> Raster<'a> {
    /// Bytes in one row of `w` pixels.
    pub fn row_bytes(&self, w: u32) -> usize {
        (w as usize * self.space.channels() * self.bits as usize).div_ceil(8)
    }

    /// 8-bit pixels of a surface as gray or RGB. `paper` is the color behind transparent
    /// pixels. Without it, the image keeps its opacity.
    pub fn from_surface(s: &'a Surface, space: Space, paper: Option<[u8; 3]>) -> Self {
        let gray = space == Space::Gray;
        let read = move |r: PxRect| {
            let mut out = Vec::with_capacity(r.w as usize * r.h as usize * if gray { 1 } else { 3 });
            for y in r.y..r.y + r.h {
                for p in surface_row(s, y, r.x..r.x + r.w).chunks_exact(4) {
                    let c = match paper {
                        Some(under) => over8(p, under),
                        None => [p[0], p[1], p[2]],
                    };
                    if gray {
                        out.push(luminance8(c));
                    } else {
                        out.extend_from_slice(&c);
                    }
                }
            }
            out
        };
        let opaque = paper.is_some() || s.data.par_chunks(4 << 16).all(|c| c.iter().skip(3).step_by(4).all(|a| *a == 255));
        let alpha: Option<ReadPixels> = (!opaque).then(|| -> ReadPixels { Box::new(move |r| alpha8(s, r)) });
        Raster { w: s.w, h: s.h, bits: 8, space, read: Box::new(read), alpha }
    }

    /// 16-bit pixels as gray or RGB. `linear` means that the values are linear light.
    pub fn from_deep(d: &'a DeepBuffer, linear: bool, space: Space, paper: Option<[u8; 3]>) -> Self {
        let gray = space == Space::Gray;
        let paper = paper.map(|p| p.map(|v| v as f32 / 255.0));
        let encode = move |v: f32| {
            let v = v.clamp(0.0, 1.0);
            if linear { icc::to_encoded(v as f64) as f32 } else { v }
        };
        let read = move |r: PxRect| {
            let mut out = Vec::with_capacity(r.w as usize * r.h as usize * if gray { 2 } else { 6 });
            for y in r.y..r.y + r.h {
                for p in deep_row(d, y, r.x..r.x + r.w).chunks_exact(4) {
                    let mut c = [encode(p[0]), encode(p[1]), encode(p[2])];
                    if let Some(under) = paper {
                        let a = p[3].clamp(0.0, 1.0);
                        c = std::array::from_fn(|i| c[i] * a + under[i] * (1.0 - a));
                    }
                    if gray {
                        out.extend_from_slice(&sample16(luminance(c)));
                    } else {
                        c.iter().for_each(|v| out.extend_from_slice(&sample16(*v)));
                    }
                }
            }
            out
        };
        let opaque = paper.is_some() || d.rgba.par_chunks(4 << 16).all(|c| c.iter().skip(3).step_by(4).all(|a| *a >= 1.0));
        let alpha: Option<ReadPixels> = (!opaque).then(|| -> ReadPixels {
            Box::new(move |r| {
                let rows = (r.y..r.y + r.h).flat_map(|y| deep_row(d, y, r.x..r.x + r.w).chunks_exact(4));
                rows.flat_map(|p| sample16(p[3])).collect()
            })
        });
        Raster { w: d.w, h: d.h, bits: 16, space, read: Box::new(read), alpha }
    }

    /// Pixels with one byte for each ink. `data` has `w` x `h` x `channels` bytes.
    pub fn from_inks(w: u32, h: u32, space: Space, data: &'a [u8]) -> Self {
        let n = space.channels();
        Raster { w, h, bits: 8, space, read: Box::new(move |r| cut(data, w, n, r)), alpha: None }
    }

    /// Adds the opacity of a surface with the same size.
    pub fn with_alpha_of(mut self, s: &'a Surface) -> Self {
        if (s.w, s.h) == (self.w, self.h) && self.bits == 8 && s.data.chunks_exact(4).any(|p| p[3] != 255) {
            self.alpha = Some(Box::new(move |r| alpha8(s, r)));
        }
        self
    }

    /// One channel of ink data as a printing plate: gray pixels where black is full ink.
    pub fn plate(w: u32, h: u32, channels: usize, channel: usize, data: &'a [u8]) -> Self {
        let read = move |r: PxRect| cut(data, w, channels, r).chunks_exact(channels).map(|p| 255 - p[channel]).collect();
        Raster { w, h, bits: 8, space: Space::Gray, read: Box::new(read), alpha: None }
    }
}

fn surface_row(s: &Surface, y: u32, x: Range<u32>) -> &[u8] {
    let start = y as usize * s.w as usize;
    s.data.get((start + x.start as usize) * 4..(start + x.end as usize) * 4).unwrap_or(&[])
}

fn deep_row(d: &DeepBuffer, y: u32, x: Range<u32>) -> &[f32] {
    let start = y as usize * d.w as usize;
    d.rgba.get((start + x.start as usize) * 4..(start + x.end as usize) * 4).unwrap_or(&[])
}

fn alpha8(s: &Surface, r: PxRect) -> Vec<u8> {
    (r.y..r.y + r.h).flat_map(|y| surface_row(s, y, r.x..r.x + r.w).iter().skip(3).step_by(4)).copied().collect()
}

/// The bytes of a rectangle in an image with `n` bytes for each pixel.
fn cut(data: &[u8], w: u32, n: usize, r: PxRect) -> Vec<u8> {
    let mut out = Vec::with_capacity(r.w as usize * r.h as usize * n);
    for y in r.y as usize..(r.y + r.h) as usize {
        let start = (y * w as usize + r.x as usize) * n;
        out.extend_from_slice(data.get(start..start + r.w as usize * n).unwrap_or(&[]));
    }
    out
}

/// Puts a pixel with opacity on a color.
pub fn over8(p: &[u8], under: [u8; 3]) -> [u8; 3] {
    let a = p[3] as u32;
    std::array::from_fn(|i| ((p[i] as u32 * a + under[i] as u32 * (255 - a) + 127) / 255) as u8)
}

fn sample16(v: f32) -> [u8; 2] {
    ((v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).to_be_bytes()
}

/// The gray value with the same luminance as an encoded sRGB color.
fn luminance(c: [f32; 3]) -> f32 {
    // A neutral color keeps its exact value.
    if c[0] == c[1] && c[1] == c[2] {
        return c[0];
    }
    let l = c.map(|v| icc::to_linear(v as f64));
    icc::to_encoded(0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]) as f32
}

pub fn luminance8(c: [u8; 3]) -> u8 {
    static LINEAR: LazyLock<[f64; 256]> = LazyLock::new(|| std::array::from_fn(|i| icc::to_linear(i as f64 / 255.0)));
    if c[0] == c[1] && c[1] == c[2] {
        return c[0];
    }
    let l = c.map(|v| LINEAR[v as usize]);
    (icc::to_encoded(0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]) * 255.0).round().clamp(0.0, 255.0) as u8
}

/// The source pixels under one target pixel, along one axis.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Span {
    pub first: u32,
    pub count: u32,
    /// Weight of the first, the middle and the last source pixels.
    pub head: f32,
    pub body: f32,
    pub tail: f32,
}

impl Span {
    /// The average from `a` to `b` in source pixels, limited to `lo..hi`.
    pub fn new(a: f64, b: f64, lo: u32, hi: u32) -> Self {
        let (a, b) = (a.min(b).max(lo as f64), a.max(b).min(hi as f64));
        // Without this, a rounding error adds a pixel with a weight near zero.
        if !(b - a > 1e-9) || hi <= lo {
            return Self::default();
        }
        let first = (a.floor() as u32).min(hi - 1);
        let last = ((b.ceil() as u32).max(first + 1) - 1).min(hi - 1);
        let inv = 1.0 / (b - a);
        let count = last - first + 1;
        if count == 1 {
            return Self { first, count, head: 1.0, body: 0.0, tail: 0.0 };
        }
        Self {
            first,
            count,
            head: ((first as f64 + 1.0 - a) * inv) as f32,
            body: inv as f32,
            tail: ((b - last as f64) * inv) as f32,
        }
    }

    fn weight(&self, i: u32) -> f32 {
        if i == 0 {
            self.head
        } else if i + 1 == self.count {
            self.tail
        } else {
            self.body
        }
    }
}

/// Divides `size` source pixels into `count` equal parts.
pub fn even_spans(size: u32, count: u32) -> Vec<Span> {
    let step = size as f64 / count.max(1) as f64;
    (0..count).map(|i| Span::new(i as f64 * step, (i + 1) as f64 * step, 0, size)).collect()
}

/// Averages the source area of each target pixel. `row(y)` gives RGBA values of one source
/// row through `get`. The result has premultiplied opacity.
fn average<'a, T: Copy + Sync + 'a>(row: &(dyn Fn(u32) -> &'a [T] + Sync), get: fn(T) -> f32, us: &[Span], vs: &[Span]) -> Vec<[f32; 4]> {
    let mut out = vec![[0f32; 4]; us.len() * vs.len()];
    if us.is_empty() {
        return out;
    }
    out.par_chunks_mut(us.len()).zip(vs).for_each(|(line, v)| {
        for i in 0..v.count {
            let wy = v.weight(i);
            let src = row(v.first + i);
            for (o, u) in line.iter_mut().zip(us) {
                for j in 0..u.count {
                    let at = (u.first + j) as usize * 4;
                    let Some(p) = src.get(at..at + 4) else { continue };
                    let a = get(p[3]);
                    let w = wy * u.weight(j);
                    let wa = w * a;
                    o[0] += get(p[0]) * wa;
                    o[1] += get(p[1]) * wa;
                    o[2] += get(p[2]) * wa;
                    o[3] += wa;
                }
            }
        }
    });
    out
}

/// Averages 8-bit pixels. The values are from 0 to 1, with premultiplied opacity.
pub fn average_surface(s: &Surface, us: &[Span], vs: &[Span]) -> Vec<[f32; 4]> {
    average(&|y| surface_row(s, y, 0..s.w), |v: u8| v as f32 * (1.0 / 255.0), us, vs)
}

/// Makes a surface smaller. Each new pixel is the average of the area that it covers.
pub fn shrink_surface(s: &Surface, w: u32, h: u32) -> Surface {
    let px = average_surface(s, &even_spans(s.w, w), &even_spans(s.h, h));
    let mut out = Surface::blank(w, h);
    out.data.par_chunks_mut(4).zip(px.par_iter()).for_each(|(o, p)| {
        if p[3] > 0.0 {
            for i in 0..3 {
                o[i] = (p[i] / p[3] * 255.0 + 0.5) as u8;
            }
        }
        o[3] = (p[3] * 255.0 + 0.5) as u8;
    });
    out
}

/// The same as [`shrink_surface`] for floating point pixels.
pub fn shrink_deep(d: &DeepBuffer, w: u32, h: u32) -> DeepBuffer {
    let px = average(&|y| deep_row(d, y, 0..d.w), |v: f32| if v.is_finite() { v } else { 0.0 }, &even_spans(d.w, w), &even_spans(d.h, h));
    let rgba = px.into_iter().flat_map(|p| if p[3] > 0.0 { [p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]] } else { [0.0; 4] });
    DeepBuffer { w, h, rgba: Arc::new(rgba.collect()) }
}

/// The pixels of a rectangle that lies inside the surface.
pub fn crop_surface(s: &Surface, r: PxRect) -> Surface {
    let mut out = Surface::blank(r.w, r.h);
    out.data = cut(&s.data, s.w, 4, r);
    out.data.resize(r.w as usize * r.h as usize * 4, 0);
    out
}

pub fn crop_deep(d: &DeepBuffer, r: PxRect) -> DeepBuffer {
    let rgba = (r.y..r.y + r.h).flat_map(|y| deep_row(d, y, r.x..r.x + r.w)).copied().collect();
    DeepBuffer { w: r.w, h: r.h, rgba: Arc::new(rgba) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn surface(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Surface {
        let mut s = Surface::blank(w, h);
        for y in 0..h {
            for x in 0..w {
                let c = f(x, y);
                s.set_pixel(x, y, Rgba8::new(c[0], c[1], c[2], c[3]));
            }
        }
        s
    }

    #[test]
    fn transparent_pixels_show_the_paper_or_keep_their_opacity() {
        let s = surface(2, 1, |x, _| [200, 100, 0, if x == 0 { 255 } else { 51 }]);
        let all = PxRect::new(0, 0, 2, 1);
        let flat = Raster::from_surface(&s, Space::Rgb, Some([255; 3]));
        // 200 x 0.2 + 255 x 0.8 = 244.
        assert_eq!((flat.read)(all), [200, 100, 0, 244, 224, 204]);
        assert!(flat.alpha.is_none());
        let soft = Raster::from_surface(&s, Space::Rgb, None);
        assert_eq!((soft.read)(all), [200, 100, 0, 200, 100, 0]);
        assert_eq!(soft.alpha.unwrap()(all), [255, 51]);
        let opaque = surface(3, 2, |_, _| [1, 2, 3, 255]);
        assert!(Raster::from_surface(&opaque, Space::Rgb, None).alpha.is_none());
    }

    #[test]
    fn a_rectangle_reads_only_its_pixels() {
        let s = surface(5, 4, |x, y| [x as u8, y as u8, 7, 255]);
        let r = Raster::from_surface(&s, Space::Rgb, None);
        assert_eq!((r.read)(PxRect::new(3, 2, 2, 2)), [3, 2, 7, 4, 2, 7, 3, 3, 7, 4, 3, 7]);
        assert_eq!(r.row_bytes(2), 6);
        let inks: Vec<u8> = (0..5 * 4 * 5).map(|v| v as u8).collect();
        let spots = Space::Inks(vec![Ink::new("Gold", [0.0, 0.2, 0.6, 0.2])]);
        let r = Raster::from_inks(5, 4, spots, &inks);
        assert_eq!((r.read)(PxRect::new(4, 1, 1, 1)), [45, 46, 47, 48, 49]);
        let plate = Raster::plate(5, 4, 5, 2, &inks);
        assert_eq!((plate.read)(PxRect::new(4, 1, 1, 1)), [255 - 47]);
    }

    #[test]
    fn gray_uses_the_luminance() {
        for v in 0..=255 {
            assert_eq!(luminance8([v; 3]), v);
        }
        // Pure green has 71.52 percent of the luminance of white.
        assert_eq!(luminance8([0, 255, 0]), 220);
        assert_eq!(luminance8([255, 0, 0]), 127);
        assert_eq!(luminance8([0, 0, 255]), 76);
    }

    #[test]
    fn deep_pixels_keep_16_bits() {
        let v = [0.5f32, 1.0 / 65535.0, 2.0, 1.0, f32::NAN, -1.0, 0.25, 0.5];
        let d = DeepBuffer { w: 2, h: 1, rgba: Arc::new(v.to_vec()) };
        let all = PxRect::new(0, 0, 2, 1);
        let r = Raster::from_deep(&d, false, Space::Rgb, None);
        let words = |b: Vec<u8>| -> Vec<u16> { b.chunks(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect() };
        assert_eq!(words((r.read)(all)), [32768, 1, 65535, 0, 0, 16384]);
        assert_eq!(words(r.alpha.unwrap()(all)), [65535, 32768]);
        let on_white = Raster::from_deep(&d, false, Space::Rgb, Some([255; 3]));
        assert_eq!(words((on_white.read)(all))[5], 40959);
        // Linear light gets the sRGB curve: 0.5 becomes 0.7354.
        let linear = Raster::from_deep(&d, true, Space::Rgb, None);
        assert_eq!(words((linear.read)(all))[0], 48192);
    }

    #[test]
    fn spans_have_a_total_weight_of_one() {
        for (size, count) in [(10, 3), (7, 7), (3, 10), (1000, 1), (1, 5)] {
            let spans = even_spans(size, count);
            let mut covered = 0.0;
            for s in &spans {
                let sum: f32 = (0..s.count).map(|i| s.weight(i)).sum();
                assert!((sum - 1.0).abs() < 1e-5, "{size} {count} {s:?}");
                assert!(s.count > 0 && s.first + s.count <= size);
                covered += size as f64 / count as f64;
            }
            assert!((covered - size as f64).abs() < 1e-9);
        }
        assert_eq!(Span::new(3.0, 3.0, 0, 9).count, 0);
        assert_eq!(Span::new(20.0, 30.0, 0, 9).count, 0);
        assert_eq!(Span::new(f64::NAN, 3.0, 0, 9).count, 0);
    }

    #[test]
    fn a_smaller_image_keeps_the_average_and_the_color_of_the_edges() {
        let s = surface(4, 4, |x, y| [(x * 40) as u8, (y * 40) as u8, 100, 255]);
        let small = shrink_surface(&s, 2, 2);
        assert_eq!(small.data[0..4], [20, 20, 100, 255]);
        assert_eq!(small.data[12..16], [100, 100, 100, 255]);
        // A transparent black pixel does not make the visible color darker.
        let edge = surface(2, 1, |x, _| if x == 0 { [250, 10, 30, 255] } else { [0, 0, 0, 0] });
        assert_eq!(shrink_surface(&edge, 1, 1).data, [250, 10, 30, 128]);
        let d = DeepBuffer::from_surface(&edge);
        let small = shrink_deep(&d, 1, 1);
        assert!((small.rgba[0] - 250.0 / 255.0).abs() < 1e-6 && (small.rgba[3] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_crop_has_the_pixels_of_the_rectangle() {
        let s = surface(6, 5, |x, y| [x as u8, y as u8, 0, 255]);
        let c = crop_surface(&s, PxRect::new(2, 1, 3, 2));
        assert_eq!((c.w, c.h, c.data.len()), (3, 2, 24));
        assert_eq!(c.get_pixel(0, 0), Rgba8::new(2, 1, 0, 255));
        assert_eq!(c.get_pixel(2, 1), Rgba8::new(4, 2, 0, 255));
        let d = crop_deep(&DeepBuffer::from_surface(&s), PxRect::new(5, 4, 1, 1));
        assert_eq!(d.rgba.len(), 4);
        assert!((d.rgba[0] * 255.0 - 5.0).abs() < 1e-4);
    }
}
