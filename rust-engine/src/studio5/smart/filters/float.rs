//! Smart filters with float pixels, for documents with 16 and 32 bits per channel.
//!
//! A filter with a float version uses it. A command runs in a temporary document with the same
//! depth. Each other filter works with an 8-bit copy, and only the values that it changed get
//! 8 bits. An 8-bit document does not use this file.

use std::sync::Arc;

use rayon::prelude::*;

use super::*;
use crate::rt_core::color::BitDepth;
use crate::studio5::compositor::math::blend_color;
use crate::studio5::deep::DeepBuffer;
use crate::studio5::deep::pixels::{Transfer, from8, linear_to_8, round8};

/// Pixels in one parallel task, times 4 channels.
const PART: usize = 1 << 14;

impl SmartFilter {
    /// The float form of [`SmartFilter::apply`]. The second value is true when the filter
    /// gave only 8 bits.
    fn apply_float(&self, input: &DeepBuffer, stage: &Stage, depth: BitDepth) -> Result<(DeepBuffer, bool), String> {
        let transfer = Transfer::of(depth);
        let code = code(&self.id);
        let (out, coarse) = match &code {
            Some(Code::Registry(spec)) if spec.run_deep().is_some() => {
                let run = spec.run_deep().ok_or("The filter has no float version")?;
                let values = spec.values(&self.values)?;
                let map = match (spec.traits().map)(&values) {
                    MapRequest::None | MapRequest::Selection => None,
                    MapRequest::Transparency => Some(Cow::Owned(transparency(&input.to_surface(transfer)))),
                    MapRequest::Layer(id) if id > 0 && self.image.is_none() => {
                        return Err(format!("There is no pixel layer with the id {id} for {}", self.label));
                    }
                    MapRequest::Layer(_) | MapRequest::LayerMask | MapRequest::AlphaChannel(_) => self.second_image(stage.area),
                };
                let ctx = FilterContext {
                    foreground: self.foreground,
                    background: self.background,
                    seed: self.seed,
                    map: map.as_deref(),
                    hdr: transfer == Transfer::Linear,
                    ..Default::default()
                };
                (run(input, &values, &ctx)?, false)
            }
            Some(Code::Command) => {
                let (_, out) = self.run_on(input.to_surface(transfer), Some((input, depth)), stage)?;
                let out = out.ok_or_else(|| format!("{} gave no pixels", self.label))?;
                let coarse = lost_bits(input, &out, transfer);
                (out, coarse)
            }
            _ => {
                let before = input.to_surface(transfer);
                let after = self.apply(&before, stage)?;
                (follow(input, &before, &after, transfer), true)
            }
        };
        if (out.w, out.h, out.rgba.len()) != (input.w, input.h, input.rgba.len()) {
            return Err(format!("{} changes the size of the image, so it cannot be a smart filter", self.label));
        }
        Ok((clean(out, transfer), coarse))
    }
}

impl FilterStack {
    /// The float form of [`FilterStack::run`]. The warnings name the filters with 8 bits.
    pub fn run_float(&self, base: &DeepBuffer, stage: &Stage, depth: BitDepth, strict: Option<usize>) -> Result<(DeepBuffer, Vec<String>), String> {
        let mut warnings = Vec::new();
        let mut current: Option<DeepBuffer> = None;
        for (i, f) in self.active() {
            let input = current.as_ref().unwrap_or(base);
            match f.apply_float(input, stage, depth) {
                Ok((out, coarse)) => {
                    if coarse {
                        warnings.push(format!("Filter {}: {} works with 8 bits for each channel", i + 1, f.label));
                    }
                    current = Some(blend(input, out, f.blend, f.opacity, Transfer::of(depth) == Transfer::Linear));
                }
                Err(e) if strict == Some(i) => return Err(e),
                Err(e) => warnings.push(format!("Filter {}: {e}", i + 1)),
            }
        }
        let Some(mut out) = current else { return Ok((base.clone(), warnings)) };
        if let Some(m) = self.mask.as_ref().filter(|m| m.enabled) {
            let mask = m.draw(stage.area, stage.quad);
            each(&mut out, base, |i, new, old| match mask.data.get(i) {
                Some(255) => new,
                Some(m) => mix(old, new, *m as f32 / 255.0),
                None => old,
            });
        }
        Ok((out, warnings))
    }
}

/// Calls `f` with the number of the pixel, the pixel of `out` and the pixel of `old`.
fn each(out: &mut DeepBuffer, old: &DeepBuffer, f: impl Fn(usize, [f32; 4], [f32; 4]) -> [f32; 4] + Sync) {
    let data = Arc::make_mut(&mut out.rgba);
    data.par_chunks_mut(PART).zip(old.rgba.par_chunks(PART)).enumerate().for_each(|(part, (out, old))| {
        for (i, (o, b)) in out.chunks_exact_mut(4).zip(old.chunks_exact(4)).enumerate() {
            let c = f(part * PART / 4 + i, [o[0], o[1], o[2], o[3]], [b[0], b[1], b[2], b[3]]);
            o.copy_from_slice(&c);
        }
    });
}

/// Mixes two straight colors. `t` is the part of `b`.
fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let (ka, kb) = (a[3] * (1.0 - t), b[3] * t);
    let alpha = ka + kb;
    if alpha <= 0.0 {
        return [0.0; 4];
    }
    let c = |i: usize| (a[i] * ka + b[i] * kb) / alpha;
    [c(0), c(1), c(2), alpha]
}

/// Blends the result of a filter with the pixels before the filter, as in the 8-bit path.
fn blend(old: &DeepBuffer, mut new: DeepBuffer, mode: BlendMode, opacity: f32, linear: bool) -> DeepBuffer {
    let t = if opacity.is_nan() { 0.0 } else { opacity.clamp(0.0, 100.0) / 100.0 };
    let normal = matches!(mode, BlendMode::Normal | BlendMode::PassThrough);
    if normal && t == 1.0 {
        return new;
    }
    let w = new.w.max(1) as usize;
    each(&mut new, old, |i, after, before| {
        if normal {
            return mix(before, after, t);
        }
        if mode == BlendMode::Dissolve {
            let limit = (t * 255.0).round() as u32;
            let hit = limit == 255 || (coord_hash_u8((i % w) as u32, (i / w) as u32, 7919) as u32) < limit;
            return if hit { after } else { before };
        }
        let rgb = blend_color(mode, [before[0], before[1], before[2]], [after[0], after[1], after[2]], linear);
        let a = before[3];
        let part = |c: usize| rgb[c] * a + after[c] * (1.0 - a);
        mix(before, [part(0), part(1), part(2), after[3]], t)
    });
    new
}

/// Keeps the values in the range of the document.
fn clean(mut b: DeepBuffer, transfer: Transfer) -> DeepBuffer {
    let top = if transfer == Transfer::Linear { f32::MAX } else { 1.0 };
    let limit = |v: f32, top: f32| if v.is_finite() { v.clamp(0.0, top) } else { 0.0 };
    Arc::make_mut(&mut b.rgba).par_chunks_mut(PART).for_each(|part| {
        for p in part.chunks_exact_mut(4) {
            p[..3].iter_mut().for_each(|v| *v = limit(*v, top));
            p[3] = limit(p[3], 1.0);
        }
    });
    b
}

/// Takes the values that a filter changed from its 8-bit result, and all other values from
/// `input`.
fn follow(input: &DeepBuffer, before: &Surface, after: &Surface, transfer: Transfer) -> DeepBuffer {
    let mut out = input.clone();
    if before.data.len() == after.data.len() && after.data.len() == input.rgba.len() {
        let data = Arc::make_mut(&mut out.rgba);
        data.par_chunks_mut(PART).zip(before.data.par_chunks(PART)).zip(after.data.par_chunks(PART)).for_each(|((out, a), b)| {
            for (i, ((o, a), b)) in out.iter_mut().zip(a).zip(b).enumerate() {
                if a != b {
                    *o = if i % 4 == 3 { *b as f32 / 255.0 } else { from8(*b, transfer) };
                }
            }
        });
    }
    out
}

/// True when the input has more than 8 bits, but each color that the filter changed has 8 bits.
fn lost_bits(input: &DeepBuffer, out: &DeepBuffer, transfer: Transfer) -> bool {
    let has_8_bits = |v: f32| {
        let b = if transfer == Transfer::Linear { linear_to_8(v) } else { round8(v) };
        (from8(b, transfer) - v).abs() < 1.0e-6
    };
    let color = |i: usize| i % 4 != 3;
    let fine = |d: &[f32]| d.iter().enumerate().any(|(i, v)| color(i) && !has_8_bits(*v));
    if input.rgba.len() != out.rgba.len() || !input.rgba.par_chunks(PART).any(fine) {
        return false;
    }
    let pairs = || input.rgba.par_chunks(PART).zip(out.rgba.par_chunks(PART));
    // Black and white have no information about the precision.
    let changed = |i: usize, a: f32, b: f32| color(i) && a != b && b > 0.0 && b < 1.0;
    let any = pairs().any(|(a, b)| a.iter().zip(b).enumerate().any(|(i, (a, b))| changed(i, *a, *b)));
    any && pairs().all(|(a, b)| a.iter().zip(b).enumerate().all(|(i, (a, b))| !changed(i, *a, *b) || has_8_bits(*b)))
}
