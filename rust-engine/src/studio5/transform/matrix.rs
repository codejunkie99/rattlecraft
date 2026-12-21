//! The 3 x 3 matrix of an affine or projective transform.
//!
//! Positions are continuous: pixel `i` covers the range `i..i + 1` and its centre is `i + 0.5`.
//! The y axis points down, so a positive angle turns an image clockwise on the screen.

pub type Pt = (f64, f64);

/// Four corners: top left, top right, bottom right, bottom left.
pub type Quad = [Pt; 4];

/// Rows of the matrix. A point `(x, y)` goes to `(X / W, Y / W)` with `(X, Y, W) = M * (x, y, 1)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat3(pub [[f64; 3]; 3]);

impl Default for Mat3 {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// The parts of an affine matrix: `move * rotate * skew * scale`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parts {
    pub tx: f64,
    pub ty: f64,
    /// 1 is the original size. A negative value of `scale_y` is a mirrored image.
    pub scale_x: f64,
    pub scale_y: f64,
    /// Clockwise angle in degrees, -180 to 180.
    pub angle: f64,
    /// Horizontal skew angle in degrees, -90 to 90.
    pub skew: f64,
}

/// The numeric entry of a transform: the reference point moves to `(x, y)`, and the scale, the
/// skew and the angle apply around it, in this order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub ref_x: f64,
    pub ref_y: f64,
    pub x: f64,
    pub y: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub angle: f64,
    pub h_skew: f64,
    pub v_skew: f64,
}

impl Placement {
    /// No change, with the reference point `(x, y)`.
    pub fn at(x: f64, y: f64) -> Self {
        Self { ref_x: x, ref_y: y, x, y, scale_x: 1.0, scale_y: 1.0, angle: 0.0, h_skew: 0.0, v_skew: 0.0 }
    }

    pub fn matrix(&self) -> Mat3 {
        Mat3::translate(-self.ref_x, -self.ref_y)
            .then(&Mat3::scale(self.scale_x, self.scale_y))
            .then(&Mat3::skew_deg(self.h_skew, self.v_skew))
            .then(&Mat3::rotate_deg(self.angle))
            .then(&Mat3::translate(self.x, self.y))
    }
}

impl Mat3 {
    pub const IDENTITY: Mat3 = Mat3([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);

    /// `x' = a x + c y + e` and `y' = b x + d y + f`.
    pub fn affine(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64) -> Self {
        Mat3([[a, c, e], [b, d, f], [0.0, 0.0, 1.0]])
    }

    pub fn translate(x: f64, y: f64) -> Self {
        Self::affine(1.0, 0.0, 0.0, 1.0, x, y)
    }

    pub fn scale(x: f64, y: f64) -> Self {
        Self::affine(x, 0.0, 0.0, y, 0.0, 0.0)
    }

    /// Turns clockwise. Quarter turns have exact values, so they copy pixels without a change.
    pub fn rotate_deg(deg: f64) -> Self {
        let d = deg.rem_euclid(360.0);
        let (s, c) = if d == 0.0 {
            (0.0, 1.0)
        } else if d == 90.0 {
            (1.0, 0.0)
        } else if d == 180.0 {
            (0.0, -1.0)
        } else if d == 270.0 {
            (-1.0, 0.0)
        } else {
            d.to_radians().sin_cos()
        };
        Self::affine(c, s, -s, c, 0.0, 0.0)
    }

    /// Moves points to the side in proportion to their distance from the other axis.
    pub fn skew_deg(horizontal: f64, vertical: f64) -> Self {
        Self::affine(1.0, vertical.to_radians().tan(), horizontal.to_radians().tan(), 1.0, 0.0, 0.0)
    }

    /// The transform that applies `self` first and `next` after it.
    pub fn then(&self, next: &Mat3) -> Mat3 {
        let mut m = [[0.0; 3]; 3];
        for (r, row) in m.iter_mut().enumerate() {
            for (c, v) in row.iter_mut().enumerate() {
                *v = (0..3).map(|k| next.0[r][k] * self.0[k][c]).sum();
            }
        }
        Mat3(m)
    }

    /// Applies the transform around the point `(x, y)` and not around the origin.
    pub fn about(&self, x: f64, y: f64) -> Mat3 {
        Mat3::translate(-x, -y).then(self).then(&Mat3::translate(x, y))
    }

    pub fn is_finite(&self) -> bool {
        self.0.iter().flatten().all(|v| v.is_finite())
    }

    pub fn is_affine(&self) -> bool {
        self.0[2][0] == 0.0 && self.0[2][1] == 0.0 && self.0[2][2] == 1.0
    }

    pub fn det(&self) -> f64 {
        let m = &self.0;
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    }

    /// `None` for a matrix that flattens the plane to a line or a point.
    pub fn inverse(&self) -> Option<Mat3> {
        let m = &self.0;
        let det = self.det();
        // Compare with the size of the terms: a small scale is valid, a flat matrix is not.
        let size = (m[0][0].hypot(m[1][0]) * m[0][1].hypot(m[1][1])).max(f64::MIN_POSITIVE) * m[2][2].abs().max(1e-12);
        if !det.is_finite() || det.abs() <= size * 1e-12 {
            return None;
        }
        let c = |r0: usize, c0: usize, r1: usize, c1: usize| (m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0]) / det;
        let mut inv = [
            [c(1, 1, 2, 2), c(0, 2, 2, 1), c(0, 1, 1, 2)],
            [c(1, 2, 2, 0), c(0, 0, 2, 2), c(0, 2, 1, 0)],
            [c(1, 0, 2, 1), c(0, 1, 2, 0), c(0, 0, 1, 1)],
        ];
        if self.is_affine() {
            inv[2] = [0.0, 0.0, 1.0];
        }
        let inv = Mat3(inv);
        inv.is_finite().then_some(inv)
    }

    /// The third homogeneous coordinate of a point. It is not positive behind the horizon.
    pub fn w_at(&self, x: f64, y: f64) -> f64 {
        self.0[2][0] * x + self.0[2][1] * y + self.0[2][2]
    }

    /// Transforms a point. The result is not finite for a point on the horizon.
    pub fn apply(&self, x: f64, y: f64) -> Pt {
        let m = &self.0;
        let (px, py) = (m[0][0] * x + m[0][1] * y + m[0][2], m[1][0] * x + m[1][1] * y + m[1][2]);
        if self.is_affine() {
            return (px, py);
        }
        let w = self.w_at(x, y);
        (px / w, py / w)
    }

    /// Transforms a direction. Only an affine matrix gives the same result at each position.
    pub fn apply_vector(&self, x: f64, y: f64) -> Pt {
        (self.0[0][0] * x + self.0[0][1] * y, self.0[1][0] * x + self.0[1][1] * y)
    }

    pub fn apply_quad(&self, q: &Quad) -> Quad {
        q.map(|(x, y)| self.apply(x, y))
    }

    /// The factor for lengths that have no direction, for example a stroke width.
    /// For a projective matrix it is the factor at the point `(x, y)`.
    pub fn mean_scale_at(&self, x: f64, y: f64) -> f64 {
        let j = self.jacobian(x, y);
        (j[0][0] * j[1][1] - j[0][1] * j[1][0]).abs().sqrt()
    }

    /// The derivative of the transform at a point: `[[dX/dx, dX/dy], [dY/dx, dY/dy]]`.
    pub fn jacobian(&self, x: f64, y: f64) -> [[f64; 2]; 2] {
        let m = &self.0;
        if self.is_affine() {
            return [[m[0][0], m[0][1]], [m[1][0], m[1][1]]];
        }
        let w = self.w_at(x, y);
        let (px, py) = self.apply(x, y);
        [
            [(m[0][0] - px * m[2][0]) / w, (m[0][1] - px * m[2][1]) / w],
            [(m[1][0] - py * m[2][0]) / w, (m[1][1] - py * m[2][1]) / w],
        ]
    }

    /// Splits an affine matrix into move, rotation, skew and scale. `None` for a projective or
    /// flat matrix.
    pub fn decompose(&self) -> Option<Parts> {
        if !self.is_affine() || self.inverse().is_none() {
            return None;
        }
        let m = &self.0;
        let (a, b, c, d) = (m[0][0], m[1][0], m[0][1], m[1][1]);
        let scale_x = a.hypot(b);
        let (sin, cos) = (b / scale_x, a / scale_x);
        let (k, scale_y) = (cos * c + sin * d, cos * d - sin * c);
        Some(Parts {
            tx: m[0][2],
            ty: m[1][2],
            scale_x,
            scale_y,
            angle: b.atan2(a).to_degrees(),
            skew: (k / scale_y).atan().to_degrees(),
        })
    }

    /// The transform of the unit square to `q`.
    fn from_unit_square(q: &Quad) -> Option<Mat3> {
        let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = *q;
        let (sx, sy) = (x0 - x1 + x2 - x3, y0 - y1 + y2 - y3);
        let size = q.iter().flat_map(|p| [p.0.abs(), p.1.abs()]).fold(1.0, f64::max);
        let m = if sx.abs() <= size * 1e-13 && sy.abs() <= size * 1e-13 {
            // A parallelogram needs no perspective.
            Mat3([[x1 - x0, x3 - x0, x0], [y1 - y0, y3 - y0, y0], [0.0, 0.0, 1.0]])
        } else {
            let (dx1, dx2, dy1, dy2) = (x1 - x2, x3 - x2, y1 - y2, y3 - y2);
            let det = dx1 * dy2 - dx2 * dy1;
            if det == 0.0 {
                return None;
            }
            let g = (sx * dy2 - dx2 * sy) / det;
            let h = (dx1 * sy - sx * dy1) / det;
            Mat3([[x1 - x0 + g * x1, x3 - x0 + h * x3, x0], [y1 - y0 + g * y1, y3 - y0 + h * y3, y0], [g, h, 1.0]])
        };
        m.is_finite().then_some(m)
    }

    /// The transform that moves the corners of `src` to the corners of `dst`.
    ///
    /// The function returns an error if one of the quads is not convex. Then a part of the image
    /// would be behind the horizon.
    pub fn quad_to_quad(src: &Quad, dst: &Quad) -> Result<Mat3, String> {
        if !src.iter().chain(dst).all(|p| p.0.is_finite() && p.1.is_finite()) {
            return Err("The corners must be finite numbers".into());
        }
        if !is_convex(src) || !is_convex(dst) {
            return Err("The four corners must form a convex shape with an area".into());
        }
        let flat = || "The four corners must form a convex shape with an area".to_string();
        let a = Self::from_unit_square(src).and_then(|m| m.inverse()).ok_or_else(flat)?;
        let mut m = a.then(&Self::from_unit_square(dst).ok_or_else(flat)?);
        // Give the points of `src` a positive W, and give an affine matrix its simple form.
        let w = m.w_at(src[0].0, src[0].1);
        let k = if m.0[2][2].abs() > w.abs() * 1e-9 && m.0[2][2].signum() == w.signum() { m.0[2][2] } else { w };
        if k == 0.0 || !k.is_finite() {
            return Err(flat());
        }
        m.0.iter_mut().flatten().for_each(|v| *v /= k);
        let reach = src.iter().map(|p| p.0.abs().max(p.1.abs())).fold(1.0, f64::max);
        if m.0[2][0].abs() * reach < 1e-12 && m.0[2][1].abs() * reach < 1e-12 {
            m.0[2] = [0.0, 0.0, 1.0];
        }
        if m.is_finite() && m.inverse().is_some() { Ok(m) } else { Err(flat()) }
    }
}

/// The corners of a rectangle.
pub fn rect_quad(x0: f64, y0: f64, x1: f64, y1: f64) -> Quad {
    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
}

/// The box around points: `(x0, y0, x1, y1)`.
pub fn bounds(points: &[Pt]) -> (f64, f64, f64, f64) {
    points.iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| {
        (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1))
    })
}

/// True if all corners turn in the same direction and the shape has an area. A mirrored quad
/// is convex too.
pub fn is_convex(q: &Quad) -> bool {
    let size = q.iter().flat_map(|p| [(p.0 - q[0].0).abs(), (p.1 - q[0].1).abs()]).fold(0.0, f64::max);
    let turn = |i: usize| {
        let (a, b, c) = (q[i], q[(i + 1) % 4], q[(i + 2) % 4]);
        (b.0 - a.0) * (c.1 - b.1) - (b.1 - a.1) * (c.0 - b.0)
    };
    let limit = size * size * 1e-9;
    size > 0.0 && ((0..4).all(|i| turn(i) > limit) || (0..4).all(|i| turn(i) < -limit))
}

/// Cuts a polygon at the line `a x + b y + c = min` and keeps the part above `min`.
pub fn clip_half_plane(points: &[Pt], a: f64, b: f64, c: f64, min: f64) -> Vec<Pt> {
    let side = |p: Pt| a * p.0 + b * p.1 + c - min;
    let mut out = Vec::with_capacity(points.len() + 1);
    for i in 0..points.len() {
        let (p, q) = (points[i], points[(i + 1) % points.len()]);
        let (sp, sq) = (side(p), side(q));
        if sp >= 0.0 {
            out.push(p);
        }
        if (sp >= 0.0) != (sq >= 0.0) {
            let t = sp / (sp - sq);
            out.push((p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t));
        }
    }
    out
}

/// Cuts a polygon at the edges of the box `(x0, y0, x1, y1)`.
pub fn clip_box(points: &[Pt], b: (f64, f64, f64, f64)) -> Vec<Pt> {
    let p = clip_half_plane(points, 1.0, 0.0, 0.0, b.0);
    let p = clip_half_plane(&p, 0.0, 1.0, 0.0, b.1);
    let p = clip_half_plane(&p, -1.0, 0.0, 0.0, -b.2);
    clip_half_plane(&p, 0.0, -1.0, 0.0, -b.3)
}

/// The area of a polygon. The sign gives the direction of the corners.
pub fn signed_area(points: &[Pt]) -> f64 {
    let n = points.len();
    (0..n).map(|i| points[i].0 * points[(i + 1) % n].1 - points[(i + 1) % n].0 * points[i].1).sum::<f64>() * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Pt, b: Pt, tolerance: f64) -> bool {
        (a.0 - b.0).abs() < tolerance && (a.1 - b.1).abs() < tolerance
    }

    #[test]
    fn a_positive_angle_turns_clockwise_and_quarter_turns_are_exact() {
        assert_eq!(Mat3::rotate_deg(90.0).apply(1.0, 0.0), (0.0, 1.0));
        assert_eq!(Mat3::rotate_deg(-90.0).apply(1.0, 0.0), (0.0, -1.0));
        assert_eq!(Mat3::rotate_deg(450.0), Mat3::rotate_deg(90.0));
        let four = (0..4).fold(Mat3::IDENTITY, |m, _| m.then(&Mat3::rotate_deg(90.0)));
        assert_eq!(four, Mat3::IDENTITY);
    }

    #[test]
    fn a_transform_and_its_inverse_give_the_same_point() {
        let p = Placement { ref_x: 40.0, ref_y: 30.0, x: 55.5, y: -20.0, scale_x: 1.7, scale_y: -0.4, angle: 33.0, h_skew: 12.0, v_skew: -5.0 };
        let m = p.matrix();
        assert!(near(m.apply(40.0, 30.0), (55.5, -20.0), 1e-9));
        let back = m.then(&m.inverse().unwrap());
        for (x, y) in [(0.0, 0.0), (1000.0, -3000.0), (17.25, 4.0)] {
            assert!(near(back.apply(x, y), (x, y), 1e-8));
        }
        assert!(Mat3::scale(0.0, 1.0).inverse().is_none());
        assert!(Mat3::scale(1e-4, 1e-4).inverse().is_some());
    }

    #[test]
    fn the_parts_of_a_matrix_build_the_same_matrix() {
        for (sx, sy, angle, skew) in [(1.0, 1.0, 0.0, 0.0), (2.0, 0.5, 30.0, 10.0), (0.3, -1.4, -170.0, -45.0), (5.0, 5.0, 90.0, 0.0)] {
            let m = Mat3::scale(sx, sy).then(&Mat3::skew_deg(skew, 0.0)).then(&Mat3::rotate_deg(angle)).then(&Mat3::translate(7.0, -3.0));
            let p = m.decompose().unwrap();
            assert!((p.scale_x - sx).abs() < 1e-12 && (p.scale_y - sy).abs() < 1e-12, "{p:?}");
            assert!((p.angle - angle).abs() < 1e-9 && (p.skew - skew).abs() < 1e-9, "{p:?}");
            assert_eq!((p.tx, p.ty), (7.0, -3.0));
        }
        assert!(Mat3::scale(0.0, 0.0).decompose().is_none());
    }

    #[test]
    fn a_quad_transform_moves_each_corner_and_keeps_straight_lines() {
        let src = rect_quad(10.0, 20.0, 110.0, 80.0);
        let dst = [(0.0, 0.0), (90.0, 15.0), (100.0, 70.0), (-20.0, 60.0)];
        let m = Mat3::quad_to_quad(&src, &dst).unwrap();
        assert!(!m.is_affine());
        for (a, b) in src.iter().zip(&dst) {
            assert!(near(m.apply(a.0, a.1), *b, 1e-9));
            assert!(m.w_at(a.0, a.1) > 0.0);
        }
        // The diagonals cross at the same point before and after the transform.
        let (p, a, c) = (m.apply(60.0, 50.0), dst[0], dst[2]);
        assert!(((c.0 - a.0) * (p.1 - a.1) - (c.1 - a.1) * (p.0 - a.0)).abs() < 1e-7);
        let back = Mat3::quad_to_quad(&dst, &src).unwrap();
        assert!(near(m.then(&back).apply(33.0, 44.0), (33.0, 44.0), 1e-8));
    }

    #[test]
    fn a_parallelogram_gives_an_affine_matrix() {
        let src = rect_quad(0.0, 0.0, 4.0, 2.0);
        let m = Mat3::quad_to_quad(&src, &[(1.0, 1.0), (9.0, 1.0), (10.0, 5.0), (2.0, 5.0)]).unwrap();
        assert!(m.is_affine());
        assert_eq!(m.apply(4.0, 2.0), (10.0, 5.0));
        let mirrored = Mat3::quad_to_quad(&src, &[(4.0, 0.0), (0.0, 0.0), (0.0, 2.0), (4.0, 2.0)]).unwrap();
        assert_eq!(mirrored.decompose().map(|p| (p.angle.abs(), p.scale_y)), Some((180.0, -1.0)));
    }

    #[test]
    fn corners_that_are_not_convex_give_an_error() {
        let src = rect_quad(0.0, 0.0, 10.0, 10.0);
        for bad in [
            [(0.0, 0.0), (10.0, 0.0), (3.0, 3.0), (0.0, 10.0)],
            [(0.0, 0.0), (10.0, 10.0), (10.0, 0.0), (0.0, 10.0)],
            [(0.0, 0.0), (5.0, 0.0), (10.0, 0.0), (0.0, 0.0)],
            [(0.0, 0.0), (f64::NAN, 0.0), (10.0, 10.0), (0.0, 10.0)],
            [(1.0, 1.0); 4],
        ] {
            assert!(Mat3::quad_to_quad(&src, &bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_jacobian_agrees_with_small_steps() {
        let m = Mat3::quad_to_quad(&rect_quad(0.0, 0.0, 100.0, 100.0), &[(10.0, 0.0), (80.0, 10.0), (100.0, 90.0), (0.0, 100.0)]).unwrap();
        let (h, j, p) = (1e-5, m.jacobian(30.0, 60.0), m.apply(30.0, 60.0));
        let (px, py) = (m.apply(30.0 + h, 60.0), m.apply(30.0, 60.0 + h));
        assert!(((px.0 - p.0) / h - j[0][0]).abs() < 1e-5 && ((py.0 - p.0) / h - j[0][1]).abs() < 1e-5);
        assert!(((px.1 - p.1) / h - j[1][0]).abs() < 1e-5 && ((py.1 - p.1) / h - j[1][1]).abs() < 1e-5);
        assert!((Mat3::scale(4.0, 9.0).mean_scale_at(0.0, 0.0) - 6.0).abs() < 1e-12);
    }

    #[test]
    fn a_polygon_is_cut_at_a_box() {
        let p = clip_box(&rect_quad(-10.0, -10.0, 5.0, 5.0), (0.0, 0.0, 20.0, 20.0));
        assert_eq!(signed_area(&p), 25.0);
        assert!(clip_box(&rect_quad(30.0, 30.0, 40.0, 40.0), (0.0, 0.0, 20.0, 20.0)).is_empty());
    }
}
