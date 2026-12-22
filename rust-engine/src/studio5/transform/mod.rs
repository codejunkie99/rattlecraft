//! Geometry: resampling, free transform, perspective, image size, canvas size, crop and
//! straighten.
//!
//! - [`resample`] and [`warp`] are the pixel library. Other areas call them.
//! - [`geometry`] moves a layer or the complete document with all of its data.
//! - [`free`] is Free Transform, [`handles`] is its mouse mathematics for the user interface.
//! - [`crop`] and [`scan`] change the canvas.
//! - [`connect`] gives each change to the areas that draw a layer from their own data.

use std::collections::{BTreeSet, HashMap};

use serde_json::{Value, json};

use super::params::{ParamSpec, Params, Unit};
use super::{Area, AreaState, Chunk};
use crate::pro_tools::TransformParams;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Document, Layer, LayerKind};
use crate::session::{CommandSpec, StudioSession};

pub mod connect;
pub mod crop;
pub mod free;
pub mod geometry;
pub mod handles;
pub mod matrix;
pub mod resample;
pub mod scan;
pub mod shift;
mod upscale;
pub mod warp;

#[cfg(test)]
mod tests;

use crop::{Crop, PRESET_NAMES, PRESETS, TrimBase, size_json};
use free::{REFERENCES, Request, Target};
use geometry::{DocumentChange, change_document, method_name, resize_matrix, turn_matrix};
use matrix::{Mat3, Quad, bounds, rect_quad};
use resample::{Method, Options, check_size};

const fn command(id: &'static str, label: &'static str, menu: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    command("edit.transform.again", "Transform Again", "Edit", "Applies the last free transform again"),
    command("edit.transform.againCopy", "Transform Again with Copy", "Edit", "Applies the last free transform to a copy"),
    command(
        "edit.contentAwareScale",
        "Content-Aware Scale…",
        "Edit",
        "Changes the size of a pixel layer and keeps its details. An alpha channel can protect pixels",
    ),
    command("edit.transform.scale", "Scale…", "Edit", "Changes the width and the height of the target"),
    command("edit.transform.rotate", "Rotate…", "Edit", "Turns the target by an angle"),
    command("edit.transform.skew", "Skew…", "Edit", "Skews the target horizontally and vertically"),
    command("edit.transform.distort", "Distort…", "Edit", "Moves the four corners of the target"),
    command("edit.transform.perspective", "Perspective…", "Edit", "Makes one side of the target shorter"),
    command("edit.transform.rotate180", "Rotate 180°", "Edit", "Turns the target by 180 degrees"),
    command("edit.transform.rotate90CW", "Rotate 90° Clockwise", "Edit", "Turns the target by 90 degrees clockwise"),
    command("edit.transform.rotate90CCW", "Rotate 90° Counter Clockwise", "Edit", "Turns the target by 90 degrees counterclockwise"),
    command("edit.transform.flipHorizontal", "Flip Horizontal", "Edit", "Mirrors the target from left to right"),
    command("edit.transform.flipVertical", "Flip Vertical", "Edit", "Mirrors the target from top to bottom"),
    command(
        "edit.transform.toggleMaskLink",
        "Link or Unlink Masks",
        "Layer",
        "Links the masks of the active layer to its pixels, or removes the link",
    ),
    command("image.imageRotation.arbitrary", "Arbitrary…", "Image", "Turns the image by an angle"),
    command("image.cropToSelection", "Crop to Selection Bounds", "Image", "Crops the canvas to the box around the selection"),
    command("image.perspectiveCrop", "Perspective Crop…", "Image", "Crops to four corners and removes the perspective"),
    command("image.straighten", "Straighten…", "Image", "Turns the image until a line is horizontal or vertical"),
    command("image.revealAll", "Reveal All", "Image", "Makes the canvas large enough for all layer pixels"),
    command("image.autoCropStraighten", "Crop and Straighten Photos…", "Image", "Finds the photos on a scan, straightens them and separates them"),
];

const OVERRIDES: &[&str] = &[
    "edit.freeTransform",
    "image.imageSize",
    "image.canvasSize",
    "image.crop",
    "image.trim",
    "image.imageRotation.90CW",
    "image.imageRotation.90CCW",
    "image.imageRotation.180",
    "image.imageRotation.flipHorizontal",
    "image.imageRotation.flipVertical",
];

const UNITS: &[&str] = &["pixels", "percent", "inches", "cm", "mm", "points", "picas"];
const ANCHORS: &[&str] = &["topLeft", "top", "topRight", "left", "center", "right", "bottomLeft", "bottom", "bottomRight"];

const METHOD: ParamSpec = ParamSpec::choice("method", "Resample", Method::NAMES, 0);
const LINEAR: ParamSpec = ParamSpec::bool("linearLight", "Mix colors as light", false);
const TARGET: ParamSpec = ParamSpec::choice("target", "Transform", Target::NAMES, 0);
const COPY: ParamSpec = ParamSpec::bool("copy", "Transform a copy", false);
const LAYERS: ParamSpec = ParamSpec::text("layerIds", "Layer ids (empty = selected layers)", "");
/// The new transform commands use the centre of the visible pixels.
const REFERENCE: ParamSpec = ParamSpec::choice("reference", "Reference point", REFERENCES, 1);
const FILL: ParamSpec = ParamSpec::choice("extension", "New area", &["transparent", "color"], 0);
const FILL_COLOR: ParamSpec = ParamSpec::color("color", "Extension color", [255, 255, 255]);

const fn px(key: &'static str, label: &'static str) -> ParamSpec {
    ParamSpec::float(key, label, Unit::Pixels, -32768.0, 32768.0, 0.0)
}
const fn degrees(key: &'static str, label: &'static str, limit: f32) -> ParamSpec {
    ParamSpec::float(key, label, Unit::Degrees, -limit, limit, 0.0)
}
const fn factor(key: &'static str, label: &'static str) -> ParamSpec {
    ParamSpec::float(key, label, Unit::None, -100.0, 100.0, 1.0)
}

const FREE: &[ParamSpec] = &[
    px("tx", "Move X"),
    px("ty", "Move Y"),
    factor("scaleX", "Width factor"),
    factor("scaleY", "Height factor"),
    degrees("rotateDeg", "Angle", 360.0),
    degrees("skewXDeg", "Horizontal skew", 89.0),
    degrees("skewYDeg", "Vertical skew", 89.0),
    ParamSpec::bool("flipH", "Flip horizontal", false),
    ParamSpec::bool("flipV", "Flip vertical", false),
    // The first name keeps the result of the base command.
    ParamSpec::choice("reference", "Reference point", REFERENCES, 0),
    TARGET,
    LAYERS,
    METHOD,
    COPY,
];
const SCALE: &[ParamSpec] = &[factor("scaleX", "Width factor"), factor("scaleY", "Height factor"), REFERENCE, TARGET, LAYERS, METHOD, COPY];
const ROTATE: &[ParamSpec] = &[degrees("angle", "Angle", 360.0), REFERENCE, TARGET, LAYERS, METHOD, COPY];
const SKEW: &[ParamSpec] =
    &[degrees("horizontal", "Horizontal skew", 89.0), degrees("vertical", "Vertical skew", 89.0), REFERENCE, TARGET, LAYERS, METHOD, COPY];
const DISTORT: &[ParamSpec] = &[
    px("topLeftX", "Top left X"),
    px("topLeftY", "Top left Y"),
    px("topRightX", "Top right X"),
    px("topRightY", "Top right Y"),
    px("bottomRightX", "Bottom right X"),
    px("bottomRightY", "Bottom right Y"),
    px("bottomLeftX", "Bottom left X"),
    px("bottomLeftY", "Bottom left Y"),
    TARGET,
    LAYERS,
    METHOD,
    COPY,
];
const PERSPECTIVE: &[ParamSpec] = &[
    ParamSpec::float("horizontal", "Horizontal", Unit::Percent, -99.0, 99.0, 0.0),
    ParamSpec::float("vertical", "Vertical", Unit::Percent, -99.0, 99.0, 0.0),
    TARGET,
    LAYERS,
    METHOD,
    COPY,
];
const TURN_TARGET: &[ParamSpec] = &[REFERENCE, TARGET, LAYERS, COPY];
const CONTENT_AWARE: &[ParamSpec] = &[
    ParamSpec::float("widthPct", "Width", Unit::Percent, 1.0, 400.0, 80.0),
    ParamSpec::float("heightPct", "Height", Unit::Percent, 1.0, 400.0, 100.0),
    ParamSpec::int("amount", "Amount", Unit::Percent, 0, 100, 100),
    ParamSpec::text("protectChannel", "Protect channel (empty = none)", ""),
    ParamSpec::bool("protectSkin", "Protect skin tones", false),
    ParamSpec::bool("protectSelection", "Protect selection", true),
];
const IMAGE_SIZE: &[ParamSpec] = &[
    ParamSpec::float("width", "Width (0 = automatic)", Unit::None, 0.0, 100_000.0, 0.0),
    ParamSpec::float("height", "Height (0 = automatic)", Unit::None, 0.0, 100_000.0, 0.0),
    ParamSpec::choice("unit", "Unit", UNITS, 0),
    ParamSpec::float("resolution", "Pixels per inch (0 = no change)", Unit::None, 0.0, 9999.0, 0.0),
    ParamSpec::bool("resample", "Resample", true),
    METHOD,
    ParamSpec::bool("constrain", "Constrain proportions", true),
    ParamSpec::bool("scaleStyles", "Scale styles", true),
    ParamSpec::float("noise", "Reduce noise", Unit::Percent, 0.0, 100.0, 0.0),
    LINEAR,
];
const CANVAS_SIZE: &[ParamSpec] = &[
    ParamSpec::float("width", "Width (0 = no change)", Unit::None, -100_000.0, 100_000.0, 0.0),
    ParamSpec::float("height", "Height (0 = no change)", Unit::None, -100_000.0, 100_000.0, 0.0),
    ParamSpec::choice("unit", "Unit", UNITS, 0),
    ParamSpec::bool("relative", "Relative", false),
    ParamSpec::choice("anchor", "Anchor", ANCHORS, 4),
    FILL,
    FILL_COLOR,
];
const CROP: &[ParamSpec] = &[
    px("x", "X"),
    px("y", "Y"),
    ParamSpec::float("w", "Width (0 = automatic)", Unit::Pixels, 0.0, 65536.0, 0.0),
    ParamSpec::float("h", "Height (0 = automatic)", Unit::Pixels, 0.0, 65536.0, 0.0),
    degrees("angle", "Angle", 360.0),
    ParamSpec::choice("preset", "Preset", PRESET_NAMES, 0),
    ParamSpec::int("outWidth", "Result width (0 = automatic)", Unit::Pixels, 0, 16384, 0),
    ParamSpec::int("outHeight", "Result height (0 = automatic)", Unit::Pixels, 0, 16384, 0),
    ParamSpec::float("resolution", "Pixels per inch (0 = no change)", Unit::None, 0.0, 9999.0, 0.0),
    ParamSpec::bool("deleteCropped", "Delete cropped pixels", true),
    METHOD,
];
const TRIM: &[ParamSpec] = &[
    ParamSpec::choice("basedOn", "Based on", &["transparent", "topLeftColor", "bottomRightColor"], 0),
    ParamSpec::int("tolerance", "Tolerance", Unit::None, 0, 254, 0),
    ParamSpec::bool("top", "Top", true),
    ParamSpec::bool("bottom", "Bottom", true),
    ParamSpec::bool("left", "Left", true),
    ParamSpec::bool("right", "Right", true),
];
const ARBITRARY: &[ParamSpec] =
    &[degrees("angle", "Angle", 360.0), ParamSpec::bool("crop", "Remove empty corners", false), FILL, FILL_COLOR, METHOD, LINEAR];
const STRAIGHTEN: &[ParamSpec] =
    &[px("x1", "Start X"), px("y1", "Start Y"), px("x2", "End X"), px("y2", "End Y"), ParamSpec::bool("crop", "Remove empty corners", true), METHOD];
const PERSPECTIVE_CROP: &[ParamSpec] = &[
    ParamSpec::int("width", "Width (0 = automatic)", Unit::Pixels, 0, 16384, 0),
    ParamSpec::int("height", "Height (0 = automatic)", Unit::Pixels, 0, 16384, 0),
    METHOD,
];
const SCAN: &[ParamSpec] = &[
    ParamSpec::choice("output", "Result", &["layers", "files"], 0),
    ParamSpec::int("tolerance", "Tolerance", Unit::None, 1, 200, 24),
    ParamSpec::float("minSize", "Smallest photo", Unit::Percent, 0.1, 90.0, 2.0),
    ParamSpec::int("inset", "Remove at the edges", Unit::Pixels, 0, 100, 1),
    METHOD,
];

/// The last free transform, for Transform Again.
#[derive(Clone, Copy, Debug)]
pub struct Last {
    pub matrix: Mat3,
    pub options: Options,
}

/// The transform of a type layer or a smart object, and the pixel rectangle that belongs to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OwnMatrix {
    pub matrix: Mat3,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Settings of the application. They stay when the document changes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Settings {
    pub shield: crop::Shield,
    /// The guide lines of the crop tool. `None` shows no lines.
    pub overlay: Option<crop::Overlay>,
    /// The method for a drag with the mouse.
    pub method: Method,
}

#[derive(Clone, Default)]
pub struct State {
    /// The exact resolution. `Document.ppi` holds the rounded value.
    exact_ppi: Option<f64>,
    /// Transforms that the type data or the smart object data does not contain, by layer id.
    /// Read them with [`layer_matrix`].
    pub layer_matrices: HashMap<u32, OwnMatrix>,
    /// Layers whose masks do not follow the pixels.
    pub unlinked_masks: BTreeSet<u32>,
    /// The last transform is an application setting, so it is available after an undo.
    pub last: Option<Last>,
    pub settings: Settings,
}

const MAX_ENTRIES: usize = 4096;

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        *self = State { last: self.last, settings: self.settings, ..State::default() };
    }

    fn restore_from(&mut self, snapshot: &Self) {
        *self = State { last: self.last, settings: self.settings, ..snapshot.clone() };
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        if self.exact_ppi.is_none() && self.layer_matrices.is_empty() && self.unlinked_masks.is_empty() {
            return Vec::new();
        }
        let mut list: Vec<(&u32, &OwnMatrix)> = self.layer_matrices.iter().collect();
        list.sort_by_key(|e| e.0);
        let matrices: Vec<Value> =
            list.iter().map(|(id, o)| json!({"id": id, "rect": [o.x, o.y, o.w, o.h], "matrix": o.matrix.0.concat()})).collect();
        let v = json!({"version": 1, "resolution": self.exact_ppi, "matrices": matrices, "unlinkedMasks": self.unlinked_masks});
        vec![Chunk::new("geometry.json", v.to_string().into_bytes())]
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        let Some(c) = chunks.iter().find(|c| c.name == "geometry.json") else { return Ok(()) };
        let bad = |what: &str| format!("The geometry data of the project file is damaged: {what}");
        let v: Value = serde_json::from_slice(&c.data).map_err(|e| bad(&e.to_string()))?;
        if v["version"].as_u64() != Some(1) {
            return Err(bad("unknown version"));
        }
        let exact_ppi = match &v["resolution"] {
            Value::Null => None,
            r => Some(r.as_f64().filter(|r| (1.0..=9999.0).contains(r)).ok_or_else(|| bad("resolution"))?),
        };
        let list = v["matrices"].as_array().filter(|l| l.len() <= MAX_ENTRIES).ok_or_else(|| bad("matrices"))?;
        let mut layer_matrices = HashMap::new();
        for e in list {
            let id = e["id"].as_u64().and_then(|i| u32::try_from(i).ok()).ok_or_else(|| bad("layer id"))?;
            let r: Vec<i64> = e["rect"].as_array().map(|a| a.iter().filter_map(|n| n.as_i64()).collect()).unwrap_or_default();
            let m: Vec<f64> = e["matrix"].as_array().map(|a| a.iter().filter_map(|n| n.as_f64()).collect()).unwrap_or_default();
            let (&[x, y, w, h], &[a, b, c, d, f, g, i, j, k]) = (r.as_slice(), m.as_slice()) else { return Err(bad("matrix")) };
            let matrix = Mat3([[a, b, c], [d, f, g], [i, j, k]]);
            let side = |v: i64| i32::try_from(v).map_err(|_| bad("rectangle"));
            let length = |v: i64| u32::try_from(v).map_err(|_| bad("rectangle"));
            if !matrix.is_finite() || matrix.inverse().is_none() {
                return Err(bad("matrix"));
            }
            layer_matrices.insert(id, OwnMatrix { matrix, x: side(x)?, y: side(y)?, w: length(w)?, h: length(h)? });
        }
        let ids = v["unlinkedMasks"].as_array().filter(|l| l.len() <= MAX_ENTRIES).ok_or_else(|| bad("mask links"))?;
        let unlinked_masks: BTreeSet<u32> =
            ids.iter().map(|i| i.as_u64().and_then(|i| u32::try_from(i).ok()).ok_or_else(|| bad("layer id"))).collect::<Result<_, _>>()?;
        (self.exact_ppi, self.layer_matrices, self.unlinked_masks) = (exact_ppi, layer_matrices, unlinked_masks);
        Ok(())
    }
}

/// The resolution of the document in pixels per inch. Print and export use this value.
pub fn resolution(session: &StudioSession) -> f64 {
    let ppi = if (1..=9999).contains(&session.doc.ppi) { session.doc.ppi as f64 } else { 72.0 };
    session.v5.transform.exact_ppi.filter(|e| e.round() == ppi).unwrap_or(ppi)
}

/// Sets the resolution without a change of the pixels.
pub fn set_resolution(session: &mut StudioSession, ppi: f64) -> Result<(), String> {
    if !(1.0..=9999.0).contains(&ppi) {
        return Err("The resolution must be between 1 and 9999 pixels per inch".into());
    }
    session.doc.ppi = ppi.round() as u32;
    session.v5.transform.exact_ppi = Some(ppi).filter(|p| p.fract() != 0.0);
    Ok(())
}

/// The print size of the document in inches: width and height.
pub fn print_size(session: &StudioSession) -> (f64, f64) {
    let r = resolution(session);
    (session.doc.w as f64 / r, session.doc.h as f64 / r)
}

/// The transform from the layer data (type or smart object) to the document, if the data does
/// not contain it. The function ignores a matrix that does not belong to the current pixels.
pub fn layer_matrix(session: &StudioSession, l: &Layer) -> Option<Mat3> {
    let o = session.v5.transform.layer_matrices.get(&l.id)?;
    ((o.x, o.y, o.w, o.h) == (l.offset_x, l.offset_y, l.pixels.w, l.pixels.h)).then_some(o.matrix)
}

/// Converts a length to pixels. `whole` is the size that belongs to 100 percent.
fn to_pixels(v: f64, unit: &str, ppi: f64, whole: u32) -> Result<f64, String> {
    Ok(match unit {
        "pixels" => v,
        "percent" => v / 100.0 * whole as f64,
        "inches" => v * ppi,
        "cm" => v / 2.54 * ppi,
        "mm" => v / 25.4 * ppi,
        "points" => v / 72.0 * ppi,
        "picas" => v / 6.0 * ppi,
        _ => return Err(format!("`unit` must be one of: {}", UNITS.join(", "))),
    })
}

fn options(p: &Params) -> Result<Options, String> {
    // The old name of the parameter in Free Transform is `interpolation`.
    let name = match p.str("method")? {
        Some(n) => n,
        None => p.str_or("interpolation", "automatic")?,
    };
    let method = Method::parse(name).ok_or_else(|| format!("`method` must be one of: {}", Method::NAMES.join(", ")))?;
    Ok(Options { method, linear: p.bool("linearLight", false)?, noise: p.f32("noise", 0.0, 0.0..=100.0)? })
}

fn request(p: &Params) -> Result<Request, String> {
    let name = p.str_or("target", "auto")?;
    let target = Target::parse(name).ok_or_else(|| format!("`target` must be one of: {}", Target::NAMES.join(", ")))?;
    // `layers` is the name in the layer commands.
    let ids = |key| super::layout::args::opt_ids(*p, key);
    let layers = match ids("layerIds")? {
        Some(list) => list,
        None => ids("layers")?.unwrap_or_default(),
    };
    Ok(Request { target, layers, options: options(p)?, copy: p.bool("copy", false)? })
}

/// Changes the size of the active pixel layer around its center. An alpha channel, the selection
/// and skin tones can protect pixels.
fn content_aware_scale(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    use super::ai::seam;
    use crate::rt_core::raster::Mask8;
    let (pw, ph) = (p.f32("widthPct", 80.0, 1.0..=400.0)?, p.f32("heightPct", 100.0, 1.0..=400.0)?);
    let set = seam::Settings { amount: p.u32("amount", 100, 0..=100)? as f32 / 100.0, skin: p.bool("protectSkin", false)? };
    let channel = super::select::channels::find(session, p, "protectChannel")?;
    let selection = p.bool("protectSelection", true)? && session.doc.has_selection;
    let index = session.active_layer_idx();
    let l = session.doc.layers.get(index).ok_or("The document has no layer")?;
    if !l.has_pixels || matches!(l.kind, LayerKind::Text | LayerKind::Shape | LayerKind::SmartObject | LayerKind::Group) {
        return Err("The active layer is not a pixel layer. Select a pixel layer or rasterize this layer".into());
    }
    if l.flags.locked_all || l.flags.locked_pixels {
        return Err("The active layer is locked".into());
    }
    let (id, w, h, ox, oy) = (l.id, l.pixels.w, l.pixels.h, l.offset_x, l.offset_y);
    let size = |v: u32, percent: f32| ((v as f32 * percent / 100.0).round() as u32).max(1);
    // A size in pixels has priority over the percent values.
    let (nw, nh) = (p.u32("width", size(w, pw), 1..=16384)?, p.u32("height", size(h, ph), 1..=16384)?);
    check_size(nw, nh)?;
    let mut masks: Vec<&Mask8> = channel.iter().map(|c| &session.alpha_channels[*c].mask).collect();
    if selection {
        masks.push(&session.doc.selection);
    }
    let protect = (!masks.is_empty()).then(|| {
        let mut m = Mask8::new(w, h, 0);
        for (i, v) in m.data.iter_mut().enumerate() {
            let x = ox.saturating_add((i % w as usize) as i32);
            let y = oy.saturating_add((i / w as usize) as i32);
            if x >= 0 && y >= 0 {
                let (x, y) = (x as u32, y as u32);
                *v = masks.iter().filter(|m| x < m.w && y < m.h).map(|m| m.get(x, y)).max().unwrap_or(0);
            }
        }
        m
    });
    let progress = session.v5.ai.progress.clone();
    let fine = super::deep::resolve(session, id);
    let (new, new_fine) = seam::scale_deep(&l.pixels, fine.as_ref(), protect.as_ref(), nw as usize, nh as usize, &set, &progress.whole())?;
    session.push_history("Content-Aware Scale");
    let l = &mut session.doc.layers[index];
    l.pixels = new;
    l.offset_x = ox.saturating_add((w as i32 - nw as i32) / 2);
    l.offset_y = oy.saturating_add((h as i32 - nh as i32) / 2);
    let (x, y) = (l.offset_x, l.offset_y);
    session.v5.deep.layers.remove(&id);
    if let Some(d) = new_fine {
        super::deep::store(session, id, d)?;
    }
    // The old high dynamic range copy does not agree with the new pixels.
    session.hdr_buffers.remove(&id);
    session.dirty = true;
    Ok(json!({"ok": true, "width": nw, "height": nh, "x": x, "y": y, "protected": protect.is_some()}))
}

/// Reads four corners `[[x, y], ...]`: top left, top right, bottom right, bottom left.
fn corners(p: &Params) -> Result<Option<Quad>, String> {
    let Some(list) = p.array("corners")? else { return Ok(None) };
    let bad = || "`corners` must be four points: [[x, y], [x, y], [x, y], [x, y]]".to_string();
    let points: Vec<(f64, f64)> = list
        .iter()
        .map(|v| match v.as_array().map(|a| a.as_slice()) {
            Some([x, y]) => x.as_f64().zip(y.as_f64()).filter(|q| q.0.abs() < 1e6 && q.1.abs() < 1e6),
            _ => None,
        })
        .collect::<Option<_>>()
        .ok_or_else(bad)?;
    points.try_into().map(Some).map_err(|_| bad())
}

/// Fills the area outside of the old canvas on the lowest layer.
fn extend(session: &mut StudioSession, m: &Mat3, old: (u32, u32), color: Rgba8) -> Result<(), String> {
    let (w, h) = (session.doc.w, session.doc.h);
    let quad = m.apply_quad(&rect_quad(0.0, 0.0, old.0 as f64, old.1 as f64)).map(|p| (p.0 as f32, p.1 as f32));
    let inside = crate::studio5::outline::fill_polygons(&[quad.to_vec()], w, h, crate::studio5::outline::FillRule::NonZero);
    if !session.doc.layers.first().is_some_and(|l| l.kind == LayerKind::Raster && l.has_pixels) {
        let layer = Layer::new_raster(session.doc.next_layer_id, b"Canvas Extension", w, h, Rgba8::transparent());
        session.doc.next_layer_id += 1;
        session.doc.layers.insert(0, layer);
        session.doc.active_layer += 1;
    }
    let l = &session.doc.layers[0];
    // A layer with only 8-bit values has no stored float pixels, but the soft border needs them.
    let deep = super::deep::resolve(session, l.id).or_else(|| session.v5.deep.layers.get(&l.id).cloned());
    let mut out = crate::rt_core::raster::Surface::blank(w, h);
    let mut fine = deep.as_ref().map(|_| vec![0.0f32; w as usize * h as usize * 4]);
    let rgb = [color.r, color.g, color.b];
    let c = rgb.map(|v| v as f32 / 255.0);
    // The float pixels of a 32-bit document are light, so they need the color as light.
    let transfer = super::deep::pixels::Transfer::of(super::deep::depth_of(session));
    let fine_c = rgb.map(|v| super::deep::pixels::from8(v, transfer));
    for (i, o) in out.data.chunks_exact_mut(4).enumerate() {
        let (x, y) = ((i % w as usize) as i64 - l.offset_x as i64, (i / w as usize) as i64 - l.offset_y as i64);
        let p = if x < 0 || y < 0 { Rgba8::transparent() } else { l.pixels.get_pixel(x as u32, y as u32) };
        // The two parts do not overlap, so their coverages add up.
        let new = 1.0 - inside.data[i] as f32 / 255.0;
        let mix = |p: [f32; 4], c: [f32; 3]| {
            let t = (p[3] + new).min(1.0);
            let k = |j: usize| if t > 0.0 { (p[j] * p[3] + c[j] * new) / (p[3] + new) } else { 0.0 };
            [k(0), k(1), k(2), t]
        };
        for (o, v) in o.iter_mut().zip(mix([p.r, p.g, p.b, p.a].map(|v| v as f32 / 255.0), c)) {
            *o = (v * 255.0 + 0.5) as u8;
        }
        if let (Some(d), Some(f)) = (&deep, &mut fine) {
            let k = (y * d.w as i64 + x) * 4;
            let ok = x >= 0 && y >= 0 && (x as u32) < d.w && (y as u32) < d.h && k as usize + 4 <= d.rgba.len();
            let q = if ok { std::array::from_fn(|j| d.rgba[k as usize + j]) } else { [0.0; 4] };
            f[i * 4..i * 4 + 4].copy_from_slice(&mix(q, fine_c));
        }
    }
    let l = &mut session.doc.layers[0];
    (l.pixels, l.offset_x, l.offset_y) = (out, 0, 0);
    let id = l.id;
    session.v5.deep.layers.remove(&id);
    session.hdr_buffers.remove(&id);
    let Some(f) = fine else { return Ok(()) };
    super::deep::store(session, id, super::deep::DeepBuffer { w, h, rgba: std::sync::Arc::new(f) })
}

fn extension(p: &Params) -> Result<Option<Rgba8>, String> {
    match p.str_or("extension", "transparent")? {
        "transparent" => Ok(None),
        "color" => Ok(Some(p.color("color", Rgba8::white())?)),
        _ => Err("`extension` must be one of: transparent, color".into()),
    }
}

fn image_size(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let (ow, oh, old_ppi) = (session.doc.w, session.doc.h, resolution(session));
    let ppi = p.f32("resolution", 0.0, 0.0..=9999.0)? as f64;
    let new_ppi = if ppi == 0.0 { old_ppi } else { ppi };
    let unit = p.str_or("unit", "pixels")?;
    let (vw, vh) = (p.f32("width", 0.0, 0.0..=100_000.0)? as f64, p.f32("height", 0.0, 0.0..=100_000.0)? as f64);
    let o = options(p)?;
    let constrain = p.bool("constrain", true)?;
    let scale_styles = p.bool("scaleStyles", true)?;
    if !p.bool("resample", true)? {
        // Only the print size changes. A physical width gives the resolution.
        let mut r = new_ppi;
        if ppi == 0.0 && !matches!(unit, "pixels" | "percent") {
            let one = |v: f64, whole: u32| Ok::<_, String>(if v > 0.0 { Some(whole as f64 / to_pixels(v, unit, 1.0, whole)?) } else { None });
            r = one(vw, ow)?.or(one(vh, oh)?).unwrap_or(r);
        }
        if !(1.0..=9999.0).contains(&r) {
            return Err("The resolution must be between 1 and 9999 pixels per inch".into());
        }
        session.push_history("Image Size");
        set_resolution(session, r)?;
        session.dirty = true;
        let mut v = size_json(session);
        v["resampled"] = json!(false);
        return Ok(v);
    }
    let pixels = |v: f64, whole: u32| to_pixels(v, unit, new_ppi, whole).map(|v| if v > 0.0 { v.max(1.0) } else { 0.0 });
    let (mut w, mut h) = (pixels(vw, ow)?, pixels(vh, oh)?);
    match (w > 0.0, h > 0.0) {
        // Without a size, a new resolution keeps the print size.
        (false, false) => (w, h) = (ow as f64 * new_ppi / old_ppi, oh as f64 * new_ppi / old_ppi),
        (true, false) => h = if constrain { oh as f64 * w / ow as f64 } else { oh as f64 },
        (false, true) => w = if constrain { ow as f64 * h / oh as f64 } else { ow as f64 },
        (true, true) => {}
    }
    let (w, h) = (w.round().clamp(1.0, 1e9) as u32, h.round().clamp(1.0, 1e9) as u32);
    check_size(w, h)?;
    if !(1.0..=9999.0).contains(&new_ppi) {
        return Err("The resolution must be between 1 and 9999 pixels per inch".into());
    }
    let matrix = resize_matrix((ow, oh), (w, h));
    change_document(session, "Image Size", &DocumentChange { options: o, scale_styles, ..DocumentChange::new(matrix, w, h) })?;
    set_resolution(session, new_ppi)?;
    let mut v = size_json(session);
    v["method"] = json!(method_name(&o, &matrix));
    v["resampled"] = json!((w, h) != (ow, oh));
    Ok(v)
}

fn canvas_size(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let (ow, oh, ppi) = (session.doc.w, session.doc.h, resolution(session));
    let unit = p.str_or("unit", "pixels")?;
    let relative = p.bool("relative", false)?;
    let side = |key: &str, old: u32| -> Result<u32, String> {
        let v = p.f32(key, 0.0, -100_000.0..=100_000.0)? as f64;
        let v = to_pixels(v, unit, ppi, old)?;
        let n = if relative {
            old as f64 + v
        } else if v == 0.0 {
            old as f64
        } else {
            v
        };
        if n < 0.5 { Err(format!("`{key}` gives a canvas without pixels")) } else { Ok(n.round().min(1e9) as u32) }
    };
    let (w, h) = (side("width", ow)?, side("height", oh)?);
    check_size(w, h)?;
    let (ax, ay) = match p.str("anchor")? {
        Some(name) => {
            let i = ANCHORS.iter().position(|a| *a == name).ok_or_else(|| format!("`anchor` must be one of: {}", ANCHORS.join(", ")))?;
            (i as u32 % 3, i as u32 / 3)
        }
        None => (p.u32("ax", 1, 0..=2)?, p.u32("ay", 1, 0..=2)?),
    };
    let fill = extension(p)?;
    let anchor = crate::rt_core::geom::Anchor { ax: ax as u8, ay: ay as u8 };
    let off = crate::rt_core::geom::canvas_resize_offset(ow, oh, w, h, anchor);
    let matrix = Mat3::translate(off.x as f64, off.y as f64);
    change_document(session, "Canvas Size", &DocumentChange::new(matrix, w, h))?;
    if let Some(c) = fill {
        extend(session, &matrix, (ow, oh), c)?;
    }
    let mut v = size_json(session);
    v["offset"] = json!([off.x, off.y]);
    Ok(v)
}

fn crop_command(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let (dw, dh) = (session.doc.w as f64, session.doc.h as f64);
    let get = |key: &str, lo: f32, hi: f32| p.f32(key, 0.0, lo..=hi).map(|v| v as f64);
    let (x, y) = (get("x", -32768.0, 32768.0)?, get("y", -32768.0, 32768.0)?);
    let (w, h) = (get("w", 0.0, 65536.0)?, get("h", 0.0, 65536.0)?);
    let angle = get("angle", -360.0, 360.0)?;
    let mut b = (x, y, x + w, y + h);
    if w == 0.0 && h == 0.0 && !p.has("x") && !p.has("y") {
        // Without a box, crop to the selection. Without a selection, start with the canvas.
        b = if session.doc.has_selection { free::mask_bounds(&session.doc.selection, 0) } else { None }.unwrap_or((0.0, 0.0, dw, dh));
    } else {
        // Old callers can omit one side. It then has the length of the canvas.
        b.2 = if w == 0.0 { x + dw } else { b.2 };
        b.3 = if h == 0.0 { y + dh } else { b.3 };
        if angle == 0.0 {
            b = (b.0.max(0.0), b.1.max(0.0), b.2.min(dw), b.3.min(dh));
        }
    }
    let name = p.str_or("preset", "none")?;
    let preset = PRESETS.iter().find(|q| q.name == name).ok_or_else(|| format!("`preset` must be one of: {}", PRESET_NAMES.join(", ")))?;
    let mut output = match (p.u32("outWidth", 0, 0..=16384)?, p.u32("outHeight", 0, 0..=16384)?) {
        (0, 0) => None,
        size => Some(size),
    };
    let mut ppi = p.f32("resolution", 0.0, 0.0..=9999.0)? as f64;
    if let Some((w, h, r)) = preset.size {
        output = Some((w, h));
        ppi = if ppi == 0.0 { r } else { ppi };
    }
    let ratio = match (preset.ratio, output) {
        _ if name == "original" => Some(dw / dh),
        (Some(r), _) => Some(r.0 / r.1),
        (None, Some((w, h))) if w > 0 && h > 0 => Some(w as f64 / h as f64),
        _ => None,
    };
    if let Some(r) = ratio {
        b = crop::fit_ratio(b, r);
        if output.is_none() {
            // Whole pixels keep the image sharp.
            b = (b.0.round(), b.1.round(), b.0.round() + (b.2 - b.0).round().max(1.0), b.1.round() + (b.3 - b.1).round().max(1.0));
        }
    }
    let output = output.map(|(w, h)| {
        let auto = |v: f64| v.round().clamp(1.0, 1e9) as u32;
        let (bw, bh) = (b.2 - b.0, b.3 - b.1);
        (if w == 0 { auto(h as f64 * bw / bh) } else { w }, if h == 0 { auto(w as f64 * bh / bw) } else { h })
    });
    if ppi != 0.0 && !(1.0..=9999.0).contains(&ppi) {
        return Err("The resolution must be between 1 and 9999 pixels per inch".into());
    }
    let c = Crop { x: b.0, y: b.1, w: b.2 - b.0, h: b.3 - b.1, angle, delete: p.bool("deleteCropped", true)?, output, options: options(p)? };
    crop::crop(session, "Crop", &c)?;
    if ppi != 0.0 {
        set_resolution(session, ppi)?;
    }
    let mut v = size_json(session);
    v["box"] = json!([c.x, c.y, c.w, c.h]);
    Ok(v)
}

fn trim(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let base = match p.str_or("basedOn", "transparent")? {
        "transparent" => TrimBase::Transparent,
        "topLeftColor" => TrimBase::TopLeftColor,
        "bottomRightColor" => TrimBase::BottomRightColor,
        _ => return Err("`basedOn` must be one of: transparent, topLeftColor, bottomRightColor".into()),
    };
    let sides = [p.bool("top", true)?, p.bool("bottom", true)?, p.bool("left", true)?, p.bool("right", true)?];
    let tolerance = p.u32("tolerance", 0, 0..=254)? as u8;
    let Some((x, y, w, h)) = crop::trim_box(session, base, tolerance, sides) else {
        // Old callers read `ok`.
        return Ok(json!({"ok": false, "changed": false, "reason": "The complete image has the color to remove"}));
    };
    let old = (session.doc.w, session.doc.h);
    if (w, h) != old {
        let c = Crop { x: x as f64, y: y as f64, w: w as f64, h: h as f64, angle: 0.0, delete: true, output: None, options: Options::default() };
        crop::crop(session, "Trim", &c)?;
    }
    let mut v = size_json(session);
    v["changed"] = json!((w, h) != old);
    v["removed"] = json!({"left": x, "top": y, "right": old.0 - x - w, "bottom": old.1 - y - h});
    Ok(v)
}

/// The matrix and the label of a transform command.
fn transform_command(session: &mut StudioSession, id: &str, p: &Params) -> Result<Value, String> {
    let r = request(p)?;
    let b = free::target_bounds(session, &r)?;
    let first = if id == "edit.freeTransform" { "layer" } else { "center" };
    let (cx, cy) = free::reference_point(session, &r, &b, p.str_or("reference", first)?)?;
    let factor = |key: &str| {
        let v = p.f32(key, 1.0, -100.0..=100.0)?;
        if v.abs() < 1e-4 { Err(format!("`{key}` must not be 0")) } else { Ok(v) }
    };
    let angle = |key: &str, limit: f32| p.f32(key, 0.0, -limit..=limit);
    let box_quad = rect_quad(b.0, b.1, b.2, b.3);
    let (label, m) = match id {
        "edit.freeTransform" => {
            if let Some(q) = corners(p)? {
                ("Free Transform", Mat3::quad_to_quad(&box_quad, &q)?)
            } else if let Some(list) = p.array("matrix")? {
                let v: Vec<f64> = list.iter().filter_map(|v| v.as_f64()).collect();
                let (cx0, cy0, cx1, cy1) = b;
                let [a, b, c, d, e, f, g, h, i] = v[..] else { return Err("`matrix` must be nine numbers, row by row".into()) };
                // The size of the numbers has no meaning. The content must be in front of the horizon, also if the corner
                // of the document is behind it. For a matrix without a perspective, this is a division by the last number.
                let k = g * (cx0 + cx1) / 2.0 + h * (cy0 + cy1) / 2.0 + i;
                if k == 0.0 || !k.is_finite() {
                    return Err("`matrix` puts the content on the horizon".into());
                }
                ("Free Transform", Mat3([[a / k, b / k, c / k], [d / k, e / k, f / k], [g / k, h / k, i / k]]))
            } else {
                let mut t = TransformParams {
                    tx: p.f32("tx", 0.0, -32768.0..=32768.0)?,
                    ty: p.f32("ty", 0.0, -32768.0..=32768.0)?,
                    scale_x: factor("scaleX")?,
                    scale_y: factor("scaleY")?,
                    rotate_deg: angle("rotateDeg", 360.0)?,
                    skew_x_deg: angle("skewXDeg", 89.0)?,
                    flip_h: p.bool("flipH", false)?,
                    flip_v: p.bool("flipV", false)?,
                };
                // The numeric entry: the position of the reference point, and the size of the box.
                if p.has("w") {
                    t.scale_x = p.f32("w", 1.0, 0.01..=65536.0)? / (b.2 - b.0) as f32;
                }
                if p.has("h") {
                    t.scale_y = p.f32("h", 1.0, 0.01..=65536.0)? / (b.3 - b.1) as f32;
                }
                if p.has("x") {
                    t.tx = p.f32("x", 0.0, -32768.0..=32768.0)? - cx as f32;
                }
                if p.has("y") {
                    t.ty = p.f32("y", 0.0, -32768.0..=32768.0)? - cy as f32;
                }
                ("Free Transform", free::params_about(&t, angle("skewYDeg", 89.0)? as f64, cx, cy))
            }
        }
        "edit.transform.scale" => ("Scale", Mat3::scale(factor("scaleX")? as f64, factor("scaleY")? as f64).about(cx, cy)),
        "edit.transform.rotate" => ("Rotate", Mat3::rotate_deg(angle("angle", 360.0)? as f64).about(cx, cy)),
        "edit.transform.skew" => ("Skew", Mat3::skew_deg(angle("horizontal", 89.0)? as f64, angle("vertical", 89.0)? as f64).about(cx, cy)),
        "edit.transform.distort" => {
            let q = match corners(p)? {
                Some(q) => q,
                None => {
                    let mut q = box_quad;
                    for (c, name) in q.iter_mut().zip(["topLeft", "topRight", "bottomRight", "bottomLeft"]) {
                        c.0 += p.f32(&format!("{name}X"), 0.0, -32768.0..=32768.0)? as f64;
                        c.1 += p.f32(&format!("{name}Y"), 0.0, -32768.0..=32768.0)? as f64;
                    }
                    q
                }
            };
            ("Distort", if q == box_quad { Mat3::IDENTITY } else { Mat3::quad_to_quad(&box_quad, &q)? })
        }
        "edit.transform.perspective" => {
            let q = free::perspective_quad(&b, angle("horizontal", 99.0)? as f64, angle("vertical", 99.0)? as f64);
            ("Perspective", if q == box_quad { Mat3::IDENTITY } else { Mat3::quad_to_quad(&box_quad, &q)? })
        }
        "edit.transform.rotate180" => ("Rotate 180°", Mat3::rotate_deg(180.0).about(cx, cy)),
        "edit.transform.rotate90CW" => ("Rotate 90° Clockwise", Mat3::rotate_deg(90.0).about(cx, cy)),
        "edit.transform.rotate90CCW" => ("Rotate 90° Counter Clockwise", Mat3::rotate_deg(-90.0).about(cx, cy)),
        "edit.transform.flipHorizontal" => ("Flip Horizontal", Mat3::scale(-1.0, 1.0).about(cx, cy)),
        "edit.transform.flipVertical" => ("Flip Vertical", Mat3::scale(1.0, -1.0).about(cx, cy)),
        _ => return Err(format!("Unknown command: {id}")),
    };
    free::apply(session, label, &m, &r)
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "transform"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        OVERRIDES
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        match id {
            "edit.freeTransform" => FREE,
            "edit.contentAwareScale" => CONTENT_AWARE,
            "edit.transform.scale" => SCALE,
            "edit.transform.rotate" => ROTATE,
            "edit.transform.skew" => SKEW,
            "edit.transform.distort" => DISTORT,
            "edit.transform.perspective" => PERSPECTIVE,
            "edit.transform.rotate180"
            | "edit.transform.rotate90CW"
            | "edit.transform.rotate90CCW"
            | "edit.transform.flipHorizontal"
            | "edit.transform.flipVertical" => TURN_TARGET,
            "image.imageSize" => IMAGE_SIZE,
            "image.canvasSize" => CANVAS_SIZE,
            "image.crop" => CROP,
            "image.trim" => TRIM,
            "image.imageRotation.arbitrary" => ARBITRARY,
            "image.straighten" => STRAIGHTEN,
            "image.perspectiveCrop" => PERSPECTIVE_CROP,
            "image.autoCropStraighten" => SCAN,
            _ => &[],
        }
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        let p = Params(params);
        let turn = |session: &mut StudioSession, label: &str, deg: f64| {
            let (m, w, h) = turn_matrix(session.doc.w, session.doc.h, deg, true);
            change_document(session, label, &DocumentChange::new(m, w, h))?;
            Ok(size_json(session))
        };
        let mirror = |session: &mut StudioSession, label: &str, x: f64, y: f64| {
            let (w, h) = (session.doc.w, session.doc.h);
            let m = Mat3::scale(x, y).about(w as f64 / 2.0, h as f64 / 2.0);
            change_document(session, label, &DocumentChange::new(m, w, h))?;
            Ok(size_json(session))
        };
        match id {
            "image.imageSize" => image_size(session, &p),
            "image.canvasSize" => canvas_size(session, &p),
            "image.crop" => crop_command(session, &p),
            "image.trim" => trim(session, &p),
            "image.imageRotation.90CW" => turn(session, "Rotate 90° CW", 90.0),
            "image.imageRotation.90CCW" => turn(session, "Rotate 90° CCW", -90.0),
            "image.imageRotation.180" => turn(session, "Rotate 180°", 180.0),
            "image.imageRotation.flipHorizontal" => mirror(session, "Flip Horizontal", -1.0, 1.0),
            "image.imageRotation.flipVertical" => mirror(session, "Flip Vertical", 1.0, -1.0),
            "image.imageRotation.arbitrary" => {
                let deg = p.f32("angle", 0.0, -360.0..=360.0)? as f64;
                let (cut, o, fill) = (p.bool("crop", false)?, options(&p)?, extension(&p)?);
                let old = (session.doc.w, session.doc.h);
                let v = crop::turn(session, "Rotate Canvas", deg, cut, o)?;
                if let Some(c) = fill.filter(|_| !cut) {
                    extend(session, &turn_matrix(old.0, old.1, deg, true).0, old, c)?;
                }
                Ok(v)
            }
            "image.cropToSelection" => {
                if !session.doc.has_selection {
                    return Err("There is no selection".into());
                }
                let b = free::mask_bounds(&session.doc.selection, 0).ok_or("The selection is empty")?;
                let c = Crop { x: b.0, y: b.1, w: b.2 - b.0, h: b.3 - b.1, angle: 0.0, delete: true, output: None, options: Options::default() };
                crop::crop(session, "Crop to Selection", &c)
            }
            "image.perspectiveCrop" => {
                let q = corners(&p)?.ok_or("Missing `corners`: four points [[x, y], [x, y], [x, y], [x, y]]")?;
                let size = match (p.u32("width", 0, 0..=16384)?, p.u32("height", 0, 0..=16384)?) {
                    (0, 0) => None,
                    (w, h) if w > 0 && h > 0 => Some((w, h)),
                    _ => return Err("Give both `width` and `height`, or none of them".into()),
                };
                crop::perspective_crop(session, &q, size, options(&p)?)
            }
            "image.straighten" => {
                let get = |key: &str| {
                    if p.has(key) { p.f32(key, 0.0, -32768.0..=32768.0).map(|v| v as f64) } else { Err(format!("Missing `{key}`")) }
                };
                let (a, b) = ((get("x1")?, get("y1")?), (get("x2")?, get("y2")?));
                let deg = crop::straighten_angle(a, b).ok_or("The line must have a length of 1 pixel or more")?;
                let mut v = crop::turn(session, "Straighten", deg, p.bool("crop", true)?, options(&p)?)?;
                v["angle"] = json!(deg);
                Ok(v)
            }
            "image.revealAll" => crop::reveal_all(session),
            "image.autoCropStraighten" => scan::command(session, &p, options(&p)?),
            "edit.transform.again" | "edit.transform.againCopy" => {
                let last = session.v5.transform.last.ok_or("There is no transform to repeat")?;
                let copy = id == "edit.transform.againCopy";
                let r = Request { options: last.options, copy, ..request(&p)? };
                free::apply(session, if copy { "Transform Again with Copy" } else { "Transform Again" }, &last.matrix, &r)
            }
            "edit.transform.toggleMaskLink" => {
                let id = session.doc.layers.get(session.active_layer_idx()).ok_or("The document has no layer")?.id;
                session.push_history("Mask Link");
                let set = &mut session.v5.transform.unlinked_masks;
                let linked = set.remove(&id);
                if !linked {
                    set.insert(id);
                }
                session.dirty = true;
                Ok(json!({"ok": true, "layer": id, "linked": linked}))
            }
            "edit.contentAwareScale" => content_aware_scale(session, &p),
            _ => transform_command(session, id, &p),
        }
    }
}

/// The corners of the canvas, for the user interface.
pub fn canvas_quad(session: &StudioSession) -> Quad {
    rect_quad(0.0, 0.0, session.doc.w as f64, session.doc.h as f64)
}

/// The box around a quad: `(x0, y0, x1, y1)`.
pub fn quad_bounds(q: &Quad) -> (f64, f64, f64, f64) {
    bounds(q)
}
