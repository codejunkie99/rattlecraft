//! Documents inside smart objects: copies and parts of a session.
//!
//! A smart object contains a complete document. This file is the only place that knows which
//! data of a session belongs to a layer, and which data uses document coordinates. When a
//! feature area gets new data of this type, add it to [`keep_layers`], [`translate`] and
//! [`adopt_layers`].

use std::collections::{HashMap, HashSet};

use super::geom::PixelRect;
use crate::io_policy::IoPolicy;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Document, Layer, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::Studio5State;

/// Largest number of documents inside each other.
pub const MAX_DEPTH: u32 = 10;

/// The data that a nested document gets from the document around it.
#[derive(Clone)]
pub struct Context {
    /// The file limits of the outer session. A nested document never reads or writes a file
    /// that the outer session cannot use.
    pub io: IoPolicy,
    pub depth: u32,
}

impl Context {
    pub fn of(session: &StudioSession) -> Self {
        Self { io: session.io.clone(), depth: session.v5.smart.depth }
    }

    pub fn check_depth(&self, levels: u32) -> Result<(), String> {
        if self.depth.saturating_add(levels) > MAX_DEPTH {
            return Err(format!("A smart object can contain other smart objects up to a depth of {MAX_DEPTH}"));
        }
        Ok(())
    }
}

/// Opens file bytes as a separate session.
pub fn open_bytes(name: &str, bytes: &[u8], ctx: &Context) -> Result<StudioSession, String> {
    ctx.check_depth(1)?;
    check_dimensions(name, bytes)?;
    let mut n = StudioSession::new_blank(name, 1, 1, Rgba8::transparent());
    n.io = ctx.io.clone();
    n.v5.smart.depth = ctx.depth + 1;
    // The status of files that are linked inside the content has no effect on its pixels.
    n.v5.smart.skip_link_check = true;
    n.open_bytes(name, bytes, None)?;
    n.v5.smart.depth = ctx.depth + 1;
    n.v5.smart.skip_link_check = false;
    n.path = None;
    Ok(n)
}

/// Refuses an image that is larger than a document before the decoder allocates memory.
fn check_dimensions(name: &str, bytes: &[u8]) -> Result<(), String> {
    use image::ImageFormat as F;
    let format = match file_type(name, bytes).as_str() {
        "png" => F::Png,
        "jpg" => F::Jpeg,
        "webp" => F::WebP,
        "bmp" => F::Bmp,
        "tga" => F::Tga,
        "gif" => F::Gif,
        "tif" => F::Tiff,
        "ico" => F::Ico,
        "qoi" => F::Qoi,
        "ppm" | "pnm" | "pgm" | "pbm" => F::Pnm,
        "hdr" => F::Hdr,
        _ => return Ok(()),
    };
    match image::ImageReader::with_format(std::io::Cursor::new(bytes), format).into_dimensions() {
        Ok((w, h)) if w > MAX_DIM || h > MAX_DIM => {
            Err(format!("{name} has {w} x {h} pixels. The limit is {MAX_DIM} x {MAX_DIM}."))
        }
        // The decoder reports a damaged file with a better message.
        _ => Ok(()),
    }
}

/// The type of a file as a lower-case extension. The content decides, then the name.
pub fn file_type(name: &str, bytes: &[u8]) -> String {
    let start = |m: &[u8]| bytes.starts_with(m);
    let known = if start(b"RCRF") {
        "rcraft"
    } else if start(b"8BPS\0\x02") {
        "psb"
    } else if start(b"8BPS") {
        "psd"
    } else if start(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if start(&[0xFF, 0xD8, 0xFF]) {
        "jpg"
    } else if start(b"GIF8") {
        "gif"
    } else if start(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "webp"
    } else if start(b"II*\0") || start(b"MM\0*") {
        "tif"
    } else if start(b"qoif") {
        "qoi"
    } else if start(b"%PDF") {
        "pdf"
    } else {
        ""
    };
    if !known.is_empty() {
        return known.into();
    }
    let ext = name.rsplit_once('.').map_or("", |p| p.1).to_ascii_lowercase();
    match ext.as_str() {
        "jpeg" | "jpe" => "jpg".into(),
        "tiff" => "tif".into(),
        _ if ext.is_empty() || ext.len() > 8 || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            if bytes.trim_ascii_start().starts_with(b"<svg") { "svg".into() } else { "bin".into() }
        }
        _ => ext,
    }
}

/// A file name from a layer name: no path separators, no control characters, limited length.
pub fn file_name(layer_name: &str, ext: &str) -> String {
    let clean: String = layer_name
        .chars()
        .map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c })
        .take(80)
        .collect();
    let clean = clean.trim().trim_matches('.').trim();
    format!("{}.{ext}", if clean.is_empty() { "Smart Object" } else { clean })
}

/// The pixels of a document as a smart object shows them.
pub fn flatten(s: &StudioSession) -> Surface {
    s.composite_output()
}

/// Copies the document of a session with all its data. The copy has no history and no
/// application state such as the clipboard or the presets.
pub fn copy_document(s: &StudioSession) -> StudioSession {
    let mut n = StudioSession::new_blank(s.title.clone(), 1, 1, Rgba8::transparent());
    n.doc = s.doc.clone_doc();
    n.path = s.path.clone();
    n.type_specs = s.type_specs.clone();
    copy_document_settings(s, &mut n);
    n.hdr_buffers = s.hdr_buffers.clone();
    n.smart_objects = s.smart_objects.clone();
    n.paths = s.paths.clone();
    n.active_path_idx = s.active_path_idx;
    n.variables = s.variables.clone();
    n.data_sets = s.data_sets.clone();
    n.active_data_set = s.active_data_set;
    n.curves_pts = s.curves_pts.clone();
    n.ext_styles = s.ext_styles.clone();
    n.vector_masks = s.vector_masks.clone();
    n.alpha_channels = s.alpha_channels.clone();
    n.web_slices = s.web_slices.clone();
    n.timeline = s.timeline.clone();
    n.scene_3d = s.scene_3d;
    n.v5 = s.v5.clone();
    n.v5.smart.edit = None;
    n
}

/// Color mode, bit depth and other settings that a nested document has in common with the
/// document around it.
fn copy_document_settings(s: &StudioSession, n: &mut StudioSession) {
    n.foreground = s.foreground;
    n.background = s.background;
    n.color_mode = s.color_mode;
    n.bit_depth = s.bit_depth;
    n.hdr_ev_stops = s.hdr_ev_stops;
    n.hdr_aces = s.hdr_aces;
    n.indexed_palette = s.indexed_palette.clone();
    n.proof_profile = s.proof_profile;
    n.io = s.io.clone();
}

/// Makes a document from some layers of a session. `ids` has all layers, also the layers in a
/// group. A layer whose group is not in `ids` goes to the top level. The layer ids stay the
/// same. `canvas` is the area of the new document in the coordinates of the old one.
pub fn extract_layers(s: &StudioSession, ids: &HashSet<u32>, canvas: PixelRect, title: &str) -> StudioSession {
    let mut n = StudioSession::new_blank(title, 1, 1, Rgba8::transparent());
    let mut doc = Document::new(1, 1, Rgba8::transparent());
    (doc.w, doc.h) = (s.doc.w, s.doc.h);
    (doc.ppi, doc.mode, doc.depth) = (s.doc.ppi, s.doc.mode, s.doc.depth);
    doc.next_layer_id = s.doc.next_layer_id;
    doc.layers = s.doc.layers.iter().filter(|l| ids.contains(&l.id)).map(|l| l.clone_layer(l.id)).collect();
    for l in &mut doc.layers {
        if !ids.contains(&l.parent_id) {
            l.parent_id = 0;
        }
    }
    doc.active_layer = doc.layers.len().saturating_sub(1);
    n.doc = doc;
    copy_document_settings(s, &mut n);
    n.type_specs = s.type_specs.clone();
    n.ext_styles = s.ext_styles.clone();
    n.vector_masks = s.vector_masks.clone();
    n.hdr_buffers = s.hdr_buffers.clone();
    // Data of the complete document, for example the timeline or the guides, stays outside.
    n.v5 = Studio5State {
        adjust: s.v5.adjust.clone(),
        color: s.v5.color.clone(),
        compositor: s.v5.compositor.clone(),
        deep: s.v5.deep.clone(),
        filters: s.v5.filters.clone(),
        scene3d: s.v5.scene3d.clone(),
        shader: s.v5.shader.clone(),
        smart: s.v5.smart.clone(),
        typography: s.v5.typography.clone(),
        vector: s.v5.vector.clone(),
        ..Studio5State::default()
    };
    n.v5.smart.edit = None;
    n.v5.smart.depth = s.v5.smart.depth + 1;
    keep_layers(&mut n, ids);
    translate(&mut n, -canvas.x, -canvas.y, canvas.w, canvas.h);
    n.timeline = crate::studio_pro4::TimelineState::from_doc(&n.doc);
    n.web_slices = crate::studio_pro3::default_web_slices(n.doc.w, n.doc.h);
    n
}

/// Removes the data of all layers that are not in `ids`.
fn keep_layers(n: &mut StudioSession, ids: &HashSet<u32>) {
    n.type_specs.retain(|id, _| ids.contains(id));
    n.ext_styles.retain(|id, _| ids.contains(id));
    n.vector_masks.retain(|id, _| ids.contains(id));
    n.hdr_buffers.retain(|id, _| ids.contains(id));
    n.smart_objects.retain(|id, _| ids.contains(id));
    n.v5.compositor.styles.retain(|id, _| ids.contains(id));
    n.v5.compositor.fills.retain(|id, _| ids.contains(id));
    n.v5.deep.layers.retain(|id, _| ids.contains(id));
    n.v5.smart.retain_layers(|id| ids.contains(&id));
}

/// Moves the content of a document by whole pixels and gives the canvas a new size.
pub fn translate(n: &mut StudioSession, dx: i32, dy: i32, w: u32, h: u32) {
    let (w, h) = (w.clamp(1, MAX_DIM), h.clamp(1, MAX_DIM));
    for l in &mut n.doc.layers {
        l.offset_x = l.offset_x.saturating_add(dx);
        l.offset_y = l.offset_y.saturating_add(dy);
        l.shape.x = l.shape.x.saturating_add(dx);
        l.shape.y = l.shape.y.saturating_add(dy);
        if l.has_mask {
            l.mask = move_mask(&l.mask, dx, dy, w, h);
        }
    }
    for g in &mut n.doc.guides {
        g.pos_px = g.pos_px.saturating_add(if g.horizontal { dy } else { dx });
    }
    if n.doc.has_selection {
        n.doc.has_selection = false;
        n.doc.selection = Mask8::new(1, 1, 0);
    }
    (n.doc.w, n.doc.h) = (w, h);
    for m in n.vector_masks.values_mut() {
        *m = move_mask(m, dx, dy, w, h);
    }
    for t in n.type_specs.values_mut() {
        t.x = t.x.saturating_add(dx);
        t.y = t.y.saturating_add(dy);
    }
    for o in n.v5.smart.objects.values_mut() {
        o.moved(dx, dy);
        if let Some(m) = o.filters.mask.as_mut().filter(|m| !m.linked) {
            // This mask does not follow the object, but it follows the document.
            m.x = m.x.saturating_add(dx);
            m.y = m.y.saturating_add(dy);
        }
    }
}

/// Moves a mask in document coordinates. The border values continue in the new area.
pub fn move_mask(m: &Mask8, dx: i32, dy: i32, w: u32, h: u32) -> Mask8 {
    let mut out = Mask8::new(w, h, 0);
    let (mw, mh) = (m.w as i64, m.h as i64);
    for (y, row) in out.data.chunks_exact_mut(w as usize).enumerate() {
        let sy = (y as i64 - dy as i64).clamp(0, mh - 1) as usize;
        let from = &m.data[sy * mw as usize..(sy + 1) * mw as usize];
        for (x, v) in row.iter_mut().enumerate() {
            *v = from[(x as i64 - dx as i64).clamp(0, mw - 1) as usize];
        }
    }
    out
}

/// Copies the layer data of `from` into `to`. `ids` gives the new id for each old id. The
/// caller adds the layers.
pub fn adopt_layers(to: &mut StudioSession, from: &StudioSession, ids: &HashMap<u32, u32>) {
    fn copy<T: Clone>(to: &mut HashMap<u32, T>, from: &HashMap<u32, T>, ids: &HashMap<u32, u32>) {
        for (old, new) in ids {
            match from.get(old) {
                Some(v) => to.insert(*new, v.clone()),
                None => to.remove(new),
            };
        }
    }
    copy(&mut to.type_specs, &from.type_specs, ids);
    copy(&mut to.ext_styles, &from.ext_styles, ids);
    copy(&mut to.vector_masks, &from.vector_masks, ids);
    copy(&mut to.hdr_buffers, &from.hdr_buffers, ids);
    copy(&mut to.v5.compositor.styles, &from.v5.compositor.styles, ids);
    copy(&mut to.v5.compositor.fills, &from.v5.compositor.fills, ids);
    copy(&mut to.v5.deep.layers, &from.v5.deep.layers, ids);
    to.v5.smart.adopt(&from.v5.smart, ids);
}

/// Exchanges the application state of two sessions: colors, presets, tool settings and the
/// clipboard. The documents stay where they are.
pub fn swap_application_state(a: &mut StudioSession, b: &mut StudioSession) {
    use std::mem::swap;
    swap(&mut a.clipboard, &mut b.clipboard);
    swap(&mut a.foreground, &mut b.foreground);
    swap(&mut a.background, &mut b.background);
    swap(&mut a.recording, &mut b.recording);
    swap(&mut a.recorded_actions, &mut b.recorded_actions);
    swap(&mut a.action_sets, &mut b.action_sets);
    swap(&mut a.active_action_idx, &mut b.active_action_idx);
    swap(&mut a.action_step_cursor, &mut b.action_step_cursor);
    swap(&mut a.swatches, &mut b.swatches);
    swap(&mut a.gradients, &mut b.gradients);
    swap(&mut a.patterns, &mut b.patterns);
    swap(&mut a.brushes, &mut b.brushes);
    swap(&mut a.plugins, &mut b.plugins);
    swap(&mut a.brush_dynamics, &mut b.brush_dynamics);
    swap(&mut a.mixer_reservoir, &mut b.mixer_reservoir);
    swap(&mut a.print_settings, &mut b.print_settings);
    swap(&mut a.copied_style, &mut b.copied_style);
    swap(&mut a.lut_preset, &mut b.lut_preset);
    swap(&mut a.symmetry_mode, &mut b.symmetry_mode);
    swap(&mut a.autosave_path, &mut b.autosave_path);
    swap(&mut a.shader_code, &mut b.shader_code);
    swap(&mut a.print_queue, &mut b.print_queue);
    swap(&mut a.pressure_curve, &mut b.pressure_curve);
    swap(&mut a.io, &mut b.io);
    // An area restores only its document state from a snapshot and keeps its settings.
    let (old_a, old_b) = (a.v5.clone(), b.v5.clone());
    a.v5.clone_from(&old_b);
    a.v5.restore_from(&old_a);
    b.v5.clone_from(&old_a);
    b.v5.restore_from(&old_b);
    // The smart object state has no settings. The link to the outer document stays with its
    // own document.
    a.v5.smart = old_a.smart;
    b.v5.smart = old_b.smart;
}

/// All layers inside the given layers, with the layers themselves.
pub fn with_children(doc: &Document, roots: &HashSet<u32>) -> HashSet<u32> {
    let mut all = roots.clone();
    // A pass for each level of groups. The number of layers limits the passes.
    for _ in 0..doc.layers.len() {
        let more: Vec<u32> =
            doc.layers.iter().filter(|l| all.contains(&l.parent_id) && !all.contains(&l.id)).map(|l| l.id).collect();
        if more.is_empty() {
            break;
        }
        all.extend(more);
    }
    all
}

/// The area of the pixels of a layer in document coordinates.
pub fn layer_rect(l: &Layer) -> PixelRect {
    PixelRect::new(l.offset_x, l.offset_y, l.pixels.w, l.pixels.h)
}

/// True for a layer that has its own pixels.
pub fn draws_pixels(l: &Layer) -> bool {
    l.has_pixels && !matches!(l.kind, LayerKind::Group | LayerKind::Adjustment | LayerKind::Fill)
}

pub fn layer_name(l: &Layer) -> String {
    String::from_utf8_lossy(&l.name).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_content_and_then_the_name_give_the_file_type() {
        assert_eq!(file_type("a.jpeg", b"\x89PNG\r\n\x1a\nrest"), "png");
        assert_eq!(file_type("a.JPEG", b""), "jpg");
        assert_eq!(file_type("Größe.TIFF", b"xx"), "tif");
        assert_eq!(file_type("logo", b"  <svg xmlns='x'/>"), "svg");
        assert_eq!(file_type("x.8é", b""), "bin");
        assert_eq!(file_type("x.p/../../y", b""), "bin");
        assert_eq!(file_type("f", b"8BPS\0\x02zz"), "psb");
        assert_eq!(file_type("f", b"8BPS\0\x01zz"), "psd");
        assert_eq!(file_type("f", b"RIFF"), "bin");
    }

    #[test]
    fn a_layer_name_gives_a_safe_file_name() {
        assert_eq!(file_name("Himmel: Süd/West", "rcraft"), "Himmel_ Süd_West.rcraft");
        assert_eq!(file_name("..", "png"), "Smart Object.png");
        assert_eq!(file_name("", "png"), "Smart Object.png");
        assert_eq!(file_name(&"x".repeat(500), "png").len(), 84);
    }

    #[test]
    fn a_moved_mask_continues_its_border() {
        let mut m = Mask8::new(3, 2, 10);
        m.set(2, 0, 200);
        m.set(0, 1, 90);
        let out = move_mask(&m, 1, -1, 5, 3);
        assert_eq!(out.data[..5], [90, 90, 10, 10, 10]);
        assert_eq!(out.data[10..], [90, 90, 10, 10, 10]);
        assert_eq!(move_mask(&m, -1, 1, 5, 3).data[..5], [10, 200, 200, 200, 200]);
        assert_eq!(move_mask(&m, i32::MAX, i32::MIN, 2, 1).data, [90, 90]);
    }

    #[test]
    fn a_group_brings_all_its_layers_and_a_loop_ends() {
        let mut doc = Document::new(4, 4, Rgba8::transparent());
        for (id, parent) in [(10, 0), (11, 10), (12, 11), (13, 0), (14, 15), (15, 14)] {
            let mut l = Layer::new_raster(id, b"x", 1, 1, Rgba8::transparent());
            l.parent_id = parent;
            doc.layers.push(l);
        }
        let get = |id| {
            let mut v: Vec<u32> = with_children(&doc, &HashSet::from([id])).into_iter().collect();
            v.sort();
            v
        };
        assert_eq!(get(10), [10, 11, 12]);
        assert_eq!(get(13), [13]);
        assert_eq!(get(14), [14, 15]);
    }
}
