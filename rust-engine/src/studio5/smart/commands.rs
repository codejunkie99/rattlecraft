//! The commands of smart objects: catalog, parameters and dispatch.

use serde_json::{Value, json};

use super::filters::{self, SmartFilter};
use super::geom::{Placement, Quad, WarpMesh, check_quad, placement};
use super::nested::{Context, file_name, layer_name};
use super::render::Plan;
use super::resample::{SAMPLING_NAMES, Sampling};
use super::source::{LinkStatus, SourceData};
use super::stack::{self, StackMode};
use super::{State, contents, filter_commands, sync};
use crate::rt_core::doc::LayerKind;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::params::{ParamSpec, Params, Unit};

pub const OVERRIDES: &[&str] = &[
    "layer.smartObjects.convertToSmartObject",
    "layer.smartObjects.rasterize",
    "layer.smartObjects.addFilter",
    "layer.smartObjects.toggleFilter",
    "layer.smartObjects.removeFilter",
    "layer.smartObjects.resetTransform",
];

const fn cmd(id: &'static str, label: &'static str, menu: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    cmd("file.placeEmbedded", "Place Embedded…", "File", "Add a file as a smart object with the file inside the document"),
    cmd("file.placeLinked", "Place Linked…", "File", "Add a file as a smart object that stays linked to the file"),
    cmd("layer.smartObjects.newViaCopy", "New Smart Object via Copy", "Layer", "Copy a smart object with its own content"),
    cmd("layer.smartObjects.editContents", "Edit Contents", "Layer", "Open the content of a smart object as the document"),
    cmd("layer.smartObjects.commitContents", "Save Contents and Return", "Layer", "Write the content back and update all its layers"),
    cmd("layer.smartObjects.cancelContents", "Discard Contents and Return", "Layer", "Return to the document without the changes"),
    cmd("layer.smartObjects.exportContents", "Export Contents…", "Layer", "Write the content of a smart object to a file"),
    cmd("layer.smartObjects.replaceContents", "Replace Contents…", "Layer", "Show another file in all layers with the same content"),
    cmd("layer.smartObjects.relinkToFile", "Relink to File…", "Layer", "Link a smart object to another file"),
    cmd("layer.smartObjects.embedLinked", "Embed Linked", "Layer", "Put the linked file into the document"),
    cmd("layer.smartObjects.embedAllLinked", "Embed All Linked", "Layer", "Put all linked files into the document"),
    cmd("layer.smartObjects.updateModified", "Update Modified Content", "Layer", "Read the linked file again when it changed"),
    cmd("layer.smartObjects.updateAllModified", "Update All Modified Content", "Layer", "Read all linked files that changed"),
    cmd("layer.smartObjects.convertToLinked", "Convert to Linked…", "Layer", "Write the content to a file and link to it"),
    cmd("layer.smartObjects.convertToLayers", "Convert to Layers", "Layer", "Replace the smart object by the layers of its content"),
    cmd("layer.smartObjects.setTransform", "Transform Smart Object…", "Layer", "Set scale, rotation, skew, corner points or warp mesh"),
    cmd("layer.smartObjects.stackMode", "Stack Mode…", "Layer", "Combine the layers of the content with a statistic"),
    cmd("layer.smartObjects.info", "Smart Object Properties", "Layer", "Show source, link status, transform and filters"),
    cmd("layer.smartFilters.edit", "Edit Smart Filter…", "Layer", "Change the values and the blending of a smart filter"),
    cmd("layer.smartFilters.move", "Move Smart Filter…", "Layer", "Change the order of the smart filters"),
    cmd("layer.smartFilters.blending", "Smart Filter Blending Options…", "Layer", "Change blend mode and opacity of a smart filter"),
    cmd("layer.smartFilters.toggleAll", "Enable or Disable Smart Filters", "Layer", "Switch all smart filters on or off"),
    cmd("layer.smartFilters.clear", "Clear Smart Filters", "Layer", "Remove all smart filters and the filter mask"),
    cmd("layer.smartFilters.addMask", "Add Filter Mask", "Layer", "Add a mask from the selection"),
    cmd("layer.smartFilters.toggleMask", "Enable or Disable Filter Mask", "Layer", "Switch the filter mask on or off"),
    cmd("layer.smartFilters.editMask", "Edit Filter Mask…", "Layer", "Fill, invert or paint the filter mask"),
    cmd("layer.smartFilters.deleteMask", "Delete Filter Mask", "Layer", "Remove the filter mask"),
    cmd("layer.smartFilters.copyTo", "Copy Smart Filters to Layer…", "Layer", "Copy the smart filters to another layer"),
    cmd("layer.smartFilters.available", "List Smart Filters", "Layer", "List all filters that a smart object can use"),
];

/// File types that the engine opens. The dialog shows them.
const FILES: &[&str] =
    &["psd", "psb", "rcraft", "png", "jpg", "jpeg", "tif", "tiff", "webp", "bmp", "gif", "tga", "svg", "ora", "exr", "hdr", "pdf"];

const INDEX: ParamSpec = ParamSpec::int("index", "Filter", Unit::None, 0, filters::MAX_FILTERS as i32 - 1, 0);
const OPACITY: ParamSpec = ParamSpec::float("opacity", "Opacity", Unit::Percent, 0.0, 100.0, 100.0);
const BLEND: ParamSpec = ParamSpec::text("blend", "Blend Mode", "normal");

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "file.placeEmbedded" | "file.placeLinked" => {
            const P: &[ParamSpec] = &[ParamSpec::file("path", "File", FILES, false), ParamSpec::choice("fit", "Fit", contents::FITS, 0)];
            P
        }
        "layer.smartObjects.exportContents" => {
            const P: &[ParamSpec] = &[ParamSpec::file("path", "Output file", &[], true)];
            P
        }
        "layer.smartObjects.convertToLinked" => {
            const P: &[ParamSpec] = &[ParamSpec::file("path", "Output file", &["rcraft"], true)];
            P
        }
        "layer.smartObjects.replaceContents" | "layer.smartObjects.relinkToFile" => {
            const P: &[ParamSpec] = &[ParamSpec::file("path", "File", FILES, false)];
            P
        }
        "layer.smartObjects.setTransform" => {
            const P: &[ParamSpec] = &[
                ParamSpec::float("scaleX", "Width", Unit::Percent, -10_000.0, 10_000.0, 100.0),
                ParamSpec::float("scaleY", "Height", Unit::Percent, -10_000.0, 10_000.0, 100.0),
                ParamSpec::float("rotate", "Rotation", Unit::Degrees, -360.0, 360.0, 0.0),
                ParamSpec::float("skew", "Skew", Unit::Degrees, -85.0, 85.0, 0.0),
                ParamSpec::choice("sampling", "Interpolation", SAMPLING_NAMES, 2),
            ];
            P
        }
        "layer.smartObjects.stackMode" => {
            const P: &[ParamSpec] = &[ParamSpec::choice("mode", "Mode", stack::NAMES, 0)];
            P
        }
        "layer.smartFilters.blending" => {
            const P: &[ParamSpec] = &[INDEX, BLEND, OPACITY];
            P
        }
        "layer.smartFilters.move" => {
            const P: &[ParamSpec] = &[
                ParamSpec::int("from", "From", Unit::None, 0, filters::MAX_FILTERS as i32 - 1, 0),
                ParamSpec::int("to", "To", Unit::None, 0, filters::MAX_FILTERS as i32 - 1, 0),
            ];
            P
        }
        "layer.smartFilters.editMask" => {
            const P: &[ParamSpec] = &[
                ParamSpec::choice("operation", "Operation", filter_commands::MASK_OPERATIONS, 0),
                ParamSpec::int("value", "Value", Unit::None, 0, 255, 0),
            ];
            P
        }
        _ => &[],
    }
}

/// The layer of a command: the id in `layer`, or the active layer.
pub fn target(session: &StudioSession, p: &Params) -> Result<u32, String> {
    let layers = &session.doc.layers;
    if p.has("layer") {
        let id = p.u32("layer", 0, 0..=u32::MAX)?;
        return layers.iter().find(|l| l.id == id).map(|l| l.id).ok_or_else(|| format!("The document has no layer {id}"));
    }
    layers.get(session.active_layer_idx()).map(|l| l.id).ok_or_else(|| "The document has no layer".into())
}

/// A smart object layer that the user can change.
pub fn smart_target(session: &mut StudioSession, p: &Params) -> Result<u32, String> {
    let id = target(session, p)?;
    let l = session.doc.layers.iter().find(|l| l.id == id).ok_or("The document has no such layer")?;
    if l.kind != LayerKind::SmartObject {
        return Err(format!("The layer \"{}\" is not a smart object. Convert it first.", layer_name(l)));
    }
    if l.flags.locked_all {
        return Err(format!("The layer \"{}\" is locked", layer_name(l)));
    }
    sync(session);
    session.v5.smart.object(id)?;
    Ok(id)
}

/// Changes the state, draws one object and adds one undo step. Nothing changes on an error.
pub fn change(
    session: &mut StudioSession,
    label: &str,
    layer: u32,
    strict: Option<usize>,
    f: impl FnOnce(&mut State) -> Result<(), String>,
) -> Result<Vec<String>, String> {
    let mut state = session.v5.smart.clone();
    f(&mut state)?;
    let plan = Plan::new(session, state, &[layer], strict.map(|i| (layer, i)))?;
    session.push_history(label);
    Ok(plan.apply(session))
}

pub fn dispatch(s: &mut StudioSession, id: &str, value: &Value) -> Result<Value, String> {
    let p = Params(value);
    if let Some(name) = id.strip_prefix("layer.smartFilters.") {
        return filter_commands::dispatch(s, name, &p);
    }
    match id {
        "file.placeEmbedded" | "file.placeLinked" => {
            let fit = p.str_or("fit", "auto")?;
            let fit = contents::FITS.iter().find(|f| f.eq_ignore_ascii_case(fit));
            let fit = fit.ok_or_else(|| format!("`fit` must be one of: {}", contents::FITS.join(", ")))?;
            let layer = contents::place(s, p.required_str("path")?, id == "file.placeLinked", fit)?;
            info(s, layer)
        }
        "layer.smartObjects.convertToSmartObject" => {
            let layers = match p.array("layers")? {
                Some(a) => {
                    let ids: Option<Vec<u32>> = a.iter().map(|v| v.as_u64().and_then(|v| u32::try_from(v).ok())).collect();
                    ids.ok_or("`layers` must be a list of layer ids")?
                }
                None => vec![target(s, &p)?],
            };
            let layer = contents::convert(s, &layers)?;
            info(s, layer)
        }
        "layer.smartObjects.rasterize" => {
            let layer = smart_target(s, &p)?;
            contents::rasterize(s, layer)?;
            let l = s.doc.layers.iter().find(|l| l.id == layer);
            let (w, h) = l.map_or((0, 0), |l| (l.pixels.w, l.pixels.h));
            Ok(json!({"ok": true, "layer": layer, "width": w, "height": h}))
        }
        "layer.smartObjects.addFilter" => filter_commands::add(s, &p),
        "layer.smartObjects.toggleFilter" => filter_commands::toggle(s, &p),
        "layer.smartObjects.removeFilter" => filter_commands::remove(s, &p),
        "layer.smartObjects.resetTransform" => {
            let layer = smart_target(s, &p)?;
            change(s, "Reset Transform", layer, None, |st| {
                let (w, h) = st.source_of(layer).map_or((1, 1), |x| (x.w, x.h));
                let o = st.object_mut(layer)?;
                o.quad = contents::reset_quad(o, w, h);
                o.mesh = None;
                Ok(())
            })?;
            info(s, layer)
        }
        "layer.smartObjects.setTransform" => set_transform(s, &p),
        "layer.smartObjects.stackMode" => {
            let layer = smart_target(s, &p)?;
            let mode = StackMode::from_name(p.str_or("mode", "none")?)?;
            change(s, "Stack Mode", layer, None, |st| {
                st.object_mut(layer)?.stack_mode = mode;
                Ok(())
            })?;
            info(s, layer)
        }
        "layer.smartObjects.newViaCopy" => {
            let layer = smart_target(s, &p)?;
            let new = contents::new_via_copy(s, layer)?;
            info(s, new)
        }
        "layer.smartObjects.editContents" => {
            let layer = smart_target(s, &p)?;
            contents::begin_edit(s, layer)?;
            Ok(json!({"ok": true, "document": s.title, "width": s.doc.w, "height": s.doc.h, "layers": s.doc.layers.len()}))
        }
        "layer.smartObjects.commitContents" | "layer.smartObjects.cancelContents" => {
            let commit = id.ends_with("commitContents");
            let layers = contents::finish_edit(s, commit)?;
            Ok(json!({"ok": true, "document": s.title, "saved": commit, "updatedLayers": layers}))
        }
        "layer.smartObjects.exportContents" => export(s, &p),
        "layer.smartObjects.replaceContents" => {
            let path = p.required_str("path")?;
            let layer = smart_target(s, &p)?;
            let layers = contents::replace(s, layer, path)?;
            with_layers(s, layer, layers)
        }
        "layer.smartObjects.relinkToFile" => {
            let path = p.required_str("path")?;
            let layer = smart_target(s, &p)?;
            let layers = contents::relink(s, layer, path)?;
            with_layers(s, layer, layers)
        }
        "layer.smartObjects.embedLinked" | "layer.smartObjects.embedAllLinked" => {
            let sources = link_sources(s, &p, id.ends_with("AllLinked"))?;
            let layers = contents::embed(s, &sources, p.bool("usePreview", false)?)?;
            Ok(json!({"ok": true, "sources": sources.len(), "updatedLayers": layers}))
        }
        "layer.smartObjects.updateModified" | "layer.smartObjects.updateAllModified" => {
            let sources = link_sources(s, &p, id.ends_with("AllModified"))?;
            let (layers, missing) = contents::update_modified(s, &sources)?;
            Ok(json!({"ok": true, "checked": sources.len(), "updatedLayers": layers, "missing": missing}))
        }
        "layer.smartObjects.convertToLinked" => {
            let layer = smart_target(s, &p)?;
            let name = s.v5.smart.source_of(layer).map_or(String::new(), |x| x.name.clone());
            let path = s.output_path(p.0, &name);
            let path = path.to_str().ok_or("The path must be valid Unicode text")?.to_string();
            let (path, layers) = contents::convert_to_linked(s, layer, &path)?;
            Ok(json!({"ok": true, "path": path, "layers": layers}))
        }
        "layer.smartObjects.convertToLayers" => {
            let layer = smart_target(s, &p)?;
            let (layers, notes) = contents::convert_to_layers(s, layer)?;
            Ok(json!({"ok": true, "layers": layers, "notes": notes}))
        }
        "layer.smartObjects.info" => {
            sync(s);
            if p.bool("all", false)? {
                let ids: Vec<u32> = s.doc.layers.iter().map(|l| l.id).filter(|id| s.v5.smart.objects.contains_key(id)).collect();
                let list = ids.into_iter().map(|id| info(s, id)).collect::<Result<Vec<_>, _>>()?;
                return Ok(json!({"ok": true, "smartObjects": list}));
            }
            let layer = target(s, &p)?;
            let source = s.v5.smart.object(layer)?.source.clone();
            contents::check_links(s, &[source]);
            info(s, layer)
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}

fn with_layers(s: &StudioSession, layer: u32, layers: Vec<u32>) -> Result<Value, String> {
    let mut v = info(s, layer)?;
    v["updatedLayers"] = json!(layers);
    Ok(v)
}

fn link_sources(s: &mut StudioSession, p: &Params, all: bool) -> Result<Vec<String>, String> {
    if all {
        sync(s);
        return Ok(s.v5.smart.sources.values().filter(|x| x.link().is_some()).map(|x| x.id.clone()).collect());
    }
    let layer = smart_target(s, p)?;
    let source = s.v5.smart.source_of(layer).ok_or("The content of this smart object is missing")?;
    if source.link().is_none() {
        return Err("The smart object has embedded content, not a linked file".into());
    }
    Ok(vec![source.id.clone()])
}

fn export(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let layer = smart_target(s, p)?;
    let source = s.v5.smart.source_of(layer).ok_or("The content of this smart object is missing")?.clone();
    let stem = source.name.rsplit_once('.').map_or(source.name.as_str(), |n| n.0).to_string();
    let path = s.output_path(p.0, &file_name(&stem, &source.ext));
    let wanted = path.extension().and_then(|e| e.to_str()).unwrap_or(&source.ext).to_ascii_lowercase();
    let same = wanted == source.ext || (wanted == "jpeg" && source.ext == "jpg") || (wanted == "tiff" && source.ext == "tif");
    s.io.resolve_write(&path)?;
    let bytes = if same {
        source.file_bytes(&s.io, s.path.as_deref())?.to_vec()
    } else {
        // Another file type: encode the content again.
        let doc = source.open(&Context::of(s), s.path.as_deref())?;
        super::source::encode(&doc, &wanted, p.u32("quality", 95, 1..=100)? as u8)?
    };
    let written = s.io.write(&path, &bytes)?;
    Ok(json!({"ok": true, "path": written.display().to_string(), "bytes": bytes.len(), "type": wanted, "originalBytes": same}))
}

pub fn read_quad(v: &Value) -> Result<Quad, String> {
    let bad = "`quad` must be a list of four points [x, y]: top left, top right, bottom right, bottom left";
    let points = v.as_array().filter(|a| a.len() == 4).ok_or(bad)?;
    let mut q = [[0.0; 2]; 4];
    for (o, p) in q.iter_mut().zip(points) {
        let xy = p.as_array().filter(|a| a.len() == 2).ok_or(bad)?;
        *o = [xy[0].as_f64().ok_or(bad)?, xy[1].as_f64().ok_or(bad)?];
    }
    check_quad(&q)?;
    Ok(q)
}

pub fn read_mesh(v: &Value) -> Result<WarpMesh, String> {
    let bad = "`mesh` must have `columns`, `rows` and `points` with [x, y] in source pixels";
    let count = |k: &str| v.get(k).and_then(Value::as_u64).filter(|n| (1..=64).contains(n)).map(|n| n as usize).ok_or(bad);
    let list = v.get("points").and_then(Value::as_array).filter(|a| a.len() <= 193 * 193).ok_or(bad)?;
    let points = list.iter().map(|p| Some([p.get(0)?.as_f64()?, p.get(1)?.as_f64()?])).collect::<Option<Vec<_>>>().ok_or(bad)?;
    let stops = |k: &str, n: usize| match v.get(k).and_then(Value::as_array) {
        Some(a) => a.iter().map(Value::as_f64).collect::<Option<Vec<_>>>().ok_or(bad),
        None => Ok(super::geom::even_stops(n)),
    };
    let (xs, ys) = (stops("xStops", count("columns")?)?, stops("yStops", count("rows")?)?);
    if xs.len() != count("columns")? + 1 || ys.len() != count("rows")? + 1 {
        return Err(bad.into());
    }
    WarpMesh::new(xs, ys, points)
}

fn set_transform(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let layer = smart_target(s, p)?;
    if s.doc.layers.iter().any(|l| l.id == layer && l.flags.locked_position) {
        return Err("The position of this layer is locked".into());
    }
    let sampling = p.str("sampling")?;
    let sampling = match sampling {
        Some(n) => Some(Sampling::from_name(n).ok_or_else(|| format!("`sampling` must be one of: {}", SAMPLING_NAMES.join(", ")))?),
        None => None,
    };
    let (w, h) = s.v5.smart.source_of(layer).map_or((1, 1), |x| (x.w, x.h));
    let o = s.v5.smart.object(layer)?;
    let quad = if let Some(q) = p.get("quad") {
        read_quad(q)?
    } else {
        // Each value that is missing stays as it is.
        let now = placement(&o.quad, w as f64, h as f64);
        let keys = ["scaleX", "scaleY", "rotate", "skew", "x", "y"];
        if !keys.iter().any(|k| p.has(k)) {
            o.quad
        } else {
            let scale = |key: &str, v: f64| -> Result<f64, String> {
                let pct = match p.get(key) {
                    Some(_) => p.f32(key, 100.0, -10_000.0..=10_000.0)? as f64 / 100.0,
                    None => v,
                };
                if pct.abs() < 1.0e-4 { Err(format!("`{key}` must not be 0")) } else { Ok(pct) }
            };
            let to = Placement {
                center: [p.f32("x", now.center[0] as f32, -1.0e6..=1.0e6)? as f64, p.f32("y", now.center[1] as f32, -1.0e6..=1.0e6)? as f64],
                scale_x: scale("scaleX", now.scale_x)?,
                scale_y: scale("scaleY", now.scale_y)?,
                rotation_deg: if p.has("rotate") { p.f32("rotate", 0.0, -360.0..=360.0)? as f64 } else { now.rotation_deg },
                skew_deg: if p.has("skew") { p.f32("skew", 0.0, -85.0..=85.0)? as f64 } else { now.skew_deg },
                perspective: false,
            };
            let to = Placement {
                center: [
                    if p.has("x") { to.center[0] } else { now.center[0] },
                    if p.has("y") { to.center[1] } else { now.center[1] },
                ],
                ..to
            };
            let q = contents::placed_quad(w, h, &to);
            check_quad(&q)?;
            q
        }
    };
    let mesh = match p.0.get("mesh") {
        None => o.mesh.clone(),
        Some(Value::Null) => None,
        Some(v) => Some(read_mesh(v)?),
    };
    change(s, "Transform Smart Object", layer, None, |st| {
        let o = st.object_mut(layer)?;
        o.quad = quad;
        o.mesh = mesh;
        o.sampling = sampling.unwrap_or(o.sampling);
        Ok(())
    })?;
    info(s, layer)
}

pub fn filter_json(f: &SmartFilter) -> Value {
    json!({
        "id": f.id,
        "label": f.label,
        "values": f.values,
        "enabled": f.enabled,
        "blend": crate::studio5::blend::name(f.blend),
        "opacity": f.opacity,
        "known": f.is_known(),
    })
}

/// A complete description of one smart object for the UI, the CLI and the MCP server.
pub fn info(s: &StudioSession, layer: u32) -> Result<Value, String> {
    let state = &s.v5.smart;
    let o = state.object(layer)?;
    let source = state.sources.get(&o.source).ok_or("The content of this smart object is missing")?;
    let l = s.doc.layers.iter().find(|l| l.id == layer).ok_or("The document has no such layer")?;
    let p = placement(&o.quad, source.w.max(1) as f64, source.h.max(1) as f64);
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    Ok(json!({
        "ok": true,
        "layer": layer,
        "name": layer_name(l),
        "x": l.offset_x,
        "y": l.offset_y,
        "width": l.pixels.w,
        "height": l.pixels.h,
        "source": {
            "id": source.id,
            "name": source.name,
            "type": source.ext,
            "width": source.w,
            "height": source.h,
            "linked": source.link().map(|k| json!({
                "path": k.path,
                "status": k.status.name(),
                "missing": k.status == LinkStatus::Missing,
            })),
            "bytes": match &source.data {
                SourceData::File(b) => Some(b.len()),
                _ => None,
            },
            "sharedWith": state.layers_of(&o.source).into_iter().filter(|x| *x != layer).collect::<Vec<_>>(),
        },
        "transform": {
            "quad": o.quad,
            "centerX": round(p.center[0]),
            "centerY": round(p.center[1]),
            "scaleX": round(p.scale_x * 100.0),
            "scaleY": round(p.scale_y * 100.0),
            "rotate": round(p.rotation_deg),
            "skew": round(p.skew_deg),
            "perspective": p.perspective,
            "warp": o.mesh.is_some(),
            "sampling": o.sampling.name(),
        },
        "stackMode": o.stack_mode.map_or("none", StackMode::name),
        "filtersEnabled": o.filters.enabled,
        "filters": o.filters.filters.iter().map(filter_json).collect::<Vec<_>>(),
        "filterMask": o.filters.mask.as_ref().map(|m| json!({"enabled": m.enabled, "linked": m.linked, "width": m.mask.w, "height": m.mask.h})),
        "warnings": o.warnings,
    }))
}
