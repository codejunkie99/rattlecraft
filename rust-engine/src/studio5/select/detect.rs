//! Focus Area and Sky: selections from rules about the image.
//!
//! No function in this file uses a trained model. Focus Area measures the sharpness of the
//! edges. Sky looks for a smooth area at the top of the image. Both use the regions and the
//! minimum cut of Quick Selection to find the border.

use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{Value, json};

use super::lab::lab_image;
use super::mask::{self, Combine};
use super::maxflow::Graph;
use super::regions::{self, FEATURES, Mixture, RegionMap};
use super::{blur, quick, sources, wand};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::params::Params;

/// Standard deviation of the second blur that measures the sharpness.
const REBLUR: f32 = 1.0;

/// The blur at the edges of an image.
struct Sharpness {
    /// Standard deviation of the blur of each pixel at an edge. Other pixels have NaN.
    sigma: Vec<f32>,
    /// The length of the gradient.
    strength: Vec<f32>,
    noise: f32,
}

/// Measures the blur of each edge.
///
/// A second blur makes a sharp edge much weaker, but a blurred edge almost keeps its slope.
/// The ratio of the two slopes gives the blur of the edge (Zhuo and Sim, "Defocus map
/// estimation from a single image", 2011).
fn sharpness(img: &Surface, noise: Option<f32>) -> Sharpness {
    let (w, h) = (img.w as usize, img.h as usize);
    let light: Vec<f32> = lab_image(img).par_iter().with_min_len(4096).map(|c| c[0]).collect();
    // The noise is the median of the differences of diagonal neighbours (Haar wavelet).
    let noise = noise.unwrap_or_else(|| {
        let mut d: Vec<f32> = (0..h / 2)
            .flat_map(|y| (0..w / 2).map(move |x| (y * 2 * w + x * 2, w)))
            .map(|(i, w)| ((light[i] - light[i + 1] - light[i + w] + light[i + w + 1]) / 2.0).abs())
            .collect();
        if d.is_empty() {
            return 0.0;
        }
        let k = d.len() / 2;
        *d.select_nth_unstable_by(k, f32::total_cmp).1 / 0.6745
    });
    // A small first blur removes noise. Its effect is known, so the result does not contain it.
    let first = if noise > 0.3 { 0.8 } else { 0.4 };
    let a = blur::gaussian(&light, w, h, first, blur::Border::Repeat);
    let b = blur::gaussian(&a, w, h, REBLUR, blur::Border::Repeat);
    let slope = |v: &[f32], i: usize| {
        let (x, y) = (i % w, i / w);
        let gx = v[i + (x + 1 < w) as usize] - v[i - (x > 0) as usize];
        let gy = v[i + if y + 1 < h { w } else { 0 }] - v[i - if y > 0 { w } else { 0 }];
        (gx / 2.0, gy / 2.0)
    };
    let length: Vec<f32> = (0..w * h).into_par_iter().with_min_len(4096).map(|i| slope(&a, i)).map(|(x, y)| x.hypot(y)).collect();
    // The ratio is correct only at the center line of an edge. Next to the line, the second
    // blur makes the slope larger, so the edge looks like a very blurred edge.
    let center = |i: usize, (gx, gy): (f32, f32)| {
        let (x, y) = (i % w, i / w);
        // The next pixel in the direction of the gradient is one of the 8 neighbours.
        let (dx, dy) = ((gx / length[i]).round() as i64, (gy / length[i]).round() as i64);
        let at = |sign: i64| {
            let (x, y) = (x as i64 + sign * dx, y as i64 + sign * dy);
            if x < 0 || y < 0 || x >= w as i64 || y >= h as i64 { 0.0 } else { length[y as usize * w + x as usize] }
        };
        length[i] >= at(1) && length[i] >= at(-1)
    };
    let limit = 1.0f32.max(noise * 1.5);
    let (sigma, strength) = (0..w * h)
        .into_par_iter()
        .with_min_len(4096)
        .map(|i| {
            let s = length[i];
            if s < limit || !center(i, slope(&a, i)) {
                return (f32::NAN, 0.0);
            }
            let (x, y) = slope(&b, i);
            let r = s / x.hypot(y).max(1e-6);
            // sigma² + first² + 1/3 = REBLUR² / (r² - 1). The difference of the pixels on both
            // sides is a mean over 2 pixels, and 1/3 is the variance of this mean.
            let v = if r > 1.0001 { (REBLUR * REBLUR / (r * r - 1.0) - first * first - 1.0 / 3.0).max(0.0).sqrt() } else { 20.0 };
            (v.min(20.0), s)
        })
        .unzip();
    Sharpness { sigma, strength, noise }
}

/// The value that divides the edges best into sharp and blurred edges (method of Otsu).
fn divide(s: &Sharpness) -> f32 {
    const BINS: usize = 80;
    const MAX: f32 = 6.0;
    let mut bins = [0.0f64; BINS];
    for (v, g) in s.sigma.iter().zip(&s.strength).filter(|v| !v.0.is_nan()) {
        bins[((v / MAX * BINS as f32) as usize).min(BINS - 1)] += (*g as f64).min(10.0);
    }
    let total: f64 = bins.iter().sum();
    let mean: f64 = bins.iter().enumerate().map(|(i, b)| i as f64 * b).sum();
    let (mut below, mut sum) = (0.0, 0.0);
    let mut best = (0.0, BINS / 4);
    for (i, b) in bins.iter().enumerate() {
        below += b;
        sum += i as f64 * b;
        if below <= 0.0 || below >= total {
            continue;
        }
        let d = sum / below - (mean - sum) / (total - below);
        let between = below * (total - below) * d * d;
        if between > best.0 {
            best = (between, i + 1);
        }
    }
    best.1 as f32 / BINS as f32 * MAX
}

/// Finds the regions with the lowest cost. A positive `value` pulls a region into the result.
fn cut(map: &RegionMap, value: &[f32], border: f32) -> Vec<bool> {
    let sigma = map.mean_gradient.max(2.0);
    let mut g = Graph::new(value.len(), map.borders.len());
    for (i, v) in value.iter().enumerate() {
        let v = (v * 16.0).clamp(-1e8, 1e8) as i32;
        g.terminal(i, v.max(0), (-v).max(0));
    }
    for b in &map.borders {
        let e = b.gradient / sigma;
        let cost = (b.length * (border * (-0.5 * e * e).exp() + 0.3) * 16.0) as i32;
        g.edge(b.a as usize, b.b as usize, cost, cost);
    }
    g.solve();
    (0..value.len()).map(|i| g.on_source_side(i)).collect()
}

/// The mask of regions, with a border that follows the pixels of the image.
fn exact(map: &RegionMap, on: &[bool], soft: bool) -> Mask8 {
    let (w, h) = (map.image.w as usize, map.image.h as usize);
    let rough: Vec<bool> =
        (0..w * h).into_par_iter().with_min_len(4096).map(|i| on[map.label[i / w / map.scale * map.w + i % w / map.scale] as usize]).collect();
    let line = quick::cut_band(&map.image, &rough, map.scale as f32 + 2.5);
    if soft {
        wand::soft_edges(&map.image, &line)
    } else {
        Mask8 { w: map.image.w, h: map.image.h, data: line.iter().map(|&v| if v { 255 } else { 0 }).collect() }
    }
}

/// Selects the area that is in focus. `range` is the largest blur in pixels that counts as
/// sharp. `noise` is the noise of the image in units of L*.
pub fn focus_area(img: &Surface, range: Option<f32>, noise: Option<f32>, soft: bool) -> (Mask8, f32, f32) {
    let s = sharpness(img, noise);
    let limit = range.unwrap_or_else(|| divide(&s));
    let map = RegionMap::new(Arc::new(img.clone_surface()));
    let w = img.w as usize;
    let mut votes = vec![0.0f32; map.regions.len()];
    for (i, (v, g)) in s.sigma.iter().zip(&s.strength).enumerate() {
        if !v.is_nan() {
            let r = map.label[i / w / map.scale * map.w + i % w / map.scale] as usize;
            votes[r] += ((limit - v) / (0.3 * limit + 0.2)).clamp(-1.0, 1.0) * g.min(8.0);
        }
    }
    if votes.iter().all(|v| *v <= 0.0) {
        return (Mask8::new(img.w, img.h, 0), limit, s.noise);
    }
    // A region without edges has no vote. The border cost gives it to one of its neighbours,
    // and the small negative value gives a large empty area to the background.
    let value: Vec<f32> = votes.iter().zip(&map.regions).map(|(v, r)| v / (map.scale * map.scale) as f32 * 3.0 - 0.02 * r.size as f32).collect();
    let on = cut(&map, &value, 9.0);
    (exact(&map, &on, soft), limit, s.noise)
}

/// The row where the sky ends in each column, for a limit of the gradient.
fn horizon(gradient: &[f32], w: usize, h: usize, limit: f32) -> Vec<usize> {
    (0..w).map(|x| (0..h).find(|y| gradient[y * w + x] > limit).unwrap_or(h)).collect()
}

/// Selects the sky with rules. The result is `None` if the image does not follow the rules.
///
/// The first rule finds the line that divides the image into two areas with the smallest
/// spread of colors (Shen and Wang, "Sky region detection in a single image", 2013). Then the
/// colors of the two areas and a minimum cut find the exact border.
pub fn sky(img: &Surface, soft: bool) -> Option<Mask8> {
    let map = RegionMap::new(Arc::new(img.clone_surface()));
    // A small image is sufficient to find the line.
    let k = (map.w.max(map.h) / 300).max(1);
    let (w, h) = (map.w / k, map.h / k);
    if w < 4 || h < 4 {
        return None;
    }
    let color = |x: usize, y: usize| map.regions[map.label[(y * k + k / 2) * map.w + x * k + k / 2] as usize].feature;
    let small: Vec<[f32; 3]> = (0..w * h).map(|i| color(i % w, i / w)).map(|c| [c[0], c[1], c[2]]).collect();
    let gradient = regions::gradient(&small, w, h);
    let spread = |side: bool, line: &[usize]| -> Option<f32> {
        let (mut n, mut sum, mut square) = (0.0f32, [0.0f32; 3], 0.0f32);
        for (i, c) in small.iter().enumerate() {
            if (i / w < line[i % w]) == side {
                n += 1.0;
                sum.iter_mut().zip(c).for_each(|(s, v)| *s += v);
                square += c.iter().map(|v| v * v).sum::<f32>();
            }
        }
        (n > 0.0).then(|| (square / n - sum.iter().map(|s| (s / n) * (s / n)).sum::<f32>()).max(0.0))
    };
    let mut best: Option<(f32, Vec<usize>)> = None;
    for step in 1..=30 {
        let line = horizon(&gradient, w, h, step as f32 * 1.5);
        let share = line.iter().sum::<usize>() as f32 / (w * h) as f32;
        // The sky is not a thin line, and it is not the complete image.
        if !(0.05..0.97).contains(&share) {
            continue;
        }
        let (Some(a), Some(b)) = (spread(true, &line), spread(false, &line)) else { continue };
        let score = 1.0 / (2.0 * a + b + 1.0);
        if best.as_ref().is_none_or(|v| score > v.0) {
            best = Some((score, line));
        }
    }
    let line = best?.1;
    let row = |r: &regions::Region| ((r.y / k as f32) as usize, line[((r.x / k as f32) as usize).min(w - 1)]);
    let part = |above: bool| -> Vec<([f32; FEATURES], f32)> {
        map.regions.iter().filter(|r| (row(r).0 + 1 < row(r).1) == above).map(|r| (r.feature, r.size.max(1) as f32)).collect()
    };
    let (above, below) = (part(true), part(false));
    let total: f32 = above.iter().map(|s| s.1).sum();
    if total <= 0.0 {
        return None;
    }
    let mean: [f32; FEATURES] = std::array::from_fn(|i| above.iter().map(|s| s.0[i] * s.1).sum::<f32>() / total);
    // The sky is blue, or bright and almost without color, or orange at sunset. It has almost
    // no texture. Green is never a color of the sky.
    let blue = mean[2] < -6.0;
    let bright = mean[0] > 60.0 && mean[1].hypot(mean[2]) < 25.0;
    let sunset = mean[0] > 40.0 && mean[1] > 3.0 && mean[2] > 5.0;
    if !(blue || bright || sunset) || mean[3] > 6.0 || mean[1] < -25.0 {
        return None;
    }
    let (inner, outer) = (Mixture::fit(&above, 4, 3.0), Mixture::fit(&below, 6, 3.0));
    let lowest = *line.iter().max()?;
    let value: Vec<f32> = map
        .regions
        .iter()
        .map(|r| {
            let (y, end) = row(r);
            let c = if outer.is_empty() { 1.0 } else { (inner.log_density(&r.feature) - outer.log_density(&r.feature)).clamp(-6.0, 6.0) };
            // The place above or below the line is a part of the decision.
            let place = if y < end {
                2.0
            } else if y > lowest {
                -8.0
            } else {
                -1.5
            };
            r.size as f32 * (c + place)
        })
        .collect();
    Some(exact(&map, &cut(&map, &value, 9.0), soft))
}

pub fn dispatch(s: &mut StudioSession, id: &str, p: &Params) -> Result<Value, String> {
    let op = Combine::from_params(p)?;
    let soft = p.bool("softenEdge", true)?;
    let all = p.bool("sampleAllLayers", true)?;
    if id == "select.sky" {
        let img = sources::image(s, all)?;
        let m = sky(&img, soft).ok_or("The rules did not find a sky: a smooth blue, bright or orange area at the top of the image")?;
        let mut v = mask::commit_combined(s, "Sky", m, op);
        v["method"] = json!("rules");
        return Ok(v);
    }
    // The value 0 means that the function measures the value.
    let range = Some(p.f32("range", 0.0, 0.0..=8.0)?).filter(|v| *v > 0.0);
    let noise = Some(p.f32("noise", 0.0, 0.0..=50.0)?).filter(|v| *v > 0.0);
    let img = sources::image(s, all)?;
    let (m, range, noise) = focus_area(&img, range, noise, soft);
    let mut v = mask::commit_combined(s, "Focus Area", m, op);
    v["range"] = json!((range as f64 * 100.0).round() / 100.0);
    v["noise"] = json!((noise as f64 * 100.0).round() / 100.0);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::studio5::select::distance::test_noise;

    /// The part of the pixels with the correct side.
    fn correct(m: &Mask8, want: impl Fn(i32, i32) -> bool) -> f64 {
        let n = m.data.iter().enumerate().filter(|(i, v)| (**v >= 128) == want((i % m.w as usize) as i32, (i / m.w as usize) as i32)).count();
        n as f64 / m.data.len() as f64
    }

    #[test]
    fn the_focus_area_is_the_sharp_part() {
        let (w, h) = (320usize, 240usize);
        // Squares with random gray levels: sharp inside of a circle, and blurred outside.
        let noise = test_noise(w * h, 5);
        let sharp: Vec<f32> = (0..w * h).map(|i| (noise[i / w / 6 * w + i % w / 6] % 200) as f32 + 20.0).collect();
        let soft = blur::gaussian(&sharp, w, h, 3.0, blur::Border::Repeat);
        let inside = |x: i32, y: i32| (x - 160).pow(2) + (y - 120).pow(2) < 70 * 70;
        let mut img = Surface::blank(w as u32, h as u32);
        for i in 0..w * h {
            let v = if inside((i % w) as i32, (i / w) as i32) { sharp[i] } else { soft[i] } as u8;
            img.set_pixel((i % w) as u32, (i / w) as u32, Rgba8::new(v, v, v, 255));
        }
        let (m, limit, _) = focus_area(&img, None, None, true);
        let part = correct(&m, inside);
        println!("focus area: {part:.4} of the pixels are correct, limit {limit}");
        assert!(part > 0.95, "{part}, limit {limit}");
        let (m, _, _) = focus_area(&Surface::new(40, 30, Rgba8::white()), None, None, true);
        assert!(m.data.iter().all(|&v| v == 0), "an image without edges has no focus area");
    }

    #[test]
    fn the_sky_is_the_smooth_area_at_the_top() {
        let (w, h) = (320usize, 240usize);
        let noise = test_noise(w * h, 9);
        let ground = |x: i32| 130 - (30.0 * (x as f32 / 30.0).sin()) as i32;
        let paint = |sky: [f32; 3]| {
            let mut img = Surface::blank(w as u32, h as u32);
            for i in 0..w * h {
                let (x, y) = ((i % w) as i32, (i / w) as i32);
                let n = (noise[i] % 40) as f32;
                let c = if y < ground(x) { sky.map(|v| v + y as f32 * 0.2) } else { [50.0 + n, 70.0 + n, 30.0 + n / 2.0] };
                img.set_pixel(x as u32, y as u32, Rgba8::new(c[0] as u8, c[1] as u8, c[2] as u8, 255));
            }
            img
        };
        for color in [[90.0, 140.0, 215.0], [205.0, 208.0, 212.0], [210.0, 130.0, 90.0]] {
            let m = sky(&paint(color), true).expect("the image has a sky");
            let part = correct(&m, |x, y| y < ground(x));
            println!("sky {color:?}: {part:.4} of the pixels are correct");
            assert!(part > 0.97, "{color:?}: {part}");
        }
        // A green wall is not a sky, and an image without a line has no sky.
        assert!(sky(&paint([20.0, 150.0, 40.0]), true).is_none());
        assert!(sky(&Surface::new(100, 100, Rgba8::new(90, 140, 215, 255)), true).is_none());
        assert!(sky(&Surface::new(2, 2, Rgba8::white()), true).is_none());
    }
}
