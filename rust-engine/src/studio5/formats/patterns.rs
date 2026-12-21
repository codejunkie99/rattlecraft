//! Patterns: Photoshop PAT and GIMP PAT files, and the built-in seamless patterns.

use std::sync::Arc;

use super::bytes::{Put, Reader, pack_bits, text, unpack_bits, utf16_len_z};
use super::colors::{SwatchColor, encode_srgb, unit_to_u8};
use super::groups;
use crate::formats_pro::PatternPreset;
use crate::rt_core::color::{PixelFormat, Rgba8};
use crate::rt_core::raster::Surface;

#[derive(Clone, Debug)]
pub struct Pattern {
    pub name: String,
    /// The identifier that layer styles use to find the pattern.
    pub id: String,
    pub tile: Arc<Surface>,
}

impl PartialEq for Pattern {
    fn eq(&self, o: &Self) -> bool {
        self.name == o.name && self.id == o.id && (self.tile.w, self.tile.h) == (o.tile.w, o.tile.h) && self.tile.data == o.tile.data
    }
}

impl Pattern {
    pub fn new(name: impl Into<String>, tile: Surface) -> Self {
        let name = name.into();
        let id = make_id(&name, &tile);
        Self { name, id, tile: Arc::new(tile) }
    }

    pub fn from_preset(p: &PatternPreset) -> Option<Self> {
        let size = (p.w as usize).checked_mul(p.h as usize)?.checked_mul(4)?;
        if size == 0 || p.pixels.len() != size {
            return None;
        }
        Some(Self::new(p.name.clone(), Surface { w: p.w, h: p.h, fmt: PixelFormat::rgba8(), data: p.pixels.clone() }))
    }

    pub fn to_preset(&self) -> PatternPreset {
        PatternPreset { name: self.name.clone(), w: self.tile.w, h: self.tile.h, pixels: self.tile.data.clone() }
    }

    /// Tiles the pattern over a preview of the given size.
    pub fn thumbnail(&self, w: u32, h: u32) -> Surface {
        let mut s = Surface::new(w, h, Rgba8::transparent());
        for y in 0..h {
            for x in 0..w {
                s.set_pixel(x, y, self.tile.get_pixel(x % self.tile.w, y % self.tile.h));
            }
        }
        s
    }
}

/// An identifier in the usual form that depends only on the content.
fn make_id(name: &str, s: &Surface) -> String {
    let hash = |seed: u64| {
        let bytes = name.bytes().chain(s.w.to_be_bytes()).chain(s.h.to_be_bytes()).chain(s.data.iter().copied());
        bytes.fold(0xcbf2_9ce4_8422_2325 ^ seed, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
    };
    let (a, b) = (hash(0), hash(0x9E37_79B9_7F4A_7C15));
    format!("{:08x}-{:04x}-{:04x}-{:04x}-{:012x}", a >> 32, a >> 16 & 0xffff, a & 0xffff, b >> 48, b & 0xffff_ffff_ffff)
}

/// The largest side of a pattern. The PAT format itself allows no more.
const MAX_SIDE: u32 = 30_000;
/// The largest number of channel values in all patterns of one file.
const MAX_VALUES: u64 = 400_000_000;
/// Each file can have this number of channel values, also when it is very small. A larger number
/// needs a larger file, because the channels of real patterns do not become much smaller.
const FREE_VALUES: u64 = 64 << 20;

#[derive(Clone, Debug, Default)]
pub struct PatternFile {
    pub entries: Vec<(String, Pattern)>,
    pub skipped: usize,
}

pub fn is_pattern_file(bytes: &[u8]) -> bool {
    bytes.starts_with(b"8BPT") || bytes.get(20..24) == Some(b"GPAT")
}

pub fn read(bytes: &[u8]) -> Result<PatternFile, String> {
    let f = if bytes.starts_with(b"8BPT") {
        match read_own(bytes) {
            Some(p) => PatternFile { entries: vec![(String::new(), p)], skipped: 0 },
            None => read_photoshop(bytes)?,
        }
    } else if is_pattern_file(bytes) {
        PatternFile { entries: vec![(String::new(), read_gimp(bytes)?)], skipped: 0 }
    } else {
        return Err("The file is not a pattern file (PAT)".into());
    };
    if f.entries.is_empty() {
        return Err("The file has no pattern that this program can read".into());
    }
    Ok(f)
}

/// The layout of older versions of this program: one RGBA pattern. The size of the file must
/// agree exactly, because the signature is the same as in Photoshop files.
fn read_own(bytes: &[u8]) -> Option<Pattern> {
    let mut r = Reader::new(bytes, "PAT");
    r.skip(6).ok()?;
    let (w, h) = (r.u32be().ok()?, r.u32be().ok()?);
    let n = r.u16be().ok()? as usize;
    let name = r.take(n).ok()?;
    let size = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    // In a Photoshop file, `h` is the version of the first pattern, which is always 1, and `n`
    // is the first half of its color mode, which is always 0.
    if size == 0 || r.left() != size || (h == 1 && n == 0) {
        return None;
    }
    let data = r.take(size).ok()?.to_vec();
    Some(Pattern::new(text(name), Surface { w, h, fmt: PixelFormat::rgba8(), data }))
}

fn read_photoshop(bytes: &[u8]) -> Result<PatternFile, String> {
    let mut r = Reader::new(bytes, "PAT");
    r.skip(4)?;
    let version = r.u16be()?;
    if version != 1 {
        return Err(format!("PAT version {version} is not supported"));
    }
    let count = r.u32be()? as usize;
    r.fits(count, 25)?;
    let mut out = PatternFile::default();
    let mut budget = (bytes.len() as u64).saturating_mul(4).saturating_add(FREE_VALUES).min(MAX_VALUES);
    let mut patterns = Vec::new();
    for _ in 0..count {
        patterns.push(read_pattern(&mut r, &mut budget)?);
    }
    let names = groups::read(bytes.get(r.pos()..).unwrap_or(&[]), count).unwrap_or_else(|| vec![String::new(); count]);
    for (p, group) in patterns.into_iter().zip(names) {
        match p {
            Some(p) => out.entries.push((group, p)),
            None => out.skipped += 1,
        }
    }
    Ok(out)
}

/// Reads one pattern record. PAT files, layer style files and PSD files use the same record.
/// `None` stands for a color mode that is not known.
pub fn read_pattern(r: &mut Reader, budget: &mut u64) -> Result<Option<Pattern>, String> {
    let version = r.u32be()?;
    if version != 1 {
        return Err(format!("Pattern version {version} is not supported"));
    }
    let mode = r.u32be()?;
    let (h, w) = (r.u16be()? as u32, r.u16be()? as u32);
    let units = r.u32be()? as usize;
    let name = groups::plain_name(&r.utf16be(units)?);
    let id = r.pascal()?;
    let table = if mode == 2 {
        let t = r.take(768)?;
        r.skip(4)?;
        Some(t)
    } else {
        None
    };
    let list_version = r.u32be()?;
    if list_version != 3 {
        return Err(format!("Pattern data version {list_version} is not supported"));
    }
    let len = r.u32be()? as usize;
    let mut r = Reader::new(r.take(len)?, "PAT");
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err("The pattern has a size that is not valid".into());
    }
    let size = (w * h) as usize;
    r.skip(16)?;
    let channels = r.u32be()? as usize;
    r.fits(channels, 4)?;
    let mut planes: Vec<Vec<f32>> = Vec::new();
    while r.left() >= 4 && planes.len() < 6 {
        if r.u32be()? == 0 {
            continue;
        }
        let n = r.u32be()? as usize;
        if n == 0 {
            continue;
        }
        let mut a = Reader::new(r.take(n)?, "PAT");
        a.skip(4)?;
        let (top, left, bottom, right) = (a.u32be()?, a.u32be()?, a.u32be()?, a.u32be()?);
        let depth = a.u16be()?;
        let packed = a.u8()?;
        let (pw, ph) = (right.checked_sub(left).ok_or_else(|| a.damaged())?, bottom.checked_sub(top).ok_or_else(|| a.damaged())?);
        if (pw, ph) != (w, h) {
            return Err("A pattern channel has a different size".into());
        }
        // PackBits can make data 64 times smaller, so the budget counts each channel before the
        // reader allocates it.
        *budget = budget.checked_sub(size as u64).ok_or("The patterns are too large")?;
        planes.push(read_plane(&mut a, w as usize, h as usize, depth, packed)?);
    }
    let colors = match mode {
        0 | 1 | 2 | 8 => 1,
        3 | 9 => 3,
        4 => 4,
        7 => planes.len().min(3),
        _ => return Ok(None),
    };
    if colors == 0 || planes.len() < colors {
        return Err("The pattern has too few channels".into());
    }
    let alpha = planes.get(colors);
    let mut data = Vec::with_capacity(size * 4);
    for i in 0..size {
        let v = |c: usize| planes[c][i];
        let rgb = match mode {
            2 => {
                let e = (v(0) * 255.0).round() as usize * 3;
                let t = table.and_then(|t| t.get(e..e + 3)).unwrap_or(&[0; 3]);
                [t[0], t[1], t[2]]
            }
            // The files store the paper that stays visible: 0 is full ink.
            4 => SwatchColor::Cmyk([1.0 - v(0), 1.0 - v(1), 1.0 - v(2), 1.0 - v(3)]).to_rgb8(),
            9 => SwatchColor::Lab([v(0) * 100.0, v(1) * 255.0 - 128.0, v(2) * 255.0 - 128.0]).to_rgb8(),
            _ if colors >= 3 => [v(0), v(1), v(2)].map(unit_to_u8),
            _ => [unit_to_u8(v(0)); 3],
        };
        data.extend_from_slice(&rgb);
        data.push(alpha.map_or(255, |a| unit_to_u8(a[i])));
    }
    let tile = Surface { w, h, fmt: PixelFormat::rgba8(), data };
    let mut p = Pattern::new(if name.trim().is_empty() { "Pattern".to_string() } else { name }, tile);
    if !id.is_empty() {
        p.id = id;
    }
    Ok(Some(p))
}

fn read_plane(r: &mut Reader, w: usize, h: usize, depth: u16, packed: u8) -> Result<Vec<f32>, String> {
    let row = match depth {
        1 => w.div_ceil(8),
        8 => w,
        16 => w * 2,
        32 => w * 4,
        _ => return Err(format!("A pattern with {depth} bits in each channel is not supported")),
    };
    let raw: Vec<u8> = match packed {
        0 => {
            r.fits(h, row)?;
            r.take(row * h)?.to_vec()
        }
        1 => {
            r.fits(h, 2)?;
            let sizes: Vec<usize> = (0..h).map(|_| r.u16be().map(usize::from)).collect::<Result<_, _>>()?;
            // PackBits makes at most 64 bytes of output from one byte of input.
            r.fits(sizes.iter().sum(), 1)?;
            let mut out = Vec::new();
            for n in sizes {
                out.extend(unpack_bits(r.take(n)?, row).ok_or_else(|| r.damaged())?);
            }
            out
        }
        n => return Err(format!("Pattern compression {n} is not supported")),
    };
    Ok(match depth {
        // A set bit is black.
        1 => (0..w * h).map(|i| (raw[i / w * row + i % w / 8] >> (7 - i % w % 8) & 1 == 0) as u8 as f32).collect(),
        8 => raw.iter().map(|v| *v as f32 / 255.0).collect(),
        16 => raw.chunks_exact(2).map(|v| u16::from_be_bytes([v[0], v[1]]) as f32 / 65535.0).collect(),
        _ => raw
            .chunks_exact(4)
            .map(|v| f32::from_be_bytes([v[0], v[1], v[2], v[3]]))
            .map(|v| if v.is_finite() { encode_srgb(v.clamp(0.0, 1.0) as f64) as f32 } else { 0.0 })
            .collect(),
    })
}

/// Writes one pattern record in RGB, with an opacity channel if the pattern needs it.
pub fn write_pattern(out: &mut Vec<u8>, p: &Pattern) -> Result<(), String> {
    let (w, h) = (p.tile.w, p.tile.h);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!("The pattern \"{}\" is {w} × {h} pixels. The limit of the format is {MAX_SIDE}.", p.name));
    }
    out.u32be(1);
    out.u32be(3);
    out.u16be(h as u16);
    out.u16be(w as u16);
    out.u32be(utf16_len_z(&p.name) as u32);
    out.utf16be_z(&p.name);
    out.pascal(&p.id);
    out.u32be(3);
    let mut body = Vec::new();
    [0, 0, h, w, 24].iter().for_each(|v| body.u32be(*v));
    let opaque = p.tile.data.chunks_exact(4).all(|c| c[3] == 255);
    // 24 color channels, then the user mask and the opacity.
    for slot in 0..26usize {
        let channel = match slot {
            0..=2 => slot,
            25 if !opaque => 3,
            _ => {
                body.u32be(0);
                continue;
            }
        };
        let plane: Vec<u8> = p.tile.data.iter().skip(channel).step_by(4).copied().collect();
        let rows: Vec<Vec<u8>> = plane.chunks_exact(w as usize).map(pack_bits).collect();
        let packed: usize = rows.iter().map(|r| r.len() + 2).sum();
        let small = packed < plane.len() && rows.iter().all(|r| r.len() <= u16::MAX as usize);
        body.u32be(1);
        body.u32be(23 + if small { packed } else { plane.len() } as u32);
        [8, 0, 0, h, w].iter().for_each(|v| body.u32be(*v));
        body.u16be(8);
        body.push(small as u8);
        if small {
            rows.iter().for_each(|r| body.u16be(r.len() as u16));
            rows.iter().for_each(|r| body.extend_from_slice(r));
        } else {
            body.extend_from_slice(&plane);
        }
    }
    out.u32be(body.len() as u32);
    out.extend_from_slice(&body);
    Ok(())
}

pub fn write_pat(patterns: &[Pattern]) -> Result<Vec<u8>, String> {
    let mut out = b"8BPT\0\x01".to_vec();
    out.u32be(patterns.len() as u32);
    patterns.iter().try_for_each(|p| write_pattern(&mut out, p))?;
    Ok(out)
}

fn read_gimp(bytes: &[u8]) -> Result<Pattern, String> {
    let mut r = Reader::new(bytes, "PAT");
    let header = r.u32be()? as usize;
    let version = r.u32be()?;
    let (w, h, depth) = (r.u32be()?, r.u32be()?, r.u32be()?);
    if version != 1 || !(24..=4096).contains(&header) {
        return Err("The GIMP pattern has a header that is not valid".into());
    }
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || !(1..=4).contains(&depth) {
        return Err("The GIMP pattern has a size that is not valid".into());
    }
    r.skip(4)?;
    let name = text(r.take(header - 24)?).trim_end_matches('\0').to_string();
    let size = (w as usize * h as usize).checked_mul(depth as usize).ok_or_else(|| r.damaged())?;
    let src = r.take(size)?;
    let mut data = Vec::with_capacity(w as usize * h as usize * 4);
    for c in src.chunks_exact(depth as usize) {
        data.extend_from_slice(&match c {
            [g] => [*g, *g, *g, 255],
            [g, a] => [*g, *g, *g, *a],
            [r, g, b] => [*r, *g, *b, 255],
            [r, g, b, a, ..] => [*r, *g, *b, *a],
            [] => [0; 4],
        });
    }
    Ok(Pattern::new(if name.is_empty() { "Pattern".into() } else { name }, Surface { w, h, fmt: PixelFormat::rgba8(), data }))
}

pub fn write_gimp(p: &Pattern) -> Vec<u8> {
    let mut end = p.name.len().min(1000);
    while !p.name.is_char_boundary(end) {
        end -= 1;
    }
    let name = &p.name[..end];
    let mut out = Vec::new();
    [24 + name.len() as u32 + 1, 1, p.tile.w, p.tile.h, 4].iter().for_each(|v| out.u32be(*v));
    out.extend_from_slice(b"GPAT");
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    out.extend_from_slice(&p.tile.data);
    out
}

// ---- Built-in patterns -------------------------------------------------------------------

/// Draws a tile with 16 samples for each pixel. `f` gets coordinates from 0 to 1 and must have
/// the period 1 in both directions.
fn draw(name: &str, size: u32, f: impl Fn(f32, f32) -> [f32; 3]) -> Pattern {
    let mut s = Surface::new(size, size, Rgba8::transparent());
    for y in 0..size {
        for x in 0..size {
            let mut sum = [0.0f32; 3];
            for k in 0..16 {
                let (sx, sy) = ((k % 4) as f32 / 4.0 + 0.125, (k / 4) as f32 / 4.0 + 0.125);
                let c = f((x as f32 + sx) / size as f32, (y as f32 + sy) / size as f32);
                (0..3).for_each(|i| sum[i] += c[i] / 16.0);
            }
            let [r, g, b] = sum.map(unit_to_u8);
            s.set_pixel(x, y, Rgba8::new(r, g, b, 255));
        }
    }
    Pattern::new(name, s)
}

fn hash2(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = seed ^ (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    (h ^ (h >> 15)) as f32 / u32::MAX as f32
}

/// Smooth noise with `cells` random values in each direction. The tile repeats.
fn noise(u: f32, v: f32, cells: (i32, i32), seed: u32) -> f32 {
    let (x, y) = (u * cells.0 as f32, v * cells.1 as f32);
    let (ix, iy) = (x.floor(), y.floor());
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (s(x - ix), s(y - iy));
    let at = |dx: i32, dy: i32| hash2((ix as i32 + dx).rem_euclid(cells.0), (iy as i32 + dy).rem_euclid(cells.1), seed);
    let top = at(0, 0) + (at(1, 0) - at(0, 0)) * fx;
    let low = at(0, 1) + (at(1, 1) - at(0, 1)) * fx;
    top + (low - top) * fy
}

fn cloud(u: f32, v: f32, cells: i32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut weight) = (0.0, 0.0);
    for o in 0..octaves {
        let a = 0.5f32.powi(o as i32);
        sum += a * noise(u, v, (cells << o, cells << o), seed + o);
        weight += a;
    }
    sum / weight
}

/// Distances to the nearest and to the second nearest point of a repeating random grid.
fn cells(u: f32, v: f32, n: i32, seed: u32) -> (f32, f32, f32) {
    let (x, y) = (u * n as f32, v * n as f32);
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let (mut a, mut b, mut id) = (9.0f32, 9.0f32, 0.0);
    for dy in -2..=2 {
        for dx in -2..=2 {
            let (cx, cy) = ((ix + dx).rem_euclid(n), (iy + dy).rem_euclid(n));
            let px = (ix + dx) as f32 + hash2(cx, cy, seed);
            let py = (iy + dy) as f32 + hash2(cx, cy, seed + 1);
            let d = (px - x).hypot(py - y);
            if d < a {
                (b, a, id) = (a, d, hash2(cx, cy, seed + 2));
            } else if d < b {
                b = d;
            }
        }
    }
    (a, b, id)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

const fn rgb(c: u32) -> [f32; 3] {
    [(c >> 16 & 255) as f32 / 255.0, (c >> 8 & 255) as f32 / 255.0, (c & 255) as f32 / 255.0]
}

/// Distance from the center of a repeating cell, -0.5 to 0.5.
fn cell(t: f32) -> f32 {
    t.rem_euclid(1.0) - 0.5
}

/// The built-in patterns with their groups. The first group has the patterns of version 4 in
/// the same order, because older commands use their index.
pub fn built_in() -> Vec<(&'static str, Vec<Pattern>)> {
    use std::f32::consts::{PI, TAU};
    let on = |c: bool, a: u32, b: u32| if c { rgb(a) } else { rgb(b) };
    let basics = crate::formats_pro::default_patterns().iter().filter_map(Pattern::from_preset).collect();
    let lines = vec![
        draw("Pinstripe", 16, |u, _| on(u < 0.125, 0xE5E7EB, 0x1F2937)),
        draw("Horizontal Lines", 16, |_, v| on(v < 0.25, 0x334155, 0xF8FAFC)),
        draw("Vertical Stripes", 32, |u, _| on(u < 0.5, 0x2563EB, 0xEFF6FF)),
        draw("Awning Stripes", 64, |u, _| on((u * 2.0).fract() < 0.5, 0xDC2626, 0xFEF2F2)),
        draw("Diagonal Hatch", 16, |u, v| on((u + v).fract() < 0.2, 0x111827, 0xFFFFFF)),
        draw("Cross Hatch", 16, |u, v| on((u + v).fract() < 0.15 || (u - v).rem_euclid(1.0) < 0.15, 0x111827, 0xFFFFFF)),
        draw("Graph Paper", 80, |u, v| {
            let edge = |t: f32, w: f32| cell(t + 0.5).abs() < w;
            if edge(u, 0.0125) || edge(v, 0.0125) { rgb(0x60A5FA) } else { on(edge(u * 5.0, 0.04) || edge(v * 5.0, 0.04), 0xBFDBFE, 0xFFFFFF) }
        }),
        draw("Blueprint", 64, |u, v| on(cell(u + 0.5).abs() < 0.012 || cell(v + 0.5).abs() < 0.012, 0x93C5FD, 0x1E3A8A)),
    ];
    let shapes = vec![
        draw("Checkerboard", 32, |u, v| on((u < 0.5) == (v < 0.5), 0x000000, 0xFFFFFF)),
        draw("Transparency Grid", 16, |u, v| on((u < 0.5) == (v < 0.5), 0xFFFFFF, 0xCCCCCC)),
        draw("Diamonds", 32, |u, v| on(cell(u).abs() + cell(v).abs() < 0.5, 0x7C3AED, 0xEDE9FE)),
        // Two rows, so the straight base of a row is in the tile and at its edge.
        draw("Triangles", 32, |u, v| on(cell(u + (v * 2.0).floor() * 0.5).abs() * 2.0 < (v * 2.0).fract(), 0x0F766E, 0xCCFBF1)),
        draw("Chevron", 32, |u, v| on((v * 2.0 + cell(u).abs() * 2.0).fract() < 0.5, 0xF59E0B, 0x1F2937)),
        draw("Zigzag Lines", 32, |u, v| on(cell(v + cell(u).abs()).abs() < 0.12, 0xDB2777, 0xFDF2F8)),
        draw("Bricks", 64, |u, v| {
            let row = (v * 4.0).floor();
            let (x, y) = ((u * 2.0 + row * 0.5).fract(), (v * 4.0).fract());
            let n = hash2(((u * 2.0 + row * 0.5).floor() as i32).rem_euclid(2), row as i32, 7);
            if x < 0.05 || y < 0.1 { rgb(0xD6D3D1) } else { mix(rgb(0x9A3412), rgb(0xC2410C), n) }
        }),
        draw("Scales", 32, |u, v| {
            // Rows of circles, where each row covers the upper part of the row below it.
            for row in 0..4 {
                let cy = (row as f32 - 1.0) * 0.5 + 0.5;
                let shift = if row % 2 == 0 { 0.0 } else { 0.5 };
                let d = cell(u + shift + 0.5).hypot(v - cy + 0.5);
                if d < 0.5 {
                    return on(d > 0.42, 0xECFEFF, 0x0891B2);
                }
            }
            rgb(0x0891B2)
        }),
        draw("Quatrefoil", 48, |u, v| {
            let (x, y) = (cell(u).abs(), cell(v).abs());
            let d = (x - 0.18).hypot(y).min(x.hypot(y - 0.18)) - 0.2;
            on(d.abs() < 0.035, 0xFDE68A, 0x065F46)
        }),
        draw("Overlapping Circles", 48, |u, v| {
            let ring = |x: f32, y: f32| (cell(x).hypot(cell(y)) - 0.48).abs() < 0.03;
            on(ring(u, v) || ring(u + 0.5, v) || ring(u, v + 0.5) || ring(u + 0.5, v + 0.5), 0x4338CA, 0xE0E7FF)
        }),
        draw("Plus Signs", 24, |u, v| {
            let (x, y) = (cell(u).abs(), cell(v).abs());
            on(x.min(y) < 0.08 && x.max(y) < 0.28, 0x16A34A, 0xF0FDF4)
        }),
        draw("Stars", 48, |u, v| {
            let (x, y) = (cell(u), cell(v));
            let a = (x.atan2(-y) / TAU * 5.0).rem_euclid(1.0) - 0.5;
            on(x.hypot(y) < 0.18 + 0.22 * (a.abs() * 2.0 - 1.0).abs().powf(1.4), 0xFACC15, 0x1E1B4B)
        }),
    ];
    let dots = vec![
        draw("Polka Dots", 32, |u, v| on(cell(u).hypot(cell(v)) < 0.25, 0xFFFFFF, 0xEF4444)),
        draw("Staggered Dots", 32, |u, v| on(cell(u).hypot(cell(v)).min(cell(u + 0.5).hypot(cell(v + 0.5))) < 0.16, 0x1D4ED8, 0xDBEAFE)),
        draw("Pin Dots", 16, |u, v| on(cell(u).hypot(cell(v)) < 0.1, 0xF9FAFB, 0x374151)),
        draw("Rings", 32, |u, v| on((cell(u).hypot(cell(v)) - 0.28).abs() < 0.08, 0xF97316, 0xFFF7ED)),
        draw("Halftone 25%", 8, |u, v| on(cell(u).hypot(cell(v)) < 0.282, 0x000000, 0xFFFFFF)),
        draw("Halftone 75%", 8, |u, v| on(cell(u).hypot(cell(v)) < 0.282, 0xFFFFFF, 0x000000)),
        draw("Confetti", 96, |u, v| {
            let (d, _, id) = cells(u, v, 6, 31);
            let colors = [0xEF4444, 0xF59E0B, 0x10B981, 0x3B82F6, 0x8B5CF6];
            on(d < 0.22, colors[(id * 4.999) as usize], 0xFFFFFF)
        }),
    ];
    let textures = vec![
        draw("Clouds", 128, |u, v| mix(rgb(0x3B82F6), rgb(0xFFFFFF), cloud(u, v, 3, 5, 11) * 1.8 - 0.4)),
        draw("Marble", 128, |u, v| {
            let t = ((u + v + 0.6 * cloud(u, v, 4, 5, 21)) * TAU).sin().abs().powf(0.35);
            mix(rgb(0x6B7280), rgb(0xF9FAFB), t)
        }),
        draw("Wood Grain", 128, |u, v| {
            let n = noise(u, v, (4, 2), 41);
            let ring = ((u * 6.0 + n * 1.5) * TAU).sin() * 0.5 + 0.5;
            mix(rgb(0x78350F), rgb(0xB45309), ring * 0.7 + 0.3 * noise(u, v, (64, 4), 43))
        }),
        draw("Granite", 128, |u, v| mix(rgb(0x374151), rgb(0xE5E7EB), cloud(u, v, 24, 3, 51) * 1.6 - 0.3)),
        draw("Sand", 128, |u, v| mix(rgb(0xD6A85B), rgb(0xFBE7B2), 0.6 * noise(u, v, (96, 96), 61) + 0.4 * cloud(u, v, 4, 3, 62))),
        draw("Concrete", 128, |u, v| mix(rgb(0x78716C), rgb(0xD6D3D1), 0.7 * cloud(u, v, 5, 5, 71) + 0.3 * noise(u, v, (90, 90), 72))),
        draw("Water", 128, |u, v| {
            let (a, b, _) = cells(u, v, 5, 81);
            mix(rgb(0xE0F2FE), rgb(0x0369A1), ((b - a) * 2.2).powf(0.5))
        }),
        draw("Cobblestone", 128, |u, v| {
            let (a, b, id) = cells(u, v, 6, 91);
            if b - a < 0.08 { rgb(0x292524) } else { mix(rgb(0x78716C), rgb(0xA8A29E), id * 0.8 + 0.4 * (1.0 - a)) }
        }),
        draw("Leather", 128, |u, v| {
            let (a, b, _) = cells(u, v, 18, 101);
            mix(rgb(0x431407), rgb(0x9A3412), ((b - a) * 1.6).min(1.0) * 0.8 + 0.2 * cloud(u, v, 6, 3, 102))
        }),
        draw("Film Grain", 128, |u, v| mix(rgb(0x606060), rgb(0xA0A0A0), noise(u, v, (128, 128), 111))),
    ];
    let fabric = vec![
        draw("Canvas Weave", 16, |u, v| {
            let over = ((u * 2.0) as i32 + (v * 2.0) as i32) % 2 == 0;
            let t = if over { cell(v * 2.0) } else { cell(u * 2.0) };
            mix(rgb(0xA8A29E), rgb(0xF5F5F4), 1.0 - 3.0 * t * t)
        }),
        draw("Denim", 32, |u, v| {
            let twill = ((u * 8.0 + v * 8.0) * TAU).sin() * 0.5 + 0.5;
            mix(rgb(0x1E3A5F), rgb(0x5B84B1), 0.7 * twill + 0.3 * noise(u, v, (32, 32), 121))
        }),
        draw("Gingham", 32, |u, v| mix(rgb(0xFFFFFF), rgb(0xDC2626), ((u < 0.5) as u8 + (v < 0.5) as u8) as f32 / 2.0)),
        draw("Tartan", 96, |u, v| {
            let band = |t: f32| match (t * 24.0) as i32 {
                0..=7 => rgb(0x991B1B),
                8 | 15 => rgb(0xFACC15),
                9..=14 => rgb(0x14532D),
                19 | 20 => rgb(0xF8FAFC),
                _ => rgb(0x7F1D1D),
            };
            // The threads of a twill weave: one half shows the warp and the other half the weft.
            if ((u * 48.0) as i32 + (v * 48.0) as i32) % 4 < 2 { band(u) } else { band(v) }
        }),
        draw("Herringbone", 32, |u, v| {
            let s = if u < 0.5 { u } else { 1.0 - u };
            on(((s + v) * 4.0).fract() < 0.5, 0x57534E, 0xD6D3D1)
        }),
        draw("Houndstooth", 32, |u, v| {
            let (x, y) = ((u * 8.0) as i32, (v * 8.0) as i32);
            let dark = match (x < 4, y < 4) {
                (true, true) => true,
                (false, false) => false,
                _ => (x + y).rem_euclid(4) < 2,
            };
            on(dark, 0x111827, 0xF9FAFB)
        }),
        draw("Knit", 24, |u, v| {
            let x = cell(u).abs();
            let d = cell(v * 2.0 - x * 2.4).abs();
            mix(rgb(0x7F1D1D), rgb(0xF87171), (1.0 - d * 2.0) * (PI * (x * 2.0).min(1.0)).sin().max(0.0).powf(0.3))
        }),
        draw("Metal Mesh", 16, |u, v| {
            let d = cell(u).hypot(cell(v)).min(cell(u + 0.5).hypot(cell(v + 0.5)));
            on(d < 0.24, 0x0A0A0A, 0x9CA3AF)
        }),
    ];
    vec![("Basics", basics), ("Lines", lines), ("Shapes", shapes), ("Dots", dots), ("Textures", textures), ("Fabric and metal", fabric)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(w: u32, h: u32, alpha: bool) -> Surface {
        let mut s = Surface::new(w, h, Rgba8::transparent());
        for y in 0..h {
            for x in 0..w {
                s.set_pixel(x, y, Rgba8::new((x * 7) as u8, (y * 5) as u8, 90, if alpha { (x * 11 + y) as u8 } else { 255 }));
            }
        }
        s
    }

    #[test]
    fn pattern_files_keep_names_and_pixels() {
        let list = vec![
            Pattern::new("A <b> \"c\" & \u{1F9F6}", tile(33, 7, false)),
            Pattern::new("x".repeat(400), tile(5, 40, true)),
            Pattern::new("Flat", Surface::new(300, 200, Rgba8::new(1, 2, 3, 255))),
        ];
        let bytes = write_pat(&list).unwrap();
        let back = read(&bytes).unwrap();
        assert_eq!(back.entries.iter().map(|e| e.1.clone()).collect::<Vec<_>>(), list);
        let small = write_pat(&list[..1]).unwrap();
        for n in 0..small.len() {
            assert!(read(&small[..n]).is_err(), "{n}");
        }
        for i in 0..small.len() {
            let mut b = small.clone();
            b[i] ^= 0xA5;
            let _ = read(&b);
        }
        let own = crate::formats_pro::encode_pat_preset(&list[1].to_preset());
        assert_eq!(read(&own).unwrap().entries[0].1.tile.data, list[1].tile.data);
        assert_eq!(read(&write_gimp(&list[1])).unwrap().entries[0].1.tile.data, list[1].tile.data);
        assert!(read(&write_pat(&[]).unwrap()).is_err());
    }

    /// Builds a record by hand from the public description of the format.
    fn record(mode: u32, w: u16, h: u16, depth: u16, planes: &[&[u8]], table: Option<&[u8]>) -> Vec<u8> {
        let mut b = b"8BPT\0\x01\0\0\0\x01".to_vec();
        b.u32be(1);
        b.u32be(mode);
        b.u16be(h);
        b.u16be(w);
        b.u32be(2);
        b.utf16be_z("P");
        b.pascal("id");
        if let Some(t) = table {
            b.extend_from_slice(t);
            b.u32be(0);
        }
        let mut body = Vec::new();
        [0, 0, h as u32, w as u32, 24].iter().for_each(|v| body.u32be(*v));
        for p in planes {
            body.u32be(1);
            body.u32be(23 + p.len() as u32);
            [depth as u32, 0, 0, h as u32, w as u32].iter().for_each(|v| body.u32be(*v));
            body.u16be(depth);
            body.push(0);
            body.extend_from_slice(p);
        }
        (planes.len()..26).for_each(|_| body.u32be(0));
        b.u32be(3);
        b.u32be(body.len() as u32);
        b.extend_from_slice(&body);
        b
    }

    #[test]
    fn all_color_modes_are_read() {
        let px = |b: Vec<u8>| read(&b).unwrap().entries[0].1.tile.data.clone();
        assert_eq!(px(record(0, 2, 1, 1, &[&[0b0100_0000]], None)), [255, 255, 255, 255, 0, 0, 0, 255]);
        assert_eq!(px(record(1, 2, 1, 8, &[&[10, 200]], None)), [10, 10, 10, 255, 200, 200, 200, 255]);
        assert_eq!(px(record(1, 1, 1, 16, &[&[128, 128]], None)), [128, 128, 128, 255]);
        assert_eq!(px(record(3, 1, 1, 32, &[&1f32.to_be_bytes(), &0f32.to_be_bytes(), &0.5f32.to_be_bytes()], None)), [255, 0, 188, 255]);
        let mut table = vec![0u8; 768];
        table[3..6].copy_from_slice(&[9, 8, 7]);
        assert_eq!(px(record(2, 1, 1, 8, &[&[1]], Some(&table))), [9, 8, 7, 255]);
        assert_eq!(px(record(4, 1, 1, 8, &[&[0], &[255], &[255], &[255]], None))[..3], SwatchColor::Cmyk([1.0, 0.0, 0.0, 0.0]).to_rgb8());
        assert_eq!(px(record(9, 1, 1, 8, &[&[255], &[128], &[128]], None)), [255, 255, 255, 255]);
        assert_eq!(px(record(3, 1, 1, 8, &[&[1], &[2], &[3], &[4]], None)), [1, 2, 3, 4]);
        assert!(read(&record(77, 1, 1, 8, &[&[1]], None)).is_err());
        assert!(read(&record(3, 1, 1, 8, &[&[1]], None)).is_err());
        assert!(read(&record(1, 0, 1, 8, &[&[]], None)).is_err());
    }

    #[test]
    fn built_in_patterns_repeat_without_a_seam() {
        let groups = built_in();
        let count: usize = groups.iter().map(|g| g.1.len()).sum();
        assert!(count >= 40, "{count}");
        let mut names = std::collections::HashSet::new();
        for p in groups.iter().skip(1).flat_map(|g| &g.1) {
            assert!(names.insert(p.name.clone()), "{}", p.name);
            let s = &p.tile;
            let step = |a: Rgba8, b: Rgba8| (a.r as f64 - b.r as f64).abs() + (a.g as f64 - b.g as f64).abs() + (a.b as f64 - b.b as f64).abs();
            // The difference across the edge must not be larger than differences in the tile.
            let column = |x: u32| (0..s.h).map(|y| step(s.get_pixel(x, y), s.get_pixel((x + 1) % s.w, y))).sum::<f64>() / s.h as f64;
            let row = |y: u32| (0..s.w).map(|x| step(s.get_pixel(x, y), s.get_pixel(x, (y + 1) % s.h))).sum::<f64>() / s.w as f64;
            let inside = (0..s.w - 1).map(column).fold(0.0, f64::max);
            assert!(
                column(s.w - 1) <= inside * 1.5 + 1.0 || p.name.contains("Stripe") || p.name == "Pinstripe",
                "{} x: {} {inside}",
                p.name,
                column(s.w - 1)
            );
            let inside = (0..s.h - 1).map(row).fold(0.0, f64::max);
            assert!(row(s.h - 1) <= inside * 1.5 + 1.0, "{} y: {} {inside}", p.name, row(s.h - 1));
        }
    }
}
