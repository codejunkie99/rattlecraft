//! GIMP documents (XCF) of the versions 0 to 14: layers, groups, masks, opacity and blend
//! modes. The tiles can be plain, RLE or zlib data.
//!
//! The layers get 8 bits in each channel. Paths, extra channels, text data and layer effects of
//! GIMP 3 are not read.

use std::io::Read;

use super::Notes;
use super::bytes::{Reader, text};
use super::ora::{Imported, MAX_LAYERS, Node, assemble};
use super::pictures::{MAX_BYTES, size, surface};
use crate::rt_core::color::BlendMode;
use crate::rt_core::raster::Mask8;
use crate::studio5::deep::pixels::{encode, round8};

const TILE: usize = 64;
/// The largest distance of a layer from the corner of the document.
const FAR: i32 = 1 << 24;

pub fn is_xcf(b: &[u8]) -> bool {
    b.starts_with(b"gimp xcf ")
}

/// The type of one value in the tiles.
#[derive(Clone, Copy, Debug)]
struct Sample {
    bytes: usize,
    float: bool,
    linear: bool,
    /// Before version 12 the files have the byte order of the computer.
    little: bool,
}

impl Sample {
    fn new(version: u32, code: u32) -> Result<Self, String> {
        let (bytes, float, linear) = match (version, code) {
            (4, 0) => (1, false, false),
            (4, 1) => (2, false, false),
            (4, 2) => (4, false, true),
            (4, 3) => (2, true, true),
            (4, 4) => (4, true, true),
            (5 | 6, 400 | 450) => (2, true, code == 400),
            (5 | 6, 500 | 550) => (4, true, code == 500),
            (_, 100 | 150 | 175) => (1, false, code == 100),
            (_, 200 | 250 | 275) => (2, false, code == 200),
            (_, 300 | 350 | 375) => (4, false, code == 300),
            (_, 500 | 550 | 575) => (2, true, code == 500),
            (_, 600 | 650 | 675) => (4, true, code == 600),
            _ => return Err(format!("The XCF file has the unknown precision {code}")),
        };
        Ok(Self { bytes, float, linear, little: version < 12 })
    }

    /// One value as 8 bits. `color` is false for transparency and masks, which have no curve.
    fn read(&self, b: &[u8], color: bool) -> u8 {
        let mut a = [0u8; 4];
        for (i, v) in b.iter().take(self.bytes).enumerate() {
            a[if self.little { self.bytes - 1 - i } else { i }] = *v;
        }
        let n = u32::from_be_bytes(a) >> (32 - 8 * self.bytes);
        let v = match (self.bytes, self.float) {
            (1, _) if !(self.linear && color) => return n as u8,
            (1, _) => n as f32 / 255.0,
            (2, false) => n as f32 / 65535.0,
            (2, true) => crate::studio5::deep::codec::exr::half_to_f32(n as u16),
            (_, false) => (n as f64 / u32::MAX as f64) as f32,
            (_, true) => f32::from_bits(n),
        };
        round8(if self.linear && color { encode(v) } else { v })
    }
}

struct File<'a> {
    b: &'a [u8],
    version: u32,
    packing: u8,
    sample: Sample,
    table: Vec<[u8; 3]>,
    /// The bytes that the layers and masks can still use.
    left: u64,
}

impl<'a> File<'a> {
    fn at(&self, pos: u64) -> Result<Reader<'a>, String> {
        let mut r = Reader::new(self.b, "XCF");
        r.seek(usize::try_from(pos).map_err(|_| r.damaged())?)?;
        Ok(r)
    }

    fn pointer(&self, r: &mut Reader) -> Result<u64, String> {
        if self.version >= 11 { r.u64be() } else { r.u32be().map(u64::from) }
    }

    fn name(r: &mut Reader) -> Result<String, String> {
        let n = r.u32be()? as usize;
        Ok(text(r.take(n)?).trim_end_matches('\0').to_string())
    }

    /// The bytes of a layer or of a mask, `n` bytes for each pixel.
    fn pixels(&mut self, pos: u64, w: usize, h: usize, n: usize) -> Result<Vec<u8>, String> {
        let mut r = self.at(pos)?;
        let (hw, hh, bytes) = (r.u32be()? as usize, r.u32be()? as usize, r.u32be()? as usize);
        if (hw, hh, bytes) != (w, h, n) {
            return Err("The XCF file has a layer with a wrong size".into());
        }
        let level = self.pointer(&mut r)?;
        let mut r = self.at(level)?;
        if (r.u32be()? as usize, r.u32be()? as usize) != (w, h) {
            return Err("The XCF file has a layer with a wrong size".into());
        }
        let (columns, rows) = (w.div_ceil(TILE), h.div_ceil(TILE));
        r.fits(columns * rows, if self.version >= 11 { 8 } else { 4 })?;
        let total = w as u64 * h as u64 * n.max(4) as u64;
        self.left = self.left.checked_sub(total).ok_or_else(|| format!("The layers of the XCF file need more than {} MB", MAX_BYTES >> 20))?;
        let mut out = vec![0u8; w * h * n];
        for row in 0..rows {
            for column in 0..columns {
                let pos = self.pointer(&mut r)?;
                if pos == 0 {
                    return Err(r.damaged());
                }
                let (x, y) = (column * TILE, row * TILE);
                let (tw, th) = (TILE.min(w - x), TILE.min(h - y));
                let tile = self.tile(pos, tw * th, n)?;
                for (i, line) in tile.chunks_exact(tw * n).enumerate() {
                    let at = ((y + i) * w + x) * n;
                    out[at..at + tw * n].copy_from_slice(line);
                }
            }
        }
        Ok(out)
    }

    fn tile(&self, pos: u64, pixels: usize, n: usize) -> Result<Vec<u8>, String> {
        let mut r = self.at(pos)?;
        let size = pixels * n;
        match self.packing {
            0 => r.take(size).map(<[u8]>::to_vec),
            1 => {
                let mut out = vec![0u8; size];
                // The first byte of all pixels comes first, then the second byte of all pixels.
                for k in 0..n {
                    let mut i = 0;
                    while i < pixels {
                        let c = r.u8()? as usize;
                        let (count, same) = match c {
                            0..=126 => (c + 1, true),
                            127 => (r.u16be()? as usize, true),
                            128 => (r.u16be()? as usize, false),
                            _ => (256 - c, false),
                        };
                        if count == 0 || count > pixels - i {
                            return Err(r.damaged());
                        }
                        let v = r.take(if same { 1 } else { count })?;
                        for j in 0..count {
                            out[(i + j) * n + k] = v[if same { 0 } else { j }];
                        }
                        i += count;
                    }
                }
                Ok(out)
            }
            2 => {
                let mut out = Vec::with_capacity(size);
                let data = r.peek(r.left());
                flate2::read::ZlibDecoder::new(data)
                    .take(size as u64)
                    .read_to_end(&mut out)
                    .map_err(|e| format!("The XCF file has damaged zlib data: {e}"))?;
                if out.len() == size { Ok(out) } else { Err(r.damaged()) }
            }
            p => Err(format!("The XCF compression {p} is not supported")),
        }
    }
}

/// The blend mode for a number in the file. The numbers above 22 came with GIMP 2.10.
fn mode(n: u32) -> Option<BlendMode> {
    Some(match n {
        0 | 28 => BlendMode::Normal,
        1 => BlendMode::Dissolve,
        3 | 30 => BlendMode::Multiply,
        4 | 31 => BlendMode::Screen,
        5 | 19 | 45 => BlendMode::SoftLight,
        6 | 32 => BlendMode::Difference,
        7 | 33 => BlendMode::LinearDodge,
        8 | 34 => BlendMode::Subtract,
        9 | 35 => BlendMode::Darken,
        10 | 36 => BlendMode::Lighten,
        11 | 24 | 37 => BlendMode::Hue,
        12 | 25 | 38 => BlendMode::Saturation,
        13 | 26 | 39 => BlendMode::Color,
        14 | 27 | 40 | 56 => BlendMode::Luminosity,
        15 | 41 => BlendMode::Divide,
        16 | 42 => BlendMode::ColorDodge,
        17 | 43 => BlendMode::ColorBurn,
        18 | 44 => BlendMode::HardLight,
        23 => BlendMode::Overlay,
        48 => BlendMode::VividLight,
        49 => BlendMode::PinLight,
        50 => BlendMode::LinearLight,
        51 => BlendMode::HardMix,
        52 => BlendMode::Exclusion,
        53 => BlendMode::LinearBurn,
        54 => BlendMode::DarkerColor,
        55 => BlendMode::LighterColor,
        61 => BlendMode::PassThrough,
        _ => return None,
    })
}

pub fn import(b: &[u8]) -> Result<Imported, String> {
    let mut r = Reader::new(b, "XCF");
    if r.take(9)? != b"gimp xcf " {
        return Err("The file is not a GIMP document".into());
    }
    let tag = r.take(5)?;
    let version = match &tag[..4] {
        b"file" => 0,
        v => std::str::from_utf8(v).ok().and_then(|v| v.strip_prefix('v')?.parse().ok()).ok_or_else(|| r.damaged())?,
    };
    if version > 14 {
        return Err(format!("The XCF version {version} is not supported. The newest known version is 14."));
    }
    let (w, h, base) = (r.u32be()?, r.u32be()?, r.u32be()?);
    size(w, h)?;
    let sample = if version >= 4 { Sample::new(version, r.u32be()?)? } else { Sample { bytes: 1, float: false, linear: false, little: true } };
    let mut f = File { b, version, packing: 0, sample, table: Vec::new(), left: MAX_BYTES };
    let mut ppi = 72.0f32;
    loop {
        let (kind, n) = (r.u32be()?, r.u32be()? as usize);
        // Very old versions wrote a wrong length for the color table.
        if kind == 1 {
            let count = r.u32be()? as usize;
            f.table = r.take(r.fits(count, 3)? * 3)?.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
            continue;
        }
        let mut p = Reader::new(r.take(n)?, "XCF");
        match kind {
            0 => break,
            17 => f.packing = p.u8()?,
            19 => ppi = p.f32be()?,
            _ => {}
        }
    }
    if base > 2 {
        return Err(r.damaged());
    }
    let mut notes = Notes::default();
    if f.sample.bytes > 1 || f.sample.linear {
        notes.add("The layers of the GIMP document were changed to 8 bits in each channel");
    }
    let mut items: Vec<(usize, Node)> = Vec::new();
    loop {
        let pos = f.pointer(&mut r)?;
        if pos == 0 {
            break;
        }
        if items.len() >= MAX_LAYERS {
            return Err(format!("The XCF file has more than {MAX_LAYERS} layers"));
        }
        if let Some(item) = layer(&mut f, pos, (w, h), &mut notes)? {
            items.push(item);
        }
    }
    let mut items = items.into_iter().peekable();
    let nodes = tree(&mut items, 0);
    let (doc, deep) = assemble(w, h, if ppi.is_finite() { ppi.round().clamp(1.0, 30_000.0) as u32 } else { 72 }, nodes);
    Ok(Imported { doc, deep, icc: None, notes: notes.list() })
}

/// The file has the layers from top to bottom, and a group comes before its children.
fn tree(items: &mut std::iter::Peekable<std::vec::IntoIter<(usize, Node)>>, depth: usize) -> Vec<Node> {
    let mut out = Vec::new();
    while items.peek().is_some_and(|i| i.0 >= depth) {
        let Some((_, mut n)) = items.next() else { break };
        if n.layer.kind == crate::rt_core::doc::LayerKind::Group {
            n.children = tree(items, depth + 1);
        }
        out.push(n);
    }
    out.reverse();
    out
}

/// Reads one layer. The first value is the depth in the tree. A floating selection gives `None`.
fn layer(f: &mut File, pos: u64, canvas: (u32, u32), notes: &mut Notes) -> Result<Option<(usize, Node)>, String> {
    let mut r = f.at(pos)?;
    let (w, h, kind) = (r.u32be()?, r.u32be()?, r.u32be()?);
    let name = File::name(&mut r)?;
    let (mut depth, mut group, mut opacity, mut blend) = (0, false, 255u8, 0);
    let (mut visible, mut use_mask, mut active, mut floating) = (true, true, false, false);
    let (mut x, mut y) = (0, 0);
    loop {
        let (kind, n) = (r.u32be()?, r.u32be()? as usize);
        let mut p = Reader::new(r.take(n)?, "XCF");
        match kind {
            0 => break,
            2 => active = true,
            5 => floating = true,
            6 => opacity = p.u32be()?.min(255) as u8,
            33 => opacity = round8(p.f32be()?),
            7 => blend = p.u32be()?,
            8 => visible = p.u32be()? != 0,
            11 => use_mask = p.u32be()? != 0,
            // A layer far outside of the document has no visible pixels.
            15 => (x, y) = (p.i32be()?.clamp(-FAR, FAR), p.i32be()?.clamp(-FAR, FAR)),
            29 => group = true,
            // The tree of the document can have at most 90 levels.
            30 => depth = (n / 4).saturating_sub(1).min(90),
            _ => {}
        }
    }
    if floating {
        notes.add("The floating selection of the GIMP document was not read");
        return Ok(None);
    }
    let (pixels, mask) = (f.pointer(&mut r)?, f.pointer(&mut r)?);
    let (lw, lh) = size(w, h)?;
    let mut node = if group {
        Node::group(&name, Vec::new())
    } else {
        let s = f.sample;
        let (colors, alpha) = match kind {
            0 | 1 => (3, kind == 1),
            2 | 3 => (1, kind == 3),
            4 | 5 => (0, kind == 5),
            _ => return Err(r.damaged()),
        };
        // An indexed layer has one position in the color table for each pixel.
        let step = (colors.max(1) + usize::from(alpha)) * s.bytes;
        let data = f.pixels(pixels, lw, lh, step)?;
        let mut out = Vec::with_capacity(lw * lh * 4);
        for p in data.chunks_exact(step) {
            let v = |i: usize, color: bool| s.read(&p[i * s.bytes..], color);
            let rgb = match colors {
                3 => [v(0, true), v(1, true), v(2, true)],
                1 => [v(0, true); 3],
                _ => f.table.get(p[0] as usize).copied().unwrap_or([0; 3]),
            };
            out.extend(rgb);
            out.push(if alpha { v(colors.max(1), false) } else { 255 });
        }
        Node::layer(&name, surface(lw, lh, out))
    };
    node.selected = active;
    let l = &mut node.layer;
    (l.opacity, l.flags.visible) = (opacity, visible);
    if !group {
        (l.offset_x, l.offset_y) = (x, y);
    }
    l.blend = mode(blend).unwrap_or_else(|| {
        notes.add(format!("The GIMP blend mode {blend} is not known. The layer uses Normal"));
        BlendMode::Normal
    });
    if mask != 0 {
        let mut r = f.at(mask)?;
        if (r.u32be()?, r.u32be()?) != (w, h) {
            return Err(r.damaged());
        }
        File::name(&mut r)?;
        loop {
            let (kind, n) = (r.u32be()?, r.u32be()? as usize);
            r.skip(n)?;
            if kind == 0 {
                break;
            }
        }
        let s = f.sample;
        let pos = f.pointer(&mut r)?;
        let data = f.pixels(pos, lw, lh, s.bytes)?;
        let total = canvas.0 as u64 * canvas.1 as u64;
        f.left = f.left.checked_sub(total).ok_or_else(|| format!("The masks of the XCF file need more than {} MB", MAX_BYTES >> 20))?;
        // A mask of this program has the size of the document.
        let mut m = Mask8::new(canvas.0, canvas.1, 0);
        for (i, v) in data.chunks_exact(s.bytes).enumerate() {
            let (mx, my) = (x as i64 + (i % lw) as i64, y as i64 + (i / lw) as i64);
            if (0..canvas.0 as i64).contains(&mx) && (0..canvas.1 as i64).contains(&my) {
                m.set(mx as u32, my as u32, s.read(v, false));
            }
        }
        (l.mask, l.has_mask, l.flags.mask_enabled) = (m, true, use_mask);
    }
    Ok(Some((depth, node)))
}

#[cfg(test)]
mod tests {
    use super::super::bytes::Put;
    use super::*;

    fn prop(f: &mut Vec<u8>, kind: u32, data: &[u8]) {
        f.u32be(kind);
        f.u32be(data.len() as u32);
        f.extend(data);
    }

    /// 2x1 pixels: a group with one layer and its mask. The tiles are RLE data.
    fn file() -> Vec<u8> {
        let mut f = b"gimp xcf v003\0".to_vec();
        [2, 1, 0].into_iter().for_each(|v| f.u32be(v));
        prop(&mut f, 17, &[1]);
        prop(&mut f, 0, &[]);
        let list = f.len();
        [0; 4].into_iter().for_each(|v| f.u32be(v));
        let name = |f: &mut Vec<u8>, s: &[u8]| {
            f.u32be(s.len() as u32);
            f.extend(s);
        };
        let set = |f: &mut Vec<u8>, at: usize| {
            let v = (f.len() as u32).to_be_bytes();
            f[at..at + 4].copy_from_slice(&v);
        };
        set(&mut f, list);
        [2, 1, 1].into_iter().for_each(|v| f.u32be(v));
        name(&mut f, b"Group\0");
        prop(&mut f, 29, &[]);
        prop(&mut f, 0, &[]);
        [0, 0].into_iter().for_each(|v| f.u32be(v));
        set(&mut f, list + 4);
        [2, 1, 1].into_iter().for_each(|v| f.u32be(v));
        name(&mut f, b"Red\0");
        prop(&mut f, 6, &[0, 0, 0, 128]);
        prop(&mut f, 7, &[0, 0, 0, 3]);
        prop(&mut f, 30, &[0; 8]);
        prop(&mut f, 0, &[]);
        let own = f.len();
        [0, 0].into_iter().for_each(|v| f.u32be(v));
        set(&mut f, own + 4);
        [2, 1].into_iter().for_each(|v| f.u32be(v));
        name(&mut f, b"Mask\0");
        prop(&mut f, 0, &[]);
        let mask = f.len();
        f.u32be(0);
        for (at, n, data) in [(mask, 1, &[254, 9, 200][..]), (own, 4, &[1, 250, 1, 10, 1, 20, 254, 255, 77])] {
            set(&mut f, at);
            [2, 1, n].into_iter().for_each(|v| f.u32be(v));
            let next = f.len() as u32 + 8;
            [next, 0, 2, 1, next + 16, 0].into_iter().for_each(|v| f.u32be(v));
            f.extend(data);
        }
        f
    }

    #[test]
    fn groups_layers_and_masks_are_read() {
        let d = import(&file()).unwrap().doc;
        assert_eq!((d.w, d.h, d.layers.len()), (2, 1, 2));
        let (l, g) = (&d.layers[0], &d.layers[1]);
        assert_eq!((l.parent_id, l.opacity, l.blend), (g.id, 128, BlendMode::Multiply));
        assert_eq!(l.pixels.data, [250, 10, 20, 255, 250, 10, 20, 77]);
        assert_eq!((l.has_mask, &l.mask.data[..]), (true, &[9, 200][..]));
    }

    #[test]
    fn cut_files_give_errors() {
        let f = file();
        for n in 0..f.len() {
            assert!(import(&f[..n]).is_err(), "{n}");
        }
    }

    #[test]
    fn values_change_to_8_bits() {
        let s = Sample::new(12, 250).unwrap();
        assert_eq!(s.read(&[0x80, 0x80], true), 128);
        assert_eq!(Sample::new(10, 650).unwrap().read(&1.0f32.to_le_bytes(), true), 255);
        assert_eq!(Sample::new(12, 100).unwrap().read(&[55], true), 128);
        assert!(Sample::new(12, 3).is_err());
    }
}
