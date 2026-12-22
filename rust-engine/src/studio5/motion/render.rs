//! Draws the moments of a timeline through the compositor of the engine.
//!
//! A [`Renderer`] has a working copy of the document. It copies the pixels of a layer one time,
//! when the first frame shows the layer. Later frames only change offsets, opacity and styles.

use std::collections::BTreeMap;
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};

use rayon::prelude::*;

use super::eval::{self, LayerView, Moment, Tree};
use super::media::Media;
use super::model::{Dispose, Timeline, Warp};
use super::style::{StyleState, reach};
use super::textwarp::TEXT_WARP;
use super::time::Ticks;
use super::transform::{Affine, resize, scaled_size, warp_mask, warp_surface};
use crate::rt_core::color::{BlendMode, Rgba8, blend_rgba8};
use crate::rt_core::doc::{Document, Layer, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::compositor::composite_doc;

/// A position on a timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum At {
    /// The number of a frame, from 0.
    Index(usize),
    Time(Ticks),
}

/// The things that decide the pixels of a layer that moves, turns or changes.
#[derive(Clone, PartialEq)]
struct Derived {
    matrix: Affine,
    media: Option<(u32, usize)>,
    warp: Option<Warp>,
    tint: Option<eval::Tint>,
}

#[derive(Clone, PartialEq)]
enum Loaded {
    Nothing,
    Original,
    Derived(Derived),
}

pub struct Renderer {
    doc: Document,
    /// A session with other style tables. Only a timeline that changes styles needs it.
    tables: Option<Box<StudioSession>>,
    tree: Tree,
    loaded: Vec<Loaded>,
    masks: Vec<Option<Affine>>,
    styles: Vec<Option<Arc<StyleState>>>,
    rest_styles: Vec<Arc<StyleState>>,
    timeline: Timeline,
    media: BTreeMap<u32, Arc<Media>>,
    /// The number of bytes of layer pixels that this renderer copied.
    pub copied: u64,
}

fn shell(l: &Layer) -> Layer {
    let mut s = Layer::new_raster(l.id, &l.name, 1, 1, Rgba8::transparent());
    (s.parent_id, s.kind, s.blend, s.opacity, s.fill_opacity) = (l.parent_id, l.kind, l.blend, l.opacity, l.fill_opacity);
    (s.offset_x, s.offset_y, s.flags, s.effects, s.adjustment) = (l.offset_x, l.offset_y, l.flags, l.effects, l.adjustment);
    (s.fill, s.shape, s.has_pixels, s.has_mask) = (l.fill, l.shape, l.has_pixels, l.has_mask);
    s
}

/// A session with only the data that the compositor reads.
pub(super) fn tables_of(s: &StudioSession) -> Box<StudioSession> {
    let mut t = StudioSession::new_blank("", 1, 1, Rgba8::transparent());
    (t.color_mode, t.bit_depth, t.hdr_ev_stops, t.hdr_aces) = (s.color_mode, s.bit_depth, s.hdr_ev_stops, s.hdr_aces);
    (t.channel_vis, t.solo_channel, t.foreground, t.background) = (s.channel_vis, s.solo_channel, s.foreground, s.background);
    t.hdr_buffers = s.hdr_buffers.clone();
    t.indexed_palette = s.indexed_palette.clone();
    t.smart_objects = s.smart_objects.clone();
    t.type_specs = s.type_specs.clone();
    t.paths = s.paths.clone();
    t.gradients = s.gradients.clone();
    t.patterns = s.patterns.clone();
    t.ext_styles = s.ext_styles.clone();
    t.vector_masks = s.vector_masks.clone();
    t.v5 = s.v5.clone();
    t.v5.motion = super::State::default();
    Box::new(t)
}

impl Renderer {
    pub fn new(session: &StudioSession) -> Renderer {
        let state = session.v5.motion.synced(session);
        let doc = &session.doc;
        let mut work = Document::new(1, 1, Rgba8::transparent());
        (work.w, work.h, work.ppi, work.mode, work.depth) = (doc.w, doc.h, doc.ppi, doc.mode, doc.depth);
        (work.next_layer_id, work.active_layer) = (doc.next_layer_id, doc.active_layer);
        work.layers = doc.layers.iter().map(shell).collect();
        let n = doc.layers.len();
        Renderer {
            doc: work,
            tables: None,
            tree: Tree::new(doc),
            loaded: vec![Loaded::Nothing; n],
            masks: vec![None; n],
            styles: vec![None; n],
            rest_styles: doc.layers.iter().map(|l| Arc::new(StyleState::capture(session, l))).collect(),
            timeline: state.timeline,
            media: state.media,
            copied: 0,
        }
    }

    /// The picture of one frame before the frames below it show through.
    fn moment(&self, session: &StudioSession, at: At) -> Result<Moment, String> {
        match (&self.timeline, at) {
            (Timeline::None, _) => Ok(eval::still(&session.doc)),
            (Timeline::Frames(a), At::Index(i)) => {
                let f = a.frames.get(i).ok_or_else(|| format!("Frame {} does not exist", i + 1))?;
                Ok(eval::frame(&session.doc, &self.tree, f))
            }
            (Timeline::Frames(a), At::Time(t)) => self.moment(session, At::Index(a.frame_at(t))),
            (Timeline::Video(v), at) => {
                let t = match at {
                    At::Index(i) => v.rate.frame_start(i.min(i32::MAX as usize) as i64),
                    At::Time(t) => t,
                };
                Ok(eval::video(&session.doc, &self.tree, v, &self.media, &|i| self.rest_styles[i].clone(), t))
            }
        }
    }

    /// Draws one frame. `session` must be the session that created the renderer, without changes.
    pub fn frame(&mut self, session: &StudioSession, at: At) -> Result<Surface, String> {
        let index = match (&self.timeline, at) {
            (Timeline::Frames(a), At::Index(i)) => Some(i.min(a.frames.len().saturating_sub(1))),
            (Timeline::Frames(a), At::Time(t)) => Some(a.frame_at(t)),
            _ => None,
        };
        let Some(index) = index else {
            let m = self.moment(session, at)?;
            return self.draw(session, &m);
        };
        // A frame that keeps its picture shows below the next frame. Start at the last frame that
        // begins with an empty canvas, so that the result does not depend on earlier calls.
        let disposes: Vec<Dispose> = match &self.timeline {
            Timeline::Frames(a) => a.frames.iter().map(|f| f.dispose).collect(),
            _ => Vec::new(),
        };
        let mut first = index;
        while first > 0 && matches!(disposes[first - 1], Dispose::Keep | Dispose::Previous) {
            first -= 1;
        }
        let mut base: Option<Surface> = None;
        for i in first..index {
            if disposes[i] == Dispose::Keep {
                let m = self.moment(session, At::Index(i))?;
                let mut s = self.draw(session, &m)?;
                if let Some(b) = &base {
                    over(&mut s, b);
                }
                base = Some(s);
            }
        }
        let m = self.moment(session, At::Index(index))?;
        let mut s = self.draw(session, &m)?;
        if let Some(b) = &base {
            over(&mut s, b);
        }
        Ok(s)
    }

    pub fn draw(&mut self, session: &StudioSession, m: &Moment) -> Result<Surface, String> {
        for i in 0..self.doc.layers.len() {
            let (view, src) = (&m.layers[i], &session.doc.layers[i]);
            let hidden = !view.visible || view.opacity == 0;
            self.doc.layers[i].flags.visible = !hidden;
            if hidden {
                continue;
            }
            self.set_style(session, i, view.style.as_ref());
            self.set_mask(session, i, view);
            let layer = &mut self.doc.layers[i];
            layer.opacity = view.opacity;
            layer.flags.mask_enabled = view.mask_enabled;
            let whole = view.matrix.whole_translation();
            let has_picture = !matches!(src.kind, LayerKind::Group | LayerKind::Adjustment | LayerKind::Fill);
            let changes = view.media.is_some() || view.warp.is_some() || view.tint.is_some() || view.cover.is_some() || whole.is_none();
            if !(has_picture && changes) {
                let (x, y) = whole.unwrap_or((view.matrix.e.round() as i32, view.matrix.f.round() as i32));
                (layer.offset_x, layer.offset_y) = (x, y);
                if self.loaded[i] != Loaded::Original {
                    (layer.kind, layer.has_pixels) = (src.kind, src.has_pixels);
                    layer.pixels = src.pixels.clone();
                    self.copied += src.pixels.data.len() as u64;
                    if let (Some(t), Some(d)) = (&mut self.tables, session.v5.deep.layers.get(&src.id)) {
                        t.v5.deep.layers.insert(src.id, d.clone());
                    }
                    self.loaded[i] = Loaded::Original;
                }
                continue;
            }
            let key = Derived { matrix: view.matrix, media: view.media, warp: view.warp, tint: view.tint };
            if view.cover.is_none() && self.loaded[i] == Loaded::Derived(key.clone()) {
                continue;
            }
            if session.v5.deep.layers.contains_key(&src.id) {
                // The compositor must use the changed 8-bit pixels.
                self.tables.get_or_insert_with(|| tables_of(session)).v5.deep.layers.remove(&src.id);
            }
            let picture = self.derive(session, m, i)?;
            let layer = &mut self.doc.layers[i];
            layer.kind = LayerKind::Raster;
            layer.has_pixels = true;
            (layer.pixels, layer.offset_x, layer.offset_y) = picture.unwrap_or_else(|| (Surface::blank(1, 1), -10, -10));
            self.loaded[i] = if view.cover.is_none() { Loaded::Derived(key) } else { Loaded::Nothing };
        }
        let mut out = composite_doc(self.tables.as_deref().unwrap_or(session), &self.doc);
        if m.opacity < 255 {
            out.data.par_chunks_exact_mut(4).for_each(|p| p[3] = ((p[3] as u32 * m.opacity as u32 + 127) / 255) as u8);
        }
        Ok(out)
    }

    fn set_style(&mut self, session: &StudioSession, i: usize, style: Option<&Arc<StyleState>>) {
        let want = style.unwrap_or(&self.rest_styles[i]).clone();
        let have = self.styles[i].as_ref().unwrap_or(&self.rest_styles[i]);
        if Arc::ptr_eq(have, &want) || **have == *want {
            return;
        }
        let tables = self.tables.get_or_insert_with(|| tables_of(session));
        // `apply` writes the layer fields and the tables, so the session gets the layer for a moment.
        std::mem::swap(&mut tables.doc, &mut self.doc);
        want.apply(tables, i);
        std::mem::swap(&mut tables.doc, &mut self.doc);
        self.styles[i] = Some(want);
    }

    fn set_mask(&mut self, session: &StudioSession, i: usize, view: &LayerView) {
        let src = &session.doc.layers[i];
        if self.masks[i] == Some(view.mask) {
            return;
        }
        let same = view.mask == Affine::IDENTITY;
        if src.has_mask && view.mask_enabled {
            let (w, h) = (self.doc.w, self.doc.h);
            self.doc.layers[i].mask = if same { src.mask.clone() } else { warp_mask(&src.mask, view.mask, w, h) };
            self.masks[i] = Some(view.mask);
        }
        if let Some(v) = session.vector_masks.get(&src.id)
            && (!same || self.tables.is_some())
        {
            let v = if same { v.clone() } else { warp_mask(v, view.mask, self.doc.w, self.doc.h) };
            self.tables.get_or_insert_with(|| tables_of(session)).vector_masks.insert(src.id, v);
            self.masks[i] = Some(view.mask);
        }
    }

    /// The changed pixels of a layer and their position.
    fn derive(&self, session: &StudioSession, m: &Moment, i: usize) -> Result<Option<(Surface, i32, i32)>, String> {
        let (view, src) = (&m.layers[i], &session.doc.layers[i]);
        let mut origin = (0, 0);
        let owned: Option<Surface> = if let Some((id, frame)) = view.media {
            Some(self.media.get(&id).ok_or("The frames of a video layer are missing")?.frame(frame)?)
        } else if let Some(w) = &view.warp {
            TEXT_WARP(session, src, w).map(|(s, x, y)| {
                origin = (x, y);
                s
            })
        } else if src.kind == LayerKind::Shape {
            let d = crate::studio5::vector::simple::draw(&src.shape, session.doc.w, session.doc.h);
            origin = (d.x, d.y);
            Some(d.pixels.clone_surface())
        } else {
            None
        };
        let picture = match &owned {
            Some(s) => s,
            None if src.has_pixels => &src.pixels,
            None => return Ok(None),
        };
        let matrix = view.matrix.after(Affine::translate(origin.0 as f64, origin.1 as f64));
        let result = match matrix.whole_translation() {
            Some((x, y)) => Some((owned.unwrap_or_else(|| src.pixels.clone()), x, y)),
            None => {
                // Effects can bring pixels from outside the canvas into the picture.
                let margin = view.style.as_ref().unwrap_or(&self.rest_styles[i]);
                let margin = (reach(margin).ceil() as i64).min((MAX_DIM - self.doc.w.max(self.doc.h).min(MAX_DIM)) as i64 / 2) + 2;
                warp_surface(picture, matrix, [-margin, -margin, self.doc.w as i64 + margin, self.doc.h as i64 + margin])
            }
        };
        let Some((mut s, x, y)) = result else { return Ok(None) };
        if let Some(t) = view.tint {
            let (keep, add) = ((1.0 - t.amount) as f32, t.color.map(|c| (c * t.amount) as f32 + 0.5));
            s.data.par_chunks_exact_mut(4).for_each(|p| (0..3).for_each(|c| p[c] = (p[c] as f32 * keep + add[c]) as u8));
        }
        if let Some(c) = view.cover {
            let above = &m.layers[c.layer];
            let upper = if above.visible && above.opacity > 0 { self.upper(session, m, c.layer)? } else { None };
            let w = s.w as usize * 4;
            s.data.par_chunks_mut(w).enumerate().for_each(|(row, line)| {
                for (col, p) in line.chunks_exact_mut(4).enumerate() {
                    let (dx, dy) = (x + col as i32, y + row as i32);
                    let a = upper.as_ref().map_or(0.0, |(u, ux, uy)| {
                        if dx < *ux || dy < *uy { 0.0 } else { u.get_pixel((dx - ux) as u32, (dy - uy) as u32).a as f64 / 255.0 }
                    }) * above.opacity as f64
                        / 255.0;
                    let k = if a >= 1.0 { 0.0 } else { (1.0 - c.weight) / (1.0 - a) };
                    p[3] = (p[3] as f64 * k).round().clamp(0.0, 255.0) as u8;
                }
            });
        }
        Ok(Some((s, x, y)))
    }

    /// The pixels of the upper layer of a cross fade.
    fn upper(&self, session: &StudioSession, m: &Moment, i: usize) -> Result<Option<(Surface, i32, i32)>, String> {
        let mut m = m.clone();
        m.layers[i].cover = None;
        self.derive(session, &m, i)
    }
}

/// Puts `below` under `top`.
pub fn over(top: &mut Surface, below: &Surface) {
    if (top.w, top.h) != (below.w, below.h) {
        return;
    }
    let row = top.w as usize * 4;
    top.data.par_chunks_mut(row).zip(below.data.par_chunks(row)).enumerate().for_each(|(y, (t, b))| {
        for (x, (p, q)) in t.chunks_exact_mut(4).zip(b.chunks_exact(4)).enumerate() {
            if p[3] < 255 && q[3] > 0 {
                let (d, s) = (Rgba8::new(q[0], q[1], q[2], q[3]), Rgba8::new(p[0], p[1], p[2], p[3]));
                let r = blend_rgba8(BlendMode::Normal, d, s, 255, x as u32, y as u32);
                p.copy_from_slice(&[r.r, r.g, r.b, r.a]);
            }
        }
    });
}

/// Draws one frame of the timeline. `scale` is a factor: 1.0 keeps the document size.
///
/// The result does not depend on frames that were drawn before.
pub fn render_frame(session: &StudioSession, at: At, scale: f64) -> Result<Surface, String> {
    if !(scale.is_finite() && scale > 0.0 && scale <= 16.0) {
        return Err("`scale` must be larger than 0 and not larger than 16".into());
    }
    let s = Renderer::new(session).frame(session, at)?;
    let (w, h) = scaled_size(s.w, s.h, scale);
    Ok(resize(&s, w, h))
}

/// The number of renderers that work at the same time. Each has its own copy of the layers.
fn workers(session: &StudioSession, frames: usize) -> usize {
    const LIMIT: usize = 1 << 30;
    let one: usize = session.doc.layers.iter().map(|l| l.pixels.data.len()).sum::<usize>() + session.doc.w as usize * session.doc.h as usize * 8;
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    cores.min(LIMIT / one.max(1)).min(frames).max(1)
}

/// Draws many frames in parallel and gives them to `sink` in their order.
pub fn render_frames(
    session: &StudioSession,
    frames: &[At],
    size: Option<(u32, u32)>,
    mut sink: impl FnMut(usize, Surface) -> Result<(), String>,
) -> Result<(), String> {
    // A web page has one thread for the engine. A thread of the pool must not wait for other threads, because these
    // threads need the pool for the layers, and all threads of the pool can wait at the same time.
    if crate::studio5::clock::IN_BROWSER || rayon::current_thread_index().is_some() {
        let mut r = Renderer::new(session);
        for (i, at) in frames.iter().enumerate() {
            let s = r.frame(session, *at)?;
            sink(
                i,
                match size {
                    Some((w, h)) => resize(&s, w, h),
                    None => s,
                },
            )?;
        }
        return Ok(());
    }
    let n = workers(session, frames.len());
    std::thread::scope(|scope| {
        let mut inputs = Vec::with_capacity(n);
        for k in 0..n {
            // A worker waits when its frames are not used yet. So the memory has a limit.
            let (tx, rx) = sync_channel::<Result<Surface, String>>(1);
            inputs.push(rx);
            scope.spawn(move || {
                let mut r = Renderer::new(session);
                for at in frames.iter().skip(k).step_by(n) {
                    let s = r.frame(session, *at).map(|s| match size {
                        Some((w, h)) => resize(&s, w, h),
                        None => s,
                    });
                    if tx.send(s).is_err() {
                        return;
                    }
                }
            });
        }
        for i in 0..frames.len() {
            let s = inputs[i % n].recv().map_err(|_| "A frame could not be drawn".to_string())??;
            sink(i, s)?;
        }
        Ok(())
    })
}

/// Frames for playback, with a memory limit. The oldest frame leaves first.
#[derive(Default)]
pub struct FrameCache(Mutex<CacheData>);

#[derive(Default)]
struct CacheData {
    fingerprint: u64,
    clock: u64,
    bytes: usize,
    frames: BTreeMap<(At, u32), (u64, Arc<Surface>)>,
}

/// The memory limit of the frame cache in bytes.
pub const CACHE_LIMIT: usize = 512 << 20;

impl FrameCache {
    pub fn clear(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = CacheData::default();
    }

    /// The number of frames and their size in bytes.
    pub fn usage(&self) -> (usize, usize) {
        let c = self.0.lock().unwrap_or_else(|e| e.into_inner());
        (c.frames.len(), c.bytes)
    }

    /// Returns a frame from the cache, or draws it. A change of the document empties the cache.
    pub fn get(&self, session: &StudioSession, at: At, scale: f64, limit: usize) -> Result<Arc<Surface>, String> {
        let key = (at, (scale * 10_000.0) as u32);
        let mark = fingerprint(session);
        {
            let mut c = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if c.fingerprint != mark {
                *c = CacheData { fingerprint: mark, ..Default::default() };
            }
            c.clock += 1;
            let clock = c.clock;
            if let Some((used, s)) = c.frames.get_mut(&key) {
                *used = clock;
                return Ok(s.clone());
            }
        }
        let s = Arc::new(render_frame(session, at, scale)?);
        let mut c = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if c.fingerprint == mark && s.data.len() <= limit {
            c.bytes += s.data.len();
            let clock = c.clock;
            if let Some((_, old)) = c.frames.insert(key, (clock, s.clone())) {
                c.bytes -= old.data.len();
            }
            while c.bytes > limit {
                let Some(oldest) = c.frames.iter().min_by_key(|(_, v)| v.0).map(|(k, _)| *k) else { break };
                if let Some((_, old)) = c.frames.remove(&oldest) {
                    c.bytes -= old.data.len();
                }
            }
        }
        Ok(s)
    }
}

fn hash(seed: u64, data: &[u8]) -> u64 {
    let parts: Vec<u64> = data
        .par_chunks(1 << 16)
        .map(|c| {
            let mut h = 0x9e37_79b9_7f4a_7c15u64;
            let mut words = c.chunks_exact(8);
            for w in &mut words {
                h = (h ^ u64::from_le_bytes(w.try_into().unwrap_or_default())).wrapping_mul(0xff51_afd7_ed55_8ccd).rotate_left(29);
            }
            words.remainder().iter().fold(h, |h, b| (h ^ *b as u64).wrapping_mul(0x0100_0000_01b3))
        })
        .collect();
    parts.iter().fold(seed ^ data.len() as u64, |h, p| (h ^ p).wrapping_mul(0xc4ce_b9fe_1a85_ec53).rotate_left(31))
}

/// A number that changes with each change of the document pixels, the layers or the timeline.
fn fingerprint(session: &StudioSession) -> u64 {
    let mut h = hash(1, format!("{:?} {:?}", session.v5.motion.timeline, (session.doc.w, session.doc.h)).as_bytes());
    let mask = |h: u64, m: &Mask8| hash(h, &m.data);
    for l in &session.doc.layers {
        let fields = (l.id, l.parent_id, l.kind, l.blend, l.opacity, l.fill_opacity, l.offset_x, l.offset_y, l.flags);
        let style = StyleState::capture(session, l);
        h = hash(h, format!("{fields:?} {:?} {:?} {:?} {style:?}", l.adjustment, l.fill, l.shape).as_bytes());
        h = hash(h, &l.pixels.data);
        if l.has_mask {
            h = mask(h, &l.mask);
        }
        if let Some(m) = session.vector_masks.get(&l.id) {
            h = mask(h, m);
        }
    }
    h
}
