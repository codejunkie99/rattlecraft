//! Paint symmetry: each dab of a stroke gives mirrored, rotated or scaled copies.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SymmetryMode {
    #[default]
    Off,
    /// A mirror image across the vertical axis.
    Vertical,
    /// A mirror image across the horizontal axis.
    Horizontal,
    /// Mirror images across both axes.
    Dual,
    /// A mirror image across a diagonal axis.
    Diagonal,
    /// A mirror image across a circle: the inside of the circle maps to the outside.
    Circular,
    /// Copies on a logarithmic spiral: each copy is rotated and smaller than the previous one.
    Spiral,
    /// One mirror image across each of several parallel lines.
    ParallelLines,
    /// Rotated copies.
    Radial,
    /// Rotated copies, and a mirror image in each segment.
    Mandala,
}

pub const MODES: &[(&str, SymmetryMode)] = &[
    ("off", SymmetryMode::Off),
    ("vertical", SymmetryMode::Vertical),
    ("horizontal", SymmetryMode::Horizontal),
    ("dual", SymmetryMode::Dual),
    ("diagonal", SymmetryMode::Diagonal),
    ("circular", SymmetryMode::Circular),
    ("spiral", SymmetryMode::Spiral),
    ("parallelLines", SymmetryMode::ParallelLines),
    ("radial", SymmetryMode::Radial),
    ("mandala", SymmetryMode::Mandala),
];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Symmetry {
    pub mode: SymmetryMode,
    /// Segments of `radial` (2 to 12), `mandala` (3 to 10) and `spiral` (2 to 12), or the
    /// number of `parallelLines` (1 to 8).
    pub count: u32,
    /// The centre in document pixels. `None` is the centre of the document.
    pub center: Option<(f32, f32)>,
    /// Rotation of the axis in degrees, counterclockwise.
    pub angle: f32,
    /// Radius of the circle, or distance between the parallel lines, in pixels. 0 selects a
    /// quarter of the shorter side of the document.
    pub distance: f32,
    /// Size of the next copy of a spiral, in percent.
    pub spiral_scale: f32,
}

impl Default for Symmetry {
    fn default() -> Self {
        Self { mode: SymmetryMode::Off, count: 6, center: None, angle: 0.0, distance: 0.0, spiral_scale: 82.0 }
    }
}

/// One copy of the stroke.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Map {
    /// `p' = m * (p - c) + c + t`, with `m` in row order.
    Affine { m: [f32; 4], c: (f32, f32), t: (f32, f32) },
    /// Inversion in a circle.
    Circle { c: (f32, f32), r: f32 },
}

impl Map {
    pub const IDENTITY: Map = Map::Affine { m: [1.0, 0.0, 0.0, 1.0], c: (0.0, 0.0), t: (0.0, 0.0) };

    /// The new position and the local linear map (row order). `None` means that the copy of
    /// this point is too large or too far away to paint.
    pub fn apply(&self, x: f32, y: f32) -> Option<((f32, f32), [f32; 4])> {
        match *self {
            Map::Affine { m, c, t } => {
                let (dx, dy) = (x - c.0, y - c.1);
                Some(((m[0] * dx + m[1] * dy + c.0 + t.0, m[2] * dx + m[3] * dy + c.1 + t.1), m))
            }
            Map::Circle { c, r } => {
                let (dx, dy) = (x - c.0, y - c.1);
                let d2 = dx * dx + dy * dy;
                let s = r * r / d2.max(1e-12);
                if !(s < 16.0 && s > 1e-4) {
                    return None;
                }
                let (nx, ny) = (dx * dx / d2, dy * dy / d2);
                let k = -2.0 * dx * dy / d2;
                Some(((c.0 + dx * s, c.1 + dy * s), [s * (1.0 - 2.0 * nx), s * k, s * k, s * (1.0 - 2.0 * ny)]))
            }
        }
    }
}

impl Symmetry {
    pub fn is_off(&self) -> bool {
        self.mode == SymmetryMode::Off
    }

    pub fn validate(&self) -> Result<(), String> {
        let (lo, hi) = self.count_range();
        if self.count < lo || self.count > hi {
            return Err(format!("`count` must be between {lo} and {hi} for this symmetry"));
        }
        let ok = |v: f32, lo: f32, hi: f32| v.is_finite() && (lo..=hi).contains(&v);
        if !ok(self.angle, -360.0, 360.0) {
            return Err("`angle` must be between -360 and 360".into());
        }
        if !ok(self.distance, 0.0, 100_000.0) {
            return Err("`distance` must be between 0 and 100000".into());
        }
        if !ok(self.spiral_scale, 10.0, 200.0) {
            return Err("`spiralScale` must be between 10 and 200".into());
        }
        if self.center.is_some_and(|c| !ok(c.0, -1.0e5, 1.0e5) || !ok(c.1, -1.0e5, 1.0e5)) {
            return Err("The centre of the symmetry must be between -100000 and 100000".into());
        }
        Ok(())
    }

    /// The valid range of `count` for the mode.
    pub fn count_range(&self) -> (u32, u32) {
        match self.mode {
            SymmetryMode::Radial | SymmetryMode::Spiral => (2, 12),
            SymmetryMode::Mandala => (3, 10),
            SymmetryMode::ParallelLines => (1, 8),
            _ => (0, u32::MAX),
        }
    }

    /// The centre in document pixels.
    pub fn center_in(&self, w: u32, h: u32) -> (f32, f32) {
        self.center.unwrap_or((w as f32 * 0.5, h as f32 * 0.5))
    }

    fn distance_in(&self, w: u32, h: u32) -> f32 {
        if self.distance > 0.0 { self.distance } else { (w.min(h) as f32 * 0.25).max(1.0) }
    }

    /// All copies of the stroke. The first one is the stroke itself.
    pub fn maps(&self, w: u32, h: u32) -> Vec<Map> {
        let c = self.center_in(w, h);
        let affine = |m: [f32; 4]| Map::Affine { m, c, t: (0.0, 0.0) };
        // Reflection across a line through the centre. The angle is counterclockwise from the
        // positive x axis, and the y axis of the document points down.
        let reflect = |deg: f32| {
            let (s, co) = (2.0 * deg).to_radians().sin_cos();
            affine([clean(co), clean(-s), clean(-s), clean(-co)])
        };
        let rotate = |deg: f32, scale: f32| {
            let (s, co) = deg.to_radians().sin_cos();
            affine([scale * clean(co), scale * clean(s), scale * clean(-s), scale * clean(co)])
        };
        let mut out = vec![Map::IDENTITY];
        let n = self.count;
        match self.mode {
            SymmetryMode::Off => {}
            SymmetryMode::Vertical => out.push(reflect(90.0 + self.angle)),
            SymmetryMode::Horizontal => out.push(reflect(self.angle)),
            SymmetryMode::Dual => {
                out.push(reflect(90.0 + self.angle));
                out.push(reflect(self.angle));
                out.push(rotate(180.0, 1.0));
            }
            SymmetryMode::Diagonal => out.push(reflect(45.0 + self.angle)),
            SymmetryMode::Circular => out.push(Map::Circle { c, r: self.distance_in(w, h) }),
            SymmetryMode::Spiral => {
                for i in 1..n {
                    out.push(rotate(i as f32 * 360.0 / n as f32, (self.spiral_scale / 100.0).powi(i as i32)));
                }
            }
            SymmetryMode::ParallelLines => {
                let d = self.distance_in(w, h);
                let (s, co) = self.angle.to_radians().sin_cos();
                // Normal of the lines. They are vertical when the angle is 0.
                let (nx, ny) = (clean(co), clean(-s));
                let m = [1.0 - 2.0 * nx * nx, -2.0 * nx * ny, -2.0 * nx * ny, 1.0 - 2.0 * ny * ny];
                for i in 0..n {
                    let o = 2.0 * (i as f32 - (n as f32 - 1.0) * 0.5) * d;
                    out.push(Map::Affine { m, c, t: (o * nx, o * ny) });
                }
            }
            SymmetryMode::Radial => {
                for i in 1..n {
                    out.push(rotate(i as f32 * 360.0 / n as f32, 1.0));
                }
            }
            SymmetryMode::Mandala => {
                for i in 1..n {
                    out.push(rotate(i as f32 * 360.0 / n as f32, 1.0));
                }
                for i in 0..n {
                    out.push(reflect(90.0 + self.angle + i as f32 * 180.0 / n as f32));
                }
            }
        }
        out
    }

    /// The axis lines for the overlay on the canvas, as polylines in document pixels.
    pub fn guides(&self, w: u32, h: u32) -> Vec<Vec<(f32, f32)>> {
        let c = self.center_in(w, h);
        let l = (w as f32).hypot(h as f32) + (c.0 - w as f32 * 0.5).hypot(c.1 - h as f32 * 0.5);
        let ray = |deg: f32, from: f32, to: f32, off: (f32, f32)| {
            let (s, co) = deg.to_radians().sin_cos();
            vec![(c.0 + off.0 + co * from, c.1 + off.1 - s * from), (c.0 + off.0 + co * to, c.1 + off.1 - s * to)]
        };
        let line = |deg: f32| ray(deg, -l, l, (0.0, 0.0));
        let n = self.count;
        match self.mode {
            SymmetryMode::Off => Vec::new(),
            SymmetryMode::Vertical => vec![line(90.0 + self.angle)],
            SymmetryMode::Horizontal => vec![line(self.angle)],
            SymmetryMode::Dual => vec![line(90.0 + self.angle), line(self.angle)],
            SymmetryMode::Diagonal => vec![line(45.0 + self.angle)],
            SymmetryMode::Circular => {
                let r = self.distance_in(w, h);
                vec![(0..=96).map(|i| (i as f32 / 96.0 * std::f32::consts::TAU).sin_cos()).map(|(s, co)| (c.0 + r * co, c.1 + r * s)).collect()]
            }
            SymmetryMode::Spiral => {
                let step = std::f32::consts::TAU / n.max(1) as f32;
                let (k, start) = ((self.spiral_scale / 100.0).ln() / step, (90.0 + self.angle).to_radians());
                vec![
                    (0..=64 * n)
                        .map(|i| i as f32 / 64.0 * step)
                        .map(|a| {
                            let r = self.distance_in(w, h) * 1.5 * (k * a).exp();
                            (c.0 + r * (start + a).cos(), c.1 - r * (start + a).sin())
                        })
                        .collect(),
                ]
            }
            SymmetryMode::ParallelLines => {
                let d = self.distance_in(w, h);
                let (s, co) = self.angle.to_radians().sin_cos();
                (0..n).map(|i| (i as f32 - (n as f32 - 1.0) * 0.5) * d).map(|o| ray(90.0 + self.angle, -l, l, (o * co, -o * s))).collect()
            }
            SymmetryMode::Radial => (0..n).map(|i| ray(90.0 + self.angle + i as f32 * 360.0 / n as f32, 0.0, l, (0.0, 0.0))).collect(),
            SymmetryMode::Mandala => (0..n).map(|i| line(90.0 + self.angle + i as f32 * 180.0 / n as f32)).collect(),
        }
    }
}

/// Removes the rounding error of sine and cosine at multiples of 90 degrees, so that a mirror
/// image has exactly the same pixels.
fn clean(v: f32) -> f32 {
    if v.abs() < 1e-6 {
        0.0
    } else if (v.abs() - 1.0).abs() < 1e-6 {
        v.signum()
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(s: &Symmetry, x: f32, y: f32) -> Vec<(f32, f32)> {
        s.maps(200, 100).iter().filter_map(|m| m.apply(x, y)).map(|(p, _)| p).collect()
    }

    fn near(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
    }

    #[test]
    fn each_mode_has_the_correct_number_of_copies() {
        let s = |mode, count| Symmetry { mode, count, ..Symmetry::default() };
        for (mode, n) in [
            (SymmetryMode::Off, 1),
            (SymmetryMode::Vertical, 2),
            (SymmetryMode::Horizontal, 2),
            (SymmetryMode::Dual, 4),
            (SymmetryMode::Diagonal, 2),
            (SymmetryMode::Circular, 2),
        ] {
            assert_eq!(points(&s(mode, 6), 130.0, 20.0).len(), n, "{mode:?}");
        }
        for n in 2..=12 {
            assert_eq!(points(&s(SymmetryMode::Radial, n), 130.0, 20.0).len(), n as usize);
            assert_eq!(points(&s(SymmetryMode::Spiral, n), 130.0, 20.0).len(), n as usize);
        }
        for n in 3..=10 {
            assert_eq!(points(&s(SymmetryMode::Mandala, n), 130.0, 20.0).len(), 2 * n as usize);
        }
        for n in 1..=8 {
            assert_eq!(points(&s(SymmetryMode::ParallelLines, n), 130.0, 20.0).len(), 1 + n as usize);
        }
        assert!(s(SymmetryMode::Radial, 13).validate().is_err());
        assert!(s(SymmetryMode::Mandala, 2).validate().is_err());
        assert!(Symmetry { angle: f32::NAN, ..Symmetry::default() }.validate().is_err());
        assert!(Symmetry { center: Some((f32::INFINITY, 0.0)), ..Symmetry::default() }.validate().is_err());
    }

    #[test]
    fn copies_are_at_known_positions() {
        let s = |mode| Symmetry { mode, ..Symmetry::default() };
        assert_eq!(points(&s(SymmetryMode::Vertical), 130.0, 20.0)[1], (70.0, 20.0));
        assert_eq!(points(&s(SymmetryMode::Horizontal), 130.0, 20.0)[1], (130.0, 80.0));
        assert_eq!(points(&s(SymmetryMode::Dual), 130.0, 20.0)[3], (70.0, 80.0));
        // The diagonal goes up to the right: a point above the centre maps to the right.
        assert!(near(points(&s(SymmetryMode::Diagonal), 100.0, 20.0)[1], (130.0, 50.0)));
        // A quarter turn counterclockwise moves the point on the right to the top.
        let r = Symmetry { mode: SymmetryMode::Radial, count: 4, ..Symmetry::default() };
        assert!(near(points(&r, 130.0, 50.0)[1], (100.0, 20.0)));
        let r = Symmetry { angle: 90.0, center: Some((10.0, 20.0)), ..s(SymmetryMode::Vertical) };
        assert!(near(points(&r, 15.0, 5.0)[1], (15.0, 35.0)));
        let r = Symmetry { distance: 20.0, ..s(SymmetryMode::Circular) };
        assert!(near(points(&r, 110.0, 50.0)[1], (140.0, 50.0)));
        assert_eq!(points(&r, 100.0, 50.0).len(), 1, "the centre has no image");
        let r = Symmetry { mode: SymmetryMode::ParallelLines, count: 2, distance: 40.0, ..Symmetry::default() };
        // The lines are at x = 80 and x = 120.
        assert!(near(points(&r, 100.0, 7.0)[1], (60.0, 7.0)) && near(points(&r, 100.0, 7.0)[2], (140.0, 7.0)));
    }

    #[test]
    fn reflections_are_involutions_and_the_groups_are_closed() {
        for (mode, count) in
            [(SymmetryMode::Dual, 6), (SymmetryMode::Radial, 5), (SymmetryMode::Mandala, 3), (SymmetryMode::Mandala, 8), (SymmetryMode::Diagonal, 6)]
        {
            let s = Symmetry { mode, count, angle: 17.0, ..Symmetry::default() };
            let base = points(&s, 133.0, 21.0);
            for p in &base {
                for q in points(&s, p.0, p.1) {
                    assert!(base.iter().any(|b| near(*b, q)), "{mode:?} {count}: {q:?}");
                }
            }
        }
    }

    #[test]
    fn the_local_map_is_the_derivative() {
        for mode in [SymmetryMode::Circular, SymmetryMode::Spiral, SymmetryMode::Mandala, SymmetryMode::ParallelLines] {
            let s = Symmetry { mode, angle: 30.0, distance: 35.0, ..Symmetry::default() };
            for m in s.maps(200, 100) {
                let (p, j) = m.apply(131.0, 23.0).unwrap();
                let (px, _) = m.apply(131.05, 23.0).unwrap();
                let (py, _) = m.apply(131.0, 23.05).unwrap();
                for (a, b) in [((px.0 - p.0) / 0.05, j[0]), ((py.0 - p.0) / 0.05, j[1]), ((px.1 - p.1) / 0.05, j[2]), ((py.1 - p.1) / 0.05, j[3])] {
                    assert!((a - b).abs() < 0.02, "{mode:?}: {a} {b}");
                }
            }
        }
    }

    #[test]
    fn every_mode_has_finite_guides() {
        for (_, mode) in MODES {
            let s = Symmetry { mode: *mode, ..Symmetry::default() };
            let g = s.guides(300, 200);
            assert_eq!(g.is_empty(), *mode == SymmetryMode::Off);
            assert!(g.iter().flatten().all(|p| p.0.is_finite() && p.1.is_finite()));
        }
    }
}
