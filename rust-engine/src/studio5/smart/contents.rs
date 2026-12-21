//! The content of smart objects: convert layers, edit, replace, link, place and take apart.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use super::geom::{Homography, Placement, PixelRect, Quad, affine_quad, check_quad, placement, quad_center, rect_quad};
use super::nested::{self, Context, draws_pixels, layer_name, layer_rect, with_children};
use super::render::{Plan, doc_rect};
use super::resample::{Detail, Placed, SourceImage};
use super::source::{Content, Link, LinkStatus, SmartSource, SourceData, encode};
use super::{EditLink, SmartObject, State, source, sync};
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;

/// Makes a source from pixels: a document with one layer.
pub fn pixels_as_source(state: &mut State, name: &str, pixels: Surface, ctx: &Context) -> Result<String, String> {
    let mut doc = StudioSession::new_blank(name, 1, 1, Rgba8::transparent());
    doc.io = ctx.io.clone();
    (doc.doc.w, doc.doc.h) = (pixels.w, pixels.h);
    doc.doc.layers.clear();
    let mut l = Layer::new_raster(1, name.as_bytes(), 1, 1, Rgba8::transparent());
    l.pixels = pixels;
    doc.doc.layers.push(l);
    doc.doc.next_layer_id = doc.doc.next_layer_id.max(2);
    doc.doc.active_layer = 0;
    let content = Content::from_document(doc, nested::file_name(name, "rcraft"), ctx)?;
    Ok(state.add_source(content))
}

/// The layers of a conversion without the children of other selected layers, in draw order.
fn roots(session: &StudioSession, layers: &[u32]) -> Result<Vec<u32>, String> {
    let wanted: HashSet<u32> = layers.iter().copied().collect();
    let mut inner = HashSet::new();
    for id in &wanted {
        let l = session.doc.layers.iter().find(|l| l.id == *id).ok_or_else(|| format!("The document has no layer {id}"))?;
        if l.flags.locked_all {
            return Err(format!("The layer \"{}\" is locked", layer_name(l)));
        }
        inner.extend(with_children(&session.doc, &HashSet::from([*id])).into_iter().filter(|c| c != id));
    }
    let out: Vec<u32> = session.doc.layers.iter().map(|l| l.id).filter(|id| wanted.contains(id) && !inner.contains(id)).collect();
    if out.is_empty() { Err("Select one or more layers".into()) } else { Ok(out) }
}

/// Converts layers into one smart object. The content is an embedded document with the layers.
/// Returns the id of the new layer.
pub fn convert(session: &mut StudioSession, layers: &[u32]) -> Result<u32, String> {
    sync(session);
    let ctx = Context::of(session);
    let roots = roots(session, layers)?;
    let ids = with_children(&session.doc, &roots.iter().copied().collect());
    let parts: Vec<&Layer> = session.doc.layers.iter().filter(|l| ids.contains(&l.id)).collect();
    let doc = doc_rect(session);
    let has_pixels = parts.iter().any(|l| draws_pixels(l));
    let has_fill = parts.iter().any(|l| l.kind == LayerKind::Fill);
    let has_adjustment = parts.iter().any(|l| l.kind == LayerKind::Adjustment);
    if !has_pixels && !has_fill && !has_adjustment {
        return Err("The selected layers have no content".into());
    }
    let canvas = if has_pixels && !has_fill {
        let all = parts.iter().filter(|l| draws_pixels(l)).fold(PixelRect::default(), |r, l| r.union(&layer_rect(l)));
        // Shadows and other effects draw outside the pixels of their layer.
        let effects = parts.iter().any(|l| {
            l.effects.has_any() || session.v5.compositor.styles.contains_key(&l.id) || session.ext_styles.contains_key(&l.id)
        });
        let all = if effects { all.grow([300; 4]) } else { all };
        if all.w > MAX_DIM || all.h > MAX_DIM { doc } else { all }
    } else {
        doc
    };
    let top = roots[roots.len() - 1];
    let index = session.doc.layers.iter().position(|l| l.id == top).ok_or("The document has no such layer")?;
    let outer = session.doc.layers[index].clone_layer(top);
    let first = session.doc.layers.iter().position(|l| ids.contains(&l.id)).unwrap_or(0);
    let clipped = session.doc.layers.iter().find(|l| l.id == roots[0]).is_some_and(|l| l.flags.clipped);
    let name = layer_name(&outer);

    let mut inner = nested::extract_layers(session, &ids, canvas, &name);
    let single = roots.len() == 1;
    for l in &mut inner.doc.layers {
        if l.id == roots[0] {
            // The new layer keeps the connection with the layer below.
            l.flags.clipped = false;
        }
        if single && l.id == roots[0] {
            l.blend = if l.kind == LayerKind::Group { BlendMode::PassThrough } else { BlendMode::Normal };
            l.opacity = 255;
            l.flags.visible = true;
        }
    }
    if !has_pixels && !has_fill {
        // An adjustment needs an image. Put a copy of the layers below into the content, so
        // that the document looks the same.
        let mut below = session.doc.clone_doc();
        below.layers.truncate(first);
        let mut l = Layer::new_raster(inner.doc.next_layer_id, b"Merged layers below", 1, 1, Rgba8::transparent());
        l.pixels = crate::studio5::compositor::composite_doc(session, &below);
        inner.doc.next_layer_id += 1;
        inner.doc.layers.insert(0, l);
        for l in &mut inner.doc.layers {
            l.flags.clipped = false;
        }
        inner.doc.active_layer = inner.doc.layers.len() - 1;
    }
    let mut origin = canvas;
    let b = nested::flatten(&inner).opaque_bounds();
    if b.w > 0 && b.h > 0 && (b.w, b.h) != (inner.doc.w, inner.doc.h) {
        nested::translate(&mut inner, -(b.x as i32), -(b.y as i32), b.w, b.h);
        origin = PixelRect::new(canvas.x.saturating_add(b.x as i32), canvas.y.saturating_add(b.y as i32), b.w, b.h);
    }
    let content = Content::from_document(inner, nested::file_name(&name, "rcraft"), &ctx)?;

    let id = session.doc.next_layer_id;
    let mut state = session.v5.smart.clone();
    let quad = rect_quad(origin.x as f64, origin.y as f64, content.image.w() as f64, content.image.h() as f64);
    let source = state.add_source(content);
    state.objects.insert(id, SmartObject::new(source, quad));
    let plan = Plan::new(session, state, &[id], None)?;

    session.push_history("Convert to Smart Object");
    let mut l = Layer::new_raster(id, &outer.name, 1, 1, Rgba8::transparent());
    l.kind = LayerKind::SmartObject;
    l.parent_id = outer.parent_id;
    l.flags.clipped = clipped;
    l.flags.color_label = outer.flags.color_label;
    if single {
        l.blend = if outer.blend == BlendMode::PassThrough { BlendMode::Normal } else { outer.blend };
        l.opacity = outer.opacity;
        l.flags.visible = outer.flags.visible;
    }
    insert_layer(session, l, index + 1);
    session.doc.layers.retain(|l| !ids.contains(&l.id));
    activate(session, id);
    plan.apply(session);
    session.v5.smart.retain_layers(|x| !ids.contains(&x));
    Ok(id)
}

fn insert_layer(session: &mut StudioSession, l: Layer, index: usize) {
    session.doc.next_layer_id = session.doc.next_layer_id.max(l.id.saturating_add(1));
    let index = index.min(session.doc.layers.len());
    session.doc.layers.insert(index, l);
}

fn activate(session: &mut StudioSession, id: u32) {
    if let Some(i) = session.doc.layers.iter().position(|l| l.id == id) {
        session.doc.active_layer = i;
    }
}

/// Adds a copy of a smart object with its own content. A change of the copy does not change
/// the original.
pub fn new_via_copy(session: &mut StudioSession, layer: u32) -> Result<u32, String> {
    sync(session);
    let index = session.doc.layers.iter().position(|l| l.id == layer).ok_or("The document has no such layer")?;
    let mut state = session.v5.smart.clone();
    let mut o = state.object(layer)?.clone();
    let mut source = state.sources.get(&o.source).cloned().ok_or("The content of this smart object is missing")?;
    state.counter += 1;
    source.id = super::hash::content_uuid(state.counter, layer as u64);
    o.source = source.id.clone();
    let id = session.doc.next_layer_id;
    state.sources.insert(source.id.clone(), source);
    state.objects.insert(id, o);
    session.push_history("New Smart Object via Copy");
    let mut l = session.doc.layers[index].clone_layer(id);
    l.name = format!("{} copy", layer_name(&l)).into_bytes();
    insert_layer(session, l, index + 1);
    copy_style(session, layer, id);
    activate(session, id);
    session.v5.smart = state;
    session.dirty = true;
    Ok(id)
}

/// Gives a layer the vector mask and the layer styles of another layer.
fn copy_style(session: &mut StudioSession, from: u32, to: u32) {
    if let Some(m) = session.vector_masks.get(&from).cloned() {
        session.vector_masks.insert(to, m);
    }
    if let Some(s) = session.v5.compositor.styles.get(&from).cloned() {
        session.v5.compositor.styles.insert(to, s);
    }
    if let Some(s) = session.ext_styles.get(&from).cloned() {
        session.ext_styles.insert(to, s);
    }
}

/// The corner points for content with another size: the same center, scale, rotation and skew.
/// An object with perspective or a warp mesh keeps its corner points.
fn refit(o: &SmartObject, old: (u32, u32), new: (u32, u32)) -> Quad {
    let (ow, oh, nw, nh) = (old.0 as f64, old.1 as f64, new.0 as f64, new.1 as f64);
    let p = placement(&o.quad, ow, oh);
    if old == new || p.perspective || o.mesh.is_some() {
        return o.quad;
    }
    let mut q = affine_quad(nw, nh, &p);
    let exact = |v: f64| (v - v.round()).abs() < 1.0e-6;
    if p.rotation_deg == 0.0 && p.skew_deg == 0.0 && exact(p.scale_x) && exact(p.scale_y) {
        // Stay on whole pixels, so that an object at 100 % stays sharp.
        let (dx, dy) = (q[0][0].round() - q[0][0], q[0][1].round() - q[0][1]);
        q = super::geom::translate_quad(&q, dx, dy);
    }
    if check_quad(&q).is_ok() { q } else { o.quad }
}

/// Replaces the content of a source and fits all its objects.
fn set_content(state: &mut State, source: &str, content: Content) -> Result<Vec<u32>, String> {
    let layers = state.layers_of(source);
    let s = state.sources.get_mut(source).ok_or("The content of this smart object is missing")?;
    let old = (s.w, s.h);
    s.set(content);
    let new = (s.w, s.h);
    for id in &layers {
        if let Some(o) = state.objects.get_mut(id) {
            o.quad = refit(o, old, new);
            if let Some(m) = &mut o.mesh {
                *m = m.scaled(new.0 as f64 / old.0.max(1) as f64, new.1 as f64 / old.1.max(1) as f64);
            }
        }
    }
    Ok(layers)
}

/// Changes the content of a source, draws all its objects, and adds one undo step.
fn update(session: &mut StudioSession, label: &str, source: &str, content: Content) -> Result<Vec<u32>, String> {
    let mut state = session.v5.smart.clone();
    let layers = set_content(&mut state, source, content)?;
    let plan = Plan::new(session, state, &layers, None)?;
    session.push_history(label);
    plan.apply(session);
    Ok(layers)
}

/// Opens the content of a smart object as a separate document, for an editor with tabs. Give
/// the changed document to [`commit_contents`].
pub fn open_contents(session: &mut StudioSession, layer: u32) -> Result<StudioSession, String> {
    sync(session);
    let ctx = Context::of(session);
    let source = session.v5.smart.source_of(layer).ok_or_else(|| super::not_smart(layer))?;
    let mut doc = source.open(&ctx, session.path.as_deref())?;
    doc.v5.smart.edit = Some(EditLink { source: source.id.clone(), layer, parent: None });
    Ok(doc)
}

/// Writes a changed content document back and updates all layers that show it. For a linked
/// source the function also writes the file. Returns the layers that changed.
pub fn commit_contents(session: &mut StudioSession, doc: &StudioSession) -> Result<Vec<u32>, String> {
    let link = doc.v5.smart.edit.clone().ok_or("This document is not the content of a smart object")?;
    sync(session);
    let ctx = Context::of(session);
    let source = session.v5.smart.sources.get(&link.source).ok_or("The smart object of this content does not exist any more")?;
    let name = source.name.clone();
    let content = match &source.data {
        SourceData::Linked(l) => {
            let (path, _) = l.read(&ctx.io, session.path.as_deref()).unwrap_or_else(|_| (l.path.clone().into(), Vec::new()));
            let bytes = encode(doc, &source.ext, 95)?;
            // Prove that the file opens before it replaces the old one.
            source::check(&name, &bytes, &ctx)?;
            let written = ctx.io.write(&path, &bytes)?;
            linked(&written, &ctx, session.path.as_deref())?
        }
        _ => {
            let mut copy = nested::copy_document(doc);
            copy.path = None;
            let stem = name.rsplit_once('.').map_or(name.as_str(), |p| p.0);
            Content::from_document(copy, nested::file_name(stem, "rcraft"), &ctx)?
        }
    };
    update(session, "Edit Contents", &link.source, content)
}

/// Reads a file as linked content.
fn linked(path: &Path, ctx: &Context, project: Option<&Path>) -> Result<Content, String> {
    let text = path.to_str().ok_or("The path of a linked file must be valid Unicode text")?;
    let (link, bytes) = Link::open(&ctx.io, text, project)?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("Linked").to_string();
    let content = Content::from_file(&name, bytes, ctx)?;
    Ok(Content { data: SourceData::Linked(link), ..content })
}

/// Reads a file as embedded content.
fn embedded(path: &str, ctx: &Context) -> Result<Content, String> {
    let full = ctx.io.resolve_read(path)?;
    let bytes = ctx.io.read(&full)?;
    let name = full.file_name().and_then(|n| n.to_str()).unwrap_or("Placed").to_string();
    Content::from_file(&name, bytes, ctx)
}

/// Shows the content in this session. [`finish_edit`] brings the outer document back.
pub fn begin_edit(session: &mut StudioSession, layer: u32) -> Result<(), String> {
    let mut doc = open_contents(session, layer)?;
    nested::swap_application_state(session, &mut doc);
    std::mem::swap(session, &mut doc);
    if let Some(e) = &mut session.v5.smart.edit {
        e.parent = Some(Arc::new(Mutex::new(Some(Box::new(doc)))));
    }
    Ok(())
}

/// Returns from the content to the outer document, with or without the changes.
pub fn finish_edit(session: &mut StudioSession, commit: bool) -> Result<Vec<u32>, String> {
    let link = session.v5.smart.edit.clone().ok_or("No contents are open. Use Edit Contents first.")?;
    let slot = link.parent.ok_or("This document is open in its own tab. Commit it with `commit_contents`.")?;
    let mut outer = slot.lock().unwrap_or_else(|p| p.into_inner());
    let parent = outer.as_mut().ok_or("The outer document is not available")?;
    let layers = if commit { commit_contents(parent, session)? } else { Vec::new() };
    let mut parent = outer.take().ok_or("The outer document is not available")?;
    nested::swap_application_state(session, &mut parent);
    std::mem::swap(session, &mut *parent);
    Ok(layers)
}

pub fn replace(session: &mut StudioSession, layer: u32, path: &str) -> Result<Vec<u32>, String> {
    sync(session);
    let ctx = Context::of(session);
    let source = session.v5.smart.object(layer)?.source.clone();
    let content = embedded(path, &ctx)?;
    update(session, "Replace Contents", &source, content)
}

pub fn relink(session: &mut StudioSession, layer: u32, path: &str) -> Result<Vec<u32>, String> {
    sync(session);
    let ctx = Context::of(session);
    let source = session.v5.smart.object(layer)?.source.clone();
    let full = ctx.io.resolve_read(path)?;
    let content = linked(&full, &ctx, session.path.as_deref())?;
    update(session, "Relink to File", &source, content)
}

/// Puts linked files into the document. With `use_preview`, a missing file becomes a document
/// with the last image.
pub fn embed(session: &mut StudioSession, sources: &[String], use_preview: bool) -> Result<Vec<u32>, String> {
    let ctx = Context::of(session);
    let mut state = session.v5.smart.clone();
    let mut changed = Vec::new();
    for id in sources {
        let s = state.sources.get(id).ok_or("The content of this smart object is missing")?.clone();
        let Some(link) = s.link() else { continue };
        let content = match (link.read(&ctx.io, session.path.as_deref()), &s.image) {
            (Ok((_, bytes)), _) => Content::from_file(&s.name, bytes, &ctx)?,
            (Err(_), Some(img)) if use_preview => {
                let mut one = State::default();
                let made = pixels_as_source(&mut one, &s.name, img.surface.clone_surface(), &ctx)?;
                let d = one.sources.remove(&made).ok_or("The content of this smart object is missing")?;
                Content { data: d.data, name: d.name, ext: d.ext, image: img.clone(), levels: 1 }
            }
            (Err(e), _) => return Err(format!("{e}. Use `usePreview` to embed the last image instead.")),
        };
        changed.extend(set_content(&mut state, id, content)?);
    }
    if changed.is_empty() {
        return Err("The smart object has no linked file".into());
    }
    let plan = Plan::new(session, state, &changed, None)?;
    session.push_history("Embed Linked");
    plan.apply(session);
    Ok(changed)
}

/// Checks the linked files. Returns the status for each source id.
pub fn check_links(session: &mut StudioSession, sources: &[String]) -> Vec<(String, LinkStatus)> {
    let (io, path) = (session.io.clone(), session.path.clone());
    let mut out = Vec::new();
    for id in sources {
        if let Some(SmartSource { data: SourceData::Linked(l), .. }) = session.v5.smart.sources.get_mut(id) {
            out.push((id.clone(), l.check(&io, path.as_deref())));
        }
    }
    out
}

/// Reads the linked files that changed. A missing file keeps the last image.
pub fn update_modified(session: &mut StudioSession, sources: &[String]) -> Result<(Vec<u32>, Vec<String>), String> {
    let ctx = Context::of(session);
    let status = check_links(session, sources);
    let mut state = session.v5.smart.clone();
    let (mut changed, mut missing) = (Vec::new(), Vec::new());
    for (id, st) in status {
        let Some(link) = state.sources.get(&id).and_then(SmartSource::link).cloned() else { continue };
        match st {
            LinkStatus::Ok => {}
            LinkStatus::Missing => missing.push(link.path),
            LinkStatus::Modified => {
                let (path, _) = link.read(&ctx.io, session.path.as_deref())?;
                let content = linked(&path, &ctx, session.path.as_deref())?;
                changed.extend(set_content(&mut state, &id, content)?);
            }
        }
    }
    if !changed.is_empty() {
        let plan = Plan::new(session, state, &changed, None)?;
        session.push_history("Update Modified Content");
        plan.apply(session);
    }
    Ok((changed, missing))
}

/// Writes embedded content to a file and links the smart object to it.
pub fn convert_to_linked(session: &mut StudioSession, layer: u32, path: &str) -> Result<(String, Vec<u32>), String> {
    sync(session);
    let ctx = Context::of(session);
    let id = session.v5.smart.object(layer)?.source.clone();
    let source = session.v5.smart.sources.get(&id).ok_or("The content of this smart object is missing")?.clone();
    if source.link().is_some() {
        return Err("The smart object is already linked to a file".into());
    }
    let bytes = source.file_bytes(&ctx.io, session.path.as_deref())?;
    // A session can have different folders for reading and for writing.
    ctx.io.resolve_read(path).map_err(|e| format!("The session cannot read the linked file later: {e}"))?;
    let written = ctx.io.write(path, &bytes)?;
    let (link, _) = Link::open(&ctx.io, written.to_str().ok_or("The path must be valid Unicode text")?, session.path.as_deref())?;
    let text = link.path.clone();
    let name = written.file_name().and_then(|n| n.to_str()).unwrap_or("Linked").to_string();
    let mut state = session.v5.smart.clone();
    let layers = state.layers_of(&id);
    if let Some(s) = state.sources.get_mut(&id) {
        s.data = SourceData::Linked(link);
        s.name = name;
    }
    session.push_history("Convert to Linked");
    session.v5.smart = state;
    session.dirty = true;
    Ok((text, layers))
}

/// How a placed file fits the canvas.
pub const FITS: &[&str] = &["auto", "contain", "cover", "actual"];

/// Adds a file as a new smart object in the center of the canvas, above the active layer.
pub fn place(session: &mut StudioSession, path: &str, link: bool, fit: &str) -> Result<u32, String> {
    sync(session);
    let ctx = Context::of(session);
    let content = if link {
        let full = ctx.io.resolve_read(path)?;
        linked(&full, &ctx, session.path.as_deref())?
    } else {
        embedded(path, &ctx)?
    };
    let (w, h) = (content.image.w() as f64, content.image.h() as f64);
    let (dw, dh) = (session.doc.w as f64, session.doc.h as f64);
    let (contain, cover) = ((dw / w).min(dh / h), (dw / w).max(dh / h));
    let scale = match fit {
        "contain" => contain,
        "cover" => cover,
        "actual" => 1.0,
        // Only a file that is larger than the canvas gets smaller.
        _ => contain.min(1.0),
    };
    let quad = if scale == 1.0 {
        rect_quad(((dw - w) / 2.0).floor(), ((dh - h) / 2.0).floor(), w, h)
    } else {
        rect_quad((dw - w * scale) / 2.0, (dh - h * scale) / 2.0, w * scale, h * scale)
    };
    let mut state = session.v5.smart.clone();
    let label = if link { "Place Linked" } else { "Place Embedded" };
    let name = content.name.rsplit_once('.').map_or(content.name.clone(), |p| p.0.to_string());
    // Two layers that link to the same file share the source.
    let known = match &content.data {
        SourceData::Linked(l) => state.sources.values().find(|s| s.link().is_some_and(|o| o.path == l.path)).map(|s| s.id.clone()),
        _ => None,
    };
    let mut layers = Vec::new();
    let source = match known {
        Some(id) => {
            layers = set_content(&mut state, &id, content)?;
            id
        }
        None => state.add_source(content),
    };
    let id = session.doc.next_layer_id;
    state.objects.insert(id, SmartObject::new(source, quad));
    layers.push(id);
    let plan = Plan::new(session, state, &layers, None)?;
    session.push_history(label);
    let active = session.active_layer_idx();
    let parent = session.doc.layers.get(active).map_or(0, |l| if l.kind == LayerKind::Group { l.id } else { l.parent_id });
    let mut l = Layer::new_raster(id, name.as_bytes(), 1, 1, Rgba8::transparent());
    l.kind = LayerKind::SmartObject;
    l.parent_id = parent;
    insert_layer(session, l, if session.doc.layers.is_empty() { 0 } else { active + 1 });
    activate(session, id);
    plan.apply(session);
    Ok(id)
}

/// Turns the object into a pixel layer with the pixels that it shows.
pub fn rasterize(session: &mut StudioSession, layer: u32) -> Result<(), String> {
    sync(session);
    let mut plan = Plan::new(session, session.v5.smart.clone(), &[layer], None)?;
    plan.state.objects.remove(&layer);
    plan.state.drop_unused();
    session.push_history("Rasterize Smart Object");
    plan.apply(session);
    for l in session.doc.layers.iter_mut().filter(|l| l.id == layer) {
        l.kind = LayerKind::Raster;
    }
    Ok(())
}

/// Replaces the object by the layers of its content. Returns the new layers and notes about
/// data that has no equivalent.
pub fn convert_to_layers(session: &mut StudioSession, layer: u32) -> Result<(Vec<u32>, Vec<String>), String> {
    sync(session);
    let ctx = Context::of(session);
    let o = session.v5.smart.object(layer)?.clone();
    let source = session.v5.smart.source_of(layer).ok_or("The content of this smart object is missing")?;
    let mut inner = source.open(&ctx, session.path.as_deref())?;
    sync(&mut inner);
    let mut notes = Vec::new();
    if !o.filters.filters.is_empty() {
        notes.push(format!("{} smart filters are not part of the new layers", o.filters.filters.len()));
    }
    let (w, h) = (inner.doc.w as f64, inner.doc.h as f64);
    let map = Homography::from_rect(w, h, &o.quad).ok_or("The corner points give a transform that is not valid")?;
    let (dw, dh) = (session.doc.w, session.doc.h);
    let q = o.quad;
    let plain = q == rect_quad(q[0][0], q[0][1], w, h) && q[0].iter().all(|v| v.fract() == 0.0) && o.mesh.is_none();
    if plain {
        nested::translate(&mut inner, q[0][0] as i32, q[0][1] as i32, dw, dh);
    } else {
        // Vector data has no transform here, so text and shapes become pixels.
        let mut turned = 0;
        for l in inner.doc.layers.iter_mut() {
            if l.has_mask {
                l.mask = place_mask(&l.mask, &map, &o, dw, dh)?;
            }
            if draws_pixels(l) && l.kind != LayerKind::SmartObject {
                let r = place_pixels(l.pixels.clone_surface(), l.offset_x as f64, l.offset_y as f64, &map, &o, None)?;
                (l.pixels, l.offset_x, l.offset_y) = (r.pixels, r.x, r.y);
                if l.kind != LayerKind::Raster {
                    l.kind = LayerKind::Raster;
                    turned += 1;
                }
            }
        }
        if turned > 0 {
            notes.push(format!("{turned} text or shape layers became pixel layers"));
        }
        for m in inner.vector_masks.values_mut() {
            *m = place_mask(m, &map, &o, dw, dh)?;
        }
        inner.type_specs.clear();
        (inner.doc.w, inner.doc.h) = (dw, dh);
        super::transform_document(&mut inner, &map)?;
    }

    // New ids, so that a layer never gets the id of another layer.
    let mut next = session.doc.next_layer_id;
    let mut new_id = || {
        next += 1;
        next - 1
    };
    let ids: HashMap<u32, u32> = inner.doc.layers.iter().map(|l| (l.id, new_id())).collect();
    // The mask and the styles of the object need one layer that holds them.
    let index = session.doc.layers.iter().position(|l| l.id == layer).ok_or("The document has no such layer")?;
    let held = &session.doc.layers[index];
    let styled = held.has_mask
        || held.effects.has_any()
        || session.vector_masks.contains_key(&layer)
        || session.ext_styles.contains_key(&layer)
        || session.v5.compositor.styles.contains_key(&layer);
    let group = (inner.doc.layers.len() > 1 || styled).then(&mut new_id);
    session.push_history("Convert to Layers");
    let old = session.doc.layers.remove(index);
    let mut new_layers = Vec::new();
    for l in &inner.doc.layers {
        let mut n = l.clone_layer(ids[&l.id]);
        n.parent_id = ids.get(&l.parent_id).copied().or(group).unwrap_or(old.parent_id);
        new_layers.push(n);
    }
    match group {
        Some(id) => {
            let mut g = Layer::new_raster(id, &old.name, 1, 1, Rgba8::transparent());
            g.kind = LayerKind::Group;
            g.has_pixels = false;
            g.parent_id = old.parent_id;
            (g.blend, g.opacity, g.flags) = (old.blend, old.opacity, old.flags);
            (g.effects, g.fill_opacity) = (old.effects, old.fill_opacity);
            (g.has_mask, g.mask) = (old.has_mask, old.mask);
            // A group comes after its layers in the draw order.
            new_layers.push(g);
        }
        None => {
            for n in &mut new_layers {
                if old.blend != BlendMode::Normal {
                    n.blend = old.blend;
                }
                n.opacity = ((n.opacity as u32 * old.opacity as u32 + 127) / 255) as u8;
                n.flags.clipped = old.flags.clipped;
                n.flags.visible &= old.flags.visible;
            }
        }
    }
    let created: Vec<u32> = new_layers.iter().map(|l| l.id).collect();
    session.doc.next_layer_id = next;
    for (i, l) in new_layers.into_iter().enumerate() {
        session.doc.layers.insert(index + i, l);
    }
    nested::adopt_layers(session, &inner, &ids);
    if let Some(id) = group {
        copy_style(session, layer, id);
    }
    session.v5.smart.retain_layers(|id| id != layer);
    if let Some(id) = created.last() {
        activate(session, *id);
    }
    session.dirty = true;
    Ok((created, notes))
}

/// Moves pixels of the content document to their place in the outer document.
fn place_pixels(
    s: Surface,
    x: f64,
    y: f64,
    map: &Homography,
    o: &SmartObject,
    clip: Option<PixelRect>,
) -> Result<super::resample::Raster, String> {
    let (w, h) = (s.w, s.h);
    let quad = map.map_quad(&rect_quad(x, y, w as f64, h as f64)).ok_or("A layer is too far outside the perspective")?;
    Placed::new(w, h, &quad, None)?.draw(&SourceImage::new(s), o.sampling, clip, Detail::Final)
}

/// Moves a mask of the content document to its place in the outer document.
fn place_mask(m: &Mask8, map: &Homography, o: &SmartObject, w: u32, h: u32) -> Result<Mask8, String> {
    let mut s = Surface::blank(m.w, m.h);
    for (px, v) in s.data.chunks_exact_mut(4).zip(&m.data) {
        px.copy_from_slice(&[*v, *v, *v, 255]);
    }
    let r = place_pixels(s, 0.0, 0.0, map, o, Some(PixelRect::new(0, 0, w, h)))?;
    let mut out = Mask8::new(w, h, 0);
    for y in 0..r.pixels.h {
        for x in 0..r.pixels.w {
            let p = r.pixels.get_pixel(x, y);
            let (mx, my) = (r.x + x as i32, r.y + y as i32);
            if mx >= 0 && my >= 0 && (mx as u32) < w && (my as u32) < h {
                out.set(mx as u32, my as u32, ((p.r as u32 * p.a as u32 + 127) / 255) as u8);
            }
        }
    }
    Ok(out)
}

/// The corner points for 100 %, without rotation, skew and perspective, at the same center.
pub fn reset_quad(o: &SmartObject, w: u32, h: u32) -> Quad {
    let c = quad_center(&o.quad);
    let (w, h) = (w as f64, h as f64);
    rect_quad((c[0] - w / 2.0 + 1.0e-6).floor(), (c[1] - h / 2.0 + 1.0e-6).floor(), w, h)
}

/// The corner points for a placement, on whole pixels when the object has its original size.
pub fn placed_quad(w: u32, h: u32, p: &Placement) -> Quad {
    let q = affine_quad(w as f64, h as f64, p);
    let r = q.map(|c| c.map(f64::round));
    let near = q.iter().flatten().zip(r.iter().flatten()).all(|(a, b)| (a - b).abs() < 1.0e-6);
    if near { r } else { q }
}
