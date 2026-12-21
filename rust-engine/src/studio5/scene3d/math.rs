//! Vectors, matrices, quaternions and boxes in 32-bit floating point.
//!
//! The coordinate system is right-handed with Y up, as in glTF. Matrices are column-major.

use std::ops::{Add, AddAssign, Div, Mul, MulAssign, Neg, Sub, SubAssign};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f32; 2]", into = "[f32; 2]")]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f32; 3]", into = "[f32; 3]")]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f32; 4]", into = "[f32; 4]")]
pub struct Vec4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

pub const fn vec2(x: f32, y: f32) -> Vec2 {
    Vec2 { x, y }
}

pub const fn vec3(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3 { x, y, z }
}

pub const fn vec4(x: f32, y: f32, z: f32, w: f32) -> Vec4 {
    Vec4 { x, y, z, w }
}

macro_rules! vector_ops {
    ($t:ident, $($f:ident),+) => {
        impl Add for $t {
            type Output = $t;
            #[inline(always)]
            fn add(self, o: $t) -> $t { $t { $($f: self.$f + o.$f),+ } }
        }
        impl Sub for $t {
            type Output = $t;
            #[inline(always)]
            fn sub(self, o: $t) -> $t { $t { $($f: self.$f - o.$f),+ } }
        }
        impl Mul for $t {
            type Output = $t;
            #[inline(always)]
            fn mul(self, o: $t) -> $t { $t { $($f: self.$f * o.$f),+ } }
        }
        impl Mul<f32> for $t {
            type Output = $t;
            #[inline(always)]
            fn mul(self, s: f32) -> $t { $t { $($f: self.$f * s),+ } }
        }
        impl Div<f32> for $t {
            type Output = $t;
            #[inline(always)]
            fn div(self, s: f32) -> $t { let k = 1.0 / s; $t { $($f: self.$f * k),+ } }
        }
        impl Neg for $t {
            type Output = $t;
            #[inline(always)]
            fn neg(self) -> $t { $t { $($f: -self.$f),+ } }
        }
        impl AddAssign for $t {
            #[inline(always)]
            fn add_assign(&mut self, o: $t) { $(self.$f += o.$f;)+ }
        }
        impl SubAssign for $t {
            #[inline(always)]
            fn sub_assign(&mut self, o: $t) { $(self.$f -= o.$f;)+ }
        }
        impl MulAssign<f32> for $t {
            #[inline(always)]
            fn mul_assign(&mut self, s: f32) { $(self.$f *= s;)+ }
        }
        impl MulAssign for $t {
            #[inline(always)]
            fn mul_assign(&mut self, o: $t) { $(self.$f *= o.$f;)+ }
        }
        impl $t {
            pub const ZERO: $t = $t { $($f: 0.0),+ };
            pub const ONE: $t = $t { $($f: 1.0),+ };

            #[inline(always)]
            pub fn dot(self, o: $t) -> f32 { 0.0 $(+ self.$f * o.$f)+ }
            #[inline(always)]
            pub fn length_squared(self) -> f32 { self.dot(self) }
            #[inline(always)]
            pub fn length(self) -> f32 { self.dot(self).sqrt() }
            pub fn is_finite(self) -> bool { true $(&& self.$f.is_finite())+ }
            #[inline(always)]
            pub fn lerp(self, o: $t, t: f32) -> $t { $t { $($f: self.$f + (o.$f - self.$f) * t),+ } }
            #[inline(always)]
            pub fn min(self, o: $t) -> $t { $t { $($f: if self.$f < o.$f { self.$f } else { o.$f }),+ } }
            #[inline(always)]
            pub fn max(self, o: $t) -> $t { $t { $($f: if self.$f > o.$f { self.$f } else { o.$f }),+ } }
        }
    };
}

vector_ops!(Vec2, x, y);
vector_ops!(Vec3, x, y, z);
vector_ops!(Vec4, x, y, z, w);

impl From<[f32; 2]> for Vec2 {
    fn from(a: [f32; 2]) -> Self {
        vec2(a[0], a[1])
    }
}
impl From<Vec2> for [f32; 2] {
    fn from(v: Vec2) -> Self {
        [v.x, v.y]
    }
}
impl From<[f32; 3]> for Vec3 {
    #[inline(always)]
    fn from(a: [f32; 3]) -> Self {
        vec3(a[0], a[1], a[2])
    }
}
impl From<Vec3> for [f32; 3] {
    #[inline(always)]
    fn from(v: Vec3) -> Self {
        [v.x, v.y, v.z]
    }
}
impl From<[f32; 4]> for Vec4 {
    fn from(a: [f32; 4]) -> Self {
        vec4(a[0], a[1], a[2], a[3])
    }
}
impl From<Vec4> for [f32; 4] {
    fn from(v: Vec4) -> Self {
        [v.x, v.y, v.z, v.w]
    }
}

impl Vec2 {
    /// The z component of the 3D cross product.
    #[inline(always)]
    pub fn cross(self, o: Vec2) -> f32 {
        self.x * o.y - self.y * o.x
    }

    pub fn normalized(self) -> Vec2 {
        let l = self.length();
        if l > 1e-20 { self / l } else { Vec2::ZERO }
    }
}

impl Vec3 {
    pub const X: Vec3 = vec3(1.0, 0.0, 0.0);
    pub const Y: Vec3 = vec3(0.0, 1.0, 0.0);
    pub const Z: Vec3 = vec3(0.0, 0.0, 1.0);

    #[inline(always)]
    pub fn splat(v: f32) -> Vec3 {
        vec3(v, v, v)
    }

    #[inline(always)]
    pub fn cross(self, o: Vec3) -> Vec3 {
        vec3(self.y * o.z - self.z * o.y, self.z * o.x - self.x * o.z, self.x * o.y - self.y * o.x)
    }

    /// The unit vector, or zero for a vector that is too short to have a direction.
    #[inline(always)]
    pub fn normalized(self) -> Vec3 {
        let l2 = self.length_squared();
        if l2 > 1e-30 && l2 < f32::INFINITY {
            self * (1.0 / l2.sqrt())
        } else {
            self.normalized_far()
        }
    }

    /// The unit vector for components whose square is outside the range of `f32`.
    #[cold]
    fn normalized_far(self) -> Vec3 {
        let m = self.max_abs();
        if !(m > 0.0 && m.is_finite()) {
            return Vec3::ZERO;
        }
        let v = vec3(self.x / m, self.y / m, self.z / m);
        let l = v.length();
        vec3(v.x / l, v.y / l, v.z / l)
    }

    pub fn normalized_or(self, fallback: Vec3) -> Vec3 {
        let n = self.normalized();
        if n == Vec3::ZERO || !n.is_finite() { fallback } else { n }
    }

    #[inline(always)]
    pub fn max_component(self) -> f32 {
        self.x.max(self.y).max(self.z)
    }

    #[inline(always)]
    pub fn min_component(self) -> f32 {
        self.x.min(self.y).min(self.z)
    }

    pub fn max_abs(self) -> f32 {
        self.x.abs().max(self.y.abs()).max(self.z.abs())
    }

    /// Reflects the direction `self` at a plane with the unit normal `n`. Both the input and
    /// the result point away from the surface.
    #[inline(always)]
    pub fn reflect(self, n: Vec3) -> Vec3 {
        n * (2.0 * self.dot(n)) - self
    }

    /// Two unit vectors that form a right-handed basis with the unit vector `self`
    /// (Duff et al. 2017, "Building an Orthonormal Basis, Revisited").
    #[inline(always)]
    pub fn basis(self) -> (Vec3, Vec3) {
        let sign = if self.z >= 0.0 { 1.0f32 } else { -1.0 };
        let a = -1.0 / (sign + self.z);
        let b = self.x * self.y * a;
        (
            vec3(1.0 + sign * self.x * self.x * a, sign * b, -sign * self.x),
            vec3(b, sign + self.y * self.y * a, -self.y),
        )
    }

    #[inline(always)]
    pub fn extend(self, w: f32) -> Vec4 {
        vec4(self.x, self.y, self.z, w)
    }

    #[inline(always)]
    pub fn axis(self, i: usize) -> f32 {
        match i {
            0 => self.x,
            1 => self.y,
            _ => self.z,
        }
    }

    pub fn clamp(self, lo: f32, hi: f32) -> Vec3 {
        vec3(self.x.clamp(lo, hi), self.y.clamp(lo, hi), self.z.clamp(lo, hi))
    }

    #[inline(always)]
    pub fn luminance(self) -> f32 {
        0.2126 * self.x + 0.7152 * self.y + 0.0722 * self.z
    }

    pub fn average(self) -> f32 {
        (self.x + self.y + self.z) / 3.0
    }
}

impl Vec4 {
    #[inline(always)]
    pub fn xyz(self) -> Vec3 {
        vec3(self.x, self.y, self.z)
    }
}

/// A rotation. `w` is the real part.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f32; 4]", into = "[f32; 4]")]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Default for Quat {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl From<[f32; 4]> for Quat {
    fn from(a: [f32; 4]) -> Self {
        Quat { x: a[0], y: a[1], z: a[2], w: a[3] }
    }
}
impl From<Quat> for [f32; 4] {
    fn from(q: Quat) -> Self {
        [q.x, q.y, q.z, q.w]
    }
}

impl Quat {
    pub const IDENTITY: Quat = Quat { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };

    pub fn from_axis_angle(axis: Vec3, radians: f32) -> Quat {
        let a = axis.normalized();
        let (s, c) = (radians * 0.5).sin_cos();
        Quat { x: a.x * s, y: a.y * s, z: a.z * s, w: c }
    }

    /// Rotations about X, then Y, then Z, in degrees.
    pub fn from_euler_deg(e: Vec3) -> Quat {
        let x = Quat::from_axis_angle(Vec3::X, e.x.to_radians());
        let y = Quat::from_axis_angle(Vec3::Y, e.y.to_radians());
        let z = Quat::from_axis_angle(Vec3::Z, e.z.to_radians());
        z.mul(y).mul(x)
    }

    /// The inverse of [`Quat::from_euler_deg`].
    pub fn to_euler_deg(self) -> Vec3 {
        let m = Mat3::from_quat(self);
        // m = Rz * Ry * Rx, so m[row 2][col 0] = -sin(y).
        let sy = (-m.cols[0].z).clamp(-1.0, 1.0);
        let y = sy.asin();
        let (x, z) = if sy.abs() < 0.999_999 {
            (m.cols[1].z.atan2(m.cols[2].z), m.cols[0].y.atan2(m.cols[0].x))
        } else {
            // The X and Z axes are parallel. Put the complete rotation on X.
            ((-m.cols[2].y).atan2(m.cols[1].y), 0.0)
        };
        vec3(x.to_degrees(), y.to_degrees(), z.to_degrees())
    }

    /// The rotation `other`, then the rotation `self`.
    pub fn mul(self, o: Quat) -> Quat {
        Quat {
            w: self.w * o.w - self.x * o.x - self.y * o.y - self.z * o.z,
            x: self.w * o.x + self.x * o.w + self.y * o.z - self.z * o.y,
            y: self.w * o.y - self.x * o.z + self.y * o.w + self.z * o.x,
            z: self.w * o.z + self.x * o.y - self.y * o.x + self.z * o.w,
        }
    }

    pub fn conjugate(self) -> Quat {
        Quat { x: -self.x, y: -self.y, z: -self.z, w: self.w }
    }

    pub fn normalized(self) -> Quat {
        let l = (self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w).sqrt();
        if l > 1e-12 && l.is_finite() {
            Quat { x: self.x / l, y: self.y / l, z: self.z / l, w: self.w / l }
        } else {
            Quat::IDENTITY
        }
    }

    pub fn rotate(self, v: Vec3) -> Vec3 {
        let q = vec3(self.x, self.y, self.z);
        let t = q.cross(v) * 2.0;
        v + t * self.w + q.cross(t)
    }

    /// The rotation of a matrix with orthogonal unit columns.
    pub fn from_mat3(m: &Mat3) -> Quat {
        let (a, b, c) = (m.cols[0], m.cols[1], m.cols[2]);
        let trace = a.x + b.y + c.z;
        let q = if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            Quat { w: 0.25 * s, x: (b.z - c.y) / s, y: (c.x - a.z) / s, z: (a.y - b.x) / s }
        } else if a.x > b.y && a.x > c.z {
            let s = (1.0 + a.x - b.y - c.z).max(1e-12).sqrt() * 2.0;
            Quat { w: (b.z - c.y) / s, x: 0.25 * s, y: (b.x + a.y) / s, z: (c.x + a.z) / s }
        } else if b.y > c.z {
            let s = (1.0 + b.y - a.x - c.z).max(1e-12).sqrt() * 2.0;
            Quat { w: (c.x - a.z) / s, x: (b.x + a.y) / s, y: 0.25 * s, z: (c.y + b.z) / s }
        } else {
            let s = (1.0 + c.z - a.x - b.y).max(1e-12).sqrt() * 2.0;
            Quat { w: (a.y - b.x) / s, x: (c.x + a.z) / s, y: (c.y + b.z) / s, z: 0.25 * s }
        };
        q.normalized()
    }
}

/// A 3 x 3 matrix in columns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat3 {
    pub cols: [Vec3; 3],
}

impl Mat3 {
    pub const IDENTITY: Mat3 = Mat3 { cols: [Vec3::X, Vec3::Y, Vec3::Z] };

    #[inline(always)]
    pub fn mul_vec(&self, v: Vec3) -> Vec3 {
        self.cols[0] * v.x + self.cols[1] * v.y + self.cols[2] * v.z
    }

    pub fn determinant(&self) -> f32 {
        self.cols[0].dot(self.cols[1].cross(self.cols[2]))
    }

    pub fn from_quat(q: Quat) -> Mat3 {
        let Quat { x, y, z, w } = q.normalized();
        Mat3 {
            cols: [
                vec3(1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + w * z), 2.0 * (x * z - w * y)),
                vec3(2.0 * (x * y - w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + w * x)),
                vec3(2.0 * (x * z + w * y), 2.0 * (y * z - w * x), 1.0 - 2.0 * (x * x + y * y)),
            ],
        }
    }
}

/// A 4 x 4 matrix in columns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4 {
    pub cols: [Vec4; 4],
}

impl Default for Mat4 {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Mat4 {
    pub const IDENTITY: Mat4 = Mat4 {
        cols: [vec4(1.0, 0.0, 0.0, 0.0), vec4(0.0, 1.0, 0.0, 0.0), vec4(0.0, 0.0, 1.0, 0.0), vec4(0.0, 0.0, 0.0, 1.0)],
    };

    pub fn from_array(a: [f32; 16]) -> Mat4 {
        let c = |i: usize| vec4(a[i], a[i + 1], a[i + 2], a[i + 3]);
        Mat4 { cols: [c(0), c(4), c(8), c(12)] }
    }

    pub fn to_array(&self) -> [f32; 16] {
        let mut out = [0.0; 16];
        for (i, c) in self.cols.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&<[f32; 4]>::from(*c));
        }
        out
    }

    pub fn translation(t: Vec3) -> Mat4 {
        let mut m = Mat4::IDENTITY;
        m.cols[3] = t.extend(1.0);
        m
    }

    pub fn trs(t: Vec3, r: Quat, s: Vec3) -> Mat4 {
        let m = Mat3::from_quat(r);
        Mat4 {
            cols: [
                (m.cols[0] * s.x).extend(0.0),
                (m.cols[1] * s.y).extend(0.0),
                (m.cols[2] * s.z).extend(0.0),
                t.extend(1.0),
            ],
        }
    }

    /// Splits an affine matrix into translation, rotation and scale. A mirrored matrix gets a
    /// negative X scale. Shear is lost, because these three values cannot express it.
    pub fn decompose(&self) -> (Vec3, Quat, Vec3) {
        let (a, b, c) = (self.cols[0].xyz(), self.cols[1].xyz(), self.cols[2].xyz());
        let mut s = vec3(a.length(), b.length(), c.length());
        if a.dot(b.cross(c)) < 0.0 {
            s.x = -s.x;
        }
        let unit = |v: Vec3, l: f32, f: Vec3| if l.abs() > 1e-20 { v / l } else { f };
        let mut m = Mat3 { cols: [unit(a, s.x, Vec3::X), unit(b, s.y, Vec3::Y), unit(c, s.z, Vec3::Z)] };
        // Make the axes orthogonal, so that shear does not disturb the rotation.
        m.cols[0] = m.cols[0].normalized_or(Vec3::X);
        m.cols[1] = (m.cols[1] - m.cols[0] * m.cols[0].dot(m.cols[1])).normalized_or(m.cols[0].basis().0);
        m.cols[2] = m.cols[0].cross(m.cols[1]);
        (self.cols[3].xyz(), Quat::from_mat3(&m), s)
    }

    #[inline(always)]
    pub fn mul_vec4(&self, v: Vec4) -> Vec4 {
        self.cols[0] * v.x + self.cols[1] * v.y + self.cols[2] * v.z + self.cols[3] * v.w
    }

    pub fn mul(&self, o: &Mat4) -> Mat4 {
        Mat4 { cols: [self.mul_vec4(o.cols[0]), self.mul_vec4(o.cols[1]), self.mul_vec4(o.cols[2]), self.mul_vec4(o.cols[3])] }
    }

    /// Transforms a point with an affine matrix.
    #[inline(always)]
    pub fn point(&self, p: Vec3) -> Vec3 {
        (self.cols[0] * p.x + self.cols[1] * p.y + self.cols[2] * p.z + self.cols[3]).xyz()
    }

    /// Transforms a direction with an affine matrix.
    #[inline(always)]
    pub fn vector(&self, v: Vec3) -> Vec3 {
        (self.cols[0] * v.x + self.cols[1] * v.y + self.cols[2] * v.z).xyz()
    }

    pub fn upper3(&self) -> Mat3 {
        Mat3 { cols: [self.cols[0].xyz(), self.cols[1].xyz(), self.cols[2].xyz()] }
    }

    /// The matrix for normals. It uses the cofactors, so a scale of zero on one axis is valid.
    pub fn normal_matrix(&self) -> Mat3 {
        let m = self.upper3();
        let s = if m.determinant() < 0.0 { -1.0 } else { 1.0 };
        Mat3 {
            cols: [
                m.cols[1].cross(m.cols[2]) * s,
                m.cols[2].cross(m.cols[0]) * s,
                m.cols[0].cross(m.cols[1]) * s,
            ],
        }
    }

    pub fn inverse(&self) -> Option<Mat4> {
        // Computed in 64 bits, because scenes in millimeters have large translations.
        let a: Vec<f64> = self.to_array().iter().map(|v| *v as f64).collect();
        let mut inv = [0.0f64; 16];
        let m = |r: usize, c: usize| a[c * 4 + r];
        for r in 0..4 {
            for c in 0..4 {
                let rows: Vec<usize> = (0..4).filter(|&i| i != c).collect();
                let cols: Vec<usize> = (0..4).filter(|&i| i != r).collect();
                let e = |i: usize, j: usize| m(rows[i], cols[j]);
                let minor = e(0, 0) * (e(1, 1) * e(2, 2) - e(1, 2) * e(2, 1)) - e(0, 1) * (e(1, 0) * e(2, 2) - e(1, 2) * e(2, 0))
                    + e(0, 2) * (e(1, 0) * e(2, 1) - e(1, 1) * e(2, 0));
                inv[c * 4 + r] = if (r + c) % 2 == 0 { minor } else { -minor };
            }
        }
        let det: f64 = (0..4).map(|i| m(0, i) * inv[i]).sum();
        if det.abs() < 1e-300 || !det.is_finite() {
            return None;
        }
        let mut out = [0.0f32; 16];
        for (o, v) in out.iter_mut().zip(inv) {
            *o = (v / det) as f32;
        }
        out.iter().all(|v| v.is_finite()).then(|| Mat4::from_array(out))
    }

    /// A perspective projection with reversed depth: the near plane has the depth 1 and an
    /// infinite distance has the depth 0. This gives an even precision with `f32` depth.
    pub fn perspective_reversed(tan_half_fov_y: f32, aspect: f32, near: f32) -> Mat4 {
        let f = 1.0 / tan_half_fov_y;
        Mat4 {
            cols: [
                vec4(f / aspect, 0.0, 0.0, 0.0),
                vec4(0.0, f, 0.0, 0.0),
                vec4(0.0, 0.0, 0.0, -1.0),
                vec4(0.0, 0.0, near, 0.0),
            ],
        }
    }

    /// An orthographic projection with reversed depth: `near` gives 1 and `far` gives 0.
    pub fn orthographic_reversed(half_w: f32, half_h: f32, near: f32, far: f32) -> Mat4 {
        let d = 1.0 / (far - near);
        Mat4 {
            cols: [
                vec4(1.0 / half_w, 0.0, 0.0, 0.0),
                vec4(0.0, 1.0 / half_h, 0.0, 0.0),
                vec4(0.0, 0.0, d, 0.0),
                vec4(0.0, 0.0, far * d, 1.0),
            ],
        }
    }

    /// A view matrix from the camera axes. The camera looks along `-back`.
    pub fn view(eye: Vec3, right: Vec3, up: Vec3, back: Vec3) -> Mat4 {
        Mat4 {
            cols: [
                vec4(right.x, up.x, back.x, 0.0),
                vec4(right.y, up.y, back.y, 0.0),
                vec4(right.z, up.z, back.z, 0.0),
                vec4(-right.dot(eye), -up.dot(eye), -back.dot(eye), 1.0),
            ],
        }
    }
}

/// An axis-aligned box. An empty box has `min > max`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Default for Aabb {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl Aabb {
    pub const EMPTY: Aabb = Aabb { min: vec3(f32::INFINITY, f32::INFINITY, f32::INFINITY), max: vec3(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY) };

    pub fn from_points(points: impl IntoIterator<Item = Vec3>) -> Aabb {
        let mut b = Aabb::EMPTY;
        for p in points {
            b.grow(p);
        }
        b
    }

    #[inline(always)]
    pub fn grow(&mut self, p: Vec3) {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
    }

    #[inline(always)]
    pub fn union(&self, o: &Aabb) -> Aabb {
        Aabb { min: self.min.min(o.min), max: self.max.max(o.max) }
    }

    pub fn is_empty(&self) -> bool {
        !(self.min.x <= self.max.x && self.min.y <= self.max.y && self.min.z <= self.max.z)
    }

    pub fn center(&self) -> Vec3 {
        if self.is_empty() { Vec3::ZERO } else { (self.min + self.max) * 0.5 }
    }

    pub fn size(&self) -> Vec3 {
        if self.is_empty() { Vec3::ZERO } else { self.max - self.min }
    }

    /// Half of the diagonal.
    pub fn radius(&self) -> f32 {
        self.size().length() * 0.5
    }

    #[inline(always)]
    pub fn half_area(&self) -> f32 {
        let d = self.max - self.min;
        d.x * d.y + d.y * d.z + d.z * d.x
    }

    pub fn corners(&self) -> [Vec3; 8] {
        let (a, b) = (self.min, self.max);
        [
            a,
            vec3(b.x, a.y, a.z),
            vec3(a.x, b.y, a.z),
            vec3(b.x, b.y, a.z),
            vec3(a.x, a.y, b.z),
            vec3(b.x, a.y, b.z),
            vec3(a.x, b.y, b.z),
            b,
        ]
    }

    /// The box around the transformed box.
    pub fn transformed(&self, m: &Mat4) -> Aabb {
        if self.is_empty() {
            return Aabb::EMPTY;
        }
        Aabb::from_points(self.corners().into_iter().map(|c| m.point(c)))
    }
}

/// A half line. `t` counts in units of `dir`, which does not need the length 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub dir: Vec3,
}

impl Ray {
    #[inline(always)]
    pub fn at(&self, t: f32) -> Vec3 {
        self.origin + self.dir * t
    }
}

#[inline(always)]
pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = if e0 == e1 { if x < e0 { 0.0 } else { 1.0 } } else { ((x - e0) / (e1 - e0)).clamp(0.0, 1.0) };
    t * t * (3.0 - 2.0 * t)
}

#[inline(always)]
pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3, tol: f32) -> bool {
        (a - b).max_abs() <= tol
    }

    #[test]
    fn matrices_have_an_inverse_and_keep_points() {
        let m = Mat4::trs(vec3(3.0, -2.0, 5.0), Quat::from_euler_deg(vec3(20.0, -65.0, 110.0)), vec3(2.0, 0.5, 1.5));
        let inv = m.inverse().unwrap();
        let p = vec3(0.3, -1.2, 4.0);
        assert!(close(inv.point(m.point(p)), p, 1e-5));
        let id = m.mul(&inv);
        for (a, b) in id.to_array().iter().zip(Mat4::IDENTITY.to_array()) {
            assert!((a - b).abs() < 1e-5);
        }
        assert!(Mat4::trs(Vec3::ZERO, Quat::IDENTITY, vec3(1.0, 0.0, 1.0)).inverse().is_none());
        // Rotation by 90 degrees about Z turns X into Y.
        let r = Mat4::trs(Vec3::ZERO, Quat::from_axis_angle(Vec3::Z, std::f32::consts::FRAC_PI_2), Vec3::ONE);
        assert!(close(r.vector(Vec3::X), Vec3::Y, 1e-6));
    }

    #[test]
    fn matrices_split_into_translation_rotation_and_scale() {
        for (e, s) in [
            (vec3(20.0, -65.0, 110.0), vec3(2.0, 0.5, 1.5)),
            (vec3(-170.0, 30.0, 5.0), vec3(-1.0, 3.0, 0.25)),
            (vec3(0.0, 90.0, 45.0), vec3(1.0, 1.0, 1.0)),
        ] {
            let m = Mat4::trs(vec3(1.0, 2.0, 3.0), Quat::from_euler_deg(e), s);
            let (t, r, s2) = m.decompose();
            let m2 = Mat4::trs(t, r, s2);
            for (a, b) in m.to_array().iter().zip(m2.to_array()) {
                assert!((a - b).abs() < 1e-4, "{m:?} {m2:?}");
            }
            // The angles give the same rotation again.
            let q = Quat::from_euler_deg(r.to_euler_deg());
            assert!(close(q.rotate(vec3(1.0, 2.0, 3.0)), r.rotate(vec3(1.0, 2.0, 3.0)), 1e-4));
        }
    }

    #[test]
    fn normals_stay_perpendicular_after_uneven_scale_and_mirroring() {
        for s in [vec3(3.0, 0.2, 1.0), vec3(-1.0, 2.0, 1.0)] {
            let m = Mat4::trs(Vec3::ZERO, Quat::from_euler_deg(vec3(10.0, 20.0, 30.0)), s);
            let (a, b) = (vec3(1.0, 2.0, -0.5), vec3(0.0, 1.0, 1.0));
            let n = a.cross(b);
            let tn = m.normal_matrix().mul_vec(n);
            assert!(tn.normalized().dot(m.vector(a).normalized()).abs() < 1e-5);
            assert!(tn.normalized().dot(m.vector(b).normalized()).abs() < 1e-5);
            // The normal stays on the same side of the surface.
            assert!(tn.dot(m.vector(n)) > 0.0);
        }
    }

    #[test]
    fn projections_map_the_view_volume() {
        let p = Mat4::perspective_reversed(0.5, 2.0, 0.1);
        let c = p.mul_vec4(vec4(2.0, 1.0, -2.0, 1.0));
        assert!((c.x / c.w - 1.0).abs() < 1e-6 && (c.y / c.w - 1.0).abs() < 1e-6);
        let near = p.mul_vec4(vec4(0.0, 0.0, -0.1, 1.0));
        assert!((near.z / near.w - 1.0).abs() < 1e-6);
        let o = Mat4::orthographic_reversed(4.0, 2.0, 1.0, 11.0);
        let a = o.mul_vec4(vec4(4.0, -2.0, -1.0, 1.0));
        assert!(close(a.xyz(), vec3(1.0, -1.0, 1.0), 1e-6));
        assert!(o.mul_vec4(vec4(0.0, 0.0, -11.0, 1.0)).z.abs() < 1e-6);
    }

    #[test]
    fn a_basis_is_orthonormal_and_right_handed() {
        for n in [Vec3::X, Vec3::Y, Vec3::Z, -Vec3::Z, vec3(0.3, -0.8, -0.5).normalized(), vec3(-0.6, 0.1, 0.9).normalized()] {
            let (t, b) = n.basis();
            assert!(t.dot(b).abs() < 1e-6 && t.dot(n).abs() < 1e-6 && b.dot(n).abs() < 1e-6);
            assert!(close(t.cross(b), n, 1e-6));
        }
    }

    #[test]
    fn very_long_and_very_short_vectors_have_a_direction() {
        assert!(close(vec3(3e25, 4e25, 0.0).normalized(), vec3(0.6, 0.8, 0.0), 1e-6));
        assert!(close(vec3(0.0, 3e-30, 4e-30).normalized(), vec3(0.0, 0.6, 0.8), 1e-6));
        assert_eq!(Vec3::ZERO.normalized(), Vec3::ZERO);
        assert_eq!(vec3(f32::NAN, 0.0, 0.0).normalized_or(Vec3::Y), Vec3::Y);
        assert_eq!(vec3(f32::INFINITY, 0.0, 0.0).normalized_or(Vec3::Y), Vec3::Y);
    }
}
