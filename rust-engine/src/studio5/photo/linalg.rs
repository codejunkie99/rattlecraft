//! Small dense linear algebra for registration, bundle adjustment and color matrices.

/// A 3x3 matrix in row-major order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat3(pub [f64; 9]);

impl Mat3 {
    pub const IDENTITY: Mat3 = Mat3([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);

    pub fn diag(a: f64, b: f64, c: f64) -> Mat3 {
        Mat3([a, 0.0, 0.0, 0.0, b, 0.0, 0.0, 0.0, c])
    }

    pub fn translation(x: f64, y: f64) -> Mat3 {
        Mat3([1.0, 0.0, x, 0.0, 1.0, y, 0.0, 0.0, 1.0])
    }

    /// Rotation by the vector `v`: the direction is the axis and the length is the angle.
    pub fn rotation(v: [f64; 3]) -> Mat3 {
        let a = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        // The series keeps full precision for very small angles.
        let (s, c) = if a < 1e-6 { (1.0 - a * a / 6.0, 0.5 - a * a / 24.0) } else { (a.sin() / a, (1.0 - a.cos()) / (a * a)) };
        let [x, y, z] = v;
        Mat3([
            1.0 - c * (y * y + z * z),
            c * x * y - s * z,
            c * x * z + s * y,
            c * x * y + s * z,
            1.0 - c * (x * x + z * z),
            c * y * z - s * x,
            c * x * z - s * y,
            c * y * z + s * x,
            1.0 - c * (x * x + y * y),
        ])
    }

    /// The rotation vector of a rotation matrix.
    pub fn rotation_vector(&self) -> [f64; 3] {
        let m = &self.0;
        let c = ((m[0] + m[4] + m[8] - 1.0) / 2.0).clamp(-1.0, 1.0);
        let v = [m[7] - m[5], m[2] - m[6], m[3] - m[1]];
        let s = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() / 2.0;
        let a = s.atan2(c);
        if s > 1e-9 {
            let k = a / (2.0 * s);
            return [v[0] * k, v[1] * k, v[2] * k];
        }
        if c > 0.0 {
            return [v[0] / 2.0, v[1] / 2.0, v[2] / 2.0];
        }
        // Half a turn: the axis is the largest column of (R + I) / 2.
        let d = [(m[0] + 1.0) / 2.0, (m[4] + 1.0) / 2.0, (m[8] + 1.0) / 2.0];
        let k = if d[0] >= d[1] && d[0] >= d[2] { 0 } else if d[1] >= d[2] { 1 } else { 2 };
        let l = d[k].max(1e-12).sqrt();
        let mut axis = [0.0; 3];
        for (i, x) in axis.iter_mut().enumerate() {
            *x = if i == k { l } else { (m[i * 3 + k] + m[k * 3 + i]) / (4.0 * l) };
        }
        axis.map(|x| x * std::f64::consts::PI)
    }

    pub fn mul(&self, o: &Mat3) -> Mat3 {
        let (a, b) = (&self.0, &o.0);
        let mut r = [0.0; 9];
        for i in 0..3 {
            for j in 0..3 {
                r[i * 3 + j] = a[i * 3] * b[j] + a[i * 3 + 1] * b[3 + j] + a[i * 3 + 2] * b[6 + j];
            }
        }
        Mat3(r)
    }

    pub fn transpose(&self) -> Mat3 {
        let m = &self.0;
        Mat3([m[0], m[3], m[6], m[1], m[4], m[7], m[2], m[5], m[8]])
    }

    pub fn scale(&self, k: f64) -> Mat3 {
        Mat3(self.0.map(|v| v * k))
    }

    pub fn vec(&self, v: [f64; 3]) -> [f64; 3] {
        let m = &self.0;
        [
            m[0] * v[0] + m[1] * v[1] + m[2] * v[2],
            m[3] * v[0] + m[4] * v[1] + m[5] * v[2],
            m[6] * v[0] + m[7] * v[1] + m[8] * v[2],
        ]
    }

    pub fn det(&self) -> f64 {
        let m = &self.0;
        m[0] * (m[4] * m[8] - m[5] * m[7]) - m[1] * (m[3] * m[8] - m[5] * m[6]) + m[2] * (m[3] * m[7] - m[4] * m[6])
    }

    /// `None` for a singular matrix or a matrix with values that are not finite.
    pub fn inverse(&self) -> Option<Mat3> {
        let m = &self.0;
        let d = self.det();
        let size = m.iter().fold(0.0f64, |a, v| a.max(v.abs()));
        if !d.is_finite() || d.abs() <= 1e-14 * size.powi(3) || size == 0.0 {
            return None;
        }
        let c = [
            m[4] * m[8] - m[5] * m[7],
            m[2] * m[7] - m[1] * m[8],
            m[1] * m[5] - m[2] * m[4],
            m[5] * m[6] - m[3] * m[8],
            m[0] * m[8] - m[2] * m[6],
            m[2] * m[3] - m[0] * m[5],
            m[3] * m[7] - m[4] * m[6],
            m[1] * m[6] - m[0] * m[7],
            m[0] * m[4] - m[1] * m[3],
        ];
        Some(Mat3(c.map(|v| v / d)))
    }

    /// Maps a point with a homography. A point on or behind the horizon gives `None`.
    pub fn map(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let m = &self.0;
        let w = m[6] * x + m[7] * y + m[8];
        if w.abs() < 1e-12 || !w.is_finite() || (w > 0.0) != (m[8] > 0.0) {
            return None;
        }
        Some(((m[0] * x + m[1] * y + m[2]) / w, (m[3] * x + m[4] * y + m[5]) / w))
    }

    /// Divides by the last element, so that homographies are comparable.
    pub fn normalized(&self) -> Mat3 {
        let k = self.0[8];
        if k.abs() > 1e-300 { self.scale(1.0 / k) } else { *self }
    }

    pub fn as_f32(&self) -> [f32; 9] {
        self.0.map(|v| v as f32)
    }

    pub fn is_finite(&self) -> bool {
        self.0.iter().all(|v| v.is_finite())
    }
}

/// Solves `a * x = b` for a square matrix in row-major order. Uses Gaussian elimination with
/// partial pivoting. `None` means that the matrix is singular.
pub fn solve(mut a: Vec<f64>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    debug_assert_eq!(a.len(), n * n);
    let size = a.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    if size == 0.0 || !size.is_finite() {
        return None;
    }
    for c in 0..n {
        let p = (c..n).max_by(|&i, &j| a[i * n + c].abs().total_cmp(&a[j * n + c].abs()))?;
        if a[p * n + c].abs() < size * 1e-14 {
            return None;
        }
        if p != c {
            for k in 0..n {
                a.swap(p * n + k, c * n + k);
            }
            b.swap(p, c);
        }
        for r in c + 1..n {
            let f = a[r * n + c] / a[c * n + c];
            if f != 0.0 {
                for k in c..n {
                    a[r * n + k] -= f * a[c * n + k];
                }
                b[r] -= f * b[c];
            }
        }
    }
    for c in (0..n).rev() {
        let s: f64 = (c + 1..n).map(|k| a[c * n + k] * b[k]).sum();
        b[c] = (b[c] - s) / a[c * n + c];
    }
    b.iter().all(|v| v.is_finite()).then_some(b)
}

/// Eigenvalues and eigenvectors of a symmetric matrix with the Jacobi method. Returns the pairs
/// from the smallest to the largest eigenvalue.
pub fn symmetric_eigen(mut a: Vec<f64>, n: usize) -> Vec<(f64, Vec<f64>)> {
    let mut v = vec![0.0; n * n];
    for i in 0..n {
        v[i * n + i] = 1.0;
    }
    for _ in 0..60 {
        let off: f64 = (0..n).flat_map(|i| (0..i).map(move |j| (i, j))).map(|(i, j)| a[i * n + j].powi(2)).sum();
        let diag: f64 = (0..n).map(|i| a[i * n + i].powi(2)).sum();
        if off <= 1e-30 * diag.max(1e-300) {
            break;
        }
        for p in 0..n {
            for q in p + 1..n {
                let apq = a[p * n + q];
                if apq == 0.0 {
                    continue;
                }
                let t = {
                    let th = (a[q * n + q] - a[p * n + p]) / (2.0 * apq);
                    th.signum() / (th.abs() + (th * th + 1.0).sqrt())
                };
                let t = if t == 0.0 { 1.0 } else { t };
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for k in 0..n {
                    let (x, y) = (a[k * n + p], a[k * n + q]);
                    a[k * n + p] = c * x - s * y;
                    a[k * n + q] = s * x + c * y;
                }
                for k in 0..n {
                    let (x, y) = (a[p * n + k], a[q * n + k]);
                    a[p * n + k] = c * x - s * y;
                    a[q * n + k] = s * x + c * y;
                }
                for k in 0..n {
                    let (x, y) = (v[k * n + p], v[k * n + q]);
                    v[k * n + p] = c * x - s * y;
                    v[k * n + q] = s * x + c * y;
                }
            }
        }
    }
    let mut out: Vec<(f64, Vec<f64>)> = (0..n).map(|j| (a[j * n + j], (0..n).map(|i| v[i * n + j]).collect())).collect();
    out.sort_by(|x, y| x.0.total_cmp(&y.0));
    out
}

/// The normal equations of a least-squares problem: `J^T J` and `J^T r`.
#[derive(Clone, Debug)]
pub struct Normal {
    pub n: usize,
    pub jtj: Vec<f64>,
    pub jtr: Vec<f64>,
    /// Sum of the squared (or robust) residuals.
    pub cost: f64,
}

impl Normal {
    pub fn new(n: usize) -> Self {
        Self { n, jtj: vec![0.0; n * n], jtr: vec![0.0; n], cost: 0.0 }
    }

    /// Adds one residual `r` with its derivatives. `idx` gives the parameter of each derivative.
    pub fn add(&mut self, idx: &[usize], j: &[f64], r: f64, weight: f64) {
        for (a, &ia) in idx.iter().enumerate() {
            let wa = weight * j[a];
            self.jtr[ia] += wa * r;
            for (b, &ib) in idx.iter().enumerate() {
                self.jtj[ia * self.n + ib] += wa * j[b];
            }
        }
    }
}

/// Minimizes a sum of squares with the Levenberg-Marquardt method.
///
/// `eval` returns the normal equations at a parameter vector. `None` marks a vector outside the
/// valid domain. The function returns the best parameters and the final cost.
pub fn levenberg_marquardt(
    start: Vec<f64>,
    max_iterations: usize,
    eval: impl Fn(&[f64]) -> Option<Normal>,
) -> Option<(Vec<f64>, f64)> {
    let mut x = start;
    let mut cur = eval(&x)?;
    let mut lambda = 1e-3;
    for _ in 0..max_iterations {
        let mut improved = false;
        for _ in 0..12 {
            let n = cur.n;
            let mut a = cur.jtj.clone();
            for i in 0..n {
                let d = a[i * n + i];
                a[i * n + i] = d + lambda * d.max(1e-12);
            }
            let step = solve(a, cur.jtr.iter().map(|v| -v).collect());
            if let Some(step) = step {
                let next: Vec<f64> = x.iter().zip(&step).map(|(a, b)| a + b).collect();
                if let Some(e) = eval(&next).filter(|e| e.cost.is_finite() && e.cost < cur.cost) {
                    let gain = (cur.cost - e.cost) / cur.cost.max(1e-300);
                    x = next;
                    cur = e;
                    lambda = (lambda * 0.2).max(1e-12);
                    improved = gain > 1e-10;
                    break;
                }
            }
            lambda *= 8.0;
        }
        if !improved {
            break;
        }
    }
    Some((x, cur.cost))
}

/// A small random number generator with a fixed sequence for each seed (SplitMix64).
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A whole number from 0 to `n` - 1. `n` must be above 0.
    pub fn below(&mut self, n: usize) -> usize {
        ((self.next_u64() >> 32) * n as u64 >> 32) as usize
    }

    /// A number from 0 (included) to 1 (not included).
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A number from the normal distribution with mean 0 and standard deviation 1.
    pub fn normal(&mut self) -> f64 {
        let u = self.unit().max(1e-300);
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * self.unit()).cos()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: &Mat3, b: &Mat3, e: f64) -> bool {
        a.0.iter().zip(&b.0).all(|(x, y)| (x - y).abs() < e)
    }

    #[test]
    fn matrices_invert_and_rotations_round_trip() {
        let m = Mat3([2.0, 1.0, 0.5, -1.0, 3.0, 4.0, 0.1, 0.2, 1.0]);
        assert!(near(&m.mul(&m.inverse().unwrap()), &Mat3::IDENTITY, 1e-12));
        assert!(Mat3([1.0, 2.0, 3.0, 2.0, 4.0, 6.0, 0.0, 0.0, 1.0]).inverse().is_none());
        assert!(Mat3([f64::NAN; 9]).inverse().is_none());
        for v in [[0.3, -0.2, 0.9], [1e-9, 0.0, 0.0], [std::f64::consts::PI, 0.0, 0.0], [0.0, 3.1415, 0.0], [0.0; 3]] {
            let r = Mat3::rotation(v);
            assert!(near(&r.mul(&r.transpose()), &Mat3::IDENTITY, 1e-12));
            assert!(near(&Mat3::rotation(r.rotation_vector()), &r, 1e-6), "{v:?}");
        }
    }

    #[test]
    fn a_homography_rejects_points_behind_the_horizon() {
        let h = Mat3([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.01, 0.0, 1.0]);
        assert_eq!(h.map(0.0, 0.0), Some((0.0, 0.0)));
        assert!(h.map(-100.0, 0.0).is_none() && h.map(-200.0, 0.0).is_none());
    }

    #[test]
    fn the_solver_and_the_eigenvectors_satisfy_their_equations() {
        let mut rng = Rng::new(5);
        let n = 9;
        let r: Vec<f64> = (0..n * n).map(|_| rng.normal()).collect();
        let a: Vec<f64> = (0..n * n).map(|k| (0..n).map(|i| r[i * n + k / n] * r[i * n + k % n]).sum()).collect();
        let b: Vec<f64> = (0..n).map(|_| rng.normal()).collect();
        let x = solve(a.clone(), b.clone()).unwrap();
        for i in 0..n {
            let s: f64 = (0..n).map(|k| a[i * n + k] * x[k]).sum();
            assert!((s - b[i]).abs() < 1e-8);
        }
        let e = symmetric_eigen(a.clone(), n);
        assert!(e.windows(2).all(|w| w[0].0 <= w[1].0));
        for (l, v) in &e {
            for i in 0..n {
                let s: f64 = (0..n).map(|k| a[i * n + k] * v[k]).sum();
                assert!((s - l * v[i]).abs() < 1e-8);
            }
        }
        assert!(solve(vec![1.0, 2.0, 2.0, 4.0], vec![1.0, 1.0]).is_none());
    }

    #[test]
    fn levenberg_marquardt_fits_an_exponential() {
        let data: Vec<(f64, f64)> = (0..20).map(|i| (i as f64 * 0.2, 2.5 * (-0.7 * i as f64 * 0.2).exp())).collect();
        let (x, cost) = levenberg_marquardt(vec![1.0, 0.0], 100, |p| {
            let mut n = Normal::new(2);
            for &(t, y) in &data {
                let e = (p[1] * t).exp();
                let r = p[0] * e - y;
                n.cost += r * r;
                n.add(&[0, 1], &[e, p[0] * t * e], r, 1.0);
            }
            Some(n)
        })
        .unwrap();
        assert!((x[0] - 2.5).abs() < 1e-6 && (x[1] + 0.7).abs() < 1e-6 && cost < 1e-12, "{x:?} {cost}");
    }

    #[test]
    fn random_numbers_have_a_fixed_sequence_and_the_correct_statistics() {
        let mut a = Rng::new(1);
        let mut b = Rng::new(1);
        assert_eq!((0..5).map(|_| a.next_u64()).collect::<Vec<_>>(), (0..5).map(|_| b.next_u64()).collect::<Vec<_>>());
        let v: Vec<f64> = (0..20_000).map(|_| a.normal()).collect();
        let mean = v.iter().sum::<f64>() / v.len() as f64;
        let var = v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / v.len() as f64;
        assert!(mean.abs() < 0.03 && (var - 1.0).abs() < 0.05, "{mean} {var}");
        assert!((0..1000).all(|_| a.below(7) < 7));
    }
}
