//! The commands of the menu Image > Adjustments. They change the pixels of the active layer.

use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{Value, json};

use super::auto::{self, AutoMode, AutoOptions, Histogram};
use super::curve::{Curve, Interpolation};
use super::layers::{auto_weights, read_model};
use super::local::{self, FloatImage, HdrMethod, ShadowsHighlights, Wheel};
use super::model::{Adjustment, Curves};
use super::prepare::prepare;
use super::tone::{luma, max3, min3, to_byte, transfer, unit3};
use super::{PixelAdjustment, fields};
use crate::rt_core::color::{BitDepth, Rgba8, lerp_u8};
use crate::rt_core::doc::Document;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::deep::{self, DeepBuffer};
use crate::studio5::edit::edit_active;
use crate::studio5::params::{ParamKind, ParamSpec, Params, Unit};

/// Gray with the HSL lightness of the color.
struct Desaturate;

impl PixelAdjustment for Desaturate {
    fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        [(max3(c) + min3(c)) * 0.5; 3].map(|v| if v.is_finite() { v } else { 0.0 })
    }
}

/// One curve for the three channels that gives each tone the same number of pixels.
struct Equalize([f32; 257]);

impl Equalize {
    fn new(h: &Histogram) -> Self {
        let mut sum = [0u64; 256];
        let mut n = 0;
        for (v, s) in sum.iter_mut().enumerate() {
            n += h.counts[1][v] + h.counts[2][v] + h.counts[3][v];
            *s = n;
        }
        let first = sum.iter().copied().find(|s| *s > 0).unwrap_or(0);
        let range = (n - first) as f64;
        // An image with one tone does not change.
        Self(std::array::from_fn(|i| match sum.get(i).or(sum.last()) {
            Some(s) if range > 0.0 => (s.saturating_sub(first) as f64 / range) as f32,
            _ => i as f32 / 255.0,
        }))
    }
}

impl PixelAdjustment for Equalize {
    fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        c.map(|v| {
            let p = if v > 0.0 { v.min(1.0) * 255.0 } else { 0.0 };
            let i = p as usize;
            self.0[i] + (self.0[i + 1] - self.0[i]) * (p - i as f32)
        })
    }
}

// --- Edits of the active layer --------------------------------------------------------------

/// The high-precision pixels of the active layer in a document with more than 8 bits.
struct Deep {
    index: usize,
    id: u32,
    buffer: DeepBuffer,
    /// Documents with floating point channels store linear light.
    linear: bool,
}

fn deep_pixels(session: &StudioSession) -> Option<Deep> {
    let index = session.active_layer_idx();
    let l = session.doc.layers.get(index)?;
    // An earlier command of the same action can change only the 8-bit pixels. `resolve` brings
    // this change into the high-precision pixels.
    let buffer = deep::resolve(session, l.id)?;
    let fits = buffer.w == l.pixels.w && buffer.h == l.pixels.h && buffer.rgba.len() == l.pixels.data.len();
    fits.then(|| Deep { index, id: l.id, buffer, linear: matches!(session.bit_depth, BitDepth::F16 | BitDepth::F32) })
}

impl Deep {
    /// The 8-bit copy of high-precision pixels.
    fn bytes(&self, rgba: &[f32]) -> Surface {
        let mut s = Surface::blank(self.buffer.w, self.buffer.h);
        let t = transfer();
        s.data.par_chunks_exact_mut(4).zip(rgba.par_chunks_exact(4)).for_each(|(o, p)| {
            let c = [p[0], p[1], p[2]];
            [o[0], o[1], o[2]] = if self.linear { t.encode3(c) } else { c }.map(to_byte);
            o[3] = to_byte(p[3]);
        });
        s
    }

    /// Stores new pixels and their 8-bit copy. A selection mixes them with the old pixels in full
    /// precision.
    fn store(self, session: &mut StudioSession, mut new: Vec<f32>, selection: bool) -> Result<(), String> {
        let doc = &session.doc;
        if selection
            && doc.has_selection
            && let Some(l) = doc.layers.get(self.index)
        {
            let (ox, oy) = (l.offset_x, l.offset_y);
            let w = self.buffer.w as usize;
            let old = &self.buffer.rgba;
            new.par_chunks_exact_mut(4).enumerate().for_each(|(i, p)| {
                let m = selected(doc, (i % w) as i32 + ox, (i / w) as i32 + oy) as f32 / 255.0;
                if m < 1.0 {
                    p.iter_mut().zip(&old[i * 4..i * 4 + 4]).for_each(|(n, o)| *n = o + (*n - o) * m);
                }
            });
        }
        // The 8-bit copy must agree with the new values. If not, the deep area takes the
        // difference as a later change of the 8-bit pixels.
        deep::store(session, self.id, DeepBuffer { rgba: Arc::new(new), ..self.buffer })
    }
}

/// The selection at a document position, from 0 to 255.
fn selected(doc: &Document, x: i32, y: i32) -> u8 {
    if !doc.has_selection {
        return 255;
    }
    let inside = x >= 0 && y >= 0 && (x as u32) < doc.w && (y as u32) < doc.h;
    if inside { doc.selection.get(x as u32, y as u32) } else { 0 }
}

/// Changes the pixels of the active layer with an adjustment for single pixels. Returns the
/// number of changed pixels. Without `selection`, the change covers the complete layer.
fn adjust_pixels(session: &mut StudioSession, label: &str, a: &dyn PixelAdjustment, selection: bool) -> Result<u64, String> {
    let old = active_pixels(session);
    let deep = deep_pixels(session);
    let (ox, oy) = session.doc.layers.get(session.active_layer_idx()).map_or((0, 0), |l| (l.offset_x, l.offset_y));
    let mut result = None;
    let mut complete = None;
    edit_active(session, label, |s| {
        let width = (s.w as usize * 4).max(4);
        let out = match &deep {
            Some(d) => {
                let mut rgba = d.buffer.rgba.to_vec();
                rgba.par_chunks_mut(width).for_each(|row| {
                    visible(
                        row,
                        |p| p[3] > 0.0,
                        |_, span| {
                            if d.linear {
                                return a.apply_row_linear(span);
                            }
                            a.apply_row(span);
                            span.chunks_exact_mut(4).for_each(|p| p[..3].iter_mut().for_each(|v| *v = v.clamp(0.0, 1.0)));
                        },
                    );
                });
                let out = d.bytes(&rgba);
                result = Some(rgba);
                out
            }
            None => {
                let mut out = s.clone_surface();
                out.data.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
                    visible(
                        row,
                        |p| p[3] > 0,
                        |x, span| {
                            a.apply_row_u8(span, (ox + x as i32) as u32, (oy + y as i32) as u32);
                        },
                    );
                });
                out
            }
        };
        if !selection {
            complete = Some(out.clone_surface());
        }
        Ok(out)
    })?;
    finish(session, deep, result, complete, selection)?;
    Ok(changed_pixels(session, &old))
}

/// Changes the pixels of the active layer with a function that reads the complete image. The
/// function gets encoded values.
fn adjust_image(session: &mut StudioSession, label: &str, f: impl FnOnce(&mut FloatImage) -> Result<(), String>) -> Result<u64, String> {
    let old = active_pixels(session);
    let deep = deep_pixels(session);
    let mut result = None;
    edit_active(session, label, |s| {
        let mut img = FloatImage::from_surface(s);
        let t = transfer();
        if let Some(d) = &deep {
            img.rgba = d.buffer.rgba.to_vec();
            if d.linear {
                img.map(|_, c| t.encode3(c));
            }
        }
        f(&mut img)?;
        let out = img.to_surface();
        if let Some(d) = &deep {
            // Only documents with 32 bits per channel keep values above 1.
            img.map(|_, c| if d.linear { t.decode3(c) } else { c.map(|v| v.clamp(0.0, 1.0)) });
            result = Some(img.rgba);
        }
        Ok(out)
    })?;
    finish(session, deep, result, None, true)?;
    Ok(changed_pixels(session, &old))
}

fn finish(
    session: &mut StudioSession,
    deep: Option<Deep>,
    result: Option<Vec<f32>>,
    complete: Option<Surface>,
    selection: bool,
) -> Result<(), String> {
    if let (Some(d), Some(rgba)) = (deep, result) {
        return d.store(session, rgba, selection);
    }
    let index = session.active_layer_idx();
    if let (Some(s), Some(l)) = (complete, session.doc.layers.get_mut(index)) {
        l.pixels = s;
    }
    Ok(())
}

/// Calls `f` with the position and the values of each run of visible pixels in a row.
fn visible<T>(row: &mut [T], is_visible: impl Fn(&[T]) -> bool, mut f: impl FnMut(usize, &mut [T])) {
    let n = row.len() / 4;
    let mut x = 0;
    while x < n {
        let mut end = x;
        while end < n && is_visible(&row[end * 4..end * 4 + 4]) {
            end += 1;
        }
        if end > x {
            f(x, &mut row[x * 4..end * 4]);
        }
        x = end + 1;
    }
}

/// A copy of the pixels of the active layer.
fn active_pixels(session: &StudioSession) -> Vec<u8> {
    session.doc.layers.get(session.active_layer_idx()).map(|l| l.pixels.data.clone()).unwrap_or_default()
}

/// The number of pixels of the active layer that are not equal to `old`.
fn changed_pixels(session: &StudioSession, old: &[u8]) -> u64 {
    match session.doc.layers.get(session.active_layer_idx()).map(|l| &l.pixels.data) {
        Some(b) if old.len() == b.len() => old.par_chunks_exact(4).zip(b.par_chunks_exact(4)).filter(|(x, y)| x != y).count() as u64,
        Some(b) => b.len() as u64 / 4,
        None => 0,
    }
}

/// Changes the layer mask, for a layer without pixels. The mask is a gray image.
fn adjust_mask(session: &mut StudioSession, label: &str, a: &dyn PixelAdjustment) -> Result<u64, String> {
    let index = session.active_layer_idx();
    let l = session.doc.layers.get(index).ok_or("The document has no layer")?;
    if l.flags.locked_all {
        return Err("The active layer is locked".into());
    }
    let table: [u8; 256] = std::array::from_fn(|v| to_byte(luma(a.apply(unit3([v as u8; 3])))));
    let mut mask = if l.has_mask { l.mask.clone_mask() } else { Mask8::new(session.doc.w, session.doc.h, 255) };
    let mut changed = 0;
    for y in 0..mask.h {
        for x in 0..mask.w {
            let old = mask.get(x, y);
            let new = lerp_u8(old, table[old as usize], selected(&session.doc, x as i32, y as i32));
            changed += (new != old) as u64;
            mask.set(x, y, new);
        }
    }
    session.push_history(label);
    let l = &mut session.doc.layers[index];
    l.mask = mask;
    l.has_mask = true;
    session.dirty = true;
    Ok(changed)
}

/// Changes the pixels of the layer, or its mask if the layer has no pixels.
fn adjust(session: &mut StudioSession, label: &str, a: &dyn PixelAdjustment) -> Result<Value, String> {
    let has_pixels = session.doc.layers.get(session.active_layer_idx()).is_some_and(|l| l.has_pixels);
    let (target, n) = if has_pixels { ("pixels", adjust_pixels(session, label, a, true)?) } else { ("mask", adjust_mask(session, label, a)?) };
    Ok(json!({"ok": true, "target": target, "changedPixels": n}))
}

/// The histogram of the active layer. With a selection, only the selected pixels count.
pub fn layer_histogram(session: &StudioSession) -> Histogram {
    let blank = Surface::blank(1, 1);
    let l = session.doc.layers.get(session.active_layer_idx()).filter(|l| l.has_pixels);
    let (s, ox, oy) = l.map_or((&blank, 0, 0), |l| (&l.pixels, l.offset_x, l.offset_y));
    Histogram::new(s, |x, y| selected(&session.doc, x as i32 + ox, y as i32 + oy) >= 128)
}

// --- Parameters --------------------------------------------------------------------------------

const fn percent(key: &'static str, label: &'static str, min: i32, max: i32, default: i32) -> ParamSpec {
    ParamSpec::int(key, label, Unit::Percent, min, max, default)
}

pub const AUTO: &[ParamSpec] = &[
    ParamSpec::float("clipShadows", "Clip Shadows", Unit::Percent, 0.0, 9.99, 0.1),
    ParamSpec::float("clipHighlights", "Clip Highlights", Unit::Percent, 0.0, 9.99, 0.1),
];

pub const AUTO_COLOR: &[ParamSpec] = &[AUTO[0], AUTO[1], ParamSpec::bool("snapMidtones", "Snap Neutral Midtones", true)];

const SCOPES: [&str; 2] = ["selectedArea", "entireImage"];
pub const EQUALIZE: &[ParamSpec] = &[ParamSpec::choice("scope", "Equalize", &SCOPES, 0)];

pub const SHADOWS_HIGHLIGHTS: &[ParamSpec] = &[
    percent("shadows", "Shadows Amount", 0, 100, 35),
    percent("shadowTone", "Shadows Tone", 0, 100, 50),
    ParamSpec::int("shadowRadius", "Shadows Radius", Unit::Pixels, 0, 2500, 30),
    percent("highlights", "Highlights Amount", 0, 100, 0),
    percent("highlightTone", "Highlights Tone", 0, 100, 50),
    ParamSpec::int("highlightRadius", "Highlights Radius", Unit::Pixels, 0, 2500, 30),
    ParamSpec::int("colorCorrection", "Color", Unit::None, -100, 100, 20),
    ParamSpec::int("midtoneContrast", "Midtone", Unit::None, -100, 100, 0),
    ParamSpec::float("blackClip", "Black Clip", Unit::Percent, 0.0, 50.0, 0.01),
    ParamSpec::float("whiteClip", "White Clip", Unit::Percent, 0.0, 50.0, 0.01),
];

pub const HDR_TONING: &[ParamSpec] = &[
    ParamSpec::choice("method", "Method", &local::HDR_METHODS, 0),
    ParamSpec::int("radius", "Edge Glow Radius", Unit::Pixels, 1, 500, 50),
    ParamSpec::float("strength", "Edge Glow Strength", Unit::None, 0.1, 4.0, 0.5),
    ParamSpec::float("gamma", "Gamma", Unit::None, 0.1, 9.99, 1.0),
    ParamSpec::float("exposure", "Exposure", Unit::None, -20.0, 20.0, 0.0),
    percent("detail", "Detail", -300, 300, 30),
    percent("shadow", "Shadow", -100, 100, 0),
    percent("highlight", "Highlight", -100, 100, 0),
    percent("vibrance", "Vibrance", -100, 100, 0),
    percent("saturation", "Saturation", -100, 100, 20),
];

pub const MATCH_COLOR: &[ParamSpec] = &[
    ParamSpec::int("luminance", "Luminance", Unit::None, 1, 200, 100),
    ParamSpec::int("intensity", "Color Intensity", Unit::None, 1, 200, 100),
    ParamSpec::int("fade", "Fade", Unit::None, 0, 100, 0),
    ParamSpec::bool("neutralize", "Neutralize", false),
    ParamSpec::int("sourceLayer", "Source Layer Id", Unit::None, 0, i32::MAX, 0),
    ParamSpec::file("sourceFile", "Source Image", &["png", "jpg", "jpeg", "webp", "tif", "tiff", "bmp"], false),
];

pub const REPLACE_COLOR: &[ParamSpec] = &[
    ParamSpec::color("color", "Color", [255, 0, 0]),
    ParamSpec::int("fuzziness", "Fuzziness", Unit::None, 0, 200, 40),
    ParamSpec::int("hue", "Hue", Unit::Degrees, -180, 180, 0),
    ParamSpec::int("saturation", "Saturation", Unit::None, -100, 100, 0),
    ParamSpec::int("lightness", "Lightness", Unit::None, -100, 100, 0),
];

pub const COLOR_GRADING: &[ParamSpec] = &[
    ParamSpec::int("shadowHue", "Shadows Hue", Unit::Degrees, 0, 360, 0),
    percent("shadowSaturation", "Shadows Saturation", 0, 100, 0),
    percent("shadowLuminance", "Shadows Luminance", -100, 100, 0),
    ParamSpec::int("midtoneHue", "Midtones Hue", Unit::Degrees, 0, 360, 0),
    percent("midtoneSaturation", "Midtones Saturation", 0, 100, 0),
    percent("midtoneLuminance", "Midtones Luminance", -100, 100, 0),
    ParamSpec::int("highlightHue", "Highlights Hue", Unit::Degrees, 0, 360, 0),
    percent("highlightSaturation", "Highlights Saturation", 0, 100, 0),
    percent("highlightLuminance", "Highlights Luminance", -100, 100, 0),
    ParamSpec::int("globalHue", "Global Hue", Unit::Degrees, 0, 360, 0),
    percent("globalSaturation", "Global Saturation", 0, 100, 0),
    percent("globalLuminance", "Global Luminance", -100, 100, 0),
    percent("blending", "Blending", 0, 100, 50),
    percent("balance", "Balance", -100, 100, 0),
];

pub const AMOUNT: &[ParamSpec] = &[percent("amount", "Amount", -100, 100, 25)];

/// The parameters of a command that is not one of the 16 types.
pub fn specs(id: &str) -> Option<&'static [ParamSpec]> {
    Some(match id {
        "image.autoTone" | "image.adjustments.autoContrast" => AUTO,
        "image.adjustments.autoColor" => AUTO_COLOR,
        "image.adjustments.equalize" => EQUALIZE,
        "image.adjustments.shadowsHighlights" => SHADOWS_HIGHLIGHTS,
        "image.adjustments.hdrToning" => HDR_TONING,
        "image.adjustments.matchColor" => MATCH_COLOR,
        "image.adjustments.replaceColor" => REPLACE_COLOR,
        "image.adjustments.colorGrading" => COLOR_GRADING,
        "image.adjustments.dehaze" | "image.adjustments.clarity" | "image.adjustments.texture" => AMOUNT,
        "image.adjustments.desaturate" | "image.adjustments.curvesSpline" => &[],
        _ => return None,
    })
}

/// Reads numbers with the range and the default value of their descriptions.
struct Numbers<'a>(&'static [ParamSpec], Params<'a>);

impl Numbers<'_> {
    fn get(&self, key: &str) -> Result<f32, String> {
        match self.0.iter().find(|s| s.key == key).map(|s| s.kind) {
            Some(ParamKind::Int { min, max, default }) => self.1.i32(key, default, min..=max).map(|v| v as f32),
            Some(ParamKind::Float { min, max, default }) => self.1.f32(key, default, min..=max),
            _ => Err(format!("Unknown parameter: {key}")),
        }
    }

    /// A percentage as a fraction.
    fn part(&self, key: &str) -> Result<f32, String> {
        self.get(key).map(|v| v / 100.0)
    }

    /// All numbers, for the result of the command.
    fn json(&self) -> Result<Value, String> {
        let mut v = json!({"ok": true});
        for s in self.0.iter().filter(|s| matches!(s.kind, ParamKind::Int { .. } | ParamKind::Float { .. })) {
            let n = self.get(s.key)?;
            v[s.key] = if matches!(s.kind, ParamKind::Int { .. }) { json!(n as i32) } else { json!((n as f64 * 1e4).round() / 1e4) };
        }
        Ok(v)
    }
}

// --- Commands ------------------------------------------------------------------------------------

/// One of the 16 adjustment types for the pixels of the active layer.
fn adjustment(session: &mut StudioSession, kind: &str, p: &Value) -> Result<Value, String> {
    let base = Adjustment::new(kind).ok_or_else(|| format!("Unknown command: image.adjustments.{kind}"))?;
    let pixels = || session.doc.layers.get(session.active_layer_idx()).map_or_else(|| Surface::blank(1, 1), |l| l.pixels.clone_surface());
    let (base, p) = auto_weights(base, p, pixels);
    let (model, ignored) = read_model(session, base, &p, || layer_histogram(session))?;
    let mut v = adjust(session, model.label(), &*prepare(&model))?;
    v["type"] = json!(model.key());
    v["params"] = fields::flat(&model).into();
    v["neutral"] = json!(model.is_neutral());
    v["ignored"] = json!(ignored);
    Ok(v)
}

fn automatic(session: &mut StudioSession, label: &str, mode: AutoMode, p: Params, snap: bool) -> Result<Value, String> {
    let o = AutoOptions {
        mode,
        clip_shadows: p.f32("clipShadows", 0.1, 0.0..=9.99)?,
        clip_highlights: p.f32("clipHighlights", 0.1, 0.0..=9.99)?,
        snap_midtones: p.bool("snapMidtones", snap)?,
    };
    let h = layer_histogram(session);
    let model = Adjustment::Levels(auto::levels(&h, o));
    let mut v = adjust(session, label, &*prepare(&model))?;
    v["min"] = json!(h.counts[0].iter().position(|n| *n > 0).unwrap_or(0));
    v["max"] = json!(h.counts[0].iter().rposition(|n| *n > 0).unwrap_or(255));
    v["levels"] = fields::flat(&model).into();
    Ok(v)
}

/// The curves of the Curves editor of the session. Each color channel comes after the composite
/// curve, and the interpolation is monotone.
fn session_curves(session: &StudioSession) -> Curves {
    let [composite, channels @ ..] = std::array::from_fn::<_, 4, _>(|i| crate::pro_tools::build_curves_lut(&session.curves_pts[i]));
    let mut out = Curves { interpolation: Interpolation::Monotone, ..Default::default() };
    for (i, c) in channels.iter().enumerate() {
        out.channels[i + 1] = Curve { pencil: Some(composite.iter().map(|v| c[*v as usize] as f32).collect()), ..Default::default() };
    }
    out
}

fn equalize(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let scope = p.str_or("scope", SCOPES[0])?;
    if !SCOPES.contains(&scope) {
        return Err(format!("`scope` must be one of: {}", SCOPES.join(", ")));
    }
    let e = Equalize::new(&layer_histogram(session));
    let n = adjust_pixels(session, "Equalize", &e, scope == SCOPES[0])?;
    Ok(json!({"ok": true, "target": "pixels", "scope": scope, "changedPixels": n}))
}

fn match_color(session: &mut StudioSession, p: Params, n: Numbers) -> Result<Value, String> {
    let (luminance, intensity, fade) = (n.part("luminance")?, n.part("intensity")?, n.part("fade")?);
    let neutralize = p.bool("neutralize", false)?;
    let mut v = n.json()?;
    let source = if let Some(path) = p.str("sourceFile")?.filter(|s| !s.is_empty()) {
        let img = image::load_from_memory(&session.io.read(path)?).map_err(|e| format!("The source image is not readable: {e}"))?.to_rgba8();
        let mut s = Surface::blank(img.width(), img.height());
        s.data = img.into_raw();
        v["source"] = json!(path);
        Some(s)
    } else {
        match n.get("sourceLayer")? as u32 {
            0 => None,
            _ => {
                let id = p.u32("sourceLayer", 0, 0..=u32::MAX)?;
                let l = session.doc.find_layer_index(id).and_then(|i| session.doc.layers.get(i));
                let l = l.filter(|l| l.has_pixels).ok_or_else(|| format!("There is no pixel layer with the id {id}"))?;
                v["source"] = json!(String::from_utf8_lossy(&l.name));
                Some(l.pixels.clone_surface())
            }
        }
    };
    let source = match source {
        Some(s) => Some(local::color_stats(&FloatImage::from_surface(&s), |_| true).ok_or("The source has no visible pixels")?),
        None => None,
    };
    // With a selection, only the selected pixels count for the statistics of the target.
    let doc = &session.doc;
    let l = doc.layers.get(session.active_layer_idx()).ok_or("The document has no layer")?;
    let (w, ox, oy) = (l.pixels.w.max(1) as usize, l.offset_x, l.offset_y);
    let keep: Vec<bool> =
        (0..l.pixels.data.len() / 4).into_par_iter().map(|i| selected(doc, (i % w) as i32 + ox, (i / w) as i32 + oy) >= 128).collect();
    let changed = adjust_image(session, "Match Color", |img| {
        let own =
            local::color_stats(img, |i| keep.get(i).copied().unwrap_or(true)).ok_or("The active layer has no visible pixels in the selection")?;
        // Without a source and without changes, the image stays exactly the same.
        if source.is_some() || neutralize || luminance != 1.0 || intensity != 1.0 {
            local::match_color(img, own, source, luminance, intensity, fade, neutralize);
        }
        Ok(())
    })?;
    v["neutralize"] = json!(neutralize);
    v["target"] = json!("pixels");
    v["changedPixels"] = json!(changed);
    Ok(v)
}

fn hdr_method(p: Params, n: &Numbers) -> Result<(&'static str, HdrMethod), String> {
    let name = p.str_or("method", local::HDR_METHODS[0])?;
    let (gamma, exposure) = (n.get("gamma")?, n.get("exposure")?);
    let method = match name {
        "localAdaptation" => HdrMethod::LocalAdaptation {
            radius: n.get("radius")? as usize,
            strength: n.get("strength")?,
            gamma,
            exposure,
            detail: n.part("detail")?,
            shadow: n.part("shadow")?,
            highlight: n.part("highlight")?,
        },
        "exposureAndGamma" => HdrMethod::ExposureGamma { exposure, gamma },
        "highlightCompression" => HdrMethod::HighlightCompression,
        "equalizeHistogram" => HdrMethod::EqualizeHistogram,
        _ => return Err(format!("`method` must be one of: {}", local::HDR_METHODS.join(", "))),
    };
    Ok((local::HDR_METHODS.into_iter().find(|m| *m == name).unwrap_or_default(), method))
}

pub fn dispatch(session: &mut StudioSession, id: &str, p: &Value) -> Result<Value, String> {
    if !p.is_object() && !p.is_null() {
        return Err("The parameters must be a JSON object".into());
    }
    let empty = json!({});
    let p = if p.is_null() { &empty } else { p };
    let params = Params(p);
    let n = Numbers(specs(id).unwrap_or(&[]), params);
    let changed;
    let mut v;
    match id {
        "image.autoTone" => return automatic(session, "Auto Tone", AutoMode::PerChannel, params, false),
        "image.adjustments.autoContrast" => return automatic(session, "Auto Contrast", AutoMode::Monochromatic, params, false),
        "image.adjustments.autoColor" => return automatic(session, "Auto Color", AutoMode::DarkLight, params, true),
        "image.adjustments.desaturate" => return adjust(session, "Desaturate", &Desaturate),
        "image.adjustments.equalize" => return equalize(session, params),
        "image.adjustments.matchColor" => return match_color(session, params, n),
        "image.adjustments.curvesSpline" => {
            if p.as_object().is_none_or(|m| m.is_empty()) {
                let model = Adjustment::Curves(session_curves(session));
                return adjust(session, "Curves", &*prepare(&model));
            }
            let mut q = p.clone();
            if !params.has("interpolation") {
                q["interpolation"] = json!("monotone");
            }
            return adjustment(session, "curves", &q);
        }
        "image.adjustments.shadowsHighlights" => {
            let o = ShadowsHighlights {
                shadow_amount: n.part("shadows")?,
                shadow_tone: n.part("shadowTone")?,
                shadow_radius: n.get("shadowRadius")? as usize,
                highlight_amount: n.part("highlights")?,
                highlight_tone: n.part("highlightTone")?,
                highlight_radius: n.get("highlightRadius")? as usize,
                color: n.part("colorCorrection")?,
                midtone_contrast: n.part("midtoneContrast")?,
                black_clip: n.get("blackClip")?,
                white_clip: n.get("whiteClip")?,
            };
            v = n.json()?;
            changed = adjust_image(session, "Shadows/Highlights", |img| {
                local::shadows_highlights(img, o);
                Ok(())
            })?;
        }
        "image.adjustments.hdrToning" => {
            let (name, method) = hdr_method(params, &n)?;
            let (vibrance, saturation) = (n.part("vibrance")?, n.part("saturation")?);
            // The optional toning curve uses the names of the Curves adjustment.
            let mut curves = Adjustment::Curves(Curves::default());
            if let Some(points) = params.get("points") {
                fields::apply(&mut curves, &json!({"points": points}), &session.io, fields::Options::default())?;
            }
            v = n.json()?;
            v["method"] = json!(name);
            changed = adjust_image(session, "HDR Toning", |img| {
                local::hdr_toning(img, method, vibrance, saturation);
                if let Adjustment::Curves(c) = &curves {
                    local::tone_curve(img, &c.channels[0]);
                }
                Ok(())
            })?;
        }
        "image.adjustments.replaceColor" => {
            if !params.has("color") {
                return Err("Missing `color`: the color to replace".into());
            }
            let c = params.color("color", Rgba8::black())?;
            let target = unit3([c.r, c.g, c.b]);
            let (fuzziness, hue) = (n.get("fuzziness")? / 255.0, n.get("hue")?);
            let (saturation, lightness) = (n.part("saturation")?, n.part("lightness")?);
            v = n.json()?;
            v["color"] = json!([c.r, c.g, c.b]);
            changed = adjust_image(session, "Replace Color", |img| {
                if hue != 0.0 || saturation != 0.0 || lightness != 0.0 {
                    local::replace_color(img, target, fuzziness, hue, saturation, lightness);
                }
                Ok(())
            })?;
        }
        "image.adjustments.colorGrading" => {
            let wheel = |name: &str| -> Result<Wheel, String> {
                Ok(Wheel {
                    hue: n.get(&format!("{name}Hue"))?,
                    saturation: n.part(&format!("{name}Saturation"))?,
                    luminance: n.part(&format!("{name}Luminance"))?,
                })
            };
            let wheels = [wheel("shadow")?, wheel("midtone")?, wheel("highlight")?, wheel("global")?];
            let (blending, balance) = (n.part("blending")?, n.part("balance")?);
            v = n.json()?;
            changed = adjust_image(session, "Color Grading", |img| {
                if wheels.iter().any(|w| w.saturation != 0.0 || w.luminance != 0.0) {
                    local::color_grading(img, wheels, blending, balance);
                }
                Ok(())
            })?;
        }
        "image.adjustments.dehaze" | "image.adjustments.clarity" | "image.adjustments.texture" => {
            let amount = n.part("amount")?;
            v = n.json()?;
            let (label, f): (_, fn(&mut FloatImage, f32)) = match id.rsplit('.').next() {
                Some("dehaze") => ("Dehaze", local::dehaze),
                Some("clarity") => ("Clarity", local::clarity),
                _ => ("Texture", local::texture),
            };
            changed = adjust_image(session, label, |img| {
                f(img, amount);
                Ok(())
            })?;
        }
        _ => {
            let kind = id.strip_prefix("image.adjustments.").ok_or_else(|| format!("Unknown command: {id}"))?;
            return adjustment(session, kind, p);
        }
    }
    v["target"] = json!("pixels");
    v["changedPixels"] = json!(changed);
    Ok(v)
}
