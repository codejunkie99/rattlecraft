//! OpenRaster files: the layer tree, the pixels of each layer and the merged picture.
//!
//! OpenRaster stores groups, opacity, visibility, blend modes, offsets and flat pixels. It has
//! no layer effects, layer masks, live text or adjustment layers. The writer draws effects and
//! masks into the pixels of the layer and reports each conversion. An adjustment layer becomes
//! an empty layer with an extension attribute that only this program reads.
//!
//! Group masks use the operation `svg:dst-in` and clipped layers use `svg:src-atop` inside an
//! isolated stack, so other programs show the same picture. The reader converts these
//! operations back into masks and clipped layers.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rayon::prelude::*;

use super::Notes;
use super::png::{self, Effort};
use super::scale::{self, Kernel};
use super::xml::{self, Element};
use crate::rt_core::color::{BitDepth, BlendMode, Rgba8};
use crate::rt_core::doc::{AdjustmentParams, Document, Layer, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::deep::DeepBuffer;
use crate::studio5::{blend, compositor, zip};

pub const MIME: &str = "image/openraster";
/// The XML name space of the extension attributes.
const EXTENSION: &str = "urn:rattlecraft:ora:1";
/// The tree depth of the XML reader, with a margin for the nodes that the writer adds.
const MAX_GROUP_DEPTH: usize = 90;
/// The limit for the decoded pixels of all layers, and for all masks.
const MAX_PIXEL_BYTES: u64 = super::pictures::MAX_BYTES;
pub(super) const MAX_LAYERS: usize = 20_000;

/// OpenRaster and SVG operations. The first entry for a blend mode is the one to write.
const OPERATIONS: &[(&str, BlendMode)] = &[
    ("svg:src-over", BlendMode::Normal),
    ("svg:multiply", BlendMode::Multiply),
    ("svg:screen", BlendMode::Screen),
    ("svg:overlay", BlendMode::Overlay),
    ("svg:darken", BlendMode::Darken),
    ("svg:lighten", BlendMode::Lighten),
    ("svg:color-dodge", BlendMode::ColorDodge),
    ("svg:color-burn", BlendMode::ColorBurn),
    ("svg:hard-light", BlendMode::HardLight),
    ("svg:soft-light", BlendMode::SoftLight),
    ("svg:difference", BlendMode::Difference),
    ("svg:exclusion", BlendMode::Exclusion),
    ("svg:color", BlendMode::Color),
    ("svg:luminosity", BlendMode::Luminosity),
    ("svg:hue", BlendMode::Hue),
    ("svg:saturation", BlendMode::Saturation),
    ("svg:plus", BlendMode::LinearDodge),
    ("svg:color-burn", BlendMode::PaintNetColorBurn),
    ("svg:color-dodge", BlendMode::PaintNetColorDodge),
];

/// The operation for a blend mode. Krita reads its own names for modes that OpenRaster does
/// not define. Other programs use `svg:src-over` for a name that they do not know.
fn operation(mode: BlendMode) -> String {
    match OPERATIONS.iter().find(|o| o.1 == mode) {
        Some(o) => o.0.into(),
        None if mode == BlendMode::PassThrough => "svg:src-over".into(),
        None => format!("krita:{}", super::kra::mode_id(mode)),
    }
}

/// The result of an export.
pub struct Exported {
    pub bytes: Vec<u8>,
    pub layers: usize,
    pub groups: usize,
    pub notes: Vec<String>,
}

/// One layer with the layers inside it.
struct Branch<'a> {
    index: usize,
    layer: &'a Layer,
    /// From bottom to top.
    children: Vec<Branch<'a>>,
}

/// Builds the layer tree from the parent ids. A layer with an unknown parent goes to the root.
fn tree(doc: &Document) -> Result<Vec<Branch<'_>>, String> {
    let index_of: HashMap<u32, usize> = doc.layers.iter().enumerate().map(|(i, l)| (l.id, i)).collect();
    let parent = |i: usize| index_of.get(&doc.layers[i].parent_id).copied().filter(|&p| p != i && doc.layers[p].kind == LayerKind::Group);
    let mut inside: Vec<Vec<usize>> = vec![Vec::new(); doc.layers.len()];
    let mut root = Vec::new();
    for i in 0..doc.layers.len() {
        // Walk to the root. A chain that is longer than the layer list is a cycle.
        let mut depth = 0;
        let mut at = i;
        while let Some(p) = parent(at) {
            at = p;
            depth += 1;
            if depth > doc.layers.len() {
                break;
            }
        }
        match parent(i) {
            Some(p) if depth <= doc.layers.len() => {
                if depth > MAX_GROUP_DEPTH {
                    return Err(format!("OpenRaster export supports at most {MAX_GROUP_DEPTH} nested groups"));
                }
                inside[p].push(i);
            }
            _ => root.push(i),
        }
    }
    fn build<'a>(doc: &'a Document, items: &[usize], inside: &[Vec<usize>]) -> Vec<Branch<'a>> {
        items.iter().map(|&i| Branch { index: i, layer: &doc.layers[i], children: build(doc, &inside[i], inside) }).collect()
    }
    Ok(build(doc, &root, &inside))
}

/// The layer mask and the vector mask of a layer in one mask.
fn combined_mask<'a>(session: &'a StudioSession, layer: &'a Layer) -> Option<Cow<'a, Mask8>> {
    let pixel = (layer.has_mask && layer.flags.mask_enabled).then_some(&layer.mask);
    match (pixel, session.vector_masks.get(&layer.id)) {
        (None, None) => None,
        (Some(m), None) | (None, Some(m)) => Some(Cow::Borrowed(m)),
        (Some(a), Some(b)) => {
            let mut m = a.clone_mask();
            for y in 0..m.h {
                for x in 0..m.w {
                    m.set(x, y, mul(a.get(x, y), b.get(x, y)));
                }
            }
            Some(Cow::Owned(m))
        }
    }
}

fn mul(a: u8, b: u8) -> u8 {
    ((a as u32 * b as u32 + 127) / 255) as u8
}

fn has_effects(session: &StudioSession, layer: &Layer) -> bool {
    layer.effects.has_any()
        || session.ext_styles.get(&layer.id).is_some_and(|s| s.has_any())
        || session.v5.compositor.styles.get(&layer.id).is_some_and(|s| s.enabled)
}

/// A copy of the document with some of its layers and without a selection.
fn with_layers(doc: &Document, layers: Vec<Layer>) -> Document {
    Document {
        w: doc.w,
        h: doc.h,
        ppi: doc.ppi,
        mode: doc.mode,
        depth: doc.depth,
        next_layer_id: doc.next_layer_id,
        active_layer: 0,
        layers,
        has_selection: false,
        selection: Mask8::new(1, 1, 0),
        guides: Vec::new(),
    }
}

/// Draws one layer with its masks and effects on a transparent canvas. Blend mode, opacity
/// and visibility do not change the result.
pub(super) fn draw_layer(session: &StudioSession, layer: &Layer) -> Surface {
    let mut l = layer.clone_layer(layer.id);
    l.parent_id = 0;
    l.blend = BlendMode::Normal;
    l.opacity = 255;
    l.flags.visible = true;
    l.flags.clipped = false;
    compositor::composite_doc(session, &with_layers(&session.doc, vec![l]))
}

/// The shape that clips the layers above `base`: the alpha of its pixels with its masks. The
/// effects, the opacity and the fill opacity of the base do not change this shape.
pub(super) fn clip_shape(session: &StudioSession, base: &Layer) -> Mask8 {
    let doc = &session.doc;
    let mut out = Mask8::new(doc.w, doc.h, 0);
    let (s, x, y) = if base.kind == LayerKind::Group {
        (Cow::Owned(draw_group(session, base)), 0, 0)
    } else if matches!(base.kind, LayerKind::Shape | LayerKind::Fill) {
        // The new id has no effects and no vector mask in the session.
        let mut l = base.clone_layer(u32::MAX);
        l.effects = crate::rt_core::doc::LayerEffects::none();
        l.has_mask = false;
        l.fill_opacity = 255;
        (Cow::Owned(draw_layer(session, &l)), 0, 0)
    } else if base.has_pixels {
        (Cow::Borrowed(&base.pixels), base.offset_x, base.offset_y)
    } else {
        return out;
    };
    let mask = if base.kind == LayerKind::Group { None } else { combined_mask(session, base) };
    let w = out.w as usize;
    out.data.par_chunks_exact_mut(w).enumerate().for_each(|(row, line)| {
        let sy = row as i64 - y as i64;
        for (col, d) in line.iter_mut().enumerate() {
            let sx = col as i64 - x as i64;
            if sx >= 0 && sy >= 0 && sx < s.w as i64 && sy < s.h as i64 {
                let a = s.get_pixel(sx as u32, sy as u32).a;
                *d = mask.as_ref().map_or(a, |m| mul(a, m.get(col as u32, row as u32)));
            }
        }
    });
    out
}

/// Draws all layers of a group on a transparent canvas.
fn draw_group(session: &StudioSession, group: &Layer) -> Surface {
    let doc = &session.doc;
    let mut ids: HashSet<u32> = HashSet::from([group.id]);
    // A child can come before its parent in the list, so repeat until nothing changes.
    loop {
        let before = ids.len();
        ids.extend(doc.layers.iter().filter(|l| ids.contains(&l.parent_id)).map(|l| l.id).collect::<Vec<_>>());
        if ids.len() == before {
            break;
        }
    }
    let mut layers: Vec<Layer> = doc.layers.iter().filter(|l| ids.contains(&l.id)).map(|l| l.clone_layer(l.id)).collect();
    for l in layers.iter_mut().filter(|l| l.id == group.id) {
        l.parent_id = 0;
        l.blend = BlendMode::Normal;
        l.opacity = 255;
        l.flags.visible = true;
        l.flags.clipped = false;
    }
    compositor::composite_doc(session, &with_layers(doc, layers))
}

/// True if the writer draws the layer with the compositor instead of a copy of its pixels.
fn is_drawn(session: &StudioSession, layer: &Layer) -> bool {
    has_effects(session, layer) || matches!(layer.kind, LayerKind::Shape | LayerKind::Fill)
}

/// The pixels of one layer as a PNG file with its position.
struct Raster {
    x: i32,
    y: i32,
    png: Vec<u8>,
}

/// Encodes one layer. `base` is the clipping base of a layer that needs the base alpha in
/// its pixels.
fn raster(session: &StudioSession, layer: &Layer, base: Option<&Layer>, chunks: &[([u8; 4], Vec<u8>)]) -> Result<Raster, String> {
    let drawn = is_drawn(session, layer);
    let (mut x, mut y) = (layer.offset_x, layer.offset_y);
    let mut mask = if drawn { None } else { combined_mask(session, layer) };
    if let Some(base) = base {
        let mut m = clip_shape(session, base);
        if let Some(old) = &mask {
            for my in 0..m.h {
                for mx in 0..m.w {
                    m.set(mx, my, mul(m.get(mx, my), old.get(mx, my)));
                }
            }
        }
        mask = Some(Cow::Owned(m));
    }
    let deep = session.v5.deep.layer(layer.id).filter(|b| {
        !drawn
            && session.bit_depth != BitDepth::U8
            && layer.has_pixels
            && (b.w, b.h) == (layer.pixels.w, layer.pixels.h)
            && b.rgba.len() == layer.pixels.data.len()
    });
    if let Some(buffer) = deep {
        let linear = crate::studio5::deep::is_linear(session.bit_depth);
        let stride = buffer.w as usize * 4;
        let mut rows = vec![0u8; stride * 2 * buffer.h as usize];
        rows.par_chunks_exact_mut(stride * 2).zip(buffer.rgba.par_chunks_exact(stride)).enumerate().for_each(|(row, (dst, src))| {
            for (col, (d, p)) in dst.chunks_exact_mut(8).zip(src.chunks_exact(4)).enumerate() {
                for c in 0..3 {
                    let v = if linear { encode_srgb(p[c]) } else { p[c] };
                    d[c * 2..c * 2 + 2].copy_from_slice(&unit_to_u16(v).to_be_bytes());
                }
                let cover = mask.as_ref().map_or(255, |m| mask_at(m, col, row, x, y));
                d[6..8].copy_from_slice(&unit_to_u16(p[3] * cover as f32 / 255.0).to_be_bytes());
            }
        });
        let image = png::Image { chunks: chunks.to_vec(), ..png::Image::new(buffer.w, buffer.h, png::Color::Rgba, 16, &rows) };
        return Ok(Raster { x, y, png: image.encode(Effort::Normal)? });
    }
    let mut pixels = if drawn {
        let s = draw_layer(session, layer);
        let b = s.opaque_bounds();
        (x, y) = (b.x as i32, b.y as i32);
        Cow::Owned(if b.w == 0 || b.h == 0 { Surface::blank(1, 1) } else { s.crop(b) })
    } else if layer.has_pixels {
        Cow::Borrowed(&layer.pixels)
    } else {
        Cow::Owned(Surface::blank(1, 1))
    };
    if let Some(m) = &mask {
        let s = pixels.to_mut();
        let stride = s.w as usize * 4;
        s.data.par_chunks_exact_mut(stride).enumerate().for_each(|(row, line)| {
            for (col, p) in line.chunks_exact_mut(4).enumerate() {
                p[3] = mul(p[3], mask_at(m, col, row, x, y));
            }
        });
    }
    Ok(Raster { x, y, png: png::encode_surface(&pixels, Effort::Normal, chunks.to_vec())? })
}

fn mask_at(m: &Mask8, col: usize, row: usize, x: i32, y: i32) -> u8 {
    let (dx, dy) = (col as i64 + x as i64, row as i64 + y as i64);
    if dx < 0 || dy < 0 || dx >= m.w as i64 || dy >= m.h as i64 { 0 } else { m.get(dx as u32, dy as u32) }
}

pub(super) fn unit_to_u16(v: f32) -> u16 {
    // A NaN becomes 0.
    (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16
}

pub(super) fn encode_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn opacity_text(v: f32) -> String {
    let s = format!("{v:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

pub(super) fn layer_name(layer: &Layer) -> String {
    String::from_utf8_lossy(&layer.name).into_owned()
}

struct Exporter<'a> {
    session: &'a StudioSession,
    /// The base of each layer that has the shape of its base in its pixels.
    bases: Vec<Option<usize>>,
    rasters: Vec<Option<Raster>>,
    files: Vec<(String, Vec<u8>)>,
    notes: Notes,
    groups: usize,
    layers: usize,
}

impl Exporter<'_> {
    fn file(&mut self, png: Vec<u8>) -> String {
        let name = format!("data/layer{:03}.png", self.files.len());
        self.files.push((name.clone(), png));
        name
    }

    /// The fill opacity that is not part of the saved pixels.
    fn fill_opacity(&self, layer: &Layer) -> f32 {
        if layer.kind == LayerKind::Group || is_drawn(self.session, layer) { 1.0 } else { layer.fill_opacity as f32 / 255.0 }
    }

    /// Adds the attributes that layers and stacks have in common.
    fn common(&self, e: Element, layer: &Layer, blend_mode: BlendMode, opacity: f32) -> Element {
        let mut e = e.with("name", layer_name(layer)).with("composite-op", operation(blend_mode));
        if OPERATIONS.iter().find(|o| o.0 == operation(blend_mode)).is_some_and(|o| o.1 != blend_mode) && blend_mode != BlendMode::PassThrough {
            e.set_attr("rattlecraft:blend", blend::name(blend_mode));
        }
        e = e.with("opacity", opacity_text(opacity));
        e = e.with("visibility", if layer.flags.visible { "visible" } else { "hidden" });
        if layer.flags.locked_all || layer.flags.locked_pixels {
            e.set_attr("edit-locked", "true");
        }
        if self.session.doc.layers.get(self.session.active_layer_idx()).is_some_and(|l| std::ptr::eq(l, layer)) {
            e.set_attr("selected", "true");
        }
        e
    }

    /// Converts layers from bottom to top into elements from top to bottom.
    fn list(&mut self, items: &[Branch]) -> Vec<Element> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < items.len() {
            let clipped = items[i + 1..].iter().take_while(|b| b.layer.flags.clipped).count();
            if clipped == 0 || items[i].layer.flags.clipped {
                out.push(self.item(&items[i], false));
                i += 1;
                continue;
            }
            // A clipping group: the base gives its blend mode, opacity and visibility to an
            // isolated stack.
            let base = items[i].layer;
            let mut stack = Element::new("stack");
            for b in items[i + 1..=i + clipped].iter().rev() {
                let e = self.item(b, true);
                push(&mut stack, e);
            }
            let mut e = self.item(&items[i], false);
            let mode = if base.blend == BlendMode::PassThrough { BlendMode::Normal } else { base.blend };
            let mut outer = self.common(stack, base, mode, base.opacity as f32 / 255.0);
            outer.set_attr("isolation", "isolate");
            outer.set_attr("rattlecraft:clipping-group", "true");
            outer.attrs.retain(|(k, _)| k != "selected" && k != "edit-locked");
            for (k, v) in [("composite-op", "svg:src-over"), ("visibility", "visible")] {
                e.set_attr(k, v);
            }
            e.attrs.retain(|(k, _)| k != "rattlecraft:blend");
            // The stack has the opacity of the base. The fill opacity stays with the base.
            e.set_attr("opacity", opacity_text(self.fill_opacity(base)));
            push(&mut outer, e);
            out.push(outer);
            i += 1 + clipped;
        }
        out.reverse();
        out
    }

    fn item(&mut self, b: &Branch, in_clip: bool) -> Element {
        let layer = b.layer;
        if layer.kind == LayerKind::Group {
            return self.group(b, in_clip);
        }
        self.layers += 1;
        let r = self.rasters[b.index].take().unwrap_or(Raster { x: 0, y: 0, png: Vec::new() });
        let src = self.file(r.png);
        let opacity = layer.opacity as f32 / 255.0 * self.fill_opacity(layer);
        let mut e = Element::new("layer").with("src", src).with("x", r.x.to_string()).with("y", r.y.to_string());
        e = self.common(e, layer, layer.blend, opacity);
        if in_clip && layer.blend == BlendMode::Normal {
            e.set_attr("composite-op", "svg:src-atop");
        }
        if in_clip && self.bases[b.index].is_some() {
            e.set_attr("rattlecraft:clipped", "true");
            self.notes.add("A clipped layer has the shape of its base in its pixels");
        }
        match layer.kind {
            LayerKind::Adjustment => {
                e.set_attr("rattlecraft:adjustment", adjustment_text(layer.adjustment));
                self.notes.add("Other programs show an adjustment layer as an empty layer");
            }
            LayerKind::Text => self.notes.add("A text layer is saved as pixels"),
            LayerKind::Shape => self.notes.add("A shape layer is saved as pixels"),
            LayerKind::Fill => self.notes.add("A fill layer is saved as pixels"),
            LayerKind::SmartObject => self.notes.add("A smart object is saved as pixels"),
            LayerKind::Raster | LayerKind::Group => {}
        }
        if has_effects(self.session, layer) {
            self.notes.add("Layer effects are drawn into the pixels");
        }
        if combined_mask(self.session, layer).is_some() {
            self.notes.add("A layer mask is applied to the pixels");
        }
        e
    }

    fn group(&mut self, b: &Branch, in_clip: bool) -> Element {
        let layer = b.layer;
        self.groups += 1;
        let mask = combined_mask(self.session, layer).map(Cow::into_owned);
        let mut mode = layer.blend;
        let mut isolate = mode != BlendMode::PassThrough;
        if !isolate && (mask.is_some() || layer.opacity < 255 || in_clip) {
            isolate = true;
            mode = BlendMode::Normal;
            self.notes.add("A pass-through group with a mask, opacity or clipping is isolated");
        }
        let mut e = self.common(Element::new("stack"), layer, mode, layer.opacity as f32 / 255.0);
        e.set_attr("isolation", if isolate { "isolate" } else { "auto" });
        if in_clip && mode == BlendMode::Normal {
            e.set_attr("composite-op", "svg:src-atop");
        } else if in_clip {
            e.set_attr("rattlecraft:clipped", "true");
            self.notes.add("A clipped group with a blend mode is not clipped in other programs");
        }
        if has_effects(self.session, layer) {
            self.notes.add("The effects of a group are not saved");
        }
        if let Some(m) = mask {
            let rows: Vec<u8> = m.data.iter().flat_map(|&v| [255, v]).collect();
            if let Ok(png) = png::Image::new(m.w, m.h, png::Color::GrayAlpha, 8, &rows).encode(Effort::Normal) {
                let src = self.file(png);
                push(&mut e, Element::new("layer").with("src", src).with("name", "Mask").with("composite-op", "svg:dst-in"));
            }
        }
        for child in self.list(&b.children) {
            push(&mut e, child);
        }
        e
    }
}

fn push(parent: &mut Element, child: Element) {
    parent.children.push(xml::Node::Element(child));
}

/// Writes the complete document as an OpenRaster file.
pub fn export(session: &StudioSession) -> Result<Exported, String> {
    let doc = &session.doc;
    let branches = tree(doc)?;
    // OpenRaster can clip only with Normal, and it clips to the pixels with their effects. In
    // all other cases the clipped layer needs the shape of the base in its pixels.
    let mut bases: Vec<Option<usize>> = vec![None; doc.layers.len()];
    fn find_bases(session: &StudioSession, items: &[Branch], out: &mut [Option<usize>]) {
        let mut base: Option<&Branch> = None;
        for b in items {
            if !b.layer.flags.clipped {
                base = Some(b);
            } else {
                out[b.index] = base.filter(|a| b.layer.blend != BlendMode::Normal || has_effects(session, a.layer)).map(|a| a.index);
            }
            find_bases(session, &b.children, out);
        }
    }
    find_bases(session, &branches, &mut bases);
    let icc: Vec<([u8; 4], Vec<u8>)> = session.v5.color.document_profile.iter().map(|p| (*b"iCCP", png::icc_chunk(p))).collect();
    let rasters: Vec<Option<Raster>> = doc
        .layers
        .par_iter()
        .zip(&bases)
        .map(|(l, base)| match l.kind {
            LayerKind::Group => Ok(None),
            _ => raster(session, l, base.map(|b| &doc.layers[b]), &icc).map(Some),
        })
        .collect::<Result<_, String>>()?;
    let mut ex = Exporter { session, bases, rasters, files: Vec::new(), notes: Notes::default(), groups: 0, layers: 0 };
    let mut root = Element::new("stack");
    for e in ex.list(&branches) {
        push(&mut root, e);
    }
    let mut image = Element::new("image")
        .with("version", "0.0.3")
        .with("w", doc.w.to_string())
        .with("h", doc.h.to_string())
        .with("xres", doc.ppi.max(1).to_string())
        .with("yres", doc.ppi.max(1).to_string())
        .with("xmlns:rattlecraft", EXTENSION);
    push(&mut image, root);
    let mut stack = String::from("<?xml version='1.0' encoding='UTF-8'?>\n");
    image.write(&mut stack, Some(0));
    stack.push('\n');

    let merged = session.composite_output();
    let (tw, th) = scale::fit(merged.w, merged.h, 256);
    let thumbnail = png::encode_surface(&scale::resize(&merged, tw, th, Kernel::Lanczos), Effort::Normal, Vec::new())?;
    let merged = png::encode_surface(&merged, Effort::Normal, icc)?;
    // The PNG data is already compressed. The mimetype must be the first file and stored.
    let mut entries: Vec<(&str, &[u8], bool)> = vec![("mimetype", MIME.as_bytes(), true), ("stack.xml", stack.as_bytes(), false)];
    entries.extend(ex.files.iter().map(|(n, d)| (n.as_str(), d.as_slice(), true)));
    entries.push(("mergedimage.png", &merged, true));
    entries.push(("Thumbnails/thumbnail.png", &thumbnail, true));
    Ok(Exported { bytes: zip::write(&entries)?, layers: ex.layers, groups: ex.groups, notes: ex.notes.list() })
}

/// The parameters of an adjustment as text: a name and numbers.
fn adjustment_text(a: AdjustmentParams) -> String {
    use AdjustmentParams as A;
    let color = |c: Rgba8| [c.r as i64, c.g as i64, c.b as i64, c.a as i64];
    let (name, v): (&str, Vec<i64>) = match a {
        A::BrightnessContrast { brightness, contrast } => ("brightnessContrast", vec![brightness as i64, contrast as i64]),
        A::Levels { in_black, in_white, gamma_x100, out_black, out_white } => {
            ("levels", vec![in_black as i64, in_white as i64, gamma_x100 as i64, out_black as i64, out_white as i64])
        }
        A::Curves { shadows, midtones, highlights, black_pt, white_pt } => {
            ("curves", vec![shadows as i64, midtones as i64, highlights as i64, black_pt as i64, white_pt as i64])
        }
        A::Exposure { exposure_x100, offset_x1000, gamma_x100 } => ("exposure", vec![exposure_x100 as i64, offset_x1000 as i64, gamma_x100 as i64]),
        A::Vibrance { vibrance, saturation } => ("vibrance", vec![vibrance as i64, saturation as i64]),
        A::HueSaturation { hue, saturation, lightness, colorize } => {
            ("hueSaturation", vec![hue as i64, saturation as i64, lightness as i64, colorize as i64])
        }
        A::ColorBalance { shadows_r, shadows_g, shadows_b, mid_r, mid_g, mid_b, hi_r, hi_g, hi_b } => {
            ("colorBalance", [shadows_r, shadows_g, shadows_b, mid_r, mid_g, mid_b, hi_r, hi_g, hi_b].map(i64::from).to_vec())
        }
        A::BlackWhite { reds, yellows, greens, cyans, blues, magentas } => {
            ("blackWhite", [reds, yellows, greens, cyans, blues, magentas].map(i64::from).to_vec())
        }
        A::PhotoFilter { color: c, density } => ("photoFilter", [&color(c)[..], &[density as i64]].concat()),
        A::ChannelMixer { r_pct, g_pct, b_pct, mono } => ("channelMixer", vec![r_pct as i64, g_pct as i64, b_pct as i64, mono as i64]),
        A::Invert => ("invert", vec![]),
        A::Posterize { levels } => ("posterize", vec![levels as i64]),
        A::Threshold { level } => ("threshold", vec![level as i64]),
        A::GradientMap { dark, light } => ("gradientMap", [color(dark), color(light)].concat()),
        A::SelectiveColor { cyan, magenta, yellow, black } => ("selectiveColor", [cyan, magenta, yellow, black].map(i64::from).to_vec()),
        A::ColorLookup { warmth, contrast, fade } => ("colorLookup", vec![warmth as i64, contrast as i64, fade as i64]),
    };
    v.iter().fold(name.to_string(), |s, n| format!("{s} {n}"))
}

fn adjustment_from_text(s: &str) -> Option<AdjustmentParams> {
    use AdjustmentParams as A;
    let mut words = s.split_ascii_whitespace();
    let name = words.next()?;
    let v: Vec<i64> = words.map(|w| w.parse().ok()).collect::<Option<_>>()?;
    fn n<T: TryFrom<i64>>(v: &[i64], i: usize) -> Option<T> {
        T::try_from(*v.get(i)?).ok()
    }
    let color = |i: usize| Some(Rgba8::new(n(&v, i)?, n(&v, i + 1)?, n(&v, i + 2)?, n(&v, i + 3)?));
    Some(match name {
        "brightnessContrast" => A::BrightnessContrast { brightness: n(&v, 0)?, contrast: n(&v, 1)? },
        "levels" => A::Levels { in_black: n(&v, 0)?, in_white: n(&v, 1)?, gamma_x100: n(&v, 2)?, out_black: n(&v, 3)?, out_white: n(&v, 4)? },
        "curves" => A::Curves { shadows: n(&v, 0)?, midtones: n(&v, 1)?, highlights: n(&v, 2)?, black_pt: n(&v, 3)?, white_pt: n(&v, 4)? },
        "exposure" => A::Exposure { exposure_x100: n(&v, 0)?, offset_x1000: n(&v, 1)?, gamma_x100: n(&v, 2)? },
        "vibrance" => A::Vibrance { vibrance: n(&v, 0)?, saturation: n(&v, 1)? },
        "hueSaturation" => A::HueSaturation { hue: n(&v, 0)?, saturation: n(&v, 1)?, lightness: n(&v, 2)?, colorize: n::<u8>(&v, 3)? != 0 },
        "colorBalance" => A::ColorBalance {
            shadows_r: n(&v, 0)?,
            shadows_g: n(&v, 1)?,
            shadows_b: n(&v, 2)?,
            mid_r: n(&v, 3)?,
            mid_g: n(&v, 4)?,
            mid_b: n(&v, 5)?,
            hi_r: n(&v, 6)?,
            hi_g: n(&v, 7)?,
            hi_b: n(&v, 8)?,
        },
        "blackWhite" => {
            A::BlackWhite { reds: n(&v, 0)?, yellows: n(&v, 1)?, greens: n(&v, 2)?, cyans: n(&v, 3)?, blues: n(&v, 4)?, magentas: n(&v, 5)? }
        }
        "photoFilter" => A::PhotoFilter { color: color(0)?, density: n(&v, 4)? },
        "channelMixer" => A::ChannelMixer { r_pct: n(&v, 0)?, g_pct: n(&v, 1)?, b_pct: n(&v, 2)?, mono: n::<u8>(&v, 3)? != 0 },
        "invert" => A::Invert,
        "posterize" => A::Posterize { levels: n(&v, 0)? },
        "threshold" => A::Threshold { level: n(&v, 0)? },
        "gradientMap" => A::GradientMap { dark: color(0)?, light: color(4)? },
        "selectiveColor" => A::SelectiveColor { cyan: n(&v, 0)?, magenta: n(&v, 1)?, yellow: n(&v, 2)?, black: n(&v, 3)? },
        "colorLookup" => A::ColorLookup { warmth: n(&v, 0)?, contrast: n(&v, 1)?, fade: n(&v, 2)? },
        _ => return None,
    })
}

/// A document that a reader made, with the parts that belong to the session.
pub struct Imported {
    pub doc: Document,
    pub deep: Vec<(u32, DeepBuffer)>,
    pub icc: Option<Vec<u8>>,
    pub notes: Vec<String>,
}

/// One layer or group before it gets its id. The readers for other formats use it too.
pub(super) struct Node {
    pub layer: Layer,
    pub deep: Option<DeepBuffer>,
    /// From bottom to top. Only a group has children.
    pub children: Vec<Node>,
    /// The file marks this layer as the active layer.
    pub selected: bool,
    /// The layer is a clipped layer, and its alpha contains the alpha of the base.
    baked: bool,
}

impl Node {
    fn new(layer: Layer) -> Self {
        Self { layer, deep: None, children: Vec::new(), selected: false, baked: false }
    }

    pub fn layer(name: &str, pixels: Surface) -> Self {
        let mut layer = Layer::new_raster(0, name.as_bytes(), 1, 1, Rgba8::transparent());
        layer.pixels = pixels;
        Self::new(layer)
    }

    /// An isolated group.
    pub fn group(name: &str, children: Vec<Node>) -> Self {
        let mut layer = Layer::new_raster(0, name.as_bytes(), 1, 1, Rgba8::transparent());
        layer.kind = LayerKind::Group;
        layer.has_pixels = false;
        Self { children, ..Self::new(layer) }
    }
}

/// Puts nodes into a document. Each group comes after its children. Returns the document and
/// the high-precision pixels by layer id.
pub(super) fn assemble(w: u32, h: u32, ppi: u32, nodes: Vec<Node>) -> (Document, Vec<(u32, DeepBuffer)>) {
    fn add(doc: &mut Document, deep: &mut Vec<(u32, DeepBuffer)>, active: &mut Option<u32>, nodes: Vec<Node>, parent: u32) {
        for mut n in nodes {
            let id = doc.next_layer_id;
            doc.next_layer_id += 1;
            n.layer.id = id;
            n.layer.parent_id = parent;
            add(doc, deep, active, std::mem::take(&mut n.children), id);
            if n.selected {
                *active = Some(id);
            }
            if let Some(b) = n.deep {
                deep.push((id, b));
            }
            doc.layers.push(n.layer);
        }
    }
    let mut doc = Document::new(1, 1, Rgba8::transparent());
    (doc.w, doc.h) = (w.clamp(1, MAX_DIM), h.clamp(1, MAX_DIM));
    doc.ppi = ppi.clamp(1, 30_000);
    doc.layers.clear();
    doc.next_layer_id = 1;
    let (mut deep, mut active) = (Vec::new(), None);
    add(&mut doc, &mut deep, &mut active, nodes, 0);
    if doc.layers.is_empty() {
        doc.layers.push(Layer::new_raster(1, b"Background", doc.w, doc.h, Rgba8::transparent()));
        doc.next_layer_id = 2;
    }
    let last = doc.layers.len() - 1;
    doc.active_layer = active.and_then(|id| doc.find_layer_index(id)).unwrap_or(last);
    if !deep.is_empty() {
        doc.depth = BitDepth::U16;
    }
    (doc, deep)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Operation {
    Blend(BlendMode),
    SourceAtop,
    DestinationIn,
    DestinationOut,
    DestinationAtop,
}

fn parse_operation(e: &Element, notes: &mut Notes) -> Operation {
    let op = e.attr("composite-op").unwrap_or("svg:src-over");
    if let Some(mode) = e.attr("rattlecraft:blend").and_then(blend::from_name).filter(|&m| operation(m) == op) {
        return Operation::Blend(mode);
    }
    match op {
        "svg:src-atop" => Operation::SourceAtop,
        "svg:dst-in" => Operation::DestinationIn,
        "svg:dst-out" => Operation::DestinationOut,
        "svg:dst-atop" => Operation::DestinationAtop,
        _ => {
            let known = OPERATIONS.iter().find(|o| o.0 == op).map(|o| o.1);
            let mode = known.or_else(|| super::kra::mode_from_name(op.rsplit(':').next().unwrap_or(op)));
            Operation::Blend(mode.unwrap_or_else(|| {
                notes.add(format!("The operation {op:?} is not known. The layer uses Normal"));
                BlendMode::Normal
            }))
        }
    }
}

fn number(e: &Element, key: &str) -> Option<f64> {
    e.attr(key).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite())
}

/// A decoded picture and the number of layers that still need it.
struct Picture {
    data: png::Decoded,
    uses: usize,
}

struct Importer {
    w: u32,
    h: u32,
    pictures: HashMap<String, Picture>,
    notes: Notes,
    /// The bytes that the reader can still use for masks.
    budget: u64,
}

impl Importer {
    /// Reads the children of a stack. The file has them from top to bottom. Returns the nodes
    /// from bottom to top and the mask for the complete stack.
    fn stack(&mut self, e: &Element, x: i64, y: i64, isolated: bool) -> Result<(Vec<Node>, Option<Mask8>), String> {
        let mut nodes: Vec<Node> = Vec::new();
        let items: Vec<&Element> = e.elements().filter(|c| matches!(c.local(), "layer" | "stack")).collect();
        for (i, item) in items.iter().enumerate().rev() {
            let mut op = parse_operation(item, &mut self.notes);
            let node = self.item(item, x, y, op != Operation::Blend(BlendMode::Normal))?;
            if let (Some("true"), Operation::Blend(mode)) = (item.attr("rattlecraft:clipping-group"), op) {
                if can_unwrap(&node) {
                    nodes.extend(self.unwrap_clipping_group(node, mode)?);
                    continue;
                }
            }
            if !node.layer.flags.visible && !matches!(op, Operation::Blend(_) | Operation::SourceAtop) {
                self.notes.add("A hidden layer with a compositing operation uses Normal");
                op = Operation::Blend(BlendMode::Normal);
            }
            let has_target = !nodes.is_empty();
            self.add(&mut nodes, node, op)?;
            // A mask on top of an isolated stack belongs to the stack.
            if i == 0 && isolated && has_target && op == Operation::DestinationIn {
                if let Some(mut wrapper) = nodes.pop() {
                    let mask = std::mem::replace(&mut wrapper.layer.mask, Mask8::new(1, 1, 255));
                    return Ok((wrapper.children, Some(mask)));
                }
            }
        }
        Ok((nodes, None))
    }

    fn add(&mut self, nodes: &mut Vec<Node>, mut node: Node, op: Operation) -> Result<(), String> {
        let wrap = |nodes: &mut Vec<Node>| Node::group("Group", std::mem::take(nodes));
        match op {
            Operation::Blend(mode) => {
                // `item` sets the mode of a pass-through group.
                if node.layer.kind != LayerKind::Group || mode != BlendMode::Normal {
                    node.layer.blend = mode;
                }
                nodes.push(node);
            }
            _ if nodes.is_empty() => {
                self.notes.add("A compositing operation without a layer below it has no effect");
                nodes.push(node);
            }
            Operation::SourceAtop => {
                // The operation uses all layers below. Clipping uses one layer, so collect them.
                if nodes[0].layer.flags.clipped || nodes[1..].iter().any(|n| !n.layer.flags.clipped) {
                    let group = wrap(nodes);
                    nodes.push(group);
                }
                node.layer.flags.clipped = true;
                nodes.push(node);
            }
            Operation::DestinationIn | Operation::DestinationOut => {
                let mut mask = self.coverage(&node)?;
                if op == Operation::DestinationOut {
                    mask.invert();
                }
                let mut group = wrap(nodes);
                group.layer.has_mask = true;
                group.layer.mask = mask;
                nodes.push(group);
            }
            Operation::DestinationAtop => {
                let mut group = wrap(nodes);
                group.layer.flags.clipped = true;
                nodes.push(node);
                nodes.push(group);
            }
        }
        Ok(())
    }

    /// Reads one layer or stack. `operation` is true if its composite operation is not Normal.
    fn item(&mut self, e: &Element, x: i64, y: i64, operation: bool) -> Result<Node, String> {
        let is_stack = e.local() == "stack";
        let name = e.attr("name").unwrap_or(if is_stack { "Group" } else { "Layer" });
        let (x, y) = (x.saturating_add(number(e, "x").unwrap_or(0.0) as i64), y.saturating_add(number(e, "y").unwrap_or(0.0) as i64));
        let opacity = (number(e, "opacity").unwrap_or(1.0).clamp(0.0, 1.0) * 255.0).round() as u8;
        let mut node = if is_stack {
            let isolated = operation || opacity < 255 || e.attr("isolation") == Some("isolate");
            let (children, mask) = self.stack(e, x, y, isolated)?;
            let mut n = Node::group(name, children);
            if !isolated {
                n.layer.blend = BlendMode::PassThrough;
            }
            if let Some(m) = mask {
                n.layer.has_mask = true;
                n.layer.mask = m;
            }
            n
        } else if let Some(a) = e.attr("rattlecraft:adjustment").and_then(adjustment_from_text) {
            Node::new(Layer::new_adjustment(0, name.as_bytes(), a))
        } else {
            let picture = self.take_picture(e.attr("src").unwrap_or(""));
            let deep = picture.as_ref().and_then(|p| p.deep.as_ref()).map(|v| v.par_iter().map(|&v| v as f32 / 65535.0).collect());
            let mut n = Node::layer(name, picture.map_or_else(|| Surface::blank(1, 1), |p| p.surface));
            n.deep = deep.map(|rgba| DeepBuffer { w: n.layer.pixels.w, h: n.layer.pixels.h, rgba: Arc::new(rgba) });
            // The limit keeps later sums of offsets and sizes inside 32 bits.
            let limit = 1 << 28;
            (n.layer.offset_x, n.layer.offset_y) = (x.clamp(-limit, limit) as i32, y.clamp(-limit, limit) as i32);
            n
        };
        node.layer.opacity = opacity;
        node.layer.flags.visible = e.attr("visibility") != Some("hidden");
        node.layer.flags.locked_all = e.attr("edit-locked") == Some("true");
        node.selected = e.attr("selected") == Some("true");
        node.baked = e.attr("rattlecraft:clipped") == Some("true");
        Ok(node)
    }

    /// The picture for one layer. The last layer that uses a picture gets it without a copy.
    fn take_picture(&mut self, src: &str) -> Option<png::Decoded> {
        let p = self.pictures.get_mut(src)?;
        p.uses = p.uses.saturating_sub(1);
        if p.uses > 0 {
            return Some(png::Decoded { surface: p.data.surface.clone_surface(), deep: p.data.deep.clone(), icc: None });
        }
        self.pictures.remove(src).map(|p| p.data)
    }

    /// Converts the stack that the writer made for a clipping group back into the base layer
    /// and its clipped layers.
    fn unwrap_clipping_group(&mut self, node: Node, mode: BlendMode) -> Result<Vec<Node>, String> {
        let Node { layer: outer, children: mut nodes, .. } = node;
        if nodes[1..].iter().any(|n| n.baked && n.layer.has_pixels) {
            let inner = std::mem::replace(&mut nodes[0].layer.opacity, 255);
            let base = self.coverage(&nodes[0])?;
            nodes[0].layer.opacity = inner;
            // Remove the base alpha, because the clipping applies it again.
            for n in nodes[1..].iter_mut().filter(|n| n.baked && n.layer.has_pixels) {
                let (x, y) = (n.layer.offset_x, n.layer.offset_y);
                let stride = n.layer.pixels.w as usize * 4;
                n.layer.pixels.data.par_chunks_exact_mut(stride).enumerate().for_each(|(row, line)| {
                    for (col, p) in line.chunks_exact_mut(4).enumerate() {
                        let a = mask_at(&base, col, row, x, y) as u32;
                        if a > 0 {
                            p[3] = ((p[3] as u32 * 255 + a / 2) / a).min(255) as u8;
                        }
                    }
                });
                // The high-precision copy has the old alpha.
                n.deep = None;
            }
        }
        nodes[1..].iter_mut().for_each(|n| n.layer.flags.clipped = true);
        let base = &mut nodes[0].layer;
        if base.kind != LayerKind::Group {
            base.fill_opacity = base.opacity;
        }
        base.opacity = outer.opacity;
        if base.kind != LayerKind::Group || mode != BlendMode::Normal || base.blend != BlendMode::PassThrough {
            base.blend = mode;
        }
        base.flags.visible = outer.flags.visible;
        Ok(nodes)
    }

    /// The alpha of a node in document coordinates. For a group this is the alpha of its
    /// layers on top of each other.
    fn coverage(&mut self, node: &Node) -> Result<Mask8, String> {
        let size = self.w as u64 * self.h as u64;
        self.budget = self.budget.checked_sub(size).ok_or("The OpenRaster file has too many masks")?;
        let mut out = Mask8::new(self.w, self.h, 0);
        if node.layer.kind == LayerKind::Group {
            for child in node.children.iter().filter(|c| c.layer.flags.visible) {
                let m = self.coverage(child)?;
                for (d, &s) in out.data.iter_mut().zip(&m.data) {
                    *d += mul(s, 255 - *d);
                }
            }
        } else if node.layer.has_pixels {
            let l = &node.layer;
            let w = self.w as usize;
            out.data.par_chunks_exact_mut(w).enumerate().for_each(|(row, line)| {
                let y = row as i64 - l.offset_y as i64;
                for (col, d) in line.iter_mut().enumerate() {
                    let x = col as i64 - l.offset_x as i64;
                    if x >= 0 && y >= 0 && x < l.pixels.w as i64 && y < l.pixels.h as i64 {
                        *d = l.pixels.get_pixel(x as u32, y as u32).a;
                    }
                }
            });
        }
        let l = &node.layer;
        for (i, d) in out.data.iter_mut().enumerate() {
            *d = mul(*d, l.opacity);
            if l.has_mask {
                *d = mul(*d, l.mask.get(i as u32 % self.w, i as u32 / self.w));
            }
        }
        Ok(out)
    }
}

/// True if a stack still has the structure that the writer makes for a clipping group.
fn can_unwrap(n: &Node) -> bool {
    n.layer.kind == LayerKind::Group
        && !n.layer.has_mask
        && n.children.len() > 1
        && !n.children[0].layer.flags.clipped
        && n.children[1..].iter().all(|c| c.layer.flags.clipped || c.baked)
}

/// The media type of a ZIP file.
pub fn mimetype(bytes: &[u8]) -> Option<String> {
    if !bytes.starts_with(b"PK\x03\x04") {
        return None;
    }
    let data = zip::Archive::open(bytes).ok()?.read_limited("mimetype", 128).ok()?;
    Some(String::from_utf8_lossy(&data).trim().to_string())
}

pub fn is_ora(name: &str, bytes: &[u8]) -> bool {
    match mimetype(bytes) {
        Some(m) => m == MIME,
        None => bytes.starts_with(b"PK\x03\x04") && name.to_ascii_lowercase().ends_with(".ora"),
    }
}

/// Reads an OpenRaster file.
pub fn import(bytes: &[u8]) -> Result<Imported, String> {
    let archive = zip::Archive::open(bytes)?;
    let stack = archive.read_limited("stack.xml", xml::MAX_BYTES as u64).map_err(|e| format!("The OpenRaster file has no valid layer list: {e}"))?;
    let image = xml::parse(&stack).map_err(|e| format!("The OpenRaster layer list is damaged: {e}"))?;
    if image.local() != "image" {
        return Err("The OpenRaster layer list has no image element".into());
    }
    let side = |key: &str| number(&image, key).filter(|v| (1.0..=MAX_DIM as f64).contains(v)).map(|v| v as u32);
    let (Some(w), Some(h)) = (side("w"), side("h")) else {
        return Err(format!("The OpenRaster picture must have sides from 1 to {MAX_DIM} pixels"));
    };
    let mut notes = Notes::default();

    // Find all pictures and check their sizes before the first large allocation.
    fn collect<'a>(e: &'a Element, out: &mut Vec<&'a str>) {
        for c in e.elements() {
            match c.local() {
                "stack" => collect(c, out),
                "layer" if c.attr("rattlecraft:adjustment").and_then(adjustment_from_text).is_none() => out.push(c.attr("src").unwrap_or("")),
                _ => {}
            }
        }
    }
    let mut sources = Vec::new();
    collect(&image, &mut sources);
    if sources.len() > MAX_LAYERS {
        return Err(format!("The OpenRaster file has more than {MAX_LAYERS} layers"));
    }
    let mut files: HashMap<&str, (Vec<u8>, usize)> = HashMap::new();
    let mut total = 0u64;
    for &src in &sources {
        if src.is_empty() {
            notes.add("A layer without a picture is empty");
            continue;
        }
        if !files.contains_key(src) {
            let path = src.trim_start_matches("./").trim_start_matches('/');
            if !archive.has(path) {
                return Err(format!("The OpenRaster file has no picture {src:?}"));
            }
            let data = archive.read_limited(path, 1 << 30)?;
            if png::dimensions(&data).is_none() {
                notes.add(format!("The layer source {src:?} is not a PNG file. The layer is empty"));
            }
            files.insert(src, (data, 0));
        }
        if let Some((data, uses)) = files.get_mut(src) {
            *uses += 1;
            if let Some((pw, ph)) = png::dimensions(data) {
                total = total.saturating_add(pw as u64 * ph as u64 * 4);
            }
        }
        if total > MAX_PIXEL_BYTES {
            return Err(format!("The layers of the OpenRaster file need more than {} MB", MAX_PIXEL_BYTES >> 20));
        }
    }
    let pictures = files
        .into_par_iter()
        .filter(|(_, (data, _))| png::dimensions(data).is_some())
        .map(|(src, (data, uses))| {
            let data = png::decode(&data).map_err(|e| format!("{src}: {e}"))?;
            Ok((src.to_string(), Picture { data, uses }))
        })
        .collect::<Result<HashMap<_, _>, String>>()?;
    // The specification has one color space for the complete file.
    let icc = sources.iter().find_map(|s| pictures.get(*s)?.data.icc.clone());

    let mut im = Importer { w, h, pictures, notes, budget: MAX_PIXEL_BYTES };
    let mut nodes = Vec::new();
    // The root element has one stack. Accept more than one and put them on top of each other.
    for e in image.elements().filter(|e| e.local() == "stack").collect::<Vec<_>>().into_iter().rev() {
        let (dx, dy) = (number(e, "x").unwrap_or(0.0) as i64, number(e, "y").unwrap_or(0.0) as i64);
        nodes.extend(im.stack(e, dx, dy, false)?.0);
    }
    let ppi = number(&image, "xres").map_or(72, |v| v.clamp(1.0, 30_000.0).round() as u32);
    let (doc, deep) = assemble(w, h, ppi, nodes);
    Ok(Imported { doc, deep, icc, notes: im.notes.list() })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde_json::json;

    /// A small compositor with groups, isolation, masks and clipping. It follows the
    /// OpenRaster specification, and it is independent of the compositor of the engine. The
    /// result has premultiplied colors.
    pub fn render(doc: &Document) -> Vec<[f32; 4]> {
        fn over(dst: &mut [f32; 4], c: [f32; 3], a: f32, mode: BlendMode) {
            // Premultiplied result, W3C compositing formula with two blend functions.
            let ab = dst[3];
            for i in 0..3 {
                let cb = if ab > 0.0 { dst[i] / ab } else { 0.0 };
                let b = if mode == BlendMode::Multiply { cb * c[i] } else { c[i] };
                dst[i] = (1.0 - a) * dst[i] + a * ((1.0 - ab) * c[i] + ab * b);
            }
            dst[3] = a + ab - a * ab;
        }
        fn list(doc: &Document, parent: u32, out: &mut [[f32; 4]]) {
            let (w, h) = (doc.w as usize, doc.h as usize);
            // The alpha of the current clipping base.
            let mut base: Vec<f32> = vec![0.0; w * h];
            for l in doc.layers.iter().filter(|l| l.parent_id == parent) {
                let mut own = vec![[0f32; 4]; w * h];
                if l.kind == LayerKind::Group {
                    if l.blend == BlendMode::PassThrough && l.flags.visible {
                        list(doc, l.id, out);
                        continue;
                    }
                    list(doc, l.id, &mut own);
                } else if l.has_pixels {
                    for y in 0..h {
                        for x in 0..w {
                            let (sx, sy) = (x as i32 - l.offset_x, y as i32 - l.offset_y);
                            if sx >= 0 && sy >= 0 && (sx as u32) < l.pixels.w && (sy as u32) < l.pixels.h {
                                let p = l.pixels.get_pixel(sx as u32, sy as u32);
                                let a = p.a as f32 / 255.0;
                                own[y * w + x] = [p.r as f32 / 255.0 * a, p.g as f32 / 255.0 * a, p.b as f32 / 255.0 * a, a];
                            }
                        }
                    }
                }
                for (i, p) in own.iter_mut().enumerate() {
                    if l.has_mask {
                        let m = l.mask.get((i % w) as u32, (i / w) as u32) as f32 / 255.0;
                        p.iter_mut().for_each(|v| *v *= m);
                    }
                }
                if !l.flags.clipped {
                    base = own.iter().map(|p| if l.flags.visible { p[3] } else { 0.0 }).collect();
                }
                if !l.flags.visible {
                    continue;
                }
                for (i, p) in own.iter().enumerate().filter(|(_, p)| p[3] > 0.0) {
                    let c = [p[0] / p[3], p[1] / p[3], p[2] / p[3]];
                    let mut a = p[3] * l.opacity as f32 / 255.0 * l.fill_opacity as f32 / 255.0;
                    if l.flags.clipped {
                        // Atop: the alpha of the base does not change.
                        a *= (base[i] > 0.0) as u8 as f32;
                        let d = &mut out[i];
                        let ab = d[3];
                        for k in 0..3 {
                            let cb = if ab > 0.0 { d[k] / ab } else { 0.0 };
                            let b = if l.blend == BlendMode::Multiply { cb * c[k] } else { c[k] };
                            d[k] = a * ab * b + (1.0 - a) * d[k];
                        }
                    } else {
                        over(&mut out[i], c, a, l.blend);
                    }
                }
            }
        }
        let mut out = vec![[0.0; 4]; doc.w as usize * doc.h as usize];
        list(doc, 0, &mut out);
        out
    }

    fn assert_same(a: &[[f32; 4]], b: &[[f32; 4]], what: &str) {
        for (i, (p, q)) in a.iter().zip(b).enumerate() {
            for c in 0..4 {
                assert!((p[c] - q[c]).abs() < 0.013, "{what}: pixel {i}: {p:?} and {q:?}");
            }
        }
    }

    /// Pixels with all alpha values and different colors.
    fn picture(w: u32, h: u32, seed: u32) -> Surface {
        let mut s = Surface::blank(w, h);
        let mut x = seed.wrapping_mul(0x9e37_79b9) | 1;
        for p in s.data.chunks_exact_mut(4) {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            p.copy_from_slice(&x.to_le_bytes());
            p[3] = [0, 64, 128, 255][(x >> 13) as usize % 4];
        }
        s
    }

    fn png_of(s: &Surface) -> Vec<u8> {
        png::encode_surface(s, Effort::Fast, Vec::new()).unwrap()
    }

    fn archive(stack: &str, files: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut e: Vec<(&str, &[u8], bool)> = vec![("mimetype", MIME.as_bytes(), true), ("stack.xml", stack.as_bytes(), false)];
        e.extend(files.iter().map(|(n, d)| (*n, d.as_slice(), true)));
        zip::write(&e).unwrap()
    }

    fn layers(doc: &Document) -> Vec<(String, u32, u8, BlendMode, bool, bool)> {
        doc.layers.iter().map(|l| (layer_name(l), l.parent_id, l.opacity, l.blend, l.flags.visible, l.flags.clipped)).collect()
    }

    const NAMES: &[&str] = &["<>&\"'", "a/b\\c", "😀 emoji 👩‍👩‍👧", "line\nbreak\ttab", "ünïcödé 漢字", "]]>", " spaces ", ""];

    fn sample() -> StudioSession {
        let mut s = StudioSession::new_blank("t", 40, 30, Rgba8::new(200, 190, 180, 255));
        s.doc.ppi = 300;
        let add = |s: &mut StudioSession, name: &str, parent: u32, f: &dyn Fn(&mut Layer)| {
            let i = s.doc.layers.len() as u32;
            let mut l = Layer::new_raster(0, name.as_bytes(), 1, 1, Rgba8::transparent());
            l.pixels = picture(20 + i, 17, i);
            (l.offset_x, l.offset_y) = (i as i32 * 3 - 7, 5 - i as i32);
            f(&mut l);
            let i = s.doc.add_layer(l);
            s.doc.layers[i].parent_id = parent;
            s.doc.layers[i].id
        };
        let group = |l: &mut Layer| {
            l.kind = LayerKind::Group;
            l.has_pixels = false;
        };
        add(&mut s, NAMES[0], 0, &|l| l.opacity = 77);
        add(&mut s, NAMES[1], 0, &|l| l.blend = BlendMode::Multiply);
        // Two nested groups: the group layers come after their children.
        let inner = add(&mut s, NAMES[2], 0, &|l| {
            group(l);
            l.blend = BlendMode::PassThrough;
        });
        let outer = add(&mut s, NAMES[3], 0, &|l| {
            group(l);
            l.opacity = 200;
        });
        s.doc.layers[3].parent_id = outer;
        add(&mut s, NAMES[4], inner, &|l| l.flags.visible = false);
        add(&mut s, NAMES[5], inner, &|l| l.flags.locked_all = true);
        add(&mut s, NAMES[6], outer, &|_| {});
        s.doc.active_layer = 5;
        s
    }

    #[test]
    fn a_document_survives_export_and_import() {
        let s = sample();
        let out = export(&s).unwrap();
        assert_eq!((out.layers, out.groups, out.notes.len()), (6, 2, 0), "{:?}", out.notes);
        let back = import(&out.bytes).unwrap();
        assert_eq!((back.doc.w, back.doc.h, back.doc.ppi), (40, 30, 300));
        assert!(back.notes.is_empty() && back.deep.is_empty() && back.icc.is_none());
        assert_same(&render(&s.doc), &render(&back.doc), "the picture");
        // The names, the order inside each group and all attributes are the same.
        let find = |doc: &Document, name: &str| doc.layers.iter().find(|l| l.name == name.as_bytes()).unwrap().clone();
        for l in &s.doc.layers {
            let b = back.doc.layers.iter().find(|b| b.name == l.name).unwrap();
            assert_eq!(
                (b.kind, b.opacity, b.blend, b.flags.visible, b.flags.locked_all),
                (l.kind, l.opacity, l.blend, l.flags.visible, l.flags.locked_all)
            );
            assert_eq!((b.offset_x, b.offset_y), if l.kind == LayerKind::Group { (0, 0) } else { (l.offset_x, l.offset_y) });
            if l.has_pixels {
                assert_eq!((b.pixels.w, b.pixels.h, &b.pixels.data), (l.pixels.w, l.pixels.h, &l.pixels.data));
            }
        }
        assert_eq!(find(&back.doc, NAMES[2]).parent_id, find(&back.doc, NAMES[3]).id);
        assert_eq!(back.doc.layers[back.doc.active_layer].name, s.doc.layers[5].name);
        // A second export gives the same bytes.
        let mut again = StudioSession::new_blank("t", 1, 1, Rgba8::black());
        again.open_bytes("x.ora", &out.bytes, None).unwrap();
        assert_eq!(again.doc.layers.len(), s.doc.layers.len());
        assert!(export(&again).unwrap().bytes == export(&again).unwrap().bytes);
    }

    #[test]
    fn the_archive_follows_the_specification() {
        let mut s = sample();
        s.doc.w = 640;
        let out = export(&s).unwrap();
        assert_eq!(&out.bytes[30..38], b"mimetype");
        assert_eq!(&out.bytes[38..54], MIME.as_bytes(), "the type is stored at a fixed position");
        let a = zip::Archive::open(&out.bytes).unwrap();
        let merged = png::decode(&a.read_limited("mergedimage.png", 1 << 30).unwrap()).unwrap().surface;
        assert_eq!(merged.data, s.composite_output().data);
        let small = png::dimensions(&a.read_limited("Thumbnails/thumbnail.png", 1 << 30).unwrap()).unwrap();
        assert_eq!(small, (256, 12));
        let xml = xml::parse(&a.read_limited("stack.xml", 1 << 30).unwrap()).unwrap();
        assert_eq!((xml.attr("w"), xml.attr("h"), xml.attr("xres"), xml.attr("yres")), (Some("640"), Some("30"), Some("300"), Some("300")));
        let root = xml.child("stack").unwrap();
        let names: Vec<_> = root.elements().map(|e| e.attr("name").unwrap()).collect();
        assert_eq!(names, [NAMES[3], NAMES[1], NAMES[0], "Background"], "the first element is the top layer");
        assert_eq!(root.elements().next().unwrap().attr("isolation"), Some("isolate"));
        assert_eq!(xml.children.len(), 1);
    }

    #[test]
    fn every_blend_mode_survives() {
        let mut s = StudioSession::new_blank("t", 4, 4, Rgba8::white());
        for (mode, name, _) in blend::BLEND_MODES {
            let mut l = Layer::new_raster(0, name.as_bytes(), 2, 2, Rgba8::black());
            if *mode == BlendMode::PassThrough {
                l.kind = LayerKind::Group;
                l.has_pixels = false;
            }
            l.blend = *mode;
            s.doc.add_layer(l);
        }
        let back = import(&export(&s).unwrap().bytes).unwrap();
        assert_eq!(layers(&back.doc), layers(&s.doc));
        assert!(back.notes.is_empty());
    }

    #[test]
    fn clipped_layers_keep_their_structure_and_pixels() {
        let mut s = StudioSession::new_blank("t", 16, 16, Rgba8::new(30, 60, 90, 255));
        for (i, (blend, clipped)) in [(BlendMode::Multiply, false), (BlendMode::Normal, true), (BlendMode::Multiply, true)].into_iter().enumerate() {
            let mut l = Layer::new_raster(0, format!("c{i}").as_bytes(), 1, 1, Rgba8::transparent());
            l.pixels = picture(16, 16, 7 + i as u32);
            l.blend = blend;
            l.flags.clipped = clipped;
            s.doc.add_layer(l);
        }
        s.doc.layers[1].opacity = 180;
        s.doc.layers[1].fill_opacity = 130;
        let out = export(&s).unwrap();
        assert_eq!(out.notes.len(), 1);
        let back = import(&out.bytes).unwrap().doc;
        assert_eq!(layers(&back), layers(&s.doc));
        assert_eq!(back.layers[1].fill_opacity, 130);
        for (a, b) in back.layers.iter().zip(&s.doc.layers) {
            for (i, (p, q)) in a.pixels.data.chunks(4).zip(b.pixels.data.chunks(4)).enumerate() {
                // Where the base is transparent, the alpha of the clipped layer is not in the file.
                if s.doc.layers[1].pixels.data[i * 4 + 3] > 0 || !b.flags.clipped || b.blend == BlendMode::Normal {
                    assert!(p[3].abs_diff(q[3]) <= 2, "{p:?} {q:?}");
                }
            }
        }
    }

    #[test]
    fn masks_effects_and_adjustments_are_reported() {
        let mut s = StudioSession::new_blank("t", 20, 20, Rgba8::white());
        let mut l = Layer::new_raster(0, b"masked", 30, 30, Rgba8::new(255, 0, 0, 255));
        (l.offset_x, l.offset_y) = (-5, -5);
        l.has_mask = true;
        l.mask = Mask8::new(20, 20, 0);
        l.mask.set(3, 4, 128);
        s.doc.add_layer(l);
        let mut l = Layer::new_raster(0, b"shadow", 4, 4, Rgba8::new(0, 0, 255, 255));
        l.effects.drop_shadow_on = true;
        (l.offset_x, l.offset_y) = (8, 8);
        s.doc.add_layer(l);
        let adjustments = [
            AdjustmentParams::Levels { in_black: 3, in_white: 250, gamma_x100: 120, out_black: 1, out_white: 254 },
            AdjustmentParams::ColorBalance {
                shadows_r: -5,
                shadows_g: 6,
                shadows_b: 7,
                mid_r: 8,
                mid_g: 9,
                mid_b: 10,
                hi_r: 11,
                hi_g: 12,
                hi_b: -13,
            },
            AdjustmentParams::GradientMap { dark: Rgba8::new(1, 2, 3, 4), light: Rgba8::new(5, 6, 7, 8) },
            AdjustmentParams::HueSaturation { hue: -180, saturation: 20, lightness: 3, colorize: true },
            AdjustmentParams::Invert,
        ];
        for a in adjustments {
            s.doc.add_layer(Layer::new_adjustment(0, b"adj", a));
        }
        // A group with a mask, and a group that contains it.
        let mut g = Layer::new_raster(0, b"group", 1, 1, Rgba8::transparent());
        g.kind = LayerKind::Group;
        g.has_pixels = false;
        g.has_mask = true;
        g.mask = Mask8::new(20, 20, 60);
        let i = s.doc.add_layer(g);
        let id = s.doc.layers[i].id;
        s.doc.layers[1].parent_id = id;
        s.doc.layers[2].parent_id = id;

        let out = export(&s).unwrap();
        assert_eq!(out.notes.len(), 3, "{:?}", out.notes);
        let back = import(&out.bytes).unwrap().doc;
        let get = |name: &str| back.layers.iter().find(|l| l.name == name.as_bytes()).unwrap();
        let g = get("group");
        assert!(g.has_mask && g.mask.data.iter().all(|&v| v == 60) && (g.mask.w, g.mask.h) == (20, 20));
        assert_eq!(get("masked").parent_id, g.id, "the group mask adds no extra group");
        let m = get("masked");
        assert_eq!(m.pixels.data.chunks(4).map(|p| p[3] as u32).sum::<u32>(), 128);
        assert_eq!(m.pixels.get_pixel(8, 9).a, 128);
        let sh = get("shadow");
        assert!(sh.pixels.w > 4 && !sh.effects.has_any(), "the shadow is in the pixels");
        let back_adjustments: Vec<_> = back.layers.iter().filter(|l| l.kind == LayerKind::Adjustment).map(|l| l.adjustment).collect();
        assert_eq!(back_adjustments, adjustments);
    }

    #[test]
    fn deep_pixels_keep_16_bits() {
        let mut s = StudioSession::new_blank("t", 5, 2, Rgba8::white());
        s.bit_depth = BitDepth::U16;
        let v: Vec<f32> = (0..40).map(|i| (i * 1601) as f32 / 65535.0).collect();
        s.v5.deep.layers.insert(1, DeepBuffer { w: 5, h: 2, rgba: Arc::new(v.clone()) });
        // The color area keeps only a profile that it can read.
        use crate::studio5::color::builtin;
        let profile = builtin::get(builtin::DISPLAY_P3).bytes.clone();
        s.v5.color.document_profile = Some(profile.clone());
        let bytes = export(&s).unwrap().bytes;
        let mut t = StudioSession::new_blank("u", 1, 1, Rgba8::white());
        t.open_bytes("deep.ora", &bytes, None).unwrap();
        assert_eq!((t.bit_depth, t.doc.depth), (BitDepth::U16, BitDepth::U16));
        assert_eq!(*t.v5.deep.layer(1).unwrap().rgba, v);
        assert_eq!(t.v5.color.document_profile, Some(profile));
    }

    /// Files that were written by hand from the specification. The expected pictures come
    /// from the Porter-Duff formulas.
    #[test]
    fn compositing_operations_become_masks_and_clipping() {
        let (a, b, c) = (picture(6, 5, 1), picture(6, 5, 2), picture(6, 5, 3));
        let files = [("data/a.png", png_of(&a)), ("data/b.png", png_of(&b)), ("data/c.png", png_of(&c))];
        let premultiplied = |s: &Surface, i: usize, op: f32| {
            let p = &s.data[i * 4..i * 4 + 4];
            let al = p[3] as f32 / 255.0 * op;
            [p[0] as f32 / 255.0 * al, p[1] as f32 / 255.0 * al, p[2] as f32 / 255.0 * al, al]
        };
        for op in ["src-atop", "dst-in", "dst-out", "dst-atop"] {
            let xml = format!(
                "<?xml version='1.0'?><image version='0.0.3' w='6' h='5'><stack>\
                 <layer src='data/c.png' composite-op='svg:{op}' opacity='0.5'/>\
                 <layer src='data/b.png'/><layer src='data/a.png'/></stack></image>"
            );
            let doc = import(&archive(&xml, &files)).unwrap().doc;
            let expected: Vec<[f32; 4]> = (0..30)
                .map(|i| {
                    let (pa, pb, s) = (premultiplied(&a, i, 1.0), premultiplied(&b, i, 1.0), premultiplied(&c, i, 0.5));
                    let d: [f32; 4] = std::array::from_fn(|k| pb[k] + pa[k] * (1.0 - pb[3]));
                    let (fs, fd) = match op {
                        "src-atop" => (d[3], 1.0 - s[3]),
                        "dst-in" => (0.0, s[3]),
                        "dst-out" => (0.0, 1.0 - s[3]),
                        _ => (1.0 - d[3], s[3]),
                    };
                    std::array::from_fn(|k| s[k] * fs + d[k] * fd)
                })
                .collect();
            assert_same(&render(&doc), &expected, op);
        }
    }

    #[test]
    fn offsets_isolation_and_unknown_values() {
        let p = png_of(&Surface::new(2, 2, Rgba8::new(1, 2, 3, 255)));
        let xml = "<image w='10' h='10' xres='150'><stack x='1' y='2'>\
            <stack name='auto' x='3' y='-4'><layer name='in' src='data/p.png' x='5' y='6' visibility='hidden'/></stack>\
            <stack name='half' opacity='0.5'/><stack name='iso' isolation='isolate'/><stack name='mul' composite-op='svg:multiply'/>\
            <layer name='odd' src='data/p.png' composite-op='other:thing' opacity='7' x='abc' y='1e300'/>\
            <layer name='k' src='./data/p.png' composite-op='krita:linear_burn'/>\
            <layer name='none'/><layer name='svg' src='data/v.svg'/><text/></stack></image>";
        let f = import(&archive(xml, &[("data/p.png", p), ("data/v.svg", b"<svg/>".to_vec())])).unwrap();
        let get = |name: &str| f.doc.layers.iter().find(|l| l.name == name.as_bytes()).unwrap();
        assert_eq!((get("in").offset_x, get("in").offset_y, get("in").flags.visible), (9, 4, false));
        assert_eq!(get("in").parent_id, get("auto").id);
        assert_eq!(get("auto").blend, BlendMode::PassThrough);
        assert_eq!((get("half").blend, get("half").opacity), (BlendMode::Normal, 128));
        assert_eq!((get("iso").blend, get("mul").blend), (BlendMode::Normal, BlendMode::Multiply));
        assert_eq!((get("odd").blend, get("odd").opacity, get("odd").offset_x, get("odd").offset_y), (BlendMode::Normal, 255, 1, 1 << 28));
        assert_eq!(get("k").blend, BlendMode::LinearBurn);
        assert_eq!((get("k").pixels.w, get("none").pixels.w, get("svg").pixels.w), (2, 1, 1));
        assert_eq!(f.doc.ppi, 150);
        assert_eq!(f.notes.len(), 3, "{:?}", f.notes);
    }

    #[test]
    fn damaged_files_give_errors_and_no_panic() {
        let mut s = StudioSession::new_blank("t", 3, 3, Rgba8::white());
        s.doc.add_layer(Layer::new_raster(0, b"x", 2, 2, Rgba8::new(1, 2, 3, 99)));
        let good = export(&s).unwrap().bytes;
        let mut open = StudioSession::new_blank("t", 1, 1, Rgba8::white());
        for n in 0..good.len() {
            assert!(import(&good[..n]).is_err());
            assert!(open.open_bytes("a.ora", &good[..n], None).is_err());
            for bit in [1, 0x80] {
                let mut b = good.clone();
                b[n] ^= bit;
                let _ = import(&b);
            }
        }
        let p = png_of(&Surface::blank(1, 1));
        for xml in [
            "<image w='0' h='5'><stack/></image>",
            "<image w='20000' h='5'><stack/></image>",
            "<image><stack/></image>",
            "<other w='5' h='5'><stack/></other>",
            "<image w='5' h='5'><stack><layer src='data/missing.png'/></stack></image>",
        ] {
            assert!(import(&archive(xml, &[("data/p.png", p.clone())])).is_err(), "{xml}");
        }
        // The content of the archive decides, not the file name.
        assert!(is_ora("picture.zip", &good));
        assert!(!is_ora("picture.ora", b"other"));
        assert_eq!(import(&archive("<image w='5' h='5'><stack/></image>", &[])).unwrap().doc.layers.len(), 1);
    }

    #[test]
    fn memory_limits_apply_before_allocation() {
        // One small file that many layers use, and masks for a very large picture.
        let mut head = png::Image::new(16384, 1, png::Color::Gray, 1, &vec![0; 2048]).encode(Effort::Fast).unwrap();
        head[20..24].copy_from_slice(&16384u32.to_be_bytes());
        let xml = format!("<image w='5' h='5'><stack>{}</stack></image>", "<layer src='data/p.png'/>".repeat(8));
        assert!(import(&archive(&xml, &[("data/p.png", head)])).is_err_and(|e| e.contains("need more than")));
        let p = png_of(&Surface::blank(1, 1));
        let many = "<layer src='data/p.png' composite-op='svg:dst-in'/>".repeat(40);
        let xml = format!("<image w='16384' h='16384'><stack>{many}</stack></image>");
        let mut im = Importer { w: 16384, h: 16384, pictures: HashMap::new(), notes: Notes::default(), budget: 1000 };
        assert!(im.coverage(&Node::layer("x", Surface::blank(1, 1))).is_err());
        assert!(xml.len() > 1000 && p.len() > 10);
        let deep = format!("{}<layer src='data/p.png'/>{}", "<stack>".repeat(150), "</stack>".repeat(150));
        assert_eq!(import(&archive(&format!("<image w='5' h='5'>{deep}</image>"), &[("data/p.png", p)])).unwrap().doc.layers.len(), 150);
    }

    #[test]
    fn the_command_writes_a_file_and_the_session_reads_it() {
        let dir = std::env::temp_dir().join(format!("rc_ora_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = StudioSession::new_showcase_doc();
        s.io = crate::io_policy::IoPolicy::confined(&dir, &dir).unwrap();
        let r = s.dispatch("file.export.exportOra", &json!({})).unwrap();
        assert!(r["path"].as_str().unwrap().ends_with("rattlecraft_export.ora"));
        assert_eq!(r["layers"], 9);
        assert!(r["notes"].as_array().unwrap().len() >= 3);
        assert!(!s.dirty);
        let title = s.composite_output();
        let path = r["path"].as_str().unwrap().to_string();
        s.open_path(&path).unwrap();
        assert_eq!(s.doc.layers.len(), 9);
        assert_eq!(s.title, "rattlecraft_export.ora");
        assert_eq!(s.doc.layers[8].kind, LayerKind::Adjustment);
        // The layers look the same. A shadow over transparent pixels has rounding differences.
        let back = s.composite_output();
        let far = title.data.iter().zip(&back.data).filter(|(a, b)| a.abs_diff(**b) > 3).count();
        assert!(far < title.data.len() / 200, "{far} different samples");
        assert!(s.dispatch("file.export.exportOra", &json!({"path": "../x.ora"})).is_err());
        assert!(s.dispatch("file.export.exportOra", &json!({"path": 5})).is_err());
        let p = json!({"scale": 50});
        assert!(s.save_path(dir.join("a.ora"), &p).is_err());
        assert!(s.save_path(dir.join("a.ora"), &json!({})).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
