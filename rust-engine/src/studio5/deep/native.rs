//! The native channels of a document: gray, CMYK, Lab, spot inks, palette index and bitmap.
//!
//! An RGB document has no native buffer: its float pixels are the native values. In each other
//! mode the native buffer is the original and the RGB pixels are a rendition for the canvas.
//! The buffer stores integers at the bit depth of the document, so a conversion that does
//! not change a pixel also does not change its native values.
//!
//! Filters work with normalized values: 0..1 for gray, ink and L (L* / 100), and
//! `(a* + 128) / 255` for the two color axes of Lab.

use std::sync::{Arc, LazyLock};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::pixels::{Planes, Transfer, decode, encode, finite, from8, round8};
use crate::rt_core::color::BitDepth;
use crate::session::StudioSession;
use crate::studio5::color::icc::{Intent, Profile, Space as ColorSpace};
use crate::studio5::color::profiles;

/// The meaning of the native channels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Space {
    #[default]
    Rgb,
    /// 0 is black. A duotone document uses this channel and a color table.
    Gray,
    /// 0 is no ink, 1 is full ink.
    Cmyk,
    /// Cyan, magenta and yellow spot channels: the complement of RGB.
    Cmy,
    /// L*, a*, b* with the D50 white point.
    Lab,
    /// The position in the color table.
    Indexed,
    /// 0 is black, 1 is white. No other value exists.
    Bitmap,
}

impl Space {
    /// Number of color channels, without alpha.
    pub fn colors(self) -> usize {
        match self {
            Space::Rgb | Space::Cmy | Space::Lab => 3,
            Space::Cmyk => 4,
            Space::Gray | Space::Indexed | Space::Bitmap => 1,
        }
    }

    /// True for the channels a* and b*. Their integer codes have an offset.
    fn is_axis(self, ch: usize) -> bool {
        self == Space::Lab && (ch == 1 || ch == 2)
    }
}

/// Native values at the bit depth of the document.
#[derive(Clone, Debug, PartialEq)]
pub enum Samples {
    U8(Arc<Vec<u8>>),
    U16(Arc<Vec<u16>>),
    F32(Arc<Vec<f32>>),
}

impl Samples {
    pub fn len(&self) -> usize {
        match self {
            Samples::U8(v) => v.len(),
            Samples::U16(v) => v.len(),
            Samples::F32(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn depth(&self) -> BitDepth {
        match self {
            Samples::U8(_) => BitDepth::U8,
            Samples::U16(_) => BitDepth::U16,
            Samples::F32(_) => BitDepth::F32,
        }
    }
}

/// The native channels of one layer, interleaved. The last channel is straight alpha.
///
/// Integer codes: gray, ink, L and alpha use the complete range (255 or 65535 is 100 %).
/// a* and b* are `value + 128` in 8 bits and `(value + 128) * 256` in 16 bits, as in PSD
/// files. An index is the position in the palette.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeBuffer {
    pub w: u32,
    pub h: u32,
    pub space: Space,
    pub samples: Samples,
}

impl NativeBuffer {
    /// Channels in each pixel, with alpha.
    pub fn stride(&self) -> usize {
        self.space.colors() + 1
    }

    pub(super) fn check(&self) -> Result<(), String> {
        let limit = crate::rt_core::geom::MAX_DIM;
        let need = self.w as usize * self.h as usize * self.stride();
        if self.w == 0 || self.h == 0 || self.w > limit || self.h > limit || self.samples.len() != need {
            return Err(format!("The native buffer has {} values, but {}x{} pixels need {need}", self.samples.len(), self.w, self.h));
        }
        Ok(())
    }

    /// Rounds normalized values to the bit depth.
    pub fn from_planes(p: &Planes, space: Space, depth: BitDepth) -> Self {
        let n = p.n;
        fn fill<T: Copy + Default + Send + Sync>(p: &Planes, code: impl Fn(usize, f32) -> T + Sync) -> Arc<Vec<T>> {
            let len = p.n << 12;
            let mut out = vec![T::default(); p.data.len()];
            out.par_chunks_mut(len).zip(p.data.par_chunks(len)).for_each(|(o, src)| {
                for (o, s) in o.chunks_exact_mut(p.n).zip(src.chunks_exact(p.n)) {
                    for (ch, (o, s)) in o.iter_mut().zip(s).enumerate() {
                        *o = code(ch, *s);
                    }
                }
            });
            Arc::new(out)
        }
        let samples = match depth {
            BitDepth::U8 => Samples::U8(fill(p, |_, v| round8(v))),
            BitDepth::U16 => Samples::U16(fill(p, |ch, v| {
                let top = if ch + 1 < n && space.is_axis(ch) { 65280.0 } else { 65535.0 };
                (v as f64 * top + 0.5).clamp(0.0, 65535.0) as u16
            })),
            BitDepth::F16 | BitDepth::F32 => Samples::F32(fill(p, |_, v| finite(v))),
        };
        Self { w: p.w as u32, h: p.h as u32, space, samples }
    }

    /// The normalized values.
    pub fn to_planes(&self) -> Planes {
        let n = self.stride();
        let mut out = Planes::new(self.w as usize, self.h as usize, n);
        let len = n << 12;
        match &self.samples {
            Samples::U8(v) => out.data.par_chunks_mut(len).zip(v.par_chunks(len)).for_each(|(o, s)| {
                o.iter_mut().zip(s).for_each(|(o, s)| *o = *s as f32 / 255.0);
            }),
            Samples::U16(v) => out.data.par_chunks_mut(len).zip(v.par_chunks(len)).for_each(|(o, s)| {
                for (o, s) in o.chunks_exact_mut(n).zip(s.chunks_exact(n)) {
                    for (ch, (o, s)) in o.iter_mut().zip(s).enumerate() {
                        *o = *s as f32 / if ch + 1 < n && self.space.is_axis(ch) { 65280.0 } else { 65535.0 };
                    }
                }
            }),
            Samples::F32(v) => out.data.iter_mut().zip(v.iter()).for_each(|(o, s)| *o = *s),
        }
        out
    }

    /// The same values at another bit depth.
    pub fn with_depth(&self, depth: BitDepth) -> Self {
        if self.samples.depth() == depth || matches!(self.space, Space::Indexed | Space::Bitmap) {
            return self.clone();
        }
        Self::from_planes(&self.to_planes(), self.space, depth)
    }

    /// One channel in 8 bits. The PSD writer and the channels panel read this form.
    pub fn plane_u8(&self, ch: usize) -> Vec<u8> {
        let n = self.stride();
        if ch >= n {
            return Vec::new();
        }
        match &self.samples {
            Samples::U8(v) => v.iter().skip(ch).step_by(n).copied().collect(),
            Samples::U16(v) if self.space.is_axis(ch) => v.iter().skip(ch).step_by(n).map(|&c| ((c as u32 + 128) / 256).min(255) as u8).collect(),
            Samples::U16(v) => v.iter().skip(ch).step_by(n).map(|&c| ((c as u32 + 128) / 257) as u8).collect(),
            Samples::F32(v) => v.iter().skip(ch).step_by(n).map(|&c| round8(c)).collect(),
        }
    }

    /// One channel in 16 bits, with the codes that the description of the type gives.
    pub fn plane_u16(&self, ch: usize) -> Vec<u16> {
        let n = self.stride();
        if ch >= n {
            return Vec::new();
        }
        let axis = self.space.is_axis(ch);
        match &self.samples {
            Samples::U8(v) => v.iter().skip(ch).step_by(n).map(|&c| c as u16 * if axis { 256 } else { 257 }).collect(),
            Samples::U16(v) => v.iter().skip(ch).step_by(n).copied().collect(),
            Samples::F32(v) => {
                let top = if axis { 65280.0 } else { 65535.0 };
                v.iter().skip(ch).step_by(n).map(|&c| (c as f64 * top + 0.5).clamp(0.0, 65535.0) as u16).collect()
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// Lab

type Matrix = [[f64; 3]; 3];

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

fn apply(m: &Matrix, v: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

/// The inverse of a 3x3 matrix. The callers use only matrices that have an inverse.
pub(super) fn invert(m: &Matrix) -> Matrix {
    let c = |a: usize, b: usize, c: usize, d: usize| m[a][b] * m[c][d] - m[a][d] * m[c][b];
    let det = m[0][0] * c(1, 1, 2, 2) - m[0][1] * c(1, 0, 2, 2) + m[0][2] * c(1, 0, 2, 1);
    let adj = [
        [c(1, 1, 2, 2), -c(0, 1, 2, 2), c(0, 1, 1, 2)],
        [-c(1, 0, 2, 2), c(0, 0, 2, 2), -c(0, 0, 1, 2)],
        [c(1, 0, 2, 1), -c(0, 0, 2, 1), c(0, 0, 1, 1)],
    ];
    std::array::from_fn(|i| std::array::from_fn(|j| adj[i][j] / det))
}

/// Linear RGB to XYZ for primaries and a white point in xy coordinates.
pub(super) fn rgb_to_xyz(primaries: [[f64; 2]; 3], white: [f64; 2]) -> Matrix {
    let xyz = |p: [f64; 2]| [p[0] / p[1], 1.0, (1.0 - p[0] - p[1]) / p[1]];
    let cols = primaries.map(xyz);
    let m: Matrix = std::array::from_fn(|i| std::array::from_fn(|j| cols[j][i]));
    let s = apply(&invert(&m), xyz(white));
    std::array::from_fn(|i| std::array::from_fn(|j| m[i][j] * s[j]))
}

/// Changes XYZ colors from one white point to another with the Bradford method.
pub(super) fn adapt(from: [f64; 3], to: [f64; 3]) -> Matrix {
    const BRADFORD: Matrix = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
    let (a, b) = (apply(&BRADFORD, from), apply(&BRADFORD, to));
    let scale: Matrix = std::array::from_fn(|i| std::array::from_fn(|j| if i == j { b[i] / a[i] } else { 0.0 }));
    multiply(&multiply(&invert(&BRADFORD), &scale), &BRADFORD)
}

pub(super) const SRGB_PRIMARIES: [[f64; 2]; 3] = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];
pub(super) const D65: [f64; 2] = [0.3127, 0.3290];
/// The white point of the ICC profile connection space.
const D50_XYZ: [f64; 3] = [0.9642, 1.0, 0.8249];

struct LabMatrices {
    to_xyz: [[f32; 3]; 3],
    to_rgb: [[f32; 3]; 3],
}

/// Linear sRGB to XYZ, relative to the D50 white point (so white is 1, 1, 1), and back.
static LAB: LazyLock<LabMatrices> = LazyLock::new(|| {
    let rgb = rgb_to_xyz(SRGB_PRIMARIES, D65);
    let white = apply(&rgb, [1.0; 3]);
    let d50 = multiply(&adapt(white, D50_XYZ), &rgb);
    let relative: Matrix = std::array::from_fn(|i| std::array::from_fn(|j| d50[i][j] / D50_XYZ[i]));
    let narrow = |m: Matrix| m.map(|r| r.map(|v| v as f32));
    LabMatrices { to_xyz: narrow(relative), to_rgb: narrow(invert(&relative)) }
});

const LAB_E: f32 = 216.0 / 24389.0;
const LAB_K: f32 = 24389.0 / 27.0;

/// Linear sRGB to L*, a*, b* (D50).
pub fn lab_from_linear(rgb: [f32; 3]) -> [f32; 3] {
    let m = &LAB.to_xyz;
    let f = |r: &[f32; 3]| {
        let t = r[0] * rgb[0] + r[1] * rgb[1] + r[2] * rgb[2];
        if t > LAB_E { t.cbrt() } else { (LAB_K * t + 16.0) / 116.0 }
    };
    let (x, y, z) = (f(&m[0]), f(&m[1]), f(&m[2]));
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

/// L*, a*, b* (D50) to linear sRGB. A color outside the gamut gives values outside 0..1.
pub fn linear_from_lab(lab: [f32; 3]) -> [f32; 3] {
    let y = (lab[0] + 16.0) / 116.0;
    let g = |f: f32| {
        let c = f * f * f;
        if c > LAB_E { c } else { (116.0 * f - 16.0) / LAB_K }
    };
    let xyz = [g(y + lab[1] / 500.0), g(y), g(y - lab[2] / 200.0)];
    LAB.to_rgb.map(|r| r[0] * xyz[0] + r[1] * xyz[1] + r[2] * xyz[2])
}

// ---------------------------------------------------------------------------------------
// Gray

/// The gray value with the same luminance: encoded sRGB in and out. An equal triple returns
/// its own value without a rounding error.
#[inline]
pub fn gray_of(rgb: [f32; 3], transfer: Transfer) -> f32 {
    if rgb[0] == rgb[1] && rgb[1] == rgb[2] {
        return rgb[0];
    }
    let y = |r: f32, g: f32, b: f32| 0.212_639 * r + 0.715_169 * g + 0.072_192 * b;
    match transfer {
        Transfer::Linear => y(rgb[0], rgb[1], rgb[2]),
        Transfer::Encoded => encode(y(decode(rgb[0]), decode(rgb[1]), decode(rgb[2]))),
    }
}

// ---------------------------------------------------------------------------------------
// Ink

/// The profiles and the settings of the press conversion. The separations, the soft proof and
/// [`crate::studio5::color::to_press_cmyk`] use the same ones, so all of them give the same
/// inks. This is the only connection between the deep documents and the ink conversion.
pub(super) struct Press {
    document: Arc<Profile>,
    press: Arc<Profile>,
    intent: Intent,
    bpc: bool,
}

/// Two conversions with the same key give the same inks for the same color.
pub(super) type PressKey = ([u8; 16], [u8; 16], Intent, bool);

impl Press {
    pub fn of(session: &StudioSession) -> Self {
        let s = &session.v5.color.settings;
        Self { document: profiles::document(session).profile, press: profiles::press(session).profile, intent: s.intent, bpc: s.bpc }
    }

    pub fn key(&self) -> PressKey {
        (self.document.id, self.press.id, self.intent, self.bpc)
    }

    /// Encoded RGBA pixels to 4 inks in 0..1 for each pixel. An 8-bit document uses the 8-bit
    /// function of the separations, so its codes are the same.
    fn inks(&self, rgba: &[f32], depth: BitDepth) -> Result<Vec<f32>, String> {
        let t = profiles::between(&self.document, &self.press, self.intent, self.bpc)?;
        if depth == BitDepth::U8 {
            let codes: Vec<u8> = rgba.iter().map(|v| round8(*v)).collect();
            return Ok(t.rgba8_to_cmyk8(&codes)?.into_iter().map(|v| v as f32 / 255.0).collect());
        }
        let values: Vec<f32> = rgba.iter().map(|v| finite(*v).clamp(0.0, 1.0)).collect();
        t.rgba_f32_to_cmyk(&values)
    }

    /// The function from 4 inks in 0..1 to an encoded color. Each pixel is calculated alone with
    /// full precision, so a part of an image gets the same values as the complete image.
    fn colors(&self) -> Result<impl Fn(&[f32]) -> [f32; 3] + Sync + use<>, String> {
        let t = profiles::between(&self.press, &self.document, self.intent, self.bpc)?;
        Ok(move |ink: &[f32]| {
            let c = t.eval(&[ink[0], ink[1], ink[2], ink[3]].map(f64::from));
            let c = if t.to == ColorSpace::Gray { [c[0]; 3] } else { [c[0], c[1], c[2]] };
            c.map(|v| v.clamp(0.0, 1.0) as f32)
        })
    }
}

/// The inks in 0..1 for one encoded color, as a conversion of the document to CMYK gives them.
pub fn ink_of(session: &StudioSession, rgb: [f32; 3]) -> Result<[f32; 4], String> {
    let ink = Press::of(session).inks(&[rgb[0], rgb[1], rgb[2], 1.0], BitDepth::F32)?;
    Ok(std::array::from_fn(|i| ink.get(i).copied().unwrap_or(0.0)))
}

// ---------------------------------------------------------------------------------------
// Duotone

/// One ink of a duotone document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ink {
    pub name: String,
    pub color: [u8; 3],
    /// Input and output coverage in 0..1. Empty means linear.
    pub curve: Vec<(f32, f32)>,
}

/// Smooth curve through the points without overshoot (monotone cubic interpolation).
pub fn curve_at(points: &[(f32, f32)], x: f32) -> f32 {
    let n = points.len();
    match n {
        0 => return x,
        1 => return points[0].1,
        _ => {}
    }
    if x <= points[0].0 {
        return points[0].1;
    }
    if x >= points[n - 1].0 {
        return points[n - 1].1;
    }
    let i = points.windows(2).position(|w| x < w[1].0).unwrap_or(n - 2);
    let slope = |i: usize| {
        let (a, b) = (points[i], points[i + 1]);
        if b.0 > a.0 { (b.1 - a.1) / (b.0 - a.0) } else { 0.0 }
    };
    // The harmonic mean of two slopes keeps the curve monotone between its points.
    let tangent = |k: usize| {
        if k == 0 {
            return slope(0);
        }
        if k == n - 1 {
            return slope(n - 2);
        }
        let (l, r) = (slope(k - 1), slope(k));
        if l * r <= 0.0 { 0.0 } else { 2.0 * l * r / (l + r) }
    };
    let (a, b) = (points[i], points[i + 1]);
    let h = b.0 - a.0;
    if h <= 0.0 {
        return b.1;
    }
    let t = (x - a.0) / h;
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * a.1 + (t3 - 2.0 * t2 + t) * h * tangent(i) + (3.0 * t2 - 2.0 * t3) * b.1 + (t3 - t2) * h * tangent(i + 1)
}

/// The encoded RGB color for each of 1025 gray values from black to white.
#[derive(Clone, Debug)]
pub struct InkTable(Vec<[f32; 3]>);

const INK_STEPS: usize = 1024;

impl InkTable {
    /// Prints the inks on top of each other. A black ink with a linear curve gives the
    /// gray image without a change.
    pub fn new(inks: &[Ink]) -> Self {
        Self(
            (0..=INK_STEPS)
                .map(|i| {
                    let coverage = 1.0 - i as f32 / INK_STEPS as f32;
                    let mut rgb = [1.0f32; 3];
                    for ink in inks {
                        let a = curve_at(&ink.curve, coverage).clamp(0.0, 1.0);
                        for (c, k) in rgb.iter_mut().zip(ink.color) {
                            *c *= 1.0 - a * (1.0 - k as f32 / 255.0);
                        }
                    }
                    rgb
                })
                .collect(),
        )
    }

    pub fn rgb(&self, gray: f32) -> [f32; 3] {
        let p = gray.clamp(0.0, 1.0) * INK_STEPS as f32;
        let i = (p as usize).min(INK_STEPS - 1);
        let f = p - i as f32;
        std::array::from_fn(|c| self.0[i][c] + (self.0[i + 1][c] - self.0[i][c]) * f)
    }

    /// The gray value with the closest color. Commands that edit the RGB rendition need it.
    pub fn gray(&self, rgb: [f32; 3]) -> f32 {
        let distance = |g: f32| self.rgb(g).iter().zip(rgb).map(|(a, b)| (a - b) * (a - b)).sum::<f32>();
        let (mut center, mut step) = (0.5f32, 1.0f32 / 64.0);
        let mut count = 32i32;
        // A coarse search over the complete range, then two finer searches near the minimum.
        for _ in 0..3 {
            let mut best = (f32::INFINITY, center);
            for i in -count..=count {
                let g = (center + i as f32 * step).clamp(0.0, 1.0);
                let d = distance(g);
                if d < best.0 {
                    best = (d, g);
                }
            }
            center = best.1;
            step /= 16.0;
            count = 16;
        }
        center
    }
}

// ---------------------------------------------------------------------------------------
// Complete images

/// The settings of the document that a conversion needs.
pub struct Conversion<'a> {
    pub session: &'a StudioSession,
    pub space: Space,
    pub depth: BitDepth,
    pub inks: Option<&'a InkTable>,
    pub palette: Option<&'a super::palette::Matcher>,
}

/// Converts the color channels of each pixel with `f` and copies alpha.
fn convert(src: &Planes, n: usize, f: impl Fn(&[f32], &mut [f32]) + Sync) -> Planes {
    const PART: usize = 1 << 12;
    let mut out = Planes::new(src.w, src.h, n);
    out.data.par_chunks_mut(PART * n).zip(src.data.par_chunks(PART * src.n)).for_each(|(out, from)| {
        for (o, s) in out.chunks_exact_mut(n).zip(from.chunks_exact(src.n)) {
            f(s, o);
            o[n - 1] = s[src.n - 1];
        }
    });
    out
}

impl Conversion<'_> {
    fn transfer(&self) -> Transfer {
        Transfer::of(self.depth)
    }

    /// RGBA pixels in the transfer curve of the document to normalized native channels.
    pub fn to_native(&self, rgba: &Planes) -> Result<Planes, String> {
        let t = self.transfer();
        let n = self.space.colors() + 1;
        let encoded = move |s: &[f32]| match t {
            Transfer::Encoded => [s[0], s[1], s[2]],
            Transfer::Linear => [encode(s[0]), encode(s[1]), encode(s[2])],
        };
        Ok(match self.space {
            Space::Rgb => rgba.clone(),
            Space::Gray => convert(rgba, n, |s, o| {
                o[0] = match self.inks {
                    None => gray_of([s[0], s[1], s[2]], t),
                    // The gray channel of a duotone is always an encoded value.
                    Some(table) => table.gray(encoded(s)),
                }
            }),
            Space::Cmy => convert(rgba, n, |s, o| {
                let c = encoded(s);
                (0..3).for_each(|i| o[i] = 1.0 - c[i]);
            }),
            Space::Lab => convert(rgba, n, |s, o| {
                let linear = match t {
                    Transfer::Encoded => [decode(s[0]), decode(s[1]), decode(s[2])],
                    Transfer::Linear => [s[0], s[1], s[2]],
                };
                let lab = lab_from_linear(linear);
                o[0] = lab[0] / 100.0;
                o[1] = (lab[1] + 128.0) / 255.0;
                o[2] = (lab[2] + 128.0) / 255.0;
            }),
            Space::Cmyk => {
                let mut flat = Vec::with_capacity(rgba.data.len());
                for p in rgba.data.chunks_exact(4) {
                    let c = encoded(p);
                    flat.extend_from_slice(&[c[0], c[1], c[2], 1.0]);
                }
                let ink = Press::of(self.session).inks(&flat, self.depth)?;
                let mut out = Planes::new(rgba.w, rgba.h, n);
                for ((o, i), s) in out.data.chunks_exact_mut(n).zip(ink.chunks_exact(4)).zip(rgba.data.chunks_exact(4)) {
                    o[..4].copy_from_slice(i);
                    o[4] = s[3];
                }
                out
            }
            Space::Indexed => {
                let palette = self.palette.ok_or("The document has no color table")?;
                convert(rgba, n, |s, o| {
                    let c = encoded(s);
                    o[0] = palette.nearest([round8(c[0]), round8(c[1]), round8(c[2])]) as f32 / 255.0;
                })
            }
            Space::Bitmap => convert(rgba, n, |s, o| {
                let c = encoded(s);
                o[0] = if gray_of(c, Transfer::Encoded) >= 0.5 { 1.0 } else { 0.0 };
            }),
        })
    }

    /// Normalized native channels to RGBA pixels in the transfer curve of the document.
    pub fn to_rgba(&self, native: &Planes) -> Planes {
        let t = self.transfer();
        let out = move |encoded: [f32; 3], o: &mut [f32]| {
            for (o, v) in o.iter_mut().zip(encoded) {
                *o = if t == Transfer::Linear { decode(v) } else { v };
            }
        };
        match self.space {
            Space::Rgb => native.clone(),
            Space::Gray => convert(native, 4, |s, o| match self.inks {
                None => o[..3].fill(s[0]),
                Some(table) => out(table.rgb(s[0]), &mut o[..3]),
            }),
            Space::Cmy => convert(native, 4, |s, o| out([1.0 - s[0], 1.0 - s[1], 1.0 - s[2]], &mut o[..3])),
            Space::Cmyk => match Press::of(self.session).colors() {
                Ok(color) => convert(native, 4, |s, o| out(color(s), &mut o[..3])),
                // A press profile without the direction to RGB must not stop the canvas.
                Err(_) => convert(native, 4, |s, o| out([0, 1, 2].map(|c| (1.0 - s[c]) * (1.0 - s[3])), &mut o[..3])),
            },
            Space::Lab => convert(native, 4, |s, o| {
                let linear = linear_from_lab([s[0] * 100.0, s[1] * 255.0 - 128.0, s[2] * 255.0 - 128.0]);
                for (o, v) in o.iter_mut().zip(linear) {
                    *o = if t == Transfer::Linear { v } else { encode(v) };
                }
            }),
            Space::Indexed => convert(native, 4, |s, o| {
                let c = self.palette.map_or([0; 3], |p| p.color(round8(s[0])));
                (0..3).for_each(|i| o[i] = from8(c[i], t));
            }),
            Space::Bitmap => convert(native, 4, |s, o| o[..3].fill(if s[0] >= 0.5 { 1.0 } else { 0.0 })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::pixels::surface;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::studio5::color;

    #[test]
    fn lab_values_match_the_published_d50_values() {
        // Bradford-adapted sRGB primaries, from the standard ICC sRGB profile.
        let cases = [
            ([1.0, 1.0, 1.0], [100.0, 0.0, 0.0]),
            ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
            ([1.0, 0.0, 0.0], [54.29, 80.81, 69.89]),
            ([0.0, 1.0, 0.0], [87.82, -79.29, 80.99]),
            ([0.0, 0.0, 1.0], [29.57, 68.30, -112.03]),
        ];
        for (rgb, lab) in cases {
            let got = lab_from_linear(rgb);
            for i in 0..3 {
                assert!((got[i] - lab[i]).abs() < 0.06, "{rgb:?}: {got:?} instead of {lab:?}");
            }
        }
    }

    #[test]
    fn lab_and_rgb_are_inverse_functions() {
        for i in 0..4096usize {
            let rgb = [i % 16, i / 16 % 16, i / 256].map(|v| v as f32 / 15.0 * 1.2 - 0.1);
            let back = linear_from_lab(lab_from_linear(rgb));
            for c in 0..3 {
                assert!((back[c] - rgb[c]).abs() < 2e-5, "{rgb:?} {back:?}");
            }
        }
    }

    #[test]
    fn inks_and_colors_are_those_of_the_press_function() {
        let s = StudioSession::new_blank("t", 4, 4, Rgba8::white());
        let level = |i: usize| (i * 15) as u8;
        let codes: Vec<u8> = (0..18 * 18 * 18).flat_map(|i| [level(i / 324), level(i / 18 % 18), level(i % 18), 255]).collect();
        let ink = color::to_press_cmyk(&s, &surface(324, 18, codes.clone())).unwrap();
        let back = color::from_press_cmyk(&s, None, &ink).unwrap();
        for depth in [BitDepth::U8, BitDepth::U16, BitDepth::F32] {
            let t = Transfer::of(depth);
            let conv = Conversion { session: &s, space: Space::Cmyk, depth, inks: None, palette: None };
            let rgba = Planes {
                w: 324,
                h: 18,
                n: 4,
                data: codes.chunks_exact(4).flat_map(|p| [from8(p[0], t), from8(p[1], t), from8(p[2], t), 1.0]).collect(),
            };
            let native = conv.to_native(&rgba).unwrap();
            for (p, i) in native.data.chunks_exact(5).zip(ink.chunks_exact(4)) {
                assert!((0..4).all(|c| (p[c] * 255.0 - i[c] as f32).abs() <= 0.51), "{depth:?}: {p:?} and {i:?}");
            }
            let printed = Planes {
                w: 324,
                h: 18,
                n: 5,
                data: ink.chunks_exact(4).flat_map(|i| [i[0], i[1], i[2], i[3], 255].map(|v| v as f32 / 255.0)).collect(),
            };
            for (p, b) in conv.to_rgba(&printed).data.chunks_exact(4).zip(back.chunks_exact(4)) {
                let shown = [p[0], p[1], p[2]].map(|v| if t == Transfer::Linear { encode(v) } else { v });
                assert!((0..3).all(|c| (shown[c] * 255.0 - b[c] as f32).abs() <= 0.51), "{depth:?}: {p:?} and {b:?}");
            }
        }
        // The info panel gives the values of the conversion.
        for (c, i) in codes.chunks_exact(4).zip(ink.chunks_exact(4)).step_by(97) {
            let one = ink_of(&s, [c[0], c[1], c[2]].map(|v| v as f32 / 255.0)).unwrap();
            assert!((0..4).all(|k| (one[k] * 255.0 - i[k] as f32).abs() <= 0.51), "{one:?} and {i:?}");
        }
    }

    #[test]
    fn gray_uses_the_luminance_and_keeps_neutral_values() {
        for i in 0..=65535u32 {
            let v = i as f32 / 65535.0;
            assert_eq!(gray_of([v; 3], Transfer::Encoded), v);
        }
        // The luminance of pure green is 0.7152. The encoded gray value is 220 of 255.
        assert_eq!(round8(gray_of([0.0, 1.0, 0.0], Transfer::Encoded)), 220);
        assert!((gray_of([0.0, 1.0, 0.0], Transfer::Linear) - 0.7152).abs() < 1e-3);
    }

    #[test]
    fn integer_codes_survive_each_conversion() {
        for space in [Space::Gray, Space::Cmyk, Space::Lab, Space::Cmy] {
            let n = space.colors() + 1;
            let count = 65536 / 16;
            let codes: Vec<u16> = (0..count * n).map(|i| (i * 16 + i % 13) as u16).collect();
            let b = NativeBuffer { w: count as u32, h: 1, space, samples: Samples::U16(Arc::new(codes.clone())) };
            b.check().unwrap();
            let back = NativeBuffer::from_planes(&b.to_planes(), space, BitDepth::U16);
            assert_eq!(back, b, "{space:?}");
            let bytes: Vec<u8> = (0..256 * n).map(|i| (i / n) as u8).collect();
            let b8 = NativeBuffer { w: 256, h: 1, space, samples: Samples::U8(Arc::new(bytes)) };
            assert_eq!(b8.with_depth(BitDepth::U16).with_depth(BitDepth::U8), b8, "{space:?}");
            assert_eq!(b8.with_depth(BitDepth::F32).with_depth(BitDepth::U8), b8, "{space:?}");
            assert_eq!(b.with_depth(BitDepth::F32).with_depth(BitDepth::U16), b, "{space:?}");
            for ch in 0..n {
                assert_eq!(b8.with_depth(BitDepth::U16).plane_u16(ch), b8.plane_u16(ch));
                assert_eq!(b8.with_depth(BitDepth::U16).plane_u8(ch), b8.plane_u8(ch));
                assert_eq!(b8.with_depth(BitDepth::F32).plane_u16(ch), b8.plane_u16(ch));
            }
            assert!(b8.plane_u8(n).is_empty());
        }
    }

    #[test]
    fn a_black_ink_gives_the_gray_image_and_the_inverse_finds_the_gray_value() {
        let black = InkTable::new(&[Ink { name: "Black".into(), color: [0, 0, 0], curve: Vec::new() }]);
        for i in 0..=1000 {
            let g = i as f32 / 1000.0;
            assert!(black.rgb(g).iter().all(|c| (c - g).abs() < 1e-6));
        }
        let duo = InkTable::new(&[
            Ink { name: "Black".into(), color: [0, 0, 0], curve: vec![(0.0, 0.0), (0.5, 0.35), (1.0, 1.0)] },
            Ink { name: "Orange".into(), color: [230, 120, 20], curve: vec![(0.0, 0.0), (0.5, 0.6), (1.0, 0.8)] },
        ]);
        for i in 0..=200 {
            let g = i as f32 / 200.0;
            assert!((duo.gray(duo.rgb(g)) - g).abs() < 2e-3, "{g}");
        }
        assert_eq!(duo.rgb(1.0), [1.0; 3]);
    }

    #[test]
    fn a_curve_goes_through_its_points_without_overshoot() {
        let p = [(0.0, 0.0), (0.2, 0.6), (0.4, 0.6), (1.0, 1.0)];
        for (x, y) in p {
            assert!((curve_at(&p, x) - y).abs() < 1e-6);
        }
        let mut last = 0.0;
        for i in 0..=500 {
            let v = curve_at(&p, i as f32 / 500.0);
            assert!(v >= last - 1e-6 && v <= 1.0);
            last = v;
        }
        assert_eq!(curve_at(&[], 0.3), 0.3);
        assert_eq!(curve_at(&[(0.5, 0.2)], 0.9), 0.2);
        assert_eq!(curve_at(&[(0.5, 0.2), (0.5, 0.4)], 0.5), 0.2);
    }
}
