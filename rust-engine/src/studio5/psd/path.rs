//! Path records: vector masks, shape paths, saved paths and the work path.
//!
//! A record has 26 bytes. Points are fractions of the document size, with y before x.

use serde::{Deserialize, Serialize};

use super::bytes::{Put, Reader};
use crate::pro_tools::{BezierNode, VectorPath};
use crate::rt_core::raster::Mask8;
use crate::studio5::outline::{FillRule, Outline};

/// Paths with more knots stay in the file, but the engine does not draw them. This limits the
/// time and the memory for a damaged file.
pub const MAX_KNOTS: usize = 50_000;

const RECORD: usize = 26;

/// One point of a subpath with its two control points, as `(x, y)`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Knot {
    pub before: (f64, f64),
    pub anchor: (f64, f64),
    pub after: (f64, f64),
    /// The control points move together.
    pub linked: bool,
}

/// How a subpath combines with the subpaths before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operation {
    /// The subpath belongs to the same shape as the subpath before it.
    Same,
    Exclude,
    #[default]
    Combine,
    Subtract,
    Intersect,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Subpath {
    pub closed: bool,
    pub operation: Operation,
    /// The subpath uses the nonzero winding rule, not the even-odd rule.
    pub non_zero: bool,
    pub knots: Vec<Knot>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PathData {
    pub subpaths: Vec<Subpath>,
    /// The fill starts with the complete canvas, not with an empty canvas.
    pub initial_fill: bool,
}

fn read_point(r: &mut Reader) -> Result<(f64, f64), String> {
    let (y, x) = (r.i32()?, r.i32()?);
    Ok((x as f64 / 16_777_216.0, y as f64 / 16_777_216.0))
}

fn put_point(out: &mut Vec<u8>, p: (f64, f64)) {
    // The cast limits values outside of the range of the format, and it changes NaN to 0.
    Put::i32(out, (p.1 * 16_777_216.0).round() as i32);
    Put::i32(out, (p.0 * 16_777_216.0).round() as i32);
}

impl PathData {
    /// Reads all complete records. Unknown records are ignored.
    pub fn parse(data: &[u8]) -> Self {
        let mut out = Self::default();
        for record in data.chunks_exact(RECORD) {
            let _ = out.read_record(&mut Reader::new(record));
        }
        out
    }

    fn read_record(&mut self, r: &mut Reader) -> Result<(), String> {
        let selector = r.u16()?;
        match selector {
            0 | 3 => {
                r.u16()?;
                let operation = match r.i16()? {
                    0 => Operation::Exclude,
                    1 => Operation::Combine,
                    2 => Operation::Subtract,
                    3 => Operation::Intersect,
                    _ => Operation::Same,
                };
                self.subpaths.push(Subpath { closed: selector == 0, operation, non_zero: r.u16()? == 2, knots: Vec::new() });
            }
            1 | 2 | 4 | 5 => {
                let knot = Knot {
                    before: read_point(r)?,
                    anchor: read_point(r)?,
                    after: read_point(r)?,
                    linked: selector == 1 || selector == 4,
                };
                if self.subpaths.is_empty() {
                    self.subpaths.push(Subpath { closed: selector < 3, ..Default::default() });
                }
                if let Some(s) = self.subpaths.last_mut() {
                    s.knots.push(knot);
                }
            }
            8 => self.initial_fill = r.u16()? != 0,
            _ => {}
        }
        Ok(())
    }

    pub fn write(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(RECORD * (2 + self.subpaths.len() + self.knot_count()));
        let record = |out: &mut Vec<u8>, selector: u16, f: &dyn Fn(&mut Vec<u8>)| {
            let start = out.len();
            Put::u16(out, selector);
            f(out);
            out.resize(start + RECORD, 0);
        };
        record(&mut out, 6, &|_| ());
        record(&mut out, 8, &|o| Put::u16(o, self.initial_fill as u16));
        for s in &self.subpaths {
            let operation = match s.operation {
                Operation::Same => -1i16,
                Operation::Exclude => 0,
                Operation::Combine => 1,
                Operation::Subtract => 2,
                Operation::Intersect => 3,
            };
            // The count has 2 bytes. A longer subpath becomes more than one open subpath.
            for knots in s.knots.chunks(u16::MAX as usize) {
                record(&mut out, if s.closed { 0 } else { 3 }, &|o| {
                    Put::u16(o, knots.len() as u16);
                    Put::i16(o, operation);
                    Put::u16(o, 1 + s.non_zero as u16);
                });
                for k in knots {
                    let selector = 1 + !k.linked as u16 + if s.closed { 0 } else { 3 };
                    record(&mut out, selector, &|o| {
                        put_point(o, k.before);
                        put_point(o, k.anchor);
                        put_point(o, k.after);
                    });
                }
            }
        }
        out
    }

    pub fn knot_count(&self) -> usize {
        self.subpaths.iter().map(|s| s.knots.len()).sum()
    }

    /// The coverage of the path in a document of `w` x `h` pixels. `None` when the path has
    /// more than [`MAX_KNOTS`] knots.
    pub fn mask(&self, w: u32, h: u32) -> Option<Mask8> {
        if self.knot_count() > MAX_KNOTS {
            return None;
        }
        let mut acc = Mask8::new(w, h, if self.initial_fill { 255 } else { 0 });
        let mut rest = &self.subpaths[..];
        while let Some(first) = rest.first() {
            let n = 1 + rest[1..].iter().take_while(|s| s.operation == Operation::Same).count();
            let mut outline = Outline::new();
            for s in &rest[..n] {
                outline.append(&s.outline(w, h));
            }
            rest = &rest[n..];
            let rule = if first.non_zero { FillRule::NonZero } else { FillRule::EvenOdd };
            let part = outline.fill(w, h, rule);
            let mul = |a: u8, b: u8| ((a as u32 * b as u32 + 127) / 255) as u8;
            for (a, m) in acc.data.iter_mut().zip(part.data) {
                *a = match first.operation {
                    Operation::Same | Operation::Combine => 255 - mul(255 - *a, 255 - m),
                    Operation::Exclude => mul(*a, 255 - m).saturating_add(mul(255 - *a, m)),
                    Operation::Subtract => mul(*a, 255 - m),
                    Operation::Intersect => mul(*a, m),
                };
            }
        }
        Some(acc)
    }

    /// One path of the base format for each subpath, in pixels.
    pub fn to_vector_paths(&self, name: &str, w: u32, h: u32) -> Vec<VectorPath> {
        let (w, h) = (w as f64, h as f64);
        self.subpaths
            .iter()
            .filter(|s| !s.knots.is_empty())
            .enumerate()
            .map(|(i, s)| VectorPath {
                name: if i == 0 { name.to_string() } else { format!("{name}{PART}{}", i + 1) },
                closed: s.closed,
                nodes: s
                    .knots
                    .iter()
                    .map(|k| BezierNode {
                        x: (k.anchor.0 * w) as f32,
                        y: (k.anchor.1 * h) as f32,
                        in_dx: ((k.before.0 - k.anchor.0) * w) as f32,
                        in_dy: ((k.before.1 - k.anchor.1) * h) as f32,
                        out_dx: ((k.after.0 - k.anchor.0) * w) as f32,
                        out_dy: ((k.after.1 - k.anchor.1) * h) as f32,
                    })
                    .collect(),
            })
            .collect()
    }

    /// Adds a path of the base format as a subpath.
    pub fn push_vector_path(&mut self, p: &VectorPath, w: u32, h: u32) {
        let at = |x: f32, y: f32| (x as f64 / w.max(1) as f64, y as f64 / h.max(1) as f64);
        let knots = p
            .nodes
            .iter()
            .map(|n| {
                // A corner without curves has linked control points on the anchor point.
                let cross = n.in_dx * n.out_dy - n.in_dy * n.out_dx;
                let dot = n.in_dx * n.out_dx + n.in_dy * n.out_dy;
                Knot {
                    before: at(n.x + n.in_dx, n.y + n.in_dy),
                    anchor: at(n.x, n.y),
                    after: at(n.x + n.out_dx, n.y + n.out_dy),
                    linked: cross.abs() < 1e-3 && dot <= 0.0,
                }
            })
            .collect();
        self.subpaths.push(Subpath { closed: p.closed, operation: Operation::Combine, non_zero: false, knots });
    }
}

/// Between the name of a path and the number of its subpath in the list of the base format.
pub const PART: &str = " · ";

/// Splits the name from [`PathData::to_vector_paths`] into the path name and the subpath number.
pub fn split_name(name: &str) -> (&str, usize) {
    match name.rsplit_once(PART).map(|(n, i)| (n, i.parse::<usize>())) {
        Some((n, Ok(i))) if i >= 2 => (n, i),
        _ => (name, 1),
    }
}

impl Subpath {
    /// The outline in pixels.
    pub fn outline(&self, w: u32, h: u32) -> Outline {
        let mut out = Outline::new();
        let px = |p: (f64, f64)| ((p.0 * w as f64) as f32, (p.1 * h as f64) as f32);
        let Some(first) = self.knots.first() else { return out };
        let start = px(first.anchor);
        out.move_to(start.0, start.1);
        let next = self.knots.iter().skip(1).chain(self.closed.then_some(first));
        for (a, b) in self.knots.iter().zip(next) {
            let (c1, c2, p) = (px(a.after), px(b.before), px(b.anchor));
            if a.after == a.anchor && b.before == b.anchor {
                out.line_to(p.0, p.1);
            } else {
                out.cubic_to(c1.0, c1.1, c2.0, c2.1, p.0, p.1);
            }
        }
        out.close();
        out
    }

    /// The box around the anchor points and control points: left, top, right, bottom.
    pub fn bounds(&self) -> Option<[f64; 4]> {
        self.knots.iter().flat_map(|k| [k.before, k.anchor, k.after]).fold(None, |b: Option<[f64; 4]>, p| {
            let b = b.unwrap_or([p.0, p.1, p.0, p.1]);
            Some([b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)])
        })
    }

    /// A closed subpath with straight lines.
    pub fn polygon(points: &[(f64, f64)]) -> Self {
        let knots = points.iter().map(|&p| Knot { before: p, anchor: p, after: p, linked: true }).collect();
        Self { closed: true, operation: Operation::Combine, non_zero: false, knots }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(a: f64, b: f64, operation: Operation) -> Subpath {
        Subpath { operation, ..Subpath::polygon(&[(a, a), (b, a), (b, b), (a, b)]) }
    }

    #[test]
    fn path_records_have_the_layout_of_the_format() {
        let mut p = PathData { subpaths: vec![square(0.25, 0.75, Operation::Subtract)], initial_fill: true };
        p.subpaths[0].knots[1].linked = false;
        p.subpaths.push(Subpath { closed: false, operation: Operation::Same, non_zero: true, ..square(0.0, 0.5, Operation::Same) });
        let v = p.write();
        assert_eq!(v.len(), 26 * (2 + 5 + 5));
        assert_eq!(v[..2], [0, 6]);
        assert_eq!(v[26..30], [0, 8, 0, 1]);
        assert_eq!(v[52..60], [0, 0, 0, 4, 0, 2, 0, 1]);
        // The second point: y = 0.25 comes first, then x = 0.75.
        assert_eq!(v[104..114], [0, 2, 0, 0x40, 0, 0, 0, 0xc0, 0, 0]);
        assert_eq!(PathData::parse(&v), p);
        for n in 0..v.len() {
            let _ = PathData::parse(&v[..n]).mask(16, 16);
        }
    }

    #[test]
    fn subpaths_combine_with_their_operation() {
        let area = |ops: &[(f64, f64, Operation)], initial_fill| {
            let subpaths = ops.iter().map(|&(a, b, o)| square(a, b, o)).collect();
            let m = PathData { subpaths, initial_fill }.mask(16, 16).unwrap();
            m.data.iter().map(|&v| v as u32).sum::<u32>() / 255
        };
        use Operation::*;
        assert_eq!(area(&[(0.0, 0.5, Combine)], false), 64);
        assert_eq!(area(&[(0.0, 0.5, Combine), (0.25, 0.75, Combine)], false), 64 + 64 - 16);
        assert_eq!(area(&[(0.0, 0.5, Combine), (0.25, 0.75, Exclude)], false), 64 + 64 - 32);
        assert_eq!(area(&[(0.0, 0.5, Combine), (0.25, 0.75, Subtract)], false), 64 - 16);
        assert_eq!(area(&[(0.0, 0.5, Combine), (0.25, 0.75, Intersect)], false), 16);
        assert_eq!(area(&[(0.0, 1.0, Combine), (0.25, 0.75, Same)], false), 256 - 64);
        assert_eq!(area(&[(0.0, 0.5, Subtract)], true), 256 - 64);
        assert_eq!(area(&[], false), 0);
    }

    #[test]
    fn paths_change_to_the_base_format_and_back() {
        let mut p = PathData { subpaths: vec![square(0.25, 0.75, Operation::Combine)], initial_fill: false };
        p.subpaths[0].knots[2] = Knot { before: (0.8, 0.75), anchor: (0.75, 0.75), after: (0.7, 0.75), linked: true };
        p.subpaths.push(square(0.0, 0.5, Operation::Combine));
        let v = p.to_vector_paths("Größe", 64, 32);
        assert_eq!((v[0].name.as_str(), v[1].name.as_str()), ("Größe", "Größe · 2"));
        assert_eq!((v[0].nodes[0].x, v[0].nodes[0].y), (16.0, 8.0));
        assert_eq!(split_name(&v[1].name), ("Größe", 2));
        assert_eq!(split_name("A · B"), ("A · B", 1));
        let mut back = PathData::default();
        v.iter().for_each(|v| back.push_vector_path(v, 64, 32));
        assert_eq!(back.write().len(), p.write().len());
        let close = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6;
        for (a, b) in back.subpaths.iter().flat_map(|s| &s.knots).zip(p.subpaths.iter().flat_map(|s| &s.knots)) {
            assert!(close(a.anchor, b.anchor) && close(a.before, b.before) && close(a.after, b.after) && a.linked == b.linked);
        }
    }

    #[test]
    fn very_long_paths_are_not_drawn() {
        let mut s = Subpath::polygon(&[(0.0, 0.0), (1.0, 1.0)]);
        s.knots = vec![s.knots[0]; 70_000];
        let p = PathData { subpaths: vec![s], initial_fill: false };
        assert!(p.mask(10, 10).is_none());
        // The count of a subpath record has 2 bytes.
        assert_eq!(PathData::parse(&p.write()).knot_count(), 70_000);
    }
}
