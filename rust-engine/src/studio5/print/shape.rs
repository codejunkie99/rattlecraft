//! Page geometry and vector shapes.
//!
//! All page coordinates are points from the top left corner of the sheet. The y axis goes
//! down, as in an image. The PDF writer changes the direction of the y axis.
//!
//! The PDF writer and the preview draw the same [`Shape`] values. Printing marks, borders and
//! labels are shapes. Text becomes outlines, so a PDF needs no fonts and a label looks the
//! same in the preview.

use std::sync::OnceLock;

use ttf_parser::{Face, GlyphId, OutlineBuilder};

use super::super::outline::Outline;
use crate::text_engine::TypeFont;

/// Lengths at the four sides of a rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

impl Edges {
    pub fn all(v: f64) -> Self {
        Self { top: v, right: v, bottom: v, left: v }
    }

    pub fn is_zero(self) -> bool {
        self == Self::default()
    }

    pub fn max(self, o: Self) -> Self {
        Self {
            top: self.top.max(o.top),
            right: self.right.max(o.right),
            bottom: self.bottom.max(o.bottom),
            left: self.left.max(o.left),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(self) -> f64 {
        self.y + self.h
    }

    pub fn center(self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn is_empty(self) -> bool {
        !(self.w > 0.0 && self.h > 0.0)
    }

    /// Makes the rectangle smaller. A side can move past the opposite side. Then the
    /// rectangle is empty.
    pub fn inset(self, e: Edges) -> Self {
        Self::new(self.x + e.left, self.y + e.top, self.w - e.left - e.right, self.h - e.top - e.bottom)
    }

    pub fn outset(self, e: Edges) -> Self {
        Self::new(self.x - e.left, self.y - e.top, self.w + e.left + e.right, self.h + e.top + e.bottom)
    }

    pub fn grow(self, v: f64) -> Self {
        self.outset(Edges::all(v))
    }

    pub fn intersect(self, o: Self) -> Self {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (r, b) = (self.right().min(o.right()), self.bottom().min(o.bottom()));
        Self::new(x, y, (r - x).max(0.0), (b - y).max(0.0))
    }

    /// True when `o` is inside this rectangle. A difference below 1/1000 point is not visible.
    pub fn contains(self, o: Self) -> bool {
        const E: f64 = 1e-3;
        o.x >= self.x - E && o.y >= self.y - E && o.right() <= self.right() + E && o.bottom() <= self.bottom() + E
    }

    pub fn moved(self, dx: f64, dy: f64) -> Self {
        Self::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

/// A rectangle of image pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PxRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl PxRect {
    pub fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }
}

/// The color of a shape. The output decides how a color looks: a separation page shows the
/// amount of one ink, and an RGB page shows registration color as black.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    /// All inks, from 0 (paper) to 1 (full ink). Marks and labels use this color, so they
    /// are on each printing plate.
    Registration(f64),
    /// Amounts of cyan, magenta, yellow and black from 0 to 1.
    Process([f64; 4]),
    /// A color of the document.
    Color([u8; 3]),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    /// Fills the outline with the nonzero winding rule.
    Fill,
    /// Draws a line of this width in points along the outline, with flat ends.
    Stroke(f64),
}

/// One vector object on the page.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub outline: Outline,
    pub paint: Paint,
    pub style: Style,
}

impl Shape {
    pub fn fill(outline: Outline, paint: Paint) -> Self {
        Self { outline, paint, style: Style::Fill }
    }

    pub fn stroke(outline: Outline, paint: Paint, width: f64) -> Self {
        Self { outline, paint, style: Style::Stroke(width) }
    }

    /// The box around the shape, with the width of the line.
    pub fn bounds(&self) -> Option<Rect> {
        let (x0, y0, x1, y1) = self.outline.bounds()?;
        let r = Rect::new(x0 as f64, y0 as f64, (x1 - x0) as f64, (y1 - y0) as f64);
        Some(match self.style {
            Style::Fill => r,
            Style::Stroke(w) => r.grow(w / 2.0),
        })
    }

    /// The outline of the filled area. A line becomes one rectangle for each segment, and one
    /// polygon for each corner. The corners are the same as in a PDF viewer: miter joins with
    /// the miter limit 10.
    pub fn filled_outline(&self) -> Outline {
        let Style::Stroke(width) = self.style else { return self.outline.clone() };
        let half = width as f32 / 2.0;
        let mut out = Outline::new();
        for (mut points, closed) in self.outline.polylines() {
            points.dedup();
            if closed && points.len() > 2 && points.first() == points.last() {
                points.pop();
            }
            let n = points.len();
            if n < 2 {
                continue;
            }
            // Unit direction of each segment.
            let count = if closed { n } else { n - 1 };
            let dirs: Vec<(f32, f32)> = (0..count)
                .map(|i| {
                    let (a, b) = (points[i], points[(i + 1) % n]);
                    let len = (b.0 - a.0).hypot(b.1 - a.1).max(f32::MIN_POSITIVE);
                    ((b.0 - a.0) / len, (b.1 - a.1) / len)
                })
                .collect();
            for (i, d) in dirs.iter().enumerate() {
                let (a, b) = (points[i], points[(i + 1) % n]);
                let (nx, ny) = (-d.1 * half, d.0 * half);
                polygon(&mut out, &[(a.0 + nx, a.1 + ny), (a.0 - nx, a.1 - ny), (b.0 - nx, b.1 - ny), (b.0 + nx, b.1 + ny)]);
                if i + 1 == count && !closed {
                    break;
                }
                let e = dirs[(i + 1) % count];
                // The gap is on the outer side of the corner.
                let side = if d.0 * e.1 - d.1 * e.0 > 0.0 { -half } else { half };
                let (n1, n2) = ((-d.1 * side, d.0 * side), (-e.1 * side, e.0 * side));
                let cos = d.0 * e.0 + d.1 * e.1;
                let (p, q) = ((b.0 + n1.0, b.1 + n1.1), (b.0 + n2.0, b.1 + n2.1));
                if (1.0 + cos) / 2.0 > 0.01 {
                    let tip = (b.0 + (n1.0 + n2.0) / (1.0 + cos), b.1 + (n1.1 + n2.1) / (1.0 + cos));
                    polygon(&mut out, &[b, p, tip, q]);
                } else {
                    polygon(&mut out, &[b, p, q]);
                }
            }
        }
        out
    }
}

/// Adds a polygon with a fixed winding direction, so overlaps with other polygons stay filled.
fn polygon(o: &mut Outline, points: &[(f32, f32)]) {
    let n = points.len();
    let area: f32 = (0..n).map(|i| points[i].0 * points[(i + 1) % n].1 - points[(i + 1) % n].0 * points[i].1).sum();
    let at = |i: usize| if area < 0.0 { points[n - 1 - i] } else { points[i] };
    o.move_to(at(0).0, at(0).1);
    for i in 1..n {
        o.line_to(at(i).0, at(i).1);
    }
    o.close();
}

pub fn rect_outline(r: Rect) -> Outline {
    let (x0, y0, x1, y1) = (r.x as f32, r.y as f32, r.right() as f32, r.bottom() as f32);
    let mut o = Outline::new();
    o.move_to(x0, y0);
    o.line_to(x1, y0);
    o.line_to(x1, y1);
    o.line_to(x0, y1);
    o.close();
    o
}

pub fn line(o: &mut Outline, x0: f64, y0: f64, x1: f64, y1: f64) {
    o.move_to(x0 as f32, y0 as f32);
    o.line_to(x1 as f32, y1 as f32);
}

pub fn circle(o: &mut Outline, cx: f64, cy: f64, r: f64) {
    // Four cubic curves. The control point distance gives an error below 0.03 percent.
    let (c, d, r, k) = (cx as f32, cy as f32, r as f32, (r * 0.552_284_749_8) as f32);
    o.move_to(c + r, d);
    o.cubic_to(c + r, d + k, c + k, d + r, c, d + r);
    o.cubic_to(c - k, d + r, c - r, d + k, c - r, d);
    o.cubic_to(c - r, d - k, c - k, d - r, c, d - r);
    o.cubic_to(c + k, d - r, c + r, d - k, c + r, d);
    o.close();
}

fn label_face() -> Option<&'static Face<'static>> {
    static FACE: OnceLock<Option<Face<'static>>> = OnceLock::new();
    FACE.get_or_init(|| Face::parse(TypeFont::InterRegular.font_bytes(), 0).ok()).as_ref()
}

struct Glyph<'a> {
    out: &'a mut Outline,
    x: f32,
    y: f32,
    scale: f32,
}

impl Glyph<'_> {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.scale, self.y - y * self.scale)
    }
}

impl OutlineBuilder for Glyph<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.at(x, y);
        self.out.move_to(p.0, p.1);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.at(x, y);
        self.out.line_to(p.0, p.1);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (c, p) = (self.at(x1, y1), self.at(x, y));
        self.out.quad_to(c.0, c.1, p.0, p.1);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b, p) = (self.at(x1, y1), self.at(x2, y2), self.at(x, y));
        self.out.cubic_to(a.0, a.1, b.0, b.1, p.0, p.1);
    }

    fn close(&mut self) {
        self.out.close();
    }
}

/// The glyph and the advance width of a character. A character that the font does not have
/// gives the empty box of the font. A control character gives a space.
fn glyph(face: &Face, c: char, size: f64) -> (GlyphId, f64) {
    let id = face.glyph_index(if c.is_control() { ' ' } else { c }).unwrap_or(GlyphId(0));
    let advance = face.glyph_hor_advance(id).unwrap_or(0) as f64;
    (id, advance * size / face.units_per_em().max(1) as f64)
}

pub fn text_width(text: &str, size: f64) -> f64 {
    label_face().map_or(0.0, |f| text.chars().map(|c| glyph(f, c, size).1).sum())
}

/// The outlines of one text line that starts at `x` on the base line `y`.
pub fn text_outline(text: &str, size: f64, x: f64, y: f64) -> Outline {
    let mut out = Outline::new();
    let Some(face) = label_face() else { return out };
    let scale = (size / face.units_per_em().max(1) as f64) as f32;
    let mut pen = x;
    for c in text.chars() {
        let (id, advance) = glyph(face, c, size);
        face.outline_glyph(id, &mut Glyph { out: &mut out, x: pen as f32, y: y as f32, scale });
        pen += advance;
    }
    out
}

/// Shortens a text line to `width` points. A shortened line ends with an ellipsis.
pub fn fit_text(text: &str, size: f64, width: f64) -> String {
    if text_width(text, size) <= width {
        return text.to_string();
    }
    let mut left = width - text_width("…", size);
    let mut out = String::new();
    for c in text.chars() {
        left -= text_width(c.encode_utf8(&mut [0; 4]), size);
        if left < 0.0 {
            break;
        }
        out.push(c);
    }
    if out.is_empty() { out } else { format!("{}…", out.trim_end()) }
}

/// Divides a text into lines of at most `width` points. Words that are too long are divided.
pub fn wrap_text(text: &str, size: f64, width: f64, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let joined = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if text_width(&joined, size) <= width {
                line = joined;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            for c in word.chars() {
                if !line.is_empty() && text_width(&format!("{line}{c}"), size) > width {
                    lines.push(std::mem::take(&mut line));
                }
                line.push(c);
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
        if lines.len() > max_lines {
            break;
        }
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            *last = fit_text(&format!("{last} …"), size, width);
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::outline::FillRule;

    #[test]
    fn rectangles_intersect_and_contain() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert_eq!(a.intersect(Rect::new(5.0, 6.0, 10.0, 10.0)), Rect::new(5.0, 6.0, 5.0, 4.0));
        assert!(a.intersect(Rect::new(20.0, 0.0, 5.0, 5.0)).is_empty());
        assert!(a.contains(a.inset(Edges::all(1.0))) && !a.contains(a.grow(1.0)));
        assert!(a.inset(Edges::all(6.0)).is_empty());
        assert_eq!(a.grow(2.0).inset(Edges::all(2.0)), a);
    }

    #[test]
    fn a_line_and_a_crossing_line_fill_the_expected_area() {
        let mut o = Outline::new();
        line(&mut o, 2.0, 8.0, 18.0, 8.0);
        line(&mut o, 10.0, 2.0, 10.0, 18.0);
        let m = Shape::stroke(o, Paint::Registration(1.0), 2.0).filled_outline().fill(20, 20, FillRule::NonZero);
        let area: f64 = m.data.iter().map(|&v| v as f64 / 255.0).sum();
        // Two lines of 16 x 2 pixels that share 2 x 2 pixels.
        assert!((area - 60.0).abs() < 0.1, "{area}");
        assert_eq!(m.get(10, 8), 255, "the crossing stays filled");
    }

    #[test]
    fn a_stroked_circle_is_a_ring() {
        let mut o = Outline::new();
        circle(&mut o, 20.0, 20.0, 12.0);
        let s = Shape::stroke(o, Paint::Registration(1.0), 2.0);
        let m = s.filled_outline().fill(40, 40, FillRule::NonZero);
        assert_eq!((m.get(20, 20), m.get(31, 20), m.get(8, 20)), (0, 255, 255));
        let area: f64 = m.data.iter().map(|&v| v as f64 / 255.0).sum();
        let ring = std::f64::consts::PI * (13.0 * 13.0 - 11.0 * 11.0);
        assert!((area - ring).abs() / ring < 0.005, "{area} {ring}");
        let b = s.bounds().unwrap();
        assert!((b.x - 7.0).abs() < 0.01 && (b.w - 26.0).abs() < 0.02);
    }

    #[test]
    fn a_frame_has_full_corners() {
        for r in [Rect::new(4.0, 4.0, 12.0, 10.0), Rect::new(16.0, 4.0, -12.0, 10.0)] {
            let m = Shape::stroke(rect_outline(r), Paint::Registration(1.0), 4.0).filled_outline().fill(20, 20, FillRule::NonZero);
            let area: f64 = m.data.iter().map(|&v| v as f64 / 255.0).sum();
            assert!((area - (16.0 * 14.0 - 8.0 * 6.0)).abs() < 0.1, "{area}");
            assert_eq!((m.get(2, 2), m.get(17, 15), m.get(10, 9)), (255, 255, 0));
        }
        // Repeated points and a line that returns to its start give no endless spike.
        let mut o = Outline::new();
        for x in [5.0, 5.0, 15.0, 5.0] {
            o.line_to(x, 10.0);
        }
        let b = Shape::stroke(o, Paint::Registration(1.0), 2.0).filled_outline().bounds().unwrap();
        assert!(b.0 >= -1.1 && b.2 <= 16.1, "{b:?}");
    }

    #[test]
    fn text_has_outlines_and_width_for_all_scripts() {
        let w = text_width("Cyan", 9.0);
        assert!(w > 15.0 && w < 30.0, "{w}");
        assert!((text_width("Cyan", 18.0) - 2.0 * w).abs() < 1e-9);
        let o = text_outline("Cyan", 9.0, 100.0, 50.0);
        let (x0, y0, x1, y1) = o.bounds().unwrap();
        assert!(x0 >= 100.0 && (x1 as f64) <= 100.0 + w + 0.5);
        assert!(y0 > 40.0 && y1 < 53.0, "{y0} {y1}");
        for s in ["Übergröße", "Плакат", "印刷", "a\tb\u{0}", "\u{1F5A8}"] {
            assert!(!text_outline(s, 9.0, 0.0, 0.0).is_empty(), "{s}");
        }
        assert!(text_outline("", 9.0, 0.0, 0.0).is_empty());
    }

    #[test]
    fn long_text_is_shortened_or_wrapped() {
        assert_eq!(fit_text("short", 9.0, 100.0), "short");
        let s = fit_text("a file name that is much too long.rcraft", 9.0, 60.0);
        assert!(s.ends_with('…') && text_width(&s, 9.0) <= 60.0, "{s}");
        assert_eq!(fit_text("abc", 9.0, 0.5), "");
        let lines = wrap_text("one two three four five six\nseven Donaudampfschifffahrtsgesellschaft", 9.0, 50.0, 20);
        assert!(lines.len() > 4, "{lines:?}");
        assert!(lines.iter().all(|l| text_width(l, 9.0) <= 50.0), "{lines:?}");
        assert_eq!(lines.concat().replace(' ', ""), "onetwothreefourfivesixsevenDonaudampfschifffahrtsgesellschaft");
        let cut = wrap_text(&"word ".repeat(500), 9.0, 80.0, 3);
        assert!(cut.len() == 3 && cut[2].ends_with('…'));
        assert!(wrap_text("", 9.0, 50.0, 3).is_empty());
        // A line that is narrower than one letter still ends.
        assert!(wrap_text("abc", 9.0, 0.1, 5).len() <= 5);
    }
}
