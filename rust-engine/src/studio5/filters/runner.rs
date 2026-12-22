//! Runs a filter on the active layer, on its mask, on a channel or on the selection.
//!
//! One run has three steps, so that the UI can do the slow step on another thread:
//! [`Job::prepare`] reads the session, [`Job::compute`] runs the filter without the session,
//! and [`Output::commit`] writes the result as one undo step. [`run`] does all three steps.
//!
//! The runner gives a filter only the pixels that it needs: the changed area with a margin of
//! the reach of the filter. [`preview`] uses the same code for a part of the canvas at a
//! smaller scale.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32};

use rayon::prelude::*;
use serde_json::{Value, json};

use super::registry::{FilterContext, FilterSpec, Frame, MapRequest, PROGRESS_DONE, Reach, Scope, Values, Window};
use super::{Fade, LastFilter, gallery};
use crate::rt_core::color::{BitDepth, BlendMode, PixelFormat, Rgba8, blend_rgba8};
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::geom::{MAX_DIM, Rect};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::deep::{self, DeepBuffer};
use crate::studio5::edit::{edit_active, mix};
use crate::studio5::params::{ParamKind, Params};

/// The parameters of the runner. Each filter accepts them in addition to its own parameters.
pub const RUNNER_KEYS: &[&str] = &["target", "edgeMode", "extendBounds", "filterMask", "filterMaskInvert", "seed", "direct"];

/// The source of the texture `Loaded`, with the same names as in the filter gallery command.
const TEXTURE_KEYS: &[&str] = &["textureLayer", "texturePath"];

/// A layer can grow this far outside the canvas, so that a soft edge stays when the user
/// moves the layer.
const OUTSIDE_CANVAS: i64 = 256;

/// Above this number of pixels, a filter with a short reach works on bands of the image, so
/// that the memory for the float pixels stays small.
const BAND_PIXELS: i64 = 24_000_000;

/// The connection to a slow filter that runs on another thread.
#[derive(Clone, Copy, Default)]
pub struct Control<'a> {
    /// Set it to true to stop the filter. The document does not change then.
    pub cancel: Option<&'a AtomicBool>,
    /// The progress from 0 to [`PROGRESS_DONE`].
    pub progress: Option<&'a AtomicU32>,
}

/// What a filter changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The pixels of the active layer.
    Layer,
    /// One color channel of the active layer: 0 red, 1 green, 2 blue.
    Channel(usize),
    /// The transparency of the active layer.
    Transparency,
    LayerMask,
    Selection,
    /// A saved selection, by its number from 0.
    Alpha(usize),
}

impl Target {
    pub fn name(self) -> String {
        match self {
            Target::Layer => "layer".into(),
            Target::Channel(c) => ["red", "green", "blue"][c].into(),
            Target::Transparency => "transparency".into(),
            Target::LayerMask => "mask".into(),
            Target::Selection => "selection".into(),
            Target::Alpha(i) => format!("alpha:{i}"),
        }
    }

    /// True when the target is a part of the layer pixels.
    fn in_layer(self) -> bool {
        matches!(self, Target::Layer | Target::Channel(_) | Target::Transparency)
    }

    /// The pixel that the filter gets. A single channel is a gray image.
    fn view(self, p: [u8; 4]) -> [u8; 4] {
        match self {
            Target::Channel(c) => [p[c], p[c], p[c], p[3]],
            Target::Transparency => [p[3], p[3], p[3], 255],
            _ => p,
        }
    }

    /// The new pixel of the target from the old pixel and the filter result.
    fn apply(self, old: [u8; 4], new: [u8; 4], keep_alpha: bool) -> [u8; 4] {
        match self {
            // A pixel that keeps its alpha also keeps its color when the filter has none.
            Target::Layer if keep_alpha => {
                if old[3] == 0 || new[3] == 0 {
                    old
                } else {
                    [new[0], new[1], new[2], old[3]]
                }
            }
            Target::Layer => new,
            Target::Channel(c) => {
                let mut p = old;
                if new[3] > 0 {
                    p[c] = gray(new);
                }
                p
            }
            Target::Transparency => [old[0], old[1], old[2], gray(new)],
            _ => {
                let v = gray(new);
                [v, v, v, 255]
            }
        }
    }
}

/// The gray value of a filter result over black.
fn gray(p: [u8; 4]) -> u8 {
    let v = if p[0] == p[1] && p[1] == p[2] { p[0] as u32 } else { (p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114 + 500) / 1000 };
    ((v * p[3] as u32 + 127) / 255) as u8
}

/// A rectangle in document pixels or in preview pixels. `x1` and `y1` are not part of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Area {
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
}

impl Area {
    fn new(x: i64, y: i64, w: i64, h: i64) -> Self {
        Self { x0: x, y0: y, x1: x + w, y1: y + h }
    }
    fn w(&self) -> i64 {
        self.x1 - self.x0
    }
    fn h(&self) -> i64 {
        self.y1 - self.y0
    }
    fn is_empty(&self) -> bool {
        self.w() <= 0 || self.h() <= 0
    }
    fn and(&self, o: Area) -> Area {
        Area { x0: self.x0.max(o.x0), y0: self.y0.max(o.y0), x1: self.x1.min(o.x1), y1: self.y1.min(o.y1) }
    }
    /// The smallest rectangle with both areas.
    fn or(&self, o: Area) -> Area {
        if o.is_empty() {
            return *self;
        }
        Area { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }
    fn grow(&self, m: i64) -> Area {
        Area { x0: self.x0 - m, y0: self.y0 - m, x1: self.x1 + m, y1: self.y1 + m }
    }
    fn json(&self) -> Value {
        json!([self.x0, self.y0, self.w().max(0), self.h().max(0)])
    }
}

/// The pixel grid of a run. Grid pixel (0, 0) starts at the document position `(x, y)`.
#[derive(Clone, Copy)]
struct Grid {
    x: f64,
    y: f64,
    scale: f64,
}

impl Grid {
    const DOCUMENT: Grid = Grid { x: 0.0, y: 0.0, scale: 1.0 };

    /// The grid pixels that touch an area of the document.
    fn area(&self, a: Area) -> Area {
        if self.scale == 1.0 {
            let (x, y) = (self.x as i64, self.y as i64);
            return Area { x0: a.x0 - x, y0: a.y0 - y, x1: a.x1 - x, y1: a.y1 - y };
        }
        let f = |v: i64, o: f64| (v as f64 - o) * self.scale;
        Area {
            x0: (f(a.x0, self.x) + 1e-6).floor() as i64,
            y0: (f(a.y0, self.y) + 1e-6).floor() as i64,
            x1: (f(a.x1, self.x) - 1e-6).ceil() as i64,
            y1: (f(a.y1, self.y) - 1e-6).ceil() as i64,
        }
    }

    /// The document pixels that one grid pixel covers, with their weights, for each grid
    /// pixel from `a` to `b`. `start` and `n` are the position and the length of the source.
    fn cover(&self, origin: f64, a: i64, b: i64, start: i64, n: usize, repeat: [bool; 2]) -> Vec<Vec<(usize, f32)>> {
        let size = 1.0 / self.scale;
        (a..b)
            .map(|i| {
                let lo = origin + i as f64 * size - start as f64;
                let hi = lo + size;
                let mut list: Vec<(usize, f32)> = Vec::new();
                let mut p = lo.floor() as i64;
                while (p as f64) < hi {
                    let w = ((hi.min(p as f64 + 1.0) - lo.max(p as f64)) / size) as f32;
                    let at = if p < 0 {
                        repeat[0].then_some(0)
                    } else if p >= n as i64 {
                        repeat[1].then_some(n - 1)
                    } else {
                        Some(p as usize)
                    };
                    match (at, list.last_mut()) {
                        (Some(q), Some(l)) if l.0 == q => l.1 += w,
                        (Some(q), _) if w > 1e-6 => list.push((q, w)),
                        _ => {}
                    }
                    p += 1;
                }
                list
            })
            .collect()
    }
}

/// Reads an area of an image. Pixels outside the image have the value 0. `x` and `y` are the
/// document position of the image.
fn crop<T: Copy + Default + Send + Sync, const N: usize>(src: &[T], w: usize, x: i64, y: i64, a: Area) -> Vec<T> {
    let (aw, ah) = (a.w() as usize, a.h() as usize);
    let h = src.len() / (w * N);
    let mut out = vec![T::default(); aw * ah * N];
    let (x0, x1) = (a.x0.max(x), a.x1.min(x + w as i64));
    if x0 < x1 {
        out.par_chunks_mut(aw * N).enumerate().for_each(|(j, row)| {
            let sy = a.y0 + j as i64 - y;
            if (0..h as i64).contains(&sy) {
                let s = (sy as usize * w + (x0 - x) as usize) * N;
                let n = (x1 - x0) as usize * N;
                row[(x0 - a.x0) as usize * N..][..n].copy_from_slice(&src[s..s + n]);
            }
        });
    }
    out
}

/// Reads an area of the grid from an 8-bit image. A smaller scale averages the pixels.
/// `repeat` names the sides (left, top, right, bottom) that repeat the edge pixels.
fn read_rgba(src: &Surface, x: i64, y: i64, grid: &Grid, a: Area, repeat: [bool; 4]) -> Vec<u8> {
    if grid.scale == 1.0 {
        return crop::<u8, 4>(&src.data, src.w as usize, x - grid.x as i64, y - grid.y as i64, a);
    }
    let (w, aw) = (src.w as usize, a.w() as usize);
    let cols = grid.cover(grid.x, a.x0, a.x1, x, w, [repeat[0], repeat[2]]);
    let rows = grid.cover(grid.y, a.y0, a.y1, y, src.h as usize, [repeat[1], repeat[3]]);
    let mut out = vec![0u8; aw * rows.len() * 4];
    out.par_chunks_mut(aw * 4).zip(&rows).for_each(|(o, list)| {
        let mut sum = vec![[0.0f32; 4]; aw];
        for &(sy, wy) in list {
            let row = &src.data[sy * w * 4..(sy + 1) * w * 4];
            for (s, list) in sum.iter_mut().zip(&cols) {
                for &(sx, wx) in list {
                    let p = &row[sx * 4..sx * 4 + 4];
                    let k = wx * wy * p[3] as f32;
                    s[0] += p[0] as f32 * k;
                    s[1] += p[1] as f32 * k;
                    s[2] += p[2] as f32 * k;
                    s[3] += k;
                }
            }
        }
        for (o, s) in o.chunks_exact_mut(4).zip(&sum) {
            let alpha = (s[3] + 0.5) as u8;
            if alpha > 0 {
                let c = |v: f32| (v / s[3] + 0.5) as u8;
                o.copy_from_slice(&[c(s[0]), c(s[1]), c(s[2]), alpha]);
            }
        }
    });
    out
}

/// Reads an area of the grid from a mask in document coordinates.
fn read_mask(src: &Mask8, grid: &Grid, a: Area) -> Vec<u8> {
    if grid.scale == 1.0 {
        return crop::<u8, 1>(&src.data, src.w as usize, -grid.x as i64, -grid.y as i64, a);
    }
    let (w, aw) = (src.w as usize, a.w() as usize);
    let cols = grid.cover(grid.x, a.x0, a.x1, 0, w, [true; 2]);
    let rows = grid.cover(grid.y, a.y0, a.y1, 0, src.h as usize, [true; 2]);
    let mut out = vec![0u8; aw * rows.len()];
    out.par_chunks_mut(aw).zip(&rows).for_each(|(o, list)| {
        for (o, cols) in o.iter_mut().zip(&cols) {
            let mut sum = 0.0f32;
            for &(sy, wy) in list {
                for &(sx, wx) in cols {
                    sum += src.data[sy * w + sx] as f32 * wx * wy;
                }
            }
            *o = (sum + 0.5) as u8;
        }
    });
    out
}

fn surface(w: i64, h: i64, data: Vec<u8>) -> Surface {
    Surface { w: w as u32, h: h as u32, fmt: PixelFormat::rgba8(), data }
}

/// A gray image from mask values.
fn gray_surface(w: i64, h: i64, mask: &[u8]) -> Surface {
    let mut data = vec![255u8; mask.len() * 4];
    data.par_chunks_mut(1 << 16).zip(mask.par_chunks(1 << 14)).for_each(|(out, mask)| {
        for (p, v) in out.chunks_exact_mut(4).zip(mask) {
            p[..3].fill(*v);
        }
    });
    surface(w, h, data)
}

fn px4(p: &[u8]) -> [u8; 4] {
    [p[0], p[1], p[2], p[3]]
}

fn rgba(p: [u8; 4]) -> Rgba8 {
    Rgba8::new(p[0], p[1], p[2], p[3])
}

fn blend(old: [u8; 4], new: [u8; 4], weight: u8) -> [u8; 4] {
    let c = mix(rgba(old), rgba(new), weight);
    [c.r, c.g, c.b, c.a]
}

/// A number that changes when the pixels change.
fn fingerprint(data: &[u8]) -> u64 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let step = |h: u64, v: u64| (h ^ v).wrapping_mul(K).rotate_left(29);
    data.par_chunks(1 << 20)
        .map(|c| {
            let mut words = c.chunks_exact(8);
            let mut h = K;
            for w in &mut words {
                h = step(h, u64::from_le_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]]));
            }
            words.remainder().iter().fold(h, |h, &b| step(h, b as u64))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .fold(data.len() as u64, step)
}

/// The linear light value of an sRGB value.
fn to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// The 8-bit copy of pixels with 32-bit channels.
fn eight_bit(px: &[f32], linear: bool) -> Vec<u8> {
    let mut out = vec![0u8; px.len()];
    out.par_chunks_mut(4096).zip(px.par_chunks(4096)).for_each(|(o, i)| {
        for (o, i) in o.chunks_exact_mut(4).zip(i.chunks_exact(4)) {
            for c in 0..3 {
                o[c] = if linear { deep::pixels::linear_to_8(i[c]) } else { (i[c] * 255.0 + 0.5) as u8 };
            }
            o[3] = (i[3] * 255.0 + 0.5) as u8;
        }
    });
    out
}

/// Whether a filter uses the texture `Loaded`, which needs an image from the document or from
/// a file.
fn loads_texture(spec: &FilterSpec, values: &Values) -> bool {
    spec.params.iter().any(|p| match &p.kind {
        ParamKind::Choice { options, .. } => options.get(values.choice(p.key)) == Some(&"Loaded"),
        _ => false,
    })
}

/// The options of one run that do not depend on the filter.
struct Options {
    target: Target,
    /// `None` means automatic: repeat the edge pixels where the layer reaches the canvas edge.
    repeat: Option<bool>,
    extend: bool,
    seed: u32,
}

/// Finds the target of a filter from the parameter `target`.
fn target_of(session: &StudioSession, params: &Value) -> Result<Target, String> {
    let layer = session.doc.layers.get(session.active_layer_idx()).ok_or("The document has no layer")?;
    let name = Params(params).str_or("target", "auto")?;
    let target = match name {
        "auto" if layer.has_pixels => Target::Layer,
        // These layers show their effect through a mask, so the filter changes the mask.
        "auto" if matches!(layer.kind, LayerKind::Adjustment | LayerKind::Fill | LayerKind::Group) => Target::LayerMask,
        "auto" | "layer" => Target::Layer,
        "red" => Target::Channel(0),
        "green" => Target::Channel(1),
        "blue" => Target::Channel(2),
        "transparency" => Target::Transparency,
        "mask" | "layerMask" => Target::LayerMask,
        "selection" => Target::Selection,
        _ => match name.strip_prefix("alpha:") {
            Some(n) => Target::Alpha(alpha_index(session, n)?),
            None => {
                return Err("`target` must be one of: auto, layer, red, green, blue, transparency, mask, selection, alpha:<number or name>".into());
            }
        },
    };
    if target.in_layer() && !layer.has_pixels {
        return Err("The active layer has no pixels. Select a pixel layer or rasterize this layer.".into());
    }
    if target == Target::Selection && !session.doc.has_selection {
        return Err("There is no selection to filter".into());
    }
    check_locks(layer, target)?;
    Ok(target)
}

fn check_locks(layer: &Layer, target: Target) -> Result<(), String> {
    let f = &layer.flags;
    let locked = match target {
        Target::Selection | Target::Alpha(_) => false,
        Target::LayerMask => f.locked_all,
        Target::Transparency => f.locked_all || f.locked_pixels || f.alpha_lock,
        _ => f.locked_all || f.locked_pixels,
    };
    if locked { Err("The active layer is locked".into()) } else { Ok(()) }
}

/// Finds a saved selection by its number from 0 or by its name.
fn alpha_index(session: &StudioSession, name: &str) -> Result<usize, String> {
    let list = &session.alpha_channels;
    let i = list.iter().position(|c| c.name == name).or_else(|| name.parse().ok().filter(|i| *i < list.len()));
    let i = i.ok_or_else(|| format!("There is no alpha channel `{name}`. The document has {}.", list.len()))?;
    if list[i].mask.w != session.doc.w || list[i].mask.h != session.doc.h {
        return Err(format!("The alpha channel `{name}` does not have the size of the document"));
    }
    Ok(i)
}

/// The mask of a layer in document coordinates. A layer without a mask has a white one.
fn layer_mask<'a>(session: &'a StudioSession, layer: &'a Layer) -> Cow<'a, Mask8> {
    if layer.has_mask && layer.mask.w == session.doc.w && layer.mask.h == session.doc.h {
        Cow::Borrowed(&layer.mask)
    } else {
        Cow::Owned(Mask8::new(session.doc.w, session.doc.h, 255))
    }
}

/// The second image of a filter.
enum MapData<'a> {
    None,
    Layer(Cow<'a, Surface>),
    Mask(Cow<'a, Mask8>),
    Transparency,
}

/// The pixels of a target with their position in the document.
enum Pixels<'a> {
    Layer(Cow<'a, Surface>),
    Mask(Cow<'a, Mask8>),
}

/// One run of a filter with all data that it reads.
pub struct Job<'a> {
    spec: &'static FilterSpec,
    values: Values,
    params: Value,
    ignored: Vec<String>,
    options: Options,
    layer: u32,
    keep_alpha: bool,
    pixels: Pixels<'a>,
    deep: Option<DeepBuffer>,
    /// The document area of the pixels.
    bounds: Area,
    canvas: Area,
    selection: Option<(Cow<'a, Mask8>, Area)>,
    filter_mask: Option<Cow<'a, Mask8>>,
    map: MapData<'a>,
    foreground: Rgba8,
    background: Rgba8,
    linear: bool,
    fingerprint: Option<u64>,
}

/// The document area with selected pixels.
fn mask_bounds(m: &Mask8) -> Area {
    let w = m.w as usize;
    let rows: Vec<Option<(usize, usize)>> =
        m.data.par_chunks(w).map(|r| Some((r.iter().position(|v| *v > 0)?, r.iter().rposition(|v| *v > 0)?))).collect();
    let mut a = Area { x0: 0, y0: 0, x1: 0, y1: 0 };
    for (y, r) in rows.iter().enumerate() {
        if let Some((x0, x1)) = r {
            let row = Area::new(*x0 as i64, y as i64, (x1 - x0 + 1) as i64, 1);
            a = if a.is_empty() { row } else { a.or(row) };
        }
    }
    a
}

impl<'a> Job<'a> {
    /// Reads everything that the filter needs. The session does not change.
    pub fn prepare(session: &'a StudioSession, spec: &'static FilterSpec, params: &Value) -> Result<Job<'a>, String> {
        if !(params.is_object() || params.is_null()) {
            return Err("The parameters must be a JSON object".into());
        }
        let values = spec.values(params)?;
        // A filter can have its own parameter with the name of a runner parameter.
        let own = |key: &str| spec.params.iter().any(|p| p.key == key);
        let mut common = params.clone();
        for key in RUNNER_KEYS.iter().filter(|k| own(k) && **k != "seed") {
            common[*key] = Value::Null;
        }
        let p = Params(&common);
        let options = Options {
            target: target_of(session, &common)?,
            repeat: match p.str_or("edgeMode", "auto")? {
                "auto" => None,
                "repeat" => Some(true),
                "transparent" => Some(false),
                _ => return Err("`edgeMode` must be one of: auto, repeat, transparent".into()),
            },
            extend: p.bool("extendBounds", true)?,
            seed: if own("seed") { 1 } else { p.u32("seed", 1, 0..=u32::MAX)? },
        };
        let traits = spec.traits();
        let texture = loads_texture(spec, &values);
        let known = |k: &str| {
            own(k)
                || RUNNER_KEYS.contains(&k)
                || (texture && TEXTURE_KEYS.contains(&k))
                || traits.lists.contains(&k)
                || traits.aliases.iter().any(|a| a.old == k)
        };
        let ignored = params.as_object().into_iter().flatten().map(|(k, _)| k.clone()).filter(|k| !known(k)).collect();

        let doc = &session.doc;
        let canvas = Area::new(0, 0, doc.w as i64, doc.h as i64);
        let layer = &doc.layers[session.active_layer_idx()];
        let target = options.target;
        let (pixels, bounds) = match target {
            Target::LayerMask => (Pixels::Mask(layer_mask(session, layer)), canvas),
            Target::Selection => (Pixels::Mask(Cow::Borrowed(&doc.selection)), canvas),
            Target::Alpha(i) => (Pixels::Mask(Cow::Borrowed(&session.alpha_channels[i].mask)), canvas),
            _ => {
                let s = &layer.pixels;
                (Pixels::Layer(Cow::Borrowed(s)), Area::new(layer.offset_x as i64, layer.offset_y as i64, s.w as i64, s.h as i64))
            }
        };
        let selection = (doc.has_selection && target != Target::Selection).then(|| (Cow::Borrowed(&doc.selection), mask_bounds(&doc.selection)));
        let mut filter_mask = match p.str("filterMask")? {
            None | Some("none") => None,
            Some("layerMask") if layer.has_mask => Some(layer_mask(session, layer)),
            Some("layerMask") => return Err("The active layer has no mask to use as a filter mask".into()),
            Some(n) => match n.strip_prefix("alpha:") {
                Some(n) => Some(Cow::Borrowed(&session.alpha_channels[alpha_index(session, n)?].mask)),
                None => return Err("`filterMask` must be one of: none, layerMask, alpha:<number or name>".into()),
            },
        };
        if p.bool("filterMaskInvert", false)? {
            filter_mask = filter_mask.map(|m| {
                let mut m = m.into_owned();
                m.data.iter_mut().for_each(|v| *v = 255 - *v);
                Cow::Owned(m)
            });
        }
        let map = match (traits.map)(&values) {
            // Without a source, the texture is the next pixel layer below, as for a displacement map.
            MapRequest::None if texture => match gallery::stack::texture_source(session, &p)? {
                Some(s) => MapData::Layer(Cow::Owned(s)),
                None => map_layer(session, 0)?.map_or(MapData::None, |s| MapData::Layer(Cow::Borrowed(s))),
            },
            MapRequest::None => MapData::None,
            MapRequest::Selection => selection.as_ref().map_or(MapData::None, |s| MapData::Mask(s.0.clone())),
            MapRequest::Transparency => MapData::Transparency,
            MapRequest::LayerMask => MapData::Mask(layer_mask(session, layer)),
            MapRequest::AlphaChannel(i) => MapData::Mask(Cow::Borrowed(&session.alpha_channels[alpha_index(session, &i.to_string())?].mask)),
            MapRequest::Layer(id) => map_layer(session, id)?.map_or(MapData::None, |s| MapData::Layer(Cow::Borrowed(s))),
        };
        Ok(Job {
            spec,
            params: values.to_json(spec.params),
            values,
            ignored,
            keep_alpha: target == Target::Layer && layer.flags.alpha_lock,
            deep: if target.in_layer() { deep::resolve(session, layer.id) } else { None },
            options,
            layer: layer.id,
            pixels,
            bounds,
            canvas,
            selection,
            filter_mask,
            map,
            foreground: session.foreground,
            background: session.background,
            linear: matches!(deep::depth_of(session), BitDepth::F16 | BitDepth::F32),
            fingerprint: None,
        })
    }

    /// Copies all data, so that the job does not borrow from the session. Then
    /// [`Job::compute`] can run on another thread while the session stays usable.
    pub fn into_owned(self) -> Job<'static> {
        let mask = |m: Cow<Mask8>| Cow::Owned(m.into_owned());
        let fingerprint = Some(match &self.pixels {
            Pixels::Layer(s) => fingerprint(&s.data),
            Pixels::Mask(m) => fingerprint(&m.data),
        });
        Job {
            spec: self.spec,
            values: self.values,
            params: self.params,
            ignored: self.ignored,
            options: self.options,
            layer: self.layer,
            keep_alpha: self.keep_alpha,
            pixels: match self.pixels {
                Pixels::Layer(s) => Pixels::Layer(Cow::Owned(s.into_owned())),
                Pixels::Mask(m) => Pixels::Mask(mask(m)),
            },
            deep: self.deep,
            bounds: self.bounds,
            canvas: self.canvas,
            selection: self.selection.map(|(m, a)| (mask(m), a)),
            filter_mask: self.filter_mask.map(mask),
            map: match self.map {
                MapData::None => MapData::None,
                MapData::Transparency => MapData::Transparency,
                MapData::Layer(s) => MapData::Layer(Cow::Owned(s.into_owned())),
                MapData::Mask(m) => MapData::Mask(mask(m)),
            },
            foreground: self.foreground,
            background: self.background,
            linear: self.linear,
            fingerprint,
        }
    }

    /// The sides of the target that repeat the edge pixels: left, top, right, bottom. The
    /// other sides are transparent.
    fn repeat(&self) -> [bool; 4] {
        if !self.options.target.in_layer() || !self.spec.traits().spreads {
            return [true; 4];
        }
        let (b, c) = (self.bounds, self.canvas);
        match self.options.repeat {
            Some(v) => [v; 4],
            None => [b.x0 <= c.x0, b.y0 <= c.y0, b.x1 >= c.x1, b.y1 >= c.y1],
        }
    }

    /// The document area that can get new pixels. It is larger than the layer when the filter
    /// moves pixels across the edge of the layer.
    fn extended(&self) -> Area {
        let (b, c) = (self.bounds, self.canvas);
        let t = self.spec.traits();
        if self.options.target != Target::Layer || self.keep_alpha || !self.options.extend {
            return b;
        }
        let mut out = b;
        if t.fills {
            out = b.or(c);
        } else if t.spreads {
            let repeat = self.repeat();
            // The distance to the canvas edge on each side.
            let room = [b.x0 - c.x0, b.y0 - c.y0, c.x1 - b.x1, c.y1 - b.y1];
            let by = |i: usize| match ((t.reach)(&self.values), repeat[i]) {
                (_, true) => 0,
                (Reach::Pixels(m), _) => (m as i64).min(room[i].max(0) + OUTSIDE_CANVAS),
                (Reach::Full, _) => room[i].max(0),
            };
            out = Area { x0: b.x0 - by(0), y0: b.y0 - by(1), x1: b.x1 + by(2), y1: b.y1 + by(3) };
        }
        let max = MAX_DIM as i64;
        if out.w() > max {
            (out.x0, out.x1) = (b.x0, b.x1);
        }
        if out.h() > max {
            (out.y0, out.y1) = (b.y0, b.y1);
        }
        out
    }

    /// Runs the filter for the grid pixels in `effect` and returns the new pixels of the
    /// target there, before the selection and the filter mask.
    fn render(&self, grid: &Grid, effect: Area, control: &Control) -> Result<(Vec<u8>, Option<Vec<f32>>), String> {
        let t = self.spec.traits();
        let scaled;
        let values = if grid.scale == 1.0 {
            &self.values
        } else {
            scaled = self.values.scaled(grid.scale as f32);
            &scaled
        };
        let repeat = self.repeat();
        let layer = grid.area(self.bounds);
        let wide = grid.area(self.extended());
        let selected = self.selection.as_ref().map(|s| s.1.and(self.bounds)).filter(|a| !a.is_empty());
        // The area for the geometry, in document pixels.
        let frame = match (t.scope, selected) {
            (Scope::Selection | Scope::SelectionBleed, Some(s)) => s,
            _ if t.fills => self.bounds.or(self.canvas),
            _ => self.bounds,
        };
        // One transparent pixel around the layer is enough, because each filter repeats the
        // pixels at the edge of its image.
        let low = |side: usize, own: i64, grown: i64| if repeat[side] || t.fills { grown } else { grown.min(own - 1) };
        let high = |side: usize, own: i64, grown: i64| if repeat[side] || t.fills { grown } else { grown.max(own + 1) };
        let limits =
            Area { x0: low(0, layer.x0, wide.x0), y0: low(1, layer.y0, wide.y0), x1: high(2, layer.x1, wide.x1), y1: high(3, layer.y1, wide.y1) };
        let input = match (t.scope, selected, (t.reach)(values)) {
            (Scope::Selection, Some(s), _) => grid.area(s),
            (_, _, Reach::Pixels(m)) => effect.grow(m as i64 + 1).and(limits),
            _ => limits,
        };
        let part = effect.and(input);
        let (w, h) = (input.w(), input.h());
        if part.is_empty() || w > 4 * MAX_DIM as i64 || h > 4 * MAX_DIM as i64 {
            return Err("The filter has no pixels to change".into());
        }
        let k = grid.scale;
        let frame = Frame {
            x: (grid.x + input.x0 as f64 / k - frame.x0 as f64) as f32 * k as f32,
            y: (grid.y + input.y0 as f64 / k - frame.y0 as f64) as f32 * k as f32,
            w: (frame.w() as f64 * k) as f32,
            h: (frame.h() as f64 * k) as f32,
        };
        let window = Window {
            x0: (part.x0 - input.x0) as usize,
            y0: (part.y0 - input.y0) as usize,
            x1: (part.x1 - input.x0) as usize,
            y1: (part.y1 - input.y0) as usize,
        };
        let map = match &self.map {
            MapData::None => None,
            MapData::Layer(s) if k == 1.0 => Some(Cow::Borrowed(s.as_ref())),
            MapData::Layer(s) => {
                let a = grid.area(Area::new(grid.x as i64, grid.y as i64, s.w as i64, s.h as i64));
                Some(Cow::Owned(surface(a.w(), a.h(), read_rgba(s, grid.x as i64, grid.y as i64, grid, a, [true; 4]))))
            }
            MapData::Mask(m) => Some(Cow::Owned(gray_surface(w, h, &read_mask(m, grid, input)))),
            MapData::Transparency => match &self.pixels {
                Pixels::Layer(s) => {
                    let px = read_rgba(s, self.bounds.x0, self.bounds.y0, grid, input, repeat);
                    Some(Cow::Owned(gray_surface(w, h, &px.chunks_exact(4).map(|p| p[3]).collect::<Vec<_>>())))
                }
                Pixels::Mask(_) => None,
            },
        };
        let ctx = FilterContext {
            foreground: self.foreground,
            background: self.background,
            seed: self.options.seed,
            map: map.as_deref(),
            frame: Some(frame),
            window: Some(window),
            cancel: control.cancel,
            progress: control.progress,
            hdr: self.linear,
        };
        let target = self.options.target;
        // The part of the filter result that belongs to `effect`. Pixels outside the image of
        // the filter (a selection that is larger than the layer) stay as they are.
        let place = |out: Vec<u8>, full: bool| -> Vec<u8> { if full { out } else { crop::<u8, 4>(&out, w as usize, input.x0, input.y0, effect) } };
        if let (Some(deep), Some(run), 1.0, Target::Layer) = (&self.deep, self.spec.run_deep(), k, target) {
            // `layer` is the position in the grid: a preview can start at any document pixel.
            let src = if input == layer {
                deep.clone()
            } else {
                let data = crop::<f32, 4>(&deep.rgba, deep.w as usize, layer.x0, layer.y0, input);
                DeepBuffer { w: w as u32, h: h as u32, rgba: Arc::new(data) }
            };
            let out = run(&src, values, &ctx)?;
            if (out.w, out.h, out.rgba.len()) != (src.w, src.h, src.rgba.len()) {
                return Err(format!("{} returned an image with a wrong size", self.spec.name()));
            }
            let mut px = if input == effect {
                Arc::try_unwrap(out.rgba).unwrap_or_else(|shared| shared.as_ref().clone())
            } else {
                crop::<f32, 4>(&out.rgba, w as usize, input.x0, input.y0, effect)
            };
            if self.keep_alpha {
                let old = crop::<f32, 4>(&deep.rgba, deep.w as usize, layer.x0, layer.y0, effect);
                px.par_chunks_mut(1 << 14).zip(old.par_chunks(1 << 14)).for_each(|(p, o)| {
                    for (p, o) in p.chunks_exact_mut(4).zip(o.chunks_exact(4)) {
                        if o[3] <= 0.0 || p[3] <= 0.0 { p.copy_from_slice(o) } else { p[3] = o[3] }
                    }
                });
            }
            let top = if self.linear { f32::MAX } else { 1.0 };
            px.par_chunks_mut(1 << 14).for_each(|part| {
                for p in part.chunks_exact_mut(4) {
                    for v in &mut p[..3] {
                        *v = if v.is_finite() { v.clamp(0.0, top) } else { 0.0 };
                    }
                    p[3] = if p[3].is_finite() { p[3].clamp(0.0, 1.0) } else { 0.0 };
                }
            });
            return Ok((eight_bit(&px, self.linear), Some(px)));
        }
        // A filter that reads exactly the layer needs no copy of it.
        let is_layer = k == 1.0 && input == layer;
        let mut src = match &self.pixels {
            Pixels::Layer(s) if is_layer => Cow::Borrowed(s.as_ref()),
            Pixels::Layer(s) => Cow::Owned(surface(w, h, read_rgba(s, self.bounds.x0, self.bounds.y0, grid, input, repeat))),
            Pixels::Mask(m) => Cow::Owned(gray_surface(w, h, &read_mask(m, grid, input))),
        };
        if matches!(target, Target::Channel(_) | Target::Transparency) {
            src.to_mut().data.par_chunks_mut(4).with_min_len(4096).for_each(|p| p.copy_from_slice(&target.view(px4(p))));
        }
        let out = (self.spec.run)(&src, values, &ctx)?;
        if (out.w, out.h, out.data.len()) != (src.w, src.h, src.data.len()) {
            return Err(format!("{} returned an image with a wrong size", self.spec.name()));
        }
        let mut px = place(out.data, input == effect);
        if target != Target::Layer || self.keep_alpha || part != effect {
            let old = self.old(grid, effect);
            let aw = effect.w() as usize;
            px.par_chunks_mut(aw * 4).zip(old.par_chunks(aw * 4)).enumerate().for_each(|(j, (n, o))| {
                let y = effect.y0 + j as i64;
                for (i, (n, o)) in n.chunks_exact_mut(4).zip(o.chunks_exact(4)).enumerate() {
                    let x = effect.x0 + i as i64;
                    let inside = x >= input.x0 && x < input.x1 && y >= input.y0 && y < input.y1;
                    let p = if inside { target.apply(px4(o), px4(n), self.keep_alpha) } else { px4(o) };
                    n.copy_from_slice(&p);
                }
            });
        }
        Ok((px, None))
    }

    /// The old pixels of the target in an area of the grid.
    fn old(&self, grid: &Grid, a: Area) -> Vec<u8> {
        match &self.pixels {
            Pixels::Layer(s) => read_rgba(s, self.bounds.x0, self.bounds.y0, grid, a, self.repeat()),
            Pixels::Mask(m) => gray_surface(a.w(), a.h(), &read_mask(m, grid, a)).data,
        }
    }

    /// The document area that the filter can change.
    fn effect(&self) -> Result<Area, String> {
        let a = self.extended();
        let Some((_, s)) = &self.selection else { return Ok(a) };
        // A filter with the geometry of the selection sees only selected pixels of the layer.
        let e = if self.spec.traits().scope == Scope::Selection { a.and(self.bounds).and(*s) } else { a.and(*s) };
        if e.is_empty() { Err("The selection has no pixels of the active layer".into()) } else { Ok(e) }
    }

    /// The weight of the new pixels in an area of the grid: the selection (if `selection` is
    /// true) times the filter mask. `None` means full weight everywhere.
    fn weight(&self, grid: &Grid, a: Area, selection: bool) -> Option<Vec<u8>> {
        let s = self.selection.as_ref().filter(|_| selection).map(|s| read_mask(&s.0, grid, a));
        let f = self.filter_mask.as_ref().map(|m| read_mask(m, grid, a));
        match (s, f) {
            (Some(mut s), Some(f)) => {
                s.iter_mut().zip(&f).for_each(|(s, f)| *s = ((*s as u32 * *f as u32 + 127) / 255) as u8);
                Some(s)
            }
            (s, f) => s.or(f),
        }
    }

    /// Runs the filter. This is the slow step, and it does not need the session.
    pub fn compute(&self, control: &Control) -> Result<Output, String> {
        self.compute_in_bands(control, BAND_PIXELS)
    }

    /// Like [`Job::compute`], with bands for an image with more than `limit` pixels.
    pub(super) fn compute_in_bands(&self, control: &Control, limit: i64) -> Result<Output, String> {
        let effect = self.effect()?;
        let grid = Grid::DOCUMENT;
        let t = self.spec.traits();
        let reach = match (t.reach)(&self.values) {
            Reach::Pixels(m) if t.scope != Scope::Selection || self.selection.is_none() => Some(m as i64),
            _ => None,
        };
        let band = (limit / 3 / effect.w()).max(64);
        let (px, deep) = match reach {
            Some(m) if effect.w() * effect.h() > limit && m * 2 <= band => {
                let mut y = effect.y0;
                let mut px = Vec::with_capacity((effect.w() * effect.h() * 4) as usize);
                let mut floats: Vec<f32> = Vec::new();
                while y < effect.y1 {
                    let part = Area { y0: y, y1: (y + band).min(effect.y1), ..effect };
                    let (p, d) = self.render(&grid, part, &Control { cancel: control.cancel, progress: None })?;
                    px.extend_from_slice(&p);
                    if let Some(d) = d {
                        floats.extend_from_slice(&d);
                    }
                    y = part.y1;
                    if let Some(p) = control.progress {
                        let done = (y - effect.y0) as u64 * PROGRESS_DONE as u64 / effect.h() as u64;
                        p.fetch_max(done as u32, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                (px, (!floats.is_empty()).then_some(floats))
            }
            _ => self.render(&grid, effect, control)?,
        };
        if let Some(p) = control.progress {
            p.fetch_max(PROGRESS_DONE, std::sync::atomic::Ordering::Relaxed);
        }
        // A new pixel outside the layer counts only when it is visible.
        let weight = self.weight(&grid, effect, true);
        let mut bounds = self.bounds;
        if effect.and(self.bounds) != effect {
            let w = effect.w() as usize;
            for (j, row) in px.chunks_exact(w * 4).enumerate() {
                let seen = |i: usize| row[i * 4 + 3] > 0 && weight.as_ref().is_none_or(|m| m[j * w + i] > 0);
                if let (Some(a), Some(b)) = ((0..w).position(seen), (0..w).rposition(seen)) {
                    bounds = bounds.or(Area::new(effect.x0 + a as i64, effect.y0 + j as i64, (b - a + 1) as i64, 1));
                }
            }
        }
        Ok(Output {
            spec: self.spec,
            params: self.params.clone(),
            ignored: self.ignored.clone(),
            target: self.options.target,
            layer: self.layer,
            linear: self.linear,
            old_bounds: self.bounds,
            bounds,
            effect,
            px,
            deep,
            mask: self.weight(&grid, effect, false),
            weight,
            fingerprint: self.fingerprint,
        })
    }
}

/// The pixels of the layer that gives the displacement or texture map: a layer id, or 0 for
/// the next pixel layer below the active one.
fn map_layer(session: &StudioSession, id: u32) -> Result<Option<&Surface>, String> {
    let layers = &session.doc.layers;
    if id > 0 {
        let l = layers.iter().find(|l| l.id == id).ok_or_else(|| format!("There is no layer with the id {id} for the map"))?;
        return if l.has_pixels { Ok(Some(&l.pixels)) } else { Err(format!("The layer with the id {id} has no pixels for the map")) };
    }
    Ok(layers[..session.active_layer_idx()].iter().rev().find(|l| l.has_pixels).map(|l| &l.pixels))
}

/// The result of a filter, ready to write.
pub struct Output {
    spec: &'static FilterSpec,
    params: Value,
    ignored: Vec<String>,
    target: Target,
    layer: u32,
    linear: bool,
    old_bounds: Area,
    /// The new area of the layer.
    bounds: Area,
    /// The area of `px`.
    effect: Area,
    px: Vec<u8>,
    deep: Option<Vec<f32>>,
    /// The filter mask alone, and the product of the filter mask and the selection.
    mask: Option<Vec<u8>>,
    weight: Option<Vec<u8>>,
    fingerprint: Option<u64>,
}

impl Output {
    /// Writes the result into the document as one undo step.
    pub fn commit(mut self, session: &mut StudioSession, params: &Value) -> Result<Value, String> {
        let idx = session.active_layer_idx();
        let layer = session.doc.layers.get(idx).filter(|l| l.id == self.layer).ok_or("The active layer changed while the filter ran")?;
        check_locks(layer, self.target)?;
        if self.target == Target::Layer
            && let Some(result) = on_smart_object(session, self.spec, params)
        {
            return result;
        }
        let before = read_target(session, self.target)?;
        if self.fingerprint.is_some_and(|f| f != before.fingerprint()) {
            return Err("The layer changed while the filter ran. Run the filter again.".into());
        }
        let label = self.spec.name();
        let changed = self.changed(&before);
        let fade = session.v5.filters.fade.take();
        let old_deep = if self.target.in_layer() { deep::resolve(session, self.layer) } else { None };
        let exact = self.deep.is_some();
        let result = if self.target.in_layer() {
            let new = (std::mem::take(&mut self.px), self.deep.take());
            self.commit_layer(session, idx, new, old_deep.as_ref())
        } else {
            self.commit_mask(session, idx, &before)
        };
        if let Err(e) = result {
            session.v5.filters.fade = fade;
            return Err(e);
        }
        let after =
            if self.target.in_layer() { fingerprint(&session.doc.layers[idx].pixels.data) } else { read_target(session, self.target)?.fingerprint() };
        let state = &mut session.v5.filters;
        state.last = Some(LastFilter { id: self.spec.id, params: params.clone() });
        state.fade = Some(Fade {
            label,
            layer: self.layer,
            target: self.target,
            before: Arc::new(before),
            before_deep: old_deep.clone(),
            area: [self.effect.x0, self.effect.y0, self.effect.w(), self.effect.h()],
            weight: self.weight.clone().map(Arc::new),
            after,
        });
        let mut out = json!({
            "ok": true,
            "filter": self.spec.id,
            "target": self.target.name(),
            "layer": self.layer,
            "params": self.params,
            "area": self.effect.json(),
            "changedPixels": changed,
            "precision": if exact { "32-bit float" } else { "8-bit" },
        });
        if self.bounds != self.old_bounds {
            out["layerBounds"] = self.bounds.json();
        }
        if !self.ignored.is_empty() {
            out["ignored"] = json!(self.ignored);
        }
        Ok(out)
    }

    #[cfg(test)]
    pub fn differs_by_at_most(&self, o: &Output, limit: u8) -> bool {
        self.effect == o.effect && self.px.len() == o.px.len() && self.px.iter().zip(&o.px).all(|(a, b)| a.abs_diff(*b) <= limit)
    }

    /// The number of pixels with a new value.
    fn changed(&self, before: &Image) -> usize {
        let w = self.effect.w() as usize;
        self.px
            .par_chunks(w * 4)
            .enumerate()
            .map(|(j, row)| {
                let old = before.row(self.effect.x0, self.effect.y0 + j as i64, w);
                (0..w)
                    .filter(|&i| {
                        let k = self.weight.as_ref().map_or(255, |m| m[j * w + i]);
                        let (o, n) = (px4(&old[i * 4..]), px4(&row[i * 4..]));
                        o != n && (o[3] > 0 || n[3] > 0) && blend(o, n, k) != o
                    })
                    .count()
            })
            .sum()
    }

    /// `px` and `deep` are the new pixels of the changed area. When this area is the complete
    /// layer and has full weight, they become the layer without a copy.
    fn commit_layer(
        &self,
        session: &mut StudioSession,
        idx: usize,
        (px, deep): (Vec<u8>, Option<Vec<f32>>),
        old_deep: Option<&DeepBuffer>,
    ) -> Result<(), String> {
        let (b, old, e) = (self.bounds, self.old_bounds, self.effect);
        let same = b == old;
        // For the same size, `edit_active` applies the selection.
        let weight = if same { &self.mask } else { &self.weight };
        // The 8-bit pixels from before show what an 8-bit filter changed.
        let mut was = Vec::new();
        let compare = old_deep.is_some() && deep.is_none();
        edit_active(session, self.spec.name(), |s| {
            if e == b && weight.is_none() && !compare {
                return Ok(surface(b.w(), b.h(), px));
            }
            let mut new = if same { s.clone_surface() } else { surface(b.w(), b.h(), crop::<u8, 4>(&s.data, s.w as usize, old.x0, old.y0, b)) };
            if compare {
                was = new.data.clone();
            }
            merge(&mut new.data, b, &px, e, weight.as_deref(), |o, n, k| blend(px4(o), px4(n), k));
            Ok(new)
        })?;
        if !same {
            let l = &mut session.doc.layers[idx];
            (l.offset_x, l.offset_y) = (b.x0 as i32, b.y0 as i32);
        }
        if let Some(d) = old_deep {
            let from = || if same { d.rgba.to_vec() } else { crop::<f32, 4>(&d.rgba, d.w as usize, old.x0, old.y0, b) };
            let new = match deep {
                Some(px) if e == b && self.weight.is_none() => px,
                Some(px) => {
                    let mut new = from();
                    merge(&mut new, b, &px, e, self.weight.as_deref(), blend_deep);
                    new
                }
                None => {
                    let mut new = from();
                    // The filter changed 8 bits. Other pixels keep their exact value.
                    let now = &session.doc.layers[idx].pixels.data;
                    for ((p, n), o) in new.chunks_exact_mut(4).zip(now.chunks_exact(4)).zip(was.chunks_exact(4)) {
                        for c in 0..4 {
                            if n[c] != o[c] {
                                let v = n[c] as f32 / 255.0;
                                p[c] = if self.linear && c < 3 { to_linear(v) } else { v };
                            }
                        }
                    }
                    new
                }
            };
            deep::store(session, self.layer, DeepBuffer { w: b.w() as u32, h: b.h() as u32, rgba: Arc::new(new) })?;
        } else {
            // An 8-bit CMYK, Lab, gray or indexed document cannot show each color. The pixels must be
            // final here, because the data for `fade` describes them.
            deep::sync(session)?;
        }
        Ok(())
    }

    fn commit_mask(&self, session: &mut StudioSession, idx: usize, before: &Image) -> Result<(), String> {
        let mut new = before.pixels.data.clone();
        merge(&mut new, self.old_bounds, &self.px, self.effect, self.weight.as_deref(), |o, n, k| blend(px4(o), px4(n), k));
        session.push_history(self.spec.name());
        write_mask(session, idx, self.target, &new);
        Ok(())
    }
}

/// Writes the pixels of area `a` into an image with the area `b`. `mix(old, new, weight)` gives
/// each result.
fn merge<T: Copy + Send + Sync>(dst: &mut [T], b: Area, px: &[T], a: Area, weight: Option<&[u8]>, mix: impl Fn(&[T], &[T], u8) -> [T; 4] + Sync) {
    let (bw, aw) = (b.w() as usize, a.w() as usize);
    let part = a.and(b);
    if part.is_empty() {
        return;
    }
    dst.par_chunks_mut(bw * 4).enumerate().for_each(|(j, row)| {
        let y = b.y0 + j as i64;
        if y < part.y0 || y >= part.y1 {
            return;
        }
        for x in part.x0..part.x1 {
            let (d, s) = ((x - b.x0) as usize * 4, (y - a.y0) as usize * aw + (x - a.x0) as usize);
            let k = weight.map_or(255, |m| m[s]);
            let o = &mut row[d..d + 4];
            let v = mix(o, &px[s * 4..s * 4 + 4], k);
            o.copy_from_slice(&v);
        }
    });
}

fn blend_deep(old: &[f32], new: &[f32], weight: u8) -> [f32; 4] {
    if weight == 255 {
        return [new[0], new[1], new[2], new[3]];
    }
    let t = weight as f32 / 255.0;
    let (wa, wb) = (old[3] * (1.0 - t), new[3] * t);
    let sum = wa + wb;
    if weight == 0 || sum <= 0.0 {
        return [old[0], old[1], old[2], if weight == 0 { old[3] } else { 0.0 }];
    }
    let c = |i: usize| (old[i] * wa + new[i] * wb) / sum;
    [c(0), c(1), c(2), sum]
}

/// The pixels of a target with their position in the document.
#[derive(Clone)]
pub struct Image {
    pub pixels: Surface,
    pub x: i64,
    pub y: i64,
}

impl Image {
    fn fingerprint(&self) -> u64 {
        fingerprint(&self.pixels.data)
    }

    /// `n` pixels of a row from document position `(x, y)`. Pixels outside are transparent.
    fn row(&self, x: i64, y: i64, n: usize) -> Cow<'_, [u8]> {
        let (u, v, w) = (x - self.x, y - self.y, self.pixels.w as i64);
        if u >= 0 && v >= 0 && u + n as i64 <= w && v < self.pixels.h as i64 {
            let at = (v * w + u) as usize * 4;
            return Cow::Borrowed(&self.pixels.data[at..at + n * 4]);
        }
        Cow::Owned(crop::<u8, 4>(&self.pixels.data, w as usize, self.x, self.y, Area::new(x, y, n as i64, 1)))
    }
}

fn read_target(session: &StudioSession, target: Target) -> Result<Image, String> {
    let layer = session.doc.layers.get(session.active_layer_idx()).ok_or("The document has no layer")?;
    let mask = |m: &Mask8| Image { pixels: gray_surface(m.w as i64, m.h as i64, &m.data), x: 0, y: 0 };
    Ok(match target {
        Target::LayerMask => mask(&layer_mask(session, layer)),
        Target::Selection => mask(&session.doc.selection),
        Target::Alpha(i) => mask(&session.alpha_channels.get(i).ok_or("The alpha channel does not exist any more")?.mask),
        _ => Image { pixels: layer.pixels.clone_surface(), x: layer.offset_x as i64, y: layer.offset_y as i64 },
    })
}

/// Replaces a mask with the red channel of an image that has the size of the document.
fn write_mask(session: &mut StudioSession, idx: usize, target: Target, px: &[u8]) {
    let mask = Mask8 { w: session.doc.w, h: session.doc.h, data: px.chunks_exact(4).map(|p| p[0]).collect() };
    match target {
        Target::Selection => session.doc.selection = mask,
        Target::Alpha(i) => {
            if let Some(c) = session.alpha_channels.get_mut(i) {
                c.mask = mask;
            }
        }
        _ => {
            let l = &mut session.doc.layers[idx];
            l.has_mask = true;
            l.mask = mask;
        }
    }
    session.dirty = true;
}

/// Runs a filter with the locks, the selection and one undo step.
pub fn run(session: &mut StudioSession, spec: &'static FilterSpec, params: &Value) -> Result<Value, String> {
    run_with(session, spec, params, &Control::default())
}

/// Adds the filter to a smart object, so that the source pixels stay. `None` means that the
/// active layer is not a smart object, or that the target is not the image of the layer.
fn on_smart_object(session: &mut StudioSession, spec: &'static FilterSpec, params: &Value) -> Option<Result<Value, String>> {
    let result = crate::studio5::smart::apply_as_smart_filter(session, spec.id, params)?;
    if result.is_ok() {
        let state = &mut session.v5.filters;
        state.last = Some(LastFilter { id: spec.id, params: params.clone() });
        state.fade = None;
    }
    Some(result)
}

/// Like [`run`]. Another thread can cancel the filter and read its progress.
pub fn run_with(session: &mut StudioSession, spec: &'static FilterSpec, params: &Value, control: &Control) -> Result<Value, String> {
    if let Some(result) = on_smart_object(session, spec, params) {
        return result;
    }
    let output = Job::prepare(session, spec, params)?.compute(control)?;
    output.commit(session, params)
}

/// The pixels of the filter target in a part of the canvas, with the filter, without a change
/// of the document.
///
/// `region` has document pixels. `scale` is the size of the result: 0.5 gives half of the
/// pixels on each side. A scale above 1 counts as 1. A mask or a channel gives a gray image.
/// The result does not include the other layers, the layer mask and the layer effects.
pub fn preview(session: &StudioSession, id: &str, params: &Value, region: Rect, scale: f32) -> Result<Surface, String> {
    preview_with(session, id, params, region, scale, &Control::default())
}

pub fn preview_with(session: &StudioSession, id: &str, params: &Value, region: Rect, scale: f32, control: &Control) -> Result<Surface, String> {
    let spec = super::find(id).ok_or_else(|| format!("Unknown filter: {id}"))?;
    if !(scale.is_finite() && scale > 0.0) {
        return Err("The preview scale must be larger than 0".into());
    }
    if region.w == 0 || region.h == 0 || region.w > MAX_DIM || region.h > MAX_DIM || region.x > MAX_DIM || region.y > MAX_DIM {
        return Err("The preview region is empty or too large".into());
    }
    let job = Job::prepare(session, spec, params)?;
    let scale = scale.min(1.0) as f64;
    let grid = Grid { x: region.x as f64, y: region.y as f64, scale };
    let size = |n: u32| ((n as f64 * scale - 1e-6).ceil() as i64).max(1);
    let view = Area::new(0, 0, size(region.w), size(region.h));
    let mut out = job.old(&grid, view);
    let target = job.options.target;
    if matches!(target, Target::Channel(_) | Target::Transparency) {
        out.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&target.view(px4(p))));
    }
    let effect = match job.effect() {
        Ok(e) => grid.area(e).and(view),
        // Nothing to see here: the selection is on another part of the layer.
        Err(_) => return Ok(surface(view.w(), view.h(), out)),
    };
    if !effect.is_empty() {
        let (mut px, _) = job.render(&grid, effect, control)?;
        if matches!(target, Target::Channel(_) | Target::Transparency) {
            px.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&target.view(px4(p))));
        }
        let weight = job.weight(&grid, effect, true);
        merge(&mut out, view, &px, effect, weight.as_deref(), |o, n, k| blend(px4(o), px4(n), k));
    }
    Ok(surface(view.w(), view.h(), out))
}

/// Mixes the result of the last filter with the pixels from before, as one more undo step.
/// `opacity` is a percentage. The function returns an error when the user changed the target
/// after the filter.
pub fn fade(session: &mut StudioSession, opacity: f32, mode: BlendMode) -> Result<Value, String> {
    if !(0.0..=100.0).contains(&opacity) {
        return Err("`opacity` must be between 0 and 100".into());
    }
    let info = session.v5.filters.fade.clone().ok_or("There is no filter to fade")?;
    let stale = || format!("The pixels changed after {}, so it cannot fade", info.label);
    let idx = session.active_layer_idx();
    let layer = session.doc.layers.get(idx).filter(|l| l.id == info.layer).ok_or_else(stale)?;
    check_locks(layer, info.target)?;
    let mut now = read_target(session, info.target).map_err(|_| stale())?;
    if now.fingerprint() != info.after {
        return Err(stale());
    }
    let bounds = Area::new(now.x, now.y, now.pixels.w as i64, now.pixels.h as i64);
    let [x, y, w, h] = info.area;
    let area = Area::new(x, y, w, h).and(bounds);
    let k = (opacity as f64 * 2.55).round() as u8;
    let linear = matches!(deep::depth_of(session), BitDepth::F16 | BitDepth::F32);
    let (b, aw) = (&info.before, w as usize);
    let before_at = |px: i64, py: i64| -> [u8; 4] {
        let (i, j) = (px - b.x, py - b.y);
        if i < 0 || j < 0 || i >= b.pixels.w as i64 || j >= b.pixels.h as i64 {
            return [0; 4];
        }
        px4(&b.pixels.data[(j as usize * b.pixels.w as usize + i as usize) * 4..])
    };
    let weight = |px: i64, py: i64| info.weight.as_ref().map_or(255, |m| m[(py - y) as usize * aw + (px - x) as usize]);
    // Without exact pixels from before (the user changed the bit depth after the filter), the
    // 8-bit result is enough: `deep::resolve` follows it.
    let mut deep = if info.target.in_layer() && info.before_deep.is_some() { deep::resolve(session, info.layer) } else { None };
    let row = bounds.w() as usize * 4;
    now.pixels.data.par_chunks_mut(row).enumerate().for_each(|(j, line)| {
        let py = bounds.y0 + j as i64;
        if py < area.y0 || py >= area.y1 {
            return;
        }
        for px in area.x0..area.x1 {
            let i = (px - bounds.x0) as usize * 4;
            let (old, new) = (before_at(px, py), px4(&line[i..]));
            if weight(px, py) == 0 || old == new {
                continue;
            }
            // The filter result is like a layer above the old pixels, clipped to the selection.
            let mixed = if mode == BlendMode::Normal || new[3] == 0 || old[3] == 0 {
                new
            } else {
                let c =
                    blend_rgba8(mode, Rgba8::new(old[0], old[1], old[2], 255), Rgba8::new(new[0], new[1], new[2], 255), 255, px as u32, py as u32);
                blend(old, [c.r, c.g, c.b, new[3]], weight(px, py))
            };
            line[i..i + 4].copy_from_slice(&blend(old, mixed, k));
        }
    });
    if let (Some(d), Some(old)) = (&mut deep, &info.before_deep) {
        // The float pixels follow with the same weights for the normal mode. Another mode
        // takes the 8-bit result.
        let mut px = d.rgba.to_vec();
        for py in area.y0..area.y1 {
            for at in area.x0..area.x1 {
                if weight(at, py) == 0 {
                    continue;
                }
                let i = ((py - bounds.y0) * bounds.w() + at - bounds.x0) as usize * 4;
                let (u, v) = (at - b.x, py - b.y);
                let inside = u >= 0 && v >= 0 && u < old.w as i64 && v < old.h as i64;
                let from = if inside { (v * old.w as i64 + u) as usize * 4 } else { 0 };
                let was: [f32; 4] = std::array::from_fn(|c| if inside { old.rgba[from + c] } else { 0.0 });
                let new = if mode == BlendMode::Normal {
                    blend_deep(&was, &px[i..i + 4], k)
                } else {
                    let p = &now.pixels.data[i..i + 4];
                    std::array::from_fn(|c| {
                        let v = p[c] as f32 / 255.0;
                        if linear && c < 3 { to_linear(v) } else { v }
                    })
                };
                px[i..i + 4].copy_from_slice(&new);
            }
        }
        d.rgba = Arc::new(px);
    }
    session.push_history(format!("Fade {}", info.label));
    if info.target.in_layer() {
        // The new pixels already include the selection, so `edit_active` must not mix again.
        session.doc.layers[idx].pixels = now.pixels;
        session.dirty = true;
    } else {
        write_mask(session, idx, info.target, &now.pixels.data);
    }
    if let Some(d) = deep {
        deep::store(session, info.layer, d)?;
    }
    session.v5.filters.fade = None;
    Ok(
        json!({"ok": true, "step": info.label, "layerId": info.layer, "filter": info.label, "opacity": opacity, "mode": crate::studio5::blend::name(mode), "target": info.target.name(), "area": area.json()}),
    )
}
