//! Automatic selection of the main subject: a saliency map on superpixels, then a graph cut.
//!
//! The base is the robust background detection of Zhu, Liang, Wei and Sun (2014): a region that
//! has a long common border with the image border is background. Weak cues from texture, focus,
//! position and skin-like color change the map. No model with learned knowledge is in use, so the
//! method finds what looks different from the surroundings. It does not know what an object is.

use std::sync::Arc;

use rayon::prelude::*;

use super::img::{self, Area2, bounds, dist2};
use super::progress::Step;
use super::segment::{Hint, ImageModel, Object, area_labels, border_quality, cut_labels};

/// The color distance (Lab) at which two regions stop being the same surface.
const SIGMA_COLOR: f32 = 10.0;
/// The reach of the contrast in parts of the longer image side.
const SIGMA_SPACE: f32 = 0.25;
/// A subject whose mean color difference is smaller gets a low saliency.
const CLEAR_CONTRAST: f32 = 14.0;

/// The saliency of each superpixel.
#[derive(Clone, Debug, Default)]
pub struct Saliency {
    /// 0 (background) to 1 (subject).
    pub value: Vec<f32>,
    /// The probability that a region belongs to the background, from its contact with the image
    /// border.
    pub background: Vec<f32>,
    /// The mean difference in color and texture from the background regions, in Lab units.
    pub contrast: Vec<f32>,
}

/// One proposal for the subject.
#[derive(Clone)]
pub struct Candidate {
    pub object: Object,
    /// How sure the method is, 0 to 1.
    pub confidence: f32,
    /// The part of the image that the object covers.
    pub coverage: f32,
    pub bounds: Area2,
}

/// Computes the saliency map.
pub fn saliency(model: &ImageModel) -> Saliency {
    let sp = model.superpixels();
    let n = sp.len();
    let (w, h) = model.coarse_size();
    let side = w.max(h) as f32;
    let texture = region_texture(model);
    let border: Vec<usize> = (0..n).filter(|i| sp.regions[*i].border > 0.0 || model.opacity(*i) < 0.5).collect();
    let is_border: Vec<bool> = (0..n).map(|i| sp.regions[i].border > 0.0 || model.opacity(i) < 0.5).collect();
    let feature = |i: usize| (sp.regions[i].color, texture[i]);
    let differ = |i: usize, j: usize| {
        let (a, b) = (feature(i), feature(j));
        (dist2(a.0, b.0) + (a.1 - b.1).powi(2)).sqrt()
    };
    // Border regions are neighbors of each other, because an object can divide the background.
    let steps: Vec<Vec<(u32, f32)>> = (0..n)
        .into_par_iter()
        .map(|i| {
            let mut list: Vec<(u32, f32)> = sp.links[i].iter().map(|l| (l.to, model.step_cost(i, l))).collect();
            if is_border[i] {
                list.extend(border.iter().filter(|j| **j != i).map(|j| (*j as u32, differ(i, *j))).filter(|(_, d)| *d < 3.0 * SIGMA_COLOR));
            }
            list
        })
        .collect();
    let connected: Vec<f32> = (0..n)
        .into_par_iter()
        .map(|i| {
            let (mut area, mut contact) = (0.0f32, 0.0f32);
            for (j, d) in reach(&steps, i, 3.5 * SIGMA_COLOR) {
                let s = (-0.5 * (d / SIGMA_COLOR).powi(2)).exp();
                area += s;
                contact += if is_border[j] { s } else { 0.0 };
            }
            contact / area.max(1e-6).sqrt()
        })
        .collect();
    let background: Vec<f32> = connected.iter().map(|c| 1.0 - (-0.5 * c * c).exp()).collect();
    let mut contrast: Vec<f32> = (0..n)
        .into_par_iter()
        .map(|i| {
            let (mut sum, mut weight) = (0.0f32, 1e-6f32);
            let a = sp.regions[i].center;
            for j in 0..n {
                let b = sp.regions[j].center;
                let d2 = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)) / (side * side);
                let k = (-0.5 * d2 / (SIGMA_SPACE * SIGMA_SPACE)).exp() * background[j] * sp.regions[j].area;
                sum += k * differ(i, j);
                weight += k;
            }
            sum / weight
        })
        .collect();
    let raw = contrast.clone();
    // In a noisy image all neighbors differ, so an object must differ more.
    let top = contrast.iter().fold(0.0f32, |a, b| a.max(*b)).max(CLEAR_CONTRAST).max(8.0 * model.usual_step());
    contrast.iter_mut().for_each(|c| *c /= top);
    let limit = otsu(&contrast);
    let focus = focus_cue(model, &is_border);
    let skin = skin_cue(model);
    let wanted: Vec<f32> = (0..n)
        .map(|i| {
            let c = sp.regions[i].center;
            let off = [(c[0] - w as f32 * 0.5) / w as f32, (c[1] - h as f32 * 0.5) / h as f32];
            let middle = (-(off[0] * off[0] + off[1] * off[1]) / (2.0 * 0.3 * 0.3)).exp();
            let base = if contrast[i] < limit { 0.0 } else { contrast[i] };
            let free = 1.0 - background[i];
            base * (0.55 + 0.6 * middle) + free * (0.35 * focus[i] * middle + 0.2 * skin[i])
        })
        .collect();
    let mut value = smooth_labels(model, &background, &wanted);
    for (i, v) in value.iter_mut().enumerate() {
        *v *= model.opacity(i);
    }
    // The scale stays small when nothing stands out.
    let high = value.iter().fold(0.0f32, |a, b| a.max(*b)).max(0.5);
    value.iter_mut().for_each(|v| *v = (*v / high).clamp(0.0, 1.0));
    Saliency { value, background, contrast: raw }
}

/// The distances from one region to all regions that are nearer than `limit`.
fn reach(steps: &[Vec<(u32, f32)>], start: usize, limit: f32) -> Vec<(usize, f32)> {
    use std::cmp::Reverse;
    let mut dist = vec![f32::INFINITY; steps.len()];
    let mut heap = std::collections::BinaryHeap::from([Reverse((0u32, start))]);
    dist[start] = 0.0;
    let mut out = Vec::new();
    while let Some(Reverse((d, i))) = heap.pop() {
        let d = f32::from_bits(d);
        if d > dist[i] {
            continue;
        }
        out.push((i, d));
        for (j, c) in &steps[i] {
            let t = d + c;
            if t < limit && t < dist[*j as usize] {
                dist[*j as usize] = t;
                heap.push(Reverse((t.to_bits(), *j as usize)));
            }
        }
    }
    out
}

/// The strength of small details in each region, in units that are comparable with Lab values.
fn region_texture(model: &ImageModel) -> Vec<f32> {
    let sp = model.superpixels();
    let own: Vec<f32> = sp.regions.iter().map(|r| r.cov[0].max(0.0).sqrt()).collect();
    (0..sp.len())
        .map(|i| {
            let (mut sum, mut area) = (own[i] * sp.regions[i].area, sp.regions[i].area);
            for l in &sp.links[i] {
                let a = sp.regions[l.to as usize].area * 0.5;
                sum += own[l.to as usize] * a;
                area += a;
            }
            0.8 * sum / area.max(1.0)
        })
        .collect()
}

/// Regions with sharper details than the image border, 0 to 1. A camera with a wide aperture
/// shows the subject sharp and the background soft.
fn focus_cue(model: &ImageModel, is_border: &[bool]) -> Vec<f32> {
    let sp = model.superpixels();
    let lab = model.coarse_lab();
    let l = img::Plane { w: sp.w, h: sp.h, data: lab.iter().map(|c| c[0]).collect() };
    let fine = l.zip(&l.gauss(1.0), |a, b| (a - b).abs());
    let mut list: Vec<Vec<f32>> = vec![Vec::new(); sp.len()];
    for (l, v) in sp.label.iter().zip(&fine.data) {
        list[*l as usize].push(*v);
    }
    let own: Vec<f32> = list.iter_mut().map(|v| img::quantile(v, 0.9)).collect();
    // The strongest neighbor counts too: the inner part of a sharp object can be flat.
    let sharp: Vec<f32> = (0..sp.len()).map(|i| sp.links[i].iter().map(|l| own[l.to as usize] * 0.7).fold(own[i], f32::max)).collect();
    let mut outer: Vec<f32> = (0..sp.len()).filter(|i| is_border[*i]).map(|i| sharp[i]).collect();
    let soft = img::quantile(&mut outer, 0.7);
    let top = img::quantile(&mut sharp.clone(), 0.98);
    sharp.iter().map(|s| ((s - 1.5 * soft) / (top - 1.5 * soft).max(2.0)).clamp(0.0, 1.0)).collect()
}

/// How similar the color of a region is to skin, 0 to 1. Wood, sand and brick have similar
/// colors, so the cue is weak, and it does not count when a large part of the image has it.
fn skin_cue(model: &ImageModel) -> Vec<f32> {
    let sp = model.superpixels();
    let total = (sp.w * sp.h) as f32;
    let v: Vec<f32> = sp.regions.iter().map(|r| skin(img::lab_to_srgb8(r.color))).collect();
    let part = v.iter().zip(&sp.regions).map(|(v, r)| v * r.area).sum::<f32>() / total.max(1.0);
    let trust = ((part - 0.002) / 0.004).clamp(0.0, 1.0) * ((0.35 - part) / 0.15).clamp(0.0, 1.0);
    v.iter().map(|v| v * trust).collect()
}

/// The similarity of a color to human skin in the CbCr plane, 0 to 1. The limits cover light and
/// dark skin, because the chroma of skin changes less than its lightness.
pub fn skin(c: [u8; 3]) -> f32 {
    let [r, g, b] = c.map(|v| v as f32);
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    let (cb, cr) = (128.0 + 0.564 * (b - y), 128.0 + 0.713 * (r - y));
    if r <= g || r <= b || y < 30.0 {
        return 0.0;
    }
    // An ellipse around the mean chroma of skin. Its long axis follows the red direction.
    let (dx, dy) = (cb - 96.0, cr - 156.0);
    let (u, v) = ((dx * 0.845 - dy * 0.535) / 16.0, (dx * 0.535 + dy * 0.845) / 8.0);
    let d = (u * u + v * v).sqrt();
    (1.6 - d).clamp(0.0, 1.0)
}

/// Joins the background probability and the wanted foreground, and makes similar neighbors equal
/// (least squares, solved with conjugate gradients).
fn smooth_labels(model: &ImageModel, background: &[f32], wanted: &[f32]) -> Vec<f32> {
    let sp = model.superpixels();
    let n = sp.len();
    let link = |i: usize, j: usize| (-0.5 * dist2(sp.regions[i].color, sp.regions[j].color) / (SIGMA_COLOR * SIGMA_COLOR)).exp() + 0.1;
    let rows: Vec<Vec<(usize, f32)>> = (0..n).map(|i| sp.links[i].iter().map(|l| (l.to as usize, link(i, l.to as usize))).collect()).collect();
    let diag: Vec<f32> = (0..n).map(|i| rows[i].iter().map(|r| r.1).sum::<f32>() + 5.0 * background[i] + wanted[i] + 1e-3).collect();
    let apply = |x: &[f32]| -> Vec<f32> { (0..n).map(|i| diag[i] * x[i] - rows[i].iter().map(|(j, w)| w * x[*j]).sum::<f32>()).collect() };
    let inner = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| (*a * *b) as f64).sum::<f64>();
    let mut x = vec![0.0f32; n];
    let mut r = wanted.to_vec();
    let mut z: Vec<f32> = r.iter().zip(&diag).map(|(r, d)| r / d).collect();
    let mut p = z.clone();
    let mut rz = inner(&r, &z);
    let first = rz;
    for _ in 0..400 {
        if rz <= first * 1e-10 || rz <= 0.0 {
            break;
        }
        let q = apply(&p);
        let a = (rz / inner(&p, &q).max(1e-30)) as f32;
        x.iter_mut().zip(&p).for_each(|(x, p)| *x += a * p);
        r.iter_mut().zip(&q).for_each(|(r, q)| *r -= a * q);
        z = r.iter().zip(&diag).map(|(r, d)| r / d).collect();
        let next = inner(&r, &z);
        let b = (next / rz) as f32;
        rz = next;
        p.iter_mut().zip(&z).for_each(|(p, z)| *p = z + b * *p);
    }
    x
}

/// The value that divides a list into two groups with the smallest variance (Otsu 1979).
pub fn otsu(v: &[f32]) -> f32 {
    let mut count = [0.0f64; 256];
    for x in v {
        count[(x.clamp(0.0, 1.0) * 255.0) as usize] += 1.0;
    }
    let all: f64 = count.iter().sum();
    let sum: f64 = count.iter().enumerate().map(|(i, c)| i as f64 * c).sum();
    let (mut n, mut s, mut best) = (0.0, 0.0, (0.0, 128));
    for (i, c) in count.iter().enumerate() {
        n += c;
        s += i as f64 * c;
        if n == 0.0 || n == all {
            continue;
        }
        let d = s / n - (sum - s) / (all - n);
        let between = n * (all - n) * d * d;
        if between > best.0 {
            best = (between, i);
        }
    }
    (best.1 as f32 + 1.0) / 255.0
}

/// A region-level proposal.
struct Draft {
    label: Vec<bool>,
    bias: Vec<f32>,
    score: f32,
}

/// Finds up to `max` different objects that can be the subject, the best first. The list is empty
/// when nothing stands out from the background.
pub fn find(model: &Arc<ImageModel>, max: usize, step: &Step) -> Result<Vec<Candidate>, String> {
    let sal = saliency(model);
    step.set(0.3)?;
    let mut drafts: Vec<Draft> = Vec::new();
    let mut value = sal.value.clone();
    // The factor from the values of this round to the original map.
    let mut scale = 1.0f32;
    // Each round removes the last result from the map, so other objects can come to the front.
    for _ in 0..3 {
        let new = drafts_of(model, &sal, &value, scale);
        let Some(best) = new.iter().max_by(|a, b| a.score.total_cmp(&b.score)) else { break };
        for i in 0..value.len() {
            if best.label[i] {
                value[i] = 0.0;
            }
        }
        // The rest of the map gets a new scale, but noise does not grow to an object.
        let high = value.iter().fold(0.0f32, |a, b| a.max(*b));
        drafts.extend(new);
        if high < 0.25 {
            break;
        }
        value.iter_mut().for_each(|v| *v /= high);
        scale *= high;
        step.set(0.5)?;
    }
    if let Some(d) = central_draft(model) {
        drafts.push(d);
    }
    // A weak contrast makes a result less sure, but the user can still choose it.
    for d in &mut drafts {
        d.score *= 0.5 + 0.5 * evidence(model, &sal, &d.label);
    }
    drafts.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Draft> = Vec::new();
    for d in drafts {
        if d.score > 0.08 && kept.iter().all(|k| overlap(model, &k.label, &d.label) < 0.85) {
            kept.push(d);
        }
        if kept.len() == max.max(1) {
            break;
        }
    }
    step.set(0.6)?;
    let (w, h) = (model.image().w as usize, model.image().h as usize);
    let n = kept.len();
    let mut out = Vec::new();
    for (k, d) in kept.into_iter().enumerate() {
        step.part(0.6, 1.0).of(k, n).set(0.0)?;
        let object = Object::from_labels(model.clone(), d.label, d.bias);
        let mask = object.mask();
        let Some(bounds) = bounds(w, h, |i| mask.data[i] >= 128) else { continue };
        let count = mask.data.iter().filter(|v| **v >= 128).count();
        out.push(Candidate { confidence: d.score, coverage: count as f32 / (w * h) as f32, bounds, object });
    }
    step.set(1.0)?;
    Ok(out)
}

/// Cuts objects from a saliency map with several limits, and from each connected part of it.
fn drafts_of(model: &Arc<ImageModel>, sal: &Saliency, value: &[f32], scale: f32) -> Vec<Draft> {
    let sp = model.superpixels();
    let n = sp.len();
    let limit = otsu(value).clamp(0.15, 0.7);
    let mut starts: Vec<(Vec<bool>, f32)> =
        [limit, limit * 0.6, 0.5 * (1.0 + limit)].iter().map(|t| (value.iter().map(|v| v > t).collect(), *t)).collect();
    let parts = components(model, &starts[0].0);
    let total: f32 = parts.iter().map(|p| p.1).sum();
    if parts.len() > 1 {
        for (part, area) in parts.iter().take(4) {
            if *area > 0.05 * total {
                starts.push((part.clone(), limit));
            }
        }
    }
    let known: Vec<bool> = (0..n).map(|i| model.opacity(i) < 0.03 || (sal.background[i] > 0.97 && value[i] < 0.03)).collect();
    starts
        .into_par_iter()
        .filter(|(s, _)| s.iter().any(|v| *v))
        .map(|(start, t)| {
            // Outside the start regions, only parts next to them can join the object.
            let near = grow(model, &start, 3);
            let bias: Vec<f32> = (0..n)
                .map(|i| {
                    let v = if value[i] > t { (value[i] - t) / (1.0 - t) } else { (value[i] - t) / t };
                    let pull = 8.0 * v - 9.0 * (sal.background[i] - 0.5).max(0.0);
                    if near[i] { pull } else { pull - 12.0 }
                })
                .collect();
            let mut label = start;
            cut_labels(model, &mut label, &bias, &known, 6);
            let score = score(model, sal, value, scale, &label);
            Draft { label, bias, score }
        })
        .collect()
}

/// The object that a rectangle with a small margin around the image finds. It helps when the
/// subject has the same colors as its surroundings. Its score stays below a clear result of the
/// saliency map.
fn central_draft(model: &Arc<ImageModel>) -> Option<Draft> {
    let (w, h) = (model.image().w as f32, model.image().h as f32);
    let (label, bias) = area_labels(model, &Hint::Rect([w * 0.06, h * 0.06, w * 0.94, h * 0.94]))?;
    let sp = model.superpixels();
    let (mut area, mut center) = (0.0f32, [0.0f32; 2]);
    for (r, _) in sp.regions.iter().zip(&label).filter(|(_, l)| **l) {
        area += r.area;
        center[0] += r.center[0] * r.area;
        center[1] += r.center[1] * r.area;
    }
    let part = area / (sp.w * sp.h) as f32;
    if !(0.02..0.7).contains(&part) {
        return None;
    }
    let off = [(center[0] / area - sp.w as f32 * 0.5) / sp.w as f32, (center[1] / area - sp.h as f32 * 0.5) / sp.h as f32];
    let middle = (-(off[0] * off[0] + off[1] * off[1]) / (2.0 * 0.2 * 0.2)).exp();
    let whole = components(model, &label).first().map_or(0.0, |c| c.1 / area);
    let score = 0.4 * border_quality(model, &label) * middle * whole;
    Some(Draft { label, bias, score })
}

/// The start regions and all regions at most `rounds` steps away.
fn grow(model: &ImageModel, start: &[bool], rounds: usize) -> Vec<bool> {
    let sp = model.superpixels();
    let mut out = start.to_vec();
    for _ in 0..rounds {
        let last = out.clone();
        for (i, links) in sp.links.iter().enumerate() {
            out[i] = last[i] || links.iter().any(|l| last[l.to as usize]);
        }
    }
    out
}

/// The connected parts of a set of regions with their areas, the largest first.
fn components(model: &ImageModel, set: &[bool]) -> Vec<(Vec<bool>, f32)> {
    let sp = model.superpixels();
    let mut seen = vec![false; set.len()];
    let mut out: Vec<(Vec<bool>, f32)> = Vec::new();
    for s in 0..set.len() {
        if !set[s] || seen[s] {
            continue;
        }
        let mut part = vec![false; set.len()];
        let mut area = 0.0;
        let mut stack = vec![s];
        seen[s] = true;
        while let Some(i) = stack.pop() {
            part[i] = true;
            area += sp.regions[i].area;
            for l in &sp.links[i] {
                let j = l.to as usize;
                if set[j] && !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
        out.push((part, area));
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

/// Rates an object: contrast of the saliency, visible border, size, position and contact with the
/// image border.
fn score(model: &ImageModel, sal: &Saliency, value: &[f32], scale: f32, label: &[bool]) -> f32 {
    let sp = model.superpixels();
    let total = (sp.w * sp.h) as f32;
    let (mut area, mut inside, mut outside, mut edge, mut all_edge, mut back) = (0.0f32, 0.0, 0.0, 0.0, 0.0, 0.0);
    let mut center = [0.0f32; 2];
    for (i, r) in sp.regions.iter().enumerate() {
        all_edge += r.border;
        if label[i] {
            area += r.area;
            inside += value[i] * r.area;
            edge += r.border;
            back += sal.background[i] * r.area;
            center[0] += r.center[0] * r.area;
            center[1] += r.center[1] * r.area;
        } else {
            outside += value[i] * r.area;
        }
    }
    if area < 1.0 {
        return 0.0;
    }
    let part = area / total;
    let ramp = |a: f32, b: f32, v: f32| {
        let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let size = ramp(0.0008, 0.02, part) * (1.0 - ramp(0.6, 0.97, part));
    let contrast = scale * (inside / area - outside / (total - area).max(1.0)).max(0.0);
    let captured = inside / (inside + outside).max(1e-6);
    let off = [(center[0] / area - sp.w as f32 * 0.5) / sp.w as f32, (center[1] / area - sp.h as f32 * 0.5) / sp.h as f32];
    let middle = (-(off[0] * off[0] + off[1] * off[1]) / (2.0 * 0.32 * 0.32)).exp();
    let contact = (edge / all_edge.max(1.0) / 0.5).min(1.0);
    let quality = border_quality(model, label);
    let clear = 1.0 - (back / area);
    (contrast.powf(0.7)
        * (0.35 + 0.65 * quality)
        * size
        * (0.6 + 0.4 * middle)
        * (1.0 - 0.7 * contact)
        * (0.55 + 0.45 * captured)
        * (0.4 + 0.6 * clear))
        .clamp(0.0, 1.0)
}

/// How clearly the colors of an object differ from the other parts, 0 to 1. In pure noise all
/// regions have a similar difference, so a cut through the noise gets a low value.
fn evidence(model: &ImageModel, sal: &Saliency, label: &[bool]) -> f32 {
    let mut sums = [(0.0f32, 1e-6f32); 2];
    for ((r, c), l) in model.superpixels().regions.iter().zip(&sal.contrast).zip(label) {
        let s = &mut sums[usize::from(*l)];
        s.0 += c * r.area;
        s.1 += r.area;
    }
    let more = (sums[1].0 / sums[1].1 - sums[0].0 / sums[0].1) / model.usual_step();
    // Measured: at most 2.1 for a cut through pure noise, at least 8.7 for the test objects.
    ((more - 1.5) / 2.5).clamp(0.0, 1.0)
}

/// Intersection over union of two sets of regions.
fn overlap(model: &ImageModel, a: &[bool], b: &[bool]) -> f32 {
    let (mut both, mut any) = (0.0f32, 0.0f32);
    for (i, r) in model.superpixels().regions.iter().enumerate() {
        both += if a[i] && b[i] { r.area } else { 0.0 };
        any += if a[i] || b[i] { r.area } else { 0.0 };
    }
    both / any.max(1.0)
}

#[cfg(test)]
mod tests {
    use super::super::progress::Progress;
    use super::super::testimg::{blob, clouds, compose, coverage, iou, object_scene};
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::raster::Surface;

    fn run(s: Surface) -> Vec<Candidate> {
        find(&Arc::new(ImageModel::new(s)), 4, &Progress::default().whole()).unwrap()
    }

    #[test]
    fn the_subject_of_a_simple_scene_is_found_with_high_confidence() {
        for noise in [0.0, 10.0] {
            let (s, truth) = object_scene(480, 320, noise);
            let list = run(s);
            let v = iou(list[0].object.mask(), &truth);
            assert!(v > 0.97, "noise {noise}: {v}");
            assert!(list[0].confidence > 0.7, "{}", list[0].confidence);
            let part = truth.mean();
            assert!((list[0].coverage - part).abs() < 0.02 * part.max(0.1));
        }
    }

    #[test]
    fn two_objects_give_more_than_one_candidate() {
        let (w, h) = (480, 320);
        let a = |x: f32, y: f32| blob(x, y, 150.0, 170.0, 70.0, 6.0, 5.0);
        let b = |x: f32, y: f32| blob(x, y, 370.0, 150.0, 45.0, 0.0, 1.0);
        let alpha = coverage(w, h, |x, y| a(x, y).max(b(x, y)));
        let fg = |x: f32, _: f32| if x < 280.0 { [215.0, 90.0, 60.0] } else { [240.0, 220.0, 90.0] };
        let s = compose(w, h, |x, y| [70.0 + 40.0 * clouds(x, y, 80.0, 3), 110.0, 90.0 + y * 0.1], fg, &alpha, 4.0, 8);
        let list = run(s);
        let truths = [alpha, coverage(w, h, a), coverage(w, h, b)];
        for (k, t) in truths.iter().enumerate() {
            let best = list.iter().map(|c| iou(c.object.mask(), t)).fold(0.0, f32::max);
            assert!(best > 0.95, "target {k}: {best}");
        }
        assert!(list.windows(2).all(|p| p[0].confidence >= p[1].confidence));
    }

    #[test]
    fn an_image_without_a_subject_has_no_sure_candidate() {
        assert!(run(Surface::new(200, 150, Rgba8::new(90, 120, 60, 255))).is_empty());
        let none = coverage(320, 200, |_, _| -9.0);
        let noise = compose(320, 200, |_, _| [120.0; 3], |_, _| [0.0; 3], &none, 25.0, 4);
        let found: Vec<f32> = run(noise).iter().map(|c| c.confidence).collect();
        assert!(found.iter().all(|c| *c < 0.4), "{found:?}");
        for (w, h) in [(1, 1), (2, 40), (3, 3)] {
            assert!(run(Surface::blank(w, h)).is_empty());
        }
    }

    #[test]
    fn transparent_pixels_are_background() {
        let (w, h) = (300, 200);
        let inside = coverage(w, h, |x, y| blob(x, y, 150.0, 100.0, 60.0, 8.0, 3.0));
        let mut s = Surface::blank(w as u32, h as u32);
        for (p, a) in s.data.chunks_exact_mut(4).zip(&inside.data) {
            p.copy_from_slice(&[180, 60, 90, (a * 255.0) as u8]);
        }
        let list = run(s);
        assert!(iou(list[0].object.mask(), &inside) > 0.97, "{}", iou(list[0].object.mask(), &inside));
    }

    #[test]
    fn the_skin_cue_accepts_different_skin_tones_only() {
        for c in [[255, 219, 172], [241, 194, 125], [224, 172, 105], [198, 134, 66], [141, 85, 36], [90, 56, 37], [232, 184, 160]] {
            assert!(skin(c) > 0.25, "{c:?}: {}", skin(c));
        }
        for c in [[40, 90, 200], [60, 160, 60], [128, 128, 128], [255, 0, 0], [255, 255, 0], [250, 250, 250], [10, 6, 5]] {
            assert!(skin(c) < 0.1, "{c:?}: {}", skin(c));
        }
    }

    #[test]
    fn the_number_of_threads_does_not_change_the_result() {
        let (s, _) = object_scene(360, 240, 8.0);
        let masks: Vec<Vec<u8>> = [1, 3]
            .iter()
            .map(|n| {
                let pool = rayon::ThreadPoolBuilder::new().num_threads(*n).build().unwrap();
                pool.install(|| run(s.clone_surface()))[0].object.mask().data.clone()
            })
            .collect();
        assert_eq!(masks[0], masks[1]);
    }

    #[test]
    fn otsu_divides_two_groups() {
        let v: Vec<f32> = (0..100).map(|i| if i < 70 { 0.1 + 0.001 * i as f32 } else { 0.8 }).collect();
        let t = otsu(&v);
        assert!((0.17..0.8).contains(&t), "{t}");
    }
}
