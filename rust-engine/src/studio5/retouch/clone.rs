//! Tools that paint with the pixels of an image: Clone Stamp, History Brush, Pattern Stamp.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::formats_pro::PatternPreset;
use crate::rt_core::color::BlendMode;
use crate::rt_core::compose::composite_document;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::blend::BLEND_MODES;
use crate::studio5::params::{ParamKind, ParamSpec, Params, Unit};

use super::brush::{Dab, RoundBrush, Sample, brush_specs, parse_point};
use super::canvas::{BYTE, Bounds, CLEAR, Image, Plane, Px, SAMPLE_NAMES, SampleFrom, Sampler, Target, add_premul, layer_image, merged, unpremul};
use super::mix::{Rgb, over};
use super::noise::hash01;
use super::stroke::{Effect, EffectTool, Opened, Row, with_target};
use super::{read, specs};

const MODE_COUNT: usize = BLEND_MODES.len() - 1;

/// The modes for painting: all blend modes except Pass Through.
const MODES: [&str; MODE_COUNT] = {
    let mut out = [""; MODE_COUNT];
    let mut i = 0;
    while i < MODE_COUNT {
        out[i] = BLEND_MODES[i + 1].1;
        i += 1;
    }
    out
};
pub const MODE_NAMES: &[&str] = &MODES;

pub fn mode_from_index(i: usize) -> BlendMode {
    BLEND_MODES.get(i + 1).map_or(BlendMode::Normal, |m| m.0)
}

pub const PAINT: [ParamSpec; 2] =
    [ParamSpec::choice("mode", "Mode", MODE_NAMES, 0), ParamSpec::float("opacity", "Opacity", Unit::Percent, 1.0, 100.0, 100.0)];
pub const PLANE: [ParamSpec; 1] = [ParamSpec::choice("target", "Target", &["pixels", "mask"], 0)];
pub const SAMPLE: [ParamSpec; 2] =
    [ParamSpec::choice("sample", "Sample", SAMPLE_NAMES, 0), ParamSpec::bool("ignoreAdjustments", "Ignore Adjustment Layers", false)];

pub const CLONE_SPECS: &[ParamSpec] = specs![
    brush_specs(50.0, 50.0, 25.0),
    PAINT,
    [ParamSpec::bool("aligned", "Aligned", true), ParamSpec::int("slot", "Clone Source (0 = active)", Unit::None, 0, 5, 0)],
    SAMPLE,
    PLANE
];

/// The parameters of a clone source. A key that is not present keeps its value.
pub const SOURCE_SPECS: &[ParamSpec] = &[
    ParamSpec::int("slot", "Clone Source (0 = active)", Unit::None, 0, 5, 0),
    ParamSpec::float("scaleX", "Width", Unit::Percent, 1.0, 1000.0, 100.0),
    ParamSpec::float("scaleY", "Height", Unit::Percent, 1.0, 1000.0, 100.0),
    ParamSpec::float("rotation", "Rotation", Unit::Degrees, -360.0, 360.0, 0.0),
    ParamSpec::bool("flipHorizontal", "Flip Horizontal", false),
    ParamSpec::bool("flipVertical", "Flip Vertical", false),
    ParamSpec::bool("showOverlay", "Show Overlay", true),
    ParamSpec::float("overlayOpacity", "Overlay Opacity", Unit::Percent, 0.0, 100.0, 50.0),
    ParamSpec::bool("overlayClipped", "Clip Overlay to the Brush", true),
    ParamSpec::bool("overlayAutoHide", "Hide Overlay While Painting", false),
    ParamSpec::bool("overlayInvert", "Invert Overlay", false),
    ParamSpec::choice("overlayMode", "Overlay Mode", &["normal", "darken", "lighten", "difference"], 0),
    ParamSpec::bool("reset", "Reset", false),
    ParamSpec::file("path", "Source Image", &["png", "jpg", "jpeg", "webp", "bmp", "tga", "tif", "tiff", "gif", "psd", "rcraft"], false),
];

/// Where a clone source gets its pixels.
#[derive(Clone, Default)]
pub enum SourceImage {
    /// The document. The option `sample` of the tool selects the layers.
    #[default]
    Document,
    /// One layer by its id.
    Layer(u32),
    /// Another image, with its own coordinates.
    External { name: String, pixels: Arc<Surface> },
}

/// The preview of the source pixels under the brush.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlay {
    pub show: bool,
    /// From 0 to 1.
    pub opacity: f32,
    /// Shows the preview only inside the brush tip.
    pub clipped: bool,
    pub auto_hide: bool,
    pub invert: bool,
    pub mode: BlendMode,
}

impl Default for Overlay {
    fn default() -> Self {
        Self { show: true, opacity: 0.5, clipped: true, auto_hide: false, invert: false, mode: BlendMode::Normal }
    }
}

/// One of the five clone sources.
#[derive(Clone)]
pub struct CloneSource {
    pub image: SourceImage,
    /// The position in the source image.
    pub point: Option<(f64, f64)>,
    /// The document position that shows `point`. The first aligned stroke sets it.
    pub anchor: Option<(f64, f64)>,
    /// The size of the painted copy: 1 is the size of the source.
    pub scale: (f32, f32),
    /// Clockwise rotation of the painted copy in degrees.
    pub rotation: f32,
    pub flip: (bool, bool),
    pub overlay: Overlay,
}

impl Default for CloneSource {
    fn default() -> Self {
        Self {
            image: SourceImage::Document,
            point: None,
            anchor: None,
            scale: (1.0, 1.0),
            rotation: 0.0,
            flip: (false, false),
            overlay: Overlay::default(),
        }
    }
}

impl CloneSource {
    /// The affine map from the document to the source image when `anchor` shows `point`.
    pub fn matrix(&self, point: (f64, f64), anchor: (f64, f64)) -> [f64; 6] {
        let (sin, cos) = (self.rotation as f64).to_radians().sin_cos();
        let clean = |v: f64| if (v - v.round()).abs() < 1e-7 { v.round() } else { v };
        let (sin, cos) = (clean(sin), clean(cos));
        let fx = if self.flip.0 { -1.0 } else { 1.0 } / self.scale.0 as f64;
        let fy = if self.flip.1 { -1.0 } else { 1.0 } / self.scale.1 as f64;
        let l = [cos * fx, sin * fx, -sin * fy, cos * fy];
        let mut tx = point.0 - l[0] * anchor.0 - l[1] * anchor.1;
        let mut ty = point.1 - l[2] * anchor.0 - l[3] * anchor.1;
        // Without a change of size, pixel centers go to pixel centers. Then the copy is exact.
        if l.iter().all(|v| v.fract() == 0.0) {
            let snap = |t: f64, a: f64, b: f64| {
                let half = (a + b) * 0.5 - 0.5;
                (t + half).round() - half
            };
            tx = snap(tx, l[0], l[1]);
            ty = snap(ty, l[2], l[3]);
        }
        [l[0], l[1], tx, l[2], l[3], ty]
    }

    pub fn json(&self, slot: usize) -> Value {
        let image = match &self.image {
            SourceImage::Document => json!("document"),
            SourceImage::Layer(id) => json!({"layer": id}),
            SourceImage::External { name, pixels } => json!({"name": name, "w": pixels.w, "h": pixels.h}),
        };
        json!({
            "slot": slot + 1, "image": image,
            "point": self.point.map(|p| json!([p.0, p.1])), "anchor": self.anchor.map(|p| json!([p.0, p.1])),
            "scaleX": self.scale.0 * 100.0, "scaleY": self.scale.1 * 100.0, "rotation": self.rotation,
            "flipHorizontal": self.flip.0, "flipVertical": self.flip.1,
            "overlay": {"show": self.overlay.show, "opacity": self.overlay.opacity * 100.0, "clipped": self.overlay.clipped,
                "autoHide": self.overlay.auto_hide, "invert": self.overlay.invert, "mode": crate::studio5::blend::name(self.overlay.mode)},
        })
    }
}

/// The slot that the parameters select, from 0 to 4.
fn slot_of(session: &StudioSession, params: &Value) -> Result<usize, String> {
    Ok(match Params(params).u32("slot", 0, 0..=5)? {
        0 => session.v5.retouch.active_source.min(4),
        n => n as usize - 1,
    })
}

/// Applies the source keys of a command to `s`. Keys that are not present keep their value.
fn read_source(session: &StudioSession, params: &Value, mut s: CloneSource) -> Result<CloneSource, String> {
    let p = Params(params);
    let float = |key: &str, now: f32| -> Result<f32, String> {
        match SOURCE_SPECS.iter().find(|s| s.key == key).map(|s| s.kind) {
            Some(ParamKind::Float { min, max, .. }) => p.f32(key, now, min..=max),
            _ => Ok(now),
        }
    };
    if p.bool("reset", false)? {
        s = CloneSource::default();
    }
    s.scale = (float("scaleX", s.scale.0 * 100.0)? / 100.0, float("scaleY", s.scale.1 * 100.0)? / 100.0);
    s.rotation = float("rotation", s.rotation)?;
    s.flip = (p.bool("flipHorizontal", s.flip.0)?, p.bool("flipVertical", s.flip.1)?);
    s.overlay.show = p.bool("showOverlay", s.overlay.show)?;
    s.overlay.opacity = float("overlayOpacity", s.overlay.opacity * 100.0)? / 100.0;
    s.overlay.clipped = p.bool("overlayClipped", s.overlay.clipped)?;
    s.overlay.auto_hide = p.bool("overlayAutoHide", s.overlay.auto_hide)?;
    s.overlay.invert = p.bool("overlayInvert", s.overlay.invert)?;
    if let Some(m) = p.str("overlayMode")? {
        s.overlay.mode = match m {
            "normal" => BlendMode::Normal,
            "darken" => BlendMode::Darken,
            "lighten" => BlendMode::Lighten,
            "difference" => BlendMode::Difference,
            _ => return Err("`overlayMode` must be one of: normal, darken, lighten, difference".into()),
        };
    }
    let new_image = if let Some(path) = p.str("path")? {
        let bytes = session.io.read(path)?;
        let name = std::path::Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("image").to_string();
        let doc = crate::codecs_io::open_document_bytes(&bytes, &name)?;
        Some(SourceImage::External { name, pixels: Arc::new(composite_document(&doc)) })
    } else if p.has("sourceLayer") {
        let id = p.u32("sourceLayer", 0, 0..=i32::MAX as u32)?;
        if id != 0 && layer_image(session, id).is_none() {
            return Err(format!("`sourceLayer`: the document has no layer with the id {id} and pixels"));
        }
        Some(if id == 0 { SourceImage::Document } else { SourceImage::Layer(id) })
    } else {
        None
    };
    if let Some(image) = new_image {
        s.image = image;
        s.anchor = None;
    }
    if let Some(v) = p.get("source") {
        let at = parse_point(v).map_err(|e| format!("`source`: {e}"))?;
        // The same source point again continues an aligned copy.
        if s.point != Some((at.x, at.y)) {
            s.anchor = None;
        }
        s.point = Some((at.x, at.y));
    }
    Ok(s)
}

/// `retouch.setCloneSource`: changes one clone source and makes it active.
pub fn set_source(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    read(SOURCE_SPECS, params)?;
    let slot = slot_of(session, params)?;
    let s = read_source(session, params, session.v5.retouch.sources[slot].clone())?;
    let out = s.json(slot);
    session.v5.retouch.sources[slot] = s;
    session.v5.retouch.active_source = slot;
    Ok(out)
}

/// The pixels that a tool reads for the setting `sample`.
pub fn sampled(session: &mut StudioSession, target: &Target, from: SampleFrom, skip_adjustments: bool) -> Image {
    if from == SampleFrom::Current { target.before.clone() } else { merged(session, from, skip_adjustments) }
}

pub fn source_pixels(
    session: &mut StudioSession,
    target: &Target,
    image: &SourceImage,
    from: SampleFrom,
    skip_adjustments: bool,
) -> Result<Image, String> {
    Ok(match image {
        SourceImage::Document => sampled(session, target, from, skip_adjustments),
        SourceImage::Layer(id) if *id == target.layer_id && !target.is_mask() => target.before.clone(),
        SourceImage::Layer(id) => {
            layer_image(session, *id).ok_or_else(|| format!("The layer {id} of the clone source does not exist or has no pixels"))?
        }
        SourceImage::External { pixels, .. } => Image::bytes(0, 0, pixels.clone()),
    })
}

/// A pattern that repeats in both directions.
#[derive(Clone)]
pub struct Tile {
    w: i32,
    h: i32,
    px: Arc<Vec<Px>>,
    /// The document position of the corner of one tile.
    pub origin: (i32, i32),
}

impl Tile {
    /// Prepares a pattern at the size `scale` (1 is the original size).
    pub fn new(p: &PatternPreset, scale: f32) -> Result<Tile, String> {
        let (w, h) = (p.w as usize, p.h as usize);
        if w == 0 || h == 0 || w > 16_384 || h > 16_384 || p.pixels.len() < w * h * 4 {
            return Err(format!("The pattern \"{}\" has no valid pixels", p.name));
        }
        let at = |x: i32, y: i32| {
            let i = (y.rem_euclid(h as i32) as usize * w + x.rem_euclid(w as i32) as usize) * 4;
            [BYTE[p.pixels[i] as usize], BYTE[p.pixels[i + 1] as usize], BYTE[p.pixels[i + 2] as usize], BYTE[p.pixels[i + 3] as usize]]
        };
        let size = |n: usize| ((n as f64 * scale as f64).round() as i64).clamp(1, 16_384) as i32;
        let (nw, nh) = (size(w), size(h));
        if nw as i64 * nh as i64 > 1 << 26 {
            return Err("The scaled pattern is too large. Use a smaller scale.".into());
        }
        if (nw as usize, nh as usize) == (w, h) {
            let px = (0..h as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))).map(|(x, y)| at(x, y)).collect();
            return Ok(Tile { w: nw, h: nh, px: Arc::new(px), origin: (0, 0) });
        }
        // The filter reads pixels beyond the edge, so the image continues on all sides.
        let (sx, sy) = (w as f64 / nw as f64, h as f64 / nh as f64);
        let margin = |s: f64| (4.0 * s.max(1.0)).ceil() as i32 * 2;
        let area = Bounds::new(-margin(sx), -margin(sy), w as i32 + margin(sx), h as i32 + margin(sy));
        let wide = (area.y0..area.y1).flat_map(|y| (area.x0..area.x1).map(move |x| (x, y))).map(|(x, y)| at(x, y)).collect();
        let s = Sampler::affine(Image::from_pixels(area, wide), [sx, 0.0, 0.0, 0.0, sy, 0.0]);
        Ok(Tile { w: nw, h: nh, px: Arc::new(s.read(Bounds::new(0, 0, nw, nh))), origin: (0, 0) })
    }

    pub fn px(&self, x: i32, y: i32) -> Px {
        let (u, v) = (x.wrapping_sub(self.origin.0).rem_euclid(self.w), y.wrapping_sub(self.origin.1).rem_euclid(self.h));
        self.px[v as usize * self.w as usize + u as usize]
    }
}

/// Where the paint of a brush comes from.
#[derive(Clone)]
pub enum Paint {
    Image(Sampler),
    Tile(Tile),
}

impl Paint {
    pub fn read_row(&self, y: i32, x0: i32, out: &mut [Px]) {
        match self {
            Paint::Image(s) => s.read_row(y, x0, out),
            Paint::Tile(t) => {
                for (i, o) in out.iter_mut().enumerate() {
                    *o = t.px(x0 + i as i32, y);
                }
            }
        }
    }
}

/// Paints the row of a result with the cover in `r.state`.
pub fn paint_row(paint: &Paint, mode: BlendMode, opacity: f32, r: &Row, out: &mut [Px]) {
    let used = |c: &f32| *c > 0.0;
    let (Some(a), Some(z)) = (r.state.iter().position(used), r.state.iter().rposition(used)) else { return };
    let mut src = vec![CLEAR; z - a + 1];
    paint.read_row(r.y, r.x0 + a as i32, &mut src);
    for (i, s) in (a..=z).zip(src) {
        out[i] = over(mode, out[i], s, r.state[i] * opacity * r.selection[i], r.alpha_lock, r.x0 + i as i32, r.y);
    }
}

struct CloneStamp {
    source: CloneSource,
    slot: usize,
    aligned: bool,
    image: Image,
    paint: Paint,
    mode: BlendMode,
    opacity: f32,
}

impl Effect for CloneStamp {
    fn start(&mut self, _target: &Target, first: Sample) -> Result<(), String> {
        let first = (first.x, first.y);
        let anchor = if self.aligned { self.source.anchor.unwrap_or(first) } else { first };
        self.source.anchor = Some(anchor);
        let point = self.source.point.unwrap_or(first);
        self.paint = Paint::Image(Sampler::affine(self.image.clone(), self.source.matrix(point, anchor)));
        Ok(())
    }

    fn apply_row(&self, r: &Row, out: &mut [Px]) {
        paint_row(&self.paint, self.mode, self.opacity, r, out);
    }

    fn finish(&mut self, _target: &Target, session: &mut StudioSession) -> Result<Value, String> {
        let out = json!({"cloneSource": self.source.json(self.slot)});
        session.v5.retouch.sources[self.slot] = self.source.clone();
        Ok(out)
    }
}

/// Opens the source of a brush that copies pixels: the slot, its settings and its image.
pub fn open_source(session: &mut StudioSession, params: &Value) -> Result<(usize, CloneSource), String> {
    let slot = slot_of(session, params)?;
    let source = read_source(session, params, session.v5.retouch.sources[slot].clone())?;
    if source.point.is_none() {
        return Err("Missing `source`: give the point [x, y] that the tool copies, or set it with retouch.setCloneSource".into());
    }
    Ok((slot, source))
}

pub fn open_clone(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    let v = read(CLONE_SPECS, params)?;
    let (slot, source) = open_source(session, params)?;
    let (target, image) = with_target(session, plane(&v), |session, target| {
        source_pixels(session, target, &source.image, SampleFrom::from_index(v.choice("sample")), v.bool("ignoreAdjustments"))
    })?;
    let effect = CloneStamp {
        source,
        slot,
        aligned: v.bool("aligned"),
        paint: Paint::Image(Sampler::shifted(image.clone(), 0, 0)),
        image,
        mode: mode_from_index(v.choice("mode")),
        opacity: v.float("opacity") / 100.0,
    };
    Ok(Opened::brush("Clone Stamp", target, RoundBrush::from_values(&v), EffectTool::new(effect)))
}

pub fn plane(v: &crate::studio5::filters::registry::Values) -> Plane {
    if v.choice("target") == 1 { Plane::Mask } else { Plane::Pixels }
}

/// The preview of the source pixels for the UI.
///
/// `cursor` is the pointer position in the document. The result covers `area` and has the
/// opacity of the overlay setting. `None` means that there is nothing to show.
pub fn clone_overlay(session: &mut StudioSession, cursor: (f64, f64), area: Bounds, aligned: bool, from: SampleFrom) -> Option<Surface> {
    let s = session.v5.retouch.sources.get(session.v5.retouch.active_source)?.clone();
    let area = area.intersect(super::canvas::canvas_bounds(&session.doc));
    if !s.overlay.show || area.is_empty() || !(cursor.0.is_finite() && cursor.1.is_finite()) {
        return None;
    }
    let image = match &s.image {
        SourceImage::External { pixels, .. } => Image::bytes(0, 0, pixels.clone()),
        SourceImage::Layer(id) => layer_image(session, *id)?,
        SourceImage::Document if from == SampleFrom::Current => layer_image(session, session.doc.layers.get(session.active_layer_idx())?.id)?,
        SourceImage::Document => merged(session, from, false),
    };
    let anchor = if aligned { s.anchor.unwrap_or(cursor) } else { cursor };
    let px = Sampler::affine(image, s.matrix(s.point?, anchor)).read(area);
    let mut out = Surface::blank(area.w() as u32, area.h() as u32);
    for (o, p) in out.data.chunks_exact_mut(4).zip(px) {
        let c = if s.overlay.invert { [1.0 - p[0], 1.0 - p[1], 1.0 - p[2]] } else { [p[0], p[1], p[2]] };
        o.copy_from_slice(&[c[0], c[1], c[2], p[3] * s.overlay.opacity].map(super::canvas::to_byte));
    }
    Some(out)
}

// ---- History Brush ----

pub const HISTORY_SPECS: &[ParamSpec] = specs![brush_specs(50.0, 50.0, 25.0), PAINT, PLANE];

struct PlainPaint {
    paint: Paint,
    mode: BlendMode,
    opacity: f32,
}

impl Effect for PlainPaint {
    fn apply_row(&self, r: &Row, out: &mut [Px]) {
        paint_row(&self.paint, self.mode, self.opacity, r, out);
    }
}

/// The pixels that the History Brush and the Art History Brush read.
pub fn history_image(session: &StudioSession) -> Result<Image, String> {
    if let Some(h) = &session.v5.retouch.history {
        return Ok(h.image.clone());
    }
    let snap = &session.art_history_snap;
    if snap.w != session.doc.w || snap.h != session.doc.h {
        return Err("The history source does not have the size of the document. Use retouch.setHistorySource first.".into());
    }
    Ok(Image::bytes(0, 0, Arc::new(snap.clone_surface())))
}

pub fn open_history(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    let v = read(HISTORY_SPECS, params)?;
    let image = history_image(session)?;
    let target = Target::open(session, plane(&v))?;
    let paint = Paint::Image(Sampler::shifted(image, 0, 0));
    let effect = PlainPaint { paint, mode: mode_from_index(v.choice("mode")), opacity: v.float("opacity") / 100.0 };
    Ok(Opened::brush("History Brush", target, RoundBrush::from_values(&v), EffectTool::new(effect)))
}

pub const SET_HISTORY_SPECS: &[ParamSpec] = &[ParamSpec::choice("from", "Source", &["layer", "merged", "opened"], 0)];

/// The image that the history tools paint back.
#[derive(Clone)]
pub struct HistorySource {
    pub label: String,
    pub image: Image,
}

/// `retouch.setHistorySource`: keeps the current pixels as the source of the history tools.
pub fn set_history(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let v = read(SET_HISTORY_SPECS, params)?;
    let p = Params(params);
    let (label, image) = match v.choice("from") {
        0 => {
            let active = session.doc.layers.get(session.active_layer_idx()).map_or(0, |l| l.id);
            let id = p.u32("layer", active, 0..=i32::MAX as u32)?;
            let image = layer_image(session, id).ok_or_else(|| format!("`layer`: the document has no layer with the id {id} and pixels"))?;
            let name = session.doc.layers.iter().find(|l| l.id == id).map(|l| String::from_utf8_lossy(&l.name).into_owned());
            (name.unwrap_or_default(), image)
        }
        1 => ("Merged".to_string(), merged(session, SampleFrom::All, false)),
        _ => {
            session.v5.retouch.history = None;
            let image = history_image(session)?;
            return Ok(json!({"source": "opened", "area": image.bounds().json()}));
        }
    };
    let area = image.bounds().json();
    session.v5.retouch.history = Some(HistorySource { label: label.clone(), image });
    Ok(json!({"source": label, "area": area}))
}

// ---- Pattern Stamp ----

pub const PATTERN: [ParamSpec; 2] = [
    ParamSpec::int("pattern", "Pattern Index", Unit::None, 0, 100_000, 0),
    ParamSpec::float("patternScale", "Pattern Scale", Unit::Percent, 1.0, 1000.0, 100.0),
];

pub const PATTERN_STAMP_SPECS: &[ParamSpec] = specs![
    brush_specs(50.0, 50.0, 25.0),
    PAINT,
    PATTERN,
    [ParamSpec::bool("aligned", "Aligned", true), ParamSpec::bool("impressionist", "Impressionist", false)],
    PLANE
];

/// The pattern that the parameters select: `patternName`, or the index `pattern`.
pub fn read_pattern(session: &StudioSession, params: &Value, index: i32, scale_percent: f32) -> Result<(String, Tile), String> {
    let list = &session.patterns;
    let p = match Params(params).str("patternName")? {
        Some(name) => list.iter().find(|p| p.name.eq_ignore_ascii_case(name)).ok_or_else(|| {
            let names: Vec<&str> = list.iter().map(|p| p.name.as_str()).collect();
            format!("`patternName`: there is no pattern \"{name}\". The patterns are: {}", names.join(", "))
        })?,
        None => list.get(index.max(0) as usize).ok_or_else(|| format!("`pattern` must be below {}, the number of patterns", list.len()))?,
    };
    Ok((p.name.clone(), Tile::new(p, scale_percent / 100.0)?))
}

struct PatternStamp {
    name: String,
    tile: Tile,
    aligned: bool,
    mode: BlendMode,
    opacity: f32,
}

impl Effect for PatternStamp {
    fn start(&mut self, _target: &Target, first: Sample) -> Result<(), String> {
        if !self.aligned {
            self.tile.origin = (first.x.floor() as i32, first.y.floor() as i32);
        }
        Ok(())
    }

    fn apply_row(&self, r: &Row, out: &mut [Px]) {
        let used = |c: &f32| *c > 0.0;
        let (Some(a), Some(z)) = (r.state.iter().position(used), r.state.iter().rposition(used)) else { return };
        for i in a..=z {
            let x = r.x0 + i as i32;
            out[i] = over(self.mode, out[i], self.tile.px(x, r.y), r.state[i] * self.opacity * r.selection[i], r.alpha_lock, x, r.y);
        }
    }

    fn finish(&mut self, _target: &Target, _session: &mut StudioSession) -> Result<Value, String> {
        Ok(json!({"pattern": self.name}))
    }
}

/// Paint with one color for each dab. The state is premultiplied color and alpha.
pub struct ColorDabs {
    pub mode: BlendMode,
    pub opacity: f32,
    /// The color of the current dab.
    pub color: Px,
}

/// Puts the color `c` with the weight `cover` over a premultiplied state.
pub fn stack(state: &mut [f32], c: Px, cover: f32) {
    let a = c[3] * cover;
    for (s, v) in state[1..4].iter_mut().zip([c[0], c[1], c[2]]) {
        *s = *s * (1.0 - a) + v * a;
    }
    state[0] += (1.0 - state[0]) * a;
}

/// Reads the color from a state of [`stack`].
pub fn unstack(state: &[f32]) -> Px {
    if state[0] <= 0.0 { CLEAR } else { [state[1] / state[0], state[2] / state[0], state[3] / state[0], state[0]] }
}

impl Effect for ColorDabs {
    fn channels(&self) -> usize {
        4
    }

    fn stamp_row(&self, _y: i32, _x0: i32, cover: &[f32], _before: &[Px], state: &mut [f32]) {
        for (s, c) in state.chunks_exact_mut(4).zip(cover) {
            if *c > 0.0 {
                stack(s, self.color, *c);
            }
        }
    }

    fn apply_row(&self, r: &Row, out: &mut [Px]) {
        for (i, (o, s)) in out.iter_mut().zip(r.state.chunks_exact(4)).enumerate() {
            let c = unstack(s);
            *o = over(self.mode, *o, c, self.opacity * r.selection[i], r.alpha_lock, r.x0 + i as i32, r.y);
        }
    }
}

/// The impressionist option: each dab takes one color of the pattern near its position.
struct Impressionist {
    name: String,
    tile: Tile,
    aligned: bool,
    paint: ColorDabs,
    count: u32,
}

impl Effect for Impressionist {
    fn channels(&self) -> usize {
        4
    }

    fn start(&mut self, _target: &Target, first: Sample) -> Result<(), String> {
        if !self.aligned {
            self.tile.origin = (first.x.floor() as i32, first.y.floor() as i32);
        }
        Ok(())
    }

    fn begin_dab(&mut self, _target: &Target, dab: &Dab) -> Result<(), String> {
        // The offset comes from the number of the dab, so a stroke always gives one result.
        self.count += 1;
        let (angle, far) = (hash01(self.count, 1, 77) * std::f32::consts::TAU, hash01(self.count, 2, 77).sqrt() * dab.radius);
        let (cx, cy) = ((dab.x + (angle.cos() * far) as f64).floor() as i32, (dab.y + (angle.sin() * far) as f64).floor() as i32);
        let mut sum = [0.0; 4];
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            add_premul(&mut sum, self.tile.px(cx.saturating_add(dx), cy.saturating_add(dy)), 0.25);
        }
        self.paint.color = unpremul(sum);
        Ok(())
    }

    fn stamp_row(&self, y: i32, x0: i32, cover: &[f32], before: &[Px], state: &mut [f32]) {
        self.paint.stamp_row(y, x0, cover, before, state);
    }

    fn apply_row(&self, r: &Row, out: &mut [Px]) {
        self.paint.apply_row(r, out);
    }

    fn finish(&mut self, _target: &Target, _session: &mut StudioSession) -> Result<Value, String> {
        Ok(json!({"pattern": self.name}))
    }
}

pub fn open_pattern(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    let v = read(PATTERN_STAMP_SPECS, params)?;
    let (name, tile) = read_pattern(session, params, v.int("pattern"), v.float("patternScale"))?;
    let target = Target::open(session, plane(&v))?;
    let (mode, opacity, aligned) = (mode_from_index(v.choice("mode")), v.float("opacity") / 100.0, v.bool("aligned"));
    let brush = RoundBrush::from_values(&v);
    Ok(if v.bool("impressionist") {
        let paint = ColorDabs { mode, opacity, color: CLEAR };
        Opened::brush("Pattern Stamp", target, brush, EffectTool::new(Impressionist { name, tile, aligned, paint, count: 0 }))
    } else {
        Opened::brush("Pattern Stamp", target, brush, EffectTool::new(PatternStamp { name, tile, aligned, mode, opacity }))
    })
}

/// The color of a session color as RGB values from 0 to 1.
pub fn rgb_of(c: crate::rt_core::color::Rgba8) -> Rgb {
    [BYTE[c.r as usize], BYTE[c.g as usize], BYTE[c.b as usize]]
}
