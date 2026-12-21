//! Voronoi cells around one random point in each square of a grid.

use super::noise::rnd;

pub struct Cells {
    size: f32,
    nx: i32,
    ny: i32,
    points: Vec<[f32; 2]>,
}

/// The cells reach this number of grid squares beyond the image, so that each search finds
/// all its neighbors.
const MARGIN: i32 = 3;

impl Cells {
    /// `size` is the mean distance between two points. `jitter` = 0 gives a square grid, and
    /// 1 gives points at random positions in their squares.
    pub fn new(w: usize, h: usize, size: f32, jitter: f32, seed: u32) -> Self {
        let size = size.max(1.0);
        let nx = (w as f32 / size).ceil() as i32 + 2 * MARGIN;
        let ny = (h as f32 / size).ceil() as i32 + 2 * MARGIN;
        let points = (0..nx * ny)
            .map(|i| {
                let (gx, gy) = (i % nx - MARGIN, i / nx - MARGIN);
                let j = |s: u32| 0.5 + (rnd(gx, gy, seed ^ s) - 0.5) * jitter;
                [(gx as f32 + j(0xA1)) * size, (gy as f32 + j(0xB2)) * size]
            })
            .collect();
        Cells { size, nx, ny, points }
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn point(&self, i: usize) -> [f32; 2] {
        self.points[i]
    }

    fn square(&self, x: f32, y: f32) -> (i32, i32) {
        let gx = (x / self.size).floor() as i32 + MARGIN;
        let gy = (y / self.size).floor() as i32 + MARGIN;
        (gx.clamp(2, self.nx - 3), gy.clamp(2, self.ny - 3))
    }

    /// The cell at a position, and the squared distance to its point.
    #[inline]
    pub fn nearest(&self, x: f32, y: f32) -> (usize, f32) {
        let (gx, gy) = self.square(x, y);
        let mut best = (0, f32::MAX);
        for j in gy - 2..=gy + 2 {
            let row = (j * self.nx + gx - 2) as usize;
            for (i, p) in self.points[row..row + 5].iter().enumerate() {
                let d = (p[0] - x) * (p[0] - x) + (p[1] - y) * (p[1] - y);
                if d < best.1 {
                    best = (row + i, d);
                }
            }
        }
        best
    }

    /// The cell at a position, the distance to its border, and the cell on the other side.
    #[inline]
    pub fn border(&self, x: f32, y: f32) -> (usize, f32, usize) {
        let (id, _) = self.nearest(x, y);
        let a = self.points[id];
        let (gx, gy) = (id as i32 % self.nx, id as i32 / self.nx);
        let mut best = (f32::MAX, id);
        for j in (gy - 2).max(0)..=(gy + 2).min(self.ny - 1) {
            for i in (gx - 2).max(0)..=(gx + 2).min(self.nx - 1) {
                let other = (j * self.nx + i) as usize;
                if other == id {
                    continue;
                }
                let b = self.points[other];
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let len = (dx * dx + dy * dy).sqrt().max(1e-6);
                // The border is the middle line between the two points.
                let d = (((a[0] + b[0]) * 0.5 - x) * dx + ((a[1] + b[1]) * 0.5 - y) * dy) / len;
                if d < best.0 {
                    best = (d, other);
                }
            }
        }
        (id, best.0.max(0.0), best.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_finds_the_true_nearest_point_and_border() {
        for (size, jitter) in [(7.0, 1.0), (3.0, 0.5), (1.0, 1.0), (40.0, 1.0)] {
            let c = Cells::new(60, 45, size, jitter, 11);
            for k in 0..400 {
                let (x, y) = (rnd(k, 0, 1) * 60.0, rnd(k, 1, 1) * 45.0);
                let dist = |i: usize| ((c.point(i)[0] - x).powi(2) + (c.point(i)[1] - y).powi(2)).sqrt();
                let mut all: Vec<usize> = (0..c.len()).collect();
                all.sort_by(|a, b| dist(*a).total_cmp(&dist(*b)));
                let (id, d2) = c.nearest(x, y);
                assert_eq!(id, all[0]);
                assert!((d2.sqrt() - dist(id)).abs() < 1e-3);
                let (_, border, other) = c.border(x, y);
                assert!(border <= (dist(all[1]) - dist(all[0])) * 0.5 + dist(all[1]), "{border}");
                // One step over the border arrives in another cell.
                let (a, b) = (c.point(id), c.point(other));
                let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
                let step = (border + 0.01) / len;
                assert_ne!(c.nearest(x + (b[0] - a[0]) * step, y + (b[1] - a[1]) * step).0, id);
            }
        }
    }
}
