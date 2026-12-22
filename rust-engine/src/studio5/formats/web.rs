//! Save for Web: small files for web pages, previews with file sizes, and slices with HTML.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::gif;
use super::png::{self, Color, Effort};
use super::quantize::{Alpha, Dither, quantize};
use super::scale::{self, Kernel};
use super::xml::escape_html;
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};
use crate::studio_pro3::WebSlice;
use crate::studio5::params::{ParamSpec, Params, Unit};

const FORMATS: &[&str] = &["png-24", "png-8", "jpeg", "gif", "webp"];
const DITHERS: &[&str] = &["diffusion", "pattern", "none"];
const KERNELS: &[&str] = &["lanczos", "bicubic", "bilinear", "nearest"];

macro_rules! command {
    ($id:literal, $label:literal, $menu:literal, $description:literal) => {
        CommandSpec { id: $id, label: $label, menu: $menu, shortcut: None, description: $description }
    };
}

pub const COMMANDS: &[CommandSpec] = &[
    command!("file.export.saveForWeb", "Save for Web…", "File", "Write a PNG-24, PNG-8, JPEG, GIF or WebP file with web settings"),
    command!("file.export.webPreview", "Web Preview…", "File", "Encode one of four variants and keep its pixels and size for a comparison"),
    command!("slices.list", "List Slices", "View", "List the user, layer and auto slices of the document"),
    command!("slices.add", "Add Slice…", "View", "Add a user slice with a link, a target and an alternative text"),
    command!("slices.set", "Slice Options…", "View", "Change the area or the options of a slice"),
    command!("slices.fromLayer", "New Slice from Layer", "Layer", "Add a slice that follows the active layer"),
    command!("slices.divide", "Divide into Slices…", "View", "Replace the slices with a grid"),
    command!("slices.delete", "Delete Slices", "View", "Delete one slice or all slices"),
];

const PATH: ParamSpec = ParamSpec::file("path", "File", &["png", "jpg", "gif", "webp"], true);

/// The output settings that all export commands share.
macro_rules! settings {
    ($($first:expr),* $(,)?) => {
        const {
            &[
                $($first,)*
                ParamSpec::choice("format", "Format", FORMATS, 0),
                ParamSpec::int("quality", "JPEG quality", Unit::Percent, 1, 100, 80),
                ParamSpec::int("colors", "Colors", Unit::None, 2, 256, 256),
                ParamSpec::choice("dither", "Dither", DITHERS, 0),
                ParamSpec::float("ditherAmount", "Dither amount", Unit::Percent, 0.0, 100.0, 100.0),
                ParamSpec::bool("transparency", "Transparency", true),
                ParamSpec::color("matte", "Matte", [255, 255, 255]),
                ParamSpec::int("targetBytes", "Target size in bytes (0 = off)", Unit::None, 0, 2_000_000_000, 0),
                ParamSpec::float("scale", "Scale", Unit::Percent, 1.0, 1600.0, 100.0),
                ParamSpec::choice("resample", "Resample", KERNELS, 0),
            ]
        }
    };
}

pub fn params(id: &str) -> &'static [ParamSpec] {
    const INDEX: ParamSpec = ParamSpec::int("index", "Slice", Unit::None, 0, 1_000, 0);
    const X: ParamSpec = ParamSpec::int("x", "X", Unit::Pixels, 0, 65_535, 0);
    const Y: ParamSpec = ParamSpec::int("y", "Y", Unit::Pixels, 0, 65_535, 0);
    const NAME: ParamSpec = ParamSpec::text("name", "Name", "");
    const URL: ParamSpec = ParamSpec::text("url", "Link", "");
    const TARGET: ParamSpec = ParamSpec::text("target", "Link target", "");
    const ALT: ParamSpec = ParamSpec::text("alt", "Alternative text", "");
    match id {
        "file.export.saveForWeb" => settings!(PATH),
        "file.export.webPreview" => settings!(ParamSpec::int("variant", "Variant", Unit::None, 0, 3, 0)),
        "file.export.webSlices" => settings!(
            ParamSpec::file("dir", "Folder", &[], true),
            ParamSpec::bool("html", "HTML page", true),
            ParamSpec::bool("autoSlices", "Include auto slices", true)
        ),
        "slices.add" => {
            const {
                &[
                    X,
                    Y,
                    ParamSpec::int("w", "Width", Unit::Pixels, 1, 65_535, 100),
                    ParamSpec::int("h", "Height", Unit::Pixels, 1, 65_535, 100),
                    NAME,
                    URL,
                    TARGET,
                    ALT,
                ]
            }
        }
        "slices.set" => {
            const {
                &[
                    INDEX,
                    X,
                    Y,
                    ParamSpec::int("w", "Width", Unit::Pixels, 1, 65_535, 100),
                    ParamSpec::int("h", "Height", Unit::Pixels, 1, 65_535, 100),
                    NAME,
                    URL,
                    TARGET,
                    ALT,
                ]
            }
        }
        "slices.fromLayer" => const { &[NAME, URL, TARGET, ALT] },
        "slices.divide" => {
            const { &[ParamSpec::int("columns", "Columns", Unit::None, 1, 30, 2), ParamSpec::int("rows", "Rows", Unit::None, 1, 30, 2)] }
        }
        "slices.delete" => const { &[ParamSpec::int("index", "Slice (-1 = all)", Unit::None, -1, 1_000, -1)] },
        _ => &[],
    }
}

/// An area of the document that becomes one file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Slice {
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    /// The layer that the slice follows. `None` for a slice with a fixed area.
    pub layer: Option<u32>,
    pub url: String,
    pub target: String,
    pub alt: String,
}

/// One encoded variant for the comparison in the dialog.
#[derive(Clone, Debug)]
pub struct Preview {
    pub format: &'static str,
    pub quality: u8,
    pub colors: usize,
    pub bytes: Arc<Vec<u8>>,
    /// The pixels as a browser shows them.
    pub pixels: Arc<Surface>,
}

const MAX_SLICES: usize = 1000;

#[derive(Clone, Copy, Debug)]
struct Settings {
    format: &'static str,
    quality: u8,
    colors: usize,
    dither: Dither,
    amount: f32,
    transparency: bool,
    matte: Rgba8,
    target: usize,
    scale: f32,
    kernel: Kernel,
}

fn choose(p: &Params, key: &str, options: &'static [&'static str]) -> Result<&'static str, String> {
    let v = p.str_or(key, options[0])?;
    options.iter().find(|o| **o == v).copied().ok_or_else(|| format!("`{key}` must be one of: {}", options.join(", ")))
}

impl Settings {
    fn read(p: &Params, format: Option<&'static str>) -> Result<Self, String> {
        let format = match format {
            Some(f) if !p.has("format") => f,
            _ => choose(p, "format", FORMATS)?,
        };
        Ok(Self {
            format,
            quality: p.u32("quality", 80, 1..=100)? as u8,
            colors: p.u32("colors", 256, 2..=256)? as usize,
            dither: match choose(p, "dither", DITHERS)? {
                "pattern" => Dither::Pattern,
                "none" => Dither::None,
                _ => Dither::Diffusion,
            },
            amount: p.f32("ditherAmount", 100.0, 0.0..=100.0)? / 100.0,
            transparency: p.bool("transparency", true)?,
            matte: p.color("matte", Rgba8::white())?,
            target: p.i32("targetBytes", 0, 0..=2_000_000_000)? as usize,
            scale: p.f32("scale", 100.0, 1.0..=1600.0)? / 100.0,
            kernel: Kernel::from_name(choose(p, "resample", KERNELS)?).ok_or("The parameter `resample` is not valid")?,
        })
    }

    fn extension(&self) -> &'static str {
        match self.format {
            "jpeg" => "jpg",
            "gif" => "gif",
            "webp" => "webp",
            _ => "png",
        }
    }
}

struct Encoded {
    bytes: Vec<u8>,
    pixels: Surface,
    quality: u8,
    colors: usize,
}

/// Puts the pixels on the matte color. The result is opaque.
fn on_matte(s: &Surface, matte: Rgba8) -> Surface {
    let mut out = s.clone();
    for c in out.data.chunks_exact_mut(4) {
        let a = c[3] as u32;
        for (v, m) in c.iter_mut().zip([matte.r, matte.g, matte.b]) {
            *v = ((*v as u32 * a + m as u32 * (255 - a) + 127) / 255) as u8;
        }
        c[3] = 255;
    }
    out
}

/// Pixels that are partly transparent get the matte color, and the other pixels stay.
fn hard_edges(s: &Surface, matte: Rgba8) -> Surface {
    let mut out = on_matte(s, matte);
    for (o, c) in out.data.chunks_exact_mut(4).zip(s.data.chunks_exact(4)) {
        if c[3] < 128 {
            o.copy_from_slice(&[0; 4]);
        }
    }
    out
}

fn encode_once(s: &Surface, o: &Settings, quality: u8, colors: usize) -> Result<Encoded, String> {
    match o.format {
        "jpeg" => {
            let flat = on_matte(s, o.matte);
            let rgb: Vec<u8> = flat.data.chunks_exact(4).flat_map(|c| [c[0], c[1], c[2]]).collect();
            let mut bytes = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
                .encode(&rgb, s.w, s.h, image::ExtendedColorType::Rgb8)
                .map_err(|e| format!("The JPEG encoder failed: {e}"))?;
            let back = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).map_err(|e| format!("The JPEG preview failed: {e}"))?;
            let pixels = Surface { data: back.to_rgba8().into_raw(), ..flat };
            Ok(Encoded { bytes, pixels, quality, colors: 0 })
        }
        "webp" => {
            let pixels = if o.transparency { s.clone() } else { on_matte(s, o.matte) };
            let mut bytes = Vec::new();
            image::codecs::webp::WebPEncoder::new_lossless(&mut bytes)
                .encode(&pixels.data, s.w, s.h, image::ExtendedColorType::Rgba8)
                .map_err(|e| format!("The WebP encoder failed: {e}"))?;
            Ok(Encoded { bytes, pixels, quality: 100, colors: 0 })
        }
        "png-8" | "gif" => {
            let is_gif = o.format == "gif";
            let (src, alpha) = match (o.transparency, is_gif) {
                (false, _) => (on_matte(s, o.matte), Alpha::OneBit),
                (true, true) => (hard_edges(s, o.matte), Alpha::OneBit),
                (true, false) => (s.clone(), Alpha::Full),
            };
            let q = quantize(&src, colors, alpha, o.dither, o.amount);
            let mut pixels = src;
            for (c, i) in pixels.data.chunks_exact_mut(4).zip(&q.index) {
                c.copy_from_slice(&q.palette[*i as usize]);
            }
            let rgb: Vec<[u8; 3]> = q.palette.iter().map(|c| [c[0], c[1], c[2]]).collect();
            let bytes = if is_gif {
                gif::encode(s.w, s.h, &rgb, q.palette.iter().position(|c| c[3] == 0).map(|i| i as u8), &q.index)?
            } else {
                png8(s.w, s.h, &q.palette, &rgb, &q.index)?
            };
            Ok(Encoded { bytes, pixels, quality: 100, colors: q.palette.len() })
        }
        _ => {
            let pixels = if o.transparency { s.clone() } else { on_matte(s, o.matte) };
            Ok(Encoded { bytes: png::encode_surface(&pixels, Effort::Best, Vec::new())?, pixels, quality: 100, colors: 0 })
        }
    }
}

fn png8(w: u32, h: u32, palette: &[[u8; 4]], rgb: &[[u8; 3]], index: &[u8]) -> Result<Vec<u8>, String> {
    let depth: u8 = match palette.len() {
        0..=2 => 1,
        3..=4 => 2,
        5..=16 => 4,
        _ => 8,
    };
    let per = 8 / depth as usize;
    let rows: Vec<u8> = index
        .chunks_exact(w as usize)
        .flat_map(|row| {
            row.chunks(per).map(|c| c.iter().enumerate().fold(0u8, |b, (i, v)| b | v << (8 - depth as usize * (i + 1)))).collect::<Vec<u8>>()
        })
        .collect();
    let used = palette.iter().rposition(|c| c[3] < 255).map_or(0, |i| i + 1);
    let transparency: Vec<u8> = palette[..used].iter().map(|c| c[3]).collect();
    let mut img = png::Image::new(w, h, Color::Indexed, depth, &rows);
    img.palette = rgb;
    img.transparency = &transparency;
    img.encode(Effort::Best)
}

/// Encodes with the settings. With a target size, the function finds the best quality (JPEG)
/// or the largest number of colors (PNG-8, GIF) that stays below it.
fn encode(s: &Surface, o: &Settings) -> Result<Encoded, String> {
    if s.w == 0 || s.h == 0 {
        return Err("The area has no pixels".into());
    }
    if o.target == 0 {
        return encode_once(s, o, o.quality, o.colors);
    }
    let (min, max) = match o.format {
        "jpeg" => (1usize, 100usize),
        "png-8" | "gif" => (2, 256),
        f => return Err(format!("The format {f} has no quality option, so it cannot use a target size")),
    };
    let run = |v: usize| if o.format == "jpeg" { encode_once(s, o, v as u8, 0) } else { encode_once(s, o, 100, v) };
    let mut best = run(min)?;
    if best.bytes.len() > o.target {
        return Err(format!("The smallest possible file has {} bytes, which is more than the target of {} bytes", best.bytes.len(), o.target));
    }
    let (mut low, mut high) = (min, max + 1);
    while high - low > 1 {
        let mid = (low + high) / 2;
        let e = run(mid)?;
        if e.bytes.len() <= o.target {
            low = mid;
            best = e;
        } else {
            high = mid;
        }
    }
    Ok(best)
}

fn scaled(s: Surface, o: &Settings) -> Result<Surface, String> {
    let size = |v: u32| ((v as f32 * o.scale).round() as u32).max(1);
    let (w, h) = (size(s.w), size(s.h));
    if (w, h) == (s.w, s.h) {
        return Ok(s);
    }
    if w > 65_535 || h > 65_535 || w as u64 * h as u64 > 400_000_000 {
        return Err("The scaled picture is too large".into());
    }
    Ok(scale::resize(&s, w, h, o.kernel))
}

// ---- Slices ------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SliceKind {
    User,
    Layer,
    Auto,
}

/// The slices of the document. Before the first slice command, the list of the session is
/// the source.
pub fn current(session: &StudioSession) -> Vec<Slice> {
    match &session.v5.formats.slices {
        Some(s) => s.to_vec(),
        None => session.web_slices.iter().map(|s| Slice { name: s.name.clone(), x: s.x, y: s.y, w: s.w, h: s.h, ..Slice::default() }).collect(),
    }
}

fn store(session: &mut StudioSession, slices: Vec<Slice>) {
    session.web_slices = slices
        .iter()
        .filter_map(|s| {
            let (x, y, w, h) = area(session, s)?;
            Some(WebSlice { name: s.name.clone(), x, y, w, h })
        })
        .collect();
    session.v5.formats.slices = Some(Arc::new(slices));
    session.dirty = true;
}

/// The part of the canvas that a slice covers. `None` if nothing is on the canvas.
fn area(session: &StudioSession, s: &Slice) -> Option<(u32, u32, u32, u32)> {
    let (cw, ch) = (session.doc.w as i64, session.doc.h as i64);
    let (x0, y0, x1, y1) = match s.layer {
        Some(id) => {
            let l = session.doc.layers.iter().find(|l| l.id == id)?;
            let (x0, y0, x1, y1) = bounds(&l.pixels)?;
            let (ox, oy) = (l.offset_x as i64, l.offset_y as i64);
            (x0 as i64 + ox, y0 as i64 + oy, x1 as i64 + ox, y1 as i64 + oy)
        }
        None => (s.x as i64, s.y as i64, s.x as i64 + s.w as i64, s.y as i64 + s.h as i64),
    };
    let (x0, y0, x1, y1) = (x0.max(0), y0.max(0), x1.min(cw), y1.min(ch));
    (x1 > x0 && y1 > y0).then(|| (x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
}

/// The smallest rectangle with all visible pixels, as left, top, right and bottom.
pub fn bounds(s: &Surface) -> Option<(u32, u32, u32, u32)> {
    let row = s.w as usize * 4;
    if row == 0 {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (y, line) in s.data.chunks_exact(row).enumerate() {
        let Some(first) = line.chunks_exact(4).position(|c| c[3] > 0) else { continue };
        let last = line.chunks_exact(4).rposition(|c| c[3] > 0).unwrap_or(first);
        (x0, x1) = (x0.min(first as u32), x1.max(last as u32 + 1));
        (y0, y1) = (y0.min(y as u32), y as u32 + 1);
    }
    (x1 > 0).then_some((x0, y0, x1, y1))
}

/// Divides the part of the canvas without slices into rectangles.
fn auto_slices(w: u32, h: u32, used: &[(u32, u32, u32, u32)]) -> Vec<(u32, u32, u32, u32)> {
    let cuts = |max: u32, f: &dyn Fn(&(u32, u32, u32, u32)) -> [u32; 2]| {
        let mut c: Vec<u32> = used.iter().flat_map(f).chain([0, max]).filter(|v| *v <= max).collect();
        c.sort_unstable();
        c.dedup();
        c
    };
    let xs = cuts(w, &|r| [r.0, r.0 + r.2]);
    let ys = cuts(h, &|r| [r.1, r.1 + r.3]);
    let (nx, ny) = (xs.len().saturating_sub(1), ys.len().saturating_sub(1));
    let mut taken = vec![false; nx * ny];
    let find = |list: &[u32], v: u32| list.partition_point(|c| *c < v);
    for r in used {
        for y in find(&ys, r.1)..find(&ys, r.1 + r.3) {
            taken[y * nx + find(&xs, r.0)..y * nx + find(&xs, r.0 + r.2)].fill(true);
        }
    }
    let mut out = Vec::new();
    for y in 0..ny {
        for x in 0..nx {
            if taken[y * nx + x] {
                continue;
            }
            let right = (x..nx).find(|i| taken[y * nx + i]).unwrap_or(nx);
            let low = (y + 1..ny).find(|j| taken[j * nx + x..j * nx + right].contains(&true)).unwrap_or(ny);
            (y..low).for_each(|j| taken[j * nx + x..j * nx + right].fill(true));
            out.push((xs[x], ys[y], xs[right] - xs[x], ys[low] - ys[y]));
        }
    }
    out
}

fn all_slices(session: &StudioSession, auto: bool) -> Vec<(SliceKind, Slice, (u32, u32, u32, u32))> {
    let mut out: Vec<_> = current(session)
        .into_iter()
        .filter_map(|s| area(session, &s).map(|a| (if s.layer.is_some() { SliceKind::Layer } else { SliceKind::User }, s, a)))
        .collect();
    if auto {
        let used: Vec<_> = out.iter().map(|s| s.2).collect();
        for (i, a) in auto_slices(session.doc.w, session.doc.h, &used).into_iter().enumerate() {
            out.push((SliceKind::Auto, Slice { name: format!("auto_{:02}", i + 1), x: a.0, y: a.1, w: a.2, h: a.3, ..Slice::default() }, a));
        }
    }
    out
}

/// A file name that is safe on all systems. Different slices get different names.
pub fn file_name(name: &str, used: &mut HashSet<String>) -> String {
    let mut base: String = name.trim().chars().take(80).map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let upper = base.to_ascii_uppercase();
    // Windows keeps these names for devices.
    let device =
        matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") || (upper.len() == 4 && (upper.starts_with("COM") || upper.starts_with("LPT")));
    if base.is_empty() || device {
        base = format!("slice_{base}");
    }
    let mut out = base.clone();
    let mut n = 2;
    while !used.insert(out.to_lowercase()) {
        out = format!("{base}_{n}");
        n += 1;
    }
    out
}

/// Encodes a picture with the default web settings. Returns the bytes and the extension.
pub fn encode_file(s: &Surface, format: &'static str, quality: u8) -> Result<(Vec<u8>, &'static str), String> {
    let mut o = Settings::read(&Params(&Value::Null), None)?;
    (o.format, o.quality) = (format, quality);
    Ok((encode(s, &o)?.bytes, o.extension()))
}

pub fn crop(s: &Surface, (x, y, w, h): (u32, u32, u32, u32)) -> Surface {
    let mut data = Vec::with_capacity(w as usize * h as usize * 4);
    for row in y..y + h {
        let at = (row as usize * s.w as usize + x as usize) * 4;
        data.extend_from_slice(&s.data[at..at + w as usize * 4]);
    }
    Surface { w, h, fmt: s.fmt, data }
}

struct PagePart {
    file: String,
    slice: Slice,
    area: (u32, u32, u32, u32),
}

/// A page that puts the slices at their positions.
fn html_page(title: &str, w: u32, h: u32, parts: &[PagePart]) -> String {
    let mut css = String::new();
    let mut body = String::new();
    for (i, p) in parts.iter().enumerate() {
        let (x, y, pw, ph) = p.area;
        let _ = writeln!(css, "    .s{} {{ left: {x}px; top: {y}px; width: {pw}px; height: {ph}px; }}", i + 1);
        let img = format!("<img src=\"images/{}\" width=\"{pw}\" height=\"{ph}\" alt=\"{}\">", escape_html(&p.file), escape_html(&p.slice.alt));
        let inner = if p.slice.url.is_empty() {
            img
        } else {
            let target = match p.slice.target.as_str() {
                "" => String::new(),
                // A page in a new window must not control this page.
                "_blank" => " target=\"_blank\" rel=\"noopener\"".to_string(),
                t => format!(" target=\"{}\"", escape_html(t)),
            };
            format!("<a href=\"{}\"{target}>{img}</a>", escape_html(&p.slice.url))
        };
        let _ = writeln!(body, "    <div class=\"s{}\">{inner}</div>", i + 1);
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\">\n  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n  <title>{}</title>\n  <style>\n    body {{ margin: 0; }}\n    .page {{ position: relative; width: {w}px; height: {h}px; margin: 0 auto; }}\n    .page > div {{ position: absolute; }}\n    .page img {{ display: block; border: 0; }}\n{css}  </style>\n</head>\n<body>\n  <div class=\"page\">\n{body}  </div>\n</body>\n</html>\n",
        escape_html(title)
    )
}

fn export_slices(session: &StudioSession, p: &Params, dir: &str) -> Result<Value, String> {
    let o = Settings::read(p, None)?;
    if o.scale != 1.0 {
        return Err("Slices keep the document size. Set `scale` to 100.".into());
    }
    let (html, auto) = (p.bool("html", true)?, p.bool("autoSlices", p.bool("html", true)?)?);
    let slices = all_slices(session, auto);
    if slices.is_empty() {
        return Err("The document has no slices".into());
    }
    let flat = session.composite_output();
    let mut used = HashSet::new();
    let mut encoded = Vec::new();
    for (kind, slice, area) in slices {
        let e = encode(&crop(&flat, area), &o)?;
        encoded.push((kind, PagePart { file: format!("{}.{}", file_name(&slice.name, &mut used), o.extension()), slice, area }, e.bytes));
    }
    // Write only after all parts are ready, so that an error leaves no half of a page.
    let root = session.io.create_dir_all(dir)?;
    let folder = if html { session.io.create_dir_all(root.join("images"))? } else { root.clone() };
    let mut files = Vec::new();
    let mut total = 0;
    let mut parts = Vec::new();
    let mut list = Vec::new();
    for (kind, part, bytes) in encoded {
        let path = session.io.write(folder.join(&part.file), &bytes)?;
        total += bytes.len();
        files.push(path.display().to_string());
        list.push(json!({"name": part.slice.name, "kind": format!("{kind:?}").to_lowercase(), "file": part.file, "bytes": bytes.len()}));
        parts.push(part);
    }
    let mut page = Value::Null;
    if html {
        let text = html_page(&session.title, session.doc.w, session.doc.h, &parts);
        page = json!(session.io.write(root.join("index.html"), text.as_bytes())?.display().to_string());
        total += text.len();
    }
    Ok(json!({"ok": true, "count": files.len(), "files": files, "slices": list, "html": page, "bytes": total}))
}

pub fn dispatch(session: &mut StudioSession, id: &str, params: &Value) -> Option<Result<Value, String>> {
    let p = Params(params);
    Some(match id {
        "file.export.saveForWeb" => save_for_web(session, &p, params),
        "file.export.webPreview" => preview(session, &p),
        "file.export.webSlices" => match p.str("dir") {
            Ok(Some(dir)) if !dir.is_empty() => export_slices(session, &p, dir),
            Ok(_) => Ok(json!({"ui_action": "webSlices"})),
            Err(e) => Err(e),
        },
        "slices.list" => {
            let list: Vec<Value> = all_slices(session, true)
                .into_iter()
                .enumerate()
                .map(|(i, (kind, s, a))| {
                    json!({"index": i, "kind": format!("{kind:?}").to_lowercase(), "name": s.name, "x": a.0, "y": a.1, "w": a.2, "h": a.3,
                        "layer": s.layer, "url": s.url, "target": s.target, "alt": s.alt})
                })
                .collect();
            Ok(json!({"ok": true, "count": list.len(), "slices": list}))
        }
        "slices.add" | "slices.fromLayer" | "slices.set" | "slices.divide" | "slices.delete" => edit_slices(session, id, &p),
        _ => return None,
    })
}

fn edit_slices(session: &mut StudioSession, id: &str, p: &Params) -> Result<Value, String> {
    let mut list = current(session);
    let mut index = 0;
    let text = |key: &str, old: String| -> Result<String, String> { Ok(p.str(key)?.map_or(old, |s| s.chars().take(4000).collect())) };
    match id {
        "slices.add" => {
            if session.v5.formats.slices.is_none() {
                // The list of a new document has only examples.
                list.clear();
            }
            let s = Slice {
                x: p.u32("x", 0, 0..=65_535)?,
                y: p.u32("y", 0, 0..=65_535)?,
                w: p.u32("w", 100, 1..=65_535)?,
                h: p.u32("h", 100, 1..=65_535)?,
                name: text("name", String::new())?,
                url: text("url", String::new())?,
                target: text("target", String::new())?,
                alt: text("alt", String::new())?,
                layer: None,
            };
            if area(session, &s).is_none() {
                return Err("The slice is outside the canvas".into());
            }
            index = list.len();
            list.push(s);
        }
        "slices.fromLayer" => {
            if session.v5.formats.slices.is_none() {
                list.clear();
            }
            let l = session.doc.layers.get(session.active_layer_idx()).ok_or("The document has no layer")?;
            let name = String::from_utf8_lossy(&l.name).into_owned();
            let s = Slice {
                layer: Some(l.id),
                name: text("name", name.clone())?,
                url: text("url", String::new())?,
                target: text("target", String::new())?,
                alt: text("alt", name)?,
                ..Slice::default()
            };
            if area(session, &s).is_none() {
                return Err("The active layer has no visible pixels on the canvas".into());
            }
            index = list.len();
            list.push(s);
        }
        "slices.set" => {
            index = p.u32("index", 0, 0..=1_000)? as usize;
            let s = list.get_mut(index).ok_or_else(|| format!("There is no user slice with the index {index}"))?;
            if s.layer.is_none() {
                s.x = p.u32("x", s.x, 0..=65_535)?;
                s.y = p.u32("y", s.y, 0..=65_535)?;
                s.w = p.u32("w", s.w, 1..=65_535)?;
                s.h = p.u32("h", s.h, 1..=65_535)?;
            } else if ["x", "y", "w", "h"].iter().any(|k| p.has(k)) {
                return Err("The slice follows a layer. Its area cannot change.".into());
            }
            s.name = text("name", std::mem::take(&mut s.name))?;
            s.url = text("url", std::mem::take(&mut s.url))?;
            s.target = text("target", std::mem::take(&mut s.target))?;
            s.alt = text("alt", std::mem::take(&mut s.alt))?;
            let s = s.clone();
            if area(session, &s).is_none() {
                return Err("The slice is outside the canvas".into());
            }
        }
        "slices.divide" => {
            let (cols, rows) = (p.u32("columns", 2, 1..=30)?, p.u32("rows", 2, 1..=30)?);
            let (w, h) = (session.doc.w, session.doc.h);
            if cols > w || rows > h {
                return Err("The document is smaller than the grid".into());
            }
            let at = |i: u32, n: u32, size: u32| (size as u64 * i as u64 / n as u64) as u32;
            list = (0..rows)
                .flat_map(|r| (0..cols).map(move |c| (r, c)))
                .map(|(r, c)| {
                    let (x, y) = (at(c, cols, w), at(r, rows, h));
                    Slice {
                        name: format!("slice_{}_{}", r + 1, c + 1),
                        x,
                        y,
                        w: at(c + 1, cols, w) - x,
                        h: at(r + 1, rows, h) - y,
                        ..Slice::default()
                    }
                })
                .collect();
        }
        _ => match p.i32("index", -1, -1..=1_000)? {
            -1 => list.clear(),
            i => {
                if i as usize >= list.len() {
                    return Err(format!("There is no user slice with the index {i}"));
                }
                list.remove(i as usize);
            }
        },
    }
    if list.len() > MAX_SLICES {
        return Err(format!("A document holds at most {MAX_SLICES} slices"));
    }
    let count = list.len();
    store(session, list);
    Ok(json!({"ok": true, "count": count, "index": index}))
}

fn save_for_web(session: &StudioSession, p: &Params, params: &Value) -> Result<Value, String> {
    let by_name = match p.str("path")?.and_then(|s| Path::new(s).extension()).map(|e| e.to_string_lossy().to_ascii_lowercase()).as_deref() {
        Some("jpg" | "jpeg") => Some("jpeg"),
        Some("gif") => Some("gif"),
        Some("webp") => Some("webp"),
        _ => None,
    };
    let o = Settings::read(p, by_name)?;
    let path = session.output_path(params, &format!("web.{}", o.extension()));
    session.io.resolve_write(&path)?;
    let e = encode(&scaled(session.composite_output(), &o)?, &o)?;
    let written = session.io.write(&path, &e.bytes)?;
    Ok(json!({"ok": true, "path": written.display().to_string(), "bytes": e.bytes.len(), "format": o.format,
        "w": e.pixels.w, "h": e.pixels.h, "quality": e.quality, "colors": e.colors}))
}

fn preview(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let variant = p.u32("variant", 0, 0..=3)? as usize;
    let o = Settings::read(p, None)?;
    let e = encode(&scaled(session.composite_output(), &o)?, &o)?;
    let out = json!({"ok": true, "variant": variant, "format": o.format, "bytes": e.bytes.len(), "w": e.pixels.w, "h": e.pixels.h, "quality": e.quality, "colors": e.colors});
    let list = &mut session.v5.formats.previews;
    if list.len() <= variant {
        list.resize(variant + 1, None);
    }
    list[variant] = Some(Preview { format: o.format, quality: e.quality, colors: e.colors, bytes: Arc::new(e.bytes), pixels: Arc::new(e.pixels) });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> StudioSession {
        let mut s = StudioSession::new_blank("A <page> & \"more\"", 120, 80, Rgba8::white());
        let i = s.active_layer_idx();
        let l = &mut s.doc.layers[i].pixels;
        for y in 0..80 {
            for x in 0..120 {
                l.set_pixel(x, y, Rgba8::new((x * 2) as u8, (y * 3) as u8, (x * y) as u8, if x < 10 { 0 } else { 255 }));
            }
        }
        s
    }

    fn folder(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("rc-formats-{name}-{}", std::process::id()))
    }

    #[test]
    fn each_web_format_is_a_file_that_another_decoder_reads() {
        let dir = folder("web");
        let mut s = session();
        for (format, file) in [("png-24", "a.png"), ("png-8", "b.png"), ("jpeg", "c.jpg"), ("gif", "d.gif"), ("webp", "e.webp")] {
            let path = dir.join(file).display().to_string();
            let out = s.dispatch("file.export.saveForWeb", &json!({"path": path, "format": format})).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(out["bytes"].as_u64(), Some(bytes.len() as u64));
            let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
            assert_eq!(img.dimensions(), (120, 80), "{format}");
            s.dispatch("file.export.webPreview", &json!({"variant": 1, "format": format})).unwrap();
            let v = s.v5.formats.previews[1].clone().unwrap();
            assert_eq!(v.pixels.data, img.into_raw(), "the preview of {format} shows the pixels of the file");
            assert_eq!(*v.bytes, bytes);
        }
        let out = s.dispatch("file.export.saveForWeb", &json!({"path": dir.join("f.jpg").display().to_string(), "scale": 50})).unwrap();
        assert_eq!((out["format"].as_str(), out["w"].as_u64(), out["h"].as_u64()), (Some("jpeg"), Some(60), Some(40)));
        std::fs::remove_dir_all(dir).unwrap();
        assert!(!s.dirty);
    }

    #[test]
    fn a_target_size_gives_the_best_quality_below_it() {
        let s = session();
        let flat = s.composite_output();
        for (format, target) in [("jpeg", 3000), ("png-8", 4000), ("gif", 4000)] {
            let v = json!({"format": format, "targetBytes": target});
            let e = encode(&flat, &Settings::read(&Params(&v), None).unwrap()).unwrap();
            assert!(e.bytes.len() <= target && e.bytes.len() > target / 2, "{format} {}", e.bytes.len());
        }
        let v = json!({"format": "jpeg", "targetBytes": 10});
        assert!(encode(&flat, &Settings::read(&Params(&v), None).unwrap()).is_err());
        let v = json!({"format": "webp", "targetBytes": 1000});
        assert!(encode(&flat, &Settings::read(&Params(&v), None).unwrap()).is_err());
    }

    #[test]
    fn slices_cover_the_canvas_and_the_page_escapes_text() {
        let dir = folder("slices");
        let mut s = session();
        let q = json!({"x": 20, "y": 10, "w": 50, "h": 30, "name": "a/../b <\u{1F600}>", "url": "https://example.com/?a=1&b=\"2\"", "alt": "<b>'x'</b>", "target": "_blank"});
        s.dispatch("slices.add", &q).unwrap();
        s.dispatch("slices.fromLayer", &json!({"name": "a/../b <\u{1F600}>"})).unwrap();
        s.dispatch("slices.delete", &json!({"index": 1})).unwrap();
        let list = s.dispatch("slices.list", &json!({})).unwrap();
        let covered: u64 = list["slices"].as_array().unwrap().iter().map(|a| a["w"].as_u64().unwrap() * a["h"].as_u64().unwrap()).sum();
        assert_eq!((covered, list["count"].as_u64()), (120 * 80, Some(5)));
        assert_eq!(s.web_slices.len(), 1);
        let out = s.dispatch("file.export.webSlices", &json!({"dir": dir.display().to_string(), "format": "png-8"})).unwrap();
        assert_eq!(out["count"].as_u64(), Some(5));
        let page = std::fs::read_to_string(dir.join("index.html")).unwrap();
        assert!(
            page.contains("alt=\"&lt;b&gt;&#39;x&#39;&lt;/b&gt;\"") && page.contains("?a=1&amp;b=&quot;2&quot;") && !page.contains("<b>"),
            "{page}"
        );
        assert!(
            page.contains("<title>A &lt;page&gt; &amp; &quot;more&quot;</title>") || page.contains("<title>A &lt;page&gt; &amp; \"more\"</title>")
        );
        for f in out["files"].as_array().unwrap() {
            assert!(
                std::path::Path::new(f.as_str().unwrap()).starts_with(std::fs::canonicalize(&dir).unwrap())
                    || f.as_str().unwrap().starts_with(dir.to_str().unwrap())
            );
        }
        assert_eq!(s.dispatch("file.export.webSlices", &json!({})).unwrap()["ui_action"], "webSlices");
        for bad in [json!({"x": 500, "y": 0}), json!({"w": 0})] {
            assert!(s.dispatch("slices.add", &bad).is_err());
        }
        assert!(s.dispatch("slices.set", &json!({"index": 7})).is_err());
        s.dispatch("slices.divide", &json!({"columns": 7, "rows": 3})).unwrap();
        assert_eq!(s.dispatch("slices.list", &json!({})).unwrap()["count"].as_u64(), Some(21));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn file_names_are_safe_and_different() {
        let mut used = HashSet::new();
        let names: Vec<String> = ["a b", "A_b", "", "con", "../x", &"n".repeat(500)].iter().map(|n| file_name(n, &mut used)).collect();
        assert_eq!(names[..5], ["a_b", "A_b_2", "slice_", "slice_con", "___x"]);
        assert!(names[5].len() == 80);
    }
}
