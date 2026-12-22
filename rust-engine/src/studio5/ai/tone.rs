//! Automatic corrections of light and color: haze, low light, white balance, color transfer, the
//! palette of an image, and the angle that makes a photo level.

use rayon::prelude::*;

use super::img::{self, Plane, guided_filter, lab, lab_to_srgb8, quantile, round_u8, split_rgb, to_linear};
use super::progress::Step;
use crate::rt_core::raster::Surface;

// ---------------------------------------------------------------------------------------------
// Haze (He, Sun and Tang 2009)
// ---------------------------------------------------------------------------------------------

/// The smallest value in a square window with radius `r`.
fn window_min(p: &Plane, r: usize) -> Plane {
    let rows =
        |p: &Plane| Plane::from_fn(p.w, p.h, |x, y| p.row(y)[x.saturating_sub(r)..(x + r + 1).min(p.w)].iter().fold(f32::INFINITY, |a, b| a.min(*b)));
    rows(&rows(p).transposed()).transposed()
}

/// Removes haze with the dark channel prior: in clear air, each small area has a pixel with a
/// very low value in one channel. Returns the result and the color of the haze.
pub fn dehaze(s: &Surface, strength: f32, step: &Step) -> Result<(Surface, [u8; 3]), String> {
    let (w, h) = (s.w as usize, s.h as usize);
    let rgb = split_rgb(s);
    let r = (w.min(h) / 80).clamp(1, 15);
    let low =
        Plane::from_fn(w, h, |x, y| if s.data[(y * w + x) * 4 + 3] < 8 { 255.0 } else { rgb[0].at(x, y).min(rgb[1].at(x, y)).min(rgb[2].at(x, y)) });
    let dark = window_min(&low, r);
    step.set(0.3)?;
    // The air light is the mean color of the haziest 0.1 % of the pixels.
    let limit = dark.quantile(0.999);
    let (mut air, mut n) = ([0.0f64; 3], 0.0f64);
    for i in (0..w * h).filter(|i| dark.data[*i] >= limit && s.data[i * 4 + 3] >= 8) {
        n += 1.0;
        (0..3).for_each(|c| air[c] += rgb[c].data[i] as f64);
    }
    let air = air.map(|v| ((v / n.max(1.0)) as f32).max(1.0));
    let ratio = Plane::from_fn(w, h, |x, y| (0..3).map(|c| rgb[c].at(x, y) / air[c]).fold(1.0, f32::min));
    let rough = window_min(&ratio, r).map(|v| 1.0 - 0.95 * strength * v);
    step.set(0.6)?;
    let t = guided_filter(&img::luma(s).map(|v| v / 255.0), &rough, r * 4, 1e-3);
    let mut out = s.clone_surface();
    out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let t = t.at(x, y).clamp(0.1, 1.0);
            for c in 0..3 {
                row[x * 4 + c] = round_u8((rgb[c].at(x, y) - air[c]) / t + air[c]);
            }
        }
    });
    step.set(1.0)?;
    Ok((out, air.map(round_u8)))
}

// ---------------------------------------------------------------------------------------------
// Low light (Guo, Li and Ling 2017)
// ---------------------------------------------------------------------------------------------

/// Makes dark areas brighter: the largest channel gives the light of each pixel, a guided filter
/// makes this light smooth, and the image is divided by a power of it.
pub fn low_light(s: &Surface, strength: f32) -> Surface {
    let (w, h) = (s.w as usize, s.h as usize);
    let rgb = split_rgb(s).map(|p| p.map(|v| v / 255.0));
    let top = rgb[0].zip(&rgb[1], f32::max).zip(&rgb[2], f32::max);
    let light = guided_filter(&top, &top, (w.max(h) / 60).clamp(2, 40), 2e-3);
    let power = 0.8 * strength.clamp(0.0, 1.0);
    let mut out = s.clone_surface();
    out.data.par_chunks_mut(w.max(1) * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            // The light is not below the pixel itself, so no channel goes above white.
            let gain = light.at(x, y).max(top.at(x, y)).clamp(0.02, 1.0).powf(-power);
            (0..3).for_each(|c| row[x * 4 + c] = img::unit_to_u8(rgb[c].at(x, y) * gain));
        }
    });
    out
}

// ---------------------------------------------------------------------------------------------
// White balance
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Estimator {
    /// The median of the other estimates.
    Combined,
    /// The mean color of a scene is gray (Buchsbaum 1980).
    GrayWorld,
    /// The brightest surface is white (Land 1977).
    WhitePatch,
    /// A power mean between the two (Finlayson and Trezzi 2004).
    ShadesOfGray,
    /// The mean color difference at edges is gray (van de Weijer et al. 2007).
    GrayEdge,
}

/// The color of the light in linear RGB. The mean of the three values is 1.
pub fn light_color(s: &Surface, e: Estimator) -> [f32; 3] {
    let w = s.w as usize;
    // Clipped and transparent pixels do not show the color of the light.
    let usable = |p: &[u8]| p[3] >= 128 && p[..3].iter().all(|v| *v < 250) && p[..3].iter().any(|v| *v > 6);
    let stride = (s.data.len() / 4 / 400_000).max(1);
    let px: Vec<usize> = (0..s.data.len() / 4).step_by(stride).filter(|i| usable(&s.data[i * 4..i * 4 + 4])).collect();
    if px.is_empty() {
        return [1.0; 3];
    }
    let mean = |power: f64, f: &dyn Fn(usize, usize) -> f32| -> [f32; 3] {
        std::array::from_fn(|c| (px.iter().map(|i| (f(*i, c) as f64).powf(power)).sum::<f64>() / px.len() as f64).powf(1.0 / power) as f32)
    };
    let value = |i: usize, c: usize| to_linear(s.data[i * 4 + c]);
    let one = |e: Estimator| -> [f32; 3] {
        let v = match e {
            Estimator::GrayWorld | Estimator::Combined => mean(1.0, &value),
            Estimator::WhitePatch => std::array::from_fn(|c| quantile(&mut px.iter().map(|i| value(*i, c)).collect::<Vec<_>>(), 0.985)),
            Estimator::ShadesOfGray => mean(6.0, &value),
            Estimator::GrayEdge => mean(1.0, &|i, c| {
                let at = |j: usize| if j * 4 + 3 < s.data.len() { value(j, c) } else { value(i, c) };
                (at(i + 1) - value(i, c)).hypot(at(i + w) - value(i, c))
            }),
        };
        let m = (v[0] + v[1] + v[2]) / 3.0;
        if m > 1e-6 && v.iter().all(|x| *x > 1e-6) { v.map(|x| x / m) } else { [1.0; 3] }
    };
    if e != Estimator::Combined {
        return one(e);
    }
    let all = [Estimator::GrayWorld, Estimator::WhitePatch, Estimator::ShadesOfGray, Estimator::GrayEdge].map(one);
    let v: [f32; 3] = std::array::from_fn(|c| {
        let mut l = all.map(|a| a[c]);
        l.sort_by(f32::total_cmp);
        0.5 * (l[1] + l[2])
    });
    let m = (v[0] + v[1] + v[2]) / 3.0;
    v.map(|x| x / m)
}

/// Removes the color of the light. The luminance of gray stays.
pub fn white_balance(s: &Surface, light: [f32; 3], strength: f32) -> Surface {
    let gain = light.map(|v| (1.0 / v.clamp(0.1, 10.0)).powf(strength));
    let y = 0.2126 / gain[0].recip() + 0.7152 / gain[1].recip() + 0.0722 / gain[2].recip();
    let table: [[u8; 256]; 3] = std::array::from_fn(|c| std::array::from_fn(|v| img::from_linear(to_linear(v as u8) * gain[c] / y)));
    let mut out = s.clone_surface();
    out.data.par_chunks_mut(4096).for_each(|px| px.chunks_exact_mut(4).for_each(|p| (0..3).for_each(|c| p[c] = table[c][p[c] as usize])));
    out
}

// ---------------------------------------------------------------------------------------------
// Color transfer
// ---------------------------------------------------------------------------------------------

/// Gives an image the colors of another image. `transport` uses sliced optimal transport (Pitié,
/// Kokaram and Dahyot 2007), which matches the complete color distribution. Without it, only the
/// mean and the spread of each Lab channel match (Reinhard et al. 2001).
pub fn transfer_color(s: &Surface, reference: &Surface, transport: bool, strength: f32, step: &Step) -> Result<Surface, String> {
    let read = |s: &Surface| -> Vec<[f32; 3]> { s.data.par_chunks_exact(4).filter(|p| p[3] >= 128).map(|p| lab([p[0], p[1], p[2]])).collect() };
    let (from, to) = (read(s), read(reference));
    if from.is_empty() || to.is_empty() {
        return Err("One of the images has no opaque pixel".into());
    }
    let mut now: Vec<[f32; 3]> = s.data.par_chunks_exact(4).map(|p| lab([p[0], p[1], p[2]])).collect();
    if transport {
        const ROUNDS: usize = 12;
        const STEPS: usize = 256;
        let mut rng = img::Rng(77);
        let thin = |v: &[[f32; 3]]| -> Vec<[f32; 3]> { v.iter().step_by((v.len() / 60_000).max(1)).copied().collect() };
        let (goal, mut sample) = (thin(&to), thin(&from));
        for round in 0..ROUNDS {
            step.set(round as f32 / ROUNDS as f32)?;
            for axis in random_axes(&mut rng, round == 0) {
                let line = |v: &[[f32; 3]]| -> Vec<f32> {
                    let mut l: Vec<f32> = v.par_iter().map(|p| img::dot(*p, axis)).collect();
                    l.par_sort_unstable_by(f32::total_cmp);
                    (0..=STEPS).map(|i| l[(l.len() - 1) * i / STEPS]).collect()
                };
                let (a, b) = (line(&sample), line(&goal));
                // The map between the two sorted lists is the optimal transport on this axis.
                let shift = |p: &mut [f32; 3]| {
                    let v = img::dot(*p, axis);
                    let k = a.partition_point(|q| *q <= v).clamp(1, STEPS);
                    let t = ((v - a[k - 1]) / (a[k] - a[k - 1]).max(1e-4)).clamp(0.0, 1.0);
                    let d = b[k - 1] + (b[k] - b[k - 1]) * t - v;
                    (0..3).for_each(|c| p[c] += d * axis[c]);
                };
                now.par_iter_mut().with_min_len(1024).for_each(shift);
                sample.par_iter_mut().with_min_len(1024).for_each(shift);
            }
        }
    } else {
        let stats = |v: &[[f32; 3]]| -> [(f32, f32); 3] {
            std::array::from_fn(|c| {
                let m = v.iter().map(|p| p[c] as f64).sum::<f64>() / v.len() as f64;
                let d = v.iter().map(|p| (p[c] as f64 - m).powi(2)).sum::<f64>() / v.len() as f64;
                (m as f32, d.sqrt() as f32)
            })
        };
        let (a, b) = (stats(&from), stats(&to));
        now.par_iter_mut().for_each(|p| (0..3).for_each(|c| p[c] = (p[c] - a[c].0) * (b[c].1 / a[c].1.max(0.5)).min(4.0) + b[c].0));
    }
    let mut out = s.clone_surface();
    out.data.par_chunks_exact_mut(4).zip(&now).for_each(|(p, q)| {
        let old = lab([p[0], p[1], p[2]]);
        let c = lab_to_srgb8(std::array::from_fn(|c| old[c] + (q[c] - old[c]) * strength));
        p[..3].copy_from_slice(&c);
    });
    step.set(1.0)?;
    Ok(out)
}

/// Three perpendicular directions. The first set is the axes of the color space.
fn random_axes(rng: &mut img::Rng, plain: bool) -> [[f32; 3]; 3] {
    if plain {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    let unit = |v: [f32; 3]| {
        let l = img::dot(v, v).sqrt().max(1e-6);
        v.map(|x| x / l)
    };
    let a = unit([rng.normal(), rng.normal(), rng.normal() + 1e-3]);
    let b = [rng.normal(), rng.normal() + 1e-3, rng.normal()];
    let k = img::dot(a, b);
    let b = unit([b[0] - k * a[0], b[1] - k * a[1], b[2] - k * a[2]]);
    [a, b, [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]]
}

// ---------------------------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Swatch {
    pub color: [u8; 3],
    pub name: &'static str,
    /// The part of the opaque pixels with this color, 0 to 1.
    pub share: f32,
}

const NAMES: &[(&str, [u8; 3])] = &[
    ("black", [0, 0, 0]),
    ("dark gray", [70, 70, 70]),
    ("gray", [128, 128, 128]),
    ("light gray", [200, 200, 200]),
    ("white", [255, 255, 255]),
    ("red", [220, 20, 30]),
    ("dark red", [120, 10, 20]),
    ("pink", [255, 170, 190]),
    ("magenta", [220, 30, 160]),
    ("purple", [120, 40, 150]),
    ("dark purple", [60, 25, 80]),
    ("lavender", [190, 170, 230]),
    ("navy", [15, 25, 80]),
    ("blue", [30, 70, 210]),
    ("sky blue", [120, 190, 240]),
    ("cyan", [40, 210, 220]),
    ("teal", [10, 120, 125]),
    ("green", [40, 160, 60]),
    ("dark green", [20, 80, 35]),
    ("light green", [160, 220, 130]),
    ("olive", [120, 120, 40]),
    ("yellow", [250, 225, 40]),
    ("cream", [250, 240, 205]),
    ("beige", [220, 195, 160]),
    ("gold", [205, 160, 50]),
    ("orange", [245, 140, 30]),
    ("salmon", [240, 140, 115]),
    ("brown", [130, 80, 45]),
    ("dark brown", [70, 42, 25]),
];

/// The nearest name of a color in Lab.
pub fn color_name(c: [u8; 3]) -> &'static str {
    let l = lab(c);
    NAMES.iter().map(|(n, v)| (img::dist2(lab(*v), l), *n)).min_by(|a, b| a.0.total_cmp(&b.0)).map_or("", |b| b.1)
}

/// The main colors of an image (k-means in Lab), the most frequent first.
pub fn palette(s: &Surface, count: usize) -> Vec<Swatch> {
    let stride = (s.data.len() / 4 / 40_000).max(1) | 1;
    let px: Vec<[f32; 3]> = s.data.chunks_exact(4).step_by(stride).filter(|p| p[3] >= 128).map(|p| lab([p[0], p[1], p[2]])).collect();
    if px.is_empty() || count == 0 {
        return Vec::new();
    }
    // The first centers are far from each other, but a single odd pixel does not become a center:
    // each new center is the 98 % quantile of the distances.
    let mean: [f32; 3] = std::array::from_fn(|c| px.iter().map(|p| p[c]).sum::<f32>() / px.len() as f32);
    let mut centers = vec![mean];
    while centers.len() < count {
        let mut d: Vec<(f32, usize)> =
            px.iter().enumerate().map(|(i, p)| (centers.iter().map(|c| img::dist2(*p, *c)).fold(f32::INFINITY, f32::min), i)).collect();
        let k = (d.len() - 1) * 98 / 100;
        let at = *d.select_nth_unstable_by(k, |a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))).1;
        if at.0 < 4.0 {
            break;
        }
        centers.push(px[at.1]);
    }
    let mut sums = vec![([0.0f64; 3], 0.0f64); centers.len()];
    for _ in 0..12 {
        sums = vec![([0.0; 3], 0.0); centers.len()];
        for p in &px {
            let k = (0..centers.len()).min_by(|a, b| img::dist2(centers[*a], *p).total_cmp(&img::dist2(centers[*b], *p))).unwrap_or(0);
            (0..3).for_each(|c| sums[k].0[c] += p[c] as f64);
            sums[k].1 += 1.0;
        }
        for (c, (s, n)) in centers.iter_mut().zip(&sums) {
            if *n > 0.0 {
                *c = s.map(|v| (v / n) as f32);
            }
        }
    }
    let mut out: Vec<Swatch> = centers
        .iter()
        .zip(&sums)
        .filter(|(_, s)| s.1 > 0.0)
        .map(|(c, s)| {
            let color = lab_to_srgb8(*c);
            Swatch { color, name: color_name(color), share: (s.1 / px.len() as f64) as f32 }
        })
        .collect();
    out.sort_by(|a, b| b.share.total_cmp(&a.share));
    out
}

// ---------------------------------------------------------------------------------------------
// Straighten
// ---------------------------------------------------------------------------------------------

/// The rotation of the horizon and of the vertical lines, in degrees. A positive angle means that
/// lines go down to the right, so the image needs a rotation in the other direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tilt {
    pub degrees: f32,
    /// How much of the line length agrees with the angle, 0 to 1.
    pub confidence: f32,
    pub lines: usize,
}

/// Finds straight lines near the two axes and returns their common angle. The method groups
/// pixels with a similar gradient direction and fits a line to each group.
pub fn tilt(s: &Surface, limit: f32) -> Option<Tilt> {
    let (w, h) = (s.w as usize, s.h as usize);
    if w < 16 || h < 16 {
        return None;
    }
    let (fw, fh) = img::fit(w, h, 1600);
    let small = img::resize_surface(s, fw, fh);
    let y = img::luma(&small).gauss(0.8);
    let (gx, gy) = y.gradients();
    let size = gx.zip(&gy, f32::hypot);
    let strong = (size.quantile(0.9) * 0.5).max(2.0);
    // 1: near a horizontal line, 2: near a vertical line, with the sign of the gradient.
    let reach = (limit + 2.0).to_radians().tan();
    let class: Vec<u8> = (0..fw * fh)
        .map(|i| {
            let (x, yy) = (i % fw, i / fw);
            if size.data[i] < strong || x < 2 || yy < 2 || x + 2 >= fw || yy + 2 >= fh {
                return 0;
            }
            let (a, b) = (gx.data[i], gy.data[i]);
            if a.abs() <= reach * b.abs() {
                1 + (b < 0.0) as u8
            } else if b.abs() <= reach * a.abs() {
                3 + (a < 0.0) as u8
            } else {
                0
            }
        })
        .collect();
    let groups = img::regions(&class, fw, fh);
    // Weighted sums of each group: weight, x, y, xx, xy, yy.
    let mut sums = vec![[0.0f64; 6]; groups.sizes.len()];
    for (i, l) in groups.labels.iter().enumerate().filter(|(i, _)| class[*i] > 0) {
        let (g, x, y) = (size.data[i] as f64, (i % fw) as f64, (i / fw) as f64);
        for (s, v) in sums[*l as usize].iter_mut().zip([1.0, x, y, x * x, x * y, y * y]) {
            *s += g * v;
        }
    }
    let least = (fw.min(fh) as f64 / 12.0).max(12.0);
    let mut lines: Vec<(f32, f32)> = Vec::new();
    for (k, s) in sums.iter().enumerate().filter(|(_, s)| s[0] > 0.0) {
        let kind = class[groups.first[k] as usize];
        let (mx, my) = (s[1] / s[0], s[2] / s[0]);
        let (xx, xy, yy) = (s[3] / s[0] - mx * mx, s[4] / s[0] - mx * my, s[5] / s[0] - my * my);
        let root = ((xx - yy) * (xx - yy) + 4.0 * xy * xy).sqrt();
        let (long, thin) = (0.5 * (xx + yy + root), (0.5 * (xx + yy - root)).max(0.0));
        let length = (12.0 * long).sqrt();
        // A line is long and thin. A curved edge has a larger thickness.
        if length < least || thin.sqrt() > 1.5 + 0.004 * length {
            continue;
        }
        let angle = 0.5 * (2.0 * xy).atan2(xx - yy).to_degrees();
        let off = if kind <= 2 {
            angle
        } else if angle > 0.0 {
            angle - 90.0
        } else {
            angle + 90.0
        };
        if off.abs() as f32 <= limit {
            // The accuracy of the angle grows with the length.
            lines.push((off as f32, (length * length / (1.0 + thin)) as f32));
        }
    }
    let total: f32 = lines.iter().map(|l| l.1).sum();
    if lines.is_empty() || total <= 0.0 {
        return None;
    }
    // The angle with the most support, then the weighted mean of the lines that agree.
    let support = |a: f32| lines.iter().map(|l| l.1 * (-0.5 * ((l.0 - a) / 0.4).powi(2)).exp()).sum::<f32>();
    let best = lines.iter().map(|l| (support(l.0), l.0)).max_by(|a, b| a.0.total_cmp(&b.0))?.1;
    let mut angle = best;
    for _ in 0..5 {
        let (mut s, mut n) = (0.0, 1e-9);
        for l in &lines {
            let k = l.1 * (-0.5 * ((l.0 - angle) / 0.4).powi(2)).exp();
            s += k * l.0;
            n += k;
        }
        angle = s / n;
    }
    let agree: Vec<&(f32, f32)> = lines.iter().filter(|l| (l.0 - angle).abs() < 1.0).collect();
    Some(Tilt { degrees: angle, confidence: agree.iter().map(|l| l.1).sum::<f32>() / total, lines: agree.len() })
}

/// Rotates an image around its center by `degrees` clockwise, with bicubic interpolation. The
/// size stays, and the corners become transparent.
pub fn rotate(s: &Surface, degrees: f32) -> Surface {
    let (w, h) = (s.w as usize, s.h as usize);
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
    let cubic = |t: f32| -> [f32; 4] {
        let (t2, t3) = (t * t, t * t * t);
        [-0.5 * t3 + t2 - 0.5 * t, 1.5 * t3 - 2.5 * t2 + 1.0, -1.5 * t3 + 2.0 * t2 + 0.5 * t, 0.5 * t3 - 0.5 * t2]
    };
    let mut out = Surface::blank(s.w, s.h);
    out.data.par_chunks_mut(w.max(1) * 4).enumerate().for_each(|(y, row)| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let (sx, sy) = (cos * dx + sin * dy + cx - 0.5, -sin * dx + cos * dy + cy - 0.5);
            let (x0, y0) = (sx.floor(), sy.floor());
            let (kx, ky) = (cubic(sx - x0), cubic(sy - y0));
            let (mut c, mut a) = ([0.0f32; 3], 0.0f32);
            for (j, ky) in ky.iter().enumerate() {
                for (i, kx) in kx.iter().enumerate() {
                    let (px, py) = (x0 as i64 + i as i64 - 1, y0 as i64 + j as i64 - 1);
                    if px >= 0 && py >= 0 && px < w as i64 && py < h as i64 {
                        let p = &s.data[(py as usize * w + px as usize) * 4..][..4];
                        let k = kx * ky * p[3] as f32 / 255.0;
                        a += k;
                        (0..3).for_each(|q| c[q] += k * p[q] as f32);
                    }
                }
            }
            if a > 0.002 {
                (0..3).for_each(|q| o[q] = round_u8(c[q] / a));
                o[3] = img::unit_to_u8(a);
            }
        }
    });
    out
}

/// The largest rectangle with the same proportions that has no transparent corner after a
/// rotation of the image: x, y, width, height.
pub fn level_crop(w: u32, h: u32, degrees: f32) -> [u32; 4] {
    let (s, c) = (degrees.to_radians().sin().abs(), degrees.to_radians().cos().abs());
    let (fw, fh) = (w as f32, h as f32);
    // The corner of the inner rectangle must stay inside both pairs of image sides.
    let k = (fw / (fw * c + fh * s)).min(fh / (fw * s + fh * c)).min(1.0);
    // The interpolation mixes the outermost pixels with transparent ones.
    let edge = if s > 1e-5 { 2.0 } else { 0.0 };
    let (nw, nh) = (((fw * k).floor() - edge).max(1.0) as u32, ((fh * k).floor() - edge).max(1.0) as u32);
    [(w - nw) / 2, (h - nh) / 2, nw, nh]
}

#[cfg(test)]
mod tests {
    use super::super::progress::Progress;
    use super::super::testimg::{clouds, compose, coverage, psnr};
    use super::*;

    fn landscape(tilt: f32) -> Surface {
        let (w, h) = (480usize, 320usize);
        let k = tilt.to_radians().tan();
        let ground = coverage(w, h, |x, y| (y - 190.0 - k * (x - 240.0)) * (1.0 + k * k).sqrt().recip());
        compose(
            w,
            h,
            |x, y| [90.0 + 40.0 * clouds(x, y, 90.0, 3), 140.0, 220.0],
            |x, y| [60.0 + 60.0 * clouds(x, y, 12.0, 4), 110.0, 50.0],
            &ground,
            3.0,
            6,
        )
    }

    #[test]
    fn the_angle_of_the_horizon_is_exact() {
        for a in [-7.3f32, -2.0, -0.4, 0.0, 0.8, 3.1, 9.0] {
            let t = tilt(&landscape(a), 15.0).unwrap();
            assert!((t.degrees - a).abs() < 0.3, "true {a}, found {t:?}");
        }
        assert!(tilt(&Surface::blank(40, 40), 15.0).is_none());
    }

    #[test]
    fn a_rotation_makes_the_horizon_level() {
        let s = landscape(4.0);
        let r = rotate(&s, -4.0);
        let [x, y, w, h] = level_crop(480, 320, 4.0);
        let mut cut = Surface::blank(w, h);
        for j in 0..h {
            for i in 0..w {
                cut.set_pixel(i, j, r.get_pixel(x + i, y + j));
            }
        }
        assert!(cut.data.chunks_exact(4).all(|p| p[3] >= 250), "the crop has no transparent corner");
        assert!(tilt(&cut, 15.0).unwrap().degrees.abs() < 0.3);
        assert!(w > 400 && psnr(&rotate(&s, 0.0), &s) > 60.0);
    }

    #[test]
    fn haze_is_removed() {
        let clean = compose(
            240,
            160,
            |x, y| [30.0 + 150.0 * clouds(x, y, 14.0, 1), 20.0 + 140.0 * clouds(x, y, 18.0, 2), 10.0 + 100.0 * clouds(x, y, 11.0, 3)],
            |_, _| [0.0; 3],
            &coverage(240, 160, |x, y| 3.0 - (x % 12.0 - 6.0).hypot(y % 12.0 - 6.0)),
            0.0,
            1,
        );
        let mut hazy = clean.clone_surface();
        for (i, p) in hazy.data.chunks_exact_mut(4).enumerate() {
            let t = 0.35 + 0.4 * (i / 240) as f32 / 160.0;
            (0..3).for_each(|c| p[c] = round_u8(p[c] as f32 * t + 215.0 * (1.0 - t)));
        }
        let (out, _) = dehaze(&hazy, 1.0, &Progress::default().whole()).unwrap();
        assert!(psnr(&out, &clean) > psnr(&hazy, &clean) + 4.0, "{} {}", psnr(&out, &clean), psnr(&hazy, &clean));
        let (same, _) = dehaze(&hazy, 0.0, &Progress::default().whole()).unwrap();
        assert!(psnr(&same, &hazy) > 55.0);
    }

    #[test]
    fn low_light_gets_brighter_without_clipping() {
        let s = compose(160, 100, |x, _| [8.0 + x * 0.1, 14.0, 20.0], |_, _| [235.0, 230.0, 220.0], &coverage(160, 100, |x, _| x - 120.0), 0.0, 1);
        let out = low_light(&s, 1.0);
        assert!(out.get_pixel(30, 50).b > 60 && out.get_pixel(150, 50).r < 252);
        assert_eq!(low_light(&s, 0.0).data, s.data);
    }

    #[test]
    fn a_color_cast_is_measured_and_removed() {
        let clean = compose(
            200,
            140,
            |x, y| {
                let v = 40.0 + 170.0 * clouds(x, y, 20.0, 5);
                [v, v, v]
            },
            |x, y| [30.0 + 180.0 * clouds(x, y, 9.0, 1), 30.0 + 180.0 * clouds(x, y, 9.0, 7), 30.0 + 180.0 * clouds(x, y, 9.0, 9)],
            &coverage(200, 140, |x, _| x - 100.0),
            0.0,
            1,
        );
        let truth = [1.25f32, 1.0, 0.75];
        let mut cast = clean.clone_surface();
        cast.data.chunks_exact_mut(4).for_each(|p| (0..3).for_each(|c| p[c] = img::from_linear(to_linear(p[c]) * truth[c] * 0.8)));
        for e in [Estimator::Combined, Estimator::GrayWorld, Estimator::ShadesOfGray, Estimator::GrayEdge, Estimator::WhitePatch] {
            let l = light_color(&cast, e);
            let err = (0..3).map(|c| (l[c] - truth[c]).abs()).fold(0.0, f32::max);
            assert!(err < 0.12, "{e:?}: {l:?}");
            let fixed = white_balance(&cast, l, 1.0);
            let p = fixed.get_pixel(40, 70);
            assert!(p.r.abs_diff(p.g) < 14 && p.b.abs_diff(p.g) < 14, "{e:?}: {p:?}");
        }
        assert_eq!(light_color(&Surface::blank(4, 4), Estimator::Combined), [1.0; 3]);
    }

    #[test]
    fn color_transfer_matches_the_distribution() {
        let flat = coverage(120, 90, |_, _| -9.0);
        let a = compose(120, 90, |x, y| [80.0 + 60.0 * clouds(x, y, 20.0, 1), 90.0, 100.0], |_, _| [0.0; 3], &flat, 6.0, 1);
        let b = compose(120, 90, |x, y| [200.0, 120.0 + 50.0 * clouds(x, y, 20.0, 2), 60.0], |_, _| [0.0; 3], &flat, 4.0, 2);
        let mean = |s: &Surface| -> [f32; 3] { split_rgb(s).map(|p| p.mean()) };
        for transport in [false, true] {
            let out = transfer_color(&a, &b, transport, 1.0, &Progress::default().whole()).unwrap();
            for c in 0..3 {
                assert!((mean(&out)[c] - mean(&b)[c]).abs() < 6.0, "{transport} {:?} {:?}", mean(&out), mean(&b));
            }
            let zero = transfer_color(&a, &b, transport, 0.0, &Progress::default().whole()).unwrap();
            assert!(psnr(&zero, &a) > 45.0);
        }
        assert!(transfer_color(&a, &Surface::blank(3, 3), true, 1.0, &Progress::default().whole()).is_err());
    }

    #[test]
    fn the_palette_has_the_colors_with_names_and_shares() {
        let s = compose(
            100,
            100,
            |_, y| if y < 60.0 { [30.0, 70.0, 210.0] } else { [250.0, 225.0, 40.0] },
            |_, _| [220.0, 20.0, 30.0],
            &coverage(100, 100, |x, _| 9.5 - x),
            0.0,
            1,
        );
        let p = palette(&s, 3);
        let names: Vec<&str> = p.iter().map(|s| s.name).collect();
        assert_eq!(names, ["blue", "yellow", "red"]);
        assert!((p.iter().map(|s| s.share).sum::<f32>() - 1.0).abs() < 1e-3 && (p[0].share - 0.54).abs() < 0.03, "{p:?}");
        assert!(palette(&Surface::blank(9, 9), 5).is_empty());
        assert_eq!(color_name([250, 250, 250]), "white");
    }
}
