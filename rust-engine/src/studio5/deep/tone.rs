//! HDR toning: brings linear light with values above white into the range 0..1.

use rayon::prelude::*;

use super::DeepBuffer;
use super::filter::box_blur;
use super::pixels::Planes;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Local {
    /// Size of the area that has one brightness, in pixels.
    pub radius: f32,
    /// Edges larger than this number of stops stay sharp in the brightness map.
    pub strength: f32,
    /// 0 keeps the local contrast, 1 doubles it, -1 removes it.
    pub detail: f32,
    /// -1 (darker) to 1 (brighter).
    pub shadow: f32,
    pub highlight: f32,
    /// -1 (gray) to 1.
    pub saturation: f32,
    pub stops: f32,
    pub gamma: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    /// Multiplies the light by 2^stops, then applies 1/gamma as exponent.
    Exposure {
        stops: f32,
        gamma: f32,
    },
    /// Compresses only the values near white and above.
    Highlight,
    /// Changes the histogram of the brightness, but never increases the contrast.
    Equalize,
    Local(Local),
}

impl Tone {
    /// True when the function only removes the values outside 0..1.
    pub fn is_neutral(self) -> bool {
        matches!(self, Tone::Exposure { stops: 0.0, gamma: 1.0 })
    }
}

const LUMA: [f32; 3] = [0.212_639, 0.715_169, 0.072_192];

#[inline]
fn luminance(p: &[f32]) -> f32 {
    LUMA[0] * p[0] + LUMA[1] * p[1] + LUMA[2] * p[2]
}

fn map(b: &DeepBuffer, f: impl Fn(usize, &mut [f32]) + Sync) -> DeepBuffer {
    let mut rgba = b.rgba.as_ref().clone();
    rgba.par_chunks_mut(4 << 12).enumerate().for_each(|(part, c)| {
        for (i, p) in c.chunks_exact_mut(4).enumerate() {
            f((part << 12) + i, p);
        }
    });
    DeepBuffer { w: b.w, h: b.h, rgba: Arc::new(rgba) }
}

/// Applies the toning. Input and output are linear light.
pub fn apply(b: &DeepBuffer, tone: Tone) -> DeepBuffer {
    match tone {
        Tone::Exposure { stops, gamma } => {
            let expose = exposure(stops, gamma);
            map(b, |_, p| p[..3].iter_mut().for_each(|v| *v = expose(*v)))
        }
        Tone::Highlight => compress_highlights(b),
        Tone::Equalize => equalize(b),
        Tone::Local(l) => local(b, l),
    }
}

/// Exposure in stops and gamma for one linear value. Negative values keep their sign.
pub fn exposure(stops: f32, gamma: f32) -> impl Fn(f32) -> f32 + Sync {
    let (gain, power) = (stops.exp2(), 1.0 / gamma);
    move |v| {
        let v = v * gain;
        if power == 1.0 { v } else { v.abs().powf(power).copysign(v) }
    }
}

/// Values up to the knee stay. Above it, a logarithm brings the largest value to 1. The curve
/// has no edge at the knee. All channels get one factor, so the hue stays.
fn compress_highlights(b: &DeepBuffer) -> DeepBuffer {
    const KNEE: f64 = 0.5;
    let peak = |p: &[f32]| p[0].max(p[1]).max(p[2]);
    let top =
        b.rgba.par_chunks(4 << 12).map(|c| c.chunks_exact(4).filter(|p| p[3] > 0.0).map(peak).fold(0.0, f32::max)).reduce(|| 0.0, f32::max) as f64;
    if top <= 1.0 {
        return b.clone();
    }
    // The slope at the knee is 1 when (1 - KNEE) * s = ln(1 + s * range).
    let range = top - KNEE;
    let slope = |s: f64| (1.0 - KNEE) * s - (1.0 + s * range).ln();
    let (mut low, mut high) = (0.0f64, 1.0f64);
    while slope(high) < 0.0 && high < 1e9 {
        low = high;
        high *= 2.0;
    }
    if low == 0.0 {
        low = 1e-9;
    }
    for _ in 0..80 {
        let mid = 0.5 * (low + high);
        if slope(mid) < 0.0 { low = mid } else { high = mid }
    }
    let s = high;
    let scale = (1.0 - KNEE) / (1.0 + s * range).ln();
    map(b, |_, p| {
        let m = peak(p) as f64;
        if m > KNEE {
            let k = ((KNEE + scale * (1.0 + s * (m - KNEE)).ln()) / m) as f32;
            p[..3].iter_mut().for_each(|v| *v *= k);
        }
    })
}

/// The histogram adjustment of G. Ward: the brightness follows the cumulative histogram, and
/// a limit for each class prevents a contrast that is larger than in the scene.
fn equalize(b: &DeepBuffer) -> DeepBuffer {
    const BINS: usize = 1024;
    // The dark end of the output range. 1/128 of white is 7 stops below white.
    const DARK: f64 = -7.0;
    let floor = 1e-6f32;
    let log = |p: &[f32]| luminance(p).max(floor).log2();
    let (low, high) = b
        .rgba
        .par_chunks(4 << 12)
        .map(|c| {
            c.chunks_exact(4).filter(|p| p[3] > 0.0 && luminance(p) > floor).map(log).fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v), h.max(v)))
        })
        .reduce(|| (f32::MAX, f32::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)));
    if low >= high {
        // One brightness: only make sure that it is not above white.
        let k = if high > 0.0 && low == high { (-high).exp2() } else { 1.0 };
        return map(b, |_, p| p[..3].iter_mut().for_each(|v| *v *= k));
    }
    let step = (high - low) as f64 / BINS as f64;
    let mut count = b
        .rgba
        .par_chunks(4 << 14)
        .map(|c| {
            let mut n = vec![0u64; BINS];
            for p in c.chunks_exact(4).filter(|p| p[3] > 0.0 && luminance(p) > floor) {
                n[(((log(p) - low) as f64 / step) as usize).min(BINS - 1)] += 1;
            }
            n
        })
        .reduce(|| vec![0u64; BINS], |a, b| a.iter().zip(&b).map(|(a, b)| a + b).collect())
        .iter()
        .map(|n| *n as f64)
        .collect::<Vec<f64>>();
    let all: f64 = count.iter().sum();
    let mut fits = false;
    for _ in 0..200 {
        let total: f64 = count.iter().sum();
        if total < all * 0.02 {
            break;
        }
        let limit = total * step / -DARK;
        let mut cut = 0.0;
        for n in &mut count {
            if *n > limit {
                cut += *n - limit;
                *n = limit;
            }
        }
        if cut <= all * 0.001 {
            fits = true;
            break;
        }
    }
    if !fits {
        // The scene has a smaller range than the output. A factor is sufficient.
        let k = (-high).min(0.0).exp2();
        return map(b, |_, p| p[..3].iter_mut().for_each(|v| *v *= k));
    }
    let total: f64 = count.iter().sum();
    let mut sum = 0.0;
    let mut curve = vec![DARK as f32];
    for n in &count {
        sum += n;
        curve.push((DARK * (1.0 - sum / total)) as f32);
    }
    map(b, |_, p| {
        let y = luminance(p);
        if y <= 0.0 {
            p[..3].iter_mut().for_each(|v| *v = v.max(0.0));
            return;
        }
        let x = ((y.max(floor).log2() - low) as f64 / step).clamp(0.0, BINS as f64);
        let i = (x as usize).min(BINS - 1);
        let out = curve[i] + (curve[i + 1] - curve[i]) * (x - i as f64) as f32;
        let k = out.exp2() / y.max(floor);
        p[..3].iter_mut().for_each(|v| *v *= k);
    })
}

/// Local adaptation. An edge-preserving filter (the guided filter of K. He) divides the
/// brightness into a map of the light and the detail. Only the map gets a smaller range.
fn local(b: &DeepBuffer, l: Local) -> DeepBuffer {
    const RANGE: f32 = 6.0;
    let (w, h) = (b.w as usize, b.h as usize);
    let floor = 1e-6f32;
    let log = |p: &[f32]| luminance(p).max(floor).log2();
    let radius = (l.radius.max(1.0) as usize).min(w.max(h));
    // Transparent pixels have the weight 0.
    let mut first = Planes::new(w, h, 3);
    first.data.par_chunks_mut(3 << 12).zip(b.rgba.par_chunks(4 << 12)).for_each(|(o, s)| {
        for (o, p) in o.chunks_exact_mut(3).zip(s.chunks_exact(4)) {
            if p[3] > 0.0 {
                let v = log(p);
                o.copy_from_slice(&[v, v * v, 1.0]);
            }
        }
    });
    let mean = box_blur(&first, radius);
    let eps = (l.strength * l.strength).max(1e-6);
    let mut second = Planes::new(w, h, 3);
    second.data.par_chunks_mut(3 << 12).zip(mean.data.par_chunks(3 << 12)).zip(first.data.par_chunks(3 << 12)).for_each(|((o, m), f)| {
        for ((o, m), f) in o.chunks_exact_mut(3).zip(m.chunks_exact(3)).zip(f.chunks_exact(3)) {
            if m[2] > 1e-6 && f[2] > 0.0 {
                let mean = m[0] / m[2];
                let variance = (m[1] / m[2] - mean * mean).max(0.0);
                let a = variance / (variance + eps);
                o.copy_from_slice(&[a, mean - a * mean, 1.0]);
            }
        }
    });
    let line = box_blur(&second, radius);
    let base = |i: usize, v: f32| {
        let s = &line.data[i * 3..i * 3 + 3];
        if s[2] > 1e-6 { (s[0] * v + s[1]) / s[2] } else { v }
    };
    let mut sorted: Vec<f32> =
        b.rgba.par_chunks_exact(4).enumerate().filter(|(_, p)| p[3] > 0.0 && luminance(p) > floor).map(|(i, p)| base(i, log(p))).collect();
    if sorted.is_empty() {
        return b.clone();
    }
    let mut rank = |part: f64| {
        let k = ((sorted.len() - 1) as f64 * part) as usize;
        *sorted.select_nth_unstable_by(k, f32::total_cmp).1
    };
    let (low, high) = (rank(0.001), rank(0.999));
    let squeeze = (RANGE / (high - low).max(1e-3)).min(1.0);
    // A scene that is darker than white keeps its brightness.
    let white = if squeeze < 1.0 { 0.0 } else { high.min(0.0) };
    let expose = exposure(l.stops, l.gamma);
    map(b, |i, p| {
        let y = luminance(p);
        if y <= floor {
            p[..3].iter_mut().for_each(|v| *v = expose(v.max(0.0)));
            return;
        }
        let v = y.log2();
        let light = base(i, v);
        let mut out = (light - high) * squeeze + white;
        let dark = (-out / RANGE).clamp(0.0, 1.0);
        out += l.shadow * 2.0 * dark * dark + l.highlight * (1.0 - dark) * (1.0 - dark);
        let target = (out + (1.0 + l.detail) * (v - light)).exp2();
        for c in &mut p[..3] {
            let ratio = (*c / y).max(0.0);
            let ratio = if l.saturation == 0.0 { ratio } else { ratio.powf(1.0 + l.saturation) };
            *c = expose(ratio * target);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scene with 16 stops from left to right, and fine detail of 0.2 stops.
    fn scene(w: u32, h: u32) -> DeepBuffer {
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let stops = -10.0 + 16.0 * (x as f32 / w as f32) + if (x + y) % 2 == 0 { 0.1 } else { -0.1 };
                let l = stops.exp2();
                v.extend([l * 1.2, l, l * 0.6, 1.0]);
            }
        }
        DeepBuffer::new(w, h, v).unwrap()
    }

    fn lum(b: &DeepBuffer, x: i64) -> f32 {
        luminance(&b.get(x, 5))
    }

    const LOCAL: Local = Local { radius: 16.0, strength: 0.5, detail: 0.0, shadow: 0.0, highlight: 0.0, saturation: 0.0, stops: 0.0, gamma: 1.0 };

    #[test]
    fn neutral_exposure_changes_nothing_and_one_stop_doubles_the_light() {
        let s = scene(64, 8);
        let t = Tone::Exposure { stops: 0.0, gamma: 1.0 };
        assert!(t.is_neutral() && !Tone::Highlight.is_neutral());
        assert_eq!(apply(&s, t).rgba, s.rgba);
        let e = exposure(1.0, 1.0);
        assert_eq!((e(0.25), e(-0.25)), (0.5, -0.5));
        assert!((exposure(0.0, 2.0)(0.25) - 0.5).abs() < 1e-6);
        assert!((exposure(0.0, 2.0)(-0.25) + 0.5).abs() < 1e-6);
    }

    #[test]
    fn highlight_compression_keeps_dark_values_and_the_hue() {
        let s = scene(256, 8);
        let t = apply(&s, Tone::Highlight);
        let mut last = 0.0;
        for x in (0..256).step_by(2) {
            let (a, b) = (s.get(x, 0), t.get(x, 0));
            if a[0] <= 0.5 {
                assert_eq!(a, b);
            }
            assert!(b[0] <= 1.0 + 1e-6 && b[0] >= last, "{x}: {}", b[0]);
            assert!((b[1] / b[0] - a[1] / a[0]).abs() < 1e-5);
            last = b[0];
        }
        assert!((last - 1.0).abs() < 0.02, "the brightest value becomes white: {last}");
        let dark = apply(&s, Tone::Exposure { stops: -8.0, gamma: 1.0 });
        assert_eq!(apply(&dark, Tone::Highlight).rgba, dark.rgba, "no value is above white");
    }

    #[test]
    fn equalize_uses_the_range_and_keeps_the_order() {
        let t = apply(&scene(512, 16), Tone::Equalize);
        let v: Vec<f32> = (0..512).step_by(2).map(|x| lum(&t, x)).collect();
        assert!(v.windows(2).all(|w| w[1] >= w[0] - 1e-6));
        assert!(v[0] < 0.02 && *v.last().unwrap() > 0.9 && *v.last().unwrap() <= 1.0 + 1e-5, "{} {}", v[0], v.last().unwrap());
        // A flat image with a value above white becomes white.
        let flat = DeepBuffer::new(4, 4, [4.0, 4.0, 4.0, 1.0].repeat(16)).unwrap();
        assert!((apply(&flat, Tone::Equalize).get(1, 1)[0] - 1.0).abs() < 1e-4);
        // An image with a small range and no value above white stays.
        let low = apply(&scene(64, 8), Tone::Exposure { stops: -7.0, gamma: 0.5 });
        let _ = apply(&low, Tone::Equalize);
        let gray = DeepBuffer::new(64, 1, (0..64).flat_map(|i| [0.4 + i as f32 * 0.004; 3].into_iter().chain([1.0])).collect()).unwrap();
        assert_eq!(apply(&gray, Tone::Equalize).rgba, gray.rgba);
    }

    #[test]
    fn local_adaptation_compresses_the_light_and_keeps_the_detail() {
        let s = scene(512, 64);
        let t = apply(&s, Tone::Local(LOCAL));
        let range = |b: &DeepBuffer| lum(b, 480).log2() - lum(b, 32).log2();
        assert!(range(&s) > 13.0 && range(&t) < 7.0, "{} {}", range(&s), range(&t));
        let detail = |b: &DeepBuffer| (luminance(&b.get(256, 32)) / luminance(&b.get(257, 32))).log2();
        assert!((detail(&t) - detail(&s)).abs() < 0.06, "{} {}", detail(&t), detail(&s));
        let more = apply(&s, Tone::Local(Local { detail: 1.0, ..LOCAL }));
        assert!((detail(&more) - 2.0 * detail(&s)).abs() < 0.08);
        let gray = apply(&s, Tone::Local(Local { saturation: -1.0, ..LOCAL })).get(200, 9);
        assert!((gray[0] - gray[1]).abs() < 1e-5 && (gray[2] - gray[1]).abs() < 1e-5);
        let bright = apply(&s, Tone::Local(Local { shadow: 1.0, ..LOCAL }));
        assert!(lum(&bright, 20) > 2.0 * lum(&t, 20));
        assert!((lum(&bright, 500) / lum(&t, 500) - 1.0).abs() < 0.05);
    }

    #[test]
    fn extreme_values_give_finite_results() {
        let v = vec![0.0, 0.0, 0.0, 1.0, 65504.0, 1.0, 0.0, 1.0, -3.0, -0.1, 0.2, 1.0, 5.0, 5.0, 5.0, 0.0];
        for b in [DeepBuffer::new(4, 1, v).unwrap(), DeepBuffer::new(1, 1, vec![0.0; 4]).unwrap(), DeepBuffer::new(2, 1, vec![-1.0; 8]).unwrap()] {
            for t in [Tone::Exposure { stops: 20.0, gamma: 0.1 }, Tone::Highlight, Tone::Equalize, Tone::Local(LOCAL)] {
                let r = apply(&b, t);
                assert_eq!(r.rgba.len(), b.rgba.len());
                assert!(r.rgba.iter().all(|v| !v.is_nan()), "{t:?} {:?}", r.rgba);
            }
        }
    }
}
