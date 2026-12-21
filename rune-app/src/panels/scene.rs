//! The 3D panel: objects, material, light and paint of the active 3D layer.
//!
//! All changes go through the `scene3d.*` commands, and the panel reads the scene as the JSON of `scene3d.info`. While a
//! control moves, only a small picture is rendered ([`live`]). The command runs one time, at the end of the gesture.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use rune::time::Instant;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::doc::Layer;
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::scene3d::commands as engine;
use rattlecraft_engine::studio5::scene3d::paint::{self, Brush};
use rattlecraft_engine::studio5::scene3d::unwrap;
use rune::{Drag, El, LineCap, Phase, Pixels, Shape, Tx, canvas, col, el, row, text};
use serde_json::{Value, json};

use super::W;
use super::ai::{Control, Kind, specs, text_field, words};
use crate::app::AppState;
use crate::commands;
use crate::dialogs::color_picker;
use crate::render;
use crate::tools::{Tool, handles};
use crate::ui::tokens::*;
use crate::ui::{Button, Edit, Look, Num, Ui, icons, measure};

const TABS: [&str; 4] = ["Scene", "Material", "Light", "Paint"];
/// The longer side of the picture that is rendered while a control moves.
const LIVE_SIDE: u32 = 420;
/// The channels that a person can paint, with the name of the map in the engine.
pub const CHANNELS: [(&str, &str); 6] =
    [("Color", "baseColor"), ("Roughness", "roughness"), ("Metal", "metallic"), ("Height", "height"), ("Emission", "emissive"), ("Opacity", "opacity")];
const TEXTURE_SIZES: [u32; 4] = [512, 1024, 2048, 4096];

#[derive(Default)]
pub struct State {
    pub tab: usize,
    /// The selected object and the selected light.
    pub node: Option<u32>,
    pub light: Option<u32>,
    /// The list of shapes is open.
    adding: bool,
    pub paint: Paint,
    live: Option<Live>,
    cache: RefCell<Option<Cache>>,
    ball: RefCell<Option<(String, Pixels)>>,
}

pub struct Paint {
    /// The place in [`CHANNELS`].
    pub channel: usize,
    /// The place in [`TEXTURE_SIZES`].
    size: usize,
    /// Diameter in pixels of the document.
    pub brush: f32,
    /// These values go from 0 to 1.
    pub hardness: f32,
    pub opacity: f32,
    pub flow: f32,
    /// The value for channels without a color.
    pub level: f32,
    /// Shows the material below the paint again.
    erase: bool,
    /// Paint does not go to other objects.
    only: bool,
    /// The settings for new texture positions.
    method: usize,
    angle: f32,
    margin: f32,
}

impl Default for Paint {
    fn default() -> Self {
        Paint {
            channel: 0,
            size: 1,
            brush: 60.0,
            hardness: 0.5,
            opacity: 1.0,
            flow: 1.0,
            level: 0.2,
            erase: false,
            only: false,
            method: 0,
            angle: 50.0,
            margin: 1.0,
        }
    }
}

impl Paint {
    /// The channel has a color. The other channels have one value.
    pub fn has_color(&self) -> bool {
        matches!(CHANNELS.get(self.channel), Some((_, "baseColor" | "emissive")))
    }
}

struct Cache {
    key: (usize, u64, u32),
    info: Option<Rc<Value>>,
    /// The boxes of objects, by id.
    boxes: Vec<(u32, Option<[[f32; 3]; 2]>)>,
}

/// The state while a control or the tool changes the scene.
struct Live {
    layer: u32,
    /// The pixels of the layer before the change.
    pixels: Surface,
    info: Rc<Value>,
    at: Instant,
    took: Duration,
}

// ---- Reading the scene ----

/// True if the engine has 3D layers.
pub fn available() -> bool {
    commands::exists("scene3d.info")
}

/// A session with only the 3D layer, at most `side` pixels large. It shares the scene, so it is made fast. The layers that
/// are textures of the scene are in it too, if `textures` names them.
fn small(s: &StudioSession, layer: u32, side: u32, textures: &[u32]) -> Option<StudioSession> {
    let l = s.doc.layers.get(s.doc.find_layer_index(layer)?)?;
    let (w, h) = (l.pixels.w.max(1), l.pixels.h.max(1));
    let k = (side as f32 / w.max(h) as f32).min(1.0);
    let size = |v: u32| ((v as f32 * k).round() as u32).max(1);
    let (w, h) = (size(w), size(h));
    let mut out = StudioSession::new_blank("3D", w, h, Rgba8::transparent());
    out.v5.scene3d = s.v5.scene3d.clone();
    out.doc.layers.clear();
    for id in textures.iter().filter(|id| **id != layer) {
        if let Some(t) = s.doc.find_layer_index(*id).and_then(|i| s.doc.layers.get(i)) {
            out.doc.layers.push(t.clone());
        }
    }
    let mut copy = Layer::new_raster(layer, b"3D", w, h, Rgba8::transparent());
    copy.has_pixels = true;
    out.doc.layers.push(copy);
    Some(out)
}

/// The ids of the document layers that the materials use as images.
fn texture_layers(info: &Value) -> Vec<u32> {
    fn walk(v: &Value, out: &mut Vec<u32>) {
        match v {
            Value::Object(m) => {
                for (k, x) in m {
                    match x.as_u64() {
                        Some(id) if k == "layer" => out.push(id as u32),
                        _ => walk(x, out),
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(&info["materials"], &mut out);
    walk(&info["environment"], &mut out);
    out.sort_unstable();
    out.dedup();
    out
}

fn with_cache<R>(s: &AppState, f: impl FnOnce(&mut Cache) -> R) -> Option<R> {
    if !available() {
        return None;
    }
    let layer = s.active_layer_id()?;
    let key = (s.active, s.revision, layer);
    let mut cache = s.panels.scene.cache.try_borrow_mut().ok()?;
    if cache.as_ref().is_none_or(|c| c.key != key) {
        let info = small(s.session(), layer, 1, &[]).and_then(|mut m| m.dispatch("scene3d.info", &json!({"layer": layer})).ok());
        *cache = Some(Cache { key, info: info.map(Rc::new), boxes: Vec::new() });
    }
    cache.as_mut().map(f)
}

/// The scene of the active layer, if it is a 3D layer.
pub fn info(s: &AppState) -> Option<Rc<Value>> {
    match &s.panels.scene.live {
        Some(l) if Some(l.layer) == s.active_layer_id() => Some(l.info.clone()),
        _ => with_cache(s, |c| c.info.clone())?,
    }
}

fn nodes(info: &Value) -> &[Value] {
    info["nodes"].as_array().map_or(&[], Vec::as_slice)
}

fn id_of(n: &Value) -> u32 {
    n["id"].as_u64().unwrap_or(0) as u32
}

fn is(n: &Value, kind: &str) -> bool {
    n["kind"] == kind
}

pub fn num(v: &Value) -> f32 {
    v.as_f64().unwrap_or(0.0) as f32
}

pub fn vec3(v: &Value) -> [f32; 3] {
    [num(&v[0]), num(&v[1]), num(&v[2])]
}

fn color_of(v: &Value) -> Rgba8 {
    let c = |i: usize| v[i].as_u64().unwrap_or(0).min(255) as u8;
    Rgba8::new(c(0), c(1), c(2), 255)
}

/// The selected object. Without a selection, it is the last mesh.
pub fn selected<'a>(s: &AppState, info: &'a Value) -> Option<&'a Value> {
    let all = nodes(info);
    let chosen = s.panels.scene.node.and_then(|id| all.iter().find(|n| id_of(n) == id && !is(n, "light")));
    chosen.or_else(|| all.iter().rev().find(|n| is(n, "mesh")))
}

fn selected_light<'a>(s: &AppState, info: &'a Value) -> Option<&'a Value> {
    let all = nodes(info);
    let chosen = s.panels.scene.light.and_then(|id| all.iter().find(|n| id_of(n) == id && is(n, "light")));
    chosen.or_else(|| all.iter().find(|n| is(n, "light")))
}

/// The box around one object in the space of the scene. The engine gives the box of the complete scene, so a small copy of
/// the scene without the other objects is measured.
pub fn bounds(s: &AppState, node: u32) -> Option<[[f32; 3]; 2]> {
    let info = info(s)?;
    let layer = s.active_layer_id()?;
    let known = with_cache(s, |c| c.boxes.iter().find(|b| b.0 == node).map(|b| b.1))?;
    // While the object moves, the measured box is the one from before the gesture.
    let place = |v: &Value| nodes(v).iter().find(|n| id_of(n) == node).map(|n| vec3(&n["position"]));
    let old = with_cache(s, |c| c.info.clone()).flatten().and_then(|v| place(&v));
    let moved = match (place(&info), old) {
        (Some(a), Some(b)) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]],
        _ => [0.0; 3],
    };
    let shift = |b: [[f32; 3]; 2]| b.map(|p| [p[0] + moved[0], p[1] + moved[1], p[2] + moved[2]]);
    if let Some(b) = known {
        return b.map(shift);
    }
    // The object, all objects below it, and its parents stay.
    let all = nodes(&info);
    let parent = |id: u32| all.iter().find(|n| id_of(n) == id).and_then(|n| n["parent"].as_u64()).map(|p| p as u32);
    let chain = |mut id: u32| {
        let mut out = vec![id];
        while let Some(p) = parent(id).filter(|p| !out.contains(p)) {
            out.push(p);
            id = p;
        }
        out
    };
    let keep = chain(node);
    let result = small(s.session(), layer, 1, &[]).and_then(|mut m| {
        let _ = m.dispatch("scene3d.renderSettings", &json!({"layer": layer, "shadows": "off", "occlusion": 0.0, "samples": "1"}));
        for n in all.iter().filter(|n| is(n, "mesh")) {
            let id = id_of(n);
            if !keep.contains(&id) && !chain(id).contains(&node) {
                m.dispatch("scene3d.setNode", &json!({"layer": layer, "node": id, "visible": false})).ok()?;
            }
        }
        let v = m.dispatch("scene3d.info", &json!({"layer": layer})).ok()?;
        v["bounds"].is_object().then(|| [vec3(&v["bounds"]["min"]), vec3(&v["bounds"]["max"])])
    });
    with_cache(s, |c| c.boxes.push((node, result)));
    result.map(shift)
}

// ---- Changing the scene ----

/// One phase of a change of the scene. The person sees a small picture until the end of the gesture.
pub fn live(st: &mut AppState, id: &str, params: &Value, phase: Edit) {
    match phase {
        Edit::Begin => {
            live_cancel(st);
        }
        Edit::Change => show_live(st, id, params),
        Edit::End => {
            live_cancel(st);
            st.apply(id, params);
        }
    }
}

/// Puts back the picture from before the gesture. The result tells if there was one.
pub fn live_cancel(st: &mut AppState) -> bool {
    let Some(l) = st.panels.scene.live.take() else { return false };
    let doc = &mut st.session_mut().doc;
    if let Some(i) = doc.find_layer_index(l.layer) {
        doc.layers[i].pixels = l.pixels;
    }
    st.touch();
    true
}

fn show_live(st: &mut AppState, id: &str, params: &Value) {
    let Some(layer) = st.active_layer_id() else { return };
    // A slow scene shows fewer pictures, so that the pointer does not wait.
    if st.panels.scene.live.as_ref().is_some_and(|l| l.took > Duration::from_millis(80) && l.at.elapsed() < l.took * 2) {
        return;
    }
    let started = Instant::now();
    let Some(base) = info(st) else { return };
    let Some(mut m) = small(st.session(), layer, LIVE_SIDE, &texture_layers(&base)) else { return };
    let mut p = params.clone();
    p["layer"] = json!(layer);
    // The command reports an error at the end of the gesture.
    if m.dispatch(id, &p).is_err() {
        return;
    }
    let info = m.dispatch("scene3d.info", &json!({"layer": layer})).map_or(base, Rc::new);
    show_picture(st, layer, &m, info, started);
}

/// Shows the 3D layer of a small session in place of the pixels of the layer.
fn show_picture(st: &mut AppState, layer: u32, m: &StudioSession, info: Rc<Value>, started: Instant) {
    if let Some(from) = m.doc.find_layer_index(layer) {
        show_surface(st, layer, &m.doc.layers[from].pixels, info, started);
    }
}

fn show_surface(st: &mut AppState, layer: u32, picture: &Surface, info: Rc<Value>, started: Instant) {
    let doc = &mut st.session_mut().doc;
    let Some(to) = doc.find_layer_index(layer) else { return };
    let big = enlarge(picture, &doc.layers[to].pixels);
    let old = std::mem::replace(&mut doc.layers[to].pixels, big);
    let now = Instant::now();
    match &mut st.panels.scene.live {
        Some(l) => (l.info, l.at, l.took) = (info, now, now - started),
        none => *none = Some(Live { layer, pixels: old, info, at: now, took: now - started }),
    }
    st.touch();
}

/// Scales a picture to the size of another one with a linear filter.
pub fn enlarge(small: &Surface, like: &Surface) -> Surface {
    let mut out = like.clone();
    if small.w == 0 || small.h == 0 || out.w == 0 || out.h == 0 {
        return out;
    }
    let (w, h) = (out.w as usize, out.h as usize);
    let (sw, sh) = (small.w as usize, small.h as usize);
    let place = |i: usize, n: usize, sn: usize| {
        let p = ((i as f32 + 0.5) * sn as f32 / n as f32 - 0.5).clamp(0.0, sn as f32 - 1.0);
        let a = p as usize;
        (a, (a + 1).min(sn - 1), ((p - a as f32) * 256.0) as u32)
    };
    let columns: Vec<_> = (0..w).map(|x| place(x, w, sw)).collect();
    for y in 0..h {
        let (y0, y1, fy) = place(y, h, sh);
        let line = &mut out.data[y * w * 4..(y + 1) * w * 4];
        for (px, (x0, x1, fx)) in line.chunks_exact_mut(4).zip(&columns) {
            for (c, v) in px.iter_mut().enumerate() {
                let at = |x: usize, y: usize| small.data[(y * sw + x) * 4 + c] as u32;
                let top = at(*x0, y0) * (256 - fx) + at(*x1, y0) * fx;
                let bottom = at(*x0, y1) * (256 - fx) + at(*x1, y1) * fx;
                *v = ((top * (256 - fy) + bottom * fy + (1 << 15)) >> 16) as u8;
            }
        }
    }
    out
}

/// A setter for one value of a command. `old` is the value before the gesture, so that a stopped gesture runs no command.
pub fn setter(id: &'static str, base: Value, key: &'static str, old: f32) -> impl Fn(&mut AppState, f32, Edit) + Clone + 'static {
    move |st, v, e| {
        if e == Edit::End && (v - old).abs() < 1e-6 {
            live_cancel(st);
            return;
        }
        let mut p = base.clone();
        p[key] = json!(v);
        live(st, id, &p, e);
    }
}

fn once(st: &mut AppState, id: &str, base: &Value, key: &str, v: Value) -> Option<Value> {
    let mut p = base.clone();
    p[key] = v;
    live_cancel(st);
    st.apply(id, &p)
}

fn add_shape(st: &mut AppState, shape: &str) {
    st.panels.scene.adding = false;
    if let Some(v) = st.apply("scene3d.addPrimitive", &json!({"shape": shape})) {
        st.panels.scene.node = v["node"].as_u64().map(|n| n as u32);
        st.set_tool(Tool::Scene);
    }
}

fn import(st: &mut AppState, tx: &mut Tx) {
    st.pick_file(|st, path| {
        if let Some(v) = st.apply("scene3d.import", &json!({"path": path.display().to_string()})) {
            st.panels.scene.node = v["node"].as_u64().map(|n| n as u32);
            let count = v["triangles"].as_u64().unwrap_or(0);
            st.info(format!("Imported a model with {count} triangles."));
        }
    });
    st.flush(tx);
}

/// Makes a normal pixel layer from the picture of the 3D layer.
pub fn render_to_layer(st: &mut AppState) {
    let Some(l) = st.active_layer().filter(|l| l.has_pixels) else { return };
    let mut copy = Layer::new_raster(0, format!("{} render", String::from_utf8_lossy(&l.name)).as_bytes(), 1, 1, Rgba8::transparent());
    copy.pixels = l.pixels.clone();
    copy.has_pixels = true;
    (copy.offset_x, copy.offset_y) = (l.offset_x, l.offset_y);
    st.edit_once("Render 3D to Layer", |s| {
        s.doc.add_layer(copy);
        s.dirty = true;
    });
    st.info("Made a pixel layer from the 3D picture.");
}

// ---- The panel ----

pub fn header(ui: &Ui) -> Option<El> {
    if !available() {
        return None;
    }
    let on = info(ui.s).is_some();
    let update = ui.icon_btn_sm("scene-render", &icons::CAMERA, "Render again in full quality", Look::enabled(on));
    Some(
        row()
            .gap(2.0)
            .child(ui.icon_btn_sm("scene-import", &icons::IMPORT, "Import a 3D model (OBJ, STL, PLY, glTF, GLB)", Look::Idle).on_press(|st: &mut AppState, tx: &mut Tx| import(st, tx)))
            .child(ui.icon_btn_sm("scene-add", &icons::PLUS, "Add a shape", Look::on(ui.s.panels.scene.adding)).on_press(|st: &mut AppState| {
                let a = &mut st.panels.scene.adding;
                *a = !*a;
            }))
            .child(if on { update.on_press(|st: &mut AppState| drop(st.apply("scene3d.refresh", &json!({})))) } else { update }),
    )
}

/// All shapes as buttons in three columns.
fn shapes(ui: &Ui) -> El {
    let w = (W - 8.0) / 3.0;
    let mut out = col().w(W).gap(4.0).child(ui.section("Add a shape"));
    for line in options("scene3d.addPrimitive", "shape").chunks(3) {
        let mut r = row().w(W).gap(4.0);
        for name in line {
            let shape = name.clone();
            r = r.child(
                row()
                    .key(format!("scene-shape-{name}"))
                    .role("button")
                    .w(w)
                    .h(size::BUTTON_H)
                    .radius(size::R_BUTTON)
                    .center()
                    .fill(ui.t.control)
                    .hover(ui.t.control_hover)
                    .hit()
                    .on_press(move |st: &mut AppState| add_shape(st, &shape))
                    .child(text(words(name)).font(TY).color(ui.t.text)),
            );
        }
        out = out.child(r);
    }
    out.child(ui.gap(8.0))
}

pub fn view(ui: &Ui) -> El {
    if !available() {
        return ui.empty("3D", "This version of the engine has no 3D layers.", None);
    }
    let state = &ui.s.panels.scene;
    let mut out = col().w(W);
    if state.adding {
        out = out.child(shapes(ui));
    }
    let Some(info) = info(ui.s) else {
        if state.adding {
            return out;
        }
        let action = row()
            .gap(8.0)
            .child(ui.btn("scene-first", "Add a shape", Button::Primary).on_press(|st: &mut AppState| st.panels.scene.adding = true))
            .child(ui.btn("scene-first-file", "Import model", Button::Secondary).on_press(|st: &mut AppState, tx: &mut Tx| import(st, tx)));
        return out.child(ui.empty("No 3D layer is active", "Add a shape, import a model, or select a 3D layer to change its objects, materials and lights.", Some(action)));
    };
    out = out.child(ui.segmented("scene-tab", &TABS, state.tab.min(3), W, |st, i| st.panels.scene.tab = i)).child(ui.gap(12.0));
    out.child(match state.tab {
        0 => scene_tab(ui, &info),
        1 => material_tab(ui, &info),
        2 => light_tab(ui, &info),
        _ => paint_tab(ui, &info),
    })
}

/// The options of a choice parameter, as the engine names them.
fn options(id: &str, key: &str) -> Vec<String> {
    let spec = specs(id).iter().map(Control::from).find(|c| c.key == key);
    match spec.map(|c| c.kind) {
        Some(Kind::Choice { options, .. }) => options,
        _ => Vec::new(),
    }
}

/// A row with a name and a list of options.
fn choice(ui: &Ui, name: &str, id: &'static str, base: Value, key: &'static str, now: &str) -> El {
    let ids = options(id, key);
    let at = ids.iter().position(|o| o == now);
    let labels: Vec<String> = ids.iter().map(|o| words(o)).collect();
    col().w(W).gap(4.0).child(ui.label2(name)).child(ui.select_inline(&format!("scene-{id}-{key}"), &labels, at, W, move |st, i| {
        if let Some(o) = ids.get(i) {
            once(st, id, &base, key, json!(o));
        }
    }))
}

struct Range(f32, f32, &'static str, f32, u8);

const PART: Range = Range(0.0, 1.0, "", 0.01, 2);

#[allow(clippy::too_many_arguments)]
fn slider(ui: &Ui, name: &str, id: &'static str, base: &Value, key: &'static str, now: f32, r: Range, default: f32) -> El {
    let n = Num::new(now, r.0, r.1, r.2).step(r.3, r.4);
    ui.slider(&format!("scene-{id}-{key}"), name, n, default, W, setter(id, base.clone(), key, now))
}

fn color_row(ui: &Ui, name: &str, id: &'static str, base: &Value, key: &'static str, now: Rgba8) -> El {
    let (base, title) = (base.clone(), name.to_string());
    let press = move |st: &mut AppState| {
        let base = base.clone();
        color_picker::pick(st, &title, now, move |st, c, e| {
            if e == Edit::End && [c.r, c.g, c.b] == [now.r, now.g, now.b] {
                live_cancel(st);
                return;
            }
            let mut p = base.clone();
            p[key] = json!([c.r, c.g, c.b]);
            live(st, id, &p, e);
        });
    };
    let sw = ui.swatch(format!("scene-{id}-{key}"), rgb(now.r, now.g, now.b), 20.0).role("button").help(format!("Change the {}", name.to_lowercase())).hit().on_press(press);
    row().w(W).h(28.0).items_center().justify_between().child(ui.label2(name)).child(sw)
}

/// Three number fields for x, y and z.
fn triple(ui: &Ui, name: &str, base: &Value, keys: [&'static str; 3], v: [f32; 3], limit: f32, unit: &'static str, decimals: u8) -> El {
    let w = (W - 8.0) / 3.0;
    let mut r = row().w(W).gap(4.0);
    for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
        let n = Num::new(v[i], -limit, limit, unit).step(10f32.powi(-(decimals as i32)), decimals);
        r = r.child(ui.num_field(&format!("scene-{}", keys[i]), axis, n, w, setter("scene3d.setNode", base.clone(), keys[i], v[i])));
    }
    col().w(W).gap(4.0).child(ui.label2(name)).child(r)
}

// ---- Scene ----

fn depth(all: &[Value], n: &Value) -> usize {
    let mut at = n["parent"].as_u64();
    let mut k = 0;
    while let Some(p) = at.and_then(|id| all.iter().find(|n| n["id"].as_u64() == Some(id))).filter(|_| k < 8) {
        at = p["parent"].as_u64();
        k += 1;
    }
    k
}

/// The objects in the order of the tree.
fn tree(all: &[Value]) -> Vec<&Value> {
    fn add<'a>(all: &'a [Value], parent: Option<u64>, level: usize, out: &mut Vec<&'a Value>) {
        for n in all.iter().filter(|n| n["parent"].as_u64() == parent) {
            out.push(n);
            if level < 32 {
                add(all, n["id"].as_u64(), level + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    add(all, None, 0, &mut out);
    out
}

fn node_row(ui: &Ui, all: &[Value], n: &Value, on: bool) -> El {
    let t = ui.t;
    let id = id_of(n);
    let light = is(n, "light");
    let visible = n["visible"].as_bool().unwrap_or(true);
    let icon = match n["kind"].as_str() {
        Some("light") => &icons::LIGHT,
        Some("group") => &icons::FOLDER,
        Some("camera") => &icons::CAMERA,
        _ => &icons::CUBE,
    };
    let left = 14.0 + depth(all, n) as f32 * 12.0;
    let name = measure::fit(n["name"].as_str().unwrap_or("Object"), W - left - 60.0, 12.0, 450.0);
    let eye = ui.icon_btn_sm(format!("scene-eye-{id}"), if visible { &icons::EYE } else { &icons::EYE_OFF }, if visible { "Hide" } else { "Show" }, Look::Idle);
    row()
        .key(format!("scene-node-{id}"))
        .role("option")
        .w(W)
        .h(28.0)
        .radius(size::R_FIELD)
        .items_center()
        .justify_between()
        .fill(if on { t.selection } else { rgba(0, 0, 0, 0.0) })
        .hover(if on { t.selection } else { t.hover })
        .hit()
        .on_press(move |st: &mut AppState| {
            let state = &mut st.panels.scene;
            if light {
                (state.light, state.tab) = (Some(id), 2);
            } else {
                state.node = Some(id);
            }
        })
        .child(row().gap(8.0).items_center().child(el().w(left - 8.0)).child(ui.icon(icon, 14.0, t.text2)).child(text(name).font(TY).color(if visible { t.text } else { t.text3 })))
        .child(eye.on_press(move |st: &mut AppState| drop(st.apply("scene3d.setNode", &json!({"node": id, "visible": !visible})))))
}

fn camera_preset(st: &mut AppState, yaw: f32, pitch: f32) {
    live_cancel(st);
    st.apply("scene3d.setCamera", &json!({"yaw": yaw, "pitch": pitch, "roll": 0.0}));
}

const VIEWS: [(&str, f32, f32); 4] = [("Front", 0.0, 0.0), ("Side", 90.0, 0.0), ("Top", 0.0, 90.0), ("Corner", 35.0, 20.0)];

fn scene_tab(ui: &Ui, info: &Value) -> El {
    let all = nodes(info);
    let now = selected(ui.s, info);
    let mut list = col().w(W);
    for n in tree(all).into_iter().filter(|n| !is(n, "camera")) {
        list = list.child(node_row(ui, all, n, now.is_some_and(|s| id_of(s) == id_of(n))));
    }
    let mut out = col().w(W).gap(8.0).child(list);
    if let Some(n) = now {
        let id = id_of(n);
        let base = json!({"node": id});
        let scale = vec3(&n["scale"]).map(|v| v * 100.0);
        let copy = base.clone();
        let old = base.clone();
        out = out
            .child(
                row()
                    .w(W)
                    .gap(8.0)
                    .child(ui.btn("scene-copy", "Duplicate", Button::Secondary).on_press(move |st: &mut AppState| {
                        if let Some(v) = st.apply("scene3d.duplicateNode", &copy) {
                            st.panels.scene.node = v["node"].as_u64().map(|n| n as u32);
                        }
                    }))
                    .child(ui.btn("scene-delete", "Delete", Button::Secondary).on_press(move |st: &mut AppState| {
                        st.apply("scene3d.deleteNode", &old);
                        st.panels.scene.node = None;
                    })),
            )
            .child(ui.gap(4.0))
            .child(ui.section("Transform"))
            .child(triple(ui, "Position", &base, ["x", "y", "z"], vec3(&n["position"]), 1000.0, "", 2))
            .child(triple(ui, "Rotation", &base, ["rotateX", "rotateY", "rotateZ"], vec3(&n["rotation"]), 360.0, "°", 0))
            .child(triple(ui, "Scale", &base, ["scaleX", "scaleY", "scaleZ"], scale, 10_000.0, "%", 0));
    }
    out.child(ui.gap(4.0)).child(camera(ui, info)).child(cameras(ui, info)).child(ui.gap(4.0)).child(quality(ui, info))
}

fn camera(ui: &Ui, info: &Value) -> El {
    let c = &info["camera"];
    let (yaw, pitch) = (num(&c["yaw"]), num(&c["pitch"]));
    let flat = c["projection"] == "orthographic";
    let current = VIEWS.iter().position(|v| (v.1 - yaw).abs() < 0.5 && (v.2 - pitch).abs() < 0.5).unwrap_or(usize::MAX);
    let names = VIEWS.map(|v| v.0);
    let base = json!({});
    let mut out = col()
        .w(W)
        .gap(8.0)
        .child(ui.section("Camera"))
        .child(ui.segmented("scene-views", &names, current, W, |st, i| camera_preset(st, VIEWS[i].1, VIEWS[i].2)))
        .child(slider(ui, "Turn", "scene3d.setCamera", &base, "yaw", yaw, Range(-180.0, 180.0, "°", 1.0, 0), 25.0))
        .child(slider(ui, "Tilt", "scene3d.setCamera", &base, "pitch", pitch, Range(-90.0, 90.0, "°", 1.0, 0), 18.0));
    if !flat {
        out = out.child(slider(ui, "Field of view", "scene3d.setCamera", &base, "fov", num(&c["fov"]), Range(5.0, 120.0, "°", 1.0, 0), 35.0));
        let aperture = num(&c["aperture"]);
        out = out.child(slider(ui, "Aperture", "scene3d.setCamera", &base, "aperture", aperture, Range(0.0, 50.0, "%", 0.5, 1), 0.0));
        if aperture > 0.0 {
            let target = num(&c["distance"]);
            // 0 means the distance of the target.
            let focus = Some(num(&c["focus"])).filter(|f| *f > 0.0).unwrap_or(target);
            let samples = Num::new(num(&info["settings"]["lensSamples"]), 4.0, 256.0, "").step(1.0, 0);
            out = out
                .child(slider(ui, "Focus distance", "scene3d.setCamera", &base, "focusDistance", focus, Range(0.01, (target * 4.0).max(focus), "", 0.01, 2), target))
                .child(ui.slider("scene-lens", "Lens samples", samples, 32.0, W, |st, v, e| {
                    live(st, "scene3d.renderSettings", &json!({"lensSamples": v.round() as u32}), e);
                }))
                .child(ui.btn("scene-focus", "Focus on a point…", Button::Secondary).on_press(|st: &mut AppState| {
                    st.set_tool(Tool::Scene);
                    st.tools.scene.mode = crate::tools::scene::Mode::Focus;
                    st.info("Press the point that must be sharp.");
                }));
        }
    }
    out.child(ui.switch_row("scene-flat", "No perspective", flat, |st, on| {
        once(st, "scene3d.setCamera", &json!({}), "projection", json!(if on { "orthographic" } else { "perspective" }));
    }))
    .child(ui.btn("scene-frame", "Show all objects", Button::Secondary).on_press(|st: &mut AppState| drop(st.apply("scene3d.frame", &json!({})))))
}

/// The views that a person saved.
fn cameras(ui: &Ui, info: &Value) -> El {
    let save = ui.btn("scene-camera-save", "Save this view", Button::Secondary).on_press(|st: &mut AppState| drop(st.apply("scene3d.saveCamera", &json!({}))));
    let mut out = col().w(W).gap(8.0).child(row().child(save));
    for n in nodes(info).iter().filter(|n| is(n, "camera")) {
        let id = id_of(n);
        let name = n["name"].as_str().unwrap_or("Camera");
        let field = text_field(ui, &format!("scene-camera-{id}"), name, W - 24.0 - 16.0 - Ui::btn_w("Use"), move |st, v| {
            if !v.trim().is_empty() {
                st.apply("scene3d.renameCamera", &json!({"camera": id, "name": v.trim()}));
            }
        });
        let go = ui.btn(format!("scene-camera-use-{id}"), "Use", Button::Secondary);
        let delete = ui.icon_btn_sm(format!("scene-camera-delete-{id}"), &icons::TRASH, "Delete this view", Look::Idle);
        out = out.child(
            row()
                .w(W)
                .h(28.0)
                .gap(8.0)
                .items_center()
                .child(field)
                .child(go.on_press(move |st: &mut AppState| drop(st.apply("scene3d.useCamera", &json!({"camera": id})))))
                .child(delete.on_press(move |st: &mut AppState| drop(st.apply("scene3d.deleteCamera", &json!({"camera": id}))))),
        );
    }
    out
}

fn quality(ui: &Ui, info: &Value) -> El {
    let (id, base) = ("scene3d.renderSettings", json!({}));
    let r = &info["settings"];
    let samples = match r["samples"].as_u64() {
        Some(1) => 0,
        Some(8) => 2,
        _ => 1,
    };
    let clear = info["environment"]["backdrop"] == "transparent";
    let word = |k: &str| r[k].as_str().unwrap_or_default().to_string();
    col()
        .w(W)
        .gap(8.0)
        .child(ui.section("Render"))
        .child(ui.label2("Edge samples"))
        .child(ui.segmented("scene-samples", &["1", "4", "8"], samples, W, move |st, i| drop(once(st, id, &json!({}), "samples", json!(["1", "4", "8"][i.min(2)])))))
        .child(choice(ui, "View", id, base.clone(), "mode", &word("mode")))
        .child(choice(ui, "Shadows", id, base.clone(), "shadows", &word("shadows")))
        .child(choice(ui, "Tone mapping", id, base.clone(), "tone", &word("tone")))
        .child(slider(ui, "Exposure", id, &base, "exposure", num(&r["exposure"]), Range(-4.0, 4.0, "", 0.1, 1), 0.0))
        .child(slider(ui, "Contact shadow", id, &base, "occlusion", num(&r["occlusion"]) * 100.0, Range(0.0, 100.0, "%", 1.0, 0), 70.0))
        .child(ui.switch_row("scene-clear", "Transparent background", clear, |st, on| {
            once(st, "scene3d.setEnvironment", &json!({}), "backdrop", json!(if on { "transparent" } else { "environment" }));
        }))
        .child(ui.btn("scene-to-layer", "Render to layer", Button::Primary).on_press(render_to_layer))
}

// ---- Material ----

fn material_of<'a>(info: &'a Value, node: &Value) -> Option<&'a Value> {
    let id = node["materials"][0].as_u64()?;
    info["materials"].as_array()?.iter().find(|m| m["id"].as_u64() == Some(id))
}

/// A sphere with the material of the object.
fn ball(s: &AppState, info: &Value, node: u32) -> Option<Pixels> {
    let m = nodes(info).iter().find(|n| id_of(n) == node).and_then(|n| material_of(info, n))?;
    let key = m.to_string();
    let mut cache = s.panels.scene.ball.try_borrow_mut().ok()?;
    if let Some((k, p)) = cache.as_ref()
        && *k == key
    {
        return Some(p.clone());
    }
    let mut session = StudioSession::new_blank("Material", 168, 168, Rgba8::transparent());
    let v = session.dispatch("scene3d.addPrimitive", &json!({"shape": "sphere"})).ok()?;
    // The sphere shows the numbers of the material. The maps belong to the object, so they are not on the sphere.
    let mut p = json!({"layer": v["layer"], "node": v["node"]});
    for c in specs("scene3d.setMaterial").iter().map(Control::from).filter(|c| !matches!(c.key.as_str(), "node" | "slot" | "layer")) {
        if !m[&c.key].is_null() {
            p[&c.key] = m[&c.key].clone();
        }
    }
    session.dispatch("scene3d.setMaterial", &p).ok()?;
    let i = session.doc.find_layer_index(v["layer"].as_u64()? as u32)?;
    let px = render::surface_pixels(&session.doc.layers[i].pixels);
    *cache = Some((key, px.clone()));
    Some(px)
}

fn no_object(ui: &Ui) -> El {
    let add = ui.btn("scene-add-first", "Add a shape", Button::Primary).on_press(|st: &mut AppState| st.panels.scene.adding = true);
    ui.empty("The scene has no object", "Add a shape or import a model. Then you can change its material.", Some(add))
}

fn material_tab(ui: &Ui, info: &Value) -> El {
    let Some(n) = selected(ui.s, info) else { return no_object(ui) };
    let Some(m) = material_of(info, n) else {
        return ui.empty("A group has no material", "Select an object in the group on the Scene tab.", None);
    };
    let node = id_of(n);
    let id = "scene3d.setMaterial";
    let base = json!({"node": node});
    let name = measure::fit(m["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("Material"), W - 100.0, 12.0, 450.0);
    let mut top = row().w(W).gap(12.0).items_center();
    if let Some(p) = ball(ui.s, info, node) {
        top = top.child(ui.thumb(&p, 84.0, 84.0));
    }
    let object = measure::fit(n["name"].as_str().unwrap_or("Object"), W - 100.0, 12.0, 450.0);
    top = top.child(col().gap(4.0).child(ui.label(name)).child(ui.label2(object)));
    let presets = options("scene3d.applyPreset", "preset");
    let labels: Vec<String> = presets.iter().map(|o| words(o)).collect();
    let part = |name, key: &'static str, default| slider(ui, name, id, &base, key, num(&m[key]), PART, default);
    let mut out = col()
        .w(W)
        .gap(8.0)
        .child(top)
        .child(ui.select_inline("scene-preset", &labels, None, W, move |st, i| {
            if let Some(p) = presets.get(i) {
                st.apply("scene3d.applyPreset", &json!({"node": node, "preset": p}));
            }
        }))
        .child(ui.gap(4.0))
        .child(ui.section("Surface"))
        .child(color_row(ui, "Base color", id, &base, "baseColor", color_of(&m["baseColor"])))
        .child(part("Metallic", "metallic", 0.0))
        .child(part("Roughness", "roughness", 0.5))
        .child(part("Clear coat", "clearcoat", 0.0))
        .child(part("Opacity", "opacity", 1.0))
        .child(part("Glass", "transmission", 0.0));
    if num(&m["transmission"]) > 0.0 {
        out = out.child(slider(ui, "Index of refraction", id, &base, "ior", num(&m["ior"]), Range(1.0, 3.0, "", 0.01, 2), 1.5));
    }
    out = out
        .child(color_row(ui, "Emission", id, &base, "emissive", color_of(&m["emissive"])))
        .child(slider(ui, "Emission strength", id, &base, "emissiveStrength", num(&m["emissiveStrength"]), Range(0.0, 20.0, "", 0.1, 1), 1.0))
        .child(ui.switch_row("scene-double", "Show the inner side", m["doubleSided"].as_bool().unwrap_or(false), move |st, on| {
            once(st, "scene3d.setMaterial", &json!({"node": node}), "doubleSided", json!(on));
        }))
        .child(ui.gap(4.0))
        .child(ui.section("Textures"));
    for (i, map) in options("scene3d.setTexture", "map").into_iter().enumerate() {
        out = out.child(map_row(ui, node, &map, has_map(m, i, &map)));
    }
    out
}

/// The engine writes the maps as a list in the order of the names, or as an object with the names.
fn has_map(material: &Value, index: usize, name: &str) -> bool {
    let maps = &material["maps"];
    !maps[name].is_null() || !maps[index].is_null()
}

fn map_row(ui: &Ui, node: u32, map: &str, on: bool) -> El {
    let (file, clear) = (map.to_string(), map.to_string());
    let mut buttons = row().gap(4.0).child(ui.icon_btn_sm(format!("scene-map-{map}"), &icons::IMAGE, "Choose an image file", Look::on(on)).on_press(move |st: &mut AppState, tx: &mut Tx| {
        let map = file.clone();
        st.pick_file(move |st, path| drop(st.apply("scene3d.setTexture", &json!({"node": node, "map": map, "path": path.display().to_string()}))));
        st.flush(tx);
    }));
    if on {
        buttons = buttons.child(ui.icon_btn_sm(format!("scene-map-clear-{map}"), &icons::CLOSE, "Remove the image", Look::Idle).on_press(move |st: &mut AppState| {
            st.apply("scene3d.setTexture", &json!({"node": node, "map": clear, "clear": true}));
        }));
    }
    let name = if on { ui.label(words(map)) } else { ui.label2(words(map)) };
    row().w(W).h(28.0).items_center().justify_between().child(name).child(buttons)
}

// ---- Light ----

/// The lights of a photo studio: name, and the values for the command.
fn new_lights() -> [(&'static str, Value); 4] {
    [
        ("Key", json!({"type": "directional", "azimuth": -40.0, "elevation": 45.0, "intensity": 2.5, "softness": 3.0})),
        ("Fill", json!({"type": "directional", "azimuth": 60.0, "elevation": 20.0, "intensity": 0.7, "shadow": false})),
        ("Sun", json!({"type": "directional", "azimuth": 30.0, "elevation": 55.0, "intensity": 4.0, "softness": 0.5, "color": "#fff1dc"})),
        ("Spot", json!({"type": "spot", "azimuth": 0.0, "elevation": 60.0, "intensity": 40.0})),
    ]
}

const DIAL: f32 = 112.0;

/// A view from above on the half sphere of light directions: the center is the top, the edge is the horizon.
fn dial(ui: &Ui, id: u32, azimuth: f32, elevation: f32) -> El {
    let t = ui.t;
    let c = DIAL * 0.5;
    let r = c - 8.0;
    let far = r * (1.0 - elevation.clamp(0.0, 90.0) / 90.0);
    let (s, k) = azimuth.to_radians().sin_cos();
    let at = [c + far * s, c + far * k];
    let ring = |shape: Shape, r: f32| shape.stroke_with(handles::circle([c, c], r, 56), true, 1.0, LineCap::Butt, t.line_strong);
    let shape = ring(ring(Shape::new(), r), r * 0.5).line([c, c], at, 1.0, LineCap::Butt, t.text3);
    let shape = shape.stroke_with(handles::circle(at, 2.5, 14), true, 5.0, LineCap::Butt, t.knob);
    let old = (azimuth, elevation);
    el().key("scene-dial")
        .role("slider")
        .size(DIAL, DIAL)
        .radius(size::R_POPOVER)
        .fill(t.control)
        .help("Drag to move the light. The center is above the object, the edge is the horizon.")
        .hit()
        .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
            let (x, y) = (d.x - c, d.y - c);
            let near = (x.hypot(y) / r).min(1.0);
            let (a, e) = if d.phase == Phase::Up && d.cancelled() { old } else { (x.atan2(y).to_degrees(), (1.0 - near) * 90.0) };
            let p = json!({"node": id, "azimuth": a.round(), "elevation": e.round()});
            match d.phase {
                Phase::Down => {
                    live(st, "scene3d.setLight", &p, Edit::Begin);
                    live(st, "scene3d.setLight", &p, Edit::Change);
                }
                Phase::Move => live(st, "scene3d.setLight", &p, Edit::Change),
                Phase::Up if d.cancelled() => {
                    live_cancel(st);
                }
                Phase::Up => live(st, "scene3d.setLight", &p, Edit::End),
            }
        })
        .child(canvas(shape).absolute(0.0, 0.0).size(DIAL, DIAL).inert())
}

fn light_tab(ui: &Ui, info: &Value) -> El {
    let t = ui.t;
    let id = "scene3d.setLight";
    let now = selected_light(ui.s, info);
    let mut out = col().w(W).gap(8.0);
    let mut list = col().w(W);
    let all = nodes(info);
    for n in all.iter().filter(|n| is(n, "light")) {
        list = list.child(node_row(ui, all, n, now.is_some_and(|s| id_of(s) == id_of(n))));
    }
    out = out.child(list);
    let mut add = row().w(W).gap(4.0);
    let w = (W - 12.0) / 4.0;
    for (name, p) in new_lights() {
        add = add.child(
            row()
                .key(format!("scene-light-{name}"))
                .role("button")
                .w(w)
                .h(size::BUTTON_H)
                .radius(size::R_BUTTON)
                .center()
                .gap(4.0)
                .fill(t.control)
                .hover(t.control_hover)
                .help(format!("Add a light: {}", name.to_lowercase()))
                .hit()
                .on_press(move |st: &mut AppState| {
                    if let Some(v) = st.apply("scene3d.addLight", &p) {
                        st.panels.scene.light = v["node"].as_u64().map(|n| n as u32);
                    }
                })
                .child(ui.icon(&icons::PLUS, 12.0, t.text2))
                .child(text(name).font(TY).color(t.text)),
        );
    }
    out = out.child(add).child(ui.gap(4.0));
    if let Some(n) = now {
        let node = id_of(n);
        let base = json!({"node": node});
        let (a, e) = (num(&n["azimuth"]), num(&n["elevation"]));
        let half = W - DIAL - 12.0;
        let angle = |key: &'static str, name: &str, v: f32, low: f32, high: f32| {
            ui.num_field(&format!("scene-light-{key}"), name, Num::new(v, low, high, "°").step(1.0, 0), half, setter(id, base.clone(), key, v))
        };
        out = out.child(ui.section(n["name"].as_str().unwrap_or("Light")));
        if n["type"] != "ambient" {
            out = out.child(
                row().w(W).gap(12.0).child(dial(ui, node, a, e)).child(
                    col()
                        .w(half)
                        .gap(8.0)
                        .child(ui.label2("Direction"))
                        .child(angle("azimuth", "Turn", a, -180.0, 180.0))
                        .child(angle("elevation", "Height", e, -90.0, 90.0)),
                ),
            );
        }
        let high = if n["type"] == "directional" || n["type"] == "ambient" { 10.0 } else { 200.0 };
        out = out
            .child(slider(ui, "Intensity", id, &base, "intensity", num(&n["intensity"]), Range(0.0, high, "", 0.1, 1), 1.0))
            .child(color_row(ui, "Color", id, &base, "color", color_of(&n["color"])))
            .child(ui.switch_row("scene-light-shadow", "Shadow", n["shadow"].as_bool().unwrap_or(true), move |st, on| {
                once(st, id, &json!({"node": node}), "shadow", json!(on));
            }))
            .child(choice(ui, "Type", id, base.clone(), "type", n["type"].as_str().unwrap_or_default()))
            .child(ui.btn("scene-light-delete", "Delete light", Button::Secondary).on_press(move |st: &mut AppState| {
                st.apply("scene3d.deleteNode", &json!({"node": node}));
                st.panels.scene.light = None;
            }));
    } else {
        out = out.child(ui.paragraph("The scene has no lamp. The environment below gives all light.", W));
    }
    out.child(ui.gap(4.0)).child(environment(ui, &info["environment"])).child(ui.gap(4.0)).child(ground(ui, &info["ground"]))
}

fn environment(ui: &Ui, e: &Value) -> El {
    let id = "scene3d.setEnvironment";
    let kind = e["source"]["kind"].as_str().unwrap_or("none").to_string();
    // An image comes from a file. Only a button can open the window for files, so the list has no line for a new image.
    let kinds: Vec<String> = options(id, "kind").into_iter().filter(|k| k != "image" || kind == "image").collect();
    let at = kinds.iter().position(|k| *k == kind);
    let labels: Vec<String> = kinds.iter().map(|k| words(k)).collect();
    let list = ui.select_inline("scene-env", &labels, at, W, move |st, i| match kinds.get(i) {
        Some(k) if k != "image" => {
            once(st, "scene3d.setEnvironment", &json!({}), "kind", json!(k));
        }
        _ => {}
    });
    let image = ui.btn("scene-env-image", "Open an image…", Button::Secondary).on_press(|st: &mut AppState, tx: &mut Tx| {
        st.pick_file(|st, path| {
            st.apply("scene3d.setEnvironment", &json!({"kind": "image", "path": path.display().to_string()}));
        });
        st.flush(tx);
    });
    let mut out = col().w(W).gap(8.0).child(ui.section("Environment")).child(list).child(row().child(image));
    if kind == "studio" {
        let names = options(id, "studio");
        let now = e["source"]["preset"].as_u64().and_then(|i| names.get(i as usize)).cloned().unwrap_or_default();
        out = out.child(choice(ui, "Studio", id, json!({"kind": "studio"}), "studio", &now));
    }
    if kind == "none" {
        return out;
    }
    let base = json!({});
    out.child(slider(ui, "Intensity", id, &base, "intensity", num(&e["intensity"]), Range(0.0, 5.0, "", 0.05, 2), 1.0))
        .child(slider(ui, "Rotation", id, &base, "rotation", num(&e["rotation"]), Range(-180.0, 180.0, "°", 1.0, 0), 0.0))
}

fn ground(ui: &Ui, g: &Value) -> El {
    let id = "scene3d.setGround";
    let on = g["visible"].as_bool().unwrap_or(false);
    let mut out = col().w(W).gap(8.0).child(ui.section("Ground")).child(ui.switch_row("scene-ground", "Shadow on the ground", on, move |st, on| {
        once(st, id, &json!({}), "visible", json!(on));
    }));
    if on {
        // The engine keeps parts, the command takes percent.
        let part = |key: &str| {
            let v = num(&g[key]);
            if v <= 1.0 { v * 100.0 } else { v }
        };
        let base = json!({});
        out = out
            .child(slider(ui, "Shadow", id, &base, "shadow", part("shadow"), Range(0.0, 100.0, "%", 1.0, 0), 80.0))
            .child(slider(ui, "Reflection", id, &base, "reflection", part("reflection"), Range(0.0, 100.0, "%", 1.0, 0), 0.0));
    }
    out
}

// ---- Paint ----

/// The brush of the engine with the settings of the panel and the foreground color.
fn brush(s: &AppState) -> Brush {
    let p = &s.panels.scene.paint;
    let c = s.session().foreground;
    let map = CHANNELS.get(p.channel).and_then(|c| paint::map_slot(c.1));
    Brush {
        size: p.brush,
        hardness: p.hardness,
        opacity: p.opacity,
        flow: p.flow,
        map: map.unwrap_or(Brush::default().map),
        color: [c.r, c.g, c.b],
        value: p.level,
        erase: p.erase,
        texture_size: TEXTURE_SIZES[p.size.min(3)],
    }
}

/// A stroke on the objects of the active 3D layer. The engine makes a texture and its positions if an object has none.
pub struct Stroke {
    layer: u32,
    node: Option<u32>,
    brush: Brush,
    /// Position in the document and pressure.
    points: Vec<[f32; 3]>,
}

/// Starts a stroke. `eraser` is true for the other end of a pen.
pub fn stroke(st: &mut AppState, eraser: bool) -> Option<Stroke> {
    let layer = st.active_layer_id()?;
    let info = info(st)?;
    let node = selected(st, &info).filter(|n| st.panels.scene.paint.only && is(n, "mesh")).map(id_of);
    let mut brush = brush(st);
    brush.erase |= eraser;
    Some(Stroke { layer, node, brush, points: Vec::new() })
}

impl Stroke {
    pub fn to(&mut self, st: &mut AppState, at: [f32; 2], pressure: f32) {
        let p = [at[0], at[1], pressure.clamp(0.0, 1.0)];
        if self.points.last() == Some(&p) || self.points.len() >= paint::MAX_POINTS {
            return;
        }
        self.points.push(p);
        // A slow scene shows fewer pictures, so that the pointer does not wait.
        if st.panels.scene.live.as_ref().is_some_and(|l| l.took > Duration::from_millis(80) && l.at.elapsed() < l.took * 2) {
            return;
        }
        let started = Instant::now();
        // An error gets its message at the end of the stroke.
        let picture = engine::paint_preview(st.session(), self.layer, self.node, &self.brush, &self.points, LIVE_SIDE);
        if let (Ok(picture), Some(info)) = (picture, info(st)) {
            show_surface(st, self.layer, &picture, info, started);
        }
    }

    /// Ends the stroke. `keep` is false if the person stopped it.
    pub fn finish(self, st: &mut AppState, keep: bool) {
        live_cancel(st);
        if !keep || self.points.is_empty() {
            return;
        }
        let result = engine::paint_stroke(st.session_mut(), self.layer, self.node, &self.brush, &self.points);
        st.touch();
        match result {
            Ok(v) if v["texels"] == 0 => st.info("The brush did not touch an object."),
            Ok(_) => {}
            Err(e) => st.error(e),
        }
    }
}

/// Makes new texture positions for the selected object.
fn unwrap_object(st: &mut AppState) {
    let node = info(st).and_then(|i| selected(st, &i).map(id_of));
    let p = &st.panels.scene.paint;
    let method = unwrap::METHODS[p.method.min(unwrap::METHODS.len() - 1)];
    let (angle, margin) = (p.angle, p.margin);
    if let Some(node) = node {
        st.apply("scene3d.unwrap", &json!({"node": node, "method": method, "angle": angle, "margin": margin}));
    }
}

/// Asks for the foreground color. All paint tools use it.
pub fn pick_color(st: &mut AppState) {
    let now = st.session().foreground;
    color_picker::pick(st, "Foreground color", now, |st, c, _| st.session_mut().foreground = c);
}

fn paint_tab(ui: &Ui, info: &Value) -> El {
    let Some(n) = selected(ui.s, info).filter(|n| is(n, "mesh")) else { return no_object(ui) };
    let p = &ui.s.panels.scene.paint;
    let names = CHANNELS.map(|c| c.0.to_string());
    let on = ui.s.tools.scene.mode == crate::tools::scene::Mode::Paint;
    let start = ui.btn("scene-paint", if on { "Paint on the object with the 3D tool" } else { "Paint on the object" }, Button::Primary).on_press(|st: &mut AppState| {
        st.set_tool(Tool::Scene);
        st.tools.scene.mode = crate::tools::scene::Mode::Paint;
    });
    let mut out = col()
        .w(W)
        .gap(8.0)
        .child(start)
        .child(ui.gap(4.0))
        .child(ui.label2("Channel"))
        .child(ui.select_inline("scene-channel", &names, Some(p.channel), W, |st, i| st.panels.scene.paint.channel = i));
    if p.has_color() {
        let c = ui.s.session().foreground;
        let sw = ui.swatch("scene-brush-color", rgb(c.r, c.g, c.b), 20.0).role("button").help("Change the foreground color").hit().on_press(pick_color);
        out = out.child(row().w(W).h(28.0).items_center().justify_between().child(ui.label2("Foreground color")).child(sw));
    } else {
        out = out.child(ui.slider("scene-level", "Value", Num::percent(p.level * 100.0), 20.0, W, |st, v, _| st.panels.scene.paint.level = v / 100.0));
    }
    let size = Num::new(p.brush, 1.0, 1000.0, "px").step(1.0, 0).curve(2.0);
    out = out
        .child(ui.slider("scene-brush", "Brush size", size, 60.0, W, |st, v, _| st.panels.scene.paint.brush = v))
        .child(ui.slider("scene-hardness", "Hardness", Num::percent(p.hardness * 100.0), 50.0, W, |st, v, _| st.panels.scene.paint.hardness = v / 100.0))
        .child(ui.slider("scene-opacity", "Opacity", Num::percent(p.opacity * 100.0), 100.0, W, |st, v, _| st.panels.scene.paint.opacity = v / 100.0))
        .child(ui.slider("scene-flow", "Flow", Num::percent(p.flow * 100.0), 100.0, W, |st, v, _| st.panels.scene.paint.flow = v / 100.0))
        .child(ui.switch_row("scene-erase", "Erase the paint", p.erase, |st, on| st.panels.scene.paint.erase = on))
        .child(ui.switch_row("scene-only", "Only the selected object", p.only, |st, on| st.panels.scene.paint.only = on));
    let sizes = TEXTURE_SIZES.map(|s| s.to_string());
    let sizes: Vec<&str> = sizes.iter().map(String::as_str).collect();
    let methods: Vec<String> = unwrap::METHODS.iter().map(|m| words(m)).collect();
    let help = if n["uv"].as_bool().unwrap_or(false) {
        "Each point of the object has a place on the texture. New positions can remove a stretched texture."
    } else {
        "This object has no positions for a texture. The first stroke makes them."
    };
    out = out
        .child(ui.gap(4.0))
        .child(ui.section("Texture"))
        .child(ui.label2("Size of a new texture"))
        .child(ui.segmented("scene-texture-size", &sizes, p.size.min(3), W, |st, i| st.panels.scene.paint.size = i))
        .child(ui.paragraph(help, W))
        .child(ui.select_inline("scene-unwrap", &methods, Some(p.method), W, |st, i| st.panels.scene.paint.method = i));
    // Only these methods cut the surface into parts.
    if p.method == 0 {
        let angle = Num::new(p.angle, 1.0, 85.0, "°").step(1.0, 0);
        out = out.child(ui.slider("scene-unwrap-angle", "Largest angle in a part", angle, 50.0, W, |st, v, _| st.panels.scene.paint.angle = v));
    }
    if p.method < 2 {
        let margin = Num::new(p.margin, 0.0, 10.0, "%").step(0.1, 1);
        out = out.child(ui.slider("scene-unwrap-margin", "Space around a part", margin, 1.0, W, |st, v, _| st.panels.scene.paint.margin = v));
    }
    out.child(row().child(ui.btn("scene-unwrap-run", "Make new positions", Button::Secondary).on_press(unwrap_object)))
}

// ---- Scenes and tests ----

/// A document with a 3D layer: two shapes with different materials.
pub fn example(s: &mut AppState) {
    if !available() {
        return;
    }
    s.apply("scene3d.addPrimitive", &json!({"shape": "torus", "color": "#c8872e", "metallic": 1.0, "roughness": 0.25}));
    if let Some(v) = s.apply("scene3d.addPrimitive", &json!({"shape": "sphere", "color": "#2f6fa8", "roughness": 0.3})) {
        s.panels.scene.node = v["node"].as_u64().map(|n| n as u32);
    }
    s.panel = Some(super::Panel::Scene);
    s.set_tool(Tool::Scene);
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn tab(s: &mut AppState, tab: usize) {
        example(s);
        s.panels.scene.tab = tab;
    }
    vec![
        ("3d-scene", |s| tab(s, 0)),
        ("3d-material", |s| tab(s, 1)),
        ("3d-light", |s| tab(s, 2)),
        ("3d-paint", |s| {
            tab(s, 3);
            s.tools.scene.mode = crate::tools::scene::Mode::Paint;
            s.session_mut().foreground = Rgba8::new(214, 84, 42, 255);
            if let Some(mut stroke) = stroke(s, false) {
                let [w, h] = s.doc_size().map(|v| v as f32);
                for i in 0..12 {
                    stroke.to(s, [w * (0.6 + 0.02 * i as f32), h * (0.45 + 0.01 * i as f32)], 1.0);
                }
                stroke.finish(s, true);
            }
        }),
        ("3d-handles", |s| {
            tab(s, 0);
            s.tools.scene.mode = crate::tools::scene::Mode::Move;
            s.apply("scene3d.saveCamera", &json!({"name": "Front view"}));
            s.apply("scene3d.setCamera", &json!({"aperture": 8.0}));
        }),
        ("3d-empty", |s| {
            s.panel = Some(super::Panel::Scene);
            s.panels.scene.adding = true;
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AppState {
        let mut s = AppState::new(true);
        example(&mut s);
        s
    }

    fn steps(s: &AppState) -> usize {
        s.session().history_labels.len()
    }

    #[test]
    fn a_gesture_shows_pictures_and_makes_one_undo_step() {
        if !available() {
            return;
        }
        let mut s = state();
        let layer = s.active_layer_id().unwrap();
        let pixels = |s: &AppState| s.session().doc.layers[s.session().doc.find_layer_index(layer).unwrap()].pixels.data.clone();
        let (before, count) = (pixels(&s), steps(&s));
        live(&mut s, "scene3d.setCamera", &json!({"yaw": 25.0}), Edit::Begin);
        live(&mut s, "scene3d.setCamera", &json!({"yaw": 80.0}), Edit::Change);
        assert_ne!(pixels(&s), before);
        assert_eq!(num(&info(&s).unwrap()["camera"]["yaw"]), 80.0);
        assert_eq!(steps(&s), count);
        assert!(live_cancel(&mut s));
        assert_eq!(pixels(&s), before);
        live(&mut s, "scene3d.setCamera", &json!({"yaw": 80.0}), Edit::Change);
        live(&mut s, "scene3d.setCamera", &json!({"yaw": 80.0}), Edit::End);
        assert_eq!(steps(&s), count + 1);
        assert_eq!(num(&info(&s).unwrap()["camera"]["yaw"]), 80.0);
        s.cmd("edit.undo");
        assert_eq!(pixels(&s), before);
        assert_ne!(num(&info(&s).unwrap()["camera"]["yaw"]), 80.0);
    }

    /// The middle of the selected object in the document.
    fn middle(s: &AppState) -> [f32; 2] {
        let b = bounds(s, s.panels.scene.node.unwrap()).unwrap();
        let center = [0, 1, 2].map(|i| (b[0][i] + b[1][i]) * 0.5);
        crate::tools::scene::Eye::new(s).unwrap().project(center).unwrap()
    }

    #[test]
    fn a_stroke_on_the_object_shows_a_picture_and_makes_one_undo_step() {
        if !available() {
            return;
        }
        for channel in 0..CHANNELS.len() {
            let mut s = state();
            s.session_mut().foreground = Rgba8::new(255, 0, 0, 255);
            s.panels.scene.paint.channel = channel;
            s.panels.scene.paint.level = 0.9;
            let layer = s.active_layer_id().unwrap();
            let pixels = |s: &AppState| s.session().doc.layers[s.session().doc.find_layer_index(layer).unwrap()].pixels.data.clone();
            let (count, before, at) = (steps(&s), pixels(&s), middle(&s));
            let mut line = stroke(&mut s, false).unwrap();
            line.to(&mut s, at, 1.0);
            line.to(&mut s, [at[0] + 12.0, at[1]], 0.6);
            assert_eq!(steps(&s), count, "{channel}");
            line.finish(&mut s, false);
            assert_eq!((steps(&s), pixels(&s) == before), (count, true), "a stopped stroke changes nothing, {channel}");

            let mut line = stroke(&mut s, false).unwrap();
            line.to(&mut s, at, 1.0);
            line.finish(&mut s, true);
            assert_eq!(steps(&s), count + 1, "{channel}");
            assert_ne!(pixels(&s), before, "{channel}");
            s.cmd("edit.undo");
            assert_eq!(pixels(&s), before, "{channel}");
        }
    }

    #[test]
    fn saved_cameras_and_new_texture_positions_are_commands() {
        if !available() {
            return;
        }
        let mut s = state();
        let count = steps(&s);
        s.apply("scene3d.saveCamera", &json!({"name": "A"})).unwrap();
        s.apply("scene3d.setCamera", &json!({"yaw": 77.0})).unwrap();
        s.apply("scene3d.useCamera", &json!({})).unwrap();
        assert_ne!(num(&info(&s).unwrap()["camera"]["yaw"]), 77.0);
        assert_eq!(nodes(&info(&s).unwrap()).iter().filter(|n| is(n, "camera")).count(), 1);
        unwrap_object(&mut s);
        assert_eq!(steps(&s), count + 4);
    }

    #[test]
    fn a_document_without_a_3d_layer_has_no_scene() {
        let s = AppState::new(true);
        assert!(info(&s).is_none());
    }

    #[test]
    fn a_picture_keeps_its_colors_when_it_becomes_larger() {
        let small = Layer::new_raster(1, b"a", 3, 2, Rgba8::new(10, 200, 30, 255)).pixels;
        let like = Layer::new_raster(1, b"b", 9, 7, Rgba8::transparent()).pixels;
        let big = enlarge(&small, &like);
        assert_eq!((big.w, big.h), (9, 7));
        assert!(big.data.chunks_exact(4).all(|p| p == [10, 200, 30, 255]));
    }

    #[test]
    fn render_to_layer_adds_a_pixel_layer() {
        if !available() {
            return;
        }
        let mut s = state();
        let (layers, count) = (s.session().doc.layers.len(), steps(&s));
        render_to_layer(&mut s);
        assert_eq!((s.session().doc.layers.len(), steps(&s)), (layers + 1, count + 1));
    }
}
