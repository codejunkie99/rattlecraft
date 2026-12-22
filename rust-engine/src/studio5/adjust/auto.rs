//! Automatic settings: histograms, Auto Tone, Auto Contrast, Auto Color and point samples.

use rayon::prelude::*;

use super::model::*;
use super::tone::{UNIT, luma, to_byte, unit3};
use crate::rt_core::raster::Surface;

/// Pixel counts of an image. Transparent pixels and pixels outside the selection do not count.
///
/// The tables are on the heap: the parallel loop moves this value many times, and the stack of a worker thread has only 2 MB.
#[derive(Clone)]
pub struct Histogram {
    /// Luminosity, red, green, blue.
    pub counts: Box<[[u64; 256]; 4]>,
    /// The sum of red, green and blue for each luminosity.
    sums: Box<[[u64; 3]; 256]>,
    pub total: u64,
}

impl Histogram {
    /// `keep` selects the pixels by their position in the surface.
    pub fn new(s: &Surface, keep: impl Fn(u32, u32) -> bool + Sync) -> Self {
        let empty = || Self { counts: Box::new([[0; 256]; 4]), sums: Box::new([[0; 3]; 256]), total: 0 };
        let row_bytes = (s.w as usize * 4).max(4);
        let row = |mut h: Self, (y, row): (usize, &[u8])| {
            for (x, p) in row.chunks_exact(4).enumerate() {
                if p[3] == 0 || !keep(x as u32, y as u32) {
                    continue;
                }
                let l = to_byte(luma(unit3([p[0], p[1], p[2]]))) as usize;
                h.counts[0][l] += 1;
                for c in 0..3 {
                    h.counts[c + 1][p[c] as usize] += 1;
                    h.sums[l][c] += p[c] as u64;
                }
                h.total += 1;
            }
            h
        };
        let join = |mut a: Self, b: Self| {
            a.counts.iter_mut().flatten().zip(b.counts.iter().flatten()).for_each(|(x, y)| *x += y);
            a.sums.iter_mut().flatten().zip(b.sums.iter().flatten()).for_each(|(x, y)| *x += y);
            a.total += b.total;
            a
        };
        s.data.par_chunks_exact(row_bytes).enumerate().fold(empty, row).reduce(empty, join)
    }

    /// The first tone with more than `clip` percent of the pixels at or below it.
    fn low(&self, c: usize, clip: f32) -> i32 {
        let limit = self.total as f64 * clip as f64 / 100.0;
        let mut sum = 0;
        for (i, n) in self.counts[c].iter().enumerate() {
            sum += n;
            if sum as f64 > limit {
                return i as i32;
            }
        }
        0
    }

    /// The last tone with more than `clip` percent of the pixels at or above it.
    fn high(&self, c: usize, clip: f32) -> i32 {
        let limit = self.total as f64 * clip as f64 / 100.0;
        let mut sum = 0;
        for (i, n) in self.counts[c].iter().enumerate().rev() {
            sum += n;
            if sum as f64 > limit {
                return i as i32;
            }
        }
        255
    }

    /// The mean color of the pixels with a luminosity in a range.
    fn mean(&self, range: std::ops::RangeInclusive<usize>) -> Option<[f32; 3]> {
        let n: u64 = self.counts[0][range.clone()].iter().sum();
        let sum = self.sums[range].iter().fold([0; 3], |a, b| [a[0] + b[0], a[1] + b[1], a[2] + b[2]]);
        (n > 0).then(|| sum.map(|v| v as f32 / n as f32))
    }
}

/// The algorithms of the Auto options in Levels and Curves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoMode {
    /// The same change for all channels. The colors stay (Auto Contrast).
    Monochromatic,
    /// Each channel uses its complete range (Auto Tone).
    PerChannel,
    /// The mean dark color and the mean light color become neutral (Auto Color).
    DarkLight,
    /// Monochromatic, and the median tone moves toward the middle gray.
    BrightnessContrast,
}

/// The names of the modes in commands. The first name means no automatic change.
pub const MODES: [&str; 5] = ["off", "monochromatic", "perChannel", "darkLight", "brightnessContrast"];

impl AutoMode {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "monochromatic" => Self::Monochromatic,
            "perChannel" => Self::PerChannel,
            "darkLight" => Self::DarkLight,
            "brightnessContrast" => Self::BrightnessContrast,
            _ => return None,
        })
    }
}

/// The options of an automatic adjustment.
#[derive(Clone, Copy, Debug)]
pub struct AutoOptions {
    pub mode: AutoMode,
    /// The percentage of the darkest and of the lightest pixels that can lose their detail.
    pub clip_shadows: f32,
    pub clip_highlights: f32,
    /// Moves the mean midtone to a neutral gray.
    pub snap_midtones: bool,
}

/// The Levels for a histogram. An image with only one tone gives neutral values.
pub fn levels(h: &Histogram, o: AutoOptions) -> Levels {
    let mut out = Levels::default();
    if h.total == 0 {
        return out;
    }
    let ends = |c: usize| (h.low(c, o.clip_shadows), h.high(c, o.clip_highlights));
    // An image with one tone has no contrast. A change would only replace its color.
    if (1..4).all(|c| ends(c).1 <= ends(c).0) {
        return out;
    }
    let mut set = |c: usize, (low, high): (i32, i32)| {
        if high > low && high >= 2 {
            let l = &mut out.channels[c];
            l.input_black = low.min(253);
            l.input_white = high.max(l.input_black + 1);
        }
    };
    match o.mode {
        AutoMode::Monochromatic | AutoMode::BrightnessContrast => {
            let e = [ends(1), ends(2), ends(3)];
            set(0, (e.iter().map(|v| v.0).min().unwrap_or(0), e.iter().map(|v| v.1).max().unwrap_or(255)));
        }
        AutoMode::PerChannel => (1..4).for_each(|c| set(c, ends(c))),
        AutoMode::DarkLight => {
            let (low, high) = ends(0);
            if let (Some(d), Some(l)) = (h.mean(0..=low as usize), h.mean(high as usize..=255)) {
                (0..3).for_each(|c| set(c + 1, (d[c].round() as i32, l[c].round() as i32)));
            }
        }
    }
    if o.mode == AutoMode::BrightnessContrast {
        let l = &mut out.channels[0];
        let median = (h.low(0, 50.0) - l.input_black) as f32 / (l.input_white - l.input_black) as f32;
        // Half of the way to the middle gray keeps the character of dark and light images.
        let gamma = (median.clamp(0.02, 0.98).ln() / 0.5f32.ln()).sqrt();
        l.gamma = (gamma.clamp(0.6, 1.7) * 100.0).round() / 100.0;
    }
    if o.snap_midtones {
        let tone = |c: usize, v: f32| {
            let l = &out.channels[c];
            ((v - l.input_black as f32) / (l.input_white - l.input_black) as f32).clamp(0.0, 1.0)
        };
        // The mean color between the clipped ends, after the change of the end points.
        if let Some(m) = h.mean(h.low(0, 10.0) as usize..=h.high(0, 10.0).max(h.low(0, 10.0)) as usize) {
            let t = [tone(1, m[0]), tone(2, m[1]), tone(3, m[2])];
            set_neutral(&mut out, t);
        }
    }
    out
}

/// Sets the gamma of the three channels so that the color `t` becomes a neutral gray.
fn set_neutral(l: &mut Levels, t: [f32; 3]) {
    let target = luma(t);
    if t.iter().all(|v| (0.01..=0.99).contains(v)) && (0.01..=0.99).contains(&target) {
        for (c, v) in t.iter().enumerate() {
            let gamma = v.ln() / target.ln();
            l.channels[c + 1].gamma = (gamma.clamp(0.1, 9.99) * 100.0).round() / 100.0;
        }
    }
}

/// The same change as `levels` in the form of curve points.
pub fn curves(l: &Levels) -> Curves {
    let curve = |c: &LevelsChannel| {
        if *c == LevelsChannel::default() {
            return Curve::default();
        }
        let (black, white) = (c.input_black as f32, c.input_white as f32);
        let mut points = vec![(black, 0.0)];
        if c.gamma != 1.0 && white - black > 8.0 {
            points.push(((black + white) * 0.5, 0.5f32.powf(1.0 / c.gamma) * 255.0));
        }
        points.push((white, 255.0));
        Curve::from_points(&points)
    };
    Curves { channels: [0, 1, 2, 3].map(|i| curve(&l.channels[i])), ..Default::default() }
}

/// The brightness and the contrast that come nearest to the Auto levels.
pub fn brightness_contrast(h: &Histogram) -> BrightnessContrast {
    let l = levels(h, AutoOptions { mode: AutoMode::BrightnessContrast, clip_shadows: 0.5, clip_highlights: 0.5, snap_midtones: false });
    let c = l.channels[0];
    let range = (c.input_white - c.input_black) as f32 / 255.0;
    BrightnessContrast {
        brightness: ((c.gamma - 1.0) * 100.0).round().clamp(-80.0, 80.0) as i32,
        contrast: ((1.0 - range) * 100.0).round().clamp(0.0, 80.0) as i32,
        use_legacy: false,
    }
}

/// The three sample points of Levels and Curves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SamplePoint {
    /// The color becomes black.
    Black,
    /// The color becomes a neutral gray with the same luminosity.
    Gray,
    /// The color becomes white.
    White,
}

/// Changes the end points or the gamma of the color channels for a sampled color.
pub fn sample_levels(l: &mut Levels, point: SamplePoint, color: [u8; 3]) {
    match point {
        SamplePoint::Black => {
            for (c, v) in color.iter().enumerate() {
                let ch = &mut l.channels[c + 1];
                ch.input_black = (*v as i32).min(253).min(ch.input_white - 1);
            }
        }
        SamplePoint::White => {
            for (c, v) in color.iter().enumerate() {
                let ch = &mut l.channels[c + 1];
                ch.input_white = (*v as i32).max(2).max(ch.input_black + 1);
            }
        }
        SamplePoint::Gray => {
            let t = std::array::from_fn(|c| {
                let ch = &l.channels[c + 1];
                ((color[c] as f32 - ch.input_black as f32) / (ch.input_white - ch.input_black) as f32).clamp(0.0, 1.0)
            });
            set_neutral(l, t);
        }
    }
}

/// The same for curves: it moves the first point, the last point or a point in the middle.
pub fn sample_curves(c: &mut Curves, point: SamplePoint, color: [u8; 3]) {
    let gray = luma(color.map(|v| UNIT[v as usize])) * 255.0;
    for (i, v) in color.iter().enumerate() {
        let (curve, v) = (&mut c.channels[i + 1], *v as f32);
        curve.to_points();
        let last = curve.points.len() - 1;
        match point {
            SamplePoint::Black => {
                curve.points.retain(|p| p[0] > v + 1.0);
                curve.points.insert(0, [v.min(253.0), 0.0]);
            }
            SamplePoint::White => {
                curve.points.retain(|p| p[0] < v - 1.0);
                curve.points.push([v.max(2.0), 255.0]);
            }
            SamplePoint::Gray => {
                curve.points = vec![curve.points[0], curve.points[last]];
                curve.insert_point(v, gray);
            }
        }
        if curve.points.len() < 2 {
            *curve = Curve::default();
        }
    }
}

/// Black & White weights with more contrast between the colors of the image.
pub fn black_and_white(s: &Surface) -> BlackAndWhite {
    // For each color family: its share of the gray, and the product with the gray value.
    let (mut sum, mut cross, mut mean, mut n) = ([0.0f64; 6], [0.0f64; 6], 0.0f64, 0.0f64);
    let default = BlackAndWhite::default().weights();
    let step = (s.data.len() / 4 / 200_000).max(1);
    for p in s.data.chunks_exact(4).step_by(step).filter(|p| p[3] > 0) {
        let c = unit3([p[0], p[1], p[2]]);
        let mut order = [0, 1, 2];
        order.sort_by(|&a, &b| c[b].total_cmp(&c[a]));
        let primary = [0, 2, 4][order[0]];
        let secondary = [3, 5, 1][order[2]];
        let (a, b) = ((c[order[0]] - c[order[1]]) as f64, (c[order[1]] - c[order[2]]) as f64);
        let gray = c[order[2]] as f64 + a * default[primary] as f64 / 100.0 + b * default[secondary] as f64 / 100.0;
        for (k, v) in [(primary, a), (secondary, b)] {
            sum[k] += v;
            cross[k] += v * gray;
        }
        mean += gray;
        n += 1.0;
    }
    // The gradient of the variance with respect to each weight.
    let g: [f64; 6] = std::array::from_fn(|k| if n > 0.0 { cross[k] / n - sum[k] / n * mean / n } else { 0.0 });
    let largest = g.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    if largest < 1e-7 {
        return BlackAndWhite::default();
    }
    BlackAndWhite::from_weights(std::array::from_fn(|k| (default[k] as f64 + 45.0 * g[k] / largest).round() as i32))
}
