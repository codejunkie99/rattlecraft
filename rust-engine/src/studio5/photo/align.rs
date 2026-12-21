//! Image registration: scale-invariant features, matching, robust model fits, and direct
//! alignment with the enhanced correlation coefficient and phase correlation.
//!
//! A model maps a pixel of the reference image to the pixel of the other image that shows the
//! same point. Pixel centers are at whole numbers.

use rayon::prelude::*;

use super::linalg::{Mat3, Normal, Rng, levenberg_marquardt, solve};
use super::plane::{Plane, gaussian, pyr_down};
use super::warp::{coverage, homography_row, sample};

/// Largest number of features of one image.
pub const MAX_FEATURES: usize = 1600;
const SCALES: usize = 3;
const SIGMA: f32 = 1.6;

#[derive(Clone)]
pub struct Feature {
    pub x: f64,
    pub y: f64,
    pub size: f32,
    pub angle: f32,
    strength: f32,
    pub code: [u8; 128],
}

/// Finds SIFT features of an image with values 0..1: extremes of the difference of Gaussians
/// with a main direction and a histogram of the gradients around them.
pub fn features(img: &Plane) -> Vec<Feature> {
    if img.w < 24 || img.h < 24 {
        return Vec::new();
    }
    let mut out: Vec<Feature> = Vec::new();
    // The camera already blurs an image with a sigma of about 0.5 pixels.
    let mut base = gaussian(img, (SIGMA * SIGMA - 0.25).sqrt());
    let mut unit = 1.0f64;
    while base.w >= 20 && base.h >= 20 {
        let k = 2.0f32.powf(1.0 / SCALES as f32);
        let mut g = vec![base];
        for i in 1..SCALES + 3 {
            let s0 = SIGMA * k.powi(i as i32 - 1);
            let next = gaussian(&g[i - 1], s0 * (k * k - 1.0).sqrt());
            g.push(next);
        }
        let d: Vec<Plane> = g.windows(2).map(|p| p[1].zip(&p[0], |a, b| a - b)).collect();
        let (w, h) = (g[0].w, g[0].h);
        let found: Vec<Feature> = (6..h - 6)
            .into_par_iter()
            .flat_map_iter(|y| {
                let mut row = Vec::new();
                for s in 1..=SCALES {
                    for x in 6..w - 6 {
                        let v = d[s].at(x, y);
                        if v.abs() > 0.0035 && is_extreme(&d, s, x, y, v) {
                            describe(&g, &d, s, x, y, unit, &mut row);
                        }
                    }
                }
                row
            })
            .collect();
        out.extend(found);
        // The image with twice the start blur is the start of the next octave.
        let next = &g[SCALES];
        let half = Plane::from_fn(next.w / 2, next.h / 2, |x, y| next.at(2 * x, 2 * y));
        base = half;
        unit *= 2.0;
    }
    spread(out, img.w, img.h)
}

/// Keeps the strongest features of each part of the image, so that they cover all of it.
fn spread(mut f: Vec<Feature>, w: usize, h: usize) -> Vec<Feature> {
    f.sort_by(|a, b| b.strength.total_cmp(&a.strength).then(a.x.total_cmp(&b.x)).then(a.y.total_cmp(&b.y)));
    if f.len() <= MAX_FEATURES {
        return f;
    }
    const N: usize = 8;
    let mut rank = [0u32; N * N];
    let mut keyed: Vec<(u32, usize)> = f
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let c = ((p.x / w as f64 * N as f64) as usize).min(N - 1) + N * ((p.y / h as f64 * N as f64) as usize).min(N - 1);
            rank[c] += 1;
            (rank[c], i)
        })
        .collect();
    keyed.sort_unstable();
    keyed.truncate(MAX_FEATURES);
    keyed.into_iter().map(|(_, i)| f[i].clone()).collect()
}

fn is_extreme(d: &[Plane], s: usize, x: usize, y: usize, v: f32) -> bool {
    for p in &d[s - 1..=s + 1] {
        for yy in y - 1..=y + 1 {
            for n in &p.row(yy)[x - 1..=x + 1] {
                if (v > 0.0 && *n > v) || (v < 0.0 && *n < v) {
                    return false;
                }
            }
        }
    }
    true
}

/// Refines the position of an extreme, tests it, and adds a feature for each main direction.
fn describe(g: &[Plane], d: &[Plane], s: usize, x: usize, y: usize, unit: f64, out: &mut Vec<Feature>) {
    let (w, h) = (d[0].w, d[0].h);
    let (mut s, mut x, mut y) = (s, x, y);
    let mut off = [0.0f64; 3];
    let mut value = 0.0;
    for step in 0..5 {
        let at = |ds: isize, dx: isize, dy: isize| d[(s as isize + ds) as usize].at((x as isize + dx) as usize, (y as isize + dy) as usize) as f64;
        let c = at(0, 0, 0);
        let grad = [(at(0, 1, 0) - at(0, -1, 0)) / 2.0, (at(0, 0, 1) - at(0, 0, -1)) / 2.0, (at(1, 0, 0) - at(-1, 0, 0)) / 2.0];
        let xx = at(0, 1, 0) + at(0, -1, 0) - 2.0 * c;
        let yy = at(0, 0, 1) + at(0, 0, -1) - 2.0 * c;
        let ss = at(1, 0, 0) + at(-1, 0, 0) - 2.0 * c;
        let xy = (at(0, 1, 1) - at(0, -1, 1) - at(0, 1, -1) + at(0, -1, -1)) / 4.0;
        let xs = (at(1, 1, 0) - at(1, -1, 0) - at(-1, 1, 0) + at(-1, -1, 0)) / 4.0;
        let ys = (at(1, 0, 1) - at(1, 0, -1) - at(-1, 0, 1) + at(-1, 0, -1)) / 4.0;
        let Some(m) = solve(vec![xx, xy, xs, xy, yy, ys, xs, ys, ss], grad.iter().map(|v| -v).collect()) else { return };
        off = [m[0], m[1], m[2]];
        if off.iter().all(|v| v.abs() <= 0.5) {
            value = c + 0.5 * (grad[0] * off[0] + grad[1] * off[1] + grad[2] * off[2]);
            let (tr, det) = (xx + yy, xx * yy - xy * xy);
            // A point on a line can move along the line, so it is not useful.
            if det <= 0.0 || tr * tr / det > 12.1 {
                return;
            }
            break;
        }
        if step == 4 || off.iter().any(|v| v.abs() > 3.0) {
            return;
        }
        let go = |p: usize, o: f64| p as isize + o.round() as isize;
        let (nx, ny, ns) = (go(x, off[0]), go(y, off[1]), go(s, off[2]));
        if nx < 6 || ny < 6 || nx >= w as isize - 6 || ny >= h as isize - 6 || ns < 1 || ns > SCALES as isize {
            return;
        }
        (x, y, s) = (nx as usize, ny as usize, ns as usize);
    }
    if value.abs() < 0.006 {
        return;
    }
    let (px, py) = (x as f64 + off[0], y as f64 + off[1]);
    let size = SIGMA * 2.0f32.powf((s as f32 + off[2] as f32) / SCALES as f32);
    let img = &g[s];
    let grad = |u: isize, v: isize| {
        if u < 1 || v < 1 || u >= w as isize - 1 || v >= h as isize - 1 {
            return None;
        }
        let (u, v) = (u as usize, v as usize);
        Some((img.at(u + 1, v) - img.at(u - 1, v), img.at(u, v + 1) - img.at(u, v - 1)))
    };
    use std::f32::consts::TAU;
    let mut hist = [0.0f32; 36];
    let r = (4.5 * size).round() as isize;
    let (cx, cy) = (px.round() as isize, py.round() as isize);
    for v in -r..=r {
        for u in -r..=r {
            if let Some((gx, gy)) = grad(cx + u, cy + v) {
                let weight = (-((u * u + v * v) as f32) / (2.0 * (1.5 * size).powi(2))).exp();
                let b = (gy.atan2(gx).rem_euclid(TAU) / TAU * 36.0 + 0.5) as usize % 36;
                hist[b] += weight * (gx * gx + gy * gy).sqrt();
            }
        }
    }
    for _ in 0..2 {
        let o = hist;
        (0..36).for_each(|i| hist[i] = 0.25 * o[(i + 35) % 36] + 0.5 * o[i] + 0.25 * o[(i + 1) % 36]);
    }
    let top = hist.iter().fold(0.0f32, |a, b| a.max(*b));
    if top <= 0.0 {
        return;
    }
    for i in 0..36 {
        let (a, b, c) = (hist[(i + 35) % 36], hist[i], hist[(i + 1) % 36]);
        if b < 0.8 * top || b <= a || b < c {
            continue;
        }
        let angle = (i as f32 + 0.5 * (a - c) / (a - 2.0 * b + c)) / 36.0 * TAU;
        // Four by four cells with eight directions each, turned to the main direction.
        let (sn, cs) = angle.sin_cos();
        let cell = 3.0 * size;
        let r = ((cell * std::f32::consts::SQRT_2 * 2.5).round() as isize).min(w.max(h) as isize);
        let mut acc = [0.0f32; 128];
        for v in -r..=r {
            for u in -r..=r {
                let (dx, dy) = ((cx + u) as f32 - px as f32, (cy + v) as f32 - py as f32);
                let (a, b) = ((dx * cs + dy * sn) / cell, (dy * cs - dx * sn) / cell);
                let (cu, cv) = (a + 1.5, b + 1.5);
                if cu <= -1.0 || cv <= -1.0 || cu >= 4.0 || cv >= 4.0 {
                    continue;
                }
                let Some((gx, gy)) = grad(cx + u, cy + v) else { continue };
                let m = (gx * gx + gy * gy).sqrt() * (-(a * a + b * b) / 8.0).exp();
                let o = (gy.atan2(gx) - angle).rem_euclid(TAU) / TAU * 8.0;
                let (iu, iv, io) = (cu.floor(), cv.floor(), o.floor());
                let (fu, fv, fo) = (cu - iu, cv - iv, o - io);
                for (jv, wv) in [(iv, 1.0 - fv), (iv + 1.0, fv)] {
                    for (ju, wu) in [(iu, 1.0 - fu), (iu + 1.0, fu)] {
                        if (0.0..4.0).contains(&ju) && (0.0..4.0).contains(&jv) {
                            let at = (jv as usize * 4 + ju as usize) * 8;
                            acc[at + io as usize % 8] += m * wv * wu * (1.0 - fo);
                            acc[at + (io as usize + 1) % 8] += m * wv * wu * fo;
                        }
                    }
                }
            }
        }
        let norm = |a: &mut [f32; 128]| {
            let l = a.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-12);
            a.iter_mut().for_each(|v| *v /= l);
        };
        norm(&mut acc);
        acc.iter_mut().for_each(|v| *v = v.min(0.2));
        norm(&mut acc);
        // The square root of the values (RootSIFT) gives better matches.
        let sum = acc.iter().sum::<f32>().max(1e-12);
        let code = std::array::from_fn(|i| ((acc[i] / sum).sqrt() * 512.0).min(255.0) as u8);
        out.push(Feature { x: px * unit, y: py * unit, size: size * unit as f32, angle, strength: value.abs() as f32, code });
    }
}

/// Pairs of features of `a` and `b` that are the best for each other and clearly better than
/// the second candidate.
pub fn matches(a: &[Feature], b: &[Feature], ratio: f32) -> Vec<(usize, usize)> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let distance = |p: &Feature, q: &Feature| -> i32 { p.code.iter().zip(&q.code).map(|(x, y)| (*x as i32 - *y as i32).pow(2)).sum() };
    let best = |p: &[Feature], q: &[Feature]| -> Vec<(usize, i32, i32)> {
        p.par_iter()
            .map(|f| {
                let (mut i, mut d1, mut d2) = (0, i32::MAX, i32::MAX);
                for (j, g) in q.iter().enumerate() {
                    let d = distance(f, g);
                    if d < d1 {
                        // Two features at the same place are not competitors.
                        if d1 != i32::MAX && (q[i].x - g.x).hypot(q[i].y - g.y) > 2.0 {
                            d2 = d1;
                        }
                        (i, d1) = (j, d);
                    } else if d < d2 && (q[i].x - g.x).hypot(q[i].y - g.y) > 2.0 {
                        d2 = d;
                    }
                }
                (i, d1, d2)
            })
            .collect()
    };
    let (ab, ba) = rayon::join(|| best(a, b), || best(b, a));
    ab.iter().enumerate().filter(|(i, (j, d1, d2))| ba[*j].0 == *i && (*d1 as f32) < ratio * ratio * *d2 as f32).map(|(i, (j, ..))| (i, *j)).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    Translation,
    Similarity,
    Affine,
    Homography,
}

impl Model {
    fn points(self) -> usize {
        match self {
            Model::Translation => 1,
            Model::Similarity => 2,
            Model::Affine => 3,
            Model::Homography => 4,
        }
    }

    /// The matrix for the free values of the model.
    fn matrix(self, v: &[f64]) -> Mat3 {
        match self {
            Model::Translation => Mat3::translation(v[0], v[1]),
            Model::Similarity => Mat3([1.0 + v[0], -v[1], v[2], v[1], 1.0 + v[0], v[3], 0.0, 0.0, 1.0]),
            Model::Affine => Mat3([1.0 + v[0], v[1], v[2], v[3], 1.0 + v[4], v[5], 0.0, 0.0, 1.0]),
            Model::Homography => Mat3([1.0 + v[0], v[1], v[2], v[3], 1.0 + v[4], v[5], v[6], v[7], 1.0]),
        }
    }

    fn values(self, m: &Mat3) -> Vec<f64> {
        let m = m.normalized().0;
        match self {
            Model::Translation => vec![m[2], m[5]],
            Model::Similarity => vec![m[0] - 1.0, m[3], m[2], m[5]],
            Model::Affine => vec![m[0] - 1.0, m[1], m[2], m[3], m[4] - 1.0, m[5]],
            Model::Homography => vec![m[0] - 1.0, m[1], m[2], m[3], m[4] - 1.0, m[5], m[6], m[7]],
        }
    }

    /// The derivatives of the mapped position (x, y) for each free value.
    fn derivatives(self, m: &Mat3, x: f64, y: f64) -> ([f64; 8], [f64; 8], usize) {
        match self {
            Model::Translation => ([1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], 2),
            Model::Similarity => ([x, -y, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0], [y, x, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0], 4),
            Model::Affine => ([x, y, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, x, y, 1.0, 0.0, 0.0], 6),
            Model::Homography => {
                let q = &m.0;
                let d = q[6] * x + q[7] * y + q[8];
                let (u, v) = ((q[0] * x + q[1] * y + q[2]) / d, (q[3] * x + q[4] * y + q[5]) / d);
                let (a, b, c) = (x / d, y / d, 1.0 / d);
                ([a, b, c, 0.0, 0.0, 0.0, -u * a, -u * b], [0.0, 0.0, 0.0, a, b, c, -v * a, -v * b], 8)
            }
        }
    }
}

/// A pair of positions: reference x, y and image x, y.
pub type Pair = [f64; 4];

/// The model with the smallest algebraic error for the pairs.
pub fn fit(model: Model, p: &[Pair]) -> Option<Mat3> {
    if p.len() < model.points() {
        return None;
    }
    // Centered and scaled positions keep the equations stable.
    let n = p.len() as f64;
    let center = |i: usize| p.iter().map(|q| q[i]).sum::<f64>() / n;
    let (ax, ay, bx, by) = (center(0), center(1), center(2), center(3));
    let spread = |i: usize, x: f64, y: f64| (p.iter().map(|q| (q[i] - x).hypot(q[i + 1] - y)).sum::<f64>() / n).max(1e-9);
    let (sa, sb) = if model == Model::Translation || p.len() == 1 { (1.0, 1.0) } else { (spread(0, ax, ay), spread(2, bx, by)) };
    let k = model.derivatives(&Mat3::IDENTITY, 0.0, 0.0).2;
    let mut e = Normal::new(k);
    let idx: Vec<usize> = (0..k).collect();
    for q in p {
        let (x, y, u, v) = ((q[0] - ax) / sa, (q[1] - ay) / sa, (q[2] - bx) / sb, (q[3] - by) / sb);
        if model == Model::Homography {
            e.add(&idx, &[x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y], u - x, 1.0);
            e.add(&idx, &[0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y], v - y, 1.0);
        } else {
            let (jx, jy, _) = model.derivatives(&Mat3::IDENTITY, x, y);
            e.add(&idx, &jx[..k], u - x, 1.0);
            e.add(&idx, &jy[..k], v - y, 1.0);
        }
    }
    let v = solve(e.jtj, e.jtr)?;
    let m = Mat3::translation(bx, by)
        .mul(&Mat3::diag(sb, sb, 1.0))
        .mul(&model.matrix(&v))
        .mul(&Mat3::diag(1.0 / sa, 1.0 / sa, 1.0))
        .mul(&Mat3::translation(-ax, -ay));
    (m.is_finite() && m.0[8].abs() > 1e-9).then(|| m.normalized())
}

fn error2(m: &Mat3, q: &Pair) -> f64 {
    m.map(q[0], q[1]).map_or(f64::MAX, |(x, y)| (x - q[2]).powi(2) + (y - q[3]).powi(2))
}

/// Minimizes the distance in pixels with the Levenberg-Marquardt method and a robust weight.
pub fn refine(model: Model, p: &[Pair], start: &Mat3, limit: f64) -> Option<Mat3> {
    let k = model.values(&Mat3::IDENTITY).len();
    let idx: Vec<usize> = (0..k).collect();
    let (v, _) = levenberg_marquardt(model.values(start), 30, |v| {
        let m = model.matrix(v);
        let mut e = Normal::new(k);
        for q in p {
            let (x, y) = m.map(q[0], q[1])?;
            let (rx, ry) = (x - q[2], y - q[3]);
            let r = (rx * rx + ry * ry).sqrt();
            let w = if r > limit { limit / r } else { 1.0 };
            let (jx, jy, _) = model.derivatives(&m, q[0], q[1]);
            e.add(&idx, &jx[..k], rx, w);
            e.add(&idx, &jy[..k], ry, w);
            e.cost += if r > limit { 2.0 * limit * r - limit * limit } else { r * r };
        }
        Some(e)
    })?;
    let m = model.matrix(&v);
    m.is_finite().then_some(m)
}

/// Finds the model that most pairs agree with, and the indices of these pairs. The random
/// sequence is fixed, so the result is always the same.
pub fn ransac(model: Model, p: &[Pair], threshold: f64) -> Option<(Mat3, Vec<usize>)> {
    let n = model.points();
    if p.len() < n.max(2) {
        return None;
    }
    let t2 = threshold * threshold;
    let cost = |m: &Mat3| -> f64 { p.iter().map(|q| error2(m, q).min(t2)).sum() };
    let inliers = |m: &Mat3| -> Vec<usize> { (0..p.len()).filter(|&i| error2(m, &p[i]) < t2).collect() };
    let pick = |i: &[usize]| -> Vec<Pair> { i.iter().map(|&i| p[i]).collect() };
    let mut rng = Rng::new(0x9a5a);
    let mut best: Option<(Mat3, f64)> = None;
    let mut rounds = 2000usize;
    let mut t = 0;
    while t < rounds {
        t += 1;
        let mut s: Vec<usize> = Vec::with_capacity(n);
        while s.len() < n {
            let i = rng.below(p.len());
            if !s.contains(&i) {
                s.push(i);
            }
        }
        let Some(m) = fit(model, &pick(&s)) else { continue };
        let c = cost(&m);
        if best.as_ref().is_some_and(|b| c >= b.1) || !plausible(&m, p) {
            continue;
        }
        // A fit to all agreeing pairs is better than the fit to the smallest sample.
        let (mut m, mut c) = (m, c);
        for _ in 0..3 {
            if let Some(q) = fit(model, &pick(&inliers(&m))) {
                let d = cost(&q);
                if d < c {
                    (m, c) = (q, d);
                    continue;
                }
            }
            break;
        }
        let part = inliers(&m).len() as f64 / p.len() as f64;
        let miss = (1.0 - part.powi(n as i32)).clamp(1e-12, 1.0 - 1e-12);
        rounds = rounds.min(((1e-4f64).ln() / miss.ln()).ceil().max(30.0) as usize);
        best = Some((m, c));
    }
    let (mut m, _) = best?;
    for _ in 0..3 {
        let i = inliers(&m);
        m = refine(model, &pick(&i), &m, threshold / 3.0).filter(|q| cost(q) <= cost(&m) * 1.0001).unwrap_or(m);
    }
    let i = inliers(&m);
    (i.len() > n).then_some((m, i))
}

/// Rejects models that mirror the image or change its size too much.
fn plausible(m: &Mat3, p: &[Pair]) -> bool {
    let q = p[0];
    let e = 1.0;
    let (Some(a), Some(b), Some(c)) = (m.map(q[0], q[1]), m.map(q[0] + e, q[1]), m.map(q[0], q[1] + e)) else { return false };
    let det = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
    (0.02..50.0).contains(&det)
}

/// Aligns `img` to `reference` directly with the pixel values. The method (Evangelidis and
/// Psarakis) maximizes the correlation, so a different exposure or contrast does not matter.
/// Returns the model and the correlation, -1 to 1.
pub fn align_direct(reference: &Plane, img: &Plane, model: Model, start: &Mat3) -> Option<(Mat3, f64)> {
    let mut levels = vec![(gaussian(reference, 0.8), gaussian(img, 0.8))];
    while levels.len() < 6
        && levels[levels.len() - 1].0.w.min(levels[levels.len() - 1].0.h) > 64
        && levels[levels.len() - 1].1.w.min(levels[levels.len() - 1].1.h) > 64
    {
        let l = &levels[levels.len() - 1];
        let next = (pyr_down(&l.0), pyr_down(&l.1));
        levels.push(next);
    }
    let mut m = *start;
    let mut rho = -1.0;
    for (l, (r, i)) in levels.iter().enumerate().rev() {
        let k = (1u32 << l) as f64;
        let scaled = Mat3::diag(1.0 / k, 1.0 / k, 1.0).mul(&m).mul(&Mat3::diag(k, k, 1.0));
        // A coarse level has few pixels, so it gets only the simple part of the model.
        let level_model = if l >= 3 && model == Model::Homography { Model::Affine } else { model };
        if let Some((q, c)) = ecc_level(r, i, level_model, model, &scaled, if l == 0 { 12 } else { 25 }) {
            m = Mat3::diag(k, k, 1.0).mul(&q).mul(&Mat3::diag(1.0 / k, 1.0 / k, 1.0)).normalized();
            rho = c;
        } else if l == 0 {
            return None;
        }
    }
    Some((m, rho))
}

fn ecc_level(r: &Plane, img: &Plane, step: Model, full: Model, start: &Mat3, rounds: usize) -> Option<(Mat3, f64)> {
    let (w, h) = (r.w, r.h);
    let gx = Plane::from_fn(img.w, img.h, |x, y| (img.at((x + 1).min(img.w - 1), y) - img.at(x.saturating_sub(1), y)) * 0.5);
    let gy = Plane::from_fn(img.w, img.h, |x, y| (img.at(x, (y + 1).min(img.h - 1)) - img.at(x, y.saturating_sub(1))) * 0.5);
    let k = step.values(&Mat3::IDENTITY).len();
    let stride = ((w * h) as f64 / 250_000.0).sqrt().ceil().max(1.0) as usize;
    let mut m = *start;
    let mut best: Option<(Mat3, f64)> = None;
    for _ in 0..rounds {
        // Sums: n, r, i, rr, ii, ri, then J, r*J, i*J, J*J.
        let size = 6 + 3 * k + k * k;
        let rows: Vec<Vec<f64>> = (0..h)
            .into_par_iter()
            .step_by(stride)
            .map_init(
                || (vec![0.0f32; w], vec![0.0f32; w]),
                |(xs, ys), y| {
                    homography_row(&m.0, y, xs, ys);
                    let mut s = vec![0.0f64; size];
                    for x in (0..w).step_by(stride) {
                        if coverage(xs[x], ys[x], img.w, img.h) < 1.0 {
                            continue;
                        }
                        let [v, dx, dy] = sample(&[img, &gx, &gy], xs[x], ys[x]).map(|v| v as f64);
                        let t = r.at(x, y) as f64;
                        let (jx, jy, _) = step.derivatives(&m, x as f64, y as f64);
                        let j: [f64; 8] = std::array::from_fn(|i| dx * jx[i] + dy * jy[i]);
                        for (i, a) in [1.0, t, v, t * t, v * v, t * v].into_iter().enumerate() {
                            s[i] += a;
                        }
                        for a in 0..k {
                            s[6 + a] += j[a];
                            s[6 + k + a] += t * j[a];
                            s[6 + 2 * k + a] += v * j[a];
                            for b in 0..=a {
                                s[6 + 3 * k + a * k + b] += j[a] * j[b];
                            }
                        }
                    }
                    s
                },
            )
            .collect();
        let mut s = vec![0.0f64; size];
        rows.iter().for_each(|r| s.iter_mut().zip(r).for_each(|(a, b)| *a += b));
        let n = s[0];
        if n * ((stride * stride) as f64) < 0.08 * (w * h) as f64 || n < 40.0 {
            return best;
        }
        let (mr, mi) = (s[1] / n, s[2] / n);
        let (rr, ii, ri) = (s[3] - n * mr * mr, s[4] - n * mi * mi, s[5] - n * mr * mi);
        if rr <= 1e-9 || ii <= 1e-9 {
            return best;
        }
        let rho = ri / (rr * ii).sqrt();
        if best.is_none_or(|b| rho > b.1) {
            best = Some((m, rho));
        } else if best.is_some_and(|b| rho < b.1 - 0.02) {
            return best;
        }
        // Gauss-Newton step for zero-mean values with the best gain.
        let jm: Vec<f64> = (0..k).map(|a| s[6 + a] / n).collect();
        let rj: Vec<f64> = (0..k).map(|a| s[6 + k + a] - n * mr * jm[a]).collect();
        let ij: Vec<f64> = (0..k).map(|a| s[6 + 2 * k + a] - n * mi * jm[a]).collect();
        let mut jj = vec![0.0; k * k];
        for a in 0..k {
            for b in 0..=a {
                let v = s[6 + 3 * k + a * k + b] - n * jm[a] * jm[b];
                jj[a * k + b] = v;
                jj[b * k + a] = v;
            }
            jj[a * k + a] *= 1.0 + 1e-9;
        }
        let Some(hr) = solve(jj.clone(), rj.clone()) else { return best };
        let Some(hi) = solve(jj, ij.clone()) else { return best };
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
        let bottom = ri - dot(&rj, &hi);
        let lambda = if bottom > 0.0 { (ii - dot(&ij, &hi)) / bottom } else { (ii / rr).sqrt() };
        let mut v = step.values(&m);
        let mut moved = 0.0f64;
        for (a, v) in v.iter_mut().enumerate() {
            let d = lambda * hr[a] - hi[a];
            *v += d;
            // The size of a step is its effect at the image border.
            let place = match step {
                Model::Translation => 1.0,
                Model::Similarity => {
                    if a < 2 {
                        w.max(h) as f64
                    } else {
                        1.0
                    }
                }
                _ => {
                    if a >= 6 {
                        (w * w.max(h)) as f64
                    } else if a == 2 || a == 5 {
                        1.0
                    } else {
                        w.max(h) as f64
                    }
                }
            };
            moved = moved.max(d.abs() * place);
        }
        let next = if step == full {
            full.matrix(&v)
        } else {
            // Keep the perspective part of the start model.
            let mut q = step.matrix(&v).0;
            q[6] = m.0[6];
            q[7] = m.0[7];
            Mat3(q)
        };
        if !next.is_finite() || moved > 0.5 * w.max(h) as f64 {
            return best;
        }
        m = next;
        if moved < 2e-3 {
            break;
        }
    }
    best
}

/// In-place Fourier transform for a power of two. Even and odd values are real and imaginary.
fn fft(v: &mut [(f32, f32)], inverse: bool) {
    let n = v.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            v.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let a = std::f64::consts::TAU / len as f64 * if inverse { 1.0 } else { -1.0 };
        let tw: Vec<(f32, f32)> = (0..len / 2).map(|k| ((a * k as f64).cos() as f32, (a * k as f64).sin() as f32)).collect();
        for block in v.chunks_exact_mut(len) {
            let (lo, hi) = block.split_at_mut(len / 2);
            for ((p, q), t) in lo.iter_mut().zip(hi).zip(&tw) {
                let r = (q.0 * t.0 - q.1 * t.1, q.0 * t.1 + q.1 * t.0);
                *q = (p.0 - r.0, p.1 - r.1);
                *p = (p.0 + r.0, p.1 + r.1);
            }
        }
        len *= 2;
    }
}

fn fft2(v: &mut Vec<(f32, f32)>, n: usize, inverse: bool) {
    for _ in 0..2 {
        v.par_chunks_mut(n).for_each(|r| fft(r, inverse));
        let t: Vec<(f32, f32)> = (0..n * n).into_par_iter().with_min_len(4096).map(|i| v[i % n * n + i / n]).collect();
        *v = t;
    }
}

/// The shift between two images of the same size with phase correlation: a point (x, y) of the
/// reference is at (x + dx, y + dy) in the image. The third value is the strength of the peak.
pub fn phase_shift(reference: &Plane, img: &Plane) -> (f64, f64, f32) {
    let long = reference.w.max(reference.h).max(img.w).max(img.h);
    let mut f = 1usize;
    while long / f > 512 {
        f *= 2;
    }
    let n = (long / f + 1).next_power_of_two().max(16);
    let load = |p: &Plane| {
        let s = super::plane::shrink(p, f);
        let high = s.zip(&gaussian(&s, 4.0), |a, b| a - b);
        let mut v = vec![(0.0f32, 0.0f32); n * n];
        for y in 0..s.h.min(n) {
            // The window removes the false edges at the border.
            let wy = (std::f32::consts::PI * (y as f32 + 0.5) / s.h as f32).sin();
            for x in 0..s.w.min(n) {
                let wx = (std::f32::consts::PI * (x as f32 + 0.5) / s.w as f32).sin();
                v[y * n + x].0 = high.at(x, y) * (wx * wy).sqrt();
            }
        }
        fft2(&mut v, n, false);
        v
    };
    let (a, b) = (load(reference), load(img));
    // High frequencies contain mostly noise, so they get less weight.
    let frequency = |i: usize| i.min(n - i) as f32 / n as f32;
    let mut c: Vec<(f32, f32)> = a
        .iter()
        .zip(&b)
        .enumerate()
        .map(|(i, (a, b))| {
            let (re, im) = (b.0 * a.0 + b.1 * a.1, b.1 * a.0 - b.0 * a.1);
            let weight = (-8.0 * (frequency(i % n).powi(2) + frequency(i / n).powi(2))).exp();
            let l = weight / (re * re + im * im).sqrt().max(1e-9);
            (re * l, im * l)
        })
        .collect();
    fft2(&mut c, n, true);
    let i = (0..c.len()).max_by(|&i, &j| c[i].0.total_cmp(&c[j].0)).unwrap_or(0);
    let (px, py) = (i % n, i / n);
    let at = |x: usize, y: usize| c[y % n * n + x % n].0;
    let sub = |a: f32, b: f32, c: f32| {
        let d = a - 2.0 * b + c;
        if d.abs() < 1e-9 { 0.0 } else { (0.5 * (a - c) / d).clamp(-0.5, 0.5) as f64 }
    };
    let peak = at(px, py);
    let ox = sub(at(px + n - 1, py), peak, at(px + 1, py));
    let oy = sub(at(px, py + n - 1), peak, at(px, py + 1));
    let wrap = |p: usize| if p > n / 2 { p as f64 - n as f64 } else { p as f64 };
    ((wrap(px) + ox) * f as f64, (wrap(py) + oy) * f as f64, peak / (n * n) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::photo::color::Transfer;
    use crate::studio5::photo::testkit::Scene;

    /// The luminance of a scene seen through `m`, with noise and another exposure.
    fn view(m: &Mat3, w: usize, h: usize, gain: f32, noise: f32) -> Plane {
        let t = Transfer::get();
        // Each view has its own noise. Equal noise would be a pattern at the shift 0.
        let mut r = Rng::new(77 ^ m.0[2].to_bits() ^ gain.to_bits() as u64);
        let n: Vec<f32> = (0..w * h).map(|_| r.normal() as f32 * noise).collect();
        Plane::from_fn(w, h, |x, y| {
            let (u, v) = m.map(x as f64, y as f64).unwrap();
            let c = Scene(5).at(u, v);
            (t.encode((0.3 * c[0] + 0.6 * c[1] + 0.1 * c[2]) * gain) + n[y * w + x]).clamp(0.0, 1.0)
        })
    }

    /// Largest and mean distance in pixels between two models over an image.
    fn distance(a: &Mat3, b: &Mat3, w: usize, h: usize) -> f64 {
        let mut worst = 0.0f64;
        for i in 0..=4 {
            for j in 0..=4 {
                let (x, y) = (w as f64 * i as f64 / 4.0, h as f64 * j as f64 / 4.0);
                let (p, q) = (a.map(x, y).unwrap(), b.map(x, y).unwrap());
                worst = worst.max((p.0 - q.0).hypot(p.1 - q.1));
            }
        }
        worst
    }

    fn register(a: &Plane, b: &Plane, model: Model) -> (Mat3, usize) {
        let (fa, fb) = (features(a), features(b));
        let m = matches(&fa, &fb, 0.8);
        let p: Vec<Pair> = m.iter().map(|&(i, j)| [fa[i].x, fa[i].y, fb[j].x, fb[j].y]).collect();
        let (m, i) = ransac(model, &p, 3.0).unwrap();
        (m, i.len())
    }

    #[test]
    fn features_find_a_homography_with_noise_and_exposure() {
        let (w, h) = (360, 280);
        // The second camera turned, moved and zoomed.
        let truth = Mat3([1.05, -0.21, 70.0, 0.19, 1.02, -22.0, 1.2e-4, -0.9e-4, 1.0]);
        let a = view(&Mat3::IDENTITY, w, h, 1.0, 0.01);
        let b = view(&truth.inverse().unwrap(), w, h, 0.6, 0.01);
        let (m, n) = register(&a, &b, Model::Homography);
        assert!(n > 25, "{n}");
        let e = distance(&m, &truth, w, h);
        assert!(e < 0.8, "largest error {e}");
        // The direct method makes the result more exact.
        let (m, rho) = align_direct(&a, &b, Model::Homography, &m).unwrap();
        let e = distance(&m, &truth, w, h);
        assert!(e < 0.3 && rho > 0.9, "after the refinement {e}, correlation {rho}");
    }

    #[test]
    fn each_model_finds_its_own_motion() {
        let (w, h) = (300, 240);
        let a = view(&Mat3::IDENTITY, w, h, 1.0, 0.004);
        for (model, truth) in [
            (Model::Translation, Mat3::translation(23.4, -11.7)),
            (Model::Similarity, Mat3([0.93, -0.3, 40.0, 0.3, 0.93, -20.0, 0.0, 0.0, 1.0])),
            (Model::Affine, Mat3([1.1, 0.08, -12.0, -0.05, 0.94, 15.0, 0.0, 0.0, 1.0])),
        ] {
            let b = view(&truth.inverse().unwrap(), w, h, 0.9, 0.004);
            let (m, _) = register(&a, &b, model);
            let e = distance(&m, &truth, w, h);
            assert!(e < 0.5, "{model:?}: {e}");
        }
    }

    #[test]
    fn ransac_ignores_wrong_pairs_and_gives_the_same_result_again() {
        let truth = Mat3([0.98, 0.1, 5.0, -0.12, 1.01, 9.0, 1e-4, 2e-4, 1.0]);
        let mut r = Rng::new(1);
        let mut p: Vec<Pair> = (0..60)
            .map(|_| {
                let (x, y) = (r.unit() * 500.0, r.unit() * 400.0);
                let (u, v) = truth.map(x, y).unwrap();
                [x, y, u + r.normal() * 0.2, v + r.normal() * 0.2]
            })
            .collect();
        p.extend((0..60).map(|_| [r.unit() * 500.0, r.unit() * 400.0, r.unit() * 500.0, r.unit() * 400.0]));
        let (m, i) = ransac(Model::Homography, &p, 2.0).unwrap();
        assert!(distance(&m, &truth, 500, 400) < 0.4 && i.len() >= 58 && i.len() < 66, "{}", i.len());
        assert_eq!(ransac(Model::Homography, &p, 2.0).unwrap().0, m);
        assert!(ransac(Model::Homography, &p[..3], 2.0).is_none());
        // Points on one line do not define a homography.
        let line: Vec<Pair> = (0..20).map(|i| [i as f64, 0.0, i as f64, 0.0]).collect();
        assert!(ransac(Model::Homography, &line, 1.0).is_none_or(|m| m.0.is_finite()));
    }

    #[test]
    fn direct_alignment_works_without_features() {
        let (w, h) = (256, 200);
        let truth = Mat3::translation(5.3, -3.6);
        let a = view(&Mat3::IDENTITY, w, h, 1.0, 0.02);
        let b = view(&truth.inverse().unwrap(), w, h, 0.4, 0.02);
        let (dx, dy, _) = phase_shift(&a, &b);
        assert!((dx - 5.3).abs() < 0.6 && (dy + 3.6).abs() < 0.6, "{dx} {dy}");
        let (m, _) = align_direct(&a, &b, Model::Translation, &Mat3::translation(dx, dy)).unwrap();
        assert!(distance(&m, &truth, w, h) < 0.05, "{m:?}");
        let truth = Mat3([1.012, -0.006, 2.0, 0.006, 1.012, -3.0, 0.0, 0.0, 1.0]);
        let b = view(&truth.inverse().unwrap(), w, h, 1.0, 0.01);
        let (m, _) = align_direct(&a, &b, Model::Similarity, &Mat3::IDENTITY).unwrap();
        assert!(distance(&m, &truth, w, h) < 0.1, "{m:?}");
    }

    #[test]
    fn images_without_structure_have_no_features() {
        assert!(features(&Plane::new(200, 100, 0.5)).is_empty());
        assert!(features(&Plane::new(3, 3, 0.5)).is_empty() && matches(&[], &[], 0.8).is_empty());
        assert!(align_direct(&Plane::new(80, 80, 0.5), &Plane::new(80, 80, 0.5), Model::Translation, &Mat3::IDENTITY).is_none());
    }
}
