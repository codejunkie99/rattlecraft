//! Geometry of smart objects: four corner points, the projective map between the source
//! rectangle and the document, and the warp mesh.
//!
//! All coordinates are continuous: the pixel with the index `i` covers the range `i..i + 1`.

use std::sync::Arc;

pub type Point = [f64; 2];

/// Corner points in document coordinates, in the order of the source corners: top left, top
/// right, bottom right, bottom left. Four points describe scale, rotation, skew, flips and
/// perspective.
pub type Quad = [Point; 4];

/// Largest absolute value of a corner coordinate.
pub const MAX_COORD: f64 = 1.0e6;
/// Largest number of patches of a warp mesh on one axis.
pub const MAX_PATCHES: usize = 64;
/// Smallest cross product of the two sides at a corner, in square pixels.
const MIN_CORNER: f64 = 1.0e-6;

/// A rectangle with whole pixels in document coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl PixelRect {
    pub fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    pub fn right(&self) -> i64 {
        self.x as i64 + self.w as i64
    }

    pub fn bottom(&self) -> i64 {
        self.y as i64 + self.h as i64
    }

    pub fn area(&self) -> u64 {
        self.w as u64 * self.h as u64
    }

    fn from_edges(x0: i64, y0: i64, x1: i64, y1: i64) -> Self {
        let lim = |v: i64| v.clamp(i32::MIN as i64 / 2, i32::MAX as i64 / 2);
        let (x0, y0, x1, y1) = (lim(x0), lim(y0), lim(x1), lim(y1));
        Self { x: x0 as i32, y: y0 as i32, w: (x1 - x0).max(0) as u32, h: (y1 - y0).max(0) as u32 }
    }

    pub fn intersect(&self, o: &PixelRect) -> PixelRect {
        let (x0, y0) = (self.x.max(o.x) as i64, self.y.max(o.y) as i64);
        Self::from_edges(x0, y0, self.right().min(o.right()).max(x0), self.bottom().min(o.bottom()).max(y0))
    }

    pub fn union(&self, o: &PixelRect) -> PixelRect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        Self::from_edges(
            self.x.min(o.x) as i64,
            self.y.min(o.y) as i64,
            self.right().max(o.right()),
            self.bottom().max(o.bottom()),
        )
    }

    /// Moves the edges outward: left, top, right, bottom.
    pub fn grow(&self, by: [u32; 4]) -> PixelRect {
        Self::from_edges(
            self.x as i64 - by[0] as i64,
            self.y as i64 - by[1] as i64,
            self.right() + by[2] as i64,
            self.bottom() + by[3] as i64,
        )
    }
}

/// The smallest pixel rectangle around the points. Rounding noise of 1/1000 pixel does not
/// add a row or a column.
pub fn pixel_bounds(points: impl IntoIterator<Item = Point>) -> Option<PixelRect> {
    const NOISE: f64 = 1.0e-3;
    let mut b: Option<[f64; 4]> = None;
    for [x, y] in points {
        if !x.is_finite() || !y.is_finite() {
            continue;
        }
        b = Some(match b {
            None => [x, y, x, y],
            Some(b) => [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)],
        });
    }
    let b = b?;
    let lim = |v: f64| v.clamp(-2.0 * MAX_COORD, 2.0 * MAX_COORD) as i64;
    let (x0, y0) = (lim((b[0] + NOISE).floor()), lim((b[1] + NOISE).floor()));
    let (x1, y1) = (lim((b[2] - NOISE).ceil()), lim((b[3] - NOISE).ceil()));
    Some(PixelRect::from_edges(x0, y0, x1.max(x0 + 1), y1.max(y0 + 1)))
}

pub fn rect_quad(x: f64, y: f64, w: f64, h: f64) -> Quad {
    [[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
}

pub fn translate_quad(q: &Quad, dx: f64, dy: f64) -> Quad {
    q.map(|[x, y]| [x + dx, y + dy])
}

/// Accepts only a convex shape with an area. Other shapes have no projective map.
pub fn check_quad(q: &Quad) -> Result<(), String> {
    if q.iter().flatten().any(|c| !c.is_finite() || c.abs() > MAX_COORD) {
        return Err(format!("Each corner coordinate must be a number between -{MAX_COORD} and {MAX_COORD}"));
    }
    let turn = |i: usize| {
        let (a, b, c) = (q[i], q[(i + 1) % 4], q[(i + 2) % 4]);
        (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0])
    };
    let t = [turn(0), turn(1), turn(2), turn(3)];
    if t.iter().all(|v| *v > MIN_CORNER) || t.iter().all(|v| *v < -MIN_CORNER) {
        Ok(())
    } else {
        Err("The four corner points must form a convex shape with an area".into())
    }
}

/// The transform of a quad in terms that a user reads: center, scale, rotation, skew.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub center: Point,
    /// Factors: 1.0 is 100 %. A mirrored object has a negative vertical scale.
    pub scale_x: f64,
    pub scale_y: f64,
    /// Clockwise rotation of the top edge in degrees, from -180 to 180.
    pub rotation_deg: f64,
    /// Horizontal skew in degrees.
    pub skew_deg: f64,
    pub perspective: bool,
}

/// Describes the quad of a source with the size `w` x `h`. For a quad with perspective the
/// values describe the map at the center.
pub fn placement(q: &Quad, w: f64, h: f64) -> Placement {
    let center = quad_center(q);
    let hom = Homography::from_rect(w, h, q);
    let perspective = hom.is_some_and(|m| !m.is_affine(w, h));
    let j = match hom {
        Some(m) if perspective => {
            let c = m.inverse().and_then(|i| i.apply(center[0], center[1])).unwrap_or([w / 2.0, h / 2.0]);
            m.jacobian(c[0], c[1]).unwrap_or([1.0, 0.0, 0.0, 1.0])
        }
        _ => [(q[1][0] - q[0][0]) / w, (q[3][0] - q[0][0]) / h, (q[1][1] - q[0][1]) / w, (q[3][1] - q[0][1]) / h],
    };
    let scale_x = j[0].hypot(j[2]);
    let (c, s) = if scale_x > 0.0 { (j[0] / scale_x, j[2] / scale_x) } else { (1.0, 0.0) };
    // Rotate the vertical axis back, then split it into scale and skew.
    let (ax, ay) = (j[1] * c + j[3] * s, j[3] * c - j[1] * s);
    Placement {
        center,
        scale_x,
        scale_y: ay,
        rotation_deg: s.atan2(c).to_degrees(),
        skew_deg: if ay == 0.0 { 0.0 } else { (ax / ay).atan().to_degrees() },
        perspective,
    }
}

/// The center of the object: the crossing point of the diagonals, which is also the image of
/// the source center under perspective.
pub fn quad_center(q: &Quad) -> Point {
    let (a, b, c, d) = (q[0], q[1], q[2], q[3]);
    let (r, s) = ([c[0] - a[0], c[1] - a[1]], [d[0] - b[0], d[1] - b[1]]);
    let det = r[0] * s[1] - r[1] * s[0];
    if det.abs() < 1.0e-12 {
        return [(a[0] + b[0] + c[0] + d[0]) / 4.0, (a[1] + b[1] + c[1] + d[1]) / 4.0];
    }
    let t = ((b[0] - a[0]) * s[1] - (b[1] - a[1]) * s[0]) / det;
    [a[0] + r[0] * t, a[1] + r[1] * t]
}

/// Builds a quad from the parts of an affine transform around `center`.
pub fn affine_quad(w: f64, h: f64, p: &Placement) -> Quad {
    let (sin, cos) = p.rotation_deg.to_radians().sin_cos();
    let skew = p.skew_deg.to_radians().tan();
    rect_quad(-w / 2.0, -h / 2.0, w, h).map(|[x, y]| {
        let (sx, sy) = (x * p.scale_x, y * p.scale_y);
        let x = sx + sy * skew;
        [p.center[0] + x * cos - sy * sin, p.center[1] + x * sin + sy * cos]
    })
}

/// A projective map of the plane as a 3 x 3 matrix, row by row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Homography(pub [f64; 9]);

impl Homography {
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);

    pub fn affine(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64) -> Self {
        Self([a, b, c, d, e, f, 0.0, 0.0, 1.0])
    }

    /// The map from the rectangle `0..w` x `0..h` to the quad. `None` when the quad has no
    /// valid map: see [`check_quad`].
    pub fn from_rect(w: f64, h: f64, q: &Quad) -> Option<Self> {
        if !(w > 0.0 && h > 0.0) || check_quad(q).is_err() {
            return None;
        }
        let [p0, p1, p2, p3] = *q;
        let s = [p0[0] - p1[0] + p2[0] - p3[0], p0[1] - p1[1] + p2[1] - p3[1]];
        let extent = q.iter().flatten().fold(1.0f64, |m, v| m.max(v.abs()));
        let (g, k) = if s[0].abs().max(s[1].abs()) <= 1.0e-9 * extent {
            (0.0, 0.0)
        } else {
            let (d1, d2) = ([p1[0] - p2[0], p1[1] - p2[1]], [p3[0] - p2[0], p3[1] - p2[1]]);
            let det = d1[0] * d2[1] - d2[0] * d1[1];
            ((s[0] * d2[1] - d2[0] * s[1]) / det, (d1[0] * s[1] - s[0] * d1[1]) / det)
        };
        let m = Self([
            (p1[0] - p0[0] + g * p1[0]) / w,
            (p3[0] - p0[0] + k * p3[0]) / h,
            p0[0],
            (p1[1] - p0[1] + g * p1[1]) / w,
            (p3[1] - p0[1] + k * p3[1]) / h,
            p0[1],
            g / w,
            k / h,
            1.0,
        ]);
        let front = 1.0 + g > 0.0 && 1.0 + k > 0.0 && 1.0 + g + k > 0.0;
        (front && m.0.iter().all(|v| v.is_finite())).then_some(m)
    }

    /// Maps one point. `None` for a point on or behind the horizon.
    pub fn apply(&self, x: f64, y: f64) -> Option<Point> {
        let m = &self.0;
        let w = m[6] * x + m[7] * y + m[8];
        if w.is_nan() || w <= 1.0e-12 {
            return None;
        }
        Some([(m[0] * x + m[1] * y + m[2]) / w, (m[3] * x + m[4] * y + m[5]) / w])
    }

    /// The derivatives at a point: `[dx'/dx, dx'/dy, dy'/dx, dy'/dy]`.
    pub fn jacobian(&self, x: f64, y: f64) -> Option<[f64; 4]> {
        let m = &self.0;
        let w = m[6] * x + m[7] * y + m[8];
        let p = self.apply(x, y)?;
        Some([
            (m[0] - p[0] * m[6]) / w,
            (m[1] - p[0] * m[7]) / w,
            (m[3] - p[1] * m[6]) / w,
            (m[4] - p[1] * m[7]) / w,
        ])
    }

    pub fn inverse(&self) -> Option<Self> {
        let [a, b, c, d, e, f, g, h, i] = self.0;
        let (ca, cb, cc) = (e * i - f * h, f * g - d * i, d * h - e * g);
        let det = a * ca + b * cb + c * cc;
        if !det.is_finite() || det == 0.0 {
            return None;
        }
        let m = [
            ca,
            c * h - b * i,
            b * f - c * e,
            cb,
            a * i - c * g,
            c * d - a * f,
            cc,
            b * g - a * h,
            a * e - b * d,
        ]
        .map(|v| v / det);
        m.iter().all(|v| v.is_finite()).then_some(Self(m))
    }

    /// The map that runs `self` first and `next` second.
    pub fn then(&self, next: &Self) -> Self {
        let (a, b) = (&next.0, &self.0);
        let mut m = [0.0; 9];
        for r in 0..3 {
            for c in 0..3 {
                m[r * 3 + c] = a[r * 3] * b[c] + a[r * 3 + 1] * b[3 + c] + a[r * 3 + 2] * b[6 + c];
            }
        }
        Self(m)
    }

    /// True when the map has no visible perspective on the rectangle `0..w` x `0..h`.
    pub fn is_affine(&self, w: f64, h: f64) -> bool {
        (self.0[6] * w).abs() < 1.0e-9 && (self.0[7] * h).abs() < 1.0e-9
    }

    /// Maps the corners of a quad.
    pub fn map_quad(&self, q: &Quad) -> Option<Quad> {
        let mut out = [[0.0; 2]; 4];
        for (o, p) in out.iter_mut().zip(q) {
            *o = self.apply(p[0], p[1])?;
        }
        Some(out)
    }
}

/// A warp of the source rectangle: bicubic Bezier patches that share their border points.
///
/// The control points use source coordinates, so the mesh is independent of the corner
/// points. The corner points then place the warped image in the document.
#[derive(Clone, Debug, PartialEq)]
pub struct WarpMesh {
    /// Borders of the patches from 0 to 1 in ascending order. A mesh with `c` columns has
    /// `c + 1` values.
    pub x_stops: Vec<f64>,
    pub y_stops: Vec<f64>,
    /// Control points row by row: `(3 * columns + 1) * (3 * rows + 1)` points.
    pub points: Arc<Vec<Point>>,
}

/// A point of a warp mesh with its derivatives for the two parameters.
#[derive(Clone, Copy, Debug)]
pub struct MeshPoint {
    pub p: Point,
    pub du: Point,
    pub dv: Point,
}

impl WarpMesh {
    pub fn new(x_stops: Vec<f64>, y_stops: Vec<f64>, points: Vec<Point>) -> Result<Self, String> {
        for s in [&x_stops, &y_stops] {
            let ascending = s.windows(2).all(|p| p[1] - p[0] > 1.0e-6);
            if s.len() < 2 || s.len() > MAX_PATCHES + 1 || !ascending || s[0] != 0.0 || s[s.len() - 1] != 1.0 {
                return Err(format!("A warp mesh needs 1 to {MAX_PATCHES} columns and rows, with borders in ascending order from 0 to 1"));
            }
        }
        let expected = (3 * (x_stops.len() - 1) + 1) * (3 * (y_stops.len() - 1) + 1);
        if points.len() != expected {
            return Err(format!("This warp mesh needs {expected} control points, but it has {}", points.len()));
        }
        if points.iter().flatten().any(|c| !c.is_finite() || c.abs() > MAX_COORD) {
            return Err(format!("Each control point of a warp mesh must have coordinates between -{MAX_COORD} and {MAX_COORD}"));
        }
        Ok(Self { x_stops, y_stops, points: Arc::new(points) })
    }

    /// A mesh with equal patches from `columns` x `rows` and the given control points.
    pub fn uniform(columns: usize, rows: usize, points: Vec<Point>) -> Result<Self, String> {
        Self::new(even_stops(columns), even_stops(rows), points)
    }

    /// The mesh that does not change the source.
    pub fn identity(columns: usize, rows: usize, w: f64, h: f64) -> Self {
        let (columns, rows) = (columns.clamp(1, MAX_PATCHES), rows.clamp(1, MAX_PATCHES));
        let points = (0..=3 * rows)
            .flat_map(|r| (0..=3 * columns).map(move |c| [w * c as f64 / (3 * columns) as f64, h * r as f64 / (3 * rows) as f64]))
            .collect();
        Self { x_stops: even_stops(columns), y_stops: even_stops(rows), points: Arc::new(points) }
    }

    pub fn columns(&self) -> usize {
        self.x_stops.len() - 1
    }

    pub fn rows(&self) -> usize {
        self.y_stops.len() - 1
    }

    /// True when the mesh does not move any point by more than 1/1000 pixel.
    pub fn is_identity(&self, w: f64, h: f64) -> bool {
        let n = 3 * self.columns() + 1;
        self.points.iter().enumerate().all(|(i, p)| {
            let at = |stops: &[f64], k: usize| {
                let (patch, part) = ((k / 3).min(stops.len() - 2), k);
                stops[patch] + (stops[patch + 1] - stops[patch]) * (part - patch * 3) as f64 / 3.0
            };
            (p[0] - at(&self.x_stops, i % n) * w).abs() < 1.0e-3 && (p[1] - at(&self.y_stops, i / n) * h).abs() < 1.0e-3
        })
    }

    /// The same warp for a source with another size.
    pub fn scaled(&self, sx: f64, sy: f64) -> Self {
        let points = self.points.iter().map(|p| [p[0] * sx, p[1] * sy]).collect();
        Self { x_stops: self.x_stops.clone(), y_stops: self.y_stops.clone(), points: Arc::new(points) }
    }

    /// The point for the parameters `u` and `v` from 0 to 1. The unwarped point is
    /// `(u * width, v * height)`.
    pub fn eval(&self, u: f64, v: f64) -> MeshPoint {
        let locate = |stops: &[f64], t: f64| {
            let last = stops.len() - 2;
            let i = stops[1..=last].iter().take_while(|s| t >= **s).count();
            let len = stops[i + 1] - stops[i];
            (i, (t - stops[i]) / len, 1.0 / len)
        };
        let (cx, s, ds) = locate(&self.x_stops, u);
        let (cy, t, dt) = locate(&self.y_stops, v);
        let ((bs, gs), (bt, gt)) = (bernstein(s), bernstein(t));
        let stride = 3 * self.columns() + 1;
        let mut out = MeshPoint { p: [0.0; 2], du: [0.0; 2], dv: [0.0; 2] };
        for r in 0..4 {
            let row = (cy * 3 + r) * stride + cx * 3;
            for c in 0..4 {
                let q = self.points[row + c];
                let (w, wu, wv) = (bs[c] * bt[r], gs[c] * bt[r] * ds, bs[c] * gt[r] * dt);
                for k in 0..2 {
                    out.p[k] += q[k] * w;
                    out.du[k] += q[k] * wu;
                    out.dv[k] += q[k] * wv;
                }
            }
        }
        out
    }
}

pub(super) fn even_stops(n: usize) -> Vec<f64> {
    (0..=n).map(|i| if i == n { 1.0 } else { i as f64 / n as f64 }).collect()
}

/// The four cubic Bernstein polynomials and their derivatives.
fn bernstein(t: f64) -> ([f64; 4], [f64; 4]) {
    let u = 1.0 - t;
    (
        [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t],
        [-3.0 * u * u, 3.0 * u * u - 6.0 * u * t, 6.0 * u * t - 3.0 * t * t, 3.0 * t * t],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Point, b: Point) -> bool {
        (a[0] - b[0]).abs() < 1.0e-6 && (a[1] - b[1]).abs() < 1.0e-6
    }

    #[test]
    fn the_map_sends_the_corners_to_the_quad_and_back() {
        let quads = [
            rect_quad(10.0, 20.0, 300.0, 200.0),
            [[0.0, 0.0], [90.0, 12.0], [70.0, 88.0], [-10.0, 60.0]],
            // Mirrored and rotated.
            [[100.0, 0.0], [0.0, 10.0], [10.0, 110.0], [110.0, 100.0]],
        ];
        for q in quads {
            let m = Homography::from_rect(64.0, 48.0, &q).unwrap();
            let inv = m.inverse().unwrap();
            for (src, dst) in rect_quad(0.0, 0.0, 64.0, 48.0).iter().zip(&q) {
                assert!(close(m.apply(src[0], src[1]).unwrap(), *dst), "{q:?}");
                assert!(close(inv.apply(dst[0], dst[1]).unwrap(), *src), "{q:?}");
            }
            assert!(close(m.then(&inv).apply(13.0, 7.0).unwrap(), [13.0, 7.0]));
            assert!(close(m.apply(32.0, 24.0).unwrap(), quad_center(&q)));
        }
    }

    #[test]
    fn the_jacobian_agrees_with_small_steps() {
        let m = Homography::from_rect(64.0, 48.0, &[[0.0, 0.0], [90.0, 12.0], [70.0, 88.0], [-10.0, 60.0]]).unwrap();
        let (x, y, e) = (20.0, 30.0, 1.0e-5);
        let j = m.jacobian(x, y).unwrap();
        let (p, px, py) = (m.apply(x, y).unwrap(), m.apply(x + e, y).unwrap(), m.apply(x, y + e).unwrap());
        let n = [(px[0] - p[0]) / e, (py[0] - p[0]) / e, (px[1] - p[1]) / e, (py[1] - p[1]) / e];
        for (a, b) in j.iter().zip(n) {
            assert!((a - b).abs() < 1.0e-4, "{j:?} {n:?}");
        }
    }

    #[test]
    fn shapes_without_a_map_are_refused() {
        let flat = [[0.0, 0.0], [10.0, 0.0], [20.0, 0.0], [5.0, 0.0]];
        let bow = [[0.0, 0.0], [10.0, 0.0], [0.0, 10.0], [10.0, 10.0]];
        let dart = [[0.0, 0.0], [10.0, 0.0], [2.0, 2.0], [0.0, 10.0]];
        let far = rect_quad(0.0, 0.0, 1.0e9, 5.0);
        let nan = [[f64::NAN, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        for q in [flat, bow, dart, far, nan] {
            assert!(check_quad(&q).is_err(), "{q:?}");
            assert!(Homography::from_rect(8.0, 8.0, &q).is_none());
        }
    }

    #[test]
    fn a_placement_describes_an_affine_quad() {
        let p = Placement { center: [50.0, 40.0], scale_x: 0.5, scale_y: 2.0, rotation_deg: 30.0, skew_deg: 10.0, perspective: false };
        for sy in [2.0, -1.5] {
            let p = Placement { scale_y: sy, ..p };
            let got = placement(&affine_quad(200.0, 100.0, &p), 200.0, 100.0);
            assert!(close(got.center, p.center));
            for (a, b) in [(got.scale_x, p.scale_x), (got.scale_y, sy), (got.rotation_deg, 30.0), (got.skew_deg, 10.0)] {
                assert!((a - b).abs() < 1.0e-9, "{got:?}");
            }
            assert!(!got.perspective);
        }
    }

    #[test]
    fn an_identity_mesh_keeps_each_point() {
        let m = WarpMesh::identity(3, 2, 120.0, 80.0);
        assert!(m.is_identity(120.0, 80.0));
        for (u, v) in [(0.0, 0.0), (0.21, 0.4), (0.5, 0.5), (0.99, 0.75), (1.0, 1.0)] {
            let p = m.eval(u, v);
            assert!(close(p.p, [u * 120.0, v * 80.0]), "{p:?}");
            assert!(close(p.du, [120.0, 0.0]) && close(p.dv, [0.0, 80.0]), "{p:?}");
        }
        let mut points = m.points.to_vec();
        points[5][1] += 4.0;
        let bent = WarpMesh::uniform(3, 2, points).unwrap();
        assert!(!bent.is_identity(120.0, 80.0));
        assert_eq!(bent.scaled(2.0, 1.0).points[1][0], bent.points[1][0] * 2.0);
    }

    #[test]
    fn invalid_meshes_are_refused() {
        assert!(WarpMesh::uniform(1, 1, vec![[0.0, 0.0]; 15]).is_err());
        assert!(WarpMesh::uniform(1, 1, vec![[f64::INFINITY, 0.0]; 16]).is_err());
        assert!(WarpMesh::uniform(0, 1, vec![[0.0, 0.0]; 4]).is_err());
        assert!(WarpMesh::uniform(65, 1, vec![[0.0, 0.0]; 4 * 196]).is_err());
        assert!(WarpMesh::new(vec![0.0, 0.7, 0.6, 1.0], vec![0.0, 1.0], vec![[0.0, 0.0]; 40]).is_err());
        assert!(WarpMesh::new(vec![0.0, 0.3, 1.0], vec![0.0, 1.0], vec![[1.0, 2.0]; 28]).is_ok());
    }

    #[test]
    fn pixel_rectangles_clip_and_grow_without_overflow() {
        let a = PixelRect::new(-10, 5, 30, 20);
        assert_eq!(a.intersect(&PixelRect::new(0, 0, 8, 8)), PixelRect::new(0, 5, 8, 3));
        assert!(a.intersect(&PixelRect::new(100, 100, 8, 8)).is_empty());
        assert_eq!(a.union(&PixelRect::new(0, 0, 30, 5)), PixelRect::new(-10, 0, 40, 25));
        assert_eq!(a.grow([1, 2, 3, 4]), PixelRect::new(-11, 3, 34, 26));
        let far = PixelRect::new(i32::MAX - 5, i32::MIN + 5, u32::MAX, 10).grow([u32::MAX; 4]);
        assert!(far.right() <= i32::MAX as i64);
        assert_eq!(pixel_bounds(rect_quad(0.0004, 2.0, 10.0, 3.5)), Some(PixelRect::new(0, 2, 10, 4)));
        assert_eq!(pixel_bounds([]), None);
    }
}
