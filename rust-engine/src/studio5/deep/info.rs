//! Image statistics and color samplers for the UI.

use rayon::prelude::*;
use serde_json::{Value, json};

use super::flat::flatten;
use super::native::{Space, gray_of, ink_of, lab_from_linear};
use super::pixels::{Planes, Transfer, decode, encode};
use super::sync::{Version, current};
use super::{depth_of, mode_of};
use crate::rt_core::color::BitDepth;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::params::{ParamSpec, Params, Unit};

const fn command(id: &'static str, label: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu: "Image", shortcut: None, description }
}

pub(super) const COMMANDS: &[CommandSpec] = &[
    command("image.deep.statistics", "Image Statistics", "Measure the histogram, mean, median and clipped pixels of each channel"),
    command("image.deep.sampleColor", "Sample Color Values", "Read the color at a point in RGB, HSB, Lab, CMYK and 32-bit values"),
    command("image.deep.addSampler", "Add Color Sampler", "Keep a point and show its color values"),
    command("image.deep.clearSamplers", "Clear Color Samplers", "Remove one color sampler or all color samplers"),
];

/// The largest number of color samplers.
const MAX_SAMPLERS: usize = 10;

const STATISTICS: &[ParamSpec] =
    &[ParamSpec::choice("source", "Source", &["document", "layer"], 0), ParamSpec::int("bins", "Histogram bins", Unit::None, 256, 65536, 256)];
const SAMPLE: &[ParamSpec] = &[
    ParamSpec::int("x", "X", Unit::Pixels, 0, 16383, 0),
    ParamSpec::int("y", "Y", Unit::Pixels, 0, 16383, 0),
    ParamSpec::int("size", "Sample size", Unit::Pixels, 1, 101, 1),
    ParamSpec::choice("source", "Source", &["document", "layer"], 0),
];
const CLEAR: &[ParamSpec] = &[ParamSpec::int("index", "Sampler (0 = all)", Unit::None, 0, MAX_SAMPLERS as i32, 0)];

pub(super) fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "image.deep.statistics" => STATISTICS,
        "image.deep.sampleColor" | "image.deep.addSampler" => SAMPLE,
        "image.deep.clearSamplers" => CLEAR,
        _ => &[],
    }
}

/// A point that shows its color values in the info panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sampler {
    pub x: u32,
    pub y: u32,
    /// The side of the square that the sampler measures.
    pub size: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelStats {
    pub name: String,
    /// Pixels for equal parts of the range 0..1. In a 32-bit document the positions are
    /// encoded values, so the histogram has the form that the image has on the screen.
    pub histogram: Vec<u64>,
    /// These values use the range 0..1 for black to white. A 32-bit document gives linear
    /// light, and the values can be larger than 1.
    pub min: f32,
    pub max: f32,
    pub mean: f64,
    pub std_dev: f64,
    pub median: f32,
    /// The part of the pixels at or below 0, and at or above 1, in percent.
    pub clipped_low: f64,
    pub clipped_high: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stats {
    pub pixels: usize,
    pub channels: Vec<ChannelStats>,
}

fn version_of(session: &StudioSession, layer: Option<u32>) -> Result<Version, String> {
    match layer {
        None => flatten(session),
        Some(id) => current(session, id)?.ok_or_else(|| format!("The document has no pixel layer with the id {id}")),
    }
}

fn measure(name: String, mut v: Vec<f32>, bins: usize, curved: bool) -> ChannelStats {
    let n = v.len().max(1) as f64;
    // Blocks of a fixed size keep the sum independent of the number of threads.
    let sum = |f: &(dyn Fn(f64) -> f64 + Sync)| {
        v.par_chunks(1 << 14).map(|c| c.iter().map(|x| f(*x as f64)).sum::<f64>()).collect::<Vec<_>>().into_iter().sum::<f64>()
    };
    let mean = sum(&|x| x) / n;
    let std_dev = (sum(&|x| (x - mean) * (x - mean)) / n).sqrt();
    let histogram = v
        .par_chunks(1 << 16)
        .map(|c| {
            let mut h = vec![0u64; bins];
            for x in c {
                let x = if curved { encode(*x) } else { *x };
                h[((x.clamp(0.0, 1.0) as f64 * (bins - 1) as f64) + 0.5) as usize] += 1;
            }
            h
        })
        .reduce(
            || vec![0u64; bins],
            |mut a, b| {
                a.iter_mut().zip(b).for_each(|(a, b)| *a += b);
                a
            },
        );
    let count = |f: fn(&f32) -> bool| v.par_iter().filter(|x| f(x)).count() as f64 * 100.0 / n;
    let (clipped_low, clipped_high) = (count(|x| *x <= 0.0), count(|x| *x >= 1.0));
    let min = v.par_iter().copied().reduce(|| f32::INFINITY, f32::min);
    let max = v.par_iter().copied().reduce(|| f32::NEG_INFINITY, f32::max);
    let (min, max) = if v.is_empty() { (0.0, 0.0) } else { (min, max) };
    let median = if v.is_empty() {
        0.0
    } else {
        let mid = (v.len() - 1) / 2;
        *v.select_nth_unstable_by(mid, f32::total_cmp).1
    };
    ChannelStats { name, histogram, min, max, mean, std_dev, median, clipped_low, clipped_high }
}

/// Measures the document, or one layer. Transparent pixels do not count. With a selection,
/// only pixels count that are selected by more than one half.
///
/// The first channels are the native channels of the document. An indexed or bitmap document
/// gives RGB. The last channel is the luminosity.
pub fn statistics(session: &StudioSession, layer: Option<u32>, bins: usize) -> Result<Stats, String> {
    if !(256..=65536).contains(&bins) {
        return Err(format!("The histogram can have 256 to 65536 bins, but the request has {bins}"));
    }
    let v = version_of(session, layer)?;
    let offset = layer.and_then(|id| session.doc.layers.iter().find(|l| l.id == id)).map_or((0, 0), |l| (l.offset_x as i64, l.offset_y as i64));
    let transfer = Transfer::of(depth_of(session));
    let rgba = v.pixels();
    let native = v.native.as_ref().filter(|n| !matches!(n.space, Space::Indexed | Space::Bitmap | Space::Rgb)).map(|n| (n.space, n.to_planes()));
    let w = rgba.w as usize;
    let doc = &session.doc;
    let used: Vec<usize> = (0..w * rgba.h as usize)
        .into_par_iter()
        .filter(|i| {
            if rgba.rgba[i * 4 + 3] <= 0.0 {
                return false;
            }
            let (x, y) = ((i % w) as i64 + offset.0, (i / w) as i64 + offset.1);
            !doc.has_selection || x >= 0 && y >= 0 && x < doc.w as i64 && y < doc.h as i64 && doc.selection.get(x as u32, y as u32) > 127
        })
        .collect();
    let mut channels = Vec::new();
    match &native {
        Some((space, p)) => {
            let curved = *space == Space::Gray && transfer == Transfer::Linear;
            for (c, name) in super::channel_names(session).into_iter().enumerate().take(p.n - 1) {
                channels.push(measure(name, used.par_iter().map(|i| p.data[i * p.n + c]).collect(), bins, curved));
            }
        }
        None => {
            for (c, name) in ["Red", "Green", "Blue"].into_iter().enumerate() {
                channels.push(measure(name.into(), used.par_iter().map(|i| rgba.rgba[i * 4 + c]).collect(), bins, transfer == Transfer::Linear));
            }
        }
    }
    let luma = used.par_iter().map(|i| gray_of([rgba.rgba[i * 4], rgba.rgba[i * 4 + 1], rgba.rgba[i * 4 + 2]], transfer)).collect();
    channels.push(measure("Luminosity".into(), luma, bins, transfer == Transfer::Linear));
    Ok(Stats { pixels: used.len(), channels })
}

/// The mean color of a square in all color models.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorValues {
    /// Encoded values, 0..1 for black to white.
    pub rgb: [f32; 3],
    /// Linear light. Values above 1 are possible in a 32-bit document.
    pub linear: [f32; 3],
    pub alpha: f32,
    /// Hue in degrees, saturation and brightness in percent.
    pub hsb: [f32; 3],
    /// Lightness 0..100, a and b -128..127, for D50.
    pub lab: [f32; 3],
    /// Ink in percent.
    pub cmyk: [f32; 4],
}

fn hsb([r, g, b]: [f32; 3]) -> [f32; 3] {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let hue = if d <= 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    [hue, if max > 0.0 { d / max * 100.0 } else { 0.0 }, max * 100.0]
}

/// Reads the color around a point of the document. The square can go over the edge of the
/// image. The result is `None` when the square has no pixels with coverage.
pub fn sample_color(session: &StudioSession, layer: Option<u32>, s: Sampler) -> Result<Option<ColorValues>, String> {
    if s.x >= session.doc.w || s.y >= session.doc.h {
        return Err(format!("The point ({}, {}) is outside of the document", s.x, s.y));
    }
    let v = version_of(session, layer)?;
    let offset = layer.and_then(|id| session.doc.layers.iter().find(|l| l.id == id)).map_or((0, 0), |l| (l.offset_x as i64, l.offset_y as i64));
    let transfer = Transfer::of(depth_of(session));
    let rgba = v.pixels();
    let native: Option<Planes> = v.native.as_ref().filter(|n| matches!(n.space, Space::Cmyk | Space::Lab)).map(|n| n.to_planes());
    let half = (s.size.clamp(1, 101) / 2) as i64;
    let (mut sum, mut inks, mut weight) = ([0.0f64; 3], [0.0f64; 4], 0.0f64);
    let mut count = 0.0f64;
    for y in s.y as i64 - half..=s.y as i64 + half {
        for x in s.x as i64 - half..=s.x as i64 + half {
            let (lx, ly) = (x - offset.0, y - offset.1);
            if x < 0
                || y < 0
                || x >= session.doc.w as i64
                || y >= session.doc.h as i64
                || lx < 0
                || ly < 0
                || lx >= rgba.w as i64
                || ly >= rgba.h as i64
            {
                continue;
            }
            count += 1.0;
            let i = ly as usize * rgba.w as usize + lx as usize;
            let a = rgba.rgba[i * 4 + 3] as f64;
            weight += a;
            (0..3).for_each(|c| sum[c] += rgba.rgba[i * 4 + c] as f64 * a);
            if let Some(p) = &native {
                (0..p.n - 1).for_each(|c| inks[c] += p.data[i * p.n + c] as f64 * a);
            }
        }
    }
    if weight <= 0.0 {
        return Ok(None);
    }
    let mean = sum.map(|v| (v / weight) as f32);
    let inks = inks.map(|v| (v / weight) as f32);
    let (rgb, linear) = if transfer == Transfer::Linear { (mean.map(encode), mean) } else { (mean, mean.map(decode)) };
    let shown = rgb.map(|v| v.clamp(0.0, 1.0));
    let space = v.native.as_ref().map(|n| n.space);
    let lab = if space == Some(Space::Lab) { [inks[0] * 100.0, inks[1] * 255.0 - 128.0, inks[2] * 255.0 - 128.0] } else { lab_from_linear(linear) };
    let cmyk = if space == Some(Space::Cmyk) { inks } else { ink_of(session, shown)? };
    Ok(Some(ColorValues { rgb, linear, alpha: (weight / count) as f32, hsb: hsb(shown), lab, cmyk: cmyk.map(|v| v * 100.0) }))
}

fn color_json(s: Sampler, v: &Option<ColorValues>) -> Value {
    let Some(v) = v else { return json!({"x": s.x, "y": s.y, "size": s.size, "empty": true}) };
    let code = |top: f32| v.rgb.map(|v| (v.clamp(0.0, 1.0) * top + 0.5) as u32);
    let c = code(255.0);
    json!({
        "x": s.x, "y": s.y, "size": s.size, "rgb": c, "rgb16": code(65535.0), "hex": format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]),
        "hsb": v.hsb, "lab": v.lab, "cmyk": v.cmyk, "linear": v.linear, "alpha": v.alpha,
    })
}

fn source(session: &StudioSession, p: Params) -> Result<Option<u32>, String> {
    match p.str_or("source", "document")? {
        "document" => Ok(None),
        "layer" => session.doc.layers.get(session.active_layer_idx()).map(|l| Some(l.id)).ok_or_else(|| "The document has no layer".into()),
        _ => Err("`source` must be one of: document, layer".into()),
    }
}

fn point(session: &StudioSession, p: Params) -> Result<Sampler, String> {
    let (w, h) = (session.doc.w.max(1), session.doc.h.max(1));
    Ok(Sampler { x: p.u32("x", w / 2, 0..=w - 1)?, y: p.u32("y", h / 2, 0..=h - 1)?, size: p.u32("size", 1, 1..=101)? })
}

pub(super) fn dispatch(session: &mut StudioSession, id: &str, p: Params) -> Option<Result<Value, String>> {
    Some(match id {
        "image.deep.statistics" => stats_command(session, p),
        "image.deep.sampleColor" => point(session, p).and_then(|s| Ok(color_json(s, &sample_color(session, source(session, p)?, s)?))),
        "image.deep.addSampler" => add_sampler(session, p),
        "image.deep.clearSamplers" => clear_samplers(session, p),
        _ => return None,
    })
}

fn stats_command(session: &StudioSession, p: Params) -> Result<Value, String> {
    let bins = p.u32("bins", 256, 256..=65536)? as usize;
    let s = statistics(session, source(session, p)?, bins)?;
    let channels: Vec<Value> = s
        .channels
        .iter()
        .map(|c| json!({"name": c.name, "min": c.min, "max": c.max, "mean": c.mean, "stdDev": c.std_dev, "median": c.median, "clippedLowPercent": c.clipped_low, "clippedHighPercent": c.clipped_high, "histogram": c.histogram}))
        .collect();
    let depth = match depth_of(session) {
        BitDepth::U8 => 8,
        BitDepth::U16 => 16,
        _ => 32,
    };
    Ok(json!({"pixels": s.pixels, "depth": depth, "mode": format!("{:?}", mode_of(session)), "channels": channels}))
}

fn add_sampler(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let s = point(session, p)?;
    let values = sample_color(session, source(session, p)?, s)?;
    let list = &mut session.v5.deep.samplers;
    if list.len() >= MAX_SAMPLERS {
        return Err(format!("A document has {MAX_SAMPLERS} color samplers at most"));
    }
    list.push(s);
    let count = list.len();
    let mut r = color_json(s, &values);
    r["index"] = json!(count);
    Ok(r)
}

fn clear_samplers(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let index = p.u32("index", 0, 0..=MAX_SAMPLERS as u32)? as usize;
    let list = &mut session.v5.deep.samplers;
    let before = list.len();
    match index {
        0 => list.clear(),
        i if i <= before => {
            list.remove(i - 1);
        }
        i => return Err(format!("The document has no color sampler {i}")),
    }
    Ok(json!({"removed": before - list.len(), "samplers": list.len()}))
}
