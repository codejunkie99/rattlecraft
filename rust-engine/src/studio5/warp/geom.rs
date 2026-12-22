//! Points, rectangles and projective matrices for the warps.
//!
//! All positions are in document pixels. A pixel covers one unit square, so the center of
//! the pixel (0, 0) is the position (0.5, 0.5) and an image of `w` pixels covers `0..w`.

use std::ops::{Add, AddAssign, Mul, Neg, Sub};

use serde_json::Value;

/// A point or a vector. The puppet warp also uses it as a complex number.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V2 {
    pub x: f64,
    pub y: f64,
}

pub const fn v2(x: f64, y: f64) -> V2 {
    V2 { x, y }
}

impl Add for V2 {
    type Output = V2;
    fn add(self, o: V2) -> V2 {
        v2(self.x + o.x, self.y + o.y)
    }
}

impl AddAssign for V2 {
    fn add_assign(&mut self, o: V2) {
        *self = *self + o;
    }
}

impl Sub for V2 {
    type Output = V2;
    fn sub(self, o: V2) -> V2 {
        v2(self.x - o.x, self.y - o.y)
    }
}

impl Mul<f64> for V2 {
    type Output = V2;
    fn mul(self, k: f64) -> V2 {
        v2(self.x * k, self.y * k)
    }
}

impl Neg for V2 {
    type Output = V2;
    fn neg(self) -> V2 {
        v2(-self.x, -self.y)
    }
}

impl V2 {
    pub fn dot(self, o: V2) -> f64 {
        self.x * o.x + self.y * o.y
    }

    /// The z component of the cross product. It is positive when `o` is clockwise from
    /// `self` on the screen, because y points down.
    pub fn cross(self, o: V2) -> f64 {
        self.x * o.y - self.y * o.x
    }

    pub fn len(self) -> f64 {
        self.x.hypot(self.y)
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }

    pub fn lerp(self, o: V2, t: f64) -> V2 {
        self + (o - self) * t
    }

    /// The product of two complex numbers: rotation and scale of `self` by `o`.
    pub fn cmul(self, o: V2) -> V2 {
        v2(self.x * o.x - self.y * o.y, self.x * o.y + self.y * o.x)
    }

    pub fn conj(self) -> V2 {
        v2(self.x, -self.y)
    }

    /// The unit complex number for an angle in radians. A positive angle is clockwise on
    /// the screen.
    pub fn polar(angle: f64) -> V2 {
        v2(angle.cos(), angle.sin())
    }

    /// The vector with the length 1, or `fallback` for a vector without a direction.
    pub fn normalized_or(self, fallback: V2) -> V2 {
        let l = self.len();
        if l > 1e-300 && l.is_finite() { self * (1.0 / l) } else { fallback }
    }
}

/// A rectangle of whole pixels in the document. The right and bottom sides are exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl IRect {
    pub const EMPTY: IRect = IRect { x0: 0, y0: 0, x1: 0, y1: 0 };

    pub fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    /// The rectangle of an image at an offset. A file can contain any offset, so the
    /// addition saturates.
    pub fn from_size(x: i32, y: i32, w: u32, h: u32) -> Self {
        let far = |a: i32, n: u32| a.saturating_add(n.min(i32::MAX as u32) as i32);
        Self { x0: x, y0: y, x1: far(x, w), y1: far(y, h) }
    }

    pub fn w(&self) -> u32 {
        (self.x1 as i64 - self.x0 as i64).clamp(0, u32::MAX as i64) as u32
    }

    pub fn h(&self) -> u32 {
        (self.y1 as i64 - self.y0 as i64).clamp(0, u32::MAX as i64) as u32
    }

    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub fn area(&self) -> u64 {
        self.w() as u64 * self.h() as u64
    }

    /// The smallest rectangle around both. An empty rectangle has no effect.
    pub fn union(&self, o: &IRect) -> IRect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        IRect::new(self.x0.min(o.x0), self.y0.min(o.y0), self.x1.max(o.x1), self.y1.max(o.y1))
    }

    pub fn intersect(&self, o: &IRect) -> IRect {
        let r = IRect::new(self.x0.max(o.x0), self.y0.max(o.y0), self.x1.min(o.x1), self.y1.min(o.y1));
        if r.is_empty() { IRect::EMPTY } else { r }
    }

    /// Moves all sides out by `n` pixels.
    pub fn expand(&self, n: i32) -> IRect {
        if self.is_empty() {
            return *self;
        }
        IRect::new(self.x0.saturating_sub(n), self.y0.saturating_sub(n), self.x1.saturating_add(n), self.y1.saturating_add(n))
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }

    pub fn contains_rect(&self, o: &IRect) -> bool {
        o.is_empty() || (o.x0 >= self.x0 && o.y0 >= self.y0 && o.x1 <= self.x1 && o.y1 <= self.y1)
    }

    /// The corners in the order top left, top right, bottom right, bottom left.
    pub fn corners(&self) -> [V2; 4] {
        let (x0, y0, x1, y1) = (self.x0 as f64, self.y0 as f64, self.x1 as f64, self.y1 as f64);
        [v2(x0, y0), v2(x1, y0), v2(x1, y1), v2(x0, y1)]
    }

    /// The smallest pixel rectangle around points. Points that are not finite are ignored.
    pub fn around(points: impl IntoIterator<Item = V2>) -> IRect {
        let mut b: Option<(V2, V2)> = None;
        for p in points {
            if !p.is_finite() {
                continue;
            }
            b = Some(match b {
                None => (p, p),
                Some((lo, hi)) => (v2(lo.x.min(p.x), lo.y.min(p.y)), v2(hi.x.max(p.x), hi.y.max(p.y))),
            });
        }
        match b {
            // The conversion from f64 to i32 saturates.
            Some((lo, hi)) => IRect::new(lo.x.floor() as i32, lo.y.floor() as i32, hi.x.ceil() as i32, hi.y.ceil() as i32),
            None => IRect::EMPTY,
        }
    }
}

/// A 3 x 3 matrix in row-major order for projective maps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat3(pub [f64; 9]);

impl Mat3 {
    pub const IDENTITY: Mat3 = Mat3([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);

    pub fn mul(&self, o: &Mat3) -> Mat3 {
        let (a, b) = (&self.0, &o.0);
        let mut m = [0.0; 9];
        for r in 0..3 {
            for c in 0..3 {
                m[r * 3 + c] = a[r * 3] * b[c] + a[r * 3 + 1] * b[3 + c] + a[r * 3 + 2] * b[6 + c];
            }
        }
        Mat3(m)
    }

    /// The homogeneous result `(x, y, w)` for the point `p`.
    pub fn apply_h(&self, p: V2) -> (f64, f64, f64) {
        let m = &self.0;
        (m[0] * p.x + m[1] * p.y + m[2], m[3] * p.x + m[4] * p.y + m[5], m[6] * p.x + m[7] * p.y + m[8])
    }

    /// Maps a point. The result is not finite for a point on the horizon.
    pub fn apply(&self, p: V2) -> V2 {
        let (x, y, w) = self.apply_h(p);
        v2(x / w, y / w)
    }

    pub fn det(&self) -> f64 {
        let m = &self.0;
        m[0] * (m[4] * m[8] - m[5] * m[7]) - m[1] * (m[3] * m[8] - m[5] * m[6]) + m[2] * (m[3] * m[7] - m[4] * m[6])
    }

    /// The inverse, or `None` for a matrix without a usable inverse.
    pub fn inverse(&self) -> Option<Mat3> {
        let m = &self.0;
        let d = self.det();
        let size = m.iter().fold(0.0f64, |a, v| a.max(v.abs()));
        if !d.is_finite() || d.abs() <= 1e-14 * size * size * size {
            return None;
        }
        let k = 1.0 / d;
        Some(Mat3([
            (m[4] * m[8] - m[5] * m[7]) * k,
            (m[2] * m[7] - m[1] * m[8]) * k,
            (m[1] * m[5] - m[2] * m[4]) * k,
            (m[5] * m[6] - m[3] * m[8]) * k,
            (m[0] * m[8] - m[2] * m[6]) * k,
            (m[2] * m[3] - m[0] * m[5]) * k,
            (m[3] * m[7] - m[4] * m[6]) * k,
            (m[1] * m[6] - m[0] * m[7]) * k,
            (m[0] * m[4] - m[1] * m[3]) * k,
        ]))
    }
}

/// Reads a point `[x, y]` from JSON. `what` names the value in the error message.
pub fn point_from_json(v: &Value, what: &str) -> Result<V2, String> {
    let a = v.as_array().filter(|a| a.len() >= 2).ok_or_else(|| format!("{what} must be a point [x, y]"))?;
    let c = |i: usize| a[i].as_f64().ok_or_else(|| format!("{what} must contain numbers"));
    checked_point(v2(c(0)?, c(1)?), what)
}

/// The largest distance of a control point from the document origin, in pixels. It keeps
/// all later calculations inside the range of the number types.
pub const MAX_COORD: f64 = 1_000_000.0;

pub fn checked_point(p: V2, what: &str) -> Result<V2, String> {
    if p.is_finite() && p.x.abs() <= MAX_COORD && p.y.abs() <= MAX_COORD {
        Ok(p)
    } else {
        Err(format!("{what} is outside the range of -{MAX_COORD} to {MAX_COORD} pixels"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rectangles_combine_and_saturate() {
        let a = IRect::new(0, 0, 10, 5);
        let b = IRect::new(5, 2, 20, 9);
        assert_eq!(a.union(&b), IRect::new(0, 0, 20, 9));
        assert_eq!(a.intersect(&b), IRect::new(5, 2, 10, 5));
        assert_eq!(a.union(&IRect::EMPTY), a);
        assert!(a.intersect(&IRect::new(50, 50, 60, 60)).is_empty());
        let far = IRect::from_size(i32::MAX - 3, i32::MIN, 100, 100);
        assert_eq!((far.w(), far.h()), (3, 100));
        assert_eq!(IRect::new(i32::MIN, 0, i32::MAX, 1).expand(5).w(), u32::MAX);
        assert_eq!(IRect::around([v2(f64::NAN, 0.0)]), IRect::EMPTY);
        assert_eq!(IRect::around([v2(1.5, -2.5), v2(3.0, 4.2)]), IRect::new(1, -3, 3, 5));
    }

    #[test]
    fn the_inverse_matrix_reverses_a_projective_map() {
        let m = Mat3([1.2, 0.3, 40.0, -0.1, 0.9, 12.0, 0.0004, -0.0002, 1.0]);
        let inv = m.inverse().unwrap();
        for p in [v2(0.0, 0.0), v2(300.0, 20.0), v2(-50.0, 777.0)] {
            assert!((inv.apply(m.apply(p)) - p).len() < 1e-9);
        }
        assert!(Mat3([1.0, 2.0, 3.0, 2.0, 4.0, 6.0, 0.0, 0.0, 1.0]).inverse().is_none());
        assert!(Mat3([f64::NAN; 9]).inverse().is_none());
    }

    #[test]
    fn points_from_json_must_be_finite_and_near_the_document() {
        assert_eq!(point_from_json(&json!([1.5, 2]), "`p`"), Ok(v2(1.5, 2.0)));
        for bad in [json!([1]), json!("1,2"), json!([1, "2"]), json!([1e9, 0]), json!(null)] {
            assert!(point_from_json(&bad, "`p`").is_err(), "{bad}");
        }
    }
}
