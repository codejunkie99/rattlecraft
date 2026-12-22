//! Tools that select pixels by color: Paint Bucket, Magic Eraser, Background Eraser and
//! Color Replacement.

use serde_json::{Value, json};

use crate::rt_core::color::BlendMode;
use crate::session::StudioSession;
use crate::studio5::params::{ParamSpec, Params, Unit};

use super::brush::{Dab, RoundBrush, Sample, brush_specs, parse_points};
use super::canvas::{Bounds, CLEAR, Image, Plane, Px, SampleFrom, Target, to_byte};
use super::clone::{PAINT, PATTERN, PLANE, Paint, mode_from_index, plane, read_pattern, rgb_of, sampled};
use super::mix::{Rgb, blend, lerp_rgb, over, rgb};
use super::patchmatch::around;
use super::stroke::{Effect, EffectTool, Opened, Row, report, with_target};
use super::{read, specs};

const FILL: [ParamSpec; 4] = [
    ParamSpec::int("tolerance", "Tolerance", Unit::None, 0, 255, 32),
    ParamSpec::bool("contiguous", "Contiguous", true),
    ParamSpec::bool("antiAlias", "Anti-alias", true),
    ParamSpec::bool("allLayers", "All Layers", false),
];

pub const BUCKET_SPECS: &[ParamSpec] = specs![[ParamSpec::choice("fill", "Fill", &["foreground", "pattern"], 0)], FILL, PAINT, PATTERN, PLANE];
pub const MAGIC_SPECS: &[ParamSpec] = specs![FILL, [ParamSpec::float("opacity", "Opacity", Unit::Percent, 1.0, 100.0, 100.0)]];

/// Finds the pixels with a color near the color at `(x, y)`.
///
/// Each channel can differ by `tolerance` steps of 255. With `contiguous`, the pixels must be
/// connected through their sides. With `anti_alias`, a pixel beside the region gets a partial
/// value if its color is a mix of the region and the next pixel. A hard edge stays exact.
pub fn color_region(image: &Image, area: Bounds, x: i32, y: i32, tolerance: i32, contiguous: bool, anti_alias: bool) -> Vec<f32> {
    let (w, n) = (area.w(), area.area());
    let mut out = vec![0.0; n];
    if !area.contains(x, y) {
        return out;
    }
    let px = image.read(area);
    let first = (y - area.y0) as usize * w + (x - area.x0) as usize;
    let want = px[first].map(to_byte);
    let same = |i: usize| {
        let c = px[i].map(to_byte);
        // The color of a transparent pixel has no meaning.
        if c[3] == 0 && want[3] == 0 { true } else { c.iter().zip(want).all(|(a, b)| a.abs_diff(b) as i32 <= tolerance) }
    };
    if contiguous {
        let mut seen = vec![false; n];
        let mut stack = vec![first];
        seen[first] = true;
        while let Some(i) = stack.pop() {
            out[i] = 1.0;
            for j in around(i, w, n) {
                if !seen[j] && same(j) {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
    } else {
        (0..n).filter(|i| same(*i)).for_each(|i| out[i] = 1.0);
    }
    if anti_alias {
        let edge: Vec<(usize, f32)> = (0..n)
            .filter(|i| out[*i] == 0.0)
            .filter_map(|i| {
                let best = around(i, w, n)
                    .filter(|j| out[*j] == 1.0)
                    .filter_map(|j| {
                        // The pixel on the other side shows the color outside.
                        let k = around(i, w, n).find(|k| *k + j == 2 * i)?;
                        (out[k] == 0.0).then(|| mixture(px[i], px[j], px[k]))
                    })
                    .fold(0.0f32, f32::max);
                (best > 0.0).then_some((i, best))
            })
            .collect();
        edge.into_iter().for_each(|(i, v)| out[i] = v);
    }
    out
}

/// The part of `a` in the color `c` if `c` is a mix of `a` and `b`, else zero.
fn mixture(c: Px, a: Px, b: Px) -> f32 {
    let premul = |p: Px| [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]];
    let (c, a, b) = (premul(c), premul(a), premul(b));
    let (mut dot, mut len) = (0.0f32, 0.0f32);
    for k in 0..4 {
        dot += (c[k] - a[k]) * (b[k] - a[k]);
        len += (b[k] - a[k]).powi(2);
    }
    if len < 1e-4 {
        return 0.0;
    }
    let t = (dot / len).clamp(0.0, 1.0);
    let off: f32 = (0..4).map(|k| (c[k] - a[k] - t * (b[k] - a[k])).powi(2)).sum();
    if off > 0.06 * len || t > 0.996 { 0.0 } else { 1.0 - t }
}

/// The union of the regions at all points, and the canvas.
fn read_fill(session: &mut StudioSession, target: &Target, points: &[Sample], v: &crate::studio5::filters::registry::Values) -> Vec<f32> {
    let image = if v.bool("allLayers") { sampled(session, target, SampleFrom::All, false) } else { target.before.clone() };
    let mut cover = vec![0.0f32; target.canvas.area()];
    for p in points {
        let one = color_region(
            &image,
            target.canvas,
            p.x.floor() as i32,
            p.y.floor() as i32,
            v.int("tolerance"),
            v.bool("contiguous"),
            v.bool("antiAlias"),
        );
        cover.iter_mut().zip(one).for_each(|(c, o)| *c = c.max(o));
    }
    cover
}

fn count(cover: &[f32]) -> usize {
    cover.iter().filter(|c| **c >= 1.0).count()
}

/// `retouch.paintBucket`: fills the region around each point with a color or a pattern.
pub fn bucket(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let v = read(BUCKET_SPECS, params)?;
    let points = parse_points(params)?;
    let c = Params(params).color("color", session.foreground)?;
    let color = rgb_of(c);
    let color = [color[0], color[1], color[2], c.a as f32 / 255.0];
    let tile =
        if v.choice("fill") == 1 { Some(Paint::Tile(read_pattern(session, params, v.int("pattern"), v.float("patternScale"))?.1)) } else { None };
    let (mode, opacity) = (mode_from_index(v.choice("mode")), v.float("opacity") / 100.0);
    let (mut target, cover) = with_target(session, plane(&v), |session, target| Ok(read_fill(session, target, &points, &v)))?;
    let (before, lock, selection, area) = (target.before.clone(), target.alpha_lock, target.selection().cloned(), target.canvas);
    let done = target.render(session, area, &|y, x0, out| {
        before.read_row(y, x0, out);
        let row = &cover[y as usize * area.w() + x0 as usize..][..out.len()];
        if row.iter().all(|c| *c == 0.0) {
            return;
        }
        let mut src = vec![color; out.len()];
        if let Some(t) = &tile {
            t.read_row(y, x0, &mut src);
        }
        for (i, o) in out.iter_mut().enumerate() {
            let x = x0 + i as i32;
            let s = selection.as_ref().map_or(1.0, |m| m.get(x as u32, y as u32) as f32 / 255.0);
            *o = over(mode, *o, src[i], row[i] * opacity * s, lock, x, y);
        }
    });
    finish(session, target, done, "Paint Bucket", count(&cover))
}

fn finish(session: &mut StudioSession, target: Target, done: Result<(), String>, label: &str, region: usize) -> Result<Value, String> {
    if let Err(e) = done {
        target.cancel(session);
        return Err(e);
    }
    let mut out = report(target.commit(session, label)?);
    out["regionPixels"] = json!(region);
    Ok(out)
}

/// `retouch.magicEraser`: makes the region around each point transparent.
pub fn magic_eraser(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let v = read(MAGIC_SPECS, params)?;
    let points = parse_points(params)?;
    let opacity = v.float("opacity") / 100.0;
    let back = rgb_of(session.background);
    let (mut target, cover) = with_target(session, Plane::Pixels, |session, target| Ok(read_fill(session, target, &points, &v)))?;
    let (before, lock, selection, area) = (target.before.clone(), target.alpha_lock, target.selection().cloned(), target.canvas);
    let done = target.render(session, area, &|y, x0, out| {
        before.read_row(y, x0, out);
        let row = &cover[y as usize * area.w() + x0 as usize..][..out.len()];
        for (i, o) in out.iter_mut().enumerate() {
            let s = selection.as_ref().map_or(1.0, |m| m.get((x0 + i as i32) as u32, y as u32) as f32 / 255.0);
            let t = row[i] * opacity * s;
            if t > 0.0 {
                // A layer with an alpha lock gets the background color, as with the eraser.
                *o = if lock { lerp_rgb(*o, back, t) } else { [o[0], o[1], o[2], o[3] * (1.0 - t)] };
            }
        }
    });
    finish(session, target, done, "Magic Eraser", count(&cover))
}

// ---- Brushes that match a color ----

const MATCH: [ParamSpec; 3] = [
    ParamSpec::choice("sampling", "Sampling", &["continuous", "once", "backgroundSwatch"], 0),
    ParamSpec::choice("limits", "Limits", &["contiguous", "discontiguous", "findEdges"], 0),
    ParamSpec::float("tolerance", "Tolerance", Unit::Percent, 1.0, 100.0, 30.0),
];

pub const BACKGROUND_SPECS: &[ParamSpec] =
    specs![brush_specs(50.0, 100.0, 25.0), MATCH, [ParamSpec::bool("protectForeground", "Protect Foreground Color", false)]];
pub const REPLACE_SPECS: &[ParamSpec] = specs![
    brush_specs(50.0, 100.0, 25.0),
    MATCH,
    [
        ParamSpec::choice("mode", "Mode", &["hue", "saturation", "color", "luminosity"], 2),
        ParamSpec::float("opacity", "Opacity", Unit::Percent, 1.0, 100.0, 100.0),
    ]
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sampling {
    Continuous,
    Once,
    Swatch,
}

/// Finds the pixels under the brush that have the sampled color.
struct Matcher {
    sampling: Sampling,
    limits: usize,
    tolerance: f32,
    /// The color to find.
    color: Option<Rgb>,
    protect: Option<Rgb>,
    area: Bounds,
    mask: Vec<f32>,
}

fn distance(a: Rgb, b: Rgb) -> f32 {
    (0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f32::max)
}

impl Matcher {
    fn new(session: &StudioSession, params: &Value, v: &crate::studio5::filters::registry::Values, protect: Option<Rgb>) -> Result<Self, String> {
        let sampling = [Sampling::Continuous, Sampling::Once, Sampling::Swatch][v.choice("sampling").min(2)];
        let swatch = rgb_of(Params(params).color("backgroundColor", session.background)?);
        Ok(Self {
            sampling,
            limits: v.choice("limits"),
            tolerance: v.float("tolerance") / 100.0,
            color: (sampling == Sampling::Swatch).then_some(swatch),
            protect,
            area: Bounds::EMPTY,
            mask: Vec::new(),
        })
    }

    fn dab(&mut self, target: &Target, dab: &Dab) {
        self.area = dab.area;
        self.mask = vec![0.0; dab.area.area()];
        let (cx, cy) = (dab.x.floor() as i32, dab.y.floor() as i32);
        if self.color.is_none() || self.sampling == Sampling::Continuous {
            let p = target.before.px(cx, cy);
            if p[3] > 0.0 {
                self.color = Some(rgb(p));
            } else if self.sampling == Sampling::Continuous {
                self.color = None;
            }
        }
        let Some(color) = self.color else { return };
        let px = target.before.read(dab.area);
        let (w, n) = (dab.area.w(), px.len());
        let value = |p: Px| {
            let far = distance(rgb(p), color) / self.tolerance;
            let keep = self.protect.map_or(1.0, |f| ((distance(rgb(p), f) / self.tolerance - 0.25) / 0.5).clamp(0.0, 1.0));
            ((1.25 - far) / 0.5).clamp(0.0, 1.0) * keep * (p[3] > 0.0) as u8 as f32
        };
        if self.limits == 1 {
            self.mask = px.iter().map(|p| value(*p)).collect();
            return;
        }
        // The region starts at the center of the brush.
        if !dab.area.contains(cx, cy) {
            return;
        }
        let first = (cy - dab.area.y0) as usize * w + (cx - dab.area.x0) as usize;
        let mut seen = vec![false; n];
        let mut stack = vec![first];
        seen[first] = true;
        while let Some(i) = stack.pop() {
            let v = value(px[i]);
            self.mask[i] = v;
            if v <= 0.0 {
                continue;
            }
            for j in around(i, w, n) {
                // "Find edges" also stops where the color changes quickly.
                let step = self.limits != 2 || distance(rgb(px[i]), rgb(px[j])) < 0.3 * self.tolerance + 0.01;
                if !seen[j] && dab.cover[j] > 0.0 && step {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
    }

    fn row(&self, y: i32) -> &[f32] {
        let w = self.area.w();
        &self.mask[(y - self.area.y0) as usize * w..][..w]
    }
}

struct BackgroundEraser {
    find: Matcher,
    back: Rgb,
}

impl Effect for BackgroundEraser {
    /// The erased part, and the sampled color multiplied by it.
    fn channels(&self) -> usize {
        4
    }

    fn begin_dab(&mut self, target: &Target, dab: &Dab) -> Result<(), String> {
        self.find.dab(target, dab);
        Ok(())
    }

    fn stamp_row(&self, y: i32, _x0: i32, cover: &[f32], _before: &[Px], state: &mut [f32]) {
        let Some(c) = self.find.color else { return };
        for ((s, k), m) in state.chunks_exact_mut(4).zip(cover).zip(self.find.row(y)) {
            // The match is the limit. So a mixed pixel at an edge keeps a part of its alpha
            // when many dabs touch it.
            let add = (m - s[0]).max(0.0) * k;
            s[0] += add;
            for i in 0..3 {
                s[i + 1] += add * c[i];
            }
        }
    }

    fn apply_row(&self, r: &Row, out: &mut [Px]) {
        for (i, (o, s)) in out.iter_mut().zip(r.state.chunks_exact(4)).enumerate() {
            let e = s[0] * r.selection[i];
            if e <= 0.0 {
                continue;
            }
            if r.alpha_lock {
                *o = lerp_rgb(*o, self.back, e);
                continue;
            }
            // A pixel at the edge is a mix of the object and the background. The erased part
            // is the background, so its color goes out of the mix.
            let mut c = *o;
            if e < 0.95 {
                for k in 0..3 {
                    c[k] = ((o[k] - e * s[k + 1] / s[0]) / (1.0 - e)).clamp(0.0, 1.0f32.max(o[k]));
                }
            }
            *o = [c[0], c[1], c[2], o[3] * (1.0 - e)];
        }
    }
}

pub fn open_background(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    let v = read(BACKGROUND_SPECS, params)?;
    let protect = v.bool("protectForeground").then(|| rgb_of(session.foreground));
    let find = Matcher::new(session, params, &v, protect)?;
    let back = rgb_of(session.background);
    let target = Target::open(session, Plane::Pixels)?;
    Ok(Opened::brush("Background Eraser", target, RoundBrush::from_values(&v), EffectTool::new(BackgroundEraser { find, back })))
}

struct Replace {
    find: Matcher,
    color: Rgb,
    mode: BlendMode,
    opacity: f32,
}

impl Effect for Replace {
    fn begin_dab(&mut self, target: &Target, dab: &Dab) -> Result<(), String> {
        self.find.dab(target, dab);
        Ok(())
    }

    fn stamp_row(&self, y: i32, _x0: i32, cover: &[f32], _before: &[Px], state: &mut [f32]) {
        for ((s, k), m) in state.iter_mut().zip(cover).zip(self.find.row(y)) {
            *s += (m - *s).max(0.0) * k;
        }
    }

    fn apply_row(&self, r: &Row, out: &mut [Px]) {
        for (i, o) in out.iter_mut().enumerate() {
            let t = r.state[i] * r.selection[i] * self.opacity;
            if t > 0.0 && *o != CLEAR {
                *o = lerp_rgb(*o, blend(self.mode, rgb(*o), self.color), t);
            }
        }
    }
}

pub fn open_replace(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    let v = read(REPLACE_SPECS, params)?;
    let find = Matcher::new(session, params, &v, None)?;
    let color = rgb_of(Params(params).color("color", session.foreground)?);
    let mode = [BlendMode::Hue, BlendMode::Saturation, BlendMode::Color, BlendMode::Luminosity][v.choice("mode").min(3)];
    let target = Target::open(session, Plane::Pixels)?;
    let effect = Replace { find, color, mode, opacity: v.float("opacity") / 100.0 };
    Ok(Opened::brush("Color Replacement", target, RoundBrush::from_values(&v), EffectTool::new(effect)))
}
