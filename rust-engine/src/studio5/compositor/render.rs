//! Draws the scene tile by tile.
//!
//! A tile first gets a key from the content of all layers that it shows. If the cache has the
//! key, the tile is ready. For the other tiles, `prepare` computes effect planes and isolated
//! groups in large rectangles, and then all tiles are drawn in parallel.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use rayon::prelude::*;

use super::super::deep::DeepBuffer;
use super::buffer::{Buf, Plane, Rect, TILE, store_u8, store_u8_linear, tile_rect, unit_to_u16};
use super::cache::{Cache, Item, Pins};
use super::effects::{BevelCover, Cover, FLAT, FxGlow, FxShadow, GlowFill, Job, join_tiles};
use super::field;
use super::hash::Hasher;
use super::math::{Dst, Mix, Src, blend, blend_effect, lum, mn, mx, over_u8};
use super::options::Knockout;
use super::paint::{dissolve_threshold, noise, shaped};
use super::scene::{Content, Node, Scene};
use super::sources::{Cell, EMPTY_CELL, Level};
use super::style::BlendRange;
use crate::rt_core::color::BlendMode;
use crate::rt_core::doc::Document;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;

type Tile = (i32, i32);
const N: usize = (TILE * TILE) as usize;
const W: usize = TILE as usize;
/// Tile rows that are processed together. This limits the memory for very large documents.
const BAND: i32 = 9;

/// Results that the tiles of one band share.
#[derive(Default)]
struct Work {
    covers: HashMap<(usize, usize, i32, i32), Cover>,
    groups: HashMap<(usize, i32, i32), Arc<Buf>>,
}

/// The backdrops where a knockout stops. `None` is transparency.
#[derive(Clone, Copy, Default)]
struct Stops<'b> {
    shallow: Option<&'b Buf>,
    deep: Option<&'b Buf>,
}

struct Renderer<'a> {
    scene: &'a Scene<'a>,
    cache: &'a Cache,
}

fn touches(n: &Node, t: Tile) -> bool {
    !tile_rect(t.0, t.1).intersect(&n.extent).is_empty()
}

fn each_tile(r: Rect) -> impl Iterator<Item = Tile> {
    (r.y0..r.y1).flat_map(move |y| (r.x0..r.x1).map(move |x| (x, y)))
}

impl<'a> Renderer<'a> {
    /// The first node that can be visible: the uppermost opaque layer hides all others.
    fn start(&self, nodes: &[Node], t: Tile) -> usize {
        if self.scene.knockout {
            return 0;
        }
        let opaque = |n: &Node| {
            n.is_plain()
                && n.blend == BlendMode::Normal
                && n.opacity * n.fill >= 1.0
                && n.mask.is_none()
                && n.vector_mask.is_none()
                && matches!(&n.content, Content::Pixels(p) if p.cell(t.0, t.1).level == Level::Full)
        };
        nodes.iter().rposition(opaque).unwrap_or(0)
    }

    fn list_key(&self, nodes: &[Node], t: Tile) -> u128 {
        let mut h = Hasher::new(0x4C49);
        for n in &nodes[self.start(nodes, t)..] {
            h.key(self.node_key(n, t));
        }
        h.finish()
    }

    /// The hash of everything that the node changes in the tile. 0 means no change.
    fn node_key(&self, n: &Node, t: Tile) -> u128 {
        if !touches(n, t) {
            return 0;
        }
        let f = || {
            let c = match &n.content {
                Content::Pixels(p) => p.cell(t.0, t.1),
                Content::Group { children, .. } => Cell { key: self.list_key(children, t), level: Level::Mixed },
                _ => Cell { key: 5, level: Level::Mixed },
            };
            if c.level == Level::Empty && n.fx.jobs.is_empty() {
                return 0;
            }
            let mut h = Hasher::new(0x4E4B);
            h.key(n.params);
            h.key(c.key);
            for m in [&n.mask, &n.vector_mask].into_iter().flatten() {
                h.key(m.cell(t.0, t.1).key);
            }
            for c in &n.clipped {
                h.key(self.node_key(c, t));
            }
            if !n.fx.jobs.is_empty() {
                for s in each_tile(n.fx.reach(tile_rect(t.0, t.1)).tiles()) {
                    h.key(self.shape_cell(n, s).key);
                }
            }
            h.finish()
        };
        n.keys.get(t.0, t.1, f).unwrap_or_else(f)
    }

    /// The hash of the shape that the effects of the node use.
    fn shape_cell(&self, n: &Node, t: Tile) -> Cell {
        let tile = tile_rect(t.0, t.1);
        let inside = tile.intersect(&self.scene.doc);
        let in_document = || {
            let mut h = Hasher::new(0x444F);
            for v in [inside.x0 - tile.x0, inside.y0 - tile.y0, inside.x1 - tile.x0, inside.y1 - tile.y0] {
                h.word(v as u64);
            }
            h.finish()
        };
        let mut c = match &n.content {
            _ if !n.opts.transparency_shapes_layer => Cell { key: 2, level: Level::Full },
            Content::Pixels(p) => {
                let (key, level) = p.alpha_key(t.0, t.1);
                Cell { key, level }
            }
            Content::Group { children, .. } => {
                if tile.intersect(&n.bounds).is_empty() {
                    EMPTY_CELL
                } else {
                    Cell { key: self.list_key(children, t), level: Level::Mixed }
                }
            }
            _ if inside.is_empty() => EMPTY_CELL,
            Content::Fill(p) if !p.is_opaque() => Cell { key: n.params ^ in_document(), level: Level::Mixed },
            _ if inside == tile => Cell { key: 2, level: Level::Full },
            _ => Cell { key: in_document(), level: Level::Mixed },
        };
        for (m, hides) in [(&n.mask, n.opts.layer_mask_hides_effects), (&n.vector_mask, n.opts.vector_mask_hides_effects)] {
            let Some(m) = m.as_ref().filter(|_| !hides && c.level != Level::Empty) else { continue };
            let k = m.cell(t.0, t.1);
            if k.level == Level::Empty {
                return EMPTY_CELL;
            }
            if k.level == Level::Mixed {
                let mut h = Hasher::new(0x5343);
                h.key(c.key);
                h.key(k.key);
                c = Cell { key: h.finish(), level: Level::Mixed };
            }
        }
        c
    }

    /// The coverage of the layer for its effects.
    fn shape_plane(&self, n: &Node, rect: Rect, work: &Work) -> Plane {
        field::plane_from(rect, |y, row| {
            let mut a = vec![1.0f32; row.len()];
            if n.opts.transparency_shapes_layer {
                self.mul_alpha(n, y, rect.x0, &mut a, work);
            }
            self.mul_masks(n, y, rect.x0, &mut a, Some(false));
            row.iter_mut().zip(&a).for_each(|(o, v)| *o = unit_to_u16(*v));
        })
    }

    /// Multiplies with the alpha of the content.
    fn mul_alpha(&self, n: &Node, y: i32, x0: i32, a: &mut [f32], work: &Work) {
        let doc = self.scene.doc;
        match &n.content {
            Content::Pixels(p) => p.mul_alpha(y, x0, a),
            Content::Group { .. } => {
                let mut i = 0;
                while i < a.len() {
                    let x = x0 + i as i32;
                    let (tx, ty) = (x.div_euclid(TILE), y.div_euclid(TILE));
                    let m = (((tx + 1) * TILE - x) as usize).min(a.len() - i);
                    match work.groups.get(&(n.index, tx, ty)) {
                        Some(b) => {
                            let o = (y - ty * TILE) as usize * W + (x - tx * TILE) as usize;
                            a[i..i + m].iter_mut().zip(&b.a[o..o + m]).for_each(|(v, g)| *v *= g);
                        }
                        None => a[i..i + m].fill(0.0),
                    }
                    i += m;
                }
            }
            Content::Fill(p) => {
                if !p.is_opaque() {
                    let k = a.len();
                    let (mut r, mut g, mut b, mut al) = (vec![0.0; k], vec![0.0; k], vec![0.0; k], vec![0.0; k]);
                    p.fill_row(y, x0, &mut r, &mut g, &mut b, &mut al);
                    a.iter_mut().zip(&al).for_each(|(v, g)| *v *= g);
                }
                keep_inside(doc, y, x0, a);
            }
            Content::Adjust(_) => keep_inside(doc, y, x0, a),
        }
    }

    /// Multiplies with the masks. `hides` selects the masks that hide the effects or the
    /// other ones. `None` selects both.
    fn mul_masks(&self, n: &Node, y: i32, x0: i32, a: &mut [f32], hides: Option<bool>) {
        for (m, h) in [(&n.mask, n.opts.layer_mask_hides_effects), (&n.vector_mask, n.opts.vector_mask_hides_effects)] {
            if let Some(m) = m
                && hides.is_none_or(|v| v == h)
            {
                m.mul(y, x0, a);
            }
        }
    }

    /// Computes the effect planes and the isolated groups that the tiles need.
    fn prepare(&self, nodes: &[Node], tiles: &[Tile], work: &mut Work) {
        let first: Vec<usize> = tiles.iter().map(|t| self.start(nodes, *t)).collect();
        for (i, n) in nodes.iter().enumerate() {
            let mine: Vec<Tile> = tiles.iter().zip(&first).filter(|(t, f)| i >= **f && touches(n, **t)).map(|(t, _)| *t).collect();
            if mine.is_empty() {
                continue;
            }
            self.prepare(&n.clipped, &mine, work);
            if let Content::Group { children, pass } = &n.content {
                let mut all: BTreeSet<Tile> = mine.iter().copied().collect();
                if !n.fx.jobs.is_empty() {
                    for t in &mine {
                        all.extend(each_tile(n.fx.reach(tile_rect(t.0, t.1)).intersect(&n.bounds).tiles()));
                    }
                }
                let all: Vec<Tile> = all.into_iter().collect();
                self.prepare(children, &all, work);
                if !pass {
                    let shared: &Work = work;
                    let done: Vec<_> = all.par_iter().map(|t| (*t, self.group_tile(children, *t, shared))).collect();
                    work.groups.extend(done.into_iter().map(|(t, b)| ((n.index, t.0, t.1), b)));
                }
            }
            for (j, job) in n.fx.jobs.iter().enumerate() {
                self.run_job(n, j, job, &mine, work);
            }
        }
    }

    fn group_tile(&self, children: &[Node], t: Tile, work: &Work) -> Arc<Buf> {
        let mut h = Hasher::new(0x4752);
        h.key(self.list_key(children, t));
        h.word((t.0 as u32 as u64) << 32 | t.1 as u32 as u64);
        h.word(self.scene.linear as u64);
        let key = h.finish();
        if let Some(Item::Buf(b)) = self.cache.get(key) {
            return b;
        }
        let mut buf = Buf::new(tile_rect(t.0, t.1));
        self.draw_list(children, &mut buf, t, work, Stops::default(), false);
        let b = Arc::new(buf);
        self.cache.put(key, Item::Buf(b.clone()), self.pins());
        b
    }

    fn pins(&self) -> Pins {
        self.scene.pins.clone()
    }

    fn run_job(&self, n: &Node, j: usize, job: &Job, tiles: &[Tile], work: &mut Work) {
        let mut missing: HashMap<Tile, u128> = HashMap::new();
        for t in tiles {
            let mut h = Hasher::new(0x4A4F);
            job.feed(&mut h);
            h.key(n.shape_params);
            h.word((t.0 as u32 as u64) << 32 | t.1 as u32 as u64);
            let (mut empty, mut full) = (true, true);
            for s in each_tile(job.window(tile_rect(t.0, t.1)).tiles()) {
                let c = self.shape_cell(n, s);
                h.key(c.key);
                empty &= c.level == Level::Empty;
                full &= c.level == Level::Full;
            }
            let key = h.finish();
            let id = (n.index, j, t.0, t.1);
            if let (true, Some(v)) = (empty || full, job.uniform(full)) {
                work.covers.insert(id, Cover::Same(v));
            } else if let Some(Item::Plane(p)) = self.cache.get(key) {
                // A plane with one value stands for a tile with equal values.
                work.covers.insert(id, if p.data.len() == 1 { Cover::Same(p.data[0]) } else { Cover::Plane(p) });
            } else {
                missing.insert(*t, key);
            }
        }
        for rect in join_tiles(missing.keys().copied().collect()) {
            let src = self.shape_plane(n, job.window(rect), work);
            let out = job.run(&src, rect);
            for t in each_tile(rect.tiles()) {
                let c = Cover::from_plane(out.cut(tile_rect(t.0, t.1)));
                if let Some(key) = missing.get(&t) {
                    let item = match &c {
                        Cover::Same(v) => Arc::new(Plane { rect: Rect::EMPTY, data: vec![*v] }),
                        Cover::Plane(p) => p.clone(),
                    };
                    self.cache.put(*key, Item::Plane(item), Vec::new());
                }
                work.covers.insert((n.index, j, t.0, t.1), c);
            }
        }
    }

    fn draw_list(&self, nodes: &[Node], buf: &mut Buf, t: Tile, work: &Work, stops: Stops, root: bool) {
        let mut background: Option<Buf> = None;
        for n in &nodes[self.start(nodes, t)..] {
            let s = if root { Stops { shallow: background.as_ref(), deep: background.as_ref() } } else { stops };
            if touches(n, t) {
                if n.is_plain() { self.draw_plain(n, buf, t, work, s) } else { self.draw_styled(n, buf, t, work, s) }
            }
            if root && n.background && self.scene.knockout {
                background = Some(buf.clone());
            }
        }
    }

    /// A node without effects: one blend operation for each row.
    fn draw_plain(&self, n: &Node, buf: &mut Buf, t: Tile, work: &Work, stops: Stops) {
        let tile = buf.rect;
        if let Content::Group { children, pass: true } = &n.content {
            let k = n.opacity * n.fill;
            let masked = n.mask.is_some() || n.vector_mask.is_some();
            let before = (k < 1.0 || masked || self.scene.knockout).then(|| buf.clone());
            let inner = Stops { shallow: before.as_ref(), deep: stops.deep };
            self.draw_list(children, buf, t, work, inner, false);
            if let Some(b) = before.filter(|_| k < 1.0 || masked) {
                let mut a = [0f32; W];
                for y in tile.y0..tile.y1 {
                    a.fill(k);
                    self.mul_masks(n, y, tile.x0, &mut a, None);
                    let o = (y - tile.y0) as usize * W;
                    for (cur, old) in [(&mut buf.r, &b.r), (&mut buf.g, &b.g), (&mut buf.b, &b.b), (&mut buf.a, &b.a)] {
                        for i in 0..W {
                            cur[o + i] = old[o + i] * (1.0 - a[i]) + cur[o + i] * a[i];
                        }
                    }
                }
            }
            return;
        }
        let r = match &n.content {
            Content::Pixels(p) => p.rect,
            Content::Group { .. } => tile,
            _ => self.scene.doc,
        }
        .intersect(&tile);
        if r.is_empty() {
            return;
        }
        let w = r.w();
        let masked = n.mask.is_some() || n.vector_mask.is_some();
        let is_dissolve = n.blend == BlendMode::Dissolve;
        let direct = n.blend == BlendMode::Normal && !masked;
        let (mut cr, mut cg, mut cb, mut ca) = ([0f32; W], [0f32; W], [0f32; W], [0f32; W]);
        let (cr, cg, cb, ca) = (&mut cr[..w], &mut cg[..w], &mut cb[..w], &mut ca[..w]);
        for y in r.y0..r.y1 {
            if let (Content::Pixels(p), true) = (&n.content, direct)
                && let Some(px) = p.direct(y, r.x0, r.x1)
            {
                over_u8(buf.row(y, r.x0, r.x1), px, n.opacity * n.fill);
                continue;
            }
            let atop = self.load(n, y, r.x0, cr, cg, cb, ca, buf, work);
            self.mul_masks(n, y, r.x0, ca, None);
            let mut m = Mix { mode: n.blend, fill: n.fill, atop, hdr: self.scene.linear };
            if is_dissolve {
                m.fill = 1.0;
                for (i, a) in ca.iter_mut().enumerate() {
                    *a = dissolve(*a * n.opacity * n.fill, r.x0 + i as i32, y);
                }
            } else {
                ca.iter_mut().for_each(|a| *a *= n.opacity);
            }
            blend(m, buf.row(y, r.x0, r.x1), Src { r: cr, g: cg, b: cb }, ca);
        }
    }

    /// Writes the straight content of a row. The result is true for an adjustment, which
    /// changes only colors: its input is the backdrop `under`.
    #[allow(clippy::too_many_arguments)]
    fn load(&self, n: &Node, y: i32, x0: i32, r: &mut [f32], g: &mut [f32], b: &mut [f32], a: &mut [f32], under: &Buf, work: &Work) -> bool {
        let straight = |src: &Buf, r: &mut [f32], g: &mut [f32], b: &mut [f32], a: &mut [f32]| {
            let o = (y - src.rect.y0) as usize * W + (x0 - src.rect.x0) as usize;
            for i in 0..a.len() {
                let al = src.a[o + i];
                let k = if al > 0.0 { 1.0 / al } else { 0.0 };
                (r[i], g[i], b[i], a[i]) = (src.r[o + i] * k, src.g[o + i] * k, src.b[o + i] * k, al);
            }
        };
        match &n.content {
            Content::Pixels(p) => p.load(y, x0, r, g, b, a),
            Content::Fill(p) => {
                p.fill_row(y, x0, r, g, b, a);
                keep_inside(self.scene.doc, y, x0, a);
            }
            Content::Group { .. } => {
                let t = (x0.div_euclid(TILE), y.div_euclid(TILE));
                match work.groups.get(&(n.index, t.0, t.1)) {
                    Some(s) => straight(s, r, g, b, a),
                    None => a.fill(0.0),
                }
            }
            Content::Adjust(adj) => {
                straight(under, r, g, b, a);
                adj.apply(r, g, b, x0, y);
                a.fill(1.0);
                keep_inside(self.scene.doc, y, x0, a);
                return true;
            }
        }
        false
    }

    /// A node with effects, clipped layers or blending options.
    fn draw_styled(&self, n: &Node, buf: &mut Buf, t: Tile, work: &Work, stops: Stops) {
        let rect = buf.rect;
        let hdr = self.scene.linear;
        let entry = buf.clone();
        let cover = |j: usize| work.covers.get(&(n.index, j, t.0, t.1)).cloned().unwrap_or(Cover::Same(0));
        let rows = |f: &mut dyn FnMut(i32, usize)| (0..W).for_each(|i| f(rect.y0 + i as i32, i * W));

        // The content color `c`, its alpha, the shape `s` and the shape for the effects.
        let mut c = Buf::new(rect);
        let mut shape = vec![1f32; N];
        let mut fx_shape = vec![1f32; N];
        let mut visible = vec![1f32; N];
        let adjust = matches!(n.content, Content::Adjust(_));
        rows(&mut |y, o| {
            let e = o + W;
            if !adjust {
                self.load(n, y, rect.x0, &mut c.r[o..e], &mut c.g[o..e], &mut c.b[o..e], &mut c.a[o..e], &entry, work);
            } else {
                c.a[o..e].fill(1.0);
                keep_inside(self.scene.doc, y, rect.x0, &mut c.a[o..e]);
            }
            if n.opts.transparency_shapes_layer {
                shape[o..e].copy_from_slice(&c.a[o..e]);
                c.a[o..e].fill(1.0);
            }
            self.mul_masks(n, y, rect.x0, &mut shape[o..e], Some(false));
            fx_shape[o..e].copy_from_slice(&shape[o..e]);
            self.mul_masks(n, y, rect.x0, &mut visible[o..e], Some(true));
            for i in o..e {
                shape[i] *= visible[i];
            }
        });
        let (mut fill, mut opacity) = (n.fill, n.opacity);
        let mut fx_opacity = 1.0;
        let mut mode = n.blend;
        if mode == BlendMode::Dissolve {
            rows(&mut |y, o| {
                for i in 0..W {
                    shape[o + i] = dissolve(shape[o + i] * c.a[o + i] * n.fill * n.opacity, rect.x0 + i as i32, y);
                    c.a[o + i] = 1.0;
                }
            });
            fx_opacity = n.opacity;
            (fill, opacity, mode) = (1.0, 1.0, BlendMode::Normal);
        }

        // Effects below the layer.
        let mut a = [0f32; W];
        for s in &n.fx.drop_shadows {
            let p = cover(s.job);
            if !p.is(0) || s.contour.is_some() {
                rows(&mut |y, o| {
                    p.row(y, rect.x0, &mut a);
                    shadow_alpha(s, y, rect.x0, &mut a);
                    for i in 0..W {
                        let hole = if s.knocks_out { 1.0 - fx_shape[o + i] } else { 1.0 };
                        a[i] *= visible[o + i] * hole * fx_opacity;
                    }
                    paint_row(buf, y, s.blend, hdr, s.color, &a);
                });
            }
        }
        if let Some(g) = &n.fx.outer_glow {
            let p = cover(g.job);
            rows(&mut |y, o| {
                p.row(y, rect.x0, &mut a);
                for i in 0..W {
                    // The factor is applied after the glow profile.
                    a[i] = a[i].clamp(0.0, 1.0);
                }
                let k: [f32; W] = std::array::from_fn(|i| (1.0 - fx_shape[o + i]) * visible[o + i] * fx_opacity);
                glow_row(g, buf, y, hdr, &a, &k);
            });
        }
        let mut under = (!n.fx.strokes.is_empty() && !n.opts.stroke_overprint).then(|| buf.clone());

        // The interior: the layer on a copy of its backdrop.
        let mut inner = match n.opts.knockout {
            Knockout::None => buf.clone(),
            k => match if k == Knockout::Shallow { stops.shallow } else { stops.deep } {
                Some(b) => b.clone(),
                None => Buf::new(rect),
            },
        };
        if adjust {
            rows(&mut |y, o| {
                let e = o + W;
                let mut al = [0f32; W];
                self.load(n, y, rect.x0, &mut c.r[o..e], &mut c.g[o..e], &mut c.b[o..e], &mut al, &inner, work);
            });
        }
        let keep = n.blend_if.as_ref().map(|r| blend_if(r, &c, &entry, hdr));
        let interior = |to: &mut Buf| {
            for o in &n.fx.overlays {
                let mut p = Row::new();
                rows(&mut |y, _| {
                    o.paint.fill_row(y, rect.x0, &mut p.r, &mut p.g, &mut p.b, &mut p.a);
                    p.a.iter_mut().for_each(|v| *v *= o.opacity * fx_opacity);
                    blend_effect(Mix { atop: adjust, ..Mix::new(o.blend, hdr) }, to.row(y, rect.x0, rect.x1), p.src(), &p.a);
                });
            }
            let mut a = [0f32; W];
            if let Some(s) = &n.fx.satin {
                let p = cover(s.job);
                rows(&mut |y, _| {
                    p.row(y, rect.x0, &mut a);
                    for v in &mut a {
                        let k = shaped(&s.contour, *v);
                        *v = if s.invert { 1.0 - k } else { k } * s.opacity * fx_opacity;
                    }
                    paint_row(to, y, s.blend, hdr, s.color, &a);
                });
            }
            if let Some(g) = &n.fx.inner_glow {
                let p = cover(g.job);
                rows(&mut |y, _| {
                    p.row(y, rect.x0, &mut a);
                    if g.center {
                        a.iter_mut().for_each(|v| *v = 1.0 - *v);
                    }
                    glow_row(g, to, y, hdr, &a, &[fx_opacity; W]);
                });
            }
            for s in &n.fx.inner_shadows {
                let p = cover(s.job);
                rows(&mut |y, _| {
                    p.row(y, rect.x0, &mut a);
                    shadow_alpha(s, y, rect.x0, &mut a);
                    a.iter_mut().for_each(|v| *v *= fx_opacity);
                    paint_row(to, y, s.blend, hdr, s.color, &a);
                });
            }
        };
        let content_alpha = std::mem::replace(&mut c.a, vec![1.0; N]);
        let group_clipped = n.opts.blend_clipped_as_group && !n.clipped.is_empty();
        if group_clipped {
            let stop = self.scene.knockout.then(|| c.clone());
            let s = Stops { shallow: stop.as_ref(), deep: stops.deep };
            self.draw_clipped(n, &mut c, t, work, s);
        }
        if n.opts.blend_interior_as_group {
            interior(&mut c);
        }
        rows(&mut |y, o| {
            let e = o + W;
            // The buffer `c` is opaque, so its color is straight.
            let src = Src { r: &c.r[o..e], g: &c.g[o..e], b: &c.b[o..e] };
            blend(Mix { mode, fill, atop: adjust, hdr }, inner.row(y, rect.x0, rect.x1), src, &content_alpha[o..e]);
        });
        if !group_clipped && !n.clipped.is_empty() {
            let stop = self.scene.knockout.then(|| inner.clone());
            self.draw_clipped(n, &mut inner, t, work, Stops { shallow: stop.as_ref(), deep: stops.deep });
        }
        if !n.opts.blend_interior_as_group {
            interior(&mut inner);
        }
        let weight = |i: usize| shape[i] * keep.as_ref().map_or(1.0, |k| k[i]);
        mix(buf, &inner, &weight);

        // Strokes and the relief are above the layer.
        for s in &n.fx.strokes {
            let p = cover(s.job);
            if p.is(0) {
                continue;
            }
            let mut cov = vec![0f32; N];
            rows(&mut |y, o| {
                p.row(y, rect.x0, &mut cov[o..o + W]);
                for i in o..o + W {
                    cov[i] *= visible[i];
                }
            });
            let mut target = under.clone();
            let mut p = Row::new();
            rows(&mut |y, o| {
                s.paint.fill_row(y, rect.x0, &mut p.r, &mut p.g, &mut p.b, &mut p.a);
                p.a.iter_mut().for_each(|v| *v *= s.opacity * fx_opacity);
                let to = match &mut target {
                    Some(b) => b,
                    None => {
                        p.a.iter_mut().zip(&cov[o..o + W]).for_each(|(v, k)| *v *= k);
                        &mut *buf
                    }
                };
                blend_effect(Mix::new(s.blend, hdr), to.row(y, rect.x0, rect.x1), p.src(), &p.a);
            });
            if let (Some(b), Some(u)) = (target, &mut under) {
                mix(buf, &b, &|i| cov[i]);
                mix(u, &b, &|i| cov[i]);
            }
        }
        if let Some(b) = &n.fx.bevel {
            let light = cover(b.job);
            let band = if let BevelCover::Stroke(j) = b.cover { Some(cover(j)) } else { None };
            if !light.is(FLAT) || b.gloss.is_some() {
                rows(&mut |y, o| {
                    let mut l = [0f32; W];
                    light.row(y, rect.x0, &mut l);
                    let mut place = [1f32; W];
                    match (&b.cover, &band) {
                        (_, Some(p)) => p.row(y, rect.x0, &mut place),
                        (BevelCover::Inside, _) => place.copy_from_slice(&fx_shape[o..o + W]),
                        (BevelCover::Outside, _) => (0..W).for_each(|i| place[i] = 1.0 - fx_shape[o + i]),
                        _ => {}
                    }
                    for (sign, (mode, color, op)) in [(1.0, &b.highlight), (-1.0, &b.shadow)] {
                        for i in 0..W {
                            let v = (l[i] * 65535.0 - FLAT as f32) / 32767.0;
                            let v = if b.gloss.is_some() { shaped(&b.gloss, 0.5 + 0.5 * v) * 2.0 - 1.0 } else { v };
                            a[i] = mn(mx(v * sign, 0.0), 1.0) * place[i] * op * visible[o + i] * fx_opacity;
                        }
                        paint_row(buf, y, *mode, hdr, *color, &a);
                    }
                });
            }
        }

        // Channels that the layer must not change, and the opacity of the complete layer.
        if n.opts.channels != [true; 3] {
            for i in 0..N {
                let (old, new) = (entry.a[i], buf.a[i]);
                let k = if old > 0.0 { new / old } else { 0.0 };
                let keep = |on: bool, v: &mut f32, e: f32| {
                    if !on {
                        *v = e * k;
                    }
                };
                keep(n.opts.channels[0], &mut buf.r[i], entry.r[i]);
                keep(n.opts.channels[1], &mut buf.g[i], entry.g[i]);
                keep(n.opts.channels[2], &mut buf.b[i], entry.b[i]);
            }
        }
        if opacity < 1.0 {
            mix(buf, &entry, &|_| 1.0 - opacity);
        }
    }

    fn draw_clipped(&self, n: &Node, to: &mut Buf, t: Tile, work: &Work, stops: Stops) {
        for c in &n.clipped {
            if touches(c, t) {
                if c.is_plain() { self.draw_plain(c, to, t, work, stops) } else { self.draw_styled(c, to, t, work, stops) }
            }
        }
    }
}

/// A row of straight colors.
struct Row {
    r: [f32; W],
    g: [f32; W],
    b: [f32; W],
    a: [f32; W],
}

impl Row {
    fn new() -> Self {
        Self { r: [0.0; W], g: [0.0; W], b: [0.0; W], a: [0.0; W] }
    }

    fn src(&self) -> Src<'_> {
        Src { r: &self.r, g: &self.g, b: &self.b }
    }
}

/// Sets the values outside the document to 0.
fn keep_inside(doc: Rect, y: i32, x0: i32, a: &mut [f32]) {
    if y < doc.y0 || y >= doc.y1 {
        a.fill(0.0);
        return;
    }
    let n = a.len() as i32;
    let (s, e) = ((doc.x0 - x0).clamp(0, n), (doc.x1 - x0).clamp(0, n));
    a[..s as usize].fill(0.0);
    a[e.max(s) as usize..].fill(0.0);
}

/// Dissolve: a pixel is opaque or invisible.
fn dissolve(a: f32, x: i32, y: i32) -> f32 {
    if dissolve_threshold(x, y) < (a * 255.0 + 0.5) as u32 { 1.0 } else { 0.0 }
}

/// `a = a * (1 - w) + b * w` for premultiplied buffers.
fn mix(a: &mut Buf, b: &Buf, w: &dyn Fn(usize) -> f32) {
    let mut row = [0f32; W];
    for o in (0..N).step_by(W) {
        for (i, v) in row.iter_mut().enumerate() {
            *v = w(o + i);
        }
        let e = o + W;
        super::math::lerp_rows(&mut a.r[o..e], &b.r[o..e], &row);
        super::math::lerp_rows(&mut a.g[o..e], &b.g[o..e], &row);
        super::math::lerp_rows(&mut a.b[o..e], &b.b[o..e], &row);
        super::math::lerp_rows(&mut a.a[o..e], &b.a[o..e], &row);
    }
}

fn paint_row(to: &mut Buf, y: i32, mode: BlendMode, hdr: bool, color: [f32; 3], a: &[f32; W]) {
    let (r, g, b) = ([color[0]; W], [color[1]; W], [color[2]; W]);
    let (x0, x1) = (to.rect.x0, to.rect.x1);
    let d: Dst = to.row(y, x0, x1);
    blend_effect(Mix::new(mode, hdr), d, Src { r: &r, g: &g, b: &b }, a);
}

fn grain(v: f32, amount: f32, x: i32, y: i32, seed: u32) -> f32 {
    if amount > 0.0 {
        let dot = if noise(x, y, seed) < v { 1.0 } else { 0.0 };
        v * (1.0 - amount) + dot * amount
    } else {
        v
    }
}

fn shadow_alpha(s: &FxShadow, y: i32, x0: i32, a: &mut [f32; W]) {
    for (i, v) in a.iter_mut().enumerate() {
        *v = grain(shaped(&s.contour, *v), s.noise, x0 + i as i32, y, s.seed) * s.opacity;
    }
}

/// Draws one row of a glow. `p` is the strength from the edge and `k` limits the result.
fn glow_row(g: &FxGlow, to: &mut Buf, y: i32, hdr: bool, p: &[f32; W], k: &[f32; W]) {
    let mut c = Row::new();
    let x0 = to.rect.x0;
    for i in 0..W {
        let x = x0 + i as i32;
        // Range: the part of the glow that the contour uses. The blur has the value 0.5 at a straight edge, so the usual range
        // of 50 % gives the complete strength there. A glow that Photoshop drew agrees with this formula.
        let v = mn(1.0, p[i] / g.range);
        let (color, alpha) = match &g.fill {
            GlowFill::Color(c) => (*c, shaped(&g.contour, v)),
            GlowFill::Ramp(r) => {
                let t = 1.0 - shaped(&g.contour, v) + (noise(x, y, g.seed ^ 0x55) - 0.5) * g.jitter;
                let (c, o) = r.eval(t.clamp(0.0, 1.0));
                // An opaque last color must not make a hard edge at the end of the glow.
                (c, o * mn(1.0, v * g.size))
            }
        };
        (c.r[i], c.g[i], c.b[i]) = (color[0], color[1], color[2]);
        c.a[i] = grain(alpha, g.noise, x, y, g.seed) * g.opacity * k[i];
    }
    let (a, b) = (to.rect.x0, to.rect.x1);
    blend_effect(Mix::new(g.blend, hdr), to.row(y, a, b), c.src(), &c.a);
}

/// The "Blend If" factor of each pixel.
fn blend_if(ranges: &[BlendRange; 4], this: &Buf, under: &Buf, hdr: bool) -> Vec<f32> {
    let ramp = |r: &[u8; 4], v: f32| {
        let v = v * 255.0;
        let [a, b, c, d] = r.map(|v| v as f32);
        let low = if v >= b {
            1.0
        } else if v < a || b <= a {
            0.0
        } else {
            (v - a) / (b - a)
        };
        let high = if v <= c {
            1.0
        } else if v > d || d <= c {
            0.0
        } else {
            (d - v) / (d - c)
        };
        low * high
    };
    let encode = |v: f32| if hdr { super::buffer::linear_to_srgb(mn(v, 1.0)) } else { v };
    let default = BlendRange::default();
    (0..N)
        .map(|i| {
            let k = if under.a[i] > 0.0 { 1.0 / under.a[i] } else { 0.0 };
            let s = [this.r[i], this.g[i], this.b[i]].map(encode);
            let u = [under.r[i] * k, under.g[i] * k, under.b[i] * k].map(encode);
            let mut f = 1.0;
            for (ch, r) in ranges.iter().enumerate().filter(|(_, r)| **r != default) {
                let (sv, uv) = if ch == 0 { (lum(s), lum(u)) } else { (s[ch - 1], u[ch - 1]) };
                f *= ramp(&r.this_layer, sv);
                // Without a backdrop there is no color to compare.
                if under.a[i] > 0.0 {
                    f *= ramp(&r.underlying, uv);
                }
            }
            f
        })
        .collect()
}

/// Draws the tiles of a region and gives each band of tiles to `sink`.
fn draw(session: &StudioSession, doc: &Document, region: Rect, deep: bool, mut sink: impl FnMut(&[(Rect, &Item)])) {
    let scene = Scene::new(session, doc, region);
    let cache = &session.v5.compositor.cache;
    let r = Renderer { scene: &scene, cache };
    let grid = region.tiles();
    let mut y = grid.y0;
    while y < grid.y1 {
        let band = Rect::new(grid.x0, y, grid.x1, (y + BAND).min(grid.y1));
        y = band.y1;
        let tiles: Vec<Tile> = each_tile(band).collect();
        let keys: Vec<u128> = tiles
            .par_iter()
            .map(|t| {
                let mut h = Hasher::new(0x524F + deep as u64);
                h.key(r.list_key(&scene.nodes, *t));
                h.word((t.0 as u32 as u64) << 32 | t.1 as u32 as u64);
                h.word(scene.linear as u64 | (scene.knockout as u64) << 1);
                h.finish()
            })
            .collect();
        let mut items: Vec<Option<Item>> = keys.iter().map(|k| cache.get(*k)).collect();
        let missing: Vec<Tile> = tiles.iter().zip(&items).filter(|(_, i)| i.is_none()).map(|(t, _)| *t).collect();
        if !missing.is_empty() {
            let mut work = Work::default();
            r.prepare(&scene.nodes, &missing, &mut work);
            let work = &work;
            items.par_iter_mut().enumerate().filter(|(_, i)| i.is_none()).for_each(|(i, item)| {
                let t = tiles[i];
                let mut buf = Buf::new(tile_rect(t.0, t.1));
                r.draw_list(&scene.nodes, &mut buf, t, work, Stops::default(), true);
                let new = if deep {
                    Item::Buf(Arc::new(buf))
                } else {
                    let mut out = vec![0u8; N * 4];
                    let px = out.as_chunks_mut::<4>().0;
                    for o in (0..N).step_by(W) {
                        let e = o + W;
                        let f = if scene.linear { store_u8_linear } else { store_u8 };
                        f(&buf.r[o..e], &buf.g[o..e], &buf.b[o..e], &buf.a[o..e], &mut px[o..e]);
                    }
                    Item::Bytes(Arc::new(out))
                };
                cache.put(keys[i], new.clone(), r.pins());
                *item = Some(new);
            });
        }
        let done: Vec<(Rect, &Item)> = tiles.iter().zip(&items).filter_map(|(t, i)| Some((tile_rect(t.0, t.1), i.as_ref()?))).collect();
        sink(&done);
    }
}

/// Writes a band of tiles into the image of a region, with parallel rows. `write` gets a tile,
/// the index of the first pixel in the tile, and the part of the image row for its pixels.
fn store_band<T: Send>(out: &mut [T], region: Rect, tiles: &[(Rect, &Item)], write: impl Fn(&Item, usize, &mut [T]) + Sync) {
    let y0 = tiles.iter().map(|(t, _)| t.y0).min().unwrap_or(0).max(region.y0);
    let y1 = tiles.iter().map(|(t, _)| t.y1).max().unwrap_or(0).min(region.y1);
    if y0 >= y1 {
        return;
    }
    let line = region.w() * 4;
    let band = &mut out[(y0 - region.y0) as usize * line..(y1 - region.y0) as usize * line];
    band.par_chunks_mut(line).with_min_len(16).enumerate().for_each(|(i, row)| {
        let y = y0 + i as i32;
        for (tile, item) in tiles.iter().filter(|(t, _)| t.y0 <= y && y < t.y1) {
            let c = tile.intersect(&region);
            let s = (y - tile.y0) as usize * W + (c.x0 - tile.x0) as usize;
            let d = (c.x0 - region.x0) as usize * 4;
            write(item, s, &mut row[d..d + c.w() * 4]);
        }
    });
}

fn document_rect(doc: &Document) -> Rect {
    Rect::new(0, 0, doc.w.min(1 << 20) as i32, doc.h.min(1 << 20) as i32)
}

/// Draws a region as straight 8-bit pixels. The result has the size of the part inside the
/// document. A region outside the document gives one transparent pixel.
pub fn surface(session: &StudioSession, doc: &Document, region: Rect) -> Surface {
    let region = region.intersect(&document_rect(doc));
    let mut out = Surface::blank(region.w().max(1) as u32, region.h().max(1) as u32);
    draw(session, doc, region, false, |tiles| {
        store_band(&mut out.data, region, tiles, |item, s, row| {
            if let Item::Bytes(px) = item {
                row.copy_from_slice(&px[s * 4..s * 4 + row.len()]);
            }
        });
    });
    out
}

/// Draws the document in 32-bit floating point with straight alpha. The colors of a 32-bit
/// document are linear light, and values above 1 stay.
pub fn deep(session: &StudioSession, doc: &Document) -> DeepBuffer {
    let region = document_rect(doc);
    let mut out = vec![0f32; region.area() * 4];
    draw(session, doc, region, true, |tiles| {
        store_band(&mut out, region, tiles, |item, s, row| {
            let Item::Buf(b) = item else { return };
            for (i, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let a = b.a[s + i];
                if a > 0.0 {
                    let k = 1.0 / a;
                    *p = [b.r[s + i] * k, b.g[s + i] * k, b.b[s + i] * k, mn(a, 1.0)];
                }
            }
        });
    });
    DeepBuffer { w: doc.w, h: doc.h, rgba: Arc::new(out) }
}
