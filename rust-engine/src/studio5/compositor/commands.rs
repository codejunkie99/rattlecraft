//! Commands for layers, masks, fill layers, layer styles and channels.

use std::sync::Arc;

use serde_json::{Value, json};

use super::library::{self, UserStyle};
use super::options::{BlendOptions, Knockout};
use super::style::*;
use super::{composite_doc, legacy, render, scene};
use crate::rt_core::color::{BitDepth, BlendMode, Rgba8};
use crate::rt_core::doc::{FillSpec, Layer, LayerEffects, LayerKind};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::blend;
use crate::studio5::deep::{self, DeepBuffer};
use crate::studio5::layout::frames;
use crate::studio5::mask_link::{self, Links};
use crate::studio5::motion::model::Timeline;
use crate::studio5::params::{ParamSpec, Params, Unit, parse_color};

mod matting;
mod split;

const fn cmd(id: &'static str, label: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu: "Layer", shortcut: None, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    cmd("layer.select", "Select Layers", "Set the layers that the next commands change"),
    cmd("layer.rename", "Rename Layer…", "Set the name of a layer"),
    cmd("layer.setFillOpacity", "Set Fill Opacity…", "Set the opacity of the pixels without the effects"),
    cmd("layer.groupLayers", "Group Layers", "Put the selected layers in a new group"),
    cmd("layer.ungroupLayers", "Ungroup Layers", "Remove a group and keep its layers"),
    cmd("layer.moveToGroup", "Move to Group…", "Move layers into a group or out of all groups"),
    cmd("layer.mergeGroup", "Merge Group", "Replace a group with one pixel layer"),
    cmd("layer.mergeVisible", "Merge Visible", "Merge all visible layers into one layer"),
    cmd("layer.stampVisible", "Stamp Visible", "Add a layer with the merged visible pixels"),
    cmd("layer.clippingMask", "Create or Release Clipping Mask", "Clip a layer to the layer below"),
    cmd("layer.linkLayers", "Link Layers", "Link the selected layers"),
    cmd("layer.unlinkLayers", "Unlink Layers", "Remove the links of the selected layers"),
    cmd("layer.setLocks", "Lock Layers…", "Set the lock flags of layers"),
    cmd("layer.setColorLabel", "Color Label…", "Set the color label of layers"),
    cmd("layer.selectSimilar", "Select Similar Layers", "Select all layers of the same kind"),
    cmd("layer.hideOthers", "Hide Other Layers", "Show only the selected layers and their groups"),
    cmd("layer.new.layerViaCopy", "Layer via Copy", "Copy the selected pixels to a new layer"),
    cmd("layer.new.layerViaCut", "Layer via Cut", "Move the selected pixels to a new layer"),
    cmd("layer.matting.defringe", "Defringe…", "Replace the color of edge pixels with a color from inside"),
    cmd("layer.matting.removeWhiteMatte", "Remove White Matte", "Remove a white background from edge pixels"),
    cmd("layer.matting.removeBlackMatte", "Remove Black Matte", "Remove a black background from edge pixels"),
    cmd("layer.layerMask.hideAll", "Add Layer Mask (Hide All)", "Add a black layer mask"),
    cmd("layer.layerMask.revealSelection", "Add Layer Mask (Reveal Selection)", "Add a mask that shows the selection"),
    cmd("layer.layerMask.fromTransparency", "Add Layer Mask (From Transparency)", "Move the alpha of the layer to a mask"),
    cmd("layer.layerMask.apply", "Apply Layer Mask", "Multiply the pixels with the mask and remove the mask"),
    cmd("layer.layerMask.toggleEnabled", "Enable or Disable Layer Mask", "Turn the mask on or off"),
    cmd("layer.layerMask.setOptions", "Layer Mask Properties…", "Set density, feather and link of the mask"),
    cmd("layer.layerMask.copyTo", "Copy Layer Mask…", "Copy the mask to another layer"),
    cmd("layer.newFillLayer.pattern", "New Pattern Fill Layer…", "Add a fill layer with a pattern"),
    cmd("layer.layerStyle.innerShadow", "Inner Shadow…", "Set the inner shadow of a layer"),
    cmd("layer.layerStyle.innerGlow", "Inner Glow…", "Set the inner glow of a layer"),
    cmd("layer.layerStyle.bevelEmboss", "Bevel & Emboss…", "Set the bevel of a layer"),
    cmd("layer.layerStyle.satin", "Satin…", "Set the satin effect of a layer"),
    cmd("layer.layerStyle.gradientOverlay", "Gradient Overlay…", "Set the gradient overlay of a layer"),
    cmd("layer.layerStyle.patternOverlay", "Pattern Overlay…", "Set the pattern overlay of a layer"),
    cmd("layer.layerStyle.stroke", "Stroke…", "Set the stroke of a layer"),
    cmd("layer.layerStyle.blendingOptions", "Blending Options…", "Set knockout, channels, Blend If and group options"),
    cmd("layer.layerStyle.get", "Get Layer Style", "Return the style and the blending options as JSON"),
    cmd("layer.layerStyle.set", "Set Layer Style", "Replace the style with a JSON value"),
    cmd("layer.layerStyle.scaleEffects", "Scale Effects…", "Multiply all sizes and distances of the effects"),
    cmd("layer.layerStyle.globalLight", "Global Light…", "Set the light of all effects"),
    cmd("layer.layerStyle.presets", "List Style Presets", "Return the names of the style presets"),
    cmd("layer.layerStyle.applyPreset", "Apply Style Preset…", "Apply a style from the library"),
    cmd("layer.layerStyle.rasterize", "Rasterize Layer Style", "Draw the effects into the pixels of the layer"),
    cmd("layer.layerStyle.createLayers", "Create Layers", "Turn each effect of the layer into a layer"),
    cmd("layer.layerStyle.saveStyle", "Save Style…", "Save the style of a layer with a name"),
    cmd("layer.layerStyle.renameStyle", "Rename Saved Style…", "Give a saved style a new name"),
    cmd("layer.layerStyle.deleteStyle", "Delete Saved Style…", "Remove a style from the saved styles"),
    cmd("layer.layerStyle.exportStyles", "Export Styles…", "Write the saved styles into an .asl or a .json file"),
    cmd("layer.layerStyle.importStyles", "Import Styles…", "Read styles from an .asl or a .json file"),
];

pub const OVERRIDES: &[&str] = &[
    "layer.new.layer",
    "layer.new.group",
    "layer.duplicateLayer",
    "layer.delete.layer",
    "layer.mergeDown",
    "layer.flattenImage",
    "layer.arrange.bringForward",
    "layer.arrange.sendBackward",
    "layer.arrange.bringToFront",
    "layer.arrange.sendToBack",
    "layer.reorder",
    "layer.layerMask.revealAll",
    "layer.layerMask.delete",
    "layer.layerMask.invert",
    "layer.layerMask.hideSelection",
    "layer.setBlendMode",
    "layer.setOpacity",
    "layer.toggleVisible",
    "layer.newFillLayer.solidColor",
    "layer.newFillLayer.gradient",
    "layer.rasterizeLayer",
    "layer.layerStyle.dropShadow",
    "layer.layerStyle.outerGlow",
    "layer.layerStyle.colorOverlay",
    "layer.layerStyle.clearLayerStyle",
    "layer.layerStyle.dialog",
    "layer.layerStyle.extended",
    "layer.layerStyle.copy",
    "layer.layerStyle.paste",
    "channels.toggleVisibility",
    "channels.solo",
];

const MODES: &[&str] = &[
    "normal",
    "dissolve",
    "darken",
    "multiply",
    "colorBurn",
    "linearBurn",
    "darkerColor",
    "lighten",
    "screen",
    "colorDodge",
    "linearDodge",
    "lighterColor",
    "overlay",
    "softLight",
    "hardLight",
    "vividLight",
    "linearLight",
    "pinLight",
    "hardMix",
    "difference",
    "exclusion",
    "subtract",
    "divide",
    "hue",
    "saturation",
    "color",
    "luminosity",
];

const fn mode(default: usize) -> ParamSpec {
    ParamSpec::choice("blend", "Blend Mode", MODES, default)
}

const fn percent(key: &'static str, label: &'static str, default: f32) -> ParamSpec {
    ParamSpec::float(key, label, Unit::Percent, 0.0, 100.0, default)
}

const fn pixels(key: &'static str, label: &'static str, max: f32, default: f32) -> ParamSpec {
    ParamSpec::float(key, label, Unit::Pixels, 0.0, max, default)
}

const ENABLED: ParamSpec = ParamSpec::bool("enabled", "Enabled", true);
const ANGLE: ParamSpec = ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 120.0);
const GLOBAL: ParamSpec = ParamSpec::bool("useGlobalLight", "Use Global Light", true);

const SHADOW: &[ParamSpec] = &[
    ENABLED,
    mode(3),
    ParamSpec::color("color", "Color", [0, 0, 0]),
    percent("opacity", "Opacity", 35.0),
    ANGLE,
    GLOBAL,
    pixels("distance", "Distance", 30000.0, 5.0),
    percent("spread", "Spread or Choke", 0.0),
    pixels("size", "Size", 250.0, 5.0),
    percent("noise", "Noise", 0.0),
];
const GLOW: &[ParamSpec] = &[
    ENABLED,
    mode(8),
    ParamSpec::color("color", "Color", [255, 255, 190]),
    percent("opacity", "Opacity", 35.0),
    percent("spread", "Spread or Choke", 0.0),
    pixels("size", "Size", 250.0, 7.0),
    percent("noise", "Noise", 0.0),
    ParamSpec::float("range", "Range", Unit::Percent, 1.0, 100.0, 50.0),
    percent("jitter", "Jitter", 0.0),
    ParamSpec::bool("precise", "Precise", false),
    ParamSpec::bool("center", "Source: Center", false),
];
const BEVEL: &[ParamSpec] = &[
    ENABLED,
    ParamSpec::choice("style", "Style", &["innerBevel", "outerBevel", "emboss", "pillowEmboss", "strokeEmboss"], 0),
    ParamSpec::choice("technique", "Technique", &["smooth", "chiselHard", "chiselSoft"], 0),
    ParamSpec::float("depth", "Depth", Unit::Percent, 1.0, 1000.0, 100.0),
    ParamSpec::bool("up", "Direction: Up", true),
    pixels("size", "Size", 250.0, 7.0),
    pixels("soften", "Soften", 16.0, 0.0),
    ANGLE,
    ParamSpec::float("altitude", "Altitude", Unit::Degrees, 0.0, 90.0, 30.0),
    GLOBAL,
    ParamSpec::color("highlightColor", "Highlight Color", [255, 255, 255]),
    percent("highlightOpacity", "Highlight Opacity", 50.0),
    ParamSpec::color("shadowColor", "Shadow Color", [0, 0, 0]),
    percent("shadowOpacity", "Shadow Opacity", 50.0),
];
const SATIN: &[ParamSpec] = &[
    ENABLED,
    mode(3),
    ParamSpec::color("color", "Color", [0, 0, 0]),
    percent("opacity", "Opacity", 50.0),
    ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 19.0),
    pixels("distance", "Distance", 250.0, 11.0),
    pixels("size", "Size", 250.0, 14.0),
    ParamSpec::bool("invert", "Invert", true),
];
const COLOR_OVERLAY: &[ParamSpec] = &[ENABLED, mode(0), ParamSpec::color("color", "Color", [128, 128, 128]), percent("opacity", "Opacity", 100.0)];
const GRADIENT: &[ParamSpec] = &[
    ENABLED,
    mode(0),
    percent("opacity", "Opacity", 100.0),
    ParamSpec::color("startColor", "Start Color", [0, 0, 0]),
    ParamSpec::color("endColor", "End Color", [255, 255, 255]),
    ParamSpec::choice("style", "Style", &["linear", "radial", "angle", "reflected", "diamond"], 0),
    ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 90.0),
    ParamSpec::float("scale", "Scale", Unit::Percent, 10.0, 1000.0, 100.0),
    ParamSpec::bool("reverse", "Reverse", false),
    ParamSpec::bool("alignWithLayer", "Align with Layer", true),
    ParamSpec::bool("dither", "Dither", false),
    ParamSpec::float("smoothness", "Smoothness", Unit::Percent, 0.0, 100.0, 0.0),
];
const PATTERN: &[ParamSpec] = &[
    ENABLED,
    mode(0),
    percent("opacity", "Opacity", 100.0),
    ParamSpec::text("pattern", "Pattern", ""),
    ParamSpec::float("scale", "Scale", Unit::Percent, 1.0, 1000.0, 100.0),
    ParamSpec::bool("linkWithLayer", "Link with Layer", true),
];
const STROKE: &[ParamSpec] = &[
    ENABLED,
    ParamSpec::float("size", "Size", Unit::Pixels, 1.0, 250.0, 3.0),
    ParamSpec::choice("position", "Position", &["outside", "inside", "center"], 0),
    mode(0),
    percent("opacity", "Opacity", 100.0),
    ParamSpec::color("color", "Color", [0, 0, 0]),
];
const BLENDING: &[ParamSpec] = &[
    ParamSpec::choice("knockout", "Knockout", &["none", "shallow", "deep"], 0),
    ParamSpec::bool("red", "Red Channel", true),
    ParamSpec::bool("green", "Green Channel", true),
    ParamSpec::bool("blue", "Blue Channel", true),
    ParamSpec::bool("blendInteriorAsGroup", "Blend Interior Effects as Group", false),
    ParamSpec::bool("blendClippedAsGroup", "Blend Clipped Layers as Group", true),
    ParamSpec::bool("transparencyShapesLayer", "Transparency Shapes Layer", true),
    ParamSpec::bool("layerMaskHidesEffects", "Layer Mask Hides Effects", false),
    ParamSpec::bool("vectorMaskHidesEffects", "Vector Mask Hides Effects", false),
    ParamSpec::bool("strokeOverprint", "Stroke Overprint", false),
];

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "layer.new.layer" | "layer.new.group" | "layer.groupLayers" | "layer.rename" => {
            const P: &[ParamSpec] = &[ParamSpec::text("name", "Name", "")];
            P
        }
        "layer.setOpacity" => {
            const P: &[ParamSpec] = &[ParamSpec::int("opacity", "Opacity", Unit::None, 0, 255, 255)];
            P
        }
        "layer.setFillOpacity" => {
            const P: &[ParamSpec] = &[ParamSpec::int("opacity", "Fill Opacity", Unit::None, 0, 255, 255)];
            P
        }
        "layer.setBlendMode" => {
            const P: &[ParamSpec] = &[mode(0)];
            P
        }
        "layer.moveToGroup" => {
            const P: &[ParamSpec] = &[ParamSpec::int("group", "Group Id", Unit::None, 0, i32::MAX, 0)];
            P
        }
        "layer.setLocks" => {
            const P: &[ParamSpec] = &[
                ParamSpec::bool("pixels", "Pixels", false),
                ParamSpec::bool("position", "Position", false),
                ParamSpec::bool("transparency", "Transparent Pixels", false),
                ParamSpec::bool("all", "All", false),
            ];
            P
        }
        "layer.setColorLabel" => {
            const P: &[ParamSpec] = &[ParamSpec::int("label", "Label", Unit::None, 0, 7, 0)];
            P
        }
        "layer.matting.defringe" => {
            const P: &[ParamSpec] = &[ParamSpec::int("width", "Width", Unit::Pixels, 1, 64, 1)];
            P
        }
        "layer.layerMask.setOptions" => {
            const P: &[ParamSpec] =
                &[percent("density", "Density", 100.0), pixels("feather", "Feather", 1000.0, 0.0), ParamSpec::bool("linked", "Linked", true)];
            P
        }
        "layer.layerMask.copyTo" => {
            const P: &[ParamSpec] = &[ParamSpec::int("target", "Target Layer Id", Unit::None, 0, i32::MAX, 0)];
            P
        }
        "layer.newFillLayer.solidColor" => {
            const P: &[ParamSpec] = &[ParamSpec::color("color", "Color", [0, 0, 0])];
            P
        }
        "layer.newFillLayer.gradient" => &GRADIENT_FILL,
        "layer.newFillLayer.pattern" => {
            const P: &[ParamSpec] =
                &[ParamSpec::text("pattern", "Pattern", ""), ParamSpec::float("scale", "Scale", Unit::Percent, 1.0, 1000.0, 100.0)];
            P
        }
        "layer.layerStyle.dropShadow" | "layer.layerStyle.innerShadow" => SHADOW,
        "layer.layerStyle.outerGlow" | "layer.layerStyle.innerGlow" => GLOW,
        "layer.layerStyle.bevelEmboss" => BEVEL,
        "layer.layerStyle.satin" => SATIN,
        "layer.layerStyle.colorOverlay" => COLOR_OVERLAY,
        "layer.layerStyle.gradientOverlay" => GRADIENT,
        "layer.layerStyle.patternOverlay" => PATTERN,
        "layer.layerStyle.stroke" => STROKE,
        "layer.layerStyle.blendingOptions" => BLENDING,
        "layer.layerStyle.scaleEffects" => {
            const P: &[ParamSpec] = &[ParamSpec::float("scale", "Scale", Unit::Percent, 1.0, 1000.0, 100.0)];
            P
        }
        "layer.layerStyle.globalLight" => {
            const P: &[ParamSpec] = &[ANGLE, ParamSpec::float("altitude", "Altitude", Unit::Degrees, 0.0, 90.0, 30.0)];
            P
        }
        "layer.layerStyle.saveStyle" | "layer.layerStyle.deleteStyle" => {
            const P: &[ParamSpec] = &[ParamSpec::text("name", "Name", "")];
            P
        }
        "layer.layerStyle.renameStyle" => {
            const P: &[ParamSpec] = &[ParamSpec::text("name", "Name", ""), ParamSpec::text("to", "New Name", "")];
            P
        }
        "layer.layerStyle.exportStyles" => {
            const P: &[ParamSpec] = &[ParamSpec::file("path", "File", &["asl", "json"], true)];
            P
        }
        "layer.layerStyle.importStyles" => {
            const P: &[ParamSpec] = &[ParamSpec::file("path", "File", &["asl", "json"], false)];
            P
        }
        "layer.layerStyle.applyPreset" => {
            const P: &[ParamSpec] = &[ParamSpec::choice("name", "Style", PRESETS, 0)];
            P
        }
        _ => &[],
    }
}

const GRADIENT_FILL: [ParamSpec; 9] = [
    ParamSpec::color("startColor", "Start Color", [0, 0, 0]),
    ParamSpec::color("endColor", "End Color", [255, 255, 255]),
    ParamSpec::choice("style", "Style", &["linear", "radial", "angle", "reflected", "diamond"], 0),
    ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 45.0),
    ParamSpec::float("scale", "Scale", Unit::Percent, 10.0, 1000.0, 100.0),
    ParamSpec::bool("reverse", "Reverse", false),
    ParamSpec::bool("alignWithLayer", "Align with Layer", true),
    ParamSpec::bool("dither", "Dither", false),
    ParamSpec::float("smoothness", "Smoothness", Unit::Percent, 0.0, 100.0, 0.0),
];

pub const PRESETS: &[&str] =
    &["Soft Shadow", "Hard Shadow", "Neon Glow", "Glass Button", "Chrome", "Gold", "Letterpress", "Outline", "Emboss", "Sunset"];

type Res = Result<Value, String>;

/// The layers of a command: `layerIds` (or the old name `layers`), `layer`, the selected layers
/// or the active layer.
fn targets(s: &StudioSession, p: &Params) -> Result<Vec<u32>, String> {
    let id = |v: &Value| v.as_u64().and_then(|v| u32::try_from(v).ok()).ok_or("`layerIds` must contain layer ids".to_string());
    let given = if p.has("layerIds") { p.array("layerIds")? } else { p.array("layers")? };
    let list: Vec<u32> = if let Some(a) = given {
        if a.is_empty() {
            return Err("Select one or more layers".into());
        }
        a.iter().map(id).collect::<Result<_, _>>()?
    } else if let Some(v) = p.get("layer") {
        vec![id(v)?]
    } else {
        let sel: Vec<u32> = s.v5.compositor.selected.iter().copied().filter(|i| s.doc.find_layer_index(*i).is_some()).collect();
        if sel.is_empty() { s.doc.layers.get(s.active_layer_idx()).map(|l| l.id).into_iter().collect() } else { sel }
    };
    if list.is_empty() {
        return Err("The document has no layer".into());
    }
    for i in &list {
        if s.doc.find_layer_index(*i).is_none() {
            return Err(format!("There is no layer with the id {i}"));
        }
    }
    // The commands work in the order of the document.
    Ok(s.doc.layers.iter().map(|l| l.id).filter(|i| list.contains(i)).collect())
}

fn index(s: &StudioSession, id: u32) -> Result<usize, String> {
    s.doc.find_layer_index(id).ok_or_else(|| format!("There is no layer with the id {id}"))
}

fn activate(s: &mut StudioSession, id: u32) {
    if let Some(i) = s.doc.find_layer_index(id) {
        s.doc.active_layer = i;
    }
    s.dirty = true;
}

/// The layer and all layers inside it, in document order.
fn family(s: &StudioSession, ids: &[u32]) -> Vec<u32> {
    let parents = scene::parents(&s.doc);
    let l = &s.doc.layers;
    (0..l.len())
        .filter(|i| {
            let mut at = Some(*i);
            while let Some(k) = at {
                if ids.contains(&l[k].id) {
                    return true;
                }
                at = parents[k];
            }
            false
        })
        .map(|i| l[i].id)
        .collect()
}

/// The layers of a list that are not inside another layer of the list.
fn roots(s: &StudioSession, ids: &[u32]) -> Vec<u32> {
    let parents = scene::parents(&s.doc);
    let l = &s.doc.layers;
    let inside = |i: usize| {
        let mut at = parents[i];
        while let Some(k) = at {
            if ids.contains(&l[k].id) {
                return true;
            }
            at = parents[k];
        }
        false
    };
    (0..l.len()).filter(|i| ids.contains(&l[*i].id) && !inside(*i)).map(|i| l[i].id).collect()
}

fn not_locked(s: &StudioSession, ids: &[u32]) -> Result<(), String> {
    for id in ids {
        let l = &s.doc.layers[index(s, *id)?];
        if l.flags.locked_all {
            return Err(format!("The layer \"{}\" is locked", String::from_utf8_lossy(&l.name)));
        }
    }
    Ok(())
}

fn change(s: &mut StudioSession, ids: &[u32], label: &str, f: impl Fn(&mut Layer)) {
    s.push_history(label);
    s.doc.layers.iter_mut().filter(|l| ids.contains(&l.id)).for_each(f);
    s.dirty = true;
}

/// Adds a layer above another one, in the same group.
fn insert_above(s: &mut StudioSession, layer: Layer, above: Option<u32>) -> u32 {
    let parent = above.and_then(|a| s.doc.find_layer_index(a)).map(|i| (i, s.doc.layers[i].parent_id));
    let last = s.doc.add_layer(layer);
    let id = s.doc.layers[last].id;
    if let Some((i, parent)) = parent {
        let mut l = s.doc.layers.remove(last);
        l.parent_id = parent;
        s.doc.layers.insert(i + 1, l);
        s.doc.active_layer = i + 1;
    }
    s.v5.compositor.selected.clear();
    s.dirty = true;
    id
}

/// Copies the data that the session keeps for a layer outside the document.
fn copy_data(s: &mut StudioSession, from: u32, to: u32) {
    macro_rules! copy {
        ($($m:expr),*) => { $( if let Some(v) = $m.get(&from).cloned() { $m.insert(to, v); } )* };
    }
    copy!(s.type_specs, s.smart_objects, s.hdr_buffers, s.ext_styles, s.vector_masks, s.v5.deep.layers);
    let v = &mut s.v5;
    let c = &mut v.compositor;
    copy!(c.styles, c.fills, c.options, c.masks);
    copy!(v.vector.shapes, v.vector.masks, v.smart.objects, v.retouch.live_gradients);
    v.adjust.copy_layer(from, to);
    v.typography.copy_layer(from, to);
    if let Some(scene) = v.scene3d.scene(from).map(|a| (**a).clone()) {
        v.scene3d.insert(to, scene);
    }
    let content = &mut v.layout.content;
    frames::copy(content, from, to);
    if let Some(mut a) = content.artboards.iter().find(|a| a.layer_id == from).cloned() {
        a.layer_id = to;
        content.artboards.push(a);
    }
    for set in [&mut content.unlinked_masks, &mut content.unlinked_vector_masks] {
        if set.contains(&from) {
            set.insert(to);
        }
    }
    match &mut v.motion.timeline {
        Timeline::None => {}
        Timeline::Video(t) => copy!(t.clips),
        Timeline::Frames(t) => {
            for f in &mut t.frames {
                if let Some(l) = f.layers.get(&from).cloned() {
                    Arc::make_mut(f).layers.insert(to, l);
                }
            }
        }
    }
}

/// Removes the data that makes a layer more than pixels: text, shape, smart object, fill.
fn forget_kind(s: &mut StudioSession, id: u32) {
    s.type_specs.remove(&id);
    s.smart_objects.remove(&id);
    let v = &mut s.v5;
    v.compositor.fills.remove(&id);
    v.vector.shapes.remove(&id);
    v.smart.objects.remove(&id);
    v.retouch.live_gradients.remove(&id);
    v.adjust.remove(id);
    v.typography.remove(id);
    v.scene3d.remove(id);
    v.layout.content.frames.retain(|f| f.layer_id != id);
}

/// Removes the entries of a layer that no longer has a style, for example after a merge. The
/// layer keeps its place in the timeline.
fn forget(s: &mut StudioSession, id: u32) {
    forget_kind(s, id);
    s.ext_styles.remove(&id);
    s.vector_masks.remove(&id);
    s.hdr_buffers.remove(&id);
    let v = &mut s.v5;
    v.vector.masks.remove(&id);
    v.deep.layers.remove(&id);
    v.compositor.forget(id);
    let content = &mut v.layout.content;
    content.artboards.retain(|a| a.layer_id != id);
    content.unlinked_masks.remove(&id);
    content.unlinked_vector_masks.remove(&id);
}

/// Draws some layers without the others.
fn bake(s: &StudioSession, layers: Vec<Layer>) -> (Surface, Option<DeepBuffer>) {
    let mut doc = s.doc.clone_doc();
    doc.layers = layers;
    let deep = (s.bit_depth != BitDepth::U8).then(|| render::deep(s, &doc));
    (composite_doc(s, &doc), deep)
}

/// Turns a layer into a plain pixel layer with the size of the document.
fn set_pixels(s: &mut StudioSession, i: usize, baked: (Surface, Option<DeepBuffer>)) {
    let id = s.doc.layers[i].id;
    forget(s, id);
    let l = &mut s.doc.layers[i];
    l.pixels = baked.0;
    l.has_pixels = true;
    l.kind = LayerKind::Raster;
    (l.offset_x, l.offset_y) = (0, 0);
    (l.opacity, l.fill_opacity) = (255, 255);
    l.has_mask = false;
    l.effects = LayerEffects::none();
    l.flags.clipped = false;
    if let Some(d) = baked.1 {
        s.v5.deep.layers.insert(id, d);
    }
}

fn delete(s: &mut StudioSession, ids: &[u32]) {
    s.doc.layers.retain(|l| !ids.contains(&l.id));
    // The undo step has a copy of all entries.
    for id in ids {
        forget(s, *id);
        match &mut s.v5.motion.timeline {
            Timeline::None => {}
            Timeline::Video(t) => {
                t.clips.remove(id);
                t.groups.iter_mut().for_each(|g| g.layers.retain(|l| l != id));
                t.groups.retain(|g| !g.layers.is_empty());
            }
            Timeline::Frames(t) => {
                for f in t.frames.iter_mut().filter(|f| f.layers.contains_key(id)) {
                    Arc::make_mut(f).layers.remove(id);
                }
            }
        }
    }
    s.doc.active_layer = s.doc.active_layer.min(s.doc.layers.len().saturating_sub(1));
    s.v5.compositor.selected.clear();
    s.dirty = true;
}

/// Replaces several layers with one layer at the place of the highest one.
fn merge_layers(s: &mut StudioSession, ids: &[u32]) -> Res {
    let top = *ids.last().ok_or("The document has no layer")?;
    let set = family(s, ids);
    not_locked(s, &set)?;
    let mut list: Vec<Layer> = s.doc.layers.iter().filter(|l| set.contains(&l.id)).cloned().collect();
    // Without the other layers, the parents of the merged layers do not exist.
    list.iter_mut().filter(|l| ids.contains(&l.id)).for_each(|l| l.parent_id = 0);
    let baked = bake(s, list);
    s.push_history("Merge Layers");
    let i = index(s, top)?;
    set_pixels(s, i, baked);
    (s.doc.layers[i].blend, s.doc.layers[i].flags.visible) = (BlendMode::Normal, true);
    let gone: Vec<u32> = set.into_iter().filter(|x| *x != top).collect();
    delete(s, &gone);
    activate(s, top);
    Ok(json!({"ok": true, "layer": top, "merged": gone.len(), "active_layer": s.doc.active_layer}))
}

fn name_of(p: &Params) -> Result<Option<Vec<u8>>, String> {
    Ok(p.str("name")?.map(str::trim).filter(|n| !n.is_empty()).map(|n| n.chars().take(255).collect::<String>().into_bytes()))
}

pub fn run(s: &mut StudioSession, id: &str, v: &Value) -> Res {
    let p = Params(v);
    if let Some(e) = id.strip_prefix("layer.layerStyle.") {
        return style_command(s, e, &p);
    }
    if let Some(e) = id.strip_prefix("layer.layerMask.") {
        return mask_command(s, e, &p);
    }
    if let Some(e) = id.strip_prefix("layer.arrange.") {
        return arrange(s, e, &p);
    }
    match id {
        "layer.select" => {
            let ids = targets(s, &p)?;
            s.v5.compositor.selected = ids.clone();
            if let Some(i) = ids.last().and_then(|i| s.doc.find_layer_index(*i)) {
                s.doc.active_layer = i;
            }
            Ok(json!({"ok": true, "selected": ids}))
        }
        "layer.new.layer" | "layer.new.group" => {
            let group = id.ends_with("group");
            let name = name_of(&p)?.unwrap_or_else(|| if group { b"Group".to_vec() } else { format!("Layer {}", s.doc.next_layer_id).into_bytes() });
            let (w, h) = if group { (1, 1) } else { (s.doc.w, s.doc.h) };
            let above = s.doc.layers.get(s.active_layer_idx()).map(|l| l.id);
            s.push_history(if group { "New Group" } else { "New Layer" });
            let mut l = Layer::new_raster(0, &name, w, h, Rgba8::transparent());
            if group {
                l.kind = LayerKind::Group;
                l.blend = BlendMode::PassThrough;
                l.has_pixels = false;
            }
            let new = insert_above(s, l, above);
            Ok(json!({"ok": true, "layer": new, "active_layer": s.doc.active_layer}))
        }
        "layer.rename" => {
            let ids = targets(s, &p)?;
            let name = name_of(&p)?.ok_or("Missing `name`")?;
            change(s, &ids, "Rename Layer", |l| l.name = name.clone());
            Ok(json!({"ok": true, "layers": ids, "name": String::from_utf8_lossy(&name)}))
        }
        "layer.duplicateLayer" => {
            let ids = targets(s, &p)?;
            let all = family(s, &ids);
            s.push_history("Duplicate Layer");
            let mut map: Vec<(u32, u32)> = Vec::new();
            for old in &all {
                map.push((*old, s.doc.next_layer_id));
                s.doc.next_layer_id += 1;
            }
            let new_id = |id: u32| map.iter().find(|m| m.0 == id).map(|m| m.1);
            // The copies go above the uppermost original.
            let top = s.doc.layers.iter().rposition(|l| all.contains(&l.id)).unwrap_or(0);
            let copies: Vec<Layer> = s
                .doc
                .layers
                .iter()
                .filter(|l| all.contains(&l.id))
                .map(|l| {
                    let mut c = l.clone_layer(new_id(l.id).unwrap_or(l.id));
                    c.parent_id = new_id(l.parent_id).unwrap_or(l.parent_id);
                    if ids.contains(&l.id) {
                        c.name.extend_from_slice(b" copy");
                    }
                    c
                })
                .collect();
            drop(s.doc.layers.splice(top + 1..top + 1, copies));
            for (a, b) in &map {
                copy_data(s, *a, *b);
            }
            let new: Vec<u32> = ids.iter().filter_map(|i| new_id(*i)).collect();
            s.v5.compositor.selected.clear();
            if let Some(i) = new.last() {
                activate(s, *i);
            }
            Ok(json!({"ok": true, "layers": new, "active_layer": s.doc.active_layer}))
        }
        "layer.delete.layer" => {
            let all = family(s, &targets(s, &p)?);
            not_locked(s, &all)?;
            if all.len() >= s.doc.layers.len() {
                return Err("The document must keep one layer".into());
            }
            s.push_history("Delete Layer");
            delete(s, &all);
            Ok(json!({"ok": true, "deleted": all, "count": s.doc.layers.len()}))
        }
        "layer.setOpacity" | "layer.setFillOpacity" => {
            let ids = targets(s, &p)?;
            let v = p.i32("opacity", 255, 0..=255)? as u8;
            let fill = id == "layer.setFillOpacity";
            change(s, &ids, "Set Opacity", |l| if fill { l.fill_opacity = v } else { l.opacity = v });
            Ok(json!({"ok": true, "opacity": v, "layers": ids}))
        }
        "layer.setBlendMode" => {
            let ids = targets(s, &p)?;
            // Old callers send the number of the mode.
            let mode = match p.get("mode") {
                Some(m) if m.is_number() => {
                    let n = p.u32("mode", 0, 0..=33)?;
                    BlendMode::from_u8(n as u8)
                }
                _ => {
                    let n = p.str("mode")?.or(p.str("blend")?).unwrap_or("normal");
                    blend::from_name(n).ok_or_else(|| format!("Unknown blend mode: {n}"))?
                }
            };
            let group = |i: &u32| s.doc.layers.iter().any(|l| l.id == *i && l.kind == LayerKind::Group);
            if mode == BlendMode::PassThrough && !ids.iter().all(group) {
                return Err("Only a group can use Pass Through".into());
            }
            change(s, &ids, "Set Blend Mode", |l| l.blend = mode);
            Ok(json!({"ok": true, "mode": blend::name(mode), "layers": ids}))
        }
        "layer.toggleVisible" => {
            let ids = targets(s, &p)?;
            let now = s.doc.layers.iter().any(|l| ids.contains(&l.id) && l.flags.visible);
            let on = p.bool("visible", !now)?;
            change(s, &ids, "Toggle Visibility", |l| l.flags.visible = on);
            Ok(json!({"ok": true, "visible": on, "layers": ids}))
        }
        "layer.hideOthers" => {
            let ids = targets(s, &p)?;
            let mut keep = family(s, &ids);
            let parents = scene::parents(&s.doc);
            for i in &ids {
                let mut at = s.doc.find_layer_index(*i).and_then(|i| parents[i]);
                while let Some(k) = at {
                    keep.push(s.doc.layers[k].id);
                    at = parents[k];
                }
            }
            s.push_history("Hide Other Layers");
            for l in &mut s.doc.layers {
                l.flags.visible = keep.contains(&l.id) && (l.flags.visible || ids.contains(&l.id));
            }
            s.dirty = true;
            Ok(json!({"ok": true, "visible": keep}))
        }
        "layer.setLocks" => {
            let ids = targets(s, &p)?;
            let (px, pos) = (p.bool("pixels", false)?, p.bool("position", false)?);
            let (alpha, all) = (p.bool("transparency", false)?, p.bool("all", false)?);
            change(s, &ids, "Lock Layers", |l| {
                (l.flags.locked_pixels, l.flags.locked_position, l.flags.alpha_lock, l.flags.locked_all) = (px, pos, alpha, all);
            });
            Ok(json!({"ok": true, "layers": ids, "pixels": px, "position": pos, "transparency": alpha, "all": all}))
        }
        "layer.setColorLabel" => {
            let ids = targets(s, &p)?;
            let v = p.i32("label", 0, 0..=7)? as u8;
            change(s, &ids, "Color Label", |l| l.flags.color_label = v);
            Ok(json!({"ok": true, "layers": ids, "label": v}))
        }
        "layer.clippingMask" => {
            let ids = targets(s, &p)?;
            let now = s.doc.layers.iter().any(|l| ids.contains(&l.id) && l.flags.clipped);
            let on = p.bool("clipped", !now)?;
            change(s, &ids, "Clipping Mask", |l| l.flags.clipped = on);
            Ok(json!({"ok": true, "clipped": on, "layers": ids}))
        }
        "layer.linkLayers" | "layer.unlinkLayers" => {
            let ids = targets(s, &p)?;
            let link = id == "layer.linkLayers";
            if link && ids.len() < 2 {
                return Err("Select two or more layers to link them".into());
            }
            s.push_history("Link Layers");
            let links = &mut s.v5.compositor.links;
            links.iter_mut().for_each(|g| g.retain(|i| !ids.contains(i)));
            links.retain(|g| g.len() > 1);
            if link {
                links.push(ids.clone());
            }
            s.dirty = true;
            Ok(json!({"ok": true, "layers": ids, "links": s.v5.compositor.links}))
        }
        "layer.selectSimilar" => {
            let ids = targets(s, &p)?;
            let kinds: Vec<LayerKind> = s.doc.layers.iter().filter(|l| ids.contains(&l.id)).map(|l| l.kind).collect();
            let all: Vec<u32> = s.doc.layers.iter().filter(|l| kinds.contains(&l.kind)).map(|l| l.id).collect();
            s.v5.compositor.selected = all.clone();
            Ok(json!({"ok": true, "selected": all}))
        }
        "layer.groupLayers" => {
            let ids = targets(s, &p)?;
            let name = name_of(&p)?.unwrap_or_else(|| b"Group".to_vec());
            let top = *roots(s, &ids).last().ok_or("The document has no layer")?;
            s.push_history("Group Layers");
            let mut g = Layer::new_raster(0, &name, 1, 1, Rgba8::transparent());
            (g.kind, g.blend, g.has_pixels) = (LayerKind::Group, BlendMode::PassThrough, false);
            let gid = insert_above(s, g, Some(top));
            // A layer whose group is also selected stays in that group.
            for l in &mut s.doc.layers {
                if ids.contains(&l.id) && !ids.contains(&l.parent_id) {
                    l.parent_id = gid;
                }
            }
            Ok(json!({"ok": true, "group": gid, "layers": ids}))
        }
        "layer.ungroupLayers" => {
            let ids = targets(s, &p)?;
            let mut done = Vec::new();
            for i in &ids {
                if s.doc.layers[index(s, *i)?].kind == LayerKind::Group {
                    done.push(*i);
                }
            }
            if done.is_empty() {
                return Err("Select a group".into());
            }
            if s.doc.layers.len() == done.len() {
                return Err("The document must keep one layer".into());
            }
            s.push_history("Ungroup Layers");
            for g in &done {
                let i = index(s, *g)?;
                let parent = s.doc.layers[i].parent_id;
                s.doc.layers.iter_mut().filter(|l| l.parent_id == *g).for_each(|l| l.parent_id = parent);
            }
            delete(s, &done);
            Ok(json!({"ok": true, "removed": done}))
        }
        "layer.moveToGroup" => {
            let ids = targets(s, &p)?;
            let group = p.u32("group", 0, 0..=u32::MAX)?;
            if group != 0 {
                if s.doc.layers[index(s, group)?].kind != LayerKind::Group {
                    return Err(format!("The layer {group} is not a group"));
                }
                if family(s, &ids).contains(&group) {
                    return Err("A group cannot move into itself".into());
                }
            }
            change(s, &ids, "Move to Group", |l| l.parent_id = group);
            Ok(json!({"ok": true, "layers": ids, "group": group}))
        }
        "layer.reorder" => {
            let n = s.doc.layers.len();
            let last = n.saturating_sub(1).min(i32::MAX as usize) as u32;
            let from = p.u32("from", s.active_layer_idx() as u32, 0..=last)? as usize;
            let to = p.u32("to", from as u32, 0..=last)? as usize;
            s.reorder_layer(from, to);
            Ok(json!({"ok": true, "from": from, "to": to, "active_layer": s.doc.active_layer}))
        }
        "layer.mergeDown" => {
            let ids = roots(s, &targets(s, &p)?);
            if ids.len() > 1 {
                return merge_layers(s, &ids);
            }
            let i = index(s, *ids.last().ok_or("The document has no layer")?)?;
            let parent = s.doc.layers[i].parent_id;
            let Some(below) = (0..i).rev().find(|k| s.doc.layers[*k].parent_id == parent) else {
                return Err("There is no layer below this layer".into());
            };
            let (up, low) = (s.doc.layers[i].id, s.doc.layers[below].id);
            if s.doc.layers[below].kind == LayerKind::Group || s.doc.layers[below].kind == LayerKind::Adjustment {
                return Err("The layer below has no pixels. Use Merge Visible or Merge Group.".into());
            }
            not_locked(s, &[up, low])?;
            let set = family(s, &[up, low]);
            // The result keeps the blend mode of the lower layer.
            let mode = s.doc.layers[below].blend;
            let mut list: Vec<Layer> = s.doc.layers.iter().filter(|l| set.contains(&l.id)).cloned().collect();
            list.iter_mut().filter(|l| l.id == low).for_each(|l| l.blend = BlendMode::Normal);
            let baked = bake(s, list);
            s.push_history("Merge Down");
            set_pixels(s, below, baked);
            s.doc.layers[below].blend = mode;
            let gone: Vec<u32> = set.into_iter().filter(|x| *x != low).collect();
            delete(s, &gone);
            activate(s, low);
            Ok(json!({"ok": true, "layer": low, "active_layer": s.doc.active_layer}))
        }
        "layer.mergeGroup" => {
            let is_group = |i: &u32| s.doc.layers.iter().any(|l| l.id == *i && l.kind == LayerKind::Group);
            let ids: Vec<u32> = roots(s, &targets(s, &p)?).into_iter().filter(is_group).collect();
            let last = *ids.last().ok_or("Select a group")?;
            let mut work = Vec::new();
            for g in &ids {
                let mode = s.doc.layers[index(s, *g)?].blend;
                let set = family(s, &[*g]);
                not_locked(s, &set)?;
                let mut list: Vec<Layer> = s.doc.layers.iter().filter(|l| set.contains(&l.id)).cloned().collect();
                list.iter_mut().filter(|l| l.id == *g).for_each(|l| l.blend = BlendMode::Normal);
                work.push((*g, mode, set, bake(s, list)));
            }
            s.push_history("Merge Group");
            let mut merged = 0;
            for (g, mode, set, baked) in work {
                let i = index(s, g)?;
                set_pixels(s, i, baked);
                s.doc.layers[i].blend = if mode == BlendMode::PassThrough { BlendMode::Normal } else { mode };
                let gone: Vec<u32> = set.into_iter().filter(|x| *x != g).collect();
                delete(s, &gone);
                merged += gone.len();
            }
            activate(s, last);
            Ok(json!({"ok": true, "layer": last, "layers": ids, "merged": merged}))
        }
        "layer.stampVisible" | "layer.mergeVisible" | "layer.flattenImage" => {
            let baked = bake(s, s.doc.layers.clone());
            s.push_history(match id {
                "layer.stampVisible" => "Stamp Visible",
                "layer.mergeVisible" => "Merge Visible",
                _ => "Flatten Image",
            });
            let name: &[u8] = match id {
                "layer.stampVisible" => b"Stamp Visible",
                "layer.mergeVisible" => b"Merged",
                _ => b"Background",
            };
            let (w, h) = (s.doc.w, s.doc.h);
            let new = insert_above(s, Layer::new_raster(0, name, w, h, Rgba8::transparent()), None);
            let i = index(s, new)?;
            set_pixels(s, i, baked);
            if id != "layer.stampVisible" {
                let flat = id == "layer.flattenImage";
                let parents = scene::parents(&s.doc);
                let shown = |i: usize| {
                    let mut at = Some(i);
                    while let Some(k) = at {
                        if !s.doc.layers[k].flags.visible {
                            return false;
                        }
                        at = parents[k];
                    }
                    true
                };
                let gone: Vec<u32> = (0..parents.len()).filter(|i| flat || shown(*i)).map(|i| s.doc.layers[i].id).filter(|x| *x != new).collect();
                delete(s, &gone);
            }
            activate(s, new);
            Ok(json!({"ok": true, "layer": new, "count": s.doc.layers.len()}))
        }
        "layer.rasterizeLayer" => {
            let ids = targets(s, &p)?;
            let mut done = Vec::new();
            let mut work = Vec::new();
            for i in &ids {
                let l = &s.doc.layers[index(s, *i)?];
                if l.kind == LayerKind::Group || l.kind == LayerKind::Adjustment {
                    return Err("A group or an adjustment layer has no pixels to rasterize".into());
                }
                // Only the content becomes pixels. The style, the mask and the opacity stay.
                let mut plain = l.clone();
                (plain.opacity, plain.fill_opacity, plain.blend, plain.parent_id) = (255, 255, BlendMode::Normal, 0);
                (plain.has_mask, plain.flags.visible, plain.flags.clipped) = (false, true, false);
                plain.effects = LayerEffects::none();
                work.push((*i, plain));
            }
            s.push_history("Rasterize Layer");
            for (i, plain) in work {
                let keep = (s.ext_styles.remove(&i), s.vector_masks.remove(&i));
                let c = &mut s.v5.compositor;
                let own = (c.styles.remove(&i), c.options.remove(&i));
                let baked = bake(s, vec![plain]);
                if let Some(v) = keep.0 {
                    s.ext_styles.insert(i, v);
                }
                if let Some(v) = keep.1 {
                    s.vector_masks.insert(i, v);
                }
                let c = &mut s.v5.compositor;
                if let Some(v) = own.0 {
                    c.styles.insert(i, v);
                }
                if let Some(v) = own.1 {
                    c.options.insert(i, v);
                }
                forget_kind(s, i);
                let k = index(s, i)?;
                let l = &mut s.doc.layers[k];
                (l.pixels, l.has_pixels, l.kind, l.offset_x, l.offset_y) = (baked.0, true, LayerKind::Raster, 0, 0);
                if let Some(d) = baked.1 {
                    s.v5.deep.layers.insert(i, d);
                }
                done.push(i);
            }
            s.dirty = true;
            Ok(json!({"ok": true, "layers": done}))
        }
        "layer.new.layerViaCopy" | "layer.new.layerViaCut" => matting::via(s, &p, id.ends_with("Cut")),
        _ if id.starts_with("layer.matting.") => matting::matting(s, &p, &id["layer.matting.".len()..]),
        "layer.newFillLayer.solidColor" | "layer.newFillLayer.gradient" | "layer.newFillLayer.pattern" => new_fill(s, id, &p),
        "channels.toggleVisibility" => {
            let i = p.u32("index", 0, 0..=3)? as usize;
            s.channel_vis[i] = !s.channel_vis[i];
            s.solo_channel = None;
            Ok(json!({"ok": true, "index": i, "visible": s.channel_vis}))
        }
        "channels.solo" => {
            let i = p.i32("index", -1, i32::MIN..=i32::MAX)?;
            s.solo_channel = usize::try_from(i).ok().filter(|i| *i < 4);
            Ok(json!({"ok": true, "solo": s.solo_channel}))
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}

/// Moves layers between the layers of the same group. Several layers keep their order.
fn arrange(s: &mut StudioSession, how: &str, p: &Params) -> Res {
    if !matches!(how, "bringForward" | "sendBackward" | "bringToFront" | "sendToBack") {
        return Err(format!("Unknown command: layer.arrange.{how}"));
    }
    let ids = targets(s, p)?;
    let parents = scene::parents(&s.doc);
    let l = &s.doc.layers;
    let picked = |i: &usize| ids.contains(&l[*i].id);
    let mut groups: Vec<Option<usize>> = (0..l.len()).filter(picked).map(|i| parents[i]).collect();
    groups.sort_unstable();
    groups.dedup();
    let mut next: Vec<usize> = (0..l.len()).collect();
    for g in groups {
        let slots: Vec<usize> = (0..l.len()).filter(|k| parents[*k] == g).collect();
        let mut order = slots.clone();
        match how {
            "bringForward" => {
                for k in (1..order.len()).rev() {
                    if picked(&order[k - 1]) && !picked(&order[k]) {
                        order.swap(k - 1, k);
                    }
                }
            }
            "sendBackward" => {
                for k in 1..order.len() {
                    if picked(&order[k]) && !picked(&order[k - 1]) {
                        order.swap(k - 1, k);
                    }
                }
            }
            _ => {
                let front = how == "bringToFront";
                // The Background layer stays at the bottom.
                let background = !front && g.is_none() && l[slots[0]].name == b"Background" && !picked(&slots[0]);
                let start = background as usize;
                let (mut low, mut high): (Vec<usize>, Vec<usize>) = slots[start..].iter().copied().partition(picked);
                if front {
                    std::mem::swap(&mut low, &mut high);
                }
                order.truncate(start);
                order.extend(low);
                order.extend(high);
            }
        }
        for (slot, i) in slots.iter().zip(order) {
            next[*slot] = i;
        }
    }
    let moved = !next.is_sorted();
    let (first, last) = (ids[0], ids[ids.len() - 1]);
    if moved {
        s.push_history("Arrange Layer");
        let mut old: Vec<Option<Layer>> = std::mem::take(&mut s.doc.layers).into_iter().map(Some).collect();
        s.doc.layers = next.iter().filter_map(|i| old[*i].take()).collect();
        activate(s, last);
    }
    let at = index(s, first)?;
    Ok(json!({"ok": true, "layer": first, "layers": ids, "moved": moved, "index": at, "active_layer": s.doc.active_layer}))
}

/// Gives each partly transparent pixel the color of the nearest opaque pixel.
fn defringe(o: &Surface, width: i32) -> Surface {
    let mut n = o.clone_surface();
    for y in 0..o.h as i32 {
        for x in 0..o.w as i32 {
            let c = o.get_pixel(x as u32, y as u32);
            if c.a == 0 || c.a == 255 {
                continue;
            }
            let mut best: Option<(i32, Rgba8)> = None;
            for dy in -width..=width {
                for dx in -width..=width {
                    let (qx, qy, d) = (x + dx, y + dy, dx * dx + dy * dy);
                    if qx < 0 || qy < 0 || qx >= o.w as i32 || qy >= o.h as i32 || d > width * width + 1 {
                        continue;
                    }
                    let q = o.get_pixel(qx as u32, qy as u32);
                    if q.a == 255 && best.is_none_or(|b| d < b.0) {
                        best = Some((d, q));
                    }
                }
            }
            if let Some((_, q)) = best {
                n.set_pixel(x as u32, y as u32, Rgba8::new(q.r, q.g, q.b, c.a));
            }
        }
    }
    n
}

fn mask_command(s: &mut StudioSession, how: &str, p: &Params) -> Res {
    let id = *targets(s, p)?.last().ok_or("The document has no layer")?;
    let i = index(s, id)?;
    let (w, h) = (s.doc.w, s.doc.h);
    let has = s.doc.layers[i].has_mask;
    let need = || if has { Ok(()) } else { Err("The layer has no layer mask".to_string()) };
    let selection = || if s.doc.has_selection { Ok(s.doc.selection.clone_mask()) } else { Err("There is no selection".to_string()) };
    let mut pixels = None;
    let mut exact = None;
    let mask: Option<Mask8> = match how {
        // Old callers use this command also for "reveal the selection".
        "revealAll" => Some(if s.doc.has_selection { selection()? } else { Mask8::new(w, h, 255) }),
        "hideAll" => Some(Mask8::new(w, h, 0)),
        "revealSelection" => Some(selection()?),
        "hideSelection" => {
            let sel = selection()?;
            let mut m = if has { s.doc.layers[i].mask.clone_mask() } else { Mask8::new(w, h, 255) };
            for (v, q) in m.data.iter_mut().zip(&sel.data) {
                *v = (*v as u32 * (255 - *q as u32) / 255) as u8;
            }
            Some(m)
        }
        "invert" => {
            need()?;
            let mut m = s.doc.layers[i].mask.clone_mask();
            m.data.iter_mut().for_each(|v| *v = 255 - *v);
            Some(m)
        }
        "delete" => {
            need()?;
            None
        }
        "fromTransparency" | "apply" => {
            let l = &s.doc.layers[i];
            if !l.has_pixels {
                return Err("The layer has no pixels".into());
            }
            if l.flags.locked_all || l.flags.locked_pixels {
                return Err("The layer is locked".into());
            }
            let apply = how == "apply";
            if apply {
                need()?;
            }
            let mut px = l.pixels.clone_surface();
            if apply {
                let mut visible = vec![1.0f32; px.w as usize * px.h as usize];
                scene::multiply_mask(s, l, &mut visible);
                px.data.chunks_exact_mut(4).zip(&visible).for_each(|(p, k)| p[3] = (p[3] as f32 * k).round() as u8);
                // The exact values of a document with 16 or 32 bits.
                let deep = deep::resolve(s, id).or_else(|| s.v5.deep.layers.get(&id).cloned());
                exact = deep.filter(|d| (d.w, d.h) == (px.w, px.h)).map(|d| {
                    let mut v = d.rgba.to_vec();
                    v.chunks_exact_mut(4).zip(&visible).for_each(|(p, k)| p[3] *= k);
                    DeepBuffer { rgba: Arc::new(v), ..d }
                });
            }
            let mut m = Mask8::new(w, h, 0);
            let (pw, ph) = (px.w, px.h);
            for (x, y) in (0..ph).flat_map(|y| (0..pw).map(move |x| (x, y))).filter(|_| !apply) {
                let (dx, dy) = (x as i64 + l.offset_x as i64, y as i64 + l.offset_y as i64);
                let mut c = px.get_pixel(x, y);
                if dx >= 0 && dy >= 0 && dx < w as i64 && dy < h as i64 {
                    m.set(dx as u32, dy as u32, c.a);
                }
                c.a = if c.a > 0 { 255 } else { 0 };
                px.set_pixel(x, y, c);
            }
            pixels = Some(px);
            (!apply).then_some(m)
        }
        "toggleEnabled" => {
            need()?;
            let on = p.bool("enabled", !s.doc.layers[i].flags.mask_enabled)?;
            change(s, &[id], "Layer Mask", |l| l.flags.mask_enabled = on);
            return Ok(json!({"ok": true, "layer": id, "enabled": on}));
        }
        "setOptions" => {
            let mut o = scene::mask_options(s, id);
            o.density = p.f32("density", o.density * 100.0, 0.0..=100.0)? / 100.0;
            o.feather = p.f32("feather", o.feather, 0.0..=1000.0)?;
            let now = mask_link::of(s, id);
            let layer = p.bool("linked", now.layer)?;
            o.vector_density = p.f32("vectorDensity", o.vector_density * 100.0, 0.0..=100.0)? / 100.0;
            o.vector_feather = p.f32("vectorFeather", o.vector_feather, 0.0..=1000.0)?;
            o.vector_enabled = p.bool("vectorEnabled", o.vector_enabled)?;
            s.push_history("Mask Properties");
            s.v5.compositor.masks.insert(id, o);
            mask_link::set(s, id, Links { layer, ..now });
            return Ok(json!({"ok": true, "layer": id, "options": scene::mask_options(s, id)}));
        }
        "copyTo" => {
            need()?;
            let to = p.u32("target", 0, 0..=u32::MAX)?;
            if to == 0 {
                return Err("Missing `target`".into());
            }
            index(s, to)?;
            let m = s.doc.layers[i].mask.clone_mask();
            let o = s.v5.compositor.masks.get(&id).copied();
            change(s, &[to], "Copy Layer Mask", |l| {
                l.mask = m.clone_mask();
                (l.has_mask, l.flags.mask_enabled) = (true, true);
            });
            if let Some(o) = o {
                s.v5.compositor.masks.insert(to, o);
            }
            return Ok(json!({"ok": true, "layer": id, "target": to}));
        }
        _ => return Err(format!("Unknown command: layer.layerMask.{how}")),
    };
    s.push_history("Layer Mask");
    let l = &mut s.doc.layers[i];
    l.has_mask = mask.is_some();
    if let Some(m) = mask {
        l.mask = m;
        l.flags.mask_enabled = true;
    }
    if let Some(px) = pixels {
        l.pixels = px;
        s.v5.deep.layers.remove(&id);
    }
    if !s.doc.layers[i].has_mask {
        // The next mask of the layer starts with the normal settings.
        if let Some(o) = s.v5.compositor.masks.get_mut(&id) {
            (o.density, o.feather) = (1.0, 0.0);
        }
        let now = mask_link::of(s, id);
        mask_link::set(s, id, Links { layer: true, ..now });
    }
    if let Some(d) = exact {
        deep::store(s, id, d)?;
    }
    s.dirty = true;
    Ok(json!({"ok": true, "layer": id, "has_mask": s.doc.layers[i].has_mask}))
}

fn rgb(p: &Params, key: &str, d: [u8; 3]) -> Result<[u8; 3], String> {
    let c = p.color(key, Rgba8::new(d[0], d[1], d[2], 255))?;
    Ok([c.r, c.g, c.b])
}

fn part(p: &Params, key: &str, d: f32) -> Result<f32, String> {
    Ok(p.f32(key, d * 100.0, 0.0..=100.0)? / 100.0)
}

fn mode_of(p: &Params, d: BlendMode) -> Result<BlendMode, String> {
    match p.str("blend")? {
        None => Ok(d),
        Some(n) => blend::from_name(n).filter(|m| *m != BlendMode::PassThrough).ok_or_else(|| format!("Unknown blend mode: {n}")),
    }
}

fn choice<T: Copy>(p: &Params, key: &str, d: T, list: &[(&str, T)]) -> Result<T, String> {
    match p.str(key)? {
        None => Ok(d),
        Some(n) => list
            .iter()
            .find(|x| x.0.eq_ignore_ascii_case(n))
            .map(|x| x.1)
            .ok_or_else(|| format!("`{key}` must be one of: {}", list.iter().map(|x| x.0).collect::<Vec<_>>().join(", "))),
    }
}

fn contour(p: &Params, key: &str, d: Contour) -> Result<Contour, String> {
    let Some(a) = p.array(key)? else { return Ok(d) };
    if a.len() > 256 {
        return Err(format!("`{key}` has more than 256 points"));
    }
    let point = |v: &Value| {
        let q = v.as_array().filter(|q| q.len() == 2)?;
        Some((q[0].as_f64()? as f32, q[1].as_f64()? as f32))
    };
    a.iter().map(point).collect::<Option<Vec<_>>>().map(Contour).ok_or_else(|| format!("`{key}` must be a list of [x, y] points"))
}

/// Reads a gradient. `stops` is a list of [position, color, opacity] with values from 0 to 1.
fn gradient(p: &Params, d: GradientFill) -> Result<GradientFill, String> {
    let mut g = d;
    if let Some(a) = p.array("stops")? {
        if a.is_empty() || a.len() > 256 {
            return Err("`stops` must have 1 to 256 entries".into());
        }
        let stop = |v: &Value| {
            let q = v.as_array().filter(|q| q.len() == 2 || q.len() == 3)?;
            let c = parse_color(&q[1])?;
            let opacity = match q.get(2) {
                Some(o) => o.as_f64()? as f32,
                None => 1.0,
            };
            Some(GradientStop { pos: q[0].as_f64()? as f32, color: [c.r, c.g, c.b], opacity })
        };
        g.stops = a.iter().map(stop).collect::<Option<_>>().ok_or("`stops` must be a list of [position, color, opacity]")?;
    } else if p.has("startColor") || p.has("endColor") {
        // A style from JSON can have an empty list.
        let (a, b) = (g.stops.first().map_or([0; 3], |x| x.color), g.stops.last().map_or([255; 3], |x| x.color));
        g.stops = two_stops(rgb(p, "startColor", a)?, rgb(p, "endColor", b)?);
    }
    g.style = choice(
        p,
        "style",
        g.style,
        &[
            ("linear", GradientStyle::Linear),
            ("radial", GradientStyle::Radial),
            ("angle", GradientStyle::Angle),
            ("reflected", GradientStyle::Reflected),
            ("diamond", GradientStyle::Diamond),
        ],
    )?;
    g.angle_deg = p.f32("angle", g.angle_deg, -360.0..=360.0)?;
    g.scale = p.f32("scale", g.scale * 100.0, 1.0..=1000.0)? / 100.0;
    g.reverse = p.bool("reverse", g.reverse)?;
    g.align_with_layer = p.bool("alignWithLayer", g.align_with_layer)?;
    g.dither = p.bool("dither", g.dither)?;
    g.smoothness = p.f32("smoothness", g.smoothness * 100.0, 0.0..=100.0)? / 100.0;
    Ok(g)
}

fn two_stops(a: [u8; 3], b: [u8; 3]) -> Vec<GradientStop> {
    vec![GradientStop { pos: 0.0, color: a, opacity: 1.0 }, GradientStop { pos: 1.0, color: b, opacity: 1.0 }]
}

fn plain_gradient(a: [u8; 3], b: [u8; 3], angle: f32) -> GradientFill {
    GradientFill {
        stops: two_stops(a, b),
        style: GradientStyle::Linear,
        angle_deg: angle,
        scale: 1.0,
        reverse: false,
        align_with_layer: true,
        dither: false,
        smoothness: 0.0,
    }
}

/// The pattern with the name `pattern`, or the first pattern of the library.
fn pattern(s: &StudioSession, p: &Params, old: Option<&PatternFill>) -> Result<PatternFill, String> {
    let name = p.str("pattern")?.filter(|n| !n.is_empty()).or(old.map(|o| o.name.as_str()));
    let found = match name {
        Some(n) => s.patterns.iter().find(|q| q.name == n).ok_or_else(|| format!("There is no pattern \"{n}\""))?,
        None => s.patterns.first().ok_or("The pattern library is empty")?,
    };
    let size = found.w as usize * found.h as usize * 4;
    if size == 0 || found.pixels.len() < size {
        return Err(format!("The pattern \"{}\" has no pixels", found.name));
    }
    let mut tile = Surface::blank(found.w, found.h);
    let n = tile.data.len().min(size);
    tile.data[..n].copy_from_slice(&found.pixels[..n]);
    Ok(PatternFill {
        name: found.name.clone(),
        tile: Some(std::sync::Arc::new(tile)),
        scale: p.f32("scale", old.map_or(100.0, |o| o.scale * 100.0), 1.0..=1000.0)? / 100.0,
        offset: old.map_or((0.0, 0.0), |o| o.offset),
        link_with_layer: p.bool("linkWithLayer", old.is_none_or(|o| o.link_with_layer))?,
    })
}

fn new_fill(s: &mut StudioSession, id: &str, p: &Params) -> Res {
    let (f, b) = (s.foreground, s.background);
    let (name, base, fill) = match id.rsplit('.').next() {
        Some("solidColor") => {
            let c = p.color("color", f)?;
            ("Color Fill", FillSpec::Solid { color: c }, EffectFill::Color([c.r, c.g, c.b]))
        }
        Some("gradient") => {
            let g = gradient(p, plain_gradient([f.r, f.g, f.b], [b.r, b.g, b.b], 45.0))?;
            ("Gradient Fill", FillSpec::LinearGradient { start: f, end: b, angle_deg: 45 }, EffectFill::Gradient(g))
        }
        _ => ("Pattern Fill", FillSpec::Solid { color: Rgba8::transparent() }, EffectFill::Pattern(pattern(s, p, None)?)),
    };
    let above = s.doc.layers.get(s.active_layer_idx()).map(|l| l.id);
    s.push_history("New Fill Layer");
    let new = insert_above(s, Layer::new_fill(0, name.as_bytes(), base), above);
    s.v5.compositor.fills.insert(new, fill);
    Ok(json!({"ok": true, "layer": new, "active_layer": s.doc.active_layer}))
}

/// The style and the options of a layer, also for a layer with effects of the base format.
pub fn style_of(s: &StudioSession, id: u32) -> (LayerStyle, BlendOptions) {
    let c = &s.v5.compositor;
    let own = c.options.get(&id).cloned();
    if let Some(st) = c.styles.get(&id) {
        return (st.clone(), own.unwrap_or_default());
    }
    let old = s.doc.find_layer_index(id).and_then(|i| legacy::convert(&s.doc.layers[i].effects, s.ext_styles.get(&id)));
    let (st, o) = old.unwrap_or_else(|| (LayerStyle { enabled: true, ..LayerStyle::default() }, BlendOptions::default()));
    (st, own.unwrap_or(o))
}

/// Stores a style and sets the base flags, so that old readers show the same effects.
fn store_style(s: &mut StudioSession, id: u32, st: LayerStyle, o: BlendOptions) {
    if let Some(i) = s.doc.find_layer_index(id) {
        let e = &mut s.doc.layers[i].effects;
        e.effects_enabled = st.enabled;
        let shadow = st.drop_shadows.iter().rev().find(|x| x.enabled);
        e.drop_shadow_on = shadow.is_some();
        if let Some(x) = shadow {
            let a = x.angle_deg.to_radians();
            e.drop_shadow_color = Rgba8::new(x.color[0], x.color[1], x.color[2], 255);
            e.drop_shadow_opacity = (x.opacity * 255.0 + 0.5) as u8;
            e.drop_shadow_dx = (-a.cos() * x.distance).round() as i16;
            e.drop_shadow_dy = (a.sin() * x.distance).round() as i16;
            e.drop_shadow_blur = legacy::blur_of_size(x.size);
        }
        let glow = st.outer_glow.as_ref().filter(|g| g.enabled);
        e.outer_glow_on = glow.is_some();
        if let Some(g) = glow {
            if let EffectFill::Color(c) = g.fill {
                e.outer_glow_color = Rgba8::new(c[0], c[1], c[2], 255);
            }
            e.outer_glow_opacity = (g.opacity * 255.0 + 0.5) as u8;
            e.outer_glow_radius = legacy::blur_of_size(g.size);
        }
        let solid = st.overlays.iter().rev().filter(|x| x.enabled).find_map(|x| match x.fill {
            EffectFill::Color(c) => Some((c, x.opacity)),
            _ => None,
        });
        e.color_overlay_on = solid.is_some();
        if let Some((c, op)) = solid {
            e.color_overlay_color = Rgba8::new(c[0], c[1], c[2], 255);
            e.color_overlay_opacity = (op * 255.0 + 0.5) as u8;
        }
        e.stroke_on = st.strokes.iter().any(|x| x.enabled);
    }
    let c = &mut s.v5.compositor;
    if o.is_default() {
        c.options.remove(&id);
    } else {
        c.options.insert(id, o);
    }
    c.styles.insert(id, st);
    s.dirty = true;
}

/// The entry `index` of a list. The index after the last entry adds an entry.
fn entry<T>(list: &mut Vec<T>, p: &Params, new: impl FnOnce() -> T) -> Result<usize, String> {
    let i = p.u32("index", 0, 0..=9)? as usize;
    if i > list.len() {
        return Err(format!("`index` must be between 0 and {}", list.len()));
    }
    if i == list.len() {
        list.push(new());
    }
    Ok(i)
}

fn default_shadow() -> Shadow {
    Shadow {
        enabled: true,
        blend: BlendMode::Multiply,
        color: [0; 3],
        opacity: 0.35,
        angle_deg: 120.0,
        use_global_light: true,
        distance: 5.0,
        spread: 0.0,
        size: 5.0,
        contour: Contour::default(),
        noise: 0.0,
        knocks_out: true,
    }
}

fn default_glow(center: bool) -> Glow {
    Glow {
        enabled: true,
        blend: BlendMode::Screen,
        opacity: 0.35,
        fill: EffectFill::Color([255, 255, 190]),
        noise: 0.0,
        precise: false,
        spread: 0.0,
        size: 7.0,
        contour: Contour::default(),
        range: 0.5,
        jitter: 0.0,
        source: if center { GlowSource::Center } else { GlowSource::Edge },
    }
}

fn default_bevel() -> Bevel {
    Bevel {
        enabled: true,
        style: BevelStyle::InnerBevel,
        technique: BevelTechnique::Smooth,
        depth: 1.0,
        up: true,
        size: 7.0,
        soften: 0.0,
        angle_deg: 120.0,
        altitude_deg: 30.0,
        use_global_light: true,
        gloss: Contour::default(),
        highlight_blend: BlendMode::Screen,
        highlight_color: [255; 3],
        highlight_opacity: 0.5,
        shadow_blend: BlendMode::Multiply,
        shadow_color: [0; 3],
        shadow_opacity: 0.5,
        contour: Contour::default(),
    }
}

fn default_stroke() -> Stroke {
    Stroke { enabled: true, size: 3.0, position: StrokePosition::Outside, blend: BlendMode::Normal, opacity: 1.0, fill: EffectFill::Color([0; 3]) }
}

fn overlay(fill: EffectFill) -> Overlay {
    Overlay { enabled: true, blend: BlendMode::Normal, opacity: 1.0, fill }
}

/// Changes one effect of a style with the parameters of a command.
fn set_effect(s: &StudioSession, st: &mut LayerStyle, o: &mut BlendOptions, what: &str, p: &Params) -> Result<(), String> {
    match what {
        "dropShadow" | "innerShadow" => {
            let list = if what == "dropShadow" { &mut st.drop_shadows } else { &mut st.inner_shadows };
            let i = entry(list, p, default_shadow)?;
            let x = &mut list[i];
            x.enabled = p.bool("enabled", true)?;
            x.blend = mode_of(p, x.blend)?;
            x.color = rgb(p, "color", x.color)?;
            x.opacity = part(p, "opacity", x.opacity)?;
            // An angle without the other parameter means: do not use the global light.
            x.use_global_light = p.bool("useGlobalLight", x.use_global_light && !p.has("angle"))?;
            x.angle_deg = p.f32("angle", x.angle_deg, -360.0..=360.0)?;
            x.distance = p.f32("distance", x.distance, 0.0..=30000.0)?;
            x.spread = part(p, "spread", x.spread)?;
            x.size = p.f32("size", x.size, 0.0..=250.0)?;
            x.noise = part(p, "noise", x.noise)?;
            x.knocks_out = p.bool("knocksOut", x.knocks_out)?;
            x.contour = contour(p, "contour", x.contour.clone())?;
        }
        "outerGlow" | "innerGlow" => {
            let slot = if what == "outerGlow" { &mut st.outer_glow } else { &mut st.inner_glow };
            let x = slot.get_or_insert_with(|| default_glow(false));
            x.enabled = p.bool("enabled", true)?;
            x.blend = mode_of(p, x.blend)?;
            x.opacity = part(p, "opacity", x.opacity)?;
            if p.has("color") {
                x.fill = EffectFill::Color(rgb(p, "color", [255; 3])?);
            }
            if p.has("stops") {
                x.fill = EffectFill::Gradient(gradient(p, plain_gradient([255; 3], [0; 3], 0.0))?);
            }
            x.spread = part(p, "spread", x.spread)?;
            x.size = p.f32("size", x.size, 0.0..=250.0)?;
            x.noise = part(p, "noise", x.noise)?;
            x.range = p.f32("range", x.range * 100.0, 1.0..=100.0)? / 100.0;
            x.jitter = part(p, "jitter", x.jitter)?;
            x.precise = p.bool("precise", x.precise)?;
            let center = p.bool("center", x.source == GlowSource::Center)?;
            x.source = if center { GlowSource::Center } else { GlowSource::Edge };
            x.contour = contour(p, "contour", x.contour.clone())?;
        }
        "bevelEmboss" => {
            let x = st.bevel.get_or_insert_with(default_bevel);
            x.enabled = p.bool("enabled", true)?;
            x.style = choice(
                p,
                "style",
                x.style,
                &[
                    ("innerBevel", BevelStyle::InnerBevel),
                    ("outerBevel", BevelStyle::OuterBevel),
                    ("emboss", BevelStyle::Emboss),
                    ("pillowEmboss", BevelStyle::PillowEmboss),
                    ("strokeEmboss", BevelStyle::StrokeEmboss),
                ],
            )?;
            x.technique = choice(
                p,
                "technique",
                x.technique,
                &[("smooth", BevelTechnique::Smooth), ("chiselHard", BevelTechnique::ChiselHard), ("chiselSoft", BevelTechnique::ChiselSoft)],
            )?;
            x.depth = p.f32("depth", x.depth * 100.0, 1.0..=1000.0)? / 100.0;
            x.up = p.bool("up", x.up)?;
            x.size = p.f32("size", x.size, 0.0..=250.0)?;
            x.soften = p.f32("soften", x.soften, 0.0..=16.0)?;
            x.use_global_light = p.bool("useGlobalLight", x.use_global_light && !p.has("angle") && !p.has("altitude"))?;
            x.angle_deg = p.f32("angle", x.angle_deg, -360.0..=360.0)?;
            x.altitude_deg = p.f32("altitude", x.altitude_deg, 0.0..=90.0)?;
            x.highlight_color = rgb(p, "highlightColor", x.highlight_color)?;
            x.highlight_opacity = part(p, "highlightOpacity", x.highlight_opacity)?;
            x.shadow_color = rgb(p, "shadowColor", x.shadow_color)?;
            x.shadow_opacity = part(p, "shadowOpacity", x.shadow_opacity)?;
            x.contour = contour(p, "contour", x.contour.clone())?;
            x.gloss = contour(p, "gloss", x.gloss.clone())?;
            if p.has("texture") {
                let q = json!({"pattern": p.required_str("texture")?});
                let pattern = pattern(s, &Params(&q), None)?;
                let depth = p.f32("textureDepth", 100.0, -1000.0..=1000.0)? / 100.0;
                let invert = p.bool("textureInvert", false)?;
                o.texture = Some(super::options::BevelTexture { enabled: true, pattern, depth, invert });
            }
        }
        "satin" => {
            let x = st.satin.get_or_insert_with(|| Satin {
                enabled: true,
                blend: BlendMode::Multiply,
                color: [0; 3],
                opacity: 0.5,
                angle_deg: 19.0,
                distance: 11.0,
                size: 14.0,
                contour: Contour::default(),
                invert: true,
            });
            x.enabled = p.bool("enabled", true)?;
            x.blend = mode_of(p, x.blend)?;
            x.color = rgb(p, "color", x.color)?;
            x.opacity = part(p, "opacity", x.opacity)?;
            x.angle_deg = p.f32("angle", x.angle_deg, -360.0..=360.0)?;
            x.distance = p.f32("distance", x.distance, 0.0..=250.0)?;
            x.size = p.f32("size", x.size, 0.0..=250.0)?;
            x.invert = p.bool("invert", x.invert)?;
            x.contour = contour(p, "contour", x.contour.clone())?;
        }
        "colorOverlay" | "gradientOverlay" | "patternOverlay" => {
            let same = |f: &EffectFill| {
                matches!(
                    (what, f),
                    ("colorOverlay", EffectFill::Color(_))
                        | ("gradientOverlay", EffectFill::Gradient(_))
                        | ("patternOverlay", EffectFill::Pattern(_))
                )
            };
            // Without an index, the command changes the first overlay of its kind.
            let i = match st.overlays.iter().position(|x| same(&x.fill)) {
                Some(i) if !p.bool("add", false)? => i,
                _ => {
                    let fill = match what {
                        "colorOverlay" => EffectFill::Color([128; 3]),
                        "gradientOverlay" => EffectFill::Gradient(plain_gradient([0; 3], [255; 3], 90.0)),
                        _ => EffectFill::Pattern(pattern(s, p, None)?),
                    };
                    // Photoshop draws the pattern first, then the gradient, then the color.
                    let rank = |f: &EffectFill| match f {
                        EffectFill::Pattern(_) => 0,
                        EffectFill::Gradient(_) => 1,
                        EffectFill::Color(_) => 2,
                    };
                    let at = st.overlays.iter().position(|x| rank(&x.fill) > rank(&fill)).unwrap_or(st.overlays.len());
                    st.overlays.insert(at, overlay(fill));
                    at
                }
            };
            let x = &mut st.overlays[i];
            x.enabled = p.bool("enabled", true)?;
            x.blend = mode_of(p, x.blend)?;
            x.opacity = part(p, "opacity", x.opacity)?;
            x.fill = match &x.fill {
                EffectFill::Color(c) => EffectFill::Color(rgb(p, "color", *c)?),
                EffectFill::Gradient(g) => EffectFill::Gradient(gradient(p, g.clone())?),
                EffectFill::Pattern(q) => {
                    if q.tile.is_some() && !p.has("pattern") {
                        let scale = p.f32("scale", q.scale * 100.0, 1.0..=1000.0)? / 100.0;
                        let link = p.bool("linkWithLayer", q.link_with_layer)?;
                        EffectFill::Pattern(PatternFill { scale, link_with_layer: link, ..q.clone() })
                    } else {
                        EffectFill::Pattern(pattern(s, p, Some(q))?)
                    }
                }
            };
        }
        "stroke" => {
            let i = entry(&mut st.strokes, p, default_stroke)?;
            let x = &mut st.strokes[i];
            x.enabled = p.bool("enabled", true)?;
            x.size = p.f32("size", x.size, 1.0..=250.0)?;
            x.position = choice(
                p,
                "position",
                x.position,
                &[("outside", StrokePosition::Outside), ("inside", StrokePosition::Inside), ("center", StrokePosition::Center)],
            )?;
            x.blend = mode_of(p, x.blend)?;
            x.opacity = part(p, "opacity", x.opacity)?;
            if p.has("color") {
                x.fill = EffectFill::Color(rgb(p, "color", [0; 3])?);
            } else if p.has("stops") {
                x.fill = EffectFill::Gradient(gradient(p, plain_gradient([0; 3], [255; 3], 90.0))?);
            } else if p.has("pattern") {
                x.fill = EffectFill::Pattern(pattern(s, p, None)?);
            }
        }
        "blendingOptions" => {
            o.knockout = choice(p, "knockout", o.knockout, &[("none", Knockout::None), ("shallow", Knockout::Shallow), ("deep", Knockout::Deep)])?;
            for (i, k) in ["red", "green", "blue"].iter().enumerate() {
                o.channels[i] = p.bool(k, o.channels[i])?;
            }
            o.blend_interior_as_group = p.bool("blendInteriorAsGroup", o.blend_interior_as_group)?;
            o.blend_clipped_as_group = p.bool("blendClippedAsGroup", o.blend_clipped_as_group)?;
            o.transparency_shapes_layer = p.bool("transparencyShapesLayer", o.transparency_shapes_layer)?;
            o.layer_mask_hides_effects = p.bool("layerMaskHidesEffects", o.layer_mask_hides_effects)?;
            o.vector_mask_hides_effects = p.bool("vectorMaskHidesEffects", o.vector_mask_hides_effects)?;
            o.stroke_overprint = p.bool("strokeOverprint", o.stroke_overprint)?;
            if let Some(a) = p.array("blendIf")? {
                if a.len() != 4 {
                    return Err("`blendIf` must have 4 entries: gray, red, green, blue".into());
                }
                for (r, v) in st.blend_if.iter_mut().zip(a) {
                    *r = serde_json::from_value(v.clone()).map_err(|e| format!("`blendIf` is not valid: {e}"))?;
                    if !r.this_layer.is_sorted() || !r.underlying.is_sorted() {
                        return Err("The four values of a `blendIf` range must be in ascending order".into());
                    }
                }
            }
        }
        _ => return Err(format!("Unknown command: layer.layerStyle.{what}")),
    }
    Ok(())
}

fn preset(name: &str) -> Option<LayerStyle> {
    let mut st = LayerStyle { enabled: true, ..LayerStyle::default() };
    let color = |c| EffectFill::Color(c);
    match name {
        "Soft Shadow" => st.drop_shadows.push(Shadow { distance: 8.0, size: 24.0, opacity: 0.4, ..default_shadow() }),
        "Hard Shadow" => st.drop_shadows.push(Shadow { distance: 10.0, size: 0.0, opacity: 0.6, ..default_shadow() }),
        "Neon Glow" => {
            st.outer_glow = Some(Glow { fill: color([0, 255, 220]), size: 30.0, opacity: 0.9, ..default_glow(false) });
            st.inner_glow = Some(Glow { fill: color([200, 255, 250]), size: 8.0, opacity: 0.8, ..default_glow(false) });
        }
        "Glass Button" => {
            st.overlays.push(overlay(EffectFill::Gradient(plain_gradient([20, 90, 180], [120, 190, 250], 90.0))));
            st.inner_shadows.push(Shadow { blend: BlendMode::Screen, color: [255; 3], opacity: 0.6, distance: 3.0, ..default_shadow() });
            st.drop_shadows.push(Shadow { distance: 4.0, size: 10.0, ..default_shadow() });
            st.strokes.push(Stroke { size: 1.0, fill: color([10, 50, 110]), ..default_stroke() });
        }
        "Chrome" | "Gold" => {
            let c: [[u8; 3]; 4] = if name == "Gold" {
                [[110, 70, 10], [255, 215, 90], [160, 105, 20], [255, 240, 170]]
            } else {
                [[60, 66, 74], [240, 244, 248], [96, 104, 114], [255, 255, 255]]
            };
            let mut g = plain_gradient(c[0], c[3], 90.0);
            g.stops = c.iter().zip([0.0, 0.48, 0.52, 1.0]).map(|(c, pos)| GradientStop { pos, color: *c, opacity: 1.0 }).collect();
            st.overlays.push(overlay(EffectFill::Gradient(g)));
            st.bevel = Some(Bevel { size: 5.0, technique: BevelTechnique::ChiselSoft, ..default_bevel() });
            st.drop_shadows.push(Shadow { distance: 3.0, size: 6.0, ..default_shadow() });
        }
        "Letterpress" => {
            st.inner_shadows.push(Shadow { distance: 1.0, size: 2.0, opacity: 0.6, ..default_shadow() });
            st.drop_shadows.push(Shadow { blend: BlendMode::Normal, color: [255; 3], opacity: 0.5, distance: 1.0, size: 0.0, ..default_shadow() });
        }
        "Outline" => st.strokes.push(default_stroke()),
        "Emboss" => st.bevel = Some(Bevel { style: BevelStyle::Emboss, ..default_bevel() }),
        "Sunset" => {
            let mut g = plain_gradient([255, 94, 58], [255, 205, 90], 90.0);
            g.stops.insert(1, GradientStop { pos: 0.5, color: [255, 149, 0], opacity: 1.0 });
            st.overlays.push(overlay(EffectFill::Gradient(g)));
            st.outer_glow = Some(Glow { fill: color([255, 120, 60]), size: 18.0, opacity: 0.5, ..default_glow(false) });
        }
        _ => return None,
    }
    Some(st)
}

fn scale_style(st: &mut LayerStyle, k: f32) {
    let f = |v: &mut f32| *v *= k;
    for x in st.drop_shadows.iter_mut().chain(&mut st.inner_shadows) {
        f(&mut x.distance);
        f(&mut x.size);
    }
    for x in [&mut st.outer_glow, &mut st.inner_glow].into_iter().flatten() {
        f(&mut x.size);
    }
    if let Some(x) = &mut st.bevel {
        f(&mut x.size);
        f(&mut x.soften);
    }
    if let Some(x) = &mut st.satin {
        f(&mut x.size);
        f(&mut x.distance);
    }
    st.strokes.iter_mut().for_each(|x| f(&mut x.size));
    let fills = st.overlays.iter_mut().map(|o| &mut o.fill).chain(st.strokes.iter_mut().map(|x| &mut x.fill));
    for x in fills {
        if let EffectFill::Pattern(q) = x {
            f(&mut q.scale);
        }
    }
}

fn style_command(s: &mut StudioSession, what: &str, p: &Params) -> Res {
    let empty = p.0.as_object().is_none_or(|o| o.is_empty());
    match what {
        "dialog" => return Ok(json!({"ui_action": "layerStyle"})),
        "extended" => return Ok(json!({"ui_action": "blendIf"})),
        "presets" => {
            let user: Vec<&str> = s.v5.compositor.user_styles.iter().map(|u| u.name.as_str()).collect();
            return Ok(json!({"ok": true, "presets": PRESETS, "userStyles": user}));
        }
        "saveStyle" | "renameStyle" | "deleteStyle" | "exportStyles" | "importStyles" => return user_style(s, what, p),
        "createLayers" => {
            let id = *targets(s, p)?.last().ok_or("The document has no layer")?;
            return split::create_layers(s, id);
        }
        "globalLight" => {
            let mut l = s.v5.compositor.global_light;
            l.angle_deg = p.f32("angle", l.angle_deg, -360.0..=360.0)?;
            l.altitude_deg = p.f32("altitude", l.altitude_deg, 0.0..=90.0)?;
            if !empty {
                s.push_history("Global Light");
                s.v5.compositor.global_light = l;
                s.dirty = true;
            }
            return Ok(json!({"ok": true, "light": l}));
        }
        _ => {}
    }
    let ids = targets(s, p)?;
    let first = ids[0];
    let done = |ids: &[u32]| Ok(json!({"ok": true, "layers": ids}));
    match what {
        // Without parameters, these commands switch the effects of the base format.
        "dropShadow" | "outerGlow" | "colorOverlay" if empty && !ids.iter().any(|i| s.v5.compositor.styles.contains_key(i)) => {
            change(s, &ids, "Layer Style", |l| {
                let e = &mut l.effects;
                match what {
                    "dropShadow" => e.drop_shadow_on = !e.drop_shadow_on,
                    "outerGlow" => e.outer_glow_on = !e.outer_glow_on,
                    _ => e.color_overlay_on = !e.color_overlay_on,
                }
                e.effects_enabled = true;
            });
            let e = s.doc.layers[index(s, first)?].effects;
            let on = [e.drop_shadow_on, e.outer_glow_on, e.color_overlay_on];
            Ok(json!({"ok": true, "layers": ids, "drop_shadow": on[0], "outer_glow": on[1], "color_overlay": on[2]}))
        }
        "clearLayerStyle" => {
            s.push_history("Clear Layer Style");
            for i in &ids {
                s.ext_styles.remove(i);
                s.v5.compositor.styles.remove(i);
                s.v5.compositor.options.remove(i);
                let k = index(s, *i)?;
                s.doc.layers[k].effects = LayerEffects::none();
            }
            s.dirty = true;
            done(&ids)
        }
        "get" => {
            let (st, o) = style_of(s, first);
            Ok(json!({"ok": true, "layer": first, "style": st, "options": o}))
        }
        "copy" => {
            let i = index(s, first)?;
            s.copied_style = Some((s.doc.layers[i].effects, s.ext_styles.get(&first).copied().unwrap_or_default()));
            s.v5.compositor.copied = Some(style_of(s, first));
            Ok(json!({"ok": true, "layer": first}))
        }
        "paste" => {
            let (st, o) = s.v5.compositor.copied.clone().ok_or("Copy a layer style first")?;
            s.push_history("Paste Layer Style");
            let old = s.copied_style;
            for i in &ids {
                if let Some((e, x)) = old {
                    let k = index(s, *i)?;
                    s.doc.layers[k].effects = e;
                    s.ext_styles.insert(*i, x);
                }
                store_style(s, *i, st.clone(), o.clone());
            }
            done(&ids)
        }
        "rasterize" => {
            not_locked(s, &ids)?;
            let mut work = Vec::new();
            for id in &ids {
                let i = index(s, *id)?;
                let mut l = s.doc.layers[i].clone();
                if l.kind == LayerKind::Group || l.kind == LayerKind::Adjustment {
                    return Err("Select a layer with pixels".into());
                }
                (l.blend, l.opacity, l.parent_id) = (BlendMode::Normal, 255, 0);
                (l.flags.clipped, l.flags.visible) = (false, true);
                work.push((i, bake(s, vec![l])));
            }
            s.push_history("Rasterize Layer Style");
            for (i, baked) in work {
                let l = &s.doc.layers[i];
                let (mode, op, clipped) = (l.blend, l.opacity, l.flags.clipped);
                set_pixels(s, i, baked);
                let l = &mut s.doc.layers[i];
                (l.blend, l.opacity, l.flags.clipped) = (mode, op, clipped);
            }
            s.dirty = true;
            done(&ids)
        }
        _ => {
            // All values are checked before the first change.
            let mut new = Vec::new();
            for i in &ids {
                let (mut st, mut o) = style_of(s, *i);
                match what {
                    "set" => {
                        let v = p.get("style").ok_or("Missing `style`")?;
                        st = serde_json::from_value(v.clone()).map_err(|e| format!("`style` is not valid: {e}"))?;
                        if let Some(v) = p.get("options") {
                            o = serde_json::from_value(v.clone()).map_err(|e| format!("`options` is not valid: {e}"))?;
                        }
                    }
                    "scaleEffects" => scale_style(&mut st, p.f32("scale", 100.0, 1.0..=1000.0)? / 100.0),
                    "applyPreset" => {
                        let n = p.str_or("name", PRESETS[0])?;
                        if let Some(u) = s.v5.compositor.user_styles.iter().find(|u| u.name == n) {
                            (st, o) = (u.style.clone(), u.options.clone());
                        } else {
                            st = preset(n).ok_or_else(|| format!("There is no style preset \"{n}\""))?;
                        }
                    }
                    _ => {
                        if empty && what != "blendingOptions" && toggle(&mut st, what) {
                            // The effect exists: a command without parameters turns it on or off.
                        } else {
                            set_effect(s, &mut st, &mut o, what, p)?;
                            st.enabled = true;
                        }
                    }
                }
                new.push((*i, st, o));
            }
            s.push_history("Layer Style");
            for (i, st, o) in new {
                store_style(s, i, st, o);
            }
            done(&ids)
        }
    }
}

/// The library of the user. It is an application setting, so these commands need no undo step.
fn user_style(s: &mut StudioSession, what: &str, p: &Params) -> Res {
    let name = p.str("name")?.map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
    let known = |s: &StudioSession, n: &str| s.v5.compositor.user_styles.iter().any(|u| u.name == n);
    match what {
        "saveStyle" => {
            let name = name.ok_or("Missing `name`")?;
            if PRESETS.contains(&name.as_str()) {
                return Err(format!("\"{name}\" is the name of a built-in style"));
            }
            let (style, options) = style_of(s, targets(s, p)?[0]);
            library::add(&mut s.v5.compositor.user_styles, vec![UserStyle { name: name.clone(), style, options }]);
            Ok(json!({"ok": true, "name": name}))
        }
        "renameStyle" | "deleteStyle" => {
            let name = name.ok_or("Missing `name`")?;
            if !known(s, &name) {
                return Err(format!("There is no saved style \"{name}\""));
            }
            if what == "deleteStyle" {
                Arc::make_mut(&mut s.v5.compositor.user_styles).retain(|u| u.name != name);
                return Ok(json!({"ok": true, "deleted": name}));
            }
            let to = p.required_str("to")?.trim().to_string();
            if to.is_empty() || PRESETS.contains(&to.as_str()) || (to != name && known(s, &to)) {
                return Err(format!("The name \"{to}\" is not free"));
            }
            let list = Arc::make_mut(&mut s.v5.compositor.user_styles);
            list.iter_mut().filter(|u| u.name == name).for_each(|u| u.name = to.clone());
            Ok(json!({"ok": true, "name": to}))
        }
        "exportStyles" => {
            let list: Vec<UserStyle> = s.v5.compositor.user_styles.iter().filter(|u| name.as_ref().is_none_or(|n| *n == u.name)).cloned().collect();
            if list.is_empty() {
                return Err("There are no saved styles to export".into());
            }
            let path = p.str("path")?.map_or_else(|| s.io.default_output("styles.asl"), Into::into);
            let is_json = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"));
            let bytes = if is_json {
                serde_json::to_vec_pretty(&json!({"version": 1, "styles": list})).map_err(|e| e.to_string())?
            } else {
                library::write_asl(&list)
            };
            let path = s.io.write(path, &bytes)?;
            Ok(json!({"ok": true, "path": path, "count": list.len()}))
        }
        _ => {
            let bytes = s.io.read(p.required_str("path")?)?;
            let new: Vec<UserStyle> = if bytes.trim_ascii_start().starts_with(b"{") {
                let v: Value = serde_json::from_slice(&bytes).map_err(|e| format!("The style file is not valid: {e}"))?;
                serde_json::from_value(v["styles"].clone()).map_err(|e| format!("The style file is not valid: {e}"))?
            } else {
                library::read_asl(&bytes)?
            };
            let names: Vec<String> = new.iter().map(|u| u.name.clone()).collect();
            library::add(&mut s.v5.compositor.user_styles, new);
            Ok(json!({"ok": true, "imported": names, "count": s.v5.compositor.user_styles.len()}))
        }
    }
}

/// Turns an existing effect on or off. The result is false if the layer has no such effect.
fn toggle(st: &mut LayerStyle, what: &str) -> bool {
    let flag = match what {
        "dropShadow" => st.drop_shadows.first_mut().map(|x| &mut x.enabled),
        "innerShadow" => st.inner_shadows.first_mut().map(|x| &mut x.enabled),
        "outerGlow" => st.outer_glow.as_mut().map(|x| &mut x.enabled),
        "innerGlow" => st.inner_glow.as_mut().map(|x| &mut x.enabled),
        "bevelEmboss" => st.bevel.as_mut().map(|x| &mut x.enabled),
        "satin" => st.satin.as_mut().map(|x| &mut x.enabled),
        "stroke" => st.strokes.first_mut().map(|x| &mut x.enabled),
        "colorOverlay" => st.overlays.iter_mut().find(|x| matches!(x.fill, EffectFill::Color(_))).map(|x| &mut x.enabled),
        "gradientOverlay" => st.overlays.iter_mut().find(|x| matches!(x.fill, EffectFill::Gradient(_))).map(|x| &mut x.enabled),
        "patternOverlay" => st.overlays.iter_mut().find(|x| matches!(x.fill, EffectFill::Pattern(_))).map(|x| &mut x.enabled),
        _ => None,
    };
    match flag {
        Some(f) => {
            *f = !*f;
            true
        }
        None => false,
    }
}
