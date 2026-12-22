//! Copy, cut, clear and paste.
//!
//! The clipboard keeps the copied pixels with their position in the document. A soft selection
//! edge becomes soft transparency, so a copy of a feathered area has no hard border.

use std::sync::Arc;

use rayon::prelude::*;

use super::container::{BASE_MAGIC, read_document};
use crate::codecs_io::{ExportFormat, encode_surface_format, open_document_bytes};
use crate::color_modes::convert_surface_mode;
use crate::rt_core::color::{BlendMode, ColorMode, Rgba8, lerp_u8};
use crate::rt_core::compose::composite_document;
use crate::rt_core::doc::{Document, Layer, LayerEffects, LayerFlags, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::compositor::composite_doc;

/// Copied pixels. The user interface can move this value to the session of another document.
#[derive(Clone, Debug)]
pub struct Clipboard {
    /// The pixels with straight alpha, without empty borders.
    pub pixels: Arc<Surface>,
    /// The position of the pixels in the source document.
    pub x: i32,
    pub y: i32,
    /// The copied area in the source document as x, y, width, height: the bounds of the
    /// selection, or the bounds of the pixels when there was no selection.
    pub frame: [i32; 4],
    /// The size of the source document. 0 x 0 for an image from another program.
    pub document: (u32, u32),
}

/// Where a paste puts the pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// In the center of the selection. Without a selection: at the original position when the
    /// document has the same size as the source, else in the center of the canvas.
    Auto,
    /// At the original position. In the center when this position is outside the canvas.
    InPlace,
    /// Like `Auto`, with a layer mask that shows only the selected area.
    IntoSelection,
    /// Like `Auto`, with a layer mask that hides the selected area.
    OutsideSelection,
}

impl Clipboard {
    /// An image from another program. `None` when all pixels are transparent.
    pub fn from_surface(s: &Surface) -> Option<Self> {
        let (pixels, x, y) = extract(s, 0, 0, None)?;
        Some(Self { frame: [x, y, pixels.w as i32, pixels.h as i32], pixels: Arc::new(pixels), x, y, document: (0, 0) })
    }

    /// An image file from the clipboard of the operating system, for example PNG.
    pub fn from_image_bytes(name: &str, bytes: &[u8]) -> Result<Self, String> {
        let doc = if bytes.starts_with(BASE_MAGIC) { read_document(bytes)? } else { open_document_bytes(bytes, name)? };
        Self::from_surface(&composite_document(&doc)).ok_or_else(|| "The image has no visible pixels".into())
    }

    /// The pixels as a PNG file, for the clipboard of the operating system.
    pub fn to_png(&self) -> Result<Vec<u8>, String> {
        encode_surface_format(&self.pixels, ExportFormat::Png, 100)
    }
}

/// Copies the overlap of two images. The positions are document coordinates.
pub fn copy_rect(src: &Surface, sx: i32, sy: i32, dst: &mut Surface, dx: i32, dy: i32) {
    let left = sx.max(dx) as i64;
    let right = (sx as i64 + src.w as i64).min(dx as i64 + dst.w as i64);
    let top = sy.max(dy) as i64;
    let bottom = (sy as i64 + src.h as i64).min(dy as i64 + dst.h as i64);
    if left >= right || top >= bottom {
        return;
    }
    let bytes = (right - left) as usize * 4;
    for y in top..bottom {
        let from = ((y - sy as i64) as usize * src.w as usize + (left - sx as i64) as usize) * 4;
        let to = ((y - dy as i64) as usize * dst.w as usize + (left - dx as i64) as usize) * 4;
        if let (Some(a), Some(b)) = (src.data.get(from..from + bytes), dst.data.get_mut(to..to + bytes)) {
            b.copy_from_slice(a);
        }
    }
}

/// The selection value at a position in the document. Outside the document nothing is selected.
fn selected(mask: &Mask8, x: i64, y: i64) -> u8 {
    if x < 0 || y < 0 || x >= mask.w as i64 || y >= mask.h as i64 { 0 } else { mask.get(x as u32, y as u32) }
}

fn scale_alpha(a: u8, m: u8) -> u8 {
    ((a as u32 * m as u32 + 127) / 255) as u8
}

/// Cuts out the visible pixels in the selection, without empty borders. Returns the pixels and
/// their position in the document, or `None` when nothing is visible there.
fn extract(src: &Surface, ox: i32, oy: i32, selection: Option<&Mask8>) -> Option<(Surface, i32, i32)> {
    let alpha = |x: u32, y: u32| -> u8 {
        let a = src.get_pixel(x, y).a;
        match selection {
            Some(m) if a > 0 => scale_alpha(a, selected(m, x as i64 + ox as i64, y as i64 + oy as i64)),
            _ => a,
        }
    };
    // The first and the last visible column of each row.
    let rows: Vec<Option<(u32, u32)>> = (0..src.h)
        .into_par_iter()
        .map(|y| {
            let first = (0..src.w).find(|&x| alpha(x, y) > 0)?;
            let last = (first..src.w).rev().find(|&x| alpha(x, y) > 0)?;
            Some((first, last))
        })
        .collect();
    let top = rows.iter().position(Option::is_some)? as u32;
    let bottom = rows.iter().rposition(Option::is_some)? as u32;
    let left = rows.iter().flatten().map(|r| r.0).min()?;
    let right = rows.iter().flatten().map(|r| r.1).max()?;
    let mut out = Surface::blank(right - left + 1, bottom - top + 1);
    let row_bytes = out.w as usize * 4;
    out.data.par_chunks_mut(row_bytes).enumerate().for_each(|(row, line)| {
        for (i, px) in line.chunks_exact_mut(4).enumerate() {
            let (x, y) = (left + i as u32, top + row as u32);
            let a = alpha(x, y);
            if a > 0 {
                let c = src.get_pixel(x, y);
                px.copy_from_slice(&[c.r, c.g, c.b, a]);
            }
        }
    });
    Some((out, ox.saturating_add(left as i32), oy.saturating_add(top as i32)))
}

/// The bounds of all selected pixels: x, y, width, height.
fn selection_bounds(s: &StudioSession) -> Option<[i32; 4]> {
    if !s.doc.has_selection {
        return None;
    }
    let m = &s.doc.selection;
    let row = |y: u32| -> &[u8] {
        let start = y as usize * m.w as usize;
        m.data.get(start..start + m.w as usize).unwrap_or(&[])
    };
    let mut bounds: Option<(u32, u32, u32, u32)> = None;
    for y in 0..m.h.min(s.doc.h) {
        let line = row(y);
        let (Some(a), Some(b)) = (line.iter().position(|&v| v > 0), line.iter().rposition(|&v| v > 0)) else { continue };
        let (a, b) = (a as u32, b as u32);
        bounds = Some(bounds.map_or((a, y, b, y), |(l, t, r, _)| (l.min(a), t, r.max(b), y)));
    }
    bounds.map(|(l, t, r, b)| [l as i32, t as i32, (r - l + 1) as i32, (b - t + 1) as i32])
}

const EMPTY_AREA: &str = "The selected area has no visible pixels";

fn make_clipboard(s: &StudioSession, src: &Surface, ox: i32, oy: i32) -> Result<Clipboard, String> {
    let selection = s.doc.has_selection.then_some(&s.doc.selection);
    let (pixels, x, y) = extract(src, ox, oy, selection).ok_or(EMPTY_AREA)?;
    let frame = selection_bounds(s).unwrap_or([x, y, pixels.w as i32, pixels.h as i32]);
    Ok(Clipboard { pixels: Arc::new(pixels), x, y, frame, document: (s.doc.w, s.doc.h) })
}

fn active_layer(s: &StudioSession) -> Result<&Layer, String> {
    s.doc.layers.get(s.active_layer_idx()).ok_or_else(|| "The document has no layer".into())
}

/// Copies the pixels of the active layer in the selection.
pub fn copy(s: &StudioSession) -> Result<Clipboard, String> {
    let layer = active_layer(s)?;
    if layer.has_pixels {
        return make_clipboard(s, &layer.pixels, layer.offset_x, layer.offset_y);
    }
    match layer.kind {
        LayerKind::Group => Err("The active layer is a group. Select another layer, or use Copy Merged.".into()),
        LayerKind::Adjustment => Err("An adjustment layer has no pixels".into()),
        _ => make_clipboard(s, &render_content(s, layer), 0, 0),
    }
}

/// Copies the flat image in the selection.
pub fn copy_merged(s: &StudioSession) -> Result<Clipboard, String> {
    make_clipboard(s, &s.composite_output(), 0, 0)
}

/// Draws a shape layer or a fill layer without its effects, mask and opacity.
fn render_content(s: &StudioSession, layer: &Layer) -> Surface {
    let mut l = layer.clone_layer(layer.id);
    (l.blend, l.opacity, l.fill_opacity) = (BlendMode::Normal, 255, 255);
    (l.parent_id, l.has_mask) = (0, false);
    (l.effects, l.flags) = (LayerEffects::none(), LayerFlags::default_flags());
    let mut doc = Document::new(s.doc.w, s.doc.h, Rgba8::transparent());
    (doc.mode, doc.depth, doc.layers) = (s.doc.mode, s.doc.depth, vec![l]);
    composite_doc(s, &doc)
}

/// Removes the selected pixels of the active layer. The caller starts the undo step.
fn erase(s: &mut StudioSession) -> Result<(), String> {
    let background = s.background;
    let index = s.active_layer_idx();
    let doc = &mut s.doc;
    let selection = doc.has_selection.then_some(&doc.selection);
    let layer = doc.layers.get_mut(index).ok_or("The document has no layer")?;
    if !layer.has_pixels {
        return Err("The active layer has no pixels. Select a pixel layer or rasterize this layer.".into());
    }
    if layer.flags.locked_all || layer.flags.locked_pixels {
        return Err("The active layer is locked".into());
    }
    match layer.kind {
        LayerKind::Text => return Err("The active layer is a type layer. Rasterize it before you remove pixels.".into()),
        LayerKind::SmartObject => return Err("The active layer is a Smart Object. Rasterize it before you remove pixels.".into()),
        _ => {}
    }
    let (ox, oy, keep_alpha) = (layer.offset_x as i64, layer.offset_y as i64, layer.flags.alpha_lock);
    let row_bytes = (layer.pixels.w as usize * 4).max(1);
    layer.pixels.data.par_chunks_mut(row_bytes).enumerate().for_each(|(y, line)| {
        for (x, px) in line.chunks_exact_mut(4).enumerate() {
            let m = selection.map_or(255, |m| selected(m, x as i64 + ox, y as i64 + oy));
            if m == 0 || px[3] == 0 {
                continue;
            }
            if keep_alpha {
                // Transparency is locked, so the background color replaces the pixels.
                for (c, b) in px.iter_mut().zip([background.r, background.g, background.b]) {
                    *c = lerp_u8(*c, b, m);
                }
            } else {
                px[3] = scale_alpha(px[3], 255 - m);
                if px[3] == 0 {
                    px.fill(0);
                }
            }
        }
    });
    Ok(())
}

pub fn clear(s: &mut StudioSession) -> Result<(), String> {
    s.transaction("Clear", |s| {
        s.push_history("Clear");
        erase(s)
    })
}

/// Copies the selected pixels and removes them from the layer, in one undo step.
pub fn cut(s: &mut StudioSession) -> Result<(), String> {
    let copied = copy(s)?;
    s.transaction("Cut", |s| {
        s.push_history("Cut");
        erase(s)
    })?;
    s.clipboard = Some(copied);
    Ok(())
}

/// The shift that moves the center of `frame` to the center of `target`. Equal rectangles give
/// a shift of 0 also when the size is odd.
fn center_shift(frame: [i32; 4], target: [i32; 4]) -> (i64, i64) {
    let axis = |i: usize| {
        let center = |r: [i32; 4]| 2 * r[i] as i64 + r[i + 2] as i64;
        (center(target) - center(frame)).div_euclid(2)
    };
    (axis(0), axis(1))
}

/// Pastes the clipboard as a new layer above the active layer and returns the layer id.
pub fn paste(s: &mut StudioSession, placement: Placement) -> Result<u32, String> {
    let clip = s.clipboard.clone().ok_or("The clipboard is empty")?;
    let masked = matches!(placement, Placement::IntoSelection | Placement::OutsideSelection);
    let selection = selection_bounds(s);
    if masked && selection.is_none() {
        return Err("Select an area first. The selection becomes the layer mask.".into());
    }
    let canvas = [0, 0, s.doc.w as i32, s.doc.h as i32];
    let (dx, dy) = match (placement, selection) {
        (Placement::InPlace, _) => (0, 0),
        (_, Some(area)) => center_shift(clip.frame, area),
        (_, None) if clip.document == (s.doc.w, s.doc.h) => (0, 0),
        (_, None) => center_shift(clip.frame, canvas),
    };
    let (mut x, mut y) = (clip.x as i64 + dx, clip.y as i64 + dy);
    let (w, h) = (clip.pixels.w, clip.pixels.h);
    let visible = x < s.doc.w as i64 && y < s.doc.h as i64 && x + w as i64 > 0 && y + h as i64 > 0;
    if !visible && !masked {
        let own = [clip.x, clip.y, w as i32, h as i32];
        let (dx, dy) = center_shift(own, canvas);
        (x, y) = (clip.x as i64 + dx, clip.y as i64 + dy);
    }
    let fits = |v: i64| i32::try_from(v).map_err(|_| "The position of the clipboard is outside the valid range".to_string());
    let (x, y) = (fits(x)?, fits(y)?);

    let mut pixels = (*clip.pixels).clone_surface();
    convert_to_document_mode(s, &mut pixels);
    // The layer covers the complete canvas, so the user can paint next to the pasted pixels.
    let (left, top) = (x.min(0), y.min(0));
    let right = (x as i64 + w as i64).max(s.doc.w as i64);
    let bottom = (y as i64 + h as i64).max(s.doc.h as i64);
    let (full_w, full_h) = (right - left as i64, bottom - top as i64);
    let (surface, left, top) = if full_w <= MAX_DIM as i64 && full_h <= MAX_DIM as i64 {
        let mut full = Surface::blank(full_w as u32, full_h as u32);
        copy_rect(&pixels, x, y, &mut full, left, top);
        (full, left, top)
    } else {
        (pixels, x, y)
    };

    s.transaction("Paste", |s| {
        s.push_history(match placement {
            Placement::Auto => "Paste",
            Placement::InPlace => "Paste in Place",
            Placement::IntoSelection => "Paste Into",
            Placement::OutsideSelection => "Paste Outside",
        });
        let mut layer = Layer::new_raster(0, b"Pasted Layer", 1, 1, Rgba8::transparent());
        (layer.pixels, layer.offset_x, layer.offset_y) = (surface, left, top);
        if masked {
            let mut mask = Mask8::new(s.doc.w, s.doc.h, 0);
            for my in 0..s.doc.h {
                for mx in 0..s.doc.w {
                    mask.set(mx, my, s.doc.selection.get(mx, my));
                }
            }
            if placement == Placement::OutsideSelection {
                mask.invert();
            }
            (layer.mask, layer.has_mask) = (mask, true);
        }
        let id = insert_above_active(s, layer);
        // The new layer is ready for a move or a transform of all its pixels.
        s.doc.has_selection = false;
        s.doc.selection = Mask8::new(1, 1, 0);
        Ok(id)
    })
}

/// Pasted colors must be valid in the color mode of the document.
fn convert_to_document_mode(s: &StudioSession, pixels: &mut Surface) {
    match s.color_mode {
        ColorMode::Rgb => {}
        ColorMode::Indexed if !s.indexed_palette.is_empty() => {
            let palette = &s.indexed_palette;
            pixels.data.par_chunks_exact_mut(4).for_each(|px| {
                if px[3] == 0 {
                    return;
                }
                let distance = |c: &Rgba8| {
                    let d = |a: u8, b: u8| (a as i32 - b as i32).pow(2);
                    d(c.r, px[0]) + d(c.g, px[1]) + d(c.b, px[2])
                };
                if let Some(c) = palette.iter().min_by_key(|c| distance(c)) {
                    px[..3].copy_from_slice(&[c.r, c.g, c.b]);
                }
            });
        }
        mode => {
            convert_surface_mode(pixels, mode);
        }
    }
}

/// Adds a layer above the active layer, in the same group, and makes it the active layer. When
/// the active layer is a group, the new layer goes above all layers of this group.
pub fn insert_above_active(s: &mut StudioSession, mut layer: Layer) -> u32 {
    let mut position = s.doc.layers.len();
    if let Some(active) = s.doc.layers.get(s.active_layer_idx()) {
        layer.parent_id = active.parent_id;
        let mut inside = vec![active.id];
        position = s.active_layer_idx() + 1;
        if active.kind == LayerKind::Group {
            // The members of a group can be groups too. A damaged file can have a loop of
            // parents, so each layer joins the list only one time.
            loop {
                let next = s.doc.layers.iter().enumerate().find(|(_, l)| inside.contains(&l.parent_id) && !inside.contains(&l.id));
                let Some((i, l)) = next else { break };
                inside.push(l.id);
                position = position.max(i + 1);
            }
        }
    }
    let added = s.doc.add_layer(layer);
    let layer = s.doc.layers.remove(added);
    let id = layer.id;
    s.doc.layers.insert(position, layer);
    s.doc.active_layer = position;
    // The frames of the timeline store one visibility value for each layer position.
    for frame in &mut s.timeline.frames {
        if frame.layer_vis.len() >= position {
            frame.layer_vis.insert(position, true);
        }
    }
    id
}
