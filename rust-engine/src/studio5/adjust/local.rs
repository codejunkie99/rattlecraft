//! Adjustments that read more than one pixel: Shadows/Highlights, HDR Toning, Match Color,
//! Replace Color, color grading, Dehaze, Clarity and Texture.
//!
//! The functions work on encoded values in 32-bit floating point and do not change the alpha.

use rayon::prelude::*;

use super::curve::{Curve, Interpolation, Spline};
use super::tone::*;
use crate::rt_core::raster::Surface;

/// Straight RGBA pixels in floating point.
#[derive(Clone)]
pub struct FloatImage {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<f32>,
}

impl FloatImage {
    pub fn from_surface(s: &Surface) -> Self {
        Self { w: s.w as usize, h: s.h as usize, rgba: s.data.par_iter().map(|&v| UNIT[v as usize]).collect() }
    }

    pub fn to_surface(&self) -> Surface {
        let mut s = Surface::blank(self.w as u32, self.h as u32);
        s.data = self.rgba.par_iter().map(|&v| to_byte(v)).collect();
        s
    }

    /// Changes the color of each visible pixel. The function gets the index of the pixel.
    pub fn map(&mut self, f: impl Fn(usize, [f32; 3]) -> [f32; 3] + Sync) {
        self.rgba.par_chunks_exact_mut(4).enumerate().for_each(|(i, p)| {
            if p[3] > 0.0 {
                [p[0], p[1], p[2]] = f(i, [p[0], p[1], p[2]]);
            }
        });
    }

    /// One value for each pixel. A transparent pixel gives `empty`.
    fn plane(&self, empty: f32, f: impl Fn([f32; 3]) -> f32 + Sync) -> Vec<f32> {
        self.rgba.par_chunks_exact(4).map(|p| if p[3] > 0.0 { f([p[0], p[1], p[2]]) } else { empty }).collect()
    }

    fn luminosity(&self) -> Vec<f32> {
        // The mean luminosity in transparent areas prevents halos at the edge of a layer.
        let (sum, n) = self
            .rgba
            .par_chunks_exact(4)
            .filter(|p| p[3] > 0.0)
            .map(|p| (luma([p[0], p[1], p[2]]) as f64, 1u64))
            .reduce(|| (0.0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        self.plane((sum / n.max(1) as f64) as f32, luma)
    }
}

// --- Filters for planes ------------------------------------------------------------------

fn transpose(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0; src.len()];
    if w > 0 && h > 0 {
        out.par_chunks_exact_mut(h).enumerate().for_each(|(x, col)| {
            for (y, v) in col.iter_mut().enumerate() {
                *v = src[y * w + x];
            }
        });
    }
    out
}

/// The mean of 2r + 1 values in each row. The edge values repeat outside the image.
fn box_rows(src: &[f32], w: usize, r: usize) -> Vec<f32> {
    let mut out = vec![0.0; src.len()];
    if w == 0 || r == 0 {
        return src.to_vec();
    }
    let k = 1.0 / (2 * r + 1) as f64;
    out.par_chunks_exact_mut(w).zip(src.par_chunks_exact(w)).for_each(|(o, s)| {
        let at = |i: isize| s[i.clamp(0, w as isize - 1) as usize] as f64;
        let r = r as isize;
        let mut sum: f64 = (-r..=r).map(at).sum();
        for (x, v) in o.iter_mut().enumerate() {
            *v = (sum * k) as f32;
            sum += at(x as isize + r + 1) - at(x as isize - r);
        }
    });
    out
}

/// A box filter in both directions.
fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let r = r.min(w.max(h));
    transpose(&box_rows(&transpose(&box_rows(src, w, r), w, h), h, r), h, w)
}

/// Three box filters, which are near a Gauss filter.
fn blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let third = r.div_ceil(2).max(1);
    (0..2).fold(box_blur(src, w, h, third), |p, _| box_blur(&p, w, h, third))
}

/// Guided filter: it removes small details and keeps strong edges. `e` is the variance of a
/// detail that the filter removes.
fn guided(p: &[f32], guide: &[f32], w: usize, h: usize, r: usize, e: f32) -> Vec<f32> {
    let product = |a: &[f32], b: &[f32]| -> Vec<f32> { a.par_iter().zip(b).map(|(x, y)| x * y).collect() };
    let (mp, mi) = (box_blur(p, w, h, r), box_blur(guide, w, h, r));
    let (cross, square) = (box_blur(&product(p, guide), w, h, r), box_blur(&product(guide, guide), w, h, r));
    let a: Vec<f32> = (0..p.len()).into_par_iter().map(|i| (cross[i] - mp[i] * mi[i]) / ((square[i] - mi[i] * mi[i]).max(0.0) + e)).collect();
    let b: Vec<f32> = (0..p.len()).into_par_iter().map(|i| mp[i] - a[i] * mi[i]).collect();
    let (ma, mb) = (box_blur(&a, w, h, r), box_blur(&b, w, h, r));
    (0..p.len()).into_par_iter().map(|i| ma[i] * guide[i] + mb[i]).collect()
}

/// Gives a color a new luminosity. The ratio of the channels stays where the range permits it.
fn relight(c: [f32; 3], from: f32, to: f32) -> [f32; 3] {
    let to = to.clamp(0.0, 1.0);
    if from <= 1e-4 {
        return [to; 3];
    }
    clip_color(c.map(|v| v * to / from), to)
}

/// The tone at a percentage of the sorted values.
fn percentile(values: &[f32], percent: f32) -> f32 {
    let mut bins = vec![0u64; 4096];
    values.iter().for_each(|v| bins[((v * 4095.0) as usize).min(4095)] += 1);
    let limit = values.len() as f64 * percent as f64 / 100.0;
    let mut sum = 0;
    for (i, n) in bins.iter().enumerate() {
        sum += n;
        if sum as f64 > limit {
            return i as f32 / 4095.0;
        }
    }
    1.0
}

// --- Adjustments ---------------------------------------------------------------------------

/// All amounts are fractions: 1 is 100 percent.
#[derive(Clone, Copy, Debug)]
pub struct ShadowsHighlights {
    pub shadow_amount: f32,
    pub shadow_tone: f32,
    pub shadow_radius: usize,
    pub highlight_amount: f32,
    pub highlight_tone: f32,
    pub highlight_radius: usize,
    pub color: f32,
    pub midtone_contrast: f32,
    /// Percentages of the pixels that become black or white.
    pub black_clip: f32,
    pub white_clip: f32,
}

pub fn shadows_highlights(img: &mut FloatImage, o: ShadowsHighlights) {
    if o.shadow_amount == 0.0 && o.highlight_amount == 0.0 && o.midtone_contrast == 0.0 {
        return;
    }
    let y = img.luminosity();
    let base = |r: usize| guided(&y, &y, img.w, img.h, r, 0.01);
    let shadows = base(o.shadow_radius);
    let lights = if o.highlight_radius == o.shadow_radius { shadows.clone() } else { base(o.highlight_radius) };
    let tone = |i: usize| {
        let ws = o.shadow_amount * smoothstep(o.shadow_tone.max(0.01), 0.0, shadows[i]);
        let wh = o.highlight_amount * smoothstep(1.0 - o.highlight_tone.max(0.01), 1.0, lights[i]);
        let v = y[i].clamp(0.0, 1.0);
        let v = v.powf(1.0 / (1.0 + 2.0 * ws));
        let v = 1.0 - (1.0 - v).powf(1.0 / (1.0 + 2.0 * wh));
        (v + o.midtone_contrast * 2.0 * v * (1.0 - v) * (2.0 * v - 1.0), ws + wh)
    };
    let new: Vec<(f32, f32)> = (0..y.len()).into_par_iter().map(tone).collect();
    // A clip percentage above the default moves the end points inward.
    let (mut low, mut high) = (0.0, 1.0);
    if o.black_clip > 0.01 || o.white_clip > 0.01 {
        let v: Vec<f32> = new.iter().map(|v| v.0).collect();
        low = (percentile(&v, o.black_clip) - percentile(&v, 0.01)).clamp(0.0, 0.45);
        high = 1.0 - (percentile(&v, 99.99) - percentile(&v, 100.0 - o.white_clip)).clamp(0.0, 0.45);
    }
    img.map(|i, c| {
        let (v, w) = new[i];
        let v = ((v - low) / (high - low)).clamp(0.0, 1.0);
        let out = relight(c, y[i], v);
        clip_color(lerp3([v; 3], out, 1.0 + o.color * w), v)
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HdrMethod {
    ExposureGamma { exposure: f32, gamma: f32 },
    HighlightCompression,
    EqualizeHistogram,
    LocalAdaptation { radius: usize, strength: f32, gamma: f32, exposure: f32, detail: f32, shadow: f32, highlight: f32 },
}

pub const HDR_METHODS: [&str; 4] = ["localAdaptation", "exposureAndGamma", "highlightCompression", "equalizeHistogram"];

pub fn hdr_toning(img: &mut FloatImage, method: HdrMethod, vibrance: f32, saturation: f32) {
    let t = transfer();
    let y = img.luminosity();
    match method {
        HdrMethod::ExposureGamma { exposure, gamma } => {
            let (gain, p) = (exposure.exp2(), 1.0 / gamma);
            img.map(|_, c| c.map(|v| t.encode((t.decode(v.max(0.0)) * gain).powf(p))));
        }
        HdrMethod::HighlightCompression => {
            // Extended Reinhard: the brightest value becomes white, and the shadows get lighter.
            let white = y.iter().fold(0.0f32, |m, v| m.max(t.decode(*v))).max(1e-4);
            img.map(|i, c| {
                let l = t.decode(y[i].max(0.0));
                let new = l * 1.6 * (1.0 + l * 1.6 / (white * 1.6).powi(2)) / (1.0 + l * 1.6);
                let top = white * 1.6 * (1.0 + 1.0 / (white * 1.6)) / (1.0 + white * 1.6);
                relight(c, y[i], t.encode(new / top))
            });
        }
        HdrMethod::EqualizeHistogram => {
            let mut bins = vec![0.0f64; 4097];
            y.iter().for_each(|v| bins[1 + ((v * 4095.0) as usize).min(4095)] += 1.0);
            // A limit for each tone keeps the contrast below a factor of 4.
            let limit = y.len() as f64 / 4096.0 * 4.0;
            bins.iter_mut().for_each(|n| *n = n.min(limit));
            for i in 1..bins.len() {
                bins[i] += bins[i - 1];
            }
            let total = bins[4096].max(1.0);
            img.map(|i, c| {
                let p = (y[i].clamp(0.0, 1.0) * 4096.0).min(4095.999);
                let k = p as usize;
                relight(c, y[i], ((bins[k] + (bins[k + 1] - bins[k]) * (p - k as f32) as f64) / total) as f32)
            });
        }
        HdrMethod::LocalAdaptation { radius, strength, gamma, exposure, detail, shadow, highlight } => {
            // The base has the large differences of light. The details are the rest.
            let log: Vec<f32> = y.par_iter().map(|v| t.decode(v.max(0.0)).max(1e-5).log2()).collect();
            let base = guided(&log, &log, img.w, img.h, radius, 0.2 + strength);
            let k = 1.0 / gamma;
            img.map(|i, c| {
                let (b, d) = (base[i], log[i] - base[i]);
                let e = b.exp2().min(1.0);
                let local = shadow * 1.5 * (1.0 - e).powi(2) + highlight * 1.5 * e;
                let new = (b * k + exposure + local + d * (1.0 + detail)).exp2();
                relight(c, y[i], t.encode(new))
            });
        }
    }
    if vibrance != 0.0 || saturation != 0.0 {
        img.map(|_, c| {
            let (l, d) = (luma(c), max3(c) - min3(c));
            let k = (1.0 + saturation) * (1.0 + vibrance * (1.0 - d.min(1.0)));
            clip_color(c.map(|v| l + (v - l) * k), l.clamp(0.0, 1.0))
        });
    }
}

/// Mean and standard deviation of the three Oklab channels.
pub type ColorStats = [[f32; 2]; 3];

pub fn color_stats(img: &FloatImage, keep: impl Fn(usize) -> bool + Sync) -> Option<ColorStats> {
    let t = transfer();
    let zero = || ([0.0f64; 3], [0.0f64; 3], 0.0f64);
    let (s, q, n) = img
        .rgba
        .par_chunks_exact(4)
        .enumerate()
        .filter(|(i, p)| p[3] > 0.0 && keep(*i))
        .fold(zero, |mut a, (_, p)| {
            let c = linear_to_oklab(t.decode3([p[0], p[1], p[2]]));
            for k in 0..3 {
                a.0[k] += c[k] as f64;
                a.1[k] += (c[k] * c[k]) as f64;
            }
            a.2 += 1.0;
            a
        })
        .reduce(zero, |a, b| (std::array::from_fn(|k| a.0[k] + b.0[k]), std::array::from_fn(|k| a.1[k] + b.1[k]), a.2 + b.2));
    (n > 0.0).then(|| std::array::from_fn(|k| [(s[k] / n) as f32, (q[k] / n - (s[k] / n).powi(2)).max(0.0).sqrt() as f32]))
}

/// Gives the image the color statistics of a source. `luminance` and `intensity` are factors.
pub fn match_color(img: &mut FloatImage, own: ColorStats, source: Option<ColorStats>, luminance: f32, intensity: f32, fade: f32, neutralize: bool) {
    let t = transfer();
    let target = source.unwrap_or(own);
    let scale: [f32; 3] = std::array::from_fn(|k| if own[k][1] > 1e-4 { (target[k][1] / own[k][1]).clamp(0.1, 8.0) } else { 1.0 });
    let center = if neutralize { [target[0][0], 0.0, 0.0] } else { [target[0][0], target[1][0], target[2][0]] };
    img.map(|_, c| {
        let q = linear_to_oklab(t.decode3(c));
        let m: [f32; 3] = std::array::from_fn(|k| (q[k] - own[k][0]) * scale[k] + center[k]);
        let out = oklab_to_linear([(m[0] * luminance).clamp(0.0, 1.0), m[1] * intensity, m[2] * intensity]);
        let out = t.encode3(out.map(|v| v.max(0.0)));
        let l = luma(out).clamp(0.0, 1.0);
        lerp3(clip_color(out, l), c, fade)
    });
}

/// Changes the colors near `target`. `fuzziness` is the largest distance with an effect.
pub fn replace_color(img: &mut FloatImage, target: [f32; 3], fuzziness: f32, hue: f32, saturation: f32, lightness: f32) {
    let weight = replace_weight(target, fuzziness);
    img.map(|_, c| {
        let w = weight(c);
        if w <= 0.0 {
            return c;
        }
        let [h, s, l] = rgb_to_hsl(c.map(|v| v.clamp(0.0, 1.0)));
        let s = if saturation > 0.0 { (s / (1.0 - saturation).max(1e-3)).min(1.0) } else { s * (1.0 + saturation) };
        let out = hsl_to_rgb(h + hue, s, l);
        lerp3(c, lerp3(out, [if lightness > 0.0 { 1.0 } else { 0.0 }; 3], lightness.abs()), w)
    });
}

/// The selection of Replace Color: 1 at the target color and 0 at the distance `fuzziness`.
pub fn replace_weight(target: [f32; 3], fuzziness: f32) -> impl Fn([f32; 3]) -> f32 {
    move |c| {
        let d = (0..3).map(|i| (c[i] - target[i]).abs()).fold(0.0, f32::max);
        if fuzziness <= 0.0 { if d < 0.002 { 1.0 } else { 0.0 } } else { (1.0 - d / fuzziness).max(0.0) }
    }
}

/// One color wheel: hue in degrees, saturation and luminance as fractions.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wheel {
    pub hue: f32,
    pub saturation: f32,
    pub luminance: f32,
}

/// Color grading. The wheels are shadows, midtones, highlights and global. A higher `blending`
/// (0..1) makes wider transitions. A positive `balance` (-1..1) gives more weight to highlights.
pub fn color_grading(img: &mut FloatImage, wheels: [Wheel; 4], blending: f32, balance: f32) {
    // The shift of a wheel has no luminosity, so it changes only the color.
    let shift = wheels.map(|w| {
        let c = hsl_to_rgb(w.hue, 1.0, 0.5);
        let l = luma(c);
        c.map(|v| (v - l) * w.saturation * 0.5)
    });
    let width = 0.1 + 0.4 * blending;
    let (dark, light) = (0.33 - 0.25 * balance, 0.67 - 0.25 * balance);
    img.map(|_, c| {
        let y = luma(c).clamp(0.0, 1.0);
        let s = 1.0 - smoothstep(dark - width, dark + width, y);
        let h = smoothstep(light - width, light + width, y);
        let w = [s * (1.0 - h), (1.0 - s) * (1.0 - h), h, 1.0];
        // The effect goes to zero at black and white, so both stay clean.
        let room = (4.0 * y * (1.0 - y)).sqrt();
        let mut out = c;
        let mut lum = 0.0;
        for k in 0..4 {
            (0..3).for_each(|i| out[i] += w[k] * room * shift[k][i]);
            lum += w[k] * wheels[k].luminance;
        }
        let l = (y + lum * 0.5 * room).clamp(0.0, 1.0);
        set_luma(out, l)
    });
}

/// Removes haze (positive) or adds haze (negative). `amount` is a fraction from -1 to 1.
pub fn dehaze(img: &mut FloatImage, amount: f32) {
    if amount == 0.0 || img.w == 0 || img.h == 0 {
        return;
    }
    let (w, h) = (img.w, img.h);
    let radius = (w.max(h) / 60).clamp(2, 60);
    // Dark channel prior: a part without haze has a dark channel near each pixel.
    let dark = min_filter(&img.plane(1.0, min3), w, h, radius);
    let seen: Vec<f32> = img.rgba.chunks_exact(4).zip(&dark).filter(|(p, _)| p[3] > 0.0).map(|(_, d)| *d).collect();
    let level = percentile(&seen, 99.9);
    let (sum, n) = img
        .rgba
        .chunks_exact(4)
        .zip(&dark)
        .filter(|(p, d)| p[3] > 0.0 && **d >= level - 1e-3)
        .fold(([0.0f64; 3], 0u32), |a, (p, _)| (std::array::from_fn(|k| a.0[k] + p[k] as f64), a.1 + 1));
    let air = if n > 0 { sum.map(|v| (v / n as f64).clamp(0.3, 1.0) as f32) } else { [1.0; 3] };
    if amount < 0.0 {
        let k = -amount * 0.7;
        img.map(|_, c| lerp3(c, air, k));
        return;
    }
    let y = img.luminosity();
    let veil: Vec<f32> = dark.par_iter().map(|d| (d / min3(air)).min(1.0)).collect();
    let veil = guided(&veil, &y, w, h, radius * 3, 1e-3);
    img.map(|i, c| {
        let t = (1.0 - 0.95 * amount * veil[i].clamp(0.0, 1.0)).max(0.15);
        std::array::from_fn(|k| ((c[k] - air[k]) / t + air[k]).clamp(0.0, 1.0))
    });
}

/// The smallest value in a square around each pixel.
fn min_filter(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let rows = |p: &[f32], w: usize| -> Vec<f32> {
        let mut out = vec![0.0; p.len()];
        out.par_chunks_exact_mut(w).zip(p.par_chunks_exact(w)).for_each(|(o, s)| {
            // Van Herk: one minimum from the left and one from the right in each block.
            let k = 2 * r + 1;
            let at = |i: usize| if i < r || i - r >= w { f32::MAX } else { s[i - r] };
            let n = w + 2 * r;
            let (mut left, mut right) = (vec![0.0f32; n], vec![0.0f32; n]);
            for i in 0..n {
                left[i] = if i % k == 0 { at(i) } else { left[i - 1].min(at(i)) };
            }
            for i in (0..n).rev() {
                right[i] = if i == n - 1 || i % k == k - 1 { at(i) } else { right[i + 1].min(at(i)) };
            }
            for (x, v) in o.iter_mut().enumerate() {
                *v = right[x].min(left[x + 2 * r]);
            }
        });
        out
    };
    transpose(&rows(&transpose(&rows(src, w), w, h), h), h, w)
}

/// Local contrast of the midtones with a large radius. `amount` is a fraction from -1 to 1.
pub fn clarity(img: &mut FloatImage, amount: f32) {
    let radius = (img.w.max(img.h) / 40).clamp(4, 120);
    detail(img, amount, |y, w, h| {
        let base = guided(y, y, w, h, radius, 0.02);
        (0..y.len()).into_par_iter().map(|i| (y[i] - base[i]) * 1.4).collect()
    });
}

/// Contrast of the medium details. Very small details, which are often noise, stay.
pub fn texture(img: &mut FloatImage, amount: f32) {
    let radius = (img.w.max(img.h) / 400).clamp(2, 12);
    detail(img, amount, |y, w, h| {
        let (fine, coarse) = (box_blur(y, w, h, 1), blur(y, w, h, radius * 2));
        (0..y.len()).into_par_iter().map(|i| (fine[i] - coarse[i]).clamp(-0.12, 0.12) * 1.5).collect()
    });
}

/// Adds a part of the luminosity detail that `band` returns.
fn detail(img: &mut FloatImage, amount: f32, band: impl Fn(&[f32], usize, usize) -> Vec<f32>) {
    if amount == 0.0 || img.w == 0 || img.h == 0 {
        return;
    }
    let y = img.luminosity();
    let d = band(&y, img.w, img.h);
    img.map(|i, c| {
        let v = y[i].clamp(0.0, 1.0);
        // Less effect near black and white, so that no detail clips there.
        let mask = 1.0 - (2.0 * v - 1.0).powi(4);
        relight(c, y[i], v + amount * d[i] * mask)
    });
}

/// The tone curve of HDR Toning for the final values.
pub fn tone_curve(img: &mut FloatImage, curve: &Curve) {
    if !curve.is_neutral() {
        let s = Spline::new(curve, Interpolation::Natural);
        img.map(|_, c| c.map(|v| s.eval(v)));
    }
}
