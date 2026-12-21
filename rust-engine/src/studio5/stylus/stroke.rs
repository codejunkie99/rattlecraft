//! One stroke on a document: from the first sample of the pen to one undo step.
//!
//! The user interface calls [`Stroke::begin`] when the pen goes down, [`Stroke::add`] for each
//! group of samples, and [`Stroke::finish`] when the pen goes up. The document shows the
//! stroke while the artist paints. No other command may change the document during a stroke.

use std::sync::Arc;

use serde_json::{Value, json};

use super::brush::{Brush, PaintMode, Tip};
use super::curve::PressureCurve;
use super::dabs::{Dab, DabOptions, Dabs, MouseRule};
use super::mixer::MixerState;
use super::painter::{DeepBase, Painter, Setup, items};
use super::pen::{MAX_SAMPLES, PenSample, predict};
use super::stamp::TextureMap;
use super::symmetry::{Map, Symmetry};
use super::util::IRect;
use crate::rt_core::color::{BitDepth, Rgba8};
use crate::rt_core::doc::LayerKind;
use crate::rt_core::geom::Rect;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::deep::{self, DeepBuffer};

/// Longest side of a layer.
const MAX_LAYER: i64 = 16_384;

/// The entry of the layer in the deep area before the stroke. During the stroke the deep area
/// has the painted values, so the canvas shows each dab at once.
struct OldDeep(Option<DeepBuffer>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Brush,
    /// Full or no coverage for each pixel.
    Pencil,
    /// Makes the layer transparent. On a mask or a layer with locked transparency it paints
    /// the background color.
    Eraser,
}

/// The pixels that the stroke changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaintTarget {
    /// The pixels of the active layer.
    #[default]
    Layer,
    /// The mask of the active layer.
    LayerMask,
    /// An alpha channel, by its number.
    Channel(usize),
    /// The selection: white selects, black deselects.
    Selection,
    /// The red (0), green (1) or blue (2) channel of the active layer.
    Component(usize),
}

/// The settings of a stroke that are not part of the brush.
#[derive(Clone, Debug)]
pub struct StrokeOptions {
    pub tool: Tool,
    pub target: PaintTarget,
    pub color: Rgba8,
    pub background: Rgba8,
    pub seed: u32,
    pub symmetry: Symmetry,
    pub curve: Arc<PressureCurve>,
    pub mouse: MouseRule,
    /// Screen pixels for each document pixel.
    pub zoom: f32,
    /// Straight lines between the samples.
    pub linear: bool,
    /// Show the stroke up to the last sample at once. This part is not final, because the
    /// curve needs the next sample. The next call paints it again.
    pub live: bool,
    /// Time of the prediction after the last sample in milliseconds, 0 to 50. It needs `live`.
    pub predict_ms: f32,
}

impl Default for StrokeOptions {
    fn default() -> Self {
        Self {
            tool: Tool::Brush,
            target: PaintTarget::Layer,
            color: Rgba8::black(),
            background: Rgba8::white(),
            seed: 1,
            symmetry: Symmetry::default(),
            curve: Arc::new(PressureCurve::default()),
            mouse: MouseRule::Constant,
            zoom: 1.0,
            linear: false,
            live: false,
            predict_ms: 0.0,
        }
    }
}

/// The buffer of the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Layer(u32),
    Mask(u32),
    Channel(usize),
    Selection,
}

/// The original state of a target that changed its size or its meaning at the start.
enum Original {
    Layer {
        pixels: Surface,
        x: i32,
        y: i32,
    },
    /// The document had no selection. Its old mask can have a different size.
    NoSelection(Mask8),
}

/// What a finished stroke did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StrokeReport {
    pub samples: usize,
    pub dabs: u32,
    /// Length of the path in pixels.
    pub length: f32,
    /// The changed pixels of the document.
    pub rect: IRect,
    /// False if no pixel has a new value. Then the history has no new step.
    pub changed: bool,
}

impl StrokeReport {
    pub fn to_json(&self) -> Value {
        json!({
            "samples": self.samples,
            "dabs": self.dabs,
            "length": (self.length * 100.0).round() / 100.0,
            "changed": self.changed,
            "rect": {"x": self.rect.x0, "y": self.rect.y0, "width": self.rect.w(), "height": self.rect.h()},
        })
    }
}

pub struct Stroke {
    brush: Arc<Brush>,
    options: StrokeOptions,
    dabs: Dabs,
    second: Option<Dabs>,
    painter: Painter,
    maps: Vec<Map>,
    place: Place,
    original: Option<Original>,
    old_deep: OldDeep,
    recent: Vec<PenSample>,
    samples: usize,
    painted: u32,
    length: f32,
}

fn unit(c: Rgba8) -> [f32; 3] {
    [c.r, c.g, c.b].map(|v| v as f32 / 255.0)
}

type Canvas<'a> = (&'a mut Vec<u8>, u32, u32, Option<&'a Mask8>);

fn canvas(session: &mut StudioSession, place: Place) -> Result<Canvas<'_>, String> {
    let doc = &mut session.doc;
    if place == Place::Selection {
        return Ok((&mut doc.selection.data, doc.selection.w, doc.selection.h, None));
    }
    let selection = doc.has_selection.then_some(&doc.selection);
    let gone = "The layer of this stroke does not exist any more";
    match place {
        Place::Layer(id) => {
            let s = &mut doc.layers.iter_mut().find(|l| l.id == id).ok_or(gone)?.pixels;
            Ok((&mut s.data, s.w, s.h, selection))
        }
        Place::Mask(id) => {
            let m = &mut doc.layers.iter_mut().find(|l| l.id == id).ok_or(gone)?.mask;
            Ok((&mut m.data, m.w, m.h, selection))
        }
        Place::Channel(i) => {
            let m = &mut session.alpha_channels.get_mut(i).ok_or("The channel of this stroke does not exist any more")?.mask;
            Ok((&mut m.data, m.w, m.h, selection))
        }
        Place::Selection => Err(gone.into()),
    }
}

impl Stroke {
    /// Starts a stroke on the target. The function fails if the target is not available or
    /// locked. It does not change the history.
    pub fn begin(session: &mut StudioSession, brush: Arc<Brush>, options: StrokeOptions) -> Result<Self, String> {
        brush.validate()?;
        options.symmetry.validate()?;
        let (dw, dh) = (session.doc.w, session.doc.h);
        let canvas_rect = IRect::new(0, 0, dw as i32, dh as i32);
        let mut mode = if options.tool == Tool::Eraser { PaintMode::Clear } else { brush.mode };
        let on_layer = matches!(options.target, PaintTarget::Layer | PaintTarget::Component(_));
        if !on_layer && mode == PaintMode::Behind {
            return Err("The mode `behind` needs a layer with transparency".into());
        }
        let mut color = options.color;
        if !on_layer && mode == PaintMode::Clear {
            // The eraser paints the background color on a mask.
            mode = PaintMode::default();
            color = options.background;
        }
        let (mut origin, mut component, mut alpha_lock, mut original) = ((0, 0), None, false, None);
        let index = session.active_layer_idx();
        // Read the values with high precision before the layer grows.
        let id = session.doc.layers.get(index).filter(|l| on_layer && l.has_pixels).map(|l| l.id);
        let mut fine = id.and_then(|id| deep::resolve(session, id));
        let place = match options.target {
            PaintTarget::Layer | PaintTarget::Component(_) => {
                let layer = session.doc.layers.get_mut(index).ok_or("The document has no layer")?;
                match layer.kind {
                    LayerKind::Text | LayerKind::Shape | LayerKind::SmartObject | LayerKind::Fill => {
                        return Err("This layer has no pixels of its own. Rasterize the layer before you paint on it.".into());
                    }
                    LayerKind::Group | LayerKind::Adjustment => return Err("Select a pixel layer before you paint".into()),
                    LayerKind::Raster => {}
                }
                if !layer.has_pixels || layer.pixels.w == 0 || layer.pixels.h == 0 {
                    return Err("The active layer has no pixels".into());
                }
                if layer.flags.locked_all || layer.flags.locked_pixels {
                    return Err("The active layer is locked".into());
                }
                if !layer.flags.visible {
                    return Err("The active layer is hidden. Show the layer before you paint on it.".into());
                }
                alpha_lock = layer.flags.alpha_lock;
                if let PaintTarget::Component(c) = options.target {
                    if c > 2 {
                        return Err("The color channel must be 0 (red), 1 (green) or 2 (blue)".into());
                    }
                    component = Some(c);
                    alpha_lock = true;
                }
                if alpha_lock && mode == PaintMode::Clear {
                    // The transparency cannot change, so the eraser uses the background color.
                    mode = PaintMode::default();
                    color = options.background;
                }
                let own = IRect::new(
                    layer.offset_x,
                    layer.offset_y,
                    layer.offset_x.saturating_add(layer.pixels.w as i32),
                    layer.offset_y.saturating_add(layer.pixels.h as i32),
                );
                let all = own.union(&canvas_rect);
                let fits = (all.x1 as i64 - all.x0 as i64) <= MAX_LAYER && (all.y1 as i64 - all.y0 as i64) <= MAX_LAYER;
                if all != own && fits && !alpha_lock && mode != PaintMode::Clear {
                    // The stroke can go outside the pixels of the layer.
                    let grown = place_in(&layer.pixels, &own, &all);
                    fine = fine.map(|f| place_deep(&f, &own, &all));
                    original = Some(Original::Layer { pixels: std::mem::replace(&mut layer.pixels, grown), x: layer.offset_x, y: layer.offset_y });
                    (layer.offset_x, layer.offset_y) = (all.x0, all.y0);
                }
                origin = (layer.offset_x, layer.offset_y);
                Place::Layer(layer.id)
            }
            PaintTarget::LayerMask => {
                let layer = session.doc.layers.get(index).ok_or("The document has no layer")?;
                if !layer.has_mask {
                    return Err("The active layer has no mask".into());
                }
                if layer.flags.locked_all {
                    return Err("The active layer is locked".into());
                }
                Place::Mask(layer.id)
            }
            PaintTarget::Channel(i) => {
                let n = session.alpha_channels.len();
                session.alpha_channels.get(i).ok_or_else(|| format!("The channel {i} does not exist. The document has {n} alpha channels."))?;
                Place::Channel(i)
            }
            PaintTarget::Selection => {
                if !session.doc.has_selection {
                    let empty = Mask8::new(dw, dh, 0);
                    original = Some(Original::NoSelection(std::mem::replace(&mut session.doc.selection, empty)));
                    session.doc.has_selection = true;
                }
                Place::Selection
            }
        };
        let channels = if on_layer { 4 } else { 1 };
        let (_, w, h, _) = canvas(session, place)?;
        let fine = fine.filter(|f| (f.w, f.h) == (w, h) && f.rgba.len() == w as usize * h as usize * 4);
        let old_deep = OldDeep(if let Place::Layer(id) = place { session.v5.deep.layers.remove(&id) } else { None });
        let depth = deep::depth_of(session);
        let deep = fine.as_ref().map(|f| DeepBase { rgba: f.rgba.clone(), depth });
        if let (Place::Layer(id), Some(f)) = (place, fine) {
            session.v5.deep.layers.insert(id, f);
        }
        let wear = match &brush.tip {
            Tip::Erodible(_) => session.v5.stylus.wear.get(&brush.name).cloned(),
            _ => None,
        };
        let dab_options = DabOptions {
            curve: options.curve.clone(),
            mouse: options.mouse,
            zoom: options.zoom,
            linear: options.linear,
            aliased: options.tool == Tool::Pencil,
            seed: options.seed,
            color: unit(color),
            background: unit(options.background),
            wear,
        };
        let maps = options.symmetry.maps(dw, dh);
        // Wet paint needs the colors of a layer.
        let wet = brush.mixer.enabled && on_layer && component.is_none() && matches!(mode, PaintMode::Blend(_));
        let second = if wet { None } else { brush.dual_brush() };
        let t = &brush.texture;
        let setup = Setup {
            w: w as usize,
            h: h as usize,
            channels,
            origin,
            clip: canvas_rect,
            mode,
            component,
            alpha_lock,
            opacity: brush.opacity / 100.0,
            color: unit(color),
            color_per_dab: brush.color.enabled && !wet,
            texture: if t.enabled && !t.each_tip { TextureMap::new(t).map(|m| (Arc::new(m), t.depth / 100.0)) } else { None },
            dual: second.is_some().then_some(brush.dual.mode),
            wet_edges: brush.wet_edges && options.tool != Tool::Pencil,
            wet,
            deep,
            seed: options.seed,
        };
        let wells = wet.then(|| maps.iter().map(|_| MixerState::new(brush.mixer)).collect());
        let second = second.map(|b| Dabs::new(Arc::new(b), DabOptions { seed: options.seed ^ 0x4d2c_6dfc, wear: None, ..dab_options.clone() }));
        Ok(Self {
            dabs: Dabs::new(brush.clone(), dab_options),
            second,
            painter: Painter::new(setup, wells),
            maps,
            place,
            original,
            old_deep,
            recent: Vec::new(),
            samples: 0,
            painted: 0,
            length: 0.0,
            brush,
            options,
        })
    }

    pub fn brush(&self) -> &Arc<Brush> {
        &self.brush
    }

    pub fn options(&self) -> &StrokeOptions {
        &self.options
    }

    /// Adds samples and paints them. The function returns the changed rectangle of the
    /// document. The result does not depend on how the caller splits the samples.
    pub fn add(&mut self, session: &mut StudioSession, samples: &[PenSample]) -> Result<Rect, String> {
        if samples.is_empty() {
            return Ok(to_rect(&IRect::default(), 0, 0));
        }
        if self.samples + samples.len() > MAX_SAMPLES {
            return Err(format!("The stroke has more than {MAX_SAMPLES} samples"));
        }
        self.samples += samples.len();
        self.recent.extend_from_slice(samples);
        if self.recent.len() > 64 {
            self.recent.drain(..self.recent.len() - 32);
        }
        self.dabs.push(samples);
        if let Some(d) = &mut self.second {
            d.push(samples);
        }
        self.paint(session)
    }

    /// Paints the new dabs, and the part at the end that is not final.
    fn paint(&mut self, session: &mut StudioSession) -> Result<Rect, String> {
        let (dw, dh) = (session.doc.w as i32, session.doc.h as i32);
        let (data, w, h, selection) = canvas(session, self.place)?;
        let s = self.painter.setup();
        if (w as usize, h as usize) != (s.w, s.h) || data.len() != s.w * s.h * s.channels {
            return Err("The size of the layer changed during the stroke".into());
        }
        let clip = s.clip;
        self.painter.remove_preview();
        let texture = self.dabs.texture().cloned();
        let main: Vec<Dab> = self.dabs.by_ref().collect();
        self.painted += main.len() as u32;
        if let Some(d) = main.last() {
            self.length = d.distance;
        }
        self.painter.add(&items(&main, &self.maps, false, &clip), texture.as_ref(), data, false);
        if let Some(d) = &mut self.second {
            let dabs: Vec<Dab> = d.by_ref().collect();
            self.painter.add(&items(&dabs, &self.maps, true, &clip), None, data, false);
        }
        if self.options.live {
            let next = predict(&self.recent, self.options.predict_ms);
            let tail = self.dabs.preview(&next);
            self.painter.add(&items(&tail, &self.maps, false, &clip), texture.as_ref(), data, true);
            if let Some(d) = &self.second {
                let tail = d.preview(&next);
                self.painter.add(&items(&tail, &self.maps, true, &clip), None, data, true);
            }
        }
        let dirty = self.painter.composite(data, selection);
        self.paint_deep(session, &dirty)?;
        if self.dabs.overflow() || self.second.as_ref().is_some_and(Dabs::overflow) {
            return Err("The stroke has too many dabs. Use a larger spacing or a larger size.".into());
        }
        Ok(to_rect(&dirty, dw, dh))
    }

    /// Paints the changed rectangle with high precision. The 8-bit image gets the rounded values.
    fn paint_deep(&self, session: &mut StudioSession, dirty: &IRect) -> Result<(), String> {
        let Place::Layer(id) = self.place else { return Ok(()) };
        if self.painter.setup().deep.is_none() || dirty.is_empty() {
            return Ok(());
        }
        let gone = "The layer of this stroke does not exist any more";
        let doc = &mut session.doc;
        let selection = doc.has_selection.then_some(&doc.selection);
        let layer = doc.layers.iter_mut().find(|l| l.id == id).ok_or(gone)?;
        let fine = session.v5.deep.layers.get_mut(&id).ok_or(gone)?;
        self.painter.composite_deep(Arc::make_mut(&mut fine.rgba).as_mut_slice(), &mut layer.pixels.data, dirty, selection);
        Ok(())
    }

    /// Takes the painted values out of the deep area and puts the exact old entry back.
    fn take_deep(&mut self, session: &mut StudioSession) -> Option<DeepBuffer> {
        let Place::Layer(id) = self.place else { return None };
        let layers = &mut session.v5.deep.layers;
        let painted = layers.remove(&id);
        if let Some(old) = self.old_deep.0.take() {
            layers.insert(id, old);
        }
        painted
    }

    /// Ends the stroke with one step in the history.
    pub fn finish(mut self, session: &mut StudioSession) -> Result<StrokeReport, String> {
        self.options.live = false;
        self.dabs.finish();
        if let Some(d) = &mut self.second {
            d.finish();
        }
        if let Err(e) = self.paint(session) {
            self.cancel(session);
            return Err(e);
        }
        let mut report = StrokeReport { samples: self.samples, dabs: self.painted, length: self.length, ..StrokeReport::default() };
        let (data, ..) = canvas(session, self.place)?;
        // The history needs the original pixels.
        let mut tiles = self.painter.restore(data);
        let mut painted = self.take_deep(session);
        if tiles.is_empty() && !painted.as_ref().is_some_and(|p| self.painter.changed_deep(&p.rgba)) {
            undo_begin(session, self.place, self.original.take());
            return Ok(report);
        }
        let touched = self.painter.touched();
        report.changed = true;
        report.rect = touched;
        if let Some(w) = self.dabs.wear() {
            session.v5.stylus.wear.insert(self.brush.name.clone(), w);
        }
        let label = match self.options.tool {
            Tool::Brush if self.painter.setup().wet => "Mixer Brush",
            Tool::Brush => "Brush",
            Tool::Pencil => "Pencil",
            Tool::Eraser => "Eraser",
        };
        match self.original.take() {
            None => {
                session.push_history(label);
                let (data, ..) = canvas(session, self.place)?;
                self.painter.swap(&mut tiles, data);
            }
            Some(Original::NoSelection(old)) => {
                let empty = std::mem::replace(&mut session.doc.selection, old);
                session.doc.has_selection = false;
                session.push_history(label);
                session.doc.selection = empty;
                session.doc.has_selection = true;
                self.painter.swap(&mut tiles, &mut session.doc.selection.data);
            }
            Some(Original::Layer { pixels, x, y }) => {
                let gone = "The layer of this stroke does not exist any more";
                let Place::Layer(id) = self.place else { return Err(gone.into()) };
                let i = session.doc.layers.iter().position(|l| l.id == id).ok_or(gone)?;
                let layer = &mut session.doc.layers[i];
                let own = IRect::new(x, y, x + pixels.w as i32, y + pixels.h as i32);
                let mut grown = std::mem::replace(&mut layer.pixels, pixels);
                let all = IRect::new(layer.offset_x, layer.offset_y, layer.offset_x + grown.w as i32, layer.offset_y + grown.h as i32);
                (layer.offset_x, layer.offset_y) = (x, y);
                session.push_history(label);
                self.painter.swap(&mut tiles, &mut grown.data);
                // Keep only the part of the new area that has paint.
                let keep = own.union(&touched);
                let layer = &mut session.doc.layers[i];
                layer.pixels = if keep == all { grown } else { place_in(&grown, &all, &keep) };
                painted = painted.map(|p| if keep == all { p } else { place_deep(&p, &all, &keep) });
                (layer.offset_x, layer.offset_y) = (keep.x0, keep.y0);
            }
        }
        if let Place::Selection = self.place {
            session.doc.has_selection = session.doc.selection.data.iter().any(|v| *v > 0);
        }
        if let Place::Layer(id) = self.place {
            if let Some(p) = painted {
                session.v5.deep.layers.insert(id, p);
            } else if deep::depth_of(session) == BitDepth::U8 {
                // `Layer.pixels` has the exact values, and an old entry would hide the paint.
                session.v5.deep.layers.remove(&id);
            }
        }
        session.dirty = true;
        Ok(report)
    }

    /// Removes the stroke. The document has the same pixels as before.
    pub fn cancel(mut self, session: &mut StudioSession) {
        if let Ok((data, w, h, _)) = canvas(session, self.place) {
            if (w as usize, h as usize) == (self.painter.setup().w, self.painter.setup().h) {
                self.painter.restore(data);
            }
        }
        self.take_deep(session);
        undo_begin(session, self.place, self.original.take());
    }
}

/// Puts a target back that `begin` changed.
fn undo_begin(session: &mut StudioSession, place: Place, original: Option<Original>) {
    match (original, place) {
        (Some(Original::Layer { pixels, x, y }), Place::Layer(id)) => {
            if let Some(l) = session.doc.layers.iter_mut().find(|l| l.id == id) {
                l.pixels = pixels;
                (l.offset_x, l.offset_y) = (x, y);
            }
        }
        (Some(Original::NoSelection(old)), _) => {
            session.doc.selection = old;
            session.doc.has_selection = false;
        }
        _ => {}
    }
}

/// Copies the pixels from the rectangle `from` into a new transparent image with the rectangle `to`.
fn place_in(src: &Surface, from: &IRect, to: &IRect) -> Surface {
    let mut out = Surface::blank(to.w() as u32, to.h() as u32);
    let r = from.intersect(to);
    if r.is_empty() {
        return out;
    }
    let n = r.w() * 4;
    for y in r.y0..r.y1 {
        let a = ((y - from.y0) as usize * src.w as usize + (r.x0 - from.x0) as usize) * 4;
        let b = ((y - to.y0) as usize * to.w() + (r.x0 - to.x0) as usize) * 4;
        if let (Some(s), Some(d)) = (src.data.get(a..a + n), out.data.get_mut(b..b + n)) {
            d.copy_from_slice(s);
        }
    }
    out
}

/// The same as [`place_in`] for values with high precision.
fn place_deep(src: &DeepBuffer, from: &IRect, to: &IRect) -> DeepBuffer {
    let mut out = vec![0.0f32; to.w() * to.h() * 4];
    let r = from.intersect(to);
    let n = if r.is_empty() { 0 } else { r.w() * 4 };
    for y in r.y0..r.y1 {
        if n == 0 {
            break;
        }
        let a = ((y - from.y0) as usize * src.w as usize + (r.x0 - from.x0) as usize) * 4;
        let b = ((y - to.y0) as usize * to.w() + (r.x0 - to.x0) as usize) * 4;
        if let (Some(s), Some(d)) = (src.rgba.get(a..a + n), out.get_mut(b..b + n)) {
            d.copy_from_slice(s);
        }
    }
    DeepBuffer { w: to.w() as u32, h: to.h() as u32, rgba: Arc::new(out) }
}

fn to_rect(r: &IRect, w: i32, h: i32) -> Rect {
    let r = r.intersect(&IRect::new(0, 0, w, h));
    let r = if r.is_empty() { IRect::default() } else { r };
    Rect { x: r.x0 as u32, y: r.y0 as u32, w: r.w() as u32, h: r.h() as u32 }
}

/// Paints a complete stroke. If it fails, the document does not change.
pub fn paint_stroke(session: &mut StudioSession, brush: Arc<Brush>, options: StrokeOptions, samples: &[PenSample]) -> Result<StrokeReport, String> {
    let mut stroke = Stroke::begin(session, brush, options)?;
    // Parts of a limited size keep the memory for the dabs small.
    for part in samples.chunks(256) {
        if let Err(e) = stroke.add(session, part) {
            stroke.cancel(session);
            return Err(e);
        }
    }
    stroke.finish(session)
}
