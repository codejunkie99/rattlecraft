//! Liquify: brushes that change a displacement field.
//!
//! A brush stroke is a sequence of dabs. Each dab is a small warp `p -> p + s(p)` inside a
//! circle, and the new field is `d'(p) = s(p) + d(p + s(p))`. The step between two dabs is so
//! small that one dab cannot fold the image. A freeze mask reduces `s` for each node.
//!
//! [`Liquify`] contains the field, the freeze mask and the undo steps. It has no connection
//! to a document. `liquify_session.rs` makes that connection.

use std::sync::Arc;

use rayon::prelude::*;
use serde_json::Value;

use super::field::{Field, MAX_SHIFT, PIN_BOTTOM, PIN_LEFT, PIN_RIGHT, PIN_TOP, auto_step, cubic_at};
use super::geom::{IRect, V2, point_from_json, v2};
use super::sampler::Image;
use crate::studio5::params::Params;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    ForwardWarp,
    Reconstruct,
    Smooth,
    TwirlClockwise,
    TwirlCounterclockwise,
    Pucker,
    Bloat,
    PushLeft,
    PushRight,
    FreezeMask,
    ThawMask,
}

impl Tool {
    /// All tools with the name in JSON and the label for the UI.
    pub const ALL: [(Tool, &'static str, &'static str); 11] = [
        (Tool::ForwardWarp, "forwardWarp", "Forward Warp"),
        (Tool::Reconstruct, "reconstruct", "Reconstruct"),
        (Tool::Smooth, "smooth", "Smooth"),
        (Tool::TwirlClockwise, "twirlClockwise", "Twirl Clockwise"),
        (Tool::TwirlCounterclockwise, "twirlCounterclockwise", "Twirl Counterclockwise"),
        (Tool::Pucker, "pucker", "Pucker"),
        (Tool::Bloat, "bloat", "Bloat"),
        (Tool::PushLeft, "pushLeft", "Push Left"),
        (Tool::PushRight, "pushRight", "Push Right"),
        (Tool::FreezeMask, "freezeMask", "Freeze Mask"),
        (Tool::ThawMask, "thawMask", "Thaw Mask"),
    ];

    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|t| t.0 == self).map_or("", |t| t.1)
    }

    pub fn from_name(name: &str) -> Result<Tool, String> {
        Self::ALL.iter().find(|t| t.1 == name).map(|t| t.0).ok_or_else(|| {
            let names: Vec<&str> = Self::ALL.iter().map(|t| t.1).collect();
            format!("Unknown Liquify tool `{name}`. Use one of: {}", names.join(", "))
        })
    }

    /// True for a tool that follows the movement of the pointer. The other tools also work
    /// while the pointer does not move.
    pub fn needs_movement(self) -> bool {
        matches!(self, Tool::ForwardWarp | Tool::PushLeft | Tool::PushRight)
    }

    fn changes_mask(self) -> bool {
        matches!(self, Tool::FreezeMask | Tool::ThawMask)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    /// The diameter in document pixels, 1 to 15000.
    pub size: f32,
    /// How far the full strength reaches from the center, 0 to 100.
    pub density: f32,
    /// The strength while the pointer moves, 1 to 100.
    pub pressure: f32,
    /// The strength of one time step while the pointer does not move, 0 to 100.
    pub rate: f32,
}

pub const MAX_BRUSH: f32 = 15_000.0;

impl Default for Brush {
    fn default() -> Self {
        Self { size: 100.0, density: 50.0, pressure: 100.0, rate: 80.0 }
    }
}

impl Brush {
    fn checked(self) -> Brush {
        let c = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { lo };
        Brush {
            size: c(self.size, 1.0, MAX_BRUSH),
            density: c(self.density, 0.0, 100.0),
            pressure: c(self.pressure, 0.0, 100.0),
            rate: c(self.rate, 0.0, 100.0),
        }
    }
}

/// One time step of twirl at full rate, in radians.
const TWIRL_STEP: f32 = 5.0 * std::f32::consts::PI / 180.0;
/// One time step of pucker and bloat at full rate.
const SCALE_STEP: f32 = 0.05;
const SMOOTH_STEP: f32 = 0.25;
const RECONSTRUCT_STEP: f32 = 0.15;
/// The push tool moves the pixels by this part of the pointer movement.
const PUSH: f32 = 0.5;
/// The side of one undo tile in nodes.
const TILE: usize = 64;
/// The undo steps use at most this number of bytes.
const HISTORY_BYTES: usize = 512 << 20;

/// The strength of the brush by the distance from the center.
struct Falloff {
    lut: Vec<f32>,
    /// The largest slope for a brush with the radius 1.
    slope: f32,
}

impl Falloff {
    const N: usize = 1024;

    fn new(density: f32) -> Self {
        let power = 2.0 * 8f32.powf(density / 100.0);
        let lut: Vec<f32> = (0..=Self::N + 1)
            .map(|i| {
                let t2 = (i as f32 / Self::N as f32).min(1.0);
                (1.0 - t2.powf(power * 0.5)).powi(2)
            })
            .collect();
        let value = |t: f32| (1.0 - t.powf(power)).powi(2);
        let slope = (0..512).map(|i| (value(i as f32 / 512.0) - value((i + 1) as f32 / 512.0)) * 512.0).fold(1.0, f32::max);
        Self { lut, slope }
    }

    /// `t2` is the squared distance, from 0 to 1.
    #[inline]
    fn at(&self, t2: f32) -> f32 {
        let x = t2 * Self::N as f32;
        let i = (x as usize).min(Self::N);
        let a = self.lut[i];
        a + (x - i as f32) * (self.lut[i + 1] - a)
    }
}

/// The effect of one dab.
#[derive(Clone, Copy)]
enum Kind {
    /// Moves the image by a vector in pixels.
    Move([f32; 2]),
    /// Turns the image clockwise by an angle in radians.
    Turn(f32),
    /// Makes the image smaller (positive) or larger (negative) around the center.
    Scale(f32),
    Smooth,
    Reconstruct,
    Freeze,
    Thaw,
}

/// The nodes of a dab. The last column and row are inclusive.
#[derive(Clone, Copy)]
struct Nodes {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

impl Nodes {
    fn around(c: [f64; 2], r: f64, nx: usize, ny: usize) -> Option<Nodes> {
        let span = |c: f64, n: usize| {
            let (a, b) = ((c - r).ceil().max(0.0), (c + r).floor().min(n as f64 - 1.0));
            (a <= b).then_some((a as usize, b as usize))
        };
        let ((x0, x1), (y0, y1)) = (span(c[0], nx)?, span(c[1], ny)?);
        Some(Nodes { x0, y0, x1, y1 })
    }

    fn expand(&self, n: usize, nx: usize, ny: usize) -> Nodes {
        Nodes {
            x0: self.x0.saturating_sub(n),
            y0: self.y0.saturating_sub(n),
            x1: (self.x1 + n).min(nx - 1),
            y1: (self.y1 + n).min(ny - 1),
        }
    }

    fn w(&self) -> usize {
        self.x1 - self.x0 + 1
    }

    fn h(&self) -> usize {
        self.y1 - self.y0 + 1
    }

    fn tiles(&self, nx: usize) -> impl Iterator<Item = usize> + use<> {
        let across = nx.div_ceil(TILE);
        let (x0, x1) = (self.x0 / TILE, self.x1 / TILE);
        (self.y0 / TILE..=self.y1 / TILE).flat_map(move |y| (x0..=x1).map(move |x| y * across + x))
    }
}

/// The ranges of nodes that belong to a tile.
fn tile_ranges(tile: usize, nx: usize, ny: usize) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
    let across = nx.div_ceil(TILE);
    let (x, y) = (tile % across * TILE, tile / across * TILE);
    (x..(x + TILE).min(nx), y..(y + TILE).min(ny))
}

type Tiles<T> = Vec<(u32, Vec<T>)>;

fn copy_tile<T: Copy>(data: &[T], nx: usize, ny: usize, tile: usize) -> Vec<T> {
    let (xs, ys) = tile_ranges(tile, nx, ny);
    ys.flat_map(|y| data[y * nx + xs.start..y * nx + xs.end].iter().copied()).collect()
}

fn swap_tiles<T: Copy>(data: &mut [T], nx: usize, ny: usize, tiles: &mut Tiles<T>) -> Option<Nodes> {
    let mut all: Option<Nodes> = None;
    for (tile, old) in tiles {
        let (xs, ys) = tile_ranges(*tile as usize, nx, ny);
        let n = Nodes { x0: xs.start, y0: ys.start, x1: xs.end - 1, y1: ys.end - 1 };
        for (row, y) in old.chunks_mut(xs.len()).zip(ys) {
            row.swap_with_slice(&mut data[y * nx + xs.start..y * nx + xs.end]);
        }
        all = Some(all.map_or(n, |a| Nodes { x0: a.x0.min(n.x0), y0: a.y0.min(n.y0), x1: a.x1.max(n.x1), y1: a.y1.max(n.y1) }));
    }
    all
}

/// The previous values that one undo step restores.
enum Change {
    Tiles { field: Tiles<[f32; 2]>, mask: Tiles<f32>, pins: u8 },
    All { field: Field, mask: Option<Arc<Vec<f32>>> },
}

impl Change {
    fn bytes(&self) -> usize {
        match self {
            Change::Tiles { field, mask, .. } => {
                field.iter().map(|t| t.1.len() * 8 + 64).sum::<usize>() + mask.iter().map(|t| t.1.len() * 4 + 64).sum::<usize>()
            }
            Change::All { field, mask } => field.nodes().len() * 8 + mask.as_ref().map_or(0, |m| m.len() * 4),
        }
    }
}

struct Stroke {
    tool: Tool,
    brush: Brush,
    falloff: Falloff,
    last: V2,
    last_pressure: f32,
    /// A movement that is too short for a dab. The next movement or the end includes it.
    pending: Option<(V2, f32)>,
    /// The distance to the next dab for tools with a fixed distance between dabs.
    wait: f64,
    /// The strongest effect of this stroke on each node of the freeze mask. A stroke that
    /// crosses itself must not become stronger than its pressure.
    cover: Vec<f32>,
    /// One flag for each tile that the undo step already contains.
    saved: Vec<bool>,
    field: Tiles<[f32; 2]>,
    mask: Tiles<f32>,
    pins: u8,
}

/// Where the freeze mask comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskOp {
    Replace,
    Add,
    Subtract,
    Intersect,
}

/// A displacement field with brushes, a freeze mask and undo.
pub struct Liquify {
    field: Field,
    /// One value for each node: 0 is free and 1 is frozen. `None` means that all is free.
    mask: Option<Arc<Vec<f32>>>,
    /// The sides that the option "pin edges" can hold.
    sides: u8,
    layer: IRect,
    pin_edges: bool,
    stroke: Option<Stroke>,
    keep_history: bool,
    past: Vec<Change>,
    future: Vec<Change>,
    scratch: Vec<[f32; 2]>,
    work: u64,
}

impl Liquify {
    /// `layer` is the area of the layer pixels and `canvas` is the area of the document. The
    /// field covers both.
    pub fn new(layer: IRect, canvas: IRect) -> Result<Self, String> {
        let mut rect = canvas.union(&layer);
        if rect.w() > 1 << 16 || rect.h() > 1 << 16 {
            // A layer can be very far from the document. Then the field covers only the layer.
            rect = layer;
        }
        let mut field = Field::identity(rect, auto_step(&rect))?;
        // An edge inside the document shows transparency in any case. Only an edge at or
        // outside the border of the document is a visible edge of the picture.
        let side = |on: bool, pin: u8| if on { pin } else { 0 };
        let sides = side(layer.x0 <= canvas.x0, PIN_LEFT)
            | side(layer.y0 <= canvas.y0, PIN_TOP)
            | side(layer.x1 >= canvas.x1, PIN_RIGHT)
            | side(layer.y1 >= canvas.y1, PIN_BOTTOM);
        field.pins = sides;
        Ok(Self {
            field,
            mask: None,
            sides,
            layer,
            pin_edges: true,
            stroke: None,
            keep_history: true,
            past: Vec::new(),
            future: Vec::new(),
            scratch: Vec::new(),
            work: 0,
        })
    }

    pub fn field(&self) -> &Field {
        &self.field
    }

    pub fn pin_edges(&self) -> bool {
        self.pin_edges
    }

    /// Holds the edges of the picture for all later strokes.
    pub fn set_pin_edges(&mut self, on: bool) {
        self.pin_edges = on;
    }

    /// The number of nodes that all dabs calculated. A caller can use it to stop a very long
    /// list of strokes.
    pub fn work(&self) -> u64 {
        self.work
    }

    pub fn is_frozen(&self) -> bool {
        self.mask.as_ref().is_some_and(|m| m.par_iter().any(|v| *v > 0.0))
    }

    /// Starts a stroke. The result is the area of the document that changed.
    pub fn begin(&mut self, tool: Tool, brush: Brush, p: V2, pressure: f32) -> IRect {
        let mut dirty = self.end();
        let brush = brush.checked();
        let p = if p.is_finite() { p } else { v2(-1e6, -1e6) };
        let (nx, ny) = self.field.size();
        if tool.changes_mask() && self.mask.is_none() {
            self.mask = Some(Arc::new(vec![0.0; nx * ny]));
        }
        self.stroke = Some(Stroke {
            tool,
            brush,
            falloff: Falloff::new(brush.density),
            last: p,
            last_pressure: unit(pressure),
            pending: None,
            wait: 0.0,
            cover: if tool.changes_mask() { vec![0.0; nx * ny] } else { Vec::new() },
            saved: vec![false; nx.div_ceil(TILE) * ny.div_ceil(TILE)],
            field: Vec::new(),
            mask: Vec::new(),
            pins: self.field.pins,
        });
        if !tool.needs_movement() {
            dirty = dirty.union(&self.hold());
        }
        dirty
    }

    /// One time step without a movement of the pointer. Call it about 30 times per second
    /// while the button is down.
    pub fn hold(&mut self) -> IRect {
        let Some(mut s) = self.stroke.take() else { return IRect::EMPTY };
        let strength = if s.tool.changes_mask() { s.brush.pressure } else { s.brush.rate } / 100.0 * s.last_pressure;
        let dirty = match s.tool.needs_movement() {
            true => IRect::EMPTY,
            false => {
                let (k, at) = (kind_of(s.tool, [0.0; 2]), s.last);
                self.dab(&mut s, at, k, strength)
            }
        };
        self.stroke = Some(s);
        dirty
    }

    /// Moves the pointer to `p`. The result is the area of the document that changed.
    pub fn drag(&mut self, p: V2, pressure: f32) -> IRect {
        let Some(mut s) = self.stroke.take() else { return IRect::EMPTY };
        let dirty = if p.is_finite() { self.drag_to(&mut s, p, unit(pressure), 0.5) } else { IRect::EMPTY };
        self.stroke = Some(s);
        dirty
    }

    fn drag_to(&mut self, s: &mut Stroke, p: V2, pressure: f32, shortest: f64) -> IRect {
        let (from, from_pressure) = (s.last, s.last_pressure);
        let way = p - from;
        let len = way.len();
        if len < shortest {
            // Many very small steps would blur the field, because each step interpolates it.
            s.pending = Some((p, pressure));
            return IRect::EMPTY;
        }
        s.pending = None;
        let radius = (s.brush.size * 0.5) as f64;
        // Parts of the way that do not touch the field need no dabs.
        let (t0, t1) = match clip_segment(from, p, &self.field.rect(), radius) {
            Some(t) => t,
            None => {
                (s.last, s.last_pressure) = (p, pressure);
                return IRect::EMPTY;
            }
        };
        let base = s.brush.pressure / 100.0;
        let mut dirty = IRect::EMPTY;
        if s.tool.needs_movement() {
            // One dab moves the image by at most half the distance that could fold it.
            let gap = (0.5 * radius / s.falloff.slope as f64).min(0.15 * radius).max(0.5);
            let n = (len / gap).ceil().max(1.0);
            let step = way * (1.0 / n);
            let k = kind_of(s.tool, [step.x as f32, step.y as f32]);
            let (first, last) = ((t0 * n).floor() as u64, (t1 * n).ceil() as u64);
            for i in first..last {
                let t = (i + 1) as f64 / n;
                let pressure = from_pressure + (pressure - from_pressure) * t as f32;
                dirty = dirty.union(&self.dab(s, from.lerp(p, t), k, base * pressure));
            }
        } else {
            let gap = (radius * 0.25).max(0.5);
            let k = kind_of(s.tool, [0.0; 2]);
            let mut at = s.wait;
            if at < t0 * len {
                at += ((t0 * len - at) / gap).ceil() * gap;
            }
            while at <= t1 * len {
                let t = at / len;
                let pressure = from_pressure + (pressure - from_pressure) * t as f32;
                dirty = dirty.union(&self.dab(s, from.lerp(p, t), k, base * pressure));
                at += gap;
            }
            // The phase of the dabs continues in the next part of the way.
            s.wait = (at + ((len - at) / gap).ceil().max(0.0) * gap - len).clamp(0.0, gap);
        }
        (s.last, s.last_pressure) = (p, pressure);
        dirty
    }

    /// Ends the stroke and makes one undo step. The result is the area that the last part
    /// of the movement changed.
    pub fn end(&mut self) -> IRect {
        let Some(mut s) = self.stroke.take() else { return IRect::EMPTY };
        let dirty = match s.pending.take() {
            Some((p, pressure)) => self.drag_to(&mut s, p, pressure, 1e-3),
            None => IRect::EMPTY,
        };
        if !s.field.is_empty() || !s.mask.is_empty() {
            self.remember(Change::Tiles { field: s.field, mask: s.mask, pins: s.pins });
        }
        dirty
    }

    /// Ends the stroke and restores the state before it.
    pub fn cancel_stroke(&mut self) -> IRect {
        let Some(s) = self.stroke.take() else { return IRect::EMPTY };
        self.swap(&mut Change::Tiles { field: s.field, mask: s.mask, pins: s.pins })
    }

    /// Without undo steps, a long list of strokes needs less memory.
    pub fn without_undo(mut self) -> Self {
        self.keep_history = false;
        self
    }

    fn remember(&mut self, c: Change) {
        if !self.keep_history {
            return;
        }
        self.future.clear();
        self.past.push(c);
        let mut bytes: usize = self.past.iter().map(Change::bytes).sum();
        while bytes > HISTORY_BYTES && self.past.len() > 1 {
            bytes -= self.past.remove(0).bytes();
        }
    }

    fn remember_all(&mut self) {
        self.end();
        if self.keep_history {
            self.remember(Change::All { field: self.field.clone(), mask: self.mask.clone() });
        }
    }

    fn swap(&mut self, c: &mut Change) -> IRect {
        let (nx, ny) = self.field.size();
        match c {
            Change::Tiles { field, mask, pins } => {
                std::mem::swap(pins, &mut self.field.pins);
                let mut dirty = IRect::EMPTY;
                if !field.is_empty()
                    && let Some(n) = swap_tiles(self.field.nodes_mut(), nx, ny, field)
                {
                    dirty = self.pixels_of(&n);
                }
                if !mask.is_empty()
                    && let Some(m) = &mut self.mask
                    && let Some(n) = swap_tiles(Arc::make_mut(m).as_mut_slice(), nx, ny, mask)
                {
                    dirty = dirty.union(&self.pixels_of(&n));
                }
                dirty
            }
            Change::All { field, mask } => {
                std::mem::swap(field, &mut self.field);
                std::mem::swap(mask, &mut self.mask);
                self.field.rect()
            }
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// Reverses the last change. The result is the area of the document that changed.
    pub fn undo(&mut self) -> Option<IRect> {
        self.end();
        let mut c = self.past.pop()?;
        let dirty = self.swap(&mut c);
        self.future.push(c);
        Some(dirty)
    }

    pub fn redo(&mut self) -> Option<IRect> {
        self.end();
        let mut c = self.future.pop()?;
        let dirty = self.swap(&mut c);
        self.past.push(c);
        Some(dirty)
    }

    /// Removes a part of the distortion from the areas that are not frozen. 100 percent
    /// removes all.
    pub fn reconstruct(&mut self, percent: f32) -> IRect {
        self.remember_all();
        let k = unit(percent / 100.0);
        let mask = self.mask.clone();
        self.field.nodes_mut().par_iter_mut().enumerate().for_each(|(i, d)| {
            let k = 1.0 - k * (1.0 - mask.as_ref().map_or(0.0, |m| m[i]));
            *d = [d[0] * k, d[1] * k];
        });
        self.field.rect()
    }

    /// Removes the complete distortion and the freeze mask.
    pub fn restore_all(&mut self) -> IRect {
        self.remember_all();
        self.field.nodes_mut().fill([0.0; 2]);
        self.field.pins = self.sides;
        self.mask = None;
        self.field.rect()
    }

    /// Replaces the distortion. A field with another size is scaled to this layer.
    pub fn load(&mut self, field: &Field) -> Result<IRect, String> {
        let same = field.rect() == self.field.rect() && field.step() == self.field.step();
        let mut new = if same {
            field.clone()
        } else if field.rect() == self.field.rect() {
            field.with_step(self.field.step())
        } else {
            field.fitted(self.field.rect(), self.field.step())?
        };
        new.pins &= self.sides;
        self.remember_all();
        self.field = new;
        Ok(self.field.rect())
    }

    /// Adds a warp after the current distortion. The freeze mask reduces it.
    pub fn add(&mut self, next: &Field) -> IRect {
        self.remember_all();
        let old = self.field.clone();
        let mask = self.mask.clone();
        let (r, s) = (old.rect(), old.step() as f64);
        let (nx, _) = old.size();
        self.field.pins &= next.pins;
        self.field.nodes_mut().par_chunks_mut(nx).enumerate().for_each(|(j, row)| {
            for (i, d) in row.iter_mut().enumerate() {
                let p = v2(r.x0 as f64 + 0.5 + i as f64 * s, r.y0 as f64 + 0.5 + j as f64 * s);
                let k = 1.0 - mask.as_ref().map_or(0.0, |m| m[j * nx + i]);
                let step = next.at(p) * k as f64;
                let sum = step + old.at(p + step);
                *d = [bounded(sum.x as f32), bounded(sum.y as f32)];
            }
        });
        r
    }

    /// Changes the freeze mask from a function that gives a value from 0 to 1 for a pixel of
    /// the document.
    pub fn set_mask(&mut self, op: MaskOp, f: impl Fn(i32, i32) -> f32 + Sync) -> IRect {
        self.remember_all();
        let (nx, ny) = self.field.size();
        let (r, s) = (self.field.rect(), self.field.step() as i32);
        let mask = Arc::make_mut(self.mask.get_or_insert_with(|| Arc::new(vec![0.0; nx * ny])));
        mask.par_chunks_mut(nx).enumerate().for_each(|(j, row)| {
            for (i, m) in row.iter_mut().enumerate() {
                let v = unit(f(r.x0 + i as i32 * s, r.y0 + j as i32 * s));
                *m = match op {
                    MaskOp::Replace => v,
                    MaskOp::Add => m.max(v),
                    MaskOp::Subtract => m.min(1.0 - v),
                    MaskOp::Intersect => m.min(v),
                };
            }
        });
        self.field.rect()
    }

    pub fn invert_mask(&mut self) -> IRect {
        self.remember_all();
        let n = self.field.nodes().len();
        let mask = Arc::make_mut(self.mask.get_or_insert_with(|| Arc::new(vec![0.0; n])));
        mask.par_iter_mut().for_each(|m| *m = 1.0 - *m);
        self.field.rect()
    }

    /// Thaws all areas.
    pub fn clear_mask(&mut self) -> IRect {
        self.remember_all();
        self.mask = None;
        self.field.rect()
    }

    /// The freeze mask as an image. 255 is frozen.
    pub fn mask_image(&self, region: IRect) -> Image<u8> {
        let mut out = Image::new(region.intersect(&self.field.rect()));
        let Some(mask) = &self.mask else { return out };
        if out.rect.is_empty() {
            return out;
        }
        let (nx, ny) = self.field.size();
        let (r, inv, rect) = (self.field.rect(), 1.0 / self.field.step() as f32, out.rect);
        out.px.par_chunks_mut(rect.w() as usize).enumerate().for_each(|(y, row)| {
            let gy = (rect.y0 - r.y0 + y as i32) as f32 * inv;
            let j = (gy as usize).min(ny - 1);
            let (j1, fy) = ((j + 1).min(ny - 1), gy - j as f32);
            for (x, v) in row.iter_mut().enumerate() {
                let gx = (rect.x0 - r.x0 + x as i32) as f32 * inv;
                let i = (gx as usize).min(nx - 1);
                let (i1, fx) = ((i + 1).min(nx - 1), gx - i as f32);
                let line = |j: usize| mask[j * nx + i] * (1.0 - fx) + mask[j * nx + i1] * fx;
                *v = ((line(j) * (1.0 - fy) + line(j1) * fy) * 255.0 + 0.5) as u8;
            }
        });
        out
    }

    /// The pixels that the nodes change.
    fn pixels_of(&self, n: &Nodes) -> IRect {
        let (r, s) = (self.field.rect(), self.field.step() as i32);
        // The filter of a pixel uses the next pixel for the size of its area. With a larger
        // step, a node has an effect on two cells in each direction.
        let m = if s == 1 { 1 } else { 2 * s + 1 };
        let at = |base: i32, k: usize| base + k as i32 * s;
        IRect::new(at(r.x0, n.x0) - m, at(r.y0, n.y0) - m, at(r.x0, n.x1) + m + 1, at(r.y0, n.y1) + m + 1).intersect(&r)
    }

    /// Saves the tiles for the undo step before the first change in this stroke.
    fn save_tiles(&self, s: &mut Stroke, n: &Nodes, mask: bool) {
        if !self.keep_history {
            return;
        }
        let (nx, ny) = self.field.size();
        for t in n.tiles(nx) {
            if s.saved[t] {
                continue;
            }
            s.saved[t] = true;
            if mask {
                if let Some(m) = &self.mask {
                    s.mask.push((t as u32, copy_tile(m, nx, ny, t)));
                }
            } else {
                s.field.push((t as u32, copy_tile(self.field.nodes(), nx, ny, t)));
            }
        }
    }

    fn dab(&mut self, s: &mut Stroke, center: V2, kind: Kind, strength: f32) -> IRect {
        let (r, step) = (self.field.rect(), self.field.step());
        let (nx, ny) = self.field.size();
        let inv_step = 1.0 / step as f64;
        let c = [(center.x - r.x0 as f64 - 0.5) * inv_step, (center.y - r.y0 as f64 - 0.5) * inv_step];
        let radius = s.brush.size as f64 * 0.5 * inv_step;
        let Some(n) = Nodes::around(c, radius, nx, ny) else { return IRect::EMPTY };
        if strength <= 0.0 {
            return IRect::EMPTY;
        }
        self.work = self.work.saturating_add(n.w() as u64 * n.h() as u64);
        let changes_mask = matches!(kind, Kind::Freeze | Kind::Thaw);
        self.save_tiles(s, &n, changes_mask);
        let (c, rad) = ([c[0] as f32, c[1] as f32], radius as f32);
        let kind = match kind {
            Kind::Move(v) => Kind::Move([v[0] * inv_step as f32, v[1] * inv_step as f32]),
            k => k,
        };
        let inv_r2 = 1.0 / (rad * rad);
        // The work for a small brush is less than the cost of a parallel loop.
        let min_rows = (16_384 / n.w()).max(1);
        let falloff = &s.falloff;
        let strength_at = move |i: usize, dy: f32| {
            let dx = i as f32 - c[0];
            let t2 = (dx * dx + dy * dy) * inv_r2;
            if t2 < 1.0 { falloff.at(t2) * strength } else { 0.0 }
        };

        if changes_mask {
            let Some(mask) = &mut self.mask else { return IRect::EMPTY };
            let mask = &mut Arc::make_mut(mask)[n.y0 * nx..(n.y1 + 1) * nx];
            let cover = &mut s.cover[n.y0 * nx..(n.y1 + 1) * nx];
            let freeze = matches!(kind, Kind::Freeze);
            mask.par_chunks_mut(nx).zip(cover.par_chunks_mut(nx)).with_min_len(min_rows).enumerate().for_each(|(k, (mask, cover))| {
                let dy = (n.y0 + k) as f32 - c[1];
                for i in n.x0..=n.x1 {
                    let w = strength_at(i, dy).min(1.0);
                    if w > cover[i] {
                        // The part of the old value that stays, relative to the last dab.
                        let keep = (1.0 - w) / (1.0 - cover[i]);
                        cover[i] = w;
                        mask[i] = if freeze { 1.0 - (1.0 - mask[i]) * keep } else { mask[i] * keep };
                    }
                }
            });
            return self.pixels_of(&n);
        }

        let mask = self.mask.as_deref().map(|m| m.as_slice());
        let weight = |i: usize, j: usize, dy: f32| {
            let w = strength_at(i, dy);
            if w == 0.0 { 0.0 } else { w * (1.0 - mask.map_or(0.0, |m| m[j * nx + i])) }
        };
        if let Kind::Reconstruct = kind {
            let rows = &mut self.field.nodes_mut()[n.y0 * nx..(n.y1 + 1) * nx];
            rows.par_chunks_mut(nx).with_min_len(min_rows).enumerate().for_each(|(k, row)| {
                let j = n.y0 + k;
                for (i, d) in row.iter_mut().enumerate().take(n.x1 + 1).skip(n.x0) {
                    let keep = 1.0 - RECONSTRUCT_STEP * weight(i, j, j as f32 - c[1]);
                    *d = [d[0] * keep, d[1] * keep];
                }
            });
            return self.pixels_of(&n);
        }

        // The windows that hold the edges of the picture.
        if !self.pin_edges {
            self.field.pins = 0;
        }
        let pins = if self.pin_edges { self.sides } else { 0 };
        let width = (s.brush.size * 0.25).max(8.0);
        let window = |from: usize, to: usize, origin: i32, lo: Option<i32>, hi: Option<i32>| -> Vec<f32> {
            (from..=to)
                .map(|i| {
                    let x = origin as i64 + i as i64 * step as i64;
                    let a = lo.map_or(f32::MAX, |l| (x - l as i64) as f32);
                    let b = hi.map_or(f32::MAX, |h| (h as i64 - 1 - x) as f32);
                    let t = (a.min(b) / width).clamp(0.0, 1.0);
                    t * t * (3.0 - 2.0 * t)
                })
                .collect()
        };
        let on = |pin: u8, at: i32| (pins & pin != 0).then_some(at);
        let win_x = window(n.x0, n.x1, r.x0, on(PIN_LEFT, self.layer.x0), on(PIN_RIGHT, self.layer.x1));
        let win_y = window(n.y0, n.y1, r.y0, on(PIN_TOP, self.layer.y0), on(PIN_BOTTOM, self.layer.y1));

        // A copy of the old values around the brush.
        let blur = (rad * 0.25).round().max(1.0) as usize;
        let reach = match kind {
            Kind::Move(v) => v[0].hypot(v[1]).ceil() as usize + 3,
            Kind::Turn(a) => (a.abs() * rad).ceil() as usize + 3,
            Kind::Scale(k) => (k.abs() * rad).ceil() as usize + 3,
            _ => blur,
        };
        let o = n.expand(reach, nx, ny);
        let (ow, oh) = (o.w(), o.h());
        let mut old = std::mem::take(&mut self.scratch);
        old.clear();
        for j in o.y0..=o.y1 {
            old.extend_from_slice(&self.field.nodes()[j * nx + o.x0..=j * nx + o.x1]);
        }
        let smooth = matches!(kind, Kind::Smooth);
        if smooth {
            box_blur(&mut old, ow, oh, blur);
        }
        let px = step as f32;
        let rows = &mut self.field.nodes_mut()[n.y0 * nx..(n.y1 + 1) * nx];
        rows.par_chunks_mut(nx).with_min_len(min_rows).enumerate().for_each(|(k, row)| {
            let j = n.y0 + k;
            let dy = j as f32 - c[1];
            let ky = win_y[k];
            for (i, d) in row.iter_mut().enumerate().take(n.x1 + 1).skip(n.x0) {
                let w = weight(i, j, dy);
                if w == 0.0 {
                    continue;
                }
                let kx = win_x[i - n.x0];
                let dx = i as f32 - c[0];
                let mv = match kind {
                    Kind::Move(v) => [-v[0] * w, -v[1] * w],
                    Kind::Turn(a) => {
                        // The angle is at most 5 degrees, so the series is exact enough.
                        let a = -a * w;
                        let a2 = a * a;
                        let (sin, cos1) = (a * (1.0 - a2 * (1.0 / 6.0)), a2 * (a2 * (1.0 / 24.0) - 0.5));
                        [dx * cos1 - dy * sin, dx * sin + dy * cos1]
                    }
                    Kind::Scale(v) => [dx * v * w, dy * v * w],
                    _ => {
                        let b = old[(j - o.y0) * ow + i - o.x0];
                        let w = w * SMOOTH_STEP;
                        *d = [d[0] + (b[0] - d[0]) * w * kx, d[1] + (b[1] - d[1]) * w * ky];
                        continue;
                    }
                };
                let mv = [mv[0] * kx, mv[1] * ky];
                let (gx, gy) = ((i - o.x0) as f32 + mv[0], (j - o.y0) as f32 + mv[1]);
                let v = limited(&old, ow, oh, gx, gy, cubic_at(&old, ow, oh, gx, gy));
                *d = [bounded(v[0] + mv[0] * px), bounded(v[1] + mv[1] * px)];
            }
        });
        self.scratch = old;
        self.pixels_of(&n)
    }
}

/// The effect of a tool at full strength. `way` is the movement of the pointer in pixels.
fn kind_of(tool: Tool, way: [f32; 2]) -> Kind {
    match tool {
        Tool::ForwardWarp => Kind::Move(way),
        // To the left of the pointer direction on the screen, where y points down.
        Tool::PushLeft => Kind::Move([way[1] * PUSH, -way[0] * PUSH]),
        Tool::PushRight => Kind::Move([-way[1] * PUSH, way[0] * PUSH]),
        Tool::TwirlClockwise => Kind::Turn(TWIRL_STEP),
        Tool::TwirlCounterclockwise => Kind::Turn(-TWIRL_STEP),
        Tool::Pucker => Kind::Scale(SCALE_STEP),
        Tool::Bloat => Kind::Scale(-SCALE_STEP),
        Tool::Smooth => Kind::Smooth,
        Tool::Reconstruct => Kind::Reconstruct,
        Tool::FreezeMask => Kind::Freeze,
        Tool::ThawMask => Kind::Thaw,
    }
}

fn unit(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
}

#[inline]
fn bounded(v: f32) -> f32 {
    if v.is_finite() { v.clamp(-MAX_SHIFT, MAX_SHIFT) } else { 0.0 }
}

/// How far an interpolated displacement can be outside the values around it, in pixels. The
/// top of a smooth curve between two nodes is much lower than this.
const SWING: f32 = 0.02;

/// Keeps an interpolated value near the values of the four nodes around its position. In
/// front of a long stroke the displacement changes by many pixels from one node to the next.
/// There the bicubic curve swings past the nodes, and the pixels would change their order.
#[inline]
fn limited(data: &[[f32; 2]], nx: usize, ny: usize, gx: f32, gy: f32, v: [f32; 2]) -> [f32; 2] {
    let cell = |g: f32, n: usize| {
        let i = (g.max(0.0) as usize).min(n - 1);
        (i, (i + 1).min(n - 1))
    };
    let ((x0, x1), (y0, y1)) = (cell(gx, nx), cell(gy, ny));
    let n = [data[y0 * nx + x0], data[y0 * nx + x1], data[y1 * nx + x0], data[y1 * nx + x1]];
    [0, 1].map(|k: usize| {
        let low = n[0][k].min(n[1][k]).min(n[2][k].min(n[3][k]));
        let high = n[0][k].max(n[1][k]).max(n[2][k].max(n[3][k]));
        v[k].max(low - SWING).min(high + SWING)
    })
}

/// The part of the way `a` to `b` that is nearer to `rect` than `radius`, as two factors.
fn clip_segment(a: V2, b: V2, rect: &IRect, radius: f64) -> Option<(f64, f64)> {
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    let axes = [(a.x, b.x, rect.x0, rect.x1), (a.y, b.y, rect.y0, rect.y1)];
    for (a, b, lo, hi) in axes {
        let (lo, hi) = (lo as f64 - radius, hi as f64 + radius);
        let d = b - a;
        if d.abs() < 1e-12 {
            if a < lo || a > hi {
                return None;
            }
            continue;
        }
        let (p, q) = ((lo - a) / d, (hi - a) / d);
        t0 = t0.max(p.min(q));
        t1 = t1.min(p.max(q));
    }
    (t0 <= t1).then_some((t0, t1))
}

/// Replaces each value with the mean of the values in a square around it. Near the edge the
/// mean uses only the values that exist.
fn box_blur(data: &mut [[f32; 2]], nx: usize, ny: usize, r: usize) {
    let line = |get: &dyn Fn(usize) -> [f32; 2], n: usize, out: &mut Vec<[f32; 2]>| {
        out.clear();
        let mut sum = [0.0f64; 2];
        let mut count = 0usize;
        for i in 0..r.min(n) {
            let v = get(i);
            sum = [sum[0] + v[0] as f64, sum[1] + v[1] as f64];
            count += 1;
        }
        for i in 0..n {
            if i + r < n {
                let v = get(i + r);
                sum = [sum[0] + v[0] as f64, sum[1] + v[1] as f64];
                count += 1;
            }
            if i > r {
                let v = get(i - r - 1);
                sum = [sum[0] - v[0] as f64, sum[1] - v[1] as f64];
                count -= 1;
            }
            let k = 1.0 / count.max(1) as f64;
            out.push([(sum[0] * k) as f32, (sum[1] * k) as f32]);
        }
    };
    data.par_chunks_mut(nx).with_min_len(64).for_each_init(Vec::new, |out, row| {
        line(&|i| row[i], nx, out);
        row.copy_from_slice(out);
    });
    // The columns of a transposed copy are rows, so each thread writes its own memory.
    let mut columns = vec![[0.0f32; 2]; nx * ny];
    let src = &*data;
    columns.par_chunks_mut(ny).with_min_len(64).enumerate().for_each_init(Vec::new, |out, (x, column)| {
        line(&|y| src[y * nx + x], ny, out);
        column.copy_from_slice(out);
    });
    data.par_chunks_mut(nx).with_min_len(64).enumerate().for_each(|(y, row)| {
        for (x, v) in row.iter_mut().enumerate() {
            *v = columns[x * ny + y];
        }
    });
}

/// One stroke from JSON.
#[derive(Clone, Debug, PartialEq)]
pub struct StrokeData {
    pub tool: Tool,
    pub brush: Brush,
    /// The position in document pixels and the pen pressure from 0 to 1.
    pub points: Vec<(V2, f32)>,
    /// The number of time steps at the first point.
    pub ticks: u32,
}

pub const MAX_STROKES: usize = 10_000;
pub const MAX_POINTS: usize = 1_000_000;
/// The largest number of nodes that all dabs of one command can calculate.
const MAX_WORK: u64 = 100_000_000_000;

impl StrokeData {
    pub fn from_json(v: &Value) -> Result<StrokeData, String> {
        if !v.is_object() {
            return Err("Each stroke must be an object".into());
        }
        let p = Params(v);
        let d = Brush::default();
        let brush = Brush {
            size: p.f32("size", d.size, 1.0..=MAX_BRUSH)?,
            density: p.f32("density", d.density, 0.0..=100.0)?,
            pressure: p.f32("pressure", d.pressure, 1.0..=100.0)?,
            rate: p.f32("rate", d.rate, 0.0..=100.0)?,
        };
        let tool = Tool::from_name(p.str_or("tool", "forwardWarp")?)?;
        let list = p.array("points")?.filter(|a| !a.is_empty()).ok_or("A stroke needs `points`: a list of [x, y] or [x, y, pressure]")?;
        if list.len() > MAX_POINTS {
            return Err(format!("A stroke can have at most {MAX_POINTS} points"));
        }
        let points = list
            .iter()
            .map(|v| {
                let at = point_from_json(v, "Each stroke point")?;
                let pressure = match v.get(2) {
                    None => 1.0,
                    Some(p) => p.as_f64().filter(|p| (0.0..=1.0).contains(p)).ok_or("The pressure of a stroke point must be between 0 and 1")?,
                };
                Ok((at, pressure as f32))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(StrokeData { tool, brush, points, ticks: p.u32("ticks", 1, 1..=10_000)? })
    }

    pub fn list_from_json(list: &[Value]) -> Result<Vec<StrokeData>, String> {
        if list.len() > MAX_STROKES {
            return Err(format!("At most {MAX_STROKES} strokes are possible"));
        }
        let strokes = list.iter().map(StrokeData::from_json).collect::<Result<Vec<_>, _>>()?;
        if strokes.iter().map(|s| s.points.len()).sum::<usize>() > MAX_POINTS {
            return Err(format!("All strokes together can have at most {MAX_POINTS} points"));
        }
        Ok(strokes)
    }
}

impl Liquify {
    /// Runs a complete stroke. The result is the area of the document that changed.
    pub fn run(&mut self, s: &StrokeData) -> Result<IRect, String> {
        let Some(((first, pressure), rest)) = s.points.split_first() else { return Ok(IRect::EMPTY) };
        let mut dirty = self.begin(s.tool, s.brush, *first, *pressure);
        let steps = (1..s.ticks).map(|_| None).chain(rest.iter().map(Some));
        for step in steps {
            dirty = dirty.union(&match step {
                None => self.hold(),
                Some((p, pressure)) => self.drag(*p, *pressure),
            });
            if self.work > MAX_WORK {
                self.cancel_stroke();
                return Err("The strokes need too much calculation. Use fewer points or a smaller brush.".into());
            }
        }
        Ok(dirty.union(&self.end()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::sampler::{Edge, Rgba8Texture};
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::raster::Surface;
    use serde_json::json;

    const RECT: IRect = IRect { x0: 0, y0: 0, x1: 320, y1: 240 };

    fn liquify() -> Liquify {
        Liquify::new(RECT, RECT).unwrap()
    }

    fn brush(size: f32, density: f32) -> Brush {
        Brush { size, density, pressure: 100.0, rate: 100.0 }
    }

    fn stroke(tool: Tool, b: Brush, points: &[(f64, f64)], ticks: u32) -> StrokeData {
        StrokeData { tool, brush: b, points: points.iter().map(|p| (v2(p.0, p.1), 1.0)).collect(), ticks }
    }

    fn picture() -> Surface {
        let mut s = Surface::blank(320, 240);
        for y in 0..240 {
            for x in 0..320 {
                let c = if (x / 8 + y / 8) % 2 == 0 { 230 } else { 30 };
                s.set_pixel(x, y, Rgba8::new(c, (x / 2) as u8, y as u8, 255));
            }
        }
        s
    }

    /// The smallest determinant of the map. A negative value shows a fold.
    fn smallest_area(f: &Field) -> f64 {
        let r = f.rect();
        let mut worst = f64::MAX;
        for y in r.y0..r.y1 - 1 {
            for x in r.x0..r.x1 - 1 {
                let p = v2(x as f64 + 0.5, y as f64 + 0.5);
                let a = f.source(p);
                let (b, c) = (f.source(p + v2(1.0, 0.0)) - a, f.source(p + v2(0.0, 1.0)) - a);
                worst = worst.min(b.cross(c));
            }
        }
        worst
    }

    #[test]
    fn forward_warp_moves_the_pixels_with_the_pointer() {
        let mut l = liquify();
        let dirty = l.run(&stroke(Tool::ForwardWarp, brush(100.0, 50.0), &[(100.0, 120.0), (117.0, 121.0), (160.0, 130.0)], 1)).unwrap();
        // The pixel below the pointer at the start is below the pointer at the end.
        let s = l.field().source(v2(160.0, 130.0));
        assert!((s - v2(100.0, 120.0)).len() < 0.6, "{s:?}");
        // The result does not depend on the number of pointer events.
        let mut many = liquify();
        let way: Vec<(f64, f64)> = (0..=60).map(|i| (100.0 + i as f64, 120.0 + i as f64 / 6.0)).collect();
        many.run(&stroke(Tool::ForwardWarp, brush(100.0, 50.0), &way, 1)).unwrap();
        let mut one = liquify();
        one.run(&stroke(Tool::ForwardWarp, brush(100.0, 50.0), &[(100.0, 120.0), (160.0, 130.0)], 1)).unwrap();
        for p in [v2(150.0, 100.0), v2(130.0, 140.0), v2(180.0, 128.0)] {
            assert!((many.field().source(p) - one.field().source(p)).len() < 0.8, "{p:?}");
        }
        // Nothing changes outside the reported area, and the area is not larger than necessary.
        for y in 0..240 {
            for x in 0..320 {
                if !dirty.contains(x, y) {
                    assert_eq!(l.field().at(v2(x as f64 + 0.5, y as f64 + 0.5)), v2(0.0, 0.0));
                }
            }
        }
        assert!(dirty.w() <= 165 && dirty.h() <= 116, "{dirty:?}");
    }

    #[test]
    fn a_fast_long_stroke_does_not_fold_the_image() {
        for density in [0.0, 50.0, 100.0] {
            let mut l = liquify();
            l.run(&stroke(Tool::ForwardWarp, brush(80.0, density), &[(60.0, 120.0), (260.0, 120.0)], 1)).unwrap();
            // The pixels on the way of the pointer keep their order.
            for x in 1..320 {
                let at = |x: i32| l.field().source(v2(x as f64 + 0.5, 120.5)).x;
                assert!(at(x) >= at(x - 1) - 1e-3, "density {density}, column {x}");
            }
            // A sharp brush makes a shear at the side of a long way that is steeper than one
            // pixel. For it, the test uses a way with the length of the radius.
            let end = if density == 100.0 { 100.0 } else { 260.0 };
            let mut l = liquify();
            l.run(&stroke(Tool::ForwardWarp, brush(80.0, density), &[(60.0, 100.0), (end, 108.0)], 1)).unwrap();
            let a = smallest_area(l.field());
            assert!(a > 0.0, "density {density}: {a}");
        }
    }

    #[test]
    fn twirl_turns_a_point_by_the_known_angle() {
        for (tool, sign) in [(Tool::TwirlClockwise, 1.0f64), (Tool::TwirlCounterclockwise, -1.0)] {
            let mut l = liquify();
            let c = v2(160.5, 120.5);
            l.run(&stroke(tool, brush(160.0, 100.0), &[(c.x, c.y)], 18)).unwrap();
            // Near the center the brush has the full strength: 18 steps of 5 degrees.
            for rel in [v2(20.0, 0.0), v2(-14.0, 21.0)] {
                let quarter = if sign > 0.0 { v2(-rel.y, rel.x) } else { v2(rel.y, -rel.x) };
                let s = l.field().source(c + quarter);
                assert!((s - (c + rel)).len() < 0.02, "{tool:?} {s:?}");
            }
            // At 85 percent of the radius the angle has the factor of the brush.
            let t = 0.85f64;
            let f = (1.0 - t.powi(16)).powi(2);
            let a = sign * f * std::f64::consts::FRAC_PI_2;
            let s = l.field().source(c + v2(80.0 * t, 0.0).cmul(V2::polar(a)));
            assert!((s - (c + v2(80.0 * t, 0.0))).len() < 0.1, "{s:?}");
            assert_eq!(l.field().at(c + v2(80.0, 0.0)), v2(0.0, 0.0));
        }
    }

    #[test]
    fn pucker_and_bloat_scale_around_the_center() {
        let c = v2(160.5, 120.5);
        for (tool, k) in [(Tool::Pucker, 1.05f64), (Tool::Bloat, 0.95)] {
            let mut l = liquify();
            l.run(&stroke(tool, brush(200.0, 100.0), &[(c.x, c.y)], 6)).unwrap();
            let s = l.field().source(c + v2(20.0, -10.0));
            assert!((s - (c + v2(20.0, -10.0) * k.powi(6))).len() < 0.02, "{tool:?} {s:?}");
            assert!(smallest_area(l.field()) > 0.0);
        }
    }

    #[test]
    fn push_moves_pixels_to_the_side_of_the_movement() {
        // The pointer goes up, so the pixels go to the left.
        let mut l = liquify();
        l.run(&stroke(Tool::PushLeft, brush(80.0, 50.0), &[(160.0, 160.0), (160.0, 80.0)], 1)).unwrap();
        let d = l.field().at(v2(150.0, 120.0));
        assert!(d.x > 10.0 && d.y.abs() < 1.0, "{d:?}");
        let mut r = liquify();
        r.run(&stroke(Tool::PushRight, brush(80.0, 50.0), &[(160.0, 160.0), (160.0, 80.0)], 1)).unwrap();
        assert!(r.field().at(v2(150.0, 120.0)).x < -10.0);
    }

    #[test]
    fn a_frozen_area_does_not_change() {
        let mut l = liquify();
        l.run(&stroke(Tool::FreezeMask, brush(60.0, 100.0), &[(160.0, 120.0)], 1)).unwrap();
        assert!(l.is_frozen());
        let img = l.mask_image(RECT);
        assert_eq!((img.get(160, 120), img.get(160, 170)), (255, 0));
        l.run(&stroke(Tool::ForwardWarp, brush(120.0, 50.0), &[(100.0, 120.0), (220.0, 120.0)], 1)).unwrap();
        for (x, y) in [(160, 120), (150, 125), (168, 112)] {
            // The strength of the brush has a very small rounding error next to its center.
            assert!(l.field().at(v2(x as f64 + 0.5, y as f64 + 0.5)).len() < 1e-3, "{x} {y}");
        }
        assert!(l.field().at(v2(160.0, 80.0)).len() > 5.0);
        // Thaw removes the mask, and then the same place moves.
        l.run(&stroke(Tool::ThawMask, brush(100.0, 100.0), &[(160.0, 120.0)], 1)).unwrap();
        assert!(l.mask_image(RECT).px.iter().all(|v| *v == 0));
        l.run(&stroke(Tool::ForwardWarp, brush(120.0, 50.0), &[(150.0, 120.0), (170.0, 120.0)], 1)).unwrap();
        assert!(l.field().at(v2(170.0, 120.0)).len() > 10.0);
    }

    #[test]
    fn a_freeze_stroke_is_never_stronger_than_its_pressure() {
        let mut l = liquify();
        let b = Brush { pressure: 50.0, ..brush(60.0, 100.0) };
        l.run(&stroke(Tool::FreezeMask, b, &[(100.0, 100.0), (200.0, 100.0), (100.0, 100.0)], 5)).unwrap();
        let img = l.mask_image(RECT);
        assert!((126..=129).contains(&img.get(150, 100)), "{}", img.get(150, 100));
        // A second stroke adds half of the free part.
        l.run(&stroke(Tool::FreezeMask, b, &[(100.0, 100.0), (200.0, 100.0)], 1)).unwrap();
        let v = l.mask_image(RECT).get(150, 100);
        assert!((190..=193).contains(&v), "{v}");
        // Half of the mask gives half of the movement.
        let mut free = liquify();
        let mut half = liquify();
        half.set_mask(MaskOp::Replace, |_, _| 0.5);
        for l in [&mut free, &mut half] {
            l.run(&stroke(Tool::ForwardWarp, brush(200.0, 100.0), &[(150.0, 120.0), (153.0, 120.0)], 1)).unwrap();
        }
        let (a, b) = (free.field().at(v2(151.5, 120.5)).x, half.field().at(v2(151.5, 120.5)).x);
        assert!((b - a * 0.5).abs() < 1e-3, "{a} {b}");
    }

    #[test]
    fn smooth_and_reconstruct_reduce_the_distortion() {
        let mut l = liquify();
        for i in 0..6 {
            let x = 110.0 + i as f64 * 16.0;
            l.run(&stroke(Tool::ForwardWarp, brush(24.0, 60.0), &[(x, 100.0), (x + 6.0, if i % 2 == 0 { 116.0 } else { 90.0 })], 1)).unwrap();
        }
        let rough = |f: &Field| {
            let mut sum = 0.0;
            for y in 80..140 {
                for x in 100..220 {
                    let p = v2(x as f64 + 0.5, y as f64 + 0.5);
                    sum += (f.at(p + v2(1.0, 0.0)) + f.at(p - v2(1.0, 0.0)) - f.at(p) * 2.0).len();
                }
            }
            sum
        };
        let before = (rough(l.field()), l.field().max_displacement());
        l.run(&stroke(Tool::Smooth, brush(200.0, 100.0), &[(160.0, 110.0)], 10)).unwrap();
        assert!(rough(l.field()) < before.0 * 0.2, "{} {}", rough(l.field()), before.0);
        l.run(&stroke(Tool::Reconstruct, brush(300.0, 100.0), &[(160.0, 110.0)], 40)).unwrap();
        assert!(l.field().max_displacement() < before.1 * 0.01);
    }

    #[test]
    fn pinned_edges_stay_opaque() {
        let s = picture();
        let tex = Rgba8Texture::new(&s, 0, 0, Edge::Transparent);
        let strokes = [
            stroke(Tool::ForwardWarp, brush(120.0, 80.0), &[(20.0, 120.0), (150.0, 100.0), (300.0, 20.0), (300.0, 230.0)], 1),
            stroke(Tool::TwirlClockwise, brush(150.0, 100.0), &[(10.0, 10.0)], 30),
            stroke(Tool::Pucker, brush(150.0, 100.0), &[(310.0, 230.0)], 20),
            stroke(Tool::PushRight, brush(90.0, 20.0), &[(0.0, 239.0), (320.0, 239.0)], 1),
            stroke(Tool::Smooth, brush(320.0, 20.0), &[(160.0, 230.0)], 4),
        ];
        for pin in [true, false] {
            let mut l = liquify();
            l.set_pin_edges(pin);
            for s in &strokes {
                l.run(s).unwrap();
            }
            let out = l.field().render(&tex, RECT);
            let clear = out.px.iter().filter(|p| p[3] < 255).count();
            assert_eq!(clear == 0, pin, "{clear} pixels are not opaque");
        }
        // A layer inside the document has no edge to pin.
        let small = Liquify::new(IRect::new(50, 50, 100, 100), RECT).unwrap();
        assert_eq!(small.sides, 0);
        assert_eq!(small.field().rect(), RECT);
    }

    #[test]
    fn undo_and_redo_restore_the_exact_values() {
        let mut l = liquify();
        let mut states = vec![(l.field().clone(), None)];
        let list = [
            stroke(Tool::ForwardWarp, brush(90.0, 50.0), &[(60.0, 60.0), (150.0, 130.0)], 1),
            stroke(Tool::FreezeMask, brush(50.0, 50.0), &[(100.0, 100.0), (200.0, 100.0)], 1),
            stroke(Tool::TwirlClockwise, brush(130.0, 50.0), &[(150.0, 100.0), (160.0, 100.0)], 5),
            stroke(Tool::ThawMask, brush(80.0, 50.0), &[(120.0, 100.0)], 1),
        ];
        for s in &list {
            l.run(s).unwrap();
            states.push((l.field().clone(), l.mask.clone()));
        }
        l.reconstruct(40.0);
        states.push((l.field().clone(), l.mask.clone()));
        l.restore_all();
        states.push((l.field().clone(), l.mask.clone()));
        assert!(l.field().is_identity() && !l.is_frozen());
        let same = |l: &Liquify, s: &(Field, Option<Arc<Vec<f32>>>)| {
            let zero = |m: &Option<Arc<Vec<f32>>>| m.as_ref().is_none_or(|m| m.iter().all(|v| *v == 0.0));
            l.field() == &s.0 && (l.mask == s.1 || (zero(&l.mask) && zero(&s.1)))
        };
        for s in states.iter().rev().skip(1) {
            assert!(l.undo().is_some());
            assert!(same(&l, s));
        }
        assert!(l.undo().is_none());
        for s in &states[1..] {
            assert!(l.redo().is_some());
            assert!(same(&l, s));
        }
        assert!(l.redo().is_none());
        // A new stroke removes the steps for redo. A cancelled stroke changes nothing.
        l.undo();
        l.begin(Tool::Bloat, brush(100.0, 50.0), v2(100.0, 100.0), 1.0);
        l.drag(v2(150.0, 100.0), 1.0);
        l.cancel_stroke();
        assert!(same(&l, &states[states.len() - 2]) && l.can_redo());
        l.run(&list[0]).unwrap();
        assert!(!l.can_redo());
    }

    #[test]
    fn reconstruct_removes_a_part_and_respects_the_freeze_mask() {
        let mut l = liquify();
        l.run(&stroke(Tool::ForwardWarp, brush(150.0, 50.0), &[(100.0, 100.0), (180.0, 120.0)], 1)).unwrap();
        let (p, q) = (v2(180.5, 120.5), v2(150.5, 110.5));
        let (dp, dq) = (l.field().at(p), l.field().at(q));
        l.set_mask(MaskOp::Replace, |x, _| if x < 160 { 1.0 } else { 0.0 });
        l.reconstruct(25.0);
        assert!((l.field().at(p) - dp * 0.75).len() < 1e-4);
        assert_eq!(l.field().at(q), dq);
    }

    #[test]
    fn mask_operations_combine_masks() {
        let mut l = liquify();
        let v = |l: &Liquify, x: i32| l.mask_image(RECT).get(x, 10);
        l.set_mask(MaskOp::Replace, |x, _| if x < 100 { 1.0 } else { 0.0 });
        l.set_mask(MaskOp::Add, |x, _| if x > 200 { 1.0 } else { 0.0 });
        assert_eq!((v(&l, 50), v(&l, 150), v(&l, 250)), (255, 0, 255));
        l.set_mask(MaskOp::Subtract, |x, _| if x > 220 { 1.0 } else { 0.0 });
        assert_eq!((v(&l, 210), v(&l, 250)), (255, 0));
        l.invert_mask();
        assert_eq!((v(&l, 50), v(&l, 150)), (0, 255));
        l.set_mask(MaskOp::Intersect, |x, _| if x < 160 { 1.0 } else { f32::NAN });
        assert_eq!((v(&l, 150), v(&l, 250)), (255, 0));
        l.clear_mask();
        assert!(!l.is_frozen());
    }

    #[test]
    fn a_mesh_can_be_loaded_and_a_second_warp_added() {
        let mut l = liquify();
        l.run(&stroke(Tool::Bloat, brush(150.0, 50.0), &[(120.0, 100.0)], 10)).unwrap();
        let bytes = l.field().to_bytes(0.0);
        let mut other = liquify();
        other.load(&Field::from_bytes(&bytes).unwrap()).unwrap();
        for (a, b) in l.field().nodes().iter().zip(other.field().nodes()) {
            assert!((a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01);
        }
        // The same mesh on a layer with double size gives a warp with double size.
        let big = IRect::new(0, 0, 640, 480);
        let mut other = Liquify::new(big, big).unwrap();
        other.load(l.field()).unwrap();
        let (a, b) = (l.field().at(v2(140.0, 110.0)), other.field().at(v2(280.0, 220.0)));
        assert!((a * 2.0 - b).len() < 0.05, "{a:?} {b:?}");

        let shift = Field::from_map(RECT, 1, |p| p + v2(3.0, 0.0)).unwrap();
        let before = l.field().clone();
        l.add(&shift);
        let p = v2(130.5, 90.5);
        assert!((l.field().source(p) - before.source(p + v2(3.0, 0.0))).len() < 1e-3);
    }

    #[test]
    fn strokes_from_json_report_the_wrong_value() {
        let ok = json!({"tool": "bloat", "size": 40, "density": 10, "pressure": 60, "rate": 5, "ticks": 3, "points": [[1, 2], [3.5, 4, 0.5]]});
        let s = StrokeData::from_json(&ok).unwrap();
        assert_eq!((s.tool, s.ticks, s.points[1]), (Tool::Bloat, 3, (v2(3.5, 4.0), 0.5)));
        for (key, value) in [
            ("tool", json!("blow")),
            ("tool", json!(4)),
            ("size", json!(0)),
            ("size", json!(20000)),
            ("density", json!(101)),
            ("pressure", json!("x")),
            ("rate", json!(-1)),
            ("ticks", json!(0)),
            ("points", json!([])),
            ("points", json!([[1]])),
            ("points", json!([[1, 2, 7]])),
            ("points", json!([[1e12, 2]])),
        ] {
            let mut v = ok.clone();
            v[key] = value;
            assert!(StrokeData::from_json(&v).is_err(), "{v}");
        }
        assert!(StrokeData::from_json(&json!([1])).is_err());
        for (t, name, _) in Tool::ALL {
            assert_eq!((Tool::from_name(name), t.name()), (Ok(t), name));
        }
    }

    #[test]
    fn points_outside_and_invalid_values_have_no_effect() {
        let mut l = liquify();
        for tool in Tool::ALL.map(|t| t.0) {
            let far = stroke(tool, brush(100.0, 50.0), &[(-900_000.0, 5.0), (-900_000.0, 900_000.0), (900_000.0, 900_000.0)], 3);
            assert_eq!(l.run(&far).unwrap(), IRect::EMPTY);
            assert!(l.begin(tool, brush(f32::NAN, f32::INFINITY), v2(f64::NAN, 0.0), f32::NAN).is_empty());
            assert!(l.drag(v2(f64::INFINITY, 1.0), 1.0).is_empty());
            l.end();
        }
        assert!(l.field().is_identity());
        // A very long way across the picture has dabs only near the picture.
        l.run(&stroke(Tool::ForwardWarp, brush(10.0, 50.0), &[(-900_000.0, 120.0), (900_000.0, 120.0)], 1)).unwrap();
        assert!(l.work() < 1_000_000, "{}", l.work());
        assert!(l.field().nodes().iter().all(|d| d[0].is_finite() && d[1].is_finite()));
        assert!(Liquify::new(IRect::EMPTY, IRect::EMPTY).is_err());
    }
}
