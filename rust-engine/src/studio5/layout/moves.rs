//! Moves of layers and groups with their masks, and the bounds of layers.
//!
//! A command first makes a list of [`Shift`] values and checks it. The document changes only
//! when nothing can fail any more.

use std::collections::HashSet;

use serde_json::{Value, json};

use super::args::{choice, layer_ids, neat, required_id};
use super::canvas::{self, remap_mask};
use super::geom::{BOUNDS_NAMES, BoundsMode, IRect, MAX_POS, Tree, layer_bounds, layer_name};
use super::units::{LengthUnit, Scale, UNIT_NAMES, opt_length, unit_param};
use super::{artboards, drag, guides};
use crate::rt_core::doc::{Layer, LayerKind};
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::compositor;
use crate::studio5::mask_link::{self, Links};
use crate::studio5::params::{ParamSpec, Params, Unit};

/// The movement of one layer, or of one group with all layers inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shift {
    pub id: u32,
    pub dx: i32,
    pub dy: i32,
}

fn position_locked(l: &Layer) -> bool {
    l.flags.locked_position || l.flags.locked_all
}

/// Fails if the layer, a group around it or a layer inside it has a locked position.
pub fn check_unlocked(tree: &Tree, id: u32) -> Result<(), String> {
    let around = std::iter::once(id).chain(tree.ancestors(id)).filter_map(|i| tree.layer(i));
    let inside = tree.descendants(id).into_iter().map(|i| &tree.doc.layers[i]);
    match around.chain(inside).find(|l| position_locked(l)) {
        Some(l) => Err(format!("The position of the layer {:?} is locked", layer_name(l))),
        None => Ok(()),
    }
}

/// Checks the locks and the new positions of a list of movements.
pub fn check(session: &StudioSession, shifts: &[Shift]) -> Result<(), String> {
    let tree = Tree::new(&session.doc);
    for s in shifts.iter().filter(|s| (s.dx, s.dy) != (0, 0)) {
        check_unlocked(&tree, s.id)?;
        let own = tree.index(s.id).into_iter();
        for l in own.chain(tree.descendants(s.id)).map(|i| &session.doc.layers[i]) {
            let far = |v: i32, d: i32| v.saturating_add(d).unsigned_abs() > MAX_POS as u32;
            if far(l.offset_x, s.dx) || far(l.offset_y, s.dy) {
                return Err(format!("The layer {:?} would be more than {MAX_POS} pixels away from the canvas", layer_name(l)));
            }
        }
    }
    Ok(())
}

/// Moves the layers of the list. The caller checks the list and adds the undo step before.
pub fn apply(session: &mut StudioSession, shifts: &[Shift]) {
    let canvas = (session.doc.w, session.doc.h);
    for s in shifts.iter().filter(|s| (s.dx, s.dy) != (0, 0)) {
        let shift = (s.dx, s.dy);
        let moved: Vec<usize> = {
            let tree = Tree::new(&session.doc);
            tree.index(s.id).into_iter().chain(tree.descendants(s.id)).collect()
        };
        let mut groups = HashSet::new();
        for i in moved {
            let l = &mut session.doc.layers[i];
            let id = l.id;
            if l.kind == LayerKind::Group {
                // The offset of a group has no effect on its layers, so it does not change.
                groups.insert(id);
            } else {
                drag::shift(l, s.dx, s.dy);
            }
            let links = mask_link::of(session, id);
            let l = &mut session.doc.layers[i];
            if l.has_mask && links.layer {
                l.mask = remap_mask(&l.mask, canvas, shift, canvas, true);
            }
            if !links.vector {
                continue;
            }
            if let Some(k) = session.v5.vector.masks.get(&id).cloned() {
                drag::move_path(session, id, &k, s.dx, s.dy);
            } else if let Some(m) = session.vector_masks.get_mut(&id) {
                *m = remap_mask(m, canvas, shift, canvas, true);
            }
        }
        let content = &mut session.v5.layout.content;
        for a in content.artboards.iter_mut().filter(|a| groups.contains(&a.layer_id)) {
            a.rect = a.rect.translate(s.dx, s.dy);
        }
        for g in content.guides.iter_mut().filter(|g| groups.contains(&g.artboard)) {
            g.pos += if g.horizontal { s.dy } else { s.dx } as f64;
        }
    }
    guides::publish(session);
}

/// The result of [`run_shifts`].
#[derive(Clone, Copy, Debug)]
pub struct Moved {
    /// Layers and groups with a new position.
    pub count: usize,
    pub growth: canvas::Growth,
    /// Layers that went to another artboard.
    pub nested: usize,
}

/// Checks the movements, adds one undo step and moves the layers. The canvas grows if an
/// artboard is outside of it after the move.
pub fn run_shifts(session: &mut StudioSession, label: &str, shifts: &[Shift], nest: bool) -> Result<Moved, String> {
    guides::sync(session);
    check(session, shifts)?;
    let count = shifts.iter().filter(|s| (s.dx, s.dy) != (0, 0)).count();
    let boards = artboards::live(session, &session.doc);
    // Only an artboard that moves can make the canvas larger.
    let moved_rects: Vec<IRect> = {
        let tree = Tree::new(&session.doc);
        boards
            .iter()
            .filter_map(|a| {
                let around = tree.ancestors(a.layer_id);
                let s = shifts.iter().find(|s| s.id == a.layer_id || around.contains(&s.id))?;
                ((s.dx, s.dy) != (0, 0)).then(|| a.rect.translate(s.dx, s.dy))
            })
            .collect()
    };
    let growth = canvas::plan(&session.doc, moved_rects)?;
    if count == 0 {
        return Ok(Moved { count, growth, nested: 0 });
    }
    session.push_history(label);
    // The canvas grows first, because a mask has only the size of the canvas.
    canvas::grow(session, growth);
    apply(session, shifts);
    let nested = if nest && !boards.is_empty() {
        let ids: Vec<u32> = shifts.iter().filter(|s| (s.dx, s.dy) != (0, 0)).map(|s| s.id).collect();
        artboards::nest_by_position(session, &ids)
    } else {
        0
    };
    Ok(Moved { count, growth, nested })
}

/// The box around several layers or groups. `None` if none of them has bounds.
pub fn union_bounds(session: &StudioSession, tree: &Tree, ids: &[u32], mode: BoundsMode) -> Option<IRect> {
    ids.iter().filter_map(|&id| layer_bounds(session, tree, id, mode)).reduce(IRect::union)
}

const DIRECTIONS: &[&str] = &["left", "right", "up", "down"];

/// The point of the bounds that `x` and `y` describe.
const ANCHORS: &[&str] = &["topLeft", "top", "topRight", "left", "center", "right", "bottomLeft", "bottom", "bottomRight"];

const RELATIVE: &[&str] = &["canvas", "artboard"];
const MASKS: &[&str] = &["layer", "vector", "both"];

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "layer.move",
        label: "Move Layers…",
        menu: "Layer",
        shortcut: None,
        description: "Move layers and groups with their linked masks by a distance in pixels",
    },
    CommandSpec {
        id: "layer.nudge",
        label: "Nudge Layers…",
        menu: "Layer",
        shortcut: None,
        description: "Move layers by one step, or by ten steps with `large`",
    },
    CommandSpec {
        id: "layer.setPosition",
        label: "Set Layer Position…",
        menu: "Layer",
        shortcut: None,
        description: "Move layers so that one point of their bounds has the given position",
    },
    CommandSpec {
        id: "layer.bounds",
        label: "Layer Bounds…",
        menu: "Layer",
        shortcut: None,
        description: "Show the position and size of layers from visible pixels or shapes",
    },
    CommandSpec {
        id: "layer.linkMask",
        label: "Link Mask…",
        menu: "Layer",
        shortcut: None,
        description: "Link a mask with its layer, or unlink it, so that a move does not change the mask",
    },
];

const IDS: ParamSpec = ParamSpec::text("ids", "Layer ids (empty = active layer)", "");
const BOUNDS: ParamSpec = ParamSpec::choice("bounds", "Bounds from", BOUNDS_NAMES, 0);

pub fn params(id: &str) -> &'static [ParamSpec] {
    const M: i32 = MAX_POS;
    match id {
        "layer.move" => {
            const { &[IDS, ParamSpec::int("dx", "Horizontal", Unit::Pixels, -M, M, 0), ParamSpec::int("dy", "Vertical", Unit::Pixels, -M, M, 0)] }
        }
        "layer.nudge" => {
            const {
                &[
                    IDS,
                    ParamSpec::choice("direction", "Direction", DIRECTIONS, 0),
                    ParamSpec::int("distance", "Distance", Unit::Pixels, 1, 10_000, 1),
                    ParamSpec::bool("large", "Ten times the distance", false),
                ]
            }
        }
        "layer.setPosition" => {
            const {
                &[
                    IDS,
                    ParamSpec::text("x", "X (empty = no change)", ""),
                    ParamSpec::text("y", "Y (empty = no change)", ""),
                    ParamSpec::choice("unit", "Units", UNIT_NAMES, 0),
                    ParamSpec::choice("anchor", "Reference point", ANCHORS, 0),
                    ParamSpec::choice("relativeTo", "Relative to", RELATIVE, 0),
                    BOUNDS,
                ]
            }
        }
        "layer.bounds" => const { &[IDS, BOUNDS] },
        "layer.linkMask" => {
            const {
                &[
                    ParamSpec::int("id", "Layer id (0 = active layer)", Unit::None, 0, i32::MAX, 0),
                    ParamSpec::choice("mask", "Mask", MASKS, 2),
                    ParamSpec::bool("linked", "Linked", true),
                ]
            }
        }
        _ => &[],
    }
}

pub fn run(session: &mut StudioSession, id: &str, p: Params) -> Option<Result<Value, String>> {
    Some(match id {
        "layer.move" => move_layers(session, p),
        "layer.nudge" => nudge(session, p),
        "layer.setPosition" => set_position(session, p),
        "layer.bounds" => bounds(session, p),
        "layer.linkMask" => link_mask(session, p),
        _ => return None,
    })
}

/// The movable units of the layers that the caller gives.
pub fn units(session: &StudioSession, p: Params) -> Result<Vec<u32>, String> {
    Ok(Tree::new(&session.doc).units(&layer_ids(session, p)?))
}

/// The movable units together with all layers that are linked with them.
fn with_links(session: &StudioSession, ids: &[u32]) -> Vec<u32> {
    Tree::new(&session.doc).units(&compositor::linked_all(session, ids))
}

fn auto_nest(session: &StudioSession, p: Params) -> Result<bool, String> {
    p.bool("autoNest", session.v5.layout.prefs.auto_nest)
}

/// Moves all units by the same distance.
fn shift_all(session: &mut StudioSession, label: &str, ids: &[u32], dx: i32, dy: i32, nest: bool) -> Result<Value, String> {
    let shifts: Vec<Shift> = ids.iter().map(|&id| Shift { id, dx, dy }).collect();
    let moved = run_shifts(session, label, &shifts, nest)?;
    let bounds = union_bounds(session, &Tree::new(&session.doc), ids, BoundsMode::Pixels);
    let mut out = json!({
        "ok": true, "moved": moved.count, "ids": ids, "dx": dx, "dy": dy, "nested": moved.nested,
        "bounds": bounds.map(IRect::json),
    });
    moved.growth.report(&mut out);
    Ok(out)
}

fn move_layers(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let ids = with_links(session, &units(session, p)?);
    let dx = p.i32("dx", 0, -MAX_POS..=MAX_POS)?;
    let dy = p.i32("dy", 0, -MAX_POS..=MAX_POS)?;
    let nest = auto_nest(session, p)?;
    shift_all(session, "Move", &ids, dx, dy, nest)
}

fn nudge(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let ids = with_links(session, &units(session, p)?);
    let distance = p.i32("distance", 1, 1..=10_000)? * if p.bool("large", false)? { 10 } else { 1 };
    let (dx, dy) = [(-1, 0), (1, 0), (0, -1), (0, 1)][choice(p, "direction", DIRECTIONS, 0)?];
    let nest = auto_nest(session, p)?;
    shift_all(session, "Nudge", &ids, dx * distance, dy * distance, nest)
}

fn set_position(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let ids = units(session, p)?;
    let mode = BoundsMode::from_index(choice(p, "bounds", BOUNDS_NAMES, 0)?);
    let unit = unit_param(p, "unit", LengthUnit::Px)?;
    let anchor = choice(p, "anchor", ANCHORS, 0)?;
    let frame = match choice(p, "relativeTo", RELATIVE, 0)? {
        0 => IRect::canvas(&session.doc),
        _ => {
            let id = artboards::artboard_of(session, ids[0]).ok_or("The layer is not on an artboard")?;
            artboards::required_rect(session, id)?
        }
    };
    let ppi = session.doc.ppi;
    let x = opt_length(p, "x", unit, Scale::new(ppi, frame.w as f64))?;
    let y = opt_length(p, "y", unit, Scale::new(ppi, frame.h as f64))?;
    if x.is_none() && y.is_none() {
        return Err("Missing `x` or `y`".into());
    }
    let b = union_bounds(session, &Tree::new(&session.doc), &ids, mode).ok_or("The layers have no visible pixels")?;
    // The factor is 0 for the left or top edge, 0.5 for the center, and 1 for the other edge.
    let (fx, fy) = ((anchor % 3) as f64 / 2.0, (anchor / 3) as f64 / 2.0);
    let delta = |want: Option<f64>, origin: i32, start: i32, size: u32, f: f64| -> Result<i32, String> {
        let Some(want) = want else { return Ok(0) };
        let d = (origin as f64 + want - (start as f64 + size as f64 * f)).round();
        if d.abs() <= 2.0 * MAX_POS as f64 { Ok(d as i32) } else { Err("The position is too far from the canvas".into()) }
    };
    let dx = delta(x, frame.x, b.x, b.w, fx)?;
    let dy = delta(y, frame.y, b.y, b.h, fy)?;
    let nest = auto_nest(session, p)?;
    shift_all(session, "Set Position", &with_links(session, &ids), dx, dy, nest)
}

fn bounds(session: &StudioSession, p: Params) -> Result<Value, String> {
    let ids = layer_ids(session, p)?;
    let mode = BoundsMode::from_index(choice(p, "bounds", BOUNDS_NAMES, 0)?);
    let tree = Tree::new(&session.doc);
    let items: Vec<Value> = ids
        .iter()
        .map(|&id| {
            let b = layer_bounds(session, &tree, id, mode).map(|b| {
                let (cx, cy) = (b.x as f64 + b.w as f64 / 2.0, b.y as f64 + b.h as f64 / 2.0);
                json!({"x": b.x, "y": b.y, "width": b.w, "height": b.h, "centerX": neat(cx), "centerY": neat(cy)})
            });
            json!({"id": id, "name": tree.name(id), "bounds": b, "artboard": artboards::artboard_of(session, id)})
        })
        .collect();
    let all = union_bounds(session, &tree, &ids, mode);
    Ok(json!({"ok": true, "layers": items, "bounds": all.map(IRect::json)}))
}

fn link_mask(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let id = match super::args::opt_id(p, "id")? {
        Some(_) => required_id(p, "id")?,
        None => layer_ids(session, p)?[0],
    };
    let layer = session.doc.find_layer_index(id).map(|i| &session.doc.layers[i]);
    let layer = layer.ok_or_else(|| format!("The document has no layer with the id {id}"))?;
    let which = choice(p, "mask", MASKS, 2)?;
    let has = [layer.has_mask && which != 1, session.vector_masks.contains_key(&id) && which != 0];
    if has == [false, false] {
        return Err(format!("The layer {:?} has no such mask", layer_name(layer)));
    }
    let now = mask_link::of(session, id);
    let linked = p.bool("linked", !if has[0] { now.layer } else { now.vector })?;
    let new = Links { layer: if has[0] { linked } else { now.layer }, vector: if has[1] { linked } else { now.vector } };
    if new != now {
        session.push_history(if linked { "Link Mask" } else { "Unlink Mask" });
        mask_link::set(session, id, new);
    }
    Ok(json!({"ok": true, "id": id, "layerMaskLinked": new.layer, "vectorMaskLinked": new.vector}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::layout::testkit::*;

    fn offset(s: &StudioSession, id: u32) -> (i32, i32) {
        let l = &s.doc.layers[s.doc.find_layer_index(id).unwrap()];
        (l.offset_x, l.offset_y)
    }

    fn layer(s: &mut StudioSession, id: u32) -> &mut Layer {
        let i = s.doc.find_layer_index(id).unwrap();
        &mut s.doc.layers[i]
    }

    #[test]
    fn a_group_moves_with_its_children_and_linked_masks() {
        let mut s = session(100, 80);
        let g = add_group(&mut s, "g", 0);
        let inner = add_group(&mut s, "inner", g);
        let a = add_box(&mut s, "a", IRect::new(10, 10, 20, 20), g);
        let b = add_box(&mut s, "b", IRect::new(40, 30, 10, 10), inner);
        let other = add_box(&mut s, "other", IRect::new(0, 0, 5, 5), 0);
        for (id, r) in [(g, IRect::new(10, 10, 15, 15)), (b, IRect::new(40, 30, 5, 5))] {
            let l = layer(&mut s, id);
            l.has_mask = true;
            l.mask = rect_mask(100, 80, r);
        }
        s.vector_masks.insert(a, rect_mask(100, 80, IRect::new(12, 12, 10, 10)));
        // Naming a child of the group as well must not move it two times.
        let r = run_ok(&mut s, "layer.move", json!({"ids": [b, g], "dx": 7, "dy": -5}));
        assert_eq!((r["moved"].as_u64(), r["ids"].clone()), (Some(1), json!([g])));
        assert_eq!((offset(&s, a), offset(&s, b), offset(&s, other)), ((17, 5), (47, 25), (0, 0)));
        assert_eq!(layer(&mut s, g).mask.data, rect_mask(100, 80, IRect::new(17, 5, 15, 15)).data);
        assert_eq!(layer(&mut s, b).mask.data, rect_mask(100, 80, IRect::new(47, 25, 5, 5)).data);
        assert_eq!(s.vector_masks[&a].data, rect_mask(100, 80, IRect::new(19, 7, 10, 10)).data);
        assert_eq!(s.past.len(), 1);
        undo(&mut s);
        assert_eq!((offset(&s, a), offset(&s, b)), ((10, 10), (40, 30)));
    }

    #[test]
    fn linked_layers_move_together() {
        let mut s = session(100, 80);
        let a = add_box(&mut s, "a", IRect::new(10, 10, 20, 20), 0);
        let g = add_group(&mut s, "g", 0);
        let b = add_box(&mut s, "b", IRect::new(40, 30, 10, 10), g);
        let other = add_box(&mut s, "other", IRect::new(0, 0, 5, 5), 0);
        run_ok(&mut s, "layer.linkLayers", json!({"layers": [a, b]}));
        let r = run_ok(&mut s, "layer.move", json!({"id": b, "dx": 5, "dy": 1}));
        assert_eq!(r["ids"], json!([a, b]));
        assert_eq!((offset(&s, a), offset(&s, b), offset(&s, other)), ((15, 11), (45, 31), (0, 0)));
        run_ok(&mut s, "layer.nudge", json!({"id": a, "direction": "down", "distance": 2}));
        assert_eq!((offset(&s, a), offset(&s, b)), ((15, 13), (45, 33)));
        // The position is the one of the named layer, and the other layer keeps its distance.
        run_ok(&mut s, "layer.setPosition", json!({"id": b, "x": 0, "y": 20}));
        assert_eq!((offset(&s, a), offset(&s, b)), ((-30, 0), (0, 20)));
    }

    #[test]
    fn an_unlinked_mask_stays_in_place() {
        let mut s = session(100, 80);
        let a = add_box(&mut s, "a", IRect::new(10, 10, 20, 20), 0);
        assert!(run_err(&mut s, "layer.linkMask", json!({})).contains("no such mask"));
        let mask = rect_mask(100, 80, IRect::new(10, 10, 9, 9));
        layer(&mut s, a).has_mask = true;
        layer(&mut s, a).mask = mask.clone();
        s.vector_masks.insert(a, mask.clone());
        let r = run_ok(&mut s, "layer.linkMask", json!({"mask": "layer"}));
        assert_eq!((r["layerMaskLinked"].as_bool(), r["vectorMaskLinked"].as_bool()), (Some(false), Some(true)));
        run_ok(&mut s, "layer.move", json!({"dx": 3}));
        assert_eq!(layer(&mut s, a).mask.data, mask.data);
        assert_eq!(s.vector_masks[&a].data, rect_mask(100, 80, IRect::new(13, 10, 9, 9)).data);
        undo(&mut s);
        undo(&mut s);
        assert!(s.v5.layout.content.unlinked_masks.is_empty(), "undo links the mask again");
        let r = run_ok(&mut s, "layer.linkMask", json!({"linked": false}));
        assert_eq!((r["layerMaskLinked"].as_bool(), r["vectorMaskLinked"].as_bool()), (Some(false), Some(false)));
    }

    #[test]
    fn locked_layers_stop_the_move() {
        let mut s = session(100, 80);
        let g = add_group(&mut s, "Gruppe ä", 0);
        let a = add_box(&mut s, "a", IRect::new(10, 10, 20, 20), g);
        let b = add_box(&mut s, "b", IRect::new(10, 10, 20, 20), g);
        layer(&mut s, b).flags.locked_position = true;
        assert!(run_err(&mut s, "layer.move", json!({"id": g, "dx": 1})).contains("\"b\""));
        run_ok(&mut s, "layer.move", json!({"id": a, "dx": 1}));
        layer(&mut s, b).flags.locked_position = false;
        layer(&mut s, g).flags.locked_all = true;
        assert!(run_err(&mut s, "layer.move", json!({"id": a, "dx": 1})).contains("Gruppe ä"));
        // A move by nothing changes nothing, so a lock is no problem.
        assert_eq!(run_ok(&mut s, "layer.move", json!({"id": a}))["moved"], 0);
        assert_eq!(s.past.len(), 1);
    }

    #[test]
    fn nudges_and_positions_have_known_results() {
        let mut s = session(200, 100);
        s.doc.ppi = 100;
        let a = add_box(&mut s, "a", IRect::new(10, 10, 21, 20), 0);
        let b = add_box(&mut s, "b", IRect::new(61, 40, 30, 30), 0);
        run_ok(&mut s, "layer.nudge", json!({"direction": "Right"}));
        assert_eq!(offset(&s, b), (62, 40));
        run_ok(&mut s, "layer.nudge", json!({"direction": "up", "large": true}));
        assert_eq!(offset(&s, b), (62, 30));
        run_ok(&mut s, "layer.nudge", json!({"direction": "left", "distance": 4}));
        assert_eq!((offset(&s, b), s.past.len()), ((58, 30), 3));
        // The box around both layers is (10, 10) to (88, 60).
        let r = run_ok(&mut s, "layer.setPosition", json!({"ids": [a, b], "x": 0, "y": "0.5 in"}));
        assert_eq!((offset(&s, a), offset(&s, b)), ((0, 50), (48, 70)));
        assert_eq!(r["bounds"], json!({"x": 0, "y": 50, "width": 78, "height": 50}));
        run_ok(&mut s, "layer.setPosition", json!({"id": b, "x": "50%", "y": "50%", "anchor": "center"}));
        assert_eq!(offset(&s, b), (85, 35));
        run_ok(&mut s, "layer.setPosition", json!({"id": b, "x": 200, "anchor": "bottomRight"}));
        assert_eq!(offset(&s, b), (170, 35));
        assert!(run_err(&mut s, "layer.setPosition", json!({"id": b})).contains("Missing `x` or `y`"));
        assert!(run_err(&mut s, "layer.setPosition", json!({"id": 1, "x": 5})).contains("no visible pixels"));
        assert!(run_err(&mut s, "layer.setPosition", json!({"id": b, "x": 5, "relativeTo": "artboard"})).contains("artboard"));
        assert!(run_err(&mut s, "layer.move", json!({"id": b, "dx": 0.5})).contains("whole number"));
        assert!(run_err(&mut s, "layer.move", json!({"id": 99, "dx": 1})).contains("99"));
    }

    #[test]
    fn a_layer_cannot_go_too_far_away() {
        let mut s = session(10, 10);
        let a = add_box(&mut s, "a", IRect::new(0, 0, 2, 2), 0);
        run_ok(&mut s, "layer.move", json!({"id": a, "dx": MAX_POS, "dy": -MAX_POS}));
        assert!(run_err(&mut s, "layer.move", json!({"id": a, "dx": 1})).contains("away from the canvas"));
        assert_eq!(s.composite_output().opaque_bounds().w, 0);
        run_ok(&mut s, "layer.move", json!({"id": a, "dx": -MAX_POS, "dy": MAX_POS}));
        assert_eq!(offset(&s, a), (0, 0));
    }

    #[test]
    fn the_bounds_command_shows_pixels_and_shapes() {
        let mut s = session(200, 100);
        let a = add_box(&mut s, "a", IRect::new(10, 10, 21, 20), 0);
        layer(&mut s, a).has_mask = true;
        layer(&mut s, a).mask = rect_mask(200, 100, IRect::new(0, 0, 20, 100));
        let r = run_ok(&mut s, "layer.bounds", json!({"ids": [a, 1]}));
        assert_eq!(r["layers"][0]["bounds"], json!({"x": 10, "y": 10, "width": 10, "height": 20, "centerX": 15.0, "centerY": 20.0}));
        assert!(r["layers"][1]["bounds"].is_null());
        let r = run_ok(&mut s, "layer.bounds", json!({"ids": "2", "bounds": "shape"}));
        assert_eq!(r["bounds"]["width"], 21);
    }
}
