//! From pixels to curves: contours of a mask, color quantization and image trace.

use rayon::prelude::*;

use super::boolean::{boolean, unite};
use super::fit::{find_corners, fit_with_corners};
use super::geom::{Pt, pt};
use super::path::{FillRule, Path, PathOp, Subpath};
use crate::rt_core::raster::Surface;

/// The closed contours of a grid of values at the level 0.5. `value(x, y)` gives 0..1 for each
/// pixel. The area with larger values is on the left side of each contour.
pub fn contours(w: usize, h: usize, value: &(dyn Fn(usize, usize) -> f32 + Sync)) -> Vec<Vec<Pt>> {
    // The samples are the pixel centers. One row and column outside the image has the value 0.
    let (gw, gh) = (w + 2, h + 2);
    let mut grid = vec![0.0f32; gw * gh];
    grid.par_chunks_mut(gw).enumerate().skip(1).take(h).for_each(|(y, row)| {
        for x in 0..w {
            row[x + 1] = value(x, y - 1);
        }
    });
    const NONE: u32 = u32::MAX;
    // Two edges belong to each sample: the edge to the right and the edge down.
    let mut next = vec![NONE; gw * gh * 2];
    for y in 0..gh - 1 {
        for x in 0..gw - 1 {
            let i = y * gw + x;
            let v = [grid[i], grid[i + 1], grid[i + gw + 1], grid[i + gw]];
            let inside = v.map(|v| v > 0.5);
            if inside == [true; 4] || inside == [false; 4] {
                continue;
            }
            let edges = [i * 2, (i + 1) * 2 + 1, (i + gw) * 2, i * 2 + 1];
            // Clockwise around the cell, an edge leaves the area or enters it.
            let connected = v.iter().sum::<f32>() * 0.25 > 0.5;
            for k in 0..4 {
                if inside[k] && !inside[(k + 1) % 4] {
                    let step = if connected { [1, 2, 3] } else { [3, 2, 1] };
                    if let Some(s) = step.into_iter().find(|s| {
                        let e = (k + s) % 4;
                        !inside[e] && inside[(e + 1) % 4]
                    }) {
                        next[edges[k]] = edges[(k + s) % 4] as u32;
                    }
                }
            }
        }
    }
    let position = |e: usize| {
        let i = e / 2;
        let k = if e % 2 == 0 { i + 1 } else { i + gw };
        let t = ((0.5 - grid[i]) / (grid[k] - grid[i])) as f64;
        let (x, y) = ((i % gw) as f64 - 0.5, (i / gw) as f64 - 0.5);
        if e % 2 == 0 { pt(x + t, y) } else { pt(x, y + t) }
    };
    let mut out = Vec::new();
    for start in 0..next.len() {
        if next[start] == NONE {
            continue;
        }
        let mut points = Vec::new();
        let mut e = start;
        while next[e] != NONE {
            points.push(position(e));
            e = std::mem::replace(&mut next[e], NONE) as usize;
        }
        out.push(points);
    }
    out
}

/// Contours cut each right corner of a pixel shape by half a pixel. This puts the corner back
/// where two straight sides of at least `reach` pixels meet.
fn sharpen(points: &[Pt], reach: f64) -> Vec<Pt> {
    let n = points.len();
    if n < 6 {
        return points.to_vec();
    }
    // The length of the straight axis-parallel run that ends at `i`, in the direction `step`.
    let run = |i: usize, step: usize| {
        let q = points[(i + step) % n];
        let horizontal = q.y == points[i].y;
        if !horizontal && q.x != points[i].x {
            return (0.0, false);
        }
        let mut k = i;
        let mut length = 0.0;
        for _ in 0..n {
            let next = (k + step) % n;
            let same = if horizontal { points[next].y == points[i].y } else { points[next].x == points[i].x };
            if !same || length >= reach {
                break;
            }
            length = points[next].dist(points[i]);
            k = next;
        }
        (length, horizontal)
    };
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (a, b) = (points[i], points[(i + 1) % n]);
        out.push(a);
        if a.x != b.x && a.y != b.y {
            let ((la, ha), (lb, hb)) = (run(i, n - 1), run((i + 1) % n, 1));
            if la >= reach && lb >= reach && ha != hb {
                out.push(if ha { pt(b.x, a.y) } else { pt(a.x, b.y) });
            }
        }
    }
    out
}

/// Fits a path to contours. `tolerance` is in pixels. `corner_angle` is the smallest change of
/// direction in degrees that makes a corner.
pub fn fit_contours(list: &[Vec<Pt>], tolerance: f64, corner_angle: f64, smallest_area: f64) -> Path {
    let subpaths: Vec<Subpath> = list
        .par_iter()
        .filter_map(|c| {
            let area: f64 = (0..c.len()).map(|i| c[i].cross(c[(i + 1) % c.len()])).sum::<f64>() * 0.5;
            if area.abs() < smallest_area || c.len() < 3 {
                return None;
            }
            let points = sharpen(c, 3.0);
            let corners = find_corners(&points, true, corner_angle, 2.0f64.max(tolerance * 2.0));
            let curves = fit_with_corners(&points, true, &corners, tolerance.max(0.05));
            let flat: Vec<_> = curves
                .into_iter()
                .map(|c| if c.flatness() < 0.02 && !c.is_line() { super::geom::Cubic::line(c.p0, c.p3) } else { c })
                .collect();
            (flat.len() > 1).then(|| Subpath::from_curves(&flat, true))
        })
        .collect();
    let mut p = Path { subpaths, rule: FillRule::NonZero };
    if let Some(s) = p.subpaths.first_mut() {
        s.op = Some(PathOp::Combine);
    }
    p
}

#[derive(Clone, Debug)]
pub struct TraceOptions {
    pub colors: usize,
    /// Largest distance between the image contour and the curves, in pixels.
    pub tolerance: f64,
    pub corner_angle: f64,
    /// Areas below this number of pixels disappear.
    pub noise: f64,
    /// Each color covers only its own area. Otherwise the colors lie on top of each other.
    pub abutting: bool,
    pub ignore_white: bool,
}

impl Default for TraceOptions {
    fn default() -> Self {
        Self { colors: 6, tolerance: 0.8, corner_angle: 50.0, noise: 12.0, abutting: false, ignore_white: false }
    }
}

/// The colors and shapes of an image, from the lowest to the highest.
pub fn trace(image: &Surface, o: &TraceOptions) -> Result<Vec<([u8; 4], Path)>, String> {
    let (w, h) = (image.w as usize, image.h as usize);
    if image.data.len() < w * h * 4 {
        return Err("The image has no pixels".into());
    }
    let palette = palette(&image.data, o.colors.clamp(1, 256));
    if palette.is_empty() {
        return Err("The image is transparent, so it has nothing to trace".into());
    }
    let nearest = |p: &[u8]| -> u16 {
        if p[3] < 128 {
            return u16::MAX;
        }
        let d = |c: &[u8; 3]| (0..3).map(|i| (c[i] as i32 - p[i] as i32).pow(2)).sum::<i32>();
        (0..palette.len()).min_by_key(|&i| d(&palette[i])).unwrap_or(0) as u16
    };
    let mut labels = vec![0u16; w * h];
    labels.par_iter_mut().zip(image.data.par_chunks_exact(4)).for_each(|(l, p)| *l = nearest(p));
    despeckle(&mut labels, w, h, o.noise);
    // The color with the largest area is the lowest one.
    let mut count = vec![0usize; palette.len()];
    for &l in &labels {
        if let Some(c) = count.get_mut(l as usize) {
            *c += 1;
        }
    }
    let mut order: Vec<usize> = (0..palette.len()).filter(|&i| count[i] > 0).collect();
    if o.ignore_white {
        order.retain(|&i| palette[i].iter().any(|&v| v < 250));
    }
    order.sort_by_key(|&i| (std::cmp::Reverse(count[i]), i));
    let mut rank = vec![usize::MAX; palette.len()];
    for (r, &i) in order.iter().enumerate() {
        rank[i] = r;
    }
    // Each level covers its own color and all higher colors. So no gap shows between two
    // colors, because both share the contour of the higher color.
    let stacked: Vec<Path> = (0..order.len())
        .into_par_iter()
        .map(|r| {
            let value = |x: usize, y: usize| match rank.get(labels[y * w + x] as usize) {
                Some(&k) if k != usize::MAX && k >= r => 1.0,
                _ => 0.0,
            };
            fit_contours(&contours(w, h, &value), o.tolerance, o.corner_angle, o.noise * 0.5)
        })
        .collect();
    let mut out = Vec::new();
    for (r, path) in stacked.iter().enumerate() {
        let c = palette[order[r]];
        let path = match stacked.get(r + 1) {
            Some(above) if o.abutting => boolean(path, above, PathOp::Subtract)?,
            _ => unite(path)?,
        };
        if !path.is_empty() {
            out.push(([c[0], c[1], c[2], 255], path));
        }
    }
    Ok(out)
}

/// Gives small connected areas the label that surrounds them most.
fn despeckle(labels: &mut [u16], w: usize, h: usize, noise: f64) {
    if noise < 1.0 {
        return;
    }
    let mut seen = vec![false; labels.len()];
    let mut area = Vec::new();
    for start in 0..labels.len() {
        if seen[start] {
            continue;
        }
        let own = labels[start];
        area.clear();
        area.push(start);
        seen[start] = true;
        let mut border: Vec<(u16, u32)> = Vec::new();
        let mut i = 0;
        while i < area.len() {
            let k = area[i];
            i += 1;
            let (x, y) = (k % w, k / w);
            let around = [(x > 0).then(|| k - 1), (x + 1 < w).then(|| k + 1), (y > 0).then(|| k - w), (y + 1 < h).then(|| k + w)];
            for n in around.into_iter().flatten() {
                if labels[n] == own {
                    if !seen[n] {
                        seen[n] = true;
                        area.push(n);
                    }
                } else if (area.len() as f64) < noise * 4.0 {
                    match border.iter_mut().find(|b| b.0 == labels[n]) {
                        Some(b) => b.1 += 1,
                        None => border.push((labels[n], 1)),
                    }
                }
            }
        }
        if (area.len() as f64) < noise {
            if let Some(&(l, _)) = border.iter().max_by_key(|b| (b.1, std::cmp::Reverse(b.0))) {
                for &k in &area {
                    labels[k] = l;
                }
            }
        }
    }
}

/// Finds the main colors: median cut on a histogram, then k-means steps.
pub fn palette(data: &[u8], colors: usize) -> Vec<[u8; 3]> {
    // 5 bits for each channel, with the sum of the exact colors in each cell.
    let mut cells = vec![[0u64; 4]; 32 * 32 * 32];
    for p in data.chunks_exact(4).filter(|p| p[3] >= 128) {
        let c = &mut cells[(p[0] as usize >> 3) << 10 | (p[1] as usize >> 3) << 5 | p[2] as usize >> 3];
        for i in 0..3 {
            c[i] += p[i] as u64;
        }
        c[3] += 1;
    }
    let mut list: Vec<([f64; 3], f64)> = cells
        .iter()
        .filter(|c| c[3] > 0)
        .map(|c| ([0, 1, 2].map(|i| c[i] as f64 / c[3] as f64), c[3] as f64))
        .collect();
    if list.is_empty() {
        return Vec::new();
    }
    let mut boxes: Vec<(usize, usize)> = vec![(0, list.len())];
    let spread = |l: &[([f64; 3], f64)]| {
        let n: f64 = l.iter().map(|c| c.1).sum();
        let mut best = (0.0, 0);
        for i in 0..3 {
            let m = l.iter().map(|c| c.0[i] * c.1).sum::<f64>() / n;
            let v = l.iter().map(|c| (c.0[i] - m).powi(2) * c.1).sum::<f64>();
            if v > best.0 {
                best = (v, i);
            }
        }
        best
    };
    while boxes.len() < colors {
        let Some((k, (v, axis))) = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.1 - b.0 > 1)
            .map(|(k, b)| (k, spread(&list[b.0..b.1])))
            .max_by(|a, b| a.1.0.total_cmp(&b.1.0).then(b.0.cmp(&a.0)))
        else {
            break;
        };
        if v <= 1.0 {
            break;
        }
        let (a, b) = boxes[k];
        list[a..b].sort_by(|x, y| x.0[axis].total_cmp(&y.0[axis]));
        // Split at the mean, which separates two flat colors better than the median.
        let n: f64 = list[a..b].iter().map(|c| c.1).sum();
        let mean = list[a..b].iter().map(|c| c.0[axis] * c.1).sum::<f64>() / n;
        let m = a + list[a..b].partition_point(|c| c.0[axis] <= mean).clamp(1, b - a - 1);
        boxes[k] = (a, m);
        boxes.push((m, b));
    }
    let mean = |l: &mut dyn Iterator<Item = &([f64; 3], f64)>| {
        let mut s = [0.0; 4];
        for c in l {
            for i in 0..3 {
                s[i] += c.0[i] * c.1;
            }
            s[3] += c.1;
        }
        (s[3] > 0.0).then(|| [s[0] / s[3], s[1] / s[3], s[2] / s[3]])
    };
    let mut centers: Vec<[f64; 3]> = boxes.iter().filter_map(|b| mean(&mut list[b.0..b.1].iter())).collect();
    for _ in 0..8 {
        let owner: Vec<usize> = list
            .iter()
            .map(|c| {
                let d = |k: &[f64; 3]| (0..3).map(|i| (k[i] - c.0[i]).powi(2)).sum::<f64>();
                (0..centers.len()).min_by(|&a, &b| d(&centers[a]).total_cmp(&d(&centers[b]))).unwrap_or(0)
            })
            .collect();
        for (k, c) in centers.iter_mut().enumerate() {
            if let Some(m) = mean(&mut list.iter().zip(&owner).filter(|x| *x.1 == k).map(|x| x.0)) {
                *c = m;
            }
        }
    }
    let mut out: Vec<[u8; 3]> = centers.iter().map(|c| c.map(|v| v.round().clamp(0.0, 255.0) as u8)).collect();
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn mask_value(p: &Path, n: u32) -> Vec<f32> {
        p.mask(n, n).data.iter().map(|&v| v as f32 / 255.0).collect()
    }

    #[test]
    fn a_rectangle_gives_four_exact_corners() {
        let v = mask_value(&Path::rect(10.0, 20.0, 60.0, 30.0), 100);
        let c = contours(100, 100, &|x, y| v[y * 100 + x]);
        assert_eq!(c.len(), 1);
        let p = fit_contours(&c, 0.5, 45.0, 0.0);
        assert_eq!(p.anchor_count(), 4, "{}", p.to_svg(2, false));
        assert_eq!(p.bounds(), Path::rect(10.0, 20.0, 60.0, 30.0).bounds());
        assert_eq!(p.subpaths[0].area(), 1800.0);
    }

    #[test]
    fn a_ring_gives_two_contours_with_few_points() {
        let ring = boolean(&Path::ellipse(pt(50.0, 50.0), 40.0, 40.0), &Path::ellipse(pt(50.0, 50.0), 20.0, 20.0), PathOp::Subtract).unwrap();
        let v = mask_value(&ring, 100);
        let p = fit_contours(&contours(100, 100, &|x, y| v[y * 100 + x]), 0.5, 45.0, 0.0);
        assert_eq!(p.subpaths.len(), 2);
        assert!(p.anchor_count() <= 18, "{}", p.anchor_count());
        let area: f64 = p.subpaths.iter().map(Subpath::area).sum();
        assert!((area - std::f64::consts::PI * 1200.0).abs() < 25.0, "{area}");
    }

    #[test]
    fn contours_at_the_border_and_diagonal_pixels() {
        assert_eq!(contours(3, 3, &|_, _| 1.0).len(), 1);
        assert!(contours(3, 3, &|_, _| 0.0).is_empty());
        let c = contours(4, 4, &|x, y| ((x + y) % 2) as f32);
        assert!(c.iter().all(|c| c.len() >= 3));
        assert!(contours(1, 1, &|_, _| 1.0)[0].len() == 4);
    }

    #[test]
    fn tracing_flat_colors_reproduces_the_image() {
        let mut s = Surface::new(120, 90, Rgba8::new(240, 240, 200, 255));
        let disc = Path::ellipse(pt(45.0, 45.0), 30.0, 30.0).mask(120, 90);
        let bar = Path::rect(60.0, 20.0, 40.0, 50.0).mask(120, 90);
        for y in 0..90 {
            for x in 0..120 {
                if disc.get(x, y) > 127 {
                    s.set_pixel(x, y, Rgba8::new(200, 30, 40, 255));
                }
                if bar.get(x, y) > 127 {
                    s.set_pixel(x, y, Rgba8::new(20, 60, 180, 255));
                }
            }
        }
        // One pixel of noise.
        s.set_pixel(5, 5, Rgba8::new(20, 60, 180, 255));
        for abutting in [false, true] {
            let o = TraceOptions { colors: 3, abutting, ..Default::default() };
            let r = trace(&s, &o).unwrap();
            assert_eq!(r.len(), 3);
            assert_eq!(r[0].0, [240, 240, 200, 255]);
            let mut wrong = 0;
            for y in 0..90 {
                for x in 0..120 {
                    let p = pt(x as f64 + 0.5, y as f64 + 0.5);
                    let owners: Vec<_> = r.iter().filter(|l| l.1.contains(p)).collect();
                    if abutting {
                        assert!(owners.len() <= 1, "two colors at {p:?}");
                    }
                    let c = s.get_pixel(x, y);
                    if owners.last().map(|l| l.0) != Some([c.r, c.g, c.b, 255]) {
                        wrong += 1;
                    }
                }
            }
            assert!(wrong < 60, "{wrong} of 10800 pixels differ");
            assert!(r.iter().map(|l| l.1.anchor_count()).sum::<usize>() < 40);
        }
        let white = Surface::new(9, 9, Rgba8::white());
        assert!(trace(&white, &TraceOptions { ignore_white: true, ..Default::default() }).unwrap().is_empty());
        assert!(trace(&Surface::blank(9, 9), &TraceOptions::default()).is_err());
    }
}
