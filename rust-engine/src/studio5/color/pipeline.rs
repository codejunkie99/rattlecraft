//! The stages of a color transform: curves, matrices, color tables and the conversion
//! between XYZ and Lab. A stage changes one color in place.

use std::sync::Arc;

use super::curve::Curve;
use super::spaces::{lab_to_xyz, xyz_to_lab};

/// ICC limits a color table to 15 channels.
pub const MAX_CHANNELS: usize = 16;

/// One color. A stage uses only the first channels.
pub type Color = [f64; MAX_CHANNELS];

/// A color table with any number of inputs. Inputs and outputs are in 0..1.
#[derive(Clone, Debug, PartialEq)]
pub struct Clut {
    grid: Vec<usize>,
    strides: Vec<usize>,
    pub outputs: usize,
    data: Vec<f32>,
}

impl Clut {
    /// `grid` is the number of nodes for each input, at least 2. The last input changes fastest
    /// in `data`. Returns `None` when the sizes do not agree.
    pub fn new(grid: Vec<usize>, outputs: usize, data: Vec<f32>) -> Option<Clut> {
        if grid.is_empty() || grid.len() >= MAX_CHANNELS || outputs == 0 || outputs >= MAX_CHANNELS {
            return None;
        }
        let mut strides = vec![0; grid.len()];
        let mut size = outputs;
        for (s, &n) in strides.iter_mut().zip(&grid).rev() {
            if n < 2 {
                return None;
            }
            *s = size;
            size = size.checked_mul(n)?;
        }
        (size == data.len()).then_some(Clut { grid, strides, outputs, data })
    }

    pub fn inputs(&self) -> usize {
        self.grid.len()
    }

    pub fn grid(&self) -> &[usize] {
        &self.grid
    }

    pub fn data(&self) -> &[f32] {
        &self.data
    }

    /// Interpolates in the last three inputs with one tetrahedron or with 8 nodes, and linearly
    /// in the inputs before them.
    pub fn eval(&self, v: &mut Color, trilinear: bool) {
        let n = self.grid.len();
        let mut cell = [(0usize, 0f64); MAX_CHANNELS];
        for i in 0..n {
            let last = self.grid[i] - 1;
            // `max` turns NaN into 0.
            let pos = v[i].max(0.0).min(1.0) * last as f64;
            let k = (pos as usize).min(last - 1);
            cell[i] = (k * self.strides[i], pos - k as f64);
        }
        let base: usize = cell[..n].iter().map(|c| c.0).sum();
        let mut out = [0f64; MAX_CHANNELS];
        let outer = n.saturating_sub(3);
        for corner in 0..1usize << outer {
            let (mut offset, mut weight) = (base, 1.0);
            for i in 0..outer {
                if corner >> i & 1 == 1 {
                    offset += self.strides[i];
                    weight *= cell[i].1;
                } else {
                    weight *= 1.0 - cell[i].1;
                }
            }
            if weight == 0.0 {
                continue;
            }
            match n - outer {
                1 => self.add_linear(&mut out, offset, weight, cell[n - 1].1),
                2 => {
                    let (s, f) = (self.strides[n - 2], cell[n - 2].1);
                    self.add_linear(&mut out, offset, weight * (1.0 - f), cell[n - 1].1);
                    if f > 0.0 {
                        self.add_linear(&mut out, offset + s, weight * f, cell[n - 1].1);
                    }
                }
                _ => {
                    let f = [cell[n - 3].1, cell[n - 2].1, cell[n - 1].1];
                    let s = [self.strides[n - 3], self.strides[n - 2], self.strides[n - 1]];
                    if trilinear {
                        self.add_cube(&mut out, offset, weight, f, s);
                    } else {
                        self.add_tetrahedron(&mut out, offset, weight, f, s);
                    }
                }
            }
        }
        v[..self.outputs].copy_from_slice(&out[..self.outputs]);
    }

    fn add_node(&self, out: &mut Color, offset: usize, weight: f64) {
        if weight != 0.0 {
            for (o, d) in out.iter_mut().zip(&self.data[offset..offset + self.outputs]) {
                *o += weight * *d as f64;
            }
        }
    }

    fn add_linear(&self, out: &mut Color, offset: usize, weight: f64, f: f64) {
        self.add_node(out, offset, weight * (1.0 - f));
        self.add_node(out, offset + self.outputs, weight * f);
    }

    fn add_cube(&self, out: &mut Color, offset: usize, weight: f64, f: [f64; 3], s: [usize; 3]) {
        for corner in 0..8usize {
            let (mut o, mut w) = (offset, weight);
            for i in 0..3 {
                if corner >> i & 1 == 1 {
                    o += s[i];
                    w *= f[i];
                } else {
                    w *= 1.0 - f[i];
                }
            }
            self.add_node(out, o, w);
        }
    }

    /// The path from the first to the last corner of the cell goes along the input with the
    /// largest fraction first. The four corners on this path make the tetrahedron.
    fn add_tetrahedron(&self, out: &mut Color, offset: usize, weight: f64, f: [f64; 3], s: [usize; 3]) {
        let mut order = [0usize, 1, 2];
        if f[order[1]] > f[order[0]] {
            order.swap(0, 1);
        }
        if f[order[2]] > f[order[1]] {
            order.swap(1, 2);
        }
        if f[order[1]] > f[order[0]] {
            order.swap(0, 1);
        }
        let [a, b, c] = order;
        let mut o = offset;
        self.add_node(out, o, weight * (1.0 - f[a]));
        o += s[a];
        self.add_node(out, o, weight * (f[a] - f[b]));
        o += s[b];
        self.add_node(out, o, weight * (f[b] - f[c]));
        o += s[c];
        self.add_node(out, o, weight * f[c]);
    }
}

/// `out = m * in + o` for 1 or 3 inputs and 1 or 3 outputs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub rows: usize,
    pub cols: usize,
    pub m: [[f64; 3]; 3],
    pub o: [f64; 3],
}

impl Matrix {
    pub fn new3(m: [[f64; 3]; 3], o: [f64; 3]) -> Matrix {
        Matrix { rows: 3, cols: 3, m, o }
    }

    /// Scale and offset of each channel.
    pub fn diagonal(k: [f64; 3], o: [f64; 3]) -> Matrix {
        Matrix::new3([[k[0], 0.0, 0.0], [0.0, k[1], 0.0], [0.0, 0.0, k[2]]], o)
    }

    /// One channel to three channels.
    pub fn spread(k: [f64; 3]) -> Matrix {
        Matrix { rows: 3, cols: 1, m: [[k[0], 0.0, 0.0], [k[1], 0.0, 0.0], [k[2], 0.0, 0.0]], o: [0.0; 3] }
    }

    /// Three channels to one channel.
    pub fn weights(k: [f64; 3]) -> Matrix {
        Matrix { rows: 1, cols: 3, m: [k, [0.0; 3], [0.0; 3]], o: [0.0; 3] }
    }

    fn is_identity(&self) -> bool {
        self.rows == 3
            && self.cols == 3
            && (0..3).all(|r| self.o[r].abs() < 1e-12 && (0..3).all(|c| (self.m[r][c] - if r == c { 1.0 } else { 0.0 }).abs() < 1e-12))
    }

    /// The matrix that applies `self` first and then `next`.
    fn then(&self, next: &Matrix) -> Matrix {
        let mut out = Matrix { rows: next.rows, cols: self.cols, m: [[0.0; 3]; 3], o: next.o };
        for r in 0..next.rows {
            for k in 0..next.cols {
                for c in 0..self.cols {
                    out.m[r][c] += next.m[r][k] * self.m[k][c];
                }
                out.o[r] += next.m[r][k] * self.o[k];
            }
        }
        out
    }
}

#[derive(Clone, Debug)]
pub enum Stage {
    /// One curve for each channel.
    Curves(Arc<[Curve]>),
    Matrix(Matrix),
    Clut {
        table: Arc<Clut>,
        /// Interpolate between 8 nodes instead of 4. This is better when the inputs are Lab,
        /// because the gray axis is not the diagonal of a cell.
        trilinear: bool,
    },
    XyzToLab,
    LabToXyz,
    /// Limits the channels to 0..1. A device cannot hold other values.
    Clamp,
}

/// A list of stages that the constructor keeps short.
#[derive(Clone, Debug, Default)]
pub struct Pipeline {
    pub stages: Vec<Stage>,
}

impl Pipeline {
    /// Adds a stage. It joins the last stage where the result stays exact.
    pub fn push(&mut self, stage: Stage) {
        match (&stage, self.stages.last_mut()) {
            (Stage::Curves(c), _) if c.iter().all(Curve::is_linear) => return,
            (Stage::Matrix(next), Some(Stage::Matrix(last))) => {
                *last = last.then(next);
                if last.is_identity() {
                    self.stages.pop();
                }
                return;
            }
            (Stage::Matrix(m), _) if m.is_identity() => return,
            (Stage::LabToXyz, Some(Stage::XyzToLab)) | (Stage::XyzToLab, Some(Stage::LabToXyz)) => {
                self.stages.pop();
                return;
            }
            _ => {}
        }
        self.stages.push(stage);
    }

    pub fn eval(&self, v: &mut Color) {
        for stage in &self.stages {
            match stage {
                Stage::Curves(curves) => {
                    for (x, c) in v.iter_mut().zip(curves.iter()) {
                        *x = c.eval(*x);
                    }
                }
                Stage::Matrix(m) => {
                    let i = [v[0], v[1], v[2]];
                    for r in 0..m.rows {
                        let mut sum = m.o[r];
                        for c in 0..m.cols {
                            sum += m.m[r][c] * i[c];
                        }
                        v[r] = sum;
                    }
                }
                Stage::Clut { table, trilinear } => table.eval(v, *trilinear),
                Stage::XyzToLab => {
                    let lab = xyz_to_lab([v[0], v[1], v[2]]);
                    v[..3].copy_from_slice(&lab);
                }
                Stage::LabToXyz => {
                    let xyz = lab_to_xyz([v[0], v[1], v[2]]);
                    v[..3].copy_from_slice(&xyz);
                }
                // `max` turns NaN into 0.
                Stage::Clamp => v.iter_mut().for_each(|x| *x = x.max(0.0).min(1.0)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(v: &[f64]) -> Color {
        let mut c = [0.0; MAX_CHANNELS];
        c[..v.len()].copy_from_slice(v);
        c
    }

    /// A table that holds a linear function. Each interpolation must give the exact function.
    fn linear_table(grid: Vec<usize>, k: &[f64]) -> Clut {
        let n: usize = grid.iter().product();
        let mut data = Vec::new();
        for i in 0..n {
            let (mut rest, mut sum) = (i, 0.0);
            for d in (0..grid.len()).rev() {
                sum += k[d] * (rest % grid[d]) as f64 / (grid[d] - 1) as f64;
                rest /= grid[d];
            }
            data.extend([sum as f32, (1.0 - sum) as f32]);
        }
        Clut::new(grid, 2, data).unwrap()
    }

    #[test]
    fn interpolation_is_exact_for_linear_functions_with_1_to_6_inputs() {
        let k = [0.3, 0.1, 0.2, 0.15, 0.05, 0.1];
        for n in 1..=6 {
            let t = linear_table([3, 4, 2, 5, 3, 2][..n].to_vec(), &k[..n]);
            for step in 0..50 {
                let p: Vec<f64> = (0..n).map(|d| ((step * (d + 3)) % 50) as f64 / 49.0).collect();
                let want: f64 = p.iter().zip(&k).map(|(a, b)| a * b).sum();
                for trilinear in [false, true] {
                    let mut c = color(&p);
                    t.eval(&mut c, trilinear);
                    assert!((c[0] - want).abs() < 1e-6 && (c[1] - (1.0 - want)).abs() < 1e-6, "{n} inputs");
                }
            }
        }
    }

    #[test]
    fn tetrahedral_interpolation_uses_the_nodes_on_the_path() {
        // f = x * y at the corners. On the diagonal the tetrahedron gives x, the cube gives x^2.
        let data = (0..8).map(|i| if i & 6 == 6 { 1.0 } else { 0.0 }).collect();
        let t = Clut::new(vec![2, 2, 2], 1, data).unwrap();
        let (mut a, mut b) = (color(&[0.5, 0.5, 0.5]), color(&[0.5, 0.5, 0.5]));
        t.eval(&mut a, false);
        t.eval(&mut b, true);
        assert_eq!((a[0], b[0]), (0.5, 0.25));
    }

    #[test]
    fn values_outside_the_table_clip_and_wrong_sizes_are_refused() {
        let t = linear_table(vec![2, 2, 2], &[1.0, 0.0, 0.0]);
        for (x, want) in [(-5.0, 0.0), (7.0, 1.0), (f64::NAN, 0.0), (f64::INFINITY, 1.0)] {
            let mut c = color(&[x, 0.2, 0.2]);
            t.eval(&mut c, false);
            assert!((c[0] - want).abs() < 1e-9);
        }
        assert!(Clut::new(vec![2, 2, 2], 1, vec![0.0; 7]).is_none());
        assert!(Clut::new(vec![1, 2, 2], 1, vec![0.0; 4]).is_none());
        assert!(Clut::new(vec![255; 15], 3, vec![0.0; 7]).is_none());
        assert!(Clut::new(vec![], 3, vec![]).is_none());
    }

    #[test]
    fn stages_join_without_a_change_of_the_result() {
        let mut p = Pipeline::default();
        p.push(Stage::Matrix(Matrix::spread([0.5, 1.0, 0.25])));
        p.push(Stage::Matrix(Matrix::diagonal([2.0, 3.0, 4.0], [0.1, 0.2, 0.3])));
        p.push(Stage::Matrix(Matrix::weights([1.0, 1.0, 1.0])));
        assert_eq!(p.stages.len(), 1);
        let mut c = color(&[0.5]);
        p.eval(&mut c);
        assert!((c[0] - (0.5 * (1.0 + 3.0 + 1.0) + 0.6)).abs() < 1e-12);
        let mut q = Pipeline::default();
        q.push(Stage::XyzToLab);
        q.push(Stage::LabToXyz);
        q.push(Stage::Matrix(Matrix::diagonal([2.0; 3], [0.0; 3])));
        q.push(Stage::Matrix(Matrix::diagonal([0.5; 3], [0.0; 3])));
        q.push(Stage::Curves([Curve::Linear, Curve::Linear, Curve::Linear].into()));
        assert!(q.stages.is_empty());
    }
}
