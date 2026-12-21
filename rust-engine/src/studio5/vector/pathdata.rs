//! SVG path data: the text of the `d` attribute.

use super::geom::{Pt, arc_cubics, pt};
use super::path::{Builder, FillRule, Path, PathOp, Subpath};

/// Reads path data. An error in the text gives the path before the error and a message, as a
/// browser does.
pub fn parse(text: &str) -> (Path, Option<String>) {
    let mut p = Parser { bytes: text.as_bytes(), at: 0, build: Builder::new(), pen: pt(0.0, 0.0), start: pt(0.0, 0.0), control: None };
    let error = p.run().err();
    (p.build.finish(FillRule::NonZero), error)
}

impl Path {
    /// Reads SVG path data. All commands are valid, also arcs.
    pub fn from_svg(text: &str) -> Result<Path, String> {
        match parse(text) {
            (p, None) => {
                p.check()?;
                Ok(p)
            }
            (_, Some(e)) => Err(e),
        }
    }

    /// Writes SVG path data with a number of decimal places. `minify` gives the shortest text:
    /// relative commands, short forms, and no spaces that are not necessary.
    pub fn to_svg(&self, decimals: usize, minify: bool) -> String {
        let mut w = Writer { decimals: decimals.min(12), minify, out: String::new(), pen: pt(0.0, 0.0), last: ' ', reflected: None };
        for s in &self.subpaths {
            w.subpath(s);
        }
        w.out
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
    build: Builder,
    pen: Pt,
    start: Pt,
    /// The last control point, for the smooth commands: true for a cubic curve.
    control: Option<(bool, Pt)>,
}

impl Parser<'_> {
    fn skip(&mut self, comma: bool) {
        let mut comma = comma;
        while let Some(&b) = self.bytes.get(self.at) {
            if b == b',' && comma {
                comma = false;
            } else if !matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0C) {
                break;
            }
            self.at += 1;
        }
    }

    fn error<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("Path data: {what} at character {}", self.at + 1))
    }

    fn number(&mut self) -> Result<f64, String> {
        self.skip(true);
        let from = self.at;
        let b = self.bytes;
        let digits = |mut i: usize| {
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            i
        };
        let mut i = from;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let whole = digits(i);
        let mut end = whole;
        let mut count = whole - i;
        if b.get(end) == Some(&b'.') {
            let fraction = digits(end + 1);
            count += fraction - end - 1;
            end = fraction;
        }
        if count == 0 {
            return self.error("a number is missing");
        }
        if matches!(b.get(end), Some(b'e' | b'E')) {
            let sign = end + 1 + usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
            let exponent = digits(sign);
            if exponent > sign {
                end = exponent;
            }
        }
        let value = std::str::from_utf8(&b[from..end]).ok().and_then(|t| t.parse::<f64>().ok()).filter(|v| v.is_finite());
        match value {
            Some(v) => {
                self.at = end;
                Ok(v)
            }
            None => self.error("a number is not valid"),
        }
    }

    /// A flag is one digit. The next number can follow without a space.
    fn flag(&mut self) -> Result<bool, String> {
        self.skip(true);
        let v = match self.bytes.get(self.at) {
            Some(b'0') => false,
            Some(b'1') => true,
            _ => return self.error("an arc flag must be 0 or 1"),
        };
        self.at += 1;
        Ok(v)
    }

    fn point(&mut self, relative: bool) -> Result<Pt, String> {
        let p = pt(self.number()?, self.number()?);
        Ok(if relative { self.pen + p } else { p })
    }

    /// True when another set of numbers follows, so the command repeats.
    fn more(&mut self) -> bool {
        self.skip(true);
        matches!(self.bytes.get(self.at), Some(b'0'..=b'9' | b'.' | b'-' | b'+'))
    }

    fn run(&mut self) -> Result<(), String> {
        self.skip(false);
        let mut first = true;
        while let Some(&c) = self.bytes.get(self.at) {
            if !c.is_ascii_alphabetic() {
                return self.error("a command letter is missing");
            }
            if first && !matches!(c, b'M' | b'm') {
                return self.error("the first command must be M");
            }
            first = false;
            self.at += 1;
            let relative = c.is_ascii_lowercase();
            let mut command = c.to_ascii_uppercase();
            if command == b'Z' {
                self.build.close();
                self.pen = self.start;
                self.control = None;
                self.skip(false);
                continue;
            }
            loop {
                self.command(command, relative)?;
                if command == b'M' {
                    // More points after a move are lines.
                    command = b'L';
                }
                if !self.more() {
                    break;
                }
            }
            self.skip(false);
        }
        Ok(())
    }

    fn command(&mut self, command: u8, relative: bool) -> Result<(), String> {
        let pen = self.pen;
        let mut control = None;
        match command {
            b'M' => {
                self.pen = self.point(relative)?;
                self.start = self.pen;
                self.build.move_to(self.pen);
            }
            b'L' => {
                self.pen = self.point(relative)?;
                self.build.line_to(self.pen);
            }
            b'H' => {
                self.pen.x = self.number()? + if relative { pen.x } else { 0.0 };
                self.build.line_to(self.pen);
            }
            b'V' => {
                self.pen.y = self.number()? + if relative { pen.y } else { 0.0 };
                self.build.line_to(self.pen);
            }
            b'C' | b'S' => {
                let a = if command == b'C' {
                    self.point(relative)?
                } else {
                    self.control.filter(|c| c.0).map_or(pen, |c| pen * 2.0 - c.1)
                };
                let (b, p) = (self.point(relative)?, self.point(relative)?);
                self.build.cubic_to(a, b, p);
                control = Some((true, b));
                self.pen = p;
            }
            b'Q' | b'T' => {
                let c = if command == b'Q' {
                    self.point(relative)?
                } else {
                    self.control.filter(|c| !c.0).map_or(pen, |c| pen * 2.0 - c.1)
                };
                let p = self.point(relative)?;
                self.build.quad_to(c, p);
                control = Some((false, c));
                self.pen = p;
            }
            b'A' => {
                let (rx, ry, angle) = (self.number()?, self.number()?, self.number()?);
                let (large, sweep) = (self.flag()?, self.flag()?);
                let p = self.point(relative)?;
                for c in arc(pen, rx, ry, angle, large, sweep, p) {
                    if c.is_line() {
                        self.build.line_to(c.p3);
                    } else {
                        self.build.cubic_to(c.p1, c.p2, c.p3);
                    }
                }
                self.pen = p;
            }
            _ => {
                self.at -= 1;
                return self.error("the command letter is not known");
            }
        }
        self.control = control;
        Ok(())
    }
}

/// An elliptical arc between two points, as in the implementation notes of SVG.
pub fn arc(from: Pt, rx: f64, ry: f64, angle_deg: f64, large: bool, sweep: bool, to: Pt) -> Vec<super::geom::Cubic> {
    use super::geom::Cubic;
    if from == to {
        return Vec::new();
    }
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx < 1e-12 || ry < 1e-12 {
        return vec![Cubic::line(from, to)];
    }
    let phi = angle_deg.to_radians();
    let (sin, cos) = phi.sin_cos();
    let half = (from - to) * 0.5;
    let q = pt(cos * half.x + sin * half.y, -sin * half.x + cos * half.y);
    let too_small = (q.x / rx).powi(2) + (q.y / ry).powi(2);
    if too_small > 1.0 {
        let k = too_small.sqrt();
        rx *= k;
        ry *= k;
    }
    let denominator = (rx * q.y).powi(2) + (ry * q.x).powi(2);
    let k = (((rx * ry).powi(2) - denominator) / denominator).max(0.0).sqrt() * if large == sweep { -1.0 } else { 1.0 };
    let c = pt(k * rx * q.y / ry, -k * ry * q.x / rx);
    let middle = (from + to) * 0.5;
    let center = pt(cos * c.x - sin * c.y + middle.x, sin * c.x + cos * c.y + middle.y);
    let unit = |p: Pt| pt((p.x - c.x) / rx, (p.y - c.y) / ry);
    let (a, b) = (unit(q), unit(-q));
    let start = a.angle();
    let mut delta = a.cross(b).atan2(a.dot(b));
    if sweep && delta <= 0.0 {
        delta += std::f64::consts::TAU;
    } else if !sweep && delta >= 0.0 {
        delta -= std::f64::consts::TAU;
    }
    let mut out = arc_cubics(center, rx, ry, phi, start, delta);
    // The ends are exact. Rounding must not open the path.
    if let Some(c) = out.first_mut() {
        c.p0 = from;
    }
    if let Some(c) = out.last_mut() {
        c.p3 = to;
    }
    out
}

/// Writes a number with a limited number of decimal places and without useless zeros.
pub fn format_number(v: f64, decimals: usize, minify: bool) -> String {
    if !v.is_finite() {
        return "0".into();
    }
    let mut s = format!("{v:.decimals$}");
    if s.contains('.') {
        s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
    }
    if s == "-0" || s.is_empty() {
        s = "0".into();
    }
    if minify {
        if let Some(rest) = s.strip_prefix("0.") {
            s = format!(".{rest}");
        } else if let Some(rest) = s.strip_prefix("-0.") {
            s = format!("-.{rest}");
        }
    }
    s
}

struct Writer {
    decimals: usize,
    minify: bool,
    out: String,
    /// The position after rounding, so that relative numbers do not add their errors.
    pen: Pt,
    last: char,
    /// The control point that a smooth command would use.
    reflected: Option<Pt>,
}

impl Writer {
    fn round(&self, p: Pt) -> Pt {
        let k = 10f64.powi(self.decimals as i32);
        let r = |v: f64| if v.abs() < 1e15 / k { (v * k).round() / k } else { v };
        pt(r(p.x), r(p.y))
    }

    /// One command as text. `last` is the letter of the command before it.
    fn text(&self, letter: char, values: &[f64]) -> String {
        let mut t = String::new();
        // A line after a move, and a repeated command, need no letter.
        let same = self.last == letter && letter != 'M' && letter != 'm';
        let implied = (self.last == 'M' && letter == 'L') || (self.last == 'm' && letter == 'l');
        let write_letter = !(self.minify && (same || implied));
        if write_letter {
            t.push(letter);
        }
        let mut previous_has_dot = false;
        for (i, &v) in values.iter().enumerate() {
            let n = format_number(v, self.decimals, self.minify);
            let first = i == 0 && write_letter;
            let joined = self.minify && !first && (n.starts_with('-') || (n.starts_with('.') && previous_has_dot));
            if !first && !joined {
                t.push(' ');
            }
            previous_has_dot = n.contains('.');
            t.push_str(&n);
        }
        t
    }

    /// Writes the shorter one of the absolute and the relative form.
    fn write(&mut self, letter: char, absolute: &[f64], relative: &[f64]) {
        let long = self.text(letter, absolute);
        let mut used = letter;
        let mut text = long;
        if self.minify {
            let small = letter.to_ascii_lowercase();
            let short = self.text(small, relative);
            if short.len() < text.len() || (letter == 'M' && self.out.is_empty() && short.len() == text.len()) {
                text = short;
                used = small;
            }
        } else if !self.out.is_empty() {
            self.out.push(' ');
        }
        // A repeated command without a letter can start with a number that has a dot. Then the
        // number before it must have a dot too, or a space is necessary.
        if text.starts_with('.') && !self.out.is_empty() && !last_number_has_dot(&self.out) {
            self.out.push(' ');
        }
        self.out.push_str(&text);
        self.last = used;
    }

    fn subpath(&mut self, s: &Subpath) {
        let Some(first) = s.anchors.first() else { return };
        let start = self.round(first.p);
        let d = start - self.pen;
        self.write('M', &[start.x, start.y], &[d.x, d.y]);
        self.pen = start;
        self.reflected = None;
        let count = s.segment_count();
        for (i, c) in s.curves().into_iter().enumerate() {
            let (a, b, p) = (self.round(c.p1), self.round(c.p2), self.round(c.p3));
            let pen = self.pen;
            if c.is_line() {
                if s.closed && i + 1 == count {
                    // `Z` draws the last line.
                    break;
                }
                let d = p - pen;
                if p == pen {
                    continue;
                } else if p.y == pen.y {
                    self.write('H', &[p.x], &[d.x]);
                } else if p.x == pen.x {
                    self.write('V', &[p.y], &[d.y]);
                } else {
                    self.write('L', &[p.x, p.y], &[d.x, d.y]);
                }
                self.reflected = None;
            } else {
                let (ra, rb, rp) = (a - pen, b - pen, p - pen);
                let expected = self.reflected.unwrap_or(pen);
                let unit = 0.5 * 10f64.powi(-(self.decimals as i32));
                if self.minify && (expected - a).len() < unit {
                    self.write('S', &[b.x, b.y, p.x, p.y], &[rb.x, rb.y, rp.x, rp.y]);
                } else {
                    self.write('C', &[a.x, a.y, b.x, b.y, p.x, p.y], &[ra.x, ra.y, rb.x, rb.y, rp.x, rp.y]);
                }
                self.reflected = Some(p * 2.0 - b);
            }
            self.pen = p;
        }
        if s.closed {
            if !self.minify {
                self.out.push(' ');
            }
            self.out.push(if self.minify { 'z' } else { 'Z' });
            self.last = 'Z';
            self.pen = start;
            self.reflected = None;
        }
    }
}

fn last_number_has_dot(text: &str) -> bool {
    text.bytes().rev().take_while(|b| b.is_ascii_digit() || *b == b'.').any(|b| b == b'.')
}

/// Splits the subpaths of a path into separate components with one operation.
pub fn separate(path: &mut Path, op: PathOp) {
    for s in &mut path.subpaths {
        s.op = Some(op);
    }
}

#[cfg(test)]
mod tests {
    use super::super::geom::testing::Rng;
    use super::super::path::Anchor;
    use super::*;

    #[test]
    fn all_commands_are_equal_in_absolute_and_relative_form() {
        let a = "M10 20 L30 20 H50 V40 C50 60 30 60 30 40 S10 20 10 40 Q15 60 20 40 T30 45 A10 5 30 0 1 45 50 Z";
        let r = "m10 20l20 0h20v20c0 20-20 20-20 0s-20-20-20 0q5 20 10 0t10 5a10 5 30 0 1 15 5z";
        let (a, r) = (Path::from_svg(a).unwrap(), Path::from_svg(r).unwrap());
        assert_eq!(a.subpaths.len(), 1);
        assert!(a.subpaths[0].closed);
        assert_eq!(a.anchor_count(), r.anchor_count());
        for (x, y) in a.subpaths[0].anchors.iter().zip(&r.subpaths[0].anchors) {
            assert!(x.p.dist(y.p) < 1e-9 && x.h_in.dist(y.h_in) < 1e-9 && x.h_out.dist(y.h_out) < 1e-9);
        }
        // The smooth commands reflect the last control point of the same type.
        assert_eq!(a.subpaths[0].anchors[4].h_out, pt(30.0, 20.0));
    }

    #[test]
    fn numbers_without_spaces_and_flags_are_valid() {
        let p = Path::from_svg("M.5.5L-1-1 1e1,2E-1+3 4a1 1 0 00.5.5").unwrap();
        let points: Vec<_> = p.subpaths[0].anchors.iter().map(|a| a.p).collect();
        assert_eq!(&points[..4], &[pt(0.5, 0.5), pt(-1.0, -1.0), pt(10.0, 0.2), pt(3.0, 4.0)]);
        assert_eq!(*points.last().unwrap(), pt(3.5, 4.5));
        // More points after M are lines, and a command after Z starts at the first point.
        let p = Path::from_svg("M1 1 5 1 5 5 z l2 2").unwrap();
        assert_eq!(p.subpaths.len(), 2);
        assert_eq!(p.subpaths[0].anchors.len(), 3);
        assert_eq!(p.subpaths[1].anchors[0], Anchor::corner(pt(1.0, 1.0)));
        assert_eq!(p.subpaths[1].anchors[1].p, pt(3.0, 3.0));
    }

    #[test]
    fn arcs_have_the_correct_geometry() {
        // A half circle, then the same circle with radii that are too small.
        for r in [50.0, 10.0] {
            let p = Path::from_svg(&format!("M0 0 A{r} {r} 0 0 1 100 0")).unwrap();
            assert!((p.len() - std::f64::consts::PI * 50.0).abs() < 0.05, "{}", p.len());
            assert!(p.bounds().unwrap().y0 < -49.9);
        }
        let large = Path::from_svg("M0 0 A50 50 0 1 0 50 50").unwrap();
        let small = Path::from_svg("M0 0 A50 50 0 0 0 50 50").unwrap();
        assert!((large.len() - 1.5 * std::f64::consts::PI * 50.0).abs() < 0.05);
        assert!((small.len() - 0.5 * std::f64::consts::PI * 50.0).abs() < 0.05);
        assert_eq!(Path::from_svg("M0 0 A0 5 0 0 1 9 9").unwrap().len(), 162f64.sqrt());
        assert!(Path::from_svg("M5 5 A4 4 0 0 1 5 5").unwrap().subpaths.is_empty(), "an arc without a length is nothing");
    }

    #[test]
    fn errors_keep_the_part_before_the_error() {
        for (text, anchors) in [("M0 0 L10 10 L", 2), ("M0 0 L10 10 X", 2), ("M0 0 L10 10 20", 2), ("L5 5", 0), ("M0 0 A1 1 0 2 0 5 5", 0), ("5 5", 0)] {
            let (p, e) = parse(text);
            assert!(e.is_some(), "{text}");
            assert_eq!(p.anchor_count(), anchors, "{text}");
            assert!(Path::from_svg(text).is_err());
        }
        assert_eq!(parse("").1, None);
        assert_eq!(parse(" \n").1, None);
        assert!(Path::from_svg("M0 0 L1e400 5").is_err());
        assert!(parse("M0 0 L5 5 é").1.is_some());
    }

    #[test]
    fn random_text_gives_no_panic() {
        let mut r = Rng(77);
        let alphabet = b"MmLlHhVvCcSsQqTtAaZz0123456789.-+eE, \n";
        for _ in 0..3000 {
            let text: String = (0..r.index(40)).map(|_| alphabet[r.index(alphabet.len())] as char).collect();
            let (p, _) = parse(&text);
            let _ = p.to_svg(3, true);
        }
    }

    #[test]
    fn written_path_data_gives_the_same_path() {
        let mut r = Rng(21);
        for round in 0..300 {
            let mut p = Path::new();
            for _ in 0..1 + r.index(3) {
                let anchors: Vec<Anchor> = (0..2 + r.index(6))
                    .map(|_| {
                        let mut q = || pt(r.range(-200.0, 200.0), r.range(-200.0, 200.0));
                        let (p, a, b) = (q(), q(), q());
                        match round % 4 {
                            0 => Anchor::corner(p),
                            1 => Anchor::smooth(p, a),
                            2 => Anchor::corner(pt(p.x.round(), 5.0)),
                            _ => Anchor::with_handles(p, a, b),
                        }
                    })
                    .collect();
                p.subpaths.push(Subpath::new(anchors, r.index(2) == 0));
            }
            for minify in [false, true] {
                let text = p.to_svg(4, minify);
                let q = Path::from_svg(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
                assert_eq!(p.subpaths.len(), q.subpaths.len(), "{text}");
                for (a, b) in p.subpaths.iter().zip(&q.subpaths) {
                    let (l, m) = (a.flatten(0.01), b.flatten(0.01));
                    assert!(l.iter().all(|&x| Path::from(b.clone()).nearest(x).map_or(f64::MAX, |n| n.distance) < 1e-3), "{text}");
                    assert!(m.iter().all(|&x| Path::from(a.clone()).nearest(x).map_or(f64::MAX, |n| n.distance) < 1e-3), "{text}");
                }
            }
            assert!(p.to_svg(4, true).len() <= p.to_svg(4, false).len());
        }
    }

    #[test]
    fn short_numbers() {
        assert_eq!(format_number(1.50000001, 3, false), "1.5");
        assert_eq!(format_number(-0.0001, 3, false), "0");
        assert_eq!(format_number(-0.25, 3, true), "-.25");
        assert_eq!(format_number(100.0, 0, false), "100");
        assert_eq!(format_number(f64::NAN, 3, false), "0");
        assert_eq!(Path::rect(0.0, 0.0, 10.0, 5.5).to_svg(2, false), "M0 0 H10 V5.5 H0 Z");
        assert_eq!(Path::rect(0.0, 0.0, 10.0, 5.5).to_svg(2, true), "m0 0H10V5.5H0z");
    }
}
