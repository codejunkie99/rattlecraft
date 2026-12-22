//! The Layers panel: order, visibility, blending, locks, masks, effects and smart filters of the layers.
//!
//! The list shows the document as a tree. Index 0 of the document is the bottom of the list, and `parent_id` puts a
//! layer into a group. A drag of a row changes the order and the group.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;
use rune::time::Instant;

use rattlecraft_engine::color::{BlendMode, Rgba8};
use rattlecraft_engine::doc::{Document, FillSpec, Layer, LayerKind};
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::mask_link;
use rune::{Color, Drag, El, Icon, LineCap, Mods, Phase, Shape, TextEdit, Tx, canvas, col, el, icon, row, text};
use serde_json::json;

use super::W;
use crate::app::AppState;
use crate::commands;
use crate::dialogs::layer_style;
use crate::layers::{family, kind_icon, kind_label, name};
use crate::scenes::Scene;
use crate::ui::kit::scroll;
use crate::ui::tokens::*;
use crate::ui::{Edit, Look, Num, Ui, icons, measure};

const ROW: f32 = 36.0;
const CHILD_ROW: f32 = 24.0;
const INDENT: f32 = 14.0;
/// The width of the column with the eye buttons, with the space at the left edge.
const EYE_W: f32 = 30.0;
const MORE: &str = "ly-more";
const ADJUST: &str = "ly-adj";

/// Colors of the layer labels. They are data of the document and not colors of the interface.
const LABELS: [(&str, [u8; 3]); 8] = [
    ("No color", [0, 0, 0]),
    ("Red", [214, 88, 84]),
    ("Orange", [222, 142, 66]),
    ("Yellow", [212, 186, 70]),
    ("Green", [104, 172, 98]),
    ("Blue", [88, 134, 214]),
    ("Violet", [152, 112, 206]),
    ("Gray", [142, 142, 142]),
];

#[derive(Default)]
pub struct State {
    closed_groups: HashSet<u32>,
    closed_effects: HashSet<u32>,
    /// The text that a layer name must contain. None hides the field.
    filter: Option<TextEdit>,
    drag: Option<RowDrag>,
    last_press: Option<(u32, Instant)>,
    /// The place of the document (see [`tab`]) and the chosen layers. The list counts only while it has the active layer.
    chosen: ([usize; 2], Vec<u32>),
    /// What a press on a row does without a modifier key.
    pick: Pick,
    /// The layer that is shown alone, and the layers that were visible before.
    alone: Option<(u32, Vec<u32>)>,
    /// The work of the open Layer Style window. The color picker changes it while that window is closed.
    pub style: Option<layer_style::Editing>,
}

/// What a press on a row does with the chosen layers. The Shift and Command keys select it. Without a keyboard, a person
/// selects the way with the control above the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pick {
    /// Chooses only this layer.
    #[default]
    One,
    /// Adds the layer, or removes it if it is chosen already.
    Toggle,
    /// Chooses all rows from the active layer to this layer.
    Range,
}

struct RowDrag {
    id: u32,
    start: [f32; 2],
    live: bool,
    target: Option<Target>,
}

/// A place in the tree. At most one of `above` and `below` is set. Without them, the place is the top of `parent`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub parent: u32,
    /// The sibling directly above the new place.
    pub above: Option<u32>,
    /// The sibling directly below the new place.
    pub below: Option<u32>,
    /// Where the list shows the place: the position of a line and its indentation, or a complete row.
    mark: Mark,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    Line { y: f32, depth: usize },
    Row { y: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Layer(usize),
    Mask(usize),
    VectorMask(usize),
    Effects(usize),
    Effect(usize, layer_style::EffectRef),
    Filter(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Line {
    kind: Kind,
    depth: usize,
    top: f32,
    h: f32,
}

// ---- Blend modes ----

const GROUPS: &[&[BlendMode]] = &[
    &[BlendMode::Normal, BlendMode::Dissolve],
    &[BlendMode::Darken, BlendMode::Multiply, BlendMode::ColorBurn, BlendMode::LinearBurn, BlendMode::DarkerColor],
    &[BlendMode::Lighten, BlendMode::Screen, BlendMode::ColorDodge, BlendMode::LinearDodge, BlendMode::LighterColor],
    &[
        BlendMode::Overlay,
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::VividLight,
        BlendMode::LinearLight,
        BlendMode::PinLight,
        BlendMode::HardMix,
    ],
    &[BlendMode::Difference, BlendMode::Exclusion, BlendMode::Subtract, BlendMode::Divide],
    &[BlendMode::Hue, BlendMode::Saturation, BlendMode::Color, BlendMode::Luminosity],
    &[
        BlendMode::Reflect,
        BlendMode::Glow,
        BlendMode::Negation,
        BlendMode::Xor,
        BlendMode::PaintNetColorBurn,
        BlendMode::PaintNetColorDodge,
    ],
];

/// The blend modes for a list, with an empty name between the groups. The first list has "Pass Through" for groups.
pub struct ModeList {
    pub modes: Vec<Option<BlendMode>>,
    pub names: Vec<String>,
}

impl ModeList {
    fn new(groups: &[&[BlendMode]]) -> Self {
        let modes: Vec<Option<BlendMode>> = groups.iter().enumerate().flat_map(|(i, g)| (i > 0).then_some(None).into_iter().chain(g.iter().map(|m| Some(*m)))).collect();
        let names = modes.iter().map(|m| m.map_or(String::new(), |m| StudioSession::blend_mode_label(m).to_string())).collect();
        Self { modes, names }
    }

    pub fn index_of(&self, mode: BlendMode) -> Option<usize> {
        self.modes.iter().position(|m| *m == Some(mode))
    }
}

static LAYER_MODES: LazyLock<ModeList> = LazyLock::new(|| ModeList::new(GROUPS));
static GROUP_MODES: LazyLock<ModeList> = LazyLock::new(|| {
    let mut all: Vec<&[BlendMode]> = vec![&[BlendMode::PassThrough]];
    all.extend(GROUPS);
    ModeList::new(&all)
});

pub fn mode_list(group: bool) -> &'static ModeList {
    if group { &GROUP_MODES } else { &LAYER_MODES }
}

fn percent(v: u8) -> f32 {
    (v as f32 / 2.55).round()
}

fn byte(percent: f32) -> u8 {
    (percent * 2.55).round().clamp(0.0, 255.0) as u8
}

// ---- The tree ----

/// The group of each layer. A missing group, a layer that is not a group, and a cycle give 0, the root.
fn parents(doc: &Document) -> Vec<u32> {
    let groups: HashMap<u32, u32> = doc.layers.iter().filter(|l| l.kind == LayerKind::Group).map(|l| (l.id, l.parent_id)).collect();
    let parent = |l: &Layer| -> u32 {
        let mut at = l.parent_id;
        for _ in 0..64 {
            match groups.get(&at) {
                Some(next) => at = *next,
                None => return if at == 0 && groups.contains_key(&l.parent_id) { l.parent_id } else { 0 },
            }
        }
        0
    };
    doc.layers.iter().map(parent).collect()
}

/// The indices of the layers in each group, from the bottom to the top.
fn tree(doc: &Document) -> HashMap<u32, Vec<usize>> {
    let mut out: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, p) in parents(doc).into_iter().enumerate() {
        out.entry(p).or_default().push(i);
    }
    out
}

/// Moves a layer, and the content of a group with it, to another place in the tree. The document then has each group
/// directly above its content, so that the flat order and the tree show the same picture. The result is false if the
/// layer is there already or if the place is not possible.
pub fn move_layer(doc: &mut Document, id: u32, target: &Target) -> bool {
    let Some(from) = doc.find_layer_index(id) else { return false };
    if target.parent != 0 && (family(doc, id).contains(&target.parent) || !doc.layers.iter().any(|l| l.id == target.parent && l.kind == LayerKind::Group)) {
        return false;
    }
    if target.above == Some(id) || target.below == Some(id) {
        return false;
    }
    let mut children = tree(doc);
    let before: Vec<u32> = doc.layers.iter().map(|l| l.id).collect();
    let old_parent = parents(doc)[from];
    if let Some(list) = children.get_mut(&old_parent) {
        list.retain(|i| *i != from);
    }
    let list = children.entry(target.parent).or_default();
    let place = |id: u32, list: &[usize]| list.iter().position(|i| doc.layers[*i].id == id);
    let at = match (target.above, target.below) {
        (Some(a), _) => place(a, list),
        (_, Some(b)) => place(b, list).map(|i| i + 1),
        _ => Some(list.len()),
    };
    let Some(at) = at else { return false };
    list.insert(at, from);

    let mut order = Vec::with_capacity(doc.layers.len());
    flatten(doc, &children, 0, &mut order);
    let mut check = order.clone();
    check.sort_unstable();
    if check.iter().enumerate().any(|(i, v)| i != *v) || check.len() != doc.layers.len() {
        return false;
    }
    let new_order: Vec<u32> = order.iter().map(|i| doc.layers[*i].id).collect();
    if new_order == before && doc.layers[from].parent_id == target.parent {
        return false;
    }
    let mut old: Vec<Option<Layer>> = std::mem::take(&mut doc.layers).into_iter().map(Some).collect();
    doc.layers = order.iter().filter_map(|i| old[*i].take()).collect();
    if let Some(l) = doc.layers.iter_mut().find(|l| l.id == id) {
        l.parent_id = target.parent;
    }
    doc.active_layer = doc.find_layer_index(id).unwrap_or(0);
    true
}

fn flatten(doc: &Document, children: &HashMap<u32, Vec<usize>>, parent: u32, out: &mut Vec<usize>) {
    for i in children.get(&parent).into_iter().flatten() {
        if doc.layers[*i].kind == LayerKind::Group {
            flatten(doc, children, doc.layers[*i].id, out);
        }
        out.push(*i);
    }
}

/// The lines of the list from top to bottom.
fn lines(st: &AppState) -> Vec<Line> {
    let s = st.session();
    let doc = &s.doc;
    let state = &st.panels.layers;
    let mut out: Vec<Line> = Vec::new();
    let mut top = 0.0;
    let mut push = |kind: Kind, depth: usize, h: f32| {
        out.push(Line { kind, depth, top, h });
        top += h;
    };
    if let Some(f) = state.filter.as_ref().map(|f| f.text.trim().to_lowercase()).filter(|f| !f.is_empty()) {
        for (i, l) in doc.layers.iter().enumerate().rev().filter(|(_, l)| name(l).to_lowercase().contains(&f)) {
            push(Kind::Layer(i), 0, ROW);
            let _ = l;
        }
        return out;
    }
    let children = tree(doc);
    let active = (!doc.layers.is_empty()).then(|| s.active_layer_idx());
    // Pairs of a group and the next child to show.
    let mut stack: Vec<(u32, usize, usize)> = vec![(0, children.get(&0).map_or(0, Vec::len), 0)];
    while let Some((group, next, depth)) = stack.pop() {
        if next == 0 {
            continue;
        }
        let i = children[&group][next - 1];
        stack.push((group, next - 1, depth));
        let l = &doc.layers[i];
        push(Kind::Layer(i), depth, ROW);
        if active == Some(i) {
            if l.has_mask {
                push(Kind::Mask(i), depth + 1, CHILD_ROW);
            }
            if s.vector_masks.contains_key(&l.id) {
                push(Kind::VectorMask(i), depth + 1, CHILD_ROW);
            }
            if !state.closed_effects.contains(&l.id) {
                let effects = layer_style::effects(s, l);
                if !effects.is_empty() {
                    push(Kind::Effects(i), depth + 1, CHILD_ROW);
                    for e in effects {
                        push(Kind::Effect(i, e.at), depth + 1, CHILD_ROW);
                    }
                }
                if let Some(o) = s.smart_objects.get(&l.id) {
                    for f in 0..o.filters.len() {
                        push(Kind::Filter(i, f), depth + 1, CHILD_ROW);
                    }
                }
            }
        }
        if l.kind == LayerKind::Group && !state.closed_groups.contains(&l.id) {
            stack.push((l.id, children.get(&l.id).map_or(0, Vec::len), depth + 1));
        }
    }
    out
}

/// The place in the tree for a pointer at the position `[x, y]` of the list.
fn target_at(doc: &Document, lines: &[Line], id: u32, [x, y]: [f32; 2]) -> Option<Target> {
    let parents = parents(doc);
    let rows: Vec<(usize, usize, f32, f32)> = lines
        .iter()
        .enumerate()
        .filter_map(|(k, l)| match l.kind {
            Kind::Layer(i) => {
                // The lines of effects belong to the row above them.
                let end = lines[k + 1..].iter().find(|n| matches!(n.kind, Kind::Layer(_))).map_or_else(|| lines.last().map_or(0.0, |l| l.top + l.h), |n| n.top);
                Some((i, l.depth, l.top, end))
            }
            _ => None,
        })
        .collect();
    let k = rows.iter().rposition(|r| r.2 <= y).unwrap_or(0);
    let (i, depth, top, end) = *rows.get(k)?;
    let l = &doc.layers[i];
    let next = rows.get(k + 1);
    let open_group = l.kind == LayerKind::Group && next.is_some_and(|n| n.1 > depth);
    let target = if l.kind == LayerKind::Group && l.id != id && y > top + ROW * 0.28 && y < top + ROW * 0.72 {
        Target { parent: l.id, above: None, below: None, mark: Mark::Row { y: top } }
    } else if y < top + (end - top) * 0.5 {
        Target { parent: parents[i], above: None, below: Some(l.id), mark: Mark::Line { y: top, depth } }
    } else if open_group {
        // Directly below the row of an open group: the top of the group.
        Target { parent: l.id, above: None, below: None, mark: Mark::Line { y: end, depth: depth + 1 } }
    } else {
        // At the end of a group, the horizontal position chooses the level.
        let lowest = next.map_or(0, |n| n.1.min(depth));
        let wanted = ((x - EYE_W) / INDENT).floor().max(0.0) as usize;
        let level = wanted.clamp(lowest, depth);
        let mut at = i;
        for _ in level..depth {
            at = doc.find_layer_index(parents[at])?;
        }
        Target { parent: parents[at], above: Some(doc.layers[at].id), below: None, mark: Mark::Line { y: end, depth: level } }
    };
    (!family(doc, id).contains(&target.parent) && target.above != Some(id) && target.below != Some(id)).then_some(target)
}

// ---- The chosen layers ----

/// The number of the open document and of all documents. If a document opens or closes, an old list does not count, because
/// another document can get the same number.
fn tab(st: &AppState) -> [usize; 2] {
    [st.active, st.docs.len()]
}

/// The ids of the chosen layers from the bottom to the top. Without a longer list, this is the active layer.
pub fn selection(st: &AppState) -> Vec<u32> {
    let Some(active) = st.active_layer_id() else { return Vec::new() };
    let (place, list) = &st.panels.layers.chosen;
    if *place != tab(st) || !list.contains(&active) {
        return vec![active];
    }
    st.session().doc.layers.iter().map(|l| l.id).filter(|id| list.contains(id)).collect()
}

/// The chosen layers and the layers with a link to them.
pub fn linked(st: &AppState) -> Vec<u32> {
    let s = st.session();
    let mut ids = selection(st);
    for link in &s.v5.compositor.links {
        if link.iter().any(|id| ids.contains(id)) {
            ids.extend(link);
        }
    }
    let mut out: Vec<u32> = Vec::new();
    for id in ids.into_iter().filter(|id| s.doc.find_layer_index(*id).is_some()) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// The layers that move together with the chosen ones: linked layers, and the content of groups.
pub fn moving(st: &AppState) -> Vec<u32> {
    let s = st.session();
    let mut out: Vec<u32> = Vec::new();
    for id in linked(st) {
        for id in family(&s.doc, id) {
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

fn is_linked(s: &StudioSession, id: u32) -> bool {
    s.v5.compositor.links.iter().any(|g| g.len() > 1 && g.contains(&id))
}

/// Changes the list of chosen layers after a press on the layer `id`, in the list or on the stage.
pub fn choose(st: &mut AppState, id: u32, pick: Pick) {
    let Some(old) = st.active_layer_id() else { return };
    let mut list = selection(st);
    let mut active = id;
    match pick {
        Pick::One => list = vec![id],
        Pick::Toggle if !list.contains(&id) => list.push(id),
        Pick::Toggle => {
            // One layer always stays chosen.
            if list.len() > 1 {
                list.retain(|i| *i != id);
            }
            active = if list.contains(&old) { old } else { list.last().copied().unwrap_or(id) };
        }
        Pick::Range => {
            let doc = &st.session().doc;
            let rows: Vec<u32> = lines(st).iter().filter_map(|l| if let Kind::Layer(i) = l.kind { Some(doc.layers[i].id) } else { None }).collect();
            let place = |id: u32| rows.iter().position(|r| *r == id);
            if let (Some(a), Some(b)) = (place(old), place(id)) {
                list = rows[a.min(b)..=a.max(b)].to_vec();
                // The active layer stays, so that the next press changes the same range.
                active = old;
            }
        }
    }
    st.panels.layers.chosen = (tab(st), list);
    if let Some(i) = st.session().doc.find_layer_index(active) {
        st.select_layer(i);
    }
}

/// Makes a list of layers the chosen layers. The active layer must be one of them.
pub fn choose_list(st: &mut AppState, ids: Vec<u32>) {
    st.panels.layers.chosen = (tab(st), ids);
}

fn choose_all(st: &mut AppState) {
    let all = st.session().doc.layers.iter().map(|l| l.id).collect();
    st.panels.layers.chosen = (tab(st), all);
}

fn choose_similar(st: &mut AppState) {
    let Some(kind) = st.active_layer().map(|l| l.kind) else { return };
    let all = st.session().doc.layers.iter().filter(|l| l.kind == kind).map(|l| l.id).collect();
    st.panels.layers.chosen = (tab(st), all);
}

/// Runs an engine command for all chosen layers. It makes one undo step.
fn run_chosen(st: &mut AppState, id: &str) -> bool {
    let ids = selection(st);
    st.run(id, json!({"layers": ids}))
}

/// Changes all chosen layers from a control. See [`AppState::edit`].
fn edit_chosen(st: &mut AppState, label: &str, phase: Edit, differs: impl Fn(&Layer) -> bool, f: impl Fn(&mut Layer)) {
    let ids = selection(st);
    let changed = st.session().doc.layers.iter().any(|l| ids.contains(&l.id) && differs(l));
    st.edit(label, phase, changed, |s| s.doc.layers.iter_mut().filter(|l| ids.contains(&l.id)).for_each(f));
}

/// Changes a layer in one undo step. If the layer is one of the chosen layers, all of them change.
fn change_all(st: &mut AppState, label: &str, id: u32, f: impl Fn(&mut Layer)) {
    st.commit_typing();
    let chosen = selection(st);
    let ids = if chosen.contains(&id) { chosen } else { vec![id] };
    st.edit_once(label, |s| s.doc.layers.iter_mut().filter(|l| ids.contains(&l.id)).for_each(f));
}

/// Links the chosen layers, or removes the link if they have one.
fn toggle_link(st: &mut AppState) {
    let s = st.session();
    let linked = selection(st).iter().all(|id| is_linked(s, *id));
    run_chosen(st, if linked { "layer.unlinkLayers" } else { "layer.linkLayers" });
}

/// Moves a layer in the list, and the other chosen layers with it. They keep their order.
fn move_chosen(doc: &mut Document, ids: &[u32], target: &Target) -> bool {
    let content: Vec<u32> = ids.iter().flat_map(|id| family(doc, *id).into_iter().skip(1)).collect();
    // The content of a chosen group moves with the group.
    let ids: Vec<u32> = doc.layers.iter().map(|l| l.id).filter(|id| ids.contains(id) && !content.contains(id)).collect();
    let siblings: Vec<u32> = tree(doc).get(&target.parent).into_iter().flatten().map(|i| doc.layers[*i].id).collect();
    let place = |id: Option<u32>| id.and_then(|id| siblings.iter().position(|s| *s == id));
    // A sibling that moves too cannot mark the place, so the next one that stays does it.
    let free = |id: &&u32| !ids.contains(id);
    let mut next = *target;
    if let Some(k) = place(target.above) {
        next.above = siblings[k..].iter().find(free).copied();
    } else if let Some(k) = place(target.below) {
        next.below = siblings[..=k].iter().rev().find(free).copied();
        if next.below.is_none() {
            next.above = siblings.iter().find(free).copied();
        }
    }
    let mut changed = false;
    if next.above.is_some() {
        for id in ids.iter().rev() {
            changed |= move_layer(doc, *id, &next);
            next.above = Some(*id);
        }
    } else {
        for id in &ids {
            changed |= move_layer(doc, *id, &next);
            next.below = Some(*id);
        }
    }
    changed
}

// ---- Actions ----

/// Changes one layer in one undo step.
fn change(st: &mut AppState, label: &str, id: u32, f: impl FnOnce(&mut Layer)) {
    st.commit_typing();
    if st.session().doc.find_layer_index(id).is_some() {
        st.edit_once(label, |s| {
            if let Some(l) = s.doc.layers.iter_mut().find(|l| l.id == id) {
                f(l);
            }
        });
    }
}

fn drop_layer(st: &mut AppState, id: u32, target: &Target) {
    // The test with a copy of the order costs less than an undo step without a change.
    let mut order = StudioSession::new_blank("", 1, 1, Rgba8::transparent()).doc;
    order.layers = st
        .session()
        .doc
        .layers
        .iter()
        .map(|l| {
            let mut c = Layer::new_raster(l.id, &l.name, 1, 1, Rgba8::transparent());
            (c.kind, c.parent_id) = (l.kind, l.parent_id);
            c
        })
        .collect();
    let chosen = selection(st);
    let ids = if chosen.contains(&id) { chosen } else { vec![id] };
    if move_chosen(&mut order, &ids, target) {
        st.edit_once("Reorder Layer", |s| {
            move_chosen(&mut s.doc, &ids, target);
            s.doc.active_layer = s.doc.find_layer_index(id).unwrap_or(0);
        });
        if target.parent != 0 {
            st.panels.layers.closed_groups.remove(&target.parent);
        }
    }
}

fn rename(st: &mut AppState, id: u32, new_name: &str) {
    let new_name = new_name.trim();
    let same = st.session().doc.layers.iter().find(|l| l.id == id).is_none_or(|l| l.name == new_name.as_bytes());
    if !new_name.is_empty() && !same {
        let new_name = new_name.to_string();
        change(st, "Rename Layer", id, |l| l.name = new_name.into_bytes());
    }
}

/// How a new selection changes the old one, from the modifier keys. The engine uses the same names.
pub fn way(mods: Mods) -> &'static str {
    match (mods.shift, mods.alt) {
        (true, true) => "intersect",
        (true, false) => "add",
        (false, true) => "subtract",
        (false, false) => "new",
    }
}

/// The platform command key: Command on a Mac, Ctrl on other systems.
pub fn command(mods: Mods) -> bool {
    mods.cmd || mods.ctrl
}

/// The left edges of the picture of a layer and of the picture of its mask in a row.
#[derive(Clone, Copy, Debug)]
struct Pictures {
    layer: f32,
    mask: Option<f32>,
}

/// A press on a row. The modifier keys and the place in the row select the action.
fn press(st: &mut AppState, lines: &[Line], k: usize, id: u32, at: [f32; 2], mods: Mods, pictures: Pictures) {
    let on = |x: f32| at[0] >= x && at[0] < x + 36.0;
    let on_mask = pictures.mask.is_some_and(on);
    if command(mods) && (on_mask || on(pictures.layer)) {
        let source = if on_mask { "select.layerMask" } else { "select.layerTransparency" };
        st.run(source, json!({"layerId": id, "mode": way(mods)}));
        return;
    }
    if on_mask && mods.shift {
        return change(st, "Mask Visibility", id, |l| l.flags.mask_enabled ^= true);
    }
    if mods.alt
        && let Some(upper) = above_border(st, lines, k, at[1])
    {
        return change(st, "Clipping Mask", upper, |l| l.flags.clipped ^= true);
    }
    // The picture that the person presses is the target of the brush. Alt also shows the mask on the stage.
    let shown = st.view.mask.take();
    if on_mask {
        st.tools.paint.on_mask = true;
        st.view.mask = (mods.alt && shown != Some(id)).then_some(id);
    } else if on(pictures.layer) || st.active_layer_id() != Some(id) {
        st.tools.paint.on_mask = false;
    }
    if shown != st.view.mask {
        st.touch();
    }
    if on_mask {
        return choose(st, id, Pick::One);
    }
    let pick = match mods {
        Mods { shift: true, .. } => Pick::Range,
        m if command(m) => Pick::Toggle,
        _ => st.panels.layers.pick,
    };
    press_row(st, id, pick);
}

/// The layer directly above the border between two rows, if a position in the list is near this border.
fn above_border(st: &AppState, lines: &[Line], k: usize, y: f32) -> Option<u32> {
    const NEAR: f32 = 6.0;
    let line = lines.get(k)?;
    let upper = if y > line.top + line.h - NEAR {
        k
    } else if y < line.top + NEAR {
        k.checked_sub(1)?
    } else {
        return None;
    };
    // The lowest row has no layer below it.
    let more = lines[upper + 1..].iter().any(|l| matches!(l.kind, Kind::Layer(_)));
    match lines[upper].kind {
        Kind::Layer(i) if more => st.session().doc.layers.get(i).map(|l| l.id),
        _ => None,
    }
}

/// Changes the chosen layers. The second press in a short time opens the text field for the name.
fn press_row(st: &mut AppState, id: u32, pick: Pick) {
    let now = Instant::now();
    let double = st.panels.layers.last_press.is_some_and(|(k, t)| k == id && now.duration_since(t).as_millis() < 400);
    st.panels.layers.last_press = (!double).then_some((id, now));
    if st.session().doc.find_layer_index(id).is_none() {
        return;
    }
    choose(st, id, pick);
    if double && pick == Pick::One {
        start_rename(st, id);
    }
}

fn start_rename(st: &mut AppState, id: u32) {
    if let Some(l) = st.session().doc.layers.iter().find(|l| l.id == id) {
        let old = name(l);
        st.begin_typing(&format!("ly-name-{id}"), &old, move |st, text| rename(st, id, text));
    }
}

fn row_drag(st: &mut AppState, lines: &Rc<Vec<Line>>, k: usize, id: u32, pictures: Pictures, d: &Drag) {
    let at = [d.x, lines.get(k).map_or(0.0, |l| l.top) + d.y];
    match d.phase {
        Phase::Down => {
            st.controls.open_select = None;
            if !st.is_typing_layer(id) {
                st.commit_typing();
            }
            st.panels.layers.drag = Some(RowDrag { id, start: at, live: false, target: None });
        }
        Phase::Move => {
            let filtered = st.panels.layers.filter.as_ref().is_some_and(|f| !f.text.trim().is_empty());
            let target = target_at(&st.session().doc, lines, id, at);
            if let Some(drag) = &mut st.panels.layers.drag
                && !filtered
                && (drag.live || (at[1] - drag.start[1]).abs() > 4.0)
            {
                drag.live = true;
                drag.target = target;
            }
        }
        Phase::Up => {
            let Some(drag) = st.panels.layers.drag.take() else { return };
            if d.cancelled() {
                return;
            }
            if !drag.live {
                press(st, lines, k, id, drag.start, d.press_mods(), pictures);
            } else if let Some(t) = drag.target {
                drop_layer(st, id, &t);
            }
        }
    }
}

impl AppState {
    fn is_typing_layer(&self, id: u32) -> bool {
        self.controls.typing.as_ref().is_some_and(|t| t.key == format!("ly-name-{id}"))
    }
}

/// Shows only one layer and what it needs. A second call shows the layers that were visible before.
fn solo(st: &mut AppState, id: u32) {
    let doc = &st.session().doc;
    let mut keep = family(doc, id);
    let mut at = id;
    for _ in 0..64 {
        match doc.layers.iter().find(|l| l.id == at).map(|l| l.parent_id).filter(|p| *p != 0) {
            Some(p) => {
                keep.push(p);
                at = p;
            }
            None => break,
        }
    }
    let alone = doc.layers.iter().all(|l| l.flags.visible == keep.contains(&l.id));
    let visible: Vec<u32> = doc.layers.iter().filter(|l| l.flags.visible).map(|l| l.id).collect();
    // Without a list from the first call, all layers become visible.
    let before = st.panels.layers.alone.take().filter(|(k, _)| alone && *k == id).map(|(_, list)| list);
    if !alone {
        st.panels.layers.alone = Some((id, visible));
    }
    st.edit_once(if alone { "Show All Layers" } else { "Show Only Layer" }, |s| {
        for l in &mut s.doc.layers {
            l.flags.visible = if alone { before.as_ref().is_none_or(|list| list.contains(&l.id)) } else { keep.contains(&l.id) };
        }
    });
}

// ---- View ----

pub fn header(ui: &Ui) -> Option<El> {
    let st = ui.s;
    let has_layers = !st.session().doc.layers.is_empty();
    let filter = st.panels.layers.filter.is_some();
    let open = ui.is_open(MORE);
    let dup = ui.icon_btn_sm("ly-dup", &icons::COPY, "Duplicate layer", Look::enabled(has_layers));
    let dup = if has_layers {
        dup.on_press(|st: &mut AppState| {
            run_chosen(st, "layer.duplicateLayer");
        })
    } else {
        dup
    };
    Some(
        row()
            .gap(2.0)
            .items_center()
            .child(dup)
            .child(ui.icon_btn_sm("ly-search", &icons::SEARCH, "Find layers by name", Look::on(filter)).on_press(move |st: &mut AppState| {
                st.panels.layers.filter = (!filter).then(|| TextEdit::new(""));
            }))
            .child(ui.icon_btn_sm(MORE, &icons::MORE, "More layer actions", Look::on(open)).on_press(move |st: &mut AppState| {
                st.commit_typing();
                st.controls.open_select = (!open).then(|| MORE.to_string());
            })),
    )
}

pub fn view(ui: &Ui) -> El {
    let st = ui.s;
    // The shell gives the panel the complete width, so the panel has its own space at the sides.
    let mut out = col().w_full().h_full().px(size::PAD);
    if let Some(f) = &st.panels.layers.filter {
        out = out.child(
            ui.input("ly-filter", f, "Layer name", W, |st: &mut AppState| st.panels.layers.filter.get_or_insert_with(|| TextEdit::new(""))).mt(2.0),
        );
        out = out.child(ui.gap(8.0));
    }
    let Some(l) = st.active_layer() else {
        return out
            .child(ui.empty(
                "No layers",
                "A layer holds pixels, text, a shape or an adjustment. Add a layer to start.",
                Some(ui.btn("ly-new", "New layer", crate::ui::Button::Secondary).on_press(|st: &mut AppState| {
                    st.cmd("layer.new.layer");
                })),
            ))
            .child(overlays(ui));
    };
    out = out.child(blend_row(ui, l)).child(ui.gap(8.0)).child(lock_row(ui, l)).child(ui.gap(8.0)).child(ui.hr());
    if st.panels.layers.pick != Pick::One {
        let ways = [Pick::One, Pick::Toggle, Pick::Range];
        let now = ways.iter().position(|p| *p == st.panels.layers.pick).unwrap_or(0);
        let ways = ui.segmented("ly-pick", &["One", "Add or remove", "Range"], now, W, move |st: &mut AppState, i| {
            st.panels.layers.pick = ways.get(i).copied().unwrap_or_default();
        });
        out = out.child(ui.gap(6.0)).child(ways).child(ui.gap(6.0)).child(ui.hr());
    }
    out.child(ui.panel_body("ly-list", list(ui))).child(ui.hr()).child(footer(ui, l)).child(overlays(ui))
}

fn blend_row(ui: &Ui, l: &Layer) -> El {
    let modes = mode_list(l.kind == LayerKind::Group);
    let field_w = Ui::num_field_w("Opacity", "100%");
    let list_w = W - 8.0 - field_w;
    let mode = ui.select_inline("ly-blend", &modes.names, modes.index_of(l.blend), list_w, move |st: &mut AppState, i| {
        if let Some(Some(m)) = modes.modes.get(i) {
            let m = *m;
            // Only a group can use Pass Through.
            let fits = move |l: &Layer| m != BlendMode::PassThrough || l.kind == LayerKind::Group;
            edit_chosen(st, "Blend Mode", Edit::Begin, |_| false, |_| {});
            edit_chosen(st, "Blend Mode", Edit::End, |l| l.blend != m && fits(l), |l| if fits(l) { l.blend = m });
        }
    });
    let opacity = ui.num_field("ly-opacity", "Opacity", Num::percent(percent(l.opacity)), field_w, |st: &mut AppState, v, phase| {
        let v = byte(v);
        edit_chosen(st, "Opacity", phase, |l| l.opacity != v, |l| l.opacity = v);
    });
    row().w(W).gap(8.0).child(mode).child(opacity)
}

fn lock_row(ui: &Ui, l: &Layer) -> El {
    let f = l.flags;
    let all = f.locked_all;
    let mut locks = row().gap(2.0).items_center().child(row().w(34.0).child(text("Lock").font(TY).color(ui.t.text3)));
    let buttons: [(&str, &'static Icon, &str, bool, fn(&mut Layer, bool)); 4] = [
        ("flg-alpha", &icons::ALPHA_LOCK, "Lock transparent pixels", f.alpha_lock, |l, on| l.flags.alpha_lock = on),
        ("flg-pixels", &icons::BRUSH, "Lock image pixels", f.locked_pixels, |l, on| l.flags.locked_pixels = on),
        ("flg-pos", &icons::MOVE, "Lock position", f.locked_position, |l, on| l.flags.locked_position = on),
        ("flg-lock", &icons::LOCK, "Lock all", all, |l, on| l.flags.locked_all = on),
    ];
    for (key, ic, help, on, set) in buttons {
        // "Lock all" contains the other three locks.
        let contained = all && key != "flg-lock";
        let b = ui.icon_btn_sm(key, ic, help, if contained { Look::Disabled } else { Look::on(on) });
        let id = l.id;
        locks = locks.child(if contained { b } else { b.on_press(move |st: &mut AppState| change_all(st, "Lock Layer", id, |l| set(l, !on))) });
    }
    let field_w = Ui::num_field_w("Opacity", "100%");
    let fill = ui.num_field("ly-fill", "Fill", Num::percent(percent(l.fill_opacity)), field_w, |st: &mut AppState, v, phase| {
        let v = byte(v);
        edit_chosen(st, "Fill Opacity", phase, |l| l.fill_opacity != v, |l| l.fill_opacity = v);
    });
    row().w(W).h(size::FIELD_H).items_center().justify_between().child(locks).child(fill)
}

fn list(ui: &Ui) -> El {
    let st = ui.s;
    let lines = Rc::new(lines(st));
    let mut out = col().w(W).py(4.0);
    if lines.is_empty() {
        let filter = st.panels.layers.filter.as_ref().map_or("", |f| f.text.trim());
        return out.child(row().w(W).h(64.0).center().child(ui.hint(measure::fit(&format!("No layer name contains “{filter}”."), W - 16.0, 11.0, 450.0))));
    }
    let doc = &st.session().doc;
    let hidden = hidden_layers(doc);
    for (k, line) in lines.iter().enumerate() {
        out = out.child(match line.kind {
            Kind::Layer(i) => layer_row(ui, &lines, k, &doc.layers[i], line.depth, hidden.contains(&doc.layers[i].id)),
            Kind::Mask(i) => mask_row(ui, &doc.layers[i], line.depth),
            Kind::VectorMask(i) => vector_mask_row(ui, &doc.layers[i], line.depth),
            Kind::Effects(i) => effects_row(ui, &doc.layers[i], line.depth),
            Kind::Effect(i, at) => effect_row(ui, &doc.layers[i], at, line.depth),
            Kind::Filter(i, f) => filter_row(ui, &doc.layers[i], f, line.depth),
        });
    }
    if let Some(mark) = st.panels.layers.drag.as_ref().filter(|d| d.live).and_then(|d| d.target).map(|t| t.mark) {
        out = out.child(match mark {
            Mark::Line { y, depth } => {
                let x = EYE_W + depth as f32 * INDENT;
                el().absolute(x, (y + 4.0 - 1.0).max(0.0)).size(W - x, 2.0).radius(1.0).fill(ui.t.accent)
            }
            Mark::Row { y } => el().absolute(0.0, y + 4.0).size(W, ROW).radius(size::R_FIELD).border(2.0, ui.t.accent),
        });
    }
    out
}

/// The layers that do not appear because they or a group around them are hidden.
fn hidden_layers(doc: &Document) -> HashSet<u32> {
    let mut out: HashSet<u32> = HashSet::new();
    for l in doc.layers.iter().filter(|l| !l.flags.visible) {
        out.extend(family(doc, l.id));
    }
    out
}

fn eye(ui: &Ui, key: String, on: bool, what: &str) -> El {
    let help = format!("{} {what}", if on { "Hide" } else { "Show" });
    ui.icon_btn_sm(key, if on { &icons::EYE } else { &icons::EYE_OFF }, &help, Look::Idle)
}

fn doc_color(c: Rgba8) -> Color {
    rgba(c.r, c.g, c.b, c.a as f32 / 255.0)
}

/// The picture of a layer: its pixels, the color of a solid fill, or the icon of its kind.
fn picture(ui: &Ui, l: &Layer) -> El {
    const SIZE: [f32; 2] = [34.0, 24.0];
    let t = ui.t;
    if l.kind == LayerKind::Group {
        return ui.icon(&icons::FOLDER, 18.0, t.text2);
    }
    let tile = || el().size(SIZE[0], SIZE[1]).radius(3.0).fill(t.control).border(1.0, t.line_strong);
    match (l.kind, l.fill) {
        (LayerKind::Fill, FillSpec::Solid { color }) => return tile().fill(doc_color(color)),
        (LayerKind::Text, _) => return tile().child(row().size(SIZE[0], SIZE[1]).center().child(icon(&icons::TYPE, 14.0).color(t.text2))),
        _ => {}
    }
    match ui.s.thumb(l.id).and_then(|p| p.px) {
        Some(px) => {
            let mut e = ui.thumb(&px, SIZE[0], SIZE[1]);
            if l.kind == LayerKind::SmartObject {
                let mark = row().absolute(SIZE[0] - 13.0, SIZE[1] - 13.0).size(12.0, 12.0).radius(3.0).fill(t.raised).center();
                e = e.child(mark.child(icon(&icons::SMART_OBJECT, 10.0).color(t.text)));
            }
            e
        }
        None => tile().child(row().size(SIZE[0], SIZE[1]).center().child(icon(kind_icon(l), 14.0).color(t.text2))),
    }
}

fn mask_picture(ui: &Ui, l: &Layer) -> Option<El> {
    let px = ui.s.thumb(l.id)?.mask?;
    let mut e = ui.thumb(&px, 34.0, 24.0);
    if !l.flags.mask_enabled {
        let c = ui.t.danger;
        let cross = Shape::new().line([4.0, 3.0], [30.0, 21.0], 1.5, LineCap::Round, c).line([30.0, 3.0], [4.0, 21.0], 1.5, LineCap::Round, c);
        e = e.child(canvas(cross).absolute(0.0, 0.0).size(34.0, 24.0).inert());
    }
    Some(e)
}

fn layer_row(ui: &Ui, lines: &Rc<Vec<Line>>, k: usize, l: &Layer, depth: usize, hidden: bool) -> El {
    let st = ui.s;
    let t = ui.t;
    let id = l.id;
    let f = l.flags;
    let active = st.active_layer_id() == Some(id);
    let chosen = selection(st);
    let (several, chosen) = (chosen.len() > 1, chosen.contains(&id));
    let dragged = st.panels.layers.drag.as_ref().is_some_and(|d| d.live && d.id == id);
    let (fg, fg2) = if hidden || dragged { (t.text3, t.text3) } else { (t.text, t.text2) };

    let mut r = row()
        .key(format!("ly-row-{id}"))
        .role("option")
        .w(W)
        .h(ROW)
        .gap(6.0)
        .items_center()
        .radius(size::R_FIELD)
        .fill(if chosen { t.selection } else { Color::TRANSPARENT })
        .hover(if chosen { t.selection } else { t.hover })
        .hit();
    // With more than one chosen layer, a frame marks the active one.
    if several && active {
        r = r.border(1.0, t.accent);
    }
    let shown = f.visible;
    // Label color, eye and indentation.
    let label = LABELS.get(f.color_label as usize).filter(|_| f.color_label > 0);
    let strip = el().w(3.0).h(ROW - 8.0).radius(1.5).fill(label.map_or(Color::TRANSPARENT, |(_, c)| rgb(c[0], c[1], c[2])));
    r = r.child(row().w(EYE_W - 6.0).h(ROW).items_center().child(strip).child(eye(ui, format!("ly-eye-{id}"), f.visible, "layer").on_press(move |st: &mut AppState, tx: &mut Tx| {
        if tx.mods().alt {
            return solo(st, id);
        }
        change_all(st, "Layer Visibility", id, |l| l.flags.visible = !shown);
    })));
    let mut used = EYE_W;
    if depth > 0 {
        let w = depth as f32 * INDENT;
        r = r.child(el().w(w - 6.0).h(1.0));
        used += w;
    }
    if f.clipped {
        r = r.child(ui.icon(&icons::CLIP, 14.0, fg2).help("Clipped to the layer below"));
        used += 20.0;
    }
    if l.kind == LayerKind::Group {
        let closed = st.panels.layers.closed_groups.contains(&id);
        r = r.child(
            row()
                .key(format!("ly-fold-{id}"))
                .role("button")
                .size(16.0, 24.0)
                .center()
                .radius(4.0)
                .hover(t.press)
                .hit()
                .help(if closed { "Open group" } else { "Close group" })
                .on_press(move |st: &mut AppState| {
                    let g = &mut st.panels.layers.closed_groups;
                    if !g.remove(&id) {
                        g.insert(id);
                    }
                })
                .child(icon(if closed { &icons::CHEVRON_RIGHT } else { &icons::CHEVRON_DOWN }, 14.0).color(fg2)),
        );
        used += 22.0;
    }
    r = r.child(picture(ui, l));
    let mut pictures = Pictures { layer: used, mask: None };
    used += if l.kind == LayerKind::Group { 24.0 } else { 40.0 };
    if let Some(mut m) = l.has_mask.then(|| mask_picture(ui, l)).flatten() {
        if active && st.tools.paint.on_mask {
            m = m.border(1.5, t.accent);
        }
        r = r.child(m.key(format!("ly-mask-{id}")).help(if f.mask_enabled { "Layer mask" } else { "Layer mask (off)" }));
        pictures.mask = Some(used);
        used += 40.0;
    }
    let lines = lines.clone();
    r = r.on_drag(move |st: &mut AppState, d: &mut Drag, _| row_drag(st, &lines, k, id, pictures, d));

    // Signs at the right end.
    let mut signs = row().gap(6.0).items_center();
    let mut signs_w = 0.0;
    let mode = (l.blend != BlendMode::Normal && !(l.kind == LayerKind::Group && l.blend == BlendMode::PassThrough)).then(|| StudioSession::blend_mode_label(l.blend));
    let opacity = (l.opacity != 255).then(|| format!("{}%", percent(l.opacity)));
    let note: Vec<String> = mode.map(str::to_string).into_iter().chain(opacity).collect();
    if !note.is_empty() && !ui.is_typing(&format!("ly-name-{id}")) {
        let note = measure::fit(&note.join(" "), 78.0, 11.0, 450.0);
        signs_w += measure::small(&note).ceil() + 6.0;
        signs = signs.child(text(note).font(TY_SMALL).color(t.text3));
    }
    if layer_style::has_effects(st.session(), l) {
        let closed = st.panels.layers.closed_effects.contains(&id);
        let w = measure::width("fx", 11.0, 600.0).ceil() + 8.0;
        signs = signs.child(
            row()
                .key(format!("ly-fx-{id}"))
                .role("button")
                .w(w)
                .h(18.0)
                .radius(4.0)
                .center()
                .hover(t.press)
                .hit()
                .help(if active { "Show or hide the list of effects" } else { "The layer has effects" })
                .on_press(move |st: &mut AppState| {
                    if let Some(i) = st.session().doc.find_layer_index(id) {
                        st.select_layer(i);
                    }
                    let c = &mut st.panels.layers.closed_effects;
                    if closed || !active {
                        c.remove(&id);
                    } else {
                        c.insert(id);
                    }
                })
                .child(text("fx").font(TY_SMALL_MED).color(fg2)),
        );
        signs_w += w + 6.0;
    }
    if is_linked(st.session(), id) {
        signs = signs.child(ui.icon(&icons::LINK, 12.0, t.text3).help("Linked with other layers"));
        signs_w += 18.0;
    }
    if f.locked_all || f.locked_pixels || f.locked_position || f.alpha_lock {
        signs = signs.child(ui.icon(&icons::LOCK, 12.0, t.text3).help(if f.locked_all { "Locked" } else { "Partly locked" }));
        signs_w += 18.0;
    }

    let name_w = (W - used - signs_w - 8.0).max(24.0);
    if ui.is_typing(&format!("ly-name-{id}")) {
        return r.child(ui.input("typing-input", &st.controls.typing_edit.0, "Name", name_w + signs_w, |st: &mut AppState| &mut st.controls.typing_edit.0));
    }
    let shown = measure::fit(&name(l), name_w, 12.0, 450.0);
    r.child(row().w(name_w).help(kind_label(l).to_string()).child(text(shown).font(TY).color(fg))).child(signs)
}

/// One indented line below the active layer with its own eye button.
#[allow(clippy::too_many_arguments)]
fn child_row(ui: &Ui, key: String, depth: usize, shown: bool, eye_button: Option<El>, ic: Option<&'static Icon>, label: &str, right: El, right_w: f32) -> El {
    let t = ui.t;
    let left = EYE_W + depth as f32 * INDENT;
    let mut r = row().key(key).w(W).h(CHILD_ROW).gap(6.0).items_center().radius(size::R_FIELD).hover(t.hover).hit();
    r = r.child(row().w(left - 6.0).h(CHILD_ROW).justify_end().items_center().child(eye_button.unwrap_or_else(|| el().size(24.0, 1.0))));
    if let Some(ic) = ic {
        r = r.child(ui.icon(ic, 14.0, if shown { t.text2 } else { t.text3 }));
    }
    let icon_w = if ic.is_some() { 20.0 } else { 0.0 };
    let label = measure::fit(label, W - left - icon_w - right_w - 6.0, 12.0, 450.0);
    r.child(row().grow(1.0).child(text(label).font(TY).color(if shown { t.text2 } else { t.text3 }))).child(right)
}

fn mask_row(ui: &Ui, l: &Layer, depth: usize) -> El {
    let id = l.id;
    let on = l.flags.mask_enabled;
    let button = eye(ui, "flg-mask".into(), on, "mask").on_press(move |st: &mut AppState| change(st, "Mask Visibility", id, |l| l.flags.mask_enabled ^= true));
    let right = row()
        .gap(2.0)
        .child(link_button(ui, id, false))
        .child(ui.icon_btn_sm("ly-mask-invert", &icons::INVERT, "Invert mask", Look::Idle).on_press(|st: &mut AppState| {
            st.cmd("layer.layerMask.invert");
        }))
        .child(ui.icon_btn_sm("ly-mask-delete", &icons::TRASH, "Delete mask", Look::Idle).on_press(|st: &mut AppState| {
            st.cmd("layer.layerMask.delete");
        }));
    child_row(ui, "ly-mask-row".into(), depth, on, Some(button), Some(&icons::MASK), "Layer mask", right, 82.0)
}

/// The button for the link between a layer and one of its masks. It is on while the mask moves with the layer.
fn link_button(ui: &Ui, id: u32, vector: bool) -> El {
    let links = mask_link::of(ui.s.session(), id);
    let on = if vector { links.vector } else { links.layer };
    let (key, mask) = if vector { ("ly-vmask-link", "vector") } else { ("ly-mask-link", "layer") };
    let help = if on { "The mask moves with the layer" } else { "The mask stays when the layer moves" };
    ui.icon_btn_sm(key, &icons::LINK, help, Look::on(on)).on_press(move |st: &mut AppState| {
        st.run("layer.linkMask", json!({"id": id, "mask": mask, "linked": !on}));
    })
}

fn vector_mask_row(ui: &Ui, l: &Layer, depth: usize) -> El {
    let delete = ui.icon_btn_sm("ly-vmask-delete", &icons::TRASH, "Delete vector mask", Look::Idle).on_press(|st: &mut AppState| {
        st.cmd("layer.vectorMask.delete");
    });
    let right = row().gap(2.0).child(link_button(ui, l.id, true)).child(delete);
    child_row(ui, "ly-vmask-row".into(), depth, true, None, Some(&icons::PEN), "Vector mask", right, 56.0)
}

fn effects_row(ui: &Ui, l: &Layer, depth: usize) -> El {
    let id = l.id;
    let on = layer_style::effects_on(ui.s.session(), l);
    let button = eye(ui, "ly-fx-all".into(), on, "all effects").on_press(move |st: &mut AppState| layer_style::toggle_all(st, id));
    let edit = ui.icon_btn_sm("ly-fx-edit", &icons::SLIDERS, "Edit layer style", Look::Idle).on_press(|st: &mut AppState| layer_style::open(st));
    child_row(ui, "ly-fx-row".into(), depth, on, Some(button), None, "Effects", edit, 30.0)
}

fn effect_row(ui: &Ui, l: &Layer, at: layer_style::EffectRef, depth: usize) -> El {
    let id = l.id;
    let on = layer_style::effect_on(ui.s.session(), l, at) && layer_style::effects_on(ui.s.session(), l);
    let button = eye(ui, format!("ly-fx-eye-{}", at.key()), on, "effect").on_press(move |st: &mut AppState| layer_style::toggle_effect(st, id, at));
    let row = child_row(ui, format!("ly-fx-item-{}", at.key()), depth + 1, on, Some(button), None, at.name(), el().size(1.0, 1.0), 4.0);
    // The name opens the window with this effect.
    row.on_press(move |st: &mut AppState| layer_style::open_effect(st, at))
}

fn filter_row(ui: &Ui, l: &Layer, i: usize, depth: usize) -> El {
    let entry = ui.s.session().smart_objects.get(&l.id).and_then(|o| o.filters.get(i));
    let (label, on) = entry.map_or((String::new(), false), |f| (f.label.clone(), f.enabled));
    let button = eye(ui, format!("ly-sf-eye-{i}"), on, "filter").on_press(move |st: &mut AppState| {
        st.apply("layer.smartObjects.toggleFilter", &json!({"index": i}));
    });
    let right = ui.icon_btn_sm(format!("ly-sf-del-{i}"), &icons::TRASH, "Delete smart filter", Look::Idle).on_press(move |st: &mut AppState| {
        st.apply("layer.smartObjects.removeFilter", &json!({"index": i}));
    });
    child_row(ui, format!("ly-sf-{i}"), depth, on, Some(button), Some(&icons::SMART_OBJECT), &label, right, 30.0)
}

fn footer(ui: &Ui, l: &Layer) -> El {
    let command = |key: &str, ic: &'static Icon, help: &str, id: &'static str, on: bool| {
        let b = ui.icon_btn(key, ic, help, Look::enabled(on));
        if on {
            b.on_press(move |st: &mut AppState| {
                st.cmd(id);
            })
        } else {
            b
        }
    };
    let chosen = selection(ui.s);
    let several = chosen.len() > 1;
    let linked = chosen.iter().all(|id| is_linked(ui.s.session(), *id));
    let link = ui.icon_btn("ly-link", &icons::LINK, if linked { "Unlink layers" } else { "Link layers" }, if several || linked { Look::on(linked) } else { Look::Disabled });
    let link = if several || linked { link.on_press(toggle_link) } else { link };
    let all = |key: &str, ic: &'static Icon, help: &str, id: &'static str| {
        ui.icon_btn(key, ic, help, Look::Idle).on_press(move |st: &mut AppState| {
            run_chosen(st, id);
        })
    };
    let group = if several { all("ly-grp", &icons::FOLDER, "Group layers", "layer.groupLayers") } else { command("ly-grp", &icons::FOLDER, "New group", "layer.new.group", true) };
    let adjust = ui.is_open(ADJUST);
    row()
        .w(W)
        .h(ROW)
        .items_center()
        .justify_between()
        .child(link)
        .child(ui.icon_btn("ly-fx-dlg", &icons::STYLES, "Layer style", Look::Idle).on_press(|st: &mut AppState| {
            st.cmd("layer.layerStyle.dialog");
        }))
        .child(command("ly-msk", &icons::MASK, if l.has_mask { "The layer has a mask" } else { "Add layer mask" }, "layer.layerMask.revealAll", !l.has_mask))
        .child(ui.icon_btn(ADJUST, &icons::ADD_ADJUSTMENT, "New adjustment or fill layer", Look::on(adjust)).on_press(move |st: &mut AppState| {
            st.commit_typing();
            st.controls.open_select = (!adjust).then(|| ADJUST.to_string());
        }))
        .child(group)
        .child(command("ly-new", &icons::PLUS, "New layer", "layer.new.layer", true))
        .child(all("ly-del", &icons::TRASH, if several { "Delete layers" } else { "Delete layer" }, "layer.delete.layer"))
}

/// The commands for new adjustment and fill layers, in the order of the list.
const NEW_LAYERS: &[&str] = &[
    "layer.newFillLayer.solidColor",
    "layer.newFillLayer.gradient",
    "layer.newFillLayer.pattern",
    "",
    "layer.newAdjustmentLayer.brightnessContrast",
    "layer.newAdjustmentLayer.levels",
    "layer.newAdjustmentLayer.curves",
    "layer.newAdjustmentLayer.exposure",
    "",
    "layer.newAdjustmentLayer.vibrance",
    "layer.newAdjustmentLayer.hueSaturation",
    "layer.newAdjustmentLayer.colorBalance",
    "layer.newAdjustmentLayer.blackAndWhite",
    "layer.newAdjustmentLayer.photoFilter",
    "layer.newAdjustmentLayer.channelMixer",
    "layer.newAdjustmentLayer.colorLookup",
    "",
    "layer.newAdjustmentLayer.invert",
    "layer.newAdjustmentLayer.posterize",
    "layer.newAdjustmentLayer.threshold",
    "layer.newAdjustmentLayer.gradientMap",
    "layer.newAdjustmentLayer.selectiveColor",
];

fn new_layer_icon(id: &str) -> &'static Icon {
    match id.rsplit('.').next().unwrap_or("") {
        "solidColor" => &icons::BUCKET,
        "gradient" => &icons::GRADIENT,
        "pattern" => &icons::PATTERN,
        "brightnessContrast" => &icons::BRIGHTNESS,
        "levels" => &icons::LEVELS,
        "curves" => &icons::CURVES,
        "exposure" => &icons::EXPOSURE,
        "vibrance" => &icons::VIBRANCE,
        "hueSaturation" => &icons::HUE,
        "colorBalance" => &icons::BALANCE,
        "blackAndWhite" => &icons::BLACK_WHITE,
        "photoFilter" => &icons::PHOTO_FILTER,
        "channelMixer" => &icons::MIXER,
        "colorLookup" => &icons::LUT,
        "invert" => &icons::INVERT,
        "posterize" => &icons::POSTERIZE,
        "threshold" => &icons::THRESHOLD,
        "gradientMap" => &icons::GRADIENT_MAP,
        "selectiveColor" => &icons::SELECTIVE_COLOR,
        _ => &icons::ADJUSTMENTS,
    }
}

/// "New Levels Layer" becomes "Levels".
fn short_label(label: &str) -> &str {
    let s = label.trim_end_matches('…');
    let s = s.strip_prefix("New ").unwrap_or(s);
    s.strip_suffix(" Layer").unwrap_or(s)
}

fn menu_row(ui: &Ui, key: &str, ic: Option<&'static Icon>, label: &str, w: f32, on: bool) -> El {
    let t = ui.t;
    let mark = match ic {
        Some(ic) => ui.icon(ic, 14.0, if on { t.text2 } else { t.text3 }),
        None => el().size(14.0, 14.0),
    };
    let r = row().key(key.to_string()).role("menuitem").w(w).h(size::MENU_ROW_H).px(8.0).gap(8.0).radius(size::R_FIELD).items_center();
    let r = if on { r.hover(t.press).hit() } else { r };
    r.child(mark).child(text(measure::fit(label, w - 42.0, 12.0, 450.0)).font(TY).color(if on { t.text } else { t.text3 }))
}

fn divider(ui: &Ui, w: f32) -> El {
    el().w(w).h(9.0).child(el().absolute(4.0, 4.0).size(w - 8.0, 1.0).fill(ui.t.line))
}

fn card(ui: &Ui, key: &str, w: f32, h: f32, content: El) -> El {
    let t = ui.t;
    col().key(key.to_string())
        .w(w)
        .h(h)
        .padding(5.0)
        .radius(size::R_POPOVER)
        .fill(t.raised)
        .border(1.0, t.line_strong)
        .shadow(12.0, 32.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .scroll(scroll())
        .child(content)
}

/// The menus of the panel. The panel does not know its position in the window, so the menus are inside the panel.
fn overlays(ui: &Ui) -> El {
    let cover = |key: &str| {
        el().key(key.to_string()).absolute(0.0, 0.0).w_full().h_full().hit().on_press(|st: &mut AppState| st.controls.open_select = None)
    };
    if ui.is_open(MORE) {
        let w = 212.0;
        let (list, h) = more_menu(ui, w - 10.0);
        return cover("ly-more-layer").child(row().w_full().px(size::PAD).justify_end().child(card(ui, "ly-more-list", w, (h + 10.0).min(340.0), list)));
    }
    if ui.is_open(ADJUST) {
        let w = 232.0;
        let mut list = col().w(w - 10.0);
        let mut h = 0.0;
        for id in NEW_LAYERS {
            if id.is_empty() {
                list = list.child(divider(ui, w - 10.0));
                h += 9.0;
                continue;
            }
            let Some(spec) = commands::spec(id) else { continue };
            let id = *id;
            list = list.child(menu_row(ui, &format!("ly-add-{}", id.rsplit('.').next().unwrap_or(id)), Some(new_layer_icon(id)), short_label(spec.label), w - 10.0, true).on_press(move |st: &mut AppState| {
                st.cmd(id);
            }));
            h += size::MENU_ROW_H;
        }
        let h = (h + 10.0).min(300.0);
        return cover("ly-adj-layer")
            .child(col().w_full().h_full().justify_end().items_center().child(card(ui, "ly-adj-list", w, h, list)).child(el().w(1.0).h(ROW + 5.0)));
    }
    el().size(0.0, 0.0)
}

fn more_menu(ui: &Ui, w: f32) -> (El, f32) {
    let st = ui.s;
    let mut list = col().w(w);
    let mut h = 0.0;
    let Some(l) = st.active_layer() else {
        return (list.child(menu_row(ui, "ly-m-none", None, "No layers", w, false)), size::MENU_ROW_H);
    };
    let (id, smart) = (l.id, l.kind == LayerKind::SmartObject);
    let several = selection(st).len() > 1;
    let items: [(&str, Option<&'static Icon>, &str, &'static str, bool); 6] = [
        ("ly-m-dup", Some(&icons::COPY), "Duplicate layer", "layer.duplicateLayer", true),
        ("ly-m-merge", Some(&icons::MERGE), if several { "Merge layers" } else { "Merge down" }, "layer.mergeDown", several || commands::enabled(st, "layer.mergeDown")),
        ("ly-m-flatten", Some(&icons::LAYERS), "Flatten image", "layer.flattenImage", st.session().doc.layers.len() > 1),
        ("ly-m-raster", Some(&icons::GRID), "Rasterize", if smart { "layer.smartObjects.rasterize" } else { "layer.rasterizeLayer" }, l.kind != LayerKind::Raster && l.kind != LayerKind::Group && l.kind != LayerKind::Adjustment),
        ("ly-m-smart", Some(&icons::SMART_OBJECT), "Convert to smart object", "layer.smartObjects.convertToSmartObject", !smart),
        ("ly-m-style", Some(&icons::STYLES), "Blending options…", "layer.layerStyle.dialog", true),
    ];
    for (n, (key, ic, label, cmd, on)) in items.into_iter().enumerate() {
        if n == 3 || n == 5 {
            list = list.child(divider(ui, w));
            h += 9.0;
        }
        let r = menu_row(ui, key, ic, label, w, on);
        list = list.child(if on {
            r.on_press(move |st: &mut AppState| {
                st.controls.open_select = None;
                match cmd {
                    "layer.layerStyle.dialog" => layer_style::open_blend_if(st),
                    "layer.mergeDown" | "layer.duplicateLayer" => {
                        run_chosen(st, cmd);
                    }
                    _ => {
                        st.cmd(cmd);
                    }
                }
            })
        } else {
            r
        });
        h += size::MENU_ROW_H;
    }
    let alone = st.session().doc.layers.iter().filter(|l| l.flags.visible).count() <= 1;
    let clipped = l.flags.clipped;
    list = list
        .child(divider(ui, w))
        .child(menu_row(ui, "flg-clip", Some(&icons::CLIP), if clipped { "Release from the layer below" } else { "Clip to the layer below" }, w, true).on_press(move |st: &mut AppState| {
            st.controls.open_select = None;
            change_all(st, "Clipping Mask", id, |l| l.flags.clipped = !clipped);
        }))
        .child(menu_row(ui, "ly-several", Some(&icons::CHECK), "Select several layers", w, true).on_press(|st: &mut AppState| {
            st.controls.open_select = None;
            st.panels.layers.pick = Pick::Toggle;
        }))
        .child(menu_row(ui, "ly-m-all", Some(&icons::LAYERS), "Select all layers", w, true).on_press(|st: &mut AppState| {
            st.controls.open_select = None;
            choose_all(st);
        }))
        .child(menu_row(ui, "ly-m-similar", Some(&icons::LIST), "Select similar layers", w, true).on_press(|st: &mut AppState| {
            st.controls.open_select = None;
            choose_similar(st);
        }))
        .child(menu_row(ui, "ly-m-rename", Some(&icons::PENCIL), "Rename", w, true).on_press(move |st: &mut AppState| {
            st.controls.open_select = None;
            start_rename(st, id);
        }))
        .child(menu_row(ui, "ly-m-solo", Some(&icons::EYE), if alone { "Show all layers" } else { "Show only this layer" }, w, true).on_press(move |st: &mut AppState| {
            st.controls.open_select = None;
            solo(st, id);
        }))
        .child(divider(ui, w));
    h += 18.0 + 6.0 * size::MENU_ROW_H;
    let mut colors = row().w(w).h(30.0).px(8.0).items_center().justify_between();
    for (n, (label, c)) in LABELS.into_iter().enumerate() {
        let on = l.flags.color_label as usize == n;
        let mut s = row().key(format!("ly-label-{n}")).role("radio").size(20.0, 20.0).radius(5.0).center().help(label.to_string()).hover(ui.t.press).hit().on_press(move |st: &mut AppState| {
            st.controls.open_select = None;
            change_all(st, "Layer Color", id, |l| l.flags.color_label = n as u8);
        });
        if on {
            s = s.border(1.0, ui.t.text2);
        }
        let dot = el().size(12.0, 12.0).radius(3.0);
        colors = colors.child(s.child(if n == 0 { ui.icon(&icons::CLOSE, 12.0, ui.t.text2) } else { dot.fill(rgb(c[0], c[1], c[2])) }));
    }
    (list.child(colors), h + 30.0)
}

// ---- Scenes and tests ----

/// Puts three layers of the example into a group, with a mask and effects.
fn group_scene(st: &mut AppState) {
    st.cmd("layer.new.group");
    let Some(group) = st.active_layer_id() else { return };
    for id in [6, 7, 8] {
        let target = Target { parent: group, above: None, below: None, mark: Mark::Row { y: 0.0 } };
        move_layer(&mut st.session_mut().doc, id, &target);
    }
    if let Some(l) = st.session_mut().doc.layers.iter_mut().find(|l| l.id == group) {
        l.name = b"Title block".to_vec();
        l.flags.color_label = 5;
    }
    if let Some(i) = st.session().doc.find_layer_index(6) {
        st.select_layer(i);
        st.cmd("layer.layerMask.revealAll");
    }
    st.touch();
}

const SCENES: &[Scene] = &[
    ("layers_groups", |s| {
        s.panel = None;
        group_scene(s);
    }),
    ("layers_menu", |s| {
        s.panel = None;
        s.controls.open_select = Some(MORE.into());
    }),
    ("layers_new_adjustment", |s| {
        s.panel = None;
        s.controls.open_select = Some(ADJUST.into());
    }),
    ("layers_blend_modes", |s| {
        s.panel = None;
        s.controls.open_select = Some("ly-blend".into());
    }),
    ("layers_filter", |s| {
        s.panel = None;
        s.panels.layers.filter = Some(TextEdit::new("ti"));
    }),
    ("layers_drag", |s| {
        s.panel = None;
        group_scene(s);
        let target = target_at(&s.session().doc, &lines(s), 4, [80.0, 100.0]);
        s.panels.layers.drag = Some(RowDrag { id: 4, start: [0.0, 0.0], live: true, target });
    }),
    ("layers_several", |s| {
        s.panel = None;
        s.select_layer(6);
        choose(s, 6, Pick::Toggle);
        choose(s, 4, Pick::Toggle);
        toggle_link(s);
        s.panels.layers.pick = Pick::Toggle;
    }),
    ("layers_empty", |s| {
        s.panel = None;
        s.session_mut().doc.layers.clear();
        s.touch();
    }),
];

pub fn scenes() -> Vec<Scene> {
    SCENES.to_vec()
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime};

    use super::*;

    fn ids(doc: &Document) -> Vec<u32> {
        doc.layers.iter().map(|l| l.id).collect()
    }

    fn into(parent: u32) -> Target {
        Target { parent, above: None, below: None, mark: Mark::Row { y: 0.0 } }
    }

    fn group(st: &mut AppState) -> u32 {
        st.cmd("layer.new.group");
        st.active_layer_id().expect("a group")
    }

    #[test]
    fn a_layer_moves_into_a_group_and_out_again() {
        let mut st = AppState::new(true);
        let g = group(&mut st);
        drop_layer(&mut st, 4, &into(g));
        let doc = &st.session().doc;
        let at = doc.find_layer_index(4).expect("the layer");
        assert_eq!(doc.layers[at].parent_id, g);
        assert_eq!(doc.layers[at + 1].id, g, "a group is directly above its content");
        let steps = st.session().past.len();
        drop_layer(&mut st, 4, &Target { parent: 0, above: Some(1), below: None, mark: Mark::Row { y: 0.0 } });
        assert_eq!(st.session().past.len(), steps + 1);
        assert_eq!(ids(&st.session().doc)[0], 4, "below the layer with the number 1");
        assert_eq!(st.active_layer_id(), Some(4));
    }

    #[test]
    fn a_group_does_not_move_into_itself() {
        let mut st = AppState::new(true);
        let outer = group(&mut st);
        let inner = group(&mut st);
        drop_layer(&mut st, inner, &into(outer));
        let steps = st.session().past.len();
        let before = ids(&st.session().doc);
        drop_layer(&mut st, outer, &into(inner));
        drop_layer(&mut st, outer, &into(outer));
        assert_eq!(ids(&st.session().doc), before);
        assert_eq!(st.session().past.len(), steps, "no undo step without a change");
    }

    #[test]
    fn a_drop_at_the_same_place_makes_no_undo_step() {
        let mut st = AppState::new(true);
        let steps = st.session().past.len();
        drop_layer(&mut st, 4, &Target { parent: 0, above: Some(5), below: None, mark: Mark::Row { y: 0.0 } });
        assert_eq!(st.session().past.len(), steps);
    }

    #[test]
    fn the_list_starts_with_the_top_layer() {
        let st = AppState::new(true);
        let doc = &st.session().doc;
        let rows: Vec<u32> = lines(&st).iter().filter_map(|l| if let Kind::Layer(i) = l.kind { Some(doc.layers[i].id) } else { None }).collect();
        let mut expected = ids(doc);
        expected.reverse();
        assert_eq!(rows, expected);
    }

    #[test]
    fn a_closed_group_hides_its_content() {
        let mut st = AppState::new(true);
        let g = group(&mut st);
        drop_layer(&mut st, 4, &into(g));
        st.select_layer(0);
        let open = lines(&st).len();
        st.panels.layers.closed_groups.insert(g);
        assert_eq!(lines(&st).len(), open - 1);
    }

    #[test]
    fn a_cycle_of_groups_does_not_hang() {
        let mut st = AppState::new(true);
        let a = group(&mut st);
        let b = group(&mut st);
        for l in &mut st.session_mut().doc.layers {
            if l.id == a {
                l.parent_id = b;
            } else if l.id == b {
                l.parent_id = a;
            }
        }
        assert!(!lines(&st).is_empty());
    }

    #[test]
    fn a_name_changes_in_one_step_and_an_empty_name_does_not_count() {
        let mut st = AppState::new(true);
        let steps = st.session().past.len();
        rename(&mut st, 4, "  Hills  ");
        assert_eq!(st.session().past.len(), steps + 1);
        rename(&mut st, 4, "Hills");
        rename(&mut st, 4, "   ");
        assert_eq!(st.session().past.len(), steps + 1);
        let l = st.session().doc.layers.iter().find(|l| l.id == 4).expect("the layer");
        assert_eq!(name(l), "Hills");
    }

    #[test]
    fn two_fast_presses_open_the_name_field() {
        let mut st = AppState::new(true);
        press_row(&mut st, 4, Pick::One);
        assert_eq!(st.active_layer_id(), Some(4));
        assert!(!st.is_typing_layer(4));
        press_row(&mut st, 4, Pick::One);
        assert!(st.is_typing_layer(4));
    }

    #[test]
    fn solo_shows_one_layer_and_then_all() {
        let mut st = AppState::new(true);
        solo(&mut st, 4);
        let visible = |st: &AppState| st.session().doc.layers.iter().filter(|l| l.flags.visible).count();
        assert_eq!(visible(&st), 1);
        solo(&mut st, 4);
        assert_eq!(visible(&st), st.session().doc.layers.len());
    }

    #[test]
    fn the_lists_of_blend_modes_have_each_mode_one_time() {
        for group in [false, true] {
            let list = mode_list(group);
            let modes: Vec<BlendMode> = list.modes.iter().flatten().copied().collect();
            for (i, m) in modes.iter().enumerate() {
                assert!(!modes[i + 1..].contains(m), "{m:?} is there two times");
            }
            for (m, name) in list.modes.iter().zip(&list.names) {
                assert_eq!(m.is_none(), name.is_empty());
            }
        }
        for m in rattlecraft_engine::studio5::blend::BLEND_MODES {
            assert!(mode_list(true).index_of(m.0).is_some(), "{:?} is missing", m.0);
        }
    }

    const NONE: Mods = Mods::NONE;
    const SHIFT: Mods = Mods { shift: true, ..NONE };
    const ALT: Mods = Mods { alt: true, ..NONE };
    const CTRL: Mods = Mods { ctrl: true, ..NONE };

    fn window(setup: impl FnOnce(&mut AppState)) -> Runtime<AppState> {
        let mut st = AppState::new(true);
        // The Layers panel gets the complete height.
        st.panel = None;
        setup(&mut st);
        let mut rt = Runtime::new(st, crate::shell::view, (1440.0, 900.0), Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);
        rt
    }

    /// Presses an element. The position is the distance from its center.
    fn press_near(rt: &mut Runtime<AppState>, key: &str, by: [f32; 2], mods: Mods) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("the window has no element {key}"));
        rt.physical_input(rune::PhysicalInput::Modifiers(mods));
        rt.pointer_down(x + by[0], y + by[1]);
        rt.pointer_up(x + by[0], y + by[1]);
        rt.physical_input(rune::PhysicalInput::Modifiers(NONE));
        // After one second the next press at this place is not a double press.
        rt.frame(1.0);
    }

    fn visible(rt: &Runtime<AppState>) -> Vec<u32> {
        rt.state.session().doc.layers.iter().filter(|l| l.flags.visible).map(|l| l.id).collect()
    }

    #[test]
    fn shift_and_the_command_key_choose_more_than_one_layer() {
        let mut rt = window(|_| {});
        press_near(&mut rt, "ly-row-7", [40.0, 0.0], NONE);
        press_near(&mut rt, "ly-row-5", [40.0, 0.0], SHIFT);
        assert_eq!(selection(&rt.state), [5, 6, 7]);
        press_near(&mut rt, "ly-row-6", [40.0, 0.0], CTRL);
        assert_eq!(selection(&rt.state), [5, 7]);
        press_near(&mut rt, "ly-row-4", [40.0, 0.0], NONE);
        assert_eq!(selection(&rt.state), [4]);
    }

    #[test]
    fn alt_on_the_eye_shows_one_layer_and_then_the_same_layers_as_before() {
        let mut rt = window(|st| st.session_mut().doc.layers[1].flags.visible = false);
        let before = visible(&rt);
        press_near(&mut rt, "ly-eye-5", [0.0, 0.0], ALT);
        assert_eq!(visible(&rt), [5]);
        press_near(&mut rt, "ly-eye-5", [0.0, 0.0], ALT);
        assert_eq!(visible(&rt), before);
    }

    #[test]
    fn alt_on_a_border_clips_the_upper_layer() {
        let mut rt = window(|st| st.select_layer(0));
        let clipped = |rt: &Runtime<AppState>, i: usize| rt.state.session().doc.layers[i].flags.clipped;
        press_near(&mut rt, "ly-row-5", [40.0, ROW * 0.5 - 2.0], ALT);
        assert!(clipped(&rt, 4));
        press_near(&mut rt, "ly-row-4", [40.0, 2.0 - ROW * 0.5], ALT);
        assert!(!clipped(&rt, 4), "the same border from the other side");
    }

    #[test]
    fn presses_on_the_pictures_load_selections_and_switch_the_mask() {
        let mut rt = window(|st| {
            st.select_layer(3);
            st.cmd("layer.layerMask.revealAll");
        });
        let picture = EYE_W + 12.0 - W * 0.5;
        press_near(&mut rt, "ly-row-4", [picture, 0.0], CTRL);
        assert!(rt.state.session().doc.has_selection);
        let full = rt.state.session().doc.selection.data.iter().filter(|v| **v > 0).count();
        press_near(&mut rt, "ly-row-5", [picture, 0.0], Mods { ctrl: true, ..ALT });
        let rest = rt.state.session().doc.selection.data.iter().filter(|v| **v > 0).count();
        assert!(rest < full, "Alt takes the second layer away");
        assert_eq!(rt.state.active_layer_id(), Some(4), "the chosen layer does not change");
        press_near(&mut rt, "ly-row-4", [picture + 40.0, 0.0], SHIFT);
        assert!(!rt.state.session().doc.layers[3].flags.mask_enabled);
    }

    #[test]
    fn the_link_button_of_a_mask_stops_its_movement() {
        let mut rt = window(|st| {
            st.select_layer(3);
            st.cmd("layer.layerMask.revealAll");
        });
        let id = rt.state.active_layer_id().unwrap();
        let linked = |rt: &Runtime<AppState>| mask_link::of(rt.state.session(), id).layer;
        assert!(linked(&rt));
        press_near(&mut rt, "ly-mask-link", [0.0, 0.0], Mods::default());
        assert!(!linked(&rt), "the first press removes the link");
        press_near(&mut rt, "ly-mask-link", [0.0, 0.0], Mods::default());
        assert!(linked(&rt));
    }

    #[test]
    fn a_press_on_the_mask_makes_it_the_target_and_alt_shows_it() {
        let mut rt = window(|st| {
            st.select_layer(3);
            st.cmd("layer.layerMask.revealAll");
        });
        let picture = EYE_W + 12.0 - W * 0.5;
        let color = |rt: &Runtime<AppState>| rt.state.flat().data[..4].to_vec();
        let before = color(&rt);
        press_near(&mut rt, "ly-row-4", [picture + 40.0, 0.0], NONE);
        assert!(rt.state.tools.paint.on_mask && rt.state.view.mask.is_none());
        press_near(&mut rt, "ly-row-4", [picture + 40.0, 0.0], ALT);
        assert_eq!((rt.state.view.mask, color(&rt)), (Some(4), vec![255; 4]), "the mask shows all, so it is white");
        press_near(&mut rt, "ly-row-4", [picture + 40.0, 0.0], ALT);
        assert_eq!((rt.state.view.mask, color(&rt)), (None, before.clone()));
        press_near(&mut rt, "ly-row-4", [picture + 40.0, 0.0], ALT);
        press_near(&mut rt, "ly-row-4", [picture, 0.0], NONE);
        assert!(!rt.state.tools.paint.on_mask && rt.state.view.mask.is_none());
        assert_eq!(color(&rt), before);
    }

    fn chosen(list: &[u32]) -> AppState {
        let mut st = AppState::new(true);
        choose(&mut st, list[0], Pick::One);
        for id in &list[1..] {
            choose(&mut st, *id, Pick::Toggle);
        }
        st
    }

    #[test]
    fn a_press_adds_removes_and_selects_a_range() {
        let mut st = chosen(&[2, 5]);
        assert_eq!(selection(&st), [2, 5]);
        assert_eq!(st.active_layer_id(), Some(5));
        choose(&mut st, 5, Pick::Toggle);
        assert_eq!(selection(&st), [2]);
        choose(&mut st, 2, Pick::Toggle);
        assert_eq!(selection(&st), [2], "one layer stays chosen");
        choose(&mut st, 4, Pick::Range);
        assert_eq!(selection(&st), [2, 3, 4]);
        choose(&mut st, 1, Pick::Range);
        assert_eq!(selection(&st), [1, 2], "the range starts at the active layer");
        // Another part of the program can change the active layer.
        st.select_layer(6);
        assert_eq!(selection(&st), [7]);
    }

    #[test]
    fn controls_change_all_chosen_layers_in_one_step() {
        let mut st = chosen(&[2, 4, 5]);
        let steps = st.session().past.len();
        edit_chosen(&mut st, "Opacity", Edit::Begin, |_| false, |_| {});
        edit_chosen(&mut st, "Opacity", Edit::Change, |l| l.opacity != 90, |l| l.opacity = 90);
        edit_chosen(&mut st, "Opacity", Edit::End, |l| l.opacity != 40, |l| l.opacity = 40);
        assert_eq!(st.session().past.len(), steps + 1);
        change_all(&mut st, "Layer Visibility", 4, |l| l.flags.visible = false);
        assert_eq!(st.session().past.len(), steps + 2);
        for l in &st.session().doc.layers {
            assert_eq!(l.opacity == 40, [2, 4, 5].contains(&l.id));
            assert_eq!(!l.flags.visible, [2, 4, 5].contains(&l.id));
        }
        change_all(&mut st, "Layer Visibility", 1, |l| l.flags.visible = false);
        assert!(!st.session().doc.layers[0].flags.visible, "a layer outside the list changes alone");
    }

    #[test]
    fn delete_group_and_merge_take_all_chosen_layers() {
        let mut st = chosen(&[4, 5]);
        let (count, steps) = (st.session().doc.layers.len(), st.session().past.len());
        assert!(run_chosen(&mut st, "layer.delete.layer"));
        assert_eq!((st.session().doc.layers.len(), st.session().past.len()), (count - 2, steps + 1));

        let mut st = chosen(&[4, 5]);
        assert!(run_chosen(&mut st, "layer.mergeDown"));
        assert_eq!((st.session().doc.layers.len(), st.session().past.len()), (count - 1, steps + 1));

        let mut st = chosen(&[4, 5]);
        assert!(run_chosen(&mut st, "layer.groupLayers"));
        assert_eq!(st.session().past.len(), steps + 1);
        let group = st.active_layer_id();
        assert_eq!(st.session().doc.layers.iter().filter(|l| Some(l.parent_id) == group).count(), 2);
    }

    #[test]
    fn linked_layers_move_together() {
        let mut st = chosen(&[4, 5]);
        toggle_link(&mut st);
        choose(&mut st, 4, Pick::One);
        assert_eq!(moving(&st), [4, 5]);
        choose(&mut st, 5, Pick::Toggle);
        toggle_link(&mut st);
        choose(&mut st, 4, Pick::One);
        assert_eq!(moving(&st), [4]);
    }

    #[test]
    fn chosen_layers_keep_their_order_in_a_drag() {
        let mut st = chosen(&[2, 4]);
        let steps = st.session().past.len();
        drop_layer(&mut st, 4, &Target { parent: 0, above: None, below: Some(6), mark: Mark::Row { y: 0.0 } });
        assert_eq!(ids(&st.session().doc)[..6], [1, 3, 5, 6, 2, 4]);
        assert_eq!(st.session().past.len(), steps + 1);
        drop_layer(&mut st, 4, &Target { parent: 0, above: Some(1), below: None, mark: Mark::Row { y: 0.0 } });
        assert_eq!(ids(&st.session().doc)[..6], [2, 4, 1, 3, 5, 6]);
    }

    #[test]
    fn documents_without_content_are_no_problem() {
        let mut st = AppState::new(true);
        st.session_mut().doc.layers.clear();
        assert!(lines(&st).is_empty());
        press_row(&mut st, 4, Pick::One);
        start_rename(&mut st, 4);
        drop_layer(&mut st, 4, &into(0));
        st.add_doc(StudioSession::new_blank("Dot", 1, 1, Rgba8::white()));
        assert_eq!(lines(&st).len(), st.session().doc.layers.len());
    }
}
