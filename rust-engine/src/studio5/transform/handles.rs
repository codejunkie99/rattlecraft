//! The mouse mathematics of the transform box: handles, hit test and constrained drags.
//!
//! The user interface keeps a [`Quad`] in document coordinates while the user drags. At the end
//! [`matrix`] converts the start box and the new quad to the matrix for [`super::free::apply`].

use super::matrix::{Mat3, Pt, Quad, is_convex, rect_quad};

/// A part of the transform box. Corners and sides count clockwise from the top left corner and
/// from the top side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Corner(usize),
    Side(usize),
    /// Inside of the box: move.
    Inside,
    /// Near a corner and outside of the box: turn.
    Turn,
    Reference,
}

/// The function of a drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    /// Move, scale and turn. The control key gives the distort functions.
    #[default]
    Free,
    Skew,
    Distort,
    Perspective,
}

/// The keys during a drag.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keys {
    /// Keep the proportions, move along one axis, or turn in steps of 15 degrees.
    pub shift: bool,
    /// Transform around the reference point.
    pub alt: bool,
    /// Move a corner freely, or skew with a side.
    pub control: bool,
}

/// The transform box at the start of a drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformBox {
    pub quad: Quad,
    pub reference: Pt,
}

impl TransformBox {
    /// An upright box `(x0, y0, x1, y1)` with the reference point in its centre.
    pub fn new(b: (f64, f64, f64, f64)) -> Self {
        Self { quad: rect_quad(b.0, b.1, b.2, b.3), reference: ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0) }
    }

    /// The positions of the four corners and of the four side centres.
    pub fn handles(&self) -> [(Handle, Pt); 8] {
        std::array::from_fn(|i| {
            let q = &self.quad;
            if i < 4 { (Handle::Corner(i), q[i]) } else { (Handle::Side(i - 4), middle(q[i - 4], q[(i - 3) % 4])) }
        })
    }

    /// The handle at a position. `radius` is the size of a handle in document pixels, so the
    /// caller divides the size on the screen by the zoom.
    pub fn hit(&self, p: Pt, radius: f64) -> Option<Handle> {
        let distance = |q: Pt| (p.0 - q.0).hypot(p.1 - q.1);
        let near = self.handles().into_iter().map(|(h, q)| (h, distance(q))).min_by(|a, b| a.1.total_cmp(&b.1))?;
        if near.1 <= radius {
            return Some(near.0);
        }
        if distance(self.reference) <= radius {
            return Some(Handle::Reference);
        }
        // A side reacts on its complete length.
        for i in 0..4 {
            let (a, b) = (self.quad[i], self.quad[(i + 1) % 4]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let l2 = dx * dx + dy * dy;
            if l2 > 0.0 {
                let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0);
                if distance((a.0 + dx * t, a.1 + dy * t)) <= radius * 0.5 {
                    return Some(Handle::Side(i));
                }
            }
        }
        if inside(&self.quad, p) {
            return Some(Handle::Inside);
        }
        self.quad.iter().any(|q| distance(*q) <= radius * 5.0).then_some(Handle::Turn)
    }

    /// The new box when the user drags `handle` from `from` to `to`. A drag that would give a
    /// shape without an area returns the start box.
    pub fn drag(&self, handle: Handle, from: Pt, to: Pt, mode: Mode, keys: Keys) -> TransformBox {
        let (mut dx, mut dy) = (to.0 - from.0, to.1 - from.1);
        if !dx.is_finite() || !dy.is_finite() {
            return *self;
        }
        let q = &self.quad;
        let mut out = *self;
        match handle {
            Handle::Reference => out.reference = (self.reference.0 + dx, self.reference.1 + dy),
            Handle::Inside => {
                if keys.shift {
                    if dx.abs() >= dy.abs() { dy = 0.0 } else { dx = 0.0 }
                }
                out = self.map(&Mat3::translate(dx, dy));
            }
            Handle::Turn => {
                let (c, angle) = (self.reference, |p: Pt, c: Pt| (p.1 - c.1).atan2(p.0 - c.0).to_degrees());
                let mut deg = angle(to, c) - angle(from, c);
                if keys.shift {
                    deg = (deg / 15.0).round() * 15.0;
                }
                out = self.map(&Mat3::rotate_deg(deg).about(c.0, c.1));
            }
            Handle::Corner(i) => {
                let i = i % 4;
                let mode = if keys.control && keys.alt && keys.shift {
                    Mode::Perspective
                } else if keys.control {
                    Mode::Distort
                } else {
                    mode
                };
                match mode {
                    Mode::Distort => {
                        if keys.shift {
                            // Move the corner along the nearer one of its two sides.
                            let (a, b) = (unit(q[i], q[(i + 1) % 4]), unit(q[i], q[(i + 3) % 4]));
                            let (ka, kb) = (dx * a.0 + dy * a.1, dx * b.0 + dy * b.1);
                            (dx, dy) = if ka.abs() >= kb.abs() { (a.0 * ka, a.1 * ka) } else { (b.0 * kb, b.1 * kb) };
                        }
                        out.quad[i] = (q[i].0 + dx, q[i].1 + dy);
                        if keys.alt && !keys.shift {
                            let k = (i + 2) % 4;
                            out.quad[k] = (q[k].0 - dx, q[k].1 - dy);
                        }
                    }
                    Mode::Perspective => {
                        // The other corner of the same side moves in the opposite direction.
                        let (a, b) = (unit(q[i], q[(i + 1) % 4]), unit(q[i], q[(i + 3) % 4]));
                        let (ka, kb) = (dx * a.0 + dy * a.1, dx * b.0 + dy * b.1);
                        let (k, u, n) = if ka.abs() >= kb.abs() { (ka, a, (i + 1) % 4) } else { (kb, b, (i + 3) % 4) };
                        out.quad[i] = (q[i].0 + u.0 * k, q[i].1 + u.1 * k);
                        out.quad[n] = (q[n].0 - u.0 * k, q[n].1 - u.1 * k);
                    }
                    Mode::Free | Mode::Skew => {
                        let fixed = if keys.alt { self.reference } else { q[(i + 2) % 4] };
                        out = self.scale(q[i], (q[i].0 + dx, q[i].1 + dy), fixed, true, true, keys.shift);
                    }
                }
            }
            Handle::Side(i) => {
                let i = i % 4;
                let (a, b) = (i, (i + 1) % 4);
                let from = middle(q[a], q[b]);
                let opposite = middle(q[(i + 2) % 4], q[(i + 3) % 4]);
                if keys.control || matches!(mode, Mode::Skew | Mode::Distort) {
                    let along = unit(q[a], q[b]);
                    let k = dx * along.0 + dy * along.1;
                    // Shift, and the skew function, keep the side on its line.
                    let (mx, my) = if keys.shift || mode == Mode::Skew { (along.0 * k, along.1 * k) } else { (dx, dy) };
                    for n in [a, b] {
                        out.quad[n] = (q[n].0 + mx, q[n].1 + my);
                    }
                    if keys.alt {
                        for n in [(i + 2) % 4, (i + 3) % 4] {
                            out.quad[n] = (q[n].0 - mx, q[n].1 - my);
                        }
                    }
                } else {
                    let fixed = if keys.alt { self.reference } else { opposite };
                    out = self.scale(from, (from.0 + dx, from.1 + dy), fixed, i % 2 == 1, i % 2 == 0, keys.shift);
                }
            }
        }
        if is_convex(&out.quad) { out } else { *self }
    }

    fn map(&self, m: &Mat3) -> TransformBox {
        TransformBox { quad: m.apply_quad(&self.quad), reference: m.apply(self.reference.0, self.reference.1) }
    }

    /// Scales along the sides of the box, so a turned box keeps its angle. `fixed` stays.
    fn scale(&self, from: Pt, to: Pt, fixed: Pt, width: bool, height: bool, proportional: bool) -> TransformBox {
        let q = &self.quad;
        let (u, v) = (unit(q[0], q[1]), unit(q[0], q[3]));
        let axes = Mat3::affine(u.0, u.1, v.0, v.1, fixed.0, fixed.1);
        let Some(back) = axes.inverse() else { return *self };
        let (a, b) = (back.apply(from.0, from.1), back.apply(to.0, to.1));
        let ratio = |on: bool, a: f64, b: f64| if on && a.abs() > 1e-9 { b / a } else { 1.0 };
        let (mut sx, mut sy) = (ratio(width, a.0, b.0), ratio(height, a.1, b.1));
        if proportional {
            let k = if !height {
                sx.abs()
            } else if !width {
                sy.abs()
            } else {
                // The position on the diagonal gives one factor for both sides.
                ((a.0 * b.0 + a.1 * b.1) / (a.0 * a.0 + a.1 * a.1)).abs()
            };
            (sx, sy) = (k.copysign(sx), k.copysign(sy));
        }
        if sx.abs() < 1e-6 || sy.abs() < 1e-6 {
            return *self;
        }
        self.map(&back.then(&Mat3::scale(sx, sy)).then(&axes))
    }
}

/// The matrix that converts the start box of a transform to the current quad.
pub fn matrix(start: &TransformBox, now: &Quad) -> Result<Mat3, String> {
    Mat3::quad_to_quad(&start.quad, now)
}

fn middle(a: Pt, b: Pt) -> Pt {
    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
}

fn unit(a: Pt, b: Pt) -> Pt {
    let l = (b.0 - a.0).hypot(b.1 - a.1).max(1e-12);
    ((b.0 - a.0) / l, (b.1 - a.1) / l)
}

fn inside(q: &Quad, p: Pt) -> bool {
    let side = |i: usize| {
        let (a, b) = (q[i], q[(i + 1) % 4]);
        (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
    };
    (0..4).all(|i| side(i) >= 0.0) || (0..4).all(|i| side(i) <= 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Keys = Keys { shift: false, alt: false, control: false };

    fn near(a: Quad, b: Quad) -> bool {
        a.iter().zip(&b).all(|(p, q)| (p.0 - q.0).abs() < 1e-9 && (p.1 - q.1).abs() < 1e-9)
    }

    #[test]
    fn the_hit_test_finds_each_part() {
        let b = TransformBox::new((100.0, 100.0, 300.0, 200.0));
        let hit = |x, y| b.hit((x, y), 6.0);
        assert_eq!(hit(102.0, 99.0), Some(Handle::Corner(0)));
        assert_eq!(hit(300.0, 204.0), Some(Handle::Corner(2)));
        assert_eq!(hit(200.0, 100.0), Some(Handle::Side(0)));
        assert_eq!(hit(299.0, 130.0), Some(Handle::Side(1)));
        assert_eq!(hit(201.0, 151.0), Some(Handle::Reference));
        assert_eq!(hit(150.0, 170.0), Some(Handle::Inside));
        assert_eq!(hit(315.0, 215.0), Some(Handle::Turn));
        assert_eq!(hit(600.0, 600.0), None);
    }

    #[test]
    fn a_corner_scales_with_the_keys() {
        let b = TransformBox::new((0.0, 0.0, 100.0, 50.0));
        let drag = |keys| b.drag(Handle::Corner(2), (100.0, 50.0), (150.0, 100.0), Mode::Free, keys).quad;
        assert!(near(drag(NONE), rect_quad(0.0, 0.0, 150.0, 100.0)));
        // The proportions stay with shift: the drag has the length 0.6 along the diagonal.
        assert!(near(drag(Keys { shift: true, ..NONE }), rect_quad(0.0, 0.0, 160.0, 80.0)));
        assert!(near(drag(Keys { alt: true, ..NONE }), rect_quad(-50.0, -50.0, 150.0, 100.0)));
        let free = drag(Keys { control: true, ..NONE });
        assert!(near(free, [(0.0, 0.0), (100.0, 0.0), (150.0, 100.0), (0.0, 50.0)]));
    }

    #[test]
    fn a_side_changes_one_direction_also_in_a_turned_box() {
        let b = TransformBox::new((0.0, 0.0, 100.0, 50.0));
        let wide = b.drag(Handle::Side(1), (100.0, 25.0), (120.0, 90.0), Mode::Free, NONE);
        assert!(near(wide.quad, rect_quad(0.0, 0.0, 120.0, 50.0)));
        let turned = b.map(&Mat3::rotate_deg(90.0).about(50.0, 25.0));
        // After the turn, the right side of the image points down.
        let long = turned.drag(Handle::Side(1), (50.0, 75.0), (50.0, 95.0), Mode::Free, NONE);
        let size = (long.quad[1].1 - long.quad[0].1, (long.quad[3].0 - long.quad[0].0).abs());
        assert!((size.0 - 120.0).abs() < 1e-9 && (size.1 - 50.0).abs() < 1e-9, "{size:?}");
    }

    #[test]
    fn turns_moves_skews_and_perspective_have_constraints() {
        let b = TransformBox::new((0.0, 0.0, 100.0, 100.0));
        let shift = Keys { shift: true, ..NONE };
        let r = b.drag(Handle::Turn, (150.0, 50.0), (150.0, 80.0), Mode::Free, shift);
        assert!(near(r.quad, Mat3::rotate_deg(15.0).about(50.0, 50.0).apply_quad(&b.quad)));
        let m = b.drag(Handle::Inside, (10.0, 10.0), (40.0, 15.0), Mode::Free, shift);
        assert!(near(m.quad, rect_quad(30.0, 0.0, 130.0, 100.0)));
        let s = b.drag(Handle::Side(0), (50.0, 0.0), (70.0, 30.0), Mode::Skew, NONE);
        assert!(near(s.quad, [(20.0, 0.0), (120.0, 0.0), (100.0, 100.0), (0.0, 100.0)]));
        let p = b.drag(Handle::Corner(0), (0.0, 0.0), (20.0, 3.0), Mode::Perspective, NONE);
        assert!(near(p.quad, [(20.0, 0.0), (80.0, 0.0), (100.0, 100.0), (0.0, 100.0)]));
        let m = matrix(&b, &p.quad).unwrap();
        assert!((m.apply(100.0, 0.0).0 - 80.0).abs() < 1e-9);
        // A corner that crosses the box has no valid shape.
        let bad = b.drag(Handle::Corner(0), (0.0, 0.0), (400.0, 400.0), Mode::Distort, NONE);
        assert_eq!(bad, b);
        assert_eq!(b.drag(Handle::Inside, (0.0, 0.0), (f64::NAN, 0.0), Mode::Free, NONE), b);
    }
}
