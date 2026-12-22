//! Adobe brush files (`.abr`): a reader for the versions 1, 2, 6, 7, 9 and 10 and a writer for
//! version 6.
//!
//! Versions 1 and 2 are a list of round tips and bitmaps. Later versions have blocks: `samp`
//! has the bitmaps, `patt` the textures, `desc` the settings and `phry` the groups.

use std::collections::HashMap;
use std::sync::Arc;

use super::brush::{
    Brush, ColorDynamics, Control, DualBrush, Dynamic, MAX_SIZE, PaintMode, Pose, SampledTip, Scatter, ShapeDynamics, Smoothing, Texture,
    TextureMode, Tip, Transfer,
};
use super::commands::Imported;
use super::dabs::{DabOptions, Dabs};
use super::pen::PenSample;
use super::tip::{MAX_SIDE, Pattern, TipImage};
use super::util::IRect;
use crate::rt_core::color::BlendMode;
use crate::studio5::descriptor::{Descriptor, Item};

const DAMAGED: &str = "The ABR file is damaged";

struct Reader<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn new(d: &'a [u8]) -> Self {
        Self { d, p: 0 }
    }

    fn rest(&self) -> usize {
        self.d.len() - self.p
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if n > self.rest() {
            return Err(DAMAGED.into());
        }
        self.p += n;
        Ok(&self.d[self.p - n..self.p])
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn i16(&mut self) -> Result<i16, String> {
        let b = self.take(2)?;
        Ok(i16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// Top, left, bottom, right.
    fn rect(&mut self) -> Result<[i32; 4], String> {
        Ok([self.u32()? as i32, self.u32()? as i32, self.u32()? as i32, self.u32()? as i32])
    }

    fn unicode(&mut self) -> Result<String, String> {
        let n = self.u32()? as usize;
        let units: Vec<u16> = self.take(n.checked_mul(2).ok_or(DAMAGED)?)?.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect();
        Ok(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string())
    }

    /// Data with its length. The next item starts at a multiple of 4.
    fn item(&mut self) -> Result<&'a [u8], String> {
        let len = self.u32()? as usize;
        let item = self.take(len)?;
        let pad = ((4 - len % 4) % 4).min(self.rest());
        self.p += pad;
        Ok(item)
    }

    fn pascal(&mut self) -> Result<String, String> {
        let n = self.u8()? as usize;
        Ok(self.take(n)?.iter().map(|b| *b as char).collect())
    }
}

/// One plane of pixels.
struct Plane {
    w: u32,
    h: u32,
    bits: i16,
    data: Vec<u8>,
}

impl Plane {
    /// Reads the depth, the compression and the pixels.
    fn read(r: &mut Reader, [top, left, bottom, right]: [i32; 4]) -> Result<Self, String> {
        let bits = r.i16()?;
        let packed = r.u8()?;
        let (w, h) = (right as i64 - left as i64, bottom as i64 - top as i64);
        let max = MAX_SIDE as i64;
        if !(1..=max).contains(&w) || !(1..=max).contains(&h) {
            return Err(format!("The image size {w} x {h} is not between 1 and {MAX_SIDE} pixels"));
        }
        let row = match bits {
            8 => w as usize,
            16 => w as usize * 2,
            b => return Err(format!("Unsupported image depth {b}")),
        };
        let data = match packed {
            0 => r.take(row * h as usize)?.to_vec(),
            1 => {
                let lengths = r.take(h as usize * 2)?;
                let mut out = Vec::new();
                for n in lengths.chunks_exact(2) {
                    unpack_row(r.take(u16::from_be_bytes([n[0], n[1]]) as usize)?, row, &mut out)?;
                }
                out
            }
            c => return Err(format!("Unknown image compression {c}")),
        };
        Ok(Self { w: w as u32, h: h as u32, bits, data })
    }

    fn tip(self) -> Result<TipImage, String> {
        if self.bits == 8 {
            TipImage::new8(self.w, self.h, self.data)
        } else {
            TipImage::new16(self.w, self.h, self.data.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect())
        }
    }

    fn to_8(&self) -> Vec<u8> {
        if self.bits == 8 { self.data.clone() } else { self.data.iter().step_by(2).copied().collect() }
    }
}

/// PackBits. The row must give all its pixels.
fn unpack_row(d: &[u8], row: usize, out: &mut Vec<u8>) -> Result<(), String> {
    let end = out.len() + row;
    let mut i = 0;
    while i < d.len() && out.len() < end {
        let n = d[i] as i8;
        i += 1;
        if n >= 0 {
            let n = n as usize + 1;
            out.extend_from_slice(d.get(i..i + n).ok_or(DAMAGED)?);
            i += n;
        } else if n != -128 {
            let v = *d.get(i).ok_or(DAMAGED)?;
            out.resize(out.len() + (1 - n as isize) as usize, v);
            i += 1;
        }
    }
    if out.len() < end {
        return Err(DAMAGED.into());
    }
    out.truncate(end);
    Ok(())
}

fn pack_row(d: &[u8], out: &mut Vec<u8>) {
    let mut i = 0;
    while i < d.len() {
        let run = d[i..].iter().take(128).take_while(|v| **v == d[i]).count();
        if run >= 3 {
            out.extend_from_slice(&[(1 - run as i32) as u8, d[i]]);
            i += run;
            continue;
        }
        let start = i;
        while i < d.len() && i - start < 128 && !(i + 2 < d.len() && d[i] == d[i + 1] && d[i] == d[i + 2]) {
            i += 1;
        }
        out.push((i - start - 1) as u8);
        out.extend_from_slice(&d[start..i]);
    }
}

/// Reads all brushes. Brushes that cannot be read are in the warnings. A file without a readable
/// brush gives an error.
pub fn read(bytes: &[u8], name: &str) -> Result<Imported, String> {
    let mut r = Reader::new(bytes);
    let version = r.i16().map_err(|_| "The file is not an ABR file")?;
    let out = match version {
        1 | 2 => read_list(&mut r, version, name)?,
        6..=10 => read_blocks(&mut r, name)?,
        v => return Err(format!("Unsupported ABR version {v}")),
    };
    if out.brushes.is_empty() {
        let why = out.warnings.first().map(|w| format!(": {w}")).unwrap_or_default();
        return Err(format!("The ABR file has no readable brush{why}"));
    }
    Ok(out)
}

fn read_list(r: &mut Reader, version: i16, stem: &str) -> Result<Imported, String> {
    let count = r.i16()?;
    let mut out = Imported::default();
    for i in 1..=count.max(0) {
        let mut one = || -> Result<Result<Brush, String>, String> {
            let kind = r.i16()?;
            let size = r.u32()? as usize;
            Ok(old_brush(&mut Reader::new(r.take(size)?), kind, version))
        };
        match one() {
            Ok(Ok(mut b)) => {
                if b.name.is_empty() {
                    b.name = format!("{stem} {i}");
                }
                out.brushes.push((None, b));
            }
            Ok(Err(e)) => out.warnings.push(format!("Brush {i}: {e}")),
            Err(e) => {
                out.warnings.push(format!("Brush {i}: {e}"));
                break;
            }
        }
    }
    Ok(out)
}

fn old_brush(r: &mut Reader, kind: i16, version: i16) -> Result<Brush, String> {
    r.u32()?;
    let spacing = (r.i16()? as f32).clamp(1.0, 1000.0);
    let b = match kind {
        1 => {
            let [size, roundness, angle, hardness] = [r.i16()?, r.i16()?, r.i16()?, r.i16()?].map(f32::from);
            if size < 1.0 {
                return Err(DAMAGED.into());
            }
            Brush {
                name: format!("Round {size}"),
                tip: Tip::Round { hardness: hardness.clamp(0.0, 100.0) },
                size: size.min(MAX_SIZE),
                roundness: roundness.clamp(1.0, 100.0),
                angle: angle.clamp(-360.0, 360.0),
                spacing,
                ..Brush::default()
            }
        }
        2 => {
            let name = if version == 2 { r.unicode()? } else { String::new() };
            // Anti-aliasing and the short form of the rectangle.
            r.take(9)?;
            let rect = r.rect()?;
            let image = Plane::read(r, rect)?.tip()?;
            Brush {
                name: name.chars().take(255).collect(),
                size: (image.side() as f32).min(MAX_SIZE),
                tip: sampled(Arc::new(image)),
                spacing,
                ..Brush::default()
            }
        }
        k => return Err(format!("Unknown brush type {k}")),
    };
    b.validate()?;
    Ok(b)
}

fn sampled(image: Arc<TipImage>) -> Tip {
    Tip::Sampled(SampledTip { images: vec![image], ranks: Vec::new() })
}

/// The parts of a file that the settings refer to by an identifier.
#[derive(Default)]
struct Files {
    tips: HashMap<String, Arc<TipImage>>,
    order: Vec<String>,
    patterns: HashMap<String, Arc<Pattern>>,
}

fn read_blocks(r: &mut Reader, stem: &str) -> Result<Imported, String> {
    let minor = r.i16()?;
    let mut files = Files::default();
    let mut out = Imported::default();
    let (mut settings, mut tree) = (None, None);
    while r.rest() >= 12 {
        if r.take(4)? != b"8BIM" {
            out.warnings.push("The file has unknown data between the blocks".into());
            break;
        }
        let tag = r.take(4)?;
        let len = r.u32()? as usize;
        if len > r.rest() {
            out.warnings.push("The file ends too early".into());
        }
        let data = r.take(len.min(r.rest()))?;
        // Most writers start each block at a multiple of 4.
        if !r.d[r.p..].starts_with(b"8BIM") {
            r.take(((4 - len % 4) % 4).min(r.rest()))?;
        }
        match tag {
            b"samp" => samples(data, minor, &mut files, &mut out.warnings),
            b"patt" => patterns(data, &mut files, &mut out.warnings),
            b"desc" => match Descriptor::parse_versioned(data) {
                Ok((d, _)) => settings = Some(d),
                Err(e) => out.warnings.push(format!("Brush settings: {e}")),
            },
            b"phry" => tree = Descriptor::parse_versioned(data).ok().map(|d| d.0),
            _ => {}
        }
    }
    let list = settings.as_ref().and_then(|d| d.list("Brsh")).unwrap_or(&[]);
    let groups = tree.map(|t| groups(&t)).filter(|g| g.len() == list.len());
    for (i, item) in list.iter().enumerate() {
        let Item::Descriptor(d) = item else { continue };
        match preset(d, &files) {
            Ok((b, notes)) => {
                out.warnings.extend(notes.into_iter().map(|n| format!("{}: {n}", b.name)));
                out.brushes.push((groups.as_ref().and_then(|g| g[i].clone()), b));
            }
            Err(e) => out.warnings.push(format!("{}: {e}", d.text("Nm  ").unwrap_or("Brush"))),
        }
    }
    // Some files have only bitmaps.
    if out.brushes.is_empty() {
        for (i, id) in files.order.iter().enumerate() {
            let image = files.tips[id].clone();
            let b = Brush { name: format!("{stem} {}", i + 1), size: (image.side() as f32).min(MAX_SIZE), tip: sampled(image), ..Brush::default() };
            out.brushes.push((None, b));
        }
    }
    Ok(out)
}

fn samples(data: &[u8], minor: i16, files: &mut Files, warnings: &mut Vec<String>) {
    let mut r = Reader::new(data);
    while r.rest() > 4 {
        let item = match r.item() {
            Ok(i) => i,
            Err(e) => {
                warnings.push(format!("Brush images: {e}"));
                return;
            }
        };
        match sample(item, minor) {
            Ok((id, image)) => {
                if files.tips.insert(id.clone(), Arc::new(image)).is_none() {
                    files.order.push(id);
                }
            }
            Err(e) => warnings.push(format!("Brush image {}: {e}", files.order.len() + 1)),
        }
    }
}

fn sample(item: &[u8], minor: i16) -> Result<(String, TipImage), String> {
    let mut r = Reader::new(item);
    let id = r.pascal()?;
    let start = r.p;
    if minor != 1 {
        if let Ok(mut planes) = plane_list(&mut r) {
            if let Some(p) = planes.drain(..).flatten().next() {
                return Ok((id, p.tip()?));
            }
        }
    }
    // The image is always at the same distance from the identifier.
    r.p = start;
    r.take(if minor == 1 { 10 } else { 264 })?;
    let rect = r.rect()?;
    Ok((id, Plane::read(&mut r, rect)?.tip()?))
}

/// A list of planes, as patterns and bitmaps use it. Planes without data are `None`.
fn plane_list(r: &mut Reader) -> Result<Vec<Option<Plane>>, String> {
    if r.u32()? != 3 {
        return Err("Unknown version of an image list".into());
    }
    let len = r.u32()? as usize;
    let mut r = Reader::new(r.take(len.min(r.rest()))?);
    r.rect()?;
    let count = r.u32()? as usize;
    if count > 1000 {
        return Err(DAMAGED.into());
    }
    let mut out = Vec::new();
    // The last two planes are masks. Some writers leave them out.
    for i in 0..count + 2 {
        if i >= count && r.rest() < 4 {
            break;
        }
        if r.u32()? == 0 {
            out.push(None);
            continue;
        }
        let len = r.u32()? as usize;
        if len == 0 {
            out.push(None);
            continue;
        }
        let mut p = Reader::new(r.take(len)?);
        p.u32()?;
        let rect = p.rect()?;
        out.push(Some(Plane::read(&mut p, rect)?));
    }
    Ok(out)
}

fn patterns(data: &[u8], files: &mut Files, warnings: &mut Vec<String>) {
    let mut r = Reader::new(data);
    while r.rest() > 4 {
        let Ok(item) = r.item() else {
            warnings.push(format!("Textures: {DAMAGED}"));
            return;
        };
        match pattern(item) {
            Ok((id, p)) => {
                files.patterns.insert(id, Arc::new(p));
            }
            Err(e) => warnings.push(format!("Texture {}: {e}", files.patterns.len() + 1)),
        }
    }
}

fn pattern(item: &[u8]) -> Result<(String, Pattern), String> {
    let mut r = Reader::new(item);
    if r.u32()? != 1 {
        return Err("Unknown version of a pattern".into());
    }
    let mode = r.u32()?;
    r.u32()?;
    let name = r.unicode()?;
    let id = r.pascal()?;
    let palette = if mode == 2 {
        let p = r.take(768)?;
        r.take(4)?;
        Some(p)
    } else {
        None
    };
    let planes: Vec<Plane> = plane_list(&mut r)?.into_iter().flatten().collect();
    let first = planes.first().ok_or(DAMAGED)?;
    let (w, h) = (first.w, first.h);
    if planes.iter().any(|p| (p.w, p.h) != (w, h)) {
        return Err(DAMAGED.into());
    }
    let p = match (mode, palette) {
        (1, _) => Pattern::new(&name, w, h, first.to_8())?,
        (2, Some(pal)) => {
            let rgba: Vec<u8> = first
                .to_8()
                .iter()
                .flat_map(|i| {
                    let i = *i as usize * 3;
                    [pal[i], pal[i + 1], pal[i + 2], 255]
                })
                .collect();
            Pattern::from_rgba(&name, w, h, &rgba)?
        }
        (3, _) if planes.len() >= 3 => {
            let c: Vec<Vec<u8>> = planes[..3].iter().map(Plane::to_8).collect();
            let rgba: Vec<u8> = (0..c[0].len()).flat_map(|i| [c[0][i], c[1][i], c[2][i], 255]).collect();
            Pattern::from_rgba(&name, w, h, &rgba)?
        }
        (m, _) => return Err(format!("Unsupported color mode {m} of a pattern")),
    };
    Ok((id, p))
}

/// The group of each brush, in file order.
fn groups(tree: &Descriptor) -> Vec<Option<String>> {
    let mut open: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for item in tree.list("hierarchy").unwrap_or(&[]) {
        let Item::Descriptor(d) = item else { continue };
        match d.class.as_str() {
            "Grup" => open.push(d.text("Nm  ").unwrap_or("Group").to_string()),
            "groupEnd" => {
                open.pop();
            }
            "preset" => out.push(open.last().cloned()),
            _ => {}
        }
    }
    out
}

const CONTROLS: &[Control] = &[
    Control::Off,
    Control::Fade,
    Control::PenPressure,
    Control::PenTilt,
    Control::StylusWheel,
    Control::InitialDirection,
    Control::Direction,
    Control::InitialRotation,
    Control::Rotation,
];

const MODES: &[(BlendMode, &str)] = &[
    (BlendMode::Normal, "Nrml"),
    (BlendMode::Dissolve, "Dslv"),
    (BlendMode::Darken, "Drkn"),
    (BlendMode::Multiply, "Mltp"),
    (BlendMode::ColorBurn, "CBrn"),
    (BlendMode::LinearBurn, "linearBurn"),
    (BlendMode::DarkerColor, "darkerColor"),
    (BlendMode::Lighten, "Lghn"),
    (BlendMode::Screen, "Scrn"),
    (BlendMode::ColorDodge, "CDdg"),
    (BlendMode::LinearDodge, "linearDodge"),
    (BlendMode::LighterColor, "lighterColor"),
    (BlendMode::Overlay, "Ovrl"),
    (BlendMode::SoftLight, "SftL"),
    (BlendMode::HardLight, "HrdL"),
    (BlendMode::VividLight, "vividLight"),
    (BlendMode::LinearLight, "linearLight"),
    (BlendMode::PinLight, "pinLight"),
    (BlendMode::HardMix, "hardMix"),
    (BlendMode::Difference, "Dfrn"),
    (BlendMode::Exclusion, "Xclu"),
    (BlendMode::Subtract, "blendSubtraction"),
    (BlendMode::Divide, "blendDivide"),
    (BlendMode::Hue, "H   "),
    (BlendMode::Saturation, "Strt"),
    (BlendMode::Color, "Clr "),
    (BlendMode::Luminosity, "Lmns"),
];

const TEXTURE_MODES: &[(TextureMode, &str)] = &[
    (TextureMode::Multiply, "Mltp"),
    (TextureMode::Subtract, "Sbtr"),
    (TextureMode::Subtract, "blendSubtraction"),
    (TextureMode::Darken, "Drkn"),
    (TextureMode::Overlay, "Ovrl"),
    (TextureMode::ColorDodge, "CDdg"),
    (TextureMode::ColorBurn, "CBrn"),
    (TextureMode::LinearBurn, "linearBurn"),
    (TextureMode::HardMix, "hardMix"),
    (TextureMode::LinearHeight, "linearHeight"),
    (TextureMode::Height, "Hght"),
    (TextureMode::Height, "height"),
];

fn paint_mode(id: &str) -> Option<PaintMode> {
    match id {
        "Bhnd" => Some(PaintMode::Behind),
        "Clar" => Some(PaintMode::Clear),
        _ => MODES.iter().find(|m| m.1 == id).map(|m| PaintMode::Blend(m.0)),
    }
}

fn texture_mode(d: &Descriptor, key: &str) -> TextureMode {
    d.enumeration(key).and_then(|id| TEXTURE_MODES.iter().find(|m| m.1 == id)).map_or(TextureMode::Multiply, |m| m.0)
}

fn num(d: &Descriptor, key: &str, default: f32, lo: f32, hi: f32) -> f32 {
    d.number(key).filter(|v| v.is_finite()).map_or(default, |v| (v as f32).clamp(lo, hi))
}

fn dynamic(d: &Descriptor, key: &str) -> Dynamic {
    let Some(v) = d.descriptor(key) else { return Dynamic::default() };
    Dynamic {
        control: CONTROLS.get(num(v, "bVTy", 0.0, 0.0, 99.0) as usize).copied().unwrap_or_default(),
        fade_steps: num(v, "fStp", 25.0, 1.0, 9999.0) as u32,
        jitter: num(v, "jitter", 0.0, 0.0, 100.0),
        minimum: num(v, "Mnm ", 0.0, 0.0, 100.0),
    }
}

struct Shape {
    tip: Tip,
    size: f32,
    angle: f32,
    roundness: f32,
    spacing: f32,
    flip_x: bool,
    flip_y: bool,
}

fn shape(d: &Descriptor, files: &Files, notes: &mut Vec<String>) -> Result<Shape, String> {
    let tip = match d.class.as_str() {
        "computedBrush" => Tip::Round { hardness: num(d, "Hrdn", 100.0, 0.0, 100.0) },
        "sampledBrush" => {
            let id = d.text("sampledData").ok_or("The tip has no image")?;
            sampled(files.tips.get(id).ok_or("The image of the tip is not in the file")?.clone())
        }
        c if d.get("Dmtr").is_some() => {
            notes.push(format!("the tip type `{c}` is not supported, a round tip replaces it"));
            Tip::Round { hardness: num(d, "Hrdn", 100.0, 0.0, 100.0) }
        }
        c => return Err(format!("Unknown tip type `{c}`")),
    };
    Ok(Shape {
        size: num(d, "Dmtr", 30.0, 0.1, MAX_SIZE),
        angle: num(d, "Angl", 0.0, -360.0, 360.0),
        roundness: num(d, "Rndn", 100.0, 1.0, 100.0),
        spacing: num(d, "Spcn", 25.0, 1.0, 1000.0),
        flip_x: d.bool("flipX").unwrap_or(false),
        flip_y: d.bool("flipY").unwrap_or(false),
        tip,
    })
}

fn preset(d: &Descriptor, files: &Files) -> Result<(Brush, Vec<String>), String> {
    let mut notes = Vec::new();
    let s = shape(d.descriptor("Brsh").ok_or("The brush has no tip")?, files, &mut notes)?;
    let on = |key: &str| d.bool(key).unwrap_or(false);
    let mut size = dynamic(d, "szVr");
    size.minimum = size.minimum.max(num(d, "minimumDiameter", 0.0, 0.0, 100.0));
    let mut roundness = dynamic(d, "roundnessDynamics");
    roundness.minimum = roundness.minimum.max(num(d, "minimumRoundness", 0.0, 0.0, 100.0));
    let scatter = dynamic_amount(d);
    let texture = if on("useTexture") {
        let p = d.descriptor("Txtr");
        let id = p.and_then(|p| p.text("Idnt")).unwrap_or("");
        let pattern = files.patterns.get(id).cloned();
        if pattern.is_none() {
            notes.push(format!("the texture `{}` is not in the file", p.and_then(|p| p.text("Nm  ")).unwrap_or("")));
        }
        let mut depth_dynamics = dynamic(d, "textureDepthDynamics");
        depth_dynamics.minimum = depth_dynamics.minimum.max(num(d, "minimumDepth", 0.0, 0.0, 100.0));
        Texture {
            enabled: pattern.is_some(),
            pattern,
            invert: on("InvT"),
            scale: num(d, "textureScale", 100.0, 1.0, 1000.0),
            brightness: num(d, "textureBrightness", 0.0, -150.0, 150.0),
            contrast: num(d, "textureContrast", 0.0, -50.0, 100.0),
            each_tip: on("TxtC"),
            mode: texture_mode(d, "textureBlendMode"),
            depth: num(d, "textureDepth", 100.0, 0.0, 100.0),
            depth_dynamics,
        }
    } else {
        Texture::default()
    };
    let dual = match d.descriptor("dualBrush").filter(|v| v.bool("useDualBrush") == Some(true)) {
        Some(v) => {
            let t = shape(v.descriptor("Brsh").ok_or("The dual brush has no tip")?, files, &mut notes)?;
            let (amount, _) = dynamic_amount(v);
            let scattered = v.bool("useScatter").unwrap_or(false);
            DualBrush {
                enabled: true,
                tip: t.tip,
                mode: texture_mode(v, "BlnM"),
                size: t.size,
                angle: t.angle,
                roundness: t.roundness,
                flip_x: t.flip_x,
                flip_y: t.flip_y,
                spacing: t.spacing,
                flip: v.bool("Flip").unwrap_or(false),
                scatter: if scattered { amount } else { 0.0 },
                both_axes: v.bool("bothAxes").unwrap_or(false),
                count: if scattered { num(v, "Cnt ", 1.0, 1.0, 16.0) as u32 } else { 1 },
                count_dynamics: if scattered { dynamic(v, "countDynamics") } else { Dynamic::default() },
            }
        }
        None => DualBrush::default(),
    };
    let options = d.descriptor("toolOptions");
    let option = |key: &str, default: f32, lo: f32, hi: f32| options.map_or(default, |o| num(o, key, default, lo, hi));
    let flag = |key: &str, default: bool| options.and_then(|o| o.bool(key)).unwrap_or(default);
    let mode = match options.and_then(|o| o.enumeration("Md  ")) {
        None => PaintMode::default(),
        Some(id) => paint_mode(id).unwrap_or_else(|| {
            notes.push(format!("the mode `{id}` is not supported"));
            PaintMode::default()
        }),
    };
    let amount = if flag("smoothing", true) { option("smoothingValue", 0.0, 0.0, 255.0) / 255.0 * 100.0 } else { 0.0 };
    let b = Brush {
        name: d.text("Nm  ").filter(|n| !n.is_empty()).unwrap_or("Brush").chars().take(255).collect(),
        tip: s.tip,
        size: s.size,
        angle: s.angle,
        roundness: s.roundness,
        flip_x: s.flip_x,
        flip_y: s.flip_y,
        spacing: s.spacing,
        mode,
        opacity: option("Opct", 100.0, 0.0, 100.0),
        flow: option("flow", 100.0, 0.0, 100.0),
        shape: ShapeDynamics {
            enabled: on("useTipDynamics"),
            size,
            tilt_scale: num(d, "tiltScale", 100.0, 0.0, 200.0),
            angle: dynamic(d, "angleDynamics"),
            roundness,
            flip_x_jitter: on("flipX"),
            flip_y_jitter: on("flipY"),
            projection: on("brushProjection"),
        },
        scatter: Scatter {
            enabled: on("useScatter"),
            amount: scatter.0,
            control: scatter.1.control,
            fade_steps: scatter.1.fade_steps,
            both_axes: on("bothAxes"),
            count: num(d, "Cnt ", 1.0, 1.0, 16.0) as u32,
            count_dynamics: dynamic(d, "countDynamics"),
        },
        texture,
        dual,
        color: ColorDynamics {
            enabled: on("useColorDynamics"),
            per_tip: d.bool("colorDynamicsPerTip").unwrap_or(true),
            foreground_background: dynamic(d, "clVr"),
            hue: num(d, "H   ", 0.0, 0.0, 100.0),
            saturation: num(d, "Strt", 0.0, 0.0, 100.0),
            brightness: num(d, "Brgh", 0.0, 0.0, 100.0),
            purity: num(d, "purity", 0.0, -100.0, 100.0),
        },
        transfer: Transfer {
            enabled: on("usePaintDynamics"),
            opacity: dynamic(d, "opVr"),
            flow: dynamic(d, "prVr"),
            wetness: dynamic(d, "wtVr"),
            mix: dynamic(d, "mxVr"),
        },
        pose: Pose {
            enabled: on("useBrushPose"),
            tilt_x: num(d, "brushPoseTiltX", 0.0, -100.0, 100.0),
            tilt_y: num(d, "brushPoseTiltY", 0.0, -100.0, 100.0),
            rotation: num(d, "brushPoseAngle", 0.0, -360.0, 360.0).rem_euclid(360.0),
            pressure: num(d, "brushPosePressure", 100.0, 0.0, 100.0),
            override_tilt_x: on("overridePoseTiltX"),
            override_tilt_y: on("overridePoseTiltY"),
            override_rotation: on("overridePoseAngle"),
            override_pressure: on("overridePosePressure"),
        },
        noise: on("Nose"),
        wet_edges: on("Wtdg"),
        build_up: on("Rpt "),
        protect_texture: on("protectTexture"),
        smoothing: Smoothing {
            amount,
            pulled_string: flag("smoothingRadiusMode", false),
            catch_up: flag("smoothingCatchup", true),
            catch_up_end: flag("smoothingCatchupAtEnd", false),
            adjust_for_zoom: flag("smoothingZoomCompensation", true),
        },
        ..Brush::default()
    };
    b.validate()?;
    Ok((b, notes))
}

/// The scatter amount is the jitter of its dynamics, but it can be 1000 percent.
fn dynamic_amount(d: &Descriptor) -> (f32, Dynamic) {
    (d.descriptor("scatterDynamics").map_or(0.0, |v| num(v, "jitter", 0.0, 0.0, 1000.0)), dynamic(d, "scatterDynamics"))
}

fn percent(v: f32) -> Item {
    Item::Unit(*b"#Prc", v as f64)
}

fn write_dynamic(v: &Dynamic, jitter: f32) -> Item {
    let control = CONTROLS.iter().position(|c| *c == v.control).unwrap_or(0) as i32;
    Item::Descriptor(
        Descriptor::new("brVr")
            .with("bVTy", Item::Int(control))
            .with("fStp", Item::Int(v.fade_steps as i32))
            .with("jitter", percent(jitter))
            .with("Mnm ", percent(v.minimum)),
    )
}

/// An identifier with the form of a UUID. The same content always has the same identifier.
fn identifier(index: usize, data: impl Iterator<Item = u8>) -> String {
    let (mut a, mut b) = (0xcbf2_9ce4_8422_2325u64, 0x8422_2325_cbf2_9ce4u64 ^ index as u64);
    for v in data {
        a = (a ^ v as u64).wrapping_mul(0x100_0000_01b3);
        b = (b ^ a.rotate_left(17)).wrapping_mul(0x100_0000_01b3);
    }
    format!("{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}", a >> 32, (a >> 16) & 0xffff, a & 0xfff, b >> 52, b & 0xffff_ffff_ffff)
}

fn write_pascal(out: &mut Vec<u8>, s: &str) {
    out.push(s.len() as u8);
    out.extend_from_slice(s.as_bytes());
}

fn word(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_be_bytes());
}

/// A list with one plane at the position `at` of `count` planes and 2 masks.
fn write_planes(out: &mut Vec<u8>, w: u32, h: u32, bits: u16, data: &[u8], count: u32, at: u32) {
    let row = w as usize * bits as usize / 8;
    let mut packed = Vec::new();
    let mut lengths = Vec::new();
    for r in data.chunks_exact(row) {
        let start = packed.len();
        pack_row(r, &mut packed);
        lengths.push(packed.len() - start);
    }
    // A packed row has a length of 16 bits. An image with noise is smaller without the packing.
    let rle = lengths.iter().all(|n| *n < 65536) && packed.len() + lengths.len() * 2 < data.len();
    let mut body = Vec::new();
    let rect = [0, 0, h, w];
    rect.iter().for_each(|v| word(&mut body, *v));
    word(&mut body, count);
    for i in 0..count + 2 {
        if i != at {
            word(&mut body, 0);
            continue;
        }
        word(&mut body, 1);
        let size = if rle { packed.len() + lengths.len() * 2 } else { data.len() };
        word(&mut body, size as u32 + 23);
        word(&mut body, bits as u32);
        rect.iter().for_each(|v| word(&mut body, *v));
        body.extend_from_slice(&bits.to_be_bytes());
        body.push(rle as u8);
        if rle {
            lengths.iter().for_each(|n| body.extend_from_slice(&(*n as u16).to_be_bytes()));
            body.extend_from_slice(&packed);
        } else {
            body.extend_from_slice(data);
        }
    }
    word(out, 3);
    word(out, body.len() as u32);
    out.extend_from_slice(&body);
}

/// Adds an item with its length. The next item starts at a multiple of 4.
fn write_item(out: &mut Vec<u8>, item: &[u8]) {
    word(out, item.len() as u32);
    out.extend_from_slice(item);
    out.resize(out.len().next_multiple_of(4), 0);
}

fn write_block(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(b"8BIM");
    out.extend_from_slice(tag);
    write_item(out, data);
}

#[derive(Default)]
struct Writer {
    samp: Vec<u8>,
    patt: Vec<u8>,
    /// Images and patterns that the file has, so that brushes can share them.
    tips: Vec<(Arc<TipImage>, String)>,
    patterns: Vec<(Arc<Pattern>, String)>,
}

impl Writer {
    fn tip(&mut self, image: &Arc<TipImage>) -> String {
        if let Some(t) = self.tips.iter().find(|t| Arc::ptr_eq(&t.0, image)) {
            return t.1.clone();
        }
        let data: Vec<u8> = if image.bits() == 8 { image.to_vec8() } else { image.values().iter().flat_map(|v| v.to_be_bytes()).collect() };
        let id = identifier(self.tips.len(), data.iter().copied());
        let mut item = Vec::new();
        write_pascal(&mut item, &id);
        write_planes(&mut item, image.width(), image.height(), image.bits() as u16, &data, 56, 56);
        write_item(&mut self.samp, &item);
        self.tips.push((image.clone(), id.clone()));
        id
    }

    fn pattern(&mut self, p: &Arc<Pattern>) -> String {
        if let Some(t) = self.patterns.iter().find(|t| Arc::ptr_eq(&t.0, p)) {
            return t.1.clone();
        }
        let id = identifier(self.patterns.len(), p.data().iter().copied());
        let mut item = Vec::new();
        word(&mut item, 1);
        word(&mut item, 1);
        item.extend_from_slice(&(p.height() as u16).to_be_bytes());
        item.extend_from_slice(&(p.width() as u16).to_be_bytes());
        let name: Vec<u16> = p.name.encode_utf16().chain([0]).collect();
        word(&mut item, name.len() as u32);
        name.iter().for_each(|u| item.extend_from_slice(&u.to_be_bytes()));
        write_pascal(&mut item, &id);
        write_planes(&mut item, p.width(), p.height(), 8, p.data(), 24, 0);
        write_item(&mut self.patt, &item);
        self.patterns.push((p.clone(), id.clone()));
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn shape(
        &mut self,
        name: &str,
        tip: &Tip,
        size: f32,
        angle: f32,
        roundness: f32,
        spacing: f32,
        flip: (bool, bool),
        notes: &mut Vec<String>,
    ) -> Item {
        let head = |class: &str| Descriptor::new(class).with("Dmtr", Item::Unit(*b"#Pxl", size as f64));
        let image = match tip {
            Tip::Round { .. } => None,
            Tip::Sampled(s) => {
                if s.images.len() > 1 {
                    notes.push(format!("{name}: an ABR file has one image for each brush, so only the first image is saved"));
                }
                s.images.first().cloned()
            }
            _ => {
                notes.push(format!("{name}: the {} tip is saved as an image", tip.kind()));
                render(tip, size).map(Arc::new)
            }
        };
        let d = match (&image, tip) {
            (Some(_), _) => head("sampledBrush"),
            (None, Tip::Round { hardness }) => head("computedBrush").with("Hrdn", percent(*hardness)),
            _ => head("computedBrush").with("Hrdn", percent(100.0)),
        };
        let mut d = d.with("Angl", Item::Unit(*b"#Ang", angle as f64)).with("Rndn", percent(roundness));
        if image.is_some() {
            d = d.with("Nm  ", Item::Text(name.to_string()));
        }
        d = d.with("Spcn", percent(spacing)).with("Intr", Item::Bool(true)).with("flipX", Item::Bool(flip.0)).with("flipY", Item::Bool(flip.1));
        if let Some(i) = &image {
            let id = self.tip(i);
            d = d.with("sampledData", Item::Text(id));
        }
        Item::Descriptor(d)
    }

    fn preset(&mut self, b: &Brush, notes: &mut Vec<String>) -> Descriptor {
        let on = Item::Bool;
        let tip = self.shape(&b.name, &b.tip, b.size, b.angle, b.roundness, b.spacing, (b.flip_x, b.flip_y), notes);
        let (s, c, t, u) = (&b.shape, &b.color, &b.texture, &b.dual);
        let plain = |v: &Dynamic| write_dynamic(v, v.jitter);
        let mut d = Descriptor::new("brushPreset")
            .with("Nm  ", Item::Text(b.name.clone()))
            .with("Brsh", tip)
            .with("useTipDynamics", on(s.enabled))
            .with("flipX", on(s.flip_x_jitter))
            .with("flipY", on(s.flip_y_jitter))
            .with("brushProjection", on(s.projection))
            .with("minimumDiameter", percent(s.size.minimum))
            .with("minimumRoundness", percent(s.roundness.minimum))
            .with("tiltScale", percent(s.tilt_scale))
            .with("szVr", plain(&s.size))
            .with("angleDynamics", plain(&s.angle))
            .with("roundnessDynamics", plain(&s.roundness))
            .with("useScatter", on(b.scatter.enabled))
            .with("Spcn", percent(b.spacing))
            .with("Cnt ", Item::Double(b.scatter.count as f64))
            .with("bothAxes", on(b.scatter.both_axes))
            .with("countDynamics", plain(&b.scatter.count_dynamics))
            .with(
                "scatterDynamics",
                write_dynamic(&Dynamic { control: b.scatter.control, fade_steps: b.scatter.fade_steps, ..Dynamic::default() }, b.scatter.amount),
            );
        let mut dual = Descriptor::new("dualBrush").with("useDualBrush", on(u.enabled));
        if u.enabled {
            let mode = TEXTURE_MODES.iter().find(|m| m.0 == u.mode).map_or("Mltp", |m| m.1);
            let tip = self.shape(&b.name, &u.tip, u.size, u.angle, u.roundness, u.spacing, (u.flip_x, u.flip_y), notes);
            dual = dual
                .with("Flip", on(u.flip))
                .with("Brsh", tip)
                .with("BlnM", Item::Enum("BlnM".into(), mode.into()))
                .with("useScatter", on(true))
                .with("Spcn", percent(u.spacing))
                .with("Cnt ", Item::Double(u.count as f64))
                .with("bothAxes", on(u.both_axes))
                .with("countDynamics", plain(&u.count_dynamics))
                .with("scatterDynamics", write_dynamic(&Dynamic::default(), u.scatter));
        }
        let pattern = t.pattern.as_ref().filter(|_| t.enabled);
        d = d
            .with("dualBrush", Item::Descriptor(dual))
            .with("brushGroup", Item::Descriptor(Descriptor::new("brushGroup").with("useBrushGroup", on(false))))
            .with("useTexture", on(pattern.is_some()));
        if let Some(p) = pattern {
            let id = self.pattern(p);
            let mode = TEXTURE_MODES.iter().find(|m| m.0 == t.mode).map_or("Mltp", |m| m.1);
            d = d
                .with("TxtC", on(t.each_tip))
                .with("interpretation", on(true))
                .with("textureBlendMode", Item::Enum("BlnM".into(), mode.into()))
                .with("textureDepth", percent(t.depth))
                .with("minimumDepth", percent(t.depth_dynamics.minimum))
                .with("textureDepthDynamics", plain(&t.depth_dynamics))
                .with("Txtr", Item::Descriptor(Descriptor::new("Ptrn").with("Nm  ", Item::Text(p.name.clone())).with("Idnt", Item::Text(id))))
                .with("textureScale", percent(t.scale))
                .with("InvT", on(t.invert))
                .with("protectTexture", on(b.protect_texture))
                .with("textureBrightness", Item::Int(t.brightness.round() as i32))
                .with("textureContrast", Item::Int(t.contrast.round() as i32));
        }
        d = d
            .with("usePaintDynamics", on(b.transfer.enabled))
            .with("prVr", plain(&b.transfer.flow))
            .with("opVr", plain(&b.transfer.opacity))
            .with("wtVr", plain(&b.transfer.wetness))
            .with("mxVr", plain(&b.transfer.mix))
            .with("useColorDynamics", on(c.enabled));
        if c.enabled {
            d = d
                .with("clVr", plain(&c.foreground_background))
                .with("H   ", percent(c.hue))
                .with("Strt", percent(c.saturation))
                .with("Brgh", percent(c.brightness))
                .with("purity", percent(c.purity))
                .with("colorDynamicsPerTip", on(c.per_tip));
        }
        d = d
            .with("Wtdg", on(b.wet_edges))
            .with("Nose", on(b.noise))
            .with("Rpt ", on(b.build_up))
            .with("useBrushSize", on(true))
            .with("useBrushPose", on(b.pose.enabled));
        if b.pose.enabled {
            let p = &b.pose;
            d = d
                .with("overridePoseAngle", on(p.override_rotation))
                .with("overridePoseTiltX", on(p.override_tilt_x))
                .with("overridePoseTiltY", on(p.override_tilt_y))
                .with("overridePosePressure", on(p.override_pressure))
                .with("brushPosePressure", percent(p.pressure))
                .with("brushPoseTiltX", Item::Double(p.tilt_x as f64))
                .with("brushPoseTiltY", Item::Double(p.tilt_y as f64))
                .with("brushPoseAngle", Item::Double(p.rotation as f64));
        }
        let mode = match b.mode {
            PaintMode::Behind => "Bhnd",
            PaintMode::Clear => "Clar",
            PaintMode::Blend(m) => MODES.iter().find(|x| x.0 == m).map(|x| x.1).unwrap_or_else(|| {
                notes.push(format!("{}: an ABR file cannot store the mode `{}`", b.name, b.mode.name()));
                "Nrml"
            }),
        };
        if b.mixer.enabled {
            notes.push(format!("{}: an ABR file does not store the wet paint of the mixer", b.name));
        }
        let m = &b.smoothing;
        let options = Descriptor::new("PbTl")
            .with("flow", Item::Int(b.flow.round() as i32))
            .with("Smoo", Item::Int((m.amount * 2.55).round() as i32))
            .with("Md  ", Item::Enum("BlnM".into(), mode.into()))
            .with("Opct", Item::Int(b.opacity.round() as i32))
            .with("smoothing", on(m.amount > 0.0))
            .with("smoothingValue", Item::Int((m.amount * 2.55).round() as i32))
            .with("smoothingRadiusMode", on(m.pulled_string))
            .with("smoothingCatchup", on(m.catch_up))
            .with("smoothingCatchupAtEnd", on(m.catch_up_end))
            .with("smoothingZoomCompensation", on(m.adjust_for_zoom));
        d.with("toolOptions", Item::Descriptor(options))
    }
}

/// The mark of a bristle or erodible tip as an image.
fn render(tip: &Tip, size: f32) -> Option<TipImage> {
    let size = size.clamp(64.0, 512.0);
    let mut dabs = Dabs::new(Arc::new(Brush { tip: tip.clone(), size, ..Brush::default() }), DabOptions::default());
    dabs.push(&[PenSample::pen(1024.0, 1024.0, 0.8, 0.0), PenSample::pen(1024.0 + size, 1024.0, 0.8, 50.0)]);
    dabs.finish();
    let last = dabs.by_ref().last()?;
    let m = dabs.mask(&last, IRect::new(0, 0, 4096, 2048));
    TipImage::new8(m.w as u32, m.h as u32, m.data.iter().map(|v| (v * 255.0 + 0.5) as u8).collect()).ok()?.trimmed()
}

/// Writes version 6 with the blocks `samp`, `patt` (if a brush has a texture) and `desc`. The
/// second value has a warning for each setting that the format cannot store.
pub fn write(brushes: &[(&str, &Arc<Brush>)]) -> Result<(Vec<u8>, Vec<String>), String> {
    if brushes.is_empty() {
        return Err("There are no brushes to write".into());
    }
    let (mut w, mut notes) = (Writer::default(), Vec::new());
    let list = brushes.iter().map(|(_, b)| Item::Descriptor(w.preset(b, &mut notes))).collect();
    let mut desc = Vec::new();
    Descriptor::new("null").with("Brsh", Item::List(list)).write_versioned(&mut desc);
    let mut out = vec![0, 6, 0, 2];
    if !w.samp.is_empty() {
        write_block(&mut out, b"samp", &w.samp);
    }
    if !w.patt.is_empty() {
        write_block(&mut out, b"patt", &w.patt);
    }
    write_block(&mut out, b"desc", &desc);
    Ok((out, notes))
}
