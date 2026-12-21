//! Scripts for one document: size, mode, names, masks, effects, layer files and tiles.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use super::expr::{Expr, Pattern, Val};
use super::model::{COLORS, check_name};
use super::output::{Conflict, FitMode, Folder, Named, Size, Target, crop, encode, flat_session, folder_param, resize_document};
use super::player::{transaction, without_change};
use super::scope::{KINDS, SessionScope, depth_of, has_effects, is_background, kind_name, layer_values, mode_of};
use super::text_param;
use crate::rt_core::color::{BitDepth, BlendMode};
use crate::rt_core::doc::LayerKind;
use crate::session::StudioSession;
use crate::studio5::params::Params;

pub const MODES: &[&str] = &["RGB", "Gray", "CMYK", "Lab", "Indexed", "Bitmap"];
const MODE_IDS: &[&str] = &["image.mode.rgb", "image.mode.grayscale", "image.mode.cmyk", "image.mode.lab", "image.mode.indexed", "image.mode.bitmap"];
pub const LAYER_SCOPES: &[&str] = &["all", "visible", "selected", "active"];

pub fn dispatch(s: &mut StudioSession, id: &str, p: &Params) -> Option<Result<Value, String>> {
    Some(match id {
        "file.scripts.fitImage" => fit_image(s, p),
        "file.scripts.conditionalModeChange" => mode_change(s, p),
        "file.scripts.renameLayers" => rename_layers(s, p),
        "file.scripts.selectLayers" => select_layers(s, p),
        "file.scripts.deleteAllEmptyLayers" => delete_empty(s, p),
        "file.scripts.flattenAllMasks" => flatten_masks(s),
        "file.scripts.flattenAllLayerEffects" => flatten_effects(s, p),
        "file.scripts.exportLayers" => export_layers(s, p),
        "file.scripts.splitTiles" => split_tiles(s, p),
        "file.automate.exportCopy" => export_copy(s, p),
        _ => return None,
    })
}

fn fit_image(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let mut size = Size::read(p, "width", "height")?;
    if size.is_open() {
        size.width = Some(1920);
        size.height = Some(1920);
    }
    if size.mode != FitMode::Fit && (size.width.is_none() || size.height.is_none()) {
        return Err("The modes fill and stretch need `width` and `height`".into());
    }
    let old = (s.doc.w, s.doc.h);
    let to = size.apply(old.0, old.1);
    let changed = (to.w, to.h) != old || to.crop.is_some();
    if changed {
        transaction(s, "Fit Image", |s| resize_document(s, &to))?;
    }
    Ok(json!({"ok": true, "changed": changed, "width": s.doc.w, "height": s.doc.h, "oldWidth": old.0, "oldHeight": old.1}))
}

fn mode_index(name: &str) -> Result<usize, String> {
    MODES.iter().position(|m| m.eq_ignore_ascii_case(name)).ok_or_else(|| format!("`{name}` is not a color mode. Use one of {}", MODES.join(", ")))
}

fn mode_change(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let to = mode_index(p.str_or("to", "RGB")?)?;
    // `from` is one name, a list in text, or an array. Without it, each other mode changes.
    let from: Option<Vec<usize>> = match p.get("from") {
        None => None,
        Some(Value::Array(a)) => Some(a.iter().map(|v| mode_index(v.as_str().unwrap_or("?"))).collect::<Result<_, _>>()?),
        Some(Value::String(t)) if t.trim().is_empty() => None,
        Some(Value::String(t)) => Some(t.split([',', ';']).map(|m| mode_index(m.trim())).collect::<Result<_, _>>()?),
        Some(_) => return Err("`from` must be a mode name or a list of mode names".into()),
    };
    let depth = p.u32("depth", 0, 0..=32)?;
    if !matches!(depth, 0 | 8 | 16 | 32) {
        return Err("`depth` must be 0 (no change), 8, 16 or 32".into());
    }
    let flatten = p.bool("flatten", false)?;
    let now = mode_index(crate::color_modes::color_mode_label(mode_of(s))).unwrap_or(0);
    let old_depth = match depth_of(s) {
        BitDepth::U8 => 8,
        BitDepth::U16 | BitDepth::F16 => 16,
        BitDepth::F32 => 32,
    };
    let change_mode = now != to && from.as_ref().is_none_or(|f| f.contains(&now));
    let change_depth = depth != 0 && depth != old_depth;
    let change_layers =
        flatten && (s.doc.layers.len() > 1 || s.doc.layers.first().is_some_and(|l| l.kind != LayerKind::Raster || l.has_mask || has_effects(s, l)));
    if change_mode || change_depth || change_layers {
        transaction(s, "Conditional Mode Change", |s| {
            if change_layers {
                s.dispatch("layer.flattenImage", &json!({}))?;
            }
            // A gray or color document with 8 bits is the input that all modes accept.
            if change_mode {
                s.dispatch(MODE_IDS[to], &json!({}))?;
            }
            if change_depth {
                s.dispatch(&format!("image.mode.{depth}BitsPerChannel"), &json!({}))?;
            }
            Ok(())
        })?;
    }
    Ok(json!({
        "ok": true, "changed": change_mode || change_depth || change_layers, "modeChanged": change_mode, "depthChanged": change_depth,
        "flattened": change_layers, "from": MODES[now], "mode": if change_mode { MODES[to] } else { MODES[now] }, "layers": s.doc.layers.len(),
    }))
}

/// True when the layer and all its groups are visible.
fn is_shown(s: &StudioSession, index: usize) -> bool {
    let mut at = Some(index);
    for _ in 0..=s.doc.layers.len() {
        let Some(l) = at.and_then(|i| s.doc.layers.get(i)) else { return true };
        if !l.flags.visible {
            return false;
        }
        at = if l.parent_id == 0 { None } else { s.doc.find_layer_index(l.parent_id) };
    }
    true
}

/// The layers of a scope, from the bottom.
pub fn layers_of(s: &StudioSession, scope: &str) -> Result<Vec<usize>, String> {
    if s.doc.layers.is_empty() {
        return Err("The document has no layer".into());
    }
    let all = 0..s.doc.layers.len();
    Ok(match scope {
        "all" => all.collect(),
        "visible" => all.filter(|i| is_shown(s, *i)).collect(),
        "active" => vec![s.active_layer_idx()],
        "selected" => {
            let chosen = &s.v5.automate.selected_layers;
            let list: Vec<usize> = all.filter(|i| chosen.contains(&s.doc.layers[*i].id)).collect();
            if list.is_empty() { vec![s.active_layer_idx()] } else { list }
        }
        _ => return Err(format!("`scope` must be one of {}", LAYER_SCOPES.join(", "))),
    })
}

fn rename_layers(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let pattern = Pattern::parse(p.str_or("pattern", "{name}")?)?;
    let start = p.i32("start", 1, -1_000_000..=1_000_000)?;
    let step = p.i32("step", 1, -1000..=1000)?;
    let (find, replace) = (p.str_or("find", "")?, p.str_or("replace", "")?);
    let from_top = match p.str_or("order", "bottom")? {
        "bottom" => false,
        "top" => true,
        _ => return Err("`order` must be bottom or top".into()),
    };
    let mut list = layers_of(s, p.str_or("scope", "all")?)?;
    if from_top {
        list.reverse();
    }
    let mut names = Vec::new();
    for (n, i) in list.iter().enumerate() {
        let number = start as f64 + n as f64 * step as f64;
        let mut scope = SessionScope::new(s).with("index", Val::num(number)).with("count", Val::num(list.len() as f64));
        for (k, v) in layer_values(s, *i).0 {
            scope.extra.set(k, v);
        }
        let mut name = pattern.text(&scope)?;
        if !find.is_empty() {
            name = name.replace(find, replace);
        }
        names.push((*i, check_name(&name).map_err(|e| format!("The new name of layer {} is not valid: {e}", i + 1))?));
    }
    let changed: Vec<_> = names.into_iter().filter(|(i, n)| s.doc.layers[*i].name != n.as_bytes()).collect();
    if !changed.is_empty() {
        s.push_history("Rename Layers");
        for (i, n) in &changed {
            s.doc.layers[*i].name = n.as_bytes().to_vec();
        }
        s.dirty = true;
    }
    let all: Vec<Value> = list.iter().map(|i| json!({"id": s.doc.layers[*i].id, "name": String::from_utf8_lossy(&s.doc.layers[*i].name)})).collect();
    Ok(json!({"ok": true, "renamed": changed.len(), "layers": all}))
}

/// `*` is any text and `?` is one character. A text without these signs can be at any place.
pub fn matches_name(filter: &str, name: &str) -> bool {
    let (f, n) = (filter.to_lowercase(), name.to_lowercase());
    if !f.contains(['*', '?']) {
        return n.contains(&f);
    }
    let (f, n): (Vec<char>, Vec<char>) = (f.chars().collect(), n.chars().collect());
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < n.len() {
        if i < f.len() && f[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < f.len() && (f[i] == '?' || f[i] == n[j]) {
            i += 1;
            j += 1;
        } else if let Some((si, sj)) = star {
            star = Some((si, sj + 1));
            i = si + 1;
            j = sj + 1;
        } else {
            return false;
        }
    }
    f[i..].iter().all(|c| *c == '*')
}

fn select_layers(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let name = text_param(p, "name")?;
    let choice = |key: &str| Ok::<_, String>(text_param(p, key)?.filter(|v| *v != "any"));
    let kind = choice("kind")?;
    if let Some(k) = kind.filter(|k| !KINDS.contains(k)) {
        return Err(format!("`kind` must be any or one of {}, not {k}", KINDS.join(", ")));
    }
    let blend = match choice("blend")? {
        Some(b) => Some(crate::studio5::blend::from_name(b).ok_or_else(|| format!("`{b}` is not a blend mode"))?),
        None => None,
    };
    let color = match choice("color")? {
        Some(c) => Some(COLORS.iter().position(|n| *n == c).ok_or_else(|| format!("`color` must be any or one of {}", COLORS.join(", ")))? as u8),
        None => None,
    };
    let switch = |key: &str| {
        Ok::<_, String>(match p.get(key) {
            None => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(Value::String(t)) => match t.as_str() {
                "" | "any" => None,
                "yes" | "true" => Some(true),
                "no" | "false" => Some(false),
                _ => return Err(format!("`{key}` must be any, yes or no")),
            },
            Some(_) => return Err(format!("`{key}` must be any, yes or no")),
        })
    };
    let (effects, locked, visible, mask, clipped) = (switch("effects")?, switch("locked")?, switch("visible")?, switch("mask")?, switch("clipped")?);
    let condition = text_param(p, "condition")?.map(Expr::parse).transpose()?;
    let mut hits = Vec::new();
    for (i, l) in s.doc.layers.iter().enumerate() {
        let f = &l.flags;
        let simple = name.is_none_or(|n| matches_name(n, &String::from_utf8_lossy(&l.name)))
            && kind.is_none_or(|k| k == kind_name(l.kind))
            && blend.is_none_or(|b| b == l.blend)
            && color.is_none_or(|c| c == f.color_label)
            && effects.is_none_or(|v| v == has_effects(s, l))
            && locked.is_none_or(|v| v == (f.locked_all || f.locked_pixels || f.locked_position))
            && visible.is_none_or(|v| v == f.visible)
            && mask.is_none_or(|v| v == (l.has_mask || s.vector_masks.contains_key(&l.id)))
            && clipped.is_none_or(|v| v == f.clipped);
        if !simple {
            continue;
        }
        if let Some(c) = &condition {
            let mut scope = SessionScope::new(s);
            scope.extra = layer_values(s, i);
            if !c.test(&scope)? {
                continue;
            }
        }
        hits.push(l.id);
    }
    let old = s.v5.automate.selected_layers.clone();
    let has = |id: &u32| hits.contains(id);
    let new: Vec<u32> = s
        .doc
        .layers
        .iter()
        .map(|l| l.id)
        .filter(|id| match p.str_or("action", "replace") {
            Ok("add") => has(id) || old.contains(id),
            Ok("subtract") => old.contains(id) && !has(id),
            Ok("intersect") => old.contains(id) && has(id),
            _ => has(id),
        })
        .collect();
    if !matches!(p.str_or("action", "replace")?, "replace" | "add" | "subtract" | "intersect") {
        return Err("`action` must be replace, add, subtract or intersect".into());
    }
    if let Some(top) = new.last().and_then(|id| s.doc.find_layer_index(*id)) {
        s.doc.active_layer = top;
    }
    let names: Vec<Value> = new
        .iter()
        .filter_map(|id| s.doc.find_layer_index(*id))
        .map(|i| json!({"id": s.doc.layers[i].id, "name": String::from_utf8_lossy(&s.doc.layers[i].name)}))
        .collect();
    s.v5.automate.selected_layers = Arc::new(new);
    Ok(json!({"ok": true, "found": hits.len(), "selected": names.len(), "layers": names, "active": s.active_layer_idx()}))
}

fn delete_empty(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let groups = p.bool("groups", true)?;
    let mut gone: Vec<u32> = Vec::new();
    let mut skipped = 0;
    let first_stays = s.doc.layers.first().is_some_and(|l| is_background(&s.doc, l));
    for (i, l) in s.doc.layers.iter().enumerate() {
        let empty = l.kind == LayerKind::Raster && (!l.has_pixels || l.pixels.opaque_bounds().is_empty()) && !(i == 0 && first_stays);
        if empty && l.flags.locked_all {
            skipped += 1;
        } else if empty {
            gone.push(l.id);
        }
    }
    // A group becomes empty when all its members go away, also the groups inside it.
    while groups {
        let next = s.doc.layers.iter().find(|g| {
            g.kind == LayerKind::Group
                && !g.flags.locked_all
                && !gone.contains(&g.id)
                && !s.doc.layers.iter().any(|l| l.parent_id == g.id && !gone.contains(&l.id))
        });
        match next {
            Some(g) => gone.push(g.id),
            None => break,
        }
    }
    if !gone.is_empty() && gone.len() == s.doc.layers.len() {
        gone.remove(0);
    }
    let names: Vec<String> = s.doc.layers.iter().filter(|l| gone.contains(&l.id)).map(|l| String::from_utf8_lossy(&l.name).into_owned()).collect();
    if !gone.is_empty() {
        let active = s.doc.layers.get(s.active_layer_idx()).map(|l| l.id);
        s.push_history("Delete Empty Layers");
        s.doc.layers.retain(|l| !gone.contains(&l.id));
        s.doc.active_layer = active.and_then(|id| s.doc.find_layer_index(id)).unwrap_or(s.doc.active_layer.min(s.doc.layers.len().saturating_sub(1)));
        s.dirty = true;
    }
    Ok(json!({"ok": true, "removed": gone.len(), "names": names, "locked": skipped}))
}

fn flatten_masks(s: &mut StudioSession) -> Result<Value, String> {
    let mut skipped = Vec::new();
    let list: Vec<usize> = s
        .doc
        .layers
        .iter()
        .enumerate()
        .filter(|(_, l)| l.has_mask)
        .filter_map(|(i, l)| {
            let ok = l.kind == LayerKind::Raster && l.has_pixels && !l.flags.locked_all && !l.flags.locked_pixels;
            if !ok {
                let why = if l.kind == LayerKind::Raster {
                    "the layer is locked"
                } else {
                    "only a pixel layer can hold its mask. Rasterize this layer first"
                };
                skipped.push(json!({"name": String::from_utf8_lossy(&l.name), "reason": why}));
            }
            ok.then_some(i)
        })
        .collect();
    if !list.is_empty() {
        s.push_history("Flatten All Masks");
        for i in &list {
            let l = &mut s.doc.layers[*i];
            // A mask that is off has no effect on the image, so it only goes away.
            if l.flags.mask_enabled && l.mask.w > 0 && l.mask.h > 0 {
                let (mw, mh) = (l.mask.w as i32, l.mask.h as i32);
                let stride = l.pixels.w.max(1) as usize * 4;
                for (y, row) in l.pixels.data.chunks_exact_mut(stride).enumerate() {
                    let my = (y as i32).saturating_add(l.offset_y).clamp(0, mh - 1) as usize * mw as usize;
                    for (x, px) in row.chunks_exact_mut(4).enumerate() {
                        let m = l.mask.data[my + (x as i32).saturating_add(l.offset_x).clamp(0, mw - 1) as usize] as u32;
                        px[3] = ((px[3] as u32 * m + 127) / 255) as u8;
                    }
                }
            }
            l.has_mask = false;
        }
        s.dirty = true;
    }
    Ok(json!({"ok": true, "flattened": list.len(), "skipped": skipped}))
}

/// Draws one layer alone, or a group with its members, on a transparent canvas.
fn render_alone(s: &mut StudioSession, id: u32, neutral: bool) -> Result<crate::rt_core::raster::Surface, String> {
    without_change(s, |s| {
        let mut keep = vec![id];
        // Members come before or after their group, so the list grows until nothing changes.
        loop {
            let more: Vec<u32> =
                s.doc.layers.iter().filter(|l| l.parent_id != 0 && keep.contains(&l.parent_id) && !keep.contains(&l.id)).map(|l| l.id).collect();
            if more.is_empty() {
                break;
            }
            keep.extend(more);
        }
        s.doc.layers.retain(|l| keep.contains(&l.id));
        s.doc.active_layer = 0;
        let l = s.doc.layers.iter_mut().find(|l| l.id == id).ok_or("The layer does not exist")?;
        l.parent_id = 0;
        l.flags.visible = true;
        l.flags.clipped = false;
        l.blend = BlendMode::Normal;
        if neutral {
            l.opacity = 255;
        }
        Ok(s.composite_output())
    })
}

fn flatten_effects(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let rasterize = p.bool("rasterize", true)?;
    let mut skipped = Vec::new();
    let mut list = Vec::new();
    for l in s.doc.layers.iter().filter(|l| has_effects(s, l)) {
        let live = !matches!(l.kind, LayerKind::Raster | LayerKind::Text | LayerKind::Shape | LayerKind::SmartObject);
        let why = if live {
            Some("this kind of layer has no pixels")
        } else if l.flags.locked_all || l.flags.locked_pixels {
            Some("the layer is locked")
        } else if l.kind != LayerKind::Raster && !rasterize {
            Some("the option `rasterize` is off")
        } else {
            None
        };
        match why {
            Some(w) => skipped.push(json!({"name": String::from_utf8_lossy(&l.name), "reason": w})),
            None => list.push(l.id),
        }
    }
    if !list.is_empty() {
        let mut done = Vec::new();
        for id in &list {
            done.push((*id, render_alone(s, *id, true)?));
        }
        transaction(s, "Flatten All Layer Effects", |s| {
            s.push_history("Flatten All Layer Effects");
            for (id, px) in done {
                let Some(i) = s.doc.find_layer_index(id) else { continue };
                let l = &mut s.doc.layers[i];
                l.pixels = px;
                l.has_pixels = true;
                (l.offset_x, l.offset_y) = (0, 0);
                l.kind = LayerKind::Raster;
                l.fill_opacity = 255;
                l.has_mask = false;
                l.effects = crate::rt_core::doc::LayerEffects::none();
                s.type_specs.remove(&id);
                s.ext_styles.remove(&id);
                s.vector_masks.remove(&id);
                s.smart_objects.remove(&id);
                s.v5.compositor.styles.remove(&id);
            }
            s.dirty = true;
            Ok(())
        })?;
    }
    Ok(json!({"ok": true, "flattened": list.len(), "skipped": skipped}))
}

/// Writes an encoded file or reports that it exists.
fn write_named(s: &StudioSession, named: Named, bytes: &[u8]) -> Result<(PathBuf, bool), String> {
    match named {
        Named::Write(path) => Ok((s.io.write(&path, bytes)?, true)),
        Named::Skip(path) => Ok((path, false)),
    }
}

fn export_copy(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let target = Target::read(p, "jpg")?;
    let pattern = Pattern::parse_name(text_param(p, "pattern")?.unwrap_or("{doc.name}"))?;
    let conflict = Conflict::read(p)?;
    let dir = match text_param(p, "dir")? {
        Some(d) => PathBuf::from(d),
        None => super::output::document_folder(s),
    };
    let mut folder = Folder::new(&s.io, &dir, conflict)?;
    let out = encode(s, &target)?;
    let scope = SessionScope::new(s)
        .with("width", Val::num(out.w))
        .with("height", Val::num(out.h))
        .with("format", Val::text(target.ext.clone()))
        .with("date", Val::text(p.str_or("date", "")?));
    let stem = pattern.file_name(&scope)?;
    let (path, written) = write_named(s, folder.name(&stem, &target.ext), &out.bytes)?;
    Ok(
        json!({"ok": true, "path": path.display().to_string(), "written": written, "width": out.w, "height": out.h, "bytes": out.bytes.len(), "format": target.ext}),
    )
}

fn export_layers(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let target = Target::read(p, "png")?;
    if super::output::is_layered(&target.ext) && target.ext != "psd" {
        return Err("Use a flat format or psd for the layers".into());
    }
    let pattern = Pattern::parse_name(text_param(p, "pattern")?.unwrap_or("{prefix}{index:04}_{name}"))?;
    let trim = p.bool("trim", false)?;
    let merged = match p.str_or("groups", "separate")? {
        "separate" => false,
        "merged" => true,
        _ => return Err("`groups` must be separate or merged".into()),
    };
    let prefix = text_param(p, "prefix")?.map_or_else(|| format!("{}_", super::scope::stem(&s.title)), String::from);
    let dir = folder_param(s, p, "dir", "layers")?;
    let mut folder = Folder::new(&s.io, &dir, Conflict::read(p)?)?;
    let scope_name = p.str_or("scope", "all")?;
    let mut skipped = Vec::new();
    let mut list: Vec<usize> = Vec::new();
    for i in layers_of(s, scope_name)? {
        let l = &s.doc.layers[i];
        let name = || String::from_utf8_lossy(&l.name).into_owned();
        let inside = l.parent_id != 0 && s.doc.find_layer_index(l.parent_id).is_some();
        match l.kind {
            LayerKind::Group if !merged => {}
            LayerKind::Adjustment => skipped.push(json!({"name": name(), "reason": "an adjustment layer has no pixels"})),
            _ if merged && inside => {}
            _ => list.push(i),
        }
    }
    let ids: Vec<(usize, u32)> = list.iter().rev().map(|i| (*i, s.doc.layers[*i].id)).collect();
    let mut files = Vec::new();
    for (n, (i, id)) in ids.iter().enumerate() {
        let mut px = render_alone(s, *id, false)?;
        let (mut x, mut y) = (0, 0);
        if trim {
            let b = px.opaque_bounds();
            if b.is_empty() {
                skipped.push(json!({"name": s.layer_name(*i), "reason": "the layer is empty"}));
                continue;
            }
            (x, y) = (b.x, b.y);
            px = crop(&px, b.x, b.y, b.w, b.h);
        }
        let out = encode(&mut flat_session(s, px), &target)?;
        let mut scope = SessionScope::new(s)
            .with("index", Val::num((n + 1) as f64))
            .with("count", Val::num(ids.len() as f64))
            .with("prefix", Val::text(prefix.clone()));
        for (k, v) in layer_values(s, *i).0 {
            scope.extra.set(k, v);
        }
        scope.extra.set("width", Val::num(out.w));
        scope.extra.set("height", Val::num(out.h));
        let stem = pattern.file_name(&scope)?;
        let (path, written) = write_named(s, folder.name(&stem, &target.ext), &out.bytes)?;
        files.push(json!({"path": path.display().to_string(), "layer": s.layer_name(*i), "id": id, "x": x, "y": y, "width": out.w, "height": out.h, "bytes": out.bytes.len(), "written": written}));
    }
    if files.is_empty() {
        return Err("No layer with pixels is in this scope".into());
    }
    Ok(json!({"ok": true, "count": files.len(), "dir": dir.display().to_string(), "files": files, "skipped": skipped}))
}

fn split_tiles(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let target = Target::read(p, "png")?;
    let pattern = Pattern::parse_name(text_param(p, "pattern")?.unwrap_or("{doc.name}_r{row:02}_c{column:02}"))?;
    let (w, h) = (s.doc.w, s.doc.h);
    let overlap = p.u32("overlap", 0, 0..=4096)?;
    let (tw, th) = (p.u32("tileWidth", 0, 0..=16384)?, p.u32("tileHeight", 0, 0..=16384)?);
    // The edges of the tiles: from a size in pixels, or from a number of parts.
    let edges = |side: u32, tile: u32, parts: u32, key: &str| -> Result<Vec<(u32, u32)>, String> {
        let list: Vec<(u32, u32)> = if tile > 0 {
            (0..side.div_ceil(tile)).map(|i| (i * tile, ((i + 1) as u64 * tile as u64).min(side as u64) as u32)).collect()
        } else {
            if parts > side {
                return Err(format!("`{key}` is larger than the number of pixels"));
            }
            (0..parts).map(|i| ((i as u64 * side as u64 / parts as u64) as u32, ((i + 1) as u64 * side as u64 / parts as u64) as u32)).collect()
        };
        Ok(list.into_iter().map(|(a, b)| (a.saturating_sub(overlap), b.saturating_add(overlap).min(side))).collect())
    };
    let columns = edges(w, tw, p.u32("columns", 2, 1..=1000)?, "columns")?;
    let rows = edges(h, th, p.u32("rows", 2, 1..=1000)?, "rows")?;
    if columns.len() * rows.len() > 10_000 {
        return Err(format!("This makes {} files. The limit is 10000.", columns.len() * rows.len()));
    }
    let dir = folder_param(s, p, "dir", "tiles")?;
    let mut folder = Folder::new(&s.io, &dir, Conflict::read(p)?)?;
    let flat = s.composite_output();
    let mut files = Vec::new();
    for (r, (y0, y1)) in rows.iter().enumerate() {
        for (c, (x0, x1)) in columns.iter().enumerate() {
            let out = encode(&mut flat_session(s, crop(&flat, *x0, *y0, x1 - x0, y1 - y0)), &target)?;
            let scope = SessionScope::new(s)
                .with("row", Val::num((r + 1) as f64))
                .with("column", Val::num((c + 1) as f64))
                .with("index", Val::num((r * columns.len() + c + 1) as f64))
                .with("count", Val::num((rows.len() * columns.len()) as f64))
                .with("width", Val::num(out.w))
                .with("height", Val::num(out.h));
            let (path, written) = write_named(s, folder.name(&pattern.file_name(&scope)?, &target.ext), &out.bytes)?;
            files.push(json!({"path": path.display().to_string(), "x": x0, "y": y0, "width": out.w, "height": out.h, "written": written}));
        }
    }
    Ok(json!({"ok": true, "count": files.len(), "columns": columns.len(), "rows": rows.len(), "dir": dir.display().to_string(), "files": files}))
}
