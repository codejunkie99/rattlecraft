//! The layer tree with checked values, ready to draw.
//!
//! The document keeps the layers in a flat list. The scene has the groups as a tree, attaches
//! clipped layers to their base, and gives each node a hash of its parameters.

use std::collections::HashMap;
use std::sync::Arc;

use super::super::adjust::PixelAdjustment;
use super::buffer::{Plane, Rect, linear_to_srgb};
use super::cache::Item;
use super::effects::{Fx, FxContext};
use super::hash::{Hasher, of_json};
use super::options::{BlendOptions, Knockout, MaskOptions};
use super::paint::{Paint, decode};
use super::sources::{Grid, MaskData, MaskSource, PixelSource, Pixels, finite};
use super::style::{BlendRange, EffectFill, LayerStyle, PatternFill};
use super::{field, legacy};
use crate::rt_core::algo::eval_adjustment_pixel;
use crate::rt_core::color::{BitDepth, BlendMode, Rgba8};
use crate::rt_core::doc::{AdjustmentParams, Document, Layer, LayerKind};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::vector::simple;

/// Groups that are deeper in the tree attach to the root. The limit protects the stack.
const MAX_DEPTH: usize = 64;

/// An adjustment for rows of straight colors.
pub struct Adjuster {
    custom: Option<Arc<dyn PixelAdjustment>>,
    params: AdjustmentParams,
    /// One table for each channel, if the adjustment does not mix the channels.
    table: Option<Box<[[f32; 256]; 3]>>,
    depth: BitDepth,
}

impl Adjuster {
    fn new(custom: Option<Arc<dyn PixelAdjustment>>, params: AdjustmentParams, depth: BitDepth) -> Self {
        if custom.is_some() {
            return Self { custom, params, table: None, depth };
        }
        let mut table = Box::new([[0.0f32; 256]; 3]);
        for v in 0..=255u8 {
            let p = eval_adjustment_pixel(Rgba8::new(v, v, v, 255), params);
            for (t, c) in table.iter_mut().zip([p.r, p.g, p.b]) {
                t[v as usize] = c as f32 / 255.0;
            }
        }
        // The test with a lattice of colors finds the adjustments that mix the channels.
        let steps = [0u8, 37, 73, 110, 146, 183, 219, 255];
        let separable = steps.iter().all(|r| {
            steps.iter().all(|g| {
                steps.iter().all(|b| {
                    let p = eval_adjustment_pixel(Rgba8::new(*r, *g, *b, 255), params);
                    [(p.r, r), (p.g, g), (p.b, b)].iter().zip(table.iter()).all(|((v, i), t)| t[**i as usize] == *v as f32 / 255.0)
                })
            })
        });
        Self { custom, params, table: separable.then_some(table), depth }
    }

    /// The result for one encoded color. A document with more than 8 bits interpolates
    /// between the 8-bit colors around the value, so no precision is lost.
    fn eval(&self, c: [f32; 3]) -> [f32; 3] {
        let x = c.map(|v| v.clamp(0.0, 1.0) * 255.0);
        if self.depth == BitDepth::U8 {
            let q = x.map(|v| (v + 0.5) as u8);
            if let Some(t) = &self.table {
                return [t[0][q[0] as usize], t[1][q[1] as usize], t[2][q[2] as usize]];
            }
            let p = eval_adjustment_pixel(Rgba8::new(q[0], q[1], q[2], 255), self.params);
            return [p.r, p.g, p.b].map(|v| v as f32 / 255.0);
        }
        let i = x.map(|v| (v as usize).min(254));
        let f = [x[0] - i[0] as f32, x[1] - i[1] as f32, x[2] - i[2] as f32];
        if let Some(t) = &self.table {
            return std::array::from_fn(|k| t[k][i[k]] + (t[k][i[k] + 1] - t[k][i[k]]) * f[k]);
        }
        let mut out = [0.0; 3];
        for corner in 0..8usize {
            let bit = |k: usize| corner >> k & 1;
            let w: f32 = (0..3).map(|k| if bit(k) == 1 { f[k] } else { 1.0 - f[k] }).product();
            if w > 0.0 {
                let p = eval_adjustment_pixel(Rgba8::new((i[0] + bit(0)) as u8, (i[1] + bit(1)) as u8, (i[2] + bit(2)) as u8, 255), self.params);
                for (o, v) in out.iter_mut().zip([p.r, p.g, p.b]) {
                    *o += v as f32 / 255.0 * w;
                }
            }
        }
        out
    }

    /// Changes one row of straight colors. `x` and `y` are the document position of the first
    /// pixel. They select the noise of an adjustment with dither.
    pub fn apply(&self, r: &mut [f32], g: &mut [f32], b: &mut [f32], x: i32, y: i32) {
        if let Some(a) = &self.custom {
            if !a.is_identity() {
                self.apply_custom(&**a, r, g, b, x, y);
            }
            return;
        }
        let mut last = ([f32::NAN; 3], [0.0; 3]);
        for i in 0..r.len() {
            let c = [r[i], g[i], b[i]];
            if c != last.0 {
                let v = if crate::studio5::deep::is_linear(self.depth) {
                    // The part above 1 is not in the range of the tables. It stays.
                    let e = self.eval(c.map(|v| linear_to_srgb(v.min(1.0))));
                    std::array::from_fn(|k| decode(e[k]) + (c[k] - 1.0).max(0.0))
                } else {
                    self.eval(c)
                };
                last = (c, v);
            }
            [r[i], g[i], b[i]] = last.1;
        }
    }

    /// The row functions of the adjustment need only one virtual call for a part of the row.
    fn apply_custom(&self, a: &dyn PixelAdjustment, r: &mut [f32], g: &mut [f32], b: &mut [f32], x: i32, y: i32) {
        const PART: usize = 128;
        let mut x = x;
        for ((r, g), b) in r.chunks_mut(PART).zip(g.chunks_mut(PART)).zip(b.chunks_mut(PART)) {
            let len = r.len() * 4;
            if self.depth == BitDepth::U8 && a.dither() {
                // The noise needs the 8-bit values and the position.
                let mut row = [255u8; PART * 4];
                let row = &mut row[..len];
                for (i, p) in row.chunks_exact_mut(4).enumerate() {
                    for (o, v) in p.iter_mut().zip([r[i], g[i], b[i]]) {
                        *o = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    }
                }
                a.apply_row_u8(row, x as u32, y as u32);
                for (i, p) in row.chunks_exact(4).enumerate() {
                    [r[i], g[i], b[i]] = [p[0], p[1], p[2]].map(|v| v as f32 / 255.0);
                }
            } else {
                let mut row = [1.0f32; PART * 4];
                let row = &mut row[..len];
                for (i, p) in row.chunks_exact_mut(4).enumerate() {
                    [p[0], p[1], p[2]] = [r[i], g[i], b[i]];
                }
                let top = if crate::studio5::deep::is_linear(self.depth) {
                    a.apply_row_linear(row);
                    1e9
                } else {
                    a.apply_row(row);
                    1.0
                };
                for (i, p) in row.chunks_exact(4).enumerate() {
                    [r[i], g[i], b[i]] = [p[0], p[1], p[2]].map(|v| finite(v, 0.0, 0.0, top));
                }
            }
            x = x.wrapping_add(PART as i32);
        }
    }
}

pub enum Content<'a> {
    Pixels(PixelSource<'a>),
    /// A fill for the complete document.
    Fill(Paint),
    Adjust(Adjuster),
    Group {
        children: Vec<Node<'a>>,
        pass: bool,
    },
}

pub struct Node<'a> {
    /// The number of the node in the scene.
    pub index: usize,
    pub content: Content<'a>,
    pub blend: BlendMode,
    pub opacity: f32,
    pub fill: f32,
    pub mask: Option<MaskSource<'a>>,
    pub vector_mask: Option<MaskSource<'a>>,
    pub fx: Fx,
    pub opts: BlendOptions,
    pub blend_if: Option<[BlendRange; 4]>,
    pub clipped: Vec<Node<'a>>,
    /// The Background layer, where a deep knockout stops.
    pub background: bool,
    /// The box of the visible content without the effects.
    pub bounds: Rect,
    /// The box with the effects.
    pub extent: Rect,
    /// The hash of all parameters.
    pub params: u128,
    /// The hash of the parameters that change the shape for the effects.
    pub shape_params: u128,
    pub keys: Grid<u128>,
}

impl Node<'_> {
    /// True if the node only needs one blend operation.
    pub fn is_plain(&self) -> bool {
        self.fx.is_empty()
            && self.clipped.is_empty()
            && self.blend_if.is_none()
            && self.opts.knockout == Knockout::None
            && self.opts.channels == [true; 3]
            && (self.opts.transparency_shapes_layer || !matches!(self.content, Content::Pixels(_)))
    }

    fn has_knockout(&self) -> bool {
        self.opts.knockout != Knockout::None
            || self.clipped.iter().any(Node::has_knockout)
            || matches!(&self.content, Content::Group { children, .. } if children.iter().any(Node::has_knockout))
    }
}

pub struct Scene<'a> {
    pub nodes: Vec<Node<'a>>,
    pub linear: bool,
    pub doc: Rect,
    pub pins: super::cache::Pins,
    pub knockout: bool,
}

struct Builder<'a> {
    session: &'a StudioSession,
    doc: &'a Document,
    rect: Rect,
    linear: bool,
    children: HashMap<usize, Vec<usize>>,
    count: usize,
    pins: super::cache::Pins,
    background: Option<usize>,
}

/// The parent of each layer as an index. A missing parent, a parent that is not a group, a
/// cycle and a tree that is too deep give the root.
pub fn parents(doc: &Document) -> Vec<Option<usize>> {
    let groups: HashMap<u32, usize> = doc.layers.iter().enumerate().filter(|(_, l)| l.kind == LayerKind::Group).map(|(i, l)| (l.id, i)).collect();
    let direct: Vec<Option<usize>> = doc.layers.iter().map(|l| if l.parent_id == 0 { None } else { groups.get(&l.parent_id).copied() }).collect();
    (0..direct.len())
        .map(|i| {
            let mut at = direct[i];
            for _ in 0..MAX_DEPTH {
                match at {
                    None => return direct[i],
                    Some(p) => at = direct[p],
                }
            }
            None
        })
        .collect()
}

impl<'a> Scene<'a> {
    /// `need` is the part of the document that the caller draws.
    pub fn new(session: &'a StudioSession, doc: &'a Document, need: Rect) -> Self {
        let rect = Rect::new(0, 0, doc.w.min(1 << 20) as i32, doc.h.min(1 << 20) as i32);
        let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, p) in parents(doc).iter().enumerate() {
            children.entry(p.map_or(0, |p| p + 1)).or_default().push(i);
        }
        let background = children.get(&0).and_then(|c| c.first()).copied().filter(|i| {
            let l = &doc.layers[*i];
            l.kind == LayerKind::Raster && l.name == b"Background"
        });
        let linear = crate::studio5::deep::is_linear(session.bit_depth);
        let mut b = Builder { session, doc, rect, linear, children, count: 0, pins: Vec::new(), background };
        let nodes = b.list(0, need);
        let knockout = nodes.iter().any(Node::has_knockout);
        Scene { nodes, linear, doc: rect, pins: b.pins, knockout }
    }
}

impl<'a> Builder<'a> {
    fn list(&mut self, parent: usize, need: Rect) -> Vec<Node<'a>> {
        let ids = self.children.get(&parent).cloned().unwrap_or_default();
        let mut out: Vec<Node<'a>> = Vec::new();
        // `None`: there is no base yet. `Some(false)`: the base is hidden.
        let mut base: Option<bool> = None;
        for i in ids {
            let l = &self.doc.layers[i];
            let clip = l.flags.clipped && base.is_some();
            if clip && base == Some(false) {
                continue;
            }
            let visible = l.flags.visible && l.opacity > 0;
            if !clip {
                base = Some(visible);
            }
            if !visible {
                continue;
            }
            // The clipped layers of this base decide if a Pass Through group is possible.
            let Some(node) = self.node(i, need, clip) else {
                if !clip {
                    base = Some(false);
                }
                continue;
            };
            match (clip, out.last_mut()) {
                (true, Some(b)) => {
                    if let Content::Group { pass, .. } = &mut b.content {
                        *pass = false;
                    }
                    b.extent = if matches!(b.content, Content::Adjust(_)) { b.extent } else { b.extent.union(&b.bounds) };
                    b.clipped.push(node);
                }
                _ => out.push(node),
            }
        }
        out
    }

    fn mask(&self, data: &'a [u8], w: u32, h: u32, density: f32, feather: f32, need: Rect) -> MaskSource<'a> {
        let (dw, dh) = (self.rect.x1.max(1), self.rect.y1.max(1));
        let density = finite(density, 1.0, 0.0, 1.0);
        let feather = finite(feather, 0.0, 0.0, 1000.0);
        let hard = MaskSource::new(MaskData::U8(data), w, h, (dw, dh), density, need);
        if feather <= 0.0 {
            return hard;
        }
        // The feather uses the complete mask, so a region and the document get equal values.
        let mut hash = Hasher::new(0x4645);
        hash.word((w as u64) << 32 | h as u64);
        hash.word((dw as u64) << 32 | dh as u64);
        hash.float(feather);
        hash.bytes(data);
        let key = hash.finish();
        let cache = &self.session.v5.compositor.cache;
        let soft = match cache.get(key) {
            Some(Item::Plane(p)) => p,
            _ => {
                // A Gaussian with a sigma of the feather radius has nearly the same shape as
                // three box filters with a support of three times the radius.
                let size = feather * 3.0;
                let win = self.rect.expand(field::blur_margin(size));
                let src = field::plane_from(win, |y, row| {
                    let mut line = vec![1.0f32; row.len()];
                    hard.raw_row(y, win.x0, &mut line);
                    row.iter_mut().zip(line).for_each(|(o, v)| *o = super::buffer::unit_to_u16(v));
                });
                let p: Arc<Plane> = Arc::new(field::blur(&src, self.rect, size));
                cache.put(key, Item::Plane(p.clone()), Vec::new());
                p
            }
        };
        MaskSource::new(MaskData::Soft(soft), dw as u32, dh as u32, (dw, dh), density, need)
    }

    /// The box of a fill layer: the part of the document that its masks show. Photoshop aligns a gradient with this box.
    fn visible_part(&self, l: &Layer) -> Rect {
        let mut out = self.rect;
        let masks = [Some(&l.mask).filter(|_| l.has_mask && l.flags.mask_enabled), self.session.vector_masks.get(&l.id)];
        for m in masks.into_iter().flatten() {
            let w = m.w as usize;
            if w == 0 || m.data.len() < w * m.h as usize {
                continue;
            }
            let mut r = Rect::EMPTY;
            for (y, row) in m.data.chunks_exact(w).take(m.h as usize).enumerate() {
                if let (Some(a), Some(b)) = (row.iter().position(|v| *v != 0), row.iter().rposition(|v| *v != 0)) {
                    r = r.union(&Rect::new(a as i32, y as i32, b as i32 + 1, y as i32 + 1));
                }
            }
            out = out.intersect(&r);
        }
        if out.is_empty() { self.rect } else { out }
    }

    /// The box of a fill layer for its effects. A soft mask is larger, and a mask with a low density shows the complete layer.
    fn effect_part(&self, l: &Layer) -> Rect {
        let mo = self.session.v5.compositor.masks.get(&l.id).copied().unwrap_or_default();
        let (pixels, vector) = (l.has_mask && l.flags.mask_enabled, self.session.vector_masks.contains_key(&l.id));
        if (pixels && mo.density < 1.0) || (vector && (!mo.vector_enabled || mo.vector_density < 1.0)) {
            return self.rect;
        }
        let soft = if pixels { mo.feather } else { 0.0 }.max(if vector { mo.vector_feather } else { 0.0 });
        self.visible_part(l).expand((soft * 3.0).ceil() as i32).intersect(&self.rect)
    }

    fn node(&mut self, i: usize, need: Rect, clip: bool) -> Option<Node<'a>> {
        // Copies of the references: the closures below must not borrow the builder.
        let (session, doc, rect) = (self.session, self.doc, self.rect);
        let l: &'a Layer = &doc.layers[i];
        let state = &session.v5.compositor;
        let index = self.count;
        self.count += 1;
        let (style, opts) = self.style(l);
        let linear = self.linear;
        let find = |p: &PatternFill| -> Option<Arc<Surface>> { find_pattern(session, p) };
        let context = |bounds: Rect, linear: bool| FxContext {
            linear,
            light: state.global_light,
            bounds,
            doc: rect,
            origin: (l.offset_x.clamp(-1 << 24, 1 << 24), l.offset_y.clamp(-1 << 24, 1 << 24)),
            find_pattern: &find,
        };
        let style = style.unwrap_or_default();
        let wide = Fx::new(&style, &opts, &context(Rect::EMPTY, linear)).reach(need);
        let mut h = Hasher::new(0x4E4F);
        let mut fill_pixels = false;
        let content = match l.kind {
            LayerKind::Group => {
                let children = self.list(i + 1, wide);
                Content::Group { children, pass: l.blend == BlendMode::PassThrough }
            }
            LayerKind::Adjustment => {
                let custom = session.v5.adjust.adjustment_for_layer(l);
                match &custom {
                    Some(a) => {
                        h.word(Arc::as_ptr(a) as *const () as usize as u64);
                        self.pins.push(a.clone());
                    }
                    None => h.bytes(format!("{:?}", l.adjustment).as_bytes()),
                }
                Content::Adjust(Adjuster::new(custom, l.adjustment, self.session.bit_depth))
            }
            LayerKind::Fill => {
                fill_pixels = true;
                // The gradient layer of the retouch area has the exact end points and the method.
                let live = session.v5.retouch.live_gradients.get(&l.id);
                Content::Fill(match (live, state.fills.get(&l.id)) {
                    (Some(g), _) => {
                        h.bytes(format!("{:?} {:?} {}", g.from, g.to, g.params).as_bytes());
                        Paint::Live(Box::new(g.clone()), linear)
                    }
                    (None, Some(f)) => {
                        h.key(of_json(3, f));
                        let area = if matches!(f, EffectFill::Gradient(g) if g.align_with_layer) { self.visible_part(l) } else { rect };
                        [area.x0, area.y0, area.x1, area.y1].into_iter().for_each(|v| h.word(v as u64));
                        context(rect, linear).paint(f, area)
                    }
                    (None, None) => {
                        h.bytes(format!("{:?}", l.fill).as_bytes());
                        Paint::Base { fill: l.fill, w: self.rect.x1, h: self.rect.y1, linear }
                    }
                })
            }
            LayerKind::Shape if !l.has_pixels => {
                // The offset is a part of the shape, so that the part near the document is complete.
                let d = simple::draw(&simple::placed(l), self.doc.w, self.doc.h);
                let (w, hh) = (d.pixels.w, d.pixels.h);
                Content::Pixels(PixelSource::new(Pixels::Own(d.pixels), w, hh, d.x, d.y, linear, wide))
            }
            _ if !l.has_pixels => return None,
            _ => {
                let p = &l.pixels;
                let deep = session.v5.deep.layer(l.id).filter(|d| (d.w, d.h) == (p.w, p.h));
                let px = match deep {
                    Some(d) => Pixels::F32(&d.rgba),
                    None => Pixels::U8(&p.data),
                };
                // The float pixels of a 32-bit document are linear light already.
                Content::Pixels(PixelSource::new(px, p.w, p.h, l.offset_x, l.offset_y, linear, wide))
            }
        };
        let mo = state.masks.get(&l.id).copied().unwrap_or_default();
        let mask = (l.has_mask && l.flags.mask_enabled).then(|| self.mask(&l.mask.data, l.mask.w, l.mask.h, mo.density, mo.feather, wide));
        let vector_mask = session
            .vector_masks
            .get(&l.id)
            .filter(|_| mo.vector_enabled)
            .map(|m| self.mask(&m.data, m.w, m.h, mo.vector_density, mo.vector_feather, wide));
        let mask = mask.filter(|m| !m.is_white());
        let vector_mask = vector_mask.filter(|m| !m.is_white());
        let bounds = match &content {
            Content::Pixels(p) if style.enabled || !opts.is_default() => p.bounds(),
            Content::Pixels(p) => p.rect,
            // The effects of a shape need the box of the shape, for example for a gradient.
            Content::Fill(_) if style.enabled => self.effect_part(l),
            Content::Fill(_) => self.rect,
            Content::Adjust(_) => self.rect,
            Content::Group { children, .. } => children.iter().fold(Rect::EMPTY, |r, c| r.union(&c.extent)),
        };
        let fx = Fx::new(&style, &opts, &context(bounds, linear));
        let blend_if = style.blend_if.iter().any(|b| *b != BlendRange::default()).then_some(style.blend_if);
        let mut blend = l.blend;
        let mut content = content;
        if let Content::Group { pass, .. } = &mut content {
            // Photoshop also draws such a group as an isolated group.
            if clip || !fx.is_empty() || blend_if.is_some() || opts.knockout != Knockout::None || opts.channels != [true; 3] {
                *pass = false;
            }
        }
        if blend == BlendMode::PassThrough {
            blend = BlendMode::Normal;
        }
        h.word(l.blend as u64);
        h.word((l.opacity as u64) << 8 | l.fill_opacity as u64);
        h.key(of_json(1, &style));
        h.key(of_json(2, &opts));
        h.key(of_json(4, &state.global_light));
        for f in style.overlays.iter().map(|o| &o.fill).chain(style.strokes.iter().map(|s| &s.fill)).chain(state.fills.get(&l.id)) {
            // The JSON form of a pattern has no pixels.
            if let super::style::EffectFill::Pattern(p) = f
                && let Some(t) = find_pattern(session, p)
            {
                h.word((t.w as u64) << 32 | t.h as u64);
                h.bytes(&t.data);
            }
        }
        if let Some(t) = opts.texture.as_ref().and_then(|t| find_pattern(session, &t.pattern)) {
            h.word((t.w as u64) << 32 | t.h as u64);
            h.bytes(&t.data);
        }
        for v in [bounds.x0, bounds.y0, bounds.x1, bounds.y1, l.offset_x, l.offset_y, clip as i32, linear as i32] {
            h.word(v as u64);
        }
        let mut s = Hasher::new(0x5348);
        for (m, hides) in [(&mask, opts.layer_mask_hides_effects), (&vector_mask, opts.vector_mask_hides_effects)] {
            let d = m.as_ref().map_or(-1.0, |m| m.density);
            h.float(d);
            s.float(if hides { -2.0 } else { d });
        }
        s.word(opts.transparency_shapes_layer as u64 | (fill_pixels as u64) << 1);
        let base = if opts.transparency_shapes_layer { bounds } else { self.rect.union(&bounds) };
        Some(Node {
            index,
            content,
            blend,
            opacity: l.opacity as f32 / 255.0,
            fill: l.fill_opacity as f32 / 255.0,
            mask,
            vector_mask,
            extent: fx.extent(base),
            fx,
            opts,
            blend_if,
            clipped: Vec::new(),
            background: self.background == Some(i),
            bounds,
            params: h.finish(),
            shape_params: s.finish(),
            keys: Grid::new(wide.tiles().intersect(&self.rect.expand(4096).tiles())),
        })
    }

    fn style(&self, l: &Layer) -> (Option<LayerStyle>, BlendOptions) {
        let state = &self.session.v5.compositor;
        let own = state.options.get(&l.id).cloned();
        match state.styles.get(&l.id) {
            Some(s) => (Some(s.clone()), own.unwrap_or_default()),
            None => match legacy::convert(&l.effects, self.session.ext_styles.get(&l.id)) {
                Some((s, o)) => (Some(s), own.unwrap_or(o)),
                None => (None, own.unwrap_or_default()),
            },
        }
    }
}

/// True when a change of pixels in the layer `at` or in its masks can change the picture only at the
/// same position. An effect or a soft mask of the layer, of its groups or of the base of a
/// clipping group moves the change to other positions.
pub fn edit_stays_local(session: &StudioSession, doc: &Document, at: usize) -> bool {
    let state = &session.v5.compositor;
    let spreads = |l: &Layer| {
        let styled = match state.styles.get(&l.id) {
            Some(s) => s.enabled,
            None => legacy::convert(&l.effects, session.ext_styles.get(&l.id)).is_some(),
        };
        let soft = state.masks.get(&l.id).is_some_and(|m| m.feather > 0.0 || m.vector_feather > 0.0);
        let texture = state.options.get(&l.id).is_some_and(|o| o.texture.is_some());
        styled || soft || texture
    };
    let parents = parents(doc);
    let mut next = Some(at);
    // `parents` has no cycles, so the loop ends.
    while let Some(i) = next {
        let Some(l) = doc.layers.get(i) else { return false };
        // The base of a clipping group is the nearest layer below that is not clipped.
        let base = (0..=i).rev().find(|j| parents[*j] == parents[i] && !doc.layers[*j].flags.clipped).unwrap_or(i);
        if spreads(l) || spreads(&doc.layers[base]) {
            return false;
        }
        next = parents[i];
    }
    true
}

/// The image of a pattern: its own one, a built-in one, or the one in the library.
fn find_pattern(session: &StudioSession, p: &PatternFill) -> Option<Arc<Surface>> {
    if let Some(t) = &p.tile {
        return Some(t.clone());
    }
    legacy::builtin_pattern(&p.name).or_else(|| {
        let t = session.patterns.iter().find(|t| t.name == p.name)?;
        (t.w > 0 && t.h > 0 && t.pixels.len() >= t.w as usize * t.h as usize * 4).then(|| {
            let mut s = Surface::blank(t.w, t.h);
            let n = s.data.len().min(t.pixels.len());
            s.data[..n].copy_from_slice(&t.pixels[..n]);
            Arc::new(s)
        })
    })
}

/// The mask settings of a layer, also for a layer without an entry.
/// Multiplies the opacity of each pixel of a layer with its mask, with the density and the soft edge. `alpha` has one value
/// for each pixel of the layer.
pub fn multiply_mask(session: &StudioSession, l: &Layer, alpha: &mut [f32]) {
    let (doc, o) = (&session.doc, mask_options(session, l.id));
    let rect = Rect::new(0, 0, doc.w as i32, doc.h as i32);
    let b = Builder { session, doc, rect, linear: false, children: HashMap::new(), count: 0, pins: Vec::new(), background: None };
    let mask = b.mask(&l.mask.data, l.mask.w, l.mask.h, o.density, o.feather, rect);
    for (y, row) in alpha.chunks_exact_mut(l.pixels.w.max(1) as usize).enumerate() {
        mask.mul(l.offset_y.saturating_add(y as i32), l.offset_x, row);
    }
}

pub fn mask_options(session: &StudioSession, id: u32) -> MaskOptions {
    session.v5.compositor.masks.get(&id).copied().unwrap_or_default()
}
