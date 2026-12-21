//! Divides an image into small regions of similar color, for the interactive tools.
//!
//! The regions are "waterpixels" (Machairas and others, 2015): a watershed of the gradient
//! that starts from one marker in each cell of a grid. The borders of the regions follow the
//! edges of the image, and all regions have a similar size. A calculation on about 10 000
//! regions takes a few milliseconds, also for a large image.

use std::sync::Arc;

use rayon::prelude::*;

use super::lab::{distance2, lab};
use crate::rt_core::raster::Surface;

/// Number of values that describe a region: L*, a*, b* and the contrast of the texture.
pub const FEATURES: usize = 4;

/// Largest number of pixels of the working image.
const WORK_PIXELS: usize = 600_000;
/// Size of the grid cells in working pixels.
const CELL: usize = 7;

#[derive(Clone, Copy, Debug, Default)]
pub struct Region {
    pub feature: [f32; FEATURES],
    /// Number of working pixels.
    pub size: u32,
    /// Center in working pixels.
    pub x: f32,
    pub y: f32,
}

/// The common border of two regions.
#[derive(Clone, Copy, Debug)]
pub struct Border {
    pub a: u32,
    pub b: u32,
    /// Number of pixel sides.
    pub length: f32,
    /// Mean gradient on the border in units of the L*a*b* distance.
    pub gradient: f32,
}

pub struct RegionMap {
    /// Size of the working image.
    pub w: usize,
    pub h: usize,
    /// Document pixels for each working pixel.
    pub scale: usize,
    /// The region of each working pixel.
    pub label: Vec<u32>,
    pub regions: Vec<Region>,
    pub borders: Vec<Border>,
    /// For each region: its first position in `links`. The last value is the length.
    pub starts: Vec<u32>,
    /// The borders of all regions: index of the neighbour and index of the border.
    pub links: Vec<(u32, u32)>,
    /// The mean gradient of all borders.
    pub mean_gradient: f32,
    pub image: Arc<Surface>,
}

impl RegionMap {
    pub fn new(image: Arc<Surface>) -> Self {
        let pixels = image.w as usize * image.h as usize;
        let scale = ((pixels as f64 / WORK_PIXELS as f64).sqrt().ceil() as usize).max(1);
        let (w, h) = ((image.w as usize).div_ceil(scale), (image.h as usize).div_ceil(scale));
        let color = shrink(&image, scale, w, h);
        let soft = blur3(&color, w, h);
        let gradient = gradient(&soft, w, h);
        let label = watershed(&soft, &gradient, w, h);
        let texture = texture(&color, w, h);
        let count = label.iter().map(|&l| l as usize + 1).max().unwrap_or(0);
        let mut sums = vec![([0.0f64; FEATURES + 2], 0u32); count];
        for (i, &l) in label.iter().enumerate() {
            let (s, n) = &mut sums[l as usize];
            for (s, v) in s.iter_mut().zip([color[i][0], color[i][1], color[i][2], texture[i], (i % w) as f32 + 0.5, (i / w) as f32 + 0.5]) {
                *s += v as f64;
            }
            *n += 1;
        }
        let regions: Vec<Region> = sums
            .iter()
            .map(|(s, n)| {
                let m = |k: usize| (s[k] / (*n).max(1) as f64) as f32;
                Region { feature: std::array::from_fn(m), size: *n, x: m(FEATURES), y: m(FEATURES + 1) }
            })
            .collect();
        let borders = borders(&label, &gradient, w, h);
        let (starts, links) = links(&borders, count);
        let (sum, length) = borders.iter().fold((0.0f64, 0.0f64), |a, b| (a.0 + (b.gradient * b.length) as f64, a.1 + b.length as f64));
        let mean_gradient = if length > 0.0 { (sum / length) as f32 } else { 0.0 };
        Self { w, h, scale, label, regions, borders, starts, links, mean_gradient, image }
    }

    pub fn neighbours(&self, r: usize) -> &[(u32, u32)] {
        &self.links[self.starts[r] as usize..self.starts[r + 1] as usize]
    }
}

/// The mean color of each block of `scale` x `scale` pixels in L*a*b*. Transparent pixels are
/// mixed with a middle gray, so the edge of the transparent area is an edge.
fn shrink(img: &Surface, scale: usize, w: usize, h: usize) -> Vec<[f32; 3]> {
    let (iw, ih) = (img.w as usize, img.h as usize);
    let mut out = vec![[0.0f32; 3]; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, v) in row.iter_mut().enumerate() {
            let (mut sum, mut n) = ([0u32; 4], 0u32);
            for sy in y * scale..((y + 1) * scale).min(ih) {
                for p in img.data[(sy * iw + x * scale) * 4..(sy * iw + ((x + 1) * scale).min(iw)) * 4].chunks_exact(4) {
                    let a = p[3] as u32;
                    for (s, &c) in sum.iter_mut().zip(&p[..3]) {
                        *s += c as u32 * a + 128 * (255 - a);
                    }
                    n += 255;
                }
            }
            let m = |s: u32| ((s + n / 2) / n.max(1)) as u8;
            *v = lab(m(sum[0]), m(sum[1]), m(sum[2]));
        }
    });
    out
}

/// A small blur with the weights 1, 2, 1 in both directions.
pub fn blur3(src: &[[f32; 3]], w: usize, h: usize) -> Vec<[f32; 3]> {
    let mut out = vec![[0.0f32; 3]; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let line = |y: usize| &src[y * w..(y + 1) * w];
        let (a, b, c) = (line(y.saturating_sub(1)), line(y), line((y + 1).min(h - 1)));
        let column = |x: usize, k: usize| a[x][k] + 2.0 * b[x][k] + c[x][k];
        for (x, v) in row.iter_mut().enumerate() {
            let (l, r) = (x.saturating_sub(1), (x + 1).min(w - 1));
            for (k, v) in v.iter_mut().enumerate() {
                *v = (column(l, k) + 2.0 * column(x, k) + column(r, k)) / 16.0;
            }
        }
    });
    out
}

/// The length of the color gradient at each pixel.
pub fn gradient(src: &[[f32; 3]], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let line = |y: usize| &src[y * w..(y + 1) * w];
        let (a, b, c) = (line(y.saturating_sub(1)), line(y), line((y + 1).min(h - 1)));
        for (x, v) in row.iter_mut().enumerate() {
            let (l, r) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let mut sum = 0.0;
            for k in 0..3 {
                sum += (b[r][k] - b[l][k]).powi(2) + (c[x][k] - a[x][k]).powi(2);
            }
            *v = sum.sqrt();
        }
    });
    out
}

/// The standard deviation of L* in the 5 x 5 pixels around each pixel.
fn texture(color: &[[f32; 3]], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let rows: Vec<&[[f32; 3]]> = (0..5).map(|j| (y + j).saturating_sub(2).min(h - 1)).map(|y| &color[y * w..(y + 1) * w]).collect();
        // Sums of the columns, so each pixel needs only five additions.
        let columns: Vec<(f32, f32)> = (0..w).map(|x| rows.iter().fold((0.0, 0.0), |s, r| (s.0 + r[x][0], s.1 + r[x][0] * r[x][0]))).collect();
        for (x, v) in row.iter_mut().enumerate() {
            let (mut s, mut q) = (0.0, 0.0);
            for i in 0..5 {
                let c = columns[(x + i).saturating_sub(2).min(w - 1)];
                s += c.0;
                q += c.1;
            }
            *v = (q / 25.0 - (s / 25.0) * (s / 25.0)).max(0.0).sqrt();
        }
    });
    out
}

const FREE: u32 = u32::MAX;

/// Floods the image from one marker in each grid cell. All pixels get a region.
///
/// The level of a step is the difference between the two pixels. The gradient of a pixel has
/// the same value on both sides of an edge, so it does not tell where the edge is.
fn watershed(color: &[[f32; 3]], gradient: &[f32], w: usize, h: usize) -> Vec<u32> {
    let (cw, ch) = (w.div_ceil(CELL), h.div_ceil(CELL));
    let mut label = vec![FREE; w * h];
    const LEVELS: usize = 1024;
    let mut lists: Vec<Vec<(u32, u32)>> = vec![Vec::new(); LEVELS];
    // The distance to the marker is a part of the level. So the regions are compact in areas
    // without edges.
    let mut centers = Vec::with_capacity(cw * ch);
    for cy in 0..ch {
        for cx in 0..cw {
            let (x0, y0) = (cx * CELL, cy * CELL);
            let (x1, y1) = ((x0 + CELL).min(w), (y0 + CELL).min(h));
            // The marker is not at the border of the cell, if the cell is complete.
            let inner = |a: usize, b: usize| if b - a > 3 { (a + 1, b - 1) } else { (a, b) };
            let ((x0, x1), (y0, y1)) = (inner(x0, x1), inner(y0, y1));
            let (mx, my) = ((x0 + x1) as f32 / 2.0, (y0 + y1) as f32 / 2.0);
            let mut best = (f32::MAX, x0, y0);
            for y in y0..y1 {
                for x in x0..x1 {
                    let d = (x as f32 + 0.5 - mx).abs().max((y as f32 + 0.5 - my).abs());
                    let v = gradient[y * w + x] + 0.05 * d;
                    if v < best.0 {
                        best = (v, x, y);
                    }
                }
            }
            let id = centers.len() as u32;
            centers.push((best.1 as f32, best.2 as f32));
            lists[0].push(((best.2 * w + best.1) as u32, id));
        }
    }
    let mut level = 0;
    while level < LEVELS {
        let Some((i, id)) = lists[level].pop() else {
            level += 1;
            continue;
        };
        let i = i as usize;
        if label[i] != FREE {
            continue;
        }
        label[i] = id;
        let (x, y) = (i % w, i / w);
        let center = centers[id as usize];
        let mut push = |n: usize, nx: usize, ny: usize| {
            if label[n] == FREE {
                let d = (nx as f32 - center.0).hypot(ny as f32 - center.1);
                let l = (distance2(color[i], color[n]).sqrt() * 16.0 + d * 1.5) as usize;
                lists[l.clamp(level, LEVELS - 1)].push((n as u32, id));
            }
        };
        if x > 0 {
            push(i - 1, x - 1, y);
        }
        if x + 1 < w {
            push(i + 1, x + 1, y);
        }
        if y > 0 {
            push(i - w, x, y - 1);
        }
        if y + 1 < h {
            push(i + w, x, y + 1);
        }
    }
    // A cell can lose its marker to a neighbour. Then its number has no pixels. Remove it.
    let mut used = vec![FREE; centers.len()];
    let mut next = 0;
    for l in &mut label {
        let u = &mut used[*l as usize];
        if *u == FREE {
            *u = next;
            next += 1;
        }
        *l = *u;
    }
    label
}

fn borders(label: &[u32], gradient: &[f32], w: usize, h: usize) -> Vec<Border> {
    let mut sides: Vec<(u64, f32)> = (0..h)
        .into_par_iter()
        .flat_map_iter(|y| {
            let row = y * w;
            (0..w).flat_map(move |x| {
                let i = row + x;
                let side = move |n: usize| {
                    let (a, b) = (label[i].min(label[n]) as u64, label[i].max(label[n]) as u64);
                    (a != b).then(|| (a << 32 | b, gradient[i].max(gradient[n])))
                };
                let right = if x + 1 < w { side(i + 1) } else { None };
                let below = if y + 1 < h { side(i + w) } else { None };
                right.into_iter().chain(below)
            })
        })
        .collect();
    sides.par_sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut out: Vec<Border> = Vec::new();
    for (key, g) in sides {
        let (a, b) = ((key >> 32) as u32, key as u32);
        match out.last_mut() {
            Some(l) if l.a == a && l.b == b => {
                l.length += 1.0;
                l.gradient += g;
            }
            _ => out.push(Border { a, b, length: 1.0, gradient: g }),
        }
    }
    out.iter_mut().for_each(|b| b.gradient /= b.length);
    out
}

fn links(borders: &[Border], count: usize) -> (Vec<u32>, Vec<(u32, u32)>) {
    let mut starts = vec![0u32; count + 1];
    for b in borders {
        starts[b.a as usize + 1] += 1;
        starts[b.b as usize + 1] += 1;
    }
    for i in 0..count {
        starts[i + 1] += starts[i];
    }
    let mut at = starts.clone();
    let mut links = vec![(0, 0); borders.len() * 2];
    for (i, b) in borders.iter().enumerate() {
        for (from, to) in [(b.a, b.b), (b.b, b.a)] {
            links[at[from as usize] as usize] = (to, i as u32);
            at[from as usize] += 1;
        }
    }
    (starts, links)
}

/// A density in the space of the features: a sum of normal distributions.
#[derive(Clone, Debug, Default)]
pub struct Mixture {
    parts: Vec<Part>,
}

#[derive(Clone, Copy, Debug)]
struct Part {
    mean: [f32; FEATURES],
    /// 1 / (2 variance)
    precision: [f32; FEATURES],
    /// Logarithm of the weight and of the normalization.
    log: f32,
}

impl Mixture {
    /// Fits `k` distributions to weighted samples. `floor` is the smallest standard deviation.
    pub fn fit(samples: &[([f32; FEATURES], f32)], k: usize, floor: f32) -> Self {
        let total: f32 = samples.iter().map(|s| s.1).sum();
        if samples.is_empty() || total <= 0.0 {
            return Self::default();
        }
        let d2 = |a: &[f32; FEATURES], b: &[f32; FEATURES]| a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum::<f32>();
        let mut mean = [0.0f32; FEATURES];
        for (f, w) in samples {
            mean.iter_mut().zip(f).for_each(|(m, v)| *m += v * w / total);
        }
        // The first centers are far from each other, so the result does not use random numbers.
        let far = |from: &dyn Fn(&[f32; FEATURES]) -> f32| {
            samples.iter().map(|(f, w)| (from(f) * w.sqrt(), f)).max_by(|a, b| a.0.total_cmp(&b.0)).map(|(d, f)| (d, *f))
        };
        let mut centers = vec![mean];
        while centers.len() < k {
            match far(&|f| centers.iter().map(|c| d2(c, f)).fold(f32::MAX, f32::min)) {
                Some((d, f)) if d > floor * floor => centers.push(f),
                _ => break,
            }
        }
        let nearest = |centers: &[[f32; FEATURES]], f: &[f32; FEATURES]| {
            (0..centers.len()).min_by(|&a, &b| d2(&centers[a], f).total_cmp(&d2(&centers[b], f))).unwrap_or(0)
        };
        for _ in 0..8 {
            let mut sums = vec![([0.0f32; FEATURES], 0.0f32); centers.len()];
            for (f, w) in samples {
                let s = &mut sums[nearest(&centers, f)];
                s.0.iter_mut().zip(f).for_each(|(s, v)| *s += v * w);
                s.1 += w;
            }
            for (c, (s, n)) in centers.iter_mut().zip(&sums) {
                if *n > 0.0 {
                    *c = s.map(|v| v / n);
                }
            }
        }
        let mut sums = vec![([0.0f32; FEATURES], 0.0f32); centers.len()];
        for (f, w) in samples {
            let i = nearest(&centers, f);
            for ((s, v), c) in sums[i].0.iter_mut().zip(f).zip(&centers[i]) {
                *s += (v - c) * (v - c) * w;
            }
            sums[i].1 += w;
        }
        let parts = centers
            .iter()
            .zip(&sums)
            .filter(|(_, (_, n))| *n > 0.0)
            .map(|(&mean, (s, n))| {
                let variance = s.map(|v| v / n + floor * floor);
                let log = (n / total).ln() - 0.5 * variance.iter().map(|v| v.ln()).sum::<f32>();
                Part { mean, precision: variance.map(|v| 0.5 / v), log }
            })
            .collect();
        Self { parts }
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// The logarithm of the density, without the constant factor.
    pub fn log_density(&self, f: &[f32; FEATURES]) -> f32 {
        let mut best = f32::NEG_INFINITY;
        let mut sum = 0.0f32;
        for p in &self.parts {
            let e: f32 = p.mean.iter().zip(f).zip(&p.precision).map(|((m, v), k)| (v - m) * (v - m) * k).sum();
            let l = p.log - e;
            if l > best {
                sum = 1.0 + sum * (best - l).exp();
                best = l;
            } else {
                sum += (l - best).exp();
            }
        }
        best + sum.max(1.0).ln()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::studio5::select::distance::test_noise;

    #[test]
    fn regions_follow_the_edges_and_cover_the_image() {
        let mut img = Surface::blank(300, 200);
        let noise = test_noise(300 * 200, 3);
        for y in 0..200u32 {
            for x in 0..300u32 {
                let n = (noise[(y * 300 + x) as usize] % 9) as u8;
                let c = if (x as i32 - 150).pow(2) + (y as i32 - 100).pow(2) < 3600 { [180, 60, 50] } else { [60, 90, 120] };
                img.set_pixel(x, y, Rgba8::new(c[0] + n, c[1] + n, c[2] + n, 255));
            }
        }
        let map = RegionMap::new(Arc::new(img));
        assert_eq!((map.scale, map.w, map.h), (1, 300, 200));
        let total: u32 = map.regions.iter().map(|r| r.size).sum();
        assert_eq!(total, 60_000);
        let mean = 60_000.0 / map.regions.len() as f32;
        assert!((40.0..70.0).contains(&mean), "mean size {mean}");
        // Almost no region has pixels on both sides of the circle.
        let mut inside = vec![0u32; map.regions.len()];
        for (i, &l) in map.label.iter().enumerate() {
            let (x, y) = ((i % 300) as i32, (i / 300) as i32);
            inside[l as usize] += ((x - 150).pow(2) + (y - 100).pow(2) < 3600) as u32;
        }
        let mixed: u32 = inside.iter().zip(&map.regions).map(|(&n, r)| n.min(r.size - n)).sum();
        assert!(mixed < 160, "{mixed} pixels are in the wrong region, at an edge of 377 pixels");
        // Each border is in the lists of both regions.
        for (i, b) in map.borders.iter().enumerate() {
            for (from, to) in [(b.a, b.b), (b.b, b.a)] {
                assert!(map.neighbours(from as usize).contains(&(to, i as u32)));
            }
        }
    }

    #[test]
    fn a_large_image_has_a_smaller_working_image() {
        let map = RegionMap::new(Arc::new(Surface::new(1501, 1001, Rgba8::white())));
        assert_eq!((map.scale, map.w, map.h), (2, 751, 501));
        assert!(map.regions.len() > 5000 && map.regions.len() < 9000);
        for (w, h) in [(1, 1), (1, 40), (40, 1), (8, 8)] {
            let map = RegionMap::new(Arc::new(Surface::blank(w, h)));
            assert_eq!(map.regions.iter().map(|r| r.size).sum::<u32>(), w * h);
        }
    }

    #[test]
    fn a_mixture_has_a_high_density_at_its_samples() {
        let samples: Vec<([f32; FEATURES], f32)> =
            (0..100).map(|i| (if i % 2 == 0 { [20.0 + (i % 7) as f32, 0.0, 0.0, 1.0] } else { [80.0, 40.0, (i % 5) as f32, 4.0] }, 1.0)).collect();
        let m = Mixture::fit(&samples, 4, 1.5);
        let at = |f| m.log_density(&f);
        assert!(at([23.0, 0.0, 0.0, 1.0]) > at([50.0, 20.0, 0.0, 2.0]) + 20.0);
        assert!(at([80.0, 40.0, 2.0, 4.0]) > at([80.0, 0.0, 2.0, 4.0]) + 20.0);
        assert!(Mixture::fit(&[], 3, 1.0).is_empty());
        assert_eq!(Mixture::default().log_density(&[0.0; 4]), f32::NEG_INFINITY);
    }
}
