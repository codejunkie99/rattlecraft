//! The commands that join several photos: panorama, automatic alignment and automatic blending.

use rayon::prelude::*;
use serde_json::{Value, json};

use super::align::{Model, align_direct, phase_shift};
use super::blend::{Placed, largest_rectangle, seams};
use super::commands::deep_to_surface;
use super::develop::Frame;
use super::linalg::Mat3;
use super::pano::{self, Layout, Projection};
use super::plane::Plane;
use super::source::{Input, encode_frame, inputs};
use crate::rt_core::color::{BitDepth, Rgba8};
use crate::rt_core::doc::{Document, Layer};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::deep::DeepBuffer;
use crate::studio5::params::Params;

pub const PROJECTIONS: &[&str] = &["auto", "perspective", "cylindrical", "spherical", "collage", "reposition"];

fn projection(name: &str) -> Result<Projection, String> {
    Ok(match name {
        "auto" => Projection::Auto,
        "perspective" => Projection::Perspective,
        "cylindrical" => Projection::Cylindrical,
        "spherical" => Projection::Spherical,
        "collage" => Projection::Collage,
        "reposition" => Projection::Reposition,
        _ => return Err(format!("Unknown projection `{name}`. Use one of: {}", PROJECTIONS.join(", "))),
    })
}

pub fn projection_name(p: Projection) -> &'static str {
    match p {
        Projection::Auto => "auto",
        Projection::Perspective => "perspective",
        Projection::Cylindrical => "cylindrical",
        Projection::Spherical => "spherical",
        Projection::Collage => "collage",
        Projection::Reposition => "reposition",
    }
}

/// An 8-bit mask from values between 0 and 1.
pub fn mask8(p: &Plane) -> Mask8 {
    let mut m = Mask8::new(p.w as u32, p.h as u32, 0);
    m.data.par_iter_mut().zip(&p.data).with_min_len(8192).for_each(|(o, v)| *o = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
    m
}

fn crop_plane(p: &Plane, (x, y, w, h): (usize, usize, usize, usize)) -> Plane {
    Plane::from_fn(w, h, |i, j| p.at(i + x, j + y))
}

pub fn crop_frame(f: &Frame, r: (usize, usize, usize, usize)) -> Frame {
    let alpha = f.alpha.as_ref().map(|a| crop_plane(a, r)).filter(|a| a.data.iter().any(|v| *v < 1.0));
    Frame { rgb: std::array::from_fn(|k| crop_plane(&f.rgb[k], r)), alpha }
}

/// A frame in linear sRGB without a transfer curve and without an upper limit.
pub fn linear_deep(f: &Frame) -> DeepBuffer {
    use super::color::{SPACES, mul3};
    let mut g = f.clone();
    super::warp::rows_of(&mut g.rgb).into_par_iter().for_each(|[r, g, b]| {
        for ((r, g), b) in r.iter_mut().zip(g.iter_mut()).zip(b.iter_mut()) {
            [*r, *g, *b] = mul3(&SPACES.work_to_srgb, [*r, *g, *b]);
        }
    });
    g.to_deep()
}

/// The pixels of a layer: the 8-bit copy and, in a deep document, the high-precision pixels.
///
/// The 8-bit copy must be the plain conversion of the deep pixels. The deep area compares the two
/// after each command and reads any other 8-bit image as an edit, which replaces the deep pixels.
pub fn layer_pixels(f: &Frame, depth: BitDepth) -> (Surface, Option<DeepBuffer>) {
    if matches!(depth, BitDepth::F16 | BitDepth::F32) {
        let d = linear_deep(f);
        return (deep_to_surface(&d, true), Some(d));
    }
    let e = encode_frame(f);
    let deep = matches!(depth, BitDepth::U16).then(|| e.to_deep());
    (e.to_surface(), deep)
}

/// Shows a new document. The first layer is the lowest one.
///
/// The result of a command with files replaces the document, as for an opened file. The result of
/// a command with layers has an undo step: the layer ids are new, so the deep pixels of the old
/// layers stay available.
pub fn new_document(session: &mut StudioSession, title: &str, from_files: bool, w: u32, h: u32, depth: BitDepth, layers: Vec<NewLayer>) {
    let mut doc = Document::new(w, h, Rgba8::transparent());
    doc.layers.clear();
    if !from_files {
        doc.next_layer_id = session.doc.next_layer_id.max(1);
    }
    let mut deep = Vec::new();
    for l in layers {
        let mut n = Layer::new_raster(0, l.name.as_bytes(), l.pixels.w, l.pixels.h, Rgba8::transparent());
        n.pixels = l.pixels;
        n.has_pixels = true;
        (n.offset_x, n.offset_y) = l.offset;
        if let Some(m) = l.mask {
            n.mask = m;
            n.has_mask = true;
        }
        let i = doc.add_layer(n);
        if let Some(d) = l.deep {
            deep.push((doc.layers[i].id, d));
        }
    }
    doc.depth = depth;
    if from_files {
        session.replace_document(doc, title, None);
        session.v5.deep.layers.clear();
    } else {
        session.push_history(title);
        session.doc = doc;
    }
    session.bit_depth = depth;
    session.v5.deep.layers.extend(deep);
    session.dirty = true;
}

pub struct NewLayer {
    pub name: String,
    pub pixels: Surface,
    pub deep: Option<DeepBuffer>,
    pub mask: Option<Mask8>,
    pub offset: (i32, i32),
}

/// The bit depth of a new document: 16 bits for deep sources, otherwise 8 bits.
fn output_depth(session: &StudioSession, from_files: bool) -> BitDepth {
    if from_files || session.v5.deep.layers.is_empty() { BitDepth::U8 } else { session.bit_depth }
}

/// The known focal length: a parameter in millimeters for a 35 mm camera, or the Exif data.
fn known_focal(q: &Params, images: &[Input]) -> Result<Option<f64>, String> {
    let f = q.f32("focal", 0.0, 0.0..=3000.0)?;
    if f > 0.0 {
        return Ok(Some(f as f64 / 21.633));
    }
    let mut v: Vec<f64> = images.iter().filter_map(|i| i.exif.relative_focal()).collect();
    v.sort_by(f64::total_cmp);
    Ok(if v.len() == images.len() { v.get(v.len() / 2).copied() } else { None })
}

/// `image.panoramaStitch`: joins photos that overlap to one image.
pub fn panorama(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let q = Params(params);
    let p = projection(q.str_or("projection", "auto")?)?;
    let blend = q.bool("blend", true)?;
    let exposure = q.bool("exposure", true)?;
    let vignette = q.bool("vignette", false)?;
    let crop = q.bool("crop", false)?;
    let fill = q.bool("fill", false)?;
    let output = q.str_or("output", "merged")?;
    if !matches!(output, "merged" | "layers") {
        return Err(format!("Unknown output `{output}`. Use `merged` or `layers`"));
    }
    let images = inputs(session, params, 2)?;
    let focal = known_focal(&q, &images)?;
    let depth = output_depth(session, q.has("paths"));
    let lum: Vec<Plane> = images.iter().map(Input::luminance).collect();
    let frames: Vec<&Frame> = images.iter().map(|i| &i.frame).collect();
    let (mut l, report) = pano::assemble(&frames, &lum, p, focal)?;
    let names: Vec<String> = images.iter().map(|i| i.name.clone()).collect();
    drop(images);
    if exposure || vignette {
        pano::equalize(&mut l, vignette);
    }
    let ids: Vec<usize> = l.placed.iter().map(|p| p.0).collect();
    let (mut whole, masks) = pano::join(&mut l, blend);
    let solid = whole.alpha.clone().unwrap_or_else(|| Plane::new(l.w, l.h, 1.0));
    let area = if crop { largest_rectangle(&solid) } else { (0, 0, l.w, l.h) };
    if area.2 == 0 || area.3 == 0 {
        return Err("The panorama has no area without transparent pixels. Set `crop` to false.".into());
    }
    let (w, h) = (area.2 as u32, area.3 as u32);
    let mut layers = Vec::new();
    if output == "merged" {
        if crop {
            whole = crop_frame(&whole, area);
        }
        let (pixels, deep) = layer_pixels(&whole, depth);
        layers.push(NewLayer { name: "Panorama".into(), pixels, deep, mask: None, offset: (0, 0) });
    } else {
        layers = blended_layers(&l, &whole, &masks, &ids, &names, depth, area);
    }
    let transparent = solid.data.par_iter().filter(|v| **v < 0.999).count();
    new_document(session, "Panorama", q.has("paths"), w, h, depth, layers);
    let filled = fill && !crop && output == "merged" && transparent > 0 && fill_transparent(session)?;
    let unused: Vec<&String> = (0..names.len()).filter(|i| !report.used.contains(i)).map(|i| &names[i]).collect();
    Ok(json!({
        "ok": true,
        "w": w,
        "h": h,
        "images": report.used.len(),
        "unused": unused,
        "projection": projection_name(report.projection),
        "error": round(report.error),
        "focal35": report.focal.map(|f| round(f * 21.633)),
        "viewAngle": round(report.view_angle),
        "transparentPixels": if crop || filled { 0 } else { transparent },
        "layers": session.doc.layers.len(),
        "filled": filled,
    }))
}

pub fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// One layer per image. Inside its mask, a layer shows the pixels of the blended image, so the
/// visible result is the same as with one layer.
fn blended_layers(
    l: &Layout,
    whole: &Frame,
    masks: &[Plane],
    ids: &[usize],
    names: &[String],
    depth: BitDepth,
    area: (usize, usize, usize, usize),
) -> Vec<NewLayer> {
    l.placed
        .iter()
        .zip(masks)
        .zip(ids)
        .map(|(((_, p), m), &id)| {
            let (pixels, deep) = layer_pixels(&own_frame(p, whole, m, l.w), depth);
            NewLayer {
                name: names[id].clone(),
                pixels,
                deep,
                mask: Some(mask8(&crop_plane(m, area))),
                offset: (p.x as i32 - area.0 as i32, p.y as i32 - area.1 as i32),
            }
        })
        .collect()
}

/// The image of one layer with the blended colors where its mask is white.
pub fn own_frame(p: &Placed, whole: &Frame, mask: &Plane, w: usize) -> Frame {
    let pick = |own: &Plane, all: &Plane| {
        Plane::from_fn(own.w, own.h, |x, y| {
            let i = (y + p.y) * w + x + p.x;
            if mask.data.get(i).is_some_and(|m| *m > 0.5) { all.data[i] } else { own.at(x, y) }
        })
    };
    Frame { rgb: std::array::from_fn(|k| pick(&p.rgb[k], &whole.rgb[k])), alpha: Some(p.cover.clone()) }
}

/// Fills the transparent pixels with the content-aware fill of the application.
fn fill_transparent(session: &mut StudioSession) -> Result<bool, String> {
    let l = &session.doc.layers[0];
    let mut sel = Mask8::new(session.doc.w, session.doc.h, 0);
    for (o, p) in sel.data.iter_mut().zip(l.pixels.data.chunks_exact(4)) {
        *o = if p[3] < 255 { 255 } else { 0 };
    }
    let old = (session.doc.has_selection, session.doc.selection.clone_mask());
    session.doc.selection = sel;
    session.doc.has_selection = true;
    let r = session.dispatch("edit.contentAwareFill", &json!({"apply": true, "mode": "exemplar"}));
    (session.doc.has_selection, session.doc.selection) = old;
    r.map(|_| true).map_err(|e| format!("The panorama is complete, but the fill of the transparent pixels failed: {e}"))
}

/// Checks that a command can replace the pixels of the layers.
fn check_layers(session: &StudioSession, images: &[Input], masks_allowed: bool) -> Result<(), String> {
    for i in images {
        let Some(l) = session.doc.layers.iter().find(|l| Some(l.id) == i.layer) else { continue };
        if l.flags.locked_all || l.flags.locked_pixels {
            return Err(format!("The layer `{}` is locked", i.name));
        }
        if l.has_mask && !masks_allowed {
            return Err(format!("The layer `{}` has a mask. Apply or delete the mask first", i.name));
        }
    }
    Ok(())
}

fn no_files(q: &Params) -> Result<(), String> {
    if q.has("paths") { Err("This command changes layers. It cannot use `paths`".into()) } else { Ok(()) }
}

/// Puts new pixels into the layers of the images.
fn store(session: &mut StudioSession, label: &str, new: Vec<(u32, NewLayer)>) {
    session.push_history(label);
    for (id, n) in new {
        if let Some(l) = session.doc.layers.iter_mut().find(|l| l.id == id) {
            l.pixels = n.pixels;
            (l.offset_x, l.offset_y) = n.offset;
            if let Some(m) = n.mask {
                l.mask = m;
                l.has_mask = true;
            }
        }
        match n.deep {
            Some(d) => session.v5.deep.layers.insert(id, d),
            None => session.v5.deep.layers.remove(&id),
        };
    }
}

/// `edit.autoAlignLayers`: moves and transforms layers so that the same content is at the same place.
pub fn auto_align(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let q = Params(params);
    no_files(&q)?;
    let p = projection(q.str_or("projection", "auto")?)?;
    let images = inputs(session, params, 2)?;
    check_layers(session, &images, false)?;
    let reference = match q.get("reference") {
        None => None,
        Some(v) => {
            let id = v.as_u64().ok_or("`reference` must be a layer id")? as u32;
            Some(images.iter().position(|i| i.layer == Some(id)).ok_or("`reference` is not one of the layers")?)
        }
    };
    let focal = known_focal(&q, &images)?;
    let lum: Vec<Plane> = images.iter().map(Input::luminance).collect();
    let frames: Vec<&Frame> = images.iter().map(|i| &i.frame).collect();
    let planar = match p {
        Projection::Auto => Some(Model::Homography),
        Projection::Collage => Some(Model::Similarity),
        Projection::Reposition => Some(Model::Translation),
        _ => None,
    };
    let (l, used, base, error, method) = match pano::assemble_with(&frames, &lum, p, planar, focal, reference) {
        Ok((l, r)) => (l, r.used, r.reference, r.error, "features"),
        // Images with few details have no features. Images of equal size can use all pixels.
        Err(e) => match direct(&frames, &lum, planar.unwrap_or(Model::Homography), reference.unwrap_or(0)) {
            Some(l) => (l, (0..images.len()).collect(), reference.unwrap_or(0), 0.0, "pixels"),
            None => return Err(e),
        },
    };
    // The center of the reference layer stays at its place in the document.
    let place = l.center_of(base).ok_or("The reference layer is not visible in this projection")?;
    let r = &images[base];
    let center = ((r.frame.w() as f64 - 1.0) / 2.0 + r.offset.0 as f64, (r.frame.h() as f64 - 1.0) / 2.0 + r.offset.1 as f64);
    let shift = ((center.0 - place.0).round() as i32, (center.1 - place.1).round() as i32);
    let depth = if session.v5.deep.layers.is_empty() { BitDepth::U8 } else { session.bit_depth };
    let mut new = Vec::new();
    for (i, p) in &l.placed {
        let f = Frame { rgb: p.rgb.clone(), alpha: Some(p.cover.clone()) };
        let had_deep = images[*i].layer.is_some_and(|id| session.v5.deep.layers.contains_key(&id));
        let (pixels, deep) = layer_pixels(&f, if had_deep { depth } else { BitDepth::U8 });
        let offset = (p.x as i32 + shift.0, p.y as i32 + shift.1);
        new.push((images[*i].layer.unwrap_or(0), NewLayer { name: String::new(), pixels, deep, mask: None, offset }));
    }
    let ids: Vec<u32> = new.iter().map(|n| n.0).collect();
    let unused: Vec<u32> = (0..images.len()).filter(|i| !used.contains(i)).filter_map(|i| images[i].layer).collect();
    let reference = images[base].layer;
    store(session, "Auto-Align Layers", new);
    Ok(json!({"ok": true, "aligned": ids, "unused": unused, "reference": reference, "error": round(error), "method": method}))
}

/// Aligns images of equal size with all their pixels.
fn direct(frames: &[&Frame], lum: &[Plane], model: Model, base: usize) -> Option<Layout> {
    let r = lum.get(base)?;
    if lum.iter().any(|p| (p.w, p.h) != (r.w, r.h)) {
        return None;
    }
    let maps: Option<Vec<(usize, Mat3)>> = lum
        .iter()
        .enumerate()
        .map(|(i, p)| {
            if i == base {
                return Some((i, Mat3::IDENTITY));
            }
            let (dx, dy, _) = phase_shift(r, p);
            let (m, c) = align_direct(r, p, model, &Mat3::translation(dx, dy))?;
            (c > 0.6).then_some((i, m))
        })
        .collect();
    pano::plane_layout(frames, maps?).ok()
}

/// `edit.autoBlendLayers`: adds masks that show the best part of each layer.
pub fn auto_blend(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let q = Params(params);
    no_files(&q)?;
    let mode = q.str_or("mode", "auto")?;
    if !matches!(mode, "auto" | "panorama" | "stack") {
        return Err(format!("Unknown mode `{mode}`. Use `auto`, `panorama` or `stack`"));
    }
    let seamless = q.bool("seamless", true)?;
    let images = inputs(session, params, 2)?;
    check_layers(session, &images, true)?;
    let (x0, y0) = (images.iter().map(|i| i.offset.0).min().unwrap_or(0), images.iter().map(|i| i.offset.1).min().unwrap_or(0));
    let ends = |f: &dyn Fn(&Input) -> i64| images.iter().map(f).max().unwrap_or(0);
    let w = ends(&|i| i.offset.0 as i64 + i.frame.w() as i64) - x0 as i64;
    let h = ends(&|i| i.offset.1 as i64 + i.frame.h() as i64) - y0 as i64;
    if w * h > 200_000_000 || w > 30_000 || h > 30_000 {
        return Err("The layers cover a too large area".into());
    }
    let (w, h) = (w as usize, h as usize);
    let mut placed: Vec<Placed> = images
        .iter()
        .map(|i| Placed {
            x: (i.offset.0 - x0) as usize,
            y: (i.offset.1 - y0) as usize,
            rgb: i.frame.rgb.clone(),
            cover: i.frame.alpha.clone().unwrap_or_else(|| Plane::new(i.frame.w(), i.frame.h(), 1.0)),
        })
        .collect();
    // Layers that lie on each other are a focus stack. Other layers are parts of a panorama.
    let common = images.iter().map(|i| i.frame.w() * i.frame.h()).sum::<usize>() as f64 / (w * h * images.len()) as f64;
    let stack = mode == "stack" || (mode == "auto" && common > 0.9);
    let (masks, whole) = if stack {
        let masks = super::focus::decide(&placed, w, h, 0.5);
        let (rgb, cover) = super::blend::multiband(&mut placed, &masks, w, h);
        (masks, Frame { rgb, alpha: Some(cover) })
    } else {
        if seamless {
            let (gain, _) = super::blend::compensate(&placed, w, h, false, |_, _, _| 0.0);
            for (p, g) in placed.iter_mut().zip(&gain) {
                (0..3).for_each(|k| p.rgb[k] = p.rgb[k].map(|v| v * g[k].exp2() as f32));
            }
        }
        let masks = seams(&placed, w, h);
        let (rgb, cover) = super::blend::multiband(&mut placed, &masks, w, h);
        (masks, Frame { rgb, alpha: Some(cover) })
    };
    let (dw, dh) = (session.doc.w as i64, session.doc.h as i64);
    let mut new = Vec::new();
    for ((i, p), m) in images.iter().zip(&placed).zip(&masks) {
        let f = if seamless { own_frame(p, &whole, m, w) } else { Frame { rgb: i.frame.rgb.clone(), alpha: i.frame.alpha.clone() } };
        let had_deep = i.layer.is_some_and(|id| session.v5.deep.layers.contains_key(&id));
        let (pixels, deep) = layer_pixels(&f, if had_deep { session.bit_depth } else { BitDepth::U8 });
        // The mask of a layer has the size of the document.
        let mask = Plane::from_fn(dw as usize, dh as usize, |x, y| {
            let (u, v) = (x as i64 - x0 as i64, y as i64 - y0 as i64);
            if u >= 0 && v >= 0 && u < w as i64 && v < h as i64 { m.at(u as usize, v as usize) } else { 0.0 }
        });
        new.push((i.layer.unwrap_or(0), NewLayer { name: String::new(), pixels, deep, mask: Some(mask8(&mask)), offset: i.offset }));
    }
    let ids: Vec<u32> = new.iter().map(|n| n.0).collect();
    store(session, "Auto-Blend Layers", new);
    Ok(json!({"ok": true, "mode": if stack { "stack" } else { "panorama" }, "layers": ids, "seamless": seamless}))
}

/// Adds a new pixel layer above all layers.
pub fn add_result(session: &mut StudioSession, label: &str, name: &str, f: &Frame, offset: (i32, i32)) -> u32 {
    let depth = if session.v5.deep.layers.is_empty() { BitDepth::U8 } else { session.bit_depth };
    let (pixels, deep) = layer_pixels(f, depth);
    session.push_history(label);
    let mut l = Layer::new_raster(0, name.as_bytes(), pixels.w, pixels.h, Rgba8::transparent());
    l.pixels = pixels;
    l.has_pixels = true;
    (l.offset_x, l.offset_y) = offset;
    let i = session.doc.add_layer(l);
    let id = session.doc.layers[i].id;
    if let Some(d) = deep {
        session.v5.deep.layers.insert(id, d);
    }
    id
}
