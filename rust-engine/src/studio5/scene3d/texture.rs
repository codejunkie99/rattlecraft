//! Textures: storage, mip levels, filters, and the reference from a material to a texture.
//!
//! A texture keeps 8 bits for each channel, with straight alpha. The renderer decodes the
//! values with a table. Mip levels are averages of linear light for colors and of plain
//! numbers for data such as roughness. The first use of a texture computes its levels.

use std::io::Cursor;
use std::sync::{Arc, OnceLock};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::math::{Vec2, Vec3, Vec4, vec2, vec3, vec4};
use crate::rt_core::raster::Surface;
use crate::studio5::once::once;

pub const MAX_TEXTURE_SIDE: u32 = 16_384;
/// Limit for the memory of all textures in one scene.
pub const MAX_TEXTURE_BYTES: u64 = 2 << 30;

pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

pub fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// An sRGB color with 8 bits as linear light.
pub fn color_from_srgb8(c: [u8; 3]) -> Vec3 {
    let t = srgb_table();
    vec3(t[c[0] as usize], t[c[1] as usize], t[c[2] as usize])
}

pub fn color_to_srgb8(c: Vec3) -> [u8; 3] {
    [c.x, c.y, c.z].map(|v| (linear_to_srgb(v.clamp(0.0, 1.0)) * 255.0).round() as u8)
}

fn srgb_table() -> &'static [f32; 256] {
    static T: OnceLock<[f32; 256]> = OnceLock::new();
    T.get_or_init(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)))
}

fn plain_table() -> &'static [f32; 256] {
    static T: OnceLock<[f32; 256]> = OnceLock::new();
    T.get_or_init(|| std::array::from_fn(|i| i as f32 / 255.0))
}

/// Converts linear light to sRGB values from 0 to 1 with a table of 4096 steps. The error is
/// below 1/50 of an 8-bit step.
#[derive(Clone, Copy)]
pub struct Encoder(&'static [f32; 4098]);

impl Encoder {
    pub fn get() -> Encoder {
        static T: OnceLock<Box<[f32; 4098]>> = OnceLock::new();
        Encoder(T.get_or_init(|| Box::new(std::array::from_fn(|i| linear_to_srgb((i as f32 / 4096.0).min(1.0))))))
    }

    #[inline(always)]
    pub fn encode(&self, v: f32) -> f32 {
        // The order of the two comparisons turns NaN into 0.
        let x = if v > 0.0 { if v < 1.0 { v * 4096.0 } else { 4096.0 } } else { 0.0 };
        let i = x as usize & 0x1fff;
        let i = i.min(4096);
        let (a, b) = (self.0[i], self.0[i + 1]);
        a + (b - a) * (x - i as f32)
    }

    #[inline(always)]
    pub fn encode8(&self, v: f32) -> u8 {
        (self.encode(v) * 255.0 + 0.5) as u8
    }
}

/// The original bytes of an image file. An export writes them again without a new compression.
#[derive(Debug, PartialEq, Eq)]
pub struct EncodedImage {
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// One mip level.
#[derive(Clone, Debug)]
pub struct Level {
    pub w: u32,
    pub h: u32,
    pub data: Arc<Vec<u8>>,
}

#[derive(Debug)]
pub struct Texture {
    pub name: String,
    /// The image with the full size, RGBA with straight alpha.
    base: Level,
    pub source: Option<Arc<EncodedImage>>,
    /// Levels for colors and for data.
    levels: [OnceLock<Vec<Level>>; 2],
    transparent: OnceLock<bool>,
}

impl Clone for Texture {
    fn clone(&self) -> Self {
        Texture {
            name: self.name.clone(),
            base: self.base.clone(),
            source: self.source.clone(),
            levels: self.levels.clone(),
            transparent: self.transparent.clone(),
        }
    }
}

impl Texture {
    pub fn new(name: impl Into<String>, w: u32, h: u32, data: Vec<u8>) -> Result<Texture, String> {
        Self::shared(name, w, h, Arc::new(data))
    }

    pub fn shared(name: impl Into<String>, w: u32, h: u32, data: Arc<Vec<u8>>) -> Result<Texture, String> {
        if w == 0 || h == 0 || w > MAX_TEXTURE_SIDE || h > MAX_TEXTURE_SIDE {
            return Err(format!("A texture must have 1 to {MAX_TEXTURE_SIDE} pixels on each side, not {w} x {h}"));
        }
        if data.len() as u64 != w as u64 * h as u64 * 4 {
            return Err("The texture data has a wrong length".into());
        }
        Ok(Texture { name: name.into(), base: Level { w, h, data }, source: None, levels: Default::default(), transparent: OnceLock::new() })
    }

    /// A texture with one color for all pixels.
    pub fn filled(name: impl Into<String>, w: u32, h: u32, color: [u8; 4]) -> Result<Texture, String> {
        if w == 0 || h == 0 || w > MAX_TEXTURE_SIDE || h > MAX_TEXTURE_SIDE {
            return Err(format!("A texture must have 1 to {MAX_TEXTURE_SIDE} pixels on each side, not {w} x {h}"));
        }
        Self::new(name, w, h, color.repeat(w as usize * h as usize))
    }

    pub fn from_surface(name: impl Into<String>, s: &Surface) -> Result<Texture, String> {
        Self::new(name, s.w, s.h, s.data.clone())
    }

    /// Decodes an image file. `name` helps with formats that have no signature, such as TGA.
    pub fn decode(name: &str, bytes: &[u8]) -> Result<Texture, String> {
        let img = decode_image(name, bytes)?;
        let img = img.to_rgba8();
        let (w, h) = img.dimensions();
        let mut t = Texture::new(name, w, h, img.into_raw())?;
        let mime = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
            "image/png"
        } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            "image/jpeg"
        } else {
            ""
        };
        if !mime.is_empty() {
            t.source = Some(Arc::new(EncodedImage { mime: mime.into(), bytes: bytes.to_vec() }));
        }
        Ok(t)
    }

    pub fn w(&self) -> u32 {
        self.base.w
    }

    pub fn h(&self) -> u32 {
        self.base.h
    }

    pub fn data(&self) -> &[u8] {
        &self.base.data
    }

    pub fn shared_data(&self) -> &Arc<Vec<u8>> {
        &self.base.data
    }

    pub fn memory(&self) -> u64 {
        self.base.data.len() as u64
    }

    pub fn to_surface(&self) -> Surface {
        let mut s = Surface::blank(self.base.w, self.base.h);
        s.data.copy_from_slice(&self.base.data);
        s
    }

    #[inline]
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * self.base.w as usize + x as usize) * 4;
        [self.base.data[i], self.base.data[i + 1], self.base.data[i + 2], self.base.data[i + 3]]
    }

    /// True if a pixel is not opaque.
    pub fn is_transparent(&self) -> bool {
        *once(&self.transparent, || self.base.data.par_chunks(1 << 16).any(|c| c.iter().skip(3).step_by(4).any(|&a| a != 255)))
    }

    pub fn levels(&self, color: bool) -> &[Level] {
        once(&self.levels[color as usize], || {
            let mut out = vec![self.base.clone()];
            while let Some(l) = out.last().filter(|l| l.w > 1 || l.h > 1) {
                let next = half(l, color);
                out.push(next);
            }
            out
        })
    }

    /// Changes a rectangle of the image in place, and the same part of the mip levels.
    /// `f` gets the image data and the row length in bytes.
    pub fn edit(&mut self, x0: u32, y0: u32, x1: u32, y1: u32, f: impl FnOnce(&mut [u8], usize)) {
        let (x1, y1) = (x1.min(self.base.w), y1.min(self.base.h));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        self.source = None;
        self.transparent = OnceLock::new();
        // The levels hold the same data. Take it out first, so that `make_mut` does not copy it.
        for l in &mut self.levels {
            if let Some(l) = l.get_mut() {
                l[0].data = Arc::new(Vec::new());
            }
        }
        let row = self.base.w as usize * 4;
        f(Arc::<Vec<u8>>::make_mut(&mut self.base.data), row);
        let base = &self.base;
        for (color, l) in self.levels.iter_mut().enumerate() {
            let Some(levels) = l.get_mut() else { continue };
            levels[0] = base.clone();
            let (mut r, mut k) = ([x0, y0, x1, y1], 1);
            while k < levels.len() {
                let (a, b) = levels.split_at_mut(k);
                let (src, dst) = (&a[k - 1], &mut b[0]);
                // The filter of an odd size reads up to three pixels.
                r = [
                    (r[0].saturating_sub(1) as u64 * dst.w as u64 / src.w as u64) as u32,
                    (r[1].saturating_sub(1) as u64 * dst.h as u64 / src.h as u64) as u32,
                    (((r[2] as u64 + 1) * dst.w as u64).div_ceil(src.w as u64) as u32).min(dst.w),
                    (((r[3] as u64 + 1) * dst.h as u64).div_ceil(src.h as u64) as u32).min(dst.h),
                ];
                let (w, h) = (dst.w, dst.h);
                half_rect(src, w, h, color == 1, r, Arc::<Vec<u8>>::make_mut(&mut dst.data));
                k += 1;
            }
        }
    }

    /// The levels that exist, for tests of [`Texture::edit`].
    #[cfg(test)]
    fn built(&self, color: bool) -> Option<&Vec<Level>> {
        self.levels[color as usize].get()
    }
}

/// Decodes an image with limits for the size and the memory.
pub fn decode_image(name: &str, bytes: &[u8]) -> Result<image::DynamicImage, String> {
    let fail = |e: &dyn std::fmt::Display| format!("Cannot decode the image {name}: {e}");
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| fail(&e))?;
    if reader.format().is_none() {
        let format = image::ImageFormat::from_path(name).map_err(|_| fail(&"unknown format"))?;
        reader.set_format(format);
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_TEXTURE_SIDE);
    limits.max_image_height = Some(MAX_TEXTURE_SIDE);
    limits.max_alloc = Some(MAX_TEXTURE_BYTES / 2);
    reader.limits(limits);
    reader.decode().map_err(|e| fail(&e))
}

/// Pixels of the larger level with their weights, for one pixel of the smaller level.
fn taps(i: u32, n: u32, src: u32) -> ([(u32, f32); 3], usize) {
    let mut out = [(0, 0.0); 3];
    if src == n {
        out[0] = (i, 1.0);
        return (out, 1);
    }
    if src == n * 2 {
        out[0] = (i * 2, 0.5);
        out[1] = (i * 2 + 1, 0.5);
        return (out, 2);
    }
    // An odd size: each pixel covers slightly more than two pixels.
    let scale = src as f64 / n as f64;
    let (a, b) = (i as f64 * scale, (i + 1) as f64 * scale);
    let mut k = 0;
    let mut x = a.floor();
    while x < b - 1e-9 && k < 3 {
        let w = (b.min(x + 1.0) - a.max(x)) / scale;
        out[k] = ((x as u32).min(src - 1), w as f32);
        k += 1;
        x += 1.0;
    }
    (out, k)
}

fn half(l: &Level, color: bool) -> Level {
    let (w, h) = ((l.w / 2).max(1), (l.h / 2).max(1));
    let mut data = vec![0u8; w as usize * h as usize * 4];
    half_rect(l, w, h, color, [0, 0, w, h], &mut data);
    Level { w, h, data: Arc::new(data) }
}

fn half_rect(src: &Level, w: u32, h: u32, color: bool, r: [u32; 4], out: &mut [u8]) {
    let table = if color { srgb_table() } else { plain_table() };
    let encoder = Encoder::get();
    let cols: Vec<_> = (r[0]..r[2]).map(|x| taps(x, w, src.w)).collect();
    let stride = w as usize * 4;
    let rows = r[1] as usize..r[3] as usize;
    out[rows.start * stride..rows.end * stride].par_chunks_mut(stride).with_min_len(8).enumerate().for_each(|(k, row)| {
        let (ty, ny) = taps(r[1] + k as u32, h, src.h);
        for (px, (tx, nx)) in row[r[0] as usize * 4..r[2] as usize * 4].chunks_exact_mut(4).zip(&cols) {
            let mut sum = [0.0f32; 4];
            for &(y, wy) in &ty[..ny] {
                for &(x, wx) in &tx[..*nx] {
                    let i = (y as usize * src.w as usize + x as usize) * 4;
                    let p = &src.data[i..i + 4];
                    let a = p[3] as f32 * wx * wy;
                    // Colors of transparent pixels do not count.
                    let k = if color { a } else { wx * wy };
                    sum[0] += table[p[0] as usize] * k;
                    sum[1] += table[p[1] as usize] * k;
                    sum[2] += table[p[2] as usize] * k;
                    sum[3] += a;
                }
            }
            if color {
                let k = if sum[3] > 0.0 { 1.0 / sum[3] } else { 0.0 };
                for c in 0..3 {
                    px[c] = encoder.encode8(sum[c] * k);
                }
            } else {
                for c in 0..3 {
                    px[c] = (sum[c] * 255.0 + 0.5) as u8;
                }
            }
            px[3] = (sum[3] + 0.5) as u8;
        }
    });
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Wrap {
    #[default]
    Repeat,
    Clamp,
    Mirror,
}

impl Wrap {
    pub const NAMES: &'static [&'static str] = &["repeat", "clamp", "mirror"];

    pub fn from_index(i: usize) -> Wrap {
        [Wrap::Repeat, Wrap::Clamp, Wrap::Mirror][i.min(2)]
    }

    pub fn index(self) -> usize {
        self as usize
    }

    /// Moves a coordinate to the image and returns the two neighbor pixels.
    #[inline(always)]
    fn pair(self, x: i32, n: i32) -> (usize, usize) {
        match self {
            Wrap::Repeat => {
                let a = if x < 0 { x + n } else { x };
                let b = if a + 1 >= n { 0 } else { a + 1 };
                (a as usize, b as usize)
            }
            Wrap::Clamp | Wrap::Mirror => (x.clamp(0, n - 1) as usize, (x + 1).clamp(0, n - 1) as usize),
        }
    }

    /// The coordinate for the repeated image, from 0 to 1. A coordinate that is not finite is
    /// the position 0, because it would give a color that is not finite.
    #[inline(always)]
    fn fold(self, u: f32) -> f32 {
        let u = if u.is_finite() { u } else { 0.0 };
        match self {
            Wrap::Repeat => u - floor(u),
            Wrap::Clamp => u.clamp(0.0, 1.0),
            Wrap::Mirror => {
                let t = u * 0.5;
                let t = (t - floor(t)) * 2.0;
                if t > 1.0 { 2.0 - t } else { t }
            }
        }
    }
}

/// `f32::floor` calls a library function without SSE 4.1. This version is faster. Values
/// outside the range of `i32` have no fraction.
#[inline(always)]
pub fn floor(x: f32) -> f32 {
    if x.abs() < 1e9 {
        let i = x as i32 as f32;
        if i > x { i - 1.0 } else { i }
    } else if x.is_finite() {
        x
    } else {
        0.0
    }
}

/// Reads filtered values from a texture. It borrows the levels, so it is fast to copy.
#[derive(Clone, Copy)]
pub struct Sampler<'a> {
    levels: &'a [Level],
    table: &'static [f32; 256],
    wrap: [Wrap; 2],
    nearest: bool,
    /// Interpolate colors with their alpha, so that transparent pixels do not change them.
    weighted: bool,
}

impl<'a> Sampler<'a> {
    pub fn new(t: &'a Texture, color: bool, wrap: [Wrap; 2], nearest: bool) -> Sampler<'a> {
        Sampler {
            levels: t.levels(color),
            table: if color { srgb_table() } else { plain_table() },
            wrap,
            nearest,
            weighted: color && t.is_transparent(),
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.levels[0].w, self.levels[0].h)
    }

    #[inline(always)]
    fn texel(&self, l: &Level, x: usize, y: usize) -> Vec4 {
        let i = (y * l.w as usize + x) * 4;
        let p = &l.data[i..i + 4];
        vec4(self.table[p[0] as usize], self.table[p[1] as usize], self.table[p[2] as usize], p[3] as f32 * (1.0 / 255.0))
    }

    #[inline(always)]
    fn bilinear(&self, l: &Level, uv: Vec2) -> Vec4 {
        let (w, h) = (l.w as i32, l.h as i32);
        let x = self.wrap[0].fold(uv.x) * w as f32;
        let y = self.wrap[1].fold(uv.y) * h as f32;
        if self.nearest {
            return self.texel(l, (x as i32).clamp(0, w - 1) as usize, (y as i32).clamp(0, h - 1) as usize);
        }
        let (x, y) = (x - 0.5, y - 0.5);
        let (fx, fy) = (floor(x), floor(y));
        let (tx, ty) = (x - fx, y - fy);
        let (x0, x1) = self.wrap[0].pair((fx as i32).min(w - 1), w);
        let (y0, y1) = self.wrap[1].pair((fy as i32).min(h - 1), h);
        let (a, b, c, d) = (self.texel(l, x0, y0), self.texel(l, x1, y0), self.texel(l, x0, y1), self.texel(l, x1, y1));
        if !self.weighted {
            return a.lerp(b, tx).lerp(c.lerp(d, tx), ty);
        }
        let k = [(a, (1.0 - tx) * (1.0 - ty)), (b, tx * (1.0 - ty)), (c, (1.0 - tx) * ty), (d, tx * ty)];
        let mut rgb = Vec3::ZERO;
        let mut alpha = 0.0;
        for (p, w) in k {
            rgb += p.xyz() * (p.w * w);
            alpha += p.w * w;
        }
        if alpha > 0.0 { (rgb / alpha).extend(alpha) } else { a.xyz().extend(0.0) }
    }

    /// The value at the full size, without mip levels.
    #[inline]
    pub fn sample0(&self, uv: Vec2) -> Vec4 {
        self.bilinear(&self.levels[0], uv)
    }

    #[inline]
    fn trilinear(&self, uv: Vec2, lod: f32) -> Vec4 {
        let top = self.levels.len() - 1;
        if lod <= 0.0 {
            return self.bilinear(&self.levels[0], uv);
        }
        let i = (lod as usize).min(top);
        let t = lod - i as f32;
        let a = self.bilinear(&self.levels[i], uv);
        if i == top || t < 0.03 {
            return a;
        }
        let b = self.bilinear(&self.levels[i + 1], uv);
        a.lerp(b, t.min(1.0))
    }

    /// The value for a pixel. `dx` and `dy` are the changes of `uv` to the next pixel. The
    /// filter takes up to `max_probes` samples along the longer direction.
    #[inline]
    pub fn sample(&self, uv: Vec2, dx: Vec2, dy: Vec2, max_probes: u32) -> Vec4 {
        let size = vec2(self.levels[0].w as f32, self.levels[0].h as f32);
        let (a, b) = (dx * size, dy * size);
        let (la, lb) = (a.length_squared(), b.length_squared());
        let (long, short, axis) = if la > lb { (la, lb, dx) } else { (lb, la, dy) };
        // This is also the path for magnified textures and for NaN.
        if !(long > 1.0) || !long.is_finite() || self.nearest {
            return self.bilinear(&self.levels[0], uv);
        }
        // log2 of the length is half of the log2 of its square.
        if max_probes <= 1 || long <= short * 1.7 {
            return self.trilinear(uv, 0.5 * fast_log2(long));
        }
        let ratio = (long / short.max(long * 1e-4)).sqrt();
        let n = ratio.min(max_probes as f32).ceil();
        let lod = 0.5 * fast_log2(long) - fast_log2(n);
        let mut sum = Vec4::ZERO;
        for k in 0..n as u32 {
            sum += self.trilinear(uv + axis * ((k as f32 + 0.5) / n - 0.5), lod);
        }
        sum / n
    }
}

/// Base 2 logarithm with an error below 0.01, for mip levels.
#[inline(always)]
pub fn fast_log2(x: f32) -> f32 {
    let bits = x.to_bits();
    let e = (bits >> 23) as i32 - 127;
    let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000);
    // A quadratic polynomial that is exact at both ends of the interval.
    e as f32 + (m - 1.0) * (1.685_14 - 0.342_57 * m)
}

/// Which number of a pixel a scalar map uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Channel {
    R,
    G,
    B,
    A,
    /// The luminance of the color, multiplied by alpha.
    #[default]
    Luminance,
}

impl Channel {
    pub const NAMES: &'static [&'static str] = &["r", "g", "b", "a", "luminance"];

    pub fn from_index(i: usize) -> Channel {
        [Channel::R, Channel::G, Channel::B, Channel::A, Channel::Luminance][i.min(4)]
    }

    #[inline(always)]
    pub fn of(self, v: Vec4) -> f32 {
        match self {
            Channel::R => v.x,
            Channel::G => v.y,
            Channel::B => v.z,
            Channel::A => v.w,
            Channel::Luminance => (v.x * 0.2126 + v.y * 0.7152 + v.z * 0.0722) * v.w,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MapSource {
    /// A texture of the scene.
    Texture(u32),
    /// A layer of the document, by its id.
    Layer(u32),
}

/// The use of an image by a material.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MapRef {
    pub source: MapSource,
    pub channel: Channel,
    /// 0 or 1.
    pub uv_set: u8,
    pub offset: Vec2,
    pub scale: Vec2,
    /// Counterclockwise rotation in radians, as in `KHR_texture_transform`.
    pub rotation: f32,
    pub wrap: [Wrap; 2],
    pub nearest: bool,
    pub invert: bool,
    /// Where the image is transparent, the color or the number of the material shows. If this
    /// is false, the image multiplies the material, and the alpha changes the opacity.
    pub over: bool,
}

impl Default for MapRef {
    fn default() -> Self {
        MapRef {
            source: MapSource::Texture(0),
            channel: Channel::Luminance,
            uv_set: 0,
            offset: Vec2::ZERO,
            scale: Vec2::ONE,
            rotation: 0.0,
            wrap: [Wrap::Repeat; 2],
            nearest: false,
            invert: false,
            over: false,
        }
    }
}

impl MapRef {
    pub fn texture(id: u32) -> MapRef {
        MapRef { source: MapSource::Texture(id), ..MapRef::default() }
    }

    pub fn with_channel(mut self, c: Channel) -> MapRef {
        self.channel = c;
        self
    }

    /// The transform as the matrix columns and the offset.
    pub fn transform(&self) -> UvTransform {
        let (s, c) = self.rotation.sin_cos();
        UvTransform { x: vec2(c * self.scale.x, -s * self.scale.x), y: vec2(s * self.scale.y, c * self.scale.y), o: self.offset }
    }

    pub fn is_valid(&self) -> bool {
        self.offset.is_finite() && self.scale.is_finite() && self.rotation.is_finite() && self.uv_set < 2
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UvTransform {
    pub x: Vec2,
    pub y: Vec2,
    pub o: Vec2,
}

impl UvTransform {
    pub const IDENTITY: UvTransform = UvTransform { x: vec2(1.0, 0.0), y: vec2(0.0, 1.0), o: Vec2::ZERO };

    #[inline(always)]
    pub fn point(&self, uv: Vec2) -> Vec2 {
        self.x * uv.x + self.y * uv.y + self.o
    }

    #[inline(always)]
    pub fn vector(&self, d: Vec2) -> Vec2 {
        self.x * d.x + self.y * d.y
    }

    pub fn inverse(&self) -> Option<UvTransform> {
        let det = self.x.cross(self.y);
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let (x, y) = (vec2(self.y.y, -self.x.y) / det, vec2(-self.y.x, self.x.x) / det);
        let o = x * self.o.x + y * self.o.y;
        Some(UvTransform { x, y, o: -o })
    }
}

/// A picture with linear light values above 1, for the environment.
#[derive(Clone, Debug)]
pub struct HdrImage {
    pub w: u32,
    pub h: u32,
    pub data: Arc<Vec<[f32; 3]>>,
}

impl HdrImage {
    pub fn decode(name: &str, bytes: &[u8]) -> Result<HdrImage, String> {
        use image::DynamicImage as D;
        let img = decode_image(name, bytes)?;
        let linear = matches!(img, D::ImageRgb32F(_) | D::ImageRgba32F(_));
        let rgb = img.into_rgb32f();
        let (w, h) = rgb.dimensions();
        let data = rgb
            .into_raw()
            .par_chunks_exact(3)
            .map(|p| {
                // An environment cannot be negative, and one bad value must not spread.
                [p[0], p[1], p[2]].map(|v| {
                    let v = if linear { v } else { srgb_to_linear(v) };
                    if v > 0.0 { v.min(1e6) } else { 0.0 }
                })
            })
            .collect();
        Ok(HdrImage { w, h, data: Arc::new(data) })
    }

    pub fn from_surface(s: &Surface) -> HdrImage {
        let t = srgb_table();
        let data = s
            .data
            .par_chunks_exact(4)
            .map(|p| {
                let a = p[3] as f32 / 255.0;
                [t[p[0] as usize] * a, t[p[1] as usize] * a, t[p[2] as usize] * a]
            })
            .collect();
        HdrImage { w: s.w, h: s.h, data: Arc::new(data) }
    }

    /// Makes the image smaller with an area average until it fits in `max_w`.
    pub fn reduced(mut self, max_w: u32) -> HdrImage {
        while self.w > max_w && self.w >= 2 && self.h >= 2 {
            let (w, h) = (self.w / 2, self.h / 2);
            let (cols, src) = ((0..w).map(|x| taps(x, w, self.w)).collect::<Vec<_>>(), &self);
            let data = (0..h)
                .into_par_iter()
                .flat_map_iter(|y| {
                    let (ty, ny) = taps(y, h, src.h);
                    cols.iter()
                        .map(move |(tx, nx)| {
                            let mut s = [0.0f32; 3];
                            for &(y, wy) in &ty[..ny] {
                                for &(x, wx) in &tx[..*nx] {
                                    let p = src.data[y as usize * src.w as usize + x as usize];
                                    (0..3).for_each(|c| s[c] += p[c] * wx * wy);
                                }
                            }
                            s
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            self = HdrImage { w, h, data: Arc::new(data) };
        }
        self
    }
}

/// A hash of bytes, to find equal images (FNV-1a over words of 8 bytes).
pub fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ bytes.len() as u64;
    let mut it = bytes.chunks_exact(8);
    for c in &mut it {
        let v = u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
        h = (h ^ v).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(23);
    }
    for &b in it.remainder() {
        h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h ^ (h >> 29)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker(w: u32, h: u32, cell: u32) -> Texture {
        let data = (0..w * h).flat_map(|i| if (i % w / cell + i / w / cell) % 2 == 0 { [255, 255, 255, 255] } else { [0, 0, 0, 255] }).collect();
        Texture::new("checker", w, h, data).unwrap()
    }

    #[test]
    fn the_table_encodes_with_a_small_error() {
        let e = Encoder::get();
        for i in 0..=20_000 {
            let v = (i as f32 / 20_000.0).powi(2);
            assert!((e.encode(v) - linear_to_srgb(v)).abs() < 1.0 / (255.0 * 50.0), "{v}");
        }
        for i in 0..=255u8 {
            assert_eq!(e.encode8(srgb_to_linear(i as f32 / 255.0)), i);
        }
        assert_eq!((e.encode8(f32::NAN), e.encode8(-1.0), e.encode8(9.0), e.encode8(f32::INFINITY)), (0, 0, 255, 255));
    }

    #[test]
    fn mip_levels_keep_the_mean_of_linear_light() {
        for (w, h) in [(64, 64), (37, 51), (5, 1), (1, 9), (100, 3)] {
            let t = checker(w, h, 1);
            let l = t.levels(true);
            assert_eq!((l[l.len() - 1].w, l[l.len() - 1].h), (1, 1));
            let mean = t.data().chunks(4).map(|p| (p[0] / 255) as f32).sum::<f32>() / (w * h) as f32;
            let got = srgb_to_linear(l[l.len() - 1].data[0] as f32 / 255.0);
            assert!((got - mean).abs() < 0.02, "{w}x{h}: {got} {mean}");
            let plain = t.levels(false);
            assert!((plain[plain.len() - 1].data[0] as f32 / 255.0 - mean).abs() < 0.02);
        }
    }

    #[test]
    fn transparent_pixels_do_not_change_the_color() {
        let mut data = Vec::new();
        for i in 0..16 {
            data.extend(if i % 2 == 0 { [200, 100, 50, 255] } else { [0, 0, 0, 0] });
        }
        let t = Texture::new("t", 4, 4, data).unwrap();
        assert!(t.is_transparent());
        assert_eq!(&t.levels(true)[1].data[..4], &[200, 100, 50, 128]);
        let s = Sampler::new(&t, true, [Wrap::Repeat; 2], false);
        let v = s.sample0(vec2(0.25, 0.5));
        assert!((v.x - srgb_to_linear(200.0 / 255.0)).abs() < 1e-4 && (v.w - 0.5).abs() < 0.01, "{v:?}");
    }

    #[test]
    fn an_edit_updates_the_same_values_as_a_new_texture() {
        for (w, h) in [(64u32, 48u32), (61, 35)] {
            let mut t = checker(w, h, 3);
            t.levels(true);
            t.levels(false);
            t.edit(11, 7, 30, 21, |d, row| {
                for y in 7..21usize {
                    d[y * row + 44..y * row + 120].fill(90);
                }
            });
            let fresh = Texture::new("f", w, h, t.data().to_vec()).unwrap();
            for color in [false, true] {
                let (a, b) = (t.built(color).unwrap(), fresh.levels(color));
                assert_eq!(a.len(), b.len());
                for (a, b) in a.iter().zip(b) {
                    assert_eq!((a.w, a.h), (b.w, b.h));
                    assert_eq!(a.data, b.data, "{} x {}", a.w, a.h);
                }
            }
        }
    }

    #[test]
    fn filters_use_pixel_centers_and_the_wrap_mode() {
        let t = Texture::new("t", 2, 1, vec![0, 0, 0, 255, 255, 255, 255, 255]).unwrap();
        let s = |w| Sampler::new(&t, false, [w; 2], false);
        assert_eq!(s(Wrap::Repeat).sample0(vec2(0.25, 0.5)).x, 0.0);
        assert_eq!(s(Wrap::Repeat).sample0(vec2(0.75, 0.5)).x, 1.0);
        assert!((s(Wrap::Repeat).sample0(vec2(0.5, 0.5)).x - 0.5).abs() < 1e-5);
        // At the border, `repeat` mixes with the other side and `clamp` does not.
        assert!((s(Wrap::Repeat).sample0(vec2(0.0, 0.5)).x - 0.5).abs() < 1e-5);
        assert_eq!(s(Wrap::Clamp).sample0(vec2(0.0, 0.5)).x, 0.0);
        assert_eq!(s(Wrap::Clamp).sample0(vec2(7.0, 0.5)).x, 1.0);
        assert_eq!(s(Wrap::Mirror).sample0(vec2(1.25, 0.5)).x, 1.0);
        assert!((s(Wrap::Repeat).sample0(vec2(-0.25, 3.5)).x - 1.0).abs() < 1e-5);
        for bad in [f32::NAN, f32::INFINITY, -f32::INFINITY, 1e30, -1e30] {
            for w in [Wrap::Repeat, Wrap::Clamp, Wrap::Mirror] {
                let v = s(w).sample(vec2(bad, bad), vec2(bad, 0.0), vec2(0.0, bad), 8);
                assert!(v.is_finite() && v.x >= 0.0 && v.x <= 1.0, "{bad} {w:?} {v:?}");
            }
        }
    }

    #[test]
    fn a_minified_texture_gives_its_mean() {
        let t = checker(256, 256, 1);
        let s = Sampler::new(&t, true, [Wrap::Repeat; 2], false);
        let v = s.sample(vec2(0.31, 0.77), vec2(0.1, 0.0), vec2(0.0, 0.1), 1);
        assert!((v.x - 0.5).abs() < 0.02, "{v:?}");
        // A long footprint along U keeps the detail along V.
        let stripes =
            Texture::new("s", 256, 256, (0..65536u32).flat_map(|i| [if i / 256 % 32 < 16 { 255 } else { 0 }; 3].into_iter().chain([255])).collect())
                .unwrap();
        let s = Sampler::new(&stripes, true, [Wrap::Repeat; 2], false);
        let along = |v: f32, probes| s.sample(vec2(0.5, v), vec2(16.0 / 256.0, 0.0), vec2(0.0, 1.0 / 256.0), probes).x;
        assert!(along(8.0 / 256.0, 16) > 0.97 && along(24.0 / 256.0, 16) < 0.03);
        // One probe uses a level where a pixel has 16 rows. The row 12 is not in the middle of such
        // a pixel, so it gets a part of the dark stripe.
        assert!(along(12.0 / 256.0, 16) > 0.97 && along(12.0 / 256.0, 1) < 0.9);
    }

    #[test]
    fn a_uv_transform_follows_the_gltf_extension() {
        let m = MapRef { offset: vec2(0.1, 0.2), scale: vec2(2.0, 3.0), rotation: std::f32::consts::FRAC_PI_2, ..MapRef::default() };
        let t = m.transform();
        let p = t.point(vec2(0.5, 0.25));
        assert!((p.x - (0.1 + 0.75)).abs() < 1e-6 && (p.y - (0.2 - 1.0)).abs() < 1e-6, "{p:?}");
        let back = t.inverse().unwrap().point(p);
        assert!((back - vec2(0.5, 0.25)).length() < 1e-6);
        assert!(MapRef { scale: vec2(0.0, 1.0), ..MapRef::default() }.transform().inverse().is_none());
    }

    #[test]
    fn the_fast_logarithm_is_near_the_exact_one() {
        for i in 1..5000 {
            let x = i as f32 * 0.37;
            assert!((fast_log2(x) - x.log2()).abs() < 0.01, "{x}");
        }
    }

    #[test]
    fn damaged_images_give_an_error() {
        let s = checker(8, 8, 2).to_surface();
        let mut png = Vec::new();
        image::write_buffer_with_format(&mut Cursor::new(&mut png), &s.data, 8, 8, image::ColorType::Rgba8, image::ImageFormat::Png).unwrap();
        assert_eq!(Texture::decode("a.png", &png).unwrap().data(), &s.data[..]);
        for n in 0..png.len() - 12 {
            let _ = Texture::decode("a.png", &png[..n]);
        }
        assert!(Texture::decode("a.png", b"").is_err());
        assert!(Texture::decode("a.bin", b"not an image").is_err());
        assert!(Texture::new("x", 0, 4, vec![]).is_err());
        assert!(Texture::new("x", 4, 4, vec![0; 63]).is_err());
        assert!(Texture::filled("x", u32::MAX, u32::MAX, [0; 4]).is_err());
    }
}
