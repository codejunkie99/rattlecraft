//! The commands of smart filters and of the filter mask.

use std::sync::Arc;

use serde_json::{Value, json};

use super::commands::{change, info, smart_target, target};
use super::filters::{FilterMask, FilterStack, LENS_DATA, MAX_FILTERS, SmartFilter, available, params_of};
use super::geom::PixelRect;
use super::legacy::DEFAULT_PARAM;
use super::render::doc_rect;
use super::{State, contents, nested, sync};
use crate::rt_core::color::BlendMode;
use crate::rt_core::doc::LayerKind;
use crate::rt_core::raster::Mask8;
use crate::session::StudioSession;
use crate::studio5::params::Params;

pub const MASK_OPERATIONS: &[&str] = &["fill", "invert", "selection", "paint"];

/// Keys of the add command that are not values of the filter.
const OWN_KEYS: &[&str] = &["filter", "values", "blend", "opacity", "enabled", "index", "seed", "layer"];

fn blend_of(p: &Params, default: BlendMode) -> Result<BlendMode, String> {
    match p.str("blend")? {
        None => Ok(default),
        Some(n) => match crate::studio5::blend::from_name(n) {
            Some(BlendMode::PassThrough) | None => Err(format!("`blend` has the unknown blend mode \"{n}\"")),
            Some(m) => Ok(m),
        },
    }
}

fn index_of(p: &Params, key: &str, stack: &FilterStack) -> Result<usize, String> {
    let i = p.u32(key, 0, 0..=u32::MAX)? as usize;
    if i < stack.filters.len() {
        Ok(i)
    } else {
        Err(format!("`{key}` is {i}, but the smart object has {} filters", stack.filters.len()))
    }
}

fn read_filter(s: &StudioSession, p: &Params) -> Result<SmartFilter, String> {
    let id = p.str_or("filter", "gaussianBlur")?;
    let values = match p.get("values") {
        Some(v) if v.is_object() => v.clone(),
        Some(_) => return Err("`values` must be an object".into()),
        // Old callers give `param`, and a caller can also give the values next to `filter`.
        None => match p.0.as_object() {
            Some(o) => o.iter().filter(|(k, _)| !OWN_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect(),
            None => json!({}),
        },
    };
    let mut f = SmartFilter::new(id, values);
    if !f.is_known() {
        return Err(format!("There is no smart filter with the id `{id}`. Use layer.smartFilters.available for a list."));
    }
    if super::legacy::find(id).is_some() && f.values.get("param").is_none() {
        f.values["param"] = json!(DEFAULT_PARAM);
    }
    f.blend = blend_of(p, BlendMode::Normal)?;
    f.opacity = p.f32("opacity", 100.0, 0.0..=100.0)?;
    f.enabled = p.bool("enabled", true)?;
    f.seed = p.u32("seed", 1, 0..=u32::MAX)?;
    f.foreground = s.foreground;
    f.background = s.background;
    if let Some(v) = f.values.as_object_mut() {
        // A smart filter runs again and again, so it must not write a file.
        WRITES.iter().for_each(|k| drop(v.remove(*k)));
    }
    keep_lens_profile(s, &mut f)?;
    Ok(f)
}

/// Options of filter commands that store something. They have no effect in a smart filter.
const WRITES: [&str; 2] = ["saveMesh", "saveAs"];

/// Copies the lens profile into the filter, because another session does not have it.
fn keep_lens_profile(s: &StudioSession, f: &mut SmartFilter) -> Result<(), String> {
    let key = match f.id.as_str() {
        "filter.cameraRaw" => "lensProfile",
        "filter.lensCorrection" => "profile",
        _ => return Ok(()),
    };
    let name = f.values.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    if name.is_empty() {
        if let Some(v) = f.values.as_object_mut() {
            v.remove(LENS_DATA);
        }
        return Ok(());
    }
    match s.v5.photo.lens_profiles.iter().find(|p| p.name == name) {
        Some(p) => f.values[LENS_DATA] = json!(p),
        None if f.values[LENS_DATA]["name"] == name.as_str() => {}
        None => return Err(format!("Unknown lens profile `{name}`")),
    }
    Ok(())
}

fn selection_mask(s: &StudioSession, state: &State, layer: u32) -> Result<Option<FilterMask>, String> {
    if !s.doc.has_selection {
        return Ok(None);
    }
    let quad = state.object(layer)?.quad;
    Ok(Some(FilterMask { outside: 0, ..FilterMask::new(s.doc.selection.clone_mask(), 0, 0, quad) }))
}

/// Adds a filter to the active layer. A layer that is not a smart object becomes one first.
/// The command makes one undo step.
pub fn add(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let f = read_filter(s, p)?;
    let id = target(s, p)?;
    let is_smart = s.doc.layers.iter().any(|l| l.id == id && l.kind == LayerKind::SmartObject);
    if is_smart {
        let layer = smart_target(s, p)?;
        let index = insert(s, p, layer, f)?;
        return added(s, layer, index);
    }
    // Work on a copy, so that a filter that fails does not leave a converted layer.
    let mut copy = nested::copy_document(s);
    let layer = contents::convert(&mut copy, &[id])?;
    let label = format!("Smart Filter: {}", f.label);
    let index = insert(&mut copy, p, layer, f)?;
    s.push_history(label);
    copy.v5.smart.edit = s.v5.smart.edit.take();
    s.doc = copy.doc;
    s.v5.smart = copy.v5.smart;
    s.v5.deep = copy.v5.deep;
    s.hdr_buffers = copy.hdr_buffers;
    s.dirty = true;
    added(s, layer, index)
}

fn added(s: &StudioSession, layer: u32, index: usize) -> Result<Value, String> {
    let mut v = info(s, layer)?;
    v["index"] = json!(index);
    Ok(v)
}

fn insert(s: &mut StudioSession, p: &Params, layer: u32, mut f: SmartFilter) -> Result<usize, String> {
    let o = s.v5.smart.object(layer)?;
    f.attach(&o.quad);
    let stack = &o.filters;
    let n = stack.filters.len();
    if n >= MAX_FILTERS {
        return Err(format!("A smart object can have up to {MAX_FILTERS} filters"));
    }
    let index = p.u32("index", n as u32, 0..=n as u32)? as usize;
    // The first filter takes the selection as its mask.
    let mask = if n == 0 && stack.mask.is_none() { selection_mask(s, &s.v5.smart, layer)? } else { None };
    let label = format!("Smart Filter: {}", f.label);
    change(s, &label, layer, Some(index), |st| {
        let stack = &mut st.object_mut(layer)?.filters;
        stack.filters.insert(index, f);
        if mask.is_some() {
            stack.mask = mask;
        }
        Ok(())
    })?;
    Ok(index)
}

pub fn toggle(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let layer = smart_target(s, p)?;
    let i = index_of(p, "index", &s.v5.smart.object(layer)?.filters)?;
    let now = s.v5.smart.object(layer)?.filters.filters[i].enabled;
    let on = p.bool("enabled", !now)?;
    change(s, "Toggle Smart Filter", layer, on.then_some(i), |st| {
        st.object_mut(layer)?.filters.filters[i].enabled = on;
        Ok(())
    })?;
    info(s, layer)
}

pub fn remove(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let layer = smart_target(s, p)?;
    let i = index_of(p, "index", &s.v5.smart.object(layer)?.filters)?;
    change(s, "Delete Smart Filter", layer, None, |st| {
        st.object_mut(layer)?.filters.filters.remove(i);
        Ok(())
    })?;
    info(s, layer)
}

pub fn dispatch(s: &mut StudioSession, name: &str, p: &Params) -> Result<Value, String> {
    if name == "available" {
        return Ok(json!({"ok": true, "count": available().len(), "filters": available()}));
    }
    let layer = smart_target(s, p)?;
    let stack = s.v5.smart.object(layer)?.filters.clone();
    match name {
        "edit" | "blending" => {
            let i = index_of(p, "index", &stack)?;
            let mut f = stack.filters[i].clone();
            if let Some(v) = p.get("values") {
                let new = v.as_object().ok_or("`values` must be an object")?;
                // Values that are missing stay as they are.
                for (k, v) in new {
                    f.values[k.as_str()] = v.clone();
                }
            }
            keep_lens_profile(s, &mut f)?;
            f.blend = blend_of(p, f.blend)?;
            f.opacity = p.f32("opacity", f.opacity, 0.0..=100.0)?;
            f.enabled = p.bool("enabled", f.enabled)?;
            f.seed = p.u32("seed", f.seed, 0..=u32::MAX)?;
            let strict = (f.enabled && stack.enabled && f.is_known()).then_some(i);
            change(s, if name == "edit" { "Edit Smart Filter" } else { "Blending Options" }, layer, strict, |st| {
                st.object_mut(layer)?.filters.filters[i] = f;
                Ok(())
            })?;
        }
        "move" => {
            let (from, to) = (index_of(p, "from", &stack)?, index_of(p, "to", &stack)?);
            change(s, "Move Smart Filter", layer, None, |st| {
                let list = &mut st.object_mut(layer)?.filters.filters;
                let f = list.remove(from);
                list.insert(to, f);
                Ok(())
            })?;
        }
        "toggleAll" => {
            let on = p.bool("enabled", !stack.enabled)?;
            change(s, if on { "Enable Smart Filters" } else { "Disable Smart Filters" }, layer, None, |st| {
                st.object_mut(layer)?.filters.enabled = on;
                Ok(())
            })?;
        }
        "clear" => {
            change(s, "Clear Smart Filters", layer, None, |st| {
                st.object_mut(layer)?.filters = FilterStack::default();
                Ok(())
            })?;
        }
        "addMask" => {
            if stack.mask.is_some() {
                return Err("The smart object already has a filter mask".into());
            }
            let value = p.u32("value", 255, 0..=255)? as u8;
            let mask = match selection_mask(s, &s.v5.smart, layer)? {
                Some(m) => m,
                None => {
                    let quad = s.v5.smart.object(layer)?.quad;
                    FilterMask { outside: value, ..FilterMask::new(Mask8::new(s.doc.w, s.doc.h, value), 0, 0, quad) }
                }
            };
            change(s, "Add Filter Mask", layer, None, |st| {
                st.object_mut(layer)?.filters.mask = Some(mask);
                Ok(())
            })?;
        }
        "toggleMask" => {
            let now = stack.mask.as_ref().ok_or("The smart object has no filter mask")?;
            let (on, linked) = (p.bool("enabled", if p.has("linked") { now.enabled } else { !now.enabled })?, p.bool("linked", now.linked)?);
            // A new link starts at the present place of the object.
            let present = in_document(s, layer)?;
            change(s, "Toggle Filter Mask", layer, None, |st| {
                let o = st.object_mut(layer)?;
                if let Some(m) = &mut o.filters.mask {
                    if m.linked != linked {
                        *m = FilterMask { outside: m.outside, linked, ..FilterMask::new(present, 0, 0, o.quad) };
                    }
                    m.enabled = on;
                }
                Ok(())
            })?;
        }
        "deleteMask" => {
            if stack.mask.is_none() {
                return Err("The smart object has no filter mask".into());
            }
            change(s, "Delete Filter Mask", layer, None, |st| {
                st.object_mut(layer)?.filters.mask = None;
                Ok(())
            })?;
        }
        "editMask" => {
            let (mask, outside) = edit_mask(s, p, layer)?;
            replace_mask(s, layer, mask, Some(outside), "Edit Filter Mask")?;
        }
        "copyTo" => {
            let to = p.u32("to", 0, 0..=u32::MAX)?;
            if !p.has("to") {
                return Err("Missing `to`: the id of the layer that gets the filters".into());
            }
            let goal = json!({"layer": to});
            let to = smart_target(s, &Params(&goal))?;
            if to == layer {
                return Err("`to` must be another layer".into());
            }
            let replace = p.bool("replace", false)?;
            change(s, "Copy Smart Filters", to, None, |st| {
                let target = &mut st.object_mut(to)?.filters;
                if replace {
                    target.filters.clear();
                    target.mask = stack.mask.clone();
                }
                target.filters.extend(stack.filters.iter().cloned());
                if target.filters.len() > MAX_FILTERS {
                    return Err(format!("A smart object can have up to {MAX_FILTERS} filters"));
                }
                Ok(())
            })?;
            return info(s, to);
        }
        _ => return Err(format!("Unknown command: layer.smartFilters.{name}")),
    }
    info(s, layer)
}

fn in_document(s: &StudioSession, layer: u32) -> Result<Mask8, String> {
    let o = s.v5.smart.object(layer)?;
    let m = o.filters.mask.as_ref().ok_or("The smart object has no filter mask")?;
    Ok(m.draw(doc_rect(s), &o.quad))
}

/// The filter mask with the size of the document, for a tool that paints on it. `None` when
/// the layer has no filter mask.
pub fn filter_mask_in_document(session: &StudioSession, layer: u32) -> Option<Mask8> {
    in_document(session, layer).ok()
}

/// Replaces the filter mask. `mask` has the size of the document. This adds one undo step.
pub fn set_filter_mask(session: &mut StudioSession, layer: u32, mask: Mask8) -> Result<Vec<String>, String> {
    sync(session);
    if (mask.w, mask.h) != (session.doc.w, session.doc.h) {
        return Err(format!("The mask must have {} x {} pixels", session.doc.w, session.doc.h));
    }
    replace_mask(session, layer, mask, None, "Edit Filter Mask")
}

fn replace_mask(s: &mut StudioSession, layer: u32, mask: Mask8, outside: Option<u8>, label: &str) -> Result<Vec<String>, String> {
    change(s, label, layer, None, |st| {
        let o = st.object_mut(layer)?;
        let (linked, enabled, old) = o.filters.mask.as_ref().map_or((true, true, 255), |m| (m.linked, m.enabled, m.outside));
        o.filters.mask = Some(FilterMask {
            mask: Arc::new(mask),
            x: 0,
            y: 0,
            quad: o.quad,
            linked,
            enabled,
            outside: outside.unwrap_or(old),
        });
        Ok(())
    })
}

fn edit_mask(s: &StudioSession, p: &Params, layer: u32) -> Result<(Mask8, u8), String> {
    let mut mask = in_document(s, layer)?;
    let mut outside = s.v5.smart.object(layer)?.filters.mask.as_ref().map_or(255, |m| m.outside);
    let value = p.u32("value", 0, 0..=255)? as u8;
    // A selection limits the operation.
    let limit = |x: u32, y: u32| if s.doc.has_selection { s.doc.selection.get(x, y) as u32 } else { 255 };
    let mix = |old: u8, new: u8, t: u32| ((old as u32 * (255 - t) + new as u32 * t + 127) / 255) as u8;
    let operation = p.str_or("operation", "fill")?;
    match operation {
        "fill" | "invert" => {
            for y in 0..mask.h {
                for x in 0..mask.w {
                    let old = mask.get(x, y);
                    let new = if operation == "fill" { value } else { 255 - old };
                    mask.set(x, y, mix(old, new, limit(x, y)));
                }
            }
            if !s.doc.has_selection {
                outside = if operation == "fill" { value } else { 255 - outside };
            }
        }
        "selection" => {
            if !s.doc.has_selection {
                return Err("The document has no selection".into());
            }
            mask = s.doc.selection.clone_mask();
            outside = 0;
        }
        "paint" => {
            let bad = "`points` must be a list of points [x, y] in document pixels";
            let list = p.array("points")?.ok_or("Missing `points`")?;
            let radius = p.f32("radius", 20.0, 0.5..=5000.0)?;
            let hardness = p.f32("hardness", 100.0, 0.0..=100.0)? / 100.0;
            if list.is_empty() || list.len() > 100_000 {
                return Err(bad.into());
            }
            let mut points = Vec::with_capacity(list.len());
            for v in list {
                let c = |i: usize| v.get(i).and_then(Value::as_f64).filter(|c| c.abs() <= 1.0e6);
                points.push((c(0).ok_or(bad)? as f32, c(1).ok_or(bad)? as f32));
            }
            stroke(&mut mask, &points, radius, hardness, |x, y, old, cover| {
                mix(old, value, (cover * limit(x, y) as f32 + 0.5) as u32)
            });
        }
        _ => return Err(format!("`operation` must be one of: {}", MASK_OPERATIONS.join(", "))),
    }
    Ok((mask, outside))
}

/// Draws a round brush along a line through the points. Each pixel changes one time.
fn stroke(mask: &mut Mask8, points: &[(f32, f32)], radius: f32, hardness: f32, f: impl Fn(u32, u32, u8, f32) -> u8 + Sync) {
    use rayon::prelude::*;
    let w = mask.w as usize;
    let segments: Vec<_> = points.iter().zip(points.iter().skip(1).chain(points.last())).collect();
    mask.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let py = y as f32 + 0.5;
        let near: Vec<_> = segments.iter().filter(|(a, b)| py >= a.1.min(b.1) - radius - 1.0 && py <= a.1.max(b.1) + radius + 1.0).collect();
        if near.is_empty() {
            return;
        }
        for (x, v) in row.iter_mut().enumerate() {
            let px = x as f32 + 0.5;
            let d = near.iter().map(|(a, b)| distance(px, py, **a, **b)).fold(f32::INFINITY, f32::min);
            // The edge is one pixel wide at a hardness of 100 %.
            let soft = (radius * (1.0 - hardness)).max(1.0);
            let cover = ((radius + 0.5 - d) / soft).clamp(0.0, 1.0);
            if cover > 0.0 {
                *v = f(x as u32, y as u32, *v, cover);
            }
        }
    });
}

fn distance(x: f32, y: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx * dx + dy * dy;
    let t = if len > 0.0 { (((x - a.0) * dx + (y - a.1) * dy) / len).clamp(0.0, 1.0) } else { 0.0 };
    (x - a.0 - t * dx).hypot(y - a.1 - t * dy)
}

/// Runs a filter command as a smart filter when the active layer is a smart object. The
/// filter commands call this before they change pixels. `None` means that the layer is not a
/// smart object or that the command is not a filter.
pub fn apply_as_smart_filter(session: &mut StudioSession, id: &str, params: &Value) -> Option<Result<Value, String>> {
    let l = session.doc.layers.get(session.active_layer_idx())?;
    if l.kind != LayerKind::SmartObject || !SmartFilter::new(id, json!({})).is_known() {
        return None;
    }
    // A filter can have its own parameter with the name of an option of the filter runner.
    let option = |key: &str| params.get(key).filter(|v| !v.is_null() && !params_of(id).iter().any(|p| p.key == key));
    // The mask, the selection and the channels are not the image of the smart object.
    if option("target").is_some_and(|t| t != "auto" && t != "layer") {
        return None;
    }
    let mut ignored: Vec<&str> = ["edgeMode", "extendBounds", "filterMask", "filterMaskInvert"].into_iter().filter(|k| option(k).is_some()).collect();
    ignored.extend(WRITES.into_iter().filter(|k| params.get(*k).is_some_and(|v| !v.is_null())));
    let mut p = json!({"filter": id, "values": if params.is_object() { params.clone() } else { json!({}) }});
    if let Some(seed) = option("seed") {
        p["seed"] = seed.clone();
    }
    let mut result = add(session, &Params(&p));
    if let Ok(v) = &mut result {
        v["smartFilter"] = json!(id);
        if !ignored.is_empty() {
            v["ignored"] = json!(ignored);
        }
    }
    Some(result)
}

/// The parameter descriptions for the dialog of a smart filter.
pub fn filter_params(id: &str) -> &'static [crate::studio5::params::ParamSpec] {
    params_of(id)
}

/// The area of the document that the pixels of a smart object cover.
pub fn bounds(session: &StudioSession, layer: u32) -> Option<PixelRect> {
    let l = session.doc.layers.iter().find(|l| l.id == layer)?;
    Some(nested::layer_rect(l))
}
