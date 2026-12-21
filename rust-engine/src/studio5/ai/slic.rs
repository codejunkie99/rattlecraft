//! Superpixels with the SLIC method (Achanta et al. 2012), their colors and their neighbors.

use rayon::prelude::*;

use super::img::{dist2, regions};

/// A partition of an image into small regions of similar color.
#[derive(Clone, Debug, Default)]
pub struct Superpixels {
    pub w: usize,
    pub h: usize,
    /// The region of each pixel.
    pub label: Vec<u32>,
    pub regions: Vec<Region>,
    /// Neighbors of each region.
    pub links: Vec<Vec<Link>>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Region {
    pub area: f32,
    /// Mean Lab color.
    pub color: [f32; 3],
    /// Covariance of the Lab color in the order LL, La, Lb, aa, ab, bb.
    pub cov: [f32; 6],
    /// Center in pixels.
    pub center: [f32; 2],
    /// The number of pixels on the image border.
    pub border: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Link {
    pub to: u32,
    /// The number of pixel pairs on the common border.
    pub length: f32,
    /// The sum of the squared color differences of these pairs.
    pub contrast: f32,
}

impl Superpixels {
    /// Divides an image into regions of about `size` x `size` pixels. A large `compactness`
    /// gives more regular shapes.
    pub fn new(lab: &[[f32; 3]], w: usize, h: usize, size: f32, compactness: f32) -> Self {
        let nx = ((w as f32 / size).round() as usize).clamp(1, w.max(1));
        let ny = ((h as f32 / size).round() as usize).clamp(1, h.max(1));
        let (sx, sy) = (w as f32 / nx as f32, h as f32 / ny as f32);
        // Each center has a color and a position.
        let mut centers: Vec<[f32; 5]> = Vec::with_capacity(nx * ny);
        for j in 0..ny {
            for i in 0..nx {
                let x = (((i as f32 + 0.5) * sx) as usize).min(w - 1);
                let y = (((j as f32 + 0.5) * sy) as usize).min(h - 1);
                let (x, y) = calm_place(lab, w, h, x, y);
                let c = lab[y * w + x];
                centers.push([c[0], c[1], c[2], x as f32, y as f32]);
            }
        }
        let mut label = vec![0u32; w * h];
        let ks = (compactness * compactness) / (sx * sy);
        for _ in 0..5 {
            label.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                let cy = ((y as f32 / sy) as usize).min(ny - 1);
                for (x, l) in row.iter_mut().enumerate() {
                    let cx = ((x as f32 / sx) as usize).min(nx - 1);
                    let c = lab[y * w + x];
                    let mut best = f32::INFINITY;
                    for j in cy.saturating_sub(1)..=(cy + 1).min(ny - 1) {
                        for i in cx.saturating_sub(1)..=(cx + 1).min(nx - 1) {
                            let k = &centers[j * nx + i];
                            let (dx, dy) = (x as f32 - k[3], y as f32 - k[4]);
                            let d = dist2(c, [k[0], k[1], k[2]]) + ks * (dx * dx + dy * dy);
                            if d < best {
                                best = d;
                                *l = (j * nx + i) as u32;
                            }
                        }
                    }
                }
            });
            let mut sum = vec![[0.0f64; 6]; centers.len()];
            for (i, l) in label.iter().enumerate() {
                let s = &mut sum[*l as usize];
                let c = lab[i];
                let v = [c[0], c[1], c[2], (i % w) as f32, (i / w) as f32, 1.0];
                for (s, v) in s.iter_mut().zip(v) {
                    *s += v as f64;
                }
            }
            for (c, s) in centers.iter_mut().zip(&sum) {
                if s[5] > 0.0 {
                    *c = std::array::from_fn(|k| (s[k] / s[5]) as f32);
                }
            }
        }
        let label = connect(&label, lab, w, h, (sx * sy / 4.0) as u32);
        Self::from_labels(label, lab, w, h)
    }

    /// Computes the statistics and the neighbors of a partition. The labels must be 0, 1, 2…
    /// without gaps.
    pub fn from_labels(label: Vec<u32>, lab: &[[f32; 3]], w: usize, h: usize) -> Self {
        let count = label.iter().max().map_or(0, |m| *m as usize + 1);
        let mut sum = vec![[0.0f64; 13]; count];
        for (i, l) in label.iter().enumerate() {
            let (x, y) = (i % w, i / w);
            let c = lab[i].map(|v| v as f64);
            let edge = x == 0 || y == 0 || x + 1 == w || y + 1 == h;
            let v = [
                1.0,
                c[0],
                c[1],
                c[2],
                x as f64,
                y as f64,
                edge as u8 as f64,
                c[0] * c[0],
                c[0] * c[1],
                c[0] * c[2],
                c[1] * c[1],
                c[1] * c[2],
                c[2] * c[2],
            ];
            for (s, v) in sum[*l as usize].iter_mut().zip(v) {
                *s += v;
            }
        }
        let list = sum
            .iter()
            .map(|s| {
                let n = s[0].max(1.0);
                let m = [s[1] / n, s[2] / n, s[3] / n];
                let pair = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];
                Region {
                    area: s[0] as f32,
                    color: m.map(|v| v as f32),
                    cov: std::array::from_fn(|k| (s[7 + k] / n - m[pair[k].0] * m[pair[k].1]) as f32),
                    center: [(s[4] / n) as f32, (s[5] / n) as f32],
                    border: s[6] as f32,
                }
            })
            .collect();
        let mut links: Vec<Vec<Link>> = vec![Vec::with_capacity(8); count];
        let mut link = |i: usize, j: usize| {
            let (a, b) = (label[i], label[j]);
            if a != b {
                let d = dist2(lab[i], lab[j]);
                for (a, b) in [(a, b), (b, a)] {
                    let list = &mut links[a as usize];
                    match list.iter_mut().find(|l| l.to == b) {
                        Some(l) => {
                            l.length += 1.0;
                            l.contrast += d;
                        }
                        None => list.push(Link { to: b, length: 1.0, contrast: d }),
                    }
                }
            }
        };
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if x + 1 < w {
                    link(i, i + 1);
                }
                if y + 1 < h {
                    link(i, i + w);
                }
            }
        }
        Self { w, h, label, regions: list, links }
    }

    pub fn len(&self) -> usize {
        self.regions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }

    /// The region at a pixel.
    pub fn at(&self, x: usize, y: usize) -> usize {
        self.label[y * self.w + x] as usize
    }

    /// The smallest sum of link costs from the start regions to each region (Dijkstra). A start
    /// region has the given initial distance.
    pub fn distances(&self, start: &[(usize, f32)], cost: impl Fn(usize, &Link) -> f32) -> Vec<f32> {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        let mut dist = vec![f32::INFINITY; self.len()];
        let mut heap = BinaryHeap::new();
        // Distances are not negative, so the order of the bits is the order of the numbers.
        for &(s, d) in start {
            if d < dist[s] {
                dist[s] = d;
                heap.push(Reverse((d.max(0.0).to_bits(), s)));
            }
        }
        while let Some(Reverse((d, i))) = heap.pop() {
            let d = f32::from_bits(d);
            if d > dist[i] {
                continue;
            }
            for l in &self.links[i] {
                let t = d + cost(i, l).max(0.0);
                if t < dist[l.to as usize] {
                    dist[l.to as usize] = t;
                    heap.push(Reverse((t.to_bits(), l.to as usize)));
                }
            }
        }
        dist
    }
}

/// The pixel with the smallest gradient in a 3 x 3 window. A start on an edge gives poor regions.
fn calm_place(lab: &[[f32; 3]], w: usize, h: usize, x: usize, y: usize) -> (usize, usize) {
    if x < 2 || y < 2 || x + 2 >= w || y + 2 >= h {
        return (x, y);
    }
    let grad = |x: usize, y: usize| {
        let i = y * w + x;
        dist2(lab[i + 1], lab[i - 1]) + dist2(lab[i + w], lab[i - w])
    };
    let mut best = (x, y);
    for yy in y - 1..=y + 1 {
        for xx in x - 1..=x + 1 {
            if grad(xx, yy) < grad(best.0, best.1) {
                best = (xx, yy);
            }
        }
    }
    best
}

/// Gives each connected part its own label, and joins parts smaller than `min_size` with the
/// neighbor that has the most similar color.
fn connect(label: &[u32], lab: &[[f32; 3]], w: usize, h: usize, min_size: u32) -> Vec<u32> {
    let r = regions(label, w, h);
    let mut mean = vec![[0.0f64; 3]; r.sizes.len()];
    for (l, c) in r.labels.iter().zip(lab) {
        for k in 0..3 {
            mean[*l as usize][k] += c[k] as f64;
        }
    }
    let mean: Vec<[f32; 3]> = mean.iter().zip(&r.sizes).map(|(m, n)| m.map(|v| (v / *n as f64) as f32)).collect();
    // The best neighbor of each small part.
    let mut target: Vec<(u32, f32)> = vec![(u32::MAX, f32::INFINITY); r.sizes.len()];
    let mut look = |a: u32, b: u32| {
        if a != b {
            for (a, b) in [(a, b), (b, a)] {
                if r.sizes[a as usize] < min_size {
                    // A large neighbor wins against a small one, so chains stay short.
                    let penalty = if r.sizes[b as usize] < min_size { 1.0e6 } else { 0.0 };
                    let d = dist2(mean[a as usize], mean[b as usize]) + penalty;
                    if d < target[a as usize].1 {
                        target[a as usize] = (b, d);
                    }
                }
            }
        }
    };
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if x + 1 < w {
                look(r.labels[i], r.labels[i + 1]);
            }
            if y + 1 < h {
                look(r.labels[i], r.labels[i + w]);
            }
        }
    }
    let mut map: Vec<u32> = (0..r.sizes.len() as u32).collect();
    let root = |map: &[u32], mut i: u32| {
        while map[i as usize] != i {
            i = map[i as usize];
        }
        i
    };
    for (i, (t, _)) in target.iter().enumerate() {
        if *t != u32::MAX {
            let (a, b) = (root(&map, i as u32), root(&map, *t));
            if a != b {
                map[a as usize] = b;
            }
        }
    }
    let mut names = vec![u32::MAX; map.len()];
    let mut next = 0;
    r.labels
        .iter()
        .map(|l| {
            let t = root(&map, *l) as usize;
            if names[t] == u32::MAX {
                names[t] = next;
                next += 1;
            }
            names[t]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::img::{Rng, lab};
    use super::*;

    fn two_tone(w: usize, h: usize) -> Vec<[f32; 3]> {
        let mut rng = Rng(4);
        (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let inside = (x - 40.0).hypot(y - 30.0) < 18.0;
                let c = if inside { [200.0, 60.0, 40.0] } else { [40.0, 90.0, 160.0] };
                lab(c.map(|v| (v + rng.normal() * 6.0) as u8))
            })
            .collect()
    }

    #[test]
    fn superpixels_are_connected_and_follow_an_edge() {
        let (w, h) = (80, 60);
        let px = two_tone(w, h);
        let s = Superpixels::new(&px, w, h, 8.0, 10.0);
        assert!(s.len() > 40 && s.len() < 120, "{}", s.len());
        assert_eq!(regions(&s.label, w, h).sizes.len(), s.len(), "each superpixel is one connected region");
        assert_eq!(s.regions.iter().map(|r| r.area).sum::<f32>(), (w * h) as f32);
        // Pixels on the wrong side of the circle, when each superpixel has one side.
        let truth = |i: usize| ((i % w) as f32 - 40.0).hypot((i / w) as f32 - 30.0) < 18.0;
        let mut inside = vec![0.0; s.len()];
        for (i, l) in s.label.iter().enumerate() {
            inside[*l as usize] += truth(i) as u8 as f32;
        }
        let wrong: f32 = inside.iter().zip(&s.regions).map(|(n, r)| n.min(r.area - n)).sum();
        assert!(wrong / ((w * h) as f32) < 0.012, "wrong part {}", wrong / (w * h) as f32);
        for (i, l) in s.links.iter().enumerate() {
            for l in l {
                assert!(s.links[l.to as usize].iter().any(|m| m.to as usize == i && m.length == l.length));
            }
        }
    }

    #[test]
    fn geodesic_distances_do_not_cross_a_strong_edge() {
        let (w, h) = (80, 60);
        let px = two_tone(w, h);
        let s = Superpixels::new(&px, w, h, 8.0, 10.0);
        let d = s.distances(&[(s.at(40, 30), 0.0)], |i, l| dist2(s.regions[i].color, s.regions[l.to as usize].color).sqrt());
        assert!(d[s.at(48, 30)] * 4.0 < d[s.at(5, 5)]);
    }

    #[test]
    fn tiny_images_work() {
        for (w, h) in [(1, 1), (2, 1), (1, 5), (3, 3)] {
            let s = Superpixels::new(&vec![[50.0, 0.0, 0.0]; w * h], w, h, 12.0, 10.0);
            assert!(!s.is_empty() && s.label.len() == w * h);
        }
    }
}
