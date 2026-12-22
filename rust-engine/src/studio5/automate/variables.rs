//! Data-driven graphics: variables on layers, and data sets with a value for each variable.
//!
//! A variable belongs to a layer id, so it stays with its layer after a reorder or a rename.
//! A data set comes from a table file, from JSON or from the user. [`plan`] reads all values
//! of a data set and finds all mistakes before the document changes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::csv;
use super::expr::{Pattern, Val};
use super::images::{POSITIONS, draw, load};
use super::output::{Conflict, Folder, Named, Target, crop, encode, folder_param};
use super::player::{transaction, without_change};
use super::resample::resize;
use super::scope::{SessionScope, layer_bounds};
use super::text_param;
use crate::color_modes::DataSet;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::params::Params;
use crate::text_engine::TypeLayerSpec;

pub const MAX_VARIABLES: usize = 1000;
const MAX_WARNINGS: usize = 500;
pub const KINDS: &[&str] = &["auto", "text", "visibility", "pixels"];
pub const METHODS: &[&str] = &["fit", "fill", "asIs", "conform"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// The complete picture is inside the box of the layer.
    Fit,
    /// The picture covers the box.
    Fill,
    /// The picture keeps its size.
    AsIs,
    /// The picture gets exactly the size of the box.
    Conform,
}

/// How a new picture goes into the place of the old one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub method: Method,
    /// An index in [`POSITIONS`].
    pub align: u8,
    /// Cut the parts outside the box.
    pub clip: bool,
}

impl Default for Placement {
    fn default() -> Self {
        Self { method: Method::Fit, align: 4, clip: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VarKind {
    Visibility,
    Text,
    Pixels(Placement),
}

impl VarKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Visibility => "visibility",
            Self::Text => "text",
            Self::Pixels(_) => "pixels",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub layer: u32,
    pub kind: VarKind,
}

impl Variable {
    pub fn to_json(&self) -> Value {
        let mut v = json!({"name": self.name, "layer": self.layer, "kind": self.kind.name()});
        if let VarKind::Pixels(p) = self.kind {
            v["method"] = json!(METHODS[p.method as usize]);
            v["align"] = json!(POSITIONS[p.align as usize % POSITIONS.len()]);
            v["clip"] = json!(p.clip);
        }
        v
    }

    pub fn from_json(v: &Value) -> Result<Self, String> {
        let p = Params(v);
        let kind = match p.str_or("kind", "text")? {
            "visibility" => VarKind::Visibility,
            "text" => VarKind::Text,
            "pixels" => VarKind::Pixels(placement(&p)?),
            _ => return Err("`kind` must be text, visibility or pixels".into()),
        };
        Ok(Self { name: check_variable(p.required_str("name")?)?, layer: p.u32("layer", 0, 0..=u32::MAX)?, kind })
    }
}

type Box4 = (i32, i32, u32, u32);

/// Where the data sets come from, for messages and for relative picture paths.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Origin {
    pub folder: Option<PathBuf>,
    /// The row of each data set in the file. 0 is unknown.
    pub rows: Vec<usize>,
    pub columns: BTreeMap<String, usize>,
}

/// The state of the bound layers before a preview.
#[derive(Clone, Debug)]
pub struct Preview {
    pub index: usize,
    layers: Vec<(Layer, Option<TypeLayerSpec>)>,
    /// The document had changes before the preview.
    dirty: bool,
    /// The preview has its own undo step. In an action, it is a part of the step of the action.
    own_step: bool,
}

enum Change {
    Visible(usize, bool),
    Text(usize, String),
    Pixels(usize, Surface, Box4, Box4),
}

fn check_variable(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > 255 || n.chars().any(char::is_control) {
        return Err("The name of a variable must have 1 to 255 characters".into());
    }
    Ok(n.to_string())
}

fn placement(p: &Params) -> Result<Placement, String> {
    let method = match p.str_or("method", "fit")? {
        "fit" => Method::Fit,
        "fill" => Method::Fill,
        "asIs" => Method::AsIs,
        "conform" => Method::Conform,
        _ => return Err(format!("`method` must be one of {}", METHODS.join(", "))),
    };
    let align = p.str_or("align", "center")?;
    let align = POSITIONS.iter().position(|a| *a == align).ok_or_else(|| format!("`align` must be one of {}", POSITIONS.join(", ")))? as u8;
    Ok(Placement { method, align, clip: p.bool("clip", method == Method::Fill)? })
}

pub fn dispatch(s: &mut StudioSession, id: &str, p: &Params) -> Option<Result<Value, String>> {
    Some(match id {
        "image.variables.define" => define(s, p),
        "image.variables.remove" => remove(s, p),
        "image.variables.addDataSet" => add_set(s, p),
        "image.variables.deleteDataSet" => delete_set(s, p),
        "image.variables.renameDataSet" => rename_set(s, p),
        "image.variables.setValue" => set_value(s, p),
        "image.variables.applyDataSet" => apply(s, p),
        "image.variables.nextDataSet" => step(s, 1),
        "image.variables.previousDataSet" => step(s, -1),
        "image.variables.preview" => preview(s, p),
        "image.variables.endPreview" => {
            let ended = leave_preview(s);
            Ok(json!({"ok": true, "ended": ended}))
        }
        "image.variables.importDataSets" => import(s, p),
        "image.variables.exportDataSets" => export_table(s, p),
        "image.variables.exportAll" => export_all(s, p),
        "image.variables.check" => check(s),
        "image.variables.list" => list(s),
        _ => return None,
    })
}

/// Finds a layer by id or by name. Without a parameter this is the active layer.
fn layer_param(s: &StudioSession, p: &Params) -> Result<usize, String> {
    match p.get("layer") {
        None => Ok(s.active_layer_idx()),
        Some(Value::String(n)) if n.trim().is_empty() => Ok(s.active_layer_idx()),
        Some(Value::String(n)) => {
            s.doc.layers.iter().position(|l| l.name == n.as_bytes()).ok_or_else(|| format!("The document has no layer \"{n}\""))
        }
        Some(_) => {
            let id = p.u32("layer", 0, 0..=u32::MAX)?;
            s.doc.find_layer_index(id).ok_or_else(|| format!("The document has no layer with the id {id}"))
        }
    }
}

fn define(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let name = check_variable(text_param(p, "name")?.unwrap_or("var1"))?;
    let index = layer_param(s, p)?;
    let l = s.doc.layers.get(index).ok_or("The document has no layer")?;
    let old_switch = p.bool("visibility", false)?;
    let kind = match p.str_or("kind", "auto")? {
        "auto" if old_switch => VarKind::Visibility,
        "auto" if l.kind == LayerKind::Raster && !s.type_specs.contains_key(&l.id) => VarKind::Pixels(placement(p)?),
        "auto" | "text" => VarKind::Text,
        "visibility" => VarKind::Visibility,
        "pixels" => VarKind::Pixels(placement(p)?),
        _ => return Err(format!("`kind` must be one of {}", KINDS.join(", "))),
    };
    let explicit = p.str_or("kind", "auto")? != "auto";
    if explicit && kind == VarKind::Text && !s.type_specs.contains_key(&l.id) {
        return Err("A text variable needs a type layer".into());
    }
    if matches!(kind, VarKind::Pixels(_)) && l.kind != LayerKind::Raster {
        return Err("A picture variable needs a pixel layer. Rasterize this layer first.".into());
    }
    let id = l.id;
    let state = &mut s.v5.automate;
    if let Some(other) = state.variables.iter().find(|v| v.name == name && v.kind.name() != kind.name()) {
        return Err(format!("The variable \"{name}\" already has the kind {}", other.kind.name()));
    }
    let list = Arc::make_mut(&mut state.variables);
    list.retain(|v| !(v.layer == id && v.kind.name() == kind.name()));
    if list.len() >= MAX_VARIABLES {
        return Err(format!("The document has {MAX_VARIABLES} variables. This is the limit."));
    }
    list.push(Variable { name: name.clone(), layer: id, kind });
    s.dirty = true;
    Ok(json!({"ok": true, "count": s.v5.automate.variables.len(), "name": name, "kind": kind.name(), "layer": id, "layerName": s.layer_name(index)}))
}

fn remove(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let name = text_param(p, "name")?;
    let layer = if p.has("layer") { Some(s.doc.layers.get(layer_param(s, p)?).ok_or("The document has no layer")?.id) } else { None };
    if name.is_none() && layer.is_none() && !p.bool("all", false)? {
        return Err("Missing `name` of the variable".into());
    }
    let old = s.v5.automate.variables.len();
    Arc::make_mut(&mut s.v5.automate.variables).retain(|v| !(name.is_none_or(|n| n == v.name) && layer.is_none_or(|l| l == v.layer)));
    let removed = old - s.v5.automate.variables.len();
    if removed == 0 {
        return Err("No variable has this name or layer".into());
    }
    s.dirty = true;
    Ok(json!({"ok": true, "removed": removed, "count": s.v5.automate.variables.len()}))
}

fn value_text(v: &Value) -> Result<String, String> {
    Ok(match v {
        Value::String(t) => t.clone(),
        Value::Bool(_) | Value::Number(_) => v.to_string(),
        Value::Null => String::new(),
        _ => return Err("A value must be a text, a number, true or false".into()),
    })
}

fn add_set(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let state = &s.v5.automate;
    if state.data_sets.len() >= csv::MAX_ROWS {
        return Err("The document has too many data sets".into());
    }
    let name = text_param(p, "name")?.map_or_else(|| format!("Set {}", state.data_sets.len() + 1), String::from);
    let mut values: BTreeMap<String, String> = state.variables.iter().map(|v| (v.name.clone(), name.clone())).collect();
    match p.get("values") {
        None => {}
        Some(Value::Object(o)) => {
            values = current_values(s);
            for (k, v) in o {
                values.insert(k.clone(), value_text(v)?);
            }
        }
        Some(_) => return Err("`values` must be an object with the variable names as keys".into()),
    }
    let state = &mut s.v5.automate;
    Arc::make_mut(&mut state.data_sets).push(DataSet { name: name.clone(), values });
    Arc::make_mut(&mut state.origin).rows.push(0);
    s.dirty = true;
    Ok(json!({"ok": true, "count": s.v5.automate.data_sets.len(), "name": name}))
}

/// The values of the document as it is now.
fn current_values(s: &StudioSession) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for v in s.v5.automate.variables.iter() {
        let Some(l) = s.doc.find_layer_index(v.layer).and_then(|i| s.doc.layers.get(i)) else { continue };
        match v.kind {
            VarKind::Visibility => out.insert(v.name.clone(), l.flags.visible.to_string()),
            VarKind::Text => out.insert(v.name.clone(), s.type_specs.get(&v.layer).map(|t| t.text.clone()).unwrap_or_default()),
            VarKind::Pixels(_) => out.insert(v.name.clone(), String::new()),
        };
    }
    out
}

fn set_param(s: &StudioSession, p: &Params) -> Result<usize, String> {
    let sets = &s.v5.automate.data_sets;
    if sets.is_empty() {
        return Err("No Data Sets defined".into());
    }
    if let Some(n) = text_param(p, "name")?.or(text_param(p, "set")?) {
        return sets.iter().position(|d| d.name == n).ok_or_else(|| format!("No data set has the name \"{n}\""));
    }
    let i = p.u32("index", s.v5.automate.active_data_set as u32, 0..=u32::MAX)? as usize;
    if i < sets.len() { Ok(i) } else { Err(format!("There is no data set {i}. The last one is {}.", sets.len() - 1)) }
}

fn delete_set(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let state = &mut s.v5.automate;
    if p.bool("all", false)? {
        let n = state.data_sets.len();
        (state.data_sets, state.origin, state.active_data_set) = (Arc::default(), Arc::default(), 0);
        s.dirty |= n > 0;
        return Ok(json!({"ok": true, "removed": n, "count": 0}));
    }
    let i = set_param(s, p)?;
    let state = &mut s.v5.automate;
    let gone = Arc::make_mut(&mut state.data_sets).remove(i);
    let origin = Arc::make_mut(&mut state.origin);
    if i < origin.rows.len() {
        origin.rows.remove(i);
    }
    if state.active_data_set > i || state.active_data_set >= state.data_sets.len() {
        state.active_data_set = state.active_data_set.saturating_sub(1);
    }
    s.dirty = true;
    Ok(json!({"ok": true, "removed": 1, "name": gone.name, "count": s.v5.automate.data_sets.len()}))
}

fn rename_set(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let new = text_param(p, "newName")?.ok_or("Missing `newName`")?.trim().to_string();
    let i = set_param(s, p)?;
    Arc::make_mut(&mut s.v5.automate.data_sets)[i].name = new.clone();
    s.dirty = true;
    Ok(json!({"ok": true, "index": i, "name": new}))
}

fn set_value(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let variable = text_param(p, "variable")?.ok_or("Missing `variable`")?;
    let value = value_text(p.get("value").unwrap_or(&Value::Null))?;
    if !s.v5.automate.variables.iter().any(|v| v.name == variable) {
        return Err(format!("The document has no variable \"{variable}\""));
    }
    let i = set_param(s, p)?;
    Arc::make_mut(&mut s.v5.automate.data_sets)[i].values.insert(variable.into(), value.clone());
    s.dirty = true;
    Ok(json!({"ok": true, "index": i, "variable": variable, "value": value}))
}

fn truth(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "show" | "visible" | "on" => Some(true),
        "" | "false" | "0" | "no" | "hide" | "hidden" | "off" => Some(false),
        _ => None,
    }
}

/// The place of a value in the file, for a message.
fn place_of(s: &StudioSession, set: usize, variable: &str) -> String {
    let state = &s.v5.automate;
    let name = state.data_sets.get(set).map(|d| d.name.as_str()).unwrap_or("?");
    let row = state.origin.rows.get(set).copied().unwrap_or(0);
    match state.origin.columns.get(variable) {
        Some(c) if row > 0 => format!("Row {row}, column {c} (data set \"{name}\", variable \"{variable}\")"),
        _ => format!("Data set \"{name}\", variable \"{variable}\""),
    }
}

/// A relative path starts at the folder of the data file, or at the folder of the document.
fn picture_path(s: &StudioSession, value: &str) -> PathBuf {
    let p = PathBuf::from(value.trim());
    if p.is_absolute() {
        return p;
    }
    let base = s.v5.automate.origin.folder.clone().or_else(|| s.path.as_deref().and_then(Path::parent).map(Path::to_path_buf));
    base.map_or(p.clone(), |b| b.join(&p))
}

/// Puts a picture into the box of a layer. The result is as large as the document.
fn place_picture(px: &Surface, area: (u32, u32), b: Box4, how: Placement) -> Surface {
    let (bw, bh) = (b.2.max(1), b.3.max(1));
    let (kx, ky) = (bw as f64 / px.w.max(1) as f64, bh as f64 / px.h.max(1) as f64);
    let (kx, ky) = match how.method {
        Method::Fit => (kx.min(ky), kx.min(ky)),
        Method::Fill => (kx.max(ky), kx.max(ky)),
        Method::AsIs => (1.0, 1.0),
        Method::Conform => (kx, ky),
    };
    let side = |v: u32, k: f64| ((v as f64 * k).round() as u32).clamp(1, 16384);
    let mut px = resize(px, side(px.w, kx), side(px.h, ky));
    let at = |start: i32, room: u32, size: u32, cell: u8| start + (room as i32 - size as i32) * cell as i32 / 2;
    let mut x = at(b.0, bw, px.w, how.align % 3);
    let mut y = at(b.1, bh, px.h, how.align / 3);
    if how.clip {
        let (cx, cy) = ((b.0 - x).max(0), (b.1 - y).max(0));
        let w = (px.w as i32 - cx).min(b.0 + bw as i32 - (x + cx));
        let h = (px.h as i32 - cy).min(b.1 + bh as i32 - (y + cy));
        if w > 0 && h > 0 {
            px = crop(&px, cx as u32, cy as u32, w as u32, h as u32);
            (x, y) = (x + cx, y + cy);
        }
    }
    let mut out = Surface::new(area.0, area.1, Rgba8::transparent());
    draw(&mut out, &px, x, y);
    out
}

/// Reads all values of one data set. The document does not change.
fn plan(s: &StudioSession, set: usize, warnings: &mut Vec<String>) -> Result<Vec<Change>, String> {
    let state = &s.v5.automate;
    let data = state.data_sets.get(set).ok_or("The data set does not exist")?;
    let mut out = Vec::new();
    let mut warn = |t: String| {
        if warnings.len() < MAX_WARNINGS && !warnings.contains(&t) {
            warnings.push(t);
        }
    };
    for v in state.variables.iter() {
        let Some(i) = s.doc.find_layer_index(v.layer) else {
            warn(format!("The layer of the variable \"{}\" does not exist now", v.name));
            continue;
        };
        let Some(value) = data.values.get(&v.name) else {
            warn(format!("The data set \"{}\" has no value for \"{}\"", data.name, v.name));
            continue;
        };
        match v.kind {
            VarKind::Visibility => {
                if truth(value).is_none() {
                    warn(format!("{}: \"{value}\" is not true or false, so the layer is hidden", place_of(s, set, &v.name)));
                }
                out.push(Change::Visible(i, truth(value).unwrap_or(false)));
            }
            VarKind::Text => {
                if s.type_specs.contains_key(&v.layer) {
                    out.push(Change::Text(i, value.clone()));
                } else {
                    warn(format!("The layer of the variable \"{}\" is not a type layer", v.name));
                }
            }
            VarKind::Pixels(how) => {
                if value.trim().is_empty() {
                    warn(format!("{}: no file name, so the picture stays", place_of(s, set, &v.name)));
                    continue;
                }
                let px = load(s, &picture_path(s, value)).map_err(|e| format!("{}: {e}", place_of(s, set, &v.name)))?;
                let now = layer_bounds(&s.doc, &s.doc.layers[i]);
                // The box of the first picture stays, also when the last picture was smaller.
                let template = state.placed.get(&v.layer).filter(|(_, result)| *result == now).map_or(now, |(t, _)| *t);
                let template = if template.2 == 0 || template.3 == 0 { (0, 0, s.doc.w, s.doc.h) } else { template };
                let new = place_picture(&px, (s.doc.w, s.doc.h), template, how);
                let b = new.opaque_bounds();
                out.push(Change::Pixels(i, new, template, (b.x as i32, b.y as i32, b.w, b.h)));
            }
        }
    }
    Ok(out)
}

fn commit(s: &mut StudioSession, changes: Vec<Change>) -> usize {
    let n = changes.len();
    for c in changes {
        match c {
            Change::Visible(i, v) => s.doc.layers[i].flags.visible = v,
            Change::Text(i, text) => {
                let id = s.doc.layers[i].id;
                if let Some(spec) = s.type_specs.get_mut(&id) {
                    spec.text = text;
                }
                s.rerasterize_type_layer(id);
            }
            Change::Pixels(i, px, template, result) => {
                let l = &mut s.doc.layers[i];
                l.pixels = px;
                l.has_pixels = true;
                (l.offset_x, l.offset_y) = (0, 0);
                let id = l.id;
                Arc::make_mut(&mut s.v5.automate.placed).insert(id, (template, result));
            }
        }
    }
    s.dirty = true;
    n
}

fn apply_index(s: &mut StudioSession, i: usize) -> Result<Value, String> {
    // Undo returns to the document before the preview.
    if !undo_preview(s) {
        end_preview(s);
    }
    let mut warnings = Vec::new();
    let changes = plan(s, i, &mut warnings)?;
    let name = s.v5.automate.data_sets[i].name.clone();
    s.push_history(format!("Data Set: {name}"));
    let changed = commit(s, changes);
    s.v5.automate.active_data_set = i;
    Ok(json!({"ok": true, "index": i, "name": name, "changed": changed, "warnings": warnings}))
}

fn apply(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let i = set_param(s, p)?;
    apply_index(s, i)
}

fn step(s: &mut StudioSession, by: i32) -> Result<Value, String> {
    let n = s.v5.automate.data_sets.len();
    if n == 0 {
        return Err("No Data Sets defined".into());
    }
    let i = (s.v5.automate.active_data_set as i64 + by as i64).rem_euclid(n as i64) as usize;
    apply_index(s, i)
}

/// The name of the undo step of a preview.
const PREVIEW_STEP: &str = "Preview Data Set";

/// Shows a data set as one undo step. [`leave_preview`] takes this step back.
fn preview(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let i = set_param(s, p)?;
    let mut warnings = Vec::new();
    if let Some(path) = text_param(p, "path")? {
        // The preview goes to a file, and the document does not change.
        let ext = super::output::extension(Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("png"))?;
        let mut target = Target::read(p, &ext)?;
        target.ext = ext;
        let out = render(s, i, &target, &mut warnings)?;
        let written = s.io.write(path, &out.bytes)?;
        return Ok(json!({"ok": true, "index": i, "path": written.display().to_string(), "width": out.w, "height": out.h, "warnings": warnings}));
    }
    if !undo_preview(s) {
        end_preview(s);
    }
    let changes = plan(s, i, &mut warnings)?;
    let layers = changes
        .iter()
        .map(|c| match c {
            Change::Visible(i, _) | Change::Text(i, _) | Change::Pixels(i, ..) => *i,
        })
        .collect::<HashSet<usize>>()
        .into_iter()
        .map(|i| {
            let l = &s.doc.layers[i];
            (l.clone(), s.type_specs.get(&l.id).cloned())
        })
        .collect();
    let (dirty, own_step, placed) = (s.dirty, s.v5.automate.depth == 0, s.v5.automate.placed.clone());
    s.push_history(PREVIEW_STEP);
    let changed = commit(s, changes);
    s.v5.automate.placed = placed;
    s.v5.automate.preview = Some(Arc::new(Preview { index: i, layers, dirty, own_step }));
    Ok(json!({"ok": true, "index": i, "name": s.v5.automate.data_sets[i].name, "changed": changed, "warnings": warnings, "preview": true}))
}

/// Returns to the document before the preview. The result is false without a preview.
pub fn end_preview(s: &mut StudioSession) -> bool {
    let Some(p) = s.v5.automate.preview.take() else { return false };
    for (layer, spec) in &p.layers {
        if s.doc.find_layer_index(layer.id).is_none() {
            continue;
        }
        if let Some(spec) = spec {
            // The type area also gets the old text back. The text is the name of a type layer.
            s.type_specs.insert(layer.id, spec.clone());
            s.rerasterize_type_layer(layer.id);
        }
        if let Some(i) = s.doc.find_layer_index(layer.id) {
            s.doc.layers[i] = layer.clone();
        }
    }
    true
}

/// Removes the undo step of the preview when it is the last step. Then the session is the same as
/// before the preview. The result is false when other steps came after it.
fn undo_preview(s: &mut StudioSession) -> bool {
    let Some(p) = s.v5.automate.preview.clone() else { return false };
    let last = p.own_step && s.v5.automate.depth == 0 && s.past.last().is_some_and(|e| e.label == PREVIEW_STEP);
    if !last || !s.undo() {
        return false;
    }
    s.future.clear();
    s.history_labels.truncate(s.past.len() + 1);
    s.dirty = p.dirty;
    true
}

/// Ends the preview, also before a save: the file must have the document and not the data set.
/// When other steps came after the preview, its end is an undo step too.
pub fn leave_preview(s: &mut StudioSession) -> bool {
    if undo_preview(s) {
        return true;
    }
    if s.v5.automate.preview.is_none() {
        return false;
    }
    s.push_history("End Data Set Preview");
    end_preview(s)
}

fn render(s: &mut StudioSession, set: usize, target: &Target, warnings: &mut Vec<String>) -> Result<super::output::Encoded, String> {
    without_change(s, |s| {
        end_preview(s);
        let changes = plan(s, set, warnings)?;
        commit(s, changes);
        encode(s, target)
    })
}

/// The file name of a data set without a pattern: lower case, and `_` for each space and sign, as
/// in older versions. Letters of other scripts stay. Older versions gave all such data sets the
/// same name.
fn default_name(name: &str) -> String {
    name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect()
}

fn export_all(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let count = s.v5.automate.data_sets.len();
    if count == 0 {
        return Err("No Data Sets defined".into());
    }
    let target = Target::read(p, "png")?;
    let pattern = text_param(p, "pattern")?.map(Pattern::parse_name).transpose()?;
    let dir = folder_param(s, p, "dir", "rattlecraft_datasets")?;
    // Old callers expect that a second run writes the same files again.
    let conflict = if p.has("conflict") { Conflict::read(p)? } else { Conflict::Overwrite };
    let from = p.u32("from", 0, 0..=count as u32 - 1)? as usize;
    let to = p.u32("to", count as u32 - 1, from as u32..=count as u32 - 1)? as usize;
    let go_on = p.bool("continueOnError", false)?;
    s.io.create_dir_all(&dir)?;
    let mut folder = Folder::new(&s.io, &dir, conflict)?;
    let (mut files, mut errors, mut warnings, mut skipped) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for i in from..=to {
        let result = render(s, i, &target, &mut warnings).and_then(|out| {
            let set = &s.v5.automate.data_sets[i];
            let stem = match &pattern {
                None => default_name(&set.name),
                Some(pattern) => {
                    let mut scope = SessionScope::new(s)
                        .with("set", Val::text(set.name.clone()))
                        .with("name", Val::text(set.name.clone()))
                        .with("index", Val::num((i + 1) as f64))
                        .with("count", Val::num(count as f64))
                        .with("width", Val::num(out.w))
                        .with("height", Val::num(out.h));
                    for (k, v) in &set.values {
                        scope.extra.set(format!("var.{k}"), Val::text(v.clone()));
                    }
                    pattern.file_name(&scope)?
                }
            };
            match folder.name(&stem, &target.ext) {
                Named::Write(path) => Ok((s.io.write(path, &out.bytes)?, true)),
                Named::Skip(path) => Ok((path, false)),
            }
        });
        match result {
            Ok((path, true)) => files.push(path.display().to_string()),
            Ok((path, false)) => skipped.push(path.display().to_string()),
            Err(e) if go_on => errors.push(json!({"index": i, "name": s.v5.automate.data_sets[i].name, "message": e})),
            Err(e) => return Err(format!("{e}. {} files were written before this data set.", files.len())),
        }
    }
    Ok(
        json!({"ok": errors.is_empty(), "count": files.len(), "files": files, "skipped": skipped, "errors": errors, "warnings": warnings, "dir": dir.display().to_string()}),
    )
}

/// Reads data sets from a table or from JSON.
fn read_sets(path: &Path, bytes: &[u8], p: &Params, variables: &HashSet<String>) -> Result<(Vec<DataSet>, Origin, Vec<String>), String> {
    let mut origin = Origin { folder: path.parent().map(Path::to_path_buf), ..Origin::default() };
    let (text, _, mut notes) = csv::decode(bytes, csv::Encoding::parse(p.str_or("encoding", "auto")?)?)?;
    let is_json = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"));
    if is_json {
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("The JSON file is not valid: {e}"))?;
        let list = v
            .as_array()
            .or_else(|| v.get("dataSets").and_then(Value::as_array))
            .ok_or("The JSON file must be a list of data sets, or an object with `dataSets`")?;
        if list.len() > csv::MAX_ROWS {
            return Err(format!("The file has more than {} data sets", csv::MAX_ROWS));
        }
        let mut sets = Vec::new();
        for (i, item) in list.iter().enumerate() {
            let o = item.as_object().ok_or_else(|| format!("Data set {} is not an object", i + 1))?;
            let values: &Map<String, Value> = o.get("values").and_then(Value::as_object).unwrap_or(o);
            let name = o.get("name").and_then(Value::as_str).map_or_else(|| format!("Data Set {}", i + 1), String::from);
            let own = std::ptr::eq(values, o);
            let mut out = BTreeMap::new();
            for (k, v) in values.iter().filter(|(k, _)| !(own && *k == "name" && !variables.contains("name"))) {
                out.insert(k.clone(), value_text(v).map_err(|e| format!("Data set {} (\"{name}\"), `{k}`: {e}", i + 1))?);
            }
            sets.push(DataSet { name, values: out });
            origin.rows.push(0);
        }
        return Ok((sets, origin, notes));
    }
    let mut separator = csv::separator(p.str_or("separator", "auto")?)?;
    if separator.is_none() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tsv")) {
        separator = Some('\t');
    }
    let (rows, _) = csv::parse(&text, separator)?;
    let mut rows = rows.into_iter();
    let head = rows.next().ok_or("The table is empty. The first row must have the variable names.")?;
    let names: Vec<String> = head.cells.iter().map(|c| c.trim().to_string()).collect();
    for (i, n) in names.iter().enumerate() {
        if n.is_empty() {
            return Err(format!("Row {}, column {}: the column has no name", head.row, i + 1));
        }
        if let Some(first) = names[..i].iter().position(|m| m == n) {
            return Err(format!("Row {}, column {}: the name \"{n}\" is already in column {}", head.row, i + 1, first + 1));
        }
        origin.columns.insert(n.clone(), i + 1);
    }
    // The names of the data sets come from a column that is not a variable.
    let wanted = text_param(p, "nameColumn")?;
    let name_column = match wanted {
        Some(w) => Some(names.iter().position(|n| n == w).ok_or_else(|| format!("The table has no column \"{w}\""))?),
        None => names
            .iter()
            .position(|n| !variables.contains(n) && matches!(n.to_lowercase().as_str(), "name" | "data set" | "dataset" | "set" | "data set name"))
            .or_else(|| (!variables.is_empty() && names.first().is_some_and(|n| !variables.contains(n))).then_some(0)),
    };
    let mut sets = Vec::new();
    for row in rows {
        if row.cells.len() != names.len() {
            return Err(format!("Row {} (line {}) has {} columns, but the first row has {}", row.row, row.line, row.cells.len(), names.len()));
        }
        let name =
            name_column.map(|c| row.cells[c].trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("Data Set {}", sets.len() + 1));
        let values = names
            .iter()
            .zip(row.cells)
            .enumerate()
            .filter(|(i, (n, _))| Some(*i) != name_column || variables.contains(*n))
            .map(|(_, (n, c))| (n.clone(), c))
            .collect();
        sets.push(DataSet { name, values });
        origin.rows.push(row.row);
    }
    if sets.is_empty() {
        notes.push("The table has only the row with the names".into());
    }
    Ok((sets, origin, notes))
}

fn import(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let path = PathBuf::from(text_param(p, "path")?.ok_or("Missing `path` of the CSV, TSV or JSON file")?);
    let full = s.io.resolve_read(&path)?;
    let bytes = s.io.read(&path)?;
    let known: HashSet<String> = s.v5.automate.variables.iter().map(|v| v.name.clone()).collect();
    let (sets, mut origin, mut warnings) = read_sets(&full, &bytes, p, &known)?;
    {
        let used: HashSet<&String> = sets.iter().flat_map(|d| d.values.keys()).collect();
        let mut unknown: Vec<&&String> = used.iter().filter(|n| !known.contains(**n)).collect();
        unknown.sort();
        if !unknown.is_empty() {
            warnings
                .push(format!("No variable has the name of these columns: {}", unknown.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", ")));
        }
        let mut missing: Vec<&String> = known.iter().filter(|n| !used.contains(n)).collect();
        missing.sort();
        if !missing.is_empty() && !sets.is_empty() {
            warnings
                .push(format!("The file has no column for these variables: {}", missing.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", ")));
        }
    }
    end_preview(s);
    let added = sets.len();
    let state = &mut s.v5.automate;
    if p.bool("replace", true)? {
        state.data_sets = Arc::new(sets);
        state.origin = Arc::new(origin);
        state.active_data_set = 0;
    } else {
        let mut rows = state.origin.rows.clone();
        rows.resize(state.data_sets.len(), 0);
        rows.append(&mut origin.rows);
        origin.rows = rows;
        state.origin = Arc::new(origin);
        Arc::make_mut(&mut state.data_sets).extend(sets);
    }
    s.dirty = true;
    let names: Vec<&str> = s.v5.automate.data_sets.iter().take(1000).map(|d| d.name.as_str()).collect();
    Ok(json!({"ok": true, "imported": added, "count": s.v5.automate.data_sets.len(), "names": names, "warnings": warnings}))
}

fn export_table(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let path = text_param(p, "path")?.map_or_else(|| s.io.default_output("data-sets.csv"), PathBuf::from);
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let state = &s.v5.automate;
    let mut names: Vec<String> = Vec::new();
    for n in state.variables.iter().map(|v| &v.name).chain(state.data_sets.iter().flat_map(|d| d.values.keys())) {
        if !names.contains(n) {
            names.push(n.clone());
        }
    }
    let bytes = if ext == "json" {
        let sets: Vec<Value> = state.data_sets.iter().map(|d| json!({"name": d.name, "values": d.values})).collect();
        serde_json::to_vec_pretty(&json!({"variables": state.variables.iter().map(Variable::to_json).collect::<Vec<_>>(), "dataSets": sets}))
            .map_err(|e| e.to_string())?
    } else {
        let title = if names.iter().any(|n| n == "name") { "data set name" } else { "name" };
        let mut rows = vec![std::iter::once(title.to_string()).chain(names.iter().cloned()).collect::<Vec<_>>()];
        rows.extend(
            state
                .data_sets
                .iter()
                .map(|d| std::iter::once(d.name.clone()).chain(names.iter().map(|n| d.values.get(n).cloned().unwrap_or_default())).collect()),
        );
        // The mark tells Excel that the text is UTF-8.
        let mut out = vec![0xef, 0xbb, 0xbf];
        out.extend(csv::write(&rows, if ext == "tsv" { '\t' } else { ',' }).into_bytes());
        out
    };
    let written = s.io.write(&path, &bytes)?;
    Ok(
        json!({"ok": true, "path": written.display().to_string(), "count": s.v5.automate.data_sets.len(), "columns": names.len(), "bytes": bytes.len()}),
    )
}

/// Finds mistakes in all data sets. The document does not change.
fn check(s: &mut StudioSession) -> Result<Value, String> {
    let state = &s.v5.automate;
    let mut problems: Vec<Value> = Vec::new();
    let mut total = 0usize;
    let mut add = |set: Option<usize>, variable: &str, message: String| {
        total += 1;
        if problems.len() < MAX_WARNINGS {
            let row = set.and_then(|i| state.origin.rows.get(i)).copied().filter(|r| *r > 0);
            problems.push(
                json!({"set": set, "variable": variable, "row": row, "column": row.and(state.origin.columns.get(variable)), "message": message}),
            );
        }
    };
    for v in state.variables.iter().filter(|v| s.doc.find_layer_index(v.layer).is_none()) {
        add(None, &v.name, format!("The layer of the variable \"{}\" does not exist now", v.name));
    }
    let mut folders: HashMap<PathBuf, Option<HashSet<std::ffi::OsString>>> = HashMap::new();
    for (i, d) in state.data_sets.iter().enumerate() {
        for v in state.variables.iter() {
            let Some(value) = d.values.get(&v.name) else {
                add(Some(i), &v.name, format!("The data set \"{}\" has no value for \"{}\"", d.name, v.name));
                continue;
            };
            let place = || place_of(s, i, &v.name);
            match v.kind {
                VarKind::Visibility if truth(value).is_none() => add(Some(i), &v.name, format!("{}: \"{value}\" is not true or false", place())),
                VarKind::Pixels(_) if value.trim().is_empty() => add(Some(i), &v.name, format!("{}: the file name is blank", place())),
                VarKind::Pixels(_) => {
                    let path = picture_path(s, value);
                    let folder = super::output::parent_of(&path);
                    let files = folders.entry(folder.clone()).or_insert_with(|| {
                        Some(
                            s.io.read_dir(if folder.as_os_str().is_empty() { Path::new(".") } else { &folder })
                                .ok()?
                                .iter()
                                .filter_map(|p| p.file_name().map(|n| n.to_os_string()))
                                .collect(),
                        )
                    });
                    if !files.as_ref().is_some_and(|f| path.file_name().is_some_and(|n| f.contains(n))) {
                        add(Some(i), &v.name, format!("{}: the file \"{}\" does not exist", place(), value.trim()));
                    }
                }
                _ => {}
            }
        }
    }
    let text: Vec<Value> = problems.iter().map(|p| p["message"].clone()).collect();
    Ok(
        json!({"ok": total == 0, "problems": total, "details": problems, "messages": text, "dataSets": state.data_sets.len(), "variables": state.variables.len()}),
    )
}

fn list(s: &mut StudioSession) -> Result<Value, String> {
    let state = &s.v5.automate;
    let variables: Vec<Value> = state
        .variables
        .iter()
        .map(|v| {
            let mut j = v.to_json();
            j["layerName"] = s.doc.find_layer_index(v.layer).map_or(Value::Null, |i| json!(s.layer_name(i)));
            j
        })
        .collect();
    let sets: Vec<Value> = state.data_sets.iter().take(1000).map(|d| json!({"name": d.name, "values": d.values})).collect();
    Ok(
        json!({"ok": true, "variables": variables, "dataSets": sets, "count": state.data_sets.len(), "active": state.active_data_set, "preview": state.preview.as_ref().map(|p| p.index)}),
    )
}

/// The variables and data sets for the project file.
pub fn to_json(state: &super::State) -> Value {
    json!({
        "variables": state.variables.iter().map(Variable::to_json).collect::<Vec<_>>(),
        "dataSets": state.data_sets.iter().map(|d| json!({"name": d.name, "values": d.values})).collect::<Vec<_>>(),
        "active": state.active_data_set,
        "rows": state.origin.rows,
        "columns": state.origin.columns,
        "placed": state.placed.iter().map(|(id, (a, b))| json!([id, [a.0, a.1, a.2, a.3], [b.0, b.1, b.2, b.3]])).collect::<Vec<_>>(),
    })
}

pub fn from_json(state: &mut super::State, v: &Value) -> Result<(), String> {
    let list = |key: &str| v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let variables = list("variables").iter().take(MAX_VARIABLES).map(Variable::from_json).collect::<Result<Vec<_>, _>>()?;
    let mut sets = Vec::new();
    for d in list("dataSets").iter().take(csv::MAX_ROWS) {
        let mut values = BTreeMap::new();
        for (k, v) in d.get("values").and_then(Value::as_object).into_iter().flatten() {
            values.insert(k.clone(), value_text(v)?);
        }
        sets.push(DataSet { name: d.get("name").and_then(Value::as_str).unwrap_or("Data Set").into(), values });
    }
    let mut origin = Origin::default();
    origin.rows = list("rows").iter().take(csv::MAX_ROWS).filter_map(Value::as_u64).map(|n| n as usize).collect();
    for (k, c) in v.get("columns").and_then(Value::as_object).into_iter().flatten() {
        origin.columns.insert(k.clone(), c.as_u64().unwrap_or(0) as usize);
    }
    let mut placed = HashMap::new();
    for item in list("placed").iter().take(MAX_VARIABLES) {
        let four = |i: usize| -> Option<Box4> {
            let n = |j: usize| item.get(i)?.get(j)?.as_i64();
            Some((i32::try_from(n(0)?).ok()?, i32::try_from(n(1)?).ok()?, u32::try_from(n(2)?).ok()?, u32::try_from(n(3)?).ok()?))
        };
        if let (Some(id), Some(a), Some(b)) = (item.get(0).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()), four(1), four(2)) {
            placed.insert(id, (a, b));
        }
    }
    state.active_data_set = (v.get("active").and_then(Value::as_u64).unwrap_or(0) as usize).min(sets.len().saturating_sub(1));
    state.variables = Arc::new(variables);
    state.data_sets = Arc::new(sets);
    state.origin = Arc::new(origin);
    state.placed = Arc::new(placed);
    Ok(())
}

/// Runs the import inside one undo step, for a caller that also applies the first data set.
pub fn import_and_apply(s: &mut StudioSession, params: &Value) -> Result<Value, String> {
    transaction(s, "Import Data Sets", |s| {
        let info = import(s, &Params(params))?;
        apply_index(s, 0)?;
        Ok(info)
    })
}
