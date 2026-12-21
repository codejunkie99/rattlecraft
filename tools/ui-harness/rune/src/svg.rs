//! Icons: the SVG elements in the body of an [`Icon`](crate::Icon).
//!
//! The parser knows the elements and the attributes of simple outline icons, for example the
//! Lucide icons in `assets/icons`. It panics on anything else, because an icon that silently
//! misses a part is hard to find in a screenshot.

use crate::path::{Cap, Join, PathBuilder, Point, Polyline, StrokeStyle, dash, stroke};
use crate::raster::Mask;

/// Draws an icon into a square of `size` pixels with the top left corner at `offset`.
pub(crate) fn render(name: &str, body: &str, view: f32, size: f32, offset: Point) -> Mask {
    let scale = size / view;
    let mut parts: Vec<Mask> = Vec::new();
    for element in elements(body) {
        let lines = outline(name, &element, scale, offset);
        let attribute = |key: &str| element.attribute(key);
        if attribute("fill").is_some_and(|f| f != "none") {
            let polygons: Vec<Vec<Point>> = lines.iter().map(|l| l.points.clone()).collect();
            parts.push(Mask::from_polygons(&polygons));
        }
        if attribute("stroke").is_some_and(|s| s != "none") {
            let style = StrokeStyle {
                width: element.number("stroke-width").unwrap_or(1.0) * scale,
                cap: match attribute("stroke-linecap") {
                    Some("round") => Cap::Round,
                    Some("square") => Cap::Square,
                    _ => Cap::Butt,
                },
                join: match attribute("stroke-linejoin") {
                    Some("round") => Join::Round,
                    Some("bevel") => Join::Bevel,
                    _ => Join::Miter,
                },
            };
            let pattern: Vec<f32> = attribute("stroke-dasharray")
                .filter(|v| *v != "none")
                .map(|v| Numbers::new(v).map(|n| n * scale).collect())
                .unwrap_or_default();
            let mut pieces = Vec::new();
            for line in &lines {
                for part in dash(line, &pattern) {
                    stroke(&part, style, &mut pieces);
                }
            }
            parts.push(Mask::from_polygons(&pieces));
        }
    }
    union(parts)
}

fn union(mut parts: Vec<Mask>) -> Mask {
    parts.retain(|m| m.width > 0);
    if parts.len() < 2 {
        return parts.pop().unwrap_or_default();
    }
    let x0 = parts.iter().map(|m| m.x).min().unwrap_or(0);
    let y0 = parts.iter().map(|m| m.y).min().unwrap_or(0);
    let x1 = parts.iter().map(|m| m.x + m.width as i32).max().unwrap_or(0);
    let y1 = parts.iter().map(|m| m.y + m.height as i32).max().unwrap_or(0);
    let (width, height) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let mut coverage = vec![0.0f32; width * height];
    for m in parts {
        for row in 0..m.height {
            let start = (m.y - y0) as usize * width + row * width + (m.x - x0) as usize;
            for (to, from) in coverage[start..start + m.width].iter_mut().zip(&m.coverage[row * m.width..]) {
                *to = 1.0 - (1.0 - *to) * (1.0 - from);
            }
        }
    }
    Mask { x: x0, y: y0, width, height, coverage }
}

#[derive(Debug)]
struct Element<'a> {
    name: &'a str,
    attributes: Vec<(&'a str, &'a str)>,
}

impl<'a> Element<'a> {
    fn attribute(&self, key: &str) -> Option<&'a str> {
        self.attributes.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }

    fn number(&self, key: &str) -> Option<f32> {
        self.attribute(key).and_then(|v| v.trim().parse().ok())
    }
}

fn elements(body: &str) -> Vec<Element<'_>> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(open) = rest.find('<') {
        rest = &rest[open + 1..];
        let end = rest.find('>').unwrap_or_else(|| panic!("icon: an element has no `>`: {rest}"));
        let mut inside = rest[..end].trim_end_matches('/').trim();
        rest = &rest[end + 1..];
        if inside.starts_with('/') {
            continue;
        }
        let split = inside.find(char::is_whitespace).unwrap_or(inside.len());
        let name = &inside[..split];
        inside = inside[split..].trim_start();
        let mut attributes = Vec::new();
        while let Some(eq) = inside.find('=') {
            let key = inside[..eq].trim();
            let value = inside[eq + 1..].trim_start();
            let quote = value.chars().next().filter(|c| matches!(c, '"' | '\'')).unwrap_or_else(|| panic!("icon: the value of `{key}` has no quotes"));
            let close = value[1..].find(quote).unwrap_or_else(|| panic!("icon: the value of `{key}` does not end"));
            attributes.push((key, &value[1..1 + close]));
            inside = value[close + 2..].trim_start();
        }
        out.push(Element { name, attributes });
    }
    out
}

fn outline(icon: &str, e: &Element, scale: f32, offset: Point) -> Vec<Polyline> {
    let mut b = PathBuilder::new([scale, scale], offset);
    let n = |key: &str| e.number(key).unwrap_or(0.0);
    match e.name {
        "path" => path_data(icon, e.attribute("d").unwrap_or(""), &mut b),
        "rect" => {
            let (x, y, w, h) = (n("x"), n("y"), n("width"), n("height"));
            let rx = e.number("rx").or(e.number("ry")).unwrap_or(0.0).min(w * 0.5);
            let ry = e.number("ry").or(e.number("rx")).unwrap_or(0.0).min(h * 0.5);
            b.move_to([x + rx, y]);
            b.line_to([x + w - rx, y]);
            if rx > 0.0 && ry > 0.0 {
                b.arc_to([rx, ry], 0.0, false, true, [x + w, y + ry]);
                b.line_to([x + w, y + h - ry]);
                b.arc_to([rx, ry], 0.0, false, true, [x + w - rx, y + h]);
                b.line_to([x + rx, y + h]);
                b.arc_to([rx, ry], 0.0, false, true, [x, y + h - ry]);
                b.line_to([x, y + ry]);
                b.arc_to([rx, ry], 0.0, false, true, [x + rx, y]);
            } else {
                b.line_to([x + w, y + h]);
                b.line_to([x, y + h]);
            }
            b.close();
        }
        "circle" | "ellipse" => {
            let (cx, cy) = (n("cx"), n("cy"));
            let radii = if e.name == "circle" { [n("r"), n("r")] } else { [n("rx"), n("ry")] };
            b.move_to([cx + radii[0], cy]);
            b.arc_to(radii, 0.0, false, true, [cx - radii[0], cy]);
            b.arc_to(radii, 0.0, false, true, [cx + radii[0], cy]);
            b.close();
        }
        "line" => {
            b.move_to([n("x1"), n("y1")]);
            b.line_to([n("x2"), n("y2")]);
        }
        "polyline" | "polygon" => {
            let values: Vec<f32> = Numbers::new(e.attribute("points").unwrap_or("")).collect();
            for (i, p) in values.chunks_exact(2).enumerate() {
                if i == 0 { b.move_to([p[0], p[1]]) } else { b.line_to([p[0], p[1]]) }
            }
            if e.name == "polygon" {
                b.close();
            }
        }
        other => panic!("icon `{icon}`: the harness cannot draw the SVG element `{other}`"),
    }
    b.finish()
}

/// Reads numbers in the compact form of SVG, for example `1.4-1.4.5` as 1.4, -1.4 and 0.5.
struct Numbers<'a> {
    rest: &'a str,
}

impl<'a> Numbers<'a> {
    fn new(rest: &'a str) -> Self {
        Self { rest }
    }

    fn skip_separators(&mut self) {
        self.rest = self.rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
    }

    /// The flags of an arc are one digit and can stand directly before the next number.
    fn flag(&mut self) -> Option<bool> {
        self.skip_separators();
        let value = match self.rest.chars().next()? {
            '0' => false,
            '1' => true,
            _ => return None,
        };
        self.rest = &self.rest[1..];
        Some(value)
    }

    fn command(&mut self) -> Option<char> {
        self.skip_separators();
        let c = self.rest.chars().next().filter(char::is_ascii_alphabetic)?;
        self.rest = &self.rest[1..];
        Some(c)
    }
}

impl Iterator for Numbers<'_> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        self.skip_separators();
        let bytes = self.rest.as_bytes();
        let mut end = 0;
        let (mut dot, mut exponent) = (false, false);
        while end < bytes.len() {
            let after_e = end > 0 && matches!(bytes[end - 1], b'e' | b'E');
            match bytes[end] {
                b'0'..=b'9' => {}
                b'+' | b'-' if end == 0 || after_e => {}
                b'.' if !dot && !exponent => dot = true,
                b'e' | b'E' if !exponent && end > 0 => exponent = true,
                _ => break,
            }
            end += 1;
        }
        let value = self.rest[..end].parse().ok()?;
        self.rest = &self.rest[end..];
        Some(value)
    }
}

fn path_data(icon: &str, data: &str, b: &mut PathBuilder) {
    let mut n = Numbers::new(data);
    let mut command = ' ';
    // The second control point of the previous curve, for the smooth commands.
    let mut cubic: Option<Point> = None;
    let mut quad: Option<Point> = None;
    loop {
        n.skip_separators();
        if n.rest.is_empty() {
            return;
        }
        if let Some(c) = n.command() {
            command = c;
        } else if command == 'M' {
            command = 'L';
        } else if command == 'm' {
            command = 'l';
        }
        let at = b.position();
        let base = if command.is_ascii_lowercase() { at } else { [0.0, 0.0] };
        let bad = || -> ! { panic!("icon `{icon}`: a value is missing after `{command}` in the path `{data}`") };
        let point = |n: &mut Numbers| -> Point {
            match (n.next(), n.next()) {
                (Some(x), Some(y)) => [base[0] + x, base[1] + y],
                _ => bad(),
            }
        };
        let (mut next_cubic, mut next_quad) = (None, None);
        match command.to_ascii_uppercase() {
            'M' => b.move_to(point(&mut n)),
            'L' => b.line_to(point(&mut n)),
            'H' => b.line_to([base[0] + n.next().unwrap_or_else(|| bad()), at[1]]),
            'V' => b.line_to([at[0], base[1] + n.next().unwrap_or_else(|| bad())]),
            'C' => {
                let (c1, c2, p) = (point(&mut n), point(&mut n), point(&mut n));
                b.cubic_to(c1, c2, p);
                next_cubic = Some(c2);
            }
            'S' => {
                let c1 = cubic.map_or(at, |c| [2.0 * at[0] - c[0], 2.0 * at[1] - c[1]]);
                let (c2, p) = (point(&mut n), point(&mut n));
                b.cubic_to(c1, c2, p);
                next_cubic = Some(c2);
            }
            'Q' => {
                let (c, p) = (point(&mut n), point(&mut n));
                b.quad_to(c, p);
                next_quad = Some(c);
            }
            'T' => {
                let c = quad.map_or(at, |c| [2.0 * at[0] - c[0], 2.0 * at[1] - c[1]]);
                b.quad_to(c, point(&mut n));
                next_quad = Some(c);
            }
            'A' => {
                let (Some(rx), Some(ry), Some(rotation)) = (n.next(), n.next(), n.next()) else { bad() };
                let (Some(large), Some(sweep)) = (n.flag(), n.flag()) else { bad() };
                let p = point(&mut n);
                b.arc_to([rx, ry], rotation, large, sweep, p);
            }
            'Z' => b.close(),
            _ => panic!("icon `{icon}`: unknown command `{command}` in the path `{data}`"),
        }
        (cubic, quad) = (next_cubic, next_quad);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink(body: &str) -> f32 {
        render("test", body, 24.0, 24.0, [0.0, 0.0]).coverage.iter().sum()
    }

    #[test]
    fn numbers_can_touch_each_other() {
        assert_eq!(Numbers::new("1.4-1.4.5,3e-1 -2").collect::<Vec<_>>(), [1.4, -1.4, 0.5, 0.3, -2.0]);
        let mut n = Numbers::new("012-3");
        assert_eq!((n.flag(), n.flag()), (Some(false), Some(true)));
        assert_eq!(n.next(), Some(2.0));
        assert_eq!(n.next(), Some(-3.0));
    }

    #[test]
    fn a_stroke_covers_its_length_times_its_width() {
        let line = ink(r#"<path d="M4 12h16" fill="none" stroke="currentColor" stroke-width="2"/>"#);
        assert!((line - 32.0).abs() < 0.05, "{line}");
        let round = ink(r#"<path d="M4 12h16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#);
        assert!((round - 32.0 - std::f32::consts::PI).abs() < 0.1, "{round}");
        let ring = ink(r#"<circle cx="12" cy="12" r="8" fill="none" stroke="currentColor" stroke-width="2"/>"#);
        assert!((ring - 2.0 * std::f32::consts::PI * 8.0 * 2.0).abs() < 0.6, "{ring}");
        let disc = ink(r#"<circle cx="12" cy="12" r="8" fill="currentColor"/>"#);
        assert!((disc - std::f32::consts::PI * 64.0).abs() < 0.6, "{disc}");
    }

    #[test]
    fn dashes_and_closed_rectangles_have_the_expected_ink() {
        let full = ink(r#"<rect x="4" y="4" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2"/>"#);
        // The outer box is 18 x 18 and the inner box is 14 x 14.
        assert!((full - (18.0 * 18.0 - 14.0 * 14.0)).abs() < 0.2, "{full}");
        let dashed = ink(r#"<path d="M0 12h24" fill="none" stroke="currentColor" stroke-width="2" stroke-dasharray="3 3"/>"#);
        assert!((dashed - 24.0).abs() < 0.1, "{dashed}");
    }

    #[test]
    fn smooth_curves_continue_the_previous_control_point() {
        let a = ink(r#"<path d="M2 12C2 6 12 6 12 12S22 18 22 12" fill="none" stroke="currentColor" stroke-width="1"/>"#);
        let b = ink(r#"<path d="M2 12c0-6 10-6 10 0c0 6 10 6 10 0" fill="none" stroke="currentColor" stroke-width="1"/>"#);
        assert!((a - b).abs() < 0.01, "{a} {b}");
    }

    #[test]
    #[should_panic(expected = "cannot draw the SVG element `text`")]
    fn an_unknown_element_is_an_error() {
        ink(r#"<text x="1">a</text>"#);
    }
}
