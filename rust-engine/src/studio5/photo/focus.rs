//! Focus stack: the sharp parts of photos with different focus distances.

use rayon::prelude::*;
use serde_json::{Value, json};

use super::align::{Model, align_direct, phase_shift};
use super::blend::{Placed, multiband};
use super::color::{SPACES, Transfer};
use super::develop::Frame;
use super::linalg::Mat3;
use super::merge::{NewLayer, add_result, layer_pixels, mask8, new_document, own_frame, round};
use super::plane::{Plane, gaussian};
use super::source::inputs;
use super::warp::warp_homography;
use crate::rt_core::color::BitDepth;
use crate::session::StudioSession;
use crate::studio5::params::Params;

/// Finds the sharpest image for each canvas pixel. The masks contain 0 or 1.
///
/// The energy of fine details is the focus measure. Energy from a larger neighborhood has a small
/// weight, so an area without details takes the decision of the details near it. `smooth` between
/// 0 and 1 selects larger connected areas.
pub fn decide(images: &[Placed], w: usize, h: usize, smooth: f32) -> Vec<Plane> {
    let t = Transfer::get();
    let l = SPACES.luma;
    let s = 0.5 + 1.5 * smooth.clamp(0.0, 1.0);
    // Canvas pixels outside of an image have a negative value and never win.
    let mut energy: Vec<Plane> = images
        .par_iter()
        .map(|p| {
            let g = Plane::from_fn(p.cover.w, p.cover.h, |x, y| {
                t.encode((l[0] * p.rgb[0].at(x, y) + l[1] * p.rgb[1].at(x, y) + l[2] * p.rgb[2].at(x, y)).clamp(0.0, 1.0))
            });
            let fine = g.zip(&gaussian(&g, 1.0), |a, b| (a - b) * (a - b));
            let mut sum = gaussian(&fine, 1.5 * s);
            for (sigma, k) in [(5.0, 0.12), (16.0, 0.02), (50.0, 0.004)] {
                let wide = gaussian(&fine, sigma * s);
                sum.data.iter_mut().zip(&wide.data).for_each(|(a, b)| *a += k * b);
            }
            sum.data.iter_mut().zip(&p.cover.data).for_each(|(e, c)| *e = if *c >= 0.999 { *e + 1e-12 } else { c - 1.0 });
            let mut out = Plane::new(w, h, -2.0);
            let n = p.cover.w.min(w.saturating_sub(p.x));
            for y in 0..p.cover.h.min(h.saturating_sub(p.y)) {
                let at = (y + p.y) * w + p.x;
                out.data[at..at + n].copy_from_slice(&sum.row(y)[..n]);
            }
            out
        })
        .collect();
    let choose = |v: &[Plane]| -> Vec<u32> {
        (0..w * h)
            .into_par_iter()
            .with_min_len(8192)
            .map(|i| (0..v.len()).max_by(|&a, &b| v[a].data[i].total_cmp(&v[b].data[i]).then(b.cmp(&a))).map_or(0, |k| k as u32))
            .collect()
    };
    let first = choose(&energy);
    // A vote of the neighborhood removes single pixels.
    energy.par_iter_mut().enumerate().for_each(|(k, e)| {
        let vote = Plane { w, h, data: first.iter().map(|b| if *b == k as u32 { 1.0 } else { 0.0 }).collect() };
        *e = gaussian(&vote, 2.0 * s).zip(e, |v, old| if old >= 0.0 { v } else { old - 1.0 });
    });
    let best = choose(&energy);
    // The value of a pixel that no image covers is below -2.
    (0..images.len())
        .map(|k| {
            let data =
                best.par_iter().zip(&energy[k].data).with_min_len(8192).map(|(b, e)| if *b == k as u32 && *e > -2.5 { 1.0 } else { 0.0 }).collect();
            Plane { w, h, data }
        })
        .collect()
}

/// Aligns a stack. The size of the image changes with the focus distance, so the transform
/// contains a scale. The result maps the pixels of the reference to the pixels of each image.
pub fn align_stack(lum: &[Plane], reference: usize) -> Vec<Mat3> {
    // Neighbors in the stack are the most similar.
    let step = |a: usize, b: usize| {
        let (dx, dy, _) = phase_shift(&lum[a], &lum[b]);
        [Mat3::translation(dx, dy), Mat3::IDENTITY]
            .iter()
            .filter_map(|s| align_direct(&lum[a], &lum[b], Model::Similarity, s))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|r| r.1 > 0.5)
            .map_or(Mat3::IDENTITY, |r| r.0)
    };
    let mut out = vec![Mat3::IDENTITY; lum.len()];
    for i in (0..reference).rev() {
        out[i] = step(i + 1, i).mul(&out[i + 1]);
    }
    for i in reference + 1..lum.len() {
        out[i] = step(i - 1, i).mul(&out[i - 1]);
    }
    // The last step compares each image directly with the reference.
    out.par_iter_mut().enumerate().for_each(|(i, m)| {
        if i != reference
            && let Some((better, c)) = align_direct(&lum[reference], &lum[i], Model::Similarity, m)
            && c > 0.6
        {
            *m = better;
        }
    });
    out
}

/// The result of a focus stack: the joined image, the aligned images, their masks and transforms.
pub struct Stack {
    pub whole: Frame,
    pub placed: Vec<Placed>,
    pub masks: Vec<Plane>,
    pub maps: Vec<Mat3>,
}

/// Joins a stack of images with the same size. The middle image is the reference.
pub fn focus_stack(frames: &[&Frame], align: bool, smooth: f32) -> Stack {
    let reference = frames.len() / 2;
    let (w, h) = (frames[reference].w(), frames[reference].h());
    let maps = if align {
        let lum: Vec<Plane> = frames.iter().map(|f| f.encoded_luminance()).collect();
        align_stack(&lum, reference)
    } else {
        vec![Mat3::IDENTITY; frames.len()]
    };
    let mut placed: Vec<Placed> = frames
        .iter()
        .zip(&maps)
        .map(|(f, m)| {
            if *m == Mat3::IDENTITY && (f.w(), f.h()) == (w, h) {
                return Placed { x: 0, y: 0, rgb: f.rgb.clone(), cover: f.alpha.clone().unwrap_or_else(|| Plane::new(w, h, 1.0)) };
            }
            let (rgb, cover) = warp_homography(&[&f.rgb[0], &f.rgb[1], &f.rgb[2]], w, h, m);
            Placed { x: 0, y: 0, rgb: rgb.map(|p| p.map(|v| v.max(0.0))), cover }
        })
        .collect();
    let masks = decide(&placed, w, h, smooth);
    let (rgb, cover) = multiband(&mut placed, &masks, w, h);
    let opaque = cover.data.iter().all(|c| *c >= 1.0);
    Stack { whole: Frame { rgb, alpha: (!opaque).then_some(cover) }, placed, masks, maps }
}

/// `image.focusStack`: joins the sharp parts of several photos.
pub fn command(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let q = Params(params);
    let align = q.bool("align", true)?;
    let smooth = q.f32("smoothing", 50.0, 0.0..=100.0)? / 100.0;
    let output = q.str_or("output", "merged")?;
    if !matches!(output, "merged" | "layers") {
        return Err(format!("Unknown output `{output}`. Use `merged` or `layers`"));
    }
    let images = inputs(session, params, 2)?;
    let (w, h) = (images[0].frame.w(), images[0].frame.h());
    if images.iter().any(|i| (i.frame.w(), i.frame.h()) != (w, h)) {
        return Err("All images of a focus stack must have the same size".into());
    }
    let refs: Vec<&Frame> = images.iter().map(|i| &i.frame).collect();
    let s = focus_stack(&refs, align, smooth);
    let parts: Vec<f64> = s.masks.iter().map(|m| round(m.mean())).collect();
    let scales: Vec<f64> = s.maps.iter().map(|m| round((m.0[0] * m.0[4] - m.0[1] * m.0[3]).abs().sqrt())).collect();
    let mut answer = json!({"ok": true, "layers": images.len(), "w": w, "h": h, "parts": parts, "scales": scales});
    let files = q.has("paths");
    if output == "merged" && !files {
        answer["layer"] = json!(add_result(session, "Focus Stack", "Focus Stacked", &s.whole, images[images.len() / 2].offset));
        return Ok(answer);
    }
    let depth = if files || session.v5.deep.layers.is_empty() { BitDepth::U8 } else { session.bit_depth };
    let layers = if output == "merged" {
        let (pixels, deep) = layer_pixels(&s.whole, depth);
        vec![NewLayer { name: "Focus Stacked".into(), pixels, deep, mask: None, offset: (0, 0) }]
    } else {
        images
            .iter()
            .zip(s.placed.iter().zip(&s.masks))
            .map(|(i, (p, m))| {
                let (pixels, deep) = layer_pixels(&own_frame(p, &s.whole, m, w), depth);
                NewLayer { name: i.name.clone(), pixels, deep, mask: Some(mask8(m)), offset: (0, 0) }
            })
            .collect()
    };
    new_document(session, "Focus Stack", files, w as u32, h as u32, depth, layers);
    Ok(answer)
}
