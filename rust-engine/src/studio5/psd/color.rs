//! Colors and samples in the color modes of the file.
//!
//! Lab values use the D50 white point of ICC profiles. CMYK samples in a file are inverted:
//! 0 is full ink. 32-bit samples are linear light.

use std::sync::Arc;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::bytes::{Put, Reader};
use super::model::Mode;
use crate::rt_core::color::Cmyk8;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::color::transform::Transform;
use crate::studio5::color::{builtin, icc, profiles};
use crate::studio5::descriptor::{Descriptor, Item};

pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

pub fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// 0..1 to 0..255. Values that are not a number become 0.
pub fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

const D50: [f32; 3] = [0.9642, 1.0, 0.8249];

/// Lab with the D50 white point to encoded sRGB. The result can be outside of 0..1.
pub fn lab_to_srgb(lab: [f32; 3]) -> [f32; 3] {
    let fy = (lab[0] + 16.0) / 116.0;
    let f = [fy + lab[1] / 500.0, fy, fy - lab[2] / 200.0];
    let g = |t: f32| if t > 6.0 / 29.0 { t * t * t } else { (t - 4.0 / 29.0) * (108.0 / 841.0) };
    let (x, y, z) = (g(f[0]) * D50[0], g(f[1]) * D50[1], g(f[2]) * D50[2]);
    // XYZ (D50) to linear sRGB with the Bradford adaptation.
    [
        linear_to_srgb(3.133_856 * x - 1.616_867 * y - 0.490_615 * z),
        linear_to_srgb(-0.978_768 * x + 1.916_142 * y + 0.033_454 * z),
        linear_to_srgb(0.071_945 * x - 0.228_991 * y + 1.405_243 * z),
    ]
}

pub fn srgb_to_lab(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(srgb_to_linear);
    let x = 0.436_075 * r + 0.385_065 * g + 0.143_08 * b;
    let y = 0.222_504 * r + 0.716_879 * g + 0.060_617 * b;
    let z = 0.013_932 * r + 0.097_105 * g + 0.714_173 * b;
    let f = |t: f32| if t > 216.0 / 24389.0 { t.cbrt() } else { t * (841.0 / 108.0) + 4.0 / 29.0 };
    let (fx, fy, fz) = (f(x / D50[0]), f(y / D50[1]), f(z / D50[2]));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn hsb_to_rgb(h: f32, s: f32, b: f32) -> [f32; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let f = |n: f32| {
        let k = (n + h) % 6.0;
        b - b * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)]
}

fn cmyk_to_srgb(ink: [f32; 4]) -> [f32; 3] {
    [0, 1, 2].map(|i| (1.0 - ink[i]) * (1.0 - ink[3]))
}

/// A color with 10 bytes: the color space and 4 values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileColor {
    pub space: u16,
    pub values: [u16; 4],
}

impl FileColor {
    pub fn read(r: &mut Reader) -> Result<Self, String> {
        Ok(Self { space: r.u16()?, values: [r.u16()?, r.u16()?, r.u16()?, r.u16()?] })
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        Put::u16(out, self.space);
        for v in self.values {
            Put::u16(out, v);
        }
    }

    pub fn from_rgb(c: [u8; 3]) -> Self {
        Self { space: 0, values: [c[0] as u16 * 257, c[1] as u16 * 257, c[2] as u16 * 257, 0] }
    }

    /// `None` for a color space without a formula, for example a color book.
    pub fn to_rgb(&self) -> Option<[u8; 3]> {
        let v = self.values.map(|v| v as f32 / 65535.0);
        Some(
            match self.space {
                0 => [v[0], v[1], v[2]],
                1 => hsb_to_rgb(v[0], v[1], v[2]),
                2 => cmyk_to_srgb(v.map(|v| 1.0 - v)),
                7 => lab_to_srgb([self.values[0] as f32 / 100.0, self.values[1] as i16 as f32 / 100.0, self.values[2] as i16 as f32 / 100.0]),
                8 => [self.values[0] as f32 / 10000.0; 3],
                _ => return None,
            }
            .map(to_u8),
        )
    }
}

/// Reads a color object of a descriptor. A color from a color book has no values in some files.
/// Then the result is `None`.
pub fn from_descriptor(d: &Descriptor) -> Option<[u8; 3]> {
    let n = |k: &str| d.number(k).map(|v| v as f32).filter(|v| v.is_finite());
    let rgb = if let (Some(r), Some(g), Some(b)) = (n("Rd  "), n("Grn "), n("Bl  ")) {
        [r / 255.0, g / 255.0, b / 255.0]
    } else if let (Some(r), Some(g), Some(b)) = (n("redFloat"), n("greenFloat"), n("blueFloat")) {
        [r, g, b]
    } else if let (Some(h), Some(s), Some(b)) = (n("H   "), n("Strt"), n("Brgh")) {
        hsb_to_rgb(h / 360.0, s / 100.0, b / 100.0)
    } else if let (Some(c), Some(m), Some(y), Some(k)) = (n("Cyn "), n("Mgnt"), n("Ylw "), n("Blck")) {
        cmyk_to_srgb([c, m, y, k].map(|v| v / 100.0))
    } else if let (Some(l), Some(a), Some(b)) = (n("Lmnc"), n("A   "), n("B   ")) {
        lab_to_srgb([l, a, b])
    } else {
        [1.0 - n("Gry ")? / 100.0; 3]
    };
    Some(rgb.map(to_u8))
}

pub fn to_descriptor(c: [u8; 3]) -> Item {
    Item::Descriptor(
        Descriptor::new("RGBC")
            .with("Rd  ", Item::Double(c[0] as f64))
            .with("Grn ", Item::Double(c[1] as f64))
            .with("Bl  ", Item::Double(c[2] as f64)),
    )
}

/// The colors in the descriptors of a 32-bit file are samples of the document, so they are linear light.
/// The editor has encoded colors.
pub fn decode_colors(d: &mut Descriptor, depth: u16) {
    if depth == 32 {
        convert_colors(d, &linear_to_srgb);
    }
}

/// The opposite of [`decode_colors`].
pub fn encode_colors(d: &mut Descriptor, depth: u16) {
    if depth == 32 {
        convert_colors(d, &srgb_to_linear);
    }
}

fn convert_colors(d: &mut Descriptor, f: &dyn Fn(f32) -> f32) {
    for (key, item) in &mut d.items {
        match item {
            Item::Double(v) if ["Rd  ", "Grn ", "Bl  "].contains(&key.as_str()) && v.is_finite() => *v = f64::from(f(*v as f32 / 255.0)) * 255.0,
            Item::Descriptor(d) => convert_colors(d, f),
            Item::List(list) => list.iter_mut().for_each(|i| {
                if let Item::Descriptor(d) = i {
                    convert_colors(d, f);
                }
            }),
            _ => {}
        }
    }
}

/// The color of one channel of a multichannel file, or of a spot channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub color: [u8; 3],
    /// 0 to 100 percent.
    pub opacity: u16,
    /// 0: the color shows selected areas. 1: it shows masked areas. 2: spot channel.
    pub kind: u8,
}

/// The meaning of the samples in a file.
#[derive(Clone, Debug, Default)]
pub struct Space {
    pub mode: Option<Mode>,
    /// 256 colors of an indexed image.
    pub palette: Vec<[u8; 3]>,
    /// The palette entry that is transparent.
    pub transparent: Option<u8>,
    /// The inks of a multichannel image.
    pub inks: Vec<Ink>,
    /// The press conversion from CMYK to the colors of the document. Without it, CMYK uses a
    /// simple formula.
    pub press: Option<Arc<Transform>>,
}

/// The conversion of the inks of a file to the colors of a new document. `icc` is the profile of
/// the file: it is the best description of its inks. Without it, the function uses the CMYK
/// working space, as the other areas do for a document without a press profile.
pub fn press(icc: Option<&[u8]>, session: &StudioSession) -> Option<Arc<Transform>> {
    let own = icc.and_then(|b| profiles::load(&Arc::new(b.to_vec())).ok());
    let own = own.filter(|l| l.profile.space == icc::Space::Cmyk && !l.profile.is_link() && l.profile.can_read());
    let from = own.unwrap_or_else(|| profiles::working(session, icc::Space::Cmyk));
    let s = &session.v5.color.settings;
    profiles::between(&from.profile, &builtin::get(builtin::SRGB).profile, s.intent, s.bpc).ok()
}

/// Straight RGBA pixels. `deep` has the same pixels with full precision when the file has
/// more than 8 bits.
#[derive(Clone, Debug, Default)]
pub struct Pixels {
    pub rgba: Vec<u8>,
    pub deep: Option<Vec<f32>>,
}

/// One big-endian sample as a number from 0 to 1. 32-bit samples keep values above 1.
pub fn sample(plane: &[u8], i: usize, depth: u16) -> f32 {
    match depth {
        16 => u16::from_be_bytes([plane[i * 2], plane[i * 2 + 1]]) as f32 / 65535.0,
        32 => {
            let v = f32::from_be_bytes([plane[i * 4], plane[i * 4 + 1], plane[i * 4 + 2], plane[i * 4 + 3]]);
            if v.is_finite() { v } else { 0.0 }
        }
        _ => plane[i] as f32 / 255.0,
    }
}

impl Space {
    fn mode(&self) -> Mode {
        self.mode.unwrap_or(Mode::Rgb)
    }

    /// The encoded color of 4 inks from 0 to 1.
    fn ink(&self, ink: [f32; 4]) -> [f32; 3] {
        let Some(t) = &self.press else { return cmyk_to_srgb(ink) };
        let c = t.eval(&ink.map(f64::from));
        [c[0], c[1], c[2]].map(|v| v.clamp(0.0, 1.0) as f32)
    }

    /// Converts decoded planes with `n` samples each. A missing color plane is 0, and a missing
    /// alpha plane is opaque. `row` is the sample count of one row.
    pub fn to_pixels(&self, planes: &[Option<Vec<u8>>], alpha: Option<&[u8]>, n: usize, row: usize, depth: u16) -> Pixels {
        const STEP: usize = 4096;
        let mode = self.mode();
        if depth == 1 {
            // Each row starts at a byte limit. 1 is black.
            let stride = row.div_ceil(8);
            let mut rgba = vec![255u8; n * 4];
            if let Some(Some(p)) = planes.first() {
                rgba.par_chunks_mut(row.max(1) * 4).enumerate().for_each(|(y, out)| {
                    for (x, px) in out.chunks_exact_mut(4).enumerate() {
                        if p[y * stride + x / 8] >> (7 - x % 8) & 1 == 1 {
                            px[..3].fill(0);
                        }
                    }
                });
            }
            return Pixels { rgba, deep: None };
        }
        if depth == 8 {
            let mut rgba = vec![0u8; n * 4];
            let at = |c: usize, i: usize| planes.get(c).and_then(|p| p.as_ref()).map_or(0, |p| p[i]);
            let press = self.press.as_ref().filter(|_| mode == Mode::Cmyk).and_then(|t| {
                let ink: Vec<[u8; 4]> = (0..n).into_par_iter().map(|i| [0, 1, 2, 3].map(|c| 255 - at(c, i))).collect();
                t.cmyk8_to_rgba8(ink.as_flattened()).ok()
            });
            rgba.par_chunks_mut(STEP * 4).enumerate().for_each(|(chunk, out)| {
                let base = chunk * STEP;
                match (mode, planes) {
                    (Mode::Rgb, [Some(r), Some(g), Some(b), ..]) => {
                        let (r, g, b) = (&r[base..], &g[base..], &b[base..]);
                        for (i, px) in out.chunks_exact_mut(4).enumerate() {
                            px.copy_from_slice(&[r[i], g[i], b[i], 255]);
                        }
                    }
                    _ => {
                        for (i, px) in out.chunks_exact_mut(4).enumerate() {
                            let i = base + i;
                            let [r, g, b] = match mode {
                                Mode::Rgb => [at(0, i), at(1, i), at(2, i)],
                                Mode::Bitmap | Mode::Gray | Mode::Duotone => [at(0, i); 3],
                                Mode::Indexed => self.palette.get(at(0, i) as usize).copied().unwrap_or([at(0, i); 3]),
                                Mode::Cmyk => match &press {
                                    Some(p) => [p[i * 4], p[i * 4 + 1], p[i * 4 + 2]],
                                    None => {
                                        let ink = Cmyk8 { c: 255 - at(0, i), m: 255 - at(1, i), y: 255 - at(2, i), k: 255 - at(3, i) };
                                        let (r, g, b) = crate::rt_core::color::cmyk_to_rgb(ink);
                                        [r, g, b]
                                    }
                                },
                                Mode::Lab => lab_to_srgb([at(0, i) as f32 / 2.55, at(1, i) as f32 - 128.0, at(2, i) as f32 - 128.0]).map(to_u8),
                                Mode::Multichannel => self.mix(|c| at(c, i) as f32 / 255.0, planes.len()).map(to_u8),
                            };
                            let a = (mode != Mode::Indexed || Some(at(0, i)) != self.transparent) as u8 * 255;
                            px.copy_from_slice(&[r, g, b, a]);
                        }
                    }
                }
                if let Some(a) = alpha {
                    for (px, a) in out.chunks_exact_mut(4).zip(&a[base..]) {
                        px[3] = *a;
                    }
                }
            });
            return Pixels { rgba, deep: None };
        }
        let mut deep = vec![0f32; n * 4];
        let mut rgba = vec![0u8; n * 4];
        let at = |c: usize, i: usize| planes.get(c).and_then(|p| p.as_ref()).map_or(0.0, |p| sample(p, i, depth));
        deep.par_chunks_mut(STEP * 4).zip(rgba.par_chunks_mut(STEP * 4)).enumerate().for_each(|(chunk, (deep, rgba))| {
            for (k, (px, out)) in deep.chunks_exact_mut(4).zip(rgba.chunks_exact_mut(4)).enumerate() {
                let i = chunk * STEP + k;
                let c = match mode {
                    Mode::Rgb => [at(0, i), at(1, i), at(2, i)],
                    Mode::Cmyk => {
                        let c = self.ink([0, 1, 2, 3].map(|c| 1.0 - at(c, i)));
                        if depth == 32 { c.map(srgb_to_linear) } else { c }
                    }
                    Mode::Lab => lab_to_srgb([at(0, i) * 100.0, at(1, i) * 255.0 - 128.0, at(2, i) * 255.0 - 128.0]),
                    Mode::Multichannel => self.mix(|c| at(c, i), planes.len()),
                    _ => [at(0, i); 3],
                };
                let a = alpha.map_or(1.0, |p| sample(p, i, depth).clamp(0.0, 1.0));
                px.copy_from_slice(&[c[0], c[1], c[2], a]);
                let c = if depth == 32 { c.map(linear_to_srgb) } else { c };
                out.copy_from_slice(&[to_u8(c[0]), to_u8(c[1]), to_u8(c[2]), to_u8(a)]);
            }
        });
        Pixels { rgba, deep: Some(deep) }
    }

    /// Prints the inks of a multichannel image on white paper. A sample of 0 is full ink.
    fn mix(&self, at: impl Fn(usize) -> f32, channels: usize) -> [f32; 3] {
        const PROCESS: [[u8; 3]; 4] = [[0, 255, 255], [255, 0, 255], [255, 255, 0], [0, 0, 0]];
        let mut out = [1.0; 3];
        for c in 0..channels {
            let color = self.inks.get(c).map(|i| i.color).or(PROCESS.get(c).copied()).unwrap_or([0; 3]);
            let ink = 1.0 - at(c).clamp(0.0, 1.0);
            for (o, v) in out.iter_mut().zip(color) {
                *o *= 1.0 - ink * (1.0 - v as f32 / 255.0);
            }
        }
        out
    }
}

/// Pixels that go into a file: 8-bit pixels, and optional values with full precision.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub rgba: &'a [u8],
    pub deep: Option<&'a [f32]>,
}

/// Converts pixels to the samples of a file.
pub struct Encoder<'a> {
    pub session: &'a StudioSession,
    pub mode: Mode,
    pub depth: u16,
    pub palette: Vec<[u8; 3]>,
}

impl Encoder<'_> {
    pub fn colors(&self) -> usize {
        self.mode.colors(3)
    }

    /// The color planes and the alpha plane of `src`, as big-endian samples.
    pub fn planes(&self, src: Source) -> Result<Vec<Vec<u8>>, String> {
        let n = src.rgba.len() / 4;
        let size = self.depth.div_ceil(8) as usize;
        let colors = self.colors();
        let mut planes = vec![vec![0u8; n * size]; colors + 1];
        if n == 0 {
            return Ok(planes);
        }
        // The ink conversion of the color area works on complete images.
        let cmyk = self.mode == Mode::Cmyk;
        let press = if cmyk && self.depth == 8 { Some(self.inks(src.rgba)?) } else { None };
        let deep_press = if cmyk && self.depth > 8 { Some(self.deep_inks(src)?) } else { None };
        // Work on groups of pixels in parallel. Each group writes its part of each plane.
        const STEP: usize = 8192;
        let mut parts: Vec<Vec<&mut [u8]>> = (0..n.div_ceil(STEP)).map(|_| Vec::with_capacity(colors + 1)).collect();
        for plane in &mut planes {
            for (part, chunk) in parts.iter_mut().zip(plane.chunks_mut(STEP * size)) {
                part.push(chunk);
            }
        }
        parts.into_par_iter().enumerate().for_each(|(chunk, mut out)| {
            let base = chunk * STEP;
            let count = out[0].len() / size;
            for k in 0..count {
                let i = base + k;
                let px = &src.rgba[i * 4..i * 4 + 4];
                if self.depth == 8 {
                    let v = match &press {
                        Some(p) => [0, 1, 2, 3].map(|c| 255 - p[i * 4 + c]),
                        None => self.samples8([px[0], px[1], px[2]]),
                    };
                    for (c, plane) in out.iter_mut().enumerate() {
                        plane[k] = if c == colors { px[3] } else { v[c] };
                    }
                    continue;
                }
                let px = match src.deep {
                    Some(d) => [d[i * 4], d[i * 4 + 1], d[i * 4 + 2], d[i * 4 + 3]],
                    None => self.deepen([px[0], px[1], px[2], px[3]]),
                };
                let v = match &deep_press {
                    Some(p) => [0, 1, 2, 3].map(|c| 1.0 - p[i * 4 + c]),
                    None => self.samples([px[0], px[1], px[2]]),
                };
                for (c, plane) in out.iter_mut().enumerate() {
                    let v = if c == colors { px[3] } else { v[c] };
                    if self.depth == 16 {
                        let v = (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
                        plane[k * 2..k * 2 + 2].copy_from_slice(&v.to_be_bytes());
                    } else {
                        plane[k * 4..k * 4 + 4].copy_from_slice(&v.to_be_bytes());
                    }
                }
            }
        });
        Ok(planes)
    }

    /// An 8-bit pixel with the values of a deep buffer.
    pub fn deepen(&self, px: [u8; 4]) -> [f32; 4] {
        let v = px.map(|v| v as f32 / 255.0);
        if self.depth == 32 { [srgb_to_linear(v[0]), srgb_to_linear(v[1]), srgb_to_linear(v[2]), v[3]] } else { v }
    }

    /// The 8-bit copy of a pixel of a deep buffer.
    pub fn flatten(&self, v: [f32; 4]) -> [u8; 4] {
        let c = if self.depth == 32 { [0, 1, 2].map(|i| linear_to_srgb(v[i])) } else { [v[0], v[1], v[2]] };
        [to_u8(c[0]), to_u8(c[1]), to_u8(c[2]), to_u8(v[3])]
    }

    fn inks(&self, rgba: &[u8]) -> Result<Vec<u8>, String> {
        // The function of the color area prints transparent pixels on white paper. A layer
        // needs the ink of its color, so the pixels must be opaque.
        const STEP: usize = 1 << 14;
        let mut out = Vec::with_capacity(rgba.len());
        for part in rgba.chunks(STEP * 4 * 64) {
            let mut s = Surface::new(1, 1, crate::rt_core::color::Rgba8::white());
            let n = part.len() / 4;
            (s.w, s.h) = (n.min(STEP) as u32, n.div_ceil(STEP) as u32);
            s.data = part.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
            s.data.resize(s.w as usize * s.h as usize * 4, 255);
            let ink = crate::studio5::color::to_press_cmyk(self.session, &s)?;
            out.extend_from_slice(ink.get(..n * 4).ok_or("the ink conversion gave too few values")?);
        }
        Ok(out)
    }

    /// The inks from 0 to 1 for pixels with full precision.
    fn deep_inks(&self, src: Source) -> Result<Vec<f32>, String> {
        let encode = |v: f32| if self.depth == 32 { linear_to_srgb(v) } else { v };
        let values: Vec<f32> = match src.deep {
            Some(d) => d.par_iter().map(|v| if v.is_finite() { encode(*v).clamp(0.0, 1.0) } else { 0.0 }).collect(),
            None => src.rgba.par_iter().map(|v| *v as f32 / 255.0).collect(),
        };
        let s = &self.session.v5.color.settings;
        let (from, to) = (profiles::document(self.session), profiles::press(self.session));
        profiles::between(&from.profile, &to.profile, s.intent, s.bpc)?.rgba_f32_to_cmyk(&values)
    }

    fn samples8(&self, c: [u8; 3]) -> [u8; 4] {
        match self.mode {
            Mode::Rgb | Mode::Multichannel | Mode::Cmyk => [c[0], c[1], c[2], 0],
            Mode::Lab => {
                let lab = srgb_to_lab(c.map(|v| v as f32 / 255.0));
                let near = [lab[0] * 2.55, lab[1] + 128.0, lab[2] + 128.0].map(|v| v.round().clamp(0.0, 255.0) as i32);
                let error = |s: [i32; 3]| {
                    let rgb = lab_to_srgb([s[0] as f32 / 2.55, s[1] as f32 - 128.0, s[2] as f32 - 128.0]).map(to_u8);
                    rgb.iter().zip(c).map(|(a, b)| (a.abs_diff(b) as u32).pow(2)).sum::<u32>()
                };
                let mut best = (error(near), near);
                if best.0 > 3 {
                    // The steps of 8-bit Lab are large for dark colors, so a value beside the
                    // nearest value can give a better color.
                    for i in 0..27 {
                        let s = [near[0] + i % 3 - 1, near[1] + i / 3 % 3 - 1, near[2] + i / 9 - 1].map(|v| v.clamp(0, 255));
                        best = best.min((error(s), s));
                    }
                }
                [best.1[0] as u8, best.1[1] as u8, best.1[2] as u8, 0]
            }
            Mode::Indexed => [self.nearest(c), 0, 0, 0],
            Mode::Bitmap | Mode::Gray | Mode::Duotone => [gray8(c), 0, 0, 0],
        }
    }

    fn samples(&self, c: [f32; 3]) -> [f32; 4] {
        match self.mode {
            Mode::Rgb | Mode::Multichannel | Mode::Cmyk => [c[0], c[1], c[2], 0.0],
            Mode::Lab => {
                let lab = srgb_to_lab(c);
                [lab[0] / 100.0, (lab[1] + 128.0) / 255.0, (lab[2] + 128.0) / 255.0, 0.0]
            }
            _ => {
                let gray = if c[0] == c[1] && c[1] == c[2] { c[0] } else { 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2] };
                [gray, 0.0, 0.0, 0.0]
            }
        }
    }

    fn nearest(&self, c: [u8; 3]) -> u8 {
        let distance = |p: &[u8; 3]| p.iter().zip(c).map(|(a, b)| (*a as i32 - b as i32).pow(2)).sum::<i32>();
        self.palette.iter().enumerate().min_by_key(|(_, p)| distance(p)).map_or(0, |(i, _)| i as u8)
    }
}

pub fn gray8(c: [u8; 3]) -> u8 {
    if c[0] == c[1] && c[1] == c[2] { c[0] } else { crate::rt_core::color::luma_u8(c[0], c[1], c[2]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lab_colors_match_reference_values() {
        // sRGB primaries in Lab (D50), from the tables of Bruce Lindbloom.
        for (rgb, lab) in [
            ([1.0, 0.0, 0.0], [54.29, 80.81, 69.89]),
            ([0.0, 1.0, 0.0], [87.82, -79.29, 80.99]),
            ([0.0, 0.0, 1.0], [29.57, 68.30, -112.03]),
            ([1.0, 1.0, 1.0], [100.0, 0.0, 0.0]),
        ] {
            let got = srgb_to_lab(rgb);
            for i in 0..3 {
                assert!((got[i] - lab[i]).abs() < 0.05, "{rgb:?}: {got:?}");
            }
            let back = lab_to_srgb(got);
            for i in 0..3 {
                assert!((back[i] - rgb[i]).abs() < 2e-3, "{rgb:?}: {back:?}");
            }
        }
    }

    #[test]
    fn file_colors_have_each_color_space() {
        let c = |space, values| FileColor { space, values }.to_rgb();
        assert_eq!(c(0, [65535, 32896, 0, 0]), Some([255, 128, 0]));
        assert_eq!(c(1, [21845, 65535, 65535, 0]), Some([0, 255, 0]));
        assert_eq!(c(1, [0, 0, 32896, 0]), Some([128, 128, 128]));
        // A CMYK value of 0 is full ink.
        assert_eq!(c(2, [0, 65535, 65535, 65535]), Some([0, 255, 255]));
        assert_eq!(c(7, [10000, 0, 0, 0]), Some([255, 255, 255]));
        assert_eq!(c(7, [5429, 8081, 6989, 0]), Some([255, 0, 0]));
        assert_eq!(c(8, [5000, 0, 0, 0]), Some([128, 128, 128]));
        assert_eq!(c(9999, [0; 4]), None);
        for rgb in [[0, 0, 0], [1, 2, 3], [255, 254, 128]] {
            assert_eq!(FileColor::from_rgb(rgb).to_rgb(), Some(rgb));
        }
    }

    #[test]
    fn descriptor_colors_have_each_class() {
        let d =
            |class: &str, items: &[(&str, f64)]| from_descriptor(&items.iter().fold(Descriptor::new(class), |d, (k, v)| d.with(k, Item::Double(*v))));
        assert_eq!(d("RGBC", &[("Rd  ", 1.0), ("Grn ", 2.0), ("Bl  ", 3.4)]), Some([1, 2, 3]));
        assert_eq!(d("HSBC", &[("H   ", 240.0), ("Strt", 100.0), ("Brgh", 50.0)]), Some([0, 0, 128]));
        assert_eq!(d("CMYC", &[("Cyn ", 0.0), ("Mgnt", 100.0), ("Ylw ", 100.0), ("Blck", 0.0)]), Some([255, 0, 0]));
        assert_eq!(d("LbCl", &[("Lmnc", 0.0), ("A   ", 0.0), ("B   ", 0.0)]), Some([0, 0, 0]));
        assert_eq!(d("Grsc", &[("Gry ", 0.0)]), Some([255, 255, 255]));
        assert_eq!(d("BkCl", &[]), None);
        assert_eq!(d("RGBC", &[("Rd  ", f64::NAN), ("Grn ", 2.0), ("Bl  ", 3.0)]), None);
    }

    #[test]
    fn samples_return_to_the_same_value() {
        let session = StudioSession::new_blank("t", 1, 1, crate::rt_core::color::Rgba8::white());
        // CMYK has its own test, because a press cannot print all of these colors.
        for mode in [Mode::Rgb, Mode::Gray, Mode::Lab] {
            for depth in [8u16, 16, 32] {
                let enc = Encoder { session: &session, mode, depth, palette: Vec::new() };
                let mut rgba = Vec::new();
                for i in 0..=255u8 {
                    let gray = mode == Mode::Gray;
                    let g = if gray { i } else { i.wrapping_mul(3) };
                    let b = if gray { i } else { 255 - i / 2 };
                    rgba.extend_from_slice(&[i, g, b, 255 - i]);
                }
                let mut planes: Vec<Option<Vec<u8>>> = enc.planes(Source { rgba: &rgba, deep: None }).unwrap().into_iter().map(Some).collect();
                let alpha = planes.pop().unwrap().unwrap();
                let space = Space { mode: Some(mode), ..Default::default() };
                let back = space.to_pixels(&planes, Some(&alpha), 256, 256, depth);
                let limit = if (mode, depth) == (Mode::Lab, 8) { 9 } else { 0 };
                for (i, (a, b)) in rgba.iter().zip(&back.rgba).enumerate() {
                    assert!(a.abs_diff(*b) <= limit, "{mode:?} {depth}: {i} {a} {b}");
                }
                assert_eq!(back.deep.is_some(), depth > 8);
            }
        }
    }

    #[test]
    fn cmyk_uses_the_conversions_of_the_color_area() {
        let session = StudioSession::new_blank("t", 1, 1, crate::rt_core::color::Rgba8::white());
        let mut image = Surface::new(256, 1, crate::rt_core::color::Rgba8::white());
        image.data = (0..=255u8).flat_map(|i| [i, i.wrapping_mul(3), 255 - i / 2, 255]).collect();
        let ink = crate::studio5::color::to_press_cmyk(&session, &image).unwrap();
        let shown = crate::studio5::color::from_press_cmyk(&session, None, &ink).unwrap();
        let space = Space { mode: Some(Mode::Cmyk), press: press(None, &session), ..Default::default() };
        for depth in [8u16, 16] {
            let enc = Encoder { session: &session, mode: Mode::Cmyk, depth, palette: Vec::new() };
            let planes = enc.planes(Source { rgba: &image.data, deep: None }).unwrap();
            // A sample of 0 is full ink.
            for (i, want) in ink.iter().enumerate() {
                let got = 255.0 - sample(&planes[i % 4], i / 4, depth) * 255.0;
                assert!((got - *want as f32).abs() <= 0.51, "{depth}: {i} {got} {want}");
            }
            let bytes = |v: u8| if depth == 8 { vec![255 - v] } else { vec![255 - v; 2] };
            let file: Vec<Option<Vec<u8>>> = (0..4).map(|c| Some(ink.iter().skip(c).step_by(4).flat_map(|v| bytes(*v)).collect())).collect();
            let back = space.to_pixels(&file, None, 256, 256, depth).rgba;
            for (i, (a, b)) in back.iter().zip(&shown).enumerate() {
                assert!(a.abs_diff(*b) <= (depth == 16) as u8, "{depth}: {i} {a} {b}");
            }
        }
    }

    #[test]
    fn a_16_bit_sample_is_exact_in_32_bit_floating_point() {
        for v in 0..=65535u16 {
            assert_eq!(((sample(&v.to_be_bytes(), 0, 16)).clamp(0.0, 1.0) * 65535.0).round() as u16, v);
        }
        assert_eq!(sample(&f32::NAN.to_be_bytes(), 0, 32), 0.0);
        assert_eq!(sample(&2.5f32.to_be_bytes(), 0, 32), 2.5);
    }

    #[test]
    fn special_modes_give_the_correct_colors() {
        let mut s = Space { mode: Some(Mode::Indexed), palette: vec![[1, 2, 3], [4, 5, 6]], ..Default::default() };
        s.transparent = Some(1);
        assert_eq!(s.to_pixels(&[Some(vec![0, 1, 9])], None, 3, 3, 8).rgba, [1, 2, 3, 255, 4, 5, 6, 0, 9, 9, 9, 255]);
        let s = Space { mode: Some(Mode::Bitmap), ..Default::default() };
        // Two rows with 9 samples: each row has 2 bytes.
        let px = s.to_pixels(&[Some(vec![0b1000_0000, 0b1000_0000, 0, 0])], None, 18, 9, 1).rgba;
        let black: Vec<usize> = (0..18).filter(|i| px[i * 4] == 0).collect();
        assert_eq!(black, [0, 8]);
        let red = Ink { color: [255, 0, 0], opacity: 100, kind: 2 };
        let s = Space { mode: Some(Mode::Multichannel), inks: vec![red], ..Default::default() };
        assert_eq!(s.to_pixels(&[Some(vec![0, 255])], None, 2, 2, 8).rgba, [255, 0, 0, 255, 255, 255, 255, 255]);
        // Without colors in the file, the channels are the process inks.
        let s = Space { mode: Some(Mode::Multichannel), ..Default::default() };
        assert_eq!(s.to_pixels(&[Some(vec![0]), Some(vec![0])], None, 1, 1, 8).rgba, [0, 0, 255, 255]);
    }
}
