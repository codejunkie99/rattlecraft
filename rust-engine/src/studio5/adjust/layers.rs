//! The commands for adjustment layers.

use serde_json::{Map, Value, json};

use super::auto::{self, AutoMode, AutoOptions, Histogram, SamplePoint};
use super::fields::{self, Options};
use super::lut::Lut;
use super::model::{Adjustment, TYPES};
use super::prepare::prepare;
use super::presets::{self, Preset};
use super::tone::unit3;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::params::Params;

/// The keys that select the layer or the behaviour of a command. They are not adjustment values.
const COMMON: [&str; 14] =
    ["id", "params", "history", "direct", "name", "clip", "preset", "auto", "clipShadows", "clipHighlights", "snapMidtones", "path", "type", "seed"];

/// Reads the parameters of an adjustment: a preset or an automatic setting first, and then the
/// single values. Returns the keys that nothing used.
pub fn read_model(
    session: &StudioSession,
    base: Adjustment,
    p: &Value,
    image: impl FnOnce() -> Histogram,
) -> Result<(Adjustment, Vec<String>), String> {
    let mut a = base;
    let params = Params(p);
    let mut start = false;
    if let Some(name) = params.str("preset")?.filter(|n| !n.is_empty() && *n != "None") {
        a = find_preset(session, a.key(), name)?;
        start = true;
    }
    if let Some(o) = auto_options(p)? {
        a = automatic(&a, o, &image())?;
        start = true;
    }
    let used = fields::apply(&mut a, p, &session.io, Options { skip_defaults: start })?;
    let unknown = |k: &&String| !used.contains(k) && !COMMON.contains(&k.as_str());
    let ignored = p.as_object().map(|m| m.keys().filter(unknown).cloned().collect()).unwrap_or_default();
    Ok((a, ignored))
}

fn find_preset(session: &StudioSession, kind: &str, name: &str) -> Result<Adjustment, String> {
    let own = session.v5.adjust.presets.iter().find(|q| q.model.key() == kind && q.name == name);
    own.map(|q| q.model.clone()).or_else(|| presets::builtin(kind, name)).ok_or_else(|| {
        let names = presets::names(kind);
        let list = if names.is_empty() { "This type has no built-in presets".into() } else { format!("Built-in presets: {}", names.join(", ")) };
        format!("Unknown preset: {name}. {list}")
    })
}

pub fn auto_options(p: &Value) -> Result<Option<AutoOptions>, String> {
    let params = Params(p);
    let name = match params.get("auto") {
        None | Some(Value::Bool(false)) => return Ok(None),
        Some(Value::Bool(true)) => "brightnessContrast",
        Some(_) => params.required_str("auto")?,
    };
    if name == auto::MODES[0] {
        return Ok(None);
    }
    let mode = AutoMode::from_name(name).ok_or_else(|| format!("`auto` must be one of: {}", auto::MODES.join(", ")))?;
    Ok(Some(AutoOptions {
        mode,
        clip_shadows: params.f32("clipShadows", 0.1, 0.0..=9.99)?,
        clip_highlights: params.f32("clipHighlights", 0.1, 0.0..=9.99)?,
        snap_midtones: params.bool("snapMidtones", false)?,
    }))
}

fn automatic(a: &Adjustment, o: AutoOptions, h: &Histogram) -> Result<Adjustment, String> {
    match a {
        Adjustment::Levels(_) => Ok(Adjustment::Levels(auto::levels(h, o))),
        Adjustment::Curves(_) => Ok(Adjustment::Curves(auto::curves(&auto::levels(h, o)))),
        Adjustment::BrightnessContrast(_) => Ok(Adjustment::BrightnessContrast(auto::brightness_contrast(h))),
        _ => Err(format!("{} has no `auto` option", a.label())),
    }
}

/// The merged pixels below a layer: the input of an adjustment layer.
pub fn image_below(session: &StudioSession, index: usize) -> Surface {
    if index == 0 {
        return Surface::blank(session.doc.w, session.doc.h);
    }
    let mut doc = session.doc.clone_doc();
    doc.layers.truncate(index);
    doc.active_layer = 0;
    crate::studio5::compositor::composite_doc(session, &doc)
}

/// The histogram of the input of a layer. With a selection, only the selected pixels count.
pub fn input_histogram(session: &StudioSession, index: usize) -> Histogram {
    let doc = &session.doc;
    Histogram::new(&image_below(session, index), |x, y| !doc.has_selection || doc.selection.get(x, y) >= 128)
}

/// Reads the option `auto` of Black & White, which is true or false. True gives the weights for
/// the colors of an image.
pub fn auto_weights(base: Adjustment, p: &Value, image: impl FnOnce() -> Surface) -> (Adjustment, Value) {
    let mut p = p.clone();
    let on = p.get("auto").and_then(Value::as_bool);
    if let (Adjustment::BlackAndWhite(_), Some(on)) = (&base, on) {
        p["auto"] = Value::Null;
        if on {
            return (Adjustment::BlackAndWhite(auto::black_and_white(&image())), p);
        }
    }
    (base, p)
}

/// The layer with the parameter `id`. A missing id or 0 means the active layer.
fn layer_index(session: &StudioSession, p: &Value) -> Result<usize, String> {
    let i = match Params(p).u32("id", 0, 0..=u32::MAX)? {
        0 => session.active_layer_idx(),
        id => session.doc.find_layer_index(id).ok_or_else(|| format!("There is no layer with the id {id}"))?,
    };
    let l = session.doc.layers.get(i).ok_or("The document has no layer")?;
    if l.kind != LayerKind::Adjustment {
        return Err(format!("The layer \"{}\" is not an adjustment layer", String::from_utf8_lossy(&l.name)));
    }
    Ok(i)
}

fn describe(session: &StudioSession, index: usize) -> Value {
    let l = &session.doc.layers[index];
    let model = session.v5.adjust.model(l);
    json!({
        "ok": true,
        "layerId": l.id,
        "index": index,
        "name": String::from_utf8_lossy(&l.name),
        "type": model.key(),
        "label": model.label(),
        "params": fields::flat(&model),
        "neutral": model.is_neutral(),
        "clipped": l.flags.clipped,
        "showsPrevious": session.v5.adjust.shows_previous(l.id),
    })
}

/// `layer.newAdjustmentLayer.*`: adds a layer above the active layer. A selection becomes its mask.
pub fn create(session: &mut StudioSession, kind: &str, p: &Value) -> Result<Value, String> {
    let base = Adjustment::new(kind).ok_or_else(|| format!("Unknown adjustment type: {kind}"))?;
    let label = base.label();
    let params = Params(p);
    let above = session.active_layer_idx();
    let at = (above + 1).min(session.doc.layers.len());
    let name = params.str_or("name", label)?.trim().to_string();
    let clip = params.bool("clip", false)?;
    let (base, values) = auto_weights(base, p, || image_below(session, at));
    let (model, ignored) = read_model(session, base, &values, || input_histogram(session, at))?;
    session.push_history(format!("New {label} Layer"));
    let id = session.doc.next_layer_id;
    session.doc.next_layer_id += 1;
    let mut l = Layer::new_adjustment(id, if name.is_empty() { label } else { &name }.as_bytes(), super::simple::to_simple(&model));
    l.parent_id = session.doc.layers.get(above).map_or(0, |q| q.parent_id);
    l.flags.clipped = clip && at > 0;
    if session.doc.has_selection {
        l.has_mask = true;
        l.mask = session.doc.selection.clone_mask();
        session.doc.has_selection = false;
        session.doc.selection = crate::rt_core::raster::Mask8::new(1, 1, 0);
    }
    session.v5.adjust.set_model(&mut l, model, false);
    session.doc.layers.insert(at, l);
    session.doc.active_layer = at;
    session.v5.adjust.prune(&session.doc);
    session.dirty = true;
    let mut v = describe(session, at);
    v["masked"] = session.doc.layers[at].has_mask.into();
    v["ignored"] = json!(ignored);
    Ok(v)
}

/// Stores a changed model with one undo step. `history` is false for the steps of one drag: the
/// session joins them, so the complete drag is one undo step.
fn store(session: &mut StudioSession, index: usize, model: Adjustment, label: &str, history: bool) -> Result<(), String> {
    if session.doc.layers[index].flags.locked_all {
        return Err("The layer is locked".into());
    }
    if history {
        session.push_history(label);
    } else {
        // The session makes an undo step for each command that changes the document. Without the
        // key, a drag would make one step for each movement of the mouse.
        let key = format!("layer.adjustment.edit.{}", session.doc.layers[index].id);
        session.push_history_merged(label, &key);
    }
    session.v5.adjust.set_model(&mut session.doc.layers[index], model, history);
    session.dirty = true;
    Ok(())
}

pub fn dispatch(session: &mut StudioSession, id: &str, p: &Value) -> Result<Value, String> {
    let params = Params(p);
    match id {
        "layer.adjustment.edit" => {
            let i = layer_index(session, p)?;
            // The values can be in `params` or directly in the command.
            let mut values = p.get("params").filter(|v| v.is_object()).cloned().unwrap_or_else(|| Value::Object(Map::new()));
            if let (Some(to), Some(from)) = (values.as_object_mut(), p.as_object()) {
                from.iter().filter(|(k, _)| *k != "params").for_each(|(k, v)| {
                    to.entry(k.clone()).or_insert_with(|| v.clone());
                });
            }
            let selects = |k: &String| matches!(k.as_str(), "id" | "history" | "direct");
            if values.as_object().is_none_or(|m| m.keys().all(selects)) {
                return Err("Missing `params`: an object with the new values of the adjustment".into());
            }
            let base = (*session.v5.adjust.model(&session.doc.layers[i])).clone();
            let label = format!("Edit {}", base.label());
            let (base, values) = auto_weights(base, &values, || image_below(session, i));
            let (model, ignored) = read_model(session, base, &values, || input_histogram(session, i))?;
            store(session, i, model, &label, params.bool("history", true)?)?;
            let mut v = describe(session, i);
            v["ignored"] = json!(ignored);
            Ok(v)
        }
        "layer.adjustment.get" => {
            let i = layer_index(session, p)?;
            let mut v = describe(session, i);
            let model = session.v5.adjust.model(&session.doc.layers[i]);
            v["model"] = match (&*model, params.bool("table", false)?) {
                // A lookup table is large, so the result contains it only on request.
                (Adjustment::ColorLookup(l), false) if l.table.is_some() => {
                    json!({"type": model.key(), "file": l.file, "dither": l.dither, "table": format!("{:?}", l.table)})
                }
                _ => model.to_json(),
            };
            v["specs"] = fields::specs(model.key()).iter().map(|s| json!({"key": s.key, "schema": s.json_schema()})).collect();
            Ok(v)
        }
        "layer.adjustment.reset" => {
            let i = layer_index(session, p)?;
            let key = session.v5.adjust.model(&session.doc.layers[i]).key();
            let model = Adjustment::new(key).ok_or("Unknown adjustment type")?;
            store(session, i, model, "Reset Adjustment", true)?;
            Ok(describe(session, i))
        }
        "layer.adjustment.auto" => {
            let i = layer_index(session, p)?;
            let old = session.v5.adjust.model(&session.doc.layers[i]);
            let model = match &*old {
                Adjustment::BlackAndWhite(b) => {
                    let mut n = auto::black_and_white(&image_below(session, i));
                    (n.tint, n.tint_color) = (b.tint, b.tint_color);
                    Adjustment::BlackAndWhite(n)
                }
                _ => {
                    let mut q = p.clone();
                    if !params.has("auto") {
                        q = json!({"auto": params.str_or("mode", "brightnessContrast")?});
                        for k in ["clipShadows", "clipHighlights", "snapMidtones"] {
                            q[k] = p.get(k).cloned().unwrap_or(Value::Null);
                        }
                    }
                    let o = auto_options(&q)?.ok_or("`mode` must not be off")?;
                    automatic(&old, o, &input_histogram(session, i))?
                }
            };
            store(session, i, model, "Auto Adjustment", true)?;
            Ok(describe(session, i))
        }
        "layer.adjustment.sample" => sample(session, p),
        "layer.adjustment.clip" => {
            let i = layer_index(session, p)?;
            let on = params.bool("on", !session.doc.layers[i].flags.clipped)?;
            if on && i == 0 {
                return Err("There is no layer below this layer".into());
            }
            session.push_history(if on { "Clip Adjustment" } else { "Release Clipped Adjustment" });
            session.doc.layers[i].flags.clipped = on;
            session.dirty = true;
            Ok(describe(session, i))
        }
        "layer.adjustment.viewPrevious" => {
            let i = layer_index(session, p)?;
            let id = session.doc.layers[i].id;
            let on = params.bool("on", !session.v5.adjust.shows_previous(id))?;
            // The entry must agree with the layer, or the layer has no complete model yet.
            if session.v5.adjust.adjustment_for_layer(&session.doc.layers[i]).is_none() || !session.v5.adjust.show_previous(id, on) {
                return Err("The layer has no previous state. Edit the adjustment first.".into());
            }
            Ok(json!({"ok": true, "layerId": id, "showsPrevious": on}))
        }
        "layer.adjustment.histogram" => {
            let i = layer_index(session, p)?;
            let h = input_histogram(session, i);
            let [luminosity, red, green, blue] = h.counts.map(|c| c.to_vec());
            let mut v = json!({"ok": true, "pixels": h.total, "luminosity": luminosity, "red": red, "green": green, "blue": blue});
            if let Adjustment::Curves(c) = &*session.v5.adjust.model(&session.doc.layers[i]) {
                v["curves"] =
                    c.channels.iter().map(|q| json!(q.sample(c.interpolation).iter().map(|y| y.round() as u8).collect::<Vec<_>>())).collect();
            }
            Ok(v)
        }
        "layer.adjustment.exportLut" => {
            let i = layer_index(session, p)?;
            let size = params.u32("size", 33, 2..=129)? as usize;
            let prepared = prepare(&session.v5.adjust.model(&session.doc.layers[i]));
            let name = String::from_utf8_lossy(&session.doc.layers[i].name).to_string();
            let title = params.str("title")?.filter(|t| !t.is_empty()).unwrap_or(&name);
            let lut = Lut::from_fn(title, size, |c| prepared.apply(c).map(|v| v.clamp(0.0, 1.0)));
            let path = params.str("path")?.map_or_else(|| session.io.default_output("adjustment.cube"), Into::into);
            let text = lut.to_cube();
            let path = session.io.write(path, text.as_bytes())?;
            Ok(json!({"ok": true, "path": path, "size": size, "bytes": text.len()}))
        }
        _ => preset_command(session, id, p),
    }
}

/// Sets the black, gray or white point of Levels or Curves from a color of the image.
fn sample(session: &mut StudioSession, p: &Value) -> Result<Value, String> {
    let params = Params(p);
    let i = layer_index(session, p)?;
    let point = match params.required_str("point")? {
        "black" => SamplePoint::Black,
        "gray" => SamplePoint::Gray,
        "white" => SamplePoint::White,
        _ => return Err("`point` must be one of: black, gray, white".into()),
    };
    let color = if params.has("color") {
        params.color("color", Rgba8::black())?
    } else if params.has("x") && params.has("y") {
        let (x, y) = (params.u32("x", 0, 0..=session.doc.w - 1)?, params.u32("y", 0, 0..=session.doc.h - 1)?);
        image_below(session, i).get_pixel(x, y)
    } else {
        return Err("Missing `color`, or `x` and `y`".into());
    };
    let color = [color.r, color.g, color.b];
    let mut model = (*session.v5.adjust.model(&session.doc.layers[i])).clone();
    match &mut model {
        Adjustment::Levels(l) => auto::sample_levels(l, point, color),
        Adjustment::Curves(c) => auto::sample_curves(c, point, color),
        other => return Err(format!("{} has no sample points", other.label())),
    }
    model.validate()?;
    let result = prepare(&model).apply(unit3(color)).map(super::tone::to_byte);
    store(session, i, model, "Set Sample Point", true)?;
    let mut v = describe(session, i);
    v["sampled"] = json!(color);
    v["result"] = json!(result);
    Ok(v)
}

fn preset_command(session: &mut StudioSession, id: &str, p: &Value) -> Result<Value, String> {
    let params = Params(p);
    let kind = || -> Result<&'static str, String> {
        match params.str("type")? {
            Some(t) => TYPES.iter().find(|k| k.0 == t).map(|k| k.0).ok_or_else(|| format!("Unknown adjustment type: {t}")),
            None => Ok(session.v5.adjust.model(&session.doc.layers[layer_index(session, p)?]).key()),
        }
    };
    match id {
        "layer.adjustment.presets" => {
            let kinds: Vec<&str> = if params.has("type") { vec![kind()?] } else { TYPES.iter().map(|t| t.0).collect() };
            let list = |k: &&str| {
                let own: Vec<&str> = session.v5.adjust.presets.iter().filter(|q| q.model.key() == *k).map(|q| q.name.as_str()).collect();
                (k.to_string(), json!({"builtIn": presets::names(k), "user": own}))
            };
            Ok(json!({"ok": true, "presets": kinds.iter().map(list).collect::<Map<_, _>>()}))
        }
        "layer.adjustment.applyPreset" => {
            let name = params.str("name")?.or(params.str("preset")?).ok_or("Missing `name`")?;
            let i = layer_index(session, p)?;
            let model = find_preset(session, session.v5.adjust.model(&session.doc.layers[i]).key(), name)?;
            store(session, i, model, "Apply Preset", true)?;
            Ok(describe(session, i))
        }
        "layer.adjustment.savePreset" => {
            let name = params.required_str("name")?.trim().to_string();
            if name.is_empty() {
                return Err("`name` must not be empty".into());
            }
            let model = (*session.v5.adjust.model(&session.doc.layers[layer_index(session, p)?])).clone();
            let key = model.key();
            let list = std::sync::Arc::make_mut(&mut session.v5.adjust.presets);
            list.retain(|q| q.name != name || q.model.key() != key);
            list.push(Preset { name: name.clone(), model });
            Ok(json!({"ok": true, "name": name, "type": key, "count": list.len()}))
        }
        "layer.adjustment.deletePreset" => {
            let (name, kind) = (params.required_str("name")?, kind()?);
            let list = std::sync::Arc::make_mut(&mut session.v5.adjust.presets);
            let n = list.len();
            list.retain(|q| q.name != name || q.model.key() != kind);
            if list.len() == n {
                return Err(format!("There is no saved preset with the name {name} for {kind}"));
            }
            Ok(json!({"ok": true, "name": name, "type": kind, "count": list.len()}))
        }
        "layer.adjustment.exportPresets" => {
            let only = if params.has("type") { Some(kind()?) } else { None };
            let list: Vec<&Preset> = session.v5.adjust.presets.iter().filter(|q| only.is_none_or(|k| q.model.key() == k)).collect();
            if list.is_empty() {
                return Err("There are no saved presets to export".into());
            }
            let path = params.str("path")?.map_or_else(|| session.io.default_output("adjustment-presets.json"), Into::into);
            let path = session.io.write(path, presets::to_file(&list).as_bytes())?;
            Ok(json!({"ok": true, "path": path, "count": list.len()}))
        }
        "layer.adjustment.importPresets" => {
            let new = presets::from_file(&session.io.read_to_string(params.required_str("path")?)?)?;
            let names: Vec<String> = new.iter().map(|q| q.name.clone()).collect();
            let list = std::sync::Arc::make_mut(&mut session.v5.adjust.presets);
            list.retain(|q| !new.iter().any(|n| n.name == q.name && n.model.key() == q.model.key()));
            list.extend(new);
            Ok(json!({"ok": true, "imported": names, "count": list.len()}))
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}
