//! The simple shapes of the base engine (`ShapeStyle`), drawn as vector shapes. So their edges are smooth, and each
//! kind can have a stroke.

use std::sync::{Arc, Mutex, PoisonError};

use super::geom::{Pt, pt};
use super::layer::{Paint, ShapeLayer, ShapeStroke};
use super::path::{Path, Subpath};
use super::shapes::Shape;
use super::stroke::{Align, StrokeStyle};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Layer, ShapeKind, ShapeStyle};
use crate::rt_core::raster::Surface;

/// The inner radius of a star, as a part of the outer radius.
pub const STAR_RATIO: f64 = 0.5;

/// The direction of a line in its box. For a line, `ShapeStyle::sides` has the number of the direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// From the top left to the bottom right. All other numbers have this meaning too, because old files have the
    /// number 6.
    Down = 0,
    /// From the bottom left to the top right.
    Up = 1,
    /// Through the middle of the box. The box of such a line has the width of the line.
    Horizontal = 2,
    Vertical = 3,
}

impl Direction {
    pub fn of(s: &ShapeStyle) -> Self {
        match s.sides {
            1 => Self::Up,
            2 => Self::Horizontal,
            3 => Self::Vertical,
            _ => Self::Down,
        }
    }

    /// The direction as a vector.
    pub fn vector(self) -> (f64, f64) {
        match self {
            Self::Down => (1.0, 1.0),
            Self::Up => (1.0, -1.0),
            Self::Horizontal => (1.0, 0.0),
            Self::Vertical => (0.0, 1.0),
        }
    }

    /// The direction of a line from the point 0, 0 to the point `x`, `y`.
    pub fn to(x: f64, y: f64) -> Self {
        match (x == 0.0, y == 0.0) {
            (_, true) => Self::Horizontal,
            (true, _) => Self::Vertical,
            _ if (x > 0.0) == (y > 0.0) => Self::Down,
            _ => Self::Up,
        }
    }
}

/// The style of a shape layer with the layer offset in its position.
pub fn placed(l: &Layer) -> ShapeStyle {
    let s = l.shape;
    ShapeStyle { x: s.x.saturating_add(l.offset_x), y: s.y.saturating_add(l.offset_y), ..s }
}

/// The vector form of a layer with a simple shape, in document coordinates.
pub fn of_layer(l: &Layer) -> ShapeLayer {
    ShapeLayer { offset: (l.offset_x, l.offset_y), ..layer(&placed(l)) }
}

/// The vector form of a simple shape. The box of the style contains the shape with its stroke. A line has the color and
/// the width of the stroke.
pub fn layer(s: &ShapeStyle) -> ShapeLayer {
    let (x, y, w, h) = (s.x as f64, s.y as f64, s.w as f64, s.h as f64);
    let paint = |c: Rgba8| if c.a == 0 { Paint::None } else { Paint::solid([c.r, c.g, c.b, c.a]) };
    // The first corner is at the top. The box can stretch the shape.
    let corners = |count: usize, inner: f64| {
        let points = (0..count).map(|i| -> Pt {
            let (sin, cos) = (std::f64::consts::TAU * i as f64 / count as f64).sin_cos();
            let k = if i % 2 == 1 { inner } else { 1.0 } * 0.5;
            pt(x + w * (0.5 + sin * k), y + h * (0.5 - cos * k))
        });
        Shape::Path { path: Path::from(Subpath::polygon(points, true)) }
    };
    let shape = match s.kind {
        ShapeKind::Rect => Shape::Rectangle { x, y, w, h, radii: [0.0; 4] },
        ShapeKind::RoundedRect => Shape::Rectangle { x, y, w, h, radii: [s.corner_radius as f64; 4] },
        ShapeKind::Ellipse => Shape::Ellipse { x, y, w, h },
        ShapeKind::Triangle => Shape::Triangle { x, y, w, h, radius: 0.0 },
        ShapeKind::Polygon => corners(if s.sides < 3 { 6 } else { s.sides as usize }, 1.0),
        ShapeKind::Star => corners(if s.sides < 3 { 5 } else { s.sides as usize } * 2, STAR_RATIO),
        ShapeKind::Line => {
            let (cx, cy) = (x + w * 0.5, y + h * 0.5);
            let (x0, y0, x1, y1) = match Direction::of(s) {
                Direction::Down => (x, y, x + w, y + h),
                Direction::Up => (x, y + h, x + w, y),
                Direction::Horizontal => (x, cy, x + w, cy),
                Direction::Vertical => (cx, y, cx, y + h),
            };
            let line = Shape::Line { x0, y0, x1, y1, width: s.stroke_width.max(1) as f64, arrow_start: 0.0, arrow_end: 0.0 };
            return ShapeLayer::new(line, paint(s.stroke), None);
        }
    };
    let stroke = (s.stroke_width > 0 && s.stroke.a > 0).then(|| ShapeStroke {
        style: StrokeStyle { width: s.stroke_width as f64, align: Align::Inside, ..Default::default() },
        paint: paint(s.stroke),
    });
    ShapeLayer::new(shape, paint(s.fill), stroke)
}

/// The pixels of a shape, and their position.
#[derive(Clone, Debug)]
pub struct Drawn {
    pub pixels: Arc<Surface>,
    pub x: i32,
    pub y: i32,
}

/// Draws a simple shape for a document of this size. The last shapes stay in memory, because the compositor needs them
/// after each change of the document.
pub fn draw(s: &ShapeStyle, doc_w: u32, doc_h: u32) -> Drawn {
    static LAST: Mutex<Vec<(ShapeStyle, [u32; 2], Drawn)>> = Mutex::new(Vec::new());
    const SHAPES: usize = 48;
    const BYTES: usize = 256 << 20;
    let last = || LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let size = [doc_w, doc_h];
    if let Some(d) = last().iter().find(|e| e.0 == *s && e.1 == size).map(|e| e.2.clone()) {
        return d;
    }
    // The calculation uses several threads, so it runs without the lock.
    let d = if s.w == 0 || s.h == 0 {
        Drawn { pixels: Arc::new(Surface::blank(1, 1)), x: 0, y: 0 }
    } else {
        match layer(s).render(doc_w, doc_h) {
            Ok((pixels, x, y)) => Drawn { pixels: Arc::new(pixels), x, y },
            Err(_) => {
                let mut pixels = Surface::blank(doc_w, doc_h);
                crate::rt_core::vector::rasterize_shape(&mut pixels, *s);
                Drawn { pixels: Arc::new(pixels), x: 0, y: 0 }
            }
        }
    };
    let mut list = last();
    list.push((*s, size, d.clone()));
    while list.len() > SHAPES || (list.len() > 1 && list.iter().map(|e| e.2.pixels.data.len()).sum::<usize>() > BYTES) {
        list.remove(0);
    }
    d
}

/// Draws a simple shape on an empty surface of this size.
pub fn surface(s: &ShapeStyle, w: u32, h: u32) -> Surface {
    let d = draw(s, w, h);
    let mut out = Surface::blank(w, h);
    let from = &d.pixels;
    let (left, right) = (d.x.max(0) as i64, (d.x as i64 + from.w as i64).min(w as i64));
    if left < right {
        let n = (right - left) as usize * 4;
        for y in (d.y.max(0) as i64)..(d.y as i64 + from.h as i64).min(h as i64) {
            let a = ((y - d.y as i64) as usize * from.w as usize + (left - d.x as i64) as usize) * 4;
            let b = (y as usize * w as usize + left as usize) * 4;
            out.data[b..b + n].copy_from_slice(&from.data[a..a + n]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [ShapeKind; 6] =
        [ShapeKind::Rect, ShapeKind::RoundedRect, ShapeKind::Ellipse, ShapeKind::Triangle, ShapeKind::Polygon, ShapeKind::Star];

    fn style(kind: ShapeKind) -> ShapeStyle {
        let (fill, stroke) = (Rgba8::new(200, 40, 10, 255), Rgba8::new(0, 90, 250, 255));
        ShapeStyle { kind, fill, stroke, stroke_width: 0, corner_radius: 20, sides: 5, x: 10, y: 8, w: 100, h: 80 }
    }

    fn area(s: &Surface) -> f64 {
        s.data.chunks_exact(4).map(|p| p[3] as f64 / 255.0).sum()
    }

    #[test]
    fn each_shape_has_its_exact_area_and_smooth_edges() {
        let tau = std::f64::consts::TAU;
        for kind in KINDS {
            let s = surface(&style(kind), 140, 100);
            // A polygon with n sides in a circle with the radius r has the area n/2 * r * r * sin(tau / n).
            let polygon = |n: f64, inner: f64| n / 2.0 * 50.0 * 40.0 * inner * (tau / n).sin();
            let want = match kind {
                ShapeKind::Rect => 8000.0,
                ShapeKind::RoundedRect => 8000.0 - (4.0 - tau / 2.0) * 400.0,
                ShapeKind::Ellipse => tau / 2.0 * 50.0 * 40.0,
                ShapeKind::Triangle => 4000.0,
                ShapeKind::Polygon => polygon(5.0, 1.0),
                _ => polygon(10.0, STAR_RATIO),
            };
            assert!((area(&s) - want).abs() < want * 0.002, "{kind:?}: {} and {want}", area(&s));
            let soft = s.data.chunks_exact(4).filter(|p| p[3] > 0 && p[3] < 255).count();
            assert_eq!(soft > 0, kind != ShapeKind::Rect, "{kind:?} has {soft} soft pixels");
            assert!(s.data.chunks_exact(4).all(|p| p[3] == 0 || p[..3] == [200, 40, 10]), "{kind:?}");
            let b = s.opaque_bounds();
            assert!(b.x >= 10 && b.y >= 8 && b.x + b.w <= 110 && b.y + b.h <= 88, "{kind:?} stays in its box");
        }
    }

    #[test]
    fn an_opaque_rectangle_has_the_same_pixels_as_in_the_base_engine() {
        for width in [0, 3, 200] {
            let s = ShapeStyle { stroke_width: width, ..style(ShapeKind::Rect) };
            let mut old = Surface::blank(140, 100);
            crate::rt_core::vector::rasterize_shape(&mut old, s);
            assert!(old.data == surface(&s, 140, 100).data, "{width}");
        }
        // The base engine makes the colors of a transparent shape too dark. This is the exact result:
        // a stroke with an opacity of 125 on a fill with an opacity of 215.
        let mut s = style(ShapeKind::Rect);
        (s.stroke_width, s.fill.a, s.stroke.a) = (7, 215, 125);
        let (a, b) = (215.0 / 255.0, 125.0 / 255.0);
        let sum = b + a * (1.0 - b);
        let want = [200.0, 40.0, 10.0].into_iter().zip([0.0, 90.0, 250.0]).map(|(f, l)| (l * b + f * a * (1.0 - b)) / sum);
        let found = surface(&s, 140, 100).get_pixel(12, 20);
        assert!([found.r, found.g, found.b].into_iter().zip(want).all(|(v, w): (u8, f64)| (v as f64 - w).abs() < 0.51), "{found:?}");
    }

    #[test]
    fn each_shape_shows_its_stroke_inside_of_its_box() {
        for kind in KINDS {
            let s = ShapeStyle { stroke_width: 6, ..style(kind) };
            let (with, without) = (surface(&s, 140, 100), surface(&style(kind), 140, 100));
            assert!((area(&with) - area(&without)).abs() < 40.0, "{kind:?}: the stroke does not change the size");
            let count = |color: [u8; 3]| with.data.chunks_exact(4).filter(|p| p[..3] == color && p[3] == 255).count();
            assert!(count([0, 90, 250]) > 700 && count([200, 40, 10]) > 300, "{kind:?}: {} {}", count([0, 90, 250]), count([200, 40, 10]));
        }
    }

    #[test]
    fn a_line_goes_in_four_directions_with_its_width() {
        let line = |sides, w, h, stroke_width| ShapeStyle { sides, w, h, stroke_width, ..style(ShapeKind::Line) };
        let shows = |s: &Surface, x: u32, y: u32| s.get_pixel(x, y).a > 0;
        // The corners of the box: top left, top right, bottom left, bottom right.
        for (sides, corners) in [(0, [true, false, false, true]), (6, [true, false, false, true]), (1, [false, true, true, false])] {
            let s = surface(&line(sides, 100, 80, 4), 140, 100);
            assert_eq!([shows(&s, 11, 9), shows(&s, 108, 9), shows(&s, 11, 86), shows(&s, 108, 86)], corners, "{sides}");
            let length = 100f64.hypot(80.0);
            assert!((area(&s) - length * 4.0).abs() < 12.0, "{sides}: {}", area(&s));
            assert!(s.data.chunks_exact(4).all(|p| p[3] == 0 || p[..3] == [0, 90, 250]), "a line has the color of the stroke");
        }
        // The box has the width of the line, so the line has sharp edges.
        for width in [1, 2, 5] {
            for (s, w, h) in [(line(2, 100, width as u32, width), 100, width as u32), (line(3, width as u32, 80, width), width as u32, 80)] {
                let d = surface(&s, 140, 100);
                assert_eq!(area(&d), (w * h) as f64);
                let b = d.opaque_bounds();
                assert_eq!((b.x, b.y, b.w, b.h), (10, 8, w, h));
            }
        }
        for d in [Direction::Down, Direction::Up, Direction::Horizontal, Direction::Vertical] {
            assert_eq!(Direction::of(&line(d as u8, 9, 9, 1)), d);
            let (x, y) = d.vector();
            assert_eq!((Direction::to(x, y), Direction::to(-x, -y)), (d, d));
        }
    }

    #[test]
    fn a_shape_outside_of_the_document_keeps_its_hidden_part() {
        let s = ShapeStyle { x: -60, y: 40, ..style(ShapeKind::Ellipse) };
        let d = draw(&s, 140, 100);
        assert_eq!((d.x, d.y, d.pixels.w, d.pixels.h), (-60, 40, 100, 80));
        let far = draw(&ShapeStyle { x: 9000, ..s }, 140, 100);
        assert_eq!(far.pixels.opaque_bounds().w, 0);
        // The same request gives the same pixels, from the memory or from a new calculation.
        assert_eq!(draw(&s, 140, 100).pixels.data, d.pixels.data);
        for (w, h) in [(0, 5), (5, 0), (0, 0)] {
            assert_eq!(area(&surface(&ShapeStyle { w, h, ..s }, 20, 20)), 0.0);
        }
    }
}
