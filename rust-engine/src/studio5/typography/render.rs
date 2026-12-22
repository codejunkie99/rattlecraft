//! Outlines and pixels of a type layer: path text, warp, faux styles, anti-aliasing and color.

use super::color::{self, Picture};
use super::fonts::has_pictures;
use super::layout::{Layout, Placed};
use super::model::{AntiAlias, PathFrame, TextModel, Warp};
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;
use crate::studio5::outline::{FillRule, Outline, Seg};

pub const WARP_STYLES: [&str; 15] = [
    "arc",
    "arcLower",
    "arcUpper",
    "arch",
    "bulge",
    "shellLower",
    "shellUpper",
    "flag",
    "wave",
    "fish",
    "rise",
    "fisheye",
    "inflate",
    "squeeze",
    "twist",
];

/// Outlines of one color, in document pixels.
#[derive(Clone, Debug)]
pub struct Shape {
    pub color: [u8; 4],
    /// The outline of the letters. For a color glyph, its outline without color.
    pub outline: Outline,
    /// A color glyph.
    pub picture: Option<Picture>,
}

impl Shape {
    fn bounds(&self) -> Option<(f32, f32, f32, f32)> {
        self.picture.as_ref().map(|p| p.bounds).or_else(|| self.outline.bounds())
    }
}

/// The warp of a point. `area` is the box of the text: left, top, right, bottom.
pub fn warp_point(warp: &Warp, area: [f32; 4], x: f32, y: f32) -> (f32, f32) {
    if warp.vertical_axis {
        let turned = Warp { vertical_axis: false, ..warp.clone() };
        let (b, a) = warp_point(&turned, [area[1], area[0], area[3], area[2]], y, x);
        return (a, b);
    }
    let (cx, cy) = ((area[0] + area[2]) / 2.0, (area[1] + area[3]) / 2.0);
    let (hw, hh) = (((area[2] - area[0]) / 2.0).max(0.01), ((area[3] - area[1]) / 2.0).max(0.01));
    let b = (warp.bend / 100.0).clamp(-1.0, 1.0);
    let (p, q) = ((x - cx) / hw, (y - cy) / hh);
    let pi = std::f32::consts::PI;
    let hill = 1.0 - p * p;
    let (mut nx, mut ny) = (x, y);
    if b != 0.0 {
        match warp.style.as_str() {
            "arc" => {
                // The middle line keeps its length and becomes a part of a circle. 100 % is a half circle.
                let angle = p * b.abs() * pi / 2.0;
                let radius = 2.0 * hw / (b.abs() * pi);
                let r = radius - q * hh * b.signum();
                nx = cx + r * angle.sin();
                ny = cy + b.signum() * (radius - r * angle.cos());
            }
            "arcLower" => ny = y + (q + 1.0) / 2.0 * b * hh * hill,
            "arcUpper" => ny = y - (1.0 - q) / 2.0 * b * hh * hill,
            "arch" => ny = y - b * hh * hill,
            "bulge" => ny = y + q * b * hh * hill,
            "shellLower" => {
                let t = (q + 1.0) / 2.0;
                (nx, ny) = (cx + p * hw * (1.0 + b * t * 0.5), y + t * b * hh * hill);
            }
            "shellUpper" => {
                let t = (1.0 - q) / 2.0;
                (nx, ny) = (cx + p * hw * (1.0 + b * t * 0.5), y - t * b * hh * hill);
            }
            "flag" => ny = y - b * hh * 0.8 * (pi * p).sin(),
            "wave" => ny = y - b * hh * 0.8 * (pi * p).sin() * (1.0 - q * q),
            "fish" => ny = cy + q * hh * (1.0 - b * 0.6 * (pi * p).sin()),
            "rise" => ny = y - b * hh * (p.clamp(-1.0, 1.0) * pi / 2.0).sin(),
            "fisheye" => {
                let r = p.hypot(q);
                if r > 0.0 && r < 1.0 {
                    let k = r.powf(-b * 0.5);
                    (nx, ny) = (cx + p * hw * k, cy + q * hh * k);
                }
            }
            "inflate" => {
                nx = cx + p * hw * (1.0 + b * 0.5 * (1.0 - q * q));
                ny = cy + q * hh * (1.0 + b * 0.5 * hill);
            }
            "squeeze" => {
                nx = cx + p * hw * (1.0 - b * 0.5 * (1.0 - q * q));
                ny = cy + q * hh * (1.0 + b * 0.5 * hill);
            }
            "twist" => {
                let angle = b * pi / 2.0 * (1.0 - p.hypot(q)).max(0.0);
                let (s, c) = angle.sin_cos();
                (nx, ny) = (cx + (x - cx) * c - (y - cy) * s, cy + (x - cx) * s + (y - cy) * c);
            }
            _ => {}
        }
    }
    let (h, v) = (warp.horizontal / 100.0, warp.vertical / 100.0);
    (cx + (nx - cx) * (1.0 + v * q), cy + (ny - cy) * (1.0 + h * p))
}

/// Divides the segments, so that a curve can follow the warp.
fn divide(outline: &Outline, step: f32) -> Outline {
    let mut out = Outline::new();
    let (mut start, mut at) = ((0.0f32, 0.0f32), (0.0f32, 0.0f32));
    let line = |out: &mut Outline, a: (f32, f32), b: (f32, f32)| {
        let n = ((b.0 - a.0).hypot(b.1 - a.1) / step).ceil().clamp(1.0, 64.0) as usize;
        for i in 1..=n {
            let t = i as f32 / n as f32;
            out.line_to(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        }
    };
    for s in &outline.segs {
        match *s {
            Seg::Move(x, y) => {
                out.move_to(x, y);
                (start, at) = ((x, y), (x, y));
            }
            Seg::Line(x, y) => {
                line(&mut out, at, (x, y));
                at = (x, y);
            }
            Seg::Quad(cx, cy, x, y) => {
                for i in 1..=8 {
                    let t = i as f32 / 8.0;
                    let (a, b, c) = ((1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t), t * t);
                    out.line_to(a * at.0 + b * cx + c * x, a * at.1 + b * cy + c * y);
                }
                at = (x, y);
            }
            Seg::Cubic(ax, ay, bx, by, x, y) => {
                for i in 1..=12 {
                    let t = i as f32 / 12.0;
                    let u = 1.0 - t;
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    out.line_to(a * at.0 + b * ax + c * bx + d * x, a * at.1 + b * ay + c * by + d * y);
                }
                at = (x, y);
            }
            Seg::Close => {
                line(&mut out, at, start);
                out.close();
                at = start;
            }
        }
    }
    out
}

/// Positions along a path by length.
struct Track {
    points: Vec<[f32; 2]>,
    lengths: Vec<f32>,
    start: f32,
}

impl Track {
    fn new(p: &PathFrame) -> Option<Self> {
        let mut points = p.points.clone();
        if p.closed
            && let Some(&first) = points.first()
        {
            points.push(first);
        }
        if p.flip {
            points.reverse();
        }
        points.dedup();
        let mut lengths = vec![0.0f32];
        for w in points.windows(2) {
            lengths.push(lengths[lengths.len() - 1] + (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]));
        }
        let total = *lengths.last()?;
        (points.len() >= 2 && total > 0.0).then_some(Self { points, start: total * p.start / 100.0, lengths })
    }

    /// The point and the direction at a distance. `None` is outside the path.
    fn at(&self, distance: f32) -> Option<([f32; 2], f32, f32)> {
        let d = distance + self.start;
        if d < 0.0 || d > *self.lengths.last()? {
            return None;
        }
        let i = self.lengths.partition_point(|&l| l <= d).clamp(1, self.points.len() - 1);
        let (a, b, length) = (self.points[i - 1], self.points[i], self.lengths[i] - self.lengths[i - 1]);
        let (dx, dy) = ((b[0] - a[0]) / length, (b[1] - a[1]) / length);
        let t = d - self.lengths[i - 1];
        Some(([a[0] + dx * t, a[1] + dy * t], dx, dy))
    }
}

/// The outlines of all glyphs and lines of a layout, in document pixels. Glyphs of one color are
/// one shape.
pub fn shapes(model: &TextModel, layout: &Layout) -> Vec<Shape> {
    let mut out: Vec<Shape> = Vec::new();
    let track = model.path.as_ref().filter(|_| !layout.vertical).and_then(Track::new);
    let warp = model.warp.as_ref().filter(|w| track.is_none() && (w.bend != 0.0 || w.horizontal != 0.0 || w.vertical != 0.0));
    let area = layout.bounds();
    let m = model.transform;
    let mut with_pictures: Vec<(*const super::fonts::FontInstance, bool)> = Vec::new();
    for g in &layout.glyphs {
        let style = model.spans.get(g.span).map_or(&model.base, |s| &s.1);
        let Some(line) = layout.lines.get(g.line) else { continue };
        let shape = match out.iter().position(|s| s.color == style.color && s.picture.is_none()) {
            Some(i) => i,
            None => {
                out.push(Shape { color: style.color, outline: Outline::new(), picture: None });
                out.len() - 1
            }
        };
        // The place of a point of the text in the document.
        let center = g.left + g.advance / 2.0;
        let spot = match &track {
            Some(t) => match t.at(center) {
                Some(s) => Some(s),
                None => continue,
            },
            None => None,
        };
        let place = |x: f32, y: f32| {
            let (x, y) = match (spot, warp, area) {
                (Some((p, dx, dy)), _, _) => (p[0] + (x - center) * dx - y * dy, p[1] + (x - center) * dy + y * dx),
                (_, Some(w), Some(a)) => warp_point(w, a, x, y),
                _ => (x, y),
            };
            (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
        };
        let bend = |o: Outline| if warp.is_some() { divide(&o, (style.size / 12.0).max(1.0)) } else { o };
        let source = g.font.outline(g.id);
        let slant = if style.faux_italic { 12f32.to_radians().tan() } else { 0.0 };
        let at = |shift: f32, x: f32, y: f32| {
            let (dx, dy) = (shift + x * g.scale.0 + y * g.scale.1 * slant, -y * g.scale.1);
            if g.turned { (g.x - dy, g.y + dx) } else { (g.x + dx, g.y + dy) }
        };
        let local = |shift: f32| source.map(|x, y| at(shift, x, y));
        // Read the color tables one time for each font.
        let key = std::sync::Arc::as_ptr(&g.font);
        let colored = match with_pictures.iter().find(|p| p.0 == key) {
            Some(p) => p.1,
            None => {
                let found = g.font.with_face(has_pictures).unwrap_or(false);
                with_pictures.push((key, found));
                found
            }
        };
        let picture = if colored {
            let trace = |o: &Outline| bend(o.map(|x, y| at(0.0, x, y))).map(place);
            let spot = |x: f32, y: f32| {
                let (x, y) = at(0.0, x, y);
                place(x, y)
            };
            color::picture(&g.font, g.id, style.color, &trace, slope(&spot, g.font.metrics.units_per_em))
        } else {
            None
        };
        if let Some(picture) = picture {
            let own = bend(local(0.0)).map(place);
            let outline = if own.is_empty() { picture.outline() } else { own };
            out.push(Shape { color: style.color, outline, picture: Some(picture) });
        } else if style.faux_bold {
            // Three copies next to each other make the stems wider.
            let d = style.size / 60.0;
            for shift in [-d, 0.0, d] {
                out[shape].outline.append(&bend(local(shift)).map(place));
            }
        } else {
            out[shape].outline.append(&bend(local(0.0)).map(place));
        }
        if g.lead {
            for (k, (on, position, thickness)) in lines_of(g, style.underline, style.strikethrough).into_iter().enumerate() {
                if on {
                    // In a column, the underline is on the left side and the other line in the middle.
                    let y = line.baseline
                        - if !layout.vertical {
                            position
                        } else if k == 0 {
                            -style.size * 0.55
                        } else {
                            0.0
                        };
                    let mut r = Outline::new();
                    r.move_to(g.left, y - thickness / 2.0);
                    r.line_to(g.left + g.advance, y - thickness / 2.0);
                    r.line_to(g.left + g.advance, y + thickness / 2.0);
                    r.line_to(g.left, y + thickness / 2.0);
                    r.close();
                    let r = if layout.vertical { r.map(|u, v| (layout.origin - v, u)) } else { r };
                    // The direction of the rectangle must agree with that of the glyphs.
                    let r = if signed_area(&source) > 0.0 { reversed(&r) } else { r };
                    out[shape].outline.append(&bend(r).map(place));
                }
            }
        }
    }
    out.retain(|s| !s.outline.is_empty() || s.picture.is_some());
    out
}

/// The matrix that agrees with `f` near the middle of the em. A warp is not a matrix, so the colors
/// of a gradient follow it only approximately.
fn slope(f: &dyn Fn(f32, f32) -> (f32, f32), em: f32) -> color::Matrix {
    let (c, h) = (em / 2.0, em / 10.0);
    let (p, x, y) = (f(c, c), f(c + h, c), f(c, c + h));
    let (a, b, d, e) = ((x.0 - p.0) / h, (x.1 - p.1) / h, (y.0 - p.0) / h, (y.1 - p.1) / h);
    [a, b, d, e, p.0 - (a + d) * c, p.1 - (b + e) * c]
}

/// Position above the baseline and thickness of the underline and of the strikethrough.
fn lines_of(g: &Placed, underline: bool, strike: bool) -> [(bool, f32, f32); 2] {
    let m = &g.font.metrics;
    let s = g.scale.1;
    [
        (underline, m.underline_position * s, (m.underline_thickness * s).max(0.5)),
        (strike, (m.strike_position - m.strike_thickness / 2.0) * s, (m.strike_thickness * s).max(0.5)),
    ]
}

fn signed_area(o: &Outline) -> f32 {
    o.flatten().iter().map(|p| p.iter().zip(p.iter().cycle().skip(1)).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum::<f32>()).sum()
}

fn reversed(o: &Outline) -> Outline {
    let mut out = Outline::new();
    for p in o.flatten() {
        for (i, (x, y)) in p.into_iter().rev().enumerate() {
            if i == 0 { out.move_to(x, y) } else { out.line_to(x, y) }
        }
        out.close();
    }
    out
}

/// The opacity for each coverage value. The text gamma keeps the weight of light text on dark
/// and dark text on light equal to a blend in linear light.
fn opacity_table(aa: AntiAlias, color: [u8; 4]) -> [u8; 256] {
    let luminance = (0.2126 * f32::from(color[0]) + 0.7152 * f32::from(color[1]) + 0.0722 * f32::from(color[2])) / 255.0;
    std::array::from_fn(|i| {
        let c = i as f32 / 255.0;
        let c = match aa {
            AntiAlias::None => return if i >= 128 { 255 } else { 0 },
            AntiAlias::Smooth => c,
            AntiAlias::Sharp => ((c - 0.5) * 1.6 + 0.5).clamp(0.0, 1.0),
            AntiAlias::Crisp => ((c - 0.5) * 1.3 + 0.5).clamp(0.0, 1.0),
            AntiAlias::Strong => 1.0 - (1.0 - c).powf(1.5),
        };
        // Between dark text (exponent below 1 on the background) and light text.
        let gamma = 1.0 / 1.45f32;
        let dark = 1.0 - (1.0 - c).powf(gamma);
        let light = c.powf(gamma);
        ((dark + (light - dark) * luminance) * 255.0).round() as u8
    })
}

/// Pixels of a layer with their position in the document.
pub struct Raster {
    pub surface: Surface,
    pub x: i32,
    pub y: i32,
}

/// Draws the shapes. The result covers the document and the text outside it, at most one
/// document size on each side.
pub fn rasterize(shapes: &[Shape], aa: AntiAlias, w: u32, h: u32) -> Raster {
    let (fw, fh) = (w as f32, h as f32);
    let mut area = [0.0f32, 0.0, fw, fh];
    let limit = |v: f32, size: f32| v.clamp(-size, 2.0 * size);
    for b in shapes.iter().filter_map(Shape::bounds) {
        area = [area[0].min(limit(b.0, fw)), area[1].min(limit(b.1, fh)), area[2].max(limit(b.2, fw)), area[3].max(limit(b.3, fh))];
    }
    let (x0, y0) = (area[0].floor(), area[1].floor());
    let most = crate::rt_core::geom::MAX_DIM as f32;
    let size = |a: f32, b: f32| (b.ceil() - a).clamp(1.0, most) as u32;
    let mut surface = Surface::blank(size(x0, area[2]), size(y0, area[3]));
    for s in shapes {
        if let Some(p) = &s.picture {
            color::draw(&mut surface, x0, y0, p, &over);
            continue;
        }
        let Some(b) = s.outline.bounds() else { continue };
        let left = (b.0.floor() - 1.0).max(x0);
        let top = (b.1.floor() - 1.0).max(y0);
        let right = (b.2.ceil() + 1.0).min(x0 + surface.w as f32);
        let bottom = (b.3.ceil() + 1.0).min(y0 + surface.h as f32);
        if right <= left || bottom <= top {
            continue;
        }
        let mask = s.outline.map(|x, y| (x - left, y - top)).fill((right - left) as u32, (bottom - top) as u32, FillRule::NonZero);
        let table = opacity_table(aa, s.color);
        let (ox, oy) = ((left - x0) as u32, (top - y0) as u32);
        for y in 0..mask.h {
            for x in 0..mask.w {
                let c = mask.data[(y * mask.w + x) as usize];
                if c == 0 {
                    continue;
                }
                let a = (u32::from(table[c as usize]) * u32::from(s.color[3]) + 127) / 255;
                if a > 0 {
                    over(&mut surface, x + ox, y + oy, s.color, a as u8);
                }
            }
        }
    }
    Raster { surface, x: x0 as i32, y: y0 as i32 }
}

fn over(s: &mut Surface, x: u32, y: u32, c: [u8; 4], a: u8) {
    let old = s.get_pixel(x, y);
    let new = Rgba8::new(c[0], c[1], c[2], a);
    if old.a == 0 || a == 255 {
        return s.set_pixel(x, y, new);
    }
    let (fa, fb) = (f32::from(a) / 255.0, f32::from(old.a) / 255.0 * (1.0 - f32::from(a) / 255.0));
    let total = fa + fb;
    let mix = |n: u8, o: u8| ((f32::from(n) * fa + f32::from(o) * fb) / total).round() as u8;
    s.set_pixel(x, y, Rgba8::new(mix(c[0], old.r), mix(c[1], old.g), mix(c[2], old.b), (total * 255.0).round() as u8));
}
