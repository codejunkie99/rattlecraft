//! Edits of the active layer on float pixels, without an 8-bit step.
//!
//! Blur, sharpen, noise and transform commands work on the native channels of the document,
//! so a CMYK document keeps its black channel. Tone commands work on RGB values, and only
//! pixels with a new color get new native values.

use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{Value, json};

use super::filter;
use super::native::{NativeBuffer, Space, curve_at};
use super::palette::hash2;
use super::pixels::{Planes, Transfer, decode, encode};
use super::resample::{self, Kernel};
use super::sync::{Tools, Version, commit, current};
use super::tone::exposure;
use super::{DeepBuffer, depth_of, remember, space_of};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::LayerKind;
use crate::rt_core::geom::MAX_DIM;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::adjust::PixelAdjustment;
use crate::studio5::compositor::style::{GradientStop, GradientStyle};
use crate::studio5::params::{ParamSpec, Params, Unit, parse_color};

const fn command(id: &'static str, menu: &'static str, label: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, description }
}

pub(super) const COMMANDS: &[CommandSpec] = &[
    command("image.deep.brightnessContrast", "Image", "Brightness/Contrast (Float)…", "Change brightness and contrast without 8-bit steps"),
    command("image.deep.levels", "Image", "Levels (Float)…", "Set the black point, white point and gamma without 8-bit steps"),
    command("image.deep.curves", "Image", "Curves (Float)…", "Apply a smooth tone curve without 8-bit steps"),
    command("image.deep.exposure", "Image", "Exposure (Float)…", "Change exposure, offset and gamma in linear light"),
    command("filter.deep.gaussianBlur", "Filter", "Gaussian Blur (Float)…", "Blur the active layer without 8-bit steps"),
    command("filter.deep.boxBlur", "Filter", "Box Blur (Float)…", "Replace each pixel with the mean of a square"),
    command("filter.deep.unsharpMask", "Filter", "Unsharp Mask (Float)…", "Sharpen the active layer without 8-bit steps"),
    command("filter.deep.addNoise", "Filter", "Add Noise (Float)…", "Add uniform or Gaussian noise without 8-bit steps"),
    command("edit.deep.gradientFill", "Edit", "Gradient Fill (Float)…", "Fill the active layer or the selection with a gradient that has no bands"),
    command("layer.deep.resize", "Layer", "Resize Layer (Float)…", "Change the size of the active layer with a high-quality filter"),
    command("layer.deep.rotate", "Layer", "Rotate Layer (Float)…", "Rotate the active layer around its center"),
];

const CHANNELS: &[&str] = &["rgb", "red", "green", "blue"];
const STYLES: &[&str] = &["linear", "radial", "angle", "reflected", "diamond"];
const NOISES: &[&str] = &["uniform", "gaussian"];

const BRIGHTNESS: &[ParamSpec] = &[
    ParamSpec::float("brightness", "Brightness", Unit::None, -255.0, 255.0, 0.0),
    ParamSpec::float("contrast", "Contrast", Unit::Percent, -100.0, 100.0, 0.0),
];
const LEVELS: &[ParamSpec] = &[
    ParamSpec::choice("channel", "Channel", CHANNELS, 0),
    ParamSpec::float("inBlack", "Input black", Unit::None, 0.0, 254.0, 0.0),
    ParamSpec::float("gamma", "Gamma", Unit::None, 0.01, 9.99, 1.0),
    ParamSpec::float("inWhite", "Input white", Unit::None, 1.0, 255.0, 255.0),
    ParamSpec::float("outBlack", "Output black", Unit::None, 0.0, 255.0, 0.0),
    ParamSpec::float("outWhite", "Output white", Unit::None, 0.0, 255.0, 255.0),
];
const CURVES: &[ParamSpec] = &[
    ParamSpec::choice("channel", "Channel", CHANNELS, 0),
    ParamSpec::float("black", "Black", Unit::None, 0.0, 255.0, 0.0),
    ParamSpec::float("shadows", "Shadows (64)", Unit::None, 0.0, 255.0, 64.0),
    ParamSpec::float("midtones", "Midtones (128)", Unit::None, 0.0, 255.0, 128.0),
    ParamSpec::float("highlights", "Highlights (192)", Unit::None, 0.0, 255.0, 192.0),
    ParamSpec::float("white", "White", Unit::None, 0.0, 255.0, 255.0),
];
const EXPOSURE: &[ParamSpec] = &[
    ParamSpec::float("exposure", "Exposure", Unit::None, -20.0, 20.0, 0.0),
    ParamSpec::float("offset", "Offset", Unit::None, -0.5, 0.5, 0.0),
    ParamSpec::float("gamma", "Gamma", Unit::None, 0.01, 9.99, 1.0),
];
const GAUSSIAN: &[ParamSpec] = &[ParamSpec::float("radius", "Radius", Unit::Pixels, 0.1, 1000.0, 2.0)];
const BOX: &[ParamSpec] = &[ParamSpec::int("radius", "Radius", Unit::Pixels, 1, 2000, 4)];
const UNSHARP: &[ParamSpec] = &[
    ParamSpec::float("amount", "Amount", Unit::Percent, 1.0, 500.0, 100.0),
    ParamSpec::float("radius", "Radius", Unit::Pixels, 0.1, 1000.0, 1.0),
    ParamSpec::float("threshold", "Threshold", Unit::None, 0.0, 255.0, 0.0),
];
const NOISE: &[ParamSpec] = &[
    ParamSpec::float("amount", "Amount", Unit::Percent, 0.0, 400.0, 5.0),
    ParamSpec::choice("distribution", "Distribution", NOISES, 0),
    ParamSpec::bool("monochromatic", "Monochromatic", false),
    ParamSpec::int("seed", "Seed", Unit::None, 0, 1_000_000, 0),
];
const GRADIENT: &[ParamSpec] = &[
    ParamSpec::choice("style", "Style", STYLES, 0),
    ParamSpec::color("startColor", "Start color", [0, 0, 0]),
    ParamSpec::color("endColor", "End color", [255, 255, 255]),
    ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 0.0),
    ParamSpec::float("scale", "Scale", Unit::Percent, 1.0, 1000.0, 100.0),
    ParamSpec::float("opacity", "Opacity", Unit::Percent, 0.0, 100.0, 100.0),
    ParamSpec::bool("reverse", "Reverse", false),
];
const RESIZE: &[ParamSpec] = &[
    ParamSpec::float("scaleX", "Width", Unit::Percent, 0.1, 10_000.0, 100.0),
    ParamSpec::float("scaleY", "Height", Unit::Percent, 0.1, 10_000.0, 100.0),
    ParamSpec::int("width", "Width in pixels (0 = percent)", Unit::Pixels, 0, MAX_DIM as i32, 0),
    ParamSpec::int("height", "Height in pixels (0 = percent)", Unit::Pixels, 0, MAX_DIM as i32, 0),
    ParamSpec::choice("filter", "Filter", Kernel::NAMES, 2),
];
const ROTATE: &[ParamSpec] =
    &[ParamSpec::float("angle", "Angle (clockwise)", Unit::Degrees, -360.0, 360.0, 90.0), ParamSpec::choice("filter", "Filter", Kernel::NAMES, 2)];

pub(super) fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "image.deep.brightnessContrast" => BRIGHTNESS,
        "image.deep.levels" => LEVELS,
        "image.deep.curves" => CURVES,
        "image.deep.exposure" => EXPOSURE,
        "filter.deep.gaussianBlur" => GAUSSIAN,
        "filter.deep.boxBlur" => BOX,
        "filter.deep.unsharpMask" => UNSHARP,
        "filter.deep.addNoise" => NOISE,
        "edit.deep.gradientFill" => GRADIENT,
        "layer.deep.resize" => RESIZE,
        "layer.deep.rotate" => ROTATE,
        _ => &[],
    }
}

pub(super) fn dispatch(session: &mut StudioSession, id: &str, p: Params) -> Option<Result<Value, String>> {
    Some(match id {
        "image.deep.brightnessContrast" => brightness(session, p),
        "image.deep.levels" => levels(session, p),
        "image.deep.curves" => curves(session, p),
        "image.deep.exposure" => expose(session, p),
        "filter.deep.gaussianBlur" => gaussian(session, p),
        "filter.deep.boxBlur" => box_blur(session, p),
        "filter.deep.unsharpMask" => unsharp(session, p),
        "filter.deep.addNoise" => noise(session, p),
        "edit.deep.gradientFill" => gradient(session, p),
        "layer.deep.resize" => resize(session, p),
        "layer.deep.rotate" => rotate(session, p),
        _ => return None,
    })
}

// ---------------------------------------------------------------------------------------
// The edit function

/// The meaning of the values that an edit gets.
#[derive(Clone, Copy, Debug)]
pub struct Context {
    /// The channels of the planes. `Rgb` means RGBA pixels, also in other documents.
    pub space: Space,
    /// The curve of RGB and gray values. Ink and Lab values do not use it.
    pub transfer: Transfer,
    /// The position of the layer in the document.
    pub offset: (i32, i32),
    pub doc: (u32, u32),
}

/// The channels that an edit works on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Domain {
    /// The native channels. Indexed and bitmap documents give RGBA pixels, because the
    /// position in a color table is not a quantity.
    Native,
    Rgba,
}

/// Replaces the pixels of the active layer with the result of `f`.
///
/// This is the deep form of `studio5::edit::edit_active`: it checks the locks, adds one undo
/// step, and blends the result with the old pixels where a selection exists. A result with
/// another size replaces the complete layer, and the center of the layer stays at its place.
/// The function also works in 8-bit documents. It returns the number of changed pixels.
pub fn edit_active(
    session: &mut StudioSession,
    label: &str,
    domain: Domain,
    f: impl FnOnce(&Planes, &Context) -> Result<Planes, String>,
) -> Result<usize, String> {
    let layer = session.doc.layers.get(session.active_layer_idx()).ok_or("The document has no layer")?;
    if !layer.has_pixels {
        return Err("The active layer has no pixels. Select a pixel layer or rasterize this layer.".into());
    }
    if layer.flags.locked_all || layer.flags.locked_pixels {
        return Err("The active layer is locked".into());
    }
    if layer.kind == LayerKind::SmartObject {
        return Err("The active layer is a smart object. Edit its contents, or use Rasterize Layer to change its pixels.".into());
    }
    if crate::studio5::vector::is_shape_layer(session, layer.id) {
        return Err("The active layer is a live shape. Use Rasterize Layer to change its pixels.".into());
    }
    let (id, offset) = (layer.id, (layer.offset_x, layer.offset_y));
    let version = current(session, id)?.ok_or("The active layer has no valid pixels")?;
    let (depth, space) = (depth_of(session), space_of(session));
    let native = version.native.clone().filter(|_| domain == Domain::Native && !matches!(space, Space::Indexed | Space::Bitmap));
    let context = Context {
        space: native.as_ref().map_or(Space::Rgb, |n| n.space),
        transfer: Transfer::of(depth),
        offset,
        doc: (session.doc.w, session.doc.h),
    };
    let old: Planes = match &native {
        Some(n) => n.to_planes(),
        None => version.pixels().into(),
    };
    let mut new = f(&old, &context)?;
    if new.n != old.n || new.data.len() != new.w * new.h * new.n || new.w == 0 || new.h == 0 || new.w > MAX_DIM as usize || new.h > MAX_DIM as usize {
        return Err("The edit made an image with an invalid size".into());
    }
    let resized = (new.w, new.h) != (old.w, old.h);
    if session.doc.has_selection && !resized {
        blend_selection(session, offset, &old, &mut new);
    }
    let n = old.n;
    let changed = if resized {
        new.w * new.h
    } else {
        new.data
            .par_chunks(n << 12)
            .zip(old.data.par_chunks(n << 12))
            .map(|(a, b)| a.chunks_exact(n).zip(b.chunks_exact(n)).filter(|(a, b)| a != b).count())
            .sum()
    };
    let result = {
        let tools = Tools::of(session);
        let conv = tools.conversion(session);
        if native.is_some() {
            Version::from_native(&conv, NativeBuffer::from_planes(&new, context.space, depth))
        } else {
            let buffer = DeepBuffer { w: new.w as u32, h: new.h as u32, rgba: Arc::new(new.data) };
            Version::from_deep(&conv, Some(version), buffer)?
        }
    };
    remember(session);
    session.push_history(label);
    if resized && let Some(l) = session.doc.layers.iter_mut().find(|l| l.id == id) {
        let move_by = |old: usize, new: usize| ((old as i64 - new as i64).div_euclid(2)) as i32;
        l.offset_x = offset.0.saturating_add(move_by(old.w, new.w));
        l.offset_y = offset.1.saturating_add(move_by(old.h, new.h));
    }
    commit(session, id, result)?;
    session.dirty = true;
    Ok(changed)
}

/// Mixes the old and the new pixels with the selection as the weight.
fn blend_selection(session: &StudioSession, offset: (i32, i32), old: &Planes, new: &mut Planes) {
    let (doc, n) = (&session.doc, old.n);
    let len = old.row_len();
    new.for_rows(|y, row| {
        for (x, (b, a)) in row.chunks_exact_mut(n).zip(old.data[y * len..].chunks_exact(n)).enumerate() {
            let (dx, dy) = (x as i64 + offset.0 as i64, y as i64 + offset.1 as i64);
            let inside = dx >= 0 && dy >= 0 && dx < doc.w as i64 && dy < doc.h as i64;
            let m = if inside { doc.selection.get(dx as u32, dy as u32) } else { 0 };
            if m == 255 {
                continue;
            }
            if m == 0 {
                b.copy_from_slice(a);
                continue;
            }
            let t = m as f32 / 255.0;
            let (wa, wb) = (a[n - 1] * (1.0 - t), b[n - 1] * t);
            let sum = wa + wb;
            for (b, a) in b[..n - 1].iter_mut().zip(a) {
                // Equal values stay equal. A division could change the last bit.
                if *b != *a && sum > 0.0 {
                    *b = (*a * wa + *b * wb) / sum;
                }
            }
            b[n - 1] = sum;
        }
    });
}

/// Applies an adjustment to the active layer in float. The adjustment gets RGB values in the
/// transfer curve of the document. It returns the number of changed pixels.
pub fn adjust_active(session: &mut StudioSession, label: &str, adjustment: &dyn PixelAdjustment) -> Result<usize, String> {
    edit_active(session, label, Domain::Rgba, |p, _| {
        let mut out = p.clone();
        out.data.par_chunks_mut(4 << 12).for_each(|c| {
            for p in c.chunks_exact_mut(4) {
                let rgb = adjustment.apply([p[0], p[1], p[2]]);
                p[..3].copy_from_slice(&rgb);
            }
        });
        Ok(out)
    })
}

fn report(session: &StudioSession, changed: usize) -> Value {
    let Some(l) = session.doc.layers.get(session.active_layer_idx()) else { return json!({"changedPixels": changed}) };
    json!({"layer": l.id, "changedPixels": changed, "w": l.pixels.w, "h": l.pixels.h, "x": l.offset_x, "y": l.offset_y, "mode": super::mode::badge(session)})
}

// ---------------------------------------------------------------------------------------
// Tone

/// A function of one encoded value for some of the channels.
struct Tonal<F> {
    transfer: Transfer,
    channels: [bool; 3],
    f: F,
}

impl<F: Fn(f32) -> f32 + Send + Sync> PixelAdjustment for Tonal<F> {
    fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| match (self.channels[i], self.transfer) {
            (false, _) => rgb[i],
            (true, Transfer::Encoded) => (self.f)(rgb[i]),
            (true, Transfer::Linear) => decode((self.f)(encode(rgb[i]))),
        })
    }
}

fn channel(p: Params) -> Result<[bool; 3], String> {
    Ok(match p.str_or("channel", "rgb")? {
        "rgb" => [true; 3],
        "red" => [true, false, false],
        "green" => [false, true, false],
        "blue" => [false, false, true],
        _ => return Err(format!("`channel` must be one of: {}", CHANNELS.join(", "))),
    })
}

fn tonal(session: &mut StudioSession, label: &str, channels: [bool; 3], f: impl Fn(f32) -> f32 + Send + Sync) -> Result<Value, String> {
    let adjustment = Tonal { transfer: Transfer::of(depth_of(session)), channels, f };
    let changed = adjust_active(session, label, &adjustment)?;
    Ok(report(session, changed))
}

fn brightness(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let shift = p.f32("brightness", 0.0, -255.0..=255.0)? / 255.0;
    let contrast = p.f32("contrast", 0.0, -100.0..=100.0)? / 100.0;
    // 0 % gives a slope of 1 and -100 % a slope of 0. 100 % gives a threshold.
    let slope = if contrast == 0.0 { 1.0 } else { ((contrast + 1.0) * std::f32::consts::FRAC_PI_4).tan().clamp(0.0, 1e4) };
    tonal(session, "Brightness/Contrast", [true; 3], move |v| if slope == 1.0 { v + shift } else { (v - 0.5) * slope + 0.5 + shift })
}

fn levels(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let channels = channel(p)?;
    let get = |key: &str, default: f32, low: f32, high: f32| p.f32(key, default, low..=high).map(|v| v / 255.0);
    let (black, white) = (get("inBlack", 0.0, 0.0, 254.0)?, get("inWhite", 255.0, 1.0, 255.0)?);
    let (low, high) = (get("outBlack", 0.0, 0.0, 255.0)?, get("outWhite", 255.0, 0.0, 255.0)?);
    let gamma = p.f32("gamma", 1.0, 0.01..=9.99)?;
    if white <= black {
        return Err("`inWhite` must be larger than `inBlack`".into());
    }
    let power = 1.0 / gamma;
    // In a 32-bit document the line continues above white.
    let top = if Transfer::of(depth_of(session)) == Transfer::Linear { f32::MAX } else { 1.0 };
    tonal(session, "Levels", channels, move |v| {
        let x = ((v - black) / (white - black)).clamp(0.0, top);
        low + (high - low) * if power == 1.0 { x } else { x.powf(power) }
    })
}

fn curves(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let channels = channel(p)?;
    let mut points: Vec<(f32, f32)> = Vec::new();
    match p.array("points")? {
        Some(list) => {
            for v in list {
                let pair: Vec<f64> = v.as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
                if pair.len() != 2 || pair.iter().any(|v| !(0.0..=255.0).contains(v)) {
                    return Err("Each point must have two numbers from 0 to 255".into());
                }
                points.push((pair[0] as f32 / 255.0, pair[1] as f32 / 255.0));
            }
            points.sort_by(|a, b| a.0.total_cmp(&b.0));
            if points.len() < 2 || points.len() > 64 || points.windows(2).any(|w| w[0].0 == w[1].0) {
                return Err("`points` must have 2 to 64 points with different input values".into());
            }
        }
        None => {
            for (key, x) in [("black", 0.0), ("shadows", 64.0), ("midtones", 128.0), ("highlights", 192.0), ("white", 255.0)] {
                points.push((x / 255.0, p.f32(key, x, 0.0..=255.0)? / 255.0));
            }
        }
    }
    let last = points[points.len() - 1];
    let end = if last.0 == 1.0 { (last.1 - curve_at(&points, 1.0 - 1.0 / 256.0)) * 256.0 } else { 0.0 };
    let identity = points.iter().all(|(x, y)| x == y) && points[0].0 == 0.0 && last.0 == 1.0;
    tonal(session, "Curves", channels, move |v| {
        if identity {
            v
        } else if v > 1.0 {
            // Values above white follow the slope at the end of the curve.
            last.1 + end.max(0.0) * (v - 1.0)
        } else {
            curve_at(&points, v)
        }
    })
}

/// A function of one value in linear light.
struct Light<F> {
    transfer: Transfer,
    f: F,
}

impl<F: Fn(f32) -> f32 + Send + Sync> PixelAdjustment for Light<F> {
    fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        match self.transfer {
            Transfer::Linear => rgb.map(&self.f),
            Transfer::Encoded => rgb.map(|v| encode((self.f)(decode(v)))),
        }
    }
}

fn expose(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let stops = p.f32("exposure", 0.0, -20.0..=20.0)?;
    let offset = p.f32("offset", 0.0, -0.5..=0.5)?;
    let gamma = p.f32("gamma", 1.0, 0.01..=9.99)?;
    let (gain, power) = (exposure(stops, 1.0), exposure(0.0, gamma));
    let light = Light { transfer: Transfer::of(depth_of(session)), f: move |v| power(gain(v) + offset) };
    let neutral = Light { transfer: Transfer::Linear, f: |v| v };
    let adjustment: &dyn PixelAdjustment = if stops == 0.0 && offset == 0.0 && gamma == 1.0 { &neutral } else { &light };
    let changed = adjust_active(session, "Exposure", adjustment)?;
    Ok(report(session, changed))
}

// ---------------------------------------------------------------------------------------
// Filters

/// Runs a filter on premultiplied channels.
fn filtered(session: &mut StudioSession, label: &str, f: impl Fn(&Planes) -> Planes) -> Result<Value, String> {
    let changed = edit_active(session, label, Domain::Native, |p, _| {
        if p.is_opaque() {
            return Ok(f(p));
        }
        let mut src = p.clone();
        src.premultiply();
        let mut out = f(&src);
        out.unpremultiply();
        Ok(out)
    })?;
    Ok(report(session, changed))
}

fn gaussian(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let sigma = p.f32("radius", 2.0, 0.1..=1000.0)?;
    filtered(session, "Gaussian Blur", |p| filter::gaussian(p, sigma))
}

fn box_blur(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let radius = p.u32("radius", 4, 1..=2000)? as usize;
    filtered(session, "Box Blur", |p| filter::box_blur(p, radius))
}

fn unsharp(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let amount = p.f32("amount", 100.0, 1.0..=500.0)? / 100.0;
    let sigma = p.f32("radius", 1.0, 0.1..=1000.0)?;
    let threshold = p.f32("threshold", 0.0, 0.0..=255.0)? / 255.0;
    let changed = edit_active(session, "Unsharp Mask", Domain::Native, |p, _| Ok(filter::unsharp(p, amount, sigma, threshold)))?;
    Ok(report(session, changed))
}

/// A random number from the position: uniform in -1..1, or Gaussian with the deviation 0.5.
fn random(x: u32, y: u32, seed: u32, gaussian: bool) -> f32 {
    let unit = |s: u32| (hash2(x, y, s) as f64 + 0.5) / (u32::MAX as f64 + 1.0);
    let a = unit(seed);
    if !gaussian {
        return (a * 2.0 - 1.0) as f32;
    }
    // The method of Box and Muller.
    (0.5 * (-2.0 * a.ln()).sqrt() * (std::f64::consts::TAU * unit(seed ^ 0x5bd1_e995)).cos()) as f32
}

fn noise(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let amount = p.f32("amount", 5.0, 0.0..=400.0)? / 100.0;
    let bell = match p.str_or("distribution", "uniform")? {
        "uniform" => false,
        "gaussian" => true,
        _ => return Err(format!("`distribution` must be one of: {}", NOISES.join(", "))),
    };
    let mono = p.bool("monochromatic", false)?;
    let seed = p.u32("seed", 0, 0..=1_000_000)?.wrapping_mul(16);
    let changed = edit_active(session, "Add Noise", Domain::Native, |p, c| {
        let mut out = p.clone();
        let n = p.n;
        // Gray noise in a Lab document changes only the lightness.
        let count = if mono && c.space == Space::Lab { 1 } else { n - 1 };
        let linear = c.transfer == Transfer::Linear && matches!(c.space, Space::Rgb | Space::Gray);
        out.for_rows(|y, row| {
            for (x, v) in row.chunks_exact_mut(n).enumerate() {
                for (ch, v) in v[..count].iter_mut().enumerate() {
                    let r = amount * random(x as u32, y as u32, seed + if mono { 0 } else { ch as u32 }, bell);
                    *v = if linear { decode(encode(*v) + r) } else { *v + r };
                }
            }
        });
        Ok(out)
    })?;
    Ok(report(session, changed))
}

// ---------------------------------------------------------------------------------------
// Gradient

/// The color and the opacity of a gradient at a position in 0..1. The colors are encoded.
pub fn gradient_at(stops: &[GradientStop], t: f32) -> [f32; 4] {
    let value = |s: &GradientStop| [s.color[0] as f32 / 255.0, s.color[1] as f32 / 255.0, s.color[2] as f32 / 255.0, s.opacity];
    let Some((first, last)) = stops.first().zip(stops.last()) else { return [0.0; 4] };
    if t.is_nan() || t <= first.pos {
        return value(first);
    }
    if t >= last.pos {
        return value(last);
    }
    let i = stops.partition_point(|s| s.pos <= t).clamp(1, stops.len() - 1);
    let (a, b) = (&stops[i - 1], &stops[i]);
    let f = if b.pos > a.pos { (t - a.pos) / (b.pos - a.pos) } else { 1.0 };
    let (p, q) = (value(a), value(b));
    std::array::from_fn(|c| p[c] + (q[c] - p[c]) * f)
}

/// The position in the gradient for a point. `end` is relative to the start point.
fn gradient_position(style: GradientStyle, x: f64, y: f64, end: (f64, f64)) -> f64 {
    let length = (end.0 * end.0 + end.1 * end.1).max(1e-12);
    // `along` is 1 at the end point. `across` is the distance to the axis in the same unit.
    let (along, across) = ((x * end.0 + y * end.1) / length, (y * end.0 - x * end.1) / length);
    match style {
        GradientStyle::Linear => along,
        GradientStyle::Reflected => along.abs(),
        GradientStyle::Radial => along.hypot(across),
        GradientStyle::Diamond => along.abs() + across.abs(),
        GradientStyle::Angle => (-across).atan2(along).rem_euclid(std::f64::consts::TAU) / std::f64::consts::TAU,
    }
}

fn stop_list(p: Params) -> Result<Vec<GradientStop>, String> {
    let Some(list) = p.array("stops")? else {
        let stop = |pos: f32, c: Rgba8| GradientStop { pos, color: [c.r, c.g, c.b], opacity: c.a as f32 / 255.0 };
        return Ok(vec![
            stop(0.0, p.color("startColor", Rgba8::new(0, 0, 0, 255))?),
            stop(1.0, p.color("endColor", Rgba8::new(255, 255, 255, 255))?),
        ]);
    };
    if list.len() < 2 || list.len() > 256 {
        return Err(format!("A gradient has 2 to 256 stops, but the list has {}", list.len()));
    }
    let mut stops = Vec::with_capacity(list.len());
    for (i, v) in list.iter().enumerate() {
        let s = Params(v);
        let c = v.get("color").and_then(parse_color).ok_or_else(|| format!("Stop {i} needs a `color`"))?;
        let pos = s.f32("pos", i as f32 / (list.len() - 1) as f32, 0.0..=1.0)?;
        stops.push(GradientStop { pos, color: [c.r, c.g, c.b], opacity: s.f32("opacity", c.a as f32 / 255.0, 0.0..=1.0)? });
    }
    stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    Ok(stops)
}

fn point(p: Params, key: &str) -> Result<Option<(f64, f64)>, String> {
    let Some(v) = p.array(key)? else { return Ok(None) };
    let v: Vec<f64> = v.iter().filter_map(Value::as_f64).filter(|v| v.abs() <= 1e6).collect();
    if v.len() == 2 { Ok(Some((v[0], v[1]))) } else { Err(format!("`{key}` must be a point such as [120, 80]")) }
}

fn gradient(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let name = p.str_or("style", "linear")?;
    let style = match name {
        "linear" => GradientStyle::Linear,
        "radial" => GradientStyle::Radial,
        "angle" => GradientStyle::Angle,
        "reflected" => GradientStyle::Reflected,
        "diamond" => GradientStyle::Diamond,
        _ => return Err(format!("`style` must be one of: {}", STYLES.join(", "))),
    };
    let mut stops = stop_list(p)?;
    if p.bool("reverse", false)? {
        stops.reverse();
        stops.iter_mut().for_each(|s| s.pos = 1.0 - s.pos);
    }
    let opacity = p.f32("opacity", 100.0, 0.0..=100.0)? / 100.0;
    let angle = p.f32("angle", 0.0, -360.0..=360.0)? as f64;
    let scale = p.f32("scale", 100.0, 1.0..=1000.0)? as f64 / 100.0;
    let (w, h) = (session.doc.w as f64, session.doc.h as f64);
    let (start, end) = match (point(p, "start")?, point(p, "end")?) {
        (Some(a), Some(b)) => (a, b),
        (None, None) => {
            // The angle is counterclockwise, and y goes down on the screen.
            let (s, c) = angle.to_radians().sin_cos();
            let (dx, dy) = (c, -s);
            let reach = 0.5 * scale * (w * dx.abs() + h * dy.abs());
            let center = (w / 2.0, h / 2.0);
            match style {
                GradientStyle::Linear => ((center.0 - dx * reach, center.1 - dy * reach), (center.0 + dx * reach, center.1 + dy * reach)),
                _ => (center, (center.0 + dx * reach, center.1 + dy * reach)),
            }
        }
        _ => return Err("Give both `start` and `end`, or neither".into()),
    };
    if start == end {
        return Err("The start point and the end point of the gradient are equal".into());
    }
    let axis = (end.0 - start.0, end.1 - start.1);
    let changed = edit_active(session, "Gradient Fill", Domain::Rgba, |p, c| {
        let mut out = p.clone();
        out.for_rows(|y, row| {
            for (x, v) in row.chunks_exact_mut(4).enumerate() {
                let (px, py) = (x as f64 + c.offset.0 as f64 + 0.5 - start.0, y as f64 + c.offset.1 as f64 + 0.5 - start.1);
                let mut g = gradient_at(&stops, gradient_position(style, px, py, axis) as f32);
                if c.transfer == Transfer::Linear {
                    g[..3].iter_mut().for_each(|v| *v = decode(*v));
                }
                let a = g[3] * opacity;
                let below = v[3] * (1.0 - a);
                let sum = a + below;
                if sum > 0.0 {
                    for i in 0..3 {
                        v[i] = if a >= 1.0 { g[i] } else { (g[i] * a + v[i] * below) / sum };
                    }
                }
                v[3] = sum;
            }
        });
        Ok(out)
    })?;
    let mut r = report(session, changed);
    r["style"] = json!(name);
    r["stops"] = json!(stops.len());
    Ok(r)
}

// ---------------------------------------------------------------------------------------
// Size and rotation

fn resize(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let kernel = Kernel::from_name(p.str_or("filter", "bicubic")?)?;
    let scale = (p.f32("scaleX", 100.0, 0.1..=10_000.0)?, p.f32("scaleY", 100.0, 0.1..=10_000.0)?);
    let (w, h) = (p.u32("width", 0, 0..=MAX_DIM)?, p.u32("height", 0, 0..=MAX_DIM)?);
    let layer = session.doc.layers.get(session.active_layer_idx()).ok_or("The document has no layer")?;
    let old = (layer.pixels.w as f64, layer.pixels.h as f64);
    // One given side keeps the proportions.
    let size = match (w, h) {
        (0, 0) => (old.0 * scale.0 as f64 / 100.0, old.1 * scale.1 as f64 / 100.0),
        (w, 0) => (w as f64, old.1 * w as f64 / old.0),
        (0, h) => (old.0 * h as f64 / old.1, h as f64),
        (w, h) => (w as f64, h as f64),
    };
    let size = (size.0.round().max(1.0), size.1.round().max(1.0));
    if size.0 > MAX_DIM as f64 || size.1 > MAX_DIM as f64 {
        return Err(format!("The new size is {}x{}. Each side can have {MAX_DIM} pixels.", size.0, size.1));
    }
    let changed = edit_active(session, "Resize Layer", Domain::Native, |p, _| Ok(resample::resize(p, size.0 as usize, size.1 as usize, kernel)))?;
    Ok(report(session, changed))
}

fn rotate(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let kernel = Kernel::from_name(p.str_or("filter", "bicubic")?)?;
    let angle = p.f32("angle", 90.0, -360.0..=360.0)? as f64;
    let changed = edit_active(session, "Rotate Layer", Domain::Native, |p, _| {
        let (w, h) = resample::rotated_size(p.w, p.h, angle);
        if w > MAX_DIM as usize || h > MAX_DIM as usize {
            return Err(format!("The rotated layer needs {w}x{h} pixels. Each side can have {MAX_DIM}."));
        }
        Ok(resample::rotate(p, angle, w, h, kernel))
    })?;
    Ok(report(session, changed))
}
