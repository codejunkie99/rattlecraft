//! Converts the document to a PSD or PSB file.
//!
//! The writer starts with the original file, when there is one. It compares the document with
//! a new import of that file and changes only the parts that are different.

use std::collections::HashSet;
use std::sync::Arc;

use rayon::prelude::*;

use super::adjust::{self, Adjustment};
use super::bytes::{Blob, Put, to_code_page};
use super::codec::{self, Compression};
use super::color::{self, Encoder, Source as Samples, gray8};
use super::effects;
use super::import::{self, Import, LIVE, base_fill, baseline, bit_depth, color_mode, decode_planes};
use super::mask::{MaskInfo, flags};
use super::model::{
    Block, BlockData, Blocks, Channel, File, Header, LayerInfo, LayerRecord, LayerSection, Mode, Rect, Resources, SIGNATURE, Version,
};
use super::path::{PathData, split_name};
use super::pattern::{self, Patterns};
use super::{placed, shape, type_layer};
use crate::rt_core::color::{BitDepth, BlendMode, ColorMode};
use crate::rt_core::doc::{Document, FillSpec, Layer, LayerEffects, LayerKind};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::automate::comps::{self, Comps};
use crate::studio5::blend;
use crate::studio5::compositor::composite_output_deep;
use crate::studio5::compositor::style::{BlendRange, EffectFill, GradientFill, GradientStop, GradientStyle, LayerStyle};
use crate::studio5::deep::DeepBuffer;
use crate::studio5::descriptor::{self, Descriptor, Item};
use crate::studio5::formats::metadata::{Metadata, write_iptc};
use crate::studio5::typography::{self, model::CharStyle};
use crate::studio5::vector::{self, geom::Matrix};

#[derive(Clone, Debug)]
pub struct Options {
    /// `None` selects PSB only when PSD is not possible.
    pub version: Option<Version>,
    /// Write the merged image for programs that do not read layers.
    pub maximize_compatibility: bool,
    pub thumbnail: bool,
    /// False writes one image without layers.
    pub layers: bool,
    /// False ignores the original file, so all parts are new.
    pub preserve: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { version: None, maximize_compatibility: true, thumbnail: true, layers: true, preserve: true }
    }
}

#[derive(Clone, Debug)]
pub struct Output {
    pub bytes: Vec<u8>,
    pub version: Version,
    pub mode: Mode,
    pub depth: u16,
    pub layers: usize,
    pub groups: usize,
    /// Layers with the same bytes as in the original file.
    pub unchanged: usize,
    /// The complete file has the same bytes as the original file.
    pub identical: bool,
    pub warnings: Vec<String>,
}

/// PSD has a limit of 30,000 pixels for each side and of 2 GB for the file.
pub fn decide_version(w: u32, h: u32, size: u64) -> Version {
    if w > 30_000 || h > 30_000 || size > i32::MAX as u64 { Version::Psb } else { Version::Psd }
}

fn json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

fn same_deep(a: Option<&DeepBuffer>, b: Option<&DeepBuffer>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.w == b.w && a.h == b.h && (std::sync::Arc::ptr_eq(&a.rgba, &b.rgba) || a.rgba == b.rgba),
        // A program part without support for high precision removes the buffer. The 8-bit
        // pixels show whether it also changed the layer.
        (_, None) => true,
        (None, Some(_)) => false,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Changes {
    kind: bool,
    /// Name, label and locks. They do not change the picture.
    text: bool,
    look: bool,
    pixels: bool,
    mask: bool,
    mask_switch: bool,
    vector: bool,
    style: bool,
    fill: bool,
    adjustment: bool,
    /// Characters, styles or the transform of a type layer.
    typed: bool,
    /// Place, warp or content of a smart object.
    placed: bool,
    artboard: bool,
    options: bool,
    mask_options: bool,
    comps: bool,
}

impl Changes {
    fn visible(&self) -> bool {
        *self != Self { text: self.text, comps: self.comps, ..Default::default() }
    }
}

fn compare(s: &StudioSession, base: &Import, old: &Layer, new: &Layer) -> Changes {
    let id = &new.id;
    let (a, b) = (&old.flags, &new.flags);
    let pixels = |l: &Layer| l.kind != LayerKind::Shape && l.has_pixels;
    Changes {
        kind: old.kind != new.kind,
        text: old.name != new.name
            || (a.color_label, a.alpha_lock, a.locked_all, a.locked_pixels, a.locked_position)
                != (b.color_label, b.alpha_lock, b.locked_all, b.locked_pixels, b.locked_position),
        look: old.blend != new.blend
            || old.opacity != new.opacity
            || old.fill_opacity != new.fill_opacity
            || a.visible != b.visible
            || a.clipped != b.clipped,
        pixels: pixels(new)
            && (!pixels(old)
                || (old.offset_x, old.offset_y, old.pixels.w, old.pixels.h) != (new.offset_x, new.offset_y, new.pixels.w, new.pixels.h)
                || old.pixels.data != new.pixels.data
                || !same_deep(base.deep.get(id), s.v5.deep.layers.get(id))),
        mask: old.has_mask != new.has_mask || (new.has_mask && old.mask.data != new.mask.data),
        mask_switch: new.has_mask && a.mask_enabled != b.mask_enabled,
        vector: base.vector_masks.get(id).map(|m| &m.data) != s.vector_masks.get(id).map(|m| &m.data),
        style: json(&base.styles.get(id)) != json(&s.v5.compositor.styles.get(id)) || old.effects != new.effects || s.ext_styles.contains_key(id),
        fill: new.kind == LayerKind::Fill && (old.fill != new.fill || json(&base.fills.get(id)) != json(&s.v5.compositor.fills.get(id))),
        adjustment: new.kind == LayerKind::Adjustment
            && (old.adjustment != new.adjustment || base.adjustments.get(id) != s.v5.psd.adjustments.get(id)),
        typed: new.kind == LayerKind::Text && base.types.get(id) != typography::model_of(s, *id).ok().as_ref(),
        placed: new.kind == LayerKind::SmartObject && placed::changed(&base.smart, &s.v5.smart, *id),
        artboard: new.kind == LayerKind::Group && placed::board(&base.artboards, old) != placed::board(&s.v5.layout.content.artboards, new),
        options: json(&base.options.get(id)) != json(&s.v5.compositor.options.get(id)),
        mask_options: base.masks.get(id) != s.v5.compositor.masks.get(id),
        comps: comp_settings(&base.comps, old) != comp_settings(&s.v5.automate.comps, new),
    }
}

/// The settings of one layer in all comps. The offsets are relative to the layer now.
fn comp_settings(c: &Comps, l: &Layer) -> Option<Descriptor> {
    let point = |x: i32, y: i32| {
        let p = Descriptor::new("Pnt ").with("Hrzn", Item::Double(x as f64)).with("Vrtc", Item::Double(y as f64));
        Item::Descriptor(p)
    };
    let settings: Vec<Item> = c
        .list
        .iter()
        .filter_map(|c| {
            let s = c.layers.get(&l.id)?;
            let mut d = Descriptor::new("null");
            if c.visibility {
                d = d.with("enab", Item::Bool(s.visible));
            }
            if c.position {
                d = d.with("Ofst", point(s.x.saturating_sub(l.offset_x), s.y.saturating_sub(l.offset_y)));
            }
            Some(Item::Descriptor(d.with("compList", Item::List(vec![Item::Int(c.id as i32)]))))
        })
        .collect();
    let d = Descriptor::new("null").with("LyrI", Item::Int(l.id as i32)).with("Ofst", point(0, 0));
    (!settings.is_empty()).then(|| d.with("layerSettings", Item::List(settings)))
}

/// Writes the entry `cmls` of the metadata block and keeps the other entries.
fn write_comps(rec: &mut LayerRecord, settings: Option<Descriptor>, wide: bool) {
    let mut list = import::metadata(rec).unwrap_or_default();
    let had = list.len();
    list.retain(|m| &m.0 != b"cmls");
    if settings.is_none() && list.len() == had {
        return;
    }
    if let Some(d) = settings {
        let mut v = Vec::new();
        d.write_versioned(&mut v);
        v.pad(0, 4);
        list.push((*b"cmls", [0; 4], v));
    }
    if list.is_empty() {
        rec.blocks.remove_block(b"shmd");
        return;
    }
    let mut out = Vec::new();
    Put::u32(&mut out, list.len() as u32);
    for (key, copy, data) in list {
        out.put(&SIGNATURE);
        out.put(&key);
        out.put(&copy);
        Put::u32(&mut out, data.len() as u32);
        out.put(&data);
    }
    rec.blocks.set_block(b"shmd", out, wide);
}

/// The order of the layer records from the bottom: the end of a group, its layers, the group.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Entry {
    Layer(usize),
    End(usize),
}

fn order(doc: &Document) -> Vec<Entry> {
    fn add(doc: &Document, parent: u32, seen: &mut HashSet<usize>, out: &mut Vec<Entry>, depth: usize) {
        for (i, l) in doc.layers.iter().enumerate() {
            if l.parent_id != parent || !seen.insert(i) {
                continue;
            }
            if l.kind == LayerKind::Group {
                out.push(Entry::End(i));
                if depth < 64 {
                    add(doc, l.id, seen, out, depth + 1);
                }
            }
            out.push(Entry::Layer(i));
        }
    }
    let (mut seen, mut out) = (HashSet::new(), Vec::new());
    add(doc, 0, &mut seen, &mut out, 0);
    // Layers with a missing or a circular parent go to the top of the document.
    for (i, l) in doc.layers.iter().enumerate() {
        if seen.insert(i) {
            if l.kind == LayerKind::Group {
                out.push(Entry::End(i));
            }
            out.push(Entry::Layer(i));
        }
    }
    out
}

struct Writer<'a> {
    s: &'a StudioSession,
    base: Option<&'a Import>,
    original: Option<&'a File>,
    enc: Encoder<'a>,
    wide: bool,
    /// The mode or the depth is new, so all samples are new.
    force: bool,
}

/// The parts of a new layer that need changes in the document blocks.
struct Written {
    rec: LayerRecord,
    changed: bool,
    warning: Option<String>,
}

fn empty_channel(id: i16) -> Channel {
    Channel { id, data: Blob::new(vec![0, 0]) }
}

fn u32_block(v: u32) -> Vec<u8> {
    v.to_be_bytes().to_vec()
}

fn set_name(rec: &mut LayerRecord, name: &str, wide: bool) {
    let mut short = to_code_page(name);
    short.truncate(255);
    let mut v = Vec::new();
    v.pascal(&short, 4);
    rec.name = Some(v.into());
    let mut v = Vec::new();
    v.unicode(name);
    rec.blocks.set_block(b"luni", v, wide);
}

impl Writer<'_> {
    fn new_record(&self, name: &str, id: u32) -> LayerRecord {
        let mut channels = vec![empty_channel(-1)];
        channels.extend((0..self.enc.colors() as i16).map(empty_channel));
        let mut rec = LayerRecord {
            rect: Rect::default(),
            channels,
            signature: SIGNATURE,
            blend: *b"norm",
            opacity: 255,
            clipping: 0,
            flags: 8,
            filler: 0,
            mask: Some(Blob::default()),
            ranges: Some(effects::ranges_to(&[BlendRange::default(); 4], &[], self.enc.colors()).into()),
            name: None,
            blocks: Vec::new(),
            tail: Blob::default(),
        };
        set_name(&mut rec, name, self.wide);
        for (key, data) in [
            (b"lyid", u32_block(id)),
            (b"clbl", vec![1, 0, 0, 0]),
            (b"infx", vec![0; 4]),
            (b"knko", vec![0; 4]),
            (b"lspf", vec![0; 4]),
            (b"lclr", vec![0; 8]),
            (b"fxrp", vec![0; 16]),
        ] {
            rec.blocks.set_block(key, data, self.wide);
        }
        rec
    }

    fn divider(&self, id: u32) -> LayerRecord {
        let mut rec = self.new_record("</Layer group>", id);
        rec.blocks.set_block(b"lsct", u32_block(3), self.wide);
        rec.flags = 0x18;
        rec
    }

    /// The pixels of a layer that has no buffer, for example a shape.
    fn render(&self, l: &Layer) -> Surface {
        let mut doc = Document::new(1, 1, crate::rt_core::color::Rgba8::transparent());
        (doc.w, doc.h) = (self.s.doc.w, self.s.doc.h);
        let mut l = l.clone();
        (l.opacity, l.fill_opacity, l.blend, l.has_mask) = (255, 255, BlendMode::Normal, false);
        (l.flags.visible, l.flags.clipped, l.parent_id) = (true, false, 0);
        l.effects = LayerEffects::none();
        doc.layers = vec![l];
        crate::studio_pro3::composite_document_fast(&doc, &Default::default(), &self.s.vector_masks)
    }

    fn layer(&self, l: &Layer, patterns: &mut Patterns) -> Result<Written, String> {
        let name = String::from_utf8_lossy(&l.name).to_string();
        let old = self.base.and_then(|b| Some((b, b.doc.layers.iter().find(|o| o.id == l.id)?, *b.records.get(&l.id)?)));
        let (mut rec, ch) = match (old, self.original) {
            (Some((base, o, i)), Some(f)) => (f.records()[i].clone(), compare(self.s, base, o, l)),
            _ => {
                let all = Changes { look: true, text: true, kind: true, ..Default::default() };
                (self.new_record(&name, l.id), all)
            }
        };
        let is_new = old.is_none();
        if ch == Changes::default() && !self.force {
            return Ok(Written { rec, changed: false, warning: None });
        }
        let old_layer = old.map(|o| o.1);
        let wide = self.wide;
        let mut warning = None;
        // Names, locks and blending.
        if old_layer.is_none_or(|o| o.name != l.name) {
            set_name(&mut rec, &name, wide);
        }
        if ch.look {
            (rec.opacity, rec.clipping) = (l.opacity, l.flags.clipped as u8);
            rec.flags = rec.flags & !2 | if l.flags.visible { 0 } else { 2 };
            if old_layer.is_none_or(|o| o.blend != l.blend) {
                let mode = blend::photoshop_mode(l.blend);
                let key = blend::psd_key(mode).unwrap_or(*b"norm");
                rec.blend = if key == *b"pass" { *b"norm" } else { key };
                if l.kind == LayerKind::Group {
                    let nested = rec.blocks.block(b"lsct").is_none() && rec.blocks.block(b"lsdk").is_some();
                    let block = if nested { b"lsdk" } else { b"lsct" };
                    let mut v = rec.blocks.block(block).map_or_else(|| u32_block(1), |d| d.to_vec());
                    if v.len() < 12 {
                        v.resize(4, 0);
                        v.put(&SIGNATURE);
                        v.put(&key);
                    } else {
                        v[8..12].copy_from_slice(&key);
                    }
                    rec.blocks.set_block(block, v, wide);
                }
            }
            if old_layer.map_or(255, |o| o.fill_opacity) != l.fill_opacity {
                rec.blocks.set_block(b"iOpa", vec![l.fill_opacity, 0, 0, 0], wide);
            }
        }
        if ch.text {
            let f = &l.flags;
            let bits = f.alpha_lock as u32 | (f.locked_pixels as u32) << 1 | (f.locked_position as u32) << 2 | (f.locked_all as u32) << 31;
            let before = rec.blocks.block(b"lspf").and_then(|d| super::bytes::Reader::new(d).u32().ok()).unwrap_or(0);
            rec.blocks.set_block(b"lspf", u32_block(before & !0x8000_0007 | bits), wide);
            rec.flags = rec.flags & !1 | f.alpha_lock as u8;
            let mut label = rec.blocks.block(b"lclr").map_or_else(|| vec![0; 8], |d| d.to_vec());
            if label.len() >= 2 {
                label[..2].copy_from_slice(&(f.color_label as u16).to_be_bytes());
                rec.blocks.set_block(b"lclr", label, wide);
            }
        }
        if is_new && l.kind == LayerKind::Group {
            rec.flags |= 0x18;
        }
        // The content. A new kind of layer removes the data of the old kind.
        let same_kind = !ch.kind;
        if ch.kind {
            rec.blocks
                .retain(|b| !LIVE.contains(&&b.key) && !adjust::KEYS.contains(&&b.key) && ![b"selc", b"SoCo", b"GdFl", b"PtFl"].contains(&&b.key));
        }
        match l.kind {
            LayerKind::Group => {
                if self.force {
                    self.clear_pixels(&mut rec);
                }
            }
            LayerKind::Adjustment => {
                if ch.adjustment || ch.kind {
                    let stored = self.s.v5.psd.adjustments.get(&l.id).filter(|_| same_kind);
                    let mut a = stored.cloned().unwrap_or_else(|| Adjustment::from_base(l.adjustment));
                    a.put_base(l.adjustment);
                    let before = self.base.and_then(|b| b.adjustments.get(&l.id)).filter(|_| same_kind);
                    a.write(before, &mut rec.blocks, wide)?;
                }
                if ch.kind || self.force {
                    self.clear_pixels(&mut rec);
                }
            }
            LayerKind::Fill => {
                let before = self.base.and_then(|b| b.fills.get(&l.id)).filter(|_| same_kind);
                let now = self.fill_of(l, before);
                if ch.fill || ch.kind || ch.vector {
                    self.write_fill(&mut rec, before, &now, ch.vector, patterns)?;
                }
                if ch.kind || (self.force && rec.rect.is_empty()) {
                    self.clear_pixels(&mut rec);
                } else if (ch.fill || self.force) && !rec.rect.is_empty() {
                    let r = rec.rect;
                    let img = self.render(l);
                    let full = Rect::new(0, 0, img.w as i32, img.h as i32);
                    let mut part = Surface::new(r.width() as u32, r.height() as u32, crate::rt_core::color::Rgba8::transparent());
                    copy(&img.data, full, &mut part.data, r);
                    self.write_pixels(&mut rec, None, &part, (r.left, r.top), None)?;
                }
            }
            _ => {
                let vector = l.kind == LayerKind::Shape;
                let typed = (l.kind == LayerKind::Text && (ch.typed || ch.kind)).then(|| typography::model_of(self.s, l.id).ok()).flatten();
                let smart = &self.s.v5.smart;
                let object = smart.objects.get(&l.id).filter(|_| l.kind == LayerKind::SmartObject && (ch.placed || ch.kind));
                let object = object.and_then(|o| Some((o, smart.sources.get(&o.source)?)));
                let object = object.filter(|o| placed::available(self.s, self.base.map(|b| &b.smart), o.1));
                if ch.pixels || ch.kind || typed.is_some() || object.is_some() || self.force || (vector && ch != Changes::default()) {
                    let live = LIVE.iter().any(|k| rec.blocks.block(k).is_some());
                    if let Some(m) = &typed {
                        let old = rec.blocks.block(b"TySh").map(|d| d.to_vec());
                        rec.blocks.set_block(b"TySh", type_layer::write(old.as_deref(), m, |s| self.font_name(s))?, wide);
                    } else if let Some((o, source)) = object {
                        let before = self.base.filter(|_| same_kind).and_then(|b| placed::same_content(&b.smart, smart, l.id));
                        placed::write_layer(&mut rec, o, source, before, wide);
                    } else if self.write_shape(&mut rec, l)? {
                        // The blocks of the shape are new.
                    } else if live && ch.pixels {
                        rec.blocks.retain(|b| !LIVE.contains(&&b.key));
                        warning = Some(format!("The layer \"{name}\" has new pixels, so the file has it as a pixel layer."));
                    } else if matches!(l.kind, LayerKind::Text | LayerKind::Shape | LayerKind::SmartObject) && (is_new || ch.kind) {
                        warning = Some(format!("The file has the layer \"{name}\" as a pixel layer."));
                    }
                    let image;
                    let (px, at, deep) = if vector || !l.has_pixels {
                        image = self.render(l);
                        (&image, (0, 0), None)
                    } else {
                        (&l.pixels, (l.offset_x, l.offset_y), self.s.v5.deep.layers.get(&l.id))
                    };
                    let before = old_layer.filter(|o| o.has_pixels && !ch.kind);
                    self.write_pixels(&mut rec, before, px, at, deep)?;
                }
            }
        }
        // Masks.
        if ch.vector {
            for key in [b"vmsk", b"vsms", b"vogk"] {
                rec.blocks.remove_block(key);
            }
        }
        if ch.mask || ch.vector || (self.force && l.has_mask) || (is_new && l.has_mask) {
            self.write_mask(&mut rec, l, ch.vector || is_new)?;
        }
        if ch.mask_switch || (is_new && l.has_mask) {
            let mut info = rec.mask.as_ref().map(|m| MaskInfo::parse(m)).unwrap_or_default();
            let set = |f: u8| f & !flags::DISABLED | if l.flags.mask_enabled { 0 } else { flags::DISABLED };
            info.flags = set(info.flags);
            if let Some(r) = &mut info.real {
                r.flags = set(r.flags);
            }
            rec.mask = Some(info.write().into());
        }
        if ch.mask_options || ch.vector || is_new {
            self.write_mask_options(&mut rec, l.id);
        }
        if ch.artboard || (is_new && l.kind == LayerKind::Group) {
            placed::write_board(&mut rec, placed::board(&self.s.v5.layout.content.artboards, l).as_ref(), wide);
        }
        if ch.options || is_new {
            self.write_options(&mut rec, l.id);
        }
        if ch.comps || is_new {
            write_comps(&mut rec, comp_settings(&self.s.v5.automate.comps, l), wide);
        }
        // Effects.
        if ch.style || is_new {
            let before = self.base.and_then(|b| b.styles.get(&l.id)).filter(|_| !is_new);
            let stored = self.s.v5.compositor.styles.get(&l.id);
            let now = if stored.is_some() && (is_new || json(&before) != json(&stored)) {
                stored.cloned()
            } else {
                let ext = self.s.ext_styles.get(&l.id);
                let mut v = effects::from_base(&l.effects, ext);
                // The effects of the base format have no "Blend If" ranges.
                if ext.is_none()
                    && let Some(b) = before
                {
                    v.get_or_insert_with(LayerStyle::default).blend_if = b.blend_if;
                }
                v
            };
            self.write_style(&mut rec, before, now.as_ref(), patterns);
        }
        Ok(Written { rec, changed: true, warning })
    }

    fn clear_pixels(&self, rec: &mut LayerRecord) {
        rec.rect = Rect::default();
        rec.channels.retain(|c| c.id < -1);
        rec.channels.insert(0, empty_channel(-1));
        for c in 0..self.enc.colors() {
            rec.channels.insert(c + 1, empty_channel(c as i16));
        }
        rec.flags |= 0x18;
    }

    fn fill_of(&self, l: &Layer, before: Option<&EffectFill>) -> EffectFill {
        let c = |c: crate::rt_core::color::Rgba8| [c.r, c.g, c.b];
        if let Some(f) = self.s.v5.compositor.fills.get(&l.id)
            && (json(&Some(f)) != json(&before) || base_fill(f) == l.fill)
        {
            return f.clone();
        }
        let gradient = |a, b, style, angle: i32| {
            let stop = |pos, color| GradientStop { pos, color, opacity: 1.0 };
            EffectFill::Gradient(GradientFill {
                stops: vec![stop(0.0, a), stop(1.0, b)],
                style,
                angle_deg: -angle as f32,
                scale: 1.0,
                reverse: false,
                align_with_layer: true,
                dither: false,
                smoothness: 0.0,
            })
        };
        match l.fill {
            FillSpec::Solid { color } => EffectFill::Color(c(color)),
            FillSpec::LinearGradient { start, end, angle_deg } => gradient(c(start), c(end), GradientStyle::Linear, angle_deg),
            FillSpec::RadialGradient { inner, outer } => gradient(c(inner), c(outer), GradientStyle::Radial, 0),
        }
    }

    fn write_fill(
        &self,
        rec: &mut LayerRecord,
        before: Option<&EffectFill>,
        now: &EffectFill,
        no_shape: bool,
        patterns: &mut Patterns,
    ) -> Result<(), String> {
        let shape = rec.blocks.block(b"vscg").filter(|_| !no_shape).is_some();
        let mut fill = |f| {
            let (key, mut d) = effects::fill_layer_to(f, patterns);
            color::encode_colors(&mut d, self.enc.depth);
            (key, d)
        };
        let ((key, new), old) = (fill(now), before.map(fill));
        let mut data = None;
        if let (Some((old_key, old)), Some((file_key, bytes))) = (old, import::fill_block(rec))
            && old_key == key
            && &file_key == key
        {
            data = descriptor::patch_versioned(&bytes, &old, &new).ok();
        }
        let data = data.unwrap_or_else(|| {
            let mut v = Vec::new();
            new.write_versioned(&mut v);
            v
        });
        for k in [b"SoCo", b"GdFl", b"PtFl"] {
            if shape || k != key {
                rec.blocks.remove_block(k);
            }
        }
        if shape {
            rec.blocks.set_block(b"vscg", [&key[..], &data].concat(), self.wide);
        } else {
            for k in [b"vscg", b"vstk", b"vogk"] {
                rec.blocks.remove_block(k);
            }
            rec.blocks.set_block(key, data, self.wide);
        }
        Ok(())
    }

    /// Writes the data of a shape layer that is new or different. `false`: there is no such data.
    fn write_shape(&self, rec: &mut LayerRecord, l: &Layer) -> Result<bool, String> {
        let mut new = match self.s.v5.vector.shapes.get(&l.id) {
            Some(v) => (**v).clone(),
            None if l.kind == LayerKind::Shape => vector::simple::layer(&l.shape),
            None => return Ok(false),
        };
        let d = (l.offset_x.saturating_sub(new.offset.0), l.offset_y.saturating_sub(new.offset.1));
        if d != (0, 0) {
            new.transform(Matrix::translate(d.0 as f64, d.1 as f64))?;
            new.offset = (l.offset_x, l.offset_y);
        }
        // The same data with other pixels: the user painted on the layer.
        if self.base.and_then(|b| b.shapes.get(&l.id)).is_some_and(|b| **b == new) {
            return Ok(false);
        }
        shape::write(rec, &new, (self.s.doc.w, self.s.doc.h), self.wide, self.enc.depth)
    }

    /// The PostScript name of a font. The name of a missing font comes from the file.
    fn font_name(&self, s: &CharStyle) -> String {
        let r = typography::library(self.s).resolve(&s.family, &s.style, &s.axis_values());
        if r.family_found { r.instance.font.info.postscript.clone() } else { s.family.clone() }
    }

    fn write_options(&self, rec: &mut LayerRecord, id: u32) {
        let old = import::blend_options(rec);
        let new = self.s.v5.compositor.options.get(&id).cloned().unwrap_or_default();
        let on = |v: bool| v as u8;
        for (key, a, b) in [
            (b"knko", old.knockout as u8, new.knockout as u8),
            (b"clbl", on(old.blend_clipped_as_group), on(new.blend_clipped_as_group)),
            (b"infx", on(old.blend_interior_as_group), on(new.blend_interior_as_group)),
            (b"tsly", on(old.transparency_shapes_layer), on(new.transparency_shapes_layer)),
            (b"lmgm", on(old.layer_mask_hides_effects), on(new.layer_mask_hides_effects)),
            (b"vmgm", on(old.vector_mask_hides_effects), on(new.vector_mask_hides_effects)),
        ] {
            if a != b {
                rec.blocks.set_block(key, vec![b, 0, 0, 0], self.wide);
            }
        }
        if old.channels != new.channels {
            let list: Vec<u8> = (0..3u32).filter(|i| !new.channels[*i as usize]).flat_map(u32::to_be_bytes).collect();
            rec.blocks.set_block(b"brst", list, self.wide);
        }
    }

    fn write_mask_options(&self, rec: &mut LayerRecord, id: u32) {
        let new = self.s.v5.compositor.masks.get(&id).copied().unwrap_or_default();
        let mut info = rec.mask.as_ref().map(|m| MaskInfo::parse(m)).unwrap_or_default();
        let density = |v: f32| (v < 1.0).then(|| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        let feather = |v: f32| (v > 0.0).then_some(v as f64);
        let p = &mut info.parameters;
        (p.user_density, p.user_feather) = (density(new.density), feather(new.feather));
        // Without its path, the vector mask is a part of the user mask.
        let path = rec.blocks.block(b"vmsk").or(rec.blocks.block(b"vsms")).is_some();
        let vector = path.then_some((new.vector_density, new.vector_feather));
        (p.vector_density, p.vector_feather) = vector.map_or((None, None), |v| (density(v.0), feather(v.1)));
        info.flags = info.flags & !flags::RELATIVE | if new.linked { 0 } else { flags::RELATIVE };
        if info.present {
            rec.mask = Some(info.write().into());
        }
        for key in [b"vmsk", b"vsms"] {
            if let Some(mut d) = rec.blocks.block(key).filter(|d| d.len() >= 8).map(|d| d.to_vec()) {
                d[7] = d[7] & !6 | if new.vector_linked { 0 } else { 2 } | if new.vector_enabled { 0 } else { 4 };
                rec.blocks.set_block(key, d, self.wide);
            }
        }
    }

    fn write_style(&self, rec: &mut LayerRecord, before: Option<&LayerStyle>, now: Option<&LayerStyle>, patterns: &mut Patterns) {
        let ranges = now.map_or([BlendRange::default(); 4], |s| s.blend_if);
        if before.map_or([BlendRange::default(); 4], |s| s.blend_if) != ranges {
            let data = effects::ranges_to(&ranges, rec.ranges.as_deref().unwrap_or(&[]), self.enc.colors());
            rec.ranges = Some(data.into());
        }
        let Some(style) = now.filter(|s| effects::has_effects(s)) else {
            for key in [b"lfx2", b"lmfx", b"lfxs", b"lrFX"] {
                rec.blocks.remove_block(key);
            }
            return;
        };
        let many = effects::is_multi(style) || rec.blocks.block(b"lmfx").is_some();
        for (key, multi) in [(b"lmfx", true), (b"lfx2", false)] {
            if multi && !many {
                continue;
            }
            let mut descriptor = |s| {
                let mut d = effects::to_descriptor(s, multi, patterns);
                color::encode_colors(&mut d, self.enc.depth);
                d
            };
            let new = descriptor(style);
            let mut data = None;
            if let (Some(before), Some(bytes)) = (before, rec.blocks.block(key).filter(|b| b.len() > 4)) {
                data = descriptor::patch_versioned(&bytes[4..], &descriptor(before), &new).ok();
            }
            let mut v = vec![0; 4];
            match data {
                Some(d) => v.extend(d),
                None => new.write_versioned(&mut v),
            }
            rec.blocks.set_block(key, v, self.wide);
        }
        rec.blocks.remove_block(b"lfxs");
        if rec.blocks.block(b"lrFX").is_some() {
            rec.blocks.set_block(b"lrFX", effects::write_old(style), self.wide);
        }
    }

    /// Writes the user mask. `with_vector` includes a mask of the session that the file cannot
    /// have as a path.
    fn write_mask(&self, rec: &mut LayerRecord, l: &Layer, with_vector: bool) -> Result<(), String> {
        rec.channels.retain(|c| c.id >= -1);
        let vector = self.s.vector_masks.get(&l.id).filter(|_| with_vector);
        let (w, h) = (self.s.doc.w, self.s.doc.h);
        let mut m = match (l.has_mask, vector) {
            (false, None) => {
                rec.mask = Some(Blob::default());
                return Ok(());
            }
            (true, None) => l.mask.clone(),
            (false, Some(v)) => v.clone(),
            (true, Some(v)) => {
                let mut m = l.mask.clone();
                m.data.iter_mut().zip(&v.data).for_each(|(a, b)| *a = ((*a as u32 * *b as u32 + 127) / 255) as u8);
                m
            }
        };
        if (m.w, m.h) != (w, h) {
            // The base format uses 0 outside of a small mask.
            let mut full = Mask8::new(w, h, 0);
            (full.w, full.h) = (w, h);
            full.data = vec![0; w as usize * h as usize];
            for y in 0..m.h.min(h) as usize {
                let n = m.w.min(w) as usize;
                full.data[y * w as usize..][..n].copy_from_slice(&m.data[y * m.w as usize..][..n]);
            }
            m = full;
        }
        let first = m.data.first().copied().unwrap_or(0);
        let default = if first == 255 { 255 } else { 0 };
        let r = bounds(&m.data, w as usize, 1, |v| v[0] != default);
        let mut plane = vec![0u8; r.width() * r.height()];
        for y in 0..r.height() {
            let from = (y + r.top as usize) * w as usize + r.left as usize;
            plane[y * r.width()..][..r.width()].copy_from_slice(&m.data[from..from + r.width()]);
        }
        let mut info = rec.mask.as_ref().map(|m| MaskInfo::parse(m)).unwrap_or_default();
        (info.present, info.rect, info.default_color, info.real) = (true, r, default, None);
        info.flags &= !(flags::FROM_VECTOR | flags::DISABLED | flags::INVERT);
        info.flags |= if l.flags.mask_enabled || !l.has_mask { 0 } else { flags::DISABLED };
        if info.parameters.is_empty() {
            info.flags &= !flags::PARAMETERS;
        }
        rec.mask = Some(info.write().into());
        let data = self.encode(&widen(&plane, self.enc.depth), r.width(), r.height());
        rec.channels.push(Channel { id: -2, data: data.into() });
        Ok(())
    }

    /// A command that works with 8 bits changes only the 8-bit pixels. So the precise value is
    /// valid only when both have the same color.
    fn precise(&self, mut deep: Vec<f32>, rgba: &[u8]) -> Vec<f32> {
        deep.par_chunks_exact_mut(4).zip(rgba.par_chunks_exact(4)).for_each(|(d, p)| {
            let near = self.enc.flatten([d[0], d[1], d[2], d[3]]);
            if near.iter().zip(p).any(|(a, b)| a.abs_diff(*b) > 1) {
                d.copy_from_slice(&self.enc.deepen([p[0], p[1], p[2], p[3]]));
            }
        });
        deep
    }

    fn encode(&self, plane: &[u8], w: usize, h: usize) -> Vec<u8> {
        let method = if self.enc.depth == 8 { Compression::Rle } else { Compression::ZipPrediction };
        if w * h == 0 { vec![0, 0] } else { codec::encode_with_code(method, plane, w, h, self.enc.depth, self.wide) }
    }

    fn write_pixels(
        &self,
        rec: &mut LayerRecord,
        before: Option<&Layer>,
        px: &Surface,
        at: (i32, i32),
        deep: Option<&DeepBuffer>,
    ) -> Result<(), String> {
        let full = Rect::new(at.0, at.1, px.w as i32, px.h as i32);
        let deep = deep.filter(|d| self.enc.depth > 8 && (d.w, d.h) == (px.w, px.h));
        let same_place = before.is_some_and(|b| full == Rect::new(b.offset_x, b.offset_y, b.pixels.w as i32, b.pixels.h as i32));
        let keep = same_place && rec.rect == full && !self.force;
        let r = if keep {
            full
        } else {
            let b = bounds(&px.data, px.w as usize, 4, |v| v[3] != 0);
            Rect { left: b.left + at.0, right: b.right + at.0, top: b.top + at.1, bottom: b.bottom + at.1 }
        };
        let mut rgba = vec![0u8; r.width() * r.height() * 4];
        copy(&px.data, full, &mut rgba, r);
        let deep = deep.map(|d| {
            let mut v = vec![0f32; rgba.len()];
            copy(d.rgba.as_slice(), full, &mut v, r);
            self.precise(v, &rgba)
        });
        let mut planes = self.enc.planes(Samples { rgba: &rgba, deep: deep.as_deref() })?;
        // Pixels without a change keep the samples of the file. Damaged samples cannot stay.
        if keep
            && let (Some(b), Some(f)) = (before, self.original)
            && let Ok((colors, alpha)) = decode_planes(f, rec)
        {
            let old_deep = self.base.and_then(|i| i.deep.get(&b.id)).map(|d| d.rgba.as_slice());
            let equal = same_pixels(&b.pixels.data, &rgba, old_deep, deep.as_deref());
            keep_samples(&mut planes, colors.iter().chain([&alpha]).map(Option::as_ref), &equal, self.enc.depth);
        }
        let alpha = planes.pop().ok_or("the layer has no transparency")?;
        let opaque = rgba.chunks_exact(4).all(|p| p[3] == 255) && !rgba.is_empty();
        let mut list = Vec::new();
        // The background of a document has no transparency channel.
        if rec.channel(-1).is_some() || !opaque {
            list.push((-1, alpha));
        }
        list.extend(planes.into_iter().enumerate().map(|(i, p)| (i as i16, p)));
        let new: Vec<Channel> = list.into_par_iter().map(|(id, p)| Channel { id, data: self.encode(&p, r.width(), r.height()).into() }).collect();
        let extra: Vec<Channel> = rec.channels.iter().filter(|c| c.id < -1).cloned().collect();
        rec.rect = r;
        rec.channels = new.into_iter().chain(extra).collect();
        rec.flags &= !0x10;
        Ok(())
    }
}

/// For each pixel: true when it has the same value in the original file.
fn same_pixels(old: &[u8], new: &[u8], old_deep: Option<&[f32]>, deep: Option<&[f32]>) -> Vec<bool> {
    let deep = old_deep.zip(deep).filter(|(a, b)| a.len() == b.len() && a.len() == new.len());
    (0..old.len().min(new.len()) / 4)
        .into_par_iter()
        .map(|i| {
            let at = i * 4..i * 4 + 4;
            old[at.clone()] == new[at.clone()] && deep.is_none_or(|(a, b)| a[at.clone()] == b[at.clone()])
        })
        .collect()
}

/// Copies the samples of the original planes for all pixels in `equal`.
fn keep_samples<'a>(planes: &mut [Vec<u8>], old: impl Iterator<Item = Option<&'a Vec<u8>>>, equal: &[bool], depth: u16) {
    let size = depth.div_ceil(8) as usize;
    for (plane, old) in planes.iter_mut().zip(old) {
        let Some(old) = old.filter(|o| o.len() == plane.len()) else { continue };
        for (i, _) in equal.iter().enumerate().filter(|e| *e.1) {
            plane[i * size..][..size].copy_from_slice(&old[i * size..][..size]);
        }
    }
}

/// Copies the common part of two images with 4 values for each pixel.
fn copy<T: Copy>(src: &[T], from: Rect, dst: &mut [T], to: Rect) {
    let (left, right) = (from.left.max(to.left), from.right.min(to.right));
    if left >= right {
        return;
    }
    let n = (right - left) as usize * 4;
    for y in from.top.max(to.top)..from.bottom.min(to.bottom) {
        let a = ((y - from.top) as usize * from.width() + (left - from.left) as usize) * 4;
        let b = ((y - to.top) as usize * to.width() + (left - to.left) as usize) * 4;
        dst[b..b + n].copy_from_slice(&src[a..a + n]);
    }
}

/// The smallest rectangle with all values for which `used` is true.
fn bounds(data: &[u8], w: usize, size: usize, used: impl Fn(&[u8]) -> bool) -> Rect {
    let mut r = Rect { top: i32::MAX, left: i32::MAX, bottom: 0, right: 0 };
    for (y, row) in data.chunks_exact((w * size).max(1)).enumerate() {
        if let Some(x) = row.chunks_exact(size).position(&used) {
            let last = row.chunks_exact(size).rposition(&used).unwrap_or(x);
            r.top = r.top.min(y as i32);
            r.bottom = y as i32 + 1;
            r.left = r.left.min(x as i32);
            r.right = r.right.max(last as i32 + 1);
        }
    }
    if r.bottom == 0 { Rect::default() } else { r }
}

/// 8-bit values with the depth of the file.
fn widen(plane: &[u8], depth: u16) -> Vec<u8> {
    match depth {
        16 => plane.iter().flat_map(|v| [*v, *v]).collect(),
        32 => plane.iter().flat_map(|v| (*v as f32 / 255.0).to_be_bytes()).collect(),
        _ => plane.to_vec(),
    }
}

fn plain(l: &Layer, w: u32, h: u32) -> bool {
    l.kind == LayerKind::Raster
        && l.has_pixels
        && (l.pixels.w, l.pixels.h, l.offset_x, l.offset_y) == (w, h, 0, 0)
        && (l.opacity, l.fill_opacity, l.has_mask, l.flags.visible) == (255, 255, false, true)
        && matches!(l.blend, BlendMode::Normal | BlendMode::PassThrough)
}

/// True when the document and the import have the same content.
fn document_parts(s: &StudioSession, b: &Import) -> [bool; 7] {
    let d = &s.doc;
    let guides = |d: &Document| d.guides.iter().map(|g| (g.horizontal, g.pos_px)).collect::<Vec<_>>();
    let alpha = |l: &[crate::studio_pro3::AlphaChannel]| l.iter().map(|a| (a.name.clone(), a.mask.data.clone())).collect::<Vec<_>>();
    [
        guides(d) == guides(&b.doc),
        d.ppi == b.doc.ppi,
        s.v5.color.document_profile.as_deref() == b.profile.as_deref(),
        alpha(&s.alpha_channels) == alpha(&b.alpha_channels),
        s.paths == b.paths,
        s.v5.compositor.global_light == b.global_light,
        comps::psd_resource(&s.v5.automate.comps) == comps::psd_resource(&b.comps),
    ]
}

fn mode_of(s: &StudioSession, base: Option<&Import>) -> (Mode, u16) {
    let mut mode = match s.color_mode {
        ColorMode::Rgb => Mode::Rgb,
        ColorMode::Gray => Mode::Gray,
        ColorMode::Cmyk => Mode::Cmyk,
        ColorMode::Lab => Mode::Lab,
        ColorMode::Indexed => Mode::Indexed,
        ColorMode::Bitmap => Mode::Bitmap,
    };
    if let Some(b) = base.filter(|b| color_mode(b.mode) == s.color_mode) {
        mode = b.mode;
    }
    let depth = match (s.bit_depth, mode) {
        (_, Mode::Bitmap) => 1,
        (_, Mode::Indexed) | (BitDepth::U8, _) => 8,
        (BitDepth::U16, _) => 16,
        // The format has 32 bits only for light values: RGB and gray.
        (_, Mode::Rgb | Mode::Gray) => 32,
        _ => 16,
    };
    (mode, depth)
}

/// Writes the document of the session.
pub fn export(s: &StudioSession, opt: &Options) -> Result<Output, String> {
    let source = s.v5.psd.source.as_ref().filter(|_| opt.preserve);
    let base = source.map(|f| baseline(s, f)).transpose()?;
    let base = base.as_ref();
    let (w, h) = (s.doc.w, s.doc.h);
    let (mut mode, mut depth) = mode_of(s, base);
    let mut warnings = Vec::new();
    let entries = order(&s.doc);

    // The same document gives the same bytes.
    let same_order = base.is_some_and(|b| b.doc.layers.iter().map(|l| (l.id, l.parent_id)).eq(s.doc.layers.iter().map(|l| (l.id, l.parent_id))));
    let same_size = base.is_some_and(|b| (b.doc.w, b.doc.h) == (w, h));
    let parts = base.map(|b| document_parts(s, b));
    let look = |b: &Import| -> Vec<Changes> { s.doc.layers.par_iter().zip(&b.doc.layers).map(|(l, o)| compare(s, b, o, l)).collect() };
    let changes = base.filter(|_| same_order).map(look);
    let same_kind = base.is_some_and(|b| b.mode == mode && (b.depth == depth || bit_depth(b.depth) == bit_depth(depth)));
    if let (Some(f), Some(b), Some(changes)) = (source, base, &changes)
        && opt.layers
        && same_size
        && same_kind
        && parts == Some([true; 7])
        && base.is_some_and(|b| b.metadata == s.v5.formats.metadata)
        && changes.iter().all(|c| *c == Changes::default())
        && opt.version.is_none_or(|v| v == f.file.header.version)
    {
        return Ok(Output {
            bytes: f.bytes.to_vec(),
            version: f.file.header.version,
            mode: f.file.header.mode,
            depth: f.file.header.depth,
            layers: s.doc.layers.iter().filter(|l| l.kind != LayerKind::Group).count(),
            groups: s.doc.layers.iter().filter(|l| l.kind == LayerKind::Group).count(),
            unchanged: b.records.len(),
            identical: true,
            warnings,
        });
    }
    // The parts of the original file have the colors from before the conversion.
    if base.is_some_and(|b| b.converted) {
        let mut out = export(s, &Options { preserve: false, ..opt.clone() })?;
        out.warnings.push("The colors changed when the file opened, so all parts of this file are new.".into());
        return Ok(out);
    }

    // One plain layer can be a file without layers.
    let one = s.doc.layers.first().filter(|l| {
        s.doc.layers.len() == 1
            && plain(l, w, h)
            && !s.v5.compositor.styles.contains_key(&l.id)
            && !s.ext_styles.contains_key(&l.id)
            && l.effects == LayerEffects::none()
            // A file without layers cannot have transparent pixels.
            && (!opt.layers || l.pixels.data.par_chunks_exact(4).all(|p| p[3] == 255))
    });
    let was_flat = base.is_some_and(|b| b.flat);
    let flat = !opt.layers || (one.is_some() && (was_flat || matches!(mode, Mode::Bitmap | Mode::Indexed)));
    if !flat && matches!(mode, Mode::Bitmap | Mode::Indexed) {
        warnings.push(format!("The mode {} has no layers. The file has a different mode.", mode.name()));
        (mode, depth) = (if mode == Mode::Bitmap { Mode::Gray } else { Mode::Rgb }, 8);
    }
    if mode == Mode::Multichannel {
        warnings.push("The document has changes, so the multichannel file becomes an RGB file.".into());
        mode = Mode::Rgb;
    }
    let mut version = opt.version.unwrap_or_else(|| source.map_or(Version::Psd, |f| f.file.header.version));
    if opt.version.is_none() && decide_version(w, h, 0) == Version::Psb {
        version = Version::Psb;
    }
    if w > version.max_side() || h > version.max_side() {
        return Err(format!("A {} file can have up to {} pixels on each side. Use .psb.", version.name(), version.max_side()));
    }

    let palette: Vec<[u8; 3]> = if mode == Mode::Indexed { palette_of(s, base) } else { Vec::new() };
    let mut file = match source {
        Some(f) => f.file.clone(),
        None => skeleton(s),
    };
    file.convert(version)?;
    let wide = version.wide();
    let force = source.is_none() || file.header.mode != mode || file.header.depth != depth;
    if force {
        if mode != Mode::Duotone {
            file.color_data = Blob::default();
        }
        if mode == Mode::Indexed {
            let mut v: Vec<u8> = (0..3).flat_map(|c| (0..256).map(move |i| (c, i))).map(|(c, i)| palette.get(i).map_or(0, |p| p[c])).collect();
            v.truncate(768);
            file.color_data = v.into();
        }
        for key in [b"Mt16", b"Mt32", b"Mtrn"] {
            file.layers.blocks.remove_block(key);
        }
    }
    file.header = Header { version, width: w, height: h, mode, depth, ..file.header };

    let converted;
    let original = match source {
        Some(f) if f.file.header.version != version => {
            let mut c = f.file.clone();
            c.convert(version)?;
            converted = c;
            Some(&converted)
        }
        Some(f) => Some(&f.file),
        None => None,
    };
    let writer = Writer { s, base, original, enc: Encoder { session: s, mode, depth, palette }, wide, force };
    let mut unchanged = 0;
    if flat {
        file.layers = LayerSection::default();
    } else {
        let mut patterns = original.map(import::patterns).unwrap_or_default();
        let mut records = Vec::with_capacity(entries.len());
        let mut ids: HashSet<u32> = s.doc.layers.iter().map(|l| l.id).collect();
        if let Some(f) = original {
            let id = |r: &LayerRecord| r.blocks.block(b"lyid").and_then(|d| super::bytes::Reader::new(d).u32().ok());
            ids.extend(f.records().iter().filter_map(id));
        }
        let mut next = ids.iter().max().map_or(1, |v| v.saturating_add(1)).max(s.doc.next_layer_id);
        let mut selected = 0;
        for e in &entries {
            match *e {
                Entry::End(i) => {
                    let id = s.doc.layers[i].id;
                    let old = original.filter(|_| !force).and_then(|f| f.records().get(*base?.dividers.get(&id)?));
                    records.push(old.cloned().unwrap_or_else(|| {
                        next += 1;
                        writer.divider(next - 1)
                    }));
                }
                Entry::Layer(i) => {
                    let w = writer.layer(&s.doc.layers[i], &mut patterns)?;
                    unchanged += !w.changed as usize;
                    warnings.extend(w.warning);
                    if i == s.doc.active_layer {
                        selected = records.len();
                    }
                    records.push(w.rec);
                }
            }
        }
        add_patterns(&mut file, &patterns, wide);
        placed::write_files(s, base.map(|b| &b.smart), &mut file, wide)?;
        let structure = !same_order || was_flat || records.len() != original.map_or(0, |f| f.records().len());
        if structure {
            let r = &mut file.resources;
            r.set(1024, (selected.min(65535) as u16).to_be_bytes().to_vec());
            r.set(1026, vec![0; records.len() * 2]);
            r.set(1072, vec![1; records.len()]);
            if let Some(l) = s.doc.layers.get(s.doc.active_layer) {
                r.set(1069, [&1u16.to_be_bytes()[..], &l.id.to_be_bytes()].concat());
            }
            r.set(1044, next.to_be_bytes().to_vec());
        }
        let info = LayerInfo { present: true, merged_alpha: false, layers: records, tail: Blob::default() };
        set_layers(&mut file, info, depth, wide, force)?;
        if s.doc.layers.iter().any(|l| l.kind == LayerKind::Text) && unchanged < s.doc.layers.len() {
            // The document has a copy of all text that is not correct after a change.
            let text = |l: &&Layer| l.kind == LayerKind::Text;
            let keep =
                changes.as_ref().is_some_and(|c| s.doc.layers.iter().zip(c).filter(|(l, _)| text(l)).all(|(_, c)| !c.pixels && !c.kind && !c.typed));
            if !keep {
                file.layers.blocks.remove_block(b"Txt2");
            }
        }
    }

    write_resources(s, &mut file, parts);
    if base.is_none_or(|b| b.metadata != s.v5.formats.metadata) {
        let none = Metadata::default();
        write_metadata(&s.v5.formats.metadata, base.map_or(&none, |b| &b.metadata), &mut file);
    }
    // The merged image is new when a visible part of the document is different.
    let visible = force
        || parts.is_none_or(|p| !p[5])
        || !same_size
        || !same_order
        || flat != was_flat
        || parts.is_none_or(|p| !p[3])
        || changes.as_ref().is_none_or(|c| c.iter().any(Changes::visible));
    if visible || !opt.maximize_compatibility {
        write_merged(s, &mut file, &writer, opt, flat, if flat { one } else { None })?;
    } else if let (Some(old), Some(info)) = (original.and_then(File::layer_info).map(|l| l.merged_alpha), file.layer_info_mut()) {
        info.merged_alpha = old;
    }
    let mut bytes = file.write()?;
    if version == Version::Psd && decide_version(w, h, bytes.len() as u64) == Version::Psb {
        if opt.version.is_some() {
            return Err("The file is larger than the 2 GB limit of PSD. Use .psb.".into());
        }
        file.convert(Version::Psb)?;
        version = Version::Psb;
        bytes = file.write()?;
    }
    let groups = s.doc.layers.iter().filter(|l| l.kind == LayerKind::Group).count();
    let layers = if flat { 0 } else { s.doc.layers.len() - groups };
    Ok(Output { bytes, version, mode, depth, layers, groups: if flat { 0 } else { groups }, unchanged, identical: false, warnings })
}

fn palette_of(s: &StudioSession, base: Option<&Import>) -> Vec<[u8; 3]> {
    if let Some(b) = base.filter(|b| !b.palette.is_empty()) {
        return b.palette.clone();
    }
    let mut p: Vec<[u8; 3]> = s.indexed_palette.iter().take(256).map(|c| [c.r, c.g, c.b]).collect();
    if p.is_empty() {
        // 216 colors with equal steps, then 40 levels of gray.
        p = (0..216).map(|i| [i / 36 % 6, i / 6 % 6, i % 6].map(|v| (v * 51) as u8)).collect();
        p.extend((0..40).map(|i| [(i * 255 / 39) as u8; 3]));
    }
    p
}

/// The parts of a new file that do not come from the document.
fn skeleton(s: &StudioSession) -> File {
    let mut resources = Resources::default();
    resources.set(1037, 120i32.to_be_bytes().to_vec());
    resources.set(1049, 30i32.to_be_bytes().to_vec());
    let header = Header { version: Version::Psd, reserved: [0; 6], channels: 3, height: s.doc.h, width: s.doc.w, depth: 8, mode: Mode::Rgb };
    File { header, color_data: Blob::default(), resources, layers: LayerSection::default(), image: Blob::default() }
}

/// 16-bit and 32-bit layers are in a block of the document.
fn set_layers(file: &mut File, mut info: LayerInfo, depth: u16, wide: bool, force: bool) -> Result<(), String> {
    // The length of this part is a multiple of 4.
    let mut head = info.clone();
    let mut size = 0;
    for c in head.layers.iter_mut().flat_map(|l| &mut l.channels) {
        size += c.data.len();
        c.data = Blob::default();
    }
    let mut bytes = Vec::new();
    head.write(&mut bytes, wide)?;
    size += bytes.len();
    info.tail = Blob::new(vec![0; size.next_multiple_of(4) - size]);
    let key = match depth {
        16 => Some(*b"Lr16"),
        32 => Some(*b"Lr32"),
        _ => None,
    };
    let is_layers = |b: &Block| matches!(b.data, BlockData::Layers(_));
    let place = file.layers.blocks.iter().position(is_layers);
    let in_main = !force && file.layers.main.as_ref().is_some_and(|m| !m.layers.is_empty());
    match (key, place) {
        (Some(k), Some(i)) if file.layers.blocks[i].key == k => file.layers.blocks[i].data = BlockData::Layers(info),
        (Some(k), _) if !in_main => {
            file.layers.blocks.retain(|b| !is_layers(b));
            file.layers.main = Some(LayerInfo::default());
            let mut b = Block::new(&k, Vec::new(), wide);
            b.data = BlockData::Layers(info);
            file.layers.blocks.insert(0, b);
        }
        _ => {
            file.layers.blocks.retain(|b| !is_layers(b));
            file.layers.main = Some(info);
        }
    }
    if file.layers.global_mask.is_none() {
        file.layers.global_mask = Some(Blob::default());
    }
    Ok(())
}

fn add_patterns(file: &mut File, patterns: &Patterns, wide: bool) {
    let new: Vec<u8> = patterns.list[patterns.known.min(patterns.list.len())..]
        .iter()
        .filter_map(|p| Some(pattern::write(&p.id, &p.name, p.tile.as_deref()?)))
        .flatten()
        .collect();
    if !new.is_empty() {
        let mut data = file.layers.blocks.block(b"Patt").map(|d| d.to_vec()).unwrap_or_default();
        data.extend(new);
        file.layers.blocks.set_block(b"Patt", data, wide);
    }
}

/// Writes the parts that are different from `old`, the metadata of the original file. The other
/// parts keep their bytes. A part that the user removed goes away.
fn write_metadata(m: &Metadata, old: &Metadata, file: &mut File) {
    let exif = (!m.exif.is_empty()).then(|| m.exif.to_bytes());
    let iptc = (!m.iptc.is_empty()).then(|| write_iptc(&m.iptc));
    let r = &mut file.resources;
    for (id, same, data) in [(1060, m.xmp == old.xmp, m.xmp_bytes()), (1058, m.exif == old.exif, exif), (1028, m.iptc == old.iptc, iptc)] {
        match data {
            _ if same => {}
            Some(d) => r.set(id, d),
            None => r.remove(id),
        }
    }
    if m.iptc != old.iptc {
        // This digest belongs to the old IPTC data.
        r.remove(1061);
    }
}

fn write_resources(s: &StudioSession, file: &mut File, same: Option<[bool; 7]>) {
    let [guides, ppi, profile, alpha, paths, light, comps] = same.unwrap_or([false; 7]);
    let r = &mut file.resources;
    if !light {
        let l = &s.v5.compositor.global_light;
        r.set(1037, (l.angle_deg.round() as i32).to_be_bytes().to_vec());
        r.set(1049, (l.altitude_deg.round() as i32).to_be_bytes().to_vec());
    }
    if !comps {
        match comps::psd_resource(&s.v5.automate.comps) {
            Some(d) => r.set(1065, d),
            None => r.remove(1065),
        }
    }
    if !guides {
        let mut v = r.get(1032).filter(|d| d.len() >= 12).map(|d| d[..12].to_vec()).unwrap_or_default();
        if v.is_empty() {
            [1, 576, 576].into_iter().for_each(|x| Put::u32(&mut v, x));
        }
        Put::u32(&mut v, s.doc.guides.len() as u32);
        for g in &s.doc.guides {
            Put::i32(&mut v, g.pos_px.saturating_mul(32));
            v.push(g.horizontal as u8);
        }
        r.set(1032, v);
    }
    if !ppi {
        let mut v = r.get(1005).filter(|d| d.len() >= 16).map_or_else(|| vec![0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 1], |d| d.to_vec());
        let fixed = (s.doc.ppi.clamp(1, 32767) << 16).to_be_bytes();
        v[..4].copy_from_slice(&fixed);
        v[8..12].copy_from_slice(&fixed);
        r.set(1005, v);
    }
    if !profile {
        // The profile of a CMYK file is the press profile.
        let press = file.header.mode == Mode::Cmyk;
        match if press { &s.v5.color.press_profile } else { &s.v5.color.document_profile } {
            Some(p) => r.set(1039, p.to_vec()),
            None => r.remove(1039),
        }
    }
    if !alpha {
        for id in [1006, 1045, 1053, 1007, 1077] {
            r.remove(id);
        }
        if !s.alpha_channels.is_empty() {
            let (mut short, mut long) = (Vec::new(), Vec::new());
            for a in &s.alpha_channels {
                let mut name = to_code_page(&a.name);
                name.truncate(255);
                short.pascal(&name, 1);
                long.unicode_z(&a.name);
            }
            r.set(1006, short);
            r.set(1045, long);
        }
    }
    if !paths {
        r.items.retain(|i| !(2000..=2997).contains(&i.id) && i.id != 1025);
        let mut list: Vec<(String, PathData)> = Vec::new();
        for p in &s.paths {
            let name = split_name(&p.name).0;
            if list.last().is_none_or(|l| l.0 != name || split_name(&p.name).1 == 1) {
                list.push((name.to_string(), PathData::default()));
            }
            if let Some(l) = list.last_mut() {
                l.1.push_vector_path(p, s.doc.w, s.doc.h);
            }
        }
        for (i, (name, p)) in list.into_iter().take(998).enumerate() {
            let id = if name == "Work Path" { 1025 } else { 2000 + i as u16 };
            r.set_named(id, Some(name.as_str()), p.write());
        }
    }
}

/// Writes the merged image, its description and the thumbnail.
fn write_merged(s: &StudioSession, file: &mut File, w: &Writer, opt: &Options, flat: bool, one: Option<&Layer>) -> Result<(), String> {
    let (width, height) = (s.doc.w as usize, s.doc.h as usize);
    let (mode, depth, colors) = (w.enc.mode, w.enc.depth, w.enc.colors());
    let image = match one {
        Some(l) => l.pixels.clone(),
        None if opt.maximize_compatibility || flat => s.composite_output(),
        None => Surface::new(s.doc.w, s.doc.h, crate::rt_core::color::Rgba8::white()),
    };
    if image.data.len() != width * height * 4 {
        return Err("The composite has a different size than the document.".into());
    }
    let transparent = image.data.par_chunks_exact(4).any(|p| p[3] != 255) && !flat;
    // The merged image of a document with 16 or 32 bits has the same precision as its layers.
    let precise = match one {
        _ if depth <= 8 => None,
        Some(l) => s.v5.deep.layers.get(&l.id).map(|d| d.rgba.to_vec()),
        None if opt.maximize_compatibility || flat => Some(Arc::unwrap_or_clone(composite_output_deep(s).rgba)),
        None => None,
    };
    let precise = precise.filter(|d| d.len() == image.data.len()).map(|d| w.precise(d, &image.data));
    // Photoshop shows the merged image on white. It mixes the numbers of the document. In a document with 32 bits, these
    // numbers are linear light.
    let mut matte = image.data.clone();
    let mut deep = None;
    if depth > 8 {
        let mut d = precise.clone().unwrap_or_else(|| image.data.chunks_exact(4).flat_map(|p| w.enc.deepen([p[0], p[1], p[2], p[3]])).collect());
        d.par_chunks_exact_mut(4).zip(matte.par_chunks_exact_mut(4)).filter(|(d, _)| d[3] < 1.0).for_each(|(d, m)| {
            let a = d[3].max(0.0);
            (0..3).for_each(|i| d[i] = d[i] * a + 1.0 - a);
            m.copy_from_slice(&w.enc.flatten([d[0], d[1], d[2], d[3]]));
        });
        deep = Some(d);
    } else {
        matte.par_chunks_exact_mut(4).filter(|p| p[3] != 255).for_each(|p| {
            let a = p[3] as u32;
            (0..3).for_each(|i| p[i] = ((p[i] as u32 * a + 255 * (255 - a) + 127) / 255) as u8);
        });
    }
    let mut data = Vec::new();
    if mode == Mode::Bitmap {
        for row in matte.chunks_exact(width * 4) {
            for px in row.chunks(32) {
                let bits = px.chunks_exact(4).enumerate();
                data.push(bits.fold(0, |b, (i, p)| b | ((gray8([p[0], p[1], p[2]]) < 128) as u8) << (7 - i)));
            }
        }
    } else {
        let mut planes = w.enc.planes(Samples { rgba: &matte, deep: deep.as_deref() })?;
        if !transparent {
            planes.truncate(colors);
        }
        // Pixels without a change keep the samples of the file.
        if let (Some(l), Some(b), Some(f)) = (one, w.base.filter(|b| b.flat && !w.force), w.original)
            && let Some(o) = b.doc.layers.first().filter(|o| o.pixels.data.len() == matte.len())
            && let Ok(old) = import::merged_planes(f)
        {
            let old_deep = b.deep.get(&o.id).map(|d| d.rgba.as_slice());
            let equal = same_pixels(&o.pixels.data, &l.pixels.data, old_deep, precise.as_deref());
            keep_samples(&mut planes, old.iter().map(Some), &equal, depth);
        }
        planes.iter().for_each(|p| data.extend_from_slice(p));
    }
    let mut channels = colors + transparent as usize;
    // Alpha channels without a change keep the samples of the file.
    let kept = w.base.zip(w.original).filter(|(b, f)| !b.alpha_channels.is_empty() && !w.force && f.header.depth == depth);
    let old = kept.map(|(b, f)| (b, import::merged_planes(f)));
    for a in s.alpha_channels.iter().filter(|a| depth > 1 && a.mask.data.len() == width * height).take(56 - channels) {
        let same = old.as_ref().and_then(|(b, planes)| {
            let i = b.alpha_channels.iter().position(|o| o.mask.data == a.mask.data)?;
            let planes = planes.as_ref().ok()?;
            planes.get(planes.len() - b.alpha_channels.len() + i)
        });
        match same {
            Some(p) => data.extend_from_slice(p),
            None => data.extend(widen(&a.mask.data, depth)),
        }
        channels += 1;
    }
    file.header.channels = channels as u16;
    if let Some(info) = file.layer_info_mut() {
        info.merged_alpha = transparent;
    }
    let method = if depth == 32 { Compression::Raw } else { Compression::Rle };
    file.image = codec::encode_with_code(method, &data, width, height * channels, depth, w.wide).into();
    let mut v = Vec::new();
    Put::u32(&mut v, 1);
    v.push((opt.maximize_compatibility || flat) as u8);
    v.unicode("RattleCraft");
    v.unicode("RattleCraft");
    Put::u32(&mut v, 1);
    file.resources.set(1057, v);
    file.resources.remove(1033);
    if opt.thumbnail {
        file.resources.set(1036, thumbnail(&matte, width as u32, height as u32)?);
    } else {
        file.resources.remove(1036);
    }
    Ok(())
}

/// A JPEG image with up to 160 pixels on each side, after a header of 28 bytes.
fn thumbnail(matte: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let scale = (160.0 / w.max(h) as f64).min(1.0);
    let size = |v: u32| ((v as f64 * scale).round() as u32).max(1);
    let (tw, th) = (size(w), size(h));
    // The mean of all pixels below each thumbnail pixel.
    let mut rgb = Vec::with_capacity((tw * th * 3) as usize);
    for y in 0..th as u64 {
        for x in 0..tw as u64 {
            let range = |i: u64, n: u32, t: u32| (i * n as u64 / t as u64, ((i + 1) * n as u64).div_ceil(t as u64));
            let ((x0, x1), (y0, y1)) = (range(x, w, tw), range(y, h, th));
            let mut sum = [0u64; 3];
            for yy in y0..y1 {
                for xx in x0..x1 {
                    let i = ((yy * w as u64 + xx) * 4) as usize;
                    (0..3).for_each(|c| sum[c] += matte[i + c] as u64);
                }
            }
            let n = (x1 - x0) * (y1 - y0);
            rgb.extend(sum.map(|v| ((v + n / 2) / n) as u8));
        }
    }
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85)
        .encode(&rgb, tw, th, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("the thumbnail: {e}"))?;
    let row = (tw * 24).div_ceil(32) * 4;
    let mut v = Vec::new();
    for x in [1, tw, th, row, row * th, jpeg.len() as u32] {
        Put::u32(&mut v, x);
    }
    Put::u16(&mut v, 24);
    Put::u16(&mut v, 1);
    v.extend(jpeg);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_changes_only_the_resources_of_the_changed_parts() {
        let mut file = File::parse(&Blob::from(super::super::tests::file("layers.psd"))).unwrap();
        for id in [1060, 1058, 1028, 1061] {
            file.resources.set(id, vec![id as u8; 5]);
        }
        let get = |f: &File, id: u16| f.resources.get(id).map(|d| d.to_vec());
        let old = Metadata { iptc: vec![(2, 5, b"Title".to_vec())], ..Metadata::default() };

        // The IPTC data is new. The other resources and unreadable data keep their bytes.
        let mut new = file.clone();
        let m = Metadata { iptc: vec![(2, 5, b"Other".to_vec())], ..old.clone() };
        write_metadata(&m, &old, &mut new);
        assert_eq!(get(&new, 1028), Some(write_iptc(&m.iptc)));
        assert_eq!((get(&new, 1060), get(&new, 1058)), (get(&file, 1060), get(&file, 1058)));
        assert_eq!(get(&new, 1061), None);

        // The user removed the IPTC data.
        let mut new = file.clone();
        write_metadata(&Metadata::default(), &old, &mut new);
        assert_eq!((get(&new, 1028), get(&new, 1061)), (None, None));
        let mut new = file.clone();
        write_metadata(&old, &old, &mut new);
        assert_eq!(new, file);
    }
}
