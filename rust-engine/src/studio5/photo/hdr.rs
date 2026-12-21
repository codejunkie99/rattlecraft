//! HDR merge: radiance from an exposure series, tone mapping, and exposure fusion.

use rayon::prelude::*;
use serde_json::{Value, json};

use super::align::{Model, align_direct, phase_shift};
use super::color::{SPACES, Transfer, mul3};
use super::develop::Frame;
use super::fastmath::smoothstep;
use super::linalg::{Mat3, Normal, solve};
use super::merge::{NewLayer, add_result, layer_pixels, new_document, round};
use super::plane::{Plane, collapse, extreme, gaussian, gaussian_pyramid, guided_self, laplacian_pyramid, pyramid_levels};
use super::source::{Input, encode_frame, inputs};
use super::warp::{rows_of, warp_homography};
use crate::rt_core::color::BitDepth;
use crate::session::StudioSession;
use crate::studio5::params::Params;

pub const TONES: &[&str] = &["reinhard", "drago", "durand", "localLaplacian"];

fn luminance(f: &Frame) -> Plane {
    let l = SPACES.luma;
    let mut out = Plane::new(f.w(), f.h(), 0.0);
    out.rows_mut(|y, row| {
        let (r, g, b) = (f.rgb[0].row(y), f.rgb[1].row(y), f.rgb[2].row(y));
        for (x, o) in row.iter_mut().enumerate() {
            *o = l[0] * r[x] + l[1] * g[x] + l[2] * b[x];
        }
    });
    out
}

/// The largest sRGB channel of each pixel with the transfer curve, 0..1. It shows clipped pixels.
fn level(f: &Frame) -> Plane {
    let t = Transfer::get();
    Plane::from_fn(f.w(), f.h(), |x, y| {
        let v = mul3(&SPACES.work_to_srgb, [f.rgb[0].at(x, y), f.rgb[1].at(x, y), f.rgb[2].at(x, y)]);
        t.encode(v[0].max(v[1]).max(v[2]).clamp(0.0, 1.0))
    })
}

/// The ratio of the light of two images from the pixels that are correct in both.
pub fn exposure_ratio(a: &Frame, b: &Frame) -> Option<f64> {
    let (la, lb, ca, cb) = (luminance(a), luminance(b), level(a), level(b));
    let mut v: Vec<f32> = (0..la.data.len().min(lb.data.len()))
        .step_by((la.data.len() / 200_000).max(1))
        .filter(|&i| (0.12..0.94).contains(&ca.data[i]) && (0.12..0.94).contains(&cb.data[i]))
        .map(|i| lb.data[i] / la.data[i].max(1e-6))
        .collect();
    if v.len() < 20 {
        return None;
    }
    let m = v.len() / 2;
    v.select_nth_unstable_by(m, f32::total_cmp);
    Some(v[m] as f64)
}

/// Transforms from the pixels of the reference to the pixels of each image.
pub fn align_exposures(frames: &[&Frame], exposure: &[f64], reference: usize) -> Vec<Mat3> {
    let t = Transfer::get();
    let lum: Vec<Plane> = frames.iter().map(|f| luminance(f)).collect();
    (0..frames.len())
        .map(|i| {
            if i == reference {
                return Mat3::IDENTITY;
            }
            // The brighter image has more clipped pixels. The darker image gets the same limit.
            let k = (exposure[i] / exposure[reference]) as f32;
            let (ka, kb) = if k > 1.0 { (k, 1.0) } else { (1.0, 1.0 / k) };
            let a = lum[reference].map(|v| t.encode((v * ka).min(0.95)));
            let b = lum[i].map(|v| t.encode((v * kb).min(0.95)));
            let (dx, dy, _) = phase_shift(&a, &b);
            let start = Mat3::translation(dx, dy);
            let (w, h) = (a.w as f64, a.h as f64);
            let near = |m: &Mat3| {
                [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)]
                    .iter()
                    .all(|p| m.map(p.0, p.1).is_some_and(|q| (q.0 - p.0).hypot(q.1 - p.1) < 0.15 * w.max(h)))
            };
            [Model::Homography, Model::Translation]
                .into_iter()
                .filter_map(|m| align_direct(&a, &b, m, &start))
                .find(|(m, c)| *c > 0.6 && near(m))
                .map_or(Mat3::IDENTITY, |r| r.0)
        })
        .collect()
}

/// Moves an image to the place of the reference. Pixels outside of the image become 0 in the mask.
fn moved(f: &Frame, m: &Mat3, w: usize, h: usize) -> (Frame, Plane) {
    if *m == Mat3::IDENTITY && (f.w(), f.h()) == (w, h) {
        return (f.clone(), Plane::new(w, h, 1.0));
    }
    let (rgb, cover) = warp_homography(&[&f.rgb[0], &f.rgb[1], &f.rgb[2]], w, h, m);
    (Frame { rgb: rgb.map(|p| p.map(|v| v.max(0.0))), alpha: None }, cover)
}

/// The response of the camera for each channel: the logarithm of the light for each 8-bit value.
///
/// Debevec and Malik: a smooth curve and the light of some pixels, which together explain the
/// values of all exposures. `samples` contains the values of the same pixels for each image.
pub fn estimate_response(samples: &[Vec<[u8; 3]>], exposure: &[f64]) -> Option<[Vec<f64>; 3]> {
    let n = samples.first()?.len();
    let weight = |z: usize| (z.min(255 - z) as f64 + 0.5) / 128.0;
    let curve = |k: usize| -> Option<Vec<f64>> {
        let mut e = Normal::new(256 + n);
        for (s, t) in samples.iter().zip(exposure) {
            for (i, v) in s.iter().enumerate() {
                // curve(value) - ln(light) = ln(exposure)
                let z = v[k] as usize;
                e.add(&[z, 256 + i], &[1.0, -1.0], -t.ln(), weight(z).powi(2));
            }
        }
        e.add(&[128], &[1.0], 0.0, 1000.0);
        for z in 1..255 {
            e.add(&[z - 1, z, z + 1], &[1.0, -2.0, 1.0], 0.0, 60.0 * weight(z).powi(2));
        }
        for i in 0..256 + n {
            e.add(&[i], &[1.0], 0.0, 1e-9);
        }
        let x = solve(e.jtj, e.jtr.iter().map(|v| -v).collect())?;
        // More light never gives a smaller value.
        let mut g = x[..256].to_vec();
        for i in 1..256 {
            g[i] = g[i].max(g[i - 1] + 1e-4);
        }
        // The curve gets the same middle gray as the sRGB curve.
        let middle = super::color::srgb_decode(128.0 / 255.0).ln() - g[128];
        g.iter_mut().for_each(|v| *v += middle);
        Some(g)
    };
    Some([curve(0)?, curve(1)?, curve(2)?])
}

/// Replaces the sRGB curve of an image with the estimated response of the camera.
fn apply_response(f: &Frame, response: &[Vec<f64>; 3]) -> Frame {
    let mut e = encode_frame(f);
    let lut: Vec<Vec<f32>> = response.iter().map(|g| g.iter().map(|v| v.exp() as f32).collect()).collect();
    let light = |k: usize, v: f32| {
        let p = v.clamp(0.0, 1.0) * 255.0;
        let i = (p as usize).min(254);
        lut[k][i] + (lut[k][i + 1] - lut[k][i]) * (p - i as f32)
    };
    rows_of(&mut e.rgb).into_par_iter().for_each(|[r, g, b]| {
        for ((r, g), b) in r.iter_mut().zip(g.iter_mut()).zip(b.iter_mut()) {
            [*r, *g, *b] = mul3(&SPACES.srgb_to_work, [light(0, *r), light(1, *g), light(2, *b)]);
        }
    });
    e
}

/// The 8-bit values of the same pixels of all images, spread over the brightness range.
fn response_samples(frames: &[Frame], reference: usize) -> Vec<Vec<[u8; 3]>> {
    let l = level(&frames[reference]);
    let (w, h) = (l.w, l.h);
    // A smooth place gives the same value also with a small error of the alignment.
    let soft = gaussian(&l, 2.0);
    let step = ((w * h / 6000) as f64).sqrt().max(1.0) as usize;
    let mut bins: Vec<Vec<(f32, usize)>> = vec![Vec::new(); 32];
    for y in (2..h.saturating_sub(2)).step_by(step) {
        for x in (2..w.saturating_sub(2)).step_by(step) {
            let rough = (soft.at(x + 1, y) - soft.at(x - 1, y)).abs() + (soft.at(x, y + 1) - soft.at(x, y - 1)).abs();
            bins[((soft.at(x, y) * 32.0) as usize).min(31)].push((rough, y * w + x));
        }
    }
    let mut places: Vec<usize> = Vec::new();
    for b in &mut bins {
        b.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        places.extend(b.iter().take(6).map(|p| p.1));
    }
    frames
        .iter()
        .map(|f| {
            let e = encode_frame(f);
            let value = |k: usize, i: usize| (e.rgb[k].data[i].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            places.iter().map(|&i| [value(0, i), value(1, i), value(2, i)]).collect()
        })
        .collect()
}

/// Joins aligned images to one radiance image. The value 1 is white in the reference exposure.
///
/// `ghost` is the largest difference to the reference on the encoded scale that is not a moved
/// object. The value 0 turns the ghost removal off.
pub fn merge_radiance(frames: &[Frame], covers: &[Plane], exposure: &[f64], reference: usize, ghost: f32) -> Frame {
    let t = Transfer::get();
    let (w, h) = (frames[0].w(), frames[0].h());
    let levels: Vec<Plane> = frames.iter().map(level).collect();
    let lums: Vec<Plane> = frames.iter().map(luminance).collect();
    let gain: Vec<f32> = exposure.iter().map(|e| (exposure[reference] / e) as f32).collect();
    let same: Vec<Option<Plane>> = (0..frames.len())
        .map(|i| {
            if i == reference || ghost <= 0.0 {
                return None;
            }
            // Dark pixels of the reference have a coarse scale, which a longer exposure enlarges.
            let coarse = if gain[i] < 1.0 { (1.0 / gain[i]).sqrt() * 0.01 } else { 0.0 };
            let d = Plane::from_fn(w, h, |x, y| {
                let expected = t.encode((lums[reference].at(x, y) / gain[i]).min(1.0));
                let seen = t.encode(lums[i].at(x, y).min(1.0));
                // A clipped reference shows only that the light is at least this strong.
                let clipped = levels[reference].at(x, y) > 0.96;
                let d = if clipped { (expected - seen).max(0.0) } else { (expected - seen).abs() };
                (d - coarse).max(0.0)
            });
            let bad = gaussian(&d, 1.2).map(|v| smoothstep(ghost, ghost * 1.8, v));
            Some(gaussian(&extreme(&bad, 3, true), 1.5).map(|v| 1.0 - v.min(1.0)))
        })
        .collect();
    let trust = |z: f32| smoothstep(0.0, 0.12, z) * (1.0 - smoothstep(0.86, 0.985, z));
    let darkest = (0..frames.len()).max_by(|&a, &b| gain[a].total_cmp(&gain[b])).unwrap_or(0);
    let brightest = (0..frames.len()).min_by(|&a, &b| gain[a].total_cmp(&gain[b])).unwrap_or(0);
    let mut out: [Plane; 3] = std::array::from_fn(|_| Plane::new(w, h, 0.0));
    rows_of(&mut out).into_par_iter().enumerate().for_each(|(y, [r, g, b])| {
        for x in 0..w {
            let i = y * w + x;
            let (mut sum, mut total) = ([0.0f32; 3], 0.0f32);
            for (k, f) in frames.iter().enumerate() {
                let c = same[k].as_ref().map_or(1.0, |s| s.data[i]);
                // A longer exposure has less noise.
                let weight = trust(levels[k].data[i]) * covers[k].data[i] * c / gain[k];
                if weight > 0.0 {
                    for (s, p) in sum.iter_mut().zip(&f.rgb) {
                        *s += p.data[i] * gain[k] * weight;
                    }
                    total += weight;
                }
            }
            let v: [f32; 3] = if total > 1e-4 {
                sum.map(|s| s / total)
            } else {
                // All images are too bright or too dark at this place.
                let k = if levels[reference].data[i] > 0.5 { darkest } else { brightest };
                let k = if covers[k].data[i] > 0.5 && same[k].as_ref().is_none_or(|s| s.data[i] > 0.5) { k } else { reference };
                std::array::from_fn(|n| frames[k].rgb[n].data[i] * gain[k])
            };
            (r[x], g[x], b[x]) = (v[0].max(0.0), v[1].max(0.0), v[2].max(0.0));
        }
    });
    Frame { rgb: out, alpha: frames[reference].alpha.clone() }
}

fn add_planes(sum: &mut [Plane], v: &[Plane]) {
    for (s, v) in sum.iter_mut().zip(v) {
        s.data.par_iter_mut().zip(&v.data).with_min_len(8192).for_each(|(a, b)| *a += b);
    }
}

/// Exposure fusion (Mertens, Kautz, Van Reeth): the best parts of each image without radiance.
pub fn fuse(frames: &[Frame], covers: &[Plane]) -> Frame {
    let (w, h) = (frames[0].w(), frames[0].h());
    let levels = pyramid_levels(w, h, 6);
    let encoded: Vec<Frame> = frames.iter().map(encode_frame).collect();
    let weights: Vec<Plane> = encoded
        .iter()
        .zip(covers)
        .map(|(f, c)| {
            let gray = Plane::from_fn(w, h, |x, y| (f.rgb[0].at(x, y) + f.rgb[1].at(x, y) + f.rgb[2].at(x, y)) / 3.0);
            Plane::from_fn(w, h, |x, y| {
                let (i, j) = (x as isize, y as isize);
                let m = gray.at(x, y);
                let contrast = (4.0 * m - gray.clamped(i - 1, j) - gray.clamped(i + 1, j) - gray.clamped(i, j - 1) - gray.clamped(i, j + 1)).abs();
                let v = [f.rgb[0].at(x, y), f.rgb[1].at(x, y), f.rgb[2].at(x, y)];
                let saturation = (v.iter().map(|c| (c - m).powi(2)).sum::<f32>() / 3.0).sqrt();
                let exposed: f32 = v.iter().map(|c| (-(c - 0.5).powi(2) / 0.08).exp()).product();
                ((contrast + 1e-3) * (saturation + 1e-3) * exposed + 1e-9) * c.at(x, y)
            })
        })
        .collect();
    let mut total = Plane::new(w, h, 1e-12);
    for p in &weights {
        total.data.par_iter_mut().zip(&p.data).with_min_len(8192).for_each(|(a, b)| *a += b);
    }
    let empty = laplacian_pyramid(Plane::new(w, h, 0.0), levels);
    let mut sums: [Vec<Plane>; 3] = [empty.clone(), empty.clone(), empty];
    for (f, p) in encoded.iter().zip(&weights) {
        let g = gaussian_pyramid(p.zip(&total, |a, b| a / b), levels);
        sums.par_iter_mut().zip(f.rgb.par_iter()).for_each(|(s, c)| {
            let mut l = laplacian_pyramid(c.clone(), levels);
            for (l, g) in l.iter_mut().zip(&g) {
                l.data.par_iter_mut().zip(&g.data).with_min_len(8192).for_each(|(a, b)| *a *= b);
            }
            add_planes(s, &l);
        });
    }
    let t = Transfer::get();
    let mut rgb = sums.map(|s| collapse(s).map(|v| t.decode(v.clamp(0.0, 1.0))));
    rows_of(&mut rgb).into_par_iter().for_each(|[r, g, b]| {
        for ((r, g), b) in r.iter_mut().zip(g.iter_mut()).zip(b.iter_mut()) {
            [*r, *g, *b] = mul3(&SPACES.srgb_to_work, [*r, *g, *b]);
        }
    });
    Frame { rgb, alpha: frames[0].alpha.clone() }
}

/// The fast local Laplacian filter (Paris et al., Aubry et al.) on logarithmic luminance.
/// `alpha` below 1 makes details stronger, and `beta` below 1 compresses strong edges.
fn local_laplacian(l: &Plane, sigma: f32, alpha: f32, beta: f32) -> Plane {
    let levels = pyramid_levels(l.w, l.h, 4);
    let g = gaussian_pyramid(l.clone(), levels);
    let q = l.percentiles(&[0.0, 1.0]);
    let (low, high) = (q[0], q[1].max(q[0] + 1e-3));
    let n = (((high - low) / sigma).ceil() as usize + 1).clamp(2, 14);
    let step = (high - low) / (n - 1) as f32;
    let mut out: Vec<Plane> = g.iter().map(|p| Plane::new(p.w, p.h, 0.0)).collect();
    for k in 0..n {
        let center = low + k as f32 * step;
        let remapped = l.map(|v| {
            let d = v - center;
            let a = d.abs();
            // Very small differences are noise and stay as they are.
            let m = if a < 0.02 * sigma {
                a
            } else if a <= sigma {
                sigma * (a / sigma).powf(alpha)
            } else {
                sigma + beta * (a - sigma)
            };
            center + m.copysign(d)
        });
        let bands = laplacian_pyramid(remapped, levels);
        for ((o, band), g) in out.iter_mut().zip(&bands).zip(&g).take(levels - 1) {
            o.data.par_iter_mut().zip(band.data.par_iter().zip(&g.data)).with_min_len(8192).for_each(|(o, (v, g))| {
                let near = 1.0 - ((g - center) / step).abs();
                if near > 0.0 {
                    *o += near * v;
                }
            });
        }
    }
    // The coarsest level keeps the mean brightness of large areas, with less contrast.
    let mean = g[levels - 1].mean() as f32;
    out[levels - 1] = g[levels - 1].map(|v| mean + (v - mean) * beta);
    collapse(out)
}

/// Compresses the radiance to the range of a display. The result is linear light, 0..1.
pub fn tone_map(f: &Frame, method: &str) -> Result<Frame, String> {
    let l = luminance(f).map(|v| if v.is_finite() { v.clamp(1e-6, 1e9) } else { 1e-6 });
    let log_mean = l.map(|v| v.ln()).mean().exp() as f32;
    let white = l.percentile(0.999).max(1e-5);
    let to_top = |p: Plane| {
        let top = p.percentile(0.997).max(1e-6);
        p.map(|v| v / top)
    };
    let mapped = match method {
        "reinhard" => {
            let k = 0.18 / log_mean;
            let w2 = (k * white).max(1.0).powi(2);
            l.map(|v| {
                let m = v * k;
                m * (1.0 + m / w2) / (1.0 + m)
            })
        }
        "drago" => {
            let k = 1.0 / log_mean;
            let top = (white * k).max(1.001);
            let power = 0.85f32.ln() / 0.5f32.ln();
            l.map(|v| {
                let m = (v * k).min(top * 4.0);
                (m + 1.0).ln() / ((2.0 + 8.0 * (m / top).powf(power)).ln() * (top + 1.0).log10())
            })
        }
        "durand" => {
            let log = l.map(|v| v.log10());
            let r = (l.w.max(l.h) / 50).max(2);
            let base = guided_self(&log, r, 0.02, (r / 4).max(1));
            let q = base.percentiles(&[0.005, 0.995]);
            let k = (1.7 / (q[1] - q[0]).max(1e-3)).min(1.0);
            to_top(log.zip(&base, |v, b| 10f32.powf(b * k + (v - b))))
        }
        "localLaplacian" => {
            let log = l.map(|v| v.ln());
            let q = log.percentiles(&[0.005, 0.995]);
            let beta = (4.2 / (q[1] - q[0]).max(1e-3)).min(1.0);
            to_top(local_laplacian(&log, 0.7, 0.9, beta).map(|v| v.exp()))
        }
        _ => return Err(format!("Unknown tone mapping `{method}`. Use one of: {}", TONES.join(", "))),
    };
    let mut out = f.clone();
    for p in &mut out.rgb {
        p.data.par_iter_mut().zip(l.data.par_iter().zip(&mapped.data)).with_min_len(8192).for_each(|(v, (l, m))| *v = (*v * m / l).clamp(0.0, 4.0));
    }
    Ok(out)
}

/// The light of each image from the parameters, the files or the pixels.
fn exposures(q: &Params, images: &[Input]) -> Result<(Vec<f64>, &'static str), String> {
    for (key, stops) in [("exposures", true), ("times", false)] {
        if let Some(a) = q.array(key)? {
            let v: Option<Vec<f64>> = a.iter().map(|v| v.as_f64().filter(|v| v.is_finite())).collect();
            let v = v.ok_or_else(|| format!("`{key}` must contain numbers"))?;
            if v.len() != images.len() {
                return Err(format!("`{key}` has {} values for {} images", v.len(), images.len()));
            }
            let v: Vec<f64> = if stops { v.iter().map(|v| v.clamp(-40.0, 40.0).exp2()).collect() } else { v };
            if v.iter().any(|v| *v <= 1e-15) {
                return Err(format!("`{key}` must contain positive values"));
            }
            return Ok((v, "parameters"));
        }
    }
    let known: Option<Vec<f64>> = images.iter().map(|i| i.exif.exposure().filter(|v| v.is_finite() && *v > 0.0)).collect();
    if let Some(v) = known.filter(|v| v.iter().any(|e| (e / v[0]).log2().abs() > 0.1)) {
        return Ok((v, "exif"));
    }
    // Each step compares the two images with the most similar brightness.
    let mut order: Vec<usize> = (0..images.len()).collect();
    let mean: Vec<f64> = images.iter().map(|i| luminance(&i.frame).mean()).collect();
    order.sort_by(|&a, &b| mean[a].total_cmp(&mean[b]));
    let mut v = vec![1.0; images.len()];
    for k in order.windows(2) {
        let r = exposure_ratio(&images[k[0]].frame, &images[k[1]].frame)
            .ok_or("The command cannot find the exposures. Give `times` in seconds or `exposures` in stops")?;
        v[k[1]] = v[k[0]] * r.max(1e-6);
    }
    Ok((v, "estimated"))
}

/// `image.hdrMerge`: joins an exposure series.
pub fn command(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let q = Params(params);
    let method = q.str_or("method", "radiance")?;
    if !matches!(method, "radiance" | "fusion") {
        return Err(format!("Unknown method `{method}`. Use `radiance` or `fusion`"));
    }
    let tone = q.str_or("tone", "reinhard")?;
    if !TONES.contains(&tone) {
        return Err(format!("Unknown tone mapping `{tone}`. Use one of: {}", TONES.join(", ")));
    }
    let align = q.bool("align", true)?;
    let ghost = match q.str_or("deghost", "medium")? {
        "none" => 0.0,
        "low" => 0.16,
        "medium" => 0.1,
        "high" => 0.06,
        v => return Err(format!("Unknown value `{v}` for `deghost`. Use `none`, `low`, `medium` or `high`")),
    };
    let response = q.str_or("response", "srgb")?;
    if !matches!(response, "srgb" | "estimate") {
        return Err(format!("Unknown response `{response}`. Use `srgb` or `estimate`"));
    }
    let images = inputs(session, params, 2)?;
    let (w, h) = (images[0].frame.w(), images[0].frame.h());
    if images.iter().any(|i| (i.frame.w(), i.frame.h()) != (w, h)) {
        return Err("All images of an exposure series must have the same size".into());
    }
    let (exposure, origin) = exposures(&q, &images)?;
    // The middle exposure has the most correct pixels.
    let mut order: Vec<usize> = (0..images.len()).collect();
    order.sort_by(|&a, &b| exposure[a].total_cmp(&exposure[b]));
    let reference = order[(order.len() - 1) / 2];
    let refs: Vec<&Frame> = images.iter().map(|i| &i.frame).collect();
    let maps = if align { align_exposures(&refs, &exposure, reference) } else { vec![Mat3::IDENTITY; images.len()] };
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let shift = maps.iter().filter_map(|m| m.map(cx, cy)).map(|p| (p.0 - cx).hypot(p.1 - cy)).fold(0.0, f64::max);
    let (mut frames, covers): (Vec<Frame>, Vec<Plane>) = refs.iter().zip(&maps).map(|(f, m)| moved(f, m, w, h)).unzip();
    let offset = images[reference].offset;
    let from_files = q.has("paths");
    let stops: Vec<f64> = exposure.iter().map(|e| round((e / exposure[reference]).log2())).collect();
    let mut answer = json!({
        "ok": true,
        "layers": images.len(),
        "w": w,
        "h": h,
        "method": method,
        "exposures": stops,
        "exposureSource": origin,
        "reference": reference,
        "largestShift": round(shift),
    });
    drop(refs);
    drop(images);
    if method == "fusion" {
        let f = fuse(&frames, &covers);
        if from_files {
            let (pixels, _) = layer_pixels(&f, BitDepth::U8);
            let layer = NewLayer { name: "HDR Merged".into(), pixels, deep: None, mask: None, offset: (0, 0) };
            new_document(session, "HDR Exposure Merge", true, w as u32, h as u32, BitDepth::U8, vec![layer]);
        } else {
            answer["layer"] = json!(add_result(session, "HDR Exposure Merge", "HDR Merged", &f, offset));
        }
        return Ok(answer);
    }
    if response == "estimate" {
        let s = response_samples(&frames, reference);
        let g = estimate_response(&s, &exposure).ok_or("The images do not define the response of the camera")?;
        frames = frames.iter().map(|f| apply_response(f, &g)).collect();
    }
    let merged = merge_radiance(&frames, &covers, &exposure, reference, ghost);
    let q = luminance(&merged).percentiles(&[0.001, 0.999, 1.0]);
    let (pixels, deep) = layer_pixels(&merged, BitDepth::F32);
    let radiance = NewLayer { name: "HDR Merged".into(), pixels, deep, mask: None, offset: (0, 0) };
    // The 8-bit copy of a deep layer is always its plain conversion. Thus the tone-mapped image is
    // a layer of its own above the radiance. The user can hide or delete it.
    let pixels = encode_frame(&tone_map(&merged, tone)?).to_surface();
    let copy = NewLayer { name: "Tone Mapped".into(), pixels, deep: None, mask: None, offset: (0, 0) };
    new_document(session, "Merge to HDR", from_files, w as u32, h as u32, BitDepth::F32, vec![radiance, copy]);
    answer["radianceLayer"] = json!(session.doc.layers[0].id);
    answer["toneLayer"] = json!(session.doc.layers[1].id);
    answer["bitDepth"] = json!(32);
    answer["tone"] = json!(tone);
    answer["peak"] = json!(round(q[2] as f64));
    answer["dynamicRange"] = json!(round((q[1].max(1e-6) as f64 / q[0].max(1e-6) as f64).log2()));
    Ok(answer)
}
