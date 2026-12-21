//! Tone and focus tools: Dodge, Burn, Sponge, Blur, Sharpen and Smudge.

use serde_json::Value;

use crate::session::StudioSession;
use crate::studio5::params::{ParamSpec, Unit};

use super::brush::{Dab, RoundBrush, Sample, brush_specs};
use super::canvas::{Bounds, CLEAR, Image, Px, SampleFrom, Target, Tiles, unpremul};
use super::clone::{PLANE, plane, rgb_of, sampled};
use super::mix::{Rgb, luma, rgb, sat, set_luma};
use super::region::gauss_kernel;
use super::stroke::{DabTool, Effect, EffectTool, Opened, Row, dabs_area, rows_mut, with_target};
use super::{read, specs};

pub const TONE_SPECS: &[ParamSpec] = specs![
    brush_specs(50.0, 0.0, 25.0),
    [
        ParamSpec::choice("range", "Range", &["shadows", "midtones", "highlights"], 1),
        ParamSpec::float("exposure", "Exposure", Unit::Percent, 1.0, 100.0, 50.0),
        ParamSpec::bool("protectTones", "Protect Tones", true),
    ],
    PLANE
];

pub const SPONGE_SPECS: &[ParamSpec] = specs![
    brush_specs(50.0, 0.0, 25.0),
    [
        ParamSpec::choice("mode", "Mode", &["desaturate", "saturate"], 0),
        ParamSpec::float("strength", "Strength", Unit::Percent, 1.0, 100.0, 50.0),
        ParamSpec::bool("vibrance", "Vibrance", true),
    ]
];

/// The part of the tones that Dodge and Burn change most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    Shadows,
    Midtones,
    Highlights,
}

/// The color after Dodge or Burn with the exposure `e` from 0 to 1.
///
/// With `protect`, the luma follows a curve that keeps black and white, and the hue stays.
/// Without it, each channel has its own curve, and black or white can change.
pub fn tone(c: Rgb, dodge: bool, range: Range, e: f32, protect: bool) -> Rgb {
    if protect {
        let y = luma(c);
        if y <= 0.0 || y >= 1.0 {
            return c;
        }
        // The factors keep each curve monotonic: a lighter pixel stays lighter.
        let bump = match (range, dodge) {
            (Range::Midtones, _) => y * (1.0 - y),
            (Range::Shadows, true) => 1.6875 * y * (1.0 - y) * (1.0 - y),
            (Range::Shadows, false) => y * (1.0 - y) * (1.0 - y),
            (Range::Highlights, true) => y * y * (1.0 - y),
            (Range::Highlights, false) => 1.6875 * y * y * (1.0 - y),
        };
        let to = if dodge { y + e * bump } else { y - e * bump };
        return set_luma(c.map(|v| v * to / y), to);
    }
    c.map(|v| {
        let v = v.max(0.0);
        match (range, dodge) {
            (Range::Shadows, true) => v.max(e / 3.0 + v - e / 3.0 * v),
            (Range::Shadows, false) => ((v - e / 3.0) / (1.0 - e / 3.0)).max(0.0).min(v),
            (Range::Midtones, _) if v >= 1.0 => v,
            (Range::Midtones, true) => v.powf(1.0 / (1.0 + e)),
            (Range::Midtones, false) => v.powf(1.0 + e),
            (Range::Highlights, true) => v.max((v * (1.0 + e / 3.0)).min(1.0)),
            (Range::Highlights, false) => v * (1.0 - e / 3.0),
        }
    })
}

/// The color after the sponge with the strength `a` from 0 to 1.
pub fn sponge(c: Rgb, saturate: bool, a: f32, vibrance: bool) -> Rgb {
    let y = luma(c);
    let s = sat(c).min(1.0);
    if saturate {
        let a = if vibrance { a * (1.0 - s) } else { a };
        set_luma(c.map(|v| y + (v - y) * (1.0 + a)), y)
    } else {
        let a = if vibrance { a * (1.0 - 0.5 * s) } else { a };
        c.map(|v| v + (y - v) * a)
    }
}

enum ToneKind {
    Tone { dodge: bool, range: Range, exposure: f32, protect: bool },
    Sponge { saturate: bool, strength: f32, vibrance: bool },
}

struct Tone(ToneKind);

impl Effect for Tone {
    fn apply_row(&self, r: &Row, out: &mut [Px]) {
        for (i, o) in out.iter_mut().enumerate() {
            let cover = r.state[i] * r.selection[i];
            if cover <= 0.0 || o[3] <= 0.0 {
                continue;
            }
            let c = rgb(*o);
            let new = match self.0 {
                ToneKind::Tone { dodge, range, exposure, protect } => tone(c, dodge, range, exposure * cover, protect),
                ToneKind::Sponge { saturate, strength, vibrance } => sponge(c, saturate, strength * cover, vibrance),
            };
            *o = [new[0], new[1], new[2], o[3]];
        }
    }
}

fn open_tone(session: &mut StudioSession, params: &Value, dodge: bool) -> Result<Opened, String> {
    let v = read(TONE_SPECS, params)?;
    let range = [Range::Shadows, Range::Midtones, Range::Highlights][v.choice("range").min(2)];
    let target = Target::open(session, plane(&v))?;
    let kind = ToneKind::Tone { dodge, range, exposure: v.float("exposure") / 100.0, protect: v.bool("protectTones") };
    Ok(Opened::brush(if dodge { "Dodge" } else { "Burn" }, target, RoundBrush::from_values(&v), EffectTool::new(Tone(kind))))
}

pub fn open_dodge(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    open_tone(session, params, true)
}

pub fn open_burn(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    open_tone(session, params, false)
}

pub fn open_sponge(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    let v = read(SPONGE_SPECS, params)?;
    let target = Target::open(session, super::canvas::Plane::Pixels)?;
    let kind = ToneKind::Sponge { saturate: v.choice("mode") == 1, strength: v.float("strength") / 100.0, vibrance: v.bool("vibrance") };
    Ok(Opened::brush("Sponge", target, RoundBrush::from_values(&v), EffectTool::new(Tone(kind))))
}

// ---- Tools that change their own result again: Blur, Sharpen, Smudge ----

/// The current pixels of a stroke in full precision, with premultiplied alpha.
pub struct Work {
    tiles: Tiles,
    base: Image,
}

pub fn premul(p: Px) -> Px {
    [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
}

impl Work {
    pub fn new(base: Image) -> Self {
        Self { tiles: Tiles::new(4), base }
    }

    pub fn load(&self, area: Bounds) -> Vec<Px> {
        let w = area.w();
        let mut out = vec![CLEAR; area.area()];
        rows_mut(&mut out, w, area.area(), |j, row| {
            let y = area.y0 + j as i32;
            self.base.read_row(y, area.x0, row);
            row.iter_mut().for_each(|p| *p = premul(*p));
            self.tiles.overlay_row(y, area.x0, row);
        });
        out
    }

    pub fn store(&mut self, area: Bounds, px: &[Px]) {
        let base = &self.base;
        self.tiles.store(area, px.as_flattened(), |b, t| {
            let w = b.w();
            for (j, row) in t.chunks_exact_mut(w * 4).enumerate() {
                let mut line = vec![CLEAR; w];
                base.read_row(b.y0 + j as i32, b.x0, &mut line);
                for (o, p) in row.chunks_exact_mut(4).zip(line) {
                    o.copy_from_slice(&premul(p));
                }
            }
        });
    }

    /// Writes the pixels of `area` into the layer.
    pub fn render(&self, target: &mut Target, session: &mut StudioSession, area: Bounds) -> Result<(), String> {
        let (before, lock) = (target.before.clone(), target.alpha_lock);
        target.render(session, area, &|y, x0, out| {
            before.read_row(y, x0, out);
            let mut now: Vec<Px> = out.iter().map(|p| premul(*p)).collect();
            let old = now.clone();
            self.tiles.overlay_row(y, x0, &mut now);
            for ((o, n), p) in out.iter_mut().zip(now).zip(old) {
                if n != p {
                    let c = unpremul(n);
                    *o = if !lock {
                        c
                    } else if n[3] > 0.0 {
                        [c[0], c[1], c[2], o[3]]
                    } else {
                        *o
                    };
                }
            }
        })
    }
}

pub const BLUR_SPECS: &[ParamSpec] = specs![
    brush_specs(50.0, 0.0, 25.0),
    [ParamSpec::float("strength", "Strength", Unit::Percent, 1.0, 100.0, 50.0), ParamSpec::float("radius", "Radius", Unit::Pixels, 0.5, 20.0, 2.0),],
    PLANE
];
pub const SHARPEN_SPECS: &[ParamSpec] = specs![
    brush_specs(50.0, 0.0, 25.0),
    [
        ParamSpec::float("strength", "Strength", Unit::Percent, 1.0, 100.0, 50.0),
        ParamSpec::float("radius", "Radius", Unit::Pixels, 0.5, 20.0, 1.0),
        ParamSpec::bool("protectDetail", "Protect Detail", true),
    ],
    PLANE
];

struct Focus {
    work: Work,
    strength: f32,
    kernel: Vec<f32>,
    sharpen: bool,
    protect: bool,
}

impl DabTool for Focus {
    fn dabs(&mut self, target: &mut Target, session: &mut StudioSession, dabs: &[Dab]) -> Result<Bounds, String> {
        for d in dabs {
            let r = (self.kernel.len() / 2) as i32;
            let wide = d.area.grow(r).intersect(target.canvas);
            let src = self.work.load(wide);
            let (w, h) = (wide.w(), wide.h());
            // The weights at the edge of the canvas have the sum 1 too, so a constant color stays.
            let sum = |line: &dyn Fn(usize) -> Px, at: usize, n: usize| {
                let r = r as usize;
                let (a, b) = (at.saturating_sub(r), (at + r).min(n - 1));
                let (mut s, mut m) = (CLEAR, 0.0);
                for i in a..=b {
                    let (k, p) = (self.kernel[r + i - at], line(i));
                    m += k;
                    for c in 0..4 {
                        s[c] += k * p[c];
                    }
                }
                s.map(|v| v / m)
            };
            let mut across = vec![CLEAR; src.len()];
            rows_mut(&mut across, w, src.len(), |y, row| {
                for (x, o) in row.iter_mut().enumerate() {
                    *o = sum(&|i| src[y * w + i], x, w);
                }
            });
            let mut new = self.work.load(d.area);
            let dw = d.area.w();
            let (ox, oy) = ((d.area.x0 - wide.x0) as usize, (d.area.y0 - wide.y0) as usize);
            rows_mut(&mut new, dw, d.area.area(), |j, row| {
                let mut weight = vec![1.0; dw];
                target.selection_row(d.area.y0 + j as i32, d.area.x0, &mut weight);
                for (i, o) in row.iter_mut().enumerate() {
                    let t = d.cover[j * dw + i] * weight[i] * self.strength;
                    if t <= 0.0 {
                        continue;
                    }
                    let (x, y) = (ox + i, oy + j);
                    let soft = sum(&|k| across[k * w + x], y, h);
                    if self.sharpen {
                        let (mut lo, mut hi) = (*o, *o);
                        if self.protect {
                            for v in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                                for u in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                                    let p = src[v * w + u];
                                    for c in 0..3 {
                                        lo[c] = lo[c].min(p[c]);
                                        hi[c] = hi[c].max(p[c]);
                                    }
                                }
                            }
                        }
                        for c in 0..3 {
                            let mut v = o[c] + (o[c] - soft[c]) * 2.0 * t;
                            if self.protect {
                                v = v.clamp(lo[c], hi[c]);
                            }
                            o[c] = v.clamp(0.0, o[3].max(o[c]));
                        }
                    } else {
                        for c in 0..4 {
                            o[c] += (soft[c] - o[c]) * t;
                        }
                    }
                }
            });
            self.work.store(d.area, &new);
        }
        let area = dabs_area(dabs);
        self.work.render(target, session, area)?;
        Ok(area)
    }
}

fn open_focus(session: &mut StudioSession, params: &Value, sharpen: bool) -> Result<Opened, String> {
    let v = read(if sharpen { SHARPEN_SPECS } else { BLUR_SPECS }, params)?;
    let target = Target::open(session, plane(&v))?;
    let tool = Focus {
        work: Work::new(target.before.clone()),
        strength: v.float("strength") / 100.0,
        kernel: gauss_kernel(v.float("radius")),
        sharpen,
        protect: sharpen && v.bool("protectDetail"),
    };
    Ok(Opened::brush(if sharpen { "Sharpen Tool" } else { "Blur Tool" }, target, RoundBrush::from_values(&v), tool))
}

pub fn open_blur(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    open_focus(session, params, false)
}

pub fn open_sharpen(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    open_focus(session, params, true)
}

pub const SMUDGE_SPECS: &[ParamSpec] = specs![
    brush_specs(50.0, 50.0, 5.0),
    [
        ParamSpec::float("strength", "Strength", Unit::Percent, 1.0, 100.0, 50.0),
        ParamSpec::bool("fingerPainting", "Finger Painting", false),
        ParamSpec::bool("sampleAllLayers", "Sample All Layers", false),
    ],
    PLANE
];

/// The largest smudge brush. The tool keeps a picture of the complete tip.
const MAX_SMUDGE: f32 = 2000.0;

struct Smudge {
    work: Work,
    strength: f32,
    /// The merged image for the option "Sample All Layers".
    all: Option<Image>,
    /// The color of the first tip for finger painting.
    finger: Option<Px>,
    radius: i32,
    /// The paint on the tip.
    tip: Vec<Px>,
}

impl DabTool for Smudge {
    fn start(&mut self, target: &mut Target, first: Sample) -> Result<(), String> {
        // The first position can be outside the canvas. The tip still gets its pixels there.
        let (cx, cy) = (first.x.floor() as i32, first.y.floor() as i32);
        self.tip = match self.finger {
            Some(c) => vec![premul(c); ((2 * self.radius + 1) as usize).pow(2)],
            None => self.under(target, cx, cy),
        };
        Ok(())
    }

    fn dabs(&mut self, target: &mut Target, session: &mut StudioSession, dabs: &[Dab]) -> Result<Bounds, String> {
        let (r, n) = (self.radius, (2 * self.radius + 1) as usize);
        for d in dabs {
            let (cx, cy) = (d.x.floor() as i32, d.y.floor() as i32);
            let under = self.under(target, cx, cy);
            let keep = self.strength;
            // This form gives exactly the old value when both colors are equal.
            rows_mut(&mut self.tip, n, n * n, |j, row| {
                for (p, q) in row.iter_mut().zip(&under[j * n..]) {
                    for c in 0..4 {
                        p[c] = q[c] + (p[c] - q[c]) * keep;
                    }
                }
            });
            let mut new = self.work.load(d.area);
            let (w, tip) = (d.area.w(), &self.tip);
            rows_mut(&mut new, w, d.area.area(), |j, row| {
                let y = d.area.y0 + j as i32;
                let mut weight = vec![1.0; w];
                target.selection_row(y, d.area.x0, &mut weight);
                for (i, o) in row.iter_mut().enumerate() {
                    let t = d.cover[j * w + i] * weight[i];
                    let (u, v) = (d.area.x0 + i as i32 - cx + r, y - cy + r);
                    if t > 0.0 && u >= 0 && v >= 0 && u < n as i32 && v < n as i32 {
                        let p = tip[v as usize * n + u as usize];
                        for c in 0..4 {
                            o[c] += (p[c] - o[c]) * t;
                        }
                    }
                }
            });
            self.work.store(d.area, &new);
        }
        let area = dabs_area(dabs);
        self.work.render(target, session, area)?;
        Ok(area)
    }
}

impl Smudge {
    fn under(&self, target: &Target, cx: i32, cy: i32) -> Vec<Px> {
        under_tip(&self.work, self.all.as_ref(), target, self.radius, cx, cy)
    }
}

/// The premultiplied pixels in the square around the tip. Outside the canvas, the pixels of
/// the edge continue. `all` replaces the pixels of the stroke as the source.
pub fn under_tip(work: &Work, all: Option<&Image>, target: &Target, r: i32, cx: i32, cy: i32) -> Vec<Px> {
    let (n, c) = ((2 * r + 1) as usize, target.canvas);
    let tip = Bounds::new(cx - r, cy - r, cx + r + 1, cy + r + 1);
    let clamp = |v: i32, lo: i32, hi: i32| v.clamp(lo, (hi - 1).max(lo));
    let area =
        Bounds::new(clamp(tip.x0, c.x0, c.x1), clamp(tip.y0, c.y0, c.y1), clamp(tip.x1 - 1, c.x0, c.x1) + 1, clamp(tip.y1 - 1, c.y0, c.y1) + 1);
    let px = match all {
        Some(im) => im.read(area).into_iter().map(premul).collect(),
        None => work.load(area),
    };
    let mut out = vec![CLEAR; n * n];
    rows_mut(&mut out, n, n * n, |j, row| {
        let y = (clamp(tip.y0 + j as i32, area.y0, area.y1) - area.y0) as usize;
        for (i, o) in row.iter_mut().enumerate() {
            let x = (clamp(tip.x0 + i as i32, area.x0, area.x1) - area.x0) as usize;
            *o = px[y * area.w() + x];
        }
    });
    out
}

pub fn open_smudge(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    let v = read(SMUDGE_SPECS, params)?;
    if v.float("size") > MAX_SMUDGE {
        return Err(format!("`size` must be between 1 and {MAX_SMUDGE} for the Smudge tool"));
    }
    let f = rgb_of(session.foreground);
    let (target, all) =
        with_target(session, plane(&v), |session, target| Ok(v.bool("sampleAllLayers").then(|| sampled(session, target, SampleFrom::All, false))))?;
    let tool = Smudge {
        work: Work::new(target.before.clone()),
        strength: v.float("strength") / 100.0,
        all,
        finger: v.bool("fingerPainting").then_some([f[0], f[1], f[2], 1.0]),
        radius: (v.float("size") / 2.0).ceil() as i32 + 1,
        tip: Vec::new(),
    };
    Ok(Opened::brush("Smudge", target, RoundBrush::from_values(&v), tool))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dodge_never_darkens_and_burn_never_lightens() {
        for range in [Range::Shadows, Range::Midtones, Range::Highlights] {
            for protect in [false, true] {
                for e in [0.1, 0.5, 1.0] {
                    let mut last = [-1.0f32; 2];
                    for i in 0..=255 {
                        let v = i as f32 / 255.0;
                        let (up, down) = (tone([v; 3], true, range, e, protect)[0], tone([v; 3], false, range, e, protect)[0]);
                        assert!(up >= v - 1e-6 && down <= v + 1e-6, "{range:?} {protect} {e} {v}: {up} {down}");
                        assert!(up >= last[0] - 1e-6 && down >= last[1] - 1e-6, "a lighter pixel stays lighter: {range:?} {protect} {e} {v}");
                        last = [up, down];
                    }
                }
            }
        }
    }

    #[test]
    fn protected_tones_keep_black_white_and_the_hue() {
        for range in [Range::Shadows, Range::Midtones, Range::Highlights] {
            for dodge in [true, false] {
                assert_eq!(tone([0.0; 3], dodge, range, 1.0, true), [0.0; 3]);
                assert_eq!(tone([1.0; 3], dodge, range, 1.0, true), [1.0; 3]);
                let c = tone([0.4, 0.2, 0.1], dodge, range, 0.7, true);
                assert!((c[0] / c[1] - 2.0).abs() < 1e-3 && (c[1] / c[2] - 2.0).abs() < 1e-3, "{c:?}");
            }
        }
        // Without protection, midtones keep black and white, and the other ranges do not.
        assert_eq!(tone([0.0, 1.0, 0.0], true, Range::Midtones, 1.0, false), [0.0, 1.0, 0.0]);
        assert!(tone([0.0; 3], true, Range::Shadows, 1.0, false)[0] > 0.3);
        assert!(tone([1.0; 3], false, Range::Highlights, 1.0, false)[0] < 0.7);
    }

    #[test]
    fn the_sponge_changes_saturation_and_keeps_luma() {
        let c = [0.6, 0.4, 0.3];
        assert_eq!(sponge(c, false, 1.0, false).map(|v| (v * 1e4).round()), [(luma(c) * 1e4).round(); 3]);
        let more = sponge(c, true, 0.5, false);
        assert!(sat(more) > sat(c) * 1.4 && (luma(more) - luma(c)).abs() < 1e-5);
        let gray = [0.5; 3];
        assert!(sat(sponge(gray, true, 1.0, true)) < 1e-6);
    }
}
