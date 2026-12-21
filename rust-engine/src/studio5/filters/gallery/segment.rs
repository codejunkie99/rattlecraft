//! Color clusters, and flat areas with shared polygon borders.

use rayon::prelude::*;

use super::buf::{Img, Plane, blur, oklab};
use super::noise::rnd;
use super::raster::{Border, fill_map};

/// Finds the `k` most useful colors of an image: k-means in OKLab with careful start colors.
/// Returns sRGB colors. The result has fewer colors if the image has fewer.
pub fn palette(img: &Img, k: usize) -> Vec<[f32; 4]> {
    // A regular sample is sufficient, and it keeps the time independent of the image size.
    let stride = (img.v.len() / 16_000).max(1);
    let samples: Vec<([f32; 3], [f32; 4])> = img.v.iter().step_by(stride).map(|p| (oklab(*p), *p)).collect();
    let dist = |a: &[f32; 3], b: &[f32; 3]| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2);
    let mut centers = vec![samples[0].0];
    let mut near: Vec<f32> = samples.iter().map(|s| dist(&s.0, &centers[0])).collect();
    while centers.len() < k {
        let total: f64 = near.iter().map(|d| *d as f64).sum();
        if total < 1e-9 * samples.len() as f64 {
            break;
        }
        // Draw several candidates in proportion to the squared distance. Keep the best one.
        let mut best: Option<(f64, usize)> = None;
        for t in 0..6 {
            let mut left = rnd(centers.len() as i32, t, 0x5EED) as f64 * total;
            let pick = near.iter().position(|d| {
                left -= *d as f64;
                left <= 0.0
            });
            let pick = pick.unwrap_or(samples.len() - 1);
            let rest: f64 = samples.iter().zip(&near).map(|(s, d)| dist(&s.0, &samples[pick].0).min(*d) as f64).sum();
            if best.is_none_or(|b| rest < b.0) {
                best = Some((rest, pick));
            }
        }
        let c = samples[best.map_or(0, |b| b.1)].0;
        centers.push(c);
        near.iter_mut().zip(&samples).for_each(|(d, s)| *d = d.min(dist(&s.0, &c)));
    }
    let mut colors = vec![[0.0f32; 4]; centers.len()];
    for _ in 0..12 {
        let mut sums = vec![([0.0f64; 3], [0.0f64; 3], 0u32); centers.len()];
        for (lab, p) in &samples {
            let s = &mut sums[closest(&centers, lab)];
            for i in 0..3 {
                s.0[i] += lab[i] as f64;
                s.1[i] += p[i] as f64;
            }
            s.2 += 1;
        }
        for (i, s) in sums.iter().enumerate().filter(|(_, s)| s.2 > 0) {
            centers[i] = s.0.map(|v| (v / s.2 as f64) as f32);
            let c = s.1.map(|v| (v / s.2 as f64) as f32);
            colors[i] = [c[0], c[1], c[2], 1.0];
        }
    }
    colors
}

#[inline]
pub fn closest(centers: &[[f32; 3]], p: &[f32; 3]) -> usize {
    let mut best = (f32::MAX, 0);
    for (i, c) in centers.iter().enumerate() {
        let d = (c[0] - p[0]).powi(2) + (c[1] - p[1]).powi(2) + (c[2] - p[2]).powi(2);
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1
}

/// The number of the nearest palette color for each pixel.
pub fn classify(img: &Img, colors: &[[f32; 4]]) -> Vec<u8> {
    let centers: Vec<[f32; 3]> = colors.iter().map(|c| oklab(*c)).collect();
    img.v.par_iter().map(|p| closest(&centers, &oklab(*p)) as u8).collect()
}

/// Makes the areas simple: each pixel takes the label with the largest weight in a Gaussian
/// window of `sigma` pixels. Small areas and thin arms disappear, and the borders get smooth.
pub fn simplify(labels: &mut Vec<u8>, w: usize, h: usize, count: usize, sigma: f32) {
    let votes: Vec<Plane> = (0..count)
        .map(|k| {
            let plane = Plane { w, h, v: labels.par_iter().map(|l| if *l as usize == k { 1.0 } else { 0.0 }).collect() };
            blur(&plane, sigma)
        })
        .collect();
    labels.par_iter_mut().enumerate().for_each(|(i, l)| {
        let mut best = (votes[*l as usize].v[i], *l);
        for (k, v) in votes.iter().enumerate() {
            if v.v[i] > best.0 {
                best = (v.v[i], k as u8);
            }
        }
        *l = best.1;
    });
}

/// A border line between two areas. `left` and `right` are the labels at its sides in the
/// direction of travel.
struct Arc {
    points: Vec<[i32; 2]>,
    left: u8,
    right: u8,
}

/// Draws the labeled areas as polygons. Each label pixel is `scale` result pixels wide.
/// `tolerance` is the largest distance in label pixels between a polygon and the true border.
pub fn draw_areas(labels: &[u8], lw: usize, lh: usize, colors: &[[f32; 4]], scale: f32, tolerance: f32, w: usize, h: usize) -> Img {
    // A frame of repeated pixels moves the outer border out of the image. Without it, the
    // simplification could cut the image corners.
    let m = tolerance.ceil() as usize * 2 + 2;
    let (pw, ph) = (lw + 2 * m, lh + 2 * m);
    let padded: Vec<u8> = (0..pw * ph)
        .map(|i| {
            let x = (i % pw).saturating_sub(m).min(lw - 1);
            let y = (i / pw).saturating_sub(m).min(lh - 1);
            labels[y * lw + x]
        })
        .collect();
    let color = |l: u8| colors.get(l as usize).copied().unwrap_or([0.0; 4]);
    let borders: Vec<Border> = trace(&padded, pw, ph)
        .into_par_iter()
        .flat_map_iter(|arc| {
            let (l, r) = (color(arc.left), color(arc.right));
            let line = reduce(&arc.points, tolerance);
            let place = move |p: [i32; 2]| [(p[0] as f32 - m as f32) * scale, (p[1] as f32 - m as f32) * scale];
            let lines: Vec<Border> = line
                .windows(2)
                .map(|s| {
                    let (a, b) = (place(s[0]), place(s[1]));
                    // The right side of the image is the left hand of a line that goes down.
                    let k = if b[1] > a[1] { 1.0 } else { -1.0 };
                    Border { a, b, step: std::array::from_fn(|i| (l[i] - r[i]) * k) }
                })
                .collect();
            lines
        })
        .collect();
    fill_map(w, h, &borders)
}

const OUTSIDE: u8 = 255;

/// Follows the borders between the areas on the grid of pixel corners. An arc ends where three
/// or more areas meet, so two neighbors always share the same arc.
fn trace(labels: &[u8], w: usize, h: usize) -> Vec<Arc> {
    let at = |x: i32, y: i32| {
        if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 { OUTSIDE } else { labels[y as usize * w + x as usize] }
    };
    const STEPS: [[i32; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];
    // The labels at the left and right hand of a step from the corner (x, y).
    let sides = |x: i32, y: i32, d: usize| match d {
        0 => (at(x, y - 1), at(x, y)),
        1 => (at(x, y), at(x - 1, y)),
        2 => (at(x - 1, y), at(x - 1, y - 1)),
        _ => (at(x - 1, y - 1), at(x, y - 1)),
    };
    let is_border = |x: i32, y: i32, d: usize| {
        let (l, r) = sides(x, y, d);
        l != r
    };
    let degree = |x: i32, y: i32| (0..4).filter(|d| is_border(x, y, *d)).count();
    let row = w + 1;
    // One bit for each of the four directions.
    let mut used = vec![0u8; row * (h + 1)];
    let mut arcs = Vec::new();
    let mut follow = |x0: i32, y0: i32, d0: usize, used: &mut Vec<u8>| {
        let (left, right) = sides(x0, y0, d0);
        let mut points = vec![[x0, y0]];
        let (mut x, mut y, mut d) = (x0, y0, d0);
        loop {
            used[y as usize * row + x as usize] |= 1 << d;
            x += STEPS[d][0];
            y += STEPS[d][1];
            used[y as usize * row + x as usize] |= 1 << ((d + 2) % 4);
            points.push([x, y]);
            if (x, y) == (x0, y0) || degree(x, y) != 2 {
                break;
            }
            let back = (d + 2) % 4;
            match (0..4).find(|n| *n != back && is_border(x, y, *n)) {
                Some(n) => d = n,
                None => break,
            }
        }
        arcs.push(Arc { points, left, right });
    };
    for loops in [false, true] {
        for y in 0..=h as i32 {
            for x in 0..=w as i32 {
                let n = degree(x, y);
                // First all arcs that start at a junction, then the closed loops that remain.
                if n < 2 || (!loops && n == 2) {
                    continue;
                }
                for d in 0..4 {
                    if is_border(x, y, d) && used[y as usize * row + x as usize] & (1 << d) == 0 {
                        follow(x, y, d, &mut used);
                    }
                }
            }
        }
    }
    arcs
}

/// Removes points from a line until each removed point is at most `tolerance` from the result
/// (Douglas and Peucker 1973). A closed line first gets a second fixed point.
fn reduce(points: &[[i32; 2]], tolerance: f32) -> Vec<[i32; 2]> {
    let last = points.len() - 1;
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[last] = true;
    let far = |a: [i32; 2], p: [i32; 2]| (p[0] - a[0]).pow(2) as i64 + (p[1] - a[1]).pow(2) as i64;
    let mut open = vec![(0, last)];
    if points[0] == points[last] && last > 2 {
        let mid = (1..last).max_by_key(|i| (far(points[0], points[*i]), usize::MAX - i)).unwrap_or(1);
        keep[mid] = true;
        open = vec![(0, mid), (mid, last)];
    }
    let limit = (tolerance * tolerance) as f64;
    while let Some((a, b)) = open.pop() {
        if b - a < 2 {
            continue;
        }
        let (p, q) = (points[a], points[b]);
        let (dx, dy) = ((q[0] - p[0]) as f64, (q[1] - p[1]) as f64);
        let len2 = dx * dx + dy * dy;
        let mut worst = (0.0, a);
        for (i, c) in points.iter().enumerate().take(b).skip(a + 1) {
            let (ex, ey) = ((c[0] - p[0]) as f64, (c[1] - p[1]) as f64);
            let d2 = if len2 > 0.0 { (ex * dy - ey * dx).powi(2) / len2 } else { ex * ex + ey * ey };
            if d2 > worst.0 {
                worst = (d2, i);
            }
        }
        if worst.0 > limit {
            keep[worst.1] = true;
            open.push((a, worst.1));
            open.push((worst.1, b));
        }
    }
    points.iter().zip(&keep).filter(|k| *k.1).map(|p| *p.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_palette_finds_the_colors_of_a_flat_image() {
        let colors = [[0.9, 0.1, 0.1, 1.0], [0.1, 0.8, 0.2, 1.0], [0.1, 0.2, 0.9, 1.0]];
        // One color covers only 2 percent of the image.
        let img = Img::from_fn(100, 100, |x, y| colors[if y < 2 { 2 } else { (x > 50) as usize }]);
        let found = palette(&img, 3);
        for c in colors {
            assert!(found.iter().any(|f| (0..3).all(|i| (f[i] - c[i]).abs() < 0.01)), "{c:?} in {found:?}");
        }
        assert_eq!(palette(&Img { w: 4, h: 4, v: vec![[0.5; 4]; 16] }, 8).len(), 1, "a flat image has one color");
    }

    #[test]
    fn areas_without_simplification_give_back_the_labels() {
        let (w, h) = (23, 17);
        let labels: Vec<u8> = (0..w * h).map(|i| (rnd((i % w) as i32 / 3, (i / w) as i32 / 2, 3) * 4.0) as u8).collect();
        let colors = [[0.1, 0.2, 0.3, 1.0], [0.9, 0.5, 0.1, 1.0], [0.4, 0.8, 0.6, 1.0], [0.7, 0.0, 1.0, 1.0]];
        let out = draw_areas(&labels, w, h, &colors, 1.0, 0.0, w, h);
        for (p, l) in out.v.iter().zip(&labels) {
            assert!((0..3).all(|i| (p[i] - colors[*l as usize][i]).abs() < 1e-4), "{p:?} {l}");
        }
    }

    #[test]
    fn a_disk_becomes_a_polygon_with_the_same_area() {
        let n = 80;
        let labels: Vec<u8> = (0..n * n).map(|i| (((i % n) as f32 - 39.5).powi(2) + ((i / n) as f32 - 39.5).powi(2) < 900.0) as u8).collect();
        let colors = [[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]];
        let out = draw_areas(&labels, n, n, &colors, 2.0, 1.2, 2 * n, 2 * n);
        let area: f32 = out.v.iter().map(|p| p[0]).sum();
        let exact = std::f32::consts::PI * 900.0 * 4.0;
        assert!((area / exact - 1.0).abs() < 0.05, "{area} {exact}");
        assert!(out.v.iter().all(|p| (-0.01..=1.01).contains(&p[0])));
    }

    #[test]
    fn simplify_removes_small_areas() {
        let (w, h) = (60, 40);
        let mut labels: Vec<u8> = (0..w * h).map(|i| (i % w >= 30) as u8).collect();
        labels[20 * w + 10] = 2;
        labels[20 * w + 11] = 2;
        simplify(&mut labels, w, h, 3, 2.5);
        assert!(labels.iter().all(|l| *l < 2));
        assert_eq!((labels[20 * w + 27], labels[20 * w + 33]), (0, 1));
    }
}
