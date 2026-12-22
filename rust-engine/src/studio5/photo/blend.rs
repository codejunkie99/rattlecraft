//! Seams, exposure compensation and multi-band blending of images on one canvas.

use rayon::prelude::*;

use super::linalg::{Normal, solve};
use super::plane::{Plane, gaussian_pyramid, laplacian_pyramid, pyr_up, pyramid_levels, shrink};

/// An image at its place on the canvas. The colors are linear light.
pub struct Placed {
    pub x: usize,
    pub y: usize,
    pub rgb: [Plane; 3],
    /// Part of each pixel that the image covers, 0..1.
    pub cover: Plane,
}

impl Placed {
    /// A plane with the size of the canvas that contains `p` at the place of the image.
    fn on_canvas(&self, p: &Plane, w: usize, h: usize) -> Plane {
        let mut out = Plane::new(w, h, 0.0);
        out.rows_mut(|y, row| {
            if y >= self.y && y < self.y + p.h {
                let n = p.w.min(w.saturating_sub(self.x));
                row[self.x..self.x + n].copy_from_slice(&p.row(y - self.y)[..n]);
            }
        });
        out
    }
}

/// A maximum flow on a small graph with the method of Dinic.
struct Flow {
    /// For each edge: target node and free capacity. Edge `e ^ 1` is the reverse edge.
    to: Vec<u32>,
    cap: Vec<f32>,
    next: Vec<u32>,
    head: Vec<u32>,
}

const NONE: u32 = u32::MAX;

impl Flow {
    fn new(nodes: usize) -> Self {
        Self { to: Vec::new(), cap: Vec::new(), next: Vec::new(), head: vec![NONE; nodes] }
    }

    fn edge(&mut self, a: usize, b: usize, ab: f32, ba: f32) {
        for (from, to, cap) in [(a, b, ab), (b, a, ba)] {
            self.next.push(self.head[from]);
            self.head[from] = self.to.len() as u32;
            self.to.push(to as u32);
            self.cap.push(cap);
        }
    }

    /// Returns for each node if it belongs to the side of the source.
    fn cut(mut self, source: usize, sink: usize) -> Vec<bool> {
        const EPS: f32 = 1e-6;
        let n = self.head.len();
        let mut level = vec![NONE; n];
        loop {
            level.fill(NONE);
            level[source] = 0;
            let mut queue = vec![source as u32];
            let mut i = 0;
            while i < queue.len() {
                let v = queue[i] as usize;
                i += 1;
                let mut e = self.head[v];
                while e != NONE {
                    let t = self.to[e as usize] as usize;
                    if self.cap[e as usize] > EPS && level[t] == NONE {
                        level[t] = level[v] + 1;
                        queue.push(t as u32);
                    }
                    e = self.next[e as usize];
                }
            }
            if level[sink] == NONE {
                return level.iter().map(|l| *l != NONE).collect();
            }
            let mut at = self.head.clone();
            let mut path: Vec<u32> = Vec::new();
            let mut v = source;
            loop {
                if v == sink {
                    let f = path.iter().map(|e| self.cap[*e as usize]).fold(f32::MAX, f32::min);
                    let mut back = path.len();
                    for (i, e) in path.iter().enumerate() {
                        self.cap[*e as usize] -= f;
                        self.cap[(*e ^ 1) as usize] += f;
                        if self.cap[*e as usize] <= EPS && back == path.len() {
                            back = i;
                        }
                    }
                    // Continue from the first full edge.
                    v = self.to[(path[back] ^ 1) as usize] as usize;
                    path.truncate(back);
                    continue;
                }
                let e = at[v];
                if e == NONE {
                    if v == source {
                        break;
                    }
                    level[v] = NONE;
                    let Some(last) = path.pop() else { break };
                    v = self.to[(last ^ 1) as usize] as usize;
                    at[v] = self.next[last as usize];
                    continue;
                }
                let t = self.to[e as usize] as usize;
                if self.cap[e as usize] > EPS && level[t] == level[v].wrapping_add(1) {
                    path.push(e);
                    v = t;
                } else {
                    at[v] = self.next[e as usize];
                }
            }
        }
    }
}

/// Selects one image for each pixel of the canvas. The seams follow pixels where the images are
/// equal, which a minimum graph cut finds. Returns one mask with the values 0 or 1 per image.
pub fn seams(images: &[Placed], w: usize, h: usize) -> Vec<Plane> {
    let f = (w.max(h)).div_ceil(420).max(1);
    let (sw, sh) = (w.div_ceil(f), h.div_ceil(f));
    // Small copies: encoded color and coverage. Only complete blocks count as covered.
    let small: Vec<([Plane; 3], Plane)> = images
        .iter()
        .map(|p| {
            let c = shrink(&p.on_canvas(&p.cover, w, h), f);
            let rgb = std::array::from_fn(|k| {
                let s = shrink(&p.on_canvas(&p.rgb[k], w, h), f);
                s.zip(&c, |v, c| if c > 0.5 { (v / c).max(0.0).sqrt() } else { 0.0 })
            });
            (rgb, c)
        })
        .collect();
    let mut label = vec![NONE; sw * sh];
    let mut order: Vec<usize> = (0..images.len()).collect();
    // The start is the image with the most pixels, then its neighbors by the size of the overlap.
    let area = |i: usize| small[i].1.data.iter().filter(|c| **c > 0.98).count();
    order.sort_by_key(|&i| std::cmp::Reverse(area(i)));
    while !order.is_empty() {
        let overlap = |i: usize| (0..sw * sh).filter(|&k| label[k] != NONE && small[i].1.data[k] > 0.98).count();
        let at =
            if label.iter().all(|l| *l == NONE) { 0 } else { (0..order.len()).max_by_key(|&k| (overlap(order[k]), order.len() - k)).unwrap_or(0) };
        let i = order.remove(at);
        let (rgb, cover) = &small[i];
        let covered = |k: usize| cover.data[k] > 0.98;
        let both: Vec<usize> = (0..sw * sh).filter(|&k| label[k] != NONE && covered(k)).collect();
        let mut keep = vec![false; sw * sh];
        if !both.is_empty() {
            let mut node = vec![NONE; sw * sh];
            both.iter().enumerate().for_each(|(n, &k)| node[k] = n as u32);
            let difference = |k: usize| -> f32 {
                let old = &small[label[k] as usize].0;
                0.004 + (0..3).map(|c| (old[c].data[k] - rgb[c].data[k]).abs()).sum::<f32>()
            };
            let (s, t) = (both.len(), both.len() + 1);
            let mut g = Flow::new(both.len() + 2);
            let hard = 1e6;
            let (mut has_old, mut has_new) = (false, false);
            for (n, &k) in both.iter().enumerate() {
                let (x, y) = (k % sw, k / sw);
                let (mut old, mut new) = (0.0, 0.0);
                let mut around = Vec::with_capacity(4);
                if x > 0 {
                    around.push(k - 1)
                }
                if x + 1 < sw {
                    around.push(k + 1)
                }
                if y > 0 {
                    around.push(k - sw)
                }
                if y + 1 < sh {
                    around.push(k + sw)
                }
                for q in around {
                    if node[q] != NONE {
                        if q > k {
                            let c = difference(k) + difference(q);
                            g.edge(n, node[q] as usize, c, c);
                        }
                    } else if label[q] != NONE {
                        old = hard;
                    } else if covered(q) {
                        new = hard;
                    }
                }
                has_old |= old > 0.0;
                has_new |= new > 0.0;
                if old > 0.0 || new > 0.0 {
                    g.edge(s, n, old, 0.0);
                    g.edge(n, t, new, 0.0);
                }
            }
            if has_old && has_new {
                let side = g.cut(s, t);
                both.iter().enumerate().for_each(|(n, &k)| keep[k] = side[n]);
            } else {
                // One image contains the other. The larger one is already on the canvas.
                both.iter().for_each(|&k| keep[k] = true);
            }
        }
        for k in 0..sw * sh {
            if covered(k) && !keep[k] {
                label[k] = i as u32;
            }
        }
    }
    // The large masks take the image with the largest interpolated weight at each pixel.
    let weights: Vec<Plane> = (0..images.len())
        .map(|i| {
            let m = Plane { w: sw, h: sh, data: label.iter().map(|l| if *l == i as u32 { 1.0 } else { 0.0 }).collect() };
            m.resized(sw * f, sh * f)
        })
        .collect();
    let covers: Vec<Plane> = images.iter().map(|p| p.on_canvas(&p.cover, w, h)).collect();
    let mut best = vec![NONE; w * h];
    best.par_chunks_mut(w.max(1)).enumerate().for_each(|(y, row)| {
        for (x, b) in row.iter_mut().enumerate() {
            let mut top = 0.0;
            for i in 0..images.len() {
                let c = covers[i].at(x, y);
                let v = c * (0.001 + weights[i].at(x, y));
                if v > top {
                    (top, *b) = (v, i as u32);
                }
            }
        }
    });
    (0..images.len())
        .map(|i| Plane { w, h, data: best.par_iter().with_min_len(8192).map(|b| if *b == i as u32 { 1.0 } else { 0.0 }).collect() })
        .collect()
}

/// Gives pixels without coverage the color of their neighborhood, so that a blur near the edge
/// of an image does not become dark.
pub fn extend(rgb: &mut [Plane; 3], cover: &Plane) {
    let levels = pyramid_levels(cover.w, cover.h, 2);
    let solid = cover.map(|c| if c >= 0.999 { 1.0 } else { 0.0 });
    let masks = gaussian_pyramid(solid.clone(), levels);
    rgb.par_iter_mut().for_each(|p| {
        let g = gaussian_pyramid(p.zip(&solid, |v, m| v * m), levels);
        let mut fill = g[levels - 1].zip(&masks[levels - 1], |v, m| if m > 1e-6 { v / m } else { 0.0 });
        for l in (0..levels - 1).rev() {
            let up = pyr_up(&fill, g[l].w, g[l].h);
            let mut next = Plane::new(g[l].w, g[l].h, 0.0);
            next.rows_mut(|y, row| {
                for (x, o) in row.iter_mut().enumerate() {
                    let m = masks[l].at(x, y);
                    let own = if m > 1e-6 { g[l].at(x, y) / m } else { 0.0 };
                    let t = (m * 2.0).min(1.0);
                    *o = own * t + up.at(x, y) * (1.0 - t);
                }
            });
            fill = next;
        }
        *p = p.zip(&fill, |a, _| a);
        p.data.par_iter_mut().zip(&fill.data).zip(&solid.data).with_min_len(8192).for_each(|((v, f), m)| {
            if *m < 1.0 {
                *v = *f;
            }
        });
    });
}

/// True when another image shares pixels with this one.
fn images_overlap(own: &Plane, count: &Plane) -> bool {
    own.data.par_iter().zip(&count.data).with_min_len(8192).any(|(a, n)| *a > 0.5 && *n > 1.5)
}

/// Joins images with multi-band blending (Burt and Adelson): wide transitions for smooth color
/// differences and narrow transitions for details. The colors become linear light again.
pub fn multiband(images: &mut [Placed], masks: &[Plane], w: usize, h: usize) -> ([Plane; 3], Plane) {
    let levels = pyramid_levels(w, h, 12).min(8);
    let sizes: Vec<(usize, usize)> = gaussian_pyramid(Plane::new(w, h, 0.0), levels).iter().map(|p| (p.w, p.h)).collect();
    let zero = || -> Vec<Plane> { sizes.iter().map(|s| Plane::new(s.0, s.1, 0.0)).collect() };
    let mut sum: [Vec<Plane>; 3] = std::array::from_fn(|_| zero());
    let mut weight = zero();
    let mut cover = Plane::new(w, h, 0.0);
    // The sum of all images shows what the other images contain outside of one image.
    let mut total: [Plane; 3] = std::array::from_fn(|_| Plane::new(w, h, 0.0));
    let mut count = Plane::new(w, h, 0.0);
    let canvas = |p: &Placed, k: usize| p.on_canvas(&p.rgb[k], w, h).map(|v| v.max(0.0).sqrt());
    let solid = |p: &Placed| p.on_canvas(&p.cover, w, h).map(|c| if c >= 0.999 { 1.0 } else { 0.0 });
    let add = |sum: &mut Plane, v: &Plane, m: &Plane| {
        sum.data.par_iter_mut().zip(v.data.par_iter().zip(&m.data)).with_min_len(8192).for_each(|(s, (v, m))| *s += v * m);
    };
    if images.len() > 1 {
        for p in images.iter() {
            let m = solid(p);
            (0..3).for_each(|k| add(&mut total[k], &canvas(p, k), &m));
            add(&mut count, &m, &m);
        }
    }
    for (p, m) in images.iter_mut().zip(masks) {
        // The canvas version needs a color everywhere, also outside of the image. There it gets the
        // content of the other images, moved to the brightness of this image. Then the blur of the
        // pyramid does not see the edge of the image.
        let c = p.on_canvas(&p.cover, w, h);
        let mut rgb: [Plane; 3] = std::array::from_fn(|k| canvas(p, k));
        let own = solid(p);
        let mut known = own.clone();
        if images_overlap(&own, &count) {
            let both = own.zip(&count, |a, n| if a > 0.5 && n > 1.5 { 1.0 } else { 0.0 });
            let mut offset: [Plane; 3] = std::array::from_fn(|k| {
                let mean = total[k].zip(&count, |t, n| t / (n - 1.0).max(1.0));
                let mut d = rgb[k].zip(&count, |v, n| v * (1.0 + 1.0 / (n - 1.0).max(1.0)));
                d.data.par_iter_mut().zip(mean.data.par_iter().zip(&both.data)).with_min_len(8192).for_each(|(d, (t, m))| *d = (*d - t) * m);
                d
            });
            extend(&mut offset, &both);
            for k in 0..3 {
                let others = total[k].zip(&count, |t, n| if n > 0.5 { t / n } else { 0.0 }).zip(&offset[k], |v, d| v + d);
                rgb[k].data.par_iter_mut().zip(others.data.par_iter().zip(&own.data)).with_min_len(8192).for_each(|(v, (o, m))| {
                    if *m < 0.5 {
                        *v = *o;
                    }
                });
            }
            known = own.zip(&count, |a, n| if a > 0.5 || n > 0.5 { 1.0 } else { 0.0 });
        }
        extend(&mut rgb, &known);
        cover.data.par_iter_mut().zip(&c.data).with_min_len(8192).for_each(|(a, b)| *a = a.max(*b));
        let g = gaussian_pyramid(m.clone(), levels);
        weight.iter_mut().zip(&g).for_each(|(s, g)| s.data.par_iter_mut().zip(&g.data).with_min_len(8192).for_each(|(a, b)| *a += b));
        sum.par_iter_mut().zip(rgb.par_iter_mut()).for_each(|(s, c)| {
            let l = laplacian_pyramid(std::mem::take(c), levels);
            for ((s, l), g) in s.iter_mut().zip(&l).zip(&g) {
                s.data.par_iter_mut().zip(l.data.par_iter().zip(&g.data)).with_min_len(8192).for_each(|(s, (l, g))| *s += l * g);
            }
        });
    }
    let out = sum.map(|mut s| {
        for (s, w) in s.iter_mut().zip(&weight) {
            s.data.par_iter_mut().zip(&w.data).with_min_len(8192).for_each(|(s, w)| *s = if *w > 1e-6 { *s / w } else { 0.0 });
        }
        super::plane::collapse(s).map(|v| v.max(0.0) * v.max(0.0))
    });
    (out, cover)
}

/// Finds one gain per image and color, and the common vignetting of the lens.
///
/// `radius(i, x, y)` is the distance from the center of image `i` for a canvas position, with 1
/// at the corner. The result holds gains in stops and the vignetting `v1 r^2 + v2 r^4` in stops.
pub fn compensate(images: &[Placed], w: usize, h: usize, vignette: bool, radius: impl Fn(usize, f64, f64) -> f64) -> (Vec<[f64; 3]>, [f64; 2]) {
    let n = images.len();
    let step = ((w * h) as f64 / 30_000.0).sqrt().ceil().max(1.0) as usize;
    // Pairs of samples: image i, image j, difference in stops, radius terms.
    let mut rows: Vec<(usize, usize, [f64; 3], [f64; 2])> = Vec::new();
    for y in (step / 2..h).step_by(step) {
        for x in (step / 2..w).step_by(step) {
            let mut seen: Vec<(usize, [f64; 3])> = Vec::new();
            for (i, p) in images.iter().enumerate() {
                if x < p.x + 2 || y < p.y + 2 || x + 2 >= p.x + p.cover.w || y + 2 >= p.y + p.cover.h {
                    continue;
                }
                let (u, v) = (x - p.x, y - p.y);
                if p.cover.at(u, v) < 1.0 {
                    continue;
                }
                // A mean of nine pixels is less sensitive to small errors of the position.
                let c: [f64; 3] = std::array::from_fn(|k| (0..9).map(|q| p.rgb[k].at(u + q % 3 - 1, v + q / 3 - 1) as f64).sum::<f64>() / 9.0);
                if c.iter().all(|v| (0.004..0.93).contains(v)) {
                    seen.push((i, c.map(f64::log2)));
                }
            }
            for a in 0..seen.len() {
                for b in a + 1..seen.len() {
                    let ((i, p), (j, q)) = (seen[a], seen[b]);
                    let (ri, rj) = (radius(i, x as f64, y as f64).powi(2), radius(j, x as f64, y as f64).powi(2));
                    rows.push((i, j, std::array::from_fn(|k| p[k] - q[k]), [ri - rj, ri * ri - rj * rj]));
                }
            }
        }
    }
    let size = 3 * n + 2;
    let mut v = vec![0.0; size];
    if rows.is_empty() {
        return (vec![[0.0; 3]; n], [0.0; 2]);
    }
    for round in 0..8 {
        let mut e = Normal::new(size);
        for (i, j, d, r) in &rows {
            for k in 0..3 {
                let err = d[k] + v[3 * i + k] - v[3 * j + k] + v[3 * n] * r[0] + v[3 * n + 1] * r[1];
                // Moving objects and edges are outliers.
                let w = if round == 0 { 1.0 } else { 1.0 / (1.0 + (err / 0.12).powi(2)) };
                let (a, b) = if vignette { (r[0], r[1]) } else { (0.0, 0.0) };
                e.add(&[3 * i + k, 3 * j + k, 3 * n, 3 * n + 1], &[1.0, -1.0, a, b], err, w);
            }
        }
        // The mean gain is 0, and unused values stay 0.
        let weight = rows.len() as f64 * 1e-3 / n as f64;
        for i in 0..size {
            let k = if i < 3 * n { weight } else { weight * 10.0 };
            e.jtj[i * size + i] += k + 1e-9;
            e.jtr[i] += k * v[i];
        }
        let Some(s) = solve(e.jtj, e.jtr) else { break };
        v.iter_mut().zip(&s).for_each(|(v, s)| *v -= s);
    }
    let gains = (0..n).map(|i| [v[3 * i], v[3 * i + 1], v[3 * i + 2]].map(|g| g.clamp(-4.0, 4.0))).collect();
    (gains, [v[3 * n].clamp(-1.0, 4.0), v[3 * n + 1].clamp(-4.0, 4.0)])
}

/// The largest rectangle in which all pixels are covered, as x, y, width and height.
pub fn largest_rectangle(cover: &Plane) -> (usize, usize, usize, usize) {
    let (w, h) = (cover.w, cover.h);
    let mut height = vec![0usize; w + 1];
    let mut best = (0, 0, 0, 0);
    for y in 0..h {
        for x in 0..w {
            height[x] = if cover.at(x, y) >= 0.999 { height[x] + 1 } else { 0 };
        }
        let mut stack: Vec<usize> = Vec::new();
        for x in 0..=w {
            while let Some(&t) = stack.last()
                && height[t] >= height[x]
            {
                stack.pop();
                let left = stack.last().map_or(0, |l| l + 1);
                let (rw, rh) = (x - left, height[t]);
                if rw * rh > best.2 * best.3 {
                    best = (left, y + 1 - rh, rw, rh);
                }
            }
            stack.push(x);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::photo::testkit::{Scene, psnr_planes};

    fn placed(x: usize, w: usize, h: usize, gain: f32) -> Placed {
        let rgb = Scene(4).planes(w, h, |u, v| (u + x as f64, v)).map(|p| p.map(|v| v * gain));
        Placed { x, y: 0, rgb, cover: Plane::new(w, h, 1.0) }
    }

    #[test]
    fn equal_images_join_without_a_visible_seam() {
        let mut v = vec![placed(0, 160, 120, 1.0), placed(100, 160, 120, 1.0)];
        let m = seams(&v, 260, 120);
        assert!((0..260 * 120).all(|i| m[0].data[i] + m[1].data[i] == 1.0));
        assert!(m[0].at(10, 60) == 1.0 && m[1].at(250, 60) == 1.0);
        let (rgb, cover) = multiband(&mut v, &m, 260, 120);
        let truth = Scene(4).planes(260, 120, |x, y| (x, y));
        assert!(psnr_planes(&rgb, &truth, 0) > 60.0, "{}", psnr_planes(&rgb, &truth, 0));
        assert!(cover.data.iter().all(|c| *c == 1.0));
    }

    #[test]
    fn the_cut_avoids_a_moving_object() {
        let mut v = vec![placed(0, 200, 100, 1.0), placed(60, 200, 100, 1.0)];
        // An object in the middle of the overlap exists only in the first image.
        for k in 0..3 {
            for y in 20..80 {
                for x in 110..140 {
                    v[0].rgb[k].data[y * 200 + x] = 1.0;
                }
            }
        }
        let m = seams(&v, 260, 100);
        // The object is complete or absent, but never cut.
        let part = (20..80).flat_map(|y| (110..140).map(move |x| (x, y))).filter(|&(x, y)| m[0].at(x, y) == 1.0).count() as f64 / 1800.0;
        assert!(part < 0.03 || part > 0.97, "{part}");
    }

    #[test]
    fn the_compensation_finds_gains_and_vignetting() {
        let mut v = vec![placed(0, 200, 140, 1.0), placed(90, 200, 140, 0.6), placed(180, 200, 140, 1.3)];
        let radius = |i: usize, x: f64, y: f64| ((x - 90.0 * i as f64 - 99.5).hypot(y - 69.5)) / 122.0;
        for (i, p) in v.iter_mut().enumerate() {
            for c in &mut p.rgb {
                for k in 0..c.data.len() {
                    let r = radius(i, (k % 200 + 90 * i) as f64, (k / 200) as f64);
                    c.data[k] *= 2.0f64.powf(-0.8 * r * r) as f32;
                }
            }
        }
        let (g, vig) = compensate(&v, 380, 140, true, radius);
        assert!((g[1][0] - g[0][0] - (1.0f64 / 0.6).log2()).abs() < 0.03, "{g:?}");
        assert!((g[2][1] - g[0][1] + 1.3f64.log2()).abs() < 0.03, "{g:?}");
        assert!((vig[0] + vig[1] - 0.8).abs() < 0.12, "{vig:?}");
    }

    #[test]
    fn the_largest_rectangle_is_exact() {
        let mut c = Plane::new(30, 20, 1.0);
        (0..20).for_each(|y| (0..y / 2).for_each(|x| c.data[y * 30 + x] = 0.0));
        let (x, y, w, h) = largest_rectangle(&c);
        let mut best = 0;
        for y0 in 0..20usize {
            for y1 in y0 + 1..=20 {
                best = best.max((y1 - y0) * (30 - (y1 - 1) / 2));
            }
        }
        assert_eq!(w * h, best);
        assert!((y..y + h).all(|b| (x..x + w).all(|a| c.at(a, b) == 1.0)));
        assert_eq!(largest_rectangle(&Plane::new(5, 5, 0.0)).2, 0);
    }

    #[test]
    fn extended_pixels_take_the_color_of_the_neighborhood() {
        let mut rgb: [Plane; 3] = std::array::from_fn(|_| Plane::from_fn(40, 40, |x, _| if x < 20 { 0.5 } else { 0.0 }));
        let cover = Plane::from_fn(40, 40, |x, _| if x < 20 { 1.0 } else { 0.0 });
        extend(&mut rgb, &cover);
        assert!(rgb[0].data.iter().all(|v| (*v - 0.5).abs() < 1e-3));
    }
}
