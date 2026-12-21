// AUTO-GENERATED from crates/doc (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Layered document model for RattleCraft (L1).
/// Stores layers (Raster, Group, Adjustment, Fill, Text, Shape, SmartObject),
/// pixel masks, blend modes, all 16 adjustment kinds, layer effects, guides,
/// selections, vector paths, and metadata with zero `std`/`String` dependencies.

use std::vec::Vec;
use crate::rt_core::color::{BitDepth, BlendMode, ColorMode, Rgba8};
use crate::rt_core::geom::{MAX_DIM, clamp_u32};
use crate::rt_core::raster::{Mask8, Surface};

/// The ids from this value up stay free, so that a document from a file can always get new
/// layers. The value is `u32::MAX - 2^20`.
pub const LAYER_ID_LIMIT: u32 = 4293918719;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerKind {
    Raster,
    Group,
    Adjustment,
    Fill,
    Text,
    Shape,
    SmartObject,
}

impl LayerKind {
    pub fn to_u8(self) -> u8 {
        match self {
            LayerKind::Raster => 0,
            LayerKind::Group => 1,
            LayerKind::Adjustment => 2,
            LayerKind::Fill => 3,
            LayerKind::Text => 4,
            LayerKind::Shape => 5,
            LayerKind::SmartObject => 6,
        }
    }

    pub fn from_u8(v: u8) -> LayerKind {
        match v {
            0 => LayerKind::Raster,
            1 => LayerKind::Group,
            2 => LayerKind::Adjustment,
            3 => LayerKind::Fill,
            4 => LayerKind::Text,
            5 => LayerKind::Shape,
            6 => LayerKind::SmartObject,
            _ => LayerKind::Raster,
        }
    }
}

/// All 16 non-destructive adjustment kinds matching PhotoCraft / Photoshop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdjustmentParams {
    BrightnessContrast { brightness: i32, contrast: i32 },
    Levels { in_black: u8, in_white: u8, gamma_x100: u16, out_black: u8, out_white: u8 },
    Curves { shadows: i16, midtones: i16, highlights: i16, black_pt: u8, white_pt: u8 },
    Exposure { exposure_x100: i32, offset_x1000: i32, gamma_x100: u16 },
    Vibrance { vibrance: i32, saturation: i32 },
    HueSaturation { hue: i32, saturation: i32, lightness: i32, colorize: bool },
    ColorBalance { shadows_r: i16, shadows_g: i16, shadows_b: i16, mid_r: i16, mid_g: i16, mid_b: i16, hi_r: i16, hi_g: i16, hi_b: i16 },
    BlackWhite { reds: i16, yellows: i16, greens: i16, cyans: i16, blues: i16, magentas: i16 },
    PhotoFilter { color: Rgba8, density: u8 },
    ChannelMixer { r_pct: i16, g_pct: i16, b_pct: i16, mono: bool },
    Invert,
    Posterize { levels: u8 },
    Threshold { level: u8 },
    GradientMap { dark: Rgba8, light: Rgba8 },
    SelectiveColor { cyan: i16, magenta: i16, yellow: i16, black: i16 },
    ColorLookup { warmth: i16, contrast: i16, fade: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillSpec {
    Solid { color: Rgba8 },
    LinearGradient { start: Rgba8, end: Rgba8, angle_deg: i32 },
    RadialGradient { inner: Rgba8, outer: Rgba8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Rect,
    RoundedRect,
    Ellipse,
    Triangle,
    Polygon,
    Star,
    Line,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShapeStyle {
    pub kind: ShapeKind,
    pub fill: Rgba8,
    pub stroke: Rgba8,
    pub stroke_width: u16,
    pub corner_radius: u16,
    pub sides: u8,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Non-destructive Photoshop-style layer effects stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerEffects {
    pub effects_enabled: bool,
    pub drop_shadow_on: bool,
    pub drop_shadow_color: Rgba8,
    pub drop_shadow_opacity: u8,
    pub drop_shadow_dx: i16,
    pub drop_shadow_dy: i16,
    pub drop_shadow_blur: u8,
    pub outer_glow_on: bool,
    pub outer_glow_color: Rgba8,
    pub outer_glow_opacity: u8,
    pub outer_glow_radius: u8,
    pub stroke_on: bool,
    pub stroke_color: Rgba8,
    pub stroke_width: u8,
    pub color_overlay_on: bool,
    pub color_overlay_color: Rgba8,
    pub color_overlay_opacity: u8,
}

impl LayerEffects {
    pub fn none() -> LayerEffects {
        LayerEffects {
            effects_enabled: true,
            drop_shadow_on: false,
            drop_shadow_color: Rgba8::new(0, 0, 0, 255),
            drop_shadow_opacity: 150,
            drop_shadow_dx: 4,
            drop_shadow_dy: 6,
            drop_shadow_blur: 8,
            outer_glow_on: false,
            outer_glow_color: Rgba8::new(96, 175, 255, 255),
            outer_glow_opacity: 180,
            outer_glow_radius: 10,
            stroke_on: false,
            stroke_color: Rgba8::new(255, 255, 255, 255),
            stroke_width: 3,
            color_overlay_on: false,
            color_overlay_color: Rgba8::new(59, 130, 246, 255),
            color_overlay_opacity: 128,
        }
    }

    pub fn has_any(self) -> bool {
        self.effects_enabled && (self.drop_shadow_on || self.outer_glow_on || self.stroke_on || self.color_overlay_on)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerFlags {
    pub visible: bool,
    pub locked_pixels: bool,
    pub locked_position: bool,
    pub locked_all: bool,
    pub alpha_lock: bool,
    pub clipped: bool,
    pub mask_enabled: bool,
    pub color_label: u8,
}

impl LayerFlags {
    pub fn default_flags() -> LayerFlags {
        LayerFlags {
            visible: true,
            locked_pixels: false,
            locked_position: false,
            locked_all: false,
            alpha_lock: false,
            clipped: false,
            mask_enabled: true,
            color_label: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Guide {
    pub horizontal: bool,
    pub pos_px: i32,
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub id: u32,
    pub parent_id: u32,
    pub name: Vec<u8>,
    pub kind: LayerKind,
    pub blend: BlendMode,
    pub opacity: u8,
    pub fill_opacity: u8,
    pub offset_x: i32,
    pub offset_y: i32,
    pub flags: LayerFlags,
    pub effects: LayerEffects,
    pub adjustment: AdjustmentParams,
    pub fill: FillSpec,
    pub shape: ShapeStyle,
    pub has_pixels: bool,
    pub pixels: Surface,
    pub has_mask: bool,
    pub mask: Mask8,
}

impl Layer {
    pub fn new_raster(id: u32, name: &[u8], w: u32, h: u32, bg: Rgba8) -> Layer {
        let mut nm = Vec::new();
        nm.extend_from_slice(name);
        Layer {
            id,
            parent_id: 0,
            name: nm,
            kind: LayerKind::Raster,
            blend: BlendMode::Normal,
            opacity: 255,
            fill_opacity: 255,
            offset_x: 0,
            offset_y: 0,
            flags: LayerFlags::default_flags(),
            effects: LayerEffects::none(),
            adjustment: AdjustmentParams::BrightnessContrast { brightness: 0, contrast: 0 },
            fill: FillSpec::Solid { color: Rgba8::white() },
            shape: ShapeStyle {
                kind: ShapeKind::Rect,
                fill: Rgba8::new(59, 130, 246, 255),
                stroke: Rgba8::white(),
                stroke_width: 0,
                corner_radius: 0,
                sides: 5,
                x: 0,
                y: 0,
                w: 100,
                h: 100,
            },
            has_pixels: true,
            pixels: Surface::new(w, h, bg),
            has_mask: false,
            mask: Mask8::new(1, 1, 255),
        }
    }

    pub fn new_adjustment(id: u32, name: &[u8], adj: AdjustmentParams) -> Layer {
        let mut nm = Vec::new();
        nm.extend_from_slice(name);
        let mut l = Layer::new_raster(id, nm.as_slice(), 1, 1, Rgba8::transparent());
        l.kind = LayerKind::Adjustment;
        l.adjustment = adj;
        l.has_pixels = false;
        l
    }

    pub fn new_fill(id: u32, name: &[u8], fill: FillSpec) -> Layer {
        let mut nm = Vec::new();
        nm.extend_from_slice(name);
        let mut l = Layer::new_raster(id, nm.as_slice(), 1, 1, Rgba8::transparent());
        l.kind = LayerKind::Fill;
        l.fill = fill;
        l.has_pixels = false;
        l
    }

    pub fn clone_layer(&self, new_id: u32) -> Layer {
        let mut nm = Vec::new();
        nm.extend_from_slice(self.name.as_slice());
        Layer {
            id: new_id,
            parent_id: self.parent_id,
            name: nm,
            kind: self.kind,
            blend: self.blend,
            opacity: self.opacity,
            fill_opacity: self.fill_opacity,
            offset_x: self.offset_x,
            offset_y: self.offset_y,
            flags: self.flags,
            effects: self.effects,
            adjustment: self.adjustment,
            fill: self.fill,
            shape: self.shape,
            has_pixels: self.has_pixels,
            pixels: self.pixels.clone_surface(),
            has_mask: self.has_mask,
            mask: self.mask.clone_mask(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Document {
    pub w: u32,
    pub h: u32,
    pub ppi: u32,
    pub mode: ColorMode,
    pub depth: BitDepth,
    pub next_layer_id: u32,
    pub active_layer: usize,
    pub layers: Vec<Layer>,
    pub has_selection: bool,
    pub selection: Mask8,
    pub guides: Vec<Guide>,
}

impl Document {
    pub fn new(raw_w: u32, raw_h: u32, bg: Rgba8) -> Document {
        let w = clamp_u32(raw_w, 1, MAX_DIM);
        let h = clamp_u32(raw_h, 1, MAX_DIM);
        let mut layers = Vec::new();
        layers.push(Layer::new_raster(1, b"Background", w, h, bg));
        Document {
            w,
            h,
            ppi: 72,
            mode: ColorMode::Rgb,
            depth: BitDepth::U8,
            next_layer_id: 2,
            active_layer: 0,
            layers,
            has_selection: false,
            selection: Mask8::new(1, 1, 0),
            guides: Vec::new(),
        }
    }

    pub fn add_layer(&mut self, mut layer: Layer) -> usize {
        layer.id = self.next_layer_id;
        self.next_layer_id += 1;
        let idx = self.layers.len();
        self.layers.push(layer);
        self.active_layer = idx;
        idx
    }

    /// Makes the layer ids safe after a document was read from a file. A layer gets a new id if
    /// its id is 0, is not below `LAYER_ID_LIMIT`, or belongs to a layer before it. After the
    /// call all ids are different, and `next_layer_id` is larger than each of them.
    pub fn repair_layer_ids(&mut self) {
        let mut next: u32 = 1;
        if self.next_layer_id > next && self.next_layer_id <= LAYER_ID_LIMIT {
            next = self.next_layer_id;
        }
        let mut i: usize = 0;
        while i < self.layers.len() {
            let id = self.layers[i].id;
            if id < LAYER_ID_LIMIT && id >= next {
                next = id + 1;
            }
            i += 1;
        }
        let mut k: usize = 0;
        while k < self.layers.len() {
            let id = self.layers[k].id;
            let mut replace = id == 0 || id >= LAYER_ID_LIMIT;
            let mut j: usize = 0;
            while j < k {
                if self.layers[j].id == id {
                    replace = true;
                }
                j += 1;
            }
            if replace {
                self.layers[k].id = next;
                next += 1;
            }
            k += 1;
        }
        self.next_layer_id = next;
    }

    pub fn find_layer_index(&self, id: u32) -> Option<usize> {
        let mut i: usize = 0;
        while i < self.layers.len() {
            if self.layers[i].id == id {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    pub fn clone_doc(&self) -> Document {
        let mut layers = Vec::new();
        let mut i: usize = 0;
        while i < self.layers.len() {
            let l = &self.layers[i];
            layers.push(l.clone_layer(l.id));
            i += 1;
        }
        let mut guides = Vec::new();
        let mut g: usize = 0;
        while g < self.guides.len() {
            guides.push(self.guides[g]);
            g += 1;
        }
        Document {
            w: self.w,
            h: self.h,
            ppi: self.ppi,
            mode: self.mode,
            depth: self.depth,
            next_layer_id: self.next_layer_id,
            active_layer: self.active_layer,
            layers,
            has_selection: self.has_selection,
            selection: self.selection.clone_mask(),
            guides,
        }
    }
}
