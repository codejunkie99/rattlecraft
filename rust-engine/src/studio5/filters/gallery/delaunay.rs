//! Delaunay triangulation of points in a rectangle: incremental insertion with edge flips
//! (Lawson 1977).

const NONE: u32 = u32::MAX;

/// Triangles in counterclockwise order for a y axis that points up. `next[t][i]` is the
/// triangle on the other side of the edge opposite to corner `i`.
pub struct Mesh {
    pub points: Vec<[f64; 2]>,
    pub tri: Vec<[u32; 3]>,
    pub next: Vec<[u32; 3]>,
}

/// Twice the signed area of a triangle.
fn cross(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// True if `d` is inside the circle through `a`, `b` and `c` (counterclockwise).
fn in_circle(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let (ax, ay) = (a[0] - d[0], a[1] - d[1]);
    let (bx, by) = (b[0] - d[0], b[1] - d[1]);
    let (cx, cy) = (c[0] - d[0], c[1] - d[1]);
    let (a2, b2, c2) = (ax * ax + ay * ay, bx * bx + by * by, cx * cx + cy * cy);
    // The margin prevents flips of four points on one circle, because they change nothing.
    ax * (by * c2 - b2 * cy) - ay * (bx * c2 - b2 * cx) + a2 * (bx * cy - by * cx) > 1e-9
}

impl Mesh {
    /// Starts with two triangles that fill the rectangle.
    pub fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        Mesh {
            points: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
            tri: vec![[0, 1, 2], [0, 2, 3]],
            next: vec![[NONE, 1, NONE], [NONE, NONE, 0]],
        }
    }

    /// Adds a point. Returns false if the point is outside the rectangle or on another point.
    pub fn insert(&mut self, p: [f64; 2], start: &mut u32) -> bool {
        if !(p[0].is_finite() && p[1].is_finite()) {
            return false;
        }
        let Some(t) = self.locate(p, *start) else { return false };
        let [a, b, c] = self.tri[t as usize];
        if [a, b, c].iter().any(|i| {
            let q = self.points[*i as usize];
            (q[0] - p[0]).abs() + (q[1] - p[1]).abs() < 1e-3
        }) {
            return false;
        }
        let v = self.points.len() as u32;
        self.points.push(p);
        let [na, nb, nc] = self.next[t as usize];
        let (t1, t2) = (self.tri.len() as u32, self.tri.len() as u32 + 1);
        // The new point is always corner 0, so the outer edge is always opposite to corner 0.
        self.tri[t as usize] = [v, b, c];
        self.next[t as usize] = [na, t1, t2];
        self.tri.push([v, c, a]);
        self.next.push([nb, t2, t]);
        self.tri.push([v, a, b]);
        self.next.push([nc, t, t1]);
        self.relink(nb, t, t1);
        self.relink(nc, t, t2);
        let mut open = vec![t, t1, t2];
        while let Some(t) = open.pop() {
            let n = self.next[t as usize][0];
            if n == NONE {
                continue;
            }
            let Some(k) = self.next[n as usize].iter().position(|x| *x == t) else { continue };
            let far = self.tri[n as usize][k];
            let [_, b, c] = self.tri[t as usize];
            let at = |i: u32| self.points[i as usize];
            if !in_circle(at(v), at(b), at(c), at(far)) {
                continue;
            }
            // Flip the edge b-c to v-far.
            let nt = self.next[t as usize];
            let nn = self.next[n as usize];
            // The neighbors of `n` across its edges far-b and c-far.
            let (over_c, over_b) = (nn[(k + 1) % 3], nn[(k + 2) % 3]);
            self.tri[t as usize] = [v, b, far];
            self.next[t as usize] = [over_c, n, nt[2]];
            self.tri[n as usize] = [v, far, c];
            self.next[n as usize] = [over_b, nt[1], t];
            self.relink(over_c, n, t);
            self.relink(nt[1], t, n);
            open.push(t);
            open.push(n);
        }
        *start = t;
        true
    }

    fn relink(&mut self, t: u32, from: u32, to: u32) {
        if t != NONE {
            for n in &mut self.next[t as usize] {
                if *n == from {
                    *n = to;
                }
            }
        }
    }

    /// Walks from `start` to the triangle that contains `p`.
    fn locate(&self, p: [f64; 2], start: u32) -> Option<u32> {
        let mut t = if (start as usize) < self.tri.len() { start } else { 0 };
        for _ in 0..self.tri.len() + 8 {
            let c = self.tri[t as usize];
            let out = (0..3).find(|i| {
                let (a, b) = (c[(i + 1) % 3] as usize, c[(i + 2) % 3] as usize);
                cross(self.points[a], self.points[b], p) < 0.0
            });
            match out {
                None => return Some(t),
                Some(i) => t = self.next[t as usize][i],
            }
            if t == NONE {
                return None;
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::filters::gallery::noise::rnd;

    fn check(m: &Mesh, area: f64) {
        let mut sum = 0.0;
        for (t, c) in m.tri.iter().enumerate() {
            let p = c.map(|i| m.points[i as usize]);
            let a = cross(p[0], p[1], p[2]);
            assert!(a >= -1e-6, "triangle {t} has the wrong direction");
            sum += a * 0.5;
            for i in 0..3 {
                let n = m.next[t][i];
                if n != NONE {
                    assert!(m.next[n as usize].contains(&(t as u32)), "the link between {t} and {n} has one direction");
                    for v in [c[(i + 1) % 3], c[(i + 2) % 3]] {
                        assert!(m.tri[n as usize].contains(&v), "neighbors share an edge");
                    }
                }
            }
            for q in &m.points {
                assert!(a < 1e-6 || !strictly_inside(p, *q), "a point is inside the circle of triangle {t}");
            }
        }
        assert!((sum - area).abs() < 1e-6 * area, "{sum} {area}");
    }

    fn strictly_inside(p: [[f64; 2]; 3], d: [f64; 2]) -> bool {
        let (b, c) = ([p[1][0] - p[0][0], p[1][1] - p[0][1]], [p[2][0] - p[0][0], p[2][1] - p[0][1]]);
        let e = 2.0 * (b[0] * c[1] - b[1] * c[0]);
        let (bb, cc) = (b[0] * b[0] + b[1] * b[1], c[0] * c[0] + c[1] * c[1]);
        let o = [p[0][0] + (c[1] * bb - b[1] * cc) / e, p[0][1] + (b[0] * cc - c[0] * bb) / e];
        let r = ((p[0][0] - o[0]).powi(2) + (p[0][1] - o[1]).powi(2)).sqrt();
        ((d[0] - o[0]).powi(2) + (d[1] - o[1]).powi(2)).sqrt() < r - 1e-4 * (1.0 + r)
    }

    #[test]
    fn random_points_give_a_delaunay_mesh_without_holes() {
        let mut m = Mesh::new(0.0, 0.0, 200.0, 100.0);
        let mut at = 0;
        for i in 0..300 {
            m.insert([rnd(i, 0, 4) as f64 * 200.0, rnd(i, 1, 4) as f64 * 100.0], &mut at);
        }
        assert_eq!(m.tri.len(), 2 + 2 * 300, "each inner point adds two triangles");
        check(&m, 20_000.0);
    }

    #[test]
    fn a_regular_grid_and_repeated_points_do_no_harm() {
        let mut m = Mesh::new(0.0, 0.0, 10.0, 10.0);
        let mut at = 0;
        for _ in 0..2 {
            for y in 1..10 {
                for x in 1..10 {
                    m.insert([x as f64, y as f64], &mut at);
                }
            }
        }
        assert_eq!(m.points.len(), 4 + 81);
        assert!(!m.insert([11.0, 5.0], &mut at));
        assert!(!m.insert([f64::NAN, 5.0], &mut at));
        check(&m, 100.0);
    }
}
