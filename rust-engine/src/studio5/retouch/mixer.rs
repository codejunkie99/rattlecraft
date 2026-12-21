//! The Mixer Brush with a paint model, and the Art History Brush.
//!
//! Paint has ten spectral bands. A color becomes a reflectance curve: the sum of a white, a
//! secondary and a primary curve. The curves mix with the Kubelka-Munk function
//! K/S = (1 - R)^2 / (2 R), so blue and yellow give green, as with real paint. The part of a
//! color that the bands cannot show mixes in linear light. So a color without a mix is exact.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::rt_core::color::BlendMode;
use crate::session::StudioSession;
use crate::studio5::params::{ParamSpec, Params, Unit};

use super::brush::{Dab, RoundBrush, Sample, brush_specs, round_tip};
use super::canvas::{Bounds, CLEAR, Image, Plane, Px, SampleFrom, Target, Tiles, decode, encode, unpremul};
use super::clone::{PLANE, history_image, plane, rgb_of, sampled, stack, unstack};
use super::mix::{Rgb, luma, over, rgb};
use super::noise::hash01;
use super::stroke::{DabTool, Opened, rows_mut, with_target};
use super::tone::{Work, premul, under_tip};
use super::{read, specs};

const BANDS: usize = 10;

/// Linear sRGB from the reflectance of each band.
const TO_RGB: [[f32; BANDS]; 3] = [
    [0.021889, 0.055371, -0.071769, -0.213477, -0.199935, 0.19626, 0.569505, 0.478355, 0.146361, 0.01744],
    [-0.018441, -0.060574, 0.036864, 0.236657, 0.43632, 0.324568, 0.085843, -0.028301, -0.012815, -0.000122],
    [0.134005, 0.557882, 0.370286, 0.051131, -0.039145, -0.043905, -0.022366, -0.006179, -0.001368, -0.00034],
];
/// Cyan, magenta and yellow: the color without red, green or blue.
const SECONDARY: [[f32; BANDS]; 3] = [
    [0.810954, 1.0, 1.0, 1.0, 1.0, 1.0, 0.38726, 0.0, 0.0, 0.0],
    [0.988595, 0.984644, 0.907568, 0.053141, 0.014972, 0.035555, 0.66605, 0.950185, 0.96747, 0.968518],
    [0.025277, 0.032248, 0.132549, 0.870822, 0.972476, 0.983413, 0.983548, 0.981787, 0.981218, 0.981198],
];
/// Red, green and blue.
const PRIMARY: [[f32; BANDS]; 3] = [
    [0.179733, 0.0, 0.0, 0.0, 0.0, 0.0, 0.600571, 1.0, 1.0, 1.0],
    [0.011405, 0.015356, 0.092432, 0.946859, 0.985028, 0.964445, 0.33395, 0.049815, 0.03253, 0.031482],
    [0.974723, 0.967752, 0.867451, 0.129178, 0.027524, 0.016587, 0.016452, 0.018213, 0.018782, 0.018802],
];

/// Paint as values that mix by addition: K/S of each band with the weight of the paint, the
/// weight, the rest of linear red, green and blue, and the amount.
pub type Paint = [f32; BANDS + 5];
const NO_PAINT: Paint = [0.0; BANDS + 5];

fn to_linear(r: &[f32; BANDS]) -> Rgb {
    std::array::from_fn(|c| TO_RGB[c].iter().zip(r).map(|(m, r)| m * r).sum())
}

/// Paint with the encoded color `c` and an amount from 0 to 1.
pub fn paint(c: Rgb, amount: f32) -> Paint {
    if amount <= 0.0 {
        return NO_PAINT;
    }
    let lin = c.map(|v| decode(v.clamp(0.0, 1.0)));
    let mut order = [0usize, 1, 2];
    order.sort_by(|a, b| lin[*b].total_cmp(&lin[*a]));
    let (hi, mid, lo) = (lin[order[0]], lin[order[1]], lin[order[2]]);
    let (second, first) = (&SECONDARY[order[2]], &PRIMARY[order[0]]);
    let r: [f32; BANDS] = std::array::from_fn(|i| (lo + (mid - lo) * second[i] + (hi - mid) * first[i]).clamp(0.01, 1.0));
    // A dark paint covers less than its amount shows, so a light color stays visible in a mix.
    let w = amount * (0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]).max(0.02);
    let back = to_linear(&r);
    let mut out = NO_PAINT;
    for i in 0..BANDS {
        out[i] = (1.0 - r[i]) * (1.0 - r[i]) / (2.0 * r[i]) * w;
    }
    out[BANDS] = w;
    for i in 0..3 {
        out[BANDS + 1 + i] = (lin[i] - back[i]) * amount;
    }
    out[BANDS + 4] = amount;
    out
}

/// The encoded color of a paint. The amount is the alpha.
pub fn paint_color(p: &Paint) -> Px {
    let (w, amount) = (p[BANDS], p[BANDS + 4]);
    if amount <= 1e-5 || w <= 0.0 {
        return CLEAR;
    }
    let r: [f32; BANDS] = std::array::from_fn(|i| {
        let k = (p[i] / w).max(0.0);
        1.0 / (1.0 + k + (k * k + 2.0 * k).sqrt())
    });
    let lin = to_linear(&r);
    let c: Rgb = std::array::from_fn(|i| encode((lin[i] + p[BANDS + 1 + i] / amount).clamp(0.0, 1.0)));
    [c[0], c[1], c[2], amount.min(1.0)]
}

// ---- Mixer Brush ----

pub const MIXER_SPECS: &[ParamSpec] = specs![
    brush_specs(50.0, 60.0, 10.0),
    [
        ParamSpec::float("wet", "Wet", Unit::Percent, 0.0, 100.0, 50.0),
        ParamSpec::float("load", "Load", Unit::Percent, 1.0, 100.0, 50.0),
        ParamSpec::float("mix", "Mix", Unit::Percent, 0.0, 100.0, 50.0),
        ParamSpec::bool("loadAfterStroke", "Load after Each Stroke", true),
        ParamSpec::bool("cleanAfterStroke", "Clean after Each Stroke", true),
        ParamSpec::bool("sampleAllLayers", "Sample All Layers", false),
    ]
];

/// The largest brush. The tool keeps the paint of the complete tip.
const MAX_MIXER: f32 = 1000.0;
/// A full reservoir is empty after this number of brush diameters.
const FULL_WAY: f64 = 100.0;

/// The paint that stays in the brush between two strokes.
#[derive(Clone, Default)]
pub struct BrushPaint {
    /// The paint that the tip took from the canvas, and the radius of that tip.
    pub tip: Option<(i32, Arc<Vec<Paint>>)>,
    /// The way of the reservoir that is used, in brush diameters.
    pub used: f64,
}

struct Mixer {
    work: Work,
    all: Option<Image>,
    /// The color of the reservoir.
    well: Paint,
    wet: f32,
    mix: f32,
    size: f64,
    /// The way in brush diameters until the reservoir is empty.
    way: f64,
    used: f64,
    radius: i32,
    tip: Vec<Paint>,
    /// True if the tip has paint from the stroke before.
    dirty: bool,
    last: Option<(f64, f64)>,
    fill_again: bool,
    clean: bool,
}

impl Mixer {
    fn canvas_paint(&self, target: &Target, x: f64, y: f64) -> Vec<Paint> {
        under_tip(&self.work, self.all.as_ref(), target, self.radius, x.floor() as i32, y.floor() as i32)
            .into_iter()
            .map(|p| {
                let c = unpremul(p);
                paint(rgb(c), c[3])
            })
            .collect()
    }
}

impl DabTool for Mixer {
    fn start(&mut self, target: &mut Target, first: Sample) -> Result<(), String> {
        if !self.dirty {
            self.tip = if self.wet > 0.0 { self.canvas_paint(target, first.x, first.y) } else { vec![NO_PAINT; ((2 * self.radius + 1) as usize).pow(2)] };
        }
        Ok(())
    }

    fn dabs(&mut self, target: &mut Target, session: &mut StudioSession, dabs: &[Dab]) -> Result<Bounds, String> {
        let (r, n) = (self.radius, (2 * self.radius + 1) as usize);
        for d in dabs {
            let step = self.last.map_or(0.0, |(x, y)| (d.x - x).hypot(d.y - y)) / self.size;
            self.last = Some((d.x, d.y));
            self.used += step;
            // The reservoir gives less paint until it is empty.
            let full = (1.0 - self.used / self.way).clamp(0.0, 1.0) as f32;
            if self.wet > 0.0 && step > 0.0 {
                // The tip takes paint from the canvas. The amount depends on the way and not on
                // the number of dabs.
                let take = 1.0 - (1.0 - 0.9 * self.wet).powf((step * 10.0) as f32);
                let under = self.canvas_paint(target, d.x, d.y);
                rows_mut(&mut self.tip, n, n * n, |j, row| {
                    for (p, q) in row.iter_mut().zip(&under[j * n..]) {
                        for c in 0..p.len() {
                            p[c] += (q[c] - p[c]) * take;
                        }
                    }
                });
            }
            // A dry canvas has no paint to mix. An empty reservoir leaves only the taken paint.
            let mixed = self.mix * (4.0 * self.wet).min(1.0);
            let (from_well, from_tip) = (full * (1.0 - mixed), mixed + (1.0 - mixed) * (1.0 - full) * self.wet);
            let mut new = self.work.load(d.area);
            let (w, tip, well) = (d.area.w(), &self.tip, &self.well);
            let (cx, cy) = (d.x.floor() as i32, d.y.floor() as i32);
            rows_mut(&mut new, w, d.area.area(), |j, row| {
                let y = d.area.y0 + j as i32;
                let mut weight = vec![1.0; w];
                target.selection_row(y, d.area.x0, &mut weight);
                for (i, o) in row.iter_mut().enumerate() {
                    let t = d.cover[j * w + i] * weight[i];
                    let (u, v) = (d.area.x0 + i as i32 - cx + r, y - cy + r);
                    if t <= 0.0 || u < 0 || v < 0 || u >= n as i32 || v >= n as i32 {
                        continue;
                    }
                    let taken = &tip[v as usize * n + u as usize];
                    let total = from_well + from_tip * taken[BANDS + 4];
                    if total <= 0.0 {
                        continue;
                    }
                    let c = unpremul(*o);
                    let mut p = paint(rgb(c), c[3]);
                    for k in 0..p.len() {
                        p[k] = p[k] * (1.0 - t * total) + t * (from_well * well[k] + from_tip * taken[k]);
                    }
                    *o = premul(paint_color(&p));
                }
            });
            self.work.store(d.area, &new);
        }
        let area = super::stroke::dabs_area(dabs);
        self.work.render(target, session, area)?;
        Ok(area)
    }

    fn finish(&mut self, _target: &mut Target, session: &mut StudioSession) -> Result<Value, String> {
        let left = (1.0 - self.used / self.way).clamp(0.0, 1.0);
        session.v5.retouch.mixer = BrushPaint {
            tip: if self.clean { None } else { Some((self.radius, Arc::new(std::mem::take(&mut self.tip)))) },
            used: if self.fill_again { 0.0 } else { self.used },
        };
        Ok(json!({"reservoir": (left * 1000.0).round() / 10.0}))
    }
}

/// `retouch.mixerBrush`. `color` is the color of the reservoir (default: the foreground color).
pub fn open_mixer(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    let v = read(MIXER_SPECS, params)?;
    let size = v.float("size");
    if size > MAX_MIXER {
        return Err(format!("`size` must be between 1 and {MAX_MIXER} for the Mixer Brush"));
    }
    let color = rgb_of(Params(params).color("color", session.foreground)?);
    let radius = (size / 2.0).ceil() as i32 + 1;
    let (target, all) = with_target(session, Plane::Pixels, |session, target| {
        Ok(v.bool("sampleAllLayers").then(|| sampled(session, target, SampleFrom::All, false)))
    })?;
    let load = v.float("load") as f64 / 100.0;
    let old = &session.v5.retouch.mixer;
    let kept = old.tip.as_ref().filter(|(r, _)| *r == radius).map(|(_, t)| t.as_ref().clone());
    let tool = Mixer {
        work: Work::new(target.before.clone()),
        all,
        well: paint(color, 1.0),
        wet: v.float("wet") / 100.0,
        mix: v.float("mix") / 100.0,
        size: size as f64,
        way: (load * load * FULL_WAY).max(0.5),
        used: old.used,
        radius,
        dirty: kept.is_some(),
        tip: kept.unwrap_or_default(),
        last: None,
        fill_again: v.bool("loadAfterStroke"),
        clean: v.bool("cleanAfterStroke"),
    };
    Ok(Opened::brush("Mixer Brush", target, RoundBrush::from_values(&v), tool))
}

// ---- Art History Brush ----

pub const ART_STYLES: &[&str] = &["tightShort", "tightMedium", "tightLong", "looseMedium", "looseLong", "dab", "tightCurl", "looseCurl"];

pub const ART_SPECS: &[ParamSpec] = specs![
    brush_specs(8.0, 60.0, 25.0),
    [
        ParamSpec::choice("mode", "Mode", &["normal", "darken", "lighten", "hue", "saturation", "color", "luminosity"], 0),
        ParamSpec::float("opacity", "Opacity", Unit::Percent, 1.0, 100.0, 100.0),
        ParamSpec::choice("style", "Style", ART_STYLES, 0),
        ParamSpec::float("area", "Area", Unit::Pixels, 0.0, 500.0, 50.0),
        ParamSpec::float("tolerance", "Tolerance", Unit::Percent, 0.0, 100.0, 0.0),
        ParamSpec::int("seed", "Random Seed", Unit::None, 0, 1_000_000, 1),
    ],
    PLANE
];

const ART_MODES: [BlendMode; 7] = [BlendMode::Normal, BlendMode::Darken, BlendMode::Lighten, BlendMode::Hue, BlendMode::Saturation, BlendMode::Color, BlendMode::Luminosity];

struct ArtHistory {
    source: Image,
    state: Tiles,
    mode: BlendMode,
    opacity: f32,
    /// Steps of one line, the turn of each step, and the part of the random direction.
    steps: u32,
    curl: f32,
    loose: f32,
    reach: f32,
    tolerance: f32,
    hardness: f32,
    flow: f32,
    seed: u32,
    count: u32,
}

impl ArtHistory {
    /// The direction in which the color of the source stays the same.
    fn along(&self, x: i32, y: i32) -> Option<f32> {
        let v = |dx: i32, dy: i32| luma(rgb(self.source.px(x.saturating_add(dx), y.saturating_add(dy))));
        let gx = v(1, -1) + 2.0 * v(1, 0) + v(1, 1) - v(-1, -1) - 2.0 * v(-1, 0) - v(-1, 1);
        let gy = v(-1, 1) + 2.0 * v(0, 1) + v(1, 1) - v(-1, -1) - 2.0 * v(0, -1) - v(1, -1);
        (gx.hypot(gy) > 0.02).then(|| gx.atan2(-gy))
    }

    /// Paints one line with the color of the source at its start.
    fn line(&mut self, target: &Target, x: f64, y: f64, radius: f32, n: u32) -> Bounds {
        let (px, py) = (x.floor() as i32, y.floor() as i32);
        let color = self.source.px(px, py);
        let now = target.before.px(px, py);
        let far = (0..4).map(|c| (color[c] - now[c]).abs()).fold(0.0, f32::max);
        // With a tolerance, only the parts that differ from the source get new paint.
        if color[3] <= 0.0 || far < self.tolerance || !target.canvas.contains(px, py) {
            return Bounds::EMPTY;
        }
        let r = |k: u32| hash01(n, k, self.seed);
        let mut angle = r(3) * std::f32::consts::TAU;
        let turn = if r(4) < 0.5 { self.curl } else { -self.curl };
        let (mut x, mut y, mut all) = (x, y, Bounds::EMPTY);
        for i in 0..self.steps {
            let end = (i + 1) as f32 / self.steps as f32;
            let dab = round_tip(Sample { x, y, pressure: 1.0 }, radius * (1.0 - 0.5 * end * end), self.hardness, self.flow, target.canvas);
            if !dab.area.is_empty() {
                let w = dab.area.w();
                let mut data = self.state.load(dab.area);
                for (s, c) in data.chunks_exact_mut(4).zip(&dab.cover) {
                    if *c > 0.0 {
                        stack(s, color, *c);
                    }
                }
                debug_assert_eq!(data.len(), w * dab.area.h() * 4);
                self.state.store(dab.area, &data, |_, _| {});
                all = all.union(dab.area);
            }
            if let Some(a) = self.along(x.floor() as i32, y.floor() as i32) {
                // A line has no front, so use the direction that is nearer to the last one.
                let mut turn_by = (a - angle).rem_euclid(std::f32::consts::PI);
                if turn_by > std::f32::consts::FRAC_PI_2 {
                    turn_by -= std::f32::consts::PI;
                }
                angle += turn_by * (1.0 - self.loose);
            }
            angle += turn + (r(10 + i) - 0.5) * 2.0 * self.loose;
            x += (angle.cos() * radius * 0.6) as f64;
            y += (angle.sin() * radius * 0.6) as f64;
        }
        all
    }
}

impl DabTool for ArtHistory {
    fn dabs(&mut self, target: &mut Target, session: &mut StudioSession, dabs: &[Dab]) -> Result<Bounds, String> {
        let mut area = Bounds::EMPTY;
        for d in dabs {
            // More lines for a larger area, so that the paint covers it.
            let lines = (1.0 + self.reach / d.radius.max(1.0)).min(24.0) as u32;
            for _ in 0..lines {
                self.count = self.count.wrapping_add(1);
                let n = self.count;
                let (angle, far) = (hash01(n, 1, self.seed) * std::f32::consts::TAU, hash01(n, 2, self.seed).sqrt() * self.reach / 2.0);
                area = area.union(self.line(target, d.x + (angle.cos() * far) as f64, d.y + (angle.sin() * far) as f64, d.radius, n));
            }
        }
        let area = area.intersect(target.canvas);
        let (before, lock, selection) = (target.before.clone(), target.alpha_lock, target.selection().cloned());
        let (state, mode, opacity) = (&self.state, self.mode, self.opacity);
        target.render(session, area, &|y, x0, out| {
            before.read_row(y, x0, out);
            let mut values = vec![0.0; out.len() * 4];
            state.read_row(y, x0, &mut values);
            for (i, (o, s)) in out.iter_mut().zip(values.chunks_exact(4)).enumerate() {
                if s[0] > 0.0 {
                    let x = x0 + i as i32;
                    let w = selection.as_ref().map_or(1.0, |m| m.get(x as u32, y as u32) as f32 / 255.0);
                    *o = over(mode, *o, unstack(s), opacity * w, lock, x, y);
                }
            }
        })?;
        Ok(area)
    }

    fn finish(&mut self, _target: &mut Target, _session: &mut StudioSession) -> Result<Value, String> {
        Ok(json!({"lines": self.count}))
    }
}

/// `retouch.artHistoryBrush`: paints lines that follow the shapes of the history source.
pub fn open_art_history(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    let v = read(ART_SPECS, params)?;
    let source = history_image(session)?;
    let (steps, curl, loose) = [
        (6, 0.0, 0.1),
        (12, 0.0, 0.1),
        (24, 0.0, 0.1),
        (12, 0.0, 0.6),
        (24, 0.0, 0.6),
        (1, 0.0, 0.0),
        (18, 0.35, 0.2),
        (18, 0.35, 0.7),
    ][v.choice("style").min(7)];
    let target = Target::open(session, plane(&v))?;
    let tool = ArtHistory {
        source,
        state: Tiles::new(4),
        mode: ART_MODES[v.choice("mode").min(6)],
        opacity: v.float("opacity") / 100.0,
        steps,
        curl,
        loose,
        reach: v.float("area"),
        tolerance: v.float("tolerance") / 100.0,
        hardness: v.float("hardness") / 100.0,
        flow: v.float("flow") / 100.0,
        seed: v.int("seed") as u32,
        count: 0,
    };
    Ok(Opened::brush("Art History Brush", target, RoundBrush::from_values(&v), tool))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixed(a: [u8; 3], b: [u8; 3], t: f32) -> [f32; 3] {
        let (a, b) = (paint(a.map(|v| v as f32 / 255.0), 1.0), paint(b.map(|v| v as f32 / 255.0), 1.0));
        let p: Paint = std::array::from_fn(|i| a[i] * (1.0 - t) + b[i] * t);
        let c = paint_color(&p);
        [c[0] * 255.0, c[1] * 255.0, c[2] * 255.0]
    }

    #[test]
    fn a_paint_without_a_mix_keeps_its_color() {
        for c in [[0, 0, 0], [255, 255, 255], [255, 0, 0], [30, 60, 200], [250, 220, 40], [1, 2, 3], [128, 128, 128]] {
            for (got, want) in mixed(c, c, 0.5).into_iter().zip(c) {
                assert!((got - want as f32).abs() < 0.4, "{c:?}: {got}");
            }
        }
    }

    #[test]
    fn blue_and_yellow_paint_give_green() {
        let c = mixed([30, 60, 200], [250, 220, 40], 0.5);
        // The reference values come from a calculation in double precision.
        for (got, want) in c.into_iter().zip([106.0, 157.0, 76.0]) {
            assert!((got - want).abs() <= 1.5, "{c:?}");
        }
        assert!(c[1] > c[0] + 30.0 && c[1] > c[2] + 30.0);
    }
}
