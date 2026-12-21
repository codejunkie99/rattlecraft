//! Color glyphs: layers and gradients of `COLR` with `CPAL`, and pictures of `sbix` and `CBDT`.

use std::sync::Arc;

use ttf_parser::colr::{self, ClipBox, CompositeMode, GradientExtend};
use ttf_parser::{GlyphId, NormalizedCoordinate, RasterGlyphImage, RasterImageFormat, RgbaColor, Transform};

use super::fonts::FontInstance;
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::outline::{FillRule, Outline};

/// x' = a x + c y + e, y' = b x + d y + f.
pub type Matrix = [f32; 6];
/// Premultiplied red, green, blue and alpha from 0 to 1.
type Color = [f32; 4];

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
/// Limits for damaged fonts.
const MAX_STEPS: usize = 4000;
const MAX_LAYERS: usize = 16;

fn apply(m: Matrix, x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// The matrix that does `first` and then `second`.
fn then(first: Matrix, second: Matrix) -> Matrix {
    let (n, m) = (first, second);
    let (e, f) = apply(m, n[4], n[5]);
    [m[0] * n[0] + m[2] * n[1], m[1] * n[0] + m[3] * n[1], m[0] * n[2] + m[2] * n[3], m[1] * n[2] + m[3] * n[3], e, f]
}

fn invert(m: Matrix) -> Option<Matrix> {
    let d = m[0] * m[3] - m[1] * m[2];
    let out = [m[3] / d, -m[1] / d, -m[2] / d, m[0] / d, (m[2] * m[5] - m[3] * m[4]) / d, (m[1] * m[4] - m[0] * m[5]) / d];
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// Colors along a gradient.
#[derive(Clone, Debug)]
pub struct ColorLine {
    stops: Vec<(f32, Color)>,
    extend: GradientExtend,
}

impl ColorLine {
    fn new(stops: impl Iterator<Item = colr::ColorStop>, extend: GradientExtend) -> Self {
        let mut stops: Vec<(f32, Color)> = stops.take(1000).map(|s| (s.stop_offset, premultiplied(s.color))).collect();
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self { stops, extend }
    }

    fn at(&self, t: f32) -> Color {
        let (Some(first), Some(last)) = (self.stops.first(), self.stops.last()) else { return [0.0; 4] };
        let span = last.0 - first.0;
        if span <= 0.0 {
            return if t < first.0 { first.1 } else { last.1 };
        }
        let t = match self.extend {
            GradientExtend::Pad => t,
            GradientExtend::Repeat => first.0 + (t - first.0).rem_euclid(span),
            GradientExtend::Reflect => {
                let u = (t - first.0).rem_euclid(2.0 * span);
                first.0 + if u > span { 2.0 * span - u } else { u }
            }
        };
        let i = self.stops.partition_point(|s| s.0 <= t);
        if i == 0 {
            return first.1;
        }
        let (a, Some(b)) = (self.stops[i - 1], self.stops.get(i)) else { return last.1 };
        let k = (t - a.0) / (b.0 - a.0);
        std::array::from_fn(|c| a.1[c] + (b.1[c] - a.1[c]) * k)
    }
}

#[derive(Clone, Debug)]
pub enum Paint {
    Solid(Color),
    Linear {
        from: [f32; 2],
        to: [f32; 2],
        line: ColorLine,
    },
    Radial {
        from: [f32; 2],
        r0: f32,
        to: [f32; 2],
        r1: f32,
        line: ColorLine,
    },
    /// Angles in degrees, against the direction of the clock.
    Sweep {
        center: [f32; 2],
        start: f32,
        end: f32,
        line: ColorLine,
    },
    Picture(Arc<Surface>),
}

impl Paint {
    fn at(&self, x: f32, y: f32) -> Color {
        match self {
            Paint::Solid(c) => *c,
            Paint::Linear { from, to, line } => {
                let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
                let length = dx * dx + dy * dy;
                if length > 0.0 { line.at(((x - from[0]) * dx + (y - from[1]) * dy) / length) } else { [0.0; 4] }
            }
            Paint::Radial { from, r0, to, r1, line } => {
                // The largest t for which the point is on the circle between the two circles.
                let (cx, cy, dr) = (to[0] - from[0], to[1] - from[1], r1 - r0);
                let (px, py) = (x - from[0], y - from[1]);
                let (a, b, c) = (cx * cx + cy * cy - dr * dr, px * cx + py * cy + r0 * dr, px * px + py * py - r0 * r0);
                let roots = if a.abs() < 1e-6 {
                    [c / (2.0 * b), f32::NAN]
                } else {
                    let root = (b * b - a * c).sqrt();
                    let (u, v) = ((b + root) / a, (b - root) / a);
                    [u.max(v), u.min(v)]
                };
                roots.into_iter().find(|t| t.is_finite() && r0 + t * dr >= 0.0).map_or([0.0; 4], |t| line.at(t))
            }
            Paint::Sweep { center, start, end, line } => {
                let angle = (y - center[1]).atan2(x - center[0]).to_degrees().rem_euclid(360.0);
                if end != start { line.at((angle - start) / (end - start)) } else { [0.0; 4] }
            }
            Paint::Picture(s) => {
                let (fx, fy) = (x - 0.5, y - 0.5);
                let (x0, y0) = (fx.floor(), fy.floor());
                let mut out = [0.0; 4];
                for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                    let (px, py) = (x0 + dx, y0 + dy);
                    if px < 0.0 || py < 0.0 || px >= s.w as f32 || py >= s.h as f32 {
                        continue;
                    }
                    let weight = (1.0 - (fx - px).abs()) * (1.0 - (fy - py).abs());
                    let c = s.get_pixel(px as u32, py as u32);
                    let c = premultiplied(RgbaColor::new(c.r, c.g, c.b, c.a));
                    out.iter_mut().zip(c).for_each(|(o, c)| *o += c * weight);
                }
                out
            }
        }
    }
}

/// One step of the picture of a glyph. The outlines are in document pixels.
#[derive(Clone, Debug)]
pub enum Step {
    Clip(Outline),
    EndClip,
    Layer(CompositeMode),
    EndLayer,
    /// A paint, and the matrix from the document to the space of the paint.
    Fill(Paint, Matrix),
}

#[derive(Clone, Debug)]
pub struct Picture {
    steps: Vec<Step>,
    /// Left, top, right and bottom in document pixels.
    pub bounds: (f32, f32, f32, f32),
    /// The glyph is a picture of pixels, without outlines.
    pub bitmap: bool,
}

impl Picture {
    /// The outlines of all layers.
    pub fn outline(&self) -> Outline {
        let mut out = Outline::new();
        for s in &self.steps {
            if let Step::Clip(o) = s {
                out.append(o);
            }
        }
        out
    }
}

fn premultiplied(c: RgbaColor) -> Color {
    let a = f32::from(c.alpha) / 255.0;
    [f32::from(c.red) / 255.0 * a, f32::from(c.green) / 255.0 * a, f32::from(c.blue) / 255.0 * a, a]
}

fn rectangle(x0: f32, y0: f32, x1: f32, y1: f32) -> Outline {
    let mut o = Outline::new();
    o.move_to(x0, y0);
    o.line_to(x1, y0);
    o.line_to(x1, y1);
    o.line_to(x0, y1);
    o.close();
    o
}

/// Records the steps that the `COLR` table describes.
struct Recorder<'f> {
    font: &'f FontInstance,
    /// Changes an outline from font units to document pixels.
    trace: &'f dyn Fn(&Outline) -> Outline,
    to_document: Matrix,
    coords: Vec<NormalizedCoordinate>,
    stack: Vec<Matrix>,
    stored: Option<Outline>,
    steps: Vec<Step>,
}

impl Recorder<'_> {
    fn matrix(&self) -> Matrix {
        self.stack.last().copied().unwrap_or(IDENTITY)
    }

    fn map(&self, o: &Outline) -> Outline {
        let m = self.matrix();
        (self.trace)(&o.map(|x, y| apply(m, x, y)))
    }

    fn add(&mut self, step: Step) {
        if self.steps.len() < MAX_STEPS {
            self.steps.push(step);
        }
    }
}

impl<'d> colr::Painter<'d> for Recorder<'_> {
    fn outline_glyph(&mut self, glyph_id: GlyphId) {
        self.stored = Some(self.map(&self.font.outline(glyph_id.0)));
    }

    fn paint(&mut self, paint: colr::Paint<'d>) {
        let paint = match paint {
            colr::Paint::Solid(c) => Paint::Solid(premultiplied(c)),
            colr::Paint::LinearGradient(g) => {
                // The third point turns the gradient: colors stay equal parallel to the line from
                // the first to the third point.
                let (dx, dy) = (g.x1 - g.x0, g.y1 - g.y0);
                let (nx, ny) = (g.y2 - g.y0, g.x0 - g.x2);
                let length = nx * nx + ny * ny;
                let k = if length > 0.0 { (dx * nx + dy * ny) / length } else { 0.0 };
                Paint::Linear { from: [g.x0, g.y0], to: [g.x0 + nx * k, g.y0 + ny * k], line: ColorLine::new(g.stops(0, &self.coords), g.extend) }
            }
            colr::Paint::RadialGradient(g) => {
                Paint::Radial { from: [g.x0, g.y0], r0: g.r0, to: [g.x1, g.y1], r1: g.r1, line: ColorLine::new(g.stops(0, &self.coords), g.extend) }
            }
            // The file has the angles divided by 180 degrees, minus 1.
            colr::Paint::SweepGradient(g) => Paint::Sweep {
                center: [g.center_x, g.center_y],
                start: (g.start_angle + 1.0) * 180.0,
                end: (g.end_angle + 1.0) * 180.0,
                line: ColorLine::new(g.stops(0, &self.coords), g.extend),
            },
        };
        let Some(inverse) = invert(then(self.matrix(), self.to_document)) else { return };
        // Version 0 paints the outline. Version 1 paints inside the clip.
        match self.stored.take() {
            Some(outline) => {
                self.add(Step::Clip(outline));
                self.add(Step::Fill(paint, inverse));
                self.add(Step::EndClip);
            }
            None => self.add(Step::Fill(paint, inverse)),
        }
    }

    fn push_clip(&mut self) {
        let outline = self.stored.take().unwrap_or_default();
        self.add(Step::Clip(outline));
    }

    fn push_clip_box(&mut self, b: ClipBox) {
        let outline = self.map(&rectangle(b.x_min, b.y_min, b.x_max, b.y_max));
        self.add(Step::Clip(outline));
    }

    fn pop_clip(&mut self) {
        self.add(Step::EndClip);
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        self.add(Step::Layer(mode));
    }

    fn pop_layer(&mut self) {
        self.add(Step::EndLayer);
    }

    fn push_transform(&mut self, t: Transform) {
        let m = then([t.a, t.b, t.c, t.d, t.e, t.f], self.matrix());
        self.stack.push(m);
    }

    fn pop_transform(&mut self) {
        self.stack.pop();
    }
}

fn decode(i: &RasterGlyphImage) -> Option<Surface> {
    let (w, h) = (u32::from(i.width), u32::from(i.height));
    if w == 0 || h == 0 || w > 4096 || h > 4096 {
        return None;
    }
    let data = match i.format {
        RasterImageFormat::PNG => {
            let pixels = image::load_from_memory_with_format(i.data, image::ImageFormat::Png).ok()?.to_rgba8();
            ((pixels.width(), pixels.height()) == (w, h)).then(|| pixels.into_raw())?
        }
        RasterImageFormat::BitmapPremulBgra32 => {
            let raw = i.data.get(..(w * h * 4) as usize)?;
            let straight = |v: u8, a: u8| if a == 0 { 0 } else { (u32::from(v) * 255 / u32::from(a)).min(255) as u8 };
            raw.chunks_exact(4).flat_map(|c| [straight(c[2], c[3]), straight(c[1], c[3]), straight(c[0], c[3]), c[3]]).collect()
        }
        _ => return None,
    };
    let mut s = Surface::blank(w, h);
    s.data = data;
    Some(s)
}

/// Half the size. Each pixel is the mean of four pixels.
fn halve(s: &Surface) -> Surface {
    let mut out = Surface::blank((s.w / 2).max(1), (s.h / 2).max(1));
    for y in 0..out.h {
        for x in 0..out.w {
            let mut sum = [0.0f32; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let c = s.get_pixel((2 * x + dx).min(s.w - 1), (2 * y + dy).min(s.h - 1));
                let c = premultiplied(RgbaColor::new(c.r, c.g, c.b, c.a));
                sum.iter_mut().zip(c).for_each(|(o, c)| *o += c / 4.0);
            }
            out.set_pixel(x, y, straight(sum));
        }
    }
    out
}

fn straight(c: Color) -> Rgba8 {
    let a = c[3].clamp(0.0, 1.0);
    let part = |v: f32| if a > 0.0 { (v / a * 255.0).round().clamp(0.0, 255.0) as u8 } else { 0 };
    Rgba8::new(part(c[0]), part(c[1]), part(c[2]), (a * 255.0).round() as u8)
}

/// The picture of a glyph, or `None` for a normal glyph. `color` is the text color, which some
/// layers use. `to_document` is the matrix from font units to the document near the glyph.
pub fn picture(font: &FontInstance, glyph: u16, color: [u8; 4], trace: &dyn Fn(&Outline) -> Outline, to_document: Matrix) -> Option<Picture> {
    let id = GlyphId(glyph);
    let found = font.with_face(|face| {
        if face.is_color_glyph(id) {
            let coords = face.variation_coordinates().to_vec();
            let mut r = Recorder { font, trace, to_document, coords, stack: Vec::new(), stored: None, steps: Vec::new() };
            face.paint_color_glyph(id, 0, RgbaColor::new(color[0], color[1], color[2], color[3]), &mut r);
            return Some((r.steps, false));
        }
        // The largest picture gives the best result after scaling.
        let raster = face.glyph_raster_image(id, u16::MAX)?;
        let mut surface = decode(&raster)?;
        let unit = f32::from(face.units_per_em()) / f32::from(raster.pixels_per_em.max(1));
        let (left, bottom) = (f32::from(raster.x) * unit, f32::from(raster.y) * unit);
        let (w, h) = (surface.w as f32 * unit, surface.h as f32 * unit);
        let pixel = to_document[0].hypot(to_document[1]).max(to_document[2].hypot(to_document[3])) * unit;
        let mut size = pixel;
        while size < 0.5 && surface.w > 1 && surface.h > 1 {
            surface = halve(&surface);
            size *= 2.0;
        }
        // From the pixels of the picture, with y down, to font units.
        let place = [w / surface.w as f32, 0.0, 0.0, -h / surface.h as f32, left, bottom + h];
        let inverse = invert(then(place, to_document))?;
        let area = trace(&rectangle(left, bottom, left + w, bottom + h));
        Some((vec![Step::Clip(area), Step::Fill(Paint::Picture(Arc::new(surface)), inverse), Step::EndClip], true))
    });
    let (steps, bitmap) = found??;
    let mut picture = Picture { steps, bounds: (0.0, 0.0, 0.0, 0.0), bitmap };
    picture.bounds = picture.outline().bounds()?;
    Some(picture)
}

/// Draws a picture. The top left corner of `target` is the document point (`x0`, `y0`). `put`
/// draws one pixel with its color and opacity.
pub fn draw(target: &mut Surface, x0: f32, y0: f32, p: &Picture, put: &dyn Fn(&mut Surface, u32, u32, [u8; 4], u8)) {
    let left = (p.bounds.0.floor() - 1.0).max(x0);
    let top = (p.bounds.1.floor() - 1.0).max(y0);
    let right = (p.bounds.2.ceil() + 1.0).min(x0 + target.w as f32);
    let bottom = (p.bounds.3.ceil() + 1.0).min(y0 + target.h as f32);
    if !(right > left && bottom > top) {
        return;
    }
    let (w, h) = ((right - left) as u32, (bottom - top) as u32);
    let size = w as usize * h as usize;
    let mut layers: Vec<(CompositeMode, Vec<Color>)> = vec![(CompositeMode::SourceOver, vec![[0.0; 4]; size])];
    let mut clips: Vec<Mask8> = Vec::new();
    for step in &p.steps {
        match step {
            Step::Clip(o) => {
                let mut mask = o.map(|x, y| (x - left, y - top)).fill(w, h, FillRule::NonZero);
                if let Some(outer) = clips.last() {
                    mask.data.iter_mut().zip(&outer.data).for_each(|(a, &b)| *a = ((u32::from(*a) * u32::from(b) + 127) / 255) as u8);
                }
                clips.push(mask);
            }
            Step::EndClip => {
                clips.pop();
            }
            Step::Layer(mode) => {
                if layers.len() >= MAX_LAYERS {
                    return;
                }
                layers.push((*mode, vec![[0.0; 4]; size]));
            }
            Step::EndLayer => {
                if layers.len() > 1
                    && let Some((mode, top)) = layers.pop()
                    && let Some((_, below)) = layers.last_mut()
                {
                    below.iter_mut().zip(top).for_each(|(b, s)| *b = composite(mode, s, *b));
                }
            }
            Step::Fill(paint, inverse) => {
                let Some((_, pixels)) = layers.last_mut() else { return };
                for (i, pixel) in pixels.iter_mut().enumerate() {
                    let cover = clips.last().map_or(255, |c| c.data[i]);
                    if cover > 0 {
                        let (x, y) = apply(*inverse, left + (i as u32 % w) as f32 + 0.5, top + (i as u32 / w) as f32 + 0.5);
                        let s = paint.at(x, y).map(|v| v * f32::from(cover) / 255.0);
                        *pixel = composite(CompositeMode::SourceOver, s, *pixel);
                    }
                }
            }
        }
    }
    let (ox, oy) = ((left - x0) as u32, (top - y0) as u32);
    for (i, c) in layers[0].1.iter().enumerate() {
        let c = straight(*c);
        if c.a > 0 {
            put(target, ox + i as u32 % w, oy + i as u32 / w, [c.r, c.g, c.b, 255], c.a);
        }
    }
}

/// Puts `s` over `b` with the Porter and Duff rules or a blend mode.
fn composite(mode: CompositeMode, s: Color, b: Color) -> Color {
    use CompositeMode as M;
    let (sa, ba) = (s[3], b[3]);
    let (fs, fb) = match mode {
        M::Clear => (0.0, 0.0),
        M::Source => (1.0, 0.0),
        M::Destination => (0.0, 1.0),
        M::SourceOver => (1.0, 1.0 - sa),
        M::DestinationOver => (1.0 - ba, 1.0),
        M::SourceIn => (ba, 0.0),
        M::DestinationIn => (0.0, sa),
        M::SourceOut => (1.0 - ba, 0.0),
        M::DestinationOut => (0.0, 1.0 - sa),
        M::SourceAtop => (ba, 1.0 - sa),
        M::DestinationAtop => (1.0 - ba, sa),
        M::Xor => (1.0 - ba, 1.0 - sa),
        M::Plus => (1.0, 1.0),
        _ => {
            let plain = |c: Color| if c[3] > 0.0 { [c[0] / c[3], c[1] / c[3], c[2] / c[3]] } else { [0.0; 3] };
            let mixed = blend(mode, plain(s), plain(b));
            let part = |i: usize| s[i] * (1.0 - ba) + b[i] * (1.0 - sa) + sa * ba * mixed[i];
            return [part(0), part(1), part(2), sa + ba - sa * ba];
        }
    };
    std::array::from_fn(|i| (s[i] * fs + b[i] * fb).min(1.0))
}

/// The blend functions of the W3C compositing specification: `s` is the upper color.
fn blend(mode: CompositeMode, s: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    use CompositeMode as M;
    let light = |c: [f32; 3]| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let limits = |c: [f32; 3]| (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    let set_light = |c: [f32; 3], l: f32| {
        let d = l - light(c);
        let c = c.map(|v| v + d);
        let (low, high) = limits(c);
        c.map(|v| {
            let v = if low < 0.0 { l + (v - l) * l / (l - low) } else { v };
            if high > 1.0 { l + (v - l) * (1.0 - l) / (high - l) } else { v }
        })
    };
    let set_saturation = |c: [f32; 3], s: f32| {
        let (low, high) = limits(c);
        c.map(|v| if high > low { (v - low) * s / (high - low) } else { 0.0 })
    };
    let saturation = |c: [f32; 3]| limits(c).1 - limits(c).0;
    let hard = |s: f32, b: f32| if s <= 0.5 { 2.0 * s * b } else { 1.0 - 2.0 * (1.0 - s) * (1.0 - b) };
    match mode {
        M::Hue => set_light(set_saturation(s, saturation(b)), light(b)),
        M::Saturation => set_light(set_saturation(b, saturation(s)), light(b)),
        M::Color => set_light(s, light(b)),
        M::Luminosity => set_light(b, light(s)),
        _ => std::array::from_fn(|i| {
            let (s, b) = (s[i], b[i]);
            match mode {
                M::Screen => s + b - s * b,
                M::Overlay => hard(b, s),
                M::Darken => s.min(b),
                M::Lighten => s.max(b),
                M::ColorDodge => {
                    if b <= 0.0 {
                        0.0
                    } else if s >= 1.0 {
                        1.0
                    } else {
                        (b / (1.0 - s)).min(1.0)
                    }
                }
                M::ColorBurn => {
                    if b >= 1.0 {
                        1.0
                    } else if s <= 0.0 {
                        0.0
                    } else {
                        1.0 - ((1.0 - b) / s).min(1.0)
                    }
                }
                M::HardLight => hard(s, b),
                M::SoftLight => {
                    let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
                    if s <= 0.5 { b - (1.0 - 2.0 * s) * b * (1.0 - b) } else { b + (2.0 * s - 1.0) * (d - b) }
                }
                M::Difference => (s - b).abs(),
                M::Exclusion => s + b - 2.0 * s * b,
                _ => s * b,
            }
        }),
    }
}
