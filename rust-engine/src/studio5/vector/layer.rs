//! Shape layers and vector masks: the data, and the drawing into pixels.

use std::sync::Arc;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::boolean::unite;
use super::geom::{Bounds, Matrix, Pt, pt};
use super::path::{FLATNESS, FillRule, Path, PathOp};
use super::shapes::Shape;
use super::stroke::{Align, StrokeStyle, drawn};
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::outline::{Window, coverage};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Spread {
    #[default]
    Pad,
    Reflect,
    Repeat,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Gradient {
    pub radial: bool,
    /// Position 0..1 and straight RGBA color, in ascending order.
    pub stops: Vec<(f64, [u8; 4])>,
    /// Counterclockwise from the direction to the right. It has an effect without `matrix`.
    pub angle: f64,
    pub spread: Spread,
    /// From gradient space to the document. A linear gradient runs from x = 0 to x = 1. A
    /// radial gradient has the center (0, 0) and the radius 1. `None`: the box of the shape.
    pub matrix: Option<Matrix>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pattern {
    pub w: u32,
    pub h: u32,
    /// Straight RGBA pixels of one tile.
    #[serde(with = "base64_pixels")]
    pub pixels: Arc<Vec<u8>>,
    /// From tile pixels to the document.
    pub matrix: Matrix,
}

/// Pixels as base64 text, because a JSON list of numbers is four times as long.
mod base64_pixels {
    use std::sync::Arc;

    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    use crate::studio5::vector::svg::{from_base64, to_base64};

    pub fn serialize<S: Serializer>(v: &Arc<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&to_base64(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<Vec<u8>>, D::Error> {
        let text = String::deserialize(d)?;
        from_base64(&text).map(Arc::new).ok_or_else(|| D::Error::custom("the pattern pixels are not valid"))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Paint {
    #[default]
    None,
    Solid {
        color: [u8; 4],
    },
    Gradient(Gradient),
    Pattern(Pattern),
}

impl Gradient {
    /// The matrix from gradient space to the document for a shape with the box `b`.
    pub fn placed(&self, b: Bounds) -> Matrix {
        if let Some(m) = self.matrix {
            return m;
        }
        let c = b.center();
        if self.radial {
            let r = (b.w().max(b.h()) * 0.5).max(1e-6);
            return Matrix::new(r, 0.0, 0.0, r, c.x, c.y);
        }
        let a = self.angle.to_radians();
        let d = pt(a.cos(), -a.sin());
        let l = (b.w() * d.x.abs() + b.h() * d.y.abs()).max(1e-6);
        let (u, v) = (d * l, d.perp() * l);
        Matrix::new(u.x, u.y, v.x, v.y, c.x - u.x * 0.5, c.y - u.y * 0.5)
    }

    fn color(&self, t: f64) -> [f32; 4] {
        let t = match self.spread {
            Spread::Pad => t.clamp(0.0, 1.0),
            Spread::Repeat => t.rem_euclid(1.0),
            Spread::Reflect => 1.0 - (t.rem_euclid(2.0) - 1.0).abs(),
        };
        let f = |c: [u8; 4]| c.map(|v| v as f32);
        let i = self.stops.partition_point(|s| s.0 <= t);
        match (i.checked_sub(1).and_then(|k| self.stops.get(k)), self.stops.get(i)) {
            (Some(a), Some(b)) => {
                let k = ((t - a.0) / (b.0 - a.0).max(1e-12)) as f32;
                let (x, y) = (f(a.1), f(b.1));
                std::array::from_fn(|n| x[n] + (y[n] - x[n]) * k)
            }
            (Some(a), None) => f(a.1),
            (None, Some(b)) => f(b.1),
            _ => [0.0; 4],
        }
    }
}

impl Paint {
    pub fn solid(c: [u8; 4]) -> Paint {
        Paint::Solid { color: c }
    }

    /// The first color, for places that can show only one color.
    pub fn main_color(&self) -> [u8; 4] {
        match self {
            Paint::None => [0; 4],
            Paint::Solid { color } => *color,
            Paint::Gradient(g) => g.stops.first().map_or([0; 4], |s| s.1),
            Paint::Pattern(p) => p.pixels.first_chunk().copied().unwrap_or([0; 4]),
        }
    }

    pub fn transform(&mut self, m: Matrix, bounds: Bounds) {
        match self {
            Paint::Gradient(g) if g.matrix.is_some() || m.as_scale().is_none() => g.matrix = Some(g.placed(bounds).then(m)),
            Paint::Pattern(p) => p.matrix = p.matrix.then(m),
            _ => {}
        }
    }

    /// A function from a document position to a straight color in 0..255.
    fn painter(&self, bounds: Bounds) -> Box<dyn Fn(Pt) -> [f32; 4] + Sync + '_> {
        match self {
            Paint::None => Box::new(|_| [0.0; 4]),
            Paint::Solid { color } => {
                let c = color.map(|v| v as f32);
                Box::new(move |_| c)
            }
            Paint::Gradient(g) => match g.placed(bounds).inverse() {
                Some(m) => Box::new(move |p| {
                    let q = m.apply(p);
                    g.color(if g.radial { q.len() } else { q.x })
                }),
                None => {
                    let c = g.color(1.0);
                    Box::new(move |_| c)
                }
            },
            Paint::Pattern(t) => {
                let valid = t.w > 0 && t.h > 0 && t.pixels.len() == t.w as usize * t.h as usize * 4;
                match t.matrix.inverse().filter(|_| valid) {
                    Some(m) => Box::new(move |p| {
                        let q = m.apply(p) - pt(0.5, 0.5);
                        let (fx, fy) = (q.x - q.x.floor(), q.y - q.y.floor());
                        let at = |dx: i64, dy: i64| {
                            let x = (q.x.floor() as i64).wrapping_add(dx).rem_euclid(t.w as i64) as usize;
                            let y = (q.y.floor() as i64).wrapping_add(dy).rem_euclid(t.h as i64) as usize;
                            let i = (y * t.w as usize + x) * 4;
                            [t.pixels[i], t.pixels[i + 1], t.pixels[i + 2], t.pixels[i + 3]].map(|v| v as f64)
                        };
                        let w = [(1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy];
                        let c = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
                        let a: f64 = (0..4).map(|i| c[i][3] * w[i]).sum();
                        if a <= 0.0 {
                            return [0.0; 4];
                        }
                        let k = |n: usize| ((0..4).map(|i| c[i][n] * c[i][3] * w[i]).sum::<f64>() / a) as f32;
                        [k(0), k(1), k(2), a as f32]
                    }),
                    None => Box::new(|_| [0.0; 4]),
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShapeItem {
    pub shape: Shape,
    #[serde(default)]
    pub matrix: Matrix,
    #[serde(default)]
    pub op: PathOp,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShapeStroke {
    pub style: StrokeStyle,
    pub paint: Paint,
}

/// The editable content of one shape layer, in document coordinates.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShapeLayer {
    pub items: Vec<ShapeItem>,
    pub fill: Paint,
    pub stroke: Option<ShapeStroke>,
    /// The layer offset after the last drawing. A difference shows that another tool moved
    /// the layer.
    pub offset: (i32, i32),
}

/// Limit for the pixels of one drawn shape layer.
const MAX_PIXELS: f64 = 100e6;

impl ShapeLayer {
    pub fn new(shape: Shape, fill: Paint, stroke: Option<ShapeStroke>) -> Self {
        Self { items: vec![ShapeItem { shape, matrix: Matrix::IDENTITY, op: PathOp::Combine }], fill, stroke, offset: (0, 0) }
    }

    /// The complete path with the operations of all items.
    pub fn path(&self) -> Result<Path, String> {
        let mut out = Path::new();
        let single = self.items.len() == 1;
        for i in &self.items {
            let mut p = i.shape.path()?.transform(i.matrix);
            if single {
                return Ok(p);
            }
            if p.rule == FillRule::EvenOdd || p.components().len() > 1 {
                // The items can have different rules. The united path has the nonzero rule.
                p = unite(&p)?;
            }
            out.append(&p, i.op);
        }
        Ok(out)
    }

    pub fn transform(&mut self, m: Matrix) -> Result<(), String> {
        let bounds = self.path()?.bounds().unwrap_or(Bounds::new(0.0, 0.0, 0.0, 0.0));
        for i in &mut self.items {
            match (i.matrix == Matrix::IDENTITY).then(|| i.shape.transform(m)).flatten() {
                Some(s) => i.shape = s,
                None => i.matrix = i.matrix.then(m),
            }
        }
        self.fill.transform(m, bounds);
        if let Some(s) = &mut self.stroke {
            s.paint.transform(m, bounds);
            let k = m.mean_scale();
            s.style.width *= k;
            s.style.dashes.iter_mut().for_each(|d| *d *= k);
            s.style.dash_offset *= k;
        }
        Ok(())
    }

    /// Draws the layer. The result is the pixels and their offset in the document.
    pub fn render(&self, doc_w: u32, doc_h: u32) -> Result<(Surface, i32, i32), String> {
        let path = self.path()?;
        let empty = || Ok((Surface::blank(1, 1), 0, 0));
        let Some(bounds) = path.bounds() else { return empty() };
        let stroke = match &self.stroke {
            Some(s) if s.style.width > 0.0 && s.paint != Paint::None => Some((drawn(&path, &s.style)?, &s.paint)),
            _ => None,
        };
        let mut area = bounds;
        if let Some(((band, _), _)) = &stroke {
            area = area.union(band.bounds().unwrap_or(bounds));
        }
        // Parts outside the document stay available for later moves, but only up to a limit.
        let (w, h) = (doc_w as f64, doc_h as f64);
        let keep = Bounds::new(-w, -h, 2.0 * w, 2.0 * h);
        area = area.intersect(keep);
        if area.w() * area.h() > MAX_PIXELS || area.w() > 16000.0 || area.h() > 16000.0 {
            area = area.intersect(Bounds::new(0.0, 0.0, w, h));
        }
        if area.is_empty() {
            return empty();
        }
        let (x0, y0) = (area.x0.floor(), area.y0.floor());
        let window = Window { x: x0 as i32, y: y0 as i32, w: (area.x1.ceil() - x0).max(1.0) as u32, h: (area.y1.ceil() - y0).max(1.0) as u32 };
        let fill = (self.fill != Paint::None).then(|| path.coverage(Matrix::IDENTITY, window));
        let line = stroke.map(|((band, limit), paint)| {
            let mut parts = band.parts(Matrix::IDENTITY, FLATNESS);
            if let Some((area, op)) = limit {
                // All parts of the limiting area belong to one operation.
                let polygons = area.parts(Matrix::IDENTITY, FLATNESS).into_iter().flat_map(|p| p.polygons).collect();
                parts.push(crate::studio5::outline::Part { polygons, op });
            }
            (coverage(&parts, window, FillRule::NonZero), paint)
        });
        let (fill_at, line_at) = (self.fill.painter(bounds), line.as_ref().map(|l| l.1.painter(bounds)));
        let align = self.stroke.as_ref().map(|s| s.style.align);
        let mut out = Surface::blank(window.w, window.h);
        let row = window.w as usize;
        out.data.par_chunks_mut(row * 4).enumerate().for_each(|(y, pixels)| {
            for (x, px) in pixels.chunks_exact_mut(4).enumerate() {
                let i = y * row + x;
                let f = fill.as_ref().and_then(|c| c.get(i)).copied().unwrap_or(0.0);
                let s = line.as_ref().and_then(|l| l.0.get(i)).copied().unwrap_or(0.0);
                if f <= 0.0 && s <= 0.0 {
                    continue;
                }
                let p = pt(window.x as f64 + x as f64 + 0.5, window.y as f64 + y as f64 + 0.5);
                let a = if f > 0.0 { fill_at(p) } else { [0.0; 4] };
                let b = match &line_at {
                    Some(l) if s > 0.0 => l(p),
                    _ => [0.0; 4],
                };
                let (wa, wb) = (a[3] / 255.0 * f, b[3] / 255.0 * s);
                // The visible part of the fill. An inner stroke is always a part of the filled area, so the edge of the
                // shape stays as soft as without a stroke. An outer stroke covers no part of the fill, so no line of the
                // background shows between them.
                let below = match align {
                    Some(Align::Inside) => a[3] / 255.0 * (s * (1.0 - b[3] / 255.0) + (f - s).max(0.0)),
                    Some(Align::Outside) => wa.min(1.0 - wb),
                    _ => wa * (1.0 - wb),
                };
                let sum = wb + below;
                if sum <= 0.0 {
                    continue;
                }
                for n in 0..3 {
                    px[n] = ((b[n] * wb + a[n] * below) / sum).round().clamp(0.0, 255.0) as u8;
                }
                px[3] = (sum * 255.0).round().min(255.0) as u8;
            }
        });
        Ok((out, window.x, window.y))
    }
}

/// A vector mask. An empty path that is inverted shows the complete layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VectorMask {
    pub path: Path,
    pub enabled: bool,
    /// The mask moves with the layer.
    pub linked: bool,
    pub inverted: bool,
    /// 0..1. At 0 the mask hides nothing.
    pub density: f64,
    /// Radius of the soft edge in pixels.
    pub feather: f64,
}

impl VectorMask {
    pub fn new(path: Path) -> Self {
        Self { path, enabled: true, linked: true, inverted: false, density: 1.0, feather: 0.0 }
    }

    pub fn render(&self, w: u32, h: u32) -> Mask8 {
        let mut m = self.path.mask(w, h);
        if self.inverted {
            m.invert();
        }
        if self.feather > 0.0 {
            blur_mask(&mut m, self.feather);
        }
        if self.density < 1.0 {
            let d = self.density.clamp(0.0, 1.0);
            m.data.par_iter_mut().for_each(|v| *v = (255.0 - d * (255.0 - *v as f64)).round() as u8);
        }
        m
    }
}

/// Makes the edges of a mask soft. Three box filters are close to a Gauss filter.
pub fn blur_mask(m: &mut Mask8, sigma: f64) {
    let (w, h) = (m.w as usize, m.h as usize);
    if !(sigma > 0.05) || m.data.len() != w * h {
        return;
    }
    // Widths of the boxes that together have the variance of the Gauss filter.
    let ideal = (4.0 * sigma * sigma + 1.0).sqrt();
    let low = {
        let v = ideal.floor() as usize;
        if v % 2 == 0 { v - 1 } else { v }
    }
    .max(1);
    let count = ((12.0 * sigma * sigma - (3 * low * low + 12 * low + 9) as f64) / (-4.0 * low as f64 - 4.0)).round().clamp(0.0, 3.0) as usize;
    let boxes: Vec<usize> = (0..3).map(|i| (if i < count { low } else { low + 2 }) / 2).collect();
    let pass = |src: &[f32], w: usize, r: usize| {
        let mut out = vec![0.0f32; src.len()];
        out.par_chunks_mut(w).zip(src.par_chunks(w)).for_each(|(o, s)| {
            let at = |i: isize| s[i.clamp(0, w as isize - 1) as usize] as f64;
            let mut sum: f64 = (-(r as isize)..=r as isize).map(at).sum();
            let k = 1.0 / (2 * r + 1) as f64;
            for (i, v) in o.iter_mut().enumerate() {
                *v = (sum * k) as f32;
                let i = i as isize;
                sum += at(i + r as isize + 1) - at(i - r as isize);
            }
        });
        out
    };
    let swap = |src: &[f32], w: usize, h: usize| {
        let mut out = vec![0.0f32; src.len()];
        out.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
            for (y, v) in col.iter_mut().enumerate() {
                *v = src[y * w + x];
            }
        });
        out
    };
    let mut a: Vec<f32> = m.data.iter().map(|&v| v as f32).collect();
    for &r in &boxes {
        a = pass(&a, w, r);
    }
    a = swap(&a, w, h);
    for &r in &boxes {
        a = pass(&a, h, r);
    }
    a = swap(&a, h, w);
    m.data.iter_mut().zip(&a).for_each(|(d, v)| *d = v.round().clamp(0.0, 255.0) as u8);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    const RED: Paint = Paint::Solid { color: [255, 0, 0, 255] };

    fn rect() -> Shape {
        Shape::Rectangle { x: 10.0, y: 10.0, w: 20.5, h: 10.0, radii: [0.0; 4] }
    }

    #[test]
    fn a_rectangle_has_exact_edges() {
        let (s, x, y) = ShapeLayer::new(rect(), RED, None).render(64, 64).unwrap();
        assert_eq!((s.w, s.h, x, y), (21, 10, 10, 10));
        assert_eq!(s.get_pixel(0, 0), Rgba8::new(255, 0, 0, 255));
        assert_eq!(s.get_pixel(20, 5), Rgba8::new(255, 0, 0, 128));
    }

    #[test]
    fn stroke_alignment_changes_the_covered_pixels() {
        use super::super::stroke::Align;
        for (align, first, inside) in [(Align::Center, 8, 11), (Align::Inside, 10, 13), (Align::Outside, 6, 9)] {
            let stroke = ShapeStroke { style: StrokeStyle { width: 4.0, align, ..Default::default() }, paint: Paint::solid([0, 0, 255, 255]) };
            let (s, x, y) = ShapeLayer::new(rect(), RED, Some(stroke)).render(64, 64).unwrap();
            let at = |px: i32| s.get_pixel((px - x) as u32, (15 - y) as u32);
            assert_eq!(at(first), Rgba8::new(0, 0, 255, 255), "{align:?}");
            assert_eq!(at(inside), Rgba8::new(0, 0, 255, 255), "{align:?}");
            assert_eq!(at(inside + 1), Rgba8::new(255, 0, 0, 255), "{align:?}");
        }
    }

    #[test]
    fn no_line_shows_between_a_fill_and_its_stroke() {
        use super::super::stroke::Align;
        let circle = Shape::Ellipse { x: 10.3, y: 12.6, w: 60.0, h: 60.0 };
        for (align, outer) in [(Align::Outside, 35.0), (Align::Center, 32.0), (Align::Inside, 29.0)] {
            let stroke = ShapeStroke { style: StrokeStyle { width: 6.0, align, ..Default::default() }, paint: Paint::solid([0, 0, 255, 255]) };
            let (s, x, y) = ShapeLayer::new(circle.clone(), RED, Some(stroke)).render(90, 90).unwrap();
            for (px, py) in (0..s.h).flat_map(|py| (0..s.w).map(move |px| (px, py))) {
                let (dx, dy) = ((x + px as i32) as f64 + 0.5 - 40.3, (y + py as i32) as f64 + 0.5 - 42.6);
                let a = s.get_pixel(px, py).a;
                assert!(dx.hypot(dy) > outer || a >= 254, "{align:?}: the opacity at {px}, {py} is {a}");
            }
        }
    }

    #[test]
    fn gradients_and_patterns() {
        let g = Gradient { stops: vec![(0.0, [0, 0, 0, 255]), (1.0, [255, 255, 255, 255])], ..Default::default() };
        let (s, ..) = ShapeLayer::new(Shape::Rectangle { x: 0.0, y: 0.0, w: 100.0, h: 4.0, radii: [0.0; 4] }, Paint::Gradient(g.clone()), None)
            .render(100, 4)
            .unwrap();
        for x in [0, 25, 50, 99] {
            let expected = (x as f64 + 0.5) / 100.0 * 255.0;
            assert!((s.get_pixel(x, 1).r as f64 - expected).abs() <= 0.51);
        }
        // 90 degrees runs from the bottom to the top.
        let up = Gradient { angle: 90.0, ..g.clone() };
        let (s, ..) = ShapeLayer::new(Shape::Rectangle { x: 0.0, y: 0.0, w: 4.0, h: 100.0, radii: [0.0; 4] }, Paint::Gradient(up), None)
            .render(4, 100)
            .unwrap();
        assert!(s.get_pixel(1, 0).r > 250 && s.get_pixel(1, 99).r < 5);
        assert_eq!(Gradient { spread: Spread::Reflect, ..g.clone() }.color(1.25)[0], 0.75 * 255.0);
        assert_eq!(Gradient { spread: Spread::Repeat, ..g }.color(1.25)[0], 0.25 * 255.0);
        let tile = Pattern { w: 2, h: 1, pixels: Arc::new(vec![255, 0, 0, 255, 0, 255, 0, 255]), matrix: Matrix::IDENTITY };
        let (s, ..) = ShapeLayer::new(rect(), Paint::Pattern(tile), None).render(64, 64).unwrap();
        assert_eq!((s.get_pixel(0, 0).r, s.get_pixel(1, 0).g, s.get_pixel(2, 0).r), (255, 255, 255));
        let bad = Pattern { w: 9, h: 9, pixels: Arc::new(vec![1, 2, 3]), matrix: Matrix::IDENTITY };
        assert_eq!(ShapeLayer::new(rect(), Paint::Pattern(bad), None).render(64, 64).unwrap().0.get_pixel(0, 0).a, 0);
    }

    #[test]
    fn items_combine_without_a_boolean_step() {
        let mut l = ShapeLayer::new(rect(), RED, None);
        l.items.push(ShapeItem {
            shape: Shape::Rectangle { x: 15.0, y: 5.0, w: 5.0, h: 20.0, radii: [0.0; 4] },
            matrix: Matrix::IDENTITY,
            op: PathOp::Subtract,
        });
        let (s, x, y) = l.render(64, 64).unwrap();
        let at = |px: i32, py: i32| s.get_pixel((px - x) as u32, (py - y) as u32).a;
        assert_eq!((at(12, 12), at(17, 12), at(22, 12), at(17, 6)), (255, 0, 255, 0));
        l.transform(Matrix::rotate(90.0).then(Matrix::translate(50.0, 0.0))).unwrap();
        let (s, x, y) = l.render(64, 64).unwrap();
        assert_eq!(s.get_pixel((50 - 13 - x) as u32, (12 - y) as u32).a, 255);
        assert_eq!(s.get_pixel((50 - 13 - x) as u32, (17 - y) as u32).a, 0);
    }

    #[test]
    fn masks_with_density_and_feather() {
        let mut m = VectorMask::new(Path::rect(16.0, 16.0, 32.0, 32.0));
        let r = m.render(64, 64);
        assert_eq!((r.get(20, 20), r.get(5, 5)), (255, 0));
        m.density = 0.5;
        assert_eq!(m.render(64, 64).get(5, 5), 128);
        m.density = 1.0;
        m.feather = 4.0;
        let r = m.render(64, 64);
        assert!((r.get(16, 32) as i32 - 134).abs() < 12, "{}", r.get(16, 32));
        assert!(r.get(12, 32) > 10 && r.get(12, 32) < 80 && r.get(32, 32) > 250);
        let all = VectorMask { inverted: true, ..VectorMask::new(Path::new()) };
        assert!(all.render(8, 8).data.iter().all(|&v| v == 255));
    }
}
