//! Smart filters: an ordered list of filters with blend options, and one mask for the list.
//!
//! A filter is a command id with its JSON values. The engine looks for the code in this order:
//! 1. the filter registry (`studio5::filters`),
//! 2. the short names of version 4, see [`super::legacy`],
//! 3. for `image.adjustments.*`: a [`PixelAdjustment`] of the `adjust` area,
//! 4. a command that changes the pixels of the active layer. It runs in a temporary document
//!    that contains only the pixels of the smart object.
//!
//! An id without code stays in the list and has no effect. Thus a file from another program or
//! from a newer version keeps its data.

use std::sync::{Arc, LazyLock};

use rayon::prelude::*;
use serde_json::{Value, json};

use super::geom::{Homography, PixelRect, Quad};
use super::legacy::{self, LegacyFilter};
use crate::io_policy::IoPolicy;
use crate::rt_core::color::{BlendMode, Rgba8, blend_rgb, coord_hash_u8};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::{StudioSession, command_catalog};
use crate::studio5::adjust::PixelAdjustment;
use crate::studio5::edit::mix;
use crate::studio5::filters::registry::{FilterContext, FilterSpec, MapRequest, Reach};
use crate::studio5::params::{ParamKind, ParamSpec, Unit};
use crate::studio5::photo::develop;

/// Largest number of filters on one smart object.
pub const MAX_FILTERS: usize = 100;
/// Largest transparent border that a blur gets around the object, in pixels.
const MAX_SPREAD: u32 = 1500;

#[derive(Clone, Debug, PartialEq)]
pub struct SmartFilter {
    /// Command id, for example `filter.blur.gaussianBlur`, or a short name of version 4.
    pub id: String,
    pub label: String,
    /// The parameters of the command as a JSON object.
    pub values: Value,
    pub enabled: bool,
    pub blend: BlendMode,
    /// Percent, 0 to 100.
    pub opacity: f32,
    /// The colors at the time when the user added the filter. Some filters draw with them.
    pub foreground: Rgba8,
    pub background: Rgba8,
    pub seed: u32,
    /// The filter as another file format describes it, for a filter that this engine does not
    /// have. For PSD this is a descriptor.
    pub native: Option<Arc<Vec<u8>>>,
}

impl SmartFilter {
    pub fn new(id: &str, values: Value) -> Self {
        Self {
            id: id.into(),
            label: label(id),
            values: if values.is_object() { values } else { json!({}) },
            enabled: true,
            blend: BlendMode::Normal,
            opacity: 100.0,
            foreground: Rgba8::black(),
            background: Rgba8::white(),
            seed: 1,
            native: None,
        }
    }

    /// True when this engine has the code for the filter.
    pub fn is_known(&self) -> bool {
        code(&self.id).is_some()
    }

    /// Runs the filter without its blend options. The result has the size of the input.
    pub fn apply(&self, input: &Surface, io: &IoPolicy) -> Result<Surface, String> {
        let out = match code(&self.id) {
            None => return Err(format!("There is no smart filter with the id `{}`", self.id)),
            Some(Code::Registry(spec)) => {
                let values = spec.values(&self.values)?;
                let map = match (spec.traits().map)(&values) {
                    // Without a selection, a filter uses the complete image.
                    MapRequest::None | MapRequest::Selection => None,
                    MapRequest::Transparency => Some(transparency(input)),
                    _ => return Err(format!("{} needs a second image from the document. A smart filter does not have one.", self.label)),
                };
                let ctx = FilterContext { foreground: self.foreground, background: self.background, seed: self.seed, map: map.as_ref(), ..Default::default() };
                (spec.run)(input, &values, &ctx)?
            }
            Some(Code::Legacy(f)) => f.run(input, &self.values)?,
            Some(Code::Command) if self.id == CAMERA_RAW => camera_raw(input, &self.values)?,
            Some(Code::Command) => match self.adjustment(io) {
                Some(a) => adjust_pixels(&*a, input),
                None => self.run_command(input, io)?,
            },
        };
        if (out.w, out.h) != (input.w, input.h) || out.data.len() != input.data.len() {
            return Err(format!("{} changes the size of the image, so it cannot be a smart filter", self.label));
        }
        Ok(out)
    }

    /// A document with one layer that has the given pixels.
    fn scratch(&self, pixels: Surface, io: &IoPolicy) -> StudioSession {
        let mut s = StudioSession::new_blank("Smart Filter", 1, 1, Rgba8::transparent());
        (s.doc.w, s.doc.h) = (pixels.w, pixels.h);
        s.doc.layers.truncate(1);
        s.doc.active_layer = 0;
        if let Some(l) = s.doc.layers.first_mut() {
            l.pixels = pixels;
            l.has_pixels = true;
        }
        s.foreground = self.foreground;
        s.background = self.background;
        s.io = io.clone();
        s
    }

    fn run_command(&self, input: &Surface, io: &IoPolicy) -> Result<Surface, String> {
        let mut s = self.scratch(input.clone_surface(), io);
        let result = s.dispatch(&self.id, &self.values)?;
        if let Some(name) = result.get("ui_action") {
            return Err(format!("{} opens a dialog ({name}), so it cannot be a smart filter", self.label));
        }
        match s.doc.layers.as_mut_slice() {
            [l] if l.has_pixels && s.doc.w == input.w && s.doc.h == input.h && l.offset_x == 0 && l.offset_y == 0 => {
                Ok(std::mem::replace(&mut l.pixels, Surface::blank(1, 1)))
            }
            _ => Err(format!("{} changes more than the pixels of one layer, so it cannot be a smart filter", self.label)),
        }
    }

    /// The adjustment of an adjustment layer with the same name and the same values. It works
    /// in floating point and in parallel. A small test image proves that both commands read
    /// the values in the same way.
    fn adjustment(&self, io: &IoPolicy) -> Option<Arc<dyn PixelAdjustment>> {
        let name = self.id.strip_prefix("image.adjustments.")?;
        let mut s = self.scratch(Surface::blank(1, 1), io);
        s.dispatch(&format!("layer.newAdjustmentLayer.{name}"), &self.values).ok()?;
        let layer = s.doc.layers.get(s.active_layer_idx())?.id;
        let adjustment = s.v5.adjust.adjustment_for(layer)?;
        let colors = color_grid();
        let expected = self.run_command(&colors, io).ok()?;
        let got = adjust_pixels(&*adjustment, &colors);
        let same = expected.data.len() == got.data.len() && expected.data.iter().zip(&got.data).all(|(a, b)| a.abs_diff(*b) <= 1);
        same.then_some(adjustment)
    }

    /// The distance that the filter moves color over the edge of the object, in pixels.
    fn spread(&self) -> u32 {
        let Some(Code::Registry(spec)) = code(&self.id) else { return 0 };
        let traits = spec.traits();
        if traits.spreads
            && let Ok(values) = spec.values(&self.values)
            && let Reach::Pixels(n) = (traits.reach)(&values)
        {
            return n.min(MAX_SPREAD);
        }
        let factor = if spec.category.to_ascii_lowercase().contains("blur") {
            3.0
        } else if spec.id.ends_with(".maximum") {
            1.0
        } else {
            return 0;
        };
        let length: f64 = spec
            .params
            .iter()
            .filter(|p| p.unit == Unit::Pixels)
            .map(|p| {
                let default = match p.kind {
                    ParamKind::Int { default, .. } => default as f64,
                    ParamKind::Float { default, .. } => default as f64,
                    _ => 0.0,
                };
                self.values.get(p.key).and_then(Value::as_f64).unwrap_or(default).abs()
            })
            .sum();
        // The conversion of a float to an integer saturates.
        ((length * factor).ceil() as u32).saturating_add(1).min(MAX_SPREAD)
    }
}

/// The code of a filter.
#[derive(Clone, Copy)]
enum Code {
    Registry(&'static FilterSpec),
    Legacy(&'static LegacyFilter),
    Command,
}

#[cfg(test)]
use super::test_filters::find as test_filter;

#[cfg(not(test))]
fn test_filter(_id: &str) -> Option<&'static FilterSpec> {
    None
}

fn code(id: &str) -> Option<Code> {
    if let Some(spec) = test_filter(id).or_else(|| crate::studio5::filters::find(id)) {
        return Some(Code::Registry(spec));
    }
    if let Some(f) = legacy::find(id) {
        return Some(Code::Legacy(f));
    }
    (is_pixel_command(id) && command_catalog().iter().any(|c| c.id == id)).then_some(Code::Command)
}

/// The transparency as a gray image.
fn transparency(s: &Surface) -> Surface {
    let mut out = s.clone_surface();
    for p in out.data.chunks_exact_mut(4) {
        let a = p[3];
        p.copy_from_slice(&[a, a, a, 255]);
    }
    out
}

const CAMERA_RAW: &str = "filter.cameraRaw";

/// The lens profiles belong to the session, so a smart filter cannot find them.
fn camera_raw(input: &Surface, settings: &Value) -> Result<Surface, String> {
    if settings.get("lensProfile").and_then(Value::as_str).is_some_and(|name| !name.is_empty()) {
        return Err("Camera Raw as a smart filter cannot use a lens profile".into());
    }
    develop::apply_json(input, settings)
}

fn is_pixel_command(id: &str) -> bool {
    // `filter.last` stands for another filter.
    (id.starts_with("filter.") && id != "filter.last") || id.starts_with("image.adjustments.") || id == "image.autoTone"
}

pub fn label(id: &str) -> String {
    let text = match code(id) {
        Some(Code::Registry(s)) => s.label,
        Some(Code::Legacy(f)) => f.label,
        Some(Code::Command) => command_catalog().iter().find(|c| c.id == id).map_or(id, |c| c.label),
        None => id,
    };
    text.trim_end_matches('…').into()
}

/// The parameter descriptions of a filter. The UI builds the filter dialog from them.
pub fn params_of(id: &str) -> &'static [ParamSpec] {
    match code(id) {
        Some(Code::Registry(s)) => s.params,
        Some(Code::Legacy(_)) => legacy::PARAMS,
        Some(Code::Command) => crate::studio5::params(id),
        None => &[],
    }
}

/// All ids that a smart filter can use, with the result of a test run on a small image.
pub fn available() -> &'static [Value] {
    static LIST: LazyLock<Vec<Value>> = LazyLock::new(|| {
        let registry = crate::studio5::filters::all().map(|f| (f.id, f.category));
        let commands = command_catalog()
            .iter()
            .filter(|c| is_pixel_command(c.id) && crate::studio5::filters::find(c.id).is_none())
            .map(|c| (c.id, if c.id.starts_with("image.") { "Adjustments" } else { "Filter" }));
        let old = legacy::FILTERS.iter().map(|f| (f.id, "Version 4"));
        let io = IoPolicy::unrestricted();
        registry
            .chain(commands)
            .chain(old)
            .filter_map(|(id, category)| {
                let f = SmartFilter::new(id, json!({}));
                let params: Value = params_of(id).iter().map(|p| (p.key.to_string(), p.json_schema())).collect();
                let mut v = json!({"id": id, "label": f.label, "category": category, "params": params});
                match f.apply(&color_grid(), &io) {
                    Ok(_) => {}
                    Err(e) if e.contains("cannot be a smart filter") => return None,
                    // The filter needs a value that has no default.
                    Err(e) => v["needs"] = json!(e),
                }
                Some(v)
            })
            .collect()
    });
    &LIST
}

/// 27 x 27 pixels with 9 x 9 x 9 colors.
fn color_grid() -> Surface {
    let mut s = Surface::blank(27, 27);
    for (i, px) in s.data.chunks_exact_mut(4).enumerate() {
        let level = |n: usize| ((n % 9) * 255 / 8) as u8;
        px.copy_from_slice(&[level(i), level(i / 9), level(i / 81), 255]);
    }
    s
}

/// Runs an adjustment for each pixel. The alpha values stay.
pub fn adjust_pixels(a: &dyn PixelAdjustment, s: &Surface) -> Surface {
    let mut out = s.clone_surface();
    out.data.par_chunks_mut(1 << 14).for_each(|part| {
        for px in part.chunks_exact_mut(4) {
            if px[3] == 0 {
                continue;
            }
            let c = a.apply([px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0]);
            for (p, v) in px.iter_mut().zip(c) {
                // NaN becomes 0.
                *p = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }
    });
    out
}

/// The mask for all filters of a smart object. White shows the filters, and black shows the
/// object without filters.
#[derive(Clone, Debug)]
pub struct FilterMask {
    pub mask: Arc<Mask8>,
    /// Position of the mask in the document at the time of its creation.
    pub x: i32,
    pub y: i32,
    /// The corner points of the object at the time of the creation of the mask. A linked mask
    /// follows the object from these points.
    pub quad: Quad,
    pub linked: bool,
    pub enabled: bool,
    /// The value for the area outside the mask.
    pub outside: u8,
}

impl FilterMask {
    pub fn new(mask: Mask8, x: i32, y: i32, quad: Quad) -> Self {
        Self { mask: Arc::new(mask), x, y, quad, linked: true, enabled: true, outside: 255 }
    }

    /// The map from document coordinates to mask coordinates for an object at `now`.
    fn map(&self, now: &Quad) -> Homography {
        let shift = Homography::affine(1.0, 0.0, -self.x as f64, 0.0, 1.0, -self.y as f64);
        if !self.linked || *now == self.quad {
            return shift;
        }
        let back = Homography::from_rect(1.0, 1.0, now).and_then(|m| m.inverse());
        let then = Homography::from_rect(1.0, 1.0, &self.quad);
        match (back, then) {
            (Some(b), Some(t)) => b.then(&t).then(&shift),
            _ => shift,
        }
    }

    /// The mask values for a rectangle of the document, for an object at `now`.
    pub fn draw(&self, area: PixelRect, now: &Quad) -> Mask8 {
        let mut out = Mask8::new(area.w.max(1), area.h.max(1), self.outside);
        let map = self.map(now);
        let (mw, mh) = (self.mask.w as i64, self.mask.h as i64);
        let get = |x: i64, y: i64| {
            if x < 0 || y < 0 || x >= mw || y >= mh { self.outside } else { self.mask.data[(y * mw + x) as usize] }
        };
        let row_len = out.w as usize;
        if let Some((dx, dy)) = whole_shift(&map, area) {
            out.data.par_chunks_mut(row_len).enumerate().for_each(|(y, row)| {
                for (x, v) in row.iter_mut().enumerate() {
                    *v = get(area.x as i64 + x as i64 + dx, area.y as i64 + y as i64 + dy);
                }
            });
            return out;
        }
        out.data.par_chunks_mut(row_len).enumerate().for_each(|(y, row)| {
            for (x, v) in row.iter_mut().enumerate() {
                let (px, py) = (area.x as f64 + x as f64, area.y as f64 + y as f64);
                // More samples where the mask gets smaller.
                let n = map.jacobian(px + 0.5, py + 0.5).map_or(1.0, |j| j[0].hypot(j[2]).max(j[1].hypot(j[3])));
                let n = (n.ceil() as usize).clamp(1, 16);
                let mut sum = 0.0;
                for i in 0..n * n {
                    let (sx, sy) = ((i % n) as f64 + 0.5, (i / n) as f64 + 0.5);
                    sum += match map.apply(px + sx / n as f64, py + sy / n as f64) {
                        Some([u, w]) => bilinear(&get, u - 0.5, w - 0.5),
                        None => self.outside as f64,
                    };
                }
                *v = (sum / (n * n) as f64 + 0.5) as u8;
            }
        });
        out
    }
}

/// The offset of a map that only moves by whole pixels.
fn whole_shift(m: &Homography, area: PixelRect) -> Option<(i64, i64)> {
    let far = (area.x as f64).abs().max((area.y as f64).abs()) + area.w.max(area.h) as f64 + 1.0;
    let near = |v: f64, t: f64| (v - t).abs() * far < 1.0e-3;
    let v = &m.0;
    let w = v[8];
    let flat = near(v[0] / w, 1.0) && near(v[1] / w, 0.0) && near(v[3] / w, 0.0) && near(v[4] / w, 1.0);
    let affine = (v[6] / w).abs() * far * far < 1.0e-3 && (v[7] / w).abs() * far * far < 1.0e-3;
    let (dx, dy) = (v[2] / w, v[5] / w);
    let whole = (dx - dx.round()).abs() < 1.0e-3 && (dy - dy.round()).abs() < 1.0e-3;
    (flat && affine && whole && dx.abs() < 1.0e9 && dy.abs() < 1.0e9).then_some((dx.round() as i64, dy.round() as i64))
}

fn bilinear(get: &impl Fn(i64, i64) -> u8, x: f64, y: f64) -> f64 {
    if x.abs() > 1.0e9 || y.abs() > 1.0e9 {
        return get(-1, -1) as f64;
    }
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (x0, y0) = (x0 as i64, y0 as i64);
    let row = |y: i64| get(x0, y) as f64 * (1.0 - fx) + get(x0 + 1, y) as f64 * fx;
    row(y0) * (1.0 - fy) + row(y0 + 1) * fy
}

/// The filters of one smart object. The first filter of the list runs first.
#[derive(Clone, Debug)]
pub struct FilterStack {
    pub filters: Vec<SmartFilter>,
    /// False switches all filters off.
    pub enabled: bool,
    pub mask: Option<FilterMask>,
}

impl Default for FilterStack {
    fn default() -> Self {
        Self { filters: Vec::new(), enabled: true, mask: None }
    }
}

/// The place of the pixels that a stack works on.
pub struct Stage<'a> {
    /// The document rectangle of the pixels.
    pub area: PixelRect,
    /// The corner points of the object.
    pub quad: &'a Quad,
    pub io: &'a IoPolicy,
}

impl FilterStack {
    /// The filters that change the pixels, with their index.
    pub fn active(&self) -> impl Iterator<Item = (usize, &SmartFilter)> {
        let on = self.enabled;
        self.filters.iter().enumerate().filter(move |(_, f)| on && f.enabled && f.opacity > 0.0)
    }

    pub fn has_active(&self) -> bool {
        self.active().next().is_some()
    }

    /// The transparent border that the active filters need around the object, in pixels.
    pub fn spread(&self) -> u32 {
        self.active().map(|(_, f)| f.spread()).fold(0, u32::saturating_add).min(MAX_SPREAD)
    }

    /// Runs the active filters on `base`. A filter that fails has no effect and gives a
    /// warning. For the filter with the index `strict`, a failure is an error.
    pub fn run(&self, base: &Surface, stage: &Stage, strict: Option<usize>) -> Result<(Surface, Vec<String>), String> {
        let mut warnings = Vec::new();
        let mut current: Option<Surface> = None;
        for (i, f) in self.active() {
            let input = current.as_ref().unwrap_or(base);
            match f.apply(input, stage.io) {
                Ok(out) => current = Some(blend(input, out, f.blend, f.opacity)),
                Err(e) if strict == Some(i) => return Err(e),
                Err(e) => warnings.push(format!("Filter {}: {e}", i + 1)),
            }
        }
        let Some(mut out) = current else { return Ok((base.clone_surface(), warnings)) };
        if let Some(m) = self.mask.as_ref().filter(|m| m.enabled) {
            let mask = m.draw(stage.area, stage.quad);
            let row = out.w as usize;
            out.data.par_chunks_mut(row * 4).zip(base.data.par_chunks(row * 4)).zip(mask.data.par_chunks(row)).for_each(|((o, b), m)| {
                for ((o, b), m) in o.chunks_exact_mut(4).zip(b.chunks_exact(4)).zip(m) {
                    if *m < 255 {
                        let c = mix(read(b), read(o), *m);
                        write(o, c);
                    }
                }
            });
        }
        Ok((out, warnings))
    }
}

#[inline]
fn read(p: &[u8]) -> Rgba8 {
    Rgba8::new(p[0], p[1], p[2], p[3])
}

#[inline]
fn write(p: &mut [u8], c: Rgba8) {
    p.copy_from_slice(&[c.r, c.g, c.b, c.a]);
}

/// Blends the result of a filter with the pixels before the filter.
///
/// A filter replaces the pixels, so its alpha replaces the old alpha. The blend mode acts
/// where the old pixels are visible.
fn blend(old: &Surface, mut new: Surface, mode: BlendMode, opacity: f32) -> Surface {
    // NaN becomes 0.
    let t = (opacity.clamp(0.0, 100.0) * 2.55).round() as u8;
    let normal = matches!(mode, BlendMode::Normal | BlendMode::PassThrough);
    if normal && t == 255 {
        return new;
    }
    let row = new.w as usize * 4;
    new.data.par_chunks_mut(row).zip(old.data.par_chunks(row)).enumerate().for_each(|(y, (new, old))| {
        for (x, (n, o)) in new.chunks_exact_mut(4).zip(old.chunks_exact(4)).enumerate() {
            let (before, after) = (read(o), read(n));
            let c = if normal {
                mix(before, after, t)
            } else if mode == BlendMode::Dissolve {
                // The same pattern as a layer with this blend mode.
                if (coord_hash_u8(x as u32, y as u32, 7919) as u32) < t as u32 || t == 255 { after } else { before }
            } else {
                let (r, g, b) = blend_rgb(mode, before, after);
                let a = before.a as u32;
                let part = |blended: u8, plain: u8| ((blended as u32 * a + plain as u32 * (255 - a) + 127) / 255) as u8;
                mix(before, Rgba8::new(part(r, after.r), part(g, after.g), part(b, after.b), after.a), t)
            };
            write(n, c);
        }
    });
    new
}

#[cfg(test)]
mod tests {
    use super::super::geom::{rect_quad, translate_quad};
    use super::*;

    fn stage(w: u32, h: u32, quad: &Quad) -> Stage<'_> {
        static IO: LazyLock<IoPolicy> = LazyLock::new(IoPolicy::unrestricted);
        Stage { area: PixelRect::new(0, 0, w, h), quad, io: &IO }
    }

    fn gradient(w: u32, h: u32) -> Surface {
        let mut s = Surface::blank(w, h);
        for y in 0..h {
            for x in 0..w {
                s.set_pixel(x, y, Rgba8::new((x * 7) as u8, (y * 5) as u8, (x + y) as u8, 255));
            }
        }
        s
    }

    fn stack(filters: Vec<SmartFilter>) -> FilterStack {
        FilterStack { filters, ..FilterStack::default() }
    }

    fn run(st: &FilterStack, s: &Surface) -> (Surface, Vec<String>) {
        st.run(s, &stage(s.w, s.h, &rect_quad(0.0, 0.0, s.w as f64, s.h as f64)), None).unwrap()
    }

    #[test]
    fn the_order_of_the_filters_changes_the_result() {
        // Multiply by 2, then add 40, is not the same as add 40, then multiply by 2.
        let src = Surface::new(4, 3, Rgba8::new(10, 20, 30, 255));
        let double = SmartFilter::new("test.scale", json!({"factor": 2.0}));
        let add = SmartFilter::new("test.add", json!({"amount": 40}));
        let (a, _) = run(&stack(vec![double.clone(), add.clone()]), &src);
        let (b, _) = run(&stack(vec![add, double]), &src);
        assert_eq!(a.get_pixel(3, 2), Rgba8::new(60, 80, 100, 255));
        assert_eq!(b.get_pixel(3, 2), Rgba8::new(100, 120, 140, 255));
    }

    #[test]
    fn blend_mode_and_opacity_act_on_the_result_of_one_filter() {
        let src = Surface::new(8, 8, Rgba8::new(100, 200, 40, 255));
        let mut f = SmartFilter::new("test.add", json!({"amount": 50}));
        f.opacity = 50.0;
        assert_eq!(run(&stack(vec![f.clone()]), &src).0.get_pixel(1, 1), Rgba8::new(125, 225, 65, 255));
        f.opacity = 100.0;
        f.blend = BlendMode::Multiply;
        // 150 * 100 / 255, 250 * 200 / 255, 90 * 40 / 255
        let got = run(&stack(vec![f.clone()]), &src).0.get_pixel(1, 1);
        for (a, b) in [(got.r, 59u8), (got.g, 196), (got.b, 14)] {
            assert!(a.abs_diff(b) <= 1, "{got:?}");
        }
        f.opacity = 0.0;
        assert_eq!(run(&stack(vec![f.clone()]), &src).0.data, src.data);
        f.blend = BlendMode::Dissolve;
        f.opacity = 50.0;
        let big = Surface::new(64, 64, Rgba8::new(100, 200, 40, 255));
        let out = run(&stack(vec![f]), &big).0;
        let changed = out.data.chunks_exact(4).filter(|p| p[0] == 150).count();
        assert!(out.data.chunks_exact(4).all(|p| p[0] == 150 || p[0] == 100));
        assert!((1800..2300).contains(&changed), "{changed} of 4096");
    }

    #[test]
    fn a_blend_mode_has_no_effect_where_the_object_was_transparent() {
        let mut src = Surface::blank(2, 1);
        src.set_pixel(0, 0, Rgba8::new(0, 0, 0, 255));
        let mut f = SmartFilter::new("test.fill", json!({"color": "#406080"}));
        f.blend = BlendMode::Multiply;
        let out = run(&stack(vec![f]), &src).0;
        assert_eq!(out.get_pixel(0, 0), Rgba8::new(0, 0, 0, 255));
        assert_eq!(out.get_pixel(1, 0), Rgba8::new(0x40, 0x60, 0x80, 255));
    }

    #[test]
    fn switched_off_filters_do_nothing() {
        let src = gradient(9, 9);
        let mut st = stack(vec![SmartFilter::new("invert", json!({})), SmartFilter::new("test.add", json!({"amount": 9}))]);
        assert!(st.has_active());
        st.filters[0].enabled = false;
        assert_eq!(run(&st, &src).0.get_pixel(1, 1).r, 16);
        st.enabled = false;
        assert!(!st.has_active());
        assert_eq!(run(&st, &src).0.data, src.data);
    }

    #[test]
    fn a_filter_that_fails_or_is_unknown_gives_a_warning_and_keeps_the_pixels() {
        let src = gradient(5, 4);
        let fail = SmartFilter::new("test.fail", json!({}));
        let other = SmartFilter::new("other.program", json!({"x": 1}));
        let resize = SmartFilter::new("test.resize", json!({}));
        let dialog = SmartFilter::new("filter.shaderPluginLab", json!({}));
        assert!(!other.is_known() && fail.is_known());
        let st = stack(vec![fail, other, resize, dialog, SmartFilter::new("test.add", json!({"amount": 1}))]);
        let quad = rect_quad(0.0, 0.0, 5.0, 4.0);
        let (out, warnings) = run(&st, &src);
        assert_eq!(out.get_pixel(1, 0).r, 8);
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        assert!(warnings[1].contains("other.program") && warnings[2].contains("size"));
        for i in 0..4 {
            assert!(st.run(&src, &stage(5, 4, &quad), Some(i)).is_err(), "{i}");
        }
        assert!(st.run(&src, &stage(5, 4, &quad), Some(4)).is_ok());
    }

    #[test]
    fn a_catalog_command_works_as_a_smart_filter() {
        let src = gradient(16, 12);
        let invert = SmartFilter::new("image.adjustments.invert", json!({}));
        assert_eq!(invert.label, "Invert");
        let out = run(&stack(vec![invert]), &src).0;
        for (a, b) in src.data.chunks_exact(4).zip(out.data.chunks_exact(4)) {
            assert_eq!([255 - a[0], 255 - a[1], 255 - a[2], a[3]], b);
        }
        // Commands that do something else are not filters.
        assert!(!SmartFilter::new("file.save", json!({})).is_known());
        assert!(!SmartFilter::new("filter.noSuchFilter", json!({})).is_known());
    }

    #[test]
    fn a_pixel_adjustment_keeps_the_alpha_and_accepts_any_number() {
        struct Warm;
        impl PixelAdjustment for Warm {
            fn apply(&self, c: [f32; 3]) -> [f32; 3] {
                [c[0] * 2.0, f32::NAN, c[2] - 1.0]
            }
        }
        let mut src = Surface::new(3, 1, Rgba8::new(60, 60, 60, 77));
        src.set_pixel(2, 0, Rgba8::new(9, 9, 9, 0));
        let out = adjust_pixels(&Warm, &src);
        assert_eq!(out.get_pixel(0, 0), Rgba8::new(120, 0, 0, 77));
        assert_eq!(out.get_pixel(2, 0), Rgba8::new(9, 9, 9, 0));
    }

    #[test]
    fn the_mask_limits_all_filters_together() {
        let src = Surface::new(4, 1, Rgba8::new(100, 100, 100, 255));
        let mut mask = Mask8::new(4, 1, 0);
        mask.set(1, 0, 128);
        mask.set(2, 0, 255);
        let quad = rect_quad(0.0, 0.0, 4.0, 1.0);
        let mut st = stack(vec![SmartFilter::new("test.add", json!({"amount": 50})), SmartFilter::new("test.add", json!({"amount": 50}))]);
        st.mask = Some(FilterMask::new(mask, 0, 0, quad));
        let out = run(&st, &src).0;
        assert_eq!([0, 1, 2, 3].map(|x| out.get_pixel(x, 0).r), [100, 150, 200, 100]);
        if let Some(m) = &mut st.mask {
            m.enabled = false;
        }
        assert_eq!(run(&st, &src).0.get_pixel(0, 0).r, 200);
    }

    #[test]
    fn a_linked_mask_follows_the_object() {
        let mut mask = Mask8::new(20, 20, 0);
        for y in 5..15 {
            for x in 10..20 {
                mask.set(x, y, 255);
            }
        }
        let then = rect_quad(0.0, 0.0, 20.0, 20.0);
        let mut m = FilterMask::new(mask, 0, 0, then);
        m.outside = 0;
        let area = PixelRect::new(0, 0, 60, 60);
        // A move by whole pixels copies the values.
        let moved = m.draw(area, &translate_quad(&then, 7.0, 30.0));
        assert_eq!((moved.get(16, 35), moved.get(17, 35), moved.get(26, 44), moved.get(26, 45)), (0, 255, 255, 0));
        // At 200 % the white part is 20 pixels wide.
        let large = m.draw(area, &rect_quad(0.0, 0.0, 40.0, 40.0));
        assert_eq!((large.get(17, 20), large.get(22, 20), large.get(37, 28), large.get(37, 32)), (0, 255, 255, 0));
        // At 50 % each value is the mean of 4 values.
        let small = m.draw(area, &rect_quad(0.0, 0.0, 10.0, 10.0));
        assert_eq!((small.get(3, 5), small.get(6, 5)), (0, 255));
        m.linked = false;
        assert_eq!(m.draw(area, &rect_quad(9.0, 9.0, 40.0, 40.0)).get(10, 5), 255);
    }

    #[test]
    fn only_a_blur_of_the_registry_gets_a_border() {
        let blur = SmartFilter::new("test.blur", json!({"radius": 4.0}));
        assert_eq!(blur.spread(), 13);
        assert_eq!(SmartFilter::new("test.blur", json!({"radius": 1.0e300})).spread(), MAX_SPREAD);
        assert_eq!(SmartFilter::new("gaussianBlur", json!({"param": 4})).spread(), 0);
        let mut st = stack(vec![blur.clone(), SmartFilter::new("test.add", json!({})), blur]);
        assert_eq!(st.spread(), 26);
        st.filters[0].enabled = false;
        assert_eq!(st.spread(), 13);
    }

    #[test]
    fn the_list_of_ids_has_filters_and_adjustments_but_no_dialogs() {
        let ids: Vec<&str> = available().iter().filter_map(|v| v["id"].as_str()).collect();
        for id in ["filter.blur.gaussianBlur", "image.adjustments.invert", "image.autoTone", "gaussianBlur"] {
            assert!(ids.contains(&id), "{id}");
        }
        for id in ids {
            assert!(SmartFilter::new(id, json!({})).is_known());
            assert_ne!(id, "filter.shaderPluginLab");
        }
    }
}
