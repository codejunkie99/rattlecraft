//! Converts the model of a PSD or PSB file to a document.
//!
//! The export calls the same function for the original file and compares the result with the
//! current document. So a part of the file gets new bytes only when the user changed it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::json;

use super::adjust::Adjustment;
use super::bytes::{Blob, Reader, from_code_page};
use super::codec;
use super::color::{self, Ink, Space, press, sample, to_u8};
use super::effects::{self, Light};
use super::mask::{MaskInfo, flags};
use super::model::{Blocks, File, LayerRecord, Mode, Rect};
use super::path::PathData;
use super::pattern::Patterns;
use super::{placed, shape, type_layer};
use crate::pro_tools::VectorPath;
use crate::rt_core::color::{BitDepth, BlendMode, ColorMode, Rgba8};
use crate::rt_core::doc::{Document, FillSpec, Guide, Layer, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio_pro3::AlphaChannel;
use crate::studio5::automate::comps::{self, Appearance, Comp, Comps, LayerState};
use crate::studio5::blend;
use crate::studio5::compositor::options::{BlendOptions, GlobalLight, Knockout, MaskOptions};
use crate::studio5::compositor::style::{BlendRange, EffectFill, LayerStyle};
use crate::studio5::deep::DeepBuffer;
use crate::studio5::descriptor::{Descriptor, Item};
use crate::studio5::formats::metadata::{Exif, Metadata, read_iptc};
use crate::studio5::formats::xml;
use crate::studio5::layout::artboards::Artboard;
use crate::studio5::smart::interchange::{PlacedLayer, PlacedSource};
use crate::studio5::typography::model::{Align, TextModel};
use crate::studio5::vector::layer::ShapeLayer;
use crate::studio5::{AreaState, Chunk, smart, typography};
use crate::text_engine::{TextAlign, TypeFont, TypeLayerSpec};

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
    /// The type layers that the typography area can edit.
    pub types: HashMap<u32, TextModel>,
    /// The contents and the places of the smart objects in the file.
    pub placed: (Vec<PlacedSource>, Vec<PlacedLayer>),
    /// The smart objects after the file is open.
    pub smart: smart::State,
    pub artboards: Vec<Artboard>,
    /// Shapes with a stroke. A shape without a stroke is a fill layer with a vector mask.
    pub shapes: BTreeMap<u32, Arc<ShapeLayer>>,
    pub metadata: Arc<Metadata>,
    pub alpha_channels: Vec<AlphaChannel>,
    pub paths: Vec<VectorPath>,
    pub profile: Option<Arc<Vec<u8>>>,
    pub options: HashMap<u32, BlendOptions>,
    pub masks: HashMap<u32, MaskOptions>,
    pub global_light: GlobalLight,
    pub comps: Arc<Comps>,
    /// The index of the layer record for each layer id.
    pub records: HashMap<u32, usize>,
    /// The index of the record that ends each group.
    pub dividers: HashMap<u32, usize>,
    /// Layers that are in the file only as the merged image.
    pub flat: bool,
    /// The color settings changed the colors when the file opened.
    pub converted: bool,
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
pub const LIVE: [&[u8; 4]; 12] = [b"TySh", b"tySh", b"SoLd", b"SoLE", b"PlLd", b"plLd", b"vscg", b"vstk", b"vogk", b"vsms", b"vowv", b"PxSD"];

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

/// The blending options in the small blocks of a record.
pub fn blend_options(rec: &LayerRecord) -> BlendOptions {
    let byte = |k: &[u8; 4]| rec.blocks.block(k).and_then(|d| d.first().copied());
    let on = |k: &[u8; 4], default: bool| byte(k).map_or(default, |v| v != 0);
    let mut o = BlendOptions {
        knockout: match byte(b"knko") {
            Some(1) => Knockout::Shallow,
            Some(2) => Knockout::Deep,
            _ => Knockout::None,
        },
        blend_clipped_as_group: on(b"clbl", true),
        blend_interior_as_group: on(b"infx", false),
        transparency_shapes_layer: on(b"tsly", true),
        layer_mask_hides_effects: on(b"lmgm", false),
        vector_mask_hides_effects: on(b"vmgm", false),
        ..Default::default()
    };
    // The block has the numbers of the channels that the layer does not change.
    for c in rec.blocks.block(b"brst").map_or(&[][..], |d| &d[..]).chunks_exact(4) {
        if let Some(v) = o.channels.get_mut(u32::from_be_bytes([c[0], c[1], c[2], c[3]]) as usize) {
            *v = false;
        }
    }
    o
}

/// The settings of the user mask and of the vector mask.
pub fn mask_options(rec: &LayerRecord) -> MaskOptions {
    let info = rec.mask.as_ref().map(|m| MaskInfo::parse(m)).unwrap_or_default();
    let p = &info.parameters;
    let bits = vector_block(rec).map_or(0, |d| u32::from_be_bytes([d[4], d[5], d[6], d[7]]));
    let density = |v: Option<u8>| v.map_or(1.0, |v| v as f32 / 255.0);
    let feather = |v: Option<f64>| v.filter(|v| v.is_finite()).map_or(0.0, |v| v.clamp(0.0, 1000.0) as f32);
    MaskOptions {
        density: density(p.user_density),
        feather: feather(p.user_feather),
        linked: info.flags & flags::RELATIVE == 0,
        vector_density: density(p.vector_density),
        vector_feather: feather(p.vector_feather),
        vector_linked: bits & 2 == 0,
        vector_enabled: bits & 4 == 0,
    }
}

/// One entry of the metadata block `shmd`: the key and the data.
pub fn metadata(rec: &LayerRecord) -> Option<Vec<([u8; 4], [u8; 4], Vec<u8>)>> {
    let mut r = Reader::new(rec.blocks.block(b"shmd")?);
    let mut out = Vec::new();
    for _ in 0..r.u32().ok()?.min(256) {
        r.skip(4).ok()?;
        let (key, copy) = (r.array().ok()?, r.array().ok()?);
        let n = r.u32().ok()? as usize;
        out.push((key, copy, r.take(n).ok()?.to_vec()));
    }
    Some(out)
}

/// The layer comps: the list in resource 1065, and the settings in the metadata of each layer.
fn read_comps(file: &File, out: &Import) -> Comps {
    let Some(Ok((list, applied))) = file.resources.get(1065).map(|d| comps::read_psd_resource(d)) else {
        return Comps::default();
    };
    let offset = |d: &Descriptor| {
        let p = d.descriptor("Ofst")?;
        Some((p.number("Hrzn").unwrap_or(0.0), p.number("Vrtc").unwrap_or(0.0)))
    };
    let settings: HashMap<u32, Descriptor> = out
        .records
        .iter()
        .filter_map(|(id, i)| {
            let list = metadata(file.records().get(*i)?)?;
            let data = &list.iter().find(|m| &m.0 == b"cmls")?.2;
            Some((*id, Descriptor::parse_versioned(data).ok()?.0))
        })
        .collect();
    let mut result = Comps { applied: applied.and_then(|v| u32::try_from(v).ok()), ..Default::default() };
    for c in list {
        let Ok(id) = u32::try_from(c.id) else { continue };
        let state = |l: &Layer| {
            let look = Appearance {
                blend: l.blend,
                opacity: l.opacity,
                fill: l.fill_opacity,
                effects: l.effects,
                extended: None,
                style: out.styles.get(&l.id).cloned(),
            };
            let name = String::from_utf8_lossy(&l.name).into_owned();
            let mut state = LayerState { name, visible: l.flags.visible, x: l.offset_x, y: l.offset_y, text_at: None, look, smart_comp: None };
            let Some(d) = settings.get(&l.id) else { return (l.id, state) };
            // The offsets are relative to the first position of the layer. The outer offset is
            // the offset of the layer now.
            let now = offset(d).unwrap_or_default();
            for item in d.list("layerSettings").unwrap_or_default() {
                let Item::Descriptor(s) = item else { continue };
                if !s.list("compList").unwrap_or_default().iter().any(|i| matches!(i, Item::Int(v) if *v == c.id)) {
                    continue;
                }
                state.visible = s.bool("enab").unwrap_or(state.visible);
                if let Some((x, y)) = offset(s) {
                    state.x = l.offset_x.saturating_add((x - now.0).round() as i32);
                    state.y = l.offset_y.saturating_add((y - now.1).round() as i32);
                }
            }
            (l.id, state)
        };
        result.list.push(Comp {
            id,
            name: c.name.clone(),
            comment: c.comment.clone(),
            visibility: c.captured & 1 != 0,
            position: c.captured & 2 != 0,
            appearance: c.captured & 4 != 0,
            smart: false,
            layers: out.doc.layers.iter().map(state).collect(),
        });
    }
    result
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
    typed: Option<TextModel>,
    shape: Option<ShapeLayer>,
    options: Option<BlendOptions>,
    masks: Option<MaskOptions>,
    warning: Option<String>,
}

/// The effects and "Blend If" of a record. `None` when all values are the standard values.
pub fn style(file: &File, rec: &LayerRecord, patterns: &Patterns, light: Light) -> Option<LayerStyle> {
    let mut out = None;
    for key in [b"lmfx", b"lfxs", b"lfx2"] {
        if let Some(d) = rec.blocks.block(key).filter(|d| d.len() > 4)
            && let Ok((mut d, _)) = Descriptor::parse_versioned(&d[4..])
        {
            color::decode_colors(&mut d, file.header.depth);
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
        && let Ok((mut d, _)) = Descriptor::parse_versioned(&data)
    {
        color::decode_colors(&mut d, head.depth);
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
            // A layer with damaged pixels is empty. The writer keeps its bytes, so nothing gets lost.
            let (colors, alpha) = decode_planes(cx.file, rec).unwrap_or_else(|e| {
                warning = Some(format!("The pixels of the layer \"{title}\" are damaged, so it is empty: {e}."));
                (Vec::new(), Some(vec![0; codec::row_bytes(r.width(), head.depth) * r.height()]))
            });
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
        // The mask of a path is not necessary when the file has the path.
        && (real.is_some() || mask_flags & flags::FROM_VECTOR == 0 || vector_block(rec).is_none())
        && let Some(c) = rec.channel(channel)
    {
        let m = if rect.is_empty() {
            Mask8::new(cx.w, cx.h, default)
        } else {
            check_size(rect, head.depth)?;
            let plane = codec::decode_with_code(&c.data, rect.width(), rect.height(), head.depth, head.version.wide())
                .map_err(|e| format!("the mask of the layer \"{title}\": {e}"))?;
            expand(&to_mask(&plane, head.depth), rect, default, cx.w, cx.h)
        };
        (layer.has_mask, layer.mask) = (true, m);
        layer.flags.mask_enabled = mask_flags & flags::DISABLED == 0;
    }
    let mut vector = None;
    if let Some((path, inverted)) = vector_path(rec) {
        let mut m = path.mask(cx.w, cx.h).unwrap_or_else(|| Mask8::new(cx.w, cx.h, 255));
        if inverted {
            m.data.iter_mut().for_each(|v| *v = 255 - *v);
        }
        vector = Some(m);
    }
    // The pixels of a shape with a stroke already have the edge of the path.
    let mut shape = None;
    if layer.has_pixels
        && let Some((key, data)) = fill_block(rec)
    {
        vector = None;
        if key == *b"SoCo"
            && let Some((path, false)) = vector_path(rec)
        {
            shape = shape::read(rec, &path, &data, (layer.offset_x, layer.offset_y), (cx.w, cx.h), head.depth);
        }
    }
    let options = Some(blend_options(rec)).filter(|o| !o.is_default());
    let masks = Some(mask_options(rec)).filter(|m| *m != MaskOptions::default());
    let style = style(cx.file, rec, &cx.patterns, cx.light);
    if let Some(s) = &style {
        layer.effects = effects::to_base(s);
    }
    let typed = rec.blocks.block(b"TySh").filter(|_| layer.kind == LayerKind::Text).and_then(|d| type_layer::read(d));
    Ok(Part { layer, deep, style, fill, vector, adjustment, text, typed, shape, options, masks, warning })
}

fn vector_block(rec: &LayerRecord) -> Option<&Blob> {
    rec.blocks.block(b"vsms").or(rec.blocks.block(b"vmsk")).filter(|d| d.len() >= 8)
}

/// The path of a vector mask, and "inverted".
fn vector_path(rec: &LayerRecord) -> Option<(PathData, bool)> {
    let d = vector_block(rec)?;
    let path = PathData::parse(&d[8..]);
    // A vector mask without a subpath shows the complete layer.
    (!path.subpaths.is_empty()).then_some((path, d[7] & 1 != 0))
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

/// Photoshop mixes the merged image of a transparent document with white. This function gives the colors of the document.
/// `neutral` is for the channels a and b of Lab, where white has the value in the middle.
fn remove_white(plane: &mut [u8], alpha: &[u8], neutral: bool, depth: u16) {
    if depth == 1 {
        return;
    }
    let white = match (neutral, depth) {
        (false, _) => 1.0,
        (true, 16) => 32768.0 / 65535.0,
        (true, _) => 128.0 / 255.0,
    };
    let step = depth as usize / 8;
    plane.par_chunks_mut(step * 4096).zip(alpha.par_chunks(step * 4096)).for_each(|(plane, alpha)| {
        for (v, a) in plane.chunks_exact_mut(step).zip(alpha.chunks_exact(step)) {
            let a = sample(a, 0, depth);
            if a <= 0.0 || a >= 1.0 {
                continue;
            }
            let c = white + (sample(v, 0, depth) - white) / a;
            match depth {
                16 => v.copy_from_slice(&((c.clamp(0.0, 1.0) * 65535.0).round() as u16).to_be_bytes()),
                32 => v.copy_from_slice(&c.max(0.0).to_be_bytes()),
                _ => v[0] = (c.clamp(0.0, 1.0) * 255.0).round() as u8,
            }
        }
    });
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

/// Converts a file without the color settings of a session.
pub fn import(file: &File, merged_only: bool) -> Result<Import, String> {
    import_with(file, merged_only, None)
}

/// Converts a file. With `merged_only` the document has one layer with the merged image.
pub fn import_with(file: &File, merged_only: bool, session: Option<&StudioSession>) -> Result<Import, String> {
    let head = &file.header;
    let (w, h) = (head.width, head.height);
    if w > MAX_DIM || h > MAX_DIM {
        return Err(format!("The image has {w} x {h} pixels. This program can edit up to {MAX_DIM} x {MAX_DIM} pixels."));
    }
    if let Some(damage) = file.layers.damage.as_ref().filter(|_| !merged_only) {
        return Err(format!("The layers of the file are damaged: {damage}. The command file.openPsdMerged can open the merged image."));
    }
    check_size(Rect::new(0, 0, w as i32, h as i32), head.depth)?;
    let mut space = space(file);
    if head.mode == Mode::Cmyk {
        space.press = session.and_then(|s| press(file.resources.get(1039).map(|d| &d[..]), s));
    }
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
        types: HashMap::new(),
        placed: Default::default(),
        smart: Default::default(),
        artboards: Vec::new(),
        shapes: BTreeMap::new(),
        metadata: Arc::new(metadata_of(file)),
        alpha_channels: Vec::new(),
        paths: Vec::new(),
        profile: file.resources.get(1039).filter(|d| !d.is_empty()).map(|d| Arc::new(d.to_vec())),
        options: HashMap::new(),
        masks: HashMap::new(),
        global_light: GlobalLight { angle_deg: light(file).angle, altitude_deg: light(file).altitude },
        comps: Arc::default(),
        records: HashMap::new(),
        dividers: HashMap::new(),
        flat: false,
        converted: false,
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
    let parts: Vec<Result<Part, String>> = content.par_iter().map(|&i| read_record(&cx, &records[i], ids[i], full_size)).collect();
    for (i, part) in content.into_iter().zip(parts) {
        let mut p = part?;
        let id = p.layer.id;
        p.layer.parent_id = parents[i];
        out.records.insert(id, i);
        if p.layer.kind == LayerKind::Group {
            out.artboards.extend(placed::read_board(&records[i], &p.layer));
        }
        out.styles.extend(p.style.map(|v| (id, v)));
        out.fills.extend(p.fill.map(|v| (id, v)));
        out.deep.extend(p.deep.map(|v| (id, v)));
        out.vector_masks.extend(p.vector.map(|v| (id, v)));
        out.adjustments.extend(p.adjustment.map(|v| (id, v)));
        out.text.extend(p.text.map(|v| (id, v)));
        out.types.extend(p.typed.map(|v| (id, v)));
        out.shapes.extend(p.shape.map(|v| (id, Arc::new(v))));
        out.options.extend(p.options.map(|v| (id, v)));
        out.masks.extend(p.masks.map(|v| (id, v)));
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
        let mut color: Vec<Option<Vec<u8>>> = planes.iter().take(colors).cloned().map(Some).collect();
        if let Some(alpha) = alpha {
            color.iter_mut().flatten().enumerate().for_each(|(c, p)| remove_white(p, alpha, head.mode == Mode::Lab && c > 0, head.depth));
        }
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
    out.comps = Arc::new(read_comps(file, &out));
    out.placed = placed::read(file, &out.records);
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
    pub fn apply(&mut self, session: &mut StudioSession, title: &str) {
        use std::mem::{replace, take};
        let (mode, depth) = (color_mode(self.mode), bit_depth(self.depth));
        let doc = replace(&mut self.doc, Document::new(1, 1, Rgba8::transparent()));
        session.replace_document(doc, title, None);
        session.doc.mode = mode;
        session.doc.depth = depth;
        session.color_mode = mode;
        session.bit_depth = depth;
        if !self.palette.is_empty() {
            session.indexed_palette = self.palette.iter().map(|c| Rgba8::new(c[0], c[1], c[2], 255)).collect();
        }
        session.vector_masks = take(&mut self.vector_masks);
        session.alpha_channels = take(&mut self.alpha_channels);
        session.paths = take(&mut self.paths);
        session.v5.compositor.styles = take(&mut self.styles);
        session.v5.compositor.fills = take(&mut self.fills);
        session.v5.compositor.options = take(&mut self.options);
        session.v5.compositor.masks = take(&mut self.masks);
        session.v5.compositor.global_light = self.global_light;
        session.v5.automate.comps = self.comps.clone();
        session.v5.deep.layers = take(&mut self.deep);
        session.v5.color.document_profile = self.profile.take();
        session.v5.psd.adjustments = Arc::new(take(&mut self.adjustments));
        session.v5.psd.text = Arc::new(take(&mut self.text));
        session.v5.psd.warnings = take(&mut self.warnings);
        add_types(session, &take(&mut self.types));
        session.v5.layout.content.artboards = take(&mut self.artboards);
        session.v5.vector.shapes = take(&mut self.shapes);
        session.v5.formats.metadata = self.metadata.clone();
        let (sources, layers) = take(&mut self.placed);
        if !layers.is_empty() {
            match smart::interchange::import(session, sources, layers) {
                Ok(notes) => session.v5.psd.warnings.extend(notes),
                Err(e) => session.v5.psd.warnings.push(e),
            }
        }
    }

    /// Takes the document of a session that [`Import::apply`] and the other areas changed.
    fn collect(&mut self, session: StudioSession) {
        let v5 = session.v5;
        self.doc = session.doc;
        self.vector_masks = session.vector_masks;
        self.alpha_channels = session.alpha_channels;
        self.paths = session.paths;
        self.styles = v5.compositor.styles;
        self.fills = v5.compositor.fills;
        self.options = v5.compositor.options;
        self.masks = v5.compositor.masks;
        self.global_light = v5.compositor.global_light;
        self.comps = v5.automate.comps;
        self.smart = v5.smart;
        self.artboards = v5.layout.content.artboards;
        self.shapes = v5.vector.shapes;
        self.metadata = v5.formats.metadata;
        self.deep = v5.deep.layers;
        self.profile = v5.color.document_profile;
        self.adjustments = (*v5.psd.adjustments).clone();
        self.text = (*v5.psd.text).clone();
        self.warnings = v5.psd.warnings;
    }
}

/// XMP, EXIF and IPTC data of a file. Damaged parts are left out.
pub fn metadata_of(file: &File) -> Metadata {
    let get = |id: u16| file.resources.get(id);
    Metadata {
        exif: get(1058).and_then(|d| Exif::parse(d)).unwrap_or_default(),
        xmp: get(1060).and_then(|d| xml::parse(d).ok()),
        iptc: get(1028).map(|d| read_iptc(d)).unwrap_or_default(),
    }
}

/// The hash that the typography area uses to find the text of some pixels.
fn pixel_hash(s: &Surface) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64 ^ (u64::from(s.w) << 32 | u64::from(s.h));
    for c in s.data.chunks(8) {
        let mut b = [0u8; 8];
        b[..c.len()].copy_from_slice(c);
        h = (h ^ u64::from_le_bytes(b)).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
    }
    h
}

/// Gives the text of the file to the typography area. The pixels of the file stay until the
/// text changes, so a font that is not installed is not a problem before that.
fn add_types(session: &mut StudioSession, types: &HashMap<u32, TextModel>) {
    let mut list = Vec::new();
    for l in &session.doc.layers {
        let Some(m) = types.get(&l.id) else { continue };
        let s = m.style_at(0);
        let paragraph = m.paragraphs.first().cloned().unwrap_or_default();
        let spec = TypeLayerSpec {
            text: m.text.clone(),
            font: TypeFont::InterRegular,
            size_px: s.size,
            color: Rgba8::new(s.color[0], s.color[1], s.color[2], s.color[3]),
            x: m.transform[4].round() as i32,
            y: m.transform[5].round() as i32,
            line_height: s.leading.map_or(paragraph.auto_leading / 100.0, |v| v / s.size),
            tracking: s.tracking / 1000.0 * s.size,
            align: match paragraph.align {
                Align::Center | Align::JustifyCenter => TextAlign::Center,
                Align::Right | Align::JustifyRight => TextAlign::Right,
                _ => TextAlign::Left,
            },
        };
        session.type_specs.insert(l.id, spec);
        list.push(json!({"id": l.id, "model": m, "hash": pixel_hash(&l.pixels), "offset": [l.offset_x, l.offset_y]}));
    }
    if list.is_empty() {
        return;
    }
    let data = json!({"layers": list, "presets": {}}).to_string().into_bytes();
    if let Err(e) = session.v5.typography.load_chunks(&[Chunk::new("typography", data)]) {
        session.v5.psd.warnings.push(format!("The type layers are not editable: {e}."));
    }
}

/// The document as it was directly after the user opened the file. Other areas also change the
/// session when a file opens, for example its color profile, so this includes their work.
pub fn baseline(session: &StudioSession, source: &super::Source) -> Result<Import, String> {
    let mut out = import_with(&source.file, false, Some(session))?;
    let profile = out.profile.clone();
    let mut s = StudioSession::new_blank("", 1, 1, Rgba8::transparent());
    s.v5 = session.v5.clone();
    s.io = session.io.clone();
    out.apply(&mut s, &session.title);
    s.path = session.path.clone();
    crate::studio5::after_open(&mut s, &source.name, &source.bytes);
    // The session does this after each change of the document. It brings the pixels into the
    // colors of the mode, for example into the gamut of the press. As in the session, the pixels
    // stay as they are when a profile cannot convert them.
    let _ = crate::studio5::deep::sync(&mut s);
    let ids = s.doc.layers.iter().filter(|l| l.kind == LayerKind::Text).map(|l| l.id);
    let types = ids.filter_map(|id| Some((id, typography::model_of(&s, id).ok()?))).collect();
    out.types = types;
    out.collect(s);
    out.converted = profile.is_some() && out.profile.is_some() && out.profile != profile;
    Ok(out)
}
