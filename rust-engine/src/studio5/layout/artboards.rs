//! Artboards: groups with a rectangle and a background.
//!
//! An artboard is a group layer at the root of the document. The layers inside are its
//! content. The rectangle cuts the content, and the background is below all content. The
//! opacity, blend mode and mask of the group have no effect on an artboard.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::align::{CellAlign, Item, grid_shifts};
use super::args::{choice, layer_ids, opt_id, opt_ids, opt_number};
use super::canvas::{self, CanvasMap, copy_into};
use super::geom::{BoundsMode, IRect, Tree, layer_bounds, layer_name};
use super::moves::{Shift, run_shifts, union_bounds};
use super::units::{LengthUnit, Scale, UNIT_NAMES, opt_length, unit_param};
use super::{guides, resample};
use crate::rt_core::color::{BlendMode, Rgba8, blend_rgba8};
use crate::rt_core::doc::{Document, Layer, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::params::{ParamSpec, Params, Unit};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Background {
    #[default]
    White,
    Black,
    Transparent,
    Custom([u8; 4]),
}

impl Background {
    pub fn color(self) -> Rgba8 {
        match self {
            Self::White => Rgba8::white(),
            Self::Black => Rgba8::black(),
            Self::Transparent => Rgba8::transparent(),
            Self::Custom([r, g, b, a]) => Rgba8::new(r, g, b, a),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::White => "white",
            Self::Black => "black",
            Self::Transparent => "transparent",
            Self::Custom(_) => "custom",
        }
    }
}

const BACKGROUNDS: &[&str] = &["white", "black", "transparent", "custom"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Artboard {
    /// The id of the group layer.
    pub layer_id: u32,
    pub rect: IRect,
    /// The offset of the group layer when `rect` was stored. Other code can move all layers of
    /// the document by the same distance, for example to crop it. The rectangle then moves
    /// with the group.
    pub anchor: (i32, i32),
    pub background: Background,
    pub preset: String,
}

/// A common size for a new artboard.
pub struct Preset {
    pub category: &'static str,
    pub name: &'static str,
    pub w: f64,
    pub h: f64,
    pub unit: LengthUnit,
}

const fn preset(category: &'static str, name: &'static str, w: f64, h: f64, unit: LengthUnit) -> Preset {
    Preset { category, name, w, h, unit }
}

const PX: LengthUnit = LengthUnit::Px;
const MM: LengthUnit = LengthUnit::Mm;
const IN: LengthUnit = LengthUnit::In;

pub static PRESETS: [Preset; 45] = [
    preset("Devices", "iPhone 16", 393.0, 852.0, PX),
    preset("Devices", "iPhone 16 Pro", 402.0, 874.0, PX),
    preset("Devices", "iPhone 16 Pro Max", 440.0, 956.0, PX),
    preset("Devices", "iPhone SE", 375.0, 667.0, PX),
    preset("Devices", "Android Small", 360.0, 800.0, PX),
    preset("Devices", "Android Compact", 412.0, 917.0, PX),
    preset("Devices", "iPad mini", 744.0, 1133.0, PX),
    preset("Devices", "iPad Pro 11", 834.0, 1194.0, PX),
    preset("Devices", "iPad Pro 12.9", 1024.0, 1366.0, PX),
    preset("Devices", "MacBook Air", 1280.0, 832.0, PX),
    preset("Devices", "MacBook Pro 14", 1512.0, 982.0, PX),
    preset("Devices", "MacBook Pro 16", 1728.0, 1117.0, PX),
    preset("Devices", "Surface Pro", 1440.0, 960.0, PX),
    preset("Devices", "Watch 45 mm", 198.0, 242.0, PX),
    preset("Web", "Web 1024", 1024.0, 768.0, PX),
    preset("Web", "Web 1280", 1280.0, 800.0, PX),
    preset("Web", "Web 1366", 1366.0, 768.0, PX),
    preset("Web", "Web 1440", 1440.0, 900.0, PX),
    preset("Web", "Web 1920", 1920.0, 1080.0, PX),
    preset("Video", "HD 720p", 1280.0, 720.0, PX),
    preset("Video", "Full HD 1080p", 1920.0, 1080.0, PX),
    preset("Video", "UHD 4K", 3840.0, 2160.0, PX),
    preset("Print", "A3", 297.0, 420.0, MM),
    preset("Print", "A4", 210.0, 297.0, MM),
    preset("Print", "A5", 148.0, 210.0, MM),
    preset("Print", "A6", 105.0, 148.0, MM),
    preset("Print", "Letter", 8.5, 11.0, IN),
    preset("Print", "Legal", 8.5, 14.0, IN),
    preset("Print", "Tabloid", 11.0, 17.0, IN),
    preset("Print", "Business Card", 3.5, 2.0, IN),
    preset("Print", "Photo 4 x 6", 4.0, 6.0, IN),
    preset("Social", "Instagram Square", 1080.0, 1080.0, PX),
    preset("Social", "Instagram Portrait", 1080.0, 1350.0, PX),
    preset("Social", "Instagram Story", 1080.0, 1920.0, PX),
    preset("Social", "Facebook Post", 1200.0, 630.0, PX),
    preset("Social", "Facebook Cover", 851.0, 315.0, PX),
    preset("Social", "X Post", 1600.0, 900.0, PX),
    preset("Social", "X Header", 1500.0, 500.0, PX),
    preset("Social", "LinkedIn Post", 1200.0, 627.0, PX),
    preset("Social", "LinkedIn Banner", 1584.0, 396.0, PX),
    preset("Social", "YouTube Thumbnail", 1280.0, 720.0, PX),
    preset("Social", "YouTube Channel Art", 2560.0, 1440.0, PX),
    preset("Social", "Pinterest Pin", 1000.0, 1500.0, PX),
    preset("Social", "Open Graph Image", 1200.0, 630.0, PX),
    preset("Social", "App Icon", 1024.0, 1024.0, PX),
];

/// "Custom" and the names of all presets, for the parameter descriptions.
static NAMES: [&str; 46] = {
    let mut out = ["Custom"; 46];
    let mut i = 0;
    while i < PRESETS.len() {
        out[i + 1] = PRESETS[i].name;
        i += 1;
    }
    out
};

/// The free space between two artboards in pixels.
const GAP: i32 = 100;
const MAX_ARTBOARDS: usize = 1000;

/// The artboards whose group is in the document, with the present rectangles, in draw order.
pub fn live(session: &StudioSession, doc: &Document) -> Vec<Artboard> {
    let list = &session.v5.layout.content.artboards;
    if list.is_empty() {
        return Vec::new();
    }
    let known: HashMap<u32, &Artboard> = list.iter().map(|a| (a.layer_id, a)).collect();
    let groups = doc.layers.iter().filter(|l| l.kind == LayerKind::Group);
    groups
        .filter_map(|l| {
            let mut a = (*known.get(&l.id)?).clone();
            a.rect = a.rect.translate(l.offset_x.saturating_sub(a.anchor.0), l.offset_y.saturating_sub(a.anchor.1));
            a.anchor = (l.offset_x, l.offset_y);
            Some(a)
        })
        .collect()
}

/// The rectangle of an artboard. `None` if the layer is not an artboard.
pub fn rect_of(session: &StudioSession, doc: &Document, id: u32) -> Option<IRect> {
    live(session, doc).iter().find(|a| a.layer_id == id).map(|a| a.rect)
}

pub fn required_rect(session: &StudioSession, id: u32) -> Result<IRect, String> {
    rect_of(session, &session.doc, id).ok_or_else(|| format!("The document has no artboard with the id {id}"))
}

/// The artboard that contains a layer, or the layer itself if it is an artboard.
pub fn artboard_of(session: &StudioSession, layer_id: u32) -> Option<u32> {
    let boards = live(session, &session.doc);
    let is_board = |id: &u32| boards.iter().any(|a| a.layer_id == *id);
    std::iter::once(layer_id).chain(Tree::new(&session.doc).ancestors(layer_id)).find(is_board)
}

/// The top artboard at a point of the document.
pub fn artboard_at(session: &StudioSession, x: f64, y: f64) -> Option<u32> {
    live(session, &session.doc).iter().rev().find(|a| a.rect.contains_point(x, y)).map(|a| a.layer_id)
}

/// Gives each artboard its new rectangle after a change of the canvas.
pub fn map_rects(session: &mut StudioSession, map: CanvasMap) {
    let offsets: HashMap<u32, (i32, i32)> =
        session.doc.layers.iter().filter(|l| l.kind == LayerKind::Group).map(|l| (l.id, (l.offset_x, l.offset_y))).collect();
    for a in &mut session.v5.layout.content.artboards {
        a.rect = map.rect(a.rect);
        a.anchor = offsets.get(&a.layer_id).copied().unwrap_or(a.anchor);
    }
}

/// Removes the entries of artboards whose group does not exist any more, and stores the
/// present rectangles. Call it only after the undo step.
fn prune(session: &mut StudioSession) {
    session.v5.layout.content.artboards = live(session, &session.doc);
}

/// Moves a layer with all its descendants to a new parent, directly below the header of
/// `before`, or to the top of the document if `before` is `None`.
fn move_block(doc: &mut Document, id: u32, parent: u32, before: Option<u32>) {
    let active = doc.layers.get(doc.active_layer).map(|l| l.id);
    let block: HashSet<u32> = {
        let tree = Tree::new(doc);
        tree.descendants(id).into_iter().map(|i| doc.layers[i].id).chain([id]).collect()
    };
    let (mut moved, mut rest): (Vec<Layer>, Vec<Layer>) = std::mem::take(&mut doc.layers).into_iter().partition(|l| block.contains(&l.id));
    if let Some(l) = moved.iter_mut().find(|l| l.id == id) {
        l.parent_id = parent;
    }
    let at = before.and_then(|b| rest.iter().position(|l| l.id == b)).unwrap_or(rest.len());
    rest.splice(at..at, moved);
    doc.layers = rest;
    if let Some(i) = active.and_then(|a| doc.find_layer_index(a)) {
        doc.active_layer = i;
    }
}

/// Puts layers into the artboard that contains at least half of their bounds, and takes
/// layers out of an artboard that they do not touch. Only layers at the root or directly in
/// an artboard change their place. Returns the number of layers that changed.
pub fn nest_by_position(session: &mut StudioSession, ids: &[u32]) -> usize {
    let plan = nest_plan(session, ids);
    for &(id, target, before) in &plan {
        move_block(&mut session.doc, id, target, before);
    }
    plan.len()
}

/// The layers that change their artboard: the layer, the new parent, and the layer above.
fn nest_plan(session: &StudioSession, ids: &[u32]) -> Vec<(u32, u32, Option<u32>)> {
    let boards = live(session, &session.doc);
    let tree = Tree::new(&session.doc);
    let is_board = |id: u32| boards.iter().any(|b| b.layer_id == id);
    ids.iter()
        .filter(|&&id| !is_board(id))
        .filter_map(|&id| {
            let parent = tree.parent(id).unwrap_or(0);
            if parent != 0 && !is_board(parent) {
                return None;
            }
            let b = layer_bounds(session, &tree, id, BoundsMode::Pixels)?;
            let shared = |a: &Artboard| a.rect.intersect(b).map_or(0, IRect::area);
            let best = boards.iter().max_by_key(|a| (shared(a), a.layer_id == parent)).filter(|a| shared(a) > 0);
            let target = match best {
                Some(a) if shared(a) * 2 >= b.area() => a.layer_id,
                Some(_) if boards.iter().any(|a| a.layer_id == parent && shared(a) > 0) => parent,
                _ => 0,
            };
            // A layer that leaves an artboard goes directly above it.
            let before = if target != 0 { Some(target) } else { tree.index(parent).and_then(|i| session.doc.layers.get(i + 1)).map(|l| l.id) };
            (target != parent).then_some((id, target, before))
        })
        .collect()
}

/// The place for a new artboard: at the origin of an empty document, or next to the content.
fn free_place(session: &StudioSession, w: u32) -> (i32, i32) {
    let boards = live(session, &session.doc);
    let Some(all) = boards.iter().map(|a| a.rect).reduce(IRect::union) else {
        let tree = Tree::new(&session.doc);
        let ids: Vec<u32> = session.doc.layers.iter().map(|l| l.id).collect();
        let empty = union_bounds(session, &tree, &ids, BoundsMode::Pixels).is_none();
        return if empty { (0, 0) } else { (session.doc.w as i32 + GAP, 0) };
    };
    let right = all.right() + GAP as i64;
    let last = boards.iter().map(|a| a.rect).max_by_key(|r| r.right()).unwrap_or(all);
    if right + w as i64 <= MAX_DIM as i64 { (right as i32, last.y) } else { (all.x, (all.bottom() + GAP as i64).min(i32::MAX as i64) as i32) }
}

fn unique_name(doc: &Document, base: &str, always_number: bool) -> String {
    let used: HashSet<String> = doc.layers.iter().map(layer_name).collect();
    if !always_number && !used.contains(base) {
        return base.to_string();
    }
    let first = if always_number { 1 } else { 2 };
    (first..).map(|n| format!("{base} {n}")).find(|n| !used.contains(n)).unwrap_or_default()
}

fn read_background(p: Params, old: Background) -> Result<Background, String> {
    let old_index = BACKGROUNDS.iter().position(|b| *b == old.name()).unwrap_or(0);
    // A color without a background name means the custom background.
    let default = if p.has("color") && !p.has("background") { 3 } else { old_index };
    Ok(match choice(p, "background", BACKGROUNDS, default)? {
        0 => Background::White,
        1 => Background::Black,
        2 => Background::Transparent,
        _ => {
            let c = p.color("color", if old_index == 3 { old.color() } else { Rgba8::white() })?;
            Background::Custom([c.r, c.g, c.b, c.a])
        }
    })
}

/// Reads the size from the preset or from the width and height.
fn read_size(session: &StudioSession, p: Params, old: Option<(u32, u32)>) -> Result<(u32, u32, String), String> {
    let index = choice(p, "preset", &NAMES, 0)?;
    let ppi = session.doc.ppi;
    let (mut w, mut h, name) = if index > 0 {
        let s = &PRESETS[index - 1];
        let scale = Scale::new(ppi, 0.0);
        (s.unit.to_pixels(s.w, scale).round(), s.unit.to_pixels(s.h, scale).round(), s.name.to_string())
    } else {
        let unit = unit_param(p, "unit", LengthUnit::Px)?;
        let (dw, dh) = old.unwrap_or((1920, 1080));
        let w = opt_length(p, "width", unit, Scale::new(ppi, session.doc.w as f64))?.unwrap_or(dw as f64);
        let h = opt_length(p, "height", unit, Scale::new(ppi, session.doc.h as f64))?.unwrap_or(dh as f64);
        (w.round(), h.round(), String::new())
    };
    if p.bool("landscape", false)? && w < h {
        std::mem::swap(&mut w, &mut h);
    }
    for (v, key) in [(w, "width"), (h, "height")] {
        if !(1.0..=MAX_DIM as f64).contains(&v) {
            return Err(format!("`{key}` must be between 1 and {MAX_DIM} pixels, but it is {v}"));
        }
    }
    Ok((w as u32, h as u32, name))
}

/// Adds the group layer and the entry of an artboard. The caller has added the undo step.
fn insert_board(session: &mut StudioSession, name: &str, rect: IRect, background: Background, preset: String) -> u32 {
    let mut l = Layer::new_raster(0, name.as_bytes(), 1, 1, Rgba8::transparent());
    l.kind = LayerKind::Group;
    l.has_pixels = false;
    let i = session.doc.add_layer(l);
    let id = session.doc.layers[i].id;
    prune(session);
    session.v5.layout.content.artboards.push(Artboard { layer_id: id, rect, anchor: (0, 0), background, preset });
    id
}

fn check_count(session: &StudioSession) -> Result<(), String> {
    if live(session, &session.doc).len() >= MAX_ARTBOARDS {
        return Err(format!("A document can have at most {MAX_ARTBOARDS} artboards"));
    }
    Ok(())
}

fn board_json(session: &StudioSession, a: &Artboard) -> Value {
    let tree = Tree::new(&session.doc);
    let c = a.background.color();
    json!({
        "id": a.layer_id, "name": tree.name(a.layer_id), "x": a.rect.x, "y": a.rect.y, "width": a.rect.w,
        "height": a.rect.h, "background": a.background.name(), "color": [c.r, c.g, c.b, c.a], "preset": a.preset,
        "layers": tree.descendants(a.layer_id).len(), "visible": tree.shown(a.layer_id),
    })
}

fn result(session: &StudioSession, id: u32, growth: canvas::Growth) -> Value {
    let mut out = live(session, &session.doc).iter().find(|a| a.layer_id == id).map_or_else(|| json!({}), |a| board_json(session, a));
    out["ok"] = json!(true);
    growth.report(&mut out);
    out
}

/// The part of a layer list without artboards, for commands that put layers into an artboard.
fn plain_units(session: &StudioSession, p: Params) -> Result<Vec<u32>, String> {
    let tree = Tree::new(&session.doc);
    let units = tree.units(&layer_ids(session, p)?);
    let boards = live(session, &session.doc);
    let has_board = |id: u32| boards.iter().any(|b| b.layer_id == id || tree.ancestors(b.layer_id).contains(&id));
    match units.iter().find(|&&id| has_board(id)) {
        Some(&id) => Err(format!("The layer {:?} is an artboard. An artboard cannot be inside another one.", tree.name(id))),
        None => Ok(units),
    }
}

fn board_param(session: &StudioSession, p: Params) -> Result<Artboard, String> {
    let id = match opt_id(p, "id")? {
        Some(id) => id,
        None => {
            let active = session.doc.layers.get(session.active_layer_idx()).map_or(0, |l| l.id);
            artboard_of(session, active).ok_or("Missing `id`: the active layer is not on an artboard")?
        }
    };
    let found = live(session, &session.doc).into_iter().find(|a| a.layer_id == id);
    found.ok_or_else(|| format!("The document has no artboard with the id {id}"))
}

fn new_artboard(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    check_count(session)?;
    let (w, h, preset) = read_size(session, p, None)?;
    let background = read_background(p, Background::White)?;
    let place = free_place(session, w);
    let scale = |v: u32| Scale::new(session.doc.ppi, v as f64);
    let x = opt_length(p, "x", LengthUnit::Px, scale(session.doc.w))?.map_or(place.0, |v| v.round() as i32);
    let y = opt_length(p, "y", LengthUnit::Px, scale(session.doc.h))?.map_or(place.1, |v| v.round() as i32);
    let name = match p.str("name")?.map(str::trim).filter(|s| !s.is_empty()) {
        Some(n) => n.to_string(),
        None if preset.is_empty() => unique_name(&session.doc, "Artboard", true),
        None => unique_name(&session.doc, &preset, false),
    };
    let nest = p.bool("nest", false)?;
    let rect = IRect::new(x, y, w, h);
    let growth = canvas::plan(&session.doc, [rect])?;
    guides::sync(session);
    session.push_history("New Artboard");
    let id = insert_board(session, &name, rect, background, preset);
    canvas::grow(session, growth);
    let nested = if nest {
        let ids: Vec<u32> = session.doc.layers.iter().filter(|l| l.parent_id == 0).map(|l| l.id).collect();
        nest_by_position(session, &ids)
    } else {
        0
    };
    let mut out = result(session, id, growth);
    out["nested"] = json!(nested);
    Ok(out)
}

fn from_layers(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    check_count(session)?;
    let units = plain_units(session, p)?;
    let background = read_background(p, Background::Transparent)?;
    let padding = p.i32("padding", 0, 0..=10_000)?;
    let tree = Tree::new(&session.doc);
    let b = union_bounds(session, &tree, &units, BoundsMode::Pixels).ok_or("The layers have no visible pixels")?;
    let pad = padding as i64;
    let rect = IRect::from_edges(b.left() - pad, b.top() - pad, b.right() + pad, b.bottom() + pad).unwrap_or(b);
    let growth = canvas::plan(&session.doc, [rect])?;
    // Keep the draw order of the layers, not the order of the list.
    let mut ordered = units;
    ordered.sort_by_key(|&id| tree.index(id));
    let name = match p.str("name")?.map(str::trim).filter(|s| !s.is_empty()) {
        Some(n) => n.to_string(),
        None => unique_name(&session.doc, "Artboard", true),
    };
    guides::sync(session);
    session.push_history("Artboard From Layers");
    let id = insert_board(session, &name, rect, background, String::new());
    for &u in &ordered {
        move_block(&mut session.doc, u, id, Some(id));
    }
    session.doc.active_layer = session.doc.find_layer_index(id).unwrap_or(0);
    canvas::grow(session, growth);
    Ok(result(session, id, growth))
}

fn from_group(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    check_count(session)?;
    let id = plain_units(session, p)?[0];
    let tree = Tree::new(&session.doc);
    if tree.layer(id).is_none_or(|l| l.kind != LayerKind::Group) {
        return Err("The layer is not a group".into());
    }
    let background = read_background(p, Background::Transparent)?;
    let rect = layer_bounds(session, &tree, id, BoundsMode::Pixels).ok_or("The group has no visible pixels")?;
    let root = tree.ancestors(id).last().copied();
    let above = root.and_then(|r| tree.index(r)).and_then(|i| session.doc.layers.get(i + 1)).map(|l| l.id);
    let growth = canvas::plan(&session.doc, [rect])?;
    guides::sync(session);
    session.push_history("Artboard From Group");
    prune(session);
    if root.is_some() {
        move_block(&mut session.doc, id, 0, above);
    }
    let anchor = session.doc.find_layer_index(id).map_or((0, 0), |i| (session.doc.layers[i].offset_x, session.doc.layers[i].offset_y));
    session.v5.layout.content.artboards.push(Artboard { layer_id: id, rect, anchor, background, preset: String::new() });
    canvas::grow(session, growth);
    Ok(result(session, id, growth))
}

fn move_board(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let a = board_param(session, p)?;
    let axis = |to: &str, by: &str, extent: u32, now: i32| -> Result<i32, String> {
        let scale = Scale::new(session.doc.ppi, extent as f64);
        Ok(match (opt_length(p, to, LengthUnit::Px, scale)?, opt_length(p, by, LengthUnit::Px, scale)?) {
            (Some(_), Some(_)) => return Err(format!("Use `{to}` or `{by}`, not both")),
            (Some(v), None) => (v.round() as i32).saturating_sub(now),
            (None, Some(d)) => d.round() as i32,
            (None, None) => 0,
        })
    };
    let dx = axis("x", "dx", session.doc.w, a.rect.x)?;
    let dy = axis("y", "dy", session.doc.h, a.rect.y)?;
    let moved = run_shifts(session, "Move Artboard", &[Shift { id: a.layer_id, dx, dy }], false)?;
    Ok(result(session, a.layer_id, moved.growth))
}

const ANCHORS: &[&str] = &["topLeft", "top", "topRight", "left", "center", "right", "bottomLeft", "bottom", "bottomRight"];

fn resize(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let a = board_param(session, p)?;
    let (w, h, preset) = read_size(session, p, Some((a.rect.w, a.rect.h)))?;
    let anchor = choice(p, "anchor", ANCHORS, 0)?;
    // The anchor point of the rectangle keeps its place.
    let part = |old: u32, new: u32, f: usize| ((old as i64 - new as i64) * f as i64 / 2) as i32;
    let x = a.rect.x.saturating_add(part(a.rect.w, w, anchor % 3));
    let y = a.rect.y.saturating_add(part(a.rect.h, h, anchor / 3));
    let rect = IRect::new(x, y, w, h);
    let growth = canvas::plan(&session.doc, [rect])?;
    if rect != a.rect {
        guides::sync(session);
        session.push_history("Resize Artboard");
        prune(session);
        for b in session.v5.layout.content.artboards.iter_mut().filter(|b| b.layer_id == a.layer_id) {
            b.rect = rect;
            b.preset = preset.clone();
        }
        canvas::grow(session, growth);
    }
    Ok(result(session, a.layer_id, growth))
}

/// Copies the data that the session keeps for a layer outside of the document.
fn copy_layer_data(session: &mut StudioSession, from: u32, to: u32) {
    fn copy<V: Clone>(map: &mut HashMap<u32, V>, from: u32, to: u32) {
        if let Some(v) = map.get(&from).cloned() {
            map.insert(to, v);
        }
    }
    copy(&mut session.type_specs, from, to);
    copy(&mut session.ext_styles, from, to);
    copy(&mut session.vector_masks, from, to);
    copy(&mut session.smart_objects, from, to);
    copy(&mut session.hdr_buffers, from, to);
    copy(&mut session.v5.compositor.styles, from, to);
    copy(&mut session.v5.compositor.fills, from, to);
    copy(&mut session.v5.deep.layers, from, to);
    let content = &mut session.v5.layout.content;
    for set in [&mut content.unlinked_masks, &mut content.unlinked_vector_masks] {
        if set.contains(&from) {
            set.insert(to);
        }
    }
    super::frames::copy(content, from, to);
}

fn duplicate(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    check_count(session)?;
    let a = board_param(session, p)?;
    let place = free_place(session, a.rect.w);
    let scale = |v: u32| Scale::new(session.doc.ppi, v as f64);
    let x = opt_length(p, "x", LengthUnit::Px, scale(session.doc.w))?.map_or(place.0, |v| v.round() as i32);
    let y = opt_length(p, "y", LengthUnit::Px, scale(session.doc.h))?.map_or(place.1, |v| v.round() as i32);
    let rect = IRect::new(x, y, a.rect.w, a.rect.h);
    let growth = canvas::plan(&session.doc, [rect])?;
    let (dx, dy) = (x.saturating_sub(a.rect.x), y.saturating_sub(a.rect.y));
    let old_name = Tree::new(&session.doc).name(a.layer_id);
    let name = match p.str("name")?.map(str::trim).filter(|s| !s.is_empty()) {
        Some(n) => n.to_string(),
        None => unique_name(&session.doc, &format!("{old_name} copy"), false),
    };
    guides::sync(session);
    session.push_history("Duplicate Artboard");
    prune(session);
    let mut source: Vec<usize> = {
        let tree = Tree::new(&session.doc);
        tree.descendants(a.layer_id).into_iter().chain(tree.index(a.layer_id)).collect()
    };
    source.sort_unstable();
    let mut new_ids: HashMap<u32, u32> = HashMap::new();
    for &i in &source {
        new_ids.insert(session.doc.layers[i].id, session.doc.next_layer_id);
        session.doc.next_layer_id = session.doc.next_layer_id.saturating_add(1);
    }
    let mut copies = Vec::new();
    for &i in &source {
        let l = &session.doc.layers[i];
        let mut c = l.clone_layer(new_ids[&l.id]);
        c.parent_id = new_ids.get(&l.parent_id).copied().unwrap_or(0);
        if l.id == a.layer_id {
            c.name = name.clone().into_bytes();
        }
        copies.push(c);
    }
    session.doc.layers.extend(copies);
    for (&from, &to) in &new_ids {
        copy_layer_data(session, from, to);
    }
    let id = new_ids[&a.layer_id];
    session.doc.active_layer = session.doc.find_layer_index(id).unwrap_or(0);
    let copied: Vec<guides::Guide> = session.v5.layout.content.guides.iter().filter(|g| g.artboard == a.layer_id).cloned().collect();
    let content = &mut session.v5.layout.content;
    guides::add(content, copied.into_iter().map(|g| guides::Guide { artboard: id, ..g }));
    content.artboards.push(Artboard { layer_id: id, ..a });
    // The canvas grows first, because a mask has only the size of the canvas.
    canvas::grow(session, growth);
    super::moves::apply(session, &[Shift { id, dx, dy }]);
    Ok(result(session, id, growth))
}

fn delete(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let a = board_param(session, p)?;
    let keep = p.bool("keepLayers", false)?;
    let tree = Tree::new(&session.doc);
    let inside: Vec<u32> = tree.descendants(a.layer_id).into_iter().map(|i| session.doc.layers[i].id).collect();
    let removed = 1 + if keep { 0 } else { inside.len() };
    if session.doc.layers.len() <= removed {
        return Err("The document must keep at least one layer".into());
    }
    if tree.layer(a.layer_id).is_some_and(|l| l.flags.locked_all) {
        return Err("The artboard is locked".into());
    }
    guides::sync(session);
    session.push_history("Delete Artboard");
    prune(session);
    let gone: HashSet<u32> = if keep { HashSet::new() } else { inside.into_iter().collect() };
    let active = session.doc.layers.get(session.doc.active_layer).map(|l| l.id);
    for l in session.doc.layers.iter_mut().filter(|l| l.parent_id == a.layer_id) {
        l.parent_id = 0;
    }
    session.doc.layers.retain(|l| l.id != a.layer_id && !gone.contains(&l.id));
    session.doc.active_layer = active.and_then(|i| session.doc.find_layer_index(i)).unwrap_or(session.doc.layers.len() - 1);
    let content = &mut session.v5.layout.content;
    content.artboards.retain(|b| b.layer_id != a.layer_id);
    content.guides.retain(|g| g.artboard != a.layer_id);
    guides::publish(session);
    Ok(json!({"ok": true, "id": a.layer_id, "removedLayers": removed, "artboards": session.v5.layout.content.artboards.len()}))
}

fn rename(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let a = board_param(session, p)?;
    let name = p.required_str("name")?.trim();
    if name.is_empty() || name.chars().count() > 255 {
        return Err("`name` must have 1 to 255 characters".into());
    }
    if let Some(i) = session.doc.find_layer_index(a.layer_id).filter(|&i| layer_name(&session.doc.layers[i]) != name) {
        session.push_history("Rename Artboard");
        session.doc.layers[i].name = name.as_bytes().to_vec();
    }
    Ok(json!({"ok": true, "id": a.layer_id, "name": name}))
}

fn set_background(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let a = board_param(session, p)?;
    let background = read_background(p, a.background)?;
    if background != a.background {
        session.push_history("Artboard Background");
        prune(session);
        for b in session.v5.layout.content.artboards.iter_mut().filter(|b| b.layer_id == a.layer_id) {
            b.background = background;
        }
    }
    let c = background.color();
    Ok(json!({"ok": true, "id": a.layer_id, "background": background.name(), "color": [c.r, c.g, c.b, c.a]}))
}

const ORDER: &[&str] = &["forward", "backward", "toFront", "toBack"];

fn reorder(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let a = board_param(session, p)?;
    let ids: Vec<u32> = live(session, &session.doc).iter().map(|b| b.layer_id).collect();
    let now = ids.iter().position(|&i| i == a.layer_id).unwrap_or(0);
    let last = ids.len() - 1;
    let to = match choice(p, "direction", ORDER, 0)? {
        0 => (now + 1).min(last),
        1 => now.saturating_sub(1),
        2 => last,
        _ => 0,
    };
    if to != now {
        let mut order = ids.clone();
        order.remove(now);
        order.insert(to, a.layer_id);
        let next = order.get(to + 1).copied();
        // The block of the next artboard starts with its lowest layer.
        let before = next.and_then(|n| {
            let tree = Tree::new(&session.doc);
            let low = tree.descendants(n).into_iter().chain(tree.index(n)).min()?;
            Some(session.doc.layers[low].id)
        });
        session.push_history("Reorder Artboards");
        move_block(&mut session.doc, a.layer_id, 0, before);
    }
    let names: Vec<Value> = live(session, &session.doc).iter().map(|b| json!(b.layer_id)).collect();
    Ok(json!({"ok": true, "id": a.layer_id, "position": to, "order": names}))
}

fn nest_layers(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    if live(session, &session.doc).is_empty() {
        return Err("The document has no artboard".into());
    }
    let ids = if opt_ids(p, "ids")?.is_some() || opt_id(p, "id")?.is_some() {
        layer_ids(session, p)?
    } else {
        session.doc.layers.iter().map(|l| l.id).collect()
    };
    let plan = nest_plan(session, &ids);
    if !plan.is_empty() {
        session.push_history("Nest Layers");
        nest_by_position(session, &ids);
    }
    let changed: Vec<Value> = plan.iter().map(|&(id, target, _)| json!({"id": id, "artboard": target})).collect();
    Ok(json!({"ok": true, "nested": plan.len(), "layers": changed}))
}

fn arrange(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let boards = live(session, &session.doc);
    if boards.is_empty() {
        return Err("The document has no artboard".into());
    }
    let items: Vec<Item> = boards.iter().map(|b| Item { id: b.layer_id, rect: b.rect }).collect();
    let columns = p.u32("columns", 0, 0..=1000)? as usize;
    let gap = (p.i32("gapX", GAP, 0..=10_000)? as i64, p.i32("gapY", GAP, 0..=10_000)? as i64);
    let n = items.len();
    let columns = if columns > 0 { columns } else { (n as f64).sqrt().ceil() as usize }.clamp(1, n);
    let cells: Vec<(usize, usize)> = (0..n).map(|i| (i / columns, i % columns)).collect();
    let shifts = grid_shifts(&items, &cells, (0, 0), gap, CellAlign::Start, false);
    let moved = run_shifts(session, "Arrange Artboards", &shifts, false)?;
    let mut out = json!({"ok": true, "moved": moved.count, "columns": columns, "artboards": list_json(session)});
    moved.growth.report(&mut out);
    Ok(out)
}

fn list_json(session: &StudioSession) -> Vec<Value> {
    live(session, &session.doc).iter().map(|a| board_json(session, a)).collect()
}

fn find(session: &StudioSession, p: Params) -> Result<Value, String> {
    let point = match (opt_number(p, "x", -1e6..=1e6)?, opt_number(p, "y", -1e6..=1e6)?) {
        (Some(x), Some(y)) => Some((x, y)),
        (None, None) => None,
        _ => return Err("Use `x` and `y` together".into()),
    };
    let id = match point {
        Some((x, y)) => artboard_at(session, x, y),
        None => artboard_of(session, layer_ids(session, p)?[0]),
    };
    let board = live(session, &session.doc).into_iter().find(|a| Some(a.layer_id) == id);
    Ok(json!({"ok": true, "artboard": board.map(|a| board_json(session, &a))}))
}

/// Draws the content of one artboard without its background on the complete canvas, or with
/// the background below the content.
fn render_canvas(doc: &Document, a: &Artboard, background: bool, draw: &dyn Fn(&Document) -> Surface) -> Surface {
    let tree = Tree::new(doc);
    let mut layers = Vec::new();
    let c = a.background.color();
    if background && c.a > 0 {
        let mut l = Layer::new_raster(u32::MAX, b"Artboard Background", a.rect.w, a.rect.h, c);
        l.offset_x = a.rect.x;
        l.offset_y = a.rect.y;
        layers.push(l);
    }
    let mut first = true;
    for i in tree.descendants(a.layer_id) {
        let mut l = doc.layers[i].clone_layer(doc.layers[i].id);
        // Without the group, its direct children are at the root. The document that `draw`
        // gets has no artboard, so it can use the normal compositor.
        if l.parent_id == a.layer_id {
            l.parent_id = 0;
            // The lowest layer has nothing to clip to. It must not clip to the background.
            if first && l.kind != LayerKind::Group {
                l.flags.clipped = false;
            }
            first = false;
        }
        layers.push(l);
    }
    if layers.is_empty() {
        return Surface::blank(doc.w, doc.h);
    }
    draw(&Document {
        w: doc.w,
        h: doc.h,
        ppi: doc.ppi,
        mode: doc.mode,
        depth: doc.depth,
        next_layer_id: doc.next_layer_id,
        active_layer: 0,
        layers,
        has_selection: false,
        selection: crate::rt_core::raster::Mask8::new(1, 1, 0),
        guides: Vec::new(),
    })
}

/// Cuts a rectangle out of a canvas. A part outside of the canvas has the color `outside`.
fn cut(canvas: &Surface, r: IRect, outside: Rgba8) -> Surface {
    let mut out = Surface::new(r.w, r.h, outside);
    copy_into(&mut out, canvas, r.x.saturating_neg(), r.y.saturating_neg());
    out
}

/// Draws one artboard with its background. `scale` 1 gives one output pixel for each pixel.
pub fn render_artboard(session: &StudioSession, id: u32, scale: f64) -> Result<Surface, String> {
    render_with(session, id, scale, true)
}

/// Draws one artboard. Without `background`, empty parts stay transparent.
pub fn render_with(session: &StudioSession, id: u32, scale: f64, background: bool) -> Result<Surface, String> {
    let a =
        live(session, &session.doc).into_iter().find(|a| a.layer_id == id).ok_or_else(|| format!("The document has no artboard with the id {id}"))?;
    if !scale.is_finite() || scale <= 0.0 {
        return Err("The scale must be above 0".into());
    }
    let size = |v: u32| (v as f64 * scale).round().max(1.0);
    let (w, h) = (size(a.rect.w), size(a.rect.h));
    if w > MAX_DIM as f64 || h > MAX_DIM as f64 {
        return Err(format!("The image would be {w} x {h} pixels. The largest image is {MAX_DIM} x {MAX_DIM} pixels."));
    }
    let draw = |d: &Document| crate::studio5::compositor::composite_doc(session, d);
    let canvas = render_canvas(&session.doc, &a, background, &draw);
    let outside = if background { a.background.color() } else { Rgba8::transparent() };
    Ok(resample::resize(&cut(&canvas, a.rect, outside), w as u32, h as u32))
}

/// Flattens a document with artboards. `base` flattens a document without artboards.
///
/// The function keeps the stack order. Each artboard gets its background, and its rectangle
/// cuts its content. Layers outside of all artboards are drawn on the complete canvas.
pub fn composite(session: &StudioSession, doc: &Document, base: impl Fn(&Document) -> Surface) -> Surface {
    let boards = live(session, doc);
    if boards.is_empty() {
        return base(doc);
    }
    let tree = Tree::new(doc);
    let mut out = Surface::blank(doc.w, doc.h);
    let mut empty = true;
    let mut waiting: Vec<usize> = Vec::new();
    let flush = |out: &mut Surface, waiting: &mut Vec<usize>, empty: bool| {
        if waiting.is_empty() {
            return;
        }
        let mut layers = Vec::new();
        if !empty {
            let mut below = Layer::new_raster(u32::MAX, b"Below", 1, 1, Rgba8::transparent());
            below.pixels = std::mem::replace(out, Surface::blank(1, 1));
            layers.push(below);
        }
        layers.extend(waiting.drain(..).map(|i| doc.layers[i].clone_layer(doc.layers[i].id)));
        let part = Document { layers, guides: Vec::new(), ..Document::new(1, 1, Rgba8::transparent()) };
        *out = base(&Document { w: doc.w, h: doc.h, ppi: doc.ppi, mode: doc.mode, depth: doc.depth, ..part });
    };
    for (i, l) in doc.layers.iter().enumerate() {
        let root = tree.ancestors(l.id).last().copied().unwrap_or(l.id);
        let Some(a) = boards.iter().find(|b| b.layer_id == root) else {
            waiting.push(i);
            continue;
        };
        if l.id != root || !l.flags.visible {
            continue;
        }
        flush(&mut out, &mut waiting, empty);
        let image = cut(&render_canvas(doc, a, true, &base), a.rect, a.background.color());
        draw_over(&mut out, &image, a.rect);
        empty = false;
    }
    flush(&mut out, &mut waiting, empty);
    out
}

fn draw_over(out: &mut Surface, image: &Surface, place: IRect) {
    let stride = out.w as usize * 4;
    out.data.par_chunks_mut(stride).enumerate().for_each(|(y, row)| {
        let sy = y as i64 - place.top();
        if sy < 0 || sy >= image.h as i64 {
            return;
        }
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let sx = x as i64 - place.left();
            if sx < 0 || sx >= image.w as i64 {
                continue;
            }
            let c = image.get_pixel(sx as u32, sy as u32);
            let below = Rgba8::new(px[0], px[1], px[2], px[3]);
            if below.a == 0 || c.a == 255 {
                // Nothing is below, or nothing of it is visible. The color stays exact.
                if c.a > 0 {
                    px.copy_from_slice(&[c.r, c.g, c.b, c.a]);
                }
                continue;
            }
            let r = blend_rgba8(BlendMode::Normal, below, c, 255, x as u32, y as u32);
            px.copy_from_slice(&[r.r, r.g, r.b, r.a]);
        }
    });
}

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "layer.artboard.new",
        label: "New Artboard…",
        menu: "Layer",
        shortcut: None,
        description: "Add an artboard with a preset or a custom size",
    },
    CommandSpec {
        id: "layer.artboard.fromLayers",
        label: "Artboard From Layers…",
        menu: "Layer",
        shortcut: None,
        description: "Put layers into a new artboard with the size of their visible pixels",
    },
    CommandSpec {
        id: "layer.artboard.fromGroup",
        label: "Artboard From Group",
        menu: "Layer",
        shortcut: None,
        description: "Make an artboard from the group `id`, or from the active group",
    },
    CommandSpec {
        id: "layer.artboard.move",
        label: "Move Artboard…",
        menu: "Layer",
        shortcut: None,
        description: "Move an artboard with its layers and guides",
    },
    CommandSpec {
        id: "layer.artboard.resize",
        label: "Resize Artboard…",
        menu: "Layer",
        shortcut: None,
        description: "Change the size of an artboard. The layers do not change.",
    },
    CommandSpec {
        id: "layer.artboard.duplicate",
        label: "Duplicate Artboard…",
        menu: "Layer",
        shortcut: None,
        description: "Copy an artboard with all its layers and guides",
    },
    CommandSpec {
        id: "layer.artboard.delete",
        label: "Delete Artboard…",
        menu: "Layer",
        shortcut: None,
        description: "Delete an artboard with its layers, or keep the layers",
    },
    CommandSpec {
        id: "layer.artboard.rename",
        label: "Rename Artboard…",
        menu: "Layer",
        shortcut: None,
        description: "Change the name of an artboard",
    },
    CommandSpec {
        id: "layer.artboard.background",
        label: "Artboard Background…",
        menu: "Layer",
        shortcut: None,
        description: "Set a white, black, transparent or custom background",
    },
    CommandSpec {
        id: "layer.artboard.reorder",
        label: "Reorder Artboard…",
        menu: "Layer",
        shortcut: None,
        description: "Move an artboard up or down in the stack of artboards",
    },
    CommandSpec {
        id: "layer.artboard.arrange",
        label: "Arrange Artboards…",
        menu: "Layer",
        shortcut: None,
        description: "Put all artboards into rows and columns",
    },
    CommandSpec {
        id: "layer.artboard.nestLayers",
        label: "Nest Layers in Artboards",
        menu: "Layer",
        shortcut: None,
        description: "Put each layer into the artboard that contains it",
    },
    CommandSpec {
        id: "layer.artboard.list",
        label: "List Artboards",
        menu: "Layer",
        shortcut: None,
        description: "Show the names, rectangles and backgrounds of all artboards",
    },
    CommandSpec {
        id: "layer.artboard.find",
        label: "Find Artboard",
        menu: "Layer",
        shortcut: None,
        description: "Find the artboard of the layer `id`, or at the point `x`, `y`",
    },
];

const ID: ParamSpec = ParamSpec::int("id", "Artboard id (0 = active artboard)", Unit::None, 0, i32::MAX, 0);
const PRESET: ParamSpec = ParamSpec::choice("preset", "Preset", &NAMES, 0);
const NAME: ParamSpec = ParamSpec::text("name", "Name (empty = automatic)", "");
const X: ParamSpec = ParamSpec::text("x", "X (empty = automatic)", "");
const Y: ParamSpec = ParamSpec::text("y", "Y (empty = automatic)", "");
const COLOR: ParamSpec = ParamSpec::color("color", "Custom color", [255, 255, 255]);

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "layer.artboard.new" => {
            static P: [ParamSpec; 11] = [
                PRESET,
                ParamSpec::text("width", "Width", "1920"),
                ParamSpec::text("height", "Height", "1080"),
                ParamSpec::choice("unit", "Units", UNIT_NAMES, 0),
                ParamSpec::bool("landscape", "Landscape", false),
                NAME,
                X,
                Y,
                ParamSpec::choice("background", "Background", BACKGROUNDS, 0),
                COLOR,
                ParamSpec::bool("nest", "Put layers at this place into the artboard", false),
            ];
            &P
        }
        "layer.artboard.fromLayers" => {
            static P: [ParamSpec; 5] = [
                ParamSpec::text("ids", "Layer ids (empty = active layer)", ""),
                NAME,
                ParamSpec::int("padding", "Free space around the layers", Unit::Pixels, 0, 10_000, 0),
                ParamSpec::choice("background", "Background", BACKGROUNDS, 2),
                COLOR,
            ];
            &P
        }
        "layer.artboard.fromGroup" => {
            static P: [ParamSpec; 3] = [
                ParamSpec::int("id", "Group id (0 = active layer)", Unit::None, 0, i32::MAX, 0),
                ParamSpec::choice("background", "Background", BACKGROUNDS, 2),
                COLOR,
            ];
            &P
        }
        "layer.artboard.nestLayers" => {
            static P: [ParamSpec; 1] = [ParamSpec::text("ids", "Layer ids (empty = all layers)", "")];
            &P
        }
        "layer.artboard.find" => {
            static P: [ParamSpec; 1] = [ParamSpec::int("id", "Layer id (0 = active layer)", Unit::None, 0, i32::MAX, 0)];
            &P
        }
        "layer.artboard.move" => {
            static P: [ParamSpec; 5] = [
                ID,
                ParamSpec::text("x", "X (empty = no change)", ""),
                ParamSpec::text("y", "Y (empty = no change)", ""),
                ParamSpec::text("dx", "Horizontal distance", ""),
                ParamSpec::text("dy", "Vertical distance", ""),
            ];
            &P
        }
        "layer.artboard.resize" => {
            static P: [ParamSpec; 7] = [
                ID,
                PRESET,
                ParamSpec::text("width", "Width (empty = no change)", ""),
                ParamSpec::text("height", "Height (empty = no change)", ""),
                ParamSpec::choice("unit", "Units", UNIT_NAMES, 0),
                ParamSpec::bool("landscape", "Landscape", false),
                ParamSpec::choice("anchor", "Fixed point", ANCHORS, 0),
            ];
            &P
        }
        "layer.artboard.duplicate" => {
            static P: [ParamSpec; 4] = [ID, NAME, X, Y];
            &P
        }
        "layer.artboard.delete" => {
            static P: [ParamSpec; 2] = [ID, ParamSpec::bool("keepLayers", "Keep the layers", false)];
            &P
        }
        "layer.artboard.rename" => {
            static P: [ParamSpec; 2] = [ID, ParamSpec::text("name", "Name", "Artboard")];
            &P
        }
        "layer.artboard.background" => {
            static P: [ParamSpec; 3] = [ID, ParamSpec::choice("background", "Background", BACKGROUNDS, 0), COLOR];
            &P
        }
        "layer.artboard.reorder" => {
            static P: [ParamSpec; 2] = [ID, ParamSpec::choice("direction", "Direction", ORDER, 0)];
            &P
        }
        "layer.artboard.arrange" => {
            static P: [ParamSpec; 3] = [
                ParamSpec::int("columns", "Columns (0 = automatic)", Unit::None, 0, 1000, 0),
                ParamSpec::int("gapX", "Horizontal gap", Unit::Pixels, 0, 10_000, GAP),
                ParamSpec::int("gapY", "Vertical gap", Unit::Pixels, 0, 10_000, GAP),
            ];
            &P
        }
        _ => &[],
    }
}

pub fn run(session: &mut StudioSession, id: &str, p: Params) -> Option<Result<Value, String>> {
    Some(match id {
        "layer.artboard.new" => new_artboard(session, p),
        "layer.artboard.fromLayers" => from_layers(session, p),
        "layer.artboard.fromGroup" => from_group(session, p),
        "layer.artboard.move" => move_board(session, p),
        "layer.artboard.resize" => resize(session, p),
        "layer.artboard.duplicate" => duplicate(session, p),
        "layer.artboard.delete" => delete(session, p),
        "layer.artboard.rename" => rename(session, p),
        "layer.artboard.background" => set_background(session, p),
        "layer.artboard.reorder" => reorder(session, p),
        "layer.artboard.arrange" => arrange(session, p),
        "layer.artboard.nestLayers" => nest_layers(session, p),
        "layer.artboard.list" => {
            let list = list_json(session);
            Ok(json!({"ok": true, "count": list.len(), "artboards": list}))
        }
        "layer.artboard.find" => find(session, p),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::layout::testkit::*;

    fn layer(s: &StudioSession, id: u32) -> &Layer {
        &s.doc.layers[s.doc.find_layer_index(id).unwrap()]
    }

    fn id_of(v: &Value) -> u32 {
        v["id"].as_u64().unwrap() as u32
    }

    #[test]
    fn presets_use_the_resolution_and_the_canvas_grows() {
        assert!(PRESETS.iter().enumerate().all(|(i, p)| NAMES[i + 1] == p.name && p.w > 0.0 && !p.category.is_empty()));
        assert_eq!(NAMES.iter().collect::<HashSet<_>>().len(), NAMES.len(), "each preset has its own name");
        let mut s = session(300, 200);
        s.doc.ppi = 300;
        let r = run_ok(&mut s, "layer.artboard.new", json!({"preset": "a4"}));
        // 210 mm x 297 mm at 300 ppi.
        assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(2480), Some(3508)));
        assert_eq!((r["x"].as_i64(), r["name"].as_str()), (Some(0), Some("A4")));
        assert_eq!((s.doc.w, s.doc.h), (2480, 3508));
        let r = run_ok(&mut s, "layer.artboard.new", json!({"preset": "iPhone 16", "landscape": true}));
        assert_eq!((r["x"].as_i64(), r["width"].as_u64()), (Some(2580), Some(852)));
        assert_eq!(s.doc.w, 2580 + 852);
        let r = run_ok(&mut s, "layer.artboard.new", json!({"width": 50, "height": 60, "x": -70, "y": -10}));
        assert_eq!((r["x"].as_i64(), r["y"].as_i64(), r["name"].as_str()), (Some(0), Some(0), Some("Artboard 1")));
        assert_eq!(r["shift"], json!([70, 10]));
        assert_eq!(run_ok(&mut s, "layer.artboard.list", json!({}))["artboards"][0]["x"], 70);
        assert!(run_err(&mut s, "layer.artboard.new", json!({"width": 20_000})).contains("width"));
        assert!(run_err(&mut s, "layer.artboard.new", json!({"x": 16_000, "width": 500})).contains("largest canvas"));
        assert!(run_err(&mut s, "layer.artboard.new", json!({"preset": "x"})).contains("preset"));
        for _ in 0..3 {
            undo(&mut s);
        }
        assert_eq!((s.doc.w, s.doc.h, s.doc.layers.len()), (300, 200, 1));
        assert!(live(&s, &s.doc).is_empty());
    }

    /// A document with one artboard at (20, 10) with 60 x 40 pixels, and content.
    fn sample() -> (StudioSession, u32, u32) {
        let mut s = session(120, 80);
        let a = add_box(&mut s, "in", IRect::new(30, 20, 20, 15), 0);
        let r = run_ok(&mut s, "layer.artboard.new", json!({"x": 20, "y": 10, "width": 60, "height": 40, "nest": true}));
        assert_eq!(r["nested"], 1);
        let id = id_of(&r);
        assert_eq!(layer(&s, a).parent_id, id);
        (s, id, a)
    }

    #[test]
    fn the_artboard_render_equals_a_crop_of_the_composite() {
        let (mut s, id, _) = sample();
        // Content that goes over the edge, a half transparent layer, and a layer at the root.
        let over = add_box(&mut s, "over", IRect::new(60, 30, 40, 30), id);
        let i = s.doc.find_layer_index(over).unwrap();
        s.doc.layers[i].opacity = 130;
        add_box(&mut s, "outside", IRect::new(0, 60, 15, 15), 0);
        for background in ["white", "black", "transparent", "custom"] {
            run_ok(&mut s, "layer.artboard.background", json!({"id": id, "background": background, "color": [10, 200, 30, 90]}));
            let base = |d: &Document| crate::studio_pro3::composite_document_fast(d, &s.ext_styles, &s.vector_masks);
            let all = composite(&s, &s.doc, base);
            let r = IRect::new(20, 10, 60, 40);
            let image = render_artboard(&s, id, 1.0).unwrap();
            assert_eq!(image.data, cut(&all, r, Rgba8::transparent()).data, "{background}");
            // The rectangle cuts the content, and the layer at the root is still there.
            assert_eq!(all.get_pixel(85, 40), Rgba8::transparent());
            assert_eq!(all.get_pixel(5, 65).a, 255);
            assert_eq!(image.get_pixel(0, 0).a, [255, 255, 0, 90][BACKGROUNDS.iter().position(|b| *b == background).unwrap()]);
        }
        // With a transparent background and content inside, the plain composite is the same too.
        let (mut s, id, _) = sample();
        run_ok(&mut s, "layer.artboard.background", json!({"background": "transparent", "id": id}));
        let plain = crate::studio_pro3::composite_document_fast(&s.doc, &s.ext_styles, &s.vector_masks);
        assert_eq!(render_artboard(&s, id, 1.0).unwrap().data, cut(&plain, IRect::new(20, 10, 60, 40), Rgba8::transparent()).data);
    }

    #[test]
    fn the_scale_changes_the_size_of_the_image() {
        let (s, id, _) = sample();
        for (scale, w, h) in [(2.0, 120, 80), (0.5, 30, 20), (0.001, 1, 1)] {
            let image = render_artboard(&s, id, scale).unwrap();
            assert_eq!((image.w, image.h), (w, h));
            assert!(image.data.chunks_exact(4).all(|p| p[3] == 255));
        }
        for bad in [0.0, -1.0, f64::NAN, 1e9] {
            assert!(render_artboard(&s, id, bad).is_err());
        }
        assert!(render_artboard(&s, 1, 1.0).unwrap_err().contains("no artboard"));
    }

    #[test]
    fn an_artboard_moves_with_its_layers_and_guides() {
        let (mut s, id, a) = sample();
        run_ok(&mut s, "view.newGuide", json!({"artboard": id, "position": 5}));
        assert_eq!(s.doc.guides[0].pos_px, 25);
        let r = run_ok(&mut s, "layer.artboard.move", json!({"id": id, "x": 100, "dy": -5}));
        assert_eq!((r["x"].as_i64(), r["y"].as_i64()), (Some(100), Some(5)));
        assert_eq!((layer(&s, a).offset_x, layer(&s, a).offset_y), (110, 15));
        assert_eq!((s.doc.guides[0].pos_px, s.doc.w), (105, 160));
        // A move beyond the left edge moves the complete document.
        let r = run_ok(&mut s, "layer.artboard.move", json!({"id": id, "x": -30}));
        assert_eq!((r["x"].as_i64(), r["shift"].clone(), s.doc.w), (Some(0), json!([30, 0]), 190));
        assert_eq!(layer(&s, a).offset_x, 10);
        undo(&mut s);
        undo(&mut s);
        assert_eq!((required_rect(&s, id).unwrap(), s.doc.w), (IRect::new(20, 10, 60, 40), 120));
        // Another command moves all layers by the same distance.
        for l in &mut s.doc.layers {
            l.offset_x -= 7;
        }
        assert_eq!(required_rect(&s, id).unwrap().x, 13);
    }

    #[test]
    fn a_layer_goes_to_the_artboard_that_contains_it() {
        let (mut s, id, a) = sample();
        let second = id_of(&run_ok(&mut s, "layer.artboard.new", json!({"x": 80, "y": 10, "width": 40, "height": 40})));
        let r = run_ok(&mut s, "layer.move", json!({"id": a, "dx": 55}));
        assert_eq!((r["nested"].as_u64(), layer(&s, a).parent_id), (Some(1), second));
        assert!(s.doc.find_layer_index(a) < s.doc.find_layer_index(second), "a child is below the header");
        // Less than one half is outside, so the layer stays.
        run_ok(&mut s, "layer.move", json!({"id": a, "dx": -12}));
        assert_eq!(layer(&s, a).parent_id, second);
        run_ok(&mut s, "layer.move", json!({"id": a, "dx": 0, "dy": 40}));
        assert_eq!(layer(&s, a).parent_id, 0);
        undo(&mut s);
        assert_eq!(layer(&s, a).parent_id, second);
        run_ok(&mut s, "layer.move", json!({"id": a, "dx": -50, "autoNest": false}));
        assert_eq!(layer(&s, a).parent_id, second);
        let r = run_ok(&mut s, "layer.artboard.nestLayers", json!({}));
        assert_eq!((r["nested"].as_u64(), layer(&s, a).parent_id), (Some(1), id));
        let steps = s.past.len();
        assert_eq!(run_ok(&mut s, "layer.artboard.nestLayers", json!({}))["nested"], 0);
        assert_eq!(s.past.len(), steps);
        assert_eq!(run_ok(&mut s, "layer.artboard.find", json!({"id": a}))["artboard"]["id"], id);
        assert_eq!(run_ok(&mut s, "layer.artboard.find", json!({"x": 90, "y": 20}))["artboard"]["id"], second);
        assert!(run_ok(&mut s, "layer.artboard.find", json!({"x": 0, "y": 0}))["artboard"].is_null());
    }

    #[test]
    fn duplicates_have_new_ids_and_the_same_picture() {
        let (mut s, id, a) = sample();
        s.vector_masks.insert(a, rect_mask(120, 80, IRect::new(30, 20, 10, 15)));
        let r = run_ok(&mut s, "layer.artboard.duplicate", json!({"id": id}));
        let copy = id_of(&r);
        assert_eq!((r["name"].as_str(), r["x"].as_i64(), r["layers"].as_u64()), (Some("Artboard 1 copy"), Some(180), Some(1)));
        assert_ne!(copy, id);
        assert_eq!(render_artboard(&s, copy, 1.0).unwrap().data, render_artboard(&s, id, 1.0).unwrap().data);
        assert_eq!(s.doc.layers.iter().map(|l| l.id).collect::<HashSet<_>>().len(), s.doc.layers.len());
        let r = run_ok(&mut s, "layer.artboard.delete", json!({"id": id}));
        assert_eq!((r["removedLayers"].as_u64(), r["artboards"].as_u64()), (Some(2), Some(1)));
        assert!(s.doc.find_layer_index(a).is_none());
        let r = run_ok(&mut s, "layer.artboard.delete", json!({"id": copy, "keepLayers": true}));
        assert_eq!(r["removedLayers"], 1);
        assert!(s.doc.layers.iter().all(|l| l.parent_id == 0) && live(&s, &s.doc).is_empty());
        undo(&mut s);
        undo(&mut s);
        assert_eq!(live(&s, &s.doc).len(), 2);
    }

    #[test]
    fn artboards_come_from_layers_and_groups() {
        let mut s = session(200, 100);
        let a = add_box(&mut s, "a", IRect::new(10, 10, 20, 20), 0);
        let mid = add_box(&mut s, "mid", IRect::new(0, 0, 5, 5), 0);
        let b = add_box(&mut s, "b", IRect::new(50, 30, 20, 20), 0);
        let r = run_ok(&mut s, "layer.artboard.fromLayers", json!({"ids": [b, a], "padding": 5, "name": "Über"}));
        let id = id_of(&r);
        assert_eq!((r["x"].as_i64(), r["y"].as_i64(), r["width"].as_u64(), r["height"].as_u64()), (Some(5), Some(5), Some(70), Some(50)));
        assert_eq!(s.doc.layers.iter().map(|l| l.id).collect::<Vec<_>>(), [1, mid, a, b, id]);
        assert_eq!(layer_name(layer(&s, id)), "Über");
        assert!(run_err(&mut s, "layer.artboard.fromLayers", json!({"ids": [id]})).contains("artboard"));
        let outer = add_group(&mut s, "outer", 0);
        let g = add_group(&mut s, "g", outer);
        let c = add_box(&mut s, "c", IRect::new(100, 40, 30, 20), g);
        let r = run_ok(&mut s, "layer.artboard.fromGroup", json!({"id": g}));
        assert_eq!((id_of(&r), r["width"].as_u64()), (g, Some(30)));
        assert_eq!((layer(&s, g).parent_id, layer(&s, c).parent_id), (0, g));
        assert!(run_err(&mut s, "layer.artboard.fromGroup", json!({"id": a})).contains("not a group"));
        assert!(run_err(&mut s, "layer.artboard.fromGroup", json!({"id": outer})).contains("no visible pixels"));
    }

    #[test]
    fn size_order_and_name_can_change() {
        let (mut s, id, a) = sample();
        let second = id_of(&run_ok(&mut s, "layer.artboard.new", json!({"width": 30, "height": 30})));
        let r = run_ok(&mut s, "layer.artboard.resize", json!({"id": id, "width": 40, "anchor": "center"}));
        assert_eq!((r["x"].as_i64(), r["width"].as_u64(), r["height"].as_u64()), (Some(30), Some(40), Some(40)));
        assert_eq!(layer(&s, a).offset_x, 30, "the layers do not move");
        let order = |v: Value| v["order"].clone();
        assert_eq!(order(run_ok(&mut s, "layer.artboard.reorder", json!({"id": id, "direction": "toFront"}))), json!([second, id]));
        assert_eq!(order(run_ok(&mut s, "layer.artboard.reorder", json!({"id": id, "direction": "backward"}))), json!([id, second]));
        assert_eq!(Tree::new(&s.doc).descendants(id).len(), 1);
        run_ok(&mut s, "layer.artboard.rename", json!({"id": id, "name": " Начало "}));
        assert_eq!(layer_name(layer(&s, id)), "Начало");
        assert!(run_err(&mut s, "layer.artboard.rename", json!({"id": id, "name": " "})).contains("name"));
        assert!(run_err(&mut s, "layer.artboard.rename", json!({"id": 1, "name": "x"})).contains("no artboard"));
        let r = run_ok(&mut s, "layer.artboard.arrange", json!({"columns": 1, "gapY": 10}));
        let at = |i: usize| (r["artboards"][i]["x"].as_i64().unwrap(), r["artboards"][i]["y"].as_i64().unwrap());
        assert_eq!((at(0), at(1)), ((0, 0), (0, 50)));
    }
}
