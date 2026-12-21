//! The commands `image.mode.*`: the bit depth and the color mode of the document.
//!
//! Each conversion computes the new pixels of all layers first. Only then it adds the undo step and
//! changes the document, so a conversion that fails has no effect.

use std::collections::HashMap;
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{Value, json};

use super::bitmap::{self, Dot, Screen};
use super::native::{Conversion, Ink, NativeBuffer, Press, PressKey, Samples, Space, gray_of};
use super::palette::{self, ColorCount, Dither, Matcher, Method, hash2};
use super::pixels::{Planes, Transfer, encode, surface};
use super::resample::{self, Kernel};
use super::sync::{Tools, Version, commit, current, native_at_depth, retransfer};
use super::tone::{self, Local, Tone};
use super::{DeepBuffer, Mode, base_mode, depth_of, flat, inks_of, mode_of, palette_of, remember, space_of};
use crate::rt_core::color::{BitDepth, Rgba8};
use crate::rt_core::doc::{AdjustmentParams, FillSpec, Layer};
use crate::rt_core::geom::MAX_DIM;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::params::{ParamSpec, Params, Unit, parse_color};

const fn command(id: &'static str, label: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu: "Image", shortcut: None, description }
}

pub(super) const COMMANDS: &[CommandSpec] = &[
    command("image.mode.duotone", "Duotone…", "Print a gray image with 1 to 4 inks, each with its own curve"),
    command("image.mode.multichannel", "Multichannel", "Change the color channels into independent ink channels"),
    command("image.mode.colorTable", "Color Table…", "Show, change, load or save the color table of an indexed document"),
    command("image.mode.hdrToning", "HDR Toning…", "Compress a large brightness range with exposure, highlight, equalize or local adaptation"),
];

pub(super) const OVERRIDES: &[&str] = &[
    "image.mode.rgb",
    "image.mode.cmyk",
    "image.mode.lab",
    "image.mode.grayscale",
    "image.mode.indexed",
    "image.mode.bitmap",
    "image.mode.8BitsPerChannel",
    "image.mode.16BitsPerChannel",
    "image.mode.32BitsPerChannel",
];

const FLATTEN: ParamSpec = ParamSpec::bool("flatten", "Flatten layers", false);

const GRAY_METHODS: &[&str] = &["luminance", "luma", "average", "lightness"];
const PALETTES: &[&str] = &["adaptive", "exact", "web", "uniform", "custom"];
const PALETTE_METHODS: &[&str] = &["kMeans", "medianCut"];
const FORCED: &[&str] = &["none", "blackWhite", "primaries"];
const DITHERS: &[&str] = &["diffusion", "none", "pattern", "noise"];
const SCREENS: &[&str] = &["diffusion", "threshold", "pattern", "halftone"];
const TONES: &[&str] = &["exposure", "highlight", "equalize", "local"];
const INK_COUNTS: &[&str] = &["monotone", "duotone", "tritone", "quadtone"];

const GRAY: &[ParamSpec] = &[ParamSpec::choice("method", "Method", GRAY_METHODS, 0), FLATTEN];

const INDEXED: &[ParamSpec] = &[
    ParamSpec::choice("palette", "Palette", PALETTES, 0),
    ParamSpec::int("colors", "Colors", Unit::None, 2, 256, 256),
    ParamSpec::choice("method", "Color selection", PALETTE_METHODS, 0),
    ParamSpec::choice("forced", "Forced colors", FORCED, 0),
    ParamSpec::choice("dither", "Dither", DITHERS, 0),
    ParamSpec::float("ditherAmount", "Dither amount", Unit::Percent, 0.0, 100.0, 75.0),
    ParamSpec::bool("preserveExact", "Keep exact colors", true),
    ParamSpec::bool("transparency", "Transparency", true),
    ParamSpec::bool("blendMatte", "Blend edges with the matte color", false),
    ParamSpec::color("matte", "Matte", [255, 255, 255]),
    ParamSpec::file("paletteFile", "Color table file", &["act"], false),
    FLATTEN,
];

const BITMAP: &[ParamSpec] = &[
    ParamSpec::choice("method", "Method", SCREENS, 0),
    ParamSpec::int("level", "Threshold", Unit::None, 0, 255, 128),
    ParamSpec::float("frequency", "Lines per inch", Unit::None, 1.0, 999.0, 53.0),
    ParamSpec::float("angle", "Screen angle", Unit::Degrees, -180.0, 180.0, 45.0),
    ParamSpec::choice("shape", "Dot shape", Dot::NAMES, 0),
    ParamSpec::int("outputPpi", "Output resolution (0 = document)", Unit::None, 0, 9999, 0),
    FLATTEN,
];

const TONING: &[ParamSpec] = &[
    ParamSpec::choice("method", "Method", TONES, 0),
    ParamSpec::float("exposure", "Exposure", Unit::None, -20.0, 20.0, 0.0),
    ParamSpec::float("gamma", "Gamma", Unit::None, 0.1, 9.99, 1.0),
    ParamSpec::float("radius", "Radius", Unit::Pixels, 1.0, 500.0, 64.0),
    ParamSpec::float("strength", "Edge strength", Unit::None, 0.1, 4.0, 0.5),
    ParamSpec::float("detail", "Detail", Unit::Percent, -100.0, 300.0, 0.0),
    ParamSpec::float("shadow", "Shadow", Unit::Percent, -100.0, 100.0, 0.0),
    ParamSpec::float("highlight", "Highlight", Unit::Percent, -100.0, 100.0, 0.0),
    ParamSpec::float("saturation", "Saturation", Unit::Percent, -100.0, 100.0, 0.0),
    ParamSpec::bool("dither", "Dither to 8 bits", false),
    FLATTEN,
];

const DUOTONE: &[ParamSpec] = &[
    ParamSpec::choice("type", "Type", INK_COUNTS, 1),
    ParamSpec::color("ink1", "Ink 1", INKS[0].1),
    ParamSpec::float("ink1Midtone", "Ink 1 at 50 %", Unit::Percent, 0.0, 100.0, 50.0),
    ParamSpec::color("ink2", "Ink 2", INKS[1].1),
    ParamSpec::float("ink2Midtone", "Ink 2 at 50 %", Unit::Percent, 0.0, 100.0, 50.0),
    ParamSpec::color("ink3", "Ink 3", INKS[2].1),
    ParamSpec::float("ink3Midtone", "Ink 3 at 50 %", Unit::Percent, 0.0, 100.0, 50.0),
    ParamSpec::color("ink4", "Ink 4", INKS[3].1),
    ParamSpec::float("ink4Midtone", "Ink 4 at 50 %", Unit::Percent, 0.0, 100.0, 50.0),
    FLATTEN,
];

const TABLE: &[ParamSpec] = &[
    ParamSpec::int("index", "Position (-1 = none)", Unit::None, -1, 255, -1),
    ParamSpec::color("color", "New color", [0, 0, 0]),
    ParamSpec::file("loadFile", "Load a color table", &["act"], false),
    ParamSpec::file("saveFile", "Save the color table", &["act"], true),
];

/// Default inks: name and color.
const INKS: [(&str, [u8; 3]); 4] = [("Black", [0, 0, 0]), ("Orange", [224, 120, 32]), ("Blue", [32, 96, 176]), ("Yellow", [248, 208, 48])];

pub(super) fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "image.mode.grayscale" => GRAY,
        "image.mode.indexed" => INDEXED,
        "image.mode.bitmap" => BITMAP,
        "image.mode.duotone" => DUOTONE,
        "image.mode.colorTable" => TABLE,
        "image.mode.8BitsPerChannel" | "image.mode.16BitsPerChannel" | "image.mode.hdrToning" => TONING,
        "image.mode.rgb" | "image.mode.cmyk" | "image.mode.lab" | "image.mode.multichannel" => &[FLATTEN],
        _ => &[],
    }
}

pub(super) fn dispatch(session: &mut StudioSession, id: &str, p: Params) -> Option<Result<Value, String>> {
    Some(match id {
        "image.mode.rgb" => plain(session, p, Mode::Rgb, "RGB"),
        "image.mode.cmyk" => plain(session, p, Mode::Cmyk, "CMYK"),
        "image.mode.lab" => plain(session, p, Mode::Lab, "Lab"),
        "image.mode.multichannel" => plain(session, p, Mode::Multichannel, "Multichannel"),
        "image.mode.grayscale" => grayscale(session, p),
        "image.mode.indexed" => indexed(session, p),
        "image.mode.bitmap" => to_bitmap(session, p),
        "image.mode.duotone" => duotone(session, p),
        "image.mode.colorTable" => color_table(session, p),
        "image.mode.8BitsPerChannel" => set_depth(session, p, BitDepth::U8),
        "image.mode.16BitsPerChannel" => set_depth(session, p, BitDepth::U16),
        "image.mode.32BitsPerChannel" => set_depth(session, p, BitDepth::F32),
        "image.mode.hdrToning" => hdr_toning(session, p),
        _ => return None,
    })
}

/// One option of a choice parameter. The first name of the list or of the specification is the default.
fn choice<'a>(p: Params<'a>, key: &str, names: &[&'static str], default: usize) -> Result<&'static str, String> {
    let Some(name) = p.str(key)? else { return Ok(names[default]) };
    names.iter().copied().find(|n| *n == name).ok_or_else(|| format!("`{key}` must be one of: {}", names.join(", ")))
}

// ---------------------------------------------------------------------------------------
// The conversion of a complete document

/// The new mode of the document.
struct Target {
    mode: Mode,
    space: Space,
    depth: BitDepth,
    inks: Vec<Ink>,
    palette: Vec<[u8; 3]>,
    /// New width, height and resolution. Only for a flattened document.
    size: Option<(u32, u32, u32)>,
}

impl Target {
    fn new(mode: Mode, space: Space, depth: BitDepth) -> Self {
        Self { mode, space, depth, inks: Vec::new(), palette: Vec::new(), size: None }
    }

    /// The mode of the document with another depth.
    fn same_mode(session: &StudioSession, depth: BitDepth) -> Self {
        Self { inks: inks_of(session).to_vec(), palette: palette_of(session), ..Self::new(mode_of(session), space_of(session), depth) }
    }
}

/// The new content of a layer.
enum Pixels {
    /// Float pixels in the transfer curve of the new depth.
    Rgba(DeepBuffer),
    Native(NativeBuffer),
}

/// The old content of a layer.
struct Source<'a> {
    version: &'a Version,
    conv: &'a Conversion<'a>,
}

impl Source<'_> {
    /// Float pixels in the transfer curve of the old depth. The values have no rounding step,
    /// so a conversion between two modes does not lose precision on the way.
    fn rgba(&self) -> DeepBuffer {
        match &self.version.native {
            Some(n) => {
                let p = self.conv.to_rgba(&n.to_planes());
                DeepBuffer { w: n.w, h: n.h, rgba: Arc::new(p.data) }
            }
            None => self.version.pixels(),
        }
    }

    fn native(&self, space: Space) -> Option<&NativeBuffer> {
        self.version.native.as_ref().filter(|n| n.space == space)
    }

    /// Encoded float pixels.
    fn encoded(&self) -> DeepBuffer {
        retransfer(&self.rgba(), Transfer::of(self.conv.depth), Transfer::Encoded)
    }
}

/// The inks of a layer before the document became RGB or Lab.
///
/// A press shows one color with many combinations of inks, and the tables of a press profile
/// are not exact inverse functions. A second conversion thus cannot find the first inks. A
/// pixel that still has the color of its old inks gets these inks again.
#[derive(Clone)]
pub(super) struct Former {
    press: Option<PressKey>,
    space: Space,
    depth: BitDepth,
    /// The pixels that the inks gave in the new mode, as [`Source::rgba`] reads them.
    rgba: DeepBuffer,
    inks: NativeBuffer,
}

impl Former {
    /// Puts the old inks into `fresh`, the new inks of the pixels `now`.
    fn recall(&self, press: Option<PressKey>, from: &Conversion, now: &DeepBuffer, mut fresh: NativeBuffer) -> NativeBuffer {
        let fits = self.press == press && self.space == from.space && self.depth == from.depth;
        let (old, n) = (&self.rgba, fresh.stride());
        if !fits || (old.w, old.h, old.rgba.len()) != (now.w, now.h, now.rgba.len()) || (fresh.w, fresh.h) != (now.w, now.h) {
            return fresh;
        }
        let same = |i: usize| old.rgba[i * 4..i * 4 + 3] == now.rgba[i * 4..i * 4 + 3];
        match (&mut fresh.samples, &self.inks.samples) {
            (Samples::U8(new), Samples::U8(old)) => put_where(Arc::make_mut(new).as_mut_slice(), old, n, same),
            (Samples::U16(new), Samples::U16(old)) => put_where(Arc::make_mut(new).as_mut_slice(), old, n, same),
            (Samples::F32(new), Samples::F32(old)) => put_where(Arc::make_mut(new).as_mut_slice(), old, n, same),
            _ => {}
        }
        fresh
    }
}

/// Copies the color channels of the pixels for which `same` is true. Alpha stays.
fn put_where<T: Copy + Send + Sync>(to: &mut [T], from: &[T], n: usize, same: impl Fn(usize) -> bool + Sync) {
    const PART: usize = 1 << 12;
    to.par_chunks_mut(PART * n).zip(from.par_chunks(PART * n)).enumerate().for_each(|(part, (to, from))| {
        for (i, (to, from)) in to.chunks_exact_mut(n).zip(from.chunks_exact(n)).enumerate() {
            if same(part * PART + i) {
                to[..n - 1].copy_from_slice(&from[..n - 1]);
            }
        }
    });
}

/// The layers that a conversion reads: all pixel layers, or the flattened document with id 0.
fn sources(session: &StudioSession, flatten: bool) -> Result<Vec<(u32, Version)>, String> {
    if flatten {
        return Ok(vec![(0, flat::flatten(session)?)]);
    }
    let ids = session.doc.layers.iter().filter(|l| l.has_pixels).map(|l| l.id);
    ids.filter_map(|id| current(session, id).map(|v| v.map(|v| (id, v))).transpose()).collect()
}

fn convert(
    session: &mut StudioSession,
    label: &str,
    target: Target,
    sources: Vec<(u32, Version)>,
    flatten: bool,
    make: impl Fn(&Source) -> Result<Pixels, String>,
) -> Result<usize, String> {
    let old = Tools::of(session);
    let table = (target.space == Space::Indexed).then(|| Matcher::new(&target.palette));
    let new = Tools::new(target.space, target.depth, &target.inks, table);
    let mut colors: Vec<Rgba8> = Vec::new();
    if target.space != Space::Rgb && !flatten {
        visit_colors(session, &mut |c| colors.push(*c));
    }
    let mut done = Vec::with_capacity(sources.len());
    // The first use of the press profile takes time, so other conversions do not read it.
    let press = [space_of(session), target.space].contains(&Space::Cmyk).then(|| Press::of(session).key());
    let mut former = HashMap::new();
    {
        let (from, to) = (old.conversion(session), new.conversion(session));
        for (id, version) in sources {
            let v = match make(&Source { version: &version, conv: &from })? {
                Pixels::Rgba(b) => {
                    let mut v = Version::from_deep(&to, None, b.clone())?;
                    if to.space == Space::Cmyk
                        && !flatten
                        && let Some(f) = session.v5.deep.former.get(&id)
                        && let Some(n) = v.native.take()
                    {
                        v = Version::from_native(&to, f.recall(press, &from, &b, n));
                    }
                    v
                }
                Pixels::Native(n) => Version::from_native(&to, n),
            };
            if matches!(to.space, Space::Rgb | Space::Lab)
                && !flatten
                && let Some(inks) = version.native.filter(|n| n.space == Space::Cmyk)
            {
                let rgba = Source { version: &v, conv: &to }.rgba();
                former.insert(id, Former { press, space: to.space, depth: to.depth, rgba, inks });
            }
            done.push((id, v));
        }
        if !colors.is_empty() {
            let data: Vec<u8> = colors.iter().flat_map(|c| [c.r, c.g, c.b, 255]).collect();
            let mapped = Version::from_surface(&to, &surface(colors.len() as u32, 1, data))?;
            for (c, m) in colors.iter_mut().zip(mapped.copy.data.chunks_exact(4)) {
                *c = Rgba8::new(m[0], m[1], m[2], c.a);
            }
        }
    }
    if flatten && session.doc.next_layer_id == u32::MAX {
        return Err("The document has no free layer id".into());
    }
    // All steps that can fail are complete.
    remember(session);
    session.push_history(label);
    if flatten {
        let doc = &mut session.doc;
        let id = doc.next_layer_id;
        doc.next_layer_id += 1;
        doc.layers = vec![Layer::new_raster(id, b"Background", 1, 1, Rgba8::transparent())];
        doc.active_layer = 0;
        done[0].0 = id;
        if let Some((w, h, ppi)) = target.size {
            let old = (doc.w as f64, doc.h as f64);
            (doc.w, doc.h, doc.ppi) = (w, h, ppi);
            doc.has_selection = false;
            for g in &mut doc.guides {
                let scale = if g.horizontal { h as f64 / old.1 } else { w as f64 / old.0 };
                g.pos_px = (g.pos_px as f64 * scale).round() as i32;
            }
        }
    } else {
        let mut next = colors.iter();
        if !colors.is_empty() {
            visit_colors(session, &mut |c| {
                if let Some(new) = next.next() {
                    *c = *new;
                }
            });
        }
    }
    session.color_mode = base_mode(target.mode, target.space);
    session.bit_depth = target.depth;
    session.doc.mode = session.color_mode;
    session.doc.depth = target.depth;
    session.indexed_palette = target.palette.iter().map(|c| Rgba8::new(c[0], c[1], c[2], 255)).collect();
    session.solo_channel = None;
    session.channel_vis = [true; 4];
    session.hdr_buffers.clear();
    if target.depth != BitDepth::U8 {
        // The base tests the presence of this map. The pixels are in `State.layers`.
        session.hdr_buffers.extend(done.iter().map(|(id, _)| (*id, Vec::new())));
    }
    let state = &mut session.v5.deep;
    state.clear_pixels();
    (state.mode, state.space, state.inks) = (target.mode, target.space, target.inks);
    state.former = former;
    let count = done.len();
    for (id, v) in done {
        commit(session, id, v)?;
    }
    remember(session);
    session.dirty = true;
    Ok(count)
}

/// Calls `f` for each color that a layer draws without pixels: fills, shapes, effects, type and
/// adjustment colors. The order is always the same.
fn visit_colors(session: &mut StudioSession, f: &mut dyn FnMut(&mut Rgba8)) {
    for l in &mut session.doc.layers {
        match &mut l.fill {
            FillSpec::Solid { color } => f(color),
            FillSpec::LinearGradient { start, end, .. } => [start, end].into_iter().for_each(&mut *f),
            FillSpec::RadialGradient { inner, outer } => [inner, outer].into_iter().for_each(&mut *f),
        }
        match &mut l.adjustment {
            AdjustmentParams::PhotoFilter { color, .. } => f(color),
            AdjustmentParams::GradientMap { dark, light } => [dark, light].into_iter().for_each(&mut *f),
            _ => {}
        }
        let e = &mut l.effects;
        [&mut l.shape.fill, &mut l.shape.stroke, &mut e.drop_shadow_color, &mut e.outer_glow_color, &mut e.stroke_color, &mut e.color_overlay_color]
            .into_iter()
            .for_each(&mut *f);
    }
    let mut ids: Vec<u32> = session.type_specs.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        if let Some(t) = session.type_specs.get_mut(&id) {
            f(&mut t.color);
        }
    }
    let mut ids: Vec<u32> = session.ext_styles.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        if let Some(s) = session.ext_styles.get_mut(&id) {
            [&mut s.inner_shadow_color, &mut s.inner_glow_color, &mut s.grad_start, &mut s.grad_end].into_iter().for_each(&mut *f);
        }
    }
}

// ---------------------------------------------------------------------------------------
// Color modes

fn plain(session: &mut StudioSession, p: Params, mode: Mode, name: &str) -> Result<Value, String> {
    let flatten = p.bool("flatten", false)?;
    let from = space_of(session);
    let space = match mode {
        Mode::Rgb => Space::Rgb,
        Mode::Lab => Space::Lab,
        Mode::Cmyk => Space::Cmyk,
        // Gray stays one black channel. CMYK keeps its 4 inks. Other colors become 3 inks.
        _ => match from {
            Space::Gray | Space::Bitmap => Space::Gray,
            Space::Cmyk | Space::Cmy => from,
            _ => Space::Cmy,
        },
    };
    let depth = depth_of(session);
    let duotone = !inks_of(session).is_empty();
    let target = Target::new(mode, space, depth);
    let layers = sources(session, flatten)?;
    let count = convert(session, &format!("Convert Mode: {name}"), target, layers, flatten, |s| {
        Ok(match s.native(space) {
            // The gray channel of a duotone and of a multichannel document has the same meaning, but in 32 bits only
            // the channel of the duotone is encoded.
            Some(n) if duotone => Pixels::Native(encoded_gray_to_document(n, depth)),
            Some(n) => Pixels::Native(n.clone()),
            None => Pixels::Rgba(s.rgba()),
        })
    })?;
    Ok(json!({"mode": name, "layers": count, "channels": space.colors(), "flattened": flatten}))
}

/// Encoded or linear gray for one color in the transfer curve `t`.
fn gray_value(rgb: [f32; 3], t: Transfer, method: &str) -> f32 {
    if method == "luminance" {
        return gray_of(rgb, t);
    }
    let v = if t == Transfer::Linear { rgb.map(encode) } else { rgb };
    let g = match method {
        "luma" => 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2],
        "average" => (v[0] + v[1] + v[2]) / 3.0,
        _ => 0.5 * (v[0].max(v[1]).max(v[2]) + v[0].min(v[1]).min(v[2])),
    };
    if t == Transfer::Linear { super::pixels::decode(g) } else { g }
}

/// Replaces each color with its gray value.
fn to_gray(b: &DeepBuffer, t: Transfer, method: &str) -> DeepBuffer {
    let mut rgba = b.rgba.as_ref().clone();
    rgba.par_chunks_mut(4 << 12).for_each(|c| {
        for p in c.chunks_exact_mut(4) {
            let g = if p[0] == p[1] && p[1] == p[2] { p[0] } else { gray_value([p[0], p[1], p[2]], t, method) };
            p[..3].fill(g);
        }
    });
    DeepBuffer { w: b.w, h: b.h, rgba: Arc::new(rgba) }
}

fn grayscale(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let flatten = p.bool("flatten", false)?;
    let method = choice(p, "method", GRAY_METHODS, 0)?;
    let depth = depth_of(session);
    let duotone = !inks_of(session).is_empty();
    let layers = sources(session, flatten)?;
    let target = Target::new(Mode::Gray, Space::Gray, depth);
    let count = convert(session, "Convert Mode: Gray", target, layers, flatten, |s| {
        Ok(match s.native(Space::Gray) {
            Some(n) if duotone => Pixels::Native(encoded_gray_to_document(n, depth)),
            Some(n) => Pixels::Native(n.clone()),
            None => Pixels::Rgba(to_gray(&s.rgba(), Transfer::of(depth), method)),
        })
    })?;
    Ok(json!({"mode": "Gray", "method": method, "layers": count, "flattened": flatten}))
}

/// The gray channel of a duotone is encoded at each depth. A gray document with 32 bits
/// stores linear light.
fn encoded_gray_to_document(n: &NativeBuffer, depth: BitDepth) -> NativeBuffer {
    if Transfer::of(depth) == Transfer::Encoded {
        return n.clone();
    }
    let mut p = n.to_planes();
    p.for_rows(|_, row| row.chunks_exact_mut(2).for_each(|v| v[0] = super::pixels::decode(v[0])));
    NativeBuffer::from_planes(&p, Space::Gray, depth)
}

// ---------------------------------------------------------------------------------------
// Indexed color

fn color_list(v: &[Value]) -> Result<Vec<[u8; 3]>, String> {
    if v.is_empty() || v.len() > 256 {
        return Err(format!("A color table has 1 to 256 colors, but the list has {}", v.len()));
    }
    v.iter().map(|c| parse_color(c).map(|c| [c.r, c.g, c.b]).ok_or_else(|| format!("{c} is not a color"))).collect()
}

fn read_table(session: &StudioSession, path: &str) -> Result<Vec<[u8; 3]>, String> {
    palette::read_act(&session.io.read(path)?)
}

fn indexed(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let kind = choice(p, "palette", PALETTES, 0)?;
    let count = p.u32("colors", 256, 2..=256)? as usize;
    let method = if choice(p, "method", PALETTE_METHODS, 0)? == "kMeans" { Method::KMeans } else { Method::MedianCut };
    let dither = match choice(p, "dither", DITHERS, 0)? {
        "none" => Dither::None,
        "pattern" => Dither::Pattern,
        "noise" => Dither::Noise,
        _ => Dither::Diffusion,
    };
    let amount = p.f32("ditherAmount", 75.0, 0.0..=100.0)? / 100.0;
    let keep_exact = p.bool("preserveExact", true)?;
    let transparency = p.bool("transparency", true)?;
    let blend = p.bool("blendMatte", false)? || !transparency;
    let matte = p.color("matte", Rgba8::white())?;
    let forced: &[[u8; 3]] = match choice(p, "forced", FORCED, 0)? {
        "blackWhite" => &[[0, 0, 0], [255, 255, 255]],
        "primaries" => &[[0, 0, 0], [255, 255, 255], [255, 0, 0], [0, 255, 0], [0, 0, 255], [0, 255, 255], [255, 0, 255], [255, 255, 0]],
        _ => &[],
    };
    let pixel_layers = session.doc.layers.iter().filter(|l| l.has_pixels).count();
    // An opaque layer would hide the layers below, so an image without transparency is flat.
    let flatten = p.bool("flatten", false)? || (!transparency && pixel_layers > 1);
    let layers = sources(session, flatten)?;

    // The opaque and transparent pixels of each layer, with the matte color behind them.
    let images: Vec<Vec<u8>> = layers
        .iter()
        .map(|(_, v)| {
            let mut data = v.copy.data.clone();
            data.par_chunks_mut(4 << 14).for_each(|c| {
                for p in c.chunks_exact_mut(4) {
                    let a = p[3] as u32;
                    if transparency && a < 128 {
                        p.fill(0);
                        continue;
                    }
                    if blend && a < 255 {
                        for (c, m) in p.iter_mut().zip([matte.r, matte.g, matte.b]) {
                            *c = ((*c as u32 * a + m as u32 * (255 - a) + 127) / 255) as u8;
                        }
                    }
                    p[3] = 255;
                }
            });
            data
        })
        .collect();
    let clear = images.iter().any(|d| d.par_chunks(4 << 14).any(|c| c.chunks_exact(4).any(|p| p[3] == 0)));
    // File formats store the transparent color in the table, so it needs one position.
    let limit = if clear { 255 } else { 256 };
    let custom = match (p.array("customColors")?, p.str("paletteFile")?) {
        (Some(list), _) => Some(color_list(list)?),
        (None, Some(path)) => Some(read_table(session, path)?),
        (None, None) => None,
    };
    let colors = || ColorCount::new(images.iter().map(Vec::as_slice));
    let mut table = match (kind, custom) {
        ("custom", None) => return Err("A custom palette needs `customColors` or `paletteFile`".into()),
        (_, Some(list)) => list,
        ("web", _) => palette::web(),
        ("uniform", _) => palette::uniform(count),
        ("exact", _) => {
            let c = colors();
            if c.distinct() > limit {
                return Err(format!("The image has {} colors. An exact palette can have {limit}. Use an adaptive palette.", c.distinct()));
            }
            c.exact()
        }
        _ => palette::adaptive(&colors(), count.min(limit), method, forced),
    };
    table.truncate(limit);
    if table.is_empty() {
        table.push([0, 0, 0]);
    }
    let matcher = Matcher::new(&table);
    let ready: Vec<NativeBuffer> = layers
        .iter()
        .zip(&images)
        .map(|((_, v), data)| {
            let index = palette::index_image(data, v.copy.w as usize, &matcher, dither, amount, keep_exact);
            let codes: Vec<u8> = index.iter().zip(data.chunks_exact(4)).flat_map(|(i, p)| [*i, p[3]]).collect();
            NativeBuffer { w: v.copy.w, h: v.copy.h, space: Space::Indexed, samples: Samples::U8(Arc::new(codes)) }
        })
        .collect();
    let next = std::cell::Cell::new(0);
    let target = Target { palette: table.clone(), ..Target::new(Mode::Indexed, Space::Indexed, BitDepth::U8) };
    let count = convert(session, "Convert Mode: Indexed", target, layers, flatten, |_| {
        let i = next.replace(next.get() + 1);
        ready.get(i).cloned().map(Pixels::Native).ok_or_else(|| "The conversion lost a layer".to_string())
    })?;
    Ok(json!({"mode": "Indexed", "palette": table.len(), "transparency": clear, "layers": count, "flattened": flatten}))
}

fn color_table(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    if space_of(session) != Space::Indexed {
        return Err("The document has no color table. Convert it to indexed color first.".into());
    }
    let mut table = palette_of(session);
    let old = table.clone();
    if let Some(path) = p.str("loadFile")? {
        table = read_table(session, path)?;
    }
    if let Some(list) = p.array("colors")? {
        table = color_list(list)?;
    }
    let index = p.i32("index", -1, -1..=255)?;
    if index >= 0 {
        let c = p.color("color", Rgba8::black())?;
        let len = table.len();
        *table.get_mut(index as usize).ok_or_else(|| format!("The color table has {len} colors, so it has no position {index}"))? = [c.r, c.g, c.b];
    }
    if table.len() < old.len() {
        // Pixels can use each old position, so the table must not become shorter.
        table.extend_from_slice(&old[table.len()..]);
    }
    let saved = match p.str("saveFile")? {
        Some(path) => Some(session.io.write(path, &palette::write_act(&table))?.display().to_string()),
        None => None,
    };
    let changed = table != old;
    if changed {
        let target = Target { palette: table.clone(), ..Target::new(Mode::Indexed, Space::Indexed, BitDepth::U8) };
        let layers = sources(session, false)?;
        convert(session, "Color Table", target, layers, false, |s| {
            s.native(Space::Indexed).cloned().map(Pixels::Native).ok_or_else(|| "A layer has no color positions".to_string())
        })?;
    }
    let colors: Vec<String> = table.iter().map(|c| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])).collect();
    Ok(json!({"colors": colors, "palette": table.len(), "changed": changed, "path": saved}))
}

// ---------------------------------------------------------------------------------------
// Bitmap

fn to_bitmap(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let method = choice(p, "method", SCREENS, 0)?;
    let level = p.u32("level", 128, 0..=255)?;
    let frequency = p.f32("frequency", 53.0, 1.0..=999.0)?;
    let angle = p.f32("angle", 45.0, -180.0..=180.0)?;
    let dot = Dot::from_name(p.str_or("shape", "round")?)?;
    let doc_ppi = session.doc.ppi.max(1);
    let ppi = match p.u32("outputPpi", 0, 0..=9999)? {
        0 => doc_ppi,
        n => n,
    };
    let resize = ppi != doc_ppi;
    let size = |v: u32| (v as f64 * ppi as f64 / doc_ppi as f64).round().max(1.0);
    let (w, h) = (size(session.doc.w), size(session.doc.h));
    if resize && (w > MAX_DIM as f64 || h > MAX_DIM as f64) {
        return Err(format!("The output has {w}x{h} pixels. Each side can have {MAX_DIM}. Use a lower output resolution."));
    }
    let screen = match method {
        "threshold" => Screen::Threshold(level as f32 / 255.0),
        "pattern" => Screen::Pattern,
        "halftone" => {
            let cell = ppi as f32 / frequency;
            if cell < 2.0 {
                return Err(format!(
                    "A screen of {frequency} lines per inch needs a resolution of at least {} pixels per inch. The output has {ppi}.",
                    (frequency * 2.0).ceil()
                ));
            }
            Screen::Halftone { cell, angle, dot }
        }
        _ => Screen::Diffusion,
    };
    // A new resolution changes the size of the document, so the layers must become one.
    let flatten = p.bool("flatten", false)? || resize;
    let layers = sources(session, flatten)?;
    let mut target = Target::new(Mode::Bitmap, Space::Bitmap, BitDepth::U8);
    if resize {
        target.size = Some((w as u32, h as u32, ppi));
    }
    let count = convert(session, "Convert Mode: Bitmap", target, layers, flatten, |s| {
        let b = s.encoded();
        let mut gray = Planes::new(b.w as usize, b.h as usize, 2);
        gray.data.par_chunks_mut(2 << 12).zip(b.rgba.par_chunks(4 << 12)).for_each(|(o, c)| {
            for (o, p) in o.chunks_exact_mut(2).zip(c.chunks_exact(4)) {
                o.copy_from_slice(&[gray_of([p[0], p[1], p[2]], Transfer::Encoded), p[3]]);
            }
        });
        if resize {
            gray = resample::resize(&gray, w as usize, h as usize, Kernel::Bicubic);
        }
        let values: Vec<f32> = gray.data.iter().step_by(2).copied().collect();
        let clear = |i: usize| gray.data[i * 2 + 1] < 0.5;
        let bits = bitmap::render(&values, clear, gray.w, screen);
        let codes = bits.iter().enumerate().flat_map(|(i, b)| [*b, if clear(i) { 0 } else { 255 }]).collect();
        Ok(Pixels::Native(NativeBuffer { w: gray.w as u32, h: gray.h as u32, space: Space::Bitmap, samples: Samples::U8(Arc::new(codes)) }))
    })?;
    Ok(
        json!({"mode": "Bitmap", "method": method, "layers": count, "flattened": flatten, "w": session.doc.w, "h": session.doc.h, "ppi": session.doc.ppi}),
    )
}

// ---------------------------------------------------------------------------------------
// Duotone

/// Reads `inks`: a list of objects with `name`, `color` and `curve`. A curve is a list of
/// [input, output] pairs in percent of ink coverage.
fn ink_list(v: &[Value]) -> Result<Vec<Ink>, String> {
    if v.is_empty() || v.len() > 4 {
        return Err(format!("A duotone has 1 to 4 inks, but the list has {}", v.len()));
    }
    v.iter()
        .enumerate()
        .map(|(i, v)| {
            let p = Params(v);
            if !v.is_object() {
                return Err("Each ink must be an object with `name`, `color` and `curve`".to_string());
            }
            let c = p.color("color", Rgba8::new(INKS[i].1[0], INKS[i].1[1], INKS[i].1[2], 255))?;
            let mut curve = Vec::new();
            for point in p.array("curve")?.unwrap_or(&[]) {
                let pair: Vec<f64> = point.as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
                if pair.len() != 2 || pair.iter().any(|v| !(0.0..=100.0).contains(v)) {
                    return Err("Each curve point must have two numbers from 0 to 100".into());
                }
                curve.push((pair[0] as f32 / 100.0, pair[1] as f32 / 100.0));
            }
            if curve.len() > 32 {
                return Err("A curve can have 32 points".into());
            }
            curve.sort_by(|a, b| a.0.total_cmp(&b.0));
            if curve.windows(2).any(|w| w[0].0 == w[1].0) {
                return Err("Two curve points have the same input value".into());
            }
            Ok(Ink { name: p.str_or("name", INKS[i].0)?.chars().take(63).collect(), color: [c.r, c.g, c.b], curve })
        })
        .collect()
}

fn duotone(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let flatten = p.bool("flatten", false)?;
    let depth = depth_of(session);
    let given = INK_KEYS.iter().any(|k| p.has(k));
    let inks = match p.array("inks")? {
        Some(list) => ink_list(list)?,
        // The dialog of an existing duotone starts with its inks.
        None if !given && !inks_of(session).is_empty() => inks_of(session).to_vec(),
        None => {
            let count = choice(p, "type", INK_COUNTS, 1).map(|n| INK_COUNTS.iter().position(|k| *k == n).unwrap_or(0) + 1)?;
            let mut inks = Vec::new();
            for (i, (name, color)) in INKS.iter().enumerate().take(count) {
                let c = p.color(&format!("ink{}", i + 1), Rgba8::new(color[0], color[1], color[2], 255))?;
                let mid = p.f32(&format!("ink{}Midtone", i + 1), 50.0, 0.0..=100.0)? / 100.0;
                let curve = if mid == 0.5 { Vec::new() } else { vec![(0.0, 0.0), (0.5, mid), (1.0, 1.0)] };
                let name = if [c.r, c.g, c.b] == *color { name.to_string() } else { format!("Ink {}", i + 1) };
                inks.push(Ink { name, color: [c.r, c.g, c.b], curve });
            }
            inks
        }
    };
    let layers = sources(session, flatten)?;
    let was_duotone = !inks_of(session).is_empty();
    let target = Target { inks: inks.clone(), ..Target::new(Mode::Duotone, Space::Gray, depth) };
    let count = convert(session, "Convert Mode: Duotone", target, layers, flatten, |s| {
        if let Some(n) = s.native(Space::Gray).filter(|_| was_duotone || Transfer::of(depth) == Transfer::Encoded) {
            return Ok(Pixels::Native(n.clone()));
        }
        // The gray channel of a duotone is always encoded.
        let b = to_gray(&s.encoded(), Transfer::Encoded, "luminance");
        let mut gray = Planes::new(b.w as usize, b.h as usize, 2);
        gray.data.par_chunks_mut(2 << 12).zip(b.rgba.par_chunks(4 << 12)).for_each(|(o, c)| {
            o.chunks_exact_mut(2).zip(c.chunks_exact(4)).for_each(|(o, p)| o.copy_from_slice(&[p[0], p[3]]));
        });
        Ok(Pixels::Native(NativeBuffer::from_planes(&gray, Space::Gray, depth)))
    })?;
    let list: Vec<Value> = inks
        .iter()
        .map(|i| json!({"name": i.name, "color": i.color, "curve": i.curve.iter().map(|c| [c.0 * 100.0, c.1 * 100.0]).collect::<Vec<_>>()}))
        .collect();
    Ok(json!({"mode": "Duotone", "inks": list, "layers": count, "flattened": flatten}))
}

const INK_KEYS: [&str; 9] = ["type", "ink1", "ink2", "ink3", "ink4", "ink1Midtone", "ink2Midtone", "ink3Midtone", "ink4Midtone"];

// ---------------------------------------------------------------------------------------
// Bit depth

fn tone_of(p: Params) -> Result<Tone, String> {
    let method = choice(p, "method", TONES, 0)?;
    let stops = p.f32("exposure", 0.0, -20.0..=20.0)?;
    let gamma = p.f32("gamma", 1.0, 0.1..=9.99)?;
    let percent = |key: &str, max: f32| Ok::<f32, String>(p.f32(key, 0.0, -100.0..=max)? / 100.0);
    let local = Local {
        radius: p.f32("radius", 64.0, 1.0..=500.0)?,
        strength: p.f32("strength", 0.5, 0.1..=4.0)?,
        detail: percent("detail", 300.0)?,
        shadow: percent("shadow", 100.0)?,
        highlight: percent("highlight", 100.0)?,
        saturation: percent("saturation", 100.0)?,
        stops,
        gamma,
    };
    Ok(match method {
        "highlight" => Tone::Highlight,
        "equalize" => Tone::Equalize,
        "local" => Tone::Local(local),
        _ => Tone::Exposure { stops, gamma },
    })
}

/// Adds noise of less than half an 8-bit step, so smooth areas do not show bands after the
/// rounding. A value that is exactly on an 8-bit level stays on this level.
fn add_dither(data: &mut [f32], n: usize) {
    data.par_chunks_mut(n << 12).enumerate().for_each(|(part, c)| {
        for (i, p) in c.chunks_exact_mut(n).enumerate() {
            for (ch, v) in p[..n - 1].iter_mut().enumerate() {
                let noise = hash2(((part << 12) + i) as u32, ch as u32, 11) as f32 / u32::MAX as f32 - 0.5;
                *v += noise * 0.998 / 255.0;
            }
        }
    });
}

fn depth_name(depth: BitDepth) -> &'static str {
    match depth {
        BitDepth::U8 => "8",
        BitDepth::U16 => "16",
        BitDepth::F16 => "16F",
        BitDepth::F32 => "32F",
    }
}

fn set_depth(session: &mut StudioSession, p: Params, depth: BitDepth) -> Result<Value, String> {
    let before = depth_of(session);
    let flatten = p.bool("flatten", false)?;
    let tone = tone_of(p)?;
    let dither = p.bool("dither", false)? && depth == BitDepth::U8;
    let mode = mode_of(session);
    if depth != BitDepth::U8 && matches!(mode, Mode::Indexed | Mode::Bitmap) {
        return Err(format!("A document in {mode:?} mode always has 8 bits per channel. Convert it to RGB or grayscale first."));
    }
    if before == depth && !flatten {
        return Ok(json!({"depth": depth_name(depth), "changed": false, "layers": session.doc.layers.iter().filter(|l| l.has_pixels).count()}));
    }
    let (from, to) = (Transfer::of(before), Transfer::of(depth));
    let duotone = mode == Mode::Duotone;
    // The gray channel of a duotone has no values above white.
    let toned = from == Transfer::Linear && to == Transfer::Encoded && !tone.is_neutral() && !duotone;
    let layers = sources(session, flatten)?;
    let target = Target::same_mode(session, depth);
    let count = convert(session, &format!("Bit Depth: {} bit", depth_name(depth)), target, layers, flatten, |s| {
        if !toned && let Some(n) = &s.version.native {
            if !dither {
                return Ok(Pixels::Native(native_at_depth(n, depth, duotone)));
            }
            let fine = native_at_depth(n, BitDepth::F32, true);
            let mut planes = fine.to_planes();
            if n.space == Space::Gray && !duotone && from == Transfer::Linear {
                planes.for_rows(|_, row| row.chunks_exact_mut(2).for_each(|v| v[0] = encode(v[0])));
            }
            add_dither(&mut planes.data, planes.n);
            return Ok(Pixels::Native(NativeBuffer::from_planes(&planes, n.space, depth)));
        }
        let mut b = s.rgba();
        if toned {
            b = tone::apply(&b, tone);
        }
        b = retransfer(&b, from, to);
        if dither {
            let rgba: &mut Vec<f32> = Arc::make_mut(&mut b.rgba);
            add_dither(rgba, 4);
        }
        Ok(Pixels::Rgba(b))
    })?;
    Ok(json!({"depth": depth_name(depth), "changed": true, "layers": count, "flattened": flatten}))
}

/// HDR toning without a change of the depth.
fn hdr_toning(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let flatten = p.bool("flatten", false)?;
    let tone = tone_of(p)?;
    if matches!(mode_of(session), Mode::Indexed | Mode::Bitmap | Mode::Duotone) {
        return Err("HDR toning needs continuous tones of a color or gray image. Convert the document to RGB or grayscale first.".into());
    }
    let depth = depth_of(session);
    let t = Transfer::of(depth);
    let layers = sources(session, flatten)?;
    let target = Target::same_mode(session, depth);
    let count = convert(session, "HDR Toning", target, layers, flatten, |s| {
        let linear = retransfer(&s.rgba(), t, Transfer::Linear);
        Ok(Pixels::Rgba(retransfer(&tone::apply(&linear, tone), Transfer::Linear, t)))
    })?;
    Ok(json!({"method": choice(p, "method", TONES, 0)?, "depth": depth_name(depth), "layers": count, "flattened": flatten}))
}

/// The name of the mode for messages and for the status line, for example `CMYK/16`.
pub fn badge(session: &StudioSession) -> String {
    let name = match mode_of(session) {
        Mode::Rgb => "RGB",
        Mode::Gray => "Gray",
        Mode::Duotone => ["Monotone", "Duotone", "Tritone", "Quadtone"][inks_of(session).len().clamp(1, 4) - 1],
        Mode::Indexed => "Indexed",
        Mode::Bitmap => "Bitmap",
        Mode::Cmyk => "CMYK",
        Mode::Lab => "Lab",
        Mode::Multichannel => "Multichannel",
    };
    format!("{name}/{}", if mode_of(session) == Mode::Bitmap { "1" } else { depth_name(depth_of(session)) })
}

/// The names of the native channels, without alpha.
pub fn channel_names(session: &StudioSession) -> Vec<String> {
    let inks = inks_of(session);
    if !inks.is_empty() {
        return vec![inks.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(" + ")];
    }
    let names: &[&str] = match (mode_of(session), space_of(session)) {
        (Mode::Multichannel, Space::Gray) => &["Black"],
        (_, Space::Rgb) => &["Red", "Green", "Blue"],
        (_, Space::Gray) => &["Gray"],
        (_, Space::Cmyk) => &["Cyan", "Magenta", "Yellow", "Black"],
        (_, Space::Cmy) => &["Cyan", "Magenta", "Yellow"],
        (_, Space::Lab) => &["Lightness", "a", "b"],
        (_, Space::Indexed) => &["Index"],
        (_, Space::Bitmap) => &["Bitmap"],
    };
    names.iter().map(|n| n.to_string()).collect()
}
