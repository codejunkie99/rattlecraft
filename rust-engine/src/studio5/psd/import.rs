//! Converts the model of a PSD or PSB file to a document.
//!
//! The export calls the same function for the original file and compares the result with the
//! current document. So a part of the file gets new bytes only when the user changed it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rayon::prelude::*;

use super::adjust::Adjustment;
use super::bytes::{Blob, Reader, from_code_page};
use super::codec;
use super::color::{Ink, Space, to_u8};
use super::effects::{self, Light};
use super::mask::{MaskInfo, flags};
use super::model::{Blocks, File, LayerRecord, Mode, Rect};
use super::path::PathData;
use super::pattern::Patterns;
use crate::rt_core::color::{BitDepth, BlendMode, ColorMode, Rgba8};
use crate::rt_core::doc::{Document, FillSpec, Guide, Layer, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::pro_tools::VectorPath;
use crate::studio_pro3::AlphaChannel;
use crate::studio5::blend;
use crate::studio5::compositor::style::{BlendRange, EffectFill, LayerStyle};
use crate::studio5::deep::DeepBuffer;
use crate::studio5::descriptor::Descriptor;

/// The largest size of all decoded layers together.
const BUDGET: u64 = 4 << 30;

/// Everything in a file that the session has a place for.
pub struct Import {
    pub doc: Document,
    pub mode: Mode,
    pub depth: u16,
    pub palette: Vec<[u8; 3]>,
    pub styles: HashMap<u32, LayerStyle>,
    pub fills: HashMap<u32, EffectFill>,
    pub deep: HashMap<u32, DeepBuffer>,
    pub vector_masks: HashMap<u32, Mask8>,
    /// All parameters of the adjustment layers.
    pub adjustments: HashMap<u32, Adjustment>,
    /// The text of the type layers.
    pub text: HashMap<u32, String>,
    pub alpha_channels: Vec<AlphaChannel>,
    pub paths: Vec<VectorPath>,
    pub profile: Option<Arc<Vec<u8>>>,
    /// The index of the layer record for each layer id.
    pub records: HashMap<u32, usize>,
    /// The index of the record that ends each group.
    pub dividers: HashMap<u32, usize>,
    /// Layers that are in the file only as the merged image.
    pub flat: bool,
    pub warnings: Vec<String>,
}

/// The meaning of the samples of a file.
pub fn space(file: &File) -> Space {
    let mut s = Space { mode: Some(file.header.mode), ..Default::default() };
    let data = &file.color_data;
    if file.header.mode == Mode::Indexed && data.len() >= 768 {
        s.palette = (0..256).map(|i| [data[i], data[256 + i], data[512 + i]]).collect();
        s.transparent = file.resources.get(1047).and_then(|d| Reader::new(d).u16().ok()).and_then(|v| u8::try_from(v).ok());
    }
    if file.header.mode == Mode::Multichannel
        && let Some(d) = file.resources.get(1007)
    {
        let mut r = Reader::new(d);
        while r.remaining() >= 14 && s.inks.len() < 56 {
            let Ok(c) = super::color::FileColor::read(&mut r) else { break };
            let (opacity, kind) = (r.u16().unwrap_or(100), r.u8().unwrap_or(0));
            let _ = r.skip(1);
            s.inks.push(Ink { color: c.to_rgb().unwrap_or([0; 3]), opacity: opacity.min(100), kind });
        }
    }
    s
}

pub fn color_mode(mode: Mode) -> ColorMode {
    match mode {
        Mode::Bitmap => ColorMode::Bitmap,
        Mode::Gray | Mode::Duotone => ColorMode::Gray,
        Mode::Indexed => ColorMode::Indexed,
        Mode::Rgb | Mode::Multichannel => ColorMode::Rgb,
        Mode::Cmyk => ColorMode::Cmyk,
        Mode::Lab => ColorMode::Lab,
    }
}

pub fn bit_depth(depth: u16) -> BitDepth {
    match depth {
        16 => BitDepth::U16,
        32 => BitDepth::F32,
        _ => BitDepth::U8,
    }
}

/// The light of the document for effects with "Use Global Light".
pub fn light(file: &File) -> Light {
    let get = |id: u16| file.resources.get(id).and_then(|d| Reader::new(d).i32().ok()).map(|v| v as f32);
    let d = Light::default();
    Light { angle: get(1037).unwrap_or(d.angle), altitude: get(1049).unwrap_or(d.altitude) }
}

pub fn patterns(file: &File) -> Patterns {
    Patterns::read([b"Patt", b"Pat2", b"Pat3"].into_iter().filter_map(|k| file.layers.blocks.block(k)))
}

/// Blocks with the text and the vector data of a layer, whose pixels are only a copy.
pub const LIVE: [&[u8; 4]; 12] =
    [b"TySh", b"tySh", b"SoLd", b"SoLE", b"PlLd", b"plLd", b"vscg", b"vstk", b"vogk", b"vsms", b"vowv", b"PxSD"];

/// The fill block of a layer: the key and the bytes of the versioned descriptor.
pub fn fill_block(rec: &LayerRecord) -> Option<([u8; 4], Blob)> {
    for key in [b"SoCo", b"GdFl", b"PtFl"] {
        if let Some(d) = rec.blocks.block(key) {
            return Some((*key, d.clone()));
        }
    }
    let d = rec.blocks.block(b"vscg").filter(|d| d.len() > 4)?;
    Some(([d[0], d[1], d[2], d[3]], d.slice(4..d.len())))
}

/// The type of a group record: 1 and 2 start a group, 3 ends a group.
pub fn section(rec: &LayerRecord) -> u32 {
    let data = rec.blocks.block(b"lsct").or(rec.blocks.block(b"lsdk"));
    data.and_then(|d| Reader::new(d).u32().ok()).unwrap_or(0)
}

/// The name of the layer: the Unicode name, or the short name in the Mac code page.
pub fn name(rec: &LayerRecord) -> String {
    let long = rec.blocks.block(b"luni").and_then(|d| Reader::new(d).unicode().ok());
    long.unwrap_or_else(|| from_code_page(rec.short_name())).trim_end_matches('\0').to_string()
}

fn flag(rec: &LayerRecord, key: &[u8; 4], default: u32) -> u32 {
    rec.blocks.block(key).and_then(|d| Reader::new(d).u32().ok()).unwrap_or(default)
}

/// One channel of the merged image or of a mask with 8 bits.
pub fn to_mask(plane: &[u8], depth: u16) -> Vec<u8> {
    match depth {
        16 => plane.chunks_exact(2).map(|v| ((u16::from_be_bytes([v[0], v[1]]) as u32 * 255 + 32767) / 65535) as u8).collect(),
        32 => plane.chunks_exact(4).map(|v| to_u8(f32::from_be_bytes([v[0], v[1], v[2], v[3]]))).collect(),
        _ => plane.to_vec(),
    }
}

/// The values of a mask in the complete document.
fn expand(plane: &[u8], rect: Rect, default: u8, w: u32, h: u32) -> Mask8 {
    let mut m = Mask8::new(w, h, default);
    let (left, right) = (rect.left.clamp(0, w as i32), rect.right.clamp(0, w as i32));
    if left < right {
        for y in rect.top.clamp(0, h as i32)..rect.bottom.clamp(0, h as i32) {
            let from = (y as i64 - rect.top as i64) as usize * rect.width() + (left as i64 - rect.left as i64) as usize;
            let to = y as usize * w as usize + left as usize;
            let n = (right - left) as usize;
            m.data[to..to + n].copy_from_slice(&plane[from..from + n]);
        }
    }
    m
}

fn apply_density(m: &mut Mask8, density: Option<u8>) {
    if let Some(d) = density.filter(|d| *d < 255) {
        m.data.iter_mut().for_each(|v| *v = 255 - ((255 - *v as u32) * d as u32 / 255) as u8);
    }
}

fn multiply(a: &mut Mask8, b: &Mask8) {
    a.data.iter_mut().zip(&b.data).for_each(|(a, b)| *a = ((*a as u32 * *b as u32 + 127) / 255) as u8);
}

/// The planes of a layer record: the colors, then the transparency.
pub fn decode_planes(file: &File, rec: &LayerRecord) -> Result<(Vec<Option<Vec<u8>>>, Option<Vec<u8>>), String> {
    let (h, wide) = (&file.header, file.header.version.wide());
    let (rw, rh) = (rec.rect.width(), rec.rect.height());
    let get = |id: i16| rec.channel(id).map(|c| codec::decode_with_code(&c.data, rw, rh, h.depth, wide)).transpose();
    let colors = (0..h.mode.colors(h.channels) as i16).into_par_iter().map(get).collect::<Result<Vec<_>, String>>()?;
    Ok((colors, get(-1)?))
}

struct Context<'a> {
    file: &'a File,
    space: Space,
    patterns: Patterns,
    light: Light,
    w: u32,
    h: u32,
}

/// The parts of one layer.
struct Part {
    layer: Layer,
    deep: Option<DeepBuffer>,
    style: Option<LayerStyle>,
    fill: Option<EffectFill>,
    vector: Option<Mask8>,
    adjustment: Option<Adjustment>,
    text: Option<String>,
    warning: Option<String>,
}

/// The effects and "Blend If" of a record. `None` when all values are the standard values.
pub fn style(file: &File, rec: &LayerRecord, patterns: &Patterns, light: Light) -> Option<LayerStyle> {
    let mut out = None;
    for key in [b"lmfx", b"lfxs", b"lfx2"] {
        if let Some(d) = rec.blocks.block(key).filter(|d| d.len() > 4)
            && let Ok((d, _)) = Descriptor::parse_versioned(&d[4..])
        {
            out = Some(effects::from_descriptor(&d, light, patterns));
            break;
        }
    }
    let out = out.or_else(|| effects::read_old(rec.blocks.block(b"lrFX")?, light).ok());
    let ranges = effects::ranges_from(rec.ranges.as_deref().unwrap_or(&[]), file.header.mode.colors(file.header.channels));
    let has_ranges = ranges != [BlendRange::default(); 4];
    let mut out = out.filter(effects::has_effects).or(has_ranges.then(LayerStyle::default))?;
    out.blend_if = ranges;
    Some(out)
}

/// The fill of the base format for a complete fill.
pub fn base_fill(fill: &EffectFill) -> FillSpec {
    let c = |c: [u8; 3]| Rgba8::new(c[0], c[1], c[2], 255);
    match fill {
        EffectFill::Color(v) => FillSpec::Solid { color: c(*v) },
        EffectFill::Gradient(g) => {
            let (mut a, mut b) = (g.stops.first().map_or([0; 3], |s| s.color), g.stops.last().map_or([255; 3], |s| s.color));
            if g.reverse {
                std::mem::swap(&mut a, &mut b);
            }
            match g.style {
                crate::studio5::compositor::style::GradientStyle::Linear => {
                    // The angle of the base format goes clockwise.
                    FillSpec::LinearGradient { start: c(a), end: c(b), angle_deg: (-g.angle_deg).round() as i32 }
                }
                _ => FillSpec::RadialGradient { inner: c(a), outer: c(b) },
            }
        }
        EffectFill::Pattern(p) => {
            let mut sum = [0u64; 3];
            let mut n = 1;
            if let Some(t) = &p.tile {
                n = (t.data.len() as u64 / 4).max(1);
                t.data.chunks_exact(4).for_each(|p| (0..3).for_each(|i| sum[i] += p[i] as u64));
            }
            FillSpec::Solid { color: c(sum.map(|v| (v / n) as u8)) }
        }
    }
}

fn read_record(cx: &Context, rec: &LayerRecord, id: u32, full_size: bool) -> Result<Part, String> {
    let head = &cx.file.header;
    let title = name(rec);
    let mut layer = Layer::new_raster(id, title.as_bytes(), 1, 1, Rgba8::transparent());
    let mut warning = None;
    let group = matches!(section(rec), 1 | 2);
    let mut key = rec.blend;
    if group && let Some(d) = rec.blocks.block(b"lsct").or(rec.blocks.block(b"lsdk")).filter(|d| d.len() >= 12) {
        key = [d[8], d[9], d[10], d[11]];
    }
    layer.blend = blend::from_psd_key(&key).unwrap_or(BlendMode::Normal);
    layer.opacity = rec.opacity;
    layer.fill_opacity = rec.blocks.block(b"iOpa").and_then(|d| d.first().copied()).unwrap_or(255);
    let locks = flag(rec, b"lspf", (rec.flags & 1) as u32);
    layer.flags.alpha_lock = locks & 1 != 0;
    layer.flags.locked_pixels = locks & 2 != 0;
    layer.flags.locked_position = locks & 4 != 0;
    layer.flags.locked_all = locks & 1 << 31 != 0;
    layer.flags.visible = rec.flags & 2 == 0;
    layer.flags.clipped = rec.clipping != 0;
    layer.flags.color_label = rec.blocks.block(b"lclr").and_then(|d| Reader::new(d).u16().ok()).unwrap_or(0).min(255) as u8;

    let mut adjustment = None;
    match Adjustment::read(&rec.blocks) {
        Some(Ok(a)) => adjustment = Some(a),
        Some(Err(e)) => warning = Some(format!("The adjustment of the layer \"{title}\" is kept but not shown: {e}.")),
        None => {}
    }
    let mut fill = None;
    let stroked = rec.blocks.block(b"vstk").and_then(|d| Descriptor::parse_versioned(d).ok()).and_then(|d| d.0.bool("strokeEnabled"));
    if let Some((key, data)) = fill_block(rec)
        && let Ok((d, _)) = Descriptor::parse_versioned(&data)
    {
        fill = effects::fill_layer_from(&key, &d, &cx.patterns);
    }
    let mut text = None;
    if let Some(d) = rec.blocks.block(b"TySh").filter(|d| d.len() > 52)
        && let Ok((d, _)) = Descriptor::parse_versioned(&d[52..])
    {
        text = Some(d.text("Txt ").unwrap_or("").trim_end_matches('\0').replace('\r', "\n"));
    }
    let mut deep = None;
    if group {
        (layer.kind, layer.has_pixels) = (LayerKind::Group, false);
    } else if let Some(a) = &adjustment {
        (layer.kind, layer.has_pixels) = (LayerKind::Adjustment, false);
        layer.adjustment = a.to_base();
    } else if let Some(f) = fill.as_ref().filter(|_| stroked != Some(true)) {
        // A shape with a stroke has correct pixels in the file, so it does not use this path.
        (layer.kind, layer.has_pixels) = (LayerKind::Fill, false);
        layer.fill = base_fill(f);
    } else {
        fill = None;
        if text.is_some() {
            layer.kind = LayerKind::Text;
        } else if [b"SoLd", b"SoLE", b"PlLd"].iter().any(|k| rec.blocks.block(k).is_some()) {
            layer.kind = LayerKind::SmartObject;
        }
        let r = rec.rect;
        if r.is_empty() {
            if full_size {
                layer.pixels = Surface::new(cx.w, cx.h, Rgba8::transparent());
            }
        } else {
            let (colors, alpha) = decode_planes(cx.file, rec).map_err(|e| format!("the layer \"{title}\": {e}"))?;
            let p = cx.space.to_pixels(&colors, alpha.as_deref(), r.width() * r.height(), r.width(), head.depth);
            // A layer larger than the limit of the editor keeps the part on the canvas.
            let c = if r.width() > MAX_DIM as usize || r.height() > MAX_DIM as usize {
                warning = Some(format!("The layer \"{title}\" is larger than the editor permits. It shows only the part on the canvas."));
                Rect {
                    left: r.left.clamp(0, cx.w as i32),
                    top: r.top.clamp(0, cx.h as i32),
                    right: r.right.clamp(0, cx.w as i32),
                    bottom: r.bottom.clamp(0, cx.h as i32),
                }
            } else {
                r
            };
            if !c.is_empty() {
                (layer.offset_x, layer.offset_y) = (c.left, c.top);
                layer.pixels = Surface::new(c.width() as u32, c.height() as u32, Rgba8::transparent());
                layer.pixels.data = crop(p.rgba, r, c);
                deep = p.deep.map(|d| DeepBuffer { w: c.width() as u32, h: c.height() as u32, rgba: Arc::new(crop(d, r, c)) });
            }
        }
    }

    // Masks.
    let info = rec.mask.as_ref().map(|m| MaskInfo::parse(m)).unwrap_or_default();
    let real = info.real.filter(|_| rec.channel(-3).is_some());
    let (channel, rect, default, mask_flags) = match real {
        Some(r) => (-3, r.rect, r.default_color, r.flags),
        None => (-2, info.rect, info.default_color, info.flags),
    };
    if info.present
        && (real.is_some() || mask_flags & flags::FROM_VECTOR == 0)
        && let Some(c) = rec.channel(channel)
    {
        let mut m = if rect.is_empty() {
            Mask8::new(cx.w, cx.h, default)
        } else {
            check_size(rect, head.depth)?;
            let plane = codec::decode_with_code(&c.data, rect.width(), rect.height(), head.depth, head.version.wide())
                .map_err(|e| format!("the mask of the layer \"{title}\": {e}"))?;
            expand(&to_mask(&plane, head.depth), rect, default, cx.w, cx.h)
        };
        apply_density(&mut m, info.parameters.user_density);
        (layer.has_mask, layer.mask) = (true, m);
        layer.flags.mask_enabled = mask_flags & flags::DISABLED == 0;
    }
    let mut vector = None;
    if let Some((path, inverted)) = vector_path(rec) {
        let mut m = path.mask(cx.w, cx.h).unwrap_or_else(|| Mask8::new(cx.w, cx.h, 255));
        if inverted {
            m.data.iter_mut().for_each(|v| *v = 255 - *v);
        }
        apply_density(&mut m, info.parameters.vector_density);
        vector = Some(m);
    }
    if let Some(v) = vector.take_if(|_| !matches!(layer.kind, LayerKind::Fill | LayerKind::Adjustment)) {
        // The base compositor has no vector mask for a layer with pixels. A shape with a
        // stroke has the edge of the path in its pixels.
        if fill_block(rec).is_none() {
            if layer.has_mask && layer.flags.mask_enabled {
                multiply(&mut layer.mask, &v);
            } else if !layer.has_mask {
                (layer.has_mask, layer.mask) = (true, v);
            }
        }
    }
    let style = style(cx.file, rec, &cx.patterns, cx.light);
    if let Some(s) = &style {
        layer.effects = effects::to_base(s);
    }
    Ok(Part { layer, deep, style, fill, vector, adjustment, text, warning })
}

/// The path of an active vector mask, and "inverted".
fn vector_path(rec: &LayerRecord) -> Option<(PathData, bool)> {
    let d = rec.blocks.block(b"vsms").or(rec.blocks.block(b"vmsk")).filter(|d| d.len() >= 8)?;
    let bits = u32::from_be_bytes([d[4], d[5], d[6], d[7]]);
    let path = PathData::parse(&d[8..]);
    // A vector mask without a subpath shows the complete layer.
    (bits & 4 == 0 && !path.subpaths.is_empty()).then_some((path, bits & 1 != 0))
}

fn crop<T: Copy>(px: Vec<T>, from: Rect, to: Rect) -> Vec<T> {
    if from == to {
        return px;
    }
    let mut out = Vec::with_capacity(to.width() * to.height() * 4);
    for y in to.top..to.bottom {
        let at = ((y - from.top) as usize * from.width() + (to.left - from.left) as usize) * 4;
        out.extend_from_slice(&px[at..at + to.width() * 4]);
    }
    out
}

fn check_size(r: Rect, depth: u16) -> Result<u64, String> {
    let n = r.width() as u64 * r.height() as u64 * if depth > 8 { 20 } else { 4 };
    if n > BUDGET { Err("a layer is too large for this program".into()) } else { Ok(n) }
}

/// The planes of the merged image with 8, 16 or 32 bits.
pub fn merged_planes(file: &File) -> Result<Vec<Vec<u8>>, String> {
    let h = &file.header;
    let (w, rows) = (h.width as usize, h.height as usize);
    let all = codec::decode_with_code(&file.image, w, rows * h.channels as usize, h.depth, h.version.wide())
        .map_err(|e| format!("the merged image: {e}"))?;
    let size = codec::row_bytes(w, h.depth) * rows;
    Ok(all.chunks_exact(size.max(1)).map(<[u8]>::to_vec).collect())
}

/// Converts a file. With `merged_only` the document has one layer with the merged image.
pub fn import(file: &File, merged_only: bool) -> Result<Import, String> {
    let head = &file.header;
    let (w, h) = (head.width, head.height);
    if w > MAX_DIM || h > MAX_DIM {
        return Err(format!("The image has {w} x {h} pixels. This program can edit up to {MAX_DIM} x {MAX_DIM} pixels."));
    }
    if let Some(damage) = file.layers.damage.as_ref().filter(|_| !merged_only) {
        return Err(format!("The layers of the file are damaged: {damage}. The command file.openPsdMerged can open the merged image."));
    }
    check_size(Rect::new(0, 0, w as i32, h as i32), head.depth)?;
    let space = space(file);
    let mut out = Import {
        doc: Document::new(1, 1, Rgba8::transparent()),
        mode: head.mode,
        depth: head.depth,
        palette: space.palette.clone(),
        styles: HashMap::new(),
        fills: HashMap::new(),
        deep: HashMap::new(),
        vector_masks: HashMap::new(),
        adjustments: HashMap::new(),
        text: HashMap::new(),
        alpha_channels: Vec::new(),
        paths: Vec::new(),
        profile: file.resources.get(1039).filter(|d| !d.is_empty()).map(|d| Arc::new(d.to_vec())),
        records: HashMap::new(),
        dividers: HashMap::new(),
        flat: false,
        warnings: Vec::new(),
    };
    let doc = &mut out.doc;
    (doc.w, doc.h) = (w, h);
    doc.selection = Mask8::new(w, h, 0);
    doc.layers.clear();
    if let Some(d) = file.resources.get(1005) {
        let ppi = Reader::new(d).u32().unwrap_or(72 << 16) as f64 / 65536.0;
        doc.ppi = ppi.round().clamp(1.0, 65535.0) as u32;
    }
    let records = if merged_only { &[][..] } else { file.records() };

    // Ids of the file, when they are valid. Other layers get new ids.
    let wanted: Vec<u32> = records.iter().map(|r| flag(r, b"lyid", 0)).collect();
    let mut next = wanted.iter().copied().filter(|v| *v < 1 << 30).max().unwrap_or(0) + 1;
    let mut used = HashSet::new();
    let ids: Vec<u32> = wanted
        .into_iter()
        .map(|v| {
            if v != 0 && v < 1 << 30 && used.insert(v) {
                return v;
            }
            next += 1;
            next - 1
        })
        .collect();
    // From the top: a group record starts a group, and the divider ends it.
    let mut parents = vec![0u32; records.len()];
    let mut open: Vec<u32> = Vec::new();
    for (i, r) in records.iter().enumerate().rev() {
        match section(r) {
            1 | 2 => {
                parents[i] = open.last().copied().unwrap_or(0);
                open.push(ids[i]);
            }
            3 => {
                if let Some(g) = open.pop() {
                    out.dividers.insert(g, i);
                }
            }
            _ => parents[i] = open.last().copied().unwrap_or(0),
        }
    }
    let content: Vec<usize> = (0..records.len()).filter(|i| section(&records[*i]) != 3).collect();
    let mut total = 0u64;
    for i in &content {
        total = total.saturating_add(check_size(records[*i].rect, head.depth)?);
    }
    let pixel_size = w as u64 * h as u64;
    let empty = content.iter().filter(|i| records[**i].rect.is_empty()).count() as u64;
    let masks = content.iter().filter(|i| records[**i].mask.as_ref().is_some_and(|m| !m.is_empty())).count() as u64;
    total = total.saturating_add(masks * pixel_size);
    if total > BUDGET {
        return Err(format!("The layers need {} MB of memory. The limit is {} MB.", total >> 20, BUDGET >> 20));
    }
    let full_size = total + empty * pixel_size * 4 <= BUDGET;
    let cx = Context { file, space, patterns: patterns(file), light: light(file), w, h };
    let parts: Vec<Result<Part, String>> =
        content.par_iter().map(|&i| read_record(&cx, &records[i], ids[i], full_size)).collect();
    for (i, part) in content.into_iter().zip(parts) {
        let mut p = part?;
        let id = p.layer.id;
        p.layer.parent_id = parents[i];
        out.records.insert(id, i);
        out.styles.extend(p.style.map(|v| (id, v)));
        out.fills.extend(p.fill.map(|v| (id, v)));
        out.deep.extend(p.deep.map(|v| (id, v)));
        out.vector_masks.extend(p.vector.map(|v| (id, v)));
        out.adjustments.extend(p.adjustment.map(|v| (id, v)));
        out.text.extend(p.text.map(|v| (id, v)));
        out.warnings.extend(p.warning);
        out.doc.layers.push(p.layer);
    }
    out.doc.next_layer_id = next.max(2);

    let colors = head.mode.colors(head.channels);
    let transparent = file.layer_info().is_some_and(|l| l.merged_alpha);
    let planes = if out.doc.layers.is_empty() {
        Some(merged_planes(file)?)
    } else if head.channels as usize > colors {
        // The layers are correct without the merged image, so only the alpha channels are lost.
        merged_planes(file).map_err(|e| out.warnings.push(format!("The alpha channels cannot be read: {e}."))).ok()
    } else {
        None
    };
    if out.doc.layers.is_empty() {
        let planes = planes.as_ref().ok_or("the file has no image")?;
        let alpha = planes.get(colors).filter(|_| transparent);
        let color: Vec<Option<Vec<u8>>> = planes.iter().take(colors).cloned().map(Some).collect();
        let p = cx.space.to_pixels(&color, alpha.map(Vec::as_slice), w as usize * h as usize, w as usize, head.depth);
        let mut l = Layer::new_raster(1, b"Background", w, h, Rgba8::transparent());
        l.pixels.data = p.rgba;
        out.deep.extend(p.deep.map(|d| (1, DeepBuffer { w, h, rgba: Arc::new(d) })));
        out.doc.layers.push(l);
        out.flat = true;
    }
    let top = out.doc.layers.iter().rposition(|l| l.kind != LayerKind::Group).unwrap_or(0);
    let selected = file.resources.get(1024).and_then(|d| Reader::new(d).u16().ok()).and_then(|v| ids.get(v as usize));
    out.doc.active_layer = selected.and_then(|id| out.doc.layers.iter().position(|l| l.id == *id)).unwrap_or(top);
    if let Some(planes) = planes.filter(|_| head.depth > 1) {
        let names = alpha_names(file);
        let first = colors + transparent as usize;
        for (i, p) in planes.into_iter().enumerate().skip(first) {
            let name = names.get(i - first).cloned().unwrap_or_else(|| format!("Alpha {}", i - first + 1));
            let mut mask = Mask8::new(w, h, 0);
            mask.data = to_mask(&p, head.depth);
            out.alpha_channels.push(AlphaChannel { name, mask, visible: false, tint: Rgba8::new(255, 0, 0, 128) });
        }
    }
    out.doc.guides = guides(file);
    for r in &file.resources.items {
        if (2000..=2997).contains(&r.id) || r.id == 1025 {
            let name = if r.id == 1025 { "Work Path".to_string() } else { r.name() };
            out.paths.extend(PathData::parse(&r.data).to_vector_paths(&name, w, h));
        }
    }
    Ok(out)
}

fn alpha_names(file: &File) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(d) = file.resources.get(1045) {
        let mut r = Reader::new(d);
        while out.len() < 56 && r.remaining() >= 4 {
            let Ok(s) = r.unicode() else { break };
            out.push(s.trim_end_matches('\0').to_string());
        }
    } else if let Some(d) = file.resources.get(1006) {
        let mut r = Reader::new(d);
        while out.len() < 56 && r.remaining() > 0 {
            let Ok(s) = r.pascal(1) else { break };
            out.push(from_code_page(s));
        }
    }
    // The transparency of the document is not an alpha channel of the user.
    if out.first().is_some_and(|n| n == "Transparency") && file.layer_info().is_some_and(|l| l.merged_alpha) {
        out.remove(0);
    }
    out
}

fn guides(file: &File) -> Vec<Guide> {
    let mut out = Vec::new();
    let Some(d) = file.resources.get(1032) else { return out };
    let mut r = Reader::new(d);
    if r.skip(12).is_err() {
        return out;
    }
    let n = r.u32().unwrap_or(0) as usize;
    for _ in 0..r.count(n, 5).unwrap_or(0) {
        let (Ok(pos), Ok(dir)) = (r.i32(), r.u8()) else { break };
        out.push(Guide { horizontal: dir == 1, pos_px: (pos as f64 / 32.0).round() as i32 });
    }
    out
}

impl Import {
    /// Makes this the document of the session.
    pub fn apply(self, session: &mut StudioSession, title: &str) {
        let (mode, depth) = (color_mode(self.mode), bit_depth(self.depth));
        session.replace_document(self.doc, title, None);
        session.doc.mode = mode;
        session.doc.depth = depth;
        session.color_mode = mode;
        session.bit_depth = depth;
        if !self.palette.is_empty() {
            session.indexed_palette = self.palette.iter().map(|c| Rgba8::new(c[0], c[1], c[2], 255)).collect();
        }
        session.vector_masks = self.vector_masks;
        session.alpha_channels = self.alpha_channels;
        session.paths = self.paths;
        session.v5.compositor.styles = self.styles;
        session.v5.compositor.fills = self.fills;
        session.v5.deep.layers = self.deep;
        session.v5.color.document_profile = self.profile;
        session.v5.psd.adjustments = Arc::new(self.adjustments);
        session.v5.psd.text = Arc::new(self.text);
        session.v5.psd.warnings = self.warnings;
    }
}
