//! Object selection from a rectangle, a lasso or clicks.
//!
//! The method is GrabCut (Rother, Kolmogorov and Blake 2004) on an image pyramid. The first cut
//! uses superpixels of a small copy of the image. Then a cut in a narrow band moves the border to
//! the correct pixels, one level at a time up to the full size. A last step computes soft edge
//! pixels from the colors on both sides of the border.

use std::sync::Arc;

use rayon::prelude::*;

use super::gmm::{Gmm, Sample};
use super::img::{self, dist2, dot, over_gray, remove_small, signed_distance, sub};
use super::maxflow::{Graph, HARD};
use super::slic::{Link, Superpixels};
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::outline::{FillRule, fill_polygons};

/// The longest side of the image that gives the superpixels.
const COARSE: usize = 512;
/// The weight of the border length against the color models. GrabCut uses the same value.
const GAMMA: f32 = 50.0;
/// The factor from energies to whole capacities.
const UNIT: f32 = 16.0;
/// The largest energy difference of one pixel. It limits the effect of colors that no model knows.
const MAX_ENERGY: f32 = 30.0;
/// Half of the width of the band that a finer level decides again.
const BAND_RADIUS: usize = 3;

/// One input of the user, in pixels of the complete image.
#[derive(Clone, Debug, PartialEq)]
pub enum Hint {
    /// The object is inside this rectangle: left, top, right, bottom.
    Rect([f32; 4]),
    /// The object is inside this closed line.
    Lasso(Vec<[f32; 2]>),
    /// A click or a stroke on the object (`add`) or on the background.
    Stroke { points: Vec<[f32; 2]>, radius: f32, add: bool },
}

/// The image data that all selections of one image share.
pub struct ImageModel {
    /// Level 0 is the complete image. Each next level has half the size.
    levels: Vec<Surface>,
    sp: Superpixels,
    /// Lab colors of the last level.
    lab: Vec<[f32; 3]>,
    /// The part of each superpixel that is not transparent.
    opaque: Vec<f32>,
    /// The usual color difference between two neighbors.
    step: f32,
    beta: Vec<f32>,
}

impl ImageModel {
    pub fn new(image: Surface) -> Self {
        let mut levels = vec![image];
        loop {
            let last = &levels[levels.len() - 1];
            if last.w.max(last.h) as usize <= COARSE {
                break;
            }
            levels.push(img::half(last));
        }
        let small = &levels[levels.len() - 1];
        let (w, h) = (small.w as usize, small.h as usize);
        let lab = img::lab_pixels(small);
        let size = ((w * h) as f32 / 1100.0).sqrt().clamp(3.0, 14.0);
        let sp = Superpixels::new(&lab, w, h, size, 8.0);
        let mut opaque = vec![0.0f32; sp.len()];
        for (l, p) in sp.label.iter().zip(small.data.chunks_exact(4)) {
            opaque[*l as usize] += p[3] as f32 / 255.0;
        }
        for (o, r) in opaque.iter_mut().zip(&sp.regions) {
            *o /= r.area.max(1.0);
        }
        let mut steps: Vec<f32> = Vec::new();
        for (i, links) in sp.links.iter().enumerate() {
            steps.extend(links.iter().filter(|l| l.to as usize > i).map(|l| color_step(&sp, i, l)));
        }
        let step = img::quantile(&mut steps, 0.4).clamp(0.5, 6.0);
        let beta = levels.iter().map(contrast_scale).collect();
        Self { levels, sp, lab, opaque, step, beta }
    }

    pub fn image(&self) -> &Surface {
        &self.levels[0]
    }

    pub fn superpixels(&self) -> &Superpixels {
        &self.sp
    }

    /// Superpixel statistics use this size.
    pub fn coarse_size(&self) -> (usize, usize) {
        (self.sp.w, self.sp.h)
    }

    /// Lab colors in the coarse size.
    pub fn coarse_lab(&self) -> &[[f32; 3]] {
        &self.lab
    }

    /// The usual color difference between two neighbor superpixels.
    pub fn usual_step(&self) -> f32 {
        self.step
    }

    /// The part of a superpixel that is not transparent.
    pub fn opacity(&self, region: usize) -> f32 {
        self.opaque[region]
    }

    /// The factor from complete image pixels to coarse pixels.
    pub fn scale(&self) -> f32 {
        1.0 / (1u32 << (self.levels.len() - 1)) as f32
    }

    /// The cost to go from a superpixel to its neighbor. A usual color difference costs little.
    pub fn step_cost(&self, i: usize, l: &Link) -> f32 {
        (color_step(&self.sp, i, l) - 1.5 * self.step).max(0.0) + 0.02 * self.step
    }

    fn sample(&self, i: usize, weight: f32) -> Sample {
        let r = &self.sp.regions[i];
        Sample { color: r.color, cov: r.cov, weight: r.area * weight }
    }
}

fn color_step(sp: &Superpixels, i: usize, l: &Link) -> f32 {
    dist2(sp.regions[i].color, sp.regions[l.to as usize].color).sqrt()
}

/// The factor `beta` of the contrast term: 1 / (2 * mean squared difference of neighbors).
fn contrast_scale(s: &Surface) -> f32 {
    let (w, h) = (s.w as usize, s.h as usize);
    let color = |i: usize| img::lab(over_gray(&s.data[i * 4..i * 4 + 4]));
    // About 20 000 pairs are sufficient for a mean value.
    let stride = ((w * h / 20_000).max(1)) | 1;
    let (mut sum, mut n) = (0.0f64, 0u32);
    for i in (0..w * h).step_by(stride) {
        if i % w + 1 < w {
            sum += dist2(color(i), color(i + 1)) as f64;
            n += 1;
        }
        if i / w + 1 < h {
            sum += dist2(color(i), color(i + w)) as f64;
            n += 1;
        }
    }
    let mean = if n == 0 { 0.0 } else { (sum / n as f64) as f32 };
    1.0 / (2.0 * mean.max(0.3))
}

/// A selected object. A correction gives a new value, so an undo step can keep the old one.
#[derive(Clone)]
pub struct Object {
    model: Arc<ImageModel>,
    pub hints: Vec<Hint>,
    /// An additional energy for each superpixel. A positive value prefers the object.
    bias: Vec<f32>,
    /// The label of each superpixel.
    region: Vec<bool>,
    /// The label of each pixel in the complete size.
    hard: Arc<Vec<bool>>,
    mask: Arc<Mask8>,
}

/// Hard labels on the coarse pixels: 1 is the object, -1 is the background, 0 is free.
struct Fixed {
    sp: Vec<i8>,
}

impl Object {
    /// Finds the object that the hints describe. At least one hint must mark the object.
    pub fn select(model: Arc<ImageModel>, hints: Vec<Hint>) -> Result<Object, String> {
        let area = hints.iter().any(|h| !matches!(h, Hint::Stroke { .. }));
        let click = hints.iter().any(|h| matches!(h, Hint::Stroke { add: true, .. }));
        if !area && !click {
            return Err("Give a rectangle, a lasso or a point on the object".into());
        }
        let sp = &model.sp;
        let limits = limits(&model, &hints, sp.w, sp.h);
        let fixed = fix_regions(&model, &hints, limits.as_ref());
        if !fixed.sp.iter().any(|f| *f >= 0) {
            return Err("The object area is outside the image".into());
        }
        let n = sp.len();
        let mut bias = vec![0.0f32; n];
        let mut region: Vec<bool>;
        if click {
            // Each region goes to the seed that it can reach with the smaller color change.
            let seeds: Vec<(usize, f32)> = (0..n).filter(|i| fixed.sp[*i] > 0).map(|i| (i, 0.0)).collect();
            let near = sp.distances(&seeds, |i, l| model.step_cost(i, l));
            let mut far_seeds: Vec<(usize, f32)> = (0..n).filter(|i| fixed.sp[*i] < 0).map(|i| (i, 0.0)).collect();
            if !area {
                // Image border regions are background, except those that are similar to the object.
                let mut edge: Vec<f32> = (0..n).filter(|i| sp.regions[*i].border > 0.0).map(|i| near[i]).collect();
                let limit = (0.4 * img::quantile(&mut edge, 0.75)).max(2.0 * model.step);
                far_seeds.extend((0..n).filter(|i| sp.regions[*i].border > 0.0 && near[*i] > limit && fixed.sp[*i] <= 0).map(|i| (i, 0.0)));
            }
            let far = sp.distances(&far_seeds, |i, l| model.step_cost(i, l));
            for i in 0..n {
                let (a, b) = (near[i].min(1e6), far[i].min(1e6));
                bias[i] = 4.0 * (b - a) / (a + b + model.step);
            }
            region = (0..n).map(|i| fixed.sp[i] > 0 || (fixed.sp[i] == 0 && bias[i] > 0.0)).collect();
            cut_regions(&model, &fixed, &bias, &mut region, 8);
        } else {
            region = select_inside_area(&model, &fixed, &mut bias);
        }
        if click {
            keep_connected(sp, &fixed, &mut region);
        }
        Ok(Self::finish(model, hints, bias, region, None))
    }

    /// Creates an object from a label for each superpixel, for example from [`cut_labels`].
    /// `bias` is an additional energy: a positive value prefers the object.
    pub fn from_labels(model: Arc<ImageModel>, region: Vec<bool>, bias: Vec<f32>) -> Object {
        Self::finish(model, Vec::new(), bias, region, None)
    }

    /// Creates an object from an existing mask, so that clicks can correct it.
    pub fn from_mask(model: Arc<ImageModel>, mask: &Mask8) -> Object {
        let (w, h) = (model.levels[0].w as usize, model.levels[0].h as usize);
        let hard: Vec<bool> = (0..w * h).map(|i| mask.get((i % w) as u32, (i / w) as u32) >= 128).collect();
        let shift = model.levels.len() - 1;
        let mut votes = vec![[0u32; 2]; model.sp.len()];
        for y in (0..h).step_by(2) {
            for x in (0..w).step_by(2) {
                votes[model.sp.at(x >> shift, y >> shift)][hard[y * w + x] as usize] += 1;
            }
        }
        let region = votes.iter().map(|v| v[1] > v[0]).collect();
        let bias = vec![0.0; model.sp.len()];
        Object { model, hints: Vec::new(), bias, region, hard: Arc::new(hard), mask: Arc::new(mask.clone_mask()) }
    }

    /// Corrects the object with a click or a stroke. The label changes near the click, in the
    /// region with a similar color. The other parts keep their label.
    pub fn correct(&self, hint: Hint) -> Object {
        let Hint::Stroke { add, .. } = hint else { return self.clone() };
        let model = &self.model;
        let sp = &model.sp;
        let mut hints = self.hints.clone();
        hints.push(hint);
        let hint = &hints[hints.len() - 1..];
        // A click can change the limits of the first rectangle, so only strokes stay fixed.
        let strokes: Vec<Hint> = hints.iter().filter(|h| matches!(h, Hint::Stroke { .. })).cloned().collect();
        let mut fixed = fix_regions(model, &strokes, None);
        let new = fix_regions(model, hint, None);
        let want = if add { 1 } else { -1 };
        for (f, n) in fixed.sp.iter_mut().zip(&new.sp) {
            if *n == want {
                *f = want;
            }
        }
        let seeds: Vec<(usize, f32)> = (0..sp.len()).filter(|i| new.sp[*i] == want).map(|i| (i, 0.0)).collect();
        // It is more expensive to go through regions that have the wanted label already.
        let near = sp.distances(&seeds, |i, l| model.step_cost(i, l) + if self.region[l.to as usize] == add { 2.0 * model.step } else { 0.0 });
        let reach = 5.0 * model.step + 4.0;
        let mut bias = self.bias.clone();
        let mut stay = vec![0.0f32; sp.len()];
        for i in 0..sp.len() {
            let a = (-0.5 * (near[i] / reach).powi(2)).exp();
            bias[i] = bias[i] * (1.0 - a) + want as f32 * 24.0 * a;
            stay[i] = bias[i] + if self.region[i] { 9.0 } else { -9.0 } * (1.0 - a);
        }
        let mut region = self.region.clone();
        for i in 0..sp.len() {
            if near[i] < 0.5 * reach {
                region[i] = add;
            }
        }
        cut_regions(model, &fixed, &stay, &mut region, 2);
        Self::finish(model.clone(), hints, bias, region, Some(self))
    }

    /// Moves the border of the superpixel labels to the correct pixels on all levels.
    fn finish(model: Arc<ImageModel>, hints: Vec<Hint>, bias: Vec<f32>, region: Vec<bool>, old: Option<&Object>) -> Object {
        let sp = &model.sp;
        let last = model.levels.len() - 1;
        let mut label: Vec<bool> = sp.label.iter().map(|l| region[*l as usize]).collect();
        // Parts that did not change keep their pixels from the last result.
        let changed: Option<Vec<bool>> = old.map(|o| {
            let mut c: Vec<bool> = region.iter().zip(&o.region).map(|(a, b)| a != b).collect();
            for (i, links) in sp.links.iter().enumerate() {
                if region[i] != o.region[i] {
                    links.iter().for_each(|l| c[l.to as usize] = true);
                }
            }
            c
        });
        for level in (0..=last).rev() {
            let s = &model.levels[level];
            let (w, h) = (s.w as usize, s.h as usize);
            if level < last {
                let pw = model.levels[level + 1].w as usize;
                let coarse = std::mem::take(&mut label);
                label = vec![false; w * h];
                label.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                    let from = &coarse[(y / 2) * pw..];
                    for (x, l) in row.iter_mut().enumerate() {
                        *l = from[x / 2];
                    }
                });
            }
            let radius = if level == last { (sp_size(sp) * 1.2).ceil() as usize } else { BAND_RADIUS };
            // A correction can go outside the first rectangle.
            let limits = if old.is_none() { limits(&model, &hints, w, h) } else { None };
            let seeds = seed_pixels(&hints, w, h, 1.0 / (1u32 << level) as f32);
            cut_band(&model, level, &mut label, radius, limits.as_ref(), &seeds, if level == last { Some(&bias) } else { None });
            if level == last {
                let area = label.iter().filter(|l| **l).count() as u32;
                let min = (area / 200).clamp(4, 400).max((w * h / 40_000) as u32);
                remove_small(&mut label, w, h, min, |i| seeds.get(&(i as u32)).is_some());
            }
        }
        let full = &model.levels[0];
        let w = full.w as usize;
        if let (Some(o), Some(changed)) = (old, &changed) {
            // Far from the change, the old pixels stay.
            label.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, l) in row.iter_mut().enumerate() {
                    if !changed[sp.at(x >> last, y >> last)] {
                        *l = o.hard[y * w + x];
                    }
                }
            });
        }
        let mask = soft_edges(full, &label);
        Object { model: model.clone(), hints, bias, region, hard: Arc::new(label), mask: Arc::new(mask) }
    }

    pub fn model(&self) -> &Arc<ImageModel> {
        &self.model
    }

    /// The selection mask with soft edge pixels.
    pub fn mask(&self) -> &Arc<Mask8> {
        &self.mask
    }

    /// The label of each superpixel.
    pub fn regions(&self) -> &[bool] {
        &self.region
    }

    /// The mask without soft edge pixels.
    pub fn hard_mask(&self) -> Mask8 {
        let s = self.model.image();
        let mut m = Mask8::new(s.w, s.h, 0);
        m.data.iter_mut().zip(self.hard.iter()).for_each(|(m, l)| *m = *l as u8 * 255);
        m
    }

    /// The part of the border that lies on a visible color edge, 0 to 1. A low value means that
    /// the border is a guess.
    pub fn border_quality(&self) -> f32 {
        border_quality(&self.model, &self.region)
    }

    /// Gives an error if the hints show no object: the mask is empty, or its border has no color edge at all. A
    /// picture with one color is an example. An object that fills the complete picture has no border.
    pub fn check(&self) -> Result<(), String> {
        let complete = self.region.iter().all(|r| *r);
        if self.mask.data.iter().any(|v| *v >= 128) && (complete || self.border_quality() >= 0.05) {
            return Ok(());
        }
        Err("There is no object in this area. Draw the rectangle around a complete object, or press on the object.".into())
    }
}

/// See [`Object::border_quality`].
pub fn border_quality(model: &ImageModel, region: &[bool]) -> f32 {
    let sp = &model.sp;
    let (mut good, mut all) = (0.0, 0.0);
    for (i, links) in sp.links.iter().enumerate() {
        for l in links.iter().filter(|l| region[i] && !region[l.to as usize]) {
            let d = color_step(sp, i, l);
            good += l.length * (d / (d + 2.5 * model.step + 3.0));
            all += l.length;
        }
    }
    if all == 0.0 { 0.0 } else { (good / all * 1.25f32).min(1.0) }
}

/// The superpixel labels and the additional energies of the object in a rectangle or a lasso.
pub fn area_labels(model: &ImageModel, area: &Hint) -> Option<(Vec<bool>, Vec<f32>)> {
    let hints = [area.clone()];
    let fixed = fix_regions(model, &hints, limits(model, &hints, model.sp.w, model.sp.h).as_ref());
    if !fixed.sp.contains(&0) {
        return None;
    }
    let mut bias = vec![0.0; model.sp.len()];
    let label = select_inside_area(model, &fixed, &mut bias);
    Some((label, bias))
}

/// Improves the labels of the superpixels with GrabCut. `background` marks regions that can never
/// belong to the object. Returns the energy of the result.
pub fn cut_labels(model: &ImageModel, label: &mut [bool], bias: &[f32], background: &[bool], rounds: usize) -> f32 {
    let fixed = Fixed { sp: background.iter().map(|b| if *b { -1 } else { 0 }).collect() };
    label.iter_mut().zip(background).for_each(|(l, b)| *l &= !b);
    cut_regions(model, &fixed, bias, label, rounds)
}

fn sp_size(sp: &Superpixels) -> f32 {
    ((sp.w * sp.h) as f32 / sp.len().max(1) as f32).sqrt()
}

/// The area that the rectangles and lassos allow, in the size of one level. `None` without limit.
fn limits(model: &ImageModel, hints: &[Hint], w: usize, h: usize) -> Option<Mask8> {
    let full = model.image();
    let (sx, sy) = (w as f32 / full.w as f32, h as f32 / full.h as f32);
    let polygons: Vec<Vec<(f32, f32)>> = hints
        .iter()
        .filter_map(|hint| match hint {
            Hint::Rect([x0, y0, x1, y1]) => {
                let (l, r) = (x0.min(*x1) * sx, x0.max(*x1) * sx);
                let (t, b) = (y0.min(*y1) * sy, y0.max(*y1) * sy);
                Some(vec![(l, t), (r, t), (r, b), (l, b)])
            }
            Hint::Lasso(points) => Some(points.iter().map(|p| (p[0] * sx, p[1] * sy)).collect()),
            Hint::Stroke { .. } => None,
        })
        .collect();
    (!polygons.is_empty()).then(|| fill_polygons(&polygons, w as u32, h as u32, FillRule::NonZero))
}

/// The pixels that the strokes mark, in the size of one level.
fn seed_pixels(hints: &[Hint], w: usize, h: usize, scale: f32) -> std::collections::HashMap<u32, bool> {
    let mut out = std::collections::HashMap::new();
    for hint in hints {
        if let Hint::Stroke { points, radius, add } = hint {
            for_stroke(points, *radius, scale, w, h, |i| {
                out.insert(i as u32, *add);
            });
        }
    }
    out
}

/// Finds the object inside of a rectangle `(x, y, w, h)` of an image, without a session. The area
/// `select` uses this function for the rectangle mode of its object tool.
pub fn object_in_rect(image: &Surface, (x, y, w, h): (u32, u32, u32, u32)) -> Result<Mask8, String> {
    let model = Arc::new(ImageModel::new(image.clone_surface()));
    let rect = [x as f32, y as f32, x.saturating_add(w) as f32, y.saturating_add(h) as f32];
    let object = Object::select(model, vec![Hint::Rect(rect)])?;
    object.check()?;
    Ok(object.mask().clone_mask())
}

/// Calls `f` for each pixel with its center in a stroke. A small stroke marks at least one pixel.
pub fn for_stroke(points: &[[f32; 2]], radius: f32, scale: f32, w: usize, h: usize, mut f: impl FnMut(usize)) {
    let r = (radius * scale).max(0.71);
    let at = |p: &[f32; 2]| [p[0] * scale, p[1] * scale];
    let finite = |p: &[f32; 2]| p[0].is_finite() && p[1].is_finite();
    for k in 0..points.len() {
        let (a, b) = (at(&points[k.saturating_sub(1)]), at(&points[k]));
        if !finite(&a) || !finite(&b) || (k == 0 && points.len() > 1) {
            continue;
        }
        let range = |a: f32, b: f32, n: usize| {
            let lo = (a.min(b) - r).floor().clamp(0.0, n as f32) as usize;
            let hi = (a.max(b) + r).ceil().clamp(0.0, n as f32) as usize;
            lo..hi
        };
        let d = [b[0] - a[0], b[1] - a[1]];
        let len2 = d[0] * d[0] + d[1] * d[1];
        for y in range(a[1], b[1], h) {
            for x in range(a[0], b[0], w) {
                let p = [x as f32 + 0.5 - a[0], y as f32 + 0.5 - a[1]];
                let t = if len2 > 0.0 { ((p[0] * d[0] + p[1] * d[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
                if (p[0] - t * d[0]).powi(2) + (p[1] - t * d[1]).powi(2) <= r * r {
                    f(y * w + x);
                }
            }
        }
    }
}

/// Decides which superpixels have a fixed label.
fn fix_regions(model: &ImageModel, hints: &[Hint], limits: Option<&Mask8>) -> Fixed {
    let sp = &model.sp;
    let mut votes = vec![[0.0f32; 3]; sp.len()];
    if let Some(m) = limits {
        for (l, v) in sp.label.iter().zip(&m.data) {
            votes[*l as usize][2] += (*v < 128) as u8 as f32;
        }
    }
    for hint in hints {
        if let Hint::Stroke { points, radius, add } = hint {
            for_stroke(points, *radius, model.scale(), sp.w, sp.h, |i| votes[sp.label[i] as usize][*add as usize] += 1.0);
        }
    }
    let sp = (0..sp.len())
        .map(|i| {
            let [minus, plus, outside] = votes[i];
            if plus > minus {
                1
            } else if minus > plus || outside > 0.5 * sp.regions[i].area || model.opaque[i] < 0.03 {
                -1
            } else {
                0
            }
        })
        .collect();
    Fixed { sp }
}

/// Finds the object in a rectangle or a lasso without clicks. The result of GrabCut depends on
/// the first labels, so the function tries some and keeps the result with the lowest energy.
fn select_inside_area(model: &ImageModel, fixed: &Fixed, bias: &mut [f32]) -> Vec<bool> {
    let sp = &model.sp;
    let n = sp.len();
    let inside: Vec<usize> = (0..n).filter(|i| fixed.sp[*i] == 0).collect();
    let total: f32 = inside.iter().map(|i| sp.regions[*i].area).sum();
    // The center and the size of the free area give a weak position term.
    let mut center = [0.0f32; 2];
    let mut area = [f32::INFINITY, f32::INFINITY, 0.0, 0.0];
    for i in &inside {
        let r = &sp.regions[*i];
        for k in 0..2 {
            center[k] += r.center[k] * r.area / total.max(1.0);
            area[k] = area[k].min(r.center[k]);
            area[k + 2] = area[k + 2].max(r.center[k]);
        }
    }
    let spread = (total / std::f32::consts::PI).sqrt().max(1.0);
    let radial = |i: usize| (sp.regions[i].center[0] - center[0]).hypot(sp.regions[i].center[1] - center[1]) / spread;
    for i in &inside {
        bias[*i] = 1.5 * (0.8 - radial(*i)).clamp(-1.0, 0.8);
    }
    // Background near the area is more important than background far away.
    let ring: Vec<(usize, f32)> = inside.iter().map(|i| (*i, 0.0)).collect();
    let away = sp.distances(&ring, |i, l| {
        let (a, b) = (sp.regions[i].center, sp.regions[l.to as usize].center);
        (a[0] - b[0]).hypot(a[1] - b[1])
    });
    let outside: Vec<Sample> =
        (0..n).filter(|i| fixed.sp[*i] < 0).map(|i| model.sample(i, model.opaque[i].max(0.02) * (-away[i] / spread).exp().max(1e-3))).collect();
    let everything: Vec<bool> = (0..n).map(|i| fixed.sp[i] == 0).collect();
    let middle: Vec<bool> = (0..n).map(|i| fixed.sp[i] == 0 && radial(i) < 0.7).collect();
    let mut starts = vec![everything, middle];
    if let Some(bg) = Gmm::fit(&outside) {
        // Regions with a color that the background does not have, and with an edge around them.
        let energy: Vec<f32> = (0..n).map(|i| bg.sample_energy(&model.sample(i, 1.0))).collect();
        let mut known: Vec<f32> = (0..n).filter(|i| fixed.sp[*i] < 0 && away[*i] < spread).map(|i| energy[i]).collect();
        let (usual, high) = (img::quantile(&mut known, 0.5), img::quantile(&mut known, 0.97));
        let edge: Vec<(usize, f32)> = (0..n).filter(|i| fixed.sp[*i] < 0).map(|i| (i, 0.0)).collect();
        let way = sp.distances(&edge, |i, l| model.step_cost(i, l));
        let score =
            |i: usize| ((energy[i] - usual) / (high - usual + 3.0)).clamp(0.0, 3.0) + (way[i] / (6.0 * model.step + 6.0)).min(1.5) + 0.3 * bias[i];
        let mut inner: Vec<f32> = inside.iter().map(|i| score(*i)).collect();
        // At least 5 % and at most 85 % of the regions start as the object.
        let limit = 1.0f32.clamp(img::quantile(&mut inner, 0.15), img::quantile(&mut inner, 0.95));
        starts.push((0..n).map(|i| fixed.sp[i] == 0 && score(i) >= limit).collect());
    }
    let results: Vec<(f32, Vec<bool>)> = starts
        .into_par_iter()
        .map(|mut label| {
            let e = cut_regions(model, fixed, bias, &mut label, 10) / total.max(1.0);
            // The user draws the area around the object, so the object comes near to all sides.
            let mut b = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
            for i in (0..n).filter(|i| label[*i]) {
                for k in 0..2 {
                    b[k] = b[k].min(sp.regions[i].center[k]);
                    b[k + 2] = b[k + 2].max(sp.regions[i].center[k]);
                }
            }
            let gap: f32 = (0..2).map(|k| ((b[k] - area[k]) + (area[k + 2] - b[k + 2])).max(0.0) / (area[k + 2] - area[k]).max(1.0)).sum();
            (e + 2.0 * gap.min(2.0), label)
        })
        .collect();
    results.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|r| r.1).unwrap_or_default()
}

/// Learns the color models from the labels and cuts the graph of superpixels, until the labels
/// do not change. Returns the energy of the result.
fn cut_regions(model: &ImageModel, fixed: &Fixed, bias: &[f32], label: &mut [bool], rounds: usize) -> f32 {
    let sp = &model.sp;
    let n = sp.len();
    let beta = model.beta[model.beta.len() - 1];
    // The factor 2 stands for the diagonal pairs that the length does not count.
    let link_cost = |l: &Link| GAMMA * 2.0 * l.length * (-beta * l.contrast / l.length).exp();
    let mut energy = f32::INFINITY;
    for _ in 0..rounds {
        let samples =
            |side: bool| -> Vec<Sample> { (0..n).filter(|i| label[*i] == side).map(|i| model.sample(i, model.opaque[i].max(0.02))).collect() };
        let (Some(fg), Some(bg)) = (Gmm::fit(&samples(true)), Gmm::fit(&samples(false))) else { break };
        // The energy of each region as the object and as the background.
        let cost: Vec<[f32; 2]> = (0..n)
            .map(|i| {
                let s = model.sample(i, 1.0);
                let (f, b) = (fg.sample_energy(&s), bg.sample_energy(&s));
                let low = f.min(b);
                [f.min(low + MAX_ENERGY) * s.weight, (b.min(low + MAX_ENERGY) + bias[i]) * s.weight]
            })
            .collect();
        let mut g = Graph::new(n, n * 4);
        for i in 0..n {
            let d = ((cost[i][1] - cost[i][0]) * UNIT) as i32;
            match fixed.sp[i] {
                0 => g.add_terminal(i, d.max(0), (-d).max(0)),
                1.. => g.add_terminal(i, HARD, 0),
                _ => g.add_terminal(i, 0, HARD),
            }
            for l in sp.links[i].iter().filter(|l| l.to as usize > i) {
                let v = (link_cost(l) * UNIT) as i32 + 1;
                g.add_edge(i, l.to as usize, v, v);
            }
        }
        g.solve();
        let new: Vec<bool> = (0..n).map(|i| g.on_source_side(i, label[i])).collect();
        if !new.iter().any(|v| *v) {
            break;
        }
        energy = (0..n)
            .map(|i| {
                let border: f32 = sp.links[i].iter().filter(|l| new[i] && !new[l.to as usize]).map(link_cost).sum();
                cost[i][!new[i] as usize] + border
            })
            .sum();
        let same = new == label;
        label.copy_from_slice(&new);
        if same {
            break;
        }
    }
    energy
}

/// Removes parts of the object that do not touch a click of the user.
fn keep_connected(sp: &Superpixels, fixed: &Fixed, label: &mut [bool]) {
    let mut seen = vec![false; sp.len()];
    let mut stack: Vec<usize> = (0..sp.len()).filter(|i| fixed.sp[*i] > 0).collect();
    stack.iter().for_each(|i| seen[*i] = true);
    while let Some(i) = stack.pop() {
        for l in &sp.links[i] {
            let j = l.to as usize;
            if label[j] && !seen[j] {
                seen[j] = true;
                stack.push(j);
            }
        }
    }
    label.iter_mut().zip(&seen).for_each(|(l, s)| *l &= *s);
}

/// Decides the pixels near the border again, with color models of this level.
fn cut_band(
    model: &ImageModel,
    level: usize,
    label: &mut [bool],
    radius: usize,
    limits: Option<&Mask8>,
    seeds: &std::collections::HashMap<u32, bool>,
    bias: Option<&[f32]>,
) {
    let s = &model.levels[level];
    let (w, h) = (s.w as usize, s.h as usize);
    let band = border_band(label, w, h, radius);
    if band.is_empty() {
        return;
    }
    let color = |i: usize| img::lab(over_gray(&s.data[i * 4..i * 4 + 4]));
    let Some((fg, bg)) = local_models(label, w, h, &band, radius, &color) else { return };
    // Node numbers start at 1. The value 0 is a pixel outside the band.
    let mut node = vec![0u32; w * h];
    for (k, i) in band.iter().enumerate() {
        node[*i as usize] = k as u32 + 1;
    }
    let beta = model.beta[level];
    struct Px {
        terminal: [i32; 2],
        /// Capacities to the neighbors right, down left, down and down right.
        forward: [i32; 4],
    }
    const NEXT: [(isize, isize); 4] = [(1, 0), (-1, 1), (0, 1), (1, 1)];
    let px: Vec<Px> = band
        .par_iter()
        .with_min_len(512)
        .map(|i| {
            let i = *i as usize;
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            let c = color(i);
            let mut d = (bg.energy(c) - fg.energy(c)).clamp(-MAX_ENERGY, MAX_ENERGY);
            if let Some(b) = bias {
                d += b[model.sp.label[i] as usize];
            }
            let d = (d * UNIT) as i32;
            let mut terminal = [d.max(0), (-d).max(0)];
            if limits.is_some_and(|m| m.data[i] < 128) || s.data[i * 4 + 3] < 8 {
                terminal = [0, HARD];
            }
            if let Some(add) = seeds.get(&(i as u32)) {
                terminal = if *add { [HARD, 0] } else { [0, HARD] };
            }
            let mut forward = [0; 4];
            for (k, (dx, dy)) in NEXT.iter().enumerate() {
                let length = if k % 2 == 1 { std::f32::consts::SQRT_2 } else { 1.0 };
                for sign in [1, -1] {
                    let (nx, ny) = (x + dx * sign, y + dy * sign);
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    let in_band = node[j] != 0;
                    if in_band && sign < 0 {
                        continue;
                    }
                    let v = (GAMMA / length * (-beta * dist2(c, color(j))).exp() * UNIT) as i32 + 1;
                    if in_band {
                        forward[k] = v;
                    } else {
                        terminal[!label[j] as usize] += v;
                    }
                }
            }
            Px { terminal, forward }
        })
        .collect();
    let mut g = Graph::new(band.len(), band.len() * 4);
    for (k, p) in px.iter().enumerate() {
        g.add_terminal(k, p.terminal[0], p.terminal[1]);
        let i = band[k] as isize;
        for (v, (dx, dy)) in p.forward.iter().zip(NEXT) {
            if *v > 0 {
                g.add_edge(k, node[(i + dy * w as isize + dx) as usize] as usize - 1, *v, *v);
            }
        }
    }
    g.solve();
    let new: Vec<bool> = (0..band.len()).map(|k| g.on_source_side(k, label[band[k] as usize])).collect();
    for (i, v) in band.iter().zip(new) {
        label[*i as usize] = v;
    }
}

/// The pixels at most `r` pixels away from a border between labels, in reading order.
fn border_band(label: &[bool], w: usize, h: usize, r: usize) -> Vec<u32> {
    let edge: Vec<u32> = (0..h)
        .into_par_iter()
        .flat_map_iter(|y| {
            let row = &label[y * w..(y + 1) * w];
            let below = if y + 1 < h { &label[(y + 1) * w..(y + 2) * w] } else { row };
            (0..w).filter(move |x| (x + 1 < w && row[*x] != row[x + 1]) || row[*x] != below[*x]).map(move |x| (y * w + x) as u32)
        })
        .collect();
    let mut mark = vec![false; w * h];
    let mut rows = vec![false; h];
    for i in &edge {
        let (x, y) = (*i as usize % w, *i as usize / w);
        let (x0, x1) = ((x + 1).saturating_sub(r), (x + r + 1).min(w));
        for yy in (y + 1).saturating_sub(r)..(y + r + 1).min(h) {
            mark[yy * w + x0..yy * w + x1].fill(true);
            rows[yy] = true;
        }
    }
    (0..h).filter(|y| rows[*y]).flat_map(|y| (y * w..(y + 1) * w).filter(|i| mark[*i]).map(|i| i as u32).collect::<Vec<_>>()).collect()
}

/// Learns color models from pixels near the band, on the inner and on the outer side.
fn local_models(label: &[bool], w: usize, h: usize, band: &[u32], radius: usize, color: &(impl Fn(usize) -> [f32; 3] + Sync)) -> Option<(Gmm, Gmm)> {
    // Pixels that are some steps away from the band have a safe label.
    let reach = [radius as isize + 1, radius as isize * 2 + 2, radius as isize * 4 + 6];
    let stride = (band.len() / 1500).max(1);
    let mut picked: [Vec<u32>; 2] = Default::default();
    for (k, i) in band.iter().step_by(stride).enumerate() {
        let (x, y) = ((*i as usize % w) as isize, (*i as usize / w) as isize);
        let r = reach[k % 3];
        for (dx, dy) in [(r, 0), (-r, 0), (0, r), (0, -r), (r, r), (-r, -r), (r, -r), (-r, r)] {
            let (nx, ny) = (x + dx, y + dy);
            if nx >= 0 && ny >= 0 && nx < w as isize && ny < h as isize {
                let j = ny as usize * w + nx as usize;
                picked[label[j] as usize].push(j as u32);
            }
        }
    }
    let samples = |list: &[u32]| -> Vec<Sample> { list.par_iter().with_min_len(256).map(|i| Sample::pixel(color(*i as usize))).collect() };
    let (fg, bg) = rayon::join(|| Gmm::fit(&samples(&picked[1])), || Gmm::fit(&samples(&picked[0])));
    Some((fg?, bg?))
}

/// Computes the opacity of the pixels at the border. The color of a mixed pixel lies between the
/// mean colors on both sides. Where these colors are similar, the distance to the border decides.
fn soft_edges(s: &Surface, label: &[bool]) -> Mask8 {
    const R: isize = 5;
    let (w, h) = (s.w as usize, s.h as usize);
    let mut mask = Mask8::new(s.w, s.h, 0);
    mask.data.par_chunks_mut(4096).zip(label.par_chunks(4096)).for_each(|(m, l)| {
        for (m, l) in m.iter_mut().zip(l) {
            *m = *l as u8 * 255;
        }
    });
    let near = border_band(label, w, h, 2);
    if near.is_empty() {
        return mask;
    }
    let color = |i: usize| over_gray(&s.data[i * 4..i * 4 + 4]).map(|v| v as f32);
    let alpha: Vec<u8> = near
        .par_iter()
        .with_min_len(256)
        .map(|i| {
            let i = *i as usize;
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            // The nearest pixel with the other label gives the distance to the border.
            let mut other = f32::INFINITY;
            let mut sum = [[0.0f32; 3]; 2];
            let mut sum2 = [0.0f32; 2];
            let mut n = [0.0f32; 2];
            for dy in -R..=R {
                for dx in -R..=R {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    let d2 = (dx * dx + dy * dy) as f32;
                    if label[j] != label[i] {
                        other = other.min(d2);
                    }
                    // Pixels at the border itself can be mixed. They do not count.
                    let room = nx > 1 && ny > 1 && nx + 2 < w as isize && ny + 2 < h as isize;
                    if room && (label[j - 2] != label[j] || label[j + 2] != label[j] || label[j - 2 * w] != label[j] || label[j + 2 * w] != label[j])
                    {
                        continue;
                    }
                    let k = label[j] as usize;
                    let g = (-d2 / 16.0).exp();
                    let c = color(j);
                    for q in 0..3 {
                        sum[k][q] += g * c[q];
                    }
                    sum2[k] += g * dot(c, c);
                    n[k] += g;
                }
            }
            let inside = label[i];
            let distance = other.sqrt() - 0.5;
            let shape = if inside { 0.5 + distance } else { 0.5 - distance }.clamp(0.0, 1.0);
            let mut a = shape;
            if n[0] > 0.5 && n[1] > 0.5 {
                let mean: [[f32; 3]; 2] = std::array::from_fn(|k| sum[k].map(|v| v / n[k]));
                let var = (0..2).map(|k| (sum2[k] / n[k] - dot(mean[k], mean[k])).max(0.0)).fold(0.0, f32::max);
                let line = sub(mean[1], mean[0]);
                let len2 = dot(line, line);
                let by_color = (dot(sub(color(i), mean[0]), line) / len2.max(1.0)).clamp(0.0, 1.0);
                let trust = len2 / (len2 + 9.0 * var + 150.0);
                a = trust * by_color + (1.0 - trust) * shape;
            }
            // Two pixels away from the border nothing is mixed.
            let fade = (distance - 1.0).clamp(0.0, 1.0);
            let pure = inside as u8 as f32;
            img::unit_to_u8(a * (1.0 - fade) + pure * fade)
        })
        .collect();
    for (i, a) in near.iter().zip(alpha) {
        mask.data[*i as usize] = a;
    }
    mask
}

/// The signed distance of each pixel to the border of a mask.
pub fn mask_distance(m: &Mask8) -> img::Plane {
    let inside: Vec<bool> = m.data.iter().map(|v| *v >= 128).collect();
    signed_distance(&inside, m.w as usize, m.h as usize)
}

#[cfg(test)]
mod tests {
    use super::super::testimg::{blob, compose, coverage, iou, object_scene};
    use super::*;

    fn click(x: f32, y: f32, add: bool) -> Hint {
        Hint::Stroke { points: vec![[x, y]], radius: 4.0, add }
    }

    #[test]
    fn a_rectangle_finds_an_object_with_noise() {
        for noise in [0.0, 6.0, 12.0] {
            let (s, truth) = object_scene(640, 420, noise);
            let model = Arc::new(ImageModel::new(s));
            let o = Object::select(model, vec![Hint::Rect([180.0, 80.0, 440.0, 360.0])]).unwrap();
            let v = iou(o.mask(), &truth);
            assert!(v > 0.97, "noise {noise}: intersection over union {v}");
            assert!(o.border_quality() > 0.6, "{}", o.border_quality());
        }
    }

    #[test]
    fn the_function_for_the_select_area_finds_the_object() {
        let (s, truth) = object_scene(640, 420, 6.0);
        let mask = object_in_rect(&s, (180, 80, 260, 280)).unwrap();
        assert!(iou(&mask, &truth) > 0.97, "{}", iou(&mask, &truth));
    }

    #[test]
    fn a_lasso_and_clicks_find_the_same_object() {
        let (s, truth) = object_scene(640, 420, 6.0);
        let model = Arc::new(ImageModel::new(s));
        let ring =
            (0..24).map(|i| (i as f32 / 24.0 * std::f32::consts::TAU).sin_cos()).map(|(a, b)| [300.0 + 150.0 * a, 220.0 + 150.0 * b]).collect();
        let lasso = Object::select(model.clone(), vec![Hint::Lasso(ring)]).unwrap();
        assert!(iou(lasso.mask(), &truth) > 0.97, "{}", iou(lasso.mask(), &truth));
        // The object has two colors, so one click on each of them is necessary.
        let clicks = Object::select(model, vec![click(300.0, 180.0, true), click(300.0, 270.0, true)]).unwrap();
        assert!(iou(clicks.mask(), &truth) > 0.97, "{}", iou(clicks.mask(), &truth));
    }

    #[test]
    fn corrections_add_and_remove_one_part() {
        let (w, h) = (640, 420);
        let two = |x: f32, y: f32| blob(x, y, 200.0, 210.0, 90.0, 0.0, 1.0).max(blob(x, y, 460.0, 210.0, 80.0, 6.0, 4.0));
        let (both, left) = (coverage(w, h, two), coverage(w, h, |x, y| blob(x, y, 200.0, 210.0, 90.0, 0.0, 1.0)));
        let s = compose(w, h, |x, y| [90.0 + x * 0.05, 110.0, 120.0 + y * 0.05], |_, _| [210.0, 80.0, 60.0], &both, 5.0, 3);
        let model = Arc::new(ImageModel::new(s));
        let one = Object::select(model, vec![Hint::Rect([90.0, 90.0, 310.0, 330.0])]).unwrap();
        assert!(iou(one.mask(), &left) > 0.97, "{}", iou(one.mask(), &left));
        let two = one.correct(click(460.0, 200.0, true));
        assert!(iou(two.mask(), &both) > 0.97, "{}", iou(two.mask(), &both));
        let back = two.correct(click(450.0, 230.0, false));
        assert!(iou(back.mask(), &left) > 0.97, "{}", iou(back.mask(), &left));
        assert_eq!(back.hints.len(), 3);
        let from_mask = Object::from_mask(one.model().clone(), one.mask()).correct(click(460.0, 200.0, true));
        assert!(iou(from_mask.mask(), &both) > 0.97);
    }

    #[test]
    fn edge_pixels_have_the_true_opacity() {
        let (w, h) = (400, 300);
        let truth = coverage(w, h, |x, y| blob(x, y, 200.3, 150.6, 90.0, 0.0, 1.0));
        let s = compose(w, h, |_, _| [30.0, 60.0, 120.0], |_, _| [230.0, 200.0, 60.0], &truth, 0.0, 1);
        let o = Object::select(Arc::new(ImageModel::new(s)), vec![Hint::Rect([80.0, 40.0, 320.0, 270.0])]).unwrap();
        let worst = o.mask().data.iter().zip(&truth.data).map(|(m, t)| (*m as f32 / 255.0 - t).abs()).fold(0.0, f32::max);
        assert!(worst < 0.03, "largest error of the opacity: {worst}");
        assert!(o.hard_mask().data.iter().all(|v| *v == 0 || *v == 255));
    }

    #[test]
    fn unusual_input_gives_an_error_or_a_result() {
        let flat = Surface::new(40, 30, crate::rt_core::color::Rgba8::new(90, 90, 90, 255));
        let model = Arc::new(ImageModel::new(flat));
        assert!(Object::select(model.clone(), vec![]).is_err());
        assert!(Object::select(model.clone(), vec![click(5.0, 5.0, false)]).is_err());
        assert!(Object::select(model.clone(), vec![Hint::Rect([100.0, 100.0, 200.0, 200.0])]).is_err());
        assert!(Object::select(model.clone(), vec![Hint::Rect([f32::NAN, 0.0, 9.0, 9.0])]).is_err());
        let o = Object::select(model.clone(), vec![Hint::Rect([-50.0, -50.0, 500.0, 500.0])]).unwrap();
        assert_eq!((o.mask().w, o.mask().h), (40, 30));
        let far = Object::select(model, vec![click(20.0, 15.0, true)]).unwrap().correct(click(-500.0, 1e9, true));
        assert_eq!(far.mask().data.len(), 1200);
        for (w, h) in [(1, 1), (1, 9), (3, 2), (900, 2)] {
            let model = Arc::new(ImageModel::new(Surface::blank(w, h)));
            let _ = Object::select(model.clone(), vec![Hint::Rect([0.0, 0.0, 2.0, 2.0])]);
            let _ = Object::select(model, vec![click(0.5, 0.5, true)]);
        }
    }
}
