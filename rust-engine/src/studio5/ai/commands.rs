//! The commands of this area. The methods are in the other modules; this file reads parameters,
//! checks locks, writes the results to the document and adds one undo step for each command.

use std::hash::{DefaultHasher, Hasher};
use std::sync::Arc;

use serde_json::{Value, json};

use super::denoise::{Method, Settings};
use super::fill::{ColorMatch, Options};
use super::img::{Area2, Plane, bounds, distance_to};
use super::segment::{Hint, ImageModel, Object};
use super::subject::Candidate;
use super::{denoise, fill, matting, restore, scene, segment, subject, tone};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::Layer;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::edit::{edit_active, mix};
use crate::studio5::params::{ParamSpec, Params, Unit};

const fn cmd(id: &'static str, label: &'static str, menu: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    cmd(
        "ai.selectObject",
        "Select Object",
        "Select",
        "Select the object in a rectangle, a lasso or at clicks (GrabCut: color models and a graph cut)",
    ),
    cmd("ai.refineObject", "Correct Object Selection", "Select", "Add a part to the last selected object, or remove a part, with clicks or a stroke"),
    cmd("ai.refineHair", "Refine Hair…", "Select", "Find soft opacity at the border of the selection (closed-form matting)"),
    cmd("ai.removeBackground", "Remove Background", "Layer", "Hide the background with a layer mask (saliency, graph cut and closed-form matting)"),
    cmd("ai.removeStroke", "Remove Tool", "Edit", "Remove what a brush stroke covers (patch synthesis)"),
    cmd("ai.removeObject", "Remove Selected Object", "Edit", "Remove the selected object and fill its place (patch synthesis)"),
    cmd("ai.autoStraighten", "Auto Straighten", "Image", "Rotate the layer so that the horizon and vertical lines are level (line detection)"),
    cmd("ai.dehaze", "Dehaze…", "Image", "Remove haze (dark channel prior and guided filter)"),
    cmd("ai.lowLight", "Brighten Low Light…", "Image", "Make dark areas brighter (light map and guided filter)"),
    cmd("ai.autoWhiteBalance", "Auto White Balance…", "Image", "Remove a color cast (gray world, white patch, shades of gray and gray edge)"),
    cmd("ai.colorTransfer", "Match Color of an Image…", "Image", "Give the layer the colors of another image (optimal transport or statistics)"),
    cmd("ai.selectSky", "Select Sky", "Select", "Select the sky with rules: position, color, texture (it can take water or snow for sky)"),
    cmd("ai.deblur", "Reduce Blur…", "Filter", "Reverse a soft lens or a straight motion (Richardson-Lucy with total variation)"),
    cmd("ai.autoTone", "Auto Tone (Exposure Fusion)…", "Image", "Open shadows and keep highlights (exposure fusion with Laplacian pyramids)"),
    cmd("ai.autoCrop", "Suggest Crop", "Image", "Select the best crop: saliency and composition rules"),
    cmd(
        "ai.similarRegions",
        "Select Similar Regions…",
        "Select",
        "Extend the selection to all regions with the same colors (color model on superpixels)",
    ),
    cmd("ai.colorize", "Colorize…", "Filter", "Color a gray image from color hints (weighted least squares on the lightness)"),
    cmd("ai.reduceJpegArtifacts", "Reduce JPEG Artifacts…", "Filter", "Reduce blocks and ringing (shifted block transforms)"),
    cmd("ai.palette", "Dominant Colors", "Image", "List the main colors of the image with names (k-means)"),
    cmd(
        "ai.fillTransparent",
        "Fill Transparent Areas",
        "Edit",
        "Fill the transparent parts of the canvas, for example after a rotation (patch synthesis)",
    ),
];

pub const OVERRIDES: &[&str] = &["edit.contentAwareFill", "image.ai.generativeExpand", "image.ai.autoSubject", "image.ai.denoise"];

const COMBINE: ParamSpec = ParamSpec::choice("mode", "Mode", &["replace", "add", "subtract", "intersect"], 0);
const MASK_OUTPUTS: &[&str] = &["selection", "layerMask", "channel", "newLayer"];
const MASK_OUTPUT: ParamSpec = ParamSpec::choice("output", "Output To", MASK_OUTPUTS, 0);
const SOFT_EDGE: ParamSpec = ParamSpec::float("softEdge", "Soft Edge", Unit::Pixels, 0.0, 100.0, 4.0);
const ALL_LAYERS: ParamSpec = ParamSpec::bool("allLayers", "Sample All Layers", true);
const RADIUS: ParamSpec = ParamSpec::float("radius", "Brush Radius", Unit::Pixels, 0.5, 500.0, 4.0);
const COLOR: ParamSpec = ParamSpec::choice("colorAdaptation", "Color Adaptation", &["none", "default", "high"], 1);
const ROTATION: ParamSpec = ParamSpec::float("rotation", "Rotation Adaptation", Unit::Degrees, 0.0, 180.0, 0.0);
const SCALE: ParamSpec = ParamSpec::bool("scale", "Scale", false);
const MIRROR: ParamSpec = ParamSpec::bool("mirror", "Mirror", false);
const FILL_OUTPUT: ParamSpec = ParamSpec::choice("output", "Output To", &["current", "newLayer", "duplicate"], 0);
const FILL_ALL: ParamSpec = ParamSpec::bool("allLayers", "Sample All Layers", false);

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "ai.selectObject" => const { &[RADIUS, SOFT_EDGE, COMBINE, MASK_OUTPUT, ALL_LAYERS] },
        "ai.refineObject" => const { &[ParamSpec::bool("add", "Add to Object", true), RADIUS, SOFT_EDGE, COMBINE, MASK_OUTPUT] },
        "image.ai.autoSubject" => {
            const { &[ParamSpec::int("candidate", "Candidate", Unit::None, 0, 3, 0), SOFT_EDGE, COMBINE, MASK_OUTPUT, ALL_LAYERS] }
        }
        "ai.refineHair" => const { &[ParamSpec::float("radius", "Band Radius", Unit::Pixels, 1.0, 100.0, 10.0), MASK_OUTPUT, ALL_LAYERS] },
        "ai.removeBackground" => {
            const {
                &[
                    ParamSpec::float("radius", "Band Radius", Unit::Pixels, 0.0, 100.0, 6.0),
                    ParamSpec::bool("decontaminate", "Remove Background Color", true),
                ]
            }
        }
        "edit.contentAwareFill" => {
            const {
                &[
                    ParamSpec::choice("sampling", "Sampling Area", &["auto", "rectangular", "custom"], 0),
                    ParamSpec::int("margin", "Rectangle Margin", Unit::Pixels, 8, 4000, 200),
                    COLOR,
                    ROTATION,
                    SCALE,
                    MIRROR,
                    FILL_OUTPUT,
                    FILL_ALL,
                ]
            }
        }
        "ai.removeStroke" => const { &[ParamSpec::float("radius", "Brush Radius", Unit::Pixels, 0.5, 500.0, 12.0), COLOR, FILL_OUTPUT, FILL_ALL] },
        "ai.removeObject" => const { &[ParamSpec::int("grow", "Grow Selection", Unit::Pixels, 0, 100, 4), COLOR, MIRROR, FILL_OUTPUT, FILL_ALL] },
        "ai.fillTransparent" => const { &[COLOR, MIRROR] },
        "image.ai.generativeExpand" => {
            const {
                &[
                    ParamSpec::int("pad_pct", "Expand All Sides", Unit::Percent, 1, 100, 20),
                    ParamSpec::int("left", "Left", Unit::Pixels, 0, 8000, 0),
                    ParamSpec::int("top", "Top", Unit::Pixels, 0, 8000, 0),
                    ParamSpec::int("right", "Right", Unit::Pixels, 0, 8000, 0),
                    ParamSpec::int("bottom", "Bottom", Unit::Pixels, 0, 8000, 0),
                    COLOR,
                    MIRROR,
                ]
            }
        }
        "image.ai.denoise" => {
            const {
                &[
                    ParamSpec::int("strength", "Strength", Unit::Percent, 0, 100, 36),
                    ParamSpec::choice("method", "Method", &["nonLocalMeans", "wavelet"], 0),
                    ParamSpec::int("color", "Color Noise", Unit::Percent, 0, 100, 50),
                    ParamSpec::int("detail", "Keep Details", Unit::Percent, 0, 100, 10),
                ]
            }
        }
        "ai.autoStraighten" => {
            const {
                &[
                    ParamSpec::float("limit", "Largest Angle", Unit::Degrees, 1.0, 30.0, 15.0),
                    ParamSpec::choice("corners", "Corners", &["transparent", "fill"], 0),
                ]
            }
        }
        "ai.dehaze" => const { &[ParamSpec::int("strength", "Strength", Unit::Percent, 0, 100, 80)] },
        "ai.lowLight" => const { &[ParamSpec::int("strength", "Strength", Unit::Percent, 0, 100, 70)] },
        "ai.autoWhiteBalance" => {
            const { &[ParamSpec::choice("method", "Method", ESTIMATORS, 0), ParamSpec::int("strength", "Strength", Unit::Percent, 0, 100, 100)] }
        }
        "ai.colorTransfer" => {
            const {
                &[
                    ParamSpec::file("path", "Reference Image", &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"], false),
                    ParamSpec::choice("method", "Method", &["optimalTransport", "statistics"], 0),
                    ParamSpec::int("strength", "Strength", Unit::Percent, 0, 100, 100),
                ]
            }
        }
        "ai.selectSky" => const { &[COMBINE, MASK_OUTPUT, ALL_LAYERS] },
        "ai.deblur" => {
            const {
                &[
                    ParamSpec::choice("kind", "Kind of Blur", &["gaussian", "motion"], 0),
                    ParamSpec::float("radius", "Lens Radius (Standard Deviation)", Unit::Pixels, 0.3, 10.0, 1.5),
                    ParamSpec::float("length", "Motion Length", Unit::Pixels, 1.0, 100.0, 10.0),
                    ParamSpec::float("angle", "Motion Angle", Unit::Degrees, -180.0, 180.0, 0.0),
                    ParamSpec::int("rounds", "Rounds", Unit::None, 1, 200, 20),
                    ParamSpec::int("smooth", "Noise Control", Unit::Percent, 0, 100, 20),
                ]
            }
        }
        "ai.autoTone" => const { &[ParamSpec::int("strength", "Strength", Unit::Percent, 0, 100, 60)] },
        "ai.autoCrop" => {
            const { &[ParamSpec::choice("ratio", "Proportions", RATIOS, 0), ParamSpec::int("candidate", "Suggestion", Unit::None, 0, 3, 0)] }
        }
        "ai.similarRegions" => const { &[ParamSpec::int("tolerance", "Tolerance", Unit::Percent, 0, 100, 25), MASK_OUTPUT, ALL_LAYERS] },
        "ai.colorize" => const { &[RADIUS, ParamSpec::int("strength", "Strength", Unit::Percent, 0, 100, 100)] },
        "ai.reduceJpegArtifacts" => const { &[ParamSpec::int("strength", "Strength", Unit::Percent, 0, 100, 50)] },
        "ai.palette" => const { &[ParamSpec::int("count", "Colors", Unit::None, 1, 16, 6)] },
        _ => &[],
    }
}

const RATIOS: &[&str] = &["any", "original", "1:1", "3:2", "4:3", "4:5", "16:9"];

const ESTIMATORS: &[&str] = &["combined", "grayWorld", "whitePatch", "shadesOfGray", "grayEdge"];

pub fn dispatch(s: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    let progress = s.v5.ai.progress.clone();
    progress.start();
    let result = match id {
        "ai.selectObject" => select_object(s, &p),
        "ai.refineObject" => refine_object(s, &p),
        "image.ai.autoSubject" => auto_subject(s, &p),
        "ai.refineHair" => refine_hair(s, &p),
        "ai.removeBackground" => remove_background(s, &p),
        "edit.contentAwareFill" => content_aware_fill(s, &p),
        "ai.removeStroke" => remove_stroke(s, &p),
        "ai.removeObject" => remove_object(s, &p),
        "ai.fillTransparent" => fill_transparent(s, &p),
        "image.ai.generativeExpand" => expand(s, &p),
        "image.ai.denoise" => reduce_noise(s, &p),
        "ai.autoStraighten" => auto_straighten(s, &p),
        "ai.dehaze" => dehaze(s, &p),
        "ai.lowLight" => low_light(s, &p),
        "ai.autoWhiteBalance" => auto_white_balance(s, &p),
        "ai.colorTransfer" => color_transfer(s, &p),
        "ai.selectSky" => select_sky(s, &p),
        "ai.deblur" => deblur(s, &p),
        "ai.autoTone" => auto_tone(s, &p),
        "ai.autoCrop" => auto_crop(s, &p),
        "ai.similarRegions" => similar_regions(s, &p),
        "ai.colorize" => colorize(s, &p),
        "ai.reduceJpegArtifacts" => reduce_jpeg(s, &p),
        "ai.palette" => palette(s, &p),
        _ => Err(format!("Unknown command: {id}")),
    };
    progress.finish();
    result
}

// ---------------------------------------------------------------------------------------------
// Parameters
// ---------------------------------------------------------------------------------------------

/// Reads one of the options of a choice. The first name in `options` is not the default: the
/// caller gives it, as in the parameter description.
fn choice(p: &Params, key: &str, options: &[&str], default: usize) -> Result<usize, String> {
    match p.str(key)? {
        None => Ok(default),
        Some(v) => options.iter().position(|o| *o == v).ok_or_else(|| format!("`{key}` must be one of: {}", options.join(", "))),
    }
}

fn number(v: &Value, key: &str) -> Result<f32, String> {
    v.as_f64().map(|n| n as f32).filter(|n| n.is_finite() && n.abs() < 1e6).ok_or_else(|| format!("`{key}` must contain numbers"))
}

/// Reads a list of points: `[[x, y], …]`, `[{"x": …, "y": …}, …]` or one pair `[x, y]`. The
/// third number or the key `add` tells if the point marks the object.
fn points(p: &Params, key: &str) -> Result<Option<Vec<([f32; 2], bool)>>, String> {
    let Some(list) = p.array(key)? else { return Ok(None) };
    if list.len() > 100_000 {
        return Err(format!("`{key}` has too many points"));
    }
    if list.len() == 2 && list.iter().all(Value::is_number) {
        return Ok(Some(vec![([number(&list[0], key)?, number(&list[1], key)?], true)]));
    }
    let one = |v: &Value| -> Result<([f32; 2], bool), String> {
        if let Some(a) = v.as_array().filter(|a| a.len() == 2 || a.len() == 3) {
            let add = match a.get(2) {
                None => true,
                Some(v) => v
                    .as_bool()
                    .or_else(|| v.as_f64().map(|n| n > 0.0))
                    .ok_or_else(|| format!("The third value of a point in `{key}` must be true or false"))?,
            };
            return Ok(([number(&a[0], key)?, number(&a[1], key)?], add));
        }
        match (v.get("x"), v.get("y")) {
            (Some(x), Some(y)) => Ok(([number(x, key)?, number(y, key)?], v.get("add").and_then(Value::as_bool).unwrap_or(true))),
            _ => Err(format!("`{key}` must be a list of points such as [[10, 20], [30, 40]]")),
        }
    };
    list.iter().map(one).collect::<Result<Vec<_>, _>>().map(Some)
}

fn rect(p: &Params, key: &str) -> Result<Option<[f32; 4]>, String> {
    let Some(a) = p.array(key)? else { return Ok(None) };
    if a.len() != 4 {
        return Err(format!("`{key}` must be [x, y, width, height]"));
    }
    let v: Vec<f32> = a.iter().map(|v| number(v, key)).collect::<Result<_, _>>()?;
    if v[2] <= 0.0 || v[3] <= 0.0 {
        return Err(format!("`{key}` must have a positive width and height"));
    }
    Ok(Some([v[0], v[1], v[0] + v[2], v[1] + v[3]]))
}

fn fill_options(p: &Params) -> Result<Options, String> {
    // Old callers give the color adaptation in percent.
    let color = match p.get("colorAdapt") {
        Some(_) => match p.i32("colorAdapt", 65, 0..=100)? {
            0 => 0,
            1..=80 => 1,
            _ => 2,
        },
        None => choice(p, "colorAdaptation", &["none", "default", "high"], 1)?,
    };
    Ok(Options {
        color: [ColorMatch::None, ColorMatch::Default, ColorMatch::High][color],
        rotation: p.f32("rotation", 0.0, 0.0..=180.0)?,
        scale: p.bool("scale", false)?,
        mirror: p.bool("mirror", false)?,
    })
}

// ---------------------------------------------------------------------------------------------
// Pixels in document coordinates
// ---------------------------------------------------------------------------------------------

/// The pixels of the active layer on a canvas with the size of the document.
fn layer_on_canvas(s: &StudioSession) -> Result<Surface, String> {
    let layer = s.doc.layers.get(s.active_layer_idx()).ok_or("The document has no layer")?;
    if !layer.has_pixels {
        return Err("The active layer has no pixels. Select a pixel layer or rasterize this layer.".into());
    }
    let (w, h) = (s.doc.w, s.doc.h);
    if layer.offset_x == 0 && layer.offset_y == 0 && (layer.pixels.w, layer.pixels.h) == (w, h) {
        return Ok(layer.pixels.clone_surface());
    }
    let mut out = Surface::blank(w, h);
    copy_at(&layer.pixels, &mut out, layer.offset_x, layer.offset_y);
    Ok(out)
}

/// Copies pixels to another surface at an offset. Parts outside are ignored.
fn copy_at(from: &Surface, to: &mut Surface, dx: i32, dy: i32) {
    let x0 = dx.max(0) as i64;
    let x1 = (dx as i64 + from.w as i64).min(to.w as i64);
    if x1 <= x0 {
        return;
    }
    let n = (x1 - x0) as usize * 4;
    for y in 0..from.h as i64 {
        let ty = y + dy as i64;
        if ty >= 0 && ty < to.h as i64 {
            let a = (y as usize * from.w as usize + (x0 - dx as i64) as usize) * 4;
            let b = (ty as usize * to.w as usize + x0 as usize) * 4;
            to.data[b..b + n].copy_from_slice(&from.data[a..a + n]);
        }
    }
}

fn source_image(s: &StudioSession, p: &Params) -> Result<Surface, String> {
    if p.bool("allLayers", true)? { Ok(s.composite_output()) } else { layer_on_canvas(s) }
}

/// A fast check value of an image, to find out if the pixels changed since the last command.
fn fingerprint(s: &Surface) -> u64 {
    let mut h = DefaultHasher::new();
    h.write_u32(s.w);
    h.write_u32(s.h);
    h.write(&s.data);
    h.finish()
}

/// The analyzed image. Repeated commands on the same pixels use the same analysis.
fn model_of(s: &mut StudioSession, image: Surface) -> Arc<ImageModel> {
    let key = fingerprint(&image);
    if let Some((k, m)) = &s.v5.ai.model {
        if *k == key {
            return m.clone();
        }
    }
    let m = Arc::new(ImageModel::new(image));
    s.v5.ai.model = Some((key, m.clone()));
    m
}

/// The numbers of `mode` and `output`, and the width of the soft edge. A command that needs much time calls this
/// function first, so that a wrong value gives its error at once.
fn mask_options(p: &Params) -> Result<(usize, usize, f32), String> {
    let mode = choice(p, "mode", &["replace", "add", "subtract", "intersect"], 0)?;
    Ok((mode, choice(p, "output", MASK_OUTPUTS, 0)?, p.f32("softEdge", 4.0, 0.0..=100.0)?))
}

/// Writes a mask to the selection, to the mask of the active layer or to a new channel.
fn write_mask(s: &mut StudioSession, p: &Params, label: &str, mask: &Mask8) -> Result<Value, String> {
    let (mode, output, _) = mask_options(p)?;
    let doc = &s.doc;
    let old = |i: usize| if doc.has_selection { doc.selection.data[i] } else { 0 };
    let mut new = mask.clone_mask();
    if mode > 0 && doc.selection.data.len() == new.data.len() {
        for (i, v) in new.data.iter_mut().enumerate() {
            *v = match mode {
                1 => old(i).max(*v),
                2 => old(i).min(255 - *v),
                _ => old(i).min(*v),
            };
        }
    }
    let pixels = new.data.iter().filter(|v| **v >= 128).count();
    let area = bounds(new.w as usize, new.h as usize, |i| new.data[i] >= 128);
    let any = new.data.iter().any(|v| *v > 0);
    let idx = s.active_layer_idx();
    if output == 1 || output == 3 {
        let layer = s.doc.layers.get(idx).ok_or("The document has no layer")?;
        if output == 1 && layer.flags.locked_all {
            return Err("The active layer is locked".into());
        }
    }
    s.push_history(label);
    match output {
        0 => {
            s.doc.has_selection = any;
            s.doc.selection = new;
        }
        1 => {
            s.doc.layers[idx].has_mask = true;
            s.doc.layers[idx].mask = new;
        }
        3 => {
            let mut copy = s.doc.layers[idx].clone_layer(0);
            copy.has_mask = true;
            copy.mask = new;
            copy.flags.visible = true;
            // Without this, the old layer below fills the hidden parts of the copy again.
            s.doc.layers[idx].flags.visible = false;
            insert_above(s, idx, copy);
        }
        _ => {
            let name = format!("{label} {}", s.alpha_channels.len() + 1);
            s.alpha_channels.push(crate::studio_pro3::AlphaChannel { name, mask: new, visible: false, tint: Rgba8::new(255, 0, 0, 255) });
        }
    }
    s.dirty = true;
    Ok(json!({"pixels": pixels, "bounds": area.map(area_json), "output": (MASK_OUTPUTS[output])}))
}

fn area_json(a: Area2) -> Value {
    json!([a.x0, a.y0, a.w(), a.h()])
}

fn round3(v: f32) -> f64 {
    (v as f64 * 1000.0).round() / 1000.0
}

// ---------------------------------------------------------------------------------------------
// Selection
// ---------------------------------------------------------------------------------------------

/// The last step of an object selection: closed-form matting in a band at the border gives a soft
/// mask. With the radius 0, the mask keeps the border of the graph cut.
fn soft_mask(s: &StudioSession, p: &Params, object: &Object) -> Result<Mask8, String> {
    let (_, _, radius) = mask_options(p)?;
    let hard = object.mask();
    if radius > 0.0 {
        let progress = s.v5.ai.progress.clone();
        let soft = matting::refine(object.model().image(), hard, radius, &progress.whole().part(0.7, 1.0))?.to_mask();
        // A thin object can be completely inside of the band. Then the matting has no sure object color.
        if soft.data.iter().any(|v| *v >= 128) {
            return Ok(soft);
        }
    }
    Ok(hard.as_ref().clone_mask())
}

/// True if the selection still shows this object. The soft border can be different.
fn still_selected(s: &StudioSession, object: &Object) -> bool {
    let (selection, mask) = (&s.doc.selection, object.mask());
    if !s.doc.has_selection {
        return true;
    }
    let (mut other, mut area) = (0, 0);
    for (a, b) in selection.data.iter().zip(&mask.data) {
        other += ((*a >= 128) != (*b >= 128)) as usize;
        area += (*b >= 128) as usize;
    }
    selection.data.len() == mask.data.len() && other <= 64 + area / 50
}

fn select_object(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    mask_options(p)?;
    let radius = p.f32("radius", 4.0, 0.5..=500.0)?;
    let mut hints = Vec::new();
    if let Some([x0, y0, x1, y1]) = rect(p, "rect")? {
        hints.push(Hint::Rect([x0, y0, x1, y1]));
    }
    if let Some(list) = points(p, "lasso")? {
        if list.len() < 3 {
            return Err("`lasso` needs three or more points".into());
        }
        hints.push(Hint::Lasso(list.into_iter().map(|p| p.0).collect()));
    }
    for (at, add) in points(p, "points")?.unwrap_or_default() {
        hints.push(Hint::Stroke { points: vec![at], radius, add });
    }
    if hints.is_empty() {
        let sel = &s.doc.selection;
        let area = s.doc.has_selection.then(|| bounds(sel.w as usize, sel.h as usize, |i| sel.data[i] >= 128)).flatten();
        let Some(a) = area else {
            return Err("Missing `rect`, `lasso` or `points`. Give one of them, or make a rough selection first.".into());
        };
        hints.push(Hint::Rect([a.x0 as f32, a.y0 as f32, a.x1 as f32, a.y1 as f32]));
    }
    let image = source_image(s, p)?;
    let model = model_of(s, image);
    let object = Object::select(model, hints)?;
    object.check()?;
    let mask = soft_mask(s, p, &object)?;
    let mut out = write_mask(s, p, "Select Object", &mask)?;
    out["borderQuality"] = json!(round3(object.border_quality()));
    s.v5.ai.object = Some(Arc::new(object));
    Ok(out)
}

fn refine_object(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let add = p.bool("add", true)?;
    let radius = p.f32("radius", 4.0, 0.5..=500.0)?;
    let list = points(p, "points")?.filter(|l| !l.is_empty()).ok_or("Missing `points`: the clicks or the stroke, as [[x, y], …]")?;
    let object = match &s.v5.ai.object {
        Some(o) if (o.mask().w, o.mask().h) == (s.doc.w, s.doc.h) && still_selected(s, o) => o.clone(),
        _ if s.doc.has_selection => {
            let mask = s.doc.selection.clone_mask();
            let image = s.composite_output();
            Arc::new(Object::from_mask(model_of(s, image), &mask))
        }
        _ => return Err("Select an object first".into()),
    };
    let new = object.correct(Hint::Stroke { points: list.into_iter().map(|p| p.0).collect(), radius, add });
    let mask = soft_mask(s, p, &new)?;
    let mut out = write_mask(s, p, "Correct Object Selection", &mask)?;
    out["borderQuality"] = json!(round3(new.border_quality()));
    s.v5.ai.object = Some(Arc::new(new));
    Ok(out)
}

fn candidates(s: &mut StudioSession, image: Surface) -> Result<Vec<Candidate>, String> {
    let model = model_of(s, image);
    let progress = s.v5.ai.progress.clone();
    subject::find(&model, 4, &progress.whole())
}

fn candidate_json(c: &Candidate) -> Value {
    json!({"confidence": round3(c.confidence), "coverage": round3(c.coverage), "bounds": area_json(c.bounds)})
}

fn auto_subject(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    mask_options(p)?;
    let k = p.u32("candidate", 0, 0..=3)? as usize;
    let image = source_image(s, p)?;
    let list = candidates(s, image)?;
    if list.is_empty() {
        return Err("No subject stands out from the background. Use Select Object with a rectangle.".into());
    }
    let Some(c) = list.get(k) else {
        return Err(format!("`candidate` must be below {}: the image has {} candidates", list.len(), list.len()));
    };
    let mask = soft_mask(s, p, &c.object)?;
    let mut out = write_mask(s, p, "Select Subject", &mask)?;
    out["has_selection"] = json!(s.doc.has_selection);
    out["confidence"] = json!(round3(c.confidence));
    out["candidate"] = json!(k);
    out["candidates"] = list.iter().map(candidate_json).collect();
    s.v5.ai.object = Some(Arc::new(c.object.clone()));
    s.v5.ai.candidates = Arc::new(list);
    Ok(out)
}

fn refine_hair(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let radius = p.f32("radius", 10.0, 1.0..=100.0)?;
    if !s.doc.has_selection {
        return Err("Select the object first".into());
    }
    let image = source_image(s, p)?;
    let progress = s.v5.ai.progress.clone();
    let alpha = matting::refine(&image, &s.doc.selection, radius, &progress.whole())?;
    let mask = alpha.to_mask();
    let soft = mask.data.iter().filter(|v| **v > 0 && **v < 255).count();
    let mut out = write_mask(s, &Params(&json!({"output": p.str_or("output", "selection")?})), "Refine Hair", &mask)?;
    out["softPixels"] = json!(soft);
    Ok(out)
}

fn remove_background(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let radius = p.f32("radius", 6.0, 0.0..=100.0)?;
    let decontaminate = p.bool("decontaminate", true)?;
    let idx = s.active_layer_idx();
    let image = layer_on_canvas(s)?;
    let layer = &s.doc.layers[idx];
    if layer.flags.locked_all || (decontaminate && layer.flags.locked_pixels) {
        return Err("The active layer is locked".into());
    }
    let progress = s.v5.ai.progress.clone();
    let (mask, confidence) = if s.doc.has_selection {
        (s.doc.selection.clone_mask(), None)
    } else {
        let list = candidates(s, image.clone_surface())?;
        let c = list.first().ok_or("No subject stands out from the background. Select the subject first.")?;
        (c.object.mask().as_ref().clone_mask(), Some(c.confidence))
    };
    let alpha = if radius > 0.0 { matting::refine(&image, &mask, radius, &progress.whole().part(0.5, 0.9))? } else { Plane::from_mask(&mask) };
    let new_mask = alpha.to_mask();
    let visible = new_mask.data.iter().filter(|v| **v >= 128).count();
    if visible == 0 {
        return Err("The subject has no visible pixel".into());
    }
    let pixels = decontaminate.then(|| {
        let clean = matting::foreground(&image, &alpha);
        let layer = &s.doc.layers[idx];
        let mut out = layer.pixels.clone_surface();
        for y in 0..out.h {
            for x in 0..out.w {
                let (dx, dy) = (x as i32 + layer.offset_x, y as i32 + layer.offset_y);
                if dx >= 0 && dy >= 0 && (dx as u32) < clean.w && (dy as u32) < clean.h && new_mask.get(dx as u32, dy as u32) > 0 {
                    let (c, a) = (clean.get_pixel(dx as u32, dy as u32), out.get_pixel(x, y).a);
                    out.set_pixel(x, y, Rgba8::new(c.r, c.g, c.b, a));
                }
            }
        }
        out
    });
    s.push_history("Remove Background");
    let layer = &mut s.doc.layers[idx];
    if let Some(px) = pixels {
        layer.pixels = px;
    }
    layer.has_mask = true;
    layer.mask = new_mask;
    s.doc.has_selection = false;
    s.dirty = true;
    let area = bounds(s.doc.w as usize, s.doc.h as usize, |i| alpha.data[i] >= 0.5);
    Ok(json!({"pixels": visible, "bounds": area.map(area_json), "confidence": confidence.map(round3), "decontaminated": decontaminate}))
}

// ---------------------------------------------------------------------------------------------
// Fill
// ---------------------------------------------------------------------------------------------

struct FillJob {
    label: &'static str,
    /// The pixels to replace, in document coordinates.
    hole: Mask8,
    /// The pixels that can give patches. `None` allows all opaque pixels.
    source: Option<Mask8>,
    reach: Option<usize>,
    options: Options,
    /// 0: the active layer, 1: a new layer, 2: a copy of the active layer.
    output: usize,
    all_layers: bool,
}

/// Fills a part of the canvas and writes the result to a layer.
fn run_fill(s: &mut StudioSession, job: FillJob) -> Result<Value, String> {
    let (w, h) = (s.doc.w as usize, s.doc.h as usize);
    let idx = s.active_layer_idx();
    let layer = s.doc.layers.get(idx).ok_or("The document has no layer")?;
    if job.output == 0 && (layer.flags.locked_all || layer.flags.locked_pixels) {
        return Err("The active layer is locked".into());
    }
    if job.output != 1 && !layer.has_pixels {
        return Err("The active layer has no pixels. Select a pixel layer, or use the output `newLayer`.".into());
    }
    let area = bounds(w, h, |i| job.hole.data[i] > 0).ok_or("The area to fill is empty")?;
    let image = if job.all_layers { s.composite_output() } else { layer_on_canvas(s)? };
    let hole: Vec<bool> = job.hole.data.iter().map(|v| *v > 0).collect();
    let source: Vec<bool> = match &job.source {
        Some(m) => m.data.iter().map(|v| *v >= 128).collect(),
        None => vec![true; w * h],
    };
    let progress = s.v5.ai.progress.clone();
    let filled = fill::fill_near(&image, &hole, &source, job.reach, &job.options, &progress.whole())?;
    // The border pixels of a selection are partly selected, but they show the old object. Only
    // very soft parts keep a part of the old color.
    let strength = |v: u8| (v as u32 * 4).min(255) as u8;
    let count = hole.iter().filter(|v| **v).count();
    s.push_history(job.label);
    if job.output == 1 {
        let mut px = Surface::blank(area.w() as u32, area.h() as u32);
        for y in 0..px.h {
            for x in 0..px.w {
                let (dx, dy) = (x + area.x0 as u32, y + area.y0 as u32);
                let c = filled.get_pixel(dx, dy);
                px.set_pixel(x, y, Rgba8::new(c.r, c.g, c.b, strength(job.hole.get(dx, dy))));
            }
        }
        let mut layer = Layer::new_raster(0, b"Content-Aware Fill", 1, 1, Rgba8::transparent());
        (layer.offset_x, layer.offset_y) = (area.x0 as i32, area.y0 as i32);
        layer.pixels = px;
        insert_above(s, idx, layer);
    } else {
        let mut at = idx;
        if job.output == 2 {
            let mut copy = s.doc.layers[idx].clone_layer(0);
            copy.name.extend_from_slice(b" Fill");
            at = insert_above(s, idx, copy);
        }
        let layer = &mut s.doc.layers[at];
        // The layer grows when the area is partly outside of it.
        let (lx0, ly0) = (layer.offset_x.min(area.x0 as i32), layer.offset_y.min(area.y0 as i32));
        let lx1 = (layer.offset_x + layer.pixels.w as i32).max(area.x1 as i32);
        let ly1 = (layer.offset_y + layer.pixels.h as i32).max(area.y1 as i32);
        let mut px = Surface::blank((lx1 - lx0) as u32, (ly1 - ly0) as u32);
        copy_at(&layer.pixels, &mut px, layer.offset_x - lx0, layer.offset_y - ly0);
        for y in area.y0..area.y1 {
            for x in area.x0..area.x1 {
                let m = strength(job.hole.get(x as u32, y as u32));
                if m > 0 {
                    let (px_x, px_y) = ((x as i32 - lx0) as u32, (y as i32 - ly0) as u32);
                    px.set_pixel(px_x, px_y, mix(px.get_pixel(px_x, px_y), filled.get_pixel(x as u32, y as u32), m));
                }
            }
        }
        (layer.offset_x, layer.offset_y) = (lx0, ly0);
        layer.pixels = px;
    }
    s.dirty = true;
    Ok(
        json!({"pixels": count, "bounds": area_json(area), "output": (["current", "newLayer", "duplicate"][job.output]), "layer": s.doc.layers[s.active_layer_idx()].id}),
    )
}

/// Inserts a layer above another one and makes it active.
fn insert_above(s: &mut StudioSession, idx: usize, mut layer: Layer) -> usize {
    layer.id = s.doc.next_layer_id;
    layer.parent_id = s.doc.layers[idx].parent_id;
    s.doc.next_layer_id += 1;
    s.doc.layers.insert(idx + 1, layer);
    s.doc.active_layer = idx + 1;
    idx + 1
}

fn content_aware_fill(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    if !s.doc.has_selection {
        return Err("Select the area to fill first".into());
    }
    let mut sampling = choice(p, "sampling", &["auto", "rectangular", "custom"], 0)?;
    if p.has("margin") && !p.has("sampling") {
        sampling = 1;
    }
    let margin = p.u32("margin", 200, 0..=4000)?.max(8) as usize;
    let area = rect(p, "sampleRect")?;
    let source = match area {
        None if sampling == 2 => return Err("Missing `sampleRect`: the sampling area as [x, y, width, height]".into()),
        None => None,
        Some([x0, y0, x1, y1]) => {
            let mut m = Mask8::new(s.doc.w, s.doc.h, 0);
            let inside = |v: f32, a: f32, b: f32| v + 0.5 >= a && v + 0.5 < b;
            for (i, v) in m.data.iter_mut().enumerate() {
                let (x, y) = ((i % s.doc.w as usize) as f32, (i / s.doc.w as usize) as f32);
                *v = if inside(x, x0, x1) && inside(y, y0, y1) { 255 } else { 0 };
            }
            Some(m)
        }
    };
    let reach = match (sampling, &source) {
        (_, Some(_)) => Some(s.doc.w.max(s.doc.h) as usize),
        (1, _) => Some(margin),
        _ => None,
    };
    let output = if p.bool("newLayer", false)? { 1 } else { choice(p, "output", &["current", "newLayer", "duplicate"], 0)? };
    let all_layers = p.bool("allLayers", false)?;
    let options = fill_options(p)?;
    let hole = s.doc.selection.clone_mask();
    let mut out = run_fill(s, FillJob { label: "Content-Aware Fill", hole, source, reach, options, output, all_layers })?;
    out["method"] = json!("patch synthesis");
    Ok(out)
}

fn remove_stroke(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let radius = p.f32("radius", 12.0, 0.5..=500.0)?;
    let list = points(p, "points")?.filter(|l| !l.is_empty()).ok_or("Missing `points`: the stroke, as [[x, y], …]")?;
    let list: Vec<[f32; 2]> = list.into_iter().map(|p| p.0).collect();
    let mut hole = Mask8::new(s.doc.w, s.doc.h, 0);
    let (w, h) = (s.doc.w as usize, s.doc.h as usize);
    segment::for_stroke(&list, radius, 1.0, w, h, |i| hole.data[i] = 255);
    if s.doc.has_selection {
        hole.data.iter_mut().zip(&s.doc.selection.data).for_each(|(h, s)| *h = (*h).min(*s));
    }
    let output = choice(p, "output", &["current", "newLayer", "duplicate"], 0)?;
    let all_layers = p.bool("allLayers", false)?;
    run_fill(s, FillJob { label: "Remove Tool", hole, source: None, reach: None, options: fill_options(p)?, output, all_layers })
}

fn remove_object(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let grow = p.u32("grow", 4, 0..=100)?;
    if !s.doc.has_selection {
        return Err("Select the object first".into());
    }
    let (w, h) = (s.doc.w as usize, s.doc.h as usize);
    let inside: Vec<bool> = s.doc.selection.data.iter().map(|v| *v >= 64).collect();
    let d = distance_to(&inside, w, h);
    let mut hole = Mask8::new(s.doc.w, s.doc.h, 0);
    hole.data.iter_mut().zip(&d.data).for_each(|(o, d)| *o = if *d <= grow as f32 { 255 } else { 0 });
    let output = choice(p, "output", &["current", "newLayer", "duplicate"], 0)?;
    let all_layers = p.bool("allLayers", false)?;
    let out = run_fill(s, FillJob { label: "Remove Object", hole, source: None, reach: None, options: fill_options(p)?, output, all_layers })?;
    s.doc.has_selection = false;
    Ok(out)
}

fn fill_transparent(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let options = fill_options(p)?;
    let image = s.composite_output();
    let mut hole = Mask8::new(s.doc.w, s.doc.h, 0);
    hole.data.iter_mut().zip(image.data.chunks_exact(4)).for_each(|(o, p)| *o = if p[3] < 250 { 255 } else { 0 });
    if !hole.data.contains(&255) {
        return Err("The image has no transparent area".into());
    }
    let reach = Some(s.doc.w.max(s.doc.h) as usize);
    run_fill(s, FillJob { label: "Fill Transparent Areas", hole, source: None, reach, options, output: 1, all_layers: true })
}

fn expand(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let side = |key: &str| p.u32(key, 0, 0..=8000);
    let (mut left, mut top, mut right, mut bottom) = (side("left")?, side("top")?, side("right")?, side("bottom")?);
    let percent = p.u32("pad_pct", 20, 1..=100)?;
    if left + top + right + bottom == 0 {
        (left, right) = (s.doc.w * percent / 100, s.doc.w * percent / 100);
        (top, bottom) = (s.doc.h * percent / 100, s.doc.h * percent / 100);
    }
    let (w, h) = (s.doc.w + left + right, s.doc.h + top + bottom);
    if (w, h) == (s.doc.w, s.doc.h) {
        return Err("The image is too small for this percentage. Give `left`, `top`, `right` or `bottom` in pixels.".into());
    }
    if w > 16384 || h > 16384 || w as u64 * h as u64 > 100_000_000 {
        return Err(format!("The new size {w} x {h} is too large. The limit is 16384 pixels for each side and 100 megapixels."));
    }
    let options = fill_options(p)?;
    let old = s.composite_output();
    let mut canvas = Surface::blank(w, h);
    copy_at(&old, &mut canvas, left as i32, top as i32);
    let inside = |i: usize| {
        let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
        x >= left && y >= top && x < left + old.w && y < top + old.h
    };
    let hole: Vec<bool> = (0..w as usize * h as usize).map(|i| !inside(i)).collect();
    let progress = s.v5.ai.progress.clone();
    let mut px = fill::fill(&canvas, &hole, &vec![true; hole.len()], &options, &progress.whole())?;
    px.data.chunks_exact_mut(4).zip(&hole).filter(|(_, h)| !**h).for_each(|(p, _)| p.fill(0));
    let grow = |m: &Mask8| {
        let mut out = Mask8::new(w, h, 0);
        for y in 0..m.h.min(old.h) {
            let (a, b) = (y as usize * m.w as usize, (y + top) as usize * w as usize + left as usize);
            let n = m.w.min(old.w) as usize;
            out.data[b..b + n].copy_from_slice(&m.data[a..a + n]);
        }
        out
    };
    s.push_history("Content-Aware Expand");
    let (dx, dy) = (left as i32, top as i32);
    for l in &mut s.doc.layers {
        l.offset_x += dx;
        l.offset_y += dy;
        if l.has_mask {
            l.mask = grow(&l.mask);
        }
    }
    s.doc.selection = grow(&s.doc.selection);
    for g in &mut s.doc.guides {
        g.pos_px += if g.horizontal { dy } else { dx };
    }
    s.alpha_channels.iter_mut().for_each(|c| c.mask = grow(&c.mask));
    s.vector_masks.values_mut().for_each(|m| *m = grow(&*m));
    for spec in s.type_specs.values_mut() {
        spec.x += dx;
        spec.y += dy;
    }
    for slice in &mut s.web_slices {
        slice.x += left;
        slice.y += top;
    }
    shift_paths(s, dx as f32, dy as f32);
    (s.doc.w, s.doc.h) = (w, h);
    let mut layer = Layer::new_raster(0, b"Content-Aware Expand", 1, 1, Rgba8::transparent());
    layer.pixels = px;
    layer.id = s.doc.next_layer_id;
    s.doc.next_layer_id += 1;
    s.doc.layers.push(layer);
    s.doc.active_layer = s.doc.layers.len() - 1;
    s.v5.ai.object = None;
    s.v5.ai.candidates = Default::default();
    s.dirty = true;
    Ok(json!({"ok": true, "w": w, "h": h, "left": left, "top": top, "right": right, "bottom": bottom, "layer": s.doc.layers[s.doc.active_layer].id}))
}

fn shift_paths(s: &mut StudioSession, dx: f32, dy: f32) {
    for path in &mut s.paths {
        for n in &mut path.nodes {
            n.x += dx;
            n.y += dy;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Repair
// ---------------------------------------------------------------------------------------------

fn reduce_noise(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let strength = p.u32("strength", 36, 0..=100)?;
    let method = [Method::NonLocalMeans, Method::Wavelet][choice(p, "method", &["nonLocalMeans", "wavelet"], 0)?];
    let color = p.u32("color", 50, 0..=100)?;
    let detail = p.u32("detail", 10, 0..=100)?;
    // 50 % removes noise of the measured strength.
    let set = Settings { method, luminance: strength as f32 / 50.0, color: color as f32 / 50.0, detail: detail as f32 / 100.0 };
    let progress = s.v5.ai.progress.clone();
    let mut found = denoise::Noise { luminance: 0.0, color: 0.0 };
    edit_active(s, "Reduce Noise", |old| {
        let (new, noise) = denoise::denoise(old, &set, &progress.whole())?;
        found = noise;
        Ok(new)
    })?;
    Ok(
        json!({"strength": strength, "noiseLuminance": round3(found.luminance), "noiseColor": round3(found.color), "method": if method == Method::Wavelet { "wavelet" } else { "nonLocalMeans" }}),
    )
}

fn auto_straighten(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let limit = p.f32("limit", 15.0, 1.0..=30.0)?;
    let corners = choice(p, "corners", &["transparent", "fill"], 0)?;
    let image = layer_on_canvas(s)?;
    let t = tone::tilt(&image, limit).ok_or("The image has no clear horizontal or vertical line")?;
    let crop = tone::level_crop(s.doc.w, s.doc.h, t.degrees);
    let mut out =
        json!({"degrees": round3(-t.degrees), "tilt": round3(t.degrees), "confidence": round3(t.confidence), "lines": t.lines, "crop": crop});
    if t.degrees.abs() < 0.02 {
        out["changed"] = json!(false);
        return Ok(out);
    }
    let progress = s.v5.ai.progress.clone();
    edit_active(s, "Auto Straighten", |old| {
        let new = tone::rotate(old, -t.degrees);
        if corners == 0 {
            return Ok(new);
        }
        let hole: Vec<bool> = new.data.chunks_exact(4).zip(old.data.chunks_exact(4)).map(|(n, o)| n[3] < 250 && o[3] >= 250).collect();
        fill::fill(&new, &hole, &vec![true; hole.len()], &Options::default(), &progress.whole())
    })?;
    out["changed"] = json!(true);
    Ok(out)
}

fn dehaze(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let strength = p.u32("strength", 80, 0..=100)?;
    let progress = s.v5.ai.progress.clone();
    let mut air = [0; 3];
    edit_active(s, "Dehaze", |old| {
        let (new, a) = tone::dehaze(old, strength as f32 / 100.0, &progress.whole())?;
        air = a;
        Ok(new)
    })?;
    Ok(json!({"strength": strength, "hazeColor": air}))
}

fn low_light(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let strength = p.u32("strength", 70, 0..=100)?;
    let mut means = [0.0; 2];
    edit_active(s, "Brighten Low Light", |old| {
        let new = tone::low_light(old, strength as f32 / 100.0);
        means = [super::img::luma(old).mean(), super::img::luma(&new).mean()];
        Ok(new)
    })?;
    Ok(json!({"strength": strength, "meanBefore": round3(means[0]), "meanAfter": round3(means[1])}))
}

fn auto_white_balance(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    use tone::Estimator::*;
    let k = choice(p, "method", ESTIMATORS, 0)?;
    let strength = p.u32("strength", 100, 0..=100)?;
    let mut light = [1.0; 3];
    edit_active(s, "Auto White Balance", |old| {
        light = tone::light_color(old, [Combined, GrayWorld, WhitePatch, ShadesOfGray, GrayEdge][k]);
        Ok(tone::white_balance(old, light, strength as f32 / 100.0))
    })?;
    Ok(json!({"method": ESTIMATORS[k], "light": light.map(round3)}))
}

fn color_transfer(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let path = p.required_str("path")?;
    let transport = choice(p, "method", &["optimalTransport", "statistics"], 0)? == 0;
    let strength = p.u32("strength", 100, 0..=100)?;
    let bytes = s.io.read(std::path::Path::new(path))?;
    let decoded = image::load_from_memory(&bytes).map_err(|e| format!("Cannot read the image {path}: {e}"))?.to_rgba8();
    let mut reference = Surface::blank(decoded.width(), decoded.height());
    reference.data.copy_from_slice(decoded.as_raw());
    let progress = s.v5.ai.progress.clone();
    edit_active(s, "Match Color", |old| tone::transfer_color(old, &reference, transport, strength as f32 / 100.0, &progress.whole()))?;
    Ok(json!({"reference": [reference.w, reference.h], "method": if transport { "optimalTransport" } else { "statistics" }, "strength": strength}))
}

fn select_sky(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let image = source_image(s, p)?;
    let model = model_of(s, image);
    let object = scene::sky(&model).ok_or("No region at the top of the image looks like sky")?;
    let mut out = write_mask(s, p, "Select Sky", object.mask())?;
    out["borderQuality"] = json!(round3(object.border_quality()));
    s.v5.ai.object = Some(Arc::new(object));
    Ok(out)
}

fn similar_regions(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let tolerance = p.u32("tolerance", 25, 0..=100)? as f32 / 100.0;
    if !s.doc.has_selection {
        return Err("Select an example of the color first".into());
    }
    let image = source_image(s, p)?;
    let model = model_of(s, image);
    // A region is an example when the selection has more than half of it.
    let sp = model.superpixels();
    let (fw, fh) = (s.doc.w as usize, s.doc.h as usize);
    let mut votes = vec![[0u32; 2]; sp.len()];
    for y in 0..sp.h {
        for x in 0..sp.w {
            let (dx, dy) = ((x * fw / sp.w).min(fw - 1), (y * fh / sp.h).min(fh - 1));
            votes[sp.at(x, y)][(s.doc.selection.get(dx as u32, dy as u32) >= 128) as usize] += 1;
        }
    }
    let marked: Vec<bool> = votes.iter().map(|v| v[1] > v[0]).collect();
    let object = restore::similar(&model, &marked, tolerance).ok_or("The selection is too small to give a color")?;
    let options = json!({"output": p.str_or("output", "selection")?});
    let out = write_mask(s, &Params(&options), "Select Similar Regions", object.mask())?;
    s.v5.ai.object = Some(Arc::new(object));
    Ok(out)
}

/// Reads the strokes as `[{"color": "#rrggbb", "points": [[x, y], …], "radius": 4}, …]`.
fn colorize(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let radius = p.f32("radius", 4.0, 0.5..=500.0)?;
    let strength = p.u32("strength", 100, 0..=100)?;
    let list = p
        .array("scribbles")?
        .filter(|l| !l.is_empty())
        .ok_or("Missing `scribbles`: a list such as [{\"color\": \"#aa5533\", \"points\": [[10, 20], [30, 40]]}]")?;
    if list.len() > 10_000 {
        return Err("`scribbles` has too many strokes".into());
    }
    let layer = s.doc.layers.get(s.active_layer_idx()).ok_or("The document has no layer")?;
    let (ox, oy) = (layer.offset_x as f32, layer.offset_y as f32);
    let mut scribbles = Vec::new();
    for v in list {
        let q = Params(v);
        if !q.has("color") {
            return Err("A scribble has no `color`".into());
        }
        let c = q.color("color", Rgba8::black())?;
        let at = points(&q, "points")?.filter(|l| !l.is_empty()).ok_or("A scribble has no `points`")?;
        let points = at.into_iter().map(|(p, _)| [p[0] - ox, p[1] - oy]).collect();
        scribbles.push(restore::Scribble { points, radius: q.f32("radius", radius, 0.5..=500.0)?, color: [c.r, c.g, c.b] });
    }
    let progress = s.v5.ai.progress.clone();
    edit_active(s, "Colorize", |old| {
        let mut new = restore::colorize(old, &scribbles, &progress.whole())?;
        let t = (strength * 255 / 100) as u8;
        for (n, o) in new.data.chunks_exact_mut(4).zip(old.data.chunks_exact(4)) {
            let c = mix(Rgba8::new(o[0], o[1], o[2], o[3]), Rgba8::new(n[0], n[1], n[2], n[3]), t);
            n.copy_from_slice(&[c.r, c.g, c.b, c.a]);
        }
        Ok(new)
    })?;
    Ok(json!({"scribbles": scribbles.len()}))
}

fn reduce_jpeg(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let strength = p.u32("strength", 50, 0..=100)?;
    let progress = s.v5.ai.progress.clone();
    let mut level = 0.0;
    edit_active(s, "Reduce JPEG Artifacts", |old| {
        let (new, l) = restore::clean_jpeg(old, strength as f32 / 50.0, &progress.whole())?;
        level = l;
        Ok(new)
    })?;
    Ok(json!({"strength": strength, "blockiness": round3(level)}))
}

fn deblur(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let motion = choice(p, "kind", &["gaussian", "motion"], 0)? == 1;
    let radius = p.f32("radius", 1.5, 0.3..=10.0)?;
    let (length, angle) = (p.f32("length", 10.0, 1.0..=100.0)?, p.f32("angle", 0.0, -180.0..=180.0)?);
    let rounds = p.u32("rounds", 20, 1..=200)?;
    let smooth = p.u32("smooth", 20, 0..=100)? as f32 / 100.0 * 0.03;
    let blur = if motion { scene::Blur::Motion(length, angle) } else { scene::Blur::Gaussian(radius) };
    let progress = s.v5.ai.progress.clone();
    let mut sharp = [0.0; 2];
    edit_active(s, "Reduce Blur", |old| {
        let new = scene::deblur(old, blur, rounds as usize, smooth, &progress.whole())?;
        let detail = |s: &Surface| {
            let y = super::img::luma(s);
            y.zip(&y.gauss(1.0), |a, b| (a - b).abs()).mean()
        };
        sharp = [detail(old), detail(&new)];
        Ok(new)
    })?;
    Ok(
        json!({"kind": if motion { "motion" } else { "gaussian" }, "rounds": rounds, "detailBefore": round3(sharp[0]), "detailAfter": round3(sharp[1])}),
    )
}

fn auto_tone(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let strength = p.u32("strength", 60, 0..=100)?;
    let progress = s.v5.ai.progress.clone();
    let mut means = [0.0; 2];
    edit_active(s, "Auto Tone", |old| {
        let new = scene::fuse_exposures(old, strength as f32 / 100.0, &progress.whole())?;
        means = [super::img::luma(old).mean(), super::img::luma(&new).mean()];
        Ok(new)
    })?;
    Ok(json!({"strength": strength, "meanBefore": round3(means[0]), "meanAfter": round3(means[1])}))
}

/// Selects the suggested crop, so that the command Crop to Selection can use it.
fn auto_crop(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let own = s.doc.w as f32 / s.doc.h as f32;
    let ratio = [None, Some(own), Some(1.0), Some(1.5), Some(4.0 / 3.0), Some(0.8), Some(16.0 / 9.0)][choice(p, "ratio", RATIOS, 0)?];
    let k = p.u32("candidate", 0, 0..=3)? as usize;
    let image = s.composite_output();
    let model = model_of(s, image);
    let list = scene::crops(&model, &subject::saliency(&model), ratio, 4);
    let c = list.get(k).ok_or_else(|| {
        if list.is_empty() {
            "Nothing stands out in the image, so there is no crop to suggest".to_string()
        } else {
            format!("`candidate` must be below {}", list.len())
        }
    })?;
    let [x, y, w, h] = c.rect;
    let mut mask = Mask8::new(s.doc.w, s.doc.h, 0);
    for yy in y..(y + h).min(s.doc.h) {
        for xx in x..(x + w).min(s.doc.w) {
            mask.set(xx, yy, 255);
        }
    }
    s.push_history("Suggest Crop");
    s.doc.has_selection = true;
    s.doc.selection = mask;
    s.dirty = true;
    Ok(
        json!({"crop": c.rect, "score": round3(c.score), "suggestions": list.iter().map(|c| json!({"crop": c.rect, "score": round3(c.score)})).collect::<Vec<_>>()}),
    )
}

fn palette(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let count = p.u32("count", 6, 1..=16)? as usize;
    let list = tone::palette(&s.composite_output(), count);
    if list.is_empty() {
        return Err("The image has no opaque pixel".into());
    }
    let colors: Vec<Value> = list
        .iter()
        .map(|c| json!({"hex": format!("#{:02x}{:02x}{:02x}", c.color[0], c.color[1], c.color[2]), "rgb": c.color, "name": c.name, "share": round3(c.share)}))
        .collect();
    Ok(json!({"count": colors.len(), "colors": colors}))
}

#[cfg(test)]
mod tests {
    use super::super::img::Rng;
    use super::super::testimg::{iou, object_scene, psnr_where};
    use super::*;
    use crate::rt_core::doc::LayerKind;

    /// A session with one layer that shows an object, and the true mask of the object.
    fn scene() -> (StudioSession, Plane) {
        let (px, truth) = object_scene(320, 210, 3.0);
        let mut s = StudioSession::new_blank("t", 320, 210, Rgba8::white());
        s.doc.layers[0].pixels = px;
        (s, truth)
    }

    fn run(s: &mut StudioSession, id: &str, p: Value) -> Value {
        s.dispatch(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
    }

    /// A command that fails must not change the document or the history.
    fn fails(s: &mut StudioSession, id: &str, p: Value, text: &str) {
        let before = (s.past.len(), s.dirty, s.doc.layers.len(), s.doc.selection.data.clone(), s.doc.layers[0].pixels.data.clone());
        let e = s.dispatch(id, &p).expect_err(id);
        assert!(e.contains(text), "{id}: {e}");
        assert_eq!(before, (s.past.len(), s.dirty, s.doc.layers.len(), s.doc.selection.data.clone(), s.doc.layers[0].pixels.data.clone()));
    }

    #[test]
    fn an_object_is_selected_corrected_and_undone() {
        let (mut s, truth) = scene();
        let out = run(&mut s, "ai.selectObject", json!({"rect": [90, 40, 130, 140]}));
        assert!(iou(&s.doc.selection, &truth) > 0.97, "{}", iou(&s.doc.selection, &truth));
        assert!(out["pixels"].as_u64().unwrap() > 1000 && out["bounds"].is_array());
        let first = s.doc.selection.data.clone();
        run(&mut s, "ai.refineObject", json!({"points": [[20, 20]], "add": true, "radius": 6}));
        assert!(s.doc.selection.get(20, 20) > 200);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc.selection.data, first);
        run(&mut s, "ai.selectObject", json!({"rect": [90, 40, 130, 140], "output": "layerMask"}));
        assert!(s.doc.layers[0].has_mask);
        run(
            &mut s,
            "ai.selectObject",
            json!({"points": [{"x": 150, "y": 90}, {"x": 150, "y": 135}, {"x": 10, "y": 10, "add": false}], "output": "channel"}),
        );
        assert_eq!(s.alpha_channels.len(), 1);
        fails(&mut s, "ai.selectObject", json!({"rect": [1, 2, 3]}), "rect");
        fails(&mut s, "ai.selectObject", json!({"rect": [900, 900, 5, 5]}), "outside");
        let mut empty = StudioSession::new_blank("t", 80, 60, Rgba8::white());
        for hint in [json!({"rect": [20, 20, 30, 20]}), json!({"rect": [2, 30, 5, 9]}), json!({"lasso": [[9, 9], [60, 12], [30, 50]]})] {
            fails(&mut empty, "ai.selectObject", hint, "no object");
        }
        assert!(empty.past.is_empty() && !empty.doc.has_selection);
        fails(&mut s, "ai.refineObject", json!({}), "Missing `points`");
        fails(&mut s, "ai.selectObject", json!({"points": [[10, 10]], "mode": "other"}), "mode");
    }

    #[test]
    fn an_object_goes_to_a_new_layer_with_a_soft_mask() {
        let (mut s, truth) = scene();
        let input = json!({"rect": [90, 40, 130, 140], "output": "newLayer"});
        let out = run(&mut s, "ai.selectObject", input.clone());
        assert_eq!((&out["output"], s.doc.layers.len(), s.doc.active_layer), (&json!("newLayer"), 2, 1));
        assert!(s.doc.layers[1].has_mask && s.doc.layers[1].flags.visible && !s.doc.layers[0].flags.visible);
        let mask = &s.doc.layers[1].mask;
        assert!(iou(mask, &truth) > 0.97, "{}", iou(mask, &truth));
        let soft = |m: &Mask8| m.data.iter().filter(|v| **v > 20 && **v < 235).count();
        assert!(soft(mask) > 50, "{}", soft(mask));
        assert!(!s.doc.has_selection);
        run(&mut s, "edit.undo", json!({}));
        assert!(s.doc.layers.len() == 1 && s.doc.layers[0].flags.visible);
        fails(&mut s, "ai.selectObject", json!({"rect": [90, 40, 130, 140], "softEdge": 900}), "softEdge");
    }

    #[test]
    fn a_correction_uses_the_selection_of_the_person() {
        let (mut s, truth) = scene();
        run(&mut s, "ai.selectObject", json!({"rect": [90, 40, 130, 140]}));
        // The selection changes with a different tool, so the last object is not correct any more.
        run(&mut s, "select.rect", json!({"x": 5, "y": 130, "w": 70, "h": 75}));
        run(&mut s, "ai.refineObject", json!({"points": [[280, 30]], "radius": 8}));
        assert!(s.doc.selection.get(280, 30) > 200 && s.doc.selection.get(40, 168) > 200);
        assert!(iou(&s.doc.selection, &truth) < 0.5, "the old object must not come back");
    }

    #[test]
    fn a_selection_command_without_input_names_the_missing_parameter() {
        let (mut s, truth) = scene();
        fails(&mut s, "ai.selectObject", json!({}), "Missing `rect`");
        fails(&mut s, "ai.refineHair", json!({}), "Select the object first");
        run(&mut s, "select.rect", json!({"x": 90, "y": 40, "w": 130, "h": 140}));
        run(&mut s, "ai.selectObject", json!({}));
        assert!(iou(&s.doc.selection, &truth) > 0.97);
    }

    #[test]
    fn the_subject_command_selects_a_candidate() {
        let (mut s, truth) = scene();
        let out = run(&mut s, "image.ai.autoSubject", json!({}));
        assert_eq!(out["has_selection"], json!(true));
        assert!(out["confidence"].as_f64().unwrap() > 0.6);
        assert!(iou(&s.doc.selection, &truth) > 0.97);
        assert!(!s.v5.ai.candidates.is_empty());
        run(&mut s, "image.ai.autoSubject", json!({"mode": "subtract"}));
        assert!(!s.doc.has_selection || s.doc.selection.data.iter().filter(|v| **v > 200).count() == 0);
        let mut flat = StudioSession::new_blank("t", 60, 40, Rgba8::white());
        fails(&mut flat, "image.ai.autoSubject", json!({}), "No subject");
        fails(&mut flat, "image.ai.autoSubject", json!({"candidate": 9}), "candidate");
    }

    #[test]
    fn the_background_is_hidden_with_a_mask_and_hair_is_refined() {
        let (mut s, truth) = scene();
        let out = run(&mut s, "ai.removeBackground", json!({}));
        assert!(s.doc.layers[0].has_mask && iou(&s.doc.layers[0].mask, &truth) > 0.97);
        assert_eq!(out["decontaminated"], json!(true));
        let merged = s.composite_output();
        assert!(merged.get_pixel(5, 5).a < 5 && merged.get_pixel(150, 110).a == 255);
        run(&mut s, "edit.undo", json!({}));
        assert!(!s.doc.layers[0].has_mask);
        run(&mut s, "ai.selectObject", json!({"rect": [90, 40, 130, 140]}));
        let out = run(&mut s, "ai.refineHair", json!({"radius": 5}));
        assert!(out["softPixels"].as_u64().unwrap() > 50 && iou(&s.doc.selection, &truth) > 0.95);
        s.doc.layers[0].flags.locked_all = true;
        fails(&mut s, "ai.removeBackground", json!({}), "locked");
    }

    fn textured() -> StudioSession {
        let mut s = StudioSession::new_blank("t", 160, 120, Rgba8::white());
        let mut rng = Rng(4);
        for (i, p) in s.doc.layers[0].pixels.data.chunks_exact_mut(4).enumerate() {
            let (x, y) = (i % 160, i / 160);
            let v = if (x / 8 + y / 8) % 2 == 0 { 190.0 } else { 90.0 } + rng.normal();
            p.copy_from_slice(&[v as u8, (v * 0.7) as u8, 60, 255]);
        }
        s
    }

    #[test]
    fn the_fill_restores_a_texture_on_the_layer_or_on_a_new_layer() {
        let clean = textured().doc.layers[0].pixels.clone_surface();
        for (output, layers) in [("current", 1), ("newLayer", 2), ("duplicate", 2)] {
            let mut s = textured();
            for y in 50..70 {
                for x in 60..90 {
                    s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(0, 0, 255, 255));
                }
            }
            let broken = s.doc.layers[0].pixels.data.clone();
            fails(&mut s, "edit.contentAwareFill", json!({}), "Select the area");
            run(&mut s, "select.rect", json!({"x": 60, "y": 50, "w": 30, "h": 20}));
            let steps = s.past.len();
            let out = run(&mut s, "edit.contentAwareFill", json!({"output": output}));
            assert_eq!((s.doc.layers.len(), s.past.len(), out["pixels"].as_u64()), (layers, steps + 1, Some(600)));
            let merged = s.composite_output();
            let v = psnr_where(&merged, &clean, |i| (60..90).contains(&(i % 160)) && (50..70).contains(&(i / 160)));
            assert!(v > 26.0, "{output}: PSNR {v}");
            if output != "current" {
                assert_eq!(s.doc.layers[0].pixels.data, broken, "the original layer stays");
            }
            run(&mut s, "edit.undo", json!({}));
            assert_eq!((s.doc.layers.len(), &s.doc.layers[0].pixels.data), (1, &broken));
        }
    }

    #[test]
    fn stroke_object_and_transparent_areas_are_filled() {
        let mut s = textured();
        for x in 40..100 {
            s.doc.layers[0].pixels.set_pixel(x, 60, Rgba8::new(255, 0, 255, 255));
        }
        fails(&mut s, "ai.removeStroke", json!({}), "Missing `points`");
        run(&mut s, "ai.removeStroke", json!({"points": [[38, 60.5], [102, 60.5]], "radius": 4}));
        let px = &s.doc.layers[0].pixels;
        assert!((40..100).all(|x| px.get_pixel(x, 60).b < 120 && px.get_pixel(x, 60).g > 30));
        run(&mut s, "select.rect", json!({"x": 20, "y": 20, "w": 12, "h": 12}));
        run(&mut s, "ai.removeObject", json!({"grow": 2}));
        assert!(!s.doc.has_selection);
        fails(&mut s, "ai.fillTransparent", json!({}), "no transparent");
        for y in 0..120 {
            for x in 140..160 {
                s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::transparent());
            }
        }
        run(&mut s, "ai.fillTransparent", json!({}));
        assert!(s.composite_output().data.chunks_exact(4).all(|p| p[3] >= 250));
        s.doc.active_layer = 0;
        s.doc.layers[0].flags.locked_pixels = true;
        fails(&mut s, "ai.removeStroke", json!({"points": [[50, 50]]}), "locked");
    }

    #[test]
    fn the_canvas_expands_and_all_positions_move_with_it() {
        let mut s = textured();
        run(&mut s, "select.rect", json!({"x": 10, "y": 10, "w": 20, "h": 20}));
        let old = s.composite_output();
        let out = run(&mut s, "image.ai.generativeExpand", json!({"left": 16, "bottom": 24}));
        assert_eq!((s.doc.w, s.doc.h), (176, 144));
        assert_eq!((out["w"].as_u64(), out["h"].as_u64()), (Some(176), Some(144)));
        assert_eq!(s.doc.layers.len(), 2);
        assert_eq!((s.doc.selection.get(26, 10), s.doc.selection.get(25, 10)), (255, 0));
        let new = s.composite_output();
        assert!((0..160).all(|x| new.get_pixel(x + 16, 60) == old.get_pixel(x, 60)));
        assert!(new.data.chunks_exact(4).all(|p| p[3] == 255));
        // The checker pattern continues in the new part.
        let same = (0..120).filter(|y| new.get_pixel(4, *y).r.abs_diff(old.get_pixel(4, *y).r) < 40).count();
        assert!(same > 95, "{same} of 120 pixels continue the pattern");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!((s.doc.w, s.doc.layers.len()), (160, 1));
        let out = run(&mut s, "image.ai.generativeExpand", json!({"pad_pct": 10}));
        assert_eq!((out["w"].as_u64(), out["h"].as_u64()), (Some(192), Some(144)));
        fails(&mut s, "image.ai.generativeExpand", json!({"left": 8000, "right": 8000, "top": 8000, "bottom": 8000}), "too large");
    }

    #[test]
    fn noise_reduction_follows_the_selection_and_the_locks() {
        let mut s = StudioSession::new_blank("t", 100, 80, Rgba8::white());
        let mut rng = Rng(9);
        s.doc.layers[0]
            .pixels
            .data
            .chunks_exact_mut(4)
            .for_each(|p| (0..3).for_each(|c| p[c] = (120.0 + 12.0 * rng.normal()).clamp(0.0, 255.0) as u8));
        let old = s.doc.layers[0].pixels.clone_surface();
        run(&mut s, "select.rect", json!({"x": 0, "y": 0, "w": 50, "h": 80}));
        let out = run(&mut s, "image.ai.denoise", json!({"strength": 60}));
        assert!((out["noiseLuminance"].as_f64().unwrap() - 8.0).abs() < 2.0, "{out}");
        let new = &s.doc.layers[0].pixels;
        let spread = |x0: u32| {
            let v: Vec<f32> = (0..80 * 40).map(|i| new.get_pixel(x0 + i % 40, i / 40).g as f32).collect();
            let m = v.iter().sum::<f32>() / v.len() as f32;
            (v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
        };
        assert!(spread(4) < 5.0 && spread(56) > 10.0, "{} {}", spread(4), spread(56));
        assert!((50..100).all(|x| new.get_pixel(x, 40) == old.get_pixel(x, 40)));
        s.doc.layers[0].flags.locked_all = true;
        fails(&mut s, "image.ai.denoise", json!({}), "locked");
    }

    #[test]
    fn content_aware_scale_protects_the_selection() {
        let (mut s, _) = scene();
        run(&mut s, "select.rect", json!({"x": 100, "y": 60, "w": 90, "h": 90}));
        let old = s.doc.layers[0].pixels.clone_surface();
        let out = run(&mut s, "edit.contentAwareScale", json!({"widthPct": 75}));
        assert_eq!((s.doc.layers[0].pixels.w, s.doc.layers[0].pixels.h, s.doc.layers[0].offset_x), (240, 210, 40));
        assert_eq!(out["protected"], json!(true));
        assert!(s.doc.has_selection);
        // The protected pixels are in each row without a change of their order.
        let new = &s.doc.layers[0].pixels;
        for y in [70, 100, 140] {
            let part: Vec<Rgba8> = (100..190).map(|x| old.get_pixel(x, y)).collect();
            assert!((0..=150).any(|x0| (0..90).all(|i| new.get_pixel(x0 + i, y) == part[i as usize])), "row {y}");
        }
        run(&mut s, "edit.undo", json!({}));
        assert!(s.doc.has_selection && s.doc.layers[0].pixels.w == 320 && s.doc.layers[0].offset_x == 0);
        fails(&mut s, "edit.contentAwareScale", json!({"width": 90000}), "width");
    }

    #[test]
    fn automatic_corrections_change_the_layer_in_one_step() {
        for (id, p) in [
            ("ai.dehaze", json!({})),
            ("ai.lowLight", json!({"strength": 90})),
            ("ai.autoWhiteBalance", json!({"method": "grayWorld"})),
            ("ai.deblur", json!({"rounds": 5})),
            ("ai.autoTone", json!({})),
            ("ai.reduceJpegArtifacts", json!({"strength": 100})),
        ] {
            let (mut s, _) = scene();
            let old = s.doc.layers[0].pixels.data.clone();
            run(&mut s, id, p);
            assert!(s.past.len() == 1 && s.doc.layers[0].pixels.data != old, "{id}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.doc.layers[0].pixels.data, old, "{id}");
            s.doc.layers[0].flags.locked_all = true;
            fails(&mut s, id, json!({}), "locked");
            let (key, value) = if id == "ai.deblur" { ("rounds", 900) } else { ("strength", 200) };
            fails(&mut s, id, json!({key: value}), key);
        }
        let (mut s, _) = scene();
        fails(&mut s, "ai.colorTransfer", json!({}), "Missing `path`");
        fails(&mut s, "ai.colorTransfer", json!({"path": "no_such_file_é.png"}), "");
        let out = run(&mut s, "ai.palette", json!({"count": 4}));
        assert_eq!(out["count"], json!(4));
        assert_eq!(s.past.len(), 0, "the palette does not change the document");
    }

    #[test]
    fn a_crop_is_suggested_and_the_sky_command_reports_when_there_is_no_sky() {
        let (mut s, truth) = scene();
        let out = run(&mut s, "ai.autoCrop", json!({"ratio": "1:1"}));
        let c: Vec<u64> = out["crop"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
        assert!(c[2].abs_diff(c[3]) <= 4 && s.doc.selection.get(150, 110) == 255);
        assert!(truth.at(150, 110) > 0.5);
        run(&mut s, "image.crop", json!({"x": c[0], "y": c[1], "w": c[2], "h": c[3]}));
        assert_eq!((s.doc.w as u64, s.doc.h as u64), (c[2], c[3]));
        let mut dark = StudioSession::new_blank("t", 80, 60, Rgba8::new(30, 60, 20, 255));
        fails(&mut dark, "ai.selectSky", json!({}), "sky");
        fails(&mut dark, "ai.autoCrop", json!({}), "Nothing stands out");
    }

    #[test]
    fn similar_regions_and_scribbles_work_as_commands() {
        let (mut s, _) = scene();
        fails(&mut s, "ai.similarRegions", json!({}), "Select an example");
        run(&mut s, "select.rect", json!({"x": 130, "y": 125, "w": 40, "h": 25}));
        let before = s.doc.selection.count_selected();
        run(&mut s, "ai.similarRegions", json!({"tolerance": 30}));
        assert!(s.doc.selection.count_selected() > before);
        s.doc.has_selection = false;
        fails(&mut s, "ai.colorize", json!({}), "Missing `scribbles`");
        fails(&mut s, "ai.colorize", json!({"scribbles": [{"points": [[5, 5]]}]}), "color");
        s.doc.layers[0].pixels.data.chunks_exact_mut(4).for_each(|p| {
            let gray = p[1];
            p[..3].fill(gray);
        });
        let out = run(&mut s, "ai.colorize", json!({"scribbles": [{"color": "#c04030", "points": [[150, 100], [160, 120]]}]}));
        assert_eq!(out["scribbles"], json!(1));
        let c = s.doc.layers[0].pixels.get_pixel(150, 108);
        assert!(c.r > c.b + 20, "{c:?}");
    }

    #[test]
    fn a_tilted_photo_becomes_level() {
        let mut s = StudioSession::new_blank("t", 300, 200, Rgba8::white());
        let k = 3.0f32.to_radians().tan();
        for (i, p) in s.doc.layers[0].pixels.data.chunks_exact_mut(4).enumerate() {
            let (x, y) = ((i % 300) as f32, (i / 300) as f32);
            let t = (y - 110.0 - k * (x - 150.0) + 0.5).clamp(0.0, 1.0);
            p.copy_from_slice(&[(200.0 - 150.0 * t) as u8, (210.0 - 100.0 * t) as u8, (240.0 - 200.0 * t) as u8, 255]);
        }
        let out = run(&mut s, "ai.autoStraighten", json!({"corners": "fill"}));
        assert!((out["degrees"].as_f64().unwrap() + 3.0).abs() < 0.3, "{out}");
        assert!(s.doc.layers[0].pixels.data.chunks_exact(4).all(|p| p[3] >= 250));
        let again = run(&mut s, "ai.autoStraighten", json!({}));
        assert!(again["tilt"].as_f64().unwrap().abs() < 0.3, "{again}");
        let mut flat = StudioSession::new_blank("t", 60, 40, Rgba8::white());
        fails(&mut flat, "ai.autoStraighten", json!({}), "no clear");
    }

    #[test]
    fn a_stop_request_from_another_thread_keeps_the_document() {
        let mut s = textured();
        run(&mut s, "select.rect", json!({"x": 30, "y": 30, "w": 80, "h": 60}));
        let old = s.doc.layers[0].pixels.data.clone();
        let handle = s.v5.ai.progress.clone();
        let worker = std::thread::spawn(move || {
            // The loop has an end, because the command can be complete before the first look.
            for _ in 0..100_000 {
                if handle.is_running() {
                    handle.cancel();
                    return;
                }
                std::thread::yield_now();
            }
        });
        let r = s.dispatch("edit.contentAwareFill", &json!({}));
        worker.join().unwrap();
        // The request can arrive after a very fast fill. In both cases the state is complete.
        if let Err(e) = r {
            assert_eq!(e, super::super::progress::CANCELLED);
            assert_eq!(s.doc.layers[0].pixels.data, old);
        }
    }

    #[test]
    fn each_command_works_or_fails_cleanly_on_a_tiny_document() {
        for (w, h) in [(1, 1), (2, 7), (9, 1)] {
            let mut s = StudioSession::new_blank("t", w, h, Rgba8::new(9, 90, 200, 255));
            s.doc.has_selection = true;
            s.doc.selection = Mask8::new(w, h, 255);
            for id in COMMANDS.iter().map(|c| c.id).chain(OVERRIDES.iter().copied()) {
                no_panic(&mut s, id, json!({}));
                no_panic(&mut s, id, json!({"points": [[0, 0]], "rect": [0, 0, 1, 1], "radius": 1}));
            }
        }
    }

    /// The session changes a panic to an error with this text.
    fn no_panic(s: &mut StudioSession, id: &str, p: Value) {
        if let Err(e) = s.dispatch(id, &p) {
            assert!(!e.starts_with("Internal error"), "{id} with {p} on {}: {e}", s.title);
        }
    }

    /// Documents whose image has no opaque pixel.
    fn without_opaque_pixels() -> [StudioSession; 4] {
        let make = |title: &str, color: Rgba8| StudioSession::new_blank(title, 40, 30, color);
        let mut group = make("group", Rgba8::transparent());
        let mut layer = Layer::new_raster(1, b"Group", 1, 1, Rgba8::transparent());
        (layer.kind, layer.has_pixels) = (LayerKind::Group, false);
        group.doc.layers = vec![layer];
        let mut thin = make("half transparent layer", Rgba8::new(180, 90, 30, 255));
        thin.doc.layers[0].opacity = 201;
        let mut locked = make("locked layer", Rgba8::new(180, 90, 30, 255));
        locked.doc.layers[0].opacity = 201;
        locked.doc.layers[0].flags.locked_all = true;
        [make("empty layer", Rgba8::transparent()), group, thin, locked]
    }

    #[test]
    fn a_document_without_opaque_pixels_gives_clear_errors() {
        for mut s in without_opaque_pixels() {
            fails(&mut s, "image.ai.generativeExpand", json!({}), "opaque");
            fails(&mut s, "image.ai.generativeExpand", json!({"left": 9, "top": 3}), "opaque");
        }
        let select = |s: &mut StudioSession| {
            let mut m = Mask8::new(40, 30, 0);
            (8..20).for_each(|y| (10..24).for_each(|x| m.set(x, y, 255)));
            (s.doc.selection, s.doc.has_selection) = (m, true);
        };
        let [mut empty, ..] = without_opaque_pixels();
        fails(&mut empty, "ai.removeStroke", json!({"points": [[20, 15]]}), "opaque");
        select(&mut empty);
        fails(&mut empty, "edit.contentAwareFill", json!({}), "opaque");
        fails(&mut empty, "ai.removeObject", json!({}), "opaque");
        // All commands, each on a new document, with and without a selection.
        for id in COMMANDS.iter().map(|c| c.id).chain(OVERRIDES.iter().copied()) {
            for selected in [false, true] {
                for p in [json!({}), json!({"points": [[12, 9], [20, 15]], "rect": [5, 5, 20, 15], "radius": 3})] {
                    for mut s in without_opaque_pixels() {
                        if selected {
                            select(&mut s);
                        }
                        no_panic(&mut s, id, p.clone());
                    }
                }
            }
        }
    }
}
