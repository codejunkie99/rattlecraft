//! Solver for the linear systems of gradient-domain blending.
//!
//! A system belongs to a grid of cells. Each cell is an unknown pixel or it is not part of the
//! system. Edges between neighbors want a given difference, and a cell can have a connection
//! to a known value. The solution is the least-squares result of all these wishes. Without
//! known values for the differences this is the discrete Laplace equation.
//!
//! The method is the conjugate gradient method with a multigrid W-cycle as preconditioner. The
//! coarse grids join 2 x 2 cells. The number of steps is almost independent of the size.

use rayon::prelude::*;

pub type V4 = [f32; 4];

const ZERO: V4 = [0.0; 4];
/// Grids with fewer cells run in one thread.
const PARALLEL_CELLS: usize = 24 * 1024;
/// The number of rows that one task handles.
const BLOCK_ROWS: usize = 32;
/// The coarsest grid has at most this number of cells on each side. A direct method solves it.
const COARSEST: usize = 8;

/// The equations of a grid. Cell `i` has the position `(i % w, i / w)`.
pub struct System {
    w: usize,
    h: usize,
    unknown: Vec<bool>,
    right: Vec<f32>,
    down: Vec<f32>,
    /// Weights of connections to known values in a neighbor cell.
    known: Vec<f32>,
    /// Weights of connections to a value at the same place.
    tie: Vec<f32>,
    rhs: Vec<V4>,
}

/// How the solver ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outcome {
    pub steps: usize,
    /// An estimate of the largest error of one value.
    pub error: f32,
}

impl System {
    pub fn new(w: usize, h: usize, unknown: Vec<bool>) -> Self {
        let n = w * h;
        assert_eq!(unknown.len(), n, "one flag for each cell");
        Self { w, h, unknown, right: vec![0.0; n], down: vec![0.0; n], known: vec![0.0; n], tie: vec![0.0; n], rhs: vec![ZERO; n] }
    }

    /// Connects each pair of unknown neighbors. `edge(i, j)` gives the weight and the wanted
    /// difference `x[i] - x[j]`. `j` is the right or the lower neighbor of `i`.
    pub fn connect(&mut self, edge: impl Fn(usize, usize) -> (f32, V4)) {
        let (w, h) = (self.w, self.h);
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if !self.unknown[i] {
                    continue;
                }
                for (j, inside, beside) in [(i + 1, x + 1 < w, true), (i + w, y + 1 < h, false)] {
                    if !inside || !self.unknown[j] {
                        continue;
                    }
                    let (weight, diff) = edge(i, j);
                    if beside {
                        self.right[i] = weight
                    } else {
                        self.down[i] = weight
                    }
                    for c in 0..4 {
                        self.rhs[i][c] += weight * diff[c];
                        self.rhs[j][c] -= weight * diff[c];
                    }
                }
            }
        }
    }

    /// Connects the unknown cell `i` to a known value in a neighbor cell.
    pub fn connect_known(&mut self, i: usize, weight: f32, value: V4) {
        self.known[i] += weight;
        for c in 0..4 {
            self.rhs[i][c] += weight * value[c];
        }
    }

    /// Pulls the unknown cell `i` to `value`. The weight is small compared to 1.
    pub fn tie(&mut self, i: usize, weight: f32, value: V4) {
        self.tie[i] += weight;
        for c in 0..4 {
            self.rhs[i][c] += weight * value[c];
        }
    }

    /// Solves the system. `x` has the start values and gets the solution. `tolerance` is the
    /// wanted largest error.
    pub fn solve(self, x: &mut [V4], tolerance: f32, max_steps: usize) -> Outcome {
        let System { w, h, unknown, right, down, known, tie, rhs } = self;
        assert_eq!(x.len(), w * h, "one value for each cell");
        for (v, u) in x.iter_mut().zip(&unknown) {
            if !u {
                *v = ZERO;
            }
        }
        if !unknown.iter().any(|u| *u) {
            return Outcome { steps: 0, error: 0.0 };
        }
        let mg = Multigrid::new(w, h, right, down, known, tie);
        let fine = &mg.levels[0];
        let mut work = mg.work();
        let n = w * h;
        let mut r = vec![ZERO; n];
        fine.residual(x, &rhs, &mut r);
        let mut z = vec![ZERO; n];
        mg.apply(0, &r, &mut z, &mut work);
        let mut p = z.clone();
        let mut ap = vec![ZERO; n];
        let mut rz = fine.dot(&r, &z);
        let mut error = largest(&z);
        let mut steps = 0;
        while error > tolerance && steps < max_steps {
            fine.multiply(&p, &mut ap);
            let pap = fine.dot(&p, &ap);
            let alpha: [f32; 4] = std::array::from_fn(|c| if pap[c] > 0.0 && rz[c] > 0.0 { (rz[c] / pap[c]) as f32 } else { 0.0 });
            fine.zip(x, &p, |x, p| {
                for c in 0..4 {
                    x[c] += alpha[c] * p[c]
                }
            });
            fine.zip(&mut r, &ap, |r, a| {
                for c in 0..4 {
                    r[c] -= alpha[c] * a[c]
                }
            });
            mg.apply(0, &r, &mut z, &mut work);
            let next = fine.dot(&r, &z);
            let beta: [f32; 4] = std::array::from_fn(|c| if rz[c] > 0.0 { (next[c] / rz[c]).max(0.0) as f32 } else { 0.0 });
            fine.zip(&mut p, &z, |p, z| {
                for c in 0..4 {
                    p[c] = z[c] + beta[c] * p[c]
                }
            });
            rz = next;
            error = largest(&z);
            steps += 1;
        }
        Outcome { steps, error }
    }
}

fn largest(v: &[V4]) -> f32 {
    let one = |v: &[V4]| v.iter().flatten().fold(0.0f32, |m, x| m.max(x.abs()));
    if v.len() < PARALLEL_CELLS { one(v) } else { v.par_chunks(1 << 14).map(one).reduce(|| 0.0, f32::max) }
}

/// The matrix of one grid: symmetric, with `diag` on the diagonal and `-right`, `-down` beside it.
struct Level {
    w: usize,
    h: usize,
    right: Vec<f32>,
    down: Vec<f32>,
    /// Zero for a cell that is not an unknown.
    diag: Vec<f32>,
}

impl Level {
    fn rows<T: Send>(&self, out: &mut [T], f: impl Fn(usize, &mut [T]) + Sync + Send) {
        if self.w * self.h < PARALLEL_CELLS {
            out.chunks_exact_mut(self.w).enumerate().for_each(|(y, row)| f(y, row));
        } else {
            out.par_chunks_exact_mut(self.w).with_min_len(8).enumerate().for_each(|(y, row)| f(y, row));
        }
    }

    fn zip(&self, a: &mut [V4], b: &[V4], f: impl Fn(&mut V4, &V4) + Sync + Send) {
        self.rows(a, |y, row| row.iter_mut().zip(&b[y * self.w..]).for_each(|(a, b)| f(a, b)));
    }

    /// The sum of the products for each channel. The order of the sums is fixed.
    fn dot(&self, a: &[V4], b: &[V4]) -> [f64; 4] {
        let row = |y: usize| {
            let r = y * self.w..(y + 1) * self.w;
            a[r.clone()].iter().zip(&b[r]).fold([0.0f64; 4], |mut s, (a, b)| {
                for c in 0..4 {
                    s[c] += a[c] as f64 * b[c] as f64;
                }
                s
            })
        };
        let sums: Vec<[f64; 4]> =
            if self.w * self.h < PARALLEL_CELLS { (0..self.h).map(row).collect() } else { (0..self.h).into_par_iter().map(row).collect() };
        sums.iter().fold([0.0; 4], |mut s, r| {
            for c in 0..4 {
                s[c] += r[c];
            }
            s
        })
    }

    /// The sum of the weighted neighbors of cell `x` in row `y`.
    #[inline(always)]
    fn around(&self, i: usize, x: usize, row: &[V4], up: Option<&[V4]>, low: Option<&[V4]>) -> V4 {
        let mut s = ZERO;
        let mut add = |w: f32, v: &V4| {
            for c in 0..4 {
                s[c] += w * v[c];
            }
        };
        if x + 1 < self.w {
            add(self.right[i], &row[x + 1]);
        }
        if x > 0 {
            add(self.right[i - 1], &row[x - 1]);
        }
        if let Some(u) = up {
            add(self.down[i - self.w], &u[x]);
        }
        if let Some(l) = low {
            add(self.down[i], &l[x]);
        }
        s
    }

    fn neighbors<'a>(&self, v: &'a [V4], y: usize) -> (&'a [V4], Option<&'a [V4]>, Option<&'a [V4]>) {
        let w = self.w;
        let row = |y: usize| &v[y * w..(y + 1) * w];
        (row(y), (y > 0).then(|| row(y - 1)), (y + 1 < self.h).then(|| row(y + 1)))
    }

    fn multiply(&self, v: &[V4], out: &mut [V4]) {
        self.rows(out, |y, o| {
            let (row, up, low) = self.neighbors(v, y);
            for (x, o) in o.iter_mut().enumerate() {
                let i = y * self.w + x;
                let d = self.diag[i];
                if d > 0.0 {
                    let s = self.around(i, x, row, up, low);
                    for c in 0..4 {
                        o[c] = d * row[x][c] - s[c];
                    }
                }
            }
        });
    }

    fn residual(&self, v: &[V4], b: &[V4], out: &mut [V4]) {
        self.rows(out, |y, o| {
            let (row, up, low) = self.neighbors(v, y);
            for (x, o) in o.iter_mut().enumerate() {
                let i = y * self.w + x;
                let d = self.diag[i];
                if d > 0.0 {
                    let s = self.around(i, x, row, up, low);
                    for c in 0..4 {
                        o[c] = b[i][c] - d * row[x][c] + s[c];
                    }
                }
            }
        });
    }

    /// One half of a red-black Gauss-Seidel step: solves each cell of one color exactly.
    fn sweep(&self, v: &mut [V4], b: &[V4], color: usize) {
        let w = self.w;
        let block = if w * self.h < PARALLEL_CELLS { self.h } else { BLOCK_ROWS };
        // A cell reads only cells of the other color, and these do not change now. So a copy
        // of the rows between two blocks gives the same values as the rows.
        let edges: Vec<(Vec<V4>, Vec<V4>)> = (0..self.h.div_ceil(block))
            .map(|k| {
                let copy = |y: usize| v[y * w..(y + 1) * w].to_vec();
                let (first, last) = (k * block, ((k + 1) * block).min(self.h));
                (if first > 0 { copy(first - 1) } else { Vec::new() }, if last < self.h { copy(last) } else { Vec::new() })
            })
            .collect();
        let run = |(k, rows): (usize, &mut [V4])| {
            let n = rows.len() / w;
            for j in 0..n {
                let y = k * block + j;
                let (before, rest) = rows.split_at_mut(j * w);
                let (row, after) = rest.split_at_mut(w);
                let up = if j > 0 { Some(&before[(j - 1) * w..]) } else { Some(edges[k].0.as_slice()) }.filter(|r| !r.is_empty());
                let low = if j + 1 < n { Some(&after[..w]) } else { Some(edges[k].1.as_slice()) }.filter(|r| !r.is_empty());
                let mut x = (y + color) % 2;
                while x < w {
                    let i = y * w + x;
                    let d = self.diag[i];
                    if d > 0.0 {
                        let s = self.around(i, x, row, up, low);
                        let inv = 1.0 / d;
                        for c in 0..4 {
                            row[x][c] = (b[i][c] + s[c]) * inv;
                        }
                    }
                    x += 2;
                }
            }
        };
        if block == self.h {
            run((0, v));
        } else {
            v.par_chunks_mut(w * block).enumerate().for_each(run);
        }
    }
}

struct Multigrid {
    levels: Vec<Level>,
    /// The Cholesky factor of the coarsest grid.
    factor: Vec<f64>,
}

/// Buffers for one level: right side, solution, residual, and the first result of the W-cycle.
struct Work {
    b: Vec<V4>,
    x: Vec<V4>,
    r: Vec<V4>,
    first: Vec<V4>,
}

impl Multigrid {
    fn new(w: usize, h: usize, right: Vec<f32>, down: Vec<f32>, known: Vec<f32>, tie: Vec<f32>) -> Self {
        let mut levels = Vec::new();
        let (mut w, mut h, mut right, mut down, mut known, mut tie) = (w, h, right, down, known, tie);
        loop {
            let mut diag: Vec<f32> = known.iter().zip(&tie).map(|(a, b)| a + b).collect();
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    if right[i] > 0.0 {
                        diag[i] += right[i];
                        diag[i + 1] += right[i];
                    }
                    if down[i] > 0.0 {
                        diag[i] += down[i];
                        diag[i + w] += down[i];
                    }
                }
            }
            let last = w <= COARSEST && h <= COARSEST;
            if last {
                levels.push(Level { w, h, right, down, diag });
                break;
            }
            // The distance between coarse cells is two times larger. Without the factor 0.5
            // the coarse grid is too stiff, and its corrections are too small.
            let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
            let n = cw * ch;
            let (mut r2, mut d2, mut k2, mut t2) = (vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]);
            for y in 0..h {
                for x in 0..w {
                    let (i, c) = (y * w + x, y / 2 * cw + x / 2);
                    if x % 2 == 1 {
                        r2[c] += 0.5 * right[i];
                    }
                    if y % 2 == 1 {
                        d2[c] += 0.5 * down[i];
                    }
                    k2[c] += 0.5 * known[i];
                    t2[c] += tie[i];
                }
            }
            levels.push(Level { w, h, right, down, diag });
            (w, h, right, down, known, tie) = (cw, ch, r2, d2, k2, t2);
        }
        let factor = levels.last().map(cholesky).unwrap_or_default();
        Self { levels, factor }
    }

    fn work(&self) -> Vec<Work> {
        self.levels
            .iter()
            .enumerate()
            .map(|(k, l)| {
                let n = l.w * l.h;
                let coarse = if k == 0 { 0 } else { n };
                Work { b: vec![ZERO; coarse], x: vec![ZERO; coarse], r: vec![ZERO; n], first: vec![ZERO; coarse] }
            })
            .collect()
    }

    /// One W-cycle: an approximate solution of `A x = b` that is a symmetric, positive
    /// function of `b`. The conjugate gradient method needs both properties.
    fn apply(&self, k: usize, b: &[V4], x: &mut [V4], work: &mut [Work]) {
        let l = &self.levels[k];
        if k + 1 == self.levels.len() {
            return self.direct(l, b, x);
        }
        x.fill(ZERO);
        l.sweep(x, b, 0);
        l.sweep(x, b, 1);
        let (own, rest) = work.split_first_mut().expect("one buffer for each level");
        l.residual(x, b, &mut own.r);
        let c = &self.levels[k + 1];
        {
            let r = &own.r;
            c.rows(&mut rest[0].b, |cy, row| {
                row.fill(ZERO);
                for y in 2 * cy..(2 * cy + 2).min(l.h) {
                    for (x, v) in r[y * l.w..(y + 1) * l.w].iter().enumerate() {
                        for ch in 0..4 {
                            row[x / 2][ch] += v[ch];
                        }
                    }
                }
            });
        }
        let mut cb = std::mem::take(&mut rest[0].b);
        let mut cx = std::mem::take(&mut rest[0].x);
        self.apply(k + 1, &cb, &mut cx, rest);
        if k + 2 < self.levels.len() {
            // The second visit of the coarse grid corrects the result of the first one.
            let mut cr = std::mem::take(&mut rest[0].first);
            let mut second = vec![ZERO; cx.len()];
            c.residual(&cx, &cb, &mut cr);
            self.apply(k + 1, &cr, &mut second, rest);
            c.zip(&mut cx, &second, |a, b| {
                for ch in 0..4 {
                    a[ch] += b[ch]
                }
            });
            rest[0].first = cr;
        }
        l.rows(x, |y, row| {
            let up = &cx[y / 2 * c.w..];
            for (x, v) in row.iter_mut().enumerate() {
                if l.diag[y * l.w + x] > 0.0 {
                    for ch in 0..4 {
                        v[ch] += up[x / 2][ch];
                    }
                }
            }
        });
        std::mem::swap(&mut rest[0].b, &mut cb);
        std::mem::swap(&mut rest[0].x, &mut cx);
        l.sweep(x, b, 1);
        l.sweep(x, b, 0);
    }

    fn direct(&self, l: &Level, b: &[V4], x: &mut [V4]) {
        let n = l.w * l.h;
        let f = &self.factor;
        let mut v = [[0.0f64; 4]; COARSEST * COARSEST];
        for i in 0..n {
            let mut s = b[i].map(f64::from);
            for j in 0..i {
                let m = f[i * n + j];
                if m != 0.0 {
                    for c in 0..4 {
                        s[c] -= m * v[j][c];
                    }
                }
            }
            v[i] = s.map(|s| s / f[i * n + i]);
        }
        for i in (0..n).rev() {
            let mut s = v[i];
            for (j, vj) in v.iter().enumerate().take(n).skip(i + 1) {
                let m = f[j * n + i];
                if m != 0.0 {
                    for c in 0..4 {
                        s[c] -= m * vj[c];
                    }
                }
            }
            v[i] = s.map(|s| s / f[i * n + i]);
            x[i] = if l.diag[i] > 0.0 { v[i].map(|v| v as f32) } else { ZERO };
        }
    }
}

/// The lower triangle `F` with `F F^T = A` for the matrix of a small grid.
fn cholesky(l: &Level) -> Vec<f64> {
    let n = l.w * l.h;
    let mut a = vec![0.0f64; n * n];
    for i in 0..n {
        // A group without a connection to a known value has no unique solution. The small
        // addition selects the one near zero.
        a[i * n + i] = if l.diag[i] > 0.0 { l.diag[i] as f64 * (1.0 + 1e-7) } else { 1.0 };
        if i % l.w + 1 < l.w {
            a[(i + 1) * n + i] = -(l.right[i] as f64);
        }
        if i + l.w < n {
            a[(i + l.w) * n + i] = -(l.down[i] as f64);
        }
    }
    for j in 0..n {
        for k in 0..j {
            let m = a[j * n + k];
            if m != 0.0 {
                for i in j..n {
                    a[i * n + j] -= m * a[i * n + k];
                }
            }
        }
        let d = a[j * n + j].max(1e-30).sqrt();
        for i in j..n {
            a[i * n + j] /= d;
        }
        a[j * n + j] = d;
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::retouch::noise::hash01;

    /// Solves a dense system with Gauss elimination and row exchange.
    fn dense(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Vec<f64> {
        let n = b.len();
        for k in 0..n {
            let p = (k..n).max_by(|i, j| a[*i][k].abs().total_cmp(&a[*j][k].abs())).unwrap();
            a.swap(k, p);
            b.swap(k, p);
            for i in k + 1..n {
                let m = a[i][k] / a[k][k];
                for j in k..n {
                    let v = a[k][j];
                    a[i][j] -= m * v;
                }
                b[i] -= m * b[k];
            }
        }
        for k in (0..n).rev() {
            let s: f64 = (k + 1..n).map(|j| a[k][j] * b[j]).sum();
            b[k] = (b[k] - s) / a[k][k];
        }
        b
    }

    #[test]
    fn the_result_agrees_with_a_direct_solution() {
        for (seed, w, h) in [(1, 13, 11), (2, 24, 7), (3, 9, 19), (4, 1, 30), (5, 17, 1), (6, 3, 3)] {
            let n = w * h;
            let r = |i: usize, k: u32| hash01(i as u32, k, seed);
            let unknown: Vec<bool> = (0..n).map(|i| r(i, 0) < 0.8).collect();
            let edge = |i: usize, j: usize| {
                let k = if j == i + 1 { 1 } else { 2 };
                (0.05 + 3.0 * r(i, k), [r(i, k + 2) - 0.5, r(i, k + 4) - 0.5, r(i, k + 6) - 0.5, 0.0])
            };
            let mut s = System::new(w, h, unknown.clone());
            s.connect(edge);
            let mut a = vec![vec![0.0f64; n]; n];
            let mut b = vec![[0.0f64; 4]; n];
            for i in 0..n {
                if !unknown[i] {
                    a[i][i] = 1.0;
                    continue;
                }
                for (j, inside) in [(i + 1, i % w + 1 < w), (i + w, i / w + 1 < h)] {
                    if inside && unknown[j] {
                        let (m, d) = edge(i, j);
                        a[i][i] += m as f64;
                        a[j][j] += m as f64;
                        a[i][j] -= m as f64;
                        a[j][i] -= m as f64;
                        for c in 0..4 {
                            b[i][c] += (m * d[c]) as f64;
                            b[j][c] -= (m * d[c]) as f64;
                        }
                    }
                }
                let (known, tie) = (if r(i, 20) < 0.2 { 1.0 } else { 0.0 }, 0.01 * r(i, 21) + 0.001);
                let v = [r(i, 22), r(i, 23), r(i, 24), 1.0];
                s.connect_known(i, known, v);
                s.tie(i, tie, v);
                a[i][i] += (known + tie) as f64;
                for c in 0..4 {
                    b[i][c] += ((known + tie) * v[c]) as f64;
                }
            }
            let mut x = vec![ZERO; n];
            let out = s.solve(&mut x, 1e-6, 200);
            for c in 0..4 {
                let want = dense(a.clone(), b.iter().map(|b| b[c]).collect());
                for i in 0..n {
                    assert!((x[i][c] as f64 - want[i]).abs() < 2e-5, "{w}x{h} cell {i} channel {c}: {} {} {out:?}", x[i][c], want[i]);
                }
            }
        }
    }

    /// A round hole in a picture. `x² - y²` and `x y` are exact solutions of the equations.
    #[test]
    fn a_harmonic_function_comes_back_in_a_few_steps() {
        for size in [40usize, 150, 500] {
            let f = |i: usize| {
                let (x, y) = ((i % size) as f32 / size as f32 - 0.5, (i / size) as f32 / size as f32 - 0.5);
                [x * x - y * y, x * y, x - 2.0 * y, 0.7]
            };
            let c = size as f32 / 2.0;
            let inside = |i: usize| {
                let (dx, dy) = ((i % size) as f32 - c, (i / size) as f32 - c);
                dx * dx + dy * dy < (0.45 * size as f32).powi(2)
            };
            let mut s = System::new(size, size, (0..size * size).map(inside).collect());
            s.connect(|_, _| (1.0, ZERO));
            for i in 0..size * size {
                if inside(i) {
                    for j in [i - 1, i + 1, i - size, i + size] {
                        if !inside(j) {
                            s.connect_known(i, 1.0, f(j));
                        }
                    }
                }
            }
            let mut x = vec![ZERO; size * size];
            let out = s.solve(&mut x, 1e-5, 100);
            assert!(out.steps <= 20, "{size}: {out:?}");
            for i in 0..size * size {
                if inside(i) {
                    assert!(x[i].iter().zip(f(i)).all(|(a, b)| (a - b).abs() < 2e-4), "{size} {i}: {:?} {:?}", x[i], f(i));
                }
            }
        }
    }

    #[test]
    fn a_group_without_known_values_and_an_empty_grid_have_a_finite_result() {
        let mut s = System::new(20, 20, vec![true; 400]);
        s.connect(|_, _| (1.0, ZERO));
        let mut x = vec![ZERO; 400];
        s.solve(&mut x, 1e-5, 50);
        assert!(x.iter().flatten().all(|v| v.is_finite() && v.abs() < 1e-3));
        let s = System::new(5, 5, vec![false; 25]);
        let mut x = vec![[3.0; 4]; 25];
        assert_eq!(s.solve(&mut x, 1e-5, 50), Outcome { steps: 0, error: 0.0 });
        assert_eq!(x[7], ZERO);
    }
}
