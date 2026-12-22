//! The local neural network runtime and its models.
//!
//! All work runs on the CPU of this computer. Nothing goes to a network service.

use std::sync::{Arc, LazyLock};

use serde_json::{Value, json};

use super::edit::{edit_active, mix};
use super::params::{ParamSpec, Params, Unit};
use super::{Area, AreaState};
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};

pub mod control;
pub mod conv;
mod document;
pub mod graph;
pub mod image;
mod kernels;
pub mod layers;
pub mod package;
pub mod padding;
mod parallel;
#[cfg(test)]
mod reference;
pub mod safetensors;
pub mod sha256;
pub mod tensor;
#[cfg(test)]
mod tests;
pub mod tiles;

use control::Control;
use package::{Model, OutputKind, Task};

/// The largest noise level that the denoise command accepts, in steps of an 8-bit image.
const MAX_NOISE: f32 = 75.0;
/// Below this level the eye and the 8-bit steps hide the noise.
const NO_NOISE: f32 = 0.5;
const MAX_MODELS: usize = 32;

const fn command(id: &'static str, label: &'static str, menu: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    command("neural.superRes4x", "Super Resolution 4x…", "Image", "Make the document or the active layer four times larger with a neural network"),
    command("neural.denoise", "Neural Denoise…", "Filter", "Remove noise from the active layer with a denoise model"),
    command("neural.jpegCleanup", "JPEG Cleanup…", "Filter", "Remove JPEG blocks from the active layer with a loaded jpegCleanup model"),
    command("neural.segment", "Select with Model…", "Select", "Make a selection or a layer mask with a loaded segmentation model"),
    command("neural.runModel", "Run Neural Model on Layer…", "Filter", "Run one neural model on the active layer"),
    command("neural.loadModel", "Load Neural Model…", "File", "Load a neural model from an .rcmodel file"),
    command("neural.listModels", "List Neural Models", "Image", "List the built-in and the loaded neural models"),
    command("neural.removeModel", "Remove Neural Model…", "File", "Remove a loaded neural model from the memory"),
];

const MODEL: ParamSpec = ParamSpec::text("model", "Model id (empty: automatic)", "");
const SUPER_RES: &[ParamSpec] = &[ParamSpec::choice("target", "Target", &["document", "layer"], 0), MODEL];

/// The loaded models and the progress. Both are application settings, so undo and a new
/// document do not change them.
#[derive(Clone, Default)]
pub struct State {
    pub models: Vec<Arc<Model>>,
    /// The progress of the current run. The UI can read it and cancel the run from another
    /// thread, because the state only has a reference to it.
    pub control: Arc<Control>,
}

impl State {
    /// All models: the models of the program come first.
    pub fn all(&self) -> impl Iterator<Item = &Arc<Model>> {
        package::built_in().iter().chain(&self.models)
    }

    /// The model with this id. An empty id gives the first model for the task.
    fn find(&self, id: &str, task: Option<Task>) -> Result<Arc<Model>, String> {
        let fits = |m: &&Arc<Model>| task.is_none_or(|t| m.task == t);
        if !id.is_empty() {
            let m =
                self.all().find(|m| m.id == id).ok_or_else(|| format!("No model has the id \"{id}\". Use neural.listModels to see all models"))?;
            return match task.filter(|t| *t != m.task) {
                Some(t) => Err(format!("The model \"{id}\" is for the task {}, but this command needs {}", m.task.name(), t.name())),
                None => Ok(m.clone()),
            };
        }
        let what = task.map_or("", Task::name);
        self.all().find(fits).cloned().ok_or_else(|| {
            format!("The program has no {what} model. Load an .rcmodel file with this task with neural.loadModel").replace("no  model", "no model")
        })
    }
}

impl AreaState for State {
    fn restore_from(&mut self, _snapshot: &Self) {}
}

/// The classical enlargement. It has no weights, and it runs when no network is available.
fn bicubic() -> &'static Arc<Model> {
    static MODEL: LazyLock<Arc<Model>> = LazyLock::new(|| {
        let info = json!({
            "format": "rcmodel", "version": package::VERSION, "id": "bicubic2x", "name": "Bicubic 2x (no network)",
            "task": "superResolution", "scale": 2,
            "graph": {"inputChannels": 3, "nodes": [{"op": "resize", "mode": "bicubic", "scale": 2, "cubicA": -0.5}]},
        });
        let bytes = package::write(&info, &[], safetensors::DataType::F32).expect("a correct description");
        Arc::new(Model::read(&bytes, "built-in").expect("a correct package"))
    });
    &MODEL
}

fn super_resolution(session: &mut StudioSession, p: &Params, factor: usize) -> Result<Value, String> {
    let target = p.str_or("target", "document")?;
    if !["document", "layer"].contains(&target) {
        return Err("The parameter \"target\" must be document or layer".into());
    }
    let state = &session.v5.neural;
    let model = match p.str_or("model", "")? {
        "" => state.find("", Some(Task::SuperResolution)).unwrap_or_else(|_| bicubic().clone()),
        "bicubic2x" => bicubic().clone(),
        id => state.find(id, Some(Task::SuperResolution))?,
    };
    // A model for 2x runs two times for 4x.
    let mut runs = 1;
    while model.scale.pow(runs) < factor && model.scale > 1 {
        runs += 1;
    }
    if model.scale.pow(runs) != factor {
        return Err(format!("The model \"{}\" has the scale {}. It cannot make an image {factor} times larger", model.id, model.scale));
    }
    let control = session.v5.neural.control.clone();
    let work = |s: &Surface| -> Result<u64, String> {
        let mut sum = 0;
        for i in 0..runs {
            let k = model.scale.pow(i);
            let (w, h) = image::result_size(s.w, s.h, k)?;
            image::result_size(w, h, model.scale)?;
            sum += image::cost(&model, w, h)?;
        }
        Ok(sum)
    };
    let upscale = |s: &Surface| -> Result<Surface, String> {
        let mut out = image::enhance(&model, s, 0.0, &control)?;
        for _ in 1..runs {
            out = image::enhance(&model, &out, 0.0, &control)?;
        }
        Ok(out)
    };
    let label = format!("Super Resolution {factor}x");
    let layers = if target == "layer" {
        let idx = session.active_layer_idx();
        let source = &session.doc.layers.get(idx).ok_or("The document has no layer")?.pixels;
        control.start(work(source)?);
        edit_active(session, &label, upscale)?;
        1
    } else {
        let mut total = 0;
        for l in session.doc.layers.iter().filter(|l| l.has_pixels && l.pixels.w > 0 && l.pixels.h > 0) {
            total += work(&l.pixels)?;
        }
        control.start(total);
        document::enlarge(session, factor, &label, &upscale)?
    };
    control.finish();
    let active = session.doc.layers.get(session.active_layer_idx()).map_or((0, 0), |l| (l.pixels.w, l.pixels.h));
    Ok(json!({
        "ok": true, "w": session.doc.w, "h": session.doc.h, "target": target, "layers": layers,
        "layerWidth": active.0, "layerHeight": active.1, "model": model.id,
        "method": if model.graph.param_count() > 0 { "network" } else { "bicubic" },
    }))
}

/// Brings back a part of the removed detail where the clean image has structure.
fn keep_detail(src: &Surface, out: &mut Surface, noise: f32, part: f32) {
    if part <= 0.0 {
        return;
    }
    let clean = out.clone_surface();
    let (w, h) = (out.w as usize, out.h as usize);
    let luma = |x: usize, y: usize| {
        let p = &clean.data[(y * w + x) * 4..][..3];
        0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
    };
    for y in 0..h {
        for x in 0..w {
            let dx = luma((x + 1).min(w - 1), y) - luma(x.saturating_sub(1), y);
            let dy = luma(x, (y + 1).min(h - 1)) - luma(x, y.saturating_sub(1));
            let slope = (dx * dx + dy * dy).sqrt();
            let k = part * slope / (slope + noise);
            let at = (y * w + x) * 4;
            for c in at..at + 3 {
                let (a, b) = (clean.data[c] as f32, src.data[c] as f32);
                out.data[c] = (a + (b - a) * k).round() as u8;
            }
        }
    }
}

fn mix_all(src: &Surface, out: &mut Surface, part: f32) {
    let t = (part.clamp(0.0, 1.0) * 255.0).round() as u8;
    for y in 0..out.h {
        for x in 0..out.w {
            out.set_pixel(x, y, mix(src.get_pixel(x, y), out.get_pixel(x, y), t));
        }
    }
}

fn changed(a: &Surface, b: &Surface) -> usize {
    a.data.chunks_exact(4).zip(b.data.chunks_exact(4)).filter(|(p, q)| p != q).count()
}

/// Runs a model with the scale 1 on the active layer.
fn filter(session: &mut StudioSession, label: &str, model: &Model, noise: f32, strength: f32, detail: f32) -> Result<Value, String> {
    let control = session.v5.neural.control.clone();
    let mut count = 0;
    edit_active(session, label, |s| {
        control.start(image::cost(model, s.w, s.h)?);
        let mut out = image::enhance(model, s, noise, &control)?;
        if model.scale == 1 {
            keep_detail(s, &mut out, noise.max(1.0), detail);
            mix_all(s, &mut out, strength);
            count = changed(s, &out);
        }
        Ok(out)
    })?;
    control.finish();
    let layer = &session.doc.layers[session.active_layer_idx()].pixels;
    Ok(json!({"ok": true, "model": model.id, "w": layer.w, "h": layer.h, "changedPixels": count}))
}

/// The noise level that the caller gives, or the measured level of the active layer.
fn active_noise(session: &StudioSession, given: f32) -> Result<f32, String> {
    let layer = session.doc.layers.get(session.active_layer_idx()).ok_or("The document has no layer")?;
    if !layer.has_pixels {
        return Err("The active layer has no pixels. Select a pixel layer or rasterize this layer.".into());
    }
    Ok(if given > 0.0 { given } else { image::estimate_noise(&layer.pixels) })
}

fn denoise(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let given = p.f32("noise", 0.0, 0.0..=MAX_NOISE)?;
    let strength = p.f32("strength", 100.0, 0.0..=200.0)? / 100.0;
    let detail = p.f32("detail", 0.0, 0.0..=100.0)? / 100.0;
    let model = session.v5.neural.find(p.str_or("model", "")?, Some(Task::Denoise))?;
    let measured = active_noise(session, given)?;
    let noise = (measured * strength).min(MAX_NOISE);
    if noise < NO_NOISE {
        return Ok(
            json!({"ok": true, "model": model.id, "noise": measured, "changedPixels": 0, "message": "The noise level is too low for a change"}),
        );
    }
    let mut out = filter(session, "Neural Denoise", &model, noise, 1.0, detail)?;
    out["noise"] = json!(measured);
    out["measured"] = json!(given <= 0.0);
    Ok(out)
}

fn segment(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let output = p.str_or("output", "selection")?;
    if !["selection", "layerMask"].contains(&output) {
        return Err("The parameter \"output\" must be selection or layerMask".into());
    }
    let threshold = p.f32("threshold", 0.0, 0.0..=100.0)?;
    let model = session.v5.neural.find(p.str_or("model", "")?, Some(Task::Segmentation))?;
    let idx = session.active_layer_idx();
    if output == "layerMask" {
        let layer = session.doc.layers.get(idx).ok_or("The document has no layer")?;
        if layer.flags.locked_all {
            return Err("The active layer is locked".into());
        }
    }
    let flat = session.composite_output();
    let control = session.v5.neural.control.clone();
    control.start(image::cost(&model, flat.w, flat.h)?);
    let mut mask = image::segment(&model, &flat, &control)?;
    control.finish();
    if threshold > 0.0 {
        let cut = (threshold * 2.55).round() as u8;
        mask.data.iter_mut().for_each(|v| *v = if *v >= cut { 255 } else { 0 });
    }
    let selected = mask.data.iter().filter(|v| **v >= 128).count();
    session.push_history("Select with Model");
    if output == "layerMask" {
        let layer = &mut session.doc.layers[idx];
        layer.mask = mask;
        layer.has_mask = true;
        layer.flags.mask_enabled = true;
    } else {
        session.doc.selection = mask;
        session.doc.has_selection = true;
    }
    session.dirty = true;
    Ok(json!({"ok": true, "model": model.id, "output": output, "selectedPixels": selected}))
}

fn load_model(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let path = p.required_str("path")?;
    let model = Model::read(&session.io.read(path)?, path)?;
    if package::built_in().iter().any(|m| m.id == model.id) || model.id == bicubic().id {
        return Err(format!("The id \"{}\" belongs to a model of the program. Change the id in model.json", model.id));
    }
    let models = &mut session.v5.neural.models;
    let old = models.iter().position(|m| m.id == model.id);
    if old.is_none() && models.len() >= MAX_MODELS {
        return Err(format!("The program can hold {MAX_MODELS} loaded models. Remove a model first"));
    }
    let mut out = model.describe();
    out["ok"] = json!(true);
    out["replaced"] = json!(old.is_some());
    match old {
        Some(i) => models[i] = Arc::new(model),
        None => models.push(Arc::new(model)),
    }
    out["loadedModels"] = json!(models.len());
    Ok(out)
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "neural"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        &["image.ai.superRes2x"]
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        const NOISE: ParamSpec = ParamSpec::float("noise", "Noise level (0: measure)", Unit::None, 0.0, MAX_NOISE, 0.0);
        const STRENGTH: ParamSpec = ParamSpec::float("strength", "Strength", Unit::Percent, 0.0, 100.0, 100.0);
        const DENOISE: &[ParamSpec] = &[
            ParamSpec::float("strength", "Strength", Unit::Percent, 0.0, 200.0, 100.0),
            ParamSpec::float("detail", "Keep detail", Unit::Percent, 0.0, 100.0, 0.0),
            NOISE,
            MODEL,
        ];
        const JPEG: &[ParamSpec] = &[STRENGTH, MODEL];
        const SEGMENT: &[ParamSpec] = &[
            ParamSpec::choice("output", "Output", &["selection", "layerMask"], 0),
            ParamSpec::float("threshold", "Threshold (0: soft edges)", Unit::Percent, 0.0, 100.0, 0.0),
            MODEL,
        ];
        const RUN: &[ParamSpec] = &[MODEL, STRENGTH, NOISE];
        const LOAD: &[ParamSpec] = &[ParamSpec::file("path", "Model file", &["rcmodel"], false)];
        const REMOVE: &[ParamSpec] = &[ParamSpec::text("model", "Model id", "")];
        match id {
            "image.ai.superRes2x" | "neural.superRes4x" => SUPER_RES,
            "neural.denoise" => DENOISE,
            "neural.jpegCleanup" => JPEG,
            "neural.segment" => SEGMENT,
            "neural.runModel" => RUN,
            "neural.loadModel" => LOAD,
            "neural.removeModel" => REMOVE,
            _ => &[],
        }
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        let p = Params(params);
        match id {
            "image.ai.superRes2x" => super_resolution(session, &p, 2),
            "neural.superRes4x" => super_resolution(session, &p, 4),
            "neural.denoise" => denoise(session, &p),
            "neural.jpegCleanup" => {
                let strength = p.f32("strength", 100.0, 0.0..=100.0)? / 100.0;
                let model = session.v5.neural.find(p.str_or("model", "")?, Some(Task::JpegCleanup))?;
                filter(session, "JPEG Cleanup", &model, 0.0, strength, 0.0)
            }
            "neural.segment" => segment(session, &p),
            "neural.runModel" => {
                let strength = p.f32("strength", 100.0, 0.0..=100.0)? / 100.0;
                let noise = p.f32("noise", 0.0, 0.0..=MAX_NOISE)?;
                let model = session.v5.neural.find(p.required_str("model")?, None)?;
                if model.output == OutputKind::Mask {
                    return Err(format!("The model \"{}\" gives a mask. Use neural.segment", model.id));
                }
                let noise = if model.noise_level { active_noise(session, noise)? } else { 0.0 };
                filter(session, "Run Neural Model", &model, noise, strength, 0.0)
            }
            "neural.loadModel" => load_model(session, &p),
            "neural.listModels" => {
                let models: Vec<Value> = session.v5.neural.all().map(|m| m.describe()).collect();
                Ok(json!({"ok": true, "count": models.len(), "builtIn": package::built_in().len(), "models": models}))
            }
            "neural.removeModel" => {
                let id = p.required_str("model")?;
                if package::built_in().iter().any(|m| m.id == id) {
                    return Err(format!("The model \"{id}\" is part of the program and cannot be removed"));
                }
                let models = &mut session.v5.neural.models;
                let i = models.iter().position(|m| m.id == id).ok_or_else(|| format!("No loaded model has the id \"{id}\""))?;
                models.remove(i);
                Ok(json!({"ok": true, "removed": id, "loadedModels": models.len()}))
            }
            _ => Err(format!("Unknown command: {id}")),
        }
    }
}
