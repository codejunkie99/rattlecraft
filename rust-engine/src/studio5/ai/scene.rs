//! Sharpness and light of a complete photo: deblurring with a known kernel, tone from exposure
//! fusion, a rule-based sky mask and crop suggestions.

use rayon::prelude::*;

use super::img::{self, Plane, join_rgb, luma, split_rgb};
use super::progress::Step;
use super::segment::{ImageModel, Object, cut_labels};
use super::subject::Saliency;
use crate::rt_core::raster::Surface;

// ---------------------------------------------------------------------------------------------
// Deblurring
// ---------------------------------------------------------------------------------------------

/// The blur that the method reverses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Blur {
    /// A soft lens: the standard deviation in pixels.
    Gaussian(f32),
    /// A straight camera motion: length in pixels and angle in degrees.
    Motion(f32, f32),
}

impl Blur {
    fn apply(&self, p: &Plane) -> Plane {
        match *self {
            Blur::Gaussian(sigma) => p.gauss(sigma),
            Blur::Motion(length, angle) => {
                // Samples along the line, two for each pixel of length. The kernel is symmetric,
                // so it is its own mirror image.
                let n = ((length * 2.0).ceil() as usize).clamp(1, 400);
                let (s, c) = angle.to_radians().sin_cos();
                let at: Vec<(f32, f32)> = (0..n).map(|i| ((i as f32 + 0.5) / n as f32 - 0.5) * length).map(|t| (t * c, t * s)).collect();
                Plane::from_fn(p.w, p.h, |x, y| at.iter().map(|(dx, dy)| p.sample(x as f32 + dx, y as f32 + dy)).sum::<f32>() / n as f32)
            }
        }
    }
}

/// The sum of the products of all pixels, in a fixed order.
fn inner(a: &Plane, b: &Plane) -> f64 {
    a.data.iter().zip(&b.data).map(|(a, b)| (*a * *b) as f64).sum()
}

/// Reverses a known blur with the Richardson-Lucy method and total variation regularization (Dey
/// et al. 2006). Each round starts in front of the last result, in the direction of the last
/// change, so few rounds do the work of many (Biggs and Andrews 1997). The method works on the
/// luma, so it adds no colored borders.
pub fn deblur(s: &Surface, blur: Blur, rounds: usize, smooth: f32, step: &Step) -> Result<Surface, String> {
    let y = luma(s);
    let goal = y.map(|v| v + 1.0);
    let (mut result, mut before) = (goal.clone(), goal.clone());
    let mut last: Option<Plane> = None;
    let mut speed = 0.0f32;
    for k in 0..rounds {
        step.set(k as f32 / rounds as f32)?;
        let x = result.zip(&before, |a, b| (a + speed * (a - b)).clamp(0.0, 256.0));
        let seen = blur.apply(&x);
        let factor = blur.apply(&goal.zip(&seen, |g, b| g / b.max(0.5)));
        // The divergence of the unit gradient: positive in dark noise and negative in bright noise.
        let (w, h) = (x.w, x.h);
        let unit = |px: usize, py: usize| -> (f32, f32) {
            let v = x.at(px, py);
            let (a, b) = (if px + 1 < w { x.at(px + 1, py) - v } else { 0.0 }, if py + 1 < h { x.at(px, py + 1) - v } else { 0.0 });
            let l = (a * a + b * b + 1.0).sqrt();
            (a / l, b / l)
        };
        let turn = Plane::from_fn(w, h, |px, py| {
            let (a, b) = unit(px, py);
            a + b - if px > 0 { unit(px - 1, py).0 } else { 0.0 } - if py > 0 { unit(px, py - 1).1 } else { 0.0 }
        });
        let weight = factor.zip(&turn, |f, t| f / (1.0 - smooth * t).max(0.5));
        let next = x.zip(&weight, |x, k| (x * k).clamp(0.0, 256.0));
        let change = next.zip(&x, |a, b| a - b);
        if let Some(last) = &last {
            speed = (inner(&change, last) / inner(last, last).max(1e-9)).clamp(0.0, 0.98) as f32;
        }
        last = Some(change);
        before = std::mem::replace(&mut result, next);
    }
    let change = result.zip(&goal, |a, b| a - b);
    step.set(1.0)?;
    Ok(join_rgb(&split_rgb(s).map(|p| p.zip(&change, |v, d| v + d)), s))
}

// ---------------------------------------------------------------------------------------------
// Tone from exposure fusion
// ---------------------------------------------------------------------------------------------

/// Improves shadows and highlights: the method makes a darker and a brighter version of the image
/// and joins the best parts of all versions with Laplacian pyramids (Mertens, Kautz and Van Reeth
/// 2007).
pub fn fuse_exposures(s: &Surface, strength: f32, step: &Step) -> Result<Surface, String> {
    let y = luma(s).map(|v| v / 255.0);
    let stops = [-1.0f32, 0.0, 1.0, 2.0].map(|e| e * strength);
    let versions: Vec<Plane> = stops.iter().map(|e| y.map(|v| img::srgb_encode((img::srgb_decode(v) * e.exp2()).min(1.0)))).collect();
    // A middle gray value and local contrast make a pixel good.
    let mut weights: Vec<Plane> = versions
        .iter()
        .map(|v| {
            let detail = v.zip(&v.gauss(1.2), |a, b| (a - b).abs());
            v.zip(&detail, |v, d| (-(v - 0.5).powi(2) / (2.0 * 0.2 * 0.2)).exp() * (d + 0.02) + 1e-6)
        })
        .collect();
    let mut sum = weights[0].clone();
    weights[1..].iter().for_each(|w| sum = sum.zip(w, |a, b| a + b));
    weights.iter_mut().for_each(|w| *w = w.zip(&sum, |a, b| a / b));
    let mut levels = 1;
    while levels < 9 && (y.w.min(y.h) >> levels) >= 4 {
        levels += 1;
    }
    let mut result: Vec<Option<Plane>> = vec![None; levels];
    for (k, (v, w)) in versions.iter().zip(&weights).enumerate() {
        step.set(k as f32 / versions.len() as f32)?;
        let (mut v, mut w) = (v.clone(), w.clone());
        for (l, out) in result.iter_mut().enumerate() {
            let last = l + 1 == levels;
            let (nw, nh) = (v.w.div_ceil(2), v.h.div_ceil(2));
            let small = if last { None } else { Some(v.gauss(1.0).resized(nw, nh)) };
            let band = match &small {
                Some(small) => v.zip(&small.resized(v.w, v.h), |a, b| a - b),
                None => v.clone(),
            };
            let part = band.zip(&w, |b, w| b * w);
            *out = Some(match out.take() {
                Some(o) => o.zip(&part, |a, b| a + b),
                None => part,
            });
            if let Some(small) = small {
                v = small;
                w = w.gauss(1.0).resized(nw, nh);
            }
        }
    }
    let mut out: Option<Plane> = None;
    for band in result.into_iter().flatten().rev() {
        out = Some(match out {
            Some(o) => o.resized(band.w, band.h).zip(&band, |a, b| a + b),
            None => band,
        });
    }
    let fused = out.ok_or("The image is empty")?;
    // The colors keep their ratio to the luma.
    let gain = fused.zip(&y, |f, y| ((f.clamp(0.0, 1.0) + 0.004) / (y + 0.004)).clamp(0.2, 5.0));
    step.set(1.0)?;
    Ok(join_rgb(&split_rgb(s).map(|p| p.zip(&gain, |v, g| v * g)), s))
}

// ---------------------------------------------------------------------------------------------
// Sky
// ---------------------------------------------------------------------------------------------

/// Finds the sky with rules: it touches the top of the image, it has little texture, its color is
/// blue, gray, white or warm and bright, and it changes slowly. `None` means that no region
/// follows the rules. Water, snow and white walls can follow them too.
pub fn sky(model: &std::sync::Arc<ImageModel>) -> Option<Object> {
    let sp = model.superpixels();
    let (w, h) = model.coarse_size();
    let n = sp.len();
    let mut top = vec![false; n];
    (0..w).for_each(|x| top[sp.at(x, 0)] = true);
    let like = |i: usize| -> f32 {
        let r = &sp.regions[i];
        let [l, _, b] = r.color;
        let [red, green, blue] = img::lab_to_srgb8(r.color).map(|v| v as f32);
        let smooth = (1.0 - (r.cov[0].max(0.0).sqrt() - 5.0) / 8.0).clamp(0.0, 1.0);
        let is_blue = ((blue - red) / 25.0).clamp(0.0, 1.0) * ((blue - green + 12.0) / 12.0).clamp(0.0, 1.0);
        let is_cloud = ((l - 62.0) / 15.0).clamp(0.0, 1.0) * (1.0 - (r.color[1].hypot(b) - 14.0) / 10.0).clamp(0.0, 1.0);
        let is_sunset = ((l - 45.0) / 15.0).clamp(0.0, 1.0) * ((red - green) / 30.0).clamp(0.0, 1.0);
        let height = (1.1 - r.center[1] / h as f32).clamp(0.0, 1.0);
        smooth * is_blue.max(is_cloud).max(0.8 * is_sunset) * (0.4 + 0.6 * height)
    };
    let score: Vec<f32> = (0..n).map(like).collect();
    let seeds: Vec<(usize, f32)> = (0..n).filter(|i| top[*i] && score[*i] > 0.45 && model.opacity(*i) > 0.5).map(|i| (i, 0.0)).collect();
    if seeds.len() * 4 < top.iter().filter(|t| **t).count() {
        return None;
    }
    // The sky spreads from the top through small color steps.
    let way = sp.distances(&seeds, |i, l| model.step_cost(i, l) + 12.0 * (0.4 - score[l.to as usize]).max(0.0));
    let mut label: Vec<bool> = (0..n).map(|i| way[i] < 12.0 && score[i] > 0.25).collect();
    let bias: Vec<f32> = (0..n).map(|i| if label[i] { 6.0 } else { -6.0 - (way[i] * 0.2).min(12.0) }).collect();
    let never: Vec<bool> = (0..n).map(|i| score[i] < 0.02 && !label[i]).collect();
    if !label.contains(&true) {
        return None;
    }
    cut_labels(model, &mut label, &bias, &never, 4);
    label.contains(&true).then(|| Object::from_labels(model.clone(), label, bias))
}

// ---------------------------------------------------------------------------------------------
// Crop suggestions
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    /// x, y, width and height in image pixels.
    pub rect: [u32; 4],
    pub score: f32,
}

/// Suggests crops: they keep the salient parts, cut no salient region at their border, and put
/// the center of interest on a line at one third of the size or in the middle. `ratio` is width
/// divided by height; `None` tests usual proportions.
pub fn crops(model: &ImageModel, sal: &Saliency, ratio: Option<f32>, count: usize) -> Vec<Crop> {
    let sp = model.superpixels();
    let (w, h) = model.coarse_size();
    let (fw, fh) = (model.image().w as f32, model.image().h as f32);
    // Sums over rectangles from an integral image: value, value * x, value * y.
    let mut sums = vec![[0.0f64; 3]; (w + 1) * (h + 1)];
    for y in 0..h {
        for x in 0..w {
            let v = (sal.value[sp.at(x, y)] as f64).powi(2);
            for (k, v) in [v, v * x as f64, v * y as f64].into_iter().enumerate() {
                sums[(y + 1) * (w + 1) + x + 1][k] = v + sums[y * (w + 1) + x + 1][k] + sums[(y + 1) * (w + 1) + x][k] - sums[y * (w + 1) + x][k];
            }
        }
    }
    let area = |x0: usize, y0: usize, x1: usize, y1: usize| -> [f64; 3] {
        std::array::from_fn(|k| sums[y1 * (w + 1) + x1][k] + sums[y0 * (w + 1) + x0][k] - sums[y0 * (w + 1) + x1][k] - sums[y1 * (w + 1) + x0][k])
    };
    let total = area(0, 0, w, h)[0];
    if total < 1e-6 || w < 8 || h < 8 {
        return Vec::new();
    }
    let own = w as f32 / h as f32;
    let ratios: Vec<f32> = match ratio {
        Some(r) => vec![r],
        None => vec![own, 1.0, 1.5, 4.0 / 3.0, 0.8, 16.0 / 9.0],
    };
    let mut sizes = Vec::new();
    for r in ratios {
        let (mw, mh) = if r > own { (w as f32, w as f32 / r) } else { (h as f32 * r, h as f32) };
        sizes.extend((5..=10).map(|k| ((mw * k as f32 / 10.0) as usize, (mh * k as f32 / 10.0) as usize)).filter(|(a, b)| *a >= 8 && *b >= 8));
    }
    let mut list: Vec<(Crop, [usize; 4])> = sizes
        .into_par_iter()
        .flat_map_iter(|(cw, ch)| {
            let step = (w.max(h) / 48).max(1);
            let mut out = Vec::new();
            for y0 in (0..=h - ch).step_by(step) {
                for x0 in (0..=w - cw).step_by(step) {
                    let (x1, y1) = (x0 + cw, y0 + ch);
                    let [v, vx, vy] = area(x0, y0, x1, y1);
                    if v < 1e-6 {
                        continue;
                    }
                    let kept = (v / total) as f32;
                    // The salient value in a thin frame at the border: these objects are cut.
                    let t = (cw.min(ch) / 24).max(1);
                    let inner = area(x0 + t, y0 + t, x1 - t, y1 - t)[0];
                    let cut = ((v - inner) / v) as f32;
                    let at = [((vx / v) as f32 - x0 as f32) / cw as f32, ((vy / v) as f32 - y0 as f32) / ch as f32];
                    let near = |a: f32| [1.0 / 3.0, 0.5, 2.0 / 3.0].iter().map(|t| (a - t).abs()).fold(1.0, f32::min);
                    let place = (-(near(at[0]).powi(2) + near(at[1]).powi(2)) / 0.01).exp();
                    let size = (cw * ch) as f32 / (w * h) as f32;
                    let score = kept.powi(3) * (0.6 + 0.4 * place) * (1.0 - cut).powi(2) * (1.0 - 0.35 * size);
                    let k = [fw / w as f32, fh / h as f32];
                    let rect = [
                        (x0 as f32 * k[0]) as u32,
                        (y0 as f32 * k[1]) as u32,
                        ((cw as f32 * k[0]) as u32).max(1),
                        ((ch as f32 * k[1]) as u32).max(1),
                    ];
                    out.push((Crop { rect, score }, [x0, y0, x1, y1]));
                }
            }
            out
        })
        .collect();
    list.sort_by(|a, b| b.0.score.total_cmp(&a.0.score).then(a.1.cmp(&b.1)));
    let mut kept: Vec<(Crop, [usize; 4])> = Vec::new();
    for c in list {
        let same = |a: &[usize; 4], b: &[usize; 4]| {
            let both = a[2].min(b[2]).saturating_sub(a[0].max(b[0])) * a[3].min(b[3]).saturating_sub(a[1].max(b[1]));
            let size = |r: &[usize; 4]| (r[2] - r[0]) * (r[3] - r[1]);
            both as f32 / (size(a) + size(b) - both) as f32
        };
        if kept.iter().all(|k| same(&k.1, &c.1) < 0.75) {
            kept.push(c);
        }
        if kept.len() == count {
            break;
        }
    }
    kept.into_iter().map(|c| c.0).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::progress::Progress;
    use super::super::subject::saliency;
    use super::super::testimg::{clouds, compose, coverage, iou, object_scene, psnr};
    use super::*;

    #[test]
    fn a_known_blur_is_reversed() {
        let bars = coverage(160, 120, |x, y| if (x as i32 / 14 + y as i32 / 18) % 2 == 0 { 1.0 } else { -1.0 });
        let clean = compose(160, 120, |x, y| [60.0 + 60.0 * clouds(x, y, 30.0, 1), 80.0, 90.0], |_, _| [210.0, 200.0, 170.0], &bars, 0.0, 1);
        for blur in [Blur::Gaussian(1.6), Blur::Motion(9.0, 30.0)] {
            let soft = join_rgb(&split_rgb(&clean).map(|p| blur.apply(&p)), &clean);
            let out = deblur(&soft, blur, 30, 0.002, &Progress::default().whole()).unwrap();
            let (new, old) = (psnr(&out, &clean), psnr(&soft, &clean));
            assert!(new > old + 3.0, "{blur:?}: {old} dB before, {new} dB after");
        }
    }

    #[test]
    fn fusion_opens_shadows_and_keeps_a_good_exposure() {
        let dark = compose(
            160,
            120,
            |x, y| [10.0 + 20.0 * clouds(x, y, 10.0, 1), 12.0, 14.0],
            |_, _| [140.0, 130.0, 120.0],
            &coverage(160, 120, |x, _| x - 90.0),
            0.0,
            1,
        );
        let out = fuse_exposures(&dark, 1.0, &Progress::default().whole()).unwrap();
        assert!(luma(&out).at(30, 60) > 1.4 * luma(&dark).at(30, 60));
        assert!((luma(&out).at(140, 60) - luma(&dark).at(140, 60)).abs() < 35.0);
        let same = fuse_exposures(&dark, 0.0, &Progress::default().whole()).unwrap();
        assert!(psnr(&same, &dark) > 40.0, "{}", psnr(&same, &dark));
    }

    #[test]
    fn the_sky_above_a_horizon_is_found() {
        let (w, h) = (420, 280);
        let land = coverage(w, h, |x, y| y - 150.0 - 30.0 * (x * 0.03).sin());
        let s = compose(
            w,
            h,
            |_, y| [110.0 + y * 0.3, 160.0 + y * 0.2, 235.0],
            |x, y| [60.0 + 80.0 * clouds(x, y, 14.0, 2), 90.0 + 40.0 * clouds(x, y, 9.0, 5), 40.0],
            &land,
            3.0,
            4,
        );
        let o = sky(&Arc::new(ImageModel::new(s))).unwrap();
        let truth = land.map(|v| 1.0 - v);
        assert!(iou(o.mask(), &truth) > 0.97, "{}", iou(o.mask(), &truth));
        let green = compose(w, h, |x, y| [40.0 + 60.0 * clouds(x, y, 9.0, 1), 110.0, 30.0], |_, _| [0.0; 3], &coverage(w, h, |_, _| -9.0), 4.0, 2);
        assert!(sky(&Arc::new(ImageModel::new(green))).is_none());
    }

    #[test]
    fn a_crop_contains_the_object() {
        let (s, truth) = object_scene(480, 320, 3.0);
        let model = ImageModel::new(s);
        let list = crops(&model, &saliency(&model), Some(1.0), 3);
        assert!(!list.is_empty());
        let [x, y, w, h] = list[0].rect;
        assert!((w as f32 / h as f32 - 1.0).abs() < 0.03 && x + w <= 480 && y + h <= 320);
        let b = img::bounds(480, 320, |i| truth.data[i] > 0.5).unwrap();
        assert!(b.x0 >= x as usize && b.x1 <= (x + w) as usize && b.y0 >= y as usize && b.y1 <= (y + h) as usize, "{:?} {b:?}", list[0]);
        let flat = ImageModel::new(Surface::blank(50, 50));
        assert!(crops(&flat, &saliency(&flat), None, 3).is_empty());
    }
}
