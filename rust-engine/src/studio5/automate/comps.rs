//! Layer comps: stored states of the layers of one document.
//!
//! A comp stores the visibility, the position and the appearance of each layer by layer id. A
//! layer can move, get another name or go into a group, and the comp still finds it.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::expr::{Pattern, Val};
use super::model::check_name;
use super::output::{Conflict, Folder, Named, Target, encode, folder_param};
use super::player::without_change;
use super::scope::SessionScope;
use super::text_param;
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::LayerEffects;
use crate::session::StudioSession;
use crate::studio_pro3::ExtendedLayerStyle;
use crate::studio5::compositor::style::LayerStyle;
use crate::studio5::descriptor::{Descriptor, Item};
use crate::studio5::params::Params;

pub const MAX_COMPS: usize = 1000;

#[derive(Clone)]
pub struct Appearance {
    pub blend: BlendMode,
    pub opacity: u8,
    pub fill: u8,
    pub effects: LayerEffects,
    pub extended: Option<ExtendedLayerStyle>,
    pub style: Option<LayerStyle>,
}

#[derive(Clone)]
pub struct LayerState {
    /// The name when the comp was made, for a message about a missing layer.
    pub name: String,
    pub visible: bool,
    pub x: i32,
    pub y: i32,
    /// The position of the text in a type layer.
    pub text_at: Option<(i32, i32)>,
    pub look: Appearance,
    /// The comp inside a smart object. Only the number is stored.
    pub smart_comp: Option<u32>,
}

#[derive(Clone)]
pub struct Comp {
    pub id: u32,
    pub name: String,
    pub comment: String,
    pub visibility: bool,
    pub position: bool,
    pub appearance: bool,
    pub smart: bool,
    pub layers: BTreeMap<u32, LayerState>,
}

impl Comp {
    fn info(&self, index: usize, applied: Option<u32>) -> Value {
        json!({
            "index": index, "id": self.id, "name": self.name, "comment": self.comment, "visibility": self.visibility, "position": self.position,
            "appearance": self.appearance, "smartObjects": self.smart, "layers": self.layers.len(), "applied": applied == Some(self.id),
        })
    }
}

#[derive(Clone, Default)]
pub struct Comps {
    pub list: Vec<Comp>,
    pub applied: Option<u32>,
    /// The state of the document before the first comp.
    pub last_state: Option<Comp>,
}

fn capture(s: &StudioSession, smart: &BTreeMap<u32, LayerState>) -> BTreeMap<u32, LayerState> {
    s.doc
        .layers
        .iter()
        .map(|l| {
            let state = LayerState {
                name: String::from_utf8_lossy(&l.name).into_owned(),
                visible: l.flags.visible,
                x: l.offset_x,
                y: l.offset_y,
                text_at: s.type_specs.get(&l.id).map(|t| (t.x, t.y)),
                look: Appearance {
                    blend: l.blend,
                    opacity: l.opacity,
                    fill: l.fill_opacity,
                    effects: l.effects,
                    extended: s.ext_styles.get(&l.id).copied(),
                    style: s.v5.compositor.styles.get(&l.id).cloned(),
                },
                smart_comp: smart.get(&l.id).and_then(|o| o.smart_comp),
            };
            (l.id, state)
        })
        .collect()
}

/// The style type has no comparison, so the JSON form decides.
fn same_style(a: Option<&LayerStyle>, b: Option<&LayerStyle>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => serde_json::to_value(a).ok() == serde_json::to_value(b).ok(),
        _ => false,
    }
}

/// Puts the state of a comp into the document. The result has the warnings.
fn restore(s: &mut StudioSession, c: &Comp) -> (usize, Vec<String>) {
    let mut warnings: Vec<String> = c
        .layers
        .iter()
        .filter(|(id, _)| s.doc.find_layer_index(**id).is_none())
        .map(|(_, l)| format!("The layer \"{}\" of this comp does not exist now", l.name))
        .collect();
    let new = s.doc.layers.iter().filter(|l| !c.layers.contains_key(&l.id)).count();
    if new > 0 {
        warnings.push(format!("{new} layers are newer than this comp and did not change. Update the comp to include them."));
    }
    let mut changed = 0;
    for i in 0..s.doc.layers.len() {
        let id = s.doc.layers[i].id;
        let Some(state) = c.layers.get(&id) else { continue };
        let l = &mut s.doc.layers[i];
        let before = (l.flags.visible, l.offset_x, l.offset_y, l.blend, l.opacity, l.fill_opacity, l.effects);
        if c.visibility {
            l.flags.visible = state.visible;
        }
        if c.position {
            (l.offset_x, l.offset_y) = (state.x, state.y);
        }
        if c.appearance {
            l.blend = state.look.blend;
            l.opacity = state.look.opacity;
            l.fill_opacity = state.look.fill;
            l.effects = state.look.effects;
        }
        let mut different = before != (l.flags.visible, l.offset_x, l.offset_y, l.blend, l.opacity, l.fill_opacity, l.effects);
        if c.position {
            if let (Some((x, y)), Some(spec)) = (state.text_at, s.type_specs.get_mut(&id)) {
                if (spec.x, spec.y) != (x, y) {
                    (spec.x, spec.y) = (x, y);
                    s.rerasterize_type_layer(id);
                    different = true;
                }
            }
        }
        if c.appearance {
            match state.look.extended {
                Some(e) => s.ext_styles.insert(id, e),
                None => s.ext_styles.remove(&id),
            };
            let styles = &mut s.v5.compositor.styles;
            if !same_style(styles.get(&id), state.look.style.as_ref()) {
                different = true;
                match &state.look.style {
                    Some(st) => styles.insert(id, st.clone()),
                    None => styles.remove(&id),
                };
            }
        }
        changed += different as usize;
    }
    (changed, warnings)
}

pub fn dispatch(s: &mut StudioSession, id: &str, p: &Params) -> Option<Result<Value, String>> {
    Some(match id {
        "layer.comps.new" => new(s, p),
        "layer.comps.update" => update(s, p),
        "layer.comps.apply" => target(s, p).and_then(|i| apply(s, i)),
        "layer.comps.next" => step(s, 1),
        "layer.comps.previous" => step(s, -1),
        "layer.comps.restoreLast" => restore_last(s),
        "layer.comps.setOptions" => set_options(s, p),
        "layer.comps.delete" => delete(s, p),
        "layer.comps.duplicate" => duplicate(s, p),
        "layer.comps.move" => reorder(s, p),
        "layer.comps.setSmartObjectComp" => set_smart(s, p),
        "layer.comps.export" => export(s, p),
        "layer.comps.list" => Ok(list(s)),
        _ => return None,
    })
}

fn list(s: &StudioSession) -> Value {
    let c = &s.v5.automate.comps;
    let items: Vec<Value> = c
        .list
        .iter()
        .enumerate()
        .map(|(i, x)| {
            let mut v = x.info(i, c.applied);
            v["missingLayers"] =
                json!(x.layers.iter().filter(|(id, _)| s.doc.find_layer_index(**id).is_none()).map(|(_, l)| l.name.clone()).collect::<Vec<_>>());
            v
        })
        .collect();
    json!({"ok": true, "count": items.len(), "comps": items, "hasLastState": c.last_state.is_some()})
}

/// Finds a comp by `comp` (name), `id` or `index`. Without them this is the applied comp.
fn target(s: &StudioSession, p: &Params) -> Result<usize, String> {
    let c = &s.v5.automate.comps;
    if c.list.is_empty() {
        return Err("The document has no layer comp".into());
    }
    if let Some(n) = text_param(p, "comp")? {
        return c.list.iter().position(|x| x.name == n).ok_or_else(|| format!("No layer comp has the name \"{n}\""));
    }
    if p.has("id") {
        let id = p.u32("id", 0, 0..=u32::MAX)?;
        return c.list.iter().position(|x| x.id == id).ok_or_else(|| format!("No layer comp has the id {id}"));
    }
    let active = c.list.iter().position(|x| Some(x.id) == c.applied).unwrap_or(0);
    let i = p.u32("index", active as u32, 0..=u32::MAX)? as usize;
    if i < c.list.len() { Ok(i) } else { Err(format!("There is no layer comp {i}. The last one is {}.", c.list.len() - 1)) }
}

fn edit(s: &mut StudioSession) -> &mut Comps {
    s.dirty = true;
    Arc::make_mut(&mut s.v5.automate.comps)
}

fn answer(s: &StudioSession, i: usize) -> Value {
    let c = &s.v5.automate.comps;
    let mut v = c.list.get(i).map_or(json!({}), |x| x.info(i, c.applied));
    v["ok"] = json!(true);
    v["count"] = json!(c.list.len());
    v
}

fn new(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let c = &s.v5.automate.comps;
    if c.list.len() >= MAX_COMPS {
        return Err(format!("The document has {MAX_COMPS} layer comps. This is the limit."));
    }
    let id = c.list.iter().map(|x| x.id).max().unwrap_or(0).checked_add(1).ok_or("The document has no free number for a comp")?;
    let name = match text_param(p, "name")? {
        Some(n) => check_name(n)?,
        None => (1..).map(|i| format!("Layer Comp {i}")).find(|n| !c.list.iter().any(|x| x.name == *n)).unwrap_or_default(),
    };
    let comp = Comp {
        id,
        name,
        comment: comment(p)?.unwrap_or_default(),
        visibility: p.bool("visibility", true)?,
        position: p.bool("position", true)?,
        appearance: p.bool("appearance", true)?,
        smart: p.bool("smartObjects", false)?,
        layers: capture(s, &BTreeMap::new()),
    };
    let c = edit(s);
    // The new comp goes after the applied one, as the user sees it in the panel.
    let at = c.list.iter().position(|x| Some(x.id) == c.applied).map_or(c.list.len(), |i| i + 1);
    c.list.insert(at, comp);
    c.applied = Some(id);
    Ok(answer(s, at))
}

fn comment(p: &Params) -> Result<Option<String>, String> {
    let Some(t) = p.str("comment")? else { return Ok(None) };
    if t.chars().count() > 10_000 {
        return Err("The comment has more than 10000 characters".into());
    }
    Ok(Some(t.to_string()))
}

fn update(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let i = target(s, p)?;
    let layers = capture(s, &s.v5.automate.comps.list[i].layers);
    let c = edit(s);
    c.list[i].layers = layers;
    c.applied = Some(c.list[i].id);
    Ok(answer(s, i))
}

fn apply(s: &mut StudioSession, i: usize) -> Result<Value, String> {
    let comp = s.v5.automate.comps.list.get(i).cloned().ok_or("The layer comp does not exist")?;
    if s.v5.automate.comps.last_state.is_none() || s.v5.automate.comps.applied.is_none() {
        let layers = capture(s, &BTreeMap::new());
        let last = Comp {
            id: 0,
            name: "Last Document State".into(),
            comment: String::new(),
            visibility: true,
            position: true,
            appearance: true,
            smart: true,
            layers,
        };
        Arc::make_mut(&mut s.v5.automate.comps).last_state = Some(last);
    }
    s.push_history(format!("Layer Comp: {}", comp.name));
    let (changed, warnings) = restore(s, &comp);
    edit(s).applied = Some(comp.id);
    let mut v = answer(s, i);
    v["changedLayers"] = json!(changed);
    v["warnings"] = json!(warnings);
    Ok(v)
}

fn step(s: &mut StudioSession, by: i64) -> Result<Value, String> {
    let c = &s.v5.automate.comps;
    if c.list.is_empty() {
        return Err("The document has no layer comp".into());
    }
    let n = c.list.len() as i64;
    let i = match c.list.iter().position(|x| Some(x.id) == c.applied) {
        Some(i) => (i as i64 + by).rem_euclid(n),
        None => {
            if by > 0 {
                0
            } else {
                n - 1
            }
        }
    };
    apply(s, i as usize)
}

fn restore_last(s: &mut StudioSession) -> Result<Value, String> {
    let last = s.v5.automate.comps.last_state.clone().ok_or("No layer comp was applied, so there is no last document state")?;
    s.push_history("Last Document State");
    let (changed, warnings) = restore(s, &last);
    let c = edit(s);
    c.applied = None;
    c.last_state = None;
    Ok(json!({"ok": true, "changedLayers": changed, "warnings": warnings}))
}

fn set_options(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let i = target(s, p)?;
    let old = &s.v5.automate.comps.list[i];
    let name = match text_param(p, "name")? {
        Some(n) => check_name(n)?,
        None => old.name.clone(),
    };
    let comment = comment(p)?.unwrap_or_else(|| old.comment.clone());
    let (v, o, a, m) = (
        p.bool("visibility", old.visibility)?,
        p.bool("position", old.position)?,
        p.bool("appearance", old.appearance)?,
        p.bool("smartObjects", old.smart)?,
    );
    let c = &mut edit(s).list[i];
    (c.name, c.comment, c.visibility, c.position, c.appearance, c.smart) = (name, comment, v, o, a, m);
    Ok(answer(s, i))
}

fn delete(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let i = target(s, p)?;
    let c = edit(s);
    let gone = c.list.remove(i);
    if c.applied == Some(gone.id) {
        c.applied = None;
    }
    Ok(json!({"ok": true, "removed": gone.name, "count": s.v5.automate.comps.list.len()}))
}

fn duplicate(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let i = target(s, p)?;
    if s.v5.automate.comps.list.len() >= MAX_COMPS {
        return Err(format!("The document has {MAX_COMPS} layer comps. This is the limit."));
    }
    let c = edit(s);
    let id = c.list.iter().map(|x| x.id).max().unwrap_or(0).saturating_add(1);
    let mut copy = c.list[i].clone();
    copy.id = id;
    copy.name = format!("{} copy", copy.name).chars().take(255).collect();
    c.list.insert(i + 1, copy);
    Ok(answer(s, i + 1))
}

fn reorder(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let i = target(s, p)?;
    let last = s.v5.automate.comps.list.len() - 1;
    let to = p.u32("to", 0, 0..=last as u32)? as usize;
    let c = edit(s);
    let x = c.list.remove(i);
    c.list.insert(to, x);
    Ok(answer(s, to))
}

fn set_smart(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let i = target(s, p)?;
    let l = s.doc.layers.get(s.active_layer_idx()).ok_or("The document has no layer")?;
    if l.kind != crate::rt_core::doc::LayerKind::SmartObject && !s.smart_objects.contains_key(&l.id) {
        return Err("The active layer is not a smart object".into());
    }
    let id = l.id;
    let number = p.u32("smartComp", 0, 0..=u32::MAX)?;
    let c = &mut edit(s).list[i];
    let state = c.layers.get_mut(&id).ok_or("This comp is older than the layer. Update the comp first.")?;
    state.smart_comp = (number > 0).then_some(number);
    c.smart = true;
    let mut v = answer(s, i);
    v["layer"] = json!(id);
    v["smartComp"] = json!(number);
    Ok(v)
}

fn export(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let comps = s.v5.automate.comps.clone();
    if comps.list.is_empty() {
        return Err("The document has no layer comp".into());
    }
    let target_format = Target::read(p, "png")?;
    let pattern = Pattern::parse_name(text_param(p, "pattern")?.unwrap_or("{doc.name}_{index:04}_{name}"))?;
    let only = text_param(p, "comp")?;
    let list: Vec<(usize, &Comp)> = comps.list.iter().enumerate().filter(|(_, c)| only.is_none_or(|n| n == c.name)).collect();
    if list.is_empty() {
        return Err(format!("No layer comp has the name \"{}\"", only.unwrap_or_default()));
    }
    let dir = folder_param(s, p, "dir", "layer-comps")?;
    let mut folder = Folder::new(&s.io, &dir, Conflict::read(p)?)?;
    let (mut files, mut warnings) = (Vec::new(), Vec::new());
    for (i, c) in list {
        let out = without_change(s, |s| {
            warnings.extend(restore(s, c).1.into_iter().map(|w| format!("{}: {w}", c.name)));
            encode(s, &target_format)
        })?;
        let scope = SessionScope::new(s)
            .with("name", Val::text(c.name.clone()))
            .with("comment", Val::text(c.comment.clone()))
            .with("index", Val::num((i + 1) as f64))
            .with("count", Val::num(comps.list.len() as f64))
            .with("width", Val::num(out.w))
            .with("height", Val::num(out.h));
        let (path, written) = match folder.name(&pattern.file_name(&scope)?, &target_format.ext) {
            Named::Write(path) => (s.io.write(path, &out.bytes)?, true),
            Named::Skip(path) => (path, false),
        };
        files.push(json!({"path": path.display().to_string(), "comp": c.name, "width": out.w, "height": out.h, "bytes": out.bytes.len(), "written": written}));
    }
    Ok(json!({"ok": true, "count": files.len(), "dir": dir.display().to_string(), "files": files, "warnings": warnings}))
}

// ---------------------------------------------------------------------------------------------
// Project file
// ---------------------------------------------------------------------------------------------

trait Field: Sized {
    fn put(&self) -> Value;
    fn take(v: &Value) -> Option<Self>;
}

impl Field for bool {
    fn put(&self) -> Value {
        json!(self)
    }
    fn take(v: &Value) -> Option<Self> {
        v.as_bool()
    }
}

impl Field for u8 {
    fn put(&self) -> Value {
        json!(self)
    }
    fn take(v: &Value) -> Option<Self> {
        u8::try_from(v.as_u64()?).ok()
    }
}

impl Field for i16 {
    fn put(&self) -> Value {
        json!(self)
    }
    fn take(v: &Value) -> Option<Self> {
        i16::try_from(v.as_i64()?).ok()
    }
}

impl Field for Rgba8 {
    fn put(&self) -> Value {
        json!([self.r, self.g, self.b, self.a])
    }
    fn take(v: &Value) -> Option<Self> {
        crate::studio5::params::parse_color(v)
    }
}

/// Makes a function that writes the fields of a struct and one that reads them. A missing field
/// keeps its default value.
macro_rules! record {
    ($put:ident, $take:ident, $type:ty, $default:expr; $($field:ident),+ $(,)?) => {
        fn $put(v: &$type) -> Value {
            let mut o = Map::new();
            $(o.insert(stringify!($field).into(), v.$field.put());)+
            Value::Object(o)
        }
        fn $take(v: &Value) -> $type {
            let mut out: $type = $default;
            $(if let Some(x) = v.get(stringify!($field)).and_then(Field::take) { out.$field = x; })+
            out
        }
    };
}

record!(put_effects, take_effects, LayerEffects, LayerEffects::none();
    effects_enabled, drop_shadow_on, drop_shadow_color, drop_shadow_opacity, drop_shadow_dx, drop_shadow_dy, drop_shadow_blur, outer_glow_on,
    outer_glow_color, outer_glow_opacity, outer_glow_radius, stroke_on, stroke_color, stroke_width, color_overlay_on, color_overlay_color,
    color_overlay_opacity);
record!(put_extended, take_extended, ExtendedLayerStyle, ExtendedLayerStyle::default();
    inner_shadow_on, inner_shadow_color, inner_shadow_opacity, inner_glow_on, inner_glow_color, inner_glow_opacity, satin_on, satin_opacity,
    gradient_overlay_on, grad_start, grad_end, grad_opacity, pattern_overlay_on, pat_opacity, bevel_on, bevel_depth, blend_if_this_lo,
    blend_if_this_hi, blend_if_under_lo, blend_if_under_hi);

fn comp_json(c: &Comp) -> Value {
    let layers: Vec<Value> = c
        .layers
        .iter()
        .map(|(id, l)| {
            json!({
                "id": id, "name": l.name, "visible": l.visible, "x": l.x, "y": l.y, "text": l.text_at.map(|(x, y)| [x, y]), "smartComp": l.smart_comp,
                "blend": crate::studio5::blend::name(l.look.blend), "opacity": l.look.opacity, "fill": l.look.fill, "effects": put_effects(&l.look.effects),
                "extended": l.look.extended.as_ref().map(put_extended), "style": l.look.style.as_ref().and_then(|s| serde_json::to_value(s).ok()),
            })
        })
        .collect();
    json!({"id": c.id, "name": c.name, "comment": c.comment, "visibility": c.visibility, "position": c.position, "appearance": c.appearance, "smart": c.smart, "layers": layers})
}

fn comp_from(v: &Value) -> Result<Comp, String> {
    let p = Params(v);
    let any = i32::MIN..=i32::MAX;
    let mut layers = BTreeMap::new();
    for l in p.array("layers")?.unwrap_or_default() {
        let q = Params(l);
        let text_at = match q.array("text")? {
            Some([x, y]) => {
                Some((x.as_i64().and_then(|n| i32::try_from(n).ok()).unwrap_or(0), y.as_i64().and_then(|n| i32::try_from(n).ok()).unwrap_or(0)))
            }
            _ => None,
        };
        let look = Appearance {
            blend: crate::studio5::blend::from_name(q.str_or("blend", "Normal")?).unwrap_or(BlendMode::Normal),
            opacity: q.u32("opacity", 255, 0..=255)? as u8,
            fill: q.u32("fill", 255, 0..=255)? as u8,
            effects: q.get("effects").map_or_else(LayerEffects::none, take_effects),
            extended: q.get("extended").map(take_extended),
            style: q.get("style").map(|s| serde_json::from_value(s.clone())).transpose().map_err(|e| format!("A layer style is not valid: {e}"))?,
        };
        let state = LayerState {
            name: q.str_or("name", "")?.to_string(),
            visible: q.bool("visible", true)?,
            x: q.i32("x", 0, any.clone())?,
            y: q.i32("y", 0, any.clone())?,
            text_at,
            look,
            smart_comp: q.get("smartComp").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()),
        };
        layers.insert(q.u32("id", 0, 0..=u32::MAX)?, state);
    }
    Ok(Comp {
        id: p.u32("id", 0, 0..=u32::MAX)?,
        name: p.str_or("name", "Layer Comp")?.to_string(),
        comment: p.str_or("comment", "")?.to_string(),
        visibility: p.bool("visibility", true)?,
        position: p.bool("position", true)?,
        appearance: p.bool("appearance", true)?,
        smart: p.bool("smart", false)?,
        layers,
    })
}

pub fn to_json(c: &Comps) -> Value {
    json!({"comps": c.list.iter().map(comp_json).collect::<Vec<_>>(), "applied": c.applied, "lastState": c.last_state.as_ref().map(comp_json)})
}

pub fn from_json(v: &Value) -> Result<Comps, String> {
    let p = Params(v);
    Ok(Comps {
        list: p.array("comps")?.unwrap_or_default().iter().take(MAX_COMPS).map(comp_from).collect::<Result<_, _>>()?,
        applied: p.get("applied").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()),
        last_state: p.get("lastState").map(comp_from).transpose()?,
    })
}

// ---------------------------------------------------------------------------------------------
// Photoshop files
// ---------------------------------------------------------------------------------------------

/// The data of a comp in the image resource 1065 of a PSD file.
#[derive(Clone, Debug, PartialEq)]
pub struct PsdComp {
    pub id: i32,
    pub name: String,
    pub comment: String,
    /// Bit 0 is the visibility, bit 1 the position and bit 2 the appearance.
    pub captured: i32,
}

/// The image resource 1065: a descriptor with its version. `None` without comps.
pub fn psd_resource(c: &Comps) -> Option<Vec<u8>> {
    if c.list.is_empty() {
        return None;
    }
    let items = c
        .list
        .iter()
        .map(|x| {
            let captured = x.visibility as i32 | (x.position as i32) << 1 | (x.appearance as i32) << 2;
            let mut d = Descriptor::new("Comp")
                .with("Nm  ", Item::Text(x.name.clone()))
                .with("compID", Item::Int(x.id as i32))
                .with("capturedInfo", Item::Int(captured));
            if !x.comment.is_empty() {
                d = d.with("comment", Item::Text(x.comment.clone()));
            }
            Item::Descriptor(d)
        })
        .collect();
    let mut d = Descriptor::new("CompList").with("list", Item::List(items));
    if let Some(id) = c.applied {
        d = d.with("lastAppliedComp", Item::Int(id as i32));
    }
    let mut out = Vec::new();
    d.write_versioned(&mut out);
    Some(out)
}

/// Reads the image resource 1065. The result has the comps and the id of the applied one.
pub fn read_psd_resource(data: &[u8]) -> Result<(Vec<PsdComp>, Option<i32>), String> {
    let (d, _) = Descriptor::parse_versioned(data)?;
    let mut out = Vec::new();
    for item in d.list("list").unwrap_or_default().iter().take(MAX_COMPS) {
        let Item::Descriptor(c) = item else { continue };
        out.push(PsdComp {
            id: c.number("compID").unwrap_or(0.0) as i32,
            name: c.text("Nm  ").unwrap_or("Layer Comp").to_string(),
            comment: c.text("comment").unwrap_or_default().to_string(),
            captured: c.number("capturedInfo").unwrap_or(1.0) as i32,
        });
    }
    Ok((out, d.number("lastAppliedComp").map(|n| n as i32)))
}

/// The `cmls` data of one layer, for its metadata block `shmd`.
pub fn psd_layer_data(c: &Comps, layer: u32) -> Option<Vec<u8>> {
    let settings: Vec<Item> = c
        .list
        .iter()
        .filter_map(|x| {
            let l = x.layers.get(&layer)?;
            let mut d = Descriptor::new("null");
            if x.visibility {
                d = d.with("enab", Item::Bool(l.visible));
            }
            if x.position {
                d = d.with("Ofst", Item::Descriptor(Descriptor::new("Pnt ").with("Hrzn", Item::Int(l.x)).with("Vrtc", Item::Int(l.y))));
            }
            Some(Item::Descriptor(d.with("compList", Item::List(vec![Item::Int(x.id as i32)]))))
        })
        .collect();
    if settings.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    Descriptor::new("null").with("LyrI", Item::Int(layer as i32)).with("layerSettings", Item::List(settings)).write_versioned(&mut out);
    Some(out)
}
