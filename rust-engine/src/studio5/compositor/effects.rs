//! Layer effects: the settings that are ready to draw, and the jobs that compute the
//! coverage of an effect from the shape of the layer.

use std::sync::Arc;

use super::buffer::{Plane, Rect, tile_rect, u16_to_unit, unit_to_u16};
use super::field;
use super::hash::Hasher;
use super::options::{BlendOptions, GlobalLight};
use super::paint::{Curve, GradientPaint, Paint, PatternPaint, Ramp, shaped, shrink, working};
use super::sources::finite;
use super::style::{BevelStyle, BevelTechnique, EffectFill, GlowSource, GradientFill, LayerStyle, PatternFill, Shadow, StrokePosition};
use crate::rt_core::color::BlendMode;
use crate::rt_core::raster::Surface;

/// The largest size of an effect in pixels. Photoshop has a limit of 250 or 500 pixels.
pub const MAX_SIZE: f32 = 500.0;
/// The height of a white texture pixel in document pixels at a texture depth of 100 %.
const TEXTURE_HEIGHT: f32 = 4.0;
/// The size for [`field::blur`] that gives the blur of Photoshop for a shadow, a glow or a satin with this size.
///
/// [`field::blur`] ends a hard edge at the distance `size`, and its standard deviation is a third of this distance. The standard
/// deviation of Photoshop is 0.4 of the size. Two files that Photoshop wrote agree with this rule: a glow with a size of 40
/// pixels and a shadow with a size of 9 pixels. See `docs/studio5/psd.md`.
fn soft(size: f32) -> f32 {
    (size * 1.2 - 0.9).max(size)
}

/// The value of a flat surface in the coverage of a bevel.
pub const FLAT: u16 = 0x8000;

/// A computation that needs the shape around each pixel. The result is one plane.
#[derive(Clone)]
pub enum Job {
    /// Grow by `grow`, then blur by `blur`. An inner effect uses the inverse of the shape.
    Soft {
        inside: bool,
        dx: i32,
        dy: i32,
        grow: f32,
        blur: f32,
    },
    /// A linear falloff with the exact distance: 1 up to `full` and 0 at `size`.
    Precise {
        inside: bool,
        full: f32,
        size: f32,
    },
    /// The difference of two blurred and shifted copies.
    Satin {
        dx: i32,
        dy: i32,
        blur: f32,
    },
    /// The band between `inner` pixels inside the edge and `outer` pixels outside it.
    Stroke {
        inner: f32,
        outer: f32,
    },
    Bevel(Box<BevelJob>),
}

#[derive(Clone)]
pub struct BevelJob {
    style: BevelStyle,
    technique: BevelTechnique,
    size: f32,
    soften: f32,
    /// The height of the relief in pixels. Negative for the direction "Down".
    height: f32,
    light: [f32; 3],
    contour: Option<Curve>,
    /// The band of the stroke, for the style "Stroke Emboss".
    band: (f32, f32),
    texture: Option<Texture>,
    /// The hash of the contour and the texture.
    extra: u128,
}

#[derive(Clone)]
struct Texture {
    paint: PatternPaint,
    height: f32,
}

impl Job {
    /// The part of the shape that the job reads for the output rectangle `out`.
    pub fn window(&self, out: Rect) -> Rect {
        let grow_margin = |d: f32| if d > 0.0 { field::distance_margin(d) + 1 } else { 0 };
        match self {
            Job::Soft { dx, dy, grow, blur, .. } => out.shift(-dx, -dy).expand(field::blur_margin(*blur) + grow_margin(*grow)),
            Job::Precise { size, .. } => out.expand(grow_margin(*size)),
            Job::Satin { dx, dy, blur } => out.expand(field::blur_margin(*blur) + dx.abs().max(dy.abs())),
            Job::Stroke { inner, outer } => out.expand(grow_margin(inner.max(*outer).max(0.01))),
            Job::Bevel(b) => {
                let out = out.expand(field::blur_margin(b.soften) + 1);
                if b.uses_blur() {
                    out.expand(field::blur_margin(b.blur_size()))
                } else {
                    out.expand(field::blur_margin(b.smoothing()) + grow_margin(b.reach()))
                }
            }
        }
    }

    /// The result for a shape that is completely empty or completely full in the window.
    pub fn uniform(&self, full: bool) -> Option<u16> {
        match self {
            Job::Soft { inside, .. } | Job::Precise { inside, .. } => Some(if full != *inside { u16::MAX } else { 0 }),
            Job::Satin { .. } | Job::Stroke { .. } => Some(0),
            Job::Bevel(b) if b.texture.is_some() => None,
            Job::Bevel(_) => Some(FLAT),
        }
    }

    /// Adds the parameters to a cache key.
    pub fn feed(&self, h: &mut Hasher) {
        match self {
            Job::Soft { inside, dx, dy, grow, blur } => {
                h.word(1 + *inside as u64);
                h.word(*dx as u64);
                h.word(*dy as u64);
                h.float(*grow);
                h.float(*blur);
            }
            Job::Precise { inside, full, size } => {
                h.word(3 + *inside as u64);
                h.float(*full);
                h.float(*size);
            }
            Job::Satin { dx, dy, blur } => {
                h.word(5);
                h.word(*dx as u64);
                h.word(*dy as u64);
                h.float(*blur);
            }
            Job::Stroke { inner, outer } => {
                h.word(6);
                h.float(*inner);
                h.float(*outer);
            }
            Job::Bevel(b) => {
                h.word(7);
                h.word(b.style as u64 | (b.technique as u64) << 8);
                for v in [b.size, b.soften, b.height, b.light[0], b.light[1], b.light[2], b.band.0, b.band.1] {
                    h.float(v);
                }
                h.key(b.extra);
            }
        }
    }

    /// Computes the plane. `src` must cover [`Job::window`] of `out`.
    pub fn run(&self, src: &Plane, out: Rect) -> Plane {
        match self {
            Job::Soft { inside, dx, dy, grow, blur } => {
                let at = out.shift(-dx, -dy);
                let mid = at.expand(field::blur_margin(*blur));
                let grown = if *grow > 0.0 {
                    let s = field::shape(src);
                    if *inside { field::grow_outside(src, &s, mid, *grow) } else { field::grow(src, &s, mid, *grow) }
                } else {
                    let mut p = src.cut(mid);
                    if *inside {
                        p.data.iter_mut().for_each(|v| *v = u16::MAX - *v);
                    }
                    p
                };
                let mut p = field::blur(&grown, at, *blur);
                p.rect = out;
                p
            }
            Job::Precise { inside, full, size } => {
                let s = field::shape(src);
                let f = field::distance(&s, *inside, out, *size);
                let ramp = (size - full).max(1.0);
                field::plane_from(out, |y, row| {
                    let (dist, strength) = f.row(y);
                    for (i, v) in row.iter_mut().enumerate() {
                        let k = if *inside { 1.0 } else { u16_to_unit(strength[i]) };
                        *v = unit_to_u16((size - dist[i]) / ramp).min(unit_to_u16(k));
                    }
                })
            }
            Job::Satin { dx, dy, blur } => {
                let b = field::blur(src, out.expand(dx.abs().max(dy.abs())), *blur);
                field::plane_from(out, |y, row| {
                    let (p, q) = (b.row(y + dy), b.row(y - dy));
                    let x = out.x0 - b.rect.x0;
                    for (i, v) in row.iter_mut().enumerate() {
                        let i = x + i as i32;
                        *v = p[(i + dx) as usize].abs_diff(q[(i - dx) as usize]);
                    }
                })
            }
            Job::Stroke { inner, outer } => {
                let s = field::shape(src);
                let out_field = (*outer > 0.0).then(|| field::distance(&s, false, out, *outer));
                let in_field = (*inner > 0.0).then(|| field::distance(&s, true, out, *inner));
                field::plane_from(out, |y, row| {
                    let cover = &s.cover.row(y)[(out.x0 - s.cover.rect.x0) as usize..];
                    let far = out_field.as_ref().map(|f| f.row(y).0);
                    let near = in_field.as_ref().map(|f| f.row(y).0);
                    for (i, v) in row.iter_mut().enumerate() {
                        let c = u16_to_unit(cover[i]);
                        let big = far.map_or(c, |d| field::grown(d[i], *outer));
                        let small = near.map_or(c, |d| 1.0 - field::grown(d[i], *inner));
                        *v = unit_to_u16(big - small);
                    }
                })
            }
            Job::Bevel(b) => b.run(src, out),
        }
    }
}

impl BevelJob {
    fn uses_blur(&self) -> bool {
        self.technique == BevelTechnique::Smooth && self.style != BevelStyle::StrokeEmboss
    }

    /// The size for [`field::blur`]. The blur of a bevel is 1.5 times the blur of a shadow with the same size. An inner bevel
    /// that Photoshop drew (a circle with a size of 100 pixels) agrees with this rule. The other styles have no measurement.
    fn blur_size(&self) -> f32 {
        let size = match self.style {
            BevelStyle::OuterBevel | BevelStyle::InnerBevel => self.size,
            _ => self.size * 0.5,
        };
        soft(size * 1.5)
    }

    /// The largest distance from the edge that changes the height.
    fn reach(&self) -> f32 {
        let (inner, outer) = self.band;
        match self.style {
            BevelStyle::OuterBevel | BevelStyle::InnerBevel => self.size + 1.0,
            BevelStyle::Emboss | BevelStyle::PillowEmboss => self.size * 0.5 + 1.0,
            BevelStyle::StrokeEmboss => ((inner - outer) * 0.5).abs() + self.size * 0.5 + 1.0,
        }
    }

    /// "Chisel Soft" removes the detail of a hard edge from the height. The stroke emboss
    /// with the smooth technique uses the same method.
    fn smoothing(&self) -> f32 {
        let soft = self.technique == BevelTechnique::ChiselSoft || self.style == BevelStyle::StrokeEmboss;
        if soft && self.technique != BevelTechnique::ChiselHard { (self.size * 0.3).clamp(1.0, 12.0) } else { 0.0 }
    }

    /// The height from 0 (low) to 1 (high) for one rectangle.
    fn heights(&self, src: &Plane, rect: Rect) -> Vec<f32> {
        let mut h = vec![0f32; rect.area()];
        let w = rect.w();
        if self.uses_blur() {
            let b = field::blur(src, rect, self.blur_size());
            for (v, p) in h.iter_mut().zip(&b.data) {
                let p = u16_to_unit(*p);
                *v = match self.style {
                    BevelStyle::InnerBevel => 2.0 * p - 1.0,
                    BevelStyle::OuterBevel => 2.0 * p,
                    BevelStyle::PillowEmboss => (2.0 * p - 1.0).abs(),
                    _ => p,
                };
            }
        } else {
            let s = field::shape(src);
            let wide = rect.expand(field::blur_margin(self.smoothing()));
            let reach = self.reach();
            let needs = |outside: bool| match self.style {
                BevelStyle::InnerBevel => outside,
                BevelStyle::OuterBevel => !outside,
                _ => true,
            };
            let to_shape = needs(false).then(|| field::distance(&s, false, wide, reach));
            let to_outside = needs(true).then(|| field::distance(&s, true, wide, reach));
            let ww = wide.w();
            let mut raw = vec![0f32; wide.area()];
            let (inner, outer) = self.band;
            let mid = (inner - outer) * 0.5;
            for (i, v) in raw.iter_mut().enumerate() {
                let y = wide.y0 + (i / ww) as i32;
                let x = i % ww;
                let cover = s.cover.row(y)[(wide.x0 - s.cover.rect.x0) as usize + x];
                // The signed distance from the edge to the center of the pixel, positive
                // inside the shape.
                let far = |f: &Option<field::Field>| f.as_ref().map_or(-1.0, |f| f.dist[i]).min(1e6) + 0.5;
                let d =
                    if self.style == BevelStyle::InnerBevel || cover >= 0x8000 && to_outside.is_some() { far(&to_outside) } else { -far(&to_shape) };
                *v = match self.style {
                    BevelStyle::InnerBevel => (d / self.size).min(1.0),
                    BevelStyle::OuterBevel => (1.0 + d / self.size).max(0.0),
                    BevelStyle::Emboss => (0.5 + d / self.size).clamp(0.0, 1.0),
                    BevelStyle::PillowEmboss => (d.abs() / (self.size * 0.5)).min(1.0),
                    BevelStyle::StrokeEmboss => (0.5 + (d - mid) / self.size).clamp(0.0, 1.0),
                };
            }
            if self.smoothing() > 0.0 {
                let p = Plane { rect: wide, data: raw.iter().map(|v| unit_to_u16(*v)).collect() };
                let p = field::blur(&p, rect, self.smoothing());
                h = p.data.iter().map(|v| u16_to_unit(*v)).collect();
            } else {
                h = raw;
            }
        }
        if self.contour.is_some() {
            h.iter_mut().for_each(|v| *v = shaped(&self.contour, *v));
        }
        let scale = match self.style {
            BevelStyle::PillowEmboss => self.height * 0.5,
            _ => self.height,
        };
        h.iter_mut().for_each(|v| *v *= scale);
        if let Some(t) = &self.texture {
            for (i, v) in h.iter_mut().enumerate() {
                *v += t.height * t.paint.brightness(rect.x0 + (i % w) as i32, rect.y0 + (i / w) as i32);
            }
        }
        h
    }

    /// The light on the relief. [`FLAT`] is the light on a flat surface, larger values are
    /// highlights and smaller values are shadows.
    fn run(&self, src: &Plane, out: Rect) -> Plane {
        let lit = out.expand(field::blur_margin(self.soften));
        let around = lit.expand(1);
        let h = self.heights(src, around);
        let w = around.w();
        let [lx, ly, lz] = self.light;
        let p = field::plane_from(lit, |y, row| {
            let o = (y - around.y0) as usize * w;
            for (i, v) in row.iter_mut().enumerate() {
                let c = o + i + 1;
                let gx = (h[c + 1] - h[c - 1]) * 0.5;
                let gy = (h[c + w] - h[c - w]) * 0.5;
                let n = (lz - gx * lx - gy * ly) / (1.0 + gx * gx + gy * gy).sqrt();
                let s = if n >= lz { (n - lz) / (1.0 - lz).max(1e-3) } else { (n - lz) / lz.max(1e-3) };
                *v = (FLAT as f32 + s.clamp(-1.0, 1.0) * 32767.0 + 0.5) as u16;
            }
        });
        field::blur(&p, out, self.soften)
    }
}

pub struct FxShadow {
    pub job: usize,
    pub blend: BlendMode,
    pub color: [f32; 3],
    pub opacity: f32,
    pub contour: Option<Curve>,
    pub noise: f32,
    pub seed: u32,
    pub knocks_out: bool,
}

pub enum GlowFill {
    Color([f32; 3]),
    Ramp(Ramp),
}

pub struct FxGlow {
    pub job: usize,
    pub blend: BlendMode,
    pub opacity: f32,
    pub fill: GlowFill,
    pub contour: Option<Curve>,
    pub range: f32,
    pub noise: f32,
    pub jitter: f32,
    pub seed: u32,
    /// The glow starts at the center of the layer.
    pub center: bool,
    /// The width of the glow, for the outer edge of an opaque gradient.
    pub size: f32,
}

pub struct FxSatin {
    pub job: usize,
    pub blend: BlendMode,
    pub color: [f32; 3],
    pub opacity: f32,
    pub contour: Option<Curve>,
    pub invert: bool,
}

pub struct FxOverlay {
    pub blend: BlendMode,
    pub opacity: f32,
    pub paint: Paint,
}

pub struct FxStroke {
    pub job: usize,
    pub blend: BlendMode,
    pub opacity: f32,
    pub paint: Paint,
}

pub enum BevelCover {
    Inside,
    Outside,
    Everywhere,
    /// The band of the stroke with this job.
    Stroke(usize),
}

pub struct FxBevel {
    pub job: usize,
    pub gloss: Option<Curve>,
    pub highlight: (BlendMode, [f32; 3], f32),
    pub shadow: (BlendMode, [f32; 3], f32),
    pub cover: BevelCover,
}

/// All visible effects of a layer with checked values.
#[derive(Default)]
pub struct Fx {
    pub jobs: Vec<Job>,
    pub drop_shadows: Vec<FxShadow>,
    pub outer_glow: Option<FxGlow>,
    pub overlays: Vec<FxOverlay>,
    pub satin: Option<FxSatin>,
    pub inner_glow: Option<FxGlow>,
    pub inner_shadows: Vec<FxShadow>,
    pub strokes: Vec<FxStroke>,
    pub bevel: Option<FxBevel>,
}

/// What the effects need to know about the layer and the document.
pub struct FxContext<'a> {
    pub linear: bool,
    pub light: GlobalLight,
    /// The box around the visible pixels of the layer.
    pub bounds: Rect,
    pub doc: Rect,
    /// The position of the layer, for patterns that move with the layer.
    pub origin: (i32, i32),
    pub find_pattern: &'a dyn Fn(&PatternFill) -> Option<Arc<Surface>>,
}

fn unit(v: f32, default: f32) -> f32 {
    finite(v, default, 0.0, 1.0)
}

fn offset(angle_deg: f32, distance: f32) -> (i32, i32) {
    let a = finite(angle_deg, 0.0, -1e6, 1e6).to_radians();
    let d = finite(distance, 0.0, 0.0, 30000.0);
    ((-a.cos() * d).round() as i32, (a.sin() * d).round() as i32)
}

impl FxContext<'_> {
    /// The gradient of an effect. `area` is the box of the layer with the effect.
    pub fn gradient(&self, g: &GradientFill, area: Rect) -> GradientPaint {
        let area = if g.align_with_layer && !area.is_empty() { area } else { self.doc };
        GradientPaint::new(g, area, self.linear)
    }

    /// The pattern at its position. A pattern below 100 % becomes a smaller image first, so
    /// that each pattern pixel has an influence.
    pub fn pattern(&self, p: &PatternFill) -> Option<PatternPaint> {
        let tile = (self.find_pattern)(p)?;
        if tile.data.len() < tile.w as usize * tile.h as usize * 4 || tile.w == 0 || tile.h == 0 {
            return None;
        }
        let scale = finite(p.scale, 1.0, 0.01, 100.0);
        let at = |v: f32, o: i32| (finite(v, 0.0, -1e6, 1e6).round() as i32) + if p.link_with_layer { o } else { 0 };
        let origin = (at(p.offset.0, self.origin.0), at(p.offset.1, self.origin.1));
        Some(if scale < 1.0 {
            PatternPaint::new(Arc::new(shrink(&tile, scale)), origin, 1.0, self.linear)
        } else {
            PatternPaint::new(tile, origin, scale, self.linear)
        })
    }

    pub fn paint(&self, fill: &EffectFill, area: Rect) -> Paint {
        match fill {
            EffectFill::Color(c) => Paint::Solid(working(*c, self.linear), 1.0),
            EffectFill::Gradient(g) => Paint::Gradient(self.gradient(g, area)),
            EffectFill::Pattern(p) => self.pattern(p).map_or(Paint::Nothing, Paint::Pattern),
        }
    }
}

impl Fx {
    /// Checks the values of a style and prepares the jobs. Disabled effects and effects
    /// without a visible result are left out.
    pub fn new(style: &LayerStyle, opts: &BlendOptions, cx: &FxContext) -> Fx {
        let mut fx = Fx::default();
        if !style.enabled {
            return fx;
        }
        let angle = |own: f32, global: bool| if global { cx.light.angle_deg } else { own };
        for (i, s) in style.drop_shadows.iter().enumerate() {
            fx.shadow(s, false, angle(s.angle_deg, s.use_global_light), 0x100 + i as u32, cx.linear)
                .into_iter()
                .for_each(|s| fx.drop_shadows.push(s));
        }
        for (i, s) in style.inner_shadows.iter().enumerate() {
            fx.shadow(s, true, angle(s.angle_deg, s.use_global_light), 0x200 + i as u32, cx.linear)
                .into_iter()
                .for_each(|s| fx.inner_shadows.push(s));
        }
        for inside in [false, true] {
            let Some(g) = (if inside { &style.inner_glow } else { &style.outer_glow }) else { continue };
            let opacity = unit(g.opacity, 1.0);
            let fill = match &g.fill {
                EffectFill::Color(c) => GlowFill::Color(working(*c, cx.linear)),
                EffectFill::Gradient(g) => {
                    let mut stops = g.stops.clone();
                    if g.reverse {
                        stops.iter_mut().for_each(|s| s.pos = 1.0 - s.pos);
                        stops.reverse();
                    }
                    GlowFill::Ramp(Ramp::new(&stops, g.smoothness, cx.linear))
                }
                // A glow has no position for a pattern.
                EffectFill::Pattern(_) => continue,
            };
            if !g.enabled || opacity <= 0.0 {
                continue;
            }
            let size = finite(g.size, 0.0, 0.0, MAX_SIZE);
            let full = size * unit(g.spread, 0.0);
            let job = if g.precise { Job::Precise { inside, full, size } } else { Job::Soft { inside, dx: 0, dy: 0, grow: full, blur: soft(size - full) } };
            fx.jobs.push(job);
            let out = FxGlow {
                job: fx.jobs.len() - 1,
                blend: g.blend,
                opacity,
                fill,
                contour: Curve::new(&g.contour),
                range: finite(g.range, 0.5, 0.01, 1.0),
                noise: unit(g.noise, 0.0),
                jitter: unit(g.jitter, 0.0),
                seed: 0x300 + inside as u32,
                center: inside && g.source == GlowSource::Center,
                size: size.max(1.0),
            };
            *(if inside { &mut fx.inner_glow } else { &mut fx.outer_glow }) = Some(out);
        }
        for o in &style.overlays {
            let opacity = unit(o.opacity, 1.0);
            if o.enabled && opacity > 0.0 {
                let paint = cx.paint(&o.fill, cx.bounds);
                if !matches!(paint, Paint::Nothing) {
                    fx.overlays.push(FxOverlay { blend: o.blend, opacity, paint });
                }
            }
        }
        if let Some(s) = style.satin.as_ref().filter(|s| s.enabled) {
            let opacity = unit(s.opacity, 1.0);
            let (dx, dy) = offset(s.angle_deg, finite(s.distance, 0.0, 0.0, 1000.0));
            if opacity > 0.0 {
                fx.jobs.push(Job::Satin { dx, dy, blur: soft(finite(s.size, 0.0, 0.0, MAX_SIZE)) });
                fx.satin = Some(FxSatin {
                    job: fx.jobs.len() - 1,
                    blend: s.blend,
                    color: working(s.color, cx.linear),
                    opacity,
                    contour: Curve::new(&s.contour),
                    invert: s.invert,
                });
            }
        }
        // The band of the uppermost visible stroke, for the style "Stroke Emboss".
        let mut band = None;
        for s in &style.strokes {
            let (size, opacity) = (finite(s.size, 0.0, 0.0, MAX_SIZE), unit(s.opacity, 1.0));
            if !s.enabled || size <= 0.0 || opacity <= 0.0 {
                continue;
            }
            let (inner, outer) = match s.position {
                StrokePosition::Outside => (0.0, size),
                StrokePosition::Inside => (size, 0.0),
                StrokePosition::Center => (size * 0.5, size * 0.5),
            };
            let paint = cx.paint(&s.fill, cx.bounds.expand(outer.ceil() as i32));
            if matches!(paint, Paint::Nothing) {
                continue;
            }
            fx.jobs.push(Job::Stroke { inner, outer });
            band = Some((fx.jobs.len() - 1, (inner, outer)));
            fx.strokes.push(FxStroke { job: fx.jobs.len() - 1, blend: s.blend, opacity, paint });
        }
        if let Some(b) = style.bevel.as_ref().filter(|b| b.enabled) {
            let size = finite(b.size, 0.0, 0.0, MAX_SIZE);
            let cover = match (b.style, band) {
                (BevelStyle::InnerBevel, _) => Some(BevelCover::Inside),
                (BevelStyle::OuterBevel, _) => Some(BevelCover::Outside),
                (BevelStyle::StrokeEmboss, Some((job, _))) => Some(BevelCover::Stroke(job)),
                // Without a stroke, there is no place for the relief.
                (BevelStyle::StrokeEmboss, None) => None,
                _ => Some(BevelCover::Everywhere),
            };
            if let (Some(cover), true) = (cover, size > 0.0) {
                let turn = angle(b.angle_deg, b.use_global_light);
                let high = if b.use_global_light { cx.light.altitude_deg } else { b.altitude_deg };
                let theta = finite(turn, 120.0, -1e6, 1e6).to_radians();
                let phi = finite(high, 30.0, 0.0, 90.0).to_radians();
                let height = size * finite(b.depth, 1.0, 0.0, 10.0) * if b.up { 1.0 } else { -1.0 };
                let mut extra = Hasher::new(0x4256);
                for p in &b.contour.0 {
                    extra.float(p.0);
                    extra.float(p.1);
                }
                let texture = opts.texture.as_ref().filter(|t| t.enabled).and_then(|t| {
                    let paint = cx.pattern(&t.pattern)?;
                    let sign = if t.invert { -1.0 } else { 1.0 };
                    let h = TEXTURE_HEIGHT * finite(t.depth, 1.0, -10.0, 10.0) * sign;
                    paint.feed(&mut extra);
                    extra.float(h);
                    Some(Texture { paint, height: h })
                });
                fx.jobs.push(Job::Bevel(Box::new(BevelJob {
                    style: b.style,
                    technique: b.technique,
                    size,
                    soften: finite(b.soften, 0.0, 0.0, 100.0),
                    height,
                    light: [phi.cos() * theta.cos(), -phi.cos() * theta.sin(), phi.sin()],
                    contour: Curve::new(&b.contour),
                    band: band.map_or((0.0, 0.0), |b| b.1),
                    texture,
                    extra: extra.finish(),
                })));
                fx.bevel = Some(FxBevel {
                    job: fx.jobs.len() - 1,
                    gloss: Curve::new(&b.gloss),
                    highlight: (b.highlight_blend, working(b.highlight_color, cx.linear), unit(b.highlight_opacity, 0.75)),
                    shadow: (b.shadow_blend, working(b.shadow_color, cx.linear), unit(b.shadow_opacity, 0.75)),
                    cover,
                });
            }
        }
        fx
    }

    fn shadow(&mut self, s: &Shadow, inside: bool, angle: f32, seed: u32, linear: bool) -> Option<FxShadow> {
        let opacity = unit(s.opacity, 1.0);
        if !s.enabled || opacity <= 0.0 {
            return None;
        }
        let (dx, dy) = offset(angle, s.distance);
        let size = finite(s.size, 0.0, 0.0, MAX_SIZE);
        let grow = size * unit(s.spread, 0.0);
        self.jobs.push(Job::Soft { inside, dx, dy, grow, blur: soft(size - grow) });
        Some(FxShadow {
            job: self.jobs.len() - 1,
            blend: s.blend,
            color: working(s.color, linear),
            opacity,
            contour: Curve::new(&s.contour),
            noise: unit(s.noise, 0.0),
            seed,
            knocks_out: s.knocks_out,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty() && self.overlays.is_empty()
    }

    /// The tiles around `out` that the jobs read.
    pub fn reach(&self, out: Rect) -> Rect {
        self.jobs.iter().fold(out, |r, j| r.union(&j.window(out)))
    }

    /// The largest rectangle in which the effects can be visible for a layer with the box
    /// `bounds`.
    pub fn extent(&self, bounds: Rect) -> Rect {
        if bounds.is_empty() {
            return bounds;
        }
        let mut r = bounds;
        for j in &self.jobs {
            r = r.union(&match j {
                Job::Soft { inside: false, dx, dy, grow, blur } => bounds.shift(*dx, *dy).expand((grow + blur).ceil() as i32 + 4),
                Job::Precise { inside: false, size, .. } => bounds.expand(size.ceil() as i32 + 2),
                Job::Stroke { outer, .. } => bounds.expand(outer.ceil() as i32 + 2),
                Job::Bevel(b) => bounds.expand((b.size.max(b.blur_size()) + b.soften).ceil() as i32 + 8),
                _ => bounds,
            });
        }
        r
    }
}

/// One tile of a job result: a plane, or one value for all pixels.
#[derive(Clone)]
pub enum Cover {
    Same(u16),
    Plane(Arc<Plane>),
}

impl Cover {
    /// The values of a row part inside one tile.
    pub fn row(&self, y: i32, x0: i32, out: &mut [f32]) {
        match self {
            Cover::Same(v) => out.fill(u16_to_unit(*v)),
            Cover::Plane(p) => {
                let row = &p.row(y)[(x0 - p.rect.x0) as usize..];
                for (o, v) in out.iter_mut().zip(row) {
                    *o = u16_to_unit(*v);
                }
            }
        }
    }

    pub fn is(&self, v: u16) -> bool {
        matches!(self, Cover::Same(s) if *s == v)
    }

    pub fn from_plane(p: Plane) -> Cover {
        match p.data.first() {
            Some(v) if p.data.iter().all(|x| x == v) => Cover::Same(*v),
            _ => Cover::Plane(Arc::new(p)),
        }
    }
}

/// Combines missing tiles into rectangles, so that one computation covers many tiles.
pub fn join_tiles(mut tiles: Vec<(i32, i32)>) -> Vec<Rect> {
    tiles.sort_by_key(|t| (t.1, t.0));
    // Runs of neighbors in each row: x0, x1, y0, y1.
    let mut runs: Vec<Rect> = Vec::new();
    for (tx, ty) in tiles {
        match runs.last_mut() {
            Some(r) if r.y0 == ty && r.x1 == tx => r.x1 += 1,
            _ => runs.push(Rect::new(tx, ty, tx + 1, ty + 1)),
        }
    }
    // Equal runs in neighbor rows become one rectangle.
    let mut out: Vec<Rect> = Vec::new();
    for r in runs {
        match out.iter_mut().rev().find(|o| o.x0 == r.x0 && o.x1 == r.x1 && o.y1 == r.y0) {
            Some(o) => o.y1 += 1,
            None => out.push(r),
        }
    }
    let px = |t: Rect| {
        let (a, b) = (tile_rect(t.x0, t.y0), tile_rect(t.x1 - 1, t.y1 - 1));
        Rect::new(a.x0, a.y0, b.x1, b.y1)
    };
    out.into_iter().map(px).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plane with a full square from 20 to 40.
    fn square(rect: Rect) -> Plane {
        field::plane_from(rect, |y, row| {
            for (i, v) in row.iter_mut().enumerate() {
                let x = rect.x0 + i as i32;
                *v = if (20..40).contains(&x) && (20..40).contains(&y) { u16::MAX } else { 0 };
            }
        })
    }

    fn run(job: Job, out: Rect) -> Plane {
        job.run(&square(job.window(out)), out)
    }

    fn at(p: &Plane, x: i32, y: i32) -> f32 {
        u16_to_unit(p.row(y)[(x - p.rect.x0) as usize])
    }

    const OUT: Rect = Rect { x0: 0, y0: 0, x1: 60, y1: 60 };

    #[test]
    fn a_hard_shadow_is_the_moved_shape() {
        let p = run(Job::Soft { inside: false, dx: 5, dy: 7, grow: 0.0, blur: 0.0 }, OUT);
        for (x, y, v) in [(24, 30, 0.0), (25, 27, 1.0), (44, 46, 1.0), (45, 46, 0.0), (30, 26, 0.0), (30, 47, 0.0)] {
            assert_eq!(at(&p, x, y), v, "{x},{y}");
        }
        let p = run(Job::Soft { inside: false, dx: 0, dy: 0, grow: 4.0, blur: 0.0 }, OUT);
        assert_eq!((at(&p, 16, 30), at(&p, 15, 30), at(&p, 43, 30), at(&p, 44, 30)), (1.0, 0.0, 1.0, 0.0));
        let p = run(Job::Soft { inside: true, dx: 3, dy: 0, grow: 0.0, blur: 0.0 }, OUT);
        assert_eq!((at(&p, 22, 30), at(&p, 23, 30), at(&p, 39, 30)), (1.0, 0.0, 0.0));
    }

    #[test]
    fn strokes_have_the_exact_width() {
        let row = |p: &Plane, y: i32| (0..60).map(|x| at(p, x, y)).collect::<Vec<_>>();
        let sum = |p: &Plane| row(p, 30).iter().sum::<f32>();
        let outside = run(Job::Stroke { inner: 0.0, outer: 3.0 }, OUT);
        assert_eq!((at(&outside, 17, 30), at(&outside, 16, 30), at(&outside, 20, 30)), (1.0, 0.0, 0.0));
        assert_eq!(sum(&outside), 6.0);
        let inside = run(Job::Stroke { inner: 3.0, outer: 0.0 }, OUT);
        assert_eq!((at(&inside, 19, 30), at(&inside, 20, 30), at(&inside, 22, 30), at(&inside, 23, 30)), (0.0, 1.0, 1.0, 0.0));
        // The corner of an inside stroke is square and the corner of an outside stroke is round.
        assert_eq!(at(&inside, 20, 20), 1.0);
        assert_eq!(at(&outside, 17, 17), 0.0);
        let center = run(Job::Stroke { inner: 1.5, outer: 1.5 }, OUT);
        for (x, v) in [(17, 0.0), (18, 0.5), (19, 1.0), (20, 1.0), (21, 0.5), (22, 0.0)] {
            assert!((at(&center, x, 30) - v).abs() < 1e-4, "{x}");
        }
    }

    #[test]
    fn the_precise_glow_is_linear() {
        let p = run(Job::Precise { inside: false, full: 0.0, size: 10.0 }, OUT);
        for d in 0..10 {
            assert!((at(&p, 19 - d, 30) - (10 - d) as f32 / 10.0).abs() < 1e-4, "{d}");
        }
        assert_eq!(at(&p, 9, 30), 0.0);
        let p = run(Job::Precise { inside: true, full: 5.0, size: 10.0 }, OUT);
        assert_eq!(at(&p, 24, 30), 1.0);
        assert!((at(&p, 27, 30) - 0.6).abs() < 1e-4);
        // The center is 10 pixels from both sides: the last step of the falloff.
        assert!((at(&p, 29, 30) - 0.2).abs() < 1e-4 && (at(&p, 30, 30) - 0.2).abs() < 1e-4);
        let p = run(Job::Precise { inside: true, full: 3.0, size: 6.0 }, OUT);
        assert!((at(&p, 24, 30) - 2.0 / 3.0).abs() < 1e-4 && (at(&p, 25, 30) - 1.0 / 3.0).abs() < 1e-4);
        assert_eq!(at(&p, 26, 30), 0.0);
    }

    #[test]
    fn satin_is_the_difference_of_two_copies() {
        let p = run(Job::Satin { dx: 5, dy: 0, blur: 0.0 }, OUT);
        // Copies at 15..35 and 25..45: the difference is in 15..25 and 35..45.
        assert_eq!((at(&p, 14, 30), at(&p, 15, 30), at(&p, 24, 30), at(&p, 25, 30)), (0.0, 1.0, 1.0, 0.0));
        assert_eq!((at(&p, 34, 30), at(&p, 35, 30), at(&p, 44, 30), at(&p, 45, 30)), (0.0, 1.0, 1.0, 0.0));
    }

    fn bevel(style: BevelStyle, technique: BevelTechnique, band: (f32, f32)) -> Job {
        // Light from the left with an altitude of 30 degrees.
        let (sin, cos) = 30f32.to_radians().sin_cos();
        Job::Bevel(Box::new(BevelJob {
            style,
            technique,
            size: 6.0,
            soften: 0.0,
            height: 6.0,
            light: [-cos, 0.0, sin],
            contour: None,
            band,
            texture: None,
            extra: 0,
        }))
    }

    fn light(p: &Plane, x: i32, y: i32) -> f32 {
        (p.row(y)[(x - p.rect.x0) as usize] as f32 - FLAT as f32) / 32767.0
    }

    #[test]
    fn a_hard_bevel_has_one_light_value_for_each_side() {
        let p = run(bevel(BevelStyle::InnerBevel, BevelTechnique::ChiselHard, (0.0, 0.0)), OUT);
        // The slope is 45 degrees. The left side points to the light.
        let lit = (0.5 + 0.75f32.sqrt()) / 2f32.sqrt();
        let high = (lit - 0.5) / 0.5;
        for x in 20..25 {
            assert!((light(&p, x, 30) - high).abs() < 2e-3, "{x}: {} and {high}", light(&p, x, 30));
            assert_eq!(light(&p, 59 - x, 30), -1.0, "{x}");
        }
        assert_eq!(p.row(30)[30], FLAT, "the center is flat");
        // The upper side is neither to the light nor away from it: 0.5 / sqrt(2) - 0.5.
        assert!((light(&p, 30, 22) - (0.5 / 2f32.sqrt() - 0.5) / 0.5).abs() < 2e-3);
        let p = run(bevel(BevelStyle::OuterBevel, BevelTechnique::ChiselHard, (0.0, 0.0)), OUT);
        assert!((light(&p, 16, 30) - high).abs() < 2e-3);
        assert_eq!(light(&p, 43, 30), -1.0);
        assert_eq!(p.row(30)[10], FLAT);
        let p = run(bevel(BevelStyle::PillowEmboss, BevelTechnique::ChiselHard, (0.0, 0.0)), OUT);
        assert!(light(&p, 21, 30) > 0.5 && light(&p, 18, 30) < -0.5, "the edge is a valley");
        let p = run(bevel(BevelStyle::StrokeEmboss, BevelTechnique::ChiselHard, (0.0, 6.0)), OUT);
        assert!((light(&p, 16, 30) - high).abs() < 2e-3);
        assert_eq!(p.row(30)[21], FLAT);
    }

    #[test]
    fn the_smooth_bevels_are_symmetric_and_end_at_the_size() {
        for style in [BevelStyle::InnerBevel, BevelStyle::OuterBevel, BevelStyle::Emboss] {
            for technique in [BevelTechnique::Smooth, BevelTechnique::ChiselSoft] {
                let mut job = bevel(style, technique, (0.0, 0.0));
                if let (Job::Bevel(b), BevelTechnique::ChiselSoft) = (&mut job, technique) {
                    // The smoothing reads 3 more pixels. With a size of 4, the center of the
                    // square is outside its reach.
                    (b.size, b.height) = (4.0, 4.0);
                }
                let p = run(job, OUT);
                let inner = if style == BevelStyle::OuterBevel { 18 } else { 21 };
                assert!(light(&p, inner, 30) > 0.1, "{style:?} {technique:?}");
                assert!(light(&p, 59 - inner, 30) < -0.1, "{style:?} {technique:?}");
                assert_eq!(p.row(30)[30], FLAT, "{style:?} {technique:?}");
                assert_eq!(p.row(30)[5], FLAT);
                for y in 10..30 {
                    assert_eq!(p.row(y)[22], p.row(59 - y)[22], "{style:?} {technique:?} {y}");
                }
            }
        }
    }

    #[test]
    fn missing_tiles_become_large_rectangles() {
        let all: Vec<(i32, i32)> = (0..3).flat_map(|y| (0..4).map(move |x| (x, y))).collect();
        assert_eq!(join_tiles(all), [Rect::new(0, 0, 512, 384)]);
        // A frame: the first row, both sides, and the last row.
        let frame: Vec<(i32, i32)> = (0..4).flat_map(|y| (0..4).map(move |x| (x, y))).filter(|(x, y)| x % 3 == 0 || y % 3 == 0).collect();
        let r = join_tiles(frame);
        assert_eq!(r.len(), 4);
        assert_eq!(r.iter().map(|r| r.area()).sum::<usize>(), 12 * 128 * 128);
        assert!(join_tiles(Vec::new()).is_empty());
    }
}
