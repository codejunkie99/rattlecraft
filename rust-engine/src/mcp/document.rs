//! The state of the document as JSON.

use rayon::prelude::*;
use serde_json::{Value, json};

use crate::color_modes::{bit_depth_label, color_mode_label};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::raster::Mask8;
use crate::session::StudioSession;

/// The number of history entries in [`info`].
const HISTORY_ENTRIES: usize = 20;

/// The maximum depth of the JSON tree from [`layer_tree`]. JSON readers have a limit for
/// nested values, often 128. Deeper layers are in one flat list at this depth.
const MAX_TREE_DEPTH: usize = 40;

/// The document with a flat layer list. The histogram needs the flattened image, so it is
/// optional.
pub fn info(session: &StudioSession, histogram: bool) -> Value {
    let doc = &session.doc;
    let active = doc.layers.get(session.active_layer_idx());
    let skip = session.history_labels.len().saturating_sub(HISTORY_ENTRIES);
    let mut out = json!({
        "title": session.title,
        "path": session.path.as_ref().map(|p| p.display().to_string()),
        "dirty": session.dirty,
        "width": doc.w,
        "height": doc.h,
        "ppi": doc.ppi,
        "color_mode": color_mode_label(session.color_mode),
        "bit_depth": bit_depth_label(session.bit_depth),
        "active_layer": session.active_layer_idx(),
        "active_layer_id": active.map(|l| l.id),
        "has_selection": doc.has_selection,
        "selection_bounds": doc.has_selection.then(|| mask_bounds(&doc.selection)).flatten(),
        "foreground": hex(session.foreground),
        "background": hex(session.background),
        "can_undo": session.can_undo(),
        "can_redo": session.can_redo(),
        "history": session.history_labels[skip..],
        "layers": layer_list(session),
    });
    if histogram {
        let h = crate::rt_core::algo::compute_histogram(&session.composite_output());
        out["histogram"] = json!({
            "mean_luma": h.mean_luma,
            "median_luma": h.median_luma,
            "min_luma": h.min_luma,
            "max_luma": h.max_luma,
            "total_pixels": h.total_pixels,
        });
    }
    out
}

/// The layers as a flat list. The first entry is the bottom layer.
pub fn layer_list(session: &StudioSession) -> Vec<Value> {
    let entry = |(index, layer): (usize, &Layer)| {
        json!({
            "index": index,
            "id": layer.id,
            "name": String::from_utf8_lossy(&layer.name),
            "kind": format!("{:?}", layer.kind),
            "blend": StudioSession::blend_mode_label(layer.blend),
            "opacity": layer.opacity,
            "visible": layer.flags.visible,
            "has_mask": layer.has_mask,
        })
    };
    session.doc.layers.iter().enumerate().map(entry).collect()
}

/// The layers as a tree, in the order of the layer panel: the top layer is first, and a group
/// contains its layers in `children`.
pub fn layer_tree(session: &StudioSession) -> Value {
    let layers = &session.doc.layers;
    let parents = valid_parents(layers);
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); layers.len()];
    let mut roots = Vec::new();
    for index in (0..layers.len()).rev() {
        match parents[index] {
            Some(parent) => children[parent].push(index),
            None => roots.push(index),
        }
    }
    let tree = Tree { session, children };
    json!({
        "width": session.doc.w,
        "height": session.doc.h,
        "active_layer_id": layers.get(session.active_layer_idx()).map(|l| l.id),
        "count": layers.len(),
        "layers": roots.iter().map(|i| tree.node(*i, true, 0)).collect::<Vec<_>>(),
    })
}

struct Tree<'a> {
    session: &'a StudioSession,
    /// The children of each layer, top layer first.
    children: Vec<Vec<usize>>,
}

impl Tree<'_> {
    /// `parent_shown` is false in a hidden group.
    fn node(&self, index: usize, parent_shown: bool, depth: usize) -> Value {
        let mut value = self.describe(index, parent_shown);
        let inner = &self.children[index];
        if inner.is_empty() && self.session.doc.layers[index].kind != LayerKind::Group {
            return value;
        }
        let shown = value["shown"] == true;
        let list: Vec<Value> = if depth + 1 < MAX_TREE_DEPTH {
            inner
                .iter()
                .map(|i| self.node(*i, shown, depth + 1))
                .collect()
        } else {
            let mut flat = Vec::new();
            let mut open: Vec<(usize, bool)> = inner.iter().rev().map(|i| (*i, shown)).collect();
            while let Some((i, parent_shown)) = open.pop() {
                let item = self.describe(i, parent_shown);
                let shown = item["shown"] == true;
                flat.push(item);
                open.extend(self.children[i].iter().rev().map(|c| (*c, shown)));
            }
            flat
        };
        value["children"] = Value::Array(list);
        value
    }

    fn describe(&self, index: usize, parent_shown: bool) -> Value {
        let layer = &self.session.doc.layers[index];
        let flags = &layer.flags;
        let locks = [
            (flags.locked_all, "all"),
            (flags.locked_pixels, "pixels"),
            (flags.locked_position, "position"),
            (flags.alpha_lock, "transparency"),
        ];
        let e = &layer.effects;
        let effects = [
            (e.drop_shadow_on, "dropShadow"),
            (e.outer_glow_on, "outerGlow"),
            (e.stroke_on, "stroke"),
            (e.color_overlay_on, "colorOverlay"),
        ];
        let names = |list: &[(bool, &'static str)]| -> Vec<&'static str> {
            list.iter()
                .filter(|(on, _)| *on)
                .map(|(_, name)| *name)
                .collect()
        };
        let mut value = json!({
            "index": index,
            "id": layer.id,
            "name": String::from_utf8_lossy(&layer.name),
            "kind": format!("{:?}", layer.kind),
            "blend": StudioSession::blend_mode_label(layer.blend),
            "opacity": layer.opacity,
            "fill_opacity": layer.fill_opacity,
            "visible": flags.visible,
            "shown": flags.visible && parent_shown,
            "active": index == self.session.active_layer_idx(),
            "clipped": flags.clipped,
            "locks": names(&locks),
            "effects": if e.effects_enabled { names(&effects) } else { Vec::new() },
            "has_mask": layer.has_mask,
        });
        if layer.has_mask {
            value["mask_enabled"] = json!(flags.mask_enabled);
        }
        if layer.has_pixels {
            value["offset"] = json!([layer.offset_x, layer.offset_y]);
            value["size"] = json!([layer.pixels.w, layer.pixels.h]);
        }
        if let Some(spec) = self.session.type_specs.get(&layer.id) {
            value["text"] = json!(spec.text);
        }
        value
    }
}

/// The index of the parent of each layer. A file can have a parent id that does not exist, or
/// parents that form a circle. Such a layer has no parent in the result.
fn valid_parents(layers: &[Layer]) -> Vec<Option<usize>> {
    let mut by_id = std::collections::HashMap::new();
    for (index, layer) in layers.iter().enumerate() {
        by_id.entry(layer.id).or_insert(index);
    }
    let mut parents: Vec<Option<usize>> = layers
        .iter()
        .map(|l| {
            if l.parent_id == 0 {
                None
            } else {
                by_id.get(&l.parent_id).copied()
            }
        })
        .collect();
    // 0 = not visited, 1 = on the current way to a root, 2 = the way to a root is safe.
    let mut state = vec![0u8; layers.len()];
    for start in 0..layers.len() {
        let mut way = Vec::new();
        let mut at = Some(start);
        while let Some(index) = at.filter(|i| state[*i] == 0) {
            state[index] = 1;
            way.push(index);
            at = parents[index];
        }
        if let Some(index) = at.filter(|i| state[*i] == 1) {
            parents[index] = None;
        }
        for index in way {
            state[index] = 2;
        }
    }
    parents
}

/// The smallest rectangle around the selected pixels, or `None` if no pixel is selected.
pub fn mask_bounds(mask: &Mask8) -> Option<Value> {
    let width = mask.w as usize;
    if width == 0 {
        return None;
    }
    let ranges: Vec<(usize, usize, usize)> = mask
        .data
        .par_chunks_exact(width)
        .enumerate()
        .filter_map(|(y, row)| {
            let first = row.iter().position(|v| *v > 0)?;
            let last = row.iter().rposition(|v| *v > 0)?;
            Some((y, first, last))
        })
        .collect();
    let left = ranges.iter().map(|r| r.1).min()?;
    let right = ranges.iter().map(|r| r.2).max()?;
    let (top, bottom) = (ranges.first()?.0, ranges.last()?.0);
    Some(json!({"x": left, "y": top, "width": right - left + 1, "height": bottom - top + 1}))
}

/// A color as `#rrggbb`, or `#rrggbbaa` if it is not opaque.
pub fn hex(c: Rgba8) -> String {
    let alpha = if c.a == 255 {
        String::new()
    } else {
        format!("{:02x}", c.a)
    };
    format!("#{:02x}{:02x}{:02x}{alpha}", c.r, c.g, c.b)
}

/// A number that changes when the document or its history changes. It covers the pixels, the
/// layer settings, the selection, the title, the path and the colors.
pub fn fingerprint(session: &StudioSession) -> u64 {
    let doc = &session.doc;
    let mut parts: Vec<u64> = doc
        .layers
        .par_iter()
        .map(|l| {
            let settings = format!(
                "{:?}",
                (
                    (
                        l.id,
                        l.parent_id,
                        &l.name,
                        l.kind,
                        l.blend,
                        l.opacity,
                        l.fill_opacity
                    ),
                    (
                        l.offset_x,
                        l.offset_y,
                        l.flags,
                        l.effects,
                        l.adjustment,
                        l.fill,
                        l.shape
                    ),
                    (
                        l.has_pixels,
                        l.pixels.w,
                        l.pixels.h,
                        l.has_mask,
                        l.mask.w,
                        l.mask.h
                    ),
                )
            );
            let seed = hash(0, settings.as_bytes());
            hash(hash(seed, &l.pixels.data), &l.mask.data)
        })
        .collect();
    let settings = format!(
        "{:?}",
        (
            (
                doc.w,
                doc.h,
                doc.ppi,
                session.active_layer_idx(),
                doc.has_selection,
                &doc.guides
            ),
            (
                &session.title,
                &session.path,
                session.dirty,
                &session.history_labels
            ),
            (
                session.can_undo(),
                session.can_redo(),
                session.foreground,
                session.background
            ),
            (session.color_mode, session.bit_depth),
        )
    );
    parts.push(hash(0, settings.as_bytes()));
    parts.push(hash(0, &doc.selection.data));
    parts.into_iter().fold(0, mix)
}

/// Each step is reversible, so two inputs of the same length that differ in one block of 8
/// bytes always give different numbers.
fn hash(seed: u64, bytes: &[u8]) -> u64 {
    let blocks = bytes.chunks_exact(8);
    let rest = blocks.remainder();
    let mut h = mix(seed, bytes.len() as u64);
    for block in blocks {
        h = mix(h, u64::from_le_bytes(block.try_into().unwrap_or_default()));
    }
    rest.iter().fold(h, |h, b| mix(h, u64::from(*b)))
}

fn mix(h: u64, v: u64) -> u64 {
    (h.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::raster::Surface;

    fn session(layers: usize) -> StudioSession {
        let mut s = StudioSession::new_blank("Größe.png", 8, 6, Rgba8::white());
        for i in 1..layers {
            let id = s.doc.next_layer_id;
            let name = format!("Layer {i}");
            let l = Layer::new_raster(id, name.as_bytes(), 8, 6, Rgba8::transparent());
            s.doc.add_layer(l);
        }
        s
    }

    fn names(list: &Value) -> Vec<&str> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|l| l["name"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn info_has_the_document_the_layers_and_the_histogram() {
        let mut s = session(2);
        s.foreground = Rgba8::new(1, 2, 3, 255);
        s.background = Rgba8::new(1, 2, 3, 128);
        let v = info(&s, true);
        assert_eq!(
            (&v["title"], &v["width"], &v["height"]),
            (&json!("Größe.png"), &json!(8), &json!(6))
        );
        assert_eq!(
            (&v["foreground"], &v["background"]),
            (&json!("#010203"), &json!("#01020380"))
        );
        assert_eq!(names(&v["layers"]), ["Background", "Layer 1"]);
        assert_eq!(v["histogram"]["total_pixels"], 48);
        assert_eq!(v["histogram"]["mean_luma"], 255);
        assert_eq!(v["selection_bounds"], Value::Null);
        assert!(info(&s, false).get("histogram").is_none());
    }

    #[test]
    fn the_history_list_has_a_limit() {
        let mut s = session(1);
        for i in 0..30 {
            s.push_history(format!("Step {i}"));
        }
        let v = info(&s, false);
        let history = v["history"].as_array().unwrap();
        assert_eq!(
            (history.len(), &history[19]),
            (HISTORY_ENTRIES, &json!("Step 29"))
        );
        assert_eq!(v["can_undo"], true);
    }

    #[test]
    fn selection_bounds_cover_the_selected_pixels() {
        let mut mask = Mask8::new(10, 5, 0);
        assert_eq!(mask_bounds(&mask), None);
        mask.set(3, 1, 1);
        mask.set(7, 4, 255);
        assert_eq!(
            mask_bounds(&mask),
            Some(json!({"x": 3, "y": 1, "width": 5, "height": 4}))
        );
    }

    #[test]
    fn the_tree_has_the_order_of_the_layer_panel() {
        let mut s = session(5);
        // Layer 4 is a group with the layers 1 and 3. Layer 3 is a group with layer 2.
        for (index, parent) in [(1, 4), (3, 4), (2, 3)] {
            s.doc.layers[index].parent_id = s.doc.layers[parent].id;
        }
        s.doc.layers[4].kind = LayerKind::Group;
        s.doc.layers[3].kind = LayerKind::Group;
        s.doc.layers[4].flags.visible = false;
        s.doc.layers[2].flags.locked_all = true;
        s.doc.layers[2].effects.stroke_on = true;
        s.doc.layers[2].offset_x = -3;
        let tree = layer_tree(&s);
        assert_eq!(tree["count"], 5);
        assert_eq!(names(&tree["layers"]), ["Layer 4", "Background"]);
        let group = &tree["layers"][0];
        assert_eq!(names(&group["children"]), ["Layer 3", "Layer 1"]);
        let inner = &group["children"][0]["children"][0];
        assert_eq!(inner["name"], "Layer 2");
        assert_eq!(
            (&inner["visible"], &inner["shown"]),
            (&json!(true), &json!(false))
        );
        assert_eq!(
            (&inner["locks"], &inner["effects"]),
            (&json!(["all"]), &json!(["stroke"]))
        );
        assert_eq!(
            (&inner["offset"], &inner["size"]),
            (&json!([-3, 0]), &json!([8, 6]))
        );
        assert!(tree["layers"][1].get("children").is_none());
    }

    fn count(list: &Value) -> usize {
        let items = list.as_array().unwrap();
        items
            .iter()
            .map(|l| 1 + l.get("children").map_or(0, count))
            .sum()
    }

    #[test]
    fn wrong_parents_do_not_remove_a_layer_from_the_tree() {
        let mut s = session(6);
        let id = |s: &StudioSession, i: usize| s.doc.layers[i].id;
        s.doc.layers[0].parent_id = id(&s, 0);
        s.doc.layers[1].parent_id = id(&s, 2);
        s.doc.layers[2].parent_id = id(&s, 3);
        s.doc.layers[3].parent_id = id(&s, 1);
        s.doc.layers[4].parent_id = 999;
        s.doc.layers[5].parent_id = id(&s, 1);
        assert_eq!(count(&layer_tree(&s)["layers"]), 6);
    }

    #[test]
    fn a_deep_tree_has_a_limited_json_depth() {
        let mut s = session(2000);
        for i in 0..1999 {
            s.doc.layers[i].parent_id = s.doc.layers[i + 1].id;
        }
        let tree = layer_tree(&s);
        assert_eq!(count(&tree["layers"]), 2000);
        let text = tree.to_string();
        assert!(
            serde_json::from_str::<Value>(&text).is_ok(),
            "the JSON is too deep for a reader"
        );
    }

    #[test]
    fn the_fingerprint_changes_with_the_document() {
        let mut s = session(2);
        let mut seen = vec![fingerprint(&s)];
        assert_eq!(fingerprint(&s), seen[0]);
        let changes: [fn(&mut StudioSession); 7] = [
            |s| s.doc.layers[1].pixels.data[5] ^= 1,
            |s| s.doc.layers[0].opacity = 254,
            |s| s.doc.active_layer = 0,
            |s| s.push_history("Step"),
            |s| s.title.push('x'),
            |s| s.foreground = Rgba8::new(9, 9, 9, 255),
            |s| s.doc.layers[1].pixels = Surface::blank(4, 12),
        ];
        for change in changes {
            change(&mut s);
            let next = fingerprint(&s);
            assert!(!seen.contains(&next), "change {}", seen.len());
            seen.push(next);
        }
    }
}
