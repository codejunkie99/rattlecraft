//! The direction of the edges in an image, and the filters that follow it.
//!
//! - [`flow_of`]: smoothed structure tensor (Brox et al. 2006, Kyprianidis and Kang 2011).
//! - [`lic`]: line integral convolution (Cabral and Leedom 1993).
//! - [`flow_dog`]: difference of Gaussians along the flow for coherent lines (Kang et al. 2007).
//! - [`kuwahara`]: anisotropic Kuwahara filter (Kyprianidis et al. 2009).

use super::buf::{Buf, Img, Plane, Px, blur};

/// For each pixel: the unit vector along the edge, the coherence from 0 to 1, and the strength
/// of the edge.
pub type Flow = Buf<[f32; 4]>;

/// Measures the direction of the edges over a neighborhood of `sigma` pixels. An area without
/// edges takes the direction of the nearest edges, and `rest` if the image is flat.
pub fn flow_of(img: &Img, sigma: f32, rest: (f32, f32)) -> Flow {
    // The tensor sums the products of the derivatives of all channels (Di Zenzo 1986), so a
    // change of hue with the same brightness is an edge too.
    let tensor = Img::from_fn(img.w, img.h, |x, y| {
        let (x, y) = (x as i32, y as i32);
        let at = |dx: i32, dy: i32| img.at(x + dx, y + dy);
        let (a, b, c) = (at(-1, -1), at(0, -1), at(1, -1));
        let (d, e) = (at(-1, 0), at(1, 0));
        let (f, g, h) = (at(-1, 1), at(0, 1), at(1, 1));
        let mut t = [0.0f32; 4];
        for i in 0..3 {
            // Scharr weights: the error of the direction is smaller than with Sobel weights.
            let gx = (c[i] + h[i] - a[i] - f[i]) * 0.09375 + (e[i] - d[i]) * 0.3125;
            let gy = (f[i] + h[i] - a[i] - c[i]) * 0.09375 + (g[i] - b[i]) * 0.3125;
            t[0] += gx * gx;
            t[1] += gx * gy;
            t[2] += gy * gy;
        }
        t
    });
    let fine = blur(&tensor, sigma);
    let wide = blur(&fine, sigma * 7.0);
    // The gradient of the rest direction is its normal.
    let (nx, ny) = (-rest.1, rest.0);
    let still = [nx * nx * 1e-7, nx * ny * 1e-7, ny * ny * 1e-7, 0.0];
    fine.zip(&wide, |t, w| {
        let [e, f, g, _] = t.add(w.mul(0.03)).add(still);
        let mean = (e + g) * 0.5;
        let half = (((e - g) * 0.5).powi(2) + f * f).sqrt();
        let big = mean + half;
        // Of the two formulas for the eigenvector, take the one that does not cancel.
        let (gx, gy) = if e >= g { (big - g, f) } else { (f, big - e) };
        let len = (gx * gx + gy * gy).sqrt();
        let (tx, ty) = if len > 1e-20 { (-gy / len, gx / len) } else { rest };
        [tx, ty, half / mean.max(1e-20), (t[0] + t[2]).max(0.0).sqrt()]
    })
}

/// Averages along the flow line through each pixel, `half` pixels to both sides.
pub fn lic<T: Px>(src: &Buf<T>, flow: &Flow, half: f32, step: f32) -> Buf<T> {
    let step = step.max(0.25);
    let n = (half.clamp(0.0, 256.0) / step).round() as usize;
    if n == 0 {
        return src.clone();
    }
    let weights: Vec<f32> = (1..=n).map(|i| (std::f32::consts::FRAC_PI_2 * i as f32 / (n + 1) as f32).cos().powi(2)).collect();
    let (right, bottom) = ((src.w - 1) as f32, (src.h - 1) as f32);
    Buf::from_fn(src.w, src.h, |x, y| {
        let start = flow.get(x, y);
        let (mut sum, mut total) = (src.get(x, y), 1.0);
        for sign in [step, -step] {
            let (mut px, mut py) = (x as f32, y as f32);
            let (mut vx, mut vy) = (start[0] * sign, start[1] * sign);
            for k in &weights {
                px += vx;
                py += vy;
                if !(px >= 0.0 && py >= 0.0 && px <= right && py <= bottom) {
                    break;
                }
                sum = sum.add(src.sample(px, py).mul(*k));
                total += k;
                // The tensor gives a line, not an arrow. Keep the walking direction.
                let t = flow.get((px + 0.5) as usize, (py + 0.5) as usize);
                let s = if t[0] * vx + t[1] * vy < 0.0 { -step } else { step };
                (vx, vy) = (t[0] * s, t[1] * s);
            }
        }
        sum.mul(1.0 / total)
    })
}

/// Coherent lines: a difference of Gaussians across the edge, then an average along the edge.
/// The result is `tone + gain * (tone - wider tone)`: dark lines are far below the tone of
/// their neighborhood.
pub fn flow_dog(tone: &Plane, flow: &Flow, sigma: f32, gain: f32, along: f32) -> Plane {
    let sigma = sigma.clamp(0.4, 24.0);
    let wide = sigma * 1.6;
    // A wide line needs no more samples than a thin line, but the source must be smooth.
    let step = (sigma * 0.55).max(1.0);
    let smooth = if step > 1.0 { blur(tone, step * 0.45) } else { tone.clone() };
    let n = (wide * 2.2 / step).ceil() as i32;
    let weight = |s: f32, i: i32| (-0.5 * (i as f32 * step / s).powi(2)).exp();
    let (sa, sb) = (-n..=n).fold((0.0, 0.0), |s, i| (s.0 + weight(sigma, i), s.1 + weight(wide, i)));
    let taps: Vec<(f32, f32)> = (0..=n)
        .map(|i| (i as f32 * step, (1.0 + gain) * weight(sigma, i) / sa - gain * weight(wide, i) / sb))
        .collect();
    let across = Plane::from_fn(tone.w, tone.h, |x, y| {
        let t = flow.get(x, y);
        let (nx, ny) = (-t[1], t[0]);
        let mut sum = smooth.get(x, y) * taps[0].1;
        for &(d, k) in &taps[1..] {
            let (dx, dy) = (nx * d, ny * d);
            sum += (smooth.sample(x as f32 + dx, y as f32 + dy) + smooth.sample(x as f32 - dx, y as f32 - dy)) * k;
        }
        sum
    });
    lic(&across, flow, along, 1.0)
}

/// Turns the result of [`flow_dog`] into ink: 0 is no ink and 1 is full ink. `level` is the
/// tone below which ink appears, and `hard` is the slope of the transition.
#[inline(always)]
pub fn ink(v: f32, level: f32, hard: f32) -> f32 {
    if v >= level { 0.0 } else { ((level - v) * hard).tanh() }
}

const DIRS: usize = 16;
const RINGS: [(f32, f32); 3] = [(0.34, 0.26), (0.66, 0.42), (1.0, 0.32)];
const ANGLES: usize = 48;
const SHAPES: usize = 6;

/// Anisotropic Kuwahara filter: each pixel takes the color of the calmest of eight sectors
/// around it. The sectors form an ellipse along the edge, so shapes stay sharp and areas
/// become brush marks that follow the image.
///
/// `radius` is the size of a brush mark. `stretch` = 0 gives round marks, and 1 gives long
/// marks. `focus` sets how strongly the calmest sector wins (4 is soft, 8 is crisp).
pub fn kuwahara(img: &Img, flow: &Flow, radius: f32, stretch: f32, focus: i32) -> Img {
    let radius = radius.clamp(1.0, 96.0);
    // The fourth value carries the squared length of the color, so the blur keeps the variance
    // between the samples. The variance selects the calmest sector.
    let source = img.map(|p| [p[0], p[1], p[2], p[0] * p[0] + p[1] * p[1] + p[2] * p[2]]);
    let source = blur(&source, radius * 0.16);
    // One table of sample offsets for each angle and each length of the ellipse.
    let mut tables = Vec::with_capacity(ANGLES * SHAPES * DIRS * RINGS.len());
    for shape in 0..SHAPES {
        let k = 1.0 + stretch * shape as f32 / (SHAPES - 1) as f32;
        for a in 0..ANGLES {
            let (s, c) = (std::f32::consts::PI * a as f32 / ANGLES as f32).sin_cos();
            for d in 0..DIRS {
                let (sd, cd) = (std::f32::consts::TAU * d as f32 / DIRS as f32).sin_cos();
                for (r, _) in RINGS {
                    let (u, v) = (cd * r * radius * k, sd * r * radius / k);
                    tables.push(((u * c - v * s).round() as i32, (u * s + v * c).round() as i32));
                }
            }
        }
    }
    let block = DIRS * RINGS.len();
    let (w, h) = (img.w as i32, img.h as i32);
    let reach = (radius * (1.0 + stretch)).ceil() as i32 + 1;
    let flat: Vec<isize> = tables.iter().map(|t| t.1 as isize * w as isize + t.0 as isize).collect();
    let total: f32 = RINGS.iter().map(|r| r.1).sum::<f32>() * 2.0 + 0.5;
    let out = Img::from_fn(img.w, img.h, |x, y| {
        let f = flow.get(x, y);
        let mut angle = f[1].atan2(f[0]);
        if angle < 0.0 {
            angle += std::f32::consts::PI;
        }
        let a = (angle * (ANGLES as f32 / std::f32::consts::PI)).round() as usize % ANGLES;
        let shape = ((f[2] * (SHAPES - 1) as f32).round() as usize).min(SHAPES - 1);
        let first = (shape * ANGLES + a) * block;
        let (xi, yi) = (x as i32, y as i32);
        let mut dirs = [[0.0f32; 4]; DIRS];
        if xi >= reach && yi >= reach && xi < w - reach && yi < h - reach {
            let here = (y * img.w + x) as isize;
            for (d, t) in dirs.iter_mut().zip(flat[first..first + block].chunks_exact(RINGS.len())) {
                for (o, r) in t.iter().zip(&RINGS) {
                    *d = d.add(source.v[(here + o) as usize].mul(r.1));
                }
            }
        } else {
            for (d, t) in dirs.iter_mut().zip(tables[first..first + block].chunks_exact(RINGS.len())) {
                for (o, r) in t.iter().zip(&RINGS) {
                    *d = d.add(source.at(xi + o.0, yi + o.1).mul(r.1));
                }
            }
        }
        let center = source.get(x, y).mul(0.5);
        let (mut sum, mut weight) = ([0.0f32; 4], 0.0);
        for i in 0..DIRS / 2 {
            // A sector is one direction and one half of each neighbor direction.
            let side = dirs[(2 * i + DIRS - 1) % DIRS].add(dirs[2 * i + 1]).mul(0.5);
            let m = dirs[2 * i].add(side).add(center).mul(1.0 / total);
            let var = (m[3] - m[0] * m[0] - m[1] * m[1] - m[2] * m[2]).max(0.0);
            // The small constant stops noise from choosing the sector in a flat area.
            let k = (1.0 / (var + 2e-4)).powi(focus);
            sum = sum.add(m.mul(k));
            weight += k;
        }
        sum.mul(1.0 / weight)
    });
    out.zip(img, |p, i| [p[0], p[1], p[2], i[3]])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::filters::gallery::noise::normal;

    /// A dark disk on a light background.
    fn disk(n: usize, r: f32) -> Img {
        let c = n as f32 / 2.0;
        Img::from_fn(n, n, |x, y| {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            let v = 0.2 + 0.6 * (d - r).clamp(0.0, 1.0);
            [v, v, v, 1.0]
        })
    }

    #[test]
    fn the_flow_follows_the_outline_of_a_disk() {
        let flow = flow_of(&disk(101, 30.0), 2.0, (1.0, 0.0));
        for a in 0..24 {
            let (s, c) = (a as f32 * std::f32::consts::TAU / 24.0).sin_cos();
            let f = flow.get((50.5 + 30.0 * c) as usize, (50.5 + 30.0 * s) as usize);
            let across = (f[0] * c + f[1] * s).abs();
            assert!(across < 0.12, "angle {a}: {f:?}");
            assert!(f[2] > 0.8 && f[3] > 0.01);
        }
        let flat = flow_of(&Img { w: 9, h: 9, v: vec![[0.5; 4]; 81] }, 2.0, (0.6, 0.8));
        assert!(flat.v.iter().all(|f| (f[0].abs() - 0.6).abs() < 1e-3 && (f[1].abs() - 0.8).abs() < 1e-3), "{:?}", flat.v[40]);
    }

    #[test]
    fn kuwahara_removes_noise_and_keeps_the_edge() {
        let clean = Img::from_fn(80, 80, |x, _| if x < 40 { [0.2, 0.3, 0.4, 1.0] } else { [0.8, 0.7, 0.6, 1.0] });
        let mut noisy = clean.clone();
        noisy.update(|x, y, p| {
            let n = normal(x as i32, y as i32, 4) * 0.05;
            [p[0] + n, p[1] + n, p[2] + n, p[3]]
        });
        let flow = flow_of(&noisy, 3.0, (1.0, 0.0));
        let out = kuwahara(&noisy, &flow, 6.0, 1.0, 4);
        let error = |img: &Img| img.v.iter().zip(&clean.v).map(|(a, b)| (a[0] - b[0]).abs()).sum::<f32>() / img.v.len() as f32;
        assert!(error(&out) < error(&noisy) * 0.55, "{} {}", error(&out), error(&noisy));
        for y in 10..70 {
            assert!(out.get(37, y)[0] < 0.32 && out.get(42, y)[0] > 0.68, "row {y}: the edge is soft");
        }
    }

    #[test]
    fn lines_appear_at_edges_and_not_in_flat_areas() {
        let img = disk(101, 30.0);
        let flow = flow_of(&img, 2.0, (1.0, 0.0));
        let dog = flow_dog(&img.map(|p| p[0]), &flow, 1.0, 8.0, 4.0);
        let at = |r: f32| ink(dog.get((50.5 + r) as usize, 50), 0.0, 10.0);
        assert!(at(29.0) > 0.5, "ink on the dark side of the edge: {}", at(29.0));
        assert!(at(5.0) == 0.0 && at(45.0) == 0.0);
    }

    #[test]
    fn an_average_along_the_flow_keeps_a_disk() {
        let img = disk(101, 30.0);
        let flow = flow_of(&img, 2.0, (1.0, 0.0));
        let out = lic(&img, &flow, 8.0, 1.0);
        let worst = out.v.iter().zip(&img.v).map(|(a, b)| (a[0] - b[0]).abs()).fold(0.0, f32::max);
        assert!(worst < 0.35, "{worst}");
        let one = Img { w: 1, h: 1, v: vec![[0.5; 4]] };
        assert_eq!(lic(&one, &flow_of(&one, 1.0, (1.0, 0.0)), 5.0, 1.0).v[0][0], 0.5);
    }
}
